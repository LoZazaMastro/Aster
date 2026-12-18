//! Wait for the game's foreground surface before handing it the screen.
pub(crate) mod hold;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Mutex, atomic::{AtomicU64, Ordering}};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, POINT, RECT},
    Graphics::{
        Dwm::{DwmFlush, DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS},
        Gdi::{ClientToScreen, GetMonitorInfoW, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONULL, MonitorFromWindow},
    },
    Storage::Packaging::Appx::{GetApplicationUserModelId, GetPackageFamilyName},
    System::{SystemInformation::GetTickCount, Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}},
    UI::{Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*},
};

use crate::launcher::{exe_of, file_name, normalize_dir, normalize_path};
use crate::model::{Game, Launch};

#[path = "launch_clients.rs"]
mod clients;
mod presentation;
pub(crate) use presentation::{PanelBlack, projected_area, projected_pointer, resume_projection, has_projection, black_transition, projected_before, wait_new_projection};

const FULLSCREEN_STABLE: Duration = Duration::from_millis(750);
const WINDOWED_STABLE: Duration = Duration::from_secs(2);
const FOREGROUND_RECOVERY: Duration = Duration::from_secs(2);
/// Andrea, 14 Dec: Flycast sometimes showed Aster behind the launch window. The log of that launch: its
/// window stayed behind Aster while the game loaded, the curtain was given up after two seconds and the
/// window came to the front nine seconds later. An emulator Aster started itself gets that time.
const EMULATOR_FOREGROUND_RECOVERY: Duration = Duration::from_secs(20);
const FADE: Duration = Duration::from_millis(390);
const RELEASE_STABLE: Duration = Duration::from_millis(180);
const CLIENT_HANDOFF_LIMIT: Duration = Duration::from_secs(30 * 60);
// A client started cold (Steam signing in, checking for its own update) can stay without a
// window in front or a game process for longer than half a minute: a minute before giving up.
const EMPTY_LAUNCH_LIMIT: Duration = Duration::from_secs(60);
const CLIENT_POLL: Duration = Duration::from_millis(500);
/// Andrea, 11 Dec (E57): a launch soundbite always plays to its end before the curtain leaves. A broken
/// length never holds a game back longer than this.
const SOUNDBITE_LIMIT: Duration = Duration::from_secs(30);
const ONDA_LIMIT: Duration = Duration::from_millis(1795);
/// After the curtain has gone, Aster keeps watching for a moment. An emulator that rebuilds its window when
/// the game loads put Aster's own plain sheet on screen, grey with the command hints: the curtain comes back.
const SETTLE_AFTER_RELEASE: Duration = Duration::from_millis(2500);
const PAD_FRONT_TTL: Duration = Duration::from_millis(250);
const BACKGROUND_POLL: Duration = Duration::from_millis(160);

const UNSEEN_RETAIL_GRACE: Duration = Duration::from_millis(160);

fn launch_wait_expired(since_client: Duration, since_evidence: Duration, limit: Duration, client_busy: bool) -> bool {
    !client_busy && (since_client >= limit || since_evidence >= limit.min(EMPTY_LAUNCH_LIMIT))
}
const POSITION: u32 = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;

type PadFront = (isize, crate::audio_devices::GameProcess, Instant);

struct Request {
    id: String,
    serial: u64,
    requested_at: Instant,
    cover: bool,
    revealed: bool,
    resume_released: Option<ForegroundOwner>,
    pad_front: Option<PadFront>,
    configuration: Option<ConfigurationWindow>,
    xenia_handoff: Option<XeniaHandoff>,
    foreground: LaunchForeground,
    /// When the launch soundbite ends, as the launch screen reported it.
    sound_until: Option<Instant>,
}

// The webview starts before cloud sync and emulator preparation. Hand the actual
// deadlines, not new delays, to the native curtain. B affects this launch only.
struct Preparing {
    serial: u64,
    id: String,
    minimum_until: Option<Instant>,
    sound_until: Option<Instant>,
    dismissed: bool,
}

static PREPARING: Mutex<Option<Preparing>> = Mutex::new(None);
pub(crate) struct Timing(u64);

fn owns_preparation(slot: &Option<Preparing>, serial: u64, id: &str) -> bool {
    // Hide releases the cover, not the right to start this game. A newer
    // request (even one for this same title) replaces that right.
    slot.as_ref().is_some_and(|request| request.serial == serial && request.id == id)
}

impl Timing {
    pub(crate) fn current(&self, id: &str) -> bool {
        owns_preparation(&PREPARING.lock().unwrap_or_else(|e| e.into_inner()), self.0, id)
    }
}

fn take_preparing(slot: &mut Option<Preparing>, serial: u64) -> Option<Preparing> {
    if slot.as_ref()?.serial != serial { return None; }
    slot.take()
}

impl Drop for Timing {
    fn drop(&mut self) {
        // Failed validation, sync or spawn must not affect a retry of the same game.
        let _ = take_preparing(&mut PREPARING.lock().unwrap_or_else(|e| e.into_inner()), self.0);
    }
}

pub(crate) fn prepare(id: &str, hold_ms: Option<u64>, minimum_ms: Option<u64>) -> Timing {
    // A hidden game also supersedes a pending cloud sync, without showing a cover.
    let now = Instant::now();
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let mut slot = PREPARING.lock().unwrap_or_else(|e| e.into_inner());
    *slot = Some(Preparing {
        serial, id: id.into(), dismissed: hold_ms.is_none(),
        minimum_until: minimum_ms.map(|ms| now + Duration::from_millis(ms).min(ONDA_LIMIT)),
        sound_until: early_sound_until(id),
    });
    Timing(serial)
}

/// The launch screen started the game's soundbite: the curtain stays until it has played.
pub fn soundbite(id: &str, remaining_ms: u64) {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let mut preparing = PREPARING.lock().unwrap_or_else(|e| e.into_inner());
    let until = Instant::now() + Duration::from_millis(remaining_ms).min(SOUNDBITE_LIMIT);
    if let Some(request) = preparing.as_mut().filter(|r| r.id == id) {
        if !request.dismissed { request.sound_until = Some(until); }
    } else if let Some(request) = active.as_mut().filter(|r| r.id == id) {
        if !request.cover || request.revealed { return; }
        request.sound_until = Some(until);
        crate::log::info(&format!("launch {id}: the curtain waits {remaining_ms} ms for the soundbite"));
    } else {
        // Andrea, 11 Dec (E81, still cut in R144): the launch screen starts the soundbite a moment before the
        // curtain goes up, so its length came first and was thrown away; the curtain then left at once. It
        // is kept for a few seconds and the curtain takes it when it rises.
        *EARLY_SOUND.lock().unwrap_or_else(|e| e.into_inner()) = Some((id.to_owned(), Instant::now(), remaining_ms));
        crate::log::info(&format!("launch {id}: soundbite length kept for the curtain about to rise ({remaining_ms} ms)"));
    }
}

/// A soundbite length that arrived just before its curtain: (game, when, remaining ms).
static EARLY_SOUND: Mutex<Option<(String, Instant, u64)>> = Mutex::new(None);

fn early_sound_until(id: &str) -> Option<Instant> {
    let (game, at, remaining) = EARLY_SOUND.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    if game != id || at.elapsed() > Duration::from_secs(10) { return None; }
    let until = at + Duration::from_millis(remaining).min(SOUNDBITE_LIMIT);
    crate::log::info(&format!("launch {id}: the curtain waits {} ms for the soundbite", until.saturating_duration_since(Instant::now()).as_millis()));
    Some(until)
}

fn ready_to_reveal(now: Instant, stable: Duration, hold: Duration, cover: bool,
    minimum_until: Option<Instant>, sound_until: Option<Instant>) -> bool {
    stable >= FULLSCREEN_STABLE && (!cover || (stable >= hold
        && minimum_until.is_none_or(|end| now >= end) && sound_until.is_none_or(|end| now >= end)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ConfigurationWindow { handle: isize, pid: u32, birth: u64 }

static SERIAL: AtomicU64 = AtomicU64::new(1);
static ACTIVE: Mutex<Option<Request>> = Mutex::new(None);

#[derive(Clone, Copy, Eq, PartialEq)]
struct ForegroundOwner { hwnd: isize, thread: u32, pid: u32, birth: u64 }

impl ForegroundOwner {
    fn read(hwnd: HWND) -> Option<Self> {
        let mut pid = 0;
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if thread == 0 { return None; }
        Some(Self { hwnd: hwnd as isize, thread, pid, birth: live_process_creation(pid)? })
    }

    fn same_process(self, other: Self) -> bool { self.pid == other.pid && self.birth == other.birth }
}

#[derive(Clone, Copy, Default)]
enum ForegroundTransition {
    #[default]
    MainOnly,
    OneWindow(ForegroundOwner),
    Interrupted,
}

#[derive(Default)]
struct LaunchForeground {
    main: isize,
    started_at: u32,
    transition: ForegroundTransition,
}

impl LaunchForeground {
    fn observe(&mut self, hwnd: isize, tick: u32, owner: impl FnOnce() -> Option<ForegroundOwner>) {
        if hwnd == 0 || hwnd == self.main || tick.wrapping_sub(self.started_at) > i32::MAX as u32
            || matches!(self.transition, ForegroundTransition::Interrupted) { return; }
        let next = owner();
        self.transition = match (&self.transition, next) {
            (ForegroundTransition::MainOnly, Some(window)) => ForegroundTransition::OneWindow(window),
            // Andrea, 17 Dec: RetroArch with the N64 core rebuilds its window when the core starts its video
            // driver, and the launch then never brought it forward. A new window of the same process is
            // still the game, not something else the player switched to.
            (ForegroundTransition::OneWindow(old), Some(window)) if old.same_process(window) => ForegroundTransition::OneWindow(window),
            _ => ForegroundTransition::Interrupted,
        };
    }

    fn permits_renderer(&self, renderer: ForegroundOwner, input_unchanged: impl FnOnce() -> bool) -> bool {
        match self.transition {
            // While Aster stays foreground, the release of the original launch key is ordinary input.
            ForegroundTransition::MainOnly => true,
            ForegroundTransition::OneWindow(window) => window.same_process(renderer) && input_unchanged(),
            ForegroundTransition::Interrupted => false,
        }
    }
}

/// Andrea, 17 Dec: «facciamo una prova dove mi togli il compositor del cazzo e mi lasci quello che avevamo
/// fino a ieri per i giochi». Today's capture compositor (game_presenter.rs) and display lock (display_lock.rs)
/// stay in the code but are not started; the games get yesterday's behaviour. Set to true to bring them back.
const CAPTURE_COMPOSITOR: bool = false;
const DISPLAY_LOCK: bool = false;

fn may_retry_emulator_foreground(serial: u64, renderer: ForegroundOwner, input_at_start: Option<u32>) -> bool {
    let active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    active.as_ref().filter(|request| request.serial == serial).is_some_and(|request| {
        request.foreground.permits_renderer(renderer, || input_at_start.is_some() && crate::guide::input_without_pad() == input_at_start)
    })
}

#[derive(Clone, Copy)]
struct XeniaHandoff {
    main: isize,
    dialog: isize,
    process: (u32, u64),
    confirmed_at: u32,
}


impl XeniaHandoff {
    fn includes_event(self, tick: u32) -> bool {
        // WinEvent can report an older focus change after the player selects Continue.
        tick.wrapping_sub(self.confirmed_at) <= i32::MAX as u32
    }

    fn keep_after(self, hwnd: isize, tick: u32, still_starting: impl FnOnce() -> bool) -> bool {
        !self.includes_event(tick) || hwnd == 0 || hwnd == self.main || hwnd == self.dialog || still_starting()
    }

    fn matches(self, front: isize, process: u32, birth: u64) -> bool {
        self.main == front && self.process == (process, birth)
    }
}

pub(crate) fn foreground_changed(hwnd: HWND, event_tick: u32) {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(request) = active.as_mut() else { return };
    request.foreground.observe(hwnd as isize, event_tick, || ForegroundOwner::read(hwnd));
    let Some(handoff) = request.xenia_handoff else { return };
    if !handoff.keep_after(hwnd as isize, event_tick, || {
        window_process(hwnd) == handoff.process.0 && live_process_creation(handoff.process.0) == Some(handoff.process.1)
            && xenia_rendering(hwnd).is_some_and(|playing| !playing || !fullscreen_emulator_window(hwnd))
    }) {
        request.xenia_handoff = None;
    }
}

pub(crate) fn arm_xenia_handoff(serial: u64, main: HWND, dialog: HWND, pid: u32, birth: u64) {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(request) = active.as_mut().filter(|request| request.serial == serial && request.cover) {
        if !main.is_null() && unsafe { GetForegroundWindow() } == main {
            request.xenia_handoff = Some(XeniaHandoff { main: main as isize, dialog: dialog as isize,
                process: (pid, birth), confirmed_at: unsafe { GetTickCount() } });
        }
    }
}

pub(crate) fn clear_xenia_handoff(serial: u64) {
    if let Some(request) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|r| r.serial == serial) {
        request.xenia_handoff = None;
    }
}

fn xenia_handoff_allowed(serial: u64, front: isize, process: u32, birth: u64) -> bool {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .filter(|request| request.serial == serial && request.cover)
        .and_then(|request| request.xenia_handoff)
        .is_some_and(|handoff| handoff.matches(front, process, birth))
}

pub fn dismiss(id: &str) {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let mut preparing = PREPARING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(request) = preparing.as_mut().filter(|r| r.id == id) {
        request.dismissed = true;
    } else if let Some(request) = active.as_mut().filter(|r| r.id == id) {
        request.cover = false;
    }
}

fn release_for_resume(serial: u64, surface: Surface) -> bool {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(request) = active.as_mut().filter(|request| request.serial == serial && request.cover) else { return false; };
    request.cover = false;
    request.resume_released = Some(ForegroundOwner {
        hwnd: surface.hwnd as isize, thread: surface.thread, pid: surface.owner, birth: surface.birth,
    });
    true
}

fn may_focus_automatically(serial: u64, without_cover: bool) -> bool {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|request| {
        request.serial == serial && request.resume_released.is_none() && request.configuration.is_none()
            && (request.cover || without_cover)
    })
}

/// The launch screen stops covering, whichever game it was for; the launch itself goes on.
pub fn dismiss_all() -> Option<String> {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let mut preparing = PREPARING.lock().unwrap_or_else(|e| e.into_inner());
    dismiss_visible(preparing.as_mut(), active.as_mut())
}

fn dismiss_visible(preparing: Option<&mut Preparing>, active: Option<&mut Request>) -> Option<String> {
    let mut id = None;
    if let Some(request) = preparing.filter(|r| !r.dismissed) {
        request.dismissed = true;
        id = Some(request.id.clone());
    }
    if let Some(request) = active.filter(|r| r.cover) {
        request.cover = false;
        if id.is_none() { id = Some(request.id.clone()); }
    }
    id
}

pub fn cancel(id: &str) {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if active.as_ref().is_some_and(|r| r.id == id) {
        *active = None;
    }
}

fn retire_revealed_request(active: &mut Option<Request>, id: &str, requested_at: Instant) {
    if active.as_ref().is_some_and(|request| {
        request.id == id && request.requested_at == requested_at && (request.revealed || request.resume_released.is_some())
    }) {
        *active = None;
    }
}

/// A shown or resumable renderer ended before launch confirmation settled.
pub(crate) fn session_ended(id: &str, requested_at: Instant) {
    crate::gaming_mode::emulator_screen::end(requested_at);
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    retire_revealed_request(&mut active, id, requested_at);
}

fn remember_reveal(serial: u64, identified: bool) -> bool {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(request) = active.as_mut().filter(|request| request.serial == serial) else { return false; };
    request.revealed |= identified;
    true
}

pub fn watching(id: &str) -> bool {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|request| request.id == id)
}

// A minimized or unresponsive wizard disappears from the presentation scan.
// Only its existing controller session may wait. Never give the stale handle
// back to the focus, presentation or navigation code.
pub(crate) struct SetupSession {
    serial: u64,
    last: ConfigurationWindow,
    deadline: Option<Instant>,
}

const SETUP_PAUSE: Duration = Duration::from_secs(10);

pub(crate) fn setup_request(pid: u32, birth: u64) -> Option<SetupSession> {
    let active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let r = active.as_ref()?;
    let window = r.configuration?;
    (!r.revealed && window.pid == pid && window.birth == birth)
        .then_some(SetupSession { serial: r.serial, last: window, deadline: None })
}

impl SetupSession {
    pub(crate) fn current(&mut self) -> bool {
        let scan = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
            .filter(|r| !r.revealed && r.pad_front.is_none() && r.serial == self.serial)
            .map(|r| r.configuration);
        let Some(window) = scan else { return false; };
        self.observe(window, Instant::now(), |last| {
            let hwnd = last.handle as HWND;
            let owner = ForegroundOwner::read(hwnd)?;
            if owner.pid != last.pid || owner.birth != last.birth || unsafe { IsWindowVisible(hwnd) == 0 } {
                return None;
            }
            let front = unsafe { GetForegroundWindow() };
            if front != hwnd && ForegroundOwner::read(front).is_some_and(|w| w.pid == last.pid) {
                return None;
            }
            if unsafe { IsIconic(hwnd) != 0 || IsHungAppWindow(hwnd) != 0 } { return Some(SETUP_PAUSE); }
            // Restoration (also in the background) can precede this worker's
            // first poll. Bridge just one scan of the same interactive window.
            configuration_controls(hwnd).then_some(CLIENT_POLL + BACKGROUND_POLL)
        })
    }

    fn observe(&mut self, window: Option<ConfigurationWindow>, now: Instant,
        wait: impl FnOnce(ConfigurationWindow) -> Option<Duration>) -> bool {
        if self.deadline.is_some_and(|end| now >= end) { return false; }
        if let Some(window) = window {
            if window.pid != self.last.pid || window.birth != self.last.birth { return false; }
            self.last = window;
            self.deadline = None;
            return true;
        }
        let Some(delay) = wait(self.last) else { return false; };
        let end = now + delay;
        self.deadline = Some(self.deadline.map_or(end, |old| old.min(end)));
        true
    }
}

/// Only the main window should hide its pointer during the initial cloud sync.
/// Pending requests do not own any other surface or change input routing.
pub(crate) fn preparing_cover() -> bool {
    PREPARING.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|p| !p.dismissed)
}

pub(crate) fn covering_main() -> bool {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|request| request.cover)
}

/// Input ownership is independent from the launch animation's minimum duration.
/// A delayed watcher cannot give a different window or a later launch the controller.
pub(crate) fn launching_renderer(hwnd: HWND, now: Instant) -> Option<crate::audio_devices::GameProcess> {
    let (window, renderer, seen) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.pad_front?;
    (window == hwnd as isize && now.saturating_duration_since(seen) <= PAD_FRONT_TTL
        && unsafe { GetForegroundWindow() } == hwnd
        && live_process_creation(renderer.pid) == Some(renderer.created)).then_some(renderer)
}

// While the curtain settles the normal launch scan is paused. Renew only from a
// fresh foreground sample. A loss of focus clears even an unexpired sample.
fn released_pad(previous: Option<PadFront>, released: Surface, front: HWND, blocked: bool,
    now: Instant, verify: impl FnOnce() -> Option<Surface>) -> Option<PadFront> {
    if blocked || front != released.hwnd || !released.identified || !released.hosted() || !released.fullscreen {
        return None;
    }
    let renderer = crate::audio_devices::GameProcess { pid: released.game, created: released.birth };
    if previous.is_some_and(|(hwnd, game, at)| hwnd == front as isize && game == renderer
        && now.saturating_duration_since(at) < PAD_FRONT_TTL / 2) {
        return previous;
    }
    // A display-mode change may resize a frame or move it to another monitor.
    // Revalidate the renderer and fullscreen independently from that geometry.
    let current = verify()?;
    (current.hwnd == released.hwnd && current.thread == released.thread && current.owner == released.owner
        && current.game == released.game && current.birth == released.birth && current.identified && current.fullscreen)
        .then_some((front as isize, renderer, now))
}

static TRANSITION: AtomicU64 = AtomicU64::new(0);

fn validated_configuration(window: ConfigurationWindow) -> Option<HWND> {
    let hwnd = window.handle as HWND;
    (window_process(hwnd) == window.pid && live_process_creation(window.pid) == Some(window.birth)
        && configuration_controls(hwnd)).then_some(hwnd)
}

