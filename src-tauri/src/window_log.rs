//! Andrea, 21 Dec: «sarebbe meglio che il log raccogliesse davvero almeno il nome delle finestre aperte…
//! sapere cosa si è aperto e quando, e se era in primo piano oppure no». One line in aster.log when a
//! program's window opens, comes to the front and closes, so a report from a player says what was on screen.
//!
//! Only real windows: visible, top level, bigger than a tooltip, looked at once they have settled. The title is
//! written as well, except for programs whose titles are the player's own business (web pages, chats, mail,
//! documents, folders): there only the program's name is kept, because players send this file to others.
//! Steam's windows are all named (Andrea, 23 Dec): which Steam window came up is what a report needs.

use std::{collections::HashMap, sync::Mutex, time::{Duration, Instant}};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
    UI::{
        Accessibility::{SetWinEventHook, HWINEVENTHOOK},
        WindowsAndMessaging::*,
    },
};

/// A window gets its title and its size a moment after Windows shows it.
const SETTLE: Duration = Duration::from_millis(400);
/// More windows than this in a minute are counted, not written.
const LINES_A_MINUTE: u32 = 60;
const LONGEST_TITLE: usize = 120;

static PENDING: Mutex<Vec<(isize, bool, Instant)>> = Mutex::new(Vec::new());
/// The windows where a writing cursor showed, and when: a program says so to Windows when one of its text
/// fields takes the focus, also when it tells nothing else about what it draws (Ubisoft Connect's pages).
static CARETS: Mutex<Vec<(isize, Instant)>> = Mutex::new(Vec::new());
/// Windows' number for «the writing cursor» in a window event (OBJID_CARET).
const WRITING_CURSOR: i32 = -8;

/// A writing cursor showed in this window in the last two minutes: it has a field waiting to be written in.
pub(crate) fn writing_cursor_shown(window: isize) -> bool {
    CARETS.lock().unwrap_or_else(|e| e.into_inner()).iter()
        .any(|(root, at)| *root == window && at.elapsed() < Duration::from_secs(120))
}

/// Programs whose window titles are private: pages, conversations, mail, documents and folders.
const PRIVATE: &[&str] = &["chrome", "msedge", "firefox", "opera", "opera_gx", "brave", "vivaldi", "iexplore", "arc", "zen",
    "librewolf", "waterfox", "chromium", "tor", "msedgewebview2",
    "discord", "discordcanary", "discordptb", "whatsapp", "whatsapp.root", "telegram", "signal", "slack", "teams", "ms-teams",
    "skype", "element", "viber", "messenger", "zoom", "webex",
    "outlook", "olk", "hxoutlook", "thunderbird", "mailspring", "winword", "excel", "powerpnt", "onenote", "acrobat", "acrord32",
    "soffice.bin", "notepad", "notepad++", "obsidian", "notion", "code", "explorer", "windowsterminal", "cmd", "powershell",
    "pwsh", "conhost", "openconsole", "photos", "vlc", "mpc-hc64", "keepass", "keepassxc", "bitwarden", "1password"];

fn program(executable: &str) -> &str {
    let name = executable.rsplit(['\\', '/']).next().unwrap_or(executable);
    name.len().checked_sub(4).filter(|&at| name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(".exe"))
        .map_or(name, |at| &name[..at])
}

/// What of a title goes in the log.
fn shown_title(program: &str, title: &str) -> String {
    let title = title.trim();
    if title.is_empty() { return "no title".into(); }
    let name = program.to_ascii_lowercase();
    if PRIVATE.contains(&name.as_str()) || (name == "applicationframehost" && title.contains(" - ")) { return "title not recorded".into(); }
    // An address, an account or a file path has no place in a log that is sent around.
    if title.contains('@') || title.contains(":\\") || title.contains("://") { return "title not recorded".into(); }
    let short: String = title.chars().take(LONGEST_TITLE).collect();
    format!("«{}»", crate::log::emulation_line(&short))
}

struct Seen { pid: u32, label: String, since: Instant }

/// Andrea, 22 Dec: updating a Steam game from Aster left «una sorta di rettangolino… la finestra di Steam
/// rimpicciolita», which came back each time it was closed and stayed after the update. Steam opens its
/// library minimized by itself for a download asked in silence: nobody opened it, so it goes out of sight.
/// A library the player opened is in front and not minimized, and is never touched here; Steam shows the
/// same window again when the player asks for it.
fn tuck_steam(hwnd: HWND) -> bool {
    if unsafe { IsIconic(hwnd) == 0 || GetForegroundWindow() == hwnd } { return false; }
    if !crate::launch_curtain::steam_window(hwnd) || !crate::launch_curtain::passive_steam_window(hwnd) { return false; }
    unsafe { ShowWindowAsync(hwnd, SW_HIDE) != 0 }
}

