//! Every window Aster opens (an app, a program, a web page, a game) fills the screen without a frame and
//! stays that way, as on a console, in Gaming Mode and on the Windows desktop alike (Andrea, 21 Dec: «Le
//! finestre non devono esistere quando c'è Aster … Aster deve pensare una schermata alla volta»).
//! launcher.rs decides which window is an app's real main window (never a splash or an owned prompt) and
//! calls `fit` and `keep` for it; launch_curtain.rs and the game tracker name the games (`follow_game`).
//! A window that can't lose its frame is maximized, or centred when it can't grow.
//!
//! The pattern is the one tiling window managers use (GlazeWM, GPL-3.0, written from scratch here): one
//! out-of-context SetWinEventHook on location changes, filtered to the few windows Aster follows, and a
//! short settle before acting so a window that is being moved by its own code isn't fought frame by frame.
//! The settle is only for those later moves: an app Aster has just started is also asked to open
//! maximized (launch_feedback.rs), and its first main window is maximized the moment it is shown.
//! A game's windows are fitted at the event itself: the borderless tools (Borderless Gaming, NoMoreBorder)
//! look at the windows a few times a second, so the game is first seen in its window. The frame styles and
//! the geometry are gaming_mode.rs's. A window that already covers its whole screen (fullscreen video, a
//! borderless game, F11 in a browser) is left as it is, and so is an app that keeps undoing the change.

use std::{sync::Mutex, time::{Duration, Instant}};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::{Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED},
        Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONULL}},
    UI::{
        Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
        WindowsAndMessaging::*,
    },
};

use crate::failure::{self, Code};

/// How long a window's own moves may settle before Aster maximizes it again.
const SETTLE: Duration = Duration::from_millis(350);
/// An app that undoes the maximize this many times in `PATIENCE` keeps its own size.
const ATTEMPTS: usize = 3;
const PATIENCE: Duration = Duration::from_secs(20);

struct Kept {
    hwnd: isize,
    pid: u32,
    birth: u64,
    due: Option<Instant>,
    fixes: Vec<Instant>,
}

static KEPT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());
/// Whether the watching thread runs. It ends, with its hooks, as soon as no window is left to follow.
static WATCHING: Mutex<bool> = Mutex::new(false);

/// A game Aster follows: each of its windows is made full screen at the event that shows or changes it.
struct Followed {
    pid: u32,
    birth: u64,
    fixes: Vec<Instant>,
    /// A window to look at again: (window, when, looks left). A game can answer late, or change its frame
    /// a moment after the event.
    again: Option<(isize, Instant, u8)>,
}

static GAMES: Mutex<Vec<Followed>> = Mutex::new(Vec::new());
const LOOK_AGAIN: Duration = Duration::from_millis(150);
const LOOKS: u8 = 14;
/// Fits in `PATIENCE` after which a game that keeps taking its window back is left to the slower tracker.
const GAME_FITS: usize = 16;

/// From now on every window of this game (its process, by pid and creation) is made full screen as soon as
/// Windows reports it. Called once the game's own window has been recognized, never for a launcher.
pub(crate) fn follow_game(pid: u32, birth: u64) {
    if pid == 0 || birth == 0 || pid == std::process::id() { return; }
    {
        let mut games = GAMES.lock().unwrap_or_else(|e| e.into_inner());
        if games.iter().any(|game| game.pid == pid && game.birth == birth) { return; }
        games.retain(|game| game.pid != pid);
        games.push(Followed { pid, birth, fixes: Vec::new(), again: None });
    }
    start_watching();
}

/// Whether a game's window may be fitted while `front` is in front: the window itself, Aster's own screen
/// (the launch window), nothing, or another window of the game that doesn't fill the screen.
fn game_turn(window_in_front: bool, front_owner: u32, own: u32, game: u32, front_covers: bool) -> bool {
    window_in_front || front_owner == 0 || front_owner == own || (front_owner == game && !front_covers)
}

