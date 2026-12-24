//! Diagnostics: one file a stranger attaches to an issue, enough to say what happened on a PC
//! nobody else will ever see, and why.
//!
//! **One stream.** Everything Aster notes is a line of aster.log, and every line is an event:
//! time, session (which run of Aster), area, event, level, and either fields or the line's text.
//! New code writes `stream::event(area, name, …)`, which stays a readable line (`input/pads
//! at=removed hid="…"`); older `log::info` lines are placed in an area by how they begin. The log
//! is the only store, so what a crash leaves behind is still there for the next run's report.
//!
//! **Areas** (stream::Area): app, library, metadata, launch, window, overlay, mode, display, audio,
//! input, steam, stores, install, music, media, accounts, network, emulation, ui, diag, other.
//!
//! **Snapshots** (machine.rs). Whole, when the report is made: Windows and Aster versions, CPU,
//! memory, each GPU with its driver, each screen (size, refresh, scale, main one, HDR), sound
//! devices, controllers (name, ids, USB or Bluetooth, XInput or HID, virtual or real, the drivers
//! under it, the four XInput slots), Windows' game switches, the settings that differ from a fresh
//! install, which accounts are linked (never whose), what each store's library holds, whether the
//! services Aster talks to answer. In small, as `diag/…` events in the stream: at each launch,
//! when the game's window is found, when a controller comes or goes, when something fails.
//!
//! **What was running** is sampled because something happened, never on a timer, and names only
//! software from a list (launchers, overlays, capture, remappers, anti-cheat: machine::SOFTWARE)
//! plus the launched game's own processes. Never the PC's process list.
//!
//! **The summary comes first** (summary.rs): the last runs, what failed and how often, the last
//! launch of each game with its outcome, each store's last scan, the controllers' last changes.
//! It is computed from the events below it, so every line of it can be checked.
//!
//! **Size.** aster.log restarts past 2 MB and keeps one older file. A report keeps, per area, the
//! last few hundred events and, apart, the last warnings and errors (Area::keep), so music can
//! never push a launch out. Lines repeating within an area become one event with a count and the
//! time of the last. A line is cut at 420 characters; all events together at EVENT_BYTES, giving
//! up ordinary ones before failures. Nothing is ever written per frame or per poll.
//!
//! **One .json file**, not an archive: GitHub takes .json up to 25 MB by drag and drop, a report
//! stays near a tenth of that, and whoever reads it opens it in the issue or an editor as it is.
//! Events are written one per line so the file reads like a log and still parses as JSON.
//!
//! **Privacy by construction.** Events carry facts Aster chose to note, not copies of what it
//! read. On the way out every text passes one gate (stream::Scrubber): the user's folder and
//! whatever this PC knows to be personal (Windows user, PC name, linked accounts' names) are
//! replaced, addresses, long numbers and web addresses past the host go, a line that mentions a
//! sign-in keeps only its time and area. Every program that opens a window keeps its name
//! and its title. LOCAL lines never leave. `export.withheld` says how
//! much was held back, so a gap is not mistaken for nothing having happened.

use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

