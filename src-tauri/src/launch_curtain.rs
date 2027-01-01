//! Wait for the game's foreground surface before handing it the screen.
pub(crate) mod hold;
mod client_pages;
mod ea_licence;
mod gate;
mod keeper;
mod steam_license;
mod prompt_backdrop;
mod sight;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Mutex, atomic::{AtomicU64, Ordering}};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, POINT, RECT},
    Graphics::{
        Dwm::{DwmFlush, DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TRANSITIONS_FORCEDISABLED},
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
pub(crate) use clients::uses_ubisoft;
mod presentation;
pub(crate) use presentation::{client, monitor, Host, Layout, Thumbnail};
pub(crate) use presentation::{PanelBlack, projected_area, projected_pointer, resume_projection, has_projection, black_transition, projected_before, wait_new_projection};

const FULLSCREEN_STABLE: Duration = Duration::from_millis(750);
const WINDOWED_STABLE: Duration = Duration::from_secs(2);
/// Two seconds were not enough for a game that takes one to answer Windows after a minute and a half of loading.
const FOREGROUND_RECOVERY: Duration = Duration::from_secs(10);
/// Andrea, 14 Dec: Flycast sometimes showed Aster behind the launch window. The log of that launch: its
/// window stayed behind Aster while the game loaded, the curtain was given up after two seconds and the
/// window came to the front nine seconds later. An emulator Aster started itself gets that time.
const EMULATOR_FOREGROUND_RECOVERY: Duration = Duration::from_secs(20);
/// Andrea, 21 Dec (Deathloop from Epic): the game's first window refused the focus, the launch screen
/// gave up two seconds later and the game then opened its real window behind Aster. While a game is
/// still starting, its first windows (a splash, a loading window) come and go: the launch screen stays
/// and keeps handing the focus to the newest one for this long after the start before it falls back
/// to Resume.
const GAME_START_SETTLE: Duration = Duration::from_secs(30);

/// Whether the launch screen may give up on a game window that Windows keeps behind Aster.
fn may_release_for_resume(emulator: bool, waited: Duration, patience: Duration, since_start: Duration) -> bool {
    waited >= patience && (emulator || since_start >= GAME_START_SETTLE)
}

#[test]
fn a_starting_game_keeps_its_launch_screen() {
    let s = Duration::from_secs;
    // Two seconds behind Aster just after the start: a splash or loading window, keep waiting.
    assert!(!may_release_for_resume(false, s(2), FOREGROUND_RECOVERY, s(17)));
    assert!(!may_release_for_resume(false, s(29), FOREGROUND_RECOVERY, s(29)));
    // Once the game has had time to open its real window, Resume as before.
    assert!(may_release_for_resume(false, s(10), FOREGROUND_RECOVERY, s(30)));
    assert!(!may_release_for_resume(false, s(3), FOREGROUND_RECOVERY, s(94)));
    assert!(!may_release_for_resume(false, s(1), FOREGROUND_RECOVERY, s(60)));
    // Emulators keep their own patience.
    assert!(may_release_for_resume(true, s(20), EMULATOR_FOREGROUND_RECOVERY, s(20)));
    assert!(!may_release_for_resume(true, s(19), EMULATOR_FOREGROUND_RECOVERY, s(60)));
}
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

/// Andrea, 28 Dec (LEGO Batman, ARC Raiders): the first window of a game can hold the front a good while before it shows. After
/// a sixth of a second the launch screen gave way, and that window flashed when it opened.
const UNSEEN_RETAIL_GRACE: Duration = Duration::from_secs(20);

fn transfer_keeps_cover(game_id: &str, transfer: &crate::install::Progress) -> bool {
    transfer.id == game_id && transfer.state != "paused"
}

fn launch_wait_expired(since_client: Duration, since_evidence: Duration, limit: Duration, client_busy: bool) -> bool {
    !client_busy && (since_client >= limit || since_evidence >= limit.min(EMPTY_LAUNCH_LIMIT))
}

fn license_waits_for_panel(guide_open: bool, show_cover: bool, resumed: bool, question: Option<steam_license::Question>) -> bool {
    guide_open && show_cover && !resumed && question == Some(steam_license::Question::License)
}

// Steam's log never records the end of a ShowEula wait. While Aster's licence screen is open for this launch,
// the 60 s launch limit must not run, whatever window is in front, or an accepted licence starts nothing.
fn license_keeps_cover(in_panel: bool, pending: bool) -> bool { in_panel || pending }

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
    steam_progress: Option<(ForegroundOwner, Instant)>,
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
    crate::steam_update_client::yield_foreground();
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

/// `stable`: since the window last changed. `held`: the time that counts for the delay the player chose.
fn ready_to_reveal(now: Instant, stable: Duration, held: Duration, hold: Duration, cover: bool,
    minimum_until: Option<Instant>, sound_until: Option<Instant>) -> bool {
    stable >= FULLSCREEN_STABLE && (!cover || (held >= hold
        && minimum_until.is_none_or(|end| now >= end) && sound_until.is_none_or(|end| now >= end)))
}

/// Andrea, 28 Dec: «quando si entra in gioco, basta. E mi raccomando che lasci la finestra al gioco». With its picture on the
/// screen a game only has to hold still for a blink, and this long after it no other wait counts.
const SEEN_SETTLE: Duration = Duration::from_millis(300);
const SEEN_LIMIT: Duration = Duration::from_millis(1500);
/// A game being taken off its own screen shows the change to the player: it gets a little more.
const SEEN_KEPT_LIMIT: Duration = Duration::from_secs(3);
/// Where Aster cannot see the picture: from when the game's window is there, after the delay the player chose.
const UNSEEN_LIMIT: Duration = Duration::from_secs(4);
/// A game with its picture that never becomes as large as the screen is shown at its own size. A splash is gone by then.
const OWN_SIZE: Duration = Duration::from_secs(15);

fn settled(stable: Duration, seen: bool) -> Duration {
    if seen && stable >= SEEN_SETTLE { stable.max(FULLSCREEN_STABLE) } else { stable }
}

/// The one limit over every other wait. `seen`: since the game in front shows its picture; `there`: since its window is there;
/// `loading`: its window has nothing in it yet, which has limits of its own (sight.rs).
fn must_leave(seen: Option<Duration>, there: Duration, loading: bool, hold: Duration) -> bool {
    match seen {
        Some(seen) => seen >= SEEN_LIMIT,
        None => !loading && there >= hold + UNSEEN_LIMIT,
    }
}

#[test]
fn a_game_on_the_screen_is_never_covered_for_long() {
    let ms = Duration::from_millis;
    // The same for every game: neither the delay chosen in Settings nor a frame that keeps changing goes past it.
    for hold in [0, 1700, 5000] {
        assert!(!must_leave(Some(ms(1499)), ms(1499), false, ms(hold)));
        assert!(must_leave(Some(ms(1500)), ms(1500), false, ms(hold)));
    }
    assert!(!must_leave(None, ms(60_000), true, ms(1700)), "a black window is still loading");
    assert!(!must_leave(None, ms(5_600), false, ms(1700)) && must_leave(None, ms(5_700), false, ms(1700)));
    assert_eq!(settled(ms(299), true), ms(299));
    assert_eq!(settled(ms(300), true), FULLSCREEN_STABLE);
    assert_eq!(settled(ms(300), false), ms(300));
}

/// The player has been given this game and it is still there: the launch screen never comes back over it. An emulator can take
/// its window away and make another one: meanwhile there is nothing of the game to see.
fn given(game: Option<Surface>, emulator: bool) -> bool {
    game.is_some_and(|game| live_process_creation(game.game) == Some(game.birth)
        && (!emulator || unsafe { IsWindowVisible(game.hwnd) } != 0))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ConfigurationWindow { handle: isize, pid: u32, birth: u64 }

static SERIAL: AtomicU64 = AtomicU64::new(1);
static ACTIVE: Mutex<Option<Request>> = Mutex::new(None);

pub(crate) fn diagnostic_clock() -> Result<Option<crate::diagnostics::launch_timeline::Clock>, ()> {
    let active = ACTIVE.try_lock().map_err(|_| ())?;
    Ok(active.as_ref().map(|r| crate::diagnostics::launch_timeline::Clock::new(r.serial, r.requested_at)))
}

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
    steam: Option<EarlySteam>,
}

// A renderer can reach the screen behind Home, then exit before the reveal.
// Keep the original input stamp. The session tracker can lag by three polls.
#[derive(Clone, Copy)]
struct EarlySteam {
    renderer: isize,
    tick: u32,
    input: Option<u32>,
    successor: Option<ForegroundOwner>,
    ended: Option<Instant>,
}

impl EarlySteam {
    fn observe(&mut self, hwnd: isize, tick: u32, owner: impl FnOnce() -> Option<ForegroundOwner>) {
        if hwnd == 0 || tick.wrapping_sub(self.tick) > i32::MAX as u32 || self.input.is_none() { return; }
        if hwnd == self.renderer {
            self.successor = None;
        } else if let Some(window) = owner() {
            if self.successor.replace(window).is_some_and(|former| former != window) {
                self.input = None;
            }
        } else {
            self.input = None;
        }
    }

    fn may_return(self, owner: Option<ForegroundOwner>, input: Option<u32>) -> bool {
        self.input.is_some() && self.input == input && self.successor.is_some() && self.successor == owner
    }
}

impl LaunchForeground {
    fn observe(&mut self, hwnd: isize, tick: u32, owner: impl FnOnce() -> Option<ForegroundOwner>) {
        if hwnd == 0 || hwnd == self.main || tick.wrapping_sub(self.started_at) > i32::MAX as u32
            || matches!(self.transition, ForegroundTransition::Interrupted) { return; }
        let next = owner();
        // Home and the Control Center in their own window are Aster too, not the player leaving the launch.
        if next.is_some_and(|window| window.pid == std::process::id()) { return; }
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

/// How many of the UI thread's retries use the plain request before the firm one (launcher::focus_window_firmly).
const PLAIN_FOCUS_RETRIES: u32 = 1;
/// How many firm requests one game window gets. Each one presses a key nobody sees, so it is not repeated
/// for ever: after these, the plain request goes on and the launch falls back to Resume as before.
const FIRM_FOCUS_RETRIES: u32 = 8;

/// How many times a launcher's page left behind is asked for again: once at once, then every second.
const PAGE_FOCUS_REPEATS: u32 = 6;

fn page_focus_due(repeated: u32, since_last: Duration) -> bool {
    repeated < PAGE_FOCUS_REPEATS && since_last >= if repeated == 0 { Duration::from_millis(120) } else { Duration::from_secs(1) }
}

#[test]
fn a_launcher_page_left_behind_is_asked_for_a_few_times() {
    assert!(!page_focus_due(0, Duration::from_millis(60)) && page_focus_due(0, Duration::from_millis(120)));
    assert!(!page_focus_due(1, Duration::from_millis(500)) && page_focus_due(1, Duration::from_secs(1)));
    assert!(!page_focus_due(PAGE_FOCUS_REPEATS, Duration::from_secs(9)));
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum FocusRetry { Plain, Firm }

fn focus_retry_method(attempt: u32) -> FocusRetry {
    if attempt > PLAIN_FOCUS_RETRIES && attempt <= PLAIN_FOCUS_RETRIES + FIRM_FOCUS_RETRIES { FocusRetry::Firm } else { FocusRetry::Plain }
}

/// Whether the window now in front lets the launch keep handing the screen to the emulator: Aster's own
/// windows (the launch screen, Home, the Control Center) and the emulator itself do; any other program
/// means the player went somewhere else, and Aster never drags them back.
fn handoff_survives_front(main_in_front: bool, aster_window: bool, renderer_in_front: bool) -> bool {
    main_in_front || aster_window || renderer_in_front
}

#[test]
fn refused_focus_gets_a_limited_number_of_firm_requests() {
    assert_eq!(focus_retry_method(1), FocusRetry::Plain);
    assert_eq!(focus_retry_method(2), FocusRetry::Firm);
    assert_eq!(focus_retry_method(1 + FIRM_FOCUS_RETRIES), FocusRetry::Firm);
    assert_eq!(focus_retry_method(2 + FIRM_FOCUS_RETRIES), FocusRetry::Plain);
    assert_eq!((1..=100).filter(|&n| focus_retry_method(n) == FocusRetry::Firm).count() as u32, FIRM_FOCUS_RETRIES);
}

#[test]
fn only_another_program_in_front_ends_the_emulator_handoff() {
    assert!(handoff_survives_front(true, true, false));
    // The Control Center in its own window, or the emulator already in front.
    assert!(handoff_survives_front(false, true, false));
    assert!(handoff_survives_front(false, false, true));
    // Alt+Tab, the Start menu or a click on another program.
    assert!(!handoff_survives_front(false, false, false));
}

#[test]
fn aster_panels_do_not_interrupt_the_launch_but_another_program_does() {
    let own = std::process::id();
    let renderer = ForegroundOwner { hwnd: 20, thread: 2, pid: own.wrapping_add(7), birth: 9 };
    let rebuilt = ForegroundOwner { hwnd: 21, ..renderer };
    let panel = ForegroundOwner { hwnd: 30, thread: 3, pid: own, birth: 1 };
    let other = ForegroundOwner { hwnd: 40, thread: 4, pid: own.wrapping_add(8), birth: 5 };
    let mut launch = LaunchForeground { main: 10, started_at: 100, ..Default::default() };
    launch.observe(30, 110, || Some(panel));
    assert!(launch.permits_renderer(renderer, || false), "Home over Aster is not the player leaving");
    launch.observe(20, 120, || Some(renderer));
    // The emulator rebuilds its window and Windows gives the front back to Aster in between.
    launch.observe(10, 125, || Some(panel));
    launch.observe(21, 130, || Some(rebuilt));
    assert!(launch.permits_renderer(rebuilt, || true));
    // Keyboard or mouse after the handoff: never taken back.
    assert!(!launch.permits_renderer(rebuilt, || false));
    launch.observe(40, 140, || Some(other));
    assert!(!launch.permits_renderer(rebuilt, || true));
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
    observe_output_front(hwnd);
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(request) = active.as_mut() else { return };
    if let Some(exit) = request.foreground.steam.as_mut() {
        exit.observe(hwnd as isize, event_tick, || ForegroundOwner::read(hwnd));
    }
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
    release_to(serial, ForegroundOwner { hwnd: surface.hwnd as isize, thread: surface.thread, pid: surface.owner, birth: surface.birth })
}

fn release_to(serial: u64, game: ForegroundOwner) -> bool {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(request) = active.as_mut().filter(|request| request.serial == serial && request.cover) else { return false; };
    request.cover = false;
    request.resume_released = Some(game);
    true
}

fn may_focus_automatically(serial: u64, without_cover: bool) -> bool {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|request| {
        request.serial == serial && request.resume_released.is_none() && request.configuration.is_none()
            && (request.cover || without_cover)
    })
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
pub(crate) fn session_ended(id: &str, requested_at: Instant) -> bool {
    {
        let mut game = OUTPUT_GAME.lock().unwrap_or_else(|e| e.into_inner());
        if game.as_ref().is_some_and(|g| g.launch == requested_at) { *game = None; }
    }
    crate::gaming_mode::emulator_screen::end(requested_at);
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    retire_revealed_request(&mut active, id, requested_at);
    let Some(exit) = active.as_mut().filter(|r| r.id == id && r.requested_at == requested_at)
        .and_then(|r| r.foreground.steam.as_mut()) else { return false; };
    exit.ended = Some(Instant::now());
    true
}

const EARLY_EXIT_SETTLE: Duration = Duration::from_millis(3500);

fn take_early_exit(serial: u64) -> Option<EarlySteam> {
    take_ended_request(&mut ACTIVE.lock().unwrap_or_else(|e| e.into_inner()), serial)
}

fn take_ended_request(active: &mut Option<Request>, serial: u64) -> Option<EarlySteam> {
    let request = active.as_ref().filter(|r| r.serial == serial && !r.revealed
        && r.resume_released.is_none() && r.configuration.is_none())?;
    let mut exit = request.foreground.steam.filter(|exit| exit.ended.is_some())?;
    if !request.cover { exit.input = None; }
    *active = None;
    Some(exit)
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

/// The game whose launch window is still in front of the player, and that window.
pub(crate) fn covered() -> Option<(String, isize)> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .filter(|request| request.cover && !request.revealed && request.resume_released.is_none())
        .map(|request| (request.id.clone(), request.foreground.main))
}

pub(crate) fn panel_launch() -> Option<u64> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .filter(|request| request.configuration.is_none()).map(|request| request.serial)
}

pub(crate) fn panel_launch_matches(serial: u64, game: &str) -> bool {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .is_some_and(|request| request.serial == serial && request.id == game && request.configuration.is_none())
}

// Home may arrive while Steam's automatic progress window owns the foreground
// behind the launch screen. A title alone does not establish a pending launch.
fn progress_owner(request: &Request, main: isize, front: isize, now: Instant) -> Option<(u64, ForegroundOwner)> {
    let (owner, seen) = request.steam_progress?;
    (request.cover && !request.revealed && request.configuration.is_none() && request.foreground.main == main
        && owner.hwnd == front && now.saturating_duration_since(seen) <= CLIENT_POLL + BACKGROUND_POLL)
        .then_some((request.serial, owner))
}

// A popup already being prepared can outpace the first client poll. Only
// use the observed activation to set Back's destination, never to request
// activation of the main window. The live checks below still exclude prompts.
fn popup_progress_owner(request: &Request, main: isize, front: isize, now: Instant, serial: u64) -> Option<(u64, ForegroundOwner)> {
    if request.serial != serial || !request.id.starts_with("steam:") || request.resume_released.is_some() {
        return None;
    }
    if request.steam_progress.is_some() { return progress_owner(request, main, front, now); }
    let ForegroundTransition::OneWindow(owner) = request.foreground.transition else { return None };
    (request.cover && !request.revealed && request.configuration.is_none()
        && request.foreground.main == main && owner.hwnd == front).then_some((serial, owner))
}

pub(crate) fn steam_progress_behind_cover(main: HWND, front: HWND) -> bool {
    steam_progress_for_panel(main, front, None)
}

pub(crate) fn steam_progress_for_panel(main: HWND, front: HWND, waiting: Option<u64>) -> bool {
    let current = || ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|r| {
        let now = Instant::now();
        match waiting {
            Some(serial) => popup_progress_owner(r, main as isize, front as isize, now, serial),
            None => progress_owner(r, main as isize, front as isize, now),
        }
    });
    let Some(observed) = current() else { return false; };
    unsafe {
        let output = MonitorFromWindow(main, MONITOR_DEFAULTTONULL);
        if output.is_null() || MonitorFromWindow(front, MONITOR_DEFAULTTONULL) != output
            || IsWindowVisible(main) == 0 || IsIconic(main) != 0 || IsWindowEnabled(main) == 0
            || IsWindowVisible(front) == 0 || IsIconic(front) != 0 || IsHungAppWindow(front) != 0 { return false; }
    }
    // Exclude the Library, active modals and prompts even if Steam reused its window.
    steam_window(front) && steam_panel_may_yield(front, false) && ForegroundOwner::read(front) == Some(observed.1)
        && crate::steam_dialog_frame::framed().is_none() && current() == Some(observed)
        && unsafe { GetForegroundWindow() == front }
}

#[derive(Default)]
struct PanelClaim {
    target: Option<(isize, Option<crate::audio_devices::GameProcess>, u32)>,
    retry: Option<(Instant, u8)>,
}

impl PanelClaim {
    // A changed input sample between polling and UI dispatch cancels the
    // request, and a mouse in use changes it all the time. Asked again for as
    // long as the panel waits, about a second, for this exact window and ticket.
    fn due(&mut self, now: Instant, hwnd: isize, renderer: Option<crate::audio_devices::GameProcess>, ticket: u32) -> bool {
        let target = Some((hwnd, renderer, ticket));
        if self.target != target {
            self.target = target;
            self.retry = Some((now + Duration::from_millis(160), 5));
            true
        } else if let Some((_, left)) = self.retry.filter(|(deadline, _)| now >= *deadline) {
            self.retry = (left > 1).then(|| (now + Duration::from_millis(160), left - 1));
            true
        } else { false }
    }
}

#[test]
fn launch_panel_claim_retries_for_a_second_per_window_process_and_ticket() {
    let mut claim = PanelClaim::default();
    let now = Instant::now();
    let game = Some(crate::audio_devices::GameProcess { pid: 18, created: 4 });
    assert!(claim.due(now, 10, game, 1));
    assert!(!claim.due(now + Duration::from_millis(159), 10, game, 1));
    for turn in 1..=5 { assert!(claim.due(now + Duration::from_millis(160 * turn), 10, game, 1)); }
    assert!(!claim.due(now + Duration::from_millis(960), 10, game, 1));
    let later = now + Duration::from_secs(2);
    assert!(!claim.due(later, 10, game, 1));
    assert!(claim.due(later, 11, game, 1));
    assert!(claim.due(later, 11, game, 2));
    assert!(claim.due(later, 11, Some(crate::audio_devices::GameProcess { pid: 18, created: 5 }), 2));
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

/// Another launch has been asked for and has not begun yet, with its launch screen or without.
pub(crate) fn launch_requested() -> bool { PREPARING.lock().unwrap_or_else(|e| e.into_inner()).is_some() }

/// Only the main window should hide its pointer during the initial cloud sync.
/// Pending requests do not own any other surface or change input routing.
pub(crate) fn preparing_cover() -> bool {
    PREPARING.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|p| !p.dismissed)
}

/// The program Windows shows its own questions with (its firewall, 28 Dec), from Windows' own folder only.
fn windows_question_image(path: &str, windows: &str) -> bool {
    !windows.is_empty() && normalize_path(path) == format!(r"{}\system32\pickerhost.exe", normalize_path(windows).trim_end_matches('\\'))
}

#[test]
fn only_windows_own_program_asks_for_windows() {
    assert!(windows_question_image(r"C:\Windows\System32\PickerHost.exe", r"C:\WINDOWS"));
    assert!(windows_question_image(r"D:\Windows\System32\PickerHost.exe", r"D:\Windows\"));
    assert!(!windows_question_image(r"C:\Games\PickerHost.exe", r"C:\Windows"));
    assert!(!windows_question_image(r"C:\Windows\System32\notepad.exe", r"C:\Windows"));
    assert!(!windows_question_image(r"\system32\pickerhost.exe", ""));
}

/// Windows itself asks something in front of a launch. Aster only lets the pad reach it, and never answers.
pub(crate) fn windows_question(hwnd: HWND) -> bool {
    // Asked at every pass of the pad: the program is looked up once for each window.
    static LAST: Mutex<(isize, u32, bool)> = Mutex::new((0, 0, false));
    if hwnd.is_null() || !covering_main() || unsafe { IsWindowVisible(hwnd) } == 0 { return false; }
    let pid = window_process(hwnd);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if (last.0, last.1) != (hwnd as isize, pid) {
        let windows = std::env::var("SystemRoot").unwrap_or_default();
        *last = (hwnd as isize, pid, exe_of(pid).is_some_and(|exe| windows_question_image(&exe, &windows)));
    }
    last.2
}

/// The game itself, picked by the player in the window manager while its launch window was up: which launch, which window.
static PICKED_GAME: Mutex<Option<(u64, isize)>> = Mutex::new(None);

pub(crate) fn game_picked(hwnd: HWND) {
    let serial = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|r| r.cover && !r.revealed).map(|r| r.serial);
    if serial.is_some() { crate::log::info("launch: the player picked the game itself, the launch screen does not come back over it"); }
    *PICKED_GAME.lock().unwrap_or_else(|e| e.into_inner()) = serial.map(|serial| (serial, hwnd as isize));
}

pub(crate) fn picked_in_front() -> bool {
    PICKED_GAME.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|(serial, window)|
        serial == LATEST_LAUNCH.load(Ordering::Acquire) && unsafe { GetForegroundWindow() } as isize == window)
}

/// The window of this launch the watcher last saw in front of an open panel.
static LAUNCH_FRONT: Mutex<Option<(u64, isize)>> = Mutex::new(None);

pub(crate) fn launch_in_front(hwnd: HWND) -> bool {
    !hwnd.is_null() && *LAUNCH_FRONT.lock().unwrap_or_else(|e| e.into_inner())
        == Some((LATEST_LAUNCH.load(Ordering::Acquire), hwnd as isize))
}

/// The game's window that already shows its picture while a panel is over it.
static SHOWN_GAME: Mutex<Option<(u64, isize)>> = Mutex::new(None);

fn shown_in_front() -> bool {
    SHOWN_GAME.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|(serial, window)|
        serial == LATEST_LAUNCH.load(Ordering::Acquire) && unsafe { GetForegroundWindow() } as isize == window)
}

/// Under a panel: the game's window, and whether the launch screen was already fading off it.
fn shown_under_panel(under: Option<(HWND, bool)>, sight: &sight::Sight, hwnd: HWND) -> bool {
    under == Some((hwnd, true)) || sight.shows(hwnd)
}

/// A closing panel leaves the launch screen only while there is still something to wait for.
pub(crate) fn returns_to_launch() -> bool {
    covered().is_some() && !picked_in_front() && !shown_in_front() && keeper::may_come_back()
}

/// Still loading: the player has not seen this launch's game yet.
pub(crate) fn launch_starting(serial: u64) -> bool {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|r| r.serial == serial && !r.revealed)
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

// Opening the Control Center temporarily removes a pre-existing partner's
// foreground attribution. Retain only the exact, still interactive dialog.
fn kept_configuration(found: Option<ConfigurationWindow>, previous: Option<ConfigurationWindow>, presented: bool,
    valid: impl Fn(ConfigurationWindow) -> bool) -> Option<ConfigurationWindow> {
    found.or_else(|| previous.filter(|setup| presented && valid(*setup)))
}

#[test]
fn the_control_center_keeps_a_partner_picker() {
    let picker = ConfigurationWindow { handle: 0x5A0, pid: 4100, birth: 7 };
    let other = ConfigurationWindow { handle: 0x6B0, pid: 4100, birth: 7 };
    assert!(kept_configuration(None, Some(picker), true, |_| true) == Some(picker));
    assert!(kept_configuration(None, Some(picker), false, |_| true).is_none(), "without the Center nothing is kept");
    assert!(kept_configuration(None, Some(picker), true, |_| false).is_none(), "a relaunched or closed picker");
    assert!(kept_configuration(Some(other), Some(picker), true, |_| true) == Some(other));
}

fn live_native_picker(setup: ConfigurationWindow) -> bool {
    let Some(hwnd) = validated_configuration(setup) else { return false };
    if configuration_class(hwnd) != "#32770" { return false; }
    let mut cloaked = 0u32;
    unsafe {
        IsWindowVisible(hwnd) != 0 && IsWindowEnabled(hwnd) != 0
            && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_NOACTIVATE as isize == 0
            && DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, &mut cloaked as *mut _ as *mut c_void, 4) >= 0
            && cloaked == 0
    }
}

// Andrea, 22 Dec: «la scelta della persona… deve scavalcare e prescindere la finestra di avvio». A window picked in
// Window Management while a game starts is shown like a launcher's page, whatever it is; the launch
// screen comes back when that window closes and the game still hasn't opened.
static PLAYER_PAGE: Mutex<Option<(u64, ForegroundOwner, Instant)>> = Mutex::new(None);

/// The window the player picked, while it is theirs: in front, or left only a moment ago. One they walked
/// away from without closing no longer holds the launch.
fn player_page() -> Option<ForegroundOwner> {
    let mut page = PLAYER_PAGE.lock().unwrap_or_else(|e| e.into_inner());
    let (serial, owner, seen) = (*page)?;
    if unsafe { GetForegroundWindow() } as isize == owner.hwnd { *page = Some((serial, owner, Instant::now())); }
    else if seen.elapsed() > Duration::from_secs(4) {
        *page = None;
        crate::log::info("launch: the picked window is no longer in front, the launch screen resumes");
        return None;
    }
    (serial == LATEST_LAUNCH.load(Ordering::Acquire)).then_some(owner)
}

pub(crate) fn player_chose(hwnd: HWND) {
    let serial = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|r| !r.revealed).map(|r| r.serial);
    let page = serial.zip(ForegroundOwner::read(hwnd)).filter(|(_, owner)| owner.pid != std::process::id());
    if page.is_some() { crate::log::info("launch: the player picked a window, shown above the launch screen"); }
    *PLAYER_PAGE.lock().unwrap_or_else(|e| e.into_inner()) = page.map(|(serial, owner)| (serial, owner, Instant::now()));
}

fn chosen_by_player(hwnd: HWND) -> bool {
    player_page().is_some_and(|owner| owner.hwnd == hwnd as isize
        && ForegroundOwner::read(hwnd).is_some_and(|now| now.same_process(owner)))
}

fn chosen_page(target: &Target) -> Option<ConfigurationWindow> {
    configuration_window(target, player_page()?.hwnd as HWND)
}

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

#[derive(Clone)]
pub(crate) struct PendingLicense {
    serial: u64,
    task: u64,
    watch: steam_license::Watch,
}

impl PendingLicense {
    pub(crate) fn current(&mut self) -> bool {
        active(self.serial) == Some(true) && self.watch.current_license() == Some(self.task)
    }

    pub(crate) fn id(&self) -> u64 { self.task }

    /// The launch that met this licence is still waiting for its game.
    pub(crate) fn launching(&self) -> bool { active(self.serial) == Some(true) }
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

fn ea_service_image(name: &str) -> bool {
    matches!(name, "eaanticheat.gameservicelauncher.exe" | "eaanticheat.installer.exe" | "eaanticheat.gameservice.exe")
}

pub fn auxiliary(exe: &str) -> bool {
    let stem = exe.to_ascii_lowercase();
    ea_service_image(&stem) || crate::setup_pad::prerequisite(&stem) ||
    matches!(stem.as_str(), "steam.exe" | "steamwebhelper.exe" | "epicgameslauncher.exe" |
        "galaxyclient.exe" | "eadesktop.exe" | "ealauncher.exe" | "upc.exe" | "uplay.exe" |
        "ealaunchhelper.exe" | "eaconnect_microsoft.exe" | "easteamlauncher.exe" | "easteamauthhelper.exe" |
        "eacefsubprocess.exe" | "eaegslauncher.exe" | "eaegsproxy.exe" | "link2ea.exe" | "eabackgroundservice.exe" |
        "uplaywebcore.exe" | "uplayservice.exe" | "ubisoftgamelauncher.exe" | "ubisoftgamelauncher64.exe" |
        "battle.net launcher.exe" | "battle.net helper.exe" | "riotclientservices.exe" | "riotclientux.exe" |
        "ubisoftconnect.exe" | "battle.net.exe" | "pickerhost.exe" | "credentialuibroker.exe" |
        "mcclauncher.exe" | "playgtav.exe" | "socialclubhelper.exe" |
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

/// The package family of a packaged process (a Store app, Settings), None for an ordinary program.
pub(crate) fn package_family(pid: u32) -> Option<String> {
    Process::open(pid)?.package_id(GetPackageFamilyName)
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
    game_exit(pid, birth).is_some()
}

// The handle we waited on still identifies this launch even if Windows has
// already reused the PID. An unavailable exit code is not a successful exit.
pub(crate) struct GameExit {
    pub(crate) code: Option<u32>,
}

pub(crate) fn game_exit(pid: u32, birth: u64) -> Option<GameExit> {
    use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject}};
    let process = Process::waitable(pid)?;
    if process.created() != Some(birth) || unsafe { WaitForSingleObject(process.0, INFINITE) } != WAIT_OBJECT_0 {
        return None;
    }
    let mut code = 0;
    let known = unsafe { GetExitCodeProcess(process.0, &mut code) } != 0;
    Some(GameExit { code: known.then_some(code) })
}

struct Target {
    linked: clients::Linked,
    partner: Option<ConfigurationWindow>,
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
    /// The executable of a local game (not an emulator, not an app), as Aster starts it.
    local_exe: Option<String>,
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
    exe_of(pid).is_some_and(|path| {
        let name = file_name(&path).to_ascii_lowercase();
        let class = configuration_class(hwnd);
        loading_window(&name, &class) && client_can_be_covered(hwnd, &name, &class)
    })
}

// A custom modal may have no child controls or title. Neither the popup
// nor its disabled owner is a passive splash, even after the game appears.
fn blocking_client_window(hwnd: HWND) -> bool {
    unsafe {
        let owner = GetWindow(hwnd, GW_OWNER);
        blocking_client_page(&configuration_class(hwnd), IsWindowEnabled(hwnd) != 0,
            !owner.is_null() && IsWindowEnabled(owner) == 0)
    }
}

fn blocking_client_page(class: &str, enabled: bool, disabled_owner: bool) -> bool {
    !enabled || disabled_owner || class == "#32770"
}

fn ubisoft_ui(name: &str) -> bool {
    matches!(name, "upc.exe" | "uplay.exe" | "ubisoftconnect.exe" | "uplaywebcore.exe")
}

/// Ubisoft Connect draws its sign-in, its questions and its loading in the same window, with the same caption
/// («Ubisoft Connect»). A page that is only loading goes by itself; one still there after this long wants
/// the player (Assassin's Creed Unity, 22 Dec: the sign-in stayed under the launch screen until it gave up).
/// Andrea, 22 Dec, later: five seconds let the pages that only send saves and achievements come out over the
/// launch screen (Unity and Rogue from Steam). The page is shown at once when a field to write in has the
/// focus (the sign-in), and a dialog or a named question never waited here; anything else that Connect draws
/// in its own page gets this long before it is taken for a question.
/// Andrea, 24 Dec: the page that asked for the password stayed under for as long (Revelations); Connect tells
/// Windows nothing of its fields. In his logs every page that only loads or sends saves was gone in eight
/// seconds at most, and every one that wanted him lasted thirty-eight or more: ten seconds, and at once when
/// a writing cursor shows in the page (window_log).
/// Andrea, 27 Dec (The Lost Crown): «quelle che sono comparse davanti alla finestra d'avvio durante l'avvio del
/// gioco non sono schermate di accesso». Connect started cold and loaded for 21 seconds. Its own log tells the
/// two apart: while Connect works it writes a line every few seconds, while it waits for the player it writes
/// nothing. After the ten seconds the page comes out only once that log has gone quiet.
const UBISOFT_PATIENCE: Duration = Duration::from_secs(10);
/// How long Connect's log is quiet before its page is taken for a question. On Andrea's PC its loading was never
/// quiet for more than five seconds, and its questions for nineteen at least.
const UBISOFT_QUIET: Duration = Duration::from_secs(6);
/// The same while it reads the account's games, just signed in, or once it has started the game and brings the
/// saves over: eleven and fifteen seconds without a line, and nothing wanted the player.
const UBISOFT_QUIET_AT_WORK: Duration = Duration::from_secs(20);
/// The same once Connect has written that it will ask for something. Andrea, 28 Dec (Revelations): the password was
/// wanted from the first second and its page came out after seventeen. Every start that reported this code and did not
/// go on within the same second waited for the player (six of them, 23-28 December).
const UBISOFT_QUIET_ASKING: Duration = Duration::from_secs(3);
/// Whatever the log says, the player is never kept from Connect's page for longer than this.
const UBISOFT_LONGEST: Duration = Duration::from_secs(40);

#[derive(Clone, Copy, Debug, PartialEq)]
enum ConnectStep {
    /// Starting, or checking what the game needs: a sign-in, a password or an agreement comes here.
    Checking,
    /// Signed in, reading the account's games.
    SignedIn,
    /// Every check is passed and Connect has started the game.
    Starting,
}

/// The step Connect is at after these lines of its log, and whether one of them says it did something.
fn connect_step(mut step: ConnectStep, lines: &str) -> (ConnectStep, bool) {
    let mut worked = false;
    for line in lines.lines() {
        // The friends' connection tries again by itself, whatever the page shows.
        if line.trim().is_empty() || line.contains("WSConnection.cpp") { continue; }
        worked = true;
        if line.contains("PlayGame.cpp") {
            if ["Launch Game", "game can be launched", "Waiting for game"].iter().any(|text| line.contains(text)) {
                step = ConnectStep::Starting;
            } else if line.contains("Game process ended") { step = ConnectStep::Checking; }
        } else if line.contains("-- Starting Ubisoft") {
            step = ConnectStep::Checking;
        } else if step != ConnectStep::Starting {
            step = if line.contains("AccountStartup") { ConnectStep::SignedIn } else { ConnectStep::Checking };
        }
    }
    (step, worked)
}

/// Whether Connect has written that this start wants the player. It is over once the game goes on or the page closes.
fn connect_asks(mut asks: bool, lines: &str) -> bool {
    for line in lines.lines() {
        if line.trim() == "code: 109" { asks = true; }
        else if ["PlayGame.cpp", "-- Starting Ubisoft", "Starting game session", "Close for browser"].iter().any(|text| line.contains(text)) { asks = false; }
    }
    asks
}

/// Whether Connect's page stays under the launch screen: how long it has been there and, when Connect's log can
/// be read, how long that has been quiet, at which step, and whether it has said that it asks for something.
fn connect_page_waits(there: Duration, log: Option<(Duration, ConnectStep, bool)>) -> bool {
    if let Some((quiet, ConnectStep::Checking, true)) = log { return there.min(quiet) < UBISOFT_QUIET_ASKING && there < UBISOFT_LONGEST; }
    let log = log.map(|(quiet, step, _)| (quiet, step));
    if there < UBISOFT_PATIENCE { return true; }
    let Some((quiet, step)) = log else { return false };
    there < UBISOFT_LONGEST
        && quiet < if step == ConnectStep::Checking { UBISOFT_QUIET } else { UBISOFT_QUIET_AT_WORK }
}

/// Ubisoft Connect's own log, beside its program. Only the step it is at is taken from it: nothing it says is
/// kept or written anywhere.
struct ConnectLog { path: std::path::PathBuf, read: u64, looked: Instant, worked: Instant, step: ConnectStep, asks: bool }

impl ConnectLog {
    fn open(pid: u32, now: Instant) -> Option<Self> {
        let path = std::path::Path::new(&exe_of(pid)?).parent()?.join("logs").join("launcher_log.txt");
        // The last lines before now: the game may have been started just before the page showed.
        let read = std::fs::metadata(&path).ok()?.len().saturating_sub(16 * 1024);
        let mut log = Self { path, read, looked: now, worked: now, step: ConnectStep::Checking, asks: false };
        log.read_on(now);
        Some(log)
    }

