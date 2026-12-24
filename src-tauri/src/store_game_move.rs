//! Moves a game Aster installed to a folder on another drive. The copy is checked before the
//! registry points at it, and the old files go only after the registry has changed: a failure
//! at any step leaves the game where it was, playable.
use super::*;
use std::collections::BTreeSet;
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
    pub(crate) root: String,
    /// What Explorer calls it, like `Local Disk (C:)`.
    pub(crate) name: String,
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
struct MoveProgress {
    id: String,
    copied: u64,
    total: u64,
    /// "verifying" while the copy is checked, "fileInUse" while a file another program holds is
    /// waited for; nothing while the files move.
    #[serde(skip_serializing_if = "Option::is_none")]
    phase: Option<&'static str>,
    /// While "fileInUse": when the next try starts, in Unix milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_at: Option<u64>,
}

/// What a move tells its row while the files go across.
#[derive(Clone, Copy, Debug, PartialEq)]
enum MoveStep {
    /// Bytes copied so far, over the whole game.
    Copied(u64),
    /// A file is held open by another program; the next try is at this time (Unix milliseconds).
    InUse(u64),
    /// The copy is complete and being checked.
    Checking,
}

impl MoveStep {
    fn event(self, id: &str, total: u64) -> MoveProgress {
        let (copied, phase, retry_at) = match self {
            MoveStep::Copied(copied) => (copied, None, None),
            MoveStep::InUse(at) => (0, Some("fileInUse"), Some(at)),
            MoveStep::Checking => (total, Some("verifying"), None),
        };
        MoveProgress { id: id.to_owned(), copied, total, phase, retry_at }
    }
}

const IN_USE: &str = "Some game files are in use. Close the game and try again.";
/// Like robocopy's /R and /W: a file another program holds is tried again a few times, a few
/// seconds apart, before the move gives up and leaves the game where it was.
const IN_USE_TRIES: u32 = 3;
const IN_USE_WAIT: Duration = Duration::from_secs(5);
/// From this size a file is copied unbuffered, as robocopy /J does and Microsoft recommends for
/// very large files: the copy no longer pushes everything else out of the memory cache.
#[cfg_attr(not(windows), allow(dead_code))]
const UNBUFFERED_FROM: u64 = 256 << 20;

/// How copying one file ended, when it didn't.
#[derive(Debug, PartialEq)]
enum CopyError { Stopped, InUse, NoRoom, Failed }

impl From<CopyError> for &'static str {
    fn from(error: CopyError) -> Self {
        match error {
            CopyError::Stopped => STOPPED,
            CopyError::InUse => IN_USE,
            CopyError::NoRoom => NO_ROOM,
            CopyError::Failed => MOVE_FAILED,
        }
    }
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Waits before a file held by another program is tried again, showing the countdown. False when
/// the player canceled meanwhile.
fn wait_in_use(stop: &AtomicBool, report: &mut impl FnMut(MoveStep)) -> bool {
    report(MoveStep::InUse(unix_ms() + IN_USE_WAIT.as_millis() as u64));
    let until = Instant::now() + IN_USE_WAIT;
    while Instant::now() < until {
        if stop.load(Ordering::Acquire) { return false; }
        std::thread::sleep(Duration::from_millis(200));
    }
    !stop.load(Ordering::Acquire)
}

/// Copies `files` from `from` into `to`, which must not exist yet. Stops when `stop` is set.
fn copy_tree(from: &Path, to: &Path, folders: &[PathBuf], files: &[(PathBuf, u64)], stop: &AtomicBool,
    mut report: impl FnMut(MoveStep),
) -> Result<(), &'static str> {
    fs::create_dir(to).map_err(|_| MOVE_FAILED)?;
    for folder in folders { fs::create_dir_all(to.join(folder)).map_err(|_| MOVE_FAILED)?; }
    let mut copied = 0u64;
    for (relative, bytes) in files {
        let (source, target) = (from.join(relative), to.join(relative));
        let mut tries = 0;
        loop {
            let outcome = copy_file(&source, &target, *bytes, stop, &mut |done| report(MoveStep::Copied(copied + done)));
            match outcome {
                Ok(()) => break,
                Err(CopyError::InUse) if tries < IN_USE_TRIES => {
                    tries += 1;
                    crate::log::info(&format!("move: a file is in use, trying again ({tries} of {IN_USE_TRIES})"));
                    if !wait_in_use(stop, &mut report) { return Err(STOPPED); }
                }
                Err(CopyError::InUse) => {
                    crate::failure::warn(Code::MoveFileInUse, "move: a file stayed in use, the game stays where it was");
                    return Err(IN_USE);
                }
                Err(error) => return Err(error.into()),
            }
        }
        copied += bytes;
        report(MoveStep::Copied(copied));
    }
    Ok(())
}

