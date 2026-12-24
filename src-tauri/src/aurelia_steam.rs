//! Steam installs without the Steam window.
//!
//! The download is done by Aurelia (https://github.com/Drackrath/Aurelia, by Drackrath,
//! GPL-3.0-or-later), built into Aster as a library. It signs in with its own Steam session,
//! approved once from the Steam app on the phone, downloads the depots into the Steam library
//! the player picked and writes the appmanifest Steam reads.
//!
//! A Steam that is already open only reads new appmanifests when it starts again: until then
//! steam://rungameid answers that the game isn't installed. For that gap the game starts the
//! way launchme (https://github.com/uxandai/launchme, by uxandai, GPL-3.0-or-later) and
//! Aurelia start Windows games: its own executable, with its app id in the environment and the
//! open Steam beside it (Aurelia's src/steam_client/process.rs, launchme's src/app/aurelia.cpp).
//! Aster never writes steam_appid.txt and never accepts an agreement: a game that shows one
//! waits for Steam. Updates, file checks, moves and uninstalls are in aurelia_library.rs.
//!
//! Part of Aster, GPL-3.0-or-later.
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use aurelia::core::models::{DepotPlatform, DownloadProgressState, DownloadState, QrEvent};
use aurelia::steam_client::{DlcSelection, InstallOptions, LaunchOptionInfo, SteamClient};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};

use crate::install::{self, Progress};
use crate::model::Game;
use crate::store::AppState;
use crate::store_game_operations::disk_space::{self, Reservation};

const BASE: u64 = 76561197960265728;
const UNAVAILABLE: &str = "Installs without the Steam window are unavailable";
const OTHER_ACCOUNT: &str = "Approve the sign-in with the Steam account Aster uses";
const CANCELED: &str = "Sign-in canceled";
const NOT_CONFIRMED: &str = "Steam didn't confirm the sign-in";
const BUSY: &str = "A sign-in is already in progress";
pub(crate) const WEB_FAILED: &str = "Steam approved the sign-in, but its web session didn't open. Try again or sign in another way";
pub(crate) const NO_ROOM: &str = "Not enough disk space";
pub(crate) const INCOMPLETE: &str = "The download without the Steam window didn't finish";
pub(crate) const UNVERIFIED: &str = "Steam's record of this game wasn't written";
pub(crate) const RESTART_STEAM: &str = "Steam needs to restart once to finish setting up this game. Close Steam and open it again, then play";
const START_FAILED: &str = "Couldn't start the game";

// Aurelia's own program raises the stack to 16 MiB: its Steam futures are deep.
static RUNTIME: LazyLock<Option<tokio::runtime::Runtime>> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("steam-downloads")
        .thread_stack_size(16 * 1024 * 1024)
        .enable_all()
        .build()
        .ok()
});

fn folder() -> PathBuf {
    crate::paths::get().data().join("steam-downloads")
}

/// Aurelia keeps its session and settings in the folder named by AURELIA_CONFIG_DIR. Point it
/// inside Aster's data before any Aurelia call, so a separate Aurelia install is never touched.
pub(crate) fn runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    static READY: OnceLock<bool> = OnceLock::new();
    let ready = *READY.get_or_init(|| {
        let dir = folder();
        if std::fs::create_dir_all(&dir).is_err() { return false; }
        std::env::set_var("AURELIA_CONFIG_DIR", &dir);
        true
    });
    if !ready { return Err(UNAVAILABLE.into()); }
    RUNTIME.as_ref().ok_or_else(|| UNAVAILABLE.to_owned())
}

async fn on_runtime<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> Result<T, String> {
    runtime()?.spawn(work).await.map_err(|_| UNAVAILABLE.to_owned())
}

fn session_file() -> PathBuf {
    folder().join("session.json")
}

/// The Steam account of the saved session, when there is one with a token. Err when the file is
/// there but couldn't be read now (the key in Windows' Credential Manager not available yet, the
/// file busy): that is not a missing sign-in and is read again later.
async fn saved_account() -> Result<Option<u64>, ()> {
    let session = aurelia::core::config::load_session().await.map_err(|_| ())?;
    let Some(token) = session.refresh_token.as_ref() else { return Ok(None) };
    if token.expose().trim().is_empty() { return Ok(None); }
    Ok(session.steam_id)
}

/// When the last unreadable session was tried, so a failing read isn't repeated in a tight loop.
static LAST_FAILED_READ: Mutex<Option<Instant>> = Mutex::new(None);

fn read_again_now() -> bool {
    LAST_FAILED_READ.lock().unwrap_or_else(|e| e.into_inner()).is_none_or(|at| at.elapsed() >= Duration::from_secs(15))
}