    fn look(&mut self, now: Instant) {
        if now.saturating_duration_since(self.looked) < CLIENT_POLL { return; }
        self.looked = now;
        self.read_on(now);
    }

    fn read_on(&mut self, now: Instant) {
        use std::io::{Read, Seek, SeekFrom};
        let Ok(mut file) = std::fs::File::open(&self.path) else { return };
        let Ok(length) = file.metadata().map(|data| data.len()) else { return };
        // Connect started its log again.
        if length < self.read { self.read = 0; }
        if length == self.read || file.seek(SeekFrom::Start(self.read)).is_err() { return; }
        let mut bytes = Vec::new();
        if file.take(256 * 1024).read_to_end(&mut bytes).is_err() { return; }
        // A line still being written is read whole the next time.
        let whole = bytes.iter().rposition(|byte| *byte == b'\n').map_or(0, |at| at + 1);
        self.read += whole as u64;
        let lines = String::from_utf8_lossy(&bytes[..whole]);
        let (step, worked) = connect_step(self.step, &lines);
        self.step = step;
        self.asks = connect_asks(self.asks, &lines);
        if worked { self.worked = now; }
    }
}

#[test]
fn connects_page_comes_out_when_its_log_goes_quiet() {
    use ConnectStep::*;
    // Seconds since the page showed, and the lines Connect wrote then (its log of 22-27 December).
    fn shown_at(log: &[(u64, &str)], until: u64) -> Option<u64> {
        let (mut step, mut last, mut asks) = (Checking, 0, false);
        (0..until).find(|now| {
            for (_, line) in log.iter().filter(|(at, _)| at == now) {
                let (next, worked) = connect_step(step, line);
                step = next;
                asks = connect_asks(asks, line);
                if worked { last = *now; }
            }
            !connect_page_waits(Duration::from_secs(*now), Some((Duration::from_secs(*now - last), step, asks)))
        })
    }
    const SIGNED: &str = "INFO AccountStartupLogin.cpp (321) User: x";
    const GAMES: &str = "ERROR ProductConfigParser.cpp (559) No online executables were found for product #541.";
    const PIPE: &str = "INFO UplayServicePipeHandler.cpp (223) Accepted connection.";
    // The Lost Crown, cold start: nothing for the player, the page went away after 21 seconds.
    assert_eq!(shown_at(&[(0, "INFO StartView.cpp (1163)"), (4, "INFO AccountStartupUser.cpp (238) User: x"), (7, GAMES), (9, PIPE),
        (11, "INFO PlayGame.cpp (1618) Launch Game"), (14, PIPE), (16, PIPE), (19, "INFO CloudSaveSyncGameStart.cpp (309) Migrate")], 22), None);
    // A slow PC: eleven seconds to read the account's games, then the game starts.
    assert_eq!(shown_at(&[(1, SIGNED), (12, GAMES), (15, "INFO PlayGame.cpp (1606) Gamestarter must be initialized before game can be launched."),
        (18, PIPE)], 25), None);
    // Revelations: Connect asked for the password and wrote nothing until it was typed.
    assert_eq!(shown_at(&[(2, SIGNED), (6, GAMES), (7, "ERROR SysTrayView.cpp (131) Failed to set tray icon")], 60), Some(13));
    // The same with the code Connect writes at once (28 December): as soon as the account's games are read.
    const ASKS: &str = "ERROR GameStartConnectionHandler.cpp (718) StartReqError\ncode: 109\n";
    assert_eq!(shown_at(&[(0, ASKS), (2, SIGNED), (11, GAMES)], 60), Some(14));
    assert_eq!(shown_at(&[(0, ASKS)], 60), Some(3));
    // The password was given a moment ago: the game goes on by itself, and a code left by an earlier start is forgotten.
    assert_eq!(shown_at(&[(0, ASKS), (0, "INFO PlayGame.cpp (1606) Gamestarter must be initialized before game can be launched.")], 15), None);
    assert!(!connect_asks(true, "INFO CefClientHandler.cpp (215) Close for browser with id: 4"));
    // Connect already open: its question comes with no line at all.
    assert_eq!(shown_at(&[(0, "INFO StartView.cpp (1163)")], 60), Some(10));
    // Started and then silent, a save conflict: later, but never left behind.
    assert_eq!(shown_at(&[(1, "INFO PlayGame.cpp (1618) Launch Game")], 60), Some(21));
    // A log that never stops does not hold the page for good, and without a log ten seconds decide as before.
    let busy: Vec<_> = (0..60).map(|at| (at, PIPE)).collect();
    assert_eq!(shown_at(&busy, 60), Some(UBISOFT_LONGEST.as_secs()));
    assert!(connect_page_waits(Duration::from_secs(9), None) && !connect_page_waits(UBISOFT_PATIENCE, None));
    // The friends' connection is not work, and a finished game leaves nothing for the next launch.
    assert_eq!(connect_step(Checking, "ERROR WSConnection.cpp (537) Received Http status code 401\n\n"), (Checking, false));
    assert_eq!(connect_step(Starting, "INFO PlayGame.cpp (2155) Game process ended."), (Checking, true));
    assert_eq!(connect_step(Starting, PIPE), (Starting, true));
}
/// The last answer about a text field in Connect's page: window, when, answer.
static UBISOFT_FIELD: Mutex<Option<(isize, Instant, bool)>> = Mutex::new(None);

fn ubisoft_text_field(hwnd: HWND) -> bool {
    let now = Instant::now();
    let mut last = UBISOFT_FIELD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((window, at, found)) = *last {
        if window == hwnd as isize && now.saturating_duration_since(at) < Duration::from_millis(700) { return found; }
    }
    let found = crate::window_log::writing_cursor_shown(hwnd as isize)
        || crate::external_keyboard::text_field_focused(hwnd as isize).unwrap_or(false);
    if found && !last.is_some_and(|(window, _, before)| window == hwnd as isize && before) {
        crate::log::info("launch: Ubisoft Connect asks for text or a password, its page is shown");
    }
    *last = Some((hwnd as isize, now, found));
    found
}
/// Connect keeps the same window between two launches and can have two.
struct ConnectPage { window: isize, pid: u32, since: Instant, looked: Instant, shown: bool, log: Option<ConnectLog> }
static UBISOFT_SEEN: Mutex<Vec<ConnectPage>> = Mutex::new(Vec::new());

/// A page of Connect is under the launch screen because Connect is at work: that is the launch going on, and the
/// minute an empty launch gets does not run meanwhile. It ends with the page, or when the page is shown.
fn connect_page_held() -> bool {
    UBISOFT_SEEN.lock().unwrap_or_else(|e| e.into_inner()).iter()
        .any(|page| !page.shown && page.looked.elapsed() < Duration::from_secs(2))
}

/// The windows on the screen now, whoever they belong to.
pub(crate) fn windows_on_screen() -> std::collections::HashSet<isize> {
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        if IsWindowVisible(hwnd) != 0 { (*(param as *mut std::collections::HashSet<isize>)).insert(hwnd as isize); }
        1
    }
    let mut open: std::collections::HashSet<isize> = std::collections::HashSet::new();
    unsafe { EnumWindows(Some(visit), &mut open as *mut std::collections::HashSet<isize> as LPARAM); }
    open
}

/// Andrea, 27 Dec (The Lost Crown again): «non è stato pulito». Connect's page stayed under the launch screen, as it
/// should; when it closed by itself Windows gave the front to the next window under it, a program left open behind
/// Aster, and the launch screen gave way as if the player had gone there: that program was on the screen for three
/// seconds, until the game opened. Windows passes over the launch screen, which can't be activated while it covers.
/// Nobody chose that window: the launch screen stays and the front comes back to Aster.
#[derive(Default)]
struct ConnectFront { page: isize, open: std::collections::HashSet<isize>, asked: Option<Instant>, tries: u32 }

/// How many times Aster asks for the front back; refused, the launch screen gives way as before.
const CONNECT_RETURNS: u32 = 3;

/// The window in front was not picked by the player: Connect's page has gone, this one was there before it (a new one
/// may be a question or the browser), and nobody has just used the keyboard or the mouse.
fn nobody_chose(page_gone: bool, already_there: bool, just_used: bool) -> bool { page_gone && already_there && !just_used }

#[test]
fn only_a_window_left_in_front_by_connect_keeps_the_launch_screen_up() {
    assert!(nobody_chose(true, true, false));
    assert!(!nobody_chose(false, true, false), "Connect's page is still there: something else took the front");
    assert!(!nobody_chose(true, false, false), "a window opened meanwhile, it may ask something");
    assert!(!nobody_chose(true, true, true), "Alt+Tab or a click");
}

impl ConnectFront {
    /// The launch screen covers what is in front: remembered when that is Connect's page.
    fn covered(&mut self, main: HWND, front: HWND) {
        if self.page != 0 && self.page == front as isize { self.asked = None; self.tries = 0; return; }
        let connect = front != main && exe_of(window_process(front))
            .is_some_and(|exe| ubisoft_ui(&file_name(&exe).to_ascii_lowercase()));
        if connect { *self = Self { page: front as isize, open: windows_on_screen(), asked: None, tries: 0 }; }
        else if self.page != 0 { *self = Self::default(); }
    }

    /// Whether the launch screen stays over a window it does not know, and asks for the front back.
    fn stays(&mut self, id: &str, main: HWND, front: HWND, now: Instant) -> bool {
        if self.page == 0 { return false; }
        let page = self.page as HWND;
        let gone = unsafe { IsWindowVisible(page) == 0 || IsIconic(page) != 0 };
        let there = self.open.contains(&(front as isize)) || unsafe { IsWindowVisible(front) } == 0;
        let used = player_switched(unsafe { GetTickCount() }, crate::guide::input_without_pad(), Duration::MAX);
        if !nobody_chose(gone, there, used) || !crate::app_controller::input_desktop_matches() { return false; }
        // A new window not shown yet is the game or a question about to open: with the front taken from it, it would open
        // behind the launch screen. It gets two seconds to show itself first.
        if self.asked.is_none() && !front.is_null() && !self.open.contains(&(front as isize)) { self.asked = Some(now + Duration::from_millis(1500)); }
        if self.asked.is_some_and(|at| now.saturating_duration_since(at) < CLIENT_POLL) || crate::guide::presented() { return true; }
        if self.tries >= CONNECT_RETURNS { return false; }
        self.tries += 1;
        self.asked = Some(now);
        let program = exe_of(window_process(front)).map_or_else(|| "another window".to_owned(), |exe| file_name(&exe).to_owned());
        let accepted = crate::launcher::focus_window_firmly(main);
        crate::log::info(&format!("launch {id}: Ubisoft Connect's page closed and Windows put {program} in front; \
            the launch screen stays, front asked back try={} accepted={accepted}", self.tries));
        true
    }
}

fn web_browser(name: &str) -> bool {
    matches!(name, "chrome.exe" | "msedge.exe" | "firefox.exe" | "opera.exe" | "brave.exe" | "vivaldi.exe" | "zen.exe" | "librewolf.exe" | "arc.exe")
}

/// Whether this window lies over the other one.
fn above(window: HWND, other: HWND) -> bool {
    let next = |of: &HWND| Some(unsafe { GetWindow(*of, GW_HWNDPREV) }).filter(|next| !next.is_null());
    std::iter::successors(next(&other), next).take(2000).any(|next| next == window)
}

/// Andrea, 28 Dec (LEGO Batman): «sono dovuto io andare a riprendermi la finestra del gioco». A window of the game that is
/// not the game yet, its splash or its starter, can hold the front, and Aster looked for the game only with its own page
/// in front. The launch screen stays over that window; once it goes, or stays with the game ready behind, the game is
/// asked to the front. What the player opened or picked is never touched.
#[derive(Default)]
struct OwnFront {
    window: isize, pid: u32, since: Option<Instant>, open: std::collections::HashSet<isize>, over: Option<(isize, Instant)>,
    gone: Option<Instant>, ready: Option<(isize, Instant)>, looked: Option<Instant>, asked: Option<Instant>, tries: u32,
    known: bool,
}

/// How long a ready game waits behind a window of its own. A splash of the same program is there because the game is still
/// loading (forty-eight seconds and more in Andrea's log): brought forward earlier the game would only show black.
/// A starter is another program and has nothing left to load. Three minutes are only for a splash that never closes.
fn game_waits_behind(same_process: bool, ready_for: Duration) -> bool {
    ready_for >= Duration::from_secs(if same_process { 180 } else { 10 })
}

#[test]
fn a_ready_game_waits_for_its_own_splash_longer_than_for_a_starter() {
    let s = Duration::from_secs;
    assert!(!game_waits_behind(true, s(120)), "still loading under its splash");
    assert!(game_waits_behind(true, s(180)));
    assert!(!game_waits_behind(false, s(9)));
    assert!(game_waits_behind(false, s(10)));
}

/// A window of the game's own files, with nothing to answer in it. The stores' programs have rules of their own.
fn own_window(target: &Target, hwnd: HWND) -> bool {
    if target.emulator || hwnd.is_null() || interactive_window(hwnd) || blocking_client_window(hwnd) { return false; }
    let pid = window_process(hwnd);
    let Some(exe) = exe_of(pid) else { return false };
    let name = file_name(&exe).to_ascii_lowercase();
    if client_pages::crash_page(&name) { return false; }
    // A splash or a bootstrapper of the game's own counts; those of the stores do not.
    let store = partner_ui(&name) || loading_window(&name, &configuration_class(hwnd)) && !["splash", "bootstrap"].iter().any(|part| name.contains(part));
    let gaming_services = target.aumid.is_some() && matches!(name.as_str(), "gamelaunchhelper.exe" | "gamingservicesui.exe")
        && normalize_path(&exe).contains(r"\windowsapps\microsoft.gamingservices_");
    !store && (gaming_services || target.dir.as_deref().is_some_and(|dir| normalize_path(&exe).starts_with(dir)) || target.identity(pid, &exe).is_some())
}

/// What candidate() looks at besides the program: why a window of the game is not taken for the game yet.
fn window_facts(hwnd: HWND) -> String {
    unsafe {
        format!("style={:#x} ex={:#x} owned={} hung={}", GetWindowLongPtrW(hwnd, GWL_STYLE) as u32, GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
            !GetWindow(hwnd, GW_OWNER).is_null(), IsHungAppWindow(hwnd) != 0)
    }
}

impl OwnFront {
    /// It is on the screen now: the launch is going on, however long the game takes.
    fn showing(&self, now: Instant) -> bool {
        self.window != 0 && self.gone.is_none() && unsafe { IsWindowVisible(self.window as HWND) } != 0
            && self.since.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(600))
    }

    /// It is still over the game, which has just taken the front: a moment more under the launch screen. One left open
    /// behind the game, as a launcher often is, is nothing to wait for.
    fn still_over(&self, game: HWND, now: Instant) -> bool {
        self.over.is_some_and(|(window, since)| now.saturating_duration_since(since) < Duration::from_secs(10)
            && unsafe { IsWindowVisible(window as HWND) != 0 && IsIconic(window as HWND) == 0 } && above(window as HWND, game))
    }

    /// The launch screen covers what is in front: remembered when that is a window of the game that is not the game.
    fn covered(&mut self, id: &str, target: &Target, main: HWND, front: HWND, game_in_front: bool, now: Instant) {
        if self.window != 0 && self.window == front as isize {
            // Hidden for a moment and shown again: it starts over.
            if self.gone.take().is_some() { (self.asked, self.tries) = (None, 0); }
            if game_in_front && !self.known {
                self.known = true;
                crate::log::info(&format!("launch {id}: that window is the game, {} ms later", self.since.map_or(0, |since| now.saturating_duration_since(since).as_millis())));
            }
            return;
        }
        if front == main || game_in_front || !own_window(target, front) {
            if let Some(since) = self.since {
                crate::log::info(&format!("launch {id}: the game's own window left the front after {} ms, game_in_front={game_in_front} known={} {}",
                    now.saturating_duration_since(since).as_millis(), self.known, window_facts(self.window as HWND)));
                *self = Self { over: game_in_front.then_some((self.window, now)), ..Self::default() };
            }
            return;
        }
        let size = window_bounds(front).map_or((0, 0), |r| (r.right - r.left, r.bottom - r.top));
        crate::log::info(&format!("launch {id}: a window of the game's own is in front, under the launch screen (class={} {}x{} {})",
            configuration_class(front), size.0, size.1, window_facts(front)));
        *self = Self { window: front as isize, pid: window_process(front), since: Some(now), open: windows_on_screen(), ..Self::default() };
    }

    /// That window has gone and nobody chose what Windows put in front: the launch screen stays. The game is given two
    /// seconds to come by itself (it does, a second and a half after its splash), then it is asked for.
    fn stays(&mut self, id: &str, target: &Target, main: HWND, front: HWND, now: Instant) -> bool {
        if self.window == 0 { return false; }
        let own = self.window as HWND;
        let gone = unsafe { IsWindowVisible(own) == 0 || IsIconic(own) != 0 };
        // Minimized with the front still its own: that one is asked back, nothing takes its place (struct Minimized).
        if front == own && unsafe { IsIconic(own) } != 0 { return false; }
        let there = front.is_null() || self.open.contains(&(front as isize)) || unsafe { IsWindowVisible(front) } == 0;
        let used = player_switched(unsafe { GetTickCount() }, crate::guide::input_without_pad(), Duration::MAX);
        if !nobody_chose(gone, there, used) || !crate::app_controller::input_desktop_matches() { return false; }
        // A page the game opened in a browser that was already there.
        if !front.is_null() && exe_of(window_process(front)).is_some_and(|exe| web_browser(&file_name(&exe).to_ascii_lowercase())) { return false; }
        if self.gone.is_none() {
            self.gone = Some(now);
            self.tries = 0;
            self.asked = Some(now + Duration::from_millis(1500));
            crate::log::info(&format!("launch {id}: the game's own window closed, nobody chose the next one; the launch screen stays"));
        }
        if self.asked.is_some_and(|at| now.saturating_duration_since(at) < CLIENT_POLL) || crate::guide::presented() { return true; }
        if self.tries >= CONNECT_RETURNS { return false; }
        self.tries += 1;
        self.asked = Some(now);
        let monitor = unsafe { MonitorFromWindow(main, MONITOR_DEFAULTTONULL) };
        let game = visible_game(target, monitor, None).filter(|surface| surface.identified);
        // Without a window of the game yet, Aster's page takes the front and hands it over as in any launch.
        let accepted = crate::launcher::focus_window_firmly(game.map_or(main, |surface| surface.hwnd));
        crate::log::info(&format!("launch {id}: front asked back after the game's own window, game_ready={} try={} accepted={accepted}",
            game.is_some(), self.tries));
        true
    }

    /// That window stays in front with the game ready, as large as the screen, behind it.
    fn behind(&mut self, id: &str, target: &Target, main: HWND, front: HWND, serial: u64, now: Instant, sight: Option<&mut sight::Sight>) {
        if self.window == 0 || self.window != front as isize || self.tries >= CONNECT_RETURNS
            || self.looked.is_some_and(|at| now.saturating_duration_since(at) < CLIENT_POLL) { return; }
        self.looked = Some(now);
        let monitor = unsafe { MonitorFromWindow(main, MONITOR_DEFAULTTONULL) };
        let Some(game) = visible_game(target, monitor, None)
            .filter(|surface| surface.identified && surface.monitor == monitor && surface.hwnd != front
                // One behind a starter becomes as large as the screen once it is in front.
                && (surface.fullscreen || surface.game != self.pid))
            else { self.ready = None; return };
        let same_process = game.game == self.pid;
        let since = match self.ready {
            Some((window, at)) if window == game.hwnd as isize => at,
            _ => {
                self.ready = Some((game.hwnd as isize, now));
                crate::log::info(&format!("launch {id}: the game's window is ready behind its own, same_process={same_process}"));
                now
            }
        };
        let waited = now.saturating_duration_since(since);
        // With its picture there, no clock is needed.
        let shows = sight.is_some_and(|sight| { sight.follow(game.hwnd); sight.shows(game.hwnd) });
        // The pad counts here: the starter may be a menu the player is reading.
        if !(shows || game_waits_behind(same_process, waited))
            || player_switched(unsafe { GetTickCount() }, launch_input_tick(), Duration::MAX)
            || unsafe { IsHungAppWindow(front) } != 0 || crate::guide::presented() || !may_focus_automatically(serial, false)
            || !crate::app_controller::input_desktop_matches() || unsafe { GetForegroundWindow() } != front { return; }
        self.tries += 1;
        let accepted = crate::launcher::focus_window_firmly(game.hwnd);
        crate::log::info(&format!("launch {id}: the game waited {} s behind its own window, picture={shows}, asked to the front try={} accepted={accepted}",
            waited.as_secs(), self.tries));
    }
}

/// Connect's home, or a game's page in it: its main window, large, with nothing in its caption that asks. One left
/// open came out over the launch screen at once; it is told apart from a question like the loading page is.
fn connect_home(hwnd: HWND) -> bool {
    let Some(frame) = window_bounds(hwnd).filter(|_| partner_library(hwnd)) else { return false };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
    if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 { return false; }
    let screen = info.rcMonitor;
    (frame.right - frame.left) * 2 >= screen.right - screen.left && (frame.bottom - frame.top) * 2 >= screen.bottom - screen.top
}

fn ubisoft_still_loading(hwnd: HWND, pid: u32) -> bool {
    let size = window_bounds(hwnd).map_or((0, 0), |r| (r.right - r.left, r.bottom - r.top));
    if size.0 < 480 || size.1 < 300 { return true; }
    let now = Instant::now();
    let mut seen = UBISOFT_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    seen.retain(|page| now.saturating_duration_since(page.looked) < Duration::from_secs(120));
    let known = seen.iter().position(|page| page.window == hwnd as isize && page.pid == pid);
    // Not looked at for a while: another launch, its loading page starts over.
    if known.is_none_or(|at| now.saturating_duration_since(seen[at].looked) > Duration::from_secs(2)) {
        if let Some(at) = known { seen.swap_remove(at); }
        seen.push(ConnectPage { window: hwnd as isize, pid, since: now, looked: now, shown: false, log: ConnectLog::open(pid, now) });
        crate::log::info(&format!("launch: Ubisoft Connect's page {}x{} is held under the launch screen while it works", size.0, size.1));
        return true;
    }
    let Some(at) = known else { return true };
    let page = &mut seen[at];
    page.looked = now;
    // Once shown it stays shown: moving the focus to a button must not hide the page again.
    if page.shown { return false; }
    if ubisoft_text_field(hwnd) { page.shown = true; return false; }
    if let Some(log) = page.log.as_mut() { log.look(now); }
    let there = now.saturating_duration_since(page.since);
    let log = page.log.as_ref().map(|log| (now.saturating_duration_since(log.worked), log.step, log.asks));
    if connect_page_waits(there, log) { return true; }
    page.shown = true;
    crate::log::info(&format!("launch: Ubisoft Connect's page is shown after {} s, its log {}", there.as_secs(),
        log.map_or("could not be read".to_owned(), |(quiet, step, asks)| format!("quiet for {} s at {step:?}, asks={asks}", quiet.as_secs()))));
    false
}

fn partner_ui(name: &str) -> bool {
    matches!(name, "eadesktop.exe" | "ealauncher.exe" | "upc.exe" | "uplay.exe" | "ubisoftconnect.exe" | "uplaywebcore.exe")
}

fn partner_toolkit(class: &str) -> bool {
    class.starts_with("Chrome_WidgetWin_") || (class.starts_with("Qt") && class.contains("QWindow"))
}

/// «Conflict» in the languages the clients speak, as the stem of the word in lower case.
const CONFLICT: &[&str] = &["conflict", "conflitto", "conflit", "konflikt", "conflicto", "conflito", "konflik", "konflikti",
    "конфликт", "конфлікт", "çakış", "ütközés", "διένεξη", "σύγκρουση", "xung đột", "競合", "衝突", "冲突", "충돌", "تعارض", "ขัดแย้ง"];

/// A caption that only says the client is synchronizing or loading, in any language it speaks: such a caption
/// ends with an ellipsis and holds one of these words. A conflict, a failure or a request has neither.
/// What is not recognised here is still shown to the player after a while, never hidden for good.
pub(crate) fn waiting_caption(title: &str) -> bool {
    let title = title.trim().to_lowercase();
    if !(title.ends_with("...") || title.ends_with('…')) || title.contains('?') || CONFLICT.iter().any(|word| title.contains(word)) {
        return false;
    }
    // Whole words only: «Downloading…», «Téléchargement…» and «Herunterladen…» are not a loading page.
    ["synchroni", "sincroni", "synkroni", "synkronoi", "szinkroni", "senkroni", "синхрон", "συγχρονισ", "đồng bộ", "menyinkron",
        "loading", "caricamento", "chargement", "wird geladen", "lädt", "cargando", "carregando", "a carregar", "загрузка", "завантаження",
        "зареждане", "wczytywanie", "ładowanie", "načítání", "yükleniyor", "betöltés", "se încarcă", "laden", "laddar", "laster",
        "indlæser", "ladataan", "φόρτωση", "đang tải", "memuat"]
        .iter().any(|word| title.match_indices(word).any(|(at, _)| !title[..at].chars().next_back().is_some_and(char::is_alphanumeric)))
        // These scripts write words without spaces around them.
        || ["同期", "同步", "동기화", "مزامنة", "ซิงค์", "読み込み", "加载", "載入", "불러오는", "جار التحميل", "กำลังโหลด"]
            .iter().any(|word| title.contains(word))
}

#[test]
fn a_waiting_caption_is_known_in_any_language_and_a_question_never_is() {
    for title in ["Synchronisation des sauvegardes...", "Speicherstände werden synchronisiert…", "Sincronizando partidas guardadas...",
        "Synchronizowanie zapisów w chmurze...", "クラウドセーブを同期しています...", "正在同步云存档…", "Загрузка…", "Yükleniyor..."] {
        assert!(waiting_caption(title), "{title}");
    }
    for title in ["", "...", "Synchronization required", "Ubisoft Connect - Save sync error", "Synchronisierungskonflikt...",
        "Конфликт синхронизации…", "同步冲突...", "Synchronize now?...", "Zaloguj się...", "Mirror's Edge Catalyst",
        "Downloading update...", "Téléchargement…", "Herunterladen…", "ダウンロード中..."] {
        assert!(!waiting_caption(title), "{title}");
    }
}

fn partner_progress(title: &str) -> bool {
    let status = ["ea app - ", "ea - ", "ubisoft connect - ", "ubisoft connect pc - ", "uplay - "]
        .iter().find_map(|prefix| title.strip_prefix(*prefix)).unwrap_or(title);
    matches!(status.trim_end_matches(['.', '…']).trim_end(),
        "loading" | "loading game" | "launching" | "launching game" | "preparing game" | "preparing your game" | "starting game"
        | "synchronizing" | "synchronizing cloud saves" | "synchronizing your saved games with the cloud"
        | "synchronizing your save games with the cloud" | "synchronizing achievements with the cloud"
        | "caricamento" | "caricamento in corso" | "avvio in corso" | "avvio del gioco" | "preparazione del gioco"
        | "sincronizzazione" | "sincronizzazione in corso" | "sincronizzazione dei salvataggi con il cloud"
        | "sincronizzazione dei salvataggi in corso") || waiting_caption(status)
}

/// Andrea, 21 Dec: the EA app sometimes put its cloud-save sync window in front of the finestra d'avvio
/// before the game, although nothing in it needed him. A window of the EA app other than its main library,
/// with no caption of its own (or a progress caption), no sign-in or choice and nothing modal, stays under the
/// launch screen. If it is still the page in front after this long, it may be waiting for an answer (a save
/// conflict draws itself the same way), and it goes above the launch screen for the pad like any other prompt.
const EA_SYNC_PATIENCE: Duration = Duration::from_secs(12);

/// Each EA window kept under the launch screen: handle, process, when it was first seen, whether it was released.
static EA_SYNC_SEEN: Mutex<Vec<(isize, u32, Instant, bool)>> = Mutex::new(Vec::new());

// The 21 Dec rule only knew the captions "", "EA" and a few progress lines, and took every unowned
// OwnDC window of the EA app for its library: the log of the next test never says the sync window was kept,
// so the real one had another caption or that class. Now any caption that is not a sign-in, an account link
// or a choice (a conflict, terms, an update) is passive, and only a large unowned window is the library.
fn ea_sync_caption(title: &str) -> bool {
    let title = title.trim().to_lowercase();
    !partner_choice(&title) && !sign_in_title(&title) && !partner_account_title(&title)
        && !CONFLICT.iter().any(|word| title.contains(word))
}

/// The EA app's library: an unowned Qt OwnDC window that fills at least half of its monitor both ways.
/// Its sync and progress pages are small windows of the same toolkit.
fn ea_library_window(unowned: bool, class: &str, size: (i32, i32), monitor: (i32, i32)) -> bool {
    unowned && class.strip_prefix("Qt").and_then(|rest| rest.strip_suffix("QWindowOwnDCIcon"))
        .is_some_and(|version| !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit()))
        && size.0 * 2 >= monitor.0 && size.1 * 2 >= monitor.1
}

/// Whether a window of the EA app looks like its passive sync page: not the main window, not owned by a
/// disabled window, no modal of its own, no sign-in or choice caption.
fn ea_sync_shape(name: &str, class: &str, title: &str, main_window: bool, blocking: bool, interactive: bool) -> bool {
    matches!(name, "eadesktop.exe" | "ealauncher.exe") && partner_toolkit(class) && !main_window && !blocking
        && !interactive && ea_sync_caption(title)
}

fn ea_sync_still_quiet(first_seen: Instant, now: Instant) -> bool {
    now.saturating_duration_since(first_seen) < EA_SYNC_PATIENCE
}

/// Whether a remembered EA window is still the same one: it exists and belongs to the same process.
/// A handle Windows gave to another program's window meanwhile is a new window.
fn ea_sync_entry_kept(exists: bool, owner_now: u32, owner_seen: u32) -> bool {
    exists && owner_now == owner_seen
}

