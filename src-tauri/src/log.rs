//! A plain append-only log in the app data folder, readable over SSH while debugging.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static FILE: OnceLock<PathBuf> = OnceLock::new();
static RUN_START: OnceLock<u64> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());
const MAX_BYTES: u64 = 2 * 1024 * 1024;

/// `version` is the app's (package.json), not the crate's.
pub fn init(dir: &std::path::Path, version: &str) {
    let path = dir.join("aster.log");
    // Keep one previous log around instead of growing forever.
    if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = fs::rename(&path, dir.join("aster.old.log"));
    }
    // The byte offset is unambiguous even if the previous run ended in the
    // same second or the first message has fallen outside the diagnostic tail.
    let offset = match fs::metadata(&path) {
        Ok(info) => Some(info.len()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(0),
        Err(_) => None,
    };
    if let Some(offset) = offset { let _ = RUN_START.set(offset); }
    let _ = FILE.set(path);
    info(&format!("--- Aster {version} started ---"));
}

/// CPU/GPU names come from system providers. Exclude paths, network addresses,
/// credential-like fields, device IDs and free-form multiline descriptions.
pub(crate) fn hardware_model(raw: &str) -> String {
    let cleaned: String = raw.chars().take(128).map(|c| if log_space(c) { ' ' } else { c }).collect();
    let name = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let normalized = name.to_ascii_lowercase().replace(" w/", " with ");
    // A hardware name should never contain environment references or escaped paths.
    let suspicious = normalized.is_empty() || normalized.contains(['\\', '/', ':', '=', '<', '>', '{', '}', '%'])
        || normalized.contains('@') && !normalized.split_once(" @ ").is_some_and(|(cpu, clock)|
            !cpu.contains('@') && clock.strip_suffix("ghz").is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')))
        || ["token", "authorization", "cookie", "secret", "passwd", "password", "session", "bearer",
            "api key", "api_key", "apikey", "userprofile", "username", "email", "command line", "account id",
            "steamid", "ven_", "dev_"].iter().any(|k| normalized.contains(*k))
        || normalized.split(|c: char| !c.is_ascii_hexdigit()).any(|part| part.len() >= 24)
        || normalized.split(|c: char| !c.is_ascii_digit() && c != '.').any(|part|
            part.len() >= 16 || (part.split('.').count() == 4 && part.split('.').all(|n| !n.is_empty() && n.len() <= 3)));
    if suspicious { "unknown".into() } else { name }
}

#[cfg(any(windows, test))]
fn hardware_line(cpu: Option<&str>, gpus: &[String]) -> String {
    let names = gpus.iter().take(8).map(|name| hardware_model(name)).collect::<Vec<_>>().join(" | ");
    format!("hardware cpu=[{}] gpu=[{}]", hardware_model(cpu.unwrap_or_default()), if names.is_empty() { "unknown" } else { &names })
}

#[cfg(windows)]
fn local_hardware() -> String {
    use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};
    let cpu: Option<String> = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
        .and_then(|key| key.get_value("ProcessorNameString")).ok();
    hardware_line(cpu.as_deref(), &crate::windows_update::present_gpu_models())
}

#[cfg(windows)]
pub(crate) fn record_hardware() {
    let _ = std::thread::Builder::new().name("Aster local hardware".into()).spawn(|| {
        write("LOCAL", &local_hardware());
    });
}

#[cfg(test)]
mod hardware_tests {
    use super::*;
    #[test]
    fn one_safe_line_even_with_missing_or_malformed_models() {
        assert_eq!(hardware_line(None, &[]), "hardware cpu=[unknown] gpu=[unknown]");
        let line = hardware_line(Some(" Ryzen  7\r\n123 INFO  launch "), &["Intel Arc".into(), "NVIDIA GeForce".into(), r"PCI\VEN_123".into()]);
        assert_eq!(line, "hardware cpu=[Ryzen 7 123 INFO launch] gpu=[Intel Arc | NVIDIA GeForce | unknown]");
        assert_eq!(line.lines().count(), 1);
        assert!(hardware_line(Some(&"A".repeat(512)), &vec!["B".repeat(512); 20]).len() < 1200);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "reads the local Windows hardware inventory"]
    fn check_local_hardware() {
        let line = local_hardware();
        assert_eq!(line.lines().count(), 1);
        assert!(!line.contains("VEN_"));
        println!("{line}");
    }

