//! Request 128, Andrea 9 Dec: «un settaggio completamente automatico degli emulatori. Con l'utente che non deve
//! fare assolutamente niente se non buttare nella cartella BIOS tutto quello che ha trovato. Sia in formato
//! cartella, zip, file, 7zip, rar e quant'altro».
//!
//! The BIOS folder is `<emulation folder>\bios`. Whatever is in it (files, folders, archives, archives inside
//! archives) is unpacked into Aster's cache, recognised, and put where each emulator the player has reads it:
//! BIOS files, Switch keys and firmware, the PlayStation 3 and Vita firmware, Cemu and Azahar keys. It runs
//! 50 seconds after Aster starts and again whenever the folder or the set of emulators changes. Nothing in
//! the BIOS folder itself is moved, renamed or deleted.
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};

use crate::store::AppState;
use crate::retrobios::catalog;

const ARCHIVE_LIMIT: u64 = 4 * 1024 * 1024 * 1024;
const UNPACKED_LIMIT: u64 = 6 * 1024 * 1024 * 1024;
const WALK_LIMIT: usize = 50_000;
static SWEEP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EmulatorReport {
    profile_id: String,
    preset: String,
    name: String,
    /// Installed this time.
    copied: bool,
    /// The emulator finishes the installation itself (RPCS3's firmware).
    pending_emulator: bool,
    found: Vec<String>,
    missing: Vec<String>,
    required_missing: bool,
    downloads: std::collections::BTreeMap<String, &'static str>,
    #[serde(skip)]
    local_only: std::collections::BTreeSet<String>,
}

#[derive(Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    folder: String,
    emulators: Vec<EmulatorReport>,
}

/// `<emulation folder>\bios`, the folder the onboarding tells the player about.
pub(crate) fn location(settings: &crate::store::Settings) -> PathBuf {
    let aster = settings.aster.as_ref();
    let chosen = aster.and_then(|aster| aster.get("emulationRoot")).and_then(serde_json::Value::as_str)
        .filter(|root| !root.trim().is_empty()).map(PathBuf::from)
        .or_else(|| aster.and_then(|aster| aster.get("emulation")).and_then(|emulation| emulation.get("roots"))
            .and_then(serde_json::Value::as_array).into_iter().flatten().filter_map(serde_json::Value::as_str)
            .map(PathBuf::from).find(|root| root.join("bios").is_dir()));
    chosen.unwrap_or_else(|| {
        let paths = crate::paths::get();
        paths.root().unwrap_or_else(|| paths.data()).join("Emulation")
    }).join("bios")
}

fn extension(path: &Path) -> String {
    path.extension().and_then(|value| value.to_str()).unwrap_or_default().to_ascii_lowercase()
}

fn archive(path: &Path) -> bool {
    matches!(extension(path).as_str(), "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "txz" | "bz2" | "tbz2" | "zst" | "cab" | "lzh" | "lha")
}

/// Archives that are BIOS sets in their own right and must stay packed (`naomi.zip`, `neogeo.zip`): they are
/// unpacked for recognition too, but their original is what RetroArch and Flycast read.
fn plain_entries(folder: &Path, depth: usize, files: &mut Vec<PathBuf>, folders: &mut Vec<PathBuf>) {
    let mut pending = vec![(folder.to_path_buf(), 0)];
    while let Some((dir, level)) = pending.pop() {
        if fs::symlink_metadata(&dir).map_or(true, |metadata| crate::replaced_media::reparse_point(&metadata)) { continue; }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        folders.push(dir);
        for entry in entries.flatten() {
            if files.len() + folders.len() > WALK_LIMIT { return; }
            let Ok(metadata) = entry.metadata() else { continue; };
            if crate::replaced_media::reparse_point(&metadata) { continue; }
            let kind = metadata.file_type();
            if kind.is_dir() { if level < depth { pending.push((entry.path(), level + 1)); } }
            else if kind.is_file() { files.push(entry.path()); }
        }
    }
}

fn key_of(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let identity = format!("{}|{}|{modified}", path.to_string_lossy().to_lowercase(), metadata.len());
    Some(format!("{:x}", Sha256::digest(identity.as_bytes()))[..20].to_owned())
}

fn safe_relative(path: &Path) -> bool {
    path.components().all(|part| matches!(part, std::path::Component::Normal(_))) && path.file_name().is_some()
}

fn unpack_zip(archive: &Path, output: &Path, budget: &mut u64) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(fs::File::open(archive).map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|error| error.to_string())?;
        let Some(relative) = entry.enclosed_name().filter(|path| safe_relative(path)) else { continue };
        if entry.is_symlink() { continue; }
        let path = output.join(relative);
        if entry.is_dir() { fs::create_dir_all(&path).map_err(|error| error.to_string())?; continue; }
        let size = entry.size();
        *budget = budget.checked_sub(size).ok_or("the archive is too large")?;
        fs::create_dir_all(path.parent().ok_or("bad entry")?).map_err(|error| error.to_string())?;
        let mut file = fs::File::create(&path).map_err(|error| error.to_string())?;
        io::copy(&mut (&mut entry).take(size + 1), &mut file).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn unpack_7z(archive: &Path, output: &Path, budget: &mut u64) -> Result<(), String> {
    let file = fs::File::open(archive).map_err(|error| error.to_string())?;
    let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(file, sevenz_rust2::Password::empty(), 1024 * 1024)
        .map_err(|error| error.to_string())?;
    let total: u64 = reader.archive().files.iter().map(|entry| entry.size()).sum();
    *budget = budget.checked_sub(total).ok_or("the archive is too large")?;
    reader.for_each_entries(|entry, input| {
        let relative = Path::new(entry.name()).to_path_buf();
        if !safe_relative(&relative) || entry.is_anti_item() { return Ok(true); }
        let path = output.join(&relative);
        if entry.is_directory() { fs::create_dir_all(&path)?; return Ok(true); }
        if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
        let mut file = fs::File::create(&path)?;
        io::copy(input, &mut file)?;
        Ok(true)
    }).map_err(|error| error.to_string())
}

/// RAR and the rest: the `tar` that ships with Windows (libarchive) reads them, without a window. It refuses
/// absolute paths and `..` on its own.
#[cfg(windows)]
fn unpack_with_windows(archive: &Path, output: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).ok_or("Windows folder not found")?;
    let tar = system.join("System32").join("tar.exe");
    if !tar.is_file() { return Err("this Windows cannot open the archive".into()); }
    let status = std::process::Command::new(tar).arg("-x").arg("-f").arg(archive).arg("-C").arg(output)
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .status().map_err(|error| error.to_string())?;
    if status.success() { Ok(()) } else { Err(format!("tar exited with {status}")) }
}

#[cfg(not(windows))]
fn unpack_with_windows(_archive: &Path, _output: &Path) -> Result<(), String> { Err("unsupported".into()) }

