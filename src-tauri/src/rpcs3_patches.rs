//! RPCS3 game patches, kept current and switched on automatically. Aster downloads RPCS3's official
//! patch list (the same one «Download latest patches» fetches) and, before each launch, enables in
//! patch_config.yml the patches that let the global resolution scale work on every game: those that
//! turn off dynamic resolution, put sub-HD games at 1280×720 and turn off the console's MLAA (which
//! runs on the native-resolution image and breaks upscaling). Patches change only the game they were
//! written for: RPCS3 applies them by the hash of that game's executable. A patch the player has
//! already listed in RPCS3's patch manager, enabled or not, is left as the player set it.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::io::Read;
use std::sync::Mutex;
use sha1::{Digest, Sha1};
use std::time::{Duration, SystemTime};

const URL: &str = "https://rpcs3.net/compatibility?patch&api=v1&v=1.2";
const REFRESH: Duration = Duration::from_secs(3 * 24 * 3600);
const MAX_LIST: usize = 32 << 20;
const GAME_PATCH_ERROR: &str = "The game's improvements could not be saved";
static PATCH_WRITE: Mutex<()> = Mutex::new(());

/// Patch names that make the resolution scale work: exact names as the patch list writes them.
fn wanted(name: &str) -> bool {
    matches!(name, "Disable Dynamic Resolution Scaling" | "1280x720 Resolution" | "Always 1280x720 Resolution")
        || name.starts_with("Disable MLAA") || name.starts_with("Disable in-built MLAA")
}

fn patch_list(root: &Path) -> PathBuf { root.join("portable/patches/patch.yml") }
fn patch_config(root: &Path) -> PathBuf { root.join("portable/config/patch_config.yml") }

fn unquote(text: &str) -> String {
    let text = text.trim();
    if text.len() >= 2 && ((text.starts_with('"') && text.ends_with('"')) || (text.starts_with('\'') && text.ends_with('\''))) {
        let inner = &text[1..text.len() - 1];
        if text.starts_with('"') { inner.replace("\\\"", "\"").replace("\\\\", "\\") } else { inner.replace("''", "'") }
    } else { text.to_owned() }
}

fn quote(text: &str) -> String { format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")) }

fn indent(line: &str) -> usize { line.len() - line.trim_start_matches(' ').len() }

/// The key of a "key:" line at the given indentation (no value after the colon).
fn key_at(line: &str, depth: usize) -> Option<String> {
    if indent(line) != depth { return None; }
    let body = line.trim_end();
    let body = body.split(" #").next().unwrap_or(body).trim_end();
    body.strip_suffix(':').map(unquote).filter(|key| !key.is_empty())
}

/// hash → patch name → title → serial → versions, for the wanted patches of the list.
type Entries = BTreeMap<String, BTreeMap<String, BTreeMap<String, BTreeMap<String, Vec<String>>>>>;

fn versions(list: &str) -> Vec<String> {
    let list = list.trim();
    let Some(inner) = list.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) else { return Vec::new() };
    inner.split(',').map(unquote).filter(|item| !item.is_empty()).collect()
}

type Games = BTreeMap<String, BTreeMap<String, Vec<String>>>;

/// A "SERIAL: [ versions ]" line.
fn serial_line(line: &str) -> Option<(String, Vec<String>)> {
    let (serial, list) = line.trim().split_once(':')?;
    let found = versions(list);
    (!found.is_empty()).then(|| (unquote(serial), found))
}

/// Game lists the patch list defines once and reuses ("Games: *gow3_103_title"): an anchored key
/// ("name: &name", at any indentation) whose deeper lines are titles and their serial lines.
fn game_anchors(lines: &[&str]) -> BTreeMap<String, Games> {
    let mut anchors = BTreeMap::new();
    for (at, line) in lines.iter().enumerate() {
        let Some((_, value)) = line.split_once(':') else { continue };
        let Some(anchor) = value.trim().strip_prefix('&').filter(|name| !name.is_empty() && !name.contains(' ')) else { continue };
        let depth = indent(line);
        let (mut games, mut title) = (Games::new(), None::<String>);
        for inner in &lines[at + 1..] {
            if inner.trim().is_empty() || inner.trim_start().starts_with('#') { continue; }
            if indent(inner) <= depth { break; }
            if let Some(key) = key_at(inner, indent(inner)) { title = Some(key); continue; }
            if let (Some(title), Some((serial, found))) = (title.as_ref(), serial_line(inner)) {
                games.entry(title.clone()).or_default().insert(serial, found);
            }
        }
        if !games.is_empty() { anchors.insert(anchor.to_owned(), games); }
    }
    anchors
}

