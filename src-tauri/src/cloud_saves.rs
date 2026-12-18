//! Cloud saves of games Aster installed. Before a game starts, saves changed only in the cloud come down; after it closes, saves
//! changed only on this PC go up. When both changed, nothing is touched and the player is told.
//! Nothing in the cloud is ever deleted, and this PC's saves are copied aside before the cloud's
//! files are written over them (cloud_saves_local.rs).
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};

use crate::cloud_saves_local::{self as local, Direction, Synced};
use crate::model::Game;
use crate::store::AppState;

#[path = "cloud_saves_epic.rs"]
mod epic;

const STATE: &str = "cloud_saves.json";
const BACKUPS: &str = "Save backups";
const STORAGE: &str = "https://cloudstorage.gog.com/v1";
/// GOG lists this hash for an entry that holds no file.
const EMPTY_ENTRY: &str = "aadd86936a80ee8a369579c3926f1b3c";
const MAX_FILE: usize = 256 << 20;
const MAX_TOTAL: u64 = 500 << 20;
/// How long a game's start may wait for its saves.
pub(crate) const BEFORE_LAUNCH: Duration = Duration::from_secs(25);
static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static TOLD: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
static GAME_OPERATIONS: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

#[derive(Clone, Copy, PartialEq)]
enum Phase { BeforeLaunch, AfterSession, Manual }

#[derive(Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SyncOutcome { Synced, Unchanged, Conflict, Unavailable, Busy, Running }

/// Keeps manual sync and a launch of the same game from overlapping.
pub(crate) struct GameOperation(String);

pub(crate) fn game_operation(id: &str) -> Option<GameOperation> {
    let mut active = GAME_OPERATIONS.lock().unwrap_or_else(|error| error.into_inner());
    active.insert(id.to_owned()).then(|| GameOperation(id.to_owned()))
}

impl Drop for GameOperation {
    fn drop(&mut self) {
        GAME_OPERATIONS.lock().unwrap_or_else(|error| error.into_inner()).remove(&self.0);
    }
}

/// A save folder GOG keeps for a game: its name in the cloud and where it is on this PC.
struct Location { name: String, root: PathBuf }

/// One file in the cloud: path inside its folder and GOG's md5 of what it stores.
struct CloudFile { path: String, hash: String }

pub(crate) fn applies(game: &Game) -> bool {
    game.managed_install && game.installed && game.install_dir.is_some() && !game.source_id.is_empty()
        && match game.source.as_str() {
            "gog" => game.source_id.bytes().all(|b| b.is_ascii_digit()),
            "epic" => true,
            _ => false,
        }
}

/// Brings down saves changed only in the cloud. Never stops the game from starting: the caller
/// gives it BEFORE_LAUNCH at most.
pub(crate) async fn before_launch(app: &AppHandle, game: &Game) {
    if applies(game) { sync(app, game, Phase::BeforeLaunch).await; }
}

#[tauri::command]
pub(crate) async fn cloud_saves_available(app: AppHandle, id: String) -> bool {
    let state = app.state::<AppState>();
    let Some(game) = crate::find_game(&state, &id).filter(applies) else { return false; };
    tokio::time::timeout(BEFORE_LAUNCH, async {
        if game.source == "epic" { return epic::available(&app, &game).await; }
        let Some(http) = http() else { return false; };
        let Ok(Some((client, _, _))) = crate::external_stores::gog_cloud_account(&state, &game.source_id).await else {
            return false;
        };
        locations(&http, &client, &game).await.is_some_and(|locations| !locations.is_empty())
    }).await.unwrap_or(false)
}

