//! Keep the boundary samples of each queue phase. Raw library identifiers are
//! only used for correlation in memory and never serialized.
use crate::install::Progress;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static HISTORY: LazyLock<Mutex<History>> = LazyLock::new(Default::default);
const CAPACITY: usize = 192;

/// Milestones reached by the installer, independent of the displayed percent.
#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Step {
    Account, Catalog, Manifest, Space, Depots, Payload, Support, Inventory, Registry,
    SteamQueue, SteamSurface, SteamClient, SteamBusy, SteamInstall, SteamDeferred, SteamLicense,
}

#[derive(Default)]
struct History {
    next: u64,
    active: HashMap<String, Sample>,
    finished: VecDeque<Sample>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Sample {
    operation: u64,
    store: Option<&'static str>,
    catalog_id: Option<u64>,
    update: bool,
    phase: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    step: Option<Step>,
    ahead: usize,
    bytes: u64,
    total: u64,
    // A resumed transfer may report a different byte budget. Preserve the
    // first sample even when later progress overtakes the pre-pause count.
    first_bytes: u64,
    first_total: u64,
    largest_counter_drop: u64,
    first_unix_ms: u64,
    last_unix_ms: u64,
    duration_ms: u64,
    unchanged_ms: u64,
    longest_unchanged_ms: u64,
    #[serde(skip)]
    since: Instant,
    #[serde(skip)]
    changed: Instant,
}

impl Sample {
    fn measure(&mut self, now: Instant) {
        self.duration_ms = now.saturating_duration_since(self.since).as_millis() as u64;
        self.unchanged_ms = now.saturating_duration_since(self.changed).as_millis() as u64;
        self.longest_unchanged_ms = self.longest_unchanged_ms.max(self.unchanged_ms);
    }
}

impl History {
    fn push(&mut self, sample: Sample) {
        if self.finished.len() >= CAPACITY { self.finished.pop_front(); }
        self.finished.push_back(sample);
    }

    fn step(&mut self, id: &str, step: Step, now: Instant, unix_ms: u64) {
        let Some(row) = self.active.get_mut(id) else { return };
        if row.step == Some(step) { return; }
        if row.update && !matches!(row.store, Some("epic" | "gog")) { return; }
        let steam = id.starts_with(crate::steam_install::ID_PREFIX);
        let allowed = match step {
            Step::SteamQueue | Step::SteamSurface | Step::SteamClient | Step::SteamBusy
            | Step::SteamInstall | Step::SteamDeferred | Step::SteamLicense =>
                steam && matches!(row.phase, "pending" | "confirming"),
            _ => !steam && matches!(row.phase, "downloading" | "installing"),
        };
        if !allowed {
            return;
        }
        if row.step.is_none() {
            row.step = Some(step);
            return;
        }
        row.measure(now);
        let previous = row.clone();
        row.step = Some(step);
        row.first_bytes = row.bytes;
        row.first_total = row.total;
        row.largest_counter_drop = 0;
        row.first_unix_ms = unix_ms;
        row.last_unix_ms = unix_ms;
        row.since = now;
        row.changed = now;
        row.duration_ms = 0;
        row.unchanged_ms = 0;
        row.longest_unchanged_ms = 0;
        self.push(previous);
    }

    fn observe(&mut self, p: &Progress, update: bool, ahead: usize, now: Instant, unix_ms: u64) {
        let phase = ["pending", "confirming", "downloading", "installing", "paused", "verifying",
            "done", "canceled", "error", "untracked"].into_iter().find(|&v| v == p.state).unwrap_or("other");
        let operation = if let Some(row) = self.active.get_mut(&p.id) {
            if row.phase == phase && row.ahead == ahead && row.update == update {
                if (row.bytes, row.total) != (p.downloaded, p.total) {
                    row.measure(now);
                    row.changed = now;
                    // A missing counter (total = 0) is not evidence of a drop.
                    if row.total > 0 && p.total > 0 {
                        row.largest_counter_drop = row.largest_counter_drop.max(row.bytes.saturating_sub(p.downloaded));
                    }
                    row.bytes = p.downloaded;
                    row.total = p.total;
                }
                row.last_unix_ms = unix_ms;
                return;
            }
            let mut last = self.active.remove(&p.id).unwrap();
            let operation = last.operation;
            last.measure(now);
            self.push(last);
            operation
        } else {
            self.next += 1;
            self.next
        };
        let (store, id) = super::store_game(&p.id).unzip();
        let row = Sample {
            operation, store, catalog_id: id.flatten(), update, phase, step: None, ahead,
            bytes: p.downloaded, total: p.total, first_bytes: p.downloaded, first_total: p.total, largest_counter_drop: 0,
            first_unix_ms: unix_ms, last_unix_ms: unix_ms,
            duration_ms: 0, unchanged_ms: 0, longest_unchanged_ms: 0, since: now, changed: now,
        };
        if matches!(phase, "done" | "canceled" | "error" | "untracked") {
            self.push(row);
        } else if self.active.len() < CAPACITY {
            self.active.insert(p.id.clone(), row);
        }
    }

