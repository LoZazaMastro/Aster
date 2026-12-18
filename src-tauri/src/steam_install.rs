//! Follow Steam's per-title transfer record while leaving its prompts in the client.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
use tauri::{AppHandle, Manager};

use crate::install::{self, Progress};
use crate::launcher;
use crate::library::steam::{self, Manifest};
use crate::store::AppState;

pub const ID_PREFIX: &str = "steam:";

const TICK: Duration = Duration::from_secs(1);
const STEAM_START: Duration = Duration::from_secs(120);
const CONFIRM_WAIT: Duration = Duration::from_secs(15 * 60);
const CLIENT_CHECK: Duration = Duration::from_secs(5);
const MAX_LAUNCH_PROBE: Duration = Duration::from_secs(30 * 60);
const RECORD_GRACE: Duration = Duration::from_secs(20);
const UNCONFIRMED_UPDATE: &str = "Steam hasn't confirmed the update";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Waiting,
    Following,
    Detached,
}

static JOBS: Mutex<BTreeMap<u32, Job>> = Mutex::new(BTreeMap::new());
static LAUNCH_PROBES: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

struct Transfer(u32);

impl Transfer {
    fn claim(appid: u32, job: Job) -> Option<Self> {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(&appid) {
            return None;
        }
        jobs.insert(appid, job);
        Some(Self(appid))
    }

    fn detach_pending(&self) -> bool {
        matches!(JOBS.lock().unwrap().get(&self.0), Some(Job::Detached))
    }

    fn begin_following(&self) -> bool {
        let mut jobs = JOBS.lock().unwrap();
        let Some(job) = jobs.get_mut(&self.0) else { return false };
        if *job == Job::Detached {
            return false;
        }
        *job = Job::Following;
        true
    }

    fn finish(self, app: &AppHandle, id: &str, state: &str, total: u64, error: Option<&str>) {
        // A failed transfer reaches the log too: until 9 Dec it showed only in the notifications.
        if let Some(error) = error.filter(|_| state == "error") { crate::log::warn(&format!("steam transfer {id}: {error}")); }
        publish_terminal(app, id, state, total, error);
        drop(self);
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        JOBS.lock().unwrap().remove(&self.0);
    }
}

struct Probe(u32);

impl Probe {
    fn claim(appid: u32) -> Option<Self> {
        LAUNCH_PROBES.lock().unwrap().insert(appid).then(|| Self(appid))
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        LAUNCH_PROBES.lock().unwrap().remove(&self.0);
    }
}

fn appid_of(id: &str) -> Result<u32, String> {
    id.strip_prefix(ID_PREFIX)
        .and_then(|n| n.parse().ok())
        .filter(|appid| *appid > 0)
        .ok_or_else(|| format!("Not a Steam game: {id}"))
}

pub(crate) fn steam_running(sys: &mut System) -> bool {
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    sys.processes().values().any(|p| p.name().eq_ignore_ascii_case("steam.exe") || p.name().eq_ignore_ascii_case("steam"))
}

fn progress(id: &str, m: &Manifest, phase: &str, steam_up: bool) -> Progress {
    let (downloaded, total) = m.downloaded
        .map(|bytes| (bytes.min(m.to_download), m.to_download))
        .unwrap_or((0, 0));
    let percent = if total > 0 { (100.0 * downloaded as f64 / total as f64) as f32 } else { 0.0 };
    let state = match (phase, steam_up) {
        ("downloading" | "installing", false) => "paused",
        _ => phase,
    };
    Progress { id: id.to_owned(), state: state.to_owned(), percent, downloaded, total, error: None }
}

/// How often the Downloads page is read while following a transfer.
const LIVE_CHECK: Duration = Duration::from_secs(2);

fn live_transfer(appid: u32) -> Option<crate::steam_update_client::LiveTransfer> {
    #[cfg(windows)]
    { tauri::async_runtime::block_on(crate::steam_update_client::live_transfer(appid)) }
    #[cfg(not(windows))]
    { let _ = appid; None }
}

fn publish_terminal(app: &AppHandle, id: &str, state: &str, total: u64, error: Option<&str>) {
    let (percent, downloaded) = if state == "done" { (100.0, total) } else { (0.0, 0) };
    install::publish(app, Progress { id: id.to_owned(), state: state.to_owned(), percent, downloaded, total,
        error: error.map(str::to_owned) });
}

