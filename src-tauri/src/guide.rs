use tauri::AppHandle;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering as AtomicOrdering};

#[path = "guide_gesture.rs"]
mod guide_gesture;
#[path = "guide_pad_state.rs"]
mod guide_pad_state;
#[cfg(any(windows, test))]
#[path = "guide_call.rs"]
mod guide_call;

static PAD_KIND: AtomicU8 = AtomicU8::new(0);
static PAD_CONNECTED: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static INPUT_AVAILABLE: AtomicBool = AtomicBool::new(false);

#[tauri::command]
pub(crate) fn guide_set_input_available(webview: tauri::Webview, available: bool) {
    #[cfg(windows)]
    if webview.label() == "main" { INPUT_AVAILABLE.store(available, AtomicOrdering::Release); }
    #[cfg(not(windows))]
    let _ = (webview, available);
}

#[cfg(windows)]
fn input_available() -> bool {
    INPUT_AVAILABLE.load(AtomicOrdering::Acquire)
}
#[cfg(windows)]
static SDL_PAD_CONNECTED: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static PHYSICAL_DUALSENSE: AtomicBool = AtomicBool::new(false);

/// Andrea, 14 Dec: the DualSense light bar follows Aster's accent colour, in Aster only. `0x01RRGGBB`; 0 = none yet.
static PAD_LIGHT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Andrea, 14 Dec: a short touch of haptics on the side the interface moved to. One pending cue; 0 = none.
static PAD_HAPTIC: AtomicU8 = AtomicU8::new(0);
/// The light a DualSense goes back to while a game is in front: the pad's usual dim blue.
const GAME_LIGHT: u32 = 0x0100_0040;

#[tauri::command]
pub fn pad_light(color: String) {
    let hex = color.trim().trim_start_matches('#');
    if hex.len() != 6 { return; }
    if let Ok(rgb) = u32::from_str_radix(hex, 16) { PAD_LIGHT.store(0x0100_0000 | rgb, std::sync::atomic::Ordering::Release); }
}

/// Andrea, 14 Dec: the window manager asks «spegnere il controller?»; a yes is carried out by the pad thread.
static PAD_POWER_OFF: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A (Resume) and B (Back) must be released before we give the game focus.
/// SDL publishes the last held sample here, zero on release. The timeout
/// only matters if the controller stops delivering reports.
static RETURN_BUTTON_SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(crate) fn uptime_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}
fn return_button_held() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_RETURN, VK_SPACE, VK_ESCAPE, VK_BACK, VK_LBUTTON, VK_XBUTTON1};
        if [VK_RETURN, VK_SPACE, VK_ESCAPE, VK_BACK, VK_LBUTTON, VK_XBUTTON1]
            .into_iter().any(|key| unsafe { GetAsyncKeyState(i32::from(key)) } < 0) { return true; }
    }
    let seen = RETURN_BUTTON_SEEN.load(std::sync::atomic::Ordering::Acquire);
    recent_return_button(seen, uptime_ms())
}

fn recent_return_button(seen: u64, now: u64) -> bool {
    seen != 0 && now.saturating_sub(seen) < 120
}

#[cfg(windows)]
pub(crate) async fn wait_for_release() {
    // A disconnected or stuck pad must never trap the player in the menu.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
    while return_button_held() && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(8)).await;
    }
}

#[cfg(windows)]
pub(crate) async fn resume_after_release(app: &AppHandle, id: &str) -> bool {
    use tauri::Manager;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    if !return_button_held() { return true; }
    let foreground = unsafe { GetForegroundWindow() } as isize;
    let session = || app.state::<crate::store::AppState>().running.lock()
        .unwrap_or_else(|e| e.into_inner()).iter().find(|r| r.id == id).map(|r| r.started_at);
    let Some(started) = session() else { return false; };
    wait_for_release().await;
    // Do not steal focus after Alt+Tab, or resume a replacement session.
    foreground != 0 && unsafe { GetForegroundWindow() } as isize == foreground && session() == Some(started)
}

#[test]
fn return_button_release_is_immediate_and_stale_samples_expire() {
    assert!(!recent_return_button(0, 100));
    assert!(recent_return_button(100, 100));
    assert!(recent_return_button(100, 219));
    assert!(!recent_return_button(100, 220));
}

/// Andrea, 14 Dec: «se non ci riesce a spegnerlo, non mettere l'opzione». Whether the pad in use has a
/// wireless link the PC can end, kept current by the pad thread.
static PAD_CAN_POWER_OFF: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[tauri::command]
pub fn pad_can_power_off() -> Option<u32> {
    let id = PAD_CAN_POWER_OFF.load(std::sync::atomic::Ordering::Acquire);
    (id != 0).then_some(id)
}

#[tauri::command]
pub fn pad_power_off(id: u32) -> bool {
    use std::sync::atomic::Ordering;
    id != 0 && PAD_CAN_POWER_OFF.load(Ordering::Acquire) == id
        && PAD_POWER_OFF.compare_exchange(0, id, Ordering::AcqRel, Ordering::Acquire).is_ok()
}

#[tauri::command]
pub fn pad_haptic(direction: String) {
    let cue = match direction.as_str() { "left" => 1, "right" => 2, "up" => 3, "down" => 4, "tabLeft" => 5, "tabRight" => 6,
        "select" => 7, "back" => 8, "edge" => 9, "press" => 10,
        // Andrea, 14 Dec: «mancano effetti aptici per un sacco di azioni»: the sounds of a panel or a menu that
        // opens and closes, a switch, a success and a launch are felt too.
        "open" => 11, "close" => 12, "menuOpen" => 13, "menuClose" => 14, "toggle" => 15, "success" => 16, "launch" => 17,
        _ => return };
    PAD_HAPTIC.store(cue, std::sync::atomic::Ordering::Release);
}
#[cfg(windows)]
static PAD_STATE: std::sync::LazyLock<std::sync::Mutex<guide_pad_state::PadState>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(guide_pad_state::PadState::default()));

#[tauri::command]
pub fn guide_pad_state() -> guide_pad_state::PadState {
    #[cfg(windows)]
    { PAD_STATE.lock().unwrap().clone() }
    #[cfg(not(windows))]
    { guide_pad_state::PadState::default() }
}

#[derive(Clone)]
pub(crate) struct ConnectedPad {
    pub(crate) guid: Option<[u8; 16]>,
    pub(crate) sdl_name: Option<String>,
    pub(crate) sdl_player: Option<u32>,
    /// The XInput slot (0-3) of an Xbox-family pad, which emulators that read XInput address it by.
    pub(crate) xinput_slot: Option<u32>,
}

/// SDL inventory of physical pads in connection order.
#[cfg(windows)]
static CONNECTED_PADS: std::sync::Mutex<Vec<ConnectedPad>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn connected_pads() -> Vec<ConnectedPad> {
    #[cfg(windows)]
    { CONNECTED_PADS.lock().map(|pads| pads.clone()).unwrap_or_default() }
    #[cfg(not(windows))]
    { Vec::new() }
}

/// The SDL GUID of the pad the player used last, among the connected ones.
#[cfg(windows)]
static ACTIVE_PAD_GUID: std::sync::Mutex<Option<[u8; 16]>> = std::sync::Mutex::new(None);

/// Connected pads in connection order: every emulator gets the same players. Andrea, 17 Dec: the first pad
/// connected is player 1, the next one player 2; when player 1 goes away, the others move up; a game started
/// with one pad has it as player 1, whatever it is.
pub(crate) fn connected_pad_guids() -> Vec<[u8; 16]> {
    connected_pads().into_iter().filter_map(|pad| pad.guid).collect()
}

#[cfg(windows)]
pub(crate) fn sdl_pad_connected() -> bool {
    SDL_PAD_CONNECTED.load(AtomicOrdering::Acquire)
}

#[cfg(windows)]
pub(crate) fn physical_dualsense_connected() -> bool {
    PHYSICAL_DUALSENSE.load(AtomicOrdering::Acquire)
}

#[cfg(windows)]
pub(crate) fn gamepad_connected() -> bool {
    PAD_CONNECTED.load(AtomicOrdering::Acquire)
}

#[tauri::command]
pub fn guide_pad_family() -> Option<&'static str> {
    match PAD_KIND.load(AtomicOrdering::Acquire) {
        1 => Some("xbox"),
        4..=6 => Some("playstation"),
        _ => None,
    }
}

#[tauri::command]
pub fn guide_pad_model() -> Option<&'static str> {
    match PAD_KIND.load(AtomicOrdering::Acquire) {
        4 => Some("dualshock3"),
        5 => Some("dualshock4"),
        6 => Some("dualsense"),
        _ => None,
    }
}

fn sony_hid_model(vendor: u32, product: u32, page: u16, usage: u16) -> u8 {
    if vendor != 0x054c || page != 1 || !matches!(usage, 4 | 5) { return 0; }
    match product {
        0x0268 => 4,
        0x05c4 | 0x09cc | 0x0ba0 => 5,
        0x0ce6 | 0x0df2 | 0x0e5f => 6,
        _ => 0,
    }
}

fn sdl_pad_kind(actual: i32, mapped: i32) -> u8 {
    // SDL_GAMEPAD_TYPE_PS3 through PS5, Xbox 360 and Xbox One.
    if matches!(actual, 4..=6) { actual as u8 }
    else if matches!(mapped, 4..=6) { mapped as u8 }
    else if matches!(actual, 2..=3) || matches!(mapped, 2..=3) { 1 }
    else { 0 }
}

#[cfg(windows)]
fn raw_sony_model() -> u8 {
    use windows_sys::Win32::UI::Input::{GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RIDI_DEVICEINFO, RID_DEVICE_INFO, RIM_TYPEHID};
    let size = std::mem::size_of::<RAWINPUTDEVICELIST>() as u32;
    let mut count = 0;
    unsafe {
        if GetRawInputDeviceList(std::ptr::null_mut(), &mut count, size) == u32::MAX || count == 0 { return 0; }
        let mut devices = vec![RAWINPUTDEVICELIST::default(); count as usize];
        let found = GetRawInputDeviceList(devices.as_mut_ptr(), &mut count, size);
        if found == u32::MAX { return 0; }
        devices.iter().take(found as usize).filter(|dev| dev.dwType == RIM_TYPEHID).map(|dev| {
            let mut bytes = std::mem::size_of::<RID_DEVICE_INFO>() as u32;
            let mut info = RID_DEVICE_INFO { cbSize: bytes, ..Default::default() };
            if GetRawInputDeviceInfoW(dev.hDevice, RIDI_DEVICEINFO, (&mut info as *mut RID_DEVICE_INFO).cast(), &mut bytes) == u32::MAX { return 0; }
            let hid = info.Anonymous.hid;
            // Gamepad/joystick collections only. Avoid Sony audio, keyboard and touchpad interfaces.
            sony_hid_model(hid.dwVendorId, hid.dwProductId, hid.usUsagePage, hid.usUsage)
        }).max().unwrap_or(0)
    }
}


