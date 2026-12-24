//! When this PC and the cloud both changed a game's saves, the player chooses which copy stays: on the
//! finestra d'avvio before a launch, at once for a sync from the game menu, and over Aster once a game
//! has closed. Aster never picks one itself, and keeps the copy that is written over in its data folder
//! first (`Save backups`), where the player can take it back.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use crate::cloud_saves_local::{self as local, SaveFile};
use crate::failure::{self, Code};
use crate::store::AppState;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Choice { Local, Cloud, Cancel }

#[path = "save_conflict_steam.rs"]
mod steam_launch;
pub(crate) use steam_launch::before_steam_launch;

/// The save the player chose before this Steam launch, for Steam's own conflict window. Given once.
#[tauri::command]
pub(crate) fn steam_save_chosen(id: String) -> Option<Choice> {
    steam_launch::chosen(id)
}

/// What Aster could read of one copy. What it couldn't read stays empty and is shown as unavailable.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveCopy { pub modified: Option<i64>, pub bytes: Option<u64>, pub files: Option<usize> }

impl SaveCopy {
    pub(crate) fn of(files: &[SaveFile]) -> Self {
        let (bytes, modified, count) = local::summary(files);
        Self { modified, bytes: Some(bytes), files: Some(count) }
    }
}

/// When the conflict was found. It decides where the choice is shown: a launch's on the finestra d'avvio,
/// a sync from the game menu at once, and one found after a game closed only once Aster is in front again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Reason { Launch, Manual, Session }

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Question {
    ask: u64, game_id: String, store: String, reason: Reason, local: SaveCopy, cloud: SaveCopy,
    /// Some of this PC's saves are in folders Aster can't copy: the confirmation says so.
    local_partial: bool,
    /// The choices whose overwritten copy can't be kept. Confirming one of them goes on without a copy,
    /// and the confirmation says so first.
    no_copy: Vec<Choice>,
    /// The copy being kept now, after the player confirmed: the choice stays on screen and says so.
    working: Option<Choice>,
}

impl Question {
    fn new(game_id: &str, store: &str, reason: Reason, local: SaveCopy, cloud: SaveCopy) -> Self {
        Self { ask: ASKS.fetch_add(1, Ordering::Relaxed), game_id: game_id.to_owned(), store: store.to_owned(), reason, local, cloud,
            local_partial: false, no_copy: Vec::new(), working: None }
    }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Notice<'a> { ask: u64, question: Option<&'a Question> }

struct Pending { question: Question, answer: tokio::sync::oneshot::Sender<Choice> }

/// Questions still waiting for the player, oldest first. A game has one at most.
static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());
static ASKS: AtomicU64 = AtomicU64::new(1);

fn pending() -> std::sync::MutexGuard<'static, Vec<Pending>> {
    PENDING.lock().unwrap_or_else(|error| error.into_inner())
}

/// Shows the choice and waits for it. A newer question for the same game cancels this one, and so does
/// `current` turning false (a launch replaced by another one).
pub(crate) async fn ask(app: &AppHandle, game_id: &str, store: &str, reason: Reason, local: SaveCopy, cloud: SaveCopy, current: impl Fn() -> bool) -> Choice {
    let question = Question::new(game_id, store, reason, local, cloud);
    let choice = open(app, &question, current).await;
    close(app, question.ask);
    choice
}

/// Takes the question off the screen.
fn close(app: &AppHandle, ask: u64) {
    let _ = app.emit("save-conflict", Notice { ask, question: None });
}

/// Keeps an answered question on screen while the copy on `side` is being kept, until `close`.
fn show_copying(app: &AppHandle, question: &Question, side: Choice) {
    let shown = Question { working: Some(side), ..question.clone() };
    let _ = app.emit("save-conflict", Notice { ask: shown.ask, question: Some(&shown) });
}

