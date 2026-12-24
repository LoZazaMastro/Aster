//! Launch observations from this process only. The first rendered frame is
//! not observable here: "window-ready" confirms the settled foreground window.
use serde::Serialize;
use std::{collections::VecDeque, sync::Mutex, time::Instant};

const LAUNCHES: usize = 8;
const EVENTS: usize = 48;
static HISTORY: Mutex<VecDeque<Trace>> = Mutex::new(VecDeque::new());

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Clock {
    serial: u64,
    start: Instant,
}

// A configured launcher is context, not proof it caused a timeout.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Partner { Ea, Ubisoft, Rockstar, Red, BattleNet }

// Only bounded, in-memory operations under this lock (8 launches × 48
// events). Perform platform queries, journal writes and serialization outside.
// An export must not lose a dispatch or the last event of a returning game.
fn history_guard() -> std::sync::MutexGuard<'static, VecDeque<Trace>> {
    HISTORY.lock().unwrap_or_else(|e| e.into_inner())
}

impl Clock {
    pub(crate) fn partner(self, partner: Partner) {
        if let Some(trace) = history_guard().iter_mut().rev().find(|t| t.clock == self) {
            trace.partner = Some(partner);
        }
    }

    pub(crate) fn new(serial: u64, start: Instant) -> Self { Self { serial, start } }

    pub(crate) fn dispatched(self, id: &str, now: Instant) {
        let Some(elapsed) = now.checked_duration_since(self.start) else { return };
        let mut history = history_guard();
        let ms = elapsed.as_millis().min(u128::from(u32::MAX)) as u32;
        append(&mut history, self, Event { ms, kind: Kind::Dispatch, input: None });
        if let Some(trace) = history.back_mut().filter(|t| t.clock == self) {
            (trace.store, trace.catalog_id) = super::store_game(id).map_or((None, None), |(s, n)| (Some(s), n));
            if let (Some("steam"), Some(appid)) = (trace.store, trace.catalog_id) {
                drop(history);
                super::journal::launch(appid as u32);
            }
        }
    }

    pub(crate) fn record(self, kind: Kind, now: Instant) {
        self.push(kind, now, None);
    }

    fn push(self, kind: Kind, now: Instant, input: Option<Input>) {
        let Some(elapsed) = now.checked_duration_since(self.start) else { return };
        let row = Event { ms: elapsed.as_millis().min(u128::from(u32::MAX)) as u32, kind, input };
        append(&mut history_guard(), self, row);
    }

    pub(super) fn panel(self, now: Instant, dashboard: bool, input: Input) {
        self.push(if dashboard { Kind::ManagerSampleEnd } else { Kind::PanelSampleEnd }, now, Some(input));
    }
}

// A panel may still belong to the previous game when a new curtain starts.
// In that case the window snapshot is useful, but its launch is ambiguous.
fn resolve_clock(history: &VecDeque<Trace>, active: Option<Clock>, game: Option<Instant>) -> Option<Clock> {
    let Some(start) = game else { return active };
    let mut clocks = history.iter().map(|t| t.clock).filter(|c| c.start == start);
    let clock = clocks.next()?;
    (clocks.next().is_none() && active.is_none_or(|a| a == clock)).then_some(clock)
}

// Once a panel is released, its presentation is gone. The foreground can
// already belong to another game or be empty during a display mode change.
// Bind the observation to the request while it still owns the presentation.
pub(crate) fn closing_panel(ticket: Option<u32>, owner: impl Fn() -> Option<u32>) -> Option<Clock> {
    closing_clock(ticket, owner, current)
}

fn closing_clock(ticket: Option<u32>, owner: impl Fn() -> Option<u32>, read: impl FnOnce() -> Option<Clock>) -> Option<Clock> {
    let ticket = ticket?;
    if owner() != Some(ticket) { return None; }
    let clock = read()?;
    (owner() == Some(ticket)).then_some(clock)
}

