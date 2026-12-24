//! The conclusion a report opens with, worked out from the events further down: the last runs of
//! Aster, what failed, how the last launch of each game went, what each store's scan found and
//! how the controllers changed. Everything here can be checked against `events`.

use super::stream::{fields_of, Area, Event, Finished};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

pub(super) struct Summary {
    pub sessions: Value,
    pub failures: Value,
    pub launches: Value,
    pub library: Value,
    pub controllers: Value,
}

pub(super) fn build(done: &Finished, titles: &HashMap<String, String>) -> Summary {
    let current = done.sessions.last().map_or(0, |session| session.index);
    Summary {
        sessions: sessions(done, current),
        failures: failures(&done.events, current),
        launches: launches(&done.events, titles, current),
        library: library(&done.events),
        controllers: controllers(&done.events),
    }
}

fn sessions(done: &Finished, current: u32) -> Value {
    done.sessions.iter().rev().take(8).map(|session| {
        let mine = || done.events.iter().filter(|event| event.s == session.index);
        let count = |levels: &[&str]| mine().filter(|event| levels.contains(&event.level)).map(|event| u64::from(event.n)).sum::<u64>();
        let last = mine().map(|event| event.t_last.unwrap_or(event.t)).max().unwrap_or(session.started);
        json!({
            "session": session.index, "version": session.version, "startedUnix": session.started,
            "lastEventUnix": last, "minutes": last.saturating_sub(session.started) / 60,
            "gamesStarted": mine().filter(|event| event.area == Area::Launch && event.msg.starts_with("session start ")).count(),
            "warnings": count(&["warn"]), "errors": count(&["error"]),
            "crashedOrPanicked": count(&["crash", "panic"]) > 0,
            "current": session.index == current,
        })
    }).collect()
}

/// What went wrong in the last three runs, the same failure counted once, latest first.
fn failures(events: &[Event], current: u32) -> Value {
    struct Row<'a> { first: &'a Event, count: u64, last: u64, sessions: Vec<u32> }
    let mut rows: BTreeMap<(&str, &str, &str), Row> = BTreeMap::new();
    for event in events.iter().filter(|event| event.failed() && event.s + 3 > current) {
        let row = rows.entry((event.area.name(), event.level, event.shape()))
            .or_insert(Row { first: event, count: 0, last: 0, sessions: Vec::new() });
        row.count += u64::from(event.n);
        row.last = row.last.max(event.t_last.unwrap_or(event.t));
        if !row.sessions.contains(&event.s) { row.sessions.push(event.s); }
    }
    let mut rows: Vec<Row> = rows.into_values().collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.last));
    rows.into_iter().take(30).map(|row| {
        let text: String = if row.first.msg.is_empty() { format!("{} {}", row.first.event, json!(row.first.fields)) }
            else { row.first.msg.clone() };
        json!({
            "area": row.first.area, "level": row.first.level, "count": row.count,
            "firstUnix": row.first.t, "lastUnix": row.last, "sessions": row.sessions,
            "text": text.chars().take(200).collect::<String>(),
        })
    }).collect()
}

#[derive(Default)]
struct Launch {
    t: u64,
    s: u32,
    started: bool,
    from_aster: Option<bool>,
    window_after: Option<u64>,
    fullscreen: Value,
    ended: bool,
    played_s: Value,
    exit_code: Value,
    process_exit: Value,
    closed_by_aster: Value,
    problems: Vec<String>,
    seen: u32,
}

enum Fact { Requested, Started(Option<bool>), Window(Value), Problem(String), Ended(BTreeMap<String, Value>), Closed(Value) }