/// Fits one of a followed game's windows. True once it needs no other look.
fn fit_game(hwnd: HWND, pid: u32, birth: u64) -> bool {
    unsafe {
        if IsWindow(hwnd) == 0 || GetAncestor(hwnd, GA_ROOT) != hwnd || IsWindowVisible(hwnd) == 0 { return true; }
        let front = GetForegroundWindow();
        if !game_turn(front == hwnd, owner(front), std::process::id(), pid, covers_screen(front)) { return true; }
    }
    if crate::guide::presented() || crate::launch_curtain::live_process_creation(pid) != Some(birth) { return true; }
    if !crate::gaming_mode::fit_now(hwnd as isize, pid, true) { return covers_screen(hwnd); }
    let mut games = GAMES.lock().unwrap_or_else(|e| e.into_inner());
    let Some(game) = games.iter_mut().find(|game| game.pid == pid) else { return true };
    let now = Instant::now();
    game.fixes.retain(|at| now.saturating_duration_since(*at) < PATIENCE);
    game.fixes.push(now);
    let (first, tired) = (game.fixes.len() == 1, game.fixes.len() >= GAME_FITS);
    if tired { games.retain(|game| game.pid != pid); }
    drop(games);
    if tired {
        failure::log("INFO", Code::WindowKeepsOwnSize, "a game keeps taking its window back; Aster stops following each change");
    } else if first {
        crate::log::info(&format!("game window made full screen as it appeared pid={pid}"));
    }
    tired
}

/// A window of a followed game was created, shown or changed.
fn game_changed(event: u32, hwnd: HWND) -> bool {
    let pid = owner(hwnd);
    let Some(birth) = GAMES.try_lock().ok().and_then(|games| games.iter().find(|game| game.pid == pid).map(|game| game.birth)) else { return false };
    if event == EVENT_OBJECT_CREATE { open_without_animation(hwnd); return true; }
    if event == EVENT_OBJECT_DESTROY { return true; }
    let done = fit_game(hwnd, pid, birth);
    if let Some(game) = GAMES.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|game| game.pid == pid) {
        if !done { game.again = Some((hwnd as isize, Instant::now() + LOOK_AGAIN, LOOKS)); }
        else if game.again.is_some_and(|(other, _, _)| other == hwnd as isize) { game.again = None; }
    }
    true
}

/// The second looks that are due, and the games that have closed.
fn look_again() {
    let now = Instant::now();
    let due: Vec<(isize, u32, u64, u8)> = {
        let mut games = GAMES.lock().unwrap_or_else(|e| e.into_inner());
        games.retain(|game| crate::launch_curtain::live_process_creation(game.pid) == Some(game.birth));
        games.iter_mut().filter_map(|game| {
            let (hwnd, _, left) = game.again.filter(|&(_, at, _)| at <= now)?;
            game.again = None;
            Some((hwnd, game.pid, game.birth, left))
        }).collect()
    };
    for (handle, pid, birth, left) in due {
        if owner(handle as HWND) != pid || fit_game(handle as HWND, pid, birth) || left <= 1 { continue; }
        if let Some(game) = GAMES.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|game| game.pid == pid) {
            game.again.get_or_insert((handle, Instant::now() + LOOK_AGAIN, left - 1));
        }
    }
}

/// Windows' own opening and closing animation shows the window small and growing: off for these windows.
fn open_without_animation(hwnd: HWND) {
    let disable = 1i32;
    unsafe {
        if GetAncestor(hwnd, GA_ROOT) != hwnd { return; }
        DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED as u32, (&disable as *const i32).cast(), size_of::<i32>() as u32);
    }
}

/// How long after its start an app's first window is maximized as it appears.
const FIRST_WINDOW: Duration = Duration::from_secs(45);

/// Apps Aster has just started whose first main window hasn't appeared yet: (pid, creation, until).
static EXPECTED: Mutex<Vec<(u32, u64, Instant)>> = Mutex::new(Vec::new());