pub(crate) fn wanted_entries(list: &str) -> Entries {
    catalog_entries(list, wanted)
}

fn catalog_entries(list: &str, include: impl Fn(&str) -> bool) -> Entries {
    let lines: Vec<&str> = list.lines().collect();
    let anchors = game_anchors(&lines);
    let mut entries = Entries::new();
    let (mut hash, mut name, mut title) = (None::<String>, None::<String>, None::<String>);
    let mut in_games = false;
    for line in &lines {
        if line.trim().is_empty() || line.trim_start().starts_with('#') { continue; }
        let depth = indent(line);
        if depth == 0 {
            hash = key_at(line, 0).filter(|key| key.starts_with("PPU-") || key.starts_with("SPU-"));
            name = None;
            continue;
        }
        let Some(current) = hash.as_ref() else { continue };
        match depth {
            2 => { name = key_at(line, 2).filter(|name| include(name)); in_games = false; }
            4 if name.is_some() => {
                in_games = false;
                let Some(value) = line.trim().strip_prefix("Games:").map(str::trim) else { continue };
                if let Some(games) = value.strip_prefix('*').and_then(|anchor| anchors.get(anchor)) {
                    let target = entries.entry(current.clone()).or_default().entry(name.clone().unwrap_or_default()).or_default();
                    for (title, serials) in games { target.entry(title.clone()).or_default().extend(serials.clone()); }
                } else {
                    in_games = value.is_empty() || value.starts_with('&');
                }
            }
            6 if name.is_some() && in_games => { title = key_at(line, 6); }
            8 if name.is_some() && in_games => {
                let (Some(name), Some(title)) = (name.as_ref(), title.as_ref()) else { continue };
                let Some((serial, found)) = serial_line(line) else { continue };
                entries.entry(current.clone()).or_default().entry(name.clone()).or_default()
                    .entry(title.clone()).or_default().insert(serial, found);
            }
            _ => {}
        }
    }
    entries
}

/// Every (hash, patch name) the player's patch_config.yml already mentions.
fn configured(config: &str) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    let mut hash = None;
    for line in config.lines() {
        if let Some(key) = key_at(line, 0) { hash = Some(key); continue; }
        if let (Some(hash), Some(name)) = (hash.as_ref(), key_at(line, 2)) { found.insert((hash.clone(), name)); }
    }
    found
}

fn block(name: &str, titles: &BTreeMap<String, BTreeMap<String, Vec<String>>>) -> String {
    let mut text = format!("  {}:\n", quote(name));
    for (title, serials) in titles {
        text += &format!("    {}:\n", quote(title));
        for (serial, versions) in serials {
            text += &format!("      {}:\n", quote(serial));
            for version in versions {
                text += &format!("        {}:\n          Enabled: true\n", quote(version));
            }
        }
    }
    text
}

/// The patch configuration with the wanted patches added; None when nothing is missing.
pub(crate) fn merged(config: &str, entries: &Entries) -> Option<String> {
    let known = configured(config);
    let mut lines: Vec<String> = config.lines().map(str::to_owned).collect();
    let mut changed = false;
    for (hash, patches) in entries {
        let missing: String = patches.iter().filter(|(name, _)| !known.contains(&(hash.clone(), (*name).clone())))
            .map(|(name, titles)| block(name, titles)).collect();
        if missing.is_empty() { continue; }
        changed = true;
        let inner: Vec<String> = missing.lines().map(str::to_owned).collect();
        match lines.iter().position(|line| key_at(line, 0).as_deref() == Some(hash.as_str())) {
            Some(at) => { lines.splice(at + 1..at + 1, inner); }
            None => {
                if lines.last().is_some_and(|line| line.trim() == "{}") { lines.pop(); }
                lines.push(format!("{}:", quote(hash)));
                lines.extend(inner);
            }
        }
    }
    changed.then(|| lines.join("\n") + "\n")
}

