use std::{path::Path, sync::{Mutex, MutexGuard, TryLockError, atomic::{AtomicBool, Ordering}}};
#[cfg(windows)]
use std::{sync::Condvar, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter, Manager, Window};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static MODE_UI_READY: AtomicBool = AtomicBool::new(false);
static MODE_CHANGE: Mutex<()> = Mutex::new(());

// Package attempts run on workers. A second launch and an explicit desktop request
// join a shell startup in flight. UI-driven mode changes still reject double presses.
#[cfg(windows)]
static PACKAGE_OPEN: Mutex<()> = Mutex::new(());

#[cfg(windows)]
fn join_package<T>(gate: &Mutex<()>, current: impl FnOnce() -> bool, work: impl FnOnce() -> Result<T, String>) -> Result<Option<T>, String> {
    let _joining = gate.lock().unwrap_or_else(|e| e.into_inner());
    if !current() { return Ok(None); }
    work().map(Some)
}

// An activation can outlive its curtain. Keep a lease both on the dispatch path
// and in the COM worker until Windows has actually replied, even after cancellation.
#[cfg(windows)]
pub(crate) struct PackageLease;

#[cfg(windows)]
#[derive(Default)]
struct PackageUsers {
    requests: usize,
    processes: Vec<(u32, u64)>,
}

#[cfg(windows)]
static PACKAGE_USERS: Mutex<PackageUsers> = Mutex::new(PackageUsers { requests: 0, processes: Vec::new() });

#[cfg(windows)]
impl PackageUsers {
    fn idle(&mut self, alive: impl Fn(u32) -> Option<u64>) -> bool {
        if self.requests != 0 { return false; }
        self.processes.retain(|&(pid, born)| alive(pid) == Some(born));
        self.processes.is_empty()
    }
}

#[cfg(windows)]
impl PackageLease {
    pub(crate) fn begin() -> Self {
        // A new package either keeps the current desktop or starts after its release.
        let _joining = PACKAGE_OPEN.lock().unwrap_or_else(|e| e.into_inner());
        PACKAGE_USERS.lock().unwrap_or_else(|e| e.into_inner()).requests += 1;
        Self
    }

    pub(crate) fn activated(&self, pid: u32) {
        if !active() || !crate::shell_mode::game_desktop(true) { return; }
        let Some(born) = crate::launch_curtain::live_process_creation(pid) else { return };
        let mut users = PACKAGE_USERS.lock().unwrap_or_else(|e| e.into_inner());
        if users.processes.contains(&(pid, born)) { return; }
        users.processes.push((pid, born));
        drop(users);
        // A store game can outlive its curtain or die before the session tracker
        // ever sees it. Wake on its actual process handle, independently of polling.
        let _ = std::thread::Builder::new().name("Aster package exit".into()).spawn(move || {
            if !crate::launch_curtain::wait_for_game_exit(pid, born) { return; }
            let exited = Instant::now();
            let _joining = PACKAGE_OPEN.lock().unwrap_or_else(|e| e.into_inner());
            let _change = MODE_CHANGE.lock().unwrap_or_else(|e| e.into_inner());
            if !ACTIVE.load(Ordering::Acquire) || !crate::shell_mode::game_desktop(true) { return; }
            let mut users = PACKAGE_USERS.lock().unwrap_or_else(|e| e.into_inner());
            if !users.processes.contains(&(pid, born)) { return; }
            users.processes.retain(|&identity| identity != (pid, born));
            if !users.idle(crate::launch_curtain::live_process_creation) { return; }
            drop(users);
            crate::shell_mode::retire_game_desktop(Some(exited));
            if !crate::shell_mode::desktop_open() { session::uncover_taskbars(); }
        });
    }
}

#[cfg(windows)]
impl Drop for PackageLease {
    fn drop(&mut self) {
        PACKAGE_USERS.lock().unwrap_or_else(|e| e.into_inner()).requests -= 1;
    }
}

fn try_mode_change(lock: &Mutex<()>) -> Option<MutexGuard<'_, ()>> {
    match lock.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(error)) => Some(error.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

#[tauri::command]
pub fn gaming_mode_ui_ready() { MODE_UI_READY.store(true, Ordering::Release); }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModeRequest {
    Gaming,
    Desktop,
    // The shell recovery hotkey and quit must expose Explorer even with a stalled UI.
    ReleaseDesktop,
}

pub fn second_launch(app: &AppHandle, enabled: bool) {
    if MODE_UI_READY.load(Ordering::Acquire) {
        if active() != enabled { crate::launcher::to_front(app); }
        if app.emit_to("main", "aster:request-gaming-mode", enabled).is_ok() { return; }
    }
    switch_in_background(app, if enabled { ModeRequest::Gaming } else { ModeRequest::Desktop });
}

pub fn request_native_desktop(app: &AppHandle) { switch_in_background(app, ModeRequest::ReleaseDesktop); }

fn switch_in_background(app: &AppHandle, request: ModeRequest) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(error) = switch(&app, request) { crate::log::warn(&error); }
    });
}

pub fn active() -> bool {
    if !ACTIVE.load(Ordering::Acquire) { return false; }
    #[cfg(windows)]
    if crate::shell_mode::desktop_open() && !crate::shell_mode::game_desktop(false) { return false; }
    true
}

/// Whether a Sunshine-family host (Sunshine, Apollo, Vibepollo) is streaming this PC right now.
/// Apollo-style hosts add their virtual display only for a session; a host that launched Aster
/// itself is streaming it. Service starts and display changes can end such a session.
pub fn streaming_session() -> bool {
    #[cfg(windows)]
    {
        use std::{sync::Mutex, time::{Duration, Instant}};
        static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((at, streaming)) = *last {
            if at.elapsed() < Duration::from_secs(2) { return streaming; }
        }
        let (host, launched_by_host) = stream_host::running();
        let streaming = host && (launched_by_host || crate::display_modes::virtual_display_attached());
        if (*last).is_none_or(|(_, previous)| previous != streaming) {
            crate::log::info(if streaming { "stream session detected: pausing service and display changes" } else { "stream session not detected" });
        }
        *last = Some((Instant::now(), streaming));
        streaming
    }
    #[cfg(not(windows))]
    { false }
}

/// Whether a Sunshine-family host process runs, streaming or not.
#[cfg(windows)]
pub fn stream_host_running() -> bool {
    stream_host::running().0
}

#[cfg(windows)]
mod stream_host {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };

    const HOSTS: [&str; 4] = ["sunshine.exe", "apollo.exe", "vibepollo.exe", "vibeshine.exe"];

    fn host(name: &[u16]) -> bool {
        let end = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
        let name = String::from_utf16_lossy(&name[..end]).to_ascii_lowercase();
        HOSTS.contains(&name.as_str())
    }

    /// (a host process is running, Aster's parent process is that host)
    pub(super) fn running() -> (bool, bool) {
        let own = std::process::id();
        let mut hosts = Vec::new();
        let mut parent = None;
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() { return (false, false); }
            let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(snapshot, &mut entry) != 0;
            while more {
                if host(&entry.szExeFile) { hosts.push(entry.th32ProcessID); }
                if entry.th32ProcessID == own { parent = Some(entry.th32ParentProcessID); }
                more = Process32NextW(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
        }
        (!hosts.is_empty(), parent.is_some_and(|parent| hosts.contains(&parent)))
    }
}

pub fn requested(args: impl IntoIterator<Item = String>) -> Option<bool> {
    args.into_iter().filter_map(|arg| match arg.as_str() {
        "--gaming-mode" => Some(true),
        "--desktop-mode" => Some(false),
        _ => None,
    }).last()
}

fn preference(app: &AppHandle, name: &str) -> bool {
    app.try_state::<crate::store::AppState>()
        .and_then(|state| state.user.lock().unwrap().settings.aster.as_ref()
            .and_then(|prefs| prefs.get(name)).and_then(serde_json::Value::as_bool))
        .unwrap_or_else(|| name == "gamingStreamServices")
}

fn first_mode(command_line: Option<bool>, from_shell: bool, recovery: bool) -> bool {
    !recovery && command_line.unwrap_or(from_shell)
}

pub fn startup_mode(data_dir: &Path) -> bool {
    let command_line = requested(std::env::args());
    let from_shell = crate::shell_mode::launched_as_shell();
    let mut recovery = false;
    crate::log::info(if from_shell { "mode startup Windows sign-in" } else if command_line.is_some() { "mode startup override" } else { "mode startup desktop launch" });
    #[cfg(windows)]
    if first_mode(command_line, from_shell, false) {
        let fallback = data_dir.join("force-desktop.flag").is_file();
        // Esc or Shift held at startup requests the Windows desktop.
        let held = |key: i32| unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(key) } < 0;
        let (escape, shift) = (held(0x1B), held(0x10));
        if fallback || escape || shift {
            recovery = true;
            crate::log::info(if fallback { "mode startup recovery flag" } else if escape { "mode startup escape" } else { "mode startup shift" });
        }
    }
    #[cfg(not(windows))]
    let _ = (data_dir, &mut recovery);
    first_mode(command_line, from_shell, recovery)
}

pub fn start(app: &AppHandle, requested: bool) -> Result<(), String> {
    let window = main_window(app)?;
    #[cfg(windows)]
    window.on_window_event(|event| {
        use tauri::WindowEvent::{Destroyed, Focused, Moved, Resized};
        if matches!(event, Focused(_) | Resized(_) | Moved(_) | Destroyed) {
            MODE_WINDOW_CHANGE.notify();
        }
    });
    let fullscreen = ensure_fullscreen(&window);
    if let Err(error) = &fullscreen {
        crate::startup_trace::mark("gaming-mode-apply-failed");
        crate::log::warn(&format!("mode startup fullscreen failed: {error}"));
    }
    let enabled = requested && fullscreen.is_ok();
    #[cfg(windows)]
    if !enabled && crate::shell_mode::is_shell() {
        crate::shell_mode::open_desktop()?;
        crate::console_logon::lock_if_enabled(app);
    }
    window.show().map_err(|error| error.to_string())?;
    // At sign-in, Aster is already the shell. An explicit Gaming launch from an open
    // Explorer session uses the same monitored handoff as the in-app command.
    #[cfg(windows)]
    let handoff = enabled && crate::shell_mode::desktop_open();
    #[cfg(not(windows))]
    let handoff = false;
    apply(app, enabled && !handoff);
    if handoff { second_launch(app, true); }
    if fullscreen.is_ok() { crate::startup_trace::mark("gaming-mode-applied"); }
    crate::startup_trace::mark("window-shown");
    let _ = app.emit_to("main", "aster:startup-visible", ());
    Ok(())
}

