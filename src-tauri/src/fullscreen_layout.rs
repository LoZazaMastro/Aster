//! Keep the borderless shell and its WebView2 viewport on the same physical pixels.
//! Quick settings and full-screen widgets render inside this same webview.
use std::sync::{atomic::{AtomicBool, AtomicU64, Ordering}, OnceLock};
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetClientRect, GetWindowRect, IsIconic, SetWindowPos, SIZE_MAXIMIZED, SIZE_RESTORED, SWP_NOACTIVATE,
            SWP_NOOWNERZORDER, SWP_NOZORDER, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_NCDESTROY, WM_SIZE,
        },
    },
};

static SHELL: OnceLock<AppHandle> = OnceLock::new();
// Keep both messages when Windows sends a resolution change followed by
// a DPI change. An older delayed callback cannot drain a newer burst.
static CHANGE: AtomicU64 = AtomicU64::new(0);
const MODE: u64 = 1;
const DPI: u64 = 2;

fn display_generation(change: &AtomicU64, kind: u64) -> u64 {
    let old = change.try_update(Ordering::Relaxed, Ordering::Relaxed,
        |v| Some(v.wrapping_add(4) | kind)).unwrap();
    old.wrapping_add(4) >> 2
}

fn take_changes(change: &AtomicU64, generation: u64) -> Option<u64> {
    change.try_update(Ordering::Relaxed, Ordering::Relaxed,
        |v| (v >> 2 == generation).then_some(v & !(MODE | DPI))).ok().map(|v| v & (MODE | DPI))
}

#[test]
fn older_display_callbacks_cannot_remove_a_pending_dpi_change() {
    let change = AtomicU64::new(0);
    let first = display_generation(&change, MODE);
    let second = display_generation(&change, DPI);
    assert_eq!(take_changes(&change, first), None);
    assert_eq!(take_changes(&change, second), Some(MODE | DPI));
    assert_eq!(take_changes(&change, second), Some(0));
    let third = display_generation(&change, DPI);
    assert_eq!(take_changes(&change, third), Some(DPI));
}
static REFIT_ON_RESTORE: AtomicBool = AtomicBool::new(false);
const SUBCLASS: usize = 0x41535446;

pub fn install(app: &AppHandle) {
    let Some(window) = app.get_window("main") else { return };
    let Ok(hwnd) = window.hwnd() else { return };
    SHELL.get_or_init(|| app.clone());
    if unsafe { SetWindowSubclass(hwnd.0, Some(display_message), SUBCLASS, 0) } == 0 {
        crate::log::warn("Could not register the fullscreen display listener");
    }
    fit_zoom(app);
}

fn take_deferred_fit(pending: &AtomicBool, message: u32, wparam: WPARAM) -> bool {
    message == WM_SIZE && matches!(wparam as u32, SIZE_RESTORED | SIZE_MAXIMIZED)
        && pending.swap(false, Ordering::Relaxed)
}

unsafe extern "system" fn display_message(
    hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _: usize, _: usize,
) -> LRESULT {
    if message == WM_NCDESTROY {
        RemoveWindowSubclass(hwnd, Some(display_message), SUBCLASS);
    }
    let result = DefSubclassProc(hwnd, message, wparam, lparam);
    let display_change = message == WM_DISPLAYCHANGE || message == WM_DPICHANGED;
    if display_change || take_deferred_fit(&REFIT_ON_RESTORE, message, wparam) {
        // A restore must not supersede a real display change or resize other apps again.
        let generation = if display_change { display_generation(&CHANGE, if message == WM_DPICHANGED { DPI } else { MODE }) }
            else { CHANGE.load(Ordering::Relaxed) >> 2 };
        if display_change {
            use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
            static START: OnceLock<std::time::Instant> = OnceLock::new();
            let elapsed = START.get_or_init(std::time::Instant::now).elapsed().as_millis();
            let mut pid = 0;
            GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
            let name = if message == WM_DPICHANGED { "DPICHANGED" } else { "DISPLAYCHANGE" };
            crate::log::info(&format!("display event {generation}: message={name} tick_ms={elapsed} foreground_pid={pid}"));
        }
        tauri::async_runtime::spawn(async move {
            // Display mode and DPI broadcasts can arrive together. Read the new monitor
            // bounds once Tao has processed the final message and applied its DPI change.
            tokio::time::sleep(std::time::Duration::from_millis(35)).await;
            let changes = if display_change { take_changes(&CHANGE, generation) }
                else { (CHANGE.load(Ordering::Relaxed) >> 2 == generation).then_some(0) };
            if let Some(changes) = changes {
                if let Some(app) = SHELL.get() {
                    if display_change { crate::guide::refresh_panel(app); }
                    refresh(app);
                }
                // Andrea, 10 Dec: the apps and games already open follow the new screen too.
                if display_change {
                    crate::gaming_mode::refit_windows();
                    if changes & MODE != 0 { crate::diagnostics::record_window_event("display-change"); }
                    if changes & DPI != 0 { crate::diagnostics::record_window_event("dpi-change"); }
                }
                if let Some(app) = SHELL.get() {
                    if let Err(error) = crate::site_viewer::refit_youtube_site(app).await {
                        crate::log::warn(&format!("YouTube display refit failed: {error}"));
                    }
                }
            }
        });
    }
    result
}

