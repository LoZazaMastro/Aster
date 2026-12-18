//! Read local firmware and import a user-selected copy without replacing existing data.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::store::AppState;
use crate::emulators::emulator_ini::{exact_value, optional_exact_value, optional_windows_value, set_exact_filename, set_or_add_windows};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::Manager;

const CHOOSE_FOLDER: &str = "Choose a local BIOS folder";
const CHOOSE_FILE: &str = "Choose a local BIOS file";
const READ_ERROR: &str = "Could not read the BIOS file";
const COPY_ERROR: &str = "Could not import the BIOS file";
const MISMATCH: &str = "This BIOS file does not match the emulator";
const COLLISION: &str = "A BIOS file with this name already exists";
const VIA_EMULATOR: &str = "Install the firmware from the emulator";
const CLOSE_RPCS3: &str = "Close RPCS3 before installing firmware";
const MAX_COPY: u64 = 128 * 1024 * 1024;

fn copy_limit(is_xbox_disk: bool) -> u64 {
    if is_xbox_disk {
        // The extra byte detects growth during the file copy.
        u64::MAX - 1
    } else {
        MAX_COPY
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Need {
    None,
    Optional,
    Conditional,
    Required,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
enum Validation {
    Unresolved,
    Missing,
    Candidate,
    Verified,
    Installed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum FolderKind {
    Chosen,
    Configured,
    Default,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum ImportState {
    AlreadyPresent,
    Copied,
    PendingEmulator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum FirmwareSourceUse {
    CopiedAndActive,
    OriginalInUse,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BiosContext {
    platform: Option<String>,
    core: Option<String>,
    source_folder: Option<String>,
    arguments: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiosRequirement {
    label: String,
    found: bool,
    filenames: Vec<String>,
    sizes: Vec<u64>,
    need: Need,
    validation: Validation,
    source_available: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiosStatus {
    folder: Option<String>,
    folder_kind: Option<FolderKind>,
    source_folder: Option<String>,
    required: bool,
    need: Need,
    requirements: Vec<BiosRequirement>,
    can_import: bool,
    firmware_via_emulator: bool,
    applies_directory: bool,
    import_state: Option<ImportState>,
    configuration_applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_use: Option<FirmwareSourceUse>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Firmware {
    Ps1,
    Ps2,
    Ps3,
    Ds7,
    Ds9,
    DsFirmware,
    Dsi7,
    Dsi9,
    DsiFirmware,
    DsiNand,
    Dreamcast,
    XboxBoot,
    XboxFlash,
    XboxDisk,
    Gba,
    MgbaGba,
    MgbaGb,
    MgbaGbc,
    Fds,
}

struct Rule {
    kind: Option<Firmware>,
    label: String,
    names: Vec<String>,
    sizes: Vec<u64>,
    need: Need,
}

impl Firmware {
    fn rule(self, need: Need) -> Rule {
        let (label, names, sizes): (&str, &[&str], &[u64]) = match self {
            Self::Ps1 => (
                "PlayStation BIOS",
                &[
                    "scph5500.bin",
                    "scph5501.bin",
                    "scph5502.bin",
                    "ps-30j.bin",
                    "ps-30a.bin",
                    "ps-30e.bin",
                ],
                &[524_288],
            ),
            Self::Ps2 => (
                "PlayStation 2 BIOS",
                &["*.bin", "*.rom"],
                &[4_194_304, 8_388_608],
            ),
            Self::Ps3 => ("Installed PlayStation 3 firmware", &["PS3UPDAT.PUP"], &[]),
            Self::Ds7 => ("Nintendo DS ARM7 BIOS", &["bios7.bin"], &[16_384]),
            Self::Ds9 => ("Nintendo DS ARM9 BIOS", &["bios9.bin"], &[4_096]),
            Self::DsFirmware => (
                "Nintendo DS firmware",
                &["firmware.bin"],
                &[131_072, 262_144, 524_288],
            ),
            Self::Dsi7 => ("Nintendo DSi ARM7 BIOS", &["dsi_bios7.bin"], &[65_536]),
            Self::Dsi9 => ("Nintendo DSi ARM9 BIOS", &["dsi_bios9.bin"], &[65_536]),
            Self::DsiFirmware => ("Nintendo DSi firmware", &["dsi_firmware.bin"], &[131_072]),
            Self::DsiNand => ("Nintendo DSi NAND", &["dsi_nand.bin"], &[]),
            Self::Dreamcast => ("Dreamcast boot ROM", &["dc_boot.bin", "dc_bios.bin"], &[2_097_152]),
            Self::XboxBoot => ("MCPX Boot ROM", &["mcpx_1.0.bin"], &[512]),
            Self::XboxFlash => (
                "Xbox Flash ROM",
                &["complex_4627.bin"],
                &[262_144, 524_288, 1_048_576],
            ),
            Self::XboxDisk => ("Xbox HDD (QCOW2)", &["xbox_hdd.qcow2"], &[]),
            Self::Gba | Self::MgbaGba => ("Game Boy Advance BIOS", &["gba_bios.bin"], &[16_384]),
            Self::MgbaGb => ("Game Boy BIOS", &["gb_bios.bin"], &[256]),
            Self::MgbaGbc => ("Game Boy Color BIOS", &["gbc_bios.bin"], &[2304]),
            Self::Fds => (
                "Famicom Disk System BIOS",
                &["disksys.rom", "FdsBios.bin"],
                &[8_192],
            ),
        };
        Rule {
            kind: Some(self),
            label: label.into(),
            names: names.iter().map(|name| (*name).into()).collect(),
            sizes: sizes.into(),
            need,
        }
    }

    fn mgba_hash(self) -> Option<&'static str> {
        // Canonical boot ROM digests from Libretro's System.dat.
        match self {
            Self::MgbaGba => Some("300c20df6731a33952ded8c436f7f186d25d3492"),
            Self::MgbaGb => Some("4ed31ec6b0b175bb109c0eb5fd3d193da823339f"),
            Self::MgbaGbc => Some("1293d68bf9643bc4f36954c1e80e38f39864528d"),
            _ => None,
        }
    }
}

impl Rule {
    fn can_copy(&self) -> bool {
        !matches!(self.kind, Some(Firmware::Ps3 | Firmware::DsiNand))
    }

    fn matches_name(&self, path: &Path) -> bool {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if self.names.iter().any(|expected| {
            Path::new(expected)
                .file_name()
                .is_some_and(|expected| expected.eq_ignore_ascii_case(&name))
        }) {
            return true;
        }
        match self.kind {
            Some(Firmware::Ps1) => {
                matches!(ext.as_str(), "bin" | "rom")
                    && ["scph", "ps1", "ps-", "psxonpsp"]
                        .iter()
                        .any(|prefix| name.starts_with(prefix))
            }
            Some(Firmware::Ps2) => matches!(ext.as_str(), "bin" | "rom"),
            Some(Firmware::Ps3) => ext == "pup",
            Some(Firmware::XboxBoot) => {
                name.contains("mcpx") && matches!(ext.as_str(), "bin" | "rom")
            }
            Some(Firmware::XboxFlash) => {
                matches!(ext.as_str(), "bin" | "rom")
                    && (["xbox", "xemu", "complex", "cerbios"]
                        .iter().any(|prefix| name.starts_with(prefix))
                        || matches!(name.as_str(), "bios.bin" | "bios.rom" | "flash.bin" | "flash.rom"
                            | "flashrom.bin" | "flashrom.rom"))
            }
            Some(Firmware::XboxDisk) => ext == "qcow2",
            _ => false,
        }
    }

    fn validate(&self, path: &Path, trusted_name: bool) -> Validation {
        let mgba_hash = self.kind.and_then(Firmware::mgba_hash);
        if mgba_hash.is_none() && !trusted_name && !self.matches_name(path) {
            return Validation::Missing;
        }
        let Ok(file) = File::open(path) else {
            return Validation::Missing;
        };
        let Ok(meta) = file.metadata() else {
            return Validation::Missing;
        };
        let size = meta.len();
        if !meta.is_file() || size == 0 || !self.sizes.is_empty() && !self.sizes.contains(&size) {
            return Validation::Missing;
        }
        if let Some(expected) = mgba_hash {
            return if mgba_hash_matches(file.take(size + 1), size, expected) {
                Validation::Verified
            } else {
                Validation::Missing
            };
        }
        let verified = match self.kind {
            Some(Firmware::Ps3) => valid_pup(file, size),
            Some(Firmware::Ps2) => valid_ps2(file, size),
            Some(Firmware::XboxDisk) => return match xbox_disk_is_self_contained(file, size) {
                Some(true) => Validation::Verified,
                Some(false) if trusted_name => Validation::Candidate,
                _ => Validation::Missing,
            },
            Some(Firmware::Ps1) => return ps1_validation(path, file),
            _ => return Validation::Candidate,
        };
        if verified {
            Validation::Verified
        } else {
            Validation::Missing
        }
    }

    fn target_name(&self, source: &Path, exact: bool) -> Option<PathBuf> {
        if self.kind == Some(Firmware::XboxDisk) || self.kind.and_then(Firmware::mgba_hash).is_some() {
            return self
                .names
                .first()
                .and_then(|name| safe_relative(name))
                .map(Path::to_path_buf);
        }
        let name = source.file_name()?;
        let preferred = self.names.iter().find(|value| {
            Path::new(value)
                .file_name()
                .is_some_and(|expected| expected.eq_ignore_ascii_case(name))
        });
        match preferred {
            Some(value) => safe_relative(value).map(Path::to_path_buf),
            None if !exact => Some(PathBuf::from(name)),
            None => None,
        }
    }
}

#[cfg(windows)]
fn mgba_hash_matches(mut input: impl Read, size: u64, expected: &str) -> bool {
    use sha1::{Digest, Sha1};
    let mut data = Vec::new();
    input.read_to_end(&mut data).is_ok()
        && data.len() as u64 == size
        && format!("{:x}", Sha1::digest(&data)) == expected
}

#[cfg(not(windows))]
fn mgba_hash_matches(_input: impl Read, _size: u64, _expected: &str) -> bool {
    false
}

// Inspect the QCOW2 header and metadata layout without opening referenced files.
fn xbox_disk_is_self_contained(mut file: impl Read + Seek, length: u64) -> Option<bool> {
    let mut header = [0; 104];
    file.read_exact(&mut header).ok()?;
    if &header[..4] != b"QFI\xfb" { return None; }
    let field32 = |at| u32::from_be_bytes(header[at..at + 4].try_into().unwrap());
    let field64 = |at| u64::from_be_bytes(header[at..at + 8].try_into().unwrap());
    let version = field32(4);
    let cluster_bits = field32(20);
    if !matches!(version, 2 | 3) || !(9..=21).contains(&cluster_bits) { return None; }
    let cluster = 1u64 << cluster_bits;
    let backing_offset = field64(8);
    let backing_size = u64::from(field32(16));
    let crypt = field32(32);
    if backing_offset > 0 && (backing_size == 0 || backing_size > 1023 || backing_offset.checked_add(backing_size)? > cluster) {
        return None;
    }
    let header_end = if version == 2 { 72 } else { u64::from(field32(100)) };
    if (version == 3 && (header_end < 104 || header_end % 8 != 0 || field32(96) > 6))
        || header_end > cluster || length < cluster || crypt > 2 {
        return None;
    }
    let incompatible = if version == 3 { field64(72) } else { 0 };
    if incompatible & !31 != 0 { return None; }
    let compression = if header_end > 104 {
        let mut value = [0];
        file.read_exact(&mut value).ok()?;
        value[0]
    } else {
        0
    };
    if compression > 1 || (compression != 0) != (incompatible & 8 != 0) { return None; }
    let l2_entry_size = if incompatible & 16 == 0 {
        8
    } else if cluster_bits >= 14 {
        16
    } else {
        return None;
    };
    let l1_bytes = u64::from(field32(36)) * 8;
    let refcount_bytes = u64::from(field32(56)) * cluster;
    if l1_bytes > 32 * 1024 * 1024 || !(1..=8 * 1024 * 1024).contains(&refcount_bytes) {
        return None;
    }
    let virtual_size = field64(24);
    let coverage = (l1_bytes / 8) * (cluster / l2_entry_size) * cluster;
    if virtual_size == 0 || coverage < virtual_size { return None; }
    let l1 = field64(40);
    let refcounts = field64(48);
    if [l1, refcounts].iter().any(|offset| *offset < cluster || *offset % cluster != 0) {
        return None;
    }
    let l1_end = l1.checked_add(l1_bytes.div_ceil(cluster) * cluster)?;
    let refcounts_end = refcounts.checked_add(refcount_bytes)?;
    if l1.checked_add(l1_bytes)? > length || refcounts_end > length || (l1 < refcounts_end && refcounts < l1_end) {
        return None;
    }
    let snapshots = u64::from(field32(60));
    if snapshots != 0 {
        let offset = field64(64);
        let minimum_end = offset.checked_add(snapshots * 40)?;
        if snapshots > 65536 || offset < cluster || offset % cluster != 0
            || minimum_end > length || (offset < l1_end && l1 < minimum_end)
            || (offset < refcounts_end && refcounts < minimum_end) {
            return None;
        }
    }
    let mut independent = backing_offset == 0 && crypt == 0 && incompatible & !16 == 0
        && (version == 2 || field64(88) & 2 == 0);
    let extension_end = if backing_offset == 0 { cluster } else { backing_offset };
    let mut extensions = vec![0; extension_end.checked_sub(header_end)? as usize];
    file.seek(SeekFrom::Start(header_end)).ok()?;
    file.read_exact(&mut extensions).ok()?;
    let mut cursor = 0;
    while let Some(extension) = extensions.get(cursor..cursor + 8) {
        let kind = u32::from_be_bytes(extension[..4].try_into().unwrap());
        let size = u32::from_be_bytes(extension[4..].try_into().unwrap());
        if kind == 0 { return (size == 0).then_some(independent); }
        if matches!(kind, 0xe279_2aca | 0x0537_be77 | 0x4441_5441) { independent = false; }
        let padded = u64::from(size).div_ceil(8) * 8;
        if padded > (extensions.len() - cursor - 8) as u64 { return None; }
        cursor += 8 + padded as usize;
    }
    (cursor == extensions.len()).then_some(independent)
}

fn valid_pup(mut file: File, size: u64) -> bool {
    let mut header = [0u8; 48];
    if file.read_exact(&mut header).is_err() || &header[..8] != b"SCEUF\0\0\0" {
        return false;
    }
    let value = |offset| u64::from_be_bytes(header[offset..offset + 8].try_into().unwrap());
    let (count, head, bytes) = (value(24), value(32), value(40));
    (1..=1024).contains(&count)
        && head >= 48 + count * 64
        && bytes > 0
        && head.checked_add(bytes).is_some_and(|end| end <= size)
}

fn valid_ps2(file: File, size: u64) -> bool {
    // PCSX2 identifies dumps from RESET and ROMVER in the ROM directory.
    let mut bytes = Vec::new();
    if file.take(size + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 != size {
        return false;
    }
    let Some(start) = bytes
        .chunks_exact(16)
        .position(|row| row.starts_with(b"RESET\0"))
    else {
        return false;
    };
    let mut offset = 0usize;
    for row in bytes[start * 16..].chunks_exact(16).take(1024) {
        if row[0] == 0 {
            return false;
        }
        let length = u32::from_le_bytes(row[12..16].try_into().unwrap()) as usize;
        if row.starts_with(b"ROMVER\0") {
            return length >= 14
                && bytes
                    .get(offset..offset.saturating_add(14))
                    .is_some_and(|version| {
                        version[..4].iter().all(u8::is_ascii_digit)
                            && version[4].is_ascii_alphabetic()
                            && version[6..].iter().all(u8::is_ascii_digit)
                    });
        }
        offset = offset.saturating_add(length.div_ceil(16) * 16);
        if offset >= bytes.len() {
            return false;
        }
    }
    false
}

#[cfg(windows)]
fn ps1_validation(path: &Path, file: File) -> Validation {
    match ps1_identity(file) {
        Ok(Some(_)) => return Validation::Verified,
        Err(()) => return Validation::Missing,
        Ok(None) => {}
    }
    let rows = crate::emulation_catalog::console_by_id("ps1")
        .map(|ps1| ps1.bios)
        .unwrap_or_default();
    let name = path.file_name().unwrap_or_default();
    if rows.iter().any(|rule| {
        rule.filename
            .is_some_and(|expected| name.eq_ignore_ascii_case(expected))
    }) {
        return Validation::Missing;
    }
    Validation::Candidate
}

fn ps1_identity(file: File) -> Result<Option<&'static crate::emulation_catalog::BiosRequirement>, ()> {
    let mut data = Vec::new();
    if file.take(524_289).read_to_end(&mut data).is_err() || data.len() != 524_288 {
        return Err(());
    }
    let hash = format!("{:x}", Sha256::digest(&data));
    Ok(crate::emulation_catalog::console_by_id("ps1")
        .and_then(|ps1| ps1.bios.iter().find(|rule| rule.sha256 == Some(hash.as_str()))))
}

#[cfg(not(windows))]
fn ps1_validation(_path: &Path, _file: File) -> Validation {
    Validation::Candidate
}

fn safe_relative(value: &str) -> Option<&Path> {
    let path = Path::new(value);
    (value.len() <= 240
        && !value.is_empty()
        && !value.contains(':')
        && !value.chars().any(char::is_control)
        && !path.is_absolute()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_))))
    .then_some(path)
}

type Values = HashMap<String, String>;

fn config(path: &Path) -> Option<Values> {
    let mut contents = String::new();
    File::open(path)
        .ok()?
        .take(1_048_577)
        .read_to_string(&mut contents)
        .ok()?;
    if contents.len() > 1_048_576 {
        return None;
    }
    let mut result = HashMap::new();
    let mut section = "";
    for line in contents
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
    {
        if line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(header) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            section = header.trim();
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim().trim_matches(['"', '\'']);
            let key = if section.is_empty() {
                key.trim().to_owned()
            } else {
                format!("{section}.{}", key.trim())
            };
            result.insert(key.to_ascii_lowercase(), value.into());
        }
    }
    Some(result)
}

fn configured_path(path: &Path, options: &Values, key: &str) -> Option<PathBuf> {
    let value = options.get(key)?;
    if value.is_empty()
        || value.eq_ignore_ascii_case("default")
        || value.chars().any(char::is_control)
    {
        return None;
    }
    let path = path.join(value.replace("\\\\", "\\"));
    local_syntax(&path).then_some(path)
}

fn retroarch_path(parent: &Path, value: &str) -> Option<PathBuf> {
    if value.is_empty() || value == "default" || value.chars().any(char::is_control) { return None; }
    let path = if let Some(relative) = value.strip_prefix(":\\").or_else(|| value.strip_prefix(":/")) {
        parent.join(relative)
    } else if let Some(relative) = value.strip_prefix("~\\").or_else(|| value.strip_prefix("~/")) {
        env_directory("HOME", relative)?
    } else {
        parent.join(value)
    };
    local_syntax(&path).then_some(path)
}

fn retroarch_read_options(path: &Path) -> Option<Values> {
    let input = local(path.to_str()?).filter(|file| file.is_file())?;
    let mut contents = String::new();
    File::open(input).ok()?.take(1_048_577).read_to_string(&mut contents).ok()?;
    if contents.len() > 1_048_576 { return None; }
    let mut values = Values::new();
    for line in contents.trim_start_matches('\u{feff}').lines().map(str::trim) {
        // An include can define a higher-priority setting than one in this file.
        if line.starts_with("#include ") { return None; }
        let Some((key, raw)) = line.split_once('=') else { continue; };
        let trimmed_key = key.trim_end_matches(|character: char| character.is_ascii_whitespace());
        if trimmed_key == key { continue; }
        let key = trimmed_key;
        if !matches!(key, "system_directory" | "systemfiles_in_content_dir" |
            "rgui_config_directory" | "auto_overrides_enable" | "libretro_path" | "libretro_info_path") {
            continue;
        }
        let raw = raw.trim();
        let value = match raw.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"')?.0,
            None => raw.split(|character: char| character.is_whitespace() || character == '#').next()?,
        };
        values.entry(key.to_owned()).or_insert_with(|| value.to_owned());
    }
    Some(values)
}

fn retroarch_options(parent: &Path, context: &BiosContext) -> Option<(Values, PathBuf)> {
    let mut base = None;
    let mut append = None;
    let mut args = context.arguments.as_deref().unwrap_or_default().iter()
        .map(String::as_str).take_while(|argument| *argument != "--");
    while let Some(argument) = args.next() {
        match argument {
            "-c" | "--config" => base = Some(args.next()?),
            "--appendconfig" => append = Some(args.next()?),
            "-L" | "--libretro" | "--set-shader" => { args.next()?; }
            _ => {
                if let Some(value) = argument.strip_prefix("--config=").or_else(|| argument.strip_prefix("-c")) {
                    base = Some(value);
                } else if let Some(value) = argument.strip_prefix("--appendconfig=") {
                    append = Some(value);
                }
            }
        }
    }
    let config_file = if let Some(base) = base {
        if base.is_empty() { return None; }
        parent.join(base)
    } else {
        let beside_executable = parent.join("retroarch.cfg");
        env_directory("APPDATA", "retroarch.cfg")
            .filter(|_| !beside_executable.exists())
            .filter(|file| file.exists())
            .unwrap_or(beside_executable)
    };
    let mut values = if base.is_some() || config_file.exists() {
        retroarch_read_options(&config_file)?
    } else {
        Values::new()
    };
    for file in append.into_iter().flat_map(|list| list.split('|')).filter(|file| !file.is_empty()) {
        values.extend(retroarch_read_options(&parent.join(file))?);
    }
    Some((values, config_file))
}

fn retroarch_has_content_overrides(root: &Path) -> bool {
    let Ok(directories) = fs::read_dir(root) else { return root.exists(); };
    directories.flatten().any(|entry| {
        if !entry.path().is_dir() { return false; }
        fs::read_dir(entry.path()).map_or(true, |files| files.flatten().any(|file| {
            file.path().extension().is_some_and(|suffix| suffix.eq_ignore_ascii_case("cfg"))
        }))
    })
}

fn retroarch_firmware_folder(
    executable: &str, folder: Option<&str>, context: &BiosContext,
) -> Option<(PathBuf, FolderKind)> {
    let parent = executable_parent(executable)?;
    let (options, config_file) = retroarch_options(&parent, context)?;
    let enabled = |key| options.get(key).is_some_and(|value| matches!(value.as_str(), "true" | "1"));
    if enabled("systemfiles_in_content_dir") { return None; }
    if !options.get("auto_overrides_enable").is_some_and(|value| matches!(value.as_str(), "false" | "0")) {
        let config_root = match options.get("rgui_config_directory").map(String::as_str) {
            Some("" | "default") => config_file.parent()?.to_path_buf(),
            Some(value) => retroarch_path(&parent, value)?,
            None => parent.join("config"),
        };
        if retroarch_has_content_overrides(&config_root) { return None; }
    }
    if let Some(value) = std::env::var_os("LIBRETRO_SYSTEM_DIRECTORY") {
        let path = parent.join(value.to_str()?);
        if value.is_empty() || value == "default" || !local_syntax(&path) { return None; }
        return folder_candidate(path).map(|path| (path, FolderKind::Configured));
    }
    if let Some(folder) = folder {
        return local(folder).filter(|path| path.is_dir()).map(|path| (path, FolderKind::Chosen));
    }
    match options.get("system_directory") {
        Some(value) => folder_candidate(retroarch_path(&parent, value)?).map(|path| (path, FolderKind::Configured)),
        None => folder_candidate(parent.join("system")).map(|path| (path, FolderKind::Default)),
    }
}

fn core_rules(executable: &str, context: &BiosContext) -> Option<Vec<Rule>> {
    use Firmware::*;
    let parent = executable_parent(executable)?;
    let options = retroarch_options(&parent, context).map(|(options, _)| options).unwrap_or_default();
    let core = context
        .core
        .as_deref()
        .filter(|core| !core.is_empty())
        .map(PathBuf::from)
        .or_else(|| retroarch_path(&parent, options.get("libretro_path")?))?;
    let stem = core.file_stem()?.to_str()?.to_ascii_lowercase();
    if !stem.ends_with("_libretro")
        || !stem
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return None;
    }
    let info_dir = std::env::var_os("LIBRETRO_DIRECTORY").map(|path| parent.join(path))
        .filter(|path| local_syntax(path))
        .or_else(|| options.get("libretro_info_path").and_then(|value| retroarch_path(&parent, value)))
        .unwrap_or_else(|| parent.join("info"));
    if let Some(info) = config(&info_dir.join(format!("{stem}.info"))) {
        let count = match info.get("firmware_count") {
            Some(value) => value.parse::<usize>().ok()?,
            None => 0,
        };
        if count > 48 {
            return None;
        }
        let mut rules = Vec::with_capacity(count);
        for index in 0..count {
            let name = info.get(&format!("firmware{index}_path"))?;
            safe_relative(name)?;
            let fds_file = matches!(stem.as_str(), "fceumm_libretro" | "mesen_libretro") &&
                Path::new(name).file_name().and_then(|part| part.to_str()).is_some_and(|part| part.eq_ignore_ascii_case("disksys.rom"));
            if fds_file && context.platform.as_deref() == Some("nes") { continue; }
            let need = match info
                .get(&format!("firmware{index}_opt"))
                .map(String::as_str)
            {
                _ if fds_file && context.platform.as_deref() == Some("fds") => Need::Required,
                Some("true") => Need::Optional,
                None | Some("false") => Need::Required,
                _ => return None,
            };
            let known = [
                Ps1,
                Ds7,
                Ds9,
                DsFirmware,
                Dsi7,
                Dsi9,
                DsiFirmware,
                DsiNand,
                Dreamcast,
                Gba,
                Fds,
            ]
            .into_iter()
            .map(|kind| kind.rule(need))
            .find(|rule| {
                rule.names
                    .iter()
                    .any(|example| Path::new(example).file_name() == Path::new(name).file_name())
            });
            let base = known.unwrap_or_else(|| Rule {
                kind: None,
                label: String::new(),
                names: Vec::new(),
                sizes: Vec::new(),
                need,
            });
            rules.push(Rule {
                label: info
                    .get(&format!("firmware{index}_desc"))
                    .filter(|text| text.len() <= 240)
                    .cloned()
                    .unwrap_or_else(|| name.clone()),
                names: vec![name.clone()],
                ..base
            });
        }
        return Some(rules);
    }

    match stem.as_str() {
        "mgba_libretro" => Some(vec![Gba.rule(Need::Optional)]),
        "mesen_libretro" | "fceumm_libretro" if context.platform.as_deref() == Some("fds") => {
            let mut fds = Fds.rule(Need::Required);
            fds.names.truncate(1);
            Some(vec![fds])
        }
        "mesen_libretro" | "fceumm_libretro" if context.platform.as_deref() == Some("nes") => {
            Some(Vec::new())
        }
        _ => None,
    }
}

fn rules(preset: &str, executable: &str, context: &BiosContext, melon: Option<&MelonConfig>) -> (Need, Vec<Rule>) {
    use Firmware::*;
    use Need::{Conditional, Optional, Required};
    let platform = context.platform.as_deref();
    match preset {
        "pcsx2" => (Required, vec![Ps2.rule(Required)]),
        "duckstation" => (Required, vec![Ps1.rule(Required)]),
        "rpcs3" => (Required, vec![Ps3.rule(Required)]),
        "xemu" => (
            Required,
            vec![
                XboxBoot.rule(Required),
                XboxFlash.rule(Required),
                XboxDisk.rule(Required),
            ],
        ),
        "melonds" if melon.is_some_and(|profile| profile.dsi) => {
            let external = melon.is_some_and(|profile| profile.enabled);
            let mut required = vec![
                Dsi7.rule(Required),
                Dsi9.rule(Required),
                DsiFirmware.rule(if external { Required } else { Optional }),
                DsiNand.rule(Required),
            ];
            if external {
                required.extend([Ds7.rule(Required), Ds9.rule(Required)]);
            }
            (Required, required)
        }
        "melonds" if platform == Some("dsi") => (
            Conditional,
            vec![
                Dsi7.rule(Conditional),
                Dsi9.rule(Conditional),
                DsiFirmware.rule(Conditional),
                DsiNand.rule(Conditional),
            ],
        ),
        "melonds" => {
            let need = if melon.is_some_and(|profile| profile.enabled) { Required } else { Optional };
            (need, vec![Ds7.rule(need), Ds9.rule(need), DsFirmware.rule(need)])
        }
        "flycast" => (Optional, vec![Dreamcast.rule(Optional)]),
        "mgba" => (
            Optional,
            match platform {
                Some("gba") => vec![MgbaGba.rule(Optional)],
                Some("gb") => vec![MgbaGb.rule(Optional)],
                Some("gbc") => vec![MgbaGbc.rule(Optional)],
                _ => Vec::from([MgbaGba, MgbaGb, MgbaGbc].map(|firmware| firmware.rule(Optional))),
            },
        ),
        "mesen" if platform == Some("fds") => (Required, vec![Fds.rule(Required)]),
        "mesen" if platform == Some("nes") => (Need::None, Vec::new()),
        "mesen" => (Conditional, vec![Fds.rule(Conditional)]),
        "retroarch" => match core_rules(executable, context) {
            Some(rules) if rules.iter().any(|rule| rule.need == Required) => (Required, rules),
            Some(rules) if rules.is_empty() => (Need::None, rules),
            Some(rules) => (Optional, rules),
            None => (Conditional, Vec::new()),
        },
        "dolphin" if platform != Some("wii") => (Optional, Vec::new()),
        "mame" | "custom" => (Conditional, Vec::new()),
        _ => (Need::None, Vec::new()),
    }
}

fn local_syntax(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    path.is_absolute()
        && raw.len() <= 4096
        && !raw.chars().any(char::is_control)
        && !(cfg!(windows) && raw.starts_with(r"\\"))
}

fn local(raw: &str) -> Option<PathBuf> {
    let path = Path::new(raw);
    if !local_syntax(path) {
        return None;
    }
    let canonical = path.canonicalize().ok()?;
    let path = PathBuf::from(crate::library::real_path(&canonical.to_string_lossy()));
    local_syntax(&path).then_some(path)
}

fn executable_parent(executable: &str) -> Option<PathBuf> {
    let executable = local(executable).filter(|path| {
        path.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    })?;
    executable.parent().map(Path::to_path_buf)
}

fn env_directory(name: &str, relative: &str) -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os(name)?);
    local_syntax(&root).then(|| root.join(relative))
}

fn folder_candidate(path: PathBuf) -> Option<PathBuf> {
    if let Some(directory) = local(path.to_str()?).filter(|path| path.is_dir()) {
        return Some(directory);
    }
    if path.exists() {
        return None;
    }
    let parent = local(path.parent()?.to_str()?).filter(|path| path.is_dir())?;
    Some(parent.join(path.file_name()?))
}

fn mgba_data_directory(
    parent: &Path,
    roaming_appdata: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    if parent.join("portable.ini").is_file() {
        Some(parent.to_path_buf())
    } else {
        roaming_appdata().map(|root| root.join("mGBA"))
    }
}

#[cfg(windows)]
fn windows_known_directory(folder: &windows_sys::core::GUID) -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr};
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::SHGetKnownFolderPath,
    };
    let mut path = ptr::null_mut();
    let status = unsafe { SHGetKnownFolderPath(folder, 0, ptr::null_mut(), &mut path) };
    if path.is_null() {
        return None;
    }
    let result = if status >= 0 {
        (0..32768)
            .find(|&index| unsafe { *path.add(index) == 0 })
            .map(|length| {
                PathBuf::from(OsString::from_wide(unsafe {
                    std::slice::from_raw_parts(path, length)
                }))
            })
    } else {
        None
    };
    unsafe { CoTaskMemFree(path.cast()) };
    result
}

