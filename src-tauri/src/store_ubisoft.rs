//! Ubisoft games installed, updated and checked by Aster itself, with the account signed in under
//! Settings → General → Accounts (ubisoft_direct/). They share the store queue, the progress pill
//! and the game folders of Epic, GOG and Amazon games (`<folder>\ubisoft\<id>`).
//!
//! An update is written in place, the way Ubisoft Connect and Efxlve Launcher do it: files that
//! change are set aside as `.aster-old`, their unchanged slices copied back from there, and only
//! the rest downloaded. Every file set aside stays until the whole new build is in place and
//! its program found; a canceled, failed or interrupted update puts all of them back, at once
//! or the next time Aster touches the game (ubisoft_direct/set_aside.rs).
use super::*;
use crate::ubisoft_direct::{self as direct, install as cdn, manifest, set_aside, verify};
use std::time::{Duration, Instant};

const RUNNING: &str = "Close the game before updating it";
const UPDATES_EVERY: Duration = Duration::from_secs(30 * 60);
/// Signing in to Demux and reading the account's games, all steps together.
const CONNECT_LIMIT: Duration = Duration::from_secs(90);
const NO_ROOM_TO_UPDATE: Failure = Failure::fixed(Code::UbisoftNoSpace,
    "There isn't enough free space on this drive to update the game. Free up some space and try again.");
/// The last answer about available updates, so the regular check doesn't open a Demux socket
/// every few minutes (Ubisoft keeps one per account).
static UPDATES: Mutex<Option<(Instant, Vec<(String, String)>)>> = Mutex::new(None);

fn fail(error: String) -> Failure { direct::failure(&error) }

/// Turns the player's cancel into the download's own stop, for as long as the guard lives.
struct CancelBridge {
    product: u32,
    watcher: tauri::async_runtime::JoinHandle<()>,
}

impl CancelBridge {
    fn new(product: u32, cancel: &Arc<AtomicBool>) -> Self {
        cdn::clear_cancel(product);
        let cancel = cancel.clone();
        let watcher = tauri::async_runtime::spawn(async move {
            loop {
                if cancel.load(Ordering::Acquire) { cdn::cancel(product); return; }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });
        Self { product, watcher }
    }
}

impl Drop for CancelBridge {
    fn drop(&mut self) {
        self.watcher.abort();
        cdn::clear_cancel(self.product);
    }
}

/// `job`, unless the player cancels first: a step waiting on Ubisoft's servers ends with the
/// cancel, not with the server's answer.
async fn or_cancel<T>(cancel: &AtomicBool, job: impl std::future::Future<Output = Result<T, Failure>>) -> Result<T, Failure> {
    let canceled = async { while !cancel.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(150)).await; } };
    tokio::select! {
        biased;
        _ = canceled => Err(Failure::canceled()),
        result = job => result,
    }
}

/// `player`: the player asked for this just now (an install, an update, a check of the files). Only then
/// is Ubisoft Connect closed and an expired session renewed beside an installed Connect.
async fn connect(app: &AppHandle, player: bool) -> Result<(direct::Demux, Vec<direct::codec::OwnedGame>), Failure> {
    direct::init(app);
    if player { let _ = tauri::async_runtime::spawn_blocking(direct::close_idle_client).await; }
    let steps = async {
        let (mut demux, _) = if player { direct::connect_demux_for_player().await? } else { direct::connect_demux().await? };
        let owned = demux.owned_games().await?;
        Ok::<_, String>((demux, owned))
    };
    match tokio::time::timeout(CONNECT_LIMIT, steps).await {
        Ok(Ok((demux, owned))) => {
            crate::external_stores::refresh_ubisoft_account_library(app, &owned);
            Ok((demux, owned))
        }
        Ok(Err(error)) => Err(fail(error)),
        Err(_) => Err(direct::NETWORK),
    }
}

fn space_failure(error: String) -> Failure {
    if error == NO_ROOM { Failure::fixed(Code::UbisoftNoSpace, NO_ROOM) } else { error.into() }
}

/// Makes sure the drive has room before the first byte is written, and holds that room against
/// the other stores' downloads until the transfer ends (store_disk_space.rs).
async fn room_for(plan: &manifest::Manifest, dir: &Path) -> Result<disk_space::Reservation, Failure> {
    let need = cdn::space_needed(plan, dir);
    if !need.update {
        return disk_space::ensure_space(dir, need.bytes).await.map_err(space_failure);
    }
    // An update keeps every file it replaces until it is whole, so the new copies need room
    // on top of the game that is already there: nothing in the folder counts as room.
    #[cfg(windows)]
    {
        let admission = disk_space::begin(dir).await.map_err(space_failure)?;
        let usable = admission.free.ok_or(BAD)?.saturating_sub(admission.reserved);
        if !enough_for_update(usable, need.bytes) { return Err(NO_ROOM_TO_UPDATE); }
        Ok(admission.reserve(None, need.bytes))
    }
    #[cfg(not(windows))]
    { disk_space::ensure_space(dir, 0).await.map_err(space_failure) }
}

