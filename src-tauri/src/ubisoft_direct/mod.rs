//! Ubisoft games without the Ubisoft Connect window: the account's session, the Demux socket
//! and the CDN downloads that Aster's store queue runs (store_ubisoft.rs).
//!
//! The protocol code in this folder is ported from Efxlve Launcher (GPL-3.0,
//! https://github.com/efxlve/efxlve_launcher), src-tauri/src/companion/ubi_direct/, which follows
//! the Demux and CDN notes published by YoobieRE and proved by Optima.
//!
//! Rules that come from Efxlve's own findings and stay here:
//! - Ubisoft allows one live Demux socket per account: opening one while Ubisoft Connect runs
//!   signs Connect out. Nothing here connects while Connect is running.
//! - A new session minted under Connect's app id may sign an installed Connect out (Efxlve's notes;
//!   never measured here). So with Connect installed nothing renews the session in the background:
//!   it is kept as it is, with its long-lived token, and renewed only for something the player has
//!   just asked for (an install, an update, a check of the files), which a sign-in would do anyway.
//!   Andrea, 23 Dec: people who signed in must not be asked to sign in again.
//! - Only an explicit 401/403 from Ubisoft, or Demux refusing the ticket, ends the session. A
//!   timeout or a server error keeps it for the next try.
//! - Games whose program asks Ubisoft's runtime for the licence keep starting through Connect.
#![allow(dead_code)]

mod auth;
pub(crate) mod codec;
pub(crate) mod config;
pub(crate) mod install;
pub(crate) mod loader;
pub(crate) mod manifest;
mod proto;
pub(crate) mod set_aside;
mod signin;
pub(crate) mod verify;
mod wire;

pub(crate) use signin::sign_in;
pub(crate) use wire::Demux;

use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use tauri::{AppHandle, Emitter, Manager};

use crate::failure::{Code, Failure};
use crate::store::AppState;

/// Marker strings the vendored code returns; `failure` turns them into typed failures.
pub(crate) const SESSION_EXPIRED: &str = "ubisoft: session expired";
pub(crate) const CANCELED: &str = "canceled";
const SIGNED_OUT: &str = "ubisoft: signed out";
const CLIENT_RUNNING: &str = "ubisoft: client running";

const APP_ID: &str = "f68a4bb5-608a-4ff2-8123-be8ef797e0a6";
const GENOME_ID: &str = "954e66a0-be1b-4aa0-9690-fb75201e4e9e";
const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 (KHTML, like Gecko) ConnectPC Safari/537.36";
const SESSIONS_URL: &str = "https://public-ubiservices.ubi.com/v3/profiles/sessions";

pub(crate) const CLIENT_RUNNING_FAILURE: Failure =
    Failure::fixed(Code::UbisoftClientRunning, "Close Ubisoft Connect, then try again");
pub(crate) const SIGN_IN_AGAIN: Failure =
    Failure::fixed(Code::UbisoftSignInAgain, "Sign in to Ubisoft again in Settings → General → Accounts");
pub(crate) const NETWORK: Failure =
    Failure::fixed(Code::UbisoftNetwork, "Ubisoft's servers didn't answer. Try again in a moment.");
pub(crate) const UNAVAILABLE: Failure =
    Failure::fixed(Code::UbisoftUnavailable, "Ubisoft couldn't prepare this download");
pub(crate) const NOT_OWNED: Failure =
    Failure::fixed(Code::UbisoftNotOwned, "This game isn't on the signed-in Ubisoft account");
pub(crate) const NO_DOWNLOAD: Failure =
    Failure::fixed(Code::UbisoftNoDownload, "Ubisoft has no download of this game for PC");
pub(crate) const WRITE_FAILED: Failure =
    Failure::fixed(Code::UbisoftWriteFailed, "Aster couldn't write the game files");
pub(crate) const VERIFICATION_FAILED: Failure =
    Failure::fixed(Code::UbisoftVerificationFailed, "The downloaded files didn't match Ubisoft's checks");

static APP: OnceLock<AppHandle> = OnceLock::new();
/// One renewal at a time, whoever asks: two at once would race to save different tickets.
static SESSION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The account session the sign-in page received. Kept sealed in the profile
/// (`Accounts::ubisoft_session`), never logged.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Session {
    #[serde(default)]
    pub ticket: String,
    #[serde(rename = "sessionId", default)]
    pub session_id: String,
    #[serde(rename = "userId", default)]
    pub user_id: String,
    #[serde(rename = "nameOnPlatform", default)]
    pub name: String,
    /// The long-lived token that renews the session when Connect isn't installed.
    #[serde(rename = "rememberMeTicket", default)]
    pub remember: String,
}

