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
#[path = "launcher_signals.rs"]
mod signals;

#[cfg(all(test, windows))]
mod game_dialog_private_test;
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
    /// Seconds the PC has slept since then: not time played.
    pub asleep: i64,
}

/// The PC is awake again with these open: the time shown for them leaves the sleep out.
pub(crate) fn slept(app: &AppHandle, asleep: Duration) {
    let state = app.state::<AppState>();
    let rows = {
        let mut running = state.running.lock().unwrap_or_else(|e| e.into_inner());
        for row in running.iter_mut() { row.asleep += asleep.as_secs() as i64; }
        running.clone()
    };
    if !rows.is_empty() { let _ = app.emit("aster-slept", rows); }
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
    exit_code: Option<u32>,
    surface_confirmed: bool,
}

#[cfg(windows)]
static GAME_EXITS: LazyLock<Mutex<HashMap<String, GameExitWatch>>> = LazyLock::new(Default::default);
#[cfg(windows)]
static TRACKER_THREAD: OnceLock<std::thread::Thread> = OnceLock::new();

// A completed launch curtain no longer has a ticket. Match only a live,
// confirmed renderer or its panel, never the most recently played game.
#[cfg(windows)]
pub(crate) fn diagnostic_game_start() -> Result<Option<Instant>, ()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let window = unsafe { GetForegroundWindow() };
    let pid = window_owner(window);
    // A blur may briefly leave no foreground HWND. Keep the panel's bound
    // renderer as evidence, but never override a conflicting live renderer.
    let panel = crate::guide::diagnostic_panel_game()?;
    let matched = {
        let watches = GAME_EXITS.try_lock().map_err(|_| ())?;
        match_live_game(watches.values(), pid, panel)?
    };
    if let Some((_, process)) = matched {
        if crate::launch_curtain::live_process_creation(process.pid) != Some(process.created) { return Err(()); }
    }
    if unsafe { GetForegroundWindow() } != window || window_owner(window) != pid
        || crate::guide::diagnostic_panel_game()? != panel { return Err(()); }
    Ok(matched.map(|(start, _)| start))
}

#[cfg(windows)]
#[test]
fn post_launch_timeline_requires_a_single_live_renderer() {
    use crate::audio_devices::GameProcess;
    let now = Instant::now();
    let game = GameProcess { pid: 40, created: 12 };
    let watch = || GameExitWatch { hosted: None, launched_at: now, process: game,
        exited_at: None, exit_code: None, surface_confirmed: true };
    let mut entry = watch();
    let find = |row: &GameExitWatch, pid, panel| match_live_game(std::iter::once(row), pid, panel).ok().flatten().map(|p| p.0);
    assert_eq!(find(&entry, 40, None), Some(now));
    assert_eq!(find(&entry, 50, None), None);
    assert_eq!(find(&entry, 50, Some(game)), Some(now));
    assert_eq!(find(&entry, 50, Some(GameProcess { pid: 40, created: 13 })), None);
    assert!(match_live_game([&entry, &watch()].into_iter(), 40, None).is_err());
    assert_eq!(find(&entry, 0, Some(game)), Some(now));
    let other = GameExitWatch { process: GameProcess { pid: 70, created: 13 }, ..watch() };
    assert!(match_live_game([&entry, &other].into_iter(), 70, Some(game)).is_err());
    assert!(match_live_game([&other].into_iter(), 70, Some(game)).is_err());
    assert!(match_live_game([&entry].into_iter(), 50, None).unwrap().is_none());
    entry.surface_confirmed = false;
    assert_eq!(find(&entry, 40, None), None);
    entry.surface_confirmed = true;
    entry.exited_at = Some(now);
    assert_eq!(find(&entry, 40, None), None);
}

#[cfg(windows)]
fn match_live_game<'a>(watches: impl Iterator<Item = &'a GameExitWatch>, pid: u32,
    panel: Option<crate::audio_devices::GameProcess>) -> Result<Option<(Instant, crate::audio_devices::GameProcess)>, ()> {
    let mut matching = watches.filter(|w| w.surface_confirmed && w.exited_at.is_none()
        && (w.process.pid == pid || panel == Some(w.process)));
    let Some(game) = matching.next() else { return Ok(None) };
    if matching.next().is_some() || panel.is_some_and(|p| p != game.process) { return Err(()); }
    Ok(Some((game.launched_at, game.process)))
}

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
        process: crate::audio_devices::GameProcess { pid, created: 24 }, exited_at: None, exit_code: None, surface_confirmed: true };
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

