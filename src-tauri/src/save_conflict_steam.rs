//! Steam Cloud before a Steam game starts. When Aster has its own Steam session for the account signed in
//! here (aurelia_steam.rs), it looks first for what Steam would stop on: a save changed on this PC since
//! Steam last synced it (Steam's own record, remotecache.vdf) and changed in Steam Cloud too. Then the player
//! chooses on the finestra d'avvio, as for the games Aster syncs itself, the copy that will be written over is
//! kept in Save backups, and Steam's «Cloud Conflict» window, if it opens, gets that same answer
//! (SteamDialogFrame.tsx asks `steam_save_chosen`). Steam still moves the saves itself: nothing is written to
//! its files or to Steam Cloud here. Without that session, or when something can't be read, the launch goes
//! on as before and Steam's own window asks.
//!
//! The conflict is Aster's forecast: Steam may settle the saves without asking. So both copies are kept when
//! they can be, not only the one the choice overwrites, and when the game is on screen with the choice never
//! asked for, the player is told.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::json;
use sha1::{Digest, Sha1};
use tauri::{AppHandle, Emitter, Manager};

use super::{close, fetch_ahead, keep_cloud, keep_local, local, open, show_copying, steam_files, steam_game, steam_root_folder,
    Choice, Kept, Question, Reason, SaveCopy, CLOUD_FETCH, CLOUD_WAIT};
use crate::aurelia_steam::CloudEntry;
use crate::cloud_saves::Start;
use crate::failure::{self, Code};
use crate::model::Game;
use crate::store::AppState;

/// How long a choice made before the launch waits for Steam's window.
const CHOICE_KEPT: Duration = Duration::from_secs(600);
/// Files changed on this PC are read in full to compare them; past this many bytes the check gives up.
const HASH_LIMIT: u64 = 512 << 20;

static CHOSEN: Mutex<Option<(String, Choice, Instant)>> = Mutex::new(None);

/// What follows once the copy the choice overwrites was, or wasn't, kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Steam's window gets the player's choice.
    Answer,
    /// The copy can't be made: the player is asked again, told that this choice keeps nothing.
    AskAgain,
    /// Keeping failed in a way that may pass: Steam's own window asks, with both copies as they are.
    LeaveToSteam,
}

fn after_keeping(kept: &Result<Kept, String>) -> Step {
    match kept {
        Ok(Kept::Kept | Kept::Partial | Kept::Nothing) => Step::Answer,
        Ok(Kept::NoCopy) => Step::AskAgain,
        Err(_) => Step::LeaveToSteam,
    }
}

/// How often the watch on an unused choice looks.
const UNUSED_POLL: Duration = Duration::from_secs(2);
/// The game must be on screen for this many looks in a row before the choice counts as unused.
const UNUSED_LOOKS: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Watch { Wait, Stop, Unused }

/// One look at a choice made before the launch. `held`: Steam's window hasn't taken it and no newer launch
/// replaced it. `on_screen`: the game's process is running and the launch window has let go, which Steam
/// only allows after it is done with the saves. `looks`: how many looks in a row found it on screen.
fn watch_choice(held: bool, expired: bool, on_screen: bool, looks: u32) -> Watch {
    if !held || expired { Watch::Stop }
    else if on_screen && looks + 1 >= UNUSED_LOOKS { Watch::Unused }
    else { Watch::Wait }
}

fn launch_window_open(id: &str) -> bool {
    #[cfg(windows)]
    { crate::launch_curtain::watching(id) }
    #[cfg(not(windows))]
    { let _ = id; false }
}

