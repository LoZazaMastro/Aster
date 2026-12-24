//! External presentation for verified windowed game renderers.
//! The real renderer stays in front and receives the pad. DWM only has to composite
//! a stationary black background behind it. No copy of the game or desktop is made.
use std::time::Instant;
use super::{FrameDpi, WindowId};
use std::{
    collections::HashMap, ptr::null_mut, sync::{LazyLock, Mutex, OnceLock, mpsc},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{GetMonitorInfoW, GetStockObject, MonitorFromWindow, BLACK_BRUSH, MONITORINFO, MONITOR_DEFAULTTONULL},
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scale { Auto, Fit, Integer, Own }

fn extent(screen: RECT, original: (i32, i32), mode: Scale) -> Option<RECT> {
    let (w, h) = (screen.right.checked_sub(screen.left)?, screen.bottom.checked_sub(screen.top)?);
    let (x, y) = original;
    if w < 1 || h < 1 || x < 1 || y < 1 { return None; }
    // A game that won't take another size keeps its own picture, without a frame, in the middle of a black screen.
    if mode == Scale::Own {
        if x > w || y > h { return extent(screen, original, Scale::Fit); }
        let (left, top) = (screen.left + (w - x) / 2, screen.top + (h - y) / 2);
        return Some(RECT { left, top, right: left + x, bottom: top + y });
    }
    let factor = (w / x).min(h / y);
    // Prefer a whole multiple only if it fills at least 90% of the limiting
    // dimension. Otherwise keep the original proportions and use the screen.
    if mode == Scale::Auto {
        let almost_full = i64::from(x * factor) * 10 >= i64::from(w) * 9
            || i64::from(y * factor) * 10 >= i64::from(h) * 9;
        let mode = if factor >= 2 && almost_full { Scale::Integer } else { Scale::Fit };
        return extent(screen, original, mode);
    }
    let (width, height) = if mode == Scale::Integer && factor > 0 {
        (x * factor, y * factor)
    } else if i64::from(w) * i64::from(y) <= i64::from(h) * i64::from(x) {
        (w, (i64::from(w) * i64::from(y) / i64::from(x)) as i32)
    } else {
        ((i64::from(h) * i64::from(x) / i64::from(y)) as i32, h)
    };
    if width < 320 || height < 180 { return None; }
    let left = screen.left + (w - width) / 2;
    let top = screen.top + (h - height) / 2;
    Some(RECT { left, top, right: left + width, bottom: top + height })
}

#[derive(Clone, Copy)]
struct View {
    id: WindowId,
    launch: Instant,
    original: (i32, i32),
    mode: Scale,
    matte: isize,
}
static VIEWS: LazyLock<Mutex<HashMap<isize, View>>> = LazyLock::new(Default::default);
const REFRESH: u32 = WM_APP + 37;
const CLASS: *const u16 = windows_sys::core::w!("Aster.Emulator.Background");

fn view(source: HWND) -> Option<View> {
    VIEWS.lock().ok()?.get(&(source as isize)).copied()
}

pub(super) fn target(source: HWND, id: WindowId, screen: RECT) -> Option<RECT> {
    let active = view(source)?;
    if active.id != id { return None; }
    extent(screen, active.original, active.mode)
}

// During handoff the background must actually be visible behind the renderer.
// In the task switcher a hidden background does not invalidate the game's identity.
pub(crate) fn viewport(source: HWND, screen: RECT) -> Option<RECT> {
    let active = view(source)?;
    if WindowId::read(source)? != active.id { return None; }
    let matte = active.matte as HWND;
    unsafe {
        if IsWindow(matte) == 0 || (GetForegroundWindow() == source && !aligned(source, matte, screen)) { return None; }
    }
    extent(screen, active.original, active.mode)
}

pub(crate) fn refresh() {
    if let Some(views) = LazyLock::get(&VIEWS) {
        for active in views.lock().unwrap_or_else(|e| e.into_inner()).values() {
            unsafe { PostMessageW(active.matte as HWND, REFRESH, 0, 0); }
        }
    }
}

/// The game filled the screen by itself: its window is no longer fitted, and the background behind it ends.
pub(super) fn release(source: HWND) {
    let ended = VIEWS.lock().unwrap_or_else(|e| e.into_inner()).remove(&(source as isize));
    if let Some(active) = ended { unsafe { PostMessageW(active.matte as HWND, REFRESH, 0, 0); } }
}

pub(super) fn clear() {
    for (_, active) in VIEWS.lock().unwrap_or_else(|e| e.into_inner()).drain() {
        unsafe { PostMessageW(active.matte as HWND, REFRESH, 0, 0); }
    }
}

// The launch watch can be superseded, cancelled, or time out before handoff.
pub(crate) struct Pending {
    pub(crate) launch: Instant,
    pub(crate) source: Option<isize>,
}

impl Pending {
    pub(crate) fn release(&mut self) {
        if self.source.take().is_some() { end(self.launch); }
    }

    pub(crate) fn delivered(&mut self, source: HWND) {
        if self.source == Some(source as isize) { self.source = None; }
    }
}

impl Drop for Pending {
    fn drop(&mut self) { self.release(); }
}

pub(crate) fn end(launch: Instant) {
    if let Some(views) = LazyLock::get(&VIEWS) {
        views.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, active| {
            if active.launch != launch { return true; }
            unsafe { PostMessageW(active.matte as HWND, REFRESH, 0, 0); }
            false
        });
    }
}