/// Enables the wanted patches in patch_config.yml from the patch list already on disk.
pub(crate) fn enable(root: &Path) -> Result<String, &'static str> {
    const ERROR: &str = "Could not apply the PlayStation 3 patches";
    let _guard = PATCH_WRITE.lock().map_err(|_| ERROR)?;
    let Ok(list) = fs::read_to_string(patch_list(root)) else { return Ok("no patch list yet".into()) };
    let entries = wanted_entries(&list);
    let file = patch_config(root);
    if !crate::emulators::rom_discovery::plain_path(&root.join("portable/config")) { return Err(ERROR); }
    let current = match fs::symlink_metadata(&file) {
        Ok(meta) if meta.is_file() => fs::read_to_string(&file).map_err(|_| ERROR)?,
        Ok(_) => return Err(ERROR),
        Err(_) => String::new(),
    };
    let count: usize = entries.values().map(BTreeMap::len).sum();
    match merged(&current, &entries) {
        Some(text) => {
            if !current.is_empty() {
                let backup = file.with_extension("yml.aster-original");
                if !backup.exists() { let _ = fs::copy(&file, backup); }
            }
            fs::write(&file, text).map_err(|_| ERROR)?;
            Ok(format!("{count} resolution patches available; missing ones enabled"))
        }
        None => Ok(format!("{count} resolution patches available; already set")),
    }
}

type PatchEntry = [String; 5];
type GameChoices = BTreeMap<String, Vec<PatchEntry>>;

fn game_choices(list: &str, serial: &str, version: Option<&str>) -> GameChoices {
    let mut choices = GameChoices::new();
    for (hash, patches) in catalog_entries(list, |_| true) {
        for (name, titles) in patches {
            for (title, serials) in titles {
                let Some(versions) = serials.get(serial) else { continue; };
                for applies in versions.iter().filter(|candidate| *candidate == "All" || Some(candidate.as_str()) == version) {
                    choices.entry(name.clone()).or_default().push([
                        hash.clone(), name.clone(), title.clone(), serial.to_owned(), applies.clone(),
                    ]);
                }
            }
        }
    }
    choices
}

fn child_block(lines: &[String], name: &str, depth: usize, range: std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
    let line = range.clone().find(|&index| key_at(&lines[index], depth).as_deref() == Some(name))?;
    let start = line + 1;
    let end = (start..range.end).find(|&pos| {
        let value = lines[pos].trim();
        !value.is_empty() && !value.starts_with('#') && indent(&lines[pos]) <= depth
    }).unwrap_or(range.end);
    Some(start..end)
}

fn choice_enabled(lines: &[String], path: &PatchEntry) -> bool {
    let Some(block) = path.iter().enumerate().try_fold(0..lines.len(), |range, (depth, key)| {
        child_block(lines, key, depth * 2, range)
    }) else { return false; };
    lines[block].iter().any(|line| indent(line) == 10 && line.trim() == "Enabled: true")
}

fn put_choice(lines: &mut Vec<String>, path: &PatchEntry, enabled: bool) -> Result<(), &'static str> {
    let mut scope = 0..lines.len();
    for (depth, name) in path.iter().enumerate() {
        let depth = depth * 2;
        if let Some(inner) = child_block(lines, name, depth, scope.clone()) {
            scope = inner;
        } else {
            // A flow mapping is legal YAML but our writer only modifies native block mappings.
            if lines[scope.clone()].iter().any(|line| indent(line) == depth && line.trim_start()
                .split_once(": ").is_some_and(|(key, _)| unquote(key) == *name)) {
                return Err(GAME_PATCH_ERROR);
            }
            let at = scope.end;
            lines.insert(at, format!("{}{}:", " ".repeat(depth), quote(name)));
            scope = at + 1..at + 1;
        }
    }
    let value = format!("          Enabled: {enabled}");
    if let Some(index) = scope.clone().find(|&index| indent(&lines[index]) == 10 && lines[index].trim_start().starts_with("Enabled:")) {
        lines[index] = value;
    } else {
        lines.insert(scope.end, value);
    }
    Ok(())
}

fn key(serial: &str, name: &str) -> String {
    format!("rpcs3:{:x}", Sha1::digest(format!("{serial}\0{name}").as_bytes()))
}

fn safe_text(path: &Path, max: usize) -> Result<Option<String>, &'static str> {
    if !path.ancestors().all(crate::emulators::rom_discovery::plain_path) { return Err(GAME_PATCH_ERROR); }
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(GAME_PATCH_ERROR),
    };
    let mut text = String::new();
    file.take(max as u64 + 1).read_to_string(&mut text).map_err(|_| GAME_PATCH_ERROR)?;
    (text.len() <= max).then_some(Some(text)).ok_or(GAME_PATCH_ERROR)
}

fn choices_for_game(root: &Path, rom: &Path) -> Result<(String, GameChoices), &'static str> {
    let Some((serial, version)) = crate::rpcs3_database::patch_identity(root, rom) else {
        return Ok((String::new(), GameChoices::new()));
    };
    let Some(list) = safe_text(&patch_list(root), MAX_LIST)? else { return Ok((serial, GameChoices::new())); };
    let choices = game_choices(&list, &serial, version.as_deref());
    Ok((serial, choices))
}

