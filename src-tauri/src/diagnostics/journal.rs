//! Bounded, local record of the last session. Disk I/O stays off launch and input threads.
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const KEEP: usize = 128;
const MAX_BYTES: u64 = 64 * 1024;
static PREVIOUS: OnceLock<Value> = OnceLock::new();
static WRITER: OnceLock<mpsc::SyncSender<Message>> = OnceLock::new();
static SPOTIFY_LAST: Mutex<[Option<Instant>; SPOTIFY.len()]> = Mutex::new([None; SPOTIFY.len()]);
const SPOTIFY: [&str; 30] = [
    "no-packets", "output-stalled", "limited-progress", "volume-zero", "gain-held",
    "silent-samples", "audio-key-exhausted", "audio-key-retry", "file-unavailable", "output-stopped",
    "output-unavailable", "selection-timeout", "reply-timeout", "dispatch-timeout", "selection-rejected",
    "control-timeout", "queue-timeout", "track-unavailable", "audio-key-refused", "receiver-expired", "premium-required",
    "authentication", "connection-timeout", "session-lost",
    "discovery-firewall", "discovery-timeout", "discovery-stopped", "discovery-start-failed",
    "discovery-mdns", "discovery-server",
];

enum Message {
    Event(u64, &'static str, &'static str, Option<u32>),
    Exit(mpsc::SyncSender<()>),
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

// Apply the same allowlist on export as on write. The local file can be edited.
fn allowed(section: &str, code: &str, id: Option<u32>) -> bool {
    match section {
        "window" => id.is_none() && matches!(code,
            "game-dispatched" | "game-window-ready" | "windowed-renderer-found" | "renderer-focus-retry" | "partner-window" |
            "app-dispatched" | "app-window-selected" | "app-window-ready" | "app-window-timeout" |
            "app-focus-denied" | "app-focus-recovered" | "install-client-navigation" |
            "elevation-request" | "elevation-declined-or-failed" | "dpi-change" | "display-change" |
            "overlay-launch-focus" | "overlay-focus-recovered" | "overlay-window-lost" |
            "overlay-blur-superseded" | "overlay-focus-lost" | "overlay-blur-dismissed" |
            "overlay-request" | "dashboard-request" | "dashboard-focus-recovered" |
            "overlay-return-recovered" | "overlay-return-retry" | "overlay-open" |
            "main-overlay-open" | "overlay-focus-denied" | "overlay-close"),
        "steam" => id.is_some_and(|id| id > 0) && matches!(code, "launch" |
            "dialog-aster" | "dialog-steam" | "handoff-aster" | "handoff-steam"),
        "spotify" => id.is_none() && SPOTIFY.contains(&code),
        _ => false,
    }
}

fn previous(text: &str, boot: u64) -> Option<Value> {
    // Drop a final interrupted write rather than interpreting a partial number.
    let mut lines = text.split_inclusive('\n').filter_map(|line| line.strip_suffix('\n'));
    let mut header = lines.next()?.strip_prefix("session ")?.split(' ');
    let started: u64 = header.next()?.parse().ok()?;
    let revision: u32 = header.next()?.parse().ok()?;
    if header.next().is_some() || started == 0 || started > 9_007_199_254_740_991 { return None; }
    let mut events = VecDeque::new();
    let mut clean = false;
    for line in lines {
        clean = line == "exit";
        let mut fields = line.split(' ');
        let (Some(stamp), Some(section), Some(code)) = (fields.next(), fields.next(), fields.next()) else { continue };
        let Ok(ms) = stamp.parse::<u64>() else { continue };
        let id = match fields.next() {
            None => None,
            Some(n) => match n.parse::<u32>() { Ok(id) => Some(id), _ => continue },
        };
        if fields.next().is_some() || ms > 9_007_199_254_740_991 || !allowed(section, code, id) { continue; }
        if events.len() == KEEP { events.pop_front(); }
        events.push_back(json!({"unixMs":ms,"section":section,"code":code,"catalogId":id}));
    }
    // A missing exit marker alone cannot identify a crash or the cause of a restart.
    Some(json!({
        "startedUnixMs": started, "buildRevision": revision,
        "exitRecorded": clean, "startedBeforeBoot": (boot > 0).then_some(started / 1000 < boot),
        "events": events,
    }))
}

fn replace(path: &Path, header: &str, tail: &VecDeque<String>) -> io::Result<File> {
    let mut nonce = [0; 8];
    getrandom::getrandom(&mut nonce).map_err(|_| io::Error::other("Session file unavailable"))?;
    let temporary = path.with_extension(format!("next-{}", u64::from_le_bytes(nonce)));
    let mut next = File::create_new(&temporary)?;
    let result = (|| {
        next.write_all(header.as_bytes())?;
        for entry in tail { next.write_all(entry.as_bytes())?; }
        fs::rename(&temporary, path)
    })();
    if let Err(error) = result {
        drop(next);
        let _ = fs::remove_file(temporary);
        return Err(error);
    }
    Ok(next)
}

fn write_session(path: &Path, rx: mpsc::Receiver<Message>, start: u64) -> io::Result<()> {
    let revision = option_env!("ASTER_BUILD_REVISION").and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let header = format!("session {start} {revision}\n");
    let mut tail = VecDeque::new();
    let mut file = replace(path, &header, &tail)?;
    let mut count = 0;
    for message in rx {
        match message {
            Message::Event(ms, section, code, id) => {
                let line = match id {
                    Some(n) => format!("{ms} {section} {code} {n}\n"),
                    None => format!("{ms} {section} {code}\n"),
                };
                if count == KEEP * 2 {
                    drop(file);
                    file = replace(path, &header, &tail)?;
                    count = tail.len();
                }
                file.write_all(line.as_bytes())?;
                count += 1;
                if tail.len() == KEEP { tail.pop_front(); }
                tail.push_back(line);
            }
            Message::Exit(done) => {
                file.write_all(b"exit\n")?;
                file.sync_data()?;
                let _ = done.try_send(());
                break;
            }
        }
    }
    Ok(())
}

pub(crate) fn open(dir: &Path) {
    let (writer, rx) = mpsc::sync_channel(KEEP);
    if WRITER.set(writer).is_err() { return; }
    let path = dir.join("session.events");
    let start = now();
    let _ = std::thread::Builder::new().name("diagnostics-session".into()).spawn(move || {
        let mut text = String::new();
        if path.symlink_metadata().is_ok_and(|info| info.is_file() && info.len() <= MAX_BYTES)
            && File::open(&path).and_then(|f| f.take(MAX_BYTES).read_to_string(&mut text)).is_ok() {
            if let Some(report) = previous(&text, sysinfo::System::boot_time()) {
                let _ = PREVIOUS.set(report);
            }
        }
        let _ = write_session(&path, rx, start);
    });
}

pub(super) fn record(ms: u64, section: &'static str, code: &'static str, id: Option<u32>) {
    if let Some(writer) = WRITER.get().filter(|_| allowed(section, code, id)) {
        let _ = writer.try_send(Message::Event(ms, section, code, id));
    }
}

pub(super) fn launch(id: u32) {
    record(now(), "steam", "launch", Some(id));
}

// Limit repeated warnings without permanently masking later incidents.
pub(super) fn spotify(code: &'static str) {
    let Some(writer) = WRITER.get() else { return };
    let Some(index) = SPOTIFY.iter().position(|&known| known == code) else { return };
    if let Ok(mut last) = SPOTIFY_LAST.try_lock() {
        send_spotify(writer, &mut last[index], code, Instant::now());
    }
}

fn send_spotify(writer: &mpsc::SyncSender<Message>, last: &mut Option<Instant>, code: &'static str, at: Instant) {
    if last.is_some_and(|then| at.saturating_duration_since(then) < Duration::from_secs(60)) { return; }
    if writer.try_send(Message::Event(now(), "spotify", code, None)).is_ok() {
        *last = Some(at);
    }
}

pub(crate) fn close() {
    if let Some(writer) = WRITER.get() { finish(writer); }
}

fn finish(writer: &mpsc::SyncSender<Message>) {
    let until = std::time::Instant::now() + Duration::from_millis(250);
    let (tx, rx) = mpsc::sync_channel(1);
    let mut message = Message::Exit(tx);
    loop {
        match writer.try_send(message) {
            Ok(()) => {
                let _ = rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now()));
                return;
            }
            Err(mpsc::TrySendError::Full(pending)) if std::time::Instant::now() < until => {
                message = pending;
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(_) => return,
        }
    }
}

