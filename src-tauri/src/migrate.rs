//! One-time move of earlier versions' folders into the single root (paths.rs).
//!
//! Earlier versions kept their files in `%APPDATA%\com.lozazamastro.aster` (Roaming) and
//! `%LOCALAPPDATA%\com.lozazamastro.aster` (Local). At the first start of this version every entry
//! of those folders moves under `%LOCALAPPDATA%\Aster`, except the games installed in Roaming's
//! `Games`, which stay where they are (paths.rs still finds them).
//!
//! - All or nothing, at first. Each entry is renamed (same drive: instant) or, across drives,
//!   copied first and deleted only when everything else has arrived. If any entry can't move (a
//!   file still held by a WebView2 process that hasn't exited yet), the moves done so far go back
//!   and this session uses the old layout; the next start tries again.
//! - After `STRICT_ATTEMPTS` postponed starts, a file that stays locked no longer holds everything
//!   back: what can move moves, each entry still as a whole, and the rest is recorded as pending and
//!   retried at every start. Paths to a pending entry are left as they are until it arrives.
//! - An old folder that is a link (a junction or symlink to another place, as in a developer's
//!   setup) is never emptied through the link: its contents are copied, the place it points to keeps
//!   everything, and only the link itself goes at the end. The log says where the originals are.
//! - Nothing is overwritten: when a file is already at the destination with other contents, the
//!   old one arrives next to it under another name.
//! - The paths Aster wrote into its own JSON files (art, Cinema queue, installs) are rewritten to
//!   the new places, and the page's localStorage is rewritten by a script the main window runs once.
//! - `migration.json` at the root records it, so it runs once.
//!
//! Pure std + serde_json: it runs before Tauri has a window, and its tests run anywhere.

use std::fs;
use std::io;
use std::path::{Path, PathBuf, MAIN_SEPARATOR_STR};

use serde::{Deserialize, Serialize};

use crate::paths::{MAIN_WEBVIEW, ROAMING_WEBVIEWS, ROOT_MARKER};

