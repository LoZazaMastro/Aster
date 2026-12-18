//! Console (game) language for emulators that keep it only in a binary system file:
//! PCSX2 (BIOS NVRAM), Azahar (3DS CFG save) and xemu (Xbox EEPROM).
//!
//! The file must already exist (the emulator creates it on its first boot: Aster never invents
//! NVRAM or EEPROM data), the emulator must be closed, and a value the user picked by hand is kept:
//! Aster changes the byte only while it still holds the console default or the value Aster wrote
//! last time. Every write keeps a one-time backup of the original and replaces the file atomically.

use std::fs;
use std::path::{Path, PathBuf};

const ERROR: &str = "Could not set the console language";

/// Applies `language` (Aster's code: "it", "pt-br", "zh-hans"…) to the emulator's system file.
/// Unsupported cases (missing file, unknown layout, custom profile, language the console lacks)
/// leave everything untouched and return Ok.
pub(crate) fn apply(preset: &str, executable: &Path, args: &[String], language: &str) -> Result<(), &'static str> {
    let Some(root) = executable.parent() else { return Ok(()) };
    let edit = match preset {
        "pcsx2" => pcsx2(root, args, language),
        "azahar" => azahar(root, args, language),
        "xemu" => xemu(root, args, language),
        _ => None,
    };
    let Some(edit) = edit else { return Ok(()) };
    if running(executable) { return Ok(()); }
    edit.write()
}

/// `path` when it lies inside the emulator folder `root` with no `..`, no outside absolute path and
/// no link, junction or other reparse point on the way: configuration that points elsewhere (an
/// EmuDeck folder, another drive) is the user's own setup and is never written.
fn inside(root: &Path, path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let base = root.canonicalize().ok()?;
    let rest = path.strip_prefix(root).ok()?;
    if !rest.components().all(|part| matches!(part, Component::Normal(_))) { return None; }
    let mut walk = root.to_path_buf();
    for part in rest.components() {
        walk.push(part);
        match fs::symlink_metadata(&walk) {
            Ok(metadata) if reparse(&metadata) => return None,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => return None,
        }
    }
    if fs::symlink_metadata(root).map_or(true, |metadata| reparse(&metadata)) { return None; }
    match path.canonicalize() {
        Ok(real) => real.starts_with(&base).then(|| path.to_path_buf()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(path.to_path_buf()),
        Err(_) => None,
    }
}

fn reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    { use std::os::windows::fs::MetadataExt; metadata.file_attributes() & 0x400 != 0 || metadata.file_type().is_symlink() }
    #[cfg(not(windows))]
    { metadata.file_type().is_symlink() }
}

/// One value inside one binary file, with the console's default and the code to write.
struct Edit {
    root: PathBuf,
    file: PathBuf,
    write_value: fn(&mut [u8], u32) -> Option<()>,
    read_value: fn(&[u8]) -> Option<u32>,
    default: u32,
    wanted: u32,
    size: std::ops::RangeInclusive<usize>,
}

impl Edit {
    fn write(&self) -> Result<(), &'static str> {
        let Some(file) = inside(&self.root, &self.file) else { return Ok(()) };
        let memo = sidecar(&file, "aster-language");
        let backup = sidecar(&file, "aster-backup");
        // The file and every companion must be plain files inside the emulator folder (or absent).
        if !plain_file(&file) || [&memo, &backup].iter().any(|path| inside(&self.root, path).is_none() || !absent_or_plain(path)) {
            return Ok(());
        }
        let original = fs::read(&file).map_err(|_| ERROR)?;
        if !self.size.contains(&original.len()) { return Ok(()); }
        let Some(current) = (self.read_value)(&original) else { return Ok(()) };
        let ours = fs::read(&memo).ok().filter(|bytes| bytes.len() <= 4)
            .and_then(|bytes| String::from_utf8(bytes).ok()).and_then(|text| text.trim().parse::<u32>().ok());
        if !may_change(current, self.default, ours) { return Ok(()); }
        if current != self.wanted {
            let mut next = original.clone();
            (self.write_value)(&mut next, self.wanted).ok_or(ERROR)?;
            if (self.read_value)(&next) != Some(self.wanted) { return Err(ERROR); }
            keep_backup(&backup, &original)?;
            replace(&file, Some(&original), &next)?;
        }
        replace(&memo, None, self.wanted.to_string().as_bytes())
    }
}

