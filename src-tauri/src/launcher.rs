//! Starting games through their own launchers, and noticing any library game that runs,
//! whether Aster started it or not, so playtime and "last played" stay honest. Several can
//! run at once: a game and a browser, or two games.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tauri::{AppHandle, Emitter, Manager};

use crate::model::{now, Game, Launch};
use crate::store::AppState;

#[cfg(windows)]
#[path = "launcher_browser.rs"]
mod browser_window;
#[cfg(windows)]
mod package_kind;
#[cfg(windows)]
#[path = "launcher_windows.rs"]
pub(crate) mod launch_windows;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Running {
    pub id: String,
    pub started_at: i64,
    /// False while a launch from Aster is still waiting for the game's process.
    pub detected: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Stopped {
    id: String,
    seconds: u64,
}

/// A launch from Aster whose process hasn't shown up yet.
#[derive(Clone)]
struct Pending {
    id: String,
    at: Instant,
    requested_at: Instant,
    pid: Option<u32>,
    trackable: bool,
    #[cfg(windows)]
    spawned_process: Option<crate::audio_devices::GameProcess>,
    #[cfg(windows)]
    requires_emulator_surface: bool,
    #[cfg(windows)]
    check_desktop_root: bool,
    #[cfg(windows)]
    direct_exit_process: Option<crate::audio_devices::GameProcess>,
    #[cfg(windows)]
    checking_emulator_dialog: bool,
}

impl Pending {
    fn checking_emulator_dialog(&self) -> bool {
        #[cfg(windows)]
        { self.checking_emulator_dialog }
        #[cfg(not(windows))]
        { false }
    }
}

struct Session {
    since: Instant,
    started_at: i64,
    playtime_target: Option<crate::playtime_sync::Target>,
    misses: u32,
    credited_minutes: u64,
    game: bool,
    launched_at: Option<Instant>,
}

impl Session {
    fn uncredited_minutes(&self, seconds: u64, closing: bool) -> u64 {
        if !self.game { return 0; }
        let rounding = if closing { 30 } else { 0 };
        (seconds.saturating_add(rounding) / 60).saturating_sub(self.credited_minutes)
    }
}

#[cfg(windows)]
fn managed_game_frame(id: &str, pending_id: Option<&str>, session: Option<&Session>) -> bool {
    pending_id == Some(id) || session.is_some_and(|s| s.game && s.launched_at.is_some())
}

/// What identifies a game's processes: its install folder, or known executable names.
struct Target {
    id: String,
    dir: Option<String>,
    exes: Vec<String>,
    exact_exe: Option<String>,
    /// An app counts as running only while it has a window: Spotify or Discord in the tray
    /// isn't something the player is in.
    window: bool,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct FailedEmulator {
    process: crate::audio_devices::GameProcess,
    dialog: isize,
}
#[cfg(windows)]
static FAILED_EMULATORS: LazyLock<Mutex<HashMap<String, FailedEmulator>>> = LazyLock::new(Default::default);

/// The processes each running game was last seen with, so closing or switching to one game
/// doesn't reach another that runs the same program, as games added from one emulator do.
static PIDS: LazyLock<Mutex<HashMap<String, HashSet<u32>>>> = LazyLock::new(Default::default);
#[cfg(windows)]
static GAME_AUDIO_PROCESSES: LazyLock<Mutex<HashMap<String, Vec<crate::audio_devices::GameProcess>>>> = LazyLock::new(Default::default);
#[cfg(windows)]
#[derive(Clone, Copy)]
struct CloseProcess {
    requested_at: Option<Instant>,
    identity: crate::audio_devices::GameProcess,
}
#[cfg(windows)]
static GAME_CLOSE_PROCESSES: LazyLock<Mutex<HashMap<String, CloseProcess>>> = LazyLock::new(Default::default);

#[cfg(windows)]
struct GameExitWatch {
    hosted: Option<(isize, u32, u64)>, // confirmed frame, host and host birth
    launched_at: Instant,
    process: crate::audio_devices::GameProcess,
    exited_at: Option<Instant>,
    surface_confirmed: bool,
}

#[cfg(windows)]
static GAME_EXITS: LazyLock<Mutex<HashMap<String, GameExitWatch>>> = LazyLock::new(Default::default);
#[cfg(windows)]
static TRACKER_THREAD: OnceLock<std::thread::Thread> = OnceLock::new();

#[cfg(windows)]
pub(crate) fn remember_hosted_frame(id: &str, launched_at: Instant, frame: isize, host: u32, game: crate::audio_devices::GameProcess) {
    if frame == 0 || host <= 4 || game.pid == host { return; }
    let Some(birth) = crate::launch_curtain::live_process_creation(host) else { return };
    let mut watches = GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(w) = watches.get_mut(id).filter(|w| w.launched_at == launched_at && w.process == game
        && w.surface_confirmed && w.exited_at.is_none()) {
        w.hosted = Some((frame, host, birth));
    }
}

#[cfg(windows)]
pub(crate) fn hosted_frames() -> Vec<isize> {
    GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner()).values()
        .filter(|w| w.exited_at.is_none()).filter_map(|w| w.hosted.map(|f| f.0)).collect()
}

#[cfg(windows)]
fn hosted_candidate(watches: &HashMap<String, GameExitWatch>, handle: isize)
    -> Option<(String, u32, u64, crate::audio_devices::GameProcess)> {
    let mut matches = watches.iter().filter_map(|(id, w)| {
        let (frame, host, born) = w.hosted?;
        (frame == handle && w.surface_confirmed && w.exited_at.is_none()).then_some((id, host, born, w.process))
    });
    let (id, host, born, game) = matches.next()?;
    if matches.next().is_some() { return None; }
    Some((id.clone(), host, born, game))
}

#[cfg(all(test, windows))]
#[test]
fn hosted_candidate_needs_one_live_confirmed_launch() {
    let now = Instant::now();
    let watch = |pid| GameExitWatch { hosted: Some((302, 81, 900)), launched_at: now,
        process: crate::audio_devices::GameProcess { pid, created: 24 }, exited_at: None, surface_confirmed: true };
    let mut watches = HashMap::from([(String::from("first"), watch(42))]);
    assert!(hosted_candidate(&watches, 301).is_none());
    assert_eq!(hosted_candidate(&watches, 302).unwrap().3.pid, 42);
    watches.insert(String::from("next"), watch(43));
    assert!(hosted_candidate(&watches, 302).is_none());
    watches.get_mut("first").unwrap().exited_at = Some(now);
    assert_eq!(hosted_candidate(&watches, 302).unwrap().3.pid, 43);
    watches.get_mut("next").unwrap().surface_confirmed = false;
    assert!(hosted_candidate(&watches, 302).is_none());
    watches.get_mut("next").unwrap().hosted = None;
    assert!(hosted_candidate(&watches, 302).is_none());
}

#[cfg(windows)]
pub(crate) fn hosted_frame_game(handle: isize) -> Option<crate::audio_devices::GameProcess> {
    let (id, host, born, game) = {
        let watches = GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner());
        hosted_candidate(&watches, handle)?
    };
    let frame = handle as windows_sys::Win32::Foundation::HWND;
    if window_owner(frame) != host || crate::launch_curtain::live_process_creation(host) != Some(born)
        || window_game_id(game.pid).as_ref() != Some(&id) || !current_game_audio_process(&id, game) { return None; }
    match crate::launch_curtain::frame_renderer(frame, host, None, &[game]) {
        Some(pair) if pair == (game.pid, game.created) => Some(game),
        Some((pid, _)) if window_game_id(pid).is_some() => None,
        _ => crate::launch_curtain::same_frame_app(frame, game).then_some(game),
    }
}

/// Wake the process tracker when a confirmed game exits. A launcher or a splash window
/// cannot arm this path, and the same game may have been started again by then.
#[cfg(windows)]
pub(crate) fn watch_game_exit(id: &str, launched_at: Instant, pid: u32, created: u64) {
    watch_process_exit(id, launched_at, crate::audio_devices::GameProcess { pid, created }, true);
}

#[cfg(windows)]
fn watch_process_exit(id: &str, launched_at: Instant, process: crate::audio_devices::GameProcess, surface_confirmed: bool) {
    {
        let mut watches = GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(watch) = watches.get_mut(id) {
            if watch.launched_at > launched_at { return; }
            if watch.launched_at == launched_at {
                if watch.process == process {
                    let restore = surface_confirmed && !watch.surface_confirmed && watch.exited_at.is_some();
                    watch.surface_confirmed |= surface_confirmed;
                    let still_running = watch.exited_at.is_none();
                    drop(watches);
                    if surface_confirmed && still_running { crate::dualsense_xbox::confirm(id, launched_at, process); }
                    if restore { game_return::game_exited(id, launched_at); }
                    return;
                }
                if !surface_confirmed || (watch.surface_confirmed && watch.exited_at.is_none()) { return; }
            }
        }
        watches.insert(id.to_owned(), GameExitWatch { hosted: None, launched_at, process, exited_at: None, surface_confirmed });
    }
    if surface_confirmed { crate::dualsense_xbox::confirm(id, launched_at, process); }
    let id = id.to_owned();
    let _ = std::thread::Builder::new().name("Aster game exit".into()).spawn(move || {
        if !crate::launch_curtain::wait_for_game_exit(process.pid, process.created) { return; }
        let mut watches = GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(watch) = watches.get_mut(&id).filter(|watch| watch.launched_at == launched_at && watch.process == process)
            else { return; };
        watch.exited_at = Some(Instant::now());
        let surface_confirmed = watch.surface_confirmed;
        drop(watches);
        crate::log::info(&format!("game process exited {id} pid={} surface_confirmed={surface_confirmed}", process.pid));
        if surface_confirmed {
            crate::dualsense_xbox::end(&id, launched_at);
            game_return::game_exited(&id, launched_at);
        }
        if let Some(tracker) = TRACKER_THREAD.get() { tracker.unpark(); }
    });
    if surface_confirmed {
        if let Some(tracker) = TRACKER_THREAD.get() { tracker.unpark(); }
    }
}

#[cfg(windows)]
fn observed_game_exit(id: &str, launched_at: Option<Instant>) -> Option<Instant> {
    GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner()).get(id).filter(|watch| Some(watch.launched_at) == launched_at)
        .and_then(|watch| watch.exited_at)
}

#[cfg(windows)]
fn tracked_surface(app: &AppHandle, id: &str, pids: &HashSet<u32>, window: windows_sys::Win32::Foundation::HWND,
    allow_background: bool) -> Option<crate::audio_devices::GameProcess> {
    if pids.is_empty() { return None; }
    let game = crate::find_game(&app.state::<AppState>(), id)?;
    crate::launch_curtain::tracked_game_surface(&game, window).filter(|process| pids.contains(&process.pid))
        .or_else(|| if allow_background { crate::launch_curtain::visible_tracked_game_surface(&game, pids) } else { None })
}

#[cfg(windows)]
fn retire_game_processes(
    sys: &System, candidates: HashSet<u32>, retired: &mut HashMap<u32, u64>, managed: &mut HashSet<u32>,
) {
    for pid in candidates {
        managed.remove(&pid);
        if let Some(process) = current_game_process(sys, pid) {
            retired.insert(pid, process.created);
        }
    }
}

#[cfg(windows)]
fn recorded_process_matches(recorded: Option<u64>, current: Option<u64>) -> bool {
    recorded.is_some() && recorded == current
}

#[cfg(windows)]
fn close_identity(target: &Target, identity: crate::audio_devices::GameProcess, from_session: bool) -> bool {
    let Some(process) = crate::launch_curtain::Process::waitable(identity.pid) else { return false; };
    if !process.matches(identity) { return false; }
    let Some(executable) = process.image() else { return false; };
    let name = file_name(&executable).to_ascii_lowercase();
    if crate::launch_curtain::auxiliary(&name) { return false; }
    if from_session { return true; }
    let path = normalize_path(&executable);
    target.exact_exe.as_ref() == Some(&path)
        || target.dir.as_ref().is_some_and(|dir| path.starts_with(dir)) && target.exes.contains(&name)
}

#[cfg(windows)]
fn select_close_process(renderer: Option<crate::audio_devices::GameProcess>,
    renderer_parent: Option<u32>, child: Option<crate::audio_devices::GameProcess>, managed: bool,
    mut candidates: impl Iterator<Item = crate::audio_devices::GameProcess>) -> Option<crate::audio_devices::GameProcess> {
    // Another instance of the same executable may have taken the foreground.
    let renderer = renderer.filter(|renderer| child.is_none_or(|child| *renderer == child
        || renderer.created >= child.created && renderer_parent == Some(child.pid)));
    if let Some(process) = renderer.or(child) { return Some(process); }
    if managed { return None; }
    let only = candidates.next()?;
    candidates.next().is_none().then_some(only)
}

#[cfg(windows)]
fn confirmed_launch_surface(id: &str, launched_at: Instant, pid: u32) -> bool {
    let process = GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner()).get(id)
        .filter(|watch| watch.surface_confirmed && watch.launched_at == launched_at
            && watch.process.pid == pid && watch.exited_at.is_none())
        .map(|watch| watch.process);
    process.is_some_and(|process| crate::launch_curtain::live_process_creation(pid) == Some(process.created))
}

#[cfg(windows)]
pub(crate) fn game_audio_processes(id: &str) -> Vec<crate::audio_devices::GameProcess> {
    GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|state| state.into_inner()).get(id).cloned().unwrap_or_default()
}

#[cfg(windows)]
// Games whose window Aster must leave as the game made it: no borderless fit, no fitted
// client, no refit after a display change. Set at each launch from the game's properties.
static COMPOSITOR_OFF: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(crate) fn compositor_off(id: &str) -> bool {
    COMPOSITOR_OFF.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|game| game == id)
}

pub(crate) fn compositor_off_for(pid: u32) -> bool {
    !COMPOSITOR_OFF.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
        && window_game_id(pid).is_some_and(|id| compositor_off(&id))
}

fn remember_compositor_choice(id: &str, off: bool) {
    let mut games = COMPOSITOR_OFF.lock().unwrap_or_else(|e| e.into_inner());
    games.retain(|game| game != id);
    if off { games.push(id.to_owned()); }
}

/// Andrea, 17 Dec (Assassin's Creed Syndicate): «non accettano anche il pannello di controllo di Aster». After a
/// game switches the display mode Windows can be left with no window in front, and Home then had nothing to
/// open over. The running game's own largest visible window is put back in front, so the Control Center opens
/// over the game as with any other. False when no game Aster started has such a window.
#[cfg(windows)]
pub(crate) fn bring_running_game_forward() -> bool {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};
    let pids: Vec<u32> = GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|state| state.into_inner()).values().flatten()
        .filter(|process| crate::launch_curtain::live_process_creation(process.pid) == Some(process.created))
        .map(|process| process.pid).collect();
    if pids.is_empty() { return false; }
    let area = |hwnd| {
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 { return 0i64; }
        i64::from(rect.right - rect.left).max(0) * i64::from(rect.bottom - rect.top).max(0)
    };
    let Some(window) = main_windows(&pids).into_iter().max_by_key(|hwnd| area(*hwnd)).filter(|hwnd| area(*hwnd) > 0) else { return false; };
    let taken = focus_window_firmly(window) && unsafe { GetForegroundWindow() } == window;
    crate::log::info(&format!("Home with no window in front: the running game was put back in front first, taken={taken}"));
    taken
}

pub(crate) fn window_game_id(pid: u32) -> Option<String> {
    let created = crate::launch_curtain::live_process_creation(pid)?;
    let process = crate::audio_devices::GameProcess { pid, created };
    let owners = GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|state| state.into_inner());
    let mut matches = owners.iter().filter(|(_, processes)| processes.contains(&process));
    let (id, _) = matches.next()?;
    matches.next().is_none().then(|| id.clone())
}

#[cfg(windows)]
fn foreground_game_pid(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindow, GW_OWNER};
    if hwnd.is_null() || !unsafe { GetWindow(hwnd, GW_OWNER) }.is_null() { return None; }
    let mut class = [0u16; 64];
    let count = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
    if class[..count].iter().copied().eq("#32770".encode_utf16()) { return None; }
    let owner = window_owner(hwnd);
    if owner == 0 || owner == std::process::id() { return None; }
    if exe_of(owner).is_some_and(|path| file_name(&path).eq_ignore_ascii_case("ApplicationFrameHost.exe")) {
        foreground_frame_pid(hwnd, owner)
    } else {
        Some(owner)
    }
}

#[cfg(windows)]
fn has_game_processes() -> bool {
    !GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

#[cfg(windows)]
fn pending_game_pid(launch: &Pending) -> Option<u32> {
    launch.pid.filter(|_| !launch.id.starts_with("app:"))
}

#[cfg(windows)]
pub(crate) fn foreground_is_tracked_game(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    if !has_game_processes() && PENDING.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .and_then(pending_game_pid).is_none() {
        return false;
    }
    let Some(pid) = foreground_game_pid(hwnd) else { return false; };
    if window_game_id(pid).is_some_and(|id| !id.starts_with("app:")) { return true; }
    let waiting = PENDING.lock().unwrap_or_else(|error| error.into_inner());
    waiting.as_ref().and_then(pending_game_pid) == Some(pid)
}

#[cfg(windows)]
pub(crate) fn confirmed_foreground_game(app: &AppHandle, hwnd: windows_sys::Win32::Foundation::HWND) -> Option<crate::audio_devices::GameProcess> {
    if !has_game_processes() { return None; }
    let pid = foreground_game_pid(hwnd)?;
    let id = window_game_id(pid)?;
    let game = crate::find_game(&app.state::<AppState>(), &id).filter(|game| !game.is_app())?;
    crate::launch_curtain::tracked_game_surface(&game, hwnd).filter(|&process| {
        process.pid == pid && current_game_audio_process(&id, process)
    })
}

#[cfg(windows)]
pub(crate) fn current_game_audio_process(id: &str, process: crate::audio_devices::GameProcess) -> bool {
    GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|state| state.into_inner()).get(id).is_some_and(|pids| pids.contains(&process))
        && crate::launch_curtain::live_process_creation(process.pid) == Some(process.created)
}

/// A process a launch from Aster claimed, and who it belongs to for as long as it runs.
struct Claim {
    name: String,
    started_at: u64,
    owners: Vec<String>,
    #[cfg(windows)]
    spawned_process: Option<(Instant, crate::audio_devices::GameProcess)>,
    #[cfg(windows)]
    emulator_surface: Option<(String, Instant)>,
}

/// Who a process belongs to. A launch claims the process it started, so of several shortcuts
/// that run one emulator only the one launched counts as running, along with an app that runs
/// the same program, like that emulator on the Apps tab. Without a launch claim, a shared
/// executable only identifies a game when its install path distinguishes it.
fn owners_of(matched: &[&Target], claimed: Option<&str>, path: Option<&str>) -> Vec<String> {
    let app = matched.iter().find(|t| t.window);
    let game = || {
        let mut best = None;
        let mut best_score = 0;
        for target in matched.iter().filter(|t| !t.window) {
            let score = match (&target.dir, path) {
                (Some(dir), Some(exe)) if exe.starts_with(dir) => dir.len() + 1,
                (Some(_), Some(_)) => continue,
                _ => 1,
            };
            if score > best_score { best = Some(target.id.as_str()); best_score = score; }
            else if score == best_score { best = None; }
        }
        if best_score <= 1 && app.is_some() { None } else { best }
    };
    let Some(first) = claimed.or_else(game).or_else(|| app.map(|t| t.id.as_str())) else { return Vec::new() };
    let mut owners = vec![first.to_string()];
    if !matched.iter().any(|t| t.id == first && t.window) {
        owners.extend(matched.iter().find(|t| t.window && t.id != first).map(|t| t.id.clone()));
    }
    owners
}

/// The processes the tracker last saw for a game, or the one Aster just started for it.
fn known_pids(id: &str) -> Option<HashSet<u32>> {
    let seen = PIDS.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned();
    if seen.as_ref().is_some_and(|pids| !pids.is_empty()) { return seen; }
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|p| p.id == id).and_then(|p| p.pid)
        .map(|pid| HashSet::from([pid])).or(seen)
}

/// Launchers like Steam may update or show a login before the game appears.
const DETECT_WINDOW: Duration = Duration::from_secs(150);
const POLL: Duration = Duration::from_secs(3);
/// Polls a game may be missing before its session ends; covers games that restart
/// themselves through anti-cheat or a launcher stub.
const GRACE_POLLS: u32 = 3;
/// Those restarts happen while a game starts. Once it has run this long, its processes being
/// gone means the player has quit, and the session ends at the first poll that finds none.
const RESTART_WINDOW: Duration = Duration::from_secs(90);
const EMULATOR_START_PENDING: &str = "Wait for the emulator to finish starting.";

fn polls_before_ending(running_for: Duration) -> u32 {
    if running_for < RESTART_WINDOW { GRACE_POLLS } else { 1 }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SkippedLaunch { Superseded, Running }

#[cfg(windows)]
fn skip_reason(current: bool, detected: bool) -> Option<SkippedLaunch> {
    if !current { Some(SkippedLaunch::Superseded) }
    else { detected.then_some(SkippedLaunch::Running) }
}

#[cfg(windows)]
fn recheck_launch(app: &AppHandle, game: &Game, timing: Option<&crate::launch_curtain::Timing>) -> Option<SkippedLaunch> {
    let ticket = timing?;
    let detected = app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner())
        .iter().any(|entry| entry.id == game.id && entry.detected);
    skip_reason(game.installed && !game.is_app() && ticket.current(&game.id), detected)
}

#[cfg(windows)]
fn skip_launch(app: &AppHandle, id: &str, reason: SkippedLaunch, timing: Option<&crate::launch_curtain::Timing>) -> SkippedLaunch {
    if reason == SkippedLaunch::Running && timing.is_some_and(|ticket| ticket.current(id)) {
        let _ = switch_to(app, id);
        return SkippedLaunch::Running;
    }
    crate::log::info(&format!("launch {id}: superseded before dispatch"));
    SkippedLaunch::Superseded
}

