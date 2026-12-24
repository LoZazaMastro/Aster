//! Andrea, 21 Dec: «Quando si chiude un gioco, capita che la finestra del gioco, prima di chiudersi, si
//! ridimensioni. Questo passaggio non deve essere visibile.» A game in exclusive fullscreen that quits first
//! gives the desktop its display mode back and shrinks its window, then closes it, and for a moment the
//! player sees a small window over the desktop.
//!
//! While a game Aster follows is in front, its fullscreen windows are watched (Windows reports their moves,
//! hides and destruction for that one process). A black click-through cover goes over the monitor in two
//! cases only:
//! - the window leaves fullscreen right as the monitor gets the desktop's display mode back from a mode of
//!   the game's own. A borderless game never changes the mode, so its resizes are left alone;
//! - the window is hidden or destroyed and, a moment later, nothing of the game fills the screen. Games hide
//!   and rebuild their window when they change mode, so the cover waits that moment before it goes up.
//! The cover stays while the process ends and fades once it is gone. It comes down at once when the game
//! shows it is still running: a window of its own fills the screen again, its window is merely minimized, it
//! shows another window (an error box), or another program stays in front.
//! The cover never takes focus or input, so the pad, the cursor and the launch window keep their own rules.

use std::time::Duration;

/// How long a cover raised on a shrinking window waits for the game to show it is quitting.
const PROBATION: Duration = Duration::from_millis(900);
/// Once the game's window is gone, how long its process may take to end under the cover.
const EXIT_LIMIT: Duration = Duration::from_secs(15);
/// The fade from the cover to Aster once the game is gone.
const FADE: Duration = Duration::from_millis(240);
/// How long after a window went before it counts as a quit: a game changing mode has its new window by then.
const RECHECK: Duration = Duration::from_millis(150);
/// Another program in front for this long under the cover wants the player: the cover gives way.
const FRONT_HOLD: Duration = Duration::from_millis(1500);

/// What a followed window just did, as seen from its last known state.
#[derive(Clone, Copy, Debug, Default)]
struct Change {
    /// It covered its monitor before this change.
    was_covering: bool,
    /// It was hidden or destroyed.
    gone: bool,
    /// After the change: still visible and not minimized.
    shown: bool,
    covers_now: bool,
    /// The monitor ran a mode of the game's own while the window filled it, and is back at the mode saved
    /// for the desktop. False for a borderless game, which never leaves the desktop's mode.
    mode_restored: bool,
    /// The game (or nothing) is in front: the player did not switch away.
    game_in_front: bool,
    /// Aster's Control Center is open, or the launch window still owns the launch.
    aster_busy: bool,
    /// Another window of the game still fills a monitor: a splash, a launcher page or an old renderer
    /// went, not the game.
    other_fills: bool,
    /// The game has been on screen for STARTUP_GRACE since the launch window let go.
    settled: bool,
}

/// A game that has just been revealed is still starting: windows it hides or rebuilds then are its own
/// startup, never a quit (Andrea, 21 Dec: a black window with the loading cursor right after the launch).
const STARTUP_GRACE: Duration = Duration::from_secs(3);

/// Whether this change looks like the start of a quit: a fullscreen window shrinking as the desktop's
/// mode comes back, or vanishing, while the game is in front. A window that is minimized, or resized
/// with the display mode untouched, is not.
fn starts_exit(change: Change) -> bool {
    change.was_covering && change.game_in_front && !change.aster_busy && !change.other_fills && change.settled
        && (change.gone || (change.shown && !change.covers_now && change.mode_restored))
}