/// The page is drawn for a viewport of at most 1920 × 1080 CSS pixels: its sizes follow the viewport, but many carry
/// a ceiling in pixels. A 4K or 1440p screen at 100 % scale (a stream's virtual display) gives a larger viewport,
/// where the ceilings cut text and controls to half their share of the screen.
const DESIGN: (f64, f64) = (1920.0, 1080.0);
static ZOOM: AtomicU64 = AtomicU64::new(0);

/// How much the page is magnified so that its viewport never exceeds the design size.
pub(crate) fn zoom_for(width: f64, height: f64, scale: f64) -> f64 {
    if width <= 0.0 || height <= 0.0 || scale <= 0.0 { return 1.0; }
    let zoom = (width / scale / DESIGN.0).min(height / scale / DESIGN.1).max(1.0);
    (zoom * 100.0).round() / 100.0
}

/// Keep the initial layout synchronous. Later display transitions can deliver
/// size and scale in either order. Only debounce zoom, never bounds or input.
static ZOOM_REQUEST: AtomicU64 = AtomicU64::new(0);

fn zoom_sample(app: &AppHandle) -> Option<(u32, u32, f64)> {
    let window = app.get_window("main")?;
    let hwnd = window.hwnd().ok()?.0;
    let mut rect = RECT::default();
    if unsafe { IsIconic(hwnd) != 0 || GetClientRect(hwnd, &mut rect) == 0 } { return None; }
    let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd) };
    if rect.right <= 0 || rect.bottom <= 0 || dpi == 0 { return None; }
    Some((rect.right as u32, rect.bottom as u32, dpi as f64 / 96.0))
}

fn apply_zoom(app: &AppHandle, (width, height, scale): (u32, u32, f64)) {
    let Some(view) = app.get_webview("main") else { return };
    let zoom = zoom_for(width as f64, height as f64, scale);
    if ZOOM.swap(zoom.to_bits(), Ordering::Relaxed) == zoom.to_bits() { return; }
    match view.set_zoom(zoom) {
        Ok(()) => crate::log::info(&format!("page zoom {zoom} for a {width}x{height} window at scale {scale}")),
        Err(error) => { ZOOM.store(0, Ordering::Relaxed); crate::log::warn(&format!("page zoom could not be set: {error}")); }
    }
}

pub fn fit_zoom(app: &AppHandle) {
    // Invalidate a pending change even if the new DPI makes zoom equal to
    // the value already shown, or if the game has minimized the shell.
    let request = ZOOM_REQUEST.fetch_add(1, Ordering::Relaxed) + 1;
    let Some(sample @ (w, h, scale)) = zoom_sample(app) else { return };
    let current = ZOOM.load(Ordering::Relaxed);
    if current == 0 { apply_zoom(app, sample); return; }
    if current == zoom_for(w as f64, h as f64, scale).to_bits() { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(70)).await;
        if ZOOM_REQUEST.load(Ordering::Relaxed) != request { return; }
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(latest) = zoom_sample(&handle) {
                if ZOOM_REQUEST.load(Ordering::Relaxed) == request {
                    apply_zoom(&handle, latest);
                }
            }
        });
    });
}

