//! Versioned backup for portable preferences and the personalized media they reference.
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tauri::{AppHandle, Manager};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

use crate::{model::Art, replaced_media::{portable_media_file, reparse_point}, store::{AppState, Settings, Sources}};

const FORMAT: &str = "aster-portable-backup";
const VERSION: u32 = 1;
const MANIFEST: &str = "manifest.json";
const REFERENCE: &str = "aster-backup:";
const LOCATION: &str = "last-portable-backup.txt";
const PREFIX: &str = "Aster-Backup-";
const MAX_ARCHIVE: u64 = 512 * 1024 * 1024;
const MAX_ASSET: u64 = 64 * 1024 * 1024;
const MAX_MANIFEST: u64 = 8 * 1024 * 1024;
const MAX_ASSETS: usize = 4096;
const ART_KINDS: &[&str] = &["cover", "square_cover", "hero", "logo", "icon"];
const OPEN_ERROR: &str = "This file is not a supported Aster backup";
const CREATE_ERROR: &str = "Could not save the Aster backup";
const RESTORE_ERROR: &str = "Could not restore the Aster backup";
const TOO_LARGE: &str = "The Aster backup is too large";
static NEXT: AtomicU64 = AtomicU64::new(0);

const SIMPLE_PREFS: &[&str] = &[
    "showCoverStore", "showCoverFavorite", "showCoverGamePass", "dimCovers", "gameCoverShape",
    "showGameDetailsCover", "showDetailsTrailer", "gamingModeDefault", "gamingModeHideShell",
    "gamingInputServices", "gamingStreamServices", "xboxGameBar", "gamingCursorAutoHide", "gamingCursorDelay", "gamingStartupApps", "theme", "accent", "hero", "widgetsVersion",
    "weatherCity", "weatherImperial", "newsCountry", "ambient", "ambientSeconds", "ambientTrailers",
    "timeFormat", "dateFormat", "showDate", "showClockWeather", "showSeconds", "artistImageSearch", "showCollectionCounts",
    "cinemaDownloadSort", "cinemaLibraryType", "cinemaLibrarySort", "cinemaTorrentProfile",
    "gameThemeAppMix", "gameThemeNormalize", "musicAppMix", "musicMixChannels", "speakerTestLayout", "speakerTestSound", "speakerTestVolume",
    // Andrea, 22 Dec: «chi esegue il backup … ha tutto quello di cui avrebbe bisogno?». The choices added since.
    "dimUninstalled", "emulationCoverShape", "outputMainInGaming", "setupPad", "homeShortcut", "interfaceSoundsVolume",
    "ambientKids", "cinemaEngine", "cinemaSeekSeconds", "cinemaShoulderSeekSeconds", "cinemaVideoFullscreen", "compactTabs",
    "gameThemeInHome", "gameThemeVolume", "launchSoundbiteVolume", "padHaptics", "youtubeDefaultArt",
    "keyboardLayout", "readNoticesAloud", "musicAutoStage",
];
/// Choices with a shape of their own (the person's tabs, the equalizer, the news feeds, what each artwork
/// source is filtered by, launch options, chosen trailers): carried as they are, entry by entry, and an entry
/// is left out whole when anything in it is a path of this PC or an address that is not https.
const PLAIN_PREFS: &[&str] = &["tabs", "homeMedia", "musicEqualizer", "artworkFilters", "gameMetadata", "newsFeeds",
    "newsCustomFeeds", "preferredGameTrailers", "gameLaunchOptions", "compactByTab", "cinemaSectionOrder", "steamLaunchWays"];
/// What the person did with each game, kept among the preferences so that an older Aster still opens the file.
const LIBRARY_STATE: &str = "libraryState";
const ARRAY_PREFS: &[&str] = &["hiddenTabs", "widgets", "widgetOrder", "tabOrder", "newsTopics", "completedGuides", "quickPins", "homePinnedGames"];
const MAP_PREFS: &[&str] = &["tabIcons", "heroByGame", "artworkSources", "gameDualSenseAsXbox", "gameXboxPadType", "gameHdr", "gameCompositorOff", "appPadControlOff", "homePinAddedAt", "homeRemovedAt"];
const CURTAIN_PREFS: &[&str] = &[
    "hidden", "showLogo", "brightness", "zoom", "position", "size", "backgroundX", "backgroundY",
    "logoX", "logoY", "logoShadowOpacity", "logoShadowBlur", "finishDelay",
];

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PortableSettings {
    sources: Sources,
    sounds: bool,
    minimize_on_launch: bool,
    trailers: bool,
    language: String,
    game_pass: bool,
    preferences: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    name: String,
    bytes: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    format: String,
    version: u32,
    timestamp: u64,
    settings: PortableSettings,
    artwork: BTreeMap<String, Art>,
    assets: Vec<Asset>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInfo {
    path: PathBuf,
    timestamp: u64,
    artwork_count: usize,
    curtain_count: usize,
    asset_count: usize,
}

impl Manifest {
    fn info(&self, path: PathBuf) -> BackupInfo {
        let curtain_count = self.settings.preferences.get("gameMedia").and_then(Value::as_object)
            .map(|games| games.values().filter(|game| game.get("curtain").is_some()).count()).unwrap_or_default();
        BackupInfo { path, timestamp: self.timestamp, artwork_count: self.artwork.len(), curtain_count, asset_count: self.assets.len() }
    }
}

fn unique() -> (u64, u64, u64) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    (now.as_millis() as u64, now.as_nanos() as u64, NEXT.fetch_add(1, Ordering::Relaxed))
}

