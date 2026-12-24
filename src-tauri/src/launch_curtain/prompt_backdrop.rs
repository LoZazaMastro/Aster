//! Andrea, 21 Dec (Need for Speed Heat, Mirror's Edge): Steam's notice before an EA game appeared on its own
//! over the launch, and when it closed the game's empty window and the loading cursor showed before the
//! finestra d'avvio came back. He wants it like a console dialog: Steam's window centred over an opaque black
//! layer that belongs to Aster, driven by the pad; when it closes the black layer fades back to the finestra
//! d'avvio, which stays on screen underneath the whole time.
//!
//! The layer is a plain black window on its own thread (it must answer Windows while it is shown). It never
//! takes focus; clicks on it go nowhere. Steam's window is put just above it while the question is open and
//! goes back to an ordinary window when the layer leaves.
//!
//! The same day he asked for it under every window that is not the game and still has to be seen: a launcher,
//! a configurator, any prompt. After «Play» in a launcher the black fades to the finestra d'avvio, which covers
//! the wait until the game's own window.

use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    GetMonitorInfoW, GetStockObject, MonitorFromWindow, ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO,
    BITMAPINFOHEADER, BLACK_BRUSH, COLORONCOLOR, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTONEAREST, SRCCOPY};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The fade from black back to the finestra d'avvio.
const FADE: Duration = Duration::from_millis(220);
/// How often Steam's window is put back above the layer if Steam reordered it.
const REASSERT: Duration = Duration::from_millis(500);
/// How often a window that shows nothing is looked at and asked to draw again, and how many times.
const LOOK: Duration = Duration::from_millis(450);
const WAKE_LIMIT: u32 = 8;

pub(super) struct Backdrop {
    hwnd: isize,
    dialog: isize,
    /// The window the layer sits under: the dialog, or the page it belongs to.
    anchor: isize,
    lifted: Option<Instant>,
    /// What the layer is under, for the log.
    subject: &'static str,
    fade: bool,
    waking: Waking,
}

/// Batman: Arkham City, 23 Dec: Steam's window with the agreement was up, over the black layer, and drew nothing
/// until something else moved it: a program that was covered when it opened can go on believing nobody sees it.
#[derive(Default)]
struct Waking { window: isize, looked: Option<Instant>, tries: u32, drawn: bool }

/// Whether a picture of a window has something in it: a share of its points, so a line of text drawn over it by
/// someone else is not taken for its own page.
fn something_drawn(pixels: &[u32]) -> bool {
    let lit = pixels.iter().filter(|&&pixel| (pixel & 0xff).max(pixel >> 8 & 0xff).max(pixel >> 16 & 0xff) > 6).count();
    lit * 100 >= pixels.len() * 8
}

/// What is on the screen where this window is, a few points of it. None when Windows does not say.
fn glance(area: RECT) -> Option<Vec<u32>> {
    const W: i32 = 48;
    const H: i32 = 27;
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        if screen.is_null() { return None; }
        let memory = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, W, H);
        let mut pixels = vec![0u32; (W * H) as usize];
        let mut read = false;
        if !memory.is_null() && !bitmap.is_null() {
            let before = SelectObject(memory, bitmap as _);
            SetStretchBltMode(memory, COLORONCOLOR as _);
            let copied = StretchBlt(memory, 0, 0, W, H, screen, area.left, area.top, area.right - area.left, area.bottom - area.top, SRCCOPY) != 0;
            SelectObject(memory, before);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: W, biHeight: -H,
                biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
            read = copied && GetDIBits(memory, bitmap, 0, H as u32, pixels.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS) == H;
        }
        if !bitmap.is_null() { DeleteObject(bitmap as _); }
        if !memory.is_null() { DeleteDC(memory); }
        ReleaseDC(std::ptr::null_mut(), screen);
        read.then_some(pixels)
    }
}

/// Makes a window draw its page again. Two pixels less and back is a change of size its program can't ignore;
/// once, half way, it is put away and brought back.
fn draw_again(window: isize, put_away: bool) {
    std::thread::spawn(move || unsafe {
        let hwnd = window as HWND;
        if put_away {
            let zoomed = IsZoomed(hwnd) != 0;
            ShowWindowAsync(hwnd, SW_SHOWMINNOACTIVE);
            std::thread::sleep(Duration::from_millis(120));
            ShowWindowAsync(hwnd, if zoomed { SW_SHOWMAXIMIZED } else { SW_RESTORE });
            return;
        }
        let mut area = RECT::default();
        if GetWindowRect(hwnd, &mut area) == 0 { return; }
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        const KEEP: u32 = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, width, height - 2, KEEP);
        std::thread::sleep(Duration::from_millis(90));
        SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, width, height, KEEP);
    });
}