/// One file with Windows' own copy (CopyFile2): unbuffered for big files, progress through its
/// callback, and a cancel that makes Windows delete the half-written file. Attributes,
/// timestamps and alternate streams come along, as when Explorer copies a file.
#[cfg(windows)]
fn copy_file(source: &Path, target: &Path, size: u64, stop: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<(), CopyError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        ERROR_ALREADY_EXISTS, ERROR_DISK_FULL, ERROR_FILE_EXISTS, ERROR_HANDLE_DISK_FULL, ERROR_LOCK_VIOLATION,
        ERROR_REQUEST_ABORTED, ERROR_SHARING_VIOLATION,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CopyFile2, COPYFILE2_CALLBACK_CHUNK_FINISHED, COPYFILE2_EXTENDED_PARAMETERS, COPYFILE2_MESSAGE,
        COPYFILE2_MESSAGE_ACTION, COPYFILE2_PROGRESS_CANCEL, COPYFILE2_PROGRESS_CONTINUE, COPY_FILE_FAIL_IF_EXISTS,
        COPY_FILE_NO_BUFFERING,
    };

    struct Context<'a> { stop: &'a AtomicBool, progress: &'a mut dyn FnMut(u64), size: u64 }

    unsafe extern "system" fn routine(message: *const COPYFILE2_MESSAGE, context: *const std::ffi::c_void) -> COPYFILE2_MESSAGE_ACTION {
        // A panic must never cross into Windows: it stops the copy instead.
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: `context` is the Context below, alive and only used here while CopyFile2 runs.
            let context = unsafe { &mut *(context as *mut Context) };
            if context.stop.load(Ordering::Acquire) { return COPYFILE2_PROGRESS_CANCEL; }
            // SAFETY: Windows passes a valid message for the length of the call.
            let message = unsafe { &*message };
            if message.Type == COPYFILE2_CALLBACK_CHUNK_FINISHED {
                // SAFETY: ChunkFinished is the member this message type carries.
                let done = unsafe { message.Info.ChunkFinished.uliTotalBytesTransferred };
                // Alternate streams count in Windows' total; the move counts the files' own bytes.
                (context.progress)(done.min(context.size));
            }
            COPYFILE2_PROGRESS_CONTINUE
        })).unwrap_or(COPYFILE2_PROGRESS_CANCEL)
    }

    // Full verbatim paths, so a folder deeper than 260 characters copies too. The target's
    // folder exists already: copy_tree makes every folder first.
    let verbatim = |path: &Path| -> Option<Vec<u16>> {
        let full = match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) if !path.exists() => fs::canonicalize(parent).ok()?.join(name),
            _ => fs::canonicalize(path).ok()?,
        };
        Some(full.as_os_str().encode_wide().chain([0]).collect())
    };
    if stop.load(Ordering::Acquire) { return Err(CopyError::Stopped); }
    let (Some(from), Some(to)) = (verbatim(source), verbatim(target)) else { return Err(CopyError::Failed) };
    let mut context = Context { stop, progress, size };
    let flags = COPY_FILE_FAIL_IF_EXISTS | if size >= UNBUFFERED_FROM { COPY_FILE_NO_BUFFERING } else { 0 };
    let parameters = COPYFILE2_EXTENDED_PARAMETERS {
        dwSize: std::mem::size_of::<COPYFILE2_EXTENDED_PARAMETERS>() as u32,
        dwCopyFlags: flags,
        pfCancel: std::ptr::null_mut(),
        pProgressRoutine: Some(routine),
        pvCallbackContext: (&mut context as *mut Context).cast(),
    };
    // SAFETY: both paths end in a nul, and `parameters` and `context` outlive the call.
    let result = unsafe { CopyFile2(from.as_ptr(), to.as_ptr(), &parameters) };
    if result >= 0 {
        // Windows keeps the last writes in memory: they reach the disk before the old files go.
        if flush(target).is_err() || fs::metadata(target).map(|meta| meta.len()).ok() != Some(size) {
            crate::failure::warn(Code::MoveCopyFailed, "move: a copied file didn't check out");
            return Err(CopyError::Failed);
        }
        return Ok(());
    }
    // An HRESULT made from a Win32 error keeps that error in its low word.
    let win32 = if (result as u32) >> 16 == 0x8007 { result as u32 & 0xFFFF } else { 0 };
    match win32 {
        ERROR_REQUEST_ABORTED if stop.load(Ordering::Acquire) => Err(CopyError::Stopped),
        ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION => Err(CopyError::InUse),
        ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL => Err(CopyError::NoRoom),
        // Something already has that name: it isn't this copy's, so it is left alone.
        ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS => Err(CopyError::Failed),
        _ => {
            // Some files Windows won't copy its way (encrypted ones onto a drive without EFS, a
            // filter driver that refuses): those go across byte by byte, as before.
            crate::failure::warn(Code::MoveCopyFallback, &format!("move: CopyFile2 refused a file (0x{:08X}), copying it plainly", result as u32));
            if target.exists() && fs::remove_file(target).is_err() { return Err(CopyError::Failed); }
            stream_copy(source, target, size, stop, &mut *context.progress)
        }
    }
}

#[cfg(not(windows))]
fn copy_file(source: &Path, target: &Path, size: u64, stop: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<(), CopyError> {
    stream_copy(source, target, size, stop, progress)
}

/// Writes what Windows holds in memory for `path` to the disk. A read-only copy is made writable
/// for the moment it takes, then read-only again.
#[cfg(windows)]
fn flush(path: &Path) -> std::io::Result<()> {
    match fs::OpenOptions::new().write(true).open(path) {
        Ok(file) => file.sync_all(),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            let mut permissions = fs::metadata(path)?.permissions();
            if !permissions.readonly() { return Err(error); }
            permissions.set_readonly(false);
            fs::set_permissions(path, permissions.clone())?;
            let flushed = fs::OpenOptions::new().write(true).open(path).and_then(|file| file.sync_all());
            permissions.set_readonly(true);
            let restored = fs::set_permissions(path, permissions);
            flushed.and(restored)
        }
        Err(error) => Err(error),
    }
}

