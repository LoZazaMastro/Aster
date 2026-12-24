use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use base64::engine::DecodePaddingMode;
use base64::{alphabet, Engine};
use serde_json::Value;

use super::{ExternalInstall, Scan};
use crate::model::{Art, Game, Launch};

pub fn scan() -> Scan {
    let data = data_dir();
    let catalog = load_catalog(&data.join("Catalog").join("catcache.bin"));
    let mut out = Scan::default();
    let mut problems = Vec::new();
    let records = merged(preview_file_records_seen(&mut problems), classic_records_seen(&mut problems));
    let mut seen = std::collections::HashSet::new();
    out.games = records
        .into_iter()
        .filter_map(|record| game_from_manifest(&record.item, &catalog))
        .filter(|game| seen.insert(game.source_id.clone()))
        .collect();
    report(&mut out, problems);
    out
}

/// What went wrong while reading the launchers' records.
#[derive(Debug, PartialEq)]
enum Problem {
    /// The records' folder or file exists but could not be read at all.
    Unreadable(String),
    /// One record could not be read or parsed; the others are fine.
    Record(String),
}

fn report(out: &mut Scan, problems: Vec<Problem>) {
    for problem in problems {
        match problem {
            Problem::Unreadable(what) => out.store_unreadable("epic", &what),
            Problem::Record(what) => out.skip_record("epic", &what),
        }
    }
}

/// One `.item` file, or why it could not be used.
fn read_manifest_checked(path: &Path) -> Result<Value, String> {
    const MAX: u64 = 1024 * 1024;
    let mut bytes = Vec::new();
    fs::File::open(path).and_then(|file| file.take(MAX + 1).read_to_end(&mut bytes)).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX { return Err("larger than 1 MB".into()); }
    serde_json::from_slice(&bytes).map_err(|error| format!("not valid JSON ({error})"))
}

/// Which of the two Epic launchers wrote a record.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Origin { Classic, Preview }

/// One installed game as a launcher records it, always in the classic `.item` shape so the
/// library, the updates panel and the folder move all judge it the same way.
#[derive(Debug, Clone)]
struct Record {
    origin: Origin,
    item: Value,
    /// The `.item` file a classic record came from. Preview records have none.
    path: Option<PathBuf>,
}

/// The classic launcher's `Data\Manifests\*.item` files.
fn classic_records_seen(problems: &mut Vec<Problem>) -> Vec<Record> {
    classic_records_in(&data_dir().join("Manifests"), problems)
}

fn classic_records_in(dir: &Path, problems: &mut Vec<Problem>) -> Vec<Record> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            if super::read_failed(&error) { problems.push(Problem::Unreadable(format!("Manifests folder: {error}"))); }
            return Vec::new();
        }
    };
    entries.flatten().take(8192)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|x| x.eq_ignore_ascii_case("item")))
        .filter_map(|path| match read_manifest_checked(&path) {
            Ok(item) => Some(Record { origin: Origin::Classic, item, path: Some(path) }),
            Err(why) => {
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                problems.push(Problem::Record(format!("{name}: {why}")));
                None
            }
        })
        .collect()
}

/// The Launcher Preview's `%LOCALAPPDATA%\com.epicgames.eglv2\installations.jsonl`, which takes
/// over from the `.item` files. The `.prev` copy is the one before its last rewrite.
fn preview_file_records_seen(problems: &mut Vec<Problem>) -> Vec<Record> {
    let Some(dir) = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("com.epicgames.eglv2")) else { return Vec::new() };
    let mut text = None;
    for name in ["installations.jsonl", "installations.jsonl.prev"] {
        let mut read = String::new();
        match fs::File::open(dir.join(name)).and_then(|file| file.take(16 << 20).read_to_string(&mut read)) {
            Ok(_) => { text = Some(read); break; }
            Err(error) if super::read_failed(&error) => problems.push(Problem::Record(format!("{name}: {error}"))),
            Err(_) => {}
        }
    }
    let Some(text) = text else { return Vec::new() };
    let bad = text.lines().filter(|line| !line.trim().is_empty() && serde_json::from_str::<Value>(line.trim()).is_err()).count();
    if bad > 0 { problems.push(Problem::Record(format!("installations.jsonl: {bad} unreadable line(s)"))); }
    preview_records(&text).into_iter().map(|item| Record { origin: Origin::Preview, item, path: None }).collect()
}