#[tauri::command]
pub(crate) async fn sync_cloud_saves(app: AppHandle, id: String) -> SyncOutcome {
    let state = app.state::<AppState>();
    let Some(game) = crate::find_game(&state, &id).filter(applies) else { return SyncOutcome::Unavailable; };
    let Some(_game) = game_operation(&id) else { return SyncOutcome::Busy; };
    let Ok(_one_at_a_time) = RUNNING.try_lock() else { return SyncOutcome::Busy; };
    if state.running.lock().unwrap_or_else(|error| error.into_inner()).iter().any(|running| running.id == id) {
        return SyncOutcome::Running;
    }
    tokio::time::timeout(Duration::from_secs(300), sync_locked(&app, &game, Phase::Manual))
        .await.unwrap_or(SyncOutcome::Unavailable)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EpicCloudObservation {
    local_files: usize,
    cloud_has_manifest: bool,
    cloud_bundle_verified: bool,
}

/// Check Epic cloud permissions without launching the game or changing either save copy.
#[tauri::command]
pub(crate) async fn qa_epic_cloud_observe(app: AppHandle, id: String, read_bundle: Option<bool>) -> Result<Option<EpicCloudObservation>, String> {
    if crate::isolated_data_dir().is_none()
        || !std::env::args_os().any(|arg| arg == "--isolated-qa")
        || !std::env::args_os().any(|arg| arg == "--qa-epic-cloud")
    {
        return Err("Available only in an isolated cloud test".into());
    }
    let state = app.state::<AppState>();
    let game = crate::find_game(&state, &id).filter(|game| applies(game) && game.source == "epic")
        .ok_or("Choose a game installed by Aster from Epic")?;
    tokio::time::timeout(BEFORE_LAUNCH, async {
        let _one_at_a_time = RUNNING.lock().await;
        epic::observe(&app, &game, read_bundle.unwrap_or(false)).await
    }).await.map_err(|_| "Epic cloud check timed out")?
}

/// Sends up saves changed only on this PC, once the game has closed.
pub(crate) fn after_session(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();
    let Some(game) = crate::find_game(&state, id).filter(applies) else { return };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // A game can still be writing its last save as its window goes away.
        tokio::time::sleep(Duration::from_secs(5)).await;
        sync(&app, &game, Phase::AfterSession).await;
    });
}