pub fn launch(app: &AppHandle, game: &Game, curtain_hold_ms: Option<u64>,
    #[cfg(windows)] timing: Option<crate::launch_curtain::Timing>) -> Result<Option<SkippedLaunch>, String> {
    // A previous cloud sync may return after a newer game is already on screen.
    // Do not touch its resources, emulator settings or focus.
    #[cfg(windows)]
    if let Some(reason) = recheck_launch(app, game, timing.as_ref()) {
        return Ok(Some(skip_launch(app, &game.id, reason, timing.as_ref())));
    }
    #[cfg(windows)]
    crate::game_resources::release();
    if PENDING.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(Pending::checking_emulator_dialog) {
        return Err(EMULATOR_START_PENDING.into());
    }
    #[cfg(windows)]
    {
        let failed = FAILED_EMULATORS.lock().unwrap_or_else(|e| e.into_inner()).get(&game.id).copied();
        if let Some(failed) = failed {
            if crate::launch_curtain::live_process_creation(failed.process.pid) == Some(failed.process.created) {
                return Err("The emulator is still open. Close it and try again.".into());
            }
            clear_failed_emulator(app, &game.id, failed);
        }
    }
    let mut resolved = crate::emulators::game_for_launch(app, game).map_err(|error| {
        crate::log::emulation("ERROR", "launch", &game.id, format_args!("preparation failed: {error}"));
        error
    })?;
    let mut video_cleanup = resolved.as_mut().and_then(|launch| launch.video_cleanup.take());
    let game = resolved.as_ref().map_or(game, |launch| &launch.game);
    if !game.installed {
        // Epic and Amazon games download inside Aster; never through the stores' own apps.
        if crate::store_game_operations::installable(&app.state::<crate::store::AppState>(), game) {
            return crate::store_game_operations::start(app, game, Default::default()).map(|_| None);
        }
        // Owned elsewhere: hand over to the store's install dialog, nothing to track yet.
        crate::log::info(&format!("install {} via {:?}", game.id, game.launch));
        return match &game.launch {
            #[cfg(windows)]
            Launch::Uri { uri } if web_protocol(uri).is_some() => open_native_external(app, uri, None).map(|_| ()),
            Launch::Uri { uri } => open_uri(uri),
            Launch::Exe { .. } => Err("This game isn't installed".into()),
        }.map(|_| None);
    }
    let extra = if resolved.is_some() { Vec::new() } else { crate::launch_arguments::configured(app, game)? };
    // Aster waits for the game before starting it (Mantel 0.5.5). Through the shell, a program
    // that asks for administrator rights can be running before the shell call returns, and the
    // tracker must still see it as this launch: otherwise the game counts as started elsewhere
    // and the player gets no "Playing" or "Close" for it.
    let requested_at = Instant::now();
    #[cfg(windows)]
    let return_from_emulator_dialog = app.get_window("main").and_then(|window| window.is_focused().ok()).unwrap_or(false);
    let waiting = Pending { id: game.id.clone(), at: requested_at, requested_at, pid: None, trackable: true,
        #[cfg(windows)]
        spawned_process: None,
        #[cfg(windows)]
        requires_emulator_surface: (!game.managed_install || game.emulation_platform.as_deref() == Some("xbox360"))
            && crate::launch_curtain::requires_emulator_surface(game),
        #[cfg(windows)]
        check_desktop_root: resolved.is_none() && !game.is_app() && game.emulation_platform.is_none()
            && !game.source_id.starts_with("emu-") && game.source != "xbox"
            && !matches!(&game.launch, Launch::Uri { uri } if package_aumid(uri).is_some()),
        #[cfg(windows)]
        direct_exit_process: None,
        #[cfg(windows)]
        checking_emulator_dialog: resolved.as_ref().is_some_and(|launch| launch.check_startup_dialog),
    };
    #[cfg(windows)]
    let package = !game.managed_install && game.site.is_none() && extra.is_empty()
        && matches!(&game.launch, Launch::Uri { uri } if package_aumid(uri).is_some());
    #[cfg(windows)]
    let app_serial;
    let earlier = {
        let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(windows)]
        if let Some(reason) = recheck_launch(app, game, timing.as_ref()) {
            let id = game.id.clone();
            drop(pending);
            drop(resolved);
            if let Some(cleanup) = video_cleanup.take() { cleanup(); }
            return Ok(Some(skip_launch(app, &id, reason, timing.as_ref())));
        }
        if pending.as_ref().is_some_and(Pending::checking_emulator_dialog) {
            drop(pending);
            drop(resolved);
            if let Some(cleanup) = video_cleanup.take() { cleanup(); }
            return Err(EMULATOR_START_PENDING.into());
        }
        #[cfg(windows)]
        {
            // Cancel pending app activation at acceptance, even if a game takes a long
            // time to start. Leave the previous game's return ticket alone on failure.
            app_serial = (package && game.is_app()).then(app_return::reserve_native);
            PACKAGE_APP.store(app_serial.unwrap_or(0), Ordering::Release);
        }
        pending.replace(waiting)
    };
    // An app's window swipes in over Aster (window_swipe.rs); a game starts behind its launch screen.
    #[cfg(windows)]
    if game.is_app() { crate::window_swipe::expect(app); }
    #[cfg(windows)]
    let curtain = if game.is_app() { None } else {
        let Some(guard) = crate::launch_curtain::begin(app, &game.id,
            curtain_hold_ms.is_some() || resolved.is_some(), requested_at, timing) else {
            // A newer preparation won the last race between PENDING and ACTIVE.
            gave_up(&mut PENDING.lock().unwrap_or_else(|e| e.into_inner()), &game.id, requested_at, earlier);
            drop(resolved);
            if let Some(cleanup) = video_cleanup.take() { cleanup(); }
            return Ok(Some(SkippedLaunch::Superseded));
        };
        Some(guard)
    };
    {
        let state = app.state::<AppState>();
        let off = state.user.lock().unwrap_or_else(|error| error.into_inner()).settings.aster.as_ref()
            .and_then(|prefs| prefs.get("gameCompositorOff")).and_then(|games| games.get(&game.id))
            .and_then(serde_json::Value::as_bool).unwrap_or(false);
        remember_compositor_choice(&game.id, off);
    }
    #[cfg(windows)]
    if resolved.is_none() && !game.is_app() && game.site.is_none() && game.emulation_platform.is_none() {
        let state = app.state::<AppState>();
        let enabled = state.user.lock().unwrap_or_else(|error| error.into_inner()).settings.aster.as_ref()
            .and_then(|prefs| prefs.get("gameDualSenseAsXbox")).and_then(|games| games.get(&game.id))
            .and_then(serde_json::Value::as_bool);
        if let Some(guard) = curtain.as_ref().filter(|_| enabled.unwrap_or_else(|| game_dualsense_default(game))) {
            crate::dualsense_xbox::prepare(&game.id, requested_at, crate::guide::physical_dualsense_connected(),
                std::sync::Arc::downgrade(&guard.pad_lifetime));
        }
    }
    #[cfg(windows)]
    let mut launcher_windows = (!game.is_app()).then(|| launch_windows::Snapshot::take(game)).flatten();
    #[cfg(windows)]
    let mut spawned_process = None;
    #[cfg(windows)]
    let ticket = app_serial.map(PackageRequest::App).or_else(||
        curtain.as_ref().filter(|_| package).map(|guard| PackageRequest::Game(guard.ticket())));
    let started: Result<Option<u32>, String> = (|| Ok(if game.managed_install {
        crate::store_game_operations::launch(app, game, &extra)?
    } else { match &game.launch {
        // A shortcut to a program runs that program, as the shortcut would. Through the shell,
        // Windows first asks whether to run a program downloaded from the internet, like an
        // emulator from its site, and from Aster that question fails with code 5 (#34).
        // A program it can't start that way, like one that asks for administrator rights every
        // time, goes through the shell as before, which shows that prompt.
        Launch::Uri { uri } if !extra.is_empty() => {
            let (mut command, track) = match crate::launch_arguments::uri_command(game, uri)? {
                Some(target) => target,
                None => {
                    let state = app.state::<AppState>();
                    let shortcut = crate::launch_arguments::app_shortcut_path(&state, game, uri);
                    (shortcut_command(shortcut.as_deref().unwrap_or(uri), !game.is_app())
                        .ok_or("Launch options are unavailable for this shortcut")?, true)
                }
            };
            let child = command.args(&extra).spawn().map_err(|error| format!("Couldn't start the game: {error}"))?;
            #[cfg(windows)]
            if track { spawned_process = child_identity(&child); }
            track.then(|| child.id())
        }
        #[cfg(windows)]
        Launch::Uri { uri } if crate::launch_arguments::steam_id(game, uri).is_some() => {
            // Let Steam handle its login and per-game launch choices without opening the Library.
            if let Some(client) = crate::library::steam::steam_client() {
                std::process::Command::new(client).args(["-silent", uri]).spawn()
                    .map_err(|error| format!("Couldn't start Steam: {error}"))?;
            } else { open_uri(uri)?; }
            None
        }
        #[cfg(windows)]
        Launch::Uri { uri } if game.site.is_some() || web_protocol(uri).is_some() => {
            open_native_external(app, uri, Some(game.id.clone()))?;
            None
        }
        #[cfg(windows)]
        Launch::Exe { path, args, .. } if game.is_app() && game.site.is_some() => {
            let uri = edge_site_url(Path::new(path), args).ok_or("Invalid Edge website target")?;
            browser_window::open_site_app(app, Path::new(path), uri, game.id.clone())?;
            None
        }
        #[cfg(windows)]
        Launch::Uri { uri } if package_aumid(uri).is_some() => {
            let owner = app.get_window("main").and_then(|window| window.hwnd().ok())
                .map_or(0, |hwnd| hwnd.0 as isize);
            open_uri_for_request(uri, owner, true, ticket)?.map(|(pid, created)| {
                spawned_process = Some(crate::audio_devices::GameProcess { pid, created });
                pid
            })
        }
        #[cfg(windows)]
        Launch::Uri { uri } if game.source == "itch" && uri.starts_with("itch://") => {
            if !crate::itch_library::try_headless_launch(game, uri) { open_uri(uri)?; }
            // itch-setup owns the launch. The game must appear inside its install directory.
            None
        }
        #[cfg(windows)]
        Launch::Uri { uri } if launch_windows::amazon_play_uri(game, uri) && launcher_windows.is_some() => {
            // A protocol activation may reuse a running client without returning a process handle.
            let process = open_uri_process(uri, 0, true)?;
            if let Some(windows) = launcher_windows.as_mut() { windows.record_dispatched_process(process); }
            None
        }
        Launch::Uri { uri } => match shortcut_command(uri, true).map(|mut cmd| (cmd.get_program().to_string_lossy().to_string(), cmd.spawn())) {
            Some((program, Ok(child))) => {
                crate::log::info(&format!("launch {}: its shortcut runs {program}", game.id));
                #[cfg(windows)]
                { spawned_process = child_identity(&child); }
                Some(child.id())
            }
            Some((program, Err(e))) => {
                crate::log::info(&format!("launch {}: {program} didn't start by itself ({e}), so through the shell", game.id));
                open_uri(uri)?;
                None
            }
            None => {
                open_uri(uri)?;
                None
            }
        },
        Launch::Exe { path, args, cwd } => {
            let mut cmd = std::process::Command::new(path);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                if let Some(raw) = battle_net_exec_argument(&game.source, path, args) {
                    cmd.raw_arg(raw);
                } else {
                    cmd.args(args);
                }
                if resolved.is_some() {
                    if crate::emulators::saturn_fullscreen(Path::new(path), args,
                        game.emulation_platform.as_deref(), game.emulated_title_path.as_deref())
                        && std::env::var_os("SDL_VIDEO_MINIMIZE_ON_FOCUS_LOSS").is_none()
                    {
                        cmd.env("SDL_VIDEO_MINIMIZE_ON_FOCUS_LOSS", "0");
                    }
                    cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
                }
            }
            #[cfg(not(windows))]
            cmd.args(args);
            cmd.args(&extra);
            if let Some(dir) = cwd.as_deref().or_else(|| Path::new(path).parent().and_then(Path::to_str)) {
                cmd.current_dir(dir);
            }
            let mut child = cmd.spawn().map_err(|error| {
                if resolved.is_some() {
                    crate::log::emulation("ERROR", "launch", &game.id, format_args!(
                        "spawn failed os_error={:?}", error.raw_os_error()));
                }
                format!("Couldn't start {path}: {error}")
            })?;
            let pid = child.id();
            #[cfg(windows)]
            { spawned_process = child_identity(&child); }
            if resolved.is_some() {
                let cleanup = video_cleanup.take();
                let id = game.id.clone();
                crate::log::emulation("INFO", "launch", &id, format_args!("started pid={pid}"));
                let started_at = Instant::now();
                let worker = std::thread::Builder::new().name("Aster emulator cleanup".into()).spawn(move || {
                    match child.wait() {
                        Ok(status) => {
                            crate::log::emulation(if status.success() { "INFO" } else { "WARN" },
                                "launch", &id, format_args!("closed pid={pid} code={:?} duration_ms={}",
                                    status.code(), started_at.elapsed().as_millis()));
                            if let Some(cleanup) = cleanup {
                                let _diagnostics = crate::log::emulator_config_scope(&id, "restore");
                                cleanup();
                            }
                        }
                        Err(error) => crate::log::emulation("WARN", "launch", &id,
                            format_args!("could not observe exit pid={pid} os_error={:?}", error.raw_os_error())),
                    }
                });
                if worker.is_err() {
                    crate::log::emulation("WARN", "launch", &game.id, format_args!(
                        "could not start exit observer; temporary settings will be restored at the next launch"));
                }
            }
            Some(pid)
        }
    }}))();
    // A slow Windows reply may outlive this launch (including a retry of the same title).
    // Never let its return ticket, pad or error handler replace a more recent session.
    #[cfg(windows)]
    if superseded(ticket) {
        gave_up(&mut PENDING.lock().unwrap_or_else(|e| e.into_inner()), &game.id, requested_at, None);
        crate::dualsense_xbox::end(&game.id, requested_at);
        crate::log::info(&format!("launch {}: discarded superseded package activation", game.id));
        return Ok(Some(SkippedLaunch::Superseded));
    }
    let pid = match started {
        Ok(pid) => pid,
        Err(error) => {
            gave_up(&mut PENDING.lock().unwrap_or_else(|e| e.into_inner()), &game.id, requested_at, earlier);
            #[cfg(windows)]
            crate::dualsense_xbox::end(&game.id, requested_at);
            #[cfg(windows)]
            crate::window_swipe::cancel(app);
            let id = game.id.clone();
            drop(resolved);
            if let Some(cleanup) = video_cleanup.take() {
                let _diagnostics = crate::log::emulator_config_scope(&id, "restore after launch error");
                cleanup();
            }
            // Andrea, 14 Dec: Forza Horizon 3 and Cuphead gave an error that never reached the log.
            crate::log::warn(&format!("launch {id} failed: {error}"));
            return Err(error);
        }
    };
    #[cfg(windows)]
    if let Some(previous) = earlier {
        crate::dualsense_xbox::cancel_waiting(&previous.id, previous.requested_at);
    }
    if game.site.is_some() {
        crate::log::info(&format!("launch {} as website", game.id));
    } else if resolved.is_none() {
        crate::log::info(&format!("launch {} via {:?}", game.id, game.launch));
    }

    // Capture the Galaxy client process before excluding it from the game's renderer PID.
    #[cfg(windows)]
    if let (Some(windows), Some(process)) = (launcher_windows.as_mut(), spawned_process) {
        windows.record_dispatched_process(Some((process.pid, process.created)));
    }
    // A website does not create a game session, even if the shell returns a browser process.
    let client_process = game.source == "battlenet" || (game.source == "gog" &&
        matches!(&game.launch, Launch::Exe { path, .. }
            if Path::new(path).file_name().is_some_and(|name| name.eq_ignore_ascii_case("GalaxyClient.exe"))));
    let pid = if game.site.is_some() || client_process { None } else { pid };
    #[cfg(windows)]
    let spawned_process = spawned_process.filter(|process| Some(process.pid) == pid);
    #[cfg(windows)]
    let dialog_process = spawned_process.filter(|_| resolved.as_ref().is_some_and(|launch| launch.check_startup_dialog));
    let trackable = pid.is_some() || game.install_dir.is_some() || !game.exe_names.is_empty() || game.source == "xbox";

    #[cfg(windows)]
    let return_ticket = (game.site.is_none() && !matches!(&game.launch, Launch::Uri { uri } if web_protocol(uri).is_some()))
        .then(|| {
            let reserved = match ticket { Some(PackageRequest::App(serial)) => Some(serial), _ => None };
            app_return::begin(app, game, pid, spawned_process.map(|process| process.created), reserved)
        });
    #[cfg(windows)]
    let direct_exit_process = pid.filter(|_| resolved.is_some() && game.emulation_platform.as_deref() == Some("3ds")
        && matches!(&game.launch, Launch::Exe { path, .. } if file_name(path).eq_ignore_ascii_case("azahar.exe")))
        .and_then(|pid| crate::launch_curtain::live_process_creation(pid)
            .map(|created| crate::audio_devices::GameProcess { pid, created }));
    {
        let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        started_as(&mut pending, &game.id, requested_at, pid, trackable);
        if let Some(waiting) = pending.as_mut().filter(|waiting| waiting.id == game.id && waiting.requested_at == requested_at) {
            #[cfg(windows)]
            {
                waiting.spawned_process = spawned_process;
                waiting.direct_exit_process = direct_exit_process;
                waiting.checking_emulator_dialog = dialog_process.is_some();
            }
            // A late spawn must not evict another game's undetected row.
            launched(&mut app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()), &waiting.id, now());
        }
    }
    #[cfg(windows)]
    if let Some(curtain) = curtain {
        let limit = if trackable { DETECT_WINDOW } else { Duration::from_secs(8) };
        crate::launch_curtain::watch(app.clone(), game.clone(), pid, limit, curtain_hold_ms, curtain, launcher_windows, return_ticket,
            dialog_process.map(|process| (process.pid, process.created)));
    }
    #[cfg(windows)]
    if let Some(process) = dialog_process {
        watch_emulator_dialog(app.clone(), game.id.clone(), requested_at, process, return_from_emulator_dialog);
    }
    #[cfg(not(windows))]
    let _ = curtain_hold_ms;
    Ok(None)
}

#[cfg(windows)]
fn battle_net_exec_argument(source: &str, path: &str, args: &[String]) -> Option<String> {
    let [argument] = args else { return None };
    if source != "battlenet" || !file_name(path).eq_ignore_ascii_case("Battle.net.exe") {
        return None;
    }
    let product = argument.strip_prefix("--exec=launch ")?;
    if product.is_empty() || product.len() > 48 || !product.as_bytes()[0].is_ascii_alphanumeric()
        || !product.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')) {
        return None;
    }
    // The Windows Battle.net client expects the value of --exec in quotes.
    // https://github.com/JosefNemec/PlayniteExtensions/blob/master/source/Libraries/BattleNetLibrary/BattleNetGameController.cs
    Some(format!(r#"--exec="launch {product}""#))
}

#[cfg(all(test, windows))]
#[test]
fn battle_net_launch_quotes_only_the_validated_exec_value() {
    let exe = r"C:\Program Files (x86)\Battle.net\Battle.net.exe";
    let generated = ["--exec=launch WLBY".into()];
    assert_eq!(battle_net_exec_argument("battlenet", exe, &generated).as_deref(),
        Some(r#"--exec="launch WLBY""#));
    assert!(battle_net_exec_argument("battlenet", exe, &["--exec=launch x\" --exit".into()]).is_none());
    assert!(battle_net_exec_argument("custom", exe, &generated).is_none());
    assert!(battle_net_exec_argument("battlenet", r"C:\Games\CrashBandicoot4.exe", &generated).is_none());
}

#[cfg(windows)]
pub(crate) fn restore_cursor_for_main_window(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ClipCursor, GetClipCursor, GetForegroundWindow, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };
    // The underlying game can confine the shared cursor. Remove confinement only after Aster
    // actually owns the foreground, so game input remains independent of the launcher.
    unsafe {
        if GetForegroundWindow() != hwnd { return; }
        let mut clip: RECT = std::mem::zeroed();
        if GetClipCursor(&mut clip) == 0 { return; }
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        if clip.left != left || clip.top != top || clip.right != left + GetSystemMetrics(SM_CXVIRTUALSCREEN) ||
            clip.bottom != top + GetSystemMetrics(SM_CYVIRTUALSCREEN) {
            if GetForegroundWindow() == hwnd && ClipCursor(std::ptr::null()) != 0 {
                crate::log::info("Aster released a cursor restriction when it returned to the foreground");
            }
        }
    }
}

pub(crate) fn focus_known_program(pid: u32) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, GetForegroundWindow};
        let origin = unsafe { GetForegroundWindow() } as isize;
        let foreground_owner = window_owner(origin as _);
        if foreground_owner != std::process::id() && foreground_owner != pid { return; }
        let Some(created) = crate::launch_curtain::live_process_creation(pid) else { return; };
        if let Some(app) = WATCHING.get() {
            let _ = app_return::bind_process(app, app_return::reserve_native(), pid, created, None);
        }
        unsafe { AllowSetForegroundWindow(pid); }
        std::thread::spawn(move || {
            for _ in 0..25 {
                let foreground = unsafe { GetForegroundWindow() };
                if window_owner(foreground) == pid || foreground as isize != origin
                    || crate::launch_curtain::live_process_creation(pid) != Some(created) { break; }
                if focus_window_of(&[pid]) { break; }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
    }
    #[cfg(not(windows))]
    let _ = pid;
}

/// A launch from Aster. Only one waits for its process at a time, so an earlier launch that
/// never showed up is dropped; games already running stay.
/// The launch got its game started: the process Aster started, if it knows it, is the one to
/// wait for, and the wait counts from now. A launch the tracker already saw running, or one a
/// newer launch replaced, stays as it is.
fn started_as(pending: &mut Option<Pending>, id: &str, requested_at: Instant, pid: Option<u32>, trackable: bool) {
    if let Some(p) = pending.as_mut().filter(|p| p.id == id && p.requested_at == requested_at) {
        p.at = Instant::now();
        p.pid = pid;
        p.trackable = trackable;
    }
}

/// A launch that couldn't start its game waits for nothing, and the launch it replaced waits again.
fn gave_up(pending: &mut Option<Pending>, id: &str, requested_at: Instant, earlier: Option<Pending>) {
    if pending.as_ref().is_some_and(|p| p.id == id && p.requested_at == requested_at) {
        *pending = earlier;
    }
}

fn launched(running: &mut Vec<Running>, id: &str, at: i64) {
    running.retain(|r| r.detected);
    if !running.iter().any(|r| r.id == id) {
        running.push(Running { id: id.to_string(), started_at: at, detected: false });
    }
}

/// A game's process appeared. A launch from Aster keeps the time it was started.
fn detected(running: &mut Vec<Running>, id: &str, at: i64) {
    match running.iter_mut().find(|r| r.id == id) {
        Some(r) => r.detected = true,
        None => running.push(Running { id: id.to_string(), started_at: at, detected: true }),
    }
}

/// How long a game gets to quit by itself, saving as it goes, before it's terminated.
const CLOSE_GRACE: Duration = Duration::from_secs(5);

/// How long a terminated game may take to disappear: a big one takes a moment to let go of
/// its memory.
const KILL_WAIT: Duration = Duration::from_secs(3);

/// Filled by [`close`] once a game is gone, so its session ends without the usual grace.
static CLOSED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Closes a running game: asks its windows to close, as Alt+F4 would, then terminates
/// whatever is left. Anti-cheat can refuse the second step, and a game stuck inside Windows
/// can outlive it; that's when this returns an error.
pub fn close(app: &AppHandle, id: &str) -> Result<(), String> {
    close_session(app, id, false)
}

/// Close every active game the tracker can identify, including games started elsewhere.
pub(crate) fn close_recognized_games_for_exit(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let detected: HashSet<_> = state.running.lock().unwrap_or_else(|e| e.into_inner()).iter()
        .filter(|game| game.detected).map(|game| game.id.clone()).collect();
    let games: Vec<_> = {
        let cache = state.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.library.iter().filter(|game| detected.contains(&game.id) && !game.is_app())
            .map(|game| game.id.clone()).collect()
    };
    let mut failure = None;
    for id in games {
        if let Err(error) = close_session(app, &id, true) { failure.get_or_insert(error); }
    }
    failure.map_or(Ok(()), Err)
}

fn close_session(app: &AppHandle, id: &str, tracked_only: bool) -> Result<(), String> {
    #[cfg(windows)]
    if !tracked_only {
        let failed = FAILED_EMULATORS.lock().unwrap_or_else(|e| e.into_inner()).get(id).copied();
        if let Some(failed) = failed { return close_failed_emulator(app, id, failed); }
        let pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        if pending.as_ref().is_some_and(|p| p.id == id && p.checking_emulator_dialog()) {
            return Err(EMULATOR_START_PENDING.into());
        }
    }
    let state = app.state::<AppState>();
    let Some(running) = state.running.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|r| r.id == id).cloned() else { return Ok(()) };
    if tracked_only && !running.detected { return Ok(()); }
    let targets = targets(app);
    let target = targets.iter().find(|t| t.id == running.id);
    let name = state.cache.lock().unwrap_or_else(|e| e.into_inner()).library.iter().find(|g| g.id == running.id).map(|g| g.name.clone()).unwrap_or_default();
    let launch_request = PENDING.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .filter(|request| request.id == id).cloned();
    #[cfg(windows)]
    let exact: Option<Vec<crate::audio_devices::GameProcess>> = (!target.is_some_and(|t| t.window)).then(|| {
        let process = GAME_CLOSE_PROCESSES.lock().unwrap_or_else(|e| e.into_inner()).get(id).copied()
            .filter(|process| launch_request.as_ref().is_none_or(|launch| process.requested_at == Some(launch.requested_at)));
        if process.is_some() || running.detected { return process.map(|process| process.identity).into_iter().collect(); }
        let child = launch_request.as_ref().and_then(|request| request.spawned_process);
        child.into_iter().filter(|process| {
            crate::launch_curtain::Process::waitable(process.pid).is_some_and(|handle| handle.matches(*process)
                && handle.image().is_some_and(|path| !crate::launch_curtain::auxiliary(file_name(&path))))
        }).collect()
    });
    // No single process could be told apart (the game's window was never confirmed, say): the
    // processes the tracker follows for this game are closed as before, so «Close game» still
    // works. Only a game with no followed process at all is left to its own menu, where the
    // old fallback went by executable name and could end a namesake.
    #[cfg(windows)]
    let exact = match exact {
        Some(processes) if processes.is_empty() && running.detected && known_pids(id).is_some_and(|pids| !pids.is_empty()) => {
            crate::log::info(&format!("close {}: no single process identified, closing the followed ones", running.id));
            None
        }
        other => other,
    };
    #[cfg(windows)]
    if running.detected && exact.as_ref().is_some_and(Vec::is_empty) {
        return Err("Aster could not identify the running game. Close it from its own menu and try again.".into());
    }
    let known = if target.is_some_and(|t| t.window) { None } else { known_pids(id) };
    #[cfg(windows)]
    let known = exact.as_ref().map(|processes| processes.iter().map(|process| process.pid).collect()).or(known);
    if tracked_only && known.is_none() {
        return Err("Aster could not identify the running game. Close it from its own menu and try again.".into());
    }
    let mut sys = System::new();
    let alive = |sys: &mut System| {
        #[cfg(windows)]
        if let Some(processes) = exact.as_ref() {
            return processes.iter().filter(|process| {
                crate::launch_curtain::live_process_creation(process.pid) == Some(process.created)
            }).map(|process| process.pid).collect();
        }
        let mut pids: Vec<u32> = match &known {
            Some(known) => {
                refresh(sys);
                known.iter().copied().filter(|&pid| sys.process(sysinfo::Pid::from_u32(pid)).is_some()).collect()
            }
            None => target.map(|t| processes_of(sys, t)).unwrap_or_default(),
        };

        #[cfg(windows)]
        pids.retain(|&pid| exe_of(pid).is_some_and(|exe| !crate::launch_curtain::auxiliary(file_name(&exe)))
            && (!tracked_only || window_game_id(pid).as_deref() == Some(id)));
        pids
    };
    let found = alive(&mut sys);
    if found.is_empty() {
        // Still starting (Steam updating, a login): nothing to close yet, so stop waiting for it.
        if !running.detected {
            let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            let current = pending.as_ref().filter(|request| request.id == id).map(|request| request.requested_at);
            if current == launch_request.as_ref().map(|request| request.requested_at) {
                #[cfg(windows)]
                crate::launch_curtain::cancel(id);
                if current.is_some() { *pending = None; }
                state.running.lock().unwrap_or_else(|e| e.into_inner()).retain(|r| r.id != id);
                drop(pending);
                #[cfg(windows)]
                if let Some(requested_at) = current { crate::dualsense_xbox::end(id, requested_at); }
            }
        }
        #[cfg(windows)]
        if let Some(tracker) = TRACKER_THREAD.get() { tracker.unpark(); }
        return Ok(());
    }
    crate::log::info(&format!("close {}: {} processes", running.id, found.len()));

    #[cfg(windows)]
    let dolphin = {
        refresh(&mut sys);
        DolphinClose::for_game(&state, id, &found, known.as_ref(), &sys)
    };
    #[cfg(windows)]
    let dolphin = if let Some(mut pending) = dolphin {
        // A second close must leave the existing dialog and its current selection alone.
        if pending.confirmation_visible(false) { return Err(DOLPHIN_CLOSE_PENDING.into()); }
        let belongs = exact.as_ref().is_none_or(|processes| processes.iter()
            .any(|process| process.pid == pending.pid && process.created == pending.birth));
        if !belongs || !pending.same_process() || window_owner(pending.renderer) != pending.pid {
            return Err(DOLPHIN_CLOSE_PENDING.into());
        }
        pending.posted = post_close(pending.renderer);
        Some(pending)
    } else {
        if let Some(processes) = exact.as_ref() {
            for &process in processes { ask_session_process_to_close(process); }
        } else {
            ask_to_close(&found);
        }
        None
    };
    #[cfg(not(windows))]
    ask_to_close(&found);
    #[cfg(windows)]
    let poll = if dolphin.is_some() { Duration::from_millis(125) } else { Duration::from_millis(250) };
    #[cfg(not(windows))]
    let poll = Duration::from_millis(250);
    let deadline = Instant::now() + CLOSE_GRACE;
    // An app that keeps running in the tray once its window is closed is closed as far as the
    // player can tell; it isn't ended.
    if target.is_some_and(|t| t.window) {
        while has_window(&alive(&mut sys)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(250));
        }
        if !has_window(&alive(&mut sys)) {
            mark_closed(running.id);
            return Ok(());
        }
    }
    let mut left = found;

    while !left.is_empty() && Instant::now() < deadline {
        #[cfg(windows)]
        if dolphin.as_ref().is_some_and(|pending| pending.posted && pending.confirmation_visible(true)) {
            return Err(DOLPHIN_CLOSE_PENDING.into());
        }
        std::thread::sleep(poll);
        left = alive(&mut sys);
    }
    #[cfg(windows)]
    if let Some(pending) = dolphin.as_ref() {
        left = alive(&mut sys);
        if !left.is_empty() && (!pending.same_process()
            || pending.posted && pending.confirmation_visible(true))
        {
            return Err(DOLPHIN_CLOSE_PENDING.into());
        }
    }
    if !left.is_empty() {
        for &pid in &left {
            #[cfg(windows)]
            if let Some(processes) = exact.as_ref() {
                if let Some(&process) = processes.iter().find(|process| process.pid == pid) {
                    if let Err(e) = crate::launch_curtain::terminate_session_process(process) {
                        crate::log::warn(&format!("close {}: couldn't end process {pid}: {e}", running.id));
                    }
                }
                continue;
            }
            #[cfg(windows)]
            if tracked_only && window_game_id(pid).as_deref() != Some(id) { continue; }
            if let Err(e) = terminate(&sys, pid) {
                crate::log::warn(&format!("close {}: couldn't end process {pid}: {e}", running.id));
            }
        }
        let deadline = Instant::now() + KILL_WAIT;
        loop {
            std::thread::sleep(Duration::from_millis(250));
            left = alive(&mut sys);
            if left.is_empty() || Instant::now() >= deadline {
                break;
            }
        }
    }
    if !left.is_empty() {
        crate::log::warn(&format!("close {}: {} processes refused to quit", running.id, left.len()));
        let name = if name.is_empty() { "the game" } else { name.as_str() };
        return Err(format!("Windows didn't let Aster close {name}. Quit it from the game's own menu."));
    }
    let pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let newer = pending.as_ref().is_some_and(|request| request.id == id
        && launch_request.as_ref().is_none_or(|original| original.requested_at != request.requested_at));
    if !newer { mark_closed(running.id); }
    Ok(())
}

