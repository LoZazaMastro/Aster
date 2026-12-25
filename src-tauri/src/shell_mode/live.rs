use std::{
    ffi::OsString,
    io::{Read, Write},
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{atomic::{AtomicBool, Ordering}, mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, FILETIME, HWND, WAIT_OBJECT_0},
    System::{
        RemoteDesktop::ProcessIdToSessionId,
        RestartManager::{
            RmEndSession, RmExplorer, RmGetList, RmRegisterResources, RmShutdown, RmStartSession,
            CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RM_UNIQUE_PROCESS,
        },
        SystemInformation::GetSystemWindowsDirectoryW,
        Threading::{
            GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
            CREATE_NO_WINDOW, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        },
    },
    UI::WindowsAndMessaging::{FindWindowW, GetShellWindow, GetSystemMetrics, GetWindowThreadProcessId, PostMessageW, SM_SHUTTINGDOWN},
};
use crate::failure::{Code, Failure};

const SHELL_UNAVAILABLE: &str = "The current Windows shell is not Explorer";
const RECOVERY_UNAVAILABLE: &str = "Aster could not prepare desktop recovery";
const EXPLORER_DID_NOT_EXIT: &str = "Windows would not release the Explorer desktop";
const EXPLORER_RESTARTED: &str = "Windows restarted Explorer before Gaming Mode could start";
const DESKTOP_NOT_RESTORED: &str = "Aster could not restore the Windows desktop";
// How the wait for Explorer ended. Only an Explorer that held on gets the Restart Manager fallback.
const HELD: Failure = Failure::fixed(Code::ShellExplorerHeld, EXPLORER_DID_NOT_EXIT);
const RESTARTED: Failure = Failure::fixed(Code::ShellExplorerRestarted, EXPLORER_RESTARTED);

static RECOVERY: Mutex<Option<Child>> = Mutex::new(None);
static LIVE_SHELL: AtomicBool = AtomicBool::new(false);

pub fn uses_live_shell() -> bool {
    LIVE_SHELL.load(Ordering::Acquire)
}

pub(super) fn explorer_path() -> Result<PathBuf, String> {
    let mut buffer = vec![0u16; 32_768];
    let count = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if count == 0 || count >= buffer.len() {
        return Err("The Windows folder is unavailable".into());
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..count])).join("explorer.exe"))
}

struct Explorer {
    window: HWND,
    handle: OwnedHandle,
    identity: RM_UNIQUE_PROCESS,
    session: u32,
}

fn window_pid(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    pid
}

fn process_session(pid: u32) -> Option<u32> {
    let mut session = 0;
    (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session)
}

impl Explorer {
    fn current() -> Result<Self, String> {
        let window = unsafe { GetShellWindow() };
        if window.is_null() { return Err(SHELL_UNAVAILABLE.into()); }
        let pid = window_pid(window);
        let session = process_session(pid).filter(|session| process_session(std::process::id()) == Some(*session))
            .ok_or(SHELL_UNAVAILABLE)?;
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) };
        if handle.is_null() { return Err(SHELL_UNAVAILABLE.into()); }
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut path = vec![0u16; 32_768];
        let mut count = path.len() as u32;
        if unsafe { QueryFullProcessImageNameW(handle.as_raw_handle(), 0, path.as_mut_ptr(), &mut count) } == 0 {
            return Err(SHELL_UNAVAILABLE.into());
        }
        let path = OsString::from_wide(&path[..count as usize]);
        if !path.eq_ignore_ascii_case(explorer_path()?.as_os_str()) {
            return Err(SHELL_UNAVAILABLE.into());
        }
        let (mut created, mut exit, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        if unsafe { GetProcessTimes(handle.as_raw_handle(), &mut created, &mut exit, &mut kernel, &mut user) } == 0 {
            return Err(SHELL_UNAVAILABLE.into());
        }
        let identity = RM_UNIQUE_PROCESS { dwProcessId: pid, ProcessStartTime: created };
        let explorer = Self { window, handle, identity, session };
        if !explorer.is_current() { return Err(SHELL_UNAVAILABLE.into()); }
        Ok(explorer)
    }

    fn is_current(&self) -> bool {
        (unsafe { GetShellWindow() == self.window }) && window_pid(self.window) == self.identity.dwProcessId && !self.exited()
    }

    fn exited(&self) -> bool {
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    }
}

