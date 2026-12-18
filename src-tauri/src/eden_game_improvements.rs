//! Eden identifies the active program after resolving updates. Use the main NSO's build ID
//! from a managed run, and let Eden enforce it again when it loads the selected code.
use crate::emulator_bios::{read_firmware_config, write_emulator_config};
use crate::emulators::{emulator_ini, rom_discovery::plain_path, VideoCleanup};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const UNAVAILABLE: &str = "This improvement is unavailable for this version of the game";
const WRITE: &str = "The game's improvements could not be saved";
const MAX_CATALOG: usize = 1_048_576;
const MAX_LOG: u64 = 512 * 1024;
const CATALOG_TTL: Duration = Duration::from_secs(86_400);

pub(crate) static LAUNCH: std::sync::Mutex<()> = std::sync::Mutex::new(());
static GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, PartialEq, Eq, Clone)]
struct Identity {
    title: String,
    build: String,
}

fn safe(path: &Path) -> bool {
    path.ancestors().all(|part| match fs::symlink_metadata(part) {
        Ok(_) => plain_path(part),
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    })
}

fn hex_id(value: &str) -> Option<String> {
    (value.len() == 16 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        && value != "0000000000000000").then(|| value.to_ascii_uppercase())
}

pub(crate) fn direct_launch(args: &[String], rom: &Path) -> bool {
    let mut args = args.iter().map(String::as_str);
    let mut found = false;
    while let Some(argument) = args.next() {
        match argument {
            "-f" | "--fullscreen" => continue,
            "-g" | "--game" => {
                if found || !args.next().is_some_and(|path| Path::new(path) == rom) { return false; }
            }
            path => {
                if found || Path::new(path) != rom { return false; }
            }
        }
        found = true;
    }
    found
}