fn mark_closed(id: String) {
    CLOSED.lock().unwrap_or_else(|e| e.into_inner()).push(id);
    #[cfg(windows)]
    if let Some(tracker) = TRACKER_THREAD.get() { tracker.unpark(); }
}

/// Brings a running game's window to the front. False when it has no window at all,
/// which happens when a game hangs or keeps running in the background after "closing".
pub fn switch_to(app: &AppHandle, id: &str) -> bool {
    #[cfg(windows)]
    crate::game_resources::release();
    let Some(running) = app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|r| r.id == id).cloned() else { return false };
    // A launcher's property sheet can be ready before the game has a process.
    // Resume exactly the launch watcher's validated window, never a Steam client
    // or a process inferred from the game's folder while detection is pending.
    #[cfg(windows)]
    if let Some(dialog) = crate::launch_curtain::configuration_for_game(id) {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        if !crate::app_controller::input_desktop_matches() { return false; }
        let front = unsafe { GetForegroundWindow() };
        if front != dialog {
            if window_owner(front) != std::process::id()
                || crate::launch_curtain::configuration_for_game(id) != Some(dialog)
                || unsafe { GetForegroundWindow() } != front { return false; }
            focus_window_firmly(dialog);
        }
        // Activation is asynchronous. A modal change or Alt+Tab must not trigger
        // another focus request, a different target, or a second launch.
        let until = Instant::now() + Duration::from_millis(240);
        loop {
            let current = unsafe { GetForegroundWindow() };
            if current == dialog {
                return crate::launch_curtain::configuration_for_game(id) == Some(dialog)
                    && crate::app_controller::input_desktop_matches() && unsafe { GetForegroundWindow() } == dialog;
            }
            if (current != front && !current.is_null()) || Instant::now() >= until { return false; }
            std::thread::sleep(Duration::from_millis(12));
        }
    }
    let pids = if let Some(pids) = known_pids(id) {
        pids.into_iter().collect::<Vec<_>>()
    } else {
        // Still starting through the shell: what matches it may be another game's.
        if !running.detected { return false; }
        let targets = targets(app);
        let Some(target) = targets.iter().find(|t| t.id == id) else { return false };
        processes_of(&mut System::new(), target)
    };
    #[cfg(windows)]
    if let Some(program) = crate::find_game(&app.state::<AppState>(), id).filter(|game| game.is_app() && game.site.is_none()) {
        app_return::begin(app, &program, None, None, None);
        // Going back to an open app swipes in like opening it (window_swipe.rs).
        crate::window_swipe::expect(app);
        if focus_window_of(&pids) {
            app_return::observe(app, None);
            return true;
        }
        crate::window_swipe::cancel(app);
        // A window closed to the tray can still have a tracked process during the
        // grace period. Use the app's launch entry to ask its existing instance to reopen.
        if main_windows(&pids).is_empty() { return launch(app, &program, None, None).is_ok(); }
        return false;
    }
    #[cfg(windows)]
    if let Some(dialog) = main_windows(&pids).into_iter().find_map(crate::game_dialog::from_owner) {
        focus_window_firmly(dialog.handle());
        return dialog.is_current();
    }
    #[cfg(windows)]
    if let Some(result) = app.get_window("main").and_then(|window| window.hwnd().ok())
        .and_then(|main| crate::launch_curtain::resume_game_window(id, main.0 as _, &pids)) {
        return result;
    }
    #[cfg(windows)]
    if main_windows(&pids).is_empty() {
        // Andrea, 15 Dec: Resume did nothing for a Store game. Its window belongs to ApplicationFrameHost, so the
        // game's own processes have none to bring forward.
        let frame = hosted_frame(&pids);
        if let Some(frame) = frame {
            let accepted = focus_window_firmly(frame);
            let until = Instant::now() + Duration::from_millis(400);
            while Instant::now() < until {
                if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } == frame {
                    crate::log::info(&format!("resume {id}: the Store game's window is in front"));
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            crate::log::info(&format!("resume {id}: the Store game's window did not come forward (accepted={accepted}), asking Windows to activate it"));
        }
        // A minimised Store game is detached from its frame: Windows reopens it as its Start tile does.
        let Some(game) = crate::find_game(&app.state::<AppState>(), id) else { return false; };
        let Launch::Uri { uri } = &game.launch else { return false; };
        let Some(aumid) = package_aumid(uri).filter(|_| pids.iter().any(|&pid| store_process(pid))) else { return false; };
        let front = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } as isize;
        return match activate_package(aumid, front, None) {
            Ok(_) => true,
            Err(error) => { crate::log::warn(&format!("resume {id}: {error}")); false }
        };
    }
    focus_window_of(&pids)
}

/// A Store (UWP) process. An ordinary game installed as a package is not one: activating it again could start it twice.
#[cfg(windows)]
fn store_process(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{IsImmersiveProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() { return false; }
        let store = IsImmersiveProcess(process) != 0;
        CloseHandle(process);
        store
    }
}

/// The frame window of a Store (UWP) game or app whose own process is one of these.
#[cfg(windows)]
fn hosted_frame(pids: &[u32]) -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, IsWindowVisible};
    struct Search<'a> { pids: &'a [u32], found: Option<HWND> }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        let search = &mut *(param as *mut Search<'_>);
        let mut class = [0u16; 48];
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        if IsWindowVisible(hwnd) == 0 || !class[..len].iter().copied().eq("ApplicationFrameWindow".encode_utf16()) { return 1; }
        if hosted_by(hwnd, window_owner(hwnd)).is_some_and(|pid| search.pids.contains(&pid)) {
            search.found = Some(hwnd);
            return 0;
        }
        1
    }
    let mut search = Search { pids, found: None };
    let front = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    if !front.is_null() && unsafe { visit(front, &mut search as *mut Search as LPARAM) } == 0 { return search.found; }
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
    search.found
}

/// Asks Windows to bring a running Store game forward, without holding up the launch window.
#[cfg(windows)]
pub(crate) fn activate_running_package(aumid: String, owner: isize, ticket: u64, pid: u32, birth: u64) {
    std::thread::spawn(move || {
        let ticket = Some(PackageRequest::Game(ticket));
        if superseded(ticket) || crate::launch_curtain::live_process_creation(pid) != Some(birth) { return; }
        let result = activate_package(&aumid, owner, ticket);
        if superseded(ticket) { return; }
        match result {
            Ok(_) => crate::log::info("launch: Windows was asked to bring the running Store game forward"),
            Err(error) => crate::log::warn(&format!("launch: the running Store game could not be brought forward: {error}")),
        }
    });
}

#[cfg(windows)]
fn window_title(hwnd: windows_sys::Win32::Foundation::HWND) -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    let mut buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize]).trim().to_string()
}

/// Steam's windows besides its main one, like the dialog a steam:// link opens.
/// Steam titles its main window "Steam" in every language.
#[cfg(windows)]
pub fn steam_dialogs(sys: &mut System) -> Vec<isize> {
    refresh(sys);
    let pids: Vec<u32> = sys
        .processes()
        .iter()
        .filter(|(_, p)| p.name().to_string_lossy().eq_ignore_ascii_case("steamwebhelper.exe"))
        .map(|(pid, _)| pid.as_u32())
        .collect();
    main_windows(&pids).into_iter().filter(|w| { let title = window_title(*w); !title.is_empty() && title != "Steam" }).map(|w| w as isize).collect()
}

#[cfg(not(windows))]
pub fn steam_dialogs(_sys: &mut System) -> Vec<isize> {
    Vec::new()
}

/// The game's processes as of now, leaving out Aster itself.
fn processes_of(sys: &mut System, target: &Target) -> Vec<u32> {
    refresh(sys);
    sys.processes()
        .iter()
        .filter(|(pid, p)| pid.as_u32() != std::process::id() && matches(target, p))
        .map(|(pid, _)| pid.as_u32())
        .collect()
}

/// Visible top-level windows of these processes, leaving out popups owned by another window.
#[cfg(windows)]
pub(crate) fn main_windows(pids: &[u32]) -> Vec<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindow, GetWindowThreadProcessId, IsWindowVisible, GW_OWNER};

    struct Search<'a> {
        pids: &'a [u32],
        found: Vec<HWND>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> i32 {
        let search = &mut *(lparam as *mut Search);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if search.pids.contains(&pid) && IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER).is_null() {
            search.found.push(hwnd);
        }
        1
    }

    let mut search = Search { pids, found: Vec::new() };
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
    search.found
}

#[cfg(windows)]
fn focus_window_of(pids: &[u32]) -> bool {
    let Some(&hwnd) = main_windows(pids).first() else { return false };
    focus_window(hwnd)
}

#[tauri::command]
pub(crate) async fn focus_battlenet_launch_client(app: AppHandle, id: String) -> Result<bool, String> {
    let game = crate::find_game(&app.state::<AppState>(), &id).filter(|game| game.source == "battlenet" && game.installed)
        .ok_or("Game not found")?;
    let Launch::Exe { path, .. } = game.launch else { return Ok(false); };
    #[cfg(windows)]
    {
        let matches = tauri::async_runtime::spawn_blocking(move || {
            let expected = Path::new(&path);
            if !expected.is_absolute() || !expected.file_name().and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("Battle.net.exe")) { return Vec::new(); }
            let expected = normalize_path(&expected.to_string_lossy());
            let mut system = System::new();
            system.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true,
                sysinfo::ProcessRefreshKind::nothing().with_exe(sysinfo::UpdateKind::Always));
            system.processes().values().filter_map(|process| {
                if normalize_path(&process.exe()?.to_string_lossy()) != expected { return None; }
                let pid = process.pid().as_u32();
                Some((pid, crate::launch_curtain::live_process_creation(pid)?))
            }).collect::<Vec<_>>()
        }).await.map_err(|error| error.to_string())?;
        let main = app.get_window("main").and_then(|window| window.hwnd().ok()).map(|window| window.0 as isize);
        let (send, receive) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
            if main != Some(unsafe { GetForegroundWindow() } as isize) || crate::launch_curtain::covering_main() {
                let _ = send.send(false);
                return;
            }
            let pids: Vec<_> = matches.into_iter().filter_map(|(pid, birth)|
                (crate::launch_curtain::live_process_creation(pid) == Some(birth)).then_some(pid)).collect();
            let _ = send.send(focus_window_of(&pids));
        }).map_err(|error| error.to_string())?;
        return receive.await.map_err(|error| error.to_string());
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(false)
    }
}

#[cfg(windows)]
pub(crate) fn focus_window(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsHungAppWindow, IsIconic, SetForegroundWindow, ShowWindowAsync, SW_RESTORE};
    unsafe {
        if hwnd.is_null() || IsHungAppWindow(hwnd) != 0 { return false; }
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd) != 0
    }
}

/// Andrea, 14 Dec: the window manager answered «Window unavailable» for every window (log: `dashboard
/// action=focus … accepted=false elapsed_ms=0`): Windows had refused Aster's plain request to bring the window
/// forward, which it does whenever it does not count Aster as the program the person is using. The person has
/// just chosen that window with the pad, so the request is made again the two ways Windows honours: first tied
/// to the window that is in front, then after a key press nobody sees (the unassigned key 0xE8), which makes
/// Aster the last program to have received input.
#[cfg(windows)]
pub(crate) fn focus_window_firmly(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP};
    use windows_sys::Win32::UI::WindowsAndMessaging::{BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow};
    if focus_window(hwnd) { return true; }
    unsafe {
        if hwnd.is_null() { return false; }
        let front = GetForegroundWindow();
        let mut front_pid = 0;
        let front_thread = if front.is_null() { 0 } else { GetWindowThreadProcessId(front, &mut front_pid) };
        let current = GetCurrentThreadId();
        let mut taken = false;
        if front_thread != 0 && front_thread != current && AttachThreadInput(current, front_thread, 1) != 0 {
            BringWindowToTop(hwnd);
            taken = SetForegroundWindow(hwnd) != 0;
            AttachThreadInput(current, front_thread, 0);
        }
        let attached = taken;
        if !taken {
            let key = |flags| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0xE8, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } };
            let taps = [key(0), key(KEYEVENTF_KEYUP)];
            SendInput(taps.len() as u32, taps.as_ptr(), std::mem::size_of::<INPUT>() as i32);
            taken = SetForegroundWindow(hwnd) != 0;
        }
        crate::log::info(&format!("focus: the plain request was refused (front window of process {front_pid}); second request {} ({})",
            if taken { "accepted" } else { "refused" }, if attached { "with the front window" } else { "after a silent key" }));
        taken
    }
}

/// What Alt+F4 sends. Games save and quit on it, or ask to confirm; it needs no rights over
/// the process, so it reaches games whose anti-cheat blocks terminating them. Windows keeps it
/// from the windows of a game running as administrator, which then gets terminated.
#[cfg(windows)]
fn ask_to_close(pids: &[u32]) {
    for hwnd in main_windows(pids) { post_close(hwnd); }
}

#[cfg(windows)]
fn ask_session_process_to_close(process: crate::audio_devices::GameProcess) {
    let Some(handle) = crate::launch_curtain::Process::waitable(process.pid) else { return; };
    if !handle.matches(process) { return; }
    for window in main_windows(&[process.pid]) {
        if window_owner(window) == process.pid && handle.matches(process) { post_close(window); }
    }
}

#[cfg(windows)]
fn post_close(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    let sent = unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } != 0;
    if !sent {
        crate::log::info(&format!("close: a window didn't take the request (error {})", unsafe { GetLastError() }));
    }
    sent
}

#[cfg(windows)]
fn is_emulator_dialog(hwnd: windows_sys::Win32::Foundation::HWND, process: crate::audio_devices::GameProcess) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    if hwnd.is_null() || window_owner(hwnd) != process.pid { return false; }
    let mut class = [0u16; 32];
    let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    len > 0 && class[..len as usize].iter().copied().eq("#32770".encode_utf16())
        && crate::launch_curtain::live_process_creation(process.pid) == Some(process.created)
}

#[cfg(windows)]
fn child_identity(child: &std::process::Child) -> Option<crate::audio_devices::GameProcess> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
    let (mut birth, mut exit, mut kernel, mut user) = unsafe { std::mem::zeroed::<(FILETIME, FILETIME, FILETIME, FILETIME)>() };
    if unsafe { GetProcessTimes(child.as_raw_handle(), &mut birth, &mut exit, &mut kernel, &mut user) } == 0 { return None; }
    let created = (u64::from(birth.dwHighDateTime) << 32) | u64::from(birth.dwLowDateTime);
    Some(crate::audio_devices::GameProcess { pid: child.id(), created })
}

#[cfg(windows)]
fn watch_emulator_dialog(app: AppHandle, id: String, requested: Instant, process: crate::audio_devices::GameProcess, return_focus: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let front = unsafe { GetForegroundWindow() };
            let dialog = is_emulator_dialog(front, process);
            let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            let Some(launch) = pending.as_mut().filter(|launch| launch.id == id && launch.requested_at == requested) else { break };
            if dialog {
                let failed = FailedEmulator { process, dialog: front as isize };
                FAILED_EMULATORS.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), failed);
                *pending = None;
                crate::launch_curtain::cancel(&id);
                app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()).retain(|game| game.id != id);
                let _ = app.emit("emulator-startup-failed", &id);
                drop(pending);
                if return_focus && unsafe { GetForegroundWindow() } == front && is_emulator_dialog(front, process) { to_front(&app); }
                if crate::launch_curtain::wait_for_game_exit(process.pid, process.created)
                    || crate::launch_curtain::live_process_creation(process.pid) != Some(process.created)
                {
                    clear_failed_emulator(&app, &id, failed);
                }
                return;
            }
            if Instant::now() >= deadline || crate::launch_curtain::live_process_creation(process.pid) != Some(process.created) {
                launch.checking_emulator_dialog = false;
                if let Some(tracker) = TRACKER_THREAD.get() { tracker.unpark(); }
                break;
            }
            drop(pending);
            std::thread::sleep(Duration::from_millis(32));
        }
    });
}

#[cfg(windows)]
fn clear_failed_emulator(app: &AppHandle, id: &str, expected: FailedEmulator) {
    let mut failed = FAILED_EMULATORS.lock().unwrap_or_else(|e| e.into_inner());
    if failed.get(id) == Some(&expected) {
        failed.remove(id);
        let _ = app.emit("emulator-startup-released", id);
    }
}

#[cfg(windows)]
fn close_failed_emulator(app: &AppHandle, id: &str, entry: FailedEmulator) -> Result<(), String> {
    use windows_sys::Win32::Foundation::HWND;
    let process = entry.process;
    let still_running = || crate::launch_curtain::live_process_creation(process.pid) == Some(process.created);
    let deadline = Instant::now() + CLOSE_GRACE;
    let dialog = entry.dialog as HWND;
    if is_emulator_dialog(dialog, process) { post_close(dialog); }
    while still_running() && is_emulator_dialog(dialog, process) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if still_running() && Instant::now() < deadline {
        for hwnd in main_windows(&[process.pid]) {
            if still_running() && window_owner(hwnd) == process.pid { post_close(hwnd); }
        }
    }
    while still_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if still_running() { return Err("The emulator is still open. Close it and try again.".into()); }
    clear_failed_emulator(app, id, entry);
    Ok(())
}
#[cfg(windows)]
const DOLPHIN_CLOSE_PENDING: &str = "Continue closing the game in Dolphin.";

#[cfg(windows)]
struct DolphinClose {
    pid: u32,
    birth: u64,
    renderer: windows_sys::Win32::Foundation::HWND,
    before: Vec<windows_sys::Win32::Foundation::HWND>,
    posted: bool,
}

#[cfg(windows)]
impl DolphinClose {
    fn for_game(state: &AppState, id: &str, found: &[u32], known: Option<&HashSet<u32>>, sys: &System) -> Option<Self> {
        let &[pid] = found else { return None };
        let custom_id = id.strip_prefix("custom:").filter(|id| id.starts_with("emu-"))?;
        if !known.is_some_and(|pids| pids.contains(&pid))
            || sys.process(sysinfo::Pid::from_u32(pid))?.parent()?.as_u32() != std::process::id()
        {
            return None;
        }
        let path = {
            let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
            let game = user.custom.iter().find(|game| game.id == custom_id && game.rom_path.is_some())?;
            if !matches!(crate::emulators::game_emulation_platform(game, &user.settings), Some("gc" | "wii")) {
                return None;
            }
            game.path.clone()
        };
        let managed = crate::emulator_portable::directory().join("dolphin").join("Dolphin.exe").canonicalize().ok()?;
        let configured = Path::new(&path).canonicalize().ok()?;
        let actual = PathBuf::from(exe_of(pid)?).canonicalize().ok()?;
        if normalize_path(configured.to_str()?) != normalize_path(managed.to_str()?)
            || normalize_path(actual.to_str()?) != normalize_path(managed.to_str()?)
        {
            return None;
        }
        let birth = crate::launch_curtain::live_process_creation(pid)?;
        if !current_game_audio_process(id, crate::audio_devices::GameProcess { pid, created: birth }) {
            return None;
        }
        let before = main_windows(&[pid]);
        let mut renderers = before.iter().copied().filter(|&hwnd| {
            let title = window_title(hwnd);
            title.starts_with("Dolphin ") && title.contains(" | ") && dolphin_window_bounds(hwnd).is_some()
        });
        let renderer = renderers.next()?;
        if renderers.next().is_some() { return None; }
        Some(Self { pid, birth, renderer, before, posted: false })
    }

