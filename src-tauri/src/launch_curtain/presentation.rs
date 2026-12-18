//! Fixed Win32 setup pages keep their actual control geometry. DWM presents only
//! the foreground client and its active drop-down. The pointer travels in source
//! coordinates, so the real controls handle focus, capture, scrolling and clicks.
use super::{active, live_process_creation, window_process, ConfigurationWindow};
use crate::{app_controller, native_cursor::ProjectedCursor};
use std::{
    mem::size_of,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT, SIZE},
    Graphics::{
        Dwm::{
            DwmFlush, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
            DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
            DWM_TNP_RECTSOURCE, DWM_TNP_VISIBLE,
        },
        Gdi::{
            ClientToScreen, GetMonitorInfoW, GetStockObject, MonitorFromWindow, BLACK_BRUSH, MONITORINFO,
            MONITOR_DEFAULTTONULL,
        },
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{GetDpiForWindow, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::*,
    },
};

#[cfg(test)]
mod bench;

fn edges(r: RECT) -> [i32; 4] {
    [r.left, r.top, r.right, r.bottom]
}
fn size(r: RECT) -> Option<(i32, i32)> {
    let (w, h) = (r.right.checked_sub(r.left)?, r.bottom.checked_sub(r.top)?);
    (w > 0 && h > 0).then_some((w, h))
}

#[derive(Clone, Copy)]
struct Layout {
    bounds: RECT,
    screen: RECT,
    scale: f64,
    x: f64,
    y: f64,
}

impl Layout {
    fn fit(screen: RECT, base: RECT, popup: Option<RECT>) -> Option<Self> {
        let (sw, sh) = size(screen)?;
        size(base)?;
        let mut bounds = base;
        if let Some(p) = popup {
            size(p)?;
            bounds.left = base.left.min(p.left);
            bounds.top = base.top.min(p.top);
            bounds.right = base.right.max(p.right);
            bounds.bottom = base.bottom.max(p.bottom);
        }
        let (w, h) = size(bounds)?;
        let scale = (sw as f64 / w as f64).min(sh as f64 / h as f64);
        let x = (sw as f64 - w as f64 * scale) * 0.5;
        let y = (sh as f64 - h as f64 * scale) * 0.5;
        Some(Self {
            bounds,
            screen,
            scale,
            x,
            y,
        })
    }

    fn destination(self, r: RECT) -> RECT {
        let x = |v: i32| (self.x + (v - self.bounds.left) as f64 * self.scale).round() as i32;
        let y = |v: i32| (self.y + (v - self.bounds.top) as f64 * self.scale).round() as i32;
        RECT {
            left: x(r.left),
            top: y(r.top),
            right: x(r.right),
            bottom: y(r.bottom),
        }
    }

    fn point(self, p: POINT) -> Option<(i32, i32)> {
        let b = self.bounds;
        if !(b.left..b.right).contains(&p.x) || !(b.top..b.bottom).contains(&p.y) {
            return None;
        }
        let x = (self.x + (f64::from(p.x - b.left) + 0.5) * self.scale).floor() as i32;
        let y = (self.y + (f64::from(p.y - b.top) + 0.5) * self.scale).floor() as i32;
        Some((self.screen.left + x, self.screen.top + y))
    }
}

fn monitor(source: HWND) -> Option<RECT> {
    let mut m = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let id = MonitorFromWindow(source, MONITOR_DEFAULTTONULL);
        (!id.is_null() && GetMonitorInfoW(id, &mut m) != 0).then_some(m.rcMonitor)
    }
}

fn client(source: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    let mut pt = POINT::default();
    if unsafe { GetClientRect(source, &mut r) == 0 || ClientToScreen(source, &mut pt) == 0 } {
        return None;
    }
    let (w, h) = size(r)?;
    Some(RECT {
        left: pt.x,
        top: pt.y,
        right: pt.x.checked_add(w)?,
        bottom: pt.y.checked_add(h)?,
    })
}