pub(super) fn desktop_identity() -> Option<(u32, u64)> {
    let identity = Explorer::current().ok()?.identity;
    let born = identity.ProcessStartTime;
    Some((identity.dwProcessId, (u64::from(born.dwHighDateTime) << 32) | u64::from(born.dwLowDateTime)))
}

struct RestartSession(u32);

impl RestartSession {
    fn for_explorer(explorer: &Explorer) -> Result<Self, String> {
        let mut session = 0;
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        let status = unsafe { RmStartSession(&mut session, 0, key.as_mut_ptr()) };
        if status != ERROR_SUCCESS {
            crate::log::warn(&format!("mode: RmStartSession failed ({status})"));
            return Err(EXPLORER_DID_NOT_EXIT.into());
        }
        let session = Self(session);
        // Register an exact process identity, without filenames or service names that could
        // include unrelated applications. Check what Restart Manager will actually close.
        let status = unsafe {
            RmRegisterResources(session.0, 0, std::ptr::null(), 1, &explorer.identity, 0, std::ptr::null())
        };
        if status != ERROR_SUCCESS {
            crate::log::warn(&format!("mode: RmRegisterResources failed ({status})"));
            return Err(EXPLORER_DID_NOT_EXIT.into());
        }
        let (mut listed, mut count, mut reboot) = (0, 1, 0);
        let mut affected = RM_PROCESS_INFO::default();
        let status = unsafe { RmGetList(session.0, &mut listed, &mut count, &mut affected, &mut reboot) };
        if status != ERROR_SUCCESS || !only_explorer(listed, count, reboot, &affected, explorer.identity, explorer.session) {
            crate::log::warn(&format!("mode: refused Restart Manager target (status {status}, affected {listed}, reboot {reboot})"));
            return Err(EXPLORER_DID_NOT_EXIT.into());
        }
        Ok(session)
    }

    fn shutdown(&self) -> u32 {
        // Ask Explorer to exit gracefully. A busy shell may refuse; never force it closed.
        unsafe { RmShutdown(self.0, 0, None) }
    }

    fn explorer_status(&self, explorer: &Explorer) -> Option<u32> {
        let (mut listed, mut count, mut reboot) = (0, 1, 0);
        let mut affected = RM_PROCESS_INFO::default();
        let result = unsafe { RmGetList(self.0, &mut listed, &mut count, &mut affected, &mut reboot) };
        (result == ERROR_SUCCESS && only_explorer(listed, count, reboot, &affected, explorer.identity, explorer.session))
            .then_some(affected.AppStatus)
    }
}

impl Drop for RestartSession {
    fn drop(&mut self) { unsafe { RmEndSession(self.0) }; }
}

/// The message Windows' own «Exit Explorer» (Ctrl+Shift+right-click on the taskbar) sends to the taskbar:
/// Explorer ends itself cleanly, at once. Sent only to the taskbar of the Explorer being replaced.
const WM_EXIT_EXPLORER: u32 = 0x05B4;

fn ask_explorer_to_exit(explorer: &Explorer) -> bool {
    let class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
    let tray = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    if tray.is_null() || window_pid(tray) != explorer.identity.dwProcessId { return false; }
    unsafe { PostMessageW(tray, WM_EXIT_EXPLORER, 0, 0) != 0 }
}

fn only_explorer(listed: u32, count: u32, reboot: u32, app: &RM_PROCESS_INFO, identity: RM_UNIQUE_PROCESS, session: u32) -> bool {
    listed == 1 && count == 1 && reboot == 0 && app.ApplicationType == RmExplorer && app.TSSessionId == session
        && app.Process.dwProcessId == identity.dwProcessId
        && app.Process.ProcessStartTime.dwLowDateTime == identity.ProcessStartTime.dwLowDateTime
        && app.Process.ProcessStartTime.dwHighDateTime == identity.ProcessStartTime.dwHighDateTime
}

fn arm_recovery() -> Result<(), String> {
    // The sign-in launcher already brings up a desktop or restarts Aster on exit.
    if super::launched_as_shell() { return Ok(()); }
    let mut recovery = RECOVERY.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(child) = recovery.as_mut() {
        if child.try_wait().is_ok_and(|status| status.is_none()) { return Ok(()); }
        recovery.take();
    }
    let exe = std::env::current_exe().map_err(|_| RECOVERY_UNAVAILABLE)?;
    let mut child = Command::new(exe).arg("--recover-desktop-on-exit").creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().map_err(|_| RECOVERY_UNAVAILABLE)?;
    let mut stdout = child.stdout.take().ok_or(RECOVERY_UNAVAILABLE)?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut ready = [0];
        let _ = sender.send(stdout.read_exact(&mut ready).is_ok() && ready == *b"R");
    });
    if receiver.recv_timeout(Duration::from_secs(3)) != Ok(true)
        || !child.stdin.as_mut().is_some_and(|stdin| stdin.write_all(b"A").is_ok())
    {
        drop(child.stdin.take());
        return Err(RECOVERY_UNAVAILABLE.into());
    }
    *recovery = Some(child);
    Ok(())
}