impl Session {
    fn usable(&self) -> bool {
        !self.ticket.trim().is_empty() && !self.session_id.trim().is_empty()
    }
}

pub(crate) fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

fn stored(state: &AppState) -> Option<Session> {
    let user = state.user.lock().unwrap();
    let raw = user.accounts.ubisoft_session.as_str();
    if raw.is_empty() { return None; }
    serde_json::from_str::<Session>(raw).ok().filter(Session::usable)
}

/// Whether a Ubisoft account is signed in to Aster.
pub(crate) fn signed_in(state: &AppState) -> bool {
    stored(state).is_some()
}

/// The account's name on Ubisoft, for the Accounts card.
pub(crate) fn account_name(state: &AppState) -> Option<String> {
    stored(state).map(|session| session.name).filter(|name| !name.trim().is_empty())
}

pub(crate) fn save(state: &AppState, session: &Session) -> Result<(), String> {
    let text = serde_json::to_string(session).map_err(|_| "Could not save the Ubisoft account")?;
    let mut user = state.user.lock().unwrap();
    let previous = std::mem::replace(&mut user.accounts.ubisoft_session, text);
    if let Err(error) = state.save_user_checked(&user) {
        user.accounts.ubisoft_session = previous;
        return Err(error);
    }
    Ok(())
}

pub(crate) fn sign_out(state: &AppState) -> Result<(), String> {
    let mut user = state.user.lock().unwrap();
    if user.accounts.ubisoft_session.is_empty() { return Ok(()); }
    let previous = std::mem::take(&mut user.accounts.ubisoft_session);
    if let Err(error) = state.save_user_checked(&user) {
        user.accounts.ubisoft_session = previous;
        return Err(error);
    }
    Ok(())
}

/// Ubisoft refused this session: it goes, and the player hears it once. A newer session saved
/// in the meantime (a sign-in a moment ago) stays.
fn lose(app: &AppHandle, session: &Session) {
    let state = app.state::<AppState>();
    let cleared = {
        let mut user = state.user.lock().unwrap();
        let current = serde_json::from_str::<Session>(&user.accounts.ubisoft_session).ok();
        if current.is_some_and(|current| current.ticket == session.ticket) {
            let previous = std::mem::take(&mut user.accounts.ubisoft_session);
            if state.save_user_checked(&user).is_err() {
                user.accounts.ubisoft_session = previous;
                false
            } else { true }
        } else { false }
    };
    if cleared {
        crate::failure::warn(Code::UbisoftSignInAgain, "ubisoft session refused by Ubisoft, signed out");
        let _ = app.emit("ubisoft-sign-in-lost", ());
    }
}

const CLIENT_PROCESSES: [&str; 3] = ["upc.exe", "UbisoftConnect.exe", "Uplay.exe"];

/// Whether Ubisoft Connect is running on this PC.
pub(crate) fn client_running() -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut processes = System::new();
    processes.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    processes.processes().values().any(|process| {
        let name = process.name().to_string_lossy();
        CLIENT_PROCESSES.iter().any(|client| client.eq_ignore_ascii_case(&name))
    })
}

/// Connect is downloading a game right now: one of the games it records is not complete and Connect is
/// writing to the disk. Ending it then would stop that download.
#[cfg(windows)]
fn client_downloading() -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let Ok(installs) = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs") else { return false; };
    let unfinished = installs.enum_keys().flatten()
        .filter_map(|key| installs.open_subkey(&key).ok()?.get_value::<String, _>("InstallDir").ok())
        .any(|dir| crate::client_lifecycle::ubisoft_state_installed(std::path::Path::new(dir.trim_end_matches(['\\', '/']))) == Some(false));
    if !unfinished { return false; }
    let kind = ProcessRefreshKind::nothing().with_disk_usage();
    let mut processes = System::new();
    processes.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    std::thread::sleep(std::time::Duration::from_millis(700));
    processes.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    let written: u64 = processes.processes().values()
        .filter(|process| CLIENT_PROCESSES.iter().any(|client| client.eq_ignore_ascii_case(&process.name().to_string_lossy())))
        .map(|process| process.disk_usage().written_bytes).sum();
    crate::log::info(&format!("ubisoft: Connect has a game not yet complete, it wrote {} KB in the last moment", written / 1024));
    written >= 256 * 1024
}