fn absent_or_plain(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(metadata) => metadata.is_file() && !reparse(&metadata),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// The user's original, written once and never overwritten.
fn keep_backup(backup: &Path, original: &[u8]) -> Result<(), &'static str> {
    use std::io::Write;
    match fs::OpenOptions::new().write(true).create_new(true).open(backup) {
        Ok(mut out) => out.write_all(original).and_then(|()| out.sync_all()).map_err(|_| { let _ = fs::remove_file(backup); ERROR }),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => Err(ERROR),
    }
}

/// A value the user chose in the emulator stays: only the default or Aster's own last value moves.
fn may_change(current: u32, default: u32, ours: Option<u32>) -> bool {
    current == default || ours == Some(current)
}

fn sidecar(file: &Path, extension: &str) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(extension);
    file.with_file_name(name)
}

fn plain_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file() && !reparse(&metadata))
}

/// Unique temporary file next to `file`, then rename over it. With `original`, the file must still
/// hold exactly those bytes right before the rename (an emulator that started meanwhile wins).
fn replace(file: &Path, original: Option<&[u8]>, next: &[u8]) -> Result<(), &'static str> {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.subsec_nanos());
    let unique = format!("aster-tmp-{}-{}-{nanos}", std::process::id(), COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let temporary = sidecar(file, &unique);
    let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&temporary).map_err(|_| ERROR)?;
    let fail = |_| { let _ = fs::remove_file(&temporary); ERROR };
    out.write_all(next).and_then(|()| out.sync_all()).map_err(fail)?;
    drop(out);
    if let Some(original) = original {
        if !plain_file(file) || fs::read(file).map_err(fail)? != original { let _ = fs::remove_file(&temporary); return Err(ERROR); }
    }
    fs::rename(&temporary, file).map_err(fail)
}

fn running(executable: &Path) -> bool {
    let Ok(target) = executable.canonicalize() else { return true };
    let Some(name) = target.file_name() else { return true };
    let mut processes = sysinfo::System::new();
    processes.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    processes.processes().values().any(|process| process.name().eq_ignore_ascii_case(name)
        && process.exe().map_or(true, |path| path.canonicalize().is_ok_and(|path| path == target)))
}

fn position(language: &str, values: &[&str]) -> Option<usize> {
    values.iter().position(|code| *code == language).or_else(|| {
        let (base, _) = language.split_once('-')?;
        values.iter().position(|code| *code == base)
    })
}

/// Reads `key` from `[section]` of a Windows-style ini (case-insensitive key).
fn ini_value<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            inside = name.trim().eq_ignore_ascii_case(section);
        } else if inside {
            if let Some((name, value)) = line.split_once('=') {
                if name.trim().eq_ignore_ascii_case(key) { return Some(value.trim()); }
            }
        }
    }
    None
}

// ---------------------------------------------------------------- PCSX2 (PlayStation 2)

/// ps2sdk osd_config.h order. Russian (8) exists but no game reads it, so it stays English.
const PS2_LANGUAGE: &[&str] = &["ja", "en", "fr", "es", "de", "it", "nl", "pt"];

