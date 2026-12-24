//! Observe external client installs without inferring a download percentage. Battle.net is the
//! one client whose own numbers are shown: its Agent writes them to product.db (battlenet_agent.rs).
use std::collections::HashMap;
use std::sync::{atomic::{AtomicU64, Ordering}, LazyLock, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, State};

use crate::failure::{Code, Failure};
use crate::{install::{self, Progress}, launcher, model::Game, store::AppState};

const CHECK_EVERY: Duration = Duration::from_secs(8);
const LIMIT: Duration = Duration::from_secs(12 * 3600);
/// Battle.net may wait for the player to press Update; after this long with nothing moving,
/// Aster stops following and says where to look.
const BATTLENET_UPDATE_WAIT: Duration = Duration::from_secs(10 * 60);
const BATTLENET_CHECK_EVERY: Duration = Duration::from_secs(4);
const CLIENT_MISSING: &str = "external-install-client-missing";
const CLIENT_OPEN_FAILED: &str = "external-install-client-open-failed";
const CLIENT_NOT_CONFIRMED: &str = "external-install-no-confirmation";
const CLIENT_MONITOR_EXPIRED: &str = "external-install-monitor-expired";
static WATCHING: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Stores whose own client installs a game Aster then follows until the library finds it.
/// Epic and Amazon are not here: Aster installs those itself (store_game_operations.rs).
pub fn supports(source: &str) -> bool { matches!(source, "gog" | "itch" | "battlenet" | "ea" | "ubisoft") }

/// Epic's launcher as the way out (Andrea, 23 Dec): only for a game Aster's own install can't take,
/// and only on a PC that has the launcher. Epic stays out of `supports`: nothing else goes through it.
pub fn client_fallback(source: &str) -> bool { source == "epic" }

fn tracks_client_wait(source: &str) -> bool { matches!(source, "ea" | "ubisoft" | "epic") }

/// The address Epic's launcher installs a game from (Playnite: EpicLauncher.GameInstallUrlMask).
fn epic_install_target(app: &str, client: bool) -> Option<String> {
    (client && !app.is_empty() && app.len() <= 64 && app.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')))
        .then(|| format!("com.epicgames.launcher://apps/{app}?action=install"))
}

#[cfg(windows)]
pub(crate) fn protocol_available(scheme: &str) -> bool {
    use winreg::{enums::{HKEY_CLASSES_ROOT, KEY_READ}, RegKey};
    RegKey::predef(HKEY_CLASSES_ROOT).open_subkey_with_flags(format!(r"{scheme}\shell\open\command"), KEY_READ).is_ok()
}

#[cfg(not(windows))]
pub(crate) fn protocol_available(_scheme: &str) -> bool { false }

fn ea_library_target(client: bool) -> &'static str {
    if client { "origin2://library/open" } else { "https://www.ea.com/ea-app" }
}

#[tauri::command]
pub fn open_ea_library(app: AppHandle) -> Result<(), String> {
    if protocol_available("origin2") && launcher::open_store_target(&app, ea_library_target(true)).is_ok() {
        return Ok(());
    }
    launcher::open_store_target(&app, ea_library_target(false))
}

/// A Microsoft product id is not an EA offer, Uplay id or Battle.net product.
/// With no matching partner library entry, use the client's library or the
/// publisher's official Xbox account connection flow.
pub(crate) fn game_pass_target(game: &Game) -> Option<String> {
    if !game.tags.iter().any(|tag| tag == "external") { return None; }
    let partner = game.tags.iter().find_map(|tag| tag.strip_prefix("partner:"));
    let url = match partner {
        Some("ea") if protocol_available("origin2") => ea_library_target(true),
        Some("ea") => "https://help.ea.com/en/articles/ea-account/join-ea-play-on-xbox/",
        Some("ubisoft") => "https://gamepass.ubisoft.com/",
        Some("riot") => "https://account.riotgames.com/xbox-game-pass-welcome",
        Some("battlenet") => "https://account.battle.net/connections",
        _ => {
            let product = game.id.strip_prefix(crate::gamepass::ID_PREFIX)?;
            crate::xbox_store::checked(product).ok()?;
            return Some(format!("{}{product}", crate::gamepass::install_uri()));
        }
    };
    Some(url.into())
}

