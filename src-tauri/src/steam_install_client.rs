//! Use Steam's own mounted folder indices. An index is never persisted between requests.
use super::{connect, evaluate_value, owner_or_start, steam_owner, PAGE};
use crate::failure::{Code, Failure};
use crate::steam_install::{fail, typed, SteamLibrary, Submission};
use crate::store_game_operations::disk_space;
use serde_json::{json, Value};
use tauri::Manager;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const NO_LIBRARY: Failure = fail(Code::SteamNoLibrary);
const FAILED: Failure = fail(Code::SteamInstallUnconfirmed);
const UNAVAILABLE: Failure = fail(Code::SteamControlUnavailable);
static WIZARD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn expression(request: Value) -> String {
    format!(
        "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && ({})({request}, {}, {})",
        include_str!("steam_install_timing.js"), include_str!("steam_install_player.js"), include_str!("steam_install_client.js"),
    )
}

/// Resolve only an already running transfer. Never start Steam or open a wizard.
pub(crate) async fn active_library(appid: u32) -> Option<std::path::PathBuf> {
    let read = async {
        let (session, transfers) = super::read_transfers(None).await.ok()?;
        let row = transfers.get(&appid)?;
        if row.phase != "downloading" || !row.partial_progress || row.downloaded == 0 || row.downloaded >= row.total {
            return None;
        }
        let query = format!(
            "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && (async () => {{
                const folders = await globalThis.SteamClient?.InstallFolder?.GetInstallFolders?.();
                if (!Array.isArray(folders)) return null;
                let selected;
                for (const f of folders) {{
                    if (f?.bIsMounted === false) continue;
                    if (f?.bIsMounted !== true || !Array.isArray(f.vecApps)) return null;
                    for (const item of f.vecApps) {{
                        if (!Number.isSafeInteger(item?.nAppID)) return null;
                        if (item.nAppID !== {appid}) continue;
                        if (selected !== undefined || typeof f.strFolderPath !== 'string') return null;
                        selected = f.strFolderPath;
                    }}
                }}
                return selected ? {{ location: selected }} : null;
            }})()"
        );
        let socket = connect(session.owner).await?;
        let result = evaluate_value(socket, &query).await?;
        let path = std::path::PathBuf::from(result["location"].as_str()?);
        (path.is_absolute() && session.valid()).then_some(path)
    };
    tokio::time::timeout(Duration::from_secs(3), read).await.ok().flatten()
}

pub(crate) async fn libraries() -> Result<Vec<SteamLibrary>, Failure> {
    let running = steam_owner();
    let owner = match running { Some(pid) => pid, None => owner_or_start().await.map_err(typed)? };
    // The local listener can precede both the shared page and the mounted folder list.
    // Retry only the read-only discovery, never an install with an uncertain response.
    let wait = Duration::from_secs(if running.is_none() { 45 } else { 8 });
    let result = tokio::time::timeout(wait, async {
        let query = expression(json!({}));
        let mut current = owner;
        loop {
            if let Some(socket) = connect(current).await {
                if let Some(value) = evaluate_value(socket, &query).await {
                    if value["libraries"].as_array().is_some_and(|items| !items.is_empty()) {
                        return Some(value);
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            current = steam_owner()?;
        }
    }).await.ok().flatten().ok_or(UNAVAILABLE)?;
    let mut items: Vec<SteamLibrary> = serde_json::from_value(result["libraries"].clone())
        .map_err(|_| NO_LIBRARY)?;
    let items = tauri::async_runtime::spawn_blocking(move || {
        items.retain_mut(|item| {
            let path = std::path::Path::new(&item.location);
            if !path.is_absolute() || !path.join("steamapps").is_dir() { return false; }
            item.free_bytes = disk_space::available(&path.join("steamapps"), item.free_bytes);
            true
        });
        items
    }).await.map_err(|_| NO_LIBRARY)?;
    if items.is_empty() { return Err(NO_LIBRARY); }
    Ok(items)
}

fn now_ms() -> Result<u128, Failure> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| FAILED)?.as_millis())
}