/// The app started as `pid` gets its first main window maximized the moment Windows shows it,
/// instead of when the launcher notices it a little later. Only for apps, never for games.
pub(crate) fn expect(pid: u32) {
    if pid == 0 { return; }
    let Some(birth) = crate::launch_curtain::live_process_creation(pid) else { return };
    {
        let mut expected = EXPECTED.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        expected.retain(|&(other, _, until)| other != pid && until > now);
        expected.push((pid, birth, now + FIRST_WINDOW));
    }
    start_watching();
}

fn start_watching() {
    let mut watching = WATCHING.lock().unwrap_or_else(|e| e.into_inner());
    if !*watching { *watching = std::thread::Builder::new().name("window-maximizer".into()).spawn(watch).is_ok(); }
}

/// Nothing left to follow: marks the thread as ended, so the next window starts a new one.
fn idle() -> bool {
    let mut watching = WATCHING.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let waiting = {
        let mut expected = EXPECTED.lock().unwrap_or_else(|e| e.into_inner());
        expected.retain(|&(_, _, until)| until > now);
        !expected.is_empty()
    };
    if waiting || !GAMES.lock().unwrap_or_else(|e| e.into_inner()).is_empty() || !KEPT.lock().unwrap_or_else(|e| e.into_inner()).is_empty() { return false; }
    *watching = false;
    true
}

/// A window that can't be resized or maximized, opened maximized all the same because Aster asked for the
/// app's first window that way (launch_feedback.rs): it is stretched and goes back to its own size.
fn stretched(style: u32, zoomed: bool, owned: bool) -> bool {
    zoomed && !owned && style & (WS_MAXIMIZEBOX | WS_THICKFRAME | WS_CHILD) == 0
}

/// A window that looks like an app's main window from its styles alone: a resizable, captioned,
/// unowned top-level window, not a splash (no caption), a tool window, a dialog or a fullscreen picture.
fn main_window_shape(style: u32, ex: u32, owned: bool, dialog: bool, covers: bool) -> bool {
    let frame = WS_CAPTION | WS_MAXIMIZEBOX | WS_THICKFRAME;
    style & frame == frame && style & (WS_CHILD | WS_DISABLED | WS_MINIMIZE) == 0
        && ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_DLGMODALFRAME) == 0
        && !owned && !dialog && !covers
}

/// The window's showing may also bring it to the front, but Aster never pulls a background app forward:
/// only a window already in front, or one appearing over Aster itself.
fn may_take_front(hwnd: HWND) -> bool {
    let front = unsafe { GetForegroundWindow() };
    front == hwnd || owner(front) == std::process::id()
}