/// An update that writes nothing new needs no room; any other needs the same margin as an install.
#[cfg_attr(not(windows), allow(dead_code))]
fn enough_for_update(usable: u64, bytes: u64) -> bool {
    bytes == 0 || fits(usable, bytes)
}

/// Downloads what `dir` is missing or has wrong, reporting percent, bytes so far and in all.
/// In a folder that already holds a build nothing is final yet: the caller confirms or undoes
/// the change (`confirm`, `undo`).
async fn transfer(demux: &mut direct::Demux, product: u32, dir: &Path, cancel: &Arc<AtomicBool>,
    report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<cdn::InstallSummary, Failure> {
    let _bridge = CancelBridge::new(product, cancel);
    let result = async {
        let prepared = cdn::unless_cancelled(product, cdn::prepare(demux, product)).await.map_err(fail)?;
        let _space = or_cancel(cancel, room_for(&prepared.manifest, dir)).await?;
        cdn::install(demux, product, dir, prepared, |p| {
            let percent = if p.total_bytes > 0 { (p.done_bytes as f64 * 100.0 / p.total_bytes as f64) as f32 } else { 0.0 };
            report(percent.min(100.0), p.done_bytes, p.total_bytes);
        }).await.map_err(fail)
    }.await;
    if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
    result
}

/// Leaves the folder as one whole build before anything else is done with it: an update that
/// Aster closing (or a crash) interrupted is undone, one that was already confirmed is tidied.
fn recover_now(id: &str, dir: &Path) -> Result<(), Failure> {
    if !set_aside::pending(dir) { return Ok(()); }
    match set_aside::recover(dir) {
        Ok(set_aside::Recovered::RolledBack) => crate::log::info(&format!("install {id}: an interrupted update was undone")),
        Ok(set_aside::Recovered::Finished) => crate::log::info(&format!("install {id}: a finished update was tidied up")),
        Ok(set_aside::Recovered::Nothing) => {}
        Err(_) => {
            crate::failure::warn(Code::UbisoftUpdateRestoreFailed, &format!("install {id}: an interrupted update couldn't be undone yet"));
            return Err(direct::WRITE_FAILED);
        }
    }
    Ok(())
}

async fn recover(id: &str, dir: &Path) -> Result<(), Failure> {
    let (id, dir) = (id.to_owned(), dir.to_owned());
    tauri::async_runtime::spawn_blocking(move || recover_now(&id, &dir)).await.unwrap_or(Err(direct::WRITE_FAILED))
}

/// Puts back every file a failed or canceled update or repair set aside. What can't go back
/// now (a file in use) goes back the next time Aster touches the game.
async fn undo(id: &str, dir: &Path) {
    let target = dir.to_owned();
    let done = tauri::async_runtime::spawn_blocking(move || set_aside::roll_back(&target)).await;
    if !matches!(done, Ok(Ok(()))) {
        crate::failure::warn(Code::UbisoftUpdateRestoreFailed, &format!("install {id}: a stopped update couldn't be undone yet"));
    }
}

/// The new build is whole: the files set aside go, all together.
async fn confirm(dir: &Path) -> Result<(), Failure> {
    let target = dir.to_owned();
    match tauri::async_runtime::spawn_blocking(move || set_aside::commit(&target)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(direct::WRITE_FAILED),
    }
}

/// The registry row for a finished transfer, or a failure when the game's program isn't there.
fn row(dir: &Path, summary: &cdn::InstallSummary) -> Result<Value, Failure> {
    row_with(dir, summary, None)
}

/// `picked` is the program the player chose after a download whose own wasn't found, or the
/// one the installed copy already starts with: it stands in when Ubisoft's isn't there.
fn row_with(dir: &Path, summary: &cdn::InstallSummary, picked: Option<&str>) -> Result<Value, Failure> {
    let named = summary.exe.replace('/', "\\");
    let executable = if checked_exe(dir, &named).is_some() { named } else {
        picked.map(|path| path.replace('/', "\\")).filter(|path| checked_exe(dir, path).is_some()).ok_or(PROGRAM_MISSING)?
    };
    let exe = checked_exe(dir, &executable).ok_or(PROGRAM_MISSING)?;
    let client_launch = direct::loader::detect(&exe).is_some();
    Ok(serde_json::json!({
        "install_path": dir,
        "executable": executable,
        "install_size": summary.bytes,
        "title": summary.name,
        "manifest": summary.manifest_id,
        "product_id": summary.product_id,
        "uplay_id": summary.uplay_id,
        "working_dir": summary.working_dir.replace('/', "\\"),
        "arguments": summary.launch_args,
        "install_reg": summary.install_reg,
        "client_launch": client_launch,
    }))
}

/// A new install into the folder the store queue prepared (`<folder>\ubisoft\<id>`).
pub(super) async fn install(app: &AppHandle, g: &Game, dir: &Path, cancel: &Arc<AtomicBool>,
    report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<Value, Failure> {
    recover(&g.id, dir).await?;
    let (mut demux, owned) = or_cancel(cancel, connect(app, true)).await?;
    let product = direct::owned_product(&owned, &g.source_id).ok_or(direct::NOT_OWNED)?.product_id;
    if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
    let summary = transfer(&mut demux, product, dir, cancel, report).await?;
    // Without the program the files stay, all verified: the next try checks them instead of
    // fetching them, and takes the program the player picks on the game's page.
    let picked = chosen_program(app.state::<AppState>().dir(), &g.id);
    let row = row_with(dir, &summary, picked.as_deref()).inspect_err(|_| {
        crate::failure::warn(Code::StoreProgramMissing, &format!("install {}: the program Ubisoft names isn't in the download", g.id));
    })?;
    // A first install sets nothing aside; if it did (a stray file where a game file goes),
    // those copies go now that the game is whole.
    confirm(dir).await?;
    // The game's own registry values are written when the install is committed
    // (record_with_connect), not here: a download that is thrown away leaves none behind.
    Ok(row)
}

fn recorded_manifest(dir: &Path, row: &Value) -> String {
    manifest::synced_manifest_id(dir, row["manifest"].as_str().unwrap_or_default())
}

/// Ubisoft games with a newer build than the one installed, as (game id, manifest id). Asked at
/// most every half hour, never while Ubisoft Connect runs or another Ubisoft transfer has the
/// account's socket.
pub(super) async fn available_updates(app: &AppHandle) -> Vec<(String, String)> {
    if let Some((at, found)) = UPDATES.lock().unwrap().as_ref() {
        if at.elapsed() < UPDATES_EVERY { return found.clone(); }
    }
    let games: Vec<Game> = app.state::<AppState>().cache.lock().unwrap().library.iter()
        .filter(|g| g.source == "ubisoft" && g.installed && g.managed_install).cloned().collect();
    let roots = install_roots(app);
    let folders: Vec<(Game, PathBuf, Value)> = games.into_iter().filter_map(|g| {
        let row = row_for(app, &g)?;
        let dir = checked_path_any(&roots, &g, &row)?;
        Some((g, dir, row))
    }).collect();
    if folders.is_empty() { return Vec::new(); }
    let Ok(_store) = Store::Ubisoft.lock().try_lock() else { return Vec::new() };
    // No Ubisoft transfer is running (they all hold the store): an update that Aster closing
    // interrupted is undone here, signed in or not, before the folder is read.
    let mut installed = Vec::new();
    for (g, dir, row) in folders {
        if recover(&g.id, &dir).await.is_err() { continue; }
        let current = recorded_manifest(&dir, &row);
        installed.push((g, current));
    }
    if installed.is_empty() || !direct::signed_in(&app.state::<AppState>()) || direct::client_running() { return Vec::new(); }
    let Ok((mut demux, owned)) = connect(app, false).await else { return Vec::new() };
    let mut found = Vec::new();
    for (g, current) in installed {
        let Some(product) = direct::owned_product(&owned, &g.source_id) else { continue };
        let mut latest = product.latest_manifest.clone();
        if latest.is_empty() {
            latest = demux.latest_manifests(&[product.product_id]).await.ok()
                .and_then(|mut rows| rows.remove(&product.product_id)).unwrap_or_default();
        }
        if !latest.is_empty() && !current.is_empty() && !latest.eq_ignore_ascii_case(&current) {
            found.push((g.id.clone(), latest));
        }
    }
    *UPDATES.lock().unwrap() = Some((Instant::now(), found.clone()));
    found
}

fn forget_update(id: &str) {
    if let Some((_, found)) = UPDATES.lock().unwrap().as_mut() { found.retain(|(game, _)| game != id); }
}

async fn run_update(app: &AppHandle, g: &Game, expected: &str, cancel: &Arc<AtomicBool>) -> Result<(), Failure> {
    let _store = Store::Ubisoft.wait(cancel, &g.id).await?;
    let old = row_for(app, g).ok_or(BAD)?;
    let dir = checked_path_any(&install_roots(app), g, &old).ok_or(BAD)?;
    if managed_updates::game_running(app, g, &dir) { return Err(RUNNING.into()); }
    if !safe_tree(&dir) { return Err(BAD.into()); }
    recover(&g.id, &dir).await?;
    let (mut demux, owned) = or_cancel(cancel, connect(app, true)).await?;
    let product = direct::owned_product(&owned, &g.source_id).ok_or(direct::NOT_OWNED)?;
    if !product.latest_manifest.is_empty() && !product.latest_manifest.eq_ignore_ascii_case(expected) {
        return Err("The available update changed. Check for updates again.".into());
    }
    let product = product.product_id;
    progress_update(app, g, "downloading", 0.0, 0, 0);
    let mut last = Instant::now();
    let mut report = |percent: f32, done: u64, total: u64| {
        if last.elapsed().as_millis() >= 250 {
            last = Instant::now();
            progress_update(app, g, "downloading", percent.min(99.9), done, total);
        }
    };
    let summary = match transfer(&mut demux, product, &dir, cancel, &mut report).await {
        Ok(summary) => summary,
        Err(error) => {
            undo(&g.id, &dir).await;
            return Err(error);
        }
    };
    progress_update(app, g, "installing", 100.0, 0, 0);
    // Only a build whose program is there replaces the old one; until this point every file
    // of the old build is still beside the new ones.
    let mut row = match row_with(&dir, &summary, old["executable"].as_str()) {
        Ok(row) => row,
        Err(error) => {
            undo(&g.id, &dir).await;
            return Err(error);
        }
    };
    if let Err(error) = confirm(&dir).await {
        undo(&g.id, &dir).await;
        return Err(error);
    }
    row["connect_registered"] = old["connect_registered"].clone();
    seed_registry(&row, &dir);
    write_registry(app, Store::Ubisoft, &g.source_id, Some(row))?;
    forget_update(&g.id);
    update(app, g, true);
    Ok(())
}

fn progress_update(app: &AppHandle, g: &Game, state: &str, percent: f32, done: u64, total: u64) {
    progress(app, g, state, percent, done, total, None);
}

fn update_failed(app: &AppHandle, g: &Game, failure: &Failure) {
    progress_failure(app, g, "error", 0.0, 0, 0, failure);
}

/// Starts a queued update to the build `expected` (from `available_updates`).
pub(super) fn start_update(app: &AppHandle, g: &Game, expected: String) -> Result<(), String> {
    if !managed(app, g) || !g.installed { return Err(BAD.into()); }
    if !direct::signed_in(&app.state::<AppState>()) { return Err(sign_in_needed(g).into()); }
    if app.state::<AppState>().running.lock().unwrap().iter().any(|r| r.id == g.id) { return Err(RUNNING.into()); }
    if expected.is_empty() || expected.len() > 128 { return Err("The available update changed. Check for updates again.".into()); }
    let token = Arc::new(AtomicBool::new(false));
    let ticket = {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(&g.id) {
            return if install::updating(&g.id) { Ok(()) } else { Err(install::TRANSFER_BUSY.into()) };
        }
        jobs.insert(g.id.clone(), token.clone());
        StoreTicket::enqueue(app, Store::Ubisoft, &g.id, Some("ubisoft"))
    };
    let (app, g) = (app.clone(), g.clone());
    tauri::async_runtime::spawn(async move {
        let _job = GameOperation(Some(g.id.clone()));
        let result = match ticket.wait(&token).await {
            Ok(()) => run_update(&app, &g, &expected, &token).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {
                crate::log::info(&format!("install {} update done", g.id));
                progress_update(&app, &g, "done", 100.0, 0, 0)
            }
            Err(error) if error.is(Code::StoreCanceled) => progress_update(&app, &g, "canceled", 0.0, 0, 0),
            Err(error) => {
                crate::failure::warn(error.code.or(Code::StoreUpdateFailed), &format!("install {} update failed", g.id));
                update_failed(&app, &g, &error)
            }
        }
        drop(ticket);
    });
    Ok(())
}

/// What a check found, for the notice the page shows.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Checked {
    id: String,
    bad: usize,
    repaired: usize,
    ok: bool,
}

/// Where a Ubisoft game's files are: Aster's own install, or one Ubisoft Connect made (adopted
/// in place: Aster checks and repairs it without moving or downloading it again).
fn files_of(app: &AppHandle, g: &Game) -> Option<(PathBuf, bool)> {
    if managed(app, g) {
        let row = row_for(app, g)?;
        return checked_path_any(&install_roots(app), g, &row).map(|dir| (dir, true));
    }
    let dir = PathBuf::from(g.install_dir.as_deref()?);
    (g.source == "ubisoft" && g.installed && ordinary(&dir) && dir.is_dir()
        && dir.join("uplay_install.state").is_file() && dir.join("uplay_install.manifest").is_file()).then_some((dir, false))
}

/// Whether Aster can check this game's files: signed in, and the game installed by Aster or by
/// Ubisoft Connect with its manifest in the folder.
pub(crate) fn can_verify(app: &AppHandle, g: &Game) -> bool {
    g.source == "ubisoft" && provider(g).is_some() && direct::signed_in(&app.state::<AppState>()) && files_of(app, g).is_some()
}

async fn run_verify(app: &AppHandle, g: &Game, cancel: &Arc<AtomicBool>) -> Result<Checked, Failure> {
    let _store = Store::Ubisoft.wait(cancel, &g.id).await?;
    let (dir, ours) = files_of(app, g).ok_or(BAD)?;
    if managed_updates::game_running(app, g, &dir) { return Err("Close the game first".into()); }
    if !safe_tree(&dir) { return Err(BAD.into()); }
    progress_update(app, g, "installing", 0.0, 0, 0);
    install::show_phase(app, &g.id, Some(install::Phase::Verifying));
    recover(&g.id, &dir).await?;
    let (mut demux, owned) = or_cancel(cancel, connect(app, true)).await?;
    let product = direct::owned_product(&owned, &g.source_id).ok_or(direct::NOT_OWNED)?.product_id;
    let prepared = or_cancel(cancel, async { cdn::prepare(&mut demux, product).await.map_err(fail) }).await?;
    // Check against the build the folder has: an update is a separate step the player chooses.
    let local = {
        let dir = dir.clone();
        tauri::async_runtime::spawn_blocking(move || manifest::read_local_install(&dir).ok()).await.ok().flatten()
    };
    let target = match local {
        Some((manifest, id)) if !id.is_empty() && !id.eq_ignore_ascii_case(&prepared.manifest_id) => manifest,
        _ => prepared.manifest.clone(),
    };
    let up_to_date = local_is_current(&dir, &prepared.manifest_id);
    let check_dir = dir.clone();
    // Reading a whole game takes minutes: a cancel doesn't wait for it (the reading, which
    // changes nothing, ends by itself).
    let report = or_cancel(cancel, async {
        tauri::async_runtime::spawn_blocking(move || verify::verify(&target, &check_dir)).await.map_err(|_| Failure::from(BAD))
    }).await?;
    if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
    let bad = report.bad_files.len();
    if bad == 0 {
        return Ok(Checked { id: g.id.clone(), bad: 0, repaired: 0, ok: true });
    }
    if !up_to_date {
        // Repairing would also update the game: the player decides that with the update itself.
        return Ok(Checked { id: g.id.clone(), bad, repaired: 0, ok: false });
    }
    let stage = dir.clone();
    let files = report.bad_files.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || verify::stage_bad(&stage, &files)).await;
    let mut last = Instant::now();
    let mut progress = |percent: f32, done: u64, total: u64| {
        if last.elapsed().as_millis() >= 250 {
            last = Instant::now();
            progress_update(app, g, "downloading", percent.min(99.9), done, total);
        }
    };
    let summary = match transfer(&mut demux, product, &dir, cancel, &mut progress).await {
        Ok(summary) => summary,
        Err(error) => {
            undo(&g.id, &dir).await;
            return Err(error);
        }
    };
    // The files that were wrong stay beside the repaired ones until the repair is whole.
    let repaired = if ours { row(&dir, &summary).map(Some) } else { Ok(None) };
    let repaired = match repaired {
        Ok(row) => row,
        Err(error) => {
            undo(&g.id, &dir).await;
            return Err(error);
        }
    };
    if let Err(error) = confirm(&dir).await {
        undo(&g.id, &dir).await;
        return Err(error);
    }
    if let Some(mut row) = repaired {
        if let Some(old) = row_for(app, g) { row["connect_registered"] = old["connect_registered"].clone(); }
        write_registry(app, Store::Ubisoft, &g.source_id, Some(row))?;
    }
    Ok(Checked { id: g.id.clone(), bad, repaired: bad, ok: true })
}

