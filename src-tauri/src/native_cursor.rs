//! Aster's pointer as the native fallback cursor of Aster's own windows.
//!
//! The WebView draws the pointer from CSS (`html, html *` in styles.css). Wherever Aster's own
//! HWNDs decide the cursor instead (the Tao window and WRY's container while the page is not
//! painted yet, during navigation or a reload), Tao would set the Windows arrow, which Windows also
//! turns into the "app starting" arrow. Those windows answer WM_SETCURSOR with the same design
//! drawn natively. Windows of other processes (the WebView2 renderer) keep their own cursor, so
//! CSS cursors such as the gamepad's `cursor: none` stay in charge. Outside Aster, a guarded
//! temporary cursor scheme follows the game in the foreground and is restored on exit.
#![cfg_attr(not(windows), allow(dead_code))]

/// The CSS pointer (styles.css) rasterised at `size`×`size` (32 at 96 DPI), straight-alpha BGRA
/// rows top-down: black dot r=3.125 with a white 0.75 stroke and a #245be7 55% drop shadow
/// (dx .35, dy .7, σ 1.25), all in the SVG's 32-unit space.
pub(crate) fn pointer_pixels(size: usize) -> Vec<u32> {
    let scale = size as f64 / 32.0;
    let centre = 16.0 * scale;
    let (inner, outer) = ((3.125 - 0.375) * scale, (3.125 + 0.375) * scale);
    const GRID: usize = 4;
    let coverage = |x: usize, y: usize, dx: f64, dy: f64, limit: f64| -> f64 {
        let mut inside = 0;
        for sy in 0..GRID {
            for sx in 0..GRID {
                let px = x as f64 + (sx as f64 + 0.5) / GRID as f64 - centre - dx;
                let py = y as f64 + (sy as f64 + 0.5) / GRID as f64 - centre - dy;
                if px * px + py * py <= limit * limit { inside += 1; }
            }
        }
        inside as f64 / (GRID * GRID) as f64
    };
    // Shadow: the whole dot's silhouette, offset, then a separable Gaussian blur.
    let sigma = 1.25 * scale;
    let radius = (sigma * 3.0).ceil() as isize;
    let kernel: Vec<f64> = (-radius..=radius).map(|i| (-(i * i) as f64 / (2.0 * sigma * sigma)).exp()).collect();
    let total: f64 = kernel.iter().sum();
    let silhouette: Vec<f64> = (0..size * size).map(|i| coverage(i % size, i / size, 0.35 * scale, 0.7 * scale, outer)).collect();
    let blur = |source: &[f64], horizontal: bool| -> Vec<f64> {
        (0..size * size).map(|i| {
            let (x, y) = ((i % size) as isize, (i / size) as isize);
            kernel.iter().enumerate().map(|(k, weight)| {
                let offset = k as isize - radius;
                let (sx, sy) = if horizontal { (x + offset, y) } else { (x, y + offset) };
                if sx < 0 || sy < 0 || sx >= size as isize || sy >= size as isize { 0.0 }
                else { source[sy as usize * size + sx as usize] * weight }
            }).sum::<f64>() / total
        }).collect()
    };
    let shadow = blur(&blur(&silhouette, true), false);
    (0..size * size).map(|i| {
        let (x, y) = (i % size, i / size);
        let fill = coverage(x, y, 0.0, 0.0, inner);
        let ring = coverage(x, y, 0.0, 0.0, outer) - fill;
        // Back to front, straight alpha: shadow, white stroke, black fill.
        let mut colour = [0x24 as f64, 0x5b as f64, 0xe7 as f64];
        let mut alpha = 0.55 * shadow[i];
        for (top, layer) in [(255.0, ring), (0.0, fill)] {
            let out = layer + alpha * (1.0 - layer);
            if out > 0.0 {
                for channel in &mut colour { *channel = (top * layer + *channel * alpha * (1.0 - layer)) / out; }
            }
            alpha = out;
        }
        let byte = |value: f64| value.round().clamp(0.0, 255.0) as u32;
        byte(alpha * 255.0) << 24 | byte(colour[0]) << 16 | byte(colour[1]) << 8 | byte(colour[2])
    }).collect()
}

/// Cursor edge in pixels for a window DPI: the CSS cursor is 32 CSS px.
pub(crate) fn pointer_size(dpi: u32) -> usize {
    ((32 * dpi.max(96) + 48) / 96).clamp(32, 256) as usize
}

