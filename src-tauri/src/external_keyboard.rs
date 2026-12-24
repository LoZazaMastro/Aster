//! A controller keyboard for a writable control in an Aster-launched Windows application.

use std::{
    ffi::c_void,
    sync::{atomic::{AtomicU32, Ordering}, mpsc::{self, SyncSender}, Mutex, OnceLock},
    time::{Duration, Instant},
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::oneshot;
use windows::Win32::{
    Foundation::{HWND as AutomationWindow, RECT as AutomationRect},
    System::{
        Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
        Variant::{VARIANT, VT_BOOL},
    },
    UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationValuePattern,
        TreeScope_Descendants, UIA_DataItemControlTypeId, UIA_DocumentControlTypeId, UIA_EditControlTypeId,
        UIA_GroupControlTypeId, UIA_HasKeyboardFocusPropertyId, UIA_IsPasswordPropertyId, UIA_IsReadOnlyAttributeId, UIA_ListControlTypeId,
        UIA_ListItemControlTypeId, UIA_PaneControlTypeId, UIA_TextPatternId, UIA_TreeControlTypeId,
        UIA_TreeItemControlTypeId, UIA_ValuePatternId, UIA_WindowControlTypeId,
    },
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
            KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VK_BACK, VK_LEFT, VK_RETURN, VK_RIGHT,
        },
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::{
            GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId, SetWindowLongPtrW, SetWindowPos,
            ShowWindow, GWL_EXSTYLE, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE,
            WM_MOUSEACTIVATE, WS_EX_NOACTIVATE,
        },
    },
};
use crate::app_controller::{input_desktop_matches, permits_game_input, AxisReader, ButtonReader, Scope};

const LABEL: &str = "external-keyboard";
const SESSION_EVENT: &str = "aster-external-keyboard-session";
const INPUT_EVENT: &str = "aster-external-keyboard-input";
const UNAVAILABLE: &str = "The selected text field is no longer available";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Origin {
    window: isize,
    pid: u32,
    scope: Scope,
}

fn account_panel(window: HWND) -> bool {
    crate::amazon_games::signin::owns(window) || crate::artwork_account::owns(window)
}

impl Origin {
    pub(crate) fn tracked(window: HWND, scope: Scope) -> Option<Self> {
        // The pad loop has already classified this foreground. Check the
        // launch identity and integrity again on the worker, before UIA/input.
        match scope {
            Scope::LaunchConfiguration | Scope::AppDialog => {}
            Scope::GameDialog(dialog) if dialog.handle() == window => {}
            Scope::AccountPanel if account_panel(window) => {}
            Scope::Browser | Scope::Application if crate::launcher::app_navigation_window(window)
                || crate::login_window::owns(window) => {}
            _ => return None,
        }
        let mut pid = 0;
        if window.is_null() || unsafe { GetWindowThreadProcessId(window, &mut pid) } == 0 || pid == 0 { return None; }
        Some(Self { window: window as isize, pid, scope })
    }

    fn is_current(self) -> bool {
        let window = unsafe { GetForegroundWindow() };
        if window as isize != self.window || !input_desktop_matches() || !permits_game_input(window) { return false; }
        let valid = match self.scope {
            Scope::LaunchConfiguration => !crate::guide::presented()
                && crate::launch_curtain::configuration_navigation_window(window),
            Scope::AppDialog => Scope::current_app_dialog(window),
            Scope::GameDialog(dialog) => !crate::guide::presented() && dialog.is_current(),
            Scope::Application | Scope::Browser => !Scope::app_dialog(window),
            _ => true,
        };
        valid && Self::tracked(window, self.scope) == Some(self)
    }

    /// The keyboard the player opened by hand: any window the pad is driving, with or without a field Windows
    /// can describe (a game's console, a launcher's page drawn by itself).
    fn by_hand(window: HWND, scope: Scope) -> Option<Self> {
        let mut pid = 0;
        if !manual_scope(scope) || window.is_null() || unsafe { GetWindowThreadProcessId(window, &mut pid) } == 0
            || pid == 0 || pid == std::process::id() { return None; }
        Some(Self { window: window as isize, pid, scope }).filter(|origin| origin.in_front())
    }

    fn in_front(self) -> bool {
        let window = unsafe { GetForegroundWindow() };
        let mut pid = 0;
        window as isize == self.window && unsafe { GetWindowThreadProcessId(window, &mut pid) } != 0 && pid == self.pid
            && input_desktop_matches() && permits_game_input(window) && !crate::guide::presented()
    }

    fn requires_click(self) -> bool {
        matches!(self.scope, Scope::LaunchConfiguration | Scope::GameDialog(_) | Scope::AppDialog)
    }
}

