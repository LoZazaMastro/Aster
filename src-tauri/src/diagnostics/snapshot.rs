//! Technical snapshots only. Never copy window titles, command lines or raw errors.
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

static WINDOWS: Mutex<VecDeque<Value>> = Mutex::new(VecDeque::new());

pub(crate) fn record_window_event(stage: &'static str) {
    super::launch_timeline::window(stage, std::time::Instant::now());
    sample_window(stage);
}

pub(crate) fn record_panel_close(trace: Option<super::launch_timeline::Clock>) {
    if let Some(clock) = trace {
        clock.record(super::launch_timeline::Kind::PanelClose, std::time::Instant::now());
    }
    sample_window("overlay-close");
}

fn sample_window(stage: &'static str) {
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default().as_millis() as u64;
    super::journal::record(time, "window", stage, None);
    let entry = json!({"unixMs": time, "stage": stage, "foreground": foreground()});
    let mut samples = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    if samples.len() >= 128 { samples.pop_front(); }
    samples.push_back(entry);
}

// Forward only the cause, never a provider message or a track identifier.
pub(crate) fn note_log_line(level: &str, line: &str) {
    // A launch, a controller change or a failure gets a sample of what was running.
    super::machine::note(level, line);
    if !matches!(level, "WARN" | "ERROR") { return; }
    let lower = line.to_ascii_lowercase();
    if spotify_source(&lower) {
        super::journal::spotify(failure_reason("spotify", &lower));
    }
}

fn spotify_source(line: &str) -> bool {
    let mut fields = line.split_ascii_whitespace().skip(2);
    match fields.next() {
        Some("spotify") => matches!(fields.next(), Some("connect" | "connect:")),
        Some("[ui]") => fields.next() == Some("spotify") && fields.next() == Some("connect:"),
        Some(target) => target.starts_with("librespot_") || target.starts_with("librespot:"),
        None => false,
    }
}

// A listener failing to open, a permission check and a timeout are
// different observations. Never infer a firewall rule from a timeout.
fn discovery_reason(line: &str) -> Option<&'static str> {
    let (_, record) = line.split_once(' ')?;
    let (level, message) = record.trim_start().split_once(' ')?;
    let message = message.trim();
    match (level, message) {
        ("warn", "spotify connect: discovery blocked by network permissions") => Some("discovery-firewall"),
        ("warn", "spotify connect: pairing did not complete before discovery timeout") => Some("discovery-timeout"),
        ("warn", "spotify connect: discovery stopped before pairing") => Some("discovery-stopped"),
        ("warn", "spotify connect: discovery could not start") => Some("discovery-start-failed"),
        ("error", text) if text.starts_with("librespot_discovery: libmdns error:") => Some("discovery-mdns"),
        ("warn", text) if text.starts_with("librespot_discovery::server: discovery server failed to start:") => Some("discovery-server"),
        _ => None,
    }
}

fn connection_reason(line: &str) -> Option<&'static str> {
    let mut fields = line.split_ascii_whitespace().skip(2);
    match (fields.next(), fields.next(), fields.next(), fields.next(), fields.next(), fields.next()) {
        (Some("spotify"), Some("connect"), Some("pair:" | "restore:"),
            Some("session" | "registration" | "receiver"), Some(error), None) => match error {
                "authentication" => Some("authentication"),
                "connection-timeout" => Some("connection-timeout"),
                "disconnected" => Some("session-lost"),
                _ => None,
            },
        _ => None,
    }
}

pub(super) fn windows() -> VecDeque<Value> {
    WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(windows)]