fn http() -> Option<reqwest::Client> {
    reqwest::Client::builder().https_only(true).timeout(Duration::from_secs(60))
        .user_agent("Aster/0.1 (game launcher)").build().ok()
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Notice<'a> { game_id: &'a str, name: &'a str, outcome: &'a str, store: &'a str }

fn tell(app: &AppHandle, game: &Game, outcome: &str) {
    let _ = app.emit("cloud-saves", Notice { game_id: &game.id, name: &game.name, outcome, store: &game.source });
}

async fn sync(app: &AppHandle, game: &Game, phase: Phase) {
    let _one_at_a_time = RUNNING.lock().await;
    // Relaunched within the wait after closing: its saves may be half written. They go up when
    // that session ends.
    if phase == Phase::AfterSession && app.state::<AppState>().running.lock().unwrap_or_else(|error| error.into_inner())
        .iter().any(|running| running.id == game.id) {
        return;
    }
    sync_locked(app, game, phase).await;
}

async fn sync_locked(app: &AppHandle, game: &Game, phase: Phase) -> SyncOutcome {
    if game.source == "epic" {
        return epic::sync(app, game, phase).await;
    }
    let state = app.state::<AppState>();
    let Some(http) = http() else { return SyncOutcome::Unavailable; };
    let account = match crate::external_stores::gog_cloud_account(&state, &game.source_id).await {
        Ok(Some(account)) => account,
        Ok(None) => return SyncOutcome::Unavailable,
        Err(_) => { crate::log::info("cloud saves: GOG session unavailable"); return SyncOutcome::Unavailable; }
    };
    let (client, access, user) = account;
    let locations = match locations(&http, &client, game).await {
        Some(list) if !list.is_empty() => list,
        _ => return SyncOutcome::Unavailable,
    };
    let state_path = state.dir().join(STATE);
    let backups = state.dir().join(BACKUPS);
    let Ok(mut remembered) = local::State::try_read(&state_path) else { return SyncOutcome::Unavailable; };
    let listing = match cloud_list(&http, &user, &client, &access).await {
        Some(list) => list,
        None => { crate::log::info(&format!("cloud saves {}: cloud list unavailable", game.id)); return SyncOutcome::Unavailable; }
    };
    let mut plans = Vec::new();
    let mut failed = false;
    for location in locations {
        let identity = format!("{user}\0{}\0{}", location.name, location.root.display());
        let key = format!("{}|gog-{:x}", game.id, Sha256::digest(identity.as_bytes()));
        let cloud = gog_files(&listing, &location.name);
        let cloud_marker = marker(&cloud);
        let files = match epic::check_save_target(&location.root).and_then(|_| local::list(&location.root)) {
            Ok(files) => files,
            Err(_) => { failed = true; continue; }
        };
        let local_marker = local::fingerprint(&files);
        let direction = local::direction(remembered.0.get(&key), &local_marker, files.is_empty(), &cloud_marker, cloud.is_empty());
        plans.push((location, key, cloud, cloud_marker, files, local_marker, direction));
    }
    if phase == Phase::Manual {
        if plans.iter().any(|plan| plan.6 == Direction::Conflict) {
            tell(app, game, "conflict");
            return SyncOutcome::Conflict;
        }
        if failed { return SyncOutcome::Unavailable; }
        if plans.iter().any(|plan| matches!(plan.6, Direction::Download | Direction::Upload)) {
            let Some(current) = cloud_list(&http, &user, &client, &access).await else { return SyncOutcome::Unavailable; };
            for (location, _, _, cloud_marker, _, local_marker, direction) in &plans {
                if !matches!(direction, Direction::Download | Direction::Upload) { continue; }
                let Ok(files) = local::list(&location.root) else { return SyncOutcome::Unavailable; };
                if marker(&gog_files(&current, &location.name)) != *cloud_marker || local::fingerprint(&files) != *local_marker {
                    tell(app, game, "conflict");
                    return SyncOutcome::Conflict;
                }
            }
        }
    }
    let mut changed = false;
    for (location, key, cloud, cloud_marker, files, local_marker, direction) in plans {
        let done = match (direction, phase) {
            (Direction::Nothing, _) => {
                if remembered.0.get(&key).is_none() && !(files.is_empty() && cloud.is_empty()) {
                    Some(Synced { local: local_marker, cloud: cloud_marker, at: crate::model::now() })
                } else { None }
            }
            (Direction::Download, Phase::BeforeLaunch | Phase::Manual) if !cloud.is_empty() => {
                let at = crate::model::now();
                if let Err(error) = local::back_up(&location.root, &backups, &key, at) {
                    crate::log::warn(&format!("cloud saves {}: backup failed, nothing downloaded ({error})", game.id));
                    failed = true;
                    continue;
                }
                match download(&http, &user, &client, &access, &location, &cloud).await {
                    Ok(count) => {
                        crate::log::info(&format!("cloud saves {}: {count} files from the cloud", game.id));
                        tell(app, game, "downloaded");
                        changed = true;
                        local::list(&location.root).ok().map(|now| Synced { local: local::fingerprint(&now), cloud: cloud_marker, at })
                    }
                    Err(error) => { crate::log::warn(&format!("cloud saves {}: download stopped ({error})", game.id)); failed = true; None }
                }
            }
            (Direction::Upload, Phase::AfterSession | Phase::Manual) if !files.is_empty() => {
                match upload(&http, &user, &client, &access, &location, &files, &cloud).await {
                    Ok(count) => {
                        crate::log::info(&format!("cloud saves {}: {count} files to the cloud", game.id));
                        if count > 0 { tell(app, game, "uploaded"); changed = true; }
                        let after = cloud_list(&http, &user, &client, &access).await.map(|list| marker(&gog_files(&list, &location.name)));
                        failed |= after.is_none();
                        after.map(|cloud| Synced { local: local_marker, cloud, at: crate::model::now() })
                    }
                    Err(error) => { crate::log::warn(&format!("cloud saves {}: upload stopped ({error})", game.id)); failed = true; None }
                }
            }
            (Direction::Conflict, _) => {
                // Told once per state of the two sides, not at every launch.
                let seen = format!("{key}|{local_marker}|{cloud_marker}");
                if TOLD.lock().unwrap_or_else(|e| e.into_inner()).insert(seen) {
                    crate::log::info(&format!("cloud saves {}: this PC and the cloud both changed, nothing synced", game.id));
                    tell(app, game, "conflict");
                }
                None
            }
            _ => None,
        };
        if let Some(synced) = done {
            remembered.0.insert(key, synced);
            if remembered.save(&state_path).is_err() { crate::log::warn("cloud saves: state not saved"); failed = true; }
        }
    }
    if failed { SyncOutcome::Unavailable }
    else if changed { SyncOutcome::Synced }
    else { SyncOutcome::Unchanged }
}

fn gog_files(listing: &[(String, String)], folder: &str) -> Vec<CloudFile> {
    let prefix = format!("{folder}/");
    listing.iter().filter_map(|(name, hash)| {
        let path = name.strip_prefix(&prefix)?;
        (hash != EMPTY_ENTRY && local::safe_relative(path).is_some()).then(|| CloudFile { path: path.to_owned(), hash: hash.clone() })
    }).collect()
}

/// The game's save folders from GOG's configuration for it, resolved on this PC.
async fn locations(http: &reqwest::Client, client: &str, game: &Game) -> Option<Vec<Location>> {
    let url = format!("https://remote-config.gog.com/components/galaxy_client/clients/{client}?component_version=2.0.45");
    let config: Value = http.get(url).send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
    let storage = config.pointer("/content/Windows/cloudStorage")?;
    if storage.get("enabled").and_then(Value::as_bool) != Some(true) { return Some(Vec::new()); }
    let install = PathBuf::from(game.install_dir.as_deref()?);
    let listed = storage.get("locations").and_then(Value::as_array).cloned().unwrap_or_default();
    let raw: Vec<(String, String)> = if listed.is_empty() {
        vec![("__default".into(), format!("<?APPLICATION_DATA_LOCAL?>/GOG.com/Galaxy/Applications/{client}/Storage/Shared/Files"))]
    } else {
        listed.iter().filter_map(|item| Some((item.get("name")?.as_str()?.to_owned(), item.get("location")?.as_str()?.to_owned()))).collect()
    };
    Some(raw.into_iter().filter(|(name, _)| local::safe_relative(name).is_some() && !name.contains(['/', '\\']))
        .filter_map(|(name, path)| Some(Location { root: resolve(&path, &install)?, name })).collect())
}

/// A GOG location on this PC. Only folders inside the user's profile or the game's own folder.
fn resolve(template: &str, install: &Path) -> Option<PathBuf> {
    let (head, rest) = match template.strip_prefix("<?") {
        Some(inner) => inner.split_once("?>")?,
        None => return None,
    };
    let base = match head {
        "INSTALL" => install.to_owned(),
        "DOCUMENTS" => known(Known::Documents)?,
        "SAVED_GAMES" => known(Known::SavedGames)?,
        "APPLICATION_DATA_LOCAL" => known(Known::Local)?,
        "APPLICATION_DATA_LOCAL_LOW" => known(Known::LocalLow)?,
        "APPLICATION_DATA_ROAMING" => known(Known::Roaming)?,
        _ => return None,
    };
    if rest.contains("<?") { return None; }
    let full = match local::safe_relative(rest) { Some(inner) => base.join(inner), None if rest.trim_matches(['/', '\\']).is_empty() => base, None => return None };
    let profile = known(Known::Profile)?;
    (full.starts_with(&profile) || full.starts_with(install)).then_some(full)
}

enum Known { Documents, SavedGames, Local, LocalLow, Roaming, Profile }

fn known(which: Known) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        use windows_sys::Win32::{System::Com::CoTaskMemFree, UI::Shell::*};
        let id = match which {
            Known::Documents => &FOLDERID_Documents,
            Known::SavedGames => &FOLDERID_SavedGames,
            Known::Local => &FOLDERID_LocalAppData,
            Known::LocalLow => &FOLDERID_LocalAppDataLow,
            Known::Roaming => &FOLDERID_RoamingAppData,
            Known::Profile => &FOLDERID_Profile,
        };
        let mut raw = std::ptr::null_mut();
        let ok = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) } == 0;
        let path = (ok && !raw.is_null()).then(|| {
            let len = (0..).take_while(|&i| unsafe { *raw.add(i) } != 0).count();
            PathBuf::from(OsString::from_wide(unsafe { std::slice::from_raw_parts(raw, len) }))
        });
        unsafe { CoTaskMemFree(raw as _) };
        path
    }
    #[cfg(not(windows))]
    { let _ = which; None }
}