fn stamp(binary: &Path, rom: &Path) -> Option<PathBuf> {
    if !matches!(rom.extension()?.to_str()?.to_ascii_lowercase().as_str(), "nsp" | "nsz" | "xci" | "xcz") {
        return None;
    }
    let mut hash = Sha1::new();
    for path in [binary, rom] {
        if !safe(path) { return None; }
        let canonical = path.canonicalize().ok()?;
        let meta = canonical.metadata().ok()?;
        if !meta.is_file() { return None; }
        let time = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        hash.update(canonical.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(meta.len().to_le_bytes());
        hash.update(time.as_nanos().to_le_bytes());
    }
    let path = binary.parent()?.join("user/.aster-cheats").join(format!("rom-{:x}.txt", hash.finalize()));
    safe(&path).then_some(path)
}

fn identity(path: &Path) -> Option<Identity> {
    if !safe(path) || path.metadata().ok()?.len() > 35 { return None; }
    let text = fs::read_to_string(path).ok()?;
    let (title, build) = text.trim().split_once(' ')?;
    Some(Identity { title: hex_id(title)?, build: hex_id(build)? })
}

fn parse_run(log: impl BufRead) -> Option<Identity> {
    let mut booted = false;
    let mut title = None;
    let mut build = None;
    let mut started = false;
    let mut confirmed = false;
    for line in log.lines() {
        let line = line.ok()?;
        if line.ends_with(":BootGame: Eden starting...") {
            if booted { return None; }
            booted = true;
        }
        if !booted { continue; }
        if let Some((_, id)) = line.split_once(":PatchExeFS: Patching ExeFS for title_id=") {
            let id = hex_id(id.trim())?;
            if title.as_ref().is_some_and(|previous| *previous != id) { return None; }
            title = Some(id);
        }
        if let Some((_, id)) = line.split_once(":HasNSOPatch: Querying NSO patch existence for build_id=") {
            if let Some((id, "main")) = id.trim().split_once(", name=") {
                let id = hex_id(id.get(..16)?)?;
                if title.is_none() || build.as_ref().is_some_and(|previous| *previous != id) { return None; }
                build = Some(id);
            }
        }
        if let Some((_, id)) = line.split_once(":LoadOverrides: Applied game settings for title ID ") {
            let id = hex_id(id.split_ascii_whitespace().next()?)?;
            if title.as_ref() != Some(&id) { return None; }
            started = true;
        }
        if let Some((_, id)) = line.split_once(":BootGame: Booting game: ") {
            let id = hex_id(id.split_ascii_whitespace().next()?)?;
            if !started || title.as_ref() != Some(&id) { return None; }
            confirmed = true;
        }
    }
    if !confirmed { return None; }
    Some(Identity { title: title?, build: build? })
}

pub(crate) fn prepare(binary: &Path, rom: &Path, args: &[String]) -> Option<VideoCleanup> {
    // Called with LAUNCH held until process creation. Any new Eden launch invalidates an
    // observer from a previous one before Eden rotates its shared log.
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    if !direct_launch(args, rom) || !crate::emulators::managed_binary_running(binary).is_ok_and(|running| !running) {
        return None;
    }
    let path = stamp(binary, rom)?;
    let log = binary.parent()?.join("user/log/eden_log.txt");
    let previous = fs::metadata(&log).and_then(|meta| meta.modified()).ok();
    let start = SystemTime::now();
    let binary = binary.to_owned();
    Some(Box::new(move || {
        let Ok(_guard) = LAUNCH.lock() else { return };
        if GENERATION.load(Ordering::Relaxed) != generation
            || !crate::emulators::managed_binary_running(&binary).is_ok_and(|running| !running) { return; }
        if !safe(&log) || !safe(&path) { return; }
        let Ok(modified) = log.metadata().and_then(|meta| meta.modified()) else { return };
        if modified < start || Some(modified) == previous { return; }
        let Ok(file) = fs::File::open(log) else { return };
        let Some(id) = parse_run(BufReader::new(file.take(MAX_LOG))) else {
            crate::log::info("Eden: launch log did not identify one active Switch build");
            return;
        };
        if path.parent().is_some_and(|parent| fs::create_dir_all(parent).is_ok()) {
            if let Ok(original) = read_firmware_config(&path, WRITE) {
                let next = format!("{} {}\n", id.title, id.build);
                if write_emulator_config(&path, original.as_deref(), &next, WRITE).is_ok() {
                    crate::log::info(&format!("Eden: verified cheat identity title={} build={}", id.title, id.build));
                }
            }
        }
    }))
}

struct Code {
    key: String,
    name: String,
    text: String,
}

fn code(id: &Identity, label: &str, body: &str) -> Option<Code> {
    let name = label.strip_prefix('[')?.strip_suffix(']')?.trim();
    if name.is_empty() || name.len() > 240 || name.to_ascii_lowercase().starts_with("cheats by:")
        || name.chars().any(|ch| ch.is_control() || matches!(ch, '[' | ']')) {
        return None;
    }
    let mut text = format!("[{name}]\n");
    let body = body.trim_start();
    let body = body.split_once('\n').filter(|(header, _)| header.trim() == label).map_or(body, |(_, rest)| rest);
    for line in body.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let words: Vec<_> = line.split_ascii_whitespace().collect();
        if words.len() > 16 || !words.iter().all(|word| word.len() == 8 && word.bytes().all(|byte| byte.is_ascii_hexdigit())) {
            return None;
        }
        text.push_str(&words.join(" "));
        text.push('\n');
        if text.len() > 65_536 { return None; }
    }
    if text.lines().count() < 2 { return None; }
    let hash = Sha1::digest(format!("{}\n{}\n{text}", id.title, id.build));
    Some(Code { key: format!("eden:{hash:x}"), name: name.into(), text })
}

fn codes(source: &str, id: &Identity) -> Vec<Code> {
    let Ok(data) = serde_json::from_str::<Value>(source) else { return Vec::new() };
    let Some(rows) = data.get(&id.build).and_then(Value::as_object) else { return Vec::new() };
    rows.iter().filter_map(|(label, value)| code(id, label, value.as_str()?)).take(256).collect()
}

struct Mods {
    root: PathBuf,
    disabled: HashSet<String>,
}

fn mods(binary: &Path, id: &Identity) -> Option<Mods> {
    let user = binary.parent()?.join("user");
    let config = user.join("config/qt-config.ini");
    let load = user.join("load");
    if !safe(&config) || !safe(&load) { return None; }
    let settings = read_firmware_config(&config, UNAVAILABLE).ok()??;
    if let Some(folder) = emulator_ini::value(&settings, "Data%20Storage", "load_directory").filter(|value| !value.is_empty()) {
        if Path::new(folder).canonicalize().ok()? != load.canonicalize().ok()? { return None; }
    }
    let title = u64::from_str_radix(&id.title, 16).ok()?.to_string();
    let mut disabled = HashSet::new();
    let limit = |size: Option<&str>| size.and_then(|size| size.parse::<usize>().ok()).unwrap_or_default().min(1024);
    let entry = |key: &str| emulator_ini::value(&settings, "DisabledAddOns", key);
    for index in 1..=limit(entry("size")) {
        if entry(&format!("{index}\\title_id")) == Some(title.as_str()) {
            for item in 1..=limit(entry(&format!("{index}\\disabled\\size"))) {
                if let Some(name) = entry(&format!("{index}\\disabled\\{item}\\d")) { disabled.insert(name.to_owned()); }
            }
            break;
        }
    }
    Some(Mods { root: load, disabled })
}