fn target(source: &str, id: &str, client: bool) -> Option<String> {
    match source {
        "ea" if crate::ea_library::valid_offer(id) => Some(if client {format!("origin2://game/launch/?offerIds={}", id.replace(':', "%3A"))}else{"https://www.ea.com/ea-app".into()}),
        "ubisoft" if crate::playnite_catalog::valid_id(source,id) => Some(if client {format!("uplay://install/{id}")}else{"https://ubisoftconnect.com/".into()}),
        "itch" if id.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == id) => {
            Some(if client { format!("itch://install?game_id={id}") } else { "https://itch.io/app".into() })
        }
        "gog" if !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit()) => {
            Some(if client { format!("goggalaxy://openGameView/{id}") } else { "https://www.gog.com/account".into() })
        }
        _ => None,
    }
}

fn open(app: &AppHandle, game: &Game, require_client: bool) -> Result<(), String> {
    #[cfg(windows)]
    match game.source.as_str() {
        "gog" if game.source_id.parse::<u64>().is_ok() => {
            if let Some(client) = crate::library::galaxy_client() {
                return launcher::open_install_client(app, "goggalaxy", &client, || {
                    std::process::Command::new(&client).arg(format!("/gameId={}",game.source_id)).arg("/command=installGame")
                        .spawn().map(|_|()).map_err(|e|e.to_string())
                });
            }
        }
        "battlenet" => {
            let id = game.source_id.as_str();
            let url = match id {
                "classic-w3x" | "classic-w3c" => "https://battle.net/support/article/256212",
                "classic-d2x" | "classic-d2" => "https://battle.net/support/article/13867",
                _ if id.starts_with("title-") || id.starts_with("classic-") => "https://account.battle.net/games",
                _ if !id.is_empty() && id.len() <= 48 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_')) => {
                    if let Some(client) = crate::library::battle_client() {
                        return launcher::open_install_client(app, "battlenet", &client, || {
                            std::process::Command::new(&client).arg(format!("--game={id}")).spawn().map(|_|()).map_err(|e|e.to_string())
                        });
                    }
                    "https://download.battle.net/"
                }
                _ => return Err("Unknown store game".into()),
            };
            return launcher::open_store_target(app,url);
        }
        _ => {}
    }
    let protocol = match game.source.as_str() {
        "ea" => "origin2",
        "ubisoft" => "uplay",
        "itch" => "itch",
        "gog" => "goggalaxy",
        "epic" => "com.epicgames.launcher",
        _ => return Err("Install tracking is unavailable for this store".into()),
    };
    let client = protocol_available(protocol);
    if require_client && !client { return Err(CLIENT_MISSING.into()); }
    let uri = if game.source == "epic" { epic_install_target(&game.source_id, client) } else { target(&game.source, &game.source_id, client) }
        .ok_or("Unknown store game")?;
    launcher::open_store_target(app, &uri).map_err(|error| {
        if require_client {
            crate::log::warn(&format!("external install {} opening launcher failed: {error}", game.source));
            CLIENT_OPEN_FAILED.into()
        } else { error }
    })
}

fn progress(app: &AppHandle, id: &str, state: &str, error: Option<String>) {
    install::publish(app, Progress {
        id: id.to_owned(), state: state.to_owned(), percent: if state == "done" { 100.0 } else { 0.0 },
        error, ..Default::default()
    });
}

/// Battle.net's own numbers for a transfer it runs, as the Agent records them. The step after the
/// download counts only once Aster saw that download: a game whose update is merely pending can
/// look the same in the record.
fn battlenet_progress(id: &str, record: &crate::battlenet_agent::Product, downloaded: bool) -> Option<Progress> {
    use crate::battlenet_agent::Activity;
    match record.activity()? {
        Activity::Downloading { percent, downloaded, total } => Some(Progress {
            id: id.to_owned(), state: "downloading".into(), percent, downloaded, total, ..Default::default()
        }),
        Activity::Finishing if downloaded => Some(Progress { id: id.to_owned(), state: "installing".into(), ..Default::default() }),
        Activity::Finishing => None,
    }
}

/// A Battle.net record that shows the client is handling the game, while Windows has no
/// complete install for it yet.
fn battlenet_evidence(record: Option<&crate::battlenet_agent::Product>) -> bool {
    record.is_some_and(|record| record.path.is_some() && (record.activity().is_some() || !record.ready()))
}

