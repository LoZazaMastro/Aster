//! Keep the initiating Aster window above Steam's short-lived setup UI.
//! This guard never clicks, closes or hides a Steam window.
use crate::diagnostics::steam_focus::{Owner, Phase, Trace};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static BUSY: AtomicBool = AtomicBool::new(false);
const FLAGS: u32 = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;

fn owner_thread(window: HWND) -> Option<u32> {
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(window, &mut pid) };
    (thread != 0 && pid == std::process::id()).then_some(thread)
}

fn visible(window: HWND) -> bool {
    unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 }
}

// IsHungAppWindow can miss a newly stalled UI. Probe only from the
// independent worker, never with an input link held.
fn responds(window: HWND) -> bool {
    unsafe {
        SendMessageTimeoutW(window, WM_NULL, 0, 0, SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            12, std::ptr::null_mut()) != 0
    }
}

fn may_retry(worker: u32, source: u32, target: u32, current: impl Fn() -> bool,
    probe: impl FnOnce() -> bool) -> bool {
    worker != source && worker != target && source != target && current() && probe() && current()
}

// One bounded recovery per handoff. Steam can take focus while Aster
// displays a license. Never follow a change to another app or Aster panel.
#[derive(Default)]
pub(crate) struct SteamFocus {
    attempts: u8,
    last: Option<Instant>,
    last_window: isize,
}

impl SteamFocus {
    // The install dialog and the Library are distinct activations. Repeated
    // events from the same window must not exhaust the recovery budget.
    fn ready(&self, window: isize, elapsed: Duration) -> bool {
        self.attempts < 3 && (self.last_window != window || elapsed >= Duration::from_millis(64))
    }

    pub(crate) fn recover(&mut self, host: HWND, front: HWND) {
        if self.ready(front as isize, self.last.map_or(Duration::MAX, |at| at.elapsed())) {
            self.request(host, front, false);
        }
    }

    fn request(&mut self, host: HWND, front: HWND, dialog: bool) {
        if front.is_null() || host == front || crate::guide::covers_screen() { return; }
        let Some(target) = owner_thread(host) else { return; };
        let mut pid = 0;
        let source = unsafe { GetWindowThreadProcessId(front, &mut pid) };
        let unchanged = || unsafe {
            let mut observed = 0;
            GetForegroundWindow() == front && visible(host) && visible(front)
                && owner_thread(host) == Some(target)
                && GetWindowThreadProcessId(front, &mut observed) == source && observed == pid
                && IsHungAppWindow(front) == 0 && IsHungAppWindow(host) == 0
        };
        if source == 0 || pid == 0 || pid == std::process::id() || !crate::launch_curtain::steam_window(front) || !unchanged()
            || crate::guide::covers_screen() { return; }
        self.attempts += 1;
        self.last_window = front as isize;
        self.last = Some(Instant::now());
        // An accepted foreground request may still be in the UI thread's queue.
        // Leave confirmation to the watcher instead of attaching on a stale read.
        if unsafe { SetForegroundWindow(host) } != 0 { return; }

        let worker = unsafe { GetCurrentThreadId() };
        let Some(input) = last_input() else { return };
        let current = || unchanged() && !crate::guide::covers_screen() && crate::app_controller::input_desktop_matches()
            && last_input() == Some(input);
        if !may_retry(worker, source, target, current, || responds(front)) { return; }

        // Only the worker joins Steam. Aster's UI must remain independent
        // even if Steam stalls immediately after answering WM_NULL.
        struct Link(u32, u32);
        impl Drop for Link {
            fn drop(&mut self) { unsafe { AttachThreadInput(self.0, self.1, 0); } }
        }
        let accepted = unsafe {
            let mut message: MSG = std::mem::zeroed();
            PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
            if !current() || AttachThreadInput(worker, source, 1) == 0 { return; }
            let _steam = Link(worker, source);
            unchanged() && last_input() == Some(input) && SetForegroundWindow(host) != 0
        };
        // The same popup can reactivate before the next poll. Give the
        // independent host queue a chance to process the requested change.
        if accepted && dialog && unchanged() { let _ = responds(host); }
    }
}