#[cfg(windows)]
fn roaming_appdata() -> Option<PathBuf> {
    windows_known_directory(&windows_sys::Win32::UI::Shell::FOLDERID_RoamingAppData)
}

#[cfg(not(windows))]
fn roaming_appdata() -> Option<PathBuf> {
    None
}

fn pcsx2_data_directory(parent: &Path) -> PathBuf {
    let portable = parent.join("portable.txt");
    if portable.is_file() || parent.join("portable.ini").is_file() {
        let relative = read_firmware_config(&portable, PCSX2_FIRMWARE_CONFIG).ok().flatten().unwrap_or_default();
        return parent.join(relative.trim());
    }
    #[cfg(windows)]
    if let Some(documents) = windows_known_directory(&windows_sys::Win32::UI::Shell::FOLDERID_Documents) {
        return documents.join("PCSX2");
    }
    parent.to_owned()
}

const PCSX2_FIRMWARE_CONFIG: &str = "Could not configure the PlayStation 2 BIOS";

struct Pcsx2FirmwareConfig {
    ini: PathBuf,
    text: Option<String>,
    folder: Option<String>,
    selected: Option<String>,
}

impl Pcsx2FirmwareConfig {
    fn read(root: &Path) -> Result<Self, &'static str> {
        if !local_syntax(root) { return Err(PCSX2_FIRMWARE_CONFIG); }
        let ini = root.join("inis/PCSX2.ini");
        let text = read_firmware_config(&ini, PCSX2_FIRMWARE_CONFIG)?;
        let data = text.as_deref().unwrap_or_default();
        let folder = optional_windows_value(data, "Folders", "Bios").ok_or(PCSX2_FIRMWARE_CONFIG)?.map(str::to_owned);
        let selected = optional_windows_value(data, "Filenames", "BIOS").ok_or(PCSX2_FIRMWARE_CONFIG)?.map(str::to_owned);
        Ok(Self { ini, text, folder, selected })
    }

    fn bios_directory(&self, root: &Path) -> Option<(PathBuf, FolderKind)> {
        let (path, kind) = match &self.folder {
            Some(folder) => (root.join(folder), FolderKind::Configured),
            None => (root.join("bios"), FolderKind::Default),
        };
        local_syntax(&path).then(|| folder_candidate(path)).flatten().map(|directory| (directory, kind))
    }

    fn selected_file(&self, dir: &Path) -> Result<Option<PathBuf>, &'static str> {
        let Some(name) = self.selected.as_deref().filter(|name| !name.is_empty()) else { return Ok(None); };
        let relative = safe_relative(name).ok_or(PCSX2_FIRMWARE_CONFIG)?;
        let file = dir.join(relative);
        Ok(file.is_file().then_some(file))
    }

    fn selection_change(&self, dir: &Path, target: &Path) -> Result<Option<String>, &'static str> {
        let Some(text) = &self.text else { return Ok(None); };
        if optional_windows_value(text, "UI", "SettingsVersion") != Some(Some("1")) {
            return Ok(None);
        }
        let rule = Firmware::Ps2.rule(Need::Required);
        if let Some(selected) = self.selected_file(dir)? {
            if local(selected.to_str().ok_or(PCSX2_FIRMWARE_CONFIG)?)
                .is_some_and(|path| path.starts_with(dir) && rule.validate(&path, true) == Validation::Verified) {
                return Ok(None);
            }
        }
        let filename = target.file_name().and_then(|name| name.to_str()).ok_or(PCSX2_FIRMWARE_CONFIG)?;
        let mut next = text.clone();
        set_or_add_windows(&mut next, "Filenames", "BIOS", filename).ok_or(PCSX2_FIRMWARE_CONFIG)?;
        Ok(Some(next))
    }
}