pub(crate) fn configuration_candidate(hwnd: HWND) -> bool {
    let current = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .and_then(|r| r.configuration).filter(|c| c.handle == hwnd as isize);
    current.and_then(validated_configuration).is_some()
}

pub(crate) fn configuration_for_game(game_id: &str) -> Option<HWND> {
    let current = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .filter(|r| r.id == game_id).and_then(|r| r.configuration)?;
    validated_configuration(current)
}

pub(crate) fn configuration_transition(front: HWND) -> bool {
    let serial = TRANSITION.load(Ordering::Acquire);
    serial != 0 && ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .is_some_and(|r| r.serial == serial && r.cover && r.configuration.is_some_and(|c| c.handle == front as isize))
}

// A disabled property sheet owner can regain the foreground from a dashboard
// switch. GetLastActivePopup can return that same disabled owner. Only consider
// its enabled modal in the same process, and validate it against the launch too.
fn enabled_modal(front: HWND) -> Option<HWND> {
    unsafe {
        if front.is_null() || IsWindowEnabled(front) != 0 { return None; }
        let popup = GetWindow(front,GW_ENABLEDPOPUP);
        (!popup.is_null() && popup != front && GetWindow(popup,GW_OWNER) == front
            && IsWindowEnabled(popup) != 0 && IsWindowVisible(popup) != 0
            && window_process(front) == window_process(popup)).then_some(popup)
    }
}

pub(crate) fn configuration_navigation_window(hwnd: HWND) -> bool {
    (unsafe { GetForegroundWindow() == hwnd }) && !configuration_transition(hwnd) && configuration_candidate(hwnd)
}

fn active(serial: u64) -> Option<bool> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|r| r.serial == serial).map(|r| r.cover)
}

pub(crate) fn accepts_steam_prompt(serial: u64) -> bool {
    active(serial) == Some(true) && !crate::guide::presented() && crate::app_controller::input_desktop_matches()
}

fn complete(serial: u64) -> bool {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if active.as_ref().is_some_and(|r| r.serial == serial) {
        *active = None;
        return true;
    }
    false
}

pub(crate) fn launcher_image(exe: &str) -> bool {
    clients::launcher_image(exe)
}

pub fn auxiliary(exe: &str) -> bool {
    let stem = exe.to_ascii_lowercase();
    crate::setup_pad::prerequisite(&stem) ||
    matches!(stem.as_str(), "steam.exe" | "steamwebhelper.exe" | "epicgameslauncher.exe" |
        "galaxyclient.exe" | "eadesktop.exe" | "ealauncher.exe" | "upc.exe" | "uplay.exe" |
        "ubisoftconnect.exe" | "battle.net.exe" | "pickerhost.exe" | "credentialuibroker.exe" |
        "mcclauncher.exe" | "playgtav.exe" | "rockstar-games-launcher.exe" | "socialclubhelper.exe" |
        "fortnitelauncher.exe" | "fortniteclient-win64-shipping_eac_eos.exe" | "fortniteclient-win64-shipping_be.exe" |
        "gta5_enhanced_be.exe" | "thecrewmotorfest_be.exe" | "crash bandicoot 4 launcher.exe") || [
        "gamingservices", "xboxapp", "xboxpcapp", "easyanticheat", "battleye", "belauncher",
        "gamelaunchhelper", "start_protected_game", "crashreport", "crashhandler",
        "bootstrap", "splashscreen", "werfault", "gamelauncher", "loginhelper",
    ].iter().any(|item| stem.contains(item))
}

pub(crate) struct Process(HANDLE);

impl Process {
    fn open(pid: u32) -> Option<Self> {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        (!handle.is_null()).then_some(Self(handle))
    }

    pub(crate) fn waitable(pid: u32) -> Option<Self> {
        use windows_sys::Win32::System::Threading::PROCESS_SYNCHRONIZE;
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) };
        (!handle.is_null()).then_some(Self(handle))
    }

    pub(crate) fn created(&self) -> Option<u64> {
        let (mut start, mut exit, mut kernel, mut user) = unsafe { std::mem::zeroed::<(FILETIME, FILETIME, FILETIME, FILETIME)>() };
        let ok = unsafe { GetProcessTimes(self.0, &mut start, &mut exit, &mut kernel, &mut user) };
        (ok != 0).then_some((u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime))
    }

    pub(crate) fn exited(&self) -> bool {
        use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject};
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }

    fn package_id(&self, identify: unsafe extern "system" fn(HANDLE, *mut u32, *mut u16) -> u32) -> Option<String> {
        let mut text = [0u16; 256];
        let mut len = text.len() as u32;
        let ok = unsafe { identify(self.0, &mut len, text.as_mut_ptr()) } == 0;
        (ok && len > 1 && len <= text.len() as u32).then(|| String::from_utf16_lossy(&text[..len as usize - 1]))
    }

    pub(crate) fn image(&self) -> Option<String> {
        crate::launcher::exe_from_handle(self.0)
    }

    pub(crate) fn matches(&self, expected: crate::audio_devices::GameProcess) -> bool {
        !self.exited() && self.created() == Some(expected.created)
    }
}

impl Drop for Process {
    fn drop(&mut self) { unsafe { CloseHandle(self.0) }; }
}

pub(crate) fn live_process_creation(pid: u32) -> Option<u64> {
    use windows_sys::Win32::{Foundation::WAIT_TIMEOUT, System::Threading::WaitForSingleObject};
    let process = Process::waitable(pid)?;
    if unsafe { WaitForSingleObject(process.0, 0) } != WAIT_TIMEOUT { return None; }
    process.created()
}

pub(crate) fn terminate_session_process(expected: crate::audio_devices::GameProcess) -> std::io::Result<bool> {
    use windows_sys::Win32::System::Threading::{TerminateProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, expected.pid) };
    if handle.is_null() { return Err(std::io::Error::last_os_error()); }
    let process = Process(handle);
    if !process.matches(expected) { return Ok(false); }
    if unsafe { TerminateProcess(process.0, 1) } == 0 { return Err(std::io::Error::last_os_error()); }
    Ok(true)
}

pub(crate) fn cancel_before_game(serial: u64, process: crate::audio_devices::GameProcess) -> std::io::Result<bool> {
    let mut active = ACTIVE.lock().unwrap_or_else(|err| err.into_inner());
    if !active.as_ref().is_some_and(|request| request.serial == serial && request.cover)
        || !terminate_session_process(process)? { return Ok(false); }
    *active = None;
    Ok(true)
}

pub(crate) fn wait_for_game_exit(pid: u32, birth: u64) -> bool {
    use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::{INFINITE, WaitForSingleObject}};
    let Some(process) = Process::waitable(pid) else { return false; };
    process.created() == Some(birth) && unsafe { WaitForSingleObject(process.0, INFINITE) } == WAIT_OBJECT_0
}

struct Target {
    linked: clients::Linked,
    game_id: String,
    dir: Option<String>,
    aumid: Option<String>,
    family: Option<String>,
    exes: Vec<String>,
    child: Option<(u32, u64)>,
    gameplay_exe: Option<&'static str>,
    emulator: bool,
    small_renderer: Option<EmulatorExitSurface>,
    configuration_since: u64,
    dispatched_client: Option<(String, Option<u32>, Option<(u32, u64)>)>,
}

/// A loading window of a store client or a game's splash, with nothing to choose: Andrea, 11 Dec, «se c'è una
/// finestra intermedia di caricamento del gioco, che può essere uno splash screen, un launcher con nessuna
/// opzione e solo caricamento, come per esempio può essere quello di Ubisoft, oppure di EA, oppure di
/// Battle.net, non li voglio vedere. Diverso è se la finestra ha un nome tipo login».
fn client_loading_window(hwnd: HWND) -> bool {
    if hwnd.is_null() || unsafe { IsWindowVisible(hwnd) == 0 } || interactive_window(hwnd) { return false; }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 || pid == std::process::id() { return false; }
    exe_of(pid).is_some_and(|path| loading_program(&file_name(&path).to_ascii_lowercase()))
}

fn loading_program(name: &str) -> bool {
    matches!(name, "eadesktop.exe" | "ealauncher.exe" | "ealaunchhelper.exe" | "epicgameslauncher.exe"
        | "galaxyclient.exe" | "upc.exe" | "uplay.exe" | "ubisoftconnect.exe" | "uplaywebcore.exe"
        | "battle.net.exe" | "rockstar-games-launcher.exe" | "launcherpatcher.exe" | "crash bandicoot 4 launcher.exe")
        || ["splash", "bootstrap"].iter().any(|part| name.contains(part))
}

pub(crate) fn filetime_now() -> u64 {
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    unix.as_nanos() as u64 / 100 + 116_444_736_000_000_000
}

// ApplicationFrameHost can detach the game's child HWND when it switches to
// fullscreen. Never infer the game from the host PID, title or monitor size.
fn window_app_id(hwnd: HWND) -> Option<String> {
    use windows::Win32::{
        Foundation::{HWND as Window, PROPERTYKEY},
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED,
            StructuredStorage::{PropVariantClear, PropVariantToString}},
        UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
    };
    const APP_ID: PROPERTYKEY = PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5,
    };
    unsafe {
        // If this thread already belongs to an STA, use that apartment as is.
        let joined = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let id = (|| {
            let store: IPropertyStore = SHGetPropertyStoreForWindow(Window(hwnd)).ok()?;
            let mut value = store.GetValue(&APP_ID).ok()?;
            let mut wide = [0u16; 256];
            let converted = PropVariantToString(&value, &mut wide);
            let _ = PropVariantClear(&mut value);
            converted.ok()?;
            let len = wide.iter().position(|&unit| unit == 0)?;
            String::from_utf16(&wide[..len]).ok().filter(|s| s.contains('!'))
        })();
        if joined { CoUninitialize(); }
        id
    }
}

fn one_renderer(mut matches: impl Iterator<Item = (u32, u64)>) -> Option<(u32, u64)> {
    let first = matches.next()?;
    matches.all(|item| item == first).then_some(first)
}

pub(crate) fn frame_renderer(frame: HWND, host: u32, child: Option<(u32, u64)>, tracked: &[crate::audio_devices::GameProcess]) -> Option<(u32, u64)> {
    let mut pid = 0;
    if frame.is_null() || unsafe { GetWindowThreadProcessId(frame, &mut pid) } == 0 || pid != host { return None; }
    let content = crate::launcher::hosted_by(frame, host)
        .and_then(|pid| live_process_creation(pid).map(|birth| (pid, birth)));
    if content.is_some_and(|pair| child == Some(pair) || tracked.iter().any(|p| (p.pid, p.created) == pair))
        || (child.is_none() && tracked.is_empty()) || unsafe { GetForegroundWindow() } != frame {
        return content;
    }
    // A shell control is not proof of game ownership. Resolve the real frame instead.
    let renderer = matching_frame_process(frame, child, tracked)?;
    (unsafe { GetForegroundWindow() } == frame).then_some(renderer)
}

// An already identified game may have left the foreground for its own panel.
// Revalidate the exact package, process and birth, never the host PID alone.
pub(crate) fn same_frame_app(frame: HWND, game: crate::audio_devices::GameProcess) -> bool {
    matching_frame_process(frame, Some((game.pid, game.created)), &[]) == Some((game.pid, game.created))
}

fn matching_frame_process(frame: HWND, child: Option<(u32, u64)>, tracked: &[crate::audio_devices::GameProcess]) -> Option<(u32, u64)> {
    let id = window_app_id(frame)?;
    one_renderer(child.into_iter().chain(tracked.iter().map(|p| (p.pid, p.created))).filter(|&(pid, born)| {
        let Some(process) = Process::waitable(pid) else { return false; };
        !process.exited() && process.created() == Some(born)
            && process.package_id(GetApplicationUserModelId).is_some_and(|app| app.eq_ignore_ascii_case(&id))
            && process.image().is_some_and(|path| !auxiliary(file_name(&path)))
    }))
}

impl Target {
    fn new(game: &Game, launched_pid: Option<u32>, configuration_since: u64) -> Self {
        let aumid = match &game.launch {
            Launch::Uri { uri } if game.source == "xbox" => uri
                .get("shell:AppsFolder\\".len()..)
                .filter(|_| uri.get(0.."shell:AppsFolder\\".len()).is_some_and(|p| p.eq_ignore_ascii_case("shell:AppsFolder\\")))
                .filter(|id| id.contains('!')).map(str::to_owned),
            _ => None,
        };
        let family = aumid.as_deref().and_then(|id| id.split_once('!')).map(|(family, _)| family.to_owned());
        Self {
            linked: clients::Linked::default(),
            game_id: game.id.clone(),
            dir: game.install_dir.as_deref().map(normalize_dir),
            aumid,
            family,
            exes: game.exe_names.iter().map(|name| name.to_ascii_lowercase()).collect(),
            child: launched_pid.and_then(|pid| Process::open(pid)?.created().map(|created| (pid, created))),
            gameplay_exe: game.source_id.eq_ignore_ascii_case("Microsoft.Fairlightbasegame_8wekyb3d8bbwe")
                .then_some("goweday.exe"),
            small_renderer: None,
            emulator: game.source == "custom" && game.source_id.starts_with("emu-") && !game.is_app(),
            configuration_since,
            dispatched_client: None,
        }
    }

    fn identity(&self, pid: u32, executable: &str) -> Option<u64> {
        let name = file_name(executable).to_ascii_lowercase();
        if auxiliary(&name) || launcher_image(executable) || self.is_dispatched_client(executable) || self.gameplay_exe.is_some_and(|exe| exe != name) {
            return None;
        }
        let process = Process::open(pid)?;
        let created = process.created()?;
        let exact_path = self.dir.as_deref().is_some_and(|dir| normalize_path(executable).starts_with(dir));
        let matched = if let Some(aumid) = &self.aumid {
            let actual = process.package_id(GetApplicationUserModelId);
            (self.gameplay_exe.is_some() && exact_path) || actual.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(aumid)) || (actual.is_none() &&
                (exact_path || self.family.as_deref().is_some_and(|expected| process.package_id(GetPackageFamilyName)
                    .is_some_and(|family| family.eq_ignore_ascii_case(expected)))))
        } else {
            exact_path || self.child == Some((pid, created)) ||
                (name != "emumenu.exe" && self.exes.contains(&name))
        };
        matched.then_some(created)
    }

    fn is_dispatched_client(&self, executable: &str) -> bool {
        self.dispatched_client.as_ref().is_some_and(|(path, _, _)| {
            crate::launcher::explorer_path_key(std::path::Path::new(executable)) == *path
        })
    }

    fn configuration_identity(&self, pid: u32, executable: &str) -> Option<u64> {
        let process = Process::open(pid)?;
        let birth = process.created()?;
        if self.child == Some((pid, birth)) { return Some(birth); }
        if birth < self.configuration_since { return None; }
        // A filename alone must never associate another program's dialog with the launch.
        if self.aumid.is_some() && self.identity(pid, executable) == Some(birth) { return Some(birth); }
        let under_install = self.dir.as_deref().is_some_and(|dir| normalize_path(executable).starts_with(dir));
        (under_install || self.linked.matches(executable)).then_some(birth)
    }

    fn identity_in_frame(&self, frame: HWND, host: u32) -> Option<(u32, u64)> {
        self.aumid.as_ref()?;
        let (pid, birth) = frame_renderer(frame, host, self.child, &crate::launcher::game_audio_processes(&self.game_id))?;
        (self.identity(pid, &exe_of(pid)?) == Some(birth)).then_some((pid, birth))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Surface {
    hwnd: HWND,
    thread: u32,
    owner: u32,
    game: u32,
    birth: u64,
    monitor: HMONITOR,
    bounds: [i32; 4],
    fullscreen: bool,
    identified: bool,
}

impl Surface {
    /// A Store (UWP) game: the window belongs to ApplicationFrameHost, the game draws inside it.
    fn hosted(&self) -> bool { self.owner != self.game }
}

fn window_bounds(hwnd: HWND) -> Option<RECT> {
    let mut rect: RECT = unsafe { std::mem::zeroed() };
    let result = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut rect as *mut _ as *mut c_void, size_of::<RECT>() as u32) };
    if result < 0 && unsafe { GetWindowRect(hwnd, &mut rect) } == 0 { return None; }
    Some(rect)
}

/// Whether the window covers the whole monitor it is on, within two pixels (gamescope's tolerance).
fn covers_its_monitor(hwnd: HWND) -> bool {
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0
            && window_bounds(hwnd).is_some_and(|rect| fills_monitor(&rect, &info.rcMonitor, 2))
    }
}

fn fills_monitor(rect: &RECT, monitor: &RECT, tolerance: u32) -> bool {
    [
        rect.left.abs_diff(monitor.left), rect.top.abs_diff(monitor.top),
        rect.right.abs_diff(monitor.right), rect.bottom.abs_diff(monitor.bottom),
    ].into_iter().all(|edge| edge <= tolerance)
}

fn borderless_client(hwnd: HWND, monitor: &RECT) -> bool {
    let mut client: RECT = unsafe { std::mem::zeroed() };
    unsafe {
        if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & (WS_EX_CLIENTEDGE | WS_EX_WINDOWEDGE) as isize != 0
            || GetClientRect(hwnd, &mut client) == 0
        {
            return false;
        }
        let mut start = POINT { x: client.left, y: client.top };
        let mut end = POINT { x: client.right, y: client.bottom };
        if ClientToScreen(hwnd, &mut start) == 0 || ClientToScreen(hwnd, &mut end) == 0 { return false; }
        let area = RECT { left: start.x, top: start.y, right: end.x, bottom: end.y };
        fills_monitor(&area, monitor, 1) || crate::gaming_mode::emulator_screen::viewport(hwnd, *monitor)
            .is_some_and(|viewport| fills_monitor(&area, &viewport, 1))
    }
}

pub(crate) fn tracked_game_surface(game: &Game, hwnd: HWND) -> Option<crate::audio_devices::GameProcess> {
    let target = Target::new(game, None, filetime_now());
    tracked_process_on_window(&target, emulator_exit_surface(game).as_ref(), hwnd)
}

fn tracked_process_on_window(target: &Target, expected: Option<&EmulatorExitSurface>, hwnd: HWND)
    -> Option<crate::audio_devices::GameProcess> {
    let surface = candidate(target, hwnd)?;
    if expected.is_some_and(|expected| !matches_emulator_exit_surface(expected, surface)) { return None; }
    Some(crate::audio_devices::GameProcess { pid: surface.game, created: surface.birth })
}