/// `ask`, leaving the answered question on screen: the caller closes it once the choice is applied.
async fn open(app: &AppHandle, question: &Question, current: impl Fn() -> bool) -> Choice {
    let (ask, game_id, reason) = (question.ask, question.game_id.as_str(), question.reason);
    let (answer, mut chosen) = tokio::sync::oneshot::channel();
    let replaced: Vec<Pending> = {
        let mut queue = pending();
        let (same, others): (Vec<Pending>, Vec<Pending>) = std::mem::take(&mut *queue).into_iter().partition(|item| item.question.game_id == game_id);
        *queue = others;
        queue.push(Pending { question: question.clone(), answer });
        same
    };
    for previous in replaced {
        let _ = previous.answer.send(Choice::Cancel);
    }
    failure::log("INFO", Code::SaveConflictAsked, &format!("saves {game_id}: this PC and the cloud both changed, waiting for the player's choice ({reason:?})"));
    let _ = app.emit("save-conflict", Notice { ask, question: Some(question) });
    let choice = loop {
        match tokio::time::timeout(Duration::from_millis(400), &mut chosen).await {
            Ok(answer) => break answer.unwrap_or(Choice::Cancel),
            Err(_) if !current() => break Choice::Cancel,
            Err(_) => {}
        }
    };
    pending().retain(|item| item.question.ask != ask);
    if choice == Choice::Cancel { close(app, ask); }
    choice
}

/// The questions still open, for a window that missed the events (a reload).
#[tauri::command]
pub(crate) fn save_conflict_pending() -> Vec<Question> {
    pending().iter().map(|item| item.question.clone()).collect()
}

#[tauri::command]
pub(crate) fn save_conflict_answer(ask: u64, choice: Choice) -> bool {
    let mut queue = pending();
    let Some(index) = queue.iter().position(|item| item.question.ask == ask) else { return false };
    queue.remove(index).answer.send(choice).is_ok()
}

// ---------- Steam Cloud ------------------------------------------------------------------------
// Steam asks in its own window («Cloud Conflict»); Aster answers it with the player's choice (steam_dialog_frame.rs).
// Before the cloud's copy is chosen, the files Steam lists for the game on this PC are copied aside.

/// One file Steam keeps in the cloud for a game, found on this PC: where it is and its path in the copy.
struct SteamFile { path: PathBuf, relative: String, bytes: u64, modified: i64 }

/// What Steam lists for a game, as found on this PC.
struct SteamListed {
    files: Vec<SteamFile>,
    /// Listed files in a folder Aster can't place.
    unplaced: usize,
    /// Listed files Steam still keeps in the cloud that aren't where Aster looked.
    missing: usize,
}

/// What can be done to keep this PC's copy before Steam writes over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LocalPlan {
    /// Steam lists nothing for the game here: there is nothing to keep.
    Nothing,
    /// Steam lists saves, and Aster found none of them: a copy would be empty.
    Unreachable,
    Copy { complete: bool },
}

fn local_plan(found: usize, unplaced: usize, missing: usize) -> LocalPlan {
    match (found, unplaced + missing) {
        (0, 0) => LocalPlan::Nothing,
        (0, _) => LocalPlan::Unreachable,
        _ => LocalPlan::Copy { complete: unplaced == 0 },
    }
}

/// How keeping a copy ended, when it didn't fail outright.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kept {
    Kept,
    /// Kept, without the files in folders Aster can't place.
    Partial,
    /// There was nothing to keep.
    Nothing,
    /// The copy can't be made, and trying again wouldn't change it. Steam isn't answered; the player may
    /// confirm again, told that nothing is kept.
    NoCopy,
}