pub(crate) async fn install(
    app: &tauri::AppHandle,
    session: super::TransferSession,
    appid: u32,
    location: Option<String>,
    reservation: &std::sync::OnceLock<disk_space::Reservation>,
    prepare: impl FnOnce(),
    ready: impl FnOnce(&dyn Fn() -> bool) -> Option<bool>,
) -> Result<Submission, Failure> {
    use crate::diagnostics::steam_focus::record_wizard;
    let _wizard = WIZARD.lock().await;
    let state = app.state::<crate::store::AppState>();
    let revision = state.user.lock().unwrap().accounts.steam_revision;
    if !super::can_present_install(app) { return Ok(Submission::Deferred); }
    // The library picker already handles cold starts. If Steam restarted
    // after the queue check, only an unsent request can be deferred.
    let owner = session.owner;
    let target = std::path::Path::new(location.as_deref().ok_or(NO_LIBRARY)?).join("steamapps");
    let budget = disk_space::begin(&target).await.map_err(typed)?;
    let staging = target.join("downloading").join(appid.to_string());
    let fresh = std::fs::symlink_metadata(&staging).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    if !session.valid() { return Ok(Submission::Deferred); }
    let socket = tokio::time::timeout(Duration::from_secs(5), connect(owner)).await
        .ok().flatten().ok_or(UNAVAILABLE)?;
    prepare();
    // Connecting and inspecting the destination may have spanned a panel
    // transition. Only an unsent initial request may go back into the queue.
    if !super::can_present_install(app) { return Ok(Submission::Deferred); }
    let guard = match super::guard::install_guard(appid) {
        Ok(guard) => guard,
        Err(_) if !super::can_present_install(app) => return Ok(Submission::Deferred),
        Err(error) => return Err(typed(error)),
    };
    // The guard itself owns BUSY now. Do not test that flag again.
    if !session.valid() || !super::guard::install_surface_ready(app) { return Ok(Submission::Deferred); }
    let start = now_ms()?;
    let request = expression(json!({ "appid": appid, "location": location, "player": session.user, "expires": start + 8_000,
        "reserved": budget.reserved, "localFree": budget.free }));
    // A lost response is ambiguous. Never resubmit the same install here.
    if !ready(&|| guard.begin_opening()).ok_or(FAILED)? { return Ok(Submission::Deferred); }
    guard.issuing_install(appid);
    let response = tokio::time::timeout(Duration::from_secs(12), evaluate_value(socket, &request)).await;
    let end = now_ms().ok();
    guard.end_opening();
    crate::log::info(&format!("Steam operation {appid}: opening recovery armed=true"));
    let response = response.ok().flatten();
    record_wizard(appid, start, end, response.as_ref(), false);
    let mut result = response.ok_or(FAILED)?;
    if let Some(size) = result["diskBytes"].as_u64().filter(|n| *n > 0) {
        let _ = reservation.set(budget.reserve(fresh.then_some(staging), size));
    } else {
        drop(budget);
    }
    if result["status"] == "license" {
        let folder = result["folder"].as_u64().ok_or(FAILED)?;
        let page = result["page"].as_u64().filter(|n| *n > 0).ok_or(FAILED)?;
        // Keep the guard and wizard lock. A verified rejection can dismiss the
        // original wizard but never a replacement belonging to a different player.
        let mut context = super::licenses::Request::Install {
            folder, location: location.clone().ok_or(NO_LIBRARY)?, page, session: Some(session), revision,
        };
        // From here Steam's wizard waits on its licence page, and it is the only wizard Steam
        // has: left open, every later install answers «Steam is busy» until the player closes it
        // by hand. So every way out below answers it first, to go on or to close it.
        let decision = if context.current(&state) {
            use crate::diagnostics::transfers::{self, Step};
            let id = format!("{}{appid}", crate::steam_install::ID_PREFIX);
            transfers::step(&id, Step::SteamLicense);
            let decision = super::licenses::ask(app, appid, &mut context).await;
            transfers::step(&id, Step::SteamInstall);
            decision
        } else {
            Err(UNAVAILABLE)
        };
        let socket = tokio::time::timeout(Duration::from_secs(5), connect(owner)).await.ok().flatten();
        // Asked last, right before the answer leaves: agreement counts only if the same Steam
        // session lasted through the reading.
        let kept = context.current(&state);
        let Some(socket) = socket else {
            // Steam's page doesn't answer: Steam closed or restarted, and its wizard went with it.
            crate::log::info(&format!("Steam operation {appid}: licence page left, Steam unreachable kept={kept}"));
            return Err(UNAVAILABLE);
        };
        let start = now_ms()?;
        // The page checks the player and its own start time before it touches the wizard, so a
        // wizard that belongs to another player or to a restarted Steam is never closed.
        let reply = expression(json!({
            "appid": appid, "location": location, "folder": folder, "player": session.user, "page": page,
            "expires": start + 8_000, "license": continues_wizard(kept, &decision),
        }));
        let response = tokio::time::timeout(Duration::from_secs(12), evaluate_value(socket, &reply))
            .await.ok().flatten();
        record_wizard(appid, start, now_ms().ok(), response.as_ref(), true);
        if !kept || decision.is_err() {
            let closed = response.as_ref().is_some_and(|value| value["status"] == "canceled");
            let why = if kept { "licence-not-read" } else { "session-changed" };
            crate::log::info(&format!("Steam operation {appid}: licence page left ({why}) wizard_closed={closed}"));
        }
        match after_licence(kept, decision, response.as_ref().and_then(|value| value["status"].as_str())) {
            Ok(None) => result = response.ok_or(FAILED)?,
            Ok(Some(ended)) => return Ok(ended),
            Err(failure) => return Err(failure),
        }
    }
    if let Some((code, reason)) = wizard_failure(&result) {
        crate::log::info(&format!("Steam operation {appid}: wizard failed app_error={code}"));
        return Err(fail(reason));
    }
    match result["status"].as_str() {
        Some("submitted") => Ok(Submission::Submitted),
        Some("busy") => Err(fail(Code::SteamBusy)),
        Some("storage") => Err(NO_LIBRARY),
        Some("space") => Err(fail(Code::SteamDiskFull)),
        Some("confirmation") => Err(fail(Code::SteamConfirmationRequired)),
        Some("unavailable") => Err(UNAVAILABLE),
        _ => Err(FAILED),
    }
}