#[cfg(windows)]
mod native {
    use std::collections::HashMap;
    use std::ffi::{c_char, c_int, c_void, CStr};
    use std::os::windows::ffi::OsStrExt;
    use std::sync::{atomic::{AtomicU32, Ordering}, Mutex};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use crate::app_controller::{AppController, Scope};
    use crate::external_keyboard::{self, KeyboardPad, Origin};
    use crate::pad_battery::{live_power, sdl_power, xinput_slot, BatteryReader};
    use super::guide_call::{Action as CallAction, Buttons as CallButtons, CallInput, Target as CallTarget};
    use super::guide_pad_state::{active_press, PadEdges, PadIdentity, PadState};
    use tauri::{AppHandle, Emitter, Manager};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::{
        Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK},
        Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
            SetForegroundWindow, SetWindowPos, ShowWindow, GWL_EXSTYLE, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
            SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, SW_SHOWMINNOACTIVE, WS_EX_TOPMOST},
    };
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    #[derive(Default)]
    struct ForegroundGame {
        checked: Option<(HWND, Instant, Option<crate::audio_devices::GameProcess>)>,
    }

    impl ForegroundGame {
        fn sample(&mut self, now: Instant, window: HWND, enabled: bool,
            confirmed: impl FnOnce() -> Option<crate::audio_devices::GameProcess>) -> Option<crate::audio_devices::GameProcess> {
            if !enabled || window.is_null() {
                self.checked = None;
                return None;
            }
            if let Some((previous, at, game)) = self.checked {
                if previous == window && now.duration_since(at) < Duration::from_millis(150) {
                    return game;
                }
            }
            let game = confirmed();
            self.checked = Some((window, now, game));
            game
        }
    }

    /// What the pad did while the Control Center was open: each press with the program in front (up to 500 per opening), then a summary when it closes.
    #[derive(Default)]
    struct PanelInputLog { since: Option<Instant>, last: u32, presses: u32, elsewhere: u32, logged: u32, game: String }

    fn pid_exe(pid: u32) -> String {
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        if pid == std::process::id() { return "Aster".into(); }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() { return format!("pid {pid}"); }
        let path = crate::launcher::exe_from_handle(handle);
        unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
        path.and_then(|path| std::path::Path::new(&path).file_name().map(|name| name.to_string_lossy().into_owned()))
            .unwrap_or_else(|| format!("pid {pid}"))
    }

    fn button_name(button: u32) -> String {
        ["A", "B", "X", "Y", "View", "Home", "Menu", "left stick", "right stick", "LB", "RB", "up", "down", "left", "right"]
            .get(button as usize).map_or_else(|| format!("button {button}"), |name| (*name).to_owned())
    }

    impl PanelInputLog {
        fn open(&self) -> bool { self.since.is_some() }

        fn sample(&mut self, now: Instant, panel_open: bool, buttons: u32, foreground: HWND) {
            let pid = window_pid(foreground);
            let Some(since) = self.since else {
                // What was in front when the panel was asked for is the game being played.
                self.game = PRESENTATION.lock().ok().and_then(|state| state.map(|request| request.previous_pid)).map(pid_exe).unwrap_or_else(|| pid_exe(pid));
                *self = Self { since: Some(now), last: buttons, game: std::mem::take(&mut self.game), ..Self::default() };
                crate::log::panel_input(&format!("Control Center input: opened over {}, in front now: {}", self.game, pid_exe(pid)));
                return;
            };
            if !panel_open {
                crate::log::panel_input(&format!("Control Center input: closed after {} ms, {} presses, {} of them with another program in front",
                    now.duration_since(since).as_millis(), self.presses, self.elsewhere));
                *self = Self::default();
                return;
            }
            let fresh = buttons & !self.last;
            self.last = buttons;
            for button in (0..32).filter(|button| fresh & (1 << button) != 0) {
                self.presses += 1;
                let in_front = pid_exe(pid);
                if pid != std::process::id() { self.elsewhere += 1; }
                if self.logged < 500 {
                    self.logged += 1;
                    crate::log::panel_input(&format!("Control Center input: {} pressed, in front: {in_front}, game behind: {}", button_name(button), self.game));
                }
            }
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Phase { Waiting, Visible, Returning }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum LoginSurface { Window, Child(&'static str) }

    fn login_surface(foreground: HWND) -> Option<LoginSurface> {
        if crate::login_window::owns(foreground) { Some(LoginSurface::Window) }
        else if crate::amazon_games::signin::owns(foreground) { Some(LoginSurface::Child("amazon-games-login")) }
        else if crate::artwork_account::owns(foreground) { Some(LoginSurface::Child("artwork-provider-account")) }
        else { None }
    }

    impl LoginSurface {
        fn suspend(self, app: &AppHandle, foreground: HWND) -> bool {
            if login_surface(foreground) != Some(self) { return false; }
            match self {
                Self::Window => unsafe { ShowWindow(foreground, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE) != 0 },
                Self::Child(label) => app.get_webview(label).is_some_and(|child| child.hide().is_ok()),
            }
        }

        fn resume(self, app: &AppHandle, original: HWND, focus: bool) -> bool {
            if login_surface(original) != Some(self) { return true; }
            match self {
                Self::Window => unsafe {
                    ShowWindow(original, SW_SHOWNOACTIVATE);
                    !focus || GetForegroundWindow() == original || SetForegroundWindow(original) != 0
                },
                Self::Child(label) => app.get_webview(label).is_none_or(|child| {
                    child.show().is_ok() && (!focus || child.set_focus().is_ok())
                }),
            }
        }
    }

    #[derive(Clone, Copy)]
    struct Presentation {
        id: u32,
        previous: isize,
        previous_pid: u32,
        login: Option<LoginSurface>,
        dashboard: bool,
        asked: Instant,
        retry_focus: bool,
        was_minimized: bool,
        cloaked: bool,
        detached: bool,
        surface: isize,
        previous_creation: Option<u64>,
        game: Option<crate::audio_devices::GameProcess>,
        hosted_full: bool,
        original_aspect: Option<f64>,
        selected_original: bool,
        releasing_dashboard: bool,
        activation: Option<(Instant, u32)>,
        phase: Phase,
    }

    pub(super) const PANEL_WINDOW: &str = "control-center";
    static PRESENTATION: Mutex<Option<Presentation>> = Mutex::new(None);

    /// Andrea, 14 Dec: «attenzione ai pulsanti che vengono mandati ai giochi dal pannello di controllo» — seen with
    /// Flycast, which reads the pad while it is not in front and has no setting against it. It is held still
    /// while the Control Center is over it and let go as the panel leaves. The process held; 0 = none.
    static FROZEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtSuspendProcess(process: windows_sys::Win32::Foundation::HANDLE) -> i32;
        fn NtResumeProcess(process: windows_sys::Win32::Foundation::HANDLE) -> i32;
    }
    const PROCESS_SUSPEND_RESUME: u32 = 0x0800;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    /// Emulators that take the pad from behind another window and cannot be told not to.
    pub(super) fn reads_pad_from_behind(executable: &str) -> bool {
        executable.rsplit(['\\', '/']).next().is_some_and(|name| name.eq_ignore_ascii_case("flycast.exe"))
    }

    fn is_protected_process(executable: &str) -> bool {
        let Some(name) = executable.rsplit(['\\', '/']).next() else { return true };
        matches!(
            name.to_ascii_lowercase().as_str(),
            "aster.exe"
                | "losslessscaling.exe"
                | "explorer.exe"
                | "dwm.exe"
                | "csrss.exe"
                | "steam.exe"
                | "steamwebhelper.exe"
                | "discord.exe"
                | "applicationframehost.exe"
        )
    }

    /// Skip `NtSuspendProcess` when a kernel anti-cheat is active so Aster never
    /// interferes with online matches or triggers anti-cheat warnings.
    fn anti_cheat_running() -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        };
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return false;
        }
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        if unsafe { Process32FirstW(snap, &mut entry) } != 0 {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
                if name.starts_with("easyanticheat")
                    || name.starts_with("beservice")
                    || name.starts_with("bedaisy")
                    || name == "vgc.exe"
                    || name == "vgtray.exe"
                    || name.starts_with("faceit")
                    || name.starts_with("gamemon")
                    || name == "eaanticheat.gameservice.exe"
                {
                    found = true;
                    break;
                }
                if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                    break;
                }
            }
        }
        unsafe { CloseHandle(snap) };
        found
    }

    fn freeze_under_panel(window: HWND, is_game: bool) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW};
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        if pid == 0 || pid == std::process::id() || FROZEN.load(std::sync::atomic::Ordering::Acquire) != 0 { return; }
        unsafe {
            let process = OpenProcess(PROCESS_SUSPEND_RESUME | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() { return; }
            let mut path = [0u16; 1024];
            let mut length = path.len() as u32;
            let named = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) != 0;
            if named {
                let exe = String::from_utf16_lossy(&path[..length as usize]);
                let allow_pause = reads_pad_from_behind(&exe) || (is_game && !anti_cheat_running());
                if !is_protected_process(&exe) && allow_pause && NtSuspendProcess(process) >= 0 {
                    FROZEN.store(pid, std::sync::atomic::Ordering::Release);
                    let short = exe.rsplit(['\\', '/']).next().unwrap_or(&exe);
                    crate::log::info(&format!("Control Center: paused {short} (pid={pid}) while panel is over it"));
                }
            }
            CloseHandle(process);
        }
    }

    pub(super) fn thaw_under_panel() {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::OpenProcess;
        let pid = FROZEN.swap(0, std::sync::atomic::Ordering::AcqRel);
        if pid == 0 { return; }
        unsafe {
            let process = OpenProcess(PROCESS_SUSPEND_RESUME, 0, pid);
            if process.is_null() { return; }
            let resumed = NtResumeProcess(process) >= 0;
            CloseHandle(process);
            crate::log::info(if resumed { "Control Center: resumed game under panel" } else { "Control Center: could not resume game under panel" });
        }
    }
    static NEXT_ID: AtomicU32 = AtomicU32::new(0);
    pub fn presented() -> bool {
        PRESENTATION.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    /// The panel still owns the screen: presented, and not already handing it back to a chosen window.
    pub fn covers_screen() -> bool {
        PRESENTATION.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|p| !p.releasing_dashboard)
    }

    pub(crate) fn detached_panel_in_front(hwnd: HWND) -> bool {
        !hwnd.is_null() && PRESENTATION.lock().unwrap_or_else(|e| e.into_inner())
            .is_some_and(|p| p.phase == Phase::Visible && p.detached && p.surface == hwnd as isize)
    }

    /// The window of another program that Aster was brought in front of, while it still is.
    pub fn presented_window() -> Option<isize> {
        PRESENTATION.lock().unwrap().filter(|item| item.phase != Phase::Returning && item.login.is_none()).map(|item| item.previous)
    }

    // Windows also counts controller reports (including the neutral report of
    // the virtual Xbox pad when Home closes its gate) as user input. A Home
    // handoff must stop only for keyboard or mouse input that no pad activity
    // explains. GetTickCount domain; 0 means never.
    static PAD_ACTIVE_TICK: AtomicU32 = AtomicU32::new(0);
    static ACCEPTED_INPUT: AtomicU32 = AtomicU32::new(0);
    // Andrea's 17 Dec tests: Windows stamped the input 140, 265 and 453 ms after the last pad change Aster had
    // seen, and each Home over a Store game was dropped. A console is played with the pad; a keyboard or mouse
    // touch within this time of pad use is not told apart.
    const PAD_INPUT_WINDOW_MS: u32 = 600;

    pub(crate) fn note_pad_activity() {
        let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() };
        PAD_ACTIVE_TICK.store(now.max(1), Ordering::Release);
    }

    fn explained_by_pad(input: u32, pad: u32) -> bool {
        pad != 0 && (input.wrapping_sub(pad) as i32).unsigned_abs() <= PAD_INPUT_WINDOW_MS
    }

    fn user_input(raw: u32, accepted: u32, pad: u32) -> u32 {
        if raw == accepted || (accepted != 0 && explained_by_pad(raw, pad)) { accepted } else { raw }
    }

    #[test]
    fn pad_reports_do_not_count_as_user_input() {
        assert_eq!(user_input(500, 0, 0), 500);
        // A pad report right after the baseline keeps the baseline.
        assert_eq!(user_input(1_040, 1_000, 1_035), 1_000);
        assert_eq!(user_input(1_040, 1_000, 1_100), 1_000);
        // Keyboard or mouse input with the pad idle replaces it.
        assert_eq!(user_input(5_000, 1_000, 1_035), 5_000);
        assert_eq!(user_input(1_040, 1_000, 0), 1_040);
        // Tick wrap-around.
        assert_eq!(user_input(20, u32::MAX - 30, u32::MAX - 10), u32::MAX - 30);
    }

    pub(super) fn last_user_input() -> Option<u32> {
        let mut input = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        if unsafe { GetLastInputInfo(&mut input) } == 0 { return None; }
        let accepted = ACCEPTED_INPUT.load(Ordering::Acquire);
        let value = user_input(input.dwTime, accepted, PAD_ACTIVE_TICK.load(Ordering::Acquire));
        if value != accepted { ACCEPTED_INPUT.store(value, Ordering::Release); }
        Some(value)
    }

    // Main thread only. The first focus request precedes the exclusive game's
    // display change. Repair WebView focus only inside this same visible popup.
    pub(super) fn focus_opaque_popup(app: &AppHandle, id: u32, reactivate: bool) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetWindow, GA_ROOT, GW_OWNER};
        let current = || {
            let state = *PRESENTATION.lock().unwrap();
            state.filter(|p| p.id == id && p.phase == Phase::Visible && p.detached
                && !p.dashboard && p.login.is_none())
        };
        let Some(p) = current() else { return false };
        let Some((at, input)) = p.activation else { return false };
        let hwnd = p.surface as HWND;
        let old = p.previous as HWND;
        let Some(created) = p.previous_creation else { return false };
        if hwnd.is_null() || old.is_null() || hwnd == old || p.previous_pid == 0
            || window_pid(old) != p.previous_pid || unsafe { IsIconic(old) } == 0
            || crate::launch_curtain::live_process_creation(p.previous_pid) != Some(created)
            || !same_hosted_game(p, old) { return false; }
        let Some(view) = app.get_webview(PANEL_WINDOW) else { return false };
        let parent = view.window();
        if parent.label() != PANEL_WINDOW || !parent.hwnd().is_ok_and(|h| h.0 == hwnd) { return false; }
        let valid = || {
            if !super::input_available() || at.elapsed() >= Duration::from_millis(800)
                || last_user_input() != Some(input) || window_pid(old) != p.previous_pid
                || window_pid(hwnd) != std::process::id() { return false; }
            let owner = unsafe { GetWindow(hwnd, GW_OWNER) };
            if !owner.is_null() && (window_pid(owner) != std::process::id()
                || !app.get_window("main").and_then(|w| w.hwnd().ok()).is_some_and(|h| h.0 == owner)) {
                return false;
            }
            (unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 && IsIconic(old) != 0
                && GetAncestor(hwnd, GA_ROOT) == hwnd })
                && current().is_some_and(|now| now.surface == p.surface && now.previous == p.previous
                    && now.activation == p.activation && now.previous_pid == p.previous_pid
                    && now.previous_creation == p.previous_creation)
        };
        if !valid() { return false; }
        if reactivate {
            // No foreground transfer from another application, even if it did not
            // produce a new LastInputInfo timestamp. Recheck after synchronous focus events.
            let front = unsafe { GetForegroundWindow() };
            if !front.is_null() && front != old { return false; }
            unsafe { SetForegroundWindow(hwnd) };
            if !valid() || !parent.hwnd().is_ok_and(|h| h.0 == hwnd) { return false; }
        }
        if unsafe { GetForegroundWindow() } != hwnd { return false; }
        // Do not hold PRESENTATION across Wry dispatch: focus can synchronously re-enter us.
        let ok = view.set_focus().is_ok();
        crate::log::info(&format!("Control Center WebView focus {id}: reactivated={reactivate} requested={ok}"));
        ok
    }

    // Some exclusive games minimize asynchronously on losing activation and Windows then
    // activates the next ordinary window, even though the guide just became foreground.
    fn finish_exclusive_activation(app: AppHandle, pending: Presentation) {
        let Some(input) = pending.activation.map(|(_, input)| input).or_else(last_user_input) else { return };
        tauri::async_runtime::spawn(async move {
            for _ in 0..12 {
                tokio::time::sleep(Duration::from_millis(65)).await;
                let keep_watching = super::on_main(app.clone(), move |app| {
                    let visible = PRESENTATION.lock().unwrap().is_some_and(|p| p.id == pending.id && p.phase == Phase::Visible);
                    if !visible || last_user_input() != Some(input) { return false; }
                    let previous = pending.previous as HWND;
                    if window_pid(previous) != pending.previous_pid { return false; }
                    if pending.dashboard && !pending.detached {
                        repair_dashboard_order(pending.id);
                    }
                    if pending.detached && unsafe { IsIconic(previous) } != 0 {
                        // Same display mode: minimizing may never trigger WM_DISPLAYCHANGE.
                        static REFRESHED: AtomicU32 = AtomicU32::new(0);
                        if REFRESHED.swap(pending.id, Ordering::AcqRel) != pending.id { refresh_panel(app); }
                        let popup = pending.surface as HWND;
                        let front = unsafe { GetForegroundWindow() };
                        if front != popup {
                            // A third-party window ends this recovery, even without fresh input.
                            if front.is_null() || front == previous {
                                focus_opaque_popup(app, pending.id, true);
                            }
                            return false;
                        }
                    } else if unsafe { IsIconic(previous) } != 0 {
                        if let Some(window) = app.get_window("main") {
                            if let Ok(hwnd) = window.hwnd() {
                                if unsafe { GetForegroundWindow() } != hwnd.0 { crate::launcher::to_front(app); }
                            }
                        }
                    }
                    true
                }).await.unwrap_or(false);
                if !keep_watching { break; }
            }
        });
    }

    const SDL_INIT_GAMEPAD: u32 = 0x00002000;
    const SDL_GAMEPAD_BUTTON_BACK: c_int = 4;
    const SDL_GAMEPAD_BUTTON_GUIDE: c_int = 5;
    const SDL_GAMEPAD_BUTTON_START: c_int = 6;
    // SDL 3.2.26, from SOUTH through MISC6.
    const SDL_GAMEPAD_BUTTON_COUNT: c_int = 26;

    #[repr(C)]
    struct SdlGuid { data: [u8; 16] }

    #[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
    struct NavigationPad {
        id: u32,
        buttons: u32,
        axes: [i16; 6],
        youtube_back_held: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        panel_ticket: Option<u32>,
    }

    impl NavigationPad {
        fn new(id: u32, buttons: u32, axes: [i16; 6], youtube_back_held: bool, panel_ticket: Option<u32>) -> Self {
            // Clip neutral stick noise and round the rest to keep idle SDL samples off the IPC.
            let axes = axes.map(|value| {
                if value.unsigned_abs() < 3_000 { 0 } else { value / 128 * 128 }
            });
            Self { id, buttons, axes, youtube_back_held, panel_ticket }
        }
    }

    struct LivePad {
        handle: *mut c_void,
        guide_down: bool,
        identity: PadIdentity,
        xinput_slot: Option<u32>,
        edges: PadEdges,
        guid: Option<[u8; 16]>,
        sdl_name: Option<String>,
        youtube_back_held: u32,
        /// The light bar colour last sent to this pad (`PAD_LIGHT` form); 0 = none.
        light: u32,
    }

    /// How the PC can turn a pad off, when it can.
    enum PowerWay { Xinput(u32), Bluetooth(u64) }

    fn power_target(active: Option<u32>, mut physical: impl Iterator<Item = u32>) -> Option<u32> {
        if let Some(id) = active { return physical.find(|candidate| *candidate == id); }
        let only = physical.next()?;
        physical.next().is_none().then_some(only)
    }

    fn bluetooth_address(serial: &str) -> Option<u64> {
        let separated = serial.len() == 17;
        if !separated && serial.len() != 12 { return None; }
        let mut address = 0u64;
        for (i, b) in serial.bytes().enumerate() {
            if separated && i % 3 == 2 {
                if !matches!(b, b':' | b'-') || b != serial.as_bytes()[2] { return None; }
            } else {
                address = (address << 4) | u64::from((b as char).to_digit(16)?);
            }
        }
        (address != 0 && address != 0xffff_ffff_ffff).then_some(address)
    }

    #[test]
    fn power_only_targets_the_confirmed_physical_pad() {
        for ids in [[2, 7], [7, 2]] {
            assert_eq!(power_target(None, ids.into_iter()), None);
            assert_eq!(power_target(Some(7), ids.into_iter()), Some(7));
        }
        assert_eq!(power_target(Some(7), [2].into_iter()), None);
        assert_eq!(power_target(None, [2].into_iter()), Some(2));
        for sample in ["0123456789ab", "01:23:45:67:89:AB", "01-23-45-67-89-ab"] {
            assert_eq!(bluetooth_address(sample), Some(0x0123_4567_89ab));
        }
        for sample in ["", "0123456789ab?", "000000000000", "FFFFFFFFFFFF", "01-23:45:67:89:AB"] {
            assert_eq!(bluetooth_address(sample), None);
        }
    }

    unsafe fn xinput_library() -> *mut c_void {
        static HANDLE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *HANDLE.get_or_init(|| {
            let name: Vec<u16> = "xinput1_4.dll\0".encode_utf16().collect();
            LoadLibraryW(name.as_ptr()) as usize
        }) as *mut c_void
    }

    /// Whether XInput says the pad in this slot is wireless (`XINPUT_CAPS_WIRELESS`). A pad on a cable, and
    /// one on a receiver that presents itself as a wired pad (8BitDo), is not: turning it off does nothing.
    unsafe fn xinput_wireless(slot: u32) -> bool {
        let library = xinput_library();
        if library.is_null() { return false; }
        let Some(address) = GetProcAddress(library, c"XInputGetCapabilities".as_ptr().cast()) else { return false };
        let capabilities = std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn(u32, u32, *mut [u8; 20]) -> u32>(address);
        let mut data = [0u8; 20];
        capabilities(slot, 0, &mut data) == 0 && u16::from_le_bytes([data[2], data[3]]) & 0x0002 != 0
    }

    /// Turns a wireless Xbox pad off: `XInputPowerOffController`, export 103 of xinput1_4.dll.
    unsafe fn xinput_power_off(slot: u32) -> bool {
        let library = xinput_library();
        if library.is_null() { return false; }
        let Some(address) = GetProcAddress(library, 103usize as *const u8) else { return false };
        let power_off = std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn(u32) -> u32>(address);
        let code = power_off(slot);
        crate::log::info(&format!("pad: power method=xinput result={code}"));
        code == 0
    }

    /// Ends the Bluetooth link of the pad with this address, which turns a DualSense or DualShock 4 off.
    unsafe fn bluetooth_power_off(address: u64) -> bool {
        use windows_sys::Win32::{Foundation::CloseHandle, System::IO::DeviceIoControl};
        const IOCTL_BTH_DISCONNECT_DEVICE: u32 = 0x0041_000c;
        static HANDLE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let library = *HANDLE.get_or_init(|| {
            let name: Vec<u16> = "bluetoothapis.dll\0".encode_utf16().collect();
            LoadLibraryW(name.as_ptr()) as usize
        }) as *mut c_void;
        if library.is_null() { return false; }
        macro_rules! export { ($name:literal, $signature:ty) => {{
            let Some(address) = GetProcAddress(library, concat!($name, "\0").as_ptr()) else { return false };
            std::mem::transmute::<unsafe extern "system" fn() -> isize, $signature>(address)
        }}; }
        let first = export!("BluetoothFindFirstRadio", unsafe extern "system" fn(*const u32, *mut *mut c_void) -> *mut c_void);
        let next = export!("BluetoothFindNextRadio", unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32);
        let close = export!("BluetoothFindRadioClose", unsafe extern "system" fn(*mut c_void) -> i32);
        let size = 4u32;
        let mut radio = std::ptr::null_mut();
        let find = first(&size, &mut radio);
        if find.is_null() { return false; }
        let mut done = false;
        loop {
            let mut returned = 0;
            let bytes = address.to_le_bytes();
            done |= DeviceIoControl(radio, IOCTL_BTH_DISCONNECT_DEVICE, bytes.as_ptr().cast(), 8, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut()) != 0;
            if !done {
                let error = windows_sys::Win32::Foundation::GetLastError();
                crate::log::info(&format!("pad: power method=bluetooth error={error}"));
            }
            CloseHandle(radio);
            if done || next(find, &mut radio) == 0 { break; }
        }
        close(find);
        done
    }

    unsafe fn pad_name(reader: Option<unsafe extern "C" fn(u32) -> *const c_char>, id: u32) -> Option<String> {
        let name = reader?(id);
        if name.is_null() { return None; }
        let name = CStr::from_ptr(name).to_string_lossy();
        let name = name.trim();
        (!name.is_empty()).then(|| name.to_owned())
    }

    pub fn start(app: AppHandle) {
        unsafe {
            let resource = app.path().resource_dir().ok().map(|path| path.join("SDL3.dll"));
            let dll = resource.filter(|path| path.is_file()).or_else(|| {
                std::env::current_exe().ok().and_then(|path| Some(path.parent()?.join("SDL3.dll")))
            });
            let Some(dll) = dll else { return };
            let wide: Vec<u16> = dll.as_os_str().encode_wide().chain(Some(0)).collect();
            let library = LoadLibraryW(wide.as_ptr());
            if library.is_null() {
                crate::log::warn("SDL3.dll unavailable; using foreground gamepad input");
                return;
            }
            macro_rules! symbol {
                ($name:literal, $signature:ty, optional) => {{
                    GetProcAddress(library, concat!($name, "\0").as_ptr()).map(|address|
                        std::mem::transmute::<unsafe extern "system" fn() -> isize, $signature>(address))
                }};
                ($name:literal, $signature:ty) => {{
                    let address = GetProcAddress(library, concat!($name, "\0").as_ptr());
                    let Some(address) = address else {
                        crate::log::warn(concat!("Home input unavailable: missing SDL export ", $name));
                        return;
                    };
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $signature>(address)
                }};
            }
            let hint = symbol!("SDL_SetHint", unsafe extern "C" fn(*const u8, *const u8) -> bool);
            let init = symbol!("SDL_Init", unsafe extern "C" fn(u32) -> bool);
            let devices = symbol!("SDL_GetGamepads", unsafe extern "C" fn(*mut c_int) -> *mut u32);
            let actual_type = symbol!("SDL_GetRealGamepadTypeForID", unsafe extern "C" fn(u32) -> c_int);
            let mapped_type = symbol!("SDL_GetGamepadTypeForID", unsafe extern "C" fn(u32) -> c_int);
            let open = symbol!("SDL_OpenGamepad", unsafe extern "C" fn(u32) -> *mut c_void);
            let close = symbol!("SDL_CloseGamepad", unsafe extern "C" fn(*mut c_void));
            let update = symbol!("SDL_UpdateGamepads", unsafe extern "C" fn());
            let pressed = symbol!("SDL_GetGamepadButton", unsafe extern "C" fn(*mut c_void, c_int) -> bool);
            let axis = symbol!("SDL_GetGamepadAxis", crate::app_controller::AxisReader);
            let free = symbol!("SDL_free", unsafe extern "C" fn(*mut c_void));
            let gamepad_events = symbol!("SDL_SetGamepadEventsEnabled", unsafe extern "C" fn(bool));
            let joystick_events = symbol!("SDL_SetJoystickEventsEnabled", unsafe extern "C" fn(bool));
            let joystick_name = symbol!("SDL_GetJoystickNameForID", unsafe extern "C" fn(u32) -> *const c_char, optional);
            let gamepad_name = symbol!("SDL_GetGamepadNameForID", unsafe extern "C" fn(u32) -> *const c_char, optional);
            let pad_vendor = symbol!("SDL_GetGamepadVendorForID", unsafe extern "C" fn(u32) -> u16, optional);
            let pad_product = symbol!("SDL_GetGamepadProductForID", unsafe extern "C" fn(u32) -> u16, optional);
            let joystick_virtual = symbol!("SDL_IsJoystickVirtual", unsafe extern "C" fn(u32) -> bool, optional);
            let pad_guid = symbol!("SDL_GetGamepadGUIDForID", unsafe extern "C" fn(u32) -> SdlGuid, optional);
            let pad_path = symbol!("SDL_GetGamepadPathForID", unsafe extern "C" fn(u32) -> *const c_char, optional);
            let pad_player = symbol!("SDL_GetGamepadPlayerIndex", unsafe extern "C" fn(*mut c_void) -> c_int, optional);
            let pad_power = symbol!("SDL_GetGamepadPowerInfo", unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int, optional);
            let pad_connection = symbol!("SDL_GetGamepadConnectionState", unsafe extern "C" fn(*mut c_void) -> c_int, optional);
            let pad_connected = symbol!("SDL_GamepadConnected", unsafe extern "C" fn(*mut c_void) -> bool, optional);
            let pad_effect = symbol!("SDL_SendGamepadEffect", unsafe extern "C" fn(*mut c_void, *const c_void, c_int) -> bool, optional);
            let pad_serial = symbol!("SDL_GetGamepadSerial", unsafe extern "C" fn(*mut c_void) -> *const c_char, optional);
            let pad_led = symbol!("SDL_SetGamepadLED", unsafe extern "C" fn(*mut c_void, u8, u8, u8) -> bool, optional);
            let pad_rumble = symbol!("SDL_RumbleGamepad", unsafe extern "C" fn(*mut c_void, u16, u16, u32) -> bool, optional);
            hint(c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS".as_ptr().cast(), c"1".as_ptr().cast());
            // Enhanced reports switch a Bluetooth DualSense or DualShock 4 to a report that only SDL reads,
            // until the pad is turned off: the WebView then sees no buttons. The main window has taken its
            // buttons from SDL since then («aster-navigation-pads»), and a game that uses the pad switches it
            // anyway. Andrea, 14 Dec: battery «sempre sul punto di domanda», light bar and haptics — over
            // Bluetooth all three exist only in the enhanced report, so Aster asks for it.
            hint(c"SDL_JOYSTICK_ENHANCED_REPORTS".as_ptr().cast(), c"1".as_ptr().cast());
            if !init(SDL_INIT_GAMEPAD) {
                crate::log::warn("SDL gamepad initialization failed");
                return;
            }
            gamepad_events(false);
            joystick_events(false);
            #[cfg(feature = "qa-virtual-pad")]
            let test_resources = (library as usize, app.state::<crate::store::AppState>().dir().to_path_buf());
            std::thread::spawn(move || {
            #[cfg(feature = "qa-virtual-pad")]
            let mut test_pad = crate::qa_virtual_pad::VirtualPad::attach(test_resources.0 as _, &test_resources.1);
            let mut pads = HashMap::<u32, LivePad>::new();
            let mut pad_state = PadState::default();
            let mut batteries = BatteryReader::default();
            let mut power_states = HashMap::<u32, (c_int, c_int)>::new();
            let mut last_power = Instant::now();
            let mut app_controller = AppController::default();
            let mut youtube_pad = crate::site_viewer::TvPad::default();
            let mut keyboard_pad = KeyboardPad::default();
            external_keyboard::start(app.clone());
            let mut keyboard_probe = Instant::now();
            let mut guide_gesture = super::guide_gesture::GuideGesture::default();
            let mut volume_hold = super::guide_gesture::VolumeHold::default();
            let mut keyboard_click = None;
            let mut scan = Instant::now() - Duration::from_secs(1);
            let mut foreground_game = ForegroundGame::default();
            let mut call_input = CallInput::default();
            let mut panel_input = PanelInputLog::default();
            let mut gameplay = false;
            let mut xbox_rumble = (crate::dualsense_xbox::Rumble::default(), Instant::now());
            let mut xbox_recipient: Option<u32> = None;
            let mut pad_signature = 0u64;
            let mut last_active_guid: Option<[u8; 16]> = None;
            // The pad asked to turn off and when to look whether it really went (Andrea, 14 Dec: an 8BitDo on
            // its USB receiver looks like a wired pad to Windows; the call succeeds and the pad stays on).
            let mut power_off_check: Option<(u32, Instant)> = None;
            let mut power_probe = Instant::now() - Duration::from_secs(2);
            let mut probed_id = None;
            // A wireless XInput pad is turned off through XInput; any other pad only by ending its Bluetooth link.
            let power_way = move |pad: &LivePad| -> Option<PowerWay> {
                if let Some(slot) = pad.xinput_slot.filter(|slot| xinput_wireless(*slot)) { return Some(PowerWay::Xinput(slot)); }
                if !pad_connection.is_some_and(|read| read(pad.handle) == 2) { return None; }
                let serial = pad_serial.map(|read| read(pad.handle)).filter(|serial| !serial.is_null())?;
                let serial = CStr::from_ptr(serial).to_string_lossy().into_owned();
                bluetooth_address(&serial).map(PowerWay::Bluetooth)
            };
            let mut navigation_pads = Vec::<NavigationPad>::new();
            let mut last_navigation_pads = Vec::<NavigationPad>::new();
            let mut curtain_back = crate::launch_curtain::hold::BackSample::default();
            loop {
                #[cfg(feature = "qa-virtual-pad")]
                if let Some(test) = test_pad.as_mut() { test.poll(); }
                update();
                let mut inventory = None;
                let mut topology_changed = false;
                if scan.elapsed() >= Duration::from_secs(1) {
                    let mut count = 0;
                    let found = devices(&mut count);
                    let mut kind = 0;
                    let mut physical_playstation = false;
                    if !found.is_null() {
                        let ids = std::slice::from_raw_parts(found, count.max(0) as usize);
                        let previous_count = pads.len();
                        pads.retain(|id, pad| {
                            if ids.contains(id) { true } else { close(pad.handle); false }
                        });
                        topology_changed = previous_count != pads.len();
                        for id in ids {
                            let actual = actual_type(*id);
                            let mapped = mapped_type(*id);
                            physical_playstation |= matches!(actual, 4..=6);
                            kind = kind.max(super::sdl_pad_kind(actual, mapped));
                            if pads.contains_key(id) { continue }
                            let handle = open(*id);
                            if handle.is_null() { continue; }
                            let sdl_name = pad_name(gamepad_name, *id).filter(|name| !name.contains(['\n', '\r']));
                            let name = pad_name(joystick_name, *id).or_else(|| sdl_name.clone());
                            let vendor = pad_vendor.map_or(0, |read| read(*id));
                            let product = pad_product.map_or(0, |read| read(*id));
                            let virtual_device = joystick_virtual.is_some_and(|read| read(*id));
                            let identity = PadIdentity::new(*id, name, vendor, product, actual, mapped, virtual_device);
                            let xinput_slot = pad_guid.zip(pad_path).and_then(|(guid, path)| {
                                let driver = guid(*id).data[14];
                                let path = path(*id);
                                if path.is_null() { return None; }
                                xinput_slot(driver, CStr::from_ptr(path).to_bytes())
                            });
                            let guid = pad_guid.map(|read| read(*id).data);
                            pads.insert(*id, LivePad { handle, guide_down: false, identity, xinput_slot, edges: PadEdges::default(), guid, sdl_name, youtube_back_held: 0, light: 0 });
                            topology_changed = true;
                        }
                        if topology_changed {
                            let mut connected: Vec<_> = pads.iter().filter(|(_, pad)| !pad.identity.is_virtual()).collect();
                            super::PHYSICAL_DUALSENSE.store(connected.iter().any(|(_, pad)| pad.identity.physical_dualsense()), Ordering::Release);
                            connected.sort_by_key(|(id, _)| **id);
                            if let Ok(mut inventory) = super::CONNECTED_PADS.lock() {
                                *inventory = connected.into_iter().map(|(_, pad)| super::ConnectedPad {
                                    guid: pad.guid,
                                    sdl_name: pad.sdl_name.clone(),
                                    sdl_player: pad_player.and_then(|read| read(pad.handle).try_into().ok()),
                                    xinput_slot: pad.xinput_slot,
                                }).collect();
                            }
                        }
                        free(found.cast());
                    }
                    if !physical_playstation {
                        let raw = super::raw_sony_model();
                        if raw != 0 { kind = raw; }
                    }
                    super::SDL_PAD_CONNECTED.store(!pads.is_empty(), Ordering::Release);
                    super::PAD_CONNECTED.store(!pads.is_empty() || kind != 0, Ordering::Release);
                    if super::PAD_KIND.swap(kind, Ordering::AcqRel) != kind {
                        for target in ["main", "external-keyboard", "app-hints"] {
                            let _ = app.emit_to(target, "aster-pad-model", super::guide_pad_model());
                            let _ = app.emit_to(target, "aster-pad-family", super::guide_pad_family());
                        }
                    }
                    scan = Instant::now();
                }
                let now = Instant::now();
                // The input loop already pumps SDL. Sample its cache even during gameplay. Only the
                // background Windows lookup is paused in-game, and it never owns DualSense telemetry.
                if topology_changed || now.duration_since(last_power) >= Duration::from_millis(200) {
                    last_power = now;
                    if topology_changed { power_states.retain(|id, _| pads.contains_key(id)); }
                    let mut publish = topology_changed;
                    if let Some(read) = pad_power {
                        for (&id, pad) in &mut pads {
                            if pad.identity.is_virtual() { continue; }
                            let mut percent = -1;
                            let state = read(pad.handle, &mut percent);
                            let old = power_states.insert(id, (state, percent));
                            if old == Some((state, percent)) { continue; }
                            let sony = pad.identity.physical_dualsense();
                            let reading = live_power(pad.identity.hardware(), sony, pad.identity.battery, Some((state, percent)), None);
                            if old.is_some_and(|(s, p)| s != state || (p >= 0) != (percent >= 0)) {
                                batteries.read_soon();
                            }
                            publish |= pad.identity.battery != reading;
                            pad.identity.battery = reading;
                            if old.is_none_or(|(s, p)| s != state || p / 10 != percent / 10) {
                                crate::log::info(&format!("pad battery: id {id} SDL power state {state} percent {percent} dualsense {sony}"));
                            }
                        }
                    }
                    let report = |id: &u32| power_states.get(id).and_then(|&(s, p)| sdl_power(s, p));
                    let readings = batteries.refresh(&app, now, topology_changed, !pads.is_empty(), || {
                        pads.iter().filter_map(|(id, pad)| {
                            let sdl = report(id);
                            if pad.identity.physical_dualsense() && matches!(sdl, Some(crate::pad_battery::PadBattery::Percent { .. })) {
                                return None;
                            }
                            pad.identity.battery_target(pad.xinput_slot, || {
                                (pad_connection.is_some_and(|read| read(pad.handle) == 1), sdl)
                            })
                        }).collect()
                    });
                    for (id, reading) in readings {
                        if let Some(pad) = pads.get_mut(&id) {
                            let value = live_power(pad.identity.hardware(), pad.identity.physical_dualsense(),
                                pad.identity.battery, power_states.get(&id).copied(), Some(reading));
                            if pad.identity.battery != value {
                                crate::log::info(&format!("pad battery shown: id {id} {value:?}"));
                                pad.identity.battery = value;
                                publish = true;
                            }
                        }
                    }
                    if publish { inventory = Some(pads.values().map(|pad| pad.identity.clone()).collect()); }
                }
                // Any held control or change of a pad may reach Windows as input. Andrea, 17 Dec: Home over
                // a Store game was dropped six times in a row because Windows' last-input time moved 16 ms
                // after the request while Aster saw the pad idle (last activity 313 ms earlier). A thumb
                // resting on a stick moves it by less than the dead zone, and Windows counts that report as
                // input. So every raw change of an axis is pad activity; the dead zone only decides «held».
                let mut signature = 0u64;
                let mut held = false;
                for (&id, pad) in pads.iter() {
                    let mut buttons = 0u64;
                    for button in 0..SDL_GAMEPAD_BUTTON_COUNT { buttons |= u64::from(pressed(pad.handle, button)) << button; }
                    let mut sticks = 0u64;
                    for index in 0..6 {
                        let value = axis(pad.handle, index);
                        held |= value.unsigned_abs() >= 3000;
                        sticks = sticks.rotate_left(11) ^ u64::from(value as u16);
                    }
                    held |= buttons != 0;
                    signature = signature.rotate_left(13) ^ buttons ^ sticks.rotate_left(32) ^ u64::from(id);
                }
                if held || signature != pad_signature { note_pad_activity(); }
                pad_signature = signature;
                let active_guid = pad_state.active_id.and_then(|id| pads.get(&id))
                    .filter(|pad| !pad.identity.is_virtual()).and_then(|pad| pad.guid);
                if active_guid.is_some() && active_guid != last_active_guid {
                    last_active_guid = active_guid;
                    *super::ACTIVE_PAD_GUID.lock().unwrap_or_else(|e| e.into_inner()) = active_guid;
                }
                let mut foreground = GetForegroundWindow();
                let panel = *PRESENTATION.lock().unwrap_or_else(|e| e.into_inner());
                let panel_open = panel.is_some();
                // WebView2 can leave its document blurred after Windows activates the popup.
                // Report ownership with the sample, including changes while a direction stays held.
                let panel_ticket = panel.filter(|p| p.detached && p.phase == Phase::Visible
                    && p.surface != 0 && p.surface == foreground as isize).map(|p| p.id);
                let call_target = if !panel_open && super::input_available() {
                    let window = foreground as isize;
                    crate::notice_overlay::options_in_front(foreground).map(|id| CallTarget::Options { id, window })
                        .or_else(|| crate::notice_overlay::ring_in_front(foreground).map(|id| CallTarget::Banner { id, window }))
                } else { None };
                let call_options = matches!(call_target, Some(CallTarget::Options { .. }));
                let previous_gameplay = gameplay;
                let foreground_renderer = foreground_game.sample(now, foreground,
                    !pads.is_empty() && !panel_open
                        && crate::steam_dialog_frame::framed() != Some(foreground),
                    || if crate::launch_curtain::configuration_navigation_window(foreground) { None }
                        else if crate::launch_curtain::covering_main() {
                            crate::launch_curtain::launching_renderer(foreground, now)
                        } else { crate::launcher::confirmed_foreground_game(&app, foreground) });
                gameplay = foreground_renderer.is_some();
                // A game can switch the coils to rumble without disconnecting the pad.
                if previous_gameplay && !gameplay { crate::pad_haptics::invalidate_wave_mode(); }
                let xbox_requested = crate::dualsense_xbox::requested();
                if xbox_requested || xbox_recipient.is_some() {
                    let source = pads.iter().filter(|(_, pad)| pad.identity.physical_dualsense()
                        && pad_connected.is_none_or(|connected| connected(pad.handle)))
                        .min_by_key(|(id, _)| **id).filter(|_| xbox_requested);
                    // Stop the actual recipient on a pad switch or session end. Never clear
                    // another player's motors, and never replay old trigger values on a new pad.
                    if let Some(id) = xbox_recipient.filter(|&id| source.is_none_or(|(&next, _)| next != id)) {
                        if let Some(pad) = pads.get(&id).filter(|pad| pad.identity.physical_dualsense()) {
                            if let Some(rumble) = pad_rumble {
                                if rumble(pad.handle, 0, 0, 0) { crate::pad_haptics::invalidate_wave_mode(); }
                            }
                            if let Some(effect) = pad_effect {
                                let state = crate::dualsense_xbox::trigger_effect(0, 0);
                                effect(pad.handle, state.as_ptr().cast(), state.len() as c_int);
                            }
                        }
                        xbox_recipient = None;
                        xbox_rumble.0 = [0; 4];
                    }
                    let recipient = foreground_renderer.filter(|_| !crate::notice_overlay::choosing_in_game(foreground));
                    let wanted = crate::dualsense_xbox::update(now, recipient, source.map(|(&id, pad)| {
                        let handle = pad.handle;
                        (id, move || crate::dualsense_xbox::XboxInput::from_sdl(|button| pressed(handle, button), |index| axis(handle, index)))
                    }));
                    // The game's vibration, played on the real pad: the two motors, and the trigger motors
                    // of an Xbox pad as the DualSense's own trigger vibration. A lasting one is renewed.
                    let renew = wanted != [0; 4] && now.duration_since(xbox_rumble.1) >= Duration::from_secs(2);
                    if let Some((&id, pad)) = source.filter(|_| wanted != xbox_rumble.0 || renew) {
                        if let Some(rumble) = pad_rumble {
                            if rumble(pad.handle, wanted[0], wanted[1], 3000) { crate::pad_haptics::invalidate_wave_mode(); }
                        }
                        if let Some(effect) = pad_effect.filter(|_| wanted[2..] != xbox_rumble.0[2..]) {
                            let state = crate::dualsense_xbox::trigger_effect(wanted[2], wanted[3]);
                            effect(pad.handle, state.as_ptr().cast(), state.len() as c_int);
                        }
                        xbox_rumble = (wanted, now);
                        xbox_recipient = (wanted != [0; 4]).then_some(id);
                    }
                }
                // The pad that opened the confirmation owns it. A hot-plug or another
                // user's button cannot redirect a pending command to the first pad.
                let selected = power_target(pad_state.active_id, pads.iter()
                    .filter(|(_, pad)| !pad.identity.is_virtual()).map(|(&id, _)| id));
                let requested = super::PAD_POWER_OFF.swap(0, Ordering::AcqRel);
                if requested != 0 {
                    let chosen = selected.filter(|id| *id == requested && power_off_check.is_none())
                        .and_then(|id| pads.get(&id))
                        .filter(|pad| pad_connected.is_none_or(|connected| connected(pad.handle)));
                    let route = chosen.and_then(&power_way);
                    let method = match &route { Some(PowerWay::Xinput(_)) => "xinput", Some(PowerWay::Bluetooth(_)) => "bluetooth", None => "none" };
                    let (vid, pid) = chosen.and_then(|pad| pad.identity.hardware()).unwrap_or_default();
                    let accepted = match route {
                        Some(PowerWay::Xinput(slot)) => xinput_power_off(slot),
                        Some(PowerWay::Bluetooth(address)) => bluetooth_power_off(address),
                        None => false,
                    };
                    crate::log::info(&format!("pad: power vid={vid:04x} pid={pid:04x} method={method} current={} accepted={accepted}", chosen.is_some()));
                    if accepted {
                        power_off_check = Some((requested, Instant::now() + Duration::from_millis(2500)));
                    } else {
                        let _ = app.emit_to("main", "aster-pad-power-off-failed", ());
                    }
                }
                if selected != probed_id || requested != 0 || power_probe.elapsed() >= Duration::from_secs(1) {
                    power_probe = Instant::now();
                    probed_id = selected;
                    let able = selected.filter(|id| power_off_check.is_none() && pads.get(id).and_then(&power_way).is_some());
                    super::PAD_CAN_POWER_OFF.store(able.unwrap_or(0), Ordering::Release);
                }
                if let Some((id, _)) = power_off_check.filter(|(_, at)| Instant::now() >= *at) {
                    power_off_check = None;
                    if pads.contains_key(&id) {
                        crate::log::info("pad: power request accepted but device still present after 2500 ms");
                        let _ = app.emit_to("main", "aster-pad-power-off-failed", ());
                    } else { crate::log::info("pad: device disconnected after power request"); }
                }
                // A game held still under the Control Center never outlives the panel, however it went away.
                if FROZEN.load(Ordering::Acquire) != 0 && PRESENTATION.lock().map_or(true, |panel| panel.is_none()) { thaw_under_panel(); }
                // The DualSense light bar: the accent colour while Aster is in front, its own blue in a game.
                let light = match super::PAD_LIGHT.load(Ordering::Acquire) { 0 => 0, _ if gameplay => super::GAME_LIGHT, accent => accent };
                if let Some(led) = pad_led.filter(|_| light != 0) {
                    for pad in pads.values_mut().filter(|pad| pad.light != light && pad.identity.physical_dualsense()) {
                        if led(pad.handle, (light >> 16) as u8, (light >> 8) as u8, light as u8) {
                            pad.light = light;
                            crate::pad_haptics::invalidate_wave_mode();
                        }
                        else {
                            static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                            if !SAID.swap(true, Ordering::AcqRel) { crate::log::info("pad light: SDL refused the colour for the DualSense"); }
                        }
                    }
                }
                // Haptics on the side the interface moved to: the left or the right motor for left and right,
                // both lightly for up, both a little more for down, and a firmer touch on the side of a tab change.
                let cue = super::PAD_HAPTIC.swap(0, Ordering::AcqRel);
                // The worker routes a DualSense tap over USB or Bluetooth. SDL is the last resort.
                let chosen = pad_state.active_id.and_then(|id| pads.get(&id)).filter(|pad| pad.identity.physical_dualsense())
                    .or_else(|| pads.values().find(|pad| pad.identity.physical_dualsense()));
                if let Some(pad) = chosen.filter(|_| cue != 0 && !gameplay) {
                    if !crate::pad_haptics::tap(cue) {
                        if let Some(rumble) = pad_rumble {
                            // Andrea, 14 Dec: «l'aptico non va» over Bluetooth. 9 ms ended before the pad had
                            // started moving: a Bluetooth report alone takes about that long. The tick is now
                            // long enough to be felt and on the side it names (left: the low motor).
                            let (left, right, time) = match cue {
                                1 => (0xa000, 0, 40), 2 => (0, 0xffff, 40), 3 => (0, 0xb000, 32), 4 => (0x7000, 0xb000, 36),
                                5 => (0xc000, 0x4000, 55), 6 => (0x4000, 0xffff, 55), _ => (0x8000, 0x8000, 40),
                            };
                            let done = rumble(pad.handle, left, right, time);
                            if done { crate::pad_haptics::invalidate_wave_mode(); }
                            static SAID: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
                            if SAID.swap(1 + u8::from(done), Ordering::AcqRel) != 1 + u8::from(done) {
                                crate::log::info(&format!("pad haptics: DualSense wave unavailable, tick sent as rumble: {}", if done { "accepted" } else { "refused by SDL" }));
                            }
                        }
                    }
                }
                if gameplay && !previous_gameplay {
                    for pad in pads.values_mut() { pad.edges = PadEdges::default(); }
                    // The gameplay path skips the ordinary hints tick below.
                    crate::app_hints::tick(&app, foreground as isize, None, false, false, false);
                    app_controller.reset();
                    youtube_pad = Default::default();
                    keyboard_pad.reset();
                    external_keyboard::present_for(&app, None);
                    external_keyboard::observe(None, None);
                    keyboard_click = None;
                }
                // Andrea, 11 Dec: «non voglio che i comandi… nel pannello di controllo vadano a finire anche nel gioco».
                // While the panel is open, every press goes to the log with the program in front, so a game that
                // reacts to it can be told apart from a game that had the focus.
                if panel_open || panel_input.open() {
                    let mut buttons = 0u32;
                    for pad in pads.values() {
                        for button in 0..SDL_GAMEPAD_BUTTON_COUNT { buttons |= u32::from(pressed(pad.handle, button)) << button; }
                    }
                    panel_input.sample(now, panel_open, buttons, GetForegroundWindow());
                }
                let mut guide_down = false;
                let mut guide_previously_down = false;
                for pad in pads.values_mut() {
                    // Andrea, 11 Dec (E84): only Home opens the panel. Start + Back belongs to the games (RetroArch's
                    // own menu among them).
                    let down = pressed(pad.handle, SDL_GAMEPAD_BUTTON_GUIDE);
                    guide_down |= down;
                    guide_previously_down |= pad.guide_down;
                    pad.guide_down = down;
                }
                // Andrea, 15 Dec: Home + RT raises the volume and Home + LT lowers it, one point a press, repeating
                // while held like a keyboard's key. Such a press opens neither the panel nor the window manager.
                let mut trigger = 0;
                for pad in pads.values().filter(|pad| pad.guide_down) {
                    // SDL: axis 4 is the left trigger, 5 the right one, 0 to 32767.
                    if axis(pad.handle, 5) > 12_000 { trigger = 1; } else if trigger == 0 && axis(pad.handle, 4) > 12_000 { trigger = -1; }
                }
                if trigger != 0 { guide_gesture.consume(); }
                let points = volume_hold.sample(now, trigger);
                if points != 0 { crate::volume_watch::nudge(points); }
                let youtube_has_input = !panel_open && crate::site_viewer::TvPad::owns_navigation(foreground);
                // Gameplay suppresses WebView navigation, but not a deliberate hold on the launch screen.
                curtain_back.update(|| {
                    pads.iter().filter_map(|(&id, pad)| pressed(pad.handle, 1).then_some(id)).min()
                });
                navigation_pads.clear();
                let activity = if gameplay || call_options { None } else { active_press(pad_state.active_id, pads.iter_mut().filter_map(|(&id, pad)| {
                    let mut buttons = 0u32;
                    for button in 0..SDL_GAMEPAD_BUTTON_COUNT {
                        buttons |= u32::from(pressed(pad.handle, button)) << button;
                    }
                    let axes = std::array::from_fn(|index| axis(pad.handle, index as c_int));
                    // A PlayStation pad in enhanced Bluetooth mode can be absent in WebView2.
                    // SDL already reads it here. It keeps ownership of the Home gesture below.
                    // The TV also reads the raw pad. Do not queue its Back for the main view,
                    // even if the native child closes before the next browser input frame.
                    let main_buttons = crate::site_viewer::TvPad::main_navigation_buttons(&mut pad.youtube_back_held, buttons, youtube_has_input);
                    navigation_pads.push(NavigationPad::new(id, main_buttons & !(1 << SDL_GAMEPAD_BUTTON_GUIDE), axes, pad.youtube_back_held != 0, panel_ticket));
                    pad.edges.sample(buttons, axes).then_some(id)
                })) };
                // Publish A and B before the UI can act on this sample. The 120 ms deadline is
                // only a watchdog for lost reports, never a delay after a physical release.
                if !gameplay || super::RETURN_BUTTON_SEEN.load(Ordering::Relaxed) != 0 {
                    let held = pads.values().any(|pad| pressed(pad.handle, 0) || pressed(pad.handle, 1));
                    super::RETURN_BUTTON_SEEN.store(if held { super::uptime_ms() } else { 0 }, Ordering::Release);
                }
                navigation_pads.sort_unstable_by_key(|pad| pad.id);
                if navigation_pads != last_navigation_pads {
                    let _ = app.emit_to("main", "aster-navigation-pads", &navigation_pads);
                    std::mem::swap(&mut navigation_pads, &mut last_navigation_pads);
                }
                let activity = activity.map(|id| {
                    let unix_ms = SystemTime::now().duration_since(UNIX_EPOCH).ok()
                        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok());
                    (id, unix_ms)
                });
                if (inventory.is_some() || !gameplay) && pad_state.update(inventory, activity) {
                    *super::PAD_STATE.lock().unwrap() = pad_state.clone();
                    for target in ["main", "external-keyboard", "app-hints"] {
                        let _ = app.emit_to(target, "aster-pad-state", &pad_state);
                    }
                }
                if guide_down || guide_previously_down {
                    *LAST_GUIDE_SAMPLE.lock().unwrap() = Some(now);
                }
                let input_available = super::input_available();
                let held_ms = guide_gesture.held(now).map_or(0, |held| held.as_millis());
                if let Some(long) = guide_gesture.sample(now, guide_down, guide_previously_down,
                    || !input_available || external_keyboard::dismiss(&app)).filter(|_| input_available) {
                    let handle = app.clone();
                    // The launch screen is Aster's own window held above everything: it steps
                    // aside first, so the panel or the window manager never opens underneath it.
                    if dismiss_for_panel(&app) {
                        crate::log::info("Home during the launch screen: launch screen dismissed first");
                        std::thread::sleep(Duration::from_millis(120));
                    }
                    let epoch_ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis());
                    crate::log::info(&format!("{} held_ms={held_ms} epoch_ms={epoch_ms}",
                        if long { "Home held: dashboard requested" } else { "Home released: panel requested" }));
                    let _ = app.run_on_main_thread(move || show(&handle, long, false));
                    foreground = GetForegroundWindow();
                }
                let mut buttons = CallButtons::default();
                if let Some(target) = call_target {
                    buttons.modified = guide_down || guide_previously_down
                        || [0x10, 0x11, 0x12, 0x5b, 0x5c].into_iter().any(key_down); // Shift, Ctrl, Alt, Win
                    match target {
                        CallTarget::Banner { .. } => buttons.tab = key_down(0x09),
                        CallTarget::Options { .. } => {
                            buttons.accept = key_down(0x0d); // Enter
                            buttons.decline = key_down(0x1b); // Esc
                            for pad in pads.values() {
                                if pad.identity.is_virtual() || pad_connected.is_some_and(|connected| !connected(pad.handle)) { continue; }
                                buttons.accept |= pressed(pad.handle, 0);
                                buttons.decline |= pressed(pad.handle, 1);
                            }
                        }
                    }
                }
                match call_input.sample(call_target, buttons, topology_changed && call_options) {
                    Some(CallAction::Open { id, window }) => {
                        let handle = app.clone();
                        // The call might have ended before this reaches the UI thread.
                        // Unlike a normal Tab in Aster, never fall back to the panel.
                        let _ = app.run_on_main_thread(move || {
                            let front = GetForegroundWindow();
                            if front as isize == window && super::input_available() && !presented()
                                && crate::notice_overlay::ring_in_front(front) == Some(id) {
                                crate::notice_overlay::request_options(&handle, front);
                            }
                        });
                    }
                    Some(CallAction::Respond { id, accept }) => {
                        crate::notice_overlay::respond(&app, foreground, id, accept);
                    }
                    None => {}
                }
                if gameplay || call_target.is_some() {
                    // Keep the keyboard responsive during a call even without a gamepad.
                    std::thread::sleep(Duration::from_millis(8));
                    continue;
                }
                let controller = super::guide_pad_state::navigation_pad(pad_state.active_id, pads.keys().copied())
                    .and_then(|id| pads.get(&id).map(|pad| (id, pad)));
                let youtube_device = controller.filter(|_| !presented()).map(|(id, pad)| (id, pad.handle));
                youtube_pad.tick(&app, foreground, youtube_device, axis, pressed);
                let scope = controller_scope(&app, foreground);
                let origin = scope.filter(|_| !pads.is_empty()).and_then(|scope| Origin::tracked(foreground, scope));
                let typing = external_keyboard::present_for(&app, origin);
                // A setup dialog must receive a neutral pad first. Opening a game
                // with Enter, or still holding A from Aster, isn't a hint request.
                let hinted = scope.filter(|scope| match scope {
                    Scope::Browser | Scope::Application => typing.is_none() && !crate::site_viewer::TvPad::owns_navigation(foreground),
                    Scope::LaunchConfiguration if typing.is_some() => false,
                    Scope::LaunchConfiguration | Scope::ManualConfiguration | Scope::GameDialog(_) | Scope::SteamPrompt(_)
                    | Scope::OfferSetup | Scope::AssistedSetup =>
                        controller.is_some_and(|(id, _)| app_controller.ready_for(foreground, id, *scope)),
                    Scope::AccountPanel | Scope::SetupPad => false,
                });
                let (stirred, l3, r3) = controller.map_or((false, false, false), |(_, pad)| {
                    let moved = (0..6).any(|index| axis(pad.handle, index).unsigned_abs() > 9000);
                    let held = (0..SDL_GAMEPAD_BUTTON_COUNT).any(|button| pressed(pad.handle, button));
                    (moved || held, pressed(pad.handle, 7), pressed(pad.handle, 8))
                });
                crate::app_hints::tick(&app, foreground as isize, hinted, stirred, l3, r3);
                if typing.is_none() { keyboard_pad.reset(); }
                if let Some(scope) = scope {
                    if let Some((id, pad)) = controller {
                        if let Some(token) = typing {
                            app_controller.reset();
                            keyboard_pad.update(&app, token, id, pad.handle, axis, pressed);
                        } else if app_controller.tick(foreground, scope, id, pad.handle, axis, pressed) {
                            if let Some(origin) = origin { keyboard_click = Some(external_keyboard::Click::new(origin)); }
                            else if !matches!(scope, Scope::LaunchConfiguration | Scope::GameDialog(_) | Scope::SteamPrompt(_)) {
                                crate::log::info("keyboard: click in a window Aster does not follow as an app or a page it opened; no keyboard is offered there");
                            }
                        }
                    } else { app_controller.reset(); }
                } else { app_controller.reset(); }
                let clicked = external_keyboard::Click::ready(&mut keyboard_click, origin);
                if clicked.is_some() || keyboard_probe.elapsed() >= Duration::from_millis(135) {
                    external_keyboard::observe(origin, clicked);
                    keyboard_probe = Instant::now();
                }
                std::thread::sleep(Duration::from_millis(if pads.is_empty() { 200 } else if scope.is_some() { 12 } else { 8 }));
            }
            });
        }
    }

    // The Windows key works like Home while Gaming Mode is active, including when entering it
    // from a running desktop session. Windows receives the key normally in Desktop Mode.
    static KEY_APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();
    static KEY_THREAD: AtomicU32 = AtomicU32::new(0);
    static KEY_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // Both Windows keys, the hook and its backup sample share a single gesture.
    // Once a chord or hold consumes it, repeats cannot start a second gesture.
    #[derive(Default)]
    struct WinGesture {
        held: u8,
        suppressed: u8,
        started: Option<Instant>,
        wait_neutral: bool,
        hook_down: bool,
        missing_since: Option<Instant>,
    }

    impl WinGesture {
        fn update(&mut self, now: Instant, held: u8, chord: bool) -> Option<bool> {
            if self.held == 0 && held != 0 { self.started = Some(now); }
            if chord || held == 3 { self.started = None; }
            self.held = held;
            let long = now.saturating_duration_since(self.started?) >= Duration::from_millis(650);
            if !long && held != 0 { return None; }
            self.started = None;
            Some(long)
        }

        fn edge(&mut self, now: Instant, side: u8, down: bool, chord: bool, suppress: bool) -> (bool, Option<bool>) {
            if side == 0 { self.started = None; return (false, None); }
            let held = if down { self.held | side } else { self.held & !side };
            if down && self.held & side == 0 && suppress { self.suppressed |= side; }
            let consumed = self.suppressed & side != 0;
            if !down { self.suppressed &= !side; }
            self.hook_down = held != 0;
            self.missing_since = None;
            self.wait_neutral = held == 0;
            (consumed, self.update(now, held, chord))
        }

        fn sample(&mut self, now: Instant, physical: u8, chord: bool) -> Option<bool> {
            // Hook notifications precede GetAsyncKeyState. A release must never be
            // interpreted as another press by a stale asynchronous sample.
            if self.wait_neutral {
                if physical == 0 { self.wait_neutral = false; }
                return None;
            }
            let held = physical | self.suppressed;
            // The async state can also lag a real key-down. Never invent a
            // release on a single missing sample. If the hook really vanished,
            // use the first absence, preserving the original hold threshold.
            if self.hook_down && held == 0 {
                if let Some(first) = self.missing_since.take() {
                    self.hook_down = false;
                    return self.update(first, 0, chord);
                }
                self.missing_since = Some(now);
                return None;
            }
            self.missing_since = None;
            self.update(now, held, chord)
        }
    }

    // Explorer can be present for one packaged game while Gaming Mode is
    // active. Its desktop, taskbar and other applications keep their own Win.
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct WinTarget { shell: isize, window: isize, pid: u32 }

    impl WinTarget {
        fn owns(self, cached: Option<Self>) -> bool {
            self.window != 0 && self.pid != 0 && (self.shell == 0 || cached == Some(self))
        }
    }

    fn return_identity(expected: Option<u64>, current: Option<u64>, original: bool) -> bool {
        // A protected process may have no readable birth time. In that case
        // only its original window, never a new window for the PID, qualifies.
        expected.map_or(original, |birth| current == Some(birth))
    }

    fn return_ready(same_process: bool, visible: bool, minimized: bool) -> bool {
        same_process && visible && !minimized
    }

    fn game_focus_allowed(original: isize, foreground: isize, birth: Option<u64>, current_birth: Option<u64>,
        input: Option<u32>, current_input: Option<u32>, current_request: bool, same_game: bool) -> bool {
        original != 0 && original == foreground && birth.is_some() && birth == current_birth
            && input.is_some() && input == current_input && current_request && same_game
    }

    fn focus_threads(root: u32, focused: u32, game_child: bool) -> [u32; 2] {
        if game_child && focused != 0 && focused != root { [focused, root] } else { [root, 0] }
    }

    #[cfg(test)]
    mod windows_key_tests {
        use super::*;

        #[test]
        fn a_hosted_game_prefers_its_own_focus_queue_only_while_the_request_is_current() {
            assert_eq!(focus_threads(30, 42, true), [42, 30]);
            assert_eq!(focus_threads(30, 42, false), [30, 0]);
            assert_eq!(focus_threads(30, 30, true), [30, 0]);
            assert_eq!(focus_threads(30, 0, true), [30, 0]);
            for mask in 0..32 {
                assert_eq!(game_focus_allowed(10, if mask & 1 == 0 { 10 } else { 20 }, Some(11),
                    Some(if mask & 2 == 0 { 11 } else { 12 }), Some(70), Some(if mask & 4 == 0 { 70 } else { 71 }),
                    mask & 8 == 0, mask & 16 == 0), mask == 0);
            }
            assert!(!game_focus_allowed(10, 10, None, None, Some(1), Some(1), true, true));
            assert!(!game_focus_allowed(10, 10, Some(1), Some(1), None, None, true, true));
        }

        #[test]
        fn explorer_keeps_win_outside_the_verified_surface_and_its_release_stays_paired() {
            let game = WinTarget { shell: 7, window: 10, pid: 3 };
            let desktop = WinTarget { window: 7, pid: 8, ..game };
            assert!(game.owns(Some(game)));
            assert!(!game.owns(None));
            assert!(!desktop.owns(Some(game)));
            assert!(!WinTarget { pid: 4, ..game }.owns(Some(game)));
            assert!(!WinTarget { shell: 9, ..game }.owns(Some(game)));
            assert!(WinTarget { shell: 0, ..game }.owns(None));
            let t = Instant::now();
            let mut key = WinGesture::default();
            assert_eq!(key.edge(t, 1, true, false, true), (true, None));
            assert_eq!(key.sample(t + Duration::from_secs(1), 0, !desktop.owns(Some(game))), None);
            assert_eq!(key.edge(t, 1, false, true, false), (true, None));
            assert_eq!(key.edge(t, 2, true, true, false), (false, None));
            assert_eq!(key.edge(t, 2, false, false, true), (false, None));
        }

        #[test]
        fn return_checks_birth_even_for_original_window_and_never_guesses_a_replacement() {
            assert!(return_identity(Some(7), Some(7), false));
            assert!(!return_identity(Some(7), Some(8), true));
            assert!(!return_identity(Some(7), None, true));
            assert!(return_identity(None, None, true));
            assert!(!return_identity(None, None, false));
            assert!(!return_ready(true, true, true));
            assert!(!return_ready(true, false, false));
            assert!(!return_ready(false, true, false));
            assert!(return_ready(true, true, false));
        }

        #[test]
        fn short_press_toggles_once_in_either_direction_despite_repeats_and_a_stale_sample() {
            let mut key = WinGesture::default();
            let start = Instant::now();
            for side in [1, 2] {
                let at = start + Duration::from_secs(side as u64);
                assert_eq!(key.edge(at, side, true, false, false), (false, None));
                assert_eq!(key.sample(at, side, false), None);
                assert_eq!(key.edge(at, side, true, false, false), (false, None));
                assert_eq!(key.edge(at, side, false, false, false), (false, Some(false)));
                assert_eq!(key.sample(at, side, false), None);
                assert_eq!(key.sample(at, 0, false), None);
                assert_eq!(key.edge(at, side, false, false, false), (false, None));
            }
        }

        #[test]
        fn a_single_empty_sample_does_not_release_win_or_extend_a_short_press() {
            let mut key = WinGesture::default();
            let t = Instant::now();
            assert_eq!(key.edge(t, 1, true, false, false).1, None);
            assert_eq!(key.sample(t, 0, false), None);
            assert_eq!(key.sample(t + Duration::from_millis(25), 1, false), None);
            assert_eq!(key.sample(t + Duration::from_millis(649), 0, false), None);
            assert_eq!(key.sample(t + Duration::from_millis(674), 0, false), Some(false));
            assert_eq!(key.edge(t + Duration::from_millis(690), 1, false, false, false).1, None);
        }

        #[test]
        fn held_win_opens_dashboard_only_once_even_when_the_game_has_a_temporary_shell() {
            let t = Instant::now();
            for suppress in [true, false] {
                let mut key = WinGesture::default();
                let visible = u8::from(!suppress);
                assert_eq!(key.edge(t, 1, true, false, suppress), (suppress, None));
                assert_eq!(key.sample(t + Duration::from_millis(649), visible, false), None);
                assert_eq!(key.sample(t + Duration::from_millis(650), visible, false), Some(true));
                assert_eq!(key.edge(t + Duration::from_secs(1), 1, true, false, suppress), (suppress, None));
                assert_eq!(key.edge(t + Duration::from_secs(2), 1, false, false, false), (suppress, None));
            }
        }

        #[test]
        fn chords_before_and_after_win_and_both_windows_keys_cancel_the_entire_gesture() {
            let t = Instant::now();
            for before in [true, false] {
                let mut key = WinGesture::default();
                assert_eq!(key.edge(t, 1, true, before, false).1, None);
                if !before { assert_eq!(key.edge(t, 0, true, false, false).1, None); }
                assert_eq!(key.sample(t + Duration::from_secs(1), 1, false), None);
                assert_eq!(key.edge(t, 1, false, false, false).1, None);
            }
            let mut key = WinGesture::default();
            for (side, down) in [(1, true), (2, true), (1, false), (2, false)] {
                assert_eq!(key.edge(t, side, down, false, false).1, None);
            }
        }

        #[test]
        fn missing_hook_falls_back_to_the_same_gesture_and_late_hooks_cannot_double_it() {
            let mut key = WinGesture::default();
            let t = Instant::now();
            assert_eq!(key.sample(t, 2, false), None);
            assert_eq!(key.sample(t, 0, false), Some(false));
            assert_eq!(key.edge(t, 2, false, false, false).1, None);
            assert_eq!(key.sample(t, 0, false), None);
            assert_eq!(key.sample(t, 2, true), None);
            assert_eq!(key.sample(t, 0, false), None);
            assert_eq!(key.sample(t, 2, false), None);
            assert_eq!(key.sample(t + Duration::from_secs(1), 2, false), Some(true));
            assert_eq!(key.sample(t + Duration::from_secs(2), 0, false), None);
        }
    }

    thread_local! {
        static WIN_GESTURE: std::cell::RefCell<WinGesture> = std::cell::RefCell::default();
        static WIN_OWNER: std::cell::Cell<Option<WinTarget>> = const { std::cell::Cell::new(None) };
    }
    const WIN_GESTURE_MESSAGE: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 0x7d;

    fn key_down(key: i32) -> bool {
        unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(key) < 0 }
    }

    fn win_chord() -> bool {
        [0x10, 0x11, 0x12, 0x09].into_iter().any(key_down) // Shift, Ctrl, Alt, Tab
    }

    /// Opens the Control Center, or the window manager, as Home does.
    pub fn open_panel(app: &AppHandle, dashboard: bool) {
        crate::log::info(if dashboard { "command line: dashboard requested" } else { "command line: panel requested" });
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || show(&handle, dashboard, false));
    }

    /// The interface asks for the Control Center (Tab, or a pad Aster reads itself): the same separate
    /// window as Home. False when no presentation could start, so the interface can still open it.
    pub fn request_panel(app: &AppHandle, dashboard: bool) -> bool {
        show(app, dashboard, false);
        presented()
    }

    fn win_target() -> WinTarget {
        let window = unsafe { GetForegroundWindow() };
        let shell = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetShellWindow() };
        WinTarget { shell: shell as isize, window: window as isize, pid: window_pid(window) }
    }

    // Never call from the keyboard hook. Both checks can take a lock.
    fn verify_win_target(target: WinTarget) -> bool {
        KEY_ENABLED.load(Ordering::Acquire) && target.window != 0 && target.pid != 0
            && crate::gaming_mode::active()
            && (target.shell == 0 || target.pid == std::process::id()
                || crate::launcher::foreground_is_tracked_game(target.window as HWND))
            && win_target() == target
    }

    fn request(long: bool, window: isize) {
        let Some(app) = KEY_APP.get() else { return };
        let target = win_target();
        if target.window != window || !target.owns(WIN_OWNER.with(|owner| owner.get()))
            || !super::input_available() || !crate::app_controller::input_desktop_matches() { return; }
        crate::log::info(if long { "Windows key held: dashboard requested" } else { "Windows key released: panel requested" });
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if verify_win_target(target) { show(&handle, long, true); }
        });
    }

    unsafe extern "system" fn windows_key(code: i32, wparam: usize, lparam: isize) -> isize {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CallNextHookEx, KBDLLHOOKSTRUCT, LLKHF_INJECTED,
            PostThreadMessageW, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP};
        if code == 0 && KEY_ENABLED.load(Ordering::Acquire) {
            let event = &*(lparam as *const KBDLLHOOKSTRUCT);
            let side = match event.vkCode { 0x5b => 1, 0x5c => 2, _ => 0 };
            let down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            if side == 0 {
                if down { WIN_GESTURE.with(|g| { g.borrow_mut().edge(Instant::now(), 0, true, false, false); }); }
            } else if down || matches!(wparam as u32, WM_KEYUP | WM_SYSKEYUP) {
                // In the Aster shell there is no Start menu. Forward the real modifier
                // so Win+Tab does not turn into Tab and Win+G stays a Windows shortcut.
                // A temporary Explorer for a packaged game still owns its Start menu.
                let target = win_target();
                let explorer = target.shell != 0;
                let chord = !target.owns(WIN_OWNER.with(|owner| owner.get())) || win_chord();
                let injected = event.flags & LLKHF_INJECTED != 0;
                let suppress = !chord && !injected && explorer;
                // Aster's Win+G / Win+Shift+Enter must reach Explorer exactly once.
                let chord = chord || (explorer && injected);
                let (consume, action) = WIN_GESTURE.with(|g| g.borrow_mut().edge(Instant::now(), side, down, chord, suppress));
                if let Some(long) = action {
                    // The hook cannot wait for the UI, log I/O or thread creation.
                    PostThreadMessageW(windows_sys::Win32::System::Threading::GetCurrentThreadId(),
                        WIN_GESTURE_MESSAGE, usize::from(long), target.window);
                }
                if consume { return 1; }
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
    }

    fn enable_windows_key(enabled: bool) {
        KEY_ENABLED.store(enabled, Ordering::Release);
        let thread = KEY_THREAD.load(Ordering::Acquire);
        if thread != 0 {
            use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_NULL};
            unsafe { PostThreadMessageW(thread, WM_NULL, 0, 0); }
        }
    }

    pub fn stop_windows_key() { enable_windows_key(false); }

    pub fn start_windows_key(app: AppHandle) {
        enable_windows_key(true);
        if KEY_APP.set(app).is_err() { return; }
        std::thread::spawn(|| unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, KillTimer, PeekMessageW, SetTimer,
                SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WM_TIMER};
            // Only one queue owns the hook. Desktop leaves this thread asleep in
            // GetMessage, with no timer, key-state sampling or keyboard hook.
            let mut message: MSG = std::mem::zeroed();
            PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
            KEY_THREAD.store(windows_sys::Win32::System::Threading::GetCurrentThreadId(), Ordering::Release);
            let mut active = false;
            let mut hook = std::ptr::null_mut();
            let mut timer = 0;
            let mut inspected: Option<(WinTarget, Instant)> = None;
            loop {
                let enabled = KEY_ENABLED.load(Ordering::Acquire);
                if enabled != active {
                    active = enabled;
                    WIN_GESTURE.with(|g| *g.borrow_mut() = WinGesture::default());
                    WIN_OWNER.with(|owner| owner.set(None));
                    inspected = None;
                    if enabled {
                        hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(windows_key), std::ptr::null_mut(), 0);
                        if hook.is_null() { crate::log::warn("Windows key: hook unavailable, using key state"); }
                        timer = SetTimer(std::ptr::null_mut(), 0, 25, None);
                        if timer == 0 { crate::log::warn("Windows key: backup timer unavailable"); }
                    } else {
                        if timer != 0 { KillTimer(std::ptr::null_mut(), timer); }
                        if !hook.is_null() { UnhookWindowsHookEx(hook); }
                    }
                }
                if GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) <= 0 { return; }
                if !active || !KEY_ENABLED.load(Ordering::Acquire) { continue; }
                if message.message == WIN_GESTURE_MESSAGE {
                    request(message.wParam != 0, message.lParam);
                    continue;
                }
                if message.message == WM_TIMER && message.wParam == timer {
                    let target = win_target();
                    if target.shell == 0 {
                        if inspected.take().is_some() { WIN_OWNER.with(|owner| owner.set(None)); }
                    } else if inspected.is_none_or(|(last, at)| last != target || at.elapsed() >= Duration::from_millis(500)) {
                        let confirmed = verify_win_target(target);
                        WIN_OWNER.with(|owner| owner.set(confirmed.then_some(target)));
                        inspected = Some((target, Instant::now()));
                    }
                    let physical = u8::from(key_down(0x5b)) | (u8::from(key_down(0x5c)) << 1);
                    let (held, idle) = WIN_GESTURE.with(|g| {
                        let g = g.borrow();
                        (g.held, g.held == 0 && !g.wait_neutral)
                    });
                    if physical == 0 && idle { continue; }
                    // If Windows silently drops a slow hook, only a physical Win
                    // press missing from it starts a fallback gesture.
                    // A temporarily active Explorer will show Start itself if
                    // the physical key did not reach our hook. Never open both.
                    let chord = !target.owns(WIN_OWNER.with(|owner| owner.get()))
                        || (held == 0 && physical != 0 && target.shell != 0) || win_chord();
                    let action = WIN_GESTURE.with(|g| g.borrow_mut().sample(Instant::now(), physical, chord));
                    if let Some(long) = action { request(long, target.window); }
                    continue;
                }
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        });
    }

    pub fn start_window_manager_shortcut(app: AppHandle) {
        const WINDOW_MANAGER_HOTKEY_ID: i32 = 1;
        std::thread::spawn(move || {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_P,
            };
            use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

            unsafe {
                let thread_queue = std::ptr::null_mut();
                if RegisterHotKey(thread_queue, WINDOW_MANAGER_HOTKEY_ID,
                    MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, u32::from(VK_P)) == 0
                {
                    crate::log::warn(&format!("Ctrl+Alt+P could not be registered: {}", std::io::Error::last_os_error()));
                    return;
                }
                let mut message: MSG = std::mem::zeroed();
                while GetMessageW(&mut message, thread_queue, 0, 0) > 0 {
                    if message.message != WM_HOTKEY || message.wParam != WINDOW_MANAGER_HOTKEY_ID as usize
                        || !super::input_available()
                    {
                        continue;
                    }
                    if dismiss_for_panel(&app) {
                        std::thread::sleep(Duration::from_millis(120));
                    }
                    let handle = app.clone();
                    let _ = app.run_on_main_thread(move || show(&handle, true, true));
                }
                UnregisterHotKey(thread_queue, WINDOW_MANAGER_HOTKEY_ID);
            }
        });
    }

    fn window_pid(hwnd: HWND) -> u32 {
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        owner
    }

    pub(crate) fn focus_from_guide_gesture(target: HWND, previous: HWND) -> bool {
        use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_NULL};

        unsafe {
            if previous.is_null() || GetForegroundWindow() != previous { return false; }
            let current = GetCurrentThreadId();
            let foreground = GetWindowThreadProcessId(previous, std::ptr::null_mut());
            // A suppressed system key is never delivered to Aster's window. Couple focus only
            // with the responsive foreground window from that gesture and detach immediately.
            if foreground == 0 || foreground == current
                || SendMessageTimeoutW(previous, WM_NULL, 0, 0, SMTO_ABORTIFHUNG | SMTO_BLOCK, 100, std::ptr::null_mut()) == 0
                || GetForegroundWindow() != previous
                || AttachThreadInput(current, foreground, 1) == 0
            {
                return false;
            }
            let focused = SetForegroundWindow(target) != 0;
            AttachThreadInput(current, foreground, 0);
            focused || GetForegroundWindow() == target
        }
    }

    fn same_hosted_game(pending: Presentation, window: HWND) -> bool {
        let Some(game) = pending.game.filter(|game| game.pid != pending.previous_pid) else { return true; };
        // Different apps can share ApplicationFrameHost.exe. Its PID alone is
        // not an identity for either the frame or the process drawing into it.
        pending.previous == window as isize && pending.previous_creation.is_some()
            && window_pid(window) == pending.previous_pid
            && crate::launch_curtain::live_process_creation(pending.previous_pid) == pending.previous_creation
            && (crate::launch_curtain::frame_renderer(window, pending.previous_pid, None, &[game])
                == Some((game.pid, game.created)) || crate::launch_curtain::same_frame_app(window, game))
    }

    // A UWP frame can keep keyboard focus on the game's CoreWindow. Connecting
    // to the host alone then fails, even though Windows still reports its frame
    // as foreground. Bind this attempt to the actual game and the original Home
    // request. Never send a key or move an unrelated window.
    fn retry_panel_focus(target: HWND, previous: HWND, pending: Presentation, input: Option<u32>) -> bool {
        let Some(game) = pending.game else {
            let focused = pending.retry_focus && focus_from_guide_gesture(target, previous);
            crate::log::info(&format!("Home focus recovery: dashboard={} queue=ordinary retry={} focused={focused}",
                pending.dashboard, pending.retry_focus));
            return focused;
        };
        retry_game_focus(target, previous, game, pending.previous_pid, pending.previous_creation, input,
            pending.dashboard, || pending.previous == previous as isize && PRESENTATION.lock().unwrap()
                .is_some_and(|p| p.id == pending.id && p.phase == Phase::Waiting))
    }

    fn focus_window_class(hwnd: HWND) -> String {
        if hwnd.is_null() { return String::from("none"); }
        let mut class = [0u16; 96];
        let len = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW(
            hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
        String::from_utf16_lossy(&class[..len])
    }

    // ApplicationFrameHost can keep a CoreWindow outside its child tree.
    // Consider only a unique visible surface belonging to the verified process.
    fn game_core_window(frame: HWND, pid: u32, active: HWND, focused: HWND) -> Option<HWND> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumChildWindows, EnumWindows, IsWindowVisible};
        struct Candidates { pid: u32, first: Option<HWND>, ambiguous: bool }
        unsafe extern "system" fn collect(window: HWND, data: isize) -> i32 {
            let found = unsafe { &mut *(data as *mut Candidates) };
            if !window.is_null() && window_pid(window) == found.pid
                && unsafe { IsWindowVisible(window) } != 0
                && focus_window_class(window) == "Windows.UI.Core.CoreWindow" {
                if found.first.is_some_and(|other| other != window) {
                    found.ambiguous = true;
                    return 0;
                }
                found.first = Some(window);
            }
            1
        }
        let mut found = Candidates { pid, first: None, ambiguous: false };
        let data = &mut found as *mut Candidates as isize;
        unsafe {
            collect(active, data);
            collect(focused, data);
            EnumChildWindows(frame, Some(collect), data);
            // EnumWindows may omit packaged windows, hence also the GUI queue above.
            if !found.ambiguous { EnumWindows(Some(collect), data); }
        }
        found.first.filter(|_| !found.ambiguous)
    }

    fn retry_game_focus(target: HWND, previous: HWND, game: crate::audio_devices::GameProcess,
        owner: u32, previous_creation: Option<u64>, input: Option<u32>, dashboard: bool,
        still_requested: impl Fn() -> bool) -> bool {
        use windows_sys::Win32::{
            System::Threading::{AttachThreadInput, GetCurrentThreadId},
            UI::{Input::KeyboardAndMouse::SetActiveWindow,
                WindowsAndMessaging::{BringWindowToTop, GetGUIThreadInfo, GUITHREADINFO, IsChild,
                    IsHungAppWindow, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE}},
        };
        let hosted = game.pid != owner;
        let valid = || {
            if !super::input_available() || window_pid(target) != std::process::id()
                || window_pid(previous) != owner || unsafe { GetForegroundWindow() } != previous {
                return false;
            }
            let birth = crate::launch_curtain::live_process_creation(owner);
            let matches = if hosted {
                crate::launch_curtain::frame_renderer(previous, owner, None, &[game])
                    == Some((game.pid, game.created))
            } else { birth == Some(game.created) };
            let waiting = still_requested();
            game_focus_allowed(previous as isize, unsafe { GetForegroundWindow() } as isize,
                previous_creation, birth, input, last_user_input(), waiting, matches)
        };
        if !valid() {
            crate::log::info("Home focus recovery: foreground, input or game changed");
            return false;
        }
        let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        unsafe {
            let queue = GetGUIThreadInfo(0, &mut info) != 0;
            let core = if hosted && queue {
                game_core_window(previous, game.pid, info.hwndActive, info.hwndFocus)
            } else { None };
            crate::log::info(&format!("Home focus queues: hosted={hosted} core={} active={}/{} focus={}/{}",
                core.is_some(), focus_window_class(info.hwndActive), window_pid(info.hwndActive),
                focus_window_class(info.hwndFocus), window_pid(info.hwndFocus)));
            if !queue
                || (info.hwndActive != previous && Some(info.hwndActive) != core
                    && !(IsChild(previous, info.hwndActive) != 0 && window_pid(info.hwndActive) == game.pid))
                || info.flags & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE) != 0
                || IsHungAppWindow(previous) != 0 {
                crate::log::info("Home focus recovery: no responsive foreground queue or system menu in use");
                return false;
            }
            let root = GetWindowThreadProcessId(previous, std::ptr::null_mut());
            let child = core.unwrap_or(info.hwndFocus);
            let belongs = || {
                if hosted {
                    core == Some(child) && IsWindowVisible(child) != 0
                        && focus_window_class(child) == "Windows.UI.Core.CoreWindow"
                } else { IsChild(previous, child) != 0 }
            };
            let child_thread = GetWindowThreadProcessId(child, std::ptr::null_mut());
            let game_child = belongs() && window_pid(child) == game.pid && IsHungAppWindow(child) == 0;
            let current = GetCurrentThreadId();
            for thread in focus_threads(root, child_thread, game_child) {
                if thread == 0 || thread == current { continue; }
                if GetForegroundWindow() == target { return true; }
                if !valid() { return false; }
                if thread != root && (!belongs() || window_pid(child) != game.pid
                    || GetWindowThreadProcessId(child, std::ptr::null_mut()) != thread) { continue; }
                let attached = AttachThreadInput(current, thread, 1) != 0;
                let error = if attached { 0 } else { windows_sys::Win32::Foundation::GetLastError() };
                if attached {
                    if GetForegroundWindow() == previous && last_user_input() == input { SetActiveWindow(target); }
                    if GetForegroundWindow() == previous && last_user_input() == input { BringWindowToTop(target); }
                    if GetForegroundWindow() == previous && last_user_input() == input { SetForegroundWindow(target); }
                    AttachThreadInput(current, thread, 0);
                }
                let focused = GetForegroundWindow() == target;
                crate::log::info(&format!("Home focus recovery: dashboard={} hosted={hosted} queue={} attached={attached} focused={focused} error={error}",
                    dashboard, if thread == root { "frame" } else { "game" }));
                if focused { return true; }
            }
            // A Store game runs isolated: Windows refuses to attach to it (error 5). Ask again the way Windows
            // honours, after a key nobody sees (0xE8), as the window manager does (launcher::focus_window_firmly).
            if hosted && valid() {
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP};
                let key = |flags| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0xE8, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } };
                let taps = [key(0), key(KEYEVENTF_KEYUP)];
                // Aster's own key is not the player's input.
                note_pad_activity();
                SendInput(taps.len() as u32, taps.as_ptr(), std::mem::size_of::<windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT>() as i32);
                note_pad_activity();
                let focused = GetForegroundWindow() == previous && SetForegroundWindow(target) != 0 || GetForegroundWindow() == target;
                crate::log::info(&format!("Home focus recovery: dashboard={dashboard} hosted=true queue=silent-key focused={focused}"));
                if focused { return true; }
            }
        }
        false
    }

    fn controller_scope(app: &AppHandle, foreground: HWND) -> Option<Scope> {
        if foreground.is_null() || presented() { return None; }
        if crate::steam_dialog_frame::framed() == Some(foreground) {
            return crate::steam_dialog_frame::controller_target(foreground).map(Scope::SteamPrompt);
        }
        if crate::amazon_games::signin::owns(foreground) || crate::artwork_account::owns(foreground) { return Some(Scope::AccountPanel); }
        if crate::login_window::owns(foreground) { return Some(Scope::Browser); }
        if crate::launch_curtain::configuration_navigation_window(foreground) {
            if !super::gamepad_connected() { return None; }
            if !crate::app_controller::permits_game_input(foreground) {
                let state = app.state::<crate::store::AppState>();
                let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
                crate::setup_pad::sync_preference(&user.settings);
            }
            return Some(Scope::configuration(foreground));
        }
        if super::gamepad_connected() {
            if let Some(dialog) = crate::game_dialog::tracked(foreground) {
                return (!crate::xenia_prompt::presented() && crate::app_controller::permits_game_input(foreground))
                    .then_some(Scope::GameDialog(dialog));
            }
        }
        if crate::launcher::native_dialog_navigation_window(app, foreground) {
            return Some(Scope::Application);
        }
        if crate::launcher::app_navigation_window(foreground) {
            return Some(if crate::launcher::browser_navigation_window(foreground) { Scope::Browser } else { Scope::Application });
        }
        None
    }

    fn cloak(hwnd: HWND, hidden: bool) -> bool {
        let value = i32::from(hidden);
        unsafe {
            DwmSetWindowAttribute(hwnd, DWMWA_CLOAK as u32, (&value as *const i32).cast(),
                std::mem::size_of_val(&value) as u32) >= 0
        }
    }

    fn take_waiting(id: u32) -> Option<Presentation> {
        let mut state = PRESENTATION.lock().unwrap();
        if state.is_some_and(|item| item.id == id && item.phase == Phase::Waiting) { state.take() } else { None }
    }

    fn restore_main_visibility(app: &AppHandle, pending: Presentation) {
        if !pending.cloaked { return; }
        if let Some(hwnd) = app.get_window("main").and_then(|window| window.hwnd().ok()) {
            unsafe { ShowWindow(hwnd.0, SW_SHOWMINNOACTIVE) };
            cloak(hwnd.0, false);
        }
    }

    fn abort_wait(app: &AppHandle, pending: Presentation) {
        thaw_under_panel();
        crate::lossless_scaling::on_panel_closed(false);
        take_waiting(pending.id);
        if let Some(window) = app.get_webview_window(PANEL_WINDOW) { let _ = window.destroy(); }
        restore_main_visibility(app, pending);
    }

    pub(super) fn panel_destroyed(app: &AppHandle, hwnd: Option<isize>) {
        thaw_under_panel();
        crate::lossless_scaling::on_panel_closed(false);
        let pending = {
            let mut state = PRESENTATION.lock().unwrap();
            if state.is_some_and(|item| item.detached && (hwnd == Some(item.surface)
                || unsafe { IsWindow(item.surface as HWND) } == 0)) { state.take() } else { None }
        };
        if let Some(pending) = pending {
            release_opening_frame(pending.id);
            restore_main_visibility(app, pending);
        }
    }

    fn is_main_window(app: &AppHandle, window: HWND) -> bool {
        !window.is_null() && app.get_window("main").and_then(|main| main.hwnd().ok()).is_some_and(|main| main.0 == window)
    }

    pub(super) fn panel_blurred(app: &AppHandle, hwnd: isize) {
        let state = *PRESENTATION.lock().unwrap();
        let Some(pending) = state.filter(|item| item.detached && item.surface == hwnd) else { return; };
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(45)).await;
            let _ = super::on_main(app, move |app| {
                let state = *PRESENTATION.lock().unwrap();
                if !state.is_some_and(|item| item.id == pending.id && item.surface == hwnd && item.phase == Phase::Visible) { return; }
                let foreground = unsafe { GetForegroundWindow() };
                if foreground.is_null() || foreground as isize == hwnd { return; }
                // Andrea, 17 Dec (Syndicate): «il pannello di controllo non ha il focus e non lo posso comandare».
                // An exclusive game that switches display mode hands activation to the next window, Aster's own
                // main one, while the popup stays on top: the pad then belonged to neither. Same process, so the
                // focus can simply be taken back by the popup.
                if is_main_window(app, foreground) {
                    let popup = hwnd as HWND;
                    let taken = unsafe { SetForegroundWindow(popup) != 0 || GetForegroundWindow() == popup };
                    if taken { if let Some(view) = app.get_webview(PANEL_WINDOW) { let _ = view.set_focus(); } }
                    crate::log::info(&format!("Control Center focus taken back from Aster's main window: {taken}"));
                    if taken { return; }
                }
                // Let the activation watchdog handle the exclusive-fullscreen minimize only during
                // opening. A later Alt+Tab always releases the overlay.
                if pending.activation.is_some_and(|(at, input)| at.elapsed() < Duration::from_millis(800)
                    && last_user_input() == Some(input)) && unsafe { IsIconic(pending.previous as HWND) } != 0 { return; }
                if let Some(window) = app.get_webview_window(PANEL_WINDOW) { let _ = window.destroy(); }
            }).await;
        });
    }

    static LAST_GUIDE_SAMPLE: Mutex<Option<Instant>> = Mutex::new(None);
    pub(super) fn sampled_guide() -> bool {
        LAST_GUIDE_SAMPLE.lock().unwrap().is_some_and(|at| at.elapsed() <= Duration::from_millis(220))
    }

    fn dismiss_for_panel(app: &AppHandle) -> bool {
        if crate::xenia_prompt::presented() { return false; }
        let Some(id) = crate::launch_curtain::dismiss_all() else { return false; };
        let _ = app.emit_to("main", "game-launch-dismiss", id);
        true
    }

    // A Home press while the host is yielding belongs to this presentation only.
    // Keep parity, not a queue of future presses that could reach another screen.
    static DEFERRED_HOME: Mutex<Option<u32>> = Mutex::new(None);

    fn toggle_ticket(slot: &mut Option<u32>, id: u32) {
        *slot = (*slot != Some(id)).then_some(id);
    }

    fn consume_ticket(id: u32) -> bool {
        let mut slot = DEFERRED_HOME.lock().unwrap();
        if *slot != Some(id) { return false; }
        *slot = None;
        true
    }

    #[test]
    fn fast_home_is_bound_to_one_ticket_and_preserves_parity() {
        let mut slot = None;
        for n in 1..=12 {
            toggle_ticket(&mut slot, 7);
            assert_eq!(slot, (n % 2 == 1).then_some(7));
        }
        toggle_ticket(&mut slot, 7);
        toggle_ticket(&mut slot, 8);
        assert_eq!(slot, Some(8));
    }

    pub(super) fn finish_panel_open(app: &AppHandle, id: u32) {
        if !PRESENTATION.lock().unwrap().is_some_and(|p| p.id == id && !p.dashboard
            && p.phase == Phase::Visible && p.login.is_none()) || !consume_ticket(id) { return; }
        let _ = app.emit_to("main", "aster-guide", serde_json::json!({ "closeTicket": id }));
        crate::log::info(&format!("Home deferred close id={id}"));
    }

    // Handing the game back after the separate Control Center window closes can take well over
    // a second (an exclusive fullscreen title restoring its display mode). Home pressed meanwhile
    // is a new request, not a press to replay once the game is back: it ends that return and the
    // Control Center opens again at once. The restore still running sees another owner and stops
    // without reporting a failure.
    static SUPERSEDED: Mutex<Option<u32>> = Mutex::new(None);

    pub(super) fn superseded(id: u32) -> bool { *SUPERSEDED.lock().unwrap() == Some(id) }

    fn supersedes_return(game_panel: bool, returning: bool, detached: bool) -> bool {
        game_panel && returning && detached
    }

    #[test]
    fn only_a_game_panel_handing_back_is_superseded() {
        assert!(supersedes_return(true, true, true));
        // Still opening: parity decides, so open then Home closes once it is up.
        assert!(!supersedes_return(true, false, true));
        // Inside Aster's own window the window state is shared with the next presentation.
        assert!(!supersedes_return(true, true, false));
        // The window manager, a sign-in screen or no confirmed game keep their own handling.
        assert!(!supersedes_return(false, true, true));
    }

    // Ends a detached return when the game itself is in front, or can be put there because only
    // the closing popup (or nothing) stands in front of it. Anything else keeps the old return.
    fn take_return(app: &AppHandle, p: Presentation) -> bool {
        if crate::launch_curtain::live_process_creation(p.previous_pid) != p.previous_creation { return false; }
        let original = p.previous as HWND;
        let target = if hosted_target(p) {
            same_hosted_game(p, original).then_some(original)
        } else if unsafe { IsWindow(original) != 0 } && window_pid(original) == p.previous_pid { Some(original) }
            else { crate::launcher::main_windows(&[p.previous_pid]).into_iter().next() };
        let Some(target) = target else { return false };
        let foreground = unsafe { GetForegroundWindow() };
        if window_pid(foreground) != p.previous_pid {
            if !foreground.is_null() && foreground as isize != p.surface { return false; }
            crate::launcher::focus_window(target);
        }
        if window_pid(unsafe { GetForegroundWindow() }) != p.previous_pid { return false; }
        {
            let mut state = PRESENTATION.lock().unwrap();
            if !state.is_some_and(|item| item.id == p.id && item.phase == Phase::Returning) { return false; }
            *state = None;
        }
        *SUPERSEDED.lock().unwrap() = Some(p.id);
        release_opening_frame(p.id);
        restore_main_visibility(app, p);
        // The popup is not in front, so destroying it moves no focus. A new one cannot open
        // while it exists.
        if let Some(popup) = app.get_webview_window(PANEL_WINDOW) { let _ = popup.destroy(); }
        crate::log::info(&format!("Home supersedes return id={} iconic={} elapsed_ms={}", p.id,
            unsafe { IsIconic(target) } != 0, p.asked.elapsed().as_millis()));
        true
    }

    // What a return that will not finish is waiting for, for the log.
    pub(super) fn describe_return() -> String {
        let Some(p) = *PRESENTATION.lock().unwrap() else { return "ended".into() };
        let foreground = unsafe { GetForegroundWindow() };
        let original = p.previous as HWND;
        format!("returning={} detached={} foreground_is_popup={} foreground_owner={} foreground_is_game={} iconic={} visible={}",
            p.phase == Phase::Returning, p.detached, foreground as isize == p.surface,
            window_pid(foreground) == p.previous_pid, foreground == original,
            unsafe { IsIconic(original) } != 0, unsafe { IsWindowVisible(original) } != 0)
    }

    fn show(app: &AppHandle, dashboard: bool, from_windows_key: bool) {
        show_for(app, dashboard, from_windows_key, None);
    }

    fn show_for(app: &AppHandle, dashboard: bool, from_windows_key: bool, returning: Option<Presentation>) {
        if !super::input_available() { return; }
        let asked = Instant::now();
        let event = if dashboard { "aster-dashboard" } else { "aster-guide" };
        let Some(window) = app.get_window("main") else { return };
        let Ok(hwnd) = window.hwnd() else { return };
        let presentation = *PRESENTATION.lock().unwrap();
        let mut phase = presentation.map(|item| item.phase);
        let mut returning = returning;
        if let Some(p) = presentation.filter(|p| matches!(p.phase, Phase::Waiting | Phase::Returning)) {
            let game_panel = !dashboard && !p.dashboard && p.login.is_none() && p.game.is_some();
            if supersedes_return(game_panel, p.phase == Phase::Returning, p.detached) && take_return(app, p) {
                // The new request wins over the hand-back still in progress.
                phase = None;
                returning = returning.or(Some(p));
            } else {
                if game_panel {
                    toggle_ticket(&mut DEFERRED_HOME.lock().unwrap(), p.id);
                    crate::log::info(&format!("Home deferred id={} returning={}", p.id, p.phase == Phase::Returning));
                } else {
                    crate::log::info(&format!("Home ignored while presentation id={} is {:?} dashboard={dashboard}", p.id, p.phase));
                }
                return;
            }
        }
        let foreground = unsafe { GetForegroundWindow() };
        if !dashboard && crate::notice_overlay::request_options(app, foreground) { return; }
        if !dashboard && crate::launcher::xbox_game_bar(app, foreground) {
            if crate::app_controller::open_game_bar(foreground) { return; }
        }
        // Tab and the Windows key do not pass through the controller loop.
        dismiss_for_panel(app);
        let login = login_surface(foreground);
        // A visible presentation with another program in front was left behind: the panel closed
        // without guide_restore, or the game took the foreground back. Aster is then topmost but
        // not focused, so the game would keep the pad under the panel. Release it and present anew.
        if phase == Some(Phase::Visible) && super::guide_gesture::presentation_left_behind(foreground == hwnd.0, window_pid(foreground), std::process::id()) {
            let mut state = PRESENTATION.lock().unwrap();
            if state.is_some_and(|item| item.phase == Phase::Visible && item.login.is_none()) {
                let left = state.take().expect("visible presentation");
                let detached = left.detached;
                drop(state);
                release_opening_frame(left.id);
                if detached {
                    if let Some(popup) = app.get_webview_window(PANEL_WINDOW) { let _ = popup.destroy(); }
                }
                crate::log::warn("Home presentation was left open behind another window; presenting again");
                let _ = window.set_always_on_top(false);
                phase = None;
            }
        }
        // Andrea, 16 Dec (Assassin's Creed Syndicate): while a game switches display modes Windows can be
        // left with no window in front at all, and every Home was dropped here without a trace. The window
        // manager is the player's last way out: Aster comes forward and opens it in its own window.
        let mut nothing_in_front = foreground.is_null() || window_pid(foreground) == 0;
        // The game is still running behind: it goes back in front, and the panel opens over it as usual.
        if nothing_in_front && crate::launcher::bring_running_game_forward() { nothing_in_front = false; }
        if nothing_in_front {
            crate::log::warn(&format!("Home with no window in front ({}): Aster comes forward",
                if dashboard { "window manager" } else { "Control Center" }));
            crate::launcher::to_front(app);
            let _ = window.set_focus();
        }
        // The Control Center is always its own window over whatever is in front, Aster included
        // (Andrea, 9 Dec, request 103): Aster's page is never brought forward under it. Only the window
        // manager (dashboard) still opens inside Aster's window.
        let foreground = unsafe { GetForegroundWindow() };
        if phase == Some(Phase::Visible) || (dashboard && foreground == hwnd.0 && login.is_none()) {
            if from_windows_key && !dashboard {
                let _ = app.emit_to("main", event, serde_json::json!({ "windowsKey": null }));
            } else {
                let _ = app.emit_to("main", event, None::<u32>);
            }
            return;
        }
        let previous_pid = window_pid(foreground);
        let own = previous_pid == std::process::id();
        let panel = app.get_webview_window(PANEL_WINDOW).and_then(|popup| popup.hwnd().ok()).map(|popup| popup.0);
        if previous_pid == 0 {
            // Windows did not hand Aster the foreground either: Aster's window is still the one on screen,
            // and its pad is read natively, so the screen opens there rather than not at all.
            crate::log::warn(&format!("Home with no window in front after Aster asked for it: opening {} inside Aster's window",
                if dashboard { "the window manager" } else { "the Control Center" }));
            let _ = app.emit_to("main", event, None::<u32>);
            return;
        }
        if own && login.is_none() && (dashboard || panel == Some(foreground)) {
            crate::log::info(&format!("Home ignored: Aster is in front and {} is already showing",
                if dashboard { "the window manager" } else { "its panel" }));
            return;
        }
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        *DEFERRED_HOME.lock().unwrap() = None;
        let was_minimized = unsafe { IsIconic(hwnd.0) } != 0;
        let previous_creation = crate::launch_curtain::live_process_creation(previous_pid);
        let game = if !own && login.is_none() {
            crate::launcher::confirmed_foreground_game(app, foreground)
        } else { None };
        // A second Home can arrive before Windows restores the UWP frame.
        // Carry over the first geometry only for the same live renderer and host.
        let prior = returning.filter(|r| r.hosted_full && r.previous == foreground as isize
            && r.previous_pid == previous_pid && r.previous_creation.is_some()
            && r.previous_creation == previous_creation && game.is_some() && game == r.game
            && same_hosted_game(*r, foreground));
        let cloaked = was_minimized && cloak(hwnd.0, true);
        if cloaked { unsafe { ShowWindow(hwnd.0, SW_SHOWNOACTIVATE) }; }
        let pending = Presentation { id, previous: foreground as isize, previous_pid, login, dashboard, asked,
            retry_focus: from_windows_key || (!dashboard && login.is_none() && !own), was_minimized, cloaked,
            detached: false, surface: hwnd.0 as isize, previous_creation, game, activation: None,
            hosted_full: prior.is_some() || game.is_some_and(|g| g.pid != previous_pid)
                && crate::gaming_mode::hosted_shape(foreground) == Some(true),
            original_aspect: prior.and_then(|r| r.original_aspect).or_else(|| game.and_then(|_| monitor_aspect(foreground))),
            selected_original: false, releasing_dashboard: false,
            phase: Phase::Waiting };
        *PRESENTATION.lock().unwrap() = Some(pending);
        crate::webview_memory::panel_requested(app);
        let sent = if from_windows_key && !dashboard {
            app.emit_to("main", event, serde_json::json!({ "windowsKey": id }))
        } else {
            app.emit_to("main", event, Some(id))
        };
        if sent.is_err() {
            take_waiting(id);
            abort_wait(app, pending);
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            // A background WebView can take a moment to resume delivering IPC.
            tokio::time::sleep(Duration::from_secs(4)).await;
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Some(pending) = take_waiting(id) {
                    crate::log::warn("Home presentation timed out waiting for the interface");
                    abort_wait(&handle, pending);
                }
            });
        });
    }

    pub(super) fn detached_requested(app: &AppHandle, id: u32) -> bool {
        if !super::input_available() { return false; }
        let waiting = *PRESENTATION.lock().unwrap();
        let Some(pending) = waiting.filter(|item| item.id == id && item.phase == Phase::Waiting
            && !item.dashboard && item.login.is_none()) else { return false; };
        // Any program in front, not only a recognised game: an app, a film, a Windows program, Aster
        // itself. The process must still be the one that was in front when Home was pressed (its start
        // time, when Windows lets Aster read it, as for an elevated program it may not).
        let foreground = unsafe { GetForegroundWindow() };
        let panel = app.get_webview_window(PANEL_WINDOW).and_then(|popup| popup.hwnd().ok()).map(|popup| popup.0);
        !foreground.is_null() && panel != Some(foreground)
            && window_pid(foreground) == pending.previous_pid
            && crate::launch_curtain::live_process_creation(pending.previous_pid) == pending.previous_creation
    }

    // Size the hidden host before WebView2 renders the first layout. A simultaneous
    // resize + show can otherwise expose the old 800 x 600 backing surface.
    fn fit_panel(hwnd: HWND, previous: HWND, show: bool) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOZORDER;
        let monitor = unsafe { MonitorFromWindow(previous, MONITOR_DEFAULTTONEAREST) };
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if previous.is_null() || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 { return false; }
        let rect = info.rcMonitor;
        let flags = SWP_NOACTIVATE | if show { SWP_SHOWWINDOW } else { SWP_NOZORDER };
        unsafe { SetWindowPos(hwnd, HWND_TOPMOST, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, flags) != 0 }
    }

    // The exclusive game can return the monitor *after* the panel has taken focus.
    // Reconcile physical pixels without activating, moving up the stack, or changing
    // the logical layout of a panel that already fits. Never reuse an old ticket.
    pub(super) fn panel_layout(app: &AppHandle, id: u32, previous_dpi: Option<u32>) -> Option<(u32, u32, bool, u32)> {
        use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
        let active = *PRESENTATION.lock().unwrap();
        let pending = active.filter(|p| p.id == id && p.detached && p.phase == Phase::Visible)?;
        let panel = app.get_webview_window(PANEL_WINDOW)?;
        let hwnd = panel.hwnd().ok()?.0;
        if pending.surface != hwnd as isize || unsafe { IsIconic(hwnd) } != 0 { return None; }
        let previous = pending.previous as HWND;
        let original = window_pid(previous) == pending.previous_pid;
        let monitor = unsafe { MonitorFromWindow(if original { previous } else { hwnd }, MONITOR_DEFAULTTONEAREST) };
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 { return None; }
        let size = unsafe { crate::fullscreen_layout::fit_window(hwnd, info.rcMonitor) }?;
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi == 0 { return None; }
        let view = app.get_webview(PANEL_WINDOW)?;
        if previous_dpi != Some(dpi) || view.size().ok() != Some(size) {
            view.set_bounds(tauri::Rect { position: tauri::PhysicalPosition::new(0, 0).into(),
                size: size.into() }).ok()?;
            let zoom = crate::fullscreen_layout::zoom_for(size.width as f64, size.height as f64, dpi as f64 / 96.0);
            view.set_zoom(zoom).ok()?;
        }
        let backed = PANEL_BLACK.with(|slot| {
            let guard = slot.borrow_mut();
            let Some((ticket, layer)) = guard.as_ref() else { return false; };
            if *ticket != id { return false; }
            layer.fit_behind(hwnd, info.rcMonitor);
            true
        });
        let opaque = backed || !original || unsafe { IsIconic(previous) } != 0;
        Some((size.width, size.height, opaque, dpi))
    }

    // A fullscreen transition can drop WS_EX_TOPMOST while the main window
    // still owns keyboard focus. Tao can cache the old flag. Repair stacking
    // only, without resizing or activating a different surface.
    fn repair_for_game(topmost: bool, hit: isize, previous: isize, same_owner: bool) -> bool {
        same_owner && previous != 0 && (!topmost || hit == previous)
    }

    #[test]
    fn repair_only_for_the_verified_game_covering_its_dashboard() {
        assert!(repair_for_game(false, 0, 7, true));
        assert!(repair_for_game(true, 7, 7, true));
        assert!(!repair_for_game(true, 8, 7, true));
        assert!(!repair_for_game(true, 7, 7, false));
        assert!(!repair_for_game(false, 0, 0, true));
    }

    // Restoring an immersive host can raise its input surface for one frame,
    // leaving both windows TOPMOST. Inspect the same root as pointer routing.
    fn covering_root(hwnd: HWND) -> isize {
        use windows_sys::Win32::UI::WindowsAndMessaging::{WindowFromPoint, GetAncestor, GA_ROOT, GetWindowRect};
        use windows_sys::Win32::Foundation::{POINT, RECT};
        let mut r = RECT::default();
        unsafe {
            if GetWindowRect(hwnd, &mut r) == 0 { return 0; }
            let point = POINT { x: r.left + (r.right - r.left) / 5, y: r.top + (r.bottom - r.top) / 5 };
            GetAncestor(WindowFromPoint(point), GA_ROOT) as isize
        }
    }

    fn repair_dashboard_order(id: u32) {
        let Some(p) = PRESENTATION.lock().unwrap().filter(|p| p.id == id
            && p.phase == Phase::Visible && p.dashboard && !p.detached
            && !p.releasing_dashboard && p.login.is_none() && p.game.is_some()) else { return };
        let hwnd = p.surface as HWND;
        unsafe {
            if hwnd.is_null() || GetForegroundWindow() != hwnd || IsIconic(hwnd) != 0
                || IsWindowVisible(hwnd) == 0 || window_pid(hwnd) != std::process::id()
                || window_pid(p.previous as HWND) != p.previous_pid { return; }
            let topmost = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST as isize != 0;
            let hit = if topmost { covering_root(hwnd) } else { 0 };
            if topmost && hit != p.previous { return; }
            let same = p.previous_creation.is_some()
                && crate::launch_curtain::live_process_creation(p.previous_pid) == p.previous_creation
                && same_hosted_game(p, p.previous as HWND);
            if !repair_for_game(topmost, hit, p.previous, same) || GetForegroundWindow() != hwnd { return; }
            let raised = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER) != 0;
            crate::log::info(&format!("Home dashboard order: id={id} repaired={raised} already_top={topmost}"));
        }
    }

    pub(super) fn refresh_panel(app: &AppHandle) {
        let Some((id, detached)) = PRESENTATION.lock().unwrap().filter(|p| p.phase == Phase::Visible
            && (p.detached || p.dashboard)).map(|p| (p.id, p.detached)) else { return };
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if !detached { repair_dashboard_order(id); return; }
            if let Some((w,h,opaque,dpi)) = panel_layout(&handle, id, None) {
                crate::log::info(&format!("Control Center display {id}: {w}x{h} dpi={dpi} opaque={opaque}"));
                if opaque {
                    if let Some(view) = handle.get_webview(PANEL_WINDOW) {
                        let _ = view.eval("document.getElementById('aster-control-center-root')?.setAttribute('data-opaque','')");
                    }
                }
            }
        });
    }

    pub(super) fn panel_popup(app: &AppHandle, url: tauri::Url, features: tauri::webview::NewWindowFeatures)
        -> tauri::webview::NewWindowResponse<tauri::Wry> {
        use tauri::webview::NewWindowResponse;
        // Andrea, 11 Dec (E83): every Control Center opened over a game fell back inside Aster's window
        // («popup-denied») with no reason in the log. Each refusal now names itself.
        let deny = |why: &str| { crate::log::warn(&format!("Control Center separate window refused: {why}")); NewWindowResponse::Deny };
        // R146: refused 15 times out of 15 with «main page address unavailable». The main window hosts other
        // WebViews too, and then get_webview_window("main") finds nothing: the page is asked as a WebView, and
        // its address is the one it gave when it asked for the panel.
        let remembered = super::MAIN_PAGE.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(main_url) = remembered.or_else(|| app.get_webview("main").and_then(|main| main.url().ok()))
            else { return deny("main page address unavailable"); };
        if url.origin() != main_url.origin() || url.path() != "/control-center-window.html" || url.fragment().is_some() {
            return deny(&format!("unexpected address (origin match: {}, path: {})", url.origin() == main_url.origin(), url.path()));
        }
        let mut query = url.query_pairs();
        let Some((key, ticket)) = query.next() else { return deny("no ticket"); };
        let Ok(ticket) = ticket.parse::<u32>() else { return deny("ticket unreadable"); };
        if key != "ticket" || query.next().is_some() { return deny("unexpected query"); }
        if !detached_requested(app, ticket) { return deny("request no longer valid when the window was asked for"); }
        if app.get_webview_window(PANEL_WINDOW).is_some() { return deny("a previous panel window is still open"); }
        let Ok(blank) = "about:blank".parse::<tauri::Url>() else { return NewWindowResponse::Deny; };
        let allowed = url.clone();
        let window = tauri::WebviewWindowBuilder::new(app, PANEL_WINDOW, tauri::WebviewUrl::External(blank))
            .window_features(features)
            .title("Aster").decorations(false).visible(false).focused(false)
            .skip_taskbar(true).transparent(true).shadow(false).resizable(false)
            .on_navigation(move |next| next == &allowed || next.as_str() == "about:blank")
            .on_new_window(|_, _| NewWindowResponse::Deny).build();
        match window {
            Ok(window) => {
                if !window.hwnd().is_ok_and(|hwnd| fit_panel(hwnd.0, unsafe { GetForegroundWindow() }, false)) {
                    let _ = window.destroy();
                    return deny("initial monitor geometry");
                }
                NewWindowResponse::Create { window }
            }
            Err(error) => {
                crate::log::warn(&format!("Control Center separate window: {error}"));
                NewWindowResponse::Deny
            }
        }
    }

    /// Request 145: the separate window is refused without a word, and the panel then opens inside
    /// Aster's window. Each refusal names its step in the log.
    fn detached_refused(step: &str) -> bool {
        crate::log::warn(&format!("Control Center separate window refused: {step}"));
        false
    }

    // ApplicationFrameHost can own several unrelated windows. The frame may
    // have no enumerated CoreWindow even while the game is visible (Cuphead).
    pub(crate) fn hosted_window_game(hwnd: isize) -> Option<crate::audio_devices::GameProcess> {
        let pending = (*PRESENTATION.lock().unwrap())?;
        let game = pending.game?;
        if pending.previous != hwnd || game.pid == pending.previous_pid || !same_hosted_game(pending, hwnd as HWND) {
            return None;
        }
        Some(game)
    }

    // A display change may be queued while Tao is lowering the main window.
    // Keep that specific presentation out of the repair path until dismissal.
    pub(crate) fn begin_dashboard_release() -> Option<u32> {
        let mut state = PRESENTATION.lock().unwrap();
        let p = state.as_mut().filter(|p| p.dashboard && p.phase == Phase::Visible)?;
        p.releasing_dashboard = true;
        Some(p.id)
    }

    // Do not wait for DWM on the UI thread, or while holding PRESENTATION.
    pub(crate) fn resume_dashboard_projection(id: u32, handle: isize, pid: u32, created: u64) -> bool {
        let target = handle as HWND;
        let same = || current_request() == Some(id) && unsafe { GetForegroundWindow() == target
            && IsWindowVisible(target) != 0 && IsIconic(target) == 0
            && windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(target) != 0 }
            && window_pid(target) == pid && crate::launch_curtain::live_process_creation(pid) == Some(created)
            && crate::app_controller::input_desktop_matches();
        if !same() { return false; }
        let started = Instant::now();
        let parked = crate::launch_curtain::has_projection(target);
        let ready = if parked { crate::launch_curtain::resume_projection(target) }
            else { crate::launch_curtain::wait_new_projection(target, pid, created, Duration::from_millis(700)) };
        crate::log::info(&format!("dashboard projection: id={id} pid={pid} ready={ready} parked={parked} wait_ms={}", started.elapsed().as_millis()));
        // Keep the dashboard above the native dialog until its host is opaque.
        ready && same()
    }

    pub(super) fn projected_return(ticket: Option<u32>) -> Option<(u32, isize, u32, u64)> {
        let r = (*PRESENTATION.lock().unwrap())?;
        if ticket.is_some_and(|id| id != r.id) || !r.dashboard || r.phase != Phase::Returning || !r.releasing_dashboard {
            return None;
        }
        Some((r.id, r.previous, r.previous_pid, r.previous_creation?))
    }

    pub(crate) fn cancel_dashboard_release(id: u32) {
        if let Some(p) = PRESENTATION.lock().unwrap().as_mut().filter(|p| p.id == id) {
            p.releasing_dashboard = false;
        }
    }

    pub(crate) fn hosted_dashboard_ticket(handle: isize, pid: u32, created: u64) -> Option<u32> {
        let request = (*PRESENTATION.lock().unwrap())?;
        (request.dashboard && request.hosted_full && request.phase == Phase::Visible
            && request.previous == handle && request.game.is_some_and(|g| (g.pid, g.created) == (pid, created)))
            .then_some(request.id)
    }

    pub(crate) fn hosted_dashboard_selected(id: u32, handle: isize, pid: u32, created: u64) {
        if hosted_dashboard_ticket(handle, pid, created) != Some(id) { return; }
        if let Some(request) = PRESENTATION.lock().unwrap().as_mut().filter(|p| p.id == id) {
            request.selected_original = true;
        }
    }

    fn hosted_switch_allowed(full_at_entry: bool, active: bool, renderer: bool, current: bool, uninterrupted: bool) -> bool {
        full_at_entry && active && renderer && current && uninterrupted
    }

    #[test]
    fn hosted_switch_requires_the_original_active_game() {
        for mask in 0u8..32 {
            assert_eq!(hosted_switch_allowed(mask & 1 != 0, mask & 2 != 0,
                mask & 4 != 0, mask & 8 != 0, mask & 16 != 0), mask == 31);
        }
    }

    fn hosted_command(request: Presentation, fullscreen: bool, input: u32) -> bool {
        let window = request.previous as HWND;
        let Some(game) = request.game else { return false; };
        if !request.hosted_full || !hosted_target(request) || !super::input_available()
            || !same_hosted_game(request, window) { return false; }
        let renderer = crate::launch_curtain::frame_renderer(window, request.previous_pid, None, &[game])
            == Some((game.pid, game.created));
        let current = if fullscreen && request.phase != Phase::Waiting { current_request().is_none() }
            else { current_request() == Some(request.id) };
        hosted_switch_allowed(request.hosted_full, unsafe { GetForegroundWindow() } == window,
            renderer, current, last_user_input() == Some(input))
            && crate::gaming_mode::panel_fullscreen(window, fullscreen)
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum HostStep { Yield, Restoring, Leaving, Windowed }

    #[derive(Clone, Copy)]
    pub(super) struct HostedSwitch {
        request: Presentation,
        target: isize,
        detached: bool,
        input: u32,
        step: HostStep,
    }

    fn hosted_target(request: Presentation) -> bool {
        request.game.is_some_and(|game| game.pid != request.previous_pid)
    }

    fn return_owner_matches(hosted: bool, old: isize, new: isize, same_pid: bool) -> bool {
        same_pid && (!hosted || old == new)
    }

    fn can_switch_frame(active: bool, matching: bool, current: bool, same_input: bool, menu: bool) -> bool {
        active && matching && current && same_input && !menu
    }

    #[test]
    fn only_a_current_uninterrupted_game_can_yield_its_frame() {
        assert!(return_owner_matches(true, 101, 101, true));
        assert!(!return_owner_matches(true, 101, 102, true));
        assert!(!return_owner_matches(true, 101, 101, false));
        assert!(return_owner_matches(false, 101, 102, true));
        for mask in 0u8..32 {
            assert_eq!(can_switch_frame(mask & 1 != 0, mask & 2 != 0, mask & 4 != 0, mask & 8 != 0, mask & 16 != 0), mask == 15);
        }
    }

    // The DWM thumbnail belongs to the UI thread, not to the async IPC
    // worker. A stalled presentation must never leave a screen behind it.
    thread_local! {
        static OPENING_FRAME: std::cell::RefCell<Option<(u32, u32, crate::window_previews::hosted_cover::Cover)>> =
            const { std::cell::RefCell::new(None) };
    }

    fn release_opening_frame(id: u32) {
        PANEL_BLACK.with(|slot| {
            if slot.borrow().as_ref().is_some_and(|(ticket, _)| *ticket == id) { slot.take(); }
        });
        OPENING_FRAME.with(|slot| {
            let frame = {
                let mut slot = slot.borrow_mut();
                if slot.as_ref().is_some_and(|(key, _, _)| *key == id) { slot.take() } else { None }
            };
            drop(frame);
        });
    }

    fn cover_host_switch(app: &AppHandle, pending: Presentation, target: HWND) {
        let (Some(game), Some(aspect)) = (pending.game, pending.original_aspect) else { return };
        if !pending.hosted_full { return; }
        let id = pending.id;
        let cover = match crate::window_previews::hosted_cover::show(pending.previous, aspect, game.pid) {
            Ok(layer) => layer,
            Err(stage) => {
                crate::log::info(&format!("Home UWP opening cover: id={id} unavailable={stage}"));
                return;
            }
        };
        // Keep the real image under Aster's transparent surface. The transition
        // belongs only to this frame, without changing OS animation settings.
        if !cover.behind(target) { return; }
        static GENERATION: AtomicU32 = AtomicU32::new(0);
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        let old = OPENING_FRAME.with(|slot| slot.replace(Some((id, generation, cover))));
        drop(old);
        crate::log::info(&format!("Home UWP opening cover: id={id} ready=true"));
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let start = Instant::now();
            loop {
                tokio::time::sleep(Duration::from_millis(32)).await;
                let done = super::on_main(app.clone(), move |_| {
                    if !OPENING_FRAME.with(|slot| slot.borrow().as_ref()
                        .is_some_and(|(key, serial, _)| (*key, *serial) == (id, generation))) { return true; }
                    let elapsed = start.elapsed().as_millis();
                    let current = PRESENTATION.lock().unwrap().filter(|p| p.id == id);
                    let front = unsafe { GetForegroundWindow() };
                    let showing = current.is_some_and(|p| p.phase != Phase::Returning
                        && (front.is_null() || front as isize == p.previous || front as isize == p.surface
                            || window_pid(front) == std::process::id()));
                    if !showing || elapsed >= 1150 || (elapsed >= 260 && current.is_some_and(|p| p.phase == Phase::Visible)) {
                        release_opening_frame(id);
                        return true;
                    }
                    false
                }).await.unwrap_or(true);
                if done { break; }
            }
        });
    }

    // Only after a real panel request failed to activate. Minimize that one
    // frame asynchronously, with the full-sized Aster surface already on top.
    // Wait for Windows to perform the switch without blocking WebView2.
    fn yield_game_frame(app: &AppHandle, target: HWND, pending: Presentation, detached: bool, input: Option<u32>) -> Option<HostedSwitch> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GUITHREADINFO, IsHungAppWindow,
            ShowWindowAsync, SW_MINIMIZE, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE};
        let input = input?;
        let previous = pending.previous as HWND;
        if !hosted_target(pending) || pending.login.is_some() || !super::input_available()
            || window_pid(target) != std::process::id()
            || crate::gaming_mode::game_frame(&focus_window_class(previous),
                unsafe { GetWindowLongPtrW(previous, windows_sys::Win32::UI::WindowsAndMessaging::GWL_STYLE) } as u32,
                unsafe { GetWindowLongPtrW(previous, GWL_EXSTYLE) } as u32) != crate::gaming_mode::GameFrame::Hosted
            || unsafe { IsWindowVisible(target) == 0 || IsIconic(target) != 0 || IsIconic(previous) != 0
                || IsHungAppWindow(previous) != 0 || GetWindowLongPtrW(target, GWL_EXSTYLE) & WS_EX_TOPMOST as isize == 0 } {
            return None;
        }
        let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if unsafe { GetGUIThreadInfo(0, &mut info) } == 0 { return None; }
        let menu = info.flags & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE) != 0;
        let matching = same_hosted_game(pending, previous);
        let current = PRESENTATION.lock().unwrap().is_some_and(|p| p.id == pending.id && p.phase == Phase::Waiting);
        let same_input = last_user_input() == Some(input);
        let active = unsafe { GetForegroundWindow() } == previous;
        if !can_switch_frame(active, matching, current, same_input, menu) {
            crate::log::info(&format!("Home UWP switch refused: active={active} matching={matching} current={current} input={same_input} menu={menu} input_tick={input} now_tick={:?} pad_tick={}",
                last_user_input(), PAD_ACTIVE_TICK.load(Ordering::Acquire)));
            return None;
        }
        cover_host_switch(app, pending, target);
        // DWM may yield a frame while preparing the cover. Recheck ownership.
        if last_user_input() != Some(input) || unsafe { GetForegroundWindow() } != previous
            || current_request() != Some(pending.id) || !same_hosted_game(pending, previous)
            || window_pid(target) != std::process::id() || !super::input_available() {
            release_opening_frame(pending.id);
            return None;
        }
        let accepted = unsafe { ShowWindowAsync(previous, SW_MINIMIZE) } != 0;
        if !accepted { release_opening_frame(pending.id); }
        crate::log::info(&format!("Home UWP switch: dashboard={} minimize={accepted}", pending.dashboard));
        accepted.then_some(HostedSwitch { request: pending, target: target as isize, detached, input, step: HostStep::Yield })
    }

    // The host can stay in the foreground while it is already iconic.
    // Keep the normal deadline for every other transition. Both presentations
    // share the request deadline, including an optional main-window fallback.
    fn keep_waiting_for_frame(attempt: u32, elapsed_ms: u128, request_ms: u128,
        original_front: bool, minimized: bool) -> bool {
        request_ms < 3000 && elapsed_ms < 1100
            && (attempt < 24 || (original_front && minimized))
    }

    #[test]
    fn hosted_handoff_waits_only_for_the_original_minimized_frame() {
        for original in [true, false] {
            for minimized in [true, false] {
                assert!(keep_waiting_for_frame(23, 310, 365, original, minimized));
                assert_eq!(keep_waiting_for_frame(24, 331, 405, original, minimized), original && minimized);
                assert!(!keep_waiting_for_frame(80, 1100, 1300, original, minimized));
                assert!(!keep_waiting_for_frame(1, 10, 3000, original, minimized));
            }
        }
        assert!(keep_waiting_for_frame(74, 1099, 2999, true, true));
    }

    pub(super) fn poll_switch(app: &AppHandle, change: &mut HostedSwitch, attempt: u32, started: Instant) -> Option<bool> {
        let mut pending = change.request;
        let previous = pending.previous as HWND;
        let target = change.target as HWND;
        let current = PRESENTATION.lock().unwrap().is_some_and(|p| p.id == pending.id && p.phase == Phase::Waiting);
        if !current { return Some(false); }
        let same = same_hosted_game(pending, previous);
        let minimized = unsafe { IsIconic(previous) } != 0;
        let front = unsafe { GetForegroundWindow() };
        let available = same && super::input_available() && window_pid(target) == std::process::id()
            && unsafe { IsWindowVisible(target) != 0 && IsIconic(target) == 0 };
        if available && front == target {
            take_waiting(pending.id)?;
            pending.phase = Phase::Visible;
            pending.detached = change.detached;
            pending.surface = change.target;
            pending.activation = Some((Instant::now(), change.input));
            *PRESENTATION.lock().unwrap() = Some(pending);
            if change.detached {
                crate::window_previews::clear();
                if let Some(popup) = app.get_webview_window(PANEL_WINDOW) { let _ = popup.as_ref().set_focus(); }
                freeze_under_panel(pending.previous as HWND, pending.game.is_some());
                crate::log::info("Control Center shown in separate window");
            } else if let Some(view) = app.get_webview("main") {
                let _ = view.set_focus();
            }
            // Restore only the frame we minimized ourselves, behind the
            // now-focused dashboard. DWM can then keep the game's image
            // through the first layout and the switch back to the game.
            if pending.dashboard && minimized && !change.detached && same_hosted_game(pending, previous)
                && last_user_input() == Some(change.input) && unsafe { GetForegroundWindow() == target } {
                let sent = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::ShowWindowAsync(previous, SW_SHOWNOACTIVATE) } != 0;
                crate::log::info(&format!("Home UWP preview: restore_behind={sent}"));
            }
            crate::native_cursor::hide_on_entry(target);
            finish_exclusive_activation(app.clone(), pending);
            crate::log::info(&format!("Home UWP switch complete: dashboard={} minimized={minimized} elapsed_ms={}", pending.dashboard, pending.asked.elapsed().as_millis()));
            return Some(true);
        }
        let uninterrupted = last_user_input() == Some(change.input);
        // A popup can be behind its own main window for one turn of the
        // message loop. It is still our request. No third-party activation.
        let our_main = change.detached && app.get_window("main")
            .and_then(|window| window.hwnd().ok()).is_some_and(|hwnd| hwnd.0 == front);
        let elapsed_ms = started.elapsed().as_millis();
        let original_front = front == previous;
        // An immersive host can keep the foreground even after becoming iconic.
        // Leave that mode only after the normal handoff failed, while the same
        // request still covers the game. Never issue two toggles on a slow host.
        let request_ms = pending.asked.elapsed().as_millis();
        let switching = change.step != HostStep::Yield && elapsed_ms < 1100 && request_ms < 3000;
        if available && uninterrupted && (original_front || front.is_null() || our_main)
            && (switching || keep_waiting_for_frame(attempt, elapsed_ms, request_ms, original_front, minimized)) {
            if pending.hosted_full && original_front && elapsed_ms >= 180
                && unsafe { GetWindowLongPtrW(target, GWL_EXSTYLE) } & WS_EX_TOPMOST as isize != 0 {
                use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_RESTORE, SW_MINIMIZE};
                match change.step {
                    HostStep::Yield if minimized && elapsed_ms < 600 && request_ms < 2400 => {
                        if unsafe { ShowWindowAsync(previous, SW_RESTORE) } != 0 {
                            change.step = HostStep::Restoring;
                            crate::log::info("Home UWP switch: immersive host retained foreground, restoring");
                            return None;
                        }
                    }
                    HostStep::Restoring if !minimized => {
                        if crate::gaming_mode::hosted_shape(previous) == Some(false) {
                            change.step = HostStep::Leaving;
                        } else if hosted_command(pending, false, change.input) {
                            change.input = last_user_input().unwrap_or(change.input);
                            change.step = HostStep::Leaving;
                            return None;
                        }
                    }
                    HostStep::Leaving if !minimized && crate::gaming_mode::hosted_shape(previous) == Some(false) => {
                        change.step = HostStep::Windowed;
                        let activated = unsafe { SetForegroundWindow(target) } != 0;
                        if !activated && unsafe { GetForegroundWindow() } == previous && last_user_input() == Some(change.input) {
                            unsafe { ShowWindowAsync(previous, SW_MINIMIZE); }
                        }
                        crate::log::info(&format!("Home UWP switch: immersive exit observed, activated={activated}"));
                        return None;
                    }
                    _ => {}
                }
            }
            // Avoid repeated activation requests while a slow host is yielding.
            if (minimized || our_main) && (attempt < 24 || attempt % 4 == 0) {
                unsafe { SetForegroundWindow(target); }
            }
            return None;
        }
        crate::log::warn(&format!("Home UWP switch incomplete: same={same} minimized={minimized} pid={} input={uninterrupted} original={original_front} elapsed_ms={elapsed_ms} attempts={attempt}", window_pid(front)));
        if available && uninterrupted && original_front && !minimized
            && matches!(change.step, HostStep::Leaving | HostStep::Windowed)
            && crate::gaming_mode::hosted_shape(previous) == Some(false) {
            let sent = hosted_command(pending, true, change.input);
            crate::log::info(&format!("Home UWP switch: rollback requested={sent}"));
        }
        if minimized && same {
            if uninterrupted && (front == previous || front.is_null() || our_main) {
                crate::launcher::focus_window(previous);
            } else {
                // Undo the temporary minimize without taking focus back
                // from an app the user has switched to in the meantime.
                unsafe { windows_sys::Win32::UI::WindowsAndMessaging::ShowWindowAsync(previous, SW_SHOWNOACTIVATE); }
            }
        }
        release_opening_frame(pending.id);
        if change.detached {
            if let Some(window) = app.get_webview_window(PANEL_WINDOW) { let _ = window.destroy(); }
        } else {
            if let Some(window) = app.get_window("main") { let _ = window.set_always_on_top(false); }
            crate::window_previews::clear();
            abort_wait(app, pending);
        }
        Some(false)
    }

    thread_local! {
        static PANEL_BLACK: std::cell::RefCell<Option<(u32, crate::launch_curtain::PanelBlack)>> =
            const { std::cell::RefCell::new(None) };
    }

    fn present_detached(app: &AppHandle, id: u32, deferred: &mut Option<HostedSwitch>) -> bool {
        if !detached_requested(app, id) { return detached_refused("request no longer valid"); }
        let Some(request) = PRESENTATION.lock().unwrap().filter(|p| p.id == id && p.phase == Phase::Waiting)
            else { return detached_refused("request ended"); };
        let Some(popup) = app.get_webview_window(PANEL_WINDOW) else { return detached_refused("window missing"); };
        let Ok(hwnd) = popup.hwnd() else { return detached_refused("window handle"); };
        let previous = unsafe { GetForegroundWindow() };
        let black = crate::launch_curtain::PanelBlack::before_focus(previous);
        if !fit_panel(hwnd.0, previous, true) {
            return detached_refused("show");
        }
        if unsafe { GetForegroundWindow() } != previous || !detached_requested(app, id)
            || !same_hosted_game(request, previous) || unsafe { GetForegroundWindow() } != previous {
            let _ = popup.destroy();
            return detached_refused("foreground changed");
        }
        let activation = last_user_input().map(|input| (Instant::now(), input));
        crate::lossless_scaling::on_panel_opening();
        let focused = unsafe { SetForegroundWindow(hwnd.0) != 0 || GetForegroundWindow() == hwnd.0 };
        if !focused && !retry_panel_focus(hwnd.0, previous, request, activation.map(|(_, input)| input)) {
            *deferred = yield_game_frame(app, hwnd.0, request, true, activation.map(|(_, input)| input));
            if deferred.is_some() { return false; }
            let _ = popup.destroy();
            return detached_refused("focus refused by Windows");
        }
        let Some(mut pending) = take_waiting(id) else { let _ = popup.destroy(); return detached_refused("request ended"); };
        pending.previous = previous as isize;
        pending.phase = Phase::Visible;
        pending.detached = true;
        pending.surface = hwnd.0 as isize;
        if unsafe { GetForegroundWindow() } == hwnd.0 && popup.as_ref().set_focus().is_err() {
            crate::log::panel_input("Control Center input: WebView focus unavailable");
        }
        pending.activation = activation;
        PANEL_BLACK.with(|slot| { slot.replace(black.map(|layer| (id, layer))); });
        crate::window_previews::clear();
        *PRESENTATION.lock().unwrap() = Some(pending);
        crate::native_cursor::hide_on_entry(hwnd.0);
        finish_exclusive_activation(app.clone(), pending);
        freeze_under_panel(previous, pending.game.is_some());
        crate::log::info("Control Center shown in separate window");
        true
    }

    pub(super) fn present(app: &AppHandle, id: u32, detached: bool, deferred: &mut Option<HostedSwitch>) -> bool {
        if detached { return present_detached(app, id, deferred); }
        let Some(window) = app.get_window("main") else { return false };
        let Ok(hwnd) = window.hwnd() else { return false };
        // Keep Waiting visible to the SDL loop until the native focus change completes.
        // Taking the request here briefly routed the pad back to the game during opening.
        let Some(mut pending) = PRESENTATION.lock().unwrap()
            .filter(|item| item.id == id && item.phase == Phase::Waiting) else { return false };
        if !super::input_available() { abort_wait(app, pending); return false; }
        if let Some(window) = app.get_webview_window(PANEL_WINDOW) { let _ = window.destroy(); }
        let foreground = unsafe { GetForegroundWindow() };
        if (pending.login.is_some() && (foreground as isize != pending.previous || login_surface(foreground) != pending.login)) ||
            !super::guide_gesture::same_presentation_owner(pending.previous_pid, window_pid(foreground)) ||
            !same_hosted_game(pending, foreground) {
            abort_wait(app, pending);
            return false;
        }
        // Home is already visible and active. Neither the z-order nor the
        // exclusive-game watchdog needs to change to show its own overlay.
        if !pending.dashboard && pending.login.is_none() && !pending.was_minimized
            && foreground == hwnd.0 && pending.previous == hwnd.0 as isize && unsafe { IsWindowVisible(hwnd.0) != 0 } {
            pending.phase = Phase::Visible;
            *PRESENTATION.lock().unwrap() = Some(pending);
            crate::native_cursor::hide_on_entry(hwnd.0);
            crate::log::info(&format!("Control Center shown inside Aster's window present_ms={} already_active=true",
                pending.asked.elapsed().as_millis()));
            return true;
        }
        // A game may replace its splash window while the interface opens.
        let original = pending;
        pending.previous = foreground as isize;
        // Never show a blank main frame between a parked projection and its first live card.
        let held = pending.dashboard && pending.login.is_none()
            && crate::launch_curtain::has_projection(foreground)
            && crate::window_previews::hold(hwnd.0 as isize, foreground as isize);
        if window.set_always_on_top(true).is_err() {
            if held { crate::window_previews::clear(); }
            abort_wait(app, pending);
            return false;
        }
        if pending.cloaked && !cloak(hwnd.0, false) {
            if held { crate::window_previews::clear(); }
            let _ = window.set_always_on_top(false);
            abort_wait(app, pending);
            return false;
        }
        if let Some(login) = pending.login {
            if !login.suspend(app, foreground) {
                let _ = window.set_always_on_top(false);
                abort_wait(app, pending);
                return false;
            }
            let _ = window.set_focus();
        }
        // The window manager opens on the live picture of what was in front, still filling the
        // screen: Aster comes forward under it, then the picture shrinks into its card.
        if pending.dashboard && pending.login.is_none() {
            if !held { crate::window_previews::hold(hwnd.0 as isize, foreground as isize); }
        } else { crate::window_previews::clear(); }
        let input = last_user_input();
        if pending.game.is_some() && unsafe { GetForegroundWindow() } != foreground && unsafe { GetForegroundWindow() } != hwnd.0 {
            let _ = window.set_always_on_top(false);
            crate::window_previews::clear();
            abort_wait(app, pending);
            return false;
        }
        if hosted_target(original) {
            // Tao's set_focus can synthesize Alt after a denied foreground
            // request. That changes GetLastInputInfo and cancels our own UWP
            // handoff. Show the prepared surface without activation, then use
            // the guarded foreground request below, as for the detached panel.
            unsafe { ShowWindow(hwnd.0, SW_SHOWNOACTIVATE); }
        } else {
            crate::launcher::to_front(app);
        }
        let focused = unsafe { GetForegroundWindow() == hwnd.0 ||
            ((pending.game.is_none() || GetForegroundWindow() == foreground) && SetForegroundWindow(hwnd.0) != 0) };
        if !focused && !retry_panel_focus(hwnd.0, foreground, original, input) {
            *deferred = yield_game_frame(app, hwnd.0, original, false, input);
            if deferred.is_some() { return false; }
            let _ = window.set_always_on_top(false);
            if pending.was_minimized { unsafe { ShowWindow(hwnd.0, SW_SHOWMINNOACTIVE) }; }
            if let Some(login) = pending.login { login.resume(app, foreground, true); }
            crate::window_previews::clear();
            take_waiting(pending.id);
            crate::log::warn("Home presentation could not acquire foreground focus");
            return false;
        }
        pending.phase = Phase::Visible;
        *PRESENTATION.lock().unwrap() = Some(pending);
        crate::native_cursor::hide_on_entry(hwnd.0);
        if pending.login.is_none() { finish_exclusive_activation(app.clone(), pending); }
        if !pending.dashboard && pending.login.is_none() {
            crate::log::info(&format!("Control Center shown inside Aster's window present_ms={}", pending.asked.elapsed().as_millis()));
        }
        true
    }

    // The inline Center may decline its new popup while an existing dashboard
    // owns the thumbnails. Only that never-presented popup can be discarded
    // without clearing them. A waiting dashboard can already own a held frame.
    pub(super) fn waiting_center(ticket: u32) -> bool {
        PRESENTATION.lock().unwrap().is_some_and(|p| p.id == ticket
            && p.phase == Phase::Waiting && !p.dashboard && p.login.is_none())
    }

    pub(super) fn current_request() -> Option<u32> {
        PRESENTATION.lock().unwrap().map(|request| request.id)
    }

    // The host can own the foreground while the renderer is still resuming.
    // Send nothing during that gap or after the person switches away.
    static HOSTED_RETURN: AtomicU32 = AtomicU32::new(0);

    pub(super) fn restoring_host() -> bool { HOSTED_RETURN.load(Ordering::Acquire) != 0 }

    fn keep_hosted_return(ticket: u32, latest: u32, same_focus: bool, input: Option<u32>,
        expected: u32, elapsed_ms: u128) -> bool {
        ticket == latest && same_focus && input == Some(expected) && elapsed_ms < 1500
    }

    #[test]
    fn hosted_return_stops_on_focus_or_input_change() {
        assert!(keep_hosted_return(14, 14, true, Some(99), 99, 1499));
        assert!(!keep_hosted_return(14, 14, true, Some(99), 99, 1500));
        assert!(!keep_hosted_return(14, 15, true, Some(99), 99, 0));
        assert!(!keep_hosted_return(14, 14, false, Some(99), 99, 0));
        assert!(!keep_hosted_return(14, 14, true, Some(100), 99, 0));
        assert!(!keep_hosted_return(14, 14, true, None, 99, 0));
    }

    fn resume_hosted(request: Presentation, mut input: u32) {
        let start = Instant::now();
        let id = request.id;
        struct Release(u32);
        impl Drop for Release {
            fn drop(&mut self) {
                let _ = HOSTED_RETURN.compare_exchange(self.0, 0, Ordering::AcqRel, Ordering::Acquire);
            }
        }
        HOSTED_RETURN.store(id, Ordering::Release);
        let release = Release(id);
        let _ = std::thread::Builder::new().name("Aster UWP return".into()).spawn(move || {
            use windows_sys::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GUITHREADINFO};
            let _release = release;
            let original = request.previous as HWND;
            let Some(game) = request.game else { return };
            let mut cover = None;
            let mut cover_tries = 0u32;
            let mut attempts = 0;
            let mut next = 120u128;
            let mut stable = 0;
            let mut complete = false;
            loop {
                let ms = start.elapsed().as_millis();
                if !keep_hosted_return(id, NEXT_ID.load(Ordering::Acquire), unsafe { GetForegroundWindow() } == original,
                    last_user_input(), input, ms) || !super::input_available() || current_request().is_some()
                    || window_pid(original) != request.previous_pid { break; }
                let shape = crate::gaming_mode::hosted_shape(original);
                if shape == Some(true) { complete = true; break; }
                if cover.is_none() && attempts == 0 && cover_tries < 2 && ms >= u128::from(cover_tries) * 48
                    && shape == Some(false) && same_hosted_game(request, original) {
                    cover_tries += 1;
                    match crate::window_previews::hosted_cover::show(request.previous, request.original_aspect.unwrap_or_default(), game.pid) {
                        Ok(window) => cover = Some(window),
                        Err(stage) => crate::log::info(&format!("Home UWP cover: stage={stage} try={cover_tries}")),
                    }
                }
                if let Some(window) = &cover { window.pump(); }
                let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
                let ready = shape == Some(false) && unsafe { GetGUIThreadInfo(0, &mut info) } != 0
                    && (info.hwndFocus == original || (!info.hwndFocus.is_null() && window_pid(info.hwndFocus) == game.pid));
                stable = if ready { stable + 1 } else { 0 };
                if attempts < 2 && ms >= next && shape == Some(false) && (stable >= 3 || ms >= next + 120) {
                    if !hosted_command(request, true, input) { break; }
                    attempts += 1;
                    next = ms + 620;
                    stable = 0;
                    let Some(stamp) = last_user_input() else { break };
                    input = stamp;
                }
                std::thread::sleep(std::time::Duration::from_millis(12));
            }
            crate::log::info(&format!("Home UWP return: dashboard={} selected={} cover={} attempts={attempts} full={complete} elapsed_ms={} cover_tries={cover_tries}",
                request.dashboard, request.selected_original, cover.is_some(), start.elapsed().as_millis()));
        });
    }

    // Resolve the crop and its renderer from one snapshot. A concurrent read is
    // not a loss of fullscreen. Never hold PRESENTATION during a Win32 call.
    pub(crate) fn hosted_preview(hwnd: isize) -> Option<(f64, u32)> {
        let current = *PRESENTATION.lock().unwrap_or_else(|e| e.into_inner());
        let frame = hwnd as HWND;
        if let Some(p) = current {
            if !p.hosted_full || p.previous != hwnd || !same_hosted_game(p, frame) { return None; }
            let game = p.game.filter(|g| g.pid != p.previous_pid)?;
            return Some((p.original_aspect?, game.pid));
        }
        // Opened from Aster. Only a previously confirmed, still live, hosted
        // game can supply a frame without a presentation.
        let game = crate::window_dashboard::background_frame_game(hwnd)?;
        Some((monitor_aspect(frame)?, game.pid))
    }

    fn monitor_aspect(frame: HWND) -> Option<f64> {
        let monitor = unsafe { MonitorFromWindow(frame, MONITOR_DEFAULTTONEAREST) };
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 { return None; }
        let m = info.rcMonitor;
        (m.right > m.left && m.bottom > m.top).then(|| (m.right - m.left) as f64 / (m.bottom - m.top) as f64)
    }

    pub fn restore(app: &AppHandle, restore_foreground: bool, retry: bool) -> bool {
        let state = *PRESENTATION.lock().unwrap();
        if let Some(p) = state { release_opening_frame(p.id); }
        let restored = restore_panel(app, state, restore_foreground, retry);
        if let Some(r) = state.filter(|p| restored && restore_foreground && !p.dashboard
            && p.phase == Phase::Returning && p.login.is_none() && p.game.is_some() && consume_ticket(p.id)) {
            let frame = r.previous as HWND;
            if unsafe { GetForegroundWindow() } == frame && window_pid(frame) == r.previous_pid
                && r.previous_creation.is_some() && crate::launch_curtain::live_process_creation(r.previous_pid) == r.previous_creation
                && same_hosted_game(r, frame) && current_request().is_none() {
                show_for(app, false, false, Some(r));
                if current_request().is_some() { return true; }
            }
        }
        if let Some(request) = state.filter(|p| restored && p.hosted_full && p.phase != Phase::Waiting
            && (restore_foreground || p.selected_original)) {
            let original = request.previous as HWND;
            if unsafe { GetForegroundWindow() } == original {
                if crate::gaming_mode::hosted_shape(original) != Some(true) {
                    if let Some(input) = last_user_input() { resume_hosted(request, input); }
                }
            }
        }
        restored
    }

    fn restore_panel(app: &AppHandle, state: Option<Presentation>, restore_foreground: bool, retry: bool) -> bool {
        let Some(mut request) = state else {
            thaw_under_panel();
            crate::lossless_scaling::on_panel_closed(false);
            return true;
        };
        // B is up by now (the caller waited for it), so the game gets nothing of the press that closed the panel.
        thaw_under_panel();
        crate::lossless_scaling::on_panel_closed(restore_foreground);
        if request.phase == Phase::Waiting {
            take_waiting(request.id);
            abort_wait(app, request);
            return true;
        }
        if request.detached {
            // Relinquish this presentation before hiding the popup, in case hiding it destroys the peer.
            let foreground = unsafe { GetForegroundWindow() };
            let mut focused = true;
            // Andrea, 17 Dec (Syndicate): closing the panel left him on Aster's page instead of the game.
            // The game's display-mode switch had activated Aster's own main window behind the popup;
            // that is still Aster's panel moment, not a program the user chose, so the game is given back.
            if restore_foreground && (request.surface == foreground as isize || foreground.is_null()
                || is_main_window(app, foreground)
                || (request.phase == Phase::Returning && return_owner_matches(hosted_target(request),
                    request.previous, foreground as isize, window_pid(foreground) == request.previous_pid)))
                && crate::launch_curtain::live_process_creation(request.previous_pid) == request.previous_creation {
                let original = request.previous as HWND;
                let target = if hosted_target(request) {
                    same_hosted_game(request, original).then_some(original)
                } else if unsafe { IsWindow(original) != 0 && IsWindowVisible(original) != 0 }
                    && window_pid(original) == request.previous_pid { Some(original) }
                    else { crate::launcher::main_windows(&[request.previous_pid]).into_iter().next() };
                if let Some(target) = target {
                    // Andrea, 17 Dec: «il pannello di controllo ha problemi ad aprirsi». Log: after closing the
                    // separate panel over RetroArch or an ordinary app, every return attempt for 2.8 s ended with the
                    // popup still in front, and each Home meanwhile was ignored («is Returning»). Windows refuses the
                    // plain request because a pad press is not input it counts for Aster; ask the way it honours.
                    if foreground != target || unsafe { IsIconic(target) != 0 } { crate::launcher::focus_window_firmly(target); }
                    let active = unsafe { GetForegroundWindow() };
                    focused = (!hosted_target(request) || active == target) && window_pid(active) == request.previous_pid
                        && unsafe { IsIconic(target) == 0 && IsWindowVisible(target) != 0 };
                    if !focused && retry {
                        request.phase = Phase::Returning;
                        *PRESENTATION.lock().unwrap() = Some(request);
                        return false;
                    }
                }
            }
            *PRESENTATION.lock().unwrap() = None;
            restore_main_visibility(app, request);
            // Destroyed, not hidden: present_detached shows the popup with SetWindowPos behind tao's back,
            // so tao still records it as hidden and hide() changes nothing. Left alive, the transparent
            // topmost window would keep taking the mouse over everything and refuse the next popup.
            if let Some(window) = app.get_webview_window(PANEL_WINDOW) { let _ = window.destroy(); }
            return focused;
        }
        let Some(window) = app.get_window("main") else {
            *PRESENTATION.lock().unwrap() = None;
            return true;
        };
        let Ok(hwnd) = window.hwnd() else {
            *PRESENTATION.lock().unwrap() = None;
            return true;
        };
        let original = request.previous as HWND;
        if let Some(login) = request.login {
            let foreground = unsafe { GetForegroundWindow() };
            let _ = window.set_always_on_top(false);
            let focus = restore_foreground && (foreground == hwnd.0 || foreground.is_null());
            if !login.resume(app, original, focus) {
                request.phase = if retry { Phase::Returning } else { Phase::Visible };
                *PRESENTATION.lock().unwrap() = Some(request);
                return false;
            }
            *PRESENTATION.lock().unwrap() = None;
            return true;
        }
        let foreground = unsafe { GetForegroundWindow() };
        if !restore_foreground || (!foreground.is_null() && foreground != hwnd.0
            && !return_owner_matches(hosted_target(request), request.previous, foreground as isize, window_pid(foreground) == request.previous_pid)) {
            let _ = window.set_always_on_top(false);
            *PRESENTATION.lock().unwrap() = None;
            return true;
        }
        let previous = if hosted_target(request) {
            if same_hosted_game(request, original) { original } else { std::ptr::null_mut() }
        } else if unsafe { IsWindow(original) != 0 && IsWindowVisible(original) != 0 } && window_pid(original) == request.previous_pid { original } else {
            crate::launcher::main_windows(&[request.previous_pid]).into_iter().next().unwrap_or(std::ptr::null_mut())
        };
        let valid_target = previous != hwnd.0 && unsafe { IsWindow(previous) } != 0
            && window_pid(previous) == request.previous_pid
            && return_identity(request.previous_creation,
                crate::launch_curtain::live_process_creation(request.previous_pid), previous == original);
        if !valid_target {
            // Waiting only makes sense for another program's window that may still appear: when what was
            // in front was Aster itself, there is nothing to wait for (it held the close for ~1.5 s).
            if retry && request.previous_pid != std::process::id() { return false; }
            // The game may have closed while its panel was open.
            let _ = window.set_always_on_top(false);
            *PRESENTATION.lock().unwrap() = None;
            return true;
        }
        let projected = retry && request.dashboard && !request.releasing_dashboard && previous == original
            && request.previous_creation.is_some_and(|created| crate::launch_curtain::has_projection(previous)
                || crate::launch_curtain::projected_before(previous, request.previous_pid, created));
        if foreground == hwnd.0 || foreground.is_null() || unsafe { IsIconic(previous) } != 0 {
            if !projected { let _ = window.set_always_on_top(false); }
            crate::launcher::focus_window(previous);
        }
        let restored = unsafe { GetForegroundWindow() };
        if projected && restored == previous {
            // B gave the controls focus. Keep the expanded DWM frame above them
            // until the parked projection has composed its replacement.
            request.phase = Phase::Returning;
            request.releasing_dashboard = true;
            *PRESENTATION.lock().unwrap() = Some(request);
            return false;
        }
        // ShowWindowAsync may accept a restore while the renderer still has
        // its minimized rectangle. Keep the existing retry budget in that case.
        if return_ready(window_pid(restored) == request.previous_pid && (!hosted_target(request) || restored == previous),
            unsafe { IsWindowVisible(restored) != 0 && IsWindowVisible(previous) != 0 },
            unsafe { IsIconic(restored) != 0 || IsIconic(previous) != 0 }) {
            let _ = window.set_always_on_top(false);
            if request.was_minimized {
                unsafe { ShowWindow(hwnd.0, SW_SHOWMINNOACTIVE) };
            } else if unsafe { GetForegroundWindow() == restored && GetWindowLongPtrW(restored, GWL_EXSTYLE) & WS_EX_TOPMOST as isize == 0 } {
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
                unsafe { SetWindowPos(hwnd.0, restored, 0, 0, 0, 0, flags) };
            }
            *PRESENTATION.lock().unwrap() = None;
            true
        } else {
            if !retry { let _ = window.set_always_on_top(false); }
            request.phase = if retry { Phase::Returning } else { Phase::Visible };
            *PRESENTATION.lock().unwrap() = Some(request);
            false
        }
    }
}