/// The game's Steam Cloud files on this PC, from Steam's own list (`remotecache.vdf`).
fn steam_files(state: &AppState, id: &str) -> Option<SteamListed> {
    let game = crate::find_game(state, id).filter(|game| game.source == "steam")?;
    let app = game.steam_app_id.filter(|&app| app != 0 && game.source_id == app.to_string())?;
    let user = crate::steam_local_stats::active_user().filter(|&user| user != 0)?;
    let base = crate::library::steam::steam_root()?.join("userdata").join(user.to_string()).join(app.to_string());
    let text = std::fs::read_to_string(base.join("remotecache.vdf")).ok()?;
    let cache = crate::vdf::parse(&text);
    let entries = cache.get(&app.to_string())?;
    let install = game.install_dir.as_deref().map(PathBuf::from);
    let mut files = Vec::new();
    let mut unplaced = 0;
    let mut missing = 0;
    for (name, entry) in entries.entries() {
        let Some(root) = entry.str("root").and_then(|root| root.parse::<u32>().ok()) else { continue };
        let Some(relative) = local::safe_relative(name) else { unplaced += 1; continue };
        let Some(folder) = steam_root_folder(root, &base, install.as_deref()) else { unplaced += 1; continue };
        let path = folder.join(&relative);
        // A file Steam has dropped from the cloud is expected to be gone here too.
        let kept_in_cloud = entry.str("persiststate").is_none_or(|state| state.trim() == "0");
        let Ok(meta) = std::fs::symlink_metadata(&path) else { if kept_in_cloud { missing += 1; } continue };
        if !meta.is_file() || crate::replaced_media::reparse_point(&meta) { continue; }
        let modified = meta.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
        files.push(SteamFile { path, relative: format!("root{root}/{}", name.replace('\\', "/")), bytes: meta.len(), modified });
    }
    Some(SteamListed { files, unplaced, missing })
}

