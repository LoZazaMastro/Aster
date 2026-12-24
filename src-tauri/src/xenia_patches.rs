use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use sha1::{Digest, Sha1};
use toml_edit::{DocumentMut, Item, Table};

use super::{DownloadSource, INVALID, Staging, download, plain_path, safe_member};

#[derive(Deserialize)]
struct Pin<'a> {
    version: &'a str,
    url: &'a str,
    size: u64,
    sha256: &'a str,
}

fn pin() -> Option<Pin<'static>> {
    #[derive(Deserialize)]
    struct Pins<'a> {
        #[serde(rename = "xenia-game-patches", borrow)]
        xenia: Pin<'a>,
    }
    let pins: Pins<'_> = serde_json::from_str(include_str!("../external-binaries.json")).ok()?;
    let pin = pins.xenia;
    (pin.version.len() == 40 && pin.version.bytes().all(|byte| byte.is_ascii_hexdigit())
        && pin.url == format!("https://codeload.github.com/xenia-canary/game-patches/zip/{}", pin.version)
        && pin.sha256.len() == 64 && pin.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        && (1..=2 * 1024 * 1024).contains(&pin.size)).then_some(pin)
}

fn performance_priority(name: &str) -> Option<u8> {
    Some(match name.to_ascii_lowercase().as_str() {
        "performance patch, option b: optimized settings (smart shadow cuts)"
        | "performance patch: optimized settings (smart shadow cuts)" => 0,
        "disable ambient occlusion" | "disable ssao" => 2,
        "disable depth of field & motion blur" | "disable depth of field" => 3,
        "disable motion blur" => 4,
        "disable lens flares" => 5,
        _ => return None,
    })
}

fn patch_priority(patch: &Table) -> Option<u8> {
    let name = patch.get("name")?.as_str()?.to_ascii_lowercase();
    if matches!(name.as_str(), "60 fps" | "60 fps + jump fix" | "60 fps - game speed fix") {
        // A 60 FPS label alone says nothing about simulation timing. Use the catalog's
        // positive evidence and leave variants with requirements or known side effects off.
        let details = patch.get("desc")?.as_str()?.to_ascii_lowercase();
        let timing = ["corrects in-game cutscene timing", "game speed and timers stay correct",
            "proper game speed at up to 60 fps", "no clipping, collision bugs, or animation issues",
            "correct engine timing", "frame rate independent; tested at normal speed", "correct game timing",
            "at normal game speed", "correct timing, video playback and restored jump launch height",
            "preventing game speed fluctuations based on frame rate"];
        let warning = ["requires", "use with", "may run at double speed", "above 60 fps", "softlock"];
        return (timing.iter().any(|evidence| details.contains(evidence))
            && !warning.iter().any(|evidence| details.contains(evidence))).then_some(0);
    }
    performance_priority(&name).map(|priority| priority + 1)
}

fn select_patch(document: &mut DocumentMut) -> bool {
    let Some(patches) = document.get_mut("patch").and_then(Item::as_array_of_tables_mut) else { return false };
    // Keep at most one setting per executable hash: options can write to the same addresses.
    let selected = patches.iter().enumerate().filter_map(|(index, patch)| {
        if patch.get("is_enabled")?.as_bool()? { return None; }
        Some((patch_priority(patch)?, index))
    }).min();
    if patches.iter().any(|patch| patch.get("is_enabled").and_then(Item::as_bool) == Some(true)) {
        return false;
    }
    let Some((_, index)) = selected else { return false };
    patches.get_mut(index).expect("index from patch table")["is_enabled"] = toml_edit::value(true);
    true
}

fn identity(document: &DocumentMut) -> Option<(u32, Vec<u64>)> {
    let title = document.get("title_id")?.as_str()?;
    let title = (title.len() == 8).then(|| u32::from_str_radix(title, 16).ok()).flatten()?;
    let parse_hash = |hash: &str| {
        (hash.len() == 16).then(|| u64::from_str_radix(hash, 16).ok()).flatten().filter(|hash| *hash != 0)
    };
    let hash = document.get("hash")?;
    let mut hashes = if let Some(hash) = hash.as_str() { vec![parse_hash(hash)?] }
        else { hash.as_array()?.iter().map(|value| parse_hash(value.as_str()?)).collect::<Option<Vec<_>>>()? };
    hashes.sort_unstable();
    hashes.dedup();
    (title != 0 && !hashes.is_empty()).then_some((title, hashes))
}