fn main_window(app: &AppHandle) -> Result<Window, String> {
    app.get_window("main").ok_or_else(|| "Aster window unavailable".to_owned())
}

fn ensure_fullscreen(window: &Window) -> Result<(), String> {
    if !window.is_fullscreen().map_err(|error| error.to_string())? {
        window.set_fullscreen(true).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(windows)]
struct WindowChange {
    generation: Mutex<u64>,
    changed: Condvar,
}

#[cfg(windows)]
static MODE_WINDOW_CHANGE: WindowChange = WindowChange { generation: Mutex::new(0), changed: Condvar::new() };

#[cfg(windows)]
impl WindowChange {
    fn notify(&self) {
        let mut generation = self.generation.lock().unwrap_or_else(|error| error.into_inner());
        *generation = generation.wrapping_add(1);
        self.changed.notify_all();
    }

    fn wait<E>(&self, timeout: Duration, mut ready: impl FnMut() -> Result<bool, E>) -> Result<bool, E> {
        let deadline = Instant::now() + timeout;
        loop {
            let observed = *self.generation.lock().unwrap_or_else(|error| error.into_inner());
            // Tauri getters can dispatch to the thread delivering these events.
            if ready()? { return Ok(true); }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { return Ok(false); }
            let generation = self.generation.lock().unwrap_or_else(|error| error.into_inner());
            let _ = self.changed.wait_timeout_while(generation, remaining, |current| *current == observed)
                .unwrap_or_else(|error| error.into_inner());
        }
    }
}

#[cfg(windows)]
fn wait_for_window(ready: impl FnMut() -> tauri::Result<bool>, message: &str) -> Result<(), String> {
    if MODE_WINDOW_CHANGE.wait(Duration::from_millis(750), ready).map_err(|error| error.to_string())? {
        Ok(())
    } else {
        Err(message.to_owned())
    }
}

/// Changes only this session. The registered shell for the next sign-in is independent.
pub(crate) fn switch(app: &AppHandle, request: ModeRequest) -> Result<(), String> {
    let enabled = request == ModeRequest::Gaming;
    #[cfg(windows)]
    let joining = (!enabled).then(|| PACKAGE_OPEN.lock().unwrap_or_else(|e| e.into_inner()));
    let _change = try_mode_change(&MODE_CHANGE).ok_or("Aster is already switching modes")?;
    #[cfg(windows)]
    drop(joining);
    #[cfg(windows)]
    let was_gaming = ACTIVE.load(Ordering::Acquire);
    crate::log::info(if enabled { "mode request gaming" } else { "mode request desktop" });
    let window = main_window(app)?;
    let change = (|| {
        if enabled {
            let minimized = window.is_minimized().map_err(|error| error.to_string())?;
            let visible = window.is_visible().map_err(|error| error.to_string())?;
            let fullscreen = window.is_fullscreen().map_err(|error| error.to_string())?;
            let present = (|| {
                ensure_fullscreen(&window)?;
                window.unminimize().map_err(|error| error.to_string())?;
                window.show().map_err(|error| error.to_string())?;
                window.set_focus().map_err(|error| error.to_string())?;
                #[cfg(windows)]
                {
                    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
                    let hwnd = window.hwnd().map_err(|error| error.to_string())?.0;
                    wait_for_window(|| Ok(unsafe { GetForegroundWindow() } == hwnd && window.is_fullscreen()?),
                        "Aster could not take the foreground in fullscreen")?;
                    crate::shell_mode::take_over_desktop()?;
                    if crate::shell_mode::desktop_open() {
                        crate::shell_mode::release_desktop_recovery();
                        return Err("Windows restarted Explorer before Gaming Mode could start".into());
                    }
                }
                Ok::<_, String>(())
            })();
            if let Err(error) = present {
                #[cfg(windows)]
                let can_restore = crate::shell_mode::desktop_open();
                #[cfg(not(windows))]
                let can_restore = true;
                if can_restore {
                    if !fullscreen { let _ = window.set_fullscreen(false); }
                    if minimized { let _ = window.minimize(); }
                    if !visible { let _ = window.hide(); }
                }
                return Err(error);
            }
        } else {
            #[cfg(windows)]
            {
                crate::shell_mode::open_desktop()?;
                crate::shell_mode::release_desktop_recovery();
                // Explorer already owns the desktop even if the window operation fails.
                apply(app, false);
                if was_gaming {
                    crate::native_cursor::restore_system_pointer();
                    // Lock Windows while Aster still covers the screen so Explorer does not flash first.
                    crate::console_logon::lock_if_enabled(app);
                }
            }
            if request == ModeRequest::ReleaseDesktop {
                window.minimize().map_err(|error| error.to_string())?;
                #[cfg(windows)]
                wait_for_window(|| window.is_minimized(), "Aster could not return to the desktop")?;
            } else {
                // Switching mode keeps Aster on screen. Avoid a restore on an already
                // visible window so its current size and monitor stay unchanged.
                if window.is_minimized().map_err(|error| error.to_string())? {
                    window.unminimize().map_err(|error| error.to_string())?;
                }
                if !window.is_visible().map_err(|error| error.to_string())? {
                    window.show().map_err(|error| error.to_string())?;
                }
                window.set_focus().map_err(|error| error.to_string())?;
                #[cfg(windows)]
                wait_for_window(|| Ok(window.is_visible()? && !window.is_minimized()?),
                    "Aster could not stay visible in Desktop Mode")?;
            }
        }
        Ok::<_, String>(())
    })();
    if let Err(error) = change {
        crate::log::warn(&format!("mode switch failed: {error}"));
        return Err(error);
    }
    if enabled || !cfg!(windows) { apply(app, enabled); }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn open_package_desktop(ticket: Option<crate::launcher::PackageRequest>) -> Result<(), String> {
    join_package(&PACKAGE_OPEN, || ticket.is_none_or(crate::launcher::PackageRequest::current), || {
        let _change = try_mode_change(&MODE_CHANGE).ok_or("Aster is already switching modes")?;
        if let Some(ticket) = ticket.filter(|_| ACTIVE.load(Ordering::Acquire)) {
            let result = crate::shell_mode::open_game_desktop(ticket);
            if crate::shell_mode::game_desktop(true) { session::cover_taskbars(); }
            result
        } else { crate::shell_mode::open_desktop() }
    }).map(|_| ())
}

fn apply(app: &AppHandle, enabled: bool) {
    #[cfg(windows)]
    {
        session::uncover_taskbars();
        crate::shell_mode::forget_game_desktop();
        PACKAGE_USERS.lock().unwrap_or_else(|e| e.into_inner()).processes.clear();
    }
    crate::log::info(if enabled { "mode apply gaming" } else { "mode apply desktop" });
    let previous = ACTIVE.swap(enabled, Ordering::AcqRel);
    sync(app);
    // The screen of Gaming Mode as Windows' main display, for those who asked; the one before, on leaving.
    #[cfg(windows)]
    crate::display_modes::sync_main(app, false);
    if enabled != previous {
        let _ = app.emit("aster:gaming-mode", enabled);
        #[cfg(windows)]
        if enabled {
            crate::guide::start_windows_key(app.clone());
            start_selected_processes(app);
            detect_desktop_return(app.clone());
        } else {
            crate::guide::stop_windows_key();
        }
    }
}

#[cfg(windows)]
fn detect_desktop_return(app: AppHandle) {
    std::thread::spawn(move || {
        let mut next_retire = Instant::now();
        while ACTIVE.load(Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if !crate::shell_mode::desktop_open() { continue; }
            let Some(_joining) = try_mode_change(&PACKAGE_OPEN) else { continue };
            let Some(_change) = try_mode_change(&MODE_CHANGE) else { continue };
            if ACTIVE.load(Ordering::Acquire) && crate::shell_mode::desktop_open() {
                if crate::shell_mode::game_desktop(true) {
                    session::cover_taskbars();
                    if Instant::now() >= next_retire
                        && app.state::<crate::store::AppState>().running.try_lock().is_ok_and(|running| running.is_empty())
                        && PACKAGE_USERS.lock().unwrap_or_else(|e| e.into_inner()).idle(crate::launch_curtain::live_process_creation) {
                        crate::shell_mode::retire_game_desktop(None);
                        if !crate::shell_mode::desktop_open() { session::uncover_taskbars(); }
                        next_retire = Instant::now() + Duration::from_secs(5);
                    }
                    continue;
                }
                crate::log::info("shell: Windows desktop has returned during Gaming Mode");
                crate::shell_mode::release_desktop_recovery();
                apply(&app, false);
                crate::native_cursor::restore_system_pointer();
                crate::console_logon::lock_if_enabled(&app);
                return;
            }
        }
    });
}

pub fn sync(app: &AppHandle) {
    #[cfg(windows)]
    {
        let enabled = active();
        crate::game_resources::configure(app, enabled);
        // Starting, stopping or restarting host and controller services under a live stream can
        // drop the client or unplug its virtual controller. Leave them as they are until it ends.
        if streaming_session() { return; }
        crate::gaming_compatibility::sync(false, enabled && preference(app, "gamingStreamServices"));
    }
}

pub fn diagnostics(app: &AppHandle) -> serde_json::Value {
    use tauri_plugin_autostart::ManagerExt;
    let mut snapshot = serde_json::json!({
        "active": active(),
        "defaultAtStartup": preference(app, "gamingModeDefault"),
        "lockOnExit": preference(app, "gamingLockOnExit"),
        "registeredAtLogin": crate::shell_mode::shell_mode_status().ok(),
        "legacyAutostart": app.autolaunch().is_enabled().ok(),
        "startedAsShell": crate::shell_mode::launched_as_shell(),
        "requestedBorderless": cfg!(windows),
        "windowFullscreen": app.get_window("main").and_then(|window| window.is_fullscreen().ok()),
    });
    #[cfg(windows)]
    {
        snapshot["shell"] = session::diagnostics();
        snapshot["desktopOpen"] = crate::shell_mode::desktop_open().into();
        snapshot["liveShell"] = crate::shell_mode::uses_live_shell().into();
    }
    snapshot
}

pub fn restore() {
    ACTIVE.store(false, Ordering::Release);
    #[cfg(windows)]
    {
        crate::guide::stop_windows_key();
        crate::game_resources::stop();
        session::uncover_taskbars();
        session::restore_all();
        if !streaming_session() { crate::gaming_compatibility::sync(false, false); }
    }
}

/// Andrea, 21 Dec: «Le finestre non devono esistere quando c'è Aster … non solo nella gaming mode, ma anche
/// nella desktop mode». Whatever Aster opens fills the screen without a frame in both modes.
#[cfg(windows)]
pub fn borderless(_app: &AppHandle, window: isize, pid: u32) -> bool {
    session::borderless(window, pid, false)
}

/// The same fit for a window Aster already knows (window_maximizer.rs follows it), the moment it appears or
/// changes: it need not be in front yet, and it is never activated.
#[cfg(windows)]
pub(crate) fn fit_now(window: isize, pid: u32, game: bool) -> bool {
    session::fit_now(window, pid, game)
}

/// After a display change, refit windows already recognized by the game and app launch paths.
#[cfg(windows)]
pub(crate) fn refit_windows() {
    // Games can be borderless in Desktop Mode too. The session decides per window.
    let fitted = session::refit();
    emulator_screen::refresh();
    if fitted > 0 { crate::log::info(&format!("display changed: {fitted} window(s) fitted again to their screen")); }
}

/// Surface policy shared by launch detection, borderless fitting and the guide.
/// The executable can prove identity, but it does not select a layout.
#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum GameFrame { Native, Hosted, Dialog, Ignore }

#[cfg(windows)]
pub(crate) fn game_frame(class: &str, style: u32, ex: u32) -> GameFrame {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if class.is_empty() || style & (WS_CHILD | WS_DISABLED) != 0
        || ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0
        // As gamescope's win_is_click_through: a layered window that lets clicks through is an overlay
        // (a splash, a launcher's clear cover), never the game.
        || ex & (WS_EX_LAYERED | WS_EX_TRANSPARENT) == (WS_EX_LAYERED | WS_EX_TRANSPARENT)
        || matches!(class, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW") {
        GameFrame::Ignore
    } else if class == "#32770" || ex & WS_EX_DLGMODALFRAME != 0 {
        GameFrame::Dialog
    } else if class == "ApplicationFrameWindow" {
        GameFrame::Hosted
    } else {
        GameFrame::Native
    }
}

/// Gamescope (65d97cb1, Batman: Arkham City GOTY) keeps a tool window as a candidate when it covers the
/// whole monitor: some games draw full screen in a window that has no taskbar entry. Only the tool-window
/// flag is forgiven; click-through, no-activate, child and disabled windows stay ignored.
#[cfg(windows)]
pub(crate) fn full_screen_tool_window(style: u32, ex: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    ex & WS_EX_TOOLWINDOW != 0 && ex & (WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) == 0
        && style & (WS_CHILD | WS_DISABLED) == 0
}

#[cfg(all(test, windows))]
#[test]
fn only_a_plain_tool_window_can_be_a_full_screen_game() {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    assert!(full_screen_tool_window(WS_POPUP | WS_VISIBLE, WS_EX_TOOLWINDOW));
    assert!(!full_screen_tool_window(WS_POPUP | WS_VISIBLE, 0));
    assert!(!full_screen_tool_window(WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE));
    assert!(!full_screen_tool_window(WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT));
    assert!(!full_screen_tool_window(WS_POPUP | WS_CHILD, WS_EX_TOOLWINDOW));
}

#[cfg(all(test, windows))]
#[test]
fn game_frame_policy_follows_window_capabilities() {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    for class in ["SDL_app", "UnrealWindow", "MAME", "RetroArch", "wxWindowNR", "UnknownRenderer"] {
        for style in [WS_VISIBLE | WS_OVERLAPPEDWINDOW, WS_POPUP | WS_VISIBLE] {
            assert_eq!(game_frame(class, style, 0), GameFrame::Native);
            assert_eq!(game_frame(class, style | WS_DISABLED, 0), GameFrame::Ignore);
            assert_eq!(game_frame(class, style | WS_CHILD, 0), GameFrame::Ignore);
            assert_eq!(game_frame(class, style, WS_EX_DLGMODALFRAME), GameFrame::Dialog);
            assert_eq!(game_frame(class, style, WS_EX_TOOLWINDOW), GameFrame::Ignore);
            assert_eq!(game_frame(class, style, WS_EX_LAYERED | WS_EX_TRANSPARENT), GameFrame::Ignore);
            assert_eq!(game_frame(class, style, WS_EX_LAYERED), GameFrame::Native);
        }
    }
    assert_eq!(game_frame("#32770", WS_CAPTION, 0), GameFrame::Dialog);
    assert_eq!(game_frame("ApplicationFrameWindow", WS_POPUP, WS_EX_TOPMOST), GameFrame::Hosted);
    assert_eq!(game_frame("ApplicationFrameWindow", WS_POPUP, WS_EX_NOACTIVATE), GameFrame::Ignore);
}

#[cfg(windows)]
pub(crate) fn game_borderless(window: isize, pid: u32) -> bool {
    // The player turned Aster's compositor off for this game (anti-cheat or compatibility): its window
    // is never restyled. A Store game is still asked for Windows' own full screen (Win+Shift+Enter),
    // which changes nothing in the game; without it Forza Horizon 3 stayed in a window (Andrea, 16 Dec).
    if crate::launcher::compositor_off_for(pid) { return session::hosted_full_screen(window, pid); }
    session::borderless(window, pid, true)
}

pub fn restore_shell_on_parent_exit() {
    #[cfg(windows)]
    session::watch_parent();
}

#[cfg(windows)]
fn start_selected_processes(app: &AppHandle) {
    use std::collections::HashSet;
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    static LAUNCHING: Mutex<()> = Mutex::new(());
    let state = app.state::<crate::store::AppState>();
    let paths = {
        let user = state.user.lock().unwrap();
        let Some(entries) = user.settings.aster.as_ref().and_then(|settings| settings.get("gamingStartupProcesses")).and_then(|entries| entries.as_array())
            else { return };
        entries.iter().filter_map(|entry| entry.as_str().filter(|path| startup_executable(path))).map(str::to_owned).collect::<Vec<_>>()
    };
    if paths.is_empty() { return; }
    std::thread::spawn(move || {
        let _launching = LAUNCHING.lock().unwrap_or_else(|error| error.into_inner());
        if !active() { return; }
        let process_session = |pid| {
            let mut session = 0;
            (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session)
        };
        let session = process_session(std::process::id());
        let mut system = sysinfo::System::new();
        system.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true,
            sysinfo::ProcessRefreshKind::nothing().with_exe(sysinfo::UpdateKind::OnlyIfNotSet));
        let mut started: HashSet<_> = system.processes().values().filter(|process| process_session(process.pid().as_u32()) == session)
            .filter_map(|process| process.exe()).map(|path| crate::launcher::normalize_path(&path.to_string_lossy())).collect();
        for path in paths {
            if !active() { break; }
            let path = crate::library::real_path(&path);
            if !startup_executable(&path) || !Path::new(&path).is_file()
                || !started.insert(crate::launcher::normalize_path(&path)) { continue; }
            if let Err(error) = crate::launcher::open_startup_program(&path) { crate::log::warn(&error); }
        }
    });
}

#[cfg(windows)]
fn startup_executable(path: &str) -> bool {
    let clean = Path::new(path);
    !path.chars().any(|c| c.is_control()) && clean.is_absolute()
        && clean.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;

    #[test]
    fn package_users_include_pending_activations_and_each_distinct_process_lifetime() {
        let mut users = PackageUsers { requests: 2, processes: vec![(12, 34), (13, 35)] };
        assert!(!users.idle(|_| panic!("dispatch in progress")));
        users.requests -= 1;
        assert!(!users.idle(|_| panic!("COM worker still waiting")));
        users.requests -= 1;
        assert!(!users.idle(|pid| Some(u64::from(pid) + 22)));
        assert!(!users.idle(|pid| (pid == 13).then_some(35)));
        assert!(users.idle(|_| Some(36))); // same PID has since been reused
        assert!(users.processes.is_empty());
    }

    #[test]
    fn a_normal_launch_and_the_windows_shell_choose_independent_modes() {
        assert!(!first_mode(None, false, false));
        assert!(first_mode(None, true, false));
        assert!(first_mode(Some(true), false, false));
        assert!(!first_mode(Some(false), true, false));
        assert!(!first_mode(Some(true), true, true));
        assert!(!first_mode(Some(true), false, true));
    }

    #[test]
    fn startup_processes_require_an_absolute_executable() {
        assert!(startup_executable(r"C:\Software\Player.EXE"));
        assert!(!startup_executable(r"C:\Software\Link.lnk"));
        assert!(!startup_executable("relative.exe"));
        assert!(!startup_executable(r"shell:AppsFolder\Example!App"));
        assert!(!startup_executable("https://example.invalid/Remote.exe"));
    }

    #[test]
    fn startup_processes_reject_arguments_control_characters_and_drive_relative_paths() {
        // The path goes to the shell as the file alone: nothing after it may read as arguments.
        assert!(!startup_executable(r"C:\Software\Player.exe --flag"));
        assert!(!startup_executable(r#""C:\Software\Player.exe" --flag"#));
        assert!(!startup_executable("C:\\Software\\Player.exe\n"));
        assert!(!startup_executable("C:\\Software\\Play\0er.exe"));
        assert!(!startup_executable(r"C:Player.exe"));
        assert!(!startup_executable(r"\Software\Player.exe"));
        assert!(!startup_executable(""));
    }
}

#[cfg(windows)]
pub(crate) use session::{emulator_screen, game_minimizing, hosted_shape, panel_fullscreen, sync_game_layer};

#[cfg(windows)]
mod session {
    pub(crate) mod emulator_screen;
    use crate::{audio_devices::GameProcess, launch_curtain::live_process_creation};
    use std::collections::HashMap;
    use std::{io::{self, BufRead}, ptr::null_mut, sync::{LazyLock, Mutex}};
    use windows_sys::Win32::{
        Foundation::{HWND, RECT},
        Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
        UI::WindowsAndMessaging::{
            GetClassLongW, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowPlacement,
            GetWindowThreadProcessId, IsWindowVisible, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos,
            ShowWindowAsync, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE,
            GCW_ATOM, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNA, WINDOWPLACEMENT, WPF_ASYNCWINDOWPLACEMENT,
        },
    };

    // HWNDs can be reused even within a live process, for instance by a different dialog.
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct WindowId {
        process: GameProcess,
        thread: u32,
        class: u32,
    }

    impl WindowId {
        fn read(window: HWND) -> Option<Self> {
            let mut pid = 0;
            let thread = unsafe { GetWindowThreadProcessId(window, &mut pid) };
            let class = unsafe { GetClassLongW(window, GCW_ATOM) };
            if pid == 0 || thread == 0 || class == 0 { return None; }
            Some(Self { process: GameProcess { pid, created: live_process_creation(pid)? }, thread, class })
        }
    }

    struct Frame {
        id: WindowId,
        game: bool,
        style: isize,
        ex_style: isize,
        placement: WINDOWPLACEMENT,
    }

    struct FrameDpi(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT);

    impl FrameDpi {
        fn physical() -> Self {
            use windows_sys::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
            Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
        }
    }

    impl Drop for FrameDpi {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(self.0); }
            }
        }
    }

    impl Frame {
        fn restore(&self, window: HWND) {
            if WindowId::read(window) != Some(self.id) || !unsafe { GetWindow(window, GW_OWNER) }.is_null() { return; }
            let _dpi = FrameDpi::physical();
            use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, IsIconic};
            unsafe {
                // Restore only the frame bits Aster owns. Games can change visibility,
                // input and other window styles during a fullscreen session.
                let live_style = GetWindowLongPtrW(window, GWL_STYLE);
                let style = (live_style & !FRAME_STYLES) | (self.style & FRAME_STYLES);
                let live = GetWindowLongPtrW(window, GWL_EXSTYLE);
                let extended = (live & !EDGE_STYLES) | (self.ex_style & EDGE_STYLES);
                if style != live_style { SetWindowLongPtrW(window, GWL_STYLE, style); }
                if extended != live { SetWindowLongPtrW(window, GWL_EXSTYLE, extended); }
                // Keep the original workspace placement, not the most recent fullscreen
                // rectangle. Windows can remap it when the original monitor is gone.
                let mut placement = self.placement;
                placement.flags |= WPF_ASYNCWINDOWPLACEMENT;
                placement.showCmd = restore_show(placement.showCmd, IsWindowVisible(window) != 0, IsIconic(window) != 0);
                SetWindowPlacement(window, &placement);
                if style != live_style || extended != live {
                    SetWindowPos(window, null_mut(), 0, 0, 0, 0,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS);
                }
            }
        }
    }

    fn restore_show(saved: u32, visible: bool, minimized: bool) -> u32 {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWMAXIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE};
        if !visible { SW_HIDE as u32 }
        else if minimized { SW_SHOWMINNOACTIVE as u32 }
        else if saved == SW_SHOWMAXIMIZED as u32 { SW_SHOWNA as u32 }
        else { SW_SHOWNOACTIVATE as u32 }
    }
    #[derive(Default)]
    struct Session {
        changed: HashMap<isize, Frame>,
        attempts: HashMap<isize, FrameAttempts>,
    }

    struct FrameAttempts {
        id: WindowId,
        game: bool,
        count: u8,
        last: Option<std::time::Instant>,
        target: Option<DisplayTarget>,
        lowered: bool,
        native_fullscreen: bool,
        windowed_since: Option<std::time::Instant>,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct DisplayTarget {
        monitor: isize,
        bounds: [i32; 4],
        dpi: u32,
    }

    impl FrameAttempts {
        fn new(id: WindowId, game: bool) -> Self {
            Self { id, game, count: 0, last: None, target: None, lowered: false, native_fullscreen: false, windowed_since: None }
        }

        // A renderer restoring its mode can temporarily expose a normal frame.
        // Leave it alone unless it actually stays windowed.
        fn restoring_fullscreen(&mut self, now: std::time::Instant, fullscreen: bool) -> bool {
            if fullscreen {
                self.windowed_since = None;
                self.native_fullscreen = true;
            } else if self.native_fullscreen && now.duration_since(*self.windowed_since.get_or_insert(now))
                >= std::time::Duration::from_millis(1500) {
                self.native_fullscreen = false;
                self.windowed_since = None;
            }
            self.native_fullscreen
        }

        fn select_target(&mut self, target: DisplayTarget) {
            if self.target.is_some_and(|previous| previous != target) { self.count = 0; }
            self.target = Some(target);
        }

        /// The limit stops a fight with a window that puts its own size back at once. One that changes again
        /// later (a game going from its loading window to its menu) is a new change, with attempts of its own.
        fn rested(&mut self, now: std::time::Instant) {
            if self.last.is_some_and(|last| now.saturating_duration_since(last) >= ATTEMPTS_REST) { self.count = 0; }
        }
    }

    static SESSION: LazyLock<Mutex<Session>> = LazyLock::new(Default::default);

    // An exclusive renderer may keep WS_EX_TOPMOST on the small iconic window
    // Windows paints when there is no Explorer taskbar. Never hide or activate it.
    fn game_layer_target(frame: &FrameAttempts, iconic: bool, front: bool, topmost: bool) -> Option<HWND> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{HWND_BOTTOM, HWND_TOPMOST};
        if !frame.game { return None; }
        if iconic && !front && topmost { return Some(HWND_BOTTOM); }
        if !iconic && front && !topmost && frame.lowered { return Some(HWND_TOPMOST); }
        None
    }

    fn update_game_layers(session: &mut Session) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, HWND_BOTTOM, IsHungAppWindow, IsIconic, SWP_NOOWNERZORDER,
            WS_CHILD, WS_DISABLED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        };
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.is_null() { return; }
        // Native fullscreen games have a validated attempt even if no frame was changed.
        for (&handle, frame) in &mut session.attempts {
            if !frame.game { continue; }
            let window = handle as HWND;
            let front = foreground == window;
            if front && !frame.lowered { continue; }
            unsafe {
                let iconic = IsIconic(window) != 0;
                if iconic == front || IsWindowVisible(window) == 0 { continue; }
                let ex = GetWindowLongPtrW(window, GWL_EXSTYLE);
                let topmost = ex & WS_EX_TOPMOST as isize != 0;
                if front && topmost {
                    // The game restored its own normal layer before the tracker did.
                    frame.lowered = false;
                    continue;
                }
                let Some(target) = game_layer_target(frame, iconic, front, topmost) else { continue; };
                if !GetWindow(window, GW_OWNER).is_null() || IsHungAppWindow(window) != 0
                    || ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize != 0
                    || GetWindowLongPtrW(window, GWL_STYLE) & (WS_CHILD | WS_DISABLED) as isize != 0
                    || WindowId::read(window) != Some(frame.id) || crate::launch_curtain::interactive_window(window)
                    || GetForegroundWindow() != foreground || (IsIconic(window) != 0) != iconic
                    || GetWindowLongPtrW(window, GWL_EXSTYLE) != ex { continue; }
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
                if SetWindowPos(window, target, 0, 0, 0, 0, flags) != 0 {
                    frame.lowered = target == HWND_BOTTOM;
                }
            }
        }
    }

    pub(crate) fn sync_game_layer() {
        // Foreground events run on the Windows hook thread. A display refit already
        // holds this lock and does the same check, so do not wait behind it.
        if let Ok(mut session) = SESSION.try_lock() { update_game_layers(&mut session); }
    }

    pub(crate) fn game_minimizing(window: HWND) {
        // MINIMIZESTART can precede both IsIconic and the foreground handoff.
        let tracked = SESSION.try_lock().is_ok_and(|session|
            session.attempts.get(&(window as isize)).is_some_and(|frame| frame.game));
        if tracked {
            tauri::async_runtime::spawn(async {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                sync_game_layer();
            });
        }
    }

    pub(super) fn diagnostics() -> serde_json::Value {
        let session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        serde_json::json!({ "adjustedGameWindows": session.changed.len() })
    }

    fn owner(window: HWND) -> u32 {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        pid
    }

    fn window_class(window: HWND) -> String {
        let mut name = [0; 64];
        let len = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) }.max(0) as usize;
        String::from_utf16_lossy(&name[..len])
    }

    fn shell_window(window: HWND, expected_owner: u32) -> bool {
        if expected_owner == 0 || owner(window) != expected_owner { return false; }
        matches!(window_class(window).as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW")
    }

    // The UWP shell must answer Windows, but its taskbars must not cover Aster.
    // Hand each visible tray to the existing crash-recovery helper *before* hiding
    // it. Closing the pipe restores only these windows, including on parent exit.
    static TRAY_GUARD: Mutex<Option<std::process::Child>> = Mutex::new(None);

    pub(super) fn uncover_taskbars() {
        if let Some(mut guard) = TRAY_GUARD.lock().unwrap_or_else(|e| e.into_inner()).take() {
            drop(guard.stdin.take());
            std::thread::spawn(move || { let _ = guard.wait(); });
        }
    }

    fn taskbar_guard() -> std::io::Result<std::process::Child> {
        use std::{os::windows::process::CommandExt, process::{Command, Stdio}};
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        Command::new(std::env::current_exe()?).arg("--restore-shell-on-exit").creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
    }

    pub(super) fn cover_taskbars() {
        use std::io::Write;
        use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetShellWindow, SW_HIDE};
        if !super::ACTIVE.load(std::sync::atomic::Ordering::Acquire) { return; }
        let shell = unsafe { GetShellWindow() };
        let pid = owner(shell);
        if pid == 0 { return; }
        let mut slot = TRAY_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        for class in [windows_sys::core::w!("Shell_TrayWnd"), windows_sys::core::w!("Shell_SecondaryTrayWnd")] {
            let mut tray = null_mut();
            loop {
                tray = unsafe { FindWindowExW(null_mut(), tray, class, std::ptr::null()) };
                if tray.is_null() { break; }
                if owner(tray) != pid || unsafe { IsWindowVisible(tray) } == 0 { continue; }
                if slot.is_none() {
                    let Ok(child) = taskbar_guard() else { return };
                    *slot = Some(child);
                }
                let Some(pipe) = slot.as_mut().and_then(|guard| guard.stdin.as_mut()) else { return };
                let Some(birth) = live_process_creation(pid) else { return };
                if writeln!(pipe, "{} {pid} {birth}", tray as isize).is_err() { return; }
                if !crate::shell_mode::game_desktop(true) || owner(tray) != pid || unsafe { GetShellWindow() } != shell { return; }
                if unsafe { ShowWindowAsync(tray, SW_HIDE) } != 0 {
                    crate::log::info("shell: temporary package taskbar hidden");
                }
            }
        }
    }

    // Still accepts the two-field messages used by earlier builds during upgrades.
    pub fn watch_parent() {
        let mut windows = HashMap::new();
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if line == "clear" { windows.clear(); continue; }
            let mut fields = line.split_whitespace();
            let Some(handle) = fields.next().and_then(|s| s.parse::<isize>().ok()) else { continue };
            let Some(pid) = fields.next().and_then(|s| s.parse::<u32>().ok()) else { continue };
            let Ok(birth) = fields.next().map(str::parse::<u64>).transpose() else { continue };
            if fields.next().is_none() { windows.insert(handle, (pid, birth)); }
        }
        for (handle, (pid, birth)) in windows {
            let window = handle as HWND;
            if shell_window(window, pid) && birth.is_none_or(|born| live_process_creation(pid) == Some(born)) {
                unsafe { ShowWindowAsync(window, SW_SHOWNA) };
            }
        }
    }

    pub fn restore_all() {
        emulator_screen::clear();
        let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        for (handle, frame) in session.changed.drain() {
            frame.restore(handle as HWND);
        }
        session.attempts.clear();
    }

    /// Only the Windows full-screen request for a verified Store frame in front; nothing else.
    pub fn hosted_full_screen(expected: isize, expected_pid: u32) -> bool {
        if crate::launch_curtain::configuration_candidate(expected as HWND) { return false; }
        let window = unsafe { GetForegroundWindow() };
        if window as isize != expected || owner(window) != expected_pid { return false; }
        super::game_frame(&window_class(window),
            unsafe { GetWindowLongPtrW(window, GWL_STYLE) } as u32,
            unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32) == super::GameFrame::Hosted
            && hosted_fullscreen(window)
    }

    pub fn borderless(expected: isize, expected_pid: u32, game: bool) -> bool {
        // A custom-drawn setup can share the game's PID without any native controls.
        if crate::launch_curtain::configuration_candidate(expected as HWND) { return false; }
        let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        session.changed.retain(|handle, frame| owner(*handle as HWND) == frame.id.process.pid);
        session.attempts.retain(|handle, attempts| owner(*handle as HWND) == attempts.id.process.pid);
        let window = unsafe { GetForegroundWindow() };
        if window as isize != expected { return false; }
        if game {
            let frame = super::game_frame(&window_class(window),
                unsafe { GetWindowLongPtrW(window, GWL_STYLE) } as u32,
                unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32);
            match frame {
                super::GameFrame::Hosted => {
                    drop(session);
                    return owner(window) == expected_pid && hosted_fullscreen(window);
                }
                super::GameFrame::Native => {}
                _ => return false,
            }
        }
        // The first foreground window can still be a prompt or a shared Windows host.
        // Apply the same exclusions as on a display change before recording an app.
        if !game && (!available_frame(window) || unsafe { GetForegroundWindow() } != window) { return false; }
        apply_frame(&mut session, window, expected_pid, game)
    }

    pub fn fit_now(window: isize, pid: u32, game: bool) -> bool {
        let window = window as HWND;
        if owner(window) != pid || crate::launch_curtain::configuration_candidate(window) || !available_frame(window) { return false; }
        let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        session.changed.retain(|handle, frame| owner(*handle as HWND) == frame.id.process.pid);
        session.attempts.retain(|handle, attempts| owner(*handle as HWND) == attempts.id.process.pid);
        apply_frame(&mut session, window, pid, game)
    }

    /// How long a Store game in front may take to fill the screen by itself.
    const HOSTED_GRACE: std::time::Duration = std::time::Duration::from_millis(1500);
    const HOSTED_REQUESTS: u8 = 2;

    struct Hosted { window: isize, since: std::time::Instant, requests: u8 }

    impl Hosted {
        /// Whether to ask Windows for full screen now. Win+Shift+Enter is a switch, so it is never sent to a
        /// window that already fills the screen, nor before the game had time to do it alone.
        fn ask(slot: &mut Option<Self>, window: isize, fills: bool, now: std::time::Instant) -> bool {
            if fills { *slot = None; return false; }
            match slot.as_mut().filter(|hosted| hosted.window == window) {
                None => { *slot = Some(Self { window, since: now, requests: 0 }); false }
                Some(hosted) => {
                    if hosted.requests >= HOSTED_REQUESTS || now.saturating_duration_since(hosted.since) < HOSTED_GRACE { return false; }
                    hosted.requests += 1;
                    hosted.since = now;
                    true
                }
            }
        }
    }

    static HOSTED: Mutex<Option<Hosted>> = Mutex::new(None);

    // A transitioning, minimized or missing frame is neither an immersive
    // surface nor evidence that a toggle is necessary.
    pub(crate) fn hosted_shape(window: HWND) -> Option<bool> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, GetWindowRect, WS_CAPTION};
        if unsafe { IsWindowVisible(window) == 0 || IsIconic(window) != 0 } { return None; }
        let _dpi = FrameDpi::physical();
        let mut bounds = windows_sys::Win32::Foundation::RECT::default();
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if unsafe { GetWindowRect(window, &mut bounds) == 0
            || GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info) == 0 } { return None; }
        let m = info.rcMonitor;
        let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) } as u32;
        if style == 0 || bounds.left >= bounds.right || bounds.top >= bounds.bottom { return None; }
        let exact = (bounds.left, bounds.top, bounds.right, bounds.bottom) == (m.left, m.top, m.right, m.bottom);
        if exact && style & WS_CAPTION == 0 { Some(true) }
        else if !exact && style & WS_CAPTION == WS_CAPTION { Some(false) }
        else { None }
    }

    fn hosted_fullscreen(window: HWND) -> bool {
        if crate::guide::panel_pending() || !crate::shell_mode::desktop_open() { return false; }
        let Some(fills) = hosted_shape(window) else { return false };
        let mut slot = HOSTED.lock().unwrap_or_else(|e| e.into_inner());
        if !Hosted::ask(&mut slot, window as isize, fills, std::time::Instant::now()) { return false; }
        send_hosted_command(window, true)
    }

    // One lock for the automatic launch check and both panel handoffs.
    // The Windows command is a toggle. Sample the frame again under the lock.
    pub(crate) fn panel_fullscreen(window: HWND, fullscreen: bool) -> bool {
        if !crate::shell_mode::desktop_open() { return false; }
        let mut slot = HOSTED.lock().unwrap_or_else(|e| e.into_inner());
        if !send_hosted_command(window, fullscreen) { return false; }
        *slot = Some(Hosted { window: window as isize, since: std::time::Instant::now(), requests: fullscreen as u8 });
        true
    }

    fn send_hosted_command(window: HWND, fullscreen: bool) -> bool {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
            KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, GetAsyncKeyState, VK_LWIN, VK_RWIN, VK_RETURN, VK_SHIFT, VK_MENU, VK_CONTROL};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GUITHREADINFO,
            GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE};
        let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if window_class(window) != "ApplicationFrameWindow" || hosted_shape(window) != Some(!fullscreen)
            || unsafe { GetGUIThreadInfo(0, &mut info) } == 0
            || info.flags & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE) != 0
            || [VK_LWIN, VK_RWIN, VK_RETURN, VK_SHIFT, VK_MENU, VK_CONTROL].iter().any(|key| unsafe { GetAsyncKeyState(*key as i32) < 0 })
            || unsafe { GetForegroundWindow() } != window { return false; }
        let key = |code, flags| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: code, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } };
        let keys = [key(VK_LWIN, KEYEVENTF_EXTENDEDKEY), key(VK_SHIFT, 0), key(VK_RETURN, 0), key(VK_RETURN, KEYEVENTF_KEYUP),
            key(VK_SHIFT, KEYEVENTF_KEYUP), key(VK_LWIN, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP)];
        let sent = unsafe { SendInput(keys.len() as u32, keys.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
        let ok = sent == keys.len() as u32;
        if fullscreen {
            crate::log::info(&format!("Store game still in a window: full screen asked to Windows (class=ApplicationFrameWindow sent={ok})"));
        } else {
            crate::log::info(&format!("Home UWP switch: leave immersive mode (sent={ok})"));
        }
        ok
    }

    #[cfg(test)]
    #[test]
    fn a_store_game_is_asked_for_full_screen_only_while_it_stays_in_a_window() {
        let start = std::time::Instant::now();
        let mut slot = None;
        assert!(!Hosted::ask(&mut slot, 7, true, start));
        assert!(slot.is_none());
        assert!(!Hosted::ask(&mut slot, 7, false, start));
        assert!(!Hosted::ask(&mut slot, 7, false, start + HOSTED_GRACE / 2));
        assert!(Hosted::ask(&mut slot, 7, false, start + HOSTED_GRACE));
        assert!(!Hosted::ask(&mut slot, 7, false, start + HOSTED_GRACE));
        assert!(Hosted::ask(&mut slot, 7, false, start + HOSTED_GRACE * 2));
        assert!(!Hosted::ask(&mut slot, 7, false, start + HOSTED_GRACE * 9));
        assert!(!Hosted::ask(&mut slot, 8, false, start + HOSTED_GRACE * 9));
        assert!(!Hosted::ask(&mut slot, 8, true, start + HOSTED_GRACE * 10));
        assert!(slot.is_none());
    }

    // The launcher decides which games and apps belong to Aster. A display change may arrive
    // during Alt+Tab, so being in front alone never authorizes changing a window's frame.
    fn refit_targets(session: &Session, front: isize) -> Vec<(isize, WindowId, bool)> {
        let mut windows: Vec<_> = session.changed.iter()
            .map(|(&handle, frame)| (handle, frame.id, frame.game)).collect();
        if !session.changed.contains_key(&front) {
            if let Some(target) = session.attempts.get(&front) {
                windows.push((front, target.id, target.game));
            }
        }
        windows
    }

    fn can_refit(window: HWND, id: WindowId) -> bool {
        WindowId::read(window) == Some(id) && available_frame(window)
    }

    fn available_frame(window: HWND) -> bool {
        use windows_sys::Win32::{Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
            UI::WindowsAndMessaging::{IsHungAppWindow, IsIconic}};
        if unsafe { IsWindowVisible(window) == 0 || IsIconic(window) != 0 || IsHungAppWindow(window) != 0 }
            || crate::launch_curtain::interactive_window(window) { return false; }
        // A Windows-hosted frame can change its guest. Let the launcher recognize it again.
        if matches!(window_class(window).as_str(), "ApplicationFrameWindow" | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW") { return false; }
        let mut cloaked = 0u32;
        let status = unsafe { DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(), std::mem::size_of::<u32>() as u32) };
        status >= 0 && cloaked == 0
    }

    pub fn refit() -> usize {
        let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        session.changed.retain(|handle, frame| owner(*handle as HWND) == frame.id.process.pid);
        session.attempts.retain(|handle, attempts| owner(*handle as HWND) == attempts.id.process.pid);
        update_game_layers(&mut session);
        let windows = refit_targets(&session, unsafe { GetForegroundWindow() } as isize);
        let mut fitted = 0;
        for (handle, id, game) in windows {
            if !can_refit(handle as HWND, id) { continue; }
            if fit_frame(&mut session, handle as HWND, id, game) { fitted += 1; }
        }
        fitted
    }

    #[test]
    fn transient_frames_do_not_replace_native_fullscreen() {
        let id = WindowId { process: GameProcess { pid: 7, created: 12 }, thread: 5, class: 3 };
        let mut frame = FrameAttempts::new(id, true);
        let start = std::time::Instant::now();
        let ms = |n| start + std::time::Duration::from_millis(n);
        assert!(!frame.restoring_fullscreen(start, false));
        assert!(frame.restoring_fullscreen(ms(20), true));
        assert!(frame.restoring_fullscreen(ms(100), false));
        assert!(frame.restoring_fullscreen(ms(800), true));
        assert!(frame.restoring_fullscreen(ms(2000), false));
        assert!(!frame.restoring_fullscreen(ms(3600), false));
    }

    #[test]
    fn display_change_only_refits_recognized_windows() {
        let mut session = Session::default();
        let id = WindowId { process: GameProcess { pid: 7, created: 12 }, thread: 5, class: 3 };
        session.attempts.insert(11, FrameAttempts::new(id, false));
        assert!(refit_targets(&session, 42).is_empty());
        assert!(refit_targets(&session, 11) == [(11, id, false)]);
        session.attempts.insert(22, FrameAttempts::new(id, true));
        assert!(refit_targets(&session, 22) == [(22, id, true)]);
        session.changed.insert(22, Frame { id, game: true, style: 0, ex_style: 0, placement: Default::default() });
        assert!(refit_targets(&session, 42) == [(22, id, true)]);
        // An app Aster opened keeps its full screen in both modes.
        assert!(refit_targets(&session, 11) == [(22, id, true), (11, id, false)]);
        assert!(refit_targets(&session, 22) == [(22, id, true)]);
        session.changed.insert(11, Frame { id, game: false, style: 0, ex_style: 0, placement: Default::default() });
        assert_eq!(refit_targets(&session, 42).len(), 2);
    }

    #[test]
    fn a_window_that_changes_again_later_gets_its_attempts_back() {
        let id = WindowId { process: GameProcess { pid: 7, created: 12 }, thread: 5, class: 3 };
        let now = std::time::Instant::now();
        let mut fighting = FrameAttempts { count: MAX_FRAME_ATTEMPTS, last: Some(now), ..FrameAttempts::new(id, true) };
        fighting.rested(now + ATTEMPTS_REST / 2);
        assert_eq!(fighting.count, MAX_FRAME_ATTEMPTS);
        fighting.rested(now + ATTEMPTS_REST);
        assert_eq!(fighting.count, 0);
    }

    #[test]
    fn minimized_exclusive_game_yields_only_its_own_topmost_layer() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{HWND_BOTTOM, HWND_TOPMOST};
        let id = WindowId { process: GameProcess { pid: 7, created: 12 }, thread: 5, class: 3 };
        let mut game = FrameAttempts::new(id, true);
        let app = FrameAttempts::new(id, false);
        assert_eq!(game_layer_target(&game, true, false, true), Some(HWND_BOTTOM));
        assert_eq!(game_layer_target(&app, true, false, true), None);
        assert_eq!(game_layer_target(&game, false, false, true), None);
        assert_eq!(game_layer_target(&game, true, true, true), None);
        assert_eq!(game_layer_target(&game, false, true, false), None);
        game.lowered = true;
        game.select_target(DisplayTarget { monitor: 1, bounds: [0, 0, 1920, 1080], dpi: 96 });
        game.select_target(DisplayTarget { monitor: 1, bounds: [0, 0, 3840, 2160], dpi: 192 });
        assert_eq!(game_layer_target(&game, true, false, false), None);
        assert_eq!(game_layer_target(&game, false, false, false), None);
        assert_eq!(game_layer_target(&game, false, true, true), None);
        assert_eq!(game_layer_target(&game, false, true, false), Some(HWND_TOPMOST));
        let reused = FrameAttempts::new(WindowId { class: 4, ..id }, true);
        assert_eq!(game_layer_target(&reused, false, true, false), None);
    }

    #[test]
    fn repeated_display_messages_do_not_rearm_a_game_that_refuses_resizing() {
        let id = WindowId { process: GameProcess { pid: 7, created: 12 }, thread: 5, class: 3 };
        let screen = DisplayTarget { monitor: 10, bounds: [-1920, 0, 0, 1080], dpi: 96 };
        let mut attempts = FrameAttempts { count: MAX_FRAME_ATTEMPTS, target: Some(screen), ..FrameAttempts::new(id, true) };
        for target in [DisplayTarget { dpi: 144, ..screen }, DisplayTarget { monitor: 20, ..screen },
            DisplayTarget { bounds: [0, 0, 2560, 1440], ..screen }] {
            attempts.select_target(screen);
            assert_eq!(attempts.count, MAX_FRAME_ATTEMPTS);
            attempts.select_target(target);
            assert_eq!(attempts.count, 0);
            attempts.count = 1;
            attempts.select_target(target);
            assert_eq!(attempts.count, 1);
            attempts.select_target(screen);
            attempts.count = MAX_FRAME_ATTEMPTS;
        }
    }

    #[test]
    fn refitting_another_monitor_only_changes_the_required_geometry_without_activation() {
        let display = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
        let base = SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        assert_eq!(fit_flags(display, display, false), None);
        assert_eq!(fit_flags(display, display, true), Some(base | SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE));
        assert_eq!(fit_flags(RECT { left: 0, right: 1920, ..display }, display, false), Some(base | SWP_NOSIZE));
        assert_eq!(fit_flags(RECT { bottom: 720, ..display }, display, false), Some(base | SWP_NOMOVE));
        assert_eq!(fit_flags(RECT { top: 80, ..display }, display, true), Some(base | SWP_FRAMECHANGED));
    }

    #[test]
    fn restoring_a_frame_keeps_hidden_and_minimized_windows_out_of_the_way() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWMAXIMIZED, SW_SHOWMINNOACTIVE,
            SW_SHOWNOACTIVATE, SW_SHOWNORMAL};
        for saved in [SW_SHOWNORMAL, SW_SHOWMAXIMIZED] {
            assert_eq!(restore_show(saved as u32, false, false), SW_HIDE as u32);
            assert_eq!(restore_show(saved as u32, true, true), SW_SHOWMINNOACTIVE as u32);
        }
        assert_eq!(restore_show(SW_SHOWNORMAL as u32, true, false), SW_SHOWNOACTIVATE as u32);
        assert_eq!(restore_show(SW_SHOWMAXIMIZED as u32, true, false), SW_SHOWNA as u32);
    }

    const EDGE_STYLES: isize = {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        (WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE | WS_EX_DLGMODALFRAME | WS_EX_STATICEDGE) as isize
    };

    const FRAME_STYLES: isize = {
        use windows_sys::Win32::UI::WindowsAndMessaging::{WS_MAXIMIZE, WS_OVERLAPPEDWINDOW};
        (WS_OVERLAPPEDWINDOW | WS_MAXIMIZE) as isize
    };
    const MAX_FRAME_ATTEMPTS: u8 = 3;
    const ATTEMPTS_REST: std::time::Duration = std::time::Duration::from_secs(4);

    fn resizable_app(class: &str, style: isize, extended: isize, original: Option<isize>) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{WS_CHILD, WS_DISABLED, WS_THICKFRAME,
            WS_EX_DLGMODALFRAME, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW};
        if matches!(class, "" | "#32770" | "ApplicationFrameWindow" | "Windows.UI.Core.CoreWindow")
            || style & (WS_CHILD | WS_DISABLED) as isize != 0
            || extended & (WS_EX_DLGMODALFRAME | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) as isize != 0 {
            return false;
        }
        // Aster removes WS_THICKFRAME itself. A subsequent DPI or monitor change may
        // use the saved style only for that same window, while its frame is still off.
        style & WS_THICKFRAME as isize != 0 || (style & FRAME_STYLES == 0
            && original.is_some_and(|saved| saved & WS_THICKFRAME as isize != 0))
    }

    #[test]
    fn app_frames_skip_dialogs_hosts_and_fixed_size_splashes() {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let main = WS_OVERLAPPEDWINDOW as isize;
        assert!(resizable_app("Main", main, WS_EX_CLIENTEDGE as isize, None));
        for class in ["", "#32770", "ApplicationFrameWindow", "Windows.UI.Core.CoreWindow"] {
            assert!(!resizable_app(class, main, 0, None));
        }
        for extra in [WS_EX_DLGMODALFRAME, WS_EX_TOOLWINDOW, WS_EX_NOACTIVATE] {
            assert!(!resizable_app("Main", main, extra as isize, None));
        }
        for extra in [WS_CHILD, WS_DISABLED] {
            assert!(!resizable_app("Main", main | extra as isize, 0, None));
        }
        for fixed in [WS_POPUP, WS_CAPTION | WS_SYSMENU, WS_OVERLAPPEDWINDOW & !WS_THICKFRAME] {
            assert!(!resizable_app("Main", fixed as isize, 0, None));
        }
    }

    #[test]
    fn app_refit_recognizes_only_the_borderless_frame_it_saved() {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let saved = (WS_OVERLAPPEDWINDOW | WS_VISIBLE) as isize;
        let bare = saved & !FRAME_STYLES;
        assert!(resizable_app("Main", bare, 0, Some(saved)));
        assert!(!resizable_app("Main", bare, 0, None));
        assert!(!resizable_app("Main", bare, 0, Some(WS_POPUP as isize)));
        assert!(!resizable_app("Main", bare | WS_DISABLED as isize, 0, Some(saved)));
        assert!(!resizable_app("Main", bare | WS_CAPTION as isize, 0, Some(saved)));
        assert!(!resizable_app("Main", bare, WS_EX_DLGMODALFRAME as isize, Some(saved)));
    }

    #[cfg(test)]
    #[test]
    fn borderless_fills_the_monitor_and_restores_only_the_owned_fixture() {
        use windows_sys::Win32::System::{StationsAndDesktops::*, Threading::GetCurrentThreadId};
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        unsafe {
            let before = GetThreadDesktop(GetCurrentThreadId());
            let name: Vec<u16> = format!("AsterBorderlessTest-{}\0", std::process::id()).encode_utf16().collect();
            let desk = CreateDesktopW(name.as_ptr(), std::ptr::null(), std::ptr::null(), 0,
                DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS, std::ptr::null());
            assert!(!desk.is_null());
            assert_ne!(SetThreadDesktop(desk), 0);
            let window = CreateWindowExW(WS_EX_CLIENTEDGE, windows_sys::core::w!("STATIC"),
                windows_sys::core::w!("Aster borderless fixture"), WS_OVERLAPPEDWINDOW,
                45, 55, 660, 415, null_mut(), null_mut(), null_mut(), std::ptr::null());
            assert!(!window.is_null());
            ShowWindow(window, SW_SHOWNOACTIVATE);
            let pid = std::process::id();
            let mut session = Session::default();
            let initial_style = GetWindowLongPtrW(window, GWL_STYLE);
            let initial_ex_style = GetWindowLongPtrW(window, GWL_EXSTYLE);
            let mut before_bounds = Default::default();
            GetWindowRect(window, &mut before_bounds);
            assert!(!apply_frame(&mut session, window, pid.wrapping_add(1), true));
            let action = CreateWindowExW(0, windows_sys::core::w!("BUTTON"), windows_sys::core::w!("OK"),
                WS_CHILD | WS_VISIBLE, 0, 0, 60, 25, window, null_mut(), null_mut(), std::ptr::null());
            assert!(!action.is_null());
            assert!(!apply_frame(&mut session, window, pid, true));
            DestroyWindow(action);
            SetWindowLongPtrW(window, GWL_STYLE, initial_style | WS_DISABLED as isize);
            assert!(!apply_frame(&mut session, window, pid, true));
            SetWindowLongPtrW(window, GWL_STYLE, initial_style);
            assert!(session.attempts.is_empty() && session.changed.is_empty());
            assert!(apply_frame(&mut session, window, pid, false));
            assert_eq!(GetWindowLongPtrW(window, GWL_STYLE) & WS_OVERLAPPEDWINDOW as isize, 0);
            assert_eq!(GetWindowLongPtrW(window, GWL_EXSTYLE) & EDGE_STYLES, 0);
            let mut monitor = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            assert_ne!(GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut monitor), 0);
            let mut bounds = Default::default();
            GetWindowRect(window, &mut bounds);
            let coords = |r: windows_sys::Win32::Foundation::RECT| (r.left, r.top, r.right, r.bottom);
            assert_eq!(coords(bounds), coords(monitor.rcMonitor));
            let process = GameProcess { pid, created: live_process_creation(pid).unwrap() };
            let id = WindowId::read(window).unwrap();
            assert!(id.process == process);
            let mut already_full = Session::default();
            assert!(!apply_frame(&mut already_full, window, pid, true));
            assert!(already_full.changed.is_empty());
            assert_eq!(already_full.attempts[&(window as isize)].count, 0);
            assert!(refit_targets(&already_full, window as isize) == [(window as isize, id, true)]);
            assert!(!can_refit(window, WindowId { process: GameProcess { created: process.created.wrapping_add(1), ..process }, ..id }));
            assert!(!can_refit(window, WindowId { class: id.class.wrapping_add(1), ..id }));
            assert!(!can_refit(window, WindowId { thread: id.thread.wrapping_add(1), ..id }));
            assert!(!apply_frame(&mut session, window, pid, true));
            assert!(session.changed[&(window as isize)].game);
            assert_eq!(session.attempts[&(window as isize)].count, 1);
            for attempt in 2..=MAX_FRAME_ATTEMPTS {
                assert_ne!(SetWindowPos(window, null_mut(), 45, 55, 660, 415, SWP_NOZORDER | SWP_NOACTIVATE), 0);
                assert!(apply_frame(&mut session, window, pid, true));
                assert_eq!(session.attempts[&(window as isize)].count, attempt);
            }
            assert_ne!(SetWindowPos(window, null_mut(), 45, 55, 660, 415, SWP_NOZORDER | SWP_NOACTIVATE), 0);
            assert!(!apply_frame(&mut session, window, pid, true));
            GetWindowRect(window, &mut bounds);
            assert_eq!(coords(bounds), coords(before_bounds));
            let independent_style = WS_CLIPCHILDREN as isize;
            SetWindowLongPtrW(window, GWL_STYLE, GetWindowLongPtrW(window, GWL_STYLE) ^ independent_style);
            session.changed.remove(&(window as isize)).unwrap().restore(window);
            GetWindowRect(window, &mut bounds);
            assert_eq!(coords(bounds), coords(before_bounds));
            assert_eq!(GetWindowLongPtrW(window, GWL_STYLE), initial_style ^ independent_style);
            assert_eq!(GetWindowLongPtrW(window, GWL_EXSTYLE), initial_ex_style);
            let mut retried = Session::default();
            retried.attempts.insert(window as isize, FrameAttempts { count: 1, ..FrameAttempts::new(id, true) });
            assert!(apply_frame(&mut retried, window, pid, false));
            let frame = retried.changed.remove(&(window as isize)).unwrap();
            assert!(frame.game);
            assert_eq!(retried.attempts[&(window as isize)].count, 2);
            frame.restore(window);
            DestroyWindow(window);

            // MAME starts with only WS_EX_WINDOWEDGE. Removing WS_CAPTION can
            // remove that last extended bit before the explicit second write.
            let plain = CreateWindowExW(0, windows_sys::core::w!("STATIC"),
                windows_sys::core::w!("Borderless renderer"), WS_OVERLAPPEDWINDOW | WS_CLIPSIBLINGS,
                70, 50, 640, 480, null_mut(), null_mut(), null_mut(), std::ptr::null());
            assert!(!plain.is_null());
            ShowWindow(plain, SW_SHOWNOACTIVATE);
            let outer = GetWindowLongPtrW(plain, GWL_STYLE);
            let edges = GetWindowLongPtrW(plain, GWL_EXSTYLE);
            let mut plain_session = Session::default();
            assert!(apply_frame(&mut plain_session, plain, pid, true));
            assert_eq!(GetWindowLongPtrW(plain, GWL_STYLE) & FRAME_STYLES, 0);
            assert_eq!(GetWindowLongPtrW(plain, GWL_EXSTYLE) & EDGE_STYLES, 0);
            GetWindowRect(plain, &mut bounds);
            assert_eq!(coords(bounds), coords(monitor.rcMonitor));
            windows_sys::Win32::Foundation::SetLastError(5);
            assert!(write_frame_style(plain, GWL_EXSTYLE, 0));
            plain_session.changed.remove(&(plain as isize)).unwrap().restore(plain);
            assert_eq!(GetWindowLongPtrW(plain, GWL_STYLE), outer);
            assert_eq!(GetWindowLongPtrW(plain, GWL_EXSTYLE), edges);
            DestroyWindow(plain);
            assert_ne!(SetThreadDesktop(before), 0);
            CloseDesktop(desk);
        }
    }

    // SetWindowLongPtr returns the previous value. Zero is also a valid
    // previous style, particularly after Windows removed the caption edge.
    fn write_frame_style(window: HWND, index: i32, value: isize) -> bool {
        use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
        unsafe {
            SetLastError(0);
            SetWindowLongPtrW(window, index, value) != 0 || GetLastError() == 0
        }
    }

    fn apply_frame(session: &mut Session, window: HWND, expected_pid: u32, game: bool) -> bool {
        let Some(id) = WindowId::read(window).filter(|id| id.process.pid == expected_pid) else { return false; };
        fit_frame(session, window, id, game)
    }

    fn fit_flags(bounds: RECT, monitor: RECT, frame_changed: bool) -> Option<u32> {
        let same_origin = bounds.left == monitor.left && bounds.top == monitor.top;
        let same_size = bounds.right - bounds.left == monitor.right - monitor.left
            && bounds.bottom - bounds.top == monitor.bottom - monitor.top;
        if same_origin && same_size && !frame_changed { return None; }
        let mut flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        if frame_changed { flags |= SWP_FRAMECHANGED; }
        if same_origin { flags |= SWP_NOMOVE; }
        if same_size { flags |= SWP_NOSIZE; }
        Some(flags)
    }

    /// A window with a caption style and no system title bar above its client area draws its own (Chrome,
    /// Spotify, Electron apps). It lays its content out from Windows' frame metrics whatever its styles say:
    /// without its frame styles it keeps dead bands at the edges and still moves and maximizes as a window
    /// (GitHub, 1.1.0: «apps like Chrome or Spotify are buggy»). Maximized, it fills the screen by itself.
    fn draws_own_title_bar(window: HWND, style: isize, bounds: RECT) -> bool {
        use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::ClientToScreen, UI::{
            HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi}, WindowsAndMessaging::{SM_CYCAPTION, WS_CAPTION}}};
        if style as u32 & WS_CAPTION != WS_CAPTION { return false; }
        let mut origin = POINT::default();
        unsafe {
            ClientToScreen(window, &mut origin) != 0
                && own_title_bar(origin.y - bounds.top, GetSystemMetricsForDpi(SM_CYCAPTION, GetDpiForWindow(window)))
        }
    }

    /// `above` is the height between the window's top edge and its client area: a system title bar is at
    /// least a caption high; a window that draws its own leaves nothing, or the resize border when maximized.
    fn own_title_bar(above: i32, caption: i32) -> bool { caption > 0 && above < caption }

    #[test]
    fn only_a_window_without_a_system_title_bar_draws_its_own() {
        // At 100%: caption 23, resize border 8.
        assert!(own_title_bar(0, 23));
        assert!(own_title_bar(8, 23));
        assert!(!own_title_bar(31, 23));
        assert!(!own_title_bar(26, 23));
        assert!(!own_title_bar(51, 23));
        assert!(!own_title_bar(0, 0));
    }

    fn fit_frame(session: &mut Session, window: HWND, id: WindowId, game: bool) -> bool {
        let _dpi = FrameDpi::physical();
        if unsafe { !GetWindow(window, GW_OWNER).is_null() || IsWindowVisible(window) == 0
            || windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(window) != 0
            || windows_sys::Win32::UI::WindowsAndMessaging::IsHungAppWindow(window) != 0 } {
            return false;
        }
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let mut bounds = windows_sys::Win32::Foundation::RECT::default();
        let class = window_class(window);
        let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) };
        let ex_style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) };
        if super::game_frame(&class, style as u32, ex_style as u32) != super::GameFrame::Native
            || unsafe { GetWindowRect(window, &mut bounds) } == 0
            || bounds.right - bounds.left < 320 || bounds.bottom - bounds.top < 180 { return false; }
        let handle = window as isize;
        // A previous attempt can be tagged as a game. Validate the incoming app
        // request before inheriting that tag for the existing restore record.
        let app_request = !game;
        let game = game || session.attempts.get(&handle)
            .is_some_and(|attempts| attempts.id == id && attempts.game);
        if let Some(frame) = session.changed.get_mut(&handle) {
            if frame.id == id { frame.game |= game; }
            else { session.changed.remove(&handle); }
        }
        use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
        use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::ClientToScreen};
        let frame_mask = FRAME_STYLES;
        // A foreground game can switch back to a launcher after the curtain leaves.
        if game && crate::launch_curtain::interactive_window(window) {
            return false;
        }
        if app_request {
            let original = session.changed.get(&handle).filter(|frame| frame.id == id).map(|frame| frame.style);
            if !resizable_app(&class, style, ex_style, original) { return false; }
            // Left to the caller, which maximizes it: the full screen this kind of window supports.
            if draws_own_title_bar(window, style, bounds) {
                static TOLD: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
                if TOLD.swap(handle, std::sync::atomic::Ordering::Relaxed) != handle {
                    crate::log::info(&format!("window keeps its frame styles: class={class} draws its own title bar, maximized instead"));
                }
                return false;
            }
        }
        let mut placement: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
        placement.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        unsafe {
            let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return false;
            }
            let fitted = if game { emulator_screen::target(window, id, info.rcMonitor) } else { None };
            let mut m = fitted.unwrap_or(info.rcMonitor);
            if m.right <= m.left || m.bottom <= m.top { return false; }
            let style_changed = style & frame_mask != 0;
            let extended_changed = ex_style & EDGE_STYLES != 0;
            // A recognized foreground game may already fill this monitor. Keep its identity
            // for a later display change without spending a resize attempt or saving a fake restore.
            let attempts = session.attempts.entry(handle).or_insert_with(|| FrameAttempts::new(id, game));
            if attempts.id != id {
                *attempts = FrameAttempts::new(id, game);
            }
            attempts.game |= game;
            // Do not resize a native fullscreen renderer between SW_RESTORE and the
            // real display change. Its next frame can still have the desktop's old DPI.
            let unframed = style as u32 & (windows_sys::Win32::UI::WindowsAndMessaging::WS_CAPTION
                | windows_sys::Win32::UI::WindowsAndMessaging::WS_THICKFRAME) == 0 && !extended_changed;
            // A game Aster had fitted on black at its window's proportions, which then filled the screen by
            // itself (its own full screen option): that is its full screen, never pulled back to the fitted
            // size. Minecraft, 1.1.0: «suddenly windowed although its own setting says fullscreen».
            if unframed && fitted.is_some_and(|fitted| fit_flags(fitted, info.rcMonitor, false).is_some())
                && crate::launch_curtain::covers_output(&bounds, &info.rcMonitor, windows_sys::Win32::UI::HiDpi::GetDpiForWindow(window)) {
                emulator_screen::release(window);
                crate::log::info(&format!("window left as it is: class={class} fills its screen by itself, Aster's fitted picture released"));
                m = info.rcMonitor;
            }
            if game && !session.changed.contains_key(&handle) {
                let fullscreen = unframed && fit_flags(bounds, m, false).is_none();
                if attempts.restoring_fullscreen(std::time::Instant::now(), fullscreen) { return false; }
            }
            // A DPI and a display broadcast often describe the same change. A fresh
            // budget belongs to a new display configuration, not each broadcast.
            attempts.select_target(DisplayTarget { monitor: monitor as isize, bounds: [m.left, m.top, m.right, m.bottom],
                dpi: windows_sys::Win32::UI::HiDpi::GetDpiForWindow(window) });
            attempts.rested(std::time::Instant::now());
            if attempts.count >= MAX_FRAME_ATTEMPTS { return false; }
            let Some(flags) = fit_flags(bounds, m, style_changed || extended_changed) else { return false; };
            let mut client = Default::default();
            let mut origin = POINT::default();
            let mut end = POINT::default();
            // Use the same border test as the curtain, even if the client area already fills the monitor.
            if (!game || (!extended_changed && style as u32 & (windows_sys::Win32::UI::WindowsAndMessaging::WS_CAPTION | windows_sys::Win32::UI::WindowsAndMessaging::WS_THICKFRAME) == 0))
                && GetClientRect(window, &mut client) != 0 && ClientToScreen(window, &mut origin) != 0 {
                end.x = client.right;
                end.y = client.bottom;
                if ClientToScreen(window, &mut end) != 0 {
                    let area = RECT { left: origin.x, top: origin.y, right: end.x, bottom: end.y };
                    let fits = if game {
                        crate::launch_curtain::covers_output(&area, &m, windows_sys::Win32::UI::HiDpi::GetDpiForWindow(window))
                    } else {
                        fit_flags(area, m, false).is_none()
                    };
                    if fits { return false; }
                }
            }
            if GetWindowPlacement(window, &mut placement) == 0 || WindowId::read(window) != Some(id) { return false; }
            if app_request && (!GetWindow(window, GW_OWNER).is_null()
                || GetWindowLongPtrW(window, GWL_STYLE) != style || GetWindowLongPtrW(window, GWL_EXSTYLE) != ex_style) {
                return false;
            }
            attempts.count += 1;
            attempts.last = Some(std::time::Instant::now());
            if style_changed && !write_frame_style(window, GWL_STYLE, style & !frame_mask) {
                return false;
            }
            if extended_changed && !write_frame_style(window, GWL_EXSTYLE, ex_style & !EDGE_STYLES) {
                if style_changed { SetWindowLongPtrW(window, GWL_STYLE, style); }
                return false;
            }
            if SetWindowPos(window, null_mut(), m.left, m.top, m.right - m.left, m.bottom - m.top, flags) == 0 {
                if style_changed { SetWindowLongPtrW(window, GWL_STYLE, style); }
                if extended_changed { SetWindowLongPtrW(window, GWL_EXSTYLE, ex_style); }
                return false;
            }
            crate::log::info(&format!("window reshaped: class={class} game={game} frame_removed={} from {}x{} to {}x{} at {},{}{}",
                style_changed || extended_changed, bounds.right - bounds.left, bounds.bottom - bounds.top,
                m.right - m.left, m.bottom - m.top, m.left, m.top, if fitted.is_some() { " (fitted on black)" } else { "" }));
        }
        session.changed.entry(handle).or_insert(Frame { id, game, style, ex_style, placement });
        true
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{io::Write, process::{Command, Stdio}};
        use windows_sys::Win32::{System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, UnregisterClassW, WNDCLASSW, WS_POPUP,
        }};

        #[test]
        fn package_waiters_join_instead_of_reopening_and_recheck_their_ticket() {
            use super::super::join_package;
            use std::sync::{Mutex, atomic::{AtomicBool, Ordering}, mpsc};
            let gate = Mutex::new(());
            let owner = gate.lock().unwrap();
            let current = AtomicBool::new(true);
            let (tx, rx) = mpsc::channel();
            std::thread::scope(|s| {
                let stale = s.spawn(|| {
                    tx.send(()).unwrap();
                    join_package(&gate, || current.load(Ordering::Acquire), || Ok(41))
                });
                let fresh = s.spawn(|| join_package(&gate, || true, || Ok(42)));
                rx.recv().unwrap();
                assert!(!stale.is_finished() && !fresh.is_finished());
                current.store(false, Ordering::Release);
                drop(owner);
                assert_eq!(stale.join().unwrap(), Ok(None));
                assert_eq!(fresh.join().unwrap(), Ok(Some(42)));
            });
        }

        #[test]
        fn mode_change_recovers_poison_without_waiting_on_an_active_change() {
            let lock = Mutex::new(());
            let panic = std::panic::catch_unwind(|| {
                let _guard = super::super::try_mode_change(&lock).unwrap();
                panic!("poison test mutex");
            });
            assert!(panic.is_err());
            let guard = super::super::try_mode_change(&lock).unwrap();
            assert!(super::super::try_mode_change(&lock).is_none());
            drop(guard);
            assert!(super::super::try_mode_change(&lock).is_some());
        }

        #[test]
        #[ignore = "worker process for the isolated shell recovery test"]
        fn fixture_shell_watcher() {
            watch_parent();
        }


        #[test]
        fn guardian_restores_the_recorded_window_after_pipe_loss_and_respects_clear() {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            };
            unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                let class_name = windows_sys::core::w!("Shell_SecondaryTrayWnd");
                let class = WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: instance,
                    lpszClassName: class_name, ..Default::default() };
                assert_ne!(RegisterClassW(&class), 0);
                let window = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, class_name, std::ptr::null(),
                    WS_POPUP, -30000, -30000, 1, 1, null_mut(), null_mut(), instance, std::ptr::null());
                assert!(!window.is_null());
                for clear in [true, false] {
                    let mut child = Command::new(std::env::current_exe().unwrap())
                        .args(["--ignored", "fixture_shell_watcher", "--test-threads=1"])
                        .stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
                    let pipe = child.stdin.as_mut().unwrap();
                    writeln!(pipe, "{} {}", window as isize, std::process::id()).unwrap();
                    if clear { writeln!(pipe, "clear").unwrap(); }
                    drop(child.stdin.take());
                    assert!(child.wait().unwrap().success());
                    let mut msg: MSG = std::mem::zeroed();
                    while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    assert_eq!(IsWindowVisible(window) != 0, !clear);
                }
                DestroyWindow(window);
                UnregisterClassW(class_name, instance);
            }
        }

    }
}