/// Where View or the touchpad opens the keyboard: wherever the pad already works as mouse and keyboard.
pub(crate) fn manual_scope(scope: Scope) -> bool {
    matches!(scope, Scope::Browser | Scope::Application | Scope::AppDialog | Scope::LaunchConfiguration
        | Scope::GameDialog(_) | Scope::SteamPrompt(_) | Scope::Anywhere)
}

// A launcher may focus a field as it opens, or after a button changes pages.
// Only an actual controller click inside the focused field invites typing.
#[derive(Clone, Copy)]
pub(crate) struct Click {
    origin: Origin,
    at: Instant,
    point: Option<(i32, i32)>,
}

impl Click {
    pub(crate) fn new(origin: Origin) -> Self {
        let mut pos = POINT::default();
        let point = (origin.requires_click() && unsafe { GetCursorPos(&mut pos) } != 0).then_some((pos.x, pos.y));
        Self { origin, at: Instant::now(), point }
    }

    pub(crate) fn ready(slot: &mut Option<Self>, origin: Option<Origin>) -> Option<Self> {
        let click = (*slot)?;
        if Some(click.origin) != origin { *slot = None; return None; }
        if click.at.elapsed() < Duration::from_millis(80) { return None; }
        slot.take()
    }
}

fn may_open(origin: Origin, changed: bool, click: Option<Click>, field: Option<AutomationRect>) -> bool {
    if !origin.requires_click() { return changed || click.is_some(); }
    let Some(click) = click.filter(|c| c.origin == origin && c.at.elapsed() < Duration::from_millis(600)) else { return false; };
    let (Some((x, y)), Some(rect)) = (click.point, field) else { return false; };
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

/// How long after a pad click a name put in editing by that click may still appear.
const NAMING_WAIT: Duration = Duration::from_secs(3);

/// Andrea, 23 Dec: «se creo una nuova cartella all'interno di un dialog… mi compariva la nuova cartella con il
/// nome da immettere, la tastiera la dovevo far comparire io». In a dialog the keyboard waits for a click inside
/// the field, because a dialog may focus a field by itself. A name in editing inside a list or a tree (a new
/// folder, a rename) is different: it exists only to be typed, and the click that made it was on a button, not
/// on it. It opens the keyboard when it appears shortly after a pad click in that window.
fn opens_for_a_name(requires_click: bool, appeared: bool, since_click: Option<Duration>, naming: bool) -> bool {
    requires_click && appeared && naming && since_click.is_some_and(|time| time <= NAMING_WAIT)
}

/// An edit box that sits in an item of a list or a tree: the label of that item being written.
fn naming_field(automation: &IUIAutomation, field: &IUIAutomationElement) -> bool {
    unsafe {
        if field.CurrentControlType().ok() != Some(UIA_EditControlTypeId) { return false; }
        let Ok(walker) = automation.RawViewWalker() else { return false; };
        let mut current = field.clone();
        for _ in 0..3 {
            let Ok(parent) = walker.GetParentElement(&current) else { return false; };
            if parent.CurrentControlType().is_ok_and(|kind| [UIA_TreeControlTypeId, UIA_TreeItemControlTypeId,
                UIA_ListControlTypeId, UIA_ListItemControlTypeId, UIA_DataItemControlTypeId].contains(&kind)) { return true; }
            current = parent;
        }
        false
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeyboardSession {
    token: u32,
    language: String,
    theme: &'static str,
    top: bool,
    sounds: bool,
    interface_sounds_volume: Option<f64>,
    pad_haptics: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    accent: Option<String>,
}

#[derive(Clone)]
struct ActiveSession {
    origin: Origin,
    info: KeyboardSession,
    /// Opened by hand: tied to the window in front, never to a field.
    manual: bool,
}

impl ActiveSession {
    fn is_current(&self) -> bool { if self.manual { self.origin.in_front() } else { self.origin.is_current() } }
}

enum Request {
    Observe(Option<Origin>, Option<Click>),
    Key(u32, Vec<INPUT>, oneshot::Sender<Result<(), &'static str>>),
    Close(u32),
    TextField(isize, mpsc::Sender<bool>),
}

static SESSION: Mutex<Option<ActiveSession>> = Mutex::new(None);
static WORKER: OnceLock<SyncSender<Request>> = OnceLock::new();
static NEXT_TOKEN: AtomicU32 = AtomicU32::new(1);

pub(crate) fn start(app: AppHandle) {
    let (sender, pending) = mpsc::sync_channel(8);
    if WORKER.set(sender).is_err() { return; }
    std::thread::spawn(move || {
        if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() { return; }
        if let Ok(automation) = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) } {
            work(app, automation, pending);
        }
        unsafe { CoUninitialize() };
    });
}

/// Whether a field the player can write in has the keyboard focus inside this window, or the window holds a
/// field for a password (a sign-in whose field has not taken the focus yet). None when it could not be asked
/// in time. Only that is read: nothing of what a field holds.
pub(crate) fn text_field_focused(window: isize) -> Option<bool> {
    let (answer, reply) = mpsc::channel();
    WORKER.get()?.try_send(Request::TextField(window, answer)).ok()?;
    reply.recv_timeout(std::time::Duration::from_millis(350)).ok()
}

pub(crate) fn observe(origin: Option<Origin>, clicked: Option<Click>) {
    if let Some(worker) = WORKER.get() { let _ = worker.try_send(Request::Observe(origin, clicked)); }
}

pub(crate) fn present_for(app: &AppHandle, origin: Option<Origin>) -> Option<u32> {
    let mut session = SESSION.lock().unwrap();
    if let Some(active) = session.as_ref() {
        if if active.manual { active.is_current() } else { origin == Some(active.origin) } { return Some(active.info.token); }
        *session = None;
        drop(session);
        hide(app);
    }
    None
}

/// View or the touchpad: the keyboard opens over the window in front, or closes if it is already there.
pub(crate) fn toggle_by_hand(app: &AppHandle, window: HWND, scope: Scope) {
    if dismiss(app) { return; }
    let opened = Origin::by_hand(window, scope).is_some_and(|origin| show(app, origin, None, true).is_some());
    crate::log::info(&format!("keyboard: opened by hand={opened}"));
}

pub(crate) fn dismiss(app: &AppHandle) -> bool {
    let Some(active) = SESSION.lock().unwrap().take() else { return false; };
    if let Some(worker) = WORKER.get() { let _ = worker.try_send(Request::Close(active.info.token)); }
    hide(app);
    true
}

fn same_element(automation: &IUIAutomation, left: &IUIAutomationElement, right: &IUIAutomationElement) -> bool {
    unsafe { automation.CompareElements(left, right) }.is_ok_and(|same| same.as_bool())
}

fn writable_focus(field: &IUIAutomationElement) -> Option<bool> {
    unsafe {
        if !field.CurrentHasKeyboardFocus().ok()?.as_bool() || !field.CurrentIsEnabled().ok()?.as_bool() {
            return Some(false);
        }
        let control = field.CurrentControlType().ok()?;
        let group = control == UIA_GroupControlTypeId;
        // Chromium exposes a contenteditable without an explicit textbox role as a Group.
        if (group && !field.CurrentIsKeyboardFocusable().ok()?.as_bool())
            || (!group && control != UIA_EditControlTypeId && control != UIA_DocumentControlTypeId) {
            return Some(false);
        }
        // Read only the editable property. Existing input contents, including passwords, stay in the app.
        if !group {
            if let Ok(value) = field.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
                return Some(!value.CurrentIsReadOnly().ok()?.as_bool());
            }
        }
        if control == UIA_EditControlTypeId && field.CurrentIsPassword().is_ok_and(|flag| flag.as_bool()) { return Some(true); }
        let pattern = field.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok()?;
        let range = pattern.DocumentRange().ok()?;
        let attribute = range.GetAttributeValue(UIA_IsReadOnlyAttributeId).ok()?;
        Some(attribute.vt() == VT_BOOL && matches!(bool::try_from(&attribute), Ok(false)))
    }
}

fn under_window(automation: &IUIAutomation, root: &IUIAutomationElement, mut field: IUIAutomationElement) -> Option<()> {
    let walker = unsafe { automation.RawViewWalker() }.ok()?;
    for _ in 0..48 {
        if same_element(automation, root, &field) { return Some(()); }
        field = unsafe { walker.GetParentElement(&field) }.ok()?;
    }
    None
}

fn focused_edit(automation: &IUIAutomation, origin: Origin) -> Option<IUIAutomationElement> {
    if !origin.is_current() { return None; }
    unsafe {
        let focused = automation.GetFocusedElement().ok();
        let browser = origin.scope == Scope::AccountPanel || crate::login_window::owns(origin.window as HWND) || crate::launcher::browser_navigation_window(origin.window as HWND)
            || focused.as_ref().and_then(|field| field.CurrentFrameworkId().ok()).is_some_and(|name| name == "Chrome");
        if let Some(field) = focused.as_ref().filter(|field| writable_focus(field) == Some(true)) {
            if !origin.requires_click() && origin.pid != std::process::id()
                && field.CurrentProcessId().ok()? as u32 == origin.pid { return Some(field.clone()); }
            let root = automation.ElementFromHandle(AutomationWindow(origin.window as _)).ok()?;
            under_window(automation, &root, field.clone())?;
            return Some(field.clone());
        }
        if !browser { return None; }
        if let Some(control) = focused.as_ref().and_then(|field| field.CurrentControlType().ok()) {
            if ![UIA_DocumentControlTypeId, UIA_PaneControlTypeId, UIA_WindowControlTypeId].contains(&control) {
                return None;
            }
        }
        // Use the selected browser window rather than searching the desktop, since web UIA
        // fragments may appear after the focus event or be hosted by a different process.
        let root = automation.ElementFromHandle(AutomationWindow(origin.window as _)).ok()?;
        let condition = automation.CreatePropertyCondition(UIA_HasKeyboardFocusPropertyId, &VARIANT::from(true)).ok()?;
        let candidates = root.FindAll(TreeScope_Descendants, &condition).ok()?;
        (0..candidates.Length().ok()?).filter_map(|index| candidates.GetElement(index).ok())
            .find(|field| writable_focus(field) == Some(true))
    }
}

fn work(app: AppHandle, automation: IUIAutomation, pending: mpsc::Receiver<Request>) {
    let mut seen: Option<(Origin, IUIAutomationElement)> = None;
    let mut bound: Option<(u32, Origin, IUIAutomationElement)> = None;
    let mut pressed: Option<(Origin, Instant)> = None;
    while let Ok(request) = pending.recv() {
        match request {
            Request::Observe(origin, clicked) => {
                if let Some(click) = clicked { pressed = Some((click.origin, click.at)); }
                let since_click = |origin: Origin| pressed.filter(|(place, _)| *place == origin).map(|(_, at)| at.elapsed());
                let target = origin.filter(|o| !o.requires_click() || clicked.is_some() || bound.is_some()
                        || since_click(*o).is_some_and(|time| time <= NAMING_WAIT))
                    .and_then(|origin| focused_edit(&automation, origin).map(|field| (origin, field)));
                // Andrea, 14 Dec: «se clicco su un campo di testo voglio vedere la tastiera». A click that finds
                // no field says here what Windows reports under the focus, so the missing case can be read.
                if clicked.is_some_and(|click| !click.origin.requires_click()) && target.is_none() {
                    if let Some(origin) = origin {
                        let found = unsafe { automation.GetFocusedElement() }.ok().map(|field| unsafe {
                            format!("type={} framework={} focus={} writable={:?} process={}",
                                field.CurrentControlType().map_or(0, |kind| kind.0),
                                field.CurrentFrameworkId().map(|name| name.to_string()).unwrap_or_default(),
                                field.CurrentHasKeyboardFocus().is_ok_and(|flag| flag.as_bool()),
                                writable_focus(&field), field.CurrentProcessId().unwrap_or(0))
                        });
                        crate::log::info(&format!("keyboard: click without a text field (window of process {}, in front {}): {}",
                            origin.pid, origin.is_current(), found.unwrap_or_else(|| "nothing has the focus".into())));
                    }
                }
                // Opened by hand: it stays until the player closes it, whatever field gets the focus.
                if SESSION.lock().unwrap().as_ref().is_some_and(|active| active.manual) {
                    bound = None;
                    seen = target;
                    continue;
                }
                if let Some((token, origin, field)) = &bound {
                    let still_focused = target.as_ref().is_some_and(|(candidate, edit)| *candidate == *origin && same_element(&automation, edit, field));
                    let still_open = SESSION.lock().unwrap().as_ref().is_some_and(|active| active.info.token == *token);
                    if still_open && still_focused { continue; }
                    if still_open { dismiss(&app); }
                    bound = None;
                }
                if let Some((origin, field)) = &target {
                    let changed = !seen.as_ref().is_some_and(|(previous, edit)| *previous == *origin && same_element(&automation, edit, field));
                    let naming = clicked.is_none() && opens_for_a_name(origin.requires_click(), changed, since_click(*origin),
                        origin.requires_click() && changed && naming_field(&automation, field));
                    if clicked.is_some() || (changed && !origin.requires_click()) || naming {
                        let rect = unsafe { field.CurrentBoundingRectangle() }.ok();
                        if let Some(token) = (naming || may_open(*origin, changed, clicked, rect))
                            .then(|| show(&app, *origin, rect, false)).flatten() {
                            bound = Some((token, *origin, field.clone()));
                            if naming { crate::log::info("keyboard: opened for a name put in editing (new folder, rename)"); }
                        }
                    }
                }
                seen = target;
            }
            Request::TextField(window, answer) => {
                let found = unsafe {
                    automation.ElementFromHandle(AutomationWindow(window as _)).ok().and_then(|root| {
                        let condition = automation.CreatePropertyCondition(UIA_HasKeyboardFocusPropertyId, &VARIANT::from(true)).ok()?;
                        let candidates = root.FindAll(TreeScope_Descendants, &condition).ok()?;
                        if (0..candidates.Length().ok()?).filter_map(|index| candidates.GetElement(index).ok())
                            .any(|field| writable_focus(&field) == Some(true)) { return Some(true); }
                        let secret = automation.CreatePropertyCondition(UIA_IsPasswordPropertyId, &VARIANT::from(true)).ok()?;
                        Some(root.FindFirst(TreeScope_Descendants, &secret).is_ok_and(|field| field.CurrentIsEnabled().is_ok_and(|on| on.as_bool())))
                    }).unwrap_or(false)
                };
                let _ = answer.send(found);
            }
            Request::Key(token, inputs, response) => {
                let manual = SESSION.lock().unwrap().as_ref().is_some_and(|active| active.info.token == token && active.manual);
                let matched = manual || bound.as_ref().is_some_and(|(current, origin, field)| *current == token
                    && focused_edit(&automation, *origin).is_some_and(|focused| same_element(&automation, field, &focused)));
                let session = SESSION.lock().unwrap();
                let still_current = session.as_ref().is_some_and(|active| active.info.token == token && active.is_current());
                if !matched || !still_current || response.is_closed() {
                    drop(session);
                    if still_current && !matched { dismiss(&app); }
                    let _ = response.send(Err(UNAVAILABLE));
                    continue;
                }
                let count = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
                let _ = response.send(if count == inputs.len() as u32 { Ok(()) } else { Err(UNAVAILABLE) });
            }
            Request::Close(token) => {
                if bound.as_ref().is_some_and(|(current, _, _)| *current == token) { bound = None; }
            }
        }
    }
}

fn accent(value: &str) -> bool {
    value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

fn show(app: &AppHandle, origin: Origin, field: Option<AutomationRect>, manual: bool) -> Option<u32> {
    if !(if manual { origin.in_front() } else { origin.is_current() }) { return None; }
    let placement = placement(origin, field)?;
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    let state = app.state::<crate::store::AppState>();
    let info = {
        let user = state.user.lock().unwrap();
        let appearance = user.settings.aster.as_ref();
        KeyboardSession {
            token,
            language: match user.settings.language.as_str() {
                id @ ("en" | "de" | "es" | "fr" | "it" | "ru") => id.to_owned(),
                _ => String::new(),
            },
            theme: if appearance.and_then(|settings| settings.get("theme")).and_then(|value| value.as_str()) == Some("light") { "light" } else { "dark" },
            top: placement.top,
            sounds: user.settings.sounds,
            interface_sounds_volume: appearance.and_then(|s| s.get("interfaceSoundsVolume")).and_then(|v| v.as_f64()),
            pad_haptics: appearance.and_then(|s| s.get("padHaptics")).and_then(|v| v.as_bool()).unwrap_or(true),
            accent: appearance.and_then(|settings| settings.get("accent")).and_then(|value| value.as_str())
                .filter(|value| accent(value)).map(str::to_owned),
        }
    };
    *SESSION.lock().unwrap() = Some(ActiveSession { origin, info: info.clone(), manual });
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let window = handle.get_webview_window(LABEL).or_else(|| {
            let mut builder = WebviewWindowBuilder::new(&handle, LABEL, WebviewUrl::App("index.html?overlay=external-keyboard".into()))
                .title("Aster").visible(false).focused(false).focusable(false).decorations(false)
                .transparent(true).resizable(false).skip_taskbar(true).shadow(false)
                .data_directory(crate::paths::get().main_webview().to_path_buf());
            // Windows requires matching environment options for windows sharing a WebView2 profile.
            if let Some(args) = handle.config().app.windows.iter().find(|window| window.label == "main")
                .and_then(|window| window.additional_browser_args.as_deref()) {
                builder = builder.additional_browser_args(args);
            }
            builder.build().ok()
        });
        let Some(window) = window else { dismiss(&handle); return; };
        let active = SESSION.lock().unwrap().clone().filter(|active| active.info.token == token);
        let Some(active) = active else { return; };
        if !active.is_current() || !position(&window, placement) { dismiss(&handle); return; }
        let _ = window.emit_to(LABEL, SESSION_EVENT, info);
    });
    Some(token)
}