/// Steam's numbered save roots (ERemoteStorageFileRoot) that have a known place on Windows, checked against
/// the files on this PC. The rest are left out rather than guessed.
fn steam_root_folder(root: u32, base: &Path, install: Option<&Path>) -> Option<PathBuf> {
    use crate::cloud_saves::{known, Known};
    match root {
        0 => Some(base.join("remote")),
        1 => install.map(Path::to_path_buf),
        2 => known(Known::Documents),
        3 => known(Known::Local),
        4 => known(Known::Roaming),
        9 => known(Known::SavedGames),
        12 => known(Known::LocalLow),
        _ => None,
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SteamLocal { copy: SaveCopy, complete: bool }

/// This PC's copy of a Steam game's cloud saves, measured, for the choice.
#[tauri::command]
pub(crate) async fn steam_local_saves(app: AppHandle, id: String) -> Option<SteamLocal> {
    tauri::async_runtime::spawn_blocking(move || {
        let SteamListed { files, unplaced, .. } = steam_files(&app.state::<AppState>(), &id)?;
        let listed: Vec<SaveFile> = files.iter().map(|file| SaveFile { path: file.relative.clone(), bytes: file.bytes, modified: file.modified }).collect();
        Some(SteamLocal { copy: SaveCopy::of(&listed), complete: unplaced == 0 })
    }).await.ok().flatten()
}

/// Copies this PC's Steam Cloud files of the game aside before Steam writes the cloud's over them.
/// Fails, and nothing is answered to Steam, when a file can't be copied. `Kept::NoCopy` when Steam lists
/// saves and none of them is where Aster can read it.
#[tauri::command]
pub(crate) async fn keep_steam_local_saves(app: AppHandle, id: String) -> Result<Kept, String> {
    tauri::async_runtime::spawn_blocking(move || keep_local(&app.state::<AppState>(), &id)).await.map_err(|error| error.to_string())?
}

fn keep_local(state: &AppState, id: &str) -> Result<Kept, String> {
    {
        let Some(SteamListed { files, unplaced, missing }) = steam_files(state, id) else {
            failure::warn(Code::SaveBackupFailed, &format!("saves {id}: Steam's file list for this game is unavailable"));
            return Err("Aster couldn't copy this PC's saves".to_owned());
        };
        let complete = match local_plan(files.len(), unplaced, missing) {
            LocalPlan::Nothing => {
                failure::log("INFO", Code::SaveBackupKept, &format!("saves {id}: no Steam Cloud files on this PC to keep"));
                return Ok(Kept::Nothing);
            }
            LocalPlan::Unreachable => {
                failure::warn(Code::SaveBackupUnreachable, &format!(
                    "saves {id}: Steam lists saves on this PC and none could be read ({unplaced} in folders Aster can't place, {missing} not found), nothing kept"));
                return Ok(Kept::NoCopy);
            }
            LocalPlan::Copy { complete } => complete,
        };
        let at = crate::model::now();
        let folder = backup_folder(state, id);
        let mut target = folder.join(format!("local-{at}"));
        let mut n = 1;
        while target.exists() { target = folder.join(format!("local-{at}-{n}")); n += 1; }
        let staging = folder.join(format!(".local-{at}.partial"));
        let copied = (|| -> std::io::Result<()> {
            let _ = std::fs::remove_dir_all(&staging);
            std::fs::create_dir_all(&staging)?;
            for file in &files {
                let to = staging.join(local::safe_relative(&file.relative).ok_or_else(|| std::io::Error::other("unsafe path"))?);
                if let Some(parent) = to.parent() { std::fs::create_dir_all(parent)?; }
                std::fs::copy(&file.path, to)?;
            }
            std::fs::rename(&staging, &target)
        })();
        match copied {
            Ok(()) => {
                failure::log("INFO", Code::SaveBackupKept, &format!("saves {id}: {} Steam Cloud files of this PC kept in Save backups{}",
                    files.len(), if unplaced > 0 { format!(", {unplaced} in folders Aster can't place left out") } else { String::new() }));
                Ok(if complete { Kept::Kept } else { Kept::Partial })
            }
            Err(error) => {
                let _ = std::fs::remove_dir_all(&staging);
                failure::warn(Code::SaveBackupFailed, &format!("saves {id}: this PC's Steam Cloud files not kept ({})", error.kind()));
                Err("Aster couldn't copy this PC's saves".to_owned())
            }
        }
    }
}

/// Where a game's kept copies go.
fn backup_folder(state: &AppState, id: &str) -> PathBuf {
    state.dir().join("Save backups").join(id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect::<String>())
}

// The Steam Cloud copy is read with Aster's own Steam session (aurelia_steam.rs) while the player is still
// choosing, so that it can be kept before Steam sends this PC's copy over it. Without that session it can't
// be read first, and the choice says so.

/// How long a confirmed «This PC» may wait for the cloud's copy before the player is told.
const CLOUD_WAIT: Duration = Duration::from_secs(5);
/// How long the download may go on in the background while the player chooses.
const CLOUD_FETCH: Duration = Duration::from_secs(90);
/// A larger cloud copy is not kept: it fails, and Steam is not answered.
const CLOUD_LIMIT: u64 = 512 << 20;
/// An unused download is removed after this long.
const CLOUD_KEEP_UNCLAIMED: Duration = Duration::from_secs(600);

#[derive(Clone)]
struct Fetched { staging: PathBuf, files: usize, bytes: u64 }

type Fetch = tokio::sync::watch::Receiver<Option<Result<Fetched, &'static str>>>;

/// The download for the Steam conflict on screen: one game at a time.
static CLOUD: Mutex<Option<(String, Fetch)>> = Mutex::new(None);
static FETCHES: AtomicU64 = AtomicU64::new(1);

/// The Steam app id and the Steam user signed in on this PC (as in userdata), for a Steam game.
fn steam_game(state: &AppState, id: &str) -> Option<(u32, u32)> {
    let game = crate::find_game(state, id).filter(|game| game.source == "steam")?;
    let app = game.steam_app_id.filter(|&app| app != 0 && game.source_id == app.to_string())?;
    let user = crate::steam_local_stats::active_user().filter(|&user| user != 0)?;
    Some((app, user))
}

/// The download already running or done for this game, unless it failed or its files were removed.
fn usable_fetch(id: &str) -> Option<Fetch> {
    let slot = CLOUD.lock().unwrap_or_else(|error| error.into_inner());
    let (_, fetch) = slot.as_ref().filter(|(game, _)| game == id)?;
    let usable = match &*fetch.borrow() {
        None => true,
        Some(Ok(fetched)) => fetched.staging.is_dir(),
        Some(Err(_)) => false,
    };
    usable.then(|| fetch.clone())
}

fn start_fetch(id: &str, folder: PathBuf, (appid, user): (u32, u32)) -> Fetch {
    let (sender, fetch) = tokio::sync::watch::channel(None);
    *CLOUD.lock().unwrap_or_else(|error| error.into_inner()) = Some((id.to_owned(), fetch.clone()));
    // Downloads left by an earlier run, or replaced by this one, are of no use any more.
    if let Ok(entries) = std::fs::read_dir(&folder) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(".cloud-") { let _ = std::fs::remove_dir_all(entry.path()); }
        }
    }
    let id = id.to_owned();
    tauri::async_runtime::spawn(async move {
        let result = match tokio::time::timeout(CLOUD_FETCH, crate::aurelia_steam::cloud_saves(appid, user, CLOUD_LIMIT)).await {
            Err(_) => Err("timed out"),
            Ok(Err(crate::aurelia_steam::CloudFailure::NotLinked)) => Err("no Steam session for this account"),
            Ok(Err(crate::aurelia_steam::CloudFailure::Failed(why))) => Err(why),
            Ok(Ok(files)) => tauri::async_runtime::spawn_blocking(move || write_cloud_copy(&folder, &files)).await.unwrap_or(Err("write")),
        };
        if let Err(why) = result { crate::log::info(&format!("saves {id}: Steam Cloud copy not downloaded ({why})")); }
        let staging = result.as_ref().ok().map(|fetched| fetched.staging.clone());
        let _ = sender.send(Some(result));
        if let Some(staging) = staging {
            tokio::time::sleep(CLOUD_KEEP_UNCLAIMED).await;
            // Gone already when the player kept it.
            let _ = std::fs::remove_dir_all(staging);
        }
    });
    fetch
}