/// Closes Ubisoft Connect, in the tray or with its window open, so that Aster can use the account and
/// Connect reads its games again when it next starts (Andrea, 23 Dec: «chiudi Ubisoft Connect se è aperto
/// in background»). Left alone only while a game it started runs: that game needs it.
pub(crate) fn close_idle_client() {
    #[cfg(windows)]
    {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
        let mut processes = System::new();
        processes.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
        let named = |names: &[&str]| processes.processes().iter()
            .filter(|(_, process)| names.iter().any(|name| process.name().to_string_lossy().eq_ignore_ascii_case(name)))
            .map(|(pid, _)| pid.as_u32()).collect::<Vec<_>>();
        let clients = named(&CLIENT_PROCESSES);
        if clients.is_empty() { return; }
        if !named(&["UbisoftGameLauncher.exe", "UbisoftGameLauncher64.exe"]).is_empty() {
            crate::log::info("ubisoft: Connect left open, a game it started is running");
            return;
        }
        if client_downloading() {
            crate::log::info("ubisoft: Connect left open, it is downloading a game");
            return;
        }
        for pid in &clients {
            if let Err(reason) = crate::launcher::terminate(&processes, *pid) {
                crate::log::warn(&format!("ubisoft: Connect could not be closed ({reason})"));
            }
        }
        let start = std::time::Instant::now();
        while client_running() && start.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        crate::log::info(&format!("ubisoft: Connect closed for Aster's own install or removal, still running={}", client_running()));
    }
}

/// Whether Ubisoft Connect is installed on this PC.
pub(crate) fn client_installed() -> bool {
    #[cfg(windows)]
    {
        crate::library::reg::hklm_str(r"SOFTWARE\WOW6432Node\Ubisoft\Launcher", "InstallDir")
            .map(std::path::PathBuf::from)
            .is_some_and(|dir| CLIENT_PROCESSES.iter().any(|exe| dir.join(exe).is_file()))
    }
    #[cfg(not(windows))]
    { false }
}

/// A Demux error that means the ticket itself was refused, not a network or client-build fault.
fn is_auth_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("rejected the ticket")
        || lower.contains("no authenticate_rsp")
        || lower.contains("unauthorized")
        || lower.contains("forbidden")
        || lower.contains("expired=true")
        || lower.contains("multiplelogin")
        || lower.contains("invalid ticket")
        || lower == SESSION_EXPIRED
}

fn http() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .https_only(true)
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|_| "Ubisoft client unavailable".to_string())
}

fn header(map: &mut reqwest::header::HeaderMap, name: &'static str, value: &str) {
    if let Ok(value) = reqwest::header::HeaderValue::from_str(value) {
        map.insert(name, value);
    }
}

fn headers(session: &Session, authorization: &str, origin: &str) -> reqwest::header::HeaderMap {
    let mut map = reqwest::header::HeaderMap::new();
    header(&mut map, "Authorization", authorization);
    header(&mut map, "Ubi-AppId", APP_ID);
    header(&mut map, "Ubi-GenomeId", GENOME_ID);
    header(&mut map, "Ubi-SessionId", &session.session_id);
    header(&mut map, "Accept", "*/*");
    header(&mut map, "Content-Type", "application/json");
    header(&mut map, "ubi-localecode", "en-US");
    header(&mut map, "Origin", origin);
    header(&mut map, "Referer", origin);
    map
}

/// Why a renewal stopped. Only `Rejected` may end the session.
enum Renewal {
    Renewed(Session),
    Rejected,
    Unavailable,
}

fn applied(session: &Session, value: &serde_json::Value) -> Option<Session> {
    let ticket = value.get("ticket")?.as_str()?.trim().to_string();
    if ticket.is_empty() { return None; }
    let mut next = session.clone();
    next.ticket = ticket;
    let text = |field: &str| value.get(field).and_then(|v| v.as_str()).filter(|v| !v.is_empty()).map(str::to_owned);
    if let Some(id) = text("sessionId") { next.session_id = id; }
    if let Some(id) = text("userId") { next.user_id = id; }
    if let Some(name) = text("nameOnPlatform") { next.name = name; }
    if let Some(token) = text("rememberMeTicket") { next.remember = token; }
    Some(next)
}