unsafe extern "system" fn no_activate(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _: usize, _: usize) -> LRESULT {
    if message == WM_MOUSEACTIVATE { MA_NOACTIVATE as LRESULT }
    else { DefSubclassProc(window, message, wparam, lparam) }
}

struct Placement { x: i32, y: i32, width: i32, height: i32, top: bool }

fn placement(origin: Origin, field: Option<AutomationRect>) -> Option<Placement> {
    let target = origin.window as HWND;
    unsafe {
        let monitor = MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST);
        let mut monitor_info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..MONITORINFO::default() };
        if GetMonitorInfoW(monitor, &mut monitor_info) == 0 { return None; }
        let bounds = monitor_info.rcMonitor;
        let dpi = GetDpiForWindow(target).max(96) as i32;
        let width = bounds.right - bounds.left;
        let height = ((bounds.bottom - bounds.top) * 48 / 100).min(425 * dpi / 96);
        let bottom = bounds.bottom - height;
        let overlaps = |y| field.as_ref().is_some_and(|field| field.right > bounds.left && field.left < bounds.right
            && field.bottom > y && field.top < y + height);
        let top = overlaps(bottom) && !overlaps(bounds.top);
        Some(Placement { x: bounds.left, y: if top { bounds.top } else { bottom }, width, height, top })
    }
}

