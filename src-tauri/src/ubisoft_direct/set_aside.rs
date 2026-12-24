//! Files an update or a repair replaces, kept until the whole change is in place.
//!
//! An update is written into the game's own folder. Every file it replaces is first renamed to
//! `<name>.aster-old` and stays there until every file of the new build is written and checked;
//! only then do the old copies go, all together. If the update fails, is canceled, or Aster
//! closes halfway, the old copies go back and the game is the build it was.
//!
//! `.aster-update` in the game's folder says such a change is under way. It lists the files the
//! change created that the old build didn't have (they go on a roll back) and ends with `done`
//! once the new build is complete: from then on an interrupted clean-up is finished, never
//! undone. A folder without that file is left alone, so the part files of a first download that
//! was paused are never mistaken for an update's.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::manifest;

pub(crate) const JOURNAL: &str = ".aster-update";
pub(crate) const OLD: &str = ".aster-old";
pub(crate) const PART: &str = ".aster-part";
const CREATED: &str = "new ";
const DONE: &str = "done";

/// What `recover` found in a game's folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recovered {
    /// No change was under way.
    Nothing,
    /// A change that never finished was undone: the game is the build it was.
    RolledBack,
    /// A finished change still had old copies lying around: they are gone now.
    Finished,
}

/// Whether a change is under way (or was interrupted) in this folder.
pub(crate) fn pending(dir: &Path) -> bool {
    dir.join(JOURNAL).is_file()
}

fn append(dir: &Path, line: &str, durable: bool) -> io::Result<()> {
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(JOURNAL))?;
    file.write_all(line.as_bytes())?;
    file.write_all(b"\n")?;
    if durable { file.sync_all()?; }
    Ok(())
}

/// Marks the folder as being changed. Called before the first file is set aside or created.
pub(crate) fn begin(dir: &Path) -> io::Result<()> {
    if pending(dir) { return Ok(()); }
    std::fs::OpenOptions::new().create(true).append(true).open(dir.join(JOURNAL))?.sync_all()
}

/// Sets `path` aside as `<path>.aster-old`. A copy already set aside is the older one, the one
/// to keep: it is never replaced.
pub(crate) fn set_aside(dir: &Path, path: &Path) -> io::Result<()> {
    begin(dir)?;
    let old = manifest::sidecar_path(path, OLD);
    if old.exists() { return Ok(()); }
    patiently(|| std::fs::rename(path, &old))
}

/// Notes a file the change is about to create where the old build had none, by its name inside
/// the folder, so a roll back removes it.
pub(crate) fn note_created(dir: &Path, name: &str) -> io::Result<()> {
    if name.contains(['\n', '\r']) { return Ok(()); }
    append(dir, &format!("{CREATED}{name}"), false)
}

/// The new build is complete: the old copies go. An error means the change was not confirmed
/// and can still be rolled back; once confirmed, a copy that can't be removed right now (a file
/// in use) is removed by the next `recover`.
pub(crate) fn commit(dir: &Path) -> io::Result<()> {
    if !pending(dir) { return Ok(()); }
    append(dir, DONE, true)?;
    let _ = clean(dir);
    Ok(())
}

/// Undoes a change that didn't finish: created files and part files go, every file set aside
/// comes back over whatever took its place. A change already confirmed is finished instead.
pub(crate) fn roll_back(dir: &Path) -> io::Result<()> {
    recover(dir).map(|_| ())
}

/// Leaves the folder as one whole build: the old one if the change never finished, the new one
/// if it did. Safe to call again after a failure; does nothing in a folder with no change.
pub(crate) fn recover(dir: &Path) -> io::Result<Recovered> {
    let Ok(journal) = std::fs::read_to_string(dir.join(JOURNAL)) else {
        return if pending(dir) { Err(io::Error::other("unreadable update journal")) } else { Ok(Recovered::Nothing) };
    };
    if journal.lines().any(|line| line == DONE) {
        clean(dir)?;
        return Ok(Recovered::Finished);
    }
    let mut failed = None;
    let mut keep = |result: io::Result<()>| if let Err(error) = result { failed.get_or_insert(error); };
    for name in journal.lines().filter_map(|line| line.strip_prefix(CREATED)) {
        let Ok(path) = manifest::safe_install_path(dir, name) else { continue };
        // Never a file that has an older copy: that one is replaced below, not just removed.
        if path.is_file() && !manifest::sidecar_path(&path, OLD).exists() {
            keep(patiently(|| std::fs::remove_file(&path)));
        }
    }
    for path in files(dir) {
        let Some(name) = path.file_name().map(|name| name.to_string_lossy().into_owned()) else { continue };
        if name.ends_with(PART) {
            keep(patiently(|| std::fs::remove_file(&path)));
        } else if let Some(original) = name.strip_suffix(OLD) {
            let target = path.with_file_name(original);
            keep(patiently(|| {
                if target.is_file() { std::fs::remove_file(&target)?; }
                std::fs::rename(&path, &target)
            }));
        }
    }
    if let Some(error) = failed { return Err(error); }
    std::fs::remove_file(dir.join(JOURNAL))?;
    Ok(Recovered::RolledBack)
}

/// Removes every old copy, then the journal.
fn clean(dir: &Path) -> io::Result<()> {
    let mut failed = None;
    for path in files(dir) {
        if path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(OLD)) {
            if let Err(error) = patiently(|| std::fs::remove_file(&path)) { failed.get_or_insert(error); }
        }
    }
    if let Some(error) = failed { return Err(error); }
    std::fs::remove_file(dir.join(JOURNAL))
}