/// What one event says about a launch, and of which game.
fn launch_fact(event: &Event) -> Option<(String, Fact)> {
    if event.area == Area::Emulation && event.event == "launch" && event.msg.starts_with("closed") {
        let id = event.field("game")?.as_str()?.to_owned();
        return Some((id, Fact::Closed(event.field("code").cloned().unwrap_or_default())));
    }
    if event.area != Area::Launch { return None; }
    let message = event.msg.as_str();
    if let Some(id) = message.strip_prefix("launch curtain raised before spawn: ") {
        return Some((id.to_owned(), Fact::Requested));
    }
    if let Some(rest) = message.strip_prefix("session start ") {
        let (id, from) = rest.rsplit_once(" (from aster: ")?;
        return Some((id.to_owned(), Fact::Started(from.strip_suffix(')').and_then(|flag| flag.parse().ok()))));
    }
    if let Some(rest) = message.strip_prefix("launch window ready ") {
        let (id, flags) = rest.split_once(" pid=")?;
        return Some((id.to_owned(), Fact::Window(fields_of(flags).0.remove("fullscreen").unwrap_or_default())));
    }
    if let Some(rest) = message.strip_prefix("session ended ") {
        let (id, flags) = rest.split_once(": process_exit=")?;
        return Some((id.to_owned(), Fact::Ended(fields_of(&format!("process_exit={flags}")).0)));
    }
    let rest = message.strip_prefix("launch ")?;
    for (mark, problem) in [(": no process seen within ", "no process seen within "),
        (": foreground game window not confirmed within ", "no game window confirmed within ")] {
        if let Some((id, seconds)) = rest.rsplit_once(mark) {
            return Some((id.to_owned(), Fact::Problem(format!("{problem}{seconds}"))));
        }
    }
    None
}

/// The last launch of each game with how it ended, most recent first.
fn launches(events: &[Event], titles: &HashMap<String, String>, current: u32) -> Value {
    let mut games: HashMap<String, Launch> = HashMap::new();
    for event in events {
        let Some((id, fact)) = launch_fact(event) else { continue };
        let known = games.get(&id);
        let fresh = match fact {
            Fact::Requested => known.map_or(true, |launch| launch.started || launch.ended || !launch.problems.is_empty()),
            Fact::Started(_) => known.map_or(true, |launch| launch.started || launch.ended),
            _ => known.is_none(),
        };
        if fresh {
            let seen = known.map_or(0, |launch| launch.seen) + 1;
            games.insert(id.clone(), Launch { t: event.t, s: event.s, seen, ..Default::default() });
        }
        let Some(launch) = games.get_mut(&id) else { continue };
        match fact {
            Fact::Requested => {}
            Fact::Started(from) => { launch.started = true; launch.from_aster = from; }
            Fact::Window(fullscreen) => {
                launch.window_after = Some(event.t.saturating_sub(launch.t));
                launch.fullscreen = fullscreen;
            }
            Fact::Problem(problem) => if launch.problems.len() < 4 { launch.problems.push(problem) },
            Fact::Ended(mut fields) => {
                launch.ended = true;
                launch.played_s = fields.remove("elapsed_s").unwrap_or_default();
                launch.exit_code = fields.remove("exit_code").unwrap_or_default();
                launch.process_exit = fields.remove("process_exit").unwrap_or_default();
                launch.closed_by_aster = fields.remove("closed_by_aster").unwrap_or_default();
            }
            Fact::Closed(code) => {
                launch.ended = true;
                if launch.exit_code.is_null() { launch.exit_code = code; }
            }
        }
    }
    let mut rows: Vec<(String, Launch)> = games.into_iter().collect();
    rows.sort_by(|a, b| b.1.t.cmp(&a.1.t).then_with(|| a.0.cmp(&b.0)));
    rows.into_iter().take(40).map(|(id, launch)| {
        let outcome = if launch.problems.iter().any(|problem| problem.starts_with("no process")) { "no-process-appeared" }
            else if launch.ended && launch.window_after.is_some() { "played" }
            else if launch.ended { "ended-without-a-confirmed-window" }
            else if !launch.problems.is_empty() { "no-window-confirmed" }
            else if launch.s == current { "running-or-not-finished-yet" }
            else { "no-end-recorded-before-aster-closed" };
        json!({
            "game": id, "title": titles.get(&id), "startedUnix": launch.t, "session": launch.s, "outcome": outcome,
            "fromAster": launch.from_aster, "windowAfterS": launch.window_after, "fullscreen": launch.fullscreen,
            "playedS": launch.played_s, "exitCode": launch.exit_code, "processExit": launch.process_exit,
            "closedByAster": launch.closed_by_aster, "problems": launch.problems, "launchesSeen": launch.seen,
        })
    }).collect()
}