fn duckstation_data_directory(parent: &Path) -> Option<PathBuf> {
    if parent.join("portable.txt").is_file() || parent.join("settings.ini").is_file() {
        return Some(parent.to_owned());
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::{FOLDERID_Documents, FOLDERID_LocalAppData};
        if let Some(documents) = windows_known_directory(&FOLDERID_Documents) {
            let existing = documents.join("DuckStation");
            if existing.is_dir() {
                return Some(existing);
            }
        }
        windows_known_directory(&FOLDERID_LocalAppData).map(|local| local.join("DuckStation"))
    }
    #[cfg(not(windows))]
    None
}

const DUCKSTATION_BIOS: &str = COPY_ERROR;
const DUCKSTATION_REGIONS: [(&str, &str); 3] = [
    ("PathNTSCJ", "japan"),
    ("PathNTSCU", "north-america"),
    ("PathPAL", "europe"),
];

struct DuckStationFirmwareConfig {
    ini: PathBuf,
    text: Option<String>,
}

impl DuckStationFirmwareConfig {
    fn read(executable: &str) -> Result<Option<Self>, &'static str> {
        let Some(root) = executable_parent(executable).and_then(|parent| duckstation_data_directory(&parent)) else {
            return Ok(None);
        };
        if !local_syntax(&root) { return Err(DUCKSTATION_BIOS); }
        let ini = root.join("settings.ini");
        let text = read_firmware_config(&ini, DUCKSTATION_BIOS)?;
        Ok(Some(Self { ini, text }))
    }

    fn value(&self, key: &str) -> Result<Option<&str>, &'static str> {
        let value = optional_exact_value(self.text.as_deref().unwrap_or_default(), "BIOS", key)
            .ok_or(DUCKSTATION_BIOS)?;
        Ok(value.map(|value| value.strip_prefix('"').and_then(|inside| inside.strip_suffix('"')).unwrap_or(value))
            .filter(|value| !value.is_empty()))
    }

    fn bios_directory(&self) -> Result<Option<(PathBuf, FolderKind)>, &'static str> {
        let root = self.ini.parent().ok_or(DUCKSTATION_BIOS)?;
        let (path, kind) = match self.value("SearchDirectory")? {
            Some(folder) => (root.join(folder), FolderKind::Configured),
            None => (root.join("bios"), FolderKind::Default),
        };
        Ok(local_syntax(&path).then(|| folder_candidate(path)).flatten().map(|directory| (directory, kind)))
    }

    fn validation(&self, directory: &Path) -> Result<Validation, &'static str> {
        let mut automatic = false;
        let mut explicit = None;
        for (key, _) in DUCKSTATION_REGIONS {
            let Some(name) = self.value(key)? else {
                automatic = true;
                continue;
            };
            let state = duckstation_selected(directory, name);
            if state == Validation::Missing { return Ok(state); }
            explicit = Some(explicit.map_or(state, |previous: Validation| previous.min(state)));
        }
        if !automatic { return Ok(explicit.unwrap_or(Validation::Missing)); }
        let detected = fs::read_dir(directory).into_iter().flatten().filter_map(Result::ok)
            .filter_map(|entry| local(entry.path().to_str()?))
            .filter(|file| file.parent() == Some(directory))
            .map(|file| duckstation_bios_file(&file)).max().unwrap_or(Validation::Missing);
        Ok(explicit.map_or(detected, |state| state.min(detected)))
    }

    fn selection_change(self, directory: &Path, plan: &BTreeMap<PathBuf, PathBuf>) -> Result<Option<BiosSelection>, &'static str> {
        let Some(original) = &self.text else { return Ok(None); };
        let mut next = original.clone();
        let mut files = Vec::new();
        for (key, region) in DUCKSTATION_REGIONS {
            let Some(selected) = self.value(key)? else { continue; };
            if duckstation_selected(directory, selected) != Validation::Missing { continue; }
            let supplied = plan.iter().find(|(_, source)| {
                File::open(source).ok().and_then(|file| ps1_identity(file).ok().flatten())
                    .is_some_and(|identity| identity.region == Some(region))
            });
            let Some((target, source)) = supplied else { continue; };
            let name = target.file_name().and_then(|name| name.to_str()).ok_or(DUCKSTATION_BIOS)?;
            set_exact_filename(&mut next, "BIOS", key, name).ok_or(DUCKSTATION_BIOS)?;
            if exact_value(&next, "BIOS", key) != Some(name) { return Err(DUCKSTATION_BIOS); }
            files.push((target.to_owned(), source.to_owned()));
        }
        if files.is_empty() { return Ok(None); }
        BiosSelection::new(self.ini, self.text, next, files, DUCKSTATION_BIOS).map(Some)
    }
}

fn duckstation_selected(directory: &Path, name: &str) -> Validation {
    let Some(relative) = safe_relative(name) else { return Validation::Candidate; };
    let Some(file) = local(directory.join(relative).to_str().unwrap_or_default()) else {
        return Validation::Missing;
    };
    if file.starts_with(directory) { duckstation_bios_file(&file) } else { Validation::Candidate }
}

fn duckstation_bios_file(file: &Path) -> Validation {
    let Ok(input) = File::open(file) else { return Validation::Missing; };
    match input.metadata().ok().filter(|metadata| metadata.is_file()).map(|metadata| metadata.len()) {
        Some(0x80000) => match ps1_identity(input) {
            Ok(Some(_)) => Validation::Verified,
            Ok(None) => Validation::Candidate,
            Err(()) => Validation::Missing,
        },
        Some(0x400000 | 0x3e66f0) => Validation::Candidate,
        _ => Validation::Missing,
    }
}

fn default_folder(preset: &str, executable: &str) -> Option<(PathBuf, FolderKind)> {
    let parent = executable_parent(executable)?;
    let in_documents = |suffix| env_directory("USERPROFILE", suffix);
    let subfolder;
    let root = match preset {
        "mgba" => {
            return folder_candidate(mgba_data_directory(&parent, roaming_appdata)?)
                .map(|path| (path, FolderKind::Default))
        }
        "pcsx2" => {
            let root = pcsx2_data_directory(&parent);
            return Pcsx2FirmwareConfig::read(&root).ok()?.bios_directory(&root);
        }
        "duckstation" => {
            return DuckStationFirmwareConfig::read(executable).ok()??.bios_directory().ok()?;
        }
        "xemu" => {
            subfolder = "bios";
            parent
        }
        "melonds" => {
            subfolder = "bios";
            melon_config_path(executable)?.0.parent()?.to_path_buf()
        }
        "flycast" => {
            subfolder = "data";
            parent
        }
        "mesen" => {
            subfolder = "Firmware";
            if parent.join("settings.json").is_file() {
                parent
            } else {
                in_documents("Documents/Mesen2")?
            }
        }
        _ => return None,
    };
    folder_candidate(root.join(subfolder)).map(|directory| (directory, FolderKind::Default))
}

#[derive(PartialEq, Eq)]
struct XemuSettingsPath {
    root: PathBuf,
    file: PathBuf,
}

fn xemu_settings_path(
    directory: &Path,
    arguments: &[String],
    appdata: impl FnOnce() -> Option<PathBuf>,
) -> Option<XemuSettingsPath> {
    let mut remaining = arguments.iter();
    let mut requested = None;
    let mut dvd = false;
    while let Some(argument) = remaining.next() {
        match argument.as_str() {
            "-config_path" if requested.is_none() => {
                requested = Some(remaining.next().filter(|path| !path.is_empty() && !path.starts_with('-'))?);
            }
            "-dvd_path" if !dvd => {
                remaining.next().filter(|path| !path.is_empty() && !path.starts_with('-'))?;
                dvd = true;
            }
            "-full-screen" | "--full-screen" | "-snapshot" | "--snapshot" => {}
            // Other QEMU options can replace the firmware or disk chosen in this file.
            _ => return None,
        }
    }
    if let Some(requested) = requested {
        if requested.contains(['{', '}']) { return None; }
        let file = directory.join(requested);
        let root = local(file.parent()?.to_str()?).filter(|path| path.is_dir())?;
        let file = root.join(file.file_name()?);
        return Some(XemuSettingsPath { root, file });
    }
    let portable = directory.join("xemu.toml");
    if portable.is_file() && File::open(&portable).is_ok() {
        return Some(XemuSettingsPath { root: directory.to_owned(), file: portable });
    }
    let root = local(appdata()?.to_str()?).filter(|path| path.is_dir())?;
    let file = root.join("xemu/xemu/xemu.toml");
    Some(XemuSettingsPath { root, file })
}

struct XemuFirmwareConfig {
    target: XemuSettingsPath,
    text: Option<String>,
    files: BTreeMap<&'static str, PathBuf>,
}

impl XemuFirmwareConfig {
    fn uses_supplied_file(&self, source: &Path) -> bool {
        self.files.values().any(|file| file.starts_with(source))
    }
}

fn xemu_firmware_config(executable: &str, arguments: &[String]) -> Option<XemuFirmwareConfig> {
    let directory = executable_parent(executable)?;
    if !Path::new(executable).file_name()?.eq_ignore_ascii_case("xemu.exe") { return None; }
    let target = xemu_settings_path(&directory, arguments, roaming_appdata)?;
    let text = read_firmware_config(&target.file, XEMU_CONFIG).ok()?;
    let document = text.as_deref().unwrap_or("").parse::<toml_edit::DocumentMut>().ok()?;
    let mut files = BTreeMap::new();
    if let Some(sys) = document.get("sys") {
        if let Some(settings) = sys.as_table_like()?.get("files") {
            let settings = settings.as_table_like()?;
            for (key, label) in [("bootrom_path", "MCPX Boot ROM"), ("flashrom_path", "Xbox Flash ROM"),
                ("hdd_path", "Xbox HDD (QCOW2)")] {
                if let Some(value) = settings.get(key) {
                    let value = value.as_str()?;
                    if value.is_empty() { continue; }
                    let path = directory.join(value);
                    if let Some(path) = local(path.to_str()?).filter(|path| path.is_file()) {
                        files.insert(label, path);
                    }
                }
            }
        }
    }
    Some(XemuFirmwareConfig { target, text, files })
}

pub(crate) fn log_launch_firmware(
    id: &str, preset: &str, executable: &str, args: &[String], platform: Option<&str>, managed: bool,
) {
    if preset == "xemu" {
        if let Some(config) = xemu_firmware_config(executable, args) {
            for label in ["MCPX Boot ROM", "Xbox Flash ROM", "Xbox HDD (QCOW2)"] {
                let found = config.files.contains_key(label);
                crate::log::emulation(if found { "INFO" } else { "WARN" }, "firmware", id,
                    format_args!("xemu {label}: {}", if found { "found" } else { "missing" }));
            }
        } else {
            crate::log::emulation("WARN", "firmware", id, format_args!("xemu native firmware settings could not be verified"));
        }
    } else if matches!(preset, "melonds" | "flycast" | "mgba") || !managed && matches!(preset, "pcsx2" | "duckstation") {
        let context = BiosContext { platform: platform.map(str::to_owned), ..Default::default() };
        match inspect(preset, executable, None, &context) {
            Ok(status) => for entry in status.requirements {
                crate::log::emulation(if entry.found || entry.need != Need::Required { "INFO" } else { "WARN" },
                    "firmware", id, format_args!("{preset} {}: {:?}", entry.label, entry.validation));
            },
            Err(_) => crate::log::emulation("WARN", "firmware", id, format_args!("{preset} BIOS settings could not be verified")),
        }
    }
}

pub(crate) fn prepare_xemu_first_start(
    directory: &Path,
    document: &mut toml_edit::DocumentMut,
) -> Result<bool, &'static str> {
    if document.get("general").and_then(toml_edit::Item::as_table_like)
        .and_then(|table| table.get("show_welcome")).is_some()
    {
        return Ok(false);
    }
    let Some(files) = document.get("sys").and_then(toml_edit::Item::as_table_like)
        .and_then(|sys| sys.get("files")).and_then(toml_edit::Item::as_table_like)
    else { return Ok(false); };
    for (key, kind) in [("bootrom_path", Firmware::XboxBoot),
        ("flashrom_path", Firmware::XboxFlash), ("hdd_path", Firmware::XboxDisk)]
    {
        let path = files.get(key).and_then(toml_edit::Item::as_str)
            .filter(|value| !value.is_empty())
            .and_then(|value| local(directory.join(value).to_str()?));
        let minimum = if kind == Firmware::XboxDisk { Validation::Verified } else { Validation::Candidate };
        if !path.is_some_and(|path| kind.rule(Need::Required).validate(&path, true) >= minimum) {
            return Ok(false);
        }
    }
    table_at(document.as_table_mut(), "general")?.insert("show_welcome", toml_edit::value(false));
    Ok(true)
}

fn xemu_key(kind: Option<Firmware>) -> Option<&'static str> {
    match kind? {
        Firmware::XboxBoot => Some("bootrom_path"),
        Firmware::XboxFlash => Some("flashrom_path"),
        Firmware::XboxDisk => Some("hdd_path"),
        _ => None,
    }
}

const MELONDS_CONFIG: &str = "Could not update the melonDS firmware configuration";
const MELONDS_DSI: &str = "Configure DSi firmware and NAND in melonDS";
const MELONDS_BOOT: &str = "This Nintendo DS firmware requires direct boot";

#[derive(Clone, Copy)]
enum MelonFormat {
    Toml,
    Legacy,
}

struct MelonConfig {
    path: PathBuf,
    format: MelonFormat,
    text: String,
    direct_boot: bool,
    dsi: bool,
    enabled: bool,
    files: BTreeMap<&'static str, PathBuf>,
}

const MELON_DS: [(Firmware, &str); 3] = [
    (Firmware::Ds7, "BIOS7Path"),
    (Firmware::Ds9, "BIOS9Path"),
    (Firmware::DsFirmware, "FirmwarePath"),
];
const MELON_DSI: [(Firmware, &str, &str); 4] = [
    (Firmware::Dsi7, "BIOS7Path", "DSiBIOS7Path"),
    (Firmware::Dsi9, "BIOS9Path", "DSiBIOS9Path"),
    (Firmware::DsiFirmware, "FirmwarePath", "DSiFirmwarePath"),
    (Firmware::DsiNand, "NANDPath", "DSiNANDPath"),
];

fn melon_config_path(executable: &str) -> Option<(PathBuf, MelonFormat)> {
    let parent = executable_parent(executable)?;
    if !Path::new(executable)
        .file_name()?
        .eq_ignore_ascii_case("melonds.exe")
    {
        return None;
    }
    let in_directory = |folder: PathBuf| {
        let modern = folder.join("melonDS.toml");
        let legacy = folder.join("melonDS.ini");
        if modern.is_file() {
            Some((modern, MelonFormat::Toml))
        } else if legacy.is_file() {
            Some((legacy, MelonFormat::Legacy))
        } else {
            None
        }
    };

    let portable = parent.join("portable");
    if portable.is_dir() {
        return in_directory(portable);
    }
    let beside = in_directory(parent);
    let installed = env_directory("LOCALAPPDATA", "melonDS/melonDS").and_then(in_directory);
    // The modern Windows build may target the executable or the Qt user directory.
    // With evidence in both locations the actual path cannot be inferred from the exe.
    match (beside, installed) {
        (Some(left), Some(right)) if left.0 == right.0 => Some(left),
        (Some(value), None) | (None, Some(value)) => Some(value),
        _ => None,
    }
}