// The desktop can be larger than the exclusive mode. Allocate the backing
// surface before switching focus, while Windows still reports the game size.
pub(crate) struct PanelBlack { host: Host, reserved: (i32, i32) }
impl PanelBlack {
    pub(crate) fn before_focus(previous: HWND) -> Option<Self> {
        use windows_sys::Win32::Graphics::Gdi::{MONITORINFOEXW, EnumDisplaySettingsW,
            DEVMODEW, ENUM_REGISTRY_SETTINGS, MONITOR_DEFAULTTONEAREST};
        unsafe {
            let display = MonitorFromWindow(previous, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFOEXW = std::mem::zeroed();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(display, &mut info.monitorInfo) == 0 { return None; }
            let mut mode: DEVMODEW = std::mem::zeroed();
            mode.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            if EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_REGISTRY_SETTINGS, &mut mode) == 0 { return None; }
            let mut area = info.monitorInfo.rcMonitor;
            let (w,h) = size(area)?;
            let desktop = (mode.dmPelsWidth as i32, mode.dmPelsHeight as i32);
            if desktop == (w,h) || desktop.0 <= 0 || desktop.1 <= 0 { return None; }
            area.right = area.left.checked_add(w.max(desktop.0))?;
            area.bottom = area.top.checked_add(h.max(desktop.1))?;
            let host = Host::new(area)?;
            if !host.show(255) { return None; }
            DwmFlush();
            crate::log::info(&format!("Control Center black before focus {w}x{h} to {}x{}", desktop.0, desktop.1));
            Some(Self { host, reserved: desktop })
        }
    }

    pub(crate) fn fit_behind(&self, panel: HWND, area: RECT) {
        let Some((mut w, mut h)) = size(area) else { return };
        unsafe {
            // The first layout may still report the smaller game mode. Keep the desktop
            // covered until Windows switches, without extending onto another monitor.
            if GetSystemMetrics(SM_CMONITORS) == 1 {
                w = w.max(self.reserved.0);
                h = h.max(self.reserved.1);
            }
            SetWindowPos(self.host.0, panel, area.left, area.top, w, h, SWP_NOACTIVATE | SWP_NOOWNERZORDER);
        }
    }
}

struct Host(HWND);
impl Host {
    fn new(screen: RECT) -> Option<Self> {
        const CLASS: *const u16 = windows_sys::core::w!("Aster.Configuration.Screen");
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        let (w, h) = size(screen)?;
        unsafe {
            let instance = GetModuleHandleW(null());
            if !*REGISTERED.get_or_init(|| {
                RegisterClassW(&WNDCLASSW {
                    hInstance: instance,
                    lpszClassName: CLASS,
                    lpfnWndProc: Some(DefWindowProcW),
                    hbrBackground: GetStockObject(BLACK_BRUSH) as _,
                    ..Default::default()
                }) != 0
            }) {
                return None;
            }
            let window = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS,
                null(),
                WS_POPUP,
                screen.left,
                screen.top,
                w,
                h,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if window.is_null() {
                return None;
            }
            Some(Self(window))
        }
    }