/// One file read and written in blocks, synced, with its modified time kept.
fn stream_copy(source: &Path, target: &Path, size: u64, stop: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<(), CopyError> {
    let in_use = |error: std::io::Error| if matches!(error.raw_os_error(), Some(32 | 33)) { CopyError::InUse } else { CopyError::Failed };
    let mut input = fs::File::open(source).map_err(in_use)?;
    let mut output = fs::OpenOptions::new().write(true).create_new(true).open(target).map_err(|_| CopyError::Failed)?;
    let mut buffer = vec![0u8; 4 << 20];
    let mut written = 0u64;
    let result = (|| {
        loop {
            if stop.load(Ordering::Acquire) { return Err(CopyError::Stopped); }
            let read = input.read(&mut buffer).map_err(in_use)?;
            if read == 0 { break; }
            output.write_all(&buffer[..read]).map_err(|error| if error.raw_os_error() == Some(112) { CopyError::NoRoom } else { CopyError::Failed })?;
            written += read as u64;
            progress(written.min(size));
        }
        output.sync_all().map_err(|_| CopyError::Failed)?;
        if written != size { return Err(CopyError::Failed); }
        if let Ok(modified) = input.metadata().and_then(|meta| meta.modified()) { let _ = output.set_modified(modified); }
        Ok(())
    })();
    if result.is_err() {
        drop(output);
        let _ = fs::remove_file(target);
    }
    result
}

/// A rename on the same drive, tried again a few times while another program holds a file.
fn rename_in_place(from: &Path, to: &Path, stop: &AtomicBool, mut report: impl FnMut(MoveStep)) -> Result<(), String> {
    for tries in 0..=IN_USE_TRIES {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            // Windows refuses to rename a folder with a file open inside it as access denied.
            Err(error) if tries < IN_USE_TRIES && matches!(error.raw_os_error(), Some(5 | 32 | 33)) => {
                crate::log::info(&format!("move: a file is in use, trying again ({} of {IN_USE_TRIES})", tries + 1));
                if !wait_in_use(stop, &mut report) { return Err(STOPPED.into()); }
            }
            Err(_) => break,
        }
    }
    crate::failure::warn(Code::MoveFileInUse, "move: the game's folder couldn't be renamed, it stays where it was");
    Err(IN_USE.into())
}

/// Removes the job's cancel flag whichever way the move ends.
struct Job(String);
impl Drop for Job {
    fn drop(&mut self) { JOBS.lock().unwrap().remove(&self.0); }
}

/// A folder a move made at its destination. Unless the move finishes (`keep`), it goes again when
/// dropped, and only while empty: whatever was already there is never touched.
struct Made(Option<PathBuf>);
impl Made {
    fn folder(dir: &Path) -> Result<Self, String> {
        let made = (!dir.exists()).then(|| dir.to_owned());
        fs::create_dir_all(dir).map_err(|_| MOVE_FAILED.to_owned())?;
        Ok(Self(made))
    }
    fn keep(mut self) { self.0 = None; }
}
impl Drop for Made {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() { let _ = fs::remove_dir(dir); }
    }
}

/// Where a game can move to, as the move dialog lists it.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MoveDestination {
    /// What `move_installed_game` is given.
    pub(crate) path: String,
    pub(crate) label: String,
    pub(crate) free_bytes: Option<u64>,
}

/// Drives other than `except`'s, by the name Explorer gives them.
fn other_drives(except: Option<&str>) -> Vec<MoveDestination> {
    drives().into_iter().filter(|drive| volume(Path::new(&drive.root)).as_deref() != except)
        .map(|drive| MoveDestination { path: drive.root, label: drive.name, free_bytes: drive.free_bytes }).collect()
}

/// For a game Aster installed: its store's other install folders, then the other drives.
pub(crate) fn destinations(app: &AppHandle, g: &Game) -> Result<Vec<MoveDestination>, String> {
    let row = row_for(app, g).ok_or(BAD)?;
    let roots = install_roots(app);
    let source = checked_path_any(&roots, g, &row).ok_or(BAD)?;
    let here = volume(&source);
    let mut drives_taken = BTreeSet::new();
    let mut list = Vec::new();
    for root in roots.iter().filter(|root| root.is_dir() && ordinary(root)) {
        let Some(drive) = volume(root) else { continue };
        if Some(&drive) == here.as_ref() || !drives_taken.insert(drive) { continue; }
        list.push(MoveDestination { path: root.to_string_lossy().into_owned(), label: root.to_string_lossy().into_owned(),
            free_bytes: free_bytes(root) });
    }
    list.extend(other_drives(here.as_deref()).into_iter()
        .filter(|drive| volume(Path::new(&drive.path)).is_none_or(|letter| !drives_taken.contains(&letter))));
    Ok(list)
}