    fn same_process(&self) -> bool {
        crate::launch_curtain::live_process_creation(self.pid) == Some(self.birth)
    }

    fn confirmation_visible(&self, fresh: bool) -> bool {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
        if !self.same_process() || window_owner(self.renderer) != self.pid { return false; }
        let Some(renderer) = dolphin_window_bounds(self.renderer) else { return false };
        let candidates = if fresh { main_windows(&[self.pid]) } else { self.before.clone() };
        let mut matching = candidates.into_iter().filter(|&candidate| {
            candidate != self.renderer && (!fresh || !self.before.contains(&candidate))
                && window_owner(candidate) == self.pid
                && unsafe { IsWindowEnabled(candidate) } != 0
                && !window_title(candidate).trim().is_empty()
                && dolphin_window_bounds(candidate).is_some_and(|bounds| dolphin_prompt_inside(&renderer, &bounds))
        });
        matching.next().is_some() && matching.next().is_none() && self.same_process()
    }
}

#[cfg(windows)]
fn dolphin_window_bounds(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<windows_sys::Win32::Foundation::RECT> {
    use windows_sys::Win32::{
        Foundation::RECT,
        Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
        UI::WindowsAndMessaging::{GetClassNameW, GetWindowRect, IsIconic, IsWindowVisible},
    };
    let mut name = [0u16; 32];
    let mut bounds = RECT::default();
    let mut cloaked = 0u32;
    unsafe {
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 { return None; }
        let count = GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32).max(0) as usize;
        if String::from_utf16_lossy(&name[..count]) != "Qt683QWindowIcon" { return None; }
        if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(), 4) < 0
            || cloaked != 0 || GetWindowRect(hwnd, &mut bounds) == 0
        { return None; }
    }
    Some(bounds)
}

#[cfg(windows)]
fn dolphin_prompt_inside(renderer: &windows_sys::Win32::Foundation::RECT, prompt: &windows_sys::Win32::Foundation::RECT) -> bool {
    prompt.left >= renderer.left && prompt.top >= renderer.top
        && prompt.right <= renderer.right && prompt.bottom <= renderer.bottom
        && prompt.left < prompt.right && prompt.top < prompt.bottom
        && (prompt.left > renderer.left || prompt.right < renderer.right)
        && (prompt.top > renderer.top || prompt.bottom < renderer.bottom)
}

/// Ends a process, as Task Manager does. Not sysinfo's kill: that runs taskkill, which asks for
/// more than the right to terminate and so is refused for a game running as administrator,
/// while the right to terminate alone is granted for the player's own processes, elevated too.
#[cfg(windows)]
pub(crate) fn terminate(_sys: &System, pid: u32) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if process.is_null() {
            return Err(format!("no access (error {})", GetLastError()));
        }
        let ended = TerminateProcess(process, 1) != 0;
        let error = GetLastError();
        CloseHandle(process);
        if ended {
            Ok(())
        } else {
            Err(format!("error {error}"))
        }
    }
}

#[cfg(not(windows))]
fn terminate(sys: &System, pid: u32) -> Result<(), String> {
    match sys.process(sysinfo::Pid::from_u32(pid)) {
        Some(p) if p.kill() => Ok(()),
        Some(_) => Err("refused".into()),
        None => Ok(()),
    }
}

#[cfg(not(windows))]
fn focus_window_of(_pids: &[u32]) -> bool {
    false
}

/// Whether any of these processes shows a window of its own.
#[cfg(windows)]
fn has_window(pids: &[u32]) -> bool {
    !pids.is_empty() && !main_windows(pids).is_empty()
}

#[cfg(not(windows))]
fn has_window(pids: &[u32]) -> bool {
    !pids.is_empty()
}

#[cfg(not(windows))]
fn ask_to_close(_pids: &[u32]) {}

// A setup may start before its first HWND exists and replace a wizard with
// the actual game in the same process. Stop probing once the session starts.
#[cfg(any(windows, test))]
fn defer_desktop_candidate(launching: bool, suspect: bool, started: bool, ready: impl FnOnce() -> bool) -> bool {
    if started { return suspect; }
    (launching || suspect) && !ready()
}

#[cfg(windows)]
fn has_desktop_game_root(pid: u32) -> bool {
    use windows_sys::Win32::UI::{Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*};
    main_windows(&[pid]).into_iter().any(|hwnd| unsafe {
        let mut class = [0u16; 48];
        let count = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        count > 0 && !class[..count as usize].iter().copied().eq("#32770".encode_utf16())
            && IsWindowEnabled(hwnd) != 0
            && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize == 0
            && !crate::launch_curtain::interactive_window(hwnd)
            && !crate::launch_curtain::configuration_navigation_window(hwnd)
    })
}

/// One background thread watches every library game for the life of the app.
pub fn spawn_tracker(app: AppHandle) {
    std::thread::spawn(move || {
        let mut sys = System::new();
        let mut sessions: HashMap<String, Session> = HashMap::new();
        #[cfg(windows)]
        let mut protected_apps = HashSet::<String>::new();
        let mut claims: HashMap<u32, Claim> = HashMap::new();
        #[cfg(windows)]
        let mut setups = HashMap::<u32, (String, u64)>::new();
        #[cfg(windows)]
        let mut retired: HashMap<String, HashMap<u32, u64>> = HashMap::new();
        #[cfg(windows)]
        let mut observed_renderers = HashMap::<String, crate::audio_devices::GameProcess>::new();
        #[cfg(windows)]
        let _ = TRACKER_THREAD.set(std::thread::current());
        #[cfg(windows)]
        let mut next_poll = Instant::now() + POLL;
        loop {
            #[cfg(windows)]
            let periodic = {
                std::thread::park_timeout(next_poll.saturating_duration_since(Instant::now()));
                let now = Instant::now();
                let elapsed = now >= next_poll;
                if elapsed { next_poll = now + POLL; }
                elapsed
            };
            #[cfg(not(windows))]
            let periodic = {
                std::thread::sleep(POLL);
                true
            };
            let targets = targets(&app);
            refresh(&mut sys);
            check_front(&app);

            let pending = PENDING.lock().unwrap_or_else(|e| e.into_inner()).clone();
            #[cfg(windows)]
            setups.retain(|&pid, (_, birth)| current_game_process(&sys, pid).is_some_and(|p| p.created == *birth));
            let mut alive: HashSet<String> = HashSet::new();
            let mut app_pids: HashMap<String, Vec<u32>> = HashMap::new();
            let mut pids: HashMap<String, HashSet<u32>> = HashMap::new();
            #[cfg(windows)]
            let mut managed_game_pids = HashSet::new();
            #[cfg(windows)]
            let failed_pids: HashMap<_, _> = FAILED_EMULATORS.lock().unwrap_or_else(|e| e.into_inner()).values()
                .map(|entry| (entry.process.pid, entry.process.created)).collect();
            for (pid, p) in sys.processes() {
                let pid = pid.as_u32();
                if pid == std::process::id() {
                    continue;
                }
                #[cfg(windows)]
                if failed_pids.get(&pid).is_some_and(|&created| crate::launch_curtain::live_process_creation(pid) == Some(created)) {
                    continue;
                }
                let name = p.name().to_string_lossy().to_lowercase();
                #[cfg(windows)]
                let auxiliary = crate::launch_curtain::auxiliary(&name)
                    || (matches!(name.as_str(), "launcher.exe" | "redlauncher.exe" | "redprelauncher.exe" | "playrdr2.exe")
                        && p.exe().is_some_and(|path| crate::launch_curtain::launcher_image(&path.to_string_lossy())));
                #[cfg(not(windows))]
                let auxiliary = false;
                let owners = match claims.get(&pid).filter(|c| c.name == name && c.started_at == p.start_time()) {
                    Some(claim) => claim.owners.clone(),
                    None => {
                        claims.remove(&pid);
                        let path = p.exe().map(|file| normalize_path(&file.to_string_lossy()));
                        let matched: Vec<&Target> = targets.iter().filter(|t|
                            (!auxiliary || t.window) && matches_normalized(t, path.as_deref(), &name)
                        ).collect();
                        // The launch Aster waits for claims the process it started or, launched
                        // through the shell, the processes that match it.
                        let requested = pending.as_ref().filter(|launch| {
                            (launch.pid == Some(pid) && (!auxiliary || is_app(&app, &launch.id)))
                                || (launch.pid.is_none() && !launch.checking_emulator_dialog()
                                    && matched.iter().any(|t| t.id == launch.id))
                        });
                        let owners = owners_of(&matched, requested.map(|launch| launch.id.as_str()), path.as_deref());
                        if let Some(launch) = requested {
                            claims.insert(pid, Claim { name, started_at: p.start_time(), owners: owners.clone(),
                                #[cfg(windows)]
                                spawned_process: launch.spawned_process.map(|process| (launch.requested_at, process)),
                                #[cfg(windows)]
                                emulator_surface: launch.requires_emulator_surface.then(|| (launch.id.clone(), launch.requested_at)),
                            });
                        }
                        owners
                    }
                };
                for id in owners {
                    #[cfg(windows)]
                    if let Some(&created) = retired.get(&id).and_then(|processes| processes.get(&pid)) {
                        if recorded_process_matches(Some(created), crate::launch_curtain::live_process_creation(pid)) { continue; }
                    }
                    if pending.as_ref().is_some_and(|launch| launch.id == id && launch.checking_emulator_dialog()) {
                        continue;
                    }
                    #[cfg(windows)]
                    {
                        let launch = pending.as_ref().filter(|p| p.id == id && p.check_desktop_root);
                        let suspect = setups.get(&pid).is_some_and(|(owner, _)| owner == &id);
                        if defer_desktop_candidate(launch.is_some(), suspect, sessions.contains_key(&id), ||
                            launch.is_some_and(|p| confirmed_launch_surface(&id, p.requested_at, pid))
                                || has_desktop_game_root(pid))
                        {
                            if !suspect {
                                if let Some(process) = current_game_process(&sys, pid) {
                                    setups.insert(pid, (id, process.created));
                                }
                            }
                            continue;
                        }
                        if suspect { setups.remove(&pid); }
                    }
                    // A direct emulator can exit after reading its ROM or firmware, without
                    // ever rendering the game. Keep its process claim without starting a session.
                    #[cfg(windows)]
                    if claims.get(&pid).and_then(|claim| claim.emulator_surface.as_ref())
                        .is_some_and(|(game, requested)| game == &id && !confirmed_launch_surface(game, *requested, pid))
                    {
                        pids.entry(id).or_default().insert(pid);
                        continue;
                    }
                    if targets.iter().any(|t| t.id == id && t.window) {
                        app_pids.entry(id.clone()).or_default().push(pid);
                    } else {
                        alive.insert(id.clone());
                        #[cfg(windows)]
                        if !auxiliary && !crate::launch_curtain::watching(&id) &&
                            managed_game_frame(&id, pending.as_ref().map(|launch| launch.id.as_str()), sessions.get(&id)) {
                            managed_game_pids.insert(pid);
                        }
                    }
                    pids.entry(id).or_default().insert(pid);
                }
            }
            claims.retain(|pid, _| sys.process(sysinfo::Pid::from_u32(*pid)).is_some());
            #[cfg(windows)]
            {
                retired.retain(|_, processes| {
                    processes.retain(|&pid, _| sys.process(sysinfo::Pid::from_u32(pid)).is_some());
                    !processes.is_empty()
                });
                let window = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
                let owner = window_owner(window);
                let front_process = if exe_of(owner).is_some_and(|exe| file_name(&exe).eq_ignore_ascii_case("ApplicationFrameHost.exe")) {
                    foreground_frame_pid(window, owner).unwrap_or(owner)
                } else { owner };
                // Also remember the renderer of a game started outside Aster, where the
                // curtain did not have a chance to arm the native exit watcher.
                if let Some((id, candidates)) = pids.iter().find(|(id, candidates)| alive.contains(*id)
                    && candidates.contains(&front_process) && !crate::launch_curtain::watching(id))
                {
                    if observed_renderers.get(id).is_none_or(|renderer| renderer.pid != front_process ||
                        crate::launch_curtain::live_process_creation(front_process) != Some(renderer.created))
                    {
                        if let Some(process) = tracked_surface(&app, id, candidates, window, false) {
                            observed_renderers.insert(id.clone(), process);
                            // The launch window gave up before this game came forward: from now on it counts as
                            // confirmed, and the pad shown as an Xbox controller reaches it.
                            if let Some(requested) = sessions.get(id).and_then(|session| session.launched_at) {
                                watch_game_exit(id, requested, process.pid, process.created);
                            }
                        }
                    }
                }
                let launched = sessions.iter().filter_map(|(id, session)| session.launched_at.map(|at| (id, at)))
                    .chain(pending.as_ref().filter(|launch| !sessions.contains_key(&launch.id))
                        .map(|launch| (&launch.id, launch.requested_at)));
                for (id, requested) in launched {
                    if pending.as_ref().is_some_and(|launch| launch.id == *id && launch.requested_at != requested) { continue; }
                    if observed_game_exit(id, Some(requested)).is_none() { continue; }
                    let Some(candidates) = pids.get(id) else { continue; };
                    if let Some(process) = tracked_surface(&app, id, candidates, window, true) {
                        watch_game_exit(id, requested, process.pid, process.created);
                        continue;
                    }
                    // A broad match under the install folder can outlive the renderer. Keep
                    // these exact processes from reopening this session at the next snapshot.
                    alive.remove(id);
                    retire_game_processes(&sys, pids.remove(id).unwrap_or_default(),
                        retired.entry(id.clone()).or_default(), &mut managed_game_pids);
                }
                observed_renderers.retain(|id, renderer| {
                    if pending.as_ref().is_some_and(|launch| launch.id == *id) { return false; }
                    if sys.process(sysinfo::Pid::from_u32(renderer.pid)).is_some()
                        && crate::launch_curtain::live_process_creation(renderer.pid).is_none_or(|birth| birth == renderer.created)
                    {
                        return true;
                    }
                    if let Some(candidates) = pids.get(id) {
                        if let Some(process) = tracked_surface(&app, id, candidates, window, true) {
                            *renderer = process;
                            return true;
                        }
                    }
                    if let Some(candidates) = pids.remove(id) {
                        retire_game_processes(&sys, candidates, retired.entry(id.clone()).or_default(), &mut managed_game_pids);
                        alive.remove(id);
                    }
                    false
                });
                if !managed_game_pids.is_empty() || crate::gaming_mode::active() {
                    if managed_game_pids.contains(&front_process) {
                        crate::gaming_mode::game_borderless(window as isize, owner);
                    } else if crate::gaming_mode::active() {
                        app_return::fit_launched_app(&app, window, owner);
                    }
                }
                let audio: HashMap<String, Vec<crate::audio_devices::GameProcess>> = alive.iter().filter_map(|id| {
                    let processes: Vec<_> = pids.get(id)?.iter()
                        .filter_map(|&pid| current_game_process(&sys, pid)).collect();
                    (!processes.is_empty()).then_some((id.clone(), processes))
                }).collect();
                let closeable = audio.iter().filter_map(|(id, processes)| {
                    let target = targets.iter().find(|target| target.id == *id && !target.window)?;
                    let request = pending.as_ref().filter(|launch| launch.id == *id).map(|launch| launch.requested_at)
                        .or_else(|| sessions.get(id).and_then(|session| session.launched_at));
                    let renderer = if let Some(request) = request {
                        GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner()).get(id)
                            .filter(|watch| watch.launched_at == request && watch.surface_confirmed && watch.exited_at.is_none())
                            .map(|watch| watch.process)
                    } else {
                        observed_renderers.get(id).copied()
                    }.filter(|&process| processes.contains(&process) && close_identity(target, process, true));
                    let child = request.and_then(|request| processes.iter().copied().find(|&process| {
                        claims.get(&process.pid).is_some_and(|claim| claim.owners.first() == Some(id)
                            && claim.spawned_process == Some((request, process))) && close_identity(target, process, true)
                    }));
                    let renderer_parent = renderer.and_then(|renderer| sys.process(sysinfo::Pid::from_u32(renderer.pid))
                        .and_then(|process| process.parent()).map(|pid| pid.as_u32()));
                    let candidates = processes.iter().copied().filter(|&process| close_identity(target, process, false));
                    select_close_process(renderer, renderer_parent, child, request.is_some(), candidates)
                        .map(|identity| (id.clone(), CloseProcess { requested_at: request, identity }))
                }).collect();
                *GAME_CLOSE_PROCESSES.lock().unwrap_or_else(|e| e.into_inner()) = closeable;
                *GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|state| state.into_inner()) = audio;
            }
            alive.extend(app_pids.into_iter().filter(|(_, pids)| has_window(pids)).map(|(id, _)| id));
            // A session whose processes are gone has none, rather than whatever else runs its program.
            for id in sessions.keys() {
                pids.entry(id.clone()).or_default();
            }
            *PIDS.lock().unwrap_or_else(|e| e.into_inner()) = pids;

            for id in &alive {
                match sessions.get_mut(id) {
                    Some(s) => {
                        s.misses = 0;
                        // The game's own process is gone and something of its still runs: say what holds the session.
                        #[cfg(windows)]
                        if observed_game_exit(id, s.launched_at).is_some() {
                            let held: Vec<String> = PIDS.lock().unwrap_or_else(|e| e.into_inner()).get(id).into_iter().flatten()
                                .filter_map(|&pid| sys.process(sysinfo::Pid::from_u32(pid)).map(|p| format!("{}:{pid}", p.name().to_string_lossy())))
                                .collect();
                            crate::log::info(&format!("session {id} still open after its game process exited: {}", held.join(", ")));
                        }
                        let minutes = s.uncredited_minutes(s.since.elapsed().as_secs(), false);
                        if minutes > 0 {
                            persist_activity(&app, id, minutes, stamps_use(s));
                            s.credited_minutes += minutes;
                        }
                        if targets.iter().any(|target| target.window && target.id == *id) {
                            let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
                            if pending.as_ref().is_some_and(|pending| pending.id == *id) {
                                #[cfg(windows)]
                                protected_apps.insert(id.clone());
                                *pending = None;
                            }
                        }
                    }
                    None => {
                        let (game, launched_at, started_at) = started(&app, id);
                        let playtime_target = game.then(|| crate::playtime_sync::target(&app, id)).flatten();
                        sessions.insert(id.clone(), Session { since: Instant::now(), started_at, playtime_target,
                            misses: 0, credited_minutes: 0, game, launched_at });
                        #[cfg(windows)]
                        if let Some(launch) = pending.as_ref().filter(|launch| game
                            && launch.id == *id && Some(launch.requested_at) == launched_at)
                        {
                            // Observe the child of this launch once it belongs to a tracked session.
                            // The process handle does not confirm the renderer or return focus.
                            if let Some(process) = launch.direct_exit_process.filter(|process| {
                                claims.get(&process.pid).and_then(|claim| claim.owners.first()) == Some(id)
                                    && current_game_process(&sys, process.pid) == Some(*process)
                            }) {
                                watch_process_exit(id, launch.requested_at, process, false);
                            }
                        }
                    }
                }
            }
            let closed = std::mem::take(&mut *CLOSED.lock().unwrap_or_else(|e| e.into_inner()));
            let mut ended = Vec::new();
            for (id, s) in sessions.iter_mut().filter(|(id, _)| !alive.contains(*id)) {
                if periodic { s.misses += 1; }
                #[cfg(windows)]
                let native_exit = observed_game_exit(id, s.launched_at);
                #[cfg(not(windows))]
                let native_exit = None;
                if native_exit.is_some() || (periodic && s.misses >= polls_before_ending(s.since.elapsed())) || closed.contains(id) {
                    crate::log::info(&format!("session ending {id}: process_exit={} missed_polls={} closed_by_aster={}",
                        native_exit.is_some(), s.misses, closed.contains(id)));
                    ended.push((id.clone(), native_exit));
                }
            }
            for (id, native_exit) in ended {
                // A new launch of the same title must not be cleared by its previous process.
                let pending = native_exit.map(|_| PENDING.lock().unwrap_or_else(|e| e.into_inner()));
                if pending.as_ref().is_some_and(|guard| guard.as_ref().is_some_and(|launch| launch.id == id)) { continue; }
                if sessions.get(&id).is_some_and(|session| finish(&app, &id, session, native_exit)) {
                    sessions.remove(&id);
                }
            }
            #[cfg(windows)]
            {
                // A very short session can close between the first confirmed frame and
                // the first process scan. Clear only its own still-pending request.
                let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(waiting) = pending.as_ref().filter(|waiting| !alive.contains(&waiting.id) && !sessions.contains_key(&waiting.id)) {
                    if let Some(exit) = observed_game_exit(&waiting.id, Some(waiting.requested_at)) {
                        let session = Session { since: exit, started_at: now(), playtime_target: None, misses: 0,
                            credited_minutes: 0, game: true, launched_at: Some(waiting.requested_at) };
                        if finish(&app, &waiting.id, &session, Some(exit)) { *pending = None; }
                    }
                }
            }
            #[cfg(windows)]
            {
                // A browser merely discovered in the catalog is not an app launched by Aster.
                let pids = PIDS.lock().unwrap_or_else(|e| e.into_inner());
                protected_apps.retain(|id| sessions.contains_key(id));
                let mut protected: Vec<_> = sessions.iter().filter(|(id, s)| !s.game && (s.launched_at.is_some() || protected_apps.contains(*id)))
                    .filter_map(|(id, _)| pids.get(id)).flatten().copied().collect();
                drop(pids);
                app_return::protect_sites(&mut protected);
                crate::game_resources::protect_apps(protected);
            }
            expire_pending(&app, &sessions);
            #[cfg(windows)]
            let running = app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()).clone();
            launch_windows::close_finished(&running);
        }
    });
}

#[cfg(windows)]
fn current_game_process(sys: &System, pid: u32) -> Option<crate::audio_devices::GameProcess> {
    let started = sys.process(sysinfo::Pid::from_u32(pid))?.start_time();
    let created = crate::launch_curtain::live_process_creation(pid)?;
    let unix = (created / 10_000_000).checked_sub(11_644_473_600)?;
    (started == unix).then_some(crate::audio_devices::GameProcess { pid, created })
}

fn is_app(app: &AppHandle, id: &str) -> bool {
    app.state::<AppState>().cache.lock().unwrap_or_else(|e| e.into_inner()).library.iter().any(|g| g.id == id && g.is_app())
}


/// A game's process just appeared.
fn started(app: &AppHandle, id: &str) -> (bool, Option<Instant>, i64) {
    let state = app.state::<AppState>();
    let started_at = now();
    let launched_at = {
        let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        let started = pending.as_ref().filter(|p| p.id == id).map(|p| p.requested_at);
        if started.is_some() { *pending = None; }
        // The pre-dispatch recheck sees either our pending request or this detection.
        detected(&mut state.running.lock().unwrap_or_else(|e| e.into_inner()), id, started_at);
        started
    };
    let from_aster = launched_at.is_some();
    // Apps have lines of their own, so a "session start" without an end always means a game.
    let an_app = is_app(app, id);
    // An app is stamped as used when it opens too, so it leads the Apps shelf after a restart (Andrea, 16 Dec).
    // Andrea, 18 Dec: «se utilizzo Twitch come ultima app utilizzata, deve andare al primo posto». Chrome starting by
    // itself outside Aster stamped itself dozens of times a day and stayed ahead of YouTube and Twitch: an app
    // counts as used only when it was opened from Aster (launch_game and switch_to_game stamp it).
    persist_activity(app, id, 0, !an_app || from_aster);
    let what = if an_app { "app open" } else { "session start" };
    crate::log::info(&format!("{what} {id} (from aster: {from_aster})"));
    let _ = app.emit("game-started", id);
    if !an_app {
        crate::achievement_events::watch(app, id, started_at);
    }
    #[cfg(not(windows))]
    if !an_app && from_aster { let _ = app.emit("game-window-ready", id); }
    (!an_app, launched_at, started_at)
}

fn persist_activity(app: &AppHandle, id: &str, minutes: u64, stamp: bool) {
    if minutes == 0 && !stamp { return; }
    let state = app.state::<AppState>();
    let mut user = state.user.lock().unwrap_or_else(|e| e.into_inner());
    let meta = user.meta.entry(id.to_owned()).or_default();
    meta.tracked_minutes = meta.tracked_minutes.saturating_add(minutes);
    if stamp { meta.last_played = Some(now()); }
    state.save_user(&user);
}

