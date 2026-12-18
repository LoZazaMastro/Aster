//! Aster's notices above a running game.
//!
//! The main window is behind the game while one is played, so a banner drawn there is never seen.
//! This window is transparent, never takes focus and lets every click through: it only appears
//! for the seconds a notice stays on screen, on the monitor of the game in front.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager, Webview};

const LABEL: &str = "notice-overlay";
#[cfg(windows)]
const EVENT: &str = "aster-notice-overlay";
/// A notice is a title, a line of detail and an icon address.
const LARGEST: usize = 4096;
const LONGEST: u64 = 12_000;
static QUEUE: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static SHOWN: AtomicU64 = AtomicU64::new(0);
#[cfg(windows)]
static VISIBLE_UNTIL: Mutex<Option<std::time::Instant>> = Mutex::new(None);

#[derive(Serialize)]
pub struct Pending {
    #[serde(rename="callRevision")]
    call_revision: u64,
    call: Option<Call>,
    notices: Vec<Value>,
    language: String,
    theme: &'static str,
    accent: Option<String>,
}

fn accent(value: &str) -> bool {
    value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// The notices waiting for the overlay page, with the look of the interface they belong to.
#[tauri::command]
pub fn notice_overlay_pending(app: AppHandle, webview: Webview) -> Result<Pending, &'static str> {
    if webview.label() != LABEL { return Err("Unavailable"); }
    let state = app.state::<crate::store::AppState>();
    let user = state.user.lock().unwrap();
    let appearance = user.settings.aster.as_ref();
    let ring = RING.lock().unwrap();
    Ok(Pending {
        call_revision: ring.revision,
        call: ring.visible.clone(),
        notices: std::mem::take(&mut *QUEUE.lock().unwrap()),
        language: match user.settings.language.as_str() {
            id @ ("en" | "de" | "es" | "fr" | "it" | "ru") => id.to_owned(),
            _ => String::new(),
        },
        theme: if appearance.and_then(|settings| settings.get("theme")).and_then(|value| value.as_str()) == Some("light") { "light" } else { "dark" },
        accent: appearance.and_then(|settings| settings.get("accent")).and_then(|value| value.as_str())
            .filter(|value| accent(value)).map(str::to_owned),
    })
}

/// Shows a notice above the game in front. `false` when Aster itself is in front or no game is
/// running: the main window's own banner is the one to see then.
// Off the main thread: a window created from inside a command that runs there never finishes opening.
#[tauri::command(async)]
pub fn notice_overlay_show(app: AppHandle, webview: Webview, notice: Value, stay: u64) -> bool {
    if webview.label() != "main" || !notice.is_object() { return false; }
    let Some(notice) = bounded_notice(notice) else { return false; };
    // The volume is shown above whatever is in front in Gaming Mode, a game or an app.
    let volume = notice.pointer("/media/volume").is_some();

    present(&app, notice, stay.min(LONGEST), volume)
}

/// An isolated test profile can ask for the window without a game, to check how it looks.
fn rehearsal() -> bool {
    crate::isolated_data_dir().is_some()
        && std::env::args_os().any(|arg| arg == "--isolated-qa")
        && std::env::var_os("ASTER_NOTICE_REHEARSAL").is_some_and(|value| value == "1")
}

#[cfg(not(windows))]
fn present(_: &AppHandle, _: Value, _: u64, _: bool) -> bool { false }

