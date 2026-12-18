//! Standard Windows questions owned by a running game. Never infer ownership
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
        unsafe { GetForegroundWindow() == self.handle() && tracked(self.handle()) == Some(self) }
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

pub(crate) fn tracked(window: HWND) -> Option<Dialog> {
    if window.is_null() || !class(window, "#32770") { return None; }
    let owner = unsafe { GetWindow(window, GW_OWNER) };
    if owner.is_null() || owner == window || class(owner, "#32770") { return None; }
    let (mut pid, mut owner_pid) = (0, 0);
    let thread = unsafe { GetWindowThreadProcessId(window, &mut pid) };
    unsafe {
        if thread == 0 || pid == 0 || pid == std::process::id()
            || GetWindowThreadProcessId(owner, &mut owner_pid) == 0 || pid != owner_pid
            || !GetWindow(owner, GW_OWNER).is_null() || IsWindowVisible(owner) == 0 || IsWindowEnabled(owner) != 0
            || IsWindowVisible(window) == 0 || IsWindowEnabled(window) == 0 || IsIconic(window) != 0 {
            return None;
        }
    }
    // window_game_id requires an unambiguous claim with the process creation time.
    let birth = crate::launch_curtain::live_process_creation(pid)?;
    let game = crate::launcher::window_game_id(pid)?;
    if game.starts_with("app:") { return None; }
    let mut dialog = Dialog { window: window as isize, owner: owner as isize, pid, birth, thread, buttons: 0 };
    unsafe { EnumChildWindows(window, Some(inspect), &mut dialog as *mut Dialog as LPARAM); }
    (dialog.complete() && crate::launcher::current_game_audio_process(
        &game, crate::audio_devices::GameProcess { pid, created: birth },
    )).then_some(dialog)
}

pub(crate) fn from_owner(owner: HWND) -> Option<Dialog> {
    if owner.is_null() || unsafe { IsWindowEnabled(owner) } != 0 { return None; }
    [unsafe { GetLastActivePopup(owner) }, unsafe { GetWindow(owner, GW_ENABLEDPOPUP) }]
        .into_iter().filter(|&popup| popup != owner)
        .find_map(|popup| tracked(popup).filter(|dialog| dialog.owner() == owner))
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