pub(super) fn foreground() -> Value {
    use windows_sys::Win32::{
        Foundation::RECT,
        Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS},
        Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
        UI::{HiDpi::{GetDpiForWindow, GetWindowDpiAwarenessContext, GetAwarenessFromDpiAwarenessContext, DPI_AWARENESS_PER_MONITOR_AWARE}, WindowsAndMessaging::*,
            Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN}},
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() { return json!({"owner":"none"}); }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let mut rect = RECT::default();
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let screen = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut state = 0;
        let d3d_hint = (SHQueryUserNotificationState(&mut state) >= 0)
            .then_some(state == QUNS_RUNNING_D3D_FULL_SCREEN);
        let process = crate::launcher::exe_of(pid).as_deref()
            .and_then(|path| std::path::Path::new(path).file_name()?.to_str())
            .and_then(super::crashes::known_process);
        let mut info = json!({
            "process": process,
            "topmost": GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0,
            "enabled": windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(hwnd) != 0,
            "owner": if pid == std::process::id() { "aster" } else { "external" },
            "dpi": GetDpiForWindow(hwnd), "minimized": IsIconic(hwnd) != 0,
            "d3dFullscreenHint": d3d_hint,
        });
        // Compare visible bounds with the same tolerance as the launch screen.
        let bounds = DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut rect as *mut RECT).cast(), size_of::<RECT>() as u32) >= 0 || GetWindowRect(hwnd, &mut rect) != 0;
        if bounds && GetMonitorInfoW(screen, &mut monitor) != 0 {
            let m = monitor.rcMonitor;
            let framed = GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION;
            // Legacy games can report 96 DPI even on a scaled TV. Only a
            // per-monitor-aware window reports the current display's DPI.
            let awareness = GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd));
            let dpi = GetDpiForWindow(hwnd);
            let monitor_dpi = (awareness == DPI_AWARENESS_PER_MONITOR_AWARE && dpi != 0).then_some(dpi);
            info["size"] = json!([rect.right - rect.left, rect.bottom - rect.top]);
            info["offset"] = json!([rect.left - m.left, rect.top - m.top]);
            info["monitorSize"] = json!([m.right - m.left, m.bottom - m.top]);
            // Position on the virtual desktop and primary flag tell two equal screens apart. No names.
            info["monitorOrigin"] = json!([m.left, m.top]);
            info["monitorPrimary"] = json!(monitor.dwFlags & 1 != 0 /* MONITORINFOF_PRIMARY */);
            info["monitorDpi"] = json!(monitor_dpi);
            // Window geometry cannot establish exclusive presentation.
            info["geometry"] = json!(geometry(&rect, &m, dpi, framed));
        }
        info
    }
}
#[cfg(not(windows))]
pub(super) fn foreground() -> Value { Value::Null }

/// The launch screen's test (launch_curtain::covers_output), with its tolerance.
#[cfg(windows)]
fn geometry(rect: &windows_sys::Win32::Foundation::RECT, monitor: &windows_sys::Win32::Foundation::RECT,
    dpi: u32, framed: bool) -> &'static str {
    match (crate::launch_curtain::covers_output(rect, monitor, dpi), framed) {
        (true, false) => "borderless-fullscreen",
        (true, true) => "framed-fullscreen",
        _ => "windowed",
    }
}

#[cfg(windows)]
pub(super) fn windows_version() -> Value {
    use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};
    let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        else { return Value::Null; };
    let field = |name: &str| key.get_value::<String, _>(name).ok().filter(|s|
        s.len() <= 48 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    let build = field("CurrentBuildNumber").and_then(|b| b.parse::<u32>().ok());
    let revision = key.get_value::<u32, _>("UBR").ok();
    json!({"edition":field("EditionID"), "release":field("DisplayVersion"), "build":build, "revision":revision})
}
#[cfg(not(windows))]
pub(super) fn windows_version() -> Value { Value::Null }