// The install popup can activate again after its owner (the Library)
// and even after Aster already regained the foreground. Track actual
// observations separately from requests. Neither events nor successes
// reset the hard budget. This does not apply to a launch or handoff.
const DIALOG_BURST: Duration = Duration::from_millis(480);
const DIALOG_LIMIT: u8 = 5;

fn last_input() -> Option<u32> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut input = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    (unsafe { GetLastInputInfo(&mut input) } != 0).then_some(input.dwTime)
}

#[derive(Default)]
struct DialogFocus {
    focus: SteamFocus,
    first: Option<Instant>,
    input: Option<u32>,
    confirmed: bool,
    returns: u8,
    opening: bool,
}

impl DialogFocus {
    fn observe_host(&mut self, trace: &mut Trace) {
        // A synchronous return can be followed by another activation before the next poll.
        trace.observe(Phase::Dialog, Owner::Aster);
        if self.first.is_some() && !self.confirmed {
            self.confirmed = true;
            self.returns += 1;
        }
    }

    fn ready(&self, window: isize, now: Instant, input: Option<u32>) -> bool {
        let last = self.focus.last.map_or(Duration::MAX, |at| now.saturating_duration_since(at));
        if self.focus.ready(window, last) { return true; }
        // A confirmed handoff followed by a new Steam activation is a new
        // event, even when it reuses the same HWND and the pad is still held.
        // Never repeat an unconfirmed request on every poll.
        if self.opening && self.confirmed && self.focus.attempts < DIALOG_LIMIT { return true; }
        // Only a short continuation of the same automatic activation may
        // spend the reserve. An explicit switch must not extend recovery.
        self.focus.attempts < DIALOG_LIMIT && self.input.is_some() && self.input == input
            && self.first.is_some_and(|at| now.saturating_duration_since(at) < DIALOG_BURST)
            && (self.confirmed || last >= Duration::from_millis(64))
    }

    fn recover(&mut self, host: HWND, front: HWND, trace: &mut Trace) {
        let input = last_input();
        let now = Instant::now();
        if !self.ready(front as isize, now, input) { return; }
        let before = self.focus.attempts;
        self.focus.request(host, front, true);
        if self.focus.attempts == before { return; }
        if self.first.is_none() {
            self.first = Some(now);
            self.input = input;
        }
        self.confirmed = false;
        if unsafe { GetForegroundWindow() == host } { self.observe_host(trace); }
    }
}

// A change of input alone can be a mouse move or the release of Aster's
// confirmation button. Only yield on evidence of a window switch. Keep a
// brief grace period for the activation that follows releasing Alt.
#[derive(Default)]
struct WindowSwitch {
    input: Option<u32>,
    gesture: Option<Instant>,
    alt_switch: bool,
}

impl WindowSwitch {
    fn observe(&mut self, host: HWND) {
        let Some(input) = last_input() else { return };
        if self.input.replace(input) == Some(input) { return; }
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_LWIN, VK_MENU, VK_RBUTTON, VK_RWIN, VK_TAB,
        };
        let held = |key| unsafe { GetAsyncKeyState(i32::from(key)) < 0 };
        let alt = held(VK_MENU);
        let shortcut = (held(VK_TAB) && (alt || held(VK_LWIN) || held(VK_RWIN))) || (alt && held(VK_ESCAPE));
        let outside = || unsafe {
            let mut point = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
            if GetCursorPos(&mut point) == 0 { return false; }
            let root = GetAncestor(WindowFromPoint(point), GA_ROOT);
            !root.is_null() && root != host && owner_thread(root).is_none()
        };
        let click = (held(VK_LBUTTON) || held(VK_RBUTTON)) && outside();
        self.record(Instant::now(), shortcut, alt, click);
    }

    fn record(&mut self, now: Instant, shortcut: bool, alt: bool, click: bool) {
        if shortcut || click || self.alt_switch { self.gesture = Some(now); }
        self.alt_switch = alt && (self.alt_switch || shortcut);
    }

    fn recent(&self, now: Instant) -> bool {
        self.gesture.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(300))
    }
}