/// Follows a choice until Steam's window takes it, it expires, or the game is on screen without Steam having
/// asked. Then Steam settled the saves on its own, maybe the other way: a line in the log and a notice.
fn watch_unused(app: &AppHandle, game: &Game, choice: Choice, at: Instant, both_kept: bool) {
    let (app, id, name) = (app.clone(), game.id.clone(), game.name.clone());
    tauri::async_runtime::spawn(async move {
        let mut looks = 0;
        loop {
            tokio::time::sleep(UNUSED_POLL).await;
            let held = CHOSEN.lock().unwrap_or_else(|error| error.into_inner()).as_ref()
                .is_some_and(|(game, _, since)| *game == id && *since == at);
            let on_screen = !launch_window_open(&id) && app.state::<AppState>().running.lock().unwrap_or_else(|error| error.into_inner())
                .iter().any(|running| running.id == id && running.detected);
            match watch_choice(held, at.elapsed() >= CHOICE_KEPT, on_screen, looks) {
                Watch::Stop => return,
                Watch::Wait => looks = if on_screen { looks + 1 } else { 0 },
                Watch::Unused => break,
            }
        }
        CHOSEN.lock().unwrap_or_else(|error| error.into_inner()).take_if(|(game, _, since)| *game == id && *since == at);
        let what = if choice == Choice::Local { "this PC's copy" } else { "Steam Cloud's copy" };
        failure::warn(Code::SteamSaveUnused, &format!(
            "saves {id}: the game started and Steam never asked, the choice of {what} was not used; Steam settled the saves itself ({})",
            if both_kept { "both copies are in Save backups" } else { "not both copies could be kept" }));
        let _ = app.emit("cloud-saves", json!({ "gameId": id, "name": name, "outcome": "unused", "store": "steam", "bothKept": both_kept }));
    });
}

/// A file in Steam's record that changed on this PC since Steam last synced it.
#[derive(Debug)]
struct Changed { root: u32, name: String, recorded: String, now: String }

fn plain_name(name: &str) -> String {
    name.replace('\\', "/").trim_start_matches('/').to_lowercase()
}

/// Steam Cloud's root names for Auto-Cloud files and their number in Steam's record, for the roots
/// `steam_root_folder` can place on Windows.
fn root_number(token: &str) -> Option<u32> {
    Some(match token.to_ascii_lowercase().as_str() {
        "gameinstall" => 1,
        "winmydocuments" => 2,
        "winappdatalocal" => 3,
        "winappdataroaming" => 4,
        "winsavedgames" => 9,
        "winappdatalocallow" => 12,
        _ => return None,
    })
}

/// The root and the name Steam's record uses for a cloud name: `%WinMyDocuments%My Games/x.sav` reads as
/// (2, "my games/x.sav"), a name without a root as root 0, the game's own cloud folder.
fn record_name(cloud: &str) -> Option<(u32, String)> {
    let (root, rest) = match cloud.strip_prefix('%') {
        Some(tail) => {
            let (token, rest) = tail.split_once('%')?;
            (root_number(token)?, rest)
        }
        None => (0, cloud),
    };
    let name = plain_name(rest);
    (!name.is_empty()).then_some((root, name))
}

fn same_hash(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// A save that moved on in both places: changed here since Steam's last sync, and in Steam Cloud a
/// copy that is neither the one Steam synced nor the one here.
fn diverged(changed: &[Changed], cloud: &[CloudEntry]) -> bool {
    changed.iter().any(|file| cloud.iter().any(|entry| {
        let (Some((root, name)), Some(sha)) = (record_name(&entry.name), entry.sha.as_deref()) else { return false };
        root == file.root && name == file.name && !same_hash(sha, &file.recorded) && !same_hash(sha, &file.now)
    }))
}

fn sha1_of(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha1::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 { break; }
        hasher.update(&buffer[..read]);
    }
    Some(format!("{:x}", hasher.finalize()))
}

