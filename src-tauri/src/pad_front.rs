// Aster, © 2026 LoZazaMastro. GPL-3.0-or-later with the terms in NOTICE.md: keep this line.
//! Who the pad belongs to while Aster's window is not the one in front.
//!
//! Andrea, 23 Dec: a program opened from a game's folder was in front, with the pad's mouse on, and the pad
//! moved Aster's page behind it. Aster only stepped aside for the programs it knows. It now steps aside for
//! any program really in front of it, and the pad's mouse stays with the programs that program opens.

use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    Graphics::{Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED}, Gdi::{GetMonitorInfoW, IntersectRect, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST}},
    UI::{Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetLayeredWindowAttributes, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
        IsHungAppWindow, IsIconic, IsWindowVisible, GWL_EXSTYLE, GWL_STYLE, GW_HWNDPREV, LWA_ALPHA, WS_CAPTION,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    }},
};

fn owner(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    pid
}

fn class(window: HWND) -> String {
    let mut name = [0u16; 64];
    let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) }.max(0) as usize;
    String::from_utf16_lossy(&name[..length])
}

/// The desktop and the taskbar: in front of nothing the person is using.
fn shell(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "ForegroundStaging" | "Ghost" | "")
}

/// A window the person can see: a hidden, cloaked or fully transparent one never takes the pad.
fn seen(window: HWND) -> Option<RECT> {
    unsafe {
        if window.is_null() || IsWindowVisible(window) == 0 || IsIconic(window) != 0 { return None; }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(), 4) >= 0 && cloaked != 0 { return None; }
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        if style & WS_EX_LAYERED != 0 {
            if style & WS_EX_TRANSPARENT != 0 { return None; }
            let (mut alpha, mut flags) = (255u8, 0u32);
            if GetLayeredWindowAttributes(window, std::ptr::null_mut(), &mut alpha, &mut flags) != 0
                && flags & LWA_ALPHA != 0 && alpha == 0 { return None; }
        }
        let mut rect = RECT::default();
        (GetWindowRect(window, &mut rect) != 0 && rect.right - rect.left >= 64 && rect.bottom - rect.top >= 48).then_some(rect)
    }
}

fn above(window: HWND, other: HWND) -> bool {
    let mut current = window;
    for _ in 0..600 {
        current = unsafe { GetWindow(current, GW_HWNDPREV) };
        if current.is_null() { return false; }
        if current == other { return true; }
    }
    false
}

/// Another program's window stands in front of Aster's page. On another screen it does not: Aster is still
/// there to be used.
pub(crate) fn covers(main: HWND, front: HWND) -> bool {
    if front == main || owner(front) == std::process::id() || shell(&class(front)) { return false; }
    let Some(theirs) = seen(front) else { return false };
    // Aster's own window hidden or minimized: nothing of it to move, whatever is in front.
    let Some(ours) = seen(main) else { return true };
    let mut shared = RECT::default();
    let overlap = unsafe { IntersectRect(&mut shared, &theirs, &ours) } != 0;
    overlap && shared.right - shared.left >= 48 && shared.bottom - shared.top >= 48 && !above(front, main)
}

/// A window without a frame over the whole screen, as a game's is: the pad's mouse never follows into one.
pub(crate) fn bare_fullscreen(window: HWND) -> bool {
    unsafe {
        if GetWindowLongPtrW(window, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION { return false; }
        let mut rect = RECT::default();
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetWindowRect(window, &mut rect) != 0
            && GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info) != 0
            && rect.left <= info.rcMonitor.left && rect.top <= info.rcMonitor.top
            && rect.right >= info.rcMonitor.right && rect.bottom >= info.rcMonitor.bottom
    }
}

/// Whether a window may take over the pad's mouse from the program that opened it.
pub(crate) fn may_follow(window: HWND) -> bool {
    !shell(&class(window)) && !bare_fullscreen(window)
}

/// The desktop's own process: it is the parent of everything started by hand, so nothing is «opened by it».
fn shell_process() -> u32 {
    let desktop = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetShellWindow() };
    if desktop.is_null() { 0 } else { owner(desktop) }
}

/// The first of `ancestors` that started `pid`, directly or through other programs.
pub(crate) fn opened_by(pid: u32, ancestors: &[u32]) -> Option<u32> {
    if pid == 0 || ancestors.is_empty() { return None; }
    lineage(pid, ancestors, shell_process(), &crate::game_process::parents(), crate::launch_curtain::live_process_creation)
}