fn folder_name(code: &Code) -> String {
    format!("Aster-{}", code.key.trim_start_matches("eden:"))
}

fn code_path(load: &Path, id: &Identity, code: &Code) -> PathBuf {
    load.join(&id.title).join(folder_name(code)).join("cheats").join(format!("{}.txt", id.build))
}

fn available_codes(load: &Path, id: &Identity, source: &str) -> Vec<Code> {
    let mut choices: BTreeMap<_, _> = codes(source, id).into_iter().map(|code| (code.key.clone(), code)).collect();
    let title_dir = load.join(&id.title);
    // Keep an installed choice visible when its catalog entry has changed or is offline.
    if safe(&title_dir) {
        if let Ok(folders) = fs::read_dir(&title_dir) {
            for folder in folders.take(1024).flatten() {
                let name = folder.file_name();
                let Some(hash) = name.to_str().and_then(|name| name.strip_prefix("Aster-")) else { continue };
                if hash.len() != 40 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) { continue; }
                let path = folder.path().join("cheats").join(format!("{}.txt", id.build));
                if !safe(&path) || !path.metadata().is_ok_and(|meta| meta.is_file() && meta.len() <= 65_536) { continue; }
                let Ok(text) = fs::read_to_string(path) else { continue };
                let Some(installed) = text.split_once('\n').and_then(|(label, body)| code(id, label, body)) else { continue };
                if installed.text == text && installed.key.strip_prefix("eden:") == Some(hash) {
                    choices.entry(installed.key.clone()).or_insert(installed);
                }
            }
        }
    }
    let mut choices: Vec<_> = choices.into_values().collect();
    choices.sort_by(|first, second| first.name.cmp(&second.name));
    choices
}

async fn download(title: &str) -> Option<String> {
    // The catalog has one small JSON document per title, with each build ID as its own key.
    let url = format!("https://raw.githubusercontent.com/HamletDuFromage/switch-cheats-db/master/cheats/{title}.json");
    let mut response = crate::art::client().get(url).timeout(Duration::from_secs(4)).send().await.ok()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND { return Some("{}".into()); }
    if !response.status().is_success() || response.content_length().is_some_and(|size| size > MAX_CATALOG as u64) {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > MAX_CATALOG { return None; }
        bytes.extend_from_slice(&chunk);
    }
    let source = String::from_utf8(bytes).ok()?;
    serde_json::from_str::<Value>(&source).ok()?.is_object().then_some(source)
}

fn catalog_path(stamp: &Path, id: &Identity) -> Option<PathBuf> {
    let path = stamp.with_file_name(format!("catalog-{}.json", id.title));
    safe(&path).then_some(path)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EdenImprovementStatus {
    NeedsLaunch,
    CatalogUnavailable,
}

pub(crate) async fn rows(binary: &Path, rom: &Path) -> Result<Vec<(String, String, bool)>, EdenImprovementStatus> {
    let Some(stamp) = stamp(binary, rom) else { return Ok(Vec::new()) };
    let id = identity(&stamp).ok_or(EdenImprovementStatus::NeedsLaunch)?;
    let Some(mods) = mods(binary, &id) else { return Ok(Vec::new()) };
    let Some(path) = catalog_path(&stamp, &id) else { return Ok(Vec::new()) };
    let original = read_firmware_config(&path, UNAVAILABLE).ok().flatten();
    let fresh = original.is_some() && path.metadata().and_then(|meta| meta.modified()).ok()
        .and_then(|time| time.elapsed().ok()).is_some_and(|elapsed| elapsed < CATALOG_TTL);
    let source = if fresh { original } else if let Some(data) = download(&id.title).await {
        if !safe(&path) { return Ok(Vec::new()); }
        if original.as_ref() == Some(&data) {
            let _ = fs::File::options().write(true).open(&path).and_then(|file| file.set_modified(SystemTime::now()));
            original
        } else if write_emulator_config(&path, original.as_deref(), &data, WRITE).is_ok() { Some(data) }
        else { original }
    } else { original };
    if self::stamp(binary, rom).as_ref() != Some(&stamp) || identity(&stamp).as_ref() != Some(&id) {
        return Err(EdenImprovementStatus::NeedsLaunch);
    }
    let codes = available_codes(&mods.root, &id, source.as_deref().unwrap_or_default());
    if codes.is_empty() && source.is_none() { return Err(EdenImprovementStatus::CatalogUnavailable); }
    Ok(codes.into_iter().map(|code| {
        let path = code_path(&mods.root, &id, &code);
        let enabled = !mods.disabled.contains(&folder_name(&code)) && safe(&path)
            && read_firmware_config(&path, UNAVAILABLE).ok().flatten().as_deref() == Some(&code.text);
        (code.key, code.name, enabled)
    }).collect())
}

pub(crate) fn toggle(binary: &Path, rom: &Path, key: &str, enabled: bool) -> Result<(), &'static str> {
    let stamp = stamp(binary, rom).ok_or(UNAVAILABLE)?;
    let id = identity(&stamp).ok_or(UNAVAILABLE)?;
    let mods = mods(binary, &id).ok_or(UNAVAILABLE)?;
    let source = read_firmware_config(&catalog_path(&stamp, &id).ok_or(UNAVAILABLE)?, UNAVAILABLE)?.unwrap_or_default();
    let code = available_codes(&mods.root, &id, &source).into_iter().find(|code| code.key == key).ok_or(UNAVAILABLE)?;
    if enabled && mods.disabled.contains(&folder_name(&code)) { return Err(UNAVAILABLE); }
    change_code(&code_path(&mods.root, &id, &code), &code, enabled)
}