/// The game's files in Steam's record that changed on this PC since Steam's last sync. None when the
/// record can't be read, so nothing is assumed.
fn changed_here(state: &AppState, id: &str, appid: u32, user: u32) -> Option<Vec<Changed>> {
    let game = crate::find_game(state, id)?;
    let base = crate::library::steam::steam_root()?.join("userdata").join(user.to_string()).join(appid.to_string());
    let text = std::fs::read_to_string(base.join("remotecache.vdf")).ok()?;
    let cache = crate::vdf::parse(&text);
    let install = game.install_dir.as_deref().map(PathBuf::from);
    let mut hashed = 0u64;
    let mut changed = Vec::new();
    for (name, entry) in cache.get(&appid.to_string())?.entries() {
        let (Some(root), Some(recorded)) = (entry.str("root").and_then(|root| root.parse::<u32>().ok()), entry.str("sha")) else { continue };
        // Files Steam no longer keeps in the cloud are not compared.
        if recorded.trim().is_empty() || entry.str("persiststate").is_some_and(|state| state.trim() != "0") { continue; }
        let Some(relative) = local::safe_relative(name) else { continue };
        let Some(folder) = steam_root_folder(root, &base, install.as_deref()) else { continue };
        let path = folder.join(relative);
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if !meta.is_file() || crate::replaced_media::reparse_point(&meta) { continue; }
        let modified = meta.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
        let number = |key: &str| entry.str(key).and_then(|value| value.trim().parse::<u64>().ok());
        // Same size and the time Steam wrote down: the file Steam synced.
        if number("size") == Some(meta.len()) && modified.is_some() && number("localtime") == modified { continue; }
        hashed += meta.len();
        if hashed > HASH_LIMIT { return None; }
        let Some(now) = sha1_of(&path) else { continue };
        if !same_hash(&now, recorded) {
            changed.push(Changed { root, name: plain_name(name), recorded: recorded.trim().to_owned(), now });
        }
    }
    Some(changed)
}

/// Both copies as the choice shows them, when Steam would find a conflict, and whether some of this PC's
/// saves are in folders Aster can't copy.
async fn find(app: &AppHandle, id: &str, appid: u32, user: u32) -> Option<(SaveCopy, SaveCopy, bool)> {
    let (handle, game) = (app.clone(), id.to_owned());
    let changed = tauri::async_runtime::spawn_blocking(move || changed_here(&handle.state::<AppState>(), &game, appid, user))
        .await.ok().flatten()?;
    // Nothing changed here since Steam's last sync: Steam only brings down what is newer, without asking.
    if changed.is_empty() { return None; }
    let cloud = match crate::aurelia_steam::cloud_list(appid, user).await {
        Ok(list) => list,
        Err(_) => {
            crate::log::info(&format!("saves {id}: Steam Cloud list not read before the launch, Steam checks it itself"));
            return None;
        }
    };
    if !diverged(&changed, &cloud) { return None; }
    let (handle, game) = (app.clone(), id.to_owned());
    let (local_copy, local_partial) = tauri::async_runtime::spawn_blocking(move || {
        let listed = steam_files(&handle.state::<AppState>(), &game)?;
        let files: Vec<local::SaveFile> = listed.files.iter().map(|file| local::SaveFile { path: file.relative.clone(), bytes: file.bytes, modified: file.modified }).collect();
        Some((SaveCopy::of(&files), listed.unplaced > 0))
    }).await.ok().flatten().unwrap_or_default();
    let cloud_copy = SaveCopy {
        modified: cloud.iter().map(|file| file.modified).filter(|&at| at > 0).max().and_then(|at| i64::try_from(at).ok()),
        bytes: Some(cloud.iter().map(|file| file.size).sum()),
        files: Some(cloud.len()),
    };
    Some((local_copy, cloud_copy, local_partial))
}

