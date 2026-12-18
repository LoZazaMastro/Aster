use super::{emulator_ini, free_space, plain_path, State, CANCELLED, MARKER, UNREADABLE};
use crate::emulator_bios::{read_firmware_config, write_emulator_config};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;
use zip::write::SimpleFileOptions;

const PACK: &str = "textures.zip";
const INI: &str = "textures.ini";
const NATIVE_SWITCH: &str = "Turn on texture replacement in PPSSPP settings.";

#[derive(Deserialize, Serialize)]
struct InstalledPack {
    bytes: u64,
    sha1: String,
    modified_ns: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

pub(super) fn safe_path(path: &Path) -> bool {
    path.ancestors().all(|p| match fs::symlink_metadata(p) {
        Ok(_) => plain_path(p),
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    })
}

pub(super) fn state(folder: &Path) -> Option<State> {
    if !safe_path(folder) { return Some(State::Own); }
    let has_files = fs::read_dir(folder).ok()?.next().is_some();
    if let Some(marker) = marker(folder) {
        if fs::metadata(folder.join(PACK)).is_ok_and(|pack| pack.len() == marker.bytes && modified_ns(&pack) == Some(marker.modified_ns)) {
            return Some(State::Installed);
        }
    }
    has_files.then_some(State::Own)
}

pub(super) fn installed_name(folder: &Path) -> Option<String> {
    if state(folder) != Some(State::Installed) { return None; }
    marker(folder)?.name
}

/// Replacement may move the entire directory. Only an unmodified Aster pack
/// with no other files can be moved without taking the player's own data.
pub(super) fn replacement_owned(folder: &Path, cancelled: &AtomicBool) -> Result<bool, String> {
    if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
    if !replacement_files_only(folder)? { return Ok(false); }
    let Some(owned) = marker(folder) else { return Ok(false); };
    let pack = folder.join(PACK);
    if fs::metadata(&pack).map_err(|_| UNREADABLE)?.len() != owned.bytes { return Ok(false); }
    let current = hash(&pack, cancelled)?;
    Ok(current.bytes == owned.bytes && current.sha1 == owned.sha1 && replacement_files_only(folder)?)
}

fn replacement_files_only(folder: &Path) -> Result<bool, String> {
    if !safe_path(folder) || !folder.is_dir() { return Ok(false); }
    let mut files = 0;
    for entry in fs::read_dir(folder).map_err(|_| UNREADABLE)? {
        let entry = entry.map_err(|_| UNREADABLE)?;
        let name = entry.file_name();
        if (name != PACK && name != MARKER) || !plain_path(&entry.path())
            || !entry.file_type().map_err(|_| UNREADABLE)?.is_file()
        {
            return Ok(false);
        }
        files += 1;
    }
    Ok(files == 2)
}

fn modified_ns(meta: &fs::Metadata) -> Option<u64> {
    meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos().try_into().ok()
}

fn marker(folder: &Path) -> Option<InstalledPack> {
    let path = folder.join(MARKER);
    let pack = folder.join(PACK);
    if !plain_path(&path) || !plain_path(&pack) || fs::metadata(&path).ok()?.len() > 1024 { return None; }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn payloads(folder: &Path, serial: &str, depth: u8, matches: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if !plain_path(&path) { return Err(io::Error::other(UNREADABLE)); }
        if !path.is_dir() { continue; }
        if path.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(serial))
            && plain_path(&path.join(INI)) && path.join(INI).is_file()
        {
            matches.push(path);
        } else if depth > 0 {
            payloads(&path, serial, depth - 1, matches)?;
        }
    }
    Ok(())
}