/// EVENT_OBJECT_SHOW for a window of an app Aster is starting: full screen now, before its first frame
/// reaches the screen at the saved size, and kept that way from then on.
fn shown(hwnd: HWND) {
    let pid = owner(hwnd);
    if pid == 0 { return; }
    let birth = {
        let Ok(mut expected) = EXPECTED.try_lock() else { return };
        let now = Instant::now();
        expected.retain(|&(_, _, until)| until > now);
        let Some(&(_, birth, _)) = expected.iter().find(|&&(other, _, _)| other == pid) else { return };
        birth
    };
    unsafe {
        if GetAncestor(hwnd, GA_ROOT) != hwnd || IsWindowVisible(hwnd) == 0 { return; }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if stretched(style, IsZoomed(hwnd) != 0, !GetWindow(hwnd, GW_OWNER).is_null()) {
            ShowWindowAsync(hwnd, SW_RESTORE);
            crate::log::info(&format!("window reshaped: class={} fixed size opened maximized, given its own size back", class_name(hwnd)));
            return;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if !main_window_shape(style, ex, !GetWindow(hwnd, GW_OWNER).is_null(), class_is_dialog(hwnd), IsZoomed(hwnd) == 0 && covers_screen(hwnd)) { return; }
    }
    if crate::launch_curtain::live_process_creation(pid) != Some(birth) || crate::guide::presented() || !crate::app_controller::input_desktop_matches()
        || !crate::app_controller::permits_game_input(hwnd) || crate::launcher::foreground_is_tracked_game(hwnd) { return; }
    if !crate::gaming_mode::fit_now(hwnd as isize, pid, false) && !covers_screen(hwnd) {
        if !may_take_front(hwnd) { return; }
        unsafe { ShowWindowAsync(hwnd, SW_MAXIMIZE); }
        crate::log::info(&format!("window reshaped: class={} maximized with its frame as it appeared", class_name(hwnd)));
    }
    EXPECTED.lock().unwrap_or_else(|e| e.into_inner()).retain(|&(other, _, _)| other != pid);
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if !kept.iter().any(|item| item.hwnd == hwnd as isize) {
        kept.push(Kept { hwnd: hwnd as isize, pid, birth, due: None, fixes: Vec::new() });
    }
}

fn owner(hwnd: HWND) -> u32 {
    let mut pid = 0;
    if !hwnd.is_null() { unsafe { GetWindowThreadProcessId(hwnd, &mut pid); } }
    pid
}

fn class_is_dialog(hwnd: HWND) -> bool {
    let mut class = [0u16; 24];
    let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
    length == 0 || class[..length].iter().copied().eq("#32770".encode_utf16())
}

/// The window already covers its whole monitor: a fullscreen picture is left as it is.
fn covers_screen(hwnd: HWND) -> bool {
    let mut frame = RECT::default();
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..unsafe { std::mem::zeroed() } };
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 || GetWindowRect(hwnd, &mut frame) == 0 { return false; }
    }
    let screen = info.rcMonitor;
    frame.left <= screen.left && frame.top <= screen.top && frame.right >= screen.right && frame.bottom >= screen.bottom
}

/// The checks shared by Aster and the signed helper: a visible, enabled, unowned top-level window in
/// front, not a dialog or a tool window, not already maximized or fullscreen.
fn eligible(hwnd: HWND) -> Option<bool> {
    unsafe {
        if hwnd.is_null() || GetForegroundWindow() != hwnd || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0
            || IsZoomed(hwnd) != 0 || !GetWindow(hwnd, GW_OWNER).is_null() || GetAncestor(hwnd, GA_ROOT) != hwnd { return None; }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if style & (WS_CHILD | WS_DISABLED) != 0 || ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_DLGMODALFRAME) != 0
            || class_is_dialog(hwnd) || covers_screen(hwnd) { return None; }
        // A window that can't be maximized keeps its native size, centred, so its hit targets stay
        // where the app draws them.
        Some(style & (WS_MAXIMIZEBOX | WS_THICKFRAME) != (WS_MAXIMIZEBOX | WS_THICKFRAME))
    }
}

/// Full screen without a frame for `hwnd`, in front. The caller has already decided it is the main window
/// of an app Aster opened, not a game. A window that can't lose its frame is maximized, or centred.
pub(crate) fn fit(hwnd: HWND) -> bool {
    if hwnd.is_null() || unsafe { GetForegroundWindow() } != hwnd { return false; }
    crate::gaming_mode::fit_now(hwnd as isize, owner(hwnd), false) || maximize(hwnd)
}

fn maximize(hwnd: HWND) -> bool {
    let Some(fixed) = eligible(hwnd) else { return false };
    if fixed { crate::launch_curtain::center_fixed(hwnd); } else { unsafe { ShowWindowAsync(hwnd, SW_MAXIMIZE); } }
    crate::log::info(&format!("window reshaped: class={} {}", class_name(hwnd),
        if fixed { "fixed size, centred" } else { "maximized with its frame" }));
    true
}

fn class_name(hwnd: HWND) -> String {
    let mut class = [0u16; 64];
    let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
    String::from_utf16_lossy(&class[..length])
}