/// Every file GOG keeps for this game (all folders), as (name, md5).
async fn cloud_list(http: &reqwest::Client, user: &str, client: &str, access: &str) -> Option<Vec<(String, String)>> {
    let response = http.get(format!("{STORAGE}/{user}/{client}")).bearer_auth(access)
        .header("Accept", "application/json").send().await.ok()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND { return Some(Vec::new()); }
    let body: Value = response.error_for_status().ok()?.json().await.ok()?;
    let items = body.as_array()?;
    Some(items.iter().filter_map(|item| Some((item.get("name")?.as_str()?.to_owned(), item.get("hash")?.as_str()?.to_ascii_lowercase()))).collect())
}

/// One value for what the cloud holds in a folder.
fn marker(files: &[CloudFile]) -> String {
    let mut pairs: Vec<String> = files.iter().map(|file| format!("{}\0{}", file.path, file.hash)).collect();
    pairs.sort();
    let mut hash = Md5::new();
    for pair in &pairs { hash.update(pair.as_bytes()); hash.update(b"\n"); }
    hash.hex()
}

/// What a URL path keeps as it is, like the reference client (Python's quote): letters, digits and `._-~`.
const PATH_PART: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC.remove(b'.').remove(b'-').remove(b'_').remove(b'~');

fn file_url(user: &str, client: &str, folder: &str, path: &str) -> String {
    let encoded: Vec<String> = path.split('/').map(|part| percent_encoding::utf8_percent_encode(part, PATH_PART).to_string()).collect();
    format!("{STORAGE}/{user}/{client}/{}/{}", percent_encoding::utf8_percent_encode(folder, PATH_PART), encoded.join("/"))
}