// A renderer behind Home may exit before the reveal. Reuse its process
// handle if it is later presented, without handing it the controller yet.
#[cfg(windows)]
pub(crate) fn observe_pending_renderer(id: &str, launched_at: Instant, process: crate::audio_devices::GameProcess) {
    watch_process_exit(id, launched_at, process, false);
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
                    if surface_confirmed && still_running {
                        crate::dualsense_xbox::confirm(id, launched_at, process);
                        crate::exit_cover::follow(id, process);
                    }
                    if restore { game_return::game_exited(id, launched_at); }
                    return;
                }
                if !surface_confirmed || (watch.surface_confirmed && watch.exited_at.is_none()) { return; }
            }
        }
        watches.insert(id.to_owned(), GameExitWatch { hosted: None, launched_at, process, exited_at: None, exit_code: None, surface_confirmed });
    }
    if surface_confirmed {
        crate::dualsense_xbox::confirm(id, launched_at, process);
        // Its quit (a window leaving fullscreen before it closes) is hidden under a cover.
        crate::exit_cover::follow(id, process);
    }
    let id = id.to_owned();
    let _ = std::thread::Builder::new().name("Aster game exit".into()).spawn(move || {
        let Some(exit) = crate::launch_curtain::game_exit(process.pid, process.created) else { return; };
        let mut watches = GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(watch) = watches.get_mut(&id).filter(|watch| watch.launched_at == launched_at && watch.process == process)
            else { return; };
        watch.exited_at = Some(Instant::now());
        watch.exit_code = exit.code;
        let surface_confirmed = watch.surface_confirmed;
        drop(watches);
        let code = exit.code.map(|value| value.to_string()).unwrap_or_else(|| "unknown".into());
        crate::log::info(&format!("game process exited {id} pid={} surface_confirmed={surface_confirmed} exit_code={code}", process.pid));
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

/// Whether the exited process of this launch was the game's confirmed window.
#[cfg(windows)]
fn observed_exit_confirmed(id: &str, launched_at: Option<Instant>) -> bool {
    GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner()).get(id).filter(|watch| Some(watch.launched_at) == launched_at)
        .is_some_and(|watch| watch.exited_at.is_some() && watch.surface_confirmed)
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

/// A running game: when Aster launched it (now, for one started elsewhere) and its window's process, once known.
#[cfg(windows)]
pub(crate) fn live_game(id: &str) -> Option<(Instant, Option<crate::audio_devices::GameProcess>)> {
    let watched = GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner()).get(id).filter(|watch| watch.exited_at.is_none())
        .map(|watch| (watch.launched_at, watch.surface_confirmed.then_some(watch.process)));
    watched.or_else(|| (!game_audio_processes(id).is_empty()).then(|| (Instant::now(), None)))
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

/// The player's choice as it is now, not as it was at the launch: it also counts for a game that is already running.
pub(crate) fn compositor_off_now(app: &AppHandle, id: &str) -> bool { compositor_choice(app, id) == Some(true) }

/// None where the player has chosen nothing: a «no» or a «yes» of theirs is worth more than anything Aster thinks.
pub(crate) fn compositor_choice(app: &AppHandle, id: &str) -> Option<bool> {
    app.state::<AppState>().user.lock().unwrap_or_else(|error| error.into_inner()).settings.aster.as_ref()
        .and_then(|prefs| prefs.get("gameCompositorOff")).and_then(|games| games.get(id))
        .and_then(serde_json::Value::as_bool)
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

/// The game this window belongs to, an emulator's own window included. `confirmed_foreground_game` needs the game's
/// folder or program, which an emulated game does not have, and refuses all of those.
#[cfg(windows)]
pub(crate) fn game_of_window(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<String> {
    foreground_game_pid(hwnd).and_then(window_game_id)
}

/// The game being played: the one in front, a dialog of its own included. With one of Aster's screens in front, the
/// one being launched, or the one under the panel; with neither, the only one open.
#[cfg(windows)]
pub(crate) fn game_in_play(front: windows_sys::Win32::Foundation::HWND) -> Option<String> {
    let owner = window_owner(front);
    let game = |hwnd, owner| game_of_window(hwnd).or_else(|| window_game_id(owner)).filter(|id| !id.starts_with("app:"));
    // Windows puts a window of its own, «Ghost», in place of one that no longer answers: it says nothing of whose it is.
    if owner != std::process::id() && !window_class_is(front, "Ghost") { return game(front, owner); }
    if owner == std::process::id() {
        if let Some((id, _)) = crate::launch_curtain::covered() { return Some(id).filter(|id| !id.starts_with("app:")); }
        if let Some(behind) = crate::guide::presented_window() {
            let behind = behind as windows_sys::Win32::Foundation::HWND;
            let owner = window_owner(behind);
            if owner != 0 && owner != std::process::id() && !window_class_is(behind, "Ghost") { return game(behind, owner); }
        }
    }
    let games = GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|e| e.into_inner());
    let mut open = games.iter().filter(|(id, processes)| !id.starts_with("app:") && !processes.is_empty()).map(|(id, _)| id);
    let game = open.next()?;
    open.next().is_none().then(|| game.clone())
}

/// The same, with the process that draws it: for a Windows app that is not the one its window belongs to.
#[cfg(windows)]
pub(crate) fn game_and_pid(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<(String, u32)> {
    let pid = foreground_game_pid(hwnd)?;
    Some((window_game_id(pid)?, pid))
}

/// The game the player has in front now: its window, and the process that draws it.
#[cfg(windows)]
pub(crate) fn game_in_front() -> Option<(isize, crate::audio_devices::GameProcess)> {
    let window = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    let (_, pid) = game_and_pid(window).filter(|(id, _)| !id.starts_with("app:"))?;
    Some((window as isize, crate::audio_devices::GameProcess { pid, created: crate::launch_curtain::live_process_creation(pid)? }))
}

/// A hidden or cloaked window of another program (NVIDIA's service windows, YASB #699) holding the foreground: the
/// player sees nothing of it.
#[cfg(windows)]
fn unseen_in_front(front: windows_sys::Win32::Foundation::HWND) -> bool {
    let owner = window_owner(front);
    owner != 0 && owner != std::process::id()
        && crate::window_dashboard::front_facts(front, false).is_some_and(|facts| !crate::window_dashboard::seen_by_player(facts))
}

/// With the desktop or nothing in front, this game comes back there: whether it did. `None`: there is nothing to give
/// back, because something is in front already or the game is gone.
#[cfg(windows)]
pub(crate) fn give_front_back(window: isize, game: crate::audio_devices::GameProcess) -> Option<bool> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let front = unsafe { GetForegroundWindow() };
    if !front.is_null() && !game_return::desktop_in_front() && !unseen_in_front(front) || crate::guide::presented() || crate::launch_curtain::covering_main() { return None; }
    if crate::launch_curtain::live_process_creation(game.pid) != Some(game.created) {
        crate::log::info(&format!("power: game pid={} did not come through the sleep", game.pid));
        return None;
    }
    let window = window as windows_sys::Win32::Foundation::HWND;
    // Some games make their window again when the screen comes back.
    let window = if game_and_pid(window).is_some_and(|(_, pid)| pid == game.pid) { window } else { main_windows(&[game.pid]).into_iter().next()? };
    Some(focus_window_firmly(window) && unsafe { GetForegroundWindow() } == window)
}

#[cfg(windows)]
fn has_game_processes() -> bool {
    !GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// A game is running, not only an app.
#[cfg(windows)]
pub(crate) fn game_running() -> bool {
    GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(id, processes)| !id.starts_with("app:") && !processes.is_empty())
}

/// The processes that show the open games. One still starting is left out, and so are the apps.
#[cfg(windows)]
pub(crate) fn open_game_processes() -> Vec<crate::audio_devices::GameProcess> {
    let games: Vec<_> = GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|e| e.into_inner()).iter()
        .filter(|(id, _)| !id.starts_with("app:")).map(|(id, processes)| (id.clone(), processes.clone())).collect();
    let mut open: Vec<crate::audio_devices::GameProcess> = Vec::new();
    for (_, processes) in games.into_iter().filter(|(id, _)| !crate::launch_curtain::watching(id)) {
        let pids: Vec<u32> = processes.iter().map(|process| process.pid).collect();
        let mut shown: HashSet<u32> = main_windows(&pids).into_iter().map(window_owner).collect();
        // A Store game shows itself in a window of Windows' own.
        if shown.is_empty() { shown.extend(hosted_frame(&pids).and_then(|frame| hosted_by(frame, window_owner(frame)))); }
        for process in processes { if shown.contains(&process.pid) && !open.contains(&process) { open.push(process); } }
    }
    open
}

/// The programs of the games still under their finestra d'avvio and of those at rest: their sound isn't to be changed now.
#[cfg(windows)]
pub(crate) fn games_without_sound() -> Vec<u32> {
    let games: Vec<_> = GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|e| e.into_inner()).iter()
        .map(|(id, processes)| (id.clone(), processes.clone())).collect();
    games.into_iter().flat_map(|(id, processes)| {
        let starting = crate::launch_curtain::watching(&id);
        processes.into_iter().map(|process| process.pid)
            .filter(move |&pid| starting || crate::panel_hold::holds(pid) || crate::sleep_rest::holds(pid))
    }).collect()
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

/// Several games of one recomp share a folder, which can't tell them apart. The one Aster started keeps the
/// programs that come later too, as when the recomp's own menu starts the game.
fn sharing(matched: &[&Target], started: impl Fn(&str) -> bool) -> Option<String> {
    matched.iter().find(|target| target.id.starts_with("recomp:") && started(&target.id)).map(|target| target.id.clone())
}

#[test]
fn games_of_one_recomp_belong_to_the_one_started() {
    let target = |id: &str| Target { id: id.into(), dir: Some(r"d:\recomps\pack\".into()), exes: vec![], exact_exe: None, window: false };
    let (one, two) = (target("recomp:pack--one"), target("recomp:pack--two"));
    let exe = Some(r"d:\recomps\pack\game.exe");
    assert!(owners_of(&[&one, &two], None, exe).is_empty());
    assert_eq!(owners_of(&[&one, &two], Some("recomp:pack--two"), exe), ["recomp:pack--two"]);
    assert_eq!(sharing(&[&one, &two], |id| id.ends_with("two")).as_deref(), Some("recomp:pack--two"));
    assert!(sharing(&[&one, &two], |_| false).is_none());
}

/// The processes the tracker last saw for a game, or the one Aster just started for it.
pub(crate) fn known_pids(id: &str) -> Option<HashSet<u32>> {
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

/// EA, Ubisoft, Rockstar and Steam may close a title and start it again before the real game
/// appears (RHI documents HDR and resolution coming back too early because of it). For this long
/// after Aster launched a game, a gap in its processes is taken as a relaunch, not as the end.
const RELAUNCH_WINDOW: Duration = Duration::from_secs(180);
/// Polls a game Aster launched may be missing inside that window: about 30 seconds.
const RELAUNCH_POLLS: u32 = 10;
/// While Steam still reports the game as running, its processes may be gone for up to a minute.
const STEAM_HOLD_POLLS: u32 = 20;

/// How many polls a session may miss before it ends. `launched_for` is how long after Aster's
/// launch request the processes went missing; `steam` is None for a game that is not Steam's,
/// otherwise whether Steam's RunningAppID still names it. For a Steam game Steam is the judge,
/// so a title refused at launch still ends at the usual pace and the launch window learns it.
fn missing_polls_allowed(running_for: Duration, launched_for: Option<Duration>, steam: Option<bool>) -> u32 {
    let base = polls_before_ending(running_for);
    match steam {
        Some(true) => base.max(STEAM_HOLD_POLLS),
        Some(false) => base,
        None if launched_for.is_some_and(|since| since < RELAUNCH_WINDOW) => base.max(RELAUNCH_POLLS),
        None => base,
    }
}

/// After a launched game's first process exits, the processes under its folder that were born
/// after that exit belong to the relaunch and keep the session; the older ones (a crash reporter,
/// a helper left behind) are retired as before. Each candidate is (pid, creation time).
#[cfg_attr(not(windows), allow(dead_code))]
fn split_relaunched(candidates: impl IntoIterator<Item = (u32, Option<u64>)>, exited_at: u64, relaunching: bool)
    -> (HashSet<u32>, HashSet<u32>) {
    let mut keep = HashSet::new();
    let mut retire = HashSet::new();
    for (pid, created) in candidates {
        if relaunching && created.is_some_and(|created| created > exited_at) { keep.insert(pid); } else { retire.insert(pid); }
    }
    (keep, retire)
}

/// A moment of this run as a Windows FILETIME, the unit process creation times are kept in.
#[cfg(windows)]
fn filetime_at(at: Instant) -> u64 {
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default()
        .saturating_sub(at.elapsed());
    (unix.as_secs() + 11_644_473_600) * 10_000_000 + u64::from(unix.subsec_nanos()) / 100
}

/// The Steam app id Steam says it is running right now, 0 for none.
#[cfg(windows)]
fn steam_running_app() -> Option<u32> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Valve\Steam").ok()
        .and_then(|key| key.get_value::<u32, _>("RunningAppID").ok())
}

#[test]
fn a_publisher_relaunch_does_not_end_the_session() {
    let young = Duration::from_secs(10);
    // Deathloop on Epic, 21 Dec: the processes were gone for three polls ten seconds in.
    assert_eq!(polls_before_ending(young), GRACE_POLLS);
    assert_eq!(missing_polls_allowed(young, Some(Duration::from_secs(34)), None), RELAUNCH_POLLS);
    // Started outside Aster: nothing says a relaunch is coming.
    assert_eq!(missing_polls_allowed(young, None, None), GRACE_POLLS);
    // Long after the launch the usual grace is back, and a game played for a while ends at once.
    assert_eq!(missing_polls_allowed(young, Some(RELAUNCH_WINDOW), None), GRACE_POLLS);
    assert_eq!(missing_polls_allowed(RESTART_WINDOW, Some(RELAUNCH_WINDOW), None), 1);
    // Steam: held while RunningAppID still names the game, the old pace once Steam lets it go.
    assert_eq!(missing_polls_allowed(young, Some(young), Some(true)), STEAM_HOLD_POLLS);
    assert_eq!(missing_polls_allowed(RESTART_WINDOW, None, Some(true)), STEAM_HOLD_POLLS);
    assert_eq!(missing_polls_allowed(young, Some(young), Some(false)), GRACE_POLLS);
    // A whole relaunch sequence, poll by poll: stub gone, nine empty polls, then the real game.
    let allowed = missing_polls_allowed(young, Some(Duration::from_secs(20)), None);
    assert!((1..=9).all(|misses| misses < allowed));
    assert!(30 / POLL.as_secs() as u32 <= allowed);
}

#[test]
fn processes_born_after_the_exit_belong_to_the_relaunch() {
    let exit = 1_000;
    let (keep, retire) = split_relaunched([(10, Some(900)), (11, Some(1_200)), (12, None)], exit, true);
    assert_eq!(keep, HashSet::from([11]));
    assert_eq!(retire, HashSet::from([10, 12]));
    // Outside the relaunch window every leftover is retired, as before.
    let (keep, retire) = split_relaunched([(10, Some(900)), (11, Some(1_200))], exit, false);
    assert!(keep.is_empty());
    assert_eq!(retire, HashSet::from([10, 11]));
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
pub(crate) fn resume_steam_launch(game: &Game, options: &[std::ffi::OsString], requested_at: Instant) -> Result<(), String> {
    let Launch::Uri { uri } = &game.launch else { return Err("Invalid Steam game".into()) };
    let id = crate::launch_arguments::steam_id(game, uri).ok_or("Invalid Steam game")?;
    if game.id != format!("steam:{id}") { return Err("Invalid Steam game".into()); }
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let launch = pending.as_mut().filter(|p| p.id == game.id && p.requested_at == requested_at)
        .ok_or("Launch expired")?;
    let client = crate::library::steam::steam_client().ok_or("Steam game unavailable")?;
    if options.is_empty() {
        crate::steam_update_client::open_silently(&client, uri)?;
    } else {
        let (mut command, _) = crate::launch_arguments::uri_command(game, uri)?.ok_or("Invalid Steam game")?;
        command.args(options);
        crate::steam_update_client::spawn_silently(&mut command)?;
    }
    launch.at = Instant::now();
    Ok(())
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

/// How an emulated game gets the Steam Controller. Always one way, and the other is shut.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SteamPadWay {
    /// The emulator reads it, sensors and motors included: no Xbox pad and no motion server.
    Own,
    /// An Xbox pad stands for it, and this emulator does not see the real one.
    Xbox,
    /// The emulator does not know it and another pad plays: it stays out.
    Out,
}

/// `reads`: the installed copy knows the pad. `others`: other pads are connected.
#[cfg(windows)]
fn steam_pad_way(preset: &str, reads: bool, others: bool, in_hand: bool) -> SteamPadWay {
    // Those whose settings Aster writes, by the pad's name, its GUID or its number.
    if reads && matches!(preset, "dolphin" | "eden" | "rpcs3" | "pcsx2" | "duckstation") { return SteamPadWay::Own; }
    // Azahar takes the first pad it finds: with two, nobody knows which.
    if !others || in_hand && preset != "azahar" { return SteamPadWay::Xbox; }
    // On the table: no Xbox pad comes before the one who plays.
    if reads { SteamPadWay::Own } else { SteamPadWay::Out }
}

#[cfg(all(test, windows))]
#[test]
fn an_emulator_never_sees_the_steam_controller_twice() {
    for preset in ["dolphin", "eden", "rpcs3", "pcsx2", "duckstation", "xemu", "xenia", "cemu", "azahar", "retroarch", ""] {
        for bits in 0..8 {
            let [reads, others, in_hand] = [1, 2, 4].map(|bit| bits & bit != 0);
            let way = steam_pad_way(preset, reads, others, in_hand);
            let (real, xbox) = (reads && way != SteamPadWay::Xbox, way == SteamPadWay::Xbox);
            // None only where the emulator does not know it and another pad plays.
            let none = !reads && others && (!in_hand || preset == "azahar");
            assert_eq!(usize::from(real) + usize::from(xbox), usize::from(!none), "{preset} {reads} {others} {in_hand}");
            assert_eq!(way == SteamPadWay::Out, none);
        }
    }
}

/// SDL reads this from the environment before anything a program sets, and leaves these pads alone. Only the 2026 ones:
/// the first Steam Controller stays as it is.
#[cfg(windows)]
fn without_steam_controller(theirs: Option<&str>) -> String {
    const OURS: &str = "0x28de/0x1302,0x28de/0x1303,0x28de/0x1304,0x28de/0x1305";
    theirs.filter(|list| !list.trim().is_empty()).map_or_else(|| OURS.to_owned(), |list| format!("{list},{OURS}"))
}

#[cfg(all(test, windows))]
#[test]
fn hiding_the_steam_controller_keeps_what_the_player_hides() {
    assert!(without_steam_controller(None).starts_with("0x28de/0x1302,") && without_steam_controller(Some(" ")).ends_with("0x28de/0x1305"));
    assert!(without_steam_controller(Some("0x1234/0x5678")).starts_with("0x1234/0x5678,0x28de/0x1302,"));
}

/// The Steam Controller in an emulated game. An emulator's settings name the pads it will find, so this is decided, and
/// the Xbox pad made, before they are written. With no Steam Controller everything stays as it was.
#[cfg(windows)]
struct EmulatorPad { id: String, at: Instant, xbox: bool, hides: bool, waiting: std::sync::Arc<()> }

#[cfg(windows)]
impl EmulatorPad {
    fn new(app: &AppHandle, game: &Game) -> Option<Self> {
        use crate::guide::EmulatorPads;
        if game.source != "custom" || !game.source_id.starts_with("emu-") || game.is_app()
            || !crate::guide::steam_controller_connected() { return None; }
        let others = || crate::guide::connected_pads().iter().filter(|pad| !pad.steam_controller).count();
        let at = Instant::now();
        let mut pad = Self { id: game.id.clone(), at, xbox: false, hides: false, waiting: std::sync::Arc::new(()) };
        if crate::guide::steamless_manages_pad() {
            // Its Xbox pad already stands for the Steam Controller.
            if !crate::guide::connected_pads().iter().any(|pad| !pad.steam_controller && pad.xinput_slot.is_some()) { return None; }
            crate::guide::emulator_pads(EmulatorPads::Others);
            pad.hides = true;
            return Some(pad);
        }
        let (preset, reads) = crate::emulators::steam_controller_in(app, game)?;
        // One made for a game still open is there already: no other arrives.
        let had = crate::dualsense_xbox::made();
        let (before, in_hand) = (others(), crate::guide::steam_controller_in_hand());
        let way = steam_pad_way(&preset, reads, before > usize::from(had), in_hand);
        crate::log::info(&format!("Steam Controller in {preset}: {way:?}, reads_it={reads} other_pads={before} in_hand={in_hand}"));
        if way != SteamPadWay::Xbox {
            crate::guide::emulator_pads(match way {
                SteamPadWay::Out => EmulatorPads::Others,
                _ if in_hand => EmulatorPads::SteamFirst,
                _ => EmulatorPads::All,
            });
            return Some(pad);
        }
        crate::xbox360_pad::choose(app, &game.id);
        crate::dualsense_xbox::prepare(&game.id, at, true, false, false, true, std::sync::Arc::downgrade(&pad.waiting));
        (pad.xbox, pad.hides) = (true, true);
        if !crate::dualsense_xbox::made() { return None; }
        let motion = crate::steam_motion::start();
        // Its name and number are what SDL reads, at its next look at the pads.
        if !crate::guide::expect_pad(|| others() > if had { 0 } else { before }) {
            crate::log::warn("virtual Xbox pad: not seen in time for the emulator's settings");
            return None;
        }
        crate::guide::emulator_pads(EmulatorPads::Xbox);
        if motion { crate::steam_motion::wait(); }
        crate::log::info(&format!("virtual Xbox pad: the emulator is set up for it instead of the Steam Controller, ready_ms={}", at.elapsed().as_millis()));
        Some(pad)
    }
}

#[cfg(windows)]
impl Drop for EmulatorPad {
    fn drop(&mut self) {
        crate::guide::emulator_pads(crate::guide::EmulatorPads::All);
        // Nothing to end once the launch has made the pad its own.
        if self.xbox { crate::dualsense_xbox::end(&self.id, self.at); }
    }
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
    if matches!(&game.launch, Launch::Uri { uri } if is_partner_stub(uri)) {
        crate::log::info("launch: Xbox partner placeholder needs its installed store entry");
        return Err("This game isn't installed".into());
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
    #[cfg(windows)]
    let emulator_pad = EmulatorPad::new(app, game);
    let mut resolved = crate::emulators::game_for_launch(app, game).map_err(|error| {
        crate::log::emulation("ERROR", "launch", &game.id, format_args!("[{}] preparation failed: {error}", crate::failure::Code::LaunchPreparationFailed));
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
        #[cfg(windows)]
        if crate::library::launchers::SOURCES.contains(&game.source.as_str()) { return open_launcher(app, &game.source).map(|_| None); }
        return match &game.launch {
            #[cfg(windows)]
            Launch::Uri { uri } if web_protocol(uri).is_some() => open_native_external(app, uri, None).map(|_| ()),
            Launch::Uri { uri } => open_uri(uri),
            Launch::Exe { .. } => Err("This game isn't installed".into()),
        }.map(|_| None);
    }
    // The game can still be on the disk after its launcher is gone, and its link then leads nowhere.
    #[cfg(windows)]
    if matches!(game.source.as_str(), "hydra" | "kryoto") && crate::library::launchers::client(&game.source).is_none() {
        return Err("external-install-client-missing".into());
    }
    // OptiScaler's files are looked at further down, under the launch screen: never between the press and the picture.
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
        let Some(mut guard) = crate::launch_curtain::begin(app, &game.id,
            curtain_hold_ms.is_some() || resolved.is_some(), requested_at, timing) else {
            // A newer preparation won the last race between PENDING and ACTIVE.
            gave_up(&mut PENDING.lock().unwrap_or_else(|e| e.into_inner()), &game.id, requested_at, earlier);
            drop(resolved);
            if let Some(cleanup) = video_cleanup.take() { cleanup(); }
            return Ok(Some(SkippedLaunch::Superseded));
        };
        if game.source == "steam" { guard.steam_options = extra.clone(); }
        Some(guard)
    };
    // The first copy into a game's folder can take seconds (three and a half in LEGO Batman's, 28 Dec): it goes on under
    // the launch screen, not before it.
    if resolved.is_none() { crate::optiscaler::before_launch(app, &game.id); }
    // In those seconds the player may have closed this launch or started another game: two never start.
    #[cfg(windows)]
    if resolved.is_none() && curtain.as_ref().is_some_and(|guard|
        !crate::launch_curtain::launch_current(guard.ticket()) || crate::launch_curtain::launch_requested()) {
        gave_up(&mut PENDING.lock().unwrap_or_else(|e| e.into_inner()), &game.id, requested_at, earlier);
        if let Some(cleanup) = video_cleanup.take() { cleanup(); }
        return Ok(Some(skip_launch(app, &game.id, SkippedLaunch::Superseded, None)));
    }
    // For an emulated game the choice is only about drawing in it: its emulator would stay a framed window.
    remember_compositor_choice(&game.id, resolved.is_none() && compositor_off_now(app, &game.id));
    #[cfg(windows)]
    if resolved.is_none() { crate::in_game::look_at(app, &game.id); }
    #[cfg(windows)]
    if let Some(guard) = curtain.as_ref().filter(|_| resolved.is_some() && emulator_pad.as_ref().is_some_and(|pad| pad.xbox)) {
        crate::dualsense_xbox::prepare(&game.id, requested_at, true, false, false, true, std::sync::Arc::downgrade(&guard.pad_lifetime));
    }
    #[cfg(windows)]
    if resolved.is_none() && !game.is_app() && game.site.is_none() && game.emulation_platform.is_none() {
        let state = app.state::<AppState>();
        let enabled = state.user.lock().unwrap_or_else(|error| error.into_inner()).settings.aster.as_ref()
            .and_then(|prefs| prefs.get("gameDualSenseAsXbox")).and_then(|games| games.get(&game.id))
            .and_then(serde_json::Value::as_bool);
        // Steam handles its own controller in the games it starts. In every other game we can reuse
        // the Xbox bridge, if already available, without installing a device or a driver: also with
        // Steam open, which gives those games no pad. SteamlessController makes an Xbox pad by itself.
        let through_steam = starts_through_steam(game);
        // In the hand: one left on the table makes no pad for who plays with another (bridge_steam_controller).
        let steam_controller = crate::guide::steam_controller_connected() && crate::guide::steam_controller_in_hand()
            && !crate::guide::steamless_manages_pad() && !through_steam;
        let bridged = steam_controller || crate::guide::xbox_bridge_pad_connected();
        // The player's own choice first; without one, a DualSense the game can't read becomes an Xbox pad.
        let automatic = enabled.is_none() && crate::dualsense_support::matters(app);
        if automatic { crate::dualsense_support::ensure(app, game, Duration::from_millis(2500)); }
        let wanted = enabled.unwrap_or_else(|| game_store_app(game) || crate::dualsense_support::needs_xbox_pad(app, game));
        if automatic { crate::log::info(&format!("input/dualsense-as-xbox game={} automatic={wanted}", game.id)); }
        if let Some(guard) = curtain.as_ref().filter(|_| steam_controller || wanted) {
            crate::xbox360_pad::choose(app, &game.id);
            // By the choice for every game, an idle pad would only take the first place from a controller turned on later.
            let idle = enabled == Some(true) || game_store_app(game);
            // A pad made only for the Steam Controller leaves a DualSense that the game reads by itself as it is.
            crate::dualsense_xbox::prepare(&game.id, requested_at, bridged, idle, through_steam, !wanted,
                std::sync::Arc::downgrade(&guard.pad_lifetime));
        }
    }
    #[cfg(windows)]
    #[cfg(windows)]
    launch_windows::end_after_game();
    let mut launcher_windows = (!game.is_app()).then(|| launch_windows::Snapshot::take(game)).flatten();
    #[cfg(windows)]
    let mut spawned_process = None;
    #[cfg(windows)]
    let ticket = app_serial.map(PackageRequest::App).or_else(||
        curtain.as_ref().filter(|_| package).map(|guard| PackageRequest::Game(guard.ticket())));
    // Started by Aster or by Epic's own launcher.
    #[cfg(windows)]
    if game.id.starts_with("epic:") { crate::epic_overlay::hide(app.state::<AppState>().dir(), &game.id); }
    let started: Result<Option<u32>, String> = (|| Ok(if game.managed_install {
        crate::store_game_operations::launch(app, game, &extra)?
    } else { match &game.launch {
        // Installed without the Steam window while Steam was open: that Steam doesn't know the
        // game until it restarts, so the game's own program starts beside it (aurelia_steam.rs).
        #[cfg(windows)]
        Launch::Uri { uri } if { let direct = crate::aurelia_steam::waiting_for_steam(game, uri);
            if !direct && crate::launch_arguments::steam_id(game, uri).is_some() { crate::aurelia_library::game_needs_steam(); }
            direct } => {
            let child = crate::aurelia_steam::start_directly(game, uri, &extra)?;
            spawned_process = child_identity(&child);
            Some(child.id())
        }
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
            command.args(&extra);
            #[cfg(windows)]
            let child = if crate::launch_arguments::steam_id(game, uri).is_some() {
                crate::steam_update_client::spawn_silently(&mut command)?
            } else {
                spawn_for(game, &mut command).map_err(|error| format!("Couldn't start the game: {error}"))?
            };
            #[cfg(not(windows))]
            let child = command.spawn().map_err(|error| format!("Couldn't start the game: {error}"))?;
            #[cfg(windows)]
            if track { spawned_process = child_identity(&child); }
            track.then(|| child.id())
        }
        #[cfg(windows)]
        Launch::Uri { uri } if crate::launch_arguments::steam_id(game, uri).is_some() => {
            // A running client can launch a ready local game directly. Cold starts,
            // custom arguments and games with a choice still use their original route.
            let direct = if let Some(guard) = curtain.as_ref() {
                crate::steam_update_client::play::from_library(&app.state::<AppState>(), game, uri, guard.ticket())?
            } else { false };
            if direct {
                crate::log::info("Steam: waiting for game after Library request");
            } else if let Some(client) = crate::library::steam::steam_client() {
                crate::log::info("Steam: launching through the client shortcut");
                crate::steam_update_client::open_silently(&client, uri)?;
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
        Launch::Uri { uri } => match shortcut_command(uri, true).map(|mut cmd| spawn_for(game, &mut cmd)) {
            Some(Ok(child)) => {
                crate::log::info(&format!("launch {}: shortcut process started", game.id));
                #[cfg(windows)]
                { spawned_process = child_identity(&child); }
                Some(child.id())
            }
            Some(Err(e)) => {
                crate::log::info(&format!("launch {}: shortcut process failed ({:?}), trying shell", game.id, e.raw_os_error()));
                open_uri(uri)?;
                None
            }
            None => {
                open_uri(uri)?;
                None
            }
        },
        Launch::Exe { path, args, cwd } => 'executable: {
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
                    if emulator_pad.as_ref().is_some_and(|pad| pad.hides) {
                        const IGNORED: &str = "SDL_GAMECONTROLLER_IGNORE_DEVICES";
                        cmd.env(IGNORED, without_steam_controller(std::env::var(IGNORED).ok().as_deref()));
                    }
                }
            }
            #[cfg(not(windows))]
            cmd.args(args);
            cmd.args(&extra);
            if let Some(dir) = cwd.as_deref().or_else(|| Path::new(path).parent().and_then(Path::to_str)) {
                cmd.current_dir(dir);
            }
            #[cfg(windows)]
            let drawing = resolved.as_ref().and_then(|_| crate::in_game::emulator(app, &game.id, Path::new(path)));
            #[cfg(windows)]
            let drawing = drawing.map(|prepared| { cmd.envs(prepared.variables); prepared.serial });
            // An emulator (resolved) keeps its own start: it goes fullscreen by itself.
            let started = if resolved.is_none() { spawn_for(game, &mut cmd) } else { cmd.spawn() };
            #[cfg(windows)]
            if resolved.is_none() && Path::new(path).is_absolute()
                && Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                && started.as_ref().is_err_and(|e| e.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_ELEVATION_REQUIRED as i32)) {
                // A failed CreateProcess with 740 created no process. Only this error
                // can request consent, and Windows owns the prompt and its desktop.
                let owner = app.get_window("main").and_then(|window| window.hwnd().ok()).map_or(0, |h| h.0 as isize);
                let mut parameters = battle_net_exec_argument(&game.source, path, args)
                    .map(|raw| vec![raw]).unwrap_or_else(|| args.iter().map(|s| quote_shell_arg(s)).collect());
                parameters.extend(extra.iter().map(|s| quote_shell_arg(&s.to_string_lossy())));
                let dir = cwd.as_deref().or_else(|| Path::new(path).parent().and_then(Path::to_str));
                crate::diagnostics::record_window_event("elevation-request");
                let process = dispatch_shell(path, owner, true, ticket, Some((parameters.join(" "), dir)))?;
                spawned_process = process.map(|(pid, created)| crate::audio_devices::GameProcess { pid, created });
                break 'executable process.map(|(pid, _)| pid);
            }
            let mut child = started.map_err(|error| {
                #[cfg(windows)]
                if let Some(serial) = drawing { crate::in_game::forget(app, serial); }
                if resolved.is_some() {
                    crate::log::emulation("ERROR", "launch", &game.id, format_args!(
                        "[{}] spawn failed os_error={:?}", crate::failure::Code::LaunchFailed, error.raw_os_error()));
                }
                #[cfg(windows)]
                if let Some(refused) = error.raw_os_error().and_then(refused_start) { return refused.to_owned(); }
                format!("Couldn't start {path}: {error}")
            })?;
            #[cfg(windows)]
            if resolved.is_some() && Path::new(path).file_name().is_some_and(|name| name.eq_ignore_ascii_case("rpcs3.exe"))
                && rpcs3_without_vulkan(&mut child, Path::new(path), &game.id, requested_at) {
                let _ = child.kill();
                let _ = child.wait();
                child = cmd.spawn().map_err(|error| {
                    if let Some(serial) = drawing { crate::in_game::forget(app, serial); }
                    format!("Couldn't start {path}: {error}")
                })?;
            }
            let pid = child.id();
            #[cfg(windows)]
            { spawned_process = child_identity(&child); }
            if resolved.is_some() {
                let cleanup = video_cleanup.take();
                let id = game.id.clone();
                let app = app.clone();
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
                            #[cfg(windows)]
                            if let Some(serial) = drawing { crate::in_game::emulator_closed(&app, serial, status.code().map(|code| code as u32)); }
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
            #[cfg(windows)]
            epic_over(app, &game.id);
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
        crate::log::info(&crate::diagnostics::launch_summary(&game.id, &game.launch));
    }

    // Capture the Galaxy client process before excluding it from the game's renderer PID.
    #[cfg(windows)]
    if let (Some(windows), Some(process)) = (launcher_windows.as_mut(), spawned_process) {
        windows.record_dispatched_process(Some((process.pid, process.created)));
    }
    // A website does not create a game session, even if the shell returns a browser process.
    // RecompLauncher's process isn't the game either: the game's own folder tells it.
    let client_process = matches!(game.source.as_str(), "battlenet" | "recomp") || crate::library::launchers::starts_for_the_game(game) || (game.source == "gog" &&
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
    if game.is_app() && !package && game.site.is_none() {
        if let (Some(process), Some(serial), Some(owner)) = (spawned_process, return_ticket,
            app.get_window("main").and_then(|window| window.hwnd().ok())) {
            bring_started_app_forward(process.pid, process.created, owner.0 as isize, None, Some(serial));
        }
    }
    #[cfg(windows)]
    if let Some(guard) = curtain.as_ref() {
        crate::diagnostics::launch_timeline::Clock::new(guard.ticket(), requested_at)
            .dispatched(&game.id, std::time::Instant::now());
    }
    #[cfg(windows)]
    crate::diagnostics::record_window_event(if game.is_app() { "app-dispatched" } else { "game-dispatched" });
    #[cfg(windows)]
    let direct_exit_process = pid.filter(|_| resolved.is_some() && game.emulation_platform.as_deref() == Some("3ds")
        && matches!(&game.launch, Launch::Exe { path, .. } if file_name(path).eq_ignore_ascii_case("azahar.exe")))
        .and_then(|pid| crate::launch_curtain::live_process_creation(pid)
            .map(|created| crate::audio_devices::GameProcess { pid, created }));
    // Who nobody waits for any more: this game, closed or replaced while it was starting, or the one it replaces.
    let mut dropped = vec![game.id.clone()];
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
            dropped = launched(&mut app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()), &waiting.id, now());
        }
    }
    #[cfg(windows)]
    for id in &dropped { epic_over(app, id); }
    // Issue #16: a local game's executable can be a launcher. What it goes on to start is followed
    // from here, so the game it starts is the game (game_process.rs).
    #[cfg(windows)]
    if let (Some(process), Launch::Exe { path, .. }) = (spawned_process, &game.launch) {
        if resolved.is_none() && game.source == "custom" && !game.source_id.starts_with("emu-")
            && !game.is_app() && game.site.is_none() {
            crate::game_process::follow(&game.id, process.pid, process.created, path);
        }
    }
    #[cfg(windows)]
    if let Some(curtain) = curtain {
        let limit = if trackable { DETECT_WINDOW } else { Duration::from_secs(8) };
        // Vita3K's SDL launch has no generic Win32 error watcher. Preserve the
        // original child identity for the launch curtain's process check only.
        let watched_child = dialog_process.or_else(|| spawned_process.filter(|_| resolved.is_some()
            && game.emulation_platform.as_deref() == Some("vita")));
        crate::launch_curtain::watch(app.clone(), game.clone(), pid, limit, curtain_hold_ms, curtain, launcher_windows, return_ticket,
            watched_child.map(|process| (process.pid, process.created)));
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
        let desktop = [left, top, left + GetSystemMetrics(SM_CXVIRTUALSCREEN), top + GetSystemMetrics(SM_CYVIRTUALSCREEN)];
        if cursor_confined([clip.left, clip.top, clip.right, clip.bottom], desktop) {
            if GetForegroundWindow() == hwnd && ClipCursor(std::ptr::null()) != 0 {
                crate::log::info("Aster released a cursor restriction when it returned to the foreground");
            }
        }
    }
}

/// The cursor is held inside a part of the desktop (a game confines it to its window).
fn cursor_confined(clip: [i32; 4], desktop: [i32; 4]) -> bool {
    clip != desktop
}

/// Andrea, 21 Dec: «se esco da un gioco e vado su un'altra finestra manualmente, il mouse non lo posso
/// muovere». A game confines the cursor to its window and keeps it confined when another window takes
/// the front without Alt+Tab (Window Management, Aster's Home): the mouse then stays stuck in the old
/// game rectangle. A window that just came to the front from a game Aster runs, and isn't that game,
/// gets the whole desktop back. Alt+Tab already does this in Windows.
#[cfg(windows)]
pub(crate) fn free_cursor_after_game(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ClipCursor, GetClipCursor, GetForegroundWindow, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };
    unsafe {
        if hwnd.is_null() || GetForegroundWindow() != hwnd || foreground_is_tracked_game(hwnd) { return; }
        let mut clip: RECT = std::mem::zeroed();
        if GetClipCursor(&mut clip) == 0 { return; }
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let desktop = [left, top, left + GetSystemMetrics(SM_CXVIRTUALSCREEN), top + GetSystemMetrics(SM_CYVIRTUALSCREEN)];
        if cursor_confined([clip.left, clip.top, clip.right, clip.bottom], desktop)
            && GetForegroundWindow() == hwnd && ClipCursor(std::ptr::null()) != 0 {
            crate::log::info("cursor: a game's restriction released for the window now in front");
        }
    }
}

/// Who set the cursor restriction Aster sees now: the process in front when that rectangle first
/// appeared, with its creation time so a reused PID never counts as the same program.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ClipOwner {
    rect: [i32; 4],
    pid: u32,
    created: Option<u64>,
    /// How many checks in a row another process has been in front while the restriction stayed.
    elsewhere: u8,
}

#[derive(Debug, PartialEq, Eq)]
enum ClipVerdict { Keep, Release(&'static str) }

/// Checks in a row (250 ms apart) another program must hold the front before a restriction left
/// by a program behind it is lifted: Alt+Tab and the Home panel pass through faster than that.
const CLIP_ELSEWHERE_CHECKS: u8 = 4;

/// One watchdog step. `alive` tells whether the owner still runs as the same process.
/// `own` is Aster's PID: Aster never confines the cursor, and its own return to the front is
/// handled by `restore_cursor_for_main_window`. `front_matches` says the window in front has
/// exactly the restricted rectangle as its client area, the sign of the program that set it.
#[allow(clippy::too_many_arguments)]
fn clip_verdict(owner: &mut Option<ClipOwner>, clip: Option<[i32; 4]>, front_pid: u32, own: u32, front_matches: bool,
    front_created: impl FnOnce() -> Option<u64>, alive: impl FnOnce(u32, Option<u64>) -> bool) -> ClipVerdict {
    let Some(rect) = clip else { *owner = None; return ClipVerdict::Keep; };
    let foreign = front_pid != 0 && front_pid != own;
    match owner {
        Some(current) if current.rect == rect => {
            if !alive(current.pid, current.created) {
                *owner = None;
                return ClipVerdict::Release("its program has ended");
            }
            if !foreign { return ClipVerdict::Keep; }
            if front_pid != current.pid && front_matches {
                // A launcher's process handed the same rectangle to its game.
                *owner = Some(ClipOwner { rect, pid: front_pid, created: front_created(), elsewhere: 0 });
            } else if front_pid != current.pid {
                current.elsewhere = current.elsewhere.saturating_add(1);
                if current.elsewhere >= CLIP_ELSEWHERE_CHECKS {
                    *owner = None;
                    return ClipVerdict::Release("its program is no longer in front");
                }
            } else {
                current.elsewhere = 0;
            }
            ClipVerdict::Keep
        }
        _ => {
            *owner = foreign.then(|| ClipOwner { rect, pid: front_pid, created: front_created(), elsewhere: 0 });
            ClipVerdict::Keep
        }
    }
}

/// Watchdog, every 250 ms on Aster's cursor timer: a restriction whose program ended (killed from
/// Window Management, crashed, closed without letting go) or that a program behind another window
/// keeps, frees the whole desktop again and gives the pointer a fresh shape.
#[cfg(windows)]
pub(crate) fn watch_cursor_clip() {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(250)) { return; }
        *last = Some(std::time::Instant::now());
    }
    watch_cursor_clip_now();
}

#[cfg(windows)]
static CLIP_OWNER: Mutex<Option<ClipOwner>> = Mutex::new(None);

#[cfg(windows)]
fn watch_cursor_clip_now() {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ClipCursor, GetClipCursor, GetForegroundWindow, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };
    unsafe {
        let mut clip: RECT = std::mem::zeroed();
        if GetClipCursor(&mut clip) == 0 { return; }
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let desktop = [left, top, left + GetSystemMetrics(SM_CXVIRTUALSCREEN), top + GetSystemMetrics(SM_CYVIRTUALSCREEN)];
        let rect = [clip.left, clip.top, clip.right, clip.bottom];
        let front = GetForegroundWindow();
        let front_pid = window_owner(front);
        let front_matches = {
            use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::ClientToScreen, UI::WindowsAndMessaging::GetClientRect};
            let mut client: RECT = std::mem::zeroed();
            let mut corner = POINT::default();
            !front.is_null() && GetClientRect(front, &mut client) != 0 && ClientToScreen(front, &mut corner) != 0
                && [corner.x, corner.y, corner.x + client.right, corner.y + client.bottom] == rect
        };
        let mut owner = CLIP_OWNER.lock().unwrap_or_else(|e| e.into_inner());
        let verdict = clip_verdict(&mut owner, cursor_confined(rect, desktop).then_some(rect), front_pid,
            std::process::id(), front_matches,
            || crate::launch_curtain::live_process_creation(front_pid),
            // A process Aster can't read the start time of is never taken for ended.
            |pid, created| created.is_none_or(|born| crate::launch_curtain::live_process_creation(pid) == Some(born)));
        drop(owner);
        if let ClipVerdict::Release(why) = verdict {
            if ClipCursor(std::ptr::null()) != 0 {
                crate::log::info(&format!("cursor: released a restriction because {why}"));
                crate::native_cursor::refresh_pointer();
            }
        }
    }
}

/// After a program was ended from Window Management or a game session ended: once the process is
/// gone, free any restriction it left and give Windows' pointer a fresh shape and position. A game
/// killed in fullscreen can leave the pointer's picture frozen on screen while the real pointer
/// moves unseen; reloading the pointer scheme draws it again.
#[cfg(windows)]
pub(crate) fn free_cursor_after_close() {
    let _ = std::thread::Builder::new().name("cursor-after-close".into()).spawn(|| {
        for wait in [400u64, 1200, 3000] {
            std::thread::sleep(std::time::Duration::from_millis(wait));
            unsafe {
                use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
                let front = GetForegroundWindow();
                if foreground_is_tracked_game(front) { return; }
                // A session can also end on missed polls while its game still runs in front: the
                // watchdog, not this, decides about another program's restriction.
                if window_owner(front) == std::process::id() { restore_cursor_for_main_window(front); }
            }
            watch_cursor_clip_now();
            crate::native_cursor::refresh_pointer();
        }
    });
}

#[test]
fn a_restriction_is_freed_only_when_its_program_is_gone_or_behind() {
    const ASTER: u32 = 1;
    let game = [0, 0, 1920, 1080];
    let step = |owner: &mut Option<ClipOwner>, clip, front, matches, alive: bool|
        clip_verdict(owner, clip, front, ASTER, matches, || Some(u64::from(front)), |_, _| alive);
    let mut owner = None;
    // A new restriction belongs to the program in front, never to Aster.
    assert_eq!(step(&mut owner, Some(game), ASTER, false, true), ClipVerdict::Keep);
    assert!(owner.is_none());
    assert_eq!(step(&mut owner, Some(game), 10, true, true), ClipVerdict::Keep);
    assert_eq!(owner.map(|o| (o.pid, o.created)), Some((10, Some(10))));
    // The game in front keeps it as long as it likes, and Aster over it changes nothing here.
    for _ in 0..20 { assert_eq!(step(&mut owner, Some(game), 10, true, true), ClipVerdict::Keep); }
    for _ in 0..20 { assert_eq!(step(&mut owner, Some(game), ASTER, false, true), ClipVerdict::Keep); }
    // A short visit elsewhere (Alt+Tab, an overlay) does not free it.
    for _ in 0..CLIP_ELSEWHERE_CHECKS - 1 { assert_eq!(step(&mut owner, Some(game), 20, false, true), ClipVerdict::Keep); }
    assert_eq!(step(&mut owner, Some(game), 10, true, true), ClipVerdict::Keep);
    // Another program in front for a second frees it.
    for _ in 0..CLIP_ELSEWHERE_CHECKS - 1 { step(&mut owner, Some(game), 20, false, true); }
    assert!(matches!(step(&mut owner, Some(game), 20, false, true), ClipVerdict::Release(_)));
    // A launcher hands the rectangle to its game: the game becomes the owner, nothing is freed.
    let mut owner = None;
    step(&mut owner, Some(game), 10, false, true);
    for _ in 0..10 { assert_eq!(step(&mut owner, Some(game), 30, true, true), ClipVerdict::Keep); }
    assert_eq!(owner.map(|o| o.pid), Some(30));
    // A program that ended frees it at the next check, even with Aster in front.
    assert!(matches!(step(&mut owner, Some(game), ASTER, false, false), ClipVerdict::Release(_)));
    // No restriction, nothing to follow; a new rectangle has a new owner.
    let mut owner = None;
    step(&mut owner, Some(game), 10, true, true);
    assert_eq!(step(&mut owner, None, 10, false, false), ClipVerdict::Keep);
    assert!(owner.is_none());
    step(&mut owner, Some(game), 10, true, true);
    assert_eq!(step(&mut owner, Some([0, 0, 800, 600]), 30, true, false), ClipVerdict::Keep);
    assert_eq!(owner.map(|o| o.pid), Some(30));
}

#[test]
fn a_cursor_held_in_a_game_rectangle_counts_as_confined() {
    let desktop = [0, 0, 3840, 2160];
    assert!(!cursor_confined(desktop, desktop));
    assert!(cursor_confined([0, 0, 720, 400], desktop));
    assert!(cursor_confined([100, 100, 3840, 2160], desktop));
    // Two monitors: the desktop starts left of the primary one.
    assert!(!cursor_confined([-1920, 0, 3840, 2160], [-1920, 0, 3840, 2160]));
    assert!(cursor_confined([0, 0, 3840, 2160], [-1920, 0, 3840, 2160]));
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

/// Gives back the earlier launches it dropped.
fn launched(running: &mut Vec<Running>, id: &str, at: i64) -> Vec<String> {
    let dropped = running.iter().filter(|r| !r.detected && r.id != id).map(|r| r.id.clone()).collect();
    running.retain(|r| r.detected);
    if !running.iter().any(|r| r.id == id) {
        running.push(Running { id: id.to_string(), started_at: at, detected: false, asleep: 0 });
    }
    dropped
}

/// A game's process appeared. A launch from Aster keeps the time it was started.
fn detected(running: &mut Vec<Running>, id: &str, at: i64) {
    match running.iter_mut().find(|r| r.id == id) {
        Some(r) => r.detected = true,
        None => running.push(Running { id: id.to_string(), started_at: at, detected: true, asleep: 0 }),
    }
}

/// How long a game gets to quit by itself, saving as it goes, before it's terminated.
const CLOSE_GRACE: Duration = Duration::from_secs(5);

/// How long a terminated game may take to disappear: a big one takes a moment to let go of
/// its memory.
const KILL_WAIT: Duration = Duration::from_secs(3);

/// How long a game whose windows are already gone may take to end behind Aster. Spider-Man 2 was still giving the
/// graphics card back when the five seconds were over (30 Dec): it was ended by force, and Aster said it had failed.
#[cfg(windows)]
const ENDING_GRACE: Duration = Duration::from_secs(20);

/// Games closed as far as the player can tell, whose processes are still ending ([`finish_closing`]).
#[cfg(windows)]
static ENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Filled by [`close`] once a game is gone, so its session ends without the usual grace.
static CLOSED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Games the player has just asked Aster to close. A game's own exit wakes the tracker before `close_session` has looked
/// again and filled CLOSED: it must not be taken for one that ended by itself.
static CLOSING: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
/// More than CLOSE_GRACE and KILL_WAIT together. A game that ends behind Aster has its time renewed until it is gone.
const CLOSING_FOR: Duration = Duration::from_secs(15);

fn asked_to_close(id: &str) -> bool {
    CLOSING.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(asked, at)| asked == id && at.elapsed() < CLOSING_FOR)
}

/// A game or an app was asked for and has not shown up yet.
#[cfg(windows)]
pub(crate) fn launch_pending() -> bool { PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_some() }

fn note_closing(id: &str) {
    let mut closing = CLOSING.lock().unwrap_or_else(|e| e.into_inner());
    closing.retain(|(asked, at)| asked != id && at.elapsed() < CLOSING_FOR);
    closing.push((id.to_owned(), Instant::now()));
}

/// Aster is what the player sees while a closed game ends. With the desktop in front, or the black cover of a game that
/// quits (exit_cover.rs), the game keeps the usual five seconds: nobody waits twenty in front of those.
#[cfg(windows)]
fn ends_unseen() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetForegroundWindow, IsWindowVisible};
    let front = unsafe { GetForegroundWindow() };
    if !front.is_null() && window_owner(front) != std::process::id() { return false; }
    let cover = unsafe { FindWindowW(windows_sys::core::w!("Aster.ExitCover"), std::ptr::null()) };
    cover.is_null() || unsafe { IsWindowVisible(cover) } == 0
}

