use tauri::AppHandle;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering as AtomicOrdering};

#[cfg(windows)]
#[path = "guide_steam.rs"]
mod steam_home;
#[path = "guide_gesture.rs"]
mod guide_gesture;
#[path = "guide_pad_state.rs"]
mod guide_pad_state;
#[cfg(windows)]
#[path = "steam_controller.rs"]
#[allow(dead_code)] // Not started since 21 Dec: the Steam Controller is not supported (see the SDL hints below).
mod steam_controller;
#[cfg(any(windows, test))]
#[path = "guide_call.rs"]
mod guide_call;

static PAD_KIND: AtomicU8 = AtomicU8::new(0);
static PAD_CONNECTED: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static INPUT_AVAILABLE: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static HOME_SHORTCUT: AtomicU8 = AtomicU8::new(0);

#[tauri::command]
pub(crate) fn guide_set_input_available(webview: tauri::Webview, available: bool, home_shortcut: Option<u8>) {
    #[cfg(windows)]
    if webview.label() == "main" {
        HOME_SHORTCUT.store(home_shortcut.unwrap_or(0), AtomicOrdering::Release);
        INPUT_AVAILABLE.store(available, AtomicOrdering::Release);
    }
    #[cfg(not(windows))]
    let _ = (webview, available, home_shortcut);
}

#[cfg(windows)]
pub(crate) fn start_in_home_shortcut() -> bool {
    matches!(HOME_SHORTCUT.load(AtomicOrdering::Acquire), 1 | 4 | 5)
}

#[cfg(windows)]
fn input_available() -> bool {
    INPUT_AVAILABLE.load(AtomicOrdering::Acquire)
}
#[cfg(windows)]
static SDL_PAD_CONNECTED: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static STEAM_CONTROLLER: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
pub(crate) fn steam_controller_connected() -> bool {
    STEAM_CONTROLLER.load(AtomicOrdering::Acquire)
}
#[cfg(windows)]
static PHYSICAL_DUALSENSE: AtomicBool = AtomicBool::new(false);
/// The connected DualSense is on Bluetooth: some games read it only on the cable.
#[cfg(windows)]
static DUALSENSE_WIRELESS: AtomicBool = AtomicBool::new(false);
static XBOX_BRIDGE_PAD: AtomicBool = AtomicBool::new(false);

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
pub(crate) fn xbox_bridge_pad_connected() -> bool {
    XBOX_BRIDGE_PAD.load(AtomicOrdering::Acquire)
}

#[cfg(windows)]
pub(crate) fn physical_dualsense_connected() -> bool {
    PHYSICAL_DUALSENSE.load(AtomicOrdering::Acquire)
}