    fn snapshot(&self, now: Instant) -> Vec<Sample> {
        let mut rows: Vec<_> = self.finished.iter().cloned().collect();
        for mut active in self.active.values().cloned() {
            active.measure(now);
            rows.push(active);
        }
        rows.sort_by_key(|row| row.since);
        rows
    }
}

pub(crate) fn step(id: &str, step: Step) {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    HISTORY.lock().unwrap_or_else(|e| e.into_inner()).step(id, step, Instant::now(), ms);
}

pub(crate) fn observe(progress: &Progress, update: bool, ahead: usize) {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    HISTORY.lock().unwrap_or_else(|e| e.into_inner()).observe(progress, update, ahead, Instant::now(), ms);
}

pub(super) fn snapshot() -> Vec<Sample> {
    HISTORY.lock().unwrap_or_else(|e| e.into_inner()).snapshot(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn queue_evidence_keeps_stall_time_and_reorders_without_exposing_local_ids() {
        let mut history = History::default();
        let now = Instant::now();
        let mut p = Progress { id: "epic:secret".into(), state: "pending".into(),
            error: Some("private path".into()), ..Default::default() };
        for (sec, state, ahead, bytes) in [
            (0, "pending", 2, 0), (1, "pending", 1, 0), (5, "downloading", 0, 0),
            (10, "downloading", 0, 99), (16, "downloading", 0, 99),
            (20, "pending", 0, 99), (1220, "installing", 0, 99), (1225, "done", 0, 100),
            (1226, "pending", 0, 0),
        ] {
            p.state = state.into();
            p.downloaded = bytes;
            history.observe(&p, true, ahead, now + Duration::from_secs(sec), sec * 1000);
        }
        let rows = history.snapshot(now + Duration::from_secs(1230));
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[2].unchanged_ms, 10_000);
        assert_eq!(rows[3].duration_ms, 1_200_000);
        assert_eq!(rows[5].operation, rows[0].operation);
        assert_ne!(rows[5].operation, rows[6].operation);
        assert_eq!(rows[6].duration_ms, 4000);
        let text = serde_json::to_string(&rows).unwrap();
        assert!(!text.contains("secret") && !text.contains("private"));
    }

    #[test]
    fn only_managed_updates_keep_download_and_inventory_steps() {
        let start = Instant::now();
        for (id, managed) in [("epic:private", true), ("gog:10", true),
            ("amazon:private", false), ("steam:1", false), ("xbox:private", false)] {
            let mut h = History::default();
            let mut p = Progress { id: id.into(), state: "pending".into(), ..Default::default() };
            h.observe(&p, true, 1, start, 0);
            h.step(id, Step::SteamBusy, start, 0);
            h.step(id, Step::Catalog, start, 0);
            assert!(h.snapshot(start)[0].step.is_none());
            p.state = "downloading".into();
            h.observe(&p, true, 0, start, 0);
            h.step(id, Step::Payload, start, 0);
            p.state = "installing".into();
            h.observe(&p, true, 0, start, 0);
            h.step(id, Step::Inventory, start, 0);
            let rows = h.snapshot(start + Duration::from_secs(30));
            assert_eq!(rows[1].step == Some(Step::Payload), managed);
            assert_eq!(rows[2].step == Some(Step::Inventory), managed);
            assert!(rows.iter().all(|row| row.update && row.operation == rows[0].operation));
            assert!(!serde_json::to_string(&rows).unwrap().contains("private"));
        }
    }

    #[test]
    fn steam_waits_do_not_label_a_live_download_or_a_different_store() {
        let mut h = History::default();
        let start = Instant::now();
        let t = |s| start + Duration::from_secs(s);
        let mut p = Progress { id: "steam:286690".into(), state: "pending".into(), ..Default::default() };
        h.observe(&p, false, 1, start, 0);
        h.step(&p.id, Step::SteamQueue, start, 0);
        h.step(&p.id, Step::SteamSurface, t(5), 5000);
        h.step(&p.id, Step::SteamSurface, t(7), 7000);
        h.step(&p.id, Step::SteamBusy, t(10), 10000);
        h.step(&p.id, Step::Payload, t(11), 11000);
        p.state = "downloading".into();
        h.observe(&p, false, 0, t(12), 12000);
        h.step(&p.id, Step::SteamBusy, t(13), 13000);
        p.id = "epic:game".into();
        p.state = "pending".into();
        h.observe(&p, false, 0, t(14), 14000);
        h.step(&p.id, Step::SteamLicense, t(15), 15000);
        let rows = serde_json::to_value(h.snapshot(t(16))).unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 5);
        assert_eq!(rows[0]["step"], "steamqueue");
        assert_eq!(rows[1]["step"], "steamsurface");
        assert_eq!(rows[1]["durationMs"], 5000);
        assert_eq!(rows[2]["step"], "steambusy");
        assert!(rows[3].get("step").is_none());
        assert!(rows[4].get("step").is_none());
    }