async fn renew_with(client: &reqwest::Client, session: &Session, put: bool, authorization: String, origin: &str) -> Renewal {
    let request = if put { client.put(SESSIONS_URL) } else { client.post(SESSIONS_URL) };
    let Ok(response) = request.headers(headers(session, &authorization, origin))
        .json(&serde_json::json!({ "rememberMe": true })).send().await else { return Renewal::Unavailable };
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Renewal::Rejected;
    }
    if !status.is_success() { return Renewal::Unavailable; }
    match response.json::<serde_json::Value>().await.ok().and_then(|value| applied(session, &value)) {
        Some(next) => Renewal::Renewed(next),
        None => Renewal::Unavailable,
    }
}

/// The same three steps Efxlve takes: extend the session, ask for a new ticket with the
/// current one, then with the remember-me token. Never called while Connect is installed.
async fn renew(session: &Session) -> Result<Option<Session>, ()> {
    let Ok(client) = http() else { return Ok(None) };
    let ticket = format!("Ubi_v1 t={}", session.ticket);
    let put = renew_with(&client, session, true, ticket.clone(), "https://store.ubi.com").await;
    let put_rejected = matches!(put, Renewal::Rejected);
    if let Renewal::Renewed(next) = put { return Ok(Some(next)); }
    if let Renewal::Renewed(next) = renew_with(&client, session, false, ticket, "https://store.ubi.com").await {
        return Ok(Some(next));
    }
    let mut remember_rejected = false;
    if !session.remember.is_empty() {
        match renew_with(&client, session, false, format!("rm_v1 t={}", session.remember), "https://connect.ubisoft.com").await {
            Renewal::Renewed(next) => return Ok(Some(next)),
            Renewal::Rejected => remember_rejected = true,
            Renewal::Unavailable => {}
        }
    }
    // Refused for good only when the long-lived token was refused, or there is none and the
    // short ticket was refused.
    if remember_rejected || (session.remember.is_empty() && put_rejected) { Err(()) } else { Ok(None) }
}

/// One Demux connection for the signed-in account, for work nobody asked for just now (a check for
/// updates): with Connect installed an expired session is left as it is. Refuses while Ubisoft
/// Connect runs (see the module notes).
pub(crate) async fn connect_demux() -> Result<(Demux, Session), String> {
    connect_as(false).await
}

/// The same for something the player asked for just now: the session is renewed when Ubisoft asks
/// for it, with Connect installed too.
pub(crate) async fn connect_demux_for_player() -> Result<(Demux, Session), String> {
    connect_as(true).await
}

async fn connect_as(player: bool) -> Result<(Demux, Session), String> {
    let app = APP.get().ok_or(SIGNED_OUT)?;
    if client_running() { return Err(CLIENT_RUNNING.into()); }
    let _one = SESSION.lock().await;
    let state = app.state::<AppState>();
    let session = stored(&state).ok_or(SIGNED_OUT)?;
    let first = match Demux::connect(&session.ticket, &session.session_id).await {
        Ok(demux) => return Ok((demux, session)),
        Err(error) => error,
    };
    if client_running() { return Err(CLIENT_RUNNING.into()); }
    if !is_auth_error(&first) { return Err(first); }
    let beside_client = client_installed();
    if beside_client && !player {
        // Kept, not thrown away: its long-lived token renews it the next time the player asks.
        return Err(SESSION_EXPIRED.into());
    }
    let next = match renew(&session).await {
        Ok(Some(next)) => next,
        Ok(None) => return Err(first),
        Err(()) => {
            lose(app, &session);
            return Err(SESSION_EXPIRED.into());
        }
    };
    let _ = save(&state, &next);
    if beside_client { crate::log::info("ubisoft: session renewed for what the player asked, with Ubisoft Connect installed"); }
    if let Ok(demux) = Demux::connect(&next.ticket, &next.session_id).await {
        return Ok((demux, next));
    }
    // A ticket scoped to the web pages: one exchange for the launcher's own.
    let exchanged = auth::exchange_demux_ticket(&next).await?;
    let demux = Demux::connect(&exchanged, &next.session_id).await?;
    Ok((demux, next))
}