/// Whether a session's activity says when it was last used: always for a game, for an app only when Aster opened it.
fn stamps_use(session: &Session) -> bool { session.game || session.launched_at.is_some() }

/// An app opened or brought back from Aster leads the Apps shelf, sites (YouTube, Twitch) included: they never
/// reach `started`, so their use was kept only in the page's memory and lost at the next library read.
pub(crate) fn mark_app_used(app: &AppHandle, id: &str) {
    if is_app(app, id) { persist_activity(app, id, 0, true); }
}

fn finish(app: &AppHandle, id: &str, session: &Session, native_exit: Option<Instant>) -> bool {
    #[cfg(windows)]
    if session.game {
        let mut watches = GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner());
        let watch = watches.get(id).filter(|watch| Some(watch.launched_at) == session.launched_at);
        if native_exit.is_some() && watch.and_then(|watch| watch.exited_at) != native_exit { return false; }
        if watch.is_some() { watches.remove(id); }
        drop(watches);
        if let Some(requested_at) = session.launched_at {
            crate::dualsense_xbox::end(id, requested_at);
            crate::launch_curtain::session_ended(id, requested_at);
        }
    }
    let state = app.state::<AppState>();
    // The game was gone for every missed poll.
    let seconds = native_exit.map_or_else(
        || session.since.elapsed().as_secs().saturating_sub(POLL.as_secs() * session.misses as u64),
        |exited| exited.saturating_duration_since(session.since).as_secs(),
    );
    let an_app = !session.game;
    // A game that didn't stay, like one refused its license at launch, hasn't been played.
    // Time in an app isn't playtime, but when it was last used orders the Apps tab.
    if seconds > 0 {
        persist_activity(app, id, session.uncredited_minutes(seconds, true), stamps_use(session));
        crate::playtime_sync::record(app, session.playtime_target.as_ref(), session.started_at, seconds);
    }
    // Saves changed during the session go to the store's cloud (GOG games Aster installed).
    if !an_app { crate::cloud_saves::after_session(app, id); }
    state.running.lock().unwrap_or_else(|e| e.into_inner()).retain(|r| r.id != id);
    #[cfg(windows)]
    if session.game { launch_windows::game_closed(id); }
    PIDS.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    #[cfg(windows)]
    GAME_CLOSE_PROCESSES.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    let what = if an_app { "app closed" } else { "session end" };
    crate::log::info(&format!("{what} {id} after {seconds}s"));
    if session.game
        && app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()).iter().all(|other| !other.detected)
    {
        crate::lossless_scaling::on_game_exited();
    }
    let _ = app.emit("game-stopped", Stopped { id: id.to_string(), seconds });
    // E92: RPCS3 makes its trophy folder on its first run; the first game after that links it.
    if !an_app { crate::achievement_links::auto_link_rpcs3(app.clone()); }
    // A game Aster started and saw end only by its processes going away leaves the desktop in
    // front: bring Aster back, as the native exit watch does for the games it can follow.
    #[cfg(windows)]
    if session.game && session.launched_at.is_some() && native_exit.is_none()
        && game_return::desktop_in_front() && !crate::guide::presented()
        && crate::app_controller::input_desktop_matches()
        && app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()).iter().all(|other| !other.detected) {
        crate::log::info(&format!("session end {id}: desktop in front, returning to Aster"));
        to_front(app);
    }
    true
}

/// Whether the window in front belongs to a game that's still running.
fn in_another_game(app: &AppHandle) -> bool {
    let ids: Vec<String> = app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|r| r.id.clone()).collect();
    if ids.is_empty() {
        return false;
    }
    let mut sys = System::new();
    refresh(&mut sys);
    front_game(&sys, &targets(app)).is_some_and(|id| ids.contains(&id))
}

/// The library game whose window is in front, if any.
#[cfg(windows)]
fn front_game(sys: &System, targets: &[Target]) -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    let process = sys.process(sysinfo::Pid::from_u32(pid))?;
    let path = process.exe().map(|file| normalize_path(&file.to_string_lossy()));
    let name = process.name().to_string_lossy().to_lowercase();
    let matched: Vec<_> = targets.iter().filter(|t| matches_normalized(t, path.as_deref(), &name)).collect();
    let pids = PIDS.lock().unwrap_or_else(|e| e.into_inner());
    let claimed = matched.iter().find(|t| !t.window && pids.get(&t.id).is_some_and(|group| group.contains(&pid)));
    owners_of(&matched, claimed.map(|t| t.id.as_str()), path.as_deref()).into_iter().next()
}

#[cfg(not(windows))]
fn front_game(_sys: &System, _targets: &[Target]) -> Option<String> {
    None
}

#[cfg(windows)]
pub(crate) mod game_return {
    use super::*;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetClassNameW, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GA_ROOTOWNER,
    };

    const DEPARTURE_WINDOW: Duration = Duration::from_millis(350);
    const EXIT_SETTLE: Duration = Duration::from_millis(180);
    static FOCUS: Mutex<Option<Request>> = Mutex::new(None);

    struct Request {
        id: String,
        launched_at: Instant,
        ticket: u64,
        window: isize,
        owner: u32,
        owner_birth: u64,
        departure: Departure,
    }

    #[derive(Clone, Copy, Eq, PartialEq)]
    enum Foreground { Game, Transition, Other }

    #[derive(Default)]
    struct Departure(Option<Instant>);

    impl Departure {
        fn follow(&mut self, foreground: Foreground, now: Instant) -> bool {
            match foreground {
                Foreground::Game => { self.0 = None; true }
                Foreground::Transition => now.saturating_duration_since(*self.0.get_or_insert(now)) <= DEPARTURE_WINDOW,
                Foreground::Other => false,
            }
        }
    }

    fn shell_transition(hwnd: HWND) -> bool {
        let shell = unsafe { GetShellWindow() };
        if hwnd.is_null() || hwnd == shell || hwnd == unsafe { GetDesktopWindow() } { return true; }
        if shell.is_null() || window_owner(hwnd) != window_owner(shell) { return false; }
        let mut class = [0u16; 32];
        let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
        ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"].iter()
            .any(|expected| class[..length].iter().copied().eq(expected.encode_utf16()))
    }

    fn foreground_for(request: &Request, hwnd: HWND) -> Foreground {
        let game = request.window as HWND;
        // A hosted game can leave its host HWND briefly in front after the game PID exits.
        if (hwnd == game || !hwnd.is_null() && unsafe { GetAncestor(hwnd, GA_ROOTOWNER) } == game)
            && window_owner(game) == request.owner
            && crate::launch_curtain::live_process_creation(request.owner) == Some(request.owner_birth) {
            Foreground::Game
        } else if shell_transition(hwnd) || launch_windows::is_session_window(&request.id, hwnd) {
            Foreground::Transition
        } else {
            Foreground::Other
        }
    }

    pub(crate) fn arm(id: &str, launched_at: Instant, ticket: u64, hwnd: HWND, owner: u32) {
        let Some(owner_birth) = crate::launch_curtain::live_process_creation(owner) else { return };
        let request = Request { id: id.into(), launched_at, ticket, window: hwnd as isize, owner, owner_birth,
            departure: Departure::default() };
        let mut focus = FOCUS.lock().unwrap_or_else(|e| e.into_inner());
        if app_return::current_ticket(ticket)
            && foreground_for(&request, unsafe { GetForegroundWindow() }) == Foreground::Game {
            *focus = Some(request);
        }
    }

    pub(super) fn foreground_changed() {
        let mut focus = FOCUS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(request) = focus.as_mut() else { return };
        if !app_return::current_ticket(request.ticket) {
            *focus = None;
            return;
        }
        // Leaving the game for a moment (the Control Center, another window) keeps the request.
        // It is honoured only when the game is in front again as it exits: `game_exited` checks.
        let front = foreground_for(request, unsafe { GetForegroundWindow() });
        let _ = request.departure.follow(front, Instant::now());
    }

    /// Whether nothing but the desktop or the taskbar is in front.
    pub(super) fn desktop_in_front() -> bool {
        shell_transition(unsafe { GetForegroundWindow() })
    }

    pub(super) fn game_exited(id: &str, launched_at: Instant) {
        let Some(app) = WATCHING.get() else { return };
        let Some(ticket) = FOCUS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
            .filter(|request| request.id == id && request.launched_at == launched_at).map(|request| request.ticket)
            else { return };
        let app = app.clone();
        let _ = std::thread::Builder::new().name("Aster game focus return".into()).spawn(move || {
            let until = Instant::now() + EXIT_SETTLE;
            loop {
                let hwnd = unsafe { GetForegroundWindow() };
                let result = {
                    let mut focus = FOCUS.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(request) = focus.as_mut().filter(|request| request.ticket == ticket) else { return };
                    let foreground = foreground_for(request, hwnd);
                    if !app_return::current_ticket(ticket) || crate::guide::presented()
                        || !crate::app_controller::input_desktop_matches()
                        || !request.departure.follow(foreground, Instant::now()) {
                        *focus = None;
                        return;
                    }
                    if foreground == Foreground::Game && Instant::now() >= until {
                        *focus = None;
                        return;
                    }
                    if foreground == Foreground::Transition {
                        *focus = None;
                    }
                    foreground
                };
                if result == Foreground::Transition {
                    if app_return::current_ticket(ticket) && !crate::guide::presented()
                        && crate::app_controller::input_desktop_matches() && unsafe { GetForegroundWindow() } == hwnd {
                        to_front(&app);
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn game_return_accepts_only_recent_shell_transition() {
            let t = Instant::now();
            let mut departure = Departure::default();
            assert!(departure.follow(Foreground::Game, t));
            assert!(departure.follow(Foreground::Transition, t + Duration::from_millis(5)));
            assert!(departure.follow(Foreground::Transition, t + Duration::from_millis(100)));
            assert!(!departure.follow(Foreground::Transition, t + Duration::from_millis(400)));
        }

        #[test]
        fn game_return_drops_unrelated_foreground_and_restarts_on_game() {
            let t = Instant::now();
            let mut departure = Departure::default();
            assert!(departure.follow(Foreground::Transition, t));
            assert!(!departure.follow(Foreground::Other, t + Duration::from_millis(1)));
            assert!(departure.follow(Foreground::Game, t + Duration::from_millis(100)));
            assert!(departure.follow(Foreground::Transition, t + Duration::from_millis(600)));
        }
    }
}

/// Puts Aster back in front of whatever the player was sent to.
pub fn to_front(app: &AppHandle) {
    if let Some(w) = app.get_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn expire_pending(app: &AppHandle, sessions: &HashMap<String, Session>) {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = pending.as_ref() else { return };
    #[cfg(windows)]
    if crate::launch_curtain::watching(&p.id) { return; }
    let limit = if p.trackable { DETECT_WINDOW } else { Duration::from_secs(8) };
    if sessions.contains_key(&p.id) || p.at.elapsed() < limit {
        return;
    }
    let id = p.id.clone();
    #[cfg(windows)]
    let requested_at = p.requested_at;
    *pending = None;
    app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()).retain(|r| r.id != id || r.detected);
    drop(pending);
    #[cfg(windows)]
    crate::dualsense_xbox::end(&id, requested_at);
    crate::log::warn(&format!("launch {id}: no process seen within {}s", limit.as_secs()));
    let _ = app.emit("game-launch-timeout", &id);
}

#[cfg(windows)]
pub(crate) fn window_timeout(app: &AppHandle, id: &str, requested_at: Instant) {
    if end_launch(id, requested_at, app) { let _ = app.emit("game-launch-timeout", id); }
}

/// The player left the game's launcher without starting the game: no notice, Aster is simply back.
pub(crate) fn launcher_closed(app: &AppHandle, id: &str, requested_at: Instant) {
    if end_launch(id, requested_at, app) { let _ = app.emit_to("main", "game-launch-dismiss", id); }
}

// Ends only this launch (same id and request time). Detected games, their processes and
// a newer launch of the same game stay untouched.
fn end_launch(id: &str, requested_at: Instant, app: &AppHandle) -> bool {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(request) = pending.as_ref().filter(|request| request.id == id) {
        if request.requested_at != requested_at { return false; }
        *pending = None;
    }
    let running = {
        let state = app.state::<AppState>();
        let mut running = state.running.lock().unwrap_or_else(|e| e.into_inner());
        running.retain(|game| game.id != id || game.detected);
        running.iter().any(|game| game.id == id)
    };
    drop(pending);
    // A game still running behind Aster keeps its Xbox pad: it can be resumed at any moment.
    if running { crate::dualsense_xbox::keep(id, requested_at); } else { crate::dualsense_xbox::end(id, requested_at); }
    true
}

#[cfg(windows)]
pub(crate) fn discard_pending_child(app: &AppHandle, id: &str, process: crate::audio_devices::GameProcess) {
    let mut pending = PENDING.lock().unwrap_or_else(|err| err.into_inner());
    if pending.as_ref().is_some_and(|request| request.id == id && request.spawned_process == Some(process)) {
        *pending = None;
        app.state::<AppState>().running.lock().unwrap_or_else(|err| err.into_inner())
            .retain(|game| game.id != id || game.detected);
    }
    if let Some(tracker) = TRACKER_THREAD.get() { tracker.unpark(); }
}

fn targets(app: &AppHandle) -> Vec<Target> {
    let state = app.state::<AppState>();
    let cache = state.cache.lock().unwrap_or_else(|e| e.into_inner());
    cache
        .library
        .iter()
        .filter(|g| g.install_dir.is_some() || !g.exe_names.is_empty())
        .map(|g| Target {
            id: g.id.clone(),
            dir: g.install_dir.as_deref().map(normalize_dir),
            exes: g.exe_names.iter().map(|e| e.to_lowercase()).collect(),
            exact_exe: match &g.launch { Launch::Exe {path, ..} => Some(normalize_path(path)), _ => None },
            window: g.is_app(),
        })
        .collect()
}

/// What marks an app's window: its program, or for a site the browser it opens in. Sites aren't
/// followed as running, but a browser in front is still not Aster.
#[cfg_attr(not(windows), allow(dead_code))]
fn app_targets(app: &AppHandle) -> Vec<Target> {
    let state = app.state::<AppState>();
    let cache = state.cache.lock().unwrap_or_else(|e| e.into_inner());
    cache.library.iter().filter(|g| g.is_app()).filter_map(|g| app_target(g)).collect()
}

#[cfg_attr(not(windows), allow(dead_code))]
fn app_target(g: &Game) -> Option<Target> {
    let mut exes: Vec<String> = g.exe_names.iter().map(|e| e.to_lowercase()).collect();
    if let (Some(_), Launch::Exe { path, .. }) = (&g.site, &g.launch) {
        exes.extend(path.rsplit(['\\', '/']).next().map(str::to_lowercase));
    }
    let dir = g.install_dir.as_deref().map(normalize_dir);
    let exact_exe = match &g.launch {
        Launch::Exe { path, .. } if Path::new(path).is_absolute() => Some(normalize_path(path)),
        _ => None,
    };
    (dir.is_some() || !exes.is_empty() || exact_exe.is_some()).then(|| Target { id: g.id.clone(), dir, exes, exact_exe, window: true })
}

/// Whether an app's window is in front. The pad then belongs to that app, even while Aster
/// shows behind it; a game running takes the pad away from Aster by itself.
static APP_IN_FRONT: AtomicBool = AtomicBool::new(false);
static WATCHING: OnceLock<AppHandle> = OnceLock::new();

pub fn app_in_front() -> bool {
    APP_IN_FRONT.load(Ordering::Relaxed)
}

/// Follows the window in front: Windows reports each change to a thread of its own, and the
/// tracker looks again on every poll in case a change went unreported.
pub fn watch_front(app: &AppHandle) {
    if WATCHING.set(app.clone()).is_err() {
        return;
    }
    #[cfg(windows)]
    std::thread::spawn(|| unsafe {
        use windows_sys::Win32::UI::Accessibility::SetWinEventHook;
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
            EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZESTART, MSG, WINEVENT_OUTOFCONTEXT};
        let hooks = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZESTART),
            (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
        ].map(|(first, last)| SetWinEventHook(first, last, std::ptr::null_mut(), Some(front_changed), 0, 0, WINEVENT_OUTOFCONTEXT));
        if hooks.iter().all(|hook| hook.is_null()) {
            return crate::log::warn("front window: not followed, only checked every few seconds");
        }
        // The hook's reports arrive as messages to this thread.
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
    });
    #[cfg(windows)]
    {
        let app = app.clone();
        let _ = std::thread::Builder::new().name("Aster focus keeper".into()).spawn(move || keep_game_in_front(app));
    }
}

/// How long the foreground may stay empty before Aster acts, and how many tries it gets.
const EMPTY_FRONT_GRACE: Duration = Duration::from_millis(1500);
const EMPTY_FRONT_TRIES: u8 = 3;

/// Whether another try is due after `empty_for` without any window in front.
/// Each try waits one grace longer than the one before, so a game still changing modes is not pulled forward twice.
fn focus_recovery_due(empty_for: Duration, tries: u8) -> bool {
    tries < EMPTY_FRONT_TRIES && empty_for >= EMPTY_FRONT_GRACE * (u32::from(tries) + 1)
}

/// Valve's gamescope never leaves input focus empty while a game runs: it falls back to the game's window.
/// Andrea, 16 Dec (Assassin's Creed Syndicate): after the game's display mode changes Windows had no window
/// in front for a minute and a half, so the game was gone and the pad reached nothing. Aster brings the one
/// running game back; when the game will not come, Aster itself comes forward, where the pad always works.
#[cfg(windows)]
fn keep_game_in_front(app: AppHandle) {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let mut empty_since: Option<Instant> = None;
    let mut tries = 0u8;
    let mut tick = 0u32;
    let mut screen_kept_on = false;
    loop {
        std::thread::sleep(Duration::from_millis(250));
        tick = tick.wrapping_add(1);
        if tick % 8 == 0 { keep_screen_on_while_playing(&app, &mut screen_kept_on); }
        let front = unsafe { GetForegroundWindow() };
        // Gamescope never lets a game minimize itself away (it fakes the iconic state and keeps the
        // window shown): on Windows a game that minimized itself leaves the desktop or the taskbar in
        // front, and that counts as empty here too.
        if !front.is_null() && window_owner(front) != 0 && !game_return::desktop_in_front() {
            empty_since = None;
            tries = 0;
            continue;
        }
        let now = Instant::now();
        let since = *empty_since.get_or_insert(now);
        if !focus_recovery_due(now.saturating_duration_since(since), tries) { continue; }
        if !crate::gaming_mode::active() || crate::guide::presented() || crate::launch_curtain::covering_main()
            || crate::launch_curtain::preparing_cover() || !crate::app_controller::input_desktop_matches() { continue; }
        let state = app.state::<AppState>();
        let running: Vec<String> = state.running.lock().unwrap_or_else(|e| e.into_inner()).iter()
            .filter(|session| session.detected).map(|session| session.id.clone()).collect();
        let games: Vec<String> = running.into_iter()
            .filter(|id| crate::find_game(&state, id).is_some_and(|game| !game.is_app())).collect();
        let [id] = games.as_slice() else { continue };
        tries += 1;
        let back = switch_to(&app, id);
        crate::log::warn(&format!("focus keeper: no game window in front for {} ms during {id}; game brought back={back} (try {tries})",
            now.saturating_duration_since(since).as_millis()));
        if !back && tries == EMPTY_FRONT_TRIES {
            crate::log::warn("focus keeper: the game would not come forward; Aster comes forward instead");
            to_front(&app);
        }
    }
}

/// Gamescope turns the screensaver off for as long as a game runs (SDLBackend: SDL_DisableScreenSaver).
/// Windows does not count pad input as activity, so a game played only with the controller could see
/// the TV go dark mid-session. The request belongs to this thread, which lives as long as Aster.
#[cfg(windows)]
fn keep_screen_on_while_playing(app: &AppHandle, kept_on: &mut bool) {
    use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
    let state = app.state::<AppState>();
    let ids: Vec<String> = state.running.lock().unwrap_or_else(|e| e.into_inner()).iter()
        .filter(|session| session.detected).map(|session| session.id.clone()).collect();
    let playing = ids.iter().any(|id| crate::find_game(&state, id).is_some_and(|game| !game.is_app()));
    if playing == *kept_on { return; }
    let flags = if playing { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
    if unsafe { SetThreadExecutionState(flags) } == 0 {
        return crate::log::warn("screen keep-on: Windows refused the request");
    }
    *kept_on = playing;
    crate::log::info(if playing { "screen keep-on: a game is running, the screen stays on" }
        else { "screen keep-on: no game running, normal screen timeout again" });
}

#[cfg(windows)]
unsafe extern "system" fn front_changed(_hook: windows_sys::Win32::UI::Accessibility::HWINEVENTHOOK, event: u32, hwnd: windows_sys::Win32::Foundation::HWND, object: i32, child: i32, _thread: u32, event_tick: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZESTART};
    if let Some(app) = WATCHING.get() {
        if event == EVENT_SYSTEM_FOREGROUND {
            crate::launch_curtain::foreground_changed(hwnd, event_tick);
            game_return::foreground_changed();
            crate::game_resources::release();
            crate::gaming_mode::emulator_screen::refresh();
            check_front(app);
        } else if event == EVENT_SYSTEM_MINIMIZESTART || (object == 0 && child == 0 && matches!(event, EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE)) {
            if event == EVENT_SYSTEM_MINIMIZESTART { crate::gaming_mode::game_minimizing(hwnd); }
            app_return::observe_window_change(app, hwnd);
        }
    }
}

/// Tells the page when the window in front starts or stops being an app's.
fn check_front(app: &AppHandle) {
    #[cfg(windows)]
    {
        crate::gaming_mode::sync_game_layer();
        app_return::observe(app, None);
        crate::window_swipe::front_changed(app);
    }
    let now = front_is_app(app);
    if APP_IN_FRONT.swap(now, Ordering::Relaxed) != now {
        let _ = app.emit("front-app", now);
    }
}

#[cfg(windows)]
pub(crate) fn app_navigation_window(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    app_return::navigation_window(hwnd)
}

#[cfg(windows)]
pub(crate) fn browser_navigation_window(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    app_return::browser_navigation_window(hwnd)
}

#[cfg(windows)]
pub(crate) fn native_dialog_navigation_window(app: &AppHandle, hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    if window_owner(hwnd) != std::process::id() { return false; }
    let Some(main) = app.get_window("main").and_then(|window| window.hwnd().ok()) else { return false; };
    app_return::owned_native_dialog(hwnd, main.0)
}

#[cfg(windows)]
mod app_return {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetForegroundWindow, IsIconic, IsWindow,
        IsWindowVisible, GetClassNameW, GA_ROOT, GA_ROOTOWNER};

    const SETTLE: Duration = Duration::from_millis(180);

    static TICKET: AtomicU64 = AtomicU64::new(0);
    static HANDOFF: Mutex<Option<Handoff>> = Mutex::new(None);
    // A site can keep playing after the user minimizes its window. Its browser
    // has no game session and may share its process with unrelated tabs.
    static SITES: Mutex<Vec<(isize, u32, u64)>> = Mutex::new(Vec::new());

    pub(super) fn protect_sites(protected: &mut Vec<u32>) {
        SITES.lock().unwrap_or_else(|e| e.into_inner()).retain(|&(hwnd, pid, birth)| {
            if window_owner(hwnd as HWND) != pid || crate::launch_curtain::live_process_creation(pid) != Some(birth) {
                return false;
            }
            protected.push(pid);
            true
        });
    }

    fn wake_for_app() {
        if crate::gaming_mode::active() {
            if let Some(tracker) = TRACKER_THREAD.get() { tracker.unpark(); }
        }
    }

    #[derive(Clone, Copy)]
    struct Presented {
        hwnd: isize,
        owner: u32,
        content: u32,
    }

    impl Presented {
        fn same_contents(self) -> bool {
            let window = self.hwnd as HWND;
            window_owner(window) == self.owner && (self.owner == self.content || hosted_by(window, self.owner) == Some(self.content))
        }

        fn owns_window(self, window: HWND) -> bool {
            if !self.same_contents() { return false; }
            let root = self.hwnd as HWND;
            if window == root { return true; }
            if unsafe { GetAncestor(window, GA_ROOTOWNER) } != root { return false; }
            let owner = window_owner(window);
            owner == self.content || (owner == self.owner && hosted_by(window, owner) == Some(self.content))
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct FittedWindow {
        hwnd: isize,
        pid: u32,
        created: u64,
    }

    impl FittedWindow {
        fn allows(self, next: Self, still_owned: impl FnOnce(Self) -> bool) -> bool {
            self == next || (self.pid == next.pid && self.created == next.created && !still_owned(self))
        }
    }

    struct Handoff {
        ticket: u64,
        id: Option<String>,
        browser: bool,
        target: Option<Target>,
        pid: Option<u32>,
        native_created: Option<u64>,
        requested: Instant,
        presented: Option<Presented>,
        fitted: Option<FittedWindow>,
        departed: Option<Instant>,
        retry: bool,
    }

    pub(super) fn begin(app: &AppHandle, game: &Game, pid: Option<u32>, native_created: Option<u64>, reserved: Option<u64>) -> u64 {
        let target = (game.is_app() && game.site.is_none()).then(|| app_target(game)).flatten();
        let track_app = game.is_app() && game.site.is_none() && (target.is_some() || pid.is_some());
        let ticket = {
            let mut handoff = HANDOFF.lock().unwrap_or_else(|e| e.into_inner());
            let ticket = reserved.unwrap_or_else(reserve_native);
            if !current_ticket(ticket) { return ticket; }
            *handoff = track_app.then(|| Handoff {
                ticket, id: Some(game.id.clone()), browser: false, target, pid, native_created,
                requested: Instant::now(), presented: None, fitted: None, departed: None, retry: false,
            });
            ticket
        };
        observe(app, None);
        ticket
    }

    pub(super) fn reserve_native() -> u64 { TICKET.fetch_add(1, Ordering::AcqRel) + 1 }

    pub(super) fn current_ticket(ticket: u64) -> bool { TICKET.load(Ordering::Acquire) == ticket }

    pub(super) fn bind_process(app: &AppHandle, ticket: u64, pid: u32, created: u64, id: Option<String>) -> bool {
        let mut handoff = HANDOFF.lock().unwrap_or_else(|e| e.into_inner());
        if TICKET.load(Ordering::Acquire) != ticket { return false; }
        *handoff = Some(Handoff { ticket, id, browser: false, target: None, pid: Some(pid), native_created: Some(created),
            requested: Instant::now(), presented: None, fitted: None, departed: None, retry: false });
        drop(handoff);
        check_front(app);
        true
    }

    pub(super) fn bind_folder(ticket: u64, window: HWND) -> bool {
        let mut handoff = HANDOFF.lock().unwrap_or_else(|e| e.into_inner());
        let foreground = unsafe { GetForegroundWindow() };
        let owner = window_owner(window);
        if TICKET.load(Ordering::Acquire) != ticket || owner == 0 || !usable(window) || !is_explorer_folder(window) { return false; }
        let presented = Presented { hwnd: window as isize, owner, content: owner };
        if !usable(foreground) || !presented.owns_window(foreground) { return false; }
        *handoff = Some(Handoff { ticket, id: None, browser: false, target: None, pid: None, native_created: None, requested: Instant::now(),
            presented: Some(presented), fitted: None, departed: None, retry: false });
        true
    }

    fn dedicated_browser_birth(started: Option<(u32, u64)>, pid: u32, current: Option<u64>) -> Option<u64> {
        current.filter(|&birth| started == Some((pid, birth)))
    }

    pub(super) fn bind_browser(app: &AppHandle, ticket: u64, hwnd: HWND, pid: u32, id: Option<String>, site_process: Option<(u32, u64)>) -> bool {
        let foreground = unsafe { GetForegroundWindow() };
        let presented = Presented { hwnd: hwnd as isize, owner: pid, content: pid };
        let mut state = HANDOFF.lock().unwrap_or_else(|e| e.into_inner());
        if !current_ticket(ticket) || !usable(hwnd) || !presented.owns_window(foreground) { return false; }
        let native_created = crate::launch_curtain::live_process_creation(pid);
        if let Some(birth) = native_created.filter(|_| id.is_some()) {
            let mut sites = SITES.lock().unwrap_or_else(|e| e.into_inner());
            sites.retain(|(previous, _, _)| *previous != hwnd as isize);
            sites.push((hwnd as isize, pid, birth));
        }
        // A regular link can reuse the user's existing browser window. Only a
        // newly opened, dedicated site is eligible for Gaming Mode framing.
        let native_created = dedicated_browser_birth(site_process, pid, native_created);
        *state = Some(Handoff { ticket, id, browser: true, target: None, pid: None, native_created,
            requested: Instant::now(), presented: Some(presented), fitted: None, departed: None, retry: false });
        drop(state);
        if native_created.is_some() { wake_for_app(); }
        check_front(app);
        true
    }

    pub(super) fn owned_native_dialog(dialog: HWND, main: HWND) -> bool {
        if main.is_null() || dialog == main || !usable(dialog) || unsafe { GetAncestor(dialog, GA_ROOTOWNER) } != main { return false; }
        let mut class = [0u16; 16];
        let len = unsafe { GetClassNameW(dialog, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
        class[..len].iter().copied().eq("#32770".encode_utf16())
    }

    fn window_present(hwnd: HWND) -> bool {
        !hwnd.is_null() && unsafe { IsWindow(hwnd) != 0 && IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 }
    }

    fn usable(hwnd: HWND) -> bool {
        if !window_present(hwnd) || unsafe { GetAncestor(hwnd, GA_ROOT) != hwnd } { return false; }
        let mut cloaked = 0u32;
        let result = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(), std::mem::size_of_val(&cloaked) as u32) };
        result < 0 || cloaked == 0
    }

    fn app_window(window: HWND, request: &Handoff) -> Option<Presented> {
        let owner = window_owner(window);
        if owner == 0 || owner == std::process::id() { return None; }
        if let Some(known) = request.presented.filter(|known| known.hwnd == window as isize && known.same_contents()) { return Some(known); }
        let mut exe = exe_of(owner)?;
        let mut pid = owner;
        if file_name(&exe).eq_ignore_ascii_case("applicationframehost.exe") {
            pid = hosted_by(window, owner)?;
            exe = exe_of(pid)?;
        }
        let name = file_name(&exe);
        let tracked_process = request.pid == Some(pid);
        if request.pid.is_some() && request.native_created.is_some_and(|created| !tracked_process || crate::launch_curtain::live_process_creation(pid) != Some(created)) {
            return None;
        }
        (!name.eq_ignore_ascii_case("explorer.exe") && (tracked_process || request.target.as_ref().is_some_and(|target| matches_exe(target, Some(&exe), name))))
            .then_some(Presented { hwnd: window as isize, owner, content: pid })
    }

    pub(super) fn navigation_window(hwnd: HWND) -> bool {
        if unsafe { GetForegroundWindow() } != hwnd || !usable(hwnd) { return false; }
        HANDOFF.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|request| request.presented).is_some_and(|presented| {
            presented.owns_window(hwnd)
        })
    }

    // Matching only a file name is sufficient to offer navigation, never to alter a frame.
    fn frame_matches(target: Option<&Target>, exe: &str) -> bool {
        let Some(target) = target else { return false };
        let path = normalize_path(exe);
        if let Some(exact) = &target.exact_exe { return path == *exact; }
        target.dir.as_ref().is_some_and(|dir| path.strip_prefix(dir).is_some_and(|name|
            !name.contains('\\') && target.exes.iter().any(|known| known == name)))
    }

    fn launched_app_window(hwnd: HWND, owner: u32) -> Option<(u64, FittedWindow)> {
        let state = HANDOFF.lock().unwrap_or_else(|e| e.into_inner());
        let request = state.as_ref().filter(|r| r.id.is_some() && current_ticket(r.ticket))?;
        let root = request.presented.filter(|w| w.hwnd == hwnd as isize && w.owner == owner && w.content == owner && w.same_contents())?;
        let birth = crate::launch_curtain::live_process_creation(owner)?;
        let next = FittedWindow { hwnd: root.hwnd, pid: owner, created: birth };
        if let Some(previous) = request.fitted {
            if !previous.allows(next, |old| window_owner(old.hwnd as HWND) == old.pid
                && crate::launch_curtain::live_process_creation(old.pid).is_none_or(|born| born == old.created)) { return None; }
        }
        if request.browser || request.native_created.is_some() {
            if !request.browser && request.pid != Some(owner) { return None; }
            if request.native_created != Some(birth) { return None; }
        } else if !frame_matches(request.target.as_ref(), &exe_of(owner)?) { return None; }
        Some((request.ticket, next))
    }

    pub(super) fn fit_launched_app(app: &AppHandle, hwnd: HWND, owner: u32) {
        let Some((ticket, frame)) = launched_app_window(hwnd, owner) else { return; };
        // Navigation can follow a second document. Only pin a root after a successful
        // fit, so a splash or a dialog never claims it. Release HANDOFF before resizing.
        if !current_ticket(ticket) || !crate::gaming_mode::borderless(app, frame.hwnd, owner) { return; }
        let mut state = HANDOFF.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(request) = state.as_mut().filter(|r| r.ticket == ticket) {
            request.fitted = Some(frame);
        }
    }

    #[test]
    fn app_frame_requires_the_original_edge_process() {
        let started = Some((40, 100));
        assert_eq!(dedicated_browser_birth(started, 40, Some(100)), Some(100));
        assert_eq!(dedicated_browser_birth(started, 41, Some(100)), None);
        assert_eq!(dedicated_browser_birth(started, 40, Some(101)), None);
        assert_eq!(dedicated_browser_birth(started, 40, None), None);
        assert_eq!(dedicated_browser_birth(None, 40, Some(100)), None);
    }

    #[test]
    fn app_frame_stays_with_the_first_fitted_document_until_it_closes() {
        let first = FittedWindow { hwnd: 10, pid: 40, created: 100 };
        let second = FittedWindow { hwnd: 11, ..first };
        assert!(first.allows(first, |_| true));
        assert!(!first.allows(second, |_| true));
        assert!(first.allows(second, |_| false));
        assert!(!first.allows(FittedWindow { pid: 41, ..second }, |_| true));
        assert!(!first.allows(FittedWindow { pid: 41, ..second }, |_| false));
        assert!(!first.allows(FittedWindow { created: 101, ..first }, |_| false));
    }

    #[test]
    fn app_frame_rejects_namesakes_siblings_and_helpers() {
        let mut target = Target { id: "app:fixture".into(), dir: Some(normalize_dir(r"C:\Apps\Player")),
            exes: vec!["play.exe".into()], exact_exe: None, window: true };
        assert!(frame_matches(Some(&target), "C:/APPS/player/Play.exe"));
        for path in [r"D:\Apps\Player\play.exe", r"C:\Apps\Player2\play.exe", r"C:\Apps\Player\helper.exe",
            r"C:\Apps\Player\bin\play.exe", "play.exe"] {
            assert!(!frame_matches(Some(&target), path));
        }
        target.exact_exe = Some(normalize_path(r"C:\Apps\Player\special.exe"));
        assert!(!frame_matches(Some(&target), r"C:\Apps\Player\play.exe"));
        assert!(frame_matches(Some(&target), r"C:\Apps\Player\special.exe"));
        assert!(!frame_matches(None, r"C:\Apps\Player\special.exe"));
    }

    pub(super) fn browser_navigation_window(hwnd: HWND) -> bool {
        if unsafe { GetForegroundWindow() } != hwnd || !usable(hwnd) { return false; }
        HANDOFF.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|request| request.browser).and_then(|request| request.presented)
            .is_some_and(|presented| presented.owns_window(hwnd))
    }

    pub(super) fn observe_window_change(app: &AppHandle, hwnd: HWND) {
        let relevant = HANDOFF.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|request| request.presented)
            .is_some_and(|presented| presented.hwnd == hwnd as isize);
        if relevant { observe(app, Some(hwnd as isize)); }
    }

    pub(super) fn observe(app: &AppHandle, changed: Option<isize>) {
        let foreground = unsafe { GetForegroundWindow() };
        let mut handoff = HANDOFF.lock().unwrap_or_else(|e| e.into_inner());
        let Some(request) = handoff.as_mut() else { return; };
        if changed != Some(foreground as isize) && usable(foreground) {
            let root = unsafe { GetAncestor(foreground, GA_ROOTOWNER) };
            let owner = request.presented.filter(|window| window.owns_window(foreground))
                .or_else(|| usable(root).then(|| app_window(root, request)).flatten()
                    .filter(|window| window.owns_window(foreground)));
            if let Some(owner) = owner {
                let acquired = request.presented.is_none_or(|old| old.hwnd != owner.hwnd || old.content != owner.content);
                request.presented = Some(owner);
                request.departed = None;
                let wake = acquired && request.id.is_some();
                drop(handoff);
                if wake { wake_for_app(); }
                return;
            }
        }
        let Some(previous) = request.presented else {
            if request.requested.elapsed() >= DETECT_WINDOW { *handoff = None; }
            return;
        };

        let old = previous.hwnd as HWND;
        if !window_present(old) || !previous.same_contents() {
            let request = handoff.take().expect("observed handoff");
            drop(handoff);
            return_to_aster(app, request, foreground as isize);
            return;
        }

        // The foreground signal may lead the minimize/hide signal. Give Windows a short
        // chance to finish that transition; a surviving window means a normal switch away.
        if foreground != old {
            let departed = request.departed.get_or_insert_with(Instant::now);
            if departed.elapsed() >= SETTLE { *handoff = None; return; }
        }
        if request.retry { return; }
        request.retry = true;
        let ticket = request.ticket;
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(SETTLE);
            let retry = {
                let mut state = HANDOFF.lock().unwrap_or_else(|e| e.into_inner());
                state.as_mut().filter(|request| request.ticket == ticket).map(|request| request.retry = false).is_some()
            };
            if retry { observe(&app, None); }
        });
    }

    fn return_to_aster(app: &AppHandle, request: Handoff, transition: isize) {
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            if TICKET.load(Ordering::Acquire) != request.ticket { return; }
            let foreground = unsafe { GetForegroundWindow() };
            if window_owner(foreground) != std::process::id() {
                // Avoid covering a new window chosen by the player or an active game.
                let old = request.presented.map(|window| window.hwnd);
                if (transition != 0 && Some(transition) != old && foreground as isize != transition)
                    || (usable(foreground) && app_window(foreground, &request).is_some()) || in_another_game(&app) { return; }
                to_front(&app);
            }
            if let Some(id) = request.id { let _ = app.emit("app-focus-returned", id); }
        });
    }

    #[cfg(test)]
    #[test]
    fn app_window_presentation_distinguishes_minimize_from_a_visible_owned_window() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE,
            SW_SHOWMINNOACTIVE, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW};
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "Aster window fixture\0".encode_utf16().collect();
        let null = std::ptr::null_mut();
        let window = unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW, 16, 16, 96, 96,
            null, null, null, std::ptr::null()) };
        assert!(!window.is_null());
        assert!(!window_present(window));
        unsafe { ShowWindow(window, SW_SHOWNOACTIVATE); }
        assert!(window_present(window));
        unsafe { ShowWindow(window, SW_SHOWMINNOACTIVE); }
        assert!(!window_present(window));
        unsafe { ShowWindow(window, SW_HIDE); DestroyWindow(window); }
        assert!(!window_present(window));
    }

    #[cfg(test)]
    #[test]
    fn presentation_matches_owned_dialog_but_not_another_window() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW,
            WS_OVERLAPPEDWINDOW, WS_POPUP};
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "Aster ownership fixture\0".encode_utf16().collect();
        let null = std::ptr::null_mut();
        let create = |style, owner| unsafe {
            CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), title.as_ptr(), style, 16, 16, 96, 96,
                owner, null, null, std::ptr::null())
        };
        let main = create(WS_OVERLAPPEDWINDOW, null);
        assert!(!main.is_null());
        let dialog = create(WS_POPUP, main);
        let independent = create(WS_POPUP, null);
        let pid = std::process::id();
        let session = Presented { hwnd: main as isize, owner: pid, content: pid };
        let results = [session.owns_window(main), session.owns_window(dialog), session.owns_window(independent)];
        unsafe { DestroyWindow(independent); DestroyWindow(dialog); DestroyWindow(main); }
        assert!(!dialog.is_null() && !independent.is_null());
        assert_eq!(results, [true, true, false]);
    }

    #[cfg(test)]
    #[test]
    fn native_dialog_requires_a_real_dialog_owned_by_aster() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, ShowWindow, SW_SHOWNOACTIVATE,
            WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW, WS_POPUP};
        let null = std::ptr::null_mut();
        let create = |class: &str, style, owner| {
            let class: Vec<_> = class.encode_utf16().chain([0]).collect();
            unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), std::ptr::null(), style, 20, 20, 96, 96,
                owner, null, null, null) }
        };
        let main = create("STATIC", WS_OVERLAPPEDWINDOW, null);
        let owned = create("#32770", WS_POPUP, main);
        let other = create("#32770", WS_POPUP, null);
        let ordinary = create("STATIC", WS_POPUP, main);
        let windows = [main, owned, other, ordinary];
        assert!(windows.iter().all(|hwnd| !hwnd.is_null()));
        windows.iter().for_each(|&hwnd| unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE); });
        assert_eq!(windows.map(|window| owned_native_dialog(window, main)), [false, true, false, false]);
        windows.iter().rev().for_each(|&hwnd| unsafe { DestroyWindow(hwnd); });
    }

    #[cfg(test)]
    #[test]
    fn emulator_startup_dialog_checks_process_birth_and_class() {
        use crate::audio_devices::GameProcess;
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW, WS_POPUP};
        let null = std::ptr::null_mut();
        let create = |class: &str| {
            let class: Vec<_> = class.encode_utf16().chain([0]).collect();
            unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), std::ptr::null(), WS_POPUP, 0, 0, 96, 96,
                null, null, null, null) }
        };
        let dialog = create("#32770");
        let ordinary = create("STATIC");
        assert!(!dialog.is_null() && !ordinary.is_null());
        let pid = std::process::id();
        let created = crate::launch_curtain::live_process_creation(pid).unwrap();
        let same = GameProcess { pid, created };
        let results = [
            crate::launcher::is_emulator_dialog(dialog, same),
            crate::launcher::is_emulator_dialog(dialog, GameProcess { created: created - 1, ..same }),
            crate::launcher::is_emulator_dialog(dialog, GameProcess { pid: 0, ..same }),
            crate::launcher::is_emulator_dialog(ordinary, same),
        ];
        unsafe { DestroyWindow(ordinary); DestroyWindow(dialog); }
        assert_eq!(results, [true, false, false, false]);
    }
}