pub(super) fn system() -> Value {
    use sysinfo::{System, ProcessesToUpdate, ProcessRefreshKind};
    let mut sys = System::new();
    sys.refresh_memory();
    sys.refresh_cpu_all();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_memory());
    let mut running = BTreeMap::<String, (u32, u64, u64)>::new();
    for process in sys.processes().values() {
        let name = process.name().to_string_lossy().to_ascii_lowercase();
        if super::crashes::known_process(&name).is_none() && !matches!(name.as_str(), "aster.exe" | "msedgewebview2.exe" | "steam.exe" | "steamwebhelper.exe" |
            "epicgameslauncher.exe" | "galaxyclient.exe" | "eadesktop.exe" | "ubisoftconnect.exe" |
            "gameoverlayui.exe" | "gamebar.exe" | "rtss.exe" | "explorer.exe" | "dwm.exe" | "discord.exe" |
            "nvidia overlay.exe" | "radeonsoftware.exe" | "sunshine.exe" | "moonlight.exe") { continue; }
        let row = running.entry(name).or_default();
        row.0 += 1;
        row.1 += process.memory();
        row.2 = row.2.max(process.start_time());
    }
    let processes: Vec<_> = running.into_iter().map(|(name,(count,bytes,last))|
        json!({"image":name,"count":count,"workingSetMiB":bytes >> 20,"latestStartUnixSeconds":last})).collect();
    #[cfg(windows)]
    let gpu: Vec<_> = crate::windows_update::present_gpu_models().iter().take(64)
        .map(|name| crate::log::hardware_model(name)).collect();
    #[cfg(not(windows))]
    let gpu: Vec<String> = Vec::new();
    json!({"logicalCpus":sys.cpus().len(),"cpu":crate::log::hardware_model(sys.cpus().first().map(|c|c.brand()).unwrap_or_default()),
        "gpu":gpu,"totalMemoryMiB":sys.total_memory() >> 20,
        "availableMemoryMiB":sys.available_memory() >> 20,"relatedProcesses":processes})
}

fn failure_component(level: &str, lower: &str) -> &'static str {
    if level == "WARN" && lower.split_once("warn").is_some_and(|(_, message)| {
        let message = message.trim_start();
        message == "dashboard released with display switch still pending"
            || message.starts_with("control center restore exhausted: foreground=")
    }) {
        return "overlay";
    }
    if level == "WARN" && lower.split_once("warn").is_some_and(|(_, message)| matches!(message.trim_start(),
        "steam families: membership unavailable, keeping the last shared catalog"
        | "steam families: shared catalog unavailable, checking cached membership"
    )) {
        return "families";
    }
    // The target comes before the message. An unrelated error may mention the library by name.
    if lower.split_ascii_whitespace().nth(2).is_some_and(|target|
        target.starts_with("librespot_") || target.starts_with("librespot:")) {
        return "spotify";
    }
    ["spotify","webview","steam","amazon","epic","gog","xbox","launch","controller",
        "guide","overlay","download","emulat","stremio","cinema","youtube","yt-dlp","audio","render"]
        .into_iter().find(|word| lower.contains(word)).unwrap_or("other")
}

// Use the typed event parser for incomplete operations. A reason at the
// end of a malformed line does not establish a Steam refusal.
fn steam_warning(lower: &str) -> Option<&'static str> {
    let message = lower.split_once(" warn ")?.1.trim_start().strip_prefix("steam ")?;
    if message.starts_with("cancel incomplete ") || message.starts_with("uninstall incomplete ") {
        return Some(match super::operations::recognize("WARN", &format!("Steam {message}")) {
            Some(super::Stage::SteamCancelIssue { reason, .. }) => reason,
            Some(super::Stage::SteamUninstall { outcome, .. }) => outcome,
            _ => "unspecified",
        });
    }
    let rest = message.strip_prefix("transfer steam:")?;
    let Some((id, detail)) = rest.split_once(": ") else { return Some("unspecified") };
    if id.starts_with('0') || !id.bytes().all(|n| n.is_ascii_digit()) || id.parse::<u32>().is_err() {
        return Some("unspecified");
    }
    let reason = match detail.strip_prefix("cause=") {
        Some(code) => crate::steam_install::transfer_failure_code(code),
        None => crate::steam_install::transfer_failure(detail),
    };
    Some(reason.unwrap_or("unspecified"))
}