fn melon_legacy_fields(text: &str) -> Result<BTreeMap<&str, &str>, &'static str> {
    let mut result = BTreeMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let known = ["ExternalBIOSEnable", "DirectBoot", "ConsoleType"].contains(&key)
            || MELON_DS.iter().any(|(_, name)| key == *name)
            || MELON_DSI.iter().any(|(_, _, legacy)| key == *legacy);
        if known && result.insert(key, value).is_some() {
            return Err(MELONDS_CONFIG);
        }
    }
    Ok(result)
}

fn melon_config(executable: &str) -> Result<Option<MelonConfig>, &'static str> {
    let Some((path, format)) = melon_config_path(executable) else {
        return Ok(None);
    };
    let parent = path.parent().ok_or(MELONDS_CONFIG)?;
    let canonical = local(path.to_str().ok_or(MELONDS_CONFIG)?).ok_or(MELONDS_CONFIG)?;
    let expected = local(parent.to_str().ok_or(MELONDS_CONFIG)?).ok_or(MELONDS_CONFIG)?;
    if canonical.parent() != Some(&expected) {
        return Err(MELONDS_CONFIG);
    }
    let text = read_firmware_config(&canonical, MELONDS_CONFIG)?.ok_or(MELONDS_CONFIG)?;
    let mut files = BTreeMap::new();
    let mut record = |label: &str, value: &str| {
        if value.is_empty() || value.chars().any(char::is_control) {
            return;
        }
        if let Some(candidate) = expected
            .join(value)
            .to_str()
            .and_then(local)
            .filter(|path| path.is_file())
        {
            let label = melon_label(label);
            if let Some(label) = label {
                files.insert(label, candidate);
            }
        }
    };
    let (direct_boot, dsi, enabled) = match format {
        MelonFormat::Toml => {
            let settings = text
                .parse::<toml_edit::DocumentMut>()
                .map_err(|_| MELONDS_CONFIG)?;
            let table_value = |table: &str, key: &str| settings.get(table)?.get(key);
            for (_, key) in MELON_DS {
                if let Some(value) = table_value("DS", key).and_then(toml_edit::Item::as_str) {
                    record(key, value);
                }
            }
            for (_, key, legacy) in MELON_DSI {
                if let Some(value) = table_value("DSi", key).and_then(toml_edit::Item::as_str) {
                    record(legacy, value);
                }
            }
            (
                table_value("Emu", "DirectBoot")
                    .and_then(toml_edit::Item::as_bool)
                    .unwrap_or(true),
                table_value("Emu", "ConsoleType").and_then(toml_edit::Item::as_integer) == Some(1),
                table_value("Emu", "ExternalBIOSEnable")
                    .and_then(toml_edit::Item::as_bool)
                    .unwrap_or(false),
            )
        }
        MelonFormat::Legacy => {
            let settings = melon_legacy_fields(&text)?;
            let integer = |key| -> Result<Option<i32>, &'static str> {
                settings.get(key).map(|value| {
                    let value = value.trim_start();
                    let sign = usize::from(value.starts_with(['-', '+']));
                    let digits = value.bytes().skip(sign).take_while(u8::is_ascii_digit).count();
                    value[..sign + digits].parse::<i32>().map_err(|_| MELONDS_CONFIG)
                }).transpose()
            };
            for (_, key) in MELON_DS {
                if let Some(value) = settings.get(key) {
                    record(key, value);
                }
            }
            for (_, _, legacy) in MELON_DSI {
                if let Some(value) = settings.get(legacy) {
                    record(legacy, value);
                }
            }
            (
                integer("DirectBoot")?.unwrap_or(1) != 0,
                integer("ConsoleType")? == Some(1),
                integer("ExternalBIOSEnable")?.unwrap_or(0) != 0,
            )
        }
    };
    Ok(Some(MelonConfig {
        path: canonical,
        format,
        text,
        direct_boot,
        dsi,
        enabled,
        files,
    }))
}

fn melon_label(key: &str) -> Option<&'static str> {
    Some(match key {
        "BIOS7Path" => "Nintendo DS ARM7 BIOS",
        "BIOS9Path" => "Nintendo DS ARM9 BIOS",
        "FirmwarePath" => "Nintendo DS firmware",
        "DSiBIOS7Path" => "Nintendo DSi ARM7 BIOS",
        "DSiBIOS9Path" => "Nintendo DSi ARM9 BIOS",
        "DSiFirmwarePath" => "Nintendo DSi firmware",
        "DSiNANDPath" => "Nintendo DSi NAND",
        _ => return None,
    })
}

impl MelonConfig {
    fn patch(&self, paths: &BTreeMap<&str, PathBuf>) -> Result<String, &'static str> {
        if self.dsi {
            return Err(MELONDS_DSI);
        }
        if paths.len() != MELON_DS.len() {
            return Err(MELONDS_CONFIG);
        }
        let path_text = |path: &Path| -> Result<String, &'static str> {
            let text = path
                .to_str()
                .filter(|text| text.len() <= 900 && !text.chars().any(char::is_control))
                .ok_or(MELONDS_CONFIG)?;
            Ok(text.to_owned())
        };
        match self.format {
            MelonFormat::Toml => {
                let mut document = self
                    .text
                    .parse::<toml_edit::DocumentMut>()
                    .map_err(|_| MELONDS_CONFIG)?;
                let ds = table_at(document.as_table_mut(), "DS").map_err(|_| MELONDS_CONFIG)?;
                for (&key, path) in paths {
                    ds.insert(key, toml_edit::value(path_text(path)?));
                }
                table_at(document.as_table_mut(), "Emu").map_err(|_| MELONDS_CONFIG)?
                    .insert("ExternalBIOSEnable", toml_edit::value(true));
                Ok(document.to_string())
            }
            MelonFormat::Legacy => {
                let mut fields = paths
                    .iter()
                    .map(|(&key, path)| Ok((key, path_text(path)?)))
                    .collect::<Result<BTreeMap<_, _>, &'static str>>()?;
                fields.insert("ExternalBIOSEnable", "1".into());
                let mut result = String::new();
                for line in self.text.split_inclusive('\n') {
                    let value = line
                        .split_once('=')
                        .and_then(|(key, _)| fields.remove_entry(key));
                    if let Some((key, value)) = value {
                        result.push_str(&format!(
                            "{key}={value}{}",
                            if line.ends_with("\r\n") {
                                "\r\n"
                            } else if line.ends_with('\n') {
                                "\n"
                            } else {
                                ""
                            }
                        ));
                    } else {
                        result.push_str(line);
                    }
                }
                if !fields.is_empty() && !result.is_empty() && !result.ends_with('\n') {
                    result.push_str("\r\n");
                }
                let line_end = if self.text.contains("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                };
                for (key, value) in fields {
                    result.push_str(&format!("{key}={value}{line_end}"));
                }
                Ok(result)
            }
        }
    }
}

// Returns a complete set in the order melonDS expects, preserving valid existing
// file paths. A partial set can be copied but cannot enable ExternalBIOSEnable.
fn prepare_melon_binding(
    config: &MelonConfig,
    destination: &Path,
    plan: &BTreeMap<PathBuf, PathBuf>,
) -> Result<Option<String>, &'static str> {
    if config.dsi {
        return Err(MELONDS_DSI);
    }
    let mut paths = BTreeMap::new();
    for (kind, key) in MELON_DS {
        let label = melon_label(key).ok_or(MELONDS_CONFIG)?;
        let rule = kind.rule(Need::Optional);
        let configured = config.files.get(label).filter(|file| {
            rule.validate(file, true) > Validation::Missing
                && (kind != Firmware::DsFirmware
                    || (File::options().write(true).open(file).is_ok()
                        && (config.direct_boot
                            || file.metadata().is_ok_and(|meta| meta.len() != 131_072))))
        });
        let target = destination.join(&rule.names[0]);
        let path = if let Some(configured) = configured {
            configured.clone()
        } else if (plan.contains_key(&target)
            || rule.validate(&target, false) > Validation::Missing)
            && (kind != Firmware::DsFirmware
                || !target.exists()
                || File::options().write(true).open(&target).is_ok())
        {
            target
        } else {
            return Ok(None);
        };
        paths.insert(key, path);
    }
    let flash = paths.get("FirmwarePath").ok_or(MELONDS_CONFIG)?;
    let source = plan.get(flash).unwrap_or(flash);
    if !config.direct_boot
        && source
            .metadata()
            .is_ok_and(|metadata| metadata.len() == 131_072)
    {
        return Err(MELONDS_BOOT);
    }
    if config.enabled
        && paths.iter().all(|(key, path)| {
            melon_label(key)
                .and_then(|label| config.files.get(label))
                .is_some_and(|old| old == path)
        })
    {
        return Ok(None);
    }
    config.patch(&paths).map(Some)
}

fn configured_files(preset: &str, executable: &str) -> BTreeMap<&'static str, PathBuf> {
    if preset == "flycast" {
        let Some(parent) = executable_parent(executable) else { return BTreeMap::new(); };
        let configured = config(&parent.join("emu.cfg"))
            .and_then(|values| configured_path(&parent, &values, "config.dreamcast.biospath"));
        let rule = Firmware::Dreamcast.rule(Need::Optional);
        for name in &rule.names {
            for root in configured.as_deref().into_iter().chain([parent.as_path()]) {
                if let Some(file) = root.join(name).to_str().and_then(local).filter(|path| path.is_file()) {
                    if rule.validate(&file, true) > Validation::Missing {
                        return BTreeMap::from([("Dreamcast boot ROM", file)]);
                    }
                }
            }
        }
        return BTreeMap::new();
    }

    if preset != "mgba" {
        return BTreeMap::new();
    }
    let Some(parent) = executable_parent(executable) else {
        return BTreeMap::new();
    };
    let Some(options) = mgba_data_directory(&parent, roaming_appdata)
        .and_then(|directory| config(&directory.join("config.ini"))) else {
        return BTreeMap::new();
    };
    mgba_configured_files(&parent, &options)
}

fn mgba_configured_files(parent: &Path, options: &Values) -> BTreeMap<&'static str, PathBuf> {
    use Firmware::*;
    [
        (
            MgbaGba,
            "Game Boy Advance BIOS",
            "ports.qt.gba.bios",
            "gba.bios",
        ),
        (MgbaGb, "Game Boy BIOS", "ports.qt.gb.bios", "gb.bios"),
        (
            MgbaGbc,
            "Game Boy Color BIOS",
            "ports.qt.gbc.bios",
            "gbc.bios",
        ),
    ]
    .into_iter()
    .filter_map(|(firmware, label, qt_key, common_key)| {
        let rule = firmware.rule(Need::Optional);
        [("ports.qt.bios", "bios"), (qt_key, common_key)]
            .into_iter()
            .filter_map(|(port, shared)| {
                let key = if options.contains_key(port) {
                    port
                } else {
                    shared
                };
                configured_path(parent, options, key)
            })
            .filter_map(|path| local(path.to_str()?))
            .find(|path| rule.validate(path, true) == Validation::Verified)
            .map(|path| (label, path))
    })
    .collect()
}

fn candidates(folder: &Path) -> Vec<PathBuf> {
    let mut todo = vec![(folder.to_path_buf(), 0)];
    let mut files = Vec::new();
    let mut inspected = 0;
    while let Some((directory, depth)) = todo.pop() {
        let Ok(entries) = fs::read_dir(directory) else {
            continue;
        };
        for item in entries {
            inspected += 1;
            if inspected > 4096 {
                return files;
            }
            let Ok(item) = item else {
                continue;
            };
            let Ok(kind) = item.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if item
                    .metadata()
                    .is_ok_and(|meta| meta.file_attributes() & 0x400 != 0)
                {
                    continue;
                }
            }
            if kind.is_dir() && depth < 2 {
                todo.push((item.path(), depth + 1));
            } else if kind.is_file() {
                files.push(item.path());
            }
        }
    }
    files.sort();
    files
}

pub(crate) fn rpcs3_data_root(executable_parent: &Path, config_dir: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let portable = executable_parent.join("portable");
    if portable.is_dir() {
        return Some(portable);
    }
    let Some(config_dir) = config_dir.filter(|value| !value.is_empty()) else {
        return Some(executable_parent.to_owned());
    };
    // On Windows RPCS3 keeps everything through the last path separator of this variable.
    let config_dir = config_dir.to_str()?;
    let end = config_dir.rfind(['/', '\\'])?;
    Some(executable_parent.join(&config_dir[..=end]))
}

fn rpcs3_vfs_scalar(value: &str) -> Option<String> {
    let value = value.trim();
    let comment_or_end = |tail: &str| tail.trim().is_empty()
        || tail.starts_with(char::is_whitespace) && tail.trim_start().starts_with('#');
    if value.starts_with('"') {
        let mut string = serde_json::Deserializer::from_str(value).into_iter::<String>();
        let path = string.next()?.ok()?;
        return comment_or_end(&value[string.byte_offset()..]).then_some(path);
    }
    if let Some(quoted) = value.strip_prefix('\'') {
        let mut result = String::new();
        let mut chars = quoted.char_indices().peekable();
        while let Some((index, character)) = chars.next() {
            if character == '\'' && chars.next_if(|(_, next)| *next == '\'').is_none() {
                return comment_or_end(&quoted[index + 1..]).then_some(result);
            }
            result.push(character);
        }
        return None;
    }
    if value.starts_with(['|', '>', '&', '*', '[', '{', '!', '?', '@', '`']) {
        return None;
    }
    let comment = value.char_indices().find(|&(index, character)|
        character == '#' && (index == 0 || value[..index].ends_with(char::is_whitespace)));
    let path = comment.map_or(value, |(index, _)| value[..index].trim_end());
    if path.ends_with(':') || path.contains(": ") || path.contains(":\t") { return None; }
    Some(if path == "~" || path.eq_ignore_ascii_case("null") { String::new() } else { path.to_owned() })
}

fn rpcs3_vfs_mounts(contents: &str) -> Option<[Option<String>; 2]> {
    let mut mounts = [None, None];
    let mut indentation = None;
    let mut reading_mount = false;
    let mut document_started = false;
    for raw in contents.trim_start_matches('\u{feff}').lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "---" {
            if document_started || indentation.is_some() { return None; }
            document_started = true;
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        let root_indent = *indentation.get_or_insert(indent);
        if indent < root_indent || line.starts_with(['{', '[', '%', '&', '*', '?', '-', '.']) {
            return None;
        }
        let (key, value) = line.split_once(':')?;
        let key = key.trim();
        let key = if key.starts_with(['\'', '"']) { rpcs3_vfs_scalar(key)? } else { key.to_owned() };
        let value = rpcs3_vfs_scalar(value)?;
        if indent > root_indent {
            if reading_mount || key == "<<" { return None; }
            continue;
        }
        reading_mount = true;
        let slot = match key.as_str() {
            "$(EmulatorDir)" => &mut mounts[0],
            "/dev_flash/" => &mut mounts[1],
            "<<" => return None,
            _ => {
                reading_mount = false;
                continue;
            }
        };
        if slot.is_some() { return None; }
        *slot = Some(value);
    }
    Some(mounts)
}

fn rpcs3_firmware_folder(executable: &str) -> Option<(PathBuf, FolderKind)> {
    let parent = executable_parent(executable)?;
    let root = rpcs3_data_root(&parent, std::env::var_os("RPCS3_CONFIG_DIR").as_deref())?;
    if !local_syntax(&root) { return None; }
    let vfs = read_firmware_config(&root.join("config/vfs.yml"), VIA_EMULATOR).ok()?;
    let [base, flash] = rpcs3_vfs_mounts(vfs.as_deref().unwrap_or_default())?;
    let configured = base.as_deref().is_some_and(|path| !path.is_empty())
        || flash.as_deref().is_some_and(|path| !path.is_empty());
    let base = base.filter(|path| !path.is_empty()).unwrap_or(root.to_str()?.to_owned());
    let base = if base.ends_with(['/', '\\']) { base } else { format!("{base}/") };
    let flash = flash.as_deref().filter(|path| !path.is_empty()).unwrap_or("$(EmulatorDir)dev_flash");
    let flash = parent.join(flash.replace("$(EmulatorDir)", &base));
    if !local_syntax(&flash) { return None; }
    let path = match fs::symlink_metadata(&flash) {
        Ok(_) => local(flash.to_str()?).filter(|path| path.is_dir())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => flash,
        Err(_) => return None,
    };
    Some((path, if configured { FolderKind::Configured } else { FolderKind::Default }))
}

pub(crate) fn rpcs3_standard_vfs(root: &Path) -> bool {
    read_firmware_config(&root.join("config/vfs.yml"), VIA_EMULATOR).ok()
        .and_then(|contents| rpcs3_vfs_mounts(contents.as_deref().unwrap_or_default()))
        .is_some_and(|mounts| mounts.iter().all(|value| value.as_deref().is_none_or(str::is_empty)))
}