/// An interface language id such as "it", "pt-BR" or "es-419". The interface falls back to the system
/// language for one it does not offer.
fn language_id(id: &str) -> bool {
    let mut parts = id.split('-');
    let base = parts.next().unwrap_or_default();
    let region = parts.next();
    parts.next().is_none() && (2..=3).contains(&base.len()) && base.bytes().all(|b| b.is_ascii_lowercase())
        && region.is_none_or(|r| (r.len() == 2 && r.bytes().all(|b| b.is_ascii_uppercase()))
            || (r.len() == 3 && r.bytes().all(|b| b.is_ascii_digit())))
}

#[test]
fn backup_keeps_every_interface_language() {
    for id in ["en", "it", "cs", "bg", "da", "pt-BR", "zh-CN", "es-419", "nb"] { assert!(language_id(id), "{id}"); }
    for id in ["", "IT", "pt-br", "x", "en-US-x", "../en", "es-4190"] { assert!(!language_id(id), "{id}"); }
}

fn safe_text(text: &str) -> bool {
    text.len() <= 4096 && !text.chars().any(char::is_control)
        && !text.contains(['/', '\\']) && !text.contains("://")
}

fn simple(value: &Value) -> bool {
    value.is_boolean() || value.is_number() || value.as_str().is_some_and(safe_text)
}

fn plain_text(text: &str) -> bool {
    let bytes = text.as_bytes();
    text.len() <= 4096 && !text.chars().any(char::is_control) && !text.contains('\\')
        && (!text.contains("://") || text.starts_with("https://"))
        && !text.get(..5).is_some_and(|start| start.eq_ignore_ascii_case("file:"))
        && !(bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/')
}

/// The value as it is when all of it is plain: no path, no address other than https, nothing oversized.
fn plain(value: &Value, depth: u8) -> Option<Value> {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => Some(value.clone()),
        Value::String(text) => plain_text(text).then(|| value.clone()),
        Value::Array(list) if depth > 0 && list.len() <= 4096 =>
            list.iter().map(|item| plain(item, depth - 1)).collect::<Option<Vec<_>>>().map(Value::Array),
        Value::Object(map) if depth > 0 && map.len() <= 4096 => map.iter()
            .map(|(key, item)| (plain_text(key) && !key.is_empty()).then(|| plain(item, depth - 1)).flatten().map(|item| (key.clone(), item)))
            .collect::<Option<Map<_, _>>>().map(Value::Object),
        _ => None,
    }
}

/// A list or a map entry by entry: the plain ones are kept, the others left out.
fn plain_entries(value: &Value) -> Option<Value> {
    match value {
        Value::Array(list) => Some(Value::Array(list.iter().take(4096).filter_map(|item| plain(item, 6)).collect())),
        Value::Object(map) => Some(Value::Object(map.iter().take(4096)
            .filter(|(key, _)| plain_text(key) && !key.is_empty())
            .filter_map(|(key, item)| plain(item, 6).map(|item| (key.clone(), item))).collect())),
        _ => None,
    }
}

fn fields(value: &Value, keys: &[&str]) -> Map<String, Value> {
    keys.iter().filter_map(|&key| value.get(key).filter(|value| simple(value))
        .map(|value| (key.into(), value.clone()))).collect()
}

fn entries(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten().filter(|(id, _)| safe_text(id) && !id.is_empty())
}

fn insert_map(target: &mut Map<String, Value>, key: &str, value: Map<String, Value>) {
    if !value.is_empty() { target.insert(key.into(), Value::Object(value)); }
}

fn public_image(src: &str) -> bool {
    Url::parse(src).ok().is_some_and(|url| {
        crate::curtain_background::provider_url(&url) && url.fragment().is_none()
            && url.query_pairs().all(|(key, _)| matches!(key.as_ref(), "w" | "h" | "q" | "format" | "quality"))
    })
}

fn public_youtube(src: &str) -> bool {
    Url::parse(src).ok().is_some_and(|url| {
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
            && url.port().is_none() && url.fragment().is_none()
            && matches!(url.host_str(), Some("youtube.com" | "www.youtube.com" | "music.youtube.com" | "youtu.be"))
            && url.query_pairs().all(|(key, _)| matches!(key.as_ref(), "v" | "t" | "start"))
    })
}

fn track(value: &Value, path: &mut impl FnMut(&str, bool) -> Option<String>) -> Option<Value> {
    let src = value.get("src").and_then(Value::as_str)?;
    let youtube = value.get("kind").and_then(Value::as_str) == Some("youtube");
    let portable = if youtube && public_youtube(src) { Some(src.to_owned()) } else { path(src, false) }?;
    let mut settings = fields(value, &["title", "volume", "start", "loop", "normalize", "surround"]);
    if youtube && public_youtube(src) { settings.insert("kind".into(), "youtube".into()); }
    settings.insert("src".into(), portable.into());
    Some(Value::Object(settings))
}

/// A folder on a Windows drive (`D:\Games`), as Settings keep the last install folder: a full
/// path without `..`, quotes or control characters. On another PC that lacks it, the install
/// dialog just suggests Aster's own folder.
fn drive_folder(text: &str) -> bool {
    let bytes = text.as_bytes();
    text.len() >= 3 && text.len() <= 260 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/')
        && !text.chars().any(|c| c.is_control() || "\"<>|?*".contains(c)) && !text[2..].contains(':')
        && !text.split(['\\', '/']).any(|part| part == "..")
}