// Produce only fixed categories. Provider text can include account names,
// game paths and signed URLs even when the error itself is harmless.
fn failure_reason(component: &str, lower: &str) -> &'static str {
    if component == "overlay" {
        if lower.ends_with("dashboard released with display switch still pending") { return "display-pending"; }
        if lower.contains("control center restore exhausted: foreground=") { return "return-unconfirmed"; }
    }
    if matches!(component, "youtube" | "yt-dlp") {
        if lower.contains("sign in to confirm") && lower.contains("not a bot") { return "verification-required"; }
        if lower.contains("video unavailable") { return "video-unavailable"; }
    }
    if component == "steam" {
        if let Some(reason) = steam_warning(lower) { return reason; }
        for (marker, reason) in [
            ("foreground game window not confirmed within ", "window-timeout"),
            ("steam still has focus after ", "focus-not-restored"),
            ("could not restore aster window order", "window-order"),
            ("cleanup not confirmed", "residue-unverified"),
            ("steam hasn't confirmed the installation", "install-unconfirmed"),
            ("steam hasn't confirmed the update", "update-unconfirmed"),
            ("steam no longer reports this transfer", "transfer-lost"),
            ("steam didn't open", "client-unavailable"),
            ("no steam library available", "no-library"),
            ("steam is signed in to a different account", "account-changed"),
            ("steam requires your confirmation", "confirmation-required"),
            ("steam is busy", "already active"),
        ] {
            if lower.contains(marker) { return reason; }
        }
    }
    if component == "spotify" {
        if let Some(reason) = discovery_reason(lower) { return reason; }
        if let Some(reason) = connection_reason(lower) { return reason; }
        if let Some((_, category)) = lower.split_once("spotify connect: playback observation ") {
            return ["no-packets", "output-stalled", "limited-progress", "volume-zero", "gain-held", "silent-samples"]
                .into_iter().find(|known| *known == category.trim()).unwrap_or("unspecified");
        }
        for (marker, reason) in [
            ("unable to load key for about a minute and a half", "audio-key-exhausted"),
            // As the log spells it (crash_watch.rs spelled_for_the_log).
            ("unable to load key, for about a minute and a half", "audio-key-exhausted"),
            ("unable to load key", "audio-key-retry"),
            ("unable to load encrypted file", "file-unavailable"),
            ("unable to read audio file", "file-unavailable"),
            ("audio stalled again after reopening", "output-stopped"),
            ("audio stalled, reopening", "output-stalled"),
            ("windows audio", "output-unavailable"),
            ("selection playback-timeout", "selection-timeout"),
            ("play reply timeout", "reply-timeout"),
            ("selection selection-timeout", "dispatch-timeout"),
            ("selection selection-rejected", "selection-rejected"),
            ("control reply timeout", "control-timeout"),
            ("queue reply timeout", "queue-timeout"),
            ("track unavailable after", "track-unavailable"),
            ("retiring stale receiver", "receiver-expired"),
            ("premium-required", "premium-required"),
        ] {
            if lower.contains(marker) { return reason; }
        }
    }
    ["panic","crash","timeout","timed out","access denied","permission","failed to create",
        "not found","unavailable","network","retry","cancel","already active","decode","unsupported"]
        .into_iter().find(|word| lower.contains(word)).unwrap_or("unspecified")
}

#[cfg(test)]
mod tests {
    use super::{failure_component, failure_reason};

    #[test]
    fn panel_return_failure_is_not_a_display_timeout_or_a_game_crash() {
        for (detail, reason) in [
            ("dashboard released with display switch still pending", "display-pending"),
            ("control center restore exhausted: foreground=true release_ms=0 total_ms=3200 attempts=32", "return-unconfirmed"),
        ] {
            let line = format!("1 warn  {detail}");
            assert_eq!(failure_component("WARN", &line), "overlay");
            assert_eq!(failure_reason("overlay", &line), reason);
            assert_ne!(failure_component("WARN", &format!("1 warn  [ui] {detail}")), "overlay");
        }
    }