pub fn release_desktop_recovery() {
    if !super::desktop_open() { return; }
    LIVE_SHELL.store(false, Ordering::Release);
    let mut recovery = RECOVERY.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(mut child) = recovery.take() {
        if let Some(mut stdin) = child.stdin.take() { let _ = stdin.write_all(b"D"); }
        // Reap the helper after sending its exit command without blocking the mode switch.
        thread::spawn(move || { let _ = child.wait(); });
    }
}

/// Aster is restarting after an update and the next copy takes this desktop over: the recovery helper must not
/// open Explorer in between (release_desktop_recovery only disarms it once Explorer is back).
pub fn hand_over_desktop() {
    let mut recovery = RECOVERY.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(mut child) = recovery.take() {
        if let Some(mut stdin) = child.stdin.take() { let _ = stdin.write_all(b"D"); }
        thread::spawn(move || { let _ = child.wait(); });
    }
}

fn recovery_requested(mut input: impl Read, mut output: impl Write) -> bool {
    if output.write_all(b"R").and_then(|_| output.flush()).is_err() { return false; }
    let mut command = [0];
    if input.read_exact(&mut command).is_err() || command != *b"A" { return false; }
    input.read_exact(&mut command).is_err()
}

pub fn recover_desktop_on_exit() {
    if !recovery_requested(std::io::stdin().lock(), std::io::stdout().lock()) { return; }
    // The parent may have exited just after asking Explorer to depart. Allow for a late shell
    // exit, and do not start a new desktop while Windows is ending this sign-in session.
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        if unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0 { return; }
        if !super::desktop_open() {
            crate::native_cursor::restore_system_pointer();
            if super::open_desktop().is_ok() {
                crate::console_logon::lock_if_marker_present();
                return;
            }
        }
        if Instant::now() >= deadline { return; }
        thread::sleep(Duration::from_millis(150));
    }
}

/// How long Explorer has to take its desktop away after being asked to leave.
const RELEASE: Duration = Duration::from_secs(5);
/// The desktop must stay away this long, so a shell that Windows restarts at once is noticed.
const SETTLE: Duration = Duration::from_millis(850);
/// With the desktop gone, Explorer's process may take many more seconds to end. Past this, the
/// desktop is Aster's anyway: the guard and Gaming Mode's own watch cover a shell that returns.
const LINGER: Duration = Duration::from_secs(4);

/// Whether Explorer has released the desktop: its shell window has stayed away long enough.
fn released(shell_gone_for: Option<Duration>, process_exited: bool) -> bool {
    shell_gone_for.is_some_and(|gone| gone >= if process_exited { SETTLE } else { LINGER })
}

fn wait_for_departure(explorer: &Explorer) -> Result<(), Failure> {
    // Andrea, 11 Dec: Desktop → Gaming Mode failed after 5 s with Explorer already leaving. The wait
    // demanded that the process had ended within those 5 s; when it ended late, or lingered after its
    // desktop was gone, Aster gave up and reopened the desktop it had just asked to close.
    let started = Instant::now();
    let mut gone: Option<Instant> = None;
    loop {
        let current = unsafe { GetShellWindow() };
        if current.is_null() {
            let since = *gone.get_or_insert_with(Instant::now);
            let exited = explorer.exited();
            if released(Some(since.elapsed()), exited) {
                crate::log::info(&format!("mode: Explorer's desktop left after {} ms (process ended: {exited})",
                    since.duration_since(started).as_millis()));
                return Ok(());
            }
        } else {
            if current != explorer.window || !explorer.is_current() { return Err(RESTARTED); }
            gone = None;
            if started.elapsed() >= RELEASE { return Err(HELD); }
        }
        thread::sleep(Duration::from_millis(75));
    }
}

/// What to do once an Explorer that outlived an abandoned handoff has ended.
fn reopen_after_late_exit(desktop_open: bool, gaming_active: bool, shutting_down: bool) -> bool {
    !desktop_open && !gaming_active && !shutting_down
}