/// Every installed game both launchers know, each one once.
fn installed() -> Vec<Record> {
    let mut ignored = Vec::new();
    merged(preview_file_records_seen(&mut ignored), classic_records_seen(&mut ignored))
}

/// How far along a record is: a playable game beats one still downloading, which beats a stale one.
fn rank(item: &Value) -> u8 {
    if item.get("bIsIncompleteInstall").and_then(Value::as_bool) == Some(true) { 1 }
    else if game_from_manifest(item, &HashMap::new()).is_some() { 2 }
    else { 0 }
}

/// Two records name the same game when they share the app name, or the catalog namespace and item.
fn same_game(a: &Value, b: &Value) -> bool {
    let s = |item: &Value, key: &str| item.get(key).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_owned);
    let app = |item: &Value| s(item, "AppName");
    let catalog = |item: &Value| s(item, "CatalogNamespace").zip(s(item, "CatalogItemId"));
    (app(a).is_some() && app(a) == app(b)) || (catalog(a).is_some() && catalog(a) == catalog(b))
}

/// Folds both launchers' records into one per game. The Preview wins over the classic launcher,
/// since it moves the classic records over when it takes charge and leaves the old files behind
/// only by accident. Within one launcher the most complete record wins.
fn merged(preview: Vec<Record>, classic: Vec<Record>) -> Vec<Record> {
    let mut out: Vec<Record> = Vec::new();
    for record in preview.into_iter().chain(classic) {
        match out.iter_mut().find(|kept| same_game(&kept.item, &record.item)) {
            None => out.push(record),
            Some(kept) if kept.origin == record.origin && rank(&record.item) > rank(&kept.item) => *kept = record,
            Some(_) => {}
        }
    }
    out
}

/// The Preview's log holds one record per change of an installation: the last one of each wins.
/// Records come out in the classic `.item` shape. The log carries no title: the install folder's
/// name stands in until the account's entry names it.
///
/// Field names follow the records seen on real machines. Some builds write the catalog namespace as
/// `namespace`, others as `sandboxId`; the launch file and build version may sit inside
/// `manifestData`; an uninstall shows as `removed`/`deleted` or as a `state` other than `Installed`.
fn preview_records(text: &str) -> Vec<Value> {
    let mut latest: HashMap<String, Value> = HashMap::new();
    for record in text.lines().filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok()).map(unwrap_schema) {
        if let Some(id) = record.get("installationId").and_then(Value::as_str) {
            latest.insert(id.to_owned(), record);
        }
    }
    latest.into_values().filter_map(|r| {
        let s = |key: &str| r.get(key).and_then(Value::as_str).filter(|v| !v.is_empty());
        let data = |key: &str| r.get("manifestData").and_then(|d| d.get(key));
        let flag = |key: &str| match r.get(key) {
            Some(Value::Bool(set)) => *set,
            Some(Value::String(text)) => !text.is_empty(),
            Some(Value::Null) | None => false,
            Some(_) => true,
        };
        if flag("removed") || flag("deleted") { return None; }
        let state = s("state");
        if state.is_some_and(|state| state.eq_ignore_ascii_case("uninstalled") || state.eq_ignore_ascii_case("removed")) { return None; }
        // Add-ons point at the game they belong to.
        if r.get("parentInstallationId").is_some_and(|parent| !parent.is_null()) { return None; }
        if s("platform").is_some_and(|platform| !platform.eq_ignore_ascii_case("windows")) { return None; }
        let complete = match r.get("complete").and_then(Value::as_bool) {
            Some(done) => done,
            None => state.is_some_and(|state| state.eq_ignore_ascii_case("installed")),
        };
        let dir = s("dir")?;
        let mut item = serde_json::json!({
            "AppName": s("artifactId")?,
            "CatalogNamespace": s("namespace").or(s("sandboxId")).unwrap_or_default(),
            "CatalogItemId": s("itemId").unwrap_or_default(),
            "DisplayName": Path::new(dir).file_name()?.to_str()?,
            "InstallLocation": dir,
            "LaunchExecutable": s("launchExecutable").or(data("launchExe").and_then(Value::as_str)).unwrap_or_default(),
            "AppVersionString": data("version").and_then(Value::as_str).unwrap_or_default(),
            "bIsIncompleteInstall": !complete,
        });
        if let Some(size) = data("buildSize").and_then(Value::as_u64).filter(|size| *size > 0) {
            item["InstallSize"] = size.into();
        }
        Some(item)
    }).collect()
}

