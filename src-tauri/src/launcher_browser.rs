//! Adopt the browser window opened by a link or an Aster website app.

use super::{app_return, exe_of, explorer_path_key, focus_window, open_uri, open_uri_process, window_owner};
use std::{
    collections::HashMap,
    path::Path,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
    System::Threading::GetCurrentThreadId,
    UI::{
        Shell::{AssocQueryStringW, ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE},
        WindowsAndMessaging::{
            AllowSetForegroundWindow, EnumWindows, GetAncestor, GetForegroundWindow, GetWindow,
            GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, IsZoomed, SetWindowPos, ShowWindow, GA_ROOTOWNER,
            SW_MAXIMIZE,
            GWL_EXSTYLE, GW_OWNER, HWND_NOTOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
            SWP_NOSIZE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        },
    },
};

const HANDOFF_LIMIT: Duration = Duration::from_secs(8);
const STARTUP_GRACE: Duration = Duration::from_millis(350);
/// Andrea, 11 Dec (E68): a link opened again lands in a tab of a window that may not change at all.
/// After this long the browser's most recently used window (first in z-order) comes in front.
const LAST_RESORT: Duration = Duration::from_millis(1200);
const POLL: Duration = Duration::from_millis(45);

#[derive(PartialEq, Eq)]
struct Surface {
    hwnd: isize,
    pid: u32,
    caption: Vec<u16>,
}

#[derive(Default)]
struct Identity {
    executable: Option<String>,
    started: Option<(u32, u64)>,
}

impl Identity {
    fn matches(&self, pid: u32) -> bool {
        if pid == 0 || pid == std::process::id() { return false; }
        if let Some(expected) = &self.executable {
            return exe_of(pid).is_some_and(|exe| explorer_path_key(Path::new(&exe)) == *expected);
        }
        self.started.is_some_and(|(expected, created)| {
            pid == expected && crate::launch_curtain::live_process_creation(pid) == Some(created)
        })
    }
}

pub(super) fn default_executable(scheme: &str) -> Option<String> {
    let protocol: Vec<_> = scheme.encode_utf16().chain([0]).collect();
    let mut output = vec![0; 32768];
    let mut length = output.len() as u32;
    let status = unsafe {
        AssocQueryStringW(ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, protocol.as_ptr(),
            std::ptr::null(), output.as_mut_ptr(), &mut length)
    };
    if status != 0 || length == 0 { return None; }
    let value = String::from_utf16(output.get(..length.saturating_sub(1) as usize)?).ok()?;
    Path::new(&value).is_absolute().then_some(value)
}

fn normal_window(hwnd: HWND) -> bool {
    if unsafe { IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() } { return false; }
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    if style & ((WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize) != 0 { return false; }
    let mut cloaked = 0u32;
    let result = unsafe {
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(),
            std::mem::size_of_val(&cloaked) as u32)
    };
    result < 0 || cloaked == 0
}

fn surfaces(identity: &Identity) -> Vec<Surface> {
    struct Scan<'a> {
        identity: &'a Identity,
        matches: HashMap<u32, bool>,
        windows: Vec<Surface>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        let scan = unsafe { &mut *(param as *mut Scan<'_>) };
        if !normal_window(hwnd) { return 1; }
        let pid = window_owner(hwnd);
        if !*scan.matches.entry(pid).or_insert_with(|| scan.identity.matches(pid)) { return 1; }
        let mut caption = [0u16; 512];
        let length = unsafe { GetWindowTextW(hwnd, caption.as_mut_ptr(), caption.len() as i32) }.max(0) as usize;
        scan.windows.push(Surface { hwnd: hwnd as isize, pid, caption: caption[..length].to_vec() });
        1
    }
    let mut scan = Scan { identity, matches: HashMap::new(), windows: Vec::new() };
    unsafe { EnumWindows(Some(visit), &mut scan as *mut Scan<'_> as LPARAM); }
    scan.windows
}

fn only<'a>(mut items: impl Iterator<Item = &'a Surface>) -> Option<&'a Surface> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

fn candidate<'a>(before: &[Surface], after: &'a [Surface], foreground: isize, settled: bool, late: bool, new_window_only: bool) -> Option<&'a Surface> {
    let fresh = || after.iter().filter(|current| !before.iter().any(|previous| current.hwnd == previous.hwnd && current.pid == previous.pid));
    if new_window_only {
        // A foreground browser window may be a tab the user opened in parallel.
        // Never attach the site or change its frame when two new roots compete.
        return only(fresh());
    }
    let changed = |current: &&Surface| !before.contains(current);
    if let Some(focused) = after.iter().filter(changed).find(|window| window.hwnd == foreground) {
        return Some(focused);
    }
    if let Some(fresh) = only(fresh()) { return Some(fresh); }
    if let Some(changed) = only(after.iter().filter(changed)) { return Some(changed); }
    // One existing window is safe after the browser had a moment to create another one.
    if settled {
        if let [window] = after { return Some(window); }
    }
    // Nothing changed anywhere: the page opened in the window the browser used last, the top one.
    if late { return after.first(); }
    None
}