    #[test]
    fn hardware_labels_do_not_expose_paths_contacts_or_identifiers() {
        for label in ["C%3A%5CUsers%5CExample", "%255C%255Cserver%255Cshare", "%u005CProfile",
            "file%3A%2F%2F%2Fdoc", "%APPDATA%", "user%40example.invalid"] {
            assert_eq!(hardware_model(label), "unknown");
        }
        for label in ["192.0.2.1", "alex@example.invalid", "provider token", "76561190000000001",
            "PCI\\VEN_1234", "https://example.invalid", "C:\\Users\\Private", "aabbccdd0011aabbccdd0011"] {
            assert_eq!(hardware_model(label), "unknown");
        }
        for label in ["Intel Core @ 3.40GHz", "AMD Ryzen 7 w/ Radeon Graphics", "NVIDIA GeForce RTX 3090"] {
            assert_eq!(hardware_model(label), label);
        }
    }
}

pub(crate) fn run_start(path: &std::path::Path) -> Option<u64> {
    if FILE.get()?.as_path() != path { return None; }
    RUN_START.get().copied()
}

/// Whether `init` already ran (it runs early, before the data folder is settled).
pub fn ready() -> bool { FILE.get().is_some() }

// Prepare one bounded record before appending. The native exception handler
// deliberately bypasses LOCK, so do not write the fields separately.
const LINE_LIMIT: usize = 8 * 1024;

fn log_space(c: char) -> bool { c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') }

fn line(ts: impl std::fmt::Display, level: &str, msg: &str, epoch_ms: Option<u128>) -> String {
    let level = match level {
        "INFO" | "WARN" | "ERROR" | "LOCAL" | "PANIC" | "CRASH" => level,
        _ => "OTHER",
    };
    let mut text = String::with_capacity(msg.len().min(LINE_LIMIT) + 16);
    for c in msg.chars() {
        if text.len() + c.len_utf8() > LINE_LIMIT { text.push_str(" [truncated]"); break; }
        text.push(if log_space(c) { ' ' } else { c });
    }
    if text.starts_with("[ui] ") { text = emulation_line(&text); }
    match epoch_ms {
        Some(ms) => format!("{ts} {level:<5} {text} epoch_ms={ms}\n"),
        None => format!("{ts} {level:<5} {text}\n"),
    }
}

pub fn write(level: &str, msg: &str) {
    let Some(path) = FILE.get() else { return };
    let epoch = (msg == "Home held: dashboard requested").then(|| std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis());
    let _guard = LOCK.lock();
    let line = line(crate::model::now(), level, msg, epoch);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
    drop(_guard);
    crate::diagnostics::note_log_line(level, &line);
}

fn client_level(level: &str) -> Option<&'static str> {
    ["INFO", "WARN", "ERROR"].into_iter().find(|name| name.eq_ignore_ascii_case(level))
}

pub(crate) fn client_message(level: &str, message: &str) {
    if let Some(level) = client_level(level) {
        write(level, &format!("[ui] {message}"));
    }
}

pub fn info(msg: &str) {
    write("INFO", msg);
}

#[cfg(windows)]
pub(crate) fn native_crash(msg: &str) {
    let Some(path) = FILE.get() else { return };
    // The failed thread may already hold LOCK or may have stopped another logging thread.
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let line = line(crate::model::now(), "CRASH", &format!("pid={} {msg}", std::process::id()), None);
        let _ = file.write_all(line.as_bytes());
    }
}

/// Andrea, 11 Dec: what the pad does while the Control Center is open, kept across every start of Aster
/// in its own file (Logs\control-center-input.log) so tests on different games add up. It starts again
/// only past 10 MB, keeping the previous one as control-center-input.old.log.
/// Nothing of it goes to aster.log (Andrea: «creane uno a parte… se no diventa un casino»).
pub fn panel_input(msg: &str) {
    let Some(dir) = FILE.get().and_then(|path| path.parent()) else { return };
    let path = dir.join("control-center-input.log");
    let _guard = LOCK.lock();
    if fs::metadata(&path).is_ok_and(|m| m.len() > 10 * 1024 * 1024) {
        let _ = fs::rename(&path, dir.join("control-center-input.old.log"));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} {msg}", crate::model::now());
    }
}

pub fn warn(msg: &str) {
    write("WARN", msg);
}