pub const RECORD: &str = "migration.json";
/// Counts the starts the move had to be postponed (removed once it's done).
const ATTEMPTS: &str = "migration-attempts.txt";
/// Starts the move waits for everything to be free before moving what it can.
pub const STRICT_ATTEMPTS: u32 = 3;
/// localStorage key the page's one-time rewrite sets to the record's `at`.
const STORAGE_FLAG: &str = "aster.dataRelocated";
/// JSON files above this size are not Aster's settings: left alone.
const MAX_REWRITE_BYTES: u64 = 16 << 20;
const REWRITE_BUDGET: std::time::Duration = std::time::Duration::from_secs(15);
const REWRITE_DEPTH: usize = 3;
const REWRITE_SKIP: &[&str] = &["art", "icons", "stream-cache", "artwork", "youtube-music-browser", "music-metadata", "game-themes"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Origin { Roaming, Local }

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing from an earlier version: a fresh install.
    Fresh,
    /// Done at an earlier start.
    AlreadyDone,
    /// Moved this many entries now (some may still be pending: see the notes).
    Moved(usize),
    /// Couldn't finish: everything is back where it was, and the old layout stays in use for now.
    Postponed(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Pending {
    origin: Origin,
    from: String,
    to: String,
    /// The old folder is a link: copy, never delete.
    keep: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct Record {
    version: u32,
    /// When it ran (seconds), renewed when a pending entry arrives; tells the page whether its own
    /// rewrite is done.
    at: u64,
    roaming: String,
    local: String,
    /// Whether the JSON files under Data have been rewritten (it resumes after a crash).
    rewritten: bool,
    moved: Vec<(String, String)>,
    /// Entries that couldn't move yet (locked files), retried at every start.
    #[serde(default)]
    pending: Vec<Pending>,
    /// Old folders that were links: removed (the link only) once nothing is pending from them.
    #[serde(default)]
    links: Vec<String>,
}

/// Where an entry of an old folder goes; `None` stays where it is.
pub fn destination(root: &Path, origin: Origin, name: &str) -> Option<PathBuf> {
    parent_for(root, origin, name).map(|parent| parent.join(name))
}

fn parent_for(root: &Path, origin: Origin, name: &str) -> Option<PathBuf> {
    let lower = name.to_ascii_lowercase();
    let webviews = root.join("WebView");
    Some(match origin {
        Origin::Roaming => match lower.as_str() {
            // Installed games: moving them silently could break what Windows or the game remember.
            "games" => return None,
            "aster.log" | "aster.old.log" => root.join("Logs"),
            "youtube-tools" => root.join("Tools"),
            _ if ROAMING_WEBVIEWS.contains(&lower.as_str()) => webviews,
            _ => root.join("Data"),
        },
        Origin::Local => match lower.as_str() {
            // The main window's profile: WebView2 keeps it in EBWebView under the folder it's given.
            "ebwebview" => webviews.join(MAIN_WEBVIEW),
            "art-thumbs" => root.join("Cache"),
            _ if lower.ends_with("-web") || lower.ends_with("-webview") => webviews,
            _ => root.join("Data"),
        },
    })
}

#[derive(Debug)]
enum Op {
    Renamed { from: PathBuf, to: PathBuf },
    /// Across drives, or out of a link: the source goes once everything has arrived (unless kept).
    Copied { from: PathBuf, to: PathBuf },
    /// The same file was already at the destination: the source goes at the end.
    Duplicate(PathBuf),
    /// A folder merged into an existing one: removed at the end if nothing is left in it.
    Emptied(PathBuf),
}

/// One entry of an old folder and the steps that put it in its new place.
struct Moved { src: PathBuf, dst: PathBuf, keep: bool, ops: Vec<Op> }

/// Runs the migration if it hasn't run. `note` receives what happened, for the log (which isn't
/// open yet: its folder depends on the outcome).
pub fn run(root: &Path, roaming: &Path, local: &Path, note: &mut dyn FnMut(String)) -> Outcome {
    let record_path = root.join(RECORD);
    if let Some(record) = read_record(&record_path) {
        resume(root, roaming, local, record, note);
        return Outcome::AlreadyDone;
    }

    // Old folders that are links keep what they point to: copied out, never emptied.
    let mut links = Vec::new();
    let mut items = Vec::new();
    for (origin, dir) in [(Origin::Roaming, roaming), (Origin::Local, local)] {
        let keep = fs::symlink_metadata(dir).is_ok_and(|meta| is_link(&meta));
        if keep {
            let target = fs::canonicalize(dir).map(|t| plain(&t)).unwrap_or_else(|_| "?".into());
            note(format!("data folder: {} is a link to {target}: its contents are copied and stay there too", dir.display()));
            links.push(dir.display().to_string());
        }
        for path in entries(dir) {
            if let Some(dst) = name_of(&path).and_then(|name| destination(root, origin, &name)) {
                items.push((origin, path, dst, keep));
            }
        }
    }
    if let Err(error) = prepare_root(root) {
        return Outcome::Postponed(format!("can't create {}: {error}", root.display()));
    }
    let mut record = Record {
        version: 1, at: now(), roaming: roaming.display().to_string(), local: local.display().to_string(),
        rewritten: false, moved: Vec::new(), pending: Vec::new(), links,
    };
    if items.is_empty() {
        record.rewritten = true;
        record.links.clear();
        let _ = write_record(&record_path, &record);
        let _ = fs::remove_file(root.join(ATTEMPTS));
        return Outcome::Fresh;
    }

    let attempts = read_attempts(root);
    let strict = attempts < STRICT_ATTEMPTS;
    let mut done: Vec<Moved> = Vec::new();
    for (origin, src, dst, keep) in items {
        let mut ops = Vec::new();
        match place(&src, &dst, keep, &mut ops) {
            Ok(()) => done.push(Moved { src, dst, keep, ops }),
            Err(error) => {
                rollback(&ops, note);
                let reason = format!("{} → {}: {error}", src.display(), dst.display());
                if strict {
                    note(format!("data folder: move postponed (attempt {} of {STRICT_ATTEMPTS}), {reason}", attempts + 1));
                    for item in done.iter().rev() { rollback(&item.ops, note); }
                    let _ = fs::write(root.join(ATTEMPTS), (attempts + 1).to_string());
                    return Outcome::Postponed(reason);
                }
                note(format!("data folder: left for the next start, {reason}"));
                record.pending.push(Pending { origin, from: src.display().to_string(), to: dst.display().to_string(), keep });
            }
        }
    }
    record.moved = done.iter().map(|m| (m.src.display().to_string(), m.dst.display().to_string())).collect();
    // From here on the data is in the new place: the record makes sure the rewrite happens.
    if let Err(error) = write_record(&record_path, &record) {
        note(format!("data folder: can't save {RECORD}: {error}"));
    }
    let _ = fs::remove_file(root.join(ATTEMPTS));
    for item in &done {
        let how = if item.keep { "copied" } else { "moved" };
        note(format!("data folder: {} → {} ({how})", item.src.display(), item.dst.display()));
    }
    // One attempt only: marked done before it runs, so a rewrite that fails can't hold every start.
    record.rewritten = true;
    let _ = write_record(&record_path, &record);
    rewrite_data(root, &record, note);
    for item in &done {
        if !item.keep { finish(&item.ops, note); }
    }
    tidy_old_folders(root, roaming, local, &mut record, true, note);
    let _ = write_record(&record_path, &record);
    Outcome::Moved(done.len())
}

/// A later start: finishes an interrupted rewrite, retries pending entries, says what's odd.
fn resume(root: &Path, roaming: &Path, local: &Path, mut record: Record, note: &mut dyn FnMut(String)) {
    let record_path = root.join(RECORD);
    let had_pending = !record.pending.is_empty();
    let mut changed = false;
    if had_pending {
        let mut still = Vec::new();
        let mut arrived = 0;
        for item in std::mem::take(&mut record.pending) {
            let (src, dst) = (PathBuf::from(&item.from), PathBuf::from(&item.to));
            if fs::symlink_metadata(&src).is_err() { continue; }
            // A browser profile made fresh meanwhile: merging two profiles would damage both.
            if dst.starts_with(root.join("WebView")) && fs::symlink_metadata(&dst).is_ok() {
                note(format!("data folder: {} stays where it is, {} was made new meanwhile", src.display(), dst.display()));
                continue;
            }
            let mut ops = Vec::new();
            match place(&src, &dst, item.keep, &mut ops) {
                Ok(()) => {
                    if !item.keep { finish(&ops, note); }
                    note(format!("data folder: {} → {} (was pending)", src.display(), dst.display()));
                    record.moved.push((item.from.clone(), item.to.clone()));
                    arrived += 1;
                }
                Err(error) => {
                    rollback(&ops, note);
                    note(format!("data folder: still pending, {} → {}: {error}", src.display(), dst.display()));
                    still.push(item);
                }
            }
        }
        record.pending = still;
        if arrived > 0 {
            // Paths to what just arrived follow, in the files and (with a new `at`) in localStorage.
            record.rewritten = false;
            record.at = now();
        }
        changed = true;
    }
    if !record.rewritten {
        record.rewritten = true;
        let _ = write_record(&record_path, &record);
        rewrite_data(root, &record, note);
        changed = true;
    }
    if had_pending || !record.links.is_empty() {
        let before = record.links.len();
        tidy_old_folders(root, roaming, local, &mut record, false, note);
        changed |= had_pending || record.links.len() != before;
    }
    if changed { let _ = write_record(&record_path, &record); }

    let strays: Vec<String> = [(Origin::Roaming, roaming), (Origin::Local, local)].iter()
        // A link kept for the games reached through it shows its other contents too: not strays.
        .filter(|(_, dir)| !record.links.iter().any(|l| Path::new(l) == *dir))
        .flat_map(|(origin, dir)| entries(dir).into_iter()
            .filter(|path| name_of(path).is_some_and(|name| destination(root, *origin, &name).is_some()))
            .filter(|path| !record.pending.iter().any(|p| Path::new(&p.from) == path.as_path()))
            .map(|path| path.display().to_string()).collect::<Vec<_>>())
        .collect();
    if !strays.is_empty() {
        note(format!("data folder: old locations in use again, left alone: {}", strays.join(", ")));
    }
}

/// Removes the old folders once nothing of theirs is pending: a plain folder only if empty (Roaming
/// keeps the games installed there), a link as just the link (what it points to is untouched) and
/// only when nothing that stays is reached through it (the games installed there: their paths go
/// through the link). `first`: the start that moved, which says why a link stays.
fn tidy_old_folders(root: &Path, roaming: &Path, local: &Path, record: &mut Record, first: bool, note: &mut dyn FnMut(String)) {
    for (origin, dir) in [(Origin::Roaming, roaming), (Origin::Local, local)] {
        if record.pending.iter().any(|p| Path::new(&p.from).parent() == Some(dir)) { continue; }
        let Some(index) = record.links.iter().position(|l| Path::new(l) == dir) else {
            let _ = fs::remove_dir(dir);
            continue;
        };
        let is_still_link = fs::symlink_metadata(dir).is_ok_and(|meta| is_link(&meta));
        if is_still_link {
            let staying: Vec<String> = entries(dir).iter().filter_map(|path| name_of(path))
                .filter(|name| destination(root, origin, name).is_none()).collect();
            if !staying.is_empty() {
                if first {
                    note(format!("data folder: link {} kept, {} still reached through it", dir.display(), staying.join(", ")));
                }
                continue;
            }
            match remove_link(dir) {
                Ok(()) => note(format!("data folder: link {} removed; what it pointed to is untouched", dir.display())),
                Err(error) => { note(format!("data folder: link {} stays: {error}", dir.display())); continue; }
            }
        }
        record.links.remove(index);
    }
}

/// Moves whole folders an earlier test build left in AppData (`<identifier>.launchqa` and the like)
/// into `Legacy`, kept rather than deleted. Each folder moves or stays as a whole; a link moves as a
/// link (nothing is copied out of what it points to).
pub fn sweep_leftovers(root: &Path, folders: &[(PathBuf, String)], note: &mut dyn FnMut(String)) {
    for (src, label) in folders {
        let Ok(meta) = fs::symlink_metadata(src) else { continue };
        if !meta.is_dir() && !is_link(&meta) { continue; }
        let dst = root.join("Legacy").join(label);
        if is_link(&meta) {
            note(format!("data folder: {} is a link, left alone", src.display()));
            continue;
        }
        let mut ops = Vec::new();
        match place(src, &dst, false, &mut ops) {
            Ok(()) => { finish(&ops, note); note(format!("data folder: {} → {}", src.display(), dst.display())); }
            Err(error) => { rollback(&ops, note); note(format!("data folder: {} stays for now: {error}", src.display())); }
        }
    }
}

fn prepare_root(root: &Path) -> io::Result<()> {
    fs::create_dir_all(root)?;
    let marker = root.join(ROOT_MARKER);
    if !marker.exists() {
        fs::write(marker, "Aster\n")?;
    }
    Ok(())
}

/// Makes sure the root says it's Aster's (the uninstaller looks for it).
pub fn mark_root(root: &Path) { let _ = prepare_root(root); }

fn read_attempts(root: &Path) -> u32 {
    fs::read_to_string(root.join(ATTEMPTS)).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0)
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = fs::read_dir(dir) else { return Vec::new() };
    let mut list: Vec<PathBuf> = read.flatten().map(|e| e.path()).collect();
    list.sort();
    list
}

fn name_of(path: &Path) -> Option<String> {
    path.file_name().and_then(|n| n.to_str()).map(str::to_owned)
}

/// A canonical path without Windows' `\\?\` prefix, for the log.
fn plain(path: &Path) -> String {
    let text = path.display().to_string();
    text.strip_prefix(r"\\?\").map(str::to_owned).unwrap_or(text)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn read_record(path: &Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn write_record(path: &Path, record: &Record) -> io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(record).map_err(io::Error::other)?)?;
    fs::rename(tmp, path)
}

fn is_link(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() { return true; }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions are reparse points too.
        if meta.file_attributes() & 0x400 != 0 { return true; }
    }
    false
}

/// Removes a link itself (a junction is removed as a folder on Windows), never what it points to.
fn remove_link(path: &Path) -> io::Result<()> {
    fs::remove_file(path).or_else(|_| fs::remove_dir(path))
}

/// Puts `src` at `dst`, recording each step so it can be undone. `keep`: copy, never rename (the
/// source is reached through a link, and renaming would take the files out of where it points).
fn place(src: &Path, dst: &Path, keep: bool, ops: &mut Vec<Op>) -> io::Result<()> {
    let from = fs::symlink_metadata(src)?;
    match fs::symlink_metadata(dst) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Some(parent) = dst.parent() { fs::create_dir_all(parent)?; }
            move_entry(src, dst, keep, ops)
        }
        Err(error) => Err(error),
        Ok(to) => {
            if from.is_dir() && to.is_dir() && !is_link(&from) && !is_link(&to) {
                let mut children: Vec<PathBuf> = fs::read_dir(src)?.map(|e| e.map(|e| e.path())).collect::<io::Result<_>>()?;
                children.sort();
                for child in children {
                    let name = child.file_name().map(|n| n.to_os_string()).unwrap_or_default();
                    place(&child, &dst.join(name), keep, ops)?;
                }
                ops.push(Op::Emptied(src.to_path_buf()));
                Ok(())
            } else if from.is_file() && to.is_file() && same_contents(src, dst)? {
                ops.push(Op::Duplicate(src.to_path_buf()));
                Ok(())
            } else {
                place(src, &free_name(dst), keep, ops)
            }
        }
    }
}