fn pcsx2(root: &Path, args: &[String], language: &str) -> Option<Edit> {
    // A BIOS or a settings folder chosen on the command line is the user's own setup.
    if args.iter().any(|arg| matches!(arg.to_ascii_lowercase().as_str(), "-bios" | "-portable" | "-settings")) { return None; }
    let portable = inside(root, &root.join("portable.txt")).filter(|path| plain_file(path))?;
    let data = inside(root, &root.join(fs::read_to_string(&portable).ok()?.trim()))?;
    let ini = fs::read_to_string(inside(root, &data.join("inis/PCSX2.ini")).filter(|path| plain_file(path))?).ok()?;
    let folder = ini_value(&ini, "Folders", "Bios").filter(|value| !value.is_empty()).unwrap_or("bios");
    let bios_name = ini_value(&ini, "Filenames", "BIOS").filter(|value| !value.is_empty())?;
    let bios = inside(root, &data.join(folder).join(bios_name)).filter(|path| plain_file(path))?;
    let version = ps2_bios_version(&fs::read(&bios).ok()?)?;
    let wanted = position(language, PS2_LANGUAGE)? as u32;
    // config1 block: 0x2B0 from BIOS 1.70, 0x280 before (PCSX2 CDVD_internal.h nvmlayouts).
    let (read_value, write_value): (fn(&[u8]) -> Option<u32>, fn(&mut [u8], u32) -> Option<()>) = if version >= (1, 70) {
        (|bytes| ps2_read(bytes, 0x2B0), |bytes, value| ps2_write(bytes, 0x2B0, value))
    } else {
        (|bytes| ps2_read(bytes, 0x280), |bytes, value| ps2_write(bytes, 0x280, value))
    };
    Some(Edit { root: root.to_path_buf(), file: bios.with_extension("nvm"), read_value, write_value, default: 1, wanted, size: 1024..=1024 })
}

/// Language byte = config1 + 0x11: low five bits language, top three the OSD version.
fn ps2_read(bytes: &[u8], config1: usize) -> Option<u32> {
    let block = bytes.get(config1..config1 + 0x20)?;
    if block.iter().all(|byte| *byte == 0) { return None; } // PCSX2 refills an empty block itself.
    let language = u32::from(block[0x11] & 0x1F);
    (language < 12).then_some(language)
}

fn ps2_write(bytes: &mut [u8], config1: usize, value: u32) -> Option<()> {
    let byte = bytes.get_mut(config1 + 0x11)?;
    *byte = (*byte & 0xE0) | (u8::try_from(value).ok()? & 0x1F);
    Some(())
}

/// ROMVER from the BIOS ROMDIR ("0170EC20…" → 1.70), the same source PCSX2 uses.
fn ps2_bios_version(bios: &[u8]) -> Option<(u8, u8)> {
    let start = bios.windows(6).position(|window| window == b"RESET\0")?;
    let mut offset = 0usize;
    for entry in bios.get(start..)?.chunks_exact(16).take(64) {
        let name = &entry[..10];
        let size = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        if name.iter().all(|byte| *byte == 0) { break; }
        if name.starts_with(b"ROMVER\0") {
            let text = std::str::from_utf8(bios.get(offset..offset + 4)?).ok()?;
            return Some((text[..2].parse().ok()?, text[2..].parse().ok()?));
        }
        offset += (size + 15) & !15;
    }
    None
}

// ---------------------------------------------------------------- Azahar (Nintendo 3DS)

const N3DS_LANGUAGE: &[&str] = &["ja", "en", "fr", "de", "it", "es", "zh-hans", "ko", "nl", "pt", "ru", "zh-hant"];
const LANGUAGE_BLOCK: u32 = 0x000A_0002;