/// Without Explorer's taskbar Windows draws every minimized window as a small bar at the bottom left of
/// the screen. Explorer asks Windows to keep them out of sight when it starts; in Gaming Mode there is no
/// Explorer, so Aster asks the same. For this Windows session only, nothing is saved, and Explorer wants
/// the same arrangement when the desktop returns.
fn hide_minimized_bars(asked: &mut bool) {
    if !crate::gaming_mode::active() { *asked = false; return; }
    if *asked { return; }
    *asked = true;
    let mut metrics: MINIMIZEDMETRICS = unsafe { std::mem::zeroed() };
    metrics.cbSize = std::mem::size_of::<MINIMIZEDMETRICS>() as u32;
    let data = (&mut metrics as *mut MINIMIZEDMETRICS).cast();
    unsafe {
        if SystemParametersInfoW(SPI_GETMINIMIZEDMETRICS, metrics.cbSize, data, 0) == 0 || metrics.iArrange & ARW_HIDE != 0 { return; }
        metrics.iArrange |= ARW_HIDE;
        let done = SystemParametersInfoW(SPI_SETMINIMIZEDMETRICS, metrics.cbSize, data, 0) != 0;
        crate::log::info(&format!("window: minimized windows kept off the screen in Gaming Mode, accepted={done}"));
    }
}

#[derive(Default)]
struct Watch {
    /// False while the windows already open when Aster started are listed: those are the player's.
    started: bool,
    open: HashMap<isize, Seen>,
    front: isize,
    minute: Option<Instant>,
    written: u32,
    skipped: u32,
}

impl Watch {
    fn write(&mut self, now: Instant, line: &str) {
        if self.minute.is_none_or(|since| now.saturating_duration_since(since) >= Duration::from_secs(60)) {
            if self.skipped > 0 { crate::log::info(&format!("window: {} more in the last minute", self.skipped)); }
            self.minute = Some(now);
            self.written = 0;
            self.skipped = 0;
        }
        if self.written >= LINES_A_MINUTE { self.skipped += 1; return; }
        self.written += 1;
        crate::log::info(line);
    }

    fn look(&mut self, now: Instant, handle: isize, became_front: bool) {
        let Some((pid, label)) = describe(handle as HWND) else { return };
        let in_front = unsafe { GetForegroundWindow() } as isize == handle;
        let known = self.open.get(&handle).is_some_and(|seen| seen.pid == pid);
        if !known {
            self.write(now, &format!("window opened: {label} front={in_front}"));
            if self.started && !in_front { crate::launcher::window_opened_behind(handle as HWND); }
            if self.started && tuck_steam(handle as HWND) {
                self.write(now, "window: Steam's own minimized window put out of sight");
                return;
            }
        } else if became_front && in_front && self.front != handle {
            self.write(now, &format!("window in front: {label}"));
        }
        if in_front { self.front = handle; }
        let since = self.open.get(&handle).filter(|_| known).map_or(now, |seen| seen.since);
        self.open.insert(handle, Seen { pid, label, since });
    }

    /// Windows that closed or were hidden (a program gone to the tray).
    fn sweep(&mut self, now: Instant) {
        let gone: Vec<isize> = self.open.iter().filter(|(handle, seen)| {
            let hwnd = **handle as HWND;
            let gone = unsafe { IsWindow(hwnd) == 0 || IsWindowVisible(hwnd) == 0 };
            gone || owner(hwnd) != seen.pid
        }).map(|(handle, _)| *handle).collect();
        for handle in gone {
            let Some(seen) = self.open.remove(&handle) else { continue };
            if self.front == handle { self.front = 0; }
            self.write(now, &format!("window closed: {} after {} s", seen.label, now.saturating_duration_since(seen.since).as_secs()));
        }
    }
}

fn owner(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

/// «program «title» 1280x720», for a window a person can see.
fn describe(hwnd: HWND) -> Option<(u32, String)> {
    let mut frame = RECT::default();
    let mut cloaked = 0u32;
    unsafe {
        if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || GetAncestor(hwnd, GA_ROOT) != hwnd || GetWindowRect(hwnd, &mut frame) == 0 { return None; }
        if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(), 4) >= 0 && cloaked != 0 { return None; }
    }
    let minimized = unsafe { IsIconic(hwnd) } != 0;
    let (w, h) = (frame.right - frame.left, frame.bottom - frame.top);
    if !minimized && (w < 120 || h < 60) { return None; }
    let pid = owner(hwnd);
    let title = crate::launcher::window_title(hwnd);
    let executable = crate::launcher::exe_of(pid);
    let name = executable.as_deref().map_or("a protected program", program);
    // The taskbar, menus and other pieces of the shell have no title and belong to nobody's list.
    if title.trim().is_empty() && (name.eq_ignore_ascii_case("explorer") || unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } & WS_EX_TOOLWINDOW as isize != 0) {
        return None;
    }
    let size = if minimized { "minimized".to_owned() } else { format!("{w}x{h}") };
    Some((pid, format!("{name} {} {size}", shown_title(name, &title))))
}