pub fn start(app: AppHandle) {
    #[cfg(windows)]
    {
        native::start_window_manager_shortcut(app.clone());
        native::start(app);
    }
    #[cfg(not(windows))]
    let _ = app;
}

#[cfg(windows)]
async fn on_main<T: Send + 'static>(
    app: AppHandle, task: impl FnOnce(&AppHandle) -> T + Send + 'static
) -> Result<T, String> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || { let _ = send.send(task(&handle)); }).map_err(|error| error.to_string())?;
    receive.await.map_err(|error| error.to_string())
}

#[cfg(windows)]
fn opaque_layout_stable(last: Option<(u32, u32, bool, u32)>, value: Option<(u32, u32, bool, u32)>, stable: usize) -> bool {
    stable >= 2 && last == value && matches!(value, Some((_, _, true, _)))
}

#[cfg(all(test, windows))]
#[test]
fn popup_focus_requires_three_stable_intervals_after_display_change() {
    let opaque = Some((3840, 2160, true, 240));
    assert!(!opaque_layout_stable(None, None, 3));
    assert!(!opaque_layout_stable(opaque, opaque, 1));
    assert!(!opaque_layout_stable(opaque, Some((1920, 1080, true, 240)), 2));
    assert!(!opaque_layout_stable(opaque, Some((3840, 2160, true, 120)), 2));
    let transparent = Some((3840, 2160, false, 240));
    assert!(!opaque_layout_stable(transparent, transparent, 2));
    // The current sample adds the third consecutive interval.
    assert!(opaque_layout_stable(opaque, opaque, 2));
}