    #[test]
    fn spotify_silence_and_librespot_lines_keep_only_fixed_causes() {
        for (line, reason) in [
            ("1 warn  spotify connect: playback observation volume-zero", "volume-zero"),
            ("2 warn  spotify connect: playback observation private words", "unspecified"),
            ("3 warn  librespot_playback::player: unable to load key (try after a 250 ms pause): service unavailable", "audio-key-retry"),
            ("4 error librespot_playback::player: unable to load key for about a minute and a half; the track is skipped", "audio-key-exhausted"),
            ("5 warn  spotify connect: audio stalled, reopening the default output", "output-stalled"),
            ("6 warn  spotify connect: failed to open the windows audio stream", "output-unavailable"),
            ("7 warn  spotify connect: selection playback-timeout after 20000 ms", "selection-timeout"),
            ("8 warn  [ui] spotify connect: play reply timeout after 28000 ms", "reply-timeout"),
            ("9 warn  spotify connect: playback observation gain-held private", "unspecified"),
            ("10 warn  [ui] spotify connect: control reply timeout", "control-timeout"),
            ("11 warn  [ui] spotify connect: queue reply timeout", "queue-timeout"),
            ("12 warn  spotify connect: selection selection-timeout after 8000 ms", "dispatch-timeout"),
            ("13 warn  spotify connect: selection selection-rejected after 10 ms", "selection-rejected"),
        ] {
            let component = failure_component("WARN", line);
            assert_eq!(component, "spotify");
            assert_eq!(failure_reason(component, line), reason);
        }
        assert_eq!(failure_component("WARN", "10 warn  steam: name contains librespot_playback"), "steam");
    }

    #[test]
    fn steam_refusals_keep_a_fixed_cause_without_account_details() {
        for (entry, expected) in [
            ("transfer steam:42: cause=disk-full", "disk-full"),
            ("transfer steam:42: not enough disk space", "disk-full"),
            ("transfer steam:42: cause=account-changed", "account-changed"),
            ("transfer steam:42: cause=error", "unspecified"),
            ("transfer steam:42: cause=disk-full extra", "unspecified"),
            ("transfer steam:76561198000000000: cause=busy", "unspecified"),
            ("transfer steam:42: other steam is busy", "unspecified"),
            ("cancel incomplete steam:42: pause unconfirmed", "unconfirmed"),
            ("cancel incomplete steam:42: invalid busy", "unspecified"),
            ("uninstall incomplete steam:42: not-started", "not-started"),
            ("uninstall incomplete steam:42: extra not-started", "unspecified"),
        ] {
            let line = format!("42 warn  steam {entry}");
            assert_eq!(failure_reason("steam", &line), expected);
        }
    }

    #[test]
    fn provider_failure_reasons_keep_the_cause_and_discard_details() {
        for (line, reason) in [
            ("1 warn yt-dlp failed: [youtube] secret: sign in to confirm you’re not a bot. https://example.invalid", "verification-required"),
            ("2 warn steam cancel fresh 123: cleanup not confirmed, retained any unverified data", "residue-unverified"),
            ("3 warn steam operation 123: steam still has focus after 3 attempts", "focus-not-restored"),
            ("4 warn steam transfer steam:123: steam no longer reports this transfer", "transfer-lost"),
            ("5 warn steam transfer steam:123: no steam library available", "no-library"),
            ("6 warn steam transfer steam:123: private message", "unspecified"),
            ("7 warn [ui] youtube sign in to confirm a purchase", "unspecified"),
            ("8 warn launch steam:1222680: foreground game window not confirmed within 150s", "window-timeout"),
        ] {
            assert_eq!(failure_reason(failure_component("WARN", line), line), reason);
        }
    }