fn position(window: &WebviewWindow, placement: Placement) -> bool {
    let Ok(hwnd) = window.hwnd() else { return false; };
    unsafe {
        let style = GetWindowLongPtrW(hwnd.0, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd.0, GWL_EXSTYLE, style | WS_EX_NOACTIVATE as isize);
        SetWindowSubclass(hwnd.0, Some(no_activate), 1, 0);
        SetWindowPos(hwnd.0, HWND_TOPMOST, placement.x, placement.y, placement.width, placement.height, SWP_NOACTIVATE | SWP_SHOWWINDOW) != 0
    }
}

fn hide(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if SESSION.lock().unwrap().is_some() { return; }
        if let Some(window) = handle.get_webview_window(LABEL) {
            let _ = window.emit_to(LABEL, SESSION_EVENT, None::<KeyboardSession>);
            if let Ok(hwnd) = window.hwnd() { unsafe { ShowWindow(hwnd.0, SW_HIDE) }; }
        }
    });
}

fn packets(action: &str, text: Option<&str>) -> Result<Vec<INPUT>, &'static str> {
    let key = |code, scan, flags| [0, KEYEVENTF_KEYUP].map(|up| INPUT {
        r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT {
            wVk: code, wScan: scan, dwFlags: flags | up, ..KEYBDINPUT::default()
        }},
    });
    match action {
        "text" => {
            let text = text.filter(|text| !text.is_empty() && text.len() <= 128 && !text.chars().any(char::is_control)).ok_or(UNAVAILABLE)?;
            Ok(text.encode_utf16().flat_map(|unit| key(0, unit, KEYEVENTF_UNICODE)).collect())
        }
        "backspace" => Ok(key(VK_BACK, 0, 0).to_vec()),
        "enter" => Ok(key(VK_RETURN, 0, 0).to_vec()),
        "left" => Ok(key(VK_LEFT, 0, KEYEVENTF_EXTENDEDKEY).to_vec()),
        "right" => Ok(key(VK_RIGHT, 0, KEYEVENTF_EXTENDEDKEY).to_vec()),
        _ => Err(UNAVAILABLE),
    }
}