fn preferences(value: &Value, path: &mut impl FnMut(&str, bool) -> Option<String>) -> Map<String, Value> {
    let mut result = fields(value, SIMPLE_PREFS);
    // Both export and restore accept the older Steam switch. Only a boolean
    // can change the power preference, and an explicit general choice wins.
    if let Some(on) = value.get("keepAwakeForDownloads").filter(|choice| !choice.is_null())
        .or_else(|| value.get("keepAwakeForSteamDownloads")).and_then(Value::as_bool) {
        result.insert("keepAwakeForDownloads".into(), Value::Bool(on));
    }
    if let Some(folder) = value.get("installFolder").and_then(Value::as_str).filter(|f| drive_folder(f)) {
        result.insert("installFolder".into(), folder.into());
    }
    for &key in ARRAY_PREFS {
        if let Some(list) = value.get(key).and_then(Value::as_array) {
            result.insert(key.into(), Value::Array(list.iter().filter(|value| simple(value)).cloned().collect()));
        }
    }
    for &key in MAP_PREFS {
        if let Some(map) = value.get(key) {
            result.insert(key.into(), Value::Object(entries(map).filter(|(_, val)| simple(val))
                .map(|(id, val)| (id.clone(), val.clone())).collect()));
        }
    }
    for &key in PLAIN_PREFS {
        if let Some(kept) = value.get(key).and_then(plain_entries) { result.insert(key.into(), kept); }
    }
    if let Some(splash) = value.get("gamingSplash") {
        let mut converted = fields(splash, &["enabled", "logo", "animationEnabled", "dotsColor", "opacity"]);
        if let Some(logo) = splash.get("customLogo").and_then(Value::as_str).and_then(|src| path(src, true)) {
            converted.insert("customLogo".into(), logo.into());
        } else if converted.get("logo").and_then(Value::as_str) == Some("custom") {
            converted.remove("logo");
        }
        insert_map(&mut result, "gamingSplash", converted);
    }
    if let Some(music) = value.get("interfaceMusic") {
        insert_map(&mut result, "interfaceMusic", fields(music, &["enabled", "volume", "start", "loop"]));
    }
    if let Some(captions) = value.get("cinemaCaptions") {
        insert_map(&mut result, "cinemaCaptions", fields(captions,
            &["size", "background", "color", "edge", "font", "position", "language", "audio", "automatic", "automaticMode", "delay"]));
    }
    if let Some(views) = value.get("libraryViews") {
        // How each Library collection is sorted and filtered: a sort id and on/off switches.
        let mut collections = Map::new();
        for (id, view) in entries(views) {
            let mut converted = fields(view, &["sort"]);
            if let Some(show) = view.get("show") {
                insert_map(&mut converted, "show", fields(show, &["installed", "uninstalled", "favorites", "achievements", "gamePass"]));
            }
            insert_map(&mut collections, id, converted);
        }
        insert_map(&mut result, "libraryViews", collections);
    }
    if let Some(weather) = value.get("weatherPlace") {
        insert_map(&mut result, "weatherPlace", fields(weather, &["id", "name", "latitude", "longitude", "district", "region", "country"]));
    }
    if let Some(media) = value.get("gameMedia") {
        let mut games = Map::new();
        for (id, values) in entries(media) {
            let mut game = Map::new();
            if let Some(theme) = values.get("theme").and_then(|value| track(value, path)) {
                game.insert("theme".into(), theme);
            }
            if let Some(curtain) = values.get("curtain") {
                let mut converted = fields(curtain, CURTAIN_PREFS);
                if let Some(background) = curtain.get("background").and_then(Value::as_str)
                    .and_then(|src| path(src, true).or_else(|| public_image(src).then(|| src.to_owned()))) {
                    converted.insert("background".into(), background.into());
                }
                if let Some(audio) = curtain.get("track").and_then(|value| track(value, path)) {
                    converted.insert("track".into(), audio);
                }
                insert_map(&mut game, "curtain", converted);
            }
            insert_map(&mut games, id, game);
        }
        insert_map(&mut result, "gameMedia", games);
    }
    result
}

fn artwork(art: &Art, path: &mut impl FnMut(&str, bool) -> Option<String>) -> Art {
    let mut mapped = Art::default();
    for kind in ART_KINDS {
        *mapped.slot_mut(kind).unwrap() = art.slot(kind).unwrap().iter()
            .filter_map(|src| path(src, true).or_else(|| public_image(src).then(|| src.clone()))).collect();
    }
    mapped
}

fn image_ext(ext: &str) -> bool { crate::pick::IMAGES.contains(&ext) }
fn audio_ext(ext: &str) -> bool { crate::curtain_sound::AUDIO_EXTENSIONS.contains(&ext) }

#[derive(Default)]
struct Media {
    files: Vec<(Asset, PathBuf)>,
    known: HashMap<PathBuf, String>,
    bytes: u64,
    exceeded: bool,
}

impl Media {
    fn register(&mut self, root: &Path, src: &str, image: bool) -> Option<String> {
        let path = portable_media_file(root, Path::new(src), image)?;
        if let Some(reference) = self.known.get(&path) { return Some(reference.clone()); }
        let ext = path.extension()?.to_str()?;
        let bytes = path.metadata().ok()?.len();
        if self.files.len() >= MAX_ASSETS || bytes > MAX_ASSET || self.bytes + bytes > MAX_ARCHIVE - MAX_MANIFEST {
            self.exceeded = true;
            return None;
        }
        if bytes == 0 { return None; }
        let name = format!("{}.{}", self.files.len(), ext);
        let reference = format!("{REFERENCE}{name}");
        self.bytes += bytes;
        self.known.insert(path.clone(), reference.clone());
        self.files.push((Asset { name, bytes }, path));
        Some(reference)
    }
}