mod crashes;
#[cfg(windows)]
pub(crate) use crashes::game::record as record_renderer_exit;
mod sessions;
pub(crate) mod controller;
mod operations;
pub(crate) mod transfers;
pub(crate) mod steam_focus;
pub(crate) mod journal;
mod snapshot;
mod machine;
mod summary;
pub(crate) mod stream;
pub(crate) mod launch_timeline;
pub(crate) use operations::record_steam_cancel_error;
pub(crate) use snapshot::{note_log_line, record_window_event, record_panel_close};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FrameSample {
    unix_ms: u64,
    frames: u32,
    median_ms: u32,
    p95_ms: u32,
    max_ms: u32,
    over_33_ms: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_callback_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observed_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    interrupted: Option<bool>,
    // Older reports and WebViews without Long Animation Frames omit these fields.
    #[serde(skip_serializing_if = "Option::is_none")]
    trigger: Option<FrameTrigger>,
    #[serde(skip_serializing_if = "Option::is_none")]
    long_frames: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    longest_frame_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocking_ms: Option<u32>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum FrameTrigger { Move, Show }

/// Protocol links and command arguments may contain credentials, even when
/// their source is a regular shortcut. Never format the full Launch object.
pub(crate) fn launch_summary(id: &str, launch: &crate::model::Launch) -> String {
    let kind = match launch {
        crate::model::Launch::Uri { .. } => "Uri",
        crate::model::Launch::Exe { .. } => "Exe",
    };
    let public_id = match store_game(id) {
        Some((store, Some(number))) => format!("{store}:{number}"),
        Some((store, None)) => format!("{store}:-"),
        None => "local".to_owned(),
    };
    format!("launch {public_id} via {kind}")
}

fn store_game(id: &str) -> Option<(&'static str, Option<u64>)> {
    let (source, key) = id.split_once(':')?;
    let source = ["steam", "gog", "epic", "ea", "amazon", "xbox", "ubisoft", "battlenet", "itch", "msstore"]
        .into_iter().find(|&item| item == source)?;
    // Steam app IDs are u32, not SteamID64. All exported catalog IDs must
    // also survive conversion to a JavaScript number without losing digits.
    let number = key.parse::<u64>().ok().filter(|&n| match source {
        "steam" => n > 0 && n <= u32::MAX as u64,
        "gog" | "itch" => (1..=9_007_199_254_740_991).contains(&n),
        _ => false,
    });
    Some((source, number))
}

const TAIL_SIZE: u64 = 512 * 1024;
const EVENT_LIMIT: usize = 160;
const SAVE_ERROR: &str = "Could not save the diagnostic report";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DiagnosticsClient {
    viewport_width: u32,
    viewport_height: u32,
    reduced_motion: bool,
    device_scale_percent: u32,
    webview_major: Option<u32>,
    ui_errors: u32,
    rejected_promises: u32,
    home_frames: Vec<FrameSample>,
    controllers: Vec<ControllerCapabilities>,
    declared_codec_support: CodecSupport,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ControllerCapabilities {
    standard_mapping: bool,
    buttons: u8,
    axes: u8,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CodecSupport {
    h264: bool,
    hevc: bool,
    av1: bool,
    vp8: bool,
    aac: bool,
    ac3: bool,
    eac3: bool,
    dts: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DisplayCapabilities {
    width: u64,
    height: u64,
    refresh_rate_hz: u64,
    connected_displays: usize,
    hdr_supported_displays: usize,
    hdr_enabled_displays: usize,
}

fn display_capabilities() -> Option<DisplayCapabilities> {
    let modes = crate::display_modes::read_modes(None).ok()?;
    let data = serde_json::to_value(modes).ok()?;
    let displays = data["displays"].as_array()?;
    let current = &data["current"];
    Some(DisplayCapabilities {
        width: current["width"].as_u64()?,
        height: current["height"].as_u64()?,
        refresh_rate_hz: current["hz"].as_u64()?,
        connected_displays: displays.len(),
        hdr_supported_displays: displays.iter().filter(|display| display["hdr"].is_boolean()).count(),
        hdr_enabled_displays: displays.iter().filter(|display| display["hdr"].as_bool() == Some(true)).count(),
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DiagnosticEvent {
    unix_seconds: u64,
    #[serde(flatten)]
    stage: Stage,
}

#[derive(Debug, Serialize)]
#[serde(tag = "stage", rename_all = "kebab-case", rename_all_fields = "camelCase")]
enum Stage {
    Startup,
    StartupTiming {
        clock: &'static str,
        phase: &'static str,
        elapsed_ms: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        outcome: Option<&'static str>,
    },
    LaunchRequested { store: Option<&'static str>, catalog_id: Option<u64> },
    GuideRequested { dashboard: bool },
    PanelRestore {
        outcome: &'static str,
        foreground_requested: bool,
        release_ms: u64,
        elapsed_ms: u64,
        attempts: u8,
    },
    SteamOpening { catalog_id: u32, protected: bool },
    SteamDialogFocus { catalog_id: u32, requests: u8, observed_returns: u8, last_request_ms: u64, handoff: bool },
    SteamHandoff { catalog_id: u32, outcome: &'static str, elapsed_ms: Option<u64>, attempts: Option<u8> },
    SteamTransfer { catalog_id: u32, phase: &'static str, bytes: u64, total: u64, flags: Option<u32>, live: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        playing: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        launching: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        step: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        counter: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        previous_counter: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        previous_bytes: Option<u64>,
    },
    SteamResult { catalog_id: u32, outcome: &'static str, total: u64 },
    SteamCancel {
        catalog_id: u32,
        outcome: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<u16>,
    },
    SteamCancelIssue { catalog_id: u32, phase: &'static str, reason: &'static str },
    SteamUninstall {
        catalog_id: u32,
        outcome: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<u16>,
    },
    SteamReader { surface: &'static str, event: &'static str },
    SteamQueue { catalog_id: u32, event: &'static str },
    SteamPlay { catalog_id: u32, event: &'static str },
    SteamFamily { catalog_id: u32, event: &'static str, copies: Option<u8>, pool: Option<u8> },
    GameProcessExit { store: Option<&'static str>, catalog_id: Option<u64>, exit_code: Option<u32>, surface_confirmed: bool },
    SessionEnd { store: Option<&'static str>, catalog_id: Option<u64>, process_exit: bool, missed_polls: u32, closed_by_aster: bool,
        elapsed_seconds: Option<u64>, surface_confirmed: Option<bool>, exit_code: Option<u32> },
    NativeCrash,
    GamingMode { event: &'static str },
    GameWindowReady { fullscreen: bool, faded: bool, store: Option<&'static str>, catalog_id: Option<u64> },
    GameWindowTimeout { seconds: u16, store: Option<&'static str>, catalog_id: Option<u64> },
    GameProcessTimeout { seconds: u16, store: Option<&'static str>, catalog_id: Option<u64> },
    CinemaFirstFrame { source: &'static str, ready_state: u8 },
    CinemaPlaybackFailed { reason: &'static str, source: &'static str, ready_state: u8 },
    CinemaTorrentFailed { reason: &'static str },
    Controller { #[serde(flatten)] data: controller::Observation },
    ControllerPanel { #[serde(flatten)] data: controller::Summary },
}

fn recognize_line(line: &str) -> Option<DiagnosticEvent> {
    let (time, message) = line.split_once(' ')?;
    let unix_seconds = time.parse().ok()?;
    let (level, message) = message.split_once(' ')?;
    let stage = recognize_stage(level, message.trim_start())?;
    Some(DiagnosticEvent { unix_seconds, stage })
}

fn startup_timing(message: &str) -> Option<Stage> {
    const NATIVE: &[&str] = &[
        "enter", "setup-enter", "log-ready", "state-loaded", "library-cache-ready", "services-ready",
        "gaming-mode-start", "gaming-mode-applied", "gaming-mode-apply-failed", "window-shown",
        "setup-complete", "webview-page-started", "webview-page-finished",
        "cached-library-hit", "cached-library-miss",
    ];
    const WEB: &[&str] = &[
        "module-ready", "settings", "cached-library", "running-games", "accounts", "initial-state-ready",
        "update-check", "update-waiting", "update-complete", "library-scan", "library-ready", "library-enrichment",
        "gaming-mode-status", "stremio-status", "music-status", "services-ready", "boot-error", "welcome-ready",
        "welcome-finished", "welcome-motion-start", "update-transfer-started", "update-transfer-half",
        "update-transfer-complete", "tab-prepared", "tab-first-open",
    ];

    let (clock, phases, timing) = if let Some(rest) = message.strip_prefix("startup native ") {
        ("native", NATIVE, rest)
    } else {
        ("web", WEB, message.strip_prefix("[ui] startup web ")?)
    };
    let mut fields = timing.split_whitespace();
    let phase = fields.next()?;
    let phase = phases.iter().copied().find(|name| *name == phase)?;
    if matches!(phase, "tab-prepared" | "tab-first-open") {
        // Keep elapsed time and duration only, never the active view or a route.
        if !matches!(fields.next()?, "home" | "apps" | "library" | "steam" | "gamepass" | "xboxstore"
            | "settings" | "music" | "spotify" | "youtubeMusic" | "streaming" | "news" | "discord") {
            return None;
        }
    }
    let elapsed_ms = fields.next()?.strip_prefix("elapsed_ms=")?.parse::<u64>().ok()?;
    let (duration_ms, outcome) = match fields.next() {
        None => (None, None),
        Some(duration) if clock == "web" => {
            let duration_ms = duration.strip_prefix("duration_ms=")?.parse::<u64>().ok()?;
            let outcome = match fields.next()? {
                "outcome=ok" => "ok",
                "outcome=error" => "error",
                _ => return None,
            };
            if duration_ms > elapsed_ms || fields.next().is_some() { return None; }
            (Some(duration_ms), Some(outcome))
        }
        _ => return None,
    };
    Some(Stage::StartupTiming { clock, phase, elapsed_ms, duration_ms, outcome })
}

// A released panel is not proof of game focus. Aster also releases its
// panel when the user has switched to another app or tab.
fn panel_restore(level: &str, message: &str) -> Option<Stage> {
    let (outcome, fields) = match level {
        "INFO" => ("released", message.strip_prefix("Control Center restore: foreground=")?),
        "WARN" => ("exhausted", message.strip_prefix("Control Center restore exhausted: foreground=")?),
        _ => return None,
    };
    let (foreground, fields) = fields.split_once(" release_ms=")?;
    let (release, fields) = fields.split_once(" total_ms=")?;
    let (total, attempts) = fields.split_once(" attempts=")?;
    let release_ms = release.parse::<u64>().ok()?;
    let elapsed_ms = total.parse::<u64>().ok()?;
    let attempts = attempts.parse::<u8>().ok()?;
    if attempts == 0 || release_ms > elapsed_ms || elapsed_ms > 9_007_199_254_740_991 { return None; }
    Some(Stage::PanelRestore {
        outcome, foreground_requested: foreground.parse().ok()?, release_ms, elapsed_ms, attempts,
    })
}

fn recognize_stage(level: &str, message: &str) -> Option<Stage> {
    if let Some(reader) = message.strip_prefix("Steam reader ").filter(|_| level == "INFO") {
        let (surface, event) = reader.split_once(": ")?;
        let surface = ["login", "store", "community"].into_iter().find(|&v| v == surface)?;
        let event = ["closing", "busy", "retry", "recovered", "failed", "timeout",
            "expired", "closed", "invalid-reply", "cleanup"].into_iter().find(|&v| v == event)?;
        return Some(Stage::SteamReader { surface, event });
    }
    if message.starts_with("Control Center restore") { return panel_restore(level, message); }
    if message.starts_with("controller: ") {
        return if level == "INFO" { controller::observation(message) } else { None };
    }
    if let Some(stage) = operations::recognize(level, message) { return Some(stage); }
    if level == "INFO" {
        if let Some(stage) = startup_timing(message) { return Some(stage); }
    }
    if level == "INFO" {
        let event = match message {
            "mode startup override" => Some("startup-override"),
            "mode startup preference" => Some("startup-preference"),
            "mode startup recovery flag" => Some("startup-recovery-flag"),
            "mode startup shift" => Some("startup-shift"),
            "mode request gaming" => Some("request-gaming"),
            "mode request desktop" => Some("request-desktop"),
            "mode apply gaming" => Some("apply-gaming"),
            "mode apply desktop" => Some("apply-desktop"),
            "mode Steam input" => Some("steam-input"),
            "mode shell guardian recovered" => Some("shell-guardian-recovered"),
            _ => None,
        };
        if let Some(event) = event { return Some(Stage::GamingMode { event }); }
    }
    if level == "WARN" {
        match message {
            "mode shell guardian unavailable" => return Some(Stage::GamingMode { event: "shell-guardian-unavailable" }),
            "mode window unavailable" => return Some(Stage::GamingMode { event: "window-unavailable" }),
            "mode fullscreen failed" => return Some(Stage::GamingMode { event: "fullscreen-failed" }),
            _ => {}
        }
    }
    if level == "INFO" && message.starts_with("--- Aster ") && message.ends_with(" started ---") {
        return Some(Stage::Startup);
    }
    if level == "INFO" && message.starts_with("launch window ready ") {
        let (prefix, flags) = message.rsplit_once(" fullscreen=")?;
        let (fullscreen, faded) = flags.split_once(" faded=")?;
        let game = prefix.strip_prefix("launch window ready ")?.split_once(" pid=")
            .and_then(|(id, _)| store_game(id));
        return Some(Stage::GameWindowReady { fullscreen: fullscreen.parse().ok()?, faded: faded.parse().ok()?,
            store: game.map(|g| g.0), catalog_id: game.and_then(|g| g.1) });
    }
    if level == "CRASH" { return Some(Stage::NativeCrash); }
    if level == "INFO" && (message.starts_with("Home held: dashboard requested") || message.starts_with("Home released: panel requested")) {
        return Some(Stage::GuideRequested { dashboard: message.starts_with("Home held:") });
    }
    if let Some(launch) = message.strip_prefix("launch ") {
        if level == "INFO" {
            // Older logs include the Debug representation. Its payload is never exported.
            let (id, launcher) = launch.split_once(" via ")?;
            let historical = (launcher.starts_with("Uri { uri: ") || launcher.starts_with("Exe { path: "))
                && launcher.ends_with(" }");
            if id.is_empty() || !(matches!(launcher, "Uri" | "Exe") || historical) { return None; }
            let game = store_game(id);
            return Some(Stage::LaunchRequested { store: game.map(|g|g.0), catalog_id: game.and_then(|g|g.1) });
        }
        if level == "WARN" {
            let timeout = |marker: &str| {
                let (id, elapsed) = launch.rsplit_once(marker)?;
                let game = store_game(id);
                Some((elapsed.strip_suffix('s')?.parse::<u16>().ok()?, game.map(|g| g.0), game.and_then(|g| g.1)))
            };
            if let Some((seconds, store, catalog_id)) = timeout(": foreground game window not confirmed within ") {
                return Some(Stage::GameWindowTimeout { seconds, store, catalog_id });
            }
            if let Some((seconds, store, catalog_id)) = timeout(": no process seen within ") {
                return Some(Stage::GameProcessTimeout { seconds, store, catalog_id });
            }
        }
    }
    if level == "INFO" {
        let details = message.strip_prefix("[ui] Cinema first frame (")?;
        let (source, ready_state) = playback_details(details, true)?;
        return Some(Stage::CinemaFirstFrame { source, ready_state });
    }
    if level != "WARN" {
        return None;
    }
    if let Some(playback) = message.strip_prefix("[ui] Cinema playback ") {
        let (reason, details) = playback.split_once(" (")?;
        let reason = match reason {
            "network" => "network",
            "decode" => "decode",
            "unsupported" => "unsupported",
            "timeout" => "timeout",
            _ => return None,
        };
        let (source, ready_state) = playback_details(details, false)?;
        return Some(Stage::CinemaPlaybackFailed { reason, source, ready_state });
    }
    let reason = match message.strip_prefix("[ui] Cinema torrent start ")? {
        "timeout" => "timeout",
        "transfer" => "transfer",
        "unavailable" => "unavailable",
        _ => return None,
    };
    Some(Stage::CinemaTorrentFailed { reason })
}

fn playback_details(details: &str, first_frame: bool) -> Option<(&'static str, u8)> {
    // Match the optional detail emitted by CinemaPlayer without retaining it.
    let mut parts = details.strip_suffix(')')?.split("; ");
    let source = match parts.next()? {
        "direct" => "direct",
        "file" => "file",
        "torrent" => "torrent",
        _ => return None,
    };
    let ready_state = parts.next()?.parse().ok()?;
    if let Some(extra) = parts.next() {
        if first_frame {
            if extra != "converted" { return None; }
        } else {
            let code = ["DEMUXER_ERROR_", "PIPELINE_ERROR_", "MEDIA_ERR_"].into_iter()
                .find_map(|prefix| extra.strip_prefix(prefix))?;
            if code.is_empty() || extra.len() > 96 || !code.bytes().all(|b| b.is_ascii_uppercase() || b == b'_') {
                return None;
            }
        }
    }
    if parts.next().is_some() { return None; }
    (ready_state <= 4).then_some((source, ready_state))
}

fn tail(path: &Path) -> std::io::Result<String> {
    Ok(tail_with_run(path, None)?.0)
}

fn tail_with_run(path: &Path, run_start: Option<u64>) -> std::io::Result<(String, Option<usize>)> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let start = length.saturating_sub(TAIL_SIZE);
    // Include one preceding byte to tell a clipped first row from a complete
    // row starting exactly on the boundary of the read window.
    let start = start.saturating_sub(1);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(length - start).read_to_end(&mut bytes)?;
    let first = if start == 0 { 0 } else {
        bytes.iter().position(|&b| b == b'\n').map_or(bytes.len(), |at| at + 1)
    };
    // Count complete rows before UTF-8 conversion, which can change byte
    // offsets. A truncated file leaves the session boundary unknown.
    let index = run_start.filter(|&offset| offset <= length).map(|offset| {
        let before = offset.saturating_sub(start + first as u64) as usize;
        let prefix = &bytes[first..][..before.min(bytes.len() - first)];
        prefix.iter().filter(|&&b| b == b'\n').count()
            + usize::from(!prefix.is_empty() && !prefix.ends_with(b"\n"))
    });
    let content = String::from_utf8_lossy(&bytes[first..]);
    // A concurrent append may leave a trailing line incomplete.
    Ok((content.rsplit_once('\n').map_or("", |(lines, _)| lines).to_owned(), index))
}

/// The most of one log file a report reads. The log restarts past 2 MB only when Aster starts,
/// so a run of many days can leave a longer one: its end is what matters.
const LOG_BYTES: u64 = 6 * 1024 * 1024;
/// All events of a report together. With the snapshots the file stays under 3 MB, an eighth of
/// what GitHub accepts, and opens at once in any editor.
const EVENT_BYTES: usize = 2_400_000;

/// Each screen by the name Windows shows, with HDR on, off or (null) not offered.
fn display_hdr() -> serde_json::Value {
    let Some(data) = crate::display_modes::read_modes(None).ok().and_then(|modes| serde_json::to_value(modes).ok())
        else { return serde_json::Value::Null };
    data["displays"].as_array().into_iter().flatten().take(16)
        .map(|display| serde_json::json!({"name": display["name"], "hdr": display["hdr"]})).collect()
}

/// The end of a log file, whole lines only.
fn log_text(path: &Path) -> String {
    let Ok(mut file) = File::open(path) else { return String::new() };
    let Ok(length) = file.metadata().map(|data| data.len()) else { return String::new() };
    let start = length.saturating_sub(LOG_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() { return String::new(); }
    let mut bytes = Vec::new();
    if file.take(LOG_BYTES).read_to_end(&mut bytes).is_err() { return String::new(); }
    let text = String::from_utf8_lossy(&bytes);
    // The first line of a part read from its middle is cut: it is left out.
    if start > 0 { text.split_once('\n').map_or("", |(_, rest)| rest).to_owned() } else { text.into_owned() }
}

/// Every text of a snapshot through the same gate as the log's lines.
fn public(value: serde_json::Value, scrub: &mut stream::Scrubber) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::String(text) => Value::String(scrub.text(&text).unwrap_or_else(|| "[withheld]".to_owned())),
        Value::Array(items) => Value::Array(items.into_iter().map(|item| public(item, scrub)).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(key, item)| (key, public(item, scrub))).collect()),
        other => other,
    }
}

/// The settings that are not what a fresh install has, by name. A switch or a number is shown;
/// a text only when it is one short word, since a text may be a folder, a key or a name.
fn changed_settings(now: &serde_json::Value, fresh: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    fn walk(path: &str, now: &Value, fresh: &Value, out: &mut serde_json::Map<String, Value>) {
        if now == fresh || out.len() >= 240 { return; }
        if let (Value::Object(now), fresh) = (now, fresh) {
            for (key, value) in now {
                let name = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                walk(&name, value, fresh.get(key).unwrap_or(&Value::Null), out);
            }
            return;
        }
        let lower = path.to_ascii_lowercase();
        let private = ["key", "token", "secret", "password", "session", "account", "user", "folder", "path", "dir"]
            .iter().any(|word| lower.contains(word));
        let shown = match now {
            Value::Bool(_) | Value::Number(_) | Value::Null => now.clone(),
            Value::String(text) if !private && !text.is_empty() && text.len() <= 32
                && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')) => now.clone(),
            Value::String(text) => Value::String(if text.is_empty() { "«empty»" } else { "«set»" }.to_owned()),
            Value::Array(items) => Value::String(format!("«list of {}»", items.len())),
            Value::Object(_) => Value::String("«set»".to_owned()),
        };
        out.insert(path.chars().take(96).collect(), shown);
    }
    let mut out = serde_json::Map::new();
    walk("", now, fresh, &mut out);
    Value::Object(out)
}

/// What Aster's own data says, read while the report is prepared: which accounts are linked
/// (never whose), what the library holds, the settings changed. With it, the texts this PC knows
/// to be personal, for the gate, and the games' titles for the summary.
fn aster_state(app: &tauri::AppHandle) -> (serde_json::Value, Vec<String>, std::collections::HashMap<String, String>) {
    use tauri::Manager;
    let state = app.state::<crate::store::AppState>();
    let mut personal: Vec<String> = ["USERNAME", "COMPUTERNAME"].into_iter().filter_map(|name| std::env::var(name).ok()).collect();
    if let Some(folder) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        personal.extend(folder.file_name().map(|name| name.to_string_lossy().into_owned()));
    }
    let (accounts, settings, added) = {
        let user = state.user.lock().unwrap_or_else(|error| error.into_inner());
        let accounts = &user.accounts;
        personal.push(accounts.xbox_gamertag.clone());
        personal.extend(accounts.gog_galaxy_account.clone());
        personal.extend(accounts.steam_account_id.map(|id| id.to_string()));
        personal.extend(accounts.external_store_links.values().filter(|link| link.len() >= 6).cloned());
        let stores: Vec<&str> = ["epic", "gog", "ea", "ubisoft", "battlenet", "amazon", "itch", "playnite"].into_iter()
            .filter(|store| accounts.external_store_sessions.contains_key(*store)).collect();
        let linked = serde_json::json!({
            "steam": accounts.steam_signed_in, "steamByQr": accounts.steam_qr, "xbox": !accounts.xbox_refresh.is_empty(),
            "discord": accounts.discord_linked, "amazon": accounts.amazon_linked, "stremio": !accounts.stremio_session.is_empty(),
            "ubisoftOwnSignIn": !accounts.ubisoft_session.is_empty(), "gogGalaxy": accounts.gog_galaxy_account.is_some(),
            "stores": stores,
        });
        let settings = match (serde_json::to_value(&user.settings), serde_json::to_value(crate::store::Settings::default())) {
            (Ok(now), Ok(fresh)) => changed_settings(&now, &fresh),
            _ => serde_json::Value::Null,
        };
        let added = serde_json::json!({"games": user.custom.len(), "linkedFolders": user.linked_game_folders.len(),
            "apps": user.apps.len()});
        (linked, settings, added)
    };
    let mut titles = std::collections::HashMap::new();
    let library = {
        let cache = state.cache.lock().unwrap_or_else(|error| error.into_inner());
        let mut stores = std::collections::BTreeMap::<String, (u32, u32)>::new();
        for game in &cache.library {
            let row = stores.entry(game.source.chars().take(24).collect()).or_default();
            row.0 += 1;
            row.1 += u32::from(game.install_dir.is_some());
            titles.insert(game.id.clone(), game.name.chars().take(80).collect());
        }
        let stores: std::collections::BTreeMap<String, serde_json::Value> = stores.into_iter()
            .map(|(store, (games, installed))| (store, serde_json::json!({"games": games, "installed": installed}))).collect();
        serde_json::json!({"shown": stores, "ownedOnSteamAccount": cache.owned_steam.len(),
            "ownedOnXboxAccount": cache.owned_xbox.len(), "addedByThePlayer": added})
    };
    let running = state.running.lock().map(|rows| rows.iter().map(|game| game.id.clone()).collect::<Vec<_>>()).unwrap_or_default();
    (serde_json::json!({"accountsLinked": accounts, "settingsChanged": settings, "library": library, "runningNow": running}),
        personal, titles)
}

/// Whether the services Aster talks to answer from this PC: the status and how long it took.
/// Nothing is sent but the request itself, and nothing of the answer is kept.
async fn reachability() -> Vec<serde_json::Value> {
    const SERVICES: [(&str, &str); 16] = [
        ("steam store", "store.steampowered.com"), ("steam api", "api.steampowered.com"),
        ("steam pictures", "cdn.cloudflare.steamstatic.com"), ("microsoft sign-in", "login.live.com"),
        ("xbox library", "titlehub.xboxlive.com"), ("microsoft catalog", "displaycatalog.mp.microsoft.com"),
        ("game pass catalog", "catalog.gamepass.com"), ("epic store", "store.epicgames.com"), ("gog", "api.gog.com"),
        ("steamgriddb", "www.steamgriddb.com"), ("launchbox", "gamesdb.launchbox-app.com"),
        ("retroachievements", "retroachievements.org"), ("github", "api.github.com"), ("spotify", "api.spotify.com"),
        ("youtube music", "music.youtube.com"), ("discord", "discord.com"),
    ];
    let Ok(client) = reqwest::Client::builder().timeout(std::time::Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none()).build() else { return Vec::new() };
    futures::future::join_all(SERVICES.into_iter().map(|(service, host)| {
        let client = client.clone();
        async move {
            let asked = std::time::Instant::now();
            let answer = client.head(format!("https://{host}/")).send().await;
            let ms = asked.elapsed().as_millis() as u64;
            match answer {
                Ok(answer) => serde_json::json!({"service": service, "host": host, "reachable": true,
                    "status": answer.status().as_u16(), "ms": ms}),
                Err(error) => serde_json::json!({"service": service, "host": host, "reachable": false, "ms": ms,
                    "error": if error.is_timeout() { "timeout" } else if error.is_connect() { "no-connection" } else { "other" }}),
            }
        }
    })).await
}

/// A part of the report: a value, a list written one item per line, or parts under one name.
enum Part {
    Value(serde_json::Value),
    Lines(Vec<String>),
    Group(Vec<(&'static str, Part)>),
}

/// Writes JSON the way a person reads it: what fits on a line stays on one line, the rest opens up.
fn write_value(value: &serde_json::Value, depth: usize, out: &mut String) {
    use serde_json::Value;
    let compact = value.to_string();
    let inner = "  ".repeat(depth + 1);
    match value {
        Value::Object(map) if compact.len() > 150 => {
            out.push_str("{\n");
            for (index, (key, item)) in map.iter().enumerate() {
                out.push_str(&inner);
                out.push_str(&Value::String(key.clone()).to_string());
                out.push_str(": ");
                write_value(item, depth + 1, out);
                out.push_str(if index + 1 < map.len() { ",\n" } else { "\n" });
            }
            out.push_str(&"  ".repeat(depth));
            out.push('}');
        }
        Value::Array(items) if compact.len() > 150 => {
            out.push_str("[\n");
            for (index, item) in items.iter().enumerate() {
                out.push_str(&inner);
                write_value(item, depth + 1, out);
                out.push_str(if index + 1 < items.len() { ",\n" } else { "\n" });
            }
            out.push_str(&"  ".repeat(depth));
            out.push(']');
        }
        _ => out.push_str(&compact),
    }
}

fn write_part(part: &Part, depth: usize, out: &mut String) {
    let inner = "  ".repeat(depth + 1);
    match part {
        Part::Value(value) => write_value(value, depth, out),
        Part::Lines(lines) if lines.is_empty() => out.push_str("[]"),
        Part::Lines(lines) => {
            out.push_str("[\n");
            for (index, line) in lines.iter().enumerate() {
                out.push_str(&inner);
                out.push_str(line);
                out.push_str(if index + 1 < lines.len() { ",\n" } else { "\n" });
            }
            out.push_str(&"  ".repeat(depth));
            out.push(']');
        }
        Part::Group(parts) => {
            out.push_str("{\n");
            for (index, (name, part)) in parts.iter().enumerate() {
                out.push_str(&format!("{inner}\"{name}\": "));
                write_part(part, depth + 1, out);
                out.push_str(if index + 1 < parts.len() { ",\n" } else { "\n" });
            }
            out.push_str(&"  ".repeat(depth));
            out.push('}');
        }
    }
}

const HOW_TO_READ: [&str; 9] = [
    "Start from `summary`: the last runs of Aster, what failed, the last launch of each game, each store's last scan, the controllers' last changes.",
    "`events` at the end is the log, oldest first, one event per line: t = Unix seconds, s = run of Aster (see summary.sessions), area, event, level, then msg or fields.",
    "n, tLast, last: the same event happened n times in a row up to tLast; `last` is its latest wording when it differs.",
    "diag events are samples taken when something happened: diag/running (gaming software running, name@version xCount), diag/game (the game's process tree), diag/pads, diag/displays.",
    "diag/pads: hid = each HID controller as vendor:product model bus xinput|hid [virtual] [drivers]; names = Windows' names; xinput = the four XInput slots.",
    "`machine` and `aster` are the state when the report was made, not when the problem happened: for that moment look at the diag events near it.",
    "Only software from Aster's list of gaming software and a launched game's own processes are named. Any other program that opens a window is named too, with its window title.",
    "~ stands for the user's folder; «user», «account», «id», «address» replace personal data; a line that mentioned a sign-in shows only [withheld].",
    "Each area keeps its latest events, warnings and errors apart from the rest: `export` says how many lines were read, joined, left out and withheld.",
];

fn read_recent_events(data_dir: &Path) -> (Vec<DiagnosticEvent>, Vec<sessions::Summary>) {
    let mut finalized = Vec::new();
    let mut events = Vec::new();
    for name in ["aster.log", "aster.old.log"] {
        if let Ok(contents) = tail(&data_dir.join(name)) {
            finalized.extend(contents.lines().rev().filter(|l| l.contains(" session ended ")).filter_map(recognize_line));
            events.extend(contents.lines().rev().filter_map(recognize_line).take(EVENT_LIMIT - events.len()));
        }
    }
    events.reverse();
    // Keep individual input logs separate. Only the latest structured panel
    // summaries join the main timeline, without changing its overall limit.
    if let Ok(contents) = tail(&data_dir.join("control-center-input.log")) {
        let mut panels: Vec<_> = contents.lines().rev().filter_map(controller::panel).take(12).collect();
        if !panels.is_empty() {
            panels.reverse();
            events.extend(panels);
            events.sort_by_key(|event| event.unix_seconds);
            events.drain(..events.len().saturating_sub(EVENT_LIMIT));
        }
    }
    (events, sessions::summarize(finalized.into_iter().rev()))
}

fn save_report(directory: &Path, generated_at: i64, json: &[u8]) -> std::io::Result<String> {
    for index in 0..32 {
        let suffix = if index == 0 { String::new() } else { format!("-{index}") };
        let name = format!("Aster-diagnostics-{generated_at}{suffix}.json");
        let path = directory.join(&name);
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let result = file.write_all(json).and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = result {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        return Ok(name);
    }
    Err(ErrorKind::AlreadyExists.into())
}

#[tauri::command]
pub(crate) async fn export_aster_diagnostics(
    app: tauri::AppHandle,
    destination: PathBuf,
    mut client: DiagnosticsClient,
) -> Result<String, &'static str> {
    if !destination.is_absolute() {
        crate::log::warn("diagnostics: invalid destination");
        return Err(SAVE_ERROR);
    }
    client.controllers.truncate(8);
    client.home_frames.truncate(12);
    let logs_dir = crate::paths::get().logs().to_owned();
    let version = app.package_info().version.to_string();
    let (state, personal, titles) = aster_state(&app);
    let network = reachability().await;
    let webview = tauri::webview_version().ok();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let directory = destination.canonicalize().map_err(|_| SAVE_ERROR)?;
        if !directory.is_dir() {
            return Err(SAVE_ERROR);
        }
        let generated_at = crate::model::now();
        let os_version = sysinfo::System::os_version().filter(|version| {
            !version.is_empty() && version.len() <= 32 && version.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.')
        });
        let windows = snapshot::windows_version();
        let os_version = os_version.or_else(|| windows["build"].as_u64().map(|b| format!("10.0.{b}")));
        let (recent_events, session_summary) = read_recent_events(&logs_dir);
        let mut reader = stream::Reader::new(stream::Scrubber::new(personal));
        reader.read(&log_text(&logs_dir.join("aster.old.log")));
        reader.read(&log_text(&logs_dir.join("aster.log")));
        // The snapshots pass the gate before the reader is closed: it counts what they withhold too.
        let mut machine = machine::snapshot();
        machine["displayNamesAndHdr"] = display_hdr();
        let machine = public(machine, &mut reader.scrub);
        let state = public(state, &mut reader.scrub);
        let done = reader.finish(EVENT_BYTES);
        let summary = summary::build(&done, &titles);
        let value = Part::Value;
        let json = |data: serde_json::Result<serde_json::Value>| Part::Value(data.unwrap_or_default());
        let report = Part::Group(vec![
            ("schemaVersion", value(5.into())),
            ("generatedAtUnixSeconds", value(generated_at.into())),
            ("howToRead", value(serde_json::json!(HOW_TO_READ))),
            ("versions", value(serde_json::json!({
                "aster": version,
                "buildRevision": option_env!("ASTER_BUILD_REVISION").and_then(|value| value.parse::<u32>().ok()),
                "webView2": webview,
                // Program Files, the user's folder or a portable copy behave differently.
                "installedIn": std::env::current_exe().ok().and_then(|exe| exe.parent().map(stream::path)),
                "windows": windows,
                "platform": { "os": std::env::consts::OS, "architecture": std::env::consts::ARCH, "osVersion": os_version },
            }))),
            ("summary", Part::Group(vec![
                ("sessions", value(summary.sessions)),
                ("failures", value(summary.failures)),
                ("lastLaunchOfEachGame", value(summary.launches)),
                ("library", value(summary.library)),
                ("controllers", value(summary.controllers)),
                // Windows' own record of programs that stopped working, and how the run before this one ended.
                ("windowsCrashRecords", value(crashes::recent())),
                ("previousSession", value(serde_json::json!(journal::report()))),
                ("failureCounts", value(serde_json::json!(snapshot::failures(&logs_dir)))),
            ])),
            ("export", value(serde_json::json!({
                "logLinesRead": done.lines, "events": done.events.len(), "linesJoinedAsRepeats": done.collapsed,
                "eventsLeftOut": done.dropped, "withheld": done.withheld, "eventBytes": done.bytes,
                "eventBytesAllowed": EVENT_BYTES,
            }))),
            ("machine", value(machine)),
            ("aster", Part::Group(vec![
                ("state", value(state)),
                ("gamingMode", value(crate::gaming_mode::diagnostics(&app))),
                ("display", json(serde_json::to_value(display_capabilities()))),
                // Home always plays its complete animations; the Windows setting stays in `client`.
                ("homeMotion", value(serde_json::json!({ "preference": "full", "reduced": false }))),
                ("client", json(serde_json::to_value(&client))),
            ])),
            ("network", value(network.into())),
            ("records", Part::Group(vec![
                ("windowEvents", json(serde_json::to_value(snapshot::windows()))),
                ("launchTimelines", json(serde_json::to_value(launch_timeline::snapshot()))),
                ("installHistory", json(serde_json::to_value(transfers::snapshot()))),
                ("steamFocus", json(serde_json::to_value(steam_focus::snapshot()))),
                ("steamInstallRequests", json(serde_json::to_value(steam_focus::requests()))),
                ("recognisedEvents", json(serde_json::to_value(&recent_events))),
                ("gameSessions", json(serde_json::to_value(&session_summary))),
            ])),
            ("events", Part::Lines(done.events.iter().filter_map(|event| serde_json::to_string(event).ok()).collect())),
        ]);
        let mut json = String::new();
        write_part(&report, 0, &mut json);
        json.push('\n');
        save_report(&directory, generated_at, json.as_bytes()).map_err(|_| SAVE_ERROR)
    }).await.unwrap_or(Err(SAVE_ERROR));
    if result.is_err() { crate::log::warn("diagnostics: failed to save report"); }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_passes_the_same_gate_as_the_log() {
        let mut scrub = stream::Scrubber::new(["Mario".to_owned()]);
        let snapshot = serde_json::json!({
            "audio": [{"name": "Mario's headset", "default": true}],
            "path": r"C:\Users\mario\AppData\Local\Aster", "count": 3,
            "odd": "refresh token here",
        });
        assert_eq!(public(snapshot, &mut scrub), serde_json::json!({
            "audio": [{"name": "«user»'s headset", "default": true}],
            "path": r"C:\Users\~\AppData\Local\Aster", "count": 3,
            "odd": "[withheld]",
        }));
        assert_eq!(scrub.withheld, 1);
    }

    #[test]
    fn changed_settings_show_switches_and_hide_what_the_player_typed() {
        let fresh = serde_json::json!({"sounds": true, "language": "", "steamgriddbKey": "", "aster": {"theme": "dark", "scale": 100, "musicFolder": ""}});
        let now = serde_json::json!({"sounds": false, "language": "it", "steamgriddbKey": "abc123", "aster": {"theme": "dark", "scale": 125,
            "musicFolder": r"D:\Musica di Mario", "wallpaper": "My holiday photo.jpg", "tabs": ["home", "library"], "new": {"deep": true}}});
        assert_eq!(changed_settings(&now, &fresh), serde_json::json!({
            "sounds": false, "language": "it", "steamgriddbKey": "«set»", "aster.scale": 125, "aster.musicFolder": "«set»",
            "aster.wallpaper": "«set»", "aster.tabs": "«list of 2»", "aster.new.deep": true,
        }));
        assert_eq!(changed_settings(&fresh, &fresh), serde_json::json!({}));
    }

    #[test]
    fn a_report_is_json_with_one_event_per_line_and_stays_within_its_size() {
        // A log far larger than the report may be: every line different, so nothing can be joined.
        let mut log = String::from("1 INFO  --- Aster 1.1.1 started ---\n");
        for at in 0..60_000u32 {
            let word: String = at.to_string().bytes().map(|digit| (b'a' + digit - b'0') as char).collect();
            let area = ["scan", "launch", "controller", "steam", "install", "emulation/launch"][at as usize % 6];
            log.push_str(&format!("{} INFO  {area} {word} {}\n", 2 + at, "y".repeat(300)));
        }
        let mut reader = stream::Reader::new(stream::Scrubber::new([]));
        reader.read(&log);
        let done = reader.finish(EVENT_BYTES);
        let lines: Vec<String> = done.events.iter().map(|event| serde_json::to_string(event).unwrap()).collect();
        let second = serde_json::json!({"output": "DISPLAY2", "width": 1920, "height": 1080, "hz": 60});
        let report = Part::Group(vec![
            ("schemaVersion", Part::Value(5.into())),
            ("summary", Part::Group(vec![("failures", Part::Value(serde_json::json!([])))])),
            ("machine", Part::Value(serde_json::json!({"displays": [{"output": "DISPLAY1", "width": 3840, "height": 2160, "hz": 120},
                {"output": "DISPLAY3", "width": 2560, "height": 1440, "hz": 144}, second.clone()], "long": "z".repeat(400)}))),
            ("none", Part::Lines(Vec::new())),
            ("events", Part::Lines(lines.clone())),
        ]);
        let mut text = String::new();
        write_part(&report, 0, &mut text);
        assert!(text.len() < EVENT_BYTES + 64 * 1024 && text.len() < 25 * 1024 * 1024 / 8, "{}", text.len());
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["events"].as_array().unwrap().len(), lines.len());
        assert_eq!(parsed["machine"]["displays"][2]["hz"], 60);
        assert_eq!(parsed["none"], serde_json::json!([]));
        // Each event is one line of the file, and so is each small object of a snapshot.
        assert!(text.lines().any(|line| line.trim_end_matches(',') == format!("    {}", lines[0])));
        assert!(text.contains(&format!("\n      {second}\n")));
        assert_eq!(done.events.last().unwrap().t, 60_001);
    }

    #[test]
    fn panel_restore_release_does_not_assert_renderer_focus() {
        let row = recognize_line("1797819620 INFO  Control Center restore: foreground=true release_ms=0 total_ms=232 attempts=1").unwrap();
        assert_eq!(serde_json::to_value(row).unwrap(), serde_json::json!({
            "unixSeconds": 1797819620, "stage": "panel-restore", "foregroundRequested": true,
            "releaseMs": 0, "elapsedMs": 232, "attempts": 1, "outcome": "released"
        }));
        assert!(matches!(panel_restore("INFO", "Control Center restore: foreground=false release_ms=0 total_ms=0 attempts=1"),
            Some(Stage::PanelRestore { outcome: "released", foreground_requested: false, .. })));
        assert!(matches!(panel_restore("WARN", "Control Center restore exhausted: foreground=true release_ms=32 total_ms=3200 attempts=32"),
            Some(Stage::PanelRestore { outcome: "exhausted", attempts: 32, .. })));
    }

    #[test]
    fn panel_restore_rejects_partial_or_free_form_observations() {
        for line in [
            "Control Center restore: last attempt after 1000 ms, private",
            "Control Center restore: foreground=true release_ms=9 total_ms=8 attempts=1",
            "Control Center restore: foreground=true release_ms=1 total_ms=8 attempts=0",
            "Control Center restore: foreground=true release_ms=1 total_ms=8 attempts=1 user",
            "Control Center restore: foreground=false release_ms=1 total_ms=76561198000000000 attempts=1",
            "Control Center restore exhausted: foreground=true release_ms=1 total_ms=8 attempts=1",
        ] {
            assert!(panel_restore("INFO", line).is_none());
        }
    }

    #[test]
    fn home_sample_preserves_previous_fields_and_marks_short_observations() {
        let mut sample = serde_json::json!({
            "unixMs": 123, "frames": 1, "medianMs": 310, "p95Ms": 310,
            "maxMs": 310, "over33Ms": 1
        });
        let round_trip = |value: &serde_json::Value| {
            let frame: FrameSample = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(frame).unwrap(), *value);
        };
        round_trip(&sample);
        sample["firstCallbackMs"] = 310.into();
        sample["observedMs"] = 310.into();
        sample["interrupted"] = true.into();
        round_trip(&sample);
        sample["title"] = "private".into();
        assert!(serde_json::from_value::<FrameSample>(sample).is_err());
    }

    #[test]
    fn home_sample_accepts_long_frame_counts_and_only_known_triggers() {
        let mut sample = serde_json::json!({
            "unixMs": 1, "frames": 60, "medianMs": 16, "p95Ms": 40, "maxMs": 120, "over33Ms": 2,
            "trigger": "show", "longFrames": 2, "longestFrameMs": 120, "blockingMs": 75
        });
        let frame: FrameSample = serde_json::from_value(sample.clone()).unwrap();
        assert_eq!(serde_json::to_value(frame).unwrap(), sample);
        sample["trigger"] = "scroll".into();
        assert!(serde_json::from_value::<FrameSample>(sample.clone()).is_err());
        sample["trigger"] = "move".into();
        sample["longFrames"] = (-1).into();
        assert!(serde_json::from_value::<FrameSample>(sample).is_err());
    }

    #[test]
    fn startup_timing_exports_only_known_numeric_phases() {
        let native = recognize_line("100 INFO  startup native setup-enter elapsed_ms=124100").unwrap();
        let web = recognize_line("101 INFO  [ui] startup web cached-library elapsed_ms=950 duration_ms=850 outcome=ok").unwrap();
        let data = serde_json::json!([native, web]);
        assert_eq!(data[0]["stage"], "startup-timing");
        assert_eq!(data[0]["clock"], "native");
        assert_eq!(data[0]["elapsedMs"], 124_100);
        assert_eq!(data[1]["clock"], "web");
        assert_eq!(data[1]["durationMs"], 850);
        assert_eq!(data[1]["outcome"], "ok");
        for unsafe_line in [
            "101 INFO  startup native unknown elapsed_ms=20",
            "101 INFO  [ui] startup web settings elapsed_ms=20 duration_ms=21 outcome=ok",
            "101 INFO  [ui] startup web settings elapsed_ms=20 duration_ms=4 outcome=secret",
            "101 INFO  startup native enter elapsed_ms=1 password=value",
            "101 INFO  [ui] startup web settings elapsed_ms=20 duration_ms=4 outcome=ok extra",
        ] {
            assert!(recognize_line(unsafe_line).is_none(), "{unsafe_line}");
        }
    }

    #[test]
    fn cinema_events_with_a_detail_are_kept_without_the_detail() {
        let fail = recognize_line("1 WARN  [ui] Cinema playback decode (direct; 2; PIPELINE_ERROR_DECODE)").unwrap();
        let frame = recognize_line("2 INFO  [ui] Cinema first frame (torrent; 4; converted)").unwrap();
        assert!(matches!(fail.stage, Stage::CinemaPlaybackFailed { reason: "decode", source: "direct", ready_state: 2 }));
        assert!(matches!(frame.stage, Stage::CinemaFirstFrame { source: "torrent", ready_state: 4 }));
        assert!(!serde_json::to_string(&[fail, frame]).unwrap().contains("PIPELINE"));
        for line in ["3 WARN  [ui] Cinema playback decode (direct; 2; https://x?token=y)",
            "4 WARN  [ui] Cinema playback decode (direct; 2; converted; extra)",
            "5 INFO  [ui] Cinema first frame (file; 4; )",
            "6 WARN  [ui] Cinema playback timeout (direct; 2; converted)",
            "7 WARN  [ui] Cinema playback decode (direct; 2; SECRET_ID)",
            "8 INFO  [ui] Cinema first frame (file; 4; MEDIA_ERR_NETWORK)"] {
            assert!(recognize_line(line).is_none(), "{line}");
        }
    }

    #[test]
    fn only_dispatch_lines_count_as_launch_requests() {
        assert!(recognize_line(r"5 INFO  launch steam:1: its shortcut runs C:\Play via Steam\x.exe").is_none());
        assert!(matches!(recognize_line(r#"6 INFO  launch steam:10 via Uri { uri: "steam://rungameid/10" }"#).unwrap().stage,
            Stage::LaunchRequested { store: Some("steam"), catalog_id: Some(10) }));
        // An id with spaces (a manual game) still counts, with no store.
        assert!(matches!(recognize_line(r#"7 INFO  launch manual:My Game via Exe { path: "x", args: [], cwd: None }"#).unwrap().stage,
            Stage::LaunchRequested { store: None, catalog_id: None }));
    }

    #[test]
    fn public_dispatch_records_survive_without_protocol_or_command_line() {
        use crate::model::Launch;
        let uri = Launch::Uri { uri: "custom://hidden?token=private".into() };
        let exe = Launch::Exe {
            path: "hidden.exe".into(), args: vec!["--password=private".into()], cwd: Some("private".into()),
        };
        for (id, method, expected) in [
            ("steam:356190", &uri, "launch steam:356190 via Uri"),
            ("steam:76561190000000001", &uri, "launch steam:- via Uri"),
            ("gog:123", &exe, "launch gog:123 via Exe"),
            ("epic:private", &uri, "launch epic:- via Uri"),
            ("manual:private via exe", &exe, "launch local via Exe"),
        ] {
            let record = launch_summary(id, method);
            assert_eq!(record, expected);
            let event = recognize_line(&format!("1 INFO  {record}")).unwrap();
            assert!(matches!(event.stage, Stage::LaunchRequested { .. }));
            let json = serde_json::to_string(&event).unwrap();
            for value in ["76561190000000001", "hidden", "private", "password", "token"] {
                assert!(!json.contains(value));
            }
        }
        assert!(recognize_line("1 INFO  launch steam:200 via Uri { arbitrary }").is_none());
    }

    #[test]
    fn welcome_and_tab_timings_never_expose_the_selected_view() {
        for name in ["welcome-motion-start", "update-transfer-started", "update-transfer-half", "update-transfer-complete"] {
            assert!(recognize_line(&format!("1 INFO  [ui] startup web {name} elapsed_ms=340")).is_some());
        }
        for name in ["tab-prepared", "tab-first-open"] {
            let event = recognize_line(&format!("1 INFO  [ui] startup web {name} settings elapsed_ms=3600 duration_ms=353 outcome=ok")).unwrap();
            let json = serde_json::to_string(&event).unwrap();
            assert!(json.contains(name) && !json.contains("settings"));
            assert!(recognize_line(&format!("1 INFO  [ui] startup web {name} private elapsed_ms=3600")).is_none());
        }
    }

    #[test]
    fn tail_preserves_a_complete_first_line_at_the_byte_limit() {
        let path = std::env::temp_dir().join(format!("aster-tail-test-{}", std::process::id()));
        let mut file = OpenOptions::new().create_new(true).write(true).open(&path).unwrap();
        let first = "1 INFO  launch steam:10 via Uri\n";
        file.write_all(b"older\n").unwrap();
        file.write_all(first.as_bytes()).unwrap();
        file.write_all(&vec![b'x'; TAIL_SIZE as usize - first.len()]).unwrap();
        drop(file);
        let content = tail(&path).unwrap();
        assert_eq!(super::tail_with_run(&path, Some(0)).unwrap().1, Some(0));
        assert_eq!(super::tail_with_run(&path, Some(6)).unwrap().1, Some(0));
        assert_eq!(super::tail_with_run(&path, Some(6 + first.len() as u64)).unwrap().1, Some(1));
        assert_eq!(super::tail_with_run(&path, Some(u64::MAX)).unwrap().1, None);
        fs::remove_file(&path).unwrap();
        assert_eq!(content, first.trim_end());
    }

    #[test]
    fn hardware_model_line_is_local_only() {
        assert!(recognize_line("123 LOCAL hardware cpu=[Example] gpu=[Example]").is_none());
        assert!(recognize_line("123 LOCAL launch game via app").is_none());
    }

    #[test]
    fn gaming_mode_diagnostics_include_only_recognized_transitions() {
        for (message, event) in [
            ("mode apply gaming", "apply-gaming"), ("mode apply desktop", "apply-desktop"),
            ("mode startup preference", "startup-preference"), ("mode startup override", "startup-override"),
            ("mode startup recovery flag", "startup-recovery-flag"), ("mode startup shift", "startup-shift"), ("mode Steam input", "steam-input"),
        ] {
            assert!(matches!(recognize_stage("INFO", message), Some(Stage::GamingMode { event: value }) if value == event));
        }
        assert!(matches!(recognize_stage("WARN", "mode fullscreen failed"), Some(Stage::GamingMode { event: "fullscreen-failed" })));
        assert!(recognize_stage("INFO", "mode Steam input private window title").is_none());
    }

    #[test]
    fn parallel_launch_outcomes_keep_only_public_catalog_numbers() {
        let lines = [
            "1 INFO  launch window ready steam:356190 pid=123 identified=true fullscreen=true faded=false",
            "2 WARN  launch gog:456: no process seen within 8s",
            "3 WARN  launch steam:356190: foreground game window not confirmed within 66s",
            "4 WARN  launch epic:private: no process seen within 9s",
            "5 INFO  launch window ready custom:private pid=999 fullscreen=false faded=true",
        ];
        let rows = serde_json::to_value(lines.into_iter().filter_map(recognize_line).collect::<Vec<_>>()).unwrap();
        assert_eq!(rows.as_array().unwrap().len(), lines.len());
        for (i, (store, number)) in [("steam", 356190), ("gog", 456), ("steam", 356190)].into_iter().enumerate() {
            assert_eq!(rows[i]["store"], store);
            assert_eq!(rows[i]["catalogId"], number);
        }
        assert_eq!(rows[3]["store"], "epic");
        assert!(rows[3]["catalogId"].is_null() && rows[4]["catalogId"].is_null() && rows[4]["store"].is_null());
        assert!(!rows.to_string().contains("private"));
    }

    #[test]
    fn steam_reader_reports_recovery_without_user_or_webview_details() {
        for surface in ["login", "store", "community"] {
            for event in ["closing", "busy", "retry", "recovered", "failed", "timeout",
                "expired", "closed", "invalid-reply", "cleanup"] {
                let message = format!("Steam reader {surface}: {event}");
                let row = recognize_stage("INFO", &message).unwrap();
                assert_eq!(serde_json::to_value(row).unwrap(), serde_json::json!({
                    "stage": "steam-reader", "surface": surface, "event": event
                }));
                assert!(recognize_stage("INFO", &format!("{message} (private)")).is_none());
            }
        }
        assert!(recognize_stage("INFO", "Steam reader 12345: failed").is_none());
        assert!(recognize_stage("INFO", "Steam reader store: https://example.test/").is_none());
    }

    #[test]
    fn diagnostic_events_only_export_allowlisted_fields() {
        let input = [
            "10 INFO  --- Aster 3.3.8 started ---",
            "11 INFO  launch secretGameId via Exe { path: C:\\Users\\SecretName, args: token=secret }",
            "12 INFO  launch window ready secretGameId pid=99 fullscreen=true faded=false",
            "13 WARN  launch secretGameId: foreground game window not confirmed within 7s",
            "14 WARN  launch secretGameId: no process seen within 8s",
            "15 WARN  [ui] Cinema playback decode (direct; 0)",
            "16 WARN  [ui] Cinema torrent start transfer",
            "17 INFO  [ui] Cinema first frame (file; 4)",
            "18 WARN  [ui] Cinema playback decode (https://secret.lan?token=secret; 0)",
            "19 WARN  [ui] Cinema playback decode (direct; 5)",
            "20 WARN  [ui] Cinema torrent start secret",
            "21 INFO  account SecretName session /Users/SecretName",
        ];
        let events: Vec<_> = input.iter().filter_map(|line| recognize_line(line)).collect();
        let json = serde_json::to_string(&events).unwrap();
        assert_eq!(events.len(), 8);
        assert!(json.contains(r#""stage":"game-window-ready","fullscreen":true,"faded":false"#));
        assert!(json.contains(r#""stage":"cinema-playback-failed","reason":"decode","source":"direct","readyState":0"#));
        assert!(json.contains(r#""stage":"cinema-first-frame","source":"file","readyState":4"#));
        for value in ["secret", "Secret", "session", "pid", "path", "http", "token"] {
            assert!(!json.contains(value));
        }
    }

    #[test]
    fn diagnostic_report_preserves_prior_exports_and_backups() {
        let directory = std::env::temp_dir().join(format!("aster-diagnostics-test-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let first = directory.join("Aster-diagnostics-1.json");
        let backup = directory.join("Aster-backup.asterbackup");
        fs::write(&first, "prior").unwrap();
        fs::write(&backup, "backup").unwrap();
        let name = save_report(&directory, 1, b"{\"schemaVersion\":1}\n").unwrap();
        assert_eq!(name, "Aster-diagnostics-1-1.json");
        assert_eq!(fs::read_to_string(&first).unwrap(), "prior");
        assert_eq!(fs::read_to_string(&backup).unwrap(), "backup");
        let new = directory.join(name);
        assert_eq!(fs::read_to_string(&new).unwrap(), "{\"schemaVersion\":1}\n");
        for file in [first, backup, new] {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(directory).unwrap();
    }
}