pub(crate) fn rpcs3_firmware_at(root: &Path) -> Option<PathBuf> {
    let flash = root.join("dev_flash");
    rpcs3_firmware_present(&flash).then_some(flash)
}

fn rpcs3_firmware_present(flash: &Path) -> bool {
    let version = flash.join("vsh/etc/version.txt");
    let library = flash.join("sys/external/liblv2.sprx");
    version.is_file() && library.is_file() && library.metadata().is_ok_and(|meta| meta.len() > 0)
}

fn matching_file(rule: &Rule, file: &Path, exact_names: bool) -> bool {
    (!exact_names || rule.target_name(file, true).is_some())
        && rule.validate(file, exact_names) > Validation::Missing
}

fn pcsx2_bios_validation(profile: &Pcsx2FirmwareConfig, dir: &Path, rule: &Rule) -> Validation {
    let contained_file = |file: &Path| local(file.to_str()?).filter(|file| file.starts_with(dir) && file.is_file());
    match profile.selected_file(dir) {
        Ok(Some(file)) => return contained_file(&file).map_or(Validation::Missing, |file| rule.validate(&file, true)),
        Err(_) => return Validation::Missing,
        Ok(None) => {}
    }

    // PCSX2 enumerates only the active directory when no explicit file can be opened.
    let mut verified = fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok)
        .filter_map(|entry| contained_file(&entry.path()))
        .filter(|file| rule.validate(file, true) == Validation::Verified);
    if verified.next().is_none() {
        Validation::Missing
    } else if verified.next().is_some() {
        Validation::Candidate
    } else {
        Validation::Verified
    }
}

fn inspect(
    preset: &str,
    executable: &str,
    folder: Option<&str>,
    context: &BiosContext,
) -> Result<BiosStatus, String> {
    let melon = if preset == "melonds" { melon_config(executable).ok().flatten() } else { None };
    let melon_unresolved = preset == "melonds" && melon.is_none() && executable_parent(executable).is_some();
    let melon_requires_native = preset == "melonds" && (context.platform.as_deref() == Some("dsi")
        || melon.as_ref().is_none_or(|profile| profile.dsi));
    let melon_toml = melon.as_ref().is_some_and(|profile| matches!(profile.format, MelonFormat::Toml));
    let (need, rules) = rules(preset, executable, context, melon.as_ref());
    let pcsx2 = if preset == "pcsx2" {
        executable_parent(executable).map(|parent| {
            let root = pcsx2_data_directory(&parent);
            Pcsx2FirmwareConfig::read(&root).map(|config| (root, config))
        }).transpose()?
    } else {
        None
    };
    let duckstation = if preset == "duckstation" { DuckStationFirmwareConfig::read(executable)? } else { None };
    let source_only = matches!(preset, "mgba" | "pcsx2" | "duckstation" | "rpcs3" | "flycast");
    let chosen = if preset == "retroarch" {
        retroarch_firmware_folder(executable, folder, context)
    } else if preset == "rpcs3" {
        rpcs3_firmware_folder(executable)
    } else if let Some((root, profile)) = &pcsx2 {
        profile.bios_directory(root)
    } else if let Some(profile) = &duckstation {
        profile.bios_directory()?
    } else {
        match folder.filter(|_| !source_only) {
            Some(folder) => Some((
                local(folder)
                    .filter(|path| path.is_dir())
                    .ok_or(CHOOSE_FOLDER)?,
                FolderKind::Chosen,
            )),
            None => default_folder(preset, executable),
        }
    };
    let found_in = chosen.as_ref().map(|(folder, _)| folder);
    let duckstation_validation = duckstation.as_ref().zip(found_in)
        .map(|(profile, folder)| profile.validation(folder)).transpose()?;
    let exact_names = preset == "retroarch";
    let fixed_layout = exact_names || matches!(preset, "mgba" | "flycast");
    let files = if !fixed_layout && !matches!(preset, "pcsx2" | "duckstation" | "rpcs3") {
        found_in
            .map(|folder| candidates(folder))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let source = context
        .source_folder
        .as_deref()
        .or_else(|| source_only.then_some(folder).flatten())
        .and_then(local)
        .filter(|path| path.is_dir());
    let source_files = source.as_deref().map(candidates).unwrap_or_default();
    let xemu = (preset == "xemu").then(|| {
        xemu_firmware_config(executable, context.arguments.as_deref().unwrap_or_default())
    }).flatten();
    let xemu_unresolved = preset == "xemu" && xemu.is_none() && executable_parent(executable).is_some();
    let retroarch_unresolved = exact_names && chosen.is_none() && executable_parent(executable).is_some();
    let configured = xemu.map(|profile| profile.files)
        .or_else(|| melon.map(|profile| profile.files))
        .unwrap_or_else(|| configured_files(preset, executable));
    let pcsx2_managed = pcsx2.is_some() && crate::emulators::pcsx2_video::managed(Path::new(executable)).is_some();
    let requirements: Vec<_> = rules
        .iter()
        .map(|rule| {
            let needs_writable_path = preset == "melonds" && (rule.kind == Some(Firmware::DsiNand)
                || melon_toml && matches!(rule.kind, Some(Firmware::DsFirmware | Firmware::DsiFirmware)));
            let direct = configured.get(rule.label.as_str())
                .map_or(Validation::Missing, |file| {
                    if needs_writable_path && OpenOptions::new().read(true).write(true).open(file).is_err() {
                        Validation::Missing
                    } else {
                        rule.validate(file, true)
                    }
                });
            let validation = if preset == "rpcs3" {
                match found_in {
                    Some(folder) if rpcs3_firmware_present(folder) => Validation::Installed,
                    None if executable_parent(executable).is_some() => Validation::Unresolved,
                    _ => Validation::Missing,
                }
            } else if xemu_unresolved || retroarch_unresolved || melon_unresolved {
                Validation::Unresolved
            } else if let Some((_, profile)) = &pcsx2 {
                found_in.map_or(Validation::Missing, |dir| pcsx2_bios_validation(profile, dir, rule))
            } else if preset == "duckstation" {
                duckstation_validation.unwrap_or(Validation::Missing)
            } else {
                let placed = if fixed_layout {
                    found_in
                        .map(|folder| {
                            rule.names
                                .iter()
                                .filter_map(|name| safe_relative(name))
                                .filter_map(|name| local(folder.join(name).to_str()?))
                                .filter(|file| file.starts_with(folder))
                                .map(|name| rule.validate(&name, true))
                                .max()
                                .unwrap_or(Validation::Missing)
                        })
                        .unwrap_or(Validation::Missing)
                } else {
                    files
                        .iter()
                        .map(|file| rule.validate(file, false))
                        .max()
                        .unwrap_or(Validation::Missing)
                };
                if matches!(preset, "xemu" | "melonds") {
                    if direct == Validation::Missing && placed > Validation::Missing {
                        Validation::Candidate
                    } else {
                        direct
                    }
                } else {
                    direct.max(placed)
                }
            };
            let source_available = (rule.can_copy() || preset == "rpcs3")
                && source_files
                    .iter()
                    .any(|file| matching_file(rule, file, exact_names));
            BiosRequirement {
                label: rule.label.clone(),
                found: if matches!(preset, "xemu" | "melonds") {
                    direct > Validation::Missing
                } else {
                    validation > Validation::Missing
                        && (!(pcsx2_managed || preset == "duckstation") || validation != Validation::Candidate)
                },
                filenames: rule.names.clone(),
                sizes: rule.sizes.clone(),
                need: rule.need,
                validation,
                source_available,
            }
        })
        .collect();
    let can_import = if xemu_unresolved || retroarch_unresolved {
        false
    } else if melon_requires_native {
        false
    } else if preset == "rpcs3" {
        chosen.is_some()
    } else {
        chosen.is_some() && rules.iter().any(Rule::can_copy)
    };
    let (folder, folder_kind) = chosen
        .map(|(folder, kind)| (Some(folder.to_string_lossy().into_owned()), Some(kind)))
        .unwrap_or_default();
    let source_folder = source
        .filter(|_| requirements.iter().any(|entry| entry.source_available))
        .map(|folder| folder.to_string_lossy().into_owned());
    Ok(BiosStatus {
        folder,
        folder_kind,
        source_folder,
        required: need == Need::Required,
        need,
        requirements,
        can_import,
        firmware_via_emulator: matches!(preset, "rpcs3" | "xemu" | "melonds"),
        applies_directory: exact_names,
        import_state: None,
        configuration_applied: false,
        source_use: None,
    })
}

#[tauri::command]
pub async fn check_emulator_bios(
    preset: String,
    executable: String,
    folder: Option<String>,
    context: Option<BiosContext>,
) -> Result<BiosStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        inspect(
            &preset,
            &executable,
            folder.as_deref(),
            &context.unwrap_or_default(),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

fn identical(source: &Path, target: &Path, limit: u64) -> io::Result<bool> {
    let mut source = File::open(source)?;
    let mut target = File::open(target)?;
    let size = source.metadata()?.len();
    if size != target.metadata()?.len() || size > limit {
        return Ok(false);
    }
    let mut left = [0u8; 32 * 1024];
    let mut right = [0u8; 32 * 1024];
    let mut remaining = size;
    while remaining > 0 {
        let chunk = remaining.min(left.len() as u64) as usize;
        source.read_exact(&mut left[..chunk])?;
        target.read_exact(&mut right[..chunk])?;
        if left[..chunk] != right[..chunk] {
            return Ok(false);
        }
        remaining -= chunk as u64;
    }
    Ok(source.read(&mut left[..1])? == 0 && target.read(&mut right[..1])? == 0)
}

fn copied_file_matches(source: &Path, target: &Path, limit: u64) -> Result<Option<bool>, &'static str> {
    match fs::symlink_metadata(target) {
        Ok(meta) if meta.is_file() && crate::emulators::rom_discovery::plain_path(target) => {
            if source == target { Ok(Some(true)) } else { identical(source, target, limit).map(Some).map_err(|_| READ_ERROR) }
        }
        Ok(_) => Err(COLLISION),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(READ_ERROR),
    }
}

#[cfg(windows)]
pub(crate) fn publish_file(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    let flags = if replace {
        MOVEFILE_WRITE_THROUGH | MOVEFILE_REPLACE_EXISTING
    } else {
        MOVEFILE_WRITE_THROUGH
    };
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) }
        .map_err(|error| io::Error::from_raw_os_error(error.code().0 & 0xffff))
}

#[cfg(not(windows))]
pub(crate) fn publish_file(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    if replace {
        fs::rename(from, to)
    } else {
        fs::hard_link(from, to)
    }
}

static COPY_ID: AtomicU64 = AtomicU64::new(0);

fn copy_new(source: &Path, target: &Path, is_xbox_disk: bool) -> Result<ImportState, &'static str> {
    let directory = target.parent().ok_or(COPY_ERROR)?;
    let limit = copy_limit(is_xbox_disk);
    if let Some(matches) = copied_file_matches(source, target, limit)? {
        if matches {
            return Ok(ImportState::AlreadyPresent);
        }
        return Err(COLLISION);
    }
    let length = source.metadata().map_err(|_| READ_ERROR)?.len();
    if length == 0 || length > limit {
        return Err(MISMATCH);
    }
    if is_xbox_disk && crate::store_game_operations::free_bytes(directory).is_some_and(|free| free < length) {
        return Err(COPY_ERROR);
    }
    let id = COPY_ID.fetch_add(1, Ordering::Relaxed);
    let temp = directory.join(format!(".aster-bios-{}-{id}.tmp", std::process::id()));
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|_| COPY_ERROR)?;
    let copied =
        File::open(source).and_then(|file| io::copy(&mut file.take(length + 1), &mut output));
    let synced = output.sync_all();
    drop(output);
    let result = if copied.ok() != Some(length)
        || synced.is_err()
        || !identical(source, &temp, limit).unwrap_or(false)
        || (is_xbox_disk && File::open(&temp).ok().and_then(|file| xbox_disk_is_self_contained(file, length)) != Some(true))
    {
        Err(COPY_ERROR)
    } else {
        match publish_file(&temp, target, false) {
            Ok(()) => Ok(ImportState::Copied),
            Err(_) => match copied_file_matches(source, target, limit) {
                Ok(Some(true)) => Ok(ImportState::AlreadyPresent),
                Ok(Some(false)) => Err(COLLISION),
                Ok(None) => Err(COPY_ERROR),
                Err(error) => Err(error),
            },
        }
    };
    let _ = fs::remove_file(temp);
    result
}

fn ensure_directory(root: &Path, destination: &Path) -> Result<PathBuf, &'static str> {
    let relative = destination.strip_prefix(root).map_err(|_| COPY_ERROR)?;
    let enter = |path: &Path| {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(COPY_ERROR),
        }
        local(path.to_str().ok_or(COPY_ERROR)?)
            .filter(|path| path.is_dir() && path.starts_with(root))
            .ok_or(COPY_ERROR)
    };
    let mut current = enter(root)?;
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err(COPY_ERROR);
        };
        current = enter(&current.join(name))?;
    }
    Ok(current)
}

const XEMU_CONFIG: &str = "Could not update the xemu firmware configuration";

pub(crate) fn read_firmware_config(
    path: &Path,
    error_message: &'static str,
) -> Result<Option<String>, &'static str> {
    let mut original = String::new();
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(error_message),
    };
    (&mut file)
        .take(1_048_577)
        .read_to_string(&mut original)
        .map_err(|_| error_message)?;
    if original.len() > 1_048_576 {
        return Err(error_message);
    }
    Ok(Some(original))
}

pub(crate) fn table_at<'a>(
    table: &'a mut dyn toml_edit::TableLike,
    key: &str,
) -> Result<&'a mut dyn toml_edit::TableLike, &'static str> {
    table
        .entry(key)
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
        .as_table_like_mut()
        .ok_or(XEMU_CONFIG)
}

fn xemu_config_patch(
    original: Option<&str>,
    paths: &BTreeMap<&str, PathBuf>,
) -> Result<String, &'static str> {
    let mut document = original
        .unwrap_or("")
        .parse::<toml_edit::DocumentMut>()
        .map_err(|_| XEMU_CONFIG)?;
    let files = table_at(table_at(document.as_table_mut(), "sys")?, "files")?;
    for (&key, path) in paths {
        let path = path.to_str().ok_or(XEMU_CONFIG)?;
        files.insert(key, toml_edit::value(path));
    }
    Ok(document.to_string())
}

fn update_xemu_config(
    executable: &str,
    arguments: &[String],
    profile: &XemuFirmwareConfig,
    next: &str,
) -> Result<bool, &'static str> {
    if emulator_running("xemu.exe") {
        return Err("Close xemu before configuring firmware");
    }
    let executable_directory = executable_parent(executable).ok_or(XEMU_CONFIG)?;
    if xemu_settings_path(&executable_directory, arguments, roaming_appdata).as_ref() != Some(&profile.target) {
        return Err(XEMU_CONFIG);
    }
    let config = &profile.target.file;
    let parent = config.parent().ok_or(XEMU_CONFIG)?;
    let parent = ensure_directory(&profile.target.root, parent).map_err(|_| XEMU_CONFIG)?;
    let target = parent.join(config.file_name().ok_or(XEMU_CONFIG)?);
    let original = profile.text.as_deref();
    if fs::symlink_metadata(&target).is_ok() && !crate::emulators::rom_discovery::plain_path(&target) {
        return Err(XEMU_CONFIG);
    }
    if read_firmware_config(&target, XEMU_CONFIG)?.as_deref() != original {
        return Err(XEMU_CONFIG);
    }
    store_firmware_config(&target, original, next, XEMU_CONFIG)
}

pub(crate) fn store_firmware_config(
    target: &Path,
    original: Option<&str>,
    next: &str,
    error: &'static str,
) -> Result<bool, &'static str> {
    let parent = target.parent().ok_or(error)?;
    if original == Some(next) {
        return Ok(false);
    }
    if original.is_some() {
        let mut name = target.file_name().ok_or(error)?.to_os_string();
        name.push(".aster-original");
        let backup = parent.join(name);
        // Keep the first configuration across subsequent firmware additions.
        if !backup.exists() {
            if original == Some("") {
                File::create_new(&backup).and_then(|file| file.sync_all()).map_err(|_| error)?;
            } else {
                copy_new(target, &backup, false).map_err(|_| error)?;
            }
        }
        if !backup.is_file() {
            return Err(error);
        }
    }
    write_emulator_config(target, original, next, error)
}

pub(crate) fn write_emulator_config(
    target: &Path,
    original: Option<&str>,
    next: &str,
    error: &'static str,
) -> Result<bool, &'static str> {
    if original == Some(next) { return Ok(false); }
    let parent = target.parent().ok_or(error)?;
    let id = COPY_ID.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".aster-firmware-{}-{id}.tmp", std::process::id()));
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|_| error)?;
    let written =
        std::io::Write::write_all(&mut output, next.as_bytes()).and_then(|_| output.sync_all());
    drop(output);
    let result = (|| {
        written.map_err(|_| error)?;
        if read_firmware_config(&temp, error)?.as_deref() != Some(next)
            || read_firmware_config(target, error)?.as_deref() != original
        {
            return Err(error);
        }
        publish_file(&temp, target, original.is_some()).map_err(|_| error)?;
        if read_firmware_config(target, error)?.as_deref() != Some(next) {
            return Err(error);
        }
        Ok(true)
    })();
    let _ = fs::remove_file(temp);
    if result == Ok(true) {
        crate::log::emulator_config_change(target, original, next);
    }
    result
}