fn move_entry(src: &Path, dst: &Path, keep: bool, ops: &mut Vec<Op>) -> io::Result<()> {
    if !keep {
        match rename_patiently(src, dst) {
            Ok(()) => { ops.push(Op::Renamed { from: src.to_path_buf(), to: dst.to_path_buf() }); return Ok(()); }
            Err(error) if !crosses_drives(&error) => return Err(error),
            Err(_) => {}
        }
    }
    let mut partial = dst.as_os_str().to_os_string();
    partial.push(".aster-partial");
    let partial = PathBuf::from(partial);
    let _ = remove_entry(&partial);
    if let Err(error) = copy_tree(src, &partial) {
        let _ = remove_entry(&partial);
        return Err(error);
    }
    fs::rename(&partial, dst)?;
    ops.push(Op::Copied { from: src.to_path_buf(), to: dst.to_path_buf() });
    Ok(())
}

/// A file still held for a moment (WebView2 closing, an antivirus scan) gets a few seconds.
fn rename_patiently(src: &Path, dst: &Path) -> io::Result<()> {
    let mut attempt = 0;
    loop {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(error) if attempt < 8 && held(&error) => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(250 * attempt));
            }
            Err(error) => return Err(error),
        }
    }
}

fn held(error: &io::Error) -> bool {
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

fn crosses_drives(error: &io::Error) -> bool {
    // ERROR_NOT_SAME_DEVICE on Windows, EXDEV elsewhere.
    error.raw_os_error() == Some(if cfg!(windows) { 17 } else { 18 })
}

fn copy_tree(src: &Path, dst: &Path) -> io::Result<()> {
    // Links are followed: their contents arrive, nothing points outside afterwards.
    if fs::metadata(src)?.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_tree(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(src, dst).map(|_| ())
    }
}

/// Removes a file, a folder with its contents, or just a link (never what it points to).
fn remove_entry(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if is_link(&meta) {
        remove_link(path)
    } else if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn same_contents(a: &Path, b: &Path) -> io::Result<bool> {
    if fs::metadata(a)?.len() != fs::metadata(b)?.len() { return Ok(false); }
    Ok(fs::read(a)? == fs::read(b)?)
}

/// `name (old).ext`, `name (old 2).ext`, … : the first that doesn't exist.
fn free_name(path: &Path) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (1..).map(|n| {
        let suffix = if n == 1 { " (old)".to_owned() } else { format!(" (old {n})") };
        path.with_file_name(format!("{stem}{suffix}{ext}"))
    }).find(|p| fs::symlink_metadata(p).is_err()).unwrap()
}

fn rollback(ops: &[Op], note: &mut dyn FnMut(String)) {
    for op in ops.iter().rev() {
        let result = match op {
            Op::Renamed { from, to } => fs::rename(to, from),
            Op::Copied { to, .. } => remove_entry(to),
            Op::Duplicate(_) | Op::Emptied(_) => Ok(()),
        };
        if let Err(error) = result {
            note(format!("data folder: couldn't undo {op:?}: {error}"));
        }
    }
}

fn finish(ops: &[Op], note: &mut dyn FnMut(String)) {
    for op in ops {
        let result = match op {
            Op::Copied { from, .. } => remove_entry(from),
            Op::Duplicate(path) => fs::remove_file(path),
            Op::Emptied(path) => { let _ = fs::remove_dir(path); Ok(()) }
            Op::Renamed { .. } => Ok(()),
        };
        if let Err(error) = result {
            note(format!("data folder: copied, but the old copy stays: {op:?}: {error}"));
        }
    }
}

// ---- Paths written inside files -----------------------------------------------------------------

/// The three ways a path appears in Aster's files: as is, inside a JSON string, and inside an
/// asset URL (`convertFileSrc` uses encodeURIComponent).
#[derive(Clone, Copy)]
enum Form { Raw, Json, Url }

impl Form {
    fn encode(self, text: &str) -> String {
        match self {
            Form::Raw => text.to_owned(),
            Form::Json => { let quoted = serde_json::to_string(text).unwrap_or_default(); quoted[1..quoted.len() - 1].to_owned() }
            Form::Url => url_component(text),
        }
    }
}

/// What JavaScript's encodeURIComponent makes of `text`.
fn url_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// What ends the name of an entry right after an old folder.
fn ends_name(byte: u8) -> bool {
    matches!(byte, b'\\' | b'/' | b'"' | b'\'' | b'%' | b'?' | b'#' | b'&' | b'<' | b'>' | b'|' | b'*' | b':' | b'\r' | b'\n' | b'\t')
}

struct Rule { origin: Origin, patterns: Vec<(Vec<u8>, Form)>, skip: Vec<String> }

/// Names of an old folder still pending (lower case): paths to them stay as they are for now.
fn pending_names(record: &Record, origin: Origin) -> Vec<String> {
    record.pending.iter().filter(|p| p.origin == origin)
        .filter_map(|p| Path::new(&p.from).file_name().map(|n| n.to_string_lossy().to_ascii_lowercase())).collect()
}

fn rules(record: &Record) -> Vec<Rule> {
    [(Origin::Roaming, &record.roaming), (Origin::Local, &record.local)].into_iter().map(|(origin, dir)| {
        let prefix = format!("{dir}{MAIN_SEPARATOR_STR}");
        Rule {
            origin,
            patterns: [Form::Raw, Form::Json, Form::Url].into_iter().map(|form| (form.encode(&prefix).into_bytes(), form)).collect(),
            skip: pending_names(record, origin),
        }
    }).collect()
}

/// `text` with every path into the old folders pointing at the new places; `None` if none was there.
fn rewrite_text(text: &str, root: &Path, rules: &[Rule]) -> Option<String> {
    let bytes = text.as_bytes();
    let (mut out, mut last, mut i, mut changed) = (String::new(), 0, 0, false);
    'scan: while i < bytes.len() {
        if text.is_char_boundary(i) {
            for rule in rules {
                for (pattern, form) in &rule.patterns {
                    let end = i + pattern.len();
                    if end > bytes.len() || !bytes[i..end].eq_ignore_ascii_case(pattern) { continue; }
                    let stop = bytes[end..].iter().position(|b| ends_name(*b)).map_or(bytes.len(), |n| end + n);
                    if stop == end || !text.is_char_boundary(stop) { continue; }
                    let name = &text[end..stop];
                    if rule.skip.contains(&name.to_ascii_lowercase()) { continue; }
                    if let Some(new) = destination(root, rule.origin, name) {
                        out.push_str(&text[last..i]);
                        out.push_str(&form.encode(&new.display().to_string()));
                        last = stop;
                        i = stop;
                        changed = true;
                        continue 'scan;
                    }
                }
            }
        }
        i += 1;
    }
    changed.then(|| { out.push_str(&text[last..]); out })
}