/// The signed helper only: the window in front belongs to the elevated app it drives. Its root window
/// is framed once, like any window Aster opens; dialogs and prompts keep their own place.
pub(crate) fn fit_elevated(window: HWND, pid: u32) {
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    if root == window && owner(root) == pid { maximize(root); }
}

/// Keeps `hwnd` of process `pid` full screen from now on.
pub(crate) fn keep(hwnd: HWND, pid: u32) {
    let Some(birth) = crate::launch_curtain::live_process_creation(pid) else { return };
    unsafe { if IsZoomed(hwnd) == 0 && !covers_screen(hwnd) && eligible(hwnd).is_none_or(|fixed| fixed) { return; } }
    {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|item| item.hwnd != hwnd as isize && alive(item));
        kept.push(Kept { hwnd: hwnd as isize, pid, birth, due: None, fixes: Vec::new() });
    }
    start_watching();
}

fn alive(item: &Kept) -> bool {
    let hwnd = item.hwnd as HWND;
    let window = unsafe { IsWindow(hwnd) != 0 };
    window && owner(hwnd) == item.pid && crate::launch_curtain::live_process_creation(item.pid) == Some(item.birth)
}

unsafe extern "system" fn moved(_hook: HWINEVENTHOOK, event: u32, hwnd: HWND, object: i32, child: i32, _thread: u32, _time: u32) {
    if object != OBJID_WINDOW || child != 0 || hwnd.is_null() { return; }
    if game_changed(event, hwnd) { return; }
    if event == EVENT_OBJECT_CREATE {
        let expected = EXPECTED.try_lock().is_ok_and(|expected| !expected.is_empty()
            && { let pid = owner(hwnd); expected.iter().any(|&(other, _, _)| other == pid) });
        if expected { open_without_animation(hwnd); }
        return;
    }
    // The first fit happens as the window appears; only later moves wait for SETTLE.
    if event == EVENT_OBJECT_SHOW { shown(hwnd); return; }
    if matches!(event, EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_FOREGROUND) { return; }
    let Ok(mut kept) = KEPT.try_lock() else { return };
    if event == EVENT_OBJECT_DESTROY {
        kept.retain(|item| item.hwnd != hwnd as isize);
    } else if let Some(item) = kept.iter_mut().find(|item| item.hwnd == hwnd as isize) {
        item.due = Some(Instant::now() + SETTLE);
    }
}

// The user is dragging or resizing with the mouse, or a menu is open: not now.
fn busy(hwnd: HWND) -> bool {
    let thread = unsafe { GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) };
    let mut gui = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..unsafe { std::mem::zeroed() } };
    thread == 0 || unsafe { GetGUIThreadInfo(thread, &mut gui) } == 0
        || gui.flags & (GUI_INMOVESIZE | GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE) != 0
}

fn settle() {
    let now = Instant::now();
    let due: Vec<(isize, u32)> = {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(alive);
        kept.iter_mut().filter(|item| item.due.is_some_and(|at| at <= now))
            .map(|item| { item.due = None; (item.hwnd, item.pid) }).collect()
    };
    for (handle, pid) in due {
        let hwnd = handle as HWND;
        if busy(hwnd) || crate::launcher::foreground_is_tracked_game(hwnd) || crate::guide::presented()
            || !crate::app_controller::input_desktop_matches() || !crate::app_controller::permits_game_input(hwnd) { continue; }
        if !fit(hwnd) { continue; }
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let Some(item) = kept.iter_mut().find(|item| item.hwnd == handle && item.pid == pid) else { continue };
        item.fixes.retain(|at| now.saturating_duration_since(*at) < PATIENCE);
        item.fixes.push(now);
        if item.fixes.len() >= ATTEMPTS {
            kept.retain(|item| item.hwnd != handle);
            drop(kept);
            failure::log("INFO", Code::WindowKeepsOwnSize, "an app keeps restoring its own window size; Aster stops maximizing it");
        }
    }
}