    #[cfg(windows)]
    #[test]
    fn diagnostics_geometry_matches_the_launch_screen() {
        use windows_sys::Win32::Foundation::RECT;
        let tv = RECT { left: -3840, top: 0, right: 0, bottom: 2160 };
        assert_eq!(super::geometry(&tv, &tv, 96, false), "borderless-fullscreen");
        assert_eq!(super::geometry(&RECT { bottom: 2159, ..tv }, &tv, 96, false), "borderless-fullscreen");
        assert_eq!(super::geometry(&RECT { bottom: 2162, ..tv }, &tv, 240, false), "borderless-fullscreen");
        assert_eq!(super::geometry(&RECT { bottom: 2162, ..tv }, &tv, 96, false), "windowed");
        assert_eq!(super::geometry(&RECT { bottom: 2100, ..tv }, &tv, 96, true), "windowed");
        assert_eq!(super::geometry(&RECT { right: 1920, ..tv }, &tv, 96, false), "windowed"); // spans two screens
    }

    #[test]
    fn family_failures_require_specific_native_warnings() {
        for message in [
            "steam families: membership unavailable, keeping the last shared catalog",
            "steam families: shared catalog unavailable, checking cached membership",
        ] {
            assert_eq!(failure_component("WARN", &format!("1 warn  {message}")), "families");
            assert_eq!(failure_component("WARN", &format!("1 warn  [ui] {message}")), "steam");
        }
        assert_eq!(failure_component("WARN", "1 warn  steam dialog about families"), "steam");
        assert_eq!(failure_component("WARN", "1 warn  families"), "other");
    }

    #[test]
    fn spotify_discovery_failures_require_the_correct_source_and_phase() {
        for (level, message, reason) in [
            ("WARN", "Spotify Connect: discovery blocked by network permissions", "discovery-firewall"),
            ("WARN", "Spotify Connect: pairing did not complete before discovery timeout", "discovery-timeout"),
            ("WARN", "Spotify Connect: discovery stopped before pairing", "discovery-stopped"),
            ("WARN", "Spotify Connect: discovery could not start", "discovery-start-failed"),
            ("ERROR", "librespot_discovery: libmdns error: private words", "discovery-mdns"),
            ("WARN", "librespot_discovery::server: Discovery server failed to start: private words", "discovery-server"),
        ] {
            let line = format!("1 {level:<5} {message}\n");
            let lower = line.to_ascii_lowercase();
            assert!(super::spotify_source(&lower));
            assert_eq!(failure_component(level, &lower), "spotify");
            assert_eq!(failure_reason("spotify", &lower), reason);
            let result = super::count_failures("", &line, Some(0));
            assert_eq!(result[0]["reason"], reason);
            assert!(!result[0].to_string().contains("private"));
        }
        for line in [
            "1 warn  [ui] spotify connect: discovery blocked by network permissions",
            "1 warn  spotify connect: discovery blocked by network permissions unrelated",
            "1 warn  librespot_discovery::server: dual-stack discovery unavailable, using ipv4",
            "1 error librespot_playback: libmdns error: network",
            "1 warn  librespot_discovery: libmdns error: wrong level",
            "1 info  spotify connect: discovery stopped before pairing",
            "1 warn  spotify connect: discovery timeout",
        ] {
            assert!(!failure_reason("spotify", line).starts_with("discovery-"));
        }
    }

    #[test]
    fn spotify_session_losses_keep_a_fixed_cause() {
        for (line, reason) in [
            ("1 WARN  Spotify Connect restore: receiver disconnected", "session-lost"),
            ("2 WARN  Spotify Connect pair: session authentication", "authentication"),
            ("3 WARN  Spotify Connect restore: registration connection-timeout", "connection-timeout"),
            ("4 WARN  Spotify Connect restore: session premium-required", "premium-required"),
            ("5 WARN  Spotify Connect: retiring stale receiver (disconnected)", "receiver-expired"),
        ] {
            let lower = line.to_ascii_lowercase();
            let component = failure_component("WARN", &lower);
            assert_eq!(component, "spotify");
            assert_eq!(failure_reason(component, &lower), reason, "{line}");
        }
    }