fn unpack(archive: &Path, output: &Path, budget: &mut u64) -> Result<(), String> {
    let size = fs::metadata(archive).map_err(|error| error.to_string())?.len();
    if size > ARCHIVE_LIMIT { return Err("the archive is too large".into()); }
    match extension(archive).as_str() {
        "zip" => unpack_zip(archive, output, budget),
        "7z" => unpack_7z(archive, output, budget),
        _ => {
            *budget = budget.checked_sub(size.saturating_mul(3)).ok_or("the archive is too large")?;
            unpack_with_windows(archive, output)
        }
    }
}

/// Every folder whose files can be offered to the emulators: the BIOS folder's own (to four levels) and those
/// of each archive found in it, unpacked once into the cache and again only when the archive changes.
/// Archives inside archives are opened too, one level down.
fn sources(inbox: &Path, cache: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut files = Vec::new();
    let mut folders = Vec::new();
    plain_entries(inbox, 4, &mut files, &mut folders);
    let _ = fs::create_dir_all(cache);
    let mut budget = UNPACKED_LIMIT;
    let mut kept = std::collections::HashSet::new();
    let mut archives: Vec<(PathBuf, usize)> = files.iter().filter(|file| archive(file)).map(|file| (file.clone(), 0)).collect();
    while let Some((file, level)) = archives.pop() {
        let Some(key) = key_of(&file) else { continue };
        kept.insert(key.clone());
        let output = cache.join(&key);
        if !output.join(".done").is_file() {
            let _ = fs::remove_dir_all(&output);
            if fs::create_dir_all(&output).is_err() { continue; }
            match unpack(&file, &output, &mut budget) {
                Ok(()) => { let _ = fs::write(output.join(".done"), file.to_string_lossy().as_bytes()); }
                Err(error) => {
                    crate::log::info(&format!("bios folder: could not open {} ({error})", file.display()));
                    let _ = fs::remove_dir_all(&output);
                    continue;
                }
            }
        }
        let mut inner = Vec::new();
        plain_entries(&output, 4, &mut inner, &mut folders);
        if level == 0 {
            archives.extend(inner.iter().filter(|path| archive(path)).map(|path| (path.clone(), 1)));
        }
        files.extend(inner);
    }
    // Archives that left the BIOS folder take their unpacked copy with them.
    if let Ok(entries) = fs::read_dir(cache) {
        for entry in entries.flatten() {
            if !kept.contains(&entry.file_name().to_string_lossy().into_owned()) { let _ = fs::remove_dir_all(entry.path()); }
        }
    }
    files.retain(|file| file.file_name().is_some_and(|name| name != ".done"));
    (files, folders)
}

/// The newest copy of a text file, where the player may have several (two `prod.keys`, one more complete).
fn best_text(files: &[PathBuf], name: &str, valid: fn(&str) -> bool) -> Option<PathBuf> {
    files.iter().filter(|file| file.file_name().is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case(name)))
        .filter(|file| fs::metadata(file).is_ok_and(|meta| meta.len() <= 4 * 1024 * 1024))
        .filter_map(|file| {
            let text = fs::read_to_string(file).ok()?;
            let lines = text.lines().filter(|line| !line.trim().is_empty()).count();
            let modified = fs::metadata(file).and_then(|meta| meta.modified()).ok()?;
            valid(&text).then(|| (lines, modified, file.clone()))
        })
        .max_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1))).map(|(_, _, file)| file)
}

fn hex(value: &str) -> bool { !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_hexdigit()) }

/// `name = hexvalue` lines, as Switch dumps write them. Mupen64plus' shader caches are also called `.keys`.
fn switch_keys(text: &str) -> bool {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty()).peekable();
    lines.peek().is_some() && lines.all(|line| line.split_once('=').is_some_and(|(name, value)| {
        let name = name.trim();
        !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') && hex(value.trim())
    }))
}

/// Cemu's `keys.txt`: one 32-digit key per line, with comments.
fn cemu_keys(text: &str) -> bool {
    let mut keys = 0;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let key = line.split(['#', ' ', '\t']).next().unwrap_or_default();
        if key.len() != 32 || !hex(key) { return false; }
        keys += 1;
    }
    keys > 0
}

fn azahar_keys(text: &str) -> bool { switch_keys(text) }