fn settle_read(read: Result<Option<u64>, ()>) -> Option<u64> {
    match read {
        Ok(account) => {
            remember_link(account);
            account
        }
        Err(()) => {
            *LAST_FAILED_READ.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            crate::log::warn("steam downloads: the saved Steam sign-in couldn't be read now; trying again later");
            None
        }
    }
}

/// None until the session was read once in this run.
static LINKED: Mutex<Option<Option<u64>>> = Mutex::new(None);

fn remember_link(account: Option<u64>) {
    *LINKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(account);
}

fn known_link() -> Option<Option<u64>> {
    *LINKED.lock().unwrap_or_else(|e| e.into_inner())
}

/// For threads outside any async runtime, like the install workers.
fn linked_account() -> Option<u64> {
    if let Some(known) = known_link() { return known; }
    // Without the file there is nothing to decrypt and no reason to open the credential store.
    if !session_file().is_file() {
        remember_link(None);
        return None;
    }
    if !read_again_now() { return None; }
    let read = runtime().map_err(|_| ()).and_then(|rt| rt.block_on(saved_account()));
    settle_read(read)
}

async fn linked_account_async() -> Option<u64> {
    if let Some(known) = known_link() { return known; }
    if !session_file().is_file() {
        remember_link(None);
        return None;
    }
    if !read_again_now() { return None; }
    let read = on_runtime(saved_account()).await.unwrap_or(Err(()));
    settle_read(read)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DownloadsStatus {
    linked: bool,
    /// The session belongs to the Steam account Aster shows. False when either is missing.
    same_account: bool,
    /// Aster's Steam sign-in itself was this QR approval: it ends only with Sign out.
    with_sign_in: bool,
}

fn aster_account(app: &AppHandle) -> Option<u64> {
    let state = app.state::<AppState>();
    let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
    crate::accounts::steam_identity(&user.accounts).1
}

fn by_qr(app: &AppHandle, account: Option<u64>) -> bool {
    let state = app.state::<AppState>();
    let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
    crate::accounts::signed_in_by_qr(&user.accounts, account)
}

fn status(app: &AppHandle, account: Option<u64>) -> DownloadsStatus {
    let same_account = account.is_some() && account == aster_account(app);
    DownloadsStatus { linked: account.is_some(), same_account, with_sign_in: same_account && by_qr(app, account) }
}

#[tauri::command]
pub(crate) async fn steam_downloads_status(app: AppHandle) -> Result<DownloadsStatus, String> {
    Ok(status(&app, linked_account_async().await))
}

static SIGN_IN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static SIGN_IN_TASK: Mutex<Option<tokio::task::AbortHandle>> = Mutex::new(None);

/// Show a QR code for the Steam app on the phone. Codes and the scan arrive as
/// "steam-downloads-qr" events; the reply comes once the phone approves.
#[tauri::command]
pub(crate) async fn steam_downloads_sign_in(app: AppHandle) -> Result<DownloadsStatus, String> {
    let _one = SIGN_IN.try_lock().map_err(|_| BUSY)?;
    let (account, _) = qr_sign_in(&app, aster_account(&app), false).await?;
    crate::log::info("steam downloads: signed in");
    Ok(status(&app, account))
}

/// Aster's one Steam sign-in: the same QR approval gives the download session above and,
/// from it, the web session Aster's library, playtime and achievements reads use. Steam
/// accepts a web access token minted from a Steam client session as the steamLoginSecure
/// cookie (Aurelia's SteamClient::web_session does the same for its market reads), so the
/// cookie goes into Aster's own browser profile and those reads work as after a sign-in on
/// Steam's page. Resolves with the account once the cookie is in place.
pub(crate) async fn sign_in_everywhere(app: &AppHandle) -> Result<u64, String> {
    let _one = SIGN_IN.try_lock().map_err(|_| BUSY)?;
    let (account, web) = qr_sign_in(app, None, true).await?;
    let (Some(account), Some((id, token))) = (account, web) else { return Err(WEB_FAILED.into()) };
    if id != account { return Err(WEB_FAILED.into()); }
    let _ = app.emit_to("main", "steam-downloads-qr", json!({ "step": "approved" }));
    set_web_cookies(app, id, token.expose()).await?;
    crate::log::info("steam: signed in by QR");
    Ok(account)
}

/// The hosts Steam's own web sign-in sets steamLoginSecure on.
const WEB_HOSTS: [&str; 4] = ["store.steampowered.com", "steamcommunity.com", "help.steampowered.com", "checkout.steampowered.com"];

/// Expiry of the access token, from its JWT payload. Steam's are about a day long.
fn token_lifetime(token: &str) -> u64 {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let exp = token.split('.').nth(1)
        .and_then(|part| URL_SAFE_NO_PAD.decode(part.trim_end_matches('=')).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|payload| payload["exp"].as_u64());
    exp.map_or(86_400, |exp| exp.saturating_sub(now)).clamp(60, 2 * 86_400)
}

/// Host-only cookies, like the ones Steam's page sets, so they replace an older sign-in
/// instead of sitting beside it. The main window shares the profile the Steam reads use.
async fn set_web_cookies(app: &AppHandle, steam_id: u64, token: &str) -> Result<(), String> {
    let window = app.get_webview_window("main").ok_or(WEB_FAILED)?;
    let age = token_lifetime(token);
    let cookies: Vec<String> = WEB_HOSTS.iter().map(|host| format!(
        "steamLoginSecure={steam_id}%7C%7C{token}; Domain={host}; Path=/; Secure; HttpOnly; SameSite=None; Max-Age={age}")).collect();
    tauri::async_runtime::spawn_blocking(move || {
        for raw in cookies {
            let cookie = tauri::webview::Cookie::parse(raw).map_err(|_| WEB_FAILED)?;
            window.set_cookie(cookie).map_err(|_| WEB_FAILED)?;
        }
        Ok::<_, &str>(())
    }).await.map_err(|_| WEB_FAILED)?.map_err(|error| {
        crate::log::warn("steam: the web session cookie wasn't saved");
        error.to_owned()
    })
}

/// What renewing the web session from the saved QR sign-in came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Renewal {
    Renewed,
    /// Steam itself refused the saved sign-in (revoked, password changed, account gone). Only
    /// this counts as a lost sign-in: like launchme's `signed_out`, it is never a guess.
    Lost,
    /// No answer, offline, rate limited, too soon after the last try: the sign-in may well be
    /// fine, so nothing is reported and nobody is signed out.
    Unavailable,
    /// This account didn't sign in by QR: the old web sign-in rules apply.
    NotLinked,
}