/// The game's windows are gone and its processes are still ending: the player has closed it, and nobody waits for the
/// rest. The tracker ends the session as the last process goes; one that never does is ended by force.
#[cfg(windows)]
fn finish_closing(id: String, processes: Vec<crate::audio_devices::GameProcess>, launched: Option<Instant>, asked: Instant) {
    crate::log::info(&format!("close {id}: its window is gone, {} processes still ending", processes.len()));
    ENDING.lock().unwrap_or_else(|e| e.into_inner()).push(id.clone());
    let game = id.clone();
    let started = std::thread::Builder::new().name("Aster game ending".into()).spawn(move || {
        let mut left = processes;
        let mut forced: Option<Instant> = None;
        loop {
            left.retain(|process| crate::launch_curtain::live_process_creation(process.pid) == Some(process.created));
            if left.is_empty() { break; }
            note_closing(&game);
            match forced {
                Some(at) if at.elapsed() >= KILL_WAIT => break,
                None if asked.elapsed() >= if ends_unseen() { ENDING_GRACE } else { CLOSE_GRACE } => {
                    forced = Some(Instant::now());
                    for &process in &left {
                        if let Err(e) = crate::launch_curtain::terminate_session_process(process) {
                            crate::log::warn(&format!("close {game}: couldn't end process {}: {e}", process.pid));
                        }
                    }
                }
                _ => {}
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        if left.is_empty() {
            crate::log::info(&format!("close {game}: ended after {} ms, forced={}", asked.elapsed().as_millis(), forced.is_some()));
            let pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            let newer = pending.as_ref().is_some_and(|request| request.id == game && launched != Some(request.requested_at));
            if !newer { mark_closed(game.clone()); }
        } else {
            // Its session stays open until Windows lets the process go.
            crate::log::warn(&format!("close {game}: {} processes still there after their forced end", left.len()));
        }
        no_longer_ending(&game);
    });
    if started.is_err() { no_longer_ending(&id); }
}

#[cfg(windows)]
fn no_longer_ending(id: &str) {
    let mut ending = ENDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(at) = ending.iter().position(|one| one == id) { ending.remove(at); }
}

/// These processes with the moment each was started, or nothing while one of them cannot be told apart.
#[cfg(windows)]
fn identities(pids: &[u32]) -> Option<Vec<crate::audio_devices::GameProcess>> {
    pids.iter().map(|&pid| crate::launch_curtain::live_process_creation(pid)
        .map(|created| crate::audio_devices::GameProcess { pid, created })).collect()
}

/// Closes a running game: asks its windows to close, as Alt+F4 would, then terminates
/// whatever is left. Anti-cheat can refuse the second step, and a game stuck inside Windows
/// can outlive it; that's when this returns an error. A game whose windows are gone is closed: what is left of
/// it ends in the background.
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
                #[cfg(windows)]
                epic_over(app, id);
            }
        }
        #[cfg(windows)]
        if let Some(tracker) = TRACKER_THREAD.get() { tracker.unpark(); }
        return Ok(());
    }
    #[cfg(windows)]
    let ending = ENDING.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|one| one == id);
    #[cfg(windows)]
    let had_window = has_window(&found);
    // Closed already, and still ending behind Aster.
    #[cfg(windows)]
    if ending && !had_window && !tracked_only { return Ok(()); }
    crate::log::info(&format!("close {}: {} processes", running.id, found.len()));
    note_closing(&running.id);
    #[cfg(windows)]
    if !target.is_some_and(|t| t.window) { crate::crash_watch::game_ending(identities(&found).unwrap_or_default()); }
    #[cfg(windows)]
    let asked = Instant::now();
    // A frozen window cannot act on the request to close: the log says so, and the usual grace
    // then ends the game as on any close that is not obeyed.
    #[cfg(windows)]
    if main_windows(&found).into_iter().any(|hwnd| unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsHungAppWindow(hwnd) } != 0) {
        crate::log::warn(&format!("close {}: the game's window is not responding", running.id));
    }

    #[cfg(windows)]
    let dolphin = {
        refresh(&mut sys);
        DolphinClose::for_game(&state, id, &found, known.as_ref(), &sys)
    };
    // Windows keeps the request from a game that runs as administrator: waiting for it to act is no use.
    #[cfg(windows)]
    let mut unheard = false;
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
        unheard = if let Some(processes) = exact.as_ref() {
            unheard_by_all(processes.iter().flat_map(|&process| ask_session_process_to_close(process)))
        } else {
            unheard_by_all(ask_to_close(&found))
        };
        None
    };
    #[cfg(not(windows))]
    ask_to_close(&found);
    #[cfg(windows)]
    let poll = if dolphin.is_some() { Duration::from_millis(125) } else { Duration::from_millis(250) };
    #[cfg(not(windows))]
    let poll = Duration::from_millis(250);
    #[cfg(not(windows))]
    let unheard = false;
    let deadline = Instant::now() + if unheard { Duration::ZERO } else { CLOSE_GRACE };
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
    #[cfg(windows)]
    let launched = launch_request.as_ref().map(|request| request.requested_at);
    // Checks in a row without a window: a game can put another one in place of the first.
    #[cfg(windows)]
    let mut bare = 0;

    while !left.is_empty() && Instant::now() < deadline {
        #[cfg(windows)]
        if dolphin.as_ref().is_some_and(|pending| pending.posted && pending.confirmation_visible(true)) {
            return Err(DOLPHIN_CLOSE_PENDING.into());
        }
        std::thread::sleep(poll);
        left = alive(&mut sys);
        // Aster itself is about to quit when `tracked_only`: nobody would be left to end the game.
        #[cfg(windows)]
        if had_window && !tracked_only && dolphin.is_none() && !left.is_empty() {
            bare = if has_window(&left) { 0 } else { bare + 1 };
            if bare >= 2 {
                if let Some(processes) = identities(&left) {
                    finish_closing(running.id, processes, launched, asked);
                    return Ok(());
                }
            }
        }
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
        // Ended, with its window gone, and Windows is still taking it apart: closed all the same.
        #[cfg(windows)]
        if (had_window || ending) && !left.is_empty() && !has_window(&left) {
            if let Some(processes) = identities(&left) {
                finish_closing(running.id, processes, launched, asked);
                return Ok(());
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
pub(crate) fn window_title(hwnd: windows_sys::Win32::Foundation::HWND) -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    let mut buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize]).trim().to_string()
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
    use windows_sys::Win32::UI::WindowsAndMessaging::IsHungAppWindow;
    let Some(&hwnd) = main_windows(pids).iter().find(|&&hwnd| unsafe { IsHungAppWindow(hwnd) == 0 }) else { return false };
    focus_window_firmly(hwnd)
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
static OWN_KEY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The last input tick with Aster's own silent key left out: `own` packs the tick before that key and the
/// moment it was sent. Windows stamps the key within a few milliseconds of the send.
#[cfg(windows)]
fn without_own_key(raw: u32, own: u64) -> u32 {
    let (before, sent) = ((own >> 32) as u32, own as u32);
    if own != 0 && raw.wrapping_sub(sent) <= 60 { before } else { raw }
}

/// Removes Aster's own silent key from a raw Windows input tick so focus recovery never looks like player input.
#[cfg(windows)]
pub(crate) fn strip_own_key(raw: u32) -> u32 {
    without_own_key(raw, OWN_KEY.load(Ordering::Acquire))
}

/// When the keyboard, the mouse or the pad was last used, never Aster's own silent key nor a pad nobody holds.
/// Every check that asks whether the player has touched something since a moment reads this one.
#[cfg(windows)]
pub(crate) fn player_input_tick() -> Option<u32> {
    crate::person_input::tick().map(strip_own_key)
}

/// Called right before Aster sends its silent key.
#[cfg(windows)]
pub(crate) fn note_own_key() {
    let Some(before) = player_input_tick() else { return; };
    let sent = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() };
    OWN_KEY.store(u64::from(before) << 32 | u64::from(sent), Ordering::Release);
}

#[cfg(all(test, windows))]
#[test]
fn asters_silent_key_is_not_the_players_input() {
    let own = 1_000u64 << 32 | 5_000;
    assert_eq!(without_own_key(5_000, own), 1_000);
    assert_eq!(without_own_key(5_016, own), 1_000);
    // The player before the key, or later.
    assert_eq!(without_own_key(1_000, own), 1_000);
    assert_eq!(without_own_key(5_200, own), 5_200);
    assert_eq!(without_own_key(30, 0), 30);
}