/// Moves an installed game into `<destination>\<store>\<id>`.
pub(crate) async fn move_install(app: &AppHandle, g: &Game, destination: &str) -> Result<(), String> {
    let store = provider(g).ok_or(BAD)?;
    // Only this game is reserved (below): another game of the same store may be downloading.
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
        if jobs.contains_key(&g.id) { return Err(GAME_BUSY.into()); }
        let token = Arc::new(AtomicBool::new(false));
        jobs.insert(g.id.clone(), token.clone());
        token
    };
    let _job = Job(g.id.clone());
    let store_folder = root.join(&g.source);
    // A folder made for this move goes again if the move doesn't finish: nothing is left behind.
    let made = Made::folder(&store_folder)?;
    let (from, to, id, events) = (source.clone(), target.clone(), g.id.clone(), app.clone());
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let (files, folders, total) = inventory(&from).ok_or(LINKED)?;
        if !same_volume && free_bytes(&store_folder).is_some_and(|free| !fits(free, total)) { return Err(NO_ROOM.into()); }
        let publish = |step: MoveStep| {
            let _ = events.emit_to("main", "aster:game-move-progress", step.event(&id, total));
        };
        place_files(&from, &store_folder, &to, same_volume, (&files, &folders, total), &stop, &id, publish)?;
        publish(MoveStep::Copied(total));
        Ok(())
    }).await.map_err(|_| MOVE_FAILED.to_owned())??;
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
    made.keep();
    if !same_volume && fs::remove_dir_all(&source).is_err() {
        crate::log::warn(&format!("{}: the moved game's old folder couldn't be removed completely", g.id));
    }
    if store != Store::Amazon { managed_updates::remove_retired(g, &old_base.join(&g.source), &target); }
    // Ubisoft Connect's record follows the game to its new folder.
    if store == Store::Ubisoft { super::ubisoft::moved(app, g, &source, &target).await; }
    update(app, g, true);
    let _ = app.emit("linked-library-refreshed", ());
    crate::log::info(&format!("{}: moved to another folder ({})", g.id, if same_volume { "same drive" } else { "copied" }));
    Ok(())
}

// ---- Games installed by the Epic Games Launcher ---------------------------------------------

const EPIC_UNAVAILABLE: &str = "Only games installed by Aster or by the Epic Games Launcher can be moved";
const EPIC_DOWNLOADING: &str = "Epic Games is downloading a game. Try again when it has finished";
/// Where the launcher puts games, below the drive chosen.
const EPIC_FOLDER: &str = "Epic Games";

/// `value` with the folder `from` at its start replaced by `to`, the way the launcher writes its
/// paths (either slash, any case). None when `value` isn't inside `from`.
fn moved_path(value: &str, from: &Path, to: &Path) -> Option<String> {
    let norm = |text: &str| text.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let from_text = from.to_string_lossy();
    let base = norm(&from_text);
    let value_norm = value.replace('/', "\\");
    if value_norm.len() < base.len() || !value_norm.is_char_boundary(base.len()) { return None; }
    if value_norm[..base.len()].to_lowercase() != base { return None; }
    let rest = &value[base.len()..];
    if !(rest.is_empty() || rest.starts_with('\\') || rest.starts_with('/')) { return None; }
    Some(format!("{}{rest}", to.to_string_lossy().trim_end_matches('\\')))
}

/// The game's `.item` record pointing at `to`: install, manifest and staging folders.
fn moved_item(item: &Value, from: &Path, to: &Path) -> Option<Value> {
    let mut moved = item.clone();
    moved.get("InstallLocation").and_then(Value::as_str).and_then(|path| moved_path(path, from, to))?;
    for key in ["InstallLocation", "ManifestLocation", "StagingLocation"] {
        let Some(path) = item.get(key).and_then(Value::as_str) else { continue };
        if let Some(next) = moved_path(path, from, to) { moved[key] = Value::String(next); }
    }
    Some(moved)
}

/// LauncherInstalled.dat with the game's entry pointing at `to`. None when nothing changes.
fn moved_installed_list(text: &str, app: &str, from: &Path, to: &Path) -> Option<String> {
    let mut list: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let mut changed = false;
    for entry in list.get_mut("InstallationList")?.as_array_mut()? {
        if entry.get("AppName").and_then(Value::as_str) != Some(app) { continue; }
        let Some(next) = entry.get("InstallLocation").and_then(Value::as_str).and_then(|path| moved_path(path, from, to)) else { continue };
        entry["InstallLocation"] = Value::String(next);
        changed = true;
    }
    changed.then(|| serde_json::to_string_pretty(&list).ok()).flatten()
}

/// Write `text` in place of `path` in one step, so the launcher never reads half a file.
fn replace_file(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("aster-new");
    fs::write(&tmp, text).and_then(|_| fs::rename(&tmp, path)).map_err(|_| {
        let _ = fs::remove_file(&tmp);
        MOVE_FAILED.to_owned()
    })
}

/// The launcher, closed for a move and started again, out of sight, once it's over.
#[cfg(windows)]
struct EpicClosed(Option<PathBuf>);

#[cfg(windows)]
impl EpicClosed {
    /// Closes the launcher when it runs: it keeps its records in memory and would write the old
    /// folder back. Refused while it is downloading.
    fn take() -> Result<Self, String> {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let mut sys = System::new();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet));
        let launcher: Vec<_> = sys.processes().values()
            .filter(|p| p.name().eq_ignore_ascii_case("EpicGamesLauncher.exe")).collect();
        if launcher.is_empty() { return Ok(Self(None)); }
        if crate::library::epic_launcher_busy() { return Err(EPIC_DOWNLOADING.into()); }
        let exe = launcher.iter().find_map(|p| p.exe().map(Path::to_path_buf));
        for process in sys.processes().values().filter(|p| ["EpicGamesLauncher.exe", "EpicWebHelper.exe"]
            .iter().any(|name| p.name().eq_ignore_ascii_case(name))) {
            process.kill();
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
            if !sys.processes().values().any(|p| p.name().eq_ignore_ascii_case("EpicGamesLauncher.exe")) { break; }
            if Instant::now() >= deadline { return Err(MOVE_FAILED.into()); }
            std::thread::sleep(Duration::from_millis(250));
        }
        crate::log::info("epic move: the Epic Games Launcher was closed for the move");
        Ok(Self(exe))
    }
}