fn emulator_running(name: &str) -> bool {
    let mut processes = sysinfo::System::new();
    processes.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    processes
        .processes()
        .values()
        .any(|process| process.name().eq_ignore_ascii_case(name))
}

pub(crate) static BIOS_IMPORT: Mutex<()> = Mutex::new(());

fn install_rpcs3(executable: &str, source: &Path, status: &mut BiosStatus) -> Result<(), String> {
    let exe = local(executable)
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("rpcs3.exe"))
        })
        .ok_or("Choose the emulator executable")?;
    let rule = Firmware::Ps3.rule(Need::Required);
    let files = if source.is_file() {
        vec![source.to_path_buf()]
    } else {
        candidates(source)
    };
    let mut packages = files
        .iter()
        .filter(|file| matching_file(&rule, file, false));
    let file = packages.next().ok_or(MISMATCH)?;
    if packages.next().is_some() {
        return Err("Choose one PlayStation 3 firmware file".into());
    }
    let (active, _) = rpcs3_firmware_folder(executable).ok_or(VIA_EMULATOR)?;
    if active.to_str() != status.folder.as_deref() { return Err(VIA_EMULATOR.into()); }
    if rpcs3_firmware_present(&active) {
        status.import_state = Some(ImportState::AlreadyPresent);
        return Ok(());
    }
    if emulator_running("rpcs3.exe") {
        return Err(CLOSE_RPCS3.into());
    }
    let _audio = crate::emulators::emulator_audio::prepare_setup(&exe)?;
    let managed = crate::emulators::managed_emulator(&exe, "rpcs3", "rpcs3.exe", ".aster-package");
    let mut command = std::process::Command::new(&exe);
    if managed {
        // The managed release can install the PUP without a confirmation window.
        // The next sweep checks the installed version and library in dev_flash.
        command.arg("--headless");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::{System::Threading::CREATE_NO_WINDOW, UI::WindowsAndMessaging::SW_HIDE};
            // RPCS3 can allocate a console after starting, even with CREATE_NO_WINDOW.
            command.creation_flags(CREATE_NO_WINDOW).show_window(SW_HIDE as u16);
        }
    }
    let child = command.args([std::ffi::OsStr::new("--installfw"), file.as_os_str()])
        .current_dir(exe.parent().ok_or(VIA_EMULATOR)?)
        .spawn()
        .map_err(|_| VIA_EMULATOR)?;
    if !managed {
        crate::launcher::focus_known_program(child.id());
    }
    status.import_state = Some(ImportState::PendingEmulator);
    Ok(())
}

struct BiosSelection {
    ini: PathBuf,
    original: Option<String>,
    next: String,
    files: Vec<(PathBuf, PathBuf)>,
    error: &'static str,
}

impl BiosSelection {
    fn new(ini: PathBuf, original: Option<String>, next: String, files: Vec<(PathBuf, PathBuf)>, error: &'static str)
        -> Result<Self, &'static str>
    {
        let name = ini.file_name().ok_or(error)?;
        let mut backup_name = name.to_os_string();
        backup_name.push(".aster-original");
        let backup = ini.with_file_name(backup_name);
        let plain = |path: &Path| {
            crate::emulators::rom_discovery::plain_path(path) && path.to_str().and_then(local).is_some_and(|resolved| {
                resolved.parent() == path.parent() && resolved.file_name().zip(path.file_name())
                    .is_some_and(|(resolved, expected)| resolved.eq_ignore_ascii_case(expected))
            })
        };
        if !plain(&ini) || fs::symlink_metadata(&backup).is_ok() && !plain(&backup) {
            return Err(error);
        }
        Ok(Self { ini, original, next, files, error })
    }

    fn apply(self, destination: &Path) -> Result<bool, &'static str> {
        for (target, supplied) in self.files {
            let installed = local(target.to_str().ok_or(self.error)?).ok_or(self.error)?;
            if installed.parent() != Some(destination)
                || !installed.file_name().zip(target.file_name()).is_some_and(|(file, expected)| file.eq_ignore_ascii_case(expected))
                || !identical(&installed, &supplied, MAX_COPY).map_err(|_| self.error)? {
                return Err(self.error);
            }
        }
        store_firmware_config(&self.ini, self.original.as_deref(), &self.next, self.error)
    }
}

fn import_file(
    preset: &str,
    executable: &str,
    folder: Option<&str>,
    file: &str,
    context: &BiosContext,
) -> Result<BiosStatus, String> {
    import_candidates(preset, executable, folder, file, context, None)
}

fn import_candidates(
    preset: &str,
    executable: &str,
    folder: Option<&str>,
    file: &str,
    context: &BiosContext,
    regional_files: Option<&[PathBuf]>,
) -> Result<BiosStatus, String> {
    let _guard = BIOS_IMPORT.lock().map_err(|_| COPY_ERROR)?;
    let pcsx2_guard = if preset == "pcsx2" {
        crate::emulators::pcsx2_video::prepare_setup(Path::new(executable))?
    } else {
        None
    };
    let duckstation_guard = if preset == "duckstation" {
        crate::emulators::duckstation_video::prepare_setup(Path::new(executable))?
    } else {
        None
    };
    let mut status = inspect(preset, executable, folder, context)?;
    let melon = if preset == "melonds" {
        let configured = melon_config(executable)?;
        if context.platform.as_deref() == Some("dsi")
            || configured.as_ref().is_some_and(|config| config.dsi)
        {
            return Err(MELONDS_DSI.into());
        }
        configured
    } else {
        None
    };
    if !status.can_import {
        return Err(VIA_EMULATOR.into());
    }
    let source = local(file)
        .filter(|path| path.is_file() || path.is_dir())
        .ok_or(CHOOSE_FILE)?;
    if preset == "rpcs3" {
        install_rpcs3(executable, &source, &mut status)?;
        return Ok(status);
    }
    let destination = PathBuf::from(status.folder.as_deref().ok_or(CHOOSE_FOLDER)?);
    let (_, rules) = rules(preset, executable, context, melon.as_ref());
    let exact_names = preset == "retroarch";
    let source_is_folder = source.is_dir();
    let enumerated;
    let files = match regional_files {
        Some(files) => files,
        None => {
            enumerated = if source_is_folder { candidates(&source) } else { vec![source.clone()] };
            &enumerated
        }
    };
    let mut plan: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    let mut ambiguous = HashSet::new();
    let mut xemu_files = BTreeMap::new();
    let arguments = context.arguments.as_deref().unwrap_or_default();
    let xemu = (preset == "xemu").then(|| {
        xemu_firmware_config(executable, arguments).ok_or(XEMU_CONFIG)
    }).transpose()?;
    let other_configured = configured_files(preset, executable);
    let configured = xemu.as_ref().map(|profile| &profile.files)
        .or_else(|| melon.as_ref().map(|profile| &profile.files))
        .unwrap_or(&other_configured);
    let mut already_configured = false;
    for file in files {
        let length = file
            .metadata()
            .map(|metadata| metadata.len())
            .unwrap_or_default();
        for rule in rules
            .iter()
            .filter(|rule| rule.can_copy() && matching_file(rule, file, exact_names))
        {
            let xemu_key = (preset == "xemu").then(|| xemu_key(rule.kind)).flatten();
            if (xemu_key.is_some() || preset == "mgba")
                && configured
                    .get(rule.label.as_str())
                    .is_some_and(|present| rule.validate(present, true) > Validation::Missing)
            {
                already_configured = true;
                continue;
            }
            let limit = copy_limit(xemu_key == Some("hdd_path"));
            if length > limit {
                continue;
            }
            let name = rule.target_name(file, exact_names).ok_or(MISMATCH)?;
            let target = destination.join(name);
            if ambiguous.contains(&target) { continue; }
            if let Some(key) = xemu_key {
                if let Some(previous) = xemu_files.get(key).filter(|path| *path != &target) {
                    // RetroBIOS also names the same flash ROM Complex_4627v1.03.bin.
                    // Keep the canonical filename if both files contain the same ROM.
                    let supplied = plan.get(previous).ok_or(COPY_ERROR)?;
                    if !identical(supplied, file, limit).map_err(|_| READ_ERROR)? {
                        return Err("Choose one BIOS file for each requirement".into());
                    }
                    if rule.target_name(file, true).is_none() || rule.target_name(supplied, true).is_some() {
                        continue;
                    }
                    plan.remove(previous);
                }
                xemu_files.insert(key, target.clone());
            }
            if let Some(previous) = plan.get(&target) {
                if !identical(previous, file, limit).map_err(|_| READ_ERROR)? {
                    if regional_files.is_none() { return Err(COLLISION.into()); }
                    plan.remove(&target);
                    ambiguous.insert(target);
                }
            } else {
                plan.insert(target, file.clone());
            }
        }
    }
    if regional_files.is_some() {
        // A conflicting filename must not prevent distinct, compatible BIOSes from being copied.
        plan.retain(|target, file| !matches!(copied_file_matches(file, target, copy_limit(false)), Ok(Some(false))));
    }
    if plan.is_empty() {
        if already_configured {
            status.import_state = Some(ImportState::AlreadyPresent);
            if xemu.as_ref().is_some_and(|profile| profile.uses_supplied_file(&source)) {
                status.source_use = Some(FirmwareSourceUse::OriginalInUse);
            }
            return Ok(status);
        }
        return Err(MISMATCH.into());
    }
    let xemu_patch = if !xemu_files.is_empty() {
        if emulator_running("xemu.exe") {
            return Err("Close xemu before configuring firmware".into());
        }
        let profile = xemu.as_ref().ok_or(XEMU_CONFIG)?;
        Some(xemu_config_patch(profile.text.as_deref(), &xemu_files)?)
    } else {
        None
    };

    let melon_patch = if let Some(config) = melon.as_ref() {
        let next = prepare_melon_binding(config, &destination, &plan)?;
        if next.is_some() && emulator_running("melonDS.exe") {
            return Err("Close melonDS before configuring firmware".into());
        }
        next
    } else {
        None
    };

    let selection = if pcsx2_guard.is_some() && (plan.len() == 1 || regional_files.is_some()) {
        let (target, supplied) = plan.iter().next().ok_or(PCSX2_FIRMWARE_CONFIG)?;
        let parent = executable_parent(executable).ok_or(PCSX2_FIRMWARE_CONFIG)?;
        let root = pcsx2_data_directory(&parent);
        let config = Pcsx2FirmwareConfig::read(&root)?;
        if !config.bios_directory(&root).is_some_and(|(directory, _)| directory == destination) {
            return Err(PCSX2_FIRMWARE_CONFIG.into());
        }
        if let Some(next) = config.selection_change(&destination, target)? {
            Some(BiosSelection::new(config.ini, config.text, next, vec![(target.to_owned(), supplied.to_owned())],
                PCSX2_FIRMWARE_CONFIG)?)
        } else {
            None
        }
    } else if duckstation_guard.is_some() {
        let config = DuckStationFirmwareConfig::read(executable)?.ok_or(DUCKSTATION_BIOS)?;
        if !config.bios_directory()?.is_some_and(|(path, _)| path == destination) {
            return Err(DUCKSTATION_BIOS.into());
        }
        config.selection_change(&destination, &plan)?
    } else {
        None
    };

    // Preflight the whole folder before writing. The copy also defends against races.
    let xbox_disk = xemu_files.get("hdd_path");
    for (target, file) in &plan {
        if copied_file_matches(file, target, copy_limit(xbox_disk == Some(target)))? == Some(false) {
            return Err(COLLISION.into());
        }
    }
    let mut result = ImportState::AlreadyPresent;
    for (target, file) in plan {
        let directory = target.parent().ok_or(COPY_ERROR)?;
        let resolved = ensure_directory(&destination, directory)?;
        if copy_new(&file, &resolved.join(target.file_name().ok_or(COPY_ERROR)?), xbox_disk == Some(&target))?
            == ImportState::Copied
        {
            result = ImportState::Copied;
        }
    }
    let configuration_applied = if let Some(selection) = selection {
        selection.apply(&destination)?
    } else if let (Some(config), Some(next)) = (melon, melon_patch) {
        let checked = prepare_melon_binding(&config, &destination, &BTreeMap::new())?;
        if checked.as_deref() != Some(next.as_str()) {
            return Err(MELONDS_CONFIG.into());
        }
        store_firmware_config(&config.path, Some(&config.text), &next, MELONDS_CONFIG)?
    } else if let (Some(profile), Some(next)) = (xemu, xemu_patch) {
        update_xemu_config(executable, arguments, &profile, &next)?
    } else {
        false
    };
    status = inspect(preset, executable, folder, context)?;
    status.configuration_applied = configuration_applied;
    status.import_state = Some(result);
    if preset == "xemu" {
        if let Some(active) = xemu_firmware_config(executable, arguments) {
            if active.uses_supplied_file(&source) {
                status.source_use = Some(FirmwareSourceUse::OriginalInUse);
            } else if configuration_applied && !source_is_folder && xemu_files.len() == 1 {
                let target = xemu_files.values().next().and_then(|path| local(path.to_str()?));
                if target.is_some_and(|target| active.files.values().any(|path| *path == target)) {
                    status.source_use = Some(FirmwareSourceUse::CopiedAndActive);
                }
            }
        }
    }
    Ok(status)
}

/// What the BIOS folder (request 128) did for one emulator: each requirement with whether it is in place.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InboxOutcome {
    pub copied: bool,
    pub pending_emulator: bool,
    pub missing: Vec<String>,
    pub found: Vec<String>,
    pub required_missing: bool,
}

pub(crate) fn require_managed_playstation_bios(preset: &str, executable: &Path) -> Result<(), &'static str> {
    let executable = executable.to_str().ok_or(CHOOSE_FILE)?;
    let status = inspect(preset, executable, None, &BiosContext::default())
        .map_err(|_| "Required BIOS or firmware missing")?;
    for entry in &status.requirements {
        crate::log::emulator_firmware(if entry.need == Need::Required && entry.validation < Validation::Verified { "WARN" } else { "INFO" },
            format_args!("{preset} {}: {:?}", entry.label, entry.validation));
    }
    if status.requirements.iter().any(|entry| entry.need == Need::Required && entry.validation < Validation::Verified) {
        return Err("Required BIOS or firmware missing");
    }
    Ok(())
}

/// Request 128: every folder of the BIOS folder (and every archive unpacked from it) is offered to one
/// emulator in turn; files that are not this emulator's are simply not taken.
pub(crate) fn import_from_folders(preset: &str, executable: &str, bios_folder: Option<&str>, arguments: &[String],
    inbox: &Path, sources: &[PathBuf], files: &[PathBuf],
) -> Option<InboxOutcome> {
    let context = BiosContext { arguments: Some(arguments.to_vec()), ..Default::default() };
    let mut outcome = InboxOutcome { copied: false, pending_emulator: false, missing: Vec::new(), found: Vec::new(), required_missing: false };
    let first = inspect(preset, executable, bios_folder, &context).ok()?;
    if first.requirements.is_empty() || !first.can_import { return None; }
    if matches!(preset, "duckstation" | "pcsx2") {
        // One valid regional BIOS is enough to start the emulator. Keep importing the other
        // regions as they become available, including aliases staged in separate directories.
        if !files.is_empty() {
            match import_candidates(preset, executable, bios_folder, inbox.to_str()?, &context, Some(files)) {
                Ok(status) => {
                    outcome.copied = status.import_state == Some(ImportState::Copied);
                    outcome.pending_emulator = status.import_state == Some(ImportState::PendingEmulator);
                }
                Err(error) if error == MISMATCH => {}
                Err(error) => crate::log::info(&format!("bios folder: {preset} did not complete the regional BIOS import ({error})")),
            }
        }
    } else if first.requirements.iter().any(|requirement| !requirement.found) {
        for source in sources {
            let Some(text) = source.to_str() else { continue };
            match import_file(preset, executable, bios_folder, text, &context) {
                Ok(status) => {
                    outcome.copied |= status.import_state == Some(ImportState::Copied);
                    outcome.pending_emulator |= status.import_state == Some(ImportState::PendingEmulator);
                    if status.requirements.iter().all(|requirement| requirement.found) || outcome.pending_emulator { break; }
                }
                Err(error) if error == MISMATCH => {}
                Err(error) => crate::log::info(&format!("bios folder: {preset} did not take {} ({error})", source.display())),
            }
        }
    }
    let last = inspect(preset, executable, bios_folder, &context).ok()?;
    for requirement in last.requirements {
        // The file names the player would look for, not Aster's label for them.
        let names = if requirement.filenames.is_empty() { requirement.label } else { requirement.filenames.join(", ") };
        if requirement.found { outcome.found.push(names); }
        else {
            outcome.required_missing |= requirement.need == Need::Required;
            outcome.missing.push(names);
        }
    }
    Some(outcome)
}