/// The owned product behind an Aster game id (the Connect id that `uplay://launch` takes).
pub(crate) fn owned_product<'a>(owned: &'a [codec::OwnedGame], source_id: &str) -> Option<&'a codec::OwnedGame> {
    let id: u32 = source_id.parse().ok()?;
    let playable = |game: &&codec::OwnedGame| game.owned && !config::launch_spec(&game.configuration).exe.is_empty();
    owned.iter().filter(playable).find(|game| game.uplay_id == id)
        .or_else(|| owned.iter().filter(playable).find(|game| game.product_id == id))
        .or_else(|| owned.iter().find(|game| game.owned && (game.uplay_id == id || game.product_id == id)))
}

/// The account's playable games as (Connect id, name), for a library with no catalog linked.
pub(crate) fn owned_library(owned: &[codec::OwnedGame]) -> Vec<(String, String)> {
    owned_library_counted(owned).0
}

/// What became of the account's rows on the way to the library, for the log.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LibraryCount {
    pub rows: usize,
    pub not_owned: usize,
    pub addons: usize,
    pub no_start: usize,
    pub other_store: usize,
    pub unnamed: usize,
    pub repeated: usize,
    pub games: usize,
    /// Games listed that Aster can't start by itself: Ubisoft Connect installs and starts them.
    pub client_only: usize,
}

/// The same rule as the list read from Ubisoft Connect's own cache (ubisoft_library.rs): every
/// owned product that can be started and isn't an add-on or another store's copy. A game whose
/// program Aster can't find in the configuration stays in the library; Connect starts it.
pub(crate) fn owned_library_counted(owned: &[codec::OwnedGame]) -> (Vec<(String, String)>, LibraryCount) {
    use std::collections::{HashMap, HashSet};
    let addons: HashSet<u32> = owned.iter().flat_map(|game| config::addon_ids(&game.configuration)).collect();
    let mut count = LibraryCount { rows: owned.len(), ..Default::default() };
    let mut index: HashMap<u32, usize> = HashMap::new();
    let mut rows: Vec<(u32, String, bool)> = Vec::new();
    for game in owned {
        let yaml = game.configuration.as_str();
        if !game.owned { count.not_owned += 1; continue; }
        if config::is_addon(yaml) || addons.contains(&game.product_id) { count.addons += 1; continue; }
        if !config::has_start_game(yaml) { count.no_start += 1; continue; }
        let playable = !config::launch_spec(yaml).exe.is_empty();
        if !playable && config::third_party(yaml) { count.other_store += 1; continue; }
        let Some(name) = config::game_name(yaml) else { count.unnamed += 1; continue };
        let id = if game.uplay_id != 0 { game.uplay_id } else { game.product_id };
        match index.get(&id) {
            // Editions share a Connect id: the one Aster can start names the game.
            Some(&at) => {
                count.repeated += 1;
                if playable && !rows[at].2 { rows[at] = (id, name, true); }
            }
            None => {
                index.insert(id, rows.len());
                rows.push((id, name, playable));
            }
        }
    }
    count.games = rows.len();
    count.client_only = rows.iter().filter(|row| !row.2).count();
    (rows.into_iter().map(|(id, name, _)| (id.to_string(), name)).collect(), count)
}

