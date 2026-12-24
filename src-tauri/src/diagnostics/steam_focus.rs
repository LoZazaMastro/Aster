//! Foreground observations during a Steam install. No HWNDs, PIDs or titles.
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const LIMIT: usize = 128;
static HISTORY: Mutex<VecDeque<Change>> = Mutex::new(VecDeque::new());

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Owner {
    Aster,
    Steam,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Phase {
    Dialog,
    Handoff,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Change {
    catalog_id: u32,
    unix_ms: u64,
    elapsed_ms: u64,
    foreground: Owner,
    phase: Phase,
}

pub(crate) struct Trace {
    appid: u32,
    unix_ms: u64,
    start: Instant,
    changes: VecDeque<Change>,
}

impl Trace {
    pub(crate) fn new(appid: u32) -> Self {
        let unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let mut trace = Self {
            appid,
            unix_ms,
            start: Instant::now(),
            changes: VecDeque::with_capacity(LIMIT),
        };
        trace.push(Phase::Dialog, Owner::Aster, 0);
        trace
    }

    pub(crate) fn observe(&mut self, phase: Phase, owner: Owner) {
        self.push(phase, owner, self.start.elapsed().as_millis() as u64);
    }

    #[cfg(test)]
    pub(crate) fn transitions(&self) -> impl Iterator<Item = (Phase, Owner)> + '_ {
        self.changes.iter().map(|event| (event.phase, event.foreground))
    }

    fn push(&mut self, phase: Phase, foreground: Owner, elapsed_ms: u64) {
        if self
            .changes
            .back()
            .is_some_and(|p| p.phase == phase && p.foreground == foreground)
        {
            return;
        }
        if self.changes.len() == LIMIT {
            self.changes.pop_front();
        }
        let code = match (phase, foreground) {
            (Phase::Dialog, Owner::Aster) => "dialog-aster",
            (Phase::Dialog, Owner::Steam) => "dialog-steam",
            (Phase::Handoff, Owner::Aster) => "handoff-aster",
            (Phase::Handoff, Owner::Steam) => "handoff-steam",
        };
        super::journal::record(self.unix_ms.saturating_add(elapsed_ms), "steam", code, Some(self.appid));
        self.changes.push_back(Change {
            catalog_id: self.appid,
            unix_ms: self.unix_ms.saturating_add(elapsed_ms),
            elapsed_ms,
            foreground,
            phase,
        });
    }

    // The guard must never wait for serialization or file I/O to restore focus.
    pub(crate) fn finish(self) {
        let mut history = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
        let remove = (history.len() + self.changes.len()).saturating_sub(LIMIT);
        history.drain(..remove);
        history.extend(self.changes);
    }
}

pub(super) fn snapshot() -> VecDeque<Change> {
    HISTORY.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

// An install can have two independent deadlines. Do not count the time spent
// reading a license as Steam latency. A missing reply does not authorize a retry.
static REQUESTS: Mutex<VecDeque<Request>> = Mutex::new(VecDeque::new());

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Request {
    catalog_id: u32,
    unix_ms: u64,
    elapsed_ms: Option<u64>,
    license_reply: bool,
    outcome: &'static str,
    offsets_ms: Option<Value>,
}

fn request(appid: u32, start: u128, end: Option<u128>, result: Option<&Value>, reply: bool) -> Option<Request> {
    let ms = end.and_then(|n| n.checked_sub(start)).and_then(|n| u64::try_from(n).ok());
    let outcome = if let Some(row) = result {
        ["license", "submitted", "present", "busy", "storage", "space", "confirmation", "unavailable",
            "failed", "timeout", "canceled"].into_iter().find(|code| row["status"].as_str() == Some(*code))
            .unwrap_or("unknown")
    } else {
        "no-reply"
    };
    Some(Request {
        catalog_id: appid,
        unix_ms: u64::try_from(start).ok()?,
        elapsed_ms: ms,
        license_reply: reply,
        outcome,
        offsets_ms: result.and_then(|row| offsets(start, end?, &row["wizardMs"], reply)),
    })
}

pub(crate) fn record_wizard(appid: u32, start: u128, end: Option<u128>, result: Option<&Value>, reply: bool) {
    if let Some(row) = request(appid, start, end, result, reply) {
        let mut history = REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
        if history.len() >= 32 { history.pop_front(); }
        history.push_back(row);
    }
}

pub(super) fn requests() -> VecDeque<Request> {
    REQUESTS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

// Only ordered offsets bounded by the native request. Never retain client-supplied names.
fn offsets(start: u128, end: u128, marks: &Value, reply: bool) -> Option<Value> {
    let fields = marks.as_object()?;
    let phases: &[&str] = if reply { &["reply", "submitted", "finish"] }
        else { &["open", "config", "select", "advance", "license", "submitted", "finish"] };
    let has = |key: &str| fields.contains_key(key);
    if end.checked_sub(start)? > 12_000 || !has(phases[0]) || !has("finish")
        || fields.keys().any(|key| !phases.contains(&key.as_str())) || (has("license") && has("submitted")) {
        return None;
    }
    if !reply {
        if (has("select") || has("advance")) && !has("config") { return None; }
        if (has("license") || has("submitted")) && !has("advance") { return None; }
    }
    let mut ms = json!({});
    let mut previous = start;
    for &phase in phases {
        let Some(value) = fields.get(phase) else { continue };
        let at = u128::from(value.as_u64()?);
        if at < previous || at > end { return None; }
        ms[phase] = Value::from((at - start) as u64);
        previous = at;
    }
    Some(ms)
}

#[test]
fn wizard_timing_uses_native_start_and_separates_license_replies() {
    let opening = json!({"open":1005, "config":1010, "select":1015, "advance":1020, "license":1095, "finish":1095});
    assert_eq!(offsets(1000, 1100, &opening, false).unwrap(),
        json!({"open":5, "config":10, "select":15, "advance":20, "license":95, "finish":95}));
    let reply = json!({"reply":121105, "submitted":121110, "finish":121110});
    assert_eq!(offsets(121100, 121111, &reply, true).unwrap(),
        json!({"reply":5, "submitted":10, "finish":10}));
    assert!(offsets(1000, 1100, &opening, true).is_none());
    assert!(offsets(121100, 121111, &reply, false).is_none());
}

#[test]
fn wizard_timing_rejects_foreign_fields_invalid_offsets_and_ambiguous_stages() {
    for row in [
        json!({"open":1000, "finish":1010, "player":7}),
        json!({"open":"private", "finish":1010}),
        json!({"open":1000, "finish":1010, "location":"private"}),
        json!({"open":999, "finish":1010}),
        json!({"open":1000, "finish":1101}),
        json!({"open":1000, "config":1010, "advance":1005, "finish":1010}),
        json!({"open":1000, "submitted":1010, "finish":1010}),
        json!({"open":1000, "config":1000, "advance":1000, "license":1000, "submitted":1010, "finish":1010}),
        json!({"reply":1000, "finish":1010}),
        json!({"open":1000}),
        Value::Null,
    ] {
        assert!(offsets(1000, 1100, &row, false).is_none());
    }
    let row = json!({"open":1000, "finish":1010});
    assert!(offsets(1000, 999, &row, false).is_none());
    assert!(offsets(1000, 13001, &row, false).is_none());
}

#[test]
fn wizard_only_retains_known_status_and_never_request_content() {
    let row = json!({"status":"private", "location":"private", "player":"private", "page":456,
        "wizardMs":{"open":1050, "finish":1061}});
    let safe = request(42, 1000, Some(1062), Some(&row), false).unwrap();
    assert_eq!(serde_json::to_value(safe).unwrap(), json!({"catalogId":42, "unixMs":1000, "elapsedMs":62,
        "outcome":"unknown", "licenseReply":false, "offsetsMs":{"open":50, "finish":61}}));
    let lost = request(42, 1000, Some(999), None, true).unwrap();
    assert_eq!(lost.outcome, "no-reply");
    assert!(lost.elapsed_ms.is_none() && lost.offsets_ms.is_none());
}

#[test]
fn steam_focus_repeated_samples_preserve_the_first_timestamp_and_the_last_return() {
    let mut trace = Trace::new(286690);
    for ms in 466..606 {
        trace.push(Phase::Dialog, Owner::Steam, ms);
    }
    trace.push(Phase::Handoff, Owner::Steam, 606);
    trace.push(Phase::Handoff, Owner::Aster, 607);
    assert_eq!(trace.changes.len(), 4);
    assert_eq!(trace.changes[1].elapsed_ms, 466);
    assert_eq!(trace.changes[3].unix_ms - trace.changes[1].unix_ms, 141);
    let sample = serde_json::to_value(&trace.changes[2]).unwrap();
    assert_eq!(sample["catalogId"], 286690);
    assert_eq!(sample["phase"], "handoff");
    assert_eq!(sample["foreground"], "steam");
    assert_eq!(sample.as_object().unwrap().len(), 5);
    for i in 0..400 {
        trace.push(
            Phase::Handoff,
            if i % 2 == 0 {
                Owner::Steam
            } else {
                Owner::Aster
            },
            608 + i,
        );
    }
    assert_eq!(trace.changes.len(), LIMIT);
    assert_eq!(trace.changes.back().unwrap().elapsed_ms, 1007);
}

#[test]
fn wizard_exact_states_untrusted_values_and_none_are_distinct() {
    for s in ["license","submitted","present","busy","storage","space","confirmation","unavailable","failed","timeout","canceled"] {
        let v = json!({"status":s,"message":"never","license":["never"],"wizardMs":{"open":1005,"finish":1020}});
        let r = request(42,1000,Some(1050),Some(&v),false).unwrap();
        assert_eq!(r.outcome,s);
        assert_eq!(r.elapsed_ms,Some(50));
        assert_eq!(r.offsets_ms,Some(json!({"open":5,"finish":20})));
        let printable = serde_json::to_string(&r).unwrap();
        assert!(!printable.contains("never"));
    }
    for v in [Value::Null,json!("never"),json!([1,"never"]),json!({"status":["never"]}),
        json!({"status":"license-private","wizardMs":{"open":1001,"finish":1002,"unknown":"never"}})] {
        let r = request(42,1000,None,Some(&v),true).unwrap();
        assert_eq!(r.outcome,"unknown");
        assert!(r.offsets_ms.is_none() && r.elapsed_ms.is_none());
        assert!(!serde_json::to_string(&r).unwrap().contains("never"));
    }
    let lost = request(42,1000,Some(13011),None,true).unwrap();
    assert_eq!(lost.outcome,"no-reply");
    assert_eq!(lost.elapsed_ms,Some(12011));
    assert!(lost.offsets_ms.is_none());
    assert!(request(42,u128::MAX,None,None,true).is_none());
}
#[test]
fn offsets_allow_equal_marks_and_bound_all_times() {
    let v = json!({"open":1000,"config":1000,"advance":13000,"submitted":13000,"finish":13000});
    assert_eq!(offsets(1000,13000,&v,false),Some(json!({"open":0,"config":0,"advance":12000,"submitted":12000,"finish":12000})));
    for v in [
        json!({"open":1000,"select":1001,"finish":1002}),json!({"open":1000,"advance":1000,"finish":1002}),
        json!({"open":1000,"config":1000,"license":1000,"finish":1001}),
        json!({"open":1001,"config":1002,"select":1004,"advance":1003,"finish":1004}),
        json!({"open":1000,"finish":1001,"folder":42}),json!({"open":1000,"finish":u64::MAX}),
        json!({"open":1000,"finish":-1}),json!({"open":1000,"finish":1000.5}),
        json!({"open":1000,"finish":true}),json!({"open":1000,"finish":[1001]}),
        json!({"open":1000,"finish":null}),json!({"open":1000,"finish":{"player":1001}})
    ] {assert!(offsets(1000,13000,&v,false).is_none());}
    assert!(offsets(1000,1010,&json!({"reply":1000,"license":1005,"finish":1010}),true).is_none());
    assert_eq!(offsets(1000,1010,&json!({"reply":1000,"finish":1010}),true),Some(json!({"reply":0,"finish":10})));
}
#[test]
fn offsets_near_clock_limit_are_relative_to_the_accepted_native_start() {
    let end = u64::MAX;
    let v=json!({"status":"confirmation","wizardMs":{"open":end-4,"finish":end}});
    let s=request(1,u128::from(end)-10,Some(u128::from(end)),Some(&v),false).unwrap();
    assert_eq!(s.offsets_ms,Some(json!({"open":6,"finish":10})));
    let late=request(1,1111,Some(u128::MAX),Some(&v),false).unwrap();
    assert!(late.offsets_ms.is_none()&&late.elapsed_ms.is_none());
}