fn checked_ini(root: &Path, path: &Path, serial: &str, primary: bool) -> Option<()> {
    if fs::metadata(path).ok()?.len() > 4 * 1024 * 1024 { return None; }
    let text = fs::read_to_string(path).ok()?;
    let mut group = "";
    let mut declares_games = false;
    let mut contains_game = false;
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            group = name.trim();
            declares_games |= primary && group.eq_ignore_ascii_case("games");
            continue;
        }
        let games = primary && group.eq_ignore_ascii_case("games");
        if line.starts_with(['#', ';']) || !(games || group.eq_ignore_ascii_case("hashes")) {
            continue;
        }
        let Some((key, raw)) = line.split_once('=') else { continue; };
        if games && !key.trim().eq_ignore_ascii_case(serial) { continue; }
        contains_game |= games;
        let value = raw.split('#').next()?.trim().trim_matches('"');
        if games && (value == "true" || value == INI) { continue; }
        if !value.is_empty() {
            let relative = Path::new(value);
            if relative.components().any(|part| !matches!(part, Component::Normal(_))) { return None; }
            let asset = root.join(relative);
            if !safe_path(&asset) || !asset.is_file() { return None; }
            if games { checked_ini(root, &asset, serial, false)?; }
        }
    }
    (!declares_games || contains_game).then_some(())
}

fn source_files(
    source: &Path, cancelled: &AtomicBool, depth: u8, files: &mut Vec<(PathBuf, u64)>,
) -> Result<(), String> {
    for entry in fs::read_dir(source).map_err(|_| UNREADABLE)? {
        if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
        let path = entry.map_err(|_| UNREADABLE)?.path();
        if !plain_path(&path) { return Err(UNREADABLE.into()); }
        if path.is_dir() {
            if depth == 0 { return Err(UNREADABLE.into()); }
            source_files(&path, cancelled, depth - 1, files)?;
            continue;
        }
        let metadata = fs::metadata(&path).map_err(|_| UNREADABLE)?;
        if !metadata.is_file() { return Err(UNREADABLE.into()); }
        files.push((path, metadata.len()));
    }
    Ok(())
}

fn hash(path: &Path, cancelled: &AtomicBool) -> Result<InstalledPack, String> {
    let mut file = fs::File::open(path).map_err(|_| UNREADABLE)?;
    let metadata = file.metadata().map_err(|_| UNREADABLE)?;
    let bytes = metadata.len();
    let modified_ns = modified_ns(&metadata).ok_or(UNREADABLE)?;
    let mut hash = Sha1::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
        let n = file.read(&mut buf).map_err(|_| UNREADABLE)?;
        if n == 0 { break; }
        hash.update(&buf[..n]);
    }
    Ok(InstalledPack { bytes, sha1: format!("{:x}", hash.finalize()), modified_ns, name: None })
}

pub(super) fn prepare(staging: &Path, serial: &str, pack_name: &str, cancelled: &AtomicBool) -> Result<PathBuf, String> {
    let mut matches = Vec::new();
    payloads(staging, serial, 4, &mut matches).map_err(|_| UNREADABLE)?;
    let [source] = matches.as_slice() else { return Err(UNREADABLE.into()); };
    checked_ini(source, &source.join(INI), serial, true).ok_or(UNREADABLE)?;
    let mut files = Vec::new();
    source_files(source, cancelled, 10, &mut files)?;
    if files.len() < 2 { return Err(UNREADABLE.into()); }
    let estimate = files.iter().fold(128 * 1024u64, |sum, (_, bytes)| sum.saturating_add(*bytes).saturating_add(512));
    if free_space(staging).is_some_and(|available| available < estimate) {
        return Err("Not enough free space for this Texture Pack".into());
    }
    let ready = staging.join(".aster-ppsspp-ready");
    fs::create_dir(&ready).map_err(|_| UNREADABLE)?;
    let path = ready.join(PACK);
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).map_err(|_| UNREADABLE)?);
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut buffer = vec![0u8; 1024 * 1024];
    for (file, _) in files {
        let name = file.strip_prefix(source).map_err(|_| UNREADABLE)?.to_str().ok_or(UNREADABLE)?.replace('\\', "/");
        zip.start_file(name, SimpleFileOptions::default().large_file(true)).map_err(|_| UNREADABLE)?;
        let mut input = fs::File::open(file).map_err(|_| UNREADABLE)?;
        loop {
            if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
            let bytes = input.read(&mut buffer).map_err(|_| UNREADABLE)?;
            if bytes == 0 { break; }
            zip.write_all(&buffer[..bytes]).map_err(|_| UNREADABLE)?;
        }
    }
    zip.finish().map_err(|_| UNREADABLE)?.sync_all().map_err(|_| UNREADABLE)?;
    let mut marker = hash(&path, cancelled)?;
    marker.name = Some(pack_name.to_owned());
    let mut record = fs::File::create(ready.join(MARKER)).map_err(|_| UNREADABLE)?;
    serde_json::to_writer(&mut record, &marker).map_err(|_| UNREADABLE)?;
    record.sync_all().map_err(|_| UNREADABLE)?;
    Ok(ready)
}