fn local_is_current(dir: &Path, latest: &str) -> bool {
    manifest::read_connect_state_manifest_id(dir)
        .or_else(|| manifest::read_local_install(dir).ok().map(|(_, id)| id))
        .is_some_and(|id| id.eq_ignore_ascii_case(latest))
}

/// Checks a Ubisoft game's files against Ubisoft's manifest and downloads again only what differs,
/// through the store queue. Progress comes as "install-progress"; the result as
/// "ubisoft-files-checked".
pub(crate) fn start_verify(app: &AppHandle, g: &Game) -> Result<(), String> {
    if !can_verify(app, g) { return Err(BAD.into()); }
    if app.state::<AppState>().running.lock().unwrap().iter().any(|r| r.id == g.id) { return Err("Close the game first".into()); }
    let token = Arc::new(AtomicBool::new(false));
    let ticket = {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(&g.id) { return Err(install::TRANSFER_BUSY.into()); }
        jobs.insert(g.id.clone(), token.clone());
        StoreTicket::enqueue(app, Store::Ubisoft, &g.id, Some("ubisoft"))
    };
    let (app, g) = (app.clone(), g.clone());
    tauri::async_runtime::spawn(async move {
        let _job = GameOperation(Some(g.id.clone()));
        let result = match ticket.wait(&token).await {
            Ok(()) => install::for_transfer(&app, &g.id, run_verify(&app, &g, &token)).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(checked) => {
                crate::log::info(&format!("install {} files checked: {} differed, {} repaired", g.id, checked.bad, checked.repaired));
                progress_update(&app, &g, "done", 100.0, 0, 0);
                let _ = app.emit("ubisoft-files-checked", checked);
            }
            Err(error) if error.is(Code::StoreCanceled) => progress_update(&app, &g, "canceled", 0.0, 0, 0),
            Err(error) => {
                crate::failure::warn(error.code.or(Code::UbisoftVerifyFailed), &format!("install {} file check failed", g.id));
                update_failed(&app, &g, &error)
            }
        }
        drop(ticket);
    });
    Ok(())
}