/// A typed failure for an error from the vendored code. The words of the raw error can carry
/// file paths: they never reach the player, and the log keeps only the code.
pub(crate) fn failure(error: &str) -> Failure {
    let lower = error.to_ascii_lowercase();
    if error == CANCELED { return Failure::canceled(); }
    // Also when it comes wrapped in the words of a lost connection («…; Demux reconnect failed: …»).
    if error.ends_with(CLIENT_RUNNING) { return CLIENT_RUNNING_FAILURE; }
    if error == SIGNED_OUT || error == SESSION_EXPIRED || is_auth_error(error) { return SIGN_IN_AGAIN; }
    if lower.contains("not in the owned library") { return NOT_OWNED; }
    if lower.contains("no ubisoft cdn build") { return NO_DOWNLOAD; }
    if lower.starts_with("integrity:") || lower.contains("bytes but the manifest says") { return VERIFICATION_FAILED; }
    // "writing Demux frame" is the socket, not the disk: it falls through to the network below.
    let socket = lower.contains("demux");
    if (!socket && ["creating ", "writing ", "renaming ", "flushing ", "stat "].iter().any(|step| lower.starts_with(step)))
        || lower.contains("manifest path") {
        return WRITE_FAILED;
    }
    if wire::is_transient_service_close(error) || ["fetching", "reading", "connecting", "tls", "timed out", "dns", "reconnect", "demux frame"]
        .iter().any(|word| lower.contains(word)) {
        return NETWORK;
    }
    UNAVAILABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(product_id: u32, uplay_id: u32, exe: bool) -> codec::OwnedGame {
        let configuration = if exe {
            "root:\n  name: Test Game\nstart_game:\n  online:\n    executables:\n      - path:\n          relative: game.exe\n".to_string()
        } else { "root:\n  name: Extra\n".to_string() };
        codec::OwnedGame { product_id, uplay_id, owned: true, configuration, ..Default::default() }
    }

    #[test]
    fn the_connect_id_finds_the_playable_product() {
        let rows = vec![owned(10, 4, false), owned(11, 4, true), owned(4, 99, true)];
        assert_eq!(owned_product(&rows, "4").map(|game| game.product_id), Some(11));
        assert_eq!(owned_product(&rows, "99").map(|game| game.product_id), Some(4));
        assert!(owned_product(&rows, "x").is_none());
        let library = owned_library(&rows);
        assert_eq!(library, vec![("4".to_string(), "Test Game".to_string()), ("99".to_string(), "Test Game".to_string())]);
    }

    #[test]
    fn the_library_keeps_every_startable_owned_game() {
        let row = |product_id: u32, configuration: &str| codec::OwnedGame {
            product_id, owned: true, configuration: configuration.to_string(), ..Default::default()
        };
        let rows = vec![
            // Named by a key of the default localization, started by a registry path.
            row(1, "root:\n  name: l1\n  start_game:\n    offline:\n      executables:\n        - path:\n            register: HKEY_LOCAL_MACHINE\\SOFTWARE\\Ubisoft\\Old\\Exe\n  addons:\n    - id: 3\n      name: Pack\nlocalizations:\n  default:\n    l1: Old Game\n    l10: Wrong\n"),
            row(2, "root:\n  name: DLC\n  is_ulc: yes\n  start_game:\n    online:\n      executables:\n        - path:\n            relative: a.exe\n"),
            row(3, "root:\n  name: Pack\n  start_game:\n    online:\n      executables:\n        - path:\n            relative: b.exe\n"),
            row(4, "root:\n  name: Steam Copy\n  third_party_platform:\n    name: Steam\n  start_game:\n    steam:\n      game_id: 1\n"),
            row(5, "root:\n  name: l1\n  start_game:\n    online:\n      executables:\n        - path:\n            relative: c.exe\n"),
        ];
        let (library, count) = owned_library_counted(&rows);
        assert_eq!(library, vec![("1".to_string(), "Old Game".to_string())]);
        assert_eq!(count, LibraryCount { rows: 5, addons: 2, other_store: 1, unnamed: 1, games: 1, client_only: 1, ..Default::default() });
    }

    #[test]
    fn errors_become_typed_failures() {
        assert!(failure(CANCELED).is(Code::StoreCanceled));
        assert!(failure(CLIENT_RUNNING).is(Code::UbisoftClientRunning));
        assert!(failure(SESSION_EXPIRED).is(Code::UbisoftSignInAgain));
        assert!(failure("Demux rejected the ticket (expired=true, banned=false)").is(Code::UbisoftSignInAgain));
        assert!(failure("product 4 is not in the owned library").is(Code::UbisoftNotOwned));
        assert!(failure("integrity: a.pak slice 3: size 1 != 2").is(Code::UbisoftVerificationFailed));
        assert!(failure("writing C:\\Games\\a.pak.aster-part: denied").is(Code::UbisoftWriteFailed));
        assert!(failure("Ubisoft closed the connection").is(Code::UbisoftNetwork));
        assert!(failure("writing Demux frame: timed out").is(Code::UbisoftNetwork), "the socket, not the disk");
        assert!(failure("connecting to dmx.upc.ubisoft.com:443: timed out").is(Code::UbisoftNetwork));
        assert!(failure("renaming C:\\Games\\a.pak: denied").is(Code::UbisoftWriteFailed));
        assert!(failure("something else").is(Code::UbisoftUnavailable));
    }

    #[test]
    fn a_session_needs_its_ticket_and_id() {
        let session: Session = serde_json::from_str(r#"{"ticket":"t","sessionId":"s","nameOnPlatform":"n"}"#).unwrap();
        assert!(session.usable());
        assert!(!Session { ticket: "t".into(), ..Default::default() }.usable());
    }
}