/// Copies `source` to `target` unless it is already identical. Returns whether something was written.
fn place(source: &Path, target: &Path) -> io::Result<bool> {
    let parent = target.parent().ok_or_else(|| io::Error::other("no folder"))?;
    for path in parent.ancestors().filter(|path| !path.as_os_str().is_empty()) {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() && crate::emulators::rom_discovery::plain_path(path) => {}
            Ok(_) => return Err(io::Error::other("invalid firmware directory")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    fs::create_dir_all(parent)?;
    let existing = |path: &Path| match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && crate::emulators::rom_discovery::plain_path(path) => Ok(true),
        Ok(_) => Err(io::Error::other("invalid firmware file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    };
    let next = fs::read(source)?;
    let original = existing(target)?.then(|| fs::read(target)).transpose()?;
    if original.as_deref() == Some(next.as_slice()) { return Ok(false); }
    if let Some(original) = &original {
        let mut name = target.file_name().ok_or_else(|| io::Error::other("no name"))?.to_os_string();
        name.push(".aster-previous");
        let kept = target.with_file_name(name);
        if !existing(&kept)? { publish_bios(&kept, original, || Ok(false))?; }
    }
    publish_bios(target, &next, || {
        let current = existing(target)?.then(|| fs::read(target)).transpose()?;
        if current != original { return Err(io::Error::other("firmware changed while being copied")); }
        Ok(original.is_some())
    })?;
    Ok(true)
}

pub(crate) fn publish_bios(target: &Path, bytes: &[u8], check: impl FnOnce() -> io::Result<bool>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
    let temporary = target.with_file_name(format!(".aster-bios-{}-{nonce}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&temporary)?;
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| check()).and_then(|replace| crate::emulator_bios::publish_file(&temporary, target, replace));
    let _ = fs::remove_file(temporary);
    result
}

pub(crate) fn running(name: &str) -> bool {
    let mut processes = sysinfo::System::new();
    processes.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    processes.processes().values().any(|process| process.name().eq_ignore_ascii_case(name))
}

fn version_numbers(text: &str) -> Vec<u32> {
    text.split(|c: char| !c.is_ascii_digit() && c != '.').filter(|part| part.contains('.'))
        .max_by_key(|part| part.len()).unwrap_or_default().split('.').filter_map(|part| part.parse().ok()).collect()
}

// Shape check only. Eden validates package contents. Keep the existing size threshold
// for unmarked sets and never replace them on the strength of a file count.
const EDEN_MIN_FILES: usize = 80;

#[derive(Default)]
struct EdenInventory {
    files: Vec<PathBuf>,
    label: Option<String>,
    other_entries: bool,
}

impl EdenInventory {
    fn ready(&self) -> bool { self.files.len() >= EDEN_MIN_FILES }

    fn accepts(&self, label: &str) -> bool {
        if self.other_entries { return false; }
        if self.files.is_empty() { return true; }
        self.ready() && self.label.as_deref().is_some_and(|prior| {
            let current = version_numbers(prior);
            !current.is_empty() && version_numbers(label) > current
        })
    }
}

// Eden scans registered and 000000XX buckets for 32-digit content IDs. Aster
// copies flat files only. A local directory-style NCA is never flattened.
fn eden_inventory(root: &Path) -> io::Result<EdenInventory> {
    let invalid = || io::Error::other("invalid Eden firmware inventory");
    let mut result = EdenInventory::default();
    match fs::symlink_metadata(root) {
        Ok(meta) if meta.is_dir() && !crate::replaced_media::reparse_point(&meta) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(result),
        _ => return Err(invalid()),
    }
    let mut marker = None;
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let name = path.file_name().and_then(|s| s.to_str()).ok_or_else(invalid)?.to_ascii_lowercase();
            let meta = fs::symlink_metadata(&path)?;
            if crate::replaced_media::reparse_point(&meta) { return Err(invalid()); }
            if dir == root && name == ".aster-firmware" {
                if !meta.is_file() || meta.len() > 4096 { return Err(invalid()); }
                marker = Some(fs::read_to_string(path)?);
                continue;
            }
            if dir == root && meta.is_dir() && name.len() == 8 && name.starts_with("000000")
                && name.bytes().all(|b| b.is_ascii_hexdigit()) {
                result.other_entries = true;
                pending.push(path);
                continue;
            }
            let Some(id) = name.strip_suffix(".cnmt.nca").or_else(|| name.strip_suffix(".nca")) else {
                result.other_entries = true;
                continue;
            };
            if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) || !seen.insert(id.to_owned()) {
                return Err(invalid());
            }
            if meta.is_dir() {
                result.other_entries = true;
                let part = fs::symlink_metadata(path.join("00"))?;
                if !part.is_file() || crate::replaced_media::reparse_point(&part) || part.len() == 0 {
                    return Err(invalid());
                }
            } else if !meta.is_file() || meta.len() == 0 {
                return Err(invalid());
            }
            result.files.push(path);
        }
    }
    if let Some(mark) = marker.filter(|_| !result.files.is_empty()) {
        let (label, count) = mark.rsplit_once('|').ok_or_else(invalid)?;
        if count.parse().ok() != Some(result.files.len()) { return Err(invalid()); }
        result.label = Some(label.to_owned());
    }
    Ok(result)
}

/// Candidate firmware copied from a local folder or a user-selected archive.
fn switch_firmware(folders: &[PathBuf]) -> Option<(PathBuf, Vec<PathBuf>, String)> {
    folders.iter().filter_map(|folder| {
        // Do not mistake a single bucket for its parent set.
        if folder.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
            n.len() == 8 && n.starts_with("000000") && n.bytes().all(|b| b.is_ascii_hexdigit())
        }) { return None; }
        let set = eden_inventory(folder).ok()?;
        if !set.ready() || set.files.iter().any(|path| !path.is_file()) { return None; }
        let files = set.files;
        let own = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        // An archive unpacked into the cache is named after itself («Firmware 22.1.0.zip»), not its cache key.
        let unpacked_from = folder.ancestors().find(|dir| dir.join(".done").is_file())
            .and_then(|dir| fs::read_to_string(dir.join(".done")).ok())
            .and_then(|origin| Path::new(&origin).file_stem().map(|stem| stem.to_string_lossy().into_owned()));
        let label = unpacked_from.filter(|name| !version_numbers(name).is_empty())
            .filter(|_| version_numbers(&own).is_empty()).unwrap_or(own);
        Some((folder.clone(), files, label))
    }).max_by(|a, b| version_numbers(&a.2).cmp(&version_numbers(&b.2)))
}

/// Eden keeps its data in `user` beside the program when that folder exists (Aster's installs make it), and
/// in `%APPDATA%\eden` otherwise.
fn eden_user(executable: &Path) -> Option<PathBuf> {
    let portable = executable.parent()?.join("user");
    if portable.is_dir() { return Some(portable); }
    std::env::var_os("APPDATA").map(|folder| PathBuf::from(folder).join("eden"))
}

fn eden(executable: &Path, files: &[PathBuf], folders: &[PathBuf]) -> Option<EmulatorReport> {
    let user = eden_user(executable)?;
    let mut report = EmulatorReport::new("eden");
    if running("eden.exe") {
        report.missing.push("Eden is open: the files go in when it is closed".into());
        return Some(report);
    }
    if crate::emulators::managed_emulator(executable, "eden", "eden.exe", ".aster-package") {
        if let Err(error) = crate::emulators::emulator_language::eden(&user) { crate::log::warn(error); }
    }
    for (name, valid) in [("prod.keys", switch_keys as fn(&str) -> bool), ("title.keys", switch_keys)] {
        match best_text(files, name, valid) {
            Some(source) => match place(&source, &user.join("keys").join(name)) {
                Ok(copied) => { report.copied |= copied; report.found.push(name.into()); }
                Err(error) => { crate::log::warn(&format!("bios folder: eden {name}: {error}")); report.missing.push(name.into()); }
            },
            None if user.join("keys").join(name).is_file() => report.found.push(name.into()),
            None => {
                report.required_missing |= name == "prod.keys";
                report.missing.push(name.into());
            }
        }
    }
    let registered = user.join("nand").join("system").join("Contents").join("registered");
    let mut inventory = eden_inventory(&registered);
    if let Some((_, ncas, label)) = switch_firmware(folders) {
        if inventory.as_ref().is_ok_and(|set| set.accepts(&label)) {
            match install_switch_firmware(&registered, &ncas, &label) {
                Ok(()) => {
                    report.copied = true;
                    crate::log::info(&format!("bios folder: Switch firmware {label} installed for Eden"));
                }
                Err(error) => crate::log::warn(&format!("bios folder: Switch firmware for Eden: {error}")),
            }
            inventory = eden_inventory(&registered);
        }
    }
    if !inventory.as_ref().is_ok_and(|set| set.files.is_empty() && !set.other_entries) {
        report.local_only.insert("Switch firmware".into());
    }
    match inventory {
        Ok(set) if set.ready() => {
            let version = version_numbers(set.label.as_deref().unwrap_or_default())
                .iter().map(u32::to_string).collect::<Vec<_>>().join(".");
            report.found.push(if version.is_empty() { "Switch firmware".into() } else { format!("Switch firmware {version}") });
        }
        _ => {
            report.required_missing = true;
            report.missing.push("Switch firmware".into());
        }
    }
    Some(report)
}