/// `quiet`: a notice that comes many times a second (the volume while a key is held) leaves no log line.
#[cfg(windows)]
fn present(app: &AppHandle, notice: Value, stay: u64, quiet: bool) -> bool {
    use tauri::Emitter;
    if destination(quiet).is_none() {
        if !quiet { crate::log::info("notice overlay: foreground is not a verified game"); }
        return false;
    }
    // Positioning a window does not guarantee visibility in exclusive fullscreen.
    // Keep this diagnostic out of the rapid volume path.
    let mut screen = 0;
    if !quiet { unsafe { windows_sys::Win32::UI::Shell::SHQueryUserNotificationState(&mut screen) }; }
    let asked = std::time::Instant::now();

    // Do not let a short volume popup dismiss a longer achievement that is still visible.
    let (shown, until) = {
        let mut deadline = VISIBLE_UNTIL.lock().unwrap_or_else(|e| e.into_inner());
        let next = std::time::Instant::now() + Duration::from_millis(stay + 2500);
        let until = deadline.unwrap_or(next).max(next);
        *deadline = Some(until);
        (SHOWN.fetch_add(1, Ordering::Relaxed) + 1, until)
    };
    let handle = app.clone();
    let queued = app.run_on_main_thread(move || {
        let Some(window) = overlay(&handle) else { return; };
        let Some(bounds) = destination(quiet) else { return; };
        if !choosing_in_game(bounds.front as HWND) && !position(&window, bounds) {
            crate::log::warn("notice overlay: could not be placed above the game");
            return;
        }
        QUEUE.lock().unwrap().push(notice);
        if !quiet {
            crate::log::info(&format!("notice overlay: placement requested screen_state={screen} position_ms={}",
                asked.elapsed().as_millis()));
        }
        // A page still loading asks for the queue by itself when it is ready.
        let _ = window.emit_to(LABEL, EVENT, ());
        // A game may reclaim the topmost band while the WebView paints. Re-check
        // the latest timed notice only, never reactivate a dismissed surface.
        let app = handle.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if SHOWN.load(Ordering::Relaxed) != shown || std::time::Instant::now() >= until { break; }
                let handle = app.clone();
                if app.run_on_main_thread(move || {
                    if SHOWN.load(Ordering::Relaxed) == shown && std::time::Instant::now() < until {
                        check_surface(&handle, bounds, false);
                    }
                }).is_err() { break; }
            }
        });
    });
    if queued.is_err() { return false; }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        // The page plays the notice's exit before the window leaves.
        tokio::time::sleep_until(until.into()).await;
        if SHOWN.load(Ordering::Relaxed) != shown { return; }
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            if SHOWN.load(Ordering::Relaxed) == shown { hide_idle(&app); }
        });
    });
    true
}

fn bounded_notice(mut notice: Value) -> Option<Value> {
    let fits = |item: &Value| serde_json::to_vec(item).is_ok_and(|bytes| bytes.len() <= LARGEST);
    if fits(&notice) { return Some(notice); }
    // A provider can give us a long data URL. Keep the unlock and use the built-in trophy.
    if notice["category"] == "achievements" {
        if let Some(media) = notice.get_mut("media").and_then(Value::as_object_mut) {
            media.remove("squareCovers");
            media.remove("icon");
        }
        if fits(&notice) { return Some(notice); }
    }
    None
}

#[cfg(windows)]
fn overlay(handle: &AppHandle) -> Option<tauri::WebviewWindow> {
    use tauri::{WebviewUrl, WebviewWindowBuilder};
    let window = handle.get_webview_window(LABEL).or_else(|| {
            let mut builder = WebviewWindowBuilder::new(handle, LABEL, WebviewUrl::App("index.html?overlay=notice".into()))
                .title("Aster").visible(false).focused(false).focusable(false).decorations(false)
                .transparent(true).resizable(false).skip_taskbar(true).shadow(false)
                .data_directory(crate::paths::get().main_webview().to_path_buf());
            // Windows requires matching environment options for windows sharing a WebView2 profile.
            if let Some(args) = handle.config().app.windows.iter().find(|window| window.label == "main")
                .and_then(|window| window.additional_browser_args.as_deref()) {
                builder = builder.additional_browser_args(args);
            }
            builder.build().map_err(|error| crate::log::warn(&format!("notice overlay: window unavailable ({error})"))).ok()
        })?;
    Some(window)
}

// The ring is a live snapshot, not another timed toast. Never expose a channel or an RPC to the overlay.
#[derive(Clone, serde::Deserialize, Serialize)]
pub struct Call {
    id: u64,
    caller: Option<String>,
    avatar: Option<String>,
    theme: String,
    position: String,
    profile: Option<Value>,
    device: Option<String>,
    pending: Option<String>,
    error: Option<String>,
    #[serde(skip_deserializing)]
    options: bool,
    #[serde(skip_deserializing)]
    gaming: bool,
}