/// The handoff gave up while Explorer was still closing. If it ends afterwards, nobody owns the
/// desktop: the guard has been released and Aster is in Desktop Mode. Reopen it then.
fn reopen_desktop_after_late_exit(explorer: OwnedHandle) {
    thread::spawn(move || {
        if unsafe { WaitForSingleObject(explorer.as_raw_handle(), 60_000) } != WAIT_OBJECT_0 { return; }
        // Windows may start its own replacement shell: give it a moment first.
        thread::sleep(Duration::from_millis(1500));
        let shutting_down = unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0;
        if !reopen_after_late_exit(super::desktop_open(), crate::gaming_mode::active(), shutting_down) { return; }
        crate::log::warn("mode: Explorer left after the handoff was abandoned; reopening the desktop");
        if let Err(error) = super::open_desktop() {
            crate::log::warn(&format!("mode: the desktop did not reopen: {error}"));
        }
    });
}

/// The Explorer that left its desktop for Gaming Mode while its process stayed alive.
static LINGERING: Mutex<Option<(u32, FILETIME)>> = Mutex::new(None);

fn start_time(handle: &OwnedHandle) -> Option<FILETIME> {
    let (mut created, mut exit, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    (unsafe { GetProcessTimes(handle.as_raw_handle(), &mut created, &mut exit, &mut kernel, &mut user) } != 0).then_some(created)
}

/// Whether a window of Explorer's is the user's own: an open folder, a file copy, a dialog.
fn user_window_class(class: &str) -> bool {
    matches!(class, "CabinetWClass" | "ExploreWClass" | "OperationStatusWindow" | "#32770")
}

/// Whether the process still shows a window of the user's: an open folder, a file copy, a dialog.
/// Andrea, 14 Dec: back to Desktop Mode the old Explorer was «still open with windows», was left alive, and
/// the new one hung next to it again. Any visible window counted, also the ones Explorer keeps for itself
/// with no desktop. Only the user's count now; every class seen goes to the log.
fn shows_windows(pid: u32) -> bool {
    use windows_sys::Win32::{Foundation::LPARAM, Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
        UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, IsWindowVisible}};
    unsafe extern "system" fn each(window: HWND, data: LPARAM) -> i32 {
        let found = &mut *(data as *mut (u32, Vec<String>));
        if window_pid(window) != found.0 || IsWindowVisible(window) == 0 { return 1; }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(), 4) >= 0 && cloaked != 0 { return 1; }
        let mut name = [0u16; 96];
        let length = GetClassNameW(window, name.as_mut_ptr(), name.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&name[..length]);
        if !found.1.contains(&class) { found.1.push(class); }
        1
    }
    let mut found = (pid, Vec::<String>::new());
    unsafe { EnumWindows(Some(each), (&mut found as *mut (u32, Vec<String>)) as LPARAM) };
    if !found.1.is_empty() {
        crate::log::info(&format!("mode: the Explorer that left for Gaming Mode (pid {pid}) shows: {}", found.1.join(", ")));
    }
    found.1.iter().any(|class| user_window_class(class))
}

/// Andrea, 11 Dec (E78): back to Desktop Mode, the new Explorer hung for 26 s and Windows killed it, then
/// the one Windows started hung too. The Explorer asked to leave at 11:42 was still alive, desktop gone,
/// next to them. Before a new desktop starts, that old process ends — given a moment to do it by itself,
/// and only if it shows nothing of the user's (no folder window, no copy in progress).
pub(super) fn settle_lingering_explorer(should_stop: impl Fn() -> bool) {
    if should_stop() { return; }
    use windows_sys::Win32::System::Threading::{TerminateProcess, PROCESS_TERMINATE};
    let Some((pid, created)) = LINGERING.lock().unwrap_or_else(|error| error.into_inner()).take() else { return };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid) };
    if handle.is_null() { return; }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    // The pid may belong to another process by now.
    if start_time(&handle).is_none_or(|time| time.dwLowDateTime != created.dwLowDateTime || time.dwHighDateTime != created.dwHighDateTime) { return; }
    if unsafe { WaitForSingleObject(handle.as_raw_handle(), 3000) } == WAIT_OBJECT_0 {
        crate::log::info("mode: the Explorer that left for Gaming Mode has ended");
        return;
    }
    if shows_windows(pid) {
        crate::log::warn(&format!("mode: the Explorer that left for Gaming Mode (pid {pid}) is still open with windows; left as it is"));
        return;
    }
    if should_stop() { return; }
    let ended = unsafe { TerminateProcess(handle.as_raw_handle(), 0) } != 0;
    crate::log::warn(&format!("mode: the Explorer that left for Gaming Mode (pid {pid}) was still running without a desktop; ended: {ended}"));
    if ended { unsafe { WaitForSingleObject(handle.as_raw_handle(), 2000) }; }
}