#[cfg(windows)]
fn front_is_app(app: &AppHandle) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let hwnd = unsafe { GetForegroundWindow() };
    if native_dialog_navigation_window(app, hwnd) || app_navigation_window(hwnd) { return true; }
    let mut pid = 0u32;
    if hwnd.is_null() || unsafe { GetWindowThreadProcessId(hwnd, &mut pid) } == 0 || pid == std::process::id() {
        return false;
    }
    let Some(mut exe) = exe_of(pid) else { return false };
    // A Store app's window belongs to the frame host; the app's own process draws inside it.
    if file_name(&exe).eq_ignore_ascii_case("applicationframehost.exe") {
        match hosted_by(hwnd, pid).and_then(exe_of) {
            Some(hosted) => exe = hosted,
            None => return false,
        }
    }
    let name = file_name(&exe);
    name.eq_ignore_ascii_case("explorer.exe") && is_explorer_folder(hwnd)
        || app_targets(app).iter().any(|t| matches_exe(t, Some(&exe), name))
}

#[cfg(windows)]
pub(crate) fn xbox_game_bar(app: &AppHandle, foreground: windows_sys::Win32::Foundation::HWND) -> bool {
    let state = app.state::<AppState>();
    if state.user.lock().unwrap_or_else(|e| e.into_inner()).settings.aster.as_ref().and_then(|s| s.get("xboxGameBar")).and_then(|v| v.as_bool()) != Some(true) { return false; }
    let mut pid = window_owner(foreground);
    let Some(mut exe) = exe_of(pid) else { return false };
    if file_name(&exe).eq_ignore_ascii_case("ApplicationFrameHost.exe") {
        let Some(child) = hosted_by(foreground, pid) else { return false };
        pid = child;
        let Some(path) = exe_of(pid) else { return false };
        exe = path;
    }
    let ids: Vec<String> = PIDS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|(_, pids)| pids.contains(&pid)).map(|(id, _)| id.clone()).collect();
    let path = normalize_path(&exe);
    let cache = state.cache.lock().unwrap_or_else(|e| e.into_inner());
    cache.library.iter().any(|g| ids.contains(&g.id) && g.source == "xbox" && !g.is_app() &&
        (g.install_dir.as_ref().is_some_and(|dir| path.starts_with(&normalize_dir(dir))) ||
        g.exe_names.iter().any(|name| name.eq_ignore_ascii_case(file_name(&exe)))))
}

#[cfg(not(windows))]
fn front_is_app(_app: &AppHandle) -> bool {
    false
}

#[cfg(windows)]
pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// The full path of a process's executable. Needs only the right to ask, which Windows grants
/// for the player's own processes, elevated ones too.
#[cfg(windows)]
pub(crate) fn exe_of(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let name = exe_from_handle(process);
        CloseHandle(process);
        name
    }
}

#[cfg(windows)]
pub(crate) fn exe_from_handle(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<String> {
    use windows_sys::Win32::System::Threading::{QueryFullProcessImageNameW, PROCESS_NAME_WIN32};
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len) } != 0;
    ok.then(|| String::from_utf16_lossy(&buffer[..len as usize]))
}

/// The process drawing inside a frame host's window: the one child window that isn't the host's.
#[cfg(windows)]
fn foreground_frame_pid(frame: windows_sys::Win32::Foundation::HWND, host: u32) -> Option<u32> {
    let tracked: Vec<_> = GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|e| e.into_inner())
        .values().flatten().copied().collect();
    crate::launch_curtain::frame_renderer(frame, host, None, &tracked).map(|p| p.0)
        .or_else(|| hosted_by(frame, host))
}

#[cfg(windows)]
pub(crate) fn hosted_by(frame: windows_sys::Win32::Foundation::HWND, host: u32) -> Option<u32> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible};
    // A frame can also host shell controls and invisible children of the previous view.
    // Prefer a visible CoreWindow. Two equally likely owners are not a match.
    struct Search { host: u32, best: u8, found: Option<u32> }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> i32 {
        let search = &mut *(lparam as *mut Search);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != 0 && pid != search.host {
            let mut class = [0u16; 48];
            let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
            let core = class[..len].iter().copied().eq("Windows.UI.Core.CoreWindow".encode_utf16());
            let rank = 1 + u8::from(core) + 2 * u8::from(IsWindowVisible(hwnd) != 0);
            if rank > search.best {
                search.best = rank;
                search.found = Some(pid);
            } else if rank == search.best && search.found != Some(pid) { search.found = None; }
        }
        1
    }
    let mut search = Search { host, best: 0, found: None };
    unsafe { EnumChildWindows(frame, Some(visit), &mut search as *mut Search as LPARAM) };
    // A minimized window may legitimately have no visible children when resuming.
    if search.best <= 2 && unsafe { IsWindowVisible(frame) != 0 && windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(frame) == 0 } { return None; }
    search.found
}

fn refresh(sys: &mut System) {
    // Exe paths are cached per pid, so after the first pass only new processes cost anything.
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet));
}

fn matches(t: &Target, p: &sysinfo::Process) -> bool {
    let exe = t.dir.as_ref().and(p.exe()).map(|e| e.to_string_lossy());
    matches_exe(t, exe.as_deref(), &p.name().to_string_lossy())
}

/// A process by its executable's full path, when known, and its file name.
fn matches_exe(t: &Target, exe: Option<&str>, name: &str) -> bool {
    let path = exe.map(normalize_path);
    matches_normalized(t, path.as_deref(), &name.to_lowercase())
}

fn matches_normalized(t: &Target, path: Option<&str>, name: &str) -> bool {
    // Xbox classics may share emumenu.exe. Only the matched install path identifies one game.
    t.dir.as_deref().zip(path).is_some_and(|(dir, path)| path.starts_with(dir))
        || (name != "emumenu.exe" && t.exes.iter().any(|exe| exe == name))
}

pub(crate) fn normalize_path(p: &str) -> String {
    p.replace('/', "\\").to_lowercase()
}

/// Lowercase with a trailing separator, so `C:\Games\Foo` doesn't match `C:\Games\FooBar`.
pub(crate) fn normalize_dir(p: &str) -> String {
    let mut s = normalize_path(p);
    if !s.ends_with('\\') {
        s.push('\\');
    }
    s
}

pub fn open_external(uri: &str) -> Result<(), String> {
    open_uri(uri)
}