fn lower_aster(app: &AppHandle) -> HWND {
    let Some(main) = app.get_webview_window("main") else { return std::ptr::null_mut(); };
    let _ = main.set_always_on_top(false);
    let Some(hwnd) = main.hwnd().ok().map(|hwnd| hwnd.0) else { return std::ptr::null_mut(); };
    unsafe { SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER); }
    hwnd
}

fn handoff(app: &AppHandle, ticket: u64, identity: &Identity, before: &[Surface], id: Option<String>, new_window_only: bool) -> bool {
    if !app_return::current_ticket(ticket) { return false; }
    let main = lower_aster(app);
    let started = Instant::now();
    while started.elapsed() < HANDOFF_LIMIT && app_return::current_ticket(ticket) {
        let foreground = unsafe { GetForegroundWindow() };
        let root = unsafe { GetAncestor(foreground, GA_ROOTOWNER) };
        let ours = window_owner(foreground) == std::process::id();
        // A later deliberate switch to another app ends this request without stealing its focus.
        if !foreground.is_null() && !ours && !identity.matches(window_owner(root)) { return false; }
        let windows = surfaces(identity);
        if let Some(window) = candidate(before, &windows, root as isize, started.elapsed() >= STARTUP_GRACE, started.elapsed() >= LAST_RESORT, new_window_only) {
            let target = window.hwnd as HWND;
            if root != target && ours {
                unsafe { AllowSetForegroundWindow(window.pid); }
                focus_window(target);
            }
            // Edge can forward --app to another instance. It still gets navigation,
            // but only the process we started may have its window restyled.
            let site_process = identity.started.filter(|_| new_window_only);
            // Andrea, 16 Dec: a web page opened as an app always comes up maximized. In Gaming Mode
            // its window is made borderless full screen instead, so it is left to that.
            if new_window_only && !crate::gaming_mode::active() && unsafe { IsZoomed(target) } == 0 {
                unsafe { ShowWindow(target, SW_MAXIMIZE); }
            }
            if app_return::bind_browser(app, ticket, target, window.pid, id.clone(), site_process) {
                let topmost = unsafe { GetWindowLongPtrW(target, GWL_EXSTYLE) } & WS_EX_TOPMOST as isize != 0;
                if !main.is_null() && !topmost {
                    unsafe { SetWindowPos(main, target, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER); }
                }
                return true;
            }
        }
        std::thread::sleep(POLL);
    }
    false
}

fn open_with(
    app: &AppHandle,
    executable: Option<String>,
    dispatch: impl FnOnce(isize) -> Result<Option<(u32, u64)>, String>,
    id: Option<String>,
    new_window_only: bool,
) -> Result<bool, String> {
    let origin = unsafe { GetForegroundWindow() };
    if window_owner(origin) != std::process::id() {
        dispatch(0)?;
        return Ok(false);
    }
    let ticket = app_return::reserve_native();
    let mut identity = Identity { executable: executable.map(|exe| explorer_path_key(Path::new(&exe))), started: None };
    let before = surfaces(&identity);
    if let Some(front_browser) = before.first() {
        unsafe { AllowSetForegroundWindow(front_browser.pid); }
    }
    // Synchronous commands (the EA library, an install that opens a store page) still reach this on
    // the thread that owns Aster's window. There, ShellExecute must not get that window as its
    // owner while this thread waits for it, and the eight-second handoff must not hold the message
    // loop: both are the cross-thread hang Windows reported on 2 December.
    let on_window_thread = unsafe { GetWindowThreadProcessId(origin, std::ptr::null_mut()) == GetCurrentThreadId() };
    identity.started = dispatch(if on_window_thread { 0 } else { origin as isize })?;
    if new_window_only || on_window_thread {
        let app = app.clone();
        std::thread::spawn(move || {
            if handoff(&app, ticket, &identity, &before, id, new_window_only) && crate::guide::presented() {
                let _ = tauri::async_runtime::spawn(crate::guide::guide_restore(app, Some(false)));
            }
        });
        return Ok(false);
    }
    Ok(handoff(app, ticket, &identity, &before, id, false))
}