#[test]
fn an_ea_window_waiting_for_an_answer_is_remembered_while_it_exists() {
    let first_seen = Instant::now();
    // Three minutes later the same window is still known, and its patience is long over: it stays shown.
    assert!(ea_sync_entry_kept(true, 812, 812));
    assert!(!ea_sync_still_quiet(first_seen, first_seen + Duration::from_secs(180)));
    // Closed, or its handle reused by another process: forgotten.
    assert!(!ea_sync_entry_kept(false, 0, 812));
    assert!(!ea_sync_entry_kept(true, 900, 812));
}

/// A window of the EA app above or in front of the launch screen that stays under it (see EA_SYNC_PATIENCE).
fn ea_sync_window(hwnd: HWND) -> bool {
    if hwnd.is_null() || unsafe { IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 } { return false; }
    let pid = window_process(hwnd);
    if pid == 0 || pid == std::process::id() { return false; }
    let Some(exe) = exe_of(pid) else { return false };
    let name = file_name(&exe).to_ascii_lowercase();
    if !matches!(name.as_str(), "eadesktop.exe" | "ealauncher.exe") { return false; }
    ea_sync_stays_covered(hwnd, pid, &name, &configuration_class(hwnd))
}

fn ea_sync_stays_covered(hwnd: HWND, pid: u32, name: &str, class: &str) -> bool {
    let size = window_bounds(hwnd).map_or((0, 0), |r| (r.right - r.left, r.bottom - r.top));
    let monitor = unsafe {
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let screen = MonitorFromWindow(hwnd, windows_sys::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(screen, &mut info) != 0 {
            (info.rcMonitor.right - info.rcMonitor.left, info.rcMonitor.bottom - info.rcMonitor.top)
        } else { (0, 0) }
    };
    let main_window = ea_library_window(unsafe { GetWindow(hwnd, GW_OWNER).is_null() }, class, size, monitor);
    let title = crate::launcher::window_title(hwnd);
    if !ea_sync_shape(name, class, &title, main_window,
        blocking_client_window(hwnd) || enabled_modal(hwnd).is_some_and(|modal| modal != hwnd), interactive_window(hwnd)) {
        return false;
    }
    let now = Instant::now();
    let mut seen = EA_SYNC_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    // An entry lives as long as its window does. Dropped by age, a page still waiting for an answer
    // looked new again every two minutes and went back under the launch screen for another 12 seconds.
    seen.retain(|(window, owner, _, _)| ea_sync_entry_kept(unsafe { IsWindow(*window as HWND) != 0 },
        window_process(*window as HWND), *owner));
    let index = match seen.iter().position(|(window, owner, _, _)| *window == hwnd as isize && *owner == pid) {
        Some(index) => index,
        None => {
            seen.push((hwnd as isize, pid, now, false));
            crate::log::info(&format!("launch: an EA app sync window is kept under the launch screen class={class} \
                title={title:?} size={}x{} owned={}", size.0, size.1, unsafe { !GetWindow(hwnd, GW_OWNER).is_null() }));
            seen.len() - 1
        }
    };
    if !seen[index].3 && client_pages::asks_for_text(hwnd) {
        seen[index].3 = true;
        crate::log::info("launch: the EA app asks for text or a password, its window is shown");
    }
    let quiet = !seen[index].3 && ea_sync_still_quiet(seen[index].2, now);
    if !quiet && !seen[index].3 {
        seen[index].3 = true;
        crate::log::info(&format!("launch: an EA app window stayed {} s, shown for an answer", EA_SYNC_PATIENCE.as_secs()));
    }
    quiet
}

#[test]
fn the_ea_sync_window_stays_under_the_launch_screen_until_it_may_need_an_answer() {
    let class = "Qt5152QWindowToolSaveBits";
    assert!(ea_sync_shape("eadesktop.exe", class, "EA", false, false, false));
    assert!(ea_sync_shape("eadesktop.exe", class, "", false, false, false));
    assert!(ea_sync_shape("eadesktop.exe", class, "EA app - Synchronizing cloud saves", false, false, false));
    // The library, a modal, a sign-in or a conflict caption, and other clients keep their own rules.
    assert!(!ea_sync_shape("eadesktop.exe", "Qt5152QWindowOwnDCIcon", "EA", true, false, false));
    assert!(!ea_sync_shape("eadesktop.exe", class, "EA", false, true, false));
    assert!(!ea_sync_shape("eadesktop.exe", class, "Accedi", false, false, true));
    assert!(!ea_sync_shape("eadesktop.exe", class, "Cloud save conflict", false, false, false));
    assert!(!ea_sync_shape("upc.exe", class, "EA", false, false, false));
    assert!(!ea_sync_shape("eadesktop.exe", "#32770", "EA", false, false, false));
    // Captions the first rule did not know: the game's name, or a sync line in the app's own words.
    assert!(ea_sync_shape("eadesktop.exe", class, "Mirror's Edge Catalyst", false, false, false));
    assert!(ea_sync_shape("eadesktop.exe", class, "Sincronizzazione dei dati nel cloud", false, false, false));
    assert!(!ea_sync_shape("eadesktop.exe", class, "Conflitto di sincronizzazione", false, false, false));
    // The library is the large unowned window; a small one of the same class is the sync page.
    let own_dc = "Qt683QWindowOwnDCIcon";
    assert!(ea_library_window(true, own_dc, (2400, 1500), (3840, 2160)));
    assert!(!ea_library_window(true, own_dc, (640, 360), (3840, 2160)));
    assert!(!ea_library_window(false, own_dc, (2400, 1500), (3840, 2160)));
    assert!(!ea_library_window(true, class, (2400, 1500), (3840, 2160)));
    assert!(ea_sync_shape("eadesktop.exe", own_dc, "EA", ea_library_window(true, own_dc, (640, 360), (3840, 2160)), false, false));
    let seen = Instant::now();
    assert!(ea_sync_still_quiet(seen, seen + Duration::from_secs(5)));
    assert!(!ea_sync_still_quiet(seen, seen + EA_SYNC_PATIENCE));
}

// Qt and Chromium can draw the entire page without native buttons. Ownership
// alone is not evidence of a question: progress windows can have owners too.
fn partner_question(class: &str, title: &str, owned: bool) -> bool {
    let title = title.trim().to_lowercase();
    partner_choice(&title) || (owned && partner_toolkit(class) && !partner_progress(&title)
        && !matches!(title.as_str(), "" | "ea" | "ea app" | "ubisoft connect" | "ubisoft connect pc" | "uplay"))
}

// An unowned Qt or Chromium window can be the prompt itself, even after
// the renderer opens. Keep these captions out of automatic client cleanup.
fn partner_choice(title: &str) -> bool {
    ["eula", "license agreement", "licence agreement", "terms of service", "terms of use",
        "user agreement", "accordo di licenza", "termini di utilizzo", "condizioni d'uso",
        "choose install location", "choose installation location", "select install folder",
        "select installation folder", "choose install folder", "choose installation folder",
        "scegli cartella di installazione", "scegli la cartella di installazione",
        "seleziona cartella di installazione", "seleziona la cartella di installazione",
        "link your account", "link your accounts", "link your ea account", "link your xbox account",
        "link your ubisoft account", "collega il tuo account", "collega i tuoi account",
        "update required", "required update", "cloud save conflict", "cloud sync conflict",
        "contratto di licenza", "termini di servizio", "aggiornamento necessario", "aggiornamento richiesto",
        "conflitto dei salvataggi", "conflitto di sincronizzazione", "accord de licence", "mise à jour requise",
        "conflit de synchronisation", "lizenzvertrag", "aktualisierung erforderlich", "speicherkonflikt",
        "acuerdo de licencia", "actualización necesaria", "conflicto de sincronización", "лицензионное соглашение",
        "требуется обновление", "конфликт синхронизации",
        // The other languages of the EA app and Ubisoft Connect.
        "umowa licencyjna", "warunki korzystania", "wymagana aktualizacja", "contrato de licença", "termos de serviço",
        "termos de uso", "atualização necessária", "lisans sözleşmesi", "hizmet şartları", "güncelleme gerekli",
        "licenční smlouva", "licencszerződés", "licentieovereenkomst", "update vereist", "licensavtal", "licensaftale",
        "lisensavtale", "käyttöoikeussopimus", "ліцензійна угода", "使用許諾契約", "利用規約", "アップデートが必要",
        "许可协议", "服务条款", "需要更新", "授權合約", "服務條款", "라이선스 계약", "이용 약관", "업데이트 필요"].iter().any(|term| title.contains(*term))
        || CONFLICT.iter().any(|word| title.contains(word)) && ["cloud", "nuage", "nube", "nuvem", "nuvola", "chmur", "облак", "хмар", "bulut",
            "sync", "sincron", "synchron", "синхрон", "senkron", "クラウド", "同期", "云", "雲", "同步", "클라우드", "동기화"].iter().any(|word| title.contains(word))
}

// Called only for a known loading program after checking for native input and sign-in.
fn client_can_be_covered(hwnd: HWND, name: &str, class: &str) -> bool {
    if blocking_client_window(hwnd) { return false; }
    if name == "easteamlauncher.exe" {
        return class == "EASteamLauncherSplash" && ea_splash_caption(&crate::launcher::window_title(hwnd)) && unsafe {
            GetWindow(hwnd, GW_OWNER).is_null() && GetWindow(hwnd, GW_CHILD).is_null()
                && GetLastActivePopup(hwnd) == hwnd
        };
    }
    if !partner_ui(name) { return true; }
    let owned = unsafe {
        !GetWindow(hwnd, GW_OWNER).is_null()
            && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize == 0
    };
    !partner_question(class, &crate::launcher::window_title(hwnd), owned)
}

fn loading_program(name: &str) -> bool {
    matches!(name, "eadesktop.exe" | "ealauncher.exe" | "ealaunchhelper.exe" | "epicgameslauncher.exe"
        | "galaxyclient.exe" | "upc.exe" | "uplay.exe" | "ubisoftconnect.exe" | "uplaywebcore.exe"
        | "battle.net.exe" | "crash bandicoot 4 launcher.exe")
        || ["splash", "bootstrap"].iter().any(|part| name.contains(part))
}

// The EA bridge also hosts interactive windows. Only its Steam splash is passive.
fn loading_window(name: &str, class: &str) -> bool {
    loading_program(name) || (name == "easteamlauncher.exe" && class == "EASteamLauncherSplash")
}

// A splash may take the foreground during startup. Reorder only the cover,
// and only if the user hasn't intervened since launching the game.
fn ea_cover_front(main: HWND, front: HWND, splash: HWND, launch_input: Option<u32>, input: Option<u32>) -> bool {
    input.is_some() && (front == main || (front == splash && input == launch_input))
}

// Heat starts its process while the EA splash is still up (3.3–3.7 s above the
// finestra d'avvio). Only a visible game window ends the splash cover, not the process.
fn ea_splash_cover_allowed(game_window: bool) -> bool { !game_window }

// Treat an unknown page as a possible question.
fn passive_ea_splash(exe: &str, class: &str, title: &str, style: u32, launched: u64, birth: u64) -> bool {
    if launched == 0 || birth < launched || !file_name(exe).eq_ignore_ascii_case("EASteamLauncher.exe")
        || class != "EASteamLauncherSplash" || style != (WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST) {
        return false;
    }
    ea_splash_caption(title)
}

fn ea_splash_caption(title: &str) -> bool {
    let title = title.trim().to_ascii_lowercase();
    matches!(title.as_str(), "" | "ea" | "ea app" | "easteamlaunchersplash") || partner_progress(&title)
}

pub(crate) fn filetime_now() -> u64 {
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    unix.as_nanos() as u64 / 100 + 116_444_736_000_000_000
}

// ApplicationFrameHost can detach the game's child HWND when it switches to
// fullscreen. Never infer the game from the host PID, title or monitor size.
pub(crate) fn window_app_id(hwnd: HWND) -> Option<String> {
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
            partner: None,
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
            local_exe: match &game.launch {
                Launch::Exe { path, .. } if game.source == "custom" && !game.source_id.starts_with("emu-") && !game.is_app() =>
                    Some(normalize_path(path)),
                _ => None,
            },
        }
    }

    /// A game added to Aster by hand that opens in a normal window (SMB1R, a Godot game, opens at
    /// 1152x648 on a 4K TV): a window of the very executable Aster started, born after the launch,
    /// is the game even when it is small, and even when the engine restarted itself under a new pid.
    fn local_game_window(&self, executable: &str, birth: u64) -> bool {
        birth >= self.configuration_since && self.local_exe.as_deref().is_some_and(|exe| normalize_path(executable) == exe)
    }

    /// Issue #16: where a program stands when this local game's executable turned out to be a launcher
    /// (game_process.rs): the game the launcher started, or the launcher that game left behind.
    fn launcher_standing(&self, pid: u32, birth: u64) -> Option<crate::game_process::Standing> {
        self.local_exe.as_ref().and_then(|_| crate::game_process::standing(&self.game_id, pid, birth))
    }

    /// The page of a local game's own launcher: the executable Aster started, named as a launcher and
    /// showing controls. It is put in front for the player to use, like a store game's launcher
    /// (configuration_window), and is never taken for the game.
    fn local_launcher_page(&self, hwnd: HWND, executable: &str) -> bool {
        self.local_exe.as_deref().is_some_and(|exe| normalize_path(executable) == exe)
            && crate::game_process::launcher_name(file_name(executable)) && configuration_controls(hwnd)
    }

    fn is_launcher_image(&self, executable: &str) -> bool {
        // The registered game directory can be renamed.
        launcher_image(executable) || (file_name(executable).eq_ignore_ascii_case("playrdr2.exe")
            && self.linked.matches(executable)) || (matches!(self.game_id.as_str(), "steam:1174180" | "steam:1404210")
            && self.dir.as_deref().is_some_and(|dir|
                normalize_path(executable).strip_prefix(dir) == Some("playrdr2.exe")))
    }

    fn identity(&self, pid: u32, executable: &str) -> Option<u64> {
        let name = file_name(executable).to_ascii_lowercase();
        if auxiliary(&name) || self.is_launcher_image(executable) || self.is_dispatched_client(executable) || self.gameplay_exe.is_some_and(|exe| exe != name) {
            return None;
        }
        let process = Process::open(pid)?;
        let created = process.created()?;
        // A launcher whose game is up is not the game any more; the game it started is, wherever it is installed.
        let standing = self.launcher_standing(pid, created);
        if standing == Some(crate::game_process::Standing::LauncherLeft) { return None; }
        let exact_path = self.dir.as_deref().is_some_and(|dir| normalize_path(executable).starts_with(dir));
        let matched = if let Some(aumid) = &self.aumid {
            let actual = process.package_id(GetApplicationUserModelId);
            (self.gameplay_exe.is_some() && exact_path) || actual.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(aumid)) || (actual.is_none() &&
                (exact_path || self.family.as_deref().is_some_and(|expected| process.package_id(GetPackageFamilyName)
                    .is_some_and(|family| family.eq_ignore_ascii_case(expected)))))
        } else {
            exact_path || self.child == Some((pid, created)) ||
                (name != "emumenu.exe" && self.exes.contains(&name))
                || standing == Some(crate::game_process::Standing::Game)
        };
        matched.then_some(created)
    }

    // Steam starts the publisher's launcher, so the renderer is not our child.
    // The initial 1280x720 client is below the normal size threshold on a 4K monitor.
    fn windowed_store_renderer(&self, executable: &str, birth: u64) -> bool {
        let expected = match self.game_id.as_str() {
            "steam:1174180" => "rdr2.exe",
            "steam:812140" => "acodyssey.exe",
            "steam:1222680" => "needforspeedheat.exe",
            "steam:356190" => r"x64\shadowofwar.exe",
            _ => return false,
        };
        birth >= self.configuration_since && self.dir.as_deref().is_some_and(|dir|
            normalize_path(executable).strip_prefix(dir) == Some(expected))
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

// A second HWND in the same process can be a loading screen, a settings
// dialog or a companion window. Only follow a dedicated native renderer
// whose replacement matches the visible game. Captions never leave memory.
#[derive(PartialEq, Eq)]
struct RendererSignature {
    class: String,
    title: String,
}

fn renderer_role(class: &str, title: &str, ex: u32) -> bool {
    let suspicious = ["splash", "launcher", "updater"];
    let (kind, caption) = (class.to_ascii_lowercase(), title.to_ascii_lowercase());
    !class.is_empty() && class.encode_utf16().count() < 95
        && !title.is_empty() && title.encode_utf16().count() < 255
        && ex & (WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_DLGMODALFRAME) == 0
        && !partner_toolkit(class) && !matches!(class, "#32770" | "ApplicationFrameWindow")
        && !suspicious.into_iter().any(|key| kind.contains(key) || has_phrase(&caption, key))
}

fn renderer_signature(surface: Surface) -> Option<RendererSignature> {
    if !surface.identified || surface.hosted() || !surface.fullscreen || surface.birth == 0 { return None; }
    let class = configuration_class(surface.hwnd);
    let title = crate::launcher::window_title(surface.hwnd);
    let ex = unsafe { GetWindowLongPtrW(surface.hwnd, GWL_EXSTYLE) } as u32;
    renderer_role(&class, &title, ex).then_some(RendererSignature { class, title })
}

fn renderer_replaced(original: ForegroundOwner, old_gone: bool, surface: Surface, expected: &RendererSignature,
    signature: impl FnOnce() -> Option<RendererSignature>) -> bool {
    old_gone && original.hwnd != surface.hwnd as isize && original.pid == surface.game
        && original.birth != 0 && original.birth == surface.birth && surface.thread != 0
        && surface.identified && surface.fullscreen && !surface.hosted()
        && signature().as_ref() == Some(expected)
}

struct OutputGame {
    launch: Instant,
    window: isize,
    owner: u32,
    game: u32,
    birth: u64,
    thread: u32,
    follow: Option<(Target, RendererSignature)>,
    observed: Option<(isize, u32)>,
}

static OUTPUT_GAME: Mutex<Option<OutputGame>> = Mutex::new(None);

// WinEvents are asynchronous. Record a hint only if it is still the actual
// foreground. Do not enumerate, probe a process or wait in the callback.
fn observe_output_front(hwnd: HWND) {
    let Ok(mut output) = OUTPUT_GAME.try_lock() else { return };
    let Some(game) = output.as_mut().filter(|g| g.follow.is_some()) else { return };
    if hwnd.is_null() || unsafe { GetForegroundWindow() } != hwnd { return; }
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == game.game && thread != 0 {
        game.observed = (game.window != hwnd as isize).then_some((hwnd as isize, thread));
    }
}

impl OutputGame {
    fn current(&self) -> bool {
        let hwnd = self.window as HWND;
        let mut pid = 0;
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        thread != 0 && thread == self.thread && pid == self.owner
            && (pid == self.game || crate::launcher::hosted_by(hwnd, pid) == Some(self.game))
            && unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 && IsWindowEnabled(hwnd) != 0 }
            && live_process_creation(self.game) == Some(self.birth)
    }

    fn replacement(&self) -> Option<Surface> {
        let (target, signature) = self.follow.as_ref()?;
        let (hwnd, thread) = self.observed?;
        if self.owner != self.game || unsafe { IsWindow(self.window as HWND) } != 0 { return None; }
        let original = ForegroundOwner { hwnd: self.window, thread: self.thread, pid: self.game, birth: self.birth };
        let observed = ForegroundOwner { hwnd, thread, ..original };
        let window = hwnd as HWND;
        if ForegroundOwner::read(window) != Some(observed) { return None; }
        let next = candidate(target, window)?;
        if next.thread != thread || !renderer_replaced(original, unsafe { IsWindow(self.window as HWND) == 0 },
            next, signature, || renderer_signature(next)) { return None; }
        (ForegroundOwner::read(window) == Some(observed)).then_some(next)
    }
}