fn unpack(archive: File, version: &str, output: &Path) -> Result<usize, String> {
    let mut zip = zip::ZipArchive::new(archive).map_err(|_| INVALID)?;
    if zip.len() > 1024 { return Err(INVALID.into()); }
    let prefix = format!("game-patches-{version}/patches/");
    let mut occurrences = BTreeMap::new();
    let mut profiles = Vec::new();
    for index in 0..zip.len() {
        let entry = zip.by_index(index).map_err(|_| INVALID)?;
        let archive_name = entry.name().map_err(|_| INVALID)?;
        let Some(name) = archive_name.strip_prefix(&prefix)
            .filter(|name| name.ends_with(".patch.toml")) else { continue };
        if !entry.is_file() || entry.is_symlink() || name.contains(['/', '\\']) || !safe_member(Path::new(name))
            || entry.size() > 128 * 1024 { return Err(INVALID.into()); }
        let name = name.to_owned();
        let mut text = String::new();
        entry.take(128 * 1024 + 1).read_to_string(&mut text).map_err(|_| INVALID)?;
        let Ok(mut document) = text.parse::<DocumentMut>() else { continue };
        let Some((title, hashes)) = identity(&document) else { continue };
        if name.get(..8).and_then(|name| u32::from_str_radix(name, 16).ok()) != Some(title) { continue; }
        for &hash in &hashes { *occurrences.entry((title, hash)).or_insert(0_u32) += 1; }
        select_patch(&mut document);
        profiles.push((title, hashes, name, document));
    }
    fs::create_dir(output).map_err(|error| error.to_string())?;
    let mut count = 0;
    for (title, hashes, name, document) in profiles {
        if hashes.iter().any(|hash| occurrences.get(&(title, *hash)) != Some(&1)) { continue; }
        let mut file = OpenOptions::new().create_new(true).write(true).open(output.join(name))
            .map_err(|error| error.to_string())?;
        file.write_all(document.to_string().as_bytes()).map_err(|error| error.to_string())?;
        count += hashes.len();
    }
    Ok(count)
}

async fn prepare(root: &Path) -> Result<(), String> {
    let target = root.join("xenia");
    let binary = target.join("xenia_canary.exe");
    let patches = target.join("patches");
    if !can_seed(&patches) || !plain_path(root) || !plain_path(&target)
        || !crate::emulators::managed_emulator(&binary, "xenia", "xenia_canary.exe", ".aster-package") {
        return Ok(());
    }
    let pin = pin().ok_or(INVALID)?;
    let stage = Staging::create(root).map_err(|error| error.to_string())?;
    let source = DownloadSource { url: pin.url, bytes: pin.size, sha256: pin.sha256 };
    let archive_path = stage.0.join("catalog.zip");
    let archive = tokio::time::timeout(Duration::from_secs(8), download("xenia-patches", &source, &archive_path, None, |_, _| {}))
        .await.map_err(|_| super::DOWNLOAD_INTERRUPTED)??.ok_or(INVALID)?;
    tauri::async_runtime::spawn_blocking(move || {
        let output = stage.0.join("patches");
        let count = unpack(archive, pin.version, &output)?;
        if count == 0 { return Err(INVALID.into()); }
        if can_seed(&patches) {
            if patches.is_dir() { fs::remove_dir(&patches).map_err(|error| error.to_string())?; }
            fs::rename(output, patches).map_err(|error| error.to_string())?;
            crate::log::info(&format!("Xenia: installed performance patches for {count} game versions"));
        }
        Ok(())
    }).await.map_err(|error| error.to_string())?
}

fn can_seed(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        Ok(metadata) => metadata.is_dir() && plain_path(path)
            && fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none()),
    }
}

type PatchDocument = (std::path::PathBuf, String, DocumentMut);
const PATCH_READ: &str = "The game's improvements could not be read";
const PATCH_WRITE: &str = "The game's improvements could not be saved";

