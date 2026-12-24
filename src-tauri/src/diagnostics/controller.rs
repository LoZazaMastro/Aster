//! Anonymous, bounded observations from the native gamepad poller.
#![cfg_attr(not(windows), allow(dead_code))]
use std::time::Instant;
use serde::{Deserialize, Serialize};
use super::{DiagnosticEvent, Stage};

const BUCKETS: [u32; 5] = [0, 1000, 5000, 15000, 60000];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Event { Added, Removed, Relinked, Mirrored, Idle, Resumed, Gameplay, Navigation }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Links {
    pub(crate) wired: u8,
    pub(crate) wireless: u8,
    pub(crate) unknown: u8,
    pub(crate) mirrored: u8,
    pub(crate) low: bool,
}

impl Links {
    fn pads(self) -> u8 { self.wired.saturating_add(self.wireless).saturating_add(self.unknown) }
}

pub(crate) fn low_battery(battery: crate::pad_battery::PadBattery) -> bool {
    use crate::pad_battery::{BatteryLevel, PadBattery};
    match battery {
        PadBattery::Level { level: BatteryLevel::Low | BatteryLevel::Empty, .. } => true,
        PadBattery::Percent { percent, charging: false, .. } => (0.0..=15.0).contains(&percent),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Observation {
    event: Event, pads: u8, wired: u8, wireless: u8, unknown: u8, mirrored: u8,
    overlay: bool, gameplay: bool, bridge_requested: bool, after_ms: u32, low_battery: bool,
}

impl Observation {
    fn valid(&self) -> bool {
        self.pads <= 16 && self.mirrored <= 16 &&
        u16::from(self.wired) + u16::from(self.wireless) + u16::from(self.unknown) == u16::from(self.pads) &&
        BUCKETS.contains(&self.after_ms) && !(self.overlay && self.gameplay) &&
        match self.event {
            Event::Idle | Event::Resumed => self.pads > 0 && self.overlay && self.after_ms >= 5000,
            Event::Gameplay => self.gameplay && self.pads + self.mirrored > 0,
            Event::Navigation => !self.gameplay && self.pads + self.mirrored > 0,
            Event::Added | Event::Relinked => self.pads > 0 && self.after_ms == 0,
            Event::Mirrored => self.after_ms == 0,
            Event::Removed => true,
        }
    }
}

pub(super) fn observation(text: &str) -> Option<Stage> {
    let json = text.strip_prefix("controller: ")?;
    if json.len() > 512 { return None; }
    let data: Observation = serde_json::from_str(json).ok()?;
    data.valid().then_some(Stage::Controller { data })
}

#[derive(Default)]
struct Activity {
    links: Links,
    last_change: Option<Instant>,
    overlay: Option<u32>,
    idle_since: Option<Instant>,
    reported_idle: bool,
    gameplay: bool,
    // At most twenty observations in any rolling minute.
    recent: [Option<Instant>; 20],
    slot: usize,
}

impl Activity {
    fn sample(&mut self, now: Instant, links: Option<Links>, active: bool, overlay: Option<u32>,
              gameplay: bool, bridge_requested: bool, mut emit: impl FnMut(Observation)) {
        let old = self.links;
        let links = links.unwrap_or(old);
        self.links = links;
        let pads = links.pads();
        let age = |at: Option<Instant>| at.map_or(0, |time| now.saturating_duration_since(time).as_millis());
        let mut send = |event, elapsed: u128| {
            if age(self.recent[self.slot]) < 60000 && self.recent[self.slot].is_some() { return; }
            let after_ms = BUCKETS.into_iter().rev().find(|&v| elapsed >= u128::from(v)).unwrap_or(0);
            let record = Observation {
                event, pads, wired: links.wired, wireless: links.wireless, unknown: links.unknown,
                mirrored: links.mirrored, overlay: overlay.is_some(), gameplay, bridge_requested, after_ms,
                low_battery: if event == Event::Removed { old.low } else { links.low },
            };
            if record.valid() {
                self.recent[self.slot] = Some(now);
                self.slot = (self.slot + 1) % self.recent.len();
                emit(record);
            }
        };
        let changed = (old.wired, old.wireless, old.unknown) != (links.wired, links.wireless, links.unknown);
        if changed {
            if pads < old.pads() { send(Event::Removed, age(self.last_change)); }
            else if pads > old.pads() { send(Event::Added, 0); }
            else { send(Event::Relinked, 0); }
            self.last_change = (pads > 0).then_some(now);
        }
        if old.mirrored != links.mirrored { send(Event::Mirrored, 0); }
        if self.gameplay != gameplay {
            self.gameplay = gameplay;
            send(if gameplay { Event::Gameplay } else { Event::Navigation }, age(self.last_change));
        }
        if changed || overlay != self.overlay {
            self.overlay = overlay;
            self.idle_since = overlay.filter(|_| pads > 0).map(|_| now);
            self.reported_idle = false;
        }
        if active && pads > 0 {
            self.last_change = Some(now);
            if self.reported_idle { send(Event::Resumed, age(self.idle_since)); }
            self.reported_idle = false;
            self.idle_since = overlay.map(|_| now);
        } else if !self.reported_idle && age(self.idle_since) >= 5000 {
            send(Event::Idle, age(self.idle_since));
            self.reported_idle = true;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Front { Aster, Game, Other, Unknown }

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Summary {
    elapsed_ms: u32, presses: u32, game_presses: u32, other_presses: u32, unknown_presses: u32,
    focus_losses: u32, first_outside_ms: Option<u32>, acquired: bool, detached: bool, dashboard: bool,
    game_observed: bool, store: Option<String>, catalog_id: Option<u64>,
}

impl Summary {
    fn valid(&self) -> bool {
        let outside = u64::from(self.game_presses) + u64::from(self.other_presses);
        if outside + u64::from(self.unknown_presses) > u64::from(self.presses)
            || (outside > 0) != self.first_outside_ms.is_some()
            || self.first_outside_ms.is_some_and(|ms| ms > self.elapsed_ms)
            || (!self.acquired && (self.focus_losses != 0 ||
                outside + u64::from(self.unknown_presses) != u64::from(self.presses)))
            || (!self.game_observed && (self.game_presses != 0 || self.store.is_some())) { return false; }
        match (&self.store, self.catalog_id) {
            (None, None) => true,
            (Some(store), Some(id)) => super::store_game(&format!("{store}:{id}")) == Some((store.as_str(), Some(id))),
            _ => false,
        }
    }
}

// Older independent input logs contain free text. Read only new summaries.
pub(super) fn panel(line: &str) -> Option<DiagnosticEvent> {
    let (time, json) = line.split_once(" panel-summary: ")?;
    if json.len() > 640 { return None; }
    let unix_seconds = time.parse::<u64>().ok().filter(|v| *v > 0)?;
    let data: Summary = serde_json::from_str(json).ok()?;
    data.valid().then_some(DiagnosticEvent { unix_seconds, stage: Stage::ControllerPanel { data } })
}

struct Panel {
    ticket: u32, since: Instant, last_buttons: u32, last_known: Front, summary: Summary,
    launch: Option<super::launch_timeline::Clock>,
    game: Option<(u32, u64)>,
}

impl Panel {
    fn step(&mut self, now: Instant, buttons: u32, front: Front) {
        let fresh = (buttons & !self.last_buttons).count_ones();
        self.last_buttons = buttons;
        let summary = &mut self.summary;
        summary.presses = summary.presses.saturating_add(fresh);
        if front == Front::Unknown {
            summary.unknown_presses = summary.unknown_presses.saturating_add(fresh);
            return;
        }
        if front == Front::Aster { summary.acquired = true; }
        else {
            if self.last_known == Front::Aster { summary.focus_losses = summary.focus_losses.saturating_add(1); }
            if fresh != 0 {
                summary.first_outside_ms.get_or_insert(elapsed(self.since, now));
                let count = if front == Front::Game { &mut summary.game_presses } else { &mut summary.other_presses };
                *count = count.saturating_add(fresh);
            }
        }
        self.last_known = front;
    }
}

fn elapsed(start: Instant, now: Instant) -> u32 {
    now.saturating_duration_since(start).as_millis().min(u128::from(u32::MAX)) as u32
}

enum Record { Controller(Observation), Opened, FirstOutside(u32), Closed(Summary, Option<(u32, u64)>) }

pub(crate) struct Presentation {
    pub(crate) ticket: u32, pub(crate) dashboard: bool, pub(crate) detached: bool,
    pub(crate) game: Option<(u32, u64)>, pub(crate) front: Front,
}

pub(crate) struct Watch {
    activity: Activity,
    panel: Option<Panel>,
    output: std::sync::mpsc::SyncSender<Record>,
}

#[cfg(windows)]
impl Watch {
    pub(crate) fn new() -> Self {
        let (output, records) = std::sync::mpsc::sync_channel(32);
        // File I/O and process-to-catalog lookups never run under the SDL poller's locks.
        let _ = std::thread::Builder::new().name("Aster controller log".into()).spawn(move || {
            for record in records {
                match record {
                    Record::Controller(sample) => {
                        if let Ok(json) = serde_json::to_string(&sample) { crate::log::info(&format!("controller: {json}")); }
                    }
                    Record::Opened => crate::log::panel_input("panel-visible"),
                    Record::FirstOutside(ms) => crate::log::panel_input(&format!("panel-first-outside after_ms={ms}")),
                    Record::Closed(mut summary, game) => {
                        if let Some((pid, created)) = game {
                            if let Some(id) = crate::launcher::window_game_id(pid)
                                .filter(|_| crate::launch_curtain::live_process_creation(pid) == Some(created))
                            {
                                if let Some((store, Some(number))) = super::store_game(&id) {
                                    summary.store = Some(store.to_owned());
                                    summary.catalog_id = Some(number);
                                }
                            }
                        }
                        if let Ok(json) = serde_json::to_string(&summary) { crate::log::panel_input(&format!("panel-summary: {json}")); }
                    }
                }
            }
        });
        Self { activity: Activity::default(), panel: None, output }
    }
}

impl Watch {
    pub(crate) fn sample(&mut self, now: Instant, links: Option<Links>, active: bool, buttons: u32,
                         panel: Option<Presentation>, gameplay: bool, bridge_requested: bool) {
        let ticket = panel.as_ref().map(|p| p.ticket);
        // Promoting a visible popup to the dashboard keeps its ticket.
        // Split the two focus intervals, retaining the button edge baseline.
        let promoted = self.panel.as_ref().zip(panel.as_ref())
            .filter(|(old, next)| old.ticket == next.ticket && old.summary.dashboard != next.dashboard)
            .map(|(old, _)| old.last_buttons);
        if self.panel.as_ref().map(|p| p.ticket) != ticket || promoted.is_some() {
            if let Some(mut old) = self.panel.take() {
                old.summary.elapsed_ms = elapsed(old.since, now);
                if let Some(clock) = old.launch {
                    clock.panel(now, old.summary.dashboard, super::launch_timeline::Input {
                        elapsed_ms: old.summary.elapsed_ms, acquired: old.summary.acquired,
                        game_presses: old.summary.game_presses, other_presses: old.summary.other_presses,
                        unknown_presses: old.summary.unknown_presses,
                    });
                }
                let _ = self.output.try_send(Record::Closed(old.summary, old.game));
            }
            if let Some(ref p) = panel {
                let _ = self.output.try_send(Record::Opened);
                self.panel = Some(Panel { ticket: p.ticket, since: now, last_buttons: promoted.unwrap_or(buttons), last_known: Front::Unknown,
                    launch: super::launch_timeline::current(),
                    game: p.game, summary: Summary { dashboard: p.dashboard, detached: p.detached,
                        game_observed: p.game.is_some(), ..Summary::default() } });
            }
        }
        if let (Some(old), Some(p)) = (&mut self.panel, panel) {
            if old.game != p.game && p.game.is_some() {
                old.game = p.game;
                old.summary.game_observed = true;
            }
            let first = old.summary.first_outside_ms.is_none();
            old.step(now, buttons, p.front);
            if first {
                if let Some(ms) = old.summary.first_outside_ms { let _ = self.output.try_send(Record::FirstOutside(ms)); }
            }
        }
        self.activity.sample(now, links, active, ticket, gameplay, bridge_requested,
            |event| { let _ = self.output.try_send(Record::Controller(event)); });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;
    use std::time::Duration;

    fn wireless() -> Links { Links { wireless: 1, ..Links::default() } }
    fn visible(ticket: u32, front: Front) -> Option<Presentation> {
        Some(Presentation { ticket, front, dashboard: false, detached: true, game: Some((7, 42)) })
    }

    #[test]
    fn idle_requires_five_seconds_on_the_same_visible_panel() {
        let start = Instant::now();
        let mut activity = Activity::default();
        let mut events = Vec::new();
        let mut send = |ms, ticket, active| activity.sample(start + Duration::from_millis(ms), Some(wireless()),
            active, ticket, false, false, |event| events.push((event.event, event.after_ms)));
        send(0, None, false);
        send(60000, Some(1), false);
        send(64999, Some(2), false);
        send(65000, Some(2), false);
        send(69999, Some(2), false);
        send(75000, Some(2), false);
        send(80000, Some(2), true);
        send(90000, None, false);
        assert_eq!(events, [(Event::Added, 0), (Event::Idle, 5000), (Event::Resumed, 15000)]);
    }

    #[test]
    fn changed_counts_do_not_infer_who_captured_the_pad() {
        let start = Instant::now();
        let mut activity = Activity::default();
        let mut events = Vec::new();
        for (i, links) in [Links { low: true, ..wireless() }, Links { mirrored: 1, ..Links::default() },
            Links::default(), Links { wired: 1, ..Links::default() }, wireless()].into_iter().enumerate() {
            activity.sample(start + Duration::from_secs(i as u64), Some(links), false, None, false, true, |e| events.push(e));
        }
        assert_eq!(events.iter().map(|e| e.event).collect::<Vec<_>>(), [Event::Added, Event::Removed,
            Event::Mirrored, Event::Mirrored, Event::Added, Event::Relinked]);
        assert!(events[1].low_battery && events[1].bridge_requested);
        assert_eq!(events[1].after_ms, 1000);
    }

    #[test]
    fn pad_events_have_a_rolling_minute_limit() {
        let mut log = Activity::default();
        let mut observations = Vec::new();
        let start = Instant::now();
        for i in 0..800u64 {
            let links = if i % 2 == 0 { wireless() } else { Links::default() };
            log.sample(start + Duration::from_millis(i * 100), Some(links), false, None, false, false,
                |_| observations.push(i * 100));
        }
        assert_eq!(observations.len(), 40);
        assert!(observations.windows(21).all(|row| row[20] - row[0] >= 60000));
    }

    #[test]
    fn controller_json_keeps_only_valid_anonymous_observations() {
        let data = Observation { event: Event::Added, pads: 1, wired: 0, wireless: 1, unknown: 0, mirrored: 0,
            overlay: true, gameplay: false, bridge_requested: false, after_ms: 0, low_battery: true };
        let text = format!("controller: {}", serde_json::to_string(&data).unwrap());
        assert!(observation(&text).is_some());
        for bad in [text.replace("added", "captured"), text.replace("\"pads\":1", "\"pads\":9"),
            text.replace('{', "{\"button\":1,"), text.replace('{', "{\"guid\":2,"), text.replace("added", "idle")] {
            assert!(observation(&bad).is_none());
        }
    }

    #[test]
    fn promotion_splits_panel_samples_without_recounting_held_buttons() {
        let start = Instant::now();
        let (output, records) = sync_channel(8);
        let mut watch = Watch { output, panel: None, activity: Activity::default() };
        for (ms, dashboard, buttons) in [(0, false, 1), (10, false, 3), (30, true, 7), (40, true, 7)] {
            let mut shown = visible(7, Front::Aster).unwrap();
            shown.dashboard = dashboard;
            shown.detached = !dashboard;
            watch.sample(start + Duration::from_millis(ms), None, false, buttons, Some(shown), false, false);
        }
        watch.sample(start + Duration::from_millis(100), None, false, 0, None, false, false);
        let summaries: Vec<_> = records.try_iter().filter_map(|row| match row {
            Record::Closed(data, _) => Some((data.dashboard, data.detached, data.elapsed_ms, data.presses)),
            _ => None,
        }).collect();
        assert_eq!(summaries, [(false, true, 30, 1), (true, false, 70, 1)]);
    }

    #[test]
    fn panel_summary_counts_edges_and_separates_unknown_focus() {
        let start = Instant::now();
        let (output, records) = sync_channel(8);
        let mut watch = Watch { output, panel: None, activity: Activity::default() };
        for (ms, ticket, buttons, front) in [(0, 1, 1, Front::Aster), (20, 1, 1, Front::Aster),
            (40, 1, 2, Front::Unknown), (80, 1, 4, Front::Game), (90, 1, 4, Front::Game),
            (100, 1, 3, Front::Other), (110, 1, 0, Front::Aster), (120, 1, 8, Front::Aster),
            (150, 2, 8, Front::Aster)] {
            watch.sample(start + Duration::from_millis(ms), None, false, buttons, visible(ticket, front), false, false);
        }
        assert!(matches!(records.try_recv(), Ok(Record::Opened)));
        assert!(matches!(records.try_recv(), Ok(Record::FirstOutside(80))));
        let Record::Closed(summary, _) = records.try_recv().unwrap() else { panic!() };
        assert!(summary.valid());
        assert_eq!((summary.presses, summary.game_presses, summary.other_presses, summary.unknown_presses), (5, 1, 2, 1));
        assert_eq!((summary.elapsed_ms, summary.first_outside_ms, summary.focus_losses), (150, Some(80), 1));
        let line = format!("42 panel-summary: {}", serde_json::to_string(&summary).unwrap());
        assert!(panel(&line).is_some());
        assert!(panel(&line.replace('{', "{\"name\":\"private\",")).is_none());
        assert!(panel("42 Control Center input: A pressed, in front: name.exe").is_none());
        watch.sample(start + Duration::from_millis(200), None, false, 8, None, false, false);
        assert!(matches!(records.try_recv(), Ok(Record::Opened)));
        let Record::Closed(next, _) = records.try_recv().unwrap() else { panic!() };
        assert_eq!((next.elapsed_ms, next.presses), (50, 0));
    }

    #[test]
    fn panel_rejects_personal_or_inconsistent_fields() {
        let mut summary = Summary { game_observed: true, store: Some("steam".into()), catalog_id: Some(42), ..Summary::default() };
        assert!(summary.valid());
        summary.catalog_id = Some(76_561_197_960_265_729);
        assert!(!summary.valid());
        summary.catalog_id = Some(42);
        summary.store = Some("custom".into());
        assert!(!summary.valid());
        summary.store = Some("gog".into());
        summary.game_presses = 1;
        assert!(!summary.valid());
        summary.first_outside_ms = Some(200);
        summary.presses = 1;
        assert!(!summary.valid());
        summary.elapsed_ms = 250;
        assert!(summary.valid());
    }
}