#[tauri::command]
pub(crate) fn external_keyboard_session(webview: WebviewWindow) -> Option<KeyboardSession> {
    if webview.label() != LABEL { return None; }
    SESSION.lock().unwrap().as_ref().filter(|active| active.is_current()).map(|active| active.info.clone())
}

#[tauri::command]
pub(crate) async fn external_keyboard_key(webview: WebviewWindow, token: u32, action: String, text: Option<String>) -> Result<(), &'static str> {
    if webview.label() != LABEL { return Err(UNAVAILABLE); }
    let (response, outcome) = oneshot::channel();
    WORKER.get().ok_or(UNAVAILABLE)?.try_send(Request::Key(token, packets(&action, text.as_deref())?, response)).map_err(|_| UNAVAILABLE)?;
    tokio::time::timeout(Duration::from_secs(2), outcome).await.map_err(|_| UNAVAILABLE)?.map_err(|_| UNAVAILABLE)?
}

#[tauri::command]
pub(crate) fn external_keyboard_close(webview: WebviewWindow, token: u32) -> Result<(), &'static str> {
    if webview.label() != LABEL { return Err(UNAVAILABLE); }
    let mut session = SESSION.lock().unwrap();
    if !session.as_ref().is_some_and(|active| active.info.token == token) { return Ok(()); }
    session.take();
    drop(session);
    if let Some(worker) = WORKER.get() { let _ = worker.try_send(Request::Close(token)); }
    hide(webview.app_handle());
    Ok(())
}

