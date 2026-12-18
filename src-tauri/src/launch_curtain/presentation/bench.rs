//! Exercises the actual host and DWM registration on a desktop that cannot be switched to.
//! No input is generated. PrintWindow is restricted to our own test host.
use super::{Host, Thumbnail};
use std::{ptr::{null, null_mut}, time::Duration};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::{Dwm::DwmFlush, Gdi::{CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC,
        DeleteObject, GetDC, GetPixel, HDC, ReleaseDC, SelectObject, UpdateWindow}},
    System::{StationsAndDesktops::*, Threading::GetCurrentThreadId},
    UI::{HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        Input::KeyboardAndMouse::{GetActiveWindow, GetFocus}, WindowsAndMessaging::*},
};

struct PrivateDesktop {
    original: HDESK,
    test: HDESK,
    dpi: DPI_AWARENESS_CONTEXT,
}

impl PrivateDesktop {
    fn new() -> Self {
        unsafe {
            let thread = GetCurrentThreadId();
            let original = GetThreadDesktop(thread);
            assert!(!original.is_null());
            let name: Vec<_> = format!("AsterPresentation-{}-{thread}\0", std::process::id()).encode_utf16().collect();
            let test = CreateDesktopW(name.as_ptr(), null(), null(), 0,
                DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS, null());
            assert!(!test.is_null());
            let mut private = Self { original, test, dpi: null_mut() };
            assert_ne!(SetThreadDesktop(test), 0);
            let mut actual = [0u16; 128];
            let mut needed = 0;
            assert_ne!(GetUserObjectInformationW(GetThreadDesktop(thread), UOI_NAME, actual.as_mut_ptr().cast(),
                std::mem::size_of_val(&actual) as u32, &mut needed), 0);
            assert_eq!(&actual[..name.len()], name.as_slice());
            private.dpi = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            assert!(!private.dpi.is_null());
            private
        }
    }
}

impl Drop for PrivateDesktop {
    fn drop(&mut self) {
        unsafe {
            if !self.dpi.is_null() { SetThreadDpiAwarenessContext(self.dpi); }
            SetThreadDesktop(self.original);
            CloseDesktop(self.test);
        }
    }
}

struct Source(HWND);
impl Drop for Source {
    fn drop(&mut self) { unsafe { DestroyWindow(self.0); } }
}

fn settle() {
    unsafe {
        let mut msg = MSG::default();
        for _ in 0..5 {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        assert!(DwmFlush() >= 0);
    }
}

// PrintWindow is in the XPS bindings, which Aster does not otherwise need.
#[link(name = "user32")]
extern "system" {
    fn PrintWindow(window: HWND, dc: HDC, flags: u32) -> i32;
}

fn samples(host: &Host) -> [u32; 3] {
    unsafe {
        let mut pid = 0;
        assert_eq!(GetWindowThreadProcessId(host.0, &mut pid), GetCurrentThreadId());
        assert_eq!(pid, std::process::id());
        let dc = GetDC(host.0);
        assert!(!dc.is_null());
        let copy = CreateCompatibleDC(dc);
        let bitmap = CreateCompatibleBitmap(dc, 800, 600);
        ReleaseDC(host.0, dc);
        let mut rgb = None;
        if !copy.is_null() && !bitmap.is_null() {
            let old = SelectObject(copy, bitmap);
            if !old.is_null() {
                if PrintWindow(host.0, copy, PW_RENDERFULLCONTENT) != 0 {
                    // Letterbox, right half of the large image, centre of both images.
                    rgb = Some([GetPixel(copy, 20, 20), GetPixel(copy, 730, 470), GetPixel(copy, 430, 325)]);
                }
                SelectObject(copy, old);
            }
        }
        if !copy.is_null() { DeleteDC(copy); }
        if !bitmap.is_null() { DeleteObject(bitmap); }
        rgb.expect("cannot inspect this test host")
    }
}

#[test]
fn private_desktop_keeps_controls_reachable_behind_live_host() {
    let _desktop = PrivateDesktop::new();
    unsafe {
        const SS_WHITERECT: u32 = 6;
        let source = Source(CreateWindowExW(0, windows_sys::core::w!("STATIC"), null(), WS_POPUP | SS_WHITERECT,
            48, 40, 320, 180, null_mut(), null_mut(), null_mut(), null()));
        assert!(!source.0.is_null());
        let button = CreateWindowExW(0, windows_sys::core::w!("BUTTON"), windows_sys::core::w!("Test"),
            WS_CHILD | WS_VISIBLE, 10, 20, 90, 35, source.0, null_mut(), null_mut(), null());
        assert!(!button.is_null());
        ShowWindow(source.0, SW_SHOWNOACTIVATE);
        UpdateWindow(source.0);
        settle();
        let point = POINT { x: 78, y: 75 };
        assert_eq!(WindowFromPoint(point), button);
        let original = (GetActiveWindow(), GetFocus());
        let screen = RECT { left: 0, top: 0, right: 800, bottom: 600 };
        let host = Host::new(screen).expect("presentation host");
        let handle = host.0;
        let thumbnail = Thumbnail::new(handle, source.0).expect("DWM registration");
        assert!(thumbnail.show(RECT { left: 0, top: 75, right: 800, bottom: 525 }));
        assert!(host.show(255));
        settle();
        let flags = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        assert_eq!(GetWindowLongPtrW(handle, GWL_EXSTYLE) as u32 & flags, flags);
        let (mut alpha, mut mask) = (0, 0);
        assert_ne!(GetLayeredWindowAttributes(handle, null_mut(), &mut alpha, &mut mask), 0);
        assert_eq!((alpha, mask & LWA_ALPHA), (255, LWA_ALPHA));
        let mut bounds = RECT::default();
        assert_ne!(GetWindowRect(handle, &mut bounds), 0);
        assert_eq!([bounds.left, bounds.top, bounds.right, bounds.bottom], [0, 0, 800, 600]);
        assert_ne!(IsWindowVisible(handle), 0);
        assert!(std::iter::successors(Some(source.0), |w| {
            let above = GetWindow(*w, GW_HWNDPREV);
            (!above.is_null()).then_some(above)
        }).take(128).any(|w| w == handle));
        assert_eq!((GetActiveWindow(), GetFocus()), original);
        assert_eq!(WindowFromPoint(point), button);
        let large = samples(&host);
        assert_eq!(large[0], 0);
        assert_ne!(large[1], 0);
        assert_ne!(large[1], u32::MAX);
        assert_eq!(large[1], large[2]);
        assert!(thumbnail.show(RECT { left: 240, top: 210, right: 560, bottom: 390 }));
        settle();
        assert_eq!(samples(&host), [0, 0, large[2]]);
        assert_eq!(WindowFromPoint(point), button);
        assert_eq!((GetActiveWindow(), GetFocus()), original);
        drop(thumbnail);
        drop(host);
        assert_eq!(IsWindow(handle), 0);
        assert_eq!(WindowFromPoint(point), button);
        drop(source);
        assert_eq!(IsWindow(button), 0);
    }
}