fn refresh(app: &AppHandle) {
    let Some(window) = app.get_window("main") else { return };
    let fullscreen = window.is_fullscreen().unwrap_or(false);
    let Ok(hwnd) = window.hwnd() else { return };
    unsafe {
        let hwnd = hwnd.0;
        if IsIconic(hwnd) != 0 {
            REFIT_ON_RESTORE.store(true, Ordering::Relaxed);
            // A restore on the UI thread may have raced the first check.
            if IsIconic(hwnd) != 0 { return; }
        }
        REFIT_ON_RESTORE.store(false, Ordering::Relaxed);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) == 0 { return; }
        let fitted = if fullscreen { fit_window(hwnd, info.rcMonitor) } else { None };
        if let Some(size) = fitted {
            if let Some(view) = app.get_webview("main") {
                let _ = view.set_bounds(tauri::Rect { position: PhysicalPosition::new(0, 0).into(), size: size.into() });
            }
        }
        // The numbers behind a screen change (a stream's virtual display, another monitor), next to the page's own
        // "viewport" line: together they tell whether the window, the page or the scale is the one left behind.
        let (mut outer, mut client) = (RECT::default(), RECT::default());
        GetWindowRect(hwnd, &mut outer);
        GetClientRect(hwnd, &mut client);
        let monitor = info.rcMonitor;
        crate::log::info(&format!(
            "display changed: monitor {}x{} at {},{} · window {}x{} at {},{} · client {}x{} · scale {:?} · fullscreen {} · refit {}",
            monitor.right - monitor.left, monitor.bottom - monitor.top, monitor.left, monitor.top,
            outer.right - outer.left, outer.bottom - outer.top, outer.left, outer.top,
            client.right, client.bottom, window.scale_factor().ok(), fullscreen, fitted.is_some()));
    }
    fit_zoom(app);
}

pub(crate) unsafe fn fit_window(hwnd: HWND, bounds: RECT) -> Option<PhysicalSize<u32>> {
    let width = bounds.right.checked_sub(bounds.left)?;
    let height = bounds.bottom.checked_sub(bounds.top)?;
    if width <= 0 || height <= 0 { return None; }
    let mut rect = RECT::default();
    if GetWindowRect(hwnd, &mut rect) == 0 { return None; }
    if (rect.left, rect.top, rect.right, rect.bottom) != (bounds.left, bounds.top, bounds.right, bounds.bottom)
        && SetWindowPos(hwnd, std::ptr::null_mut(), bounds.left, bounds.top, width, height,
            SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOZORDER) == 0 { return None; }
    if GetClientRect(hwnd, &mut rect) == 0 { return None; }
    Some(PhysicalSize::new(rect.right.try_into().ok()?, rect.bottom.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetForegroundWindow, IsWindowVisible, SIZE_MINIMIZED, WS_POPUP,
    };

    #[test]
    fn only_a_restore_after_a_missed_display_change_retries_the_shell() {
        let pending = AtomicBool::new(false);
        assert!(!take_deferred_fit(&pending, WM_SIZE, 0));
        pending.store(true, Ordering::Relaxed);
        assert!(!take_deferred_fit(&pending, WM_SIZE, SIZE_MINIMIZED as usize));
        assert!(!take_deferred_fit(&pending, WM_DPICHANGED, 0));
        assert!(take_deferred_fit(&pending, WM_SIZE, 0));
        assert!(!take_deferred_fit(&pending, WM_SIZE, 0));
        pending.store(true, Ordering::Relaxed);
        assert!(take_deferred_fit(&pending, WM_SIZE, SIZE_MAXIMIZED as usize));
    }

    #[test]
    fn page_zoom_keeps_the_viewport_within_the_design_size() {
        assert_eq!(zoom_for(3840.0, 2160.0, 2.5), 1.0); // a 4K TV at 250 %: 1536 × 864, as designed
        assert_eq!(zoom_for(1920.0, 1080.0, 1.0), 1.0);
        assert_eq!(zoom_for(3840.0, 2160.0, 1.0), 2.0); // a 4K virtual display at 100 %
        assert_eq!(zoom_for(2560.0, 1440.0, 1.0), 1.33);
        assert_eq!(zoom_for(3840.0, 2160.0, 1.5), 1.33);
        assert_eq!(zoom_for(3440.0, 1440.0, 1.0), 1.33); // ultrawide: the height decides
        assert_eq!(zoom_for(0.0, 0.0, 1.0), 1.0);
    }

    #[test]
    fn hidden_fullscreen_surface_tracks_downscale_upscale_and_secondary_origin() {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        unsafe {
            let hwnd = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), WS_POPUP, 0, 0, 3840, 2160,
                std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
            assert!(!hwnd.is_null());
            for (left, top, width, height) in [(0, 0, 1920, 1080), (0, 0, 3840, 2160), (-1920, 120, 1920, 1080)] {
                let physical = fit_window(hwnd, RECT { left, top, right: left + width, bottom: top + height }).unwrap();
                assert_eq!(physical, PhysicalSize::new(width as u32, height as u32));
                let mut rect = RECT::default();
                assert_ne!(GetWindowRect(hwnd, &mut rect), 0);
                assert_eq!((rect.left, rect.top), (left, top));
            }
            assert_eq!(IsWindowVisible(hwnd), 0);
            assert_ne!(GetForegroundWindow(), hwnd);
            DestroyWindow(hwnd);
        }
    }
}