pub(super) fn remove(folder: &Path) -> Result<(), String> {
    let owned = marker(folder).ok_or(UNREADABLE)?;
    let pack = folder.join(PACK);
    let current = hash(&pack, &AtomicBool::new(false))?;
    if current.bytes != owned.bytes || current.sha1 != owned.sha1 { return Err("This game already has its own textures".into()); }
    fs::remove_file(pack).map_err(|_| "Could not remove the Texture Pack")?;
    let _ = fs::remove_file(folder.join(MARKER));
    let _ = fs::remove_dir(folder);
    Ok(())
}

fn config_value(ini: &Path) -> Option<bool> {
    if !safe_path(ini) { return Some(false); }
    let Ok(text) = read_firmware_config(ini, UNREADABLE) else { return Some(false); };
    emulator_ini::value(text.as_deref()?, "Graphics", "ReplaceTextures")
        .map(|value| value.eq_ignore_ascii_case("true") || value == "1")
}

fn system(root: &Path) -> PathBuf { root.join("memstick/PSP/SYSTEM") }

pub(super) fn active(root: &Path, serial: &str) -> bool {
    let system = system(root);
    config_value(&system.join(format!("{serial}_ppsspp.ini")))
        .or_else(|| config_value(&system.join("ppsspp.ini"))).unwrap_or(true)
}

pub(super) fn enable(root: &Path, serial: &str) -> Result<(), &'static str> {
    if active(root, serial) { return Ok(()); }
    let system = system(root);
    let path = system.join(format!("{serial}_ppsspp.ini"));
    if !safe_path(&path) { return Err(UNREADABLE); }
    // Creating a PPSSPP per-game file from scratch also resets its controls and shader overrides.
    let original = read_firmware_config(&path, UNREADABLE)?.ok_or(NATIVE_SWITCH)?;
    let mut edited = original.clone();
    emulator_ini::set_or_add_windows(&mut edited, "Graphics", "ReplaceTextures", "True").ok_or(UNREADABLE)?;
    write_emulator_config(&path, Some(&original), &edited, UNREADABLE)?;
    Ok(())
}

#[cfg(test)]
mod ownership_tests {
    use super::*;

    #[test]
    fn replacement_only_accepts_an_intact_pack_without_user_files() {
        let id = UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let folder = std::env::temp_dir().join(format!("aster-ppsspp-ownership-{}-{id}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let pack = folder.join(PACK);
        let record = folder.join(MARKER);
        let cancelled = AtomicBool::new(false);
        fs::write(&pack, b"original ZIP bytes").unwrap();
        let mut installed = hash(&pack, &cancelled).unwrap();
        fs::write(&record, serde_json::to_vec(&installed).unwrap()).unwrap();
        assert_eq!(replacement_owned(&folder, &cancelled), Ok(true));
        assert_eq!(installed_name(&folder), None);

        installed.name = Some("Example.rar".into());
        fs::write(&record, serde_json::to_vec(&installed).unwrap()).unwrap();
        assert_eq!(installed_name(&folder).as_deref(), Some("Example.rar"));
        let extra = folder.join("player-texture.png");
        fs::write(&extra, b"player data").unwrap();
        assert_eq!(replacement_owned(&folder, &cancelled), Ok(false));
        assert_eq!(fs::read(&extra).unwrap(), b"player data");
        fs::remove_file(extra).unwrap();

        fs::write(&pack, b"modified ZIP bytes").unwrap();
        assert_eq!(fs::metadata(&pack).unwrap().len(), installed.bytes);
        assert_eq!(replacement_owned(&folder, &cancelled), Ok(false));
        cancelled.store(true, Ordering::Release);
        assert_eq!(replacement_owned(&folder, &cancelled), Err(CANCELLED.into()));
        assert_eq!(fs::read(&pack).unwrap(), b"modified ZIP bytes");
        fs::remove_file(&pack).unwrap();
        fs::remove_file(&record).unwrap();
        fs::remove_dir(&folder).unwrap();
    }
}