pub fn start(app: &AppHandle, game: Game, ask_client: bool) -> Result<(), String> {
    if game.installed || game.is_app() || !(supports(&game.source) || client_fallback(&game.source)) {
        return Err("Install tracking is unavailable for this store".into());
    }
    let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
    {
        let mut watching = WATCHING.lock().unwrap();
        if watching.contains_key(&game.id) { return Ok(()); }
        if watching.len() >= 24 { return Err("Too many tracked installations".into()); }
        watching.insert(game.id.clone(), ticket);
    }
    let bounded_wait = tracks_client_wait(&game.source);
    let opened = if ask_client { open(app, &game, bounded_wait) } else { Ok(()) };
    {
        let mut watching = WATCHING.lock().unwrap();
        if watching.get(&game.id) != Some(&ticket) { return Ok(()); }
        if let Err(error) = opened {
            watching.remove(&game.id);
            return Err(error);
        }
        progress(app, &game.id, "client", None);
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let began = Instant::now();
        let mut last_evidence = began;
        let mut last_state = "client";
        let mut last_measured: Option<Progress> = None;
        loop {
            if WATCHING.lock().unwrap().get(&game.id) != Some(&ticket) { break; }
            let mut detected = crate::library::external_install_state(&game.source, &game.source_id);
            let agent = (game.source == "battlenet").then(|| crate::battlenet_agent::find(&game.source_id)).flatten();
            if matches!(&detected, crate::library::ExternalInstall::Unknown) && battlenet_evidence(agent.as_ref()) {
                detected = crate::library::ExternalInstall::Incomplete;
            }
            if matches!(&detected, crate::library::ExternalInstall::Incomplete) { last_evidence = Instant::now(); }
            let no_confirmation = bounded_wait && crate::client_lifecycle::launcher_wait_expired(&detected, last_evidence.elapsed());
            let mut watching = WATCHING.lock().unwrap();
            let current = watching.get(&game.id) == Some(&ticket);
            let state = crate::client_lifecycle::install_event(detected, no_confirmation || began.elapsed() >= LIMIT, current);
            if !current { break; } // stop() already cleared this ticket; a newer one may own this ID.
            if state == "done" {
                watching.remove(&game.id);
                progress(&app, &game.id, state, None);
                break;
            }
            if state == "untracked" {
                watching.remove(&game.id);
                let reason = bounded_wait.then(|| if no_confirmation { CLIENT_NOT_CONFIRMED } else { CLIENT_MONITOR_EXPIRED });
                if let Some(reason) = reason { crate::log::info(&format!("external install {}: {reason}", game.source)); }
                progress(&app, &game.id, "untracked", reason.map(str::to_owned));
                break;
            }
            if let Some(measured) = agent.as_ref().and_then(|record| battlenet_progress(&game.id, record, last_measured.is_some())) {
                // Battle.net's percentage and bytes, published only when they change.
                if last_measured.as_ref() != Some(&measured) {
                    install::publish(&app, measured.clone());
                    last_measured = Some(measured);
                }
                last_state = "";
            } else if state != last_state {
                last_state = state;
                last_measured = None;
                progress(&app, &game.id, state, None);
            }
            drop(watching);
            std::thread::sleep(CHECK_EVERY);
        }
    });
    Ok(())
}

fn battlenet_event(app: &AppHandle, id: &str, state: &str, code: Option<Code>) {
    install::publish_update(app, Progress {
        id: id.to_owned(), state: state.to_owned(), percent: if state == "done" { 100.0 } else { 0.0 },
        error: code.map(|code| code.as_str().to_owned()), error_code: code.map(Code::as_str), ..Default::default()
    }, "battlenet");
}

/// What one look at the Agent's record means for an update Aster asked Battle.net to run.
#[derive(Debug, PartialEq)]
enum UpdateStep { Waiting, Moving(Progress), Done, Unconfirmed, Expired }

fn battlenet_update_step(id: &str, record: Option<&crate::battlenet_agent::Product>, start_build: &str,
    seen: bool, elapsed: Duration) -> UpdateStep {
    if elapsed >= LIMIT { return UpdateStep::Expired; }
    if let Some(moving) = record.and_then(|record| battlenet_progress(id, record, seen)) { return UpdateStep::Moving(moving); }
    // Finished: the Agent says the game is ready, after Aster saw the transfer or on a new build.
    if record.is_some_and(|record| record.ready() && (seen || (!record.build.is_empty() && record.build != start_build))) {
        return UpdateStep::Done;
    }
    if !seen && elapsed >= BATTLENET_UPDATE_WAIT { return UpdateStep::Unconfirmed; }
    UpdateStep::Waiting
}