/// The new desktop is usable once its taskbar answers. Logs how long that took and, if it doesn't, which
/// windows are hung, so the next report says what held it.
pub(super) fn wait_for_taskbar(should_stop: impl Fn() -> bool) -> bool {
    use windows_sys::Win32::{Foundation::LPARAM, UI::WindowsAndMessaging::{EnumWindows, IsHungAppWindow, IsWindowVisible,
        SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_NULL}};
    let class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
    let started = Instant::now();
    let deadline = started + Duration::from_secs(10);
    loop {
        if should_stop() { return false; }
        let tray = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
        if !tray.is_null() && unsafe { SendMessageTimeoutW(tray, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 400, std::ptr::null_mut()) } != 0 {
            crate::log::info(&format!("mode: the taskbar answered {} ms after the desktop opened", started.elapsed().as_millis()));
            return true;
        }
        if Instant::now() >= deadline { break; }
        thread::sleep(Duration::from_millis(150));
    }
    unsafe extern "system" fn each(window: HWND, data: LPARAM) -> i32 {
        let hung = &mut *(data as *mut Vec<u32>);
        if IsWindowVisible(window) != 0 && IsHungAppWindow(window) != 0 {
            let pid = window_pid(window);
            if !hung.contains(&pid) { hung.push(pid); }
        }
        1
    }
    let mut hung: Vec<u32> = Vec::new();
    unsafe { EnumWindows(Some(each), (&mut hung as *mut Vec<u32>) as LPARAM) };
    let names: Vec<String> = hung.iter().map(|pid| format!("{} ({pid})",
        crate::launcher::exe_of(*pid).as_deref().map(crate::launcher::file_name).unwrap_or_default())).collect();
    crate::log::warn(&format!("mode: the taskbar did not answer within 10 s; hung windows: {}", if names.is_empty() { "none".into() } else { names.join(", ") }));
    false
}

/// Release only our temporary package shell. Keep recovery armed and never
/// fall back to Restart Manager, process termination or reopening the desktop.
pub(crate) fn retire_game_desktop(process_exit: Option<Instant>) {
    let Some(expected) = super::native::verified_desktop() else { return };
    let Ok(explorer) = Explorer::current() else { return };
    let pid = explorer.identity.dwProcessId;
    if pid != expected.0 || desktop_identity() != Some(expected)
        || unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0
        || shows_windows(pid) || !explorer.is_current() { return; }
    if !ask_explorer_to_exit(&explorer) { return; }
    if let Some(exited) = process_exit {
        crate::log::info(&format!("shell: temporary Explorer exit requested, process_exit_to_request_ms={}", exited.elapsed().as_millis()));
    }
    match wait_for_departure(&explorer) {
        Ok(()) => {
            super::native::clear_desktop_request();
            super::forget_game_desktop();
            crate::log::info("shell: temporary package desktop released, staying in Gaming Mode");
        }
        Err(reason) => crate::log::warn(&format!("shell: temporary package desktop still busy ({reason})")),
    }
}