#[cfg(windows)]
mod win {
    use std::sync::{atomic::{AtomicU8, AtomicUsize, Ordering}, Mutex};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::{CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS},
        System::Threading::GetCurrentProcessId,
        UI::{
            HiDpi::GetDpiForWindow,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                CreateIconIndirect, GetClassLongPtrW, GetWindowThreadProcessId, SetClassLongPtrW, SetCursor,
                GCLP_HCURSOR, HCURSOR, HTCLIENT, ICONINFO, WM_NCDESTROY, WM_SETCURSOR,
            },
        },
    };

    const SUBCLASS: usize = 0x4153_4355; // "ASCU"
    /// One cursor per pixel size, kept for the life of the process (never destroyed while in use).
    static CURSORS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

    fn colour_bitmap(size: usize, pixels: &[u32]) -> windows_sys::Win32::Graphics::Gdi::HBITMAP {
        assert_eq!(pixels.len(), size * size);
        unsafe {
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32, biHeight: -(size as i32), biPlanes: 1, biBitCount: 32,
                biCompression: BI_RGB, ..std::mem::zeroed() };
            let mut bits = std::ptr::null_mut();
            let colour = CreateDIBSection(std::ptr::null_mut(), &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if colour.is_null() { return colour; }
            if bits.is_null() { DeleteObject(colour); return std::ptr::null_mut(); }
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
            colour
        }
    }

    fn cursor(size: usize) -> HCURSOR {
        let mut cache = CURSORS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, cursor)) = cache.iter().find(|(edge, _)| *edge == size) { return *cursor as HCURSOR; }
        let colour = colour_bitmap(size, &super::pointer_pixels(size));
        if colour.is_null() { return std::ptr::null_mut(); }
        let cursor = unsafe {
            // All-zero AND mask: the colour bitmap's alpha decides.
            let mask_bits = vec![0u8; size.div_ceil(16) * 2 * size];
            let mask = CreateBitmap(size as i32, size as i32, 1, 1, mask_bits.as_ptr().cast());
            let hotspot = (size / 2) as u32;
            let icon = ICONINFO { fIcon: 0, xHotspot: hotspot, yHotspot: hotspot, hbmMask: mask, hbmColor: colour };
            let cursor = CreateIconIndirect(&icon);
            DeleteObject(colour);
            DeleteObject(mask);
            cursor
        };
        if cursor.is_null() { crate::log::warn("Native cursor: CreateIconIndirect failed"); }
        else { cache.push((size, cursor as usize)); }
        cursor
    }

    fn owned(hwnd: HWND) -> bool {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        pid != 0 && pid == unsafe { GetCurrentProcessId() }
    }

    // UpdateLayeredWindow expects premultiplied BGRA, not CreateIconIndirect's straight alpha.
    fn premultiply(pixel: u32) -> u32 {
        let alpha = pixel >> 24;
        let channel = |shift: u32| ((((pixel >> shift) & 255) * alpha + 127) / 255) << shift;
        (alpha << 24) | channel(16) | channel(8) | channel(0)
    }

    /// Upload once. The window manager keeps a copy, so there is no per-frame DIB or DC.
    unsafe fn upload_pointer(hwnd: HWND, size: usize) -> bool {
        use windows_sys::Win32::{
            Foundation::{POINT, SIZE},
            Graphics::Gdi::{CreateCompatibleDC, DeleteDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION},
            UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA},
        };
        let mut pixels = super::pointer_pixels(size);
        for pixel in &mut pixels { *pixel = premultiply(*pixel); }
        let bitmap = colour_bitmap(size, &pixels);
        if bitmap.is_null() { return false; }
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() { DeleteObject(bitmap); return false; }
        let previous = SelectObject(dc, bitmap);
        let mut ok = false;
        if !previous.is_null() && previous as isize != -1 {
            let extent = SIZE { cx: size as i32, cy: size as i32 };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0,
                SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            ok = UpdateLayeredWindow(hwnd, std::ptr::null_mut(), std::ptr::null(), &extent,
                dc, &POINT::default(), 0, &blend, ULW_ALPHA) != 0;
            SelectObject(dc, previous);
        }
        DeleteDC(dc);
        DeleteObject(bitmap);
        ok
    }

    /// Check once before opening a projection. The normal pointer watcher owns all
    /// scheme changes, including retries, restoration and crash recovery.
    fn can_project() -> bool {
        let Ok(retry) = POINTER_CHANGE.try_lock() else { return false; };
        SYSTEM_POINTER.load(Ordering::Acquire) != RESTORE_PENDING
            && retry.is_none_or(|until| Instant::now() >= until)
            && crate::app_controller::input_desktop_matches() && !blank_cursor().is_null() && guard()
    }

    /// A click-through sprite owned and destroyed on the projection thread. Moving
    /// it never moves the physical pointer from the configuration window's controls.
    pub(crate) struct ProjectedCursor {
        hwnd: HWND,
        hotspot: i32,
        position: Option<(i32, i32)>,
    }

    // Neither a pending projection nor a stale launch flag can hide the real pointer.
    static VISIBLE_PROJECTION: AtomicUsize = AtomicUsize::new(0);

    impl ProjectedCursor {
        pub(crate) fn new(dpi: u32) -> Option<Self> {
            use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WS_POPUP,
                WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT};
            if !can_project() { return None; }
            let size = super::pointer_size(dpi.min(768));
            let hwnd = unsafe { CreateWindowExW(WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST | WS_EX_TRANSPARENT, windows_sys::core::w!("STATIC"), std::ptr::null(),
                WS_POPUP, 0, 0, size as i32, size as i32, std::ptr::null_mut(), std::ptr::null_mut(),
                std::ptr::null_mut(), std::ptr::null()) };
            if hwnd.is_null() { return None; }
            let cursor = Self { hwnd, hotspot: (size / 2) as i32, position: None };
            unsafe { upload_pointer(hwnd, size) }.then_some(cursor)
        }

        pub(crate) fn place(&mut self, x: i32, y: i32) -> bool {
            use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SetWindowPos,
                HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW};
            let failed = POINTER_CHANGE.try_lock().is_ok_and(|retry| retry.is_some_and(|until| Instant::now() < until));
            let ready = !failed && SYSTEM_POINTER.load(Ordering::Acquire) != RESTORE_PENDING
                && crate::app_controller::input_desktop_matches();
            if ready && unsafe {
                (self.position == Some((x, y)) || SetWindowPos(self.hwnd, HWND_TOPMOST,
                    x.saturating_sub(self.hotspot), y.saturating_sub(self.hotspot), 0, 0,
                    SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSIZE | SWP_SHOWWINDOW) != 0)
                    && IsWindowVisible(self.hwnd) != 0
            } {
                if self.position.is_none() { VISIBLE_PROJECTION.store(self.hwnd as usize, Ordering::Release); }
                self.position = Some((x, y));
                return true;
            }
            self.hide();
            false
        }

        pub(crate) fn hide(&mut self) {
            use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
            if self.position.take().is_none() { return; }
            let _ = VISIBLE_PROJECTION.compare_exchange(self.hwnd as usize, 0, Ordering::AcqRel, Ordering::Acquire);
            unsafe { ShowWindow(self.hwnd, SW_HIDE); }
        }
    }

    impl Drop for ProjectedCursor {
        fn drop(&mut self) {
            self.hide();
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(self.hwnd); }
        }
    }

    const WINDOWS_POINTER: u8 = 0;
    const ASTER_POINTER: u8 = 1;
    const HIDDEN_POINTER: u8 = 2;
    const RESTORE_PENDING: u8 = 3;
    static SYSTEM_POINTER: AtomicU8 = AtomicU8::new(WINDOWS_POINTER);
    static POINTER_CHANGE: Mutex<Option<Instant>> = Mutex::new(None);
    const RETRY_AFTER: Duration = Duration::from_millis(350);
    /// OCR_NORMAL, OCR_IBEAM, OCR_WAIT, OCR_HAND, OCR_APPSTARTING: the pointers a program shows by default.
    const SYSTEM_POINTERS: [u32; 5] = [32512, 32513, 32514, 32649, 32650];

    fn blank_cursor() -> HCURSOR {
        use windows_sys::Win32::UI::WindowsAndMessaging::CreateCursor;
        static BLANK: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        if let Some(&cursor) = BLANK.get() { return cursor as HCURSOR; }
        let keep = [0xffu8; 128];
        let no_invert = [0u8; 128];
        let cursor = unsafe { CreateCursor(std::ptr::null_mut(), 0, 0, 32, 32, keep.as_ptr().cast(), no_invert.as_ptr().cast()) };
        if !cursor.is_null() && BLANK.set(cursor as usize).is_err() {
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DestroyCursor(cursor); }
            return *BLANK.get().unwrap() as HCURSOR;
        }
        cursor
    }

    fn apply_or_restore(scheme: u8, replace: impl FnMut(u32) -> bool, restore: impl FnOnce() -> bool) -> u8 {
        if scheme != WINDOWS_POINTER && SYSTEM_POINTERS.into_iter().all(replace) { scheme }
        else if restore() { WINDOWS_POINTER }
        else { RESTORE_PENDING }
    }

    /// Change the session cursor scheme only while the crash guard is listening.
    fn set_system_pointer(scheme: u8, retry: &mut Option<Instant>) {
        use windows_sys::Win32::UI::{HiDpi::GetDpiForSystem, WindowsAndMessaging::{CopyIcon, SetSystemCursor}};
        let previous = SYSTEM_POINTER.load(Ordering::Acquire);
        let cursor = if scheme == WINDOWS_POINTER || !guard() {
            std::ptr::null_mut()
        } else if scheme == HIDDEN_POINTER {
            blank_cursor()
        } else { cursor(super::pointer_size(unsafe { GetDpiForSystem() })) };
        if previous == WINDOWS_POINTER && scheme != WINDOWS_POINTER
            && (cursor.is_null() || std::fs::write(marker(), b"").is_err()) {
            *retry = Some(Instant::now() + RETRY_AFTER);
            return;
        }
        let actual = apply_or_restore(scheme, |id| {
            if cursor.is_null() { return false; }
            // Windows takes ownership of the copy it is given.
            let copy = unsafe { CopyIcon(cursor) };
            !copy.is_null() && unsafe { SetSystemCursor(copy, id) != 0 }
        }, reload_pointers);
        SYSTEM_POINTER.store(actual, Ordering::Release);
        if actual == WINDOWS_POINTER { let _ = std::fs::remove_file(marker()); }
        *retry = (actual != scheme).then(|| Instant::now() + RETRY_AFTER);
    }

    /// How long the pointer stays after the mouse last moved: the same rest as the page's (input.ts).
    const MOUSE_REST: Duration = Duration::from_millis(2500);
    /// Whether the mouse moved lately, as the 50 ms watch last saw it. Aster opens with the pointer away.
    static MOUSE_IN_USE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// The mouse counts as in use from a movement of a few pixels until it has rested: a mouse nudged on
    /// the sofa, or a window appearing under a still pointer, shows nothing.
    unsafe fn watch_mouse(reset: bool) -> bool {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
        static SEEN: Mutex<Option<((i32, i32), Option<Instant>)>> = Mutex::new(None);
        let mut seen = SEEN.lock().unwrap_or_else(|error| error.into_inner());
        let mut point = POINT::default();
        let now = Instant::now();
        if reset { *seen = None; }
        // A click is the mouse in use as much as a movement is.
        let pressed = mouse_button_down();
        if GetCursorPos(&mut point) != 0 {
            match seen.as_mut() {
                Some((at, moved)) if pressed => {
                    *at = (point.x, point.y);
                    *moved = Some(now);
                }
                Some((at, moved)) if at.0.abs_diff(point.x).saturating_add(at.1.abs_diff(point.y)) >= 4 => {
                    *at = (point.x, point.y);
                    *moved = Some(now);
                }
                Some(_) => {}
                None => *seen = Some(((point.x, point.y), None)),
            }
        }
        let active = seen.as_ref().and_then(|(_, moved)| *moved).is_some_and(|moved| now - moved < MOUSE_REST);
        MOUSE_IN_USE.store(active, Ordering::Release);
        active
    }

    fn mouse_button_down() -> bool {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
        unsafe { GetAsyncKeyState(VK_LBUTTON as i32) < 0 || GetAsyncKeyState(VK_RBUTTON as i32) < 0 }
    }

    /// Not visible, or parked off every screen (Aster keeps some views at -4096 to have them ready).
    unsafe fn hidden_window(window: HWND) -> bool {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindowVisible};
        if IsWindowVisible(window) == 0 { return true; }
        let mut rect: RECT = std::mem::zeroed();
        GetWindowRect(window, &mut rect) != 0 && rect.right <= -2000 && rect.bottom <= -2000
    }

    /// The first two minutes after start: every change of the window in front, once, so the log says
    /// which window took it while Aster was loading.
    unsafe fn log_front(front: HWND, note: &str) {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
        static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        static LAST: Mutex<(usize, u32)> = Mutex::new((0, 0));
        let started = *STARTED.get_or_init(Instant::now);
        if started.elapsed() > Duration::from_secs(120) { return; }
        let mut last = LAST.lock().unwrap_or_else(|error| error.into_inner());
        if last.0 == front as usize || last.1 >= 40 { return; }
        *last = (front as usize, last.1 + 1);
        let mut class = [0u16; 96];
        let n = if front.is_null() { 0 } else { GetClassNameW(front, class.as_mut_ptr(), class.len() as i32).max(0) as usize };
        let mut pid = 0;
        if !front.is_null() { GetWindowThreadProcessId(front, &mut pid); }
        let exe = crate::launcher::exe_of(pid).map(|path| crate::launcher::file_name(&path).to_string()).unwrap_or_else(|| pid.to_string());
        crate::log::info(&format!("Startup front: {} s, window class {}, process {}{}{}",
            started.elapsed().as_millis() as f64 / 1000.0, String::from_utf16_lossy(&class[..n]), exe,
            if note.is_empty() { "" } else { ": " }, note));
    }

    struct PointerActivity {
        window: usize,
        checked: Instant,
        game: bool,
        app: bool,
        mouse_at: Option<(i32, i32)>,
        moved: Option<Instant>,
    }

    #[derive(Copy, Clone, PartialEq, Eq)]
    enum Surface { Main, Panel, Curtain, Game, Controls, Projected, Outside }

    #[derive(Copy, Clone)]
    enum Front { Main, Panel, Secondary, App, Game, Prompt(bool), Projection(bool), Transition, Missing, Other }

    fn surface_for(front: Front, gaming: bool, launching: bool, layer: impl Fn() -> bool) -> Surface {
        match front {
            // A setup or game modal may also be owned by a tracked process.
            Front::Prompt(allowed) => if allowed { Surface::Controls } else { Surface::Outside },
            Front::Projection(allowed) => if allowed { Surface::Projected } else { Surface::Outside },
            Front::Panel => Surface::Panel,
            Front::Transition => Surface::Curtain,
            // The console shell also owns the stock pointer between screens. No input is routed here.
            Front::Other => if gaming { Surface::Controls } else { Surface::Outside },
            Front::Main => if launching { Surface::Curtain } else { Surface::Main },
            _ if launching && layer() => Surface::Curtain,
            Front::Missing if gaming => Surface::Curtain,
            Front::Secondary | Front::App if gaming || launching => Surface::Controls,
            Front::Game => Surface::Game,
            _ => Surface::Outside,
        }
    }

    fn scheme_for(surface: Surface, gaming: bool, pad: bool, moved: bool) -> u8 {
        match surface {
            Surface::Outside => WINDOWS_POINTER,
            Surface::Controls => ASTER_POINTER,
            Surface::Projected => HIDDEN_POINTER,
            Surface::Main | Surface::Panel => if moved { ASTER_POINTER } else { HIDDEN_POINTER },
            Surface::Curtain => HIDDEN_POINTER,
            Surface::Game if pad && !moved => HIDDEN_POINTER,
            Surface::Game => if gaming { ASTER_POINTER } else { WINDOWS_POINTER },
        }
    }

    // The topmost launch layer can still be visible while the renderer owns input.
    // A pending launch alone is not sufficient: the layer steps aside for setup windows.
    unsafe fn curtain_over_main(hwnd: HWND) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, IsIconic, IsWindowVisible,
            GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TOPMOST};
        let flags = (WS_EX_LAYERED | WS_EX_TOPMOST) as isize;
        GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & flags == flags
            && IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0
    }

    // Steam and Xenia turn off click-through only when there is a real choice to make.
    unsafe fn interactive_curtain(hwnd: HWND) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT};
        curtain_over_main(hwnd) && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as isize == 0
    }

    // A splash can receive focus before it has a tracked PID. Only the part
    // actually covered by the launch layer belongs to Aster. Fail open for an
    // Alt+Tab window, a second monitor or an ambiguous z-order.
    unsafe fn curtain_at_pointer(hwnd: HWND) -> bool {
        use windows_sys::Win32::{Foundation::{POINT, RECT}, UI::WindowsAndMessaging::{
            GetCursorPos, GetWindow, GetWindowRect, IsIconic, IsWindowVisible, GW_HWNDPREV,
            GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_EX_NOACTIVATE,
        }};
        if !curtain_over_main(hwnd) { return false; }
        let mut p = POINT::default();
        let mut rect = RECT::default();
        if GetCursorPos(&mut p) == 0 || GetWindowRect(hwnd, &mut rect) == 0 { return false; }
        let contains = |r: RECT| (r.left..r.right).contains(&p.x) && (r.top..r.bottom).contains(&p.y);
        if !contains(rect) { return false; }
        let mut above = hwnd;
        for _ in 0..128 {
            above = GetWindow(above, GW_HWNDPREV);
            if above.is_null() { return true; }
            if IsWindowVisible(above) == 0 || IsIconic(above) != 0 { continue; }
            let mut cloaked = 0u32;
            use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
            if DwmGetWindowAttribute(above, DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(), 4) >= 0
                && cloaked != 0 { continue; }
            // A passive overlay does not own the pointer beneath it.
            let passive = (WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as isize;
            if GetWindowLongPtrW(above, GWL_EXSTYLE) & passive == passive { continue; }
            if GetWindowRect(above, &mut rect) == 0 || contains(rect) { return false; }
        }
        false
    }

    /// Only change the guarded stock shapes, never a cursor drawn or supplied by the game.
    static TRACK: Mutex<Option<PointerActivity>> = Mutex::new(None);

    unsafe fn follow_foreground(hwnd: HWND) {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetCursorPos, GetForegroundWindow, GA_ROOT};

        static PREVIOUS_FRONT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let mut front = GetForegroundWindow();
        // Andrea, 11 Dec (E67): while Aster loads, its own hidden windows (a site kept ready, a panel
        // created off screen) could end up in front: Windows' pointer came back for a moment and the
        // pad stopped, since the page no longer had the focus. A hidden window of Aster's is never
        // where the player is: the main window takes the front back and keeps its pointer.
        // Andrea, 11 Dec (E83): only when the focus went from Aster's main window to that hidden one. Closing
        // the Control Center over a game hands the front to the game; Aster must never take it back from it.
        // Andrea, 11 Dec (E88): Aster froze and the game slowed down when Spotify started from the panel during
        // play. Spotify's player is one of these hidden windows: taking the front back from it every 50 ms could
        // turn into a tug of war. The rule now covers only the loading it was made for: the first minute, at most
        // once every 0.6 s and fifteen times in all (the last loading took it back nine times in 34 s).
        static BOOT: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        static TAKEN: Mutex<(u32, Option<Instant>)> = Mutex::new((0, None));
        let came_from_main = PREVIOUS_FRONT.swap(front as usize, Ordering::AcqRel) == hwnd as usize;
        let loading = BOOT.get_or_init(Instant::now).elapsed() < Duration::from_secs(60);
        let allowed = loading && {
            let taken = TAKEN.lock().unwrap_or_else(|error| error.into_inner());
            taken.0 < 15 && taken.1.is_none_or(|at| at.elapsed() >= Duration::from_millis(600))
        };
        if allowed && came_from_main && front != hwnd && !front.is_null() && owned(front) && hidden_window(front) {
            let mut taken = TAKEN.lock().unwrap_or_else(|error| error.into_inner());
            *taken = (taken.0 + 1, Some(Instant::now()));
            drop(taken);
            log_front(front, "an Aster window that isn't shown; the main window takes the front back");
            windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd);
            front = hwnd;
            PREVIOUS_FRONT.store(hwnd as usize, Ordering::Release);
        } else {
            log_front(front, "");
        }
        let mut track = TRACK.lock().unwrap_or_else(|error| error.into_inner());
        let now = Instant::now();
        let state = track.get_or_insert(PointerActivity {
            window: 0, checked: now, game: false, app: false, mouse_at: None, moved: None,
        });
        if state.window != front as usize {
            state.window = front as usize;
            state.game = false;
            state.app = false;
            state.mouse_at = None;
            // A panel opened with the mouse keeps the pointer the mouse was showing.
            state.moved = MOUSE_IN_USE.load(Ordering::Acquire).then_some(now);
            state.checked = now - Duration::from_secs(1);
        }
        let pad = crate::guide::gamepad_connected();
        let gaming = crate::gaming_mode::active();
        let main = front == hwnd || (!front.is_null() && GetAncestor(front, GA_ROOT) == hwnd);
        let launching = (crate::launch_curtain::covering_main() && !interactive_curtain(hwnd))
            || (main && crate::launch_curtain::preparing_cover());
        let secondary = !main && !front.is_null() && owned(front) && !hidden_window(front);
        let external = !front.is_null() && !main && !secondary;
        if external && (pad || gaming || launching) && (now - state.checked) >= Duration::from_millis(150) {
            state.checked = now;
            state.game = crate::launcher::foreground_is_tracked_game(front);
            state.app = !state.game && (gaming || launching) && crate::launcher::app_navigation_window(front);
        }
        let owner = if crate::launch_curtain::black_transition() && !crate::guide::presented() { Front::Transition }
            else if main { Front::Main }
            else if secondary && crate::guide::detached_panel_in_front(front) { Front::Panel }
            else if secondary { Front::Secondary }
            else if front.is_null() { Front::Missing }
            // The setup can own focus before it is revealed. The launch request itself
            // stays alive while its controls are visible, so only gate the transition.
            else if launching && curtain_at_pointer(hwnd) { Front::Transition }
            // The projected setup host can be above the curtain before its
            // first opaque frame. Its sprite is not displayed during that fade.
            else if crate::launch_curtain::configuration_transition(front) && (gaming || (launching
                && !crate::guide::presented()
                && crate::launch_curtain::configuration_candidate(front)
                && {
                    use windows_sys::Win32::Graphics::Gdi::{MonitorFromPoint, MonitorFromWindow, MONITOR_DEFAULTTONULL};
                    let mut p = POINT::default();
                    let monitor = MonitorFromWindow(front, MONITOR_DEFAULTTONULL);
                    !monitor.is_null() && GetCursorPos(&mut p) != 0
                        && MonitorFromPoint(p, MONITOR_DEFAULTTONULL) == monitor
                })) { Front::Transition }
            else if VISIBLE_PROJECTION.load(Ordering::Acquire) != 0 && crate::launch_curtain::projected_pointer(front) {
                // The projected sprite already owns this point, even when
                // controller input is briefly gated during a focus change.
                Front::Projection(true)
            } else if crate::launch_curtain::configuration_navigation_window(front) {
                Front::Prompt(crate::app_controller::permits_game_input(front) || crate::setup_pad::active(front))
            } else if !(pad || gaming || launching) { Front::Other }
            else if crate::steam_dialog_frame::framed() == Some(front) {
                Front::Prompt(crate::steam_dialog_frame::controller_target(front).is_some())
            } else if crate::game_dialog::interactive(front).is_some() {
                Front::Prompt(crate::app_controller::permits_game_input(front))
            } else if state.game { Front::Game }
            else if state.app { Front::App }
            else { Front::Other };
        let surface = surface_for(owner, gaming, launching, || curtain_over_main(hwnd));
        let moved = if surface == Surface::Panel || (pad && surface == Surface::Game) {
            let mut point = POINT::default();
            if GetCursorPos(&mut point) != 0 {
                if state.mouse_at.is_some_and(|(x, y)| x.abs_diff(point.x).saturating_add(y.abs_diff(point.y)) >= 5) {
                    state.moved = Some(now);
                    state.mouse_at = Some((point.x, point.y));
                } else if state.mouse_at.is_none() {
                    state.mouse_at = Some((point.x, point.y));
                }
            }
            let rest = if surface == Surface::Panel { MOUSE_REST } else { Duration::from_millis(900) };
            let active = state.moved.is_some_and(|moved| now - moved < rest);
            if surface == Surface::Panel { MOUSE_IN_USE.store(active, Ordering::Release); }
            active
        } else { surface == Surface::Main && watch_mouse(false) };
        let desired = scheme_for(surface, gaming, pad, moved);
        drop(track);
        let Ok(mut retry) = POINTER_CHANGE.try_lock() else { return; };
        if retry.is_some_and(|until| now < until) { return; }
        let current = SYSTEM_POINTER.load(Ordering::Acquire);
        if current != desired && (!crate::app_controller::input_desktop_matches() || GetForegroundWindow() != front
            || (gaming && !crate::gaming_mode::active())) { return; }
        if current == RESTORE_PENDING {
            set_system_pointer(WINDOWS_POINTER, &mut retry);
        } else if current != desired {
            set_system_pointer(desired, &mut retry);
        } else if desired != WINDOWS_POINTER && !guard() {
            // The guard ended while Aster's pointer was out and no other could be started:
            // nothing would give Windows its pointers back if Aster ended now.
            set_system_pointer(WINDOWS_POINTER, &mut retry);
        }
    }

    const MARKER: &str = "pointer.owned";
    /// Present while Windows' pointers are replaced. One left by an Aster that ended together
    /// with its guard tells the next Aster to give the pointers back.
    fn marker() -> std::path::PathBuf { crate::paths::get().data().join(MARKER) }

    /// Called once when Aster starts.
    pub fn recover_pointer() {
        if !marker().exists() { return; }
        crate::log::info("Pointer: restoring Windows' pointers after the last Aster session");
        restore_system_pointer();
    }

    /// A small copy of Aster that only waits for this one to end, then gives Windows its pointers
    /// back: so a crash never leaves Aster's pointer behind.
    fn guard() -> bool {
        use std::process::{Child, Command, Stdio};
        static GUARD: Mutex<Option<Child>> = Mutex::new(None);
        let mut guard = GUARD.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None))) { return true; }
        let Ok(exe) = std::env::current_exe() else { return false };
        *guard = Command::new(exe).arg("--restore-pointer-on-exit").arg(marker()).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok();
        guard.is_some()
    }

    /// The guard's whole life: wait until the Aster that started it is gone.
    pub fn restore_pointer_on_parent_exit() {
        use std::io::Read;
        let mut sink = Vec::new();
        let _ = std::io::stdin().lock().read_to_end(&mut sink);
        if !reload_pointers() {
            std::thread::sleep(RETRY_AFTER);
            if !reload_pointers() { return; }
        }
        // The marker's path is the guard's second argument: its Aster is no longer there to remove it.
        if let Some(marker) = std::env::args_os().nth(2).map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute() && path.file_name().is_some_and(|name| name == MARKER)) {
            let _ = std::fs::remove_file(marker);
        }
    }

    fn reload_pointers() -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_SETCURSORS};
        unsafe { SystemParametersInfoW(SPI_SETCURSORS, 0, std::ptr::null_mut(), 0) != 0 }
    }

    /// A program ended or let the pointer go: draw Windows' pointer afresh where it is. Only while
    /// Windows' own scheme is out; with Aster's in place the watcher already owns the shape.
    pub fn refresh_pointer() {
        use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos}};
        let Ok(retry) = POINTER_CHANGE.lock() else { return; };
        if SYSTEM_POINTER.load(Ordering::Acquire) != WINDOWS_POINTER || !crate::app_controller::input_desktop_matches() { return; }
        let reloaded = reload_pointers();
        drop(retry);
        let mut point = POINT::default();
        unsafe { if GetCursorPos(&mut point) != 0 { SetCursorPos(point.x, point.y); } }
        if !reloaded { crate::log::warn("Pointer: Windows' pointers could not be reloaded after a program ended"); }
    }

    /// Windows' own pointers again, as its settings have them.
    pub fn restore_system_pointer() {
        let mut retry = POINTER_CHANGE.lock().unwrap_or_else(|e| e.into_inner());
        set_system_pointer(WINDOWS_POINTER, &mut retry);
    }

    #[test]
    fn cursor_follows_the_visible_launch_layer_then_the_game() {
        for gaming in [false, true] {
            let launch = |front, layer| surface_for(front, gaming, true, || layer);
            for front in [Front::Main, Front::Game, Front::Secondary, Front::App, Front::Missing, Front::Transition] {
                let surface = launch(front, true);
                let moving = HIDDEN_POINTER;
                assert_eq!(scheme_for(surface, gaming, false, false), moving);
                assert_eq!(scheme_for(surface, gaming, false, true), moving);
                assert_eq!(scheme_for(surface, gaming, true, false), HIDDEN_POINTER);
                assert_eq!(scheme_for(surface, gaming, true, true), moving);
            }
            assert_eq!(scheme_for(launch(Front::Prompt(true), true), gaming, false, true), ASTER_POINTER);
            assert_eq!(scheme_for(launch(Front::Missing, false), gaming, false, true), if gaming { HIDDEN_POINTER } else { WINDOWS_POINTER });
            let game = launch(Front::Game, false);
            assert_eq!(scheme_for(game, gaming, true, false), HIDDEN_POINTER);
            assert_eq!(scheme_for(game, gaming, true, true), if gaming { ASTER_POINTER } else { WINDOWS_POINTER });
            assert_eq!(scheme_for(game, gaming, false, false), if gaming { ASTER_POINTER } else { WINDOWS_POINTER });
        }
    }

    #[test]
    fn cursor_respects_dialog_permission_unrelated_focus_and_desktop_return() {
        for gaming in [false, true] {
            for launching in [false, true] {
                for pad in [false, true] {
                    let pointer = |front| scheme_for(surface_for(front, gaming, launching, || unreachable!()),
                        gaming, pad, false);
                    assert_eq!(pointer(Front::Prompt(true)), ASTER_POINTER);
                    assert_eq!(pointer(Front::Prompt(false)), WINDOWS_POINTER);
                    assert_eq!(pointer(Front::Other), if gaming { ASTER_POINTER } else { WINDOWS_POINTER });
                }
            }
            for front in [Front::Secondary, Front::App, Front::Game] {
                let surface = surface_for(front, gaming, false, || unreachable!());
                assert_eq!(scheme_for(surface, gaming, false, true), if gaming { ASTER_POINTER } else { WINDOWS_POINTER });
            }
            assert_eq!(scheme_for(Surface::Main, gaming, false, true), ASTER_POINTER);
            assert_eq!(scheme_for(Surface::Main, gaming, false, false), HIDDEN_POINTER);
            for pad in [false, true] {
                let panel = surface_for(Front::Panel, gaming, true, || unreachable!());
                assert_eq!(scheme_for(panel, gaming, pad, false), HIDDEN_POINTER);
                assert_eq!(scheme_for(panel, gaming, pad, true), ASTER_POINTER);
            }
        }
    }

    #[test]
    fn cursor_projected_uses_premultiplied_alpha_and_requires_authorization() {
        assert_eq!(premultiply(0x0012_3456), 0);
        assert_eq!(premultiply(0xff12_3456), 0xff12_3456);
        assert_eq!(premultiply(0x80ff_8000), 0x8080_4000);
        for gaming in [false, true] {
            for pad in [false, true] {
                for launching in [false, true] {
                    let scheme = |front| scheme_for(surface_for(front, gaming, launching, || unreachable!()),
                        gaming, pad, true);
                    assert_eq!(scheme(Front::Projection(true)), HIDDEN_POINTER);
                    assert_eq!(scheme(Front::Projection(false)), WINDOWS_POINTER);
                    assert_eq!(scheme(Front::Prompt(true)), ASTER_POINTER);
                    assert_eq!(scheme(Front::Other), if gaming { ASTER_POINTER } else { WINDOWS_POINTER });
                }
            }
        }
    }

    #[test]
    fn cursor_commit_requires_every_shape_and_checks_rollback() {
        assert_eq!(apply_or_restore(ASTER_POINTER, |_| true, || unreachable!()), ASTER_POINTER);
        for fail in SYSTEM_POINTERS {
            let mut last = 0;
            let result = apply_or_restore(ASTER_POINTER, |id| { last = id; id != fail }, || true);
            assert_eq!(last, fail);
            assert_eq!(result, WINDOWS_POINTER);
            assert_eq!(apply_or_restore(HIDDEN_POINTER, |id| id != fail, || false), RESTORE_PENDING);
        }
        assert_eq!(apply_or_restore(WINDOWS_POINTER, |_| unreachable!(), || false), RESTORE_PENDING);
        assert_eq!(apply_or_restore(WINDOWS_POINTER, |_| unreachable!(), || true), WINDOWS_POINTER);
    }

    const WATCH: usize = 0x4153_4357; // "ASCW"
    /// When a Windows cursor was last caught over Aster (tick count), and how many episodes were logged.
    static CAUGHT: Mutex<(usize, u32)> = Mutex::new((0, 0));

    /// While Aster's main window is in front, the pointer over it is Aster's. Something under the
    /// pointer can still answer with a Windows cursor (a page between two documents, a helper
    /// window of another process): put Aster's pointer back, and log who it was.
    unsafe fn keep_pointer(hwnd: HWND) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetClassNameW, GetCursorInfo, GetForegroundWindow,
            LoadCursorW, WindowFromPoint, CURSORINFO, CURSOR_SHOWING, GA_ROOT, IDC_APPSTARTING, IDC_ARROW, IDC_WAIT};
        // A webview or helper can still have an old cursor handle after the system shape changed.
        let front = GetForegroundWindow();
        let covering = crate::launch_curtain::covering_main();
        // The passive splash stays above the game after Windows hands focus to it.
        // GetCursor only sees our input queue, so refresh the blank shape across queues.
        if (covering || (front == hwnd && crate::launch_curtain::preparing_cover()))
            && !crate::guide::presented() && !interactive_curtain(hwnd)
            && (front == hwnd || (curtain_at_pointer(hwnd) && crate::app_controller::input_desktop_matches()))
            && GetForegroundWindow() == front {
            let hidden = blank_cursor();
            if !hidden.is_null() && (front != hwnd || windows_sys::Win32::UI::WindowsAndMessaging::GetCursor() != hidden) {
                SetCursor(hidden);
            }
            return;
        }
        if SYSTEM_POINTER.load(Ordering::Acquire) != WINDOWS_POINTER || GetForegroundWindow() != hwnd { return; }
        let mut info = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..std::mem::zeroed() };
        if GetCursorInfo(&mut info) == 0 || info.flags & CURSOR_SHOWING == 0 || info.hCursor.is_null() { return; }
        if ![IDC_ARROW, IDC_APPSTARTING, IDC_WAIT].iter().any(|id| LoadCursorW(std::ptr::null_mut(), *id) == info.hCursor) { return; }
        let under = WindowFromPoint(info.ptScreenPos);
        if under.is_null() { return; }
        let inside = GetAncestor(under, GA_ROOT) == hwnd;
        if inside {
            let cursor = cursor(super::pointer_size(GetDpiForWindow(hwnd)));
            if cursor.is_null() { return; }
            SetCursor(cursor);
            if under != hwnd && owned(under) { SetClassLongPtrW(under, GCLP_HCURSOR, cursor as isize); }
        }
        // One line per episode (a new one starts after three quiet seconds), so the log tells how
        // often it happens and not only that it did.
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let now = START.get_or_init(std::time::Instant::now).elapsed().as_millis() as usize + 4000;
        let mut caught = CAUGHT.lock().unwrap_or_else(|e| e.into_inner());
        let quiet = now.saturating_sub(caught.0) > 3000;
        caught.0 = now;
        if !quiet || caught.1 >= 60 { return; }
        caught.1 += 1;
        let mut class = [0u16; 96];
        let n = GetClassNameW(under, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        let mut pid = 0;
        GetWindowThreadProcessId(under, &mut pid);
        crate::log::info(&format!("Pointer: a Windows cursor showed over Aster ({}; window class {}, process {})",
            if inside { "inside Aster's window, replaced" } else { "another program's window above Aster" },
            String::from_utf16_lossy(&class[..n]), crate::launcher::exe_of(pid).unwrap_or_else(|| pid.to_string())));
    }

    unsafe extern "system" fn set_cursor(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _: usize, main: usize) -> LRESULT {
        if message == WM_NCDESTROY { RemoveWindowSubclass(hwnd, Some(set_cursor), SUBCLASS); }
        if message == windows_sys::Win32::UI::WindowsAndMessaging::WM_TIMER && wparam == WATCH {
            follow_foreground(hwnd);
            keep_pointer(hwnd);
            crate::launcher::watch_cursor_clip();
            return 0;
        }
        if message == WM_SETCURSOR && (lparam & 0xFFFF) as u32 == HTCLIENT {
            // `wparam` is the window under the pointer: this one, or a child forwarding through
            // DefWindowProc. Only Aster's own windows; the WebView2 renderer sets its own cursor.
            let source = wparam as HWND;
            if source == hwnd || owned(source) {
                // Answer the first WM_SETCURSOR too, before the 50 ms watcher catches up.
                let hidden = SYSTEM_POINTER.load(Ordering::Acquire) == HIDDEN_POINTER;
                let panel_idle = main == 2 && !MOUSE_IN_USE.load(Ordering::Acquire);
                let launch = main == 1 && (crate::launch_curtain::covering_main() || crate::launch_curtain::preparing_cover())
                    && !interactive_curtain(hwnd)
                    && (windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() == hwnd || curtain_over_main(hwnd));
                if launch || panel_idle || (hidden && !MOUSE_IN_USE.load(Ordering::Acquire)) {
                    let hidden = blank_cursor();
                    if !hidden.is_null() { SetCursor(hidden); return 1; }
                }
                let cursor = cursor(super::pointer_size(GetDpiForWindow(hwnd)));
                if !cursor.is_null() {
                    SetCursor(cursor);
                    if source != hwnd && GetClassLongPtrW(source, GCLP_HCURSOR) != cursor as usize {
                        // WRY's container falls back to its class cursor (null) without a parent answer.
                        SetClassLongPtrW(source, GCLP_HCURSOR, cursor as isize);
                    }
                    return 1;
                }
            }
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }

    pub(super) fn controller_input(main: HWND) {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let front = unsafe { GetForegroundWindow() };
        if front != main && !crate::guide::detached_panel_in_front(front) { return; }
        if front.is_null() || !owned(front) { return; }
        {
            let mut track = TRACK.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(state) = track.as_mut() {
                state.mouse_at = None;
                state.moved = None;
            }
        }
        hide_now(front);
        unsafe { follow_foreground(main); }
    }

    /// Hide the old shape on activation, without waiting up to 50 ms for the watcher.
    /// Andrea, 22 Dec: «se sto utilizzando mouse e tastiera e premo… il pannello di controllo, il puntatore
    /// del mouse di Aster diventa invisibile». A screen opened with the mouse keeps its pointer: it goes
    /// only for the pad, or once the mouse has rested.
    pub(crate) fn hide_on_entry(hwnd: HWND) {
        if MOUSE_IN_USE.load(Ordering::Acquire) || mouse_button_down() {
            MOUSE_IN_USE.store(true, Ordering::Release);
            return;
        }
        hide_now(hwnd);
    }

    fn hide_now(hwnd: HWND) {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        if hwnd.is_null() || unsafe { GetForegroundWindow() } != hwnd || !owned(hwnd) { return; }
        unsafe { watch_mouse(true); }
        MOUSE_IN_USE.store(false, Ordering::Release);
        let hidden = blank_cursor();
        if !hidden.is_null() { unsafe { SetCursor(hidden); } }
        // Use the existing guarded watcher for the system cursor, including app-starting.
        if crate::launch_curtain::covering_main() && !crate::guide::presented() {
            unsafe { follow_foreground(hwnd); }
        }
    }

    /// Installs the WM_SETCURSOR answer on a Tauri window (must run on the window's thread).
    pub fn install<R: tauri::Runtime>(window: &tauri::Window<R>) {
        let Ok(hwnd) = window.hwnd() else { return };
        let hwnd = hwnd.0 as usize;
        let kind = match window.label() { "main" => 1, "control-center" => 2, _ => 0 };
        let _ = window.run_on_main_thread(move || unsafe {
            if SetWindowSubclass(hwnd as HWND, Some(set_cursor), SUBCLASS, kind) == 0 {
                crate::log::warn("Native cursor: subclass failed");
            } else if kind == 1 {
                recover_pointer();
                windows_sys::Win32::UI::WindowsAndMessaging::SetTimer(hwnd as HWND, WATCH, 50, None);
            }
        });
    }
}