#[derive(Default)]
struct Ring {
    request: u64,
    revision: u64,
    target: Option<Target>,
    visible: Option<Call>,
    ready: bool,
    choice: Option<Choice>,
    awaiting: Option<std::time::Instant>,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
struct Target { front: isize, left: i32, top: i32, right: i32, bottom: i32 }

impl Ring {
    fn request(&mut self, version: u64) -> bool {
        if version <= self.request { return false; }
        self.request = version;
        self.ready = false;
        true
    }
    fn display(&mut self, version: u64, call: Option<Call>, target: Option<Target>) -> bool {
        if version != self.request { return false; }
        self.revision += 1;
        self.target = target;
        self.visible = call.filter(|_| target.is_some());
        self.ready = false;
        true
    }
    fn rendered(&mut self, revision: u64) -> bool {
        if self.revision != revision || !self.visible.as_ref().is_some_and(|c| c.pending.is_none()) { return false; }
        self.awaiting = None;
        self.ready = true;
        true
    }
    fn options(&self, foreground: isize) -> Option<u64> {
        let choice = self.choice?;
        let call = self.visible.as_ref()?;
        (self.ready && call.options && choice.id == call.id && choice.surface == foreground).then_some(choice.id)
    }
    fn active(&self, front: isize) -> Option<u64> {
        (self.ready && self.target?.front == front).then_some(self.visible.as_ref()?.id)
    }
}

static RING: std::sync::LazyLock<Mutex<Ring>> = std::sync::LazyLock::new(|| Mutex::new(Ring::default()));
static ARMED: AtomicU64 = AtomicU64::new(0);

#[tauri::command]
pub fn notice_overlay_rendered(webview: Webview, revision: u64) {
    if webview.label() != LABEL { return; }
    let mut ring = RING.lock().unwrap();
    if ring.rendered(revision) {
        ARMED.store(ring.visible.as_ref().unwrap().id, Ordering::Release);
        #[cfg(windows)]
        let passive = ring.target.filter(|_| ring.choice.is_none());
        drop(ring);
        crate::log::info("notice overlay: call rendered by WebView");
        #[cfg(windows)]
        if let Some(bounds) = passive { check_surface(webview.app_handle(), bounds, true); }
    }
}

#[tauri::command]
pub fn notice_overlay_call(app: AppHandle, webview: Webview, revision: u64, call: Option<Call>) {
    if webview.label() != "main" { return; }
    let call = call.filter(|c| c.id > 0 && serde_json::to_vec(c).is_ok_and(|bytes| bytes.len() <= LARGEST));
    {
        let mut ring = RING.lock().unwrap();
        if !ring.request(revision) { return; }
        ARMED.store(0, Ordering::Release);
        ring.revision += 1; // invalidate an acknowledgement still in flight
        ring.visible = None;
    }
    #[cfg(windows)]
    tauri::async_runtime::spawn(async move {
        let until = std::time::Instant::now() + Duration::from_secs(180);
        let mut previous = None;
        let mut retry_at = std::time::Instant::now();
        loop {
            if RING.lock().unwrap().request != revision { return; }
            let active = call.is_some() && std::time::Instant::now() < until;
            let (choice, expired, missing) = {
                let state = RING.lock().unwrap();
                (state.choice, state.awaiting.is_some_and(|at| at.elapsed() > Duration::from_secs(3)), state.visible.is_none())
            };
            let target = if active {
                destination(false)
            } else { None };
            let dismissed = choice.is_some_and(|c| !c.focused() || !c.valid());
            if previous != Some(target) || dismissed || expired || (missing && target.is_some() && std::time::Instant::now() >= retry_at) {
                retry_at = std::time::Instant::now() + Duration::from_millis(480);
                previous = Some(target);
                let handle = app.clone();
                let snapshot = if active { call.clone() } else { None };
                let _ = app.run_on_main_thread(move || sync_ring(&handle, revision, snapshot, target));
            } else if active && choice.is_none() && !missing && std::time::Instant::now() >= retry_at {
                if let Some(bounds) = target {
                    retry_at = std::time::Instant::now() + Duration::from_millis(480);
                    let handle = app.clone();
                    let _ = app.run_on_main_thread(move || {
                        let current = RING.lock().unwrap().request == revision;
                        if current { check_surface(&handle, bounds, false); }
                    });
                }
            }
            if !active { return; }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    });
}

#[cfg(windows)]
fn sync_ring(app: &AppHandle, version: u64, mut call: Option<Call>, target: Option<Target>) {
    use tauri::Emitter;
    let (choice, expired) = {
        let ring = RING.lock().unwrap();
        if ring.request != version { return; }
        (ring.choice, ring.awaiting.is_some_and(|at| at.elapsed() > Duration::from_secs(3)))
    };
    let mut choosing = false;
    let destination = target;
    if let Some(old) = choice {
        if !expired && old.focused() && target.is_some_and(|t| t.front == old.game.front)
            && call.as_ref().is_some_and(|c| c.id == old.id) && old.valid() {
            choosing = true;
            if target != Some(old.game) {
                let Some(bounds) = target else { return; };
                if !app.get_webview_window(LABEL).is_some_and(|w| position(&w, bounds)
                    && w.hwnd().is_ok_and(|h| configure(h.0, true))) { return; }
                let mut ring = RING.lock().unwrap();
                if ring.request != version { return; }
                if let Some(selected) = ring.choice.as_mut() { selected.game = bounds; }
            }
        } else {
            { let mut ring = RING.lock().unwrap(); ring.choice = None; ring.awaiting = None; }
            if expired { crate::log::warn("notice overlay: releasing unanswered presentation"); }
            release_options(app, old);
        }
    }
    let window = if destination.is_some() { overlay(app) } else { app.get_webview_window(LABEL) };
    let placed = destination.filter(|&dest| choosing || window.as_ref().is_some_and(|w| position(w, dest)));
    if let Some(current) = &mut call {
        current.options = choosing;
        current.gaming = crate::gaming_mode::active();
    }
    {
        let mut ring = RING.lock().unwrap();
        if choosing { ring.awaiting = Some(std::time::Instant::now()); }
        if !ring.display(version, call, placed) { return; }
        ARMED.store(0, Ordering::Release);
    }
    if let Some(window) = window {
        let _ = window.emit_to(LABEL, EVENT, ());
        if placed.is_none() { hide_idle(app); }
        else { crate::log::info("notice overlay: call placement requested"); }
    }
}

#[derive(Clone, Copy)]
struct Choice {
    id: u64,
    surface: isize,
    game: Target,
    owner: u32,
    created: Option<u64>,
}

#[cfg(windows)]
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId}};