#[cfg(windows)]
impl Drop for EpicClosed {
    fn drop(&mut self) {
        let Some(exe) = self.0.take() else { return };
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if std::process::Command::new(&exe).arg("-silent").creation_flags(CREATE_NO_WINDOW).spawn().is_err() {
            crate::log::warn("epic move: the Epic Games Launcher didn't start again");
        }
    }
}

/// The drives a game the Epic Games Launcher installed can move to.
pub(crate) fn epic_destinations(g: &Game) -> Result<Vec<MoveDestination>, String> {
    let (_, item) = crate::library::epic_launcher_record(&g.source_id).ok_or(EPIC_UNAVAILABLE)?;
    let source = item.get("InstallLocation").and_then(Value::as_str).map(PathBuf::from).ok_or(EPIC_UNAVAILABLE)?;
    Ok(other_drives(volume(&source).as_deref()))
}

/// Moves a game the classic Epic Games Launcher installed to `<drive>\Epic Games\<folder>`, the
/// way the launcher lays games out: the files first (copied and checked, or renamed on the same
/// drive), then its two records, then the old files go. Any failure, or a cancel, puts the
/// records and files back and leaves nothing at the destination.
#[cfg(windows)]
pub(crate) async fn move_epic_launcher(app: &AppHandle, g: &Game, destination: &str) -> Result<(), String> {
    let (item_path, item) = crate::library::epic_launcher_record(&g.source_id).ok_or(EPIC_UNAVAILABLE)?;
    let source = item.get("InstallLocation").and_then(Value::as_str).map(PathBuf::from).ok_or(EPIC_UNAVAILABLE)?;
    let name = source.file_name().ok_or(EPIC_UNAVAILABLE)?.to_owned();
    let root = checked_root(destination)?;
    let parent = root.join(EPIC_FOLDER);
    let target = parent.join(&name);
    // Inside the game's own folder the new copy would go with the old files.
    if let (Ok(inner), Ok(game)) = (fs::canonicalize(&root), fs::canonicalize(&source)) {
        if inner.starts_with(&game) { return Err(INSIDE.into()); }
    }
    if fs::canonicalize(&parent).ok().is_some_and(|dir| fs::canonicalize(&source).ok().and_then(|s| s.parent().map(Path::to_path_buf)) == Some(dir)) {
        return Err(SAME_FOLDER.into());
    }
    if target.exists() { return Err(TAKEN.into()); }
    let same_volume = volume(&root).is_some_and(|drive| Some(drive) == volume(&source));
    let stop = {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(&g.id) { return Err(GAME_BUSY.into()); }
        let token = Arc::new(AtomicBool::new(false));
        jobs.insert(g.id.clone(), token.clone());
        token
    };
    let _job = Job(g.id.clone());
    let (app_name, id, events) = (g.source_id.clone(), g.id.clone(), app.clone());
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let (files, folders, total) = inventory(&source).ok_or(LINKED)?;
        let closed = EpicClosed::take()?;
        let made = Made::folder(&parent)?;
        if !same_volume && free_bytes(&parent).is_some_and(|free| !fits(free, total)) { return Err(NO_ROOM.into()); }
        if stop.load(Ordering::Acquire) { return Err(STOPPED.into()); }
        let list_path = crate::library::epic_installed_list();
        let list_before = fs::read_to_string(&list_path).ok();
        let item_before = fs::read_to_string(&item_path).map_err(|_| MOVE_FAILED.to_owned())?;
        let publish = |step: MoveStep| {
            let _ = events.emit_to("main", "aster:game-move-progress", step.event(&id, total));
        };
        place_files(&source, &parent, &target, same_volume, (&files, &folders, total), &stop, &id, publish)?;
        let undo_files = || if same_volume { let _ = fs::rename(&target, &source); } else { let _ = fs::remove_dir_all(&target); };
        // The records, both or neither.
        let records = (|| -> Result<(), String> {
            let moved = moved_item(&item, &source, &target).ok_or(MOVE_FAILED)?;
            replace_file(&item_path, &serde_json::to_string_pretty(&moved).map_err(|_| MOVE_FAILED)?)?;
            if let Some(next) = list_before.as_deref().and_then(|text| moved_installed_list(text, &app_name, &source, &target)) {
                replace_file(&list_path, &next)?;
            }
            Ok(())
        })();
        if let Err(error) = records {
            let _ = replace_file(&item_path, &item_before);
            if let Some(text) = &list_before { let _ = replace_file(&list_path, text); }
            undo_files();
            return Err(error);
        }
        made.keep();
        publish(MoveStep::Copied(total));
        if !same_volume && fs::remove_dir_all(&source).is_err() {
            crate::log::warn(&format!("{id}: the moved game's old folder couldn't be removed completely"));
        }
        drop(closed);
        crate::log::info(&format!("{id}: moved to another drive ({})", if same_volume { "same drive" } else { "copied" }));
        Ok(())
    }).await.map_err(|_| MOVE_FAILED.to_owned())?
}