pub(crate) fn game_improvements(root: &Path, rom: &Path) -> Result<Vec<(String, String, bool)>, &'static str> {
    let (serial, choices) = choices_for_game(root, rom)?;
    if choices.is_empty() { return Ok(Vec::new()); }
    let config = safe_text(&patch_config(root), 1 << 20)?.unwrap_or_default();
    let lines = config.lines().map(str::to_owned).collect::<Vec<_>>();
    Ok(choices.into_iter().map(|(name, paths)| {
        let enabled = paths.iter().all(|path| choice_enabled(&lines, path));
        (key(&serial, &name), name, enabled)
    }).collect())
}

pub(crate) fn toggle_game_improvement(root: &Path, rom: &Path, id: &str, enabled: bool) -> Result<(), &'static str> {
    let _guard = PATCH_WRITE.lock().map_err(|_| GAME_PATCH_ERROR)?;
    let (serial, choices) = choices_for_game(root, rom)?;
    let paths = choices.into_iter().find(|(name, _)| key(&serial, name) == id)
        .map(|(_, paths)| paths).ok_or("This improvement is unavailable for this version of the game")?;
    let path = patch_config(root);
    let original = safe_text(&path, 1 << 20)?;
    let text = original.as_deref().unwrap_or_default();
    let mut lines = if text.trim() == "{}" { Vec::new() } else { text.lines().map(str::to_owned).collect() };
    for entry in &paths { put_choice(&mut lines, entry, enabled)?; }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let next = lines.join(newline) + newline;
    if next.len() > (1 << 20) { return Err(GAME_PATCH_ERROR); }
    crate::emulators::emulation_textures::game_enhancements::write_game_config(&path, original.as_deref(), &next)
        .map_err(|_| GAME_PATCH_ERROR)
}

#[cfg(test)]
#[test]
fn game_patch_selection_preserves_other_titles_and_versions() {
    let list = "PPU-1234:\n  Widescreen:\n    Games:\n      One:\n        BLES00001: [01.00, 02.00]\n      Two:\n        BLES00002: [01.00]\n";
    let choices = game_choices(list, "BLES00001", Some("02.00"));
    let paths = &choices["Widescreen"];
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0][4], "02.00");
    let original = "PPU-1234:\n  Widescreen:\n    Two:\n      BLES00002:\n        '01.00':\n          Enabled: true\n";
    let mut lines = original.lines().map(str::to_owned).collect::<Vec<_>>();
    put_choice(&mut lines, &paths[0], true).unwrap();
    assert!(choice_enabled(&lines, &paths[0]));
    put_choice(&mut lines, &paths[0], false).unwrap();
    assert!(!choice_enabled(&lines, &paths[0]));
    assert!(lines.join("\n").starts_with(original));
}

fn stale(root: &Path) -> bool {
    fs::metadata(patch_list(root)).and_then(|meta| meta.modified()).ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .map_or(true, |age| age > REFRESH)
}

/// A first visit should list patches without starting the game. Existing profiles are
/// read offline. Regular refresh still happens in the background at launch.
pub(crate) async fn prepare(root: &Path, rom: &Path) {
    if patch_list(root).exists() { return; }
    let (base, game) = (root.to_owned(), rom.to_owned());
    let identified = tauri::async_runtime::spawn_blocking(move ||
        crate::rpcs3_database::patch_identity(&base, &game).is_some()
    ).await;
    if matches!(identified, Ok(true)) {
        if let Err(error) = refresh_list(root.to_owned(), true).await {
            crate::log::warn(&format!("RPCS3: initial patch list unavailable ({error})"));
        }
    }
}

/// Downloads the official patch list when it is missing or older than three days. RPCS3 checks the
/// same SHA-256 the service sends; a list that fails it is not written.
pub(crate) async fn refresh(root: PathBuf) -> Result<bool, String> {
    refresh_list(root, false).await
}

