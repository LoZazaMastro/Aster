//! Decode only typed fields from Aster's own log. Paths, window titles,
//! raw IPC failures and identifiers from local libraries stay on the PC.
use super::{store_game, Stage};

fn number<T: std::str::FromStr>(field: &str, prefix: &str) -> Option<T> {
    field.strip_prefix(prefix)?.parse().ok()
}

fn steam(line: &str) -> Option<(u32, &str)> {
    let (id, rest) = line.split_once(": ")?;
    let digits = id.strip_prefix("steam:").unwrap_or(id);
    if digits.starts_with('0') { return None; }
    Some((cancel_id(digits)?, rest))
}

fn cancel_id(digits: &str) -> Option<u32> {
    if digits.len() > 10 || !digits.bytes().all(|c| c.is_ascii_digit()) { return None; }
    digits.parse().ok().filter(|&value| value != 0)
}

// Counters are consumed as JSON numbers. Discard out-of-range data rather
// than rounding it or accepting a 17-digit Steam ID as an observation.
fn measurement(value: &str) -> Option<u64> {
    if value.len() > 16 || !value.bytes().all(|b| b.is_ascii_digit()) { return None; }
    value.parse().ok().filter(|&n| n <= (1u64 << 53) - 1)
}

fn cancel_reason(error: &str) -> &'static str {
    match error {
        "Steam is busy" => "busy",
        "Return to Aster to continue" => "host-unavailable",
        "Steam hasn't confirmed the cancellation. Check the download status."
        | "Steam is busy with this game. Try again when it has finished" => "unconfirmed",
        "Steam's background update control isn't available" => "control-unavailable",
        "Steam canceled the installation, but some files may still be in the library." => "residue-unverified",
        _ => "other",
    }
}

// Neither the IPC argument nor an error supplied by the operating system
// belongs in the log. Unconfirmed does not mean that Steam refused a request.
pub(crate) fn record_steam_cancel_error(id: &str, phase: &str, result: &Result<(), String>) {
    if !matches!(phase, "pause" | "fresh" | "queued") { return; }
    if let (Some(appid), Err(error)) = (id.strip_prefix("steam:").and_then(cancel_id), result) {
        let reason = cancel_reason(error);
        if reason != "residue-unverified" {
            crate::log::warn(&format!("Steam cancel incomplete steam:{appid}: {phase} {reason}"));
        }
    }
}

fn cancellation(level: &str, message: &str) -> Option<Stage> {
    let (source, rest) = message.strip_prefix("Steam cancel ")?.split_once(' ')?;
    let (id, detail) = rest.split_once(": ")?;
    // Older fresh-install entries also accepted a bare catalog ID.
    let catalog_id = cancel_id(match id.strip_prefix("steam:") {
        Some(digits) => digits,
        None if source == "fresh" => id,
        None => return None,
    })?;
    let (phase, reason) = match (level, source) {
        ("WARN", "incomplete") => {
            let (phase, reason) = detail.split_once(' ')?;
            let phase = ["pause", "queued", "fresh"].into_iter().find(|&v| v == phase)?;
            let reason = ["busy", "unconfirmed", "control-unavailable", "host-unavailable", "other"]
                .into_iter().find(|&v| v == reason)?;
            (phase, reason)
        }
        ("INFO", "check") => {
            let reason = ["session-changed", "library-unverified", "queue-entry", "completed-row",
                "no-channel", "reply-unreadable", "read-timeout"].into_iter().find(|&v| v == detail)?;
            ("confirm", reason)
        }
        ("WARN", "fresh") => ("cleanup", match detail {
            "retained common" => "retained-common",
            "retained downloading" => "retained-downloading",
            "retained temp" => "retained-temp",
            "cleanup not confirmed, retained any unverified data" => "residue-unverified",
            _ => return None,
        }),
        ("INFO", "fresh") => {
            if let Some(raw) = detail.strip_prefix("Failed(").and_then(|v| v.strip_suffix(')')) {
                if raw.is_empty() || raw.len() > 4 || !raw.bytes().all(|b| b.is_ascii_digit()) { return None; }
                // The bridge uses zero for a missing reason.
                let code = raw.parse::<u16>().ok().filter(|&n| n != 0);
                return Some(Stage::SteamCancel { catalog_id, outcome: "Failed", code });
            }
            let outcome = ["Accepted", "Lost", "Prompted", "Unsupported"].into_iter().find(|&v| v == detail)?;
            return Some(Stage::SteamCancel { catalog_id, outcome, code: None });
        }
        _ => return None,
    };
    Some(Stage::SteamCancelIssue { catalog_id, phase, reason })
}