/// Writes the downloaded cloud files into a hidden folder beside the kept copies, ready to be kept.
fn write_cloud_copy(folder: &Path, files: &[crate::aurelia_steam::CloudSave]) -> Result<Fetched, &'static str> {
    let staging = folder.join(format!(".cloud-{}-{}.partial", crate::model::now(), FETCHES.fetch_add(1, Ordering::Relaxed)));
    let written = (|| -> Result<(), &'static str> {
        std::fs::create_dir_all(&staging).map_err(|_| "write")?;
        for file in files {
            let to = staging.join(local::safe_relative(&file.name).ok_or("a file name Aster can't place")?);
            if let Some(parent) = to.parent() { std::fs::create_dir_all(parent).map_err(|_| "write")?; }
            std::fs::write(&to, &file.data).map_err(|_| "write")?;
            if file.modified > 0 {
                let when = std::time::UNIX_EPOCH + Duration::from_secs(file.modified);
                let _ = std::fs::File::options().write(true).open(&to).and_then(|opened| opened.set_modified(when));
            }
        }
        Ok(())
    })();
    match written {
        Ok(()) => Ok(Fetched { staging, files: files.len(), bytes: files.iter().map(|file| file.data.len() as u64).sum() }),
        Err(why) => { let _ = std::fs::remove_dir_all(&staging); Err(why) }
    }
}

/// Starts reading the Steam Cloud copy as soon as Steam's conflict is shown. False when Aster has no Steam
/// session of its own for the account signed in here: then the cloud's copy can't be kept first.
#[tauri::command]
pub(crate) async fn prepare_steam_cloud_saves(app: AppHandle, id: String) -> bool {
    let found = { let state = app.state::<AppState>(); steam_game(&state, &id).map(|steam| (steam, backup_folder(&state, &id))) };
    let Some((steam, folder)) = found else { return false };
    if !crate::aurelia_steam::linked_for(steam.1).await { return false; }
    if usable_fetch(&id).is_none() { start_fetch(&id, folder, steam); }
    true
}

/// Keeps the Steam Cloud copy in Save backups before Steam writes this PC's over it. Waits CLOUD_WAIT at
/// most; when it fails, nothing is answered to Steam. `Kept::NoCopy` once the download has failed: asking
/// again would only wait for the same failure.
#[tauri::command]
pub(crate) async fn keep_steam_cloud_saves(app: AppHandle, id: String) -> Result<Kept, String> {
    keep_cloud(&app, &id, CLOUD_WAIT, true).await
}