    #[test]
    fn unrelated_messages_do_not_identify_a_lost_session() {
        for line in [
            "1 warn game spotify connect: output disconnected",
            "2 warn [ui] spotify connect restore: receiver disconnected",
            "3 warn spotify connect: controller disconnected",
            "4 warn spotify connect restore: receiver authentication text",
        ] {
            assert_eq!(super::connection_reason(line), None);
        }
        assert!(!super::spotify_source("5 warn controller disconnected with spotify running"));
        assert!(super::spotify_source("6 warn [ui] spotify connect: play reply timeout"));
        assert!(super::spotify_source("7 warn librespot_playback::player: unable to load key"));
    }

    #[test]
    fn failures_before_the_last_start_are_kept_apart() {
        let earlier = "10 WARN  Spotify Connect: audio stalled, reopening the default output";
        let latest = "20 WARN  librespot_playback::player: Unable to load key (try after a 0 ms pause): x\n\
            30 INFO  --- Aster 1.0.0 started ---\n\
            40 WARN  Spotify Connect: audio stalled, reopening the default output\n\
            50 INFO  [ui] --- Aster 9 started ---";
        let rows = super::count_failures(earlier, latest, Some(1));
        let count = |current: bool, reason: &str| rows.iter()
            .find(|row| row["currentRun"] == current && row["reason"] == reason)
            .and_then(|row| row["count"].as_u64());
        assert_eq!(count(false, "output-stalled"), Some(1));
        assert_eq!(count(true, "output-stalled"), Some(1));
        assert_eq!(count(false, "audio-key-retry"), Some(1));
        assert_eq!(count(true, "audio-key-retry"), None);
        assert!(super::count_failures("", earlier, None)[0]["currentRun"].is_null());
        assert_eq!(super::count_failures("", earlier, Some(0))[0]["currentRun"], true);
    }
}

// The rotated file always predates the current run. If the file was replaced
// or the offset was unavailable, leave the current log's origin unspecified.
fn count_failures(earlier: &str, latest: &str, begin: Option<usize>) -> Vec<Value> {
    let lines = earlier.lines().map(|line| (Some(false), line))
        .chain(latest.lines().enumerate().map(|(index, line)| (begin.map(|i| index >= i), line)));
    let mut counts = BTreeMap::new();
    for (current, line) in lines {
        let mut fields = line.split_whitespace();
        let Some(time) = fields.next().and_then(|s| s.parse::<u64>().ok()) else { continue; };
        let Some(level @ ("WARN" | "ERROR" | "CRASH" | "PANIC")) = fields.next() else { continue; };
        let lower = line.to_ascii_lowercase();
        let group = failure_component(level, &lower);
        let reason = failure_reason(group, &lower);
        let row = counts.entry((current,level.to_owned(),group,reason)).or_insert((0u32,time));
        row.0 += 1;
        row.1 = time;
    }
    let mut rows: Vec<_> = counts.into_iter().collect();
    rows.sort_unstable_by_key(|((current,..),(_,time))| std::cmp::Reverse((*time,*current)));
    rows.into_iter().take(80).map(|((current,level,group,reason),(count,last))|
        json!({"level":level,"component":group,"reason":reason,"count":count,"lastUnixSeconds":last,"currentRun":current})).collect()
}

pub(super) fn failures(logs: &std::path::Path) -> Vec<Value> {
    let earlier = super::tail(&logs.join("aster.old.log")).unwrap_or_default();
    let path = logs.join("aster.log");
    let (latest, begin) = super::tail_with_run(&path, crate::log::run_start(&path)).unwrap_or_default();
    count_failures(&earlier, &latest, begin)
}