#[cfg(windows)]
pub(crate) fn focus_window_firmly(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP};
    use windows_sys::Win32::UI::WindowsAndMessaging::{BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsHungAppWindow, SetForegroundWindow};
    if focus_window(hwnd) { return true; }
    unsafe {
        if hwnd.is_null() || IsHungAppWindow(hwnd) != 0 { return false; }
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
            let key = |flags| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0xE8, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: crate::steam_keys::OURS } } };
            let taps = [key(0), key(KEYEVENTF_KEYUP)];
            // Aster's own key: not the player's input (launch_curtain.rs player_switched).
            crate::guide::note_virtual_pad_report();
            note_own_key();
            SendInput(taps.len() as u32, taps.as_ptr(), std::mem::size_of::<INPUT>() as i32);
            crate::guide::note_virtual_pad_report();
            taken = SetForegroundWindow(hwnd) != 0;
        }
        crate::log::info(&format!("focus: the plain request was refused (front window of process {front_pid}); second request {} ({})",
            if taken { "accepted" } else { "refused" }, if attached { "with the front window" } else { "after a silent key" }));
        taken
    }
}

/// Andrea, 24 Dec (Forza Motorsport 7 from the Store, DualSense shown as an Xbox pad): the game was in front,
/// the pad's reports reached Windows, and the game took none of them until he left its window from the window
/// manager and came back. A Store game is brought in front a second after it starts, before it listens to the
/// pad, and then waits for an activation that never comes. So once its window is ready the focus leaves it for a
/// moment, to a window of Aster's nobody can see, and comes back: what he did by hand.
#[cfg(windows)]
pub(crate) fn reactivate_hosted(frame: isize) {
    let _ = std::thread::Builder::new().name("Aster Store game activation".into()).spawn(move || unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
            GetWindowRect, PeekMessageW, SetLayeredWindowAttributes, ShowWindow, LWA_ALPHA, MSG, PM_REMOVE, SW_SHOWNA,
            WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_POPUP};
        use std::time::{Duration, Instant};
        let frame = frame as windows_sys::Win32::Foundation::HWND;
        let pump = |time: Duration| {
            let until = Instant::now() + time;
            while Instant::now() < until {
                let mut message = std::mem::zeroed::<MSG>();
                while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 { DispatchMessageW(&message); }
                std::thread::sleep(Duration::from_millis(8));
            }
        };
        std::thread::sleep(Duration::from_millis(1500));
        // Only while the game is what the player has in front: never against a choice of theirs.
        if GetForegroundWindow() != frame || crate::guide::presented() {
            crate::log::info("Store game activation: skipped, the game is no longer in front");
            return;
        }
        let mut at = windows_sys::Win32::Foundation::RECT::default();
        GetWindowRect(frame, &mut at);
        let class: Vec<u16> = "Static\0".encode_utf16().collect();
        let helper = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_LAYERED, class.as_ptr(), std::ptr::null(), WS_POPUP,
            at.left, at.top, 1, 1, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
        if helper.is_null() { crate::log::info("Store game activation: skipped, no window to pass through"); return; }
        SetLayeredWindowAttributes(helper, 0, 0, LWA_ALPHA);
        ShowWindow(helper, SW_SHOWNA);
        let left = focus_window_firmly(helper);
        pump(Duration::from_millis(120));
        let mut tries = 0;
        while left && GetForegroundWindow() != frame && tries < 5 && !crate::guide::presented() {
            tries += 1;
            focus_window_firmly(frame);
            pump(Duration::from_millis(120));
        }
        let back = GetForegroundWindow() == frame;
        DestroyWindow(helper);
        crate::log::info(&format!("Store game activation: focus left the game={left}, back on the game={back} (tries {tries})"));
    });
}

/// What Alt+F4 sends. Games save and quit on it, or ask to confirm; it needs no rights over
/// the process, so it reaches games whose anti-cheat blocks terminating them. Windows keeps it
/// from the windows of a game running as administrator, which then gets terminated.
#[cfg(windows)]
fn ask_to_close(pids: &[u32]) -> Vec<bool> {
    // At rest under the Control Center it could not save and quit.
    crate::panel_hold::release("asked to close");
    main_windows(pids).into_iter().map(post_close).collect()
}

/// There were windows to ask, and Windows delivered the request to none of them.
#[cfg(windows)]
fn unheard_by_all(answers: impl IntoIterator<Item = bool>) -> bool {
    let mut asked = false;
    for heard in answers {
        if heard { return false; }
        asked = true;
    }
    asked
}

#[cfg(windows)]
fn ask_session_process_to_close(process: crate::audio_devices::GameProcess) -> Vec<bool> {
    crate::panel_hold::release("asked to close");
    let Some(handle) = crate::launch_curtain::Process::waitable(process.pid) else { return Vec::new(); };
    if !handle.matches(process) { return Vec::new(); }
    main_windows(&[process.pid]).into_iter()
        .filter(|&window| window_owner(window) == process.pid && handle.matches(process))
        .map(post_close).collect()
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

/// RPCS3 gives the video driver ten seconds to list its Vulkan devices. The first start after an update can take
/// longer: it then says «Vulkan Check Timeout» and plays in OpenGL (Tron: Evolution at 5 frames a second,
/// 23 Dec). The list still arrives moments later, and from then on it is quick. True once RPCS3 has given up on
/// Vulkan and the driver has answered: a new start finds it ready. Ends at RPCS3's first window otherwise.
#[cfg(windows)]
fn rpcs3_without_vulkan(child: &mut std::process::Child, executable: &Path, id: &str, requested: Instant) -> bool {
    let started = Instant::now();
    let pid = child.id();
    let waiting = |child: &mut std::process::Child| matches!(child.try_wait(), Ok(None))
        && PENDING.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|launch| launch.id == id && launch.requested_at == requested);
    loop {
        if !waiting(child) || started.elapsed() > Duration::from_secs(16) { return false; }
        let windows = main_windows(&[pid]);
        if windows.iter().any(|&hwnd| vulkan_timeout_caption(&window_title(hwnd))) { break; }
        if !windows.is_empty() { return false; }
        std::thread::sleep(Duration::from_millis(60));
    }
    crate::log::emulation("WARN", "launch", id, format_args!("RPCS3 gave up on Vulkan before the driver answered; it starts again once it has"));
    let gave_up = Instant::now();
    let root = executable.parent().unwrap_or(executable);
    let logs = [root.join("portable/log/RPCS3.log"), root.join("log/RPCS3.log"), root.join("RPCS3.log")];
    while gave_up.elapsed() < Duration::from_secs(12) {
        if !waiting(child) { return false; }
        if logs.iter().any(|log| std::fs::read(log).is_ok_and(|text| String::from_utf8_lossy(&text).contains("Found Vulkan-compatible GPU"))) { break; }
        std::thread::sleep(Duration::from_millis(250));
    }
    waiting(child)
}

/// The box's caption keeps the word in every language; the game's own window has «|» between its readings.
#[cfg(windows)]
fn vulkan_timeout_caption(title: &str) -> bool { title.contains("Vulkan") && !title.contains('|') }

#[cfg(all(test, windows))]
#[test]
fn the_vulkan_box_is_not_the_game() {
    assert!(vulkan_timeout_caption("Vulkan Check Timeout"));
    assert!(!vulkan_timeout_caption("FPS: 0.00 | Vulkan | 0.0.44-20783 | Tron: Evolution [BLES00761]"));
    assert!(unheard_by_all([false, false]) && !unheard_by_all([false, true]) && !unheard_by_all([]));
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
        signals::watch_steam_running();
        #[cfg(windows)]
        let mut next_poll = Instant::now() + POLL;
        // The full scan runs on every short tick only while something is settling; otherwise it
        // waits for a signal from Windows or for the slow safety net (see launcher_signals.rs).
        #[cfg(windows)]
        let mut settling = true;
        #[cfg(windows)]
        let mut last_full = Instant::now();
        #[cfg(windows)]
        let mut exit_waits = signals::ExitWaits::default();
        #[cfg(windows)]
        let mut managed_front = HashMap::<u32, u64>::new();
        loop {
            #[cfg(windows)]
            let periodic = {
                let parked = Instant::now();
                std::thread::park_timeout(next_poll.saturating_duration_since(parked));
                crate::system::waited(&app, parked, Instant::now());
                let now = Instant::now();
                let elapsed = now >= next_poll;
                if elapsed { next_poll = now + POLL; }
                if !signals::full_scan_due(!elapsed, settling, now.saturating_duration_since(last_full)) {
                    light_tick(&app, &managed_front);
                    continue;
                }
                let since = now.saturating_duration_since(last_full);
                if !elapsed && since < signals::WAKE_SETTLE { std::thread::sleep(signals::WAKE_SETTLE - since); }
                last_full = Instant::now();
                elapsed
            };
            #[cfg(not(windows))]
            let periodic = {
                std::thread::sleep(POLL);
                true
            };
            let mut targets = targets(&app);
            refresh(&mut sys);
            #[cfg(windows)]
            crate::game_process::refresh();
            check_front(&app);

            let pending = PENDING.lock().unwrap_or_else(|e| e.into_inner()).clone();
            // Issue #6: a hidden game or app is not looked for. Only one Aster is launching or
            // launched stays followed, so its launch, return and close keep working.
            let ignored = hidden_ids(&app);
            if !ignored.is_empty() {
                let launched: HashSet<&str> = sessions.iter().filter(|(_, s)| s.launched_at.is_some()).map(|(id, _)| id.as_str())
                    .chain(pending.as_ref().map(|launch| launch.id.as_str())).collect();
                targets.retain(|target| followed_despite_hidden(&ignored, &launched, &target.id));
                let forgotten: Vec<String> = sessions.iter()
                    .filter(|(id, s)| s.launched_at.is_none() && ignored.contains(*id) && !launched.contains(id.as_str()))
                    .map(|(id, _)| id.clone()).collect();
                for id in forgotten {
                    sessions.remove(&id);
                    forget_detected(&app, &id);
                }
            }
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
                let playstation_emulator = matches!(name.as_str(), "rpcs3.exe" | "vita3k.exe");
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
                        let mut owners = owners_of(&matched, requested.map(|launch| launch.id.as_str()), path.as_deref());
                        if owners.is_empty() {
                            owners.extend(sharing(&matched, |id| sessions.get(id).is_some_and(|session| session.launched_at.is_some())));
                        }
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
                // A local game started through its own launcher: what the launcher started is the game,
                // wherever it is installed, and once it has a window the launcher no longer counts.
                #[cfg(windows)]
                let owners = match crate::game_process::standing_of(pid) {
                    Some((id, crate::game_process::Standing::Game)) => vec![id],
                    Some((id, crate::game_process::Standing::Launcher)) if owners.is_empty() => vec![id],
                    Some((id, crate::game_process::Standing::LauncherLeft)) =>
                        owners.into_iter().filter(|owner| *owner != id).collect(),
                    _ => owners,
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
                        if playstation_emulator && !sessions.contains_key(&id)
                            && pending.as_ref().is_some_and(|launch| launch.id == id && launch.pid == Some(pid))
                            && crate::launch_curtain::configuration_for_game(&id).is_some_and(|hwnd| window_owner(hwnd) == pid) {
                            continue;
                        }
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
                            if !compositor_off(id) { crate::window_maximizer::follow_game(process.pid, process.created); }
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
                    let Some(exited) = observed_game_exit(id, Some(requested)) else { continue; };
                    let Some(candidates) = pids.get(id) else { continue; };
                    if let Some(process) = tracked_surface(&app, id, candidates, window, true) {
                        watch_game_exit(id, requested, process.pid, process.created);
                        if !compositor_off(id) { crate::window_maximizer::follow_game(process.pid, process.created); }
                        continue;
                    }
                    // A broad match under the install folder can outlive the renderer. Keep
                    // these exact processes from reopening this session at the next snapshot.
                    // Those born after the exit, early in the launch, are the publisher's relaunch.
                    let exited_at = filetime_at(exited);
                    let (relaunch, stale) = split_relaunched(candidates.iter()
                        .map(|&pid| (pid, current_game_process(&sys, pid).map(|process| process.created))),
                        exited_at, requested.elapsed() < RELAUNCH_WINDOW);
                    if !relaunch.is_empty() {
                        retire_game_processes(&sys, stale, retired.entry(id.clone()).or_default(), &mut managed_game_pids);
                        pids.insert(id.clone(), relaunch);
                        continue;
                    }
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
                        // A game that restarts itself (SMB1R, a Godot game, did on its first start) runs on
                        // in a process born after the one that drew the window: that one keeps the session.
                        let early = sessions.get(id).is_none_or(|session| session.since.elapsed() < RELAUNCH_WINDOW);
                        let (relaunch, stale) = split_relaunched(candidates.iter().filter(|&&pid| pid != renderer.pid)
                            .map(|&pid| (pid, current_game_process(&sys, pid).map(|process| process.created))),
                            renderer.created, early);
                        let mut stale: HashSet<u32> = stale;
                        stale.insert(renderer.pid);
                        retire_game_processes(&sys, stale.into_iter().filter(|pid| candidates.contains(pid)).collect(),
                            retired.entry(id.clone()).or_default(), &mut managed_game_pids);
                        if relaunch.is_empty() {
                            alive.remove(id);
                        } else {
                            crate::log::info(&format!("session {id}: the game restarted itself, following pid(s) {relaunch:?}"));
                            pids.insert(id.clone(), relaunch);
                        }
                    }
                    false
                });
                if managed_game_pids.contains(&front_process) {
                    crate::gaming_mode::game_borderless(window as isize, owner);
                } else {
                    app_return::fit_launched_app(&app, window, owner);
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
                crate::guide::shortcuts_follow_front();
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
                        let minutes = s.uncredited_minutes(s.since.elapsed().saturating_sub(crate::system::asleep(s.since, Instant::now())).as_secs(), false);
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
            #[cfg(windows)]
            let mut steam_app = None;
            for (id, s) in sessions.iter_mut().filter(|(id, _)| !alive.contains(*id)) {
                if periodic { s.misses += 1; }
                #[cfg(windows)]
                let native_exit = observed_game_exit(id, s.launched_at);
                #[cfg(not(windows))]
                let native_exit = None;
                // Only the exit of a window the player saw ends the session at once. A launcher stub
                // or a splash that never drew the game is often closed by its publisher for a
                // relaunch, so it waits like a missing process does.
                #[cfg(windows)]
                let final_exit = native_exit.is_some() && observed_exit_confirmed(id, s.launched_at);
                #[cfg(not(windows))]
                let final_exit = native_exit.is_some();
                #[cfg(windows)]
                let steam = id.strip_prefix("steam:").and_then(|appid| appid.parse::<u32>().ok()).map(|appid|
                    appid != 0 && *steam_app.get_or_insert_with(steam_running_app) == Some(appid));
                #[cfg(not(windows))]
                let steam = None;
                // Steam no longer runs it: nobody is going to start it again.
                let final_exit = final_exit || (native_exit.is_some() && steam == Some(false));
                let launched_for = s.launched_at.map(|at| at.elapsed().saturating_sub(POLL * s.misses));
                let allowed = missing_polls_allowed(s.since.elapsed(), launched_for, steam);
                if final_exit || (periodic && s.misses >= allowed) || closed.contains(id) {
                    ended.push((id.clone(), native_exit));
                }
            }
            for (id, native_exit) in ended {
                // A new launch of the same title must not be cleared by its previous process.
                let pending = native_exit.map(|_| PENDING.lock().unwrap_or_else(|e| e.into_inner()));
                if pending.as_ref().is_some_and(|guard| guard.as_ref().is_some_and(|launch| launch.id == id)) { continue; }
                if sessions.get(&id).is_some_and(|session| finish(&app, &id, session, native_exit, closed.contains(&id))) {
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
                        if finish(&app, &waiting.id, &session, Some(exit), closed.contains(&waiting.id)) { *pending = None; }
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
            {
                // Each process a session runs on is waited on, so its exit wakes the tracker at once.
                let followed: Vec<_> = {
                    let pids = PIDS.lock().unwrap_or_else(|e| e.into_inner());
                    sessions.keys().filter_map(|id| pids.get(id)).flatten()
                        .filter_map(|&pid| current_game_process(&sys, pid)).collect()
                };
                let all_followed = exit_waits.follow(&followed);
                let waiting = PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_some();
                let closing = !CLOSED.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
                settling = tracker_settling(waiting || closing, all_followed, sessions.iter().map(|(id, s)| (
                    s.misses > 0 || !alive.contains(id), s.since.elapsed(), crate::launch_curtain::watching(id))));
                managed_front = managed_game_pids.iter()
                    .filter_map(|&pid| current_game_process(&sys, pid).map(|process| (pid, process.created))).collect();
            }
            #[cfg(windows)]
            let running = app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if launch_windows::close_finished(&running) { back_from_partner_window(&app); }
        }
    });
}

/// A launcher window that came to the front after the game has been put away (launcher_windows.rs
/// put_away_partner_front): Aster takes the screen back, the same way it does after a game.
#[cfg(windows)]
fn back_from_partner_window(app: &AppHandle) {
    if crate::guide::presented() || !crate::app_controller::input_desktop_matches() { return; }
    crate::log::info("launcher window after the game put away, returning to Aster");
    to_front(app);
    let Some(main) = app.get_window("main").and_then(|window| window.hwnd().ok()).map(|window| window.0 as isize) else { return };
    let _ = app.run_on_main_thread(move || {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        // Minimizing the launcher can leave the desktop in front, and Windows may refuse Aster the plain request.
        if unsafe { GetForegroundWindow() } as isize != main && !crate::guide::presented()
            && crate::app_controller::input_desktop_matches() {
            focus_window_firmly(main as windows_sys::Win32::Foundation::HWND);
        }
    });
}

/// Whether the tracker must keep its short timer: a launch or a close is in progress, a process
/// could not be waited on, or a session is missing, younger than its restart window, or still
/// followed by the launch curtain. As long as any of these holds, it works as it always has.
#[cfg_attr(not(windows), allow(dead_code))]
fn tracker_settling(busy: bool, all_followed: bool, sessions: impl IntoIterator<Item = (bool, Duration, bool)>) -> bool {
    busy || !all_followed || sessions.into_iter().any(|(missing, running_for, curtain)|
        missing || curtain || running_for < RESTART_WINDOW)
}

#[test]
fn the_short_timer_stays_until_every_session_is_settled_and_followed() {
    let settled = (false, RESTART_WINDOW, false);
    assert!(!tracker_settling(false, true, []));
    assert!(!tracker_settling(false, true, [settled]));
    assert!(tracker_settling(true, true, [settled]));
    assert!(tracker_settling(false, false, [settled]));
    assert!(tracker_settling(false, true, [settled, (true, RESTART_WINDOW, false)]));
    assert!(tracker_settling(false, true, [(false, Duration::from_secs(30), false)]));
    assert!(tracker_settling(false, true, [(false, RESTART_WINDOW, true)]));
}

/// The short tick between full scans: what follows the window in front, without reading every
/// process again. A managed game's window keeps its borderless fit, as on every full scan.
#[cfg(windows)]
fn light_tick(app: &AppHandle, managed: &HashMap<u32, u64>) {
    check_front(app);
    let window = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    let owner = window_owner(window);
    let front_process = if exe_of(owner).is_some_and(|exe| file_name(&exe).eq_ignore_ascii_case("ApplicationFrameHost.exe")) {
        foreground_frame_pid(window, owner).unwrap_or(owner)
    } else { owner };
    let managed_in_front = managed.get(&front_process)
        .is_some_and(|&created| crate::launch_curtain::live_process_creation(front_process) == Some(created));
    if managed_in_front {
        crate::gaming_mode::game_borderless(window as isize, owner);
    } else {
        app_return::fit_launched_app(app, window, owner);
    }
    let running = app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if launch_windows::close_finished(&running) { back_from_partner_window(app); }
}

#[cfg(windows)]
fn current_game_process(sys: &System, pid: u32) -> Option<crate::audio_devices::GameProcess> {
    let started = sys.process(sysinfo::Pid::from_u32(pid))?.start_time();
    let created = crate::launch_curtain::live_process_creation(pid)?;
    let unix = (created / 10_000_000).checked_sub(11_644_473_600)?;
    (started == unix).then_some(crate::audio_devices::GameProcess { pid, created })
}