#[derive(Clone, Copy)]
enum KeyboardControl {
    Button(i32),
    Trigger(i32),
}

use KeyboardControl::{Button, Trigger};

const SDL_AXIS_LEFT_TRIGGER: i32 = 4;
const SDL_AXIS_RIGHT_TRIGGER: i32 = 5;
const TRIGGER_PRESS: i16 = 18_000;
const TRIGGER_RELEASE: i16 = 14_000;

const CONTROLS: [(KeyboardControl, &str); 14] = [
    (Button(0), "a"), (Button(1), "b"), (Button(2), "x"), (Button(3), "y"), (Button(6), "menu"),
    (Button(9), "lb"), (Button(10), "rb"), (Button(11), "up"), (Button(12), "down"),
    (Button(13), "left"), (Button(14), "right"),
    (Trigger(SDL_AXIS_LEFT_TRIGGER), "lt"), (Trigger(SDL_AXIS_RIGHT_TRIGGER), "rt"),
    (Button(7), "l3"),
];

#[derive(Default)]
pub(crate) struct KeyboardPad {
    target: Option<(u32, u32)>,
    armed: bool,
    held: [bool; CONTROLS.len()],
    repeat: [Option<Instant>; CONTROLS.len()],
}

#[derive(Serialize, Clone, Copy)]
struct KeyboardInput {
    action: &'static str,
    phase: &'static str,
    repeat: bool,
}