/// Rewrites the JSON files under Data. Idempotent: nothing old is left to find the second time.
fn rewrite_data(root: &Path, record: &Record, note: &mut dyn FnMut(String)) {
    let rules = rules(record);
    let started = std::time::Instant::now();
    let mut pending = vec![(root.join("Data"), 0usize)];
    let mut count = 0;
    while let Some((dir, depth)) = pending.pop() {
        if started.elapsed() > REWRITE_BUDGET {
            note(format!("data folder: path update stopped after {}s, the rest stays as it is", REWRITE_BUDGET.as_secs()));
            break;
        }
        let Ok(read) = fs::read_dir(&dir) else { continue };
        for entry in read.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else { continue };
            if is_link(&meta) { continue; }
            if meta.is_dir() {
                // Images, caches and browser profiles hold no paths of ours: not worth the walk.
                let skip = name_of(&path).is_some_and(|n| REWRITE_SKIP.contains(&n.to_ascii_lowercase().as_str()));
                if depth < REWRITE_DEPTH && !skip { pending.push((path, depth + 1)); }
                continue;
            }
            let json = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"));
            if !json || meta.len() > MAX_REWRITE_BYTES { continue; }
            let Ok(text) = fs::read_to_string(&path) else { continue };
            if let Some(new) = rewrite_text(&text, root, &rules) {
                let tmp = path.with_extension("json.rewrite");
                match fs::write(&tmp, new).and_then(|()| fs::rename(&tmp, &path)) {
                    Ok(()) => count += 1,
                    Err(error) => { let _ = fs::remove_file(&tmp); note(format!("data folder: couldn't update paths in {}: {error}", path.display())); }
                }
            }
        }
    }
    if count > 0 { note(format!("data folder: paths updated in {count} files")); }
}

