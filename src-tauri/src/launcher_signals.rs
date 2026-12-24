//! What tells the process tracker to look again. A full scan of every process used to run every
//! three seconds whether anything changed or not. Now Windows says when something can have changed:
//! the exact processes of each running game or app are waited on, a window coming to the front wakes
//! the tracker (a starting game takes the foreground), and so does Steam's per-game Running value.
//! The short timer is kept while a launch, a restart or an exit is in progress, and a slow full scan
//! stays as a safety net for anything no signal reports.
//!
//! The approach follows launchme by uxandai (game_sessions.cpp, process_freeze.cpp), used with
//! the author's permission.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, INVALID_HANDLE_VALUE, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, RegisterWaitForSingleObject, UnregisterWaitEx, WaitForSingleObject, INFINITE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WT_EXECUTEONLYONCE,
};

use crate::audio_devices::GameProcess;
use crate::store::AppState;

/// With no signal at all, the tracker still looks at every process this often.
pub(super) const SLOW_SCAN: Duration = Duration::from_secs(15);
/// Shortest gap between two scans that signals asked for: Alt+Tab, or a splash screen and then
/// the game, become one scan instead of several.
pub(super) const WAKE_SETTLE: Duration = Duration::from_millis(400);

pub(super) fn wake_tracker() {
    if let Some(tracker) = super::TRACKER_THREAD.get() { tracker.unpark(); }
}

/// Whether this tick needs the full scan: a signal arrived, something is still settling (a launch,
/// a restart, an exit), or the safety net is due.
pub(super) fn full_scan_due(woken: bool, settling: bool, since_full: Duration) -> bool {
    woken || settling || since_full >= SLOW_SCAN
}

fn creation(process: HANDLE) -> Option<u64> {
    let (mut start, mut exit, mut kernel, mut user) = unsafe { std::mem::zeroed::<(FILETIME, FILETIME, FILETIME, FILETIME)>() };
    let ok = unsafe { GetProcessTimes(process, &mut start, &mut exit, &mut kernel, &mut user) } != 0;
    ok.then_some((u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime))
}

struct ExitWait {
    process: HANDLE,
    wait: HANDLE,
    fired: Box<AtomicBool>,
}

enum Armed {
    Watching(ExitWait),
    Gone,
    Refused,
}

unsafe extern "system" fn process_exited(context: *mut core::ffi::c_void, _timed_out: bool) {
    // The flag lives in a box the wait owns; UnregisterWaitEx below lets this callback finish first.
    unsafe { (*(context as *const AtomicBool)).store(true, Ordering::Release) };
    wake_tracker();
}

impl ExitWait {
    fn arm(expected: GameProcess) -> Armed {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_INVALID_PARAMETER};
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, expected.pid) };
        if process.is_null() {
            // Windows answers "invalid parameter" for a process id that no longer exists.
            return if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER { Armed::Gone } else { Armed::Refused };
        }
        if unsafe { WaitForSingleObject(process, 0) } != WAIT_TIMEOUT || creation(process) != Some(expected.created) {
            unsafe { CloseHandle(process) };
            return Armed::Gone;
        }
        let fired = Box::new(AtomicBool::new(false));
        let mut wait: HANDLE = std::ptr::null_mut();
        let context = &*fired as *const AtomicBool as *const core::ffi::c_void;
        let ok = unsafe { RegisterWaitForSingleObject(&mut wait, process, Some(process_exited), context, INFINITE, WT_EXECUTEONLYONCE) } != 0;
        if !ok {
            unsafe { CloseHandle(process) };
            return Armed::Refused;
        }
        Armed::Watching(ExitWait { process, wait, fired })
    }
}

impl Drop for ExitWait {
    fn drop(&mut self) {
        unsafe {
            UnregisterWaitEx(self.wait, INVALID_HANDLE_VALUE);
            CloseHandle(self.process);
        }
    }
}

/// One kernel wait per process a session runs on, instead of a snapshot of the whole system.
#[derive(Default)]
pub(super) struct ExitWaits(HashMap<u32, (u64, ExitWait)>);

impl ExitWaits {
    /// Follows exactly these processes from now on. False when Windows refused a handle to any of
    /// them (a protected process, say): the tracker then keeps its short timer for that session.
    pub(super) fn follow(&mut self, wanted: &[GameProcess]) -> bool {
        let keep: HashSet<(u32, u64)> = wanted.iter().map(|process| (process.pid, process.created)).collect();
        self.0.retain(|&pid, (created, wait)| keep.contains(&(pid, *created)) && !wait.fired.load(Ordering::Acquire));
        let mut all = true;
        for &process in wanted {
            if self.0.contains_key(&process.pid) { continue; }
            match ExitWait::arm(process) {
                Armed::Watching(wait) => { self.0.insert(process.pid, (process.created, wait)); }
                Armed::Gone => {}
                Armed::Refused => all = false,
            }
        }
        all
    }
}