    fn show(&self, alpha: u8) -> bool {
        unsafe {
            SetLayeredWindowAttributes(self.0, 0, alpha, LWA_ALPHA) != 0
                && (IsWindowVisible(self.0) != 0
                    || SetWindowPos(
                        self.0,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOMOVE | SWP_NOSIZE,
                    ) != 0)
        }
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

struct Thumbnail(isize, HWND);
impl Thumbnail {
    fn new(host: HWND, source: HWND) -> Option<Self> {
        let mut id = 0;
        if unsafe { DwmRegisterThumbnail(host, source, &mut id) } < 0 || id == 0 {
            return None;
        }
        Some(Self(id, source))
    }
    fn show(&self, dest: RECT) -> bool {
        let mut source = SIZE::default();
        if size(dest).is_none()
            || unsafe { DwmQueryThumbnailSourceSize(self.0, &mut source) } < 0
            || source.cx <= 0
            || source.cy <= 0
        {
            return false;
        }
        // Use the physical client relative to the full window. On DPI-virtualized
        // sheets, DWM's client-only size may include the 96-DPI Win32 border.
        let mut frame = RECT::default();
        if unsafe { GetWindowRect(self.1, &mut frame) } == 0 {
            return false;
        }
        let Some(area) = client(self.1) else {
            return false;
        };
        let crop = RECT {
            left: area.left - frame.left,
            top: area.top - frame.top,
            right: area.right - frame.left,
            bottom: area.bottom - frame.top,
        };
        if crop.left < 0 || crop.top < 0 || crop.right > source.cx || crop.bottom > source.cy {
            return false;
        }
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_RECTSOURCE,
            rcDestination: dest,
            rcSource: crop,
            opacity: 255,
            fVisible: 1,
            fSourceClientAreaOnly: 0,
            ..Default::default()
        };
        unsafe { DwmUpdateThumbnailProperties(self.0, &props) >= 0 }
    }
}
impl Drop for Thumbnail {
    fn drop(&mut self) {
        unsafe {
            DwmUnregisterThumbnail(self.0);
        }
    }
}

// One current launch. Never publish raw pointers to the presentation windows.
#[derive(Clone, Copy)]
struct View {
    serial: u64,
    pid: u32,
    birth: u64,
    generation: u64,
    source: isize,
    layout: Layout,
    pointer: bool,
}
static VIEW: Mutex<Option<View>> = Mutex::new(None);
fn view(target: HWND) -> Option<View> {
    let v = (*VIEW.lock().ok()?)?;
    (v.source == target as isize && unsafe { GetForegroundWindow() == target }).then_some(v)
}
pub(crate) fn projected_area(target: HWND) -> Option<(RECT, f64)> {
    let v = view(target)?;
    Some((v.layout.bounds, v.layout.scale))
}
pub(crate) fn projected_pointer(front: HWND) -> bool {
    view(front).is_some_and(|v| v.pointer)
}
// The worker alone owns the windows. The dashboard can request a return only
// to the same live process, and waits off the UI thread for a composited frame.
static RESUME: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static COMPOSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BLACK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn projection(target: HWND) -> Option<View> {
    let v = (*VIEW.lock().ok()?)?;
    (v.source == target as isize && active(v.serial).is_some()
        && window_process(target) == v.pid && live_process_creation(v.pid) == Some(v.birth)).then_some(v)
}

pub(crate) fn has_projection(target: HWND) -> bool { projection(target).is_some() }

// A launcher may alternate between two dialogs. Only remember windows that
// were actually projected, and never carry them into another launch.
#[derive(Default)]
struct ProjectedDialogs {
    serial: u64,
    recent: [Option<ConfigurationWindow>; 2],
}

impl ProjectedDialogs {
    fn remember(&mut self, serial: u64, target: ConfigurationWindow) {
        if self.serial != serial {
            self.serial = serial;
            self.recent = [None; 2];
        }
        if self.recent[0] != Some(target) {
            self.recent[1] = self.recent[0];
            self.recent[0] = Some(target);
        }
    }
}

static DIALOGS: Mutex<ProjectedDialogs> = Mutex::new(ProjectedDialogs { serial: 0, recent: [None; 2] });

pub(crate) fn projected_before(target: HWND, pid: u32, birth: u64) -> bool {
    let candidate = ConfigurationWindow { handle: target as isize, pid, birth };
    let serial = {
        let history = DIALOGS.lock().unwrap_or_else(|e| e.into_inner());
        if !history.recent.contains(&Some(candidate)) { return false; }
        history.serial
    };
    active(serial).is_some() && window_process(target) == pid && live_process_creation(pid) == Some(birth)
        && super::native_configuration_window(target)
}
// Return to a configuration window that had no parked projection: Aster stays above with the
// expanded card until the watcher has composed a new opaque projection of the same window. Any
// change of identity ends the wait at once; nothing black is created here.
pub(crate) fn wait_new_projection(target: HWND, pid: u32, birth: u64, limit: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if unsafe { IsWindow(target) == 0 || IsWindowVisible(target) == 0 || GetForegroundWindow() != target }
            || window_process(target) != pid || live_process_creation(pid) != Some(birth) { return false; }
        if projection(target).is_some() { return true; }
        std::thread::sleep(Duration::from_millis(4));
    }
    false
}

pub(crate) fn resume_projection(target: HWND) -> bool {
    let Some(v) = projection(target) else { return false; };
    if unsafe { GetForegroundWindow() } != target { return false; }
    RESUME.store(v.generation, Ordering::Release);
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(200) && unsafe { GetForegroundWindow() } == target {
        if COMPOSED.load(Ordering::Acquire) == v.generation { return true; }
        std::thread::sleep(Duration::from_millis(2));
    }
    let _ = RESUME.compare_exchange(v.generation, 0, Ordering::AcqRel, Ordering::Acquire);
    false
}

pub(crate) fn black_transition() -> bool {
    BLACK.load(Ordering::Acquire) != 0
}

fn switch_requested() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_MENU, VK_LWIN, VK_RWIN};
    [VK_MENU, VK_LWIN, VK_RWIN].into_iter().any(|key| unsafe { GetAsyncKeyState(key as i32) < 0 })
}

struct Publication(u64);
impl Drop for Publication {
    fn drop(&mut self) {
        let mut slot = VIEW.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some_and(|v| v.generation == self.0) {
            *slot = None;
        }
    }
}

const STARTING: u8 = 0;
const SHOWN: u8 = 1;
const STOP: u8 = 2;
const FAILED: u8 = 3;
const REBUILD: u8 = 4;