pub(crate) fn visible_tracked_game_surface(game: &Game, pids: &std::collections::HashSet<u32>)
    -> Option<crate::audio_devices::GameProcess> {
    struct Search<'a> {
        target: Target,
        expected: Option<EmulatorExitSurface>,
        pids: &'a std::collections::HashSet<u32>,
        found: Option<crate::audio_devices::GameProcess>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        let search = &mut *(param as *mut Search<'_>);
        search.found = tracked_process_on_window(&search.target, search.expected.as_ref(), hwnd)
            .filter(|process| search.pids.contains(&process.pid));
        i32::from(search.found.is_none())
    }
    let mut search = Search { target: Target::new(game, None, filetime_now()),
        expected: emulator_exit_surface(game), pids, found: None };
    let front = unsafe { GetForegroundWindow() };
    if unsafe { visit(front, &mut search as *mut Search<'_> as LPARAM) } == 0 { return search.found; }
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search<'_> as LPARAM) };
    search.found
}

fn candidate(target: &Target, hwnd: HWND) -> Option<Surface> {
    unsafe {
        if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || IsWindowEnabled(hwnd) == 0 || IsIconic(hwnd) != 0 || IsHungAppWindow(hwnd) != 0 ||
            !GetWindow(hwnd, GW_OWNER).is_null() {
            return None;
        }
        use crate::gaming_mode::{game_frame, GameFrame};
        let frame = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let mut class = [0u16; 48];
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        let class_name = String::from_utf16_lossy(&class[..len.max(0) as usize]);
        let mut role = game_frame(&class_name, frame, ex);
        if role == GameFrame::Ignore && crate::gaming_mode::full_screen_tool_window(frame, ex)
            && !matches!(class_name.as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW")
            && covers_its_monitor(hwnd) {
            role = GameFrame::Native;
        }
        if matches!(role, GameFrame::Dialog | GameFrame::Ignore) || interactive_window(hwnd) {
            return None;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, &mut cloaked as *mut _ as *mut c_void, 4) >= 0 && cloaked != 0 {
            return None;
        }
        // As gamescope, which never focuses a window at zero opacity: a fully transparent layered
        // window (a launcher's invisible cover, a splash already faded out) is not what the player sees.
        if ex & WS_EX_LAYERED != 0 {
            let (mut alpha, mut flags) = (255u8, 0u32);
            if GetLayeredWindowAttributes(hwnd, std::ptr::null_mut(), &mut alpha, &mut flags) != 0 && flags & LWA_ALPHA != 0 && alpha == 0 {
                return None;
            }
        }
        let mut owner = 0;
        let thread = GetWindowThreadProcessId(hwnd, &mut owner);
        if thread == 0 || owner == 0 || owner == std::process::id() { return None; }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        let mut bounds: MONITORINFO = std::mem::zeroed();
        bounds.cbSize = size_of::<MONITORINFO>() as u32;
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut bounds) == 0 { return None; }
        let rect = window_bounds(hwnd)?;
        // Native renderers must fill the actual client area, including on high DPI.
        // Only a hosted frame has separate system-owned outer bounds.
        let fullscreen = match role {
            GameFrame::Hosted => crate::gaming_mode::hosted_shape(hwnd) == Some(true),
            GameFrame::Native => frame & (WS_CAPTION | WS_THICKFRAME) == 0
                && ex & (WS_EX_CLIENTEDGE | WS_EX_WINDOWEDGE) == 0
                && (borderless_client(hwnd, &bounds.rcMonitor) || fills_monitor(&rect, &bounds.rcMonitor, 1)),
            _ => false,
        };
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        let (monitor_w, monitor_h) = (bounds.rcMonitor.right - bounds.rcMonitor.left, bounds.rcMonitor.bottom - bounds.rcMonitor.top);
        let small = !fullscreen && (width < 640 || height < 360);
        if small && (width < 320 || height < 180 || target.small_renderer.is_none()) { return None; }
        let exe = exe_of(owner)?;
        let (game, birth) = if file_name(&exe).eq_ignore_ascii_case("ApplicationFrameHost.exe") {
            target.identity_in_frame(hwnd, owner)?
        } else {
            (owner, target.identity(owner, &exe)?)
        };
        // A window from the exact process Aster started can be a playable game even
        // when it occupies a small fraction of a high-resolution monitor.
        if !fullscreen && target.child != Some((game, birth))
            && i64::from(width) * i64::from(height) * 5 < i64::from(monitor_w) * i64::from(monitor_h)
        {
            return None;
        }
        let bounds = [rect.left, rect.top, rect.right, rect.bottom];
        let surface = Surface { hwnd, thread, owner, game, birth, monitor, bounds, fullscreen, identified: true };
        if small && (owner != game || target.child != Some((game, birth)) || !target.small_renderer.as_ref()
            .is_some_and(|expected| matches_emulator_renderer(expected, surface, true))) { return None; }
        Some(surface)
    }
}

#[derive(Clone)]
enum EmulatorExitSurface {
    Xemu,
    Xenia,
    RetroArch(&'static str),
    MupenRice,
    Cemu,
    Mame(String),
}

fn emulator_exit_surface(game: &Game) -> Option<EmulatorExitSurface> {
    if game.source != "custom" || !game.source_id.starts_with("emu-") || game.is_app() { return None; }
    let Launch::Exe { path, args, .. } = &game.launch else { return None; };
    let name = file_name(path);
    if name.eq_ignore_ascii_case("xemu.exe") { return Some(EmulatorExitSurface::Xemu); }

    let rom = normalize_path(game.emulated_title_path.as_deref()?);
    let platform = game.emulation_platform.as_deref()?;
    if name.eq_ignore_ascii_case("mame.exe") && platform == "arcade" {
        return mame_shortname(&rom, args).map(EmulatorExitSurface::Mame);
    }
    if normalize_path(args.last()?) != rom { return None; }
    if name.eq_ignore_ascii_case("xenia_canary.exe") && platform == "xbox360" {
        return Some(EmulatorExitSurface::Xenia);
    }
    if name.eq_ignore_ascii_case("mupen64plus-ui-console.exe") && platform == "n64" {
        return Some(EmulatorExitSurface::MupenRice);
    }
    let cemu = name.eq_ignore_ascii_case("cemu.exe");
    #[cfg(windows)]
    let cemu = cemu || crate::emulators::cemu_ready::matches_name(name);
    if cemu && platform == "wiiu" {
        let [options @ .., launch_option, _] = args.as_slice() else { return None; };
        let ambiguous = options.iter().any(|arg| matches!(
            arg.split('=').next().unwrap_or_default().to_ascii_lowercase().as_str(),
            "--" | "-g" | "--game" | "-game" | "-t" | "--title-id" | "-title-id" | "-e" | "--extract" | "-extract"
        ));
        return (matches!(launch_option.as_str(), "-g" | "--game") && !ambiguous)
            .then_some(EmulatorExitSurface::Cemu);
    }
    if !name.eq_ignore_ascii_case("retroarch.exe") { return None; }
    if matches!(platform, "fds" | "nds")
        && !std::path::Path::new(&rom).extension()?.eq_ignore_ascii_case(platform) {
        return None;
    }
    let title_prefix = match platform {
        "nes" | "fds" => "RetroArch FCEUmm ",
        "nds" => "RetroArch melonDS DS ",
        "snes" => "RetroArch Snes9x ",
        "gb" | "gbc" | "gba" => "RetroArch mGBA ",
        "master-system" | "mega-drive" => "RetroArch Genesis Plus GX ",
        _ => return None,
    };
    let options = args.split(|arg| arg == "--").next()?;
    if options.iter().any(|arg| arg == "--menu" || arg.starts_with("--menu=")) { return None; }
    let mut cores = options.iter().enumerate()
        .filter(|(_, arg)| arg.starts_with("-L") || arg.starts_with("--libretro"));
    let (index, option) = cores.next()?;
    if !matches!(option.as_str(), "-L" | "--libretro") || cores.next().is_some() { return None; }
    let core = crate::emulator_portable::retroarch_core_name(platform)?;
    file_name(options.get(index + 1)?).eq_ignore_ascii_case(core)
        .then_some(EmulatorExitSurface::RetroArch(title_prefix))
}

pub(crate) fn requires_emulator_surface(game: &Game) -> bool {
    emulator_exit_surface(game).is_some()
}

fn cemu_running_title(title: &str) -> bool {
    let Some((version, fields)) = title.split_once(" - ") else { return false; };
    if !version.starts_with(|ch: char| ch.is_ascii_digit()) { return false; }
    let marker = "[FrameReady: TV] ";
    let renderer = if let Some(fields) = fields.strip_prefix("FPS: ") {
        let Some((fps, renderer)) = fields.split_once(' ') else { return false; };
        if !fps.parse::<f32>().is_ok_and(|fps| fps.is_finite() && fps > 0.0) { return false; }
        renderer.strip_prefix(marker).unwrap_or(renderer)
    } else if let Some(renderer) = fields.strip_prefix(marker) { renderer }
    else { return false; };
    if !(renderer.starts_with("[OpenGL] ") || renderer.starts_with("[Vulkan] ")) {
        return false;
    }
    let Some((_, fields)) = renderer.split_once(" [TitleId: ") else { return false; };
    let Some((id, _)) = fields.split_once(']') else { return false; };
    let Some((high, low)) = id.split_once('-') else { return false; };
    id != "00000000-00000000" && [high, low].into_iter()
        .all(|half| half.len() == 8 && half.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn mame_shortname(rom: &str, args: &[String]) -> Option<String> {
    let path = std::path::Path::new(rom);
    let extension = path.extension()?.to_str()?;
    if !matches!(extension, "zip" | "7z") { return None; }
    let shortname = path.file_stem()?.to_str()?;
    if !shortname.starts_with(|ch: char| ch.is_ascii_alphanumeric())
        || !shortname.bytes().all(|ch| ch.is_ascii_alphanumeric() || ch == b'_') {
        return None;
    }
    let mut rompaths = args.iter().enumerate().filter(|(_, arg)| {
        arg.split('=').next().is_some_and(|flag| {
            flag.eq_ignore_ascii_case("-rompath") || flag.eq_ignore_ascii_case("-rp")
        })
    });
    let (index, flag) = rompaths.next()?;
    if flag != "-rompath" || rompaths.next().is_some() { return None; }
    let (machine, prefix) = args.get(..index)?.split_last()?;
    if !machine.eq_ignore_ascii_case(shortname) || !prefix.is_empty()
        && !prefix.iter().map(String::as_str).eq(crate::emulators::MAME_BGFX_FULLSCREEN_ARGS) {
        return None;
    }
    let (directory, fallback) = args.get(index + 1)?.split_once(';')?;
    if fallback != "roms" || normalize_dir(directory) != normalize_dir(path.parent()?.to_str()?) {
        return None;
    }
    Some(shortname.to_owned())
}

fn mame_running_title(caption: &str, shortname: &str) -> bool {
    let Some((machine, version)) = caption.rsplit_once(" - MAME ") else { return false; };
    let Some((label, id)) = machine.rsplit_once(" [") else { return false; };
    !label.trim().is_empty() && version.starts_with(|ch: char| ch.is_ascii_digit())
        && id.strip_suffix(']').is_some_and(|id| id.eq_ignore_ascii_case(shortname))
}

fn matches_emulator_exit_surface(expected: &EmulatorExitSurface, surface: Surface) -> bool {
    matches_emulator_renderer(expected, surface, false)
}

fn matches_emulator_renderer(expected: &EmulatorExitSurface, surface: Surface, windowed: bool) -> bool {
    let (expected_class, title_prefix) = match expected {
        EmulatorExitSurface::Xemu => return surface.fullscreen,
        EmulatorExitSurface::Xenia => return surface.fullscreen && xenia_rendering(surface.hwnd) == Some(true),
        EmulatorExitSurface::RetroArch(prefix) if surface.fullscreen => ("RetroArch", *prefix),
        EmulatorExitSurface::RetroArch(_) => return false,
        EmulatorExitSurface::MupenRice => ("SDL_app", "Mupen64Plus OpenGL Video Plugin by Rice v"),
        EmulatorExitSurface::Cemu if surface.fullscreen || windowed => ("wxWindowNR", "Cemu "),
        EmulatorExitSurface::Cemu => return false,
        EmulatorExitSurface::Mame(_) if surface.fullscreen || windowed => ("MAME", ""),
        EmulatorExitSurface::Mame(_) => return false,
    };
    let mut class = [0u16; 48];
    let n = unsafe { GetClassNameW(surface.hwnd, class.as_mut_ptr(), class.len() as i32) };
    if !class[..n.max(0) as usize].iter().copied().eq(expected_class.encode_utf16()) { return false; }
    let mut title = [0u16; 256];
    let n = unsafe { GetWindowTextW(surface.hwnd, title.as_mut_ptr(), title.len() as i32) };
    let title = String::from_utf16_lossy(&title[..n.max(0) as usize]);
    let Some(title) = title.strip_prefix(title_prefix) else { return false; };
    match expected {
        EmulatorExitSurface::Cemu => cemu_running_title(title),
        EmulatorExitSurface::Mame(shortname) => mame_running_title(title, shortname),
        _ => true,
    }
}

fn xenia_rendering(hwnd: HWND) -> Option<bool> {
    let mut class = [0u16; 48];
    let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    if !class[..len.max(0) as usize].iter().copied().eq("XeniaWindowClass".encode_utf16()) { return None; }
    let mut title = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
    let title = String::from_utf16_lossy(&title[..len.max(0) as usize]);
    Some(title.strip_prefix("Xenia").is_some_and(xenia_running_title))
}

fn fullscreen_emulator_window(hwnd: HWND) -> bool {
    unsafe {
        let frame = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..std::mem::zeroed() };
        frame & (WS_CAPTION | WS_THICKFRAME) == 0 && !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0
            && borderless_client(hwnd, &info.rcMonitor)
    }
}

fn xenia_running_title(caption_after_xenia: &str) -> bool {
    let Some((_, game)) = caption_after_xenia.split_once(" | [") else { return false; };
    let Some((id, _)) = game.split_once(']') else { return false; };
    let Some(title_id) = id.split_whitespace().next() else { return false; };
    title_id.len() == 8 && title_id.bytes().all(|byte| byte.is_ascii_hexdigit())
        && game.split(" | ").any(|part| part.split_once(" FPS")
            .is_some_and(|(fps, _)| fps.parse::<f32>().is_ok_and(|fps| fps.is_finite() && fps > 0.0)))
}

fn visible_game(target: &Target, monitor: HMONITOR, exit_surface: Option<&EmulatorExitSurface>) -> Option<Surface> {
    struct Search<'a> {
        target: &'a Target,
        monitor: HMONITOR,
        exit_surface: Option<&'a EmulatorExitSurface>,
        result: Option<Surface>,
        other_monitor: Option<Surface>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        let search = &mut *(param as *mut Search<'_>);
        let Some(surface) = candidate(search.target, hwnd) else { return 1; };
        if search.exit_surface.is_some_and(|expected| !surface.identified ||
            surface.owner != surface.game || search.target.child != Some((surface.game, surface.birth)) ||
            !matches_emulator_exit_surface(expected, surface)) {
            return 1;
        }
        if surface.monitor == search.monitor {
            search.result = Some(surface);
            return 0;
        }
        search.other_monitor.get_or_insert(surface);
        1
    }
    let mut search = Search { target, monitor, exit_surface, result: None, other_monitor: None };
    unsafe { EnumWindows(Some(visit), &mut search as *mut _ as LPARAM) };
    search.result.or(search.other_monitor)
}

fn foreground_confirmed(surface: Surface) -> bool {
    let mut owner = 0;
    unsafe {
        GetForegroundWindow() == surface.hwnd &&
            GetWindowThreadProcessId(surface.hwnd, &mut owner) == surface.thread &&
            owner == surface.owner && IsWindowVisible(surface.hwnd) != 0 &&
            IsIconic(surface.hwnd) == 0 &&
            Process::open(surface.game).and_then(|process| process.created()) == Some(surface.birth)
    }
}

fn spawned_emulator_window(target: &Target, hwnd: HWND) -> bool {
    let Some((pid, birth)) = target.child.filter(|_| target.emulator) else { return false; };
    if hwnd.is_null() { return false; }
    let mut owner = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut owner); }
    owner == pid && live_process_creation(pid) == Some(birth)
}

fn launch_surface(target: &Target, front: HWND, aster: HWND) -> bool {
    if front == aster { return true; }
    unsafe {
        let monitor = MonitorFromWindow(aster, MONITOR_DEFAULTTONULL);
        if front.is_null() || IsWindowVisible(front) == 0 || IsIconic(front) != 0 ||
            monitor.is_null() || MonitorFromWindow(front, MONITOR_DEFAULTTONULL) != monitor {
            return false;
        }
        if interactive_window(front) { return spawned_emulator_window(target, front); }
        if !target.emulator && client_loading_window(front) { return true; }
        let mut pid = 0;
        GetWindowThreadProcessId(front, &mut pid);
        let Some(exe) = exe_of(pid) else { return false };
        if target.is_dispatched_client(&exe) && target.dispatched_client.as_ref().is_some_and(|(_, input, process)| {
            input.is_some_and(|tick| launch_input_tick() == Some(tick)) ||
                process.is_some_and(|(expected, birth)| pid == expected && live_process_creation(pid) == Some(birth))
        }) {
            return true;
        }
        let name = file_name(&exe).to_ascii_lowercase();
        if name == "applicationframehost.exe" {
            return target.identity_in_frame(front, pid).is_some();
        }
        let path = normalize_path(&exe);
        // Gaming Services shows its own startup window before the packaged game owns a window.
        if target.aumid.is_some() && matches!(name.as_str(), "gamelaunchhelper.exe" | "gamingservicesui.exe") &&
            path.contains(r"\windowsapps\microsoft.gamingservices_") {
            return true;
        }
        if target.dir.as_deref().is_some_and(|dir| path.starts_with(dir)) ||
            target.identity(pid, &exe).is_some() {
            return true;
        }
        Process::open(pid).is_some_and(|process| {
            target.family.as_deref().is_some_and(|family| process.package_id(GetPackageFamilyName)
                .is_some_and(|actual| actual.eq_ignore_ascii_case(family))) ||
                process.created().is_some_and(|created| target.child == Some((pid, created)))
        })
    }
}

/// A window may own the foreground before its first ShowWindow. Only the exact
/// retail process of this launch may keep a cover already above our desktop.
fn unseen_retail_front(target: &Target, front: HWND, aster: HWND) -> bool {
    if target.emulator || front.is_null() || unsafe {
        IsWindow(front) == 0 || IsWindowVisible(front) != 0 || IsIconic(front) != 0
            || !GetWindow(front, GW_OWNER).is_null()
    } { return false; }
    let monitor = unsafe { MonitorFromWindow(aster, MONITOR_DEFAULTTONULL) };
    if monitor.is_null() || unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTONULL) } != monitor {
        return false;
    }
    let pid = window_process(front);
    let Some(exe) = exe_of(pid) else { return false; };
    let Some(birth) = target.identity(pid, &exe).filter(|birth| *birth >= target.configuration_since) else { return false; };
    let exact = target.child == Some((pid, birth))
        || target.dir.as_deref().is_some_and(|dir| normalize_path(&exe).starts_with(dir));
    exact && crate::app_controller::input_desktop_matches() && unsafe { GetForegroundWindow() } == front
}

fn hold_unseen_retail(since: &mut Option<Instant>, now: Instant, matches: impl FnOnce() -> bool) -> bool {
    if since.is_some_and(|at| now.saturating_duration_since(at) >= UNSEEN_RETAIL_GRACE) || !matches() {
        return false;
    }
    since.get_or_insert(now);
    true
}

pub(crate) fn interactive_window(hwnd: HWND) -> bool {
    let mut caption = [0u16; 256];
    let n = unsafe { GetWindowTextW(hwnd, caption.as_mut_ptr(), caption.len() as i32) };
    let title = String::from_utf16_lossy(&caption[..n.max(0) as usize]).to_lowercase();
    let sign_in = ["sign in", "sign-in", "login", "log in", "accedi", "accesso", "connexion", "anmelden", "iniciar sesión", "вход"];
    native_configuration_window(hwnd) || sign_in.iter().any(|term| title.contains(term))
}

fn native_configuration_window(hwnd: HWND) -> bool {
    if hwnd.is_null() || unsafe { IsWindowVisible(hwnd) == 0 || IsWindowEnabled(hwnd) == 0 || IsIconic(hwnd) != 0
        || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_NOACTIVATE as isize != 0 } { return false; }
    unsafe extern "system" fn input_control(child: HWND, flag: LPARAM) -> i32 {
        if IsWindowVisible(child) == 0 || IsWindowEnabled(child) == 0 { return 1; }
        let mut class = [0u16; 32];
        let n = GetClassNameW(child, class.as_mut_ptr(), class.len() as i32);
        let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
        let style = GetWindowLongPtrW(child, GWL_STYLE) as u32;
        if (class == "Button" || class.starts_with("WindowsForms10.BUTTON.")) && style & 0xf == 7 { return 1; } // BS_GROUPBOX
        if matches!(class.as_str(), "Edit" | "ComboBox" | "ListBox" | "SysListView32" | "SysTreeView32" | "Button" | "SysLink")
            || ["WindowsForms10.BUTTON.", "WindowsForms10.EDIT.", "WindowsForms10.COMBOBOX.", "RichEdit", "RICHEDIT"].iter().any(|prefix| class.starts_with(prefix)) {
            *(flag as *mut bool) = true;
            return 0;
        }
        1
    }
    // A vendor can register any top-level class. Look at its live descendants.
    let mut has_input = false;
    unsafe { EnumChildWindows(hwnd, Some(input_control), &mut has_input as *mut bool as LPARAM) };
    has_input
}

fn configuration_class(hwnd: HWND) -> String {
    let mut class = [0u16; 96];
    let n = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    String::from_utf16_lossy(&class[..n.max(0) as usize])
}

// Some launchers draw every control themselves. A toolkit alone never proves
// ownership: the launch watcher first binds the window to a new process.
fn drawn_configuration(hwnd: HWND, class: &str) -> bool {
    if !["HwndWrapper[", "Chrome_WidgetWin_", "Qt", "WixStdBA"].iter().any(|prefix| class.starts_with(prefix)) {
        return false;
    }
    unsafe {
        !hwnd.is_null() && IsWindowVisible(hwnd) != 0 && IsWindowEnabled(hwnd) != 0 && IsIconic(hwnd) == 0
            && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize == 0
            && GetWindowTextLengthW(hwnd) > 0
    }
}