/// Some builds wrap each record in a schema key such as `{"v4": {...}}`.
fn unwrap_schema(record: Value) -> Value {
    if record.get("installationId").is_some() { return record; }
    let inner = record.as_object().filter(|map| map.len() == 1).and_then(|map| map.iter().next())
        .filter(|(key, value)| key.len() > 1 && key.starts_with('v') && key[1..].bytes().all(|b| b.is_ascii_digit()) && value.is_object())
        .map(|(_, value)| value.clone());
    inner.unwrap_or(record)
}

pub(crate) fn install_state(app: &str) -> ExternalInstall {
    state_of(&installed(), app)
}

fn state_of(records: &[Record], app: &str) -> ExternalInstall {
    match records.iter().find(|r| r.item.get("AppName").and_then(Value::as_str) == Some(app)).map(|r| rank(&r.item)) {
        Some(2) => ExternalInstall::Complete,
        Some(1) => ExternalInstall::Incomplete,
        _ => ExternalInstall::Unknown,
    }
}

/// Each playable game's app name and the build its launcher installed, for the updates panel.
/// A record that names no build is left out, so it is never reported as out of date.
pub(crate) fn installed_versions() -> HashMap<String, String> {
    versions_of(&installed())
}

fn versions_of(records: &[Record]) -> HashMap<String, String> {
    records.iter().filter(|r| rank(&r.item) == 2).filter_map(|r| {
        let field = |key: &str| r.item.get(key).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_owned);
        Some((field("AppName")?, field("AppVersionString")?))
    }).collect()
}

fn game_from_manifest(item: &Value, catalog: &HashMap<String, Art>) -> Option<Game> {
    let s = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default();
    let app = s("AppName");
    let name = s("DisplayName");
    let location = s("InstallLocation");
    if app.is_empty() || name.is_empty() || !Path::new(location).is_dir() {
        return None;
    }
    // DLC manifests point at their parent through MainGameAppName.
    let main = s("MainGameAppName");
    if !main.is_empty() && main != app {
        return None;
    }
    if item.get("bIsIncompleteInstall").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    if let Some(cats) = item.get("AppCategories").and_then(Value::as_array) {
        if !cats.is_empty() && !cats.iter().any(|c| c.as_str() == Some("games")) {
            return None;
        }
    }

    let (ns, catalog_id) = (s("CatalogNamespace"), s("CatalogItemId"));
    let uri = if ns.is_empty() || catalog_id.is_empty() {
        format!("com.epicgames.launcher://apps/{app}?action=launch&silent=true")
    } else {
        format!("com.epicgames.launcher://apps/{ns}%3A{catalog_id}%3A{app}?action=launch&silent=true")
    };

    let mut game = Game::new("epic", app, name, Launch::Uri { uri });
    game.install_dir = Some(location.to_string());
    game.exe_names.extend(crate::model::exe_name(s("LaunchExecutable")));
    game.size_bytes = item.get("InstallSize").and_then(Value::as_u64);
    if let Some(art) = catalog.get(catalog_id) {
        game.art = art.clone();
    }
    Some(game)
}