impl KeyboardPad {
    pub(crate) fn reset(&mut self) { *self = Self::default(); }

    pub(crate) fn update(&mut self, app: &AppHandle, token: u32, id: u32, pad: *mut c_void, axis: AxisReader, pressed: ButtonReader) {
        let target = Some((token, id));
        if self.target != target {
            let armed = self.armed && self.target.is_some_and(|(previous, _)| previous == token);
            *self = Self { target, armed, ..Self::default() };
        }
        let Some(window) = app.get_webview_window(LABEL) else { return; };
        self.sample(Instant::now(), |button| unsafe { pressed(pad, button) }, |index| unsafe { axis(pad, index) }, |input| {
            let _ = window.emit_to(LABEL, INPUT_EVENT, input);
        });
    }

    fn sample(&mut self, now: Instant, pressed: impl Fn(i32) -> bool, axis: impl Fn(i32) -> i16, mut emit: impl FnMut(KeyboardInput)) {
        let mut controls: [bool; CONTROLS.len()] = std::array::from_fn(|index| match CONTROLS[index].0 {
            Button(button) => pressed(button),
            Trigger(trigger) => axis(trigger) > if self.held[index] { TRIGGER_RELEASE } else { TRIGGER_PRESS },
        });
        let x = axis(0);
        let y = axis(1);
        controls[7] |= y < -18_000;
        controls[8] |= y > 18_000;
        controls[9] |= x < -18_000;
        controls[10] |= x > 18_000;
        if !self.armed {
            self.armed = !controls.iter().any(|down| *down);
            return;
        }
        for (index, down) in controls.into_iter().enumerate() {
            let action = CONTROLS[index].1;
            if down == self.held[index] {
                if down && self.repeat[index].is_some_and(|next| next <= now) {
                    emit(KeyboardInput { action, phase: "start", repeat: true });
                    self.repeat[index] = Some(now + Duration::from_millis(85));
                }
                continue;
            }
            self.held[index] = down;
            let repeats = matches!(action, "a" | "x" | "lb" | "rb" | "up" | "down" | "left" | "right");
            self.repeat[index] = (down && repeats).then_some(now + Duration::from_millis(430));
            emit(KeyboardInput { action, phase: if down { "start" } else { "end" }, repeat: false });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_keyboard_requires_a_fresh_click_within_the_same_edit() {
        let origin = Origin { window: 10, pid: 22, scope: Scope::LaunchConfiguration };
        let field = Some(AutomationRect { left: -500, top: 220, right: -200, bottom: 270 });
        let clicked = Click { origin, at: Instant::now(), point: Some((-350, 240)) };
        assert!(may_open(origin, false, Some(clicked), field));
        assert!(!may_open(origin, true, None, field));
        for scope in [Scope::AppDialog, Scope::GameDialog(crate::game_dialog::Dialog::test_target())] {
            let modal = Origin { scope, ..origin };
            assert!(!may_open(modal, true, None, field));
            assert!(!may_open(modal, false, Some(clicked), field));
            assert!(may_open(modal, false, Some(Click { origin: modal, ..clicked }), field));
        }
        assert!(!may_open(origin, true, Some(clicked), None));
        for point in [None, Some((-510, 250)), Some((-200, 250)), Some((-400, 270)), Some((-400, 219))] {
            assert!(!may_open(origin, true, Some(Click { point, ..clicked }), field));
        }
        let old = Click { at: Instant::now() - Duration::from_secs(2), ..clicked };
        assert!(!may_open(origin, true, Some(old), field));
        for other in [Origin { scope: Scope::AccountPanel, ..origin }, Origin { window: 11, ..origin }, Origin { pid: 23, ..origin }, Origin { scope: Scope::Application, ..origin }] {
            let mut slot = Some(old);
            assert!(Click::ready(&mut slot, Some(other)).is_none() && slot.is_none());
            assert!(!may_open(origin, true, Some(Click { origin: other, ..clicked }), field));
        }
        assert!(may_open(Origin { scope: Scope::Application, ..origin }, true, None, None));
    }

    #[test]
    fn a_name_put_in_editing_by_a_click_opens_the_keyboard_in_a_dialog() {
        let soon = Some(Duration::from_millis(400));
        assert!(opens_for_a_name(true, true, soon, true));
        // Not a field the dialog focused by itself, not one already seen, not long after the click.
        assert!(!opens_for_a_name(true, true, None, true));
        assert!(!opens_for_a_name(true, false, soon, true));
        assert!(!opens_for_a_name(true, true, Some(Duration::from_secs(4)), true));
        // An ordinary field still waits for the click inside it; outside dialogs the usual rule applies.
        assert!(!opens_for_a_name(true, true, soon, false));
        assert!(!opens_for_a_name(false, true, soon, true));
    }

    #[test]
    fn launcher_keyboard_excludes_assisted_or_unknown_setup_and_consumes_click_once() {
        for scope in [Scope::OfferSetup, Scope::ManualConfiguration, Scope::AssistedSetup, Scope::SetupPad, Scope::AccountPanel] {
            assert!(Origin::tracked(1usize as HWND, scope).is_none());
        }
        let origin = Origin { window: 10, pid: 22, scope: Scope::LaunchConfiguration };
        let mut slot = Some(Click { origin, at: Instant::now() - Duration::from_millis(120), point: Some((20, 20)) });
        assert!(Click::ready(&mut slot, Some(origin)).is_some());
        assert!(Click::ready(&mut slot, Some(origin)).is_none());
    }

    #[test]
    fn caps_lock_uses_left_stick_click_once_per_press() {
        let mut pad = KeyboardPad::default();
        let mut events = Vec::new();
        let start = Instant::now();
        for (ms, held) in [(0, true), (50, false), (100, true), (900, true), (950, false)] {
            pad.sample(start + Duration::from_millis(ms), |button| button == 7 && held, |_| 0,
                |input| events.push((input.action, input.phase, input.repeat)));
        }
        assert_eq!(events, [("l3", "start", false), ("l3", "end", false)]);
    }

    #[test]
    fn triggers_arm_on_release_and_emit_one_event_per_edge() {
        let mut pad = KeyboardPad::default();
        let mut events = Vec::new();
        let start = Instant::now();
        let mut poll = |left: i16, right: i16, ms| {
            pad.sample(
                start + Duration::from_millis(ms),
                |_| false,
                |axis| match axis { SDL_AXIS_LEFT_TRIGGER => left, SDL_AXIS_RIGHT_TRIGGER => right, _ => 0 },
                |input| events.push((input.action, input.phase, input.repeat)),
            );
        };
        poll(30_000, 0, 0);
        poll(30_000, 0, 600);
        poll(0, 0, 620);
        poll(30_000, 0, 640);
        poll(16_000, 0, 1_100);
        poll(0, 30_000, 1_200);
        poll(0, 30_000, 2_000);
        poll(0, 0, 2_100);
        assert_eq!(events, [
            ("lt", "start", false), ("lt", "end", false),
            ("rt", "start", false), ("rt", "end", false),
        ]);
    }

    #[test]
    fn printable_unicode_uses_utf16_key_pairs_and_rejects_control_strings() {
        let keys = packets("text", Some("è🎮")).unwrap();
        let encoded: Vec<_> = keys.chunks_exact(2).map(|key| unsafe {
            assert_eq!(key[0].Anonymous.ki.dwFlags, KEYEVENTF_UNICODE);
            assert_eq!(key[1].Anonymous.ki.dwFlags, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
            assert_eq!(key[0].Anonymous.ki.wVk, 0);
            key[0].Anonymous.ki.wScan
        }).collect();
        assert_eq!(String::from_utf16(&encoded).unwrap(), "è🎮");
        assert!(packets("text", Some("line\n")).is_err());
        assert!(packets("close", None).is_err());
    }
}