/// Prepare the replacement beside Eden's active firmware and retain the prior directory.
fn install_switch_firmware(registered: &Path, ncas: &[PathBuf], label: &str) -> io::Result<()> {
    let parent = registered.parent().ok_or_else(|| io::Error::other("invalid Eden firmware directory"))?;
    fs::create_dir_all(parent)?;
    let mut nonce = [0; 8];
    getrandom::getrandom(&mut nonce).map_err(|_| io::Error::other("could not stage Eden firmware"))?;
    let token = u64::from_le_bytes(nonce);
    let staging = parent.join(format!(".aster-firmware-{token:016x}.stage"));
    let previous = parent.join(format!(".aster-firmware-{token:016x}.previous"));
    fs::create_dir(&staging)?;
    let result = (|| {
        for nca in ncas {
            let name = nca.file_name().ok_or_else(|| io::Error::other("invalid NCA filename"))?;
            let metadata = fs::symlink_metadata(nca)?;
            if !metadata.is_file() || crate::replaced_media::reparse_point(&metadata) {
                return Err(io::Error::other("invalid NCA file"));
            }
            if fs::copy(nca, staging.join(name))? != metadata.len() {
                return Err(io::Error::other("incomplete NCA copy"));
            }
        }
        fs::write(staging.join(".aster-firmware"), format!("{label}|{}", ncas.len()))?;
        if !eden_inventory(&staging)?.ready() || !eden_inventory(registered)?.accepts(label) {
            return Err(io::Error::other("incomplete or changed Eden firmware"));
        }
        let had_firmware = match fs::symlink_metadata(registered) {
            Ok(metadata) if metadata.is_dir() && !crate::replaced_media::reparse_point(&metadata) => {
                fs::rename(registered, &previous)?;
                true
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            _ => return Err(io::Error::other("invalid Eden firmware destination")),
        };
        if let Err(error) = fs::rename(&staging, registered) {
            if had_firmware {
                if let Err(restore_error) = fs::rename(&previous, registered) {
                    crate::log::warn(&format!("bios folder: Eden firmware backup requires recovery ({restore_error})"));
                }
            }
            return Err(error);
        }
        // The newest previous firmware is already secured. Only rotate folders Aster created.
        if let Ok(archives) = fs::read_dir(parent) {
            for entry in archives.flatten() {
                let path = entry.path();
                let name = entry.file_name();
                if path != previous && name.to_str().and_then(|name| name.strip_prefix(".aster-firmware-"))
                    .and_then(|name| name.strip_suffix(".previous"))
                    .is_some_and(|id| id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    && fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir() && !crate::replaced_media::reparse_point(&metadata))
                {
                    let _ = fs::remove_dir_all(path);
                }
            }
        }
        Ok(())
    })();
    if result.is_err() { let _ = fs::remove_dir_all(&staging); }
    result
}

/// Mednafen reads its firmware from `firmware` beside the program.
fn mednafen(executable: &Path, files: &[PathBuf]) -> Option<EmulatorReport> {
    let firmware = executable.parent()?.join("firmware");
    let mut report = EmulatorReport::new("mednafen");
    for (names, label) in [(&["sega_101.bin"][..], "sega_101.bin"), (&["mpr-17933.bin"][..], "mpr-17933.bin"),
        (&["scph5500.bin"][..], "scph5500.bin"), (&["scph5501.bin"][..], "scph5501.bin"), (&["scph5502.bin"][..], "scph5502.bin")] {
        let source = files.iter().find(|file| file.file_name().is_some_and(|name| names.iter().any(|wanted| name.to_string_lossy().eq_ignore_ascii_case(wanted)))
            && crate::retrobios::matches_named_file(file, label));
        match source.map(|source| place(source, &firmware.join(label))) {
            Some(Ok(copied)) => { report.copied |= copied; report.found.push(label.into()); }
            _ if crate::retrobios::matches_named_file(&firmware.join(label), label) => report.found.push(label.into()),
            _ => report.missing.push(label.into()),
        }
    }
    report.required_missing = !report.found.iter().any(|name| name == "sega_101.bin" || name == "mpr-17933.bin");
    Some(report)
}

/// Cemu reads `keys.txt` from its data folder (CemuApp.cpp): `portable` beside the program, else the program's
/// folder when it holds `settings.xml`, else `%APPDATA%\Cemu`.
fn cemu(executable: &Path, files: &[PathBuf]) -> Option<EmulatorReport> {
    let parent = executable.parent()?;
    let data = if parent.join("portable").is_dir() { parent.join("portable") }
        else if parent.join("settings.xml").is_file() { parent.to_path_buf() }
        else { PathBuf::from(std::env::var_os("APPDATA")?).join("Cemu") };
    let mut report = EmulatorReport::new("cemu");
    match best_text(files, "keys.txt", cemu_keys).map(|source| place(&source, &data.join("keys.txt"))) {
        Some(Ok(copied)) => { report.copied = copied; report.found.push("keys.txt".into()); }
        _ if data.join("keys.txt").is_file() => report.found.push("keys.txt".into()),
        _ => report.missing.push("keys.txt".into()),
    }
    Some(report)
}

/// Azahar reads its AES keys from `<user>\sysdata\keys.txt` (key.cpp); dumps usually call the file
/// `aes_keys.txt`. The user folder is `user` beside the program, else `%APPDATA%\Azahar`. Optional: release
/// builds carry the keys they need.
fn azahar(executable: &Path, files: &[PathBuf]) -> Option<EmulatorReport> {
    let portable = executable.parent()?.join("user");
    let user = if portable.is_dir() { portable } else { PathBuf::from(std::env::var_os("APPDATA")?).join("Azahar") };
    let target = user.join("sysdata").join("keys.txt");
    let mut report = EmulatorReport::new("azahar");
    match best_text(files, "aes_keys.txt", azahar_keys).map(|source| place(&source, &target)) {
        Some(Ok(copied)) => { report.copied = copied; report.found.push("aes_keys.txt".into()); }
        _ if target.is_file() => report.found.push("aes_keys.txt".into()),
        _ => report.missing.push("aes_keys.txt".into()),
    }
    Some(report)
}

/// Vita3K: `--firmware <pup>` installs a firmware or font package and exits before any window (main.cpp).
/// Installed means `vs0` (firmware) and `sa0` (fonts) are non-empty in the active Vita file system.
fn vita3k(executable: &Path, files: &[PathBuf]) -> Option<EmulatorReport> {
    let parent = executable.parent()?;
    let fs_root = crate::vita3k_trophies::launch_storage(executable).ok()?;
    let installed = |folder: &str| fs::read_dir(fs_root.join(folder)).is_ok_and(|mut entries| entries.next().is_some());
    let mut report = EmulatorReport::new("vita3k");
    // Sony names both packages PSP2UPDAT.PUP; Vita3K's guide calls the firmware PSVUPDAT.PUP. The firmware is
    // the large one (3.74: 133 MB), the fonts a few tens of MB.
    let pups: Vec<_> = files.iter().filter(|file| file.file_name().is_some_and(|value| {
        let value = value.to_string_lossy();
        value.eq_ignore_ascii_case("PSVUPDAT.PUP") || value.eq_ignore_ascii_case("PSP2UPDAT.PUP")
    }) && fs::File::open(file).ok().and_then(|mut handle| { let mut magic = [0u8; 5]; handle.read_exact(&mut magic).ok()?; Some(magic) })
        .is_some_and(|magic| &magic == b"SCEUF")).collect();
    let size = |file: &PathBuf| fs::metadata(file).map(|meta| meta.len()).unwrap_or_default();
    let command = || {
        let mut command = std::process::Command::new(executable);
        command.current_dir(parent);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::{System::Threading::CREATE_NO_WINDOW, UI::WindowsAndMessaging::SW_HIDE};
            command.creation_flags(CREATE_NO_WINDOW).show_window(SW_HIDE as u16);
        }
        command
    };
    let portable_config = parent.join("portable").join("config.yml");
    let managed = crate::emulators::managed_emulator(executable, "vita3k", "Vita3K.exe", ".aster-package");
    let update_language = || {
        if let Err(error) = crate::emulators::emulator_language::console_config("vita3k", &portable_config) {
            crate::log::warn(error);
        }
    };
    if managed && portable_config.is_file() && !running("Vita3K.exe") { update_language(); }
    for (name, folder, required) in [("PSVUPDAT.PUP", "vs0", true), ("PSP2UPDAT.PUP", "sa0", false)] {
        if installed(folder) { report.found.push(name.into()); continue; }
        let source = pups.iter().copied().find(|file| (size(file) > 100 * 1024 * 1024) == required);
        let Some(source) = source else {
            report.required_missing |= required;
            report.missing.push(name.into());
            continue;
        };
        if running("Vita3K.exe") { report.missing.push(name.into()); continue; }
        // On first use Vita3K saves its default config, but the firmware CLI returns before
        // setting the file-system path. Its help command can create that config without a GUI.
        if managed && !portable_config.is_file() {
            let prepared = command().arg("--help").stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()).status().is_ok_and(|status| status.success());
            if !prepared || !portable_config.is_file() {
                crate::log::warn("bios folder: Vita3K could not prepare its portable configuration");
                report.required_missing |= required;
                report.missing.push(name.into());
                continue;
            }
            update_language();
        }
        let status = command().arg("--firmware").arg(source).status();
        // Vita3K does not report the result in its exit code: the folder says.
        if status.is_ok() && installed(folder) { report.copied = true; report.found.push(name.into()); }
        else {
            crate::log::warn(&format!("bios folder: Vita3K did not install {name}"));
            report.required_missing |= required;
            report.missing.push(name.into());
        }
    }
    Some(report)
}

