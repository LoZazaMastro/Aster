//! Interactive Windows dialogs owned by a running game. Never infer ownership
//! from the caption, the localized question, or the executable name alone.
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::{Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::{
        EnumChildWindows, GetClassNameW, GetDlgCtrlID, GetGUIThreadInfo,
        GetForegroundWindow, GetLastActivePopup, GetParent, GetWindow, GetWindowLongPtrW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, BS_DEFPUSHBUTTON,
        BS_PUSHBUTTON, BS_TYPEMASK, GUITHREADINFO, GWL_STYLE, GW_ENABLEDPOPUP, GW_OWNER,
        IDCANCEL, IDNO, IDOK, IDYES,
    }},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Dialog {
    window: isize,
    owner: isize,
    pid: u32,
    birth: u64,
    thread: u32,
    buttons: u32,
}

fn class(hwnd: HWND, expected: &str) -> bool {
    let mut name = [0; 24];
    let n = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
    name[..n.max(0) as usize].iter().copied().eq(expected.encode_utf16())
}

fn button_mask(id: i32) -> Option<u32> {
    matches!(id, IDYES | IDNO | IDOK | IDCANCEL).then(|| 1 << id)
}

impl Dialog {
    pub(crate) fn handle(self) -> HWND { self.window as HWND }
    pub(crate) fn owner(self) -> HWND { self.owner as HWND }
    pub(crate) fn pid(self) -> u32 { self.pid }
    pub(crate) fn yes_no(self) -> bool {
        let both = (1u32 << IDYES) | (1u32 << IDNO);
        self.buttons & both == both
    }

    fn complete(self) -> bool {
        let ok = 1u32 << IDOK;
        if self.yes_no() { self.buttons & ok == 0 }
        else { self.buttons & !(1u32 << IDCANCEL) == ok }
    }

    #[cfg(test)]
    pub(crate) fn test_target() -> Self {
        Self { window: 1, owner: 2, pid: 3, birth: 4, thread: 5, buttons: (1 << IDYES) | (1 << IDNO) }
    }

    fn button(self, hwnd: HWND) -> Option<u32> {
        let mut pid = 0;
        if hwnd.is_null() || !class(hwnd, "Button") { return None; }
        unsafe {
            if GetParent(hwnd) != self.handle() || IsWindowVisible(hwnd) == 0 || IsWindowEnabled(hwnd) == 0
                || GetWindowThreadProcessId(hwnd, &mut pid) != self.thread || pid != self.pid
                || !matches!(GetWindowLongPtrW(hwnd, GWL_STYLE) as i32 & BS_TYPEMASK, BS_PUSHBUTTON | BS_DEFPUSHBUTTON) {
                return None;
            }
            button_mask(GetDlgCtrlID(hwnd))
        }
    }

    /// Validate again just before routing input. A closing game can have
    /// returned to the renderer or lost focus between two controller samples.
    pub(crate) fn is_current(self) -> bool {
        if unsafe { GetForegroundWindow() } != self.handle() { return false; }
        let current = if self.buttons == 0 { interactive(self.handle()) } else { tracked(self.handle()) };
        current == Some(self) && unsafe { GetForegroundWindow() } == self.handle()
    }

    #[allow(dead_code)] // Private-desktop QA checks focus separately from pointer routing.
    pub(crate) fn button_focused(self) -> bool {
        let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        unsafe { GetGUIThreadInfo(self.thread, &mut info) != 0 && info.hwndActive == self.handle()
            && info.hwndCapture.is_null() && self.button(info.hwndFocus).is_some() }
    }

}

/// Child controls of a message box are static text/icons and standard push
/// buttons. File pickers, sign-in forms and configuration pages do not qualify.
unsafe extern "system" fn inspect(child: HWND, context: LPARAM) -> i32 {
    if IsWindowVisible(child) == 0 || class(child, "Static") { return 1; }
    let dialog = &mut *(context as *mut Dialog);
    if let Some(bit) = dialog.button(child).filter(|&bit| dialog.buttons & bit == 0) {
        dialog.buttons |= bit;
        return 1;
    }
    dialog.buttons = 0;
    0
}

/// Routing is broader than message-box recognition. A folder picker or a
/// custom modal form has no predictable button IDs. Follow the disabled
/// owners instead, including a second dialog opened over a picker.
pub(crate) fn interactive(window: HWND) -> Option<Dialog> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
    };
    if window.is_null() { return None; }
    let mut pid = 0;
    let (thread, root) = unsafe {
        let mut owner = GetWindow(window, GW_OWNER);
        if owner.is_null() || IsWindowVisible(window) == 0 || IsWindowEnabled(window) == 0
            || IsIconic(window) != 0
            || (GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & (WS_EX_NOACTIVATE | WS_EX_TRANSPARENT)) != 0 {
            return None;
        }
        let thread = GetWindowThreadProcessId(window, &mut pid);
        if thread == 0 || pid == 0 || pid == std::process::id() { return None; }
        // Ownership may change while closing. Never follow a cycle or cross
        // into another process just because it has a matching window title.
        let mut depth = 0;
        loop {
            let mut owner_pid = 0;
            let owner_thread = GetWindowThreadProcessId(owner, &mut owner_pid);
            if owner == window || depth == 16 || owner_thread == 0
                || owner_pid != pid || IsWindowVisible(owner) == 0 || IsWindowEnabled(owner) != 0 {
                return None;
            }
            let parent = GetWindow(owner, GW_OWNER);
            if parent.is_null() { break (thread, owner); }
            // A disabled, visible renderer may be owned by an invisible helper.
            // Stop only at a final helper on the same thread, never at the
            // dialog's immediate owner or across a process boundary.
            if IsWindowVisible(parent) == 0 && IsWindowEnabled(parent) != 0 && parent != owner && parent != window {
                let mut helper_pid = 0;
                if GetWindowThreadProcessId(parent, &mut helper_pid) == owner_thread
                    && helper_pid == pid && GetWindow(parent, GW_OWNER).is_null() {
                    break (thread, owner);
                }
            }
            owner = parent;
            depth += 1;
        }
    };
    let birth = crate::launch_curtain::live_process_creation(pid)?;
    let game = crate::launcher::window_game_id(pid)?;
    if game.starts_with("app:") || !crate::launcher::current_game_audio_process(
        &game, crate::audio_devices::GameProcess { pid, created: birth },
    ) { return None; }
    Some(Dialog { window: window as isize, owner: root as isize, pid, birth, thread, buttons: 0 })
}