fn azahar(root: &Path, args: &[String], language: &str) -> Option<Edit> {
    if !args.is_empty() && args.iter().any(|arg| arg.starts_with('-') && !matches!(arg.as_str(), "-f" | "--fullscreen")) { return None; }
    let data = inside(root, &root.join("user/nand/data"))?;
    let mut systems = fs::read_dir(&data).ok()?.filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| entry.file_name().to_str().is_some_and(|name| name.len() == 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit())));
    let system = systems.next()?;
    if systems.next().is_some() { return None; } // Two consoles: not ours to guess.
    let wanted = position(language, N3DS_LANGUAGE)? as u32;
    Some(Edit {
        root: root.to_path_buf(),
        file: system.path().join("sysdata/00010017/00000000/config"),
        read_value: |bytes| cfg_entry(bytes).map(|at| u32::from(bytes[at])),
        write_value: |bytes, value| { let at = cfg_entry(bytes)?; bytes[at] = u8::try_from(value).ok()?; Some(()) },
        default: 1, wanted, size: 0x8000..=0x8000,
    })
}

/// Offset of the one-byte language value, stored inline in its 12-byte CFG entry.
fn cfg_entry(bytes: &[u8]) -> Option<usize> {
    let total = usize::from(u16::from_le_bytes(bytes.get(0..2)?.try_into().ok()?));
    let mut found = None;
    for index in 0..total {
        let entry = bytes.get(8 + index * 12..8 + index * 12 + 12)?;
        if u32::from_le_bytes(entry[0..4].try_into().ok()?) == LANGUAGE_BLOCK {
            if found.is_some() || u16::from_le_bytes(entry[8..10].try_into().ok()?) != 1 { return None; }
            found = Some(8 + index * 12 + 4);
        }
    }
    let at = found?;
    (bytes[at] < 12).then_some(at)
}

// ---------------------------------------------------------------- xemu (original Xbox)

/// Xbox EEPROM codes start at 1 (0 = not set). No Russian on the Xbox.
const XBOX_LANGUAGE: &[&str] = &["", "en", "ja", "de", "fr", "es", "it", "ko", "zh", "pt"];

fn xemu(root: &Path, args: &[String], language: &str) -> Option<Edit> {
    // -config_path or QEMU options pick another profile: that setup is the user's.
    if args.iter().any(|arg| arg.starts_with('-') && !matches!(arg.as_str(), "-full-screen" | "--full-screen" | "-dvd_path" | "-snapshot" | "--snapshot")) { return None; }
    let toml = fs::read_to_string(inside(root, &root.join("xemu.toml")).filter(|path| plain_file(path))?).ok()?;
    let document = toml.parse::<toml_edit::DocumentMut>().ok()?;
    let configured = document.get("sys").and_then(|sys| sys.get("files")).and_then(|files| files.get("eeprom_path"))
        .and_then(|value| value.as_str()).filter(|value| !value.is_empty());
    let file = configured.map_or_else(|| root.join("eeprom.bin"), |value| root.join(value));
    let wanted = position(language, XBOX_LANGUAGE).filter(|index| *index > 0)? as u32;
    Some(Edit {
        root: root.to_path_buf(),
        file,
        read_value: |bytes| xbox_valid(bytes).then(|| u32::from_le_bytes(bytes[0x90..0x94].try_into().unwrap())).filter(|value| *value < 10),
        write_value: |bytes, value| {
            bytes[0x90..0x94].copy_from_slice(&value.to_le_bytes());
            let sum = xbox_checksum(&bytes[0x64..0xC0]);
            bytes[0x60..0x64].copy_from_slice(&sum.to_le_bytes());
            Some(())
        },
        default: 1, wanted, size: 256..=256,
    })
}

/// Only an EEPROM whose user-section checksum is already right is touched.
fn xbox_valid(bytes: &[u8]) -> bool {
    bytes.len() == 256 && u32::from_le_bytes(bytes[0x60..0x64].try_into().unwrap()) == xbox_checksum(&bytes[0x64..0xC0])
}

