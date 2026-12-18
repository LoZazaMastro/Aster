//! Moves a game Aster installed to a folder on another drive. The copy is checked before the
//! registry points at it, and the old files go only after the registry has changed: a failure
//! at any step leaves the game where it was, playable.
use super::*;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

const SAME_FOLDER: &str = "The game is already in this folder";
const TAKEN: &str = "That folder already has a copy of this game";
const MOVE_FAILED: &str = "Aster couldn't move this game. It is still where it was.";
const LINKED: &str = "The installation contains an unexpected filesystem link";
const STOPPED: &str = "Move canceled. The game is still where it was.";
const INSIDE: &str = "Choose a folder outside the game's own folder";

/// A drive as the manage-installed-games window shows it.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Drive {
    /// `C:\`
    root: String,
    /// What Explorer calls it, like `Local Disk (C:)`.
    name: String,
    free_bytes: Option<u64>,
    total_bytes: Option<u64>,
}

/// The PC's drives with their space, for the manage-installed-games window.
pub(crate) fn drives() -> Vec<Drive> {
    #[cfg(windows)]
    {
        crate::pick::windows_drives().into_iter().map(|entry| {
            let (free, total) = space(Path::new(&entry.path));
            Drive { root: entry.path, name: entry.name, free_bytes: free, total_bytes: total }
        }).collect()
    }
    #[cfg(not(windows))]
    Vec::new()
}

#[cfg(windows)]
fn space(dir: &Path) -> (Option<u64>, Option<u64>) {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut total) = (0u64, 0u64);
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, std::ptr::null_mut())
    };
    if ok != 0 { (Some(free), Some(total)) } else { (None, None) }
}

/// The drive a path is on (`C:`), compared case-insensitively.
fn volume(path: &Path) -> Option<String> {
    let full = fs::canonicalize(path).ok()?;
    match full.components().next()? {
        Component::Prefix(prefix) => Some(match prefix.kind() {
            std::path::Prefix::VerbatimDisk(letter) | std::path::Prefix::Disk(letter) => format!("{}:", letter.to_ascii_uppercase() as char),
            _ => prefix.as_os_str().to_string_lossy().to_ascii_uppercase(),
        }),
        _ => Some(String::new()),
    }
}

/// Every file under `dir` with its path inside it, and their total size. None when the tree
/// holds a link, or can't be read whole.
fn inventory(dir: &Path) -> Option<(Vec<(PathBuf, u64)>, Vec<PathBuf>, u64)> {
    let (mut files, mut folders, mut total) = (Vec::new(), Vec::new(), 0u64);
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        for entry in fs::read_dir(dir.join(&relative)).ok()? {
            let entry = entry.ok()?;
            let meta = fs::symlink_metadata(entry.path()).ok()?;
            if crate::replaced_media::reparse_point(&meta) { return None; }
            let inner = relative.join(entry.file_name());
            if meta.is_dir() {
                folders.push(inner.clone());
                pending.push(inner);
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
                files.push((inner, meta.len()));
            } else {
                return None;
            }
        }
    }
    Some((files, folders, total))
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct MoveProgress { id: String, copied: u64, total: u64 }

/// Copies `files` from `from` into `to`, which must not exist yet. Stops when `stop` is set.
fn copy_tree(from: &Path, to: &Path, folders: &[PathBuf], files: &[(PathBuf, u64)], stop: &AtomicBool,
    mut report: impl FnMut(u64),
) -> Result<(), &'static str> {
    fs::create_dir(to).map_err(|_| MOVE_FAILED)?;
    for folder in folders { fs::create_dir_all(to.join(folder)).map_err(|_| MOVE_FAILED)?; }
    let mut copied = 0u64;
    let mut buffer = vec![0u8; 4 << 20];
    for (relative, bytes) in files {
        let mut source = fs::File::open(from.join(relative)).map_err(|_| MOVE_FAILED)?;
        let mut target = fs::OpenOptions::new().write(true).create_new(true).open(to.join(relative)).map_err(|_| MOVE_FAILED)?;
        let mut written = 0u64;
        loop {
            if stop.load(Ordering::Acquire) { return Err(STOPPED); }
            let read = source.read(&mut buffer).map_err(|_| MOVE_FAILED)?;
            if read == 0 { break; }
            target.write_all(&buffer[..read]).map_err(|_| MOVE_FAILED)?;
            written += read as u64;
            copied += read as u64;
            report(copied);
        }
        target.sync_all().map_err(|_| MOVE_FAILED)?;
        if written != *bytes { return Err(MOVE_FAILED); }
        if let Ok(modified) = source.metadata().and_then(|meta| meta.modified()) { let _ = target.set_modified(modified); }
    }
    Ok(())
}

/// Removes the job's cancel flag whichever way the move ends.
struct Job(String);
impl Drop for Job {
    fn drop(&mut self) { JOBS.lock().unwrap().remove(&self.0); }
}

