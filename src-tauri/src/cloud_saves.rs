//! Cloud saves of games Aster installed. Before a game starts, saves changed only in the cloud come down; after it closes, saves
//! changed only on this PC go up. When both changed, nothing is touched until the player chooses which copy stays.
//! Nothing in the cloud is ever deleted, and this PC's saves are copied aside before the cloud's
//! files are written over them (cloud_saves_local.rs).
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};

use crate::cloud_saves_local::{self as local, Direction, Synced};
use crate::failure::{self, Code};
use crate::model::Game;
use crate::save_conflict::{self, Choice, Reason, SaveCopy};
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
static GAME_OPERATIONS: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

/// `Resolve` applies the player's choice after a conflict: either way, once.
#[derive(Clone, Copy, PartialEq)]
enum Phase { BeforeLaunch, AfterSession, Manual, Resolve }

/// A conflict found by a sync: what the player is shown of both copies, and the state they were
/// read in, so the choice is applied only to those same copies.
struct Found { local: SaveCopy, cloud: SaveCopy, seen: String }

/// The copy the player keeps: Upload keeps this PC's, Download the cloud's.
struct Resolution { keep: Direction, seen: String }

/// Whether the launch goes on after the saves.
#[derive(PartialEq, Eq)]
pub(crate) enum Start { Go, Cancel }

#[derive(Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SyncOutcome { Synced, Unchanged, Conflict, Unavailable, Busy, Running, Canceled }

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

/// Brings down saves changed only in the cloud, BEFORE_LAUNCH at most: a slow or failed sync never holds
/// the game back. When both copies changed, the player chooses which stays (save_conflict.rs) and the
/// game starts after it, or not at all when the player goes back. `current` turns false when another
/// launch replaced this one.
pub(crate) async fn before_launch(app: &AppHandle, game: &Game, current: impl Fn() -> bool) -> Start {
    if !applies(game) { return Start::Go; }
    let Ok(Some(found)) = tokio::time::timeout(BEFORE_LAUNCH, sync(app, game, Phase::BeforeLaunch)).await else { return Start::Go; };
    match settle(app, game, found, Reason::Launch, current).await {
        Some(_) => Start::Go,
        None => Start::Cancel,
    }
}