fn selected_document(root: &Path, binary: &Path, rom: &Path) -> Result<Option<PatchDocument>, &'static str> {
    let Some((title, hash)) = crate::xenia_game_improvements::identity(root, binary, rom) else { return Ok(None); };
    scan(root, title, Some(hash), &mut Default::default())
}

fn scan(root: &Path, title: u32, hash: Option<u64>, preview: &mut std::collections::BTreeSet<String>) -> Result<Option<PatchDocument>, &'static str> {
    let config = root.join("xenia-canary.config.toml");
    if !root.ancestors().all(plain_path)
        || (config.symlink_metadata().is_ok() && !plain_path(&config)) { return Err(PATCH_READ); }
    if let Some(text) = crate::emulator_bios::read_firmware_config(&config, PATCH_READ)? {
        let document = text.parse::<DocumentMut>().map_err(|_| PATCH_READ)?;
        let general = document.get("General").and_then(Item::as_table_like);
        if general.and_then(|table| table.get("apply_patches")).and_then(Item::as_bool) == Some(false) {
            return Ok(None);
        }
    }
    let folder = root.join("patches");
    if folder.symlink_metadata().is_ok() && !plain_path(&folder) { return Err(PATCH_READ); }
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(PATCH_READ),
    };
    let prefix = format!("{title:08X}");
    let mut matched = None;
    for entry in entries.take(4096) {
        let entry = entry.map_err(|_| PATCH_READ)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue; };
        if !name.ends_with(".patch.toml") || !name.get(..8).is_some_and(|id| id.eq_ignore_ascii_case(&prefix)) {
            continue;
        }
        let path = entry.path();
        if !entry.file_type().map_err(|_| PATCH_READ)?.is_file() || !plain_path(&path) { continue; }
        let mut text = String::new();
        File::open(&path).map_err(|_| PATCH_READ)?.take(128 * 1024 + 1).read_to_string(&mut text).map_err(|_| PATCH_READ)?;
        if text.len() > 128 * 1024 { continue; }
        let Ok(document) = text.parse::<DocumentMut>() else { continue; };
        let Some((id, hashes)) = identity(&document) else { continue; };
        if id != title { continue; }
        let Some(hash) = hash else {
            // Different updates can ship different executables. Only advertise names until
            // Xenia has recorded the running module, never expose a switch or a patch key.
            for patch in document.get("patch").and_then(Item::as_array_of_tables).into_iter().flatten() {
                if let Some(name) = patch_name(patch) {
                    preview.insert(name.to_owned());
                    if preview.len() >= 1024 { return Ok(None); }
                }
            }
            continue;
        };
        if !hashes.contains(&hash) { continue; }
        if matched.is_some() { return Ok(None); }
        matched = Some((path, text, document));
    }
    Ok(matched)
}

fn patch_name(patch: &Table) -> Option<&str> {
    let name = patch.get("name")?.as_str()?.trim();
    patch.get("is_enabled")?.as_bool()?;
    (!name.is_empty() && name.len() <= 240 && !name.chars().any(char::is_control)).then_some(name)
}

pub(crate) fn preview(root: &Path, binary: &Path, rom: &Path) -> Result<Vec<String>, &'static str> {
    if crate::xenia_game_improvements::identity(root, binary, rom).is_some() { return Ok(Vec::new()); }
    let Some(title) = crate::xenia_achievements::title_from_path(rom) else { return Ok(Vec::new()); };
    let mut names = std::collections::BTreeSet::new();
    scan(root, title, None, &mut names)?;
    Ok(names.into_iter().collect())
}

fn key(name: &str, index: usize) -> String {
    format!("xenia:{:x}", Sha1::digest(format!("{index}\0{name}").as_bytes()))
}

pub(crate) fn game_improvements(root: &Path, binary: &Path, rom: &Path) -> Result<Vec<(String, String, bool)>, &'static str> {
    let Some((_, _, document)) = selected_document(root, binary, rom)? else { return Ok(Vec::new()); };
    Ok(document.get("patch").and_then(Item::as_array_of_tables).into_iter().flatten().enumerate().filter_map(|(index, patch)| {
        let name = patch_name(patch)?;
        Some((key(name, index), name.to_owned(), patch.get("is_enabled")?.as_bool()?))
    }).collect())
}