impl EmulatorReport {
    fn new(preset: &str) -> Self {
        Self { profile_id: String::new(), preset: preset.into(), name: String::new(), copied: false, pending_emulator: false,
            found: Vec::new(), missing: Vec::new(), required_missing: false, downloads: Default::default(), local_only: Default::default() }
    }
}

fn official_folder() -> PathBuf { crate::paths::get().cache().join("bios-official") }

// Snapshot explicit .scummvm bindings alongside settings. Never read a game
// directory under the user lock, or infer a game from its display title.
type ScummGames = Vec<(String, PathBuf, bool)>;

fn snapshot(app: &AppHandle) -> (crate::store::Settings, ScummGames) {
    let state = app.state::<AppState>();
    let user = state.user.lock().unwrap();
    let games = user.custom.iter().filter_map(|game| {
        let file = Path::new(game.rom_path.as_deref()?);
        if !game.id.starts_with("emu-") || !file.extension()?.eq_ignore_ascii_case("scummvm") { return None; }
        let cjk = catalog::scummvm::cjk_title(&game.name)
            || file.file_stem().and_then(|stem| stem.to_str()).is_some_and(catalog::scummvm::cjk_title);
        Some((game.emulator_profile.clone()?, file.to_owned(), cjk))
    }).collect();
    (user.settings.clone(), games)
}

fn needs_sky_data(path: &Path) -> bool {
    use crate::emulators::rom_discovery::{network_rom_path, plain_path};
    let Some(folder) = path.parent() else { return false; };
    if !path.is_absolute() || network_rom_path(path) || !path.ancestors().all(plain_path)
        || !path.is_file() || extension(path) != "scummvm"
        || !matches!(folder.join("sky.cpt").try_exists(), Ok(false))
        || !["sky.dsk", "sky.dnr"].iter().all(|name| folder.join(name).is_file()) { return false; }
    let mut line = String::new();
    if !fs::File::open(path).and_then(|f| f.take(401).read_to_string(&mut line)).is_ok_and(|n| n <= 400) {
        return false;
    }
    matches!(line.lines().next().unwrap_or_default().trim().to_ascii_lowercase().as_str(), "sky" | "sky:sky")
}

fn scummvm_data(target: &crate::emulators::BiosTarget, language: &str, games: &ScummGames,
    files: &[PathBuf], downloads: &Downloads, report: &mut Option<EmulatorReport>) {
    use crate::emulators::rom_discovery::plain_path;
    use catalog::scummvm::{self, Status};
    let Some(system) = crate::emulator_bios::scummvm_system(target) else { return; };
    // Theme and translation formats vary with the core version. Check the managed
    // DLL on both passes, including after any asynchronous downloads.
    if target.core.as_deref().is_some_and(|core| scummvm::compatible(Path::new(core))) {
        let cjk = scummvm::cjk_language(language) || games.iter().any(|(id, _, cjk)| id == &target.id && *cjk);
        let row = report.get_or_insert_with(|| EmulatorReport::new("retroarch"));
        for key in [scummvm::COMMON, scummvm::CJK] {
            if key == scummvm::CJK && !cjk { continue; }
            let paths = downloads.jobs.get(&(target.preset.clone(), key.to_owned()))
                .filter(|job| job.profiles.contains(&target.id))
                .and_then(|job| job.result.as_ref()?.as_ref().ok());
            match scummvm::prepare(&system, key, paths.map(Vec::as_slice)) {
                Status::Present => row.found.push(key.into()),
                Status::Added => { row.copied = true; row.found.push(key.into()); }
                Status::Missing => row.missing.push(key.into()),
                Status::Protected => { row.local_only.insert(key.into()); row.missing.push(key.into()); }
            }
        }
    }
    if !games.iter().any(|(id, path, _)| id == &target.id && needs_sky_data(path)) { return; }
    if !matches!(fs::symlink_metadata(&system), Err(ref e) if e.kind() == io::ErrorKind::NotFound)
        && (!plain_path(&system) || !system.is_dir()) { return; }
    let file = system.join("sky.cpt");
    let row = report.get_or_insert_with(|| EmulatorReport::new("retroarch"));
    if !matches!(fs::symlink_metadata(&file), Err(ref e) if e.kind() == io::ErrorKind::NotFound) {
        if catalog::sky_bytes(&file).is_some() { row.found.push("sky.cpt".into()); }
        else {
            row.local_only.insert("sky.cpt".into());
            row.missing.push("sky.cpt".into());
        }
        return;
    }
    let bytes = files.iter().filter(|f| f.file_name().is_some_and(|name| name.eq_ignore_ascii_case("sky.cpt")))
        .find_map(|f| catalog::sky_bytes(f));
    if let Some(bytes) = bytes {
        let safe = || system.ancestors().all(plain_path) && system.is_dir();
        if (system.is_dir() || fs::create_dir(&system).is_ok()) && safe()
            && publish_bios(&file, &bytes, || if safe() { Ok(false) } else { Err(io::ErrorKind::InvalidInput.into()) }).is_ok() {
            row.copied = true;
            row.found.push("sky.cpt".into());
            return;
        }
    }
    // This game needs engine data, not a mandatory BIOS for every ScummVM title.
    row.missing.push("sky.cpt".into());
}