/// The launcher's offline catalog cache: base64-encoded JSON with each item's key art.
fn load_catalog(path: &Path) -> HashMap<String, Art> {
    let mut out = HashMap::new();
    let Ok(raw) = fs::read(path) else { return out };
    let clean: Vec<u8> = raw.into_iter().filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')).collect();
    let engine = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let Ok(json) = engine.decode(clean) else { return out };
    let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&json) else { return out };

    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else { continue };
        let Some(images) = item.get("keyImages").and_then(Value::as_array) else { continue };
        let mut art = Art::default();
        for img in images {
            let (Some(kind), Some(url)) = (img.get("type").and_then(Value::as_str), img.get("url").and_then(Value::as_str)) else {
                continue;
            };
            match kind {
                "DieselGameBoxTall" | "OfferImageTall" => art.cover.push(sized(url, 600, 900)),
                "DieselGameBox" | "OfferImageWide" | "DieselStoreFrontWide" => art.hero.push(sized(url, 1920, 1080)),
                "DieselGameBoxLogo" => art.logo.push(url.to_string()),
                "Thumbnail" => art.icon.push(url.to_string()),
                _ => {}
            }
        }
        out.insert(id.to_string(), art);
    }
    out
}

/// Epic's image CDN resizes on request; originals can be several megabytes.
fn sized(url: &str, w: u32, h: u32) -> String {
    if url.contains('?') {
        url.to_string()
    } else {
        format!("{url}?w={w}&h={h}&resize=1&quality=high")
    }
}

/// Where both launchers keep the files `installed()` reads.
#[cfg(windows)]
pub(super) fn watched_folders() -> Vec<PathBuf> {
    let mut out = vec![data_dir().join("Manifests")];
    out.extend(std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("com.epicgames.eglv2")));
    out
}

/// The classic Epic Games Launcher's record of an installed game: its `.item` file and contents.
/// None for a game the Launcher Preview knows, even when an old `.item` is still there: moving it
/// would rewrite only the classic records and leave the Preview pointing at the old folder.
/// Also None for a game not fully installed.
pub(crate) fn launcher_record(app: &str) -> Option<(PathBuf, Value)> {
    classic_owned(installed(), app)
}

fn classic_owned(records: Vec<Record>, app: &str) -> Option<(PathBuf, Value)> {
    records.into_iter().find(|r| r.item.get("AppName").and_then(Value::as_str) == Some(app))
        .filter(|r| r.origin == Origin::Classic && rank(&r.item) == 2)
        .and_then(|r| Some((r.path?, r.item)))
}

/// Whether either launcher is still putting a game in (a download or an update). Every record
/// counts here, duplicates included, so a half-written one is never hidden by a finished one.
pub(crate) fn launcher_busy() -> bool {
    let mut ignored = Vec::new();
    classic_records_seen(&mut ignored).into_iter().chain(preview_file_records_seen(&mut ignored))
        .any(|r| r.item.get("bIsIncompleteInstall").and_then(Value::as_bool) == Some(true))
}