fn change_code(path: &Path, code: &Code, enabled: bool) -> Result<(), &'static str> {
    if !safe(path) { return Err(WRITE); }
    let current = read_firmware_config(path, WRITE)?;
    if current.as_deref().is_some_and(|text| text != code.text) { return Err(WRITE); }
    let parent = path.parent().ok_or(WRITE)?;
    if enabled {
        fs::create_dir_all(parent).map_err(|_| WRITE)?;
        if !safe(path) { return Err(WRITE); }
        write_emulator_config(path, current.as_deref(), &code.text, WRITE)?;
    } else if current.is_some() {
        fs::remove_file(path).map_err(|_| WRITE)?;
        let _ = fs::remove_dir(parent);
        if let Some(folder) = parent.parent() { let _ = fs::remove_dir(folder); }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "Frontend :BootGame: Eden starting...\nLoader :PatchExeFS: Patching ExeFS for title_id=01009D901BC56000\nLoader :HasNSOPatch: Querying NSO patch existence for build_id=3FC72FA311E11786132855F01114ED, name=rtld\nLoader :HasNSOPatch: Querying NSO patch existence for build_id=8AC516E8A5D2564B8A2DFC11D3907B9F, name=main\nCore :LoadOverrides: Applied game settings for title ID 01009D901BC56000 on OS 0\nFrontend :BootGame: Booting game: 01009D901BC56000 | Example\n";

    #[test]
    fn only_a_single_started_game_and_its_main_build_are_accepted() {
        let id = parse_run(LOG.as_bytes()).unwrap();
        assert_eq!(id.build, "8AC516E8A5D2564B");
        assert!(parse_run(LOG.replace("name=main", "name=subsdk0").as_bytes()).is_none());
        assert!(parse_run(format!("{LOG}{LOG}").as_bytes()).is_none());
        assert!(parse_run(LOG.replace("title ID 01009D901BC56000", "title ID 01009D901BC56001").as_bytes()).is_none());
        assert!(parse_run(LOG.replace("Booting game: 01009D901BC56000", "Booting game: 01009D901BC56001").as_bytes()).is_none());
        let rom = Path::new("game.xci");
        assert!(direct_launch(&["-f".into(), "-g".into(), "game.xci".into()], rom));
        assert!(!direct_launch(&["game.xci".into(), "other.xci".into()], rom));
    }

    #[test]
    fn catalog_requires_the_exact_build_and_ignores_metadata_and_unusable_codes() {
        let data = r#"{"8AC516E8A5D2564B":{"[Metadata]":"", "[Patch]":"[Patch]\r\n04000000 00110000 00000001", "[Invalid]":"[Other section]"},"8AC516E8A5D2564C":{"[Other version]":"04000000 00110000 00000002"}}"#;
        let id = parse_run(LOG.as_bytes()).unwrap();
        let found = codes(data, &id);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Patch");
        assert!(codes(data, &Identity { build: "0000000000000001".into(), ..id }).is_empty());
    }
}