pub(crate) fn toggle_game_improvement(root: &Path, binary: &Path, rom: &Path, id: &str, enabled: bool) -> Result<(), &'static str> {
    const MISSING: &str = "This improvement is unavailable for this version of the game";
    let (path, original, mut document) = selected_document(root, binary, rom)?.ok_or(MISSING)?;
    let patches = document.get_mut("patch").and_then(Item::as_array_of_tables_mut).ok_or(MISSING)?;
    let patch = patches.iter_mut().enumerate().find(|(index, patch)| patch.get("name").and_then(Item::as_str)
        .is_some_and(|name| key(name.trim(), *index) == id)).map(|(_, patch)| patch).ok_or(MISSING)?;
    let Some(value) = patch.get_mut("is_enabled") else { return Err(MISSING); };
    if value.as_bool().is_none() { return Err(MISSING); }
    *value = toml_edit::value(enabled);
    crate::emulators::emulation_textures::game_enhancements::write_game_config(&path, Some(&original), &document.to_string())
        .map_err(|_| PATCH_WRITE)
}

pub(super) async fn provision(root: &Path) {
    if let Err(error) = prepare(root).await {
        crate::log::warn(&format!("Xenia: automatic performance patches unavailable ({error})"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_groups_revisions_without_exposing_a_writable_document() {
        let root = std::env::temp_dir().join(format!("aster-xenia-preview-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let folder = root.join("patches");
        fs::create_dir(&folder).unwrap();
        for (i, title, name) in [(1, "12345678", "60 FPS"), (2, "12345678", "60 FPS"), (3, "87654321", "Other title")] {
            let text = format!(r#"title_id = "{title}"
hash = "0123456789ABCDE{i}"
[[patch]]
name = "{name}"
is_enabled = false
"#);
            fs::write(folder.join(format!("12345678_{i}.patch.toml")), text).unwrap();
        }
        let mut names = std::collections::BTreeSet::new();
        assert!(scan(&root, 0x12345678, None, &mut names).unwrap().is_none());
        assert_eq!(names.into_iter().collect::<Vec<_>>(), ["60 FPS"]);
        assert!(scan(&root, 0x12345678, Some(0x0123456789ABCDE1), &mut Default::default()).unwrap().is_some());
        assert!(scan(&root, 0x12345678, Some(0x0123456789ABCDE3), &mut Default::default()).unwrap().is_none());
        for i in 1..=3 { fs::remove_file(folder.join(format!("12345678_{i}.patch.toml"))).unwrap(); }
        fs::remove_dir(folder).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn only_a_single_compatible_performance_option_is_selected() {
        let mut document = r#"
title_id = "12345678"
hash = "0123456789ABCDEF"
[[patch]]
name = "Unlock FPS"
is_enabled = false
[[patch]]
name = "Disable Motion Blur"
is_enabled = false
[[patch]]
name = "Performance Patch, Option B: Optimized Settings (Smart Shadow Cuts)"
is_enabled = false
"#.parse::<DocumentMut>().unwrap();
        assert_eq!(identity(&document), Some((0x12345678, vec![0x0123456789abcdef])));
        assert!(select_patch(&mut document));
        let enabled: Vec<_> = document["patch"].as_array_of_tables().unwrap().iter()
            .map(|patch| patch["is_enabled"].as_bool().unwrap()).collect();
        assert_eq!(enabled, vec![false, false, true]);
        assert!(!select_patch(&mut document));
        assert!(identity(&"title_id = '12345678'\n".parse().unwrap()).is_none());
        assert!(pin().is_some());
    }

    #[test]
    fn sixty_fps_needs_positive_timing_evidence_and_wins_over_rendering() {
        let mut document = r#"
[[patch]]
name = "60 FPS"
desc = "Some video playback may run at double speed."
is_enabled = false
[[patch]]
name = "60 FPS"
desc = "Enables 60 FPS with correct engine timing."
is_enabled = false
[[patch]]
name = "Disable Motion Blur"
is_enabled = false
"#.parse::<DocumentMut>().unwrap();
        assert!(select_patch(&mut document));
        let enabled: Vec<_> = document["patch"].as_array_of_tables().unwrap().iter()
            .map(|patch| patch["is_enabled"].as_bool().unwrap()).collect();
        assert_eq!(enabled, vec![false, true, false]);
    }
}