fn watch() {
    unsafe {
        let hooks = [EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_SHOW, EVENT_OBJECT_CREATE,
            EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND].map(|event|
            SetWinEventHook(event, event, std::ptr::null_mut(), Some(moved), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS));
        if hooks.iter().all(|hook| hook.is_null()) {
            failure::warn(Code::WindowMaximizerUnavailable, "windows Aster opens are maximized once but not kept maximized");
            // WATCHING stays true: Windows refused once, asking again for every window changes nothing.
            return;
        }
        loop {
            // The hook's reports arrive as messages to this thread.
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 100, QS_ALLINPUT);
            let mut message = std::mem::zeroed::<MSG>();
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 { DispatchMessageW(&message); }
            look_again();
            settle();
            if idle() { break; }
        }
        for hook in hooks { if !hook.is_null() { UnhookWinEvent(hook); } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_kept_or_framed_without_a_real_window() {
        assert!(!fit(std::ptr::null_mut()));
        assert!(eligible(std::ptr::null_mut()).is_none());
        keep(std::ptr::null_mut(), 0);
        assert!(KEPT.lock().unwrap().iter().all(|item| item.hwnd != 0));
        expect(0);
        assert!(EXPECTED.lock().unwrap().iter().all(|&(pid, _, _)| pid != 0));
    }

    #[test]
    fn a_games_window_is_fitted_on_its_turn_only() {
        let (aster, game, other) = (1, 7, 9);
        assert!(game_turn(true, game, aster, game, true));
        // Under the launch window, or with nothing in front, the new window is ready before it is seen.
        assert!(game_turn(false, aster, aster, game, true));
        assert!(game_turn(false, 0, aster, game, false));
        // A small first window gives way to the real one; a second window never covers the game.
        assert!(game_turn(false, game, aster, game, false));
        assert!(!game_turn(false, game, aster, game, true));
        // Another program in front: nothing of the game changes behind it.
        assert!(!game_turn(false, other, aster, game, false));
    }

    #[test]
    fn a_game_is_followed_once() {
        follow_game(0, 5);
        follow_game(std::process::id(), 5);
        assert!(GAMES.lock().unwrap().iter().all(|game| game.pid != 0 && game.pid != std::process::id()));
    }

    #[test]
    fn a_fixed_window_opened_maximized_gets_its_own_size_back() {
        let fixed = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_VISIBLE;
        assert!(stretched(fixed, true, false));
        assert!(stretched(WS_POPUP | WS_VISIBLE, true, false));
        assert!(!stretched(fixed, false, false));
        assert!(!stretched(fixed, true, true));
        assert!(!stretched(WS_OVERLAPPEDWINDOW | WS_VISIBLE, true, false));
        assert!(!stretched(WS_POPUP | WS_THICKFRAME, true, false));
    }

    #[test]
    fn only_an_app_main_window_is_maximized_as_it_appears() {
        let main = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
        assert!(main_window_shape(main, 0, false, false, false));
        // A splash has no caption or frame; a fixed-size window keeps its size.
        assert!(!main_window_shape(WS_POPUP | WS_VISIBLE, 0, false, false, false));
        assert!(!main_window_shape(main & !WS_THICKFRAME, 0, false, false, false));
        assert!(!main_window_shape(main, WS_EX_TOOLWINDOW, false, false, false));
        assert!(!main_window_shape(main, WS_EX_DLGMODALFRAME, false, false, false));
        assert!(!main_window_shape(main, 0, true, false, false));
        assert!(!main_window_shape(main, 0, false, true, false));
        // Already fullscreen or minimized: left as it is. One opened maximized still loses its frame.
        assert!(!main_window_shape(main, 0, false, false, true));
        assert!(main_window_shape(main | WS_MAXIMIZE, 0, false, false, false));
        assert!(!main_window_shape(main | WS_MINIMIZE, 0, false, false, false));
        assert!(!main_window_shape(main | WS_DISABLED, 0, false, false, false));
    }
}
