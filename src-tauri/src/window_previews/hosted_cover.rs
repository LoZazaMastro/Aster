// Owned by the dedicated return thread. Drop the preview before destroying its destination.
use super::*;
use std::{mem::size_of, ptr::{null, null_mut}, sync::OnceLock};
use windows_sys::Win32::{
    Graphics::{
        Gdi::{GetMonitorInfoW, GetStockObject, MonitorFromWindow, BLACK_BRUSH, MONITORINFO, MONITOR_DEFAULTTONULL},
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
            IsWindowVisible, PeekMessageW, RegisterClassW, SetLayeredWindowAttributes, SetWindowPos,
            HWND_TOPMOST, LWA_ALPHA, MSG, PM_REMOVE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
            SWP_NOSIZE, SWP_SHOWWINDOW, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
};

struct Host(HWND);
impl Drop for Host {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0); }
    }
}

pub(crate) struct Cover {
    _preview: Preview,
    host: Host,
}

impl Cover {
    pub(crate) fn behind(&self, panel: HWND) -> bool {
        unsafe {
            !panel.is_null() && IsWindowVisible(panel) != 0
                && SetWindowPos(self.host.0, panel, 0, 0, 0, 0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER) != 0
        }
    }

    pub(crate) fn pump(&self) {
        let mut msg = MSG::default();
        unsafe {
            for _ in 0..32 {
                if PeekMessageW(&mut msg, self.host.0, 0, 0, PM_REMOVE) == 0 { break; }
                DispatchMessageW(&msg);
            }
        }
    }
}

pub(crate) fn show(source: isize, aspect: f64, renderer: u32) -> Result<Cover, &'static str> {
    if source == 0 || !aspect.is_finite() || aspect <= 0.0 { return Err("aspect"); }
    let old = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if old.is_null() { return Err("dpi"); }
    let result = prepare(source, aspect, renderer);
    unsafe { SetThreadDpiAwarenessContext(old); }
    result
}

fn prepare(source: isize, aspect: f64, renderer: u32) -> Result<Cover, &'static str> {
    const CLASS: *const u16 = windows_sys::core::w!("Aster.HostedReturn");
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    let frame = source as HWND;
    let current = || unsafe { GetForegroundWindow() == frame && IsWindowVisible(frame) != 0 && IsIconic(frame) == 0 };
    if !current() { return Err("foreground"); }
    // Both the opening and return paths have verified the renderer identity.
    let crop = hosted_crop_for_aspect(source, aspect, Some(renderer)).ok_or("crop")?;
    if crop.x < 0.0 || crop.y < 0.0 || crop.w < 1.0 || crop.h < 1.0 { return Err("bounds"); }
    let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let monitor = MonitorFromWindow(frame, MONITOR_DEFAULTTONULL);
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut m) == 0 { return Err("monitor"); }
        let r = m.rcMonitor;
        let (w, h) = (r.right.checked_sub(r.left).ok_or("width")?, r.bottom.checked_sub(r.top).ok_or("height")?);
        if w <= 0 || h <= 0 { return Err("geometry"); }
        let instance = GetModuleHandleW(null());
        if instance.is_null() || !*REGISTERED.get_or_init(|| RegisterClassW(&WNDCLASSW {
            hInstance: instance, lpszClassName: CLASS, lpfnWndProc: Some(DefWindowProcW),
            hbrBackground: GetStockObject(BLACK_BRUSH) as _, ..Default::default()
        }) != 0) { return Err("class"); }
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS, null(), WS_POPUP, r.left, r.top, w, h, null_mut(), null_mut(), instance, null(),
        );
        if hwnd.is_null() { return Err("create"); }
        let host = Host(hwnd);
        if SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA) == 0 { return Err("alpha"); }
        let bounds = Rect { x: 0.0, y: 0.0, w: w as f64, h: h as f64 };
        let at = fit((crop.w, crop.h), bounds);
        let mut preview = Preview {
            thumbnail: register(hwnd as isize, source).ok_or("register")?, source, explicit_source: true,
            configuration_origin: None, hosted: Some(crop), bounds, client_size: None,
            motion: Motion::still(at, 1.0), leaving: false,
        };
        // Use the same validated, frame-relative crop as the live dashboard.
        // The size of the previous DWM surface can lag the client on restore.
        if !apply(&mut preview, (at, 1.0)) { return Err("apply"); }
        // Compose while invisible. Never raise an empty host on a failed registration.
        if SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0,
            SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOMOVE | SWP_NOSIZE) == 0 { return Err("show"); }
        if DwmFlush() < 0 { return Err("flush"); }
        if !current() || MonitorFromWindow(frame, MONITOR_DEFAULTTONULL) != monitor { return Err("changed"); }
        if SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) == 0 { return Err("reveal"); }
        Ok(Cover { _preview: preview, host })
    }
}