fn manifest_at(appid: u32, path: &mut Option<PathBuf>) -> Option<Manifest> {
    if path.as_deref().is_none_or(|p| !p.is_file()) {
        *path = steam::manifest_path(appid);
    }
    path.as_deref().and_then(steam::read_manifest)
}

/// The update Aster asked Steam for: the build installed then, and whether Steam's record flagged it.
#[derive(Clone, Copy)]
struct UpdateFrom { build: u64, flagged: bool }

impl UpdateFrom {
    /// Done once the record is back to installed. A flagged update counts when Steam clears its flag:
    /// an update of only a shared part (on 9 Dec the same 174 MB for twenty Ubisoft games) leaves the
    /// game's build number as it was, and Aster reported each of those finished updates as failed.
    /// One found by the silent check was never flagged, so there the build number must change.
    fn done(self, record: &Manifest) -> bool {
        record.installed() && (self.flagged || record.updated_from(self.build))
    }
}

fn follow(app: &AppHandle, id: &str, job: Transfer, mut path: Option<PathBuf>, first: Option<Manifest>, update_from: Option<UpdateFrom>) {
    let mut sys = System::new();
    let start = Instant::now();
    let mut following = false;
    let mut saw_client = false;
    let mut next_client_check = start;
    let mut last_record = start;
    let mut total = 0;
    let mut first = first;
    let mut live = None;
    let mut next_live = start;

    loop {
        if job.detach_pending() {
            return job.finish(app, id, "untracked", total, None);
        }
        let current = if update_from.is_some() {
            path.as_deref().and_then(|path| steam::read_title_manifest(job.0, path))
        } else {
            first.take().or_else(|| manifest_at(job.0, &mut path))
        };
        if let Some(m) = current {
            if let Some(phase) = m.transfer_phase() {
                if !following && !job.begin_following() {
                    return job.finish(app, id, "untracked", total, None);
                }
                following = true;
                last_record = Instant::now();
                if m.to_download > 0 {
                    total = m.to_download;
                }
                let up = phase == "pending" || phase == "paused" || steam_running(&mut sys);
                // Steam's record on disk is stale while it transfers: what its Downloads page shows wins.
                if Instant::now() >= next_live {
                    live = live_transfer(job.0);
                    next_live = Instant::now() + LIVE_CHECK;
                }
                install::publish(app, match &live {
                    // The step under way, as Steam's own page shows it: the download (395 MB), then applying
                    // the update (18 GB), each with its own bytes and percentage.
                    Some(now) => Progress { id: id.to_owned(), state: now.phase.to_owned(), percent: now.percent,
                        downloaded: now.downloaded, total: now.total, error: None },
                    None => progress(id, &m, phase, up),
                });
            } else if m.installed() {
                if update_from.is_some_and(|from| !from.done(&m)) {
                    return job.finish(app, id, "error", total, Some(UNCONFIRMED_UPDATE));
                }
                return job.finish(app, id, "done", total.max(m.to_download), None);
            }
        }
        if following && last_record.elapsed() >= RECORD_GRACE {
            return job.finish(app, id, "error", total, Some("Steam no longer reports this transfer"));
        }
        if !following && Instant::now() >= next_client_check {
            let running = steam_running(&mut sys);
            if update_from.is_some() && start.elapsed() >= STEAM_START {
                return job.finish(app, id, "error", total, Some(UNCONFIRMED_UPDATE));
            }
            if saw_client && !running {
                return job.finish(app, id, "untracked", 0, None);
            }
            // Steam's install dialog closed without installing while Steam stays open: no record ever comes,
            // and the row waited on Steam for ever, refusing a new attempt.
            if saw_client && start.elapsed() >= CONFIRM_WAIT {
                return job.finish(app, id, "untracked", 0, None);
            }
            if !running && start.elapsed() >= STEAM_START {
                return job.finish(app, id, "error", 0, Some("Steam didn't open"));
            }
            saw_client |= running;
            next_client_check = Instant::now() + CLIENT_CHECK;
        }
        std::thread::sleep(TICK);
    }
}