/// Moves an installed game into `<destination>\<store>\<id>`.
pub(crate) async fn move_install(app: &AppHandle, g: &Game, destination: &str) -> Result<(), String> {
    let store = provider(g).ok_or(BAD)?;
    let _operation = store.lock().try_lock().map_err(|_| BUSY)?;
    let root = checked_root(destination)?;
    let row = row_for(app, g).ok_or(BAD)?;
    let roots = install_roots(app);
    let source = checked_path_any(&roots, g, &row).ok_or(BAD)?;
    let old_base = roots.iter().find(|base| checked_path(base, g, &row).as_ref() == Some(&source)).ok_or(BAD)?.clone();
    if fs::canonicalize(&root).ok() == fs::canonicalize(&old_base).ok() { return Err(SAME_FOLDER.into()); }
    // Inside the game's own folder the new copy would go with the old files.
    if let (Ok(inner), Ok(game)) = (fs::canonicalize(&root), fs::canonicalize(&source)) {
        if inner.starts_with(&game) { return Err(INSIDE.into()); }
    }
    let target = desired(&root, g);
    if target.exists() { return Err(TAKEN.into()); }
    let same_volume = volume(&root).is_some_and(|drive| Some(drive) == volume(&source));
    let stop = {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(&g.id) { return Err(BUSY.into()); }
        let token = Arc::new(AtomicBool::new(false));
        jobs.insert(g.id.clone(), token.clone());
        token
    };
    let _job = Job(g.id.clone());
    let store_folder = root.join(&g.source);
    fs::create_dir_all(&store_folder).map_err(|_| MOVE_FAILED)?;
    let (from, to, id, events) = (source.clone(), target.clone(), g.id.clone(), app.clone());
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let (files, folders, total) = inventory(&from).ok_or(LINKED)?;
        if same_volume {
            return fs::rename(&from, &to).map_err(|_| "Some game files are in use. Close the game and try again.".to_owned());
        }
        if free_bytes(&store_folder).is_some_and(|free| !fits(free, total)) { return Err(NO_ROOM.into()); }
        // The copy is built beside its final name, so a half copy never looks like the game.
        let staging = store_folder.join(format!(".aster-moving-{}", g_id_file(&id)));
        if staging.exists() && fs::remove_dir_all(&staging).is_err() { return Err(MOVE_FAILED.into()); }
        let mut last = Instant::now() - Duration::from_secs(1);
        let publish = |copied: u64| {
            let _ = events.emit_to("main", "aster:game-move-progress", MoveProgress { id: id.clone(), copied, total });
        };
        let copied = copy_tree(&from, &staging, &folders, &files, &stop, |copied| {
            if last.elapsed() >= Duration::from_millis(250) { last = Instant::now(); publish(copied); }
        });
        let checked = copied.and_then(|_| {
            let (_, _, bytes) = inventory(&staging).ok_or(MOVE_FAILED)?;
            if bytes != total { return Err(MOVE_FAILED); }
            fs::rename(&staging, &to).map_err(|_| MOVE_FAILED)
        });
        if let Err(error) = checked {
            let _ = fs::remove_dir_all(&staging);
            return Err(error.into());
        }
        publish(total);
        Ok(())
    }).await.map_err(|_| MOVE_FAILED)??;
    // The registry names the new folder; a move doesn't carry the update generations along.
    let mut moved = row.clone();
    moved[if g.source == "amazon" { "path" } else { "install_path" }] = Value::String(target.to_string_lossy().into_owned());
    if let Some(fields) = moved.as_object_mut() { fields.remove("managed_generation"); }
    let registered = write_registry(app, store, &g.source_id, Some(moved)).and_then(|_| remember_root(app, &root));
    if let Err(error) = registered {
        // Back to where it was, so the registry and the files still agree.
        let _ = write_registry(app, store, &g.source_id, Some(row));
        if same_volume { let _ = fs::rename(&target, &source); } else { let _ = fs::remove_dir_all(&target); }
        return Err(error);
    }
    if !same_volume && fs::remove_dir_all(&source).is_err() {
        crate::log::warn(&format!("{}: the moved game's old folder couldn't be removed completely", g.id));
    }
    if store != Store::Amazon { managed_updates::remove_retired(g, &old_base.join(&g.source), &target); }
    update(app, g, true);
    let _ = app.emit("linked-library-refreshed", ());
    crate::log::info(&format!("{}: moved to another folder ({})", g.id, if same_volume { "same drive" } else { "copied" }));
    Ok(())
}

/// A game id as a file name.
fn g_id_file(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_a_whole_tree_and_stops_when_asked() {
        let base = std::env::temp_dir().join(format!("aster-move-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let from = base.join("from");
        fs::create_dir_all(from.join("data/sub")).unwrap();
        fs::write(from.join("game.exe"), b"MZgame").unwrap();
        fs::write(from.join("data/sub/level.pak"), vec![7u8; 9000]).unwrap();
        fs::create_dir_all(from.join("empty")).unwrap();
        let (files, folders, total) = inventory(&from).unwrap();
        assert_eq!(total, 9006);
        let to = base.join("to");
        let mut seen = 0;
        copy_tree(&from, &to, &folders, &files, &AtomicBool::new(false), |copied| seen = copied).unwrap();
        assert_eq!(seen, 9006);
        assert_eq!(fs::read(to.join("data/sub/level.pak")).unwrap().len(), 9000);
        assert!(to.join("empty").is_dir());
        assert_eq!(inventory(&to).unwrap().2, total);
        let stopped = base.join("stopped");
        assert_eq!(copy_tree(&from, &stopped, &folders, &files, &AtomicBool::new(true), |_| {}), Err(STOPPED));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn game_ids_become_plain_file_names() {
        assert_eq!(g_id_file("gog:1207664643"), "gog_1207664643");
        assert_eq!(g_id_file("epic:Fortnite/../x"), "epic_Fortnite____x");
    }
}