/// Andrea, 18 Dec: uninstalling a Ubisoft game asks to act in Ubisoft Connect's own window, and «quella finestra
/// … voglio che mi si apra un po' come si aprono anche le finestre di installazione dei vecchi giochi»: on its own,
/// framed by Aster, driven by the pad as mouse and keyboard. A launcher window that a store action brings to the
/// front within `wait` is followed the way an app opened from Aster is (framing, pad, return to Aster after).
#[cfg(windows)]
pub(crate) fn follow_client_window(app: &AppHandle, names: &'static [&'static str], wait: Duration) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, GetForegroundWindow, ASFW_ANY};
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    crate::window_swipe::expect(app);
    let ticket = app_return::reserve_native();
    let app = app.clone();
    std::thread::spawn(move || {
        let start = Instant::now();
        while start.elapsed() < wait && app_return::current_ticket(ticket) {
            let pid = window_owner(unsafe { GetForegroundWindow() });
            if pid != 0 && pid != std::process::id()
                && exe_of(pid).is_some_and(|exe| names.iter().any(|name| file_name(&exe).eq_ignore_ascii_case(name))) {
                let bound = crate::launch_curtain::live_process_creation(pid)
                    .is_some_and(|created| app_return::bind_process(&app, ticket, pid, created, None));
                crate::log::info(&format!("store client window followed like an app: bound={bound}"));
                return;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        crate::window_swipe::cancel(&app);
        crate::log::info("store client window: none came to the front");
    });
}

pub(crate) fn open_store_target(app: &AppHandle, uri: &str) -> Result<(), String> {
    #[cfg(windows)]
    if web_protocol(uri).is_some() { return open_native_external(app, uri, None).map(|_| ()); }
    let _ = app;
    open_external(uri)
}

pub async fn open_external_window(app: AppHandle, uri: String) -> Result<(), String> {
    #[cfg(windows)]
    {
        let handle = app.clone();
        let opening = tauri::async_runtime::spawn_blocking(move || open_native_external(&handle, &uri, None))
            .await.map_err(|error| error.to_string())??;
        if opening && crate::guide::presented() { let _ = crate::guide::guide_restore(app.clone(), Some(false)).await; }
        crate::window_swipe::settle_front(&app);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        tauri::async_runtime::spawn_blocking(move || open_uri(&uri)).await.map_err(|error| error.to_string())?
    }
}

pub(crate) async fn open_game_bar_settings(app: AppHandle) -> Result<(), String> {
    open_external_window(app, "ms-settings:gaming-gamebar".into()).await
}

#[cfg(windows)]
fn settings_content(owner: u32, windows: &Path, image: impl Fn(u32) -> Option<String>,
    hosted: impl FnOnce() -> Option<u32>) -> Option<u32> {
    let settings = windows.join(r"ImmersiveControlPanel\SystemSettings.exe");
    let path = image(owner)?;
    if Path::new(&path).as_os_str().eq_ignore_ascii_case(settings.as_os_str()) { return Some(owner); }
    let frame = windows.join(r"System32\ApplicationFrameHost.exe");
    if !Path::new(&path).as_os_str().eq_ignore_ascii_case(frame.as_os_str()) { return None; }
    let child = hosted()?;
    Path::new(&image(child)?).as_os_str().eq_ignore_ascii_case(settings.as_os_str()).then_some(child)
}

#[cfg(all(test, windows))]
#[test]
fn settings_pad_tracks_only_windows_settings_content() {
    let root = Path::new(r"C:\Windows");
    let image = |pid| Some(match pid {
        1 => r"C:\WINDOWS\ImmersiveControlPanel\SystemSettings.exe",
        2 => r"C:\Windows\System32\ApplicationFrameHost.exe",
        3 => r"D:\ImmersiveControlPanel\SystemSettings.exe",
        _ => r"D:\ApplicationFrameHost.exe",
    }.to_owned());
    assert_eq!(settings_content(1, root, image, || None), Some(1));
    assert_eq!(settings_content(2, root, image, || Some(1)), Some(1));
    assert_eq!(settings_content(2, root, image, || None), None);
    assert_eq!(settings_content(2, root, image, || Some(3)), None);
    assert_eq!(settings_content(3, root, image, || None), None);
    assert_eq!(settings_content(4, root, image, || Some(1)), None);
}

#[cfg(windows)]
fn confirm_settings_foreground(app: &AppHandle, ticket: u64) -> bool {
    use windows_sys::Win32::{Foundation::{HWND, LPARAM}, UI::WindowsAndMessaging::*};

    fn settings_window(window: HWND) -> Option<u32> {
        if window.is_null() { return None; }
        let owner = window_owner(window);
        let root = std::env::var_os("SystemRoot")?;
        settings_content(owner, Path::new(&root), exe_of, || hosted_by(window, owner))
    }

    unsafe extern "system" fn seek(window: HWND, found: LPARAM) -> i32 {
        if IsWindowVisible(window) != 0 && GetWindow(window, GW_OWNER).is_null() && settings_window(window).is_some() {
            *(found as *mut HWND) = window;
            return 0;
        }
        1
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    while app_return::current_ticket(ticket) && Instant::now() < deadline {
        let front = unsafe { GetForegroundWindow() };
        if let Some(pid) = settings_window(front) {
            if let Some(created) = crate::launch_curtain::live_process_creation(pid) {
                if unsafe { GetForegroundWindow() } == front && settings_window(front) == Some(pid) {
                    return app_return::bind_process(app, ticket, pid, created, None);
                }
            }
        }
        // A hosted frame can appear before its content. Wait without pulling focus from another app.
        if front.is_null() || window_owner(front) != std::process::id() {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        let mut settings: HWND = std::ptr::null_mut();
        unsafe { EnumWindows(Some(seek), &mut settings as *mut _ as LPARAM); }
        if !settings.is_null() && app_return::current_ticket(ticket) && unsafe { GetForegroundWindow() } == front {
            if unsafe { IsIconic(settings) } != 0 {
                unsafe { ShowWindowAsync(settings, SW_RESTORE) };
            }
            unsafe { SetForegroundWindow(settings) };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn checked_folder(path: &str) -> Result<&Path, String> {
    let path = Path::new(path);
    if !path.is_absolute() || !path.is_dir() { return Err("Install folder unknown".into()); }
    Ok(path)
}

pub async fn open_folder(app: AppHandle, path: String) -> Result<(), String> {
    #[cfg(windows)]
    {
        let handle = app.clone();
        let owned_focus = tauri::async_runtime::spawn_blocking(move || {
            checked_folder(&path)?;
            open_explorer(&handle, &path)
        }).await.map_err(|error| error.to_string())??;
        if owned_focus && crate::guide::presented() {
            let _ = crate::guide::guide_restore(app, Some(false)).await;
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        tauri::async_runtime::spawn_blocking(move || {
            std::process::Command::new("open").arg(checked_folder(&path)?)
                .spawn().map(|_| ()).map_err(|error| error.to_string())
        }).await.map_err(|error| error.to_string())?
    }
}

#[cfg(windows)]
fn window_owner(hwnd: windows_sys::Win32::Foundation::HWND) -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pid = 0;
    if !hwnd.is_null() { unsafe { GetWindowThreadProcessId(hwnd, &mut pid); } }
    pid
}

#[cfg(windows)]
pub(crate) fn is_explorer_folder(window: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut class = [0u16; 48];
    let len = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
    matches!(String::from_utf16_lossy(&class[..len]).as_str(), "CabinetWClass" | "ExploreWClass")
}

#[cfg(windows)]
pub(crate) fn explorer_path_key(path: &Path) -> String {
    let path = normalize_path(&path.to_string_lossy());
    match path.strip_prefix(r"\\?\unc\") {
        Some(rest) => format!(r"\\{rest}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned(),
    }.trim_end_matches('\\').to_owned()
}

#[cfg(windows)]
fn explorer_file_url(url: &str) -> Option<PathBuf> {
    use windows_sys::Win32::UI::Shell::PathCreateFromUrlW;
    if !url.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:")) { return None; }
    let url: Vec<u16> = url.encode_utf16().chain([0]).collect();
    let mut output = [0u16; 32768];
    let mut size = output.len() as u32;
    if unsafe { PathCreateFromUrlW(url.as_ptr(), output.as_mut_ptr(), &mut size, 0) } < 0 { return None; }
    let length = output.iter().position(|&unit| unit == 0)?;
    use std::os::windows::ffi::OsStringExt;
    let path = PathBuf::from(std::ffi::OsString::from_wide(&output[..length]));
    path.is_absolute().then_some(path)
}

#[cfg(all(windows, test))]
#[test]
fn explorer_handoff_checks_exact_paths_and_decodes_shell_urls() {
    let requested = explorer_path_key(Path::new(r"C:\Games\Orbita 2"));
    let arrived = explorer_file_url("file:///C:/Games/Orbita%202").unwrap();
    assert_eq!(explorer_path_key(&arrived), requested);
    assert_eq!(explorer_path_key(Path::new(r"\\?\c:\games\orbita 2\")), requested);
    assert_ne!(explorer_path_key(Path::new(r"C:\Games\Orbita 2 DLC")), requested);
    assert!(explorer_file_url("https://example.test/C:/Games/Orbita%202").is_none());
}

#[cfg(windows)]
struct ExplorerShell {
    windows: Option<windows::Win32::UI::Shell::IShellWindows>,
    joined: bool,
}

#[cfg(windows)]
impl ExplorerShell {
    fn open() -> Self {
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::Shell::ShellWindows;
        let joined = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let windows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_ALL) }.ok();
        Self { windows, joined }
    }

    fn at_folder(&self, expected: &[String], explorer_exe: &str) -> Vec<windows_sys::Win32::Foundation::HWND> {
        use windows::core::Interface;
        use windows::Win32::{System::Variant::{VARIANT, VT_I4}, UI::Shell::IWebBrowserApp};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, IsWindowVisible, GA_ROOT};
        let Some(shell) = &self.windows else { return Vec::new(); };
        let mut candidates = Vec::new();
        unsafe {
            for index in 0..shell.Count().unwrap_or(0) {
                let mut item = VARIANT::default();
                let value = &mut *item.Anonymous.Anonymous;
                value.vt = VT_I4;
                value.Anonymous.lVal = index;
                let Ok(window) = shell.Item(&item).and_then(|item| item.cast::<IWebBrowserApp>()) else { continue };
                let Ok(hwnd) = window.HWND() else { continue };
                let root = GetAncestor(hwnd.0 as _, GA_ROOT);
                if root.is_null() || IsWindowVisible(root) == 0 || !is_explorer_folder(root) || candidates.contains(&root) { continue; }
                let Some(path) = window.LocationURL().ok().and_then(|url| explorer_file_url(&url.to_string())) else { continue; };
                if expected.contains(&explorer_path_key(&path)) && exe_of(window_owner(root))
                    .is_some_and(|exe| explorer_path_key(Path::new(&exe)) == explorer_exe) {
                    candidates.push(root);
                }
            }
        }
        candidates
    }
}

#[cfg(windows)]
impl Drop for ExplorerShell {
    fn drop(&mut self) {
        self.windows = None;
        if self.joined { unsafe { windows::Win32::System::Com::CoUninitialize(); } }
    }
}

#[cfg(windows)]
fn open_explorer(app: &AppHandle, path: &str) -> Result<bool, String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, GetAncestor, GetForegroundWindow, GetShellWindow, GA_ROOTOWNER};
    let origin = unsafe { GetForegroundWindow() };
    if window_owner(origin) != std::process::id() {
        shell_execute("explore", path, 0)?;
        return Ok(false);
    }
    let ticket = app_return::reserve_native();
    let system_explorer = std::env::var_os("SystemRoot").map(PathBuf::from).map(|root| explorer_path_key(&root.join("explorer.exe")));
    let shell_pid = window_owner(unsafe { GetShellWindow() });
    if system_explorer.as_ref().is_some_and(|system| exe_of(shell_pid).is_some_and(|exe| explorer_path_key(Path::new(&exe)) == *system)) {
        // The shell can navigate a window owned by an already-running Explorer process.
        unsafe { AllowSetForegroundWindow(shell_pid); }
    }
    shell_execute("explore", path, origin as isize)?;
    let main = app.get_window("main");
    if let Some(window) = &main {
        // A guide presentation can leave the fullscreen launcher above ordinary Explorer windows.
        let _ = window.set_always_on_top(false);
    }
    let Some(system_explorer) = system_explorer else { return Ok(true); };
    let folder = Path::new(path);
    let mut expected = vec![explorer_path_key(folder)];
    if let Ok(canonical) = folder.canonicalize() { expected.push(explorer_path_key(&canonical)); }
    let shell = ExplorerShell::open();
    let started = Instant::now();
    let mut lowered = false;
    while started.elapsed() < Duration::from_secs(2) {
        let foreground = unsafe { GetForegroundWindow() };
        let root = unsafe { GetAncestor(foreground, GA_ROOTOWNER) };
        if !foreground.is_null() && foreground != origin && !is_explorer_folder(root) { break; }
        let candidates = shell.at_folder(&expected, &system_explorer);
        if let Some(&window) = candidates.iter().find(|&&window| window == root) {
            if app_return::bind_folder(ticket, window) { check_front(app); break; }
        } else if let [folder] = candidates.as_slice() {
            if unsafe { GetForegroundWindow() } == origin && !focus_window(*folder)
                && !lowered && started.elapsed() >= Duration::from_millis(700) {
                if let Some(window) = &main { let _ = window.minimize(); }
                lowered = true;
            }
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    Ok(true)
}

#[cfg(windows)]
fn web_protocol(uri: &str) -> Option<&'static str> {
    let link = reqwest::Url::parse(uri).ok()?;
    if !link.has_host() { return None; }
    match link.scheme() { "https" => Some("https"), "http" => Some("http"), _ => None }
}

#[cfg(windows)]
fn edge_site_url<'a>(executable: &Path, args: &'a [String]) -> Option<&'a str> {
    if !executable.is_absolute() || !executable.file_name()?.eq_ignore_ascii_case("msedge.exe") { return None; }
    let [argument] = args else { return None; };
    let url = argument.strip_prefix("--app=")?;
    web_protocol(url)?;
    Some(url)
}

#[cfg(windows)]
fn open_native_external(app: &AppHandle, uri: &str, id: Option<String>) -> Result<bool, String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // A link or a program opened from Aster's own screen swipes in (window_swipe.rs).
    crate::window_swipe::expect(app);
    // What Aster opens may take the foreground from it, so it can come in front.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(windows_sys::Win32::UI::WindowsAndMessaging::ASFW_ANY) };
    if let Some(scheme) = web_protocol(uri) { return browser_window::open(app, uri, scheme, id); }
    let origin = unsafe { GetForegroundWindow() };
    if window_owner(origin) != std::process::id() { open_uri(uri)?; return Ok(false); }
    let ticket = app_return::reserve_native();
    let process = open_uri_process(uri, origin as isize, false)?;
    // ShellExecute can reuse Settings or report a broker. Bind the actual content instead.
    if uri.split_once(':').is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("ms-settings")) {
        return Ok(confirm_settings_foreground(app, ticket));
    }
    let Some((pid, created)) = process else { return Ok(false); };
    Ok(app_return::bind_process(app, ticket, pid, created, id))
}

#[cfg(windows)]
fn open_uri_process(uri: &str, owner: isize, wait_for_dispatch: bool) -> Result<Option<(u32, u64)>, String> {
    open_uri_for_request(uri, owner, wait_for_dispatch, None)
}

#[cfg(windows)]
fn open_uri_for_request(uri: &str, owner: isize, wait_for_dispatch: bool, ticket: Option<PackageRequest>) -> Result<Option<(u32, u64)>, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
    use windows_sys::Win32::System::Threading::GetProcessId;
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let aumid = package_aumid(uri);
    let _lease = aumid.map(|_| crate::gaming_mode::PackageLease::begin());
    let activation_error = if let Some(aumid) = aumid {
        let activate = || activate_package(aumid, owner, ticket);
        if superseded(ticket) { return Ok(None); }
        // FH3 can start and crash long before Windows reports an activation error.
        // Prepare the shell under the existing curtain, before dispatch, for UWP games only.
        if matches!(ticket, Some(PackageRequest::Game(_))) && crate::gaming_mode::active()
            && package_kind::is_uwp(aumid)
        {
            let started = Instant::now();
            let missing = !crate::shell_mode::desktop_open();
            crate::log::info(&format!("UWP game: preparing activation (start shell={missing})"));
            let dispatched = dispatch_uwp(
                || !superseded(ticket),
                || {
                    if missing { crate::gaming_mode::open_package_desktop(ticket)?; }
                    Ok(())
                },
                || crate::gaming_mode::active() && crate::shell_mode::game_desktop(true),
                || activate_package_checked(aumid, owner, ticket, true),
            );
            return match dispatched {
                Ok(Some((pid, declined))) => {
                    crate::log::info(&format!("UWP game: Windows returned pid={pid} in {} ms", started.elapsed().as_millis()));
                    Ok(started_package(pid, declined, owner, ticket))
                }
                Ok(None) => Ok(None),
                Err(error) => {
                    crate::log::warn(&format!("UWP game: {error} ({} ms), no second dispatch", started.elapsed().as_millis()));
                    Err(error)
                }
            };
        }
        if superseded(ticket) { return Ok(None); }
        let result = activate();
        if superseded(ticket) { return Ok(None); }
        match result {
            Ok((pid, declined)) => return Ok(started_package(pid, declined, owner, ticket)),
            // Andrea, 14 Dec: «errore di avvio per Forza Horizon 3 e Cuphead... i giochi UWP». In Gaming Mode
            // Explorer is stopped, and a UWP app is started by the part of Windows that lives in Explorer:
            // the activation was refused and the error went back at once. Explorer's desktop is opened under
            // Aster for it and the game is asked for again until Windows is ready to start it.
            Err(error) if shell_without_explorer() => {
                crate::log::warn(&format!("Packaged app activation without Explorer: {error} Opening Explorer's desktop for it"));
                if let Err(desktop) = crate::gaming_mode::open_package_desktop(ticket) {
                    crate::log::warn(&format!("Packaged app activation: Explorer's desktop did not open ({desktop})"));
                    return Err(error);
                }
                let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
                loop {
                    if superseded(ticket) { return Ok(None); }
                    let retry = activate();
                    if superseded(ticket) { return Ok(None); }
                    match retry {
                        Ok((pid, declined)) => {
                            crate::log::info("Packaged app activation: started once Explorer's desktop was open");
                            return Ok(started_package(pid, declined, owner, ticket));
                        }
                        Err(again) if std::time::Instant::now() >= until => {
                            crate::log::warn(&format!("Packaged app activation with Explorer open: {again}"));
                            return Err(again);
                        }
                        Err(_) => std::thread::sleep(std::time::Duration::from_millis(700)),
                    }
                }
            }
            Err(error) => {
                crate::log::warn(&format!("Packaged app activation: {error}"));
                Some(error)
            }
        }
    } else { None };
    let uri: Vec<u16> = uri.encode_utf16().chain([0]).collect();
    std::thread::spawn(move || unsafe {
        let joined = CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
        if superseded(ticket) {
            if joined >= 0 { CoUninitialize(); }
            return Ok(None);
        }
        let mut info = SHELLEXECUTEINFOW { cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | if wait_for_dispatch { SEE_MASK_NOASYNC } else { 0 },
            hwnd: owner as _, lpFile: uri.as_ptr(), nShow: SW_SHOWNORMAL, ..Default::default() };
        let ok = ShellExecuteExW(&mut info) != 0;
        let error = GetLastError();
        let process = if info.hProcess.is_null() { None } else {
            let pid = GetProcessId(info.hProcess);
            let result = crate::launch_curtain::live_process_creation(pid).map(|created| (pid, created));
            CloseHandle(info.hProcess);
            result
        };
        if joined >= 0 { CoUninitialize(); }
        if ok { Ok(process) }
        else if let Some(activation_error) = activation_error { Err(activation_error) }
        else { Err(format!("Windows couldn't open the requested link (code {error})")) }
    }).join().map_err(|_| "ShellExecute panicked".to_owned())?
}

pub(crate) fn game_dualsense_default(game: &Game) -> bool {
    #[cfg(windows)]
    {
        !game.is_app() && game.site.is_none() && game.emulation_platform.is_none()
            && matches!(&game.launch, Launch::Uri { uri } if package_aumid(uri).is_some_and(package_kind::is_uwp))
    }
    #[cfg(not(windows))]
    { let _ = game; false }
}

/// An AppsFolder address can also name an ordinary Win32 shortcut. Only send an AppX
/// package family and application ID to the activation manager.
#[cfg(windows)]
fn package_aumid(uri: &str) -> Option<&str> {
    let prefix = r"shell:AppsFolder\";
    if !uri.get(..prefix.len())?.eq_ignore_ascii_case(prefix) { return None; }
    let id = uri.get(prefix.len()..)?;
    let (family, app) = id.split_once('!')?;
    let (name, publisher) = family.rsplit_once('_')?;
    let name_valid = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'));
    (id.len() <= 130 && name_valid(name) && publisher.len() == 13
        && publisher.bytes().all(|c| c.is_ascii_alphanumeric()) && name_valid(app)).then_some(id)
}

#[cfg(windows)]
fn shell_without_explorer() -> bool {
    crate::shell_mode::is_shell() && !crate::shell_mode::desktop_open()
}

#[cfg(all(windows, test))]
#[test]
fn edge_site_app_requires_an_absolute_edge_executable_and_one_web_url() {
    let edge = Path::new(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe");
    let site = "https://example.com/watch?v=example";
    let argument = format!("--app={site}");
    assert_eq!(edge_site_url(edge, &[argument.clone()]), Some(site));
    assert!(edge_site_url(Path::new("msedge.exe"), &[argument.clone()]).is_none());
    assert!(edge_site_url(Path::new(r"C:\Browser\chrome.exe"), &[argument.clone()]).is_none());
    assert!(edge_site_url(edge, &[argument, "--inprivate".into()]).is_none());
    assert!(edge_site_url(edge, &["--app=file:///C:/test.html".into()]).is_none());
}

#[cfg(all(windows, test))]
#[test]
fn xbox_activation_accepts_package_ids_and_leaves_shortcuts_to_the_shell() {
    let id = "CodemastersSoftwareCompan.DiRT5_4cfye3zbe1gaw!game.release";
    assert_eq!(package_aumid(&format!(r"shell:AppsFolder\{id}")), Some(id));
    assert_eq!(package_aumid(&format!(r"SHELL:APPsfolder\{id}")), Some(id));
    assert!(package_aumid(r"shell:AppsFolder\Microsoft.Windows.Explorer").is_none());
    assert!(package_aumid(r"shell:AppsFolder\Example_1234567890123!App\extra").is_none());
    assert!(package_aumid(r"ms-xgamingoverlay:").is_none());
}

#[cfg(windows)]
static PACKAGE_APP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PackageRequest {
    Game(u64),
    App(u64),
}

#[cfg(windows)]
impl PackageRequest {
    fn check(self, game: impl FnOnce(u64) -> bool, app: impl FnOnce(u64) -> bool, pending_app: u64) -> bool {
        match self {
            Self::Game(serial) => game(serial),
            Self::App(serial) => serial != 0 && serial == pending_app && app(serial),
        }
    }

    pub(crate) fn current(self) -> bool {
        self.check(crate::launch_curtain::launch_current, app_return::current_ticket, PACKAGE_APP.load(Ordering::Acquire))
    }
}

#[cfg(windows)]
fn superseded(ticket: Option<PackageRequest>) -> bool {
    ticket.is_some_and(|request| !request.current())
}

#[cfg(windows)]
fn current_package_process(ticket: Option<PackageRequest>, pid: u32, created: u64) -> bool {
    !superseded(ticket) && crate::launch_curtain::live_process_creation(pid) == Some(created)
}

#[cfg(windows)]
fn started_package(pid: u32, declined: bool, owner: isize, ticket: Option<PackageRequest>) -> Option<(u32, u64)> {
    let created = crate::launch_curtain::live_process_creation(pid)?;
    if superseded(ticket) { return None; }
    // Games have their own foreground handoff through the launch curtain.
    if declined && !matches!(ticket, Some(PackageRequest::Game(_))) {
        bring_started_app_forward(pid, created, owner, ticket);
    }
    Some((pid, created))
}

#[cfg(windows)]
fn package_window_matches(hwnd: windows_sys::Win32::Foundation::HWND, pid: u32) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindow, GetWindowLongW, IsWindowVisible,
        GWL_EXSTYLE, GW_OWNER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW};
    unsafe {
        if IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() { return false; }
        let host = window_owner(hwnd);
        if host == 0 || host == std::process::id() { return false; }
        let mut class = [0u16; 48];
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        if len == 0 || class[..len].iter().copied().eq("#32770".encode_utf16()) { return false; }
        if host != pid && (!class[..len].iter().copied().eq("ApplicationFrameWindow".encode_utf16())
            || hosted_by(hwnd, host) != Some(pid)) { return false; }
        if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 { return false; }
        let mut cloaked = 0u32;
        let result = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(), std::mem::size_of_val(&cloaked) as u32);
        result >= 0 && cloaked == 0
    }
}