fn sweep_now(settings: &crate::store::Settings, games: &ScummGames, profile_ids: Option<&[String]>, downloads: &Downloads) -> Report {
    let inbox = location(settings);
    let targets = crate::emulators::bios_targets_for(settings, profile_ids, true);
    if targets.is_empty() { return Report { folder: inbox.to_string_lossy().into_owned(), emulators: Vec::new() }; }
    let cache = crate::paths::get().cache().join("bios-folder");
    let (mut files, mut folders) = if inbox.is_dir() { sources(&inbox, &cache) } else { (Vec::new(), Vec::new()) };
    let aliases = crate::retrobios::stage_aliases(&files, &cache.with_file_name("bios-aliases"));
    for alias in aliases {
        if let Some(parent) = alias.parent() { folders.push(parent.to_path_buf()); }
        files.push(alias);
    }
    let mut emulators = Vec::new();
    for target in targets {
        let executable = Path::new(&target.executable);
        let mut target_folders = folders.clone();
        let mut target_files = files.clone();
        downloads.sources(&target.preset, &target.id, &mut target_files, &mut target_folders);
        for package in crate::retrobios::PACKAGES.iter().filter(|package| package.preset == target.preset) {
            if let Some(path) = crate::retrobios::package_path(&official_folder(), package) {
                target_folders.push(path);
            }
        }
        let mut report = match target.preset.as_str() {
            "eden" => eden(executable, &target_files, &target_folders),
            "mednafen" => mednafen(executable, &target_files),
            "cemu" => cemu(executable, &target_files),
            "azahar" => azahar(executable, &target_files),
            "vita3k" => vita3k(executable, &target_files),
            preset => crate::emulator_bios::import_from_folders(preset, &target.executable, target.bios_folder.as_deref(),
                &target.arguments, target.platform.as_deref(), target.core.as_deref(), &inbox, &target_folders, &target_files).map(|outcome| EmulatorReport {
                    profile_id: String::new(), preset: preset.into(), name: String::new(), copied: outcome.copied, pending_emulator: outcome.pending_emulator,
                    found: outcome.found, missing: outcome.missing, required_missing: outcome.required_missing,
                    downloads: Default::default(), local_only: Default::default(),
                }),
        };
        scummvm_data(&target, &settings.language, games, &target_files, downloads, &mut report);
        if let Some(mut report) = report {
            report.profile_id = target.id;
            report.name = target.name;
            if report.copied { crate::log::info(&format!("bios folder: {} received new files", report.preset)); }
            emulators.push(report);
        }
    }
    Report { folder: inbox.to_string_lossy().into_owned(), emulators }
}

// A profile may need several independent files. Two profiles can share a download,
// but each only sees the groups it actually requested after checking local files.
#[derive(Default)]
struct Downloads {
    jobs: std::collections::BTreeMap<(String, String), Job>,
}

struct Job {
    profiles: std::collections::BTreeSet<String>,
    result: Option<Result<Vec<PathBuf>, &'static str>>,
}

impl Downloads {
    fn plan(report: &Report) -> Self {
        let mut plan = Self::default();
        for row in &report.emulators {
            if row.pending_emulator { continue; }
            for missing in &row.missing {
                if row.local_only.contains(missing) { continue; }
                if package(&row.preset, missing).is_none() && catalog::find(&row.preset, missing).is_none() { continue; }
                plan.jobs.entry((row.preset.clone(), missing.clone()))
                    .or_insert_with(|| Job { profiles: Default::default(), result: None })
                    .profiles.insert(row.profile_id.clone());
            }
        }
        plan
    }

    fn annotate(&self, report: &mut Report) {
        for row in &mut report.emulators {
            row.downloads.clear();
            for missing in &row.missing {
                let Some(job) = self.jobs.get(&(row.preset.clone(), missing.clone())) else { continue; };
                if !job.profiles.contains(&row.profile_id) || row.local_only.contains(missing) { continue; }
                let state = match job.result {
                    None => "downloading",
                    Some(Err(_)) => "failed",
                    Some(Ok(_)) => "waiting",
                };
                row.downloads.insert(missing.clone(), state);
            }
        }
    }

    fn sources(&self, preset: &str, profile: &str, files: &mut Vec<PathBuf>, folders: &mut Vec<PathBuf>) {
        for ((target, name), job) in &self.jobs {
            if target != preset || !job.profiles.contains(profile) { continue; }
            // These have their own ordered, versioned importer. Never give the
            // resources to a different core after a profile edit during transfer.
            if target == "retroarch" && matches!(name.as_str(), catalog::scummvm::COMMON | catalog::scummvm::CJK) { continue; }
            if let Some(Ok(paths)) = &job.result {
                for file in paths {
                    if let Some(parent) = file.parent() {
                        if !folders.iter().any(|folder| folder == parent) { folders.push(parent.to_owned()); }
                    }
                    files.push(file.clone());
                }
            }
        }
    }
}

fn package(preset: &str, name: &str) -> Option<&'static crate::retrobios::Package> {
    crate::retrobios::PACKAGES.iter().find(|item| item.preset == preset && item.filename.eq_ignore_ascii_case(name))
}

async fn resolve_missing(preset: &str, name: &str) -> Result<Vec<PathBuf>, &'static str> {
    if let Some(item) = package(preset, name) {
        // xemu has separate pinned packages including the empty disk. The importer
        // looks them up directly in the official folder on its next pass.
        crate::retrobios::download(&official_folder(), item).await?;
        return Ok(Vec::new());
    }
    let group = catalog::find(preset, name).ok_or("Unknown system file")?;
    let root = crate::paths::get().cache().join("bios-catalog");
    fs::create_dir_all(&root).map_err(|_| "Could not create the firmware cache")?;
    catalog::resolve(group, &root).await
}