#[cfg(windows)]
impl Choice {
    fn focused(self) -> bool { unsafe { GetForegroundWindow() as isize == self.surface } }
    fn valid(self) -> bool {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(self.game.front as HWND, &mut pid); }
        pid != 0 && pid == self.owner && crate::launch_curtain::live_process_creation(pid) == self.created
    }
}

#[cfg(windows)]
pub(crate) fn ring_in_front(foreground: HWND) -> Option<u64> {
    if ARMED.load(Ordering::Acquire) == 0 { return None; }
    let ring = RING.lock().unwrap();
    if ring.choice.is_some() { return None; }
    ring.active(foreground as isize)
}

#[cfg(windows)]
pub(crate) fn choosing_in_game(foreground: HWND) -> bool {
    RING.lock().unwrap().choice.is_some_and(|choice| choice.game.front == foreground as isize)
}

#[cfg(windows)]
pub(crate) fn options_in_front(foreground: HWND) -> Option<u64> {
    if ARMED.load(Ordering::Acquire) == 0 { return None; }
    RING.lock().unwrap().options(foreground as isize)
}

#[cfg(windows)]
fn overlay_style(style: isize, choosing: bool) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT};
    let style = style | (WS_EX_LAYERED | WS_EX_TOOLWINDOW) as isize;
    let passive = (WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) as isize;
    if choosing { (style | WS_EX_NOACTIVATE as isize) & !(WS_EX_TRANSPARENT as isize) } else { style | passive }
}

// Keep visibility and input styles in the same API. Tao still considers the
// window hidden after a native SWP_SHOWWINDOW; changing its focusable or
// ignore-cursor flags can therefore hide it right as the player presses Home.
#[cfg(windows)]
fn configure(hwnd: HWND, choosing: bool) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW,
        SetLayeredWindowAttributes, GWL_EXSTYLE, LWA_ALPHA};
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let desired = overlay_style(style, choosing);
        if style != desired { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired); }
        // WS_EX_LAYERED alone is not a painted window. Initialise its global
        // opacity at full strength, leaving the WebView's per-pixel alpha intact.
        GetWindowLongPtrW(hwnd, GWL_EXSTYLE) == desired
            && SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) != 0
    }
}

