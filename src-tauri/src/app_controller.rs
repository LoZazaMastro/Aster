//! Controller pointer and navigation for the interactive Windows foreground.

use std::{ffi::c_void, time::{Duration, Instant}};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    System::{StationsAndDesktops::{CloseDesktop, GetThreadDesktop, GetUserObjectInformationW, OpenInputDesktop,
        DESKTOP_READOBJECTS, HDESK, UOI_NAME}, Threading::GetCurrentThreadId},
    UI::{
        Controls::{GetComboBoxInfo, COMBOBOXINFO},
        Input::KeyboardAndMouse::{
            IsWindowEnabled, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
            KEYEVENTF_KEYUP, MOUSEINPUT, MOUSEEVENTF_MOVE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
            MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, VK_DOWN, VK_ESCAPE, VK_F4, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_UP,
            VK_VOLUME_DOWN, VK_VOLUME_UP, VK_BROWSER_BACK, VK_BROWSER_FORWARD,
        },
        WindowsAndMessaging::{
            GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetParent,
            GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, RealGetWindowClassW, SetCursorPos,
            WindowFromPoint, GA_ROOT, GUITHREADINFO,
        },
    },
};

pub type AxisReader = unsafe extern "C" fn(*mut c_void, i32) -> i16;
pub type ButtonReader = unsafe extern "C" fn(*mut c_void, i32) -> bool;

const DEAD_ZONE: f32 = 0.16;
const SDL_GAMEPAD_BUTTON_NORTH: i32 = 3;
const SDL_GAMEPAD_BUTTON_EAST: i32 = 1;
const PAD_BUTTONS: [i32; 11] = [0, 2, 6, SDL_GAMEPAD_BUTTON_NORTH, SDL_GAMEPAD_BUTTON_EAST, 11, 12, 13, 14, 9, 10];
const CONTROLS: [Control; 13] = [
    Control::LeftClick, Control::RightClick, Control::Key(VK_RETURN), Control::Key(VK_ESCAPE),
    Control::Close, Control::Arrow(VK_UP), Control::Arrow(VK_DOWN), Control::Arrow(VK_LEFT),
    Control::Arrow(VK_RIGHT), Control::Key(VK_BROWSER_BACK), Control::Key(VK_BROWSER_FORWARD),
    Control::Volume(VK_VOLUME_DOWN), Control::Volume(VK_VOLUME_UP),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    AccountPanel,
    Browser,
    Application,
    AppDialog,
    LaunchConfiguration,
    ManualConfiguration,
    OfferSetup,
    AssistedSetup,
    /// Only the separately authorized helper may use this scope.
    SetupPad,
    /// An app or Windows program running as administrator, driven by the signed helper the way
    /// Application drives an ordinary one. Only the helper may use this scope.
    ElevatedApp,
    GameDialog(crate::game_dialog::Dialog),
    SteamPrompt(u64),
    /// Turned on with Home + Start (or the Home combination + RT) for the program in front, a game or the
    /// desktop included. Back is Esc here, never Alt+F4, so it can't close a game or shut Windows down.
    Anywhere,
}

impl Scope {
    // Classify only after the launcher has matched the foreground to an app.
    // Back in a modal picker cancels the choice, even if its owner is a browser.
    pub(crate) fn app_dialog(window: HWND) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindow, GW_OWNER};
        unsafe {
            let owner = GetWindow(window, GW_OWNER);
            !owner.is_null() && IsWindowEnabled(owner) == 0 && IsWindowEnabled(window) != 0
        }
    }

    /// Whether the pad may work as Aster's mouse and keyboard in this scope while the window in front
    /// belongs to a game Aster is running. A game reads the controller itself, so only what a launch
    /// raises on top of it qualifies: its own setup or settings window, its own dialog, a Steam prompt,
    /// and a web page Aster opened as a game (a site played in its browser window).
    /// App and administrator-app control never reach a game window.
    pub(crate) fn allowed_over_game(self) -> bool {
        matches!(self, Self::LaunchConfiguration | Self::ManualConfiguration | Self::OfferSetup | Self::AssistedSetup
            | Self::SetupPad | Self::GameDialog(_) | Self::SteamPrompt(_) | Self::Browser)
    }

    pub(crate) fn current_app_dialog(window: HWND) -> bool {
        crate::launcher::native_dialog_navigation_window(window)
            || (!crate::guide::presented() && Self::app_dialog(window)
                && (crate::launcher::app_navigation_window(window) || crate::login_window::owns(window)))
    }

    pub(crate) fn configuration(window: HWND) -> Self {
        match input_access(window) {
            Access::Normal => Self::LaunchConfiguration,
            Access::Elevated if crate::setup_pad::supported(window) => {
                if crate::setup_pad::active(window) { Self::AssistedSetup } else { Self::OfferSetup }
            }
            _ => Self::ManualConfiguration,
        }
    }

    pub(crate) fn game_window_current(self, window: HWND) -> bool {
        match self {
            Self::LaunchConfiguration | Self::ManualConfiguration | Self::OfferSetup | Self::AssistedSetup =>
                !crate::guide::presented() && crate::launch_curtain::configuration_navigation_window(window)
                    && Self::configuration(window) == self,
            Self::SetupPad | Self::ElevatedApp => unsafe { GetForegroundWindow() == window && crate::setup_pad::is_target(window) },
            Self::GameDialog(dialog) => !crate::guide::presented() && dialog.handle() == window && dialog.is_current(),
            Self::SteamPrompt(serial) => crate::steam_dialog_frame::controller_target(window) == Some(serial),
            _ => true,
        }
    }

    fn can_control(self, window: HWND) -> bool {
        match self {
            Self::ManualConfiguration | Self::OfferSetup | Self::AssistedSetup => false,
            Self::LaunchConfiguration | Self::SetupPad | Self::ElevatedApp | Self::SteamPrompt(_) => self.game_window_current(window),
            Self::GameDialog(_) => self.game_window_current(window) && permits_game_input(window),
            Self::AppDialog => permits_game_input(window) && Self::current_app_dialog(window)
                && !crate::launcher::foreground_is_tracked_game(window),
            Self::Application | Self::Browser => permits_game_input(window) && !crate::guide::presented()
                && (self == Self::Browser || !crate::launcher::foreground_is_tracked_game(window))
                && !Self::app_dialog(window)
                && (crate::launcher::app_navigation_window(window) || crate::login_window::owns(window)),
            Self::Anywhere => permits_game_input(window) && !crate::guide::presented(),
            _ => true,
        }
    }

    fn setup_controls(self) -> bool {
        matches!(self, Self::AppDialog | Self::LaunchConfiguration | Self::GameDialog(_) | Self::SetupPad | Self::SteamPrompt(_))
    }

    fn accepts(self, window: HWND, inputs: &[INPUT]) -> bool {
        !self.setup_controls() || setup_inputs_allowed(inputs, || pointer_on(window, self))
    }
}

/// The scope the controller loop may use for this sample. In gameplay the game owns the pad outright;
/// over any other window of a game Aster is running only the scopes of `allowed_over_game` qualify.
pub(crate) fn pad_scope(gameplay: bool, over_running_game: bool, scope: Option<Scope>) -> Option<Scope> {
    if gameplay { return None; }
    scope.filter(|scope| !over_running_game || scope.allowed_over_game())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DialogStep { Stay, Next, Previous }

// Use the dialog manager's tab order. Never synthesize Tab or hold Shift:
// a global chord can switch apps if a modifier is already down.
fn step_in_dialog(window: HWND, scope: Scope, step: DialogStep) {
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_RWIN, VK_SHIFT},
        WindowsAndMessaging::{GetWindow, PostMessageW, GUI_INMENUMODE, GUI_INMOVESIZE,
            GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE, GW_OWNER, WM_NEXTDLGCTL},
    };
    if scope != Scope::LaunchConfiguration || step == DialogStep::Stay || window.is_null()
        || !input_desktop_matches() || !scope.can_control(window) { return; }
    unsafe {
        let mut class = [0; 16];
        let n = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32);
        if n != 6 || !class[..6].iter().copied().eq("#32770".encode_utf16()) { return; }
        let owner = GetWindow(window, GW_OWNER);
        let (mut pid, mut owner_pid) = (0, 0);
        let thread = GetWindowThreadProcessId(window, &mut pid);
        if thread == 0 || pid == 0 || owner.is_null() || GetWindowThreadProcessId(owner, &mut owner_pid) == 0
            || pid != owner_pid || IsWindowEnabled(owner) != 0 || IsWindowVisible(window) == 0
            || IsWindowEnabled(window) == 0 { return; }
        let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(thread, &mut gui) == 0 || gui.hwndActive != window
            || gui.flags & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE) != 0
            || !gui.hwndCapture.is_null() || gui.hwndFocus.is_null() || gui.hwndFocus == window
            || GetAncestor(gui.hwndFocus, GA_ROOT) != window
            || GetWindowThreadProcessId(gui.hwndFocus, std::ptr::null_mut()) != thread { return; }
        if [VK_MENU, VK_CONTROL, VK_SHIFT, VK_LWIN, VK_RWIN].into_iter().any(|key| GetAsyncKeyState(i32::from(key)) < 0)
            || GetWindow(window, GW_OWNER) != owner || IsWindowEnabled(owner) != 0
            || GetForegroundWindow() != window { return; }
        PostMessageW(window, WM_NEXTDLGCTL, usize::from(step == DialogStep::Previous), 0);
    }
}