/// The latest scan of each store, and the latest of the lines that explain a store's numbers.
fn library(events: &[Event]) -> Value {
    const NOTES: [&str; 8] = ["xbox history:", "xbox history platform counts:", "xbox ownership:", "xbox account:",
        "steam account:", "game pass:", "library watch:", "game scan"];
    let mut scans: BTreeMap<String, Value> = BTreeMap::new();
    let mut notes: BTreeMap<&str, Value> = BTreeMap::new();
    for event in events.iter().filter(|event| event.area == Area::Library) {
        // A repeated line keeps its latest wording apart.
        let message = event.last.as_deref().unwrap_or(&event.msg);
        let at = event.t_last.unwrap_or(event.t);
        if let Some((store, result)) = message.strip_prefix("scan ").and_then(|rest| rest.split_once(": ")) {
            let mut words = result.split(' ');
            let games = words.next().and_then(|count| count.parse::<u64>().ok());
            let ms = words.nth(2).and_then(|ms| ms.parse::<u64>().ok());
            if store.len() <= 24 && games.is_some() {
                scans.insert(store.to_owned(), json!({"games": games, "ms": ms, "unix": at, "session": event.s}));
                continue;
            }
        }
        if let Some(note) = NOTES.iter().find(|note| message.starts_with(**note)) {
            notes.insert(*note, json!({"unix": at, "session": event.s, "level": event.level, "text": message}));
        }
    }
    json!({"lastScan": scans, "lastNotes": notes.into_values().collect::<Vec<_>>()})
}