/// What to do about the cloud download when the player confirms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FetchPlan { Start, Wait, GiveUp }

/// `known`: a download for this game was started. `ended`: whether it ended well, once it has.
/// `files_there`: its files are still on disk. A failed download isn't started again by a confirmation:
/// it starts anew only when the conflict is shown again.
fn fetch_plan(known: bool, ended: Option<bool>, files_there: bool) -> FetchPlan {
    match (known, ended) {
        (false, _) => FetchPlan::Start,
        (true, None) => FetchPlan::Wait,
        (true, Some(false)) => FetchPlan::GiveUp,
        (true, Some(true)) => if files_there { FetchPlan::Wait } else { FetchPlan::Start },
    }
}

/// The plan for this game's download and, unless it is to start, the download itself.
fn planned_fetch(id: &str) -> (FetchPlan, Option<Fetch>) {
    let slot = CLOUD.lock().unwrap_or_else(|error| error.into_inner());
    let Some((_, fetch)) = slot.as_ref().filter(|(game, _)| game == id) else { return (fetch_plan(false, None, false), None) };
    let (ended, files_there) = match &*fetch.borrow() {
        None => (None, false),
        Some(Ok(fetched)) => (Some(true), fetched.staging.is_dir()),
        Some(Err(_)) => (Some(false), false),
    };
    (fetch_plan(true, ended, files_there), Some(fetch.clone()))
}

/// Starts reading the Steam Cloud copy for the choice about to be shown, unless a download for it is
/// already running or done.
fn fetch_ahead(app: &AppHandle, id: &str) {
    let found = { let state = app.state::<AppState>(); steam_game(&state, id).map(|steam| (steam, backup_folder(&state, id))) };
    if let Some((steam, folder)) = found {
        if usable_fetch(id).is_none() { start_fetch(id, folder, steam); }
    }
}

/// `keep_steam_cloud_saves`, waiting `wait` at most for the download. `needed` is false for the spare
/// copy kept beside the one Steam is expected to overwrite: its failures are only noted.
async fn keep_cloud(app: &AppHandle, id: &str, wait: Duration, needed: bool) -> Result<Kept, String> {
    const FAILED: &str = "Aster couldn't copy the Steam Cloud save";
    let id = id.to_owned();
    let tail = if needed { ", Steam not answered" } else { " (spare copy)" };
    let note = |text: String| if needed { failure::warn(Code::SaveBackupFailed, &text) } else { failure::log("INFO", Code::SaveBackupFailed, &text) };
    let found = { let state = app.state::<AppState>(); steam_game(&state, &id).map(|steam| (steam, backup_folder(&state, &id))) };
    let Some((steam, folder)) = found else {
        note(format!("saves {id}: Steam game or user unknown, the Steam Cloud copy not kept"));
        return Err(FAILED.to_owned());
    };
    let mut fetch = match planned_fetch(&id) {
        (FetchPlan::Wait, Some(fetch)) => fetch,
        (FetchPlan::GiveUp, _) => {
            note(format!("saves {id}: the Steam Cloud copy couldn't be downloaded, nothing kept{tail}"));
            return Ok(Kept::NoCopy);
        }
        _ => start_fetch(&id, folder.clone(), steam),
    };
    let result = match tokio::time::timeout(wait, fetch.wait_for(Option::is_some)).await {
        Err(_) => {
            note(format!("saves {id}: the Steam Cloud copy is still downloading{tail}"));
            return Err("The Steam Cloud save is still downloading. Try again in a moment".to_owned());
        }
        Ok(Err(_)) => Err("stopped"),
        Ok(Ok(value)) => (*value).clone().unwrap_or(Err("stopped")),
    };
    let fetched = match result {
        Ok(fetched) => fetched,
        Err(why) => {
            note(format!("saves {id}: the Steam Cloud copy not kept ({why}){tail}"));
            return Ok(Kept::NoCopy);
        }
    };
    {
        let mut slot = CLOUD.lock().unwrap_or_else(|error| error.into_inner());
        if slot.as_ref().is_some_and(|(game, _)| *game == id) { *slot = None; }
    }
    if fetched.files == 0 {
        let _ = std::fs::remove_dir_all(&fetched.staging);
        failure::log("INFO", Code::SaveBackupKept, &format!("saves {id}: nothing in Steam Cloud to keep"));
        return Ok(Kept::Nothing);
    }
    let at = crate::model::now();
    let mut target = folder.join(format!("cloud-{at}"));
    let mut n = 1;
    while target.exists() { target = folder.join(format!("cloud-{at}-{n}")); n += 1; }
    if let Err(error) = std::fs::rename(&fetched.staging, &target) {
        note(format!("saves {id}: the Steam Cloud copy not kept ({}){tail}", error.kind()));
        return Err(FAILED.to_owned());
    }
    failure::log("INFO", Code::SaveBackupKept, &format!("saves {id}: {} Steam Cloud files ({} bytes) kept in Save backups", fetched.files, fetched.bytes));
    Ok(Kept::Kept)
}

