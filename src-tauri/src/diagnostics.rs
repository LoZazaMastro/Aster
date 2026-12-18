//! Diagnostic exports contain only explicitly recognized capabilities and events.

use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const TAIL_SIZE: u64 = 128 * 1024;
const EVENT_LIMIT: usize = 40;
const SAVE_ERROR: &str = "Could not save the diagnostic report";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DiagnosticsClient {
    viewport_width: u32,
    viewport_height: u32,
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
    LaunchRequested,
    GamingMode { event: &'static str },
    GameWindowReady { fullscreen: bool, faded: bool },
    GameWindowTimeout { seconds: u16 },
    GameProcessTimeout { seconds: u16 },
    CinemaFirstFrame { source: &'static str, ready_state: u8 },
    CinemaPlaybackFailed { reason: &'static str, source: &'static str, ready_state: u8 },
    CinemaTorrentFailed { reason: &'static str },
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
        "welcome-finished",
    ];

    let (clock, phases, timing) = if let Some(rest) = message.strip_prefix("startup native ") {
        ("native", NATIVE, rest)
    } else {
        ("web", WEB, message.strip_prefix("[ui] startup web ")?)
    };
    let mut fields = timing.split_whitespace();
    let phase = fields.next()?;
    let phase = phases.iter().copied().find(|name| *name == phase)?;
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

fn recognize_stage(level: &str, message: &str) -> Option<Stage> {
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
        let (_, flags) = message.rsplit_once(" fullscreen=")?;
        let (fullscreen, faded) = flags.split_once(" faded=")?;
        return Some(Stage::GameWindowReady { fullscreen: fullscreen.parse().ok()?, faded: faded.parse().ok()? });
    }
    if let Some(launch) = message.strip_prefix("launch ") {
        if level == "INFO" && launch.contains(" via ") {
            return Some(Stage::LaunchRequested);
        }
        if level == "WARN" {
            let elapsed = |marker| launch.rsplit_once(marker)?.1.strip_suffix('s')?.parse::<u16>().ok();
            if let Some(seconds) = elapsed(": foreground game window not confirmed within ") {
                return Some(Stage::GameWindowTimeout { seconds });
            }
            if let Some(seconds) = elapsed(": no process seen within ") {
                return Some(Stage::GameProcessTimeout { seconds });
            }
        }
    }
    if level == "INFO" {
        let details = message.strip_prefix("[ui] Cinema first frame (")?;
        let (source, ready_state) = playback_details(details)?;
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
        let (source, ready_state) = playback_details(details)?;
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

fn playback_details(details: &str) -> Option<(&'static str, u8)> {
    let (source, state) = details.strip_suffix(')')?.split_once("; ")?;
    let source = match source {
        "direct" => "direct",
        "file" => "file",
        "torrent" => "torrent",
        _ => return None,
    };
    let ready_state = state.parse().ok()?;
    (ready_state <= 4).then_some((source, ready_state))
}

fn tail(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(TAIL_SIZE);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(TAIL_SIZE).read_to_end(&mut bytes)?;
    let content = String::from_utf8_lossy(&bytes);
    let complete = if start == 0 { &*content } else {
        content.split_once('\n').map_or("", |(_, rest)| rest)
    };
    // A concurrent append may leave a trailing line incomplete.
    Ok(complete.rsplit_once('\n').map_or("", |(lines, _)| lines).to_owned())
}

fn read_recent_events(data_dir: &Path) -> Vec<DiagnosticEvent> {
    let mut events = Vec::new();
    for name in ["aster.log", "aster.old.log"] {
        if let Ok(contents) = tail(&data_dir.join(name)) {
            events.extend(contents.lines().rev().filter_map(recognize_line).take(EVENT_LIMIT - events.len()));
        }
        if events.len() == EVENT_LIMIT {
            break;
        }
    }
    events.reverse();
    events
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
        return Err(SAVE_ERROR);
    }
    client.controllers.truncate(8);
    let logs_dir = crate::paths::get().logs().to_owned();
    let version = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let directory = destination.canonicalize().map_err(|_| SAVE_ERROR)?;
        if !directory.is_dir() {
            return Err(SAVE_ERROR);
        }
        let generated_at = crate::model::now();
        let os_version = sysinfo::System::os_version().filter(|version| {
            !version.is_empty() && version.len() <= 32 && version.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.')
        });
        let report = serde_json::json!({
            "schemaVersion": 1,
            "generatedAtUnixSeconds": generated_at,
            "appVersion": version,
            "platform": { "os": std::env::consts::OS, "architecture": std::env::consts::ARCH, "osVersion": os_version },
            "display": display_capabilities(),
            "gamingMode": crate::gaming_mode::diagnostics(&app),
            "client": client,
            "recentEvents": read_recent_events(&logs_dir),
        });
        let mut json = serde_json::to_vec_pretty(&report).map_err(|_| SAVE_ERROR)?;
        json.push(b'\n');
        save_report(&directory, generated_at, &json).map_err(|_| SAVE_ERROR)
    }).await.map_err(|_| SAVE_ERROR)?
}

#[cfg(test)]
mod tests {
    use super::*;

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
