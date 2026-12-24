//! A GOG game's own message box that offers nothing but OK.
//!
//! Andrea, 21 Dec: inside Control and Mafia (GOG) a box said that the progress of the locked
//! achievements could not be restored and would be reset, with a single OK, over a black screen, and
//! it could not be pressed, not even with the pad's mouse and keyboard. Both games carry the GOG
//! Galaxy SDK (Galaxy64.dll) and no Galaxy client runs on this PC; the box belongs to the game's own
//! process. It is a plain Windows message box that the game's fullscreen window covers: the pointer
//! lands on the black game surface, and the box is not owned by the game's window, so the game dialog
//! routing (game_dialog.rs) does not take it either.
//!
//! The rule is the one Aster already follows for Steam's one-way notices (steam_dialog_frame.rs):
//! a box whose only way on is OK is answered by Aster, as anyone would, because pressing it chooses
//! nothing. Only while a GOG game Aster follows is running, only for a standard message box of that
//! game's own processes, and only when its sole control is one push button labelled OK. A box with a
//! second button, a check box, a text field or anything else stays the player's. What it said is shown
//! as an Aster notice, so nothing is lost.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use windows_sys::Win32::{
    Foundation::{GetLastError, HWND, LPARAM},
    UI::{
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::{
            EnumChildWindows, EnumWindows, GetClassNameW, GetDlgCtrlID, GetForegroundWindow, GetParent,
            GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
            GetWindowTextLengthW, LoadIconW, SendMessageTimeoutW,
            PostMessageW, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, BS_TYPEMASK, GWL_STYLE, IDCANCEL, IDI_ERROR, IDOK,
            SMTO_ABORTIFHUNG, WM_COMMAND,
        },
    },
};

use crate::failure::{self, Code};

const POLL: Duration = Duration::from_millis(400);
/// A box is answered once it has stayed the same for this long, never while it is being built.
const SETTLE: Duration = Duration::from_millis(700);
/// Time for the game to close the box after OK before Aster says it could not.
const CLOSE_WAIT: Duration = Duration::from_millis(1500);
/// After the game ends, the watch waits this long for a process that restarts itself.
const AFTER_EXIT: Duration = Duration::from_secs(10);
const ATTEMPTS: u8 = 2;
/// The whole text of the box goes to the notice, so the history can keep all of it; the banner
/// shortens it by itself. The limit only stops a box that isn't a message at all.
const MAX_TEXT: usize = 16_000;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Closed<'a> {
    game_id: &'a str,
    name: &'a str,
    text: &'a str,
    /// The box was the game reporting an error, not a plain notice.
    error: bool,
}

fn class_of(hwnd: HWND) -> String {
    let mut name = [0u16; 32];
    let count = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..count.max(0) as usize])
}

fn text_of(hwnd: HWND) -> String {
    // As long as the text really is: a fixed 1024 used to cut a long message short.
    let length = unsafe { GetWindowTextLengthW(hwnd) }.clamp(0, 32_000) as usize;
    let mut text = vec![0u16; length.max(255) + 1];
    let count = unsafe { GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) };
    String::from_utf16_lossy(&text[..count.max(0) as usize])
}

const SS_TYPEMASK: isize = 0x1F;
const SS_ICON: isize = 0x3;
const STM_GETICON: u32 = 0x0171;

/// Whether an icon control of a message box shows Windows' error icon (MB_ICONERROR). The system
/// icons are shared by every program, so the box's icon is the very one Aster gets for IDI_ERROR.
fn shows_error_icon(control: HWND) -> bool {
    unsafe {
        if GetWindowLongPtrW(control, GWL_STYLE) & SS_TYPEMASK != SS_ICON { return false; }
        let mut icon = 0usize;
        // With a time limit: a game that stopped answering must not stop the watch.
        if SendMessageTimeoutW(control, STM_GETICON, 0, 0, SMTO_ABORTIFHUNG, 200, &mut icon) == 0 || icon == 0 { return false; }
        let error = LoadIconW(std::ptr::null_mut(), IDI_ERROR);
        !error.is_null() && icon == error as usize
    }
}

/// A box that reports an error: it carries the error icon, or its title says so. The title is the
/// fallback for boxes drawn with an icon of their own; the words are the ones Windows and games
/// use in the languages Aster is most used in.
fn reports_error(error_icon: bool, title: &str) -> bool {
    let title = title.to_lowercase();
    error_icon || ["error", "errore", "erreur", "fehler", "ошибка", "fatal", "crash", "exception", "assert"]
        .iter().any(|word| title.contains(word))
}

/// «&OK», «OK.» and the Cyrillic «ОК» read as the plain word.
fn only_closes(label: &str) -> bool {
    let label = label.replace('&', "").trim().trim_end_matches(['.', '…']).trim().to_lowercase();
    matches!(label.as_str(), "ok" | "ок")
}