#[cfg(windows)]
fn package_window(pid: u32) -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows;
    struct Search { pid: u32, candidate: Option<HWND> }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        let search = &mut *(param as *mut Search);
        if package_window_matches(hwnd, search.pid) && search.candidate.replace(hwnd).is_some() {
            return 0; // A second plausible window means the activation target is ambiguous.
        }
        1
    }
    let mut search = Search { pid, candidate: None };
    if unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) } == 0 { return None; }
    search.candidate
}

/// Andrea, 14 Dec: WhatsApp, started from Aster, opened behind it (log: «packaged app foreground delegation
/// declined»): Windows had not let Aster hand the front to the app. When that happens, the app's window is
/// brought forward as soon as it exists, as long as Aster is still the window in front.
#[cfg(windows)]
fn bring_started_app_forward(pid: u32, created: u64, owner: isize, ticket: Option<PackageRequest>) {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    std::thread::spawn(move || {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(150));
            if !current_package_process(ticket, pid, created) { return; }
            let front = unsafe { GetForegroundWindow() };
            if front.is_null() || front as isize != owner || window_owner(front) != std::process::id()
                || crate::guide::presented() || !crate::app_controller::input_desktop_matches() { return; }
            if let Some(window) = package_window(pid) {
                if !package_window_matches(window, pid) || !current_package_process(ticket, pid, created)
                    || crate::guide::presented() || !crate::app_controller::input_desktop_matches()
                    || unsafe { GetForegroundWindow() } != front { return; }
                let taken = focus_window_firmly(window);
                crate::log::info(&format!("launch: the started app's window was brought forward ({})", if taken { "accepted" } else { "refused" }));
                return;
            }
        }
    });
}

// Only readiness work is repeatable. An error after dispatch can refer to an
// already running (or already crashed) process. Never follow it with ShellExecute.
#[cfg(windows)]
fn dispatch_uwp<T>(
    current: impl Fn() -> bool,
    prepare: impl FnOnce() -> Result<(), String>,
    ready: impl FnOnce() -> bool,
    dispatch: impl FnOnce() -> Result<T, String>,
) -> Result<Option<T>, String> {
    if !current() { return Ok(None); }
    let prepared = prepare();
    if !current() { return Ok(None); }
    prepared?;
    if !ready() { return Err("The Windows desktop changed during game preparation".into()); }
    if !current() { return Ok(None); }
    let sent = dispatch();
    if !current() { return Ok(None); }
    sent.map(Some)
}

#[cfg(all(test, windows))]
#[test]
fn uwp_dispatch_never_repeats_a_failed_or_superseded_launch() {
    use std::cell::Cell;
    for cancel_at in 0..=4 {
        let phase = Cell::new(0);
        let sent = Cell::new(0);
        let result: Result<Option<u32>, _> = dispatch_uwp(
            || phase.get() != cancel_at,
            || { phase.set(1); Ok(()) },
            || { phase.set(2); true },
            || { phase.set(3); sent.set(sent.get() + 1); Err("late failure".into()) },
        );
        assert_eq!(sent.get(), if cancel_at >= 3 { 1 } else { 0 });
        if cancel_at == 4 { assert_eq!(result, Err("late failure".into())); }
        else { assert_eq!(result, Ok(None)); }
    }
    assert!(dispatch_uwp::<u32>(|| true, || Ok(()), || false, || panic!()).is_err());
    assert!(dispatch_uwp::<u32>(|| true, || Err("shell".into()), || true, || panic!()).is_err());
    assert_eq!(dispatch_uwp(|| true, || Ok(()), || true, || Ok(42)), Ok(Some(42)));
}

/// Activate the package through Windows itself. This preserves the package identity,
/// licensing and Games Services bootstrap when Aster starts without Explorer.
#[cfg(windows)]
fn activate_package(aumid: &str, owner: isize, ticket: Option<PackageRequest>) -> Result<(u32, bool), String> {
    activate_package_checked(aumid, owner, ticket, false)
}

#[cfg(windows)]
fn activate_package_checked(aumid: &str, owner: isize, ticket: Option<PackageRequest>, prepared: bool) -> Result<(u32, bool), String> {
    let id: Vec<u16> = aumid.encode_utf16().chain([0]).collect();
    let (sender, reply) = std::sync::mpsc::sync_channel(1);
    let lease = crate::gaming_mode::PackageLease::begin();
    std::thread::spawn(move || {
        let result = activate_on_com_thread(id, owner, ticket, prepared);
        if let Ok((pid, _)) = result { lease.activated(pid); }
        let _ = sender.send(result);
    });
    wait_for_package(&reply, || superseded(ticket))?
}

#[cfg(windows)]
fn wait_for_package<T>(reply: &std::sync::mpsc::Receiver<T>, superseded: impl Fn() -> bool) -> Result<T, String> {
    use std::sync::mpsc::RecvTimeoutError;
    loop {
        if superseded() { return Err("Package activation superseded".into()); }
        match reply.recv_timeout(Duration::from_millis(150)) {
            Ok(value) if !superseded() => return Ok(value),
            Ok(_) => return Err("Package activation superseded".into()),
            Err(RecvTimeoutError::Disconnected) => return Err("Packaged app activation thread failed".into()),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(all(test, windows))]
#[test]
fn package_request_separates_app_and_game_tickets_during_activation() {
    use PackageRequest::{App, Game};
    let active = |request: PackageRequest, pending| request.check(|s| s == 7, |s| s == 8, pending);
    assert!(active(Game(7), 8));
    assert!(!active(Game(8), 8));
    assert!(!active(App(7), 7));
    assert!(active(App(8), 8));
    // A new launch can cancel delayed app work before a new return ticket exists.
    assert!(!active(App(8), 0));
    assert!(!active(App(8), 9));
    assert!(active(Game(7), 0));
    assert!(!superseded(None));
}

#[cfg(all(test, windows))]
#[test]
fn package_request_never_refocuses_a_reused_pid() {
    let pid = std::process::id();
    let (_, created) = started_package(pid, false, 0, None).expect("current test process");
    assert!(current_package_process(None, pid, created));
    assert!(!current_package_process(None, pid, created.wrapping_add(1)));
    assert!(!current_package_process(Some(PackageRequest::App(0)), pid, created));
}

#[cfg(all(test, windows))]
#[test]
fn package_wait_discards_even_a_ready_reply_after_a_new_launch() {
    use std::sync::mpsc::channel;
    let (sender, reply) = channel();
    sender.send(42).unwrap();
    let replaced = std::cell::Cell::new(false);
    assert!(wait_for_package(&reply, || replaced.replace(true)).is_err());
    sender.send(48).unwrap();
    assert_eq!(wait_for_package(&reply, || false), Ok(48));
    assert!(wait_for_package(&reply, || true).is_err());
    drop(sender);
    assert!(wait_for_package(&reply, || false).is_err());
}

#[cfg(windows)]
fn activate_on_com_thread(id: Vec<u16>, owner: isize, ticket: Option<PackageRequest>, prepared: bool) -> Result<(u32, bool), String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Com::{CoAllowSetForegroundWindow, CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{ApplicationActivationManager, IApplicationActivationManager, AO_NONE};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    unsafe {
        let mut declined = false;
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().map_err(|error| error.to_string())?;
        let result = (|| {
            let manager: IApplicationActivationManager = CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
            // The activation manager is a COM server. It can activate the game in
            // the foreground on behalf of the Aster window that received Play.
            if !superseded(ticket) && owner != 0 && window_owner(owner as _) == std::process::id()
                && !crate::guide::presented() && crate::app_controller::input_desktop_matches()
                && GetForegroundWindow() as isize == owner
            {
                match CoAllowSetForegroundWindow(&manager, None) {
                    Ok(()) => crate::log::info("packaged app foreground delegation accepted"),
                    Err(error) => {
                        crate::log::info(&format!("packaged app foreground delegation declined ({})", error.code()));
                        declined = true;
                    }
                }
            }
            if (prepared && (!crate::gaming_mode::active() || !crate::shell_mode::game_desktop(true))) || superseded(ticket) { return Err(windows::core::Error::from_hresult(windows::core::HRESULT(0x800704C7u32 as i32))); }
            manager.ActivateApplication(PCWSTR(id.as_ptr()), PCWSTR::null(), AO_NONE).map(|pid| (pid, declined))
        })();
        CoUninitialize();
        result.map_err(|error| format!("Windows couldn't activate the installed app ({}).", error.code()))
    }
}

/// ShellExecute on its own COM-initialised thread: shell: URIs and protocol handlers need COM.
#[cfg(windows)]
fn shell_execute(verb: &str, uri: &str, owner: isize) -> Result<(), String> {
    shell_execute_show(verb, uri, owner, windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL, None)
}

#[cfg(windows)]
pub(crate) fn open_startup_program(path: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWMINNOACTIVE;
    shell_execute_show("open", path, 0, SW_SHOWMINNOACTIVE, Path::new(path).parent().and_then(Path::to_str))
}

#[cfg(windows)]
fn shell_execute_show(verb: &str, uri: &str, owner: isize, show: i32, directory: Option<&str>) -> Result<(), String> {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
    use windows_sys::Win32::UI::Shell::ShellExecuteW;

    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, file, directory) = (wide(verb), wide(uri), directory.map(wide));
    let code = std::thread::spawn(move || unsafe {
        let initialized = CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
        let directory = directory.as_ref().map_or(std::ptr::null(), |folder| folder.as_ptr());
        let r = ShellExecuteW(owner as HWND, verb.as_ptr(), file.as_ptr(), std::ptr::null(), directory, show);
        if initialized >= 0 { CoUninitialize(); }
        r as isize
    })
    .join()
    .map_err(|_| "ShellExecute panicked".to_string())?;
    // Values above 32 mean success.
    if code > 32 {
        Ok(())
    } else {
        Err(format!("Windows couldn't open {uri} (code {code})"))
    }
}

#[cfg(windows)]
fn open_uri(uri: &str) -> Result<(), String> {
    if package_aumid(uri).is_some() { return open_uri_process(uri, 0, true).map(|_| ()); }
    shell_execute("open", uri, 0)
}

/// What a shortcut to a program runs: the program, with its arguments as written and its working
/// folder. None for any other file, for a program that isn't there any more (the shell may find
/// where it went) and for a shortcut set to run as administrator: the shell handles those.
#[cfg(windows)]
pub(crate) fn shortcut_command(uri: &str, allow_web_shortcut: bool) -> Option<std::process::Command> {
    use std::os::windows::process::CommandExt;
    if !uri.to_lowercase().ends_with(".lnk") {
        return None;
    }
    let link = crate::pick::shortcut(uri)?;
    if !allow_web_shortcut && crate::apps::is_web_shortcut(Some(&link.target), Some(&link.arguments)) { return None; }
    let exe = Path::new(&link.target);
    if link.elevated || !exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) || !exe.is_file() {
        return None;
    }
    let mut cmd = std::process::Command::new(exe);
    if !link.arguments.trim().is_empty() {
        cmd.raw_arg(&link.arguments);
    }
    let dir = Some(PathBuf::from(&link.working_dir)).filter(|d| d.is_dir()).or_else(|| exe.parent().map(Path::to_path_buf));
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    Some(cmd)
}

#[cfg(not(windows))]
pub(crate) fn shortcut_command(_uri: &str, _allow_web_shortcut: bool) -> Option<std::process::Command> {
    None
}

#[cfg(not(windows))]
fn open_uri(uri: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(not(target_os = "macos"))]
    let cmd = "xdg-open";
    std::process::Command::new(cmd).arg(uri).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_foreground_is_retried_with_growing_waits_and_then_given_up() {
        let ms = Duration::from_millis;
        assert!(!focus_recovery_due(ms(1400), 0));
        assert!(focus_recovery_due(ms(1500), 0));
        assert!(!focus_recovery_due(ms(2000), 1));
        assert!(focus_recovery_due(ms(3000), 1));
        assert!(focus_recovery_due(ms(4500), 2));
        assert!(!focus_recovery_due(ms(60_000), 3));
    }

    #[cfg(windows)]
    #[test]
    fn cloud_return_never_relaunches_a_detected_game_or_focuses_a_superseded_one() {
        assert_eq!(skip_reason(true, false), None);
        assert_eq!(skip_reason(true, true), Some(SkippedLaunch::Running));
        assert_eq!(skip_reason(false, false), Some(SkippedLaunch::Superseded));
        assert_eq!(skip_reason(false, true), Some(SkippedLaunch::Superseded));
        assert_eq!(serde_json::to_string(&SkippedLaunch::Superseded).unwrap(), r#""superseded""#);
        assert_eq!(serde_json::to_string(&SkippedLaunch::Running).unwrap(), r#""running""#);
    }

    #[cfg(windows)]
    #[test]
    fn only_a_pending_game_with_a_pid_can_own_foreground_before_the_first_scan() {
        let at = Instant::now();
        let mut launch = Pending {
            id: "xbox:game".into(), at, requested_at: at, pid: None, trackable: true,
            spawned_process: None, requires_emulator_surface: false, check_desktop_root: false, direct_exit_process: None,
            checking_emulator_dialog: false,
        };
        assert_eq!(pending_game_pid(&launch), None);
        launch.pid = Some(88);
        assert_eq!(pending_game_pid(&launch), Some(88));
        launch.id = "app:browser".into();
        assert_eq!(pending_game_pid(&launch), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_retired_helper_does_not_match_another_use_of_its_pid() {
        let pid = 1234;
        let retired = HashMap::from([(pid, 500)]);
        assert!(recorded_process_matches(retired.get(&pid).copied(), Some(500)));
        assert!(!recorded_process_matches(retired.get(&pid).copied(), Some(501)));
        assert!(!recorded_process_matches(retired.get(&pid).copied(), None));
        assert!(!recorded_process_matches(retired.get(&(pid + 1)).copied(), None));
    }

    fn ids(running: &[Running]) -> Vec<(&str, bool)> {
        running.iter().map(|r| (r.id.as_str(), r.detected)).collect()
    }

    fn eden(id: &str, window: bool) -> Target {
        Target { id: id.into(), dir: None, exes: vec!["eden.exe".into()], exact_exe: None, window }
    }

    #[test]
    fn a_launch_claims_its_process_from_other_shortcuts_to_the_same_emulator() {
        let targets = [eden("app:eden", true), eden("custom:kirby", false), eden("custom:mario", false)];
        let matched: Vec<&Target> = targets.iter().collect();
        // Eden on the Apps tab runs along with the game.
        assert_eq!(owners_of(&matched, Some("custom:mario"), None), ["custom:mario", "app:eden"]);
        // Eden opened by itself isn't any of its games.
        assert_eq!(owners_of(&matched, Some("app:eden"), None), ["app:eden"]);
        // External launches of a shared emulator identify its app, not one of its games.
        assert_eq!(owners_of(&matched, None, None), ["app:eden"]);
        assert!(owners_of(&matched[1..], None, None).is_empty());
    }

    #[test]
    fn a_launch_claims_its_process_even_when_nothing_else_knows_it() {
        // A game added by hand whose program couldn't be told: only the launch knows its process.
        assert_eq!(owners_of(&[], Some("custom:x"), None), ["custom:x"]);
        assert!(owners_of(&[], None, None).is_empty());
    }

    #[test]
    fn external_game_process_uses_its_own_install_directory() {
        let mut alpha = eden("steam:alpha", false);
        alpha.dir = Some(normalize_dir(r"C:\Games\Alpha"));
        let mut beta = eden("gog:beta", false);
        beta.dir = Some(normalize_dir(r"C:\Games\Beta"));
        let matched = [&alpha, &beta];
        assert_eq!(owners_of(&matched, None, Some(r"c:\games\beta\eden.exe")), ["gog:beta"]);
        assert!(owners_of(&matched, None, Some(r"c:\tools\eden.exe")).is_empty());
        assert!(owners_of(&matched, None, None).is_empty());
        beta.dir = alpha.dir.clone();
        assert!(owners_of(&[&alpha, &beta], None, Some(r"c:\games\alpha\eden.exe")).is_empty());
    }

    #[test]
    fn live_checkpoints_only_credit_new_game_minutes() {
        let mut session = Session { since: Instant::now(), started_at: 1, playtime_target: None,
            misses: 0, credited_minutes: 0, game: true, launched_at: None };
        assert_eq!(session.uncredited_minutes(59, false), 0);
        assert_eq!(session.uncredited_minutes(121, false), 2);
        session.credited_minutes = 2;
        assert_eq!(session.uncredited_minutes(124, true), 0);
        assert_eq!(session.uncredited_minutes(150, true), 1);
        session.game = false;
        assert_eq!(session.uncredited_minutes(3600, true), 0);
    }

    #[test]
    fn desktop_setup_waits_for_a_game_and_does_not_rescan_a_confirmed_session() {
        // A newly spawned child, wizard alone, then a game window in the same process.
        assert!(defer_desktop_candidate(true, false, false, || false));
        assert!(defer_desktop_candidate(true, true, false, || false));
        assert!(!defer_desktop_candidate(true, true, false, || true));
        assert!(!defer_desktop_candidate(true, false, false, || true));
        assert!(!defer_desktop_candidate(false, false, false, || panic!("unrelated process")));
        assert!(!defer_desktop_candidate(true, false, true, || panic!("already in game")));
        assert!(defer_desktop_candidate(false, true, true, || panic!("separate setup")));
        assert!(!defer_desktop_candidate(false, true, false, || true));
    }

    #[test]
    fn a_completed_spawn_preserves_its_request_identity() {
        let id = "custom:folder-game";
        let old_request = Instant::now() - Duration::from_secs(1);
        let current_request = Instant::now();
        let mut pending = Some(Pending {
            id: id.into(), at: old_request, requested_at: current_request, pid: None, trackable: false,
            #[cfg(windows)]
            spawned_process: None,
            #[cfg(windows)]
            requires_emulator_surface: false,
            #[cfg(windows)]
            check_desktop_root: false,
            #[cfg(windows)]
            checking_emulator_dialog: false,
            #[cfg(windows)]
            direct_exit_process: None,
        });
        started_as(&mut pending, id, old_request, Some(101), true);
        gave_up(&mut pending, id, old_request, None);
        assert_eq!(pending.as_ref().unwrap().pid, None);
        started_as(&mut pending, id, current_request, Some(202), true);
        let pending = pending.unwrap();
        assert_eq!(pending.requested_at, current_request);
        assert!(pending.at >= current_request && pending.trackable);
        assert_eq!(pending.pid, Some(202));
    }

    #[cfg(windows)]
    #[test]
    fn borderless_follows_the_launched_game_past_its_bootstrap() {
        let id = "steam:2513280";
        let mut session = Session { since: Instant::now(), started_at: 1, playtime_target: None,
            misses: 0, credited_minutes: 0, game: true, launched_at: Some(Instant::now()) };
        assert!(managed_game_frame(id, Some(id), None));
        assert!(managed_game_frame(id, None, Some(&session)));
        session.launched_at = None;
        assert!(!managed_game_frame(id, None, Some(&session)));
        assert!(!managed_game_frame(id, Some("steam:999"), None));
    }

    #[cfg(windows)]
    #[test]
    fn a_shortcut_runs_its_program_in_its_folder() {
        let dir = std::env::temp_dir().join(format!("aster-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = std::env::current_exe().unwrap();
        let lnk = dir.join("Kirby’s Return to Dream Land Deluxe.lnk");
        crate::pick::tests::save(&lnk, exe.to_str().unwrap(), r#"-f -g "C:/ROMS\Kirby’s.xci""#, dir.to_str().unwrap());
        let cmd = shortcut_command(lnk.to_str().unwrap(), true);
        let gone = dir.join("gone.lnk");
        crate::pick::tests::save(&gone, &dir.join("gone.exe").to_string_lossy(), "", "");
        let to_missing = shortcut_command(gone.to_str().unwrap(), true);
        std::fs::remove_dir_all(&dir).unwrap();
        let cmd = cmd.unwrap();
        assert_eq!((cmd.get_program(), cmd.get_current_dir()), (exe.as_os_str(), Some(dir.as_path())));
        // A program that isn't there any more is left to the shell.
        assert!(to_missing.is_none());
        assert!(shortcut_command("steam://rungameid/1", true).is_none());
    }

    #[test]
    fn a_second_game_runs_beside_the_first() {
        let mut running = Vec::new();
        launched(&mut running, "a", 100);
        detected(&mut running, "a", 130);
        launched(&mut running, "b", 200);
        detected(&mut running, "b", 210);
        assert_eq!(ids(&running), [("a", true), ("b", true)]);
        // A launch from Aster counts from when it was started, not when its process showed up.
        assert_eq!(running.iter().map(|r| r.started_at).collect::<Vec<_>>(), [100, 200]);
    }

    #[test]
    fn a_new_launch_drops_one_that_never_started() {
        let mut running = Vec::new();
        detected(&mut running, "a", 100);
        launched(&mut running, "b", 200);
        launched(&mut running, "c", 300);
        assert_eq!(ids(&running), [("a", true), ("c", false)]);
        // Launching a game that's already running doesn't add it twice.
        launched(&mut running, "a", 400);
        assert_eq!(ids(&running), [("a", true)]);
    }

    #[test]
    fn a_game_started_outside_aster_joins_the_list() {
        let mut running = Vec::new();
        launched(&mut running, "a", 100);
        detected(&mut running, "b", 150);
        assert_eq!(ids(&running), [("a", false), ("b", true)]);
    }

    fn app(launch: Launch) -> Game {
        let mut g = Game::new("custom", "x", "X", launch);
        g.kind = Some("app".into());
        g
    }

    #[test]
    fn an_apps_window_is_known_by_its_program() {
        let mut spotify = app(Launch::Uri { uri: "shell:AppsFolder\\Spotify".into() });
        spotify.install_dir = Some(r"C:\Users\p\AppData\Roaming\Spotify".into());
        spotify.exe_names = vec!["Spotify.exe".into()];
        let t = app_target(&spotify).unwrap();
        assert!(matches_exe(&t, Some(r"C:\Users\p\AppData\Roaming\Spotify\Spotify.exe"), "Spotify.exe"));
        assert!(matches_exe(&t, None, "spotify.exe"));
        assert!(!matches_exe(&t, Some(r"C:\Users\p\AppData\Roaming\SpotifyHelper\helper.exe"), "helper.exe"));
    }

    #[test]
    fn a_site_is_known_by_the_browser_it_opens_in() {
        let edge = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe";
        let mut youtube = app(Launch::Exe { path: edge.into(), args: vec!["--app=https://www.youtube.com".into()], cwd: None });
        youtube.site = Some("youtube.com".into());
        let t = app_target(&youtube).unwrap();
        assert!(matches_exe(&t, Some(edge), "msedge.exe"));
        // Without a browser of its own, a site leaves nothing to know it by.
        let mut by_uri = app(Launch::Uri { uri: "https://www.youtube.com".into() });
        by_uri.site = Some("youtube.com".into());
        assert!(app_target(&by_uri).is_none());
    }

    #[test]
    #[cfg(windows)]
    fn close_selects_one_session_when_instances_share_an_executable() {
        // Both candidates matched the same executable path. Only one was launched by Aster.
        let unrelated = crate::audio_devices::GameProcess { pid: 24, created: 100 };
        let child = crate::audio_devices::GameProcess { pid: 25, created: 101 };
        let renderer = crate::audio_devices::GameProcess { pid: 26, created: 102 };
        let same_executable = [unrelated, child];
        assert!(select_close_process(None, None, Some(child), true, same_executable.into_iter()) == Some(child));
        assert!(select_close_process(Some(unrelated), None, Some(child), true, same_executable.into_iter()) == Some(child));
        assert!(select_close_process(Some(renderer), Some(child.pid), Some(child), true, same_executable.into_iter()) == Some(renderer));
        assert!(select_close_process(None, None, None, true, [unrelated].into_iter()).is_none());
        assert!(select_close_process(None, None, None, false, same_executable.into_iter()).is_none());
        assert!(select_close_process(None, None, None, false, [unrelated].into_iter()) == Some(unrelated));
    }

    #[test]
    fn terminates_a_process() {
        #[cfg(windows)]
        let mut child = std::process::Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        #[cfg(not(windows))]
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let mut sys = System::new();
        refresh(&mut sys);
        assert_eq!(terminate(&sys, child.id()), Ok(()));
        assert!(!child.wait().unwrap().success());
    }
}