pub(crate) fn move_game_to_display(output: &str) {
    let mut game = OUTPUT_GAME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(game) = game.as_mut() else { return };
    if unsafe { IsWindow(game.window as HWND) } == 0 {
        let Some(next) = game.replacement() else {
            crate::log::info("Display: no verified game window to move");
            return;
        };
        game.window = next.hwnd as isize;
        game.thread = next.thread;
        game.observed = None;
        crate::log::info("Display: following the replacement game window");
    }
    let hwnd = game.window as HWND;
    let full = covers_its_monitor(hwnd);
    if game.current() { crate::display_modes::position_window(hwnd, output, full); }
    else { crate::log::info("Display: game window unavailable"); }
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
pub(crate) fn covers_its_monitor(hwnd: HWND) -> bool {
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

// Eden and yuzu make a borderless window one logical pixel taller than the
// screen (yuzu #9793), so Windows doesn't treat it as exclusive fullscreen.
// Allow that one logical pixel at this DPI, outward only: an unframed client
// that leaves any edge uncovered never qualifies (item 75).
pub(crate) fn covers_output(client: &RECT, monitor: &RECT, dpi: u32) -> bool {
    let logical_px = dpi.max(96).div_ceil(96);
    fills_monitor(client, monitor, 1)
        || (client.left <= monitor.left && client.top <= monitor.top
            && client.right >= monitor.right && client.bottom >= monitor.bottom
            && fills_monitor(client, monitor, logical_px))
}

#[test]
fn borderless_rounding_must_not_hide_an_uncovered_edge() {
    let screen = RECT { left: -3840, top: 0, right: 0, bottom: 2160 };
    let rounded = RECT { bottom: 2162, ..screen };
    assert!(covers_output(&rounded, &screen, 240));
    assert!(!covers_output(&rounded, &screen, 96));
    assert!(!covers_output(&RECT { left: -3838, ..rounded }, &screen, 240));
    assert!(!covers_output(&RECT { bottom: 2164, ..screen }, &screen, 240));
    assert!(covers_output(&screen, &screen, 96));
}

#[test]
fn one_logical_pixel_of_overshoot_keeps_direct_rendering_at_every_scale() {
    let screen = RECT { left: 0, top: 0, right: 3840, bottom: 2160 };
    for (dpi, over) in [(96, 1), (120, 2), (144, 2), (168, 2), (192, 2), (240, 3), (288, 3)] {
        assert!(covers_output(&RECT { bottom: 2160 + over, ..screen }, &screen, dpi), "dpi {dpi}");
        assert!(!covers_output(&RECT { bottom: 2160 + over + 1, ..screen }, &screen, dpi), "dpi {dpi}");
        // Outward only: an uncovered left edge plus the overshoot is still not a cover.
        assert!(!covers_output(&RECT { left: 2, bottom: 2160 + over, ..screen }, &screen, dpi), "dpi {dpi}");
    }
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
        covers_output(&area, monitor, windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd))
            || crate::gaming_mode::emulator_screen::viewport(hwnd, *monitor)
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

// On exit DWM can fade a restored, empty game window over Home. Opt out
// only for a new, dedicated renderer. Never change desktop animation policy.
// The attribute belongs to the HWND and disappears when it is destroyed.
fn dedicated_renderer(target: &Target, started_at: u64, s: Surface, executable: &str) -> bool {
    if !s.identified || !s.fullscreen || s.hosted() || s.birth < started_at
        || s.game == std::process::id() || s.birth == 0 || !std::path::Path::new(executable).is_absolute() {
        return false;
    }
    let name = file_name(executable).to_ascii_lowercase();
    if auxiliary(&name) || loading_program(&name) || target.is_launcher_image(executable) || target.is_dispatched_client(executable)
        || ["launcher", "setup", "config", "updater"].iter().any(|part| name.contains(part))
        || matches!(name.as_str(), "explorer.exe" | "applicationframehost.exe" | "shellexperiencehost.exe"
            | "runtimebroker.exe" | "msedgewebview2.exe" | "gamelaunchhelper.exe" | "aster.exe") {
        return false;
    }
    if target.emulator {
        return target.child == Some((s.game, s.birth));
    }
    // A package can be mounted under WindowsApps even when Xbox reports
    // an XboxGames path. candidate() has already verified package identity.
    if target.aumid.is_some() {
        return target.exes.contains(&name);
    }
    target.dir.as_ref().is_some_and(|dir| dir.len() > 3 && normalize_path(executable).starts_with(dir.as_str()))
        && (target.exes.is_empty() || target.exes.contains(&name))
}

fn suppress_renderer_transition(target: &Target, started_at: u64, s: Surface) -> bool {
    let Some(path) = exe_of(s.game) else { return false };
    // For URI launches without a declared executable, also require a unique
    // match in the running session. An install directory can hold many tools.
    if !target.emulator && target.exes.is_empty()
        && crate::launcher::window_game_id(s.game).as_deref() != Some(target.game_id.as_str()) {
        return false;
    }
    if !dedicated_renderer(target, started_at, s, &path) || candidate(target, s.hwnd) != Some(s) {
        return false;
    }
    // The general launch detector also accepts a few fullscreen tool
    // windows. Leave their native transitions and lifecycle alone.
    unsafe {
        if GetWindowLongPtrW(s.hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
            || window_process(s.hwnd) != s.game { return false; }
        let disable = 1i32;
        let result = DwmSetWindowAttribute(s.hwnd, DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            (&disable as *const i32).cast(), size_of::<i32>() as u32);
        crate::log::info(&format!("game renderer transition pid={} hr={result:#x}", s.game));
        result >= 0
    }
}

/// How long a local game asked for borderless full screen may keep its window before it is shown as it is.
const BORDERLESS_REFUSAL: Duration = Duration::from_secs(3);

/// Whether a window asked to go borderless refused: the time has passed and its frame has stopped
/// moving (a window still resizing is still answering).
fn windowed_refusal(since_asked: Duration, stable: Duration) -> bool {
    since_asked >= BORDERLESS_REFUSAL && stable >= WINDOWED_STABLE
}

/// Andrea, 21 Dec (Eden): the switch to borderless full screen worked but came late, because the first
/// request waited for the window to stay still for two seconds. A game's or emulator's own window is now
/// asked as soon as it is verified, under the launch screen, so the reveal is already full screen; the
/// stability wait stays only for deciding that the window refused (windowed_refusal). A Store frame keeps its
/// short wait (Windows' full-screen command is a switch), and so does a compact window found behind the
/// cover, which has to prove it is the game before it gets the focus.
fn first_borderless_wait(hosted: bool, compact_handoff: bool) -> Duration {
    if hosted { FULLSCREEN_STABLE } else if compact_handoff { WINDOWED_STABLE } else { Duration::ZERO }
}

#[test]
fn a_game_window_is_asked_for_borderless_as_soon_as_it_is_verified() {
    assert_eq!(first_borderless_wait(false, false), Duration::ZERO);
    assert_eq!(first_borderless_wait(true, false), FULLSCREEN_STABLE);
    assert_eq!(first_borderless_wait(false, true), WINDOWED_STABLE);
    // Giving up on a window that keeps its frame still needs a still window.
    assert!(!windowed_refusal(BORDERLESS_REFUSAL, Duration::ZERO));
}

#[test]
fn a_local_game_that_keeps_its_window_is_still_shown() {
    assert!(!windowed_refusal(Duration::from_secs(1), Duration::from_secs(5)));
    assert!(!windowed_refusal(Duration::from_secs(5), Duration::ZERO));
    assert!(windowed_refusal(BORDERLESS_REFUSAL, WINDOWED_STABLE));
}

#[cfg(test)]
fn local_target(exe: &str, since: u64) -> Target {
    let mut game = Game::new("custom", "linked-game-test", "SMB1R", Launch::Exe { path: exe.into(), args: vec![], cwd: None });
    game.install_dir = Some(r"E:\Games\Recomps\Super Mario Bros. Remastered".into());
    Target::new(&game, None, since)
}

#[test]
fn a_local_game_window_is_the_started_executable_born_after_the_launch() {
    let exe = r"E:\Games\Recomps\Super Mario Bros. Remastered\SMB1R.exe";
    let target = local_target(exe, 100);
    assert!(target.local_game_window(exe, 100));
    assert!(target.local_game_window(&exe.to_ascii_lowercase(), 140));
    // Started before the launch, or another program of the folder: not the game Aster started.
    assert!(!target.local_game_window(exe, 99));
    assert!(!target.local_game_window(r"E:\Games\Recomps\Super Mario Bros. Remastered\crashpad.exe", 140));
    // Emulators and store games keep their own rules.
    let mut emulator = Game::new("custom", "emu-1", "Emu", Launch::Exe { path: exe.into(), args: vec![], cwd: None });
    emulator.install_dir = None;
    assert!(!Target::new(&emulator, None, 100).local_game_window(exe, 140));
    let store = Game::new("steam", "1", "Store", Launch::Exe { path: exe.into(), args: vec![], cwd: None });
    assert!(!Target::new(&store, None, 100).local_game_window(exe, 140));
}

fn candidate(target: &Target, hwnd: HWND) -> Option<Surface> {
    candidate_for_cover(target, hwnd, None).map(|(surface, _)| surface)
}

// Smaller than the usual monitor fraction, but a full-sized desktop game
// frame. Splash screens and frameless utility windows do not qualify.
fn compact_handoff(cover: Option<HWND>, front: HWND, frame: u32, ex: u32) -> bool {
    !front.is_null() && cover == Some(front)
        && frame & WS_OVERLAPPEDWINDOW == WS_OVERLAPPEDWINDOW && frame & WS_POPUP == 0
        && ex & (WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) == 0
}

// The second field distinguishes a small verified renderer behind Aster
// from a normal candidate. Ordinary callers never supply a cover.
fn candidate_for_cover(target: &Target, hwnd: HWND, cover: Option<HWND>) -> Option<(Surface, bool)> {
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
            && covers_its_monitor(hwnd)
            // A driver overlay's full-screen tool window is not a game (YASB #699).
            && crate::window_dashboard::front_facts(hwnd, true).is_some_and(crate::window_dashboard::could_be_played) {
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
        // Shown as large as the screen by Aster (in_game_picture.rs).
        let fullscreen = fullscreen || crate::in_game::kept_window(hwnd);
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
        if owner == game && target.local_launcher_page(hwnd, &exe) { return None; }
        // A window from the exact process Aster started can be a playable game even
        // when it occupies a small fraction of a high-resolution monitor.
        let mut windowed_handoff = false;
        if !fullscreen && target.child != Some((game, birth))
            && i64::from(width) * i64::from(height) * 5 < i64::from(monitor_w) * i64::from(monitor_h)
        {
            // A local game's own window must be a real titled frame: a splash or a borderless helper is not it.
            // The game a local launcher started counts the same way as the executable Aster started.
            let local = (target.local_game_window(&exe, birth)
                || target.launcher_standing(game, birth) == Some(crate::game_process::Standing::Game))
                && frame & WS_CAPTION == WS_CAPTION && role == GameFrame::Native;
            if owner != game || !(target.windowed_store_renderer(&exe, birth) || local) { return None; }
            let front = GetForegroundWindow();
            // Behind the launch window the local game is brought forward and made borderless as usual.
            if front != hwnd && !local {
                if role != GameFrame::Native || !compact_handoff(cover, front, frame, ex) { return None; }
                windowed_handoff = true;
            }
        }
        let bounds = [rect.left, rect.top, rect.right, rect.bottom];
        let surface = Surface { hwnd, thread, owner, game, birth, monitor, bounds, fullscreen, identified: true };
        if small && (owner != game || target.child != Some((game, birth)) || !target.small_renderer.as_ref()
            .is_some_and(|expected| matches_emulator_renderer(expected, surface, true))) { return None; }
        Some((surface, windowed_handoff))
    }
}

#[derive(Clone)]
enum EmulatorExitSurface {
    Xbox,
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
    // xbased (original Xbox, in place of xemu) shows the game in one full-screen window too.
    if name.eq_ignore_ascii_case("xbased.exe") { return Some(EmulatorExitSurface::Xbox); }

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
        && !std::path::Path::new(&rom).extension().and_then(|ext| ext.to_str())
            .is_some_and(|ext| [platform, "zip", "7z"].iter().any(|known| ext.eq_ignore_ascii_case(known))) {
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
        EmulatorExitSurface::Xbox => return surface.fullscreen,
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
    visible_game_for_cover(target, monitor, exit_surface, None).map(|(surface, _)| surface)
}

fn visible_game_for_cover(target: &Target, monitor: HMONITOR, exit_surface: Option<&EmulatorExitSurface>,
    cover: Option<HWND>) -> Option<(Surface, bool)> {
    struct Search<'a> {
        target: &'a Target,
        monitor: HMONITOR,
        exit_surface: Option<&'a EmulatorExitSurface>,
        cover: Option<HWND>,
        result: Option<(Surface, bool)>,
        other_monitor: Option<(Surface, bool)>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        let search = &mut *(param as *mut Search<'_>);
        let Some(found @ (surface, _)) = candidate_for_cover(search.target, hwnd, search.cover) else { return 1; };
        if search.exit_surface.is_some_and(|expected| !surface.identified ||
            surface.owner != surface.game || search.target.child != Some((surface.game, surface.birth)) ||
            !matches_emulator_exit_surface(expected, surface)) {
            return 1;
        }
        if surface.monitor == search.monitor {
            search.result = Some(found);
            return 0;
        }
        search.other_monitor.get_or_insert(found);
        1
    }
    let mut search = Search { target, monitor, exit_surface, cover, result: None, other_monitor: None };
    unsafe { EnumWindows(Some(visit), &mut search as *mut _ as LPARAM) };
    search.result.or(search.other_monitor)
}

/// The game is in front, as large as the screen and exactly where it was, but it answers nobody: a loading.
fn busy_in_front(surface: Surface) -> bool {
    surface.identified && surface.fullscreen && unsafe { IsHungAppWindow(surface.hwnd) } != 0 && foreground_confirmed(surface)
        && window_bounds(surface.hwnd).is_some_and(|r| [r.left, r.top, r.right, r.bottom] == surface.bounds)
}

/// It is still the same window. With its picture there (`shown`), a loading that stops it is no reason to keep it covered:
/// Hogwarts Legacy was ready, stopped for five seconds, and stayed under the launch screen for eight (Andrea, 28 Dec).
fn still_the_game(target: &Target, surface: Surface, shown: bool) -> bool {
    candidate(target, surface.hwnd) == Some(surface) || shown && busy_in_front(surface)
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
        if client_pages::held(front) { return true; }
        if interactive_window(front) { return spawned_emulator_window(target, front); }
        let mut pid = 0;
        GetWindowThreadProcessId(front, &mut pid);
        let Some(exe) = exe_of(pid) else { return false };
        let name = file_name(&exe).to_ascii_lowercase();
        if !target.emulator {
            if crate::setup_pad::partner_setup(&name) { return false; }
            let class = configuration_class(front);
            if ea_service_image(&name) && blocking_client_window(front) { return false; }
            // The EA app's sync page in front: the launch screen stays over it until it may need an answer.
            if partner_ui(&name) && ea_sync_window(front) { return true; }
            if loading_window(&name, &class) { return client_can_be_covered(front, &name, &class); }
        }
        if target.is_dispatched_client(&exe) && target.dispatched_client.as_ref().is_some_and(|(_, input, process)| {
            input.is_some_and(|tick| launch_input_tick() == Some(tick)) ||
                process.is_some_and(|(expected, birth)| pid == expected && live_process_creation(pid) == Some(birth))
        }) {
            return true;
        }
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

/// Why nothing of this window is on the screen, although it may be the one in front.
fn nothing_to_see(hwnd: HWND) -> Option<&'static str> {
    if unsafe { IsWindowVisible(hwnd) } == 0 { return Some("not shown yet"); }
    if unsafe { IsIconic(hwnd) } != 0 { return Some("minimized"); }
    let mut cloaked = 0u32;
    if unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(), 4) } >= 0 && cloaked != 0 { return Some("hidden by Windows"); }
    window_bounds(hwnd).is_none_or(|rect| rect.right - rect.left <= 1 || rect.bottom - rect.top <= 1).then_some("without a size")
}

/// Whether the process is the game of this launch.
fn game_of_launch(target: &Target, pid: u32, exe: &str) -> bool {
    target.identity(pid, exe).filter(|birth| *birth >= target.configuration_since).is_some_and(|birth| target.child == Some((pid, birth))
        || target.dir.as_deref().is_some_and(|dir| normalize_path(exe).starts_with(dir)))
}

/// A window can have the front with nothing on the screen: before it is shown, or minimized by a game that changes the
/// TV's mode (Andrea, 28 Dec: Miles Morales for four seconds, and Rockstar's helper with Red Dead Redemption 2). To give
/// way to it uncovers what is under it. Only the game of this launch and the programs that start it.
fn unseen_retail_front(target: &Target, front: HWND, main: HWND) -> bool {
    if target.emulator || front.is_null() || unsafe { IsWindow(front) } == 0 || nothing_to_see(front).is_none() { return false; }
    let pid = window_process(front);
    let Some(exe) = exe_of(pid).filter(|_| pid != std::process::id()) else { return false; };
    let starts_it = || target.is_launcher_image(&exe) || target.linked.matches(&exe) || clients::social_club_image(&exe)
        || partner_ui(&file_name(&exe).to_ascii_lowercase()) || target.dir.as_deref().is_some_and(|dir| normalize_path(&exe).starts_with(dir));
    // A client can ask something in a window that did not take the front: the launch screen would hide it. A loading window
    // has nothing to answer.
    let asks = || windows_on_screen().into_iter().map(|window| window as HWND)
        .any(|window| window_process(window) == pid && nothing_to_see(window).is_none()
            && (configuration_controls(window) || blocking_client_window(window)) && !launch_surface(target, window, main));
    (game_of_launch(target, pid, &exe) || starts_it() && !asks())
        && crate::app_controller::input_desktop_matches() && unsafe { GetForegroundWindow() } == front
}

/// What a window over the launch screen is to it.
fn over_the_launch(target: &Target, above: HWND, front: HWND, main: HWND, black: Option<HWND>, steam: bool) -> CurtainOrder {
    if black == Some(above) {
        // The black of a launcher that just closed fades above the launch screen.
        CurtainOrder::Unrelated
    } else if steam && unsafe { IsWindowVisible(above) } != 0 && steam_window(above) {
        CurtainOrder::Cover
    } else if ea_sync_window(above) || client_pages::held(above) {
        // A topmost sync page of the EA app goes under the launch screen too.
        CurtainOrder::Cover
    } else if interactive_window(above) {
        if spawned_emulator_window(target, above) { CurtainOrder::Cover } else { CurtainOrder::LeaveAbove }
    } else if above == front || launch_surface(target, above, main) {
        CurtainOrder::Cover
    } else {
        CurtainOrder::Unrelated
    }
}

/// The game that minimized itself under the launch window, with the front still its own: it does not always come back alone.
#[derive(Default)]
struct Minimized { window: isize, since: Option<Instant>, tries: u32 }

impl Minimized {
    /// Two seconds to come back by itself, then it is asked, three times at most.
    fn due(&mut self, window: isize, now: Instant) -> bool {
        if self.window != window { *self = Self { window, since: None, tries: 0 }; }
        let since = *self.since.get_or_insert(now);
        if self.tries >= 3 || now.saturating_duration_since(since) < Duration::from_secs(2) { return false; }
        self.since = Some(now);
        self.tries += 1;
        true
    }

    fn look(&mut self, id: &str, target: &Target, game: HWND, front: HWND, serial: u64, now: Instant) {
        if unsafe { IsIconic(game) } == 0 { self.since = None; return; }
        // Hidden by the game itself: to restore it would show it again.
        if unsafe { IsWindowVisible(game) } == 0 { return; }
        let pid = window_process(game);
        // The try is counted last: one that is not made is not lost.
        if !exe_of(pid).is_some_and(|exe| game_of_launch(target, pid, &exe))
            || player_switched(unsafe { GetTickCount() }, crate::guide::input_without_pad(), Duration::MAX)
            || crate::guide::presented() || !crate::app_controller::input_desktop_matches() || !may_focus_automatically(serial, false)
            || unsafe { GetForegroundWindow() } != front || !self.due(game as isize, now) { return; }
        let accepted = crate::launcher::focus_window(game);
        crate::log::info(&format!("launch {id}: the game minimized itself under the launch screen, asked back try={} accepted={accepted}", self.tries));
    }
}

#[test]
fn a_game_minimized_under_the_launch_screen_is_asked_back_three_times() {
    let (start, s) = (Instant::now(), Duration::from_secs);
    let mut game = Minimized::default();
    assert!(!game.due(7, start) && !game.due(7, start + s(1)), "it may come back by itself");
    assert!(game.due(7, start + s(2)) && !game.due(7, start + s(3)));
    assert!(game.due(7, start + s(4)) && game.due(7, start + s(6)) && !game.due(7, start + s(60)));
    assert!(!game.due(8, start + s(60)) && game.due(8, start + s(62)), "another window starts over");
    // Back by itself, then minimized again: two seconds once more, and the tries are not given back.
    game.since = None;
    assert!(!game.due(8, start + s(90)) && game.due(8, start + s(92)) && game.due(8, start + s(94)) && !game.due(8, start + s(99)));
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
    if native_configuration_window(hwnd) || sign_in_title(&title) { return true; }
    // This predicate also filters renderer candidates. A title alone must not
    // turn a game's own frame into a partner verification dialog.
    (partner_account_title(&title) || partner_choice(&title))
        && exe_of(window_process(hwnd)).is_some_and(|exe| partner_prompt_image(&exe))
}

fn partner_prompt_image(exe: &str) -> bool {
    let name = file_name(exe).to_ascii_lowercase();
    partner_ui(&name) || matches!(name.as_str(), "easteamlauncher.exe" | "easteamauthhelper.exe"
        | "eaconnect_microsoft.exe" | "link2ea.exe" | "eaegslauncher.exe" | "ealaunchhelper.exe")
        || (name == "launcher.exe" && launcher_image(exe))
        || (name == "socialclubhelper.exe" && clients::social_club_image(exe))
}

fn has_phrase(title: &str, phrase: &str) -> bool {
    title.match_indices(phrase).any(|(offset, word)| {
        !title[..offset].chars().next_back().is_some_and(char::is_alphanumeric)
            && !title[offset + word.len()..].chars().next().is_some_and(char::is_alphanumeric)
    })
}

fn sign_in_title(title: &str) -> bool {
    ["sign in", "sign-in", "login", "log in", "accedi", "accesso", "connexion", "anmelden", "iniciar sesión", "вход",
        "подтверждение входа", "zaloguj", "logowanie", "iniciar sessão", "fazer login", "se connecter", "s'identifier", "anmeldung",
        "oturum aç", "giriş yap", "přihlášení", "přihlásit", "bejelentkezés", "inloggen", "aanmelden", "logga in", "log ind", "logg inn",
        "kirjaudu", "conectare", "вхід", "увійти", "войти", "σύνδεση", "đăng nhập"].iter().any(|term| has_phrase(title, term))
        // These scripts write words without spaces around them.
        || ["ログイン", "サインイン", "登录", "登入", "로그인", "تسجيل الدخول", "เข้าสู่ระบบ"].iter().any(|term| title.contains(term))
}

fn partner_account_title(title: &str) -> bool {
    // Checking a download or a license is not an account challenge.
    ["2-step verification", "two-step verification", "two-factor authentication", "account verification",
        "verification code", "verify your email", "verify your e-mail", "verify your account", "verify your identity",
        "sign up", "create account", "create an account", "verifica in due passaggi", "verifica in 2 passaggi",
        "autenticazione a due fattori", "codice di verifica", "verifica la tua email", "crea un account",
        "vérification en deux étapes", "code de vérification", "créer un compte", "bestätigung in zwei schritten",
        "bestätigungscode", "konto erstellen", "verificación en dos pasos", "código de verificación", "crear una cuenta",
        "двухэтапная проверка", "код подтверждения", "создать аккаунт",
        "weryfikacja dwuetapowa", "kod weryfikacyjny", "utwórz konto", "verificação em duas etapas", "código de verificação", "criar uma conta",
        "criar conta", "iki adımlı doğrulama", "doğrulama kodu", "hesap oluştur", "ověřovací kód", "vytvořit účet", "ellenőrző kód",
        "fiók létrehozása", "verificatiecode", "account maken", "verifieringskod", "skapa konto", "bekræftelseskode", "opret konto",
        "код підтвердження", "створити акаунт", "確認コード", "2段階認証", "アカウントを作成", "验证码", "两步验证", "创建账户", "驗證碼",
        "建立帳號", "인증 코드", "2단계 인증", "계정 만들기"]
        .iter().any(|phrase| has_phrase(title, phrase))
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
    // Social Club draws its cloud prompt without standard dialog controls.
    // Use the same check for launch, controller input and focus restoration.
    if !["HwndWrapper[", "Chrome_WidgetWin_", "Qt", "WixStdBA"].iter().any(|prefix| class.starts_with(prefix))
        && !(crate::launcher::window_title(hwnd).trim().eq_ignore_ascii_case("Rockstar Games Launcher")
            && exe_of(window_process(hwnd)).is_some_and(|exe| clients::social_club_image(&exe)))
        && !exe_of(window_process(hwnd)).is_some_and(|exe| client_pages::draws_its_own(&file_name(&exe).to_ascii_lowercase())) {
        return false;
    }
    unsafe {
        !hwnd.is_null() && IsWindowVisible(hwnd) != 0 && IsWindowEnabled(hwnd) != 0 && IsIconic(hwnd) == 0
            && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize == 0
            && (GetWindowTextLengthW(hwnd) > 0 || (partner_toolkit(class) && {
                let owner = GetWindow(hwnd, GW_OWNER);
                !owner.is_null() && IsWindowEnabled(owner) == 0 && window_process(owner) == window_process(hwnd)
                    && exe_of(window_process(hwnd)).is_some_and(|exe| partner_ui(&file_name(&exe).to_ascii_lowercase()))
            }))
    }
}

pub(crate) fn configuration_controls(hwnd: HWND) -> bool {
    if hwnd.is_null() || unsafe { IsIconic(hwnd) != 0 || IsHungAppWindow(hwnd) != 0 } { return false; }
    native_configuration_window(hwnd) || drawn_configuration(hwnd, &configuration_class(hwnd))
        || (chosen_by_player(hwnd) && unsafe { IsWindowVisible(hwnd) } != 0)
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

// Item 14: an app or system window without a maximize box or sizing frame keeps
// its native size and is centred on its monitor's work area.
pub(crate) fn center_fixed(hwnd: HWND) {
    unsafe {
        let mut frame = RECT::default();
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if hwnd.is_null() || monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0
            || GetWindowRect(hwnd, &mut frame) == 0 { return; }
        if let Some((x, y)) = centered_configuration(frame, info.rcWork) {
            if GetForegroundWindow() == hwnd {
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

// A partner already running in the tray predates the launch. Only follow the
// exact foreground page of the configured client, never its other windows.
fn linked_partner_image(exe: &str, linked: bool) -> bool {
    if !linked { return false; }
    match file_name(exe).to_ascii_lowercase().as_str() {
        "launcher.exe" => launcher_image(exe),
        "eadesktop.exe" | "ealauncher.exe" | "easteamlauncher.exe" | "easteamauthhelper.exe"
            | "eaegslauncher.exe" | "link2ea.exe" | "eaconnect_microsoft.exe" | "upc.exe"
            | "uplay.exe" | "ubisoftconnect.exe" | "uplaywebcore.exe" | "battle.net.exe"
            | "socialclubhelper.exe" | "recomplauncher.exe" => true,
        name => crate::library::launchers::is_client(name),
    }
}

fn partner_page(target: &Target, snapshot: Option<&crate::launcher::launch_windows::Snapshot>, front: HWND)
    -> Option<ConfigurationWindow> {
    let owner = ForegroundOwner::read(front)?;
    if owner.pid == std::process::id() { return None; }
    let exe = exe_of(owner.pid)?;
    if !snapshot.is_some_and(|s| s.partner_client(&exe)) && !linked_partner_image(&exe, target.linked.matches(&exe)) {
        return None;
    }
    Some(ConfigurationWindow { handle: owner.hwnd, pid: owner.pid, birth: owner.birth })
}

fn partner_library(hwnd: HWND) -> bool {
    if interactive_window(hwnd) || blocking_client_window(hwnd) || unsafe {
        !GetWindow(hwnd, GW_OWNER).is_null() || IsHungAppWindow(hwnd) != 0
    } { return false; }
    let title = crate::launcher::window_title(hwnd).trim().to_ascii_lowercase();
    // Hydra adds the game it is open on.
    title.starts_with("hydra — ") || matches!(title.as_str(), "ea" | "ea app" | "ubisoft connect" | "uplay" | "battle.net" | "recomplauncher"
        | "hydra" | "kryoto desktop" | "ascendara")
}

// A Qt game and its dialogs can share a class. A blocking modal belongs to
// the same direct child and disables its own owner until the choice is made.
fn blocking_emulator_dialog(class: &str, pid: u32, owner_pid: u32, owner_enabled: bool) -> bool {
    pid != 0 && pid == owner_pid && !owner_enabled
        && (class == "#32770" || class.starts_with("Qt") && class.contains("QWindow"))
}

/// The caption an installer gives its own loading box while it checks or unpacks itself, before its first
/// page: «verifying installer: 23%», «unpacking data: 61%».
fn installer_loading_caption(title: &str) -> bool {
    let title = title.trim().to_ascii_lowercase();
    ["verifying installer: ", "unpacking data: "].iter().any(|start| title.strip_prefix(start)
        .and_then(|rest| rest.strip_suffix('%'))
        .is_some_and(|number| !number.is_empty() && number.len() <= 3 && number.bytes().all(|byte| byte.is_ascii_digit())))
}

#[test]
fn an_installer_checking_itself_is_a_wait_not_a_page() {
    for title in ["verifying installer: 23%", "Verifying installer: 100%", " unpacking data: 7% "] {
        assert!(installer_loading_caption(title), "{title}");
    }
    for title in ["Ubisoft Connect Setup", "verifying installer", "verifying installer: %", "License Agreement", "verifying installer: 23% failed"] {
        assert!(!installer_loading_caption(title), "{title}");
    }
}

fn configuration_window(target: &Target, hwnd: HWND) -> Option<ConfigurationWindow> {
    if hwnd.is_null() || unsafe { IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0
        || IsHungAppWindow(hwnd) != 0 || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_NOACTIVATE as isize != 0 } { return None; }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid); }
    if pid == 0 || pid == std::process::id() { return None; }
    // The player's own choice, unless it is the game itself: that one has its own way in.
    if chosen_by_player(hwnd) && candidate(target, hwnd).is_none() {
        return live_process_creation(pid).map(|birth| ConfigurationWindow { handle: hwnd as isize, pid, birth });
    }
    if target.emulator {
        let (child, birth) = target.child?;
        if pid != child || unsafe { IsWindowEnabled(hwnd) == 0 } { return None; }
        let owner = unsafe { GetWindow(hwnd, GW_OWNER) };
        if owner.is_null() || !blocking_emulator_dialog(&configuration_class(hwnd), pid,
            window_process(owner), unsafe { IsWindowEnabled(owner) != 0 })
            || !configuration_controls(hwnd) || live_process_creation(pid) != Some(birth) { return None; }
        let mut cloaked = 0u32;
        if unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, &mut cloaked as *mut _ as *mut c_void, 4) } >= 0
            && cloaked != 0 { return None; }
        return Some(ConfigurationWindow { handle: hwnd as isize, pid, birth });
    }
    // Andrea, 22 Dec (Assassin's Creed Rogue from Steam): the small box «Please wait while Setup is loading…
    // verifying installer: 83%» of Ubisoft Connect's installer came out over the launch screen. It asks
    // nothing: it stays under, like every other wait.
    let title = crate::launcher::window_title(hwnd);
    if installer_loading_caption(&title) { return None; }
    // Andrea, 28 Dec (Red Dead Redemption 2): Rockstar's launcher signs in and starts the game by itself, and came out anyway.
    if title.trim_start().to_lowercase().starts_with("rockstar games") && !blocking_client_window(hwnd)
        && exe_of(pid).is_some_and(|exe| clients::social_club_image(&exe) && target.linked.matches(&exe))
        && client_pages::waits(target, hwnd, pid, "socialclubhelper.exe") { return None; }
    let native = native_configuration_window(hwnd);
    let class = if native { String::new() } else { configuration_class(hwnd) };
    let drawn = !native && drawn_configuration(hwnd, &class);
    if !native && !drawn && class != "#32770" { return None; }
    let exe = exe_of(pid)?;
    let name = file_name(&exe).to_ascii_lowercase();
    // A named progress page can use the same toolkit as a sign-in dialog.
    // Leave its native controls and all modal prompts on the interactive path.
    if drawn && partner_ui(&name) && !blocking_client_window(hwnd)
        && partner_progress(&crate::launcher::window_title(hwnd).to_lowercase()) { return None; }
    if drawn && ea_sync_stays_covered(hwnd, pid, &name, &class) { return None; }
    if drawn && ubisoft_ui(&name) && !blocking_client_window(hwnd) && !interactive_window(hwnd)
        && (!partner_toolkit(&class) || connect_home(hwnd)) && ubisoft_still_loading(hwnd, pid) { return None; }
    let partner = target.partner.filter(|page| {
        let front = page.handle as HWND;
        page.pid == pid && live_process_creation(pid) == Some(page.birth)
            && unsafe { GetForegroundWindow() } == front && (front == hwnd || enabled_modal(front) == Some(hwnd))
    });
    let birth = partner.map(|page| page.birth).or_else(|| target.configuration_identity(pid, &exe))?;
    // The launcher of a local game stays behind once its game is up: its page is no longer a question.
    if target.launcher_standing(pid, birth) == Some(crate::game_process::Standing::LauncherLeft) { return None; }
    if drawn && !blocking_client_window(hwnd) && client_pages::waits(target, hwnd, pid, &name) { return None; }
    if !native {
        let linked = partner.is_some() || target.linked.matches(&exe);
        let helper = linked || client_pages::crash_page(&name) || crate::setup_pad::prerequisite(file_name(&exe))
            || (class == "#32770" && ea_service_image(&name));
        if drawn {
            if linked && !blocking_client_window(hwnd) && (window_bounds(hwnd)
                .is_some_and(|r| r.right <= r.left || r.bottom <= r.top)
                || unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) }.is_null()) { return None; }
            if !(helper || target.is_launcher_image(&exe) || interactive_window(hwnd)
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

/// Whether Aster's window can carry the launch screen. A panel closed during a launch leaves it topmost on purpose
/// (guide.rs, release_main_topmost). Andrea, 28 Dec (LEGO Batman): that alone was refused, so after the Control Center
/// the launch screen never came back, Aster's page stayed over the game and nothing faded.
fn may_carry_launch(style: isize, covering: bool) -> bool {
    style & WS_EX_LAYERED as isize == 0 && (covering || style & WS_EX_TOPMOST as isize == 0)
}

#[test]
fn a_page_left_on_top_by_a_panel_carries_the_launch_screen_again() {
    let (top, layered) = (WS_EX_TOPMOST as isize, WS_EX_LAYERED as isize);
    assert!(may_carry_launch(0, false) && may_carry_launch(0, true));
    assert!(may_carry_launch(top, true));
    assert!(!may_carry_launch(top, false), "no launch covers: that window is on top for another reason");
    assert!(!may_carry_launch(layered, true) && !may_carry_launch(layered | top, true), "already a layer");
}

/// Aster's page is over everything without being the launch screen.
fn left_on_top(hwnd: HWND) -> bool {
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    style & WS_EX_TOPMOST as isize != 0 && style & WS_EX_LAYERED as isize == 0
}

/// Temporarily keeps the existing Aster window above the launch without taking focus.
struct Layer {
    // Store the handle value, never a borrowed window. Ownership of the native
    // style changes moves from the spawn guard to the watchdog thread.
    handle: isize,
    opacity: u8,
    /// Its rules (gate.rs) and who watches over them (keeper.rs).
    launch: Option<std::sync::Arc<keeper::Held>>,
}

// The launch may already have completed when a popup finishes opening. Keep
// its identity until another launch takes over, including after ACTIVE clears.
static LATEST_LAUNCH: AtomicU64 = AtomicU64::new(0);

impl Layer {
    fn owner(&self) -> u64 { self.launch.as_ref().map_or(u64::MAX, |held| held.serial) }

    /// Still up, and still this one's to move.
    fn mine(&self) -> bool { keeper::is_up(self.owner()) && self.launch.as_ref().is_none_or(|held| held.over().is_none()) }

    /// The only way the launch window appears.
    fn show(hwnd: HWND, launch: Option<&std::sync::Arc<keeper::Held>>) -> Option<Self> {
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let covering = launch.is_some_and(|held| active(held.serial) == Some(true));
            if !may_carry_launch(style, covering) || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 ||
                crate::guide::presented() {
                return None;
            }
            if !launch.is_none_or(|held| held.rise()) { return None; }
            let mut layer = Self { handle: hwnd as isize, opacity: 255, launch: launch.cloned() };
            *keeper::UP.lock().unwrap_or_else(|e| e.into_inner()) = Some(keeper::Up { launch: layer.owner(), handle: hwnd as isize,
                style: style & !(WS_EX_TOPMOST as isize) });
            let overlay = (WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as isize;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | overlay);
            if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & overlay != overlay ||
                !layer.set_alpha(255) || SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, POSITION) == 0 {
                // Its keeper may have taken it down in between: the styles just added are nobody's any more.
                let now = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (now & !overlay) | (style & overlay));
                return None;
            }
            Some(layer)
        }
    }

    fn keep_above(&self, classify: impl Fn(HWND) -> CurtainOrder) {
        if !self.mine() { return; }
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

    // Spend the usual sleep in short slices only while the Steam → EA cover
    // is waiting for a renderer. Move our own window by one position, keeping
    // every window above the splash in front. Never hide or activate the client.
    fn wait_for_ea(&self, target: &Target, serial: u64, delay: Duration, front: HWND, launch_input: Option<u32>) {
        let until = Instant::now() + delay;
        let main = self.handle as HWND;
        let input = launch_input_tick();
        while until.saturating_duration_since(Instant::now()) > Duration::from_millis(12) {
            std::thread::sleep(Duration::from_millis(12));
            if Instant::now() >= until || !self.mine() || unsafe { GetForegroundWindow() } != front { break; }
            unsafe {
                let splash = GetWindow(main, GW_HWNDPREV);
                if splash.is_null() || configuration_class(splash) != "EASteamLauncherSplash" { continue; }
                if !ea_cover_front(main, front, splash, launch_input, input) { break; }
                let Some(owner) = ForegroundOwner::read(splash) else { break };
                let Some(exe) = exe_of(owner.pid) else { break };
                let style = GetWindowLongPtrW(splash, GWL_EXSTYLE) as u32;
                if !passive_ea_splash(&exe, &configuration_class(splash), &crate::launcher::window_title(splash),
                    style, target.configuration_since, owner.birth) || !target.linked.matches(&exe)
                    || IsWindowVisible(splash) == 0 || IsIconic(splash) != 0 || IsHungAppWindow(splash) != 0
                    || !GetWindow(splash, GW_OWNER).is_null() || !GetWindow(splash, GW_CHILD).is_null()
                    || GetLastActivePopup(splash) != splash || !covers_its_monitor(splash)
                    || MonitorFromWindow(main, MONITOR_DEFAULTTONULL) != MonitorFromWindow(splash, MONITOR_DEFAULTTONULL)
                    || interactive_window(splash) || blocking_client_window(splash) { break; }

                let previous = GetWindow(splash, GW_HWNDPREV);
                if !previous.is_null() && GetWindowLongPtrW(previous, GWL_EXSTYLE) & WS_EX_TOPMOST as isize == 0 { break; }
                if active(serial) != Some(true) || !crate::app_controller::input_desktop_matches()
                    || crate::guide::presented() || ForegroundOwner::read(splash) != Some(owner)
                    || window_process(main) != std::process::id() || IsWindowEnabled(main) == 0
                    || IsWindowVisible(main) == 0 || IsIconic(main) != 0 || IsWindowEnabled(splash) == 0
                    || !GetWindow(splash, GW_OWNER).is_null() || !GetWindow(splash, GW_CHILD).is_null()
                    || GetLastActivePopup(splash) != splash || GetWindowLongPtrW(splash, GWL_EXSTYLE) as u32 != style
                    || !passive_ea_splash(&exe, &configuration_class(splash), &crate::launcher::window_title(splash),
                        style, target.configuration_since, owner.birth)
                    || launch_input_tick() != input || GetForegroundWindow() != front
                    || GetWindow(main, GW_HWNDPREV) != splash || GetWindow(splash, GW_HWNDPREV) != previous { break; }
                let behind = if previous.is_null() { HWND_TOPMOST } else { previous };
                SetWindowPos(main, behind, 0, 0, 0, 0, POSITION);
                break;
            }
        }
        std::thread::sleep(until.saturating_duration_since(Instant::now()));
    }

    fn set_alpha(&mut self, alpha: u8) -> bool {
        if !self.mine() { return false; }
        let painted = unsafe { SetLayeredWindowAttributes(self.handle as HWND, 0, alpha, LWA_ALPHA) != 0 };
        if painted { self.opacity = alpha; }
        painted
    }

    fn steam_modal(&self, interactive: bool) {
        if !self.mine() { return; }
        let hwnd = self.handle as HWND;
        let flags = (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as isize;
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next = if interactive { current & !flags } else { current | flags };
            if next != current { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next); }
        }
    }
}

// Foreground activation is asynchronous across input queues.
const EARLY_RETURN_CONFIRM: Duration = Duration::from_millis(600);

#[derive(Debug, PartialEq)]
enum EarlyReturn { Confirmed, Retry, Stop }

/// After asking for Aster's window: done once it is in front; stop if the person moved
/// elsewhere (another window, input, a panel) or the wait ended; otherwise look again.
fn early_return_next(main_in_front: bool, steam_still_in_front: bool, untouched: bool, waited: Duration) -> EarlyReturn {
    if main_in_front { EarlyReturn::Confirmed }
    else if !steam_still_in_front || !untouched || waited >= EARLY_RETURN_CONFIRM { EarlyReturn::Stop }
    else { EarlyReturn::Retry }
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

/// During a launch, Aster's page goes under what is in front once a panel over it has closed.
pub(crate) fn page_below_front(main: HWND) {
    let front = unsafe { GetForegroundWindow() };
    if covering_main() && !front.is_null() && front != main && unsafe { IsWindowVisible(front) != 0 && front != GetShellWindow() } {
        unsafe { curtain_below_foreground(main, front); }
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

fn emulator_fade_finished(target: &Target, started_at: u64, surface: Surface, faded: bool) -> bool {
    faded && target.emulator && surface.identified && surface.fullscreen && !surface.hosted()
        && surface.birth >= started_at && surface.birth != 0
        && target.child == Some((surface.game, surface.birth))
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

fn release_main_layer(serial: u64, latest: u64, style: isize, panel: Option<bool>) -> Option<bool> {
    if serial != latest || style & WS_EX_LAYERED as isize != 0 || style & WS_EX_TOPMOST as isize == 0 {
        return Some(false);
    }
    panel.map(|owns_main| !owns_main)
}

// Only the UI thread can distinguish a popup from a dashboard taking over
// main. During Waiting either outcome is possible, including cancellation.
fn finish_panel_handoff(app: AppHandle, main: isize, serial: u64) {
    tauri::async_runtime::spawn(async move {
        loop {
            let (send, receive) = tokio::sync::oneshot::channel();
            let ui = app.clone();
            if app.run_on_main_thread(move || {
                let hwnd = main as HWND;
                if !ui.get_window("main").and_then(|w| w.hwnd().ok()).is_some_and(|h| h.0 == hwnd) { return; }
                let panel = crate::guide::main_panel_topmost(main);
                let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
                let release = release_main_layer(serial, LATEST_LAUNCH.load(Ordering::Acquire), style, panel);
                if release == Some(true) {
                    unsafe { curtain_below_foreground(hwnd, GetForegroundWindow()); }
                }
                let _ = send.send(release.is_some());
            }).is_err() || !matches!(receive.await, Ok(false)) { break; }
            tokio::time::sleep(Duration::from_millis(32)).await;
        }
    });
}

impl Drop for Layer {
    fn drop(&mut self) {
        // Its keeper may have taken it down already, and another launch may have raised its own since.
        if let Some(up) = keeper::take_up(self.owner()) {
            keeper::take_down(up, self.launch.as_ref().map(|held| (&held.app, held.serial)));
        }
        if let Some(held) = self.launch.take() { held.fell(); }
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

pub(crate) fn steam_window(hwnd: HWND) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 || pid == std::process::id() { return false; }
    exe_of(pid).is_some_and(|path| {
        let name = file_name(&path);
        (name.eq_ignore_ascii_case("steam.exe") || name.eq_ignore_ascii_case("steamwebhelper.exe"))
            && crate::steam_dialog_frame::installed_steam_executable(&path)
    })
}

// Exact Steam captions only. Friends List gets a suffix when it contains a chat.
// WindowTitle_FriendsList, LibraryHome_MarketingMessages, WindowName_SteamDesktopMini.
pub(crate) fn steam_startup_title(title: &str) -> bool {
    matches!(title.trim(),
        "Arkadaş Listesi" | "Arkadaş LİSTESİ" | "Barátlista" | "Daftar Teman" | "Danh sách bạn bè" |
        "Freundesliste" | "Friends List" | "Kaverilista" | "Lista amici" | "Lista de amigos" |
        "Lista de prieteni" | "Lista znajomych" | "Liste de contacts" | "Senarai Rakan" | "Seznam přátel" |
        "Venneliste" | "Vriendenlijst" | "Vänlista" | "Λίστα φίλων" | "Список друзей" | "Список друзів" |
        "Списък с приятели" | "قائمة الأصدقاء" | "รายชื่อเพื่อน" | "フレンドリスト" | "好友列表" | "好友名單" | "친구 목록" |
        "Aktualizace a nabídky" | "Erikoistarjoukset" | "Különleges ajánlatok" | "Ofertas especiais" |
        "Ofertas especiales" | "Oferte speciale" | "Oferty specjalne" | "Offerte speciali" | "Offres spéciales" |
        "Penawaran Spesial" | "Promoções especiais" | "Sonderangebote" | "Special Offers" | "Speciale aanbiedingen" |
        "Specialerbjudanden" | "Spesialtilbud" | "Særtilbud" | "Tawaran Istimewa" | "Özel Teklifler" |
        "Ưu đãi đặc biệt" | "Ειδικές προσφορές" | "Особливі пропозиції" | "Специални оферти" |
        "Специальные предложения" | "العروض المميزة" | "ข้อเสนอพิเศษ" | "スペシャル" | "特別優惠" | "特惠" | "특별 할인" |
        "Cписок ігор у Steam" | "Daftar Game Steam" | "Danh sách trò chơi Steam" | "Elenco dei giochi di Steam" |
        "Lista de juegos de Steam" | "Lista gier Steam" | "Lista jocurilor de pe Steam" | "Liste der Steam-Spiele" |
        "Steam Games List" | "Steam Oyun Listesi" | "Steam játéklista" | "Steam – liste over spill" |
        "Steam – seznam her" | "Steam — Lista de jogos" | "Steam 游戏列表" | "Steam 遊戲列表" | "Steam 게임 목록" |
        "Steam-pelien lista" | "Steam-spellista" | "Steam-spilliste" | "Steam: Lista de jogos" |
        "Steam: spellenlijst" | "Steam\u{a0}: liste de jeux" | "Steamゲームリスト" | "Λίστα παιχνιδιών Steam" |
        "Список игр в Steam" | "Списък със Steam игри" | "قائمة ألعاب Steam" | "รายชื่อเกมบน Steam" | "蒸汽平台游戏列表")
}

// The Steam GameLaunchingDialog only displays status and a shortcut to its library.
// Launch-option and confirmation dialogs have distinct titles, even in the same UI class.
pub(crate) fn passive_steam_title(title: &str, owned: bool, needs_input: bool) -> bool {
    if needs_input { return false; }
    let title = title.trim();
    if !owned && (steam_startup_title(title) || ["Steam", "Steam Big Picture Mode"].iter().any(|name| title.eq_ignore_ascii_case(name))) { return true; }
    let Some(status) = title.strip_suffix("...").or_else(|| title.strip_suffix('…')) else { return false };
    matches!(status.trim_end(), "A iniciar" | "Avvio in corso" | "Başlatılıyor" | "Đang khởi động" |
        "Indítás" | "Iniciando" | "Käynnistetään" | "Lancement" | "Launching" | "Meluncurkan" |
        "Se lansează" | "Spouštění" | "Startar" | "Starter" | "Uruchamianie" | "Wird gestartet" |
        "Wordt gestart" | "Γίνεται εκκίνηση" | "Запуск" | "Пускане" | "جارٍ التشغيل" | "กำลังเปิด" |
        "실행 중" | "启动中" | "正在啟動" | "起動中")
}

pub(crate) fn passive_steam_window(hwnd: HWND) -> bool {
    steam_panel_may_yield(hwnd, true)
}

pub(crate) fn steam_panel_may_yield(hwnd: HWND, allow_library: bool) -> bool {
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
            .and_then(|key| key.get_value::<u32, _>("ActiveUser").ok()).is_none_or(|user| user == 0);
    // If input changed since Home, only the automatic launch status qualifies.
    // The library or Big Picture may have been selected deliberately.
    let owned = unsafe { !GetWindow(hwnd, GW_OWNER).is_null() };
    passive_steam_title(&title, owned || !allow_library, needs_input || signed_out)
}

pub struct LaunchGuard {
    pub(crate) pad_lifetime: std::sync::Arc<()>,
    pub(crate) steam_options: Vec<std::ffi::OsString>,
    steam_license: Option<steam_license::Watch>,
    serial: u64,
    started_at: u64,
    requested_at: Instant,
    minimum_until: Option<Instant>,
    main: Option<isize>,
    main_was_foreground: bool,
    input_at_start: Option<u32>,
    /// As input_at_start, but a pad report (even a thumb resting on a stick) does not move it.
    pad_free_input_at_start: Option<u32>,
    held: std::sync::Arc<keeper::Held>,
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
    crate::steam_update_client::yield_foreground();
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
    LATEST_LAUNCH.store(serial, Ordering::Release);
    *active = Some(Request {
        id: id.into(), serial, requested_at, cover: show_cover, revealed: false, resume_released: None, pad_front: None,
        configuration: None, steam_progress: None, xenia_handoff: None,
        foreground: LaunchForeground { main: main.unwrap_or(0), started_at: unsafe { GetTickCount() }, ..Default::default() },
        sound_until: prepared.and_then(|p| p.sound_until),
    });
    drop(pending);
    drop(active);
    let held = keeper::Held::new(app, serial, id);
    let layer = main.filter(|_| show_cover && main_was_foreground)
        .and_then(|hwnd| Layer::show(hwnd as HWND, Some(&held)));
    if let Some(window) = main.filter(|_| show_cover) { held.keep(window); }
    if layer.is_some() {
        if let Some(window) = main { crate::native_cursor::hide_on_entry(window as HWND); }
        unsafe { DwmFlush(); }
        crate::log::info(&format!("launch curtain raised before spawn: {id}"));
    }
    let steam_license = if show_cover { steam_license::Watch::capture(id) } else { None };
    Some(LaunchGuard { steam_options: Vec::new(), pad_lifetime: std::sync::Arc::new(()), steam_license, serial, started_at, requested_at, minimum_until, main, main_was_foreground, input_at_start, pad_free_input_at_start, held, layer })
}

fn launch_input_tick() -> Option<u32> { crate::launcher::player_input_tick() }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RecoveryFront { Game, Aster, Empty, Other }

#[derive(Clone, Copy, Eq, PartialEq)]
enum RecoveryStep { Wait, Retry, Resume, Stop }

fn recovery_step(elapsed: Duration, input_unchanged: bool, foreground: RecoveryFront, retry_due: bool) -> RecoveryStep {
    if foreground == RecoveryFront::Other { return RecoveryStep::Stop; }
    if !input_unchanged || elapsed >= SETTLE_AFTER_RELEASE {
        return if foreground == RecoveryFront::Aster { RecoveryStep::Resume } else { RecoveryStep::Stop };
    }
    if foreground == RecoveryFront::Game || elapsed < RELEASE_STABLE || !retry_due {
        return RecoveryStep::Wait;
    }
    RecoveryStep::Retry
}

/// Keyboard or mouse input that no pad explains, after the reveal and just before the game lost
/// the front, is the player's own switch; a display-mode change happens with none.
const PLAYER_SWITCH_WINDOW_MS: u32 = 1000;

fn player_switched(now_tick: u32, input: Option<u32>, since_release: Duration) -> bool {
    let Some(input) = input.filter(|&tick| tick != 0) else { return false };
    let age = now_tick.wrapping_sub(input);
    age <= PLAYER_SWITCH_WINDOW_MS && u128::from(age) <= since_release.as_millis()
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
    Some(crate::launcher::focus_window_firmly(surface.hwnd))
}

/// How long after the reveal Aster keeps handing the front back to the game.
const REVEAL_GUARD: Duration = Duration::from_secs(90);
const REVEAL_GUARD_TRIES: u32 = 8;

// A dashboard opened directly in main has no native Presentation. Even a
// short-lived panel request ends the authority of the current recovery loop.
static PANEL_REQUESTS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn panel_requested() {
    PANEL_REQUESTS.fetch_add(1, Ordering::Release);
}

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
fn keep_game_in_front(id: String, surface: Surface, main: Option<HWND>, serial: u64, launch: Instant, panels: u64) {
    if surface.hosted() { return; }
    let Some(main) = main.map(|hwnd| hwnd as isize) else { return };
    let (pid, birth) = (surface.game, surface.birth);
    let first = ForegroundOwner { hwnd: surface.hwnd as isize, thread: surface.thread, pid, birth };
    std::thread::spawn(move || {
        let main = main as HWND;
        let start = Instant::now();
        let panel_intervened = || crate::guide::panel_pending() || PANEL_REQUESTS.load(Ordering::Acquire) != panels;
        let mut renderer = first;
        let mut last_try: Option<Instant> = None;
        let mut tries = 0;
        let mut input = launch_input_tick();
        let mut replaced = false;
        while start.elapsed() < REVEAL_GUARD && tries < REVEAL_GUARD_TRIES {
            std::thread::sleep(Duration::from_millis(150));
            // The Home button opened Aster's panel or switcher: from here on Aster in front is the player's choice.
            if panel_intervened() || SERIAL.load(Ordering::Relaxed) != serial.wrapping_add(1)
                || live_process_creation(pid) != Some(birth) { return; }
            if unsafe { IsWindow(renderer.hwnd as HWND) } == 0 {
                // A renderer can be recreated. The first top-level window of
                // its process can instead be a splash or a secondary window.
                let Some(next) = observed_replacement(launch, first) else { continue };
                renderer = next;
                replaced = true;
            }
            let window = renderer.hwnd as HWND;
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
            // A panel can open while the window and desktop probes run.
            // Never use a stale decision to bring a game above the new panel.
            if (replaced && observed_replacement(launch, first) != Some(renderer))
                || ForegroundOwner::read(window) != Some(renderer)
                || unsafe { IsWindowVisible(window) == 0 || IsWindowEnabled(window) == 0 }
                || !reveal_focus_current(serial, SERIAL.load(Ordering::Relaxed), input, launch_input_tick(),
                    panel_intervened(), unsafe { GetForegroundWindow() } == front) { return; }
            last_try = Some(Instant::now());
            tries += 1;
            let accepted = crate::launcher::focus_window_firmly(window);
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

fn observed_replacement(launch: Instant, first: ForegroundOwner) -> Option<ForegroundOwner> {
    let output = OUTPUT_GAME.try_lock().ok()?;
    let game = output.as_ref().filter(|g| g.launch == launch && g.game == first.pid && g.birth == first.birth)?;
    let next = game.replacement()?;
    Some(ForegroundOwner { hwnd: next.hwnd as isize, thread: next.thread, pid: next.game, birth: next.birth })
}

fn reveal_focus_current(serial: u64, next_serial: u64, input: Option<u32>, current_input: Option<u32>,
    panel: bool, same_front: bool) -> bool {
    !panel && same_front && input.is_some() && input == current_input && next_serial == serial.wrapping_add(1)
}

#[test]
fn reveal_recovery_yields_to_a_reopened_dashboard_or_new_launch() {
    assert!(reveal_focus_current(8, 9, Some(21), Some(21), false, true));
    assert!(!reveal_focus_current(8, 9, Some(21), Some(21), true, true));
    assert!(!reveal_focus_current(8, 9, Some(21), Some(21), false, false));
    assert!(!reveal_focus_current(8, 9, Some(21), Some(22), false, true));
    assert!(!reveal_focus_current(8, 9, None, None, false, true));
    assert!(!reveal_focus_current(8, 10, Some(21), Some(21), false, true));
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

fn direct_playstation_launch(platform: &str, path: &str, args: &[String], rom: &str, image: &str) -> bool {
    use std::path::Path;
    if !Path::new(path).is_absolute() || !Path::new(rom).is_absolute() || normalize_path(path) != normalize_path(image) {
        return false;
    }
    match platform {
        "ps3" if file_name(path).eq_ignore_ascii_case("rpcs3.exe") => {
            let Some((boot, options)) = args.split_last() else { return false; };
            normalize_path(boot) == normalize_path(rom)
                && options.iter().all(|arg| matches!(arg.as_str(), "--fullscreen" | "--no-gui"))
        }
        "vita" if file_name(path).eq_ignore_ascii_case("Vita3K.exe") => {
            let [config, file, frontend, sdl, fullscreen, keep, content @ ..] = args else { return false; };
            if config != "-c" || !Path::new(file).is_absolute() || frontend != "--frontend" || sdl != "sdl"
                || fullscreen != "-F" || keep != "--keep-config" { return false; }
            match content {
                [run, id] => run == "-r" && crate::vita3k_trophies::valid_title(id),
                [source] => normalize_path(source) == normalize_path(rom)
                    || file_name(rom).eq_ignore_ascii_case("eboot.bin") && Path::new(rom).parent()
                        .and_then(Path::to_str).is_some_and(|dir| normalize_path(dir) == normalize_path(source)),
                _ => false,
            }
        }
        _ => false,
    }
}

const LAUNCHER_EXIT_GRACE: Duration = Duration::from_millis(1000);
/// How long the black layer waits for a launcher's next page before it fades to the finestra d'avvio.
const PAGE_GRACE: Duration = Duration::from_millis(250);

/// Whether the screen after a launcher's window goes back to the finestra d'avvio: nothing in front, Aster in
/// front, or the launch still covering what is there. Another program in front is the player's own choice.
fn page_leads_back(nothing_in_front: bool, aster_in_front: bool, covering: bool) -> bool {
    nothing_in_front || aster_in_front || covering
}

#[test]
fn the_black_layer_fades_to_the_launch_screen_and_never_over_another_program() {
    assert!(page_leads_back(true, false, false), "Windows has not chosen the next window yet");
    assert!(page_leads_back(false, true, false));
    assert!(page_leads_back(false, false, true), "the game's first window under the launch screen");
    assert!(!page_leads_back(false, false, false), "a browser the launcher opened");
}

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
    own_process_alive(target, |_| false)
        // The install folder compared by real path (short names, casing), helpers left out.
        || target.dir.as_deref().is_some_and(|dir| crate::game_process::find_game_process(std::path::Path::new(dir)).is_some())
}

fn own_process_alive(target: &Target, skip: impl Fn(&str) -> bool) -> bool {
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
    pids.into_iter().any(|pid| exe_of(pid).is_some_and(|exe| !skip(&exe) && target.identity(pid, &exe).is_some()))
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
        let held = guard.held.clone();
        // Something was open for the player, or a download was under way, at the last look.
        let mut client_waits = false;
        let start = Instant::now();
        let mut stable: Option<(Surface, Instant)> = None;
        let diagnostic = crate::diagnostics::launch_timeline::Clock::new(serial, guard.requested_at);
        use crate::diagnostics::launch_timeline::Kind as LaunchEvent;
        if let Some(partner) = target.linked.partner() { diagnostic.partner(partner); }
        let mut saw_steam_modal = false;
        let mut surface_changes = 0u8;
        let mut positioned = None;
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
        let playstation = target.child.and_then(|(pid, birth)| {
            if !target.emulator || !matches!(game.emulation_platform.as_deref(), Some("ps3" | "vita"))
                || target.dispatched_client.is_some() || !same_direct_child(direct_child, target.child, guard.started_at) {
                return None;
            }
            let Launch::Exe { path, args, .. } = &game.launch else { return None; };
            let process = Process::waitable(pid)?;
            (process.created() == Some(birth) && direct_playstation_launch(game.emulation_platform.as_deref()?,
                path, args, game.emulated_title_path.as_deref()?, &process.image()?)).then_some(process)
        });
        let mut exit_search_at = expected_exit_surface.as_ref().map(|_| start + BACKGROUND_POLL);
        let mut exit_surface = None;
        let direct_emulator = expected_exit_surface.as_ref().and(target.child).and_then(|(pid, birth)| {
            Process::waitable(pid).filter(|process| process.created() == Some(birth))
        });
        let mut last_focus_retry = None;
        let mut hosted_requests = 0u32;
        // Retries from the UI thread after Windows refused the game window the plain request.
        let ui_focus_retries = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let mut foreground_wait_since = None;
        let mut resume_recovery = false;
        let mut logged_background_game = None;
        let mut windowed_reported = false;
        let mut configuration_search_at = start;
        let mut configuration: Option<ConfigurationWindow> = None;
        let mut ea_licence = (!target.emulator).then(|| ea_licence::Watch::new(&game)).flatten();
        // The latest launcher page the player could use. Its first appearance ends the launch scene.
        let mut launcher_page: Option<ConfigurationWindow> = None;
        let mut launcher_gone_since: Option<Instant> = None;
        let mut setup_screen = presentation::Screen::default();
        let mut projected_source = None;
        let mut projection_input = ProjectionInput { app: &app, serial, sent: None };
        let mut presented_setup = None;
        // Steam's own window in front of the launch scene for the player, and when it was last focused.
        let mut shown_steam: Option<(isize, Instant)> = None;
        // The black layer under a Steam question the player answers (prompt_backdrop.rs), and since when
        // Aster has been reading that question itself instead.
        let mut backdrop: Option<prompt_backdrop::Backdrop> = None;
        let mut backdrop_covered_since: Option<Instant> = None;
        // The same black layer under a launcher, a configurator or any other window that is not the game
        // (Andrea, 21 Dec), and since when that window has been gone.
        let mut page_black: Option<prompt_backdrop::Backdrop> = None;
        let mut page_gone_since: Option<Instant> = None;
        let mut fitted_setup = None;
        // Since when the page is being brought in front, the last request and how many were repeated.
        let mut focus_attempt: Option<(Instant, Instant, u32)> = None;
        let mut windowed_game = None;
        let mut handoff_since = start;
        let mut fade_start = None;
        let mut unseen_retail_since = None;
        let mut minimized = Minimized::default();
        // The game's window last seen in front, and the keyboard and mouse as they were then.
        let mut last_game: Option<(HWND, Option<u32>)> = None;
        let mut connect_front = ConnectFront::default();
        let mut own_front = OwnFront::default();
        let mut layer_refused = false;
        // What the game shows, with Aster Vision on for it: the launch window goes by that, not by the clock.
        let mut sight = sight::Sight::default();
        // The window the launch window waits for, and since when: not started over by what the game does to its frame.
        let mut first_seen: Option<((HWND, u32, u64), Instant)> = None;
        // Since when this window shows its picture in front, and the game the player has been given.
        let mut seen_since: Option<((HWND, u32, u64), Instant)> = None;
        let mut entered: Option<Surface> = None;
        // Since when this window is as large as the screen: the time it was a small splash is not the game's.
        let mut filled: Option<((HWND, u32, u64), Instant)> = None;
        let mut limit_told = false;
        let mut lowered_for_panel = false;
        let mut under_panel: Option<(HWND, bool)> = None;
        let mut last_pass = Instant::now();
        let mut fullscreen_reveal = None;
        let mut revealed_renderer: Option<(ForegroundOwner, RendererSignature)> = None;
        let mut release_loss_logged = false;
        let mut resize_requested = None;
        // When a local game's window was first asked to go borderless: one that refuses keeps its window.
        let mut borderless_first_asked: Option<(HWND, Instant)> = None;
        let mut borderless_reported: Option<HWND> = None;
        let mut resize_retry = Duration::from_millis(800);
        let mut transition_window = None;
        let mut transition_attempt = None;
        let steam = game.source == "steam";
        let ea_bridge = steam && target.linked.partner() == Some(crate::diagnostics::launch_timeline::Partner::Ea);
        let mut watch_steam_status = steam && guard.main_was_foreground && !target.emulator
            && (uses_ubisoft(&game) || target.linked.has_client());
        let mut steam_status = None;
        let mut status_check: Option<(Instant, crate::launcher::launch_windows::SteamStatus)> = None;
        let mut last_client_activity = start;
        let mut last_launch_evidence = start;
        let mut next_process_check = start;
        let mut game_process_present = false;
        let mut confirmed_store_process = None;
        let mut early_renderer: Option<(isize, u64, Process)> = None;
        let mut transferring = false;
        let mut last_checked: Option<Instant> = None;
        let mut last_front = std::ptr::null_mut();
        let mut panel_claim = PanelClaim::default();
        let mut library_in_front = false;
        let mut steam_input = false;
        let mut steam_question = None;
        let mut license_task = None;
        // Item 78: Aster's licence reader owns the answer until it replies.
        let mut license_pending = false;
        let mut license_resumed = false;
        let mut license_restarts = 0u8;
        let mut license_focus = crate::steam_update_client::SteamFocus::default();
        let (license_tx, license_rx) = std::sync::mpsc::channel();
        let mut steam_front = false;
        let mut background_prompt = None;
        let mut frame = crate::steam_dialog_frame::Frame::new(&app, &game.id, game.catalog_title(), serial);
        let xenia = matches!(expected_exit_surface, Some(EmulatorExitSurface::Xenia))
            && matches!(&game.launch, Launch::Exe { path, .. }
                if crate::emulators::managed_emulator(std::path::Path::new(path), "xenia", "xenia_canary.exe", ".aster-package"));
        let mut xenia_frame = crate::xenia_prompt::Frame::new(&app, &game.id, serial);
        let mut released: Option<(Surface, Instant, bool)> = None;
        let mut emulator_revealed = false;
        let mut reveal_retry_ends: Option<Instant> = None;
        let mut last_refocus: Option<Instant> = None;
        let mut player_left = false;
        let mut partner_checked = None;
        let mut partner_renderer = None;
        let mut partner_scan_at = start;
        let mut first_reveal = None;
        let mut first_restore_attempted = false;
        let mut interrupted_reveal: Option<(Surface, Instant, u32)> = None;
        let mut minimized_after_reveal: Option<(Surface, Option<u32>, u32, Option<Instant>)> = None;

        loop {
            let Some(show_cover) = active(serial) else { return };
            held.beat();
            let over = held.over().is_some();
            if over && (layer.is_some() || page_black.is_some() || backdrop.is_some()) {
                // Its keeper has taken the launch screen away: from here on this launch goes without it.
                layer = None;
                backdrop = None;
                fade_start = None;
                page_black = None;
                if let Some(mut audio) = duck.take() { audio.release(); }
                if show_cover { entered = stable.map(|(surface, _)| surface).filter(|surface| surface.identified && surface.hwnd == unsafe { GetForegroundWindow() }).or(entered); }
                else { resume_recovery = true; }
            }
            if over && !crate::guide::presented() {
                let front = unsafe { GetForegroundWindow() };
                if let Some(main) = main_hwnd.filter(|&main| !front.is_null() && front != main && left_on_top(main)
                    && unsafe { IsWindowVisible(front) != 0 && front != GetShellWindow() }) {
                    unsafe { curtain_below_foreground(main, front); }
                    crate::log::info(&format!("launch {}: Aster's page was left over what is in front, lowered", game.id));
                }
            }
            if layer.is_some() || page_black.is_some() || backdrop.is_some() {
                let front = unsafe { GetForegroundWindow() };
                if held.wants(front) {
                    let game = stable.map(|(surface, _)| surface);
                    let asked = client_waits || configuration.is_some() || steam_question.is_some() || license_pending;
                    held.tell(front, keeper::covered_front(&target, front, main_hwnd, game, &sight, configuration, asked), hold,
                        game.filter(|game| game.identified));
                }
            }
            if !show_cover && steam && frame.awaiting_response() {
                // Back closes Aster's request. Do not send an answer, Escape,
                // WM_CLOSE or any other input to the Steam window underneath.
                frame.release();
                if let Some(mut audio) = duck.take() { audio.release(); }
                drop(layer.take());
                if complete(serial) {
                    crate::launcher::launcher_closed(&app, &game.id, guard.requested_at);
                }
                return;
            }
            let projected = projected_source.is_some_and(|target| setup_screen.ready(target));
            projection_input.update((projected || presentation::black_transition()) && !crate::guide::presented());
            if !show_cover {
                if let Some(mut audio) = duck.take() { audio.release(); }
            }
            // A mode switch may report NULL, the now minimized game, then Aster.
            // Keep the renderer verified at release. A minimized window cannot
            // pass candidate(), which is deliberately for drawable surfaces.
            if let Some((surface, since, input)) = interrupted_reveal {
                let front = unsafe { GetForegroundWindow() };
                // Andrea, 28 Dec (Miles Morales in Gaming Mode): with no other window to go to, Windows leaves the front to a game
                // that has just minimized itself. Taken for the game on the screen, it stayed down until Home was held.
                let role = if front == surface.hwnd && unsafe { IsIconic(surface.hwnd) } != 0 { RecoveryFront::Empty }
                    else if front == surface.hwnd { RecoveryFront::Game }
                    else if Some(front as isize) == guard.main { RecoveryFront::Aster }
                    else if front.is_null() || unsafe { front == GetShellWindow() || front == GetDesktopWindow() } {
                        RecoveryFront::Empty
                    } else { RecoveryFront::Other };
                let owner = ForegroundOwner {
                    hwnd: surface.hwnd as isize, thread: surface.thread, pid: surface.game, birth: surface.birth,
                };
                if show_cover && crate::guide::presented() && ForegroundOwner::read(surface.hwnd) == Some(owner) {
                    if !remember_reveal(serial, true) { return; }
                    interrupted_reveal = None;
                    released = Some((surface, Instant::now(), true));
                    let _ = app.emit("game-curtain-released", &game.id);
                    continue;
                }
                let unchanged = crate::guide::input_without_pad() == Some(input);
                let due = last_refocus.is_none_or(|last| last.elapsed() >= CLIENT_POLL);
                let step = if !show_cover || crate::guide::presented() || !crate::app_controller::input_desktop_matches()
                    || ForegroundOwner::read(surface.hwnd) != Some(owner) {
                    RecoveryStep::Stop
                } else { recovery_step(since.elapsed(), unchanged, role, due) };
                match step {
                    RecoveryStep::Stop => {
                        interrupted_reveal = None;
                        crate::log::info(&format!("launch display handoff stopped: pid={} front={role:?} input_changed={} minimized={} as_large_as_the_screen={}", surface.game, !unchanged,
                            unsafe { IsIconic(surface.hwnd) != 0 }, candidate(&target, surface.hwnd).is_some_and(|s| s.fullscreen)));
                    }
                    RecoveryStep::Resume => {
                        interrupted_reveal = None;
                        if unsafe { GetForegroundWindow() } == front && !crate::guide::presented()
                            && release_for_resume(serial, surface) {
                            resume_recovery = true;
                            let _ = app.emit_to("main", "game-launch-dismiss", &game.id);
                            crate::log::info(&format!("launch display handoff: pid={} offered Resume input_changed={}", surface.game, !unchanged));
                            continue;
                        }
                    }
                    RecoveryStep::Wait if role == RecoveryFront::Game && foreground_confirmed(surface) => {
                        // Keep the original deadline until the stable-frame check succeeds.
                    }
                    RecoveryStep::Wait | RecoveryStep::Retry => {
                        if step == RecoveryStep::Retry {
                            let minimized = unsafe { IsIconic(surface.hwnd) != 0 };
                            let eligible = if minimized {
                                unsafe { IsWindowVisible(surface.hwnd) != 0 && IsWindowEnabled(surface.hwnd) != 0
                                    && GetWindow(surface.hwnd, GW_OWNER).is_null() }
                            } else {
                                candidate(&target, surface.hwnd).is_some_and(|s| s.identified && s.game == surface.game)
                            };
                            if eligible && may_focus_automatically(serial, false) && !crate::guide::presented()
                                && ForegroundOwner::read(surface.hwnd) == Some(owner)
                                && crate::app_controller::input_desktop_matches()
                                && crate::guide::input_without_pad() == Some(input)
                                && unsafe { GetForegroundWindow() } == front {
                                last_refocus = Some(Instant::now());
                                let requested = crate::launcher::focus_window_firmly(surface.hwnd);
                                crate::log::info(&format!("launch display handoff: pid={} minimized={minimized} requested={requested}", surface.game));
                                crate::diagnostics::record_window_event("renderer-focus-retry");
                            }
                        }
                        std::thread::sleep(Duration::from_millis(32));
                        continue;
                    }
                }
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
                        && (front == surface.hwnd || early_reveal_foreground(front as isize, guard.main,
                            unsafe { GetShellWindow() } as isize, unsafe { GetDesktopWindow() } as isize))
                        && crate::app_controller::input_desktop_matches()
                    {
                        *tries += 1;
                        *last = Some(Instant::now());
                        let accepted = crate::launcher::focus_window_firmly(surface.hwnd);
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
                // Home (including its Waiting and Returning phases) owns the foreground.
                // A renderer yielding to it is not a second launch. Preserve the reveal
                // until Back, then revalidate the window before completing the handoff.
                if crate::guide::presented() && surface.identified
                    && window_process(surface.hwnd) == surface.owner
                    && live_process_creation(surface.game) == Some(surface.birth)
                {
                    if let Some(main) = main_hwnd.filter(|_| front == surface.hwnd && foreground_confirmed(surface)) {
                        if let Some(ticket) = crate::guide::launch_panel_ticket(main as isize) {
                            let renderer = crate::audio_devices::GameProcess { pid: surface.game, created: surface.birth };
                            if panel_claim.due(Instant::now(), front as isize, Some(renderer), ticket.0) {
                                if steam { crate::launcher::observe_pending_renderer(&game.id, guard.requested_at, renderer); }
                                crate::guide::retain_launch_panel(&app, serial, main as isize, front as isize, Some(renderer), ticket);
                            }
                        }
                    } else { panel_claim = PanelClaim::default(); }
                    std::thread::sleep(Duration::from_millis(32));
                    continue;
                }
                // Andrea, 21 Dec: «rispettiamo il gesto esplicito dell'utente». After the reveal, the player's own
                // Alt+Tab, Win key or click away is never undone; a display-mode change, with no input, still is.
                // Minimized, it can still be the one Windows calls in front: there is nothing of it on the screen.
                let down = front != surface.hwnd || unsafe { IsIconic(surface.hwnd) } != 0;
                if show_cover && !player_left && down && !crate::guide::presented() {
                    let input = crate::guide::input_without_pad();
                    if player_switched(unsafe { GetTickCount() }, input, at.elapsed()) {
                        player_left = true;
                        crate::log::info(&format!("launch {}: the player switched away after the reveal (to Aster={}); game kept running, not put back",
                            game.id, main_hwnd == Some(front)));
                    }
                } else if player_left && !down { player_left = false; }
                let aster_in_front = main_hwnd == Some(front);
                let launch_in_front = front != surface.hwnd
                    && main_hwnd.is_some_and(|hwnd| launch_surface(&target, front, hwnd as HWND));
                // Another window of the game's own is in front: it is the game's to choose, and it is followed.
                let another = launch_in_front && !aster_in_front && (own_window(&target, front) || spawned_emulator_window(&target, front));
                // Once in the game the launch screen does not come back: the game is only asked to the front again.
                if !another && !player_left && (aster_in_front || launch_in_front) && show_cover && !crate::guide::presented()
                    && surface.identified && given(Some(surface), target.emulator)
                    && unsafe { IsWindow(surface.hwnd) != 0 && IsWindowVisible(surface.hwnd) != 0 }
                    && Instant::now() < *reveal_retry_ends.get_or_insert_with(|| Instant::now() + Duration::from_secs(15))
                {
                    if last_refocus.is_none_or(|at: Instant| at.elapsed() >= CLIENT_POLL) && may_focus_automatically(serial, false)
                        && crate::app_controller::input_desktop_matches() && unsafe { GetForegroundWindow() } == front
                    {
                        let requested = crate::launcher::focus_window_firmly(surface.hwnd);
                        if last_refocus.is_none() {
                            crate::log::info(&format!("launch {}: the game lost the front after the reveal (to Aster={aster_in_front}), put back requested={requested}",
                                game.id));
                        }
                        last_refocus = Some(Instant::now());
                    }
                    std::thread::sleep(Duration::from_millis(32));
                    continue;
                }
                if !player_left && (aster_in_front || launch_in_front) && show_cover && !crate::guide::presented() {
                    released = None;
                    stable = None;
                    fade_start = None;
                    if aster_in_front && surface.identified && surface.fullscreen && !target.emulator
                        && live_process_creation(surface.game) == Some(surface.birth)
                    {
                        // Retail fullscreen can briefly minimize while Windows switches display modes.
                        // Preserve the reveal across the mode change and verify the replacement window.
                        reveal_retry_ends.get_or_insert_with(|| Instant::now() + Duration::from_secs(10));
                        fullscreen_reveal = Some((surface.hwnd, surface.thread, surface.game, surface.birth));
                        let requested = crate::app_controller::input_desktop_matches()
                            && window_process(surface.hwnd) == surface.owner && crate::launcher::focus_window_firmly(surface.hwnd);
                        crate::log::info(&format!("launch {}: fullscreen focus temporarily lost (game pid {}, restore requested={requested})",
                            game.id, surface.game));
                        continue;
                    }
                    crate::log::info(&format!("launch {}: a launch window returned to the front; waiting for the game again", game.id));
                    fullscreen_reveal = None;
                    reveal_retry_ends = None;
                    if let Some(hwnd) = main_hwnd.filter(|_| configuration.is_none() && !given(entered, target.emulator)) {
                        layer = Layer::show(hwnd, Some(&held));
                    }
                    continue;
                }
                if at.elapsed() < SETTLE_AFTER_RELEASE {
                    std::thread::sleep(Duration::from_millis(32));
                    continue;
                }
                let panels = PANEL_REQUESTS.load(Ordering::Acquire);
                if player_left && live_process_creation(surface.game) != Some(surface.birth) {
                    player_left = false;
                    released = None;
                    stable = None;
                    fade_start = None;
                    continue;
                }
                // In front, where it was, and answering nobody: it is loading, and it is still the game.
                if !player_left && !busy_in_front(surface) && (!foreground_confirmed(surface) || !candidate(&target, surface.hwnd)
                    .is_some_and(|current| (current.fullscreen || crate::launcher::compositor_off(&game.id))
                        && current.game == surface.game && current.birth == surface.birth))
                {
                    // Andrea, 17 Dec (Syndicate): «la finestra del gioco che viene catturata all'inizio dopo la
                    // finestra di avvio non rimane semplicemente lì… È già lì». The game switched the TV's mode
                    // once more right after the reveal and lost the front for a moment; Aster threw the reveal
                    // away and went back to waiting, so the launch screen came back over a game already running.
                    // The same window of the same process is still the game: keep it and put it back in front.
                    if show_cover && surface.identified && !target.emulator && !crate::guide::presented()
                        && (front == surface.hwnd || early_reveal_foreground(front as isize, guard.main,
                            unsafe { GetShellWindow() } as isize, unsafe { GetDesktopWindow() } as isize))
                        && unsafe { IsWindow(surface.hwnd) } != 0
                        && window_process(surface.hwnd) == surface.owner
                        && live_process_creation(surface.game) == Some(surface.birth)
                        && Instant::now() < *reveal_retry_ends.get_or_insert_with(|| Instant::now() + Duration::from_secs(15))
                    {
                        // Minimized, it may be busy with the TV's mode: requests that pile up would arrive after it is back.
                        let pause = if front == surface.hwnd { Duration::from_secs(2) } else { CLIENT_POLL };
                        if down && last_refocus.is_none_or(|at: Instant| at.elapsed() >= pause)
                            && crate::app_controller::input_desktop_matches() && unsafe { GetForegroundWindow() } == front
                        {
                            let requested = crate::launcher::focus_window_firmly(surface.hwnd);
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
                    // The player chose Aster: only the launch's topmost goes, Aster stays in front.
                    if player_left { unsafe { SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, POSITION); } }
                    else { unsafe { curtain_below_foreground(hwnd, surface.hwnd); } }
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
                // A Store game takes the pad only once its window is activated after it is ready.
                if surface.hosted() && surface.identified && !player_left { crate::launcher::reactivate_hosted(surface.hwnd as isize); }
                diagnostic.record(crate::diagnostics::launch_timeline::Kind::WindowReady, Instant::now());
                crate::diagnostics::record_window_event("game-window-ready");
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
                    // URI launches may be associated with the running session
                    // only after the fade. Retry once without delaying reveal.
                    if !game.is_app() && surface.fullscreen
                        && transition_window != Some((surface.hwnd, surface.game, surface.birth)) {
                        suppress_renderer_transition(&target, guard.started_at, surface);
                    }
                    crate::launcher::watch_game_exit(&game.id, guard.requested_at, surface.game, surface.birth);
                    if surface.hosted() && surface.fullscreen && !game.is_app() {
                        crate::launcher::remember_hosted_frame(&game.id, guard.requested_at, surface.hwnd as isize, surface.owner,
                            crate::audio_devices::GameProcess { pid: surface.game, created: surface.birth });
                    }
                }
                if surface.identified && !target.emulator && show_cover && !player_left {
                    keep_game_in_front(game.id.clone(), surface, main_hwnd, serial, guard.requested_at, panels);
                }
                // Arm monitor changes only once launch has actually completed.
                if let Some((owner, signature)) = revealed_renderer {
                    let mut output = OUTPUT_GAME.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(record) = output.as_mut().filter(|g| g.launch == guard.requested_at
                        && g.game == owner.pid && g.owner == owner.pid && g.birth == owner.birth
                        && g.window == owner.hwnd && g.thread == owner.thread) {
                        record.follow = Some((target, signature));
                    }
                }
                return;
            }
            if !emulator_revealed && playstation.as_ref().is_some_and(Process::exited) {
                drop(layer.take());
                if complete(serial) && !resume_recovery {
                    crate::log::info(&format!("launch {}: direct emulator exited after {} ms, dialog shown={}",
                        game.id, start.elapsed().as_millis(), launcher_page.is_some()));
                    if launcher_page.is_some() || first_reveal.is_some() {
                        crate::launcher::launcher_closed(&app, &game.id, guard.requested_at);
                    } else {
                        crate::launcher::window_timeout(&app, &game.id, guard.requested_at);
                    }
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
            // Under this window the game is being taken off its own screen (in_game_turn.rs): nobody else has come in front.
            if crate::in_game_turn::busy() && show_cover && !crate::guide::presented() {
                if let Some(curtain) = layer.as_ref() {
                    let game = stable.as_ref().map(|(surface, _)| surface.hwnd);
                    curtain.keep_above(|above| if game == Some(above) { CurtainOrder::Cover } else { CurtainOrder::Unrelated });
                    std::thread::sleep(Duration::from_millis(8));
                    continue;
                }
            }
            let front = unsafe { GetForegroundWindow() };
            let picked = picked_in_front();
            let vision = crate::in_game::leads(&app, &game.id);
            if guard.main_was_foreground {
                if let Some(windows) = launcher_windows.as_mut() { windows.observe_foreground(front); }
                if !target.emulator && partner_checked != Some(front) {
                    partner_checked = Some(front);
                    partner_renderer = None;
                    target.partner = partner_page(&target, launcher_windows.as_ref(), front);
                    if target.partner.is_some() { crate::diagnostics::record_window_event("partner-window"); }
                }
            }
            // The player can switch away from a DirectX wizard for longer than
            // the launch timeout. Keep watching it without pulling focus back.
            let now = Instant::now();
            if playstation.is_some() {
                let previous = configuration;
                configuration = enabled_modal(front).and_then(|popup| configuration_window(&target, popup))
                    .or_else(|| pending_configuration(previous, front, |hwnd| configuration_window(&target, hwnd)));
                if configuration.is_none() && (previous.is_some() || now >= configuration_search_at) {
                    configuration_search_at = now + BACKGROUND_POLL;
                    configuration = visible_configuration_window(&target);
                }
            } else if !target.emulator {
                let previous = configuration;
                let found = enabled_modal(front).and_then(|hwnd| configuration_window(&target, hwnd))
                    .or_else(|| pending_configuration(previous, front, |hwnd| configuration_window(&target, hwnd)));
                configuration = kept_configuration(found, previous, crate::guide::presented(), live_native_picker);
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
            } else {
                // An emulator has no pages of its own here: only what the player picked.
                configuration = chosen_page(&target);
            }
            // EA's activation window waits behind the launch screen while the EA app renews the licence.
            let licence = ea_licence.as_mut().map(|watch| watch.look(&game.id, configuration.map(|page| (page.pid, page.birth)), now));
            let renewing = matches!(licence, Some(ea_licence::Look::Hold | ea_licence::Look::StartAgain));
            if renewing { configuration = None; }
            if game.source == "battlenet" && !crate::guide::presented() && client_pages::battle_net_wants_the_launch_again(&target) {
                match crate::launcher::start_battle_net_again(&game) {
                    Ok(()) => crate::log::info(&format!("launch {}: Battle.net is up, the game is asked for again", game.id)),
                    Err(reason) => crate::log::warn(&format!("launch {}: Battle.net could not be asked again: {reason}", game.id)),
                }
            }
            if matches!(licence, Some(ea_licence::Look::StartAgain)) {
                let again = match &game.launch {
                    Launch::Uri { .. } if steam => crate::launcher::resume_steam_launch(&game, &guard.steam_options, guard.requested_at),
                    Launch::Uri { uri } => crate::launcher::start_uri_again(uri),
                    _ => Ok(()),
                };
                if let Err(reason) = again { crate::log::warn(&format!("launch {}: the second start failed: {reason}", game.id)); }
            }
            // The partner can leave its library in front even after launching
            // the renderer. Require two stable observations, a fresh game under
            // its own install directory and no activity on the client in between.
            if let Some(page) = target.partner.filter(|_| now >= partner_scan_at && !crate::guide::presented()
                && configuration.is_none_or(|setup| Some(setup) == target.partner)) {
                partner_scan_at = now + CLIENT_POLL;
                let input = launch_input_tick();
                let monitor = unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTONULL) };
                let ready = input.filter(|_| !monitor.is_null() && partner_library(front))
                    .and_then(|_| visible_game(&target, monitor, None)).filter(|surface| surface.identified
                        && surface.game != page.pid && surface.owner == surface.game && surface.birth >= guard.started_at
                        && target.dir.as_ref().is_some_and(|dir| exe_of(surface.game)
                            .is_some_and(|image| normalize_path(&image).starts_with(dir.as_str()))));
                let key = ready.map(|surface| (surface, input));
                if key != partner_renderer.map(|(key, _)| key) {
                    partner_renderer = key.map(|key| (key, now));
                } else if let Some(((surface, _), since)) = partner_renderer {
                    if now.saturating_duration_since(since) >= WINDOWED_STABLE
                        && !resume_recovery && active(serial) == Some(true)
                        && crate::app_controller::input_desktop_matches() && !crate::guide::presented()
                        && candidate(&target, surface.hwnd) == Some(surface)
                        && live_process_creation(page.pid) == Some(page.birth)
                        && partner_library(front) && launch_input_tick() == input && unsafe { GetForegroundWindow() } == front {
                        let requested = crate::launcher::focus_window(surface.hwnd);
                        crate::log::info(&format!("partner library to game: pid={} requested={requested}", surface.game));
                        diagnostic.record(LaunchEvent::PartnerHandoffRequested, Instant::now());
                        partner_renderer = None;
                    }
                }
            }
            if handoff_expired(&mut handoff_since, now, configuration.is_some() || renewing) {
                diagnostic.record(LaunchEvent::HandoffTimeout, now);
                break;
            }
            if configuration.is_some() { reveal_retry_ends = None; }
            if let Some(request) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|request| request.serial == serial) {
                if request.configuration != configuration && configuration.is_some() && layer.is_some() && show_cover {
                    TRANSITION.store(serial, Ordering::Release);
                }
                request.configuration = configuration;
            }
            let poll = if steam && now - start < Duration::from_secs(5) && license_task.is_none() {
                Duration::from_millis(55)
            } else { CLIENT_POLL };
            if steam && (front != last_front || last_checked.is_none_or(|last| last.elapsed() >= poll)) {
                last_front = front;
                last_checked = Some(Instant::now());
                steam_front = steam_window(front);
                // A question can live in the Library, in a separate popup, or
                // behind Aster. Keep matching its AppID even after focus returns.
                let question = guard.steam_license.as_mut().and_then(steam_license::Watch::question);
                // Aster answers a plain Steam notice by itself only while Steam's log has this launch at its notices.
                frame.steam_at_notices(guard.steam_license.as_mut().is_some_and(steam_license::Watch::at_notices));
                frame.steam_asks_options(question == Some(steam_license::Question::LaunchOptions));
                if question != steam_question {
                    if let Some(prompt) = question {
                        use steam_license::Question;
                        diagnostic.record(match prompt {
                            Question::License => LaunchEvent::SteamLicense,
                            Question::ProductKey => LaunchEvent::SteamProductKey,
                            Question::LaunchOptions | Question::Notice => LaunchEvent::SteamOptions,
                        }, Instant::now());
                    }
                    let kept = matches!(question, Some(steam_license::Question::Notice | steam_license::Question::LaunchOptions)) && frame.with_the_player();
                    if !kept { frame.release(); }
                    steam_question = question;
                    crate::log::info(&format!("launch {}: Steam question {question:?}, its window stays with the player={kept}", game.id));
                }
                library_in_front = steam_front && steam_question.is_none() && passive_steam_window(front);
                let progress = if library_in_front && show_cover && layer.is_some() && configuration.is_none()
                    && guard.main_was_foreground && license_task.is_none() && !frame.awaiting_response() {
                    ForegroundOwner::read(front).map(|owner| (owner, now))
                } else { None };
                if let Some(request) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|r| r.serial == serial) {
                    request.steam_progress = progress;
                }
                if watch_steam_status && library_in_front && show_cover && layer.is_some() && launcher_page.is_none()
                    && steam_status.is_none() && !crate::guide::presented() {
                    steam_status = launcher_windows.as_ref().and_then(|windows| windows.steam_status(front));
                }
                steam_input = show_cover && steam_front && !library_in_front;
                background_prompt = if show_cover && !steam_input && main_hwnd == Some(front)
                    && !matches!(steam_question, Some(steam_license::Question::License | steam_license::Question::ProductKey)) {
                    crate::steam_dialog_frame::find_background_launch_prompt(game.catalog_title(), serial)
                } else { None };
                transferring = crate::install::active().iter().any(|job| transfer_keeps_cover(&game.id, job));
            }
            let now = Instant::now();
            if reveal_retry_ends.is_some_and(|deadline| now >= deadline) { break; }
            // A setup is never a renderer, even a maximized setup inside the game's directory.
            let foreground = configuration.is_none().then(|| candidate(&target, front)).flatten();
            let guide_open = crate::guide::presented();
            if let Some(s) = foreground.filter(|s| steam && !game.is_app() && s.fullscreen && s.identified
                && early_renderer.as_ref().is_none_or(|(hwnd, birth, _)| (*hwnd, *birth) != (s.hwnd as isize, s.birth))) {
                if let Some(process) = Process::waitable(s.game).filter(|p| p.created() == Some(s.birth)
                    && p.image().is_some_and(|exe| dedicated_renderer(&target, guard.started_at, s, &exe))
                    && foreground_confirmed(s)) {
                    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(r) = active.as_mut().filter(|r| r.serial == serial && !r.revealed && r.resume_released.is_none()) {
                        r.foreground.steam = Some(EarlySteam { renderer: s.hwnd as isize, tick: unsafe { GetTickCount() },
                            input: launch_input_tick(), successor: None, ended: None });
                        early_renderer = Some((s.hwnd as isize, s.birth, process));
                    }
                }
            }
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
            // Only another program in front ends the handoff to the emulator. Home and the Control Center are
            // Aster's own windows: while they are open the handoff waits (activate checks the panel), and once
            // they close the game still gets the screen, as a console returns to the game.
            if target.emulator && (!handoff_survives_front(main_hwnd == Some(front),
                !front.is_null() && window_process(front) == std::process::id(), direct_renderer_in_front)
                || !show_cover && hold_ms.is_some()) {
                emulator_handoff = false;
            }
            if let Ok((task, next)) = license_rx.try_recv() {
                use crate::steam_update_client::licenses::Next;
                if Some(task) == license_task { license_pending = false; }
                let mut next = next;
                let mut restarted = false;
                if Some(task) == license_task && matches!(next, Next::Start) && active(serial) == Some(true) {
                    // The Steam action that met the agreement is gone, or dead behind its window.
                    // Resume only the same Aster launch, with its original arguments.
                    next = if steam_app_running(&game.id) == Some(true) || game_process_alive(&target) {
                        frame.release();
                        Next::Continues
                    } else if license_restarts >= 3 {
                        Next::Failed("Steam launch is already active".to_owned())
                    } else {
                        license_restarts += 1;
                        license_resumed = true;
                        restarted = true;
                        guard.steam_license = steam_license::Watch::capture(&game.id);
                        steam_question = None;
                        last_checked = None;
                        frame.release();
                        // Steam's library came forward with its question: out of the way before the game.
                        if steam_window(front) && passive_steam_window(front) {
                            unsafe { ShowWindowAsync(front, windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWMINNOACTIVE); }
                            if let Some(main) = main_hwnd { crate::launcher::focus_window(main); }
                        }
                        match crate::launcher::resume_steam_launch(&game, &guard.steam_options, guard.requested_at) {
                            Ok(()) => { crate::log::info(&format!("launch {}: started again after the agreement", game.id)); Next::Continues }
                            Err(reason) => Next::Failed(reason),
                        }
                    };
                }
                // Said refused while the game is in fact starting: the launch goes on.
                if Some(task) == license_task && matches!(next, Next::Declined)
                    && (steam_app_running(&game.id) == Some(true) || game_process_alive(&target)) {
                    next = Next::Continues;
                }
                if Some(task) == license_task && matches!(next, Next::Declined | Next::Failed(_)) && active(serial) == Some(true) {
                    // Refused: Steam's library, in front after its question, steps aside and Aster is back.
                    if steam_window(front) && passive_steam_window(front) {
                        unsafe { ShowWindowAsync(front, windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWMINNOACTIVE); }
                        if let Some(main) = main_hwnd { crate::launcher::focus_window(main); }
                    }
                    let failed = matches!(next, Next::Failed(_));
                    if let Next::Failed(reason) = &next { crate::log::info(&format!("Steam launch stopped at its agreement: {reason}")); }
                    frame.release();
                    drop(layer.take());
                    if let Some(mut audio) = duck.take() { audio.release(); }
                    if complete(serial) {
                        crate::launcher::launcher_closed(&app, &game.id, guard.requested_at);
                        if failed { let _ = app.emit_to("main", "steam-license-error", &game.id); }
                    }
                    return;
                }
                // The agreement's task is over: the launch started again is followed like any other,
                // so a game that closes at once gives the screen back to Aster.
                if restarted { license_task = None; license_pending = false; }
            }
            use crate::steam_dialog_frame::Mode;
            // Recover only after Steam has relinquished the verified launch
            // action. The native dialog can disappear before the reader opens.
            if steam && steam_front && license_task.is_some() && show_cover && !guide_open
                && steam_question == Some(steam_license::Question::License)
                && crate::steam_update_client::licenses::reading() {
                if let Some(hwnd) = main_hwnd { license_focus.recover(hwnd, front); }
            }
            let prompt = if steam && show_cover && !guide_open && configuration.is_none() && (steam_input || main_hwnd == Some(front)) {
                let client = steam_front.then_some(front);
                match steam_question {
                    // An agreement is Steam's to show (Andrea, 24 Dec): its own window comes in front and the
                    // player answers there with the pad. Accepted, the game starts; refused, the launch ends.
                    Some(steam_license::Question::License) => {
                        if let Some(watch) = guard.steam_license.as_mut() {
                            if let (Ok(appid), Some(task)) = (game.source_id.parse::<u32>(), watch.current_license()) {
                                if license_task != Some(task) {
                                    license_task = Some(task);
                                    license_pending = true;
                                    let pending = PendingLicense { serial, task, watch: watch.clone() };
                                    let (app, reply) = (app.clone(), license_tx.clone());
                                    tauri::async_runtime::spawn(async move {
                                        let next = crate::steam_update_client::licenses::follow_steam(app, appid, pending).await;
                                        let _ = reply.send((task, next));
                                    });
                                }
                            }
                        }
                        // Its window is looked for when it did not come in front by itself.
                        frame.block(crate::steam_dialog_frame::question_window(client), false)
                    },
                    // Steam says it waits and its window didn't come in front by itself: it is looked for,
                    // whatever its title, so the question is never left behind the launch scene.
                    Some(steam_license::Question::ProductKey) => frame.block(crate::steam_dialog_frame::question_window(client), false),
                    Some(steam_license::Question::LaunchOptions) if client.is_none() && background_prompt.is_none()
                        && frame.without_window() => match crate::steam_dialog_frame::question_window(None) {
                        Some(window) => frame.advance(Some(window)),
                        None => frame.block(None, false),
                    },
                    // Steam's notice can open behind the launch scene with any title: take Steam's
                    // front window, so the notice is answered or brought in front.
                    Some(steam_license::Question::Notice) => frame.advance(steam_input.then_some(front).or(background_prompt)
                        .or_else(crate::steam_dialog_frame::front_steam_window)),
                    _ => frame.advance(steam_input.then_some(front).or(background_prompt)),
                }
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
                if steam && !saw_steam_modal && prompt.holds() {
                    saw_steam_modal = true;
                    diagnostic.record(LaunchEvent::SteamModalCovered, Instant::now());
                }
                if let Some(curtain) = layer.as_ref() { curtain.steam_modal(matches!(prompt, Mode::Covered(_))); }
            }
            // The black layer stays only while Steam's question is open: shown to the player, or for a moment
            // while Aster reads it again. Then it fades back to the finestra d'avvio beneath it.
            match prompt {
                Mode::Shown(_) => backdrop_covered_since = None,
                Mode::Covered(_) if backdrop.is_some() => {
                    let since = *backdrop_covered_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= Duration::from_millis(1500) { backdrop = None; backdrop_covered_since = None; }
                }
                _ => { backdrop = None; backdrop_covered_since = None; }
            }
            if let Some((_, status)) = status_check.take_if(|(sent, _)| sent.elapsed() >= Duration::from_millis(300)) {
                status.verify();
            }
            let presentation = configuration.filter(|_| !crate::guide::covers_screen()).map(|setup| (setup, front));
            let dialog_in_front = presentation.filter(|(setup,front)| setup.handle == *front as isize).map(|(setup,_)| setup);
            if dialog_in_front.is_none() { setup_screen.update(serial, None, false); }
            if let Some((setup, _)) = presentation {
                let dialog = setup.handle as HWND;
                // A page that came while a panel was open: the launch screen had been lowered, and a page is only brought
                // in front from it. Without this, closing the panel left Aster over a sign-in for good.
                if lowered_for_panel && layer.is_none() && launcher_page.is_none() && show_cover && !guide_open
                    && main_hwnd == Some(front) && !chosen_by_player(dialog) && !given(entered, target.emulator) {
                    layer = Layer::show(front, Some(&held));
                    if layer.is_some() { (lowered_for_panel, under_panel, presented_setup) = (false, None, None); }
                }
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
                        if layer.is_none() && launcher_page.is_none() && !chosen_by_player(dialog) && !given(entered, target.emulator) {
                            layer = Layer::show(main, Some(&held));
                        }
                        if let Some(curtain) = layer.as_ref() {
                            curtain.keep_above(|above| {
                                if above == dialog { CurtainOrder::Cover }
                                else if unsafe { IsWindowVisible(above) } != 0 { CurtainOrder::LeaveAbove }
                                else { CurtainOrder::Unrelated }
                            });
                        }
                    }
                }
                // Ask once, while the first partner page is in front, before
                // releasing the launch layer. Never reactivate either window.
                if watch_steam_status && changed && launcher_page.is_none() && dialog_in_front.is_some() {
                    watch_steam_status = false;
                    status_check = steam_status.take().filter(|status| {
                        steam_question.is_none() && license_task.is_none() && !steam_front && !guide_open
                            && status.minimize_behind(dialog, || accepts_steam_prompt(serial)
                                && guard.pad_free_input_at_start.is_some_and(|tick| crate::guide::input_without_pad() == Some(tick))
                                && window_process(dialog) == setup.pid && live_process_creation(setup.pid) == Some(setup.birth)
                                && unsafe { IsWindowEnabled(dialog) != 0 })
                    }).map(|status| (Instant::now(), status));
                }
                // Steam's library, back in front after its own question, holds the page back as Aster's window does
                // (Assassin's Creed Revelations, 23 Dec: Ubisoft Connect stayed behind it for two minutes).
                let at_home = main_hwnd == Some(front) || library_in_front;
                let transitioning = layer.is_some() && show_cover && (front == dialog || modal || at_home);
                if changed {
                    focus_attempt = (modal || (transitioning && at_home)).then_some((now, now, 0));
                } else if front == dialog { focus_attempt = None; }
                let retry = focus_attempt.is_some_and(|(_, last, repeated)| page_focus_due(repeated, now.saturating_duration_since(last)));
                if (changed || retry) && (front == dialog || modal || (transitioning && at_home))
                    && unsafe { GetForegroundWindow() } == front && crate::app_controller::input_desktop_matches()
                    && configuration_window(&target, dialog) == Some(setup) {
                    if front == dialog && fitted_setup != Some(setup) {
                        fitted_setup = Some(setup);
                        // On the black layer the window keeps its size, centred by the layer itself.
                        if !(show_cover && main_hwnd.is_some_and(|main| prompt_backdrop::fits_beside(main, dialog))) {
                            present_configuration(dialog, setup.pid);
                        }
                    } else if (modal || at_home) && unsafe { IsWindowEnabled(dialog) != 0 } {
                        let repeated = focus_attempt.as_mut().filter(|_| retry).map_or(0, |(_, last, repeated)| { *last = now; *repeated += 1; *repeated });
                        // Windows can accept a request and still leave the page behind (Mafia III, 23 Dec).
                        if repeated > 1 {
                            crate::log::info(&format!("launch {}: launcher page still behind, asked again attempt={repeated}", game.id));
                            crate::launcher::focus_window_firmly(dialog);
                        } else { crate::launcher::focus_window(dialog); }
                    }
                }
                // Do not uncover the disabled owner or the Home underneath during
                // the launch animation. Release only after the new page is opaque.
                let waiting = transitioning && (guard.minimum_until.is_some_and(|end| now < end)
                    || ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
                        .is_some_and(|r| r.serial == serial && r.sound_until.is_some_and(|end| now < end)));
                let switching = transitioning && front != dialog && (unsafe { GetForegroundWindow() == dialog }
                    || focus_attempt.is_some_and(|(start, _, repeated)| now.saturating_duration_since(start) < Duration::from_millis(320)
                        || at_home && repeated < PAGE_FOCUS_REPEATS && now.saturating_duration_since(start) < Duration::from_secs(10)));
                let blending = !waiting && dialog_in_front.is_some()
                    && setup_screen.update(serial, dialog_in_front, transitioning);
                if dialog_in_front.is_some() && setup_screen.ready(setup) {
                    projected_source = Some(setup);
                    projection_input.update(!crate::guide::presented());
                }
                // The first page the player can use ends the launch sound for good.
                // Focus and the later handoff to the game keep their own rules.
                if dialog_in_front.is_some() && (setup_screen.ready(setup) || layer.is_none())
                    && !crate::guide::presented() && unsafe { IsWindowEnabled(dialog) != 0 } {
                    if launcher_page.is_none() {
                        if let Some(mut audio) = duck.take() { audio.release(); }
                        // The finestra d'avvio stays under the launcher, silent: it comes back when the player
                        // presses Play and covers the wait for the game.
                        if let Some(request) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|r| r.serial == serial) {
                            request.sound_until = None;
                        }
                        let _ = app.emit_to("main", "game-launch-page", &game.id);
                        crate::log::info(&format!("launch {}: launcher page in use, launch sound ended pid={}", game.id, setup.pid));
                    }
                    if launcher_page.is_none() { diagnostic.record(LaunchEvent::LauncherPage, Instant::now()); }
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
                    page_gone_since = None;
                    let same_screen = main_hwnd.filter(|&main| show_cover && !guide_open && unsafe {
                        let monitor = MonitorFromWindow(main, MONITOR_DEFAULTTONULL);
                        !monitor.is_null() && MonitorFromWindow(dialog, MONITOR_DEFAULTTONULL) == monitor
                    });
                    if let Some(main) = same_screen.filter(|_| dialog_in_front.is_some() || modal) {
                        if page_black.is_none() && !over { page_black = prompt_backdrop::Backdrop::show(main, serial, "a launcher window"); }
                        if let Some(black) = page_black.as_mut() {
                            if native_configuration_window(dialog) { black.under(dialog); } else { black.present(dialog); }
                        }
                    } else if let Some(black) = page_black.take() {
                        // The player is somewhere else, or opened the Control Center.
                        black.leave();
                    }
                    layer = None;
                    if changed && front == dialog && show_cover {
                        if let Some(main) = main_hwnd.filter(|&main| unsafe {
                            let monitor = MonitorFromWindow(main, MONITOR_DEFAULTTONULL);
                            !monitor.is_null() && MonitorFromWindow(dialog, MONITOR_DEFAULTTONULL) == monitor
                        }) {
                            // Under the black layer when there is one, so its fade shows the finestra d'avvio.
                            let above = page_black.as_ref().map_or(dialog, |black| black.handle());
                            unsafe { curtain_below_foreground(main, above); }
                        }
                    }
                }
            } else if let Mode::Covered(dialog) = prompt {
                if let Some(hwnd) = main_hwnd {
                    if layer.is_none() && !given(entered, target.emulator) { layer = Layer::show(hwnd, Some(&held)); }
                    if let Some(curtain) = layer.as_ref() {
                        curtain.steam_modal(true);
                        curtain.keep_above(|above| {
                            if above == dialog || steam_window(above) && (steam || passive_steam_window(above)) {
                                CurtainOrder::Cover
                            } else if interactive_window(above) {
                                CurtainOrder::LeaveAbove
                            } else {
                                CurtainOrder::Unrelated
                            }
                        });
                        // A black layer still up from the question the player saw stays above the launch screen.
                        if let Some(black) = backdrop.as_mut() { black.cover(); }
                        if !(steam && steam_question == Some(steam_license::Question::License))
                            && (front == dialog || steam && steam_front) {
                            crate::launcher::focus_window(hwnd);
                        }
                    }
                }
            } else if let Mode::Shown(dialog) = prompt {
                // Steam asked something Aster can't answer for the player: its window goes in front,
                // centred over a black layer of Aster's, focused, and the controller drives it
                // (steam_dialog_frame, prompt_backdrop). The finestra d'avvio stays up beneath the black
                // layer the whole time, so a game window that opens meanwhile is never seen, and the launch
                // goes on with the usual fade once the question closes.
                if let Some(main) = main_hwnd.filter(|_| !dialog.is_null()) {
                    if layer.is_none() && !given(entered, target.emulator) { layer = Layer::show(main, Some(&held)); }
                    if let Some(curtain) = layer.as_ref() { curtain.steam_modal(false); }
                    if layer.is_some() && backdrop.is_none() { backdrop = prompt_backdrop::Backdrop::show(main, serial, "Steam's question"); }
                    let new_window = shown_steam.is_none_or(|(hwnd, _)| hwnd != dialog as isize);
                    // Back to Aster's scene (or its black layer) with the question still open: Steam's window again.
                    let lost = front == main || backdrop.as_ref().is_some_and(|black| front == black.handle());
                    let due = shown_steam.is_none_or(|(_, at)| at.elapsed() >= Duration::from_secs(1));
                    if let Some(black) = backdrop.as_mut() {
                        black.present(dialog);
                        black.wake(dialog);
                    } else if new_window || lost && due {
                        // Without the black layer, the old way: Aster's window just below Steam's.
                        layer = None;
                        unsafe { curtain_below_foreground(main, dialog); }
                    }
                    if new_window || lost && due {
                        crate::launcher::focus_window(dialog);
                        shown_steam = Some((dialog as isize, Instant::now()));
                    }
                }
            } else if guide_open && layer.is_some() {
                crate::log::info(&format!("launch {}: a panel is open, the launch screen is lowered", game.id));
                // What is in front after a panel may be the player's own choice.
                own_front = OwnFront::default();
                lowered_for_panel = true;
                // Already fading: the player has seen the game, and it is what the panel leaves.
                under_panel = stable.filter(|_| fade_start.is_some()).map(|(surface, _)| (surface.hwnd, true));
                layer = None;
            } else if !picked && show_cover && !guide_open && !steam_input && configuration.is_none() && fullscreen_reveal.is_none() {
                if let Some(hwnd) = main_hwnd {
                    let cover = if let Some(surface) = foreground {
                        // Closed over a game that already shows its picture, a panel leaves the game, not the launch screen again.
                        !(lowered_for_panel && layer.is_none() && surface.identified && shown_under_panel(under_panel, &sight, surface.hwnd))
                            && unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) == surface.monitor }
                    } else {
                        (library_in_front && unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) == MonitorFromWindow(front, MONITOR_DEFAULTTONULL) }) || launch_surface(&target, front, hwnd)
                    };
                    // The game minimized itself and Windows gave the front to Aster, to the desktop or to nobody: with no key and no
                    // click since it was last seen, nobody wanted that.
                    if let Some(surface) = foreground.filter(|surface| surface.identified && !target.emulator) {
                        last_game = Some((surface.hwnd, crate::guide::input_without_pad()));
                    }
                    let left = last_game.filter(|&(_, input)| layer.is_some() && foreground.is_none()
                        && early_reveal_foreground(front as isize, Some(hwnd as isize), unsafe { GetShellWindow() } as isize, unsafe { GetDesktopWindow() } as isize)
                        && crate::guide::input_without_pad() == input).map(|(window, _)| window)
                        // The game may have made another window and left this one behind.
                        .filter(|&window| unsafe { IsIconic(window) } == 0
                            || visible_game(&target, unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) }, None).is_none());
                    let returning = left.is_some_and(|window| unsafe { IsWindowVisible(window) != 0 && IsIconic(window) != 0 });
                    if let Some(window) = left { minimized.look(&game.id, &target, window, front, serial, now); }
                    if cover {
                        // Back by itself: the next time it has its two seconds again.
                        if front != hwnd { minimized.since = None; }
                        connect_front.covered(hwnd, front);
                        own_front.covered(&game.id, &target, hwnd, front, foreground.is_some(), now);
                        unseen_retail_since = None;
                        if layer.is_none() && !given(entered, target.emulator) {
                            layer = Layer::show(hwnd, Some(&held));
                            if layer.is_some() {
                                (layer_refused, lowered_for_panel, under_panel) = (false, false, None);
                                crate::log::info(&format!("launch {}: the launch screen is up again", game.id));
                            } else if !layer_refused && held.over().is_none() && !crate::guide::presented() {
                                layer_refused = true;
                                crate::log::warn(&format!("launch {}: the launch screen can't come back, window style={:#x}", game.id,
                                    unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) }));
                            }
                        }
                        if let Some(curtain) = layer.as_ref() {
                            let black = page_black.as_ref().map(|black| black.handle());
                            curtain.keep_above(|above| over_the_launch(&target, above, front, hwnd, black, steam));
                        }
                    } else if returning && hold_unseen_retail(&mut unseen_retail_since, now, || true) {
                        // Asked back just above: the launch screen stays, and nothing else asks for the front meanwhile.
                    } else if layer.is_none() && (lowered_for_panel || page_black.is_some()) && !crate::guide::presented() && !given(entered, target.emulator)
                        && hold_unseen_retail(&mut unseen_retail_since, now, || unseen_retail_front(&target, front, hwnd)) {
                        layer = Layer::show(hwnd, Some(&held));
                        if layer.is_some() {
                            (layer_refused, lowered_for_panel, under_panel) = (false, false, None);
                            crate::log::info(&format!("launch {}: the launch screen is up again, nothing to see of the window in front", game.id));
                        }
                    } else if over && own_front.window != 0
                        && visible_game(&target, unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) }, None).is_some_and(|game| game.identified)
                        && own_front.stays(&game.id, &target, hwnd, front, now) {
                        // The launch screen has gone and so has the game's splash: the game left behind the desktop is still asked for.
                    } else if layer.is_none() && !front.is_null() && left_on_top(hwnd) && !crate::guide::presented()
                        && unsafe { IsWindowVisible(front) != 0 && front != GetShellWindow() } {
                        // A panel left Aster's page over everything: a question of Windows would be under it.
                        unsafe { curtain_below_foreground(hwnd, front); }
                        crate::log::info(&format!("launch {}: Aster's page was left over {}, lowered under it", game.id,
                            exe_of(window_process(front)).map_or_else(|| "another window".to_owned(), |exe| file_name(&exe).to_owned())));
                    } else if layer.is_some() && front.is_null() {
                        // Nothing in front: the launch screen is up in any case, only the game is asked for.
                        own_front.stays(&game.id, &target, hwnd, front, now);
                    } else if layer.is_some() && !front.is_null() && !connect_front.stays(&game.id, hwnd, front, now)
                        && !own_front.stays(&game.id, &target, hwnd, front, now) {
                        // Last: the two above ask for the front back by themselves.
                        if hold_unseen_retail(&mut unseen_retail_since, now, || unseen_retail_front(&target, front, hwnd)) {
                            minimized.look(&game.id, &target, front, front, serial, now);
                            if let Some(curtain) = layer.as_ref() {
                                let black = page_black.as_ref().map(|black| black.handle());
                                curtain.keep_above(|above| over_the_launch(&target, above, front, hwnd, black, steam));
                            }
                        } else {
                            let size = window_bounds(front).map_or((0, 0), |r| (r.right - r.left, r.bottom - r.top));
                            crate::log::info(&format!("launch {}: {} is in front, the launch screen gives way to it ({}, class={} {}x{})", game.id,
                                exe_of(window_process(front)).map_or_else(|| "another window".to_owned(), |exe| file_name(&exe).to_owned()),
                                nothing_to_see(front).unwrap_or("on the screen"), configuration_class(front), size.0, size.1));
                            layer = None;
                        }
                    }
                }
            } else {
                layer = None;
            }
            // The launcher's window is gone (the player pressed Play, or closed it): the black stays for a moment, in
            // case another page follows, then fades to the finestra d'avvio, which waits for the game.
            if presentation.is_none() && page_black.is_some() {
                let elsewhere = guide_open || !page_leads_back(front.is_null(), main_hwnd == Some(front)
                    || page_black.as_ref().is_some_and(|black| black.handle() == front), layer.is_some());
                let since = *page_gone_since.get_or_insert(now);
                if elsewhere {
                    if let Some(black) = page_black.take() { black.leave(); }
                } else if now.saturating_duration_since(since) >= PAGE_GRACE {
                    page_black = None;
                } else if let Some(black) = page_black.as_mut() {
                    black.cover();
                }
            }
            if page_black.is_none() { page_gone_since = None; }
            // The layer must drop its non-activating flags before Home can take
            // focus. Only a recognized game or passive Steam window may yield it.
            if guide_open && configuration.is_none() && matches!(prompt, Mode::None) {
                if let Some(main) = main_hwnd.filter(|&main| main != front && !front.is_null()) {
                    let renderer = foreground.filter(|s| s.identified && foreground_confirmed(*s))
                        .map(|s| crate::audio_devices::GameProcess { pid: s.game, created: s.birth });
                    if let Some(ticket) = crate::guide::launch_panel_ticket(main as isize)
                        .filter(|_| renderer.is_some() || library_in_front
                            || window_process(front) != std::process::id() && launch_surface(&target, front, main)) {
                        // Andrea, 28 Dec: the game never tears the player away from the panel, its first small windows included.
                        *LAUNCH_FRONT.lock().unwrap_or_else(|e| e.into_inner()) = Some((serial, front as isize));
                        if renderer.is_some() {
                            if under_panel != Some((front, true)) { under_panel = Some((front, false)); }
                            // Looked at from here on, so that closing the panel finds the game itself once it is ready.
                            if vision && show_cover && !game.is_app() && !crate::in_game::exclusive() { sight.follow(front); }
                        }
                        if panel_claim.due(now, front as isize, renderer, ticket.0) {
                            if let Some(process) = renderer.filter(|_| steam) {
                                crate::launcher::observe_pending_renderer(&game.id, guard.requested_at, process);
                            }
                            crate::guide::retain_launch_panel(&app, serial, main as isize, front as isize, renderer, ticket);
                        }
                    } else { panel_claim = PanelClaim::default(); }
                } else { panel_claim = PanelClaim::default(); }
            } else { panel_claim = PanelClaim::default(); }
            if let Some((window, _)) = under_panel.filter(|(window, _)| shown_under_panel(under_panel, &sight, *window)) {
                *SHOWN_GAME.lock().unwrap_or_else(|e| e.into_inner()) = Some((serial, window as isize));
            }
            presented_setup = presentation;
            if presentation.is_none() { let _ = TRANSITION.compare_exchange(serial,0,Ordering::AcqRel,Ordering::Acquire); }
            // If Windows leaves Aster active, look behind it for the verified game window.
            let unobstructed = configuration.is_none() && matches!(prompt, Mode::None) && !guide_open;
            if let Some(main) = main_hwnd.filter(|_| unobstructed && show_cover && (layer.is_some() || over) && !resume_recovery) {
                own_front.behind(&game.id, &target, main, front, serial, now, vision.then_some(&mut sight));
            }
            let can_handoff = unobstructed && (main_hwnd == Some(front) || library_in_front)
                && (show_cover || hold_ms.is_none());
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
                // Andrea, 21 Dec (Super Mario 64 in RetroArch): the handoff used to end at the first accepted
                // request, so a window the emulator rebuilt afterwards (the N64 core does when its video starts)
                // stayed behind the launch screen. It now lasts while the player has not switched away:
                // may_retry_emulator_foreground still refuses once they used the keyboard, the mouse or another window.
                if target.emulator && accepted && xenia_confirmed { clear_xenia_handoff(serial); }
                if !surface.identified || main_hwnd != Some(front) { return; }
                if logged_background_game != Some(surface.hwnd) {
                    logged_background_game = Some(surface.hwnd);
                    ui_focus_retries.store(0, Ordering::Release);
                    crate::log::info(&format!("launch background game {} pid={} hwnd={:p} windowed={} focus_requested={accepted}",
                        game.id, surface.owner, surface.hwnd, !surface.fullscreen));
                }
                if accepted || last_focus_retry.is_some_and(|last: Instant| last.elapsed() < CLIENT_POLL) {
                    return;
                }
                let first_retry = last_focus_retry.is_none();
                last_focus_retry = Some(Instant::now());
                let retries = ui_focus_retries.clone();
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
                        // Andrea, 21 Dec: Windows refused RetroArch every plain request, the launch screen stayed
                        // up and RetroArch paused the game for lack of focus. After the plain request, ask the
                        // way Windows honours (focus_window_firmly: tied to the front window, then after a silent
                        // key), a limited number of times; Resume stays the fallback if it still refuses.
                        let attempt = retries.fetch_add(1, Ordering::AcqRel) + 1;
                        let method = focus_retry_method(attempt);
                        let requested = match method {
                            FocusRetry::Plain => SetForegroundWindow(hwnd) != 0,
                            FocusRetry::Firm => crate::launcher::focus_window_firmly(hwnd),
                        };
                        if requested && xenia_confirmed { clear_xenia_handoff(serial); }
                        if first_retry || (method == FocusRetry::Firm && (attempt <= 3 || requested)) {
                            crate::log::info(&format!("launch UI thread foreground retry attempt={attempt} firm={} requested={requested}",
                                method == FocusRetry::Firm));
                        }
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
            let covered_store = main_hwnd.filter(|_| steam && guard.main_was_foreground
                && show_cover && layer.is_some() && unobstructed && !resume_recovery
                && !transferring && !steam_input && steam_question.is_none() && !frame.awaiting_response()
                && background_prompt.is_none());
            // Only Aster in the foreground may hand off to a compact game window.
            let store_cover = covered_store.filter(|&main| can_handoff && main == front);
            let busy = stable.map(|(surface, _)| surface).filter(|surface| foreground.is_none() && layer.is_some() && surface.hwnd == front
                && sight.shows(surface.hwnd) && busy_in_front(*surface));
            let found = foreground.or(busy).map(|s| (s, false)).or_else(|| {
                if !can_handoff { return None; }
                let monitor = unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTONULL) };
                if monitor.is_null() { return None; }
                stable.and_then(|(surface, _)| candidate_for_cover(&target, surface.hwnd, store_cover))
                    .filter(|(surface, _)| surface.monitor == monitor)
                    .or_else(|| {
                        if now < search_at { return None; }
                        search_at = now + BACKGROUND_POLL;
                        visible_game_for_cover(&target, monitor, None, store_cover)
                    })
            });
            let windowed_handoff = matches!(found, Some((_, true)));
            if windowed_handoff && !windowed_reported {
                windowed_reported = true;
                crate::diagnostics::record_window_event("windowed-renderer-found");
            }
            let game_surface = found.map(|(surface, _)| surface).filter(|surface| !target.emulator || !guide_open && !prompt.holds() && surface.identified
                && target.child == Some((surface.game, surface.birth)) && surface.owner == surface.game
                && (!surface.fullscreen && !xenia || expected_exit_surface.as_ref()
                    .is_none_or(|expected| matches_emulator_exit_surface(expected, *surface))));
            // A license can arrive while the panel is open, before the reader has a ticket.
            let license_in_panel = license_waits_for_panel(guide_open, show_cover, license_resumed, steam_question);
            let client_busy = configuration.is_some() || transferring || steam_input
                || license_keeps_cover(license_in_panel, license_pending) || prompt.holds();
            if let Some(audio) = duck.as_mut() {
                if let Some(surface) = game_surface.filter(|s| s.identified && s.birth >= guard.started_at) {
                    audio_source = Some((surface.game, surface.birth));
                }
                if let Some((pid, birth)) = audio_source { audio.track(pid, birth); }
            }
            client_waits = client_busy;
            if client_busy { last_client_activity = now; }
            // The hours the PC slept are not hours the game kept the player waiting.
            if now.saturating_duration_since(last_pass) > Duration::from_secs(20) {
                (last_client_activity, last_launch_evidence, foreground_wait_since) = (now, now, None);
                sight = sight::Sight::default();
            }
            last_pass = now;
            // The game's own splash, or a question of Windows, is on the screen: the launch is going on.
            if own_front.showing(now) || windows_question(front) || sight.loading() { (last_client_activity, last_launch_evidence) = (now, now); }
            if connect_page_held() || client_pages::held_any() { last_client_activity = now; last_launch_evidence = now; }
            let process_check_due = now >= next_process_check;
            if process_check_due {
                next_process_check = now + CLIENT_POLL;
                game_process_present = target.child.is_some_and(|(pid, birth)| {
                    exe_of(pid).is_some_and(|path| !auxiliary(file_name(&path))) && live_process_creation(pid) == Some(birth)
                }) || crate::launcher::game_audio_processes(&game.id).iter()
                    .any(|process| live_process_creation(process.pid) == Some(process.created));
            }
            if client_busy || game_surface.is_some() || game_process_present {
                // A panel may stay open as long as the player likes: a live game under it is not given up.
                if guide_open { last_client_activity = now; }
                last_launch_evidence = now;
            }
            // finish() owns game-stopped; a second id-only dismiss could clear a newer launch.
            // Settle on the existing worker so questions, panels and a replacement renderer win.
            let steam_exited = early_renderer.as_ref().is_some_and(|(_, _, process)| process.exited());
            if steam_exited && (guide_open || steam_question.is_some() || frame.awaiting_response()) {
                last_client_activity = now;
                last_launch_evidence = now;
            }
            if steam_exited && process_check_due
                && !client_busy && !guide_open && !resume_recovery && !game_process_present && game_surface.is_none()
                && license_task.is_none() && steam_question.is_none() && background_prompt.is_none()
                && !frame.awaiting_response() && matches!(prompt, Mode::None) {
                let pending = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
                    .filter(|r| r.serial == serial && !r.revealed && r.resume_released.is_none())
                    .and_then(|r| r.foreground.steam);
                if pending.and_then(|p| p.ended).is_some_and(|end| now.saturating_duration_since(end) >= EARLY_EXIT_SETTLE)
                    && steam_app_running(&game.id) != Some(true) && !game_process_alive(&target)
                    && visible_game(&target, std::ptr::null_mut(), None).is_none()
                    && guard.steam_license.as_mut().and_then(steam_license::Watch::question).is_none()
                    && !crate::guide::presented()
                    && (!steam_window(front) || (passive_steam_window(front) && !interactive_window(front)))
                    && crate::app_controller::input_desktop_matches()
                    && unsafe { GetForegroundWindow() } == front {
                    if let Some(mut audio) = duck.take() { audio.release(); }
                    let Some(exit) = take_early_exit(serial) else { drop(layer.take()); return; };
                    let mut requested = false;
                    let mut confirmed = false;
                    if let Some(main) = main_hwnd.filter(|_| guard.main_was_foreground && show_cover) {
                        let steam_passive = steam_window(front) && passive_steam_window(front);
                        if (steam_passive || crate::launcher::game_return::desktop_in_front())
                            && return_ticket.is_some_and(|ticket| crate::launcher::game_return::steam_return_current(&app, &game.id, ticket))
                            && LATEST_LAUNCH.load(Ordering::Acquire) == serial
                            && PREPARING.lock().unwrap_or_else(|e| e.into_inner()).is_none()
                            && crate::app_controller::input_desktop_matches() && !crate::guide::presented()
                            && exit.may_return(ForegroundOwner::read(front), launch_input_tick())
                            && unsafe { GetForegroundWindow() } == front {
                            // Keep Aster above the passive Library while Windows completes activation.
                            if let Some(layer) = layer.as_ref() { layer.steam_modal(true); }
                            let mut focus = crate::steam_update_client::SteamFocus::default();
                            let since = Instant::now();
                            requested = true;
                            for attempt in 0.. {
                                if attempt > 0 {
                                    std::thread::sleep(Duration::from_millis(70));
                                    let foreground = unsafe { GetForegroundWindow() };
                                    let retry = steam_passive && foreground == front
                                        && exit.may_return(ForegroundOwner::read(front), launch_input_tick())
                                        && LATEST_LAUNCH.load(Ordering::Acquire) == serial
                                        && PREPARING.lock().unwrap_or_else(|e| e.into_inner()).is_none()
                                        && !crate::guide::presented() && crate::app_controller::input_desktop_matches()
                                        && passive_steam_window(front) && !interactive_window(front)
                                        && return_ticket.is_some_and(|ticket| crate::launcher::game_return::steam_return_current(&app, &game.id, ticket));
                                    match early_return_next(foreground == main, foreground == front, retry, since.elapsed()) {
                                        EarlyReturn::Confirmed => { confirmed = true; break; }
                                        EarlyReturn::Retry => {}
                                        EarlyReturn::Stop => break,
                                    }
                                }
                                if attempt < 3 {
                                    if steam_passive { focus.recover(main, front); } else { crate::launcher::focus_window(main); }
                                }
                                if unsafe { GetForegroundWindow() } == main { confirmed = true; break; }
                            }
                        }
                    }
                    // In front, the curtain only loses topmost; otherwise it goes below as before.
                    drop(layer.take());
                    crate::log::info(&format!("launch {}: Steam renderer exited before reveal, return_requested={requested} confirmed={confirmed}", game.id));
                    return;
                }
            }
            // «Exit» in a launcher: its last page and process are gone, no process of the game
            // runs and Steam no longer runs the app. Return to Aster without waiting for the limit.
            // A game that starts later keeps the launch alive through any of these.
            if let Some(page) = launcher_page.filter(|_| process_check_due && early_renderer.is_none()) {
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
                        diagnostic.record(LaunchEvent::LauncherClosed, Instant::now());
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
                    diagnostic.record(LaunchEvent::ProcessExitedEarly, Instant::now());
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
                if let (Some(next), Some((old, _))) = (game_surface, stable) {
                    if surface_changes <= 16 && next.hwnd == old.hwnd && next.owner == old.owner
                        && next.game == old.game && next.birth != 0 && next.birth == old.birth
                        && next.thread != 0 && next.thread == old.thread && next.identified && old.identified
                        && (next.bounds != old.bounds || next.monitor != old.monitor || next.fullscreen != old.fullscreen)
                    {
                        surface_changes += 1;
                        use crate::diagnostics::launch_timeline::Kind;
                        diagnostic.record(if surface_changes > 16 { Kind::SurfaceLimit } else { Kind::SurfaceChange }, now);
                    }
                }
                stable = game_surface.map(|surface| (surface, now));
                foreground_wait_since = None;
                if fade_start.take().is_some() {
                    if given(entered, target.emulator) {
                        // The player has begun to see the game: what it does to its window now is seen in the game, never under
                        // a launch screen that comes back.
                        if let Some(game) = entered.filter(|game| game.identified && !target.emulator) {
                            minimized_after_reveal.get_or_insert((game, launch_input_tick(), 0, None));
                        }
                        crate::log::info(&format!("launch {}: the game changed its window during the fade, the launch screen is gone", game.id));
                        layer = None;
                    } else if let Some(curtain) = layer.as_mut() { curtain.set_alpha(255); }
                }
            }
            let Some((surface, stable_since)) = stable else {
                let delay = Duration::from_millis(32);
                if let Some(cover) = layer.as_ref().filter(|l| ea_bridge && covered_store == Some(l.handle as HWND)
                    && l.opacity == 255 && ea_splash_cover_allowed(game_surface.is_some()) && first_reveal.is_none()
                    && license_task.is_none() && start.elapsed() < Duration::from_secs(30)
                    && (front == l.handle as HWND || (!front.is_null() && configuration_class(front) == "EASteamLauncherSplash"))) {
                    cover.wait_for_ea(&target, serial, delay, front, guard.input_at_start);
                } else {
                    std::thread::sleep(delay);
                }
                continue;
            };
            let stable_duration = now.saturating_duration_since(stable_since);
            let identity = (surface.hwnd, surface.game, surface.birth);
            if first_seen.is_none_or(|(seen, _)| seen != identity) { first_seen = Some((identity, stable_since)); }
            if vision && surface.identified && stable_duration >= Duration::from_millis(100) && show_cover && !game.is_app() && !crate::in_game::exclusive() { sight.follow(surface.hwnd); }
            if vision && seen_since.is_none_or(|(window, _)| window != identity) && sight.shows(surface.hwnd) && foreground_confirmed(surface) {
                seen_since = Some((identity, now));
            }
            let seen = seen_since.filter(|(window, _)| *window == identity).map(|(_, since)| now.saturating_duration_since(since));
            if surface.fullscreen && filled.is_none_or(|(window, _)| window != identity) { filled = Some((identity, now)); }
            let whole = |time: Duration| match filled.filter(|(window, _)| surface.fullscreen && *window == identity) {
                Some((_, since)) => time.min(now.saturating_duration_since(since)),
                None => time,
            };
            if !game.is_app() && surface.identified && positioned != Some(identity)
                && candidate(&target, surface.hwnd) == Some(surface) {
                positioned = Some(identity);
                *OUTPUT_GAME.lock().unwrap_or_else(|e| e.into_inner()) = Some(OutputGame {
                    launch: guard.requested_at, window: surface.hwnd as isize, owner: surface.owner,
                    game: surface.game, birth: surface.birth, thread: surface.thread,
                    follow: None, observed: None,
                });
                if let Some(output) = crate::display_modes::destination(&app) {
                    // One Aster shows larger than it is keeps its own size: it is only brought to the chosen screen.
                    let full = surface.fullscreen && !crate::in_game_picture::enlarges(surface.hwnd as isize);
                    if crate::display_modes::position_window(surface.hwnd, &output, full) { continue; }
                }
            }
            let compositor_off = crate::launcher::compositor_off(&game.id);
            if surface.identified && surface.fullscreen && !surface.hosted() && !compositor_off && !game.is_app() {
                crate::window_maximizer::follow_game(surface.game, surface.birth);
            }
            if surface.identified && !surface.fullscreen
                && stable_duration >= first_borderless_wait(surface.hosted(), windowed_handoff) &&
                resize_requested.is_none_or(|(hwnd, at)| hwnd != surface.hwnd || now.saturating_duration_since(at) >= resize_retry)
                && !crate::gaming_mode::picture_judged(surface.hwnd as isize) {
                // Bring up only the verified game, behind the cover, then let its frame settle.
                if windowed_handoff && (crate::guide::presented()
                    || !crate::app_controller::input_desktop_matches()) {
                    std::thread::sleep(BACKGROUND_POLL);
                    continue;
                }
                activate(surface);
                // Windows brings the game forward a moment after it is asked: look again soon, not after a whole wait.
                // Only at first: a player who went to another window isn't pulled back many times a second.
                let just_asked = borderless_first_asked.is_none_or(|(hwnd, at)| hwnd != surface.hwnd
                    || now.saturating_duration_since(at) < Duration::from_secs(1));
                resize_retry = Duration::from_millis(if just_asked { 64 } else { 800 });
                if foreground_confirmed(surface) {
                    resize_retry = Duration::from_millis(800);
                    // Hosted windows must use the Windows fullscreen contract. Native games
                    // keep their own foreground window and input while DWM fills the margins.
                    if candidate(&target, surface.hwnd) != Some(surface) { continue; }
                    if !surface.hosted() && !compositor_off {
                        use crate::gaming_mode::emulator_screen::{self, Scale};
                        if borderless_reported == Some(surface.hwnd) || emulator_screen::at_own_size(surface.hwnd) {
                            // Shown on black at its own size: that frame stays.
                        } else if attempted == Some((surface.hwnd, surface.birth)) {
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
                    // From here on every window of this game is made full screen as it appears (window_maximizer.rs).
                    if !surface.hosted() && !compositor_off { crate::window_maximizer::follow_game(surface.game, surface.birth); }
                    if target.emulator && resize_requested.is_none_or(|(hwnd, _)| hwnd != surface.hwnd) {
                        crate::log::info(&format!("emulator screen: borderless requested pid={} bounds={:?} accepted={fitted}",
                            surface.owner, surface.bounds));
                    }
                }
                resize_requested = Some((surface.hwnd, Instant::now()));
                if borderless_first_asked.is_none_or(|(hwnd, _)| hwnd != surface.hwnd) {
                    borderless_first_asked = Some((surface.hwnd, now));
                }
            }
            // A local game that keeps its window after being asked is shown as it is, a few seconds later.
            let refused_borderless = (target.local_exe.is_some() || seen.is_some_and(|seen| seen >= OWN_SIZE)) && surface.identified && !surface.fullscreen
                && borderless_first_asked.is_some_and(|(hwnd, at)| hwnd == surface.hwnd
                    && windowed_refusal(now.saturating_duration_since(at), stable_duration));
            if refused_borderless && borderless_reported != Some(surface.hwnd) {
                borderless_reported = Some(surface.hwnd);
                // Its own size without a frame, in the middle of a black screen: still a screen, not a window.
                if !surface.hosted() && !compositor_off && foreground_confirmed(surface)
                    && crate::gaming_mode::emulator_screen::prepare(surface.hwnd, surface.owner, surface.birth,
                        crate::gaming_mode::emulator_screen::Scale::Own, guard.requested_at) {
                    pending_screen.source = Some(surface.hwnd as isize);
                    let framed = crate::gaming_mode::game_borderless(surface.hwnd as isize, surface.owner);
                    crate::log::info(&format!("launch {}: the game has a size of its own, shown on black pid={} accepted={framed}",
                        game.id, surface.owner));
                    // Time for the window to answer before it is shown whatever it does.
                    borderless_first_asked = Some((surface.hwnd, Instant::now()));
                    std::thread::sleep(Duration::from_millis(32));
                    continue;
                }
                crate::log::info(&format!("launch {}: the game keeps its window, shown as it is pid={} bounds={:?}",
                    game.id, surface.owner, surface.bounds));
            }
            // Without Aster's compositor a stable windowed game is shown as the game made it.
            // A compact window waiting for focus also needs the existing
            // bounded Resume fallback if Windows rejects the handoff.
            if !surface.fullscreen && !refused_borderless
                && !((compositor_off || windowed_handoff) && surface.identified && stable_duration >= WINDOWED_STABLE) {
                std::thread::sleep(Duration::from_millis(32));
                continue;
            }
            let Some(sound_until) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
                .filter(|r| r.serial == serial).map(|r| r.sound_until) else { return; };
            // Under a panel the launch goes on, but the game gets the screen and its sound only when the panel closes.
            let uncovered = lowered_for_panel && layer.is_none() && shown_under_panel(under_panel, &sight, surface.hwnd);
            // Once the game shows its picture, a new frame around it is only given the time to settle: the delay the player
            // chose is not counted again from there (LEGO Indiana Jones 2, five seconds under the launch screen).
            let waited = first_seen.filter(|_| sight.shows(surface.hwnd)).map_or(stable_duration, |(_, since)| now.saturating_duration_since(since));
            // The game's own sound at the launch is heard to its end; nothing else goes past the one limit.
            let leave = guard.minimum_until.is_none_or(|end| now >= end) && sound_until.is_none_or(|end| now >= end)
                && must_leave(seen.map(whole), whole(first_seen.map_or(stable_duration, |(_, since)| now.saturating_duration_since(since))), vision && sight.loading(), hold);
            if !guide_open && (leave || ready_to_reveal(now, settled(stable_duration, seen.is_some()), waited, hold, show_cover && !picked && !uncovered,
                guard.minimum_until, sound_until)) {
                let unseen = !leave && vision && !picked && layer.is_some() && show_cover && fade_start.is_none() && !crate::in_game::exclusive()
                    && (sight.waits(&game.id, now) || own_front.still_over(surface.hwnd, now));
                if !foreground_confirmed(surface) {
                    // A windowed handoff already requested focus in the resize path.
                    if !windowed_handoff { activate(surface); }
                    // Windows can keep a ready renderer behind Aster even after repeated requests.
                    // Fade the launch UI back into the app and leave the live session available to Resume.
                    if !resume_recovery && can_handoff && show_cover && (layer.is_some() || over || given(entered, target.emulator)) && main_hwnd == Some(front)
                        && surface.identified && surface.owner == surface.game && unsafe { GetForegroundWindow() } == front
                        && crate::app_controller::input_desktop_matches() {
                        let waiting = *foreground_wait_since.get_or_insert(now);
                        let patience = if unseen && !target.emulator {
                            // It still has nothing to show: it is loading, not left behind.
                            Duration::from_secs(60)
                        } else if target.emulator {
                            EMULATOR_FOREGROUND_RECOVERY
                        } else if game.id.eq_ignore_ascii_case("epic:Fortnite") {
                            // The fullscreen window can precede the interactive viewport by several seconds.
                            Duration::from_secs(30)
                        } else {
                            FOREGROUND_RECOVERY
                        };
                        if may_release_for_resume(target.emulator, now.saturating_duration_since(waiting), patience,
                            now.saturating_duration_since(start)) && release_for_resume(serial, surface) {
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
                // Re-read the foreground frame before revealing it. Its size may
                // have changed as a result of activation.
                if windowed_handoff { continue; }
                // A game Aster keeps in its window is shown once, as large as the screen, never small and never twice.
                // Asked at every pass, whatever the picture says: a game is taken off its own screen only while this window waits.
                if layer.is_some() && show_cover && fade_start.is_none() {
                    let kept = crate::in_game::unready(&app, serial, &game.id, surface.game, surface.hwnd, unseen);
                    let late = seen.is_some_and(|seen| seen >= SEEN_KEPT_LIMIT) && !crate::in_game_turn::under_way();
                    if kept && !late || unseen || crate::gaming_mode::picture_judged(surface.hwnd as isize) {
                        std::thread::sleep(Duration::from_millis(32));
                        continue;
                    }
                    if leave && !limit_told {
                        limit_told = true;
                        crate::log::info(&format!("launch {}: the game has been there long enough, the launch screen leaves (picture for {:?} ms, still for {} ms, kept={kept})",
                            game.id, seen.map(|seen| seen.as_millis()), stable_duration.as_millis()));
                    }
                }
                let renderer = (surface.hwnd, surface.game, surface.birth);
                if !game.is_app() && surface.fullscreen && transition_attempt != Some(renderer) {
                    transition_attempt = Some(renderer);
                    if suppress_renderer_transition(&target, guard.started_at, surface) {
                        transition_window = Some(renderer);
                    }
                }
                if let Some(curtain) = layer.as_mut().filter(|_| target.emulator || !hold.is_zero()) {
                    if target.emulator && fade_start.is_none() {
                        unsafe { DwmFlush(); }
                        if !foreground_confirmed(surface) || !still_the_game(&target, surface, sight.shows(surface.hwnd)) { continue; }
                    }
                    if let Some(mut audio) = duck.take() { audio.release(); }
                    if surface.identified { entered = Some(surface); held.give(surface, target.emulator); }
                    let started = *fade_start.get_or_insert(now);
                    let progress = (now.saturating_duration_since(started).as_secs_f32() / FADE.as_secs_f32()).clamp(0.0, 1.0);
                    let alpha = (255.0 * (1.0 - progress).powi(2)).round() as u8;
                    if curtain.set_alpha(alpha) && progress < 1.0 {
                        std::thread::sleep(Duration::from_millis(16));
                        continue;
                    }
                }
                if !foreground_confirmed(surface) || !still_the_game(&target, surface, sight.shows(surface.hwnd)) { continue; }
                if let Some(mut audio) = duck.take() { audio.release(); }
                if presentation::black_transition() {
                    unsafe { DwmFlush(); }
                    if !foreground_confirmed(surface) || !still_the_game(&target, surface, sight.shows(surface.hwnd)) { continue; }
                }
                setup_screen.release();
                let revealed_window = (surface.hwnd, surface.thread, surface.game, surface.birth);
                let faded_now = layer.as_ref().map_or_else(|| entered.is_some_and(|game| (game.game, game.birth) == (surface.game, surface.birth)),
                    |value| value.opacity == 0);
                // candidate() and foreground_confirmed() have just verified this
                // stable window. Match a replacement only after the old one is gone.
                let recovering_reveal = fullscreen_reveal == Some(revealed_window)
                    || revealed_renderer.as_ref().is_some_and(|(previous, expected)| {
                        fullscreen_reveal == Some((previous.hwnd as HWND, previous.thread, previous.pid, previous.birth))
                            && renderer_replaced(*previous, unsafe { IsWindow(previous.hwnd as HWND) == 0 },
                                surface, expected, || renderer_signature(surface))
                    });
                // A second interruption (including Home during the stability
                // check) must resume from the last verified replacement.
                if recovering_reveal { fullscreen_reveal = Some(revealed_window); }
                revealed_renderer = if game.is_app() || target.emulator || !surface.fullscreen || surface.hosted()
                    || (target.exes.is_empty() && crate::launcher::window_game_id(surface.game).as_deref() != Some(game.id.as_str())) {
                    None
                } else {
                    exe_of(surface.game).filter(|path| dedicated_renderer(&target, guard.started_at, surface, path))
                        .and_then(|_| renderer_signature(surface))
                        .map(|signature| (ForegroundOwner { hwnd: surface.hwnd as isize, thread: surface.thread,
                            pid: surface.game, birth: surface.birth }, signature))
                };
                let faded = faded_now || recovering_reveal;
                let verify_release = layer.is_some() || recovering_reveal;
                let release_input = crate::guide::input_without_pad();
                if let Some(main) = main_hwnd.filter(|&main| layer.is_none() && show_cover && left_on_top(main) && !crate::guide::presented()) {
                    unsafe { curtain_below_foreground(main, surface.hwnd); }
                    crate::log::info(&format!("launch {}: Aster's page was left over the game, lowered at the handoff", game.id));
                }
                if let Some(curtain) = layer.take() {
                    if surface.identified { entered = Some(surface); held.give(surface, target.emulator); }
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
                // The emulator is already visible. A panel or a quick exit can
                // interrupt the final focus check. Observe that exact process
                // now so closing it cannot bring back the launch scene.
                if !emulator_revealed && emulator_fade_finished(&target, guard.started_at, surface, faded_now) {
                    if !remember_reveal(serial, true) { return; }
                    emulator_revealed = true;
                    exit_search_at = None;
                    crate::launcher::watch_game_exit(&game.id, guard.requested_at, surface.game, surface.birth);
                    let _ = app.emit("game-curtain-released", &game.id);
                }
                if verify_release {
                    // The game can minimize or lose activation during the display
                    // transition while Aster releases the layered window.
                    if !foreground_stays_after_release(|| active(serial).is_some()
                        && !crate::guide::presented() && foreground_confirmed(surface)) {
                        // Home can take the foreground during the final stability check.
                        // The renderer was visible before Home. Keep it as the return
                        // target and let the released branch revalidate it after Back.
                        if faded && surface.identified && crate::guide::presented()
                            && window_process(surface.hwnd) == surface.owner
                            && live_process_creation(surface.game) == Some(surface.birth)
                        {
                            if !remember_reveal(serial, true) { return; }
                            interrupted_reveal = None;
                            released = Some((surface, Instant::now(), true));
                            if !emulator_revealed { let _ = app.emit("game-curtain-released", &game.id); }
                            crate::log::info("Launch fade completed under the active panel");
                            continue;
                        }
                        if surface.identified && surface.fullscreen && surface.game == surface.owner
                            && guard.main_was_foreground && !target.emulator && !crate::guide::presented() {
                            first_restore_attempted = true;
                            // Watched from here too: it can minimize itself before the reveal is confirmed.
                            if minimized_after_reveal.is_none_or(|(previous, ..)| previous.hwnd != surface.hwnd) {
                                minimized_after_reveal = Some((surface, launch_input_tick(), 0, None));
                            }
                            if interrupted_reveal.is_none_or(|(previous, _, _)| previous.hwnd != surface.hwnd
                                || previous.thread != surface.thread || previous.game != surface.game || previous.birth != surface.birth) {
                                interrupted_reveal = release_input.map(|input| (surface, Instant::now(), input));
                            }
                        }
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
                interrupted_reveal = None;
                if surface.identified { entered = Some(surface); held.give(surface, target.emulator); }
                released = Some((surface, Instant::now(), faded));
                if surface.identified && !target.emulator {
                    minimized_after_reveal = Some((surface, launch_input_tick(), 0, None));
                }
                // The game is on screen: a looping soundbite stops now, not when the watch ends.
                if !emulator_revealed { let _ = app.emit("game-curtain-released", &game.id); }
                crate::log::write("LOCAL", &format!("game handoff elapsed_ms={} hosted={} faded={}",
                    guard.requested_at.elapsed().as_millis(), surface.hosted(), faded));
                continue;
            }
            std::thread::sleep(Duration::from_millis(32));
        }
        drop(layer);
        if complete(serial) && !resume_recovery {
            // The launcher process is still alive, not necessarily in front.
            if launcher_page.is_some_and(|page| live_process_creation(page.pid) == Some(page.birth)) {
                diagnostic.record(LaunchEvent::LauncherOpenAtTimeout, Instant::now());
                crate::optiscaler::only_the_launcher(&game.id);
            }
            // Steam was still asking the player something: the game itself never started.
            if steam_question.is_some() { crate::optiscaler::only_the_launcher(&game.id); }
            if held.over().is_some() && game_process_alive(&target) {
                crate::log::info(&format!("launch {}: the game is there, its window was never recognised", game.id));
                crate::launcher::launcher_closed(&app, &game.id, guard.requested_at);
                return;
            }
            diagnostic.record(LaunchEvent::WindowTimeout, Instant::now());
            crate::log::warn(&format!("launch {}: foreground game window not confirmed within {}s", game.id, start.elapsed().as_secs()));
            crate::launcher::window_timeout(&app, &game.id, guard.requested_at);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renderer_replacement_requires_a_gone_window_and_the_same_direct_game() {
        let original = ForegroundOwner { hwnd: 1, thread: 11, pid: 40, birth: 7 };
        let next = Surface { hwnd: 2 as HWND, thread: 12, owner: 40, game: 40, birth: 7,
            monitor: std::ptr::null_mut(), bounds: [0, 0, 1920, 1080], fullscreen: true, identified: true };
        let signature = || RendererSignature { class: "UnrealWindow".into(), title: "Game".into() };
        let accepts = |surface| renderer_replaced(original, true, surface, &signature(), || Some(signature()));
        assert!(accepts(next));
        assert!(!renderer_replaced(original, false, next, &signature(), || panic!("original still present")));
        for other in [Surface { birth: 8, ..next }, Surface { game: 41, owner: 41, ..next },
            Surface { owner: 41, ..next }, Surface { thread: 0, ..next }, Surface { fullscreen: false, ..next },
            Surface { identified: false, ..next }, Surface { hwnd: 1 as HWND, ..next }] {
            assert!(!accepts(other));
        }
        assert!(!renderer_replaced(original, true, next, &signature(), || None));
        assert!(!renderer_replaced(original, true, next, &signature(), ||
            Some(RendererSignature { title: "Options".into(), ..signature() })));
        assert!(!renderer_replaced(original, true, next, &signature(), ||
            Some(RendererSignature { class: "Splash".into(), ..signature() })));
    }

    #[test]
    fn renderer_signature_excludes_tool_windows_launchers_and_dialogs() {
        assert!(renderer_role("UnrealWindow", "Game", 0));
        for class in ["", "#32770", "SplashScreen", "GameLauncher", "ApplicationFrameWindow", "Chrome_WidgetWin_1",
            "Qt6QWindowIcon"] { assert!(!renderer_role(class, "Game", 0)); }
        for style in [WS_EX_TOOLWINDOW, WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_EX_NOACTIVATE, WS_EX_DLGMODALFRAME] {
            assert!(!renderer_role("UnrealWindow", "Game", style));
        }
        assert!(!renderer_role("UnrealWindow", "", 0));
        assert!(!renderer_role("UnrealWindow", "Game Launcher", 0));
    }

    #[test]
    fn an_early_return_is_confirmed_before_the_curtain_goes() {
        // early189-shadow: Steam's Library stays in front on every sample after the request.
        let ms = Duration::from_millis;
        let steps: Vec<_> = (1..=9).map(|n| early_return_next(false, true, true, ms(70 * n))).collect();
        assert_eq!(steps.iter().filter(|s| **s == EarlyReturn::Retry).count(), 8);
        assert_eq!(steps.last(), Some(&EarlyReturn::Stop));
        assert_eq!(early_return_next(true, false, true, ms(140)), EarlyReturn::Confirmed);
        assert_eq!(early_return_next(false, true, false, ms(70)), EarlyReturn::Stop);
        assert_eq!(early_return_next(false, false, true, ms(70)), EarlyReturn::Stop);
    }

    #[test]
    fn early_steam_return_requires_the_unchanged_successor_and_input() {
        let owner = ForegroundOwner { hwnd: 4, thread: 5, pid: 6, birth: 7 };
        let mut exit = EarlySteam { renderer: 3, tick: 20, input: Some(11), successor: None, ended: None };
        exit.observe(4, 19, || panic!("stale event"));
        assert!(!exit.may_return(Some(owner), Some(11)));
        exit.observe(4, 21, || Some(owner));
        assert!(exit.may_return(Some(owner), Some(11)));
        assert!(!exit.may_return(Some(owner), None));
        assert!(!exit.may_return(Some(owner), Some(12)));
        assert!(!exit.may_return(Some(ForegroundOwner { birth: 8, ..owner }), Some(11)));
        // Home can briefly reclaim the foreground before the renderer takes it back.
        exit.observe(3, 22, || unreachable!());
        exit.observe(5, 23, || Some(ForegroundOwner { hwnd: 5, ..owner }));
        exit.observe(4, 24, || Some(owner));
        assert!(!exit.may_return(Some(owner), Some(11)));
        assert!(!exit.may_return(Some(owner), None));
    }

    #[test]
    fn early_steam_exit_cannot_take_a_relaunch_or_revealed_game() {
        let now = Instant::now();
        let mut request = Request {
            id: "steam:356190".into(), serial: 7, requested_at: now, cover: true, revealed: false,
            resume_released: None, pad_front: None, configuration: None, steam_progress: None, xenia_handoff: None,
            foreground: LaunchForeground::default(), sound_until: None,
        };
        request.foreground.steam = Some(EarlySteam { renderer: 1, tick: 2, input: Some(3), successor: None, ended: None });
        let mut active = Some(request);
        assert!(take_ended_request(&mut active, 7).is_none());
        active.as_mut().unwrap().foreground.steam.as_mut().unwrap().ended = Some(now);
        assert!(take_ended_request(&mut active, 6).is_none());
        active.as_mut().unwrap().revealed = true;
        assert!(take_ended_request(&mut active, 7).is_none());
        active.as_mut().unwrap().revealed = false;
        active.as_mut().unwrap().configuration = Some(ConfigurationWindow { handle: 2, pid: 3, birth: 4 });
        assert!(take_ended_request(&mut active, 7).is_none());
        active.as_mut().unwrap().configuration = None;
        active.as_mut().unwrap().cover = false;
        assert!(take_ended_request(&mut active, 7).unwrap().input.is_none());
        assert!(active.is_none());
        assert!(take_ended_request(&mut active, 7).is_none());
    }

    #[test]
    fn direct_playstation_requires_the_selected_emulator_and_boot_arguments() {
        let rpc = r"C:\Emu\rpcs3.exe";
        let vita = r"C:\Emu\Vita3K.exe";
        let boot = r"F:\Basic Water\USRDIR\EBOOT.BIN";
        let vpk = r"F:\MSweep.vpk";
        let check = |system: &str, path: &str, image: &str, rom: &str, args: &[&str]| {
            let args = args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            direct_playstation_launch(system, path, &args, rom, image)
        };
        assert!(check("ps3", rpc, rpc, boot, &[boot]));
        assert!(check("ps3", rpc, "c:/emu/RPCS3.exe", boot, &["--no-gui", "--fullscreen", boot]));
        assert!(!check("ps3", rpc, r"C:\Other\rpcs3.exe", boot, &[boot]));
        assert!(!check("ps3", rpc, rpc, boot, &["--installfw", boot]));
        assert!(!check("ps3", rpc, rpc, boot, &[r"F:\Other\EBOOT.BIN"]));
        assert!(!check("ps3", vita, vita, boot, &[boot]));
        assert!(!check("ps2", rpc, rpc, boot, &[boot]));

        let sdl = ["-c", r"C:\Emu\portable\config.yml", "--frontend", "sdl", "-F", "--keep-config"];
        let run = |rom: &str, content: &[&str]| check("vita", vita, vita, rom, &[&sdl[..], content].concat());
        assert!(run(vpk, &[vpk]));
        assert!(run(vpk, &["-r", "MSWEEPER1"]));
        assert!(run(r"F:\Extracted\eboot.bin", &[r"F:\Extracted"]));
        assert!(!run(vpk, &[r"F:\Other.vpk"]));
        assert!(!run(vpk, &["-r", "../MSWEEP"]));
        assert!(!run(vpk, &["--firmware", vpk]));
        assert!(!check("vita", vita, vita, vpk, &[vpk]));
    }

    #[test]
    fn blocking_emulator_dialog_requires_a_disabled_owner_in_the_same_process() {
        let qt = "Qt6121QWindowIcon";
        assert!(blocking_emulator_dialog(qt, 18, 18, false));
        assert!(blocking_emulator_dialog("#32770", 18, 18, false));
        assert!(!blocking_emulator_dialog(qt, 18, 18, true));
        assert!(!blocking_emulator_dialog(qt, 18, 19, false));
        assert!(!blocking_emulator_dialog(qt, 18, 0, false));
        assert!(!blocking_emulator_dialog("SDL_app", 18, 18, false));
    }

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
        let ready = |ms| ready_to_reveal(start + Duration::from_millis(ms), FULLSCREEN_STABLE, FULLSCREEN_STABLE,
            Duration::ZERO, true, Some(end), None);
        assert!(!ready(885));
        assert!(!ready(1794));
        assert!(ready(1795));
        assert!(ready(25_750));
        // The configured wait still starts on the stable renderer, even after a slow sync.
        let late = start + Duration::from_secs(26);
        let hold = Duration::from_millis(1700);
        assert!(!ready_to_reveal(late, FULLSCREEN_STABLE, FULLSCREEN_STABLE, hold, true, Some(end), None));
        assert!(ready_to_reveal(late, hold, hold, hold, true, Some(end), None));
        // A new frame around a game that already shows its picture only has to settle.
        assert!(ready_to_reveal(late, FULLSCREEN_STABLE, hold, hold, true, Some(end), None));
        assert!(!ready_to_reveal(late, Duration::from_millis(100), hold, hold, true, Some(end), None));
    }

    #[test]
    fn onda_preserves_a_long_soundbite_during_cloud_sync_but_b_skips_it() {
        let start = Instant::now();
        let end = Some(start + ONDA_LIMIT);
        let sound = Some(start + Duration::from_millis(785) + SOUNDBITE_LIMIT);
        let ready = |ms| ready_to_reveal(start + Duration::from_millis(ms), FULLSCREEN_STABLE, FULLSCREEN_STABLE,
            Duration::ZERO, true, end, sound);
        assert!(!ready(25_750));
        assert!(!ready(30_784));
        assert!(ready(30_785));
        assert!(ready_to_reveal(start, FULLSCREEN_STABLE, FULLSCREEN_STABLE, Duration::from_secs(5), false, end, sound));
        assert!(!ready_to_reveal(start, Duration::ZERO, Duration::ZERO, Duration::ZERO, false, end, sound));
        assert!(ready_to_reveal(start, FULLSCREEN_STABLE, FULLSCREEN_STABLE, Duration::ZERO, true, None, None));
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
        slot.as_mut().unwrap().dismissed = true;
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

    fn store_frame() -> Surface {
        Surface { hwnd: 2 as HWND, thread: 7, owner: 11, game: 12, birth: 43,
            monitor: std::ptr::null_mut(), bounds: [0, 0, 1920, 1080], fullscreen: true, identified: true }
    }

    #[test]
    fn steam_rdr2_launcher_is_scoped_to_the_registered_game_directory() {
        let mut game = Game::new("steam", "1174180", "RDR2", Launch::Uri { uri: "steam://rungameid/1174180".into() });
        game.install_dir = Some(r"G:\Games\RDR".into());
        let mut target = Target::new(&game, None, 42);
        let bootstrap = "g:/Games/RDR/PlayRDR2.EXE";
        assert!(target.is_launcher_image(bootstrap));
        assert!(!dedicated_renderer(&target, 42, Surface { owner: 12, ..store_frame() }, bootstrap));
        for path in ["RDR/RDR2.exe", "RDR/Tools/PlayRDR2.exe", "RDR2/PlayRDR2.exe", "RDR/../PlayRDR2.exe"] {
            assert!(!target.is_launcher_image(&format!("G:/Games/{path}")), "{path}");
        }
        target.game_id = "steam:1404210".into();
        assert!(target.is_launcher_image(bootstrap));
        target.game_id = "steam:1".into();
        assert!(!target.is_launcher_image(bootstrap));
    }

    #[test]
    fn small_store_window_requires_the_current_titles_exact_renderer() {
        let mut game = Game::new("steam", "1174180", "Game", Launch::Uri { uri: "steam://rungameid/1174180".into() });
        game.install_dir = Some(r"G:\Games\RDR".into());
        let target = Target::new(&game, None, 42);
        assert!(target.windowed_store_renderer("g:/Games/RDR/RDR2.EXE", 43));
        assert!(!target.windowed_store_renderer("g:/Games/RDR/RDR2.EXE", 41));
        for other in ["PlayRDR2.exe", "Launcher.exe", "Tools/RDR2.exe", "../RDR2.exe", "ACOdyssey.exe"] {
            assert!(!target.windowed_store_renderer(&format!("G:/Games/RDR/{other}"), 43));
        }
        assert!(!target.windowed_store_renderer("G:/Games/RDR2/RDR2.exe", 43));
    }

    #[test]
    fn small_store_handoff_requires_the_exact_game_and_aster_foreground() {
        let mut game = Game::new("steam", "1222680", "Heat", Launch::Uri { uri: "steam://rungameid/1222680".into() });
        game.install_dir = Some(r"G:\Games\Heat".into());
        let target = Target::new(&game, None, 42);
        let exe = "g:/Games/Heat/NeedForSpeedHeat.exe";
        assert!(target.windowed_store_renderer(exe, 43));
        assert!(!target.windowed_store_renderer(exe, 41));
        for other in ["g:/Games/Heat2/NeedForSpeedHeat.exe", "g:/Games/Heat/Tools/NeedForSpeedHeat.exe",
            "g:/Games/Heat/EASteamLauncher.exe", "g:/Games/Heat/NeedForSpeedHeatHelper.exe"] {
            assert!(!target.windowed_store_renderer(other, 43));
        }
        let main = 1usize as HWND;
        let other = 2usize as HWND;
        let style = 0x14cf0000;
        assert!(compact_handoff(Some(main), main, style, 0x100));
        assert!(!compact_handoff(None, main, style, 0x100));
        assert!(!compact_handoff(Some(main), other, style, 0x100));
        assert!(!compact_handoff(Some(main), std::ptr::null_mut(), style, 0x100));
        assert!(!compact_handoff(Some(main), main, WS_POPUP | WS_VISIBLE, 0));
        for blocked in [WS_EX_NOACTIVATE, WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_EX_TOOLWINDOW] {
            assert!(!compact_handoff(Some(main), main, style, blocked));
        }
    }

    #[test]
    fn native_transitions_are_scoped_to_the_current_game_renderer() {
        let mut target = Target {
            linked: clients::Linked::default(), partner: None, game_id: "steam:1".into(),
            dir: Some(normalize_dir(r"D:\Games\Demo")), aumid: None, family: None,
            exes: vec![], child: None, gameplay_exe: None, emulator: false, small_renderer: None,
            configuration_since: 42, dispatched_client: None, local_exe: None,
        };
        let s = Surface { owner: 12, ..store_frame() };
        let exe = r"D:\Games\Demo\Bin\Game.exe";
        assert!(dedicated_renderer(&target, 42, s, exe));
        for other in [store_frame(), Surface { birth: 41, ..s }, Surface { fullscreen: false, ..s },
            Surface { identified: false, ..s }] {
            assert!(!dedicated_renderer(&target, 42, other, exe));
        }
        for other in [r"D:\Games\Demo2\Game.exe", r"D:\Games\Demo\steam.exe", r"D:\Games\Demo\Explorer.exe",
            r"D:\Games\Demo\Tools\Config.exe", r"D:\Games\Demo\GameLauncher.exe",
            r"D:\Games\Demo\Splash.exe", "game.exe"] {
            assert!(!dedicated_renderer(&target, 42, s, other));
        }
        target.exes.push("game.exe".into());
        assert!(!dedicated_renderer(&target, 42, s, r"D:\Games\Demo\Other.exe"));
        target.emulator = true;
        target.child = Some((12, 41));
        assert!(!emulator_fade_finished(&target, 42, s, true));
        assert!(!dedicated_renderer(&target, 42, s, exe));
        target.child = Some((12, 43));
        assert!(emulator_fade_finished(&target, 42, s, true));
        assert!(!emulator_fade_finished(&target, 42, s, false));
        assert!(!emulator_fade_finished(&target, 44, s, true));
        assert!(!emulator_fade_finished(&target, 42, store_frame(), true));
        assert!(!emulator_fade_finished(&target, 42, Surface { fullscreen: false, ..s }, true));
        assert!(dedicated_renderer(&target, 42, s, exe));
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
            configuration: None, steam_progress: None, xenia_handoff: None, foreground: LaunchForeground::default(), sound_until: None,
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
    fn recovery_step_heat_display_change_waits_for_the_foreground_to_settle() {
        use super::RecoveryFront::{Aster, Empty, Game};
        use super::RecoveryStep::{Retry, Wait};

        // The Heat launch trace showed NULL, then Aster 62 ms later.
        assert!(matches!(recovery_step(Duration::ZERO, true, Empty, true), Wait));
        assert!(matches!(recovery_step(Duration::from_millis(62), true, Aster, true), Wait));
        let before = RELEASE_STABLE - Duration::from_millis(1);
        assert!(matches!(recovery_step(before, true, Aster, true), Wait));
        assert!(matches!(recovery_step(RELEASE_STABLE, true, Aster, true), Retry));
        assert!(matches!(recovery_step(RELEASE_STABLE, true, Aster, false), Wait));
        assert!(matches!(recovery_step(RELEASE_STABLE, true, Game, true), Wait));
    }

    #[test]
    fn recovery_step_a_transient_game_window_does_not_cancel_recovery() {
        use super::RecoveryFront::{Aster, Empty, Game, Other};
        use super::RecoveryStep::{Retry, Stop, Wait};

        // A minimized renderer can still be reported as foreground for one sample.
        assert!(matches!(recovery_step(RELEASE_STABLE, true, Game, true), Wait));
        assert!(matches!(recovery_step(RELEASE_STABLE, true, Empty, false), Wait));
        assert!(matches!(recovery_step(RELEASE_STABLE, true, Empty, true), Retry));
        let last = SETTLE_AFTER_RELEASE - Duration::from_millis(1);
        assert!(matches!(recovery_step(last, true, Aster, true), Retry));
        assert!(matches!(recovery_step(RELEASE_STABLE, true, Other, true), Stop));
        assert!(matches!(recovery_step(Duration::ZERO, true, Other, false), Stop));
    }

    #[test]
    fn recovery_step_new_input_or_timeout_only_offers_resume_in_aster() {
        use super::RecoveryFront::{Aster, Empty, Game, Other};
        use super::RecoveryStep::{Resume, Stop};

        for (elapsed, unchanged) in [
            (Duration::ZERO, false),
            (RELEASE_STABLE, false),
            (SETTLE_AFTER_RELEASE, true),
            (SETTLE_AFTER_RELEASE + Duration::from_secs(1), true),
        ] {
            for due in [false, true] {
                assert!(matches!(recovery_step(elapsed, unchanged, Aster, due), Resume));
                for front in [Game, Empty, Other] {
                    assert!(matches!(recovery_step(elapsed, unchanged, front, due), Stop));
                }
            }
        }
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
    fn paused_steam_rows_do_not_extend_an_empty_launch() {
        let id = "steam:42";
        let mut row = crate::install::Progress { id: id.into(), state: "paused".into(), ..Default::default() };
        let limit = Duration::from_secs(150);
        assert!(launch_wait_expired(EMPTY_LAUNCH_LIMIT, EMPTY_LAUNCH_LIMIT, limit, transfer_keeps_cover(id, &row)));
        for state in ["downloading", "installing", "pending"] {
            row.state = state.into();
            assert!(transfer_keeps_cover(id, &row));
            assert!(!transfer_keeps_cover("steam:7", &row));
        }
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
    fn only_fresh_keyboard_or_mouse_input_after_the_reveal_is_a_player_switch() {
        let since = Duration::from_secs(3);
        assert!(player_switched(10_000, Some(9_800), since));
        assert!(!player_switched(10_000, None, since));
        assert!(!player_switched(10_000, Some(0), since));
        assert!(!player_switched(10_000, Some(8_500), since));
        assert!(!player_switched(10_000, Some(9_800), Duration::from_millis(100)));
        assert!(!player_switched(10_000, Some(10_050), since));
        assert!(player_switched(100, Some(u32::MAX - 99), since));
    }

    #[test]
    fn an_open_launch_license_never_times_out() {
        let late = Duration::from_secs(61);
        assert!(!launch_wait_expired(late, late, late, license_keeps_cover(false, true)));
        assert!(launch_wait_expired(late, late, late, license_keeps_cover(false, false)));
        assert!(license_keeps_cover(true, false));
    }

    #[test]
    fn only_a_pending_steam_license_waits_for_the_open_panel() {
        use steam_license::Question::*;
        let late = Duration::from_secs(61);
        assert!(!launch_wait_expired(late, late, late, license_waits_for_panel(true, true, false, Some(License))));
        for other in [None, Some(ProductKey), Some(LaunchOptions)] {
            assert!(!license_waits_for_panel(true, true, false, other));
        }
        assert!(!license_waits_for_panel(false, true, false, Some(License)));
        assert!(!license_waits_for_panel(true, false, false, Some(License)));
        assert!(!license_waits_for_panel(true, true, true, Some(License)));
    }

    #[test]
    fn partner_installers_are_not_games_or_loading_splashes() {
        for name in ["EAappInstaller.exe", "EAUpdater.exe", "UbisoftConnectInstaller.exe",
            "Rockstar-Games-Launcher.exe", "Social-Club-Setup.exe", "LauncherPatcher.exe"] {
            assert!(crate::setup_pad::partner_setup(&name.to_ascii_lowercase()), "{name}");
            assert!(auxiliary(name), "{name}");
            assert!(!loading_program(&name.to_ascii_lowercase()), "{name}");
        }
        for name in ["ACOdyssey.exe", "NeedForSpeedHeat.exe", "RDR2.exe", "ShadowOfWar.exe",
            "Launcher.exe", "TheInstaller.exe"] {
            assert!(!auxiliary(name), "{name}");
        }
    }

    #[test]
    fn a_partner_already_running_must_match_the_selected_game() {
        for exe in [r"C:\Games\EA\EADesktop.exe", r"C:\Games\Ubisoft\upc.exe", r"C:\Games\Rockstar Games\Social Club\SocialClubHelper.exe"] {
            assert!(linked_partner_image(exe, true));
            assert!(!linked_partner_image(exe, false));
        }
        assert!(!linked_partner_image(r"C:\Games\Other\Launcher.exe", true));
        assert!(!linked_partner_image(r"C:\Games\Other\Setup.exe", true));
        if let Some(base) = std::env::var_os("ProgramFiles") {
            let path = std::path::Path::new(&base).join(r"Rockstar Games\Launcher\Launcher.exe");
            let exe = path.to_string_lossy();
            assert!(!linked_partner_image(&exe, false));
            assert!(linked_partner_image(&exe, true));
        }
    }

    #[test]
    fn account_prompts_are_distinct_from_file_progress_and_game_titles() {
        for caption in ["Sign in to EA", "Rockstar Games - Login", "Accesso", "Accedi", "Connexion",
            "Anmelden", "Iniciar sesión", "Подтверждение входа", "Ubisoft Connect - 2-Step Verification",
            "Verify your email", "Create an account", "Account verification", "Verifica in due passaggi",
            "Code de vérification", "Bestätigungscode", "Verificación en dos pasos", "Код подтверждения"] {
            let title = caption.to_lowercase();
            assert!(sign_in_title(&title) || partner_account_title(&title), "{title}");
        }
        for caption in ["EA", "Ubisoft Connect", "Accessori", "Déconnexion", "Verifica dei file",
            "Verifying files", "Verify game files", "Rockstar Games Launcher - Verification failed",
            "Входящие", "EA app - Synchronizing cloud saves", "License verification", "Design in VR", "Design update"] {
            let title = caption.to_lowercase();
            assert!(!sign_in_title(&title) && !partner_account_title(&title), "{title}");
        }
    }

    #[test]
    fn a_modal_client_is_not_a_passive_library_or_splash() {
        for class in ["Chrome_WidgetWin_1", "Qt6QWindowIcon", "Custom"] {
            assert!(blocking_client_page(class, true, true));
            assert!(blocking_client_page(class, false, false));
            assert!(!blocking_client_page(class, true, false));
        }
        assert!(blocking_client_page("#32770", true, false));
    }

    #[test]
    fn client_ownership_does_not_promote_progress_to_a_prompt() {
        for class in ["Chrome_WidgetWin_1", "Qt6QWindowIcon", "Qt5152QWindowOwnDCIcon"] {
            for title in ["", "EA", "EA app", "Ubisoft Connect", "EA app - Preparing your game…",
                "Caricamento in corso...", "Ubisoft Connect - Synchronizing cloud saves...",
                "Sincronizzazione dei salvataggi in corso"] {
                assert!(!partner_question(class, title, true), "{class} {title}");
            }
            assert!(partner_question(class, "Account verification", true));
            assert!(!partner_question(class, "Account verification", false));
            for title in ["Update required", "EA app - EULA", "Conflitto dei salvataggi",
                "Ubisoft Connect - Cloud save conflict", "Accordo di licenza - EULA",
                "Terms of Service", "Aktualisierung erforderlich", "Mise à jour requise"] {
                assert!(partner_question(class, title, false), "{title}");
                assert!(!partner_progress(&title.to_lowercase()), "{title}");
            }
        }
        for name in ["eadesktop.exe", "upc.exe", "ubisoftconnect.exe", "uplaywebcore.exe"] {
            assert!(partner_ui(name));
        }
        for name in ["easteamlauncher.exe", "easteamauthhelper.exe", "gamesplashscreen.exe",
            "bootstrapper.exe", "steam.exe", "game.exe", "socialclubhelper.exe"] {
            assert!(!partner_ui(name));
        }
    }

    #[test]
    fn partner_consent_and_install_choices_survive_renderer_cleanup() {
        for caption in ["EA app - User Agreement", "Ubisoft Connect - EULA", "Accordo di licenza",
            "Choose install location", "Seleziona la cartella di installazione",
            "Link your EA Account", "Link your Ubisoft account", "Collega il tuo account Xbox",
            "Rockstar Games Launcher - Cloud save conflict"] {
            assert!(partner_choice(&caption.to_lowercase()), "{caption}");
            assert!(partner_question("Qt6QWindowIcon", caption, false), "{caption}");
            assert!(!ea_splash_caption(caption), "{caption}");
        }
        for caption in ["EA app", "Ubisoft Connect", "Synchronizing cloud saves...",
            "Rockstar Games Launcher", "Verifica dei file", "Preparing your game…"] {
            assert!(!partner_choice(&caption.to_lowercase()), "{caption}");
        }
        for exe in ["EAConnect_microsoft.exe", "EASteamAuthHelper.exe", "Link2EA.exe", "EADesktop.exe",
            "upc.exe", "UbisoftConnect.exe", "UplayWebCore.exe"] {
            assert!(partner_prompt_image(exe), "{exe}");
        }
        for exe in [r"C:\Games\Launcher.exe", r"C:\Games\SocialClubHelper.exe", "game.exe", "steam.exe"] {
            assert!(!partner_prompt_image(exe), "{exe}");
        }
    }

    #[test]
    fn partner_bridges_are_never_renderer_candidates() {
        for name in ["EAConnect_microsoft.exe", "Link2EA.exe", "EALaunchHelper.exe", "EASteamAuthHelper.exe",
            "EAEgsLauncher.exe", "UplayWebCore.exe", "UbisoftGameLauncher64.exe", "Battle.net Launcher.exe",
            "RiotClientServices.exe", "EAAntiCheat.GameServiceLauncher.exe",
            "EAAntiCheat.Installer.exe", "EAAntiCheat.GameService.exe"] {
            assert!(auxiliary(name), "{name}");
        }
        for name in ["MirrorsEdgeCatalyst.exe", "ACSync.exe", "PrinceOfPersia.exe", "Overwatch.exe",
            "bf2042.exe", "bf6.exe", "WRC.exe", "FC25.exe", "GameWithEAAntiCheat.exe"] {
            assert!(!auxiliary(name), "{name}");
        }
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
    fn ea_splash_cover_waits_for_the_window_not_the_process() {
        assert!(ea_splash_cover_allowed(false));
        assert!(!ea_splash_cover_allowed(true));
    }

    #[test]
    fn ea_foreground_cover_requires_the_adjacent_splash_and_no_new_input() {
        let main = 1 as HWND;
        let splash = 2 as HWND;
        assert!(ea_cover_front(main, main, splash, Some(99), Some(100)));
        assert!(ea_cover_front(main, splash, splash, Some(100), Some(100)));
        assert!(!ea_cover_front(main, 3 as HWND, splash, Some(100), Some(100)));
        assert!(!ea_cover_front(main, splash, splash, Some(99), Some(100)));
        assert!(!ea_cover_front(main, splash, splash, None, Some(100)));
        assert!(!ea_cover_front(main, splash, splash, None, None));
    }

    #[test]
    fn ea_splash_requires_new_bridge_and_passive_presentation() {
        let splash = |title: &str, style, born| passive_ea_splash(
            "EASteamLauncher.exe", "EASteamLauncherSplash", title, style, 100, born);
        for title in ["", "EA app", "Preparing your game…", "Avvio in corso..."] {
            assert!(splash(title, 0x80088, 101));
        }
        for title in ["Sign in", "Terms of use", "EA - Update required", "Link your account",
            "Verifica la tua email", "EA app - Cloud save conflict", "Unknown"] {
            assert!(!splash(title, 0x80088, 101));
        }
        for style in [0, 0x80080, 8, 0x80088 | WS_EX_APPWINDOW] {
            assert!(!splash("", style, 101));
        }
        assert!(!splash("", 0x80088, 99));
        assert!(!passive_ea_splash("EADesktop.exe", "EASteamLauncherSplash", "", 0x80088, 100, 101));
        assert!(!passive_ea_splash("EASteamLauncher.exe", "EASteamLauncherSplashError", "", 0x80088, 100, 101));
    }

    #[test]
    fn only_the_steam_bridge_splash_adds_a_passive_ea_window() {
        assert!(loading_window("easteamlauncher.exe", "EASteamLauncherSplash"));
        for class in ["SplashWindow", "EASteamLauncherSplashError", "Qt6QWindowIcon", "Chrome_WidgetWin_1", "#32770", ""] {
            assert!(!loading_window("easteamlauncher.exe", class), "{class}");
        }
        for name in ["easteamauthhelper.exe", "eaappinstaller.exe", "needforspeedheat.exe", "steam.exe",
                     "credentialuibroker.exe", "easyanticheat.exe", "loginhelper.exe", "crashreport.exe"] {
            assert!(!loading_window(name, "EASteamLauncherSplash"), "{name}");
            assert!(!loading_window(name, "SplashWindow"), "{name}");
        }
        assert!(blocking_client_page("EASteamLauncherSplash", false, false));
        assert!(blocking_client_page("EASteamLauncherSplash", true, true));
        assert!(loading_window("eadesktop.exe", "Qt6QWindowIcon"));
        assert!(!loading_window("discord.exe", "Chrome_WidgetWin_1"));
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
    fn curtain_priority_follows_the_final_panel_surface_only_for_this_launch() {
        let raised = WS_EX_TOPMOST as isize;
        assert_eq!(release_main_layer(7, 7, raised, None), None);
        assert_eq!(release_main_layer(7, 7, raised, Some(true)), Some(false));
        // Detached popup or aborted wait. A new launch or a fresh layer wins.
        assert_eq!(release_main_layer(7, 7, raised, Some(false)), Some(true));
        assert_eq!(release_main_layer(7, 8, raised, Some(false)), Some(false));
        assert_eq!(release_main_layer(7, 7, raised | WS_EX_LAYERED as isize, Some(false)), Some(false));
        assert_eq!(release_main_layer(7, 7, 0, Some(false)), Some(false));
    }

    #[test]
    fn steam_launch_status_and_options_are_distinct() {
        for status in ["Avvio in corso...", "Launching...", "Wird gestartet\u{a0}…"] {
            assert!(passive_steam_title(status, true, false));
            assert!(!passive_steam_title(status, true, true));
        }
        assert!(passive_steam_title("Steam", false, false));
        assert!(!passive_steam_title("Steam", true, false));
        assert!(!passive_steam_title("Steam Big Picture Mode", true, false));
        assert!(!passive_steam_title("Steam", false, true));
        for prompt in ["Sign in to Steam", "Accedi a Steam", "Steam Guard", "Avvia SONIC X SHADOW GENERATIONS", "Launch Options", "Steam", "Aggiornamento..."] {
            assert!(!passive_steam_title(prompt, true, false));
        }
    }

    #[test]
    fn home_accepts_only_the_current_covered_steam_progress_window() {
        let now = Instant::now();
        let owner = ForegroundOwner { hwnd: 2, thread: 3, pid: 4, birth: 5 };
        let mut request = Request {
            id: "steam:356190".into(), serial: 10, requested_at: now, cover: true, revealed: false,
            resume_released: None, pad_front: None, configuration: None, steam_progress: Some((owner, now)),
            xenia_handoff: None, foreground: LaunchForeground { main: 1, ..Default::default() }, sound_until: None,
        };
        assert!(progress_owner(&request, 1, 2, now) == Some((10, owner)));
        assert!(progress_owner(&request, 9, 2, now).is_none());
        assert!(progress_owner(&request, 1, 9, now).is_none());
        assert!(progress_owner(&request, 1, 2, now + CLIENT_POLL + BACKGROUND_POLL + Duration::from_millis(1)).is_none());
        request.configuration = Some(ConfigurationWindow { handle: 2, pid: 4, birth: 5 });
        assert!(progress_owner(&request, 1, 2, now).is_none());
        request.configuration = None;
        request.cover = false;
        assert!(progress_owner(&request, 1, 2, now).is_none());
        request.cover = true;
        request.revealed = true;
        assert!(progress_owner(&request, 1, 2, now).is_none());
        request.revealed = false;
        request.steam_progress = None;
        assert!(progress_owner(&request, 1, 2, now).is_none());
    }

    #[test]
    fn pending_center_can_verify_a_steam_activation_before_the_first_poll() {
        let now = Instant::now();
        let owner = ForegroundOwner { hwnd: 2, thread: 3, pid: 4, birth: 5 };
        let mut r = Request {
            id: "steam:356190".into(), serial: 10, requested_at: now, cover: true, revealed: false,
            resume_released: None, pad_front: None, configuration: None, steam_progress: None, xenia_handoff: None,
            foreground: LaunchForeground { main: 1, ..Default::default() }, sound_until: None,
        };
        let pending = |r: &Request| popup_progress_owner(r, 1, 2, now, 10);
        assert!(pending(&r).is_none());
        r.foreground.observe(2, 1, || Some(owner));
        assert!(pending(&r) == Some((10, owner)));
        assert!(progress_owner(&r, 1, 2, now).is_none());
        assert!(popup_progress_owner(&r, 1, 2, now, 11).is_none());
        assert!(popup_progress_owner(&r, 1, 3, now, 10).is_none());
        assert!(popup_progress_owner(&r, 3, 2, now, 10).is_none());
        r.cover = false;
        assert!(pending(&r).is_none());
        r.cover = true;
        r.configuration = Some(ConfigurationWindow { handle: 2, pid: 4, birth: 5 });
        assert!(pending(&r).is_none());
        r.configuration = None;
        r.revealed = true;
        assert!(pending(&r).is_none());
        r.revealed = false;
        r.steam_progress = Some((owner, now));
        assert!(pending(&r) == Some((10, owner)));
        assert!(popup_progress_owner(&r, 1, 2, now + Duration::from_secs(2), 10).is_none());
        r.steam_progress = None;
        r.id = "gog:1".into();
        assert!(pending(&r).is_none());
        r.id = "steam:356190".into();
        r.foreground.observe(6, 2, || Some(ForegroundOwner { hwnd: 6, pid: 7, ..owner }));
        assert!(pending(&r).is_none());
    }

    #[test]
    fn home_does_not_take_a_steam_prompt_or_library_for_launch_progress() {
        for title in ["Avvio in corso...", "Launching…"] {
            assert!(passive_steam_title(title, true, false));
            assert!(!passive_steam_title(title, true, true));
        }
        for title in ["Steam", "Steam Big Picture Mode", "Lista amici", "Steam Guard", "Steam Cloud",
            "Opzioni di avvio", "Accedi a Steam", "Avvio in corso", "Avvio in corso... - Chat"] {
            assert!(!passive_steam_title(title, true, false));
        }
    }

    #[test]
    fn steam_startup_panels_exclude_chat_login_and_actions() {
        for title in ["Lista amici", "Friends List", "Offerte speciali", "Elenco dei giochi di Steam",
            "Steam Games List", "Special Offers", "Steam\u{a0}: liste de jeux", "好友列表", "スペシャル"] {
            assert!(passive_steam_title(title, false, false));
            assert!(!passive_steam_title(title, true, false));
            assert!(!passive_steam_title(title, false, true));
        }
        for title in ["Friends List - Luis", "Lista amici - Chat", "Steam Guard", "Steam - Browser",
            "Install", "Steam Dialog", "Opzioni di avvio", "Installazione", "Avvia Portal 2", "Steam Cloud"] {
            assert!(!passive_steam_title(title, false, false));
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
        let mut cover = Layer::show(host.0, None).expect("early launch curtain");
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