/// Request an installed title's pending update without opening a client window.
pub async fn start_update(app: &AppHandle, id: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        let appid = appid_of(id)?;
        // Found by the silent check while Steam was closed: Steam marks it once started in the background.
        let (path, build, flagged) = match steam::pending_update(appid) {
            Some((path, build)) => (path, build, true),
            None => {
                let (path, build) = steam::silently_outdated(appid).ok_or("Steam no longer reports a pending update for this game")?;
                (path, build, false)
            }
        };
        let Some(job) = Transfer::claim(appid, Job::Waiting) else {
            return if install::updating(id) { Ok(()) } else { Err(install::TRANSFER_BUSY.into()) };
        };
        install::publish_update(app, Progress { id: id.into(), state: "pending".into(), ..Default::default() }, "steam");
        if let Err(error) = crate::steam_update_client::resume(appid, &path, build).await {
            job.finish(app, id, "untracked", 0, None);
            return Err(error);
        }
        let (app, id) = (app.clone(), id.to_owned());
        std::thread::spawn(move || follow(&app, &id, job, Some(path), None, Some(UpdateFrom { build, flagged })));
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (app, id);
        Err("Steam's background update control isn't available".into())
    }
}

fn needs_prompt(manifest: Option<Manifest>) -> bool {
    manifest.is_none_or(|m| !m.installed() && m.transfer_phase().is_none())
}

fn install_client_target(appid: u32, waiting: bool, manifest: Option<Manifest>) -> String {
    if waiting && needs_prompt(manifest) {
        format!("steam://install/{appid}")
    } else {
        "steam://open/downloads".to_string()
    }
}

/// Reopen this title's confirmation only while still waiting. An active transfer belongs in Downloads.
pub(crate) fn client_target(id: &str) -> Result<String, String> {
    let appid = appid_of(id)?;
    let waiting = JOBS.lock().unwrap().get(&appid) == Some(&Job::Waiting);
    let manifest = steam::manifest_path(appid).as_deref().and_then(steam::read_manifest);
    Ok(install_client_target(appid, waiting, manifest))
}

/// Observes any active transfer. Opens a Steam prompt only for a fresh installation.
pub fn start(app: &AppHandle, id: &str, already_installed: bool) -> Result<(), String> {
    let appid = appid_of(id)?;
    let path = steam::manifest_path(appid);
    let manifest = path.as_deref().and_then(steam::read_manifest);
    if already_installed && !manifest.is_some_and(|manifest| manifest.transfer_phase().is_some()) {
        return Ok(());
    }
    let Some(job) = Transfer::claim(appid, Job::Waiting) else { return Ok(()) };
    let waiting = !already_installed && needs_prompt(manifest);
    if waiting {
        launcher::open_external(&format!("steam://install/{appid}"))?;
    }
    let state = if waiting { "client" } else { "pending" };
    install::publish(app, Progress { id: id.to_owned(), state: state.into(), ..Default::default() });
    let (app, id) = (app.clone(), id.to_owned());
    std::thread::spawn(move || follow(&app, &id, job, path, manifest, None));
    Ok(())
}

fn launch_waiting_for_confirmation(id: &str) -> bool {
    #[cfg(windows)]
    {
        crate::launch_curtain::watching(id)
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        false
    }
}

/// A normal play request can make Steam start an update. Observe only after its title record
/// reports a transfer, and let Steam continue its original play request after installation.
pub fn observe_launch(app: &AppHandle, id: &str) {
    let Ok(appid) = appid_of(id) else { return };
    let Some(probe) = Probe::claim(appid) else { return };
    let (app, id) = (app.clone(), id.to_owned());
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut path = None;
        while start.elapsed() < MAX_LAUNCH_PROBE {
            let confirming = launch_waiting_for_confirmation(&id);
            if start.elapsed() >= STEAM_START && !confirming {
                return;
            }
            if let Some(m) = manifest_at(appid, &mut path).filter(|m| m.transfer_phase().is_some()) {
                if let Some(job) = Transfer::claim(appid, Job::Following) {
                    drop(probe);
                    follow(&app, &id, job, path, Some(m), None);
                }
                return;
            }
            if !confirming && app.state::<AppState>().running.lock().unwrap().iter().any(|game| game.id == id && game.detected) {
                return;
            }
            std::thread::sleep(TICK);
        }
    });
}

/// Observe a Steam-started update from its manifest without talking to the client.
pub(crate) fn follow_passive_update(app: &AppHandle, appid: u32, path: PathBuf, manifest: Manifest) {
    let Some(job) = Transfer::claim(appid, Job::Following) else { return; };
    let app = app.clone();
    let id = format!("{ID_PREFIX}{appid}");
    // An installed game's transfer is an update: its row names Steam's two steps, download and applying.
    install::publish_update(&app, Progress { id: id.clone(), state: "pending".into(), ..Default::default() }, "steam");
    std::thread::spawn(move || follow(&app, &id, job, Some(path), Some(manifest), None));
}