async fn refresh_list(root: PathBuf, initial: bool) -> Result<bool, String> {
    use sha2::Digest;
    static REFRESH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = REFRESH_LOCK.lock().await;
    let path = patch_list(&root);
    if !stale(&root) || (initial && path.exists()) { return Ok(false); }
    let directory = root.join("portable/patches");
    if !root.join("portable").ancestors().all(crate::emulators::rom_discovery::plain_path)
        || (directory.symlink_metadata().is_ok() && !crate::emulators::rom_discovery::plain_path(&directory)) {
        return Err("patch folder not usable".into());
    }
    let client = reqwest::Client::builder().user_agent("Aster/0.1 (game launcher)")
        .timeout(Duration::from_secs(if initial { 12 } else { 60 })).build().map_err(|error| error.to_string())?;
    let mut response = client.get(URL).send().await.and_then(reqwest::Response::error_for_status)
        .map_err(|error| error.to_string())?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if body.len() + chunk.len() > MAX_LIST { return Err("patch list too large".into()); }
        body.extend_from_slice(&chunk);
    }
    let value: serde_json::Value = serde_json::from_slice(&body).map_err(|error| error.to_string())?;
    if value.get("return_code").and_then(serde_json::Value::as_i64) != Some(0) { return Err("patch service refused".into()); }
    let patch = value.get("patch").and_then(serde_json::Value::as_str).ok_or("patch list missing")?;
    let expected = value.get("sha256").and_then(serde_json::Value::as_str).unwrap_or_default().to_ascii_lowercase();
    let actual: String = sha2::Sha256::digest(patch.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
    if actual != expected || !patch.starts_with("Version:") { return Err("patch list checksum mismatch".into()); }
    if !directory.exists() { fs::create_dir_all(&directory).map_err(|error| error.to_string())?; }
    if !crate::emulators::rom_discovery::plain_path(&directory) { return Err("patch folder not usable".into()); }
    use std::io::Write;
    let temporary = directory.join(format!("patch.yml.{}.tmp", std::process::id()));
    let mut out = fs::File::create_new(&temporary).map_err(|error| error.to_string())?;
    let written = out.write_all(patch.as_bytes());
    drop(out);
    if initial && path.exists() {
        let _ = fs::remove_file(temporary);
        return Ok(false);
    }
    if let Err(error) = written.and_then(|_| fs::rename(&temporary, path)) {
        let _ = fs::remove_file(temporary);
        return Err(error.to_string());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "Version: 1.2\n\nAnchors:\n  X: &X\n    - [ be32, 0x1, 0x2 ]\n\nPPU-aaaa:\n  \"Disable MLAA\":\n    Games:\n      \"Some Game\":\n        BLES00001: [ \"01.00\", \"01.01\" ]\n    Author: \"me\"\n    Patch Version: 1.0\n    Patch:\n      - [ be32, 0x1, 0x2 ]\n  \"Infinite Health\":\n    Games:\n      \"Some Game\":\n        BLES00001: [ \"01.00\" ]\n\nPPU-bbbb:\n  \"Disable Dynamic Resolution Scaling\":\n    Games:\n      \"Other: The Game\":\n        BLUS00002: [ All ]\n";

    #[test]
    fn only_resolution_patches_are_picked() {
        let entries = wanted_entries(LIST);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries["PPU-aaaa"].keys().collect::<Vec<_>>(), ["Disable MLAA"]);
        assert_eq!(entries["PPU-aaaa"]["Disable MLAA"]["Some Game"]["BLES00001"], ["01.00", "01.01"]);
        assert_eq!(entries["PPU-bbbb"]["Disable Dynamic Resolution Scaling"]["Other: The Game"]["BLUS00002"], ["All"]);
    }

    #[test]
    fn anchored_game_lists_are_followed() {
        let list = "Anchors:\n  gow3: &gow3\n    \"God of War III\":\n      BCES00510: [ 01.03 ]\n\nPPU-cccc:\n  \"Disable MLAA\":\n    Games: *gow3\n    Patch Version: 3.0\n";
        assert_eq!(wanted_entries(list)["PPU-cccc"]["Disable MLAA"]["God of War III"]["BCES00510"], ["01.03"]);
    }

    #[test]
    fn player_choices_stay_and_missing_patches_are_added() {
        let entries = wanted_entries(LIST);
        let config = "PPU-aaaa:\n  Disable MLAA:\n    Some Game:\n      BLES00001:\n        01.00:\n          Enabled: false\n  Unlock FPS:\n    Some Game:\n      BLES00001:\n        01.00:\n          Enabled: true\n";
        let merged = merged(config, &entries).unwrap();
        assert!(merged.starts_with(config.trim_end()));
        assert!(merged.contains("\"PPU-bbbb\":\n  \"Disable Dynamic Resolution Scaling\":\n    \"Other: The Game\":\n      \"BLUS00002\":\n        \"All\":\n          Enabled: true"));
        assert_eq!(super::merged(&merged, &entries), None);
        assert!(super::merged("{}\n", &entries).unwrap().starts_with("\"PPU-aaaa\":"));
    }
}