#[tauri::command]
pub async fn guide_present(app: AppHandle, caller: tauri::Webview, request_id: u32, detached: Option<bool>) -> Result<serde_json::Value, String> {
    if caller.label() != "main" { return Ok(false.into()); }
    #[cfg(windows)]
    {
        let detached = detached.unwrap_or_default();
        let started = std::time::Instant::now();
        let (mut shown, deferred) = on_main(app.clone(), move |app| {
            let mut deferred = None;
            let shown = native::present(app, request_id, detached, &mut deferred);
            (shown, deferred)
        }).await?;
        if let Some(mut change) = deferred {
            let waiting = std::time::Instant::now();
            let mut attempt = 0u32;
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(12)).await;
                attempt += 1;
                let (response, next) = on_main(app.clone(), move |app| {
                    let response = native::poll_switch(app, &mut change, attempt, waiting);
                    (response, change)
                }).await?;
                change = next;
                if let Some(done) = response {
                    shown = done;
                    break;
                }
            }
        }
        if shown { native::finish_panel_open(&app, request_id); }
        if !shown || !detached { return Ok(shown.into()); }
        let mut last = None;
        let mut stable = 0usize;
        for frame in 0..15 {
            if frame > 0 { tokio::time::sleep(std::time::Duration::from_millis(16)).await; }
            let previous_dpi = last.map(|(_, _, _, dpi)| dpi);
            let value = on_main(app.clone(), move |app| {
                let value = native::panel_layout(app, request_id, previous_dpi);
                if opaque_layout_stable(last, value, stable) {
                    native::focus_opaque_popup(app, request_id, false);
                }
                value
            }).await?;
            stable = if last == value { stable + 1 } else { 0 };
            last = value;
            if let Some((width, height, opaque, dpi)) = value {
                if stable >= (if opaque { 3 } else { 2 }) || frame == 14 {
                    crate::log::info(&format!("Control Center ready {request_id}: {width}x{height} dpi={dpi} opaque={opaque} frames={} elapsed_ms={}",
                        frame + 1, started.elapsed().as_millis()));
                    return Ok(serde_json::json!({ "width": width, "height": height, "opaque": opaque }));
                }
            } else if native::current_request() != Some(request_id) {
                // A user switch has already dismissed this window. Don't reopen on Home.
                return Ok(true.into());
            }
        }
        // Keep the existing, valid presentation interactive if querying bounds failed.
        crate::log::warn("Control Center viewport could not be confirmed");
        Ok(true.into())
    }
    #[cfg(not(windows))]
    { let _ = (app, request_id, detached); Ok(false.into()) }
}

