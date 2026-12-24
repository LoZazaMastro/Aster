//! The Microsoft Store's own command line, `store`, which Windows ships with the Store app
//! (an app execution alias in %LOCALAPPDATA%\Microsoft\WindowsApps). Aster uses it only when
//! Windows' installer API (install.rs) won't start an install or an update by itself: the Store
//! then takes the request as if the player had pressed Get or Update, still without its window.
//! Progress is followed the usual way, through the install queue Windows keeps.
//!
//! Nothing is downloaded or installed to have it: on a PC without it (Store disabled, or a Store
//! too old to have the command) Aster keeps doing what it did before.
//!
//! The output read here is the documented `--format jsonl`: one JSON object per line with
//! `schemaVersion`, `command`, `type` (`item`, `result`, `error`, `completed`...) and `data`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::Value;

/// How a run of the command ended, as far as its own lines tell.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Outcome {
    /// `Some(true)` once the command reported `completed` with `succeeded`.
    pub(crate) succeeded: Option<bool>,
    /// The operation status the Store gave (`AlreadyUpToDate`, ...), when it gave one.
    pub(crate) operation: Option<String>,
    /// The Store's own words for a failure, for the log only.
    pub(crate) error: Option<String>,
    /// The process has exited.
    pub(crate) ended: bool,
}

impl Outcome {
    pub(crate) fn failed(&self) -> bool {
        self.succeeded == Some(false) || (self.ended && self.succeeded.is_none())
    }

    pub(crate) fn up_to_date(&self) -> bool {
        self.operation.as_deref().is_some_and(|status| status.eq_ignore_ascii_case("AlreadyUpToDate"))
    }

    /// Reads one line of `--format jsonl`. Lines that aren't the documented shape are ignored.
    pub(crate) fn read(&mut self, line: &str) {
        let Ok(value) = serde_json::from_str::<Value>(line.trim()) else { return };
        if value.get("schemaVersion").and_then(Value::as_u64) != Some(1) { return; }
        let data = value.get("data").cloned().unwrap_or(Value::Null);
        let text = |key: &str| data.get(key).and_then(Value::as_str).map(|s| s.chars().take(300).collect::<String>());
        match value.get("type").and_then(Value::as_str) {
            Some("error") => {
                let code = text("code").unwrap_or_default();
                let message = text("message").unwrap_or_default();
                self.error = Some(if code.is_empty() { message } else { format!("{code}: {message}") });
            }
            Some("completed") => {
                self.succeeded = Some(text("status").is_some_and(|status| status.eq_ignore_ascii_case("succeeded")));
                if let Some(status) = text("operationStatus") { self.operation = Some(status); }
            }
            Some("result") | Some("item") => {
                if let Some(status) = text("operationStatus").or_else(|| text("status")) { self.operation = Some(status); }
            }
            _ => {}
        }
    }
}

/// A run in the background: its outcome so far, and a way to stop it.
pub(crate) struct Running {
    outcome: Arc<Mutex<Outcome>>,
    pid: u32,
}

impl Running {
    pub(crate) fn outcome(&self) -> Outcome {
        self.outcome.lock().unwrap().clone()
    }

    /// Stops the command if it is still going. Windows' own install item is left alone: the
    /// queue decides about that (install.rs cancels it there).
    pub(crate) fn stop(&self) {
        if self.outcome.lock().unwrap().ended { return; }
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
            let handle = OpenProcess(PROCESS_TERMINATE, 0, self.pid);
            if !handle.is_null() {
                TerminateProcess(handle, 1);
                CloseHandle(handle);
            }
        }
    }
}

fn executable() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let path = PathBuf::from(local).join(r"Microsoft\WindowsApps\store.exe");
    // An execution alias is a reparse point: its own metadata is what tells it is there.
    std::fs::symlink_metadata(&path).ok().map(|_| path)
}

/// Whether this PC has the command and it answers in the format read here. Asked once a run:
/// the alias comes and goes only with the Store app itself.
pub(crate) fn available() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let found = probe();
        crate::log::info(&format!("store command line: {}", if found { "available" } else { "not on this PC" }));
        found
    })
}

#[cfg(windows)]
fn command(exe: &PathBuf, args: &[&str]) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = std::process::Command::new(exe);
    command.args(args).arg("--format").arg("jsonl")
        .stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(windows)]
fn probe() -> bool {
    use std::io::Read;
    let Some(exe) = executable() else { return false };
    let Ok(mut child) = command(&exe, &["install", "--help"]).stdout(std::process::Stdio::piped()).spawn() else { return false };
    let Some(mut stdout) = child.stdout.take() else { let _ = child.kill(); return false };
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.by_ref().take(64 * 1024).read_to_string(&mut text);
        let _ = sender.send(text);
    });
    let text = receiver.recv_timeout(std::time::Duration::from_secs(20)).unwrap_or_default();
    let _ = child.kill();
    let _ = child.wait();
    describes_install(&text)
}

