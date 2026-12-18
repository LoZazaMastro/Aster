//! Keep the launch gate bound to the Steam prompt it found. Only an explicit native handoff
//! gives the Steam window the same controller pointer as a game's setup.

use std::sync::{
    atomic::{AtomicIsize, Ordering},
    mpsc, Mutex, OnceLock,
};
use std::time::{Duration, Instant};

use crate::steam_dialog_uia::{Failure, Snapshot, Target, Worker};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Webview};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::{
        WindowsAndMessaging::{
            EnumWindows, GetForegroundWindow, GetLastActivePopup, GetWindowTextW,
            GetWindowThreadProcessId, IsWindowVisible,
        },
    },
};

/// The Steam window currently shown inside Aster's frame, or 0.
static FRAMED: AtomicIsize = AtomicIsize::new(0);

pub fn framed() -> Option<HWND> {
    let hwnd = FRAMED.load(Ordering::Acquire);
    (hwnd != 0).then_some(hwnd as HWND)
}

const PROBE_INTERVAL: Duration = Duration::from_millis(300);
const ANSWER_CONFIRMATION: Duration = Duration::from_secs(3);
static WORKER: OnceLock<Worker> = OnceLock::new();
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    Checking,
    Proxy,
    Fallback,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Notice {
    id: String,
    launch: u64,
    phase: Phase,
    prompt: Option<Snapshot>,
    responding: bool,
}

struct Active {
    notice: Notice,
    target: Target,
    birth: Option<u64>,
    answer_by: Option<Instant>,
    handing_off: bool,
}

impl Active {
    fn native_target(&self, window: HWND) -> Option<(Target, u64)> {
        (self.handing_off && !self.notice.responding && self.notice.phase == Phase::Closed
            && self.target.hwnd == window as isize && self.notice.launch == self.target.launch)
            .then_some((self.target, self.birth?))
    }
}

/// Never route a controller to the hidden question while the Aster UI owns
/// it. Keep the launch serial in the pad target so even a reused window must
/// see a fresh neutral sample. No store lock is held during the OS checks.
pub(crate) fn controller_target(window: HWND) -> Option<u64> {
    if framed() != Some(window) || unsafe { GetForegroundWindow() } != window { return None; }
    let (target, birth) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner())
        .as_ref()?.native_target(window)?;
    (crate::launch_curtain::accepts_steam_prompt(target.launch)
        && target.is_live() && unsafe { IsWindowEnabled(window) } != 0
        && crate::launch_curtain::live_process_creation(target.pid) == Some(birth)
        && crate::app_controller::permits_game_input(window)
        && framed() == Some(window))
        .then_some(target.launch)
}

pub(crate) enum Mode {
    None,
    Covered(HWND),
    Native(Option<HWND>),
}

pub struct Frame {
    app: AppHandle,
    id: String,
    game: String,
    launch: u64,
    target: Option<Target>,
    next_probe: Instant,
    probe: Option<mpsc::Receiver<Result<Snapshot, Failure>>>,
    handed_off: bool,
    settled: Option<(Target, Instant)>,
}

impl Frame {
    pub fn new(app: &AppHandle, id: &str, game: &str, launch: u64) -> Self {
        Self {
            app: app.clone(),
            id: id.into(),
            game: game.into(),
            launch,
            target: None,
            next_probe: Instant::now(),
            probe: None,
            handed_off: false,
            settled: None,
        }
    }