/// The game's files at `target`: renamed on the same drive, otherwise copied into a hidden folder
/// beside it, checked by size and file count, and renamed into place. Nothing is left at the
/// destination when it fails or is canceled.
type Listing<'a> = (&'a [(PathBuf, u64)], &'a [PathBuf], u64);
#[allow(clippy::too_many_arguments)]
fn place_files(source: &Path, parent: &Path, target: &Path, same_volume: bool, (files, folders, total): Listing<'_>,
    stop: &AtomicBool, id: &str, publish: impl Fn(MoveStep),
) -> Result<(), String> {
    if same_volume { return rename_in_place(source, target, stop, &publish); }
    let staging = parent.join(format!(".aster-moving-{}", g_id_file(id)));
    if staging.exists() && fs::remove_dir_all(&staging).is_err() { return Err(MOVE_FAILED.into()); }
    let mut last = Instant::now() - Duration::from_secs(1);
    let copied = copy_tree(source, &staging, folders, files, stop, |step| {
        // Bytes a few times a second; a wait for a file in use at once.
        let due = last.elapsed() >= Duration::from_millis(250);
        if due || !matches!(step, MoveStep::Copied(_)) { last = Instant::now(); publish(step); }
    }).and_then(|_| {
        publish(MoveStep::Checking);
        // Sizes and file count, without reading everything a second time.
        let (copies, _, bytes) = inventory(&staging).ok_or(MOVE_FAILED)?;
        if bytes != total || copies.len() != files.len() { return Err(MOVE_FAILED); }
        fs::rename(&staging, target).map_err(|_| MOVE_FAILED)
    });
    if let Err(error) = copied {
        let _ = fs::remove_dir_all(&staging);
        return Err(error.into());
    }
    Ok(())
}

// ---- GOG Galaxy ----------------------------------------------------------------------------

const GOG_UNAVAILABLE: &str = "Only games installed by Aster, Steam, Epic Games or GOG Galaxy can be moved";
const GOG_PERMISSION_LOST: &str = "Aster no longer has the administrator permission to move GOG games";
const GOG_DOWNLOADING: &str = "GOG Galaxy is downloading a game. Try again when it has finished";
/// Where Galaxy puts games, below the drive chosen.
const GOG_FOLDER: &str = "GOG Games";
const GALAXY_PROGRAMS: &[&str] = &["GalaxyClient.exe", "GalaxyClient Helper.exe", "GOG Galaxy Notifications Renderer.exe"];

/// GOG Galaxy, closed for a move and started again in the tray once it's over. Galaxy keeps its
/// database open and would write the old folder back.
#[cfg(windows)]
struct GalaxyClosed(Option<PathBuf>);

#[cfg(windows)]
impl GalaxyClosed {
    fn take() -> Result<Self, String> {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let galaxy = |name: &std::ffi::OsStr| GALAXY_PROGRAMS.iter().any(|known| name.eq_ignore_ascii_case(known));
        let mut sys = System::new();
        let kind = ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet).with_disk_usage();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
        if !sys.processes().values().any(|p| p.name().eq_ignore_ascii_case("GalaxyClient.exe")) { return Ok(Self(None)); }
        // Galaxy says nothing outside itself about a download; one shows as Galaxy writing to disk.
        std::thread::sleep(Duration::from_secs(2));
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
        let written: u64 = sys.processes().values().filter(|p| galaxy(p.name()) || p.name().eq_ignore_ascii_case("GalaxyCommunication.exe"))
            .map(|p| p.disk_usage().written_bytes).sum();
        if written > 4 << 20 { return Err(GOG_DOWNLOADING.into()); }
        let exe = sys.processes().values().filter(|p| p.name().eq_ignore_ascii_case("GalaxyClient.exe"))
            .find_map(|p| p.exe().map(Path::to_path_buf));
        for process in sys.processes().values().filter(|p| galaxy(p.name())) { process.kill(); }
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
            if !sys.processes().values().any(|p| p.name().eq_ignore_ascii_case("GalaxyClient.exe")) { break; }
            if Instant::now() >= deadline { return Err(MOVE_FAILED.into()); }
            std::thread::sleep(Duration::from_millis(250));
        }
        crate::log::info("gog move: GOG Galaxy was closed for the move");
        Ok(Self(exe))
    }
}

#[cfg(windows)]
impl Drop for GalaxyClosed {
    fn drop(&mut self) {
        let Some(exe) = self.0.take() else { return };
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // The way Windows starts it at sign-in: straight to the tray when Galaxy is set so.
        if std::process::Command::new(&exe).arg("/launchViaAutostart").creation_flags(CREATE_NO_WINDOW).spawn().is_err() {
            crate::log::warn("gog move: GOG Galaxy didn't start again");
        }
    }
}

/// The folder GOG Galaxy installed the game in, and what the move needs to be possible at all:
/// the elevated task for GOG's keys, and the game's own `goggame-<id>.info` in that folder.
#[cfg(windows)]
fn gog_source(g: &Game) -> Result<PathBuf, String> {
    if g.managed_install || !crate::gog_move::valid_id(&g.source_id) { return Err(GOG_UNAVAILABLE.into()); }
    match crate::gog_move::availability() {
        crate::gog_move::Availability::Never => return Err(GOG_UNAVAILABLE.into()),
        // The frontend shows this one on the item instead of hiding it (GameQuickMenu.tsx).
        crate::gog_move::Availability::Lost => return Err(GOG_PERMISSION_LOST.into()),
        crate::gog_move::Availability::Ready => {}
    }
    let source = crate::library::gog_install_path(&g.source_id).ok_or(GOG_UNAVAILABLE)?;
    if !crate::gog_move::plain_folder(&source) || !source.join(format!("goggame-{}.info", g.source_id)).is_file() {
        return Err(GOG_UNAVAILABLE.into());
    }
    Ok(source)
}