/// Starts an Aster-installed Ubisoft game. Its own program starts it; a game that asks Ubisoft's
/// runtime for its licence starts Ubisoft Connect by itself, signed in to the player's account,
/// and Aster keeps Connect's windows out of the way as for any Ubisoft game.
pub(super) fn launch(id: &str, dir: &Path, exe: &Path, row: &Value, extra: &[std::ffi::OsString]) -> Result<Option<u32>, String> {
    // Never a game that is half one build and half another: an update that was interrupted is
    // undone first (no transfer of this game is running while it launches).
    recover_now(&format!("ubisoft:{id}"), dir).map_err(String::from)?;
    seed_registry(row, dir);
    // A game that asks Connect for its licence starts through Connect, as Connect's own installs
    // do, once Connect knows where it is; Aster then follows it like any Connect game.
    #[cfg(windows)]
    // Without Connect on this PC nothing answers that address: the game's own program is started, and asks for it.
    if row["client_launch"].as_bool() == Some(true) && crate::ubisoft_installs::registered(id, dir)
        && crate::external_installs::protocol_available("uplay") {
        crate::launcher::open_external(&format!("uplay://launch/{id}/0"))?;
        return Ok(None);
    }
    #[cfg(not(windows))]
    let _ = id;
    let working = row["working_dir"].as_str().filter(|w| !w.is_empty())
        .and_then(|w| {
            let mut path = dir.to_owned();
            for part in Path::new(&w.replace('\\', "/")).components() {
                match part { Component::Normal(child) => path.push(child), Component::CurDir => {}, _ => return None }
            }
            (path.is_dir() && ordinary(&path)).then_some(path)
        })
        .or_else(|| exe.parent().map(Path::to_owned))
        .unwrap_or_else(|| dir.to_owned());
    let arguments = direct::config::split_launch_arguments(row["arguments"].as_str().unwrap_or_default());
    let child = std::process::Command::new(exe).args(arguments).args(extra).current_dir(working)
        .spawn().map_err(|error| format!("Couldn't start the game: {error}"))?;
    Ok(Some(child.id()))
}