/// Before a Steam game starts: when Steam would ask which save stays, the player chooses here first. Cancel
/// when the player goes back. A slow or failed check never holds the game back.
pub(crate) async fn before_steam_launch(app: &AppHandle, game: &Game, current: impl Fn() -> bool) -> Start {
    if game.source != "steam" || !game.installed { return Start::Go; }
    CHOSEN.lock().unwrap_or_else(|error| error.into_inner()).take_if(|(chosen, _, _)| *chosen == game.id);
    let Some((appid, user)) = steam_game(&app.state::<AppState>(), &game.id) else { return Start::Go };
    if !crate::aurelia_steam::linked_for(user).await { return Start::Go; }
    let Ok(Some((local_copy, cloud_copy, local_partial))) = tokio::time::timeout(crate::cloud_saves::BEFORE_LAUNCH, find(app, &game.id, appid, user)).await else {
        return Start::Go;
    };
    // The cloud's copy is read while the player chooses, so a confirmed «This PC» rarely has to wait for it.
    fetch_ahead(app, &game.id);
    let keep_here = || {
        let (handle, id) = (app.clone(), game.id.clone());
        async move {
            tauri::async_runtime::spawn_blocking(move || keep_local(&handle.state::<AppState>(), &id))
                .await.unwrap_or_else(|error| Err(error.to_string()))
        }
    };
    // Choices whose overwritten copy turned out impossible to keep: confirmed again, they go on without one.
    let mut no_copy: Vec<Choice> = Vec::new();
    let (keep, kept, both_kept) = loop {
        let question = Question { local_partial, no_copy: no_copy.clone(),
            ..Question::new(&game.id, "steam", Reason::Launch, local_copy.clone(), cloud_copy.clone()) };
        let keep = open(app, &question, &current).await;
        if keep == Choice::Cancel {
            failure::log("INFO", Code::SaveConflictCanceled, &format!("saves {}: launch canceled at the Steam save choice, nothing written", game.id));
            return Start::Cancel;
        }
        if no_copy.contains(&keep) {
            close(app, question.ask);
            failure::warn(Code::SteamSaveWithoutCopy, &format!("saves {}: the player confirmed the choice without a copy of the overwritten save", game.id));
            break (keep, Ok(Kept::NoCopy), false);
        }
        // The copy Steam will write over is kept first, as when the choice is made in Steam's window. The
        // choice stays on screen meanwhile and says which copy is being made.
        let overwritten = if keep == Choice::Cloud { Choice::Local } else { Choice::Cloud };
        show_copying(app, &question, overwritten);
        let kept = if keep == Choice::Cloud { keep_here().await } else { keep_cloud(app, &game.id, CLOUD_FETCH, true).await };
        let mut both_kept = false;
        if after_keeping(&kept) == Step::Answer {
            // The other copy too, as far as it can be had without holding the game back: Steam may not ask,
            // and then settles the saves its own way.
            show_copying(app, &question, keep);
            let spare = if keep == Choice::Cloud { keep_cloud(app, &game.id, CLOUD_WAIT, false).await } else { keep_here().await };
            both_kept = matches!(spare, Ok(Kept::Kept | Kept::Nothing));
            if keep == Choice::Cloud && spare.is_err() {
                // Still downloading: it is kept when it arrives, while the launch goes on.
                let (handle, id) = (app.clone(), game.id.clone());
                tauri::async_runtime::spawn(async move { let _ = keep_cloud(&handle, &id, CLOUD_FETCH, false).await; });
            }
        }
        close(app, question.ask);
        if after_keeping(&kept) == Step::AskAgain {
            no_copy.push(keep);
            continue;
        }
        break (keep, kept, both_kept);
    };
    match after_keeping(&kept) {
        Step::Answer | Step::AskAgain => {
            let at = Instant::now();
            *CHOSEN.lock().unwrap_or_else(|error| error.into_inner()) = Some((game.id.clone(), keep, at));
            let what = if keep == Choice::Local { "this PC's copy" } else { "Steam Cloud's copy" };
            failure::log("INFO", Code::SteamSaveChosen, &format!("saves {}: {what} chosen before the launch, Steam's window gets the same answer", game.id));
            watch_unused(app, game, keep, at, both_kept);
        }
        Step::LeaveToSteam => {
            // Steam's own window asks again, with both copies as they are.
            failure::warn(Code::SaveConflictFailed, &format!("saves {}: the overwritten copy couldn't be kept, Steam asks in its window", game.id));
            let _ = app.emit("cloud-saves", json!({ "gameId": game.id, "name": game.name, "outcome": "unresolved", "store": "steam" }));
        }
    }
    Start::Go
}