pub(crate) fn is_app(app: &AppHandle, id: &str) -> bool {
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
    #[cfg(windows)]
    crate::epic_overlay::hide_again(state.dir(), id);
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
        crate::game_power::follow(app);
        crate::lossless_scaling::game_started(app, id);
        // A GOG game's box with only OK, which its fullscreen window can cover (gog_dialog.rs).
        #[cfg(windows)]
        crate::gog_dialog::watch(app, id);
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

/// Whether a session's running time moves its "last used" date. Only a game's does. An app is used when it is
/// opened or brought back from Aster (`started`, `mark_app_used`): an app left open in the background (Spotify,
/// a browser) was stamped again every minute and when it closed, and pushed the app just opened off first place.
fn stamps_use(session: &Session) -> bool { running_time_stamps_use(session.game) }

fn running_time_stamps_use(game: bool) -> bool { game }

/// An app opened or brought back from Aster leads the Apps shelf, sites (YouTube, Twitch) included: they never
/// reach `started`, so their use was kept only in the page's memory and lost at the next library read.
pub(crate) fn mark_app_used(app: &AppHandle, id: &str) {
    if is_app(app, id) { persist_activity(app, id, 0, true); }
}

fn finish(app: &AppHandle, id: &str, session: &Session, native_exit: Option<Instant>, closed_by_aster: bool) -> bool {
    let closed_by_aster = closed_by_aster || asked_to_close(id);
    #[cfg(windows)]
    let mut observation = None;
    #[cfg(not(windows))]
    let observation: Option<(bool, Option<u32>)> = None;
    #[cfg(windows)]
    let mut curtain_owns_return = false;
    #[cfg(windows)]
    if session.game {
        let mut watches = GAME_EXITS.lock().unwrap_or_else(|e| e.into_inner());
        let watch = watches.get(id).filter(|watch| Some(watch.launched_at) == session.launched_at);
        if native_exit.is_some() && watch.and_then(|watch| watch.exited_at) != native_exit { return false; }
        observation = watch.map(|w| (w.surface_confirmed, w.exit_code));
        let renderer_exit = watch.filter(|w| native_exit.is_some() && w.surface_confirmed)
            .and_then(|w| w.exit_code.filter(|code| *code != 0).map(|code| (w.process, code)));
        if watch.is_some() { watches.remove(id); }
        drop(watches);
        if let Some((process, code)) = renderer_exit {
            crate::diagnostics::record_renderer_exit(id, process.pid, process.created, code);
        }
        if let Some(requested_at) = session.launched_at {
            crate::dualsense_xbox::end(id, requested_at);
            curtain_owns_return = crate::launch_curtain::session_ended(id, requested_at);
        } else { crate::dualsense_xbox::stop_live(id, false); }
    }
    let state = app.state::<AppState>();
    // The game was gone for every missed poll. The hours the PC slept with the game open were not played.
    let asleep = crate::system::asleep(session.since, native_exit.unwrap_or_else(Instant::now)).as_secs();
    let seconds = native_exit.map_or_else(
        || session.since.elapsed().as_secs().saturating_sub(POLL.as_secs() * session.misses as u64),
        |exited| exited.saturating_duration_since(session.since).as_secs(),
    ).saturating_sub(asleep);
    // Only the watch that survived the relaunch check belongs to this session.
    let surface = observation.map(|(v, _)| v.to_string()).unwrap_or_else(|| "unknown".into());
    let code = observation.and_then(|(_, c)| c).map(|v| v.to_string()).unwrap_or_else(|| "unknown".into());
    crate::log::info(&format!(
        "session ended {id}: process_exit={} missed_polls={} closed_by_aster={closed_by_aster} elapsed_s={seconds} surface_confirmed={surface} exit_code={code}",
        native_exit.is_some(), session.misses
    ));
    let an_app = !session.game;
    // A game that didn't stay, like one refused its license at launch, hasn't been played.
    // Time in an app isn't playtime, but when it was last used orders the Apps tab.
    if seconds > 0 {
        persist_activity(app, id, session.uncredited_minutes(seconds, true), stamps_use(session));
        crate::playtime_sync::record(app, session.playtime_target.as_ref(), session.started_at, seconds);
    }
    // Saves changed during the session go to the store's cloud (GOG games Aster installed).
    if !an_app {
        crate::cloud_saves::after_session(app, id);
        #[cfg(windows)]
        crate::in_game::after_session(app, id, closed_by_aster, observation.and_then(|(_, code)| code));
        crate::optiscaler::after_session(app, id, seconds, closed_by_aster, session.launched_at.is_some(),
            observation.is_some_and(|(seen, _)| seen), observation.and_then(|(_, code)| code));
    }
    state.running.lock().unwrap_or_else(|e| e.into_inner()).retain(|r| r.id != id);
    #[cfg(windows)]
    epic_over(app, id);
    #[cfg(windows)]
    if session.game {
        let ubisoft = id.starts_with("ubisoft:") || crate::find_game(&state, id)
            .as_ref().is_some_and(crate::launch_curtain::uses_ubisoft);
        launch_windows::game_closed(id, ubisoft, session.launched_at.is_some());
        if ubisoft && session.launched_at.is_some() { launch_windows::stay_above_connect_sync(app); }
    }
    PIDS.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    #[cfg(windows)]
    if session.game { free_cursor_after_close(); }
    #[cfg(windows)]
    GAME_CLOSE_PROCESSES.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    let what = if an_app { "app closed" } else { "session end" };
    crate::log::info(&format!("{what} {id} after {seconds}s"));
    let _ = app.emit("game-stopped", Stopped { id: id.to_string(), seconds });
    // Its launcher writes the time played and what was unlocked as the game closes.
    #[cfg(windows)]
    if let Some(source) = std::iter::once("recomp").chain(crate::library::launchers::SOURCES).find(|source| id.split_once(':').is_some_and(|(own, _)| own == *source)) {
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(5));
            crate::library::watch::refresh_now(&app, &[source]);
        });
    }
    // E92: RPCS3 makes its trophy folder on its first run; the first game after that links it.
    if !an_app { crate::achievement_links::auto_link_rpcs3(app.clone()); }
    // A game Aster started and saw end only by its processes going away leaves the desktop in
    // front: bring Aster back, as the native exit watch does for the games it can follow.
    #[cfg(windows)]
    if session.game && !curtain_owns_return && session.launched_at.is_some() && native_exit.is_none()
        && game_return::desktop_in_front() && !crate::guide::presented()
        && crate::app_controller::input_desktop_matches()
        && app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()).iter().all(|other| !other.detected) {
        crate::log::info(&format!("session end {id}: desktop in front, returning to Aster"));
        to_front(app);
    }
    #[cfg(windows)]
    if session.game { close_left_launcher(app, id); }
    true
}

/// The window in front is this program's, or one of a program it started, and not a game's.
#[cfg(windows)]
pub(crate) fn program_in_front_of(program: u32) -> bool {
    let front = window_owner(unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() });
    front == program || crate::pad_front::opened_by(front, &[program]).is_some_and(|_| front != std::process::id())
}

