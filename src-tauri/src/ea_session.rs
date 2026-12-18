use std::{fs::File, io::{Read, Seek, SeekFrom}, path::Path};

/// Consult the EA client's own most recent authentication transition in this Windows profile.
/// Installed titles, running processes and legacy catalogue imports don't imply sign-in.
pub(crate) fn connected() -> bool {
    std::env::var_os("LOCALAPPDATA").map(|local| {
        let log = Path::new(&local).join("Electronic Arts/EA Desktop/Logs/EADesktop.log");
        last_state(&log) == Some(true)
    }).unwrap_or(false)
}

fn transition(line: &str) -> Option<bool> {
    let (_, name) = line.rsplit_once("entering state ")?;
    match name.trim() {
        "authenticated" => Some(true),
        "awaitingAuthentication" | "signingOut" | "signedOut" | "unauthenticated" => Some(false),
        _ => None,
    }
}

fn last_state(path: &Path) -> Option<bool> {
    let mut file = File::open(path).ok()?;
    let mut end = file.metadata().ok()?.len();
    let mut suffix = Vec::new();
    while end > 0 {
        let start = end.saturating_sub(32 * 1024);
        let mut bytes = vec![0; (end - start) as usize];
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut bytes).ok()?;
        bytes.append(&mut suffix);
        let split = if start == 0 { 0 } else {
            bytes.iter().position(|b| *b == b'\n').map_or(bytes.len(), |i| i + 1)
        };
        if let Some(state) = String::from_utf8_lossy(&bytes[split..]).lines().rev().find_map(transition) { return Some(state); }
        // A state marker is short. Bound partial lines from verbose diagnostic payloads.
        bytes.truncate(split.min(1024));
        suffix = bytes;
        end = start;
    }
    None
}