pub(super) fn report() -> Option<&'static Value> {
    PREVIOUS.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previous_session_rejects_private_and_interrupted_fields() {
        let text = "session 4500 194\n4600 steam launch 440\n4700 steam username 7\n4800 window overlay-open 9\n4900 steam launch 76561198999999999\n5000 window overlay-close\n5100 steam launch 3";
        let value = previous(text, 8).unwrap();
        assert_eq!(value["exitRecorded"], false);
        assert_eq!(value["startedBeforeBoot"], true);
        let events = value["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["catalogId"], 440);
        assert_eq!(events[1]["code"], "overlay-close");
        assert!(previous("clean\n", 0).is_none());
    }

    #[test]
    fn full_channel_does_not_silence_later_spotify_failures() {
        let (tx, rx) = mpsc::sync_channel(1);
        let at = Instant::now();
        let mut last = None;
        assert!(tx.try_send(Message::Event(1, "window", "overlay-open", None)).is_ok());
        send_spotify(&tx, &mut last, "output-stalled", at);
        assert!(last.is_none());
        assert!(rx.try_recv().is_ok());
        for seconds in [0, 1, 59, 60] {
            send_spotify(&tx, &mut last, "output-stalled", at + Duration::from_secs(seconds));
            assert_eq!(matches!(rx.try_recv(), Ok(Message::Event(_, "spotify", "output-stalled", None))), seconds % 60 == 0);
        }
    }

    #[test]
    fn previous_session_only_accepts_named_discovery_failures_without_ids() {
        let session = "session 4500 195\n4600 spotify discovery-mdns\n4700 spotify discovery-private\n4800 spotify discovery-server 3\n4900 spotify discovery-timeout\n";
        let value = previous(session, 0).unwrap();
        let events = value["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["code"], "discovery-mdns");
        assert_eq!(events[1]["code"], "discovery-timeout");
        assert!(events.iter().all(|e| e["catalogId"].is_null()));
    }

    #[test]
    fn previous_session_keeps_fixed_spotify_causes_only() {
        let text = "session 4500 194\n4600 spotify session-lost\n4700 spotify private-words\n4800 spotify output-stalled 3\n4900 spotify audio-key-retry\n";
        let value = previous(text, 0).unwrap();
        let codes: Vec<_> = value["events"].as_array().unwrap().iter().map(|e| e["code"].as_str().unwrap()).collect();
        assert_eq!(codes, ["session-lost", "audio-key-retry"]);
        assert_eq!(value["exitRecorded"], false);
    }

    #[test]
    fn a_full_journal_still_accepts_normal_exit() {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.try_send(Message::Event(1, "window", "overlay-open", None)).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(10));
                assert!(matches!(rx.recv().unwrap(), Message::Event(..)));
                let Message::Exit(done) = rx.recv_timeout(Duration::from_millis(400)).unwrap() else { panic!() };
                done.try_send(()).unwrap();
            });
            finish(&tx);
        });
    }

    #[test]
    fn previous_session_limits_events_and_drains_before_exit() {
        let mut nonce = [0; 8];
        getrandom::getrandom(&mut nonce).unwrap();
        let dir = std::env::temp_dir().join(format!("aster-session-{}", u64::from_le_bytes(nonce)));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("session.events");
        let (tx, rx) = mpsc::sync_channel(600);
        for n in 1..=550 {
            tx.try_send(Message::Event(n, "steam", "dialog-aster", Some(440))).unwrap();
        }
        let (done, ack) = mpsc::sync_channel(1);
        tx.try_send(Message::Exit(done)).unwrap();
        write_session(&path, rx, 1).unwrap();
        ack.try_recv().unwrap();
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
        let value = previous(&text, 0).unwrap();
        assert!(text.len() < MAX_BYTES as usize);
        assert_eq!(value["exitRecorded"], true);
        assert!(value["startedBeforeBoot"].is_null());
        let events = value["events"].as_array().unwrap();
        assert_eq!(events.len(), KEEP);
        assert_eq!(events.first().unwrap()["unixMs"], 551 - KEEP);
        assert_eq!(events.last().unwrap()["unixMs"], 550);
    }
}