/// What a message box holds: its text and its push buttons. None as soon as anything else is in it.
#[derive(Default)]
struct Contents { text: Vec<String>, buttons: Vec<(HWND, i32, String, bool)>, other: bool, error_icon: bool }

unsafe extern "system" fn inspect(child: HWND, context: LPARAM) -> i32 {
    let contents = &mut *(context as *mut Contents);
    if IsWindowVisible(child) == 0 { return 1; }
    match class_of(child).as_str() {
        "Static" => {
            let text = text_of(child);
            if shows_error_icon(child) { contents.error_icon = true; }
            else if !text.trim().is_empty() { contents.text.push(text.trim().to_owned()); }
        }
        "Button" if matches!(GetWindowLongPtrW(child, GWL_STYLE) as i32 & BS_TYPEMASK, BS_PUSHBUTTON | BS_DEFPUSHBUTTON) => {
            contents.buttons.push((child, GetDlgCtrlID(child), text_of(child), IsWindowEnabled(child) != 0));
        }
        // A check box, a text field, a list: a choice, which is never Aster's.
        _ => { contents.other = true; return 0; }
    }
    1
}

/// The OK button of a box that offers nothing else, with what the box says and whether it
/// carries the error icon.
fn one_way(dialog: HWND) -> Option<(HWND, i32, String, bool)> {
    let mut contents = Contents::default();
    unsafe { EnumChildWindows(dialog, Some(inspect), &mut contents as *mut Contents as LPARAM); }
    decide(contents, dialog)
}

fn decide(contents: Contents, dialog: HWND) -> Option<(HWND, i32, String, bool)> {
    if contents.other || contents.buttons.len() != 1 { return None; }
    let (button, id, label, enabled) = contents.buttons.into_iter().next()?;
    // A message box with only OK gives that button IDOK; some boxes close with IDCANCEL instead.
    if !enabled || !matches!(id, IDOK | IDCANCEL) || !only_closes(&label) { return None; }
    if !dialog.is_null() && unsafe { GetParent(button) } != dialog { return None; }
    Some((button, id, contents.text.join("\n"), contents.error_icon))
}

struct Search<'a> { pids: &'a std::collections::HashSet<u32>, found: Vec<(HWND, u32)> }

unsafe extern "system" fn visit(hwnd: HWND, context: LPARAM) -> i32 {
    let search = &mut *(context as *mut Search);
    if IsWindowVisible(hwnd) == 0 || IsWindowEnabled(hwnd) == 0 || class_of(hwnd) != "#32770" { return 1; }
    let mut pid = 0;
    if GetWindowThreadProcessId(hwnd, &mut pid) != 0 && search.pids.contains(&pid) && pid != std::process::id() {
        search.found.push((hwnd, pid));
    }
    1
}

fn message_boxes(pids: &std::collections::HashSet<u32>) -> Vec<(HWND, u32)> {
    let mut search = Search { pids, found: Vec::new() };
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM); }
    search.found
}

fn running(app: &AppHandle, id: &str) -> bool {
    app.state::<crate::store::AppState>().running.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|game| game.id == id)
}

struct Seen { since: Instant, text: String, attempts: u8, pressed_at: Option<Instant>, reported: bool }