#[tauri::command]
pub async fn guide_detached_requested(app: AppHandle, caller: tauri::Webview, request_id: u32) -> Result<bool, String> {
    if caller.label() != "main" { return Ok(false); }
    remember_main_page(&caller);
    #[cfg(windows)]
    { on_main(app, move |app| native::detached_requested(app, request_id)).await }
    #[cfg(not(windows))]
    { let _ = (app, request_id); Ok(false) }
}

/// The main page's address, kept when the page asks for the panel (see native::panel_popup).
static MAIN_PAGE: std::sync::Mutex<Option<tauri::Url>> = std::sync::Mutex::new(None);

fn remember_main_page(caller: &tauri::Webview) {
    if caller.label() != "main" { return; }
    if let Ok(url) = caller.url() { *MAIN_PAGE.lock().unwrap_or_else(|e| e.into_inner()) = Some(url); }
}

#[tauri::command]pub(crate) async fn guide_open_panel(app: AppHandle, caller: tauri::Webview, dashboard: Option<bool>) -> Result<bool, String> {
    remember_main_page(&caller);
    if caller.label() != "main" { return Ok(false); }
    #[cfg(windows)]
    {
        // A disposable profile has neither the global Home listener nor a single-instance
        // shortcut. Exercise the same native presentation without touching the live shell.
        let dashboard = dashboard.unwrap_or(false);
        if dashboard && (crate::isolated_data_dir().is_none()
            || !std::env::args_os().any(|arg| arg == "--isolated-qa")) {
            return Ok(false);
        }
        on_main(app, move |app| native::request_panel(app, dashboard)).await
    }
    #[cfg(not(windows))]
    { let _ = (app, dashboard); Ok(false) }
}