/// A script for the main window that rewrites paths kept in the page's localStorage, once.
/// `None` when nothing moved.
pub fn local_storage_script(root: &Path) -> Option<String> {
    let record = read_record(&root.join(RECORD))?;
    if record.moved.is_empty() { return None; }
    let (roaming, local) = (PathBuf::from(&record.roaming), PathBuf::from(&record.local));
    let sep = MAIN_SEPARATOR_STR;
    let rule = |origin: Origin, dir: &Path, names: &[&str], web: bool| {
        let mut special: serde_json::Map<String, serde_json::Value> = names.iter().map(|name| (name.to_string(),
            parent_for(root, origin, name).map_or(serde_json::Value::Null, |p| p.display().to_string().into()))).collect();
        // Still pending: stays as it is until it arrives (a new `at` runs the script again then).
        for name in pending_names(&record, origin) { special.insert(name, serde_json::Value::Null); }
        serde_json::json!({
            "prefix": format!("{}{sep}", dir.display()),
            "special": special,
            "web": web.then(|| root.join("WebView").display().to_string()),
            "data": root.join("Data").display().to_string(),
        })
    };
    let mut roaming_names = vec!["games", "aster.log", "aster.old.log", "youtube-tools"];
    roaming_names.extend(ROAMING_WEBVIEWS);
    let rules = serde_json::json!([
        rule(Origin::Roaming, &roaming, &roaming_names, false),
        rule(Origin::Local, &local, &["ebwebview", "art-thumbs"], true),
    ]);
    Some(format!(r#"(() => {{ try {{
  if (window.top !== window || !/^(https?:\/\/tauri\.localhost|tauri:\/\/localhost)/.test(location.origin)) return;
  const FLAG = {flag}, ID = "{at}", SEP = {sep};
  if (localStorage.getItem(FLAG) === ID) return;
  const forms = [s => s, s => JSON.stringify(s).slice(1, -1), s => encodeURIComponent(s)];
  const esc = s => s.replace(/[.*+?^${{}}()|[\]\\]/g, "\\$&");
  const target = (rule, name) => {{
    const lower = name.toLowerCase();
    if (Object.prototype.hasOwnProperty.call(rule.special, lower)) {{
      const parent = rule.special[lower];
      return parent === null ? null : parent + SEP + name;
    }}
    if (rule.web && (lower.endsWith("-web") || lower.endsWith("-webview"))) return rule.web + SEP + name;
    return rule.data + SEP + name;
  }};
  const patterns = [];
  for (const rule of {rules}) for (const form of forms)
    patterns.push([new RegExp(esc(form(rule.prefix)) + "([^\\\\/\"'%?#&<>|*:\\r\\n\\t]+)", "gi"), rule, form]);
  const keys = [];
  for (let i = 0; i < localStorage.length; i++) keys.push(localStorage.key(i));
  for (const key of keys) {{
    const value = key === null ? null : localStorage.getItem(key);
    if (!value) continue;
    let next = value;
    for (const [pattern, rule, form] of patterns)
      next = next.replace(pattern, (whole, name) => {{ const t = target(rule, name); return t === null ? whole : form(t); }});
    if (next !== value) localStorage.setItem(key, next);
  }}
  localStorage.setItem(FLAG, ID);
}} catch (e) {{}} }})();"#,
        flag = serde_json::to_string(STORAGE_FLAG).unwrap(), at = record.at,
        sep = serde_json::to_string(sep).unwrap(), rules = rules))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct Temp(PathBuf);
    impl Temp {
        fn new(base: &Path) -> Self {
            let dir = base.join(format!("aster-migrate-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }
    }
    impl Drop for Temp { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String { fs::read_to_string(path).unwrap() }

    fn record_for(roaming: &Path, local: &Path) -> Record {
        Record { version: 1, at: 1, roaming: roaming.display().to_string(), local: local.display().to_string(),
            rewritten: false, moved: Vec::new(), pending: Vec::new(), links: Vec::new() }
    }

    /// The layout of an earlier version, with paths to itself inside user.json.
    fn old_layout(roaming: &Path, local: &Path) {
        let art = roaming.join("art").join("steam_77-cover-1.png");
        let games = roaming.join("Games").join("epic").join("abc");
        let user = serde_json::json!({
            "games": { "steam:77": { "art": { "cover": art.display().to_string() } } },
            "url": format!("http://asset.localhost/{}", url_component(&art.display().to_string())),
            "install": games.display().to_string(),
            "thumb": local.join("art-thumbs").join("x.png").display().to_string(),
        });
        write(&roaming.join("user.json"), &serde_json::to_string(&user).unwrap());
        write(&art, "png");
        write(&roaming.join("aster.log"), "log");
        write(&roaming.join("youtube-tools").join("current"), "2026.11.24");
        write(&roaming.join("spotify-webview").join("EBWebView").join("Local State"), "{}");
        write(&roaming.join("cinema-downloads").join("queue.json"),
            &serde_json::to_string(&serde_json::json!([{ "folder": roaming.join("cinema-downloads").join("stream-cache").display().to_string() }])).unwrap());
        write(&games.join(".aster-managed"), "epic:abc");
        write(&local.join("EBWebView").join("Default").join("Local Storage").join("leveldb").join("000003.log"), "ls");
        write(&local.join("discord-web").join("EBWebView").join("Cookies"), "c");
        write(&local.join("art-thumbs").join("x.png"), "thumb");
        write(&local.join("playnite-ea-database.json"), "\"C:\\\\Playnite\"");
    }

    fn check_new_layout(root: &Path, roaming: &Path, local: &Path) {
        let data = root.join("Data");
        assert_eq!(read(&data.join("art").join("steam_77-cover-1.png")), "png");
        assert_eq!(read(&root.join("Logs").join("aster.log")), "log");
        assert_eq!(read(&root.join("Tools").join("youtube-tools").join("current")), "2026.11.24");
        assert!(root.join("WebView").join("spotify-webview").join("EBWebView").join("Local State").is_file());
        assert!(root.join("WebView").join("main").join("EBWebView").join("Default").join("Local Storage").join("leveldb").join("000003.log").is_file());
        assert!(root.join("WebView").join("discord-web").join("EBWebView").join("Cookies").is_file());
        assert_eq!(read(&root.join("Cache").join("art-thumbs").join("x.png")), "thumb");
        assert!(data.join("playnite-ea-database.json").is_file());
        assert!(root.join(ROOT_MARKER).is_file());
        // Games stay; nothing else is left behind.
        assert!(roaming.join("Games").join("epic").join("abc").join(".aster-managed").is_file());
        assert_eq!(entries(roaming).len(), 1);
        assert!(!local.exists());
        // Paths inside Aster's files follow.
        let user: serde_json::Value = serde_json::from_str(&read(&data.join("user.json"))).unwrap();
        let art = data.join("art").join("steam_77-cover-1.png").display().to_string();
        assert_eq!(user["games"]["steam:77"]["art"]["cover"], art.as_str());
        assert_eq!(user["url"], format!("http://asset.localhost/{}", url_component(&art)).as_str());
        assert_eq!(user["install"], roaming.join("Games").join("epic").join("abc").display().to_string().as_str());
        assert_eq!(user["thumb"], root.join("Cache").join("art-thumbs").join("x.png").display().to_string().as_str());
        let queue = read(&data.join("cinema-downloads").join("queue.json"));
        assert!(queue.contains(&serde_json::to_string(&data.join("cinema-downloads").join("stream-cache").display().to_string()).unwrap()));
    }

    #[test]
    fn moves_the_old_layout_into_one_folder_once() {
        let t = Temp::new(&std::env::temp_dir());
        let (root, roaming, local) = (t.0.join("Local/Aster"), t.0.join("Roaming/com.lozazamastro.aster"), t.0.join("Local/com.lozazamastro.aster"));
        old_layout(&roaming, &local);
        let mut notes = Vec::new();
        assert_eq!(run(&root, &roaming, &local, &mut |n| notes.push(n)), Outcome::Moved(10));
        check_new_layout(&root, &roaming, &local);
        assert!(notes.iter().any(|n| n.contains("aster.log")));
        // Second start: nothing happens, nothing changes.
        let before = read(&root.join("Data/user.json"));
        assert_eq!(run(&root, &roaming, &local, &mut |_| {}), Outcome::AlreadyDone);
        assert_eq!(read(&root.join("Data/user.json")), before);
        // The page gets a one-time script for its localStorage.
        let script = local_storage_script(&root).unwrap();
        assert!(script.contains("aster.dataRelocated") && script.contains("art-thumbs"));
    }

    #[test]
    fn a_fresh_install_has_nothing_to_move() {
        let t = Temp::new(&std::env::temp_dir());
        let (root, roaming, local) = (t.0.join("Aster"), t.0.join("r"), t.0.join("l"));
        assert_eq!(run(&root, &roaming, &local, &mut |_| {}), Outcome::Fresh);
        assert_eq!(run(&root, &roaming, &local, &mut |_| {}), Outcome::AlreadyDone);
        assert!(local_storage_script(&root).is_none());
        assert!(root.join(ROOT_MARKER).is_file());
    }

    #[test]
    fn a_failed_move_puts_everything_back_and_tries_again_next_time() {
        let t = Temp::new(&std::env::temp_dir());
        let (root, roaming, local) = (t.0.join("Local/Aster"), t.0.join("Roaming/id"), t.0.join("Local/id"));
        old_layout(&roaming, &local);
        // "WebView" can't become a folder: the profiles can't move, so nothing may.
        write(&root.join("WebView"), "in the way");
        let mut notes = Vec::new();
        assert!(matches!(run(&root, &roaming, &local, &mut |n| notes.push(n)), Outcome::Postponed(_)));
        assert!(notes.iter().any(|n| n.contains("postponed")));
        assert_eq!(read(&roaming.join("aster.log")), "log");
        assert!(roaming.join("art/steam_77-cover-1.png").is_file());
        assert!(local.join("EBWebView/Default").is_dir());
        assert!(!root.join("Data/user.json").exists() && !root.join(RECORD).exists());
        // The obstacle goes away: the next start moves everything.
        fs::remove_file(root.join("WebView")).unwrap();
        assert_eq!(run(&root, &roaming, &local, &mut |_| {}), Outcome::Moved(10));
        check_new_layout(&root, &roaming, &local);
    }

    #[test]
    fn nothing_is_overwritten_when_the_destination_already_has_files() {
        let t = Temp::new(&std::env::temp_dir());
        let (root, roaming, local) = (t.0.join("Aster"), t.0.join("r"), t.0.join("l"));
        write(&roaming.join("icons/a.png"), "old a");
        write(&roaming.join("icons/same.png"), "same");
        write(&roaming.join("icons/only-old.png"), "o");
        write(&root.join("Data/icons/a.png"), "new a");
        write(&root.join("Data/icons/same.png"), "same");
        assert_eq!(run(&root, &roaming, &local, &mut |_| {}), Outcome::Moved(1));
        let icons = root.join("Data/icons");
        assert_eq!(read(&icons.join("a.png")), "new a");
        assert_eq!(read(&icons.join("a (old).png")), "old a");
        assert_eq!(read(&icons.join("same.png")), "same");
        assert!(!icons.join("same (old).png").exists());
        assert_eq!(read(&icons.join("only-old.png")), "o");
        assert!(!roaming.exists());
    }

    #[test]
    fn a_crash_before_the_rewrite_is_finished_next_time() {
        let t = Temp::new(&std::env::temp_dir());
        let (root, roaming, local) = (t.0.join("Aster"), t.0.join("r"), t.0.join("l"));
        let path = roaming.join("art/x.png").display().to_string();
        write(&root.join("Data/user.json"), &serde_json::to_string(&serde_json::json!({ "p": path })).unwrap());
        let mut record = record_for(&roaming, &local);
        record.moved = vec![("a".into(), "b".into())];
        write_record(&root.join(RECORD), &record).unwrap();
        assert_eq!(run(&root, &roaming, &local, &mut |_| {}), Outcome::AlreadyDone);
        assert!(read(&root.join("Data/user.json")).contains("Data"));
        assert!(read_record(&root.join(RECORD)).unwrap().rewritten);
    }

    #[test]
    fn rewriting_respects_name_boundaries_and_letter_case() {
        let (root, roaming, local) = (Path::new("n").join("Aster"), Path::new("r").join("id"), Path::new("l").join("id"));
        let rules = rules(&record_for(&roaming, &local));
        let installed_game = Path::new("R").join("ID").join("games").join("x");
        let same_prefix = roaming.with_file_name("idx").join("art");
        let other_profile = roaming.with_file_name("id.launchqa").join("a");
        let text = serde_json::to_string(&[
            roaming.join("art").join("a.png"), installed_game.clone(), same_prefix.clone(), other_profile.clone(),
            local.join("art-thumbs").join("t"), local.join("EBWebView"),
        ]).unwrap();
        let out = rewrite_text(&text, &root, &rules).unwrap();
        assert_eq!(serde_json::from_str::<Vec<PathBuf>>(&out).unwrap(), vec![
            root.join("Data").join("art").join("a.png"), installed_game, same_prefix, other_profile,
            root.join("Cache").join("art-thumbs").join("t"), root.join("WebView").join("main").join("EBWebView"),
        ]);
        assert!(rewrite_text("nothing here", &root, &rules).is_none());
        // Idempotent.
        assert!(rewrite_text(&out, &root, &rules).is_none());
    }

    #[test]
    fn windows_style_paths_in_json_and_urls() {
        // Forms built from a Windows path, independent of the platform running the test.
        let prefix = r"C:\Users\Méa\AppData\Roaming\com.lozazamastro.aster\";
        assert_eq!(Form::Json.encode(prefix), r"C:\\Users\\Méa\\AppData\\Roaming\\com.lozazamastro.aster\\");
        assert_eq!(Form::Url.encode(prefix), "C%3A%5CUsers%5CM%C3%A9a%5CAppData%5CRoaming%5Ccom.lozazamastro.aster%5C");
    }

    #[test]
    fn leftovers_of_test_builds_are_kept_under_legacy() {
        let t = Temp::new(&std::env::temp_dir());
        let root = t.0.join("Aster");
        let qa = t.0.join("com.lozazamastro.aster.launchqa");
        write(&qa.join("discord-web/EBWebView/Cookies"), "c");
        sweep_leftovers(&root, &[(qa.clone(), "com.lozazamastro.aster.launchqa (Local)".into())], &mut |_| {});
        assert!(!qa.exists());
        assert!(root.join("Legacy/com.lozazamastro.aster.launchqa (Local)/discord-web/EBWebView/Cookies").is_file());
    }

    /// Across file systems (a redirected Roaming folder): copied, then the source goes.
    #[test]
    fn across_drives_copies_then_deletes() {
        let shm = Path::new("/dev/shm");
        if !shm.is_dir() { return; }
        let a = Temp::new(shm);
        let b = Temp::new(&std::env::temp_dir());
        let (roaming, local, root) = (a.0.join("Roaming/id"), b.0.join("Local/id"), b.0.join("Local/Aster"));
        old_layout(&roaming, &local);
        assert_eq!(run(&root, &roaming, &local, &mut |_| {}), Outcome::Moved(10));
        check_new_layout(&root, &roaming, &local);
    }

    /// A file that stays locked: after STRICT_ATTEMPTS postponed starts the rest moves, the locked
    /// entries wait (their paths untouched) and arrive at a later start.
    #[test]
    fn a_lasting_lock_no_longer_holds_everything_back() {
        let t = Temp::new(&std::env::temp_dir());
        let (root, roaming, local) = (t.0.join("Local/Aster"), t.0.join("Roaming/id"), t.0.join("Local/id"));
        old_layout(&roaming, &local);
        fs::write(local.join("ls-keys.json"), serde_json::to_string(&serde_json::json!({ "p": local.join("discord-web").display().to_string() })).unwrap()).unwrap();
        write(&root.join("WebView"), "in the way");
        for _ in 0..STRICT_ATTEMPTS {
            assert!(matches!(run(&root, &roaming, &local, &mut |_| {}), Outcome::Postponed(_)));
            assert!(roaming.join("user.json").is_file());
        }
        let mut notes = Vec::new();
        // Three entries need WebView (spotify-webview, EBWebView, discord-web): pending; 8 move.
        assert_eq!(run(&root, &roaming, &local, &mut |n| notes.push(n)), Outcome::Moved(8));
        assert!(notes.iter().any(|n| n.contains("left for the next start")));
        assert!(!root.join(ATTEMPTS).exists());
        assert!(root.join("Data/user.json").is_file() && root.join("Cache/art-thumbs/x.png").is_file());
        assert!(local.join("EBWebView").is_dir() && local.join("discord-web").is_dir());
        // Paths to pending entries stay; the rest follow.
        let keys = read(&root.join("Data/ls-keys.json"));
        assert!(keys.contains(&serde_json::to_string(&local.join("discord-web").display().to_string()).unwrap()));
        let script = local_storage_script(&root).unwrap();
        assert!(script.contains("\"discord-web\":null"));
        let at = read_record(&root.join(RECORD)).unwrap().at;
        // Still locked: nothing changes, nothing is lost.
        assert_eq!(run(&root, &roaming, &local, &mut |_| {}), Outcome::AlreadyDone);
        assert_eq!(read_record(&root.join(RECORD)).unwrap().pending.len(), 3);
        // Free at last.
        fs::remove_file(root.join("WebView")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(run(&root, &roaming, &local, &mut |_| {}), Outcome::AlreadyDone);
        check_new_layout(&root, &roaming, &local);
        let record = read_record(&root.join(RECORD)).unwrap();
        assert!(record.pending.is_empty() && record.rewritten && record.at > at);
        assert!(read(&root.join("Data/ls-keys.json")).contains("WebView"));
        assert!(!local_storage_script(&root).unwrap().contains("\"discord-web\":null"));
    }

    /// The old Roaming folder is a link to a folder elsewhere (a developer's setup): its contents
    /// are copied, the place it points to keeps all of them, and only the link goes.
    #[cfg(unix)]
    #[test]
    fn a_linked_old_folder_is_copied_and_its_target_left_intact() {
        let t = Temp::new(&std::env::temp_dir());
        let (root, roaming, local) = (t.0.join("Local/Aster"), t.0.join("Roaming/id"), t.0.join("Local/id"));
        let target = t.0.join("F/native-preview/data");
        old_layout(&target, &local);
        // old_layout wrote paths with the target's name: rewrite them as the link's, as Aster would have.
        let user = read(&target.join("user.json")).replace(&target.display().to_string(), &roaming.display().to_string());
        fs::write(target.join("user.json"), user).unwrap();
        fs::create_dir_all(roaming.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &roaming).unwrap();
        let before: Vec<PathBuf> = entries(&target);
        let mut notes = Vec::new();
        assert_eq!(run(&root, &roaming, &local, &mut |n| notes.push(n)), Outcome::Moved(10));
        // Everything arrived; the target is untouched; the link stays, the games are reached through it.
        assert!(fs::symlink_metadata(&roaming).unwrap().file_type().is_symlink());
        assert!(roaming.join("Games/epic/abc/.aster-managed").is_file());
        assert_eq!(entries(&target), before);
        assert_eq!(read(&target.join("aster.log")), "log");
        assert!(target.join("art/steam_77-cover-1.png").is_file() && target.join("Games/epic/abc/.aster-managed").is_file());
        assert_eq!(read(&root.join("Logs/aster.log")), "log");
        assert!(root.join("WebView/spotify-webview/EBWebView/Local State").is_file());
        assert!(!local.exists());
        let user: serde_json::Value = serde_json::from_str(&read(&root.join("Data/user.json"))).unwrap();
        assert_eq!(user["games"]["steam:77"]["art"]["cover"], root.join("Data/art/steam_77-cover-1.png").display().to_string().as_str());
        assert!(notes.iter().any(|n| n.contains("is a link")) && notes.iter().any(|n| n.contains("kept, Games")));
        // Idempotent, and quiet: the contents seen through the kept link are not "in use again".
        let mut later = Vec::new();
        assert_eq!(run(&root, &roaming, &local, &mut |n| later.push(n)), Outcome::AlreadyDone);
        assert!(later.is_empty(), "{later:?}");
        assert_eq!(entries(&target), before);
        // Without games behind it, the link itself goes (only the link).
        fs::remove_dir_all(target.join("Games")).unwrap();
        let mut last = Vec::new();
        assert_eq!(run(&root, &roaming, &local, &mut |n| last.push(n)), Outcome::AlreadyDone);
        assert!(fs::symlink_metadata(&roaming).is_err() && target.join("user.json").is_file());
        assert!(last.iter().any(|n| n.contains("removed")));
    }

    /// A leftover folder that is a link is left alone; nothing is followed.
    #[cfg(unix)]
    #[test]
    fn a_linked_leftover_is_left_alone() {
        let t = Temp::new(&std::env::temp_dir());
        let root = t.0.join("Aster");
        let target = t.0.join("elsewhere");
        write(&target.join("keep.txt"), "k");
        let qa = t.0.join("com.lozazamastro.aster.amazonqa");
        std::os::unix::fs::symlink(&target, &qa).unwrap();
        sweep_leftovers(&root, &[(qa.clone(), "x".into())], &mut |_| {});
        assert!(fs::symlink_metadata(&qa).is_ok() && target.join("keep.txt").is_file());
    }
}