/// Issue #16: the game a local launcher started has ended and only the launcher is still open. It is
/// asked to close, as Alt+F4 would, so the player is back in Aster as after any other game. A launcher
/// that still runs something (a download, a build) is not touched, and one that asks to confirm
/// keeps its window: nothing is ended by force.
#[cfg(windows)]
fn close_left_launcher(app: &AppHandle, id: &str) {
    let launchers = crate::game_process::left_behind(id);
    if launchers.is_empty() { return; }
    let front = window_owner(unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() });
    for &(pid, created) in &launchers {
        ask_session_process_to_close(crate::audio_devices::GameProcess { pid, created });
    }
    crate::log::info(&format!("session end {id}: its launcher was left open, asked to close ({} process(es))", launchers.len()));
    // The launcher's window was what the game left in front: Aster takes the screen back.
    if launchers.iter().any(|&(pid, _)| pid == front)
        && app.state::<AppState>().running.lock().unwrap_or_else(|e| e.into_inner()).iter().all(|other| !other.detected) {
        back_from_partner_window(app);
    }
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

    // Called by the curtain worker only. finish() can still hold PENDING on a very short launch.
    pub(crate) fn steam_return_current(app: &AppHandle, id: &str, ticket: u64) -> bool {
        if PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_some() { return false; }
        let state = app.state::<AppState>();
        let running = state.running.lock().unwrap_or_else(|e| e.into_inner());
        app_return::current_ticket(ticket) && !running.iter().any(|game| game.id == id || game.detected)
    }

    /// Whether nothing but the desktop or the taskbar is in front.
    pub(crate) fn desktop_in_front() -> bool {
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

/// A game of Epic's is over, or never came: Epic's overlay is there again, unless it still runs or another one needs it away.
#[cfg(windows)]
fn epic_over(app: &AppHandle, id: &str) {
    // And a Steam that Aster opened for it goes, whatever kind of end this is.
    crate::aurelia_library::put_steam_back(app);
    if !id.starts_with("epic:") { return; }
    let state = app.state::<AppState>();
    let running = state.running.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|game| game.id == id);
    if !running { crate::epic_overlay::show(state.dir(), id); }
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
    // The hours the PC slept are not hours the game took to appear.
    if sessions.contains_key(&p.id) || p.at.elapsed().saturating_sub(crate::system::asleep(p.at, Instant::now())) < limit {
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
    crate::optiscaler::not_started(app, &id);
    #[cfg(windows)]
    epic_over(app, &id);
}

#[cfg(windows)]
pub(crate) fn window_timeout(app: &AppHandle, id: &str, requested_at: Instant) {
    if end_launch(id, requested_at, app) {
        let _ = app.emit("game-launch-timeout", id);
        crate::optiscaler::not_started(app, id);
        epic_over(app, id);
    }
}

/// The player left the game's launcher without starting the game: no notice, Aster is simply back.
pub(crate) fn launcher_closed(app: &AppHandle, id: &str, requested_at: Instant) {
    crate::optiscaler::only_the_launcher(id);
    if end_launch(id, requested_at, app) {
        let _ = app.emit_to("main", "game-launch-dismiss", id);
        #[cfg(windows)]
        epic_over(app, id);
    }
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

/// Library ids the person hid. The choice saved in their data wins over the library copy, which
/// only learns it at the next library read; the copy alone covers launchers hidden by default.
fn hidden_ids(app: &AppHandle) -> HashSet<String> {
    let state = app.state::<AppState>();
    let cache = state.cache.lock().unwrap_or_else(|e| e.into_inner());
    let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
    let in_steam = crate::library::steam_hidden::ids(&user, &cache);
    // An emulator opened by itself is not the launcher's game that uses it: only a launch from Aster says so.
    cache.library.iter().filter(|g| g.source != "custom" && g.emulated_title_path.is_some() || user.meta.get(&g.id).map_or(g.hidden, |meta| meta.hidden) || in_steam.contains(&g.id))
        .map(|g| g.id.clone()).collect()
}

fn followed_despite_hidden(ignored: &HashSet<String>, launched: &HashSet<&str>, id: &str) -> bool {
    !ignored.contains(id) || launched.contains(id)
}

/// A hidden game found running by itself: off the running list, with no playtime or "last
/// played" for the rest of its run.
fn forget_detected(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();
    state.running.lock().unwrap_or_else(|e| e.into_inner()).retain(|r| r.id != id);
    PIDS.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    #[cfg(windows)]
    {
        GAME_CLOSE_PROCESSES.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        GAME_AUDIO_PROCESSES.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    }
    crate::log::info(&format!("session forgotten {id}: hidden"));
    let _ = app.emit("game-stopped", Stopped { id: id.to_string(), seconds: 0 });
}

#[test]
fn hidden_games_are_followed_only_when_aster_launched_them() {
    let ignored: HashSet<String> = ["steam:lossless".to_owned()].into();
    let none = HashSet::new();
    assert!(!followed_despite_hidden(&ignored, &none, "steam:lossless"));
    assert!(followed_despite_hidden(&ignored, &none, "steam:other"));
    let launched: HashSet<&str> = ["steam:lossless"].into();
    assert!(followed_despite_hidden(&ignored, &launched, "steam:lossless"));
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

/// Tracks how long no visible window has held the foreground while focus recovery is armed.
/// Whenever recovery is paused (launch curtain, Home panel, non-gaming mode, or no single game running),
/// the timer resets so a fresh grace window begins once recovery is armed again.
#[derive(Default)]
struct EmptyFront {
    since: Option<Instant>,
    tries: u8,
}

impl EmptyFront {
    fn reset(&mut self) {
        self.since = None;
        self.tries = 0;
    }

    fn due(&mut self, now: Instant) -> Option<(Duration, u8)> {
        let since = *self.since.get_or_insert(now);
        let elapsed = now.saturating_duration_since(since);
        if !focus_recovery_due(elapsed, self.tries) { return None; }
        self.tries += 1;
        Some((elapsed, self.tries))
    }
}

/// Valve's gamescope never leaves input focus empty while a game runs: it falls back to the game's window.
/// Andrea, 16 Dec (Assassin's Creed Syndicate): after the game's display mode changes Windows had no window
/// in front for a minute and a half, so the game was gone and the pad reached nothing. Aster brings the one
/// running game back; when the game will not come, Aster itself comes forward, where the pad always works.
#[cfg(windows)]
fn keep_game_in_front(app: AppHandle) {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let mut empty = EmptyFront::default();
    let mut tick = 0u32;
    let mut screen_kept_on = false;
    let mut hang = signals::HangWatch::default();
    let mut shown: Vec<crate::audio_devices::GameProcess> = Vec::new();
    loop {
        std::thread::sleep(Duration::from_millis(250));
        tick = tick.wrapping_add(1);
        if tick % 2 == 0 {
            // A game whose window has just gone, however it was closed, is giving the graphics card back.
            let open = open_game_processes();
            let gone: Vec<_> = shown.iter().copied().filter(|process| !open.contains(process)).collect();
            if !gone.is_empty() { crate::crash_watch::game_ending(gone); }
            shown = open;
        }
        if tick % 8 == 0 {
            keep_screen_on_while_playing(&app, &mut screen_kept_on);
            // Open item 80: a game frozen while quitting left the player in front of it with no way back.
            let state = app.state::<AppState>();
            let running: Vec<String> = state.running.lock().unwrap_or_else(|e| e.into_inner()).iter()
                .filter(|session| session.detected).map(|session| session.id.clone()).collect();
            let games: Vec<String> = running.into_iter()
                .filter(|id| crate::find_game(&state, id).is_some_and(|game| !game.is_app())).collect();
            signals::check_hang(&app, &games, &mut hang);
        }
        let front = unsafe { GetForegroundWindow() };
        // Gamescope never lets a game minimize itself away (it fakes the iconic state and keeps the
        // window shown): on Windows a game that minimized itself leaves the desktop or the taskbar in
        // front, and that counts as empty here too.
        // The foreground can also be held by a window nobody sees.
        let owner = window_owner(front);
        if (!front.is_null() && owner != 0 && !unseen_in_front(front) && !game_return::desktop_in_front())
            || !crate::gaming_mode::active() || crate::guide::presented()
            || crate::launch_curtain::covering_main() || crate::sleep_rest::active()
            || crate::launch_curtain::preparing_cover() || !crate::app_controller::input_desktop_matches()
        {
            empty.reset();
            continue;
        }
        let state = app.state::<AppState>();
        let running: Vec<String> = state.running.lock().unwrap_or_else(|e| e.into_inner()).iter()
            .filter(|session| session.detected).map(|session| session.id.clone()).collect();
        let games: Vec<String> = running.into_iter()
            .filter(|id| crate::find_game(&state, id).is_some_and(|game| !game.is_app())).collect();
        let [id] = games.as_slice() else {
            empty.reset();
            continue;
        };
        let Some((elapsed, tries)) = empty.due(Instant::now()) else { continue };
        let back = switch_to(&app, id);
        crate::log::warn(&format!("focus keeper: no game window in front for {} ms during {id}; game brought back={back} (try {tries})",
            elapsed.as_millis()));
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
    // A game at rest, or a PC that woke by itself with nobody there, is not being played: it may go back to sleep.
    let playing = !crate::sleep_rest::active() && crate::system::nobody_came().is_none()
        && ids.iter().any(|id| crate::find_game(&state, id).is_some_and(|game| !game.is_app()));
    if playing == *kept_on { return; }
    let flags = if playing { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
    if unsafe { SetThreadExecutionState(flags) } == 0 {
        return crate::log::warn("screen keep-on: Windows refused the request");
    }
    *kept_on = playing;
    crate::log::info(if playing { "screen keep-on: a game is running, the screen stays on" }
        else { "screen keep-on: no game being played, normal screen timeout again" });
}

#[cfg(windows)]
unsafe extern "system" fn front_changed(_hook: windows_sys::Win32::UI::Accessibility::HWINEVENTHOOK, event: u32, hwnd: windows_sys::Win32::Foundation::HWND, object: i32, child: i32, _thread: u32, event_tick: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZESTART};
    if let Some(app) = WATCHING.get() {
        if event == EVENT_SYSTEM_FOREGROUND {
            crate::steam_update_client::foreground_changed();
            crate::launch_curtain::foreground_changed(hwnd, event_tick);
            game_return::foreground_changed();
            crate::game_resources::release();
            crate::gaming_mode::emulator_screen::refresh();
            check_front(app);
            crate::guide::shortcuts_follow_front();
            // A game starting or ending usually changes the window in front: look at the processes now.
            signals::wake_tracker();
        } else if event == EVENT_SYSTEM_MINIMIZESTART || (object == 0 && child == 0 && matches!(event, EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE)) {
            if event == EVENT_SYSTEM_MINIMIZESTART { crate::gaming_mode::game_minimizing(hwnd); }
            if event == EVENT_OBJECT_DESTROY { app_return::forget_window(hwnd); }
            app_return::observe_window_change(app, hwnd);
            app_return::offspring_window_left(app, hwnd, event == EVENT_OBJECT_DESTROY);
        }
    }
}

/// A window that appeared without getting the front.
#[cfg(windows)]
pub(crate) fn window_opened_behind(hwnd: windows_sys::Win32::Foundation::HWND) { app_return::window_opened_behind(hwnd); }

/// Tells the page when the window in front starts or stops being an app's.
fn check_front(app: &AppHandle) {
    #[cfg(windows)]
    {
        crate::gaming_mode::sync_game_layer();
        app_return::observe(app, None);
        app_return::follow_offspring();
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
pub(crate) fn app_navigation_id(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<String> {
    app_return::navigation_app_id(hwnd)
}

#[cfg(windows)]
pub(crate) fn browser_navigation_window(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    app_return::browser_navigation_window(hwnd)
}

#[cfg(windows)]
pub(crate) fn native_dialog_navigation_window(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GA_ROOTOWNER};
    if window_owner(hwnd) != std::process::id() { return false; }
    let owner = unsafe { GetAncestor(hwnd, GA_ROOTOWNER) };
    window_owner(owner) == std::process::id() && app_return::owned_native_dialog(hwnd, owner)
}

#[cfg(windows)]
pub(crate) fn follow_dashboard_app(app: &AppHandle, hwnd: windows_sys::Win32::Foundation::HWND, pid: u32, created: u64) {
    app_return::bind_selection(app, hwnd, pid, created);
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
        if let Some(tracker) = TRACKER_THREAD.get() { tracker.unpark(); }
    }

    #[derive(Clone, Copy)]
    struct Presented {
        hwnd: isize,
        owner: u32,
        content: u32,
    }

    // The visible app can itself be owned by a hidden helper. GA_ROOTOWNER
    // then points past the window Aster followed, to a root shared by siblings.
    fn window_and_owners(mut window: HWND) -> impl Iterator<Item = HWND> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindow, GW_OWNER};
        std::iter::once(window).chain(std::iter::from_fn(move || {
            let owner = unsafe { GetWindow(window, GW_OWNER) };
            if owner.is_null() || owner == window { return None; }
            window = owner;
            Some(owner)
        }).take(32))
    }

    impl Presented {
        fn same_contents(self) -> bool {
            let window = self.hwnd as HWND;
            window_owner(window) == self.owner && (self.owner == self.content || frame_content(window, self.owner) == Some(self.content))
        }

        fn owns_window(self, window: HWND) -> bool {
            if !self.same_contents() { return false; }
            let root = self.hwnd as HWND;
            if window == root { return true; }
            if !window_and_owners(window).any(|ancestor| ancestor == root) { return false; }
            let owner = window_owner(window);
            owner == self.content || (owner == self.owner && frame_content(window, owner) == Some(self.content))
        }
    }

    /// The package an app opened from Aster belongs to, from its `shell:AppsFolder\…!App` launch.
    fn launch_family(game: &Game) -> Option<String> {
        let Launch::Uri { uri } = &game.launch else { return None; };
        package_aumid(uri).and_then(app_id_family).map(str::to_ascii_lowercase)
    }

    /// Whether the window's process is the app Aster opened. A packaged app (Terminal, the Store) or a
    /// single-instance program (Task Manager) can hand the request to a copy that was already running and
    /// end: the window then belongs to that other process, of the same package or the very same program.
    fn launched_by_request(request: &Handoff, pid: u32, exe: &str, live: impl Fn(u32) -> Option<u64>,
        family: impl FnOnce() -> Option<String>) -> bool {
        let Some(launched) = request.pid else { return true; };
        let Some(created) = request.native_created else { return true; };
        if launched == pid { return live(pid) == Some(created); }
        if request.family.as_deref().is_some_and(|expected| family().is_some_and(|own| own.eq_ignore_ascii_case(expected))) {
            return true;
        }
        let same_program = request.target.as_ref().and_then(|target| target.exact_exe.as_deref()) == Some(normalize_path(exe).as_str());
        same_program && live(launched) != Some(created)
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
        /// Lowercase package family of a packaged app, from its launch.
        family: Option<String>,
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
                ticket, id: Some(game.id.clone()), browser: false, target, pid, native_created, family: launch_family(game),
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
        *handoff = Some(Handoff { ticket, id, browser: false, target: None, pid: Some(pid), native_created: Some(created), family: None,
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
        *handoff = Some(Handoff { ticket, id: None, browser: false, target: None, pid: None, native_created: None, family: None, requested: Instant::now(),
            presented: Some(presented), fitted: None, departed: None, retry: false });
        drop(handoff);
        bind_navigation(presented, None, false);
        maximize_root(presented);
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
        bind_navigation(presented, id.clone(), true);
        *state = Some(Handoff { ticket, id, browser: true, target: None, pid: None, native_created, family: None,
            requested: Instant::now(), presented: Some(presented), fitted: None, departed: None, retry: false });
        drop(state);
        maximize_root(presented);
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
            pid = frame_content(window, owner)?;
            exe = exe_of(pid)?;
        }
        let name = file_name(&exe);
        let tracked_process = request.pid == Some(pid);
        let family = || crate::launch_curtain::package_family(pid);
        if !launched_by_request(request, pid, &exe, crate::launch_curtain::live_process_creation, family) { return None; }
        let same_package = request.family.as_deref().is_some_and(|expected| family().is_some_and(|own| own.eq_ignore_ascii_case(expected)));
        (!name.eq_ignore_ascii_case("explorer.exe") && (tracked_process || same_package
            || request.target.as_ref().is_some_and(|target| matches_exe(target, Some(&exe), name))))
            .then_some(Presented { hwnd: window as isize, owner, content: pid })
    }

    // The foreground handoff ends on Alt+Tab. Keep the pad binding until the
    // window itself goes away, including its owned dialogs and hosted content.
    #[derive(Clone)]
    struct Navigation {
        root: Presented,
        created: u64,
        id: Option<String>,
        browser: bool,
    }

    static NAVIGATION: Mutex<Vec<Navigation>> = Mutex::new(Vec::new());

    pub(super) fn forget_window(hwnd: HWND) {
        NAVIGATION.lock().unwrap_or_else(|e| e.into_inner()).retain(|n| n.root.hwnd != hwnd as isize);
    }

    fn bind_navigation(root: Presented, id: Option<String>, browser: bool) {
        let Some(created) = crate::launch_curtain::live_process_creation(root.content) else { return; };
        let mut history = NAVIGATION.lock().unwrap_or_else(|e| e.into_inner());
        history.retain(|n| n.root.hwnd != root.hwnd);
        if history.len() >= 64 { history.remove(0); }
        history.push(Navigation { root, created, id, browser });
    }

    fn nearest_binding(history: &[Navigation], hwnd: HWND) -> Option<Navigation> {
        if history.is_empty() { return None; }
        window_and_owners(hwnd).find_map(|ancestor| {
            history.iter().rev().find(|item| item.root.hwnd == ancestor as isize).cloned()
        })
    }

    fn navigation(hwnd: HWND) -> Option<Navigation> {
        if unsafe { GetForegroundWindow() } != hwnd || !usable(hwnd) { return None; }
        let item = nearest_binding(&NAVIGATION.lock().unwrap_or_else(|e| e.into_inner()), hwnd)?;
        (item.root.owns_window(hwnd) && crate::launch_curtain::live_process_creation(item.root.content)
            == Some(item.created) && unsafe { GetForegroundWindow() } == hwnd).then_some(item)
    }

    // A selection in Window Management authorizes this exact foreground
    // window, including a system app opened outside Aster. Exclude unknown
    // programs and games, and keep an app's original per-title preference.
    pub(super) fn bind_selection(app: &AppHandle, hwnd: HWND, pid: u32, created: u64) {
        if navigation(hwnd).is_some() || !usable(hwnd) || window_owner(hwnd) != pid
            || crate::launch_curtain::live_process_creation(pid) != Some(created)
            || !crate::app_controller::input_desktop_matches()
            // Item 14: Task Manager and other administrator windows are followed too; the signed helper
            // gives them the pad (setup_pad::follow_elevated).
            || !(crate::app_controller::permits_game_input(hwnd) || crate::app_controller::elevated(hwnd))
            || foreground_is_tracked_game(hwnd) { return; }
        let Some(image) = exe_of(pid) else { return; };
        let content = if file_name(&image).eq_ignore_ascii_case("applicationframehost.exe") {
            let Some(child) = frame_content(hwnd, pid) else { return; };
            child
        } else { pid };
        let Some(exe) = exe_of(content) else { return; };
        if window_game_id(content).is_some_and(|id| !id.starts_with("app:")) { return; }
        let path = normalize_path(&exe);
        let system = std::env::var_os("SystemRoot").is_some_and(|base| {
            let windows = Path::new(&base);
            [r"ImmersiveControlPanel\SystemSettings.exe", r"System32\control.exe",
                r"System32\SystemPropertiesAdvanced.exe", r"System32\sndvol.exe",
                r"System32\notepad.exe", r"System32\Taskmgr.exe"].iter()
                .any(|image| normalize_path(&windows.join(image).to_string_lossy()) == path)
                || (is_explorer_folder(hwnd) && normalize_path(&windows.join("explorer.exe").to_string_lossy()) == path)
        });
        let mut matches = app_targets(app).into_iter().filter(|target| frame_matches(Some(target), &exe));
        let id = matches.next().map(|t| t.id);
        if (!system && id.is_none()) || matches.next().is_some() { return; }
        let root = Presented { hwnd: selection_root(hwnd, pid, window_present) as isize, owner: pid, content };
        if !root.same_contents() || unsafe { GetForegroundWindow() } != hwnd { return; }
        bind_navigation(root, id, false);
        // Item 14: a window chosen in Gestione finestre is framed like one Aster opened.
        maximize_root(root);
        crate::diagnostics::record_window_event("app-window-selected");
    }

    /// The window a selection binds. A folder picker chosen in Window Management sits on its installer: bound
    /// alone, the installer was not followed once the picker closed, and the pad stopped driving it. The
    /// selection binds the highest visible owner of the same process, never a hidden helper or another program.
    fn selection_root(hwnd: HWND, pid: u32, present: impl Fn(HWND) -> bool) -> HWND {
        window_and_owners(hwnd).take_while(|&window| window == hwnd || window_owner(window) == pid && present(window))
            .last().unwrap_or(hwnd)
    }

    // The test desktop cannot own real foreground. Exercise binding and ownership
    // directly, without registering a live app or touching its activation state.
    #[cfg(test)]
    pub(super) fn test_modal_binding(root: HWND, window: HWND, process: crate::audio_devices::GameProcess) -> bool {
        let pid = process.pid;
        let history = [Navigation {
            root: Presented { hwnd: root as isize, owner: pid, content: pid },
            created: process.created, id: Some("app:private".into()), browser: false,
        }];
        selection_root(window, pid, window_present) == root &&
            nearest_binding(&history, window).is_some_and(|item| item.root.owns_window(window)
                && crate::launch_curtain::live_process_creation(item.root.content) == Some(item.created))
    }

    pub(super) fn navigation_window(hwnd: HWND) -> bool {
        navigation(hwnd).is_some() || offspring(hwnd).is_some()
    }

    // Andrea, 23 Dec: «non devi far rubare i comandi neanche alle finestre prodotte da quella finestra…
    // quando vedi che non ci sono più né la finestra sorgente né quelle che sono state aperte da quella
    // finestra, allora a quel punto ti riprendi il controllo». A followed window (a store client, a folder,
    // an app) can open windows that are not its dialogs: the client's own install window, a file opened
    // from the folder, an installer. Each one that takes the front straight from a followed window joins
    // that window's group and gets the pad as mouse and keyboard like it; Aster behind receives nothing.
    // When one closes Windows hands the front to the one beneath; Aster comes back only once the source
    // and everything opened from it are gone. Nothing here frames, resizes or closes a window.
    #[derive(Clone, Copy)]
    struct Offspring {
        hwnd: isize,
        pid: u32,
        created: u64,
        /// The followed window the chain started from.
        group: isize,
    }

    #[derive(Clone, Copy)]
    struct LastFollowed {
        hwnd: isize,
        pid: u32,
        created: u64,
        group: isize,
        /// Since when a window of Aster has been in front instead.
        left: Option<Instant>,
    }

    static OFFSPRING: Mutex<Vec<Offspring>> = Mutex::new(Vec::new());
    static LAST_FOLLOWED: Mutex<Option<LastFollowed>> = Mutex::new(None);

    /// A program can close one window a moment before it shows the next (the pages of a setup).
    const REPLACED: Duration = Duration::from_millis(1500);

    /// Whether the window now in front came out of the followed one that was in front before it.
    /// The same program's next window always does, unless the player has been back in Aster for a while.
    /// Another program's window does only straight from a followed window that is still open, and only
    /// with a frame of its own: a bare surface covering the screen is how a game starts, and a game
    /// reads the controller itself.
    fn adopts(same_program: bool, in_aster_for: Option<Duration>, source_open: bool, framed: bool) -> bool {
        if same_program { return in_aster_for.is_none_or(|time| time <= REPLACED); }
        in_aster_for.is_none() && source_open && framed
    }

    fn class_of(hwnd: HWND) -> String {
        let mut class = [0u16; 64];
        let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
        String::from_utf16_lossy(&class[..len])
    }

    fn covers(window: [i32; 4], screen: [i32; 4]) -> bool {
        window[0] <= screen[0] && window[1] <= screen[1] && window[2] >= screen[2] && window[3] >= screen[3]
    }

    fn framed(hwnd: HWND) -> bool {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GetWindowRect, GWL_STYLE, WS_CAPTION};
        if unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32 & WS_CAPTION == WS_CAPTION || class_of(hwnd) == "#32770" {
            return true;
        }
        let mut rect: RECT = unsafe { std::mem::zeroed() };
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if unsafe { GetWindowRect(hwnd, &mut rect) == 0
            || GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) == 0 } { return false; }
        let screen = info.rcMonitor;
        !covers([rect.left, rect.top, rect.right, rect.bottom], [screen.left, screen.top, screen.right, screen.bottom])
    }

    /// The desktop, the taskbar, Start, search and the window switcher: Windows' own surfaces, never
    /// something a followed window opened. Passing through one ends the chain (Alt+Tab to another program).
    fn system_surface(hwnd: HWND, pid: u32) -> bool {
        let class = class_of(hwnd);
        if matches!(class.as_str(), "Windows.UI.Core.CoreWindow" | "XamlExplorerHostIslandWindow" | "MultitaskingViewFrame"
            | "ForegroundStaging" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW") { return true; }
        if !exe_of(pid).is_some_and(|exe| file_name(&exe).eq_ignore_ascii_case("explorer.exe")) { return false; }
        // Explorer's own: a folder, a dialog or the copy progress count, the rest is the shell.
        !(is_explorer_folder(unsafe { GetAncestor(hwnd, GA_ROOTOWNER) }) || matches!(class.as_str(), "#32770" | "OperationStatusWindow"))
    }

    fn a_game(hwnd: HWND, pid: u32) -> bool {
        foreground_is_tracked_game(hwnd) || window_game_id(pid).is_some_and(|id| !id.starts_with("app:"))
    }

    fn offspring(hwnd: HWND) -> Option<Offspring> {
        let found = {
            let list = OFFSPRING.lock().unwrap_or_else(|e| e.into_inner());
            if list.is_empty() || unsafe { GetForegroundWindow() } != hwnd || !usable(hwnd) { return None; }
            window_and_owners(hwnd).find_map(|window| list.iter().rev().find(|child| child.hwnd == window as isize).copied())?
        };
        let pid = window_owner(hwnd);
        (found.pid == pid && crate::launch_curtain::live_process_creation(pid) == Some(found.created) && !a_game(hwnd, pid))
            .then_some(found)
    }

    /// Called at every change of the window in front.
    pub(super) fn follow_offspring() {
        let front = unsafe { GetForegroundWindow() };
        let pid = window_owner(front);
        let mut last = LAST_FOLLOWED.lock().unwrap_or_else(|e| e.into_inner());
        let known = navigation(front).map(|item| item.root.hwnd).or_else(|| offspring(front).map(|child| child.group));
        if let Some(group) = known {
            if let Some(created) = crate::launch_curtain::live_process_creation(pid) {
                *last = Some(LastFollowed { hwnd: front as isize, pid, created, group, left: None });
            }
            return;
        }
        let Some(previous) = *last else { return; };
        // Between two windows nothing, or one still appearing, is in front for a moment.
        if front.is_null() || pid == 0 || !usable(front) { return; }
        if pid == std::process::id() {
            *last = Some(LastFollowed { left: previous.left.or_else(|| Some(Instant::now())), ..previous });
            return;
        }
        *last = None;
        let Some(created) = crate::launch_curtain::live_process_creation(pid) else { return; };
        if system_surface(front, pid) || a_game(front, pid) || !crate::app_controller::input_desktop_matches() { return; }
        let same_program = pid == previous.pid && created == previous.created;
        let source = previous.hwnd as HWND;
        let source_open = window_present(source) && window_owner(source) == previous.pid;
        if !adopts(same_program, previous.left.map(|at| at.elapsed()), source_open, framed(front)) { return; }
        let root = window_and_owners(front).take_while(|&window| window_owner(window) == pid && usable(window)).last().unwrap_or(front);
        {
            let mut list = OFFSPRING.lock().unwrap_or_else(|e| e.into_inner());
            list.retain(|child| child.hwnd != root as isize && unsafe { IsWindow(child.hwnd as HWND) } != 0);
            if list.len() >= 64 { list.remove(0); }
            list.push(Offspring { hwnd: root as isize, pid, created, group: previous.group });
        }
        *last = Some(LastFollowed { hwnd: front as isize, pid, created, group: previous.group, left: None });
        drop(last);
        let program = exe_of(pid).map(|exe| file_name(&exe).to_owned()).unwrap_or_default();
        crate::log::info(&format!("followed window: one more opened from it, the pad stays there (program={program} same={same_program})"));
        crate::diagnostics::record_window_event("followed-window-offspring");
    }

    /// A program that has just started may show its question behind the followed window: Windows gives the
    /// front only to the program the player is using. A titled window of a few-seconds-old program, while a
    /// followed window is in front, is what that window asked for.
    const JUST_STARTED: Duration = Duration::from_secs(20);

    fn comes_forward(followed_in_front: bool, other_program: bool, titled: bool, passive: bool, owned: bool, age: Duration) -> bool {
        followed_in_front && other_program && titled && !passive && !owned && age <= JUST_STARTED
    }

    /// The new program was started by the followed one, by a program that one started, or by Aster on the
    /// player's request. A program that merely starts at the same moment (an updater, something at sign-in)
    /// has another parent and is left where it is.
    fn started_from(pid: u32, followed: u32) -> bool {
        // EA's uninstallers are started by a helper that is gone by the time the question opens.
        if exe_of(pid).is_some_and(|exe| exe.to_ascii_lowercase().contains("\\common files\\eainstaller\\")) { return true; }
        let mut processes = sysinfo::System::new();
        processes.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, sysinfo::ProcessRefreshKind::nothing());
        let own = std::process::id();
        let mut current = pid;
        for _ in 0..3 {
            let Some(parent) = processes.process(sysinfo::Pid::from_u32(current)).and_then(|process| process.parent()) else { return false; };
            let parent = parent.as_u32();
            if parent == followed || parent == own { return true; }
            current = parent;
        }
        false
    }

    /// A window appeared without the front (EA's «Cleanup», 23 Dec: «Uninstall The Saboteur? Yes / No» opened
    /// behind the EA app, where the pad could not reach it). It is brought in front; the change of front
    /// then makes it one of the followed windows.
    pub(super) fn window_opened_behind(hwnd: HWND) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindow, GetWindowLongPtrW, GWL_EXSTYLE, GWL_STYLE, GW_OWNER,
            WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW};
        let front = unsafe { GetForegroundWindow() };
        if front.is_null() || front == hwnd { return; }
        let Some(previous) = *LAST_FOLLOWED.lock().unwrap_or_else(|e| e.into_inner()) else { return; };
        let pid = window_owner(hwnd);
        if pid == 0 || pid == std::process::id() || !usable(hwnd) { return; }
        let Some(created) = crate::launch_curtain::live_process_creation(pid) else { return; };
        let age = Duration::from_nanos(crate::launch_curtain::filetime_now().saturating_sub(created).saturating_mul(100));
        let (style, extended) = unsafe { (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32, GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32) };
        let titled = style & WS_CAPTION == WS_CAPTION || class_of(hwnd) == "#32770";
        let passive = extended & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0;
        let owned = !unsafe { GetWindow(hwnd, GW_OWNER) }.is_null();
        let followed_in_front = previous.left.is_none() && previous.hwnd == front as isize;
        if !comes_forward(followed_in_front, pid != previous.pid, titled, passive, owned, age) { return; }
        if system_surface(hwnd, pid) || a_game(hwnd, pid) || !crate::app_controller::input_desktop_matches() { return; }
        if !started_from(pid, previous.pid) { return; }
        // Aster is not the program in front here: the plain request is refused by Windows.
        let focused = focus_window_firmly(hwnd);
        let program = exe_of(pid).map(|exe| file_name(&exe).to_owned()).unwrap_or_default();
        crate::log::info(&format!("followed window: a program it started opened a window behind it, brought in front (program={program} focused={focused})"));
    }

    #[test]
    fn a_question_opened_behind_a_followed_window_comes_forward_and_nothing_else_does() {
        let now = Duration::from_secs(2);
        assert!(comes_forward(true, true, true, false, false, now));
        // The player is elsewhere, the client's own window, a bare surface, a tool window, a window that
        // belongs to another one, a program that was already running.
        assert!(!comes_forward(false, true, true, false, false, now));
        assert!(!comes_forward(true, false, true, false, false, now));
        assert!(!comes_forward(true, true, false, false, false, now));
        assert!(!comes_forward(true, true, true, true, false, now));
        assert!(!comes_forward(true, true, true, false, true, now));
        assert!(!comes_forward(true, true, true, false, false, Duration::from_secs(90)));
    }

    /// A window closed, hid or is being minimized. For a group that grew beyond its source: the window
    /// beneath gets the front if Windows gave it to nobody or to Aster, and Aster returns once none is left.
    pub(super) fn offspring_window_left(app: &AppHandle, hwnd: HWND, destroyed: bool) {
        let group = {
            let mut list = OFFSPRING.lock().unwrap_or_else(|e| e.into_inner());
            if list.is_empty() { return; }
            let key = hwnd as isize;
            let group = list.iter().find(|child| child.hwnd == key || child.group == key).map(|child| child.group);
            if destroyed { list.retain(|child| child.hwnd != key); }
            group
        };
        let Some(group) = group else { return; };
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(SETTLE);
            let open: Vec<isize> = {
                let mut list = OFFSPRING.lock().unwrap_or_else(|e| e.into_inner());
                list.retain(|child| unsafe { IsWindow(child.hwnd as HWND) } != 0);
                list.iter().filter(|child| child.group == group && window_present(child.hwnd as HWND)
                    && window_owner(child.hwnd as HWND) == child.pid).map(|child| child.hwnd).collect()
            };
            let source_open = window_present(group as HWND) && NAVIGATION.lock().unwrap_or_else(|e| e.into_inner())
                .iter().any(|item| item.root.hwnd == group && item.root.same_contents());
            let front = unsafe { GetForegroundWindow() };
            let own = window_owner(front) == std::process::id();
            let mut last = LAST_FOLLOWED.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(beneath) = open.last().copied().or(source_open.then_some(group)) {
                // Only right after the window closed: a player who went back to Aster stays there.
                let just_now = last.is_some_and(|item| item.group == group
                    && item.left.is_none_or(|at| at.elapsed() <= Duration::from_millis(600)));
                drop(last);
                if just_now && (front.is_null() || own) && !crate::guide::presented() {
                    let focused = focus_window(beneath as HWND);
                    crate::log::info(&format!("followed window: one closed, the one beneath is in front again (focused={focused})"));
                }
                return;
            }
            if last.is_some_and(|item| item.group == group) { *last = None; }
            drop(last);
            if own {
                crate::log::info("followed window: the source and all it opened are closed, Aster is back");
            } else if front.is_null() || !usable(front) || system_surface(front, window_owner(front)) {
                to_front(&app);
                crate::log::info("followed window: the source and all it opened are closed, Aster takes the front");
            }
        });
    }

    #[test]
    fn a_window_opened_from_a_followed_one_is_followed_and_a_game_is_not() {
        let soon = Some(Duration::from_millis(300));
        let later = Some(Duration::from_secs(5));
        // The same program's next window: the store's install window, the next page of a setup.
        assert!(adopts(true, None, true, true));
        assert!(adopts(true, None, false, false));
        assert!(adopts(true, soon, false, true));
        assert!(!adopts(true, later, true, true));
        // Another program: a file opened from the folder, an installer started by the store.
        assert!(adopts(false, None, true, true));
        // Not once the source is closed, not after going back to Aster, not a bare full-screen surface.
        assert!(!adopts(false, None, false, true));
        assert!(!adopts(false, soon, true, true));
        assert!(!adopts(false, None, true, false));
        assert!(covers([0, 0, 3840, 2160], [0, 0, 3840, 2160]));
        assert!(covers([-8, -8, 3848, 2168], [0, 0, 3840, 2160]));
        assert!(!covers([0, 0, 3840, 2112], [0, 0, 3840, 2160]));
    }

    fn dispatch_install(serial: &AtomicU64, dispatch: impl FnOnce() -> Result<(), String>) -> Result<Option<u64>, String> {
        let before = serial.load(Ordering::Acquire);
        dispatch()?;
        // A failed shell request must not revoke a previous handoff. Nor may a
        // slow request replace another launch that arrived while it was pending.
        let next = before.wrapping_add(1);
        Ok(serial.compare_exchange(before, next, Ordering::AcqRel, Ordering::Acquire).ok().map(|_| next))
    }

    fn install_root_remains(root: FittedWindow, owner: u32, visible: bool, birth: impl FnOnce() -> Option<u64>) -> bool {
        // A minimized document remains the registered root. A second document
        // must never inherit the first one's binding merely because of Alt+Tab.
        owner == root.pid && visible && birth().is_none_or(|time| time == root.created)
    }

    fn install_root_live(root: FittedWindow) -> bool {
        let window = root.hwnd as HWND;
        install_root_remains(root, window_owner(window), unsafe { IsWindowVisible(window) != 0 },
            || crate::launch_curtain::live_process_creation(root.pid))
    }

    // ShellExecute can forward an install to an existing client without ever
    // creating a process. A transient splash can also yield to the real client.
    // This does not start a game, change focus or grant input to sibling windows.
    pub(super) fn follow_install(app: AppHandle, images: Vec<String>,
        dispatch: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let Some(ticket) = dispatch_install(&TICKET, dispatch)? else { return Ok(()); };
        let watching = std::thread::Builder::new().name("store-window".into()).spawn(move || {
            let started = Instant::now();
            let mut attached: Option<FittedWindow> = None;
            let mut switching = None;
            while started.elapsed() < Duration::from_secs(20) && current_ticket(ticket) {
                let front = unsafe { GetForegroundWindow() };
                let pid = window_owner(front);
                if let Some(old) = attached {
                    if pid == old.pid && (front as isize == old.hwnd || navigation(front)
                        .is_some_and(|item| item.root.hwnd == old.hwnd && item.created == old.created)) {
                        switching = None;
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                    if pid != old.pid && pid != 0 && pid != std::process::id()
                        && exe_of(pid).is_none_or(|exe| !images.contains(&explorer_path_key(Path::new(&exe)))) { return; }
                    if pid == std::process::id() || front.is_null() || install_root_live(old) {
                        // The next window can appear just before the splash hides.
                        // Do not wait indefinitely over another foreground owner.
                        if switching.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(500) { return; }
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                }
                if pid != 0 && pid != std::process::id() {
                    if !crate::app_controller::input_desktop_matches() || !crate::app_controller::permits_game_input(front)
                        || !usable(front) { return; }
                    let Some(birth) = crate::launch_curtain::live_process_creation(pid) else { return; };
                    let Some(exe) = exe_of(pid) else { return; };
                    if !images.contains(&explorer_path_key(Path::new(&exe))) { return; }
                    let Some(window) = window_and_owners(front).take_while(|&w| window_owner(w) == pid && usable(w)).last()
                        else { return; };
                    if foreground_is_tracked_game(window) || window_game_id(pid).is_some_and(|id| !id.starts_with("app:")) {
                        return;
                    }
                    // A reused client may have been opened as an app. Keep its
                    // preference intact while watching for a replacement window.
                    if let Some(item) = navigation(front) {
                        if item.browser || item.root.owner != pid || item.root.content != pid || item.created != birth { return; }
                        attached = Some(FittedWindow { hwnd: item.root.hwnd, pid, created: birth });
                        switching = None;
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                    let mut registered = app_targets(&app).into_iter().filter(|target| frame_matches(Some(target), &exe));
                    let id = registered.next().map(|target| target.id);
                    let root = Presented { hwnd: window as isize, owner: pid, content: pid };
                    if registered.next().is_some() || !root.owns_window(front)
                        || !crate::app_controller::input_desktop_matches() || !crate::app_controller::permits_game_input(front)
                        || crate::launch_curtain::live_process_creation(pid) != Some(birth) || navigation(front).is_some()
                        || attached.is_some_and(install_root_live)
                        || !current_ticket(ticket) || unsafe { GetForegroundWindow() } != front { return; }
                    bind_navigation(root, id, false);
                    crate::diagnostics::record_window_event("install-client-navigation");
                    check_front(&app);
                    attached = Some(FittedWindow { hwnd: root.hwnd, pid, created: birth });
                    switching = None;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        if watching.is_err() { crate::log::warn("Store window observer unavailable"); }
        Ok(())
    }

    #[test]
    fn a_visible_store_document_blocks_rebinding_until_it_really_disappears() {
        let root = FittedWindow { hwnd: 1, pid: 19, created: 33 };
        assert!(install_root_remains(root, 19, true, || Some(33)));
        assert!(install_root_remains(root, 19, true, || None));
        assert!(!install_root_remains(root, 19, true, || Some(34)));
        assert!(!install_root_remains(root, 19, false, || unreachable!()));
        assert!(!install_root_remains(root, 20, true, || unreachable!()));
    }

    #[test]
    fn failed_or_superseded_install_does_not_replace_an_existing_handoff() {
        let serial = AtomicU64::new(10);
        assert_eq!(dispatch_install(&serial, || Err("failed".into())), Err("failed".into()));
        assert_eq!(serial.load(Ordering::Acquire), 10);
        assert_eq!(dispatch_install(&serial, || {
            serial.store(11, Ordering::Release);
            Ok(())
        }), Ok(None));
        assert_eq!(serial.load(Ordering::Acquire), 11);
        assert_eq!(dispatch_install(&serial, || Ok(())), Ok(Some(12)));
        assert_eq!(serial.load(Ordering::Acquire), 12);
    }

    pub(super) fn navigation_app_id(hwnd: HWND) -> Option<String> {
        navigation(hwnd)?.id
    }

    // Only the requested main window, never a sibling document, owned
    // prompt or splash. A maximized window preserves its native restore size.
    // Item 14: the rules and the keeping-maximized live in window_maximizer.rs, shared with the
    // signed helper for administrator windows.
    fn maximize_root(root: Presented) {
        let hwnd = root.hwnd as HWND;
        // The guide may still be fading out after opening a link or Settings.
        // Never activate a background app, even for an instant.
        if !root.same_contents() || !usable(hwnd) || !crate::app_controller::input_desktop_matches()
            || foreground_is_tracked_game(hwnd) { return; }
        // Windows keeps an administrator window out of Aster's reach: the helper frames it.
        if !crate::app_controller::permits_game_input(hwnd) { return; }
        crate::window_maximizer::fit(hwnd);
        crate::window_maximizer::keep(hwnd, root.owner);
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

    #[test]
    fn a_handed_off_launch_follows_the_same_package_or_program_only() {
        assert_eq!(app_id_family("Microsoft.WindowsStore_8wekyb3d8bbwe!App"), Some("Microsoft.WindowsStore_8wekyb3d8bbwe"));
        assert_eq!(app_id_family("windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel"),
            Some("windows.immersivecontrolpanel_cw5n1h2txyewy"));
        for id in ["Chrome", "Example_short!App", "Example_8wekyb3d8bbwe!", "_8wekyb3d8bbwe!App"] {
            assert_eq!(app_id_family(id), None, "{id}");
        }
        let taskmgr = r"C:\Windows\System32\Taskmgr.exe";
        let request = |family: Option<&str>| Handoff {
            ticket: 1, id: Some("app:fixture".into()), browser: false,
            target: Some(Target { id: "app:fixture".into(), dir: None, exes: vec!["taskmgr.exe".into()],
                exact_exe: Some(normalize_path(taskmgr)), window: true }),
            pid: Some(10), native_created: Some(100), family: family.map(str::to_owned),
            requested: Instant::now(), presented: None, fitted: None, departed: None, retry: false,
        };
        let alive = |pid: u32| (pid == 10 || pid == 20).then_some(if pid == 10 { 100 } else { 200 });
        let gone = |pid: u32| (pid == 20).then_some(200);
        let none = || None::<String>;
        // The launched process itself, only with its own birth.
        assert!(launched_by_request(&request(None), 10, taskmgr, alive, none));
        assert!(!launched_by_request(&request(None), 10, taskmgr, |_| Some(101), none));
        // A copy already running took over: the very same program once the launched one ended.
        assert!(launched_by_request(&request(None), 20, taskmgr, gone, none));
        assert!(!launched_by_request(&request(None), 20, taskmgr, alive, none));
        assert!(!launched_by_request(&request(None), 20, r"C:\Windows\System32\conhost.exe", gone, none));
        // A packaged app answers from another process of its package, never another package.
        let store = Some("microsoft.windowsstore_8wekyb3d8bbwe");
        assert!(launched_by_request(&request(store), 30, r"C:\Program Files\WindowsApps\Store\WinStore.App.exe", alive,
            || Some("Microsoft.WindowsStore_8wekyb3d8bbwe".into())));
        assert!(!launched_by_request(&request(store), 30, r"C:\Program Files\WindowsApps\Other\Other.exe", alive,
            || Some("Microsoft.Other_8wekyb3d8bbwe".into())));
        assert!(!launched_by_request(&request(store), 30, r"C:\Program Files\WindowsApps\Other\Other.exe", alive, none));
        // Nothing launched by process: the app's target decides, as before.
        let mut open = request(None);
        open.pid = None;
        assert!(launched_by_request(&open, 30, r"C:\Elsewhere\any.exe", alive, none));
    }

    pub(super) fn browser_navigation_window(hwnd: HWND) -> bool {
        if unsafe { GetForegroundWindow() } != hwnd || !usable(hwnd) { return false; }
        navigation(hwnd).is_some_and(|item| item.browser)
    }

    pub(super) fn observe_window_change(app: &AppHandle, hwnd: HWND) {
        let relevant = HANDOFF.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|request| request.presented)
            .is_some_and(|presented| presented.hwnd == hwnd as isize);
        if relevant { observe(app, Some(hwnd as isize)); }
    }

    fn presentation_root(foreground: HWND, request: &Handoff, available: impl Fn(HWND) -> bool) -> Option<HWND> {
        let root = unsafe { GetAncestor(foreground, GA_ROOTOWNER) };
        if available(root) { return Some(root); }
        // Only on the first handoff of a newly launched process. app_window
        // still checks its birth; never bind the hidden helper or its siblings.
        let pid = request.pid?;
        if request.presented.is_some() || request.native_created.is_none() || pid == 0
            || window_owner(root) != pid || unsafe { IsWindowVisible(root) } != 0 { return None; }
        window_and_owners(foreground).take_while(|&window| window_owner(window) == pid && available(window)).last()
    }

    pub(super) fn observe(app: &AppHandle, changed: Option<isize>) {
        let foreground = unsafe { GetForegroundWindow() };
        let mut handoff = HANDOFF.lock().unwrap_or_else(|e| e.into_inner());
        let Some(request) = handoff.as_mut() else { return; };
        if changed != Some(foreground as isize) && usable(foreground) {
            let owner = request.presented.filter(|window| window.owns_window(foreground))
                .or_else(|| presentation_root(foreground, request, usable).and_then(|root| app_window(root, request))
                    .filter(|window| window.owns_window(foreground)));
            if let Some(owner) = owner {
                let acquired = request.presented.is_none_or(|old| old.hwnd != owner.hwnd || old.content != owner.content);
                request.presented = Some(owner);
                request.departed = None;
                let acquired = acquired.then(|| (request.id.clone(), request.browser));
                drop(handoff);
                if let Some((id, browser)) = acquired {
                    let wake = id.is_some();
                    bind_navigation(owner, id, browser);
                    maximize_root(owner);
                    crate::diagnostics::record_window_event("app-window-ready");
                    if wake { wake_for_app(); }
                }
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
                    || (usable(foreground) && app_window(foreground, &request).is_some()) || in_another_game(&app)
                    || offspring(foreground).is_some() { return; }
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
    fn nested_picker_follows_only_its_registered_app_or_browser() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW,
            WS_OVERLAPPEDWINDOW, WS_POPUP};
        let null = std::ptr::null_mut();
        let create = |class: &str, owner: HWND| {
            let class: Vec<_> = class.encode_utf16().chain([0]).collect();
            let style = if owner.is_null() { WS_OVERLAPPEDWINDOW } else { WS_POPUP };
            unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), std::ptr::null(), style, 0, 0, 96, 96,
                owner, null, null, std::ptr::null()) }
        };
        let helper = create("STATIC", null);
        let browser = create("STATIC", helper);
        let sibling = create("STATIC", helper);
        let save = create("#32770", browser);
        let picker = create("#32770", save);
        let pid = std::process::id();
        let binding = |window: HWND, browser: bool| Navigation {
            root: Presented { hwnd: window as isize, owner: pid, content: pid },
            created: 1, id: Some(if browser { "site" } else { "app" }.into()), browser,
        };
        let site = binding(browser, true);
        let history = [site.clone(), binding(sibling, false)];
        let owns = [browser, save, picker, sibling, helper].map(|w| site.root.owns_window(w));
        let nested = nearest_binding(&history, picker);
        let other = nearest_binding(&history[..1], sibling);
        let nearest = nearest_binding(&[binding(save, false), site], picker);
        // The real ownership graph stays hidden for the entire test.
        let visible = |window: HWND| window == picker || window == save || window == browser;
        let mut launch = Handoff {
            ticket: 1, id: None, browser: false, target: None, pid: Some(pid), native_created: None, family: None,
            requested: Instant::now(), presented: None, fitted: None, departed: None, retry: false,
        };
        let unknown_birth = presentation_root(picker, &launch, visible);
        launch.native_created = Some(1);
        let first = presentation_root(picker, &launch, visible);
        launch.pid = Some(pid.wrapping_add(1));
        let foreign = presentation_root(picker, &launch, visible);
        launch.pid = Some(pid);
        launch.presented = Some(history[1].root);
        let another = presentation_root(picker, &launch, visible);
        let windows = [picker, save, sibling, browser, helper];
        windows.iter().for_each(|&hwnd| unsafe { DestroyWindow(hwnd); });
        assert!(windows.iter().all(|hwnd| !hwnd.is_null()));
        assert_eq!(owns, [true, true, true, false, false]);
        assert!(nested.is_some_and(|item| item.browser && item.id.as_deref() == Some("site")));
        assert!(other.is_none());
        assert!(nearest.is_some_and(|item| !item.browser && item.id.as_deref() == Some("app")));
        assert_eq!([unknown_birth, first, foreign, another], [None, Some(browser), None, None]);
    }

    #[cfg(test)]
    #[test]
    fn a_picker_chosen_in_window_management_keeps_its_installer_followed() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW,
            WS_OVERLAPPEDWINDOW, WS_POPUP};
        let null = std::ptr::null_mut();
        let create = |class: &str, owner: HWND| {
            let class: Vec<_> = class.encode_utf16().chain([0]).collect();
            let style = if owner.is_null() { WS_OVERLAPPEDWINDOW } else { WS_POPUP };
            unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), std::ptr::null(), style, 0, 0, 96, 96,
                owner, null, null, std::ptr::null()) }
        };
        let helper = create("STATIC", null);
        let installer = create("STATIC", helper);
        let picker = create("#32770", installer);
        let pid = std::process::id();
        let binding = |window: HWND| Navigation {
            root: Presented { hwnd: window as isize, owner: pid, content: pid }, created: 1, id: Some("app".into()), browser: false,
        };
        // The helper stays hidden, as an installer's message window does.
        let visible = |window: HWND| window == picker || window == installer;
        let root = selection_root(picker, pid, visible);
        let before = nearest_binding(&[binding(picker)], installer);
        let after = nearest_binding(&[binding(root)], installer);
        let picker_after = nearest_binding(&[binding(root)], picker);
        let alone = selection_root(installer, pid, visible);
        let foreign = selection_root(picker, pid.wrapping_add(1), visible);
        let owns_picker = binding(root).root.owns_window(picker);
        [picker, installer, helper].iter().for_each(|&hwnd| unsafe { DestroyWindow(hwnd); });
        assert_eq!(root, installer);
        assert!(before.is_none(), "the picker alone leaves its installer without the pad");
        assert!(after.is_some() && picker_after.is_some());
        assert!(owns_picker);
        assert!(!binding(root).root.owns_window(picker));
        assert_eq!([alone, foreign], [installer, picker]);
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
    if native_dialog_navigation_window(hwnd) || app_navigation_window(hwnd) { return true; }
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

/// The process drawing into a Store app's frame (Microsoft Store, Settings). Usually its CoreWindow is a
/// child of the frame. Windows can also keep that CoreWindow as a window of its own beside the frame: the
/// frame then has no child of the app at all, and Aster lost the app it had just opened. The frame still
/// carries the app id the taskbar groups it by, and that id names the package: the one visible CoreWindow
/// of that package is the content.
#[cfg(windows)]
pub(crate) fn frame_content(frame: windows_sys::Win32::Foundation::HWND, host: u32) -> Option<u32> {
    hosted_by(frame, host).or_else(|| detached_frame_content(frame, host))
}

#[cfg(windows)]
fn window_class_is(hwnd: windows_sys::Win32::Foundation::HWND, expected: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut class = [0u16; 48];
    let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
    class[..len].iter().copied().eq(expected.encode_utf16())
}

/// The package family of an app id such as `Microsoft.WindowsStore_8wekyb3d8bbwe!App`.
pub(crate) fn app_id_family(app_id: &str) -> Option<&str> {
    let (family, app) = app_id.split_once('!')?;
    let (name, publisher) = family.rsplit_once('_')?;
    (!app.is_empty() && !name.is_empty() && publisher.len() == 13
        && publisher.bytes().all(|byte| byte.is_ascii_alphanumeric())).then_some(family)
}

#[cfg(windows)]
fn detached_frame_content(frame: windows_sys::Win32::Foundation::HWND, host: u32) -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, IsWindowVisible};
    if frame.is_null() || !window_class_is(frame, "ApplicationFrameWindow") { return None; }
    let id = crate::launch_curtain::window_app_id(frame)?;
    let family = app_id_family(&id)?.to_owned();
    // EnumWindows leaves out immersive windows; FindWindowEx walks every top-level window of a class.
    let class: Vec<u16> = "Windows.UI.Core.CoreWindow".encode_utf16().chain([0]).collect();
    let mut found = None;
    let mut after = std::ptr::null_mut();
    for _ in 0..256 {
        after = unsafe { FindWindowExW(std::ptr::null_mut(), after, class.as_ptr(), std::ptr::null()) };
        if after.is_null() { break; }
        if unsafe { IsWindowVisible(after) } == 0 { continue; }
        let pid = window_owner(after);
        if pid == 0 || pid == host || pid == std::process::id() { continue; }
        if !crate::launch_curtain::package_family(pid).is_some_and(|own| own.eq_ignore_ascii_case(&family)) { continue; }
        // Two processes of the same package are not one answer.
        if found.is_some_and(|other| other != pid) { return None; }
        found = Some(pid);
    }
    found
}