pub(super) fn open(app: &AppHandle, uri: &str, scheme: &str, id: Option<String>) -> Result<bool, String> {
    if unsafe { window_owner(GetForegroundWindow()) } != std::process::id() {
        open_uri(uri)?;
        return Ok(false);
    }
    open_with(app, default_executable(scheme), |owner| open_uri_process(uri, owner, true), id, false)
}

pub(super) fn open_site_app(app: &AppHandle, executable: &Path, uri: &str, id: String) -> Result<(), String> {
    open_with(app, Some(executable.to_string_lossy().into_owned()), |_| {
        let mut command = std::process::Command::new(executable);
        if let Some(folder) = executable.parent() { command.current_dir(folder); }
        let pid = command.arg(format!("--app={uri}")).spawn()
            .map_err(|error| format!("Couldn't open the website in Edge: {error}"))?.id();
        Ok(crate::launch_curtain::live_process_creation(pid).map(|created| (pid, created)))
    }, Some(id), true).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observation(hwnd: isize, title: &str) -> Surface {
        Surface { hwnd, pid: 12, caption: title.encode_utf16().collect() }
    }

    #[test]
    fn reuses_the_window_that_opened_the_tab_without_requiring_a_new_process() {
        let before = [observation(10, "Old tab"), observation(11, "Other window")];
        let after = [observation(10, "New page"), observation(11, "Other window")];
        assert_eq!(candidate(&before, &after, 0, false, false, false).map(|window| window.hwnd), Some(10));
        assert!(candidate(&before, &before, 11, true, false, false).is_none());
        assert_eq!(candidate(&before, &after, 11, true, false, false).map(|window| window.hwnd), Some(10));
    }

    #[test]
    fn actual_new_window_wins_and_ambiguous_windows_are_left_alone() {
        let before = [observation(10, "First window"), observation(11, "Second window")];
        let after = [observation(10, "First window title changed"), observation(11, "Second window"), observation(12, "New browser")];
        assert_eq!(candidate(&before, &after, 0, false, false, false).map(|window| window.hwnd), Some(12));
        assert!(candidate(&before, &before, 0, true, false, false).is_none());
        assert!(candidate(&before, &before[..1], 0, false, false, false).is_none());
        assert_eq!(candidate(&before, &before[..1], 0, true, false, false).map(|window| window.hwnd), Some(10));
    }

    #[test]
    fn a_link_opened_again_brings_the_last_used_window_in_front() {
        let before = [observation(10, "RetroAchievements"), observation(11, "Other window")];
        assert!(candidate(&before, &before, 0, true, false, false).is_none());
        assert_eq!(candidate(&before, &before, 0, true, true, false).map(|window| window.hwnd), Some(10));
        assert!(candidate(&before, &before, 0, true, true, true).is_none());
    }

    #[test]
    fn a_website_app_cannot_adopt_an_existing_browser_window() {
        let before = [observation(10, "Old tab")];
        let after = [observation(10, "Changed tab"), observation(11, "New website app")];
        assert!(candidate(&before, &after[..1], 10, true, false, true).is_none());
        assert_eq!(candidate(&before, &after, 10, true, false, true).map(|window| window.hwnd), Some(11));
        let concurrent = [observation(11, "New website app"), observation(12, "Unrelated browser")];
        for front in [0, 10, 11, 12] {
            assert!(candidate(&before, &concurrent, front, true, true, true).is_none());
        }
    }
}