fn snapshot(state: &AppState, timestamp: u64) -> Result<(Manifest, Media), String> {
    let user = state.user.lock().unwrap();
    let settings = &user.settings;
    let mut assets = Media::default();
    let mut own = |src: &str, image| assets.register(state.dir(), src, image);
    let settings = PortableSettings {
        sources: settings.sources.clone(),
        sounds: settings.sounds,
        minimize_on_launch: settings.minimize_on_launch,
        trailers: settings.trailers,
        language: settings.language.clone(),
        game_pass: settings.game_pass,
        preferences: preferences(settings.aster.as_ref().unwrap_or(&Value::Null), &mut own),
    };
    let artwork = user.meta.iter().filter_map(|(id, meta)| {
        let mapped = artwork(&meta.art, &mut own);
        (!mapped.is_empty() && safe_text(id)).then(|| (id.clone(), mapped))
    }).collect();
    if assets.exceeded { return Err(TOO_LARGE.into()); }
    // Favourites, hidden games, the time played, the last time, and the names and notes the person gave.
    let library: Map<String, Value> = user.meta.iter().filter(|(id, _)| plain_text(id) && !id.is_empty()).filter_map(|(id, meta)| {
        let mut game = Map::new();
        if meta.favorite { game.insert("favorite".into(), true.into()); }
        if meta.hidden { game.insert("hidden".into(), true.into()); }
        if meta.tracked_minutes > 0 { game.insert("trackedMinutes".into(), meta.tracked_minutes.into()); }
        if let Some(at) = meta.last_played { game.insert("lastPlayed".into(), at.into()); }
        for (key, text) in [("displayName", &meta.display_name), ("sortAs", &meta.sort_as), ("userTag", &meta.user_tag)] {
            if let Some(text) = text.as_deref().filter(|text| plain_text(text)) { game.insert(key.into(), text.into()); }
        }
        (!game.is_empty()).then(|| (id.clone(), Value::Object(game)))
    }).collect();
    let mut settings = settings;
    if !library.is_empty() { settings.preferences.insert(LIBRARY_STATE.into(), Value::Object(library)); }
    let manifest = Manifest { format: FORMAT.into(), version: VERSION, timestamp, settings, artwork,
        assets: assets.files.iter().map(|(asset, _)| asset.clone()).collect() };
    Ok((manifest, assets))
}

fn create(state: &AppState, directory: &Path) -> Result<BackupInfo, String> {
    if !directory.is_absolute() || !directory.is_dir() { return Err(CREATE_ERROR.into()); }
    let (timestamp, nanos, sequence) = unique();
    let (manifest, media) = snapshot(state, timestamp)?;
    let manifest_bytes = serde_json::to_vec(&manifest).map_err(|_| CREATE_ERROR)?;
    if manifest_bytes.len() as u64 > MAX_MANIFEST { return Err(TOO_LARGE.into()); }
    let name = format!("{PREFIX}{timestamp}-{nanos}-{sequence}");
    let output = directory.join(format!("{name}.zip"));
    let staging = directory.join(format!(".{name}-{nanos}.partial"));
    let file = OpenOptions::new().write(true).create_new(true).open(&staging).map_err(|_| CREATE_ERROR)?;
    let result = (|| -> Result<(), String> {
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file(MANIFEST, options).map_err(|_| CREATE_ERROR)?;
        zip.write_all(&manifest_bytes).map_err(|_| CREATE_ERROR)?;
        for (asset, path) in media.files {
            let file = File::open(path).map_err(|_| CREATE_ERROR)?;
            zip.start_file(format!("assets/{}", asset.name), options).map_err(|_| CREATE_ERROR)?;
            let bytes = io::copy(&mut file.take(asset.bytes + 1), &mut zip).map_err(|_| CREATE_ERROR)?;
            if bytes != asset.bytes { return Err(CREATE_ERROR.into()); }
        }
        zip.finish().and_then(|file| file.sync_all().map_err(Into::into)).map_err(|_| CREATE_ERROR)?;
        if output.exists() { return Err(CREATE_ERROR.into()); }
        fs::rename(&staging, &output).map_err(|_| CREATE_ERROR.into())
    })();
    if result.is_err() { let _ = fs::remove_file(staging); }
    result?;
    remember(state, &output);
    crate::log::info(&format!("backup: saved, {} choices, {} games with their own pictures, {} games with favourites, time or names, {} files",
        manifest.settings.preferences.len(), manifest.artwork.len(),
        manifest.settings.preferences.get(LIBRARY_STATE).and_then(Value::as_object).map_or(0, Map::len), manifest.assets.len()));
    Ok(manifest.info(output))
}

fn valid_asset(asset: &Asset, index: usize) -> bool {
    let Some((number, ext)) = asset.name.split_once('.') else { return false; };
    number == index.to_string() && (image_ext(ext) || audio_ext(ext)) && (1..=MAX_ASSET).contains(&asset.bytes)
}

type Archive = ZipArchive<BufReader<File>>;

fn open(path: &Path) -> Result<(Archive, Manifest), String> {
    let file = File::open(path).map_err(|_| OPEN_ERROR)?;
    let size = file.metadata().map_err(|_| OPEN_ERROR)?.len();
    if size > MAX_ARCHIVE { return Err(TOO_LARGE.into()); }
    let mut zip = ZipArchive::new(BufReader::new(file)).map_err(|_| OPEN_ERROR)?;
    if zip.is_empty() || zip.len() > MAX_ASSETS + 1 { return Err(OPEN_ERROR.into()); }
    let manifest: Manifest = {
        let file = zip.by_name(MANIFEST).map_err(|_| OPEN_ERROR)?;
        if file.size() > MAX_MANIFEST || file.encrypted() { return Err(OPEN_ERROR.into()); }
        let mut json = Vec::new();
        file.take(MAX_MANIFEST + 1).read_to_end(&mut json).map_err(|_| OPEN_ERROR)?;
        serde_json::from_slice(&json).map_err(|_| OPEN_ERROR)?
    };
    if manifest.format != FORMAT || manifest.version != VERSION || !safe_text(&manifest.settings.language)
        || manifest.assets.len() + 1 != zip.len() || manifest.assets.len() > MAX_ASSETS
        || manifest.artwork.len() > MAX_ASSETS * 4
        || manifest.assets.iter().enumerate().any(|(index, asset)| !valid_asset(asset, index))
        || manifest.assets.iter().map(|asset| asset.bytes).sum::<u64>() > MAX_ARCHIVE - MAX_MANIFEST
        || manifest.artwork.keys().any(|id| !safe_text(id)) {
        return Err(OPEN_ERROR.into());
    }
    let expected: HashMap<_, _> = manifest.assets.iter().map(|asset| (format!("assets/{}", asset.name), asset.bytes)).collect();
    let mut seen = std::collections::HashSet::new();
    for index in 0..zip.len() {
        let item = zip.by_index(index).map_err(|_| OPEN_ERROR)?;
        let name = item.name().map_err(|_| OPEN_ERROR)?.into_owned();
        if !item.is_file() || item.is_symlink() || item.encrypted() || item.compression() != CompressionMethod::Stored
            || (name != MANIFEST && expected.get(&name) != Some(&item.size())) || !seen.insert(name) {
            return Err(OPEN_ERROR.into());
        }
    }
    Ok((zip, manifest))
}

