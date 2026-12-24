//! The button hints at the bottom of an app or a web page driven with the pad.
//!
//! Andrea, 14 Dec: «suggerimenti dei pulsanti in basso con sfumatura, dissolvenza dopo 2,5 s di inattività,
//! non in YouTube; L3 lista completa, R3 disattiva». The window is transparent, never takes focus and lets
//! every click through, like the one for notices above a game.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Manager, Webview};
#[cfg(windows)]
use crate::app_controller::Scope;

const LABEL: &str = "app-hints";
#[cfg(windows)]
const EVENT: &str = "aster-app-hints";
/// How long the hints stay after the last press.
const STAY: Duration = Duration::from_millis(2500);
/// The page's fade, after which the window leaves.
const FADE: Duration = Duration::from_millis(450);

#[derive(Default)]
struct State {
    /// R3 turned the hints off until it is pressed again.
    off: bool,
    full: bool,
    browser: bool,
    configuration: Option<isize>,
    dialog: bool,
    manual: bool,
    offer: bool,
    pending: bool,
    /// The mouse and keyboard turned on with the shortcut: the hints stay until R3, for this time only.
    mouse: bool,
    mouse_off: bool,
    keyboard: bool,
    setup_gesture: Option<(u32, u64)>,
    shown: bool,
    last: Option<Instant>,
    held: [bool; 2],
}

static STATE: Mutex<State> = Mutex::new(State {
    off: false, full: false, browser: false, configuration: None, dialog: false, manual: false,
    offer: false, pending: false, mouse: false, mouse_off: false, keyboard: false, setup_gesture: None,
    shown: false, last: None, held: [false; 2],
});
static SHOWN: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Clone)]
pub struct Hints {
    visible: bool,
    full: bool,
    browser: bool,
    configuration: bool,
    manual: bool,
    offer: bool,
    pending: bool,
    mouse: bool,
    keyboard: bool,
    language: String,
    theme: &'static str,
    accent: Option<String>,
}

fn hints(app: &AppHandle, state: &State) -> Hints {
    let store = app.state::<crate::store::AppState>();
    let user = store.user.lock().unwrap();
    let appearance = user.settings.aster.as_ref();
    Hints {
        visible: state.shown,
        full: state.full,
        browser: state.browser,
        configuration: state.configuration.is_some(),
        manual: state.manual,
        offer: state.offer,
        pending: state.pending,
        mouse: state.mouse,
        keyboard: state.keyboard,
        language: match user.settings.language.as_str() {
            id @ ("en" | "de" | "es" | "fr" | "it" | "ru") => id.to_owned(),
            _ => String::new(),
        },
        theme: if appearance.and_then(|settings| settings.get("theme")).and_then(|value| value.as_str()) == Some("light") { "light" } else { "dark" },
        accent: appearance.and_then(|settings| settings.get("accent")).and_then(|value| value.as_str())
            .filter(|value| value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned),
    }
}

/// What the hints window draws now; its page asks when it has loaded.
#[tauri::command]
pub fn app_hints_state(app: AppHandle, webview: Webview) -> Result<Hints, &'static str> {
    if webview.label() != LABEL { return Err("Unavailable"); }
    let state = STATE.lock().unwrap_or_else(|error| error.into_inner());
    Ok(hints(&app, &state))
}

#[cfg(windows)]
fn setup_identity(window: isize) -> Option<(u32, u64)> {
    let mut pid = 0;
    if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(window as _, &mut pid) } == 0 {
        return None;
    }
    Some((pid, crate::launch_curtain::live_process_creation(pid)?))
}

/// The shortcut just turned the pad into a mouse and keyboard: its hints show again even if R3 hid them last time.
#[cfg(windows)]
pub(crate) fn mouse_started() {
    STATE.lock().unwrap_or_else(|error| error.into_inner()).mouse_off = false;
}