#[tauri::command]
pub async fn import_emulator_bios(
    app: tauri::AppHandle,
    preset: String,
    executable: String,
    folder: Option<String>,
    file: String,
    context: Option<BiosContext>,
) -> Result<BiosStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut status = import_file(
            &preset,
            &executable,
            folder.as_deref(),
            &file,
            &context.unwrap_or_default(),
        )?;
        if status.source_use == Some(FirmwareSourceUse::CopiedAndActive) {
            let (profiles, mut unresolved) = crate::emulators::xemu_firmware_consumers(&app.state::<AppState>());
            if let Some(source) = local(&file) {
                for (binary, arguments) in profiles {
                    match xemu_firmware_config(&binary, &arguments) {
                        Some(profile) if profile.uses_supplied_file(&source) => {
                            status.source_use = Some(FirmwareSourceUse::OriginalInUse);
                            return Ok(status);
                        }
                        Some(_) => {}
                        None => unresolved = true,
                    }
                }
            } else {
                unresolved = true;
            }
            if unresolved { status.source_use = None; }
        }
        Ok(status)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Andrea, 10 Dec (E33): the emulator's pop-up in Settings opens the folder it is installed in.
#[tauri::command]
pub async fn open_emulator_folder(app: tauri::AppHandle, executable: String) -> Result<(), String> {
    let parent = tauri::async_runtime::spawn_blocking(move || executable_parent(&executable)).await
        .map_err(|error| error.to_string())?.ok_or("Choose the emulator executable")?;
    crate::launcher::open_folder(app, parent.to_string_lossy().into_owned()).await
}