/// Steam's web token lasts about a day and the profile has no refresh cookie of Steam's own,
/// so an expired web session is renewed from the saved QR session, at most every 10 minutes.
/// Errors are read with Aurelia's own classification (Aurelia by Drackrath).
pub(crate) async fn renew_web_session(app: &AppHandle, account: u64) -> Renewal {
    use aurelia::core::error::{classify, ErrorKind};
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if linked_account_async().await != Some(account) { return Renewal::NotLinked; }
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|at| at.elapsed() < Duration::from_secs(600)) { return Renewal::Unavailable; }
        *last = Some(Instant::now());
    }
    let minted = on_runtime(async move {
        let mut client = SteamClient::new().map_err(|_| Renewal::Unavailable)?;
        if let Err(error) = client.restore_session().await {
            let refused = matches!(classify(&error).kind,
                ErrorKind::AuthRequired | ErrorKind::LoginExpired | ErrorKind::LoginDenied | ErrorKind::AccessDenied);
            return Err(if refused { Renewal::Lost } else { Renewal::Unavailable });
        }
        // Steam answered for another account: the saved sign-in is no longer this person's.
        if client.steam_id() != Some(account) { return Err(Renewal::Lost); }
        client.web_access_token().await.map_err(|_| Renewal::Unavailable)
    }).await.unwrap_or(Err(Renewal::Unavailable));
    let (id, token) = match minted {
        Ok((id, token)) if id == account => (id, token),
        Ok(_) => return Renewal::Lost,
        Err(outcome) => {
            if outcome == Renewal::Lost { crate::log::warn("[steam.sign_in_lost] Steam refused the saved sign-in"); }
            else { crate::log::warn("[steam.renew_unavailable] the web session couldn't be renewed now; trying again later"); }
            return outcome;
        }
    };
    if set_web_cookies(app, id, token.expose()).await.is_ok() {
        crate::log::info("steam: web session renewed");
        Renewal::Renewed
    } else {
        Renewal::Unavailable
    }
}
/// The QR sign-in itself. With `web` it also mints the web access token while the new
/// session's connection is still open.
async fn qr_sign_in(app: &AppHandle, expected: Option<u64>, web: bool)
    -> Result<(Option<u64>, Option<(u64, aurelia::core::secret::Secret)>), String> {
    let events = app.clone();
    let task = runtime()?.spawn(async move {
        // The token is kept encrypted with a key in Windows' Credential Manager, as Aurelia does.
        if let Ok(mut config) = aurelia::core::config::load_launcher_config().await {
            if !config.encrypt_session {
                config.encrypt_session = true;
                let _ = aurelia::core::config::save_launcher_config(&config).await;
            }
        }
        let mut client = SteamClient::new().map_err(|_| UNAVAILABLE.to_owned())?;
        let session = client.login_qr(Duration::from_secs(600), move |event| {
            let payload = match event {
                QrEvent::Challenge(url) => json!({ "step": "code", "url": url }),
                QrEvent::Scanned => json!({ "step": "scanned" }),
            };
            let _ = events.emit_to("main", "steam-downloads-qr", payload);
        }).await.map_err(|error| {
            crate::log::warn(&format!("steam downloads: sign-in not completed ({:?})", aurelia::core::error::classify(&error).kind));
            NOT_CONFIRMED.to_owned()
        })?;
        let account = session.steam_id;
        if expected.is_some() && account != expected {
            // Another account approved: take its token back at once.
            if let Some(token) = session.refresh_token.as_ref() {
                let _ = client.revoke_refresh_token(token.expose()).await;
            }
            let _ = client.logout().await;
            return Err(OTHER_ACCOUNT.to_owned());
        }
        let token = if web {
            match client.web_access_token().await {
                Ok(token) => Some(token),
                Err(_) => {
                    crate::log::warn("steam: QR sign-in approved, web token not issued");
                    None
                }
            }
        } else { None };
        Ok((account, token))
    });
    *SIGN_IN_TASK.lock().unwrap_or_else(|e| e.into_inner()) = Some(task.abort_handle());
    let result = task.await;
    SIGN_IN_TASK.lock().unwrap_or_else(|e| e.into_inner()).take();
    let (account, token) = match result {
        Ok(Ok(done)) => done,
        Ok(Err(error)) => {
            remember_link(None);
            return Err(error);
        }
        Err(error) if error.is_cancelled() => return Err(CANCELED.into()),
        Err(_) => return Err(UNAVAILABLE.into()),
    };
    remember_link(account);
    Ok((account, token))
}