/// Where a window of this size goes to be centred on the screen, or None when it does not fit.
pub(super) fn centred(window: RECT, screen: RECT) -> Option<(i32, i32)> {
    let (w, h) = (window.right - window.left, window.bottom - window.top);
    let (sw, sh) = (screen.right - screen.left, screen.bottom - screen.top);
    if w <= 0 || h <= 0 || w > sw || h > sh { return None; }
    Some((screen.left + (sw - w) / 2, screen.top + (sh - h) / 2))
}

/// Whether this window can be shown whole, at its own size, on the monitor of Aster's window.
pub(super) fn fits_beside(main: HWND, dialog: HWND) -> bool {
    let mut frame = RECT::default();
    let read = unsafe {
        IsZoomed(dialog) == 0 && MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST) == MonitorFromWindow(dialog, MONITOR_DEFAULTTONEAREST)
            && GetWindowRect(dialog, &mut frame) != 0
    };
    read && monitor_of(main).is_some_and(|screen| centred(frame, screen).is_some())
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        // Never activated by a click: the pad and Steam's window keep the focus.
        WM_MOUSEACTIVATE => MA_NOACTIVATEANDEAT as LRESULT,
        WM_DESTROY => { PostQuitMessage(0); 0 }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

fn monitor_of(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        (GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) != 0).then_some(info.rcMonitor)
    }
}

/// The page a dialog belongs to: the last visible window up its chain of owners, in the same process. The layer
/// goes under that page, so a message box never blacks out the launcher that asked the question.
fn page_of(dialog: HWND) -> HWND {
    let pid = super::window_process(dialog);
    let mut page = dialog;
    for _ in 0..8 {
        let owner = unsafe { GetWindow(page, GW_OWNER) };
        if owner.is_null() || super::window_process(owner) != pid || unsafe { IsWindowVisible(owner) == 0 || IsIconic(owner) != 0 } { break; }
        page = owner;
    }
    page
}

/// Whether a window is above another one on the screen.
fn is_above(upper: HWND, lower: HWND) -> bool {
    let mut current = lower;
    for _ in 0..512 {
        current = unsafe { GetWindow(current, GW_HWNDPREV) };
        if current.is_null() { return false; }
        if current == upper { return true; }
    }
    false
}