#[cfg(windows)]
fn release_options(app: &AppHandle, _choice: Choice) {
    // The game retained focus. Only restore click-through on the same layer.
    if let Some(window) = app.get_webview_window(LABEL) {
        if let Ok(hwnd) = window.hwnd() { make_passive(hwnd.0); }
    }
}

#[cfg(windows)]
fn make_passive(hwnd: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    if !configure(hwnd, false) {
        // An invisible window must never trap the next click.
        unsafe { ShowWindow(hwnd, SW_HIDE); }
        crate::log::warn("notice overlay: failed to restore click-through");
    }
}

/// A short Home changes only the call column. The main window and the Control Center stay behind the game.
#[cfg(windows)]
pub(crate) fn request_options(app: &AppHandle, foreground: HWND) -> bool {
    use tauri::Emitter;
    let (id, game, revision) = {
        let ring = RING.lock().unwrap();
        if let Some(choice) = ring.choice { return choice.surface == foreground as isize; }
        let Some(id) = ring.active(foreground as isize) else { return false; };
        (id, ring.target.unwrap(), ring.revision)
    };
    if destination(false) != Some(game) { return true; }
    let Some(window) = app.get_webview_window(LABEL) else { return true; };
    let Ok(hwnd) = window.hwnd() else { return true; };
    let mut owner = 0;
    unsafe { GetWindowThreadProcessId(foreground, &mut owner); }
    let choice = Choice { id, game, surface: game.front, owner, created: crate::launch_curtain::live_process_creation(owner) };
    // SDL and the keyboard sampler already read the actions. Activating the
    // notification here would minimize the exclusive game and reset the mode.
    if choice.created.is_none() || !choice.valid() || surface_issue(hwnd.0, game).is_some() { return true; }
    if !configure(hwnd.0, true) {
        make_passive(hwnd.0);
        return true;
    }
    if !choice.focused() || !choice.valid() {
        make_passive(hwnd.0);
        crate::log::warn("notice overlay: game changed while opening options");
        return true;
    }
    let mut ring = RING.lock().unwrap();
    if ring.revision != revision || ring.active(game.front) != Some(id) {
        drop(ring);
        release_options(app, choice);
        return true;
    }
    crate::log::info("notice overlay: options shown without activating the window");
    ring.choice = Some(choice);
    ring.awaiting = Some(std::time::Instant::now());
    ring.visible.as_mut().unwrap().options = true;
    ring.ready = false;
    ring.revision += 1;
    ARMED.store(0, Ordering::Release);
    drop(ring);
    let _ = window.emit_to(LABEL, EVENT, ());
    true
}

#[cfg(windows)]
pub(crate) fn respond(app: &AppHandle, foreground: HWND, id: u64, accept: bool) -> bool {
    respond_checked(app, foreground, id, accept, None)
}

#[cfg(windows)]
fn respond_checked(app: &AppHandle, foreground: HWND, id: u64, accept: bool, revision: Option<u64>) -> bool {
    use tauri::Emitter;
    if unsafe { GetForegroundWindow() } != foreground { return false; }
    {
        let mut ring = RING.lock().unwrap();
        // A refresh can repaint the same call between the click and this lock.
        if revision.is_some_and(|expected| expected != ring.revision) { return false; }
        if ring.options(foreground as isize) != Some(id) || ARMED.swap(0, Ordering::AcqRel) != id { return false; }
        if let Some(shown) = &mut ring.visible {
            shown.pending = Some((if accept { "accept" } else { "decline" }).to_owned());
        }
        ring.ready = false;
        ring.awaiting = Some(std::time::Instant::now());
        ring.revision += 1;
    }
    app.emit_to("main", "aster-call-response", serde_json::json!({"id":id, "accept":accept})).is_ok()
}

#[tauri::command]
pub fn notice_overlay_choose(app: AppHandle, webview: Webview, revision: u64, accept: bool) -> bool {
    if webview.label() != LABEL { return false; }
    #[cfg(windows)] {
        let front = unsafe { GetForegroundWindow() };
        let id = {
            let ring = RING.lock().unwrap();
            if ring.revision != revision { return false; }
            ring.options(front as isize)
        };
        return id.is_some_and(|id| respond_checked(&app, front, id, accept, Some(revision)));
    }
    #[cfg(not(windows))] false
}