fn ensure_directory(path: &Path) -> Result<(), String> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(path).map_err(|_| RESTORE_ERROR)?;
            if metadata.is_dir() && !reparse_point(&metadata) { Ok(()) } else { Err(RESTORE_ERROR.into()) }
        }
        Err(_) => Err(RESTORE_ERROR.into()),
    }
}

struct StagedAssets {
    directory: PathBuf,
    files: HashMap<String, PathBuf>,
    committed: bool,
}

impl Drop for StagedAssets {
    fn drop(&mut self) {
        if self.committed { return; }
        for file in self.files.values() { let _ = fs::remove_file(file); }
        let _ = fs::remove_dir(&self.directory);
    }
}

fn checked_media(ext: &str, data: &[u8]) -> bool {
    if image_ext(ext) {
        return crate::curtain_background::dimensions(data).is_some_and(|(w, h, mime)| {
            w > 0 && h > 0 && w <= 16384 && h <= 16384 &&
                match ext {
                    "jpg" | "jpeg" => mime == "image/jpeg",
                    "apng" => mime == "image/png",
                    _ => mime.strip_prefix("image/") == Some(ext),
                }
        });
    }
    crate::curtain_sound::audio_extension(data) == Some(ext)
}

fn unpack(state: &AppState, zip: &mut Archive, manifest: &Manifest) -> Result<StagedAssets, String> {
    let (_, nanos, sequence) = unique();
    let parent = state.art_dir().join("portable-backups");
    ensure_directory(state.dir())?;
    ensure_directory(&state.art_dir())?;
    ensure_directory(&parent)?;
    let directory = parent.join(format!("{nanos}-{sequence}"));
    fs::create_dir(&directory).map_err(|_| RESTORE_ERROR)?;
    let mut staged = StagedAssets { directory, files: HashMap::new(), committed: false };
    for asset in &manifest.assets {
        let ext = asset.name.split_once('.').unwrap().1;
        let mut file = zip.by_name(&format!("assets/{}", asset.name)).map_err(|_| OPEN_ERROR)?;
        let mut prefix = Vec::new();
        (&mut file).take(asset.bytes.min(256 * 1024)).read_to_end(&mut prefix).map_err(|_| OPEN_ERROR)?;
        if !checked_media(ext, &prefix) { return Err(OPEN_ERROR.into()); }
        let path = staged.directory.join(&asset.name);
        let mut output = OpenOptions::new().write(true).create_new(true).open(&path).map_err(|_| RESTORE_ERROR)?;
        staged.files.insert(asset.name.clone(), path);
        output.write_all(&prefix).map_err(|_| RESTORE_ERROR)?;
        let left = asset.bytes.checked_sub(prefix.len() as u64).ok_or(OPEN_ERROR)?;
        let copied = io::copy(&mut file.take(left + 1), &mut output).map_err(|_| OPEN_ERROR)?;
        if copied != left { return Err(OPEN_ERROR.into()); }
        output.sync_all().map_err(|_| RESTORE_ERROR)?;
    }
    Ok(staged)
}

fn merge_map(into: &mut Map<String, Value>, from: Map<String, Value>) {
    for (key, value) in from {
        if key != "track" && key != "theme" {
            if let Some(existing) = into.get_mut(&key).and_then(Value::as_object_mut) {
                if let Value::Object(fields) = value { merge_map(existing, fields); continue; }
            }
        }
        into.insert(key, value);
    }
}