// Keep the helper's allowlist independent of future app/browser mappings.
fn setup_inputs_allowed(inputs: &[INPUT], over_setup: impl Fn() -> bool) -> bool {
    !inputs.is_empty() && inputs.iter().all(|input| unsafe {
        match input.r#type {
            INPUT_KEYBOARD => matches!(input.Anonymous.ki.wVk, VK_RETURN | VK_ESCAPE | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN),
            INPUT_MOUSE => match input.Anonymous.mi.dwFlags {
                MOUSEEVENTF_MOVE => true,
                MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_LEFTUP | MOUSEEVENTF_RIGHTDOWN | MOUSEEVENTF_RIGHTUP | MOUSEEVENTF_WHEEL => over_setup(),
                _ => false,
            },
            _ => false,
        }
    })
}

#[derive(Clone, Copy)]
enum Control {
    LeftClick, RightClick, Key(u16), Close, Arrow(u16), Volume(u16),
}

impl Control {
    fn repeats(self) -> bool { matches!(self, Self::Arrow(_) | Self::Volume(_)) }
    fn pointer(self) -> bool { matches!(self, Self::LeftClick | Self::RightClick) }

    /// What stays down for as long as the pad's button does: the press and its release.
    fn hold(self) -> Option<(INPUT, INPUT)> {
        match self {
            Self::LeftClick => Some((mouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0), mouse(MOUSEEVENTF_LEFTUP, 0, 0, 0))),
            Self::RightClick => Some((mouse(MOUSEEVENTF_RIGHTDOWN, 0, 0, 0), mouse(MOUSEEVENTF_RIGHTUP, 0, 0, 0))),
            Self::Key(code) => Some((scanned_key(code, false, false), scanned_key(code, true, false))),
            Self::Arrow(code) => Some((scanned_key(code, false, true), scanned_key(code, true, true))),
            Self::Close | Self::Volume(_) => None,
        }
    }

    fn push(self, inputs: &mut Vec<INPUT>) {
        match self {
            Self::LeftClick => inputs.extend([mouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0), mouse(MOUSEEVENTF_LEFTUP, 0, 0, 0)]),
            Self::RightClick => inputs.extend([mouse(MOUSEEVENTF_RIGHTDOWN, 0, 0, 0), mouse(MOUSEEVENTF_RIGHTUP, 0, 0, 0)]),
            Self::Key(code) | Self::Volume(code) => inputs.extend([key(code, false, false), key(code, true, false)]),
            Self::Arrow(code) => inputs.extend([key(code, false, true), key(code, true, true)]),
            Self::Close => inputs.extend([
                key(VK_MENU, false, false), key(VK_F4, false, false),
                key(VK_F4, true, false), key(VK_MENU, true, false),
            ]),
        }
    }
}

fn key(code: u16, up: bool, extended: bool) -> INPUT {
    let flags = if up { KEYEVENTF_KEYUP } else { 0 } | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT {
        wVk: code, dwFlags: flags, ..KEYBDINPUT::default()
    }}}
}

/// A key with the scan code of the keyboard in use next to its name.
fn scanned_key(code: u16, up: bool, extended: bool) -> INPUT {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::MapVirtualKeyW;
    let flags = if up { KEYEVENTF_KEYUP } else { 0 } | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT {
        wVk: code, wScan: unsafe { MapVirtualKeyW(u32::from(code), 0) } as u16, dwFlags: flags, ..KEYBDINPUT::default()
    }}}
}

/// A release goes out whatever is in front by then: letting go of a button never does harm, a button left
/// down does. Tests never reach the real keyboard and mouse.
fn send_now(inputs: &[INPUT]) {
    #[cfg(not(test))]
    unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32); }
    #[cfg(test)]
    let _ = inputs;
}

pub(crate) fn open_game_bar(foreground: HWND) -> bool {
    let chord = [key(0x5b, false, false), key(0x47, false, false), key(0x47, true, false), key(0x5b, true, false)];
    unsafe {
        if windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() != foreground { return false; }
        let size = std::mem::size_of::<INPUT>() as i32;
        let sent = SendInput(4, chord.as_ptr(), size);
        if sent > 0 && sent < 4 { SendInput(2, chord[2..].as_ptr(), size); }
        sent == 4
    }
}

fn mouse(flags: u32, data: u32, dx: i32, dy: i32) -> INPUT {
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT {
        dx, dy, mouseData: data, dwFlags: flags, ..MOUSEINPUT::default()
    }}}
}

fn signed_axis(raw: i16) -> f32 { (f32::from(raw) / 32767.0).clamp(-1.0, 1.0) }

fn pointer_vector(x: f32, y: f32) -> [f32; 2] {
    let length = x.hypot(y);
    if length <= DEAD_ZONE { return [0.0, 0.0]; }
    let travel = ((length.min(1.0) - DEAD_ZONE) / (1.0 - DEAD_ZONE)).powf(1.65);
    [x / length * travel, y / length * travel]
}

fn consume(value: &mut f32, added: f32) -> i32 {
    *value += added;
    let whole = value.trunc() as i32;
    *value -= whole as f32;
    whole
}

fn combo_list_class(window: HWND) -> bool {
    let mut name = [0; 16];
    let n = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    n > 0 && name[..n as usize].iter().copied().eq("ComboLBox".encode_utf16())
}

// A dropped Win32 list is its own root, often with no owner. Only accept the
// captured list reported by the focused control of the active dialog.
pub(crate) fn active_combo_list(target: HWND) -> Option<HWND> {
    fn control_class(window: HWND, expected: &str) -> bool {
        let mut name = [0; 32];
        let n = unsafe { RealGetWindowClassW(window, name.as_mut_ptr(), name.len() as u32) };
        n > 0 && name[..n as usize].iter().copied().eq(expected.encode_utf16())
    }

    unsafe {
        let mut pid = 0;
        let tid = GetWindowThreadProcessId(target, &mut pid);
        if tid == 0 || pid == 0 || IsWindowVisible(target) == 0 || IsWindowEnabled(target) == 0 {
            return None;
        }
        let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(tid, &mut gui) == 0 || gui.hwndActive != target { return None; }
        let belongs = |hwnd: HWND| {
            let mut owner = 0;
            !hwnd.is_null() && GetWindowThreadProcessId(hwnd, &mut owner) == tid && owner == pid
                && IsWindowVisible(hwnd) != 0 && IsWindowEnabled(hwnd) != 0
        };
        let (focus, list) = (gui.hwndFocus, gui.hwndCapture);
        if !belongs(list) || !combo_list_class(list) || !belongs(focus) || GetAncestor(focus, GA_ROOT) != target {
            return None;
        }
        // Editable combo boxes focus their Edit child instead of the combo.
        let combo = if control_class(focus, "Edit") { GetParent(focus) } else { focus };
        if !belongs(combo) || !control_class(combo, "ComboBox") { return None; }
        let mut info = COMBOBOXINFO { cbSize: std::mem::size_of::<COMBOBOXINFO>() as u32, ..Default::default() };
        (GetComboBoxInfo(combo, &mut info) != 0 && info.hwndCombo == combo && info.hwndList == list
            && (focus == combo || info.hwndItem == focus)).then_some(list)
    }
}

fn pointer_hit(target: HWND, hit: HWND) -> bool {
    if hit.is_null() || target.is_null() { return false; }
    let root = unsafe { GetAncestor(target, GA_ROOT) };
    let hit_root = unsafe { GetAncestor(hit, GA_ROOT) };
    !root.is_null() && (hit_root == root
        || (combo_list_class(hit) && active_combo_list(root) == Some(hit))
        // A Store app (Microsoft Store, Settings) can draw in a CoreWindow standing beside its frame:
        // the pointer over it is over the app, or no click and no wheel ever reached it.
        || crate::launcher::hosted_surface(root, hit_root))
}

// A Win32 context menu is a separate top-level window. The projected
// surface mirrors combo lists only, so never select an unseen popup there.
fn active_picker_menu(scope: Scope, root: HWND, hit: HWND) -> bool {
    if !matches!(scope, Scope::LaunchConfiguration | Scope::AppDialog)
        || root.is_null() || hit.is_null() { return false; }
    let class_is = |hwnd, expected: &str| {
        let mut name = [0; 8];
        let n = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
        n == 6 && name[..6].iter().copied().eq(expected.encode_utf16())
    };
    if !class_is(hit, "#32768") || !class_is(root, "#32770")
        || crate::launch_curtain::has_projection(root) { return false; }
    unsafe {
        let mut pid = 0;
        let thread = GetWindowThreadProcessId(root, &mut pid);
        if thread == 0 || pid == 0 || GetForegroundWindow() != root { return false; }
        let belongs = |hwnd: HWND| {
            let mut other_pid = 0;
            !hwnd.is_null() && GetWindowThreadProcessId(hwnd, &mut other_pid) == thread && other_pid == pid
                && IsWindowVisible(hwnd) != 0 && IsWindowEnabled(hwnd) != 0
        };
        let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        belongs(hit) && GetGUIThreadInfo(thread, &mut gui) != 0 && belongs(gui.hwndMenuOwner)
            && tracked_picker_menu(root, &gui, GetAncestor(gui.hwndMenuOwner, GA_ROOT))
    }
}

fn tracked_picker_menu(root: HWND, gui: &GUITHREADINFO, owner_root: HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE};
    gui.hwndActive == root && owner_root == root
        && gui.flags & (GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE) == GUI_POPUPMENUMODE
}