/// Gives Aster this session's desktop without changing the configured shell for the next sign-in.
pub fn take_over_desktop() -> Result<(), String> {
    if !super::desktop_open() {
        // No Explorer desktop and no owner on record: Explorer left by itself, or finished leaving
        // after an earlier handoff had already given up. Without this, Gaming Mode would fail with
        // "shell is not Explorer" forever and quitting Aster would leave an empty screen. Aster
        // takes the session with the guard armed, so Desktop Mode or Aster's end reopen Explorer.
        if !(uses_live_shell() || super::launched_as_shell()) {
            arm_recovery()?;
            if super::desktop_open() {
                release_desktop_recovery();
                return Err(EXPLORER_RESTARTED.into());
            }
            LIVE_SHELL.store(true, Ordering::Release);
            crate::log::info("mode: no Explorer desktop in this session; Aster owns it");
        }
        return Ok(());
    }
    let explorer = Explorer::current()?;
    let shutdown = RestartSession::for_explorer(&explorer)?;
    arm_recovery()?;
    if !explorer.is_current() {
        release_desktop_recovery();
        return Err(SHELL_UNAVAILABLE.into());
    }
    // Andrea, 10 Dec: from Desktop Mode the polite Restart Manager request kept Windows busy for 30 s and then
    // Explorer refused it. First ask Explorer to exit the way Windows' own «Exit Explorer» does; only if it is
    // still there, fall back to Restart Manager. Neither one forces Explorer closed.
    let started = Instant::now();
    let mut departed = if ask_explorer_to_exit(&explorer) {
        let result = wait_for_departure(&explorer);
        crate::log::info(&format!("mode: Exit Explorer request after {} ms: {}", started.elapsed().as_millis(),
            result.as_ref().err().map_or("left", Failure::message)));
        result
    } else {
        Err(HELD)
    };
    if departed.as_ref().is_err_and(|error| error.is(Code::ShellExplorerHeld)) && explorer.is_current() {
        let status = shutdown.shutdown();
        if status != ERROR_SUCCESS {
            let app_status = shutdown.explorer_status(&explorer);
            crate::log::warn(&format!("mode: RmShutdown returned {status} after {} ms; Explorer AppStatus {app_status:#x?}; checking the actual desktop", started.elapsed().as_millis()));
        }
        departed = wait_for_departure(&explorer);
    }
    drop(shutdown);
    match departed {
        Ok(()) => {
            super::native::clear_desktop_request();
            if !explorer.exited() {
                *LINGERING.lock().unwrap_or_else(|error| error.into_inner()) = Some((explorer.identity.dwProcessId, explorer.identity.ProcessStartTime));
            }
            LIVE_SHELL.store(true, Ordering::Release);
            crate::log::info("mode: Explorer desktop stopped; Aster owns this session");
            Ok(())
        }
        Err(error) => {
            if let Err(restore) = super::open_desktop() {
                crate::failure::warn(Code::ShellDesktopNotRestored, &format!("mode: Explorer recovery after {error} failed: {restore}"));
                return Err(DESKTOP_NOT_RESTORED.into());
            }
            release_desktop_recovery();
            // Explorer was asked to leave and may still do so after the wait above ran out.
            if !explorer.exited() { reopen_desktop_after_late_exit(explorer.handle); }
            Err(error.into_message())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_manager_must_target_only_the_current_desktop_process() {
        let identity = RM_UNIQUE_PROCESS { dwProcessId: 123, ProcessStartTime: FILETIME { dwLowDateTime: 41, dwHighDateTime: 2 } };
        let mut app = RM_PROCESS_INFO { Process: identity, ApplicationType: RmExplorer, TSSessionId: 1, ..Default::default() };
        assert!(only_explorer(1, 1, 0, &app, identity, 1));
        assert!(!only_explorer(2, 1, 0, &app, identity, 1));
        assert!(!only_explorer(1, 1, 1, &app, identity, 1));
        assert!(!only_explorer(1, 1, 0, &app, identity, 2));
        app.Process.ProcessStartTime.dwLowDateTime += 1;
        assert!(!only_explorer(1, 1, 0, &app, identity, 1));
        app.Process = identity;
        app.ApplicationType = 1;
        assert!(!only_explorer(1, 1, 0, &app, identity, 1));
    }

    #[test]
    fn the_desktop_is_released_once_the_shell_window_stays_away() {
        // The shell window is still there, or has only just gone.
        assert!(!released(None, true));
        assert!(!released(Some(Duration::from_millis(800)), true));
        assert!(released(Some(SETTLE), true));
        // Explorer's process lingers after its desktop is gone: wait longer, then go ahead.
        assert!(!released(Some(Duration::from_secs(3)), false));
        assert!(released(Some(LINGER), false));
    }

    #[test]
    fn a_late_explorer_exit_reopens_the_desktop_only_when_nobody_owns_it() {
        assert!(reopen_after_late_exit(false, false, false));
        // Explorer (or its replacement) is back, Aster took the session meanwhile, or Windows is ending it.
        assert!(!reopen_after_late_exit(true, false, false));
        assert!(!reopen_after_late_exit(false, true, false));
        assert!(!reopen_after_late_exit(false, false, true));
    }

    #[test]
    fn desktop_recovery_requires_an_armed_parent_to_lose_its_pipe() {
        for (input, expected) in [(b"".as_slice(), false), (b"D", false), (b"AD", false), (b"A", true)] {
            let mut output = Vec::new();
            assert_eq!(recovery_requested(input, &mut output), expected);
            assert_eq!(output, b"R");
        }
    }
}