/// Steam keeps HKCU\Software\Valve\Steam\Apps\<id>\Running at 1 while a game of its runs. Only a
/// change in which games are running wakes the tracker; the downloads Steam records there do not.
pub(super) fn watch_steam_running() {
    let _ = std::thread::Builder::new().name("Aster Steam running".into()).spawn(|| {
        use windows_sys::Win32::System::Registry::{RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY,
            HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME};
        let path: Vec<u16> = "Software\\Valve\\Steam\\Apps\0".encode_utf16().collect();
        let mut last: Option<HashSet<String>> = None;
        loop {
            let mut key: HKEY = std::ptr::null_mut();
            if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ | KEY_NOTIFY, &mut key) } != 0 {
                // The key appears the first time Steam runs a game.
                std::thread::sleep(Duration::from_secs(300));
                continue;
            }
            loop {
                let now = steam_running_apps(key);
                if steam_running_changed(last.as_ref(), &now) { wake_tracker(); }
                last = Some(now);
                // Blocks until something under the key changes.
                let changed = unsafe { RegNotifyChangeKeyValue(key, 1, REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET,
                    std::ptr::null_mut(), 0) };
                if changed != 0 { break; }
                // Steam writes several values in a row as a game starts or ends.
                std::thread::sleep(Duration::from_millis(300));
            }
            unsafe { RegCloseKey(key) };
            std::thread::sleep(Duration::from_secs(30));
        }
    });
}

fn steam_running_changed(before: Option<&HashSet<String>>, now: &HashSet<String>) -> bool {
    before.is_some_and(|before| before != now)
}