#[test]
fn only_a_tracked_menu_of_the_same_dialog_takes_a_click() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE};
    let root = 1usize as HWND;
    let other = 2usize as HWND;
    let mut gui = GUITHREADINFO { hwndActive: root, flags: GUI_POPUPMENUMODE, ..Default::default() };
    assert!(tracked_picker_menu(root, &gui, root));
    assert!(!tracked_picker_menu(root, &gui, other));
    gui.hwndActive = other;
    assert!(!tracked_picker_menu(root, &gui, root));
    gui.hwndActive = root;
    gui.flags |= GUI_SYSTEMMENUMODE;
    assert!(!tracked_picker_menu(root, &gui, root));
    gui.flags = 0;
    assert!(!tracked_picker_menu(root, &gui, root));
}

fn pointer_on(target: HWND, scope: Scope) -> bool {
    let mut point = POINT::default();
    unsafe {
        if GetCursorPos(&mut point) == 0 { return false; }
        let hit = WindowFromPoint(point);
        // The mouse turned on with the shortcut is a real mouse: it reaches whatever is under it. A game's own
        // window standing beside its fullscreen one (Control's 640x250 notice) never took a click otherwise.
        if scope == Scope::Anywhere { return !hit.is_null(); }
        pointer_hit(target, hit) || active_picker_menu(scope, target, hit)
    }
}

pub(crate) fn input_desktop_matches() -> bool {
    fn desktop_name(desktop: HDESK) -> Option<[u16; 128]> {
        let mut name = [0u16; 128];
        let size = std::mem::size_of_val(&name) as u32;
        let mut needed = 0;
        let success = unsafe { GetUserObjectInformationW(desktop, UOI_NAME, name.as_mut_ptr().cast(), size, &mut needed) };
        (success != 0 && name[0] != 0).then_some(name)
    }

    unsafe {
        let input = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if input.is_null() { return false; }
        let name = desktop_name(input);
        CloseDesktop(input);
        let current = GetThreadDesktop(GetCurrentThreadId());
        name.is_some() && name == desktop_name(current)
    }
}

// Compare the real process tokens. A setup can run elevated even though the
// game and Steam are standard-user processes. Unknown access is read-only.
fn integrity(process: windows_sys::Win32::Foundation::HANDLE) -> Option<u32> {
    use windows_sys::Win32::{Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED}, Security::{GetSidSubAuthority,
        GetSidSubAuthorityCount, GetTokenInformation, IsValidSid, TokenIntegrityLevel,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY}, System::Threading::OpenProcessToken};
    let mut token = std::ptr::null_mut();
    unsafe {
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            // An administrator's token can refuse an ordinary process even a query, while the process
            // itself still answers. Such a process of this session runs above Aster.
            return (GetLastError() == ERROR_ACCESS_DENIED && same_session(process)).then_some(TOKEN_REFUSED);
        }
        // Aligned storage for TOKEN_MANDATORY_LABEL and its inline integrity SID.
        let mut data = [0usize; 32];
        let mut size = 0;
        let ok = GetTokenInformation(token, TokenIntegrityLevel, data.as_mut_ptr().cast(),
            std::mem::size_of_val(&data) as u32, &mut size);
        CloseHandle(token);
        if ok == 0 || size < std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32 { return None; }
        let sid = (*data.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        if sid.is_null() || IsValidSid(sid) == 0 { return None; }
        let count = *GetSidSubAuthorityCount(sid);
        (count != 0).then(|| *GetSidSubAuthority(sid, u32::from(count - 1)))
    }
}

/// Stands for a level that could not be read because the token refused this process.
const TOKEN_REFUSED: u32 = u32::MAX;

fn same_session(process: windows_sys::Win32::Foundation::HANDLE) -> bool {
    use windows_sys::Win32::System::{RemoteDesktop::ProcessIdToSessionId, Threading::{GetCurrentProcessId, GetProcessId}};
    let (mut theirs, mut ours) = (u32::MAX, u32::MAX - 1);
    unsafe {
        let pid = GetProcessId(process);
        pid != 0 && ProcessIdToSessionId(pid, &mut theirs) != 0
            && ProcessIdToSessionId(GetCurrentProcessId(), &mut ours) != 0 && theirs == ours
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Access { Normal, Elevated, Unknown }

fn integrity_access(aster: Option<u32>, target: Option<u32>) -> Access {
    const MEDIUM: u32 = 0x2000;
    const HIGH: u32 = 0x3000;
    match (aster, target) {
        (Some(own), Some(other)) if other <= own && other <= MEDIUM => Access::Normal,
        // Task Manager started as administrator refuses Aster its token: it is still elevated.
        (Some(MEDIUM), Some(HIGH | TOKEN_REFUSED)) => Access::Elevated,
        _ => Access::Unknown,
    }
}

pub(crate) fn permits_game_input(window: HWND) -> bool {
    input_access(window) == Access::Normal
}

/// The window in front runs as administrator while Aster runs as the user: Windows keeps Aster's
/// input out of it, and only the signed helper (ui_access.rs) can reach it.
pub(crate) fn elevated(window: HWND) -> bool {
    input_access(window) == Access::Elevated
}

/// Whether process `pid` runs with an administrator's (high) integrity.
pub(crate) fn process_elevated(pid: u32) -> bool {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}};
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() { return false; }
        let level = integrity(handle);
        CloseHandle(handle);
        matches!(level, Some(0x3000 | TOKEN_REFUSED))
    }
}

fn input_access(window: HWND) -> Access {
    use std::sync::{Mutex, OnceLock};
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::{GetCurrentProcess, OpenProcess,
        PROCESS_QUERY_LIMITED_INFORMATION}, UI::WindowsAndMessaging::GetWindowThreadProcessId};
    static OWN: OnceLock<Option<u32>> = OnceLock::new();
    static LAST: Mutex<Option<(u32, u64, Instant, Access)>> = Mutex::new(None);
    if window.is_null() || unsafe { GetForegroundWindow() } != window { return Access::Unknown; }
    let mut pid = 0;
    if unsafe { GetWindowThreadProcessId(window, &mut pid) } == 0 { return Access::Unknown; }
    let Some(birth) = crate::launch_curtain::live_process_creation(pid) else { return Access::Unknown; };
    // The setup and its UAC relaunch are distinct processes. Never reuse a
    // cached decision on the basis of an HWND, executable or PID alone.
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((id, created, checked, allowed)) = *last {
        if id == pid && created == birth && checked.elapsed() < Duration::from_secs(1) { return allowed; }
    }
    let own = *OWN.get_or_init(|| integrity(unsafe { GetCurrentProcess() }));
    let target = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() { return Access::Unknown; }
        let level = integrity(handle);
        CloseHandle(handle);
        level
    };
    let allowed = integrity_access(own, target);
    *last = Some((pid, birth, Instant::now(), allowed));
    allowed
}

fn center_cursor_on_target(window: HWND, scope: Scope) -> bool {
    let mut bounds = RECT::default();
    unsafe {
        if GetForegroundWindow() != window || GetWindowRect(window, &mut bounds) == 0 {
            return false;
        }
        let point = POINT { x: bounds.left.midpoint(bounds.right), y: bounds.top.midpoint(bounds.bottom) };
        let hit = WindowFromPoint(point);
        if hit.is_null() || !pointer_hit(window, hit) || !input_desktop_matches() || GetForegroundWindow() != window {
            return false;
        }
        if !scope.can_control(window) { return false; }
        SetCursorPos(point.x, point.y) != 0
    }
}

// A projected pixel is a fraction of a real pixel. Keep the unspent travel on
// each axis in display units, including on diagonals and direction changes.
fn projected_step(at: POINT, bounds: RECT, scale: f64, motion: [i32; 2], carry: &mut [f64; 2]) -> Option<POINT> {
    if !scale.is_finite() || scale <= 0.0 || bounds.left >= bounds.right || bounds.top >= bounds.bottom {
        *carry = [0.0; 2];
        return None;
    }
    let mut step = |axis: usize, pos: i32, low: i32, high: i32| {
        let travel = carry[axis] + f64::from(motion[axis]);
        let whole = (travel / scale).round_ties_even() as i32;
        let next = pos.saturating_add(whole).clamp(low, high - 1);
        let rest = travel - f64::from(whole) * scale;
        // A held stick must not build up a debt while pushing against an edge.
        carry[axis] = if (next == low && travel < 0.0) || (next == high - 1 && travel > 0.0) {
            0.0
        } else { rest };
        next
    };
    let x = step(0, at.x, bounds.left, bounds.right);
    let y = step(1, at.y, bounds.top, bounds.bottom);
    (x != at.x || y != at.y).then_some(POINT { x, y })
}

pub struct AppController {
    target: Option<(isize, u32, Scope)>,
    armed: bool,
    cursor_ready: bool,
    setup_request: bool,
    deferred_start: bool,
    start_chord: bool,
    held: [bool; CONTROLS.len()],
    /// The mouse buttons and keys this controller is holding down for the pad (Scope::Anywhere).
    latched: [bool; CONTROLS.len()],
    repeat: [Option<Instant>; CONTROLS.len()],
    position: [f32; 2],
    projected_carry: [f64; 2],
    wheel: f32,
    wheel_speed: f32,
    last: Instant,
}

impl Default for AppController {
    fn default() -> Self {
        Self {
            target: None, armed: false, cursor_ready: false, setup_request: false, deferred_start: false, start_chord: false,
            held: [false; CONTROLS.len()], latched: [false; CONTROLS.len()], repeat: [None; CONTROLS.len()],
            position: [0.0, 0.0], projected_carry: [0.0; 2], wheel: 0.0, wheel_speed: 0.0, last: Instant::now(),
        }
    }
}