/// Whether Steam's wizard goes on past its licence page. Only when the player agreed in Aster's
/// reader and the Steam session is still the one that opened the wizard; in every other case
/// the wizard is closed. Nothing is ever accepted for the player.
fn continues_wizard(session_kept: bool, decision: &Result<bool, Failure>) -> bool {
    session_kept && matches!(decision, Ok(true))
}

/// How the install goes on after the wizard was answered on its licence page, given the status
/// it replied with. Ok(None): read the wizard's result as usual.
fn after_licence(session_kept: bool, decision: Result<bool, Failure>, status: Option<&str>) -> Result<Option<Submission>, Failure> {
    // A session that really changed is not a refusal of this install: the next try starts clean.
    if !session_kept { return Err(UNAVAILABLE); }
    if status.is_none() { return Err(FAILED); }
    match decision? {
        true => Ok(None),
        false if status == Some("canceled") => Ok(Some(Submission::Canceled)),
        false => Err(FAILED),
    }
}

#[test]
fn the_wizard_goes_on_only_with_the_players_agreement_in_the_same_session() {
    let licence = || Err::<bool, _>(fail(Code::SteamLicenseUnverified));
    assert!(continues_wizard(true, &Ok(true)));
    for (kept, decision) in [(true, Ok(false)), (true, licence()), (false, Ok(true)), (false, Ok(false)), (false, licence())] {
        assert!(!continues_wizard(kept, &decision));
    }
}

#[test]
fn a_passing_licence_failure_is_told_from_a_changed_session() {
    let licence = || Err::<bool, _>(fail(Code::SteamLicenseUnverified));
    let reason = |result: Result<Option<Submission>, Failure>| result.err().map(|failure| failure.code);
    // The text couldn't be read: the wizard was closed, and the player learns why.
    assert_eq!(reason(after_licence(true, licence(), Some("canceled"))), Some(Code::SteamLicenseUnverified));
    assert_eq!(reason(after_licence(true, licence(), Some("failed"))), Some(Code::SteamLicenseUnverified));
    // Steam restarted or another player signed in: whatever was read no longer counts.
    for decision in [Ok(true), Ok(false), licence()] {
        assert_eq!(reason(after_licence(false, decision, Some("unavailable"))), Some(Code::SteamControlUnavailable));
    }
    // The player declined: a cancel when Steam confirms the wizard closed.
    assert!(matches!(after_licence(true, Ok(false), Some("canceled")), Ok(Some(Submission::Canceled))));
    assert_eq!(reason(after_licence(true, Ok(false), Some("failed"))), Some(Code::SteamInstallUnconfirmed));
    // The player agreed: the wizard's own reply decides, and no reply is never a success.
    assert!(matches!(after_licence(true, Ok(true), Some("submitted")), Ok(None)));
    assert_eq!(reason(after_licence(true, Ok(true), None)), Some(Code::SteamInstallUnconfirmed));
}

// Steam's installer and Downloads page share Steam_AppUpdateError_12.
// Quota, I/O errors and unrelated result codes cannot establish this condition.
fn wizard_failure(result: &Value) -> Option<(u8, Code)> {
    if result["status"] != "failed" { return None; }
    let code = result["error"].as_u64().filter(|n| (1..=56).contains(n))? as u8;
    Some((code, if code == 12 { Code::SteamDiskFull } else { Code::SteamInstallUnconfirmed }))
}

#[test]
fn wizard_space_requires_a_confirmed_update_error() {
    assert_eq!(wizard_failure(&json!({"status":"failed","error":12})), Some((12, Code::SteamDiskFull)));
    for code in [2_u8, 10, 11, 13, 14, 43, 56] {
        assert_eq!(wizard_failure(&json!({"status":"failed","error":code})), Some((code, Code::SteamInstallUnconfirmed)));
    }
    for value in [json!(0), json!(57), json!(-12), json!(12.5), json!("12"), json!("C:\\Users"), Value::Null] {
        assert_eq!(wizard_failure(&json!({"status":"failed","error":value})), None);
    }
    for status in ["submitted", "busy", "unavailable", "canceled", "space"] {
        assert_eq!(wizard_failure(&json!({"status":status,"error":12})), None);
    }
}