fn family(message: &str) -> Option<Stage> {
    let (ui, line) = match message.strip_prefix("[ui] ") {
        Some(line) => (true, line),
        None => (false, message),
    };
    let (id, detail) = line.strip_prefix("Steam family steam:")?.split_once(": ")?;
    if id.starts_with('0') || !id.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let catalog_id = id.parse::<u32>().ok()?;
    let (event, copies, pool) = match detail {
        "launch-blocked" => ("launch-blocked", None, None),
        "revoked" if !ui => ("revoked", None, None),
        _ if !ui => {
            // The borrower is not an owner. Each other member can contribute one copy.
            let (copies, pool) = detail.strip_prefix("loan-launch copies=")?.split_once(" pool=")?;
            if copies.len() != 1 || copies != pool { return None; }
            let count = copies.parse::<u8>().ok().filter(|n| (1..=5).contains(n))?;
            ("loan-launch", Some(count), Some(count))
        }
        _ => return None,
    };
    Some(Stage::SteamFamily { catalog_id, event, copies, pool })
}

// A response from Steam and a confirmed disappearance of the manifest
// are separate events. In particular, Lost can still be followed by removed.
fn uninstall(level: &str, message: &str) -> Option<Stage> {
    let (id, outcome, code) = if level == "WARN" {
        let (id, reason) = message.strip_prefix("Steam uninstall incomplete steam:")?.split_once(": ")?;
        let outcome = ["busy", "unverified", "host-unavailable", "not-started", "timeout"]
            .into_iter().find(|&known| reason == known)?;
        (id, outcome, None)
    } else if level != "INFO" {
        return None;
    } else if let Some(id) = message.strip_prefix("uninstall steam:") {
        (id, "requested", None)
    } else if let Some(id) = message.strip_prefix("uninstalled steam:") {
        (id, "removed", None)
    } else {
        let (id, reply) = message.strip_prefix("steam uninstall appid=")?.split_once(" outcome=")?;
        match reply {
            "Accepted" => (id, "accepted", None),
            "Lost" => (id, "lost", None),
            "Unsupported" => (id, "unsupported", None),
            "Prompted" => (id, "prompted", None),
            _ => {
                let raw = reply.strip_prefix("Failed(")?.strip_suffix(')')?;
                let number = raw.parse::<i64>().ok()?;
                if number.to_string() != raw { return None; }
                let code = u16::try_from(number).ok().filter(|n| (1..=9999).contains(n));
                (id, "failed", code)
            }
        }
    };
    if id.starts_with('0') { return None; }
    Some(Stage::SteamUninstall { catalog_id: cancel_id(id)?, outcome, code })
}

fn play_event(level: &str, message: &str) -> Option<Stage> {
    const EVENTS: &[&str] = &[
        "standard", "runtime-unavailable", "client-unavailable", "session-changed",
        "preflight-unavailable", "busy", "no-longer-ready", "options", "ineligible",
        "not-ready", "cover-ended", "preflight-expired", "unsupported",
        "expired-before-play", "submitted", "unconfirmed",
    ];
    if level != "INFO" { return None; }
    let (id, value) = message.strip_prefix("Steam play steam:")?.split_once(": ")?;
    if id.starts_with('0') { return None; }
    let catalog_id = cancel_id(id)?;
    let event = EVENTS.iter().copied().find(|&event| value == event)?;
    Some(Stage::SteamPlay { catalog_id, event })
}

#[test]
fn play_events_are_bound_to_a_public_catalog_number() {
    assert!(matches!(play_event("INFO", "Steam play steam:42: submitted"),
        Some(Stage::SteamPlay { catalog_id: 42, event: "submitted" })));
    for row in ["steam:42: unconfirmed detail", "steam:0: busy", "steam:042: busy",
        "steam:76561198000000000: submitted", "steam:1: name", "epic:42: submitted"] {
        assert!(play_event("INFO", &format!("Steam play {row}")).is_none());
    }
}