pub(crate) fn prepare(source: HWND, pid: u32, created: u64, mode: Scale, launch: Instant) -> bool {
    let _dpi = FrameDpi::physical();
    let Some(id) = WindowId::read(source) else { return false; };
    let mut client = RECT::default();
    if id.process.pid != pid || id.process.created != created || unsafe {
        GetForegroundWindow() != source || GetClientRect(source, &mut client) == 0
            || !GetMenu(source).is_null() || GetWindowLongPtrW(source, GWL_EXSTYLE) & WS_EX_TOPMOST as isize != 0
    } { return false; }
    let handle = source as isize;
    let original = (client.right, client.bottom);
    if original.0 < 320 || original.1 < 180 { return false; }
    let (tx, rx) = mpsc::sync_channel(0);
    if std::thread::Builder::new().name("game-screen".into()).spawn(move || {
        let _dpi = FrameDpi::physical();
        let source = handle as HWND;
        let Some(matte) = create_matte() else { return; };
        let active = View { id, original, mode, launch, matte: matte as isize };
        if position(source, matte, &active) {
            VIEWS.lock().unwrap_or_else(|e| e.into_inner()).insert(handle, active);
            if tx.send(()).is_ok() {
                let mut msg = MSG::default();
                unsafe {
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        if msg.message == WM_TIMER || msg.message == REFRESH {
                            if !view(source).is_some_and(|v| v.matte == active.matte)
                                || !position(source, matte, &active) { break; }
                        } else { DispatchMessageW(&msg); }
                    }
                }
            }
            let mut views = VIEWS.lock().unwrap_or_else(|e| e.into_inner());
            if views.get(&handle).is_some_and(|v| v.matte == active.matte) { views.remove(&handle); }
        }
        unsafe { DestroyWindow(matte); }
    }).is_err() { return false; }
    rx.recv_timeout(Duration::from_millis(150)).is_ok()
}

unsafe extern "system" fn background_proc(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATEANDEAT as isize,
        WM_CLOSE => { PostQuitMessage(0); 0 }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

fn create_matte() -> Option<HWND> {
    static CLASS_READY: OnceLock<bool> = OnceLock::new();
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        if !*CLASS_READY.get_or_init(|| RegisterClassW(&WNDCLASSW {
            hInstance: instance, lpszClassName: CLASS, lpfnWndProc: Some(background_proc),
            hbrBackground: GetStockObject(BLACK_BRUSH) as _, ..Default::default()
        }) != 0) { return None; }
        let window = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, CLASS,
            std::ptr::null(), WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), instance, std::ptr::null());
        if window.is_null() { return None; }
        if SetTimer(window, 1, 500, None) == 0 { DestroyWindow(window); return None; }
        Some(window)
    }
}

fn aligned(source: HWND, matte: HWND, monitor: RECT) -> bool {
    unsafe {
        let mut rect = RECT::default();
        if IsWindowVisible(matte) == 0 || GetWindowRect(matte, &mut rect) == 0 || edges(rect) != edges(monitor) {
            return false;
        }
        let mut next = GetWindow(source, GW_HWNDNEXT);
        for _ in 0..64 {
            if next == matte { return true; }
            if next.is_null() || IsWindowVisible(next) != 0 { return false; }
            next = GetWindow(next, GW_HWNDNEXT);
        }
        false
    }
}

fn place(source: HWND, matte: HWND, m: RECT) -> bool {
    unsafe {
        SetWindowPos(matte, source, m.left, m.top, m.right - m.left, m.bottom - m.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER) != 0
    }
}

fn position(source: HWND, matte: HWND, active: &View) -> bool {
    unsafe {
        if WindowId::read(source) != Some(active.id) || IsWindow(matte) == 0 { return false; }
        if GetForegroundWindow() != source || IsIconic(source) != 0 || IsWindowVisible(source) == 0 {
            if IsWindowVisible(matte) != 0 { ShowWindow(matte, SW_HIDE); }
            return true;
        }
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let monitor = MonitorFromWindow(source, MONITOR_DEFAULTTONULL);
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
            // A streaming display can disappear while Windows switches topology.
            ShowWindow(matte, SW_HIDE);
            return true;
        }
        let m = info.rcMonitor;
        if extent(m, active.original, active.mode).is_none() { return false; }
        aligned(source, matte, m) || place(source, matte, m)
    }
}