#[test]
fn closing_clock_belongs_only_to_the_request_being_released() {
    use std::cell::Cell;
    let owner = Cell::new(Some(7));
    let clock = Clock::new(1, Instant::now());
    let saved = closing_clock(Some(7), || owner.get(), || Some(clock));
    owner.set(None);
    assert!(saved == Some(clock));
    assert!(closing_clock(Some(7), || owner.get(), || panic!()).is_none());
    assert!(closing_clock(None, || None, || panic!()).is_none());
    owner.set(Some(7));
    assert!(closing_clock(Some(7), || owner.get(), || { owner.set(Some(8)); Some(clock) }).is_none());
    assert!(closing_clock(Some(7), || owner.get(), || panic!()).is_none());
}

pub(super) fn current() -> Option<Clock> {
    #[cfg(windows)]
    {
        let active = crate::launch_curtain::diagnostic_clock().ok()?;
        let game = crate::launcher::diagnostic_game_start().ok()?;
        if active != crate::launch_curtain::diagnostic_clock().ok()? { return None; }
        let history = history_guard();
        resolve_clock(&history, active, game)
    }
    #[cfg(not(windows))]
    { None }
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Kind {
    Dispatch, SurfaceChange, SurfaceLimit, WindowReady, ManagerRequest, ManagerFocusRecovered,
    PanelRequest, PopupOpen, MainOpen, PanelClose, FocusLost, LaunchFocus,
    FocusRecovered, FocusDenied, BlurDismissed, BlurSuperseded, WindowLost,
    PanelSampleEnd, ManagerSampleEnd,
    SteamLicense, SteamProductKey, SteamOptions, SteamModalCovered, LauncherPage,
    LauncherClosed, WindowTimeout, ProcessExitedEarly,
    PartnerFront, PartnerHandoffRequested, HandoffTimeout, LauncherOpenAtTimeout,
}

fn window_kind(stage: &str) -> Option<Kind> {
    Some(match stage {
        "dashboard-request" => Kind::ManagerRequest,
        "dashboard-focus-recovered" => Kind::ManagerFocusRecovered,
        "overlay-request" => Kind::PanelRequest,
        "overlay-open" => Kind::PopupOpen,
        "main-overlay-open" => Kind::MainOpen,
        "overlay-close" => Kind::PanelClose,
        "overlay-focus-lost" => Kind::FocusLost,
        "overlay-launch-focus" => Kind::LaunchFocus,
        "overlay-focus-recovered" => Kind::FocusRecovered,
        "overlay-focus-denied" => Kind::FocusDenied,
        "overlay-blur-dismissed" => Kind::BlurDismissed,
        "overlay-blur-superseded" => Kind::BlurSuperseded,
        "overlay-window-lost" => Kind::WindowLost,
        "partner-window" => Kind::PartnerFront,
        _ => return None,
    })
}

pub(super) fn window(stage: &str, now: Instant) {
    if let Some(kind) = window_kind(stage) {
        if let Some(clock) = current() { clock.record(kind, now); }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Input {
    pub(super) elapsed_ms: u32,
    pub(super) acquired: bool,
    pub(super) game_presses: u32,
    pub(super) other_presses: u32,
    pub(super) unknown_presses: u32,
}

#[derive(Clone, Copy, Serialize)]
struct Event {
    ms: u32,
    kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    input: Option<Input>,
}

#[derive(Clone)]
struct Trace {
    clock: Clock,
    store: Option<&'static str>,
    catalog_id: Option<u64>,
    requested_unix_ms: u64,
    dispatch_unix_ms: u64,
    partner: Option<Partner>,
    rows: VecDeque<Event>,
    truncated: bool,
}

fn append(history: &mut VecDeque<Trace>, clock: Clock, event: Event) {
    // Only the launch path creates traces. A late panel cannot revive an
    // evicted launch, and only the opening ticket can tie it to a trace.
    if event.kind == Kind::Dispatch {
        if history.iter().any(|trace| trace.clock == clock) { return; }
        if history.len() == LAUNCHES { history.pop_front(); }
        let dispatch_unix_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default().as_millis() as u64;
        history.push_back(Trace { clock, store: None, catalog_id: None,
            requested_unix_ms: dispatch_unix_ms.saturating_sub(u64::from(event.ms)), dispatch_unix_ms,
            rows: VecDeque::with_capacity(EVENTS), partner: None, truncated: false });
    }
    let Some(trace) = history.iter_mut().rev().find(|trace| trace.clock == clock) else { return };
    if event.kind == Kind::SurfaceLimit { trace.truncated = true; }
    if trace.rows.len() == EVENTS {
        // Keep the launch origin and first settled window across repeated
        // panel cycles. Nothing else is inferred from an incomplete timeline.
        let ready = trace.rows.iter().position(|row| row.kind == Kind::WindowReady);
        let oldest = if ready == Some(1) { 2 } else { 1 };
        trace.rows.remove(oldest);
        trace.truncated = true;
    }
    trace.rows.push_back(event);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Report {
    launch: u64,
    store: Option<&'static str>,
    catalog_id: Option<u64>,
    requested_unix_ms: u64,
    dispatch_unix_ms: u64,
    truncated: bool,
    window_ready_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    partner: Option<Partner>,
    manager_requests: usize,
    manager_lead_ms: Option<u32>,
    surface_changes_before_ready: Option<usize>,
    events: Vec<Event>,
}

impl Trace {
    fn report(self) -> Report {
        let mut events: Vec<_> = self.rows.into_iter().collect();
        events.sort_by_key(|row| row.ms);
        let ready = events.iter().position(|row| row.kind == Kind::WindowReady);
        let complete = ready.filter(|_| !self.truncated);
        let manager_lead_ms = complete.and_then(|i| events[..i].iter().rev()
            .find(|row| row.kind == Kind::ManagerRequest).map(|request| events[i].ms - request.ms));
        Report {
            partner: self.partner, launch: self.clock.serial, store: self.store, catalog_id: self.catalog_id,
            requested_unix_ms: self.requested_unix_ms, dispatch_unix_ms: self.dispatch_unix_ms, truncated: self.truncated,
            window_ready_ms: ready.map(|i| events[i].ms),
            manager_requests: events.iter().filter(|row| row.kind == Kind::ManagerRequest).count(),
            manager_lead_ms,
            surface_changes_before_ready: complete.map(|i| events[..i].iter().filter(|row| row.kind == Kind::SurfaceChange).count()),
            events,
        }
    }
}

pub(super) fn snapshot() -> Vec<Report> {
    let traces = history_guard().clone();
    traces.into_iter().map(Trace::report).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(ms: u32, kind: Kind) -> Event { Event { ms, kind, input: None } }

    #[test]
    fn late_panels_preserve_dispatch_and_first_ready() {
        let mut history = VecDeque::new();
        let c = Clock::new(1, Instant::now());
        append(&mut history, c, event(1, Kind::Dispatch));
        append(&mut history, c, event(2, Kind::SurfaceChange));
        append(&mut history, c, event(3, Kind::WindowReady));
        for ms in 4..=120 { append(&mut history, c, event(ms, Kind::ManagerRequest)); }
        let report = history.pop_front().unwrap().report();
        assert!(report.truncated && report.events.len() == EVENTS);
        assert!(report.events[0].kind == Kind::Dispatch && report.events[1].kind == Kind::WindowReady);
        assert_eq!((report.window_ready_ms, report.manager_lead_ms, report.surface_changes_before_ready),
            (Some(3), None, None));
        assert_eq!(report.events.last().unwrap().ms, 120);
        assert_eq!(report.manager_requests, EVENTS - 2);
    }

    #[test]
    fn panel_clock_rejects_conflicting_curtains_and_ambiguous_starts() {
        let mut history = VecDeque::new();
        let a = Clock::new(1, Instant::now());
        let b = Clock::new(2, a.start + std::time::Duration::from_secs(2));
        for c in [a, b] { append(&mut history, c, event(0, Kind::Dispatch)); }
        assert!(resolve_clock(&history, None, Some(a.start)) == Some(a));
        assert!(resolve_clock(&history, Some(b), None) == Some(b));
        assert!(resolve_clock(&history, Some(a), Some(a.start)) == Some(a));
        assert!(resolve_clock(&history, Some(b), Some(a.start)).is_none());
        history.pop_front();
        assert!(resolve_clock(&history, Some(b), Some(a.start)).is_none());
        append(&mut history, Clock::new(3, b.start), event(0, Kind::Dispatch));
        assert!(resolve_clock(&history, None, Some(b.start)).is_none());
        assert!(resolve_clock(&history, Some(b), Some(b.start)).is_none());
    }

    #[test]
    fn window_ready_is_not_a_frame_or_a_focus_recovery() {
        let clock = Clock::new(1, Instant::now());
        let mut history = VecDeque::new();
        for (ms, kind) in [(0, Kind::Dispatch), (12, Kind::ManagerRequest),
            (23, Kind::ManagerFocusRecovered), (18, Kind::SurfaceChange), (38, Kind::WindowReady)] {
            append(&mut history, clock, event(ms, kind));
        }
        let report = history.pop_front().unwrap().report();
        assert_eq!((report.manager_requests, report.manager_lead_ms, report.surface_changes_before_ready), (1, Some(26), Some(1)));
        assert_eq!(report.events[2].ms, 18);
        for stage in ["display-change", "dpi-change", "game-window-ready", "other"] {
            assert!(window_kind(stage).is_none());
        }
        let value = serde_json::to_value(report).unwrap();
        assert_eq!(value["windowReadyMs"], 38);
        assert!(value.get("firstFrameMs").is_none());
    }

    #[test]
    fn a_late_panel_only_closes_its_original_trace() {
        let start = Instant::now();
        let mut h = VecDeque::new();
        let a = Clock::new(1, start);
        let b = Clock::new(2, start);
        append(&mut h, a, event(0, Kind::Dispatch));
        append(&mut h, b, event(1, Kind::Dispatch));
        append(&mut h, a, event(300, Kind::ManagerSampleEnd));
        assert_eq!((h[0].rows.len(), h[1].rows.len()), (2, 1));
        for n in 3..=10 { append(&mut h, Clock::new(n, start), event(0, Kind::Dispatch)); }
        append(&mut h, a, event(500, Kind::ManagerSampleEnd));
        assert_eq!(h.len(), LAUNCHES);
        assert!(h.iter().all(|t| t.rows.len() == 1 && t.clock.serial > 2));
    }

    #[test]
    fn partner_surfaces_and_wait_outcomes_are_fixed_codes() {
        assert!(window_kind("partner-window") == Some(Kind::PartnerFront));
        let clock = Clock::new(1, Instant::now());
        let mut history = VecDeque::new();
        for (ms, kind) in [(0, Kind::Dispatch), (900, Kind::PartnerFront), (1500, Kind::LauncherPage),
            (9000, Kind::PartnerHandoffRequested), (9400, Kind::WindowReady)] {
            append(&mut history, clock, event(ms, kind));
        }
        let value = serde_json::to_value(history.pop_front().unwrap().report()).unwrap();
        let kinds: Vec<String> = value["events"].as_array().unwrap().iter()
            .map(|e| e["kind"].as_str().unwrap().to_owned()).collect();
        assert_eq!(kinds, ["dispatch", "partner-front", "launcher-page", "partner-handoff-requested", "window-ready"]);
        assert_eq!(value["windowReadyMs"], 9400);
        for (kind, code) in [(Kind::HandoffTimeout, "handoff-timeout"), (Kind::LauncherOpenAtTimeout, "launcher-open-at-timeout"),
            (Kind::LauncherClosed, "launcher-closed"), (Kind::WindowTimeout, "window-timeout"),
            (Kind::ProcessExitedEarly, "process-exited-early")] {
            assert_eq!(serde_json::to_value(kind).unwrap(), code);
        }
        let text = value.to_string();
        assert!(!text.contains("title") && !text.contains('\\'));
    }

    #[test]
    fn truncated_trace_does_not_infer_missing_history() {
        let mut history = VecDeque::new();
        let c = Clock::new(1, Instant::now());
        append(&mut history, c, event(0, Kind::Dispatch));
        for ms in 1..=90 { append(&mut history, c, event(ms, Kind::ManagerRequest)); }
        append(&mut history, c, event(91, Kind::WindowReady));
        let report = history.pop_front().unwrap().report();
        assert!(report.truncated);
        assert_eq!(report.events.len(), EVENTS);
        assert!(report.manager_lead_ms.is_none() && report.surface_changes_before_ready.is_none());
    }
}