/// The launcher's second list of installs, which it reads beside the `.item` files.
pub(crate) fn launcher_installed_list() -> PathBuf {
    let program_data = std::env::var_os("PROGRAMDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    program_data.join("Epic").join("UnrealEngineLauncher").join("LauncherInstalled.dat")
}

fn data_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(p) = super::reg::hklm_str(r"SOFTWARE\WOW6432Node\Epic Games\EpicGamesLauncher", "AppDataPath") {
        let p = PathBuf::from(p);
        if p.is_dir() {
            return p;
        }
    }
    let program_data = std::env::var_os("PROGRAMDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    program_data.join("Epic").join("EpicGamesLauncher").join("Data")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_corrupt_item_skips_only_its_own_game() {
        let root = std::env::temp_dir().join(format!("aster-epic-corrupt-{}", std::process::id()));
        let manifests = root.join("Manifests");
        let game = root.join("Good Game");
        fs::create_dir_all(&manifests).unwrap();
        fs::create_dir_all(&game).unwrap();
        let location = game.to_str().unwrap().replace('\\', "\\\\");
        fs::write(manifests.join("good.item"), format!(
            r#"{{"AppName":"Good","DisplayName":"Good Game","InstallLocation":"{location}","LaunchExecutable":"Good.exe"}}"#)).unwrap();
        fs::write(manifests.join("broken.item"), r#"{"AppName":"Broken","DisplayName":"#).unwrap();
        let mut problems = Vec::new();
        let records = classic_records_in(&manifests, &mut problems);
        let games: Vec<_> = records.iter().filter_map(|r| game_from_manifest(&r.item, &HashMap::new())).collect();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].source_id, "Good");
        assert!(matches!(problems.as_slice(), [Problem::Record(what)] if what.starts_with("broken.item")), "{problems:?}");
        let mut out = Scan::default();
        report(&mut out, problems);
        assert_eq!((out.partial.as_slice(), out.unreadable.is_empty()), (["epic"].as_slice(), true));
        // A launcher that is not installed is not a failure.
        let mut none = Vec::new();
        assert!(classic_records_in(&root.join("missing"), &mut none).is_empty() && none.is_empty());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn preview_log_keeps_the_last_record_of_each_complete_game() {
        let dir = std::env::temp_dir().join(format!("aster-eglv2-{}", std::process::id())).join("Some Game");
        fs::create_dir_all(&dir).unwrap();
        let d = dir.to_str().unwrap().replace('\\', "\\\\");
        let record = |id: &str, done: bool, extra: &str| format!(
            r#"{{"installationId":"{id}","complete":{done},"dir":"{d}","platform":"Windows","namespace":"ns","itemId":"it","artifactId":"Art"{extra}}}"#);
        let log = [r#"{"version":1,"writtenAt":"x","entries":3}"#.to_owned(), record("i1", false, ""),
            record("i1", true, r#","launchExecutable":"Game.exe""#), record("i2", true, r#","parentInstallationId":"i1""#),
            "not json".into()].join("\n");
        let games: Vec<_> = preview_records(&log).iter().filter_map(|m| game_from_manifest(m, &HashMap::new())).collect();
        let unfinished = preview_records(&record("i3", false, "")).iter().filter_map(|m| game_from_manifest(m, &HashMap::new())).count();
        fs::remove_dir_all(dir.parent().unwrap()).ok();
        assert_eq!(games.len(), 1);
        assert_eq!((games[0].source_id.as_str(), games[0].name.as_str()), ("Art", "Some Game"));
        assert!(matches!(&games[0].launch, Launch::Uri { uri } if uri.contains("ns%3Ait%3AArt")));
        assert_eq!(unfinished, 0);
    }

    /// A folder that exists for the length of one test, so records pointing at it count as installed.
    struct Folder(PathBuf);
    impl Folder {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("aster-epic-{tag}-{}", std::process::id())).join("Hades");
            fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }
        fn path(&self) -> &str { self.0.to_str().unwrap() }
    }
    impl Drop for Folder {
        fn drop(&mut self) { fs::remove_dir_all(self.0.parent().unwrap()).ok(); }
    }

    fn classic(dir: &str, version: &str) -> Record {
        Record { origin: Origin::Classic, path: Some(PathBuf::from(r"C:\Manifests\A1.item")), item: serde_json::json!({
            "AppName": "Min", "DisplayName": "Hades", "InstallLocation": dir, "CatalogNamespace": "ns",
            "CatalogItemId": "it", "AppVersionString": version, "LaunchExecutable": "Hades.exe" }) }
    }

    fn preview(dir: &str, extra: &str) -> Vec<Record> {
        let d = dir.replace('\\', "\\\\");
        let line = format!(r#"{{"installationId":"p1","complete":true,"dir":"{d}","platform":"Windows","namespace":"ns","itemId":"it","artifactId":"Min"{extra}}}"#);
        preview_records(&line).into_iter().map(|item| Record { origin: Origin::Preview, item, path: None }).collect()
    }

    #[test]
    fn classic_records_alone_feed_the_library_the_updates_and_the_move() {
        let folder = Folder::new("classic");
        let records = merged(Vec::new(), vec![classic(folder.path(), "1.0")]);
        assert_eq!(records.len(), 1);
        assert!(matches!(state_of(&records, "Min"), ExternalInstall::Complete));
        assert_eq!(versions_of(&records).get("Min").map(String::as_str), Some("1.0"));
        assert!(classic_owned(records, "Min").is_some(), "a classic-only game can be moved");
    }

    #[test]
    fn preview_records_alone_feed_the_library_and_the_updates_but_not_the_move() {
        let folder = Folder::new("preview");
        let records = merged(preview(folder.path(), r#","manifestData":{"version":"2.0","launchExe":"Hades.exe","buildSize":42}"#), Vec::new());
        assert_eq!(records.len(), 1);
        assert!(matches!(state_of(&records, "Min"), ExternalInstall::Complete));
        assert_eq!(versions_of(&records).get("Min").map(String::as_str), Some("2.0"));
        assert_eq!(records[0].item["InstallSize"], 42);
        assert_eq!(records[0].item["LaunchExecutable"], "Hades.exe");
        assert!(classic_owned(records, "Min").is_none(), "the Preview's records are never rewritten by a move");
        // A record naming no build is still a game, just not one the updates panel can judge.
        let bare = merged(preview(folder.path(), ""), Vec::new());
        assert!(matches!(state_of(&bare, "Min"), ExternalInstall::Complete));
        assert!(versions_of(&bare).is_empty());
    }

    #[test]
    fn a_game_both_launchers_know_appears_once_as_the_preview_records_it() {
        let folder = Folder::new("both");
        let records = merged(preview(folder.path(), r#","manifestData":{"version":"2.0"}"#), vec![classic(folder.path(), "1.0")]);
        assert_eq!(records.len(), 1, "no duplicate when both launchers list the game");
        assert_eq!(records[0].origin, Origin::Preview);
        assert_eq!(versions_of(&records).get("Min").map(String::as_str), Some("2.0"));
        assert!(classic_owned(records, "Min").is_none(), "moving stays off while the Preview owns the game");

        // The catalog id alone also ties the two together, even under different app names.
        let mut renamed = classic(folder.path(), "1.0");
        renamed.item["AppName"] = "MinOld".into();
        assert_eq!(merged(preview(folder.path(), ""), vec![renamed]).len(), 1);
    }

    #[test]
    fn preview_records_in_other_shapes_and_uninstalls_are_read_right() {
        let folder = Folder::new("shapes");
        let d = folder.path().replace('\\', "\\\\");
        // The wrapped shape, with `sandboxId` and `state` in place of `namespace` and `complete`.
        let wrapped = format!(r#"{{"v4":{{"installationId":"w1","state":"Installed","dir":"{d}","platform":"Windows","sandboxId":"fn","itemId":"it","artifactId":"Fortnite","manifestData":{{"version":"33.10"}}}}}}"#);
        let items = preview_records(&wrapped);
        assert_eq!(items.len(), 1);
        assert_eq!((items[0]["CatalogNamespace"].as_str(), items[0]["AppVersionString"].as_str()), (Some("fn"), Some("33.10")));
        assert_eq!(items[0]["bIsIncompleteInstall"], false);
        let downloading = wrapped.replace(r#""state":"Installed""#, r#""state":"Incomplete""#);
        assert_eq!(preview_records(&downloading)[0]["bIsIncompleteInstall"], true);
        // An uninstall, recorded as a later line for the same installation, drops the game.
        for gone in [r#","removed":true"#, r#","deleted":true"#, r#","state":"Uninstalled""#] {
            let log = [preview_line(&d, ""), preview_line(&d, gone)].join("\n");
            assert!(preview_records(&log).is_empty(), "{gone} still listed");
        }
    }

    fn preview_line(d: &str, extra: &str) -> String {
        format!(r#"{{"installationId":"p1","complete":true,"dir":"{d}","platform":"Windows","artifactId":"Min"{extra}}}"#)
    }
}