#[cfg(windows)]
fn hide_idle(app: &AppHandle) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    let ring = RING.lock().unwrap();
    if ring.visible.is_some() || ring.choice.is_some()
        || VISIBLE_UNTIL.lock().unwrap().is_some_and(|until| until > std::time::Instant::now()) { return; }
    drop(ring);
    if let Some(window) = app.get_webview_window(LABEL) {
        if let Ok(hwnd) = window.hwnd() { unsafe { ShowWindow(hwnd.0, SW_HIDE) }; }
    }
}

#[cfg(windows)]
fn destination(volume: bool) -> Option<Target> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let front = GetForegroundWindow();
        if front.is_null() { return None; }
        let mut process = 0;
        GetWindowThreadProcessId(front, &mut process);
        if !rehearsal() && (process == std::process::id() || (!volume && !crate::launcher::foreground_is_tracked_game(front)
            && crate::launch_curtain::launching_renderer(front, std::time::Instant::now()).is_none())) { return None; }
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..MONITORINFO::default() };
        if GetMonitorInfoW(MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST), &mut info) == 0 { return None; }
        let b = info.rcMonitor;
        Some(Target { front: front as isize, left: b.left, top: b.top, right: b.right, bottom: b.bottom })
    }
}

#[cfg(windows)]
fn position(window: &tauri::WebviewWindow, bounds: Target) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW};
    window.hwnd().is_ok_and(|hwnd| unsafe {
        if GetForegroundWindow() as isize != bounds.front || !configure(hwnd.0, false) { return false; }
        SetWindowPos(hwnd.0, HWND_TOPMOST, bounds.left, bounds.top, bounds.right - bounds.left, bounds.bottom - bounds.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW) != 0
    })
}

// Neither a successful SetWindowPos nor a WebView animation frame reports
// whether this window is actually stacked above the active game's frame.
#[cfg(windows)]
fn surface_issue(hwnd: HWND, bounds: Target) -> Option<&'static str> {
    use windows_sys::Win32::{Foundation::RECT, Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
        UI::WindowsAndMessaging::{GetLayeredWindowAttributes, GetWindow, GetWindowLongPtrW, GetWindowRect,
            IsIconic, IsWindowVisible, GWL_EXSTYLE, GW_HWNDPREV, LWA_ALPHA, WS_EX_TOPMOST}};
    unsafe {
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 { return Some("hidden"); }
        let mut cloak = 0u32;
        if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&mut cloak as *mut u32).cast(), 4) >= 0
            && cloak != 0 { return Some("cloaked"); }
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if style != overlay_style(style, false) { return Some("passive-style"); }
        let (mut alpha, mut flags) = (0, 0);
        if GetLayeredWindowAttributes(hwnd, std::ptr::null_mut(), &mut alpha, &mut flags) == 0
            || flags & LWA_ALPHA == 0 || alpha != 255 { return Some("alpha"); }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect) == 0 || (rect.left, rect.top, rect.right, rect.bottom)
            != (bounds.left, bounds.top, bounds.right, bounds.bottom) { return Some("bounds"); }
        if style & WS_EX_TOPMOST as isize == 0 { return Some("demoted"); }
        let mut above = hwnd;
        for _ in 0..128 {
            above = GetWindow(above, GW_HWNDPREV);
            if above.is_null() { return None; }
            if above as isize == bounds.front { return Some("behind-game"); }
        }
        Some("order-unknown")
    }
}