/// Opens Battle.net on the game, where the update starts or waits for Update to be pressed, and
/// follows it in Aster's downloads with the Agent's own numbers until the game is ready again.
pub(crate) fn start_battlenet_update(app: &AppHandle, game: Game) -> Result<(), Failure> {
    if game.source != "battlenet" || !game.installed || game.managed_install {
        return Err(Failure::fixed(Code::StoreUpdateFailed, "Aster couldn't prepare this game update"));
    }
    let client = crate::library::battle_client()
        .ok_or(Failure::fixed(Code::BattlenetClientMissing, "Battle.net isn't installed on this PC"))?;
    let record = crate::battlenet_agent::find(&game.source_id).ok_or(Failure::fixed(Code::BattlenetRecordMissing,
        "Battle.net has no record of this game. Open Battle.net and check the game there"))?;
    let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
    {
        let mut watching = WATCHING.lock().unwrap();
        if watching.contains_key(&game.id) { return Ok(()); }
        if watching.len() >= 24 { return Err(Failure::fixed(Code::StoreUpdateFailed, "Too many tracked installations")); }
        watching.insert(game.id.clone(), ticket);
    }
    let uid = game.source_id.clone();
    let opened = launcher::open_install_client(app, "battlenet", &client, || {
        std::process::Command::new(&client).arg(format!("--game={uid}")).spawn().map(|_| ()).map_err(|e| e.to_string())
    });
    {
        let mut watching = WATCHING.lock().unwrap();
        if watching.get(&game.id) != Some(&ticket) { return Ok(()); }
        if let Err(error) = opened {
            watching.remove(&game.id);
            crate::failure::warn(Code::BattlenetOpenFailed, &format!("battlenet update {}: {error}", game.id));
            return Err(Failure::fixed(Code::BattlenetOpenFailed, "Aster couldn't open Battle.net"));
        }
        battlenet_event(app, &game.id, "client", None);
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let began = Instant::now();
        let mut seen = false;
        let mut last: Option<Progress> = None;
        loop {
            if WATCHING.lock().unwrap().get(&game.id) != Some(&ticket) { break; }
            let now = crate::battlenet_agent::find(&game.source_id);
            let step = battlenet_update_step(&game.id, now.as_ref(), &record.build, seen, began.elapsed());
            let mut watching = WATCHING.lock().unwrap();
            if watching.get(&game.id) != Some(&ticket) { break; }
            match step {
                UpdateStep::Waiting => {}
                UpdateStep::Moving(moving) => {
                    seen = true;
                    if last.as_ref() != Some(&moving) {
                        install::publish_update(&app, moving.clone(), "battlenet");
                        last = Some(moving);
                    }
                }
                UpdateStep::Done => {
                    watching.remove(&game.id);
                    crate::log::info(&format!("battlenet update {}: done", game.id));
                    battlenet_event(&app, &game.id, "done", None);
                    break;
                }
                UpdateStep::Unconfirmed | UpdateStep::Expired => {
                    watching.remove(&game.id);
                    let code = if step == UpdateStep::Expired { Code::BattlenetMonitorExpired } else { Code::BattlenetUpdateUnconfirmed };
                    crate::failure::log("INFO", code, &format!("battlenet update {}: stopped following", game.id));
                    battlenet_event(&app, &game.id, "untracked", Some(code));
                    break;
                }
            }
            drop(watching);
            std::thread::sleep(BATTLENET_CHECK_EVERY);
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn battlenet_update(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    let game = crate::find_game(&state, &id).ok_or("Game not found — refresh the library")?;
    tauri::async_runtime::spawn_blocking(move || start_battlenet_update(&app, game).map_err(|failure| {
        crate::failure::warn(failure.code, &format!("battlenet update {id}: {failure}"));
        failure.into_message()
    })).await.map_err(|error| error.to_string())?
}

/// How long an EA update is followed with nothing changing in the game's folder. The EA app keeps
/// no progress Aster can read, so a folder that stays untouched this long means the update is
/// waiting for the player in the EA app, and the row lets go and says so.
const EA_QUIET_LIMIT: Duration = Duration::from_secs(30 * 60);
/// How long the EA app may be absent before the row stops: it needs a moment to come up, and it
/// restarts itself when it updates.
const EA_APP_GRACE: Duration = Duration::from_secs(3 * 60);
const EA_CHECK_EVERY: Duration = Duration::from_secs(10);
const EA_APP_PROCESS: &str = "EADesktop.exe";

fn ea_event(app: &AppHandle, id: &str, state: &str, code: Option<Code>) {
    install::publish_update(app, Progress {
        id: id.to_owned(), state: state.to_owned(), percent: if state == "done" { 100.0 } else { 0.0 },
        error: code.map(|code| code.as_str().to_owned()), error_code: code.map(Code::as_str), ..Default::default()
    }, "ea");
}

#[derive(Debug, PartialEq)]
enum EaStep { Waiting, Done, GameStarted, AppClosed, Unconfirmed }

/// One look at an EA update being followed.
struct EaLook<'a> {
    /// The version installed now; None while the EA app rewrites the manifest.
    version: Option<&'a str>,
    game_running: bool,
    /// Since the EA app was last seen running (or since the update was asked for).
    app_missing: Duration,
    /// Since anything last changed in the game's folder.
    quiet: Duration,
    elapsed: Duration,
}

/// What one look means. The new version on disk ends the row even if the game was started right
/// after; a game started before that ends it at once, because the EA app can't update a running
/// game and the row would wait for nothing.
fn ea_update_step(start: &str, offer: Option<&crate::ea_offers::Offer>, look: &EaLook) -> EaStep {
    if look.version.is_some_and(|version| crate::ea_offers::reached(version, start, offer)) { return EaStep::Done; }
    if look.game_running { return EaStep::GameStarted; }
    if look.app_missing >= EA_APP_GRACE { return EaStep::AppClosed; }
    if look.quiet >= EA_QUIET_LIMIT || look.elapsed >= LIMIT { return EaStep::Unconfirmed; }
    EaStep::Waiting
}

/// Whether a program running from the game's folder is the game. The EA app runs its own setup
/// steps from `__Installer` while it updates (Touchup.exe, Cleanup.exe): those are the update.
fn ea_game_image(image: &std::path::Path) -> bool {
    !image.components().any(|part| part.as_os_str().eq_ignore_ascii_case("__Installer"))
}

fn ea_game_running(root: &std::path::Path) -> bool {
    crate::game_process::find_game_process(root).is_some_and(|(_, image)| ea_game_image(&image))
}

fn ea_app_running() -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut processes = System::new();
    processes.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    processes.processes().values().any(|process| process.name().to_string_lossy().eq_ignore_ascii_case(EA_APP_PROCESS))
}

/// When the game's folder last changed, as far as a cheap look can tell: the newest change time
/// of the folder, its installer data and its first level of folders. Windows moves a folder's
/// time when files are added, replaced or removed in it, which is what a download does. It is a
/// sign of work, never a measure of it.
fn ea_folder_stamp(root: &std::path::Path) -> Option<std::time::SystemTime> {
    let stamp = |path: &std::path::Path| std::fs::metadata(path).and_then(|data| data.modified()).ok();
    let installer = root.join("__Installer");
    let mut newest = stamp(root).max(stamp(&installer)).max(stamp(&installer.join("installerdata.xml")));
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten().take(256) {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) { newest = newest.max(stamp(&entry.path())); }
        }
    }
    newest
}