fn restore(state: &AppState, path: &Path) -> Result<BackupInfo, String> {
    let (mut zip, manifest) = open(path)?;
    let mut staged = unpack(state, &mut zip, &manifest)?;
    let mut invalid_reference = false;
    let mut map_path = |src: &str, image| {
        let name = src.strip_prefix(REFERENCE)?;
        let path = staged.files.get(name).filter(|path| path.extension().and_then(|ext| ext.to_str())
            .is_some_and(if image { image_ext } else { audio_ext }));
        if path.is_none() { invalid_reference = true; }
        path.map(|path| path.to_string_lossy().into_owned())
    };
    let portable = &manifest.settings;
    let converted = preferences(&Value::Object(portable.preferences.clone()), &mut map_path);
    let converted_art: Vec<_> = manifest.artwork.iter().map(|(id, value)| (id, artwork(value, &mut map_path))).collect();
    if invalid_reference { return Err(OPEN_ERROR.into()); }
    let mut user = state.user.lock().unwrap();
    let old_settings = user.settings.clone();
    let mut prefs = old_settings.aster.as_ref().and_then(Value::as_object).cloned().unwrap_or_default();
    merge_map(&mut prefs, converted);
    if prefs.get("keepAwakeForDownloads").is_some_and(Value::is_boolean) {
        prefs.remove("keepAwakeForSteamDownloads");
    }
    let language = if language_id(&portable.language) { portable.language.clone() } else { old_settings.language.clone() };
    user.settings = Settings { sources: portable.sources.clone(), sounds: portable.sounds,
        minimize_on_launch: portable.minimize_on_launch, trailers: portable.trailers,
        language, game_pass: portable.game_pass, aster: Some(Value::Object(prefs)),
        steamgriddb_key: old_settings.steamgriddb_key.clone() };
    let old_meta = user.meta.clone();
    // What was done with each game comes back too: a favourite or a hidden game is one again, the time played
    // and the last time are never lowered, a name or a note of the backup replaces the one here.
    for (id, game) in portable.preferences.get(LIBRARY_STATE).and_then(Value::as_object).into_iter().flatten().take(MAX_ASSETS * 4) {
        if !plain_text(id) || id.is_empty() || !game.is_object() { continue; }
        let meta = user.meta.entry(id.clone()).or_default();
        if game["favorite"] == true { meta.favorite = true; }
        if game["hidden"] == true { meta.hidden = true; }
        if let Some(minutes) = game["trackedMinutes"].as_u64() { meta.tracked_minutes = meta.tracked_minutes.max(minutes.min(60 * 24 * 366 * 100)); }
        if let Some(at) = game["lastPlayed"].as_i64().filter(|at| *at > 0) { meta.last_played = Some(meta.last_played.map_or(at, |now| now.max(at))); }
        let text = |key: &str| game[key].as_str().filter(|text| !text.is_empty() && text.len() <= 300 && plain_text(text)).map(str::to_owned);
        if let Some(name) = text("displayName") { meta.display_name = Some(name); }
        if let Some(name) = text("sortAs") { meta.sort_as = Some(name); }
        if let Some(note) = text("userTag") { meta.user_tag = Some(note); }
    }
    let mut old_art = Vec::new();
    for (id, new_art) in converted_art.into_iter().filter(|(_, art)| !art.is_empty()) {
        old_art.push((id, user.meta.get(id).map(|meta| meta.art.clone())));
        let art = &mut user.meta.entry(id.clone()).or_default().art;
        for kind in ART_KINDS {
            let slot = new_art.slot(kind).unwrap();
            if !slot.is_empty() { *art.slot_mut(kind).unwrap() = slot.clone(); }
        }
    }
    if state.save_user_checked(&user).is_err() {
        user.settings = old_settings;
        for (id, art) in old_art {
            if let Some(art) = art { user.meta.get_mut(id).unwrap().art = art; }
            else { user.meta.remove(id); }
        }
        user.meta = old_meta;
        return Err(RESTORE_ERROR.into());
    }
    staged.committed = true;
    drop(user);
    crate::log::info(&format!("backup: restored, {} choices, {} games with their own pictures, {} games with favourites, time or names, {} files",
        portable.preferences.len(), manifest.artwork.len(),
        portable.preferences.get(LIBRARY_STATE).and_then(Value::as_object).map_or(0, Map::len), manifest.assets.len()));
    remember(state, path);
    Ok(manifest.info(path.to_path_buf()))
}

fn remember(state: &AppState, path: &Path) {
    let _ = fs::write(state.dir().join(LOCATION), path.to_string_lossy().as_bytes());
}

fn candidates(directory: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(directory).into_iter().flatten().filter_map(Result::ok).take(1024).filter_map(|item| {
        let name = item.file_name();
        let name = name.to_str()?;
        (name.starts_with(PREFIX) && name.ends_with(".zip")).then(|| item.path())
    })
}

fn discover(state: &AppState, documents: Option<PathBuf>) -> Option<BackupInfo> {
    let remembered = File::open(state.dir().join(LOCATION)).ok().and_then(|file| {
        let mut path = String::new();
        file.take(8192).read_to_string(&mut path).ok()?;
        Some(PathBuf::from(path))
    });
    let folder = documents.iter().flat_map(|path| candidates(path).chain(candidates(&path.join("Aster Backups"))));
    let mut paths = folder.collect::<Vec<_>>();
    paths.sort_by_key(|path| std::cmp::Reverse(path.metadata().and_then(|data| data.modified()).ok()));
    remembered.into_iter().chain(paths).take(12)
        .find_map(|path| open(&path).ok().map(|(_, manifest)| manifest.info(path)))
}

#[tauri::command]
pub async fn create_aster_backup(app: AppHandle, destination: PathBuf) -> Result<BackupInfo, String> {
    tauri::async_runtime::spawn_blocking(move || create(app.state::<AppState>().inner(), &destination))
        .await.map_err(|_| CREATE_ERROR)?
}

#[tauri::command]
pub async fn inspect_aster_backup(path: PathBuf) -> Result<BackupInfo, String> {
    tauri::async_runtime::spawn_blocking(move || open(&path).map(|(_, manifest)| manifest.info(path)))
        .await.map_err(|_| OPEN_ERROR)?
}

#[tauri::command]
pub async fn restore_aster_backup(app: AppHandle, path: PathBuf) -> Result<BackupInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let info = restore(app.state::<AppState>().inner(), &path)?;
        #[cfg(windows)]
        crate::steam_awake::sync(&app);
        Ok(info)
    })
        .await.map_err(|_| RESTORE_ERROR)?
}

