//! The local side of cloud saves: what a save folder holds, whether it changed since the last
//! sync, and a copy of it kept aside before anything from the cloud is written over it.
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Copies kept per game; the oldest goes when a new one is made.
const KEPT_BACKUPS: usize = 5;
/// A save folder bigger than this isn't a save folder.
const MAX_FILES: usize = 20_000;

/// A file of a save folder: its path inside it, size and modification time (Unix seconds).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SaveFile {
    pub path: String,
    pub bytes: u64,
    pub modified: i64,
}

/// Every file under `root`, with forward slashes, sorted. Links and junctions are not followed
/// (a save folder never needs them, and following one could copy another folder's files).
pub(crate) fn list(root: &Path) -> io::Result<Vec<SaveFile>> {
    let mut files = Vec::new();
    if !root.exists() { return Ok(files); }
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        for entry in fs::read_dir(root.join(&relative))? {
            let entry = entry?;
            let meta = fs::symlink_metadata(entry.path())?;
            if crate::replaced_media::reparse_point(&meta) { continue; }
            // Aster's own temporary and rollback files (".aster-download-….tmp", ".aster-save-….partial")
            // are never saves: left behind by a crash, they must not reach the cloud.
            if entry.file_name().to_string_lossy().starts_with(".aster-") { continue; }
            let inner = relative.join(entry.file_name());
            if meta.is_dir() {
                pending.push(inner);
            } else if meta.is_file() {
                if files.len() >= MAX_FILES { return Err(io::Error::other("too many files for a save folder")); }
                let modified = meta.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
                let path = inner.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
                files.push(SaveFile { path, bytes: meta.len(), modified });
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// One value for the folder's state: the same files, sizes and times give the same text.
pub(crate) fn fingerprint(files: &[SaveFile]) -> String {
    let mut hash = Sha256::new();
    for file in files {
        hash.update(file.path.as_bytes());
        hash.update([0]);
        hash.update(file.bytes.to_le_bytes());
        hash.update(file.modified.to_le_bytes());
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// What Aster remembers of each game's last sync, in `Data\cloud_saves.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Synced {
    /// The local folder's fingerprint right after the last sync.
    pub local: String,
    /// The cloud's own marker of its state after the last sync (newest change time, or a manifest id).
    pub cloud: String,
    pub at: i64,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct State(pub BTreeMap<String, Synced>);

impl State {
    pub fn try_read(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(data) => Ok(Self(serde_json::from_slice(&data)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn read(path: &Path) -> Self {
        Self::try_read(path).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let temp = path.with_extension("json.tmp");
        fs::write(&temp, serde_json::to_vec_pretty(&self.0)?)?;
        fs::rename(temp, path)
    }
}

/// What to do with a game's saves, from what changed on each side since the last sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Nothing,
    /// Only the cloud changed: its files replace the local ones (after a backup).
    Download,
    /// Only this PC changed: its files go to the cloud.
    Upload,
    /// Both changed: Aster keeps this PC's files and doesn't upload; the player decides.
    Conflict,
}

/// `last` is None before the first sync of a game: then the cloud wins only when this PC has no
/// saves at all, and this PC's saves go up only when the cloud has none.
pub(crate) fn direction(last: Option<&Synced>, local: &str, local_empty: bool, cloud: &str, cloud_empty: bool) -> Direction {
    match last {
        None => match (local_empty, cloud_empty) {
            (true, true) => Direction::Nothing,
            (true, false) => Direction::Download,
            (false, true) => Direction::Upload,
            (false, false) => Direction::Conflict,
        },
        Some(last) => match (last.local != local, last.cloud != cloud) {
            (false, false) => Direction::Nothing,
            (false, true) => Direction::Download,
            (true, false) => Direction::Upload,
            (true, true) => Direction::Conflict,
        },
    }
}

/// Copies `root` to `<backups>\<game>\<unix time>` before the cloud's files are written over it,
/// and keeps only the newest copies. Returns where the copy is.
pub(crate) fn back_up(root: &Path, backups: &Path, game: &str, at: i64) -> io::Result<Option<PathBuf>> {
    let files = list(root)?;
    back_up_files(root, backups, game, at, &files)
}

/// Backs up the selected cloud-save inventory, without copying unrelated files in the folder.
pub(crate) fn back_up_files(root: &Path, backups: &Path, game: &str, at: i64, files: &[SaveFile]) -> io::Result<Option<PathBuf>> {
    if files.is_empty() { return Ok(None); }
    let folder = backups.join(file_name(game));
    let target = folder.join(at.to_string());
    let staging = folder.join(format!(".{at}.partial"));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;
    for file in files {
        let to = staging.join(&file.path);
        if let Some(parent) = to.parent() { fs::create_dir_all(parent)?; }
        fs::copy(root.join(&file.path), &to)?;
    }
    if target.exists() { fs::remove_dir_all(&target)?; }
    fs::rename(&staging, &target)?;
    let mut copies: Vec<(i64, PathBuf)> = fs::read_dir(&folder)?.flatten()
        .filter_map(|entry| Some((entry.file_name().to_str()?.parse().ok()?, entry.path()))).collect();
    copies.sort();
    while copies.len() > KEPT_BACKUPS {
        let (_, oldest) = copies.remove(0);
        let _ = fs::remove_dir_all(oldest);
    }
    Ok(Some(target))
}

/// Copies the save the player chose to write over to `<backups>\<game>\<side>-<unix time>`. Unlike
/// `back_up_files`, Aster never removes these: the player can put them back by hand. Returns where it is.
pub(crate) fn keep_aside(root: &Path, backups: &Path, game: &str, side: &str, at: i64, files: &[SaveFile]) -> io::Result<Option<PathBuf>> {
    if files.is_empty() { return Ok(None); }
    let folder = backups.join(file_name(game));
    let mut target = folder.join(format!("{side}-{at}"));
    let mut n = 1;
    while target.exists() { target = folder.join(format!("{side}-{at}-{n}")); n += 1; }
    let staging = folder.join(format!(".{side}-{at}.partial"));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;
    for file in files {
        let relative = safe_relative(&file.path).ok_or_else(|| io::Error::other("unsafe save path"))?;
        let to = staging.join(&relative);
        if let Some(parent) = to.parent() { fs::create_dir_all(parent)?; }
        fs::copy(root.join(&relative), &to)?;
    }
    fs::rename(&staging, &target)?;
    Ok(Some(target))
}

/// Size, newest change and number of a save folder's files, for the player's choice.
pub(crate) fn summary(files: &[SaveFile]) -> (u64, Option<i64>, usize) {
    (files.iter().map(|file| file.bytes).sum(), files.iter().map(|file| file.modified).filter(|&time| time > 0).max(), files.len())
}

/// A game id as a folder name.
fn file_name(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// A relative path from a store, made safe to join to a save folder: plain names only.
pub(crate) fn safe_relative(path: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.split(['/', '\\']) {
        if part.is_empty() || part == "." { continue; }
        if part == ".." || part.contains(':') || part.ends_with(['.', ' ']) { return None; }
        let upper = part.split('.').next().unwrap_or_default().to_ascii_uppercase();
        if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") || (upper.len() == 4 && (upper.starts_with("COM") || upper.starts_with("LPT")) && upper.as_bytes()[3].is_ascii_digit()) {
            return None;
        }
        out.push(part);
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_follows_what_changed_and_never_overwrites_both() {
        let last = Synced { local: "a".into(), cloud: "x".into(), at: 1 };
        assert_eq!(direction(Some(&last), "a", false, "x", false), Direction::Nothing);
        assert_eq!(direction(Some(&last), "a", false, "y", false), Direction::Download);
        assert_eq!(direction(Some(&last), "b", false, "x", false), Direction::Upload);
        assert_eq!(direction(Some(&last), "b", false, "y", false), Direction::Conflict);
        assert_eq!(direction(None, "", true, "y", false), Direction::Download);
        assert_eq!(direction(None, "b", false, "", true), Direction::Upload);
        assert_eq!(direction(None, "b", false, "y", false), Direction::Conflict);
        assert_eq!(direction(None, "", true, "", true), Direction::Nothing);
    }

    #[test]
    fn store_paths_stay_inside_the_save_folder() {
        assert_eq!(safe_relative("Saves/slot1.sav"), Some(PathBuf::from("Saves").join("slot1.sav")));
        assert_eq!(safe_relative("a\\b"), Some(PathBuf::from("a").join("b")));
        for bad in ["../x", "C:/x", "a/../../b", "con.txt", "dir/file.", "", "COM1"] {
            assert_eq!(safe_relative(bad), None, "{bad}");
        }
    }

    #[test]
    fn backups_copy_the_folder_and_keep_the_newest_five() {
        let base = std::env::temp_dir().join(format!("aster-saves-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let saves = base.join("saves");
        fs::create_dir_all(saves.join("slots")).unwrap();
        fs::write(saves.join("slots/one.sav"), b"one").unwrap();
        let files = list(&saves).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "slots/one.sav");
        let backups = base.join("backups");
        for at in 1..=7 { back_up(&saves, &backups, "epic:Game", at).unwrap(); }
        let kept: Vec<_> = fs::read_dir(backups.join("epic_Game")).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        assert_eq!(kept.len(), 5);
        assert!(!kept.contains(&"1".to_string()) && kept.contains(&"7".to_string()));
        assert_eq!(fs::read(backups.join("epic_Game/7/slots/one.sav")).unwrap(), b"one");
        assert_eq!(fingerprint(&files), fingerprint(&list(&saves).unwrap()));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn copies_kept_for_a_choice_are_never_pruned() {
        let base = std::env::temp_dir().join(format!("aster-saves-kept-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let saves = base.join("saves");
        fs::create_dir_all(&saves).unwrap();
        fs::write(saves.join("slot.sav"), b"mine").unwrap();
        let files = list(&saves).unwrap();
        let backups = base.join("backups");
        let first = keep_aside(&saves, &backups, "epic:Game", "local", 9, &files).unwrap().unwrap();
        let second = keep_aside(&saves, &backups, "epic:Game", "local", 9, &files).unwrap().unwrap();
        assert_ne!(first, second);
        for at in 1..=7 { back_up(&saves, &backups, "epic:Game", at).unwrap(); }
        assert_eq!(fs::read(first.join("slot.sav")).unwrap(), b"mine");
        assert!(second.join("slot.sav").is_file());
        let (bytes, _, count) = summary(&files);
        assert_eq!((bytes, count), (4, 1));
        fs::remove_dir_all(&base).unwrap();
    }
}
