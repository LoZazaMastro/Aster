//! A plain append-only log in the app data folder, readable over SSH while debugging.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static FILE: OnceLock<PathBuf> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());
const MAX_BYTES: u64 = 2 * 1024 * 1024;

/// `version` is the app's (package.json), not the crate's.
pub fn init(dir: &std::path::Path, version: &str) {
    let path = dir.join("aster.log");
    // Keep one previous log around instead of growing forever.
    if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = fs::rename(&path, dir.join("aster.old.log"));
    }
    let _ = FILE.set(path);
    info(&format!("--- Aster {version} started ---"));
}

/// Local hardware context for launch diagnostics. No serials, bus paths or hardware IDs.
#[cfg(any(windows, test))]
fn hardware_line(cpu: Option<&str>, gpus: &[String]) -> String {
    fn model(raw: &str) -> String {
        let cleaned: String = raw.chars().take(128).map(|c| if c.is_control() { ' ' } else { c }).collect();
        let name = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() || name.contains(['\\', '/', '@']) { "unknown".into() } else { name }
    }
    let names = gpus.iter().take(8).map(|name| model(name)).collect::<Vec<_>>().join(" | ");
    format!("hardware cpu=[{}] gpu=[{}]", model(cpu.unwrap_or_default()), if names.is_empty() { "unknown" } else { &names })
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
}

/// Whether `init` already ran (it runs early, before the data folder is settled).
pub fn ready() -> bool { FILE.get().is_some() }

pub fn write(level: &str, msg: &str) {
    let Some(path) = FILE.get() else { return };
    let _guard = LOCK.lock();
    let ts = crate::model::now();
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        if msg == "Home held: dashboard requested" {
            let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
            let _ = writeln!(f, "{ts} {level:<5} {msg} epoch_ms={epoch}");
        } else {
            let _ = writeln!(f, "{ts} {level:<5} {msg}");
        }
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
        let line = format!("{} CRASH pid={} {msg}\n", crate::model::now(), std::process::id());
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
    let line = message.replace(char::is_control, " ");
    let lower = line.to_ascii_lowercase();
    let mut end = line.len();
    for marker in ["authorization", "bearer ", "bearer=", "token=", "token:", "token ", "token\\",
        "key=", "key:", "key ", "key\\", "secret=", "password=", "http://", "https://"] {
        if let Some(position) = lower.find(marker) {
            end = end.min(position);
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