unsafe extern "system" fn event(_: HWINEVENTHOOK, event: u32, hwnd: HWND, object: i32, child: i32, _: u32, _: u32) {
    if object == WRITING_CURSOR && event == EVENT_OBJECT_SHOW && !hwnd.is_null() {
        let root = GetAncestor(hwnd, GA_ROOT) as isize;
        if let Ok(mut carets) = CARETS.try_lock() {
            carets.retain(|(window, at)| *window != root && at.elapsed() < Duration::from_secs(120));
            if carets.len() < 32 { carets.push((root, Instant::now())); }
        }
        return;
    }
    if object != OBJID_WINDOW || child != 0 || hwnd.is_null() { return; }
    // Controls inside a window are shown all the time: only top-level windows are looked at.
    if event == EVENT_OBJECT_SHOW && GetAncestor(hwnd, GA_ROOT) != hwnd { return; }
    let Ok(mut pending) = PENDING.try_lock() else { return };
    let front = event == EVENT_SYSTEM_FOREGROUND;
    if let Some(waiting) = pending.iter_mut().find(|item| item.0 == hwnd as isize) { waiting.1 |= front; return; }
    if pending.len() < 256 { pending.push((hwnd as isize, front, Instant::now() + SETTLE)); }
}

unsafe extern "system" fn already_open(hwnd: HWND, data: LPARAM) -> i32 {
    (*(data as *mut Vec<isize>)).push(hwnd as isize);
    1
}

/// Starts the watch once, on its own quiet thread.
pub(crate) fn start() {
    let _ = std::thread::Builder::new().name("Aster window log".into()).spawn(|| unsafe {
        let mut watch = Watch::default();
        let mut present: Vec<isize> = Vec::new();
        EnumWindows(Some(already_open), (&mut present as *mut Vec<isize>) as LPARAM);
        let now = Instant::now();
        for handle in present { watch.look(now, handle, false); }
        watch.started = true;
        let mut bars_asked = false;
        let hooks = [EVENT_SYSTEM_FOREGROUND, EVENT_OBJECT_SHOW].map(|id|
            SetWinEventHook(id, id, std::ptr::null_mut(), Some(event), 0, 0, WINEVENT_OUTOFCONTEXT));
        if hooks.iter().all(|hook| hook.is_null()) { crate::log::warn("window log: Windows refused the watch"); return; }
        let mut swept = now;
        loop {
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 500, QS_ALLINPUT);
            let mut message = std::mem::zeroed::<MSG>();
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 { DispatchMessageW(&message); }
            let now = Instant::now();
            let due: Vec<_> = {
                let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
                let due = pending.iter().filter(|item| item.2 <= now).copied().collect();
                pending.retain(|item| item.2 > now);
                due
            };
            for (handle, front, _) in due { watch.look(now, handle, front); }
            if now.saturating_duration_since(swept) >= Duration::from_secs(1) {
                swept = now;
                watch.sweep(now);
                hide_minimized_bars(&mut bars_asked);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launcher_is_named_and_private_titles_are_not() {
        assert_eq!(program(r"C:\Program Files\EA\EADesktop.exe"), "EADesktop");
        assert_eq!(program("tool"), "tool");
        assert_eq!(shown_title("EADesktop", " EA "), "«EA»");
        assert_eq!(shown_title("NFSHeat", ""), "no title");
        assert_eq!(shown_title("chrome", "My bank - Google Chrome"), "title not recorded");
        assert_eq!(shown_title("Discord", "@friend"), "title not recorded");
        assert_eq!(shown_title("explorer", "Documents"), "title not recorded");
        assert_eq!(shown_title("steamwebhelper", "Special Offers"), "«Special Offers»");
        assert_eq!(shown_title("steamwebhelper", "Steam"), "«Steam»");
        for private in ["someone@example.com", r"C:\Users\someone\save", "https://example.com/x"] {
            assert_eq!(shown_title("launcher", private), "title not recorded");
        }
        assert!(shown_title("launcher", &"a".repeat(400)).chars().count() <= LONGEST_TITLE + 2);
    }

    #[test]
    fn a_flood_of_windows_is_counted_not_written() {
        let mut watch = Watch::default();
        let now = Instant::now();
        for _ in 0..LINES_A_MINUTE + 5 { watch.write(now, "window opened: test"); }
        assert_eq!((watch.written, watch.skipped), (LINES_A_MINUTE, 5));
        watch.write(now + Duration::from_secs(61), "window opened: test");
        assert_eq!((watch.written, watch.skipped), (1, 0));
    }
}