fn queue_event(level: &str, message: &str) -> Option<Stage> {
    const EVENTS: &[&str] = &[
        "queue-waiting-closed", "queue-expired-login", "queue-expired-closed",
        "queue-expired-control", "queue-player-changed", "queue-withdrawn",
    ];
    if level != "INFO" { return None; }
    let (id, value) = message.strip_prefix("Steam queue steam:")?.split_once(": ")?;
    if id.starts_with('0') { return None; }
    let catalog_id = cancel_id(id)?;
    let event = EVENTS.iter().copied().find(|&event| value == event)?;
    Some(Stage::SteamQueue { catalog_id, event })
}

#[test]
fn queue_events_require_a_public_catalog_number_and_fixed_code() {
    for value in ["queue-waiting-closed", "queue-expired-login", "queue-expired-closed",
        "queue-expired-control", "queue-player-changed", "queue-withdrawn"] {
        let line = format!("Steam queue steam:42: {value}");
        assert!(matches!(queue_event("INFO", &line), Some(Stage::SteamQueue { catalog_id: 42, event }) if event == value));
        assert!(queue_event("WARN", &line).is_none());
    }
    for row in ["steam:42: queue-withdrawn detail", "steam:0: queue-withdrawn", "steam:042: queue-withdrawn",
        "steam:76561198000000000: queue-withdrawn", "steam:42: other", "epic:42: queue-withdrawn"] {
        assert!(queue_event("INFO", &format!("Steam queue {row}")).is_none());
    }
}