// Only constructed when this operation added WS_EX_TOPMOST. Minimizing or
// hiding the host ends the focus watch, but cannot discharge that obligation.
struct RaisedHost(HWND, u32, bool);

impl Drop for RaisedHost {
    fn drop(&mut self) {
        let Self(host, thread, selected) = *self;
        if owner_thread(host) != Some(thread) { return; }
        let shown = visible(host);
        if shown && crate::guide::main_panel_topmost(host as isize) == Some(true) { return; }
        let front = unsafe { GetForegroundWindow() };
        // A normal foreground application selected with Alt+Tab must stay
        // above the launcher. HWND_NOTOPMOST alone puts us ahead of it.
        let behind = shown && !front.is_null() && front != host && visible(front)
            && unsafe { GetWindowLongW(front, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0 }
            && (selected || !crate::launch_curtain::steam_window(front));
        if owner_thread(host) != Some(thread) { return; }
        unsafe {
            if GetWindowLongW(host, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0 { return; }
            if behind && GetForegroundWindow() == front
                && SetWindowPos(host, front, 0, 0, 0, 0, FLAGS) != 0
                && GetWindowLongW(host, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0 { return; }
            if SetWindowPos(host, HWND_NOTOPMOST, 0, 0, 0, 0, FLAGS) == 0 {
                crate::log::warn("Steam operation: could not restore Aster window order");
            }
        }
    }
}

// The wizard can finish before Steam has closed its popup and reactivated
// the Library. Both the caller and the focus worker must have finished
// before another guard can take over the same topmost window.
struct Reservation {
    opening: Mutex<Opening>,
    wake: SyncSender<()>,
    closing: AtomicBool,
    install_trace: Mutex<Option<Trace>>,
}

// Keep the hook nonblocking. Events are only hints: a delayed event may
// already refer to an old dialog. The worker always checks the current HWND.
static WATCH: Mutex<Weak<Reservation>> = Mutex::new(Weak::new());

// Aster may briefly be the foreground window between a game and its
// renderer or while the dashboard is returning to a selected window.
// Count activations even before the next queued wizard has a watcher.
static CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);
static LAST_ACTIVATION: AtomicU64 = AtomicU64::new(0);

fn clock_ms() -> u64 { CLOCK.elapsed().as_millis() as u64 + 1 }

fn settled_desktop(last: u64, now: u64) -> bool {
    last == 0 || now.saturating_sub(last) >= STABLE.as_millis() as u64
}

fn foreground_settled() -> bool {
    let now = clock_ms();
    settled_desktop(LAST_ACTIVATION.load(Ordering::Acquire), now)
}

pub(crate) fn foreground_changed() {
    LAST_ACTIVATION.fetch_max(clock_ms(), Ordering::Release);
    if !BUSY.load(Ordering::Acquire) { return; }
    let watch = WATCH.try_lock().ok().and_then(|slot| slot.upgrade());
    if let Some(watch) = watch { let _ = watch.wake.try_send(()); }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        release_foreground();
        BUSY.store(false, Ordering::Release);
    }
}

// Limit foreground protection to the initial wizard activation. A slow reply,
// an agreement, cancellation and removal must never extend this interval.
const OPENING_LIMIT: Duration = Duration::from_millis(850);

// Andrea, 21 Dec: Steam still takes the foreground briefly during an install. Steam activates its own
// window while the wizard opens, and with pad-only input Windows' foreground lock timeout has usually
// expired, so nothing refuses it. For the same bounded interval as the recovery above, ask Windows to
// refuse other programs' foreground requests. The user's Alt or click still releases it.
static FOREGROUND_LOCKED: AtomicBool = AtomicBool::new(false);

fn lock_foreground() {
    if unsafe { LockSetForegroundWindow(LSFW_LOCK) } != 0 {
        FOREGROUND_LOCKED.store(true, Ordering::Release);
    }
}

fn release_foreground() {
    if FOREGROUND_LOCKED.swap(false, Ordering::AcqRel) {
        unsafe { LockSetForegroundWindow(LSFW_UNLOCK); }
    }
}

#[derive(Default)]
enum Opening {
    #[default]
    Pending,
    Active(Instant),
    Finished,
}

impl Opening {
    fn start(&mut self, now: Instant, ready: bool) -> bool {
        if !matches!(self, Self::Pending) { return false; }
        *self = if ready { Self::Active(now) } else { Self::Finished };
        ready
    }