    #[test]
    fn download_steps_keep_recovered_and_terminal_waits_without_private_fields() {
        let mut h = History::default();
        let start = Instant::now();
        let t = |s| start + Duration::from_secs(s);
        let mut p = Progress { id: "epic:private-id".into(), state: "downloading".into(),
            error: Some("private error".into()), ..Default::default() };
        h.observe(&p, false, 0, t(0), 0);
        h.step(&p.id, Step::Manifest, t(0), 0);
        h.step(&p.id, Step::Payload, t(40), 40_000);
        p.percent = 99.0;
        p.downloaded = 700;
        h.observe(&p, false, 0, t(42), 42_000);
        h.observe(&p, false, 0, t(90), 90_000);
        assert_eq!(h.snapshot(t(100))[1].longest_unchanged_ms, 58_000);
        p.downloaded += 1;
        h.observe(&p, false, 0, t(105), 105_000);
        h.step(&p.id, Step::Payload, t(106), 106_000);
        h.step(&p.id, Step::Inventory, t(108), 108_000);
        p.state = "error".into();
        h.observe(&p, false, 0, t(200), 200_000);
        h.step(&p.id, Step::Registry, t(201), 201_000);
        let rows = h.snapshot(t(210));
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].longest_unchanged_ms, 40_000);
        assert_eq!(rows[1].longest_unchanged_ms, 63_000);
        assert_eq!(rows[1].unchanged_ms, 3000);
        assert_eq!(rows[2].longest_unchanged_ms, 92_000);
        assert!(rows.iter().all(|sample| sample.operation == rows[0].operation));
        let data = serde_json::to_value(&rows).unwrap();
        assert_eq!(data[0]["step"], "manifest");
        assert_eq!(data[1]["step"], "payload");
        assert_eq!(data[2]["step"], "inventory");
        assert!(data[3].get("step").is_none());
        assert!(!data.to_string().contains("private"));
    }

    #[test]
    fn resumed_steam_download_keeps_where_it_restarted() {
        let start = Instant::now();
        let t = |s| start + Duration::from_secs(s);
        let mut h = History::default();
        let mut p = Progress { id: "steam:286690".into(), state: "paused".into(),
            downloaded: 521_199_232, total: 14_853_019_168, ..Default::default() };
        h.observe(&p, false, 0, t(0), 0);
        (p.state, p.downloaded, p.total) = ("pending".into(), 0, 0);
        h.observe(&p, false, 1, t(5), 5000);
        (p.state, p.downloaded, p.total) = ("downloading".into(), 485_506_176, 14_812_981_088);
        h.observe(&p, false, 0, t(9), 9000);
        p.downloaded = 738_373_152;
        h.observe(&p, false, 0, t(11), 11_000);
        let rows = h.snapshot(t(12));
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[0].bytes, rows[0].total), (521_199_232, 14_853_019_168));
        assert_eq!((rows[2].first_bytes, rows[2].first_total), (485_506_176, 14_812_981_088));
        assert_eq!((rows[2].bytes, rows[2].largest_counter_drop), (738_373_152, 0));
        assert!(rows.iter().all(|row| row.operation == rows[0].operation));
        let exported = serde_json::to_value(&rows).unwrap();
        assert_eq!(exported[2]["firstTotal"], 14_812_981_088u64);
        assert_eq!(exported[2]["firstBytes"], 485_506_176u64);
        // Same drop without a pause in between (e.g. a switch of counter source).
        let mut h = History::default();
        let mut p = Progress { id: "steam:286690".into(), state: "downloading".into(),
            downloaded: 521_199_232, total: 14_853_019_168, ..Default::default() };
        h.observe(&p, false, 0, t(0), 0);
        (p.downloaded, p.total) = (485_506_176, 14_812_981_088);
        h.observe(&p, false, 0, t(2), 2000);
        (p.downloaded, p.total) = (0, 0);
        h.observe(&p, false, 0, t(3), 3000);
        let row = &h.snapshot(t(3))[0];
        assert_eq!((row.largest_counter_drop, row.first_total, row.total), (35_693_056, 14_853_019_168, 0));
    }

    #[test]
    fn stable_download_progress_has_bounded_evidence() {
        let mut h = History::default();
        let now = Instant::now();
        let mut p = Progress { id: "steam:286690".into(), state: "downloading".into(), ..Default::default() };
        for n in 0..10_000 {
            p.downloaded = n;
            h.observe(&p, false, 0, now, n);
        }
        assert_eq!(h.snapshot(now).len(), 1);
        assert_eq!(h.snapshot(now)[0].catalog_id, Some(286690));
        p.state = "canceled".into();
        for _ in 0..CAPACITY * 2 { h.observe(&p, false, 0, now, 0); }
        assert_eq!(h.snapshot(now).len(), CAPACITY);
    }
}