#[cfg(windows)]
pub(crate) fn dualsense_wireless() -> bool {
    DUALSENSE_WIRELESS.load(AtomicOrdering::Acquire)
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
    use super::guide_gesture::PanelPress;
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

    /// Andrea, 21 Dec (Deathloop from Epic): with the game in front the pad kept switching between the
    /// game and Aster's navigation for seconds at a time while the game changed display mode, and the
    /// game lost its input meanwhile (the Xbox pad Aster shows it was parked at rest). Its window can
    /// fail the renderer checks for a moment (busy, resized, recreated) while its own process still
    /// has the front. A window of the same running game therefore keeps the pad, until another program
    /// or Aster's Control Center takes the front. The game's own setup window or dialog still gets
    /// Aster's controls, as before.
    fn held_game(previous: Option<crate::audio_devices::GameProcess>, sampled: Option<crate::audio_devices::GameProcess>,
        sampling: bool, front_pid: u32, alive: impl FnOnce(crate::audio_devices::GameProcess) -> bool,
        front_is_prompt: impl FnOnce() -> bool) -> Option<crate::audio_devices::GameProcess> {
        if sampled.is_some() || !sampling { return sampled; }
        // While a display mode changes, Windows can report no window in front for seconds: still the game's.
        let game = previous.filter(|game| game.pid != 0 && (game.pid == front_pid || front_pid == 0))?;
        (alive(game) && !front_is_prompt()).then_some(game)
    }

    /// The game to remember for the next check: the confirmed one, or the last one while nothing or Aster
    /// itself is in front and it still runs. Another program in front makes Aster forget it.
    fn remembered_game(previous: Option<crate::audio_devices::GameProcess>, current: Option<crate::audio_devices::GameProcess>,
        front_pid: u32, own: u32, alive: impl FnOnce(crate::audio_devices::GameProcess) -> bool) -> Option<crate::audio_devices::GameProcess> {
        current.or_else(|| previous.filter(|game| (front_pid == 0 || front_pid == own || front_pid == game.pid) && alive(*game)))
    }

    #[test]
    fn a_game_is_remembered_until_another_program_takes_the_front() {
        use crate::audio_devices::GameProcess;
        let game = GameProcess { pid: 40, created: 7 };
        assert!(remembered_game(Some(game), None, 0, 9, |_| true) == Some(game));
        assert!(remembered_game(Some(game), None, 9, 9, |_| true) == Some(game));
        assert!(remembered_game(Some(game), None, 40, 9, |_| true) == Some(game));
        assert!(remembered_game(Some(game), None, 41, 9, |_| true).is_none());
        assert!(remembered_game(Some(game), None, 0, 9, |_| false).is_none());
        assert!(remembered_game(None, Some(game), 41, 9, |_| false) == Some(game));
    }

    #[test]
    fn a_game_keeps_the_pad_while_its_own_process_is_in_front() {
        use crate::audio_devices::GameProcess;
        let game = GameProcess { pid: 40, created: 7 };
        let other = GameProcess { pid: 41, created: 9 };
        // A confirmed renderer is used as it is.
        assert!(held_game(None, Some(game), true, 40, |_| true, || false) == Some(game));
        assert!(held_game(Some(other), Some(game), true, 40, |_| true, || false) == Some(game));
        // The same game's process in front keeps gameplay through a missed check.
        assert!(held_game(Some(game), None, true, 40, |_| true, || false) == Some(game));
        // No window in front at all, during a change of display mode.
        assert!(held_game(Some(game), None, true, 0, |_| true, || false) == Some(game));
        assert!(held_game(Some(game), None, true, 0, |_| false, || false).is_none());
        // Never another program, Aster itself, a process that ended or a reused pid.
        assert!(held_game(Some(game), None, true, 41, |_| true, || false).is_none());
        assert!(held_game(Some(game), None, true, std::process::id(), |_| true, || false).is_none());
        assert!(held_game(Some(game), None, true, 40, |_| false, || false).is_none());
        // The Control Center, a Steam prompt or no pad stop the hold at once.
        assert!(held_game(Some(game), None, false, 40, |_| true, || false).is_none());
        // The game's own setup window or dialog goes back to Aster's controls.
        assert!(held_game(Some(game), None, true, 40, |_| true, || true).is_none());
        // Nothing was confirmed before: nothing to hold.
        assert!(held_game(None, None, true, 40, |_| true, || false).is_none());
        assert!(held_game(Some(GameProcess { pid: 0, created: 0 }), None, true, 0, |_| true, || false).is_none());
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
        steam_origin: Option<HomeOrigin>,
        closing_guide: Option<PanelPress>,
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
        dashboard_recalled: bool,
        activation: Option<(Instant, u32)>,
        launch_input: Option<u32>,
        launch_serial: Option<u64>,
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

    /// Every game rests under the panel (panel_hold.rs). One still starting is left to load.
    fn freeze_under_panel(app: &AppHandle, p: &Presentation) {
        let window = p.previous as HWND;
        let game = p.game.or_else(|| (crate::launcher::foreground_is_tracked_game(window) && !hosted_target(*p))
            .then_some(()).and(p.previous_creation).map(|created| crate::audio_devices::GameProcess { pid: p.previous_pid, created }));
        if p.launch_serial.is_some() {
            if game.is_some() { crate::log::info("Control Center: the game is still starting, it is not stopped"); }
            return;
        }
        if let Some(game) = game.filter(|_| !crate::app_controller::process_elevated(p.previous_pid)) {
            return crate::panel_hold::hold(app, window, game.pid, game.created);
        }
        freeze_known(window, game.is_some());
    }

    fn freeze_known(window: HWND, game: bool) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW};
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        if pid == 0 || pid == std::process::id() || FROZEN.load(std::sync::atomic::Ordering::Acquire) != 0 { return; }
        // A game running as administrator is out of Aster's reach: the setup's helper holds it (setup_pad.rs).
        if crate::app_controller::process_elevated(pid) {
            if game { crate::setup_pad::hold_game(pid); }
            return;
        }
        unsafe {
            let process = OpenProcess(PROCESS_SUSPEND_RESUME | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() { return; }
            let mut path = [0u16; 1024];
            let mut length = path.len() as u32;
            let named = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) != 0;
            if named && reads_pad_from_behind(&String::from_utf16_lossy(&path[..length as usize])) && NtSuspendProcess(process) >= 0 {
                FROZEN.store(pid, std::sync::atomic::Ordering::Release);
                crate::log::info("Control Center: Flycast held still while the panel is over it");
            }
            CloseHandle(process);
        }
    }

    pub(super) fn thaw_under_panel(window: HWND) {
        crate::panel_hold::release_before_return(window);
        thaw_known();
    }

    fn thaw_known() {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::OpenProcess;
        crate::setup_pad::release_game();
        let pid = FROZEN.swap(0, std::sync::atomic::Ordering::AcqRel);
        if pid == 0 { return; }
        unsafe {
            let process = OpenProcess(PROCESS_SUSPEND_RESUME, 0, pid);
            if process.is_null() { return; }
            let resumed = NtResumeProcess(process) >= 0;
            CloseHandle(process);
            crate::log::info(if resumed { "Control Center: Flycast let go" } else { "Control Center: Flycast could not be let go" });
        }
    }
    static NEXT_ID: AtomicU32 = AtomicU32::new(0);
    // Read on the UI thread, where promotion from popup to dashboard also runs.
    pub(crate) fn main_panel_topmost(main: isize) -> Option<bool> {
        match *PRESENTATION.lock().unwrap_or_else(|e| e.into_inner()) {
            None => Some(false),
            Some(p) if p.phase == Phase::Waiting => None,
            Some(p) => Some(!p.detached && p.surface == main),
        }
    }

    fn launch_panel_host(p: &Presentation, main: isize) -> bool {
        p.phase == Phase::Visible && !p.releasing_dashboard && p.login.is_none()
            && p.launch_input.is_some() && p.surface != 0
            && if p.detached { p.surface != main && p.launch_serial.is_some() && !p.dashboard }
               else { p.surface == main }
    }

    fn popup_awaits_renderer(p: &Presentation, main: isize, serial: Option<u64>) -> bool {
        p.detached && launch_panel_host(p, main) && p.launch_serial == serial
            && p.previous == main && p.game.is_none()
    }

    // Foreground negotiation may block through a display change. Start the
    // recovery window at the first confirmed transfer, never on a retry.
    fn renderer_activation(before: Presentation, confirmed: Instant, input: u32) -> (Instant, u32) {
        let start = if before.game.is_none() { confirmed }
            else { before.activation.map_or(confirmed, |(at, _)| at) };
        (start, input)
    }

    // One popup can survive a launch: its return target changes from the
    // launcher to the verified renderer without changing its ticket or HWND.
    fn same_blur_target(before: Presentation, current: Presentation) -> bool {
        current.id == before.id && current.surface == before.surface && current.detached
            && current.phase == Phase::Visible && !current.releasing_dashboard
            && current.previous == before.previous && current.previous_pid == before.previous_pid
            && current.previous_creation == before.previous_creation && current.game == before.game
            && current.activation.map(|v| v.0) == before.activation.map(|v| v.0)
    }

    // Some games reactivate their renderer while resizing their startup window.
    // The deadline belongs to the first handoff and never restarts on a retry.
    fn renderer_reactivated(p: &Presentation, front: isize, serial: Option<u64>,
        input: Option<u32>, now: Instant) -> bool {
        front != 0 && front == p.previous && p.game.is_some() && p.detached
            && serial.is_some() && p.launch_serial == serial && launch_panel_host(p, p.previous)
            && p.activation.is_some_and(|(at, tick)| {
                now.saturating_duration_since(at) < Duration::from_millis(800) && Some(tick) == input
            })
    }

    // Promoting a popup can race the first renderer activation. Only the
    // normal launch watcher may identify that game and take focus back.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(super) enum Promotion {
        Ready,
        Wait { surface: isize, serial: u64 },
        Cancel,
    }

    fn promotion_step(current: Option<Presentation>, ticket: u32, main: isize, front: isize,
        active: Option<u64>, previous: Promotion, elapsed: Duration) -> Promotion {
        let pending = matches!(previous, Promotion::Wait { .. });
        let Some(p) = current.filter(|p| p.id == ticket && p.detached && launch_panel_host(p, main))
            else { return if pending { Promotion::Cancel } else { Promotion::Ready }; };
        let Some(serial) = active.filter(|&s| p.launch_serial == Some(s))
            else { return if pending { Promotion::Cancel } else { Promotion::Ready }; };
        let waiting = Promotion::Wait { surface: p.surface, serial };
        if pending && (previous != waiting || elapsed >= Duration::from_secs(1)) {
            return Promotion::Cancel;
        }
        if front == p.surface || front == main { return Promotion::Ready; }
        if pending || popup_awaits_renderer(&p, main, active) { waiting } else { Promotion::Ready }
    }

    pub(super) fn check_promotion(app: &AppHandle, ticket: u32, previous: Promotion, elapsed: Duration) -> Promotion {
        let current = *PRESENTATION.lock().unwrap();
        if previous == Promotion::Ready && !current.is_some_and(|p| p.id == ticket && p.detached && p.launch_serial.is_some()) {
            return Promotion::Ready;
        }
        let Some(main) = app.get_window("main").and_then(|w| w.hwnd().ok()) else { return Promotion::Cancel };
        promotion_step(current, ticket, main.0 as isize, unsafe { GetForegroundWindow() } as isize,
            crate::launch_curtain::panel_launch(), previous, elapsed)
    }

    fn launch_panel_claim(p: &Presentation, main: isize, serial: u64, ticket: u32,
        front: isize, renderer: Option<crate::audio_devices::GameProcess>) -> bool {
        p.id == ticket && launch_panel_host(p, main)
            && p.launch_serial.is_none_or(|bound| bound == serial)
            && (!p.detached || renderer.is_some())
            && ((p.previous == main && p.game.is_none()) || (p.game.is_some() && p.game == renderer
                && p.previous == front && p.activation.is_some_and(|(at, _)| at.elapsed() < Duration::from_millis(800))))
    }

    pub(crate) fn launch_panel_ticket(main: isize) -> Option<(u32, u32)> {
        let p = (*PRESENTATION.lock().unwrap())?;
        // Launchers and games can advance the system input stamp while taking focus.
        // Match it across the dispatch, not across the entire game startup.
        let input = last_user_input()?;
        launch_panel_host(&p, main).then_some((p.id, input))
    }

    // Home may already be open on either surface when a launcher or its
    // renderer receives activation. The game becomes Back's destination only
    // after its identity is known. A passive client is never a return target.
    pub(crate) fn retain_launch_panel(app: &AppHandle, serial: u64, main: isize, front: isize,
        renderer: Option<crate::audio_devices::GameProcess>, (ticket, input): (u32, u32)) {
        let eligible = move |p: &Presentation| launch_panel_claim(p, main, serial, ticket, front, renderer);
        let Some(p) = PRESENTATION.lock().unwrap().filter(eligible) else { return; };
        let app_copy = app.clone();
        let _ = app.run_on_main_thread(move || {
            let hwnd = p.surface as HWND;
            let source = front as HWND;
            if !crate::launch_curtain::launch_current(serial) || !super::input_available()
                || !crate::app_controller::input_desktop_matches() || !is_main_window(&app_copy, main as HWND)
                || unsafe { GetForegroundWindow() } != source || last_user_input() != Some(input) { return; }
            let owner = window_pid(source);
            let Some(birth) = crate::launch_curtain::live_process_creation(owner) else { return; };
            let mut next = p;
            if let Some(game) = renderer {
                if crate::launch_curtain::live_process_creation(game.pid) != Some(game.created) { return; }
                next.previous = front;
                next.previous_pid = owner;
                next.previous_creation = Some(birth);
                next.game = Some(game);
                if !same_hosted_game(next, source) { return; }
            } else if !crate::launch_curtain::steam_panel_may_yield(source, p.launch_input == Some(input)) {
                return;
            }
            let current = || PRESENTATION.lock().unwrap().is_some_and(|item|
                item.surface == p.surface && item.detached == p.detached && eligible(&item));
            if !current()
                || unsafe { GetForegroundWindow() } != source || last_user_input() != Some(input) { return; }
            if p.detached {
                let Some(game) = renderer else { return; };
                let live_popup = || crate::launch_curtain::panel_launch() == Some(serial) && current()
                    && crate::app_controller::input_desktop_matches()
                    && app_copy.get_webview_window(PANEL_WINDOW).is_some_and(|w| w.hwnd().is_ok_and(|h| h.0 == hwnd))
                    && window_pid(hwnd) == std::process::id()
                    && unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 };
                if !live_popup() || window_pid(source) != owner || unsafe { IsIconic(source) != 0 || IsWindowVisible(source) == 0 }
                    || crate::launch_curtain::live_process_creation(owner) != Some(birth)
                    || !same_hosted_game(next, source) || last_user_input() != Some(input)
                    || unsafe { GetForegroundWindow() } != source { return; }
                if unsafe { SetForegroundWindow(hwnd) } == 0 && game.pid == owner {
                    retry_game_focus(hwnd, source, game, owner, Some(birth), Some(input), false, live_popup);
                }
            } else {
                crate::launcher::focus_window_firmly(hwnd);
            }
            if unsafe { GetForegroundWindow() } != hwnd || !current() { return; }
            {
                let mut state = PRESENTATION.lock().unwrap();
                let Some(active) = state.as_mut().filter(|item| item.surface == p.surface && eligible(item)) else { return; };
                let before = *active;
                if renderer.is_some() {
                    next.dashboard = active.dashboard;
                    *active = next;
                }
                // A successful foreground request can itself advance the Windows input stamp.
                active.launch_input = last_user_input();
                if renderer.is_some() {
                    let confirmed = Instant::now();
                    let tick = if active.detached { active.launch_input.unwrap_or(input) } else { input };
                    active.activation = Some(renderer_activation(before, confirmed, tick));
                }
            }
            let label = if p.detached { PANEL_WINDOW } else { "main" };
            if let Some(view) = app_copy.get_webview(label) { let _ = view.set_focus(); }
            crate::diagnostics::record_window_event("overlay-launch-focus");
            crate::log::info(&format!("Panel retained during launch: renderer={} host={label}", renderer.is_some()));
        });
    }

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

    pub(crate) fn diagnostic_panel_game() -> Result<Option<crate::audio_devices::GameProcess>, ()> {
        Ok(PRESENTATION.try_lock().map_err(|_| ())?.as_ref().and_then(|p| p.game))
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

    fn raw_input_tick() -> Option<u32> {
        let mut input = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        (unsafe { GetLastInputInfo(&mut input) } != 0).then_some(input.dwTime)
    }

    pub(super) fn last_user_input() -> Option<u32> {
        let raw = raw_input_tick()?;
        let accepted = ACCEPTED_INPUT.load(Ordering::Acquire);
        let value = user_input(raw, accepted, PAD_ACTIVE_TICK.load(Ordering::Acquire));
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
            || window_pid(old) != p.previous_pid || (!reactivate && unsafe { IsIconic(old) } == 0)
            || crate::launch_curtain::live_process_creation(p.previous_pid) != Some(created)
            || !same_hosted_game(p, old) { return false; }
        let Some(view) = app.get_webview(PANEL_WINDOW) else { return false };
        let parent = view.window();
        if parent.label() != PANEL_WINDOW || !parent.hwnd().is_ok_and(|h| h.0 == hwnd) { return false; }
        let valid = || {
            if !super::input_available() || !crate::app_controller::input_desktop_matches()
                || at.elapsed() >= Duration::from_millis(800)
                || last_user_input() != Some(input) || window_pid(old) != p.previous_pid
                || window_pid(hwnd) != std::process::id() { return false; }
            let owner = unsafe { GetWindow(hwnd, GW_OWNER) };
            if !owner.is_null() && (window_pid(owner) != std::process::id()
                || !app.get_window("main").and_then(|w| w.hwnd().ok()).is_some_and(|h| h.0 == owner)) {
                return false;
            }
            (unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 && (IsIconic(old) != 0 || reactivate && p.game.is_some())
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
            let requested = unsafe { SetForegroundWindow(hwnd) };
            if requested == 0 && front == old && reactivate
                && renderer_reactivated(&p, front as isize, crate::launch_curtain::panel_launch(), last_user_input(), Instant::now()) {
                if let Some(game) = p.game {
                    retry_game_focus(hwnd, old, game, p.previous_pid, Some(created), Some(input), false, || {
                        valid() && crate::launch_curtain::panel_launch() == p.launch_serial
                    });
                }
            }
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
                    let visible = PRESENTATION.lock().unwrap().is_some_and(|p| p.id == pending.id && p.phase == Phase::Visible
                        && p.surface == pending.surface && p.detached == pending.detached && !p.releasing_dashboard);
                    if !visible || last_user_input() != Some(input) || !crate::app_controller::input_desktop_matches() {
                        return false;
                    }
                    let previous = pending.previous as HWND;
                    if window_pid(previous) != pending.previous_pid { return false; }
                    let front = unsafe { GetForegroundWindow() };
                    if pending.game.is_some() && (front.is_null() || front == previous) {
                        if pending.detached {
                            // A borderless renderer may briefly leave no foreground
                            // at all. In that case the popup gets no second blur.
                            if focus_opaque_popup(app, pending.id, true) {
                                crate::diagnostics::record_window_event("overlay-focus-recovered");
                            }
                        } else if pending.previous_creation.is_some()
                            && crate::launch_curtain::live_process_creation(pending.previous_pid) == pending.previous_creation
                            && same_hosted_game(pending, previous)
                            && is_main_window(app, pending.surface as HWND)
                            && unsafe { GetForegroundWindow() } == front {
                            let main = pending.surface as HWND;
                            unsafe { SetForegroundWindow(main); }
                            if unsafe { GetForegroundWindow() } == main {
                                if let Some(view) = app.get_webview("main") { let _ = view.set_focus(); }
                                crate::diagnostics::record_window_event(if pending.dashboard {
                                    "dashboard-focus-recovered"
                                } else { "overlay-focus-recovered" });
                            }
                        }
                    } else if !front.is_null() && front as isize != pending.surface && !is_main_window(app, front) {
                        return false;
                    }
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
    const SDL_GAMEPAD_BUTTON_GUIDE: c_int = 5;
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
        /// A Home chord is in progress on this pad: its buttons and triggers were left out of this sample, and
        /// the interface must not take their absence for a release (guide_gesture.rs, ChordMute).
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        home_chord: bool,
    }

    impl NavigationPad {
        fn new(id: u32, buttons: u32, axes: [i16; 6], youtube_back_held: bool, panel_ticket: Option<u32>, home_chord: bool) -> Self {
            // Clip neutral stick noise and round the rest to keep idle SDL samples off the IPC.
            let axes = axes.map(|value| {
                if value.unsigned_abs() < 3_000 { 0 } else { value / 128 * 128 }
            });
            Self { id, buttons, axes, youtube_back_held, panel_ticket, home_chord }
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
        /// Which triggers, R1 and Start were already held when Home went down (guide_gesture.rs).
        chord: super::guide_gesture::ChordButtons,
        /// What a Home chord in progress hides from Aster's own interface.
        mute: super::guide_gesture::ChordMute,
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
            // Andrea, 21 Dec: no Steam Controller support. With Steam running, even in the background, its
            // Desktop layout sends mouse and keys of its own, and no clean way exists to stop it while Aster
            // is in front; reading the pad as well made every press arrive twice.
            hint(c"SDL_JOYSTICK_HIDAPI_STEAM".as_ptr().cast(), c"0".as_ptr().cast());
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
            let mut home_origin = None;
            let mut panel_press = None;
            let mut last_surface = None;
            // The panel whose game took the front back: its ticket, since when, and how often Aster asked again.
            let mut panel_lost: Option<(u32, Instant, u8)> = None;
            let mut volume_hold = super::guide_gesture::VolumeHold::default();
            let mut pad_control_chord = super::guide_gesture::PadControlChord::default();
            let mut pad_mouse = super::guide_gesture::PadMouseOverride::default();
            let mut pad_mouse_check = Instant::now();
            // A click of that mouse opened or reached another program's window: the mouse goes on there.
            let mut mouse_clicked: Option<(u32, Instant, bool)> = None;
            // The last program in front, for the moments when Windows names none.
            let mut last_owner = 0u32;
            let mut last_front: HWND = std::ptr::null_mut();
            let mut nobody = crate::pad_front::Nobody::default();
            // Another program is in front of Aster's page: the pad is not the page's (pad_front.rs).
            let mut elsewhere = false;
            let mut elsewhere_check: Option<(isize, Instant)> = None;
            let mut elsewhere_told = Instant::now();
            let mut mouse_window_check = Instant::now();
            let mut mouse_raised = 0isize;
            let mut keyboard_button = super::guide_gesture::KeyboardButton::default();
            let mut keyboard_click = None;
            let mut scan = Instant::now() - Duration::from_secs(1);
            let mut foreground_game = ForegroundGame::default();
            let mut call_input = CallInput::default();
            use crate::diagnostics::controller;
            let mut controller_log = controller::Watch::new();
            let mut gameplay = false;
            let mut last_renderer: Option<crate::audio_devices::GameProcess> = None;
            let mut left_game_for: Option<(isize, Instant)> = None;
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
                let scan_due = scan.elapsed() >= Duration::from_secs(1);
                if scan_due {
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
                            if let Some(current) = pads.get(id) {
                                if current.identity.steam_controller() { kind = kind.max(1); }
                                continue;
                            }
                            let handle = open(*id);
                            if handle.is_null() { continue; }
                            let sdl_name = pad_name(gamepad_name, *id).filter(|name| !name.contains(['\n', '\r']));
                            let name = pad_name(joystick_name, *id).or_else(|| sdl_name.clone());
                            let vendor = pad_vendor.map_or(0, |read| read(*id));
                            let product = pad_product.map_or(0, |read| read(*id));
                            let steam_controller = matches!((vendor, product), (0x28de, 0x1302..=0x1305));
                            if steam_controller { kind = kind.max(1); }
                            let virtual_device = !steam_controller && joystick_virtual.is_some_and(|read| read(*id));
                            let identity = PadIdentity::new(*id, name, vendor, product, actual, mapped, virtual_device);
                            let xinput_slot = pad_guid.zip(pad_path).and_then(|(guid, path)| {
                                let driver = guid(*id).data[14];
                                let path = path(*id);
                                if path.is_null() { return None; }
                                xinput_slot(driver, CStr::from_ptr(path).to_bytes())
                            });
                            let guid = pad_guid.map(|read| read(*id).data);
                            pads.insert(*id, LivePad { handle, guide_down: false, identity, xinput_slot, edges: PadEdges::default(), guid, sdl_name, youtube_back_held: 0, chord: Default::default(), mute: Default::default(), light: 0 });
                            topology_changed = true;
                        }
                        if topology_changed {
                            let mut connected: Vec<_> = pads.iter().filter(|(_, pad)| !pad.identity.is_virtual()).collect();
                            super::STEAM_CONTROLLER.store(connected.iter().any(|(_, pad)| pad.identity.steam_controller()), Ordering::Release);
                            super::PHYSICAL_DUALSENSE.store(connected.iter().any(|(_, pad)| pad.identity.physical_dualsense()), Ordering::Release);
                            super::DUALSENSE_WIRELESS.store(connected.iter().any(|(_, pad)| pad.identity.physical_dualsense()
                                && pad_connection.map_or(0, |read| read(pad.handle)) == 2), Ordering::Release);
                    super::XBOX_BRIDGE_PAD.store(connected.iter().any(|(_, pad)| pad.identity.becomes_xbox()), Ordering::Release);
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
                let mut panel_buttons = 0u32;
                let mut physical_activity = false;
                for (&id, pad) in pads.iter() {
                    let mut buttons = 0u64;
                    for button in 0..SDL_GAMEPAD_BUTTON_COUNT { buttons |= u64::from(pressed(pad.handle, button)) << button; }
                    let mut sticks = 0u64;
                    let mut deflected = false;
                    for index in 0..6 {
                        let value = axis(pad.handle, index);
                        held |= value.unsigned_abs() >= 3000;
                        deflected |= value.unsigned_abs() >= 8000;
                        sticks = sticks.rotate_left(11) ^ u64::from(value as u16);
                    }
                    held |= buttons != 0;
                    panel_buttons |= buttons as u32;
                    physical_activity |= (deflected || buttons != 0) && !pad.identity.is_virtual();
                    signature = signature.rotate_left(13) ^ buttons ^ sticks.rotate_left(32) ^ u64::from(id);
                }
                if held || signature != pad_signature { note_pad_activity(); }
                crate::panel_hold::note_pad(held);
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
                let sampling = !pads.is_empty() && !panel_open
                    && crate::steam_dialog_frame::framed() != Some(foreground);
                let foreground_renderer = foreground_game.sample(now, foreground, sampling,
                    || if crate::launch_curtain::configuration_navigation_window(foreground) { None }
                        else if crate::launch_curtain::covering_main() {
                            crate::launch_curtain::launching_renderer(foreground, now)
                        } else { crate::launcher::confirmed_foreground_game(&app, foreground) });
                let foreground_renderer = held_game(last_renderer, foreground_renderer, sampling, window_pid(foreground),
                    |game| crate::launch_curtain::live_process_creation(game.pid) == Some(game.created),
                    || crate::launch_curtain::configuration_navigation_window(foreground)
                        || crate::game_dialog::interactive(foreground).is_some());
                // Leaving the game for another program: the game's cursor confinement must not follow. An overlay
                // or a notice that takes the front for a moment is not leaving, so the same window has to stay
                // there for a second, as in the cursor watchdog (launcher::watch_cursor_clip).
                let front_pid = window_pid(foreground);
                if foreground_renderer.is_none() && !panel_open && !foreground.is_null()
                    && last_renderer.is_some_and(|game| game.pid != front_pid) && front_pid != std::process::id() {
                    left_game_for = Some((foreground as isize, now));
                }
                if let Some((window, since)) = left_game_for {
                    if window != foreground as isize { left_game_for = None; }
                    else if now.saturating_duration_since(since) >= Duration::from_secs(1) {
                        left_game_for = None;
                        crate::launcher::free_cursor_after_game(foreground);
                    }
                }
                last_renderer = remembered_game(last_renderer, foreground_renderer, front_pid, std::process::id(),
                    |game| crate::launch_curtain::live_process_creation(game.pid) == Some(game.created));
                gameplay = foreground_renderer.is_some();
                if gameplay { pad_mouse.drop_followed(front_pid); }
                // A game can switch the coils to rumble without disconnecting the pad.
                if previous_gameplay && !gameplay { crate::pad_haptics::invalidate_wave_mode(); }
                let xbox_requested = crate::dualsense_xbox::requested();
                // Reuse SDL's current readings. Diagnostics never change what counts
                // as user activity for the window manager or the Home gesture.
                let links = (scan_due || topology_changed || inventory.is_some()).then(|| {
                    let mut links = controller::Links::default();
                    for pad in pads.values() {
                        if pad.identity.is_virtual() {
                            links.mirrored = links.mirrored.saturating_add(1);
                            continue;
                        }
                        let count = match pad_connection.map_or(0, |read| read(pad.handle)) {
                            1 => &mut links.wired,
                            2 => &mut links.wireless,
                            _ => &mut links.unknown,
                        };
                        *count = count.saturating_add(1);
                        links.low |= controller::low_battery(pad.identity.battery);
                    }
                    links
                });
                let visible = panel.filter(|p| p.phase == Phase::Visible).map(|p| {
                    let pid = window_pid(foreground);
                    let front = if pid == 0 { controller::Front::Unknown }
                        else if pid == std::process::id() { controller::Front::Aster }
                        else if p.game.is_some_and(|game| game.pid == pid) { controller::Front::Game }
                        else { controller::Front::Other };
                    controller::Presentation {
                        ticket: p.id, dashboard: p.dashboard, detached: p.detached,
                        game: p.game.map(|game| (game.pid, game.created)), front,
                    }
                });
                controller_log.sample(now, links, physical_activity, panel_buttons, visible, gameplay, xbox_requested);
                // The panel inside Aster's window with its game in front again: the game reads the pad under it.
                // After 400 ms of that Aster asks for the front back, three times at most for one panel.
                let lost = panel.filter(|p| p.phase == Phase::Visible && !p.detached && !p.dashboard && p.login.is_none()
                    && !p.releasing_dashboard && p.game.is_some() && !foreground.is_null()
                    && foreground as isize != p.surface && window_pid(foreground) == p.previous_pid);
                match (lost, panel_lost) {
                    (Some(p), Some((id, since, tries))) if id == p.id => {
                        if tries < 3 && now.duration_since(since) >= Duration::from_millis(400) {
                            panel_lost = Some((id, now, tries + 1));
                            let handle = app.clone();
                            let _ = app.run_on_main_thread(move || reclaim_main_panel(&handle, id, tries + 1));
                        }
                    }
                    (Some(p), _) => panel_lost = Some((p.id, now, 0u8)),
                    (None, Some((id, _, tries))) if panel.is_some_and(|p| p.id == id) => panel_lost = Some((id, now, tries)),
                    (None, _) => panel_lost = None,
                }
                // What a Home chord hides, followed in every sample and before anyone is handed the pad: the game
                // behind the virtual pad below, Aster's interface further down. In a game too, so that nothing
                // is ever left over from an earlier moment.
                let home_shortcut = super::HOME_SHORTCUT.load(Ordering::Acquire);
                for pad in pads.values_mut() {
                    let mut all = 0u32;
                    for button in 0..SDL_GAMEPAD_BUTTON_COUNT { all |= u32::from(pressed(pad.handle, button)) << button; }
                    let positions: [i16; 6] = std::array::from_fn(|index| axis(pad.handle, index as c_int));
                    let home = pressed(pad.handle, SDL_GAMEPAD_BUTTON_GUIDE) || super::guide_gesture::home_down(home_shortcut,
                        pad.identity.touchpad_view(), |button| pressed(pad.handle, button));
                    pad.mute.update(home, all, &positions);
                }
                if xbox_requested || xbox_recipient.is_some() {
                    // Any real pad that is not an Xbox one already: the one in use first, then a DualSense.
                    let source = pads.iter().filter(|(_, pad)| pad.identity.becomes_xbox()
                        && pad_connected.is_none_or(|connected| connected(pad.handle)))
                        .min_by_key(|(id, pad)| (pad_state.active_id != Some(**id), !pad.identity.physical_dualsense(), **id))
                        .filter(|_| xbox_requested);
                    // Stop the actual recipient on a pad switch or session end. Never clear
                    // another player's motors, and never replay old trigger values on a new pad.
                    if let Some(id) = xbox_recipient.filter(|&id| source.is_none_or(|(&next, _)| next != id)) {
                        if let Some(pad) = pads.get(&id) {
                            if let Some(rumble) = pad_rumble {
                                if rumble(pad.handle, 0, 0, 0) { crate::pad_haptics::invalidate_wave_mode(); }
                            }
                            if let Some(effect) = pad_effect.filter(|_| pad.identity.physical_dualsense()) {
                                let state = crate::dualsense_xbox::trigger_effect(0, 0);
                                effect(pad.handle, state.as_ptr().cast(), state.len() as c_int);
                            }
                        }
                        xbox_recipient = None;
                        xbox_rumble.0 = [0; 4];
                    }
                    // While the shortcut has made the pad a mouse and keyboard over the game, the virtual Xbox pad
                    // rests as it does under a choice on screen, and the game gets it back when it is turned off.
                    let recipient = foreground_renderer.filter(|_| !crate::notice_overlay::choosing_in_game(foreground)
                        && pad_mouse.get(window_pid(foreground)) != Some(true));
                    let wanted = crate::dualsense_xbox::update(now, recipient, source.map(|(&id, pad)| {
                        let handle = pad.handle;
                        // Andrea, 23 Dec: Home + R2 / L2 is the volume, not the game's trigger. What is pressed
                        // after Home never reaches the game, until it is let go; the sticks and whatever was
                        // already held keep flowing.
                        let mute = pad.mute;
                        (id, move || crate::dualsense_xbox::XboxInput::from_sdl(
                            |button| pressed(handle, button) && !mute.hides_from_game(button),
                            |index| if mute.hides_axis_from_game(index) { 0 } else { axis(handle, index) }))
                    }));
                    // The game's vibration, played on the real pad: the two motors, and the trigger motors
                    // of an Xbox pad as the DualSense's own trigger vibration. A lasting one is renewed.
                    let renew = wanted != [0; 4] && now.duration_since(xbox_rumble.1) >= Duration::from_secs(2);
                    if let Some((&id, pad)) = source.filter(|_| wanted != xbox_rumble.0 || renew) {
                        let sony = pad.identity.physical_dualsense();
                        // A pad without motors in its triggers plays their vibration on the small motor, at half strength.
                        let high = if sony { wanted[1] } else { wanted[1].max(wanted[2].max(wanted[3]) / 2) };
                        if let Some(rumble) = pad_rumble {
                            if rumble(pad.handle, wanted[0], high, 3000) && sony { crate::pad_haptics::invalidate_wave_mode(); }
                        }
                        if let Some(effect) = pad_effect.filter(|_| sony && wanted[2..] != xbox_rumble.0[2..]) {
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
                    let accepted = match route {
                        Some(PowerWay::Xinput(slot)) => xinput_power_off(slot),
                        Some(PowerWay::Bluetooth(address)) => bluetooth_power_off(address),
                        None => false,
                    };
                    crate::log::info(&format!("pad: power method={method} current={} accepted={accepted}", chosen.is_some()));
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
                if (FROZEN.load(Ordering::Acquire) != 0 || crate::setup_pad::holding() || crate::panel_hold::active())
                    && PRESENTATION.lock().map_or(true, |panel| panel.is_none()) { thaw_under_panel(std::ptr::null_mut()); }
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
                let shortcut = super::HOME_SHORTCUT.load(Ordering::Acquire);
                let mut guide_down = false;
                let mut guide_previously_down = false;
                for pad in pads.values_mut() {
                    let down = super::guide_gesture::home_down(shortcut, pad.identity.touchpad_view(),
                        |button| pressed(pad.handle, button));
                    // SDL can report a detached pad before the next device scan.
                    // Losing its last sample must not synthesize a Home release.
                    if (down || pad.guide_down) && pad_connected.is_some_and(|connected| !connected(pad.handle)) {
                        pad.guide_down = false;
                        continue;
                    }
                    guide_down |= down;
                    guide_previously_down |= pad.guide_down;
                    pad.guide_down = down;
                }
                if guide_down || guide_previously_down { remember_guide(!guide_previously_down); }
                // Andrea, 15 Dec: Home + RT raises the volume and Home + LT lowers it, one point a press, repeating
                // while held like a keyboard's key. Such a press opens neither the panel nor the window manager.
                // Andrea, 21 Dec: Home + Start (Options on PlayStation, + on Nintendo) turns the pad's mouse and keyboard
                // on or off for whatever is in front, games included; with a button combination for Home, the
                // combination + R1 does it. Like a Steam Input Guide chord, the extra button uses up the press, so Home
                // never opens on release. With a combination, the combination + LT / RT changes the volume as well as
                // the real Home button + LT / RT.
                let mut trigger = 0;
                let mut chord_used = false;
                let mut toggle_down = false;
                for pad in pads.values_mut() {
                    use super::guide_gesture::{CHORD_LT, CHORD_R1, CHORD_RT, CHORD_START};
                    let combination = shortcut != 0 && pad.guide_down;
                    let home = combination || if shortcut == 0 { pad.guide_down }
                        else { pressed(pad.handle, 5) && pad_connected.is_none_or(|connected| connected(pad.handle)) };
                    // SDL: axis 4 is the left trigger, 5 the right one, 0 to 32767; button 10 is R1, 6 is Start.
                    let down = if axis(pad.handle, 4) > 12_000 { CHORD_LT } else { 0 }
                        | if axis(pad.handle, 5) > 12_000 { CHORD_RT } else { 0 }
                        | if pressed(pad.handle, 10) { CHORD_R1 } else { 0 }
                        | if pressed(pad.handle, 6) { CHORD_START } else { 0 };
                    // Only what is pressed after Home belongs to the chord: with RT, LT or R1 already held
                    // (driving, aiming) Home is still Home.
                    let fresh = pad.chord.fresh(home, down);
                    let (left, right) = (fresh & CHORD_LT != 0, fresh & CHORD_RT != 0);
                    if combination {
                        // Andrea, 21 Dec: the combination + R1 (the right shoulder), not RT.
                        let shoulder = fresh & CHORD_R1 != 0;
                        chord_used |= left || right || shoulder;
                        toggle_down |= shoulder;
                        // With RT free again, the combination + LT / RT is the volume too: a pad without a Home
                        // button keeps it.
                        if right { trigger = 1; } else if trigger == 0 && left { trigger = -1; }
                        continue;
                    }
                    if !home { continue; }
                    // Start: Menu on Xbox, Options on PlayStation, + on Nintendo.
                    if shortcut == 0 && fresh & CHORD_START != 0 {
                        chord_used = true;
                        toggle_down = true;
                        continue;
                    }
                    if right { trigger = 1; } else if trigger == 0 && left { trigger = -1; }
                }
                let points = volume_hold.sample(now, trigger);
                if points != 0 { crate::volume_watch::nudge(points); }
                if now.duration_since(pad_mouse_check) >= Duration::from_secs(1) {
                    pad_mouse_check = now;
                    pad_mouse.expire(crate::launch_curtain::live_process_creation);
                }
                if pad_control_chord.sample(guide_previously_down, toggle_down) {
                    // With no window in front for a moment, the program that was there last is the one meant.
                    let pid = match window_pid(foreground) { 0 => last_owner, pid => pid };
                    // Aster's own windows already work with the pad; there the shortcut only says so.
                    let state = (pid != 0 && pid != std::process::id()).then(|| {
                        // What the window does with the pad when no choice is held: the same scope the loop
                        // below gives it (a setup window, a game's dialog and a Steam prompt count, not
                        // only the apps Aster opened).
                        let scope = controller_scope(&app, foreground);
                        let default_on = crate::app_controller::pad_scope(gameplay, scope.is_some_and(|scope| !scope.allowed_over_game())
                            && crate::launcher::foreground_is_tracked_game(foreground), scope).is_some();
                        pad_mouse.toggle(pid, crate::launch_curtain::live_process_creation(pid), default_on)
                    });
                    mouse_clicked = None;
                    mouse_raised = 0;
                    if state == Some(true) { crate::app_hints::mouse_started(); }
                    crate::log::info(&format!("pad mouse shortcut: pid={pid} game={gameplay} on={state:?}"));
                    let _ = app.emit_to("main", "aster-pad-control-toggle", state);
                }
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
                    // While Home is held, and until all of its chord has been let go, none of it is navigation.
                    let (mut shown, mut shown_axes) = (main_buttons, axes);
                    pad.mute.hide(&mut shown, &mut shown_axes);
                    navigation_pads.push(NavigationPad::new(id, shown & !(1 << SDL_GAMEPAD_BUTTON_GUIDE), shown_axes, pad.youtube_back_held != 0, panel_ticket, pad.mute.in_progress()));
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
                let input_available = super::input_available();
                if guide_down && !guide_previously_down {
                    home_origin = None;
                    panel_press = panel.filter(|p| shortcut == 0 && trigger == 0 && input_available && visible_center(p)
                        && p.surface == foreground as isize).and_then(|p| {
                        let input = raw_input_tick();
                        let press = PanelPress::begin(p.id, p.surface, GetForegroundWindow() as isize, now, input)?;
                        let mut state = PRESENTATION.lock().unwrap();
                        let current = state.as_mut().filter(|item| visible_center(item) && press.matches(item.id, item.surface))?;
                        current.closing_guide = Some(press);
                        Some(press)
                    });
                    if shortcut == 0 && input_available && !panel_open && !crate::launch_curtain::covering_main() {
                        let current = (foreground as isize, foreground_renderer);
                        let (window, game) = if foreground_renderer.is_some() || window_pid(foreground) == std::process::id() {
                            current
                        } else { last_surface.unwrap_or(current) };
                        home_origin = Some(HomeOrigin { window, game, input: last_user_input(), pressed: now });
                    }
                }
                last_surface = Some((foreground as isize, foreground_renderer));
                let held_ms = guide_gesture.held(now).map_or(0, |held| held.as_millis());
                if let Some(long) = guide_gesture.sample(now, guide_down, guide_previously_down, trigger != 0 || chord_used,
                    || !input_available || external_keyboard::dismiss(&app)).filter(|_| input_available) {
                    let handle = app.clone();
                    let epoch_ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis());
                    crate::log::info(&format!("{} held_ms={held_ms} epoch_ms={epoch_ms}",
                        if long { "Home held: dashboard requested" } else { "Home released: panel requested" }));
                    crate::home_timing::mark(if long { "pad-home-held" } else { "pad-home-released" });
                    let origin = home_origin.take();
                    let close = if long { None } else { panel_press.take() };
                    let _ = app.run_on_main_thread(move || {
                        if let Some(press) = close {
                            return close_from_guide(&handle, press);
                        }
                        show_pad_home(&handle, long, origin);
                    });
                    foreground = GetForegroundWindow();
                }
                if panel_press.is_some() && guide_gesture.held(now).is_none() {
                    // A long press, volume chord or keyboard dismissal consumed it.
                    if let Some(p) = PRESENTATION.lock().unwrap().as_mut().filter(|p| p.closing_guide == panel_press) {
                        p.closing_guide = None;
                    }
                    panel_press = None;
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
                // The shortcut's choice for the program in front: on also over a game, off also in an app.
                let front_owner = window_pid(foreground);
                let aster = front_owner == std::process::id();
                // A program that a click of the pad opened, or that the one with the mouse on opened by itself:
                // the mouse goes on there. Never into a game, and never into an app with rules of its own.
                let clicked_from = mouse_clicked.filter(|(from, at, by_hand)| *from != front_owner
                    && now.duration_since(*at) <= Duration::from_millis(if *by_hand { 1500 } else { 6000 }));
                if mouse_clicked.is_some_and(|(_, at, _)| now.duration_since(at) > Duration::from_secs(6)) { mouse_clicked = None; }
                if front_owner != 0 && front_owner != last_owner {
                    if clicked_from.is_some() { mouse_clicked = None; }
                    if !aster && !gameplay && pad_mouse.get(front_owner).is_none() && !panel_open {
                        let by_hand = clicked_from.is_some_and(|(_, _, by_hand)| by_hand);
                        let opened = crate::pad_front::opened_by(front_owner, &pad_mouse.with_mouse());
                        if (by_hand || (clicked_from.is_some() || opened.is_some())
                            && !crate::launcher::foreground_is_tracked_game(foreground))
                            && crate::launcher::app_navigation_id(foreground).is_none()
                            && crate::pad_front::may_follow(foreground) {
                            pad_mouse.follow(front_owner, crate::launch_curtain::live_process_creation(front_owner));
                            crate::log::info(&format!("pad mouse: goes on in pid={front_owner}, {}", match opened {
                                Some(parent) => format!("opened by pid={parent}"),
                                None => "reached with a click".into(),
                            }));
                        }
                    }
                    last_owner = front_owner;
                }
                let forced = pad_mouse.get(front_owner);
                // Whose the pad is. Aster's page may use it without the focus (Windows can refuse it at the
                // start), but never from behind another program, whatever that program is.
                if elsewhere_check.is_none_or(|(window, at)| window != foreground as isize || now.duration_since(at) >= Duration::from_millis(200)) {
                    elsewhere_check = Some((foreground as isize, now));
                    let subject = if foreground.is_null() { last_front } else { foreground };
                    let away = !panel_open && !aster && !crate::launch_curtain::covering_main()
                        && crate::steam_dialog_frame::framed() != Some(subject)
                        && (!foreground.is_null() && forced == Some(true)
                            || app.get_window("main").and_then(|main| main.hwnd().ok()).is_some_and(|main| crate::pad_front::covers(main.0, subject)));
                    if !foreground.is_null() { last_front = foreground; }
                    let changed = away != elsewhere;
                    if changed || away && now.duration_since(elsewhere_told) >= Duration::from_secs(2) {
                        elsewhere = away;
                        elsewhere_told = now;
                        let _ = app.emit_to("main", "aster-pad-elsewhere", away);
                    }
                    if changed && !pads.is_empty() {
                        crate::log::info(&format!("pad: {} front={} mouse={forced:?} game={gameplay}",
                            if away { "belongs to the program in front, not to Aster's page," } else { "back to Aster's page," },
                            crate::pad_front::describe(foreground)));
                    }
                }
                if nobody.due(now, foreground.is_null() && !pads.is_empty() && !panel_open && !gameplay && last_renderer.is_none()
                    && input_available && last_owner != 0 && last_owner != std::process::id() && !crate::launch_curtain::covering_main()
                    && crate::app_controller::input_desktop_matches()) {
                    crate::pad_front::give_front(last_owner);
                }
                if gameplay && forced == Some(true) && now.duration_since(mouse_window_check) >= Duration::from_millis(400) {
                    mouse_window_check = now;
                    if let Some(window) = crate::game_dialog::beside(foreground).filter(|&window| window as isize != mouse_raised) {
                        mouse_raised = window as isize;
                        let focused = crate::game_dialog::raise(window);
                        crate::log::info(&format!("pad mouse: a smaller window of the game brought in front of it, focused={focused}"));
                    }
                }
                if (gameplay && forced != Some(true)) || call_target.is_some() {
                    crate::app_hints::tick(&app, foreground as isize, None, false, false, false);
                    // Keep the keyboard responsive during a call even without a gamepad.
                    std::thread::sleep(Duration::from_millis(8));
                    continue;
                }
                // The same press must not click, submit a dialog or adjust the
                // volume a second time through the desktop mapping.
                // A trigger or button of a Home chord still down after Home was let go is not a press either.
                let chord_ending = pads.values().any(|pad| pad.mute.active());
                let controller = super::guide_pad_state::navigation_pad(pad_state.active_id, pads.keys().copied())
                    .filter(|_| !guide_down && !guide_previously_down && !chord_ending)
                    .and_then(|id| pads.get(&id).map(|pad| (id, pad)));
                let youtube_device = controller.filter(|_| !presented()).map(|(id, pad)| (id, pad.handle));
                youtube_pad.tick(&app, foreground, youtube_device, axis, pressed);
                // A game window is never driven as an app, even when the renderer checks missed it.
                let scope = controller_scope(&app, foreground);
                let scope = crate::app_controller::pad_scope(gameplay,
                    scope.is_some_and(|scope| !scope.allowed_over_game()) && crate::launcher::foreground_is_tracked_game(foreground), scope);
                let scope = match forced {
                    Some(false) => None,
                    Some(true) => scope.or(Some(Scope::Anywhere)),
                    None => scope,
                };
                let origin = scope.filter(|_| !pads.is_empty()).and_then(|scope| Origin::tracked(foreground, scope));
                // View, or a press of the touchpad: the keyboard by hand, for a field Windows says nothing about.
                match controller.zip(scope).filter(|(_, scope)| external_keyboard::manual_scope(*scope)
                    && !crate::site_viewer::TvPad::owns_navigation(foreground)) {
                    None => keyboard_button.reset(),
                    Some(((_, pad), scope)) => {
                        let down = pressed(pad.handle, 4) || pressed(pad.handle, 20);
                        let other = down && (0..SDL_GAMEPAD_BUTTON_COUNT).any(|button| button != 4 && button != 20 && pressed(pad.handle, button));
                        if keyboard_button.sample(now, down, other) { external_keyboard::toggle_by_hand(&app, foreground, scope); }
                    }
                }
                let typing = external_keyboard::present_for(&app, origin);
                // A setup dialog must receive a neutral pad first. Opening a game
                // with Enter, or still holding A from Aster, isn't a hint request.
                let hinted = scope.filter(|scope| match scope {
                    Scope::Browser | Scope::Application => typing.is_none() && !crate::site_viewer::TvPad::owns_navigation(foreground),
                    Scope::AppDialog | Scope::GameDialog(_) | Scope::LaunchConfiguration if typing.is_some() => false,
                    Scope::AppDialog | Scope::LaunchConfiguration | Scope::ManualConfiguration | Scope::GameDialog(_) | Scope::SteamPrompt(_)
                    | Scope::OfferSetup | Scope::AssistedSetup =>
                        controller.is_some_and(|(id, _)| app_controller.ready_for(foreground, id, *scope)),
                    Scope::Anywhere => typing.is_none(),
                    Scope::AccountPanel | Scope::SetupPad | Scope::ElevatedApp => false,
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
                            mouse_clicked = matches!(scope, Scope::Anywhere | Scope::Application | Scope::Browser | Scope::AppDialog)
                                .then_some((front_owner, now, scope == Scope::Anywhere));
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

    // A game can switch display modes with no foreground HWND for several
    // seconds. A null handle is not an activation failure. Only wait for the
    // exact renderer that owned the display when this dashboard opened.
    fn switching_display(foreground: isize, game: crate::audio_devices::GameProcess,
        owner: u32, creation: Option<u64>, visible: bool, minimized: bool) -> bool {
        foreground == 0 && return_ready(owner == game.pid && creation == Some(game.created), visible, minimized)
    }

    pub(super) fn dashboard_switch_pending(ticket: u32) -> bool {
        let Some(p) = *PRESENTATION.lock().unwrap() else { return false };
        if p.id != ticket || p.phase != Phase::Returning || !p.dashboard || p.releasing_dashboard
            || p.detached || p.login.is_some() || !super::input_available() { return false; }
        let Some(game) = p.game else { return false };
        if game.pid != p.previous_pid || Some(game.created) != p.previous_creation { return false; }
        let original = p.previous as HWND;
        switching_display(unsafe { GetForegroundWindow() } as isize, game,
            window_pid(original), crate::launch_curtain::live_process_creation(game.pid),
            unsafe { IsWindowVisible(original) } != 0, unsafe { IsIconic(original) } != 0)
    }

    pub(super) fn take_dashboard_recall(ticket: u32) -> bool {
        let mut state = PRESENTATION.lock().unwrap();
        state.as_mut().is_some_and(|p| p.id == ticket && std::mem::take(&mut p.dashboard_recalled))
    }

    #[test]
    fn dashboard_waits_for_the_actual_foreground_across_a_long_display_switch() {
        let game = crate::audio_devices::GameProcess { pid: 7, created: 100 };
        let pending = |front| switching_display(front, game, 7, Some(100), true, false);
        // Portal 2: 9.307 s of empty foreground before the same renderer returned.
        let samples = [(0, 0), (3728, 0), (5015, 0), (9306, 0), (9307, 42)];
        assert_eq!(samples.into_iter().find(|&(_, front)| !pending(front)), Some((9307, 42)));
        assert!(!pending(91)); // Alt+Tab to another application
    }

    #[test]
    fn dashboard_does_not_extend_return_for_a_lost_or_reused_renderer() {
        let game = crate::audio_devices::GameProcess { pid: 7, created: 100 };
        let pending = |pid, birth, visible, iconic| switching_display(0, game, pid, birth, visible, iconic);
        assert!(!pending(8, Some(100), true, false));
        assert!(!pending(7, Some(101), true, false));
        assert!(!pending(7, None, true, false));
        assert!(!pending(7, Some(100), false, false));
        assert!(!pending(7, Some(100), true, true));
    }

    fn wait_for_replacement(expected: Option<u64>, current: Option<u64>, original_exists: bool) -> bool {
        // A game can recreate its main window. An exited game or a different
        // process reusing its PID cannot provide that replacement.
        expected.map_or(original_exists, |birth| current == Some(birth))
    }

    #[test]
    fn panel_return_waits_only_for_a_possible_replacement() {
        assert!(wait_for_replacement(Some(17), Some(17), false));
        assert!(!wait_for_replacement(Some(17), None, false));
        assert!(!wait_for_replacement(Some(17), Some(19), false));
        // Keep the existing retry budget for protected apps whose original
        // handle can become visible again without exposing a process time.
        assert!(wait_for_replacement(None, None, true));
        assert!(!wait_for_replacement(None, None, false));
        assert!(!wait_for_replacement(None, Some(19), false));
        assert!(!return_identity(None, None, false));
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
        fn steam_status_opens_directly_into_a_popup_that_waits_for_its_renderer() {
            let waiting = Presentation { id: 3, previous: 15, previous_pid: 101, steam_origin: None, closing_guide: None,
                login: None, dashboard: false, asked: Instant::now(), retry_focus: true, was_minimized: false,
                cloaked: false, detached: false, surface: 10, previous_creation: Some(50), game: None,
                hosted_full: false, original_aspect: None, selected_original: false, releasing_dashboard: false,
                dashboard_recalled: false, activation: None, launch_input: None, launch_serial: Some(21),
                phase: Phase::Waiting };
            let bind = |p: &mut Presentation| bind_launch_origin(p, 15, 21, 10, 70, 8);
            for mut other in [Presentation { launch_serial: Some(22), ..waiting }, Presentation { previous: 14, ..waiting },
                Presentation { login: Some(LoginSurface::Window), ..waiting }, Presentation { phase: Phase::Returning, ..waiting },
                Presentation { surface: 11, ..waiting }, Presentation { dashboard: true, ..waiting }] {
                assert!(!bind(&mut other));
            }
            let mut p = waiting;
            assert!(bind(&mut p));
            assert_eq!(p.previous, 10);
            assert_eq!(p.previous_pid, std::process::id());
            assert_eq!(p.previous_creation, Some(70));
            assert!(!bind(&mut p));
            let popup = Presentation { phase: Phase::Visible, detached: true, surface: 11, ..p };
            let game = crate::audio_devices::GameProcess { pid: 202, created: 77 };
            assert!(popup_awaits_renderer(&popup, 10, Some(21)));
            assert!(!launch_panel_claim(&popup, 10, 21, 3, 15, None));
            assert!(!launch_panel_claim(&popup, 10, 22, 3, 12, Some(game)));
            assert!(launch_panel_claim(&popup, 10, 21, 3, 12, Some(game)));
        }

        fn launch_popup() -> Presentation {
            Presentation { id: 3, previous: 10, previous_pid: 101, steam_origin: None, closing_guide: None,
                login: None, dashboard: false, asked: Instant::now(), retry_focus: false, was_minimized: false,
                cloaked: false, detached: true, surface: 11, previous_creation: Some(50), game: None,
                hosted_full: false, original_aspect: None, selected_original: false, releasing_dashboard: false,
                dashboard_recalled: false, activation: None, launch_input: Some(8), launch_serial: Some(21),
                phase: Phase::Visible }
        }

        #[test]
        fn preview_only_for_the_original_desktop_renderer() {
            let p = Presentation { dashboard: true, detached: false, launch_serial: None,
                game: Some(crate::audio_devices::GameProcess { pid: 101, created: 50 }), ..launch_popup() };
            assert_eq!(preview_ticket(p, 10, 101, 50), Some((3, 11)));
            for target in [(11, 101, 50), (10, 102, 50), (10, 101, 51)] {
                assert!(preview_ticket(p, target.0, target.1, target.2).is_none());
            }
            for other in [Presentation { dashboard: false, ..p }, Presentation { detached: true, ..p },
                Presentation { launch_serial: Some(12), ..p }, Presentation { game: None, ..p },
                Presentation { releasing_dashboard: true, ..p }, Presentation { phase: Phase::Returning, ..p },
                Presentation { previous_creation: None, ..p }, Presentation { surface: 0, ..p }] {
                assert!(preview_ticket(other, 10, 101, 50).is_none());
            }
        }

        #[test]
        fn first_confirmation_supersedes_launcher_blur_without_renewing_retries() {
            let popup = launch_popup();
            let requested = Instant::now();
            let confirmed = requested + Duration::from_millis(909);
            let game = crate::audio_devices::GameProcess { pid: 202, created: 77 };
            let bound = Presentation { previous: 12, previous_pid: game.pid, previous_creation: Some(game.created),
                game: Some(game), activation: Some(renderer_activation(popup, confirmed, 8)), ..popup };
            assert!(!same_blur_target(popup, bound));
            assert!(same_blur_target(bound, bound));
            assert!(renderer_reactivated(&bound, 12, Some(21), Some(8), confirmed + Duration::from_millis(21)));
            let retry = Presentation { activation: Some(renderer_activation(bound, confirmed + Duration::from_millis(200), 9)), ..bound };
            assert!(!renderer_reactivated(&retry, 12, Some(21), Some(9), confirmed + Duration::from_millis(800)));
            assert!(!same_blur_target(bound, Presentation { previous_creation: Some(78), ..bound }));
            assert!(!same_blur_target(bound, Presentation { releasing_dashboard: true, ..bound }));
            assert!(!same_blur_target(bound, Presentation { surface: 13, ..bound }));
        }

        #[test]
        fn promotion_waits_for_the_same_popup_across_renderer_resize() {
            let popup = launch_popup();
            let step = |p, front, previous, ms| promotion_step(Some(p), 3, 10, front, Some(21), previous, Duration::from_millis(ms));
            let wait = step(popup, 12, Promotion::Ready, 0);
            assert_eq!(wait, Promotion::Wait { surface: 11, serial: 21 });
            // The tiny window grows at 451 ms. A third process briefly takes
            // activation. No command should be sent to either of them.
            for (ms, front) in [(180, 0), (451, 12), (484, 15), (640, 12)] {
                assert_eq!(step(popup, front, wait, ms), wait);
            }
            let game = crate::audio_devices::GameProcess { pid: 202, created: 77 };
            assert!(launch_panel_claim(&popup, 10, 21, 3, 12, Some(game)));
            let retained = Presentation { previous: 12, previous_pid: 202, previous_creation: Some(77),
                game: Some(game), activation: Some((Instant::now(), 8)), ..popup };
            assert_eq!(step(retained, 11, wait, 656), Promotion::Ready);
            assert_eq!(step(popup, 10, wait, 656), Promotion::Ready);
            assert_eq!(step(popup, 11, Promotion::Ready, 0), Promotion::Ready);
            assert_eq!(step(popup, 12, wait, 1000), Promotion::Cancel);
            for changed in [Presentation { id: 4, ..popup }, Presentation { surface: 14, ..popup },
                Presentation { login: Some(LoginSurface::Window), ..popup }, Presentation { releasing_dashboard: true, ..popup },
                Presentation { phase: Phase::Returning, ..popup }] {
                assert_eq!(step(changed, 11, wait, 640), Promotion::Cancel);
            }
            assert_eq!(promotion_step(Some(popup), 3, 10, 11, Some(22), wait, Duration::ZERO), Promotion::Cancel);
            assert_eq!(promotion_step(None, 3, 10, 11, Some(21), wait, Duration::ZERO), Promotion::Cancel);
        }

        #[test]
        fn promoted_dashboard_cannot_take_a_different_launch() {
            let dashboard = Presentation { dashboard: true, detached: false, surface: 10, ..launch_popup() };
            let game = crate::audio_devices::GameProcess { pid: 202, created: 77 };
            for renderer in [None, Some(game)] {
                let claim = |p: &Presentation, serial| launch_panel_claim(p, 10, serial, 3, 12, renderer);
                assert!(claim(&dashboard, 21));
                assert!(!claim(&dashboard, 22));
                assert!(claim(&Presentation { launch_serial: None, ..dashboard }, 22));
                assert!(!claim(&Presentation { releasing_dashboard: true, ..dashboard }, 21));
            }
        }

        #[test]
        fn early_popup_waits_for_its_renderer_without_claiming_unrelated_windows() {
            let p = Presentation { id: 3, previous: 10, previous_pid: 101, steam_origin: None, closing_guide: None,
                login: None, dashboard: false, asked: Instant::now(), retry_focus: false, was_minimized: false,
                cloaked: false, detached: true, surface: 11, previous_creation: Some(50), game: None,
                hosted_full: false, original_aspect: None, selected_original: false, releasing_dashboard: false,
                dashboard_recalled: false, activation: None, launch_input: Some(8), launch_serial: Some(21),
                phase: Phase::Visible };
            let game = crate::audio_devices::GameProcess { pid: 202, created: 77 };
            let claim = |item: &Presentation| launch_panel_claim(item, 10, 21, 3, 12, Some(game));
            assert!(popup_awaits_renderer(&p, 10, Some(21)));
            assert!(claim(&p));
            assert!(!launch_panel_claim(&p, 10, 21, 3, 12, None));
            assert!(!launch_panel_claim(&p, 10, 21, 4, 12, Some(game)));
            assert!(!popup_awaits_renderer(&p, 10, None));
            for other in [Presentation { launch_serial: Some(22), ..p }, Presentation { previous: 13, ..p },
                Presentation { login: Some(LoginSurface::Window), ..p }, Presentation { phase: Phase::Returning, ..p },
                Presentation { launch_input: None, ..p }, Presentation { releasing_dashboard: true, ..p },
                Presentation { surface: 10, ..p }, Presentation { dashboard: true, ..p }] {
                assert!(!popup_awaits_renderer(&other, 10, Some(21)));
                assert!(!claim(&other));
            }
            let bound = Presentation { previous: 12, game: Some(game), activation: Some((Instant::now(), 8)), ..p };
            assert!(!popup_awaits_renderer(&bound, 10, Some(21)));
            assert!(claim(&bound));
            let (at, _) = bound.activation.unwrap();
            let second_blur = at + Duration::from_millis(73);
            assert!(renderer_reactivated(&bound, 12, Some(21), Some(8), second_blur));
            assert!(!renderer_reactivated(&bound, 12, Some(21), Some(8), at + Duration::from_millis(800)));
            assert!(!renderer_reactivated(&bound, 12, Some(22), Some(8), second_blur));
            assert!(!renderer_reactivated(&bound, 14, Some(21), Some(8), second_blur));
            assert!(!renderer_reactivated(&bound, 12, Some(21), Some(9), second_blur));
            assert!(!renderer_reactivated(&p, 10, Some(21), Some(8), second_blur));
            assert!(!claim(&Presentation { activation: None, ..bound }));
            assert!(!claim(&Presentation { previous: 14, ..bound }));
            assert!(!claim(&Presentation { game: Some(crate::audio_devices::GameProcess { created: 78, ..game }), ..bound }));
            let in_main = Presentation { detached: false, surface: 10, ..p };
            assert!(!popup_awaits_renderer(&in_main, 10, Some(21)));
            assert!(launch_panel_claim(&in_main, 10, 21, 3, 12, None));
            assert!(claim(&in_main));
        }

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
            // An ordinary game too (Deathloop, 21 Dec: attached, and the request was refused all the same):
            // without the foreground the panel would open over a game that still reads the pad.
            if valid() {
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP};
                let key = |flags| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0xE8, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } };
                let taps = [key(0), key(KEYEVENTF_KEYUP)];
                // Aster's own key is not the player's input.
                note_pad_activity();
                crate::launcher::note_own_key();
                SendInput(taps.len() as u32, taps.as_ptr(), std::mem::size_of::<windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT>() as i32);
                note_pad_activity();
                let focused = GetForegroundWindow() == previous && SetForegroundWindow(target) != 0 || GetForegroundWindow() == target;
                crate::log::info(&format!("Home focus recovery: dashboard={dashboard} hosted={hosted} queue=silent-key focused={focused}"));
                if focused { return true; }
            }
        }
        false
    }

    fn controller_scope(app: &AppHandle, foreground: HWND) -> Option<Scope> {
        if foreground.is_null() { return None; }
        if crate::launcher::native_dialog_navigation_window(foreground) {
            return crate::app_controller::permits_game_input(foreground).then_some(Scope::AppDialog);
        }
        if presented() { return None; }
        if crate::steam_dialog_frame::framed() == Some(foreground) {
            return crate::steam_dialog_frame::controller_target(foreground).map(Scope::SteamPrompt);
        }
        if crate::amazon_games::signin::owns(foreground) || crate::artwork_account::owns(foreground) { return Some(Scope::AccountPanel); }
        if crate::login_window::owns(foreground) {
            return Some(if Scope::app_dialog(foreground) { Scope::AppDialog } else { Scope::Browser });
        }
        if crate::launch_curtain::configuration_navigation_window(foreground) {
            if !super::gamepad_connected() { return None; }
            return Some(Scope::configuration(foreground));
        }
        if super::gamepad_connected() {
            if let Some(dialog) = crate::game_dialog::interactive(foreground) {
                return (!crate::xenia_prompt::presented() && crate::app_controller::permits_game_input(foreground))
                    .then_some(Scope::GameDialog(dialog));
            }
        }
        if crate::launcher::app_navigation_window(foreground)
            && crate::app_controller::permits_game_input(foreground) {
            // Andrea, 19 Dec: an app whose properties turn off Aster's mouse and keyboard
            // gets the controller as it is.
            if crate::launcher::app_navigation_id(foreground).is_some_and(|id| pad_control_off(app, &id)) { return None; }
            if Scope::app_dialog(foreground) { return Some(Scope::AppDialog); }
            return Some(if crate::launcher::browser_navigation_window(foreground) { Scope::Browser } else { Scope::Application });
        }
        // Item 14: the same app running as administrator. Windows keeps Aster's input out of it, so the
        // signed helper drives it (setup_pad::follow_elevated) and this loop sends nothing there.
        if crate::launcher::app_navigation_window(foreground) && crate::app_controller::elevated(foreground)
            && !crate::launcher::foreground_is_tracked_game(foreground)
            && !crate::launcher::app_navigation_id(foreground).is_some_and(|id| pad_control_off(app, &id)) {
            crate::setup_pad::follow_elevated(foreground);
        }
        None
    }

    fn pad_control_off(app: &AppHandle, id: &str) -> bool {
        let state = app.state::<crate::store::AppState>();
        let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
        user.settings.aster.as_ref().and_then(|prefs| prefs.get("appPadControlOff")).and_then(|apps| apps.get(id))
            .and_then(serde_json::Value::as_bool).unwrap_or(false)
    }

    fn cloak(hwnd: HWND, hidden: bool) -> bool {
        crate::home_timing::mark(if hidden { "main-cloak" } else { "main-uncloak" });
        let value = i32::from(hidden);
        unsafe {
            DwmSetWindowAttribute(hwnd, DWMWA_CLOAK as u32, (&value as *const i32).cast(),
                std::mem::size_of_val(&value) as u32) >= 0
        }
    }

    /// What closing the Control Center does to main and to the popup, in this order.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum CloseStep {
        /// The finestra d'avvio is main: put it on top, right under the popup, before anything goes.
        CurtainUnderPanel,
        /// No launch is covering the screen: main stops being topmost as before.
        DropTopmost,
        HidePanel,
    }

    /// Andrea, 21 Dec: opening the Control Center during a launch and closing it showed, for a frame,
    /// the windows the finestra d'avvio hides. Closing dropped main's topmost (the curtain lives in main)
    /// and the curtain's watchdog raised it again only later. While the curtain covers the screen it
    /// keeps topmost and is placed first; only then does the Control Center go.
    fn close_order(curtain_covering: bool) -> [CloseStep; 2] {
        if curtain_covering { [CloseStep::CurtainUnderPanel, CloseStep::HidePanel] }
        else { [CloseStep::DropTopmost, CloseStep::HidePanel] }
    }

    #[test]
    fn the_curtain_covers_before_the_control_center_goes() {
        assert_eq!(close_order(true), [CloseStep::CurtainUnderPanel, CloseStep::HidePanel]);
        assert_eq!(close_order(false), [CloseStep::DropTopmost, CloseStep::HidePanel]);
        // Never a step that lowers main while the curtain covers.
        assert!(!close_order(true).contains(&CloseStep::DropTopmost));
    }

    /// Main gives up topmost after a presentation, except while the launch curtain lives in it:
    /// then it stays topmost, placed right under `panel` (or at the top) so no frame shows what it hides.
    fn release_main_topmost(window: &tauri::Window, panel: Option<HWND>) {
        static WAITING_FOR_CURTAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        for step in close_order(crate::launch_curtain::covering_main()) {
            match step {
                CloseStep::CurtainUnderPanel => if let Ok(main) = window.hwnd() {
                    let after = panel.filter(|panel| !panel.is_null() && *panel != main.0).unwrap_or(HWND_TOPMOST);
                    unsafe { SetWindowPos(main.0, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER) };
                    if unsafe { GetWindowLongPtrW(main.0, GWL_EXSTYLE) } & WS_EX_TOPMOST as isize == 0 {
                        unsafe { SetWindowPos(main.0, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER) };
                    }
                    // The window library still records main as always on top. Clear that once the curtain has
                    // lowered main itself, so a later style change cannot raise main over the game; by then
                    // the call changes nothing on screen (HWND_NOTOPMOST on a window that is not topmost).
                    // One waiting thread is enough, however many panels close meanwhile.
                    if WAITING_FOR_CURTAIN.swap(true, Ordering::AcqRel) { continue; }
                    let app = window.app_handle().clone();
                    std::thread::spawn(move || {
                        let deadline = Instant::now() + Duration::from_secs(600);
                        while crate::launch_curtain::covering_main() && Instant::now() < deadline {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        WAITING_FOR_CURTAIN.store(false, Ordering::Release);
                        let ui = app.clone();
                        let _ = app.run_on_main_thread(move || {
                            if PRESENTATION.lock().unwrap_or_else(|e| e.into_inner()).is_some() || crate::launch_curtain::covering_main() { return; }
                            if let Some(main) = ui.get_window("main") { main.set_always_on_top(false).ok(); }
                        });
                    });
                },
                CloseStep::DropTopmost => { window.set_always_on_top(false).ok(); }
                CloseStep::HidePanel => {}
            }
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
        take_waiting(pending.id);
        if let Some(window) = app.get_webview_window(PANEL_WINDOW) { let _ = window.destroy(); }
        restore_main_visibility(app, pending);
    }

    pub(super) fn panel_destroyed(app: &AppHandle, hwnd: Option<isize>) {
        let pending = {
            let mut state = PRESENTATION.lock().unwrap();
            if state.is_some_and(|item| item.detached && (hwnd == Some(item.surface)
                || unsafe { IsWindow(item.surface as HWND) } == 0)) { state.take() } else { None }
        };
        if let Some(pending) = pending {
            release_opening_frame(pending.id);
            restore_main_visibility(app, pending);
            if pending.phase == Phase::Visible {
                // A destroyed WebView need not deliver pagehide. Retire only its own portal.
                let _ = app.emit_to("main", "aster-guide", serde_json::json!({ "lostTicket": pending.id }));
                crate::diagnostics::record_window_event("overlay-window-lost");
            }
        }
    }

    fn is_main_window(app: &AppHandle, window: HWND) -> bool {
        !window.is_null() && app.get_window("main").and_then(|main| main.hwnd().ok()).is_some_and(|main| main.0 == window)
    }


    // Windows may briefly report no foreground while transferring activation.
    // A blurred window gets no second event when that transfer eventually ends.
    pub(super) fn panel_blurred(app: &AppHandle, hwnd: isize) {
        let state = *PRESENTATION.lock().unwrap();
        let Some(pending) = state.filter(|item| item.detached && item.surface == hwnd) else { return; };
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            for attempt in 0..=12 {
                tokio::time::sleep(Duration::from_millis(if attempt == 0 { 45 } else { 80 })).await;
                let retry = super::on_main(app.clone(), move |app| {
                    let state = *PRESENTATION.lock().unwrap();
                    let Some(current) = state.filter(|p| p.id == pending.id && p.surface == hwnd
                        && p.detached && p.phase == Phase::Visible && !p.releasing_dashboard) else { return false; };
                    if !same_blur_target(pending, current) {
                        crate::diagnostics::record_window_event("overlay-blur-superseded");
                        return false;
                    }
                    let foreground = unsafe { GetForegroundWindow() };
                    let popup = hwnd as HWND;
                    if foreground == popup || crate::launcher::native_dialog_navigation_window(foreground) { return false; }
                    if attempt == 0 { crate::diagnostics::record_window_event("overlay-focus-lost"); }

                    // Only reactivate over the same game during its initial handoff.
                    if (foreground.is_null() || foreground as isize == current.previous) && current.game.is_some()
                        && focus_opaque_popup(app, current.id, true) {
                        crate::diagnostics::record_window_event("overlay-focus-recovered");
                        return false;
                    }
                    // If the main window took activation, both surfaces belong to us.
                    let main = is_main_window(app, foreground);
                    if main && super::input_available() && crate::app_controller::input_desktop_matches()
                        && unsafe { GetForegroundWindow() } == foreground && current_request() == Some(current.id) {
                        unsafe { SetForegroundWindow(popup); }
                        if unsafe { GetForegroundWindow() } == popup {
                            if let Some(view) = app.get_webview(PANEL_WINDOW) { let _ = view.set_focus(); }
                            crate::diagnostics::record_window_event("overlay-focus-recovered");
                            return false;
                        }
                    }
                    let opening = current.activation.is_some_and(|(at, input)| at.elapsed() < Duration::from_millis(800)
                        && last_user_input() == Some(input)) && unsafe { IsIconic(current.previous as HWND) } != 0;
                    // A first game window may be much smaller than its renderer for
                    // several frames. Keep the existing observation budget. Only
                    // the launch tracker can authorize focus over a new process.
                    let awaiting = current.game.is_none() && current.launch_serial.is_some()
                        && is_main_window(app, current.previous as HWND)
                        && popup_awaits_renderer(&current, current.previous, crate::launch_curtain::panel_launch());
                    // Do not tear down the popup between a renderer reactivation
                    // and the launch watcher's next verified focus request.
                    let settling = current.game.is_some() && foreground as isize == current.previous
                        && renderer_reactivated(&current, foreground as isize, crate::launch_curtain::panel_launch(),
                            last_user_input(), Instant::now())
                        && same_hosted_game(current, foreground);
                    if attempt < 12 && (foreground.is_null() || main || opening || awaiting || settling) { return true; }
                    // Steam may activate before Guide is released. Give that same
                    // press the remainder of the existing blur observation budget.
                    if attempt < 12 && visible_center(&current) && current.closing_guide.is_some_and(|press|
                        press.matches(current.id, hwnd) && guide_uninterrupted(press)) && passive_steam_home(foreground) {
                        return true;
                    }
                    // The handoff failed or another application is in front. Never
                    // dismiss a replacement panel or a popup which just regained focus.
                    let window = app.get_webview_window(PANEL_WINDOW);
                    if let Some(window) = window.filter(|w| w.hwnd().is_ok_and(|h| h.0 == popup)) {
                        if PRESENTATION.lock().unwrap().is_some_and(|p| same_blur_target(pending, p))
                            && unsafe { GetForegroundWindow() } == foreground && window.destroy().is_ok() {
                            crate::diagnostics::record_window_event("overlay-blur-dismissed");
                        }
                    }
                    false
                }).await;
                if !matches!(retry, Ok(true)) { break; }
            }
        });
    }

    struct GuideSpan {
        start: u64,
        last: u64,
        at: Instant,
    }

    // SDL and the WebView do not share controller IDs. Compare when the
    // buttons were sampled, not when a stalled UI finally calls the bridge.
    static GUIDE_SPANS: Mutex<std::collections::VecDeque<GuideSpan>> =
        Mutex::new(std::collections::VecDeque::new());

    fn remember_guide(new_press: bool) {
        let epoch = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let at = Instant::now();
        let mut spans = GUIDE_SPANS.lock().unwrap_or_else(|e| e.into_inner());
        if !new_press {
            if let Some(span) = spans.back_mut() {
                span.last = epoch;
                span.at = at;
                return;
            }
        }
        if spans.len() == 8 { spans.pop_front(); }
        spans.push_back(GuideSpan { start: epoch, last: epoch, at });
    }

    fn overlaps_guide(spans: &std::collections::VecDeque<GuideSpan>, window_ms: Option<[u64; 2]>) -> bool {
        let recent = || spans.back().is_some_and(|s| s.at.elapsed() <= Duration::from_millis(220));
        let Some([start, end]) = window_ms else { return recent(); };
        if start == 0 || start > end { return recent(); }
        // One frame at 30 Hz. Long holds use the last sample, including
        // volume chords and presses that never generated a UI event.
        const FRAME_MS: u64 = 34;
        spans.iter().rev().any(|s| {
            if s.start == 0 || s.last < s.start { return recent(); }
            s.start <= end.saturating_add(FRAME_MS) && start <= s.last.saturating_add(FRAME_MS)
        })
    }

    pub(super) fn sampled_guide(window_ms: Option<[u64; 2]>) -> bool {
        overlaps_guide(&GUIDE_SPANS.lock().unwrap_or_else(|e| e.into_inner()), window_ms)
    }

    #[cfg(test)]
    #[test]
    fn guide_matches_the_observed_press_even_when_the_ui_is_late() {
        let at = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
        let spans = std::collections::VecDeque::from([
            GuideSpan {start: 100, last: 160, at},
            GuideSpan {start: 440, last: 3200, at},
        ]);
        assert!(overlaps_guide(&spans, Some([108, 172])));
        assert!(overlaps_guide(&spans, Some([454, 1104])));
        assert!(overlaps_guide(&spans, Some([3176, 3220])));
        assert!(!overlaps_guide(&spans, Some([220, 290])));
        assert!(!overlaps_guide(&spans, Some([3260, 3300])));
        assert!(!overlaps_guide(&spans, Some([370, 340])));
        assert!(!overlaps_guide(&spans, None));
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

    // A held Home belongs to the panel that was opening, even if its IPC hasn't returned.
    static DASHBOARD_AFTER_PANEL: AtomicU32 = AtomicU32::new(0);

    fn request_dashboard(app: &AppHandle, panel: Presentation) {
        DASHBOARD_AFTER_PANEL.store(0, Ordering::Release);
        let _ = consume_ticket(panel.id);
        let _ = app.emit_to("main", "aster-dashboard", panel.detached.then_some(panel.id));
    }

    pub(super) fn finish_panel_open(app: &AppHandle, id: u32) {
        let current = *PRESENTATION.lock().unwrap();
        if let Some(panel) = current.filter(|p| p.id == id && !p.dashboard && p.phase == Phase::Visible) {
            if DASHBOARD_AFTER_PANEL.load(Ordering::Acquire) == id {
                request_dashboard(app, panel);
                return;
            }
        }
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

    fn supersedes_return(phase: Phase, detached: bool, dashboard: bool, login: bool) -> bool {
        phase == Phase::Returning && detached && !dashboard && !login
    }

    #[test]
    fn only_a_detached_control_center_handing_back_can_be_reopened() {
        assert!(supersedes_return(Phase::Returning, true, false, false));
        assert!(!supersedes_return(Phase::Waiting, true, false, false));
        assert!(!supersedes_return(Phase::Visible, true, false, false));
        assert!(!supersedes_return(Phase::Returning, false, false, false));
        assert!(!supersedes_return(Phase::Returning, true, true, false));
        assert!(!supersedes_return(Phase::Returning, true, false, true));
    }

    // One application can own several windows. A browser or a shared app host
    // must not be resumed on a different window merely because its PID matches.
    fn reclaim_app_window(
        original: isize,
        popup: isize,
        created: Option<u64>,
        mut observe: impl FnMut() -> Option<(u64, isize)>,
        focus: impl FnOnce(),
    ) -> bool {
        if original == 0 || original == popup { return false; }
        let Some(expected) = created else { return false };
        let Some((live, front)) = observe() else { return false };
        if live != expected { return false; }
        if front == original { return true; }
        if front != popup && front != 0 { return false; }
        focus();
        observe() == Some((expected, original))
    }

    #[test]
    fn app_return_rechecks_the_exact_window_after_focus() {
        for before in [0, 20] {
            for after in [Some((7, 10)), Some((7, 11)), Some((8, 10)), Some((7, 20)), Some((7, 0)), None] {
                let mut samples = [Some((7, before)), after].into_iter();
                let mut requested = false;
                let resumed = reclaim_app_window(10, 20, Some(7), || samples.next().unwrap(), || requested = true);
                assert!(requested);
                assert_eq!(resumed, after == Some((7, 10)));
            }
        }
    }

    #[test]
    fn app_return_never_redirects_another_window_or_an_unverified_process() {
        let no_focus = || -> () { panic!("unexpected focus request") };
        assert!(reclaim_app_window(10, 20, Some(7), || Some((7, 10)), no_focus));
        assert!(!reclaim_app_window(10, 20, None, || None, no_focus));
        for sample in [Some((7, 11)), Some((8, 20)), None] {
            assert!(!reclaim_app_window(10, 20, Some(7), || sample, no_focus));
        }
    }

    fn take_return(app: &AppHandle, p: Presentation) -> bool {
        let original = p.previous as HWND;
        let target = if p.game.is_none() {
            if p.previous_pid == 0 || p.previous_pid == std::process::id() { return false; }
            let observe = || {
                if !crate::app_controller::input_desktop_matches()
                    || !PRESENTATION.lock().unwrap().is_some_and(|item| item.id == p.id && item.phase == Phase::Returning)
                {
                    return None;
                }
                let created = crate::launch_curtain::live_process_creation(p.previous_pid)?;
                if unsafe { IsWindowVisible(original) == 0 || IsIconic(original) != 0 }
                    || window_pid(original) != p.previous_pid
                {
                    return None;
                }
                let front = unsafe { GetForegroundWindow() };
                if front as isize == p.surface && window_pid(front) != std::process::id() { return None; }
                Some((created, front as isize))
            };
            if !reclaim_app_window(p.previous, p.surface, p.previous_creation, observe, || {
                crate::launcher::focus_window(original);
            }) { return false; }
            original
        } else {
            if crate::launch_curtain::live_process_creation(p.previous_pid) != p.previous_creation { return false; }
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
            target
        };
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

    #[derive(Clone, Copy)]
    struct HomeOrigin {
        window: isize,
        game: Option<crate::audio_devices::GameProcess>,
        input: Option<u32>,
        pressed: Instant,
    }

    fn passive_steam_home(front: HWND) -> bool {
        crate::launch_curtain::steam_window(front)
            && ["Steam", "Steam Big Picture Mode"].iter().any(|name| crate::launcher::window_title(front).eq_ignore_ascii_case(name))
            && crate::steam_dialog_frame::framed() != Some(front)
            && crate::launch_curtain::passive_steam_window(front)
    }

    fn steam_return_matches(expected: Option<crate::audio_devices::GameProcess>,
        actual: Option<crate::audio_devices::GameProcess>, main: bool) -> bool {
        expected == actual && main == expected.is_none()
    }

    #[test]
    fn steam_home_never_substitutes_another_game_or_a_reused_process() {
        let game = crate::audio_devices::GameProcess { pid: 7, created: 100 };
        assert!(steam_return_matches(Some(game), Some(game), false));
        assert!(steam_return_matches(None, None, true));
        assert!(!steam_return_matches(None, None, false));
        assert!(!steam_return_matches(Some(game), None, true));
        assert!(!steam_return_matches(None, Some(game), false));
        assert!(!steam_return_matches(Some(game), Some(crate::audio_devices::GameProcess { pid: 7, created: 101 }), false));
        assert!(!steam_return_matches(Some(game), Some(crate::audio_devices::GameProcess { pid: 9, created: 100 }), false));
    }

    fn steam_origin_live(app: &AppHandle, origin: HomeOrigin) -> bool {
        let original = origin.window as HWND;
        if original.is_null() || unsafe { IsWindowVisible(original) == 0 || IsIconic(original) != 0 } { return false; }
        steam_return_matches(origin.game, origin.game.and_then(|_| crate::launcher::confirmed_foreground_game(app, original)),
            is_main_window(app, original))
    }

    fn steam_took_home(app: &AppHandle, origin: HomeOrigin, front: HWND) -> bool {
        let original = origin.window as HWND;
        if front.is_null() || front == original || original.is_null() || origin.input.is_none()
            || origin.pressed.elapsed() > Duration::from_millis(1500)
            || origin.input != last_user_input() || super::HOME_SHORTCUT.load(Ordering::Acquire) != 0 { return false; }
        passive_steam_home(front) && steam_origin_live(app, origin)
    }

    // Retarget only after activation, or if the original window itself
    // regained focus during preparation. Never accept a replacement process.
    fn apply_steam_origin(app: &AppHandle, pending: &mut Presentation) {
        let Some(origin) = pending.steam_origin.take() else { return };
        let source = pending.previous as HWND;
        if pending.login.is_some() || !passive_steam_home(source)
            || window_pid(source) != pending.previous_pid || pending.previous_creation.is_none()
            || crate::launch_curtain::live_process_creation(pending.previous_pid) != pending.previous_creation {
            return;
        }
        let original = origin.window as HWND;
        let owner = window_pid(original);
        let Some(birth) = crate::launch_curtain::live_process_creation(owner) else { return };
        if !steam_origin_live(app, origin) || window_pid(original) != owner { return; }
        pending.previous = origin.window;
        pending.previous_pid = owner;
        pending.previous_creation = Some(birth);
        pending.game = origin.game;
        pending.hosted_full = origin.game.is_some_and(|game| game.pid != owner)
            && crate::gaming_mode::hosted_shape(original) == Some(true);
        pending.original_aspect = origin.game.and_then(|_| monitor_aspect(original));
        crate::log::info("Home retained the original return window after Steam activation");
    }

    fn visible_center(p: &Presentation) -> bool {
        p.phase == Phase::Visible && !p.dashboard && !p.releasing_dashboard && p.login.is_none()
    }

    fn guide_uninterrupted(press: PanelPress) -> bool {
        press.uninterrupted(Instant::now(), raw_input_tick(), super::HOME_SHORTCUT.load(Ordering::Acquire))
    }

    // Keep a short Guide bound to its panel until the frontend finishes closing.
    // The usual game input filter can hide a real click near a pad report.
    fn close_from_guide(app: &AppHandle, press: PanelPress) {
        if !super::input_available() { return; }
        let front = unsafe { GetForegroundWindow() };
        let on_panel = front as isize == press.surface;
        let steam = !on_panel && !front.is_null() && crate::launch_curtain::steam_window(front);
        let uninterrupted = guide_uninterrupted(press);
        let may_recover = uninterrupted && (on_panel || (steam && passive_steam_home(front)))
            && unsafe { GetForegroundWindow() == front };
        {
            let mut state = PRESENTATION.lock().unwrap();
            let Some(p) = state.as_mut().filter(|p| visible_center(p) && press.matches(p.id, p.surface)
                && p.closing_guide == Some(press)) else { return };
            p.closing_guide = may_recover.then_some(press.released(front as isize));
        }
        if !front.is_null() && !on_panel && !steam && uninterrupted && unsafe { GetForegroundWindow() == front } {
            return show(app, false, false);
        }
        crate::diagnostics::record_window_event("overlay-request");
        if on_panel && unsafe { GetForegroundWindow() == front } {
            let _ = app.emit_to("main", "aster-guide", None::<u32>);
        } else {
            // A toggle would present a new panel over Steam. Even if Windows
            // refuses activation, dismiss only the panel that owned this press.
            let _ = app.emit_to("main", "aster-guide", serde_json::json!({ "closeTicket": press.ticket }));
        }
    }

    // Steam may activate on release, while the panel is fading out. Check
    // again immediately before the normal return and never force activation.
    fn recover_closing_panel(p: &Presentation, press: PanelPress) {
        let front = unsafe { GetForegroundWindow() };
        let panel = p.surface as HWND;
        if !visible_center(p) || !press.matches(p.id, p.surface) || !press.may_return(front as isize)
            || front as isize == p.previous
            || !super::input_available() || !crate::app_controller::input_desktop_matches()
            || !passive_steam_home(front) || window_pid(panel) != std::process::id()
            || unsafe { IsWindowVisible(panel) == 0 || IsIconic(panel) != 0 }
            || !guide_uninterrupted(press)
            || unsafe { GetForegroundWindow() != front } { return; }
        unsafe { SetForegroundWindow(panel); }
        let restored = unsafe { GetForegroundWindow() == panel };
        crate::log::info(&format!("Home Steam activation before panel return: restored={restored}"));
    }

    // Steam also receives the physical button. A passive Steam window may activate
    // between button down and button up, or just after the panel becomes visible.
    fn show_pad_home(app: &AppHandle, dashboard: bool, origin: Option<HomeOrigin>) {
        let Some(origin) = origin.filter(|_| !presented() && super::input_available()) else {
            return show(app, dashboard, false);
        };
        let front = unsafe { GetForegroundWindow() };
        let conflict = steam_took_home(app, origin, front);
        if conflict && unsafe { GetForegroundWindow() == front } {
            crate::launch_curtain::panel_requested();
            let original = origin.window as HWND;
            let restored = unsafe { SetForegroundWindow(original) != 0 || GetForegroundWindow() == original }
                || (is_main_window(app, original) && focus_from_guide_gesture(original, front));
            crate::log::info(&format!("Home Steam activation before panel: restored={restored}"));
        }
        show(app, dashboard, false);
        super::steam_home::check(app, origin.game, conflict);

        // Windows may refuse to activate the game before Aster owns the
        // foreground. Keep Steam as the activation source for the focus checks,
        // but never make it Back's destination just because Home raised it.
        let interrupted = conflict && unsafe { GetForegroundWindow() == front }
            && steam_took_home(app, origin, front);
        let ticket = {
            let mut state = PRESENTATION.lock().unwrap();
            if let Some(p) = state.as_mut().filter(|p| interrupted && p.phase == Phase::Waiting
                && p.asked >= origin.pressed && p.previous == front as isize && p.login.is_none()
                && p.previous_creation.is_some() && p.game.is_none()) {
                p.steam_origin = Some(origin);
            }
            state.filter(|p| p.previous == origin.window || p.steam_origin.is_some()).map(|p| p.id)
        };
        if ticket.is_none() && !(dashboard && is_main_window(app, origin.window as HWND)) { return; }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            for _ in 0..6 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let front = unsafe { GetForegroundWindow() } as isize;
                if front == 0 || front == origin.window || window_pid(front as HWND) == std::process::id() { continue; }
                let pending = *PRESENTATION.lock().unwrap();
                if pending.is_some_and(|p| Some(p.id) == ticket && p.phase == Phase::Waiting) { continue; }
                let _ = super::on_main(app, move |app| {
                    let active = front as HWND;
                    if unsafe { GetForegroundWindow() != active } || !steam_took_home(app, origin, active) { return; }
                    let current = *PRESENTATION.lock().unwrap();
                    let target = match (current, ticket) {
                        (Some(p), Some(id)) if p.id == id && p.phase == Phase::Visible && !p.releasing_dashboard => p.surface,
                        (None, None) if dashboard => origin.window,
                        _ => return,
                    } as HWND;
                    if target.is_null() || window_pid(target) != std::process::id()
                        || unsafe { GetForegroundWindow() != active || IsWindowVisible(target) == 0 || IsIconic(target) != 0 } { return; }
                    let restored = unsafe { SetForegroundWindow(target) != 0 || GetForegroundWindow() == target }
                        || focus_from_guide_gesture(target, active);
                    crate::log::info(&format!("Home Steam activation after panel: restored={restored}"));
                    super::steam_home::check(app, origin.game, true);
                }).await;
                break;
            }
        });
    }

    fn show(app: &AppHandle, dashboard: bool, from_windows_key: bool) {
        show_for(app, dashboard, from_windows_key, None);
    }

    fn show_for(app: &AppHandle, dashboard: bool, from_windows_key: bool, returning: Option<Presentation>) {
        if !super::input_available() { return; }
        let asked = Instant::now();
        crate::launch_curtain::panel_requested();
        let event = if dashboard { "aster-dashboard" } else { "aster-guide" };
        crate::diagnostics::record_window_event(if dashboard { "dashboard-request" } else { "overlay-request" });
        let Some(window) = app.get_window("main") else { return };
        let Ok(hwnd) = window.hwnd() else { return };
        let presentation = *PRESENTATION.lock().unwrap();
        let mut phase = presentation.map(|item| item.phase);
        let mut returning = returning;
        if let Some(p) = presentation.filter(|p| matches!(p.phase, Phase::Waiting | Phase::Returning)) {
            if dashboard && p.phase == Phase::Waiting && !p.dashboard {
                DASHBOARD_AFTER_PANEL.store(p.id, Ordering::Release);
                return;
            }
            // Home during a display switch recalls the existing dashboard.
            // Its outstanding Back command must not send it away a second time.
            if p.surface == hwnd.0 as isize && dashboard_switch_pending(p.id)
                && crate::app_controller::input_desktop_matches() && unsafe { GetForegroundWindow().is_null() } {
                crate::launcher::focus_window(hwnd.0);
                if unsafe { GetForegroundWindow() } == hwnd.0 {
                    let mut state = PRESENTATION.lock().unwrap();
                    let Some(current) = state.as_mut().filter(|item| item.id == p.id && item.phase == Phase::Returning)
                        else { return; };
                    current.phase = Phase::Visible;
                    current.dashboard_recalled = true;
                    drop(state);
                    repair_dashboard_order(p.id);
                    if !dashboard { let _ = app.emit_to("main", event, None::<u32>); }
                    return;
                }
            }
            let game_panel = !dashboard && !p.dashboard && p.login.is_none() && p.game.is_some();
            // Home and the window manager may interrupt a detached Control Center return.
            if supersedes_return(p.phase, p.detached, p.dashboard, p.login.is_some()) && take_return(app, p) {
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
        let login = login_surface(foreground);
        // Preserve the live popup and its ticket through the launch handoff.
        // The dashboard mounts in main, but promotion waits for confirmed focus.
        if dashboard && login.is_none() {
            if let Some(p) = presentation.filter(|p| popup_awaits_renderer(p, hwnd.0 as isize,
                crate::launch_curtain::panel_launch())) {
                request_dashboard(app, p);
                return;
            }
        }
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
                release_main_topmost(&window, None);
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
        } else if presentation.is_none() && login.is_none() && foreground != hwnd.0
            && crate::launch_curtain::steam_progress_behind_cover(hwnd.0, foreground)
            && crate::app_controller::input_desktop_matches() && unsafe { GetForegroundWindow() == foreground } {
            // Record the launch screen, not Steam's disappearing progress window,
            // as Back's destination. Only trust the actual foreground sampled below.
            if unsafe { SetForegroundWindow(hwnd.0) } == 0
                && crate::launch_curtain::steam_progress_behind_cover(hwnd.0, foreground) {
                focus_from_guide_gesture(hwnd.0, foreground);
            }
        }
        // The Control Center is always its own window over whatever is in front, Aster included
        // (Andrea, 9 Dec, request 103): Aster's page is never brought forward under it. Only the window
        // manager (dashboard) still opens inside Aster's window.
        let foreground = unsafe { GetForegroundWindow() };
        if let Some(p) = presentation.filter(|p| dashboard && phase == Some(Phase::Visible) && !p.dashboard) {
            request_dashboard(app, p);
            return;
        }
        if phase == Some(Phase::Visible) || (dashboard && foreground == hwnd.0 && login.is_none()
            && !crate::launch_curtain::covering_main() && !crate::launch_curtain::preparing_cover()) {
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
        if own && login.is_none() && panel == Some(foreground) {
            // A popup with no presentation is orphaned. A long press must still reach the manager.
            if dashboard {
                if let Some(popup) = app.get_webview_window(PANEL_WINDOW) { let _ = popup.destroy(); }
                crate::launcher::to_front(app);
                let _ = app.emit_to("main", event, None::<u32>);
                return;
            }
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
            steam_origin: None,
            closing_guide: None,
            retry_focus: from_windows_key || (!dashboard && login.is_none() && !own), was_minimized, cloaked,
            detached: false, surface: hwnd.0 as isize, previous_creation, game, activation: None,
            launch_input: (foreground == hwnd.0).then(last_user_input).flatten(),
            launch_serial: crate::launch_curtain::panel_launch(),
            hosted_full: prior.is_some() || game.is_some_and(|g| g.pid != previous_pid)
                && crate::gaming_mode::hosted_shape(foreground) == Some(true),
            original_aspect: prior.and_then(|r| r.original_aspect).or_else(|| game.and_then(|_| monitor_aspect(foreground))),
            selected_original: false, releasing_dashboard: false, dashboard_recalled: false,
            phase: Phase::Waiting };
        *PRESENTATION.lock().unwrap() = Some(pending);
        crate::home_timing::mark(if dashboard { "open-requested-dashboard" } else { "open-requested-panel" });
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

    fn panel_layout_changed(
        previous: Option<(u32, u32, u32)>,
        size: tauri::PhysicalSize<u32>,
        dpi: u32,
        view_size: Option<tauri::PhysicalSize<u32>>,
    ) -> bool {
        previous != Some((size.width, size.height, dpi)) || view_size != Some(size)
    }

    #[test]
    fn panel_layout_reapplies_zoom_when_size_changes_at_same_dpi() {
        let fhd = tauri::PhysicalSize::new(1920, 1080);
        let uhd = tauri::PhysicalSize::new(3840, 2160);
        // Initial frame always applies bounds and zoom.
        assert!(panel_layout_changed(None, uhd, 168, Some(uhd)));
        // Stable size and DPI skip redundant updates when WebView2 already matches.
        assert!(!panel_layout_changed(Some((3840, 2160, 168)), uhd, 168, Some(uhd)));
        // A resolution change at unchanged DPI must still update zoom even if WM_SIZE resized the view.
        assert!(panel_layout_changed(Some((1920, 1080, 96)), uhd, 96, Some(uhd)));
        // A DPI change or out-of-sync WebView2 size also forces an update.
        assert!(panel_layout_changed(Some((3840, 2160, 144)), uhd, 168, Some(uhd)));
        assert!(panel_layout_changed(Some((3840, 2160, 168)), uhd, 168, Some(fhd)));
    }

    // The exclusive game can return the monitor *after* the panel has taken focus.
    // Reconcile physical pixels without activating, moving up the stack, or changing
    // the logical layout of a panel that already fits. Never reuse an old ticket.
    pub(super) fn panel_layout(app: &AppHandle, id: u32, previous_layout: Option<(u32, u32, u32)>) -> Option<(u32, u32, bool, u32)> {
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
        if panel_layout_changed(previous_layout, size, dpi, view.size().ok()) {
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
                // Item 52: the panel animates like the rest of Aster, whatever Windows says (motion.rs).
                crate::motion::follow(window.as_ref());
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

    /// Andrea, 23 Dec: «con il Control Center aperto il gioco continua a ricevere il controller». Every
    /// opening says whether Aster's window really is the one in front with the keyboard, and what was in
    /// front before. A game that still moves under the panel after «foreground=true» reads the pad from
    /// behind, which no window can prevent; after «foreground=false» it simply kept the front.
    fn log_panel_open(dashboard: bool, place: &str, surface: HWND, p: &Presentation) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GUITHREADINFO};
        let front = unsafe { GetForegroundWindow() };
        let obtained = !surface.is_null() && front == surface;
        let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let queue = obtained && unsafe { GetGUIThreadInfo(0, &mut info) } != 0;
        let before = if p.previous_pid == std::process::id() { "Aster" } else if p.game.is_some() { "game" } else { "program" };
        let line = format!("{} open: where={place} foreground={obtained} active={} keyboard={} before={before} class={} in_front_now={}",
            if dashboard { "Window manager" } else { "Control Center" },
            queue && info.hwndActive == surface, queue && !info.hwndFocus.is_null(),
            focus_window_class(p.previous as HWND), if obtained { String::from("Aster") } else { focus_window_class(front) });
        if obtained { crate::log::info(&line); } else { crate::log::warn(&line); }
        obtained
    }

    /// The panel shown inside Aster's window over a game, and the game in front again by its own doing: it
    /// would read the pad under a panel that answers the same buttons. Aster asks for the front again, the
    /// way the window manager does. The separate window needs none of this: it closes when it loses the front.
    fn reclaim_main_panel(app: &AppHandle, id: u32, attempt: u8) {
        let Some(p) = PRESENTATION.lock().unwrap().filter(|p| p.id == id && p.phase == Phase::Visible && !p.detached
            && !p.dashboard && p.login.is_none() && !p.releasing_dashboard) else { return; };
        let main = p.surface as HWND;
        let front = unsafe { GetForegroundWindow() };
        if front.is_null() || front == main || window_pid(front) != p.previous_pid || !is_main_window(app, main)
            || !super::input_available() || !crate::app_controller::input_desktop_matches() { return; }
        let taken = crate::launcher::focus_window_firmly(main) && unsafe { GetForegroundWindow() } == main;
        if taken {
            if let Some(view) = app.get_webview("main") { let _ = view.set_focus(); }
            crate::log::info(&format!("Control Center: the game had taken the front back under the panel; Aster has it again (attempt {attempt})"));
        } else {
            crate::log::warn(&format!("Control Center: the game has the front under the panel and Windows refused to give it back (attempt {attempt}, in front: {})",
                focus_window_class(unsafe { GetForegroundWindow() })));
        }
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

    fn preview_ticket(p: Presentation, handle: isize, pid: u32, created: u64) -> Option<(u32, isize)> {
        (p.dashboard && p.phase == Phase::Visible && !p.detached && !p.releasing_dashboard
            && p.login.is_none() && p.launch_serial.is_none() && p.surface != 0
            && p.previous == handle && p.previous_pid == pid && p.previous_creation == Some(created)
            && p.game.is_some_and(|g| (g.pid, g.created) == (pid, created)))
            .then_some((p.id, p.surface))
    }

    pub(crate) fn desktop_return_preview(handle: isize, pid: u32, created: u64) -> Option<(u32, isize)> {
        let p = (*PRESENTATION.lock().unwrap())?;
        let ticket = preview_ticket(p, handle, pid, created)?;
        (!crate::gaming_mode::active() && !crate::launch_curtain::has_projection(handle as _)
            && !crate::launch_curtain::projected_before(handle as _, pid, created)).then_some(ticket)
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
            log_panel_open(pending.dashboard, if change.detached { "separate window" } else { "Aster's window" }, target, &pending);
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
            if let Some(window) = app.get_window("main") { release_main_topmost(&window, None); }
            crate::window_previews::clear();
            abort_wait(app, pending);
        }
        Some(false)
    }

    thread_local! {
        static PANEL_BLACK: std::cell::RefCell<Option<(u32, crate::launch_curtain::PanelBlack)>> =
            const { std::cell::RefCell::new(None) };
    }

    // Steam's automatic status window can still own the foreground while
    // Home opens. Only rebind the same pending popup, before it becomes visible.
    fn bind_launch_origin(p: &mut Presentation, front: isize, serial: u64, main: isize, birth: u64, input: u32) -> bool {
        if p.phase != Phase::Waiting || p.dashboard || p.login.is_some() || p.game.is_some()
            || p.previous != front || p.launch_serial != Some(serial) || p.launch_input.is_some()
            || p.steam_origin.is_some() || main == 0 || main == front || p.surface != main { return false; }
        p.previous = main;
        p.previous_pid = std::process::id();
        p.previous_creation = Some(birth);
        p.launch_input = Some(input);
        true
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
        crate::home_timing::mark("panel-shown");
        let main = request.surface as HWND;
        let progress = request.launch_serial.filter(|&serial| request.launch_input.is_none()
            && request.game.is_none() && request.steam_origin.is_none() && request.previous == previous as isize
            && request.previous_creation.is_some() && window_pid(previous) == request.previous_pid
            && crate::launch_curtain::live_process_creation(request.previous_pid) == request.previous_creation
            && is_main_window(app, main) && crate::app_controller::input_desktop_matches()
            && crate::launch_curtain::steam_progress_for_panel(main, previous, Some(serial)));
        if unsafe { GetForegroundWindow() } != previous || !detached_requested(app, id)
            || !same_hosted_game(request, previous) || unsafe { GetForegroundWindow() } != previous {
            let _ = popup.destroy();
            return detached_refused("foreground changed");
        }
        let activation = last_user_input().map(|input| (Instant::now(), input));
        let focused = unsafe { SetForegroundWindow(hwnd.0) != 0 || GetForegroundWindow() == hwnd.0 };
        if !focused && !retry_panel_focus(hwnd.0, previous, request, activation.map(|(_, input)| input)) {
            *deferred = yield_game_frame(app, hwnd.0, request, true, activation.map(|(_, input)| input));
            if deferred.is_some() { return false; }
            log_panel_open(false, "separate window", hwnd.0, &request);
            let _ = popup.destroy();
            return detached_refused("focus refused by Windows");
        }
        let Some(mut pending) = take_waiting(id) else { let _ = popup.destroy(); return detached_refused("request ended"); };
        if pending.previous == previous as isize { apply_steam_origin(app, &mut pending); }
        else { pending.previous = previous as isize; pending.steam_origin = None; }
        if let Some(serial) = progress.filter(|&s| crate::launch_curtain::panel_launch() == Some(s)
            && unsafe { GetForegroundWindow() } == hwnd.0 && is_main_window(app, main)) {
            if let (Some(birth), Some(input)) = (crate::launch_curtain::live_process_creation(std::process::id()), last_user_input()) {
                if bind_launch_origin(&mut pending, previous as isize, serial, main as isize, birth, input) {
                    crate::log::info("Control Center waiting for renderer after Steam progress");
                }
            }
        }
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
        freeze_under_panel(app, &pending);
        crate::home_timing::mark("panel-focused");
        crate::log::info("Control Center shown in separate window");
        log_panel_open(false, "separate window", hwnd.0, &pending);
        true
    }

    fn waiting_game_window(main: isize, front: isize, previous: isize, expected_pid: u32,
        actual_pid: u32, expected_birth: Option<u64>, actual_birth: Option<u64>) -> bool {
        (front == 0 || front == main) && previous != 0 && previous != main && expected_pid != 0
            && expected_pid == actual_pid && expected_birth.is_some() && expected_birth == actual_birth
    }

    #[test]
    fn waiting_panel_keeps_back_target_across_activation_but_never_another_app() {
        for front in [0, 100] {
            assert!(waiting_game_window(100, front, 200, 21, 21, Some(10), Some(10)));
            assert!(!waiting_game_window(100, front, 200, 21, 22, Some(10), Some(10)));
            assert!(!waiting_game_window(100, front, 200, 21, 21, Some(10), Some(11)));
            assert!(!waiting_game_window(100, front, 200, 21, 21, None, None));
        }
        assert!(!waiting_game_window(100, 300, 200, 21, 21, Some(10), Some(10)));
    }

    // The main WebView may finish mounting after the launch window yielded
    // to the game. Keep Back bound to the game, never to Aster itself or a
    // different process which happened to take focus during that interval.
    fn waiting_source(app: &AppHandle, pending: &mut Presentation, main: HWND, front: HWND) -> Option<HWND> {
        if pending.steam_origin.is_some_and(|origin| origin.window == front as isize) {
            apply_steam_origin(app, pending);
        } else if pending.previous != front as isize {
            pending.steam_origin = None;
        }
        let previous = pending.previous as HWND;
        if pending.login.is_some() {
            return (front == previous && window_pid(front) == pending.previous_pid
                && login_surface(front) == pending.login).then_some(front);
        }
        let pid = window_pid(front);
        if super::guide_gesture::same_presentation_owner(pending.previous_pid, pid) {
            if !same_hosted_game(*pending, front) { return None; }
            if let Some(game) = pending.game.filter(|g| g.pid == pid) {
                if crate::launch_curtain::live_process_creation(pid) != Some(game.created)
                    || (front != previous && crate::launcher::confirmed_foreground_game(app, front) != Some(game)) {
                    return None;
                }
            }
            return Some(front);
        }
        if !crate::app_controller::input_desktop_matches() { return None; }
        // Windows reports NULL briefly between activations. If the main window
        // already came forward, use the same validated target for Back too.
        if front.is_null() || front == main {
            let game = pending.game?;
            return (waiting_game_window(main as isize, front as isize, pending.previous, pending.previous_pid,
                window_pid(previous), pending.previous_creation, crate::launch_curtain::live_process_creation(pending.previous_pid))
                && crate::launch_curtain::live_process_creation(game.pid) == Some(game.created)
                && same_hosted_game(*pending, previous)).then_some(previous);
        }
        let serial = pending.launch_serial?;
        if previous != main || pending.launch_input.is_none() || pending.launch_input != last_user_input() { return None; }
        let game = crate::launcher::confirmed_foreground_game(app, front)?;
        let id = crate::launcher::window_game_id(game.pid)?;
        if game.pid != pid || !crate::launch_curtain::panel_launch_matches(serial, &id)
            || unsafe { GetForegroundWindow() } != front { return None; }
        pending.previous = front as isize;
        pending.previous_pid = game.pid;
        pending.previous_creation = Some(game.created);
        pending.original_aspect = monitor_aspect(front);
        pending.game = Some(game);
        pending.retry_focus = true;
        Some(front)
    }

    fn previous_popup(ticket: u32, old: isize, main: isize, thread: u32,
        active: Option<(u32, isize)>, popup: Option<(isize, u32)>) -> bool {
        old != 0 && old != main && thread != 0
            && active == Some((ticket, main)) && popup == Some((old, thread))
    }

    #[test]
    fn only_a_committed_dashboard_retires_its_previous_popup() {
        let close = |active, popup| previous_popup(4, 20, 10, 70, active, popup);
        assert!(close(Some((4, 10)), Some((20, 70))));
        assert!(!close(None, Some((20, 70))));
        assert!(!close(Some((4, 20)), Some((20, 70))));
        assert!(!close(Some((5, 10)), Some((20, 70))));
        assert!(!close(Some((4, 10)), None));
        assert!(!close(Some((4, 10)), Some((30, 70))));
        assert!(!close(Some((4, 10)), Some((20, 71))));
        assert!(!close(Some((4, 10)), Some((10, 70))));
        assert!(!previous_popup(4, 10, 10, 70, Some((4, 10)), Some((10, 70))));
    }

    pub(super) fn present(app: &AppHandle, id: u32, detached: bool, deferred: &mut Option<HostedSwitch>) -> bool {
        crate::steam_update_client::yield_foreground();
        if detached { return present_detached(app, id, deferred); }
        let Some(window) = app.get_window("main") else { return false };
        let Ok(hwnd) = window.hwnd() else { return false };
        // The dashboard mounts in main. Transfer ownership only after that commit, retaining
        // the original game for Back. Closing the popup first would restore the game and
        // route another pad sample to it, or leave the dashboard behind a cloaked window.
        let current = *PRESENTATION.lock().unwrap();
        if let Some(p) = current.filter(|p| p.id == id && p.phase == Phase::Visible && p.detached) {
            let foreground = unsafe { GetForegroundWindow() };
            let Some(popup) = app.get_webview_window(PANEL_WINDOW) else { return false };
            let identity = || {
                let handle = popup.hwnd().ok()?.0;
                let mut pid = 0;
                let thread = unsafe { GetWindowThreadProcessId(handle, &mut pid) };
                (pid == std::process::id() && thread != 0).then_some((handle as isize, thread))
            };
            let Some((old, thread)) = identity() else { return false };
            if old != p.surface || old == hwnd.0 as isize { return false; }
            if !super::input_available() || foreground as isize != p.surface && foreground != hwnd.0 { return false; }
            if window.set_always_on_top(true).is_err() { return false; }
            if p.cloaked && !cloak(hwnd.0, false) {
                release_main_topmost(&window, None);
                return false;
            }
            unsafe { ShowWindow(hwnd.0, SW_SHOWNOACTIVATE); SetForegroundWindow(hwnd.0); }
            if unsafe { GetForegroundWindow() } != hwnd.0 {
                release_main_topmost(&window, None);
                if p.cloaked { cloak(hwnd.0, true); }
                return false;
            }
            {
                let mut state = PRESENTATION.lock().unwrap();
                let Some(panel) = state.as_mut().filter(|item| item.id == id && item.detached
                    && item.phase == Phase::Visible && item.surface == p.surface) else { return false; };
                panel.dashboard = true;
                panel.detached = false;
                panel.surface = hwnd.0 as isize;
                panel.activation = last_user_input().map(|input| (Instant::now(), input));
                let promoted = *panel;
                drop(state);
                finish_exclusive_activation(app.clone(), promoted);
            }
            // WebView2's window.close() only closes Wry's child container.
            // Retire the captured top-level window once main owns the ticket.
            // Destroyed events must see the committed dashboard and no held lock.
            let active = PRESENTATION.lock().unwrap().filter(|item| item.phase == Phase::Visible
                && item.dashboard && !item.detached && !item.releasing_dashboard)
                .map(|item| (item.id, item.surface));
            if previous_popup(id, old, hwnd.0 as isize, thread, active, identity()) && popup.destroy().is_err() {
                crate::log::warn("Control Center: could not retire the previous popup");
            }
            release_opening_frame(id);
            if let Some(view) = app.get_webview("main") { let _ = view.set_focus(); }
            crate::native_cursor::hide_on_entry(hwnd.0);
            return true;
        }
        // Keep Waiting visible to the SDL loop until the native focus change completes.
        // Taking the request here briefly routed the pad back to the game during opening.
        let Some(mut pending) = PRESENTATION.lock().unwrap()
            .filter(|item| item.id == id && item.phase == Phase::Waiting) else { return false };
        if !super::input_available() { abort_wait(app, pending); return false; }
        if let Some(window) = app.get_webview_window(PANEL_WINDOW) { let _ = window.destroy(); }
        let front = unsafe { GetForegroundWindow() };
        let Some(foreground) = waiting_source(app, &mut pending, hwnd.0, front) else {
            crate::log::info(&format!("Home waiting: source changed id={id} previous_pid={} front_pid={} class={}",
                pending.previous_pid, window_pid(front), focus_window_class(front)));
            abort_wait(app, pending);
            return false;
        };
        // Home is already visible and active. Neither the z-order nor the
        // exclusive-game watchdog needs to change to show its own overlay.
        if !pending.dashboard && pending.login.is_none() && !pending.was_minimized
            && foreground == hwnd.0 && pending.previous == hwnd.0 as isize && unsafe { IsWindowVisible(hwnd.0) != 0 } {
            pending.phase = Phase::Visible;
            *PRESENTATION.lock().unwrap() = Some(pending);
            crate::native_cursor::hide_on_entry(hwnd.0);
            crate::log::info(&format!("Control Center shown inside Aster's window present_ms={} already_active=true",
                pending.asked.elapsed().as_millis()));
            log_panel_open(false, "Aster's window", hwnd.0, &pending);
            return true;
        }
        // A game may replace its splash window while the interface opens.
        pending.previous = foreground as isize;
        let original = pending;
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
            release_main_topmost(&window, None);
            abort_wait(app, pending);
            return false;
        }
        if let Some(login) = pending.login {
            if !login.suspend(app, foreground) {
                release_main_topmost(&window, None);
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
        let current = unsafe { GetForegroundWindow() };
        if pending.game.is_some() && !current.is_null() && current != foreground && current != hwnd.0 {
            crate::log::info(&format!("Home activating: source changed id={id} previous_pid={} front_pid={} class={}",
                pending.previous_pid, window_pid(current), focus_window_class(current)));
            release_main_topmost(&window, None);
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
        let front = unsafe { GetForegroundWindow() };
        let focused = front == hwnd.0 || ((pending.game.is_none() || front.is_null() || front == foreground)
            && unsafe { SetForegroundWindow(hwnd.0) != 0 });
        if !focused && !retry_panel_focus(hwnd.0, foreground, original, input) {
            *deferred = yield_game_frame(app, hwnd.0, original, false, input);
            if deferred.is_some() { return false; }
            release_main_topmost(&window, None);
            if pending.was_minimized { unsafe { ShowWindow(hwnd.0, SW_SHOWMINNOACTIVE) }; }
            if let Some(login) = pending.login { login.resume(app, foreground, true); }
            crate::window_previews::clear();
            take_waiting(pending.id);
            crate::log::warn("Home presentation could not acquire foreground focus");
            log_panel_open(pending.dashboard, "Aster's window", hwnd.0, &pending);
            return false;
        }
        apply_steam_origin(app, &mut pending);
        pending.phase = Phase::Visible;
        *PRESENTATION.lock().unwrap() = Some(pending);
        crate::native_cursor::hide_on_entry(hwnd.0);
        if pending.login.is_none() { finish_exclusive_activation(app.clone(), pending); }
        if !pending.dashboard && pending.login.is_none() {
            crate::log::info(&format!("Control Center shown inside Aster's window present_ms={}", pending.asked.elapsed().as_millis()));
        }
        if pending.login.is_none() {
            log_panel_open(pending.dashboard, "Aster's window", hwnd.0, &pending);
            freeze_under_panel(app, &pending);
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

    pub(super) fn latest_panel_released(ticket: u32) -> bool {
        NEXT_ID.load(Ordering::Acquire) == ticket && current_request().is_none()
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

    // Lowering the main window can synchronously switch the display mode.
    // Preserve evidence that the game was in front immediately before it.
    // A null foreground alone never establishes a successful return.
    fn desktop_return_input(original: isize, front: isize, confirmed: Option<u32>, now: Option<u32>) -> Option<u32> {
        if original == 0 { return None; }
        if front == original { return now; }
        if front == 0 && confirmed == now { return confirmed; }
        None
    }

    #[test]
    fn null_after_a_confirmed_return_requires_unchanged_input() {
        let tick = Some(52);
        assert_eq!(desktop_return_input(11, 0, tick, tick), tick);
        assert_eq!(desktop_return_input(11, 11, None, tick), tick);
        assert_eq!(desktop_return_input(11, 0, None, tick), None);
        assert_eq!(desktop_return_input(11, 0, tick, Some(53)), None);
        assert_eq!(desktop_return_input(11, 0, tick, None), None);
        assert_eq!(desktop_return_input(11, 12, tick, tick), None);
        assert_eq!(desktop_return_input(0, 0, tick, tick), None);
    }

    // A restore can be queued before the game actually leaves its minimized
    // state. Observe the same renderer twice without issuing another command.
    async fn observed_game_return(previous: isize, pid: u32, created: u64, current: impl Fn() -> bool) -> bool {
        let mut seen = false;
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let target = previous as HWND;
            if !current() || crate::gaming_mode::active() || !crate::app_controller::input_desktop_matches()
                || window_pid(target) != pid || crate::launch_curtain::live_process_creation(pid) != Some(created) {
                return false;
            }
            let front = unsafe { GetForegroundWindow() };
            if !front.is_null() && front != target { return false; }
            let ready = front == target && unsafe {
                IsWindowVisible(target) != 0 && IsIconic(target) == 0 && GetForegroundWindow() == target
            };
            if seen && ready { return current(); }
            seen = ready;
        }
        false
    }

    // Some renderers minimize a second time *after* a successful return, while
    // switching video mode. Desktop Mode has no continuous game focus keeper.
    // Follow this handoff only. Never reactivate over a desktop, taskbar or app.
    fn watch_desktop_return(p: Presentation, confirmed: Option<u32>) {
        let Some(game) = p.game else { return; };
        if game.pid != p.previous_pid || p.previous_creation != Some(game.created)
            || crate::gaming_mode::active() { return; }
        let front = unsafe { GetForegroundWindow() } as isize;
        let Some(input) = desktop_return_input(p.previous, front, confirmed, last_user_input()) else { return; };
        tauri::async_runtime::spawn(async move {
            let mut empty = 0;
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let current = || NEXT_ID.load(Ordering::Acquire) == p.id && current_request().is_none()
                    && last_user_input() == Some(input) && super::input_available()
                    && !crate::launch_curtain::covering_main() && !crate::launch_curtain::preparing_cover();
                if !current() { return; }
                let front = unsafe { GetForegroundWindow() };
                if front as isize == p.previous { empty = 0; continue; }
                if !front.is_null() { return; }
                empty += 1;
                if empty < 6 { continue; }
                let original = p.previous as HWND;
                if window_pid(original) != game.pid || crate::launch_curtain::live_process_creation(game.pid) != Some(game.created)
                    || !crate::app_controller::input_desktop_matches() || !current()
                    || unsafe { IsWindowVisible(original) == 0 || !GetForegroundWindow().is_null() } {
                    return;
                }
                // IsIconic can lag the display change. A visible renderer still
                // switching modes needs time, not another activation request.
                if unsafe { IsIconic(original) == 0 } { continue; }
                let accepted = crate::launcher::focus_window(original);
                crate::log::info(&format!("Panel return: renderer minimized after display switch, restore requested={accepted}"));
                if !accepted {
                    crate::diagnostics::record_window_event("overlay-return-retry");
                } else if observed_game_return(p.previous, game.pid, game.created, current).await {
                    crate::diagnostics::record_window_event("overlay-return-recovered");
                }
                return;
            }
        });
    }

    pub fn restore(app: &AppHandle, restore_foreground: bool, retry: bool) -> bool {
        let state = *PRESENTATION.lock().unwrap();
        if let Some(p) = state { release_opening_frame(p.id); }
        let mut confirmed = None;
        crate::home_timing::mark("close-requested");
        let restored = restore_panel(app, state, restore_foreground, retry, &mut confirmed);
        crate::home_timing::mark(if unsafe { GetForegroundWindow() } as isize == state.map_or(0, |p| p.previous)
            { "close-input-returned" } else { "close-done-elsewhere" });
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
        if let Some(request) = state.filter(|p| restored && (restore_foreground || p.selected_original)
            && p.phase != Phase::Waiting && p.login.is_none()) {
            watch_desktop_return(request, confirmed);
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

    fn restore_panel(app: &AppHandle, state: Option<Presentation>, restore_foreground: bool, retry: bool,
        confirmed: &mut Option<u32>) -> bool {
        let Some(mut request) = state else { thaw_under_panel(std::ptr::null_mut()); return true };
        if let Some(press) = request.closing_guide.take().filter(|_| restore_foreground) {
            recover_closing_panel(&request, press);
        }
        // B is up by now (the caller waited for it), so the game gets nothing of the press that closed the panel.
        thaw_under_panel(request.previous as HWND);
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
            // During a launch the finestra d'avvio goes on top, right under the popup, before the popup goes.
            if crate::launch_curtain::covering_main() {
                if let Some(main) = app.get_window("main") {
                    let popup = app.get_webview_window(PANEL_WINDOW).and_then(|popup| popup.hwnd().ok()).map(|popup| popup.0);
                    release_main_topmost(&main, popup);
                }
            }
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
            release_main_topmost(&window, None);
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
            release_main_topmost(&window, None);
            *PRESENTATION.lock().unwrap() = None;
            return true;
        }
        let previous = if hosted_target(request) {
            if same_hosted_game(request, original) { original } else { std::ptr::null_mut() }
        } else if unsafe { IsWindow(original) != 0 && IsWindowVisible(original) != 0 } && window_pid(original) == request.previous_pid { original } else {
            crate::launcher::main_windows(&[request.previous_pid]).into_iter().next().unwrap_or(std::ptr::null_mut())
        };
        let current_birth = crate::launch_curtain::live_process_creation(request.previous_pid);
        let valid_target = previous != hwnd.0 && unsafe { IsWindow(previous) } != 0
            && window_pid(previous) == request.previous_pid
            && return_identity(request.previous_creation, current_birth, previous == original);
        if !valid_target {
            // Waiting only makes sense for another program's window that may still appear: when what was
            // in front was Aster itself, there is nothing to wait for (it held the close for ~1.5 s).
            if retry && request.previous_pid != std::process::id()
                && wait_for_replacement(request.previous_creation, current_birth,
                    unsafe { IsWindow(original) != 0 } && window_pid(original) == request.previous_pid) { return false; }
            // The game may have closed while its panel was open.
            release_main_topmost(&window, None);
            *PRESENTATION.lock().unwrap() = None;
            return true;
        }
        let projected = retry && request.dashboard && !request.releasing_dashboard && previous == original
            && request.previous_creation.is_some_and(|created| crate::launch_curtain::has_projection(previous)
                || crate::launch_curtain::projected_before(previous, request.previous_pid, created));
        if foreground == hwnd.0 || foreground.is_null() || unsafe { IsIconic(previous) } != 0 {
            if !projected { release_main_topmost(&window, None); }
            // Use the same handoff as Window Management on the first attempt.
            // A plain foreground request may be denied for the entire retry window
            // when the game lost activation during a display change.
            if request.phase == Phase::Visible && foreground == hwnd.0
                && request.previous_creation.is_some() && super::input_available()
                && crate::app_controller::input_desktop_matches()
                && unsafe { GetForegroundWindow() == hwnd.0
                    && windows_sys::Win32::UI::WindowsAndMessaging::IsHungAppWindow(previous) == 0 } {
                crate::launcher::focus_window_firmly(previous);
            } else {
                crate::launcher::focus_window(previous);
            }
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
            if restored == original && request.game.is_some() && !crate::gaming_mode::active() {
                *confirmed = last_user_input();
            }
            release_main_topmost(&window, None);
            if request.was_minimized {
                unsafe { ShowWindow(hwnd.0, SW_SHOWMINNOACTIVE) };
            } else if unsafe { GetForegroundWindow() == restored && GetWindowLongPtrW(restored, GWL_EXSTYLE) & WS_EX_TOPMOST as isize == 0 } {
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
                unsafe { SetWindowPos(hwnd.0, restored, 0, 0, 0, 0, flags) };
            }
            *PRESENTATION.lock().unwrap() = None;
            true
        } else {
            if !retry { release_main_topmost(&window, None); }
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
        let mut promotion = native::Promotion::Ready;
        let (mut shown, deferred) = loop {
            let (step, shown, deferred) = on_main(app.clone(), move |app| {
                let step = if detached { native::Promotion::Ready }
                    else { native::check_promotion(app, request_id, promotion, started.elapsed()) };
                let mut deferred = None;
                let shown = step == native::Promotion::Ready && native::present(app, request_id, detached, &mut deferred);
                (step, shown, deferred)
            }).await?;
            if !matches!(step, native::Promotion::Wait { .. }) { break (shown, deferred); }
            promotion = step;
            tokio::time::sleep(std::time::Duration::from_millis(16)).await;
        };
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
        if shown {
            crate::diagnostics::record_window_event(if detached { "overlay-open" } else { "main-overlay-open" });
            native::finish_panel_open(&app, request_id);
        } else { crate::diagnostics::record_window_event("overlay-focus-denied"); }
        if !shown || !detached { return Ok(shown.into()); }
        let mut last = None;
        let mut stable = 0usize;
        for frame in 0..15 {
            if frame > 0 { tokio::time::sleep(std::time::Duration::from_millis(16)).await; }
            let previous_layout = last.map(|(w, h, _, dpi)| (w, h, dpi));
            let value = on_main(app.clone(), move |app| {
                let value = native::panel_layout(app, request_id, previous_layout);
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
pub(crate) async fn guide_show_main(app: AppHandle, caller: tauri::Webview, released_ticket: Option<u32>) -> Result<(), String> {
    if caller.label() != "main" { return Ok(()); }
    #[cfg(windows)]
    {
        on_main(app, move |app| {
            // A delayed popup release must not steal focus from the next Home.
            // The dashboard also calls this command to recover its own visible window.
            if released_ticket.is_none_or(native::latest_panel_released) {
                crate::launcher::to_front(app);
            }
        }).await
    }
    #[cfg(not(windows))]
    { let _ = (app, released_ticket); Ok(()) }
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

#[cfg(windows)]
fn restore_owner(ticket: Option<u32>, at_dispatch: Option<u32>) -> Option<u32> {
    ticket.or(at_dispatch)
}

#[cfg(all(test, windows))]
#[test]
fn closing_the_previous_panel_cannot_dismiss_a_new_one() {
    // (explicit ticket, visible when Back was pressed, visible on release, may restore)
    for (ticket, before, after, restore) in [
        (None, None, Some(1), false),
        (None, Some(1), Some(2), false),
        (Some(1), Some(2), Some(2), false),
        (None, Some(2), Some(2), true),
        (Some(2), Some(2), None, false),
        (Some(2), Some(2), Some(2), true),
    ] {
        assert_eq!(restore_owner(ticket, before) == after, restore);
    }
}

// Leaving for a tab only releases the panel. Focus may already have left
// Aster, in which case there is no previous surface left to release.
#[cfg(windows)]
fn released_before_close(restore_foreground: bool, owner: Option<u32>, current: Option<u32>) -> bool {
    !restore_foreground && owner.is_some() && current.is_none()
}

#[cfg(all(test, windows))]
#[test]
fn closing_for_a_tab_accepts_only_an_already_released_panel() {
    assert!(released_before_close(false, Some(8), None));
    assert!(!released_before_close(true, Some(8), None));
    assert!(!released_before_close(false, Some(8), Some(9)));
    assert!(!released_before_close(false, Some(8), Some(8)));
    assert!(!released_before_close(false, None, None));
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
        // Bind before waiting for Back to be released, including when there was no panel.
        let owner = restore_owner(request_id, native::current_request());
        let trace = crate::diagnostics::launch_timeline::closing_panel(owner, native::current_request);
        if restore_foreground { wait_for_release().await; }
        let release_ms = closing.elapsed().as_millis();

        let mut projection_waited = false;
        const DISPLAY_WAIT: std::time::Duration = std::time::Duration::from_secs(15);
        let mut switching = None;
        for attempt in 0..ATTEMPTS {
            // After the first activation, observe Windows off the UI thread.
            // Repeated SetForegroundWindow calls can restart the mode switch.
            if let Some(ticket) = owner.filter(|_| restore_foreground && attempt > 0) {
                while native::dashboard_switch_pending(ticket) {
                    let since = switching.get_or_insert_with(std::time::Instant::now);
                    if since.elapsed() >= DISPLAY_WAIT { break; }
                    tokio::time::sleep(std::time::Duration::from_millis(45)).await;
                }
            }
            let expired = switching.is_some_and(|since| since.elapsed() >= DISPLAY_WAIT);
            if attempt + 1 == ATTEMPTS {
                crate::log::info(&format!("Control Center restore: last attempt after {} ms, {}",
                    closing.elapsed().as_millis(), native::describe_return()));
            }
            let result = on_main(app.clone(), move |app| {
                // A late reply or retry from a previous panel must never release the new
                // panel, unfreeze its game or discard its live previews.
                let current = native::current_request();
                if released_before_close(restore_foreground, owner, current) {
                    return Some(Ok((true, false)));
                }
                if current != owner { return None; }
                if attempt > 0 && restore_foreground && owner.is_some_and(native::take_dashboard_recall) {
                    return Some(Err("dashboard-recalled".to_owned()));
                }
                // A permanently empty foreground must not leave the dashboard
                // mounted behind a game. Release only this ticket, without
                // claiming that Windows has returned focus to the renderer.
                let release = expired && owner.is_some_and(native::dashboard_switch_pending);
                if release { crate::log::warn("Dashboard released with display switch still pending"); }
                let preserve = !restore_foreground && request_id.is_some_and(native::waiting_center);
                let restored = native::restore(app, restore_foreground && !release, attempt + 1 < ATTEMPTS);
                if restored && !preserve { crate::window_previews::clear(); }
                Some(Ok((restored, restore_foreground && !release)))
            }).await?.transpose()?;
            if result.is_none() {
                // Ended by a new Home: nothing of this panel is left to give back.
                return Ok(owner.is_some_and(native::superseded));
            }
            if let Some((true, restore_foreground)) = result {
                crate::diagnostics::record_panel_close(trace);
                crate::log::info(&format!("Control Center restore: foreground={restore_foreground} release_ms={release_ms} total_ms={} attempts={}",
                    closing.elapsed().as_millis(), attempt + 1));
                return Ok(true);
            }
            if restore_foreground && !projection_waited {
                if let Some((id, handle, pid, created)) = owner.and_then(|id| native::projected_return(Some(id))) {
                    projection_waited = true;
                    let _ = tauri::async_runtime::spawn_blocking(move ||
                        native::resume_dashboard_projection(id, handle, pid, created)).await;
                    continue;
                }
            }
            if attempt + 1 < ATTEMPTS { tokio::time::sleep(std::time::Duration::from_millis(90)).await; }
            else if let Some((false, foreground)) = result {
                crate::log::warn(&format!("Control Center restore exhausted: foreground={foreground} release_ms={release_ms} total_ms={} attempts={ATTEMPTS}",
                    closing.elapsed().as_millis()));
            }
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
pub(crate) use native::{desktop_return_preview, diagnostic_panel_game, launch_panel_ticket, retain_launch_panel, main_panel_topmost, covers_screen, begin_dashboard_release, cancel_dashboard_release, hosted_preview, hosted_dashboard_ticket, hosted_dashboard_selected, hosted_window_game, detached_panel_in_front, open_panel, presented, presented_window, start_windows_key, stop_windows_key, resume_dashboard_projection};

#[tauri::command]
pub fn guide_native_ready(window_ms: Option<[u64; 2]>) -> bool {
    #[cfg(windows)] { native::sampled_guide(window_ms) }
    #[cfg(not(windows))] { let _ = window_ms; false }
}