// A newly centred dialog may already have its new client rectangle while
// DWM still reports its old texture size. Retry only before the first frame.
fn retry_initial_frame(state: u8, attempts: u8, elapsed: Duration) -> bool {
    state == STARTING && attempts < 5 && elapsed < Duration::from_millis(96)
}

struct Worker {
    target: ConfigurationWindow,
    state: Arc<AtomicU8>,
    thread: std::thread::JoinHandle<()>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.state.store(STOP, Ordering::Release);
        // No join while running the launch watch. Its message loop could be
        // waiting for us. The worker owns both windows and releases them on exit.
    }
}

#[derive(Default)]
pub(super) struct Screen {
    worker: Option<Worker>,
    retiring: Option<Worker>,
    renderer: Arc<std::sync::atomic::AtomicIsize>,
    failed: Option<(ConfigurationWindow, Instant)>,
    preparing: Option<(ConfigurationWindow, Instant)>,
}
impl Screen {
    pub(super) fn renderer(&self, hwnd: HWND) {
        self.renderer.store(hwnd as isize, Ordering::Release);
    }

    pub(super) fn release(&mut self) {
        self.worker = None;
        self.retiring = None;
    }

    pub(super) fn ready(&self, target: ConfigurationWindow) -> bool {
        self.worker.as_ref().is_some_and(|w| w.target == target && !w.thread.is_finished()
            && w.state.load(Ordering::Acquire) == SHOWN)
    }

    // True only while preparing the first frame and blending over the curtain.
    // Once shown, leave the presentation alive independently of the launch UI.
    pub(super) fn update(&mut self, serial: u64, wanted: Option<ConfigurationWindow>, over_curtain: bool) -> bool {
        // A stalled DWM call or a stream of display notifications must not
        // leave the curtain above a usable native window indefinitely.
        if let Some((target, since)) = self.preparing {
            if wanted != Some(target) || self.ready(target) {
                self.preparing = None;
            } else if since.elapsed() >= Duration::from_millis(900) {
                self.worker = None;
                self.preparing = None;
                self.failed = Some((target, Instant::now()));
                crate::log::info("configuration screen: first frame timed out, using native window");
                return false;
            }
        }
        if self.retiring.as_ref().is_some_and(|w| w.thread.is_finished()) { self.retiring = None; }
        if let Some(w) = &self.worker {
            let state = w.state.load(Ordering::Acquire);
            if !w.thread.is_finished() && matches!(state, SHOWN | REBUILD) {
                if wanted.is_none() { return false; }
                if wanted != Some(w.target) || state == REBUILD {
                    self.retiring = self.worker.take();
                }
            }
        }
        if let Some(w) = &self.worker {
            if Some(w.target) == wanted {
                if !w.thread.is_finished() {
                    return w.state.load(Ordering::Acquire) == STARTING;
                }
                // Focus, display topology and panel changes are normal exits.
                self.failed = (w.state.load(Ordering::Acquire) == FAILED).then(|| (w.target, Instant::now()));
                if self.failed.is_some() { self.preparing = None; }
            }
            self.worker = None;
        }
        let Some(target) = wanted else {
            self.failed = None;
            return false;
        };
        if self
            .failed
            .is_some_and(|(last, since)| last == target && since.elapsed() < Duration::from_secs(2))
        {
            return false;
        }
        let hwnd = target.handle as HWND;
        // The launcher already classified the process. Do not copy game renderers,
        // elevated installers, native menus or protected windows into this surface.
        if !super::native_configuration_window(hwnd)
            || !app_controller::permits_game_input(hwnd)
            || unsafe { !GetMenu(hwnd).is_null() }
        {
            return false;
        }
        let state = Arc::new(AtomicU8::new(STARTING));
        let progress = Arc::clone(&state);
        let renderer = Arc::clone(&self.renderer);
        let Ok(thread) = std::thread::Builder::new().name("setup-screen".into()).spawn(move || {
            // This thread is dedicated to physical pixels. A DPI-unaware dialog
            // can report 758 units to its process and occupy 1895 pixels on TV.
            unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            }
            let started = Instant::now();
            let mut attempts = 0;
            loop {
                let source = target.handle as HWND;
                if progress.load(Ordering::Acquire) == STOP || !current(serial, target, source)
                    || !app_controller::input_desktop_matches() || !app_controller::permits_game_input(source)
                    || live_process_creation(target.pid) != Some(target.birth) { return; }
                attempts += 1;
                if run(serial, target, over_curtain, &progress, &renderer).is_some() { return; }
                let state = progress.load(Ordering::Acquire);
                if !retry_initial_frame(state, attempts, started.elapsed()) {
                    if state != STOP && current(serial, target, source) {
                        progress.store(FAILED, Ordering::Release);
                        crate::log::info(&format!("configuration screen: native fallback after {attempts} attempt(s)"));
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(12));
            }
        }) else {
            return false;
        };
        self.preparing.get_or_insert((target, Instant::now()));
        self.worker = Some(Worker { target, state, thread });
        true
    }
}