/// Writes the cloud's files over this PC's ones, each through a temporary file. Files only on
/// this PC stay.
async fn download(http: &reqwest::Client, user: &str, client: &str, access: &str, location: &Location, cloud: &[CloudFile]) -> Result<usize, String> {
    let mut total = 0u64;
    let mut staged_files = Vec::new();
    for file in cloud {
        let relative = local::safe_relative(&file.path).ok_or("unsafe path")?;
        let mut response = http.get(file_url(user, client, &location.name, &file.path)).bearer_auth(access).send().await
            .and_then(reqwest::Response::error_for_status).map_err(|_| "file unavailable")?;
        let gzipped = response.headers().get("content-encoding").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("gzip"));
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "file unavailable")? {
            if data.len() + chunk.len() > MAX_FILE { return Err("file too large".into()); }
            data.extend_from_slice(&chunk);
        }
        if Md5::digest(&data) != file.hash { return Err("cloud file changed or is damaged".into()); }
        let content = if gzipped || data.starts_with(&[0x1f, 0x8b]) { gunzip(&data)? } else { data };
        total += content.len() as u64;
        if total > MAX_TOTAL { return Err("saves too large".into()); }
        let target = location.root.join(&relative);
        epic::check_save_target(&target).map_err(|_| "unsafe save destination")?;
        if let Some(parent) = target.parent() { std::fs::create_dir_all(parent).map_err(|_| "folder not writable")?; }
        let mut nonce = [0; 8];
        getrandom::getrandom(&mut nonce).map_err(|_| "could not stage save")?;
        let temp = target.with_file_name(format!(".aster-download-{:016x}.tmp", u64::from_le_bytes(nonce)));
        let mut staged = std::fs::OpenOptions::new().create_new(true).write(true).open(&temp).map_err(|_| "could not stage save")?;
        staged_files.push((GogTemporarySave(temp), target));
        staged.write_all(&content).and_then(|_| staged.sync_all()).map_err(|_| "could not stage save")?;
    }
    // A failed download leaves all save files untouched. An I/O error during replacement
    // leaves the caller's independent backup available.
    for (temporary, target) in &staged_files {
        epic::check_save_target(target).and_then(|_| std::fs::rename(&temporary.0, target))
            .map_err(|_| "file not writable")?;
    }
    Ok(cloud.len())
}

struct GogTemporarySave(PathBuf);

impl Drop for GogTemporarySave {
    fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); }
}