#[cfg(windows)]
fn check_surface(app: &AppHandle, bounds: Target, report: bool) {
    // This runs on the window thread. Never re-show on a different foreground
    // or change the interaction flags during explicit answer selection.
    if RING.lock().unwrap().choice.is_some() || unsafe { GetForegroundWindow() as isize } != bounds.front { return; }
    let Some(window) = app.get_webview_window(LABEL) else { return; };
    let Ok(hwnd) = window.hwnd() else { return; };
    let issue = surface_issue(hwnd.0, bounds);
    if let Some(reason) = issue {
        if !matches!(reason, "cloaked" | "order-unknown") && position(&window, bounds) {
            let after = surface_issue(hwnd.0, bounds).unwrap_or("ok");
            if report || after == "ok" {
                crate::log::info(&format!("notice overlay: passive layer repaired reason={reason} after={after}"));
            }
        } else if report {
            crate::log::warn(&format!("notice overlay: passive layer unavailable reason={reason}"));
        }
    } else if report {
        crate::log::info("notice overlay: passive layer alpha=255 monitor=ok above_game=true");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn call(id: u64) -> Call {
        serde_json::from_value(serde_json::json!({"id":id,"position":"top-right","theme":"glass","options":true})).unwrap()
    }
    const GAME: Target = Target { front: 5, left: -1920, top: 0, right: 0, bottom: 1080 };

    #[cfg(windows)]
    #[test]
    fn answer_options_toggle_only_input_and_keep_the_same_layer() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_EX_TRANSPARENT};
        let blocked = (WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) as isize;
        let layer = (WS_EX_LAYERED | WS_EX_TOOLWINDOW) as isize;
        for initial in [0, WS_EX_TOPMOST as isize, layer, blocked, layer | blocked] {
            let passive = overlay_style(initial, false);
            assert_eq!(passive, initial | blocked | layer);
            assert_eq!(overlay_style(passive, false), passive);
            let choosing = overlay_style(passive, true);
            assert_eq!(choosing, (initial | layer | WS_EX_NOACTIVATE as isize) & !(WS_EX_TRANSPARENT as isize));
            assert_eq!(overlay_style(choosing, false), passive);
        }
    }

    #[test]
    fn only_a_painted_choice_accepts_actions_on_the_correct_surface() {
        let mut ring = Ring::default();
        assert!(ring.request(81));
        assert!(ring.display(81, Some(call(12)), Some(GAME)));
        assert_eq!(ring.active(5), None);
        assert!(ring.rendered(1));
        assert_eq!(ring.active(5), Some(12));
        assert_eq!(ring.active(8), None);
        assert_eq!(ring.options(5), None);
        ring.choice = Some(Choice { id: 12, surface: 7, game: GAME, owner: 25, created: Some(72) });
        assert_eq!(ring.options(7), None);
        ring.visible.as_mut().unwrap().options = true;
        ring.ready = false;
        ring.revision += 1;
        assert!(!ring.rendered(1));
        assert_eq!(ring.options(7), None);
        assert!(ring.rendered(2));
        assert_eq!(ring.options(5), None);
        assert_eq!(ring.options(7), Some(12));
        // A passive game banner keeps the renderer as its input owner.
        ring.choice.as_mut().unwrap().surface = GAME.front;
        assert_eq!(ring.options(GAME.front), Some(12));
        assert_eq!(ring.options(7), None);
        ring.visible.as_mut().unwrap().pending = Some("accept".into());
        assert!(!ring.rendered(2));
        assert!(ring.request(82));
        assert!(ring.display(82, None, None));
        assert!(!ring.request(81));
        assert!(!ring.display(81, Some(call(12)), Some(GAME)));
        assert_eq!(ring.options(7), None);
        assert!(!ring.rendered(2));
    }

    #[test]
    fn delayed_ack_and_pending_reply_cannot_rearm_or_cross_calls() {
        let mut ring = Ring::default();
        assert!(ring.request(32));
        let mut answer = call(3);
        answer.pending = Some("decline".into());
        assert!(ring.display(32, Some(answer), Some(GAME)));
        assert!(!ring.rendered(1));
        assert!(ring.request(33));
        assert!(ring.display(33, Some(call(4)), Some(GAME)));
        assert!(!ring.rendered(1));
        assert!(ring.rendered(2));
        assert_eq!(ring.active(5), Some(4));
        assert!(ring.display(33, Some(call(4)), None));
        assert!(ring.visible.is_none());
        assert!(ring.display(33, Some(call(4)), Some(GAME)));
        assert!(!ring.rendered(2));
        assert!(ring.rendered(4));
    }

    #[test]
    fn oversized_artwork_falls_back_to_the_trophy_without_discarding_an_unlock() {
        for provider in ["steam", "epic", "ea", "gog", "xbox"] {
            let item = serde_json::json!({"category":"achievements","text":"First","media":{"provider":provider,"icon":"x".repeat(4096)}});
            let shown = bounded_notice(item).unwrap();
            assert_eq!(shown["media"]["provider"],provider);
            assert!(shown["media"].get("icon").is_none());
        }
        assert!(bounded_notice(serde_json::json!({"category":"system","text":"y".repeat(4096)})).is_none());
    }
}