fn lineage(pid: u32, ancestors: &[u32], shell: u32, programs: &[(u32, u32)], born: impl Fn(u32) -> Option<u64>) -> Option<u32> {
    let mut child = pid;
    let mut age = born(pid)?;
    for _ in 0..12 {
        let parent = programs.iter().find(|(id, _)| *id == child)?.1;
        if parent == 0 || parent == child || parent == shell { return None; }
        // A process id used again by a later program is not a parent.
        let older = born(parent).filter(|&born| born <= age)?;
        if ancestors.contains(&parent) { return Some(parent); }
        (child, age) = (parent, older);
    }
    None
}

/// Windows was left with no window in front (a program opened a window without giving it the focus): the
/// keyboard, the mouse clicks' focus and the pad reach nobody. The window the person sees gets the front.
#[derive(Default)]
pub(crate) struct Nobody { since: Option<Instant>, tries: u8 }

impl Nobody {
    pub(crate) fn due(&mut self, now: Instant, nobody: bool) -> bool {
        if !nobody { *self = Self::default(); return false; }
        let since = *self.since.get_or_insert(now);
        if self.tries >= 3 || now.duration_since(since) < Duration::from_millis(350 + 700 * u64::from(self.tries)) { return false; }
        self.tries += 1;
        true
    }
}

pub(crate) fn give_front(last: u32) {
    struct Search { found: Vec<(HWND, u32)> }
    unsafe extern "system" fn visit(window: HWND, search: LPARAM) -> i32 {
        let search = &mut *(search as *mut Search);
        let pid = owner(window);
        // What stands under Aster's own page is not what the person sees.
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        let ordinary = style & (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) == 0;
        if pid == std::process::id() {
            return i32::from(!(ordinary && seen(window).is_some() && bare_fullscreen(window)));
        }
        if ordinary && IsWindowEnabled(window) != 0 && IsHungAppWindow(window) == 0
            && seen(window).is_some() && !shell(&class(window)) {
            search.found.push((window, pid));
        }
        1
    }
    let mut search = Search { found: Vec::new() };
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
    // The window just opened by the program that was in front comes before that program's own.
    let choice = search.found.iter().find(|(_, pid)| *pid != last && opened_by(*pid, &[last]).is_some())
        .or_else(|| search.found.first());
    let Some(&(window, pid)) = choice else { return };
    if !unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.is_null() { return; }
    let given = crate::launcher::focus_window_firmly(window);
    crate::log::info(&format!("no window in front: given to pid={pid} class={} accepted={given} last_pid={last}", class(window)));
}

/// What the log says of a window in front.
pub(crate) fn describe(window: HWND) -> String {
    if window.is_null() { return "none".into(); }
    format!("pid={} class={}", owner(window), class(window))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_belongs_to_the_one_that_opened_it_and_never_to_the_desktop() {
        let programs = [(10, 1), (20, 10), (30, 20), (40, 1), (50, 60), (60, 50)];
        let born = |pid| match pid { 1 => Some(1), 10 => Some(10), 20 => Some(20), 30 => Some(30), 40 => Some(40), 50 | 60 => Some(5), _ => None };
        assert_eq!(lineage(30, &[10], 1, &programs, born), Some(10));
        assert_eq!(lineage(30, &[20], 1, &programs, born), Some(20));
        assert_eq!(lineage(40, &[1], 1, &programs, born), None);
        assert_eq!(lineage(40, &[10], 1, &programs, born), None);
        // A loop of reused ids ends.
        assert_eq!(lineage(50, &[10], 1, &programs, born), None);
        // The parent's id now belongs to a younger program.
        assert_eq!(lineage(20, &[10], 1, &programs, |pid| Some(if pid == 10 { 99 } else { 20 })), None);
    }

    #[test]
    fn nobody_in_front_is_answered_after_a_moment_and_three_times_at_most() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut nobody = Nobody::default();
        assert!(!nobody.due(at(0), true));
        assert!(!nobody.due(at(200), true));
        assert!(nobody.due(at(360), true));
        assert!(!nobody.due(at(400), true));
        assert!(nobody.due(at(1060), true));
        assert!(nobody.due(at(1800), true));
        assert!(!nobody.due(at(9000), true));
        assert!(!nobody.due(at(9100), false));
        assert!(!nobody.due(at(9200), true));
        assert!(nobody.due(at(9600), true));
    }
}