fn edges(rect: RECT) -> [i32; 4] { [rect.left, rect.top, rect.right, rect.bottom] }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_windows_on_private_desktop_keep_the_renderer_above_the_matte() {
        use windows_sys::Win32::System::{StationsAndDesktops::*, Threading::GetCurrentThreadId};
        unsafe {
            let before = GetThreadDesktop(GetCurrentThreadId());
            let name: Vec<u16> = format!("AsterMatteTest-{}\0", std::process::id()).encode_utf16().collect();
            let desk = CreateDesktopW(name.as_ptr(), std::ptr::null(), std::ptr::null(), 0,
                DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS, std::ptr::null());
            assert!(!desk.is_null());
            assert_ne!(SetThreadDesktop(desk), 0);
            let source = CreateWindowExW(0, windows_sys::core::w!("STATIC"), std::ptr::null(), WS_POPUP,
                100, 100, 640, 480, null_mut(), null_mut(), null_mut(), std::ptr::null());
            assert!(!source.is_null());
            ShowWindow(source, SW_SHOWNOACTIVATE);
            let matte = create_matte().unwrap();
            let id = WindowId::read(source).unwrap();
            let launch = Instant::now();
            let mut pending = Pending {launch, source: Some(source as isize)};
            let active = View { id, original: (640, 480), mode: Scale::Integer, launch, matte: matte as isize };
            VIEWS.lock().unwrap().insert(source as isize, active);
            for (w, h) in [(1280,720), (3840,2160), (1920,1080)] {
                let m = RECT {left:0, top:0, right:w, bottom:h};
                assert!(!aligned(source, matte, m));
                assert!(place(source, matte, m));
                assert!(aligned(source, matte, m));
                assert_ne!(GetWindowLongPtrW(matte, GWL_EXSTYLE) & WS_EX_NOACTIVATE as isize, 0);
                let frame = target(source, id, m).unwrap();
                assert_eq!(edges(viewport(source,m).unwrap()), edges(frame));
                assert_eq!((frame.right - frame.left) % 640, 0);
            }
            end(launch + Duration::from_secs(1));
            assert!(view(source).is_some());
            pending.delivered(source);
            drop(pending);
            assert!(view(source).is_some());
            end(launch);
            assert!(view(source).is_none());
            VIEWS.lock().unwrap().insert(source as isize, active);
            drop(Pending { launch, source: Some(source as isize) });
            assert!(view(source).is_none());
            DestroyWindow(matte);
            DestroyWindow(source);
            assert_ne!(SetThreadDesktop(before), 0);
            CloseDesktop(desk);
        }
    }

    #[test]
    fn fit_keeps_aspect_across_stream_changes_and_negative_origins() {
        let tv = RECT { left: -3840, top: -50, right: 0, bottom: 2110 };
        assert_eq!(edges(extent(tv, (640, 480), Scale::Fit).unwrap()), [-3360, -50, -480, 2110]);
        assert_eq!(edges(extent(tv, (640, 480), Scale::Integer).unwrap()), [-3200, 70, -640, 1990]);
        let hd = RECT { left: 0, top: 0, right: 1280, bottom: 720 };
        assert_eq!(edges(extent(hd, (1920, 1440), Scale::Integer).unwrap()), [160, 0, 1120, 720]);
        assert_eq!(edges(extent(hd, (640, 360), Scale::Integer).unwrap()), edges(hd));
        assert!(extent(hd, (0, 200), Scale::Fit).is_none());
        // A game with a fixed size keeps it, centred.
        assert_eq!(edges(extent(tv, (1030, 1035), Scale::Own).unwrap()), [-2435, 512, -1405, 1547]);
        assert_eq!(edges(extent(hd, (1920, 1440), Scale::Own).unwrap()), [160, 0, 1120, 720]);
        assert!(extent(RECT::default(), (640, 480), Scale::Integer).is_none());
    }
    #[test]
    fn automatic_scale_rechecks_coverage_when_the_tv_changes() {
        let tv = RECT { left:0, top:0, right:3840, bottom:2160 };
        let hd = RECT { left:0, top:0, right:1920, bottom:1080 };
        // Leave integer scaling to the renderer when it would waste screen space.
        let small = (640, 450);
        assert_eq!(edges(extent(tv, small, Scale::Auto).unwrap()), edges(extent(tv, small, Scale::Fit).unwrap()));
        assert_eq!(edges(extent(tv, (640,500), Scale::Auto).unwrap()), [640,80,3200,2080]);
        assert_eq!(edges(extent(hd, (640,480), Scale::Auto).unwrap()), [240,0,1680,1080]);
        assert_eq!(edges(extent(hd, (1920,1440), Scale::Auto).unwrap()), [240,0,1680,1080]);
    }

    #[test]
    fn repeated_display_changes_use_the_original_client_size() {
        let source = (854, 480);
        for w in [960, 1280, 1920, 3840, 1280, 3840] {
            let m = RECT { left: 0, top: 0, right: w, bottom: w * 9 / 16 };
            let r = extent(m, source, Scale::Integer).unwrap();
            assert_eq!(r.right - r.left, w / 854 * 854);
            assert!((r.left - (w - r.right)).abs() <= 1);
            assert!((r.top - (m.bottom - r.bottom)).abs() <= 1);
        }
    }
}