    pub fn advance(&mut self, candidate: Option<HWND>) -> Mode {
        let target = candidate
            .and_then(|hwnd| {
                self.target
                    .filter(|target| target.hwnd == hwnd as isize && target.is_live())
                    .or_else(|| steam_target(hwnd, self.launch))
            })
            .or(self.target);
        let Some(target) = target.filter(|target| target.is_live()) else {
            self.release();
            return Mode::None;
        };
        if self
            .settled
            .is_some_and(|(previous, until)| previous == target && Instant::now() < until)
        {
            return Mode::None;
        }
        let mut active = ACTIVE.lock().unwrap();
        if self.target != Some(target) {
            self.probe = None;
            self.target = Some(target);
            self.handed_off = false;
            self.next_probe = Instant::now();
            let notice = Notice {
                id: self.id.clone(),
                launch: self.launch,
                phase: Phase::Checking,
                prompt: None,
                responding: false,
            };
            FRAMED.store(0, Ordering::Release);
            *active = Some(Active {
                notice: notice.clone(),
                target,
                birth: crate::launch_curtain::live_process_creation(target.pid),
                answer_by: None,
                handing_off: false,
            });
            publish(&self.app, &notice);
        }
        let Some(state) = active.as_mut().filter(|state| state.target == target) else {
            return Mode::None;
        };
        if state.handing_off {
            let window = (!self.handed_off).then_some(target.hwnd as HWND);
            self.handed_off = true;
            return Mode::Native(window);
        }
        let now = Instant::now();
        if state.answer_by.is_some_and(|until| now >= until) {
            fallback(state);
            publish(&self.app, &state.notice);
        }
        if state.notice.phase == Phase::Fallback {
            self.probe = None;
            return Mode::Covered(target.hwnd as HWND);
        }
        if let Some(result) = self.probe.as_ref().and_then(|rx| match rx.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(Failure::ProviderUnavailable)),
            Err(mpsc::TryRecvError::Empty) => None,
        }) {
            self.probe = None;
            let before = state.notice.clone();
            match result {
                Ok(prompt) if recognized(&prompt, &self.game) => {
                    let changed = state.notice.prompt.as_ref().is_none_or(|old| {
                        old.title != prompt.title
                            || old.text != prompt.text
                            || old.controls != prompt.controls
                    });
                    if !state.notice.responding || changed {
                        state.notice.phase = Phase::Proxy;
                        state.notice.prompt = Some(prompt);
                        state.notice.responding = false;
                        state.answer_by = None;
                    }
                }
                Err(Failure::NoDialog) if state.notice.phase == Phase::Proxy => {
                    self.settled = Some((target, now + Duration::from_secs(1)));
                    drop(active);
                    self.release();
                    return Mode::None;
                }
                _ => fallback(state),
            }
            if state.notice != before {
                publish(&self.app, &state.notice);
            }
        }
        if self.probe.is_none()
            && (state.notice.phase == Phase::Checking
                || state.notice.phase == Phase::Proxy && now >= self.next_probe)
        {
            self.next_probe = now + PROBE_INTERVAL;
            // Probing is independent of the handoff watchdog and the controller thread.
            let (send, rx) = mpsc::sync_channel(1);
            self.probe = Some(rx);
            std::thread::spawn(move || {
                let _ = send.send(worker().read(target));
            });
        }
        Mode::Covered(target.hwnd as HWND)
    }

    pub fn release(&mut self) {
        if let Some(target) = self.target.take() {
            self.probe = None;
            let mut active = ACTIVE.lock().unwrap();
            if active
                .as_ref()
                .is_some_and(|state| state.notice.launch == self.launch && state.target == target)
            {
                FRAMED.store(0, Ordering::Release);
                *active = None;
                publish(
                    &self.app,
                    &Notice {
                        id: self.id.clone(),
                        launch: self.launch,
                        phase: Phase::Closed,
                        prompt: None,
                        responding: false,
                    },
                );
            }
            if let Some(worker) = WORKER.get() {
                std::thread::spawn(move || {
                    let _ = worker.clear(target.launch);
                });
            }
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.release();
    }
}

fn worker() -> &'static Worker {
    WORKER.get_or_init(Worker::new)
}