/// A Store app's CoreWindow standing beside its frame belongs to that frame: the pointer over it is
/// over the app.
#[cfg(windows)]
pub(crate) fn hosted_surface(frame: windows_sys::Win32::Foundation::HWND, surface: windows_sys::Win32::Foundation::HWND) -> bool {
    if frame.is_null() || surface.is_null() || frame == surface
        || unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(surface) } == 0
        || !window_class_is(surface, "Windows.UI.Core.CoreWindow") || !window_class_is(frame, "ApplicationFrameWindow") { return false; }
    let host = window_owner(frame);
    let content = window_owner(surface);
    content != 0 && exe_of(host).is_some_and(|exe| file_name(&exe).eq_ignore_ascii_case("ApplicationFrameHost.exe"))
        && frame_content(frame, host) == Some(content)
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
    // A helper under the folder (crash handler, updater, launcher) is not the game; the game's own
    // executable, named in `exes`, still matches by name.
    t.dir.as_deref().zip(path).is_some_and(|(dir, path)| path.starts_with(dir) && !crate::game_process::helper_image(name))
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

#[cfg(windows)]
fn install_images(scheme: &str, client: &Path) -> Vec<String> {
    let Some(name) = client.file_name().and_then(|part| part.to_str()) else { return vec![]; };
    let Some(dir) = client.parent().filter(|_| client.is_absolute() && !crate::emulators::rom_discovery::network_rom_path(client))
        else { return vec![]; };
    let names: &[&str] = match scheme {
        "hydra" | "kryoto" | "ascendara" => crate::library::launchers::client_names(scheme),
        "goggalaxy" => &["GalaxyClient.exe"],
        "battlenet" => &["Battle.net.exe"],
        "itch" => &["itch.exe"],
        "recomp" => &["recomplauncher.exe"],
        "uplay" => &["uplay.exe", "upc.exe", "UbisoftConnect.exe"],
        "origin2" => &["EADesktop.exe", "EALauncher.exe"],
        _ => return vec![],
    };
    if !names.iter().any(|allowed| name.eq_ignore_ascii_case(allowed)) { return vec![]; }
    let mut images = Vec::new();
    // EA's registered directory can be a link to the current version.
    for folder in std::iter::once(dir.to_owned()).chain(dir.canonicalize().ok()) {
        for name in names {
            let image = explorer_path_key(&folder.join(name));
            if !images.contains(&image) { images.push(image); }
        }
    }
    images
}

#[cfg(windows)]
pub(crate) fn open_install_client(app: &AppHandle, scheme: &str, client: &Path,
    dispatch: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let images = install_images(scheme, client);
    let origin = unsafe { GetForegroundWindow() };
    if images.is_empty() || window_owner(origin) != std::process::id() { return dispatch(); }
    app_return::follow_install(app.clone(), images, dispatch)
}

/// Opens Hydra, Kryoto or Ascendara: none of them has a link to a game's page. One already open comes forward itself.
#[cfg(windows)]
pub(crate) fn open_launcher(app: &AppHandle, source: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
    let client = crate::library::launchers::client(source).ok_or("external-install-client-missing")?;
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    open_install_client(app, source, &client, || {
        std::process::Command::new(&client).spawn().map(|_| ()).map_err(|_| "external-install-client-open-failed".into())
    })
}

/// Opens RecompLauncher on a recomp's page, or on its question about updating or uninstalling it. Its links go on its own
/// command line, so they also work where Windows has not registered them.
#[cfg(windows)]
pub(crate) fn open_recomp_launcher(app: &AppHandle, id: &str, ask: crate::library::recomp::Ask) -> Result<(), String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
    let client = crate::library::recomp::launcher().ok_or("external-install-client-missing")?;
    let link = crate::library::recomp::link(id, ask).ok_or("Game not found — refresh the library")?;
    // One already open takes the link from the copy started here, and comes forward itself.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    open_install_client(app, "recomp", &client, || {
        std::process::Command::new(&client).arg(&link).spawn().map(|_| ()).map_err(|_| "external-install-client-open-failed".into())
    })
}

pub(crate) fn open_store_target(app: &AppHandle, uri: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        if web_protocol(uri).is_some() { return open_native_external(app, uri, None).map(|_| ()); }
        if let Some((scheme @ ("origin2" | "uplay" | "goggalaxy" | "itch"), _)) = uri.split_once("://") {
            if let Some(exe) = browser_window::default_executable(scheme) {
                return open_install_client(app, scheme, Path::new(&exe), || open_external(uri));
            }
        }
    }
    let _ = app;
    open_external(uri)
}