pub(crate) fn configuration_controls(hwnd: HWND) -> bool {
    if hwnd.is_null() || unsafe { IsIconic(hwnd) != 0 || IsHungAppWindow(hwnd) != 0 } { return false; }
    native_configuration_window(hwnd) || drawn_configuration(hwnd, &configuration_class(hwnd))
}

fn centered_configuration(frame: RECT, area: RECT) -> Option<(i32, i32)> {
    let (w, h) = (frame.right - frame.left, frame.bottom - frame.top);
    let (dx, dy) = (area.right - area.left - w, area.bottom - area.top - h);
    if w <= 0 || h <= 0 || dx < 0 || dy < 0 { return None; }
    let center = (area.left + dx / 2, area.top + dy / 2);
    (center != (frame.left, frame.top)).then_some(center)
}

// Keep fixed dialogs at their native size. The cursor and their actual hit
// targets stay in the same coordinate system, including on secondary screens.
pub(crate) fn present_configuration(hwnd: HWND, pid: u32) {
    unsafe {
        if hwnd.is_null() || GetForegroundWindow() != hwnd || window_process(hwnd) != pid
            || IsZoomed(hwnd) != 0 || !configuration_controls(hwnd) { return; }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        if GetWindow(hwnd, GW_OWNER).is_null() && configuration_class(hwnd) != "#32770"
            && style & (WS_THICKFRAME | WS_MAXIMIZEBOX) == (WS_THICKFRAME | WS_MAXIMIZEBOX) {
            ShowWindowAsync(hwnd, SW_MAXIMIZE);
            return;
        }
        let mut frame = RECT::default();
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 || GetWindowRect(hwnd, &mut frame) == 0 { return; }
        if let Some((x,y)) = centered_configuration(frame, info.rcWork) {
            if GetForegroundWindow() == hwnd && window_process(hwnd) == pid {
                SetWindowPos(hwnd, std::ptr::null_mut(), x, y, 0, 0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS);
            }
        }
    }
}

// A DirectX wizard can temporarily disable all its controls between pages. It
// still belongs in front of the launch background, but must not receive input.
fn bundled_directx(dir: Option<&str>, exe: &str) -> bool {
    file_name(exe).eq_ignore_ascii_case("dxsetup.exe")
        && dir.is_some_and(|root| !root.is_empty() && normalize_path(exe).starts_with(root))
}

fn pending_configuration(previous: Option<ConfigurationWindow>, front: HWND,
    lookup: impl Fn(HWND) -> Option<ConfigurationWindow>) -> Option<ConfigurationWindow> {
    lookup(front).or_else(|| previous.filter(|window|
        window.handle != front as isize && lookup(window.handle as HWND) == Some(*window)))
}

fn handoff_expired(since: &mut Instant, now: Instant, waiting_for_setup: bool) -> bool {
    if waiting_for_setup { *since = now; }
    now.saturating_duration_since(*since) >= CLIENT_HANDOFF_LIMIT
}

fn configuration_window(target: &Target, hwnd: HWND) -> Option<ConfigurationWindow> {
    if hwnd.is_null() || unsafe { IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0
        || IsHungAppWindow(hwnd) != 0 || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_NOACTIVATE as isize != 0 } { return None; }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid); }
    if pid == 0 || pid == std::process::id() { return None; }
    let native = native_configuration_window(hwnd);
    let class = if native { String::new() } else { configuration_class(hwnd) };
    let drawn = !native && drawn_configuration(hwnd, &class);
    if !native && !drawn && class != "#32770" { return None; }
    let exe = exe_of(pid)?;
    let birth = target.configuration_identity(pid, &exe)?;
    if !native {
        let helper = crate::setup_pad::prerequisite(file_name(&exe)) || target.linked.matches(&exe);
        if drawn {
            let name = file_name(&exe).to_ascii_lowercase();
            if !(helper || launcher_image(&exe) || interactive_window(hwnd)
                || ["launcher", "config", "setup", "install"].iter().any(|word| name.contains(word))
                || unsafe { !GetWindow(hwnd, GW_OWNER).is_null() }) { return None; }
        } else if !helper && !bundled_directx(target.dir.as_deref(), &exe) { return None; }
    }
    let mut cloaked = 0u32;
    if unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, &mut cloaked as *mut _ as *mut c_void, 4) } >= 0
        && cloaked != 0 { return None; }
    Some(ConfigurationWindow { handle: hwnd as isize, pid, birth })
}

fn visible_configuration_window(target: &Target) -> Option<ConfigurationWindow> {
    struct Search<'a> { target: &'a Target, result: Option<ConfigurationWindow> }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        let search = &mut *(param as *mut Search<'_>);
        if let Some(window) = configuration_window(search.target, hwnd) {
            search.result = Some(window);
            return 0;
        }
        1
    }
    let mut search = Search { target, result: None };
    unsafe { EnumWindows(Some(visit), &mut search as *mut _ as LPARAM); }
    search.result
}

/// Temporarily keeps the existing Aster window above the launch without taking focus.
struct Layer {
    // Store the handle value, never a borrowed window. Ownership of the native
    // style changes moves from the spawn guard to the watchdog thread.
    handle: isize,
    style: isize,
    opacity: u8,
}

impl Layer {
    fn show(hwnd: HWND) -> Option<Self> {
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let existing = (WS_EX_LAYERED | WS_EX_TOPMOST) as isize;
            if style & existing != 0 || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 ||
                crate::guide::presented() {
                return None;
            }
            let mut layer = Self { handle: hwnd as isize, style, opacity: 255 };
            let overlay = (WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as isize;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | overlay);
            if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & overlay != overlay ||
                !layer.set_alpha(255) || SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, POSITION) == 0 {
                return None;
            }
            Some(layer)
        }
    }

    fn keep_above(&self, classify: impl Fn(HWND) -> CurtainOrder) {
        unsafe {
            let hwnd = self.handle as HWND;
            // An unactivated, topmost splash can still move ahead of the curtain.
            let topmost = |hwnd| GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST as isize != 0;
            let windows_above = std::iter::successors(Some(hwnd), |hwnd| {
                let above = GetWindow(*hwnd, GW_HWNDPREV);
                (!above.is_null() && topmost(above)).then_some(above)
            }).skip(1).take(128).map(classify);
            if should_raise(windows_above, topmost(hwnd)) {
                SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, POSITION);
            }
        }
    }

    fn set_alpha(&mut self, alpha: u8) -> bool {
        let painted = unsafe { SetLayeredWindowAttributes(self.handle as HWND, 0, alpha, LWA_ALPHA) != 0 };
        if painted { self.opacity = alpha; }
        painted
    }

    fn steam_modal(&self, interactive: bool) {
        let hwnd = self.handle as HWND;
        let flags = (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as isize;
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next = if interactive { current & !flags } else { current | flags };
            if next != current { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next); }
        }
    }
}

unsafe fn curtain_below_foreground(hwnd: HWND, front: HWND) {
    // Inserting directly after a normal window also removes topmost. Demoting
    // first would briefly put Aster above the foreground game.
    if !front.is_null() && front != hwnd && GetWindowLongPtrW(front, GWL_EXSTYLE) & WS_EX_TOPMOST as isize == 0
        && SetWindowPos(hwnd, front, 0, 0, 0, 0, POSITION) != 0
        && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST as isize == 0 { return; }
    SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, POSITION);
    // On a cross-process focus change, Windows can reject the placement even after demotion.
    // Lower an inactive curtain anyway so it cannot hide the game as an ordinary window.
    if !front.is_null() && front != hwnd && GetWindowLongPtrW(front, GWL_EXSTYLE) & WS_EX_TOPMOST as isize == 0
        && SetWindowPos(hwnd, front, 0, 0, 0, 0, POSITION) == 0 {
        SetWindowPos(hwnd, HWND_BOTTOM, 0, 0, 0, 0, POSITION);
    }
}

fn resumable_window(id: &str, main: HWND) -> Option<(u64, ForegroundOwner)> {
    let active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let request = active.as_ref().filter(|request| request.id == id && request.foreground.main == main as isize)?;
    Some((request.serial, request.resume_released?))
}

pub(super) fn resume_game_window(id: &str, main: HWND, pids: &[u32]) -> Option<bool> {
    let (serial, window) = resumable_window(id, main)?;
    let game = window.hwnd as HWND;
    if !pids.contains(&window.pid) || ForegroundOwner::read(game) != Some(window)
        || unsafe { GetForegroundWindow() } != main || !crate::app_controller::input_desktop_matches()
        || !crate::launcher::focus_window(game) { return Some(false); }
    let deadline = Instant::now() + RELEASE_STABLE;
    loop {
        let front = unsafe { GetForegroundWindow() };
        if front == game && !crate::guide::presented() {
            let monitor = unsafe { MonitorFromWindow(main, MONITOR_DEFAULTTONULL) };
            if !monitor.is_null() && unsafe { MonitorFromWindow(game, MONITOR_DEFAULTTONULL) } == monitor
                && crate::app_controller::input_desktop_matches() && fullscreen_emulator_window(game)
                && ForegroundOwner::read(game) == Some(window) && resumable_window(id, main) == Some((serial, window)) {
                // Windows can move input to the renderer while the old curtain window is still above it.
                let mut below = unsafe { GetWindow(main, GW_HWNDNEXT) };
                for _ in 0..256 {
                    if below.is_null() || unsafe { GetForegroundWindow() } != game { break; }
                    if below == game {
                        unsafe { curtain_below_foreground(main, game); }
                        break;
                    }
                    below = unsafe { GetWindow(below, GW_HWNDNEXT) };
                }
            }
            return Some(true);
        }
        if front != main && front != game || Instant::now() >= deadline { return Some(front == game); }
        std::thread::sleep(Duration::from_millis(12));
    }
}

fn foreground_stays_after_release(mut still_matches: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + RELEASE_STABLE;
    loop {
        if !still_matches() { return false; }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() { return true; }
        std::thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            let hwnd = self.handle as HWND;
            if IsWindow(hwnd) == 0 { return; }
            let overlay = (WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as isize;
            if !crate::guide::presented() {
                curtain_below_foreground(hwnd, GetForegroundWindow());
            }
            // Read after demotion so restoring the overlay flags cannot reapply WS_EX_TOPMOST.
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (style & !overlay) | (self.style & overlay));
        }
    }
}

#[derive(Clone, Copy)]
enum CurtainOrder {
    Unrelated,
    Cover,
    LeaveAbove,
}

fn should_raise(windows: impl IntoIterator<Item = CurtainOrder>, already_topmost: bool) -> bool {
    let mut raise = !already_topmost;
    for order in windows {
        match order {
            CurtainOrder::Unrelated => {}
            CurtainOrder::Cover => raise = true,
            CurtainOrder::LeaveAbove => return false,
        }
    }
    raise
}

fn steam_window(hwnd: HWND) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 || pid == std::process::id() { return false; }
    exe_of(pid).is_some_and(|path| {
        let name = file_name(&path);
        name.eq_ignore_ascii_case("steam.exe") || name.eq_ignore_ascii_case("steamwebhelper.exe")
    })
}

// The Steam GameLaunchingDialog only displays status and a shortcut to its library.
// Launch-option and confirmation dialogs have distinct titles, even in the same UI class.
pub(crate) fn passive_steam_title(title: &str, owned: bool, needs_input: bool) -> bool {
    if needs_input { return false; }
    let title = title.trim();
    if !owned && ["Steam", "Steam Big Picture Mode"].iter().any(|name| title.eq_ignore_ascii_case(name)) { return true; }
    let Some(status) = title.strip_suffix("...").or_else(|| title.strip_suffix('…')) else { return false };
    matches!(status.trim_end(), "A iniciar" | "Avvio in corso" | "Başlatılıyor" | "Đang khởi động" |
        "Indítás" | "Iniciando" | "Käynnistetään" | "Lancement" | "Launching" | "Meluncurkan" |
        "Se lansează" | "Spouštění" | "Startar" | "Starter" | "Uruchamianie" | "Wird gestartet" |
        "Wordt gestart" | "Γίνεται εκκίνηση" | "Запуск" | "Пускане" | "جارٍ التشغيل" | "กำลังเปิด" |
        "실행 중" | "启动中" | "正在啟動" | "起動中")
}

pub(crate) fn passive_steam_window(hwnd: HWND) -> bool {
    // A disabled Library window or its active modal must give way to Steam's login or launch choices.
    let popup = unsafe { GetLastActivePopup(hwnd) };
    let needs_input = unsafe { IsWindowEnabled(hwnd) } == 0 || (!popup.is_null() && popup != hwnd &&
        unsafe { IsWindowVisible(popup) } != 0 && steam_window(popup));
    let mut class = [0u16; 64];
    let count = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    if count == 0 || String::from_utf16_lossy(&class[..count as usize]) == "#32770" { return false; }
    let mut text = [0u16; 64];
    let len = unsafe { GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) };
    let title = String::from_utf16_lossy(&text[..len as usize]);
    // Steam can give its signed-out web login the same title and window class as the Library.
    let signed_out = title.trim().eq_ignore_ascii_case("Steam") &&
        winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey(r"Software\Valve\Steam\ActiveProcess").ok()
            .and_then(|key| key.get_value::<u32, _>("ActiveUser").ok()) == Some(0);
    passive_steam_title(&title, unsafe { !GetWindow(hwnd, GW_OWNER).is_null() }, needs_input || signed_out)
}

pub struct LaunchGuard {
    pub(crate) pad_lifetime: std::sync::Arc<()>,
    serial: u64,
    started_at: u64,
    requested_at: Instant,
    minimum_until: Option<Instant>,
    main: Option<isize>,
    main_was_foreground: bool,
    input_at_start: Option<u32>,
    /// As input_at_start, but a pad report (even a thumb resting on a stick) does not move it.
    pad_free_input_at_start: Option<u32>,
    layer: Option<Layer>,
}

impl LaunchGuard {
    pub(crate) fn ticket(&self) -> u64 { self.serial }
}

pub(crate) fn launch_current(ticket: u64) -> bool { active(ticket).is_some() }

impl Drop for LaunchGuard {
    fn drop(&mut self) { complete(self.serial); }
}

pub fn begin(app: &AppHandle, id: &str, show_cover: bool, requested_at: Instant, timing: Option<Timing>) -> Option<LaunchGuard> {
    let input_at_start = launch_input_tick();
    let pad_free_input_at_start = crate::guide::input_without_pad();
    let serial = timing.as_ref().map_or_else(|| SERIAL.fetch_add(1, Ordering::Relaxed), |t| t.0);
    let started_at = filetime_now();
    // A window can host other WebViews, in which case get_webview_window("main") returns None.
    let main = app.get_window("main").and_then(|window| window.hwnd().ok()).map(|hwnd| hwnd.0 as isize);
    let main_was_foreground = main.is_some_and(|hwnd| unsafe { GetForegroundWindow() == hwnd as HWND });
    // Transfer both deadlines under the same lock as soundbite and dismiss.
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let mut pending = PREPARING.lock().unwrap_or_else(|e| e.into_inner());
    // The main-window lookup above can yield to another launch. Never replace
    // ACTIVE if our preparation was superseded in the meantime.
    let prepared = if let Some(ticket) = &timing {
        if !owns_preparation(&pending, ticket.0, id) { return None; }
        take_preparing(&mut pending, ticket.0)
    } else { None };
    let show_cover = show_cover && prepared.as_ref().is_none_or(|p| !p.dismissed);
    let minimum_until = prepared.as_ref().and_then(|p| p.minimum_until);
    *active = Some(Request {
        id: id.into(), serial, requested_at, cover: show_cover, revealed: false, resume_released: None, pad_front: None,
        configuration: None, xenia_handoff: None,
        foreground: LaunchForeground { main: main.unwrap_or(0), started_at: unsafe { GetTickCount() }, ..Default::default() },
        sound_until: prepared.and_then(|p| p.sound_until),
    });
    drop(pending);
    drop(active);
    let layer = main.filter(|_| show_cover && main_was_foreground)
        .and_then(|hwnd| Layer::show(hwnd as HWND));
    if layer.is_some() {
        if let Some(window) = main { crate::native_cursor::hide_on_entry(window as HWND); }
        unsafe { DwmFlush(); }
        crate::log::info(&format!("launch curtain raised before spawn: {id}"));
    }
    Some(LaunchGuard { pad_lifetime: std::sync::Arc::new(()), serial, started_at, requested_at, minimum_until, main, main_was_foreground, input_at_start, pad_free_input_at_start, layer })
}

fn launch_input_tick() -> Option<u32> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut input = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    (unsafe { GetLastInputInfo(&mut input) } != 0).then_some(input.dwTime)
}

fn inside_first_reveal(now: Instant, released_at: Instant, first_input: Option<u32>, current_input: Option<u32>) -> bool {
    now.saturating_duration_since(released_at) < SETTLE_AFTER_RELEASE
        && first_input.is_some() && first_input == current_input
}

fn early_reveal_foreground(front: isize, main: Option<isize>, shell: isize, desktop: isize) -> bool {
    front == 0 || Some(front) == main || front == shell || front == desktop
}

fn restore_early_minimized_renderer(serial: u64, guard: &LaunchGuard, surface: Surface) -> Option<bool> {
    let front = unsafe { GetForegroundWindow() };
    if front == surface.hwnd || !early_reveal_foreground(front as isize, guard.main,
        unsafe { GetShellWindow() } as isize, unsafe { GetDesktopWindow() } as isize)
    {
        return None;
    }
    let mut owner = 0;
    if surface.owner != surface.game || unsafe { IsIconic(surface.hwnd) } == 0
        || unsafe { GetWindowThreadProcessId(surface.hwnd, &mut owner) } != surface.thread
        || owner != surface.owner || live_process_creation(surface.game) != Some(surface.birth)
        || !crate::app_controller::input_desktop_matches() || crate::guide::presented()
        || active(serial) != Some(true) || launch_input_tick() != guard.input_at_start
        || unsafe { GetForegroundWindow() } != front
    {
        return None;
    }
    Some(crate::launcher::focus_window(surface.hwnd))
}

/// How long after the reveal Aster keeps handing the front back to the game.
const REVEAL_GUARD: Duration = Duration::from_secs(90);
const REVEAL_GUARD_TRIES: u32 = 8;

fn reveal_interrupted(
    minimized: bool, replaced: bool, aster_in_front: bool, launch_in_front: bool,
) -> bool {
    minimized && launch_in_front || replaced && aster_in_front
}

/// Andrea, 11 Dec (Burnout Paradise Remastered from the EA app): «siccome partiva in exclusive full screen è
/// andato via la finestra di avvio ed è comparsa la finestra grigia con sotto i suggerimenti dei pulsanti di
/// Aster». A game in exclusive fullscreen minimises itself when anything takes activation during its mode
/// switch, and Windows then gives the front to Aster. Recovery is limited to that minimized window
/// or the replacement Bink/renderer window from the same verified game process.
fn keep_game_in_front(id: String, surface: Surface, main: Option<HWND>) {
    let Some(main) = main.map(|hwnd| hwnd as isize) else { return };
    let (pid, birth, first) = (surface.game, surface.birth, surface.hwnd as isize);
    std::thread::spawn(move || {
        let main = main as HWND;
        let start = Instant::now();
        let mut window = first as HWND;
        let mut last_try: Option<Instant> = None;
        let mut tries = 0;
        let mut input = launch_input_tick();
        let mut replaced = false;
        while start.elapsed() < REVEAL_GUARD && tries < REVEAL_GUARD_TRIES {
            std::thread::sleep(Duration::from_millis(150));
            // The Home button opened Aster's panel or switcher: from here on Aster in front is the player's choice.
            if crate::guide::presented() || live_process_creation(pid) != Some(birth) { return; }
            if unsafe { IsWindow(window) } == 0 || window_process(window) != pid {
                // The mode switch can replace the game's window with a new one.
                let Some(found) = game_window_of(pid) else { continue };
                window = found;
                replaced = true;
            }
            let front = unsafe { GetForegroundWindow() };
            let previous_input = input;
            input = launch_input_tick();
            if front == window { replaced = false; }
            let minimized = unsafe { IsIconic(window) } != 0;
            let aster_in_front = front == main;
            // Reaching a live, unminimized game from Aster is a deliberate switch. Recent
            // Windows input also cancels recovery while a fullscreen game is minimized.
            if aster_in_front && ((!minimized && !replaced) || previous_input != input) { return; }
            let launch_in_front = aster_in_front || front == window || front.is_null() || client_loading_window(front);
            let lost = reveal_interrupted(minimized, replaced, aster_in_front, launch_in_front);
            if !lost || interactive_window(front) || !crate::app_controller::input_desktop_matches()
                || last_try.is_some_and(|at: Instant| at.elapsed() < Duration::from_millis(700)) { continue; }
            last_try = Some(Instant::now());
            tries += 1;
            let accepted = crate::launcher::focus_window(window);
            crate::log::info(&format!("launch {id}: the game lost the front after the reveal (minimized={minimized}); \
                put back in front requested={accepted}"));
        }
    });
}