/// xemu eeprom_generation.c: 32-bit little-endian words summed with the carry kept, then ~(high + low).
fn xbox_checksum(data: &[u8]) -> u32 {
    let (mut high, mut low) = (0u32, 0u32);
    for word in data.chunks_exact(4) {
        let sum = u64::from(high) << 32 | u64::from(low);
        let next = sum + u64::from(u32::from_le_bytes(word.try_into().unwrap()));
        high = (next >> 32) as u32;
        low = next as u32;
    }
    !(high.wrapping_add(low))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aster-guest-language-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn eeprom(language: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; 256];
        bytes[0x64..0x68].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        bytes[0x90..0x94].copy_from_slice(&language.to_le_bytes());
        let sum = xbox_checksum(&bytes[0x64..0xC0]);
        bytes[0x60..0x64].copy_from_slice(&sum.to_le_bytes());
        bytes
    }

    #[test]
    fn xbox_eeprom_changes_language_and_checksum_and_keeps_a_backup() {
        let dir = fresh("xemu");
        fs::write(dir.join("xemu.toml"), "[sys.files]\neeprom_path = 'eeprom.bin'\n").unwrap();
        fs::write(dir.join("eeprom.bin"), eeprom(1)).unwrap();
        let edit = xemu(&dir, &[], "it").unwrap();
        edit.write().unwrap();
        let written = fs::read(dir.join("eeprom.bin")).unwrap();
        assert!(xbox_valid(&written));
        assert_eq!(u32::from_le_bytes(written[0x90..0x94].try_into().unwrap()), 6);
        assert_eq!(fs::read(dir.join("eeprom.bin.aster-backup")).unwrap(), eeprom(1));
        // Aster's own value moves again; a value the user picked (German) stays.
        xemu(&dir, &[], "fr").unwrap().write().unwrap();
        assert_eq!(fs::read(dir.join("eeprom.bin")).unwrap()[0x90], 4);
        fs::write(dir.join("eeprom.bin"), eeprom(3)).unwrap();
        xemu(&dir, &[], "it").unwrap().write().unwrap();
        assert_eq!(fs::read(dir.join("eeprom.bin")).unwrap()[0x90], 3);
        assert!(xemu(&dir, &["-config_path".into(), "other.toml".into()], "it").is_none());
        assert!(xemu(&dir, &[], "ru").is_none());
    }

    #[test]
    fn a_broken_or_missing_eeprom_is_never_written() {
        let dir = fresh("xemu-broken");
        fs::write(dir.join("xemu.toml"), "").unwrap();
        xemu(&dir, &[], "it").unwrap().write().unwrap();
        assert!(!dir.join("eeprom.bin").exists());
        let mut bad = eeprom(1);
        bad[0x61] ^= 0xFF;
        fs::write(dir.join("eeprom.bin"), &bad).unwrap();
        xemu(&dir, &[], "it").unwrap().write().unwrap();
        assert_eq!(fs::read(dir.join("eeprom.bin")).unwrap(), bad);
    }

    #[test]
    fn azahar_config_language_entry_is_found_and_changed_inline() {
        let mut config = vec![0u8; 0x8000];
        config[0..2].copy_from_slice(&2u16.to_le_bytes());
        config[8..12].copy_from_slice(&0x0005_0000u32.to_le_bytes());
        config[16..18].copy_from_slice(&4u16.to_le_bytes());
        config[20..24].copy_from_slice(&LANGUAGE_BLOCK.to_le_bytes());
        config[24] = 1;
        config[28..30].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(cfg_entry(&config), Some(24));
        let dir = fresh("azahar");
        let file = dir.join(format!("user/nand/data/{}/sysdata/00010017/00000000/config", "0".repeat(32)));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, &config).unwrap();
        azahar(&dir, &[], "it").unwrap().write().unwrap();
        assert_eq!(fs::read(&file).unwrap()[24], 4);
        assert!(azahar(&dir, &[], "ru").is_some());
    }

    #[test]
    fn ps2_nvram_keeps_the_osd_version_bits() {
        let mut nvm = vec![0u8; 1024];
        nvm[0x2B0 + 0x11] = 0x21;
        nvm[0x2B0 + 0x0F] = 0x01;
        assert_eq!(ps2_read(&nvm, 0x2B0), Some(1));
        ps2_write(&mut nvm, 0x2B0, 5).unwrap();
        assert_eq!(nvm[0x2B0 + 0x11], 0x25);
        assert_eq!(ps2_read(&vec![0u8; 1024], 0x2B0), None);
        assert_eq!(position("ru", PS2_LANGUAGE), None);
    }

    #[test]
    fn ps2_bios_version_comes_from_romver() {
        let mut bios = vec![0u8; 256];
        let entries: [(&[u8], u32); 3] = [(b"RESET", 32), (b"ROMDIR", 64), (b"ROMVER", 16)];
        for (index, (name, size)) in entries.iter().enumerate() {
            let at = 16 * index;
            bios[at..at + name.len()].copy_from_slice(name);
            bios[at + 12..at + 16].copy_from_slice(&size.to_le_bytes());
        }
        bios[96..100].copy_from_slice(b"0170");
        assert_eq!(ps2_bios_version(&bios), Some((1, 70)));
    }

    #[test]
    fn files_outside_the_emulator_folder_are_never_written() {
        let dir = fresh("outside");
        let emulator = dir.join("xemu");
        fs::create_dir_all(&emulator).unwrap();
        fs::write(dir.join("eeprom.bin"), eeprom(1)).unwrap();
        let outside = dir.join("eeprom.bin").to_string_lossy().replace('\\', "/");
        for configured in [outside.as_str(), "../eeprom.bin"] {
            fs::write(emulator.join("xemu.toml"), format!("[sys.files]\neeprom_path = '{configured}'\n")).unwrap();
            if let Some(edit) = xemu(&emulator, &[], "it") { edit.write().unwrap(); }
            assert_eq!(fs::read(dir.join("eeprom.bin")).unwrap(), eeprom(1));
            assert!(!dir.join("eeprom.bin.aster-backup").exists());
        }
        assert!(inside(&emulator, &emulator.join("a/b")).is_some());
        assert!(inside(&emulator, &dir.join("eeprom.bin")).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_inside_the_emulator_folder_is_not_followed() {
        let dir = fresh("junction");
        let emulator = dir.join("xemu");
        let elsewhere = dir.join("elsewhere");
        fs::create_dir_all(&emulator).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join("eeprom.bin"), eeprom(1)).unwrap();
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(emulator.join("saves")).arg(&elsewhere)
            .output().unwrap();
        assert!(made.status.success());
        fs::write(emulator.join("xemu.toml"), "[sys.files]\neeprom_path = 'saves/eeprom.bin'\n").unwrap();
        xemu(&emulator, &[], "it").unwrap().write().unwrap();
        assert_eq!(fs::read(elsewhere.join("eeprom.bin")).unwrap(), eeprom(1));
        assert!(inside(&emulator, &emulator.join("saves/eeprom.bin")).is_none());
    }
    #[test]
    fn a_changed_file_is_not_replaced_and_the_backup_is_never_overwritten() {
        let dir = fresh("race");
        let file = dir.join("eeprom.bin");
        fs::write(&file, b"now").unwrap();
        assert!(replace(&file, Some(b"before"), b"next").is_err());
        assert_eq!(fs::read(&file).unwrap(), b"now");
        assert!(fs::read_dir(&dir).unwrap().count() == 1, "no temporary file left");
        keep_backup(&dir.join("b"), b"first").unwrap();
        keep_backup(&dir.join("b"), b"second").unwrap();
        assert_eq!(fs::read(dir.join("b")).unwrap(), b"first");
    }

    #[test]
    fn only_the_default_or_asters_last_value_may_change() {
        assert!(may_change(1, 1, None));
        assert!(may_change(4, 1, Some(4)));
        assert!(!may_change(3, 1, Some(4)));
        assert!(!may_change(3, 1, None));
    }
}