#[tauri::command]
pub(crate) fn steam_downloads_cancel_sign_in() {
    if let Some(task) = SIGN_IN_TASK.lock().unwrap_or_else(|e| e.into_inner()).take() { task.abort(); }
}

/// Revoke the token at Steam and delete it here. The Steam client's own sign-in is untouched.
async fn sign_out() {
    if let Ok(session) = aurelia::core::config::load_session().await {
        if let (Some(token), Ok(mut client)) = (session.refresh_token.as_ref(), SteamClient::new()) {
            if client.revoke_refresh_token(token.expose()).await.is_err() {
                crate::log::warn("steam downloads: Steam didn't confirm the token was revoked");
            }
        }
    }
    let _ = aurelia::core::config::delete_session().await;
}

#[tauri::command]
pub(crate) async fn steam_downloads_sign_out(app: AppHandle) -> Result<DownloadsStatus, String> {
    // Revoking this session would also end the web session made from it, a sign-out nobody
    // asked for: with a QR sign-in only Sign out ends both.
    let account = linked_account_async().await;
    if by_qr(&app, account) { return Ok(status(&app, account)); }
    if session_file().is_file() { on_runtime(sign_out()).await?; }
    remember_link(None);
    crate::log::info("steam downloads: signed out");
    Ok(status(&app, None))
}

/// Signing out of Steam in Aster ends this session too.
pub(crate) fn forget() {
    if !session_file().is_file() { return; }
    remember_link(None);
    if let Ok(rt) = runtime() { rt.spawn(sign_out()); }
}

pub(crate) fn linked() -> bool {
    linked_account().is_some()
}

/// Like linked(), without reading the session: for async code, where reading it would block.
/// False until something read it once in this run.
pub(crate) fn linked_now() -> bool {
    known_link().flatten().is_some()
}

/// One Steam Cloud file of a game, as the cloud has it: its name in Steam Cloud and when it was written there.
pub(crate) struct CloudSave { pub name: String, pub modified: u64, pub data: Vec<u8> }