async fn sweep(app: &AppHandle, profile_ids: Option<Vec<String>>) -> Report {
    let _running = SWEEP.lock().await;
    let (first, games) = snapshot(app);
    let first_ids = profile_ids.clone();
    let mut report = tauri::async_runtime::spawn_blocking(move ||
        sweep_now(&first, &games, first_ids.as_deref(), &Downloads::default())).await
        .unwrap_or_else(|_| Report { folder: String::new(), emulators: Vec::new() });
    let mut plan = Downloads::plan(&report);
    plan.annotate(&mut report);
    let _ = app.emit_to("main", "aster:bios-folder", &report);
    if plan.jobs.is_empty() { return report; }

    for ((preset, name), job) in &mut plan.jobs {
        let result = resolve_missing(preset, name).await;
        if let Err(error) = &result {
            crate::log::info(&format!("bios folder: {preset} could not download {name} ({error})"));
        }
        job.result = Some(result);
    }
    // A profile may have been removed or its paths changed during a long download.
    let (settings, games) = snapshot(app);
    match tauri::async_runtime::spawn_blocking(move || {
        let mut next = sweep_now(&settings, &games, profile_ids.as_deref(), &plan);
        plan.annotate(&mut next);
        next
    }).await {
        Ok(mut next) => {
            for row in &mut next.emulators {
                row.copied |= report.emulators.iter().any(|prior| prior.copied &&
                    prior.profile_id == row.profile_id && prior.preset == row.preset);
            }
            report = next;
        }
        Err(_) => {
            crate::log::warn("bios folder: could not check the downloaded files");
            for row in &mut report.emulators {
                for state in row.downloads.values_mut() { *state = "failed"; }
            }
        }
    }
    let _ = app.emit_to("main", "aster:bios-folder", &report);
    report
}

/// What changes the outcome: the BIOS folder's files and the emulators set up.
fn signature(settings: &crate::store::Settings, games: &ScummGames) -> String {
    let inbox = location(settings);
    let mut hasher = Sha256::new();
    hasher.update([catalog::scummvm::cjk_language(&settings.language) as u8]);
    for (profile, file, cjk) in games {
        hasher.update([*cjk as u8]);
        hasher.update(profile.as_bytes());
        hasher.update(file.to_string_lossy().as_bytes());
    }
    let mut files = Vec::new();
    let mut folders = Vec::new();
    plain_entries(&inbox, 4, &mut files, &mut folders);
    files.sort();
    for file in files {
        hasher.update(file.to_string_lossy().as_bytes());
        if let Ok(meta) = fs::metadata(&file) {
            hasher.update(meta.len().to_le_bytes());
            if let Ok(time) = meta.modified() { hasher.update(format!("{time:?}").as_bytes()); }
        }
    }
    for target in crate::emulators::bios_targets_for(settings, None, true) {
        // A core can be installed or switched without replacing retroarch.exe.
        // Include explicit config overrides and the firmware destination as well.
        let fields = [
            target.id.as_str(),
            target.preset.as_str(),
            target.executable.as_str(),
            target.platform.as_deref().unwrap_or_default(),
            target.core.as_deref().unwrap_or_default(),
            target.bios_folder.as_deref().unwrap_or_default(),
        ];
        hasher.update(target.arguments.len().to_le_bytes());
        for value in fields.into_iter().chain(target.arguments.iter().map(String::as_str)) {
            hasher.update(value.len().to_le_bytes());
            hasher.update(value.as_bytes());
        }
    }
    format!("{:x}", hasher.finalize())
}

pub(crate) fn watch(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(50)).await;
        let mut last = String::new();
        let mut retry_at = None;
        loop {
            let (settings, games) = snapshot(&app);
            let current = tauri::async_runtime::spawn_blocking(move || signature(&settings, &games)).await.unwrap_or_default();
            if current != last || retry_at.is_some_and(|at| std::time::Instant::now() >= at) {
                let report = sweep(&app, None).await;
                retry_at = report.emulators.iter().any(|row| !row.downloads.is_empty())
                    .then(|| std::time::Instant::now() + std::time::Duration::from_secs(120));
                last = current;
            }
            tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        }
    });
}

/// The BIOS folder, made if it is not there yet, for the onboarding to show.
#[tauri::command]
pub async fn bios_folder_location(app: AppHandle) -> Result<String, String> {
    let settings = app.state::<AppState>().user.lock().unwrap().settings.clone();
    let folder = location(&settings);
    fs::create_dir_all(&folder).map_err(|_| "Could not create the BIOS folder")?;
    Ok(folder.to_string_lossy().into_owned())
}

/// Opens the BIOS folder in File Explorer, so files can be dropped in.
#[tauri::command]
pub async fn bios_folder_open(app: AppHandle) -> Result<(), String> {
    let folder = bios_folder_location(app.clone()).await?;
    crate::launcher::open_folder(app, folder).await
}