#[cfg(all(windows, test))]
#[test]
fn installer_navigation_requires_the_registered_client_and_directory() {
    let examples = [
        ("origin2", "EALauncher.exe", "EADesktop.exe"),
        ("uplay", "UbisoftConnect.exe", "upc.exe"),
        ("itch", "itch.exe", "itch.exe"),
        ("recomp", "recomplauncher.exe", "recomplauncher.exe"),
        ("hydra", "Hydra Neo.exe", "Hydra Neo.exe"),
        ("kryoto", "kryoto-desktop.exe", "kryoto-desktop.exe"),
        ("ascendara", "Ascendara.exe", "Ascendara.exe"),
        ("goggalaxy", "GalaxyClient.exe", "GalaxyClient.exe"),
        ("battlenet", "Battle.net.exe", "Battle.net.exe"),
    ];
    let folder = Path::new(r"C:\Tests\Store");
    for (scheme, handler, client) in examples {
        let images = install_images(scheme, &folder.join(handler));
        assert!(images.contains(&explorer_path_key(&folder.join(client))));
        for dir in [r"C:\Tests\Store2", r"C:\Tests\Store\other", r"D:\Tests\Store"] {
            assert!(!images.contains(&explorer_path_key(&Path::new(dir).join(client))));
        }
        assert!(install_images(scheme, Path::new(handler)).is_empty());
        assert!(install_images(scheme, &folder.join("updater.exe")).is_empty());
        assert!(install_images("unknown", &folder.join(handler)).is_empty());
    }
    assert!(install_images("uplay", &folder.join("EALauncher.exe")).is_empty());
    assert!(install_images("origin2", Path::new(r"\\server\client\EADesktop.exe")).is_empty());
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
fn settings_window(window: windows_sys::Win32::Foundation::HWND) -> Option<u32> {
    if window.is_null() { return None; }
    let owner = window_owner(window);
    let root = std::env::var_os("SystemRoot")?;
    settings_content(owner, Path::new(&root), exe_of, || frame_content(window, owner))
}

/// The Xbox app's own process, when this window is the app's.
#[cfg(windows)]
pub(crate) fn xbox_app_content(window: windows_sys::Win32::Foundation::HWND) -> Option<u32> {
    if window.is_null() { return None; }
    let owner = window_owner(window);
    let exe = exe_of(owner)?;
    if is_xbox_app(&exe) { return Some(owner); }
    if !file_name(&exe).eq_ignore_ascii_case("ApplicationFrameHost.exe") { return None; }
    frame_content(window, owner).filter(|&pid| exe_of(pid).is_some_and(|exe| is_xbox_app(&exe)))
}

#[cfg(windows)]
fn is_xbox_app(exe: &str) -> bool {
    ["XboxPcApp.exe", "XboxPcAppCE.exe", "XboxPcAppFT.exe"].iter().any(|name| file_name(exe).eq_ignore_ascii_case(name))
}

/// Waits for the window of an app opened by its address, brings it in front of Aster and follows it like any app opened
/// from here. `content`: the process that draws in a window, when the window is that app's. `request`, for an app that
/// takes long: a game started meanwhile, or a program the player went to, ends the wait, and nothing is brought forward.
#[cfg(windows)]
fn confirm_app_foreground(app: &AppHandle, ticket: u64, wait: Duration,
    content: fn(windows_sys::Win32::Foundation::HWND) -> Option<u32>, request: Option<PackageRequest>) -> Option<u32> {
    use windows_sys::Win32::{Foundation::{HWND, LPARAM}, UI::WindowsAndMessaging::*};

    struct Search { content: fn(HWND) -> Option<u32>, found: HWND }
    unsafe extern "system" fn seek(window: HWND, search: LPARAM) -> i32 {
        let search = &mut *(search as *mut Search);
        if IsWindowVisible(window) != 0 && GetWindow(window, GW_OWNER).is_null() && (search.content)(window).is_some() {
            search.found = window;
            return 0;
        }
        1
    }

    let deadline = Instant::now() + wait;
    let current = || app_return::current_ticket(ticket) && !superseded(request);
    let mut elsewhere = false;
    let mut away: Option<(u32, Instant)> = None;
    while current() && Instant::now() < deadline {
        let front = unsafe { GetForegroundWindow() };
        if let Some(pid) = content(front) {
            if let Some(created) = crate::launch_curtain::live_process_creation(pid) {
                if unsafe { GetForegroundWindow() } == front && content(front) == Some(pid) {
                    return app_return::bind_process(app, ticket, pid, created, None).then_some(pid);
                }
            }
        }
        let owner = window_owner(front);
        if request.is_some() && !front.is_null() {
            if owner == std::process::id() {
                if elsewhere { return None; }
                away = None;
            }
            // The desktop passes in front between two windows, and the app's frame comes before the app. A program that
            // stays for a second is where the player went: a game can come back for a moment under the panel.
            else if exe_of(owner).is_some_and(|exe| !["explorer.exe", "ApplicationFrameHost.exe"].iter().any(|name| file_name(&exe).eq_ignore_ascii_case(name))) {
                match away {
                    Some((pid, since)) if pid == owner => elsewhere |= since.elapsed() >= Duration::from_secs(1),
                    _ => away = Some((owner, Instant::now())),
                }
            }
        }
        // A hosted frame can appear before its content. Wait without pulling focus from another app.
        if front.is_null() || window_owner(front) != std::process::id() {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        let mut search = Search { content, found: std::ptr::null_mut() };
        unsafe { EnumWindows(Some(seek), &mut search as *mut _ as LPARAM); }
        let window = search.found;
        if !window.is_null() && current() && unsafe { GetForegroundWindow() } == front {
            if unsafe { IsIconic(window) } != 0 {
                unsafe { ShowWindowAsync(window, SW_RESTORE) };
            }
            unsafe { SetForegroundWindow(window) };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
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
    // In Gaming Mode an app like this starts only with Explorer's desktop, opened under Aster as for the others.
    let xbox_app = uri.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("msxbox:"));
    // The desktop may be there already for another app: this one keeps it too.
    let request = PackageRequest::App(ticket);
    let lease = xbox_app.then(|| {
        // Any launch from here on puts an end to this request.
        PACKAGE_APP.store(ticket, Ordering::Release);
        crate::gaming_mode::PackageLease::begin()
    });
    if xbox_app && shell_without_explorer() {
        if let Err(error) = crate::gaming_mode::open_package_desktop(Some(request)) {
            crate::log::warn(&format!("Xbox app: Explorer's desktop did not open ({error})"));
        }
        if !request.current() { return Ok(false); }
    }
    let process = open_uri_process(uri, origin as isize, false)?;
    // ShellExecute can reuse Settings or report a broker. Bind the actual content instead.
    let scheme = uri.split_once(':').map_or("", |(scheme, _)| scheme);
    if scheme.eq_ignore_ascii_case("ms-settings") {
        return Ok(confirm_app_foreground(app, ticket, Duration::from_secs(3), settings_window, None).is_some());
    }
    // The Xbox app lives in a frame of Windows and names no process of its own. The first start takes a while.
    if let Some(lease) = lease {
        let shown = confirm_app_foreground(app, ticket, Duration::from_secs(20), xbox_app_content, Some(request));
        if let Some(pid) = shown { lease.activated(pid); }
        return Ok(shown.is_some());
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
            Ok((pid, declined)) => {
                if matches!(ticket, Some(PackageRequest::App(_))) { crate::window_maximizer::expect(pid); }
                return Ok(started_package(pid, declined, owner, ticket));
            }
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
    dispatch_shell(uri, owner, wait_for_dispatch, ticket, None)
        .map_err(|error| activation_error.unwrap_or(error))
}

/// Windows itself refused to run the file: Smart App Control and the other integrity policies, a policy of
/// the PC, or the antivirus.
#[cfg(windows)]
pub(crate) fn blocked_by_windows(error: i32) -> bool {
    matches!(error, 225 | 226 | 1260 | 4550..=4559 | 4580..=4582)
}

/// The two refusals that have their own words; anything else keeps the system's text.
#[cfg(windows)]
fn refused_start(error: i32) -> Option<&'static str> {
    if error == windows_sys::Win32::Foundation::ERROR_CANCELLED as i32 {
        Some("Windows didn't get permission to start this program")
    } else if blocked_by_windows(error) {
        crate::log::warn(&format!("launch: Windows blocked the program (error {error})"));
        Some("Windows blocked this program and won't let it start")
    } else { None }
}

#[cfg(all(test, windows))]
#[test]
fn windows_refusals_have_their_own_words() {
    assert!(refused_start(1223).is_some_and(|text| text.contains("permission")));
    assert!(refused_start(4551).is_some_and(|text| text.contains("blocked")));
    // File not found, access denied and elevation needed are something else.
    assert!([2, 5, 740].into_iter().all(|error| refused_start(error).is_none()));
}

#[cfg(windows)]
fn quote_shell_arg(value: &str) -> String {
    let mut quoted = String::from('"');
    let mut backslashes = 0;
    for c in value.chars() {
        if c == '\\' { backslashes += 1; continue; }
        let count = if c == '"' { 2 * backslashes + 1 } else { backslashes };
        quoted.extend(std::iter::repeat_n('\\', count));
        backslashes = 0;
        quoted.push(c);
    }
    quoted.extend(std::iter::repeat_n('\\', 2 * backslashes));
    quoted.push('"');
    quoted
}

#[cfg(all(test, windows))]
#[test]
fn elevation_keeps_the_same_argument_boundaries() {
    let values = ["-p", "", r"C:\My Games\", "one\"two", "日本語"];
    let command = values.map(quote_shell_arg).join(" ");
    let args = crate::launch_arguments::parse(&command).unwrap();
    assert_eq!(args, values.map(std::ffi::OsString::from).to_vec());
}

#[cfg(windows)]
fn dispatch_shell(uri: &str, owner: isize, wait_for_dispatch: bool, ticket: Option<PackageRequest>,
    elevation: Option<(String, Option<&str>)>) -> Result<Option<(u32, u64)>, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
    use windows_sys::Win32::System::Threading::GetProcessId;
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SEE_MASK_NOZONECHECKS};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_SHOWMAXIMIZED, SW_SHOWNORMAL};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let uri = wide(uri);
    let verb = elevation.as_ref().map(|_| wide("runas"));
    let parameters = elevation.as_ref().map(|(args, _)| wide(args));
    let directory = elevation.and_then(|(_, dir)| dir).map(wide);
    std::thread::spawn(move || unsafe {
        let joined = CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
        if superseded(ticket) {
            if joined >= 0 { CoUninitialize(); }
            return Ok(None);
        }
        let mut info = SHELLEXECUTEINFOW { cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            // No «Choose an app», error box or «downloaded from the internet» warning that a controller can't
            // close: the player chose this game in Aster, and a failure comes back to Aster instead (as in
            // launchme by uxandai). Andrea, 21 Dec: «manteniamo l'esperienza console».
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOZONECHECKS
                | if wait_for_dispatch { SEE_MASK_NOASYNC } else { 0 },
            // An app comes up maximized from its first frame; a game keeps its own start.
            hwnd: owner as _, lpFile: uri.as_ptr(),
            nShow: if matches!(ticket, Some(PackageRequest::App(_))) { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL },
            lpVerb: verb.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            lpParameters: parameters.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            lpDirectory: directory.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()), ..Default::default() };
        let ok = ShellExecuteExW(&mut info) != 0;
        let error = GetLastError();
        let process = if info.hProcess.is_null() { None } else {
            let pid = GetProcessId(info.hProcess);
            let result = crate::launch_curtain::live_process_creation(pid).map(|created| (pid, created));
            if matches!(ticket, Some(PackageRequest::App(_))) { crate::window_maximizer::expect(pid); }
            CloseHandle(info.hProcess);
            result
        };
        if joined >= 0 { CoUninitialize(); }
        if ok { Ok(process) }
        else if verb.is_some() {
            crate::diagnostics::record_window_event("elevation-declined-or-failed");
            Err(refused_start(error as i32).map_or_else(|| std::io::Error::from_raw_os_error(error as i32).to_string(), str::to_owned))
        }
        else {
            Err(refused_start(error as i32).map_or_else(|| format!("Windows couldn't open the requested link (code {error})"), str::to_owned))
        }
    }).join().map_err(|_| "ShellExecute panicked".to_owned())?
}

/// Steam starts this game, and gives it its own controller.
#[cfg(windows)]
fn starts_through_steam(game: &Game) -> bool {
    game.source.eq_ignore_ascii_case("steam")
        || matches!(&game.launch, Launch::Uri { uri } if uri.to_ascii_lowercase().starts_with("steam://"))
}

/// A game that sees the Steam Controller only as an Xbox pad of Aster's, made at any moment. An emulator finds its pads
/// by what its settings said when it started.
#[cfg(windows)]
fn takes_steam_controller(game: &Game) -> bool {
    !game.is_app() && game.site.is_none() && game.emulation_platform.is_none() && !game.source_id.starts_with("emu-")
        && !starts_through_steam(game)
}

/// A Steam Controller turned on or picked up after the game, or a game started outside Aster: it gets its Xbox pad now.
#[cfg(windows)]
pub(crate) fn bridge_steam_controller(app: &AppHandle, renderer: crate::audio_devices::GameProcess) {
    let Some(game) = window_game_id(renderer.pid).and_then(|id| crate::find_game(&app.state::<AppState>(), &id))
        .filter(takes_steam_controller) else { return; };
    // Added to Steam and started from its library: Steam gives it its own pad, and two would press twice.
    if crate::aurelia_steam::steam_instance().is_some_and(|(steam, _)| crate::pad_front::opened_by(renderer.pid, &[steam]).is_some()) { return; }
    let Some((launched_at, _)) = live_game(&game.id) else { return; };
    crate::xbox360_pad::choose(app, &game.id);
    crate::dualsense_xbox::start_live(&game.id, launched_at, Some(renderer), true);
}

#[cfg(all(test, windows))]
#[test]
fn only_a_pc_game_that_steam_does_not_start_takes_the_steam_controller() {
    let uri = |source: &str, uri: &str| Game::new(source, "1", "Game", Launch::Uri { uri: uri.into() });
    assert!(takes_steam_controller(&uri("epic", "com.epicgames.launcher://apps/1")));
    assert!(takes_steam_controller(&uri("custom", r"C:\Games\Game.lnk")));
    assert!(!takes_steam_controller(&uri("steam", "steam://rungameid/1")));
    assert!(!takes_steam_controller(&uri("custom", "Steam://rungameid/1")));
    let mut emulated = uri("custom", r"C:\Games\Game.lnk");
    emulated.emulation_platform = Some("ps2".into());
    assert!(!takes_steam_controller(&emulated));
}

/// What Properties shows, and a launch does, while the player has not chosen.
pub(crate) fn game_dualsense_default(app: &AppHandle, game: &Game) -> bool {
    game_store_app(game) || crate::dualsense_support::needs_xbox_pad(app, game)
}

/// A Store app only reads pads through Windows' own gamepad interface, which knows no DualSense.
fn game_store_app(game: &Game) -> bool {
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
fn is_partner_stub(uri: &str) -> bool {
    let prefix = r"shell:AppsFolder\";
    uri.get(..prefix.len()).is_some_and(|s| s.eq_ignore_ascii_case(prefix))
        && uri.rsplit_once('!').is_some_and(|(_, app)| app.eq_ignore_ascii_case("GDKStubGame"))
}

#[cfg(all(test, windows))]
#[test]
fn xbox_partner_placeholder_is_not_a_game_launch() {
    assert!(is_partner_stub(r"shell:AppsFolder\Example_1234567890123!GDKStubGame"));
    assert!(is_partner_stub(r"SHELL:appsfolder\Example_1234567890123!gdkstubgame"));
    assert!(!is_partner_stub(r"shell:AppsFolder\Example_1234567890123!Game"));
    assert!(!is_partner_stub("https://example.test/!GDKStubGame"));
}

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
        bring_started_app_forward(pid, created, owner, ticket, None);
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
            || frame_content(hwnd, host) != Some(pid)) { return false; }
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
fn bring_started_app_forward(pid: u32, created: u64, owner: isize, ticket: Option<PackageRequest>, desktop: Option<u64>) {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    std::thread::spawn(move || {
        // A graphics-heavy app may take several seconds before its first HWND exists.
        // Another launch, deliberate user input or a new foreground owner cancels the claim.
        let input = crate::guide::input_without_pad();
        let current = || current_package_process(ticket, pid, created)
            && desktop.is_none_or(|serial| app_return::current_ticket(serial) && crate::guide::input_without_pad() == input);
        // A visible SDL window may follow process creation by tens of seconds.
        // Keep the focus claim for the same lifetime as app discovery.
        let started = Instant::now();
        let limit = if desktop.is_some() { DETECT_WINDOW } else { Duration::from_secs(30) };
        let mut next_scan = started;
        let mut no_front = None;
        let mut retry = false;
        while started.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(150));
            if desktop.is_some_and(|serial| !app_return::current_ticket(serial) || crate::guide::input_without_pad() != input) { return; }
            let front = unsafe { GetForegroundWindow() };
            if crate::guide::presented() || !crate::app_controller::input_desktop_matches() { return; }
            if front.is_null() && desktop.is_some() {
                if no_front.get_or_insert_with(Instant::now).elapsed() < EMPTY_FRONT_GRACE { continue; }
                return;
            }
            no_front = None;
            if front.is_null() || front as isize != owner || window_owner(front) != std::process::id() { return; }
            // Keep watching for a user switch even when discovery polls less often.
            if Instant::now() < next_scan { continue; }
            if !current() { return; }
            if started.elapsed() > Duration::from_secs(10) {
                next_scan = Instant::now() + Duration::from_millis(400);
            }
            if let Some(window) = package_window(pid) {
                if !package_window_matches(window, pid) { continue; }
                if !current()
                    || crate::guide::presented() || !crate::app_controller::input_desktop_matches()
                    || unsafe { GetForegroundWindow() } != front { return; }
                let taken = if desktop.is_some() && !retry { focus_window(window) } else { focus_window_firmly(window) };
                crate::diagnostics::record_window_event(if taken { "app-focus-recovered" } else { "app-focus-denied" });
                crate::log::info(&format!("app activation: ready_ms={} accepted={taken} retry={retry}", started.elapsed().as_millis()));
                // A window can be replaced during the first display-mode switch.
                if !taken && !retry && desktop.is_some() {
                    retry = true;
                    continue;
                }
                return;
            }
        }
        crate::diagnostics::record_window_event("app-window-timeout");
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

/// The same store link once more, for a launch that is still being followed (launch_curtain/ea_licence.rs).
#[cfg(windows)]
pub(crate) fn start_uri_again(uri: &str) -> Result<(), String> { open_uri(uri) }

/// The same launch once more, to a Battle.net that was closed when it was first asked and has only opened
/// (launch_curtain/client_pages.rs).
#[cfg(windows)]
pub(crate) fn start_battle_net_again(game: &Game) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let Launch::Exe { path, args, .. } = &game.launch else { return Err("not a program".to_owned()) };
    let raw = battle_net_exec_argument(&game.source, path, args).ok_or("not a Battle.net launch")?;
    let mut command = std::process::Command::new(path);
    command.raw_arg(raw);
    if let Some(dir) = Path::new(path).parent() { command.current_dir(dir); }
    command.spawn().map(|_| ()).map_err(|error| error.to_string())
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

/// An app's program opens its first window maximized instead of at its saved size; a game keeps
/// the start it asks for (exclusive fullscreen, its own launcher window).
fn spawn_for(game: &Game, command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    if !opens_maximized(game) { return command.spawn(); }
    let child = crate::launch_feedback::spawn_maximized(|| command.spawn())?;
    #[cfg(windows)]
    crate::window_maximizer::expect(child.id());
    Ok(child)
}

/// Only an app is asked to open maximized. A game, its launcher and every process they start get no
/// show state from Aster and are never framed by window_maximizer.rs: a forced show state can make a
/// game pick a wrong display mode or start behind its own window.
fn opens_maximized(game: &Game) -> bool {
    game.is_app()
}

#[test]
fn games_are_never_started_maximized() {
    for source in ["steam", "epic", "gog", "xbox", "ea", "ubisoft", "amazon", "itch", "recomp", "hydra", "kryoto", "ascendara", "custom", "emulation"] {
        let game = Game::new(source, "id", "A game", Launch::Exe { path: r"C:\Games\game.exe".into(), args: Vec::new(), cwd: None });
        assert!(!opens_maximized(&game), "{source}");
        let game = Game::new(source, "id", "A game", Launch::Uri { uri: format!("{source}://launch/id") });
        assert!(!opens_maximized(&game), "{source}");
    }
    let mut app = Game::new("app", "id", "An app", Launch::Exe { path: r"C:\Apps\app.exe".into(), args: Vec::new(), cwd: None });
    app.kind = Some("app".into());
    assert!(opens_maximized(&app));
    // The maximize request ends with the spawn that asked for it.
    assert!(crate::launch_feedback::spawn_maximized(|| true));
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
    fn an_app_left_open_never_moves_ahead_of_the_app_opened_after_it() {
        // A game's running time is play; an app's last use is only its opening from Aster.
        assert!(running_time_stamps_use(true));
        assert!(!running_time_stamps_use(false));
    }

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

    #[test]
    fn empty_front_resets_while_paused_so_retries_are_not_burned_at_once() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut empty = EmptyFront::default();
        // Resetting while the launch curtain owns focus clears any accumulated wait.
        assert_eq!(empty.due(at(0)), None);
        empty.reset();
        assert_eq!(empty.due(at(17_000)), None);
        assert_eq!(empty.due(at(18_400)), None);
        assert_eq!(empty.due(at(18_500)), Some((Duration::from_millis(1500), 1)));
        // The next retry waits for the second grace step rather than firing immediately.
        assert_eq!(empty.due(at(18_750)), None);
        assert_eq!(empty.due(at(20_000)), Some((Duration::from_millis(3000), 2)));
        assert_eq!(empty.due(at(21_500)), Some((Duration::from_millis(4500), 3)));
        assert_eq!(empty.due(at(25_000)), None);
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