pub(super) fn recognize(level: &str, message: &str) -> Option<Stage> {
    if let Some(event) = uninstall(level, message) { return Some(event); }
    if message.starts_with("Steam queue ") { return queue_event(level, message); }
    if message.starts_with("Steam play ") { return play_event(level, message); }
    if message.starts_with("Steam cancel ") { return cancellation(level, message); }
    if let Some(operation) = message.strip_prefix("Steam operation ") {
        let (catalog_id, detail) = steam(operation)?;
        if level == "WARN" {
            let count = detail.strip_prefix("Steam still has focus after ")?.strip_suffix(" attempts")?;
            return Some(Stage::SteamHandoff {
                catalog_id, outcome: "steam-still-focused", attempts: Some(count.parse().ok()?), elapsed_ms: None,
            });
        }
        if level != "INFO" { return None; }
        if let Some(value) = detail.strip_prefix("opening recovery armed=")
            .or_else(|| detail.strip_prefix("opening foreground lock acquired=")) {
            return Some(Stage::SteamOpening { catalog_id, protected: value.parse().ok()? });
        }
        if let Some(ms) = detail.strip_prefix("Aster focus confirmed after ") {
            return Some(Stage::SteamHandoff {
                catalog_id, outcome: "aster-confirmed", elapsed_ms: Some(measurement(ms.strip_suffix(" ms")?)?), attempts: None,
            });
        }
        if detail == "restoring focus to Aster" {
            return Some(Stage::SteamHandoff { catalog_id, outcome: "requested", attempts: None, elapsed_ms: None });
        }
        let mut fields = detail.strip_prefix("dialog focus ")?.split_ascii_whitespace();
        let requests = number::<u8>(fields.next()?, "requests=")?;
        let observed_returns = number::<u8>(fields.next()?, "observed_returns=")?;
        let last_request_ms = measurement(fields.next()?.strip_prefix("last_request_ms=")?)?;
        let handoff = number(fields.next()?, "handoff=")?;
        if requests == 0 || observed_returns > requests || fields.next().is_some() { return None; }
        return Some(Stage::SteamDialogFocus {
            catalog_id, requests, observed_returns, last_request_ms, handoff,
        });
    }
    if level != "INFO" { return None; }
    if let Some(event) = family(message) { return Some(event); }
    if let Some(line) = message.strip_prefix("Steam transfer ") {
        let (catalog_id, rest) = steam(line)?;
        let mut fields = rest.split_ascii_whitespace();
        let phase = fields.next()?;
        let phase = ["pending", "downloading", "installing", "paused", "verifying", "confirming"]
            .into_iter().find(|&p| p == phase)?;
        let (bytes, total) = fields.next()?.split_once('/')?;
        let flags = match fields.next()? {
            "flags=None" => None,
            value => Some(number(value.strip_suffix(')')?, "flags=Some(")?),
        };
        let live: bool = number(fields.next()?, "live=")?;
        let context = |value: &str| ["none", "self", "other", "both"].into_iter().find(|&v| v == value);
        let mut fields = fields.peekable();
        let playing = if fields.peek().is_some_and(|v| v.starts_with("playing=")) {
            Some(context(fields.next()?.strip_prefix("playing=")?)?)
        } else { None };
        let (bytes, total) = (measurement(bytes)?, measurement(total)?);
        if bytes > total { return None; }
        let mut launching = None;
        let mut step = None;
        let mut counter = None;
        let mut previous_counter = None;
        let mut previous_bytes = None;
        if fields.peek().is_some() {
            if playing.is_some() {
                launching = Some(context(fields.next()?.strip_prefix("launching=")?)?);
            }
            let state = fields.next()?.strip_prefix("step=")?;
            let source = fields.next()?.strip_prefix("counter=")?;
            let manifest = crate::steam_install::manifest_step(phase, flags);
            step = Some(if !live && state == manifest {
                manifest
            } else {
                ["manifest", "queued", "stopping", "preparing", "allocating", "starting",
                    "active", "paused", "paused-item", "paused-all", "paused-deferred", "paused-error",
                    "disk", "staging", "committing", "patching", "verifying", "ambiguous"]
                    .into_iter().find(|&s| s == state)?
            });
            if state.starts_with("paused-") && phase != "paused" { return None; }
            counter = Some(["manifest", "overview", "item", "disk", "missing", "hidden", "ambiguous"]
                .into_iter().find(|&s| s == source)?);
            if live == (state == "manifest" || state.starts_with("manifest-")) || live == (source == "manifest") { return None; }
            if matches!(state, "staging" | "committing" | "patching" | "verifying")
                && (phase != "installing" || source != "disk") { return None; }
            if state == "ambiguous" && source != "ambiguous" { return None; }
            if let Some(value) = fields.next() {
                let (prior, count) = value.strip_prefix("before=")?.split_once('/')?;
                let count = measurement(count)?;
                if !matches!(source, "item" | "overview") || count <= bytes || count > total { return None; }
                previous_counter = Some(["item", "overview"].into_iter().find(|&s| s == prior)?);
                previous_bytes = Some(count);
            }
        }
        if fields.next().is_some() { return None; }
        if phase == "confirming" {
            let record = crate::library::steam::Manifest { flags: flags?, ..Default::default() };
            if live || step != Some("manifest") || bytes != 0 || total != 0 || !record.installed()
                || record.flags & 2048 != 0 || record.transfer_phase().is_some() { return None; }
        }
        return Some(Stage::SteamTransfer {
            catalog_id, phase, bytes, total, flags, live, playing, launching, step, counter, previous_counter, previous_bytes,
        });
    }
    if let Some(line) = message.strip_prefix("Steam result ") {
        let (catalog_id, rest) = steam(line)?;
        let (code, size) = rest.split_once(" total=")?;
        let outcome = ["done", "canceled", "error", "untracked", "residue-unverified"]
            .into_iter().find(|&v| v == code)
            .or_else(|| crate::steam_install::transfer_failure_code(code))?;
        return Some(Stage::SteamResult { catalog_id, outcome, total: measurement(size)? });
    }
    if let Some(line) = message.strip_prefix("game process exited ") {
        let (id, rest) = line.split_once(" pid=")?;
        let (store, catalog_id) = store_game(id).unzip();
        let (_, flags) = rest.split_once(" surface_confirmed=")?;
        let (confirmed, exit_code) = match flags.split_once(" exit_code=") {
            Some((v, code)) => (v, code.parse().ok()),
            None => (flags, None),
        };
        return Some(Stage::GameProcessExit {
            store, catalog_id: catalog_id.flatten(), exit_code, surface_confirmed: confirmed.parse().ok()?,
        });
    }
    let (line, committed) = message.strip_prefix("session ended ").map(|line| (line, true))
        .or_else(|| message.strip_prefix("session ending ").map(|line| (line, false)))?;
    let (id, rest) = line.split_once(": process_exit=")?;
    let (store, catalog_id) = store_game(id).unzip();
    let (exit, rest) = rest.split_once(" missed_polls=")?;
    let (polls, flags) = rest.split_once(" closed_by_aster=")?;
    let mut fields = flags.split_whitespace();
    let closed_by_aster = fields.next()?.parse().ok()?;
    let (elapsed_seconds, surface_confirmed, exit_code) = if committed {
        let seconds = number::<u64>(fields.next()?, "elapsed_s=")?;
        let surface = match fields.next()?.strip_prefix("surface_confirmed=")? {
            "unknown" => None,
            value => Some(value.parse::<bool>().ok()?),
        };
        let code = match fields.next()?.strip_prefix("exit_code=")? {
            "unknown" => None,
            value => Some(value.parse::<u32>().ok()?),
        };
        (Some(seconds), surface, code)
    } else { (None, None, None) };
    if fields.next().is_some() { return None; }
    Some(Stage::SessionEnd {
        store, catalog_id: catalog_id.flatten(), process_exit: exit.parse().ok()?,
        missed_polls: polls.parse().ok()?, closed_by_aster, elapsed_seconds, surface_confirmed, exit_code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::recognize_line;

    #[test]
    fn steam_result_refusals_are_typed_and_private_text_is_rejected() {
        for code in ["disk-full", "confirmation-required", "account-changed", "busy", "control-unavailable",
            "license-unverified", "license-revoked", "game-unavailable", "install-path-unverified"] {
            let line = format!("7 INFO  Steam result steam:42: {code} total=0");
            let event = recognize_line(&line).unwrap();
            assert_eq!(serde_json::to_value(event).unwrap()["outcome"], code);
        }
        for detail in ["unrelated", "unknown-account", "disk-full extra"] {
            let line = format!("7 INFO  Steam result steam:42: {detail} total=0");
            assert!(recognize_line(&line).is_none());
        }
    }

    #[test]
    fn steam_uninstall_keeps_the_request_reply_and_final_check_distinct() {
        for (line, expected) in [
            ("uninstall steam:1532690", "requested"),
            ("steam uninstall appid=1532690 outcome=Accepted", "accepted"),
            ("steam uninstall appid=1532690 outcome=Lost", "lost"),
            ("steam uninstall appid=1532690 outcome=Prompted", "prompted"),
            ("steam uninstall appid=1532690 outcome=Unsupported", "unsupported"),
            ("uninstalled steam:1532690", "removed"),
        ] {
            assert!(matches!(uninstall("INFO", line),
                Some(Stage::SteamUninstall { catalog_id: 1532690, outcome, code: None }) if outcome == expected));
        }
        for reason in ["busy", "unverified", "host-unavailable", "not-started", "timeout"] {
            let line = format!("Steam uninstall incomplete steam:42: {reason}");
            assert!(matches!(uninstall("WARN", &line),
                Some(Stage::SteamUninstall { catalog_id: 42, outcome, code: None }) if outcome == reason));
            assert!(uninstall("INFO", &line).is_none());
        }
    }

    #[test]
    fn steam_uninstall_keeps_only_public_ids_and_small_failure_codes() {
        for (value, expected) in [("9", Some(9)), ("0", None), ("-1", None), ("76561198000000000", None)] {
            let line = format!("steam uninstall appid=42 outcome=Failed({value})");
            assert!(matches!(uninstall("INFO", &line),
                Some(Stage::SteamUninstall { catalog_id: 42, outcome: "failed", code }) if code == expected));
        }
        for line in [
            "uninstall steam:0", "uninstalled steam:0042", "uninstall steam:+1",
            "uninstall steam:76561198000000000", "uninstall manual:42", "uninstalled steam:1 private",
            "steam uninstall appid=42 outcome=Failed(path)", "steam uninstall appid=42 outcome=Accepted extra",
            "steam uninstall appid=42 outcome=Failed(+1)", "Steam uninstall incomplete steam:42: timeout private",
        ] {
            assert!(uninstall("INFO", line).is_none());
            assert!(uninstall("WARN", line).is_none());
        }
    }

    #[test]
    fn steam_uninstall_json_contains_no_raw_response() {
        let event = recognize_line("1797823149 INFO  steam uninstall appid=1532690 outcome=Failed(7)").unwrap();
        assert_eq!(serde_json::to_value(event).unwrap(), serde_json::json!({
            "unixSeconds": 1797823149, "stage": "steam-uninstall", "catalogId": 1532690,
            "outcome": "failed", "code": 7
        }));
    }

    #[test]
    fn cancellation_diagnostics_are_typed_and_omit_private_inputs() {
        for id in ["0", "+42", "76561198000000000", "42\n1 INFO  session", "secret", ""] {
            assert_eq!(cancel_id(id), None);
        }
        assert_eq!(cancel_id("42"), Some(42));
        assert_eq!(cancel_reason("unexpected C:\\Users\\name"), "other");
        assert_eq!(cancel_reason("Return to Aster to continue"), "host-unavailable");
        assert_eq!(cancel_reason("Steam is busy with this game. Try again when it has finished"), "unconfirmed");
        for local in ["unsent steam:42: Rearmed", "unsent steam:42: Superseded", "unsent steam:42: Retired",
            "timeout steam:42: before-dispatch", "timeout steam:42: dispatch-uncertain"] {
            assert!(recognize("INFO", &format!("Steam cancel {local}")).is_none());
        }
        let event = |line: &str| serde_json::to_value(recognize_line(&format!("7 {line}")).unwrap()).unwrap();
        assert_eq!(event("WARN  Steam cancel incomplete steam:42: pause busy"), serde_json::json!({
            "unixSeconds":7,"stage":"steam-cancel-issue","catalogId":42,"phase":"pause","reason":"busy"}));
        for reason in ["queue-entry", "completed-row", "session-changed", "no-channel", "read-timeout", "reply-unreadable", "library-unverified"] {
            let data = event(&format!("INFO  Steam cancel check steam:42: {reason}"));
            assert_eq!(data["phase"], "confirm");
            assert_eq!(data["reason"], reason);
        }
        assert_eq!(event("INFO  Steam cancel fresh 42: Accepted")["catalogId"], 42);
        assert_eq!(event("WARN  Steam cancel fresh steam:42: retained common")["reason"], "retained-common");
        assert_eq!(event("INFO  Steam cancel fresh steam:42: Failed(7)")["code"], 7);
        for outcome in ["Accepted", "Lost", "Prompted", "Unsupported", "Failed(0)"] {
            assert!(event(&format!("INFO  Steam cancel fresh steam:42: {outcome}")).get("code").is_none());
        }
        for detail in ["WARN  Steam cancel incomplete steam:42: pause C:\\Games",
            "WARN  Steam cancel incomplete steam:76561198000000000: pause busy",
            "WARN  Steam cancel incomplete steam:42: confirm busy", "INFO  Steam cancel incomplete steam:42: pause busy",
            "INFO  Steam cancel check steam:42: reply-unreadable details", "WARN  Steam cancel fresh steam:42: retained private",
            "INFO  Steam cancel fresh steam:42: Failed(-1)", "INFO  Steam cancel fresh steam:42: Failed(99999)"] {
            assert!(recognize_line(&format!("9 {detail}")).is_none(), "{detail}");
        }
    }

    #[test]
    fn family_events_keep_only_catalog_ids_and_verified_counts() {
        for (detail, event, count) in [
            ("Steam family steam:42: revoked", "revoked", None),
            ("Steam family steam:42: launch-blocked", "launch-blocked", None),
            ("[ui] Steam family steam:42: launch-blocked", "launch-blocked", None),
            ("Steam family steam:42: loan-launch copies=1 pool=1", "loan-launch", Some(1)),
            ("Steam family steam:42: loan-launch copies=5 pool=5", "loan-launch", Some(5)),
        ] {
            let entry = recognize_line(&format!("7 INFO  {detail}")).unwrap();
            assert_eq!(serde_json::to_value(entry).unwrap(), serde_json::json!({
                "unixSeconds": 7, "stage": "steam-family", "catalogId": 42,
                "event": event, "copies": count, "pool": count
            }));
        }
    }

    #[test]
    fn family_events_reject_generic_prompts_and_private_data() {
        for line in [
            "Steam family steam:42: prompt-fallback",
            "Steam family steam:42: revoked owner=private",
            "Steam family steam:42: launch-blocked copies=1 pool=1",
            "[ui] Steam family steam:42: revoked",
            "[ui] Steam family steam:42: loan-launch copies=1 pool=1",
            "Steam family steam:42: loan-launch copies=1 pool=2",
            "Steam family steam:42: loan-launch copies=1 pool=1 private",
            "Steam family steam:42: loan-launch copies=0 pool=0",
            "Steam family steam:42: loan-launch copies=6 pool=6",
            "Steam family steam:42: loan-launch copies=1",
            "Steam family steam:76561198000000000: revoked",
            "Steam family steam:+42: revoked",
            "Steam family steam:042: revoked",
            "Steam family steam:0: revoked",
            "Steam family app:private: revoked",
            "Steam family 42: revoked",
        ] {
            assert!(recognize_line(&format!("7 INFO  {line}")).is_none(), "{line}");
        }
        assert!(recognize_line("7 WARN  Steam family steam:42: revoked").is_none());
    }

    #[test]
    fn download_evidence_separates_requests_from_returns_and_verified_cleanup() {
        let lines = [
            "1 INFO  Steam operation 286690: dialog focus requests=3 observed_returns=2 last_request_ms=169 handoff=true",
            "2 INFO  Steam transfer steam:286690: pending 0/14853019168 flags=Some(1026) live=false",
            "3 INFO  Steam transfer steam:286690: downloading 47343216/14853019168 flags=None live=true",
            "4 INFO  Steam cancel fresh steam:286690: Accepted",
            "5 INFO  Steam result steam:286690: residue-unverified total=0",
            "6 WARN  Steam operation 286690: Steam still has focus after 3 attempts",
            "7 INFO  Steam operation 286690: Aster focus confirmed after 171 ms",
            "8 INFO  game process exited steam:356190 pid=123 surface_confirmed=true exit_code=3221225477",
            "9 INFO  session ending app:secret: process_exit=false missed_polls=3 closed_by_aster=false",
            "10 INFO  Steam operation 286690: opening recovery armed=true",
        ];
        let events: Vec<_> = lines.into_iter().filter_map(recognize_line).collect();
        let data = serde_json::to_value(&events).unwrap();
        assert_eq!(events.len(), lines.len());
        assert_eq!(data[0]["observedReturns"], 2);
        assert_eq!(data[1]["total"], 14853019168u64);
        assert_eq!(data[2]["live"], true);
        assert_eq!(data[4]["outcome"], "residue-unverified");
        assert_eq!(data[5]["attempts"], 3);
        assert_eq!(data[6]["elapsedMs"], 171);
        assert_eq!(data[7]["exitCode"], 0xc0000005u32);
        assert_eq!(data[8]["missedPolls"], 3);
        assert_eq!(data[9]["stage"], "steam-opening");
        assert_eq!(data[9]["protected"], true);
        assert!(recognize("INFO", "Steam operation 286690: opening foreground lock acquired=true user").is_none());
        assert!(!data.to_string().contains("secret"));
    }

    #[test]
    fn transfer_evidence_does_not_copy_free_text_or_paths() {
        for line in [
            "Steam result steam:12: token total=0",
            "Steam transfer steam:1: private 0/0 flags=None live=false",
            "Steam operation 22: Aster focus confirmed after -7 ms",
            "Steam transfer app:123: downloading 1/2 flags=None live=true",
            "Steam cancel fresh steam:4: Lost and private",
        ] {
            assert!(recognize("INFO", line).is_none());
        }
    }
}

#[test]
fn transfer_and_focus_counters_require_unambiguous_json_measurements() {
    assert_eq!(measurement("9007199254740991"), Some(9_007_199_254_740_991));
    assert!(recognize("INFO", "Steam transfer steam:42: downloading 5000000000/5000000000 flags=None live=true").is_some());
    for line in [
        "Steam transfer steam:0: pending 0/0 flags=None live=false",
        "Steam transfer steam:+42: pending 0/0 flags=None live=false",
        "Steam transfer steam:42: downloading 21/20 flags=None live=true",
        "Steam transfer steam:42: downloading 0/76561198000000000 flags=None live=true",
        "Steam result steam:42: done total=9007199254740992",
        "Steam result steam:0042: done total=9",
        "Steam operation 42: Aster focus confirmed after 76561198000000000 ms",
        "Steam operation 42: dialog focus requests=0 observed_returns=0 last_request_ms=0 handoff=true",
        "Steam operation 42: dialog focus requests=1 observed_returns=2 last_request_ms=4 handoff=true",
        "Steam operation 42: dialog focus requests=1 observed_returns=1 last_request_ms=76561198000000000 handoff=true",
        "Steam operation 42: dialog focus requests=1 observed_returns=1 last_request_ms=4 handoff=true extra",
    ] { assert!(recognize("INFO", line).is_none()); }
}

#[test]
fn transfer_details_do_not_guess_a_pause_or_a_complete_installation() {
    let parse = |rest: &str| recognize("INFO", &format!("Steam transfer steam:42: {rest}"));
    for (phase, flags, expected) in [
        ("pending", 6, "manifest"), ("pending", 524_294, "manifest-allocating"),
        ("paused", 1_048_582, "manifest"), ("paused", 1542, "manifest-paused"),
        ("paused", 8_388_614, "manifest-stopping"), ("paused", 8_389_126, "manifest"),
        ("installing", 2_098_182, "manifest-staging"), ("installing", 4_195_334, "manifest-committing"),
        ("installing", 132_102, "manifest-validating"), ("installing", 263_174, "manifest-adding-files"),
        ("installing", 3_146_758, "manifest"), ("downloading", 3_146_758, "manifest"),
        ("confirming", 4, "manifest"),
    ] {
        assert_eq!(crate::steam_install::manifest_step(phase, Some(flags)), expected);
        let event = parse(&format!("{phase} 0/0 flags=Some({flags}) live=false step={expected} counter=manifest"));
        assert!(matches!(event, Some(Stage::SteamTransfer { step: Some(actual), .. }) if actual == expected));
    }
    assert!(parse("installing 1/2 flags=Some(6) live=true step=staging counter=disk").is_some());
    for line in [
        "installing 1/2 flags=Some(6) live=true step=staging counter=overview",
        "paused 0/0 flags=Some(6) live=false step=manifest-paused counter=manifest",
        "installing 1/2 flags=Some(6) live=false step=manifest-private counter=manifest",
        "confirming 0/0 flags=Some(516) live=false step=manifest counter=manifest",
        "confirming 0/0 flags=Some(6) live=false step=manifest counter=manifest",
        "confirming 0/0 flags=Some(4) live=true step=queued counter=missing",
        "pending 0/0 flags=None live=true step=ambiguous counter=overview",
    ] { assert!(parse(line).is_none()); }
}

#[test]
fn steam_session_context_is_optional_and_bounded() {
    let event = |suffix: &str| recognize("INFO", &format!("Steam transfer steam:42: paused 10/20 flags=Some(1538) live=true{suffix}"));
    assert!(event("").is_some());
    assert!(matches!(event(" playing=other"), Some(Stage::SteamTransfer { playing: Some("other"), .. })));
    assert!(event(" playing=other extra").is_none());
    assert!(event(" playing=private").is_none());
    let detail = " playing=none launching=other step=paused counter=item";
    assert!(matches!(event(&format!("{detail} before=overview/15")),
        Some(Stage::SteamTransfer { launching: Some("other"), previous_bytes: Some(15), .. })));
    assert!(event(" step=queued counter=missing").is_some());
    for suffix in [" before=item/2", " before=account/19", " before=overview/50", " extra"] {
        assert!(event(&format!("{detail}{suffix}")).is_none());
    }
    for field in ["launching=other", "step=paused", "counter=item"] {
        assert!(event(&detail.replace(field, "private")).is_none());
    }
    for step in ["paused-item", "paused-all", "paused-deferred", "paused-error"] {
        assert!(event(&format!(" playing=other launching=none step={step} counter=hidden")).is_some());
    }
    assert!(recognize("INFO", "Steam transfer steam:42: downloading 1/2 flags=None live=true step=paused-all counter=item").is_none());
}