fn current(serial: u64, target: ConfigurationWindow, hwnd: HWND) -> bool {
    unsafe {
        GetForegroundWindow() == hwnd
            && IsWindowVisible(hwnd) != 0
            && IsIconic(hwnd) == 0
            && IsWindowEnabled(hwnd) != 0
            && window_process(hwnd) == target.pid
            && !crate::guide::covers_screen()
            && active(serial).is_some()
    }
}

// DWM owns the live surfaces. The thread updates thumbnail properties only on
// geometry changes. No bitmap reads, frame capture or rendering loop in gameplay.
fn run(serial: u64, target: ConfigurationWindow, over_curtain: bool, state: &AtomicU8, renderer: &std::sync::atomic::AtomicIsize) -> Option<()> {
    let source = target.handle as HWND;
    if !current(serial, target, source) || live_process_creation(target.pid) != Some(target.birth) {
        return Some(());
    }
    let screen = monitor(source)?;
    let mut parked = false;
    let host = Host::new(screen)?;
    let base = Thumbnail::new(host.0, source)?;
    let mut list: Option<(HWND, Thumbnail)> = None;
    let mut cursor = ProjectedCursor::new(unsafe { GetDpiForWindow(host.0) })?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let generation = NEXT.fetch_add(1, Ordering::Relaxed);
    let _published = Publication(generation);
    let mut last_geometry = None;
    let mut last_pointer = None;
    let mut last_alpha = 0;
    let mut next_check = Instant::now();
    let mut map = Layout::fit(screen, client(source)?, None)?;
    let started = Instant::now();
    let mut msg = MSG::default();
    let mut exit: &'static str = "stopped";
    let quit = |reason: &str| crate::log::info(&format!("configuration exit pid={} source={:#x} reason={reason} front={:#x} front_pid={}",
        target.pid, target.handle, unsafe { GetForegroundWindow() } as isize, window_process(unsafe { GetForegroundWindow() })));
    'project: while state.load(Ordering::Acquire) != STOP && active(serial).is_some() {
        let front = unsafe { GetForegroundWindow() };
        let panel = crate::guide::presented();
        if last_alpha == 255 && (panel || parked) {
            cursor.hide();
            last_pointer = None;
            if front != source && !front.is_null() && panel && !parked {
                unsafe {
                    if window_process(front) == std::process::id() { DwmFlush(); }
                    ShowWindow(host.0, SW_HIDE);
                }
                parked = true;
                COMPOSED.store(0, Ordering::Release);
            }
            if front == source && (!panel || RESUME.load(Ordering::Acquire) == generation)
                && window_process(source) == target.pid && live_process_creation(target.pid) == Some(target.birth)
                && app_controller::input_desktop_matches() && unsafe { IsWindowEnabled(source) != 0 } {
                if parked {
                    if monitor(source).map(edges) != Some(edges(screen)) { quit("parked-monitor"); return Some(()); }
                    if !host.show(255) { return None; }
                    unsafe { DwmFlush(); }
                    parked = false;
                    last_geometry = None;
                }
                COMPOSED.store(generation, Ordering::Release);
            }
            if panel {
                unsafe {
                    while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 { DispatchMessageW(&msg); }
                    MsgWaitForMultipleObjectsEx(0, null(), 5, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
                continue;
            }
            if parked { quit("parked-not-resumed"); return Some(()); }
        }
        let _ = RESUME.compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
        if !current(serial, target, source) { exit = current_reason(serial, target, source); break; }
        unsafe {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_DISPLAYCHANGE && last_alpha == 255 { exit = "display-change"; break 'project; }
                if msg.message == WM_QUIT || msg.message == WM_DISPLAYCHANGE {
                    return Some(());
                }
                DispatchMessageW(&msg);
            }
            if IsWindow(host.0) == 0 {
                return None;
            }
        }
        let now = Instant::now();
        if now >= next_check {
            next_check = now + Duration::from_millis(125);
            if !app_controller::input_desktop_matches() { return Some(()); }
            if monitor(source).map(edges) != Some(edges(screen)) {
                if last_alpha == 255 { exit = "monitor"; break; }
                return Some(());
            }
            if !app_controller::permits_game_input(source)
                || live_process_creation(target.pid) != Some(target.birth)
                || unsafe { IsHungAppWindow(source) != 0 }
            {
                return None;
            }
        }
        // A drop-down can be destroyed between GetGUIThreadInfo and GetClientRect.
        // Missing popup pixels must never tear down a healthy base surface.
        let popup_rect =
            app_controller::active_combo_list(source).and_then(|hwnd| client(hwnd).map(|r| (hwnd, r)));
        let popup = popup_rect.map(|(h, _)| h);
        let Some(rect) = client(source) else {
            if last_alpha == 255 { exit = "client-rect"; break; }
            return None;
        };
        let other = popup_rect.map(|(_, r)| r);
        let geometry = (edges(rect), popup, other.map(edges));
        let changed = last_geometry != Some(geometry);
        if changed {
            map = Layout::fit(screen, rect, other)?;
            if list.as_ref().map(|(h, _)| *h) != popup {
                list = if let Some(hwnd) = popup {
                    let Some(thumb) = Thumbnail::new(host.0, hwnd) else {
                        if app_controller::active_combo_list(source) != popup {
                            continue;
                        }
                        return None;
                    };
                    Some((hwnd, thumb))
                } else {
                    None
                };
            }
            if !base.show(map.destination(rect)) {
                return None;
            }
            if let (Some((_, thumb)), Some(p)) = (&list, other) {
                if !thumb.show(map.destination(p)) {
                    if app_controller::active_combo_list(source) != popup {
                        last_geometry = None;
                        continue;
                    }
                    return None;
                }
                // A native drop-down can be topmost over the enlarged version.
                // Restore order once when it opens, then put the sprite above both.
                cursor.hide();
                if unsafe { SetWindowPos(host.0, HWND_TOPMOST, 0, 0, 0, 0, super::POSITION) } == 0 {
                    return None;
                }
            }
            last_geometry = Some(geometry);
        }
        if state.load(Ordering::Acquire) == STOP || !current(serial, target, source) {
            exit = if state.load(Ordering::Acquire) == STOP { "stopped" } else { current_reason(serial, target, source) };
            break;
        }
        // The dashboard has already expanded the page to full size. Starting a
        // second fade here would reveal the original small window underneath.
        let t = if over_curtain && !black_transition() {
            (started.elapsed().as_secs_f64() / 0.30).min(1.0)
        } else {
            1.0
        };
        let alpha = (255.0 * t * t * (3.0 - 2.0 * t)).round().max(1.0) as u8;
        if alpha != last_alpha {
            if !host.show(alpha) {
                return None;
            }
            last_alpha = alpha;
        }
        let mut p = POINT::default();
        let pointer = if last_alpha == 255 && unsafe { GetCursorPos(&mut p) } != 0 {
            map.point(p)
        } else {
            None
        };
        if last_alpha == 255 && (changed || last_pointer != pointer || state.load(Ordering::Acquire) == STARTING) {
            if let Some((x, y)) = pointer {
                if !cursor.place(x, y) {
                    return None;
                }
            } else {
                cursor.hide();
            }
            if state.load(Ordering::Acquire) == STARTING { unsafe { DwmFlush(); } }
            let mut slot = VIEW.lock().ok()?;
            if state.load(Ordering::Acquire) == STOP || slot.is_some_and(|v| v.generation > generation) {
                exit = if state.load(Ordering::Acquire) == STOP { "stopped" } else { "newer-projection" };
                break;
            }
            *slot = Some(View {
                serial, pid: target.pid, birth: target.birth,
                generation,
                source: target.handle,
                layout: map,
                pointer: pointer.is_some(),
            });
            last_pointer = pointer;
            drop(slot);
            DIALOGS.lock().unwrap_or_else(|e| e.into_inner()).remember(serial, target);
            if state.compare_exchange(STARTING, SHOWN, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                crate::log::info(&format!(
                    "configuration screen pid={} source={:#x} client={}x{} screen={}x{} scale={:.3}",
                    target.pid,
                    target.handle,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    screen.right - screen.left,
                    screen.bottom - screen.top,
                    map.scale
                ));
            }
        }
        // Respond immediately to WM_DISPLAYCHANGE and a close, even during a fade.
        unsafe {
            MsgWaitForMultipleObjectsEx(0, null(), 8, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
    // A black host survives even when the source HWND is destroyed. It is
    // retired by the watcher after a verified game frame, or by the next
    // projection after its first opaque composition. Never keep a dead image.
    cursor.hide();
    drop(list);
    drop(base);
    if last_alpha == 255 { quit(exit); }
    if last_alpha != 255 || state.load(Ordering::Acquire) == STOP { return Some(()); }
    drop(_published);
    let started = Instant::now();
    let mut last_screen = edges(screen);
    let mut previous_front = null_mut();
    let mut waiting_input = super::launch_input_tick();
    BLACK.fetch_max(generation, Ordering::AcqRel);
    crate::log::info(&format!("configuration black pid={} generation={generation}", target.pid));
    while state.load(Ordering::Acquire) != STOP && active(serial).is_some()
        && !crate::guide::presented() && app_controller::input_desktop_matches()
        && !switch_requested() && started.elapsed() < super::EMPTY_LAUNCH_LIMIT
    {
        if VIEW.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|v| v.generation > generation) {
            unsafe { DwmFlush(); }
            break;
        }
        let front = unsafe { GetForegroundWindow() };
        let pid = window_process(front);
        let same = pid == target.pid && live_process_creation(pid) == Some(target.birth);
        let gone = unsafe { IsWindowVisible(source) == 0 || IsWindowEnabled(source) == 0 }
            || window_process(source) != target.pid;
        let verified_front = renderer.load(Ordering::Acquire) == front as isize && !front.is_null();
        let alive = live_process_creation(target.pid) == Some(target.birth);
        let reused = unsafe { IsWindow(source) != 0 } && window_process(source) != target.pid;
        let release = black_release(reused, alive, gone, verified_front, started.elapsed());
        if let Some(reason) = release {
            crate::log::info(&format!("configuration black ends pid={} generation={generation} reason={reason}", target.pid));
            break;
        }
        if same && front == source && current(serial, target, source) {
            // The same page returned between watcher samples. Rebuild under black.
            let _ = state.compare_exchange(SHOWN, REBUILD, Ordering::AcqRel, Ordering::Acquire);
        }
        let verified = renderer.load(Ordering::Acquire) == front as isize && !front.is_null();
        // The last mouse-up or stick movement often lands on Aster while
        // the launcher exits. Only an unrelated foreground application
        // may claim this input. Explicit switches are handled above.
        if !front.is_null() && !same && !verified && pid != std::process::id() {
            if !gone && (unsafe { IsIconic(source) != 0 } || started.elapsed() > Duration::from_millis(500)) { break; }
            if front != previous_front {
                previous_front = front;
                waiting_input = super::launch_input_tick();
            }
            if super::launch_input_tick() != waiting_input && started.elapsed() > Duration::from_millis(250) { break; }
        }
        if let Some(area) = monitor(host.0).filter(|r| edges(*r) != last_screen) {
            last_screen = edges(area);
            unsafe { SetWindowPos(host.0, HWND_TOPMOST, area.left, area.top, area.right-area.left,
                area.bottom-area.top, SWP_NOACTIVATE | SWP_NOOWNERZORDER); }
        }
        unsafe {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 { DispatchMessageW(&msg); }
            MsgWaitForMultipleObjectsEx(0, null(), 8, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
    let _ = BLACK.compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
    crate::log::info(&format!("configuration release pid={} generation={generation} elapsed_ms={}", target.pid, started.elapsed().as_millis()));
    Some(())
}

// Why the window in front no longer counts as the projected page.
fn current_reason(serial: u64, target: ConfigurationWindow, hwnd: HWND) -> &'static str {
    unsafe {
        if active(serial).is_none() { "launch-ended" }
        else if crate::guide::covers_screen() { "panel" }
        else if IsWindow(hwnd) == 0 { "destroyed" }
        else if window_process(hwnd) != target.pid { "identity" }
        else if GetForegroundWindow() != hwnd {
            if window_process(GetForegroundWindow()) == target.pid { "focus-same-process" } else { "focus-other" }
        }
        else if IsWindowVisible(hwnd) == 0 { "hidden" }
        else if IsIconic(hwnd) != 0 { "minimized" }
        else if IsWindowEnabled(hwnd) == 0 { "disabled" }
        else { "unknown" }
    }
}

// Bounds for the black kept between two pages of the same launcher. The handoff to the game
// (launcher process exits, game window follows) keeps today's limit.
const BLACK_REUSED: Duration = Duration::from_millis(100);
const BLACK_GONE: Duration = Duration::from_millis(5000);
fn black_release(reused: bool, alive: bool, gone: bool, verified_front: bool, elapsed: Duration) -> Option<&'static str> {
    if verified_front { return None; }
    if reused && elapsed >= BLACK_REUSED { return Some("identity"); }
    if alive && gone && elapsed >= BLACK_GONE { return Some("window-gone"); }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alternating_dialogs_are_scoped_to_one_launch() {
        let a = ConfigurationWindow { handle: 10, pid: 20, birth: 30 };
        let b = ConfigurationWindow { handle: 11, ..a };
        let mut history = ProjectedDialogs::default();
        for window in [a, b, b, a, b, a, a, b, a, b] { history.remember(1, window); }
        assert!(history.recent.contains(&Some(a)) && history.recent.contains(&Some(b)));
        assert!(!history.recent.contains(&Some(ConfigurationWindow { birth: 31, ..a })));
        history.remember(2, b);
        assert!(!history.recent.contains(&Some(a)));
    }

    #[test]
    fn black_never_outlives_its_window() {
        let ms = Duration::from_millis;
        assert_eq!(black_release(true, true, true, false, ms(99)), None);
        assert_eq!(black_release(true, true, true, false, ms(100)), Some("identity"));
        assert_eq!(black_release(false, true, true, false, ms(4999)), None);
        assert_eq!(black_release(false, true, true, false, ms(5000)), Some("window-gone"));
        assert_eq!(black_release(false, false, true, false, ms(59000)), None); // launcher exited: the game handoff keeps today's limit
        assert_eq!(black_release(false, false, true, true, ms(59000)), None);
        assert_eq!(black_release(false, true, false, false, ms(59000)), None);
    }
    #[test]
    fn setup_first_frame_retries_are_bounded_and_cancel_immediately() {
        let first = Duration::from_millis(12);
        assert!(retry_initial_frame(STARTING, 1, first));
        assert!(!retry_initial_frame(STARTING, 5, first));
        assert!(!retry_initial_frame(STARTING, 1, Duration::from_millis(96)));
        for state in [STOP, SHOWN, FAILED] {
            assert!(!retry_initial_frame(state, 1, first));
        }
    }
    fn rect([left, top, right, bottom]: [i32; 4]) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn fit_uses_every_pixel_on_the_limiting_axis_without_losing_tabs_or_side_buttons() {
        for [w, h] in [[758, 511], [1895, 1278], [1280, 720], [480, 800], [800, 600]] {
            let client = rect([-1000, 201, -1000 + w, 201 + h]);
            for [sw, sh] in [[3840, 2160], [1536, 864], [3440, 1440], [1080, 1920]] {
                let screen = rect([-sw, -40, 0, sh - 40]);
                let m = Layout::fit(screen, client, None).unwrap();
                let [l, t, r, b] = edges(m.destination(client));
                assert!(l >= 0 && t >= 0 && r <= sw && b <= sh);
                assert!((l == 0 && r == sw) || (t == 0 && b == sh));
                assert!((l + r - sw).abs() <= 1 && (t + b - sh).abs() <= 1);
                for (x, y) in [(-1000, 201), (-1001 + w, 201), (-1001 + w, 200 + h), (-1000, 200 + h)] {
                    let (u, v) = m.point(POINT { x, y }).unwrap();
                    assert!((-sw..0).contains(&u) && (-40..sh - 40).contains(&v));
                }
            }
        }
    }

    #[test]
    fn popup_and_pointer_use_one_scale_even_across_a_negative_origin() {
        let screen = rect([-1920, 0, 0, 1080]);
        let base = rect([-1300, 300, -660, 780]);
        for popup in [
            rect([-1400, 320, -1000, 510]),
            rect([-950, 710, -570, 921]),
            rect([-910, 14, -800, 330]),
        ] {
            let m = Layout::fit(screen, base, Some(popup)).unwrap();
            let d = m.destination(popup);
            for y in popup.top..popup.bottom {
                let (u, v) = m.point(POINT { x: popup.left, y }).unwrap();
                assert!((d.left..d.right).contains(&(u + 1920)) && (d.top..d.bottom).contains(&v));
            }
            assert!(m
                .point(POINT {
                    x: m.bounds.right,
                    y: 400
                })
                .is_none());
        }
        assert!(Layout::fit(screen, RECT::default(), None).is_none());
        assert!(Layout::fit(screen, base, Some(RECT::default())).is_none());
    }
}
