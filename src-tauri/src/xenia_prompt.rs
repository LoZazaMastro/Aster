//! Keep the first-run question inside the launch curtain. Only the exact
//! message box of the process that Aster just started can receive an answer.
use std::{sync::{atomic::{AtomicU64, Ordering}, Mutex}, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter, Manager, Webview};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::{Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, GetClassNameW, GetDlgItem, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SendMessageTimeoutW,
        SMTO_ABORTIFHUNG, WM_COMMAND, WM_GETTEXT,
    }},
};

const YES: i32 = 6;
const NO: i32 = 7;
const STALE: &str = "This Xenia question has changed.";
static CURRENT: Mutex<Option<Prompt>> = Mutex::new(None);
static VERSION: AtomicU64 = AtomicU64::new(0);

pub(crate) fn presented() -> bool {
    CURRENT.lock().unwrap_or_else(|err| err.into_inner()).is_some()
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Dialog { hwnd: isize, pid: u32, birth: u64, thread: u32 }

struct Prompt { id: String, serial: u64, version: u64, dialog: Dialog, answered: bool }

fn class(hwnd: HWND, expected: &str) -> bool {
    let mut buffer = [0; 32];
    let count = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    buffer[..count.max(0) as usize].iter().copied().eq(expected.encode_utf16())
}

fn caption(hwnd: HWND, expected: &str) -> bool {
    let mut buffer = [0; 32];
    let count = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    buffer[..count.max(0) as usize].iter().copied().eq(expected.encode_utf16())
}

fn disclaimer(message: &str) -> bool {
    let text = message.split_whitespace().collect::<Vec<_>>().join(" ");
    text.starts_with("DISCLAIMER: Xenia")
        && text.contains("support is unavailable for illegally obtained software.")
        && text.ends_with("Would you like to open it?")
}

fn has_disclaimer(hwnd: HWND) -> bool {
    unsafe extern "system" fn read_child(child: HWND, result: LPARAM) -> i32 {
        if !class(child, "Static") { return 1; }
        let mut buffer = [0; 512];
        let mut size = 0;
        if unsafe { SendMessageTimeoutW(child, WM_GETTEXT, buffer.len(), buffer.as_mut_ptr() as LPARAM,
            SMTO_ABORTIFHUNG, 60, &mut size) } != 0 && size < buffer.len()
            && disclaimer(&String::from_utf16_lossy(&buffer[..size])) {
            unsafe { *(result as *mut bool) = true; }
            return 0;
        }
        1
    }
    let mut found = false;
    unsafe { EnumChildWindows(hwnd, Some(read_child), &mut found as *mut bool as LPARAM); }
    found
}

impl Dialog {
    fn checked(hwnd: HWND, pid: u32, birth: u64) -> Option<Self> {
        if unsafe { IsWindowVisible(hwnd) } == 0 || !class(hwnd, "#32770") || !caption(hwnd, "Xenia") { return None; }
        let mut owner = 0;
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        if thread == 0 || owner != pid || crate::launch_curtain::live_process_creation(pid) != Some(birth) { return None; }
        let dialog = Self { hwnd: hwnd as isize, pid, birth, thread };
        (dialog.button(YES).is_some() && dialog.button(NO).is_some() && has_disclaimer(hwnd)).then_some(dialog)
    }

    fn button(self, id: i32) -> Option<HWND> {
        if !matches!(id, YES | NO) { return None; }
        let item = unsafe { GetDlgItem(self.hwnd as HWND, id) };
        let mut pid = 0;
        (!item.is_null() && class(item, "Button") && unsafe { IsWindowEnabled(item) } != 0
            && unsafe { GetWindowThreadProcessId(item, &mut pid) } == self.thread && pid == self.pid).then_some(item)
    }
}

fn find(pid: u32, birth: u64) -> Option<Dialog> {
    struct Search { pid: u32, birth: u64, found: Option<Dialog> }
    unsafe extern "system" fn visit(hwnd: HWND, context: LPARAM) -> i32 {
        let search = unsafe { &mut *(context as *mut Search) };
        if let Some(dialog) = Dialog::checked(hwnd, search.pid, search.birth) {
            search.found = Some(dialog);
            return 0;
        }
        1
    }
    let mut search = Search { pid, birth, found: None };
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM); }
    search.found
}

impl Prompt {
    fn notice(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id, "launch": self.serial, "provider": "xenia", "phase": "proxy", "responding": self.answered,
            "prompt": { "launch": self.serial, "version": self.version, "title": "Xenia", "text": [],
                "controls": [
                    { "id": NO, "name": "Continue without the guide", "kind": "button", "enabled": true },
                    { "id": YES, "name": "Open the Xenia guide", "kind": "button", "enabled": true },
                ]
            }
        })
    }
}

pub(crate) struct Frame { app: AppHandle, id: String, serial: u64, dialog: Option<Dialog>, probe_at: Instant }

impl Frame {
    pub(crate) fn new(app: &AppHandle, id: &str, serial: u64) -> Self {
        Self { app: app.clone(), id: id.into(), serial, dialog: None, probe_at: Instant::now() }
    }

