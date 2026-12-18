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
    download_file: Option<&'static str>,
    download_state: Option<&'static str>,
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

fn publish_bios(target: &Path, bytes: &[u8], check: impl FnOnce() -> io::Result<bool>) -> io::Result<()> {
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

/// A Switch firmware: a folder holding the system's `.nca` files (238 for 22.1.0), named after its version.
fn switch_firmware(folders: &[PathBuf]) -> Option<(PathBuf, Vec<PathBuf>, String)> {
    folders.iter().filter_map(|folder| {
        let files: Vec<_> = fs::read_dir(folder).ok()?.flatten().map(|entry| entry.path())
            .filter(|path| path.is_file() && extension(path) == "nca").collect();
        if files.len() < 80 { return None; }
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
    match switch_firmware(folders) {
        Some((_, ncas, label)) => {
            let mark = registered.join(".aster-firmware");
            let wanted = format!("{label}|{}", ncas.len());
            if fs::read_to_string(&mark).ok().as_deref() != Some(wanted.as_str()) {
                match install_switch_firmware(&registered, &ncas, &wanted) {
                    Ok(()) => { report.copied = true; crate::log::info(&format!("bios folder: Switch firmware {label} installed for Eden")); }
                    Err(error) => {
                        crate::log::warn(&format!("bios folder: Switch firmware for Eden: {error}"));
                        if !fs::read_dir(&registered).is_ok_and(|entries| entries.flatten().any(|entry| extension(&entry.path()) == "nca")) {
                            report.required_missing = true;
                            report.missing.push("Switch firmware".into());
                        }
                        return Some(report);
                    }
                }
            }
            let version = version_numbers(&label).iter().map(u32::to_string).collect::<Vec<_>>().join(".");
            report.found.push(if version.is_empty() { "Switch firmware".into() } else { format!("Switch firmware {version}") });
        }
        None if fs::read_dir(&registered).is_ok_and(|mut entries| entries.next().is_some()) => report.found.push("Switch firmware".into()),
        None => { report.required_missing = true; report.missing.push("Switch firmware".into()); }
    }
    Some(report)
}

/// Prepare the replacement beside Eden's active firmware and retain the prior directory.
fn install_switch_firmware(registered: &Path, ncas: &[PathBuf], mark: &str) -> io::Result<()> {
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
        fs::write(staging.join(".aster-firmware"), mark)?;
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
            found: Vec::new(), missing: Vec::new(), required_missing: false, download_file: None, download_state: None }
    }
}

fn official_folder() -> PathBuf { crate::paths::get().cache().join("bios-official") }

fn sweep_now(settings: &crate::store::Settings, profile_ids: Option<&[String]>) -> Report {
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
        for package in crate::retrobios::PACKAGES.iter().filter(|package| package.preset == target.preset) {
            if let Some(path) = crate::retrobios::package_path(&official_folder(), package) {
                if let Some(parent) = path.parent() { target_folders.push(parent.to_path_buf()); }
            }
        }
        let report = match target.preset.as_str() {
            "eden" => eden(executable, &files, &folders),
            "mednafen" => mednafen(executable, &files),
            "cemu" => cemu(executable, &files),
            "azahar" => azahar(executable, &files),
            "vita3k" => vita3k(executable, &files),
            preset => crate::emulator_bios::import_from_folders(preset, &target.executable, target.bios_folder.as_deref(),
                &target.arguments, &inbox, &target_folders, &files).map(|outcome| EmulatorReport {
                    profile_id: String::new(), preset: preset.into(), name: String::new(), copied: outcome.copied, pending_emulator: outcome.pending_emulator,
                    found: outcome.found, missing: outcome.missing, required_missing: outcome.required_missing,
                    download_file: None, download_state: None,
                }),
        };
        if let Some(mut report) = report {
            report.profile_id = target.id;
            report.name = target.name;
            if report.copied { crate::log::info(&format!("bios folder: {} received new files", report.preset)); }
            emulators.push(report);
        }
    }
    Report { folder: inbox.to_string_lossy().into_owned(), emulators }
}

async fn sweep(app: &AppHandle, profile_ids: Option<Vec<String>>) -> Report {
    let _running = SWEEP.lock().await;
    let settings = app.state::<AppState>().user.lock().unwrap().settings.clone();
    let first = settings.clone();
    let first_ids = profile_ids.clone();
    let mut report = tauri::async_runtime::spawn_blocking(move || sweep_now(&first, first_ids.as_deref())).await
        .unwrap_or_else(|_| Report { folder: String::new(), emulators: Vec::new() });

    let wanted: Vec<_> = crate::retrobios::PACKAGES.iter().filter(|item| {
        report.emulators.iter().any(|emulator| emulator.preset == item.preset
            && emulator.missing.iter().any(|entry| entry.eq_ignore_ascii_case(item.filename)))
    }).collect();
    for row in &mut report.emulators {
        if let Some(item) = wanted.iter().find(|item| item.preset == row.preset
            && row.missing.iter().any(|entry| entry.eq_ignore_ascii_case(item.filename))) {
            row.download_file = Some(item.filename);
            row.download_state = Some("downloading");
        }
    }
    let _ = app.emit_to("main", "aster:bios-folder", &report);
    if wanted.is_empty() { return report; }

    let mut failed = std::collections::BTreeSet::new();
    for item in &wanted {
        if let Err(error) = crate::retrobios::download(&official_folder(), item).await {
            crate::log::info(&format!("bios folder: could not download {} ({error})", item.filename));
            failed.insert(item.preset);
        }
    }
    report = tauri::async_runtime::spawn_blocking(move || sweep_now(&settings, profile_ids.as_deref())).await
        .unwrap_or_else(|_| Report { folder: String::new(), emulators: Vec::new() });
    for row in &mut report.emulators {
        if let Some(item) = wanted.iter().find(|item| item.preset == row.preset
            && row.missing.iter().any(|entry| entry.eq_ignore_ascii_case(item.filename)))
        {
            row.download_file = Some(item.filename);
            row.download_state = Some(if failed.contains(row.preset.as_str()) { "failed" } else { "waiting" });
        }
    }
    let _ = app.emit_to("main", "aster:bios-folder", &report);
    report
}

/// What changes the outcome: the BIOS folder's files and the emulators set up.
fn signature(settings: &crate::store::Settings) -> String {
    let inbox = location(settings);
    let mut hasher = Sha256::new();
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
        hasher.update(target.id.as_bytes());
        hasher.update(target.preset.as_bytes());
        hasher.update(target.executable.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

pub(crate) fn watch(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(50)).await;
        let mut last = String::new();
        let mut retry_at = None;
        loop {
            let settings = app.state::<AppState>().user.lock().unwrap().settings.clone();
            let current = tauri::async_runtime::spawn_blocking(move || signature(&settings)).await.unwrap_or_default();
            if current != last || retry_at.is_some_and(|at| std::time::Instant::now() >= at) {
                let report = sweep(&app, None).await;
                retry_at = report.emulators.iter().any(|row| matches!(row.download_state, Some("failed" | "waiting")))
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
    fn switch_keys_are_told_apart_from_shader_caches_and_cemu_keys() {
        assert!(switch_keys("header_key = 0011aabb\nkey_area_key_application_00 = ffee\n"));
        assert!(!switch_keys("\u{1}\u{2}GLideN64 binary cache"));
        assert!(!switch_keys(""));
        assert!(cemu_keys("# Wii U common key\nd7b00402659ba2abd2cb0db27fa2b656 # common\n"));
        assert!(!cemu_keys("header_key = 0011"));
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