/// The choice the player made before this launch, for Steam's «Cloud Conflict» window. Given once.
pub(super) fn chosen(id: String) -> Option<Choice> {
    let (_, choice, _) = CHOSEN.lock().unwrap_or_else(|error| error.into_inner())
        .take_if(|(game, _, at)| *game == id && at.elapsed() < CHOICE_KEPT)?;
    failure::log("INFO", Code::SteamSaveAnswered, &format!("saves {id}: Steam's conflict window answered with the choice made before the launch"));
    Some(choice)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, sha: &str) -> CloudEntry {
        CloudEntry { name: name.into(), modified: 1, size: 1, sha: Some(sha.into()) }
    }

    fn changed(root: u32, name: &str) -> Changed {
        Changed { root, name: name.into(), recorded: "aa".into(), now: "bb".into() }
    }

    #[test]
    fn steam_is_answered_only_with_a_copy_or_a_second_confirmation() {
        assert_eq!(after_keeping(&Ok(Kept::Kept)), Step::Answer);
        assert_eq!(after_keeping(&Ok(Kept::Partial)), Step::Answer);
        assert_eq!(after_keeping(&Ok(Kept::Nothing)), Step::Answer);
        // An empty copy of listed saves, or a download that failed: asked again, never answered at once.
        assert_eq!(after_keeping(&Ok(Kept::NoCopy)), Step::AskAgain);
        // A file that couldn't be copied: Steam's own window asks.
        assert_eq!(after_keeping(&Err("Aster couldn't copy this PC's saves".into())), Step::LeaveToSteam);
    }

    #[test]
    fn a_choice_is_unused_only_once_the_game_stays_on_screen() {
        // Steam's window took it, a newer launch replaced it, or it expired: nothing to say.
        assert_eq!(watch_choice(false, false, true, 5), Watch::Stop);
        assert_eq!(watch_choice(true, true, true, 5), Watch::Stop);
        // Still launching, or Steam's window still to come.
        assert_eq!(watch_choice(true, false, false, 0), Watch::Wait);
        assert_eq!(watch_choice(true, false, false, 9), Watch::Wait);
        // On screen, but only just.
        assert_eq!(watch_choice(true, false, true, 0), Watch::Wait);
        assert_eq!(watch_choice(true, false, true, UNUSED_LOOKS - 2), Watch::Wait);
        assert_eq!(watch_choice(true, false, true, UNUSED_LOOKS - 1), Watch::Unused);
    }

    #[test]
    fn cloud_names_read_as_steam_records_them() {
        assert_eq!(record_name("save1.dat"), Some((0, "save1.dat".into())));
        assert_eq!(record_name("%WinMyDocuments%My Games\\Game/slot.sav"), Some((2, "my games/game/slot.sav".into())));
        assert_eq!(record_name("%WinAppDataLocalLow%Studio/x"), Some((12, "studio/x".into())));
        assert_eq!(record_name("%LinuxHome%x"), None);
        assert_eq!(record_name("%GameInstall%"), None);
    }

    #[test]
    fn only_a_save_changed_on_both_sides_is_a_conflict() {
        let here = [changed(2, "my games/slot.sav")];
        assert!(diverged(&here, &[entry("%WinMyDocuments%My Games/slot.sav", "CC")]));
        // The cloud still holds what Steam synced: Steam sends this PC's copy up.
        assert!(!diverged(&here, &[entry("%WinMyDocuments%My Games/slot.sav", "AA")]));
        // The cloud already holds this PC's copy.
        assert!(!diverged(&here, &[entry("%WinMyDocuments%My Games/slot.sav", "bb")]));
        // Another root, another file, or no hash: nothing is assumed.
        assert!(!diverged(&here, &[entry("my games/slot.sav", "cc")]));
        assert!(!diverged(&here, &[entry("%WinMyDocuments%My Games/other.sav", "cc")]));
        assert!(!diverged(&here, &[CloudEntry { sha: None, ..entry("%WinMyDocuments%My Games/slot.sav", "") }]));
        assert!(!diverged(&[], &[entry("save1.dat", "cc")]));
    }
}