#[cfg(not(windows))]
fn probe() -> bool { false }

/// The help of `install`, in JSON Lines, names the command and takes a product.
fn describes_install(text: &str) -> bool {
    text.lines().filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok()).any(|value| {
        value.get("schemaVersion").and_then(Value::as_u64) == Some(1)
            && value.get("command").and_then(Value::as_str) == Some("install")
            && value.pointer("/data/positionals/0/name").and_then(Value::as_str) == Some("product")
    })
}

/// Store product ids are 12 letters and digits; a package family is `Name_publisherid`.
fn plain(argument: &str) -> bool {
    !argument.is_empty() && argument.len() <= 80
        && argument.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        && !argument.starts_with('-')
}

#[cfg(windows)]
fn start(args: &[&str]) -> Result<Running, String> {
    use std::io::{BufRead, BufReader};
    if !args.iter().skip(1).all(|argument| plain(argument) || matches!(*argument, "--apply" | "true")) {
        return Err("Not a Store product".into());
    }
    let exe = executable().ok_or("The Microsoft Store command line isn't on this PC")?;
    let mut child = command(&exe, args).stdout(std::process::Stdio::piped()).spawn().map_err(|error| error.to_string())?;
    let stdout = child.stdout.take().ok_or("no output")?;
    let outcome = Arc::new(Mutex::new(Outcome::default()));
    let pid = child.id();
    let shared = outcome.clone();
    let label = args.join(" ");
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            shared.lock().unwrap().read(&line);
        }
        let _ = child.wait();
        let mut outcome = shared.lock().unwrap();
        outcome.ended = true;
        crate::log::info(&format!("store {label}: succeeded={:?} status={:?} error={:?}", outcome.succeeded, outcome.operation, outcome.error));
    });
    Ok(Running { outcome, pid })
}

#[cfg(not(windows))]
fn start(_args: &[&str]) -> Result<Running, String> {
    Err("The Microsoft Store command line needs Windows".into())
}

/// Asks the Store to install `product` (a Store product id) for the signed-in account.
pub(crate) fn install(product: &str) -> Result<Running, String> {
    start(&["install", product])
}

/// Asks the Store to apply the update it has for an installed `family` (package family name).
pub(crate) fn update(family: &str) -> Result<Running, String> {
    start(&["update", family, "--apply", "true"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_documented_lines() {
        let mut outcome = Outcome::default();
        outcome.read(r#"{"schemaVersion":1,"command":"update","type":"result","data":{"storeId":"9NDF1F263RZ4","packageId":"Embark.arc-raiders_kd876xf6dde24","status":"AlreadyUpToDate"}}"#);
        outcome.read(r#"{"schemaVersion":1,"command":"update","type":"completed","data":{"status":"succeeded","count":1,"partial":false,"operationStatus":"AlreadyUpToDate"}}"#);
        assert_eq!(outcome.succeeded, Some(true));
        assert!(outcome.up_to_date() && !outcome.failed());
    }

    #[test]
    fn a_failure_keeps_the_stores_words_for_the_log() {
        let mut outcome = Outcome::default();
        outcome.read(r#"{"schemaVersion":1,"command":"update","type":"error","data":{"code":"command_failed","message":"Could not find installed product metadata."}}"#);
        outcome.read(r#"{"schemaVersion":1,"command":"update","type":"completed","data":{"status":"failed","count":0,"partial":false}}"#);
        assert!(outcome.failed());
        assert_eq!(outcome.error.as_deref(), Some("command_failed: Could not find installed product metadata."));
    }

    #[test]
    fn other_shapes_and_an_exit_without_an_answer() {
        let mut outcome = Outcome::default();
        outcome.read("not json");
        outcome.read(r#"{"schemaVersion":2,"type":"completed","data":{"status":"succeeded"}}"#);
        assert_eq!(outcome, Outcome::default());
        assert!(!outcome.failed());
        outcome.ended = true;
        assert!(outcome.failed());
    }

    #[test]
    fn recognises_the_install_help() {
        let help = r#"{"schemaVersion":1,"command":"install","type":"command","data":{"name":"install","positionals":[{"name":"product","type":"string","required":true}]}}"#;
        assert!(describes_install(help));
        assert!(!describes_install("Usage: store install <product>"));
    }

    #[test]
    fn only_ids_and_families_reach_the_command() {
        assert!(plain("9NDF1F263RZ4") && plain("Embark.arc-raiders_kd876xf6dde24"));
        assert!(!plain("--format") && !plain("a b") && !plain("x\"y") && !plain(""));
    }
}