fn normalized(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn launch_title(title: &str, game: &str) -> bool {
    !game.is_empty()
        && [
            "launch ",
            "play ",
            "avvia ",
            "gioca ",
            "lancer ",
            "jouer ",
            "starten ",
            "spielen ",
            "iniciar ",
            "jugar ",
            "запустить ",
            "играть ",
            "launch options - ",
        ]
        .iter()
        .any(|prefix| title.strip_prefix(prefix) == Some(game))
}

fn names_game(text: &str, game: &str) -> bool {
    text.match_indices(game).any(|(at, name)| {
        let starts_here = text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let ends_here = text[at + name.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        starts_here && ends_here
    })
}

fn recognized(prompt: &Snapshot, game: &str) -> bool {
    let game = normalized(game);
    let title = normalized(&prompt.title);
    if game.is_empty() || prompt.controls.iter().filter(|item| item.enabled).count() < 2 {
        return false;
    }
    let cloud = [
        "steam cloud",
        "steam - cloud sync conflict",
        "cloud sync conflict",
        "conflitto di sincronizzazione con il cloud",
    ]
    .contains(&title.as_str());
    launch_title(&title, &game)
        || cloud
            && prompt
                .text
                .iter()
                .any(|line| names_game(&normalized(line), &game))
}

fn caption(hwnd: HWND) -> String {
    let mut title = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
    String::from_utf16_lossy(&title[..len.max(0) as usize])
}

// A recognizably titled launch dialog can appear behind the curtain without
// taking focus. Generic Steam windows remain eligible only when they ask up front.
pub(crate) fn find_background_launch_prompt(game: &str, launch: u64) -> Option<HWND> {
    struct Search {
        game: String,
        launch: u64,
        count: usize,
        answer: Option<HWND>,
        ambiguous: bool,
    }
    unsafe extern "system" fn visit(hwnd: HWND, state: LPARAM) -> i32 {
        let state = unsafe { &mut *(state as *mut Search) };
        state.count += 1;
        if state.count > 256 {
            state.ambiguous = true;
            return 0;
        }
        if unsafe { IsWindowVisible(hwnd) } != 0
            && launch_title(&normalized(&caption(hwnd)), &state.game)
            && steam_target(hwnd, state.launch).is_some_and(|target| target.hwnd == hwnd as isize)
        {
            if state.answer.replace(hwnd).is_some() {
                state.ambiguous = true;
                return 0;
            }
        }
        1
    }
    let mut search = Search {
        game: normalized(game),
        launch,
        count: 0,
        answer: None,
        ambiguous: false,
    };
    unsafe {
        EnumWindows(Some(visit), &mut search as *mut Search as LPARAM);
    }
    if search.ambiguous {
        None
    } else {
        search.answer
    }
}

fn steam_target(hwnd: HWND, launch: u64) -> Option<Target> {
    if hwnd.is_null() || !crate::app_controller::input_desktop_matches() {
        return None;
    }
    let popup = unsafe { GetLastActivePopup(hwnd) };
    let hwnd = if !popup.is_null() && popup != hwnd && unsafe { IsWindowVisible(popup) } != 0 {
        popup
    } else {
        hwnd
    };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    let exe = crate::launcher::exe_of(pid)?;
    if !installed_steam_executable(&exe) {
        return None;
    }
    // The native gate classifies signed-out and unknown windows before this call. An empty
    // caption still admits the explicit handoff, but can never produce a translated action.
    if caption(hwnd).is_empty() && unsafe { IsWindowEnabled(hwnd) } == 0 {
        return None;
    }
    Some(Target {
        hwnd: hwnd as isize,
        pid,
        launch,
    })
}

pub(crate) fn installed_steam_executable(executable: &str) -> bool {
    use crate::library::reg;
    use std::path::Path;
    let registered = reg::hkcu_str(r"Software\Valve\Steam", "SteamPath")
        .or_else(|| reg::hklm_str(r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"))
        .unwrap_or_else(|| r"C:\Program Files (x86)\Steam".to_owned());
    let root = crate::launcher::normalize_dir(&registered);
    let actual = crate::launcher::normalize_path(executable);
    actual.starts_with(&root) && {
        let relative = &actual[root.len()..];
        relative == "steam.exe"
            || (relative.starts_with(r"bin\cef\")
                && Path::new(relative)
                    .file_name()
                    .and_then(|name| name.to_str())
                    == Some("steamwebhelper.exe"))
    }
}

fn fallback(state: &mut Active) {
    state.notice.phase = Phase::Fallback;
    state.notice.prompt = None;
    state.notice.responding = false;
    state.answer_by = None;
}

fn publish(app: &AppHandle, notice: &Notice) {
    let _ = app.emit_to("main", "game-launch-dialog", notice);
}

pub(crate) fn allows_action(target: Target) -> bool {
    crate::launch_curtain::accepts_steam_prompt(target.launch)
        && ACTIVE.lock().unwrap().as_ref().is_some_and(|state| {
            state.target == target
                && state.notice.phase == Phase::Proxy
                && state.notice.responding
                && !state.handing_off
        })
}

#[tauri::command]
pub(crate) fn steam_launch_prompt(webview: Webview, id: String) -> Option<Notice> {
    (webview.label() == "main")
        .then(|| {
            ACTIVE
                .lock()
                .unwrap()
                .as_ref()
                .filter(|state| {
                    state.notice.id == id
                        && crate::launch_curtain::accepts_steam_prompt(state.notice.launch)
                })
                .map(|state| state.notice.clone())
        })
        .flatten()
}

#[tauri::command]
pub(crate) async fn steam_launch_respond(
    webview: Webview,
    launch: u64,
    version: u64,
    control_id: u32,
) -> Result<(), &'static str> {
    if webview.label() != "main" || !crate::launch_curtain::accepts_steam_prompt(launch) {
        return Err("This Steam question has changed.");
    }
    {
        let mut active = ACTIVE.lock().unwrap();
        let state = active
            .as_mut()
            .filter(|state| {
                state.notice.launch == launch
                    && !state.handing_off
                    && state.notice.phase == Phase::Proxy
                    && !state.notice.responding
                    && state.notice.prompt.as_ref().is_some_and(|prompt| {
                        prompt.version == version
                            && prompt
                                .controls
                                .iter()
                                .any(|item| item.id == control_id && item.enabled)
                    })
            })
            .ok_or("This Steam question has changed.")?;
        if !state.target.is_live() {
            return Err("This Steam question has changed.");
        }
        state.notice.responding = true;
        state.answer_by = Some(Instant::now() + ANSWER_CONFIRMATION);
        publish(webview.app_handle(), &state.notice);
    }
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        if !crate::launch_curtain::accepts_steam_prompt(launch) {
            return Err(Failure::Stale);
        }
        worker().respond(launch, version, control_id)
    })
    .await
    .unwrap_or(Err(Failure::ProviderUnavailable));
    if outcome.is_err() {
        let mut active = ACTIVE.lock().unwrap();
        if let Some(state) = active
            .as_mut()
            .filter(|state| state.notice.launch == launch && state.notice.responding)
        {
            fallback(state);
            publish(webview.app_handle(), &state.notice);
        }
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn steam_launch_open_native(
    webview: Webview,
    launch: u64,
) -> Result<(), &'static str> {
    if webview.label() != "main" || !crate::launch_curtain::accepts_steam_prompt(launch) {
        return Err("This Steam question has changed.");
    }
    let mut active = ACTIVE.lock().unwrap();
    let state = active
        .as_mut()
        .filter(|state| {
            state.notice.launch == launch
                && !state.notice.responding
                && matches!(state.notice.phase, Phase::Proxy | Phase::Fallback)
                && state.target.is_live()
        })
        .ok_or("This Steam question has changed.")?;
    state.handing_off = true;
    FRAMED.store(state.target.hwnd, Ordering::Release);
    state.notice.phase = Phase::Closed;
    state.notice.prompt = None;
    publish(webview.app_handle(), &state.notice);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_handed_off_steam_question_can_receive_pointer_input() {
        let target = Target { hwnd: 12, pid: 3, launch: 7 };
        let hwnd = target.hwnd as HWND;
        let mut state = Active {
            notice: Notice { id: "steam:1".into(), launch: 7, phase: Phase::Proxy, prompt: None, responding: false },
            target, birth: Some(33), answer_by: None, handing_off: false,
        };
        for phase in [Phase::Checking, Phase::Proxy, Phase::Fallback, Phase::Closed] {
            state.notice.phase = phase;
            assert!(state.native_target(hwnd).is_none());
        }
        state.handing_off = true;
        assert_eq!(state.native_target(hwnd), Some((target, 33)));
        assert!(state.native_target(13usize as HWND).is_none());
        state.notice.responding = true;
        assert!(state.native_target(hwnd).is_none());
        state.notice.responding = false;
        state.notice.launch += 1;
        assert!(state.native_target(hwnd).is_none());
        state.notice.launch = target.launch;
        state.birth = None;
        assert!(state.native_target(hwnd).is_none());
    }
}