#[tauri::command]
pub async fn open_emulator_setup(executable: String, arguments: Option<Vec<String>>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let parent = executable_parent(&executable).ok_or("Choose the emulator executable")?;
        let binary = Path::new(&executable);
        let _azahar = crate::emulators::azahar_video::prepare_setup(binary)?;
        let _pcsx2 = crate::emulators::pcsx2_video::prepare_setup(binary)?;
        let _duckstation = crate::emulators::duckstation_video::prepare_setup(binary)?;
        let _audio = crate::emulators::emulator_audio::prepare_setup(binary)?;
        let mut command = std::process::Command::new(binary);
        command.current_dir(&parent);
        let config_pair = if binary.file_name().is_some_and(|name| name.eq_ignore_ascii_case("xemu.exe")) {
            arguments.as_deref().and_then(|args| args.windows(2).find(|pair| pair[0] == "-config_path"))
        } else {
            None
        };
        let _xemu = if let Some(pair) = config_pair {
            let target = xemu_settings_path(&parent, pair, roaming_appdata).ok_or(XEMU_CONFIG)?;
            let path = target.file.into_os_string().into_string().map_err(|_| XEMU_CONFIG)?;
            let config_args = ["-config_path".to_owned(), path];
            command.args(&config_args);
            crate::emulators::xemu_video::prepare(binary, &config_args, None, None, &Default::default())?.0
        } else {
            crate::emulators::xemu_video::prepare_setup(binary)?
        };
        let child = command.spawn().map_err(|_| "Could not open the emulator")?;
        crate::launcher::focus_known_program(child.id());
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

static CONFIG: Mutex<()> = Mutex::new(());

pub(crate) fn retroarch_launch_config(
    state: &AppState,
    bios_folder: Option<&str>,
    video: &str,
) -> Result<Option<String>, String> {
    if bios_folder.is_none() && video.is_empty() {
        return Ok(None);
    }
    let mut content = String::from("config_save_on_exit = \"false\"\n");
    if let Some(raw) = bios_folder {
        let folder = local(raw).filter(|path| path.is_dir()).ok_or(CHOOSE_FOLDER)?;
        let folder = folder.to_str().filter(|path| !path.contains('"')).ok_or(CHOOSE_FOLDER)?;
        content.push_str(&format!("system_directory = \"{}\"\n", folder.replace('\\', "/")));
    }
    content.push_str(video);
    let _guard = CONFIG
        .lock()
        .map_err(|_| "Could not prepare the emulator settings")?;
    let base = state.dir().join("emulation");
    let digest = Sha256::digest(content.as_bytes());
    let config = base.join(format!("retroarch-{digest:x}.cfg"));
    let failure = "Could not prepare the emulator settings";
    fs::create_dir_all(&base).map_err(|_| failure)?;
    if !crate::emulators::rom_discovery::plain_path(&base) {
        return Err(failure.into());
    }
    let matches_config = || crate::emulators::rom_discovery::plain_path(&config) &&
        fs::metadata(&config).ok().is_some_and(|meta| meta.is_file() && meta.len() == content.len() as u64) &&
        fs::read(&config).ok().as_deref() == Some(content.as_bytes());
    if !matches_config() {
        let id = COPY_ID.fetch_add(1, Ordering::Relaxed);
        let temp = base.join(format!(".retroarch-{}-{id}.tmp", std::process::id()));
        let mut file = OpenOptions::new().create_new(true).write(true).open(&temp).map_err(|_| failure)?;
        let written = std::io::Write::write_all(&mut file, content.as_bytes()).and_then(|_| file.sync_all());
        drop(file);
        let published = written.and_then(|_| publish_file(&temp, &config, false));
        let _ = fs::remove_file(&temp);
        if published.is_err() && !matches_config() {
            return Err(failure.into());
        }
    }
    let path = config.to_str().filter(|path| !path.contains('|')).ok_or(failure)?;
    Ok(Some(path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let id = COPY_ID.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("aster-bios-test-{}-{id}", std::process::id()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if self.0.parent() == Some(std::env::temp_dir().as_path()) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn rpcs3_vfs_tracks_only_unambiguous_root_entries() {
        let contents = "\u{feff}---\n'$(EmulatorDir)': \"D:/Emulators\"\n'/dev_flash/': 'local # firmware' # comment\nOther:\n  /dev_flash/: ignored\n";
        assert_eq!(rpcs3_vfs_mounts(contents),
            Some([Some("D:/Emulators".into()), Some("local # firmware".into())]));
        assert_eq!(rpcs3_vfs_scalar("'folder ''1'''"), Some("folder '1'".into()));
        assert_eq!(rpcs3_vfs_scalar("local#firmware # comment"), Some("local#firmware".into()));
        assert!(rpcs3_vfs_mounts("/dev_flash/: default\n'/dev_flash/': another\n").is_none());
        assert!(rpcs3_vfs_mounts("/dev_flash/:\n  path: another\n").is_none());
        assert!(rpcs3_vfs_mounts("/dev_flash/: D:/firmware\nOther: [unterminated\n").is_none());
        assert!(rpcs3_vfs_mounts("/dev_flash/: D:/firmware\nOther:\n  name: \"unterminated\n").is_none());
        assert!(rpcs3_vfs_mounts("<<: *defaults\n").is_none());
        assert!(rpcs3_vfs_mounts("---\n---\n").is_none());
    }

    #[test]
    fn rpcs3_data_root_matches_windows_path_precedence() {
        let fixture = Fixture::new();
        let executable = fixture.write("app/rpcs3.exe", b"fixture");
        let parent = executable.parent().unwrap();
        let external = fixture.0.join("external");
        let with_delimiter = std::ffi::OsString::from(format!("{}/", external.display()));
        assert_eq!(rpcs3_data_root(parent, None).as_deref(), Some(parent));
        assert_eq!(rpcs3_data_root(parent, Some(&with_delimiter)), Some(external.clone()));
        assert_eq!(rpcs3_data_root(parent, Some(external.as_os_str())), Some(fixture.0.clone()));
        fs::create_dir(parent.join("portable")).unwrap();
        assert_eq!(rpcs3_data_root(parent, Some(&with_delimiter)), Some(parent.join("portable")));
    }

    #[test]
    fn required_fds_and_optional_gba_are_separate() {
        let fixture = Fixture::new();
        let fds = fixture.write("source/disksys.rom", &[1; 8192]);
        fixture.write("source/gba_bios.bin", &[2; 16384]);
        let destination = fixture.0.join("empty");
        fs::create_dir(&destination).unwrap();
        let folder = destination.to_str();
        let context = BiosContext {
            platform: Some("fds".into()),
            source_folder: fds.parent().unwrap().to_str().map(str::to_owned),
            ..Default::default()
        };

        let before = inspect("mesen", "", folder, &context).unwrap();
        assert_eq!(before.need, Need::Required);
        assert!(!before.requirements[0].found && before.requirements[0].source_available);
        assert_eq!(before.folder_kind, Some(FolderKind::Chosen));
        assert_ne!(before.source_folder, before.folder);
        let after = import_file(
            "mesen",
            "",
            folder,
            fds.parent().unwrap().to_str().unwrap(),
            &context,
        )
        .unwrap();
        assert_eq!(after.import_state, Some(ImportState::Copied));
        assert_eq!(after.requirements[0].validation, Validation::Candidate);
        assert!(!destination.join("gba_bios.bin").is_file());
        assert_eq!(
            import_file("mesen", "", folder, fds.to_str().unwrap(), &context)
                .unwrap()
                .import_state,
            Some(ImportState::AlreadyPresent)
        );
        let same = destination.join("disksys.rom");
        assert_eq!(
            import_file("mesen", "", folder, same.to_str().unwrap(), &context)
                .unwrap()
                .import_state,
            Some(ImportState::AlreadyPresent)
        );
        fs::write(&fds, [3; 8192]).unwrap();
        assert_eq!(
            import_file("mesen", "", folder, fds.to_str().unwrap(), &context)
                .err()
                .as_deref(),
            Some(COLLISION)
        );
        assert_eq!(fs::read(same).unwrap(), vec![1; 8192]);

        assert_eq!(
            rules(
                "mesen",
                "",
                &BiosContext {
                    platform: Some("nes".into()),
                    ..Default::default()
                },
                None,
            )
            .0,
            Need::None
        );
    }

    #[test]
    fn mgba_firmware_is_optional_and_scoped_to_the_platform() {
        let fixture = Fixture::new();
        let executable = fixture.write("mGBA/mgba.exe", b"fixture, must never run");
        fixture.write("mGBA/portable.ini", b"");
        let original_config = b"[ports.qt]\r\nuseBios=0\r\nvolume=95\r\ngba.bios=custom.bin\r\n";
        let config_file = fixture.write("mGBA/config.ini", original_config);
        let original_qt = b"[General]\r\nfoo=keep\r\n";
        let qt_file = fixture.write("mGBA/qt.ini", original_qt);
        let source = fixture.write("Emulation/bios/gba_bios.bin", &[4; 16384]);
        let source_folder = source.parent().unwrap().to_str();
        for (platform, name) in [
            ("gba", "gba_bios.bin"),
            ("gb", "gb_bios.bin"),
            ("gbc", "gbc_bios.bin"),
        ] {
            let context = BiosContext {
                platform: Some(platform.into()),
                ..Default::default()
            };
            let status = inspect(
                "mgba",
                executable.to_str().unwrap(),
                source_folder,
                &context,
            )
            .unwrap();
            assert_eq!(status.need, Need::Optional);
            assert_eq!(
                status.folder.as_deref(),
                executable.parent().unwrap().to_str()
            );
            assert!(!status.firmware_via_emulator);
            assert_eq!(status.requirements.len(), 1);
            assert_eq!(status.requirements[0].filenames, [name]);
            assert!(!status.requirements[0].found && !status.requirements[0].source_available);
        }
        let context = BiosContext {
            platform: Some("gba".into()),
            ..Default::default()
        };
        let result = import_file(
            "mgba",
            executable.to_str().unwrap(),
            source_folder,
            source.to_str().unwrap(),
            &context,
        );
        assert_eq!(result.err().as_deref(), Some(MISMATCH));
        assert!(!executable.parent().unwrap().join("gba_bios.bin").exists());
        assert_eq!(fs::read(config_file).unwrap(), original_config);
        assert_eq!(fs::read(qt_file).unwrap(), original_qt);
    }

    #[test]
    fn mgba_portable_marker_and_installed_data_root_are_distinct() {
        let fixture = Fixture::new();
        let executable = fixture.write("mGBA/mgba.exe", b"fixture, must never run");
        // The presence of config.ini alone does not make an installed mGBA portable.
        fixture.write("mGBA/config.ini", b"[ports.qt]\nvolume=95\n");
        let parent = executable.parent().unwrap();
        let roaming = fixture.0.join("Roaming AppData");
        assert_eq!(
            mgba_data_directory(parent, || Some(roaming.clone())),
            Some(roaming.join("mGBA"))
        );
        fixture.write("mGBA/portable.ini", b"");
        assert_eq!(
            mgba_data_directory(parent, || panic!(
                "Portable lookup must not read roaming data"
            )),
            Some(parent.to_path_buf())
        );
    }

    #[cfg(windows)]
    #[test]
    fn mgba_checks_file_contents_instead_of_the_name() {
        let expected = "a9993e364706816aba3e25717850c26c9cd0d89d";
        assert!(mgba_hash_matches(&b"abc"[..], 3, expected));
        assert!(!mgba_hash_matches(&b"abd"[..], 3, expected));
        assert!(!mgba_hash_matches(&b"abc"[..], 4, expected));
    }

    #[test]
    fn retroarch_core_places_named_firmware_in_configured_subfolder() {
        let fixture = Fixture::new();
        let executable = fixture.write("retroarch.exe", b"fixture, must never run");
        fixture.write(
            "retroarch.cfg",
            b"system_directory = \"Configured BIOS\"\nlibretro_info_path = \"test-info\"\n",
        );
        fixture.write("test-info/test_libretro.info",
            b"firmware_count=2\nfirmware0_path=\"dc/dc_boot.bin\"\nfirmware0_opt=\"false\"\nfirmware1_path=\"optional.dat\"\nfirmware1_opt=\"true\"\n");
        let boot = fixture.write("input/dc_boot.bin", &vec![7; 2_097_152]);
        fixture.write("input/optional.dat", b"synth");
        fixture.write("input/ignored.bin", b"not firmware for this core");
        let source_folder = boot.parent().unwrap().to_str().unwrap();
        let context = BiosContext {
            core: Some("test_libretro.dll".into()),
            source_folder: Some(source_folder.into()),
            ..Default::default()
        };
        let executable = executable.to_str().unwrap();
        let before = inspect("retroarch", executable, None, &context).unwrap();
        let destination = fixture.0.join("Configured BIOS");
        assert_eq!(before.folder_kind, Some(FolderKind::Configured));
        assert!(!destination.exists(), "Check must be read-only");
        assert_eq!(before.need, Need::Required);
        assert_eq!(before.requirements[1].need, Need::Optional);
        let after = import_file("retroarch", executable, None, source_folder, &context).unwrap();
        assert_eq!(after.import_state, Some(ImportState::Copied));
        assert!(
            destination.join("dc/dc_boot.bin").is_file()
                && destination.join("optional.dat").is_file()
        );
        assert!(!destination.join("ignored.bin").exists());
        assert!(after.requirements.iter().all(|entry| entry.found));
    }

    #[test]
    fn verifies_ps2_rom_directory_and_rejects_bad_pup_headers() {
        let fixture = Fixture::new();
        let mut ps2 = vec![0; 4_194_304];
        ps2[0..14].copy_from_slice(b"0200AC20040614");
        ps2[16..22].copy_from_slice(b"RESET\0");
        ps2[32..39].copy_from_slice(b"ROMVER\0");
        ps2[44..48].copy_from_slice(&14_u32.to_le_bytes());
        let ps2 = fixture.write("dump.bin", &ps2);
        assert_eq!(
            Firmware::Ps2.rule(Need::Required).validate(&ps2, false),
            Validation::Verified
        );
        let mut pup = vec![0; 129];
        pup[0..8].copy_from_slice(b"SCEUF\0\0\0");
        pup[24..32].copy_from_slice(&1_u64.to_be_bytes());
        pup[32..40].copy_from_slice(&112_u64.to_be_bytes());
        pup[40..48].copy_from_slice(&17_u64.to_be_bytes());
        let file = fixture.write("PS3UPDAT.PUP", &pup);
        assert_eq!(
            Firmware::Ps3.rule(Need::Required).validate(&file, false),
            Validation::Verified
        );
        pup[40..48].copy_from_slice(&18_u64.to_be_bytes());
        fs::write(&file, pup).unwrap();
        assert_eq!(
            Firmware::Ps3.rule(Need::Required).validate(&file, false),
            Validation::Missing
        );
        assert!(safe_relative("../external.bin").is_none());
    }

    #[test]
    fn regional_sweep_adds_each_bios_without_replacing_an_installed_one() {
        let fixture = Fixture::new();
        let executable = fixture.write("PCSX2/pcsx2-qt.exe", b"never launched");
        fixture.write("PCSX2/portable.txt", b"");
        let mut firmware = vec![0; 4_194_304];
        firmware[0..14].copy_from_slice(b"0200AC20040614");
        firmware[16..22].copy_from_slice(b"RESET\0");
        firmware[32..39].copy_from_slice(b"ROMVER\0");
        firmware[44..48].copy_from_slice(&14_u32.to_le_bytes());
        let existing = fixture.write("PCSX2/bios/usa.bin", &firmware);
        firmware[0..14].copy_from_slice(b"0200EC20040614");
        let european = fixture.write("inbox/europe/europe.bin", &firmware);
        firmware[0..14].copy_from_slice(b"0200JC20040614");
        let japanese = fixture.write("inbox/japan/japan.bin", &firmware);
        let conflict = fixture.write("inbox/duplicates/usa.bin", &firmware);
        let sweep = |files: &[PathBuf]| {
            import_from_folders("pcsx2", executable.to_str().unwrap(), None, &[], &fixture.0.join("inbox"), &[], files).unwrap()
        };
        let files = [european, japanese, conflict];
        let first = sweep(&files);
        assert!(first.copied && !first.required_missing);
        assert_eq!(&fs::read(&existing).unwrap()[..14], b"0200AC20040614");
        for file in &files[..2] {
            let target = existing.with_file_name(file.file_name().unwrap());
            assert_eq!(fs::read(target).unwrap(), fs::read(file).unwrap());
        }
        let second = sweep(&files);
        assert!(!second.copied && !second.required_missing);
    }

    #[test]
    fn xemu_settings_location_matches_portable_roaming_and_explicit_profiles() {
        let fixture = Fixture::new();
        let binary = fixture.write("Xbox/xemu.exe", b"never launched");
        let parent = executable_parent(binary.to_str().unwrap()).unwrap();
        let legacy = fixture.write("Roaming/xemu/xemu.toml", b"# old location");
        let roaming = local(legacy.parent().unwrap().parent().unwrap().to_str().unwrap()).unwrap();
        let planned = xemu_settings_path(&parent, &[], || Some(roaming.clone())).unwrap();
        assert_eq!(planned.file, roaming.join("xemu/xemu/xemu.toml"));
        assert!(!planned.file.exists());

        fixture.write("Xbox/xemu.toml", b"# portable");
        assert_eq!(xemu_settings_path(&parent, &[], || None).unwrap().file, parent.join("xemu.toml"));
        fixture.write("Xbox/Previous settings/Old Xbox profile.toml", b"# explicit");
        let mut arguments = vec!["-config_path".into(), "Previous settings/Old Xbox profile.toml".into(),
            "-dvd_path".into(), "{rom}".into()];
        assert_eq!(xemu_settings_path(&parent, &arguments, || None).unwrap().file,
            parent.join("Previous settings/Old Xbox profile.toml"));
        let mut duplicate_dvd = arguments.clone();
        duplicate_dvd.extend(["-dvd_path".into(), "another.iso".into()]);
        assert!(xemu_settings_path(&parent, &duplicate_dvd, || None).is_none());
        arguments.extend(["--full-screen".into(), "--snapshot".into()]);
        assert!(xemu_settings_path(&parent, &arguments, || None).is_some());
        arguments.extend(["-bios".into(), "Specific flash.bin".into()]);
        assert!(xemu_settings_path(&parent, &arguments, || None).is_none());
    }

    #[test]
    fn xemu_disk_header_distinguishes_autonomous_images_from_other_files() {
        let version2 = xbox_disk_header_fixture(2);
        let version3 = xbox_disk_header_fixture(3);
        let read = |bytes: &[u8]| xbox_disk_is_self_contained(io::Cursor::new(bytes), bytes.len() as u64);
        assert_eq!(read(&version2), Some(true));
        assert_eq!(read(&version3), Some(true));

        let mut shape = version3.clone();
        shape[40..48].copy_from_slice(&512u64.to_be_bytes());
        assert_eq!(read(&shape), None, "Refcount and L1 tables overlap");
        assert_eq!(read(&version3[..1536]), None, "Missing L1 table");
        let mut snapshots = version3.clone();
        snapshots[60..64].copy_from_slice(&65537u32.to_be_bytes());
        assert_eq!(read(&snapshots), None, "Snapshot count above the native limit");

        let mut compression = version3.clone();
        compression[100..104].copy_from_slice(&112u32.to_be_bytes());
        compression[104] = 3;
        assert_eq!(read(&compression), None, "Unknown compression type");

        let mut backed = version3.clone();
        backed[8..16].copy_from_slice(&160u64.to_be_bytes());
        backed[16..20].copy_from_slice(&11u32.to_be_bytes());
        backed[160..171].copy_from_slice(b"base.qcow2 ");
        assert_eq!(read(&backed), Some(false));

        let mut external = version3.clone();
        external[72..80].copy_from_slice(&4u64.to_be_bytes());
        assert_eq!(read(&external), Some(false));
        external[72..80].fill(0);
        external[104..108].copy_from_slice(&0x44415441u32.to_be_bytes());
        external[108..112].copy_from_slice(&8u32.to_be_bytes());
        assert_eq!(read(&external), Some(false));
        external[108..112].copy_from_slice(&512u32.to_be_bytes());
        assert_eq!(read(&external), None, "Extension outside the first cluster");
    }

    fn xbox_disk_header_fixture(version: u32) -> Vec<u8> {
        let mut disk = vec![0u8; 2048];
        disk[..4].copy_from_slice(b"QFI\xfb");
        disk[4..8].copy_from_slice(&version.to_be_bytes());
        disk[20..24].copy_from_slice(&9u32.to_be_bytes());
        disk[24..32].copy_from_slice(&(1024 * 1024u64).to_be_bytes());
        disk[36..40].copy_from_slice(&32u32.to_be_bytes());
        disk[40..48].copy_from_slice(&1536u64.to_be_bytes());
        disk[48..56].copy_from_slice(&512u64.to_be_bytes());
        disk[56..60].copy_from_slice(&1u32.to_be_bytes());
        disk[512..520].copy_from_slice(&1024u64.to_be_bytes());
        if version == 3 {
            disk[96..100].copy_from_slice(&4u32.to_be_bytes());
            disk[100..104].copy_from_slice(&104u32.to_be_bytes());
        }
        disk
    }

    #[test]
    fn xemu_adds_copied_firmware_and_preserves_original_configuration() {
        let fixture = Fixture::new();
        let exe = fixture.write("xemu.exe", b"synthetic exe, never launched");
        let original = "# keep this comment\n[sys.files]\nbootrom_path = \"existing_mcpx.bin\"\n[ui]\nshow_menubar = false\n";
        let config = fixture.write("xemu.toml", original.as_bytes());
        let existing = fixture.write("existing_mcpx.bin", &[3u8; 512]);
        let imported = fixture.write("EmuDeck/bios/mcpx_1.0.bin", &[4u8; 512]);
        fixture.write("EmuDeck/bios/complex_4627.bin", &[5u8; 262_144]);
        let image = fixture.write("EmuDeck/bios/xbox_hdd.qcow2", &xbox_disk_header_fixture(3));
        let source = imported.parent().unwrap().to_str().unwrap();
        let context = BiosContext {
            source_folder: Some(source.into()),
            ..Default::default()
        };
        let executable = exe.to_str().unwrap();
        let initial = inspect("xemu", executable, None, &context).unwrap();
        let bios = fixture.0.join("bios");
        assert!(initial.can_import && !bios.exists());
        let installed = import_file("xemu", executable, None, source, &context).unwrap();
        assert_eq!(installed.import_state, Some(ImportState::Copied));
        assert!(installed.configuration_applied);
        assert!(
            !bios.join("mcpx_1.0.bin").exists(),
            "Keep the configured original MCPX"
        );
        assert_eq!(fs::read(existing).unwrap(), vec![3u8; 512]);
        assert_eq!(
            fs::read(bios.join("xbox_hdd.qcow2")).unwrap(),
            fs::read(image).unwrap()
        );
        assert_eq!(
            fs::read(fixture.0.join("xemu.toml.aster-original")).unwrap(),
            original.as_bytes()
        );
        let edited = fs::read_to_string(config).unwrap();
        assert!(
            edited.contains("# keep this comment")
                && edited.contains("show_menubar = false")
                && edited.contains("bootrom_path = \"existing_mcpx.bin\"")
                && edited.contains("hdd_path")
        );
        assert!(installed.requirements.iter().all(|rule| rule.found));
        let repeated = import_file("xemu", executable, None, source, &context).unwrap();
        assert_eq!(repeated.import_state, Some(ImportState::AlreadyPresent));
        assert!(!repeated.configuration_applied);
    }

    #[test]
    fn xemu_accepts_identical_flash_aliases_but_keeps_distinct_roms_ambiguous() {
        let fixture = Fixture::new();
        let executable = fixture.write("xemu.exe", b"synth, never launched");
        let config = fixture.write("xemu.toml", b"[sys.files]\n");
        let boot = fixture.write("input/mcpx_1.0.bin", &[4u8; 512]);
        let alias = fixture.write("input/Complex_4627v1.03.bin", &[5u8; 262_144]);
        let canonical = fixture.write("input/Complex_4627.bin", &[6u8; 262_144]);
        let disk = fixture.write("input/xbox_hdd.qcow2", &xbox_disk_header_fixture(3));
        let saturn = fixture.write("input/saturn_bios.bin", &[7u8; 524_288]);
        let neo_geo = fixture.write("input/neocdz/uni-bioscd33.rom", &[8u8; 524_288]);
        let directory = boot.parent().unwrap().to_string_lossy().into_owned();
        let exe = executable.to_str().unwrap();
        let context = BiosContext::default();
        let error = import_file("xemu", exe, None, &directory, &context).err().unwrap();
        assert_eq!(error, "Choose one BIOS file for each requirement");
        assert!(!fixture.0.join("bios").exists());
        assert_eq!(fs::read(&config).unwrap(), b"[sys.files]\n");

        fs::copy(&canonical, &alias).unwrap();
        let files = [saturn, neo_geo, boot, alias.clone(), canonical, disk];
        let sweep = import_candidates("xemu", exe, None, &directory, &context, Some(&files)).unwrap();
        assert!(sweep.requirements.iter().all(|rule| rule.found));
        let active = xemu_firmware_config(exe, &[]).unwrap();
        assert_eq!(active.files["Xbox Flash ROM"].file_name().unwrap(), "complex_4627.bin");
        assert!(!fixture.0.join("bios/Complex_4627v1.03.bin").exists());
        assert!(!fixture.0.join("bios/saturn_bios.bin").exists());
        assert!(!fixture.0.join("bios/uni-bioscd33.rom").exists());
        assert_eq!(fs::read(alias).unwrap(), vec![6u8; 262_144]);
        assert_eq!(import_file("xemu", exe, None, &directory, &context).unwrap().import_state, Some(ImportState::AlreadyPresent));
    }

    #[test]
    fn melonds_partial_import_preserves_settings_then_binds_complete_ds_set() {
        let fixture = Fixture::new();
        let executable = fixture.write("melonDS.exe", b"synth, never launched");
        let settings = "# keep line\n[Emu]\nDirectBoot = true\nExternalBIOSEnable = false\n[DS]\nBIOS7Path = \"existing.bin\"\n[DSi]\nNANDPath = \"untouched.img\"\n[User]\nother = [1, 2]\n";
        let path = fixture.write("portable/melonDS.toml", settings.as_bytes());
        let keep = fixture.write("portable/existing.bin", &[9u8; 16_384]);
        fixture.write("input/bios7.bin", &[8u8; 16_384]);
        let arm9 = fixture.write("input/bios9.bin", &[7u8; 4_096]);
        let exe = executable.to_str().unwrap();
        let options = BiosContext {
            platform: Some("nds".into()),
            ..Default::default()
        };
        let initial = inspect("melonds", exe, None, &options).unwrap();
        assert_eq!(initial.need, Need::Optional);
        assert!(initial.requirements[0].found);
        let partial = import_file("melonds", exe, None, arm9.to_str().unwrap(), &options).unwrap();
        assert_eq!(partial.import_state, Some(ImportState::Copied));
        assert!(!partial.configuration_applied);
        assert_eq!(fs::read_to_string(&path).unwrap(), settings);
        assert!(!path.with_file_name("melonDS.toml.aster-original").exists());

        fixture.write("input/firmware.bin", &[6u8; 262_144]);
        let source = arm9.parent().unwrap().to_str().unwrap();
        let complete = import_file("melonds", exe, None, source, &options).unwrap();
        assert!(complete.configuration_applied);
        assert!(complete.requirements.iter().all(|entry| entry.found));
        let firmware = fixture.0.join("portable/bios/firmware.bin");
        assert_eq!(fs::read(firmware).unwrap(), vec![6u8; 262_144]);
        let original = path.with_file_name("melonDS.toml.aster-original");
        assert_eq!(fs::read_to_string(&original).unwrap(), settings);
        assert_eq!(fs::read(&keep).unwrap(), vec![9u8; 16_384]);
        let configured = melon_config(exe).unwrap().unwrap();
        assert!(configured.enabled);
        let current = fs::read_to_string(&path).unwrap();
        assert!(
            current.contains("# keep line")
                && current.contains("NANDPath = \"untouched.img\"")
                && current.contains("other = [1, 2]")
        );
        let again = import_file("melonds", exe, None, source, &options).unwrap();
        assert_eq!(again.import_state, Some(ImportState::AlreadyPresent));
        assert!(!again.configuration_applied);
        assert_eq!(fs::read_to_string(&original).unwrap(), settings);
    }

    #[test]
    fn melonds_legacy_preserves_settings_and_dsi_is_manual() {
        let fixture = Fixture::new();
        let executable = fixture.write("melonDS.exe", b"not launched");
        let initial = "; untouched\r\nConsoleType=0\r\nScreenGap=9\r\nExternalBIOSEnable=0\r\nDirectBoot=1\r\nDSiNANDPath=C:\\keep\\dsi.img\r\n";
        let path = fixture.write("melonDS.ini", initial.as_bytes());
        let bios = fixture.write("input/bios7.bin", &[2u8; 16_384]);
        fixture.write("input/bios9.bin", &[3u8; 4_096]);
        fixture.write("input/firmware.bin", &[4u8; 131_072]);
        let exe = executable.to_str().unwrap();
        let source = bios.parent().unwrap().to_str().unwrap();
        let legacy = import_file("melonds", exe, None, source, &BiosContext::default()).unwrap();
        assert!(legacy.configuration_applied);
        let updated = fs::read_to_string(&path).unwrap();
        assert!(
            updated.contains("ExternalBIOSEnable=1\r\n")
                && updated.contains("DSiNANDPath=C:\\keep\\dsi.img\r\n")
                && updated.contains("ScreenGap=9\r\n")
                && updated.contains("; untouched\r\n")
        );
        assert!(melon_config(exe).unwrap().unwrap().enabled);
        assert!(!path.with_extension("toml").exists());
        assert_eq!(
            fs::read_to_string(path.with_file_name("melonDS.ini.aster-original")).unwrap(),
            initial
        );

        let advanced = BiosContext {
            platform: Some("dsi".to_owned()),
            ..Default::default()
        };
        assert_eq!(
            import_file("melonds", exe, None, source, &advanced)
                .err()
                .as_deref(),
            Some(MELONDS_DSI)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), updated);
    }

    #[test]
    fn melonds_refuses_short_firmware_without_direct_boot() {
        let fixture = Fixture::new();
        let executable = fixture.write("melonDS.exe", b"not launched");
        let text = "[Emu]\nDirectBoot = false\nExternalBIOSEnable = false\n";
        let path = fixture.write("portable/melonDS.toml", text.as_bytes());
        let bios = fixture.write("input/bios7.bin", &[2u8; 16_384]);
        fixture.write("input/bios9.bin", &[3u8; 4_096]);
        fixture.write("input/firmware.bin", &[4u8; 131_072]);
        let source = bios.parent().unwrap().to_str().unwrap();
        let result = import_file(
            "melonds",
            executable.to_str().unwrap(),
            None,
            source,
            &BiosContext::default(),
        );
        assert_eq!(result.err().as_deref(), Some(MELONDS_BOOT));
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        assert!(!path.parent().unwrap().join("bios").exists());
        assert!(!path.with_file_name("melonDS.toml.aster-original").exists());
        let short = fixture.write("portable/short.bin", &[4u8; 131_072]);
        fs::write(&path, format!("{text}[DS]\nFirmwarePath = \"short.bin\"\n")).unwrap();
        fixture.write("input/firmware.bin", &[5u8; 262_144]);
        let repaired = import_file(
            "melonds",
            executable.to_str().unwrap(),
            None,
            source,
            &BiosContext::default(),
        )
        .unwrap();
        assert!(repaired.configuration_applied);
        let active = melon_config(executable.to_str().unwrap()).unwrap().unwrap();
        assert_eq!(
            active
                .files
                .get("Nintendo DS firmware")
                .unwrap()
                .file_name()
                .unwrap(),
            "firmware.bin"
        );
        assert_eq!(fs::metadata(short).unwrap().len(), 131_072);
    }
}