    fn observe(&mut self, now: Instant, leaving: bool) -> bool {
        if leaving || matches!(*self, Self::Active(at) if now.saturating_duration_since(at) >= OPENING_LIMIT) {
            *self = Self::Finished;
        }
        matches!(self, Self::Active(_))
    }
}

impl Reservation {
    fn check_opening(&self, leaving: bool) -> bool {
        let active = self.opening.lock().unwrap_or_else(|e| e.into_inner()).observe(Instant::now(), leaving);
        if !active { release_foreground(); }
        active
    }
}

// A panel or a launch may have started before the first request reached
// Steam. A yield also disarms a pending acquisition for this operation.
pub(crate) fn yield_foreground() {
    if !BUSY.load(Ordering::Acquire) { return; }
    let watch = WATCH.lock().unwrap_or_else(|e| e.into_inner()).upgrade();
    if let Some(watch) = watch { watch.check_opening(true); }
}

impl MenuGuard {
    pub(super) fn begin_opening(&self) -> bool {
        let mut opening = self.reservation.opening.lock().unwrap_or_else(|e| e.into_inner());
        let ready = opening.start(Instant::now(), foreground_settled() && unsafe { GetForegroundWindow() as isize == self.host });
        if ready { lock_foreground(); }
        ready
    }

    pub(super) fn issuing_install(&self, appid: u32) {
        *self.reservation.install_trace.lock().unwrap_or_else(|e| e.into_inner()) = Some(Trace::new(appid));
    }

    pub(super) fn end_opening(&self) {
        self.reservation.check_opening(true);
    }
}

pub(crate) struct MenuGuard {
    host: isize,
    reservation: Arc<Reservation>,
}

impl Drop for MenuGuard {
    fn drop(&mut self) {
        self.end_opening();
        self.reservation.closing.store(true, Ordering::Release);
        let _ = self.reservation.wake.try_send(());
    }
}

// A foreground event can already occupy the channel when the command ends.
// The flag, not the order of wakeups, decides when to finish the handoff.
fn command_finished(signal: &Receiver<()>, closing: &AtomicBool) -> bool {
    if !closing.load(Ordering::Acquire) {
        let _ = signal.recv_timeout(POLL);
    }
    closing.load(Ordering::Acquire)
}

const POLL: Duration = Duration::from_millis(16);
const STABLE: Duration = Duration::from_millis(240);
const HANDOFF_LIMIT: Duration = Duration::from_millis(1400);

#[derive(Default)]
struct Handoff {
    stable_since: Option<Duration>,
}

impl Handoff {
    fn settled(&mut self, elapsed: Duration, host_in_front: bool) -> bool {
        if !host_in_front {
            self.stable_since = None;
            return false;
        }
        elapsed.saturating_sub(*self.stable_since.get_or_insert(elapsed)) >= STABLE
    }