/// Asks the player which copy stays and applies it, the same way wherever the conflict was found. The
/// copy written over is kept for good in `Save backups` first. None when the player went back.
async fn settle(app: &AppHandle, game: &Game, found: Found, reason: Reason, current: impl Fn() -> bool) -> Option<SyncOutcome> {
    let keep = match save_conflict::ask(app, &game.id, &game.source, reason, found.local, found.cloud, current).await {
        Choice::Local => Direction::Upload,
        Choice::Cloud => Direction::Download,
        Choice::Cancel => {
            let what = if reason == Reason::Launch { "launch canceled at the save choice" } else { "no choice made" };
            failure::log("INFO", Code::SaveConflictCanceled, &format!("saves {}: {what}, nothing written", game.id));
            return None;
        }
    };
    // A launch and a sync from the menu already hold the game; a choice made after a session takes it
    // now, so it is never applied while the game starts again.
    let _operation = if reason == Reason::Session {
        let Some(operation) = game_operation(&game.id) else {
            failure::log("INFO", Code::SaveConflictChanged, &format!("saves {}: the game is busy again, nothing written", game.id));
            return Some(SyncOutcome::Busy);
        };
        Some(operation)
    } else { None };
    let resolution = Resolution { keep, seen: found.seen };
    let outcome = {
        let _one_at_a_time = RUNNING.lock().await;
        tokio::time::timeout(Duration::from_secs(300), run(app, game, Phase::Resolve, Some(&resolution))).await
            .map_or(SyncOutcome::Unavailable, |(outcome, _)| outcome)
    };
    if matches!(outcome, SyncOutcome::Synced | SyncOutcome::Unchanged) {
        let (code, what) = if keep == Direction::Upload { (Code::SaveConflictKeptLocal, "this PC's copy sent to the cloud") }
            else { (Code::SaveConflictKeptCloud, "the cloud's copy written on this PC") };
        failure::log("INFO", code, &format!("saves {}: {what}", game.id));
    } else {
        failure::warn(Code::SaveConflictFailed, &format!("saves {}: the chosen copy was not applied, both copies left as they were", game.id));
        tell(app, game, "unresolved");
    }
    Some(outcome)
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
    let found = {
        let Ok(_one_at_a_time) = RUNNING.try_lock() else { return SyncOutcome::Busy; };
        if state.running.lock().unwrap_or_else(|error| error.into_inner()).iter().any(|running| running.id == id) {
            return SyncOutcome::Running;
        }
        match tokio::time::timeout(Duration::from_secs(300), run(&app, &game, Phase::Manual, None)).await {
            Ok((_, Some(found))) => found,
            Ok((outcome, None)) => return outcome,
            Err(_) => return SyncOutcome::Unavailable,
        }
    };
    // Both copies changed: the choice opens at once, over the game menu. Other syncs aren't held while
    // the player decides.
    match settle(&app, &game, found, Reason::Manual, || true).await {
        None => SyncOutcome::Canceled,
        Some(outcome @ (SyncOutcome::Synced | SyncOutcome::Unchanged)) => outcome,
        // Not applied: the choice's own warning already told the player, so the menu adds nothing.
        Some(_) => SyncOutcome::Conflict,
    }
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

/// Sends up saves changed only on this PC, once the game has closed. When the cloud changed too, the
/// choice waits for Aster to be in front again (SaveConflict.tsx); starting the game again asks anew.
pub(crate) fn after_session(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();
    let Some(game) = crate::find_game(&state, id).filter(applies) else { return };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // A game can still be writing its last save as its window goes away.
        tokio::time::sleep(Duration::from_secs(5)).await;
        if let Some(found) = sync(&app, &game, Phase::AfterSession).await {
            settle(&app, &game, found, Reason::Session, || true).await;
        }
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

async fn sync(app: &AppHandle, game: &Game, phase: Phase) -> Option<Found> {
    let _one_at_a_time = RUNNING.lock().await;
    // Relaunched within the wait after closing: its saves may be half written. They go up when
    // that session ends.
    if phase == Phase::AfterSession && app.state::<AppState>().running.lock().unwrap_or_else(|error| error.into_inner())
        .iter().any(|running| running.id == game.id) {
        return None;
    }
    run(app, game, phase, None).await.1
}

/// A conflict is returned for the player to choose (nothing is written); with the player's
/// `resolution`, the chosen copy is applied.
async fn run(app: &AppHandle, game: &Game, phase: Phase, resolution: Option<&Resolution>) -> (SyncOutcome, Option<Found>) {
    if game.source == "epic" {
        return epic::sync(app, game, phase, resolution).await;
    }
    let state = app.state::<AppState>();
    let Some(http) = http() else { return (SyncOutcome::Unavailable, None); };
    let account = match crate::external_stores::gog_cloud_account(&state, &game.source_id).await {
        Ok(Some(account)) => account,
        Ok(None) => return (SyncOutcome::Unavailable, None),
        Err(_) => { crate::log::info("cloud saves: GOG session unavailable"); return (SyncOutcome::Unavailable, None); }
    };
    let (client, access, user) = account;
    let locations = match locations(&http, &client, game).await {
        Some(list) if !list.is_empty() => list,
        _ => return (SyncOutcome::Unavailable, None),
    };
    let state_path = state.dir().join(STATE);
    let backups = state.dir().join(BACKUPS);
    let Ok(mut remembered) = local::State::try_read(&state_path) else { return (SyncOutcome::Unavailable, None); };
    let listing = match cloud_list(&http, &user, &client, &access).await {
        Some(list) => list,
        None => { crate::log::info(&format!("cloud saves {}: cloud list unavailable", game.id)); return (SyncOutcome::Unavailable, None); }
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
    let seen: String = plans.iter().map(|plan| format!("{}|{}|{}\n", plan.1, plan.5, plan.3)).collect();
    if let Some(resolution) = resolution {
        if failed || seen != resolution.seen {
            failure::log("INFO", Code::SaveConflictChanged, &format!("saves {}: the saves changed after the choice was shown, nothing written", game.id));
            return (SyncOutcome::Unavailable, None);
        }
        for plan in &mut plans {
            if plan.6 == Direction::Conflict { plan.6 = resolution.keep; }
        }
    }
    if phase != Phase::Resolve && plans.iter().any(|plan| plan.6 == Direction::Conflict) {
        // The player chooses first (save_conflict.rs); nothing is written before, in any folder.
        let local_files: Vec<local::SaveFile> = plans.iter().flat_map(|plan| plan.4.iter().cloned()).collect();
        let times = cloud_times(&http, &user, &client, &access).await;
        let modified = times.and_then(|times| plans.iter()
            .flat_map(|plan| plan.2.iter().map(move |file| format!("{}/{}", plan.0.name, file.path)))
            .filter_map(|name| times.get(&name).copied()).max());
        // GOG stores files compressed: the size it lists isn't the save's, so none is shown.
        let cloud = SaveCopy { modified, bytes: None, files: Some(plans.iter().map(|plan| plan.2.len()).sum()) };
        return (SyncOutcome::Conflict, Some(Found { local: SaveCopy::of(&local_files), cloud, seen }));
    }
    if phase == Phase::Manual && failed { return (SyncOutcome::Unavailable, None); }
    if matches!(phase, Phase::Manual | Phase::Resolve) && plans.iter().any(|plan| matches!(plan.6, Direction::Download | Direction::Upload)) {
        let Some(current) = cloud_list(&http, &user, &client, &access).await else { return (SyncOutcome::Unavailable, None); };
        for (location, _, _, cloud_marker, _, local_marker, direction) in &plans {
            if !matches!(direction, Direction::Download | Direction::Upload) { continue; }
            let Ok(files) = local::list(&location.root) else { return (SyncOutcome::Unavailable, None); };
            if marker(&gog_files(&current, &location.name)) != *cloud_marker || local::fingerprint(&files) != *local_marker {
                if phase == Phase::Resolve {
                    failure::log("INFO", Code::SaveConflictChanged, &format!("saves {}: the saves changed after the choice was shown, nothing written", game.id));
                } else {
                    crate::log::info(&format!("cloud saves {}: the saves changed while syncing, nothing written", game.id));
                }
                return (SyncOutcome::Unavailable, None);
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
            (Direction::Download, Phase::BeforeLaunch | Phase::Manual | Phase::Resolve) if !cloud.is_empty() => {
                let at = crate::model::now();
                // A copy the player chose to replace is kept for good; a plain sync keeps the newest five.
                let kept = if phase == Phase::Resolve {
                    local::keep_aside(&location.root, &backups, &game.id, "local", at, &files).map(|_| ())
                } else { local::back_up(&location.root, &backups, &key, at).map(|_| ()) };
                if let Err(error) = kept {
                    if phase == Phase::Resolve {
                        failure::warn(Code::SaveBackupFailed, &format!("saves {}: this PC's copy not kept, nothing downloaded ({})", game.id, error.kind()));
                    }
                    crate::log::warn(&format!("cloud saves {}: backup failed, nothing downloaded ({error})", game.id));
                    failed = true;
                    continue;
                }
                if phase == Phase::Resolve && !files.is_empty() {
                    failure::log("INFO", Code::SaveBackupKept, &format!("saves {}: this PC's copy kept in Save backups before the cloud's", game.id));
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
            (Direction::Upload, Phase::AfterSession | Phase::Manual | Phase::Resolve) if !files.is_empty() => {
                if phase == Phase::Resolve && !cloud.is_empty() {
                    if let Err(error) = keep_cloud_copy(&http, (&user, &client, &access), &location, &cloud, state.dir(), &backups, &game.id).await {
                        failure::warn(Code::SaveBackupFailed, &format!("saves {}: the cloud's copy not kept, nothing uploaded ({error})", game.id));
                        failed = true;
                        continue;
                    }
                    failure::log("INFO", Code::SaveBackupKept, &format!("saves {}: the cloud's copy kept in Save backups before this PC's", game.id));
                }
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
            // A conflict never gets here: it is asked above, and the choice replaces it.
            _ => None,
        };
        if let Some(synced) = done {
            remembered.0.insert(key, synced);
            if remembered.save(&state_path).is_err() { crate::log::warn("cloud saves: state not saved"); failed = true; }
        }
    }
    (if failed { SyncOutcome::Unavailable }
    else if changed { SyncOutcome::Synced }
    else { SyncOutcome::Unchanged }, None)
}

/// When each file was stored in the cloud, as GOG lists it (Unix seconds, UTC), by its full name.
async fn cloud_times(http: &reqwest::Client, user: &str, client: &str, access: &str) -> Option<std::collections::BTreeMap<String, i64>> {
    let response = http.get(format!("{STORAGE}/{user}/{client}")).bearer_auth(access)
        .header("Accept", "application/json").send().await.ok()?;
    let body: Value = response.error_for_status().ok()?.json().await.ok()?;
    Some(body.as_array()?.iter().filter_map(|item| Some((
        item.get("name")?.as_str()?.to_owned(),
        utc_stamp(item.get("last_modified")?.as_str()?)?,
    ))).collect())
}

/// "2026-12-21T10:04:05", with or without fractions and a UTC mark, as Unix seconds.
fn utc_stamp(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 19 || bytes[4] != b'-' || bytes[7] != b'-' || !matches!(bytes[10], b'T' | b' ') || bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    // Not a slice by position: a date with a letter of several bytes across that point would stop
    // the whole save job instead of being refused like any other malformed date.
    let tail = text.get(19..)?;
    let tail = tail.strip_suffix('Z').or_else(|| tail.strip_suffix("+00:00")).unwrap_or(tail);
    if !(tail.is_empty() || tail.strip_prefix('.').is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))) {
        return None;
    }
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<u32>().ok();
    let month = time::Month::try_from(u8::try_from(number(5..7)?).ok()?).ok()?;
    let date = time::Date::from_calendar_date(i32::try_from(number(0..4)?).ok()?, month, u8::try_from(number(8..10)?).ok()?).ok()?;
    let when = date.with_hms(u8::try_from(number(11..13)?).ok()?, u8::try_from(number(14..16)?).ok()?, u8::try_from(number(17..19)?).ok()?).ok()?;
    Some(when.assume_utc().unix_timestamp())
}

/// A folder Aster made for one job, removed with what it holds when the job ends.
struct TemporaryFolder(PathBuf);

impl Drop for TemporaryFolder {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

/// Copies the cloud's files of a folder into `Save backups` before this PC's are sent over them.
async fn keep_cloud_copy(http: &reqwest::Client, (user, client, access): (&str, &str, &str), location: &Location,
    cloud: &[CloudFile], data: &Path, backups: &Path, game: &str,
) -> Result<(), String> {
    let mut nonce = [0; 8];
    getrandom::getrandom(&mut nonce).map_err(|_| "could not stage save")?;
    let work = TemporaryFolder(data.join(format!(".gog-save-{:016x}", u64::from_le_bytes(nonce))));
    std::fs::create_dir(&work.0).map_err(|_| "could not stage save")?;
    download_into(http, user, client, access, &location.name, &work.0, cloud).await?;
    let files = local::list(&work.0).map_err(|_| "could not read the copy")?;
    local::keep_aside(&work.0, backups, game, "cloud", crate::model::now(), &files).map_err(|error| error.kind().to_string())?;
    Ok(())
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

pub(crate) enum Known { Documents, SavedGames, Local, LocalLow, Roaming, Profile }

pub(crate) fn known(which: Known) -> Option<PathBuf> {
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
    download_into(http, user, client, access, &location.name, &location.root, cloud).await
}

/// `download`, from the cloud folder `folder` into `root`.
async fn download_into(http: &reqwest::Client, user: &str, client: &str, access: &str, folder: &str, root: &Path, cloud: &[CloudFile]) -> Result<usize, String> {
    let mut total = 0u64;
    let mut staged_files = Vec::new();
    for file in cloud {
        let relative = local::safe_relative(&file.path).ok_or("unsafe path")?;
        let mut response = http.get(file_url(user, client, folder, &file.path)).bearer_auth(access).send().await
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
        let target = root.join(&relative);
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
    fn cloud_times_read_utc_and_nothing_else() {
        assert_eq!(utc_stamp("1970-01-01T00:00:00"), Some(0));
        assert_eq!(utc_stamp("2026-12-21T10:04:05.123456"), utc_stamp("2026-12-21T10:04:05Z"));
        assert_eq!(utc_stamp("2026-12-21T10:04:05+00:00"), Some(1_797_847_445));
        for bad in ["", "2026-12-21", "2026-13-01T00:00:00", "2026-12-21T10:04:05+01:00", "2026-12-21T10:04:05.x"] {
            assert_eq!(utc_stamp(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_malformed_date_with_other_alphabets_is_refused_not_fatal() {
        // The letter sits across the point where the seconds end; this used to stop the save job.
        for bad in ["2026-12-21T10:04:0é", "2026-12-21T10:04:0é.5", "2026-12-21T10:04:05é", "2026-12-21T10:04:05.é",
            "2026-12-21T10:04:05Zé", "20é6-12-21T10:04:05", "日本語日本語日本語日", "2026-12-21T10:04:0\u{1F600}"] {
            assert_eq!(utc_stamp(bad), None, "{bad}");
        }
    }

    #[test]
    fn cloud_urls_encode_each_part() {
        assert_eq!(file_url("1", "2", "saves", "slot 1/a.sav"), "https://cloudstorage.gog.com/v1/1/2/saves/slot%201/a.sav");
    }
}