/// A small window of the game itself standing beside or behind its main one, without owning it (Control's
/// 640x250 notice). While the pad is a mouse it is what the player wants to press.
pub(crate) fn beside(front: HWND) -> Option<HWND> {
    use windows_sys::Win32::{Foundation::RECT, UI::WindowsAndMessaging::{EnumWindows, GetWindowRect,
        GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT}};
    struct Search { front: HWND, pid: u32, limit: i64, found: Option<HWND> }
    fn area(window: HWND) -> Option<(i32, i32, i64)> {
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(window, &mut rect) } == 0 { return None; }
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        Some((width, height, i64::from(width) * i64::from(height)))
    }
    unsafe extern "system" fn visit(window: HWND, context: LPARAM) -> i32 {
        let search = &mut *(context as *mut Search);
        let mut pid = 0;
        if window == search.front || IsWindowVisible(window) == 0 || IsWindowEnabled(window) == 0 || IsIconic(window) != 0
            || GetWindowThreadProcessId(window, &mut pid) == 0 || pid != search.pid
            || (GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & (WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW)) != 0 { return 1; }
        // Only a window the player can see: not one Windows keeps cloaked, nor one on another screen.
        use windows_sys::Win32::Graphics::{Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED}, Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONULL}};
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(), 4) >= 0 && cloaked != 0 { return 1; }
        let screen = MonitorFromWindow(window, MONITOR_DEFAULTTONULL);
        if screen.is_null() || screen != MonitorFromWindow(search.front, MONITOR_DEFAULTTONULL) { return 1; }
        if area(window).is_some_and(|(width, height, size)| width >= 200 && height >= 90 && size < search.limit) {
            search.found = Some(window);
            return 0;
        }
        1
    }
    let mut pid = 0;
    if front.is_null() || unsafe { GetWindowThreadProcessId(front, &mut pid) } == 0 || pid == 0 { return None; }
    let limit = area(front)?.2 / 2;
    let mut search = Search { front, pid, limit, found: None };
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM); }
    search.found
}

/// Brings such a window above the game and gives the cursor the whole screen back.
pub(crate) fn raise(window: HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ClipCursor, SetWindowPos, HWND_TOP, HWND_TOPMOST,
        GWL_EXSTYLE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WS_EX_TOPMOST};
    unsafe {
        let over = GetWindowLongPtrW(GetForegroundWindow(), GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
        SetWindowPos(window, if over { HWND_TOPMOST } else { HWND_TOP }, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        let focused = crate::launcher::focus_window_firmly(window);
        ClipCursor(std::ptr::null());
        focused
    }
}

pub(crate) fn tracked(window: HWND) -> Option<Dialog> {
    if window.is_null() || !class(window, "#32770") { return None; }
    let mut dialog = interactive(window)?;
    if class(dialog.owner(), "#32770") || unsafe { GetWindow(window, GW_OWNER) } != dialog.owner() { return None; }
    unsafe { EnumChildWindows(window, Some(inspect), &mut dialog as *mut Dialog as LPARAM); }
    dialog.complete().then_some(dialog)
}

pub(crate) fn from_owner(owner: HWND) -> Option<Dialog> {
    if owner.is_null() || unsafe { IsWindowEnabled(owner) } != 0 { return None; }
    [unsafe { GetLastActivePopup(owner) }, unsafe { GetWindow(owner, GW_ENABLEDPOPUP) }]
        .into_iter().filter(|&popup| popup != owner)
        .find_map(|popup| tracked(popup).or_else(|| interactive(popup)).filter(|dialog| dialog.owner() == owner))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_complete_standard_choices_but_never_a_partial_yes_no() {
        let mut dialog = Dialog::test_target();
        assert!(dialog.yes_no() && dialog.complete());
        dialog.buttons |= 1 << IDCANCEL;
        assert!(dialog.complete());
        for choices in [0, 1 << IDYES, 1 << IDNO, 1 << IDCANCEL, (1 << IDYES) | (1 << IDOK)] {
            dialog.buttons = choices;
            assert!(!dialog.complete());
        }
        for choices in [1 << IDOK, (1 << IDOK) | (1 << IDCANCEL)] {
            dialog.buttons = choices;
            assert!(dialog.complete() && !dialog.yes_no());
        }
        assert_eq!(button_mask(65535), None);
        assert_eq!(button_mask(-1), None);
    }
}