/// The player's answer to Steam's own conflict window, for the log.
#[tauri::command]
pub(crate) fn steam_save_choice(id: String, choice: Choice) {
    let (code, what) = match choice {
        Choice::Local => (Code::SaveConflictKeptLocal, "this PC's copy goes to Steam Cloud"),
        Choice::Cloud => (Code::SaveConflictKeptCloud, "Steam Cloud's copy comes to this PC"),
        Choice::Cancel => (Code::SaveConflictCanceled, "no choice made"),
    };
    failure::log("INFO", code, &format!("saves {id}: Steam conflict answered, {what}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_roots_without_a_known_windows_place_are_left_out() {
        let base = PathBuf::from(r"C:\Steam\userdata\1\2");
        assert_eq!(steam_root_folder(0, &base, None), Some(base.join("remote")));
        assert_eq!(steam_root_folder(1, &base, None), None);
        assert_eq!(steam_root_folder(1, &base, Some(Path::new(r"D:\Games\X"))), Some(PathBuf::from(r"D:\Games\X")));
        for unknown in [5, 6, 7, 8, 10, 11, 13, 17, 18, 99] {
            assert_eq!(steam_root_folder(unknown, &base, None), None, "{unknown}");
        }
    }

    #[test]
    fn an_empty_copy_of_listed_saves_is_not_a_copy() {
        assert_eq!(local_plan(0, 0, 0), LocalPlan::Nothing);
        // Steam lists saves, and none of them was read: in unknown folders, or not where Aster looked.
        assert_eq!(local_plan(0, 2, 0), LocalPlan::Unreachable);
        assert_eq!(local_plan(0, 0, 3), LocalPlan::Unreachable);
        assert_eq!(local_plan(4, 0, 0), LocalPlan::Copy { complete: true });
        // A file that is simply not there doesn't make the copy of the others partial.
        assert_eq!(local_plan(4, 0, 1), LocalPlan::Copy { complete: true });
        assert_eq!(local_plan(4, 1, 0), LocalPlan::Copy { complete: false });
    }

    #[test]
    fn a_failed_download_is_not_started_again_by_a_confirmation() {
        assert_eq!(fetch_plan(false, None, false), FetchPlan::Start);
        assert_eq!(fetch_plan(true, None, false), FetchPlan::Wait);
        assert_eq!(fetch_plan(true, Some(false), false), FetchPlan::GiveUp);
        assert_eq!(fetch_plan(true, Some(true), true), FetchPlan::Wait);
        // Downloaded, then removed as unused: read again.
        assert_eq!(fetch_plan(true, Some(true), false), FetchPlan::Start);
    }

    #[test]
    fn a_copy_reports_only_what_was_read() {
        let files = [SaveFile { path: "a".into(), bytes: 3, modified: 10 }, SaveFile { path: "b".into(), bytes: 4, modified: 0 }];
        assert_eq!(SaveCopy::of(&files), SaveCopy { modified: Some(10), bytes: Some(7), files: Some(2) });
        assert_eq!(SaveCopy::of(&[]), SaveCopy { modified: None, bytes: Some(0), files: Some(0) });
    }
}