impl AppController {
    /// Only the private-desktop fixture calls this. The output is a Vec, never OS input.
    #[cfg(test)]
    pub(crate) fn check_private_modal_sample(&mut self, window: HWND, scope: Scope) {
        unsafe extern "C" fn centered(_: *mut c_void, _: i32) -> i16 { 0 }
        unsafe extern "C" fn pressed(pad: *mut c_void, button: i32) -> bool {
            (*pad.cast::<u32>() & (1u32 << button)) != 0
        }
        assert!(matches!(scope, Scope::AppDialog | Scope::GameDialog(_)));
        assert!(!self.ready_for(window, 1, scope));
        let mut tick = |mut buttons: u32, hit: bool| {
            let mut observed = Vec::new();
            self.tick_with(window, scope, 1, (&mut buttons as *mut u32).cast(),
                centered, pressed, |_| hit, |_| unreachable!(), |destination, batch| {
                    assert_eq!(window, destination);
                    assert!(setup_inputs_allowed(batch, || hit));
                    for input in batch {
                        unsafe {
                            if input.r#type == INPUT_KEYBOARD {
                                observed.push((input.r#type, u32::from(input.Anonymous.ki.wVk)));
                            } else {
                                observed.push((input.r#type, input.Anonymous.mi.dwFlags));
                            }
                        }
                    }
                });
            observed
        };
        assert!(tick(1, true).is_empty(), "inherited confirmation");
        assert!(tick(1, true).is_empty());
        assert!(tick(0, true).is_empty());
        assert!(tick(1, false).is_empty());
        assert!(tick(1, true).is_empty(), "no automatic click when the target moves underneath");
        assert!(tick(0, true).is_empty());
        let mut enter = tick(1 << 6, true);
        enter.extend(tick(0, true));
        assert_eq!(enter, [(INPUT_KEYBOARD, u32::from(VK_RETURN)); 2]);
        assert_eq!(tick(1 << 1, true), [(INPUT_KEYBOARD, u32::from(VK_ESCAPE)); 2]);
        assert!(tick(0, true).is_empty());
        assert_eq!(tick(1, true), [(INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN), (INPUT_MOUSE, MOUSEEVENTF_LEFTUP)]);
        assert!(tick(1, true).is_empty(), "the click must not repeat");
    }

    pub fn reset(&mut self) {
        self.release_latched();
        if self.target.is_some() { *self = Self::default(); }
    }

    /// Lets go of every mouse button and key still held for the pad: nothing stays pressed in a game when the
    /// window changes, a panel opens or the pad's mouse is turned off with a button still down.
    fn release_latched(&mut self) {
        for (index, control) in CONTROLS.into_iter().enumerate() {
            if !std::mem::take(&mut self.latched[index]) { continue; }
            if let Some((_, release)) = control.hold() { send_now(&[release]); }
        }
    }

    pub fn ready_for(&self, window: HWND, id: u32, scope: Scope) -> bool {
        self.armed && self.target == Some((window as isize, id, scope))
    }

    pub fn tick(&mut self, window: HWND, scope: Scope, id: u32, pad: *mut c_void, axis: AxisReader, pressed: ButtonReader) -> bool {
        if matches!(scope, Scope::SetupPad | Scope::ElevatedApp) && (!input_desktop_matches() || !scope.game_window_current(window)) {
            self.reset();
            return false;
        }
        let mut clicked = false;
        let mut carry = if self.ready_for(window, id, scope) { self.projected_carry } else { [0.0; 2] };
        let step = self.tick_with(window, scope, id, pad, axis, pressed, |w| pointer_on(w, scope), |w| center_cursor_on_target(w, scope), |window, inputs| {
            // Recheck the foreground at the actual OS-input boundary.
            if !input_desktop_matches() || !scope.can_control(window) || !scope.accepts(window, inputs)
                || unsafe { GetForegroundWindow() } != window { return; }

            // Only replace the final stick move. Keep clicks, keys and wheel
            // in their original order and never clip the system mouse.
            let movement = inputs.last()
                .filter(|event| scope == Scope::LaunchConfiguration && event.r#type == INPUT_MOUSE)
                .map(|event| unsafe { event.Anonymous.mi })
                .filter(|event| event.dwFlags == MOUSEEVENTF_MOVE);
            let projected = movement.and_then(|m| crate::launch_curtain::projected_area(window)
                .map(|(bounds, scale)| (bounds, scale, [m.dx, m.dy])));
            let batch = if projected.is_some() { &inputs[..inputs.len() - 1] } else { inputs };
            if !batch.is_empty() {
                let sent = unsafe { SendInput(batch.len() as u32, batch.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
                if sent != batch.len() as u32 { return; }
                clicked = batch.iter().any(|input| input.r#type == INPUT_MOUSE
                    && unsafe { input.Anonymous.mi.dwFlags & MOUSEEVENTF_LEFTDOWN != 0 });
            }
            let Some((bounds, scale, delta)) = projected else {
                if movement.is_some() { carry = [0.0; 2]; }
                return;
            };
            if !batch.is_empty() && (!input_desktop_matches() || !scope.can_control(window)) { return; }
            let mut at = POINT::default();
            if unsafe { GetCursorPos(&mut at) } == 0 { return; }
            if let Some(next) = projected_step(at, bounds, scale, delta, &mut carry) {
                unsafe { if GetForegroundWindow() == window { SetCursorPos(next.x, next.y); } }
            }
        });
        if step != DialogStep::Stay { step_in_dialog(window, scope, step); }
        self.projected_carry = carry;
        if self.setup_request && scope == Scope::OfferSetup && scope.game_window_current(window)
            && input_desktop_matches() && unsafe { GetForegroundWindow() } == window {
            crate::setup_pad::request(window);
        }
        clicked
    }

    fn tick_with(&mut self, window: HWND, scope: Scope, id: u32, pad: *mut c_void, axis: AxisReader, pressed: ButtonReader,
        pointer_on_window: impl Fn(HWND) -> bool, center_cursor: impl FnOnce(HWND) -> bool, deliver: impl FnOnce(HWND, &[INPUT])) -> DialogStep {
        let now = Instant::now();
        self.setup_request = false;
        let target = Some((window as isize, id, scope));
        let setup = scope.setup_controls();
        if self.target != target {
            self.release_latched();
            if matches!(scope, Scope::Browser | Scope::Application | Scope::ElevatedApp | Scope::AccountPanel)
                && self.target.is_some_and(|(previous, _, previous_scope)| previous == window as isize && previous_scope == scope) {
                self.target = target;
                self.armed = false;
                self.deferred_start = false;
                self.held.fill(false);
                self.repeat.fill(None);
            } else {
                *self = Self { target, ..Self::default() };
            }
        }
        let dt = now.saturating_duration_since(self.last).as_secs_f32().min(0.04);
        self.last = now;
        let seed_on_gesture = setup || matches!(scope, Scope::Browser | Scope::AccountPanel | Scope::Application | Scope::ElevatedApp);
        let [x, y] = pointer_vector(signed_axis(unsafe { axis(pad, 0) }), signed_axis(unsafe { axis(pad, 1) }));
        let scroll = pointer_vector(0.0, signed_axis(unsafe { axis(pad, 3) }))[1];
        let mut buttons = [false; CONTROLS.len()];
        for (index, button) in PAD_BUTTONS.into_iter().enumerate() {
            buttons[index] = unsafe { pressed(pad, button) };
        }
        buttons[11] = unsafe { axis(pad, 4) } > 15000;
        buttons[12] = unsafe { axis(pad, 5) } > 15000;

        // The A pressed to launch an app and the stick used in Aster are neutralized
        // once at the handoff, so opening an app cannot click its first window by itself.
        if !self.armed {
            self.armed = !buttons.iter().any(|&down| down) && x == 0.0 && y == 0.0 && scroll == 0.0;
            return DialogStep::Stay;
        }
        // The ordinary process never moves the pointer or sends keys into
        // elevated setup. Only an isolated new Y press may request assistance.
        if scope == Scope::OfferSetup {
            self.setup_request = buttons[3] && !self.held[3] && buttons.iter().filter(|&&b| b).count() == 1
                && x == 0.0 && y == 0.0 && scroll == 0.0
                && ![4, 5, 7, 8].into_iter().any(|button| unsafe { pressed(pad, button) });
            self.held = buttons;
            return DialogStep::Stay;
        }
        if matches!(scope, Scope::ManualConfiguration | Scope::AssistedSetup) { return DialogStep::Stay; }
        // Home and its chords (volume, screenshots) belong to Aster, which reads the same pad.
        if scope == Scope::ElevatedApp && unsafe { pressed(pad, 5) } {
            self.held = buttons;
            return DialogStep::Stay;
        }

        // If Start can be the first half of Home, defer Enter until
        // release. The native Home gesture resets this controller on a chord.
        if scope == Scope::ElevatedApp {
            // The helper doesn't know which Home shortcut Aster uses, and Aster can't reset it on the
            // chord. Start answers on release, and not at all if a shortcut partner joined it.
            let down = buttons[2];
            if down && [4, 5, 7, 8, 20].into_iter().any(|button| unsafe { pressed(pad, button) }) { self.start_chord = true; }
            buttons[2] = self.deferred_start && !down && !self.start_chord;
            if !down { self.start_chord = false; }
            self.deferred_start = down;
        } else if crate::guide::start_in_home_shortcut() {
            let down = buttons[2];
            buttons[2] = self.deferred_start && !down;
            self.deferred_start = down;
        } else {
            self.deferred_start = false;
        }
        let dx = consume(&mut self.position[0], x * 1100.0 * dt);
        let dy = consume(&mut self.position[1], y * 1100.0 * dt);

        let mut inputs = Vec::new();
        let mut keyboard = Vec::new();
        let mut closing = false;
        let mut step = DialogStep::Stay;

        // Send partial WHEEL_DELTA values instead of inventing discrete wheel notches.
        // Apps that accept high-resolution wheel input scroll at the rate of the stick.
        self.wheel_speed += (-scroll * 2600.0 - self.wheel_speed) * (dt * 16.0).min(1.0);
        let pointer = pointer_on_window(window);
        self.cursor_ready |= pointer;
        if pointer {
            let movement = consume(&mut self.wheel, self.wheel_speed * dt);
            if movement != 0 { inputs.push(mouse(MOUSEEVENTF_WHEEL, movement as u32, 0, 0)); }
        } else {
            self.wheel = 0.0;
        }

        for (index, control) in CONTROLS.into_iter().enumerate() {
            let down = buttons[index];
            // Andrea, 22 Dec: inside a game the pad's mouse moved and scrolled, but its clicks and keys did
            // nothing. A press and its release sent in the same instant is a click for a window, and nothing
            // for a game, which reads its buttons once a frame. With the pad's mouse turned on by hand, a
            // button or key goes down when the pad's does and comes up when it is let go (so it can also be
            // held and dragged), and keys carry their scan code, which games read instead of the key's name.
            if scope == Scope::Anywhere {
                if let Some((press, release)) = control.hold() {
                    let began = down && !self.held[index];
                    let again = down && control.repeats() && self.repeat[index].is_some_and(|at| now >= at);
                    self.held[index] = down;
                    if !down {
                        self.repeat[index] = None;
                        if std::mem::take(&mut self.latched[index]) { send_now(&[release]); }
                        continue;
                    }
                    if !began && !again { continue; }
                    if control.repeats() {
                        self.repeat[index] = Some(now + Duration::from_millis(if began { 360 } else { 55 }));
                    }
                    if control.pointer() && !pointer { continue; }
                    self.latched[index] = true;
                    if control.pointer() { inputs.push(press); } else { keyboard.push(press); }
                    continue;
                }
            }
            let began = down && !self.held[index];
            let held_long_enough = down && self.repeat[index].is_some_and(|at| now >= at);
            self.held[index] = down;
            if !down { self.repeat[index] = None; }
            if !began && !held_long_enough { continue; }
            if control.repeats() {
                self.repeat[index] = Some(now + Duration::from_millis(if began { 360 } else { 55 }));
            }
            if control.pointer() && !pointer { continue; }
            if setup {
                // Keep the app's two mouse buttons and keyboard navigation. A
                // game prompt must never close its owner or send browser keys.
                if buttons.iter().filter(|&&b| b).count() != 1 { continue; }
                match control {
                    Control::LeftClick | Control::RightClick => control.push(&mut inputs),
                    Control::Key(VK_RETURN | VK_ESCAPE) | Control::Arrow(_) => control.push(&mut keyboard),
                    Control::Key(code @ (VK_BROWSER_FORWARD | VK_BROWSER_BACK))
                        if scope == Scope::LaunchConfiguration && began && !self.deferred_start
                            && x == 0.0 && y == 0.0 && scroll == 0.0 && inputs.is_empty()
                            && ![4, 5, 7, 8, 20].into_iter().any(|b| unsafe { pressed(pad, b) }) => {
                        step = if code == VK_BROWSER_FORWARD { DialogStep::Next } else { DialogStep::Previous };
                    }
                    Control::Close => {
                        inputs.clear();
                        closing = true;
                        Control::Key(VK_ESCAPE).push(&mut keyboard);
                    }
                    _ => {}
                }
                continue;
            }
            if matches!(control, Control::Close) && scope == Scope::AccountPanel {
                crate::amazon_games::signin::cancel_for_window(window);
                crate::artwork_account::cancel_for_window(window);
                return DialogStep::Stay;
            }
            if matches!(control, Control::Close) && crate::login_window::owns(window) {
                // A sign-in can disappear between polling and delivery. Address its own
                // window directly so a second Back can never send Alt+F4 to the shell.
                crate::login_window::cancel(window);
                return DialogStep::Stay;
            }
            if matches!(control, Control::Close) && scope == Scope::Anywhere {
                Control::Key(VK_ESCAPE).push(&mut keyboard);
                continue;
            }
            if matches!(control, Control::Close) {
                inputs.clear();
                keyboard.clear();
                control.push(&mut keyboard);
                closing = true;
                break;
            }
            control.push(if control.pointer() { &mut inputs } else { &mut keyboard });
        }

        // The click and wheel use the cursor position we just hit-tested. Windows
        // dispatches the batch in order, so move the cursor after these events.
        if pointer && !pointer_on_window(window) { inputs.clear(); }
        inputs.append(&mut keyboard);
        if !closing {
            // A link or small setup dialog may open away from the mouse. Keep a
            // pointer that's already there. Only the first stick gesture can move it in.
            let seeded = seed_on_gesture && !self.cursor_ready && (x != 0.0 || y != 0.0 || scroll != 0.0)
                && center_cursor(window);
            self.cursor_ready |= seeded;
            if !seeded && (dx != 0 || dy != 0) { inputs.push(mouse(MOUSEEVENTF_MOVE, 0, dx, dy)); }
        }

        if !inputs.is_empty() { deliver(window, &inputs); }
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_window_is_never_driven_as_an_app() {
        let every = [Scope::AccountPanel, Scope::Browser, Scope::Application, Scope::AppDialog,
            Scope::LaunchConfiguration, Scope::ManualConfiguration, Scope::OfferSetup, Scope::AssistedSetup,
            Scope::SetupPad, Scope::ElevatedApp, Scope::SteamPrompt(3)];
        for scope in every {
            // In gameplay nothing of Aster's reaches the pad's target.
            assert!(pad_scope(true, false, Some(scope)).is_none());
            assert!(pad_scope(true, true, Some(scope)).is_none());
            // Outside a game every scope keeps working as before.
            assert!(pad_scope(false, false, Some(scope)) == Some(scope));
        }
        // Over a running game's window: never as an app, an app's dialog, an administrator app or a panel.
        for scope in [Scope::Application, Scope::AppDialog, Scope::ElevatedApp, Scope::AccountPanel] {
            assert!(!scope.allowed_over_game());
            assert!(pad_scope(false, true, Some(scope)).is_none());
        }
        // What a launch raises on top of the game still gets Aster's controls.
        for scope in [Scope::LaunchConfiguration, Scope::ManualConfiguration, Scope::OfferSetup,
            Scope::AssistedSetup, Scope::SetupPad, Scope::SteamPrompt(3), Scope::Browser] {
            assert!(pad_scope(false, true, Some(scope)) == Some(scope));
        }
        assert!(pad_scope(false, true, None).is_none());
        assert!(pad_scope(false, false, None).is_none());
    }

    #[test]
    fn setup_bumpers_request_one_dialog_step_without_keyboard_input() {
        unsafe extern "C" fn centered(_: *mut c_void, _: i32) -> i16 { 0 }
        unsafe extern "C" fn pressed(pad: *mut c_void, button: i32) -> bool {
            (*pad.cast::<u32>() & (1u32 << button)) != 0
        }
        let mut controller = AppController::default();
        let mut sample = |scope, window: usize, id, mut buttons: u32| {
            let mut keys = Vec::new();
            let step = controller.tick_with(window as HWND, scope, id, (&mut buttons as *mut u32).cast(),
                centered, pressed, |_| true, |_| unreachable!(), |_, batch| {
                    for input in batch {
                        assert_eq!(input.r#type, INPUT_KEYBOARD);
                        keys.push(unsafe { input.Anonymous.ki.wVk });
                    }
                });
            (step, keys)
        };
        use DialogStep::{Next, Previous, Stay};
        let (lb, rb) = (1 << 9, 1 << 10);
        let setup = Scope::LaunchConfiguration;
        for (window, id, button, step) in [(1, 1, rb, Next), (2, 1, lb, Previous), (2, 2, rb, Next)] {
            assert_eq!(sample(setup, window, id, button), (Stay, vec![]));
            assert_eq!(sample(setup, window, id, 0), (Stay, vec![]));
            assert_eq!(sample(setup, window, id, button), (step, vec![]));
            assert_eq!(sample(setup, window, id, button), (Stay, vec![]));
        }
        for other in [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 13, 14, 20] {
            sample(setup, 2, 2, 0);
            assert_eq!(sample(setup, 2, 2, rb | (1 << other)), (Stay, vec![]));
            assert_eq!(sample(setup, 2, 2, rb), (Stay, vec![]));
        }
        let dialog = crate::game_dialog::Dialog::test_target();
        for scope in [Scope::ManualConfiguration, Scope::AssistedSetup, Scope::OfferSetup, Scope::SetupPad,
            Scope::AppDialog, Scope::GameDialog(dialog), Scope::SteamPrompt(3)] {
            for button in [lb, rb] {
                sample(scope, 1, 1, 0);
                assert_eq!(sample(scope, 1, 1, button), (Stay, vec![]));
            }
        }
        for scope in [Scope::Application, Scope::Browser, Scope::AccountPanel] {
            for (button, key) in [(lb, VK_BROWSER_BACK), (rb, VK_BROWSER_FORWARD)] {
                sample(scope, 1, 1, 0);
                assert_eq!(sample(scope, 1, 1, button), (Stay, vec![key, key]));
            }
        }
    }

    #[test]
    fn projected_stick_keeps_slow_diagonals_and_reverses_at_edges() {
        let bounds = RECT { left: -500, top: -300, right: -200, bottom: 60 };
        let mut carry = [0.0; 2];
        let mut at = POINT { x: -420, y: -120 };
        for i in 0..120 {
            let delta = [1, if i % 2 == 0 { -1 } else { 0 }];
            at = projected_step(at, bounds, 2.5, delta, &mut carry).unwrap_or(at);
        }
        assert_eq!((at.x, at.y), (-372, -144));
        for _ in 0..30 {
            at = projected_step(at, bounds, 2.5, [-40, 40], &mut carry).unwrap_or(at);
        }
        assert_eq!((at.x, at.y), (-500, 59));
        let back = projected_step(at, bounds, 2.5, [3, -3], &mut carry).unwrap();
        assert_eq!((back.x, back.y), (-499, 58));
        assert!(projected_step(at, bounds, f64::NAN, [40, 50], &mut carry).is_none());
        assert!(projected_step(at, RECT::default(), 1.0, [40, 50], &mut carry).is_none());
    }

    #[test]
    fn combo_popup_requires_a_live_target_and_hit() {
        let none = std::ptr::null_mut();
        assert_eq!(active_combo_list(none), None);
        assert!(!pointer_hit(none, none));
        assert!(!pointer_hit(none, std::ptr::dangling_mut()));
        assert!(!pointer_hit(std::ptr::dangling_mut(), none));
    }

    #[test]
    fn setup_elevation_requires_a_known_pair_of_process_levels() {
        assert_eq!(integrity_access(Some(8192), Some(8192)), Access::Normal);
        assert_eq!(integrity_access(Some(8192), Some(4096)), Access::Normal);
        assert_eq!(integrity_access(Some(8192), Some(12288)), Access::Elevated);
        // A refused token of this session reads as elevated, never as an ordinary app.
        assert_eq!(integrity_access(Some(8192), Some(TOKEN_REFUSED)), Access::Elevated);
        for pair in [(None, Some(12288)), (Some(8192), None), (Some(4096), Some(8192)),
            (Some(12288), Some(12288)), (Some(8192), Some(16384)), (Some(12288), Some(TOKEN_REFUSED)),
            (Some(4096), Some(TOKEN_REFUSED))] {
            assert_eq!(integrity_access(pair.0, pair.1), Access::Unknown);
        }
    }

    #[test]
    fn setup_offer_requires_a_new_y_and_never_moves_clicks_or_answers() {
        unsafe extern "C" fn axis(pad: *mut c_void, index: i32) -> i16 {
            if index == 0 { (*pad.cast::<(u32, i16)>()).1 } else { 0 }
        }
        unsafe extern "C" fn pressed(pad: *mut c_void, button: i32) -> bool {
            (*pad.cast::<(u32, i16)>()).0 & (1u32 << button) != 0
        }
        let y = 1u32 << SDL_GAMEPAD_BUTTON_NORTH;
        let mut controller = AppController::default();
        let mut sample = |scope, id, bits: u32, stick: i16| {
            let mut pad = (bits, stick);
            controller.tick_with(1usize as HWND, scope, id, (&mut pad as *mut (u32, i16)).cast(), axis, pressed,
                |_| unreachable!(), |_| unreachable!(), |_, _| unreachable!());
            controller.setup_request
        };
        for scope in [Scope::ManualConfiguration, Scope::AssistedSetup] {
            assert!(!sample(scope, 2, 0, 0));
            assert!(!sample(scope, 2, y, 0));
            assert!(!sample(scope, 2, 1, i16::MAX));
        }
        let offer = Scope::OfferSetup;
        assert!(!sample(offer, 2, y, 0));
        assert!(!sample(offer, 2, 0, 0));
        assert!(!sample(offer, 2, y | 1, 0));
        assert!(!sample(offer, 2, y, 0));
        assert!(!sample(offer, 2, 0, 0));
        assert!(!sample(offer, 2, y, i16::MAX));
        assert!(!sample(offer, 2, 0, 0));
        assert!(sample(offer, 2, y, 0));
        assert!(!sample(offer, 2, y, 0));
        assert!(!sample(offer, 3, y, 0));
        assert!(!sample(offer, 3, 0, 0));
        assert!(sample(offer, 3, y, 0));
    }

    #[test]
    fn setup_pad_only_emits_the_allowed_inputs_and_never_clicks_outside() {
        unsafe extern "C" fn centered(_: *mut c_void, _: i32) -> i16 { 0 }
        unsafe extern "C" fn pressed(pad: *mut c_void, button: i32) -> bool {
            (*pad.cast::<u32>() & (1u32 << button)) != 0
        }
        let mut controller = AppController::default();
        let mut sample = |mut buttons: u32, inside| {
            let mut result = Vec::new();
            controller.tick_with(1usize as HWND, Scope::SetupPad, 1, (&mut buttons as *mut u32).cast(),
                centered, pressed, |_| inside, |_| unreachable!(), |_, inputs| {
                    assert!(setup_inputs_allowed(inputs, || inside));
                    result.extend_from_slice(inputs);
                });
            result
        };
        assert!(sample(1, true).is_empty());
        assert!(sample(0, true).is_empty());
        assert!(sample(1, false).is_empty());
        assert!(sample(0, true).is_empty());
        let click = sample(1, true);
        assert_eq!(click.len(), 2);
        assert!(!setup_inputs_allowed(&click, || false));
        assert!(sample(0, true).is_empty());
        assert!(sample(1 << 2, false).is_empty());
        assert!(sample(0, true).is_empty());
        let context = sample(1 << 2, true);
        assert_eq!(context.len(), 2);
        assert_eq!(unsafe { context[0].Anonymous.mi.dwFlags }, MOUSEEVENTF_RIGHTDOWN);
        assert_eq!(unsafe { context[1].Anonymous.mi.dwFlags }, MOUSEEVENTF_RIGHTUP);
        assert!(!setup_inputs_allowed(&context, || false));
        for (button, expected) in [(1, VK_ESCAPE), (3, VK_ESCAPE), (6, VK_RETURN), (11, VK_UP), (12, VK_DOWN),
            (13, VK_LEFT), (14, VK_RIGHT)] {
            assert!(sample(0, true).is_empty());
            let pair = sample(1 << button, true);
            assert_eq!(pair.len(), 2);
            assert_eq!(unsafe { pair[0].Anonymous.ki.wVk }, expected);
        }
        for button in [9, 10] {
            assert!(sample(0, true).is_empty());
            assert!(sample(1 << button, true).is_empty());
        }
        for control in [Control::Close, Control::Key(VK_BROWSER_BACK), Control::Volume(VK_VOLUME_UP)] {
            let mut batch = Vec::new();
            control.push(&mut batch);
            assert!(!setup_inputs_allowed(&batch, || true));
        }
        let wheel = [mouse(MOUSEEVENTF_WHEEL, 120, 0, 0)];
        assert!(setup_inputs_allowed(&wheel, || true));
        assert!(!setup_inputs_allowed(&wheel, || false));
    }

    #[test]
    fn desktop_press_actions_generate_balanced_windows_events() {
        let mut inputs = Vec::new();
        for (index, control) in CONTROLS.into_iter().enumerate() {
            inputs.clear();
            control.push(&mut inputs);
            assert_eq!(inputs.len(), if index == 4 { 4 } else { 2 });
            if matches!(index, 0 | 1) {
                let down = unsafe { inputs[0].Anonymous.mi };
                let up = unsafe { inputs[1].Anonymous.mi };
                let expected = match index {
                    0 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                    _ => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                };
                assert_eq!((down.dwFlags, up.dwFlags, down.mouseData), expected);
                assert_eq!(down.mouseData, up.mouseData);
            } else if index == 4 {
                let keys: Vec<_> = inputs.iter().map(|event| unsafe { event.Anonymous.ki.wVk }).collect();
                assert_eq!(keys, [VK_MENU, VK_F4, VK_F4, VK_MENU]);
            } else {
                let expected = [VK_RETURN, VK_ESCAPE, VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_BROWSER_BACK, VK_BROWSER_FORWARD, VK_VOLUME_DOWN, VK_VOLUME_UP];
                let position = [2, 3, 5, 6, 7, 8, 9, 10, 11, 12].iter().position(|&key_index| key_index == index).unwrap();
                let down = unsafe { inputs[0].Anonymous.ki };
                let up = unsafe { inputs[1].Anonymous.ki };
                assert_eq!(down.wVk, expected[position]);
                assert_eq!(up.wVk, down.wVk);
                assert_eq!(down.dwFlags & KEYEVENTF_KEYUP, 0);
                assert_ne!(up.dwFlags & KEYEVENTF_KEYUP, 0);
            }
        }
        assert_eq!(PAD_BUTTONS[9..=10], [9, 10]);
    }

    #[test]
    fn xbox_b_closes_the_focused_app_and_y_sends_escape() {
        assert_eq!(PAD_BUTTONS.iter().position(|&button| button == 1),
            CONTROLS.iter().position(|control| matches!(control, Control::Close)));
        assert_eq!(PAD_BUTTONS.iter().position(|&button| button == 3),
            CONTROLS.iter().position(|control| matches!(control, Control::Key(VK_ESCAPE))));
        assert!(!PAD_BUTTONS.contains(&4));
    }

    #[test]
    fn an_elevated_app_answers_start_on_release_and_leaves_home_chords_to_aster() {
        unsafe extern "C" fn centered(_: *mut c_void, _: i32) -> i16 { 0 }
        unsafe extern "C" fn pressed(pad: *mut c_void, button: i32) -> bool {
            (*pad.cast::<u32>() & (1u32 << button)) != 0
        }
        let window = 1usize as HWND;
        let mut controller = AppController::default();
        let tick = |controller: &mut AppController, mut buttons: u32| {
            let mut keys = Vec::new();
            controller.tick_with(window, Scope::ElevatedApp, 1, (&mut buttons as *mut u32).cast(), centered, pressed,
                |_| true, |_| false, |_, inputs| keys.extend(inputs.iter()
                    .filter(|event| event.r#type == INPUT_KEYBOARD)
                    .map(|event| unsafe { event.Anonymous.ki.wVk })));
            keys
        };
        assert!(tick(&mut controller, 0).is_empty(), "arming");
        assert!(tick(&mut controller, 1 << 6).is_empty(), "Start waits for its release");
        assert_eq!(tick(&mut controller, 0), [VK_RETURN, VK_RETURN]);
        assert!(tick(&mut controller, 1 << 6).is_empty());
        assert!(tick(&mut controller, (1 << 6) | (1 << 4)).is_empty(), "View + Start is a Home shortcut");
        assert!(tick(&mut controller, 0).is_empty(), "no Enter after the shortcut");
        assert!(tick(&mut controller, (1 << 5) | (1 << 1)).is_empty(), "Home chords stay with Aster");
        assert!(tick(&mut controller, 0).is_empty());
        assert_eq!(tick(&mut controller, 1 << 1), [VK_MENU, VK_F4, VK_F4, VK_MENU], "B closes, as in an ordinary app");
    }

    #[test]
    fn xbox_b_cancels_launch_configuration_without_closing_the_application() {
        unsafe extern "C" fn centered(_: *mut c_void, _: i32) -> i16 { 0 }
        unsafe extern "C" fn back(pad: *mut c_void, button: i32) -> bool {
            button == SDL_GAMEPAD_BUTTON_EAST && *pad.cast::<bool>()
        }

        let mut controller = AppController::default();
        let window = 1usize as HWND;
        let mut pressed = false;
        let mut actions = Vec::new();
        let mut tick = |controller: &mut AppController, scope, pressed: &mut bool| {
            controller.tick_with(window, scope, 1, (pressed as *mut bool).cast(), centered, back,
                |_| true, |_| unreachable!(), |target, inputs| {
                    assert_eq!(target, window);
                    actions.extend(inputs.iter().map(|event| unsafe { event.Anonymous.ki.wVk }));
                });
        };
        tick(&mut controller, Scope::LaunchConfiguration, &mut pressed);
        pressed = true;
        tick(&mut controller, Scope::LaunchConfiguration, &mut pressed);
        tick(&mut controller, Scope::Application, &mut pressed);
        pressed = false;
        tick(&mut controller, Scope::Application, &mut pressed);
        pressed = true;
        tick(&mut controller, Scope::Application, &mut pressed);
        assert_eq!(actions, [VK_ESCAPE, VK_ESCAPE, VK_MENU, VK_F4, VK_F4, VK_MENU]);
    }

    #[test]
    fn normalizes_the_stick_and_keeps_fractional_motion() {
        assert_eq!(pointer_vector(0.05, 0.08), [0.0, 0.0]);
        assert_eq!(pointer_vector(1.0, 0.0), [1.0, 0.0]);
        let [diagonal_x, diagonal_y] = pointer_vector(1.0, 1.0);
        assert!((diagonal_x.hypot(diagonal_y) - 1.0).abs() < 0.01);
        let mut remainder = 0.0;
        assert_eq!(consume(&mut remainder, -0.55), 0);
        assert_eq!(consume(&mut remainder, -0.55), -1);
        assert!(remainder.abs() < 0.15);
    }

    #[test]
    fn virtual_pad_neutralizes_each_native_window_handoff() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW};
        let class = "STATIC".encode_utf16().chain([0]).collect::<Vec<_>>();
        let null = std::ptr::null_mut();
        let create = || unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), std::ptr::null(), WS_OVERLAPPEDWINDOW,
            20, 20, 96, 96, null, null, null, null) };
        let first = create();
        let second = create();
        assert!(!first.is_null() && !second.is_null());
        #[derive(Default)]
        struct VirtualPad([bool; 15], [i16; 6]);
        unsafe extern "C" fn axes(pad: *mut c_void, index: i32) -> i16 { (*pad.cast::<VirtualPad>()).1[index as usize] }
        unsafe extern "C" fn buttons(pad: *mut c_void, button: i32) -> bool { (*pad.cast::<VirtualPad>()).0[button as usize] }
        let mut pad = VirtualPad::default();
        let mut controller = AppController::default();
        let mut observed = Vec::new();
        let mut tick = |controller: &mut AppController, window: HWND, pad: &mut VirtualPad, over: bool| {
            controller.tick_with(window, Scope::Application, 1, (pad as *mut VirtualPad).cast(), axes, buttons,
                |_| over, |_| unreachable!(), |target, events| observed.push((target, events.len())));
        };
        pad.0[0] = true;
        tick(&mut controller, first, &mut pad, true); // Held A from opening it.
        pad.0[0] = false;
        tick(&mut controller, first, &mut pad, true);
        pad.0[0] = true;
        tick(&mut controller, first, &mut pad, true);
        tick(&mut controller, second, &mut pad, true); // No inherited click.
        pad.0[0] = false;
        tick(&mut controller, second, &mut pad, true);
        pad.0[0] = true;
        tick(&mut controller, second, &mut pad, false); // Cursor over the background.
        pad.0[13] = true;
        tick(&mut controller, second, &mut pad, false); // D-pad still navigates the native window.
        controller.reset(); // The foreground moved to an untracked game.
        pad.0 = [false; 15];
        pad.1[2] = i16::MAX; // Right stick and RT held during the handoff.
        pad.1[5] = i16::MAX;
        tick(&mut controller, second, &mut pad, true);
        tick(&mut controller, second, &mut pad, true);
        assert!(!controller.armed);
        pad.1[2] = 0;
        tick(&mut controller, second, &mut pad, true);
        assert!(!controller.armed);
        pad.1[5] = 0;
        tick(&mut controller, second, &mut pad, true);
        assert!(controller.armed);
        // Changing the active controller must not inject an inherited click into Settings.
        pad.0[0] = true;
        controller.tick_with(second, Scope::Application, 2, (&mut pad as *mut VirtualPad).cast(), axes, buttons,
            |_| true, |_| unreachable!(), |_, _| panic!("inherited click"));
        assert!(!controller.armed);
        unsafe { DestroyWindow(second); DestroyWindow(first); }
        assert_eq!(observed, [(first, 2), (second, 2)]);
    }

    #[test]
    fn game_dialog_requires_neutral_and_uses_the_app_pointer_not_the_focused_button() {
        let dialog = crate::game_dialog::Dialog::test_target();
        for scope in [Scope::GameDialog(dialog), Scope::AppDialog] {
            check_modal_controls(scope, dialog.handle());
        }
    }

    fn check_modal_controls(scope: Scope, window: HWND) {
        unsafe extern "C" fn centered(_: *mut c_void, _: i32) -> i16 { 0 }
        unsafe extern "C" fn pressed(pad: *mut c_void, button: i32) -> bool {
            (*pad.cast::<u32>() & (1u32 << button)) != 0
        }
        let mut controller = AppController::default();
        let mut tick = |id, mut buttons: u32, inside| {
            let mut observed = Vec::new();
            controller.tick_with(window, scope, id,
                (&mut buttons as *mut u32).cast(), centered, pressed,
                |_| inside, |_| unreachable!(), |_, inputs| {
                    for input in inputs {
                        unsafe {
                            if input.r#type == INPUT_KEYBOARD {
                                observed.push((input.r#type, u32::from(input.Anonymous.ki.wVk)));
                            } else {
                                observed.push((input.r#type, input.Anonymous.mi.dwFlags));
                            }
                        }
                    }
                });
            observed
        };
        let (a, b, x, right) = (1, 1 << 1, 1 << 2, 1 << 14);
        assert!(tick(1, a, false).is_empty()); // Still closing from the dashboard.
        assert!(tick(1, a, false).is_empty());
        assert!(tick(1, 0, false).is_empty());
        assert!(tick(1, a | right, false).is_empty());
        assert!(tick(1, a, false).is_empty()); // Releasing the direction cannot confirm.
        assert!(tick(1, 0, false).is_empty());
        assert_eq!(tick(1, right, false), [(INPUT_KEYBOARD, u32::from(VK_RIGHT)); 2]);
        assert!(tick(1, 0, false).is_empty());
        assert!(tick(1, a, false).is_empty());
        assert!(tick(1, a, true).is_empty()); // Moving back inside cannot click on its own.
        assert!(tick(1, 0, true).is_empty());
        assert_eq!(tick(1, a, true), [(INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN), (INPUT_MOUSE, MOUSEEVENTF_LEFTUP)]);
        assert!(tick(2, b, true).is_empty()); // New pad must also return to neutral.
        assert!(tick(2, 0, true).is_empty());
        assert_eq!(tick(2, b, true), [(INPUT_KEYBOARD, u32::from(VK_ESCAPE)); 2]);
        assert!(tick(2, 0, false).is_empty());
        assert!(tick(2, x, false).is_empty());
        assert!(tick(2, 0, true).is_empty());
        assert_eq!(tick(2, x, true), [(INPUT_MOUSE, MOUSEEVENTF_RIGHTDOWN), (INPUT_MOUSE, MOUSEEVENTF_RIGHTUP)]);
        assert!(tick(2, 0, true).is_empty());
        assert_eq!(tick(2, 1 << 6, true), [(INPUT_KEYBOARD, u32::from(VK_RETURN)); 2]);
    }

    #[test]
    fn native_steam_handoff_rearms_on_new_launch_and_never_uses_enter_for_a() {
        unsafe extern "C" fn centered(_: *mut c_void, _: i32) -> i16 { 0 }
        unsafe extern "C" fn pressed(pad: *mut c_void, button: i32) -> bool {
            (*pad.cast::<u32>() & (1u32 << button)) != 0
        }
        let mut controller = AppController::default();
        let mut sample = |launch, mut bits: u32, inside| {
            let mut observed = Vec::new();
            controller.tick_with(1usize as HWND, Scope::SteamPrompt(launch), 9, (&mut bits as *mut u32).cast(),
                centered, pressed, |_| inside, |_| unreachable!(), |_, batch| {
                    assert!(setup_inputs_allowed(batch, || inside));
                    observed.extend(batch.iter().map(|event| unsafe {
                        if event.r#type == INPUT_MOUSE { event.Anonymous.mi.dwFlags }
                        else { u32::from(event.Anonymous.ki.wVk) }
                    }));
                });
            observed
        };
        for launch in [2, 3] {
            assert!(sample(launch, 1, true).is_empty());
            assert!(sample(launch, 1, true).is_empty());
            assert!(sample(launch, 0, true).is_empty());
            assert!(sample(launch, 1, false).is_empty());
            assert!(sample(launch, 0, true).is_empty());
            assert_eq!(sample(launch, 1, true), [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP]);
            assert!(sample(launch, 0, true).is_empty());
            assert_eq!(sample(launch, 1 << 2, true), [MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP]);
            assert!(sample(launch, 0, true).is_empty());
            assert_eq!(sample(launch, 1 << 1, true), [u32::from(VK_ESCAPE); 2]);
            assert!(sample(launch, 0, true).is_empty());
        }
    }

    #[test]
    fn setup_and_dialog_sticks_match_the_application_after_a_neutral_sample() {
        unsafe extern "C" fn axis(pad: *mut c_void, index: i32) -> i16 {
            (*pad.cast::<[i16; 6]>())[index as usize]
        }
        unsafe extern "C" fn released(_: *mut c_void, _: i32) -> bool { false }
        let dialog = crate::game_dialog::Dialog::test_target();
        for scope in [Scope::Application, Scope::LaunchConfiguration, Scope::SetupPad, Scope::GameDialog(dialog), Scope::SteamPrompt(3)] {
            let mut controller = AppController::default();
            let mut sample = |left, right, inside| {
                let mut axes = [left, 0, 0, right, 0, 0];
                controller.last = Instant::now() - Duration::from_millis(20);
                let mut events = Vec::new();
                controller.tick_with(dialog.handle(), scope, 1, (&mut axes as *mut [i16; 6]).cast(),
                    axis, released, |_| inside, |_| unreachable!(), |_, batch| {
                        assert!(setup_inputs_allowed(batch, || inside));
                        events.extend(batch.iter().map(|event| unsafe { event.Anonymous.mi.dwFlags }));
                    });
                events
            };
            assert!(sample(0, i16::MAX, true).is_empty());
            assert!(sample(0, i16::MAX, true).is_empty());
            assert!(sample(0, 0, true).is_empty());
            assert_eq!(sample(i16::MAX, 0, true), [MOUSEEVENTF_MOVE]);
            assert_eq!(sample(0, i16::MAX, true), [MOUSEEVENTF_WHEEL]);
            assert!(sample(0, i16::MAX, false).is_empty());
        }
    }

    #[test]
    fn small_configuration_keeps_the_real_pointer_and_waits_for_a_fresh_stick_gesture() {
        unsafe extern "C" fn axis(pad: *mut c_void, index: i32) -> i16 {
            if index == 0 { *pad.cast::<i16>() } else { 0 }
        }
        unsafe extern "C" fn released(_: *mut c_void, _: i32) -> bool { false }
        let target = 1usize as HWND;
        for already_inside in [false, true] {
            let mut controller = AppController::default();
            let mut seeds = 0;
            let mut sample = |controller: &mut AppController, mut value: i16, inside| {
                controller.tick_with(target, Scope::LaunchConfiguration, 9,
                    (&mut value as *mut i16).cast(), axis, released, |_| inside,
                    |_| { seeds += 1; true }, |_, events| {
                        assert!(events.iter().all(|input| input.r#type == INPUT_MOUSE
                            && unsafe { input.Anonymous.mi.dwFlags == MOUSEEVENTF_MOVE }));
                    });
            };
            sample(&mut controller, i16::MAX, false);
            assert!(!controller.ready_for(target, 9, Scope::LaunchConfiguration));
            sample(&mut controller, 0, already_inside);
            assert!(controller.ready_for(target, 9, Scope::LaunchConfiguration));
            assert!(!controller.ready_for(target, 10, Scope::LaunchConfiguration));
            sample(&mut controller, i16::MAX, already_inside);
            sample(&mut controller, i16::MAX, false);
            assert_eq!(seeds, if already_inside { 0 } else { 1 });
            controller.reset();
            assert!(!controller.ready_for(target, 9, Scope::LaunchConfiguration));
        }
    }

    #[test]
    fn stick_seeds_cursor_only_on_intent_then_scrolls_target() {
        for scope in [Scope::Browser, Scope::Application] { verify_cursor_handoff(scope); }
    }

    fn verify_cursor_handoff(scope: Scope) {
        use std::cell::{Cell, RefCell};

        unsafe extern "C" fn axes(pad: *mut c_void, axis: i32) -> i16 {
            (*pad.cast::<[i16; 6]>())[axis as usize]
        }
        unsafe extern "C" fn released(_: *mut c_void, _: i32) -> bool { false }

        let target = 1usize as HWND;
        let cursor_over_browser = Cell::new(false);
        let seeds = Cell::new(0);
        let events = RefCell::new(Vec::new());
        let mut controller = AppController::default();
        let mut input = [0i16; 6];
        let tick = |controller: &mut AppController, input: &mut [i16; 6]| {
            controller.last = Instant::now() - Duration::from_millis(20);
            controller.tick_with(target, scope, 1, (input as *mut [i16; 6]).cast(), axes, released,
                |_| cursor_over_browser.get(), |window| {
                    assert_eq!(window, target);
                    seeds.set(seeds.get() + 1);
                    cursor_over_browser.set(true);
                    true
                }, |window, batch| {
                    assert_eq!(window, target);
                    events.borrow_mut().extend_from_slice(batch);
                });
        };

        input[3] = i16::MAX;
        tick(&mut controller, &mut input); // Stick held from Aster.
        input[3] = 0;
        tick(&mut controller, &mut input); // Neutral handshake cannot move the cursor.
        assert_eq!(seeds.get(), 0);
        input[3] = i16::MAX;
        tick(&mut controller, &mut input); // Restore the intended browser's input position.
        assert_eq!(seeds.get(), 1);
        assert!(events.borrow().is_empty());
        tick(&mut controller, &mut input);
        assert!(events.borrow().iter().any(|input| input.r#type == INPUT_MOUSE
            && unsafe { input.Anonymous.mi.dwFlags == MOUSEEVENTF_WHEEL && (input.Anonymous.mi.mouseData as i32) < 0 }));
        cursor_over_browser.set(false);
        events.borrow_mut().clear();
        tick(&mut controller, &mut input); // Later movements by mouse are respected.
        assert_eq!(seeds.get(), 1);
        assert!(events.borrow().is_empty());
    }

    #[test]
    fn tracked_application_maps_left_to_pointer_and_right_to_continuous_wheel() {
        unsafe extern "C" fn axes(pad: *mut c_void, axis: i32) -> i16 {
            (*pad.cast::<[i16; 6]>())[axis as usize]
        }
        unsafe extern "C" fn released(_: *mut c_void, _: i32) -> bool { false }

        let mut controller = AppController::default();
        let mut input = [0i16; 6];
        let mut directions = Vec::new();
        let mut tick = |controller: &mut AppController, input: &mut [i16; 6]| {
            controller.last = Instant::now() - Duration::from_millis(20);
            controller.tick_with(1usize as HWND, Scope::Application, 1, (input as *mut [i16; 6]).cast(), axes, released,
                |_| true, |_| unreachable!(), |_, batch| {
                    for movement in batch {
                        assert_eq!(movement.r#type, INPUT_MOUSE);
                        let mouse = unsafe { movement.Anonymous.mi };
                        directions.push((mouse.dwFlags, mouse.dx.signum(), mouse.dy.signum(), (mouse.mouseData as i32).signum()));
                    }
                });
        };
        tick(&mut controller, &mut input);
        input[0] = i16::MAX;
        tick(&mut controller, &mut input);
        input[0] = 0;
        input[2] = i16::MAX;
        tick(&mut controller, &mut input);
        input[3] = i16::MIN;
        tick(&mut controller, &mut input);
        tick(&mut controller, &mut input);
        assert_eq!(directions, [(MOUSEEVENTF_MOVE, 1, 0, 0), (MOUSEEVENTF_WHEEL, 0, 0, 1), (MOUSEEVENTF_WHEEL, 0, 0, 1)]);
    }
}