/// Drop only our pending observation. Active transfers stay under Steam's queue controls.
pub fn cancel(id: &str) -> Result<(), String> {
    let appid = appid_of(id)?;
    {
        let mut jobs = JOBS.lock().unwrap();
        if let Some(job) = jobs.get_mut(&appid) {
            if *job == Job::Waiting || *job == Job::Detached {
                *job = Job::Detached;
                return Ok(());
            }
        }
    }
    launcher::open_external("steam://open/downloads")
}

/// Aster ids of the Steam downloads or updates Steam has already queued or started.
pub fn under_way() -> Vec<String> {
    steam::downloading().into_iter().map(|appid| format!("{ID_PREFIX}{appid}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const STARTED: Manifest = Manifest { flags: 1026, build_id: Some(21), to_download: 400, downloaded: Some(100), to_stage: 800, staged: 200 };

    #[test]
    fn a_requested_update_completes_only_on_an_installed_new_build() {
        let installed = Manifest { flags: 4, ..STARTED };
        assert!(installed.updated_from(20));
        assert!(!installed.updated_from(21));
        assert!(!STARTED.updated_from(20));
        assert!(!(Manifest { build_id: None, ..installed }).updated_from(20));
    }

    #[test]
    fn a_flagged_update_of_a_shared_part_completes_with_the_same_build() {
        // 9 Dec: twenty Ubisoft games took the same 174 MB and kept their build numbers.
        let installed = Manifest { flags: 4, ..STARTED };
        let still_flagged = Manifest { flags: 6, ..STARTED };
        assert!(UpdateFrom { build: 21, flagged: true }.done(&installed));
        assert!(!UpdateFrom { build: 21, flagged: true }.done(&still_flagged));
        assert!(!UpdateFrom { build: 21, flagged: false }.done(&installed));
        assert!(UpdateFrom { build: 20, flagged: false }.done(&installed));
    }

    #[test]
    fn reopens_only_an_unconfirmed_title_and_follows_the_existing_transfer() {
        assert_eq!(install_client_target(123, true, None), "steam://install/123");
        assert_eq!(install_client_target(123, false, None), "steam://open/downloads");
        assert_eq!(install_client_target(123, true, Some(STARTED)), "steam://open/downloads");
        let installed = Manifest { flags: 4, ..STARTED };
        assert_eq!(install_client_target(123, true, Some(installed)), "steam://open/downloads");
    }

    #[test]
    fn reads_app_ids() {
        assert_eq!(appid_of("steam:105600"), Ok(105600));
        assert!(appid_of("gamepass:9NBLGGH").is_err());
        assert!(appid_of("steam:0").is_err());
        assert!(appid_of("steam:1 & calc").is_err());
    }

    #[test]
    fn reports_the_exact_title_counter_instead_of_scaled_disk_writes() {
        let manifest = Manifest { downloaded: Some(130), ..STARTED };
        let p = progress("steam:1", &manifest, "downloading", true);
        assert_eq!((p.state.as_str(), p.percent, p.downloaded, p.total), ("downloading", 32.5, 130, 400));
    }

    #[test]
    fn never_estimates_bytes_from_staging_or_inactive_other_titles() {
        let manifest = Manifest { downloaded: None, staged: 400, ..STARTED };
        let p = progress("steam:1", &manifest, "installing", true);
        assert_eq!((p.state.as_str(), p.percent, p.downloaded, p.total), ("installing", 0.0, 0, 0));
        assert_eq!(progress("steam:1", &STARTED, "downloading", false).state, "paused");
        assert_eq!(progress("steam:1", &STARTED, "downloading", true).state, "downloading");
    }

    #[test]
    fn an_install_and_a_launch_cannot_both_own_the_same_transfer() {
        let id = u32::MAX;
        let first = Transfer::claim(id, Job::Waiting).unwrap();
        assert!(Transfer::claim(id, Job::Following).is_none());
        assert!(first.begin_following());
        assert!(!first.detach_pending());
        drop(first);
        assert!(Transfer::claim(id, Job::Following).is_some());
    }
    #[test]
    fn a_duplicate_probe_cannot_release_another_launch() {
        let appid = u32::MAX - 1;
        let first = Probe::claim(appid).unwrap();
        assert!(Probe::claim(appid).is_none());
        assert!(Probe::claim(appid).is_none());
        drop(first);
        assert!(Probe::claim(appid).is_some());
    }
}