/// The note shown once, ever, when this account can't let Ubisoft Connect know of a game that
/// needs it: such a game then starts on its own and may ask for Connect.
const CONNECT_NOTE: &str = "ubisoft-connect-note";

/// Records the game with Ubisoft Connect (ubisoft_installs.rs) and says in the row whether it did.
/// Called as an install is committed (and after a move), so this is also where the game's own
/// per-user registry values are written; `forget_connect_record` takes them away again.
pub(super) async fn record_with_connect(app: &AppHandle, g: &Game, mut row: Value, dir: &Path) -> Value {
    seed_registry(&row, dir);
    #[cfg(windows)]
    {
        use crate::ubisoft_installs::{register, Outcome};
        let (id, product) = (g.source_id.clone(), row["product_id"].as_u64());
        let (target, reg) = (dir.to_owned(), row["install_reg"].as_str().unwrap_or_default().to_owned());
        let outcome = tauri::async_runtime::spawn_blocking(move || register(&id, product, &target, &reg)).await
            .unwrap_or(Outcome::Failed);
        row["connect_registered"] = Value::Bool(outcome == Outcome::Done);
        match outcome {
            Outcome::Done => crate::log::info(&format!("install {} recorded with Ubisoft Connect", g.id)),
            Outcome::NoRights => {
                crate::failure::warn(Code::UbisoftConnectRecordUnavailable, &format!("install {} not recorded with Ubisoft Connect: no administrator rights", g.id));
                if row["client_launch"].as_bool() == Some(true) { note_once(app); }
            }
            Outcome::Failed => crate::failure::warn(Code::UbisoftConnectRecordFailed, &format!("install {} not recorded with Ubisoft Connect", g.id)),
        }
    }
    #[cfg(not(windows))]
    let _ = (app, g, dir);
    row
}