    pub(crate) fn advance(&mut self, pid: u32, birth: u64) -> Option<HWND> {
        let now = Instant::now();
        if now < self.probe_at { return self.dialog.map(|dialog| dialog.hwnd as HWND); }
        self.probe_at = now + Duration::from_millis(200);
        let next = find(pid, birth);
        if next != self.dialog {
            self.release();
            if let Some(dialog) = next {
                let prompt = Prompt { id: self.id.clone(), serial: self.serial,
                    version: VERSION.fetch_add(1, Ordering::Relaxed) + 1, dialog, answered: false };
                let notice = prompt.notice();
                *CURRENT.lock().unwrap_or_else(|err| err.into_inner()) = Some(prompt);
                self.dialog = Some(dialog);
                let _ = self.app.emit_to("main", "game-launch-dialog", notice);
                crate::log::info("Xenia first-run question shown in Aster");
            }
        }
        self.dialog.map(|dialog| dialog.hwnd as HWND)
    }

    pub(crate) fn release(&mut self) {
        if self.dialog.take().is_none() { return; }
        let mut current = CURRENT.lock().unwrap_or_else(|err| err.into_inner());
        if current.as_ref().is_some_and(|prompt| prompt.serial == self.serial) {
            *current = None;
            let _ = self.app.emit_to("main", "game-launch-dialog", serde_json::json!({
                "id": self.id, "launch": self.serial, "provider": "xenia", "phase": "closed",
                "responding": false, "prompt": null
            }));
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) { self.release(); }
}

#[tauri::command]
pub(crate) fn xenia_launch_prompt(webview: Webview, id: String) -> Option<serde_json::Value> {
    if webview.label() != "main" { return None; }
    CURRENT.lock().unwrap_or_else(|err| err.into_inner()).as_ref()
        .filter(|prompt| prompt.id == id && crate::launch_curtain::accepts_steam_prompt(prompt.serial))
        .map(Prompt::notice)
}

#[tauri::command]
pub(crate) async fn xenia_launch_respond(webview: Webview, launch: u64, version: u64, control_id: i32) -> Result<(), &'static str> {
    if webview.label() != "main" || !matches!(control_id, YES | NO) { return Err(STALE); }
    tauri::async_runtime::spawn_blocking(move || {
        let mut current = CURRENT.lock().unwrap_or_else(|err| err.into_inner());
        let state = current.as_mut().filter(|state| state.serial == launch && state.version == version && !state.answered).ok_or(STALE)?;
        let target = state.dialog;
        let hwnd = target.hwnd as HWND;
        if Dialog::checked(hwnd, target.pid, target.birth) != Some(target)
            || !crate::launch_curtain::accepts_steam_prompt(launch) {
            return Err(STALE);
        }
        let button = target.button(control_id).ok_or(STALE)?;
        // Arm before the post: Xenia can close its question and change focus immediately.
        if control_id == NO {
            if let Ok(main) = webview.window().hwnd() {
                crate::launch_curtain::arm_xenia_handoff(launch, main.0 as HWND, hwnd, target.pid, target.birth);
            }
        }
        if unsafe { PostMessageW(hwnd, WM_COMMAND, control_id as usize, button as LPARAM) } == 0 {
            crate::launch_curtain::clear_xenia_handoff(launch);
            return Err(STALE);
        }
        state.answered = true;
        let _ = webview.app_handle().emit_to("main", "game-launch-dialog", state.notice());
        Ok(())
    }).await.unwrap_or(Err(STALE))
}

#[tauri::command]
pub(crate) async fn xenia_launch_cancel(webview: Webview, launch: u64, version: u64) -> Result<(), &'static str> {
    if webview.label() != "main" { return Err(STALE); }
    tauri::async_runtime::spawn_blocking(move || {
        let (id, dialog) = {
            let current = CURRENT.lock().unwrap_or_else(|err| err.into_inner());
            let state = current.as_ref().filter(|state| state.serial == launch && state.version == version).ok_or(STALE)?;
            let dialog = state.dialog;
            if Dialog::checked(dialog.hwnd as HWND, dialog.pid, dialog.birth) != Some(dialog)
                || !crate::launch_curtain::accepts_steam_prompt(launch)
                || !crate::launch_curtain::cancel_before_game(launch, crate::audio_devices::GameProcess {
                    pid: dialog.pid, created: dialog.birth,
                }).map_err(|_| STALE)? {
                return Err(STALE);
            }
            (state.id.clone(), dialog)
        };
        // WM_CLOSE on the message box would count as an answer to Xenia.
        let deadline = Instant::now() + Duration::from_secs(2);
        while crate::launch_curtain::live_process_creation(dialog.pid) == Some(dialog.birth) {
            if Instant::now() >= deadline { return Err(STALE); }
            std::thread::sleep(Duration::from_millis(25));
        }
        crate::launcher::discard_pending_child(webview.app_handle(), &id,
            crate::audio_devices::GameProcess { pid: dialog.pid, created: dialog.birth });
        Ok(())
    }).await.unwrap_or(Err(STALE))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_the_first_run_question_from_an_unrelated_dialog() {
        let message = "DISCLAIMER: Xenia.\r\nSupport: support is unavailable for illegally obtained software.\n\nWould you like to open it?";
        assert!(disclaimer(message));
        assert!(!disclaimer("Would you like to open it?"));
        assert!(!disclaimer(&format!("{message} Another question.")));
    }
}