fn window_process(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

/// The game's main window, shown or minimised.
fn game_window_of(pid: u32) -> Option<HWND> {
    struct Search { pid: u32, found: Option<HWND> }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        let search = &mut *(param as *mut Search);
        if window_process(hwnd) == search.pid && IsWindowVisible(hwnd) != 0 && IsWindowEnabled(hwnd) != 0
            && configuration_class(hwnd) != "#32770" && !interactive_window(hwnd) && GetWindow(hwnd, GW_OWNER).is_null()
            && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize == 0 {
            search.found = Some(hwnd);
            return 0;
        }
        1
    }
    let mut search = Search { pid, found: None };
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
    search.found
}

// An exit probe only. It must not turn a Qt setup window into a verified renderer.
fn direct_pcsx2(path: &str, args: &[String], rom: &str, image: &str) -> bool {
    let [options @ .., batch, separator, disc] = args else { return false };
    (options.is_empty() || matches!(options, [arg] if arg == "-fullscreen"))
        && batch == "-batch" && separator == "--"
        && std::path::Path::new(path).is_absolute() && std::path::Path::new(rom).is_absolute()
        && file_name(path).eq_ignore_ascii_case("pcsx2-qt.exe")
        && normalize_path(image) == normalize_path(path) && normalize_path(disc) == normalize_path(rom)
}

fn same_direct_child(spawned: Option<(u32, u64)>, child: Option<(u32, u64)>, start: u64) -> bool {
    child == spawned && child.is_some_and(|(pid, birth)| pid != 0 && start != 0 && birth >= start)
}

const LAUNCHER_EXIT_GRACE: Duration = Duration::from_millis(1000);

// Cheap facts first; the process scan and the registry read run only when all else says «closed».
fn launcher_exited(idle: bool, page_alive: bool, aster_in_front: bool,
    steam_running: impl FnOnce() -> bool, game_alive: impl FnOnce() -> bool) -> bool {
    idle && !page_alive && aster_in_front && !steam_running() && !game_alive()
}

// Steam keeps HKCU\Software\Valve\Steam\Apps\<id>\Running at 1 while any process of the app runs.
fn steam_app_running(game_id: &str) -> Option<bool> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let app = game_id.strip_prefix("steam:").filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))?;
    let key: Vec<u16> = format!("Software\\Valve\\Steam\\Apps\\{app}").encode_utf16().chain(Some(0)).collect();
    let name: Vec<u16> = "Running".encode_utf16().chain(Some(0)).collect();
    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD,
        std::ptr::null_mut(), (&mut value as *mut u32).cast(), &mut size) };
    (status == 0).then_some(value != 0)
}

// Any live process that belongs to this game, by the same identity rules as its windows.
fn game_process_alive(target: &Target) -> bool {
    use windows_sys::Win32::{Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS}};
    let own = std::process::id();
    let mut pids = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        // Unknown means alive: never end a launch on a failed scan.
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() { return true; }
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            if entry.th32ProcessID != 0 && entry.th32ProcessID != own { pids.push(entry.th32ProcessID); }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    pids.into_iter().any(|pid| exe_of(pid).is_some_and(|exe| target.identity(pid, &exe).is_some()))
}

#[test]
fn launcher_exit_needs_every_sign_and_scans_last() {
    let never = || -> bool { panic!("scanned too early") };
    assert!(!launcher_exited(false, false, true, never, never));
    assert!(!launcher_exited(true, true, true, never, never));
    assert!(!launcher_exited(true, false, false, never, never));
    assert!(!launcher_exited(true, false, true, || true, never));
    assert!(!launcher_exited(true, false, true, || false, || true));
    assert!(launcher_exited(true, false, true, || false, || false));
}

fn quiet_before_handoff(since_evidence: Duration, busy: bool, process: bool, surface: bool) -> bool {
    !busy && !process && !surface && since_evidence > Duration::from_secs(2)
}

// Arm while the projected dialog still has focus. Windows may reactivate
// Home before the projection worker observes that its source disappeared.
struct ProjectionInput<'a> {
    app: &'a AppHandle,
    serial: u64,
    sent: Option<Instant>,
}

impl ProjectionInput<'_> {
    fn update(&mut self, blocked: bool) {
        if blocked == self.sent.is_some() && self.sent.is_none_or(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        if self.app.emit_to("main", "aster-projection-input", (self.serial, blocked)).is_ok() {
            self.sent = blocked.then(Instant::now);
        }
    }
}

impl Drop for ProjectionInput<'_> {
    fn drop(&mut self) { self.update(false); }
}