/// The pad driving YouTube's TV page inside the main window. The page above Aster's own sees neither the pad
/// nor the mouse, so Aster's page never asks for the pointer to go: the press itself takes it away, at once,
/// exactly as a press does on Aster's own screens. Must run on the main window's thread.
#[cfg(windows)]
pub(crate) fn hide_for_site_pad(main: isize) {
    win::controller_input(main as windows_sys::Win32::Foundation::HWND);
}

#[cfg(windows)]
pub(crate) use win::{hide_on_entry, install, refresh_pointer, restore_pointer_on_parent_exit, restore_system_pointer, ProjectedCursor};

#[tauri::command]
pub(crate) fn hide_pointer_for_pad(window: tauri::Window) {
    #[cfg(windows)]
    if window.label() == "main" {
        if let Ok(hwnd) = window.hwnd() {
            win::controller_input(hwnd.0);
        }
    }
}

/// Plugin: Aster's pointer on every Aster window (native fallback) and in every external
/// document or frame its WebViews load (login pages, provider panels, embedded players).
pub(crate) fn plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::<R, ()>::new("aster-cursor")
        .js_init_script_on_all_frames(include_str!("cursor_frame.js"))
        .on_window_ready(|_window| {
            #[cfg(windows)]
            install(&_window);
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(pixels: &[u32], size: usize, x: usize, y: usize) -> (u32, u32, u32, u32) {
        let p = pixels[y * size + x];
        (p >> 24, p >> 16 & 255, p >> 8 & 255, p & 255)
    }

    #[test]
    fn pointer_matches_the_css_design() {
        let pixels = pointer_pixels(32);
        assert_eq!(pixels.len(), 32 * 32);
        let (a, r, g, b) = at(&pixels, 32, 16, 16);
        assert_eq!(a, 255);
        assert!(r < 10 && g < 10 && b < 10, "black centre");
        // The stroke ring, left of the centre (away from the shadow): bright and opaque.
        let (a, r, g, b) = at(&pixels, 32, 12, 15);
        assert!(a > 100 && r > 150 && g > 150 && b > 150, "white stroke {a} {r} {g} {b}");
        // Below-right of the dot: only the blue shadow.
        let (a, r, g, b) = at(&pixels, 32, 17, 21);
        assert!(a > 5 && a < 150 && b > r && b > g, "blue shadow {a} {r} {g} {b}");
        assert_eq!(at(&pixels, 32, 0, 0).0, 0);
        assert_eq!(at(&pixels, 32, 31, 31).0, 0);
    }

    #[test]
    fn pointer_follows_the_display_scale() {
        assert_eq!(pointer_size(96), 32);
        assert_eq!(pointer_size(144), 48);
        assert_eq!(pointer_size(192), 64);
        assert_eq!(pointer_size(0), 32);
        let large = pointer_pixels(48);
        assert_eq!(at(&large, 48, 24, 24).0, 255);
    }
}