fn steam_running_apps(apps: windows_sys::Win32::System::Registry::HKEY) -> HashSet<String> {
    use windows_sys::Win32::System::Registry::{RegEnumKeyExW, RegGetValueW, RRF_RT_REG_DWORD};
    let value: Vec<u16> = "Running\0".encode_utf16().collect();
    let mut running = HashSet::new();
    for index in 0.. {
        let mut name = [0u16; 64];
        let mut len = name.len() as u32;
        let status = unsafe { RegEnumKeyExW(apps, index, name.as_mut_ptr(), &mut len, std::ptr::null(),
            std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
        // A name too long for an app id is skipped; anything else ends the list.
        if status == windows_sys::Win32::Foundation::ERROR_MORE_DATA { continue; }
        if status != 0 { break; }
        name[(len as usize).min(name.len() - 1)] = 0;
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let read = unsafe { RegGetValueW(apps, name.as_ptr(), value.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(),
            &mut data as *mut u32 as *mut core::ffi::c_void, &mut size) };
        if read == 0 && data != 0 { running.insert(String::from_utf16_lossy(&name[..len as usize])); }
    }
    running
}

/// How long a game's window may stop answering Windows before Aster writes it down, and before
/// Aster comes forward so the player is not left in front of a frozen picture. Windows itself
/// marks a window as not responding only after five seconds without an answer.
const HUNG_LOG: Duration = Duration::from_secs(6);
// A minute: a first start that builds its shaders can stop answering for a good while, and Aster
// must not jump over a game that is only busy.
const HUNG_RAISE: Duration = Duration::from_secs(60);

struct Hung {
    window: isize,
    since: Instant,
    logged: bool,
    raised: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum HangStep {
    Quiet,
    Log(Duration),
    Raise(Duration),
}

/// One step for each check. Any answer from the window starts over: a game that blocks for a
/// moment while loading is never treated as frozen.
fn hang_step(state: &mut Option<Hung>, window: Option<isize>, now: Instant) -> HangStep {
    let Some(window) = window else {
        *state = None;
        return HangStep::Quiet;
    };
    if state.as_ref().is_none_or(|hung| hung.window != window) {
        *state = Some(Hung { window, since: now, logged: false, raised: false });
    }
    let Some(hung) = state.as_mut() else { return HangStep::Quiet };
    let frozen = now.saturating_duration_since(hung.since);
    if !hung.logged && frozen >= HUNG_LOG {
        hung.logged = true;
        return HangStep::Log(frozen);
    }
    if hung.logged && !hung.raised && frozen >= HUNG_RAISE {
        hung.raised = true;
        return HangStep::Raise(frozen);
    }
    HangStep::Quiet
}

/// The last window of the running game seen answering, and the freeze being timed, if any.
#[derive(Default)]
pub(super) struct HangWatch {
    known: Option<(String, isize)>,
    hung: Option<Hung>,
}

/// A window that Windows marks as not responding, or that does not answer an empty message.
fn window_hung(hwnd: HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsHungAppWindow, IsWindow, SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_NULL};
    if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 { return false; }
    if unsafe { IsHungAppWindow(hwnd) } != 0 { return true; }
    let answered = unsafe { SendMessageTimeoutW(hwnd, WM_NULL, 0, 0, SMTO_ABORTIFHUNG | SMTO_BLOCK, 500, std::ptr::null_mut()) } != 0;
    // A window destroyed meanwhile does not answer either, and is not frozen.
    !answered && unsafe { IsWindow(hwnd) } != 0
}

fn window_class(hwnd: HWND) -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut class = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
    String::from_utf16_lossy(&class[..len])
}

/// Whether the player is looking at this window: it is in front, or Windows put its "not
/// responding" ghost in its place, or nothing is in front at all.
fn player_sees(front: HWND, window: HWND) -> bool {
    front == window || front.is_null() || window_class(front) == "Ghost" || super::game_return::desktop_in_front()
}

/// Run every couple of seconds while games run. When the one running game's window has stopped
/// answering for a while, Aster says so in its log and then comes forward over it, with a notice
/// that offers its own Close game. The game is never ended here: it may still be saving.
pub(super) fn check_hang(app: &AppHandle, games: &[String], watch: &mut HangWatch) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindow, GW_OWNER};
    let [id] = games else {
        *watch = HangWatch::default();
        return;
    };
    let pids: Vec<u32> = super::game_audio_processes(id).into_iter()
        .filter(|process| crate::launch_curtain::live_process_creation(process.pid) == Some(process.created))
        .map(|process| process.pid).collect();
    if pids.is_empty() {
        *watch = HangWatch::default();
        return;
    }
    if watch.known.as_ref().is_some_and(|(known, _)| known != id) { watch.known = None; }
    let front = unsafe { GetForegroundWindow() };
    let front_is_game = !front.is_null() && pids.contains(&super::window_owner(front))
        && unsafe { GetWindow(front, GW_OWNER) }.is_null();
    let front_hung = front_is_game && window_hung(front);
    if front_is_game && !front_hung { watch.known = Some((id.clone(), front as isize)); }
    // A frozen window can be swapped for Windows' ghost and hidden, so the one last seen answering counts too.
    let candidate = if front_hung { Some(front as isize) } else {
        watch.known.as_ref().map(|(_, window)| *window).filter(|&window| {
            let hwnd = window as HWND;
            pids.contains(&super::window_owner(hwnd)) && player_sees(front, hwnd) && window_hung(hwnd)
        })
    };
    match hang_step(&mut watch.hung, candidate, Instant::now()) {
        HangStep::Quiet => {}
        // Most games stop answering while they load: only a long freeze is a warning.
        HangStep::Log(frozen) => crate::log::info(&format!("game {id}: its window has not answered for {} s, usually a loading", frozen.as_secs())),
        HangStep::Raise(frozen) => {
            let console = crate::gaming_mode::active() && !crate::guide::presented()
                && crate::app_controller::input_desktop_matches();
            crate::log::warn(&format!("game {id}: still not responding after {} s; Aster comes forward={console}, the game keeps running",
                frozen.as_secs()));
            if !console { return; }
            let name = crate::find_game(&app.state::<AppState>(), id).map(|game| game.name).unwrap_or_default();
            let _ = app.emit("game-not-responding", serde_json::json!({ "id": id, "name": name }));
            super::to_front(app);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_or_the_safety_net_start_a_full_scan() {
        assert!(full_scan_due(true, false, Duration::ZERO));
        assert!(full_scan_due(false, true, Duration::ZERO));
        assert!(!full_scan_due(false, false, Duration::from_secs(14)));
        assert!(full_scan_due(false, false, SLOW_SCAN));
    }

    #[test]
    fn only_a_change_in_running_steam_games_wakes_the_tracker() {
        let one: HashSet<String> = ["620".to_owned()].into();
        let none = HashSet::new();
        assert!(!steam_running_changed(None, &one));
        assert!(!steam_running_changed(Some(&one), &one));
        assert!(steam_running_changed(Some(&one), &none));
        assert!(steam_running_changed(Some(&none), &one));
    }

    #[test]
    fn a_freeze_is_logged_then_raised_once_and_any_answer_starts_over() {
        let t = Instant::now();
        let mut state = None;
        assert_eq!(hang_step(&mut state, Some(7), t), HangStep::Quiet);
        assert_eq!(hang_step(&mut state, Some(7), t + Duration::from_secs(4)), HangStep::Quiet);
        assert_eq!(hang_step(&mut state, Some(7), t + Duration::from_secs(6)), HangStep::Log(Duration::from_secs(6)));
        assert_eq!(hang_step(&mut state, Some(7), t + Duration::from_secs(10)), HangStep::Quiet);
        assert_eq!(hang_step(&mut state, Some(7), t + Duration::from_secs(16)), HangStep::Quiet);
        assert_eq!(hang_step(&mut state, Some(7), t + Duration::from_secs(40)), HangStep::Quiet);
        assert_eq!(hang_step(&mut state, Some(7), t + Duration::from_secs(61)), HangStep::Raise(Duration::from_secs(61)));
        // The window answered once: the count starts again.
        assert_eq!(hang_step(&mut state, None, t + Duration::from_secs(42)), HangStep::Quiet);
        assert_eq!(hang_step(&mut state, Some(7), t + Duration::from_secs(44)), HangStep::Quiet);
        assert_eq!(hang_step(&mut state, Some(7), t + Duration::from_secs(49)), HangStep::Quiet);
        // Another window freezing is timed from its own start.
        assert_eq!(hang_step(&mut state, Some(9), t + Duration::from_secs(60)), HangStep::Quiet);
        assert_eq!(hang_step(&mut state, Some(9), t + Duration::from_secs(66)), HangStep::Log(Duration::from_secs(6)));
    }
}