/// Sends this PC's files that differ from the cloud's. Nothing in the cloud is deleted.
async fn upload(http: &reqwest::Client, user: &str, client: &str, access: &str, location: &Location,
    files: &[local::SaveFile], cloud: &[CloudFile],
) -> Result<usize, String> {
    let total: u64 = files.iter().map(|file| file.bytes).sum();
    if total > MAX_TOTAL { return Err("saves too large".into()); }
    let mut sent = 0;
    for file in files {
        let path = location.root.join(local::safe_relative(&file.path).ok_or("unsafe path")?);
        epic::check_save_target(&path).map_err(|_| "unsafe save path")?;
        let data = std::fs::read(path).map_err(|_| "file unreadable")?;
        let packed = gzip(&data);
        let hash = Md5::digest(&packed);
        if cloud.iter().any(|item| item.path == file.path && item.hash == hash) { continue; }
        let modified = time::OffsetDateTime::from_unix_timestamp(file.modified).ok().map(|d| format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}+00:00",
            d.year(), u8::from(d.month()), d.day(), d.hour(), d.minute(), d.second())).ok_or("bad time")?;
        http.put(file_url(user, client, &location.name, &file.path)).bearer_auth(access)
            .header("Content-Encoding", "gzip").header("Etag", &hash).header("X-Object-Meta-LocalLastModified", modified)
            .body(packed).send().await.and_then(reqwest::Response::error_for_status).map_err(|_| "upload refused")?;
        sent += 1;
    }
    Ok(sent)
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::GzBuilder::new().mtime(0).write(Vec::new(), flate2::Compression::new(6));
    let _ = encoder.write_all(data);
    encoder.finish().unwrap_or_default()
}

fn gunzip(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(data).take(MAX_FILE as u64 + 1).read_to_end(&mut out).map_err(|_| "file damaged")?;
    if out.len() > MAX_FILE { return Err("file too large".into()); }
    Ok(out)
}

/// MD5, which GOG's cloud uses to name file contents (RFC 1321).
struct Md5 { state: [u32; 4], buffer: Vec<u8>, length: u64 }

impl Md5 {
    fn new() -> Self { Self { state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476], buffer: Vec::new(), length: 0 } }
    fn digest(data: &[u8]) -> String { let mut hash = Self::new(); hash.update(data); hash.hex() }
    fn update(&mut self, data: &[u8]) {
        self.length = self.length.wrapping_add(data.len() as u64);
        self.buffer.extend_from_slice(data);
        let whole = self.buffer.len() / 64 * 64;
        let blocks: Vec<u8> = self.buffer.drain(..whole).collect();
        for block in blocks.chunks(64) { self.block(block); }
    }
    fn hex(mut self) -> String {
        let bits = self.length.wrapping_mul(8);
        let mut tail = std::mem::take(&mut self.buffer);
        tail.push(0x80);
        while tail.len() % 64 != 56 { tail.push(0); }
        tail.extend_from_slice(&bits.to_le_bytes());
        for block in tail.chunks(64) { self.block(block); }
        self.state.iter().flat_map(|word| word.to_le_bytes()).map(|b| format!("{b:02x}")).collect()
    }
    fn block(&mut self, block: &[u8]) {
        const S: [u32; 64] = [7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
            4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21];
        let m: Vec<u32> = block.chunks(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
        let [mut a, mut b, mut c, mut d] = self.state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let k = ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32;
            let sum = a.wrapping_add(f).wrapping_add(k).wrapping_add(m[g]);
            a = d; d = c; c = b;
            b = b.wrapping_add(sum.rotate_left(S[i]));
        }
        self.state = [self.state[0].wrapping_add(a), self.state[1].wrapping_add(b), self.state[2].wrapping_add(c), self.state[3].wrapping_add(d)];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_the_rfc_vectors() {
        assert_eq!(Md5::digest(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(Md5::digest(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(Md5::digest(b"message digest"), "f96b697d7cb7938d525a2f31aaf161d0");
        assert_eq!(Md5::digest(b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"), "57edf4a22be3c955ac49da2e2107b67a");
    }

    #[test]
    fn gzip_round_trips_and_is_stable() {
        let data = b"save data ".repeat(100);
        assert_eq!(gunzip(&gzip(&data)).unwrap(), data);
        assert_eq!(gzip(&data), gzip(&data));
    }

    #[test]
    fn locations_resolve_only_inside_the_profile_or_the_game() {
        let install = PathBuf::from(r"E:\Games\Aster\gog\1207664643");
        assert_eq!(resolve("<?INSTALL?>/saves", &install), Some(install.join("saves")));
        assert_eq!(resolve("<?INSTALL?>/../other", &install), None);
        assert_eq!(resolve("<?UNKNOWN?>/x", &install), None);
        assert_eq!(resolve(r"C:\Windows", &install), None);
    }

    #[test]
    fn cloud_urls_encode_each_part() {
        assert_eq!(file_url("1", "2", "saves", "slot 1/a.sav"), "https://cloudstorage.gog.com/v1/1/2/saves/slot%201/a.sav");
    }
}