/// Emulation diagnostics only publish known arguments and never include provider URLs.
pub(crate) fn emulation(level: &str, area: &str, id: &str, message: std::fmt::Arguments<'_>) {
    write(level, &format!("emulation/{area} game={} {}", emulation_line(id), emulation_line(&message.to_string())));
}

pub(crate) fn emulation_line(message: &str) -> String {
    let line = message.replace(log_space, " ");
    let lower = line.to_ascii_lowercase();
    let mut end = line.len();
    for marker in ["authorization", "bearer ", "bearer=", "http://", "https://", "passwd"] {
        if let Some(position) = lower.find(marker) { end = end.min(position); }
    }
    let boundary = |start: usize| start == 0 || !lower.as_bytes()[start - 1].is_ascii_alphanumeric();
    if let Some((start, _)) = lower.match_indices("data:").find(|(i, _)| boundary(*i)) {
        end = end.min(start);
    }
    for field in ["token", "key", "secret", "password", "cookie", "sig", "signature", "session"] {
        for (start, _) in lower.match_indices(field) {
            let rest = &lower[start + field.len()..];
            // Handle quoted fields and whitespace around separators. A plain
            // "key " can also be the last four characters of "Monkey ".
            let bare = matches!(field, "token" | "key" | "password") && boundary(start) && rest.starts_with(' ');
            if bare || rest.starts_with(['"', '\'', '\\']) || rest.trim_start().starts_with(['=', ':']) {
                end = end.min(start);
                break;
            }
        }
    }
    if end == line.len() { line } else { format!("{}[redacted]", &line[..end]) }
}