/// The drives a game GOG Galaxy installed can move to. An error hides the option.
#[cfg(windows)]
pub(crate) fn gog_destinations(g: &Game) -> Result<Vec<MoveDestination>, String> {
    let source = gog_source(g)?;
    Ok(other_drives(volume(&source).as_deref()))
}

/// Moves a game GOG Galaxy installed to `<drive>\GOG Games\<folder>`: the files, then GOG's keys
/// (through the elevated task) and Galaxy's database, then the old files go. Any failure, or a
/// cancel, puts everything back and leaves nothing at the destination.
#[cfg(windows)]
pub(crate) async fn move_gog_galaxy(app: &AppHandle, g: &Game, destination: &str) -> Result<(), String> {
    let source = gog_source(g)?;
    let name = source.file_name().ok_or(GOG_UNAVAILABLE)?.to_owned();
    let root = checked_root(destination)?;
    let parent = root.join(GOG_FOLDER);
    let target = parent.join(&name);
    // Inside the game's own folder the new copy would go with the old files.
    if let (Ok(inner), Ok(game)) = (fs::canonicalize(&root), fs::canonicalize(&source)) {
        if inner.starts_with(&game) { return Err(INSIDE.into()); }
    }
    if fs::canonicalize(&parent).ok().is_some_and(|dir| fs::canonicalize(&source).ok().and_then(|s| s.parent().map(Path::to_path_buf)) == Some(dir)) {
        return Err(SAME_FOLDER.into());
    }
    if target.exists() { return Err(TAKEN.into()); }
    let same_volume = volume(&root).is_some_and(|drive| Some(drive) == volume(&source));
    let stop = {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(&g.id) { return Err(GAME_BUSY.into()); }
        let token = Arc::new(AtomicBool::new(false));
        jobs.insert(g.id.clone(), token.clone());
        token
    };
    let _job = Job(g.id.clone());
    let (product, id, events) = (g.source_id.clone(), g.id.clone(), app.clone());
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let (files, folders, total) = inventory(&source).ok_or(LINKED)?;
        let closed = GalaxyClosed::take()?;
        let made = Made::folder(&parent)?;
        if !same_volume && free_bytes(&parent).is_some_and(|free| !fits(free, total)) { return Err(NO_ROOM.into()); }
        if stop.load(Ordering::Acquire) { return Err(STOPPED.into()); }
        let publish = |step: MoveStep| {
            let _ = events.emit_to("main", "aster:game-move-progress", step.event(&id, total));
        };
        place_files(&source, &parent, &target, same_volume, (&files, &folders, total), &stop, &id, publish)?;
        let undo_files = || if same_volume { let _ = fs::rename(&target, &source); } else { let _ = fs::remove_dir_all(&target); };
        // The keys, then the database; both or neither.
        if crate::gog_move::point_keys(&product, &source, &target).is_err() {
            undo_files();
            return Err(MOVE_FAILED.into());
        }
        let database = crate::gog_move::galaxy_database();
        if crate::gog_move::rewrite_database(&database, &source, &target).is_err() {
            undo_files();
            if crate::gog_move::point_keys(&product, &target, &source).is_err() {
                crate::log::warn(&format!("{id}: GOG's keys couldn't be put back after a failed move"));
            }
            return Err(MOVE_FAILED.into());
        }
        made.keep();
        publish(MoveStep::Copied(total));
        if !same_volume && fs::remove_dir_all(&source).is_err() {
            crate::log::warn(&format!("{id}: the moved game's old folder couldn't be removed completely"));
        }
        drop(closed);
        crate::log::info(&format!("{id}: moved ({})", if same_volume { "same drive" } else { "copied" }));
        Ok(())
    }).await.map_err(|_| MOVE_FAILED.to_owned())?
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
        copy_tree(&from, &to, &folders, &files, &AtomicBool::new(false), |step| if let MoveStep::Copied(copied) = step { seen = copied }).unwrap();
        assert_eq!(seen, 9006);
        assert_eq!(fs::read(to.join("data/sub/level.pak")).unwrap().len(), 9000);
        assert!(to.join("empty").is_dir());
        assert_eq!(inventory(&to).unwrap().2, total);
        let stopped = base.join("stopped");
        assert_eq!(copy_tree(&from, &stopped, &folders, &files, &AtomicBool::new(true), |_| {}), Err(STOPPED));
        fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[allow(clippy::permissions_set_readonly_false)]
    fn a_file_copy_keeps_its_attributes_counts_its_bytes_and_leaves_nothing_when_canceled() {
        let base = std::env::temp_dir().join(format!("aster-move-file-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let big = base.join("big.pak");
        let size = 24u64 << 20;
        fs::write(&big, vec![3u8; size as usize]).unwrap();
        // Canceled from inside the progress callback, after the first chunk: nothing stays behind.
        let stop = AtomicBool::new(false);
        let mut reported = Vec::new();
        let canceled = copy_file(&big, &base.join("canceled.pak"), size, &stop, &mut |done| {
            reported.push(done);
            stop.store(true, Ordering::Release);
        });
        assert_eq!(canceled, Err(CopyError::Stopped));
        assert!(!base.join("canceled.pak").exists());
        assert!(reported.iter().all(|done| *done <= size));
        // A read-only file copies whole and stays read-only.
        let small = base.join("small.cfg");
        fs::write(&small, b"fullscreen=1").unwrap();
        let mut permissions = fs::metadata(&small).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&small, permissions).unwrap();
        let mut last = 0;
        copy_file(&small, &base.join("copy.cfg"), 12, &AtomicBool::new(false), &mut |done| last = done).unwrap();
        assert_eq!(fs::read(base.join("copy.cfg")).unwrap(), b"fullscreen=1");
        assert!(fs::metadata(base.join("copy.cfg")).unwrap().permissions().readonly());
        assert!(last <= 12);
        assert_eq!(copy_file(&small, &base.join("copy.cfg"), 12, &AtomicBool::new(false), &mut |_| {}), Err(CopyError::Failed), "never over a file");
        for file in [&small, &base.join("copy.cfg")] {
            let mut permissions = fs::metadata(file).unwrap().permissions();
            permissions.set_readonly(false);
            fs::set_permissions(file, permissions).unwrap();
        }
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_wait_for_a_file_in_use_shows_its_countdown_and_ends_on_cancel() {
        let stop = AtomicBool::new(true);
        let mut steps = Vec::new();
        assert!(!wait_in_use(&stop, &mut |step| steps.push(step)));
        assert!(matches!(steps.as_slice(), [MoveStep::InUse(at)] if *at > unix_ms()));
        let event = serde_json::to_value(MoveStep::InUse(7).event("epic:x", 10)).unwrap();
        assert_eq!((event["phase"].as_str(), event["retryAt"].as_u64()), (Some("fileInUse"), Some(7)));
        let plain = serde_json::to_value(MoveStep::Copied(4).event("epic:x", 10)).unwrap();
        assert!(plain.get("phase").is_none() && plain["copied"] == 4);
        assert_eq!(MoveStep::Checking.event("epic:x", 10).phase, Some("verifying"));
    }

    #[test]
    fn epic_records_follow_the_game_and_nothing_else() {
        let (from, to) = (Path::new(r"C:\Program Files\Epic Games\Hades"), Path::new(r"D:\Epic Games\Hades"));
        assert_eq!(moved_path(r"C:\Program Files\Epic Games\Hades", from, to).as_deref(), Some(r"D:\Epic Games\Hades"));
        assert_eq!(moved_path(r"c:/program files/epic games/Hades/.egstore", from, to).as_deref(), Some(r"D:\Epic Games\Hades/.egstore"));
        assert_eq!(moved_path(r"C:\Program Files\Epic Games\HadesII", from, to), None, "a sibling folder is another game");
        assert_eq!(moved_path(r"E:\Other", from, to), None);
        let item = serde_json::json!({ "AppName": "Min", "InstallLocation": r"C:\Program Files\Epic Games\Hades",
            "ManifestLocation": r"C:\Program Files\Epic Games\Hades/.egstore", "StagingLocation": r"C:\Program Files\Epic Games\Hades/.egstore/bps",
            "InstallSize": 10 });
        let moved = moved_item(&item, from, to).unwrap();
        assert_eq!(moved["InstallLocation"], r"D:\Epic Games\Hades");
        assert_eq!(moved["ManifestLocation"], r"D:\Epic Games\Hades/.egstore");
        assert_eq!(moved["StagingLocation"], r"D:\Epic Games\Hades/.egstore/bps");
        assert_eq!(moved["InstallSize"], 10);
        let list = serde_json::json!({ "InstallationList": [
            { "AppName": "Min", "InstallLocation": r"C:\Program Files\Epic Games\Hades" },
            { "AppName": "Other", "InstallLocation": r"C:\Program Files\Epic Games\Other" } ] }).to_string();
        let next: Value = serde_json::from_str(&moved_installed_list(&list, "Min", from, to).unwrap()).unwrap();
        assert_eq!(next["InstallationList"][0]["InstallLocation"], r"D:\Epic Games\Hades");
        assert_eq!(next["InstallationList"][1]["InstallLocation"], r"C:\Program Files\Epic Games\Other");
        assert!(moved_installed_list(&list, "Missing", from, to).is_none());
    }

    #[test]
    fn a_folder_made_for_a_move_goes_unless_kept_and_never_with_files_in_it() {
        let base = std::env::temp_dir().join(format!("aster-move-made-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        drop(Made::folder(&base.join("new")).unwrap());
        assert!(!base.join("new").exists());
        fs::create_dir_all(base.join("there")).unwrap();
        fs::write(base.join("there").join("keep.txt"), b"x").unwrap();
        drop(Made::folder(&base.join("there")).unwrap());
        assert!(base.join("there").join("keep.txt").exists(), "an existing folder is never touched");
        Made::folder(&base.join("kept")).unwrap().keep();
        assert!(base.join("kept").is_dir());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn game_ids_become_plain_file_names() {
        assert_eq!(g_id_file("gog:1207664643"), "gog_1207664643");
        assert_eq!(g_id_file("epic:Fortnite/../x"), "epic_Fortnite____x");
    }
}