fn note_once(app: &AppHandle) {
    let marker = app.state::<AppState>().dir().join(CONNECT_NOTE);
    if marker.exists() { return; }
    if fs::write(&marker, b"shown").is_ok() { let _ = app.emit("ubisoft-connect-unavailable", ()); }
}

/// Removes Connect's record of the game in `dir`, where it still names that folder, and the
/// per-user registry values Aster wrote for it. Called on uninstall, before a move's new record,
/// and when an install couldn't be committed.
pub(super) async fn forget_connect_record(row: &Value, dir: &Path) {
    unseed_registry(row, dir);
    #[cfg(windows)]
    {
        if row["connect_registered"].as_bool() != Some(true) { return; }
        let Some(id) = row["uplay_id"].as_u64().map(|id| id.to_string()) else { return };
        let (product, target) = (row["product_id"].as_u64(), dir.to_owned());
        let reg = row["install_reg"].as_str().unwrap_or_default().to_owned();
        let outcome = tauri::async_runtime::spawn_blocking(move || crate::ubisoft_installs::unregister(&id, product, &target, &reg)).await;
        if !matches!(outcome, Ok(crate::ubisoft_installs::Outcome::Done)) {
            crate::failure::warn(Code::UbisoftConnectRecordFailed, "ubisoft: Connect's record of a removed game stayed");
        }
    }
    #[cfg(not(windows))]
    let _ = (row, dir);
}