pub(crate) enum CloudFailure {
    /// No saved session, or it belongs to another account than the one signed in to Steam here.
    NotLinked,
    Failed(&'static str),
}

/// Whether the saved session is for the Steam user signed in on this PC (`player`, as in userdata).
pub(crate) async fn linked_for(player: u32) -> bool {
    linked_account_async().await == Some(BASE + u64::from(player))
}

/// A game's files in Steam Cloud, downloaded with the saved session through Aurelia's Steam Cloud client
/// (Aurelia by Drackrath). Nothing on this PC is read or written here. More than `limit` bytes in all fails.
pub(crate) async fn cloud_saves(appid: u32, player: u32, limit: u64) -> Result<Vec<CloudSave>, CloudFailure> {
    let account = BASE + u64::from(player);
    if linked_account_async().await != Some(account) { return Err(CloudFailure::NotLinked); }
    on_runtime(async move {
        let mut client = SteamClient::new().map_err(|_| CloudFailure::Failed("client"))?;
        client.restore_session().await.map_err(|_| CloudFailure::Failed("session"))?;
        if client.steam_id() != Some(account) { return Err(CloudFailure::NotLinked); }
        let cloud = client.cloud_client().map_err(|_| CloudFailure::Failed("connection"))?;
        let listed = cloud.get_file_list(appid).await.map_err(|_| CloudFailure::Failed("list"))?;
        if listed.iter().map(|file| file.size).sum::<u64>() > limit { return Err(CloudFailure::Failed("too large")); }
        let mut files = Vec::with_capacity(listed.len());
        for entry in listed {
            let data = cloud.download_file(appid, &entry.filename, entry.sha_hash.as_deref()).await
                .map_err(|_| CloudFailure::Failed("download"))?;
            files.push(CloudSave { name: entry.filename, modified: entry.timestamp, data });
        }
        Ok(files)
    }).await.unwrap_or(Err(CloudFailure::Failed("unavailable")))
}

/// One entry of a game's Steam Cloud list: its cloud name (`%Root%path` for Auto-Cloud files), when it was
/// written there, its size and the SHA-1 Steam keeps for it.
pub(crate) struct CloudEntry { pub name: String, pub modified: u64, pub size: u64, pub sha: Option<String> }

/// What Steam Cloud holds for a game, read with the saved session through Aurelia's Steam Cloud client
/// (Aurelia by Drackrath). Only the list: nothing is downloaded, nothing on this PC is touched.
pub(crate) async fn cloud_list(appid: u32, player: u32) -> Result<Vec<CloudEntry>, CloudFailure> {
    let account = BASE + u64::from(player);
    if linked_account_async().await != Some(account) { return Err(CloudFailure::NotLinked); }
    on_runtime(async move {
        let mut client = SteamClient::new().map_err(|_| CloudFailure::Failed("client"))?;
        client.restore_session().await.map_err(|_| CloudFailure::Failed("session"))?;
        if client.steam_id() != Some(account) { return Err(CloudFailure::NotLinked); }
        let cloud = client.cloud_client().map_err(|_| CloudFailure::Failed("connection"))?;
        let listed = cloud.get_file_list(appid).await.map_err(|_| CloudFailure::Failed("list"))?;
        Ok(listed.into_iter().map(|file| CloudEntry { name: file.filename, modified: file.timestamp, size: file.size, sha: file.sha_hash }).collect())
    }).await.unwrap_or(Err(CloudFailure::Failed("unavailable")))
}

/// An install without the Steam window is downloading now.
pub(crate) fn installing() -> bool {
    !ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// Installs running now, with their stop flag.
static ACTIVE: Mutex<BTreeMap<u32, Arc<AtomicBool>>> = Mutex::new(BTreeMap::new());

struct Active(u32);

impl Active {
    fn register(appid: u32) -> (Self, Arc<AtomicBool>) {
        let stop = Arc::new(AtomicBool::new(false));
        ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).insert(appid, stop.clone());
        (Self(appid), stop)
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// Stop this game's download. Files already downloaded stay for the next try.
pub(crate) fn cancel(appid: u32) -> bool {
    let active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(stop) = active.get(&appid) else { return false };
    stop.store(true, Ordering::Release);
    true
}

pub(crate) enum Outcome {
    Installed(u64),
    Canceled,
    /// Nothing was written. The usual Steam install can still run.
    Unavailable(&'static str),
    Failed(String),
}

/// Download a new install into `root`, a Steam library, reporting through the progress pill.
/// Runs on the caller's thread until the download ends.
pub(crate) fn install(app: &AppHandle, id: &str, appid: u32, root: &str, player: u32, space: &OnceLock<Reservation>) -> Outcome {
    if !linked() { return Outcome::Unavailable("not-linked"); }
    let Ok(rt) = runtime() else { return Outcome::Unavailable("unavailable") };
    let (_active, stop) = Active::register(appid);
    crate::log::info(&format!("steam downloads {id}: starting"));
    let outcome = match rt.block_on(download(app, id, appid, Path::new(root), player, space, &stop)) {
        // Stopped by the player: never hand it to Steam instead.
        Outcome::Unavailable(_) if stop.load(Ordering::Acquire) => Outcome::Canceled,
        outcome => outcome,
    };
    match &outcome {
        Outcome::Installed(total) => {
            crate::log::info(&format!("steam downloads {id}: installed total={total}"));
            crate::aurelia_library::let_steam_read_new_installs(app);
        }
        Outcome::Canceled => crate::log::info(&format!("steam downloads {id}: stopped")),
        Outcome::Unavailable(why) => crate::log::info(&format!("steam downloads {id}: using Steam instead ({why})")),
        Outcome::Failed(error) => crate::log::warn(&format!("steam downloads {id}: {error}")),
    }
    outcome
}

fn report(app: &AppHandle, id: &str, state: &str, downloaded: u64, total: u64) {
    let downloaded = downloaded.min(total);
    let percent = if total > 0 { (100.0 * downloaded as f64 / total as f64) as f32 } else { 0.0 };
    // With the Steam controls the row offers Pause, which stops this download (cancel below).
    install::publish_steam(app, Progress { id: id.to_owned(), state: state.to_owned(), percent, downloaded, total, error: None, error_code: None }, true, 0);
}

async fn download(app: &AppHandle, id: &str, appid: u32, root: &Path, player: u32, space: &OnceLock<Reservation>,
    stop: &AtomicBool) -> Outcome {
    let Ok(mut client) = SteamClient::new() else { return Outcome::Unavailable("unavailable") };
    if client.restore_session().await.is_err() { return Outcome::Unavailable("session") }
    // The game must belong to the player signed in to the Steam client on this PC.
    if client.steam_id() != Some(BASE + u64::from(player)) { return Outcome::Unavailable("other-account"); }
    report(app, id, "pending", 0, 0);
    let Ok(estimate) = client.estimate_install_size(appid, DepotPlatform::Windows, &DlcSelection::All).await else {
        return Outcome::Unavailable("size");
    };
    let Ok(admission) = disk_space::begin(root).await else { return Outcome::Failed(NO_ROOM.into()) };
    // An unreadable free space is left to the download, which stops on a full disk.
    if admission.free.is_some_and(|free| free.saturating_sub(admission.reserved) < estimate.disk_size) {
        return Outcome::Failed(NO_ROOM.into());
    }
    let _ = space.set(admission.reserve(None, estimate.disk_size));
    if stop.load(Ordering::Acquire) { return Outcome::Canceled; }

    let shared = Arc::new(std::sync::RwLock::new(DownloadState::default()));
    let abort = shared.read().map(|state| state.abort_signal.clone()).unwrap_or_default();
    let options = InstallOptions {
        library_override: Some(root.to_string_lossy().into_owned()),
        dlcs: DlcSelection::All,
        ..Default::default()
    };
    let mut events = match client.install_game(appid, DepotPlatform::Windows, options, shared.clone()).await {
        Ok(events) => events,
        Err(_) => return Outcome::Unavailable("refused"),
    };
    let mut wrote = false;
    let mut total = estimate.disk_size;
    let mut next_report = Instant::now();
    loop {
        if stop.load(Ordering::Acquire) { abort.store(true, Ordering::Release); }
        let event = match tokio::time::timeout(Duration::from_millis(500), events.recv()).await {
            Err(_) => continue,
            Ok(None) => return if stop.load(Ordering::Acquire) { Outcome::Canceled } else { Outcome::Failed(INCOMPLETE.into()) },
            Ok(Some(event)) => event,
        };
        match event.state {
            DownloadProgressState::Completed => break,
            DownloadProgressState::Failed => {
                if stop.load(Ordering::Acquire) { return Outcome::Canceled; }
                crate::log::warn(&format!("steam downloads {id}: Aurelia stopped kind={:?}", event.error_kind));
                if !wrote { return Outcome::Unavailable("refused"); }
                let full = event.error_kind == Some(aurelia::core::error::ErrorKind::DiskFull);
                return Outcome::Failed(if full { NO_ROOM.into() } else { INCOMPLETE.into() });
            }
            DownloadProgressState::Queued => {}
            state => {
                wrote |= event.bytes_downloaded > 0;
                if event.total_bytes > 0 { total = event.total_bytes; }
                if Instant::now() >= next_report {
                    let phase = if state == DownloadProgressState::Downloading { "downloading" } else { "installing" };
                    report(app, id, phase, event.bytes_downloaded, total);
                    // Aurelia checks the files already written before it fetches what is missing.
                    install::show_phase(app, id, (state == DownloadProgressState::Verifying).then_some(install::Phase::Verifying));
                    next_report = Instant::now() + Duration::from_secs(1);
                }
            }
        }
    }
    let record = root.join("steamapps").join(format!("appmanifest_{appid}.acf"));
    if !crate::library::steam::read_title_manifest(appid, &record).is_some_and(|m| m.installed()) {
        return Outcome::Failed(UNVERIFIED.into());
    }
    let dir = shared.read().ok().and_then(|state| state.install_dir.clone());
    remember_install(&client, appid, dir).await;
    Outcome::Installed(total)
}

/// How the game starts while the open Steam hasn't read its appmanifest yet.
#[derive(Clone, Serialize, Deserialize)]
struct Waiting {
    /// The Steam process that was open when the download ended: pid and start time.
    steam: (u32, u64),
    program: Option<PathBuf>,
    #[serde(default)]
    args: Vec<String>,
    cwd: Option<PathBuf>,
    /// The game shows an agreement or another first-start step only Steam can show.
    #[serde(default)]
    steam_first: bool,
}

fn waiting_file() -> PathBuf {
    folder().join("waiting-for-steam.json")
}

static WAITING: LazyLock<Mutex<BTreeMap<u32, Waiting>>> = LazyLock::new(|| {
    let saved = std::fs::read(waiting_file()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    Mutex::new(saved.unwrap_or_default())
});

fn save_waiting(list: &BTreeMap<u32, Waiting>) {
    let file = waiting_file();
    let Ok(bytes) = serde_json::to_vec_pretty(list) else { return };
    let temp = file.with_extension("json.tmp");
    if std::fs::write(&temp, bytes).is_ok() && std::fs::rename(&temp, &file).is_err() {
        let _ = std::fs::remove_file(&temp);
    }
}

async fn remember_install(client: &SteamClient, appid: u32, dir: Option<PathBuf>) {
    // A closed Steam reads the appmanifest when it starts: nothing to bridge.
    let Some(steam) = steam_instance() else { return };
    let entry = match (&dir, client.fetch_launch_options(appid).await) {
        (Some(dir), Ok(options)) => pick_entry(&options, dir),
        _ => None,
    };
    let steam_first = asks_steam_first(client, appid).await;
    let (program, args, cwd) = entry.map_or((None, Vec::new(), None), |(program, args, cwd)| (Some(program), args, Some(cwd)));
    let mut list = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    list.insert(appid, Waiting { steam, program, args, cwd, steam_first });
    save_waiting(&list);
}

/// Steam's rule for launch paths: relative to the install folder, either separator, with a
/// leading separator or a "." part read as nothing (Aurelia's src/steam_client/types.rs).
fn install_relative(raw: &str) -> PathBuf {
    raw.split(['/', '\\']).filter(|part| !part.is_empty() && *part != ".").collect()
}

fn launch_url(executable: &str) -> bool {
    executable.split_once("://").is_some_and(|(scheme, _)| scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
}

/// The entry Steam would start on Windows: the default one first, 64-bit before 32-bit, and
/// only one whose program is on disk.
fn pick_entry(options: &[LaunchOptionInfo], dir: &Path) -> Option<(PathBuf, Vec<String>, PathBuf)> {
    let mut usable: Vec<&LaunchOptionInfo> = options.iter()
        .filter(|entry| entry.oslist.trim().is_empty() || entry.oslist.to_ascii_lowercase().contains("windows"))
        .filter(|entry| matches!(entry.launch_type.trim(), "" | "default" | "none"))
        .filter(|entry| !entry.executable.trim().is_empty() && !launch_url(&entry.executable))
        .collect();
    usable.sort_by_key(|entry| entry.osarch.trim() == "32");
    usable.into_iter().find_map(|entry| {
        let program = dir.join(install_relative(&entry.executable));
        if !program.is_file() { return None; }
        let cwd = Some(install_relative(&entry.working_dir)).filter(|wd| !wd.as_os_str().is_empty())
            .map_or_else(|| dir.to_path_buf(), |wd| dir.join(wd));
        // A quoted argument can hold spaces.
        Some((program, crate::epic_install::split_args(&entry.arguments), cwd))
    })
}

/// Whether Steam lists an agreement for the game. When that can't be read, leave it to Steam.
async fn asks_steam_first(client: &SteamClient, appid: u32) -> bool {
    let Ok(buffers) = client.fetch_app_info_buffers(&[appid]).await else { return true };
    let Some(buffer) = buffers.get(&appid) else { return true };
    let Ok(vdf) = aurelia::steam_client::pics::find_vdf_in_pics(buffer) else { return true };
    let Some(root) = vdf.as_obj() else { return true };
    let common = root.get("common").and_then(|value| value.as_obj()).or_else(|| {
        root.get("appinfo").and_then(|value| value.as_obj())?.get("common")?.as_obj()
    });
    let Some(common) = common else { return true };
    common.get("eulas").and_then(|value| value.as_obj()).is_some_and(|eulas| eulas.iter().next().is_some())
}

/// The open Steam: the pid it registered and that process's start time.
fn steam_instance() -> Option<(u32, u64)> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let pid: u32 = RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Valve\Steam\ActiveProcess").ok()?
        .get_value("pid").ok()?;
    if pid == 0 { return None; }
    let pid = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
    let process = system.process(pid)?;
    process.name().eq_ignore_ascii_case("steam.exe").then(|| (pid.as_u32(), process.start_time()))
}

/// Steam marks the games it has read as installed under its own registry key.
fn steam_lists(appid: u32) -> bool {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(format!(r"Software\Valve\Steam\Apps\{appid}")).ok()
        .and_then(|key| key.get_value::<u32, _>("Installed").ok()) == Some(1)
}

/// The open Steam hasn't read this game's appmanifest yet: the usual Steam launch would answer
/// that the game isn't installed. With Steam closed, Steam reads it on the way to the game.
pub(crate) fn waiting_for_steam(game: &Game, uri: &str) -> bool {
    let Some(appid) = crate::launch_arguments::steam_id(game, uri) else { return false };
    let mut list = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    let Some(entry) = list.get(&appid) else { return false };
    let Some(steam) = steam_instance() else { return false };
    if steam == entry.steam && !steam_lists(appid) { return true; }
    // A Steam started since then has read the appmanifest.
    list.remove(&appid);
    save_waiting(&list);
    false
}

/// A game installed beside the open Steam that this same Steam has not read yet.
pub(crate) fn any_waiting() -> bool {
    let Some(steam) = steam_instance() else { return false };
    WAITING.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(appid, entry)| entry.steam == steam && !steam_lists(*appid))
}

/// Start the game's own program beside the open Steam, which supplies the account and the
/// overlay through the Steam API. SteamAppId and SteamGameId are what Steam itself sets.
pub(crate) fn start_directly(game: &Game, uri: &str, extra: &[OsString]) -> Result<std::process::Child, String> {
    let appid = crate::launch_arguments::steam_id(game, uri).ok_or(START_FAILED)?;
    let entry = WAITING.lock().unwrap_or_else(|e| e.into_inner()).get(&appid).cloned().ok_or(START_FAILED)?;
    let (Some(program), false) = (entry.program, entry.steam_first) else { return Err(RESTART_STEAM.into()) };
    let cwd = entry.cwd.unwrap_or_else(|| program.parent().map(Path::to_path_buf).unwrap_or_default());
    // Steam creates a missing working folder too.
    let _ = std::fs::create_dir_all(&cwd);
    let mut command = std::process::Command::new(&program);
    command.args(&entry.args).args(extra).current_dir(&cwd)
        .env("SteamAppId", appid.to_string()).env("SteamGameId", appid.to_string());
    crate::log::info(&format!("launch {}: Steam hasn't read the new install yet, starting the game's program", game.id));
    command.spawn().map_err(|error| {
        crate::log::warn(&format!("launch {}: program didn't start ({:?})", game.id, error.raw_os_error()));
        // 740: the program asks for administrator rights, which drops the environment.
        if error.raw_os_error() == Some(740) { RESTART_STEAM.to_owned() } else { START_FAILED.to_owned() }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, executable: &str, oslist: &str, osarch: &str, launch_type: &str) -> LaunchOptionInfo {
        LaunchOptionInfo {
            id: id.into(), description: String::new(), executable: executable.into(), arguments: "-a -b".into(),
            working_dir: String::new(), oslist: oslist.into(), osarch: osarch.into(), launch_type: launch_type.into(),
        }
    }

    #[test]
    fn launch_paths_follow_steam_rules() {
        assert_eq!(install_relative(r"\bin\./game.exe"), PathBuf::from("bin").join("game.exe"));
        assert_eq!(install_relative(""), PathBuf::new());
        assert!(launch_url("steam://open/x"));
        assert!(!launch_url(r"C:\game.exe"));
    }

    #[test]
    fn picks_the_installed_windows_entry_and_prefers_64_bit() {
        let dir = std::env::temp_dir().join(format!("aster-entry-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("x64")).unwrap();
        std::fs::write(dir.join("x64").join("game.exe"), b"").unwrap();
        std::fs::write(dir.join("game32.exe"), b"").unwrap();
        let options = [
            entry("0", "game32.exe", "windows", "32", "default"),
            entry("1", "x64/game.exe", "windows", "64", "default"),
            entry("2", "linux.sh", "linux", "", ""),
            entry("3", "missing.exe", "", "64", ""),
            entry("4", "steam://run/1", "", "", ""),
        ];
        let (program, args, cwd) = pick_entry(&options, &dir).unwrap();
        assert_eq!(program, dir.join("x64").join("game.exe"));
        assert_eq!(args, ["-a", "-b"]);
        assert_eq!(cwd, dir);
        assert_eq!(pick_entry(&options[..1], &dir).unwrap().0, dir.join("game32.exe"));
        assert!(pick_entry(&options[2..], &dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