/// RECHECK after a window went: still a quit only when the game is alive without anything filling the
/// screen, and neither the player nor Aster took the screen meanwhile. A process that has already ended
/// needs no cover: Aster is coming back.
fn still_gone(process_alive: bool, game_fills: bool, game_in_front: bool, aster_busy: bool) -> bool {
    process_alive && !game_fills && game_in_front && !aster_busy
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verdict { Keep, Drop }

/// At the end of the probation: the cover stays only with evidence the game is quitting. A window the
/// game minimized is not that; one it hid or destroyed is.
fn after_probation(process_alive: bool, window_gone: bool, window_shown: bool, minimized: bool) -> Verdict {
    if !process_alive || window_gone { return Verdict::Keep; }
    if minimized || window_shown { Verdict::Drop } else { Verdict::Keep }
}

/// Under the cover: whether the game has the screen for itself again. Another window of the game filling
/// the screen is a rebuilt renderer. The covered window filling it again counts at once only in a mode of
/// the game's own: with the desktop's mode back, a quitting game passes through exactly that on its way
/// out, so it counts once the probation is over.
fn screen_is_the_games_again(other_fills: bool, covered_fills: bool, own_mode: bool, probation_over: bool) -> bool {
    other_fills || (covered_fills && (own_mode || probation_over))
}

/// Under the cover, with the game's window gone: whether something wants the player. The game shows
/// another window (an error box, a question), or another program has stayed in front.
fn gives_way(game_shows_window: bool, other_in_front_for: Option<Duration>) -> bool {
    game_shows_window || other_in_front_for.is_some_and(|held| held >= FRONT_HOLD)
}

#[test]
fn only_a_quitting_game_is_covered() {
    let quit = Change { was_covering: true, gone: false, shown: true, covers_now: false, mode_restored: true,
        game_in_front: true, aster_busy: false, other_fills: false, settled: true };
    assert!(starts_exit(quit));
    // The window vanishes with no resize first: a candidate as well (checked again after RECHECK).
    assert!(starts_exit(Change { gone: true, shown: false, mode_restored: false, ..quit }));
    // A change of resolution in the game's settings keeps a mode of its own, or the window still fills the screen.
    assert!(!starts_exit(Change { mode_restored: false, ..quit }));
    assert!(!starts_exit(Change { covers_now: true, ..quit }));
    // A window that never covered the screen, the player in another program, Aster's own panel or launch.
    assert!(!starts_exit(Change { was_covering: false, ..quit }));
    assert!(!starts_exit(Change { game_in_front: false, ..quit }));
    assert!(!starts_exit(Change { aster_busy: true, ..quit }));
    // During startup: a splash or an old window of the game goes while another one fills the screen,
    // or the game rebuilds its window in its first seconds on screen.
    assert!(!starts_exit(Change { gone: true, shown: false, other_fills: true, ..quit }));
    assert!(!starts_exit(Change { gone: true, shown: false, settled: false, ..quit }));
    assert!(!starts_exit(Change { settled: false, ..quit }));
}

#[test]
fn a_borderless_game_changing_its_window_is_never_covered() {
    // Super Mario Bros. Remastered, 21 Dec: borderless, the window changed size three times in 17 seconds
    // with the desktop's mode on the monitor all along. Nothing was restored, so nothing is covered.
    let resize = Change { was_covering: true, gone: false, shown: true, covers_now: false, mode_restored: false,
        game_in_front: true, aster_busy: false, other_fills: false, settled: true };
    assert!(!starts_exit(resize));
    // It minimizes itself: not a quit either, whatever the mode did.
    assert!(!starts_exit(Change { shown: false, ..resize }));
    assert!(!starts_exit(Change { shown: false, mode_restored: true, ..resize }));
    // Its window really goes: that is still covered.
    assert!(starts_exit(Change { gone: true, shown: false, ..resize }));
}

#[test]
fn a_window_rebuilt_within_a_moment_is_not_a_quit() {
    assert!(still_gone(true, false, true, false));
    // The game changed mode: its new window fills the screen by the time of the second look.
    assert!(!still_gone(true, true, true, false));
    // The player switched away, Aster's panel opened, or the process is already gone.
    assert!(!still_gone(true, false, false, false));
    assert!(!still_gone(true, false, true, true));
    assert!(!still_gone(false, false, true, false));
}

#[test]
fn a_game_still_running_with_its_window_gets_the_screen_back() {
    assert_eq!(after_probation(true, false, true, false), Verdict::Drop);
    assert_eq!(after_probation(false, false, true, false), Verdict::Keep);
    assert_eq!(after_probation(true, true, false, false), Verdict::Keep);
    // Hidden by the game, still there: on its way out.
    assert_eq!(after_probation(true, false, false, false), Verdict::Keep);
    // Minimized by the game: it is running, the cover would only hide what comes next.
    assert_eq!(after_probation(true, false, false, true), Verdict::Drop);
}

#[test]
fn the_cover_goes_when_the_game_or_another_program_needs_the_screen() {
    // A new renderer window: at once, in any mode.
    assert!(screen_is_the_games_again(true, false, false, false));
    // The covered window fills the screen again in a mode of the game's own: a change of resolution.
    assert!(screen_is_the_games_again(false, true, true, false));
    // With the desktop's mode back that is what a quit looks like, until the probation is over.
    assert!(!screen_is_the_games_again(false, true, false, false));
    assert!(screen_is_the_games_again(false, true, false, true));
    assert!(!screen_is_the_games_again(false, false, true, true));
    // The game's own error box; a program that stays in front. A window passing by is not enough.
    assert!(gives_way(true, None));
    assert!(gives_way(false, Some(FRONT_HOLD)));
    assert!(!gives_way(false, Some(FRONT_HOLD - Duration::from_millis(1))));
    assert!(!gives_way(false, None));
}

#[cfg(windows)]
pub(crate) use native::follow;

#[cfg(windows)]
mod native {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT, WAIT_OBJECT_0};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplaySettingsW, GetMonitorInfoW, GetStockObject, MonitorFromWindow,
        BLACK_BRUSH, DEVMODEW, ENUM_CURRENT_SETTINGS, ENUM_REGISTRY_SETTINGS, MONITORINFOEXW, MONITOR_DEFAULTTONULL};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
    use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    type Process = crate::audio_devices::GameProcess;

    /// The games followed now, so one process is never followed twice.
    static FOLLOWED: Mutex<Option<HashMap<String, Process>>> = Mutex::new(None);

    #[derive(Clone, Copy, PartialEq)]
    enum Phase { Watching, Probation(Instant), Exiting(Instant) }

    /// A window that went and may be a quit: looked at again after RECHECK.
    #[derive(Clone, Copy)]
    struct Gone { at: Instant, area: RECT, window: isize }

    struct Watch {
        id: String,
        pid: u32,
        /// Each top-level window of the game and the monitor it filled, if it filled one.
        windows: HashMap<isize, Option<RECT>>,
        cover: HWND,
        phase: Phase,
        window_gone: bool,
        covered: isize,
        /// When the launch window let go of the game, or this watch began if it already had.
        since: Instant,
        /// The last time a window of the game filled its monitor, the monitor ran a mode other than the
        /// desktop's: the game is in exclusive fullscreen at a resolution of its own.
        own_mode: bool,
        gone: Option<Gone>,
        /// Under the cover: since when another program has been in front.
        other_front: Option<Instant>,
    }

    thread_local! {
        static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
    }

    /// Starts following a game whose window the player has seen. Called again for the same
    /// process, it does nothing.
    pub(crate) fn follow(id: &str, process: Process) {
        {
            let mut followed = FOLLOWED.lock().unwrap_or_else(|e| e.into_inner());
            let followed = followed.get_or_insert_with(HashMap::new);
            if followed.get(id) == Some(&process) { return; }
            followed.insert(id.to_owned(), process);
        }
        let id = id.to_owned();
        let _ = std::thread::Builder::new().name("Aster exit cover".into()).spawn(move || {
            run(&id, process);
            let mut followed = FOLLOWED.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(followed) = followed.as_mut() {
                if followed.get(&id) == Some(&process) { followed.remove(&id); }
            }
        });
    }

    fn still_followed(id: &str, process: Process) -> bool {
        FOLLOWED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|f| f.get(id) == Some(&process))
    }

    fn owner(hwnd: HWND) -> u32 {
        let mut pid = 0;
        if !hwnd.is_null() { unsafe { GetWindowThreadProcessId(hwnd, &mut pid) }; }
        pid
    }

    /// The monitor the window fills, if it fills one.
    fn filled_monitor(hwnd: HWND) -> Option<RECT> {
        unsafe {
            if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 { return None; }
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
            let mut info: MONITORINFOEXW = std::mem::zeroed();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            let mut rect = RECT::default();
            if monitor.is_null() || GetMonitorInfoW(monitor, &mut info.monitorInfo) == 0 || GetWindowRect(hwnd, &mut rect) == 0 { return None; }
            let m = info.monitorInfo.rcMonitor;
            (rect.left <= m.left && rect.top <= m.top && rect.right >= m.right && rect.bottom >= m.bottom).then_some(m)
        }
    }

    /// Whether the monitor under the window runs the mode saved for the desktop.
    fn desktop_mode(hwnd: HWND) -> bool {
        unsafe {
            let monitor = MonitorFromWindow(hwnd, windows_sys::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFOEXW = std::mem::zeroed();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(monitor, &mut info.monitorInfo) == 0 { return false; }
            let mut current: DEVMODEW = std::mem::zeroed();
            current.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            let mut saved: DEVMODEW = std::mem::zeroed();
            saved.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut current) != 0
                && EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_REGISTRY_SETTINGS, &mut saved) != 0
                && (current.dmPelsWidth, current.dmPelsHeight) == (saved.dmPelsWidth, saved.dmPelsHeight)
        }
    }

    fn aster_busy(id: &str) -> bool {
        crate::guide::presented() || crate::launch_curtain::watching(id)
    }

    /// The game, or nothing, is in front.
    fn game_in_front(pid: u32) -> bool {
        let front = unsafe { GetForegroundWindow() };
        front.is_null() || owner(front) == pid
    }

    /// The top-level windows of the process a player would see: visible, not minimized, not a tool
    /// window, and larger than the stubs programs keep for messages.
    fn shown_windows(pid: u32) -> Vec<isize> {
        unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
            let (pid, found) = &mut *(param as *mut (u32, Vec<isize>));
            let mut rect = RECT::default();
            if owner(hwnd) == *pid && IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0
                && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW as isize == 0
                && GetWindowRect(hwnd, &mut rect) != 0 && rect.right - rect.left >= 120 && rect.bottom - rect.top >= 60 {
                found.push(hwnd as isize);
            }
            1
        }
        let mut search = (pid, Vec::new());
        unsafe { EnumWindows(Some(visit), &mut search as *mut _ as LPARAM) };
        search.1
    }

    fn cover_window() -> HWND {
        const CLASS: *const u16 = windows_sys::core::w!("Aster.ExitCover");
        static REGISTERED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            if !*REGISTERED.get_or_init(|| RegisterClassW(&WNDCLASSW { hInstance: instance, lpszClassName: CLASS,
                lpfnWndProc: Some(DefWindowProcW), hbrBackground: GetStockObject(BLACK_BRUSH) as _, ..std::mem::zeroed() }) != 0) {
                return std::ptr::null_mut();
            }
            CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
                CLASS, std::ptr::null(), WS_POPUP, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null())
        }
    }

    impl Watch {
        fn raise(&mut self, area: RECT, why: &str) {
            if self.cover.is_null() { return; }
            unsafe {
                SetLayeredWindowAttributes(self.cover, 0, 255, LWA_ALPHA);
                SetWindowPos(self.cover, HWND_TOPMOST, area.left, area.top, area.right - area.left, area.bottom - area.top,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER);
            }
            self.phase = Phase::Probation(Instant::now());
            self.other_front = None;
            crate::log::info(&format!("exit cover: {} raised ({why})", self.id));
        }

        fn lower(&mut self, why: &str) {
            unsafe { ShowWindow(self.cover, SW_HIDE) };
            self.phase = Phase::Watching;
            self.window_gone = false;
            self.other_front = None;
            crate::log::info(&format!("exit cover: {} lowered ({why})", self.id));
        }

        fn changed(&mut self, event: u32, hwnd: HWND) {
            let key = hwnd as isize;
            let before = self.windows.get(&key).copied().flatten();
            let gone = event == EVENT_OBJECT_DESTROY || event == EVENT_OBJECT_HIDE;
            if gone {
                if self.windows.remove(&key).is_none() { return; }
                if key == self.covered { self.window_gone = true; }
            } else {
                if unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd || owner(hwnd) != self.pid { return; }
                self.windows.insert(key, filled_monitor(hwnd));
            }
            if self.phase != Phase::Watching { return; }
            let covers_now = !gone && self.windows.get(&key).copied().flatten().is_some();
            let desktop = !gone && desktop_mode(hwnd);
            let mode_restored = self.own_mode && desktop;
            if !gone {
                // Filling the screen: remember whose mode the monitor runs. No longer filling it under the
                // desktop's mode: whatever was restored has been seen by this very change.
                if covers_now { self.own_mode = !desktop; } else if desktop { self.own_mode = false; }
            }
            let change = Change {
                was_covering: before.is_some(), gone,
                shown: !gone && unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 },
                covers_now, mode_restored,
                game_in_front: game_in_front(self.pid),
                aster_busy: aster_busy(&self.id),
                other_fills: self.windows.keys().any(|&other| other != key && filled_monitor(other as HWND).is_some()),
                settled: self.since.elapsed() >= STARTUP_GRACE,
            };
            let Some(area) = before.filter(|_| starts_exit(change)) else { return };
            if gone {
                // Looked at again in a moment (run): a game that is changing mode has a new window by then.
                if self.gone.is_none() { self.gone = Some(Gone { at: Instant::now(), area, window: key }); }
            } else {
                self.covered = key;
                self.window_gone = false;
                self.gone = None;
                self.raise(area, "left fullscreen");
            }
        }

        /// While nothing is covered: keeps the startup grace running from the moment the launch window
        /// lets go, and settles a window that went RECHECK ago.
        fn watch_tick(&mut self, process_alive: bool) {
            if crate::launch_curtain::watching(&self.id) {
                self.since = Instant::now();
                self.gone = None;
                return;
            }
            let Some(gone) = self.gone.filter(|gone| gone.at.elapsed() >= RECHECK) else { return };
            self.gone = None;
            let fills = shown_windows(self.pid).into_iter().any(|hwnd| filled_monitor(hwnd as HWND).is_some());
            if still_gone(process_alive, fills, game_in_front(self.pid), aster_busy(&self.id)) {
                self.covered = gone.window;
                self.window_gone = true;
                self.raise(gone.area, "window gone");
            }
        }

        /// While covered: lowers the cover as soon as the game, or something else, needs the screen.
        fn cover_tick(&mut self) {
            let covered = self.covered as HWND;
            let alive = unsafe { IsWindow(covered) != 0 };
            let other_fills = self.windows.keys().any(|&hwnd| hwnd != self.covered && filled_monitor(hwnd as HWND).is_some());
            let covered_fills = alive && filled_monitor(covered).is_some();
            let probation_over = !matches!(self.phase, Phase::Probation(since) if since.elapsed() < PROBATION);
            if screen_is_the_games_again(other_fills, covered_fills, covered_fills && !desktop_mode(covered), probation_over) {
                self.lower("the game fills the screen again");
                return;
            }
            match self.phase {
                Phase::Probation(since) if since.elapsed() >= PROBATION => {
                    let visible = alive && unsafe { IsWindowVisible(covered) != 0 };
                    let minimized = visible && unsafe { IsIconic(covered) != 0 };
                    match after_probation(true, self.window_gone || !alive, visible && !minimized, minimized) {
                        Verdict::Drop => self.lower(if minimized { "the game minimized its window" } else { "the game is still running" }),
                        Verdict::Keep => self.phase = Phase::Exiting(Instant::now()),
                    }
                }
                Phase::Exiting(since) => {
                    if since.elapsed() >= EXIT_LIMIT { return self.lower("the game did not end"); }
                    // Nobody else watches what is in front under the cover: a box of the game or another
                    // program asking something must not sit behind black for 15 seconds.
                    let front = unsafe { GetForegroundWindow() };
                    let front_pid = owner(front);
                    let other = !front.is_null() && front != self.cover && front_pid != self.pid && front_pid != std::process::id()
                        && unsafe { IsWindowVisible(front) != 0 && IsIconic(front) == 0 };
                    self.other_front = if other { self.other_front.or(Some(Instant::now())) } else { None };
                    let shows = !shown_windows(self.pid).is_empty();
                    if gives_way(shows, self.other_front.map(|since| since.elapsed())) {
                        self.lower(if shows { "the game shows another window" } else { "another program is in front" });
                    }
                }
                _ => {}
            }
        }
    }

    unsafe extern "system" fn on_event(_hook: HWINEVENTHOOK, event: u32, hwnd: HWND, object: i32, child: i32, _thread: u32, _time: u32) {
        if object != OBJID_WINDOW || child != 0 || hwnd.is_null() { return; }
        WATCH.with(|watch| if let Some(watch) = watch.borrow_mut().as_mut() { watch.changed(event, hwnd) });
    }

    fn seed(pid: u32) -> HashMap<isize, Option<RECT>> {
        unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
            let (pid, found) = &mut *(param as *mut (u32, HashMap<isize, Option<RECT>>));
            if owner(hwnd) == *pid && IsWindowVisible(hwnd) != 0 { found.insert(hwnd as isize, filled_monitor(hwnd)); }
            1
        }
        let mut search = (pid, HashMap::new());
        unsafe { EnumWindows(Some(visit), &mut search as *mut _ as LPARAM) };
        search.1
    }

    fn pump() {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn run(id: &str, process: Process) {
        let handle: HANDLE = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, process.pid) };
        if handle.is_null() { return; }
        if crate::launch_curtain::live_process_creation(process.pid) != Some(process.created) {
            unsafe { CloseHandle(handle) };
            return;
        }
        let cover = cover_window();
        let hook = unsafe { SetWinEventHook(EVENT_OBJECT_DESTROY, EVENT_OBJECT_LOCATIONCHANGE, std::ptr::null_mut(),
            Some(on_event), process.pid, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) };
        let windows = seed(process.pid);
        let own_mode = windows.iter().any(|(&hwnd, filled)| filled.is_some() && !desktop_mode(hwnd as HWND));
        WATCH.with(|watch| *watch.borrow_mut() = Some(Watch { id: id.to_owned(), pid: process.pid, windows,
            cover, phase: Phase::Watching, window_gone: false, covered: 0, since: Instant::now(), own_mode,
            gone: None, other_front: None }));
        let mut exited = false;
        loop {
            let wait = unsafe { MsgWaitForMultipleObjects(1, &handle, 0, 100, QS_ALLINPUT) };
            if wait == WAIT_OBJECT_0 { exited = true; }
            pump();
            let phase = WATCH.with(|watch| watch.borrow().as_ref().map(|w| w.phase));
            let Some(phase) = phase else { break };
            if phase == Phase::Watching {
                if exited || !still_followed(id, process) { break; }
                WATCH.with(|watch| if let Some(w) = watch.borrow_mut().as_mut() { w.watch_tick(!exited) });
                continue;
            }
            if crate::guide::presented() {
                WATCH.with(|watch| if let Some(w) = watch.borrow_mut().as_mut() { w.lower("Control Center opened") });
                continue;
            }
            if exited { break; }
            WATCH.with(|watch| if let Some(w) = watch.borrow_mut().as_mut() { w.cover_tick() });
        }
        let covering = WATCH.with(|watch| watch.borrow().as_ref().is_some_and(|w| w.phase != Phase::Watching));
        if exited && covering {
            // Aster comes back under the cover (the session's own return); then the cover fades.
            let steps = 8u32;
            for step in (0..steps).rev() {
                std::thread::sleep(FADE / steps);
                unsafe { SetLayeredWindowAttributes(cover, 0, (255 * step / steps) as u8, LWA_ALPHA) };
                pump();
            }
            crate::log::info(&format!("exit cover: {id} faded after the game ended"));
        }
        WATCH.with(|watch| *watch.borrow_mut() = None);
        unsafe {
            if !hook.is_null() { UnhookWinEvent(hook); }
            if !cover.is_null() { DestroyWindow(cover); }
            CloseHandle(handle);
        }
    }
}