#[tauri::command]
pub async fn find_aster_backup(app: AppHandle) -> Option<BackupInfo> {
    tauri::async_runtime::spawn_blocking(move || discover(app.state::<AppState>().inner(), app.path().document_dir().ok()))
        .await.ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde_json::json;

    #[test]
    fn portable_download_switch_preserves_false_and_migrates_legacy_only_once() {
        let portable = |value: Value| Value::Object(preferences(&value, &mut |_, _| None));
        for enabled in [false, true] {
            let current = json!({"keepAwakeForDownloads": enabled});
            assert_eq!(portable(current.clone()), current);
            assert_eq!(portable(json!({"keepAwakeForSteamDownloads": enabled})), current);
            assert_eq!(portable(json!({"keepAwakeForDownloads": null, "keepAwakeForSteamDownloads": enabled})), current);
            assert_eq!(portable(json!({"keepAwakeForDownloads": enabled, "keepAwakeForSteamDownloads": !enabled})), current);
        }
        assert_eq!(portable(json!({})), json!({}));
        assert_eq!(portable(json!({"keepAwakeForDownloads": "true", "keepAwakeForSteamDownloads": true})), json!({}));
        assert_eq!(portable(json!({"keepAwakeForSteamDownloads": 1})), json!({}));
    }

    #[test]
    fn legacy_control_center_exclusions_do_not_follow_the_game() {
        let saved = json!({
            "gameControlCenterDisabled": {"xbox:game": true, "steam:1": false},
            "gameDualSenseAsXbox": {"xbox:game": true}
        });
        let prefs = preferences(&saved, &mut |_, _| None);
        assert!(!prefs.contains_key("gameControlCenterDisabled"));
        assert_eq!(prefs["gameDualSenseAsXbox"], saved["gameDualSenseAsXbox"]);
    }

    #[test]
    fn shaped_choices_travel_whole_or_not_at_all() {
        let saved = json!({
            "musicEqualizer": {"enabled": true, "gains": [5, 4, 2]},
            "newsFeeds": [{"name": "Feed", "url": "https://example.org/feed/"}, {"name": "Local", "url": "http://192.168.1.2/feed"},
                {"name": "Disk", "url": "C:\\feeds\\a.xml"}],
            "gameLaunchOptions": {"steam:1": "-fullscreen", "steam:2": "D:/tools/run.exe %command%"},
            "tabs": [{"id": "t1", "name": "Co-op", "games": ["steam:1"]}],
            "musicFolders": [{"id": "m", "path": "D:\\Music"}],
        });
        let prefs = preferences(&saved, &mut |_, _| None);
        assert_eq!(prefs["musicEqualizer"], saved["musicEqualizer"]);
        assert_eq!(prefs["newsFeeds"], json!([{"name": "Feed", "url": "https://example.org/feed/"}]));
        assert_eq!(prefs["gameLaunchOptions"], json!({"steam:1": "-fullscreen"}));
        assert_eq!(prefs["tabs"], saved["tabs"]);
        assert!(!prefs.contains_key("musicFolders"));
        assert!(!prefs.contains_key(LIBRARY_STATE));
    }

    #[test]
    fn legacy_borderless_preference_is_not_transferred() {
        for value in [false, true] {
            let saved = json!({"gamingModeBorderless": value, "gamingModeDefault": true});
            let prefs = preferences(&saved, &mut |_, _| None);
            assert!(!prefs.contains_key("gamingModeBorderless"));
            assert_eq!(prefs["gamingModeDefault"], true);
        }
    }

    #[test]
    fn the_last_install_folder_travels_with_the_backup_only_as_a_drive_folder() {
        let mut none = |_: &str, _: bool| None;
        for good in ["D:\\Giochi", "E:/Games", "C:\\Users\\Player\\Games"] {
            assert_eq!(preferences(&json!({"installFolder": good}), &mut none)["installFolder"], good);
        }
        for bad in ["Giochi", "\\\\server\\share", "D:\\..\\x", "D:Games", "D:\\a\"b", "D:\\x:y"] {
            assert!(preferences(&json!({"installFolder": bad}), &mut none).get("installFolder").is_none(), "{bad}");
        }
        assert!(preferences(&json!({"installFolder": 4}), &mut none).get("installFolder").is_none());
    }

    struct Fixture(PathBuf);

    #[test]
    fn library_views_keep_their_sort_and_switches_only() {
        let saved = json!({"libraryViews": {
            "steam": {"sort": "playtime", "show": {"installed": false, "gamePass": true, "other": {"x": 1}}, "extra": "dropped"},
            "custom:t1": {"show": {"favorites": true}},
            "fav": {"unknown": 1},
        }});
        let prefs = preferences(&saved, &mut |_, _| None);
        assert_eq!(prefs["libraryViews"], json!({
            "steam": {"sort": "playtime", "show": {"installed": false, "gamePass": true}},
            "custom:t1": {"show": {"favorites": true}},
        }));
    }

    impl Fixture {
        fn new() -> Self {
            let (_, nanos, id) = unique();
            let path = std::env::temp_dir().join(format!("aster-portable-backup-{nanos}-{id}"));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn state(&self, directory: &str) -> AppState {
            let path = self.0.join(directory);
            fs::create_dir(&path).unwrap();
            AppState::load(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn backup_round_trip_keeps_portable_art_and_destination_credentials() {
        let fixture = Fixture::new();
        let original = fixture.state("original");
        fs::create_dir(&original.art_dir()).unwrap();
        let png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/wcAAgAB/WM96V4AAAAASUVORK5CYII=").unwrap();
        let cover = original.art_dir().join("steam_77-cover-1.png");
        fs::write(&cover, &png).unwrap();
        let unowned = fixture.0.join("personal.jpg");
        fs::write(&unowned, b"untouched").unwrap();
        let track_dir = original.art_dir().join("curtain-media").join("a".repeat(40));
        fs::create_dir_all(&track_dir).unwrap();
        let track = track_dir.join(format!("local-{}.ogg", "b".repeat(40)));
        let audio = b"OggS\0\0\0\0portable audio fixture";
        fs::write(&track, audio).unwrap();
        {
            let mut user = original.user.lock().unwrap();
            user.settings.steamgriddb_key = "source-key".into();
            user.accounts.stremio_session = "source-session".into();
            user.settings.language = "it".into();
            user.settings.aster = Some(json!({
                "theme":"light", "showDate":true, "musicFolder":"M:\\private",
                "gameThemeAppMix":false, "gameThemeNormalize":false,
                "keepAwakeForSteamDownloads":false,
                "unknownSecrets":{"token":"source-secret"},
                "gameMedia":{"steam:77":{"curtain":{"brightness":72,"background":cover,
                    "track":{"src":track,"title":"Track","folder":"M:\\private","volume":25}}}}
            }));
            let art = &mut user.meta.entry("steam:77".into()).or_default().art;
            art.cover = vec![cover.to_string_lossy().into_owned()];
            art.square_cover = vec![unowned.to_string_lossy().into_owned()];
            art.hero = vec!["https://images.igdb.com/igdb/image/upload/t_original/fixture.jpg".into()];
        }
        let archived = create(&original, &fixture.0).unwrap();
        assert_eq!((archived.artwork_count, archived.curtain_count, archived.asset_count), (1, 1, 2));
        assert_eq!(discover(&original, None).unwrap().path, archived.path);
        let (mut zip, _) = open(&archived.path).unwrap();
        let mut manifest = String::new();
        zip.by_name(MANIFEST).unwrap().read_to_string(&mut manifest).unwrap();
        assert!(manifest.contains("keepAwakeForDownloads"));
        assert!(!manifest.contains("keepAwakeForSteamDownloads"));
        for private in ["source-key", "source-session", "source-secret", "personal.jpg", "M:\\\\private"] {
            assert!(!manifest.contains(private));
        }
        let next = fixture.state("new-machine");
        {
            let mut user = next.user.lock().unwrap();
            user.settings.steamgriddb_key = "destination-key".into();
            user.accounts.stremio_session = "destination-session".into();
            user.settings.aster = Some(json!({
                "musicFolder":"G:\\Music",
                "keepAwakeForSteamDownloads":true,
                "gameMedia":{"steam:77":{"curtain":{"track":{"kind":"youtube","folder":"obsolete"}}}}
            }));
            let saved = user.meta.entry("steam:77".into()).or_default();
            saved.favorite = true;
            saved.art.square_cover = vec!["existing-square".into()];
            next.save_user_checked(&user).unwrap();
        }
        restore(&next, &archived.path).unwrap();
        let reloaded = AppState::load(next.dir().to_path_buf());
        let user = reloaded.user.lock().unwrap();
        assert_eq!(user.settings.steamgriddb_key, "destination-key");
        assert_eq!(user.accounts.stremio_session, "destination-session");
        assert_eq!(user.settings.language, "it");
        let prefs = user.settings.aster.as_ref().unwrap();
        assert_eq!(prefs["musicFolder"], "G:\\Music");
        assert_eq!(prefs["showDate"], true);
        assert_eq!(prefs["gameThemeAppMix"], false);
        assert_eq!(prefs["gameThemeNormalize"], false);
        assert_eq!(prefs["keepAwakeForDownloads"], false);
        assert!(prefs.get("keepAwakeForSteamDownloads").is_none());
        let restored = &prefs["gameMedia"]["steam:77"]["curtain"]["track"];
        let restored_audio = Path::new(restored["src"].as_str().unwrap());
        assert!(portable_media_file(reloaded.dir(), restored_audio, false).is_some());
        assert_eq!(fs::read(restored_audio).unwrap(), audio);
        assert!(restored.get("folder").is_none() && restored.get("kind").is_none());
        let metadata = &user.meta["steam:77"];
        assert!(metadata.favorite);
        assert_eq!(metadata.art.square_cover, ["existing-square"]);
        let restored_cover = Path::new(&metadata.art.cover[0]);
        assert!(portable_media_file(reloaded.dir(), restored_cover, true).is_some());
        assert_eq!(fs::read(restored_cover).unwrap(), png);
        assert_eq!(fs::read(&cover).unwrap(), png);
        assert_eq!(fs::read(&unowned).unwrap(), b"untouched");
    }

    #[test]
    fn legacy_system_language_backup_preserves_an_explicit_destination_language() {
        let fixture = Fixture::new();
        let source = fixture.state("legacy");
        let destination = fixture.state("destination");
        destination.user.lock().unwrap().settings.language = "fr".into();
        for value in ["", "system"] {
            source.user.lock().unwrap().settings.language = value.into();
            let backup = create(&source, &fixture.0).unwrap();
            restore(&destination, &backup.path).unwrap();
            let restored = AppState::load(destination.dir().to_path_buf());
            assert_eq!(restored.user.lock().unwrap().settings.language, "fr");
        }
    }

    #[test]
    fn restores_reject_invalid_members_and_roll_back_failed_persistence() {
        let fixture = Fixture::new();
        let source = fixture.state("source");
        source.user.lock().unwrap().settings.language = "it".into();
        let info = create(&source, &fixture.0).unwrap();
        let destination = fixture.state("destination");
        fs::create_dir(destination.dir().join("user.json")).unwrap();
        assert!(restore(&destination, &info.path).is_err());
        assert!(destination.user.lock().unwrap().settings.language.is_empty());
        assert_eq!(fs::read_dir(destination.art_dir().join("portable-backups")).unwrap().count(), 0);

        let invalid = fixture.0.join("invalid.zip");
        let mut zip = ZipWriter::new(File::create(&invalid).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let (mut manifest, _) = snapshot(&source, 7).unwrap();
        manifest.assets.push(Asset { name: "0.png".into(), bytes: 4 });
        zip.start_file(MANIFEST, options).unwrap();
        serde_json::to_writer(&mut zip, &manifest).unwrap();
        zip.start_file("../escape.png", options).unwrap();
        zip.write_all(b"nope").unwrap();
        zip.finish().unwrap();
        assert!(restore(&destination, &invalid).is_err());
        assert!(!destination.dir().join("escape.png").exists());
    }
}