/// After a move: Connect's record names the new folder (or none, if it can't be written there).
pub(super) async fn moved(app: &AppHandle, g: &Game, from: &Path, to: &Path) {
    let Some(row) = row_for(app, g) else { return };
    forget_connect_record(&row, from).await;
    let row = record_with_connect(app, g, row, to).await;
    let _ = write_registry(app, Store::Ubisoft, &g.source_id, Some(row));
}

/// Some Ubisoft games read their folder from their own registry value (the product's
/// `install_reg`). Without administrator rights only the per-user copies can be written; older
/// games read those through Windows' registry virtualization. Connect's own keys and the machine-wide
/// copy are written by the elevated task instead (record_with_connect).
fn seed_registry(row: &Value, dir: &Path) {
    #[cfg(windows)]
    {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        let Some((keys, name)) = user_values(row["install_reg"].as_str().unwrap_or_default()) else { return };
        let value = dir.to_string_lossy().into_owned();
        let user = RegKey::predef(HKEY_CURRENT_USER);
        for path in keys {
            if user.open_subkey(&path).and_then(|k| k.get_value::<String, _>(&name)).ok().as_deref() == Some(value.as_str()) { continue; }
            if let Ok((created, _)) = user.create_subkey(&path) { let _ = created.set_value(&name, &value); }
        }
    }
    #[cfg(not(windows))]
    let _ = (row, dir);
}

/// Takes away what `seed_registry` wrote for the game in `dir`: the value where it still names
/// that folder, and the key when nothing else is left in it. A value that names another folder
/// (the game installed again elsewhere, or by Ubisoft Connect) stays.
fn unseed_registry(row: &Value, dir: &Path) {
    #[cfg(windows)]
    {
        use winreg::{enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE}, RegKey};
        let Some((keys, name)) = user_values(row["install_reg"].as_str().unwrap_or_default()) else { return };
        let value = dir.to_string_lossy().into_owned();
        let user = RegKey::predef(HKEY_CURRENT_USER);
        for path in keys {
            let Ok(key) = user.open_subkey_with_flags(&path, KEY_READ | KEY_SET_VALUE) else { continue };
            if !key.get_value::<String, _>(&name).is_ok_and(|current| current.eq_ignore_ascii_case(&value)) { continue; }
            let _ = key.delete_value(&name);
            let empty = key.enum_values().next().is_none() && key.enum_keys().next().is_none();
            drop(key);
            // Not `delete_subkey_all`: a key that got something in it meanwhile stays.
            if empty { let _ = user.delete_subkey(&path); }
        }
    }
    #[cfg(not(windows))]
    let _ = (row, dir);
}