/// Takes what is in the BIOS folder now, for the onboarding's «done» and for Settings.
#[tauri::command]
pub async fn bios_folder_sweep(app: AppHandle, profile_ids: Option<Vec<String>>) -> Result<Report, String> {
    let _ = bios_folder_location(app.clone()).await?;
    let result = sweep(&app, profile_ids).await;
    if result.folder.is_empty() { return Err("Could not check the BIOS folder".into()); }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_local_sky_game_without_its_own_data_needs_the_engine_table() {
        let mut nonce = [0; 8];
        getrandom::getrandom(&mut nonce).unwrap();
        let dir = std::env::temp_dir().join(format!("aster-sky-test-{}-{}", std::process::id(), u64::from_ne_bytes(nonce)));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("Title.scummvm");
        fs::write(&file, "sky:sky\n").unwrap();
        assert!(!needs_sky_data(&file));
        fs::write(dir.join("sky.dsk"), b"fixture").unwrap();
        fs::write(dir.join("sky.dnr"), b"fixture").unwrap();
        for id in ["sky:sky\r\n", " sky ", "SKY:SKY"] {
            fs::write(&file, id).unwrap();
            assert!(needs_sky_data(&file));
        }
        let oversized = "x".repeat(401);
        for id in ["", "scumm:monkey", "sky:sky-other", "other\nsky", oversized.as_str()] {
            fs::write(&file, id).unwrap();
            assert!(!needs_sky_data(&file));
        }
        fs::write(&file, "sky").unwrap();
        fs::write(dir.join("sky.cpt"), b"do not replace").unwrap();
        assert!(!needs_sky_data(&file));
        assert!(catalog::sky_bytes(&dir.join("sky.cpt")).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn switch_keys_are_told_apart_from_shader_caches_and_cemu_keys() {
        assert!(switch_keys("header_key = 0011aabb\nkey_area_key_application_00 = ffee\n"));
        assert!(!switch_keys("\u{1}\u{2}GLideN64 binary cache"));
        assert!(!switch_keys(""));
        assert!(cemu_keys("# Wii U common key\nd7b00402659ba2abd2cb0db27fa2b656 # common\n"));
        assert!(!cemu_keys("header_key = 0011"));
    }

    #[test]
    fn eden_distinguishes_empty_partial_and_installed_directories() {
        let root = std::env::temp_dir().join(format!("aster-eden-{}-{}", std::process::id(), std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&root).unwrap();
        let marker = root.join(".aster-firmware");
        fs::write(&marker, "Firmware 22.1.0|80").unwrap();
        let empty = eden_inventory(&root).unwrap();
        assert!(!empty.ready() && empty.accepts("22.1.0"));
        let file = |i: usize| root.join(format!("{i:032x}.nca"));
        fs::write(file(0), [1; 4096]).unwrap();
        assert!(eden_inventory(&root).is_err());
        fs::remove_file(&marker).unwrap();
        let partial = eden_inventory(&root).unwrap();
        assert!(!partial.ready() && !partial.accepts("22.2.0"));
        for i in 1..EDEN_MIN_FILES { fs::write(file(i), [1; 4096]).unwrap(); }
        let local = eden_inventory(&root).unwrap();
        assert!(local.ready() && !local.accepts("22.2.0"));
        fs::write(&marker, "Firmware 22.1.0|80").unwrap();
        let managed = eden_inventory(&root).unwrap();
        assert!(managed.ready() && managed.accepts("22.2.0") && !managed.accepts("22.0.0"));
        let bucket = root.join("000000AF");
        fs::create_dir(&bucket).unwrap();
        fs::rename(file(0), bucket.join(format!("{:032X}.cnmt.nca", 0))).unwrap();
        let nested = eden_inventory(&root).unwrap();
        assert!(nested.ready() && !nested.accepts("22.2.0"));
        fs::write(file(0), [1; 4096]).unwrap();
        assert!(eden_inventory(&root).is_err());
        fs::remove_file(file(0)).unwrap();
        fs::write(file(1), []).unwrap();
        assert!(eden_inventory(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "Downloads the pinned firmware into an isolated QA directory"]
    fn live_firmware_catalog_round_trip() {
        let root = PathBuf::from(std::env::var_os("ASTER_FIRMWARE_TEST").expect("isolated QA root"));
        assert!(root.is_absolute() && root.ends_with("v101-firmware-roundtrip"));
        fs::create_dir_all(&root).unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(3).enable_all().build().unwrap();
        runtime.block_on(async {
            let group = catalog::find("eden", "Switch firmware").unwrap();
            let files = catalog::resolve(group, &root).await.unwrap();
            assert_eq!(files.len(), 229);
            let folder = files[0].parent().unwrap().to_owned();
            let (_, parts, label) = switch_firmware(&[folder]).unwrap();
            assert_eq!(parts.len(), files.len());
            let target = root.join("portable/user/nand/system/Contents/registered");
            if !target.exists() {
                install_switch_firmware(&target, &parts, &label).unwrap();
            }
            let installed = eden_inventory(&target).unwrap();
            assert_eq!(installed.files.len(), files.len());
            assert!(!installed.accepts(&label));
            for source in files {
                let destination = target.join(source.file_name().unwrap());
                assert_eq!(Sha256::digest(fs::read(source).unwrap()), Sha256::digest(fs::read(destination).unwrap()));
            }
            println!("Eden: all 229 files installed and verified");
            let collection = catalog::xbox_collection(&root).await.unwrap();
            assert_eq!(fs::read_dir(collection.join("Xbox")).unwrap().count(), 3);
            println!("xemu: 19 pinned files verified");
            let official = root.join("official");
            for package in crate::retrobios::PACKAGES {
                crate::retrobios::download(&official, package).await.unwrap();
                assert!(crate::retrobios::package_path(&official, package).is_some());
            }
            println!("xemu: 3 default packages verified");
        });
    }

    #[test]
    fn download_scope_is_the_profile_and_requirement() {
        let mut a = EmulatorReport::new("retroarch");
        a.profile_id = "a".into();
        a.missing = vec!["bios7.bin".into(), "bios9.bin".into(), "manual".into()];
        let mut b = a.clone();
        b.profile_id = "b".into();
        b.local_only.insert("bios9.bin".into());
        let mut c = a.clone();
        c.profile_id = "c".into();
        c.pending_emulator = true;
        let mut report = Report { folder: String::new(), emulators: vec![a, b, c] };
        let mut plan = Downloads::plan(&report);
        assert_eq!(plan.jobs.len(), 2);
        plan.annotate(&mut report);
        assert_eq!(report.emulators[0].downloads["bios7.bin"], "downloading");
        assert_eq!(report.emulators[1].downloads.len(), 1);
        assert!(report.emulators[2].downloads.is_empty());
        for ((_, name), job) in &mut plan.jobs {
            job.result = Some(if name == "bios9.bin" { Ok(vec![PathBuf::from("cache/bios9.bin")]) } else { Err("offline") });
        }
        plan.annotate(&mut report);
        assert_eq!(report.emulators[0].downloads["bios7.bin"], "failed");
        assert_eq!(report.emulators[0].downloads["bios9.bin"], "waiting");
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        plan.sources("retroarch", "b", &mut files, &mut folders);
        plan.sources("retroarch", "c", &mut files, &mut folders);
        plan.sources("mgba", "a", &mut files, &mut folders);
        assert!(files.is_empty() && folders.is_empty());
        plan.sources("retroarch", "a", &mut files, &mut folders);
        assert_eq!(folders, [PathBuf::from("cache")]);
        assert_eq!(files, [PathBuf::from("cache/bios9.bin")]);
    }

    #[test]
    fn the_newest_firmware_version_wins() {
        assert_eq!(version_numbers("Firmware 22.1.0"), vec![22, 1, 0]);
        assert!(version_numbers("Firmware 22.1.0") > version_numbers("Firmware 19.0.1"));
        assert!(version_numbers("Firmware").is_empty());
    }

    #[test]
    fn the_larger_prod_keys_is_taken() {
        let root = std::env::temp_dir().join(format!("aster-bios-folder-{}", std::process::id()));
        fs::create_dir_all(root.join("Eden/keys")).unwrap();
        fs::write(root.join("prod.keys"), "a = 01\nb = 02\nc = 03\n").unwrap();
        fs::write(root.join("Eden/keys/prod.keys"), "a = 01\n").unwrap();
        let files = vec![root.join("Eden/keys/prod.keys"), root.join("prod.keys")];
        assert_eq!(best_text(&files, "prod.keys", switch_keys), Some(root.join("prod.keys")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn archives_are_unpacked_once_and_their_folders_offered() {
        let root = std::env::temp_dir().join(format!("aster-bios-unpack-{}", std::process::id()));
        let inbox = root.join("bios");
        let cache = root.join("cache");
        fs::create_dir_all(&inbox).unwrap();
        let mut zip = zip::ZipWriter::new(fs::File::create(inbox.join("Firmware 22.1.0.zip")).unwrap());
        for index in 0..3 {
            zip.start_file(format!("{index}.nca"), zip::write::SimpleFileOptions::default()).unwrap();
            io::Write::write_all(&mut zip, b"nca").unwrap();
        }
        zip.finish().unwrap();
        let (files, folders) = sources(&inbox, &cache);
        assert_eq!(files.iter().filter(|file| extension(file) == "nca").count(), 3);
        assert!(folders.iter().any(|folder| folder.starts_with(&cache)));
        fs::remove_file(inbox.join("Firmware 22.1.0.zip")).unwrap();
        sources(&inbox, &cache);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
        fs::remove_dir_all(root).unwrap();
    }
}