    fn retry_after(attempts: u8) -> Duration {
        // Keep a final attempt for the Library itself. The popup may spend
        // nearly half a second closing even after the wizard has replied.
        match attempts {
            0 => Duration::ZERO,
            1 => Duration::from_millis(128),
            _ => Duration::from_millis(400),
        }
    }
}

fn yielding_to_panel() -> bool {
    // The dashboard release still belongs to the window selected by the user.
    crate::guide::presented() || crate::launch_curtain::preparing_cover()
        || crate::launch_curtain::covering_main()
}

fn finish_handoff(appid: u32, host: HWND, thread: u32, signal: &Receiver<()>, switch: &mut WindowSwitch, trace: &mut Trace) {
    let start = Instant::now();
    let mut handoff = Handoff::default();
    // Independent of the attempts spent on the wizard. Steam can switch
    // between its helper windows several times before settling on Library.
    let mut focus = SteamFocus::default();
    loop {
        if owner_thread(host) != Some(thread) || !visible(host) || yielding_to_panel() { return; }
        switch.observe(host);
        let front = unsafe { GetForegroundWindow() };
        let elapsed = start.elapsed();
        if front == host { trace.observe(Phase::Handoff, Owner::Aster); }
        if handoff.settled(elapsed, front == host) && foreground_settled() {
            if focus.attempts > 0 {
                crate::log::info(&format!("Steam operation {appid}: Aster focus confirmed after {} ms", elapsed.as_millis()));
            }
            return;
        }
        if elapsed >= HANDOFF_LIMIT {
            if front != host && crate::launch_curtain::steam_window(front) {
                crate::log::warn(&format!("Steam operation {appid}: Steam still has focus after {} attempts", focus.attempts));
            }
            return;
        }
        // A null foreground is possible while a window loses activation.
        // Never follow a switch to an unrelated program or another Aster window.
        if !front.is_null() && front != host {
            if !crate::launch_curtain::steam_window(front) || yielding_to_panel() || switch.recent(Instant::now()) { return; }
            trace.observe(Phase::Handoff, Owner::Steam);
            if focus.last.is_none_or(|last| last.elapsed() >= Handoff::retry_after(focus.attempts)) {
                focus.recover(host, front);
            }
        }
        let _ = signal.recv_timeout(POLL);
    }
}

fn install_surface_available(main_in_front: bool, panel: bool, curtain: bool, license: bool) -> bool {
    main_in_front && !panel && !curtain && !license
}

/// Only a new install wizard needs the main view. A panel owns its own
/// manual actions, and an agreement already open must keep its reply path.
pub(super) fn install_surface_ready(app: &AppHandle) -> bool {
    let Some(main) = app.get_window("main").and_then(|window| window.hwnd().ok()) else { return false };
    let host = main.0;
    // No new wizard during the gap between a launch request and the first
    // game process. Already submitted transfers and resumes keep running.
    let state = app.state::<crate::store::AppState>();
    let launching = state.running.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|session| !session.detected);
    install_surface_available(
        !launching && owner_thread(host).is_some() && visible(host) && unsafe { GetForegroundWindow() == host },
        // Includes the dashboard handoff, even after covers_screen() clears.
        crate::guide::presented(),
        crate::launch_curtain::preparing_cover() || crate::launch_curtain::covering_main(),
        super::licenses::presenting(),
    ) && foreground_settled()
}

pub(crate) fn can_present_install(app: &AppHandle) -> bool {
    !BUSY.load(Ordering::Acquire) && install_surface_ready(app)
}

pub(crate) fn menu_guard(appid: u32) -> Result<MenuGuard, String> {
    reserve_menu(appid, true)
}

// A wizard can still be deferred after raising Aster. Until the last
// foreground check and the ticket claim, no Steam activation belongs to us.
pub(super) fn install_guard(appid: u32) -> Result<MenuGuard, String> {
    reserve_menu(appid, false)
}