/// Follows one GOG game's session. Called when its process appears (launcher.rs).
pub(crate) fn watch(app: &AppHandle, id: &str) {
    use std::sync::{Mutex, OnceLock};
    static WATCHING: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    if !id.starts_with("gog:") { return; }
    let watching = WATCHING.get_or_init(Default::default);
    if !watching.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_owned()) { return; }
    let (app, id) = (app.clone(), id.to_owned());
    let name = crate::find_game(&app.state::<crate::store::AppState>(), &id).map(|game| game.name).unwrap_or_default();
    std::thread::spawn(move || {
        let mut seen: HashMap<isize, Seen> = HashMap::new();
        let mut gone_since = None;
        loop {
            std::thread::sleep(POLL);
            if running(&app, &id) { gone_since = None; }
            else if gone_since.get_or_insert_with(Instant::now).elapsed() >= AFTER_EXIT { break; }
            let Some(pids) = crate::launcher::known_pids(&id) else { continue };
            let boxes = message_boxes(&pids);
            seen.retain(|hwnd, _| boxes.iter().any(|(found, _)| *found as isize == *hwnd));
            for (dialog, pid) in boxes {
                let Some((button, control, text, error_icon)) = one_way(dialog) else { continue };
                let entry = seen.entry(dialog as isize).or_insert_with(|| Seen {
                    since: Instant::now(), text: text.clone(), attempts: 0, pressed_at: None, reported: false });
                if entry.text != text { *entry = Seen { since: Instant::now(), text: text.clone(), attempts: 0, pressed_at: None, reported: false }; }
                if entry.since.elapsed() < SETTLE { continue; }
                if entry.pressed_at.is_some_and(|at| at.elapsed() < CLOSE_WAIT) { continue; }
                if entry.attempts >= ATTEMPTS {
                    if !entry.reported {
                        entry.reported = true;
                        failure::warn(Code::GogDialogStuck, &format!("{id}: the game's OK box stayed open after OK (pid {pid})"));
                    }
                    continue;
                }
                // Read while the box is still there.
                let title = text_of(dialog);
                entry.attempts += 1;
                entry.pressed_at = Some(Instant::now());
                // WM_COMMAND with the button's ID and BN_CLICKED (0) in the high word: what the dialog
                // manager itself sends when OK is clicked. It needs no focus and no pointer, so it works
                // with the box behind the game's fullscreen window.
                let posted = unsafe { PostMessageW(dialog, WM_COMMAND, control as u16 as usize, button as LPARAM) } != 0;
                if !posted {
                    let error = unsafe { GetLastError() };
                    entry.attempts = ATTEMPTS;
                    entry.reported = true;
                    // ERROR_ACCESS_DENIED: the game runs as administrator, which Windows keeps Aster out of.
                    failure::warn(Code::GogDialogUnreachable, &format!("{id}: the game's OK box could not be answered (error {error}, pid {pid})"));
                    continue;
                }
                if entry.attempts == 1 {
                    let error = reports_error(error_icon, &title);
                    let length = text.chars().count();
                    if error {
                        // A code of its own, so the errors games report this way can be counted.
                        // The text itself stays out of the log: it can name the player or their folders.
                        failure::warn(Code::GogDialogError, &format!("{id}: the game reported an error in a box with only OK, answered by Aster ({length} characters of text{})",
                            if error_icon { ", error icon" } else { ", error in its title" }));
                    } else {
                        failure::log("INFO", Code::GogDialogClosed, &format!("{id}: the game's box with only OK answered by Aster ({length} characters of text)"));
                    }
                    let shown: String = text.chars().take(MAX_TEXT).collect();
                    let _ = app.emit_to("main", "game-message-closed", Closed { game_id: &id, name: &name, text: &shown, error });
                }
                // Back to the game once the box is gone, if nothing else took the front meanwhile.
                let game_pids: Vec<u32> = pids.iter().copied().collect();
                let answered = dialog as isize;
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(300));
                    if unsafe { IsWindow(answered as HWND) } != 0 { return; }
                    let front = unsafe { GetForegroundWindow() };
                    let mut owner = 0;
                    unsafe { GetWindowThreadProcessId(front, &mut owner); }
                    if front.is_null() || owner == std::process::id() {
                        if let Some(window) = crate::launcher::main_windows(&game_pids).into_iter().next() {
                            crate::launcher::focus_window_firmly(window);
                        }
                    }
                });
            }
        }
        watching.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contents(buttons: &[(i32, &str, bool)], other: bool) -> Contents {
        Contents {
            text: vec!["We couldn't restore your progress.".into()],
            buttons: buttons.iter().map(|&(id, label, enabled)| (std::ptr::null_mut(), id, label.to_owned(), enabled)).collect(),
            other,
            error_icon: false,
        }
    }

    #[test]
    fn an_error_box_is_told_from_a_notice() {
        assert!(reports_error(true, "Control"));
        assert!(reports_error(false, "Fatal Error"));
        assert!(reports_error(false, "Errore"));
        assert!(reports_error(false, "Ошибка"));
        assert!(reports_error(false, "Unhandled exception"));
        assert!(!reports_error(false, "Control"));
        assert!(!reports_error(false, "GOG Galaxy"));
        assert!(!reports_error(false, ""));
        let mut with_icon = contents(&[(IDOK, "OK", true)], false);
        with_icon.error_icon = true;
        assert!(decide(with_icon, std::ptr::null_mut()).unwrap().3);
        assert!(!decide(contents(&[(IDOK, "OK", true)], false), std::ptr::null_mut()).unwrap().3);
    }

    #[test]
    fn only_a_box_with_a_single_ok_is_answered() {
        let none = std::ptr::null_mut();
        assert!(decide(contents(&[(IDOK, "OK", true)], false), none).is_some());
        assert!(decide(contents(&[(IDCANCEL, "&OK", true)], false), none).is_some());
        assert!(decide(contents(&[(IDOK, "ОК", true)], false), none).is_some());
        assert!(decide(contents(&[(IDOK, "OK", false)], false), none).is_none());
        assert!(decide(contents(&[(IDOK, "OK", true)], true), none).is_none(), "a check box or a field is a choice");
        assert!(decide(contents(&[(IDOK, "OK", true), (IDCANCEL, "Cancel", true)], false), none).is_none());
        assert!(decide(contents(&[(6, "Yes", true)], false), none).is_none());
        assert!(decide(contents(&[(IDOK, "Reset", true)], false), none).is_none());
        assert!(decide(contents(&[(1000, "OK", true)], false), none).is_none());
        assert_eq!(decide(contents(&[(IDOK, "OK", true)], false), none).unwrap().2, "We couldn't restore your progress.");
    }
}