/// The per-user keys (under HKEY_CURRENT_USER) and the value name that stand in for a product's
/// `install_reg`, or None when it has none or names something Aster must not write (Connect's
/// own keys, a path that climbs out).
#[cfg_attr(not(windows), allow(dead_code))]
fn user_values(install_reg: &str) -> Option<(Vec<String>, String)> {
    let register = install_reg.trim().replace("HKEY_LOCAL_MACHINE", "HKLM").replace("HKEY_CURRENT_USER", "HKCU");
    let (key, name) = register.rsplit_once('\\')?;
    let (key, name) = (key.trim(), name.trim());
    let upper = key.to_ascii_uppercase();
    if name.is_empty() || upper.contains("\\LAUNCHER\\INSTALLS") { return None; }
    let tail = if let Some(rest) = upper.strip_prefix("HKLM\\SOFTWARE\\") {
        let rest_at = key.len() - rest.len();
        let tail = &key[rest_at..];
        if tail.to_ascii_uppercase().starts_with("WOW6432NODE\\") { &tail["WOW6432NODE\\".len()..] } else { tail }
    } else if upper.starts_with("HKCU\\SOFTWARE\\") {
        &key["HKCU\\SOFTWARE\\".len()..]
    } else { return None };
    if tail.is_empty() || tail.split('\\').any(|part| part.is_empty() || part == "..") { return None; }
    Some((vec![format!(r"Software\{tail}"), format!(r"Software\Wow6432Node\{tail}"),
        format!(r"Software\Classes\VirtualStore\MACHINE\SOFTWARE\Wow6432Node\{tail}")], name.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_left_halfway_by_a_crash_is_whole_again_before_it_is_used() {
        let root = std::env::temp_dir().join(format!("aster-ubi-recover-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("data")).unwrap();
        fs::write(root.join("data").join("a.pak"), b"old a").unwrap();
        fs::write(root.join("data").join("b.pak"), b"old b").unwrap();
        // The update replaced `a`, was writing `b`, and Aster closed.
        set_aside::set_aside(&root, &root.join("data").join("a.pak")).unwrap();
        fs::write(root.join("data").join("a.pak"), b"new a").unwrap();
        set_aside::set_aside(&root, &root.join("data").join("b.pak")).unwrap();
        fs::write(root.join("data").join("b.pak.aster-part"), b"half").unwrap();
        recover_now("ubisoft:1", &root).unwrap();
        assert_eq!(fs::read(root.join("data").join("a.pak")).unwrap(), b"old a");
        assert_eq!(fs::read(root.join("data").join("b.pak")).unwrap(), b"old b");
        assert!(!root.join("data").join("a.pak.aster-old").exists());
        assert!(!root.join("data").join("b.pak.aster-part").exists());
        assert!(!set_aside::pending(&root));
        // Nothing to do the second time, and nothing touched.
        recover_now("ubisoft:1", &root).unwrap();
        assert_eq!(fs::read(root.join("data").join("a.pak")).unwrap(), b"old a");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_update_needs_its_own_room_but_one_that_writes_nothing_needs_none() {
        const GB: u64 = 1 << 30;
        assert!(enough_for_update(0, 0), "nothing to write: a full drive is no obstacle");
        assert!(enough_for_update(10 * GB, 5 * GB));
        assert!(!enough_for_update(5 * GB, 5 * GB), "the same margin as an install");
        assert!(!enough_for_update(0, 1));
        assert!(space_failure(NO_ROOM.to_owned()).is(Code::UbisoftNoSpace));
        assert!(space_failure(BAD.to_owned()).is(Code::Unclassified));
        assert!(NO_ROOM_TO_UPDATE.is(Code::UbisoftNoSpace));
    }

    #[test]
    fn only_the_games_own_per_user_keys_are_written() {
        let (keys, name) = user_values(r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Ubisoft\Far Cry 3\InstallDir").unwrap();
        assert_eq!(name, "InstallDir");
        assert_eq!(keys, vec![r"Software\Ubisoft\Far Cry 3".to_owned(), r"Software\Wow6432Node\Ubisoft\Far Cry 3".to_owned(),
            r"Software\Classes\VirtualStore\MACHINE\SOFTWARE\Wow6432Node\Ubisoft\Far Cry 3".to_owned()]);
        for refused in ["", r"HKLM\SOFTWARE\Ubisoft\Launcher\Installs\46\InstallDir", r"HKLM\SYSTEM\X\Y",
            r"HKLM\SOFTWARE\Ubisoft\..\Run\X", r"HKLM\SOFTWARE\Ubisoft\Game\"] {
            assert!(user_values(refused).is_none(), "{refused}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_per_user_values_go_when_the_game_does_and_only_its_own() {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        let vendor = format!("AsterTest-{}", std::process::id());
        let row = serde_json::json!({ "install_reg": format!(r"HKEY_LOCAL_MACHINE\SOFTWARE\{vendor}\Game\InstallDir") });
        let (keys, _) = user_values(row["install_reg"].as_str().unwrap()).unwrap();
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let read = |path: &str| user.open_subkey(path).and_then(|key| key.get_value::<String, _>("InstallDir")).ok();
        let (here, elsewhere) = (Path::new(r"D:\Games\ubisoft\46"), Path::new(r"E:\Other\ubisoft\46"));

        seed_registry(&row, here);
        assert!(keys.iter().all(|path| read(path).as_deref() == Some(r"D:\Games\ubisoft\46")));
        // Another folder's uninstall leaves this game's values alone.
        unseed_registry(&row, elsewhere);
        assert!(keys.iter().all(|path| read(path).is_some()));
        // Something else in the key keeps the key.
        user.open_subkey_with_flags(&keys[0], winreg::enums::KEY_SET_VALUE).unwrap().set_value("Language", &"it").unwrap();
        unseed_registry(&row, here);
        assert!(keys.iter().all(|path| read(path).is_none()));
        assert!(user.open_subkey(&keys[0]).is_ok(), "a key holding something else stays");
        assert!(user.open_subkey(&keys[1]).is_err(), "an empty key goes");

        for parent in [r"Software", r"Software\Wow6432Node", r"Software\Classes\VirtualStore\MACHINE\SOFTWARE\Wow6432Node"] {
            let _ = user.open_subkey_with_flags(parent, winreg::enums::KEY_ALL_ACCESS).and_then(|key| key.delete_subkey_all(&vendor));
        }
    }
}