impl Backdrop {
    /// Makes the black layer for the monitor of Aster's window. It is seen from the first `present`, already
    /// under its window, so the black never covers the question.
    pub(super) fn show(main: HWND, subject: &'static str) -> Option<Self> {
        let area = monitor_of(main)?;
        let (send, receive) = std::sync::mpsc::sync_channel::<isize>(1);
        std::thread::Builder::new().name("Aster prompt backdrop".into()).spawn(move || unsafe {
            const CLASS: *const u16 = windows_sys::core::w!("Aster.PromptBackdrop");
            let instance = GetModuleHandleW(std::ptr::null());
            let class = WNDCLASSW { hInstance: instance, lpszClassName: CLASS, lpfnWndProc: Some(procedure),
                hbrBackground: GetStockObject(BLACK_BRUSH) as _, hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                ..std::mem::zeroed() };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                CLASS, std::ptr::null(), WS_POPUP, area.left, area.top, area.right - area.left, area.bottom - area.top,
                std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null());
            let _ = send.send(hwnd as isize);
            if hwnd.is_null() { return; }
            SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }).ok()?;
        let hwnd = receive.recv_timeout(Duration::from_secs(2)).ok().filter(|&hwnd| hwnd != 0)?;
        crate::log::info(&format!("launch: {subject} shown over a black layer"));
        Some(Self { hwnd, dialog: 0, anchor: 0, lifted: None, subject, fade: true, waking: Waking::default() })
    }

    /// The window above the layer, centred the first time it is seen. Called on every pass while it is open: it
    /// only acts for a new window or when its program may have reordered its own.
    pub(super) fn present(&mut self, dialog: HWND) { self.place(dialog, true) }

    /// Steam's window is in front: it has to show something. While what is on the screen there is only black, its
    /// program is asked to draw again.
    pub(super) fn wake(&mut self, dialog: HWND) {
        let waking = &mut self.waking;
        if waking.window != dialog as isize { *waking = Waking { window: dialog as isize, looked: Some(Instant::now()), ..Waking::default() }; }
        if waking.drawn || waking.tries >= WAKE_LIMIT || waking.looked.is_some_and(|at| at.elapsed() < LOOK) { return; }
        waking.looked = Some(Instant::now());
        let mut area = RECT::default();
        if unsafe { GetWindowRect(dialog, &mut area) } == 0 { return; }
        let Some(pixels) = glance(area) else { return };
        if something_drawn(&pixels) {
            waking.drawn = true;
            if waking.tries > 0 { crate::log::info(&format!("launch: {} was black, drawn after {} requests", self.subject, waking.tries)); }
            return;
        }
        waking.tries += 1;
        draw_again(waking.window, waking.tries == WAKE_LIMIT / 2);
        if waking.tries == WAKE_LIMIT { crate::log::warn(&format!("launch: {} still black after {} requests", self.subject, waking.tries)); }
    }

    /// The layer just under a page that already has its own full-screen presentation (presentation.rs): the page
    /// keeps its place and stays an ordinary window.
    pub(super) fn under(&mut self, dialog: HWND) { self.place(dialog, false) }

    fn place(&mut self, dialog: HWND, raise: bool) {
        let new_window = self.dialog != dialog as isize;
        if !new_window && self.lifted.is_some_and(|at| at.elapsed() < REASSERT) { return; }
        let layer = self.hwnd as HWND;
        let page = page_of(dialog);
        if !new_window && page as isize == self.anchor && unsafe { IsWindowVisible(layer) != 0 } && is_above(page, layer) {
            self.lifted = Some(Instant::now());
            return;
        }
        unsafe {
            let mut position = None;
            if new_window && raise && IsZoomed(dialog) == 0 {
                let mut frame = RECT::default();
                if GetWindowRect(dialog, &mut frame) != 0 {
                    position = monitor_of(self.hwnd as HWND).and_then(|screen| centred(frame, screen));
                }
            }
            let (x, y) = position.unwrap_or((0, 0));
            let mut flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            if position.is_none() { flags |= SWP_NOMOVE; }
            // The window first, then the layer directly under it: the black is never above the question, not even
            // for a frame. A window Aster may not raise (another integrity level) keeps its place, and the layer
            // follows it there.
            if raise {
                if page != dialog { SetWindowPos(page, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); }
                SetWindowPos(dialog, HWND_TOPMOST, x, y, 0, 0, flags);
            }
            const PLACE: u32 = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            if SetWindowPos(layer, page, 0, 0, 0, 0, PLACE) == 0 && raise
                && GetWindowLongPtrW(page, GWL_EXSTYLE) & WS_EX_TOPMOST as isize != 0 {
                SetWindowPos(layer, HWND_TOPMOST, 0, 0, 0, 0, PLACE);
                SetWindowPos(page, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        let (previous, anchor) = (self.dialog, self.anchor);
        self.dialog = dialog as isize;
        self.anchor = page as isize;
        for old in [previous, anchor] {
            if old != 0 && old != self.dialog && old != self.anchor { unsafe { release(old as HWND) }; }
        }
        self.lifted = Some(Instant::now());
    }

    /// While Aster reads or answers the question itself, the layer stays above the finestra d'avvio and
    /// Steam's window goes back under it.
    pub(super) fn cover(&mut self) {
        self.let_go();
        unsafe { SetWindowPos(self.hwnd as HWND, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW); }
        self.lifted = None;
    }

    /// The window becomes an ordinary one again, together with the page it belongs to.
    fn let_go(&mut self) {
        for held in [std::mem::take(&mut self.dialog), std::mem::take(&mut self.anchor)] {
            if held != 0 { unsafe { release(held as HWND) }; }
        }
    }

    /// The player went to another window: the layer leaves at once, without a fade over what they opened.
    pub(super) fn leave(mut self) { self.fade = false; }

    pub(super) fn handle(&self) -> HWND { self.hwnd as HWND }
}

/// A raised window becomes an ordinary window again, where it is.
unsafe fn release(dialog: HWND) {
    if IsWindow(dialog) != 0 && GetWindowLongPtrW(dialog, GWL_EXSTYLE) & WS_EX_TOPMOST as isize != 0 {
        SetWindowPos(dialog, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        unsafe {
            self.let_go();
            let hwnd = self.hwnd as HWND;
            let steps = 8u32;
            for step in (0..steps).rev().filter(|_| self.fade && IsWindowVisible(hwnd) != 0) {
                std::thread::sleep(FADE / steps);
                SetLayeredWindowAttributes(hwnd, 0, (255 * step / steps) as u8, LWA_ALPHA);
            }
            ShowWindow(hwnd, SW_HIDE);
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        crate::log::info(&format!("launch: {} closed, the black layer gave way (faded={})", self.subject, self.fade));
    }
}

#[test]
fn a_black_window_is_told_from_one_with_a_page() {
    assert!(!something_drawn(&[0; 1296]));
    // Steam's dark background, and a line of text drawn by someone else over a black window.
    assert!(something_drawn(&[0x00171a21; 1296]));
    let mut line = [0u32; 1296];
    line[..48].fill(0x00ffffff);
    assert!(!something_drawn(&line));
}

#[test]
fn a_steam_window_is_centred_only_when_it_fits() {
    let screen = RECT { left: 0, top: 0, right: 3840, bottom: 2160 };
    let dialog = RECT { left: 100, top: 50, right: 1100, bottom: 650 };
    assert_eq!(centred(dialog, screen), Some((1420, 780)));
    let second = RECT { left: 3840, top: 0, right: 5760, bottom: 1080 };
    assert_eq!(centred(dialog, second), Some((4300, 240)));
    assert_eq!(centred(RECT { left: 0, top: 0, right: 4000, bottom: 600 }, screen), None);
    assert_eq!(centred(RECT::default(), screen), None);
}
