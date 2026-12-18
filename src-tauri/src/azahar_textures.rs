//! First Azahar pack with an explicit redistributable license and pinned upstream bytes.

use super::{emulator_ini, plain_path, ppsspp, Index, Pack, CANCELLED, UNREADABLE};
use crate::emulator_bios::{read_firmware_config, write_emulator_config};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const TITLE_IDS: [&str; 2] = ["000400000F700100", "000400000F700200"];
const ARCHIVE: &str = "dunban_s_scar_removed.zip";
const LABEL: &str = "Dunban's Scar Removed · wexiyeb618 (CC0 1.0)";
const FOLDER: &str = "Dunban's Scar Removed";
const SOURCE: &str = "https://gamebanana.com/dl/1059297";
const BYTES: u64 = 28_001;
const SHA1: &str = "53ac341f6f6a3a94b2284c908f61d028c861f68b";
const SHA256: &str = "02fdc767e691f26a4d498cb604403b3fb7db2ad9b39bec35c8514793344e81f9";
const UTILITY: &str = "Utility";
const USE_GLOBAL: &str = r"custom_textures\use_global";
const DEFAULT: &str = r"custom_textures\default";
const SWITCH: &str = "custom_textures";

pub(super) fn index() -> Index {
    TITLE_IDS.into_iter().map(|title_id| (title_id.to_owned(), vec![Pack {
        name: ARCHIVE.to_owned(), size: BYTES, sha1: SHA1.to_owned(), item: None,
    }])).collect()
}

pub(super) fn label(name: &str) -> Option<&'static str> { (name == ARCHIVE).then_some(LABEL) }

pub(super) fn download_url(pack: &Pack) -> Option<&'static str> {
    (pack.name == ARCHIVE && pack.size == BYTES && pack.sha1 == SHA1 && pack.item.is_none()).then_some(SOURCE)
}

pub(super) fn download_host(host: &str) -> bool {
    if matches!(host, "gamebanana.com" | "files.gamebanana.com") { return true; }
    host.strip_prefix("filecache").and_then(|host| host.strip_suffix(".gamebanana.com"))
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
}

pub(super) fn verify(archive: &Path, cancelled: &AtomicBool) -> Result<bool, String> {
    if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
    if !ppsspp::safe_path(archive) || !plain_path(archive) { return Ok(false); }
    let file = fs::File::open(archive).map_err(|_| UNREADABLE)?;
    if file.metadata().map_err(|_| UNREADABLE)?.len() != BYTES { return Ok(false); }
    let mut bytes = Vec::with_capacity(BYTES as usize);
    file.take(BYTES + 1).read_to_end(&mut bytes).map_err(|_| UNREADABLE)?;
    if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
    Ok(bytes.len() as u64 == BYTES && format!("{:x}", Sha256::digest(&bytes)) == SHA256)
}

pub(super) fn textures(user: &Path) -> PathBuf { user.join("load/textures") }

pub(super) fn marker(textures: &Path, title: &str) -> PathBuf {
    textures.join(format!(".aster-texture-pack-{title}.json"))
}

pub(super) fn folder_in(staging: &Path, title: &str, pack: &Pack) -> Option<PathBuf> {
    if !TITLE_IDS.contains(&title) || download_url(pack).is_none() { return None; }
    let folder = staging.join(FOLDER);
    if !ppsspp::safe_path(&folder) || !folder.is_dir() { return None; }
    let mut pngs = 0;
    for entry in fs::read_dir(&folder).ok()? {
        let entry = entry.ok()?;
        let path = entry.path();
        if !entry.file_type().ok()?.is_file() || !plain_path(&path) { return None; }
        let name = path.file_name()?.to_str()?;
        if name.starts_with("tex1_") && name.ends_with(".png") { pngs += 1; }
        else if name != "pack.json" { return None; }
    }
    (pngs == 5 && folder.join("pack.json").is_file()).then_some(folder)
}

fn custom_config(user: &Path, title: &str) -> Option<PathBuf> {
    TITLE_IDS.contains(&title).then(|| user.join("config/custom").join(format!("{title}.ini")))
}

fn config(user: &Path, title: &str) -> Result<Option<String>, &'static str> {
    let custom = custom_config(user, title).ok_or(UNREADABLE)?;
    let global = user.join("config/qt-config.ini");
    if ![&custom, &global].into_iter().all(|path| ppsspp::safe_path(path)) { return Err(UNREADABLE); }
    if let Some(text) = read_firmware_config(&custom, UNREADABLE)? {
        let setting = emulator_ini::optional_windows_value(&text, UTILITY, USE_GLOBAL).ok_or(UNREADABLE)?;
        if setting.is_some_and(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "false" | "0")) {
            return Ok(Some(text));
        }
    }
    read_firmware_config(&global, UNREADABLE)
}

fn true_setting(text: &str, key: &str) -> Option<bool> {
    Some(emulator_ini::optional_windows_value(text, UTILITY, key)?
        .is_some_and(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "true" | "1")))
}

pub(super) fn loading_on(user: &Path, title: &str) -> bool {
    config(user, title).ok().flatten().is_some_and(|text| {
        true_setting(&text, DEFAULT) == Some(false) && true_setting(&text, SWITCH) == Some(true)
    })
}

pub(super) fn turn_on(user: &Path, title: &str) -> bool {
    if loading_on(user, title) { return true; }
    let Some(path) = custom_config(user, title).filter(|path| ppsspp::safe_path(path)) else { return false; };
    let Ok(before) = read_firmware_config(&path, UNREADABLE) else { return false; };
    let mut after = before.clone().unwrap_or_default();
    for (key, value) in [(SWITCH, "true"), (DEFAULT, "false"), (USE_GLOBAL, "false")] {
        if emulator_ini::set_or_add_windows(&mut after, UTILITY, key, value).is_none() {
            return false;
        }
    }
    let Some(folder) = path.parent() else { return false; };
    if fs::create_dir_all(folder).is_err() || !ppsspp::safe_path(&path) {
        return false;
    }
    write_emulator_config(&path, before.as_deref(), &after, UNREADABLE).is_ok() && loading_on(user, title)
}