#[tauri::command]
pub(crate) async fn guide_show_main(app: AppHandle, caller: tauri::Webview) -> Result<(), String> {
    if caller.label() != "main" { return Ok(()); }
    #[cfg(windows)]
    { on_main(app, crate::launcher::to_front).await }
    #[cfg(not(windows))]
    { let _ = app; Ok(()) }
}

#[cfg(windows)]
pub(crate) fn panel_popup(app: &AppHandle, url: tauri::Url, features: tauri::webview::NewWindowFeatures)
    -> tauri::webview::NewWindowResponse<tauri::Wry> {
    native::panel_popup(app, url, features)
}

#[cfg(windows)]
pub(crate) fn refresh_panel(app: &AppHandle) { native::refresh_panel(app); }

#[cfg(windows)]
pub(crate) fn panel_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    use tauri::Manager;
    if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
        let app = window.app_handle();
        if let Some(popup) = app.get_webview_window(native::PANEL_WINDOW) { let _ = popup.destroy(); }
        return;
    }
    if window.label() != native::PANEL_WINDOW { return; }
    let hwnd = window.hwnd().ok().map(|value| value.0 as isize);
    match event {
        tauri::WindowEvent::Focused(focused) => {
            crate::webview_memory::main_focus_changed(window.app_handle(), *focused);
            if !focused {
                if let Some(hwnd) = hwnd { native::panel_blurred(window.app_handle(), hwnd); }
            }
        }
        tauri::WindowEvent::Destroyed => {
            crate::webview_memory::main_focus_changed(window.app_handle(), false);
            native::panel_destroyed(window.app_handle(), hwnd);
        }
        _ => {}
    }
}