/// Only current pad activity may reveal hints on a game's configuration window.
#[cfg(windows)]
pub(crate) fn tick(app: &AppHandle, front: isize, scope: Option<Scope>, activity: bool, l3: bool, r3: bool) {
    let mut state = STATE.lock().unwrap_or_else(|error| error.into_inner());
    let pressed = [l3 && !state.held[0], r3 && !state.held[1]];
    state.held = [l3, r3];
    let dialog = matches!(scope, Some(Scope::AppDialog | Scope::GameDialog(_) | Scope::SteamPrompt(_)));
    let manual = scope == Some(Scope::ManualConfiguration);
    let offer = scope == Some(Scope::OfferSetup);
    let pending = offer && crate::setup_pad::pending();
    let setup = offer || scope == Some(Scope::AssistedSetup);
    let configuration = (dialog || manual || setup || scope == Some(Scope::LaunchConfiguration)).then_some(front);
    if state.configuration != configuration || state.dialog != dialog || state.manual != manual || state.offer != offer || state.pending != pending {
        state.configuration = configuration;
        state.dialog = dialog;
        state.manual = manual;
        state.offer = offer;
        state.pending = pending;
        // Returning from Windows consent can switch the hint in either direction.
        // Do not announce a setup that no one has tried to control with a pad.
        if setup && state.setup_gesture != setup_identity(front) { state.setup_gesture = None; }
        state.last = (setup && state.setup_gesture.is_some()).then(Instant::now);
        if state.shown { state.shown = false; conceal(app, hints(app, &state), Duration::ZERO); }
    }
    let Some(scope) = scope else {
        if state.setup_gesture.is_some() && !crate::guide::gamepad_connected() { state.setup_gesture = None; }
        state.last = None;
        if state.shown { state.shown = false; conceal(app, hints(app, &state), Duration::ZERO); }
        return;
    };
    let browser = scope == Scope::Browser;
    let mouse = scope == Scope::Anywhere;
    let keyboard = crate::external_keyboard::manual_scope(scope);
    let mut changed = state.browser != browser || state.mouse != mouse || state.keyboard != keyboard;
    state.browser = browser;
    state.mouse = mouse;
    state.keyboard = keyboard;
    if pressed[1] {
        if mouse { state.mouse_off = !state.mouse_off; } else { state.off = !state.off; }
        if (if mouse { state.mouse_off } else { state.off }) && state.shown { state.shown = false; conceal(app, hints(app, &state), FADE); }
    }
    if pressed[0] {
        if !manual && !offer { state.full = !state.full; }
        if mouse { state.mouse_off = false; } else { state.off = false; }
        changed = true;
    }
    if if mouse { state.mouse_off } else { state.off } { return; }
    let now = Instant::now();
    if activity || pressed[0] || pressed[1] { state.last = Some(now); }
    if setup && activity && state.setup_gesture.is_none() { state.setup_gesture = setup_identity(front); }
    let fresh = mouse || state.last.is_some_and(|at| now.duration_since(at) < STAY);
    if fresh && (!state.shown || changed) {
        state.shown = true;
        reveal(app, front, scope, hints(app, &state));
    } else if !fresh && state.shown {
        state.shown = false;
        conceal(app, hints(app, &state), FADE);
    }
}

#[cfg(windows)]
fn reveal(app: &AppHandle, front: isize, scope: Scope, hints: Hints) {
    use tauri::{Emitter, WebviewUrl, WebviewWindowBuilder};
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE,
        HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW};

    let bounds = unsafe {
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..MONITORINFO::default() };
        if GetMonitorInfoW(MonitorFromWindow(front as _, MONITOR_DEFAULTTONEAREST), &mut info) == 0 { return; }
        info.rcMonitor
    };
    let shown = SHOWN.fetch_add(1, Ordering::Relaxed) + 1;
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if SHOWN.load(Ordering::Relaxed) != shown { return; }
        let window = handle.get_webview_window(LABEL).or_else(|| {
            let mut builder = WebviewWindowBuilder::new(&handle, LABEL, WebviewUrl::App("index.html?overlay=app-hints".into()))
                .title("Aster").visible(false).focused(false).focusable(false).decorations(false)
                .transparent(true).resizable(false).skip_taskbar(true).shadow(false)
                .data_directory(crate::paths::get().main_webview().to_path_buf());
            // Windows requires matching environment options for windows sharing a WebView2 profile.
            if let Some(args) = handle.config().app.windows.iter().find(|window| window.label == "main")
                .and_then(|window| window.additional_browser_args.as_deref()) {
                builder = builder.additional_browser_args(args);
            }
            builder.build().map_err(|error| crate::log::warn(&format!("app hints: window unavailable ({error})"))).ok()
        });
        let Some(window) = window else { return };
        let _ = window.set_ignore_cursor_events(true);
        // WebView creation can outlast the dialog. Never raise its hints over
        // the game or another application while the queue catches up.
        if SHOWN.load(Ordering::Relaxed) != shown { return; }
        if hints.configuration && (unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } as isize != front
            || !scope.game_window_current(front as _)
            || !crate::guide::gamepad_connected()
            || !crate::app_controller::input_desktop_matches()) { return; }
        // The lower third of the screen is all the hints need; the rest of the app stays untouched.
        let height = (bounds.bottom - bounds.top) * 2 / 5;
        let placed = window.hwnd().is_ok_and(|hwnd| unsafe {
            let style = GetWindowLongPtrW(hwnd.0, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd.0, GWL_EXSTYLE, style | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) as isize);
            SetWindowPos(hwnd.0, HWND_TOPMOST, bounds.left, bounds.bottom - height, bounds.right - bounds.left, height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW) != 0
        });
        if !placed { crate::log::warn("app hints: could not be placed above the app"); return; }
        let _ = window.emit_to(LABEL, EVENT, hints);
    });
}

/// Tells the page to fade, then takes the window away unless the hints came back meanwhile.
#[cfg(windows)]
fn conceal(app: &AppHandle, hints: Hints, after: Duration) {
    use tauri::Emitter;
    let shown = SHOWN.fetch_add(1, Ordering::Relaxed) + 1;
    let _ = app.emit_to(LABEL, EVENT, hints);
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(after).await;
        if SHOWN.load(Ordering::Relaxed) != shown { return; }
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
            if SHOWN.load(Ordering::Relaxed) != shown { return; }
            if let Some(window) = app.get_webview_window(LABEL) {
                if let Ok(hwnd) = window.hwnd() { unsafe { ShowWindow(hwnd.0, SW_HIDE) }; }
            }
        });
    });
}