fn reserve_menu(appid: u32, issued: bool) -> Result<MenuGuard, String> {
    let host = unsafe { GetForegroundWindow() };
    let thread = owner_thread(host).filter(|_| appid != 0 && visible(host))
        .ok_or("Return to Aster to continue")?;
    if BUSY.swap(true, Ordering::AcqRel) { return Err("Steam is busy".into()); }
    let (wake, signal) = sync_channel(1);
    let reservation = Arc::new(Reservation { opening: Mutex::default(), wake, closing: AtomicBool::new(false), install_trace: Mutex::default() });
    *WATCH.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(&reservation);
    let guard = MenuGuard { host: host as isize, reservation: reservation.clone() };
    let (ready, start) = sync_channel(1);
    let handle = host as isize;
    std::thread::Builder::new().name("steam-dialog".into()).spawn(move || {
        let host = handle as HWND;
        let available = || owner_thread(host) == Some(thread) && visible(host);
        if !available() || unsafe { GetForegroundWindow() } != host { return; }
        let raised = unsafe { GetWindowLongW(host, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0 };
        if raised && unsafe { SetWindowPos(host, HWND_TOPMOST, 0, 0, 0, 0, FLAGS) } == 0 { return; }
        let mut restore = raised.then(|| RaisedHost(host, thread, false));
        let mut switch = WindowSwitch::default();
        switch.observe(host);
        if !available() || unsafe { GetForegroundWindow() } != host || ready.send(()).is_err() { return; }
        let mut trace = issued.then(|| Trace::new(appid));
        let mut focus = DialogFocus::default();
        let mut last = std::ptr::null_mut();
        let mut handoff = false;
        loop {
            let finished = command_finished(&signal, &reservation.closing);
            if trace.is_none() {
                trace = reservation.install_trace.lock().unwrap_or_else(|e| e.into_inner()).take();
            }
            if finished {
                handoff = trace.is_some();
                break;
            }
            if !available() || yielding_to_panel() { break; }
            switch.observe(host);
            let front = unsafe { GetForegroundWindow() };
            focus.opening = reservation.check_opening(switch.recent(Instant::now()));
            let Some(trace) = trace.as_mut() else { continue };
            if front == host { focus.observe_host(trace); continue; }
            if front.is_null() { continue; }
            if front != last {
                if !crate::launch_curtain::steam_window(front) { break; }
                last = front;
            }
            trace.observe(Phase::Dialog, Owner::Steam);
            if switch.recent(Instant::now()) { break; }
            if available() && !yielding_to_panel() { focus.recover(host, front, trace); }
        }
        reservation.check_opening(true);
        if let Some(trace) = trace.as_mut() {
            if unsafe { GetForegroundWindow() == host } { focus.observe_host(trace); }
            if handoff { finish_handoff(appid, host, thread, &signal, &mut switch, trace); }
        }
        if let Some(raised) = &mut restore { raised.2 = trace.is_none() || switch.recent(Instant::now()); }
        drop(restore);
        if let Some(trace) = trace { trace.finish(); }
        // File logging takes a lock. Keep it off the focus recovery path.
        if let Some(first) = focus.first {
            crate::log::info(&format!(
                "Steam operation {appid}: dialog focus requests={} observed_returns={} last_request_ms={} handoff={handoff}",
                focus.focus.attempts, focus.returns, focus.focus.last.unwrap_or(first).saturating_duration_since(first).as_millis()
            ));
        }
    }).map_err(|e| e.to_string())?;
    start.recv_timeout(Duration::from_secs(2)).map_err(|_| "Return to Aster to continue")?;
    Ok(guard)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_focus_checks_the_owner_again_after_the_probe() {
        use std::cell::Cell;
        let same = Cell::new(true);
        assert!(may_retry(1, 2, 3, || true, || true));
        assert!(!may_retry(1, 2, 3, || true, || false));
        assert!(!may_retry(1, 2, 3, || same.get(), || { same.set(false); true }));
        assert!(!may_retry(1, 2, 3, || false, || panic!("foreground changed")));
        for (worker, source, target) in [(2, 2, 3), (3, 2, 3), (1, 2, 2)] {
            assert!(!may_retry(worker, source, target, || true, || panic!("shared thread")));
        }
    }

    #[test]
    fn install_opening_is_bounded_and_never_rearms_after_a_switch() {
        let start = Instant::now();
        for (elapsed, leaving) in [(OPENING_LIMIT, false), (Duration::ZERO, true)] {
            let mut opening = Opening::default();
            assert!(opening.start(start, true));
            assert!(opening.observe(start, false));
            assert!(!opening.observe(start + elapsed, leaving));
            assert!(!opening.start(start, true));
        }
        let mut panel = Opening::default();
        assert!(!panel.observe(start, true));
        assert!(!panel.start(start, true));
        let mut denied = Opening::default();
        assert!(!denied.start(start, false));
        assert!(!denied.start(start, true));
    }

    #[test]
    fn only_a_confirmed_return_can_spend_the_opening_reserve_after_pad_input() {
        let start = Instant::now();
        let mut d = DialogFocus { opening: true, first: Some(start), input: Some(12), ..Default::default() };
        d.focus = SteamFocus { attempts: 3, last_window: 5, last: Some(start) };
        let now = start + Duration::from_millis(16);
        assert!(!d.ready(5, now, Some(13)));
        d.confirmed = true;
        assert!(d.ready(5, now, Some(13)));
        d.opening = false;
        assert!(!d.ready(5, now, Some(13)));
        d.opening = true;
        d.focus.attempts = DIALOG_LIMIT;
        assert!(!d.ready(5, now, Some(13)));
    }

    #[test]
    fn a_brief_activation_is_not_permission_to_start_the_next_install() {
        assert!(settled_desktop(0, 1));
        let last = 6_647; // Steam returned focus after the Metro wizard.
        assert!(!settled_desktop(last, last - 1));
        assert!(!settled_desktop(last, last + 239));
        assert!(settled_desktop(last, last + 240));
        assert!(!settled_desktop(last + 225, last + 240));
    }

    #[test]
    fn an_explicit_switch_takes_precedence_even_before_the_first_request() {
        let start = Instant::now();
        let mut switch = WindowSwitch::default();
        switch.record(start, false, false, false);
        assert!(!switch.recent(start));
        switch.record(start, true, true, false);
        assert!(switch.recent(start + Duration::from_millis(47)));
        assert!(!switch.recent(start + Duration::from_millis(300)));
        let release = start + Duration::from_secs(1);
        switch.record(release, false, false, false);
        assert!(switch.recent(release));
        let click = start + Duration::from_secs(2);
        switch.record(click, false, false, true);
        assert!(switch.recent(click));
    }

    #[test]
    fn an_activation_only_wakes_the_watcher() {
        let (wake, signal) = sync_channel(1);
        wake.try_send(()).unwrap();
        assert!(!command_finished(&signal, &AtomicBool::new(false)));
        assert!(wake.try_send(()).is_ok());
    }

    #[test]
    fn closing_is_observed_even_when_an_activation_is_pending() {
        let (wake, signal) = sync_channel(1);
        let closing = AtomicBool::new(false);
        wake.try_send(()).unwrap();
        closing.store(true, Ordering::Release);
        assert!(matches!(wake.try_send(()), Err(std::sync::mpsc::TrySendError::Full(()))));
        assert!(command_finished(&signal, &closing));
    }

    #[test]
    fn changing_windows_does_not_restart_the_budget() {
        let mut focus = SteamFocus { attempts: 1, last_window: 11, last: Some(Instant::now()) };
        assert!(!focus.ready(11, Duration::from_millis(16)));
        assert!(focus.ready(12, Duration::from_millis(16)));
        assert!(focus.ready(11, Duration::from_millis(64)));
        focus.attempts = 3;
        assert!(!focus.ready(12, Duration::from_secs(2)));
    }

    fn requested(dialog: &mut DialogFocus, at: Instant, window: isize) {
        assert!(dialog.ready(window, at, Some(7)));
        dialog.first.get_or_insert(at);
        dialog.input = Some(7);
        dialog.focus.attempts += 1;
        dialog.focus.last_window = window;
        dialog.focus.last = Some(at);
        dialog.confirmed = false;
    }

    #[test]
    fn dialog_trace_keeps_each_confirmed_return_between_polls() {
        let mut d = DialogFocus::default();
        let mut trace = Trace::new(286690);
        let t = Instant::now();
        d.observe_host(&mut trace);
        assert_eq!(d.returns, 0);
        for (ms, window) in [(0, 11), (16, 12), (31, 11)] {
            trace.observe(Phase::Dialog, Owner::Steam);
            requested(&mut d, t + Duration::from_millis(ms), window);
            d.observe_host(&mut trace);
        }
        d.observe_host(&mut trace);
        assert_eq!(d.returns, 3);
        let host = (Phase::Dialog, Owner::Aster);
        let steam = (Phase::Dialog, Owner::Steam);
        assert!(trace.transitions().eq([host, steam, host, steam, host, steam, host]));
    }

    #[test]
    fn dialog_trace_never_infers_a_return_from_a_request() {
        let mut d = DialogFocus::default();
        let mut trace = Trace::new(286690);
        let t = Instant::now();
        for (ms, window) in [(0, 11), (16, 12)] {
            trace.observe(Phase::Dialog, Owner::Steam);
            requested(&mut d, t + Duration::from_millis(ms), window);
        }
        assert_eq!(d.returns, 0);
        trace.observe(Phase::Handoff, Owner::Steam);
        trace.observe(Phase::Handoff, Owner::Aster);
        assert!(trace.transitions().eq([
            (Phase::Dialog, Owner::Aster),
            (Phase::Dialog, Owner::Steam),
            (Phase::Handoff, Owner::Steam),
            (Phase::Handoff, Owner::Aster),
        ]));
    }

    #[test]
    fn popup_can_reactivate_after_library_and_a_confirmed_return() {
        // Metro 187. Two prompt handbacks, followed by two foreground
        // events for the same popup. A duplicate event is not a handback.
        let t = Instant::now();
        let mut d = DialogFocus::default();
        let mut trace = Trace::new(286690);
        for (ms, window) in [(0, 11), (15, 12), (32, 11)] {
            requested(&mut d, t + Duration::from_millis(ms), window);
            d.observe_host(&mut trace);
            d.observe_host(&mut trace);
        }
        assert_eq!(d.returns, 3);
        let again = t + Duration::from_millis(47);
        assert!(!d.ready(11, again, Some(8)));
        assert!(!d.ready(11, again, None));
        requested(&mut d, again, 11);
        assert!(!d.ready(11, again, Some(7)));
        d.observe_host(&mut trace);
        requested(&mut d, again + POLL, 11);
        d.observe_host(&mut trace);
        assert!(!d.ready(12, t + Duration::from_millis(300), Some(7)));
    }

    #[test]
    fn a_missed_acknowledgement_has_one_short_retry_window() {
        let t = Instant::now();
        let mut d = DialogFocus::default();
        for (ms, window) in [(0, 11), (15, 12), (32, 11)] {
            requested(&mut d, t + Duration::from_millis(ms), window);
        }
        assert!(!d.ready(11, t + Duration::from_millis(47), Some(7)));
        assert!(d.ready(11, t + Duration::from_millis(96), Some(7)));
        assert!(!d.ready(11, t + DIALOG_BURST, Some(7)));
        d.input = None;
        assert!(!d.ready(11, t + Duration::from_millis(96), None));
    }

    #[test]
    fn new_wizard_waits_for_main_after_a_panel_launch_or_license() {
        assert!(install_surface_available(true, false, false, false));
        assert!(!install_surface_available(false, false, false, false));
        assert!(!install_surface_available(true, true, false, false));
        assert!(!install_surface_available(true, false, true, false));
        assert!(!install_surface_available(true, false, false, true));
    }

    #[test]
    fn a_flash_of_aster_between_steam_windows_does_not_finish_the_handoff() {
        let mut h = Handoff::default();
        for (ms, host) in [(0, true), (15, false), (31, true), (80, false), (453, false), (500, true), (739, true)] {
            assert!(!h.settled(Duration::from_millis(ms), host));
        }
        assert!(h.settled(Duration::from_millis(740), true));
    }

    #[test]
    fn a_slow_popup_cannot_consume_the_final_recovery() {
        let last = Handoff::retry_after(1) + Handoff::retry_after(2);
        assert!(last > Duration::from_millis(453));
        assert!(last + STABLE < HANDOFF_LIMIT);
    }

    #[test]
    fn an_unknown_foreground_never_counts_as_a_success() {
        let mut h = Handoff::default();
        assert!(!h.settled(Duration::ZERO, true));
        assert!(!h.settled(STABLE, false));
        assert!(!h.settled(HANDOFF_LIMIT, false));
    }
}