pub(crate) fn emulator_arguments(args: &[String], rom: &str) -> Vec<String> {
    args.iter().map(|arg| {
        if arg == rom {
            return rom.to_owned();
        }
        let name = arg.split('=').next().unwrap_or_default();
        match name {
            "--" | "--no-gui" | "--fullscreen" | "-full-screen" | "-fullscreen" | "-f" | "-batch"
            | "--batch" | "-b" | "-nogui" | "-nowindow" | "-noconfirm_quit" | "-noswitchres"
            | "-nowriteconfig" | "-dvd_path" | "-e" | "--exec" | "-g" | "-r" | "-L" | "--config"
            | "-config" | "-config_path" | "-video" | "-bgfx_backend" | "--appendconfig"
            | "--draw_resolution_scale_x" | "--draw_resolution_scale_y" | "--present_letterbox"
            | "--Preferences.ConfirmExitResetPower" => {
                match arg.split_once('=') {
                    Some((_, value)) if matches!(value, "true" | "false")
                        || (value.len() <= 4 && value.bytes().all(|byte| byte.is_ascii_digit())) => arg.clone(),
                    Some(_) => format!("{name}=[redacted]"),
                    None => arg.clone(),
                }
            }
            _ => "[redacted]".to_owned(),
        }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_per_write_even_with_newlines_or_huge_messages() {
        let forged = line(7, "INFO", "ok\n8 CRASH pid=1 forged\r\n9 INFO  --- Aster 0 started ---", None);
        assert_eq!(forged.lines().count(), 1);
        assert!(forged.starts_with("7 INFO  ok 8 CRASH") && forged.ends_with('\n'));
        assert_eq!(line(1, "PANIC", "panicked at src\\x.rs:1:2:\nboom", None).lines().count(), 1);
        let long = line(1, "WARN", &"é".repeat(10_000), None);
        assert!(long.len() < LINE_LIMIT + 64 && long.ends_with("[truncated]\n"));
        assert!(line(1, "CR\nASH", "x", None).starts_with("1 OTHER x"));
        assert_eq!(line(1, "INFO", "a\u{2028}b\u{2029}c", None), "1 INFO  a b c\n");
        assert!(!line(1, "WARN", "[ui] art failed: https://example.invalid/?access_token=hidden", None).contains("hidden"));
        assert_eq!(client_level("WARN"), Some("WARN"));
        assert_eq!(client_level("eRror"), Some("ERROR"));
        for level in ["CRASH", "info\n", "panic", "LOCAL"] { assert!(client_level(level).is_none()); }
        assert_eq!(line(5, "INFO", "Home held: dashboard requested", Some(9)), "5 INFO  Home held: dashboard requested epoch_ms=9\n");
    }

    #[test]
    fn configuration_audit_lists_field_names_and_keeps_values_private() {
        let before = "[Display]\nFullscreen=false\nScale=2\n[Credentials]\napi_key=old";
        let after = "[Display]\nFullscreen=true\nScale=2\n[Credentials]\napi_key=secret123";
        assert_eq!(changed_setting_names(before, after), ["[redacted]", "Display/Fullscreen"]);
    }

    #[test]
    fn emulation_logging_redacts_credentials_and_unknown_argument_values() {
        for input in ["Authorization: secret123", "Bearer secret123", "api_key = secret123",
            "access_token: secret123", "request failed https://example.com/image?key=secret123"] {
            let logged = emulation_line(input);
            assert!(!logged.contains("secret123"), "{logged}");
            assert!(logged.contains("[redacted]"));
        }
        for input in [r#"{"access_token":"secret123"}"#, r#"{"apiKey": "secret123"}"#,
            "password: secret123", "Cookie: sid=secret123", "image sig=secret123",
            "session = secret123", "{'cookie':'secret123'}", "authorization: secret123",
            "key = secret123", "access_token = secret123", "data:text/plain,secret123"] {
            assert!(!emulation_line(input).contains("secret123"), "{input}");
        }
        // A game title stays readable.
        assert_eq!(emulation_line("The Secret of Mana"), "The Secret of Mana");
        assert_eq!(emulation_line("Monkey Island and Donkey Kong"), "Monkey Island and Donkey Kong");
        assert_eq!(emulation_line("metadata: done"), "metadata: done");
        let rom = r"C:\ROMs\game.iso";
        let args = ["--fullscreen=true", "--token", "private-value", "Origin=secret", rom].map(str::to_owned);
        assert_eq!(emulator_arguments(&args, rom), ["--fullscreen=true", "[redacted]", "[redacted]", "[redacted]", rom]);
    }
}

thread_local! {
    static EMULATOR_CONFIG: std::cell::RefCell<Option<(String, &'static str)>> = const {
        std::cell::RefCell::new(None)
    };
}

pub(crate) struct EmulatorConfigScope(Option<(String, &'static str)>);

impl Drop for EmulatorConfigScope {
    fn drop(&mut self) {
        EMULATOR_CONFIG.with(|scope| scope.replace(self.0.take()));
    }
}

pub(crate) fn emulator_config_scope(id: &str, operation: &'static str) -> EmulatorConfigScope {
    EmulatorConfigScope(EMULATOR_CONFIG.with(|scope| scope.replace(Some((id.to_owned(), operation)))))
}

pub(crate) fn emulator_firmware(level: &str, message: std::fmt::Arguments<'_>) {
    EMULATOR_CONFIG.with(|scope| {
        if let Some((id, _)) = scope.borrow().as_ref() { emulation(level, "firmware", id, message); }
    });
}

pub(crate) fn emulator_config_change(path: &std::path::Path, before: Option<&str>, after: &str) {
    EMULATOR_CONFIG.with(|scope| {
        let scope = scope.borrow();
        let Some((id, operation)) = scope.as_ref() else { return };
        let changed = changed_setting_names(before.unwrap_or_default(), after);
        emulation("INFO", "config", id, format_args!(
            "{operation} path={path:?} changed={changed:?}"));
    });
}

fn changed_setting_names(before: &str, after: &str) -> Vec<String> {
    fn entries(text: &str) -> std::collections::BTreeMap<(String, String), &str> {
        let mut section = "";
        let mut entries = std::collections::BTreeMap::new();
        for line in text.lines() {
            let line = line.trim();
            if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
                section = name;
            } else if let Some((name, value)) = line.split_once('=') {
                let name = name.trim();
                if name.is_empty() || name.len() > 80 || section.len() > 80
                    || !name.bytes().chain(section.bytes()).all(|byte|
                        byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'.' | b'/' | b'\\' | b'_' | b'-')) {
                    continue;
                }
                entries.insert((section.to_owned(), name.to_owned()), value.trim());
            }
        }
        entries
    }

    let before = entries(before);
    let after = entries(after);
    let keys: std::collections::BTreeSet<_> = before.keys().chain(after.keys()).collect();
    keys.into_iter().filter(|key| before.get(*key) != after.get(*key)).take(32).map(|(section, name)| {
        if ["auth", "key", "secret", "token", "bearer", "password"].iter().any(|marker|
            name.to_ascii_lowercase().contains(marker) || section.to_ascii_lowercase().contains(marker)) {
            return "[redacted]".to_owned();
        }
        if section.is_empty() { name.clone() } else { format!("{section}/{name}") }
    }).collect()
}