pub async fn guide_restore(app: AppHandle, restore_foreground: Option<bool>) -> Result<bool, String> {
    commands::guide_restore(app, restore_foreground, None).await
}

pub(crate) mod commands {
    #[tauri::command]
    pub async fn guide_restore(app: tauri::AppHandle, restore_foreground: Option<bool>, request_id: Option<u32>) -> Result<bool, String> {
        super::restore_request(app, restore_foreground, request_id).await
    }
}

async fn restore_request(app: AppHandle, restore_foreground: Option<bool>, request_id: Option<u32>) -> Result<bool, String> {
    #[cfg(windows)]
    {
        let restore_foreground = restore_foreground.unwrap_or(true);
        // Exclusive fullscreen titles may replace their HWND asynchronously after activation, and
        // may take about 1.5 s to give the display back (Fall Guys at 4K: 1453 ms). Home during the
        // wait no longer depends on this budget: it ends the return (`superseded`).
        const ATTEMPTS: u32 = 32;
        let closing = std::time::Instant::now();
        if restore_foreground { wait_for_release().await; }
        let release_ms = closing.elapsed().as_millis();
        let mut request_id = request_id;
        // The presentation this call is restoring, also when the caller named none: a new
        // presentation started meanwhile is never restored by an older call.
        let mut owner = request_id.or_else(native::current_request);
        let mut projection_waited = false;
        for attempt in 0..ATTEMPTS {
            if attempt + 1 == ATTEMPTS {
                crate::log::info(&format!("Control Center restore: last attempt after {} ms, {}",
                    closing.elapsed().as_millis(), native::describe_return()));
            }
            let result = on_main(app.clone(), move |app| {
                // A late reply or retry from a previous panel must never release the new
                // panel, unfreeze its game or discard its live previews.
                if owner.is_some() && native::current_request() != owner { return None; }
                let preserve = !restore_foreground && request_id.is_some_and(native::waiting_center);
                let restored = native::restore(app, restore_foreground, attempt + 1 < ATTEMPTS);
                if restored && !preserve { crate::window_previews::clear(); }
                Some(restored)
            }).await?;
            if result.is_none() {
                // Ended by a new Home: nothing of this panel is left to give back.
                return Ok(owner.is_some_and(native::superseded));
            }
            if result == Some(true) {
                crate::log::info(&format!("Control Center restore: foreground={restore_foreground} release_ms={release_ms} total_ms={} attempts={}",
                    closing.elapsed().as_millis(), attempt + 1));
                return Ok(true);
            }
            if restore_foreground && !projection_waited {
                if let Some((id, handle, pid, created)) = native::projected_return(request_id) {
                    request_id = Some(id);
                    owner = Some(id);
                    projection_waited = true;
                    let _ = tauri::async_runtime::spawn_blocking(move ||
                        native::resume_dashboard_projection(id, handle, pid, created)).await;
                    continue;
                }
            }
            if attempt + 1 < ATTEMPTS { tokio::time::sleep(std::time::Duration::from_millis(90)).await; }
        }
        Ok(false)
    }
    #[cfg(not(windows))]
    { let _ = (app, restore_foreground, request_id); Ok(true) }
}

#[cfg(windows)]
pub(crate) fn panel_pending() -> bool { native::restoring_host() || native::current_request().is_some() }

/// A report Aster itself sent to the virtual Xbox pad of a Store game. Windows counts it as user input,
/// like the physical pad: without this, opening the Control Center over a Store game took Aster's own
/// relay for a key press and cancelled the handoff (Andrea, 16 Dec: «switch refused … input=false»).
#[cfg(windows)]
pub(crate) fn note_virtual_pad_report() { native::note_pad_activity() }
/// Windows' last-input time, unchanged by pad reports: moves only for keyboard or mouse.
#[cfg(windows)]
pub(crate) fn input_without_pad() -> Option<u32> { native::last_user_input() }

#[cfg(windows)]
pub(crate) use native::{covers_screen, begin_dashboard_release, cancel_dashboard_release, hosted_preview, hosted_dashboard_ticket, hosted_dashboard_selected, hosted_window_game, detached_panel_in_front, open_panel, presented, presented_window, start_windows_key, stop_windows_key, resume_dashboard_projection};

#[tauri::command]
pub fn guide_native_ready() -> bool {
    #[cfg(windows)] { native::sampled_guide() }
    #[cfg(not(windows))] { false }
}
