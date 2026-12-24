//! An app or a link opened from Aster in Gaming Mode arrives as a full-screen swipe: Aster's
//! screen leaves to the left and the new window enters from the right, as one screen replaces
//! another on a tablet. Games are not part of it: they start behind their launch screen.
//!
//! For the moment of the launch Aster stays above every window, so the new one opens underneath
//! without being seen. When it takes the foreground its live picture (window_previews.rs) slides
//! in over Aster while the interface slides out; then the real window takes the picture's place.
//! If nothing shows up within a few seconds Aster simply lets go.

#[cfg(windows)]
mod native {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use tauri::{AppHandle, Emitter, Manager};
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetWindowPos, GWL_EXSTYLE, GW_OWNER, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, WS_EX_TOOLWINDOW};

    /// How long Aster waits for the window of what it opened.
    const WAIT: Duration = Duration::from_secs(10);
    /// The swipe, on the interface's curve for a move between two places.
    const SWIPE: Duration = Duration::from_millis(420);
    /// Until when a window is expected.
    static EXPECTING: Mutex<Option<Instant>> = Mutex::new(None);

    fn main_window(app: &AppHandle) -> Option<(tauri::Window, HWND)> {
        let window = app.get_window("main")?;
        let hwnd = window.hwnd().ok()?.0;
        Some((window, hwnd))
    }

    fn owner(window: HWND) -> u32 {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        pid
    }

    /// A window that fills a screen of its own: not a dialog, a splash or a tool palette.
    fn screen_window(window: HWND) -> bool {
        let mut bounds = RECT::default();
        unsafe {
            IsWindowVisible(window) != 0 && IsIconic(window) == 0 && GetWindow(window, GW_OWNER).is_null()
                && GetWindowLongPtrW(window, GWL_EXSTYLE) & WS_EX_TOOLWINDOW as isize == 0
                && GetWindowRect(window, &mut bounds) != 0 && bounds.right - bounds.left >= 320 && bounds.bottom - bounds.top >= 180
        }
    }

    /// Aster stops staying above the other windows; `above` then sits in front of it.
    fn let_go(app: &AppHandle, above: HWND) {
        let Some((window, hwnd)) = main_window(app) else { return };
        let _ = window.set_always_on_top(false);
        if !above.is_null() && above != hwnd {
            unsafe { SetWindowPos(hwnd, above, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        }
    }

    /// Called before Aster opens an app or a link from its own screen.
    pub fn expect(app: &AppHandle) {
        crate::steam_update_client::yield_foreground();
        if !crate::gaming_mode::active() || crate::guide::presented() { return; }
        let Some((window, hwnd)) = main_window(app) else { return };
        if unsafe { GetForegroundWindow() } != hwnd { return; }
        let deadline = Instant::now() + WAIT;
        *EXPECTING.lock().unwrap_or_else(|e| e.into_inner()) = Some(deadline);
        let _ = window.set_always_on_top(true);
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(WAIT);
            let mut expecting = EXPECTING.lock().unwrap_or_else(|e| e.into_inner());
            if *expecting != Some(deadline) { return; }
            *expecting = None;
            drop(expecting);
            // Nothing took the foreground in time: whatever is in front now goes above Aster.
            let_go(&app, unsafe { GetForegroundWindow() });
        });
    }

    /// Andrea, 10 Dec: Windows Settings, a web page, a program or an app opened from Aster always comes in front
    /// of it. Settings and links opened from the Control Center bypass the swipe and could stay behind Aster:
    /// for up to 3 s, as soon as another program's window is in front, Aster stops staying on top and goes under it.
    pub fn settle_front(app: &AppHandle) {
        let app = app.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let front = unsafe { GetForegroundWindow() };
                if !front.is_null() && owner(front) != std::process::id() {
                    EXPECTING.lock().unwrap_or_else(|e| e.into_inner()).take();
                    return let_go(&app, front);
                }
                if Instant::now() >= deadline { return; }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
    }

    /// The launch failed: nothing is coming.
    pub fn cancel(app: &AppHandle) {
        if EXPECTING.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() { let_go(app, std::ptr::null_mut()); }
    }

    /// The window in front changed.
    pub fn front_changed(app: &AppHandle) {
        if EXPECTING.lock().unwrap_or_else(|e| e.into_inner()).is_none() { return; }
        let Some((_, hwnd)) = main_window(app) else { return };
        let front = unsafe { GetForegroundWindow() };
        if front.is_null() || front == hwnd { return; }
        let pid = owner(front);
        // One of Aster's own windows (a sign-in page, a file dialog): it simply comes in front.
        if pid == std::process::id() {
            EXPECTING.lock().unwrap_or_else(|e| e.into_inner()).take();
            return let_go(app, front);
        }
        // A splash or a dialog: the window that matters is still to come.
        if !screen_window(front) { return; }
        if EXPECTING.lock().unwrap_or_else(|e| e.into_inner()).take().is_none() { return; }
        // A game's own window (a launcher in front of its game) appears as games do.
        if crate::launcher::window_game_id(pid).is_some() { return let_go(app, front); }
        let (app, front) = (app.clone(), front as isize);
        std::thread::spawn(move || {
            let window = front as HWND;
            // Only the app tracker may resize an identified root. Alt+Tab can also arrive here.
            // A window that has just opened needs a moment to draw itself; Aster still covers it.
            std::thread::sleep(Duration::from_millis(220));
            let Some((_, hwnd)) = main_window(&app) else { return };
            let current = || unsafe { GetForegroundWindow() == window && owner(window) == pid && screen_window(window) };
            if !current() { return let_go(&app, std::ptr::null_mut()); }
            if crate::window_previews::enter(hwnd as isize, front, SWIPE) {
                let _ = app.emit_to("main", "aster:swipe", Some(SWIPE.as_millis() as u32));
                std::thread::sleep(SWIPE + Duration::from_millis(40));
            }
            let_go(&app, if current() { window } else { std::ptr::null_mut() });
            crate::window_previews::clear();
            let _ = app.emit_to("main", "aster:swipe", None::<u32>);
        });
    }
}

#[cfg(windows)]
pub use native::{cancel, expect, front_changed, settle_front};