/// Every file under `dir`, never following a link or junction out of it.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_owned()];
    while let Some(next) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if crate::replaced_media::reparse_point(&meta) { continue; }
            if meta.is_dir() { pending.push(path); } else { found.push(path); }
        }
    }
    found
}

/// Windows keeps a file busy for a moment after it's closed (an antivirus reading it).
fn patiently(mut job: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let mut last = Ok(());
    for attempt in 0..5u64 {
        if attempt > 0 { std::thread::sleep(std::time::Duration::from_millis(120 * attempt)); }
        last = job();
        if last.is_ok() { break; }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn folder(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("aster-ubi-set-aside-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("data")).unwrap();
        root
    }

    /// A game of four files halfway through an update: `a` replaced, `b` set aside with its new
    /// copy still a part file, `c` new in this build, `d` untouched.
    fn halfway(root: &Path) {
        for (name, text) in [("data/a.pak", "old a"), ("data/b.pak", "old b"), ("d.exe", "same d")] {
            fs::write(root.join(name), text).unwrap();
        }
        begin(root).unwrap();
        set_aside(root, &root.join("data/a.pak")).unwrap();
        fs::write(root.join("data/a.pak"), "new a").unwrap();
        set_aside(root, &root.join("data/b.pak")).unwrap();
        fs::write(root.join("data/b.pak.aster-part"), "half of new b").unwrap();
        note_created(root, "data\\c.pak").unwrap();
        fs::write(root.join("data/c.pak"), "new c").unwrap();
    }

    #[test]
    fn a_stopped_update_leaves_the_old_build_whole() {
        let root = folder("stopped");
        halfway(&root);
        assert!(pending(&root));
        assert_eq!(recover(&root).unwrap(), Recovered::RolledBack);
        assert_eq!(fs::read_to_string(root.join("data/a.pak")).unwrap(), "old a");
        assert_eq!(fs::read_to_string(root.join("data/b.pak")).unwrap(), "old b");
        assert_eq!(fs::read_to_string(root.join("d.exe")).unwrap(), "same d");
        assert!(!root.join("data/c.pak").exists(), "a file only the new build has goes");
        let left: Vec<_> = files(&root).into_iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert!(left.iter().all(|name| !name.ends_with(OLD) && !name.ends_with(PART) && name != JOURNAL), "{left:?}");
        assert_eq!(recover(&root).unwrap(), Recovered::Nothing);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_finished_update_drops_the_old_copies_together() {
        let root = folder("finished");
        halfway(&root);
        fs::rename(root.join("data/b.pak.aster-part"), root.join("data/b.pak")).unwrap();
        assert!(root.join("data/a.pak.aster-old").is_file(), "old copies stay until the end");
        commit(&root).unwrap();
        assert_eq!(fs::read_to_string(root.join("data/a.pak")).unwrap(), "new a");
        assert_eq!(fs::read_to_string(root.join("data/b.pak")).unwrap(), "half of new b");
        assert_eq!(fs::read_to_string(root.join("data/c.pak")).unwrap(), "new c");
        assert!(!root.join("data/a.pak.aster-old").exists() && !root.join("data/b.pak.aster-old").exists());
        assert!(!pending(&root));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_confirmed_update_interrupted_while_cleaning_is_finished_not_undone() {
        let root = folder("confirmed");
        halfway(&root);
        fs::rename(root.join("data/b.pak.aster-part"), root.join("data/b.pak")).unwrap();
        // Confirmed, one old copy already removed, then Aster closed.
        append(&root, DONE, true).unwrap();
        fs::remove_file(root.join("data/a.pak.aster-old")).unwrap();
        assert_eq!(recover(&root).unwrap(), Recovered::Finished);
        assert_eq!(fs::read_to_string(root.join("data/a.pak")).unwrap(), "new a");
        assert_eq!(fs::read_to_string(root.join("data/b.pak")).unwrap(), "half of new b");
        assert!(!root.join("data/b.pak.aster-old").exists() && !pending(&root));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_paused_first_download_is_left_alone() {
        let root = folder("first");
        fs::write(root.join("data/a.pak"), "done a").unwrap();
        fs::write(root.join("data/b.pak.aster-part"), "half b").unwrap();
        assert_eq!(recover(&root).unwrap(), Recovered::Nothing);
        roll_back(&root).unwrap();
        assert_eq!(fs::read_to_string(root.join("data/b.pak.aster-part")).unwrap(), "half b");
        assert_eq!(fs::read_to_string(root.join("data/a.pak")).unwrap(), "done a");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_first_copy_set_aside_is_the_one_kept() {
        let root = folder("twice");
        fs::write(root.join("d.exe"), "old d").unwrap();
        set_aside(&root, &root.join("d.exe")).unwrap();
        fs::write(root.join("d.exe"), "half-new d").unwrap();
        set_aside(&root, &root.join("d.exe")).unwrap();
        assert_eq!(fs::read_to_string(root.join("d.exe.aster-old")).unwrap(), "old d");
        roll_back(&root).unwrap();
        assert_eq!(fs::read_to_string(root.join("d.exe")).unwrap(), "old d");
        fs::remove_dir_all(&root).unwrap();
    }
}