/// Hands the update of an EA game to the EA app and follows it until the new version is on disk.
///
/// The EA app has no link that updates or repairs a game: the ones other launchers use are
/// `origin2://game/launch` (Lutris, the GOG Galaxy integration, Playnite), which plays a game that
/// is already up to date, and `origin2://game/download`, which the EA app no longer answers
/// (noted in Lutris' ea_app.py). So Aster opens the EA app on its library and never the game. The
/// EA app updates its games by itself when it starts, unless the player turned that off, and then
/// the update waits there for them.
pub(crate) fn start_ea_update(app: &AppHandle, game: Game) -> Result<(), Failure> {
    const UNAVAILABLE: Failure = Failure::fixed(Code::StoreUpdateFailed, "Aster couldn't prepare this game update");
    if game.source != "ea" || !game.installed || game.managed_install { return Err(UNAVAILABLE); }
    if !protocol_available("origin2") {
        return Err(Failure::fixed(Code::EaClientMissing, "The EA app isn't installed on this PC"));
    }
    let offer = crate::ea_offers::offer_of(&crate::ea_offers::load(), &game.source_id).cloned();
    let root = std::path::PathBuf::from(game.install_dir.as_deref().ok_or(UNAVAILABLE)?);
    let start = crate::ea_offers::installed_version(&root, offer.as_ref()).ok_or(UNAVAILABLE)?;
    let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
    {
        let mut watching = WATCHING.lock().unwrap();
        if watching.contains_key(&game.id) { return Ok(()); }
        if watching.len() >= 24 { return Err(Failure::fixed(Code::StoreUpdateFailed, "Too many tracked installations")); }
        watching.insert(game.id.clone(), ticket);
    }
    let opened = launcher::open_store_target(app, ea_library_target(true));
    {
        let mut watching = WATCHING.lock().unwrap();
        if watching.get(&game.id) != Some(&ticket) { return Ok(()); }
        if let Err(error) = opened {
            watching.remove(&game.id);
            crate::failure::warn(Code::EaOpenFailed, &format!("ea update {}: {error}", game.id));
            return Err(Failure::fixed(Code::EaOpenFailed, "Aster couldn't open the EA app"));
        }
        ea_event(app, &game.id, "client", None);
    }
    crate::log::info(&format!("ea update {}: EA app opened on its library, installed {start}", game.id));
    let app = app.clone();
    std::thread::spawn(move || {
        let began = Instant::now();
        let mut app_seen = began;
        let mut changed = began;
        let mut stamp = ea_folder_stamp(&root);
        loop {
            std::thread::sleep(EA_CHECK_EVERY);
            if WATCHING.lock().unwrap().get(&game.id) != Some(&ticket) { break; }
            let now = crate::ea_offers::installed_version(&root, offer.as_ref());
            if ea_app_running() { app_seen = Instant::now(); }
            let latest = ea_folder_stamp(&root);
            if latest != stamp {
                stamp = latest;
                changed = Instant::now();
            }
            let step = ea_update_step(&start, offer.as_ref(), &EaLook {
                version: now.as_deref(), game_running: ea_game_running(&root),
                app_missing: app_seen.elapsed(), quiet: changed.elapsed(), elapsed: began.elapsed(),
            });
            let mut watching = WATCHING.lock().unwrap();
            if watching.get(&game.id) != Some(&ticket) { break; }
            let code = match step {
                EaStep::Waiting => continue,
                EaStep::Done => {
                    watching.remove(&game.id);
                    crate::log::info(&format!("ea update {}: done, now {}", game.id, now.as_deref().unwrap_or_default()));
                    ea_event(&app, &game.id, "done", None);
                    break;
                }
                EaStep::GameStarted => Code::EaGameStarted,
                EaStep::AppClosed => Code::EaClientClosed,
                EaStep::Unconfirmed => Code::EaUpdateUnconfirmed,
            };
            watching.remove(&game.id);
            crate::failure::log("INFO", code, &format!("ea update {}: stopped following after {}s, still {}",
                game.id, began.elapsed().as_secs(), now.as_deref().unwrap_or("unreadable")));
            ea_event(&app, &game.id, "untracked", Some(code));
            break;
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn ea_update(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    let game = crate::find_game(&state, &id).ok_or("Game not found — refresh the library")?;
    tauri::async_runtime::spawn_blocking(move || start_ea_update(&app, game).map_err(|failure| {
        crate::failure::warn(failure.code, &format!("ea update {id}: {failure}"));
        failure.into_message()
    })).await.map_err(|error| error.to_string())?
}

pub fn stop(app: &AppHandle, id: &str) {
    let mut watching = WATCHING.lock().unwrap();
    let removed = watching.remove(id).is_some();
    let bounded_wait = id.split_once(':').is_some_and(|(source, _)| tracks_client_wait(source));
    if removed || !bounded_wait { progress(app, id, "untracked", None); }
}

#[tauri::command]
pub async fn open_install_client(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    let game = crate::find_game(&state, &id).ok_or("Game not found")?;
    if game.source == "steam" {
        return crate::steam_install::continue_transfer(&id).await;
    }
    if game.source == "ea" { return open_ea_library(app); }
    tauri::async_runtime::spawn_blocking(move || open(&app, &game, false)).await.map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn resume_external_install(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    let game = crate::find_game(&state, &id).ok_or("Game not found")?;
    start(&app, game, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ea_library_uses_the_client_or_official_download_site() {
        assert_eq!(ea_library_target(true), "origin2://library/open");
        assert_eq!(ea_library_target(false), "https://www.ea.com/ea-app");
    }

    #[test]
    fn epic_and_amazon_never_open_their_store_apps() {
        for (source, id) in [("amazon", "amzn1.adg.product.fixture"), ("epic", "An_Offer")] {
            assert!(!supports(source));
            assert!(target(source, id, true).is_none() && target(source, id, false).is_none());
        }
        assert!(!client_fallback("amazon"));
    }

    #[test]
    fn epics_launcher_is_only_the_way_out_and_only_where_it_is_installed() {
        assert!(client_fallback("epic") && !supports("epic"));
        assert_eq!(epic_install_target("An_Offer", true).as_deref(), Some("com.epicgames.launcher://apps/An_Offer?action=install"));
        assert!(epic_install_target("An_Offer", false).is_none());
        for bad in ["", "a b", "a/b", "a?x=1", "a%3Ab"] { assert!(epic_install_target(bad, true).is_none(), "{bad}"); }
    }

    #[test]
    fn battlenet_update_follows_the_agents_record_to_the_end() {
        use crate::battlenet_agent::{parse, tests::record};
        let old = "a3821180eceeda683cf6c7794172f390";
        let new = "ffff1180eceeda683cf6c7794172f390";
        let at = |flags, build, update| parse(&record("wlby", "wlby", "E:/Games/Crash", flags, build, update)).pop();
        let id = "battlenet:wlby";
        let minute = Duration::from_secs(60);
        // Battle.net not started yet: Aster waits, then says it saw nothing.
        let idle = at((true, true, true), old, Some((1.0, 10, 0)));
        assert_eq!(battlenet_update_step(id, idle.as_ref(), old, false, minute), UpdateStep::Waiting);
        assert_eq!(battlenet_update_step(id, idle.as_ref(), old, false, 11 * minute), UpdateStep::Unconfirmed);
        // A pending update without a download never reads as installing.
        let pending = at((true, true, false), old, Some((1.0, 10, 0)));
        assert_eq!(battlenet_update_step(id, pending.as_ref(), old, false, minute), UpdateStep::Waiting);
        // The download, then the step after it, then done.
        let moving = at((true, true, false), old, Some((0.5, 1000, 500)));
        let UpdateStep::Moving(progress) = battlenet_update_step(id, moving.as_ref(), old, false, minute) else { panic!() };
        assert_eq!((progress.state.as_str(), progress.percent, progress.downloaded, progress.total), ("downloading", 50.0, 500, 1000));
        let UpdateStep::Moving(after) = battlenet_update_step(id, pending.as_ref(), old, true, minute) else { panic!() };
        assert_eq!(after.state, "installing");
        let ready = at((true, true, true), new, Some((1.0, 1000, 0)));
        assert_eq!(battlenet_update_step(id, ready.as_ref(), old, true, minute), UpdateStep::Done);
        // Finished between two looks: the new build is enough.
        assert_eq!(battlenet_update_step(id, ready.as_ref(), old, false, minute), UpdateStep::Done);
        assert_eq!(battlenet_update_step(id, None, old, true, LIMIT), UpdateStep::Expired);
    }

    #[test]
    fn ea_update_ends_on_the_new_version_or_stops_with_a_reason() {
        let minute = Duration::from_secs(60);
        let offer = crate::ea_offers::Offer { offer: "Origin.OFR.50.0001".into(), latest: Some("1.108.335.1020".into()), ..Default::default() };
        let start = "1.107.151.1020";
        let look = |version: Option<&'static str>| EaLook { version, game_running: false, app_missing: Duration::ZERO, quiet: minute, elapsed: minute };
        let step = |look: EaLook| ea_update_step(start, Some(&offer), &look);
        assert_eq!(step(look(Some(start))), EaStep::Waiting);
        // The manifest can be missing for a moment while the EA app rewrites it.
        assert_eq!(step(look(None)), EaStep::Waiting);
        // A first patch of several is not the end; the version EA serves is.
        assert_eq!(step(look(Some("1.107.200.1020"))), EaStep::Waiting);
        assert_eq!(step(look(Some("1.108.335.1020"))), EaStep::Done);
        // The game started instead of updating: the row stops at once.
        assert_eq!(step(EaLook { game_running: true, ..look(Some(start)) }), EaStep::GameStarted);
        // Updated and then played right away: the update still counts.
        assert_eq!(step(EaLook { game_running: true, ..look(Some("1.108.335.1020")) }), EaStep::Done);
        // The EA app takes a while to come up, then is plainly not there.
        assert_eq!(step(EaLook { app_missing: minute, ..look(Some(start)) }), EaStep::Waiting);
        assert_eq!(step(EaLook { app_missing: EA_APP_GRACE, ..look(Some(start)) }), EaStep::AppClosed);
        // A download keeps the folder changing for hours and is followed all along.
        assert_eq!(step(EaLook { elapsed: 180 * minute, ..look(Some(start)) }), EaStep::Waiting);
        // Nothing touched the folder: the update is waiting in the EA app.
        assert_eq!(step(EaLook { quiet: EA_QUIET_LIMIT, elapsed: EA_QUIET_LIMIT, ..look(Some(start)) }), EaStep::Unconfirmed);
        assert_eq!(step(EaLook { elapsed: LIMIT, ..look(Some(start)) }), EaStep::Unconfirmed);
        // Without catalogue data a changed manifest is the only sign there is.
        assert_eq!(ea_update_step("1.0.2", None, &look(Some("1.0.3"))), EaStep::Done);
        assert_eq!(ea_update_step("1.0.2", None, &look(Some("1.0.2"))), EaStep::Waiting);
    }

    #[test]
    fn ea_setup_steps_are_not_the_game_starting() {
        use std::path::Path;
        assert!(ea_game_image(Path::new(r"D:\EA Games\The Sims 4\Game\Bin\TS4_x64.exe")));
        assert!(!ea_game_image(Path::new(r"D:\EA Games\The Sims 4\__Installer\Touchup.exe")));
        assert!(!ea_game_image(Path::new(r"D:\EA Games\The Sims 4\__installer\vc\vc2015\redist\vc_redist.x64.exe")));
    }

    #[test]
    fn ea_folder_stamp_moves_when_a_file_arrives() {
        let root = std::env::temp_dir().join(format!("aster-ea-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(ea_folder_stamp(&root), None);
        std::fs::create_dir_all(root.join("Data")).unwrap();
        let before = ea_folder_stamp(&root).unwrap();
        assert_eq!(ea_folder_stamp(&root), Some(before));
        // A short pause, so the new file can't land inside the same tick of the clock.
        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(root.join("Data").join("patch.eatmp"), b"part").unwrap();
        assert!(ea_folder_stamp(&root).unwrap() > before);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn ea_update_opens_the_library_and_never_the_launch_link() {
        // The link the update opens holds no game, so the EA app has nothing to start.
        let opened = ea_library_target(true);
        assert!(!opened.contains("launch") && !opened.contains("offerIds"));
    }

    #[test]
    fn battlenet_install_counts_the_agents_record_as_evidence() {
        use crate::battlenet_agent::{parse, tests::record};
        let downloading = parse(&record("fenris", "fenris", "D:/Games/Diablo IV", (false, false, false), "", Some((0.1, 100, 90)))).pop();
        assert!(battlenet_evidence(downloading.as_ref()));
        let ready = parse(&record("fenris", "fenris", "D:/Games/Diablo IV", (true, true, true), "", Some((1.0, 100, 0)))).pop();
        assert!(!battlenet_evidence(ready.as_ref()));
        assert!(!battlenet_evidence(None));
    }

    #[test]
    fn selects_only_known_clients_and_keeps_gog_identity() {
        assert_eq!(target("gog", "1207654321", true).as_deref(), Some("goggalaxy://openGameView/1207654321"));
        assert_eq!(target("gog", "1207654321", false).as_deref(), Some("https://www.gog.com/account"));
        assert!(target("gog", "1?open=https://example.com", true).is_none());
        assert!(target("epic", "../bad", true).is_none());
        assert!(target("steam", "1200", true).is_none());
    }
}