/// The latest picture of the pads, and the last times one came, went or changed the button prompts.
fn controllers(events: &[Event]) -> Value {
    let mut sample = Value::Null;
    let mut changes: Vec<Value> = Vec::new();
    for event in events {
        let change = match (event.area, event.event.as_str()) {
            (Area::Diag, "pads") => {
                sample = json!({"unix": event.t, "session": event.s, "pads": event.fields});
                Some(json!({"what": "sample", "pads": event.fields}))
            }
            (Area::Input, "glyphs") => Some(json!({"what": "prompts", "now": event.fields})),
            (Area::Input, _) => event.msg.strip_prefix("controller: ")
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .filter(|data| matches!(data["event"].as_str(), Some("added" | "removed")))
                .map(|data| json!({"what": data["event"], "pads": data["pads"], "wired": data["wired"],
                    "wireless": data["wireless"], "unknown": data["unknown"], "mirrored": data["mirrored"],
                    "virtualXboxPadRequested": data["bridgeRequested"]})),
            _ => None,
        };
        if let Some(mut change) = change {
            change["unix"] = event.t.into();
            change["session"] = event.s.into();
            changes.push(change);
        }
    }
    let from = changes.len().saturating_sub(24);
    json!({"lastSample": sample, "lastChanges": changes.split_off(from)})
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::stream::{Reader, Scrubber};

    fn read(log: &str) -> Finished {
        let mut reader = Reader::new(Scrubber::new([]));
        reader.read(log);
        reader.finish(usize::MAX)
    }

    #[test]
    fn the_last_launch_of_each_game_says_how_it_went() {
        let done = read("\
1 INFO  --- Aster 1.1.0 started ---
10 INFO  launch curtain raised before spawn: steam:10
11 INFO  session start steam:10 (from aster: true)
19 INFO  launch window ready steam:10 pid=5 identified=true fullscreen=true faded=false
90 INFO  session ended steam:10: process_exit=true missed_polls=0 closed_by_aster=false elapsed_s=79 surface_confirmed=true exit_code=0
100 INFO  launch curtain raised before spawn: gog:7
108 WARN  launch gog:7: no process seen within 8s
200 INFO  --- Aster 1.1.1 started ---
210 INFO  launch curtain raised before spawn: steam:10
211 INFO  session start steam:10 (from aster: true)
290 WARN  launch steam:10: foreground game window not confirmed within 79s
300 INFO  session start custom:emu-ab (from aster: true)
305 INFO  launch window ready custom:emu-ab pid=9 identified=true fullscreen=false faded=true
330 WARN  emulation/launch game=custom:emu-ab closed pid=9 code=Some(1) duration_ms=25000
");
        let titles = HashMap::from([("steam:10".to_owned(), "Control".to_owned())]);
        let rows = launches(&done.events, &titles, 2);
        let row = |id: &str| rows.as_array().unwrap().iter().find(|row| row["game"] == id).unwrap().clone();
        let steam = row("steam:10");
        assert_eq!((steam["outcome"].as_str(), steam["session"].as_u64(), steam["launchesSeen"].as_u64()), (Some("no-window-confirmed"), Some(2), Some(2)));
        assert_eq!(steam["title"], "Control");
        assert_eq!(steam["problems"][0], "no game window confirmed within 79s");
        assert_eq!(row("gog:7")["outcome"], "no-process-appeared");
        let emulated = row("custom:emu-ab");
        assert_eq!((emulated["outcome"].as_str(), emulated["windowAfterS"].as_u64(), emulated["exitCode"].as_str()), (Some("played"), Some(5), Some("Some(1)")));
        assert_eq!(rows[0]["game"], "custom:emu-ab");
        // The first run's launch of the same game was a good one, and is still in the events.
        let first = launches(&done.events[..5], &titles, 1);
        assert_eq!((first[0]["outcome"].as_str(), first[0]["playedS"].as_u64(), first[0]["exitCode"].as_u64(), first[0]["fullscreen"].as_bool()),
            (Some("played"), Some(79), Some(0), Some(true)));
    }

    #[test]
    fn a_report_opens_with_runs_failures_scans_and_pad_changes() {
        let done = read("\
1 INFO  --- Aster 1.1.0 started ---
2 WARN  game catalog example.com: HTTP 404
3 INFO  --- Aster 1.1.1 started ---
4 INFO  scan steam: 142 games in 241 ms
5 INFO  scan xbox: 29 games in 4639 ms
6 INFO  xbox history: 1000 entries, 568 games with a package, 248 played on a PC, 251 with a PC version
7 WARN  game catalog example.com: HTTP 404
8 WARN  game catalog example.com: HTTP 404
9 INFO  controller: {\"event\":\"removed\",\"pads\":1,\"wired\":0,\"wireless\":0,\"unknown\":1,\"mirrored\":0,\"bridgeRequested\":true}
10 INFO  diag/pads at=removed hid=\"045E:028E usb xinput virtual [ViGEmBus]\" names=none xinput=pad,-,-,-
11 INFO  [ui] input/glyphs family=xbox model=xbox360 source=native virtual=true pads=1
12 ERROR librespot_core::session: Connection to server closed.
");
        let summary = build(&done, &HashMap::new());
        assert_eq!(summary.sessions[0]["session"], 2);
        assert_eq!((summary.sessions[0]["warnings"].as_u64(), summary.sessions[0]["errors"].as_u64(), summary.sessions[0]["current"].as_bool()), (Some(2), Some(1), Some(true)));
        assert_eq!(summary.sessions[1]["version"], "1.1.0");
        let catalog = summary.failures.as_array().unwrap().iter().find(|row| row["area"] == "metadata").unwrap();
        assert_eq!((catalog["count"].as_u64(), catalog["lastUnix"].as_u64()), (Some(3), Some(8)));
        assert_eq!(catalog["sessions"], json!([1, 2]));
        assert_eq!(summary.library["lastScan"]["xbox"], json!({"games": 29, "ms": 4639, "unix": 5, "session": 2}));
        assert!(summary.library["lastNotes"][0]["text"].as_str().unwrap().starts_with("xbox history: 1000 entries"));
        assert_eq!(summary.controllers["lastSample"]["pads"]["xinput"], "pad,-,-,-");
        let changes = summary.controllers["lastChanges"].as_array().unwrap();
        assert_eq!(changes.len(), 3);
        assert_eq!((changes[0]["what"].as_str(), changes[0]["virtualXboxPadRequested"].as_bool()), (Some("removed"), Some(true)));
        assert_eq!((changes[2]["what"].as_str(), changes[2]["now"]["family"].as_str()), (Some("prompts"), Some("xbox")));
    }
}