pub fn watch(app: AppHandle, game: Game, pid: Option<u32>, limit: Duration, hold_ms: Option<u64>, mut guard: LaunchGuard,
    mut launcher_windows: Option<crate::launcher::launch_windows::Snapshot>, return_ticket: Option<u64>,
    direct_child: Option<(u32, u64)>) {
    let mut target = Target::new(&game, pid, guard.started_at);
    target.dispatched_client = launcher_windows.as_ref()
        .and_then(crate::launcher::launch_windows::Snapshot::dispatched_client)
        .map(|(path, tick, process)| (path.to_owned(), tick, process));
    let hold = Duration::from_millis(hold_ms.unwrap_or(0).min(5000));
    std::thread::spawn(move || {
        let serial = guard.serial;
        let mut duck = (hold_ms.is_some() && active(serial) == Some(true)).then(crate::launch_audio::Duck::default);
        // A launcher, an existing process and the shared Windows frame host are
        // never audio destinations. Start with a verified direct child if available.
        let mut audio_source = target.child.filter(|&(pid, birth)| duck.is_some()
            && pid != std::process::id() && birth >= guard.started_at
            && exe_of(pid).and_then(|path| target.identity(pid, &path)) == Some(birth));
        if let (Some(audio), Some((pid, birth))) = (duck.as_mut(), audio_source) {
            audio.track(pid, birth);
        }
        if !target.emulator { target.linked = clients::Linked::new(&game); }
        let main_hwnd = guard.main.map(|hwnd| hwnd as HWND);
        let mut emulator_handoff = guard.main_was_foreground;
        let mut layer = guard.layer.take();
        let start = Instant::now();
        let mut stable: Option<(Surface, Instant)> = None;
        let mut search_at = start + BACKGROUND_POLL;
        // A recognized direct emulator can keep playing even if Windows denies foreground.
        // Launcher and wrapper processes must keep their existing confirmed-window watcher.
        let expected_exit_surface = target.child.and_then(|_| emulator_exit_surface(&game));
        let auto_scale = target.emulator && crate::gaming_mode::active() && matches!(
            expected_exit_surface.as_ref(),
            Some(EmulatorExitSurface::MupenRice | EmulatorExitSurface::Cemu | EmulatorExitSurface::Mame(_))
        );
        if auto_scale { target.small_renderer = expected_exit_surface.clone(); }
        let mut attempted = None;
        let mut pending_screen = crate::gaming_mode::emulator_screen::Pending { launch: guard.requested_at, source: None };
        let pcsx2 = target.child.and_then(|(pid, birth)| {
            if !target.emulator || game.emulation_platform.as_deref() != Some("ps2")
                || target.dispatched_client.is_some() || !same_direct_child(direct_child, target.child, guard.started_at) {
                return None;
            }
            let Launch::Exe { path, args, .. } = &game.launch else { return None };
            let process = Process::waitable(pid)?;
            (process.created() == Some(birth)
                && direct_pcsx2(path, args, game.emulated_title_path.as_deref()?, &process.image()?)).then_some(process)
        });
        let mut exit_search_at = expected_exit_surface.as_ref().map(|_| start + BACKGROUND_POLL);
        let mut exit_surface = None;
        let direct_emulator = expected_exit_surface.as_ref().and(target.child).and_then(|(pid, birth)| {
            Process::waitable(pid).filter(|process| process.created() == Some(birth))
        });
        let mut last_focus_retry = None;
        let mut hosted_requests = 0u32;
        let mut foreground_wait_since = None;
        let mut resume_recovery = false;
        let mut logged_background_game = None;
        let mut configuration_search_at = start;
        let mut configuration: Option<ConfigurationWindow> = None;
        // The latest launcher page the player could use. Its first appearance ends the launch scene.
        let mut launcher_page: Option<ConfigurationWindow> = None;
        let mut launcher_gone_since: Option<Instant> = None;
        let mut setup_screen = presentation::Screen::default();
        let mut projected_source = None;
        let mut projection_input = ProjectionInput { app: &app, serial, sent: None };
        let mut presented_setup = None;
        let mut fitted_setup = None;
        let mut focus_attempt: Option<(Instant, bool)> = None;
        let mut windowed_game = None;
        let mut handoff_since = start;
        let mut fade_start = None;
        let mut unseen_retail_since = None;
        let mut fullscreen_reveal = None;
        let mut release_loss_logged = false;
        let mut resize_requested = None;
        let steam = game.source == "steam";
        let mut last_client_activity = start;
        let mut last_launch_evidence = start;
        let mut next_process_check = start;
        let mut game_process_present = false;
        let mut confirmed_store_process = None;
        let mut transferring = false;
        let mut notified = false;
        let mut last_checked: Option<Instant> = None;
        let mut last_front = std::ptr::null_mut();
        let mut library_in_front = false;
        let mut steam_input = false;
        let mut background_prompt = None;
        let mut frame = crate::steam_dialog_frame::Frame::new(&app, &game.id, game.catalog_title(), serial);
        let xenia = matches!(expected_exit_surface, Some(EmulatorExitSurface::Xenia))
            && matches!(&game.launch, Launch::Exe { path, .. }
                if crate::emulators::managed_emulator(std::path::Path::new(path), "xenia", "xenia_canary.exe", ".aster-package"));
        let mut xenia_frame = crate::xenia_prompt::Frame::new(&app, &game.id, serial);
        let mut released: Option<(Surface, Instant, bool)> = None;
        let mut reveal_retry_ends: Option<Instant> = None;
        let mut last_refocus: Option<Instant> = None;
        let mut first_reveal = None;
        let mut first_restore_attempted = false;
        let mut minimized_after_reveal: Option<(Surface, Option<u32>, u32, Option<Instant>)> = None;

        loop {
            let Some(show_cover) = active(serial) else { return };
            let projected = projected_source.is_some_and(|target| setup_screen.ready(target));
            projection_input.update((projected || presentation::black_transition()) && !crate::guide::presented());
            if !show_cover {
                if let Some(mut audio) = duck.take() { audio.release(); }
            }
            if let Some((surface, released_at)) = first_reveal.filter(|_| !first_restore_attempted) {
                if show_cover && inside_first_reveal(Instant::now(), released_at, guard.input_at_start, launch_input_tick()) {
                    if let Some(accepted) = restore_early_minimized_renderer(serial, &guard, surface) {
                        first_restore_attempted = true;
                        crate::log::info(&format!("launch {}: early minimized renderer pid={} restore requested={accepted}",
                            game.id, surface.game));
                        std::thread::sleep(Duration::from_millis(32));
                        continue;
                    }
                } else {
                    first_restore_attempted = true;
                }
            }
            // Andrea, 17 Dec (Assassin's Creed Syndicate): the game switched the TV's mode, was revealed, then
            // minimized itself a second later; the launch went back to waiting for a window that no longer
            // showed, and the screen stayed empty for 40 s until Home was held. While nobody has touched
            // anything since the reveal and nothing else holds the front, put that same game back.
            if released.is_none() && show_cover && !crate::guide::presented() {
                if let Some((surface, input, tries, last)) = minimized_after_reveal.as_mut() {
                    let front = unsafe { GetForegroundWindow() };
                    if *tries < REVEAL_GUARD_TRIES && last.is_none_or(|at| at.elapsed() >= Duration::from_millis(700))
                        && unsafe { IsWindow(surface.hwnd) != 0 && IsIconic(surface.hwnd) != 0 }
                        && live_process_creation(surface.game) == Some(surface.birth)
                        && launch_input_tick() == *input
                        && early_reveal_foreground(front as isize, guard.main,
                            unsafe { GetShellWindow() } as isize, unsafe { GetDesktopWindow() } as isize)
                        && crate::app_controller::input_desktop_matches()
                    {
                        *tries += 1;
                        *last = Some(Instant::now());
                        let accepted = crate::launcher::focus_window(surface.hwnd);
                        crate::log::info(&format!("launch {}: the game minimized itself after the reveal; put back in front requested={accepted} try={}",
                            game.id, tries));
                    }
                }
            }
            if let Some((surface, at, faded)) = released {
                let front = unsafe { GetForegroundWindow() };
                if show_cover && target.aumid.is_some() && surface.hosted() {
                    let previous = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
                        .filter(|r| r.serial == serial).and_then(|r| r.pad_front);
                    let sample = released_pad(previous, surface, front, crate::guide::presented(), Instant::now(), || {
                        candidate(&target, front).filter(|s| foreground_confirmed(*s) && !crate::guide::presented())
                    });
                    if previous != sample {
                        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
                        let Some(request) = active.as_mut().filter(|r| r.serial == serial) else { return; };
                        request.pad_front = sample.filter(|_| request.cover && request.revealed && request.configuration.is_none());
                    }
                }
                let aster_in_front = main_hwnd == Some(front);
                let launch_in_front = front != surface.hwnd
                    && main_hwnd.is_some_and(|hwnd| launch_surface(&target, front, hwnd as HWND));
                if (aster_in_front || launch_in_front) && show_cover && !crate::guide::presented() {
                    released = None;
                    stable = None;
                    fade_start = None;
                    if aster_in_front && surface.identified && surface.fullscreen && !target.emulator
                        && live_process_creation(surface.game) == Some(surface.birth)
                    {
                        // Retail fullscreen can briefly minimize while Windows switches display modes.
                        // Preserve the reveal across the mode change and verify the replacement window.
                        reveal_retry_ends.get_or_insert_with(|| Instant::now() + Duration::from_secs(10));
                        fullscreen_reveal = Some((surface.hwnd, surface.game, surface.birth));
                        let requested = crate::app_controller::input_desktop_matches()
                            && window_process(surface.hwnd) == surface.owner && crate::launcher::focus_window(surface.hwnd);
                        crate::log::info(&format!("launch {}: fullscreen focus temporarily lost (game pid {}, restore requested={requested})",
                            game.id, surface.game));
                        continue;
                    }
                    crate::log::info(&format!("launch {}: a launch window returned to the front; waiting for the game again", game.id));
                    fullscreen_reveal = None;
                    if let Some(hwnd) = main_hwnd.filter(|_| launcher_page.is_none()) { layer = Layer::show(hwnd); }
                    continue;
                }
                if at.elapsed() < SETTLE_AFTER_RELEASE {
                    std::thread::sleep(Duration::from_millis(32));
                    continue;
                }
                if !foreground_confirmed(surface) || !candidate(&target, surface.hwnd)
                    .is_some_and(|current| (current.fullscreen || crate::launcher::compositor_off(&game.id))
                        && current.game == surface.game && current.birth == surface.birth)
                {
                    // Andrea, 17 Dec (Syndicate): «la finestra del gioco che viene catturata all'inizio dopo la
                    // finestra di avvio non rimane semplicemente lì… È già lì». The game switched the TV's mode
                    // once more right after the reveal and lost the front for a moment; Aster threw the reveal
                    // away and went back to waiting, so the launch screen came back over a game already running.
                    // The same window of the same process is still the game: keep it and put it back in front.
                    if surface.identified && !target.emulator && !crate::guide::presented()
                        && unsafe { IsWindow(surface.hwnd) } != 0
                        && live_process_creation(surface.game) == Some(surface.birth)
                        && Instant::now() < *reveal_retry_ends.get_or_insert_with(|| Instant::now() + Duration::from_secs(15))
                    {
                        if last_refocus.is_none_or(|at: Instant| at.elapsed() >= Duration::from_millis(500))
                            && crate::app_controller::input_desktop_matches()
                        {
                            let requested = crate::launcher::focus_window(surface.hwnd);
                            if last_refocus.is_none() {
                                crate::log::info(&format!("launch {}: the revealed game lost the front (display change); kept, put back requested={requested}",
                                    game.id));
                            }
                            last_refocus = Some(Instant::now());
                        }
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                    released = None;
                    stable = None;
                    fade_start = None;
                    continue;
                }
                if let Some(hwnd) = main_hwnd.filter(|_| !crate::guide::presented()) {
                    // Dropping a layer can coincide with a client raising Aster from a native dialog.
                    // Confirm the real window has the foreground and lower Aster before completing.
                    unsafe { curtain_below_foreground(hwnd, surface.hwnd); }
                }
                if !complete(serial) { return; }
                let presentation = if pending_screen.source == Some(surface.hwnd as isize) {
                    "composed"
                } else if surface.hosted() { "hosted" } else { "direct" };
                crate::log::info(&format!("game presentation pid={} mode={presentation}", surface.game));
                pending_screen.delivered(surface.hwnd);
                if let Some(windows) = launcher_windows.filter(|_| surface.identified) {
                    let running = app.state::<crate::store::AppState>().running.lock()
                        .unwrap_or_else(|e| e.into_inner()).clone();
                    windows.finish_launch(&game.id, surface.hwnd, [surface.owner, surface.game], &running);
                }
                crate::log::info(&format!("launch window ready {} pid={} identified={} fullscreen={} faded={faded}",
                    game.id, surface.game, surface.identified, surface.fullscreen));
                let _ = app.emit("game-window-ready", &game.id);
                // From here the TV shows the game through Aster's compositor (game_presenter.rs), unless the
                // player turned the compositor off for this game.
                if CAPTURE_COMPOSITOR && surface.identified && !crate::launcher::compositor_off(&game.id) {
                    let (hwnd, pid, id) = (surface.hwnd as isize, surface.game, game.id.clone());
                    std::thread::spawn(move || {
                        let started = crate::game_presenter::start(hwnd as HWND, pid, &id);
                        crate::log::info(&format!("game compositor {id}: pid={pid} capture started={started}"));
                    });
                }
                if surface.identified {
                    if let Some(ticket) = return_ticket {
                        crate::launcher::game_return::arm(&game.id, guard.requested_at, ticket, surface.hwnd, surface.owner);
                    }
                    crate::launcher::watch_game_exit(&game.id, guard.requested_at, surface.game, surface.birth);
                    if surface.hosted() && surface.fullscreen && !game.is_app() {
                        crate::launcher::remember_hosted_frame(&game.id, guard.requested_at, surface.hwnd as isize, surface.owner,
                            crate::audio_devices::GameProcess { pid: surface.game, created: surface.birth });
                    }
                }
                if surface.identified && !target.emulator && show_cover {
                    keep_game_in_front(game.id.clone(), surface, main_hwnd);
                }
                return;
            }
            if exit_search_at.is_some() && direct_emulator.as_ref().is_some_and(Process::exited) {
                drop(layer.take());
                if complete(serial) {
                    crate::log::info(&format!("launch {}: emulator exited before a game window was ready", game.id));
                    crate::launcher::window_timeout(&app, &game.id, guard.requested_at);
                }
                return;
            }
            let front = unsafe { GetForegroundWindow() };
            if guard.main_was_foreground {
                if let Some(windows) = launcher_windows.as_mut() { windows.observe_foreground(front); }
            }
            // The player can switch away from a DirectX wizard for longer than
            // the launch timeout. Keep watching it without pulling focus back.
            let now = Instant::now();
            if !target.emulator {
                let previous = configuration;
                configuration = enabled_modal(front).and_then(|hwnd| configuration_window(&target, hwnd))
                    .or_else(|| pending_configuration(previous, front, |hwnd| configuration_window(&target, hwnd)));
                // A launcher may keep its settings window open behind the game.
                // A disabled owner is still waiting for its modal dialog.
                let renderer = (configuration.is_some() || previous.is_some() || now >= configuration_search_at || windowed_game.is_some())
                    .then_some(()).filter(|_| configuration.is_none_or(|setup| setup.handle != front as isize))
                    .and_then(|_| candidate(&target, front)).filter(|s| s.identified && foreground_confirmed(*s));
                // A launcher can remain open behind a real windowed game. Only
                // relinquish that page for a distinct, verified and stable renderer.
                let windowed = renderer.filter(|s| !s.fullscreen && (configuration.is_some() || previous.is_some() || windowed_game.is_some())
                    && configuration.or(previous).is_none_or(|c| c.pid != s.game)
                    && (target.child == Some((s.game,s.birth)) || crate::launcher::window_game_id(s.game).as_deref() == Some(game.id.as_str())));
                if windowed != windowed_game.map(|(s,_)| s) { windowed_game = windowed.map(|s| (s, now)); }
                let ready_game = renderer.is_some_and(|s| s.fullscreen)
                    || windowed_game.is_some_and(|(_,since)| now.saturating_duration_since(since) >= WINDOWED_STABLE);
                if ready_game {
                    configuration = None;
                    configuration_search_at = now + CLIENT_POLL;
                } else if configuration.is_none() && (previous.is_some() || now >= configuration_search_at) {
                    configuration_search_at = now + if main_hwnd == Some(front) || layer.is_some() {
                        BACKGROUND_POLL
                    } else { CLIENT_POLL };
                    configuration = visible_configuration_window(&target);
                }
            }
            if handoff_expired(&mut handoff_since, now, configuration.is_some()) { break; }
            if configuration.is_some() { reveal_retry_ends = None; }
            if let Some(request) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|request| request.serial == serial) {
                if request.configuration != configuration && configuration.is_some() && layer.is_some() && show_cover {
                    TRANSITION.store(serial, Ordering::Release);
                }
                request.configuration = configuration;
            }
            if steam && (front != last_front || last_checked.is_none_or(|last| last.elapsed() >= CLIENT_POLL)) {
                last_front = front;
                last_checked = Some(Instant::now());
                let client_in_front = steam_window(front);
                library_in_front = client_in_front && passive_steam_window(front);
                steam_input = client_in_front && !library_in_front;
                background_prompt = if show_cover && !steam_input && main_hwnd == Some(front) {
                    crate::steam_dialog_frame::find_background_launch_prompt(game.catalog_title(), serial)
                } else { None };
                transferring = crate::install::active().iter().any(|job| job.id == game.id);
                if steam_input && !notified {
                    crate::log::info("mode Steam input");
                    let _ = app.emit("game-launch-client", &game.id);
                    notified = true;
                }
            }
            let now = Instant::now();
            if reveal_retry_ends.is_some_and(|deadline| now >= deadline) { break; }
            // A setup is never a renderer, even a maximized setup inside the game's directory.
            let foreground = configuration.is_none().then(|| candidate(&target, front)).flatten();
            let guide_open = crate::guide::presented();
            setup_screen.renderer(foreground.filter(|s| s.identified).map_or(std::ptr::null_mut(), |s| s.hwnd));
            // The game can own the screen while the launch UI is still settling.
            // Don't wait for the fade, or let a launcher, prompt or another session receive input.
            if target.aumid.is_some() {
                let verified = foreground.filter(|s| !guide_open && configuration.is_none() && s.fullscreen && s.hosted()
                    && s.identified && foreground_confirmed(*s)).map(|s| crate::audio_devices::GameProcess {
                        pid: s.game, created: s.birth,
                    });
                {
                    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(current) = active.as_mut().filter(|r| r.serial == serial) else { return; };
                    current.pad_front = verified.map(|process| (front as isize, process, now));
                }
                if let Some(process) = verified.filter(|p| Some(*p) != confirmed_store_process) {
                    confirmed_store_process = Some(process);
                    crate::launcher::watch_game_exit(&game.id, guard.requested_at, process.pid, process.created);
                    crate::log::info("launch: Store renderer owns foreground before visual handoff");
                }
            }
            let direct_renderer_in_front = foreground.is_some_and(|surface| surface.identified
                && target.child == Some((surface.game, surface.birth)) && surface.owner == surface.game);
            if target.emulator && (main_hwnd != Some(front) && !direct_renderer_in_front || guide_open || !show_cover && hold_ms.is_some()) {
                emulator_handoff = false;
            }
            use crate::steam_dialog_frame::Mode;
            let prompt = if steam && show_cover && !guide_open && configuration.is_none() && (steam_input || main_hwnd == Some(front)) {
                frame.advance(steam_input.then_some(front).or(background_prompt))
            } else if xenia && show_cover && !guide_open {
                target.child.and_then(|(pid, birth)| xenia_frame.advance(pid, birth)).map_or(Mode::None, Mode::Covered)
            } else {
                frame.release();
                if !xenia || !show_cover { xenia_frame.release(); }
                Mode::None
            };
            if xenia && (guide_open || foreground.is_some_and(|surface| surface.fullscreen
                && expected_exit_surface.as_ref().is_some_and(|expected| matches_emulator_exit_surface(expected, surface)))) {
                clear_xenia_handoff(serial);
            }
            if steam || xenia {
                if let Some(curtain) = layer.as_ref() { curtain.steam_modal(matches!(prompt, Mode::Covered(_))); }
            }
            let presentation = configuration.filter(|_| !crate::guide::covers_screen()).map(|setup| (setup, front));
            let dialog_in_front = presentation.filter(|(setup,front)| setup.handle == *front as isize).map(|(setup,_)| setup);
            if dialog_in_front.is_none() { setup_screen.update(serial, None, false); }
            if let Some((setup, _)) = presentation {
                let dialog = setup.handle as HWND;
                let changed = presented_setup != presentation;
                let modal = enabled_modal(front) == Some(dialog);
                // A store splash can release the launch layer before the first
                // native page takes focus. Recover it only for that verified
                // page, never across monitors or when returning via Alt+Tab.
                if changed && fitted_setup.is_none() && show_cover && guard.main_was_foreground
                    && front == dialog && native_configuration_window(dialog)
                    && crate::app_controller::permits_game_input(dialog)
                    && crate::app_controller::input_desktop_matches() && active(serial) == Some(true)
                    && window_process(dialog) == setup.pid && live_process_creation(setup.pid) == Some(setup.birth) {
                    if let Some(main) = main_hwnd.filter(|&main| unsafe {
                        let screen = MonitorFromWindow(main, MONITOR_DEFAULTTONULL);
                        !screen.is_null() && MonitorFromWindow(dialog, MONITOR_DEFAULTTONULL) == screen
                            && GetForegroundWindow() == dialog
                    }) {
                        if layer.is_none() && launcher_page.is_none() { layer = Layer::show(main); }
                        if let Some(curtain) = layer.as_ref() {
                            curtain.keep_above(|above| {
                                if above == dialog { CurtainOrder::Cover }
                                else if unsafe { IsWindowVisible(above) } != 0 { CurtainOrder::LeaveAbove }
                                else { CurtainOrder::Unrelated }
                            });
                        }
                    }
                }
                let transitioning = layer.is_some() && show_cover && (front == dialog || modal || main_hwnd == Some(front));
                if changed {
                    focus_attempt = (modal || (transitioning && main_hwnd == Some(front))).then_some((now,false));
                }
                let retry = focus_attempt.is_some_and(|(start,retried)| !retried && now.saturating_duration_since(start) >= Duration::from_millis(120));
                if (changed || retry) && (front == dialog || modal || (transitioning && main_hwnd == Some(front)))
                    && unsafe { GetForegroundWindow() } == front && crate::app_controller::input_desktop_matches()
                    && configuration_window(&target, dialog) == Some(setup) {
                    if front == dialog && fitted_setup != Some(setup) {
                        fitted_setup = Some(setup);
                        present_configuration(dialog, setup.pid);
                    } else if (modal || main_hwnd == Some(front)) && unsafe { IsWindowEnabled(dialog) != 0 } {
                        if retry { if let Some((_,retried)) = &mut focus_attempt { *retried=true; } }
                        crate::launcher::focus_window(dialog);
                    }
                }
                // Do not uncover the disabled owner or the Home underneath during
                // the launch animation. Release only after the new page is opaque.
                let waiting = transitioning && (guard.minimum_until.is_some_and(|end| now < end)
                    || ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
                        .is_some_and(|r| r.serial == serial && r.sound_until.is_some_and(|end| now < end)));
                let switching = transitioning && front != dialog && (unsafe { GetForegroundWindow() == dialog }
                    || focus_attempt.is_some_and(|(start,_)| now.saturating_duration_since(start)<Duration::from_millis(320)));
                let blending = !waiting && dialog_in_front.is_some()
                    && setup_screen.update(serial, dialog_in_front, transitioning);
                if dialog_in_front.is_some() && setup_screen.ready(setup) {
                    projected_source = Some(setup);
                    projection_input.update(!crate::guide::presented());
                }
                // The first page the player can use ends the launch scene and its sound for good.
                // Focus and the later handoff to the game keep their own rules.
                if dialog_in_front.is_some() && (setup_screen.ready(setup) || layer.is_none())
                    && !crate::guide::presented() && unsafe { IsWindowEnabled(dialog) != 0 } {
                    if launcher_page.is_none() {
                        if let Some(mut audio) = duck.take() { audio.release(); }
                        let _ = app.emit_to("main", "game-launch-dismiss", &game.id);
                        crate::log::info(&format!("launch {}: launcher page in use, launch scene ended pid={}", game.id, setup.pid));
                    }
                    launcher_page = Some(setup);
                    launcher_gone_since = None;
                }
                if transitioning && (waiting || switching || blending) {
                    TRANSITION.store(serial, Ordering::Release);
                } else {
                    // SetLayeredWindowAttributes being accepted does not mean
                    // the enlarged frame was composed yet. Flush once, outside
                    // the request lock, before lowering the opaque launch layer.
                    if transitioning && front == dialog && setup_screen.ready(setup)
                        && unsafe { GetForegroundWindow() } == dialog {
                        unsafe { DwmFlush(); }
                    }
                    let _ = TRANSITION.compare_exchange(serial,0,Ordering::AcqRel,Ordering::Acquire);
                    layer = None;
                    if changed && front == dialog && show_cover {
                        if let Some(main) = main_hwnd.filter(|&main| unsafe {
                            let monitor = MonitorFromWindow(main, MONITOR_DEFAULTTONULL);
                            !monitor.is_null() && MonitorFromWindow(dialog, MONITOR_DEFAULTTONULL) == monitor
                        }) {
                            unsafe { curtain_below_foreground(main, dialog); }
                        }
                    }
                }
            } else if let Mode::Covered(dialog) = prompt {
                if let Some(hwnd) = main_hwnd.filter(|_| launcher_page.is_none()) {
                    if layer.is_none() { layer = Layer::show(hwnd); }
                    if let Some(curtain) = layer.as_ref() {
                        curtain.steam_modal(true);
                        curtain.keep_above(|above| {
                            if above == dialog || steam_window(above) && passive_steam_window(above) {
                                CurtainOrder::Cover
                            } else if interactive_window(above) {
                                CurtainOrder::LeaveAbove
                            } else {
                                CurtainOrder::Unrelated
                            }
                        });
                        if front == dialog { crate::launcher::focus_window(hwnd); }
                    }
                }
            } else if let Mode::Native(dialog) = prompt {
                layer = None;
                if let Some(dialog) = dialog { crate::launcher::focus_window(dialog); }
            } else if show_cover && !guide_open && !steam_input && configuration.is_none() && fullscreen_reveal.is_none()
                && launcher_page.is_none() {
                if let Some(hwnd) = main_hwnd {
                    let cover = if let Some(surface) = foreground {
                        unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) == surface.monitor }
                    } else {
                        (library_in_front && unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) == MonitorFromWindow(front, MONITOR_DEFAULTTONULL) }) || launch_surface(&target, front, hwnd)
                    };
                    if cover {
                        unseen_retail_since = None;
                        if layer.is_none() { layer = Layer::show(hwnd); }
                        if let Some(curtain) = layer.as_ref() {
                            curtain.keep_above(|above| {
                                if steam && unsafe { IsWindowVisible(above) } != 0 && steam_window(above) {
                                    if passive_steam_window(above) {
                                        CurtainOrder::Cover
                                    } else {
                                        CurtainOrder::LeaveAbove
                                    }
                                } else if interactive_window(above) {
                                    if spawned_emulator_window(&target, above) { CurtainOrder::Cover }
                                    else { CurtainOrder::LeaveAbove }
                                } else if above == front || launch_surface(&target, above, hwnd) {
                                    CurtainOrder::Cover
                                } else {
                                    CurtainOrder::Unrelated
                                }
                            });
                        }
                    } else if layer.is_some() && !front.is_null() && !hold_unseen_retail(&mut unseen_retail_since, now,
                        || unseen_retail_front(&target, front, hwnd)) {
                        layer = None;
                    }
                }
            } else {
                layer = None;
            }
            presented_setup = presentation;
            if presentation.is_none() { let _ = TRANSITION.compare_exchange(serial,0,Ordering::AcqRel,Ordering::Acquire); }
            // If Windows leaves Aster active, look behind it for the verified game window.
            let can_handoff = configuration.is_none() && matches!(prompt, Mode::None) && !guide_open
                && (main_hwnd == Some(front) || library_in_front) && (show_cover || hold_ms.is_none());
            let mut activate = |surface: Surface| {
                if resume_recovery || !can_handoff || surface.hwnd == front || unsafe { GetForegroundWindow() } != front {
                    return;
                }
                let xenia_confirmed = xenia && xenia_handoff_allowed(serial, front as isize, surface.game, surface.birth);
                let renderer = ForegroundOwner { hwnd: surface.hwnd as isize, thread: surface.thread, pid: surface.owner, birth: surface.birth };
                if target.emulator {
                    let original_handoff = emulator_handoff
                        && may_retry_emulator_foreground(serial, renderer, guard.pad_free_input_at_start);
                    if !(original_handoff || xenia_confirmed) || !may_focus_automatically(serial, hold_ms.is_none())
                        || crate::guide::presented() || !crate::app_controller::input_desktop_matches() {
                        return;
                    }
                }
                if unsafe { GetForegroundWindow() } != front || !may_focus_automatically(serial, hold_ms.is_none()) { return; }
                // Andrea, 15 Dec: Forza Horizon 3 stayed in a window behind Aster until the launch was given up.
                // A Store game lives in a frame of ApplicationFrameHost: Windows refuses the plain request for
                // it, and the game fills the screen by itself only once it is in front.
                if surface.hosted() {
                    if last_focus_retry.is_some_and(|last: Instant| last.elapsed() < CLIENT_POLL) { return; }
                    last_focus_retry = Some(Instant::now());
                    hosted_requests += 1;
                    let accepted = crate::launcher::focus_window_firmly(surface.hwnd);
                    if hosted_requests <= 3 {
                        crate::log::info(&format!("launch background game {} hosted=true windowed={} request={hosted_requests} focus_requested={accepted}",
                            game.id, !surface.fullscreen));
                    }
                    // In Gaming Mode the request owns a single activation. A confirmed live
                    // frame can receive another focus request without starting the app again.
                    if !accepted && !crate::gaming_mode::active() && (2..=4).contains(&hosted_requests) {
                        if let Some(aumid) = target.aumid.clone() { crate::launcher::activate_running_package(aumid, front as isize, serial, surface.game, surface.birth); }
                    }
                    return;
                }
                let accepted = unsafe { SetForegroundWindow(surface.hwnd) } != 0;
                if target.emulator && accepted {
                    emulator_handoff = false;
                    if xenia_confirmed { clear_xenia_handoff(serial); }
                }
                if !surface.identified || main_hwnd != Some(front) { return; }
                if logged_background_game != Some(surface.hwnd) {
                    logged_background_game = Some(surface.hwnd);
                    crate::log::info(&format!("launch background game {} pid={} hwnd={:p} windowed={} focus_requested={accepted}",
                        game.id, surface.owner, surface.hwnd, !surface.fullscreen));
                }
                if accepted || last_focus_retry.is_some_and(|last: Instant| last.elapsed() < CLIENT_POLL) {
                    return;
                }
                let first_retry = last_focus_retry.is_none();
                last_focus_retry = Some(Instant::now());
                let (from, to) = (front as isize, surface.hwnd as isize);
                let (owner, process, birth) = (surface.owner, surface.game, surface.birth);
                let input_at_start = guard.pad_free_input_at_start;
                let emulator = target.emulator;
                // This was an explicit launch from the Aster window. Retry from its UI thread
                // only while the same request, game process and foreground window still match.
                let _ = app.run_on_main_thread(move || unsafe {
                    let hwnd = to as HWND;
                    let mut current_owner = 0;
                    GetWindowThreadProcessId(hwnd, &mut current_owner);
                    if may_focus_automatically(serial, hold_ms.is_none()) && GetForegroundWindow() == from as HWND
                        && current_owner == owner && live_process_creation(process) == Some(birth)
                        && IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 && IsHungAppWindow(hwnd) == 0
                        && (if xenia_confirmed { xenia_handoff_allowed(serial, from, process, birth) }
                            else { !emulator || may_retry_emulator_foreground(serial, renderer, input_at_start) })
                        && !crate::guide::presented() && crate::app_controller::input_desktop_matches()
                    {
                        let requested = SetForegroundWindow(hwnd) != 0;
                        if requested && xenia_confirmed { clear_xenia_handoff(serial); }
                        if first_retry { crate::log::info(&format!("launch UI thread foreground retry requested={requested}")); }
                    } else if first_retry {
                        crate::log::info("launch UI thread foreground retry no longer eligible");
                    }
                });
            };
            if exit_search_at.is_some_and(|at| now >= at) {
                let monitor = main_hwnd.map_or(std::ptr::null_mut(),
                    |hwnd| unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) });
                let found = visible_game(&target, monitor, expected_exit_surface.as_ref())
                    .filter(|surface| surface.birth >= guard.started_at);
                if found != exit_surface.map(|(surface, _)| surface) {
                    exit_surface = found.map(|surface| (surface, now));
                }
                exit_search_at = Some(now + BACKGROUND_POLL);
                if let Some((surface, since)) = exit_surface {
                    let waited = if surface.fullscreen { FULLSCREEN_STABLE } else { WINDOWED_STABLE };
                    if now.saturating_duration_since(since) >= waited && active(serial).is_some() {
                        crate::launcher::watch_game_exit(&game.id, guard.requested_at, surface.game, surface.birth);
                        exit_search_at = None;
                    }
                }
            }
            let game_surface = foreground.or_else(|| {
                if !can_handoff { return None; }
                let monitor = unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTONULL) };
                if monitor.is_null() { return None; }
                stable.and_then(|(surface, _)| candidate(&target, surface.hwnd))
                    .filter(|surface| surface.monitor == monitor)
                    .or_else(|| {
                        if now < search_at { return None; }
                        search_at = now + BACKGROUND_POLL;
                        visible_game(&target, monitor, None)
                    })
            }).filter(|surface| !target.emulator || !guide_open && !matches!(prompt, Mode::Covered(_)) && surface.identified
                && target.child == Some((surface.game, surface.birth)) && surface.owner == surface.game
                && (!surface.fullscreen && !xenia || expected_exit_surface.as_ref()
                    .is_none_or(|expected| matches_emulator_exit_surface(expected, *surface))));
            let client_busy = configuration.is_some() || transferring || steam_input
                || matches!(prompt, Mode::Covered(_) | Mode::Native(_));
            if let Some(audio) = duck.as_mut() {
                if let Some(surface) = game_surface.filter(|s| s.identified && s.birth >= guard.started_at) {
                    audio_source = Some((surface.game, surface.birth));
                }
                if let Some((pid, birth)) = audio_source { audio.track(pid, birth); }
            }
            if client_busy { last_client_activity = now; }
            let process_check_due = now >= next_process_check;
            if process_check_due {
                next_process_check = now + CLIENT_POLL;
                game_process_present = target.child.is_some_and(|(pid, birth)| {
                    exe_of(pid).is_some_and(|path| !auxiliary(file_name(&path))) && live_process_creation(pid) == Some(birth)
                }) || crate::launcher::game_audio_processes(&game.id).iter()
                    .any(|process| live_process_creation(process.pid) == Some(process.created));
            }
            if client_busy || game_surface.is_some() || game_process_present {
                last_launch_evidence = now;
            }
            // «Exit» in a launcher: its last page and process are gone, no process of the game
            // runs and Steam no longer runs the app. Return to Aster without waiting for the limit.
            // A game that starts later keeps the launch alive through any of these.
            if let Some(page) = launcher_page.filter(|_| process_check_due) {
                let closed = launcher_exited(configuration.is_none() && !guide_open && game_surface.is_none() && !game_process_present,
                    live_process_creation(page.pid) == Some(page.birth),
                    front.is_null() || main_hwnd == Some(front) || library_in_front,
                    || steam && steam_app_running(&game.id) == Some(true),
                    || game_process_alive(&target));
                if !closed {
                    launcher_gone_since = None;
                } else if now.saturating_duration_since(*launcher_gone_since.get_or_insert(now)) >= LAUNCHER_EXIT_GRACE {
                    drop(layer.take());
                    if let Some(mut audio) = duck.take() { audio.release(); }
                    if complete(serial) {
                        crate::log::info(&format!("launch {}: launcher closed without a game, back to Aster after {} ms",
                            game.id, start.elapsed().as_millis()));
                        crate::launcher::launcher_closed(&app, &game.id, guard.requested_at);
                    }
                    return;
                }
            }
            if quiet_before_handoff(now.saturating_duration_since(last_launch_evidence), client_busy,
                game_process_present, game_surface.is_some()) {
                if confirmed_store_process.is_some_and(|p| live_process_creation(p.pid) != Some(p.created)) {
                    crate::log::info("launch: confirmed Store game exited before visual handoff");
                    break;
                }
                if process_check_due && pcsx2.as_ref().is_some_and(Process::exited) && !guide_open && !resume_recovery
                    && target.child.is_some_and(|(pid, _)| live_process_creation(pid).is_none())
                    && main_hwnd == Some(front) && !front.is_null()
                    && crate::launcher::game_audio_processes(&game.id).is_empty()
                    && visible_game(&target, std::ptr::null_mut(), None).is_none()
                    && unsafe { GetForegroundWindow() } == front
                    && ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|r|
                        r.serial == serial && r.requested_at == guard.requested_at && r.id == game.id
                        && !r.revealed && r.resume_released.is_none() && r.configuration.is_none()) {
                    crate::log::info("launch: direct PCSX2 exited before visual handoff");
                    break;
                }
            }
            if launch_wait_expired(now - last_client_activity, now - last_launch_evidence, limit, client_busy) { break; }
            // The game must not change the TV's mode (display_lock.rs). Loaded as soon as its window is verified.
            if let Some(found) = game_surface.filter(|s| DISPLAY_LOCK && s.identified && s.owner == s.game && !s.hosted() && !target.emulator
                && !crate::launcher::compositor_off(&game.id)) {
                crate::display_lock::protect(found.game, found.birth, &game.id);
            }
            if game_surface != stable.map(|(current, _)| current) {
                stable = game_surface.map(|surface| (surface, now));
                foreground_wait_since = None;
                if fade_start.take().is_some() {
                    if let Some(curtain) = layer.as_mut() { curtain.set_alpha(255); }
                }
            }
            let Some((surface, stable_since)) = stable else {
                std::thread::sleep(Duration::from_millis(32));
                continue;
            };
            let stable_duration = now.saturating_duration_since(stable_since);
            let compositor_off = crate::launcher::compositor_off(&game.id);
            if surface.identified && !surface.fullscreen
                && stable_duration >= if surface.hosted() { FULLSCREEN_STABLE } else { WINDOWED_STABLE } &&
                resize_requested.is_none_or(|(hwnd, at)| hwnd != surface.hwnd || now.saturating_duration_since(at) >= Duration::from_millis(800)) {
                // Bring up only the verified game, behind the cover, then let its frame settle.
                activate(surface);
                if foreground_confirmed(surface) {
                    // Hosted windows must use the Windows fullscreen contract. Native games
                    // keep their own foreground window and input while DWM fills the margins.
                    if candidate(&target, surface.hwnd) != Some(surface) { continue; }
                    if !surface.hosted() && !compositor_off {
                        use crate::gaming_mode::emulator_screen::{self, Scale};
                        if attempted == Some((surface.hwnd, surface.birth)) {
                            pending_screen.release();
                        } else {
                            pending_screen.release();
                            attempted = Some((surface.hwnd, surface.birth));
                            let scale = if auto_scale { Scale::Auto } else { Scale::Fit };
                            if emulator_screen::prepare(surface.hwnd, surface.owner, surface.birth, scale, guard.requested_at) {
                                pending_screen.source = Some(surface.hwnd as isize);
                                crate::log::info(&format!("game compositor: fitted client requested pid={}", surface.owner));
                            }
                        }
                    }
                    // With the compositor off, game_borderless leaves a native frame alone and only asks
                    // a Store game for Windows' own full screen.
                    let fitted = crate::gaming_mode::game_borderless(surface.hwnd as isize, surface.owner);
                    if target.emulator && resize_requested.is_none_or(|(hwnd, _)| hwnd != surface.hwnd) {
                        crate::log::info(&format!("emulator screen: borderless requested pid={} bounds={:?} accepted={fitted}",
                            surface.owner, surface.bounds));
                    }
                }
                resize_requested = Some((surface.hwnd, now));
            }
            // Without Aster's compositor a stable windowed game is shown as the game made it.
            if !surface.fullscreen && !(compositor_off && surface.identified && stable_duration >= WINDOWED_STABLE) {
                std::thread::sleep(Duration::from_millis(32));
                continue;
            }
            let Some(sound_until) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
                .filter(|r| r.serial == serial).map(|r| r.sound_until) else { return; };
            if ready_to_reveal(now, stable_duration, hold, show_cover, guard.minimum_until, sound_until) {
                if !foreground_confirmed(surface) {
                    activate(surface);
                    // Windows can keep a ready renderer behind Aster even after repeated requests.
                    // Fade the launch UI back into the app and leave the live session available to Resume.
                    if !resume_recovery && can_handoff && show_cover && layer.is_some() && main_hwnd == Some(front)
                        && surface.identified && surface.owner == surface.game && unsafe { GetForegroundWindow() } == front
                        && crate::app_controller::input_desktop_matches() {
                        let waiting = *foreground_wait_since.get_or_insert(now);
                        let patience = if target.emulator {
                            EMULATOR_FOREGROUND_RECOVERY
                        } else if game.id.eq_ignore_ascii_case("epic:Fortnite") {
                            // The fullscreen window can precede the interactive viewport by several seconds.
                            Duration::from_secs(30)
                        } else {
                            FOREGROUND_RECOVERY
                        };
                        if now.saturating_duration_since(waiting) >= patience && release_for_resume(serial, surface) {
                            if let Some(mut audio) = duck.take() { audio.release(); }
                            resume_recovery = true;
                            drop(layer.take());
                            let _ = app.emit_to("main", "game-launch-dismiss", &game.id);
                            crate::log::info(&format!("launch {}: renderer still behind Aster, released curtain for Resume", game.id));
                        }
                    } else {
                        foreground_wait_since = None;
                    }
                    std::thread::sleep(BACKGROUND_POLL);
                    continue;
                }
                foreground_wait_since = None;
                if let Some(curtain) = layer.as_mut().filter(|_| target.emulator || !hold.is_zero()) {
                    if target.emulator && fade_start.is_none() {
                        unsafe { DwmFlush(); }
                        if !foreground_confirmed(surface) || candidate(&target, surface.hwnd) != Some(surface) { continue; }
                    }
                    if let Some(mut audio) = duck.take() { audio.release(); }
                    let started = *fade_start.get_or_insert(now);
                    let progress = (now.saturating_duration_since(started).as_secs_f32() / FADE.as_secs_f32()).clamp(0.0, 1.0);
                    let alpha = (255.0 * (1.0 - progress).powi(2)).round() as u8;
                    if curtain.set_alpha(alpha) && progress < 1.0 {
                        std::thread::sleep(Duration::from_millis(16));
                        continue;
                    }
                }
                if !foreground_confirmed(surface) || candidate(&target, surface.hwnd) != Some(surface)
                { continue; }
                if let Some(mut audio) = duck.take() { audio.release(); }
                if presentation::black_transition() {
                    unsafe { DwmFlush(); }
                    if !foreground_confirmed(surface) || candidate(&target, surface.hwnd) != Some(surface) { continue; }
                }
                setup_screen.release();
                let revealed_window = (surface.hwnd, surface.game, surface.birth);
                let faded_now = layer.as_ref().is_some_and(|value| value.opacity == 0);
                let recovering_reveal = fullscreen_reveal == Some(revealed_window);
                let faded = faded_now || recovering_reveal;
                let verify_release = layer.is_some() || recovering_reveal;
                if let Some(curtain) = layer.take() {
                    // A fullscreen game can briefly lose activation during a display change.
                    // Once revealed, do not put Aster back above it while waiting for focus.
                    if faded_now && surface.identified && surface.fullscreen && !target.emulator {
                        fullscreen_reveal = Some(revealed_window);
                        if guard.main_was_foreground && guard.input_at_start.is_some() {
                            first_reveal.get_or_insert((surface, Instant::now()));
                        }
                    }
                    drop(curtain);
                }
                if verify_release {
                    // The game can minimize or lose activation during the display
                    // transition while Aster releases the layered window.
                    if !foreground_stays_after_release(|| active(serial).is_some()
                        && !crate::guide::presented() && foreground_confirmed(surface)) {
                        if !release_loss_logged && active(serial).is_some() {
                            let front = unsafe { GetForegroundWindow() };
                            let mut front_pid = 0;
                            unsafe { GetWindowThreadProcessId(front, &mut front_pid); }
                            crate::log::info(&format!("launch handoff interrupted {} game_pid={} foreground_pid={} minimized={}",
                                game.id, surface.game, front_pid, unsafe { IsIconic(surface.hwnd) != 0 }));
                            release_loss_logged = true;
                        }
                        stable = None;
                        fade_start = None;
                        continue;
                    }
                }
                if !foreground_confirmed(surface) || !remember_reveal(serial, surface.identified) { continue; }
                released = Some((surface, Instant::now(), faded));
                if surface.identified && !target.emulator {
                    minimized_after_reveal = Some((surface, launch_input_tick(), 0, None));
                }
                // The game is on screen: a looping soundbite stops now, not when the watch ends.
                let _ = app.emit("game-curtain-released", &game.id);
                crate::log::write("LOCAL", &format!("game handoff elapsed_ms={} hosted={} faded={}",
                    guard.requested_at.elapsed().as_millis(), surface.hosted(), faded));
                continue;
            }
            std::thread::sleep(Duration::from_millis(32));
        }
        drop(layer);
        if complete(serial) && !resume_recovery {
            crate::log::warn(&format!("launch {}: foreground game window not confirmed within {}s", game.id, start.elapsed().as_secs()));
            crate::launcher::window_timeout(&app, &game.id, guard.requested_at);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcsx2_exit_only_accepts_direct_batch_and_the_selected_disc() {
        let path = r"C:\Emu\pcsx2-qt.exe";
        let rom = r"F:\Disc 1.iso";
        let check = |exe: &str, args: &[&str], image: &str|
            direct_pcsx2(exe, &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(), rom, image);
        let batch = ["-batch", "--", rom];
        assert!(check(path, &batch, path));
        assert!(check(path, &["-fullscreen", "-batch", "--", rom], "c:/emu/PCSX2-QT.EXE"));
        assert!(!check(path, &batch, r"C:\Other\pcsx2-qt.exe"));
        assert!(!check(r"C:\Emu\wrapper.exe", &batch, r"C:\Emu\wrapper.exe"));
        assert!(!check(path, &["-batch", "--", "other.iso"], path));
        assert!(!check(path, &["-batch", "--", rom, "-option"], path));
        assert!(!check(path, &["--launcher", "-batch", "--", rom], path));
        assert!(!check(path, &["--", rom], path));
    }

    #[test]
    fn pcsx2_exit_requires_original_child_and_birth() {
        let original = Some((31, 100));
        assert!(same_direct_child(original, original, 99));
        assert!(!same_direct_child(original, original, 101));
        assert!(!same_direct_child(original, Some((31, 101)), 99));
        assert!(!same_direct_child(original, Some((32, 100)), 99));
        assert!(!same_direct_child(None, None, 99));
        assert!(!same_direct_child(None, original, 99));
    }

    #[test]
    fn pcsx2_exit_preserves_store_quiet_period_and_live_evidence() {
        for mask in 0..8 {
            for ms in [0, 1999, 2000, 2001, 62000] {
                assert_eq!(quiet_before_handoff(Duration::from_millis(ms), mask & 1 != 0, mask & 2 != 0,
                    mask & 4 != 0), ms > 2000 && mask == 0);
            }
        }
    }

    #[test]
    fn onda_ends_on_its_own_clock_without_delaying_a_late_game() {
        let start = Instant::now();
        let end = start + Duration::from_millis(1795);
        let ready = |ms| ready_to_reveal(start + Duration::from_millis(ms), FULLSCREEN_STABLE,
            Duration::ZERO, true, Some(end), None);
        assert!(!ready(885));
        assert!(!ready(1794));
        assert!(ready(1795));
        assert!(ready(25_750));
        // The configured wait still starts on the stable renderer, even after a slow sync.
        let late = start + Duration::from_secs(26);
        let hold = Duration::from_millis(1700);
        assert!(!ready_to_reveal(late, FULLSCREEN_STABLE, hold, true, Some(end), None));
        assert!(ready_to_reveal(late, hold, hold, true, Some(end), None));
    }

    #[test]
    fn onda_preserves_a_long_soundbite_during_cloud_sync_but_b_skips_it() {
        let start = Instant::now();
        let end = Some(start + ONDA_LIMIT);
        let sound = Some(start + Duration::from_millis(785) + SOUNDBITE_LIMIT);
        let ready = |ms| ready_to_reveal(start + Duration::from_millis(ms), FULLSCREEN_STABLE,
            Duration::ZERO, true, end, sound);
        assert!(!ready(25_750));
        assert!(!ready(30_784));
        assert!(ready(30_785));
        assert!(ready_to_reveal(start, FULLSCREEN_STABLE, Duration::from_secs(5), false, end, sound));
        assert!(!ready_to_reveal(start, Duration::ZERO, Duration::ZERO, false, end, sound));
        assert!(ready_to_reveal(start, FULLSCREEN_STABLE, Duration::ZERO, true, None, None));
    }

    #[test]
    fn onda_an_older_launch_cannot_consume_the_next_dismissal() {
        let mut slot = Some(Preparing { serial: 12, id: "xbox:game".into(), dismissed: true,
            minimum_until: None, sound_until: None });
        assert!(take_preparing(&mut slot, 11).is_none());
        assert!(take_preparing(&mut slot, 12).unwrap().dismissed);
        assert!(take_preparing(&mut slot, 12).is_none());
    }

    #[test]
    fn onda_hide_does_not_cancel_but_a_new_launch_supersedes_even_the_same_title() {
        let mut slot = Some(Preparing { serial: 7, id: "epic:a".into(), dismissed: false,
            minimum_until: None, sound_until: None });
        assert_eq!(dismiss_visible(slot.as_mut(), None).as_deref(), Some("epic:a"));
        assert_eq!(dismiss_visible(slot.as_mut(), None), None);
        assert!(owns_preparation(&slot, 7, "epic:a"));
        slot = Some(Preparing { serial: 8, id: "gog:c".into(), dismissed: false,
            minimum_until: None, sound_until: None });
        assert!(!owns_preparation(&slot, 7, "epic:a"));
        assert!(!owns_preparation(&slot, 7, "gog:c"));
        assert!(!owns_preparation(&slot, 8, "epic:a"));
        assert!(take_preparing(&mut slot, 7).is_none());
        assert!(owns_preparation(&slot, 8, "gog:c"));
        assert!(take_preparing(&mut slot, 8).is_some());
        assert!(!owns_preparation(&slot, 7, "epic:a"));
    }

    #[test]
    fn onda_guide_dismisses_one_visible_id_only_once() {
        let mut request = Request {
            id: "old".into(), serial: 10, requested_at: Instant::now(), cover: true, revealed: false,
            resume_released: None, pad_front: None, configuration: None, xenia_handoff: None,
            foreground: LaunchForeground::default(), sound_until: None,
        };
        let mut next = Preparing { serial: 11, id: "new".into(), dismissed: false, minimum_until: None, sound_until: None };
        assert_eq!(dismiss_visible(Some(&mut next), Some(&mut request)).as_deref(), Some("new"));
        assert!(next.dismissed && !request.cover);
        assert_eq!(dismiss_visible(Some(&mut next), Some(&mut request)), None);
        request.cover = true;
        assert_eq!(dismiss_visible(Some(&mut next), Some(&mut request)).as_deref(), Some("old"));
        assert_eq!(dismiss_visible(None, Some(&mut request)), None);
    }

    fn store_frame() -> Surface {
        Surface { hwnd: 2 as HWND, thread: 7, owner: 11, game: 12, birth: 43,
            monitor: std::ptr::null_mut(), bounds: [0, 0, 1920, 1080], fullscreen: true, identified: true }
    }

    #[test]
    fn released_store_pad_stays_fresh_for_the_full_settling_interval() {
        let frame = store_frame();
        let start = Instant::now();
        let mut sample = None;
        let mut verified = 0;
        for ms in (0..=2500).step_by(32).chain([2500]) {
            let now = start + Duration::from_millis(ms);
            sample = released_pad(sample, frame, frame.hwnd, false, now, || {
                verified += 1;
                Some(frame)
            });
            let (window, game, seen) = sample.unwrap();
            assert_eq!(window, frame.hwnd as isize);
            assert_eq!((game.pid, game.created), (frame.game, frame.birth));
            assert!(now.duration_since(seen) <= PAD_FRONT_TTL);
        }
        assert!(verified > 10 && verified < 25);
    }

    #[test]
    fn released_store_pad_survives_resolution_changes_but_not_a_replaced_frame() {
        let frame = store_frame();
        let now = Instant::now();
        let seen = released_pad(None, frame, frame.hwnd, false, now, || Some(frame));
        let resized = Surface { bounds: [0, 0, 2560, 1440], monitor: 4 as HMONITOR, ..frame };
        assert!(released_pad(seen, frame, frame.hwnd, false, now + PAD_FRONT_TTL, || Some(resized)).is_some());
        for switched in [Surface { thread: 9, ..resized }, Surface { hwnd: 3 as HWND, ..resized }] {
            assert!(released_pad(seen, frame, frame.hwnd, false, now + PAD_FRONT_TTL, || Some(switched)).is_none());
        }
    }

    #[test]
    fn released_store_pad_requires_fresh_identity_after_focus_loss_or_panel() {
        let frame = store_frame();
        let now = Instant::now();
        let seen = released_pad(None, frame, frame.hwnd, false, now, || Some(frame));
        assert!(seen.is_some());
        let away = released_pad(seen, frame, 3 as HWND, false, now, || unreachable!());
        assert!(away.is_none());
        let panel = released_pad(seen, frame, frame.hwnd, true, now, || unreachable!());
        assert!(panel.is_none());
        assert!(released_pad(panel, frame, frame.hwnd, false, now, || None).is_none());
        assert!(released_pad(away, frame, frame.hwnd, false, now, || Some(frame)).is_some());
        for changed in [Surface { birth: 44, ..frame }, Surface { game: 14, ..frame },
            Surface { owner: 19, ..frame }, Surface { fullscreen: false, ..frame },
            Surface { identified: false, ..frame }] {
            assert!(released_pad(seen, frame, frame.hwnd, false, now + PAD_FRONT_TTL, || Some(changed)).is_none());
        }
    }

    #[test]
    fn shell_frame_needs_one_distinct_living_renderer() {
        assert_eq!(one_renderer(std::iter::empty()), None);
        assert_eq!(one_renderer([(7, 42), (7, 42)].into_iter()), Some((7, 42)));
        assert_eq!(one_renderer([(7, 42), (7, 43)].into_iter()), None);
        assert_eq!(one_renderer([(7, 42), (8, 41)].into_iter()), None);
    }

    #[test]
    fn exit_retires_only_the_revealed_request_for_that_session() {
        let requested_at = Instant::now();
        let mut active = Some(Request {
            id: "epic:game".into(), serial: 10, requested_at, cover: false, revealed: false, resume_released: None, pad_front: None,
            configuration: None, xenia_handoff: None, foreground: LaunchForeground::default(), sound_until: None,
        });
        // A wrapper can end before any game appears. Keep its failure reporting, even
        // when the user has already dismissed the cover.
        retire_revealed_request(&mut active, "epic:game", requested_at);
        let request = active.as_mut().unwrap();
        assert!(!request.cover);
        request.revealed = true;
        retire_revealed_request(&mut active, "epic:other", requested_at);
        retire_revealed_request(&mut active, "epic:game", requested_at - Duration::from_secs(1));
        assert!(active.is_some());
        retire_revealed_request(&mut active, "epic:game", requested_at);
        assert!(active.is_none());
    }
    use windows_sys::Win32::System::{StationsAndDesktops::*, Threading::GetCurrentThreadId};

    #[test]
    fn emulator_can_retry_after_its_own_brief_foreground_event() {
        let renderer = ForegroundOwner { hwnd: 2, thread: 7, pid: 18, birth: 45 };
        let mut focus = LaunchForeground { main: 1, started_at: 20, ..Default::default() };
        focus.observe(9, 19, || panic!("a delayed event belongs to the preceding launch"));
        focus.observe(1, 21, || panic!("Aster's own event must not invalidate launch input"));
        assert!(focus.permits_renderer(renderer, || panic!("a launch-key release alone must not block focus")));
        focus.observe(renderer.hwnd, 22, || Some(renderer));
        focus.observe(1, 23, || unreachable!());
        focus.observe(renderer.hwnd, 24, || Some(renderer));
        assert!(focus.permits_renderer(renderer, || true));
        assert!(!focus.permits_renderer(renderer, || false));
        assert!(!focus.permits_renderer(ForegroundOwner { birth: 46, ..renderer }, || true));
        focus.observe(9, 25, || None);
        focus.observe(renderer.hwnd, 26, || Some(renderer));
        assert!(!focus.permits_renderer(renderer, || true));
    }

    #[test]
    fn an_emulator_that_rebuilds_its_window_keeps_its_turn() {
        let first = ForegroundOwner { hwnd: 2, thread: 7, pid: 18, birth: 45 };
        let rebuilt = ForegroundOwner { hwnd: 3, thread: 8, ..first };
        let mut focus = LaunchForeground { main: 1, started_at: 20, ..Default::default() };
        focus.observe(first.hwnd, 21, || Some(first));
        focus.observe(rebuilt.hwnd, 22, || Some(rebuilt));
        assert!(focus.permits_renderer(rebuilt, || true));
        // Another program in between still ends it.
        focus.observe(9, 23, || Some(ForegroundOwner { hwnd: 9, thread: 9, pid: 30, birth: 50 }));
        assert!(!focus.permits_renderer(rebuilt, || true));
    }

    #[test]
    fn reveal_guard_does_not_take_a_working_window_back_from_aster() {
        assert!(!reveal_interrupted(false, false, true, true));
        assert!(reveal_interrupted(true, false, true, true));
        assert!(reveal_interrupted(false, true, true, true));
        assert!(!reveal_interrupted(true, false, false, false));
        assert!(!reveal_interrupted(false, true, false, false));
    }

    #[test]
    fn first_reveal_restore_defers_to_new_input_and_unrelated_windows() {
        let start = Instant::now();
        let half_second = start + Duration::from_millis(469);
        assert!(inside_first_reveal(half_second, start, Some(40), Some(40)));
        assert!(!inside_first_reveal(half_second, start, Some(40), Some(41)));
        assert!(!inside_first_reveal(half_second, start, None, None));
        assert!(!inside_first_reveal(start + SETTLE_AFTER_RELEASE, start, Some(40), Some(40)));
        assert!(early_reveal_foreground(0, Some(1), 2, 3));
        assert!(early_reveal_foreground(1, Some(1), 2, 3));
        assert!(early_reveal_foreground(2, Some(1), 2, 3));
        assert!(early_reveal_foreground(3, Some(1), 2, 3));
        assert!(!early_reveal_foreground(4, Some(1), 2, 3));
    }

    #[test]
    fn keeps_an_existing_curtain_only_for_a_short_verified_transition() {
        let now = Instant::now();
        let mut since = None;
        assert!(!hold_unseen_retail(&mut since, now, || false));
        assert_eq!(since, None);
        assert!(hold_unseen_retail(&mut since, now, || true));
        assert!(hold_unseen_retail(&mut since, now + Duration::from_millis(32), || true));
        assert!(!hold_unseen_retail(&mut since, now + Duration::from_millis(64), || false));
        assert!(hold_unseen_retail(&mut since, now + UNSEEN_RETAIL_GRACE - Duration::from_millis(1), || true));
        assert!(!hold_unseen_retail(&mut since, now + UNSEEN_RETAIL_GRACE, || panic!("expired window should not be probed")));
    }

    #[test]
    fn launch_wait_stops_after_evidence_disappears() {
        let seconds = Duration::from_secs;
        assert!(!launch_wait_expired(seconds(800), seconds(800), seconds(150), true));
        assert!(!launch_wait_expired(seconds(59), seconds(59), seconds(150), false));
        assert!(launch_wait_expired(seconds(60), seconds(60), seconds(150), false));
        assert!(launch_wait_expired(seconds(400), seconds(60), seconds(150), false));
        assert!(!launch_wait_expired(seconds(149), Duration::ZERO, seconds(150), false));
        assert!(launch_wait_expired(seconds(150), Duration::ZERO, seconds(150), false));
        assert!(launch_wait_expired(seconds(8), seconds(8), seconds(8), false));
    }

    #[test]
    fn store_client_loading_programs_stay_under_the_curtain() {
        for name in ["eadesktop.exe", "ealauncher.exe", "upc.exe", "ubisoftconnect.exe", "battle.net.exe",
            "epicgameslauncher.exe", "galaxyclient.exe", "gamesplashscreen.exe", "bootstrapper.exe", "crash bandicoot 4 launcher.exe"] {
            assert!(loading_program(name), "{name}");
        }
        for name in ["steam.exe", "steamwebhelper.exe", "credentialuibroker.exe", "explorer.exe", "game.exe", "discord.exe"] {
            assert!(!loading_program(name), "{name}");
        }
    }

    #[test]
    fn cemu_exit_watcher_accepts_only_renderer_titles() {
        assert!(cemu_running_title("2.6 - FPS: 60.00 [OpenGL] SuDokuL [TitleId: 00050000-12345678]"));
        assert!(cemu_running_title("2.6 - FPS: 30.00 [Vulkan] Homebrew [TitleId: 00050000-abcd1234]"));
        for title in [
            "2.6", "2.6 - Compiling shaders", "GamePad", "2.6 - FPS: 0.00 [OpenGL] SuDokuL [TitleId: 00050000-12345678]",
            "2.6 - FPS: 60.00 [OpenGL] SuDokuL [TitleId: 00000000-00000000]",
        ] {
            assert!(!cemu_running_title(title), "{title}");
        }
    }

    #[test]
    fn curtain_requires_exact_foreground_through_release_interval() {
        let start = Instant::now();
        assert!(foreground_stays_after_release(|| true));
        assert!(start.elapsed() >= RELEASE_STABLE);
        let mut checks = 0;
        assert!(!foreground_stays_after_release(|| {
            checks += 1;
            checks < 3
        }));
        assert_eq!(checks, 3);
    }

    #[test]
    fn retail_launch_helpers_are_not_games() {
        for setup in ["DXSETUP.exe", "vc_redist.x64.exe", "vcredist_x86.exe", "dotnetfx35setup.exe"] {
            assert!(auxiliary(setup));
            assert!(!loading_program(setup));
        }
        assert!(!auxiliary("PrinceOfPersia_Launcher.exe"));
        for launcher in ["FortniteBootstrapper.exe", "FortniteLauncher.exe", "FortniteClient-Win64-Shipping_EAC_EOS.exe",
            "FortniteClient-Win64-Shipping_BE.exe", "mcclauncher.exe", "PlayGTAV.exe", "Rockstar-Games-Launcher.exe", "SocialClubHelper.exe",
            "GTA5_Enhanced_BE.exe", "TheCrewMotorfest_BE.exe", "Crash Bandicoot 4 Launcher.exe"] {
            assert!(auxiliary(launcher), "{launcher}");
        }
        for game in ["FortniteClient-Win64-Shipping.exe", "MCC-Win64-Shipping.exe", "GTA5_Enhanced.exe", "TheCrewMotorfest.exe", "RDR2.exe", "Lava-Win64-Shipping.exe"] {
            assert!(!auxiliary(game), "{game}");
        }
    }

    #[test]
    fn setup_pause_recovers_the_same_wizard_without_reusing_a_stale_page() {
        let first = ConfigurationWindow { handle: 10, pid: 11, birth: 12 };
        let mut session = SetupSession { serial: 1, last: first, deadline: None };
        let start = Instant::now();
        assert!(session.observe(None, start, |last| (last == first).then_some(SETUP_PAUSE)));
        assert!(session.observe(None, start + Duration::from_secs(8), |last| (last == first).then_some(SETUP_PAUSE)));
        assert!(session.observe(Some(first), start + Duration::from_secs(9), |_| unreachable!()));
        assert!(session.deadline.is_none());
        let next = ConfigurationWindow { handle: 20, ..first };
        assert!(session.observe(Some(next), start + Duration::from_secs(12), |_| unreachable!()));
        assert!(session.observe(None, start + Duration::from_secs(13), |last| (last == next).then_some(SETUP_PAUSE)));
        assert!(!session.observe(None, start + Duration::from_secs(23), |_| unreachable!()));
    }

    #[test]
    fn setup_restore_can_beat_the_first_worker_poll_but_not_renew_a_missing_scan() {
        let last = ConfigurationWindow { handle: 10, pid: 11, birth: 12 };
        let start = Instant::now();
        let scan = CLIENT_POLL + BACKGROUND_POLL;
        for already_paused in [false, true] {
            let mut session = SetupSession { serial: 1, last, deadline: None };
            if already_paused {
                assert!(session.observe(None, start, |_| Some(SETUP_PAUSE)));
            }
            let restored = start + Duration::from_secs(8);
            assert!(session.observe(None, restored, |_| Some(scan)));
            assert!(session.observe(None, restored + CLIENT_POLL, |_| Some(scan)));
            assert!(!session.observe(None, restored + scan, |_| unreachable!()));
        }
    }

    #[test]
    fn setup_pause_never_transfers_to_another_process_or_reused_pid() {
        let first = ConfigurationWindow { handle: 10, pid: 11, birth: 12 };
        let start = Instant::now();
        for replacement in [ConfigurationWindow { pid: 21, ..first }, ConfigurationWindow { birth: 22, ..first }] {
            let mut session = SetupSession { serial: 1, last: first, deadline: None };
            assert!(session.observe(None, start, |_| Some(SETUP_PAUSE)));
            assert!(!session.observe(Some(replacement), start + Duration::from_millis(40), |_| unreachable!()));
        }
        let mut session = SetupSession { serial: 1, last: first, deadline: None };
        assert!(!session.observe(None, start, |_| None));
        assert!(!configuration_controls(std::ptr::null_mut()));
    }

    #[test]
    fn configuration_geometry_is_monitor_relative_and_never_resizes_a_wizard() {
        let monitor = RECT { left: -1920, top: -240, right: 0, bottom: 800 };
        let dialog = RECT { left: 40, top: 20, right: 640, bottom: 420 };
        assert_eq!(centered_configuration(dialog, monitor), Some((-1260, 80)));
        assert_eq!(centered_configuration(RECT { left: -1260, top: 80, right: -660, bottom: 480 }, monitor), None);
        assert_eq!(centered_configuration(RECT { right: 3200, ..dialog }, monitor), None);
        assert_eq!(centered_configuration(RECT::default(), monitor), None);
    }

    #[test]
    fn setup_without_controls_requires_a_bundled_directx_image() {
        let root = normalize_dir(r"F:\SteamLibrary\steamapps\common\Prince of Persia");
        let exe = r"F:\SteamLibrary\steamapps\common\Prince of Persia\DirectX\DXSETUP.exe";
        assert!(bundled_directx(Some(&root), exe));
        assert!(!bundled_directx(None, exe));
        for path in [r"F:\SteamLibrary\steamapps\common\Prince of Persia 2\DirectX\DXSETUP.exe",
                     r"F:\SteamLibrary\steamapps\common\Prince of Persia\DirectX\Other.exe",
                     r"C:\Temp\DXSETUP.exe"] {
            assert!(!bundled_directx(Some(&root), path));
        }
    }

    #[test]
    fn setup_survives_alt_tab_but_not_a_reused_handle_and_yields_to_its_next_page() {
        let setup = ConfigurationWindow { handle: 10, pid: 70, birth: 101 };
        let prompt = ConfigurationWindow { handle: 11, ..setup };
        let elsewhere = 12isize as HWND;
        let behind = |new| pending_configuration(Some(setup), elsewhere, |hwnd|
            if hwnd == setup.handle as HWND { new } else { None });
        assert!(behind(Some(setup)) == Some(setup));
        assert!(behind(Some(ConfigurationWindow { birth: 102, ..setup })).is_none());
        assert!(behind(Some(ConfigurationWindow { pid: 80, ..setup })).is_none());
        assert!(behind(None).is_none());
        assert!(pending_configuration(Some(setup), prompt.handle as HWND, |hwnd|
            (hwnd == prompt.handle as HWND).then_some(prompt)) == Some(prompt));
    }

    #[test]
    fn setup_survives_the_client_deadline_then_the_normal_limits_resume() {
        let mut since = Instant::now();
        let late = since + CLIENT_HANDOFF_LIMIT + Duration::from_secs(10);
        assert!(!handoff_expired(&mut since, late, true));
        assert!(!handoff_expired(&mut since, late + Duration::from_secs(1), false));
        assert!(handoff_expired(&mut since, late + CLIENT_HANDOFF_LIMIT, false));
        assert!(!launch_wait_expired(CLIENT_HANDOFF_LIMIT, CLIENT_HANDOFF_LIMIT, EMPTY_LAUNCH_LIMIT, true));
        assert!(launch_wait_expired(EMPTY_LAUNCH_LIMIT, EMPTY_LAUNCH_LIMIT, EMPTY_LAUNCH_LIMIT, false));
    }

    #[test]
    fn steam_launch_status_and_options_are_distinct() {
        for status in ["Avvio in corso...", "Launching...", "Wird gestartet\u{a0}…"] {
            assert!(passive_steam_title(status, true, false));
            assert!(!passive_steam_title(status, true, true));
        }
        assert!(passive_steam_title("Steam", false, false));
        assert!(!passive_steam_title("Steam", false, true));
        for prompt in ["Sign in to Steam", "Accedi a Steam", "Steam Guard", "Avvia SONIC X SHADOW GENERATIONS", "Launch Options", "Steam", "Aggiornamento..."] {
            assert!(!passive_steam_title(prompt, true, false));
        }
    }

    #[test]
    fn steam_prompts_take_priority_over_topmost_launch_status() {
        use CurtainOrder::*;
        assert!(should_raise([Unrelated, Cover], true));
        assert!(!should_raise([Cover, LeaveAbove], true));
        assert!(!should_raise([LeaveAbove, Cover], false));
        assert!(!should_raise([Unrelated], true));
    }

    struct TestWindow(HWND);

    impl TestWindow {
        fn new(title: &str) -> Self {
            let title = title.encode_utf16().chain([0]).collect::<Vec<_>>();
            let hwnd = unsafe {
                CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, windows_sys::core::w!("STATIC"), title.as_ptr(),
                    WS_POPUP, -10000, -10000, 40, 40, std::ptr::null_mut(),
                    std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
            };
            assert!(!hwnd.is_null());
            unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
            Self(hwnd)
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) { unsafe { DestroyWindow(self.0) }; }
    }

    struct TestDesktop(HDESK, HDESK);

    impl TestDesktop {
        fn new() -> Self {
            unsafe {
                let thread = GetCurrentThreadId();
                let name: Vec<_> = format!("AsterCurtainTest-{}-{thread}\0", std::process::id()).encode_utf16().collect();
                let desk = CreateDesktopW(name.as_ptr(), std::ptr::null(), std::ptr::null(), 0,
                    DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS, std::ptr::null());
                assert!(!desk.is_null());
                let previous = GetThreadDesktop(thread);
                assert_ne!(SetThreadDesktop(desk), 0);
                Self(previous, desk)
            }
        }
    }

    impl Drop for TestDesktop {
        fn drop(&mut self) {
            unsafe { SetThreadDesktop(self.0); CloseDesktop(self.1); }
        }
    }

    fn before(front: HWND, behind: HWND) -> bool {
        std::iter::successors(Some(behind), |hwnd| {
            let above = unsafe { GetWindow(*hwnd, GW_HWNDPREV) };
            (!above.is_null()).then_some(above)
        }).take(128).any(|hwnd| hwnd == front)
    }

    #[test]
    fn curtain_demotes_directly_behind_the_game_without_activation() {
        let _desktop = TestDesktop::new();
        let host = TestWindow::new("Aster curtain fixture");
        let game = TestWindow::new("Gameplay fixture");
        let before_focus = unsafe { GetForegroundWindow() };
        unsafe {
            assert_ne!(SetWindowPos(host.0, HWND_TOPMOST, 0, 0, 0, 0, POSITION), 0);
            assert!(before(host.0, game.0));
            assert_ne!(SetWindowPos(host.0, HWND_NOTOPMOST, 0, 0, 0, 0, POSITION), 0);
            assert!(before(host.0, game.0)); // The old first move still put Aster above the game.
            assert_ne!(SetWindowPos(host.0, HWND_TOPMOST, 0, 0, 0, 0, POSITION), 0);
            curtain_below_foreground(host.0, game.0);
            assert_eq!(GetWindowLongPtrW(host.0, GWL_EXSTYLE) & WS_EX_TOPMOST as isize, 0);
            assert!(before(game.0, host.0));
            assert_eq!(GetForegroundWindow(), before_focus);
            assert_ne!(SetWindowPos(game.0, HWND_TOPMOST, 0, 0, 0, 0, POSITION), 0);
            assert_ne!(SetWindowPos(host.0, HWND_TOPMOST, 0, 0, 0, 0, POSITION), 0);
            curtain_below_foreground(host.0, game.0);
            assert_eq!(GetWindowLongPtrW(host.0, GWL_EXSTYLE) & WS_EX_TOPMOST as isize, 0);
            assert!(before(game.0, host.0));
        }
    }

    #[test]
    fn curtain_covers_a_new_splash_leaves_login_available_and_releases() {
        let _desktop = TestDesktop::new();
        let host = TestWindow::new("Aster curtain fixture");
        let splash = TestWindow::new("Starting game");
        let original_style = unsafe { GetWindowLongPtrW(host.0, GWL_EXSTYLE) };
        let mut cover = Layer::show(host.0).expect("early launch curtain");
        assert!(before(host.0, splash.0));
        assert_ne!(unsafe { SetWindowPos(splash.0, HWND_TOPMOST, 0, 0, 0, 0, POSITION) }, 0);
        assert!(before(splash.0, host.0));
        cover.keep_above(|hwnd| if hwnd == splash.0 { CurtainOrder::Cover } else { CurtainOrder::Unrelated });
        assert!(before(host.0, splash.0));
        assert!(!interactive_window(splash.0));
        let login = TestWindow::new("Sign in to Xbox");
        assert_ne!(unsafe { SetWindowPos(login.0, HWND_TOPMOST, 0, 0, 0, 0, POSITION) }, 0);
        assert_ne!(unsafe { SetWindowPos(splash.0, HWND_TOPMOST, 0, 0, 0, 0, POSITION) }, 0);
        cover.keep_above(|hwnd| if interactive_window(hwnd) { CurtainOrder::LeaveAbove } else { CurtainOrder::Cover });
        assert!(before(login.0, host.0));
        drop(login);
        assert!(cover.set_alpha(0));
        drop(cover);
        assert!(before(splash.0, host.0));
        assert_eq!(unsafe { GetWindowLongPtrW(host.0, GWL_EXSTYLE) }, original_style);
    }

    #[test]
    fn full_screen_requires_all_four_edges_even_on_an_offset_display() {
        let monitor = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
        assert!(fills_monitor(&monitor, &monitor, 18));
        assert!(!fills_monitor(&RECT { bottom: 1040, ..monitor }, &monitor, 18));
        assert!(!fills_monitor(&RECT { left: -1880, ..monitor }, &monitor, 18));
        assert!(fills_monitor(&RECT { left: -1919, ..monitor }, &monitor, 1));
        assert!(!fills_monitor(&RECT { right: -2, ..monitor }, &monitor, 1));
    }
}
