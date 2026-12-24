//! A new Steam library on a drive that has none, the way Steam's Settings › Storage › «Add drive»
//! makes one: a `SteamLibrary` folder with `steamapps` and its own `libraryfolder.vdf`, and an
//! entry in Steam's `libraryfolders.vdf`. The entry is written only while Steam is closed, since
//! a running Steam writes its own copy back. Until the move it serves finishes, everything made
//! here goes again, and Steam's files get back exactly the text they had.
use std::path::{Path, PathBuf};

/// The folder name Steam proposes for a new library.
pub(crate) const FOLDER: &str = "SteamLibrary";

/// `<drive>\SteamLibrary`, when it can become a new library: missing, or an empty folder.
pub(crate) fn candidate(drive_root: &Path) -> Option<PathBuf> {
    let folder = drive_root.join(FOLDER);
    match std::fs::read_dir(&folder) {
        Ok(mut entries) => entries.next().is_none().then_some(folder),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(folder),
        Err(_) => None,
    }
}

/// Whether `target` is a folder `candidate` would offer: named SteamLibrary, right below a drive.
pub(crate) fn creatable(target: &Path) -> bool {
    let named = target.file_name().is_some_and(|name| name.eq_ignore_ascii_case(FOLDER));
    let on_a_drive = target.parent().is_some_and(|parent| parent.parent().is_none() && parent.is_dir());
    named && on_a_drive && target.parent().and_then(candidate).is_some()
}

/// The path the way Steam writes it in its VDF files.
fn quoted(path: &Path) -> String {
    path.to_string_lossy().trim_end_matches('\\').replace('\\', "\\\\").replace('"', "\\\"")
}

fn same_path(a: &str, b: &str) -> bool {
    let norm = |text: &str| text.replace("\\\\", "\\").replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

/// Steam's libraryfolders.vdf with one more library, numbered after the highest entry. None when
/// the text isn't a library list, or already names this folder.
pub(crate) fn with_library(text: &str, library: &Path, content_id: u64) -> Option<String> {
    let document = crate::vdf::parse(text.trim_start_matches('\u{feff}'));
    let list = document.get("libraryfolders")?;
    let wanted = library.to_string_lossy().into_owned();
    let mut next = 0u32;
    for (key, entry) in list.entries() {
        if let Ok(index) = key.parse::<u32>() { next = next.max(index + 1); }
        if entry.str("path").is_some_and(|path| same_path(path, &wanted)) { return None; }
    }
    let close = text.rfind('}')?;
    let entry = format!(
        "\t\"{next}\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t\t\"label\"\t\t\"\"\n\t\t\"contentid\"\t\t\"{content_id}\"\n\t\t\"totalsize\"\t\t\"0\"\n\t\t\"update_clean_bytes_tally\"\t\t\"0\"\n\t\t\"time_last_update_verified\"\t\t\"0\"\n\t\t\"apps\"\n\t\t{{\n\t\t}}\n\t}}\n",
        quoted(library));
    let head = text[..close].trim_end_matches(['\t', ' ']);
    let head = if head.ends_with('\n') { head.to_owned() } else { format!("{head}\n") };
    Some(format!("{head}{entry}{}", &text[close..]))
}

fn content_id() -> u64 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    // Steam's own ids are large positive numbers; any unique one does.
    (nanos ^ (u64::from(std::process::id()) << 32)) & 0x7fff_ffff_ffff_ffff
}

/// Write `text` in place of `path` in one step.
fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    let temp = path.with_extension("vdf.aster-new");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path).inspect_err(|_| { let _ = std::fs::remove_file(&temp); })
}

/// A library being made for one move. Dropped without `keep`, it leaves nothing behind.
pub(crate) struct NewLibrary {
    root: PathBuf,
    made_root: bool,
    content_id: u64,
    /// Steam's library lists as they were, to put back.
    registered: Vec<(PathBuf, String)>,
    kept: bool,
}

impl NewLibrary {
    /// The folders, safe while Steam runs: Steam ignores a library it doesn't list.
    pub(crate) fn prepare(root: &Path) -> std::io::Result<Self> {
        let made_root = !root.exists();
        std::fs::create_dir_all(root.join("steamapps"))?;
        let content_id = content_id();
        // From here a failure drops the value, which removes what was made.
        let library = Self { root: root.to_owned(), made_root, content_id, registered: Vec::new(), kept: false };
        std::fs::write(root.join("libraryfolder.vdf"),
            format!("\"libraryfolder\"\n{{\n\t\"contentid\"\t\t\"{content_id}\"\n\t\"label\"\t\t\"\"\n}}\n"))?;
        Ok(library)
    }

    /// Add the library to Steam's lists. Steam must be closed.
    pub(crate) fn register(&mut self, steam_root: &Path) -> std::io::Result<()> {
        let lists = [steam_root.join("steamapps").join("libraryfolders.vdf"), steam_root.join("config").join("libraryfolders.vdf")];
        let mut changed = false;
        for list in lists.iter().filter(|list| list.is_file()) {
            let before = std::fs::read_to_string(list)?;
            let Some(after) = with_library(&before, &self.root, self.content_id) else { continue };
            replace(list, &after)?;
            self.registered.push((list.clone(), before));
            changed = true;
        }
        if changed { Ok(()) } else { Err(std::io::Error::other("Steam's library list wasn't found")) }
    }

    pub(crate) fn keep(mut self) { self.kept = true; }
}

impl Drop for NewLibrary {
    fn drop(&mut self) {
        if self.kept { return; }
        for (list, text) in self.registered.drain(..) { let _ = replace(&list, &text); }
        let _ = std::fs::remove_file(self.root.join("libraryfolder.vdf"));
        // Only empty folders go: a file that arrived since is never touched.
        let _ = std::fs::remove_dir(self.root.join("steamapps").join("common"));
        let _ = std::fs::remove_dir(self.root.join("steamapps"));
        if self.made_root { let _ = std::fs::remove_dir(&self.root); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"228980\"\t\t\"1\"\n\t\t}\n\t}\n\t\"2\"\n\t{\n\t\t\"path\"\t\t\"E:\\\\SteamLibrary\"\n\t}\n}\n";

    #[test]
    fn a_new_library_goes_after_the_highest_entry_and_only_once() {
        let next = with_library(LIST, Path::new(r"D:\SteamLibrary"), 42).unwrap();
        let document = crate::vdf::parse(&next);
        let list = document.get("libraryfolders").unwrap();
        assert_eq!(list.get("3").and_then(|entry| entry.str("path")), Some(r"D:\SteamLibrary"));
        assert_eq!(list.get("3").and_then(|entry| entry.str("contentid")), Some("42"));
        assert_eq!(list.get("0").and_then(|entry| entry.get("apps")).and_then(|apps| apps.str("228980")), Some("1"));
        assert!(with_library(&next, Path::new(r"d:\steamlibrary\"), 7).is_none(), "the same folder twice");
        assert!(with_library(LIST, Path::new(r"E:\SteamLibrary"), 7).is_none());
        assert!(with_library("\"other\"\n{\n}\n", Path::new(r"D:\SteamLibrary"), 7).is_none());
    }

    #[test]
    fn a_library_that_is_not_kept_leaves_nothing() {
        let base = std::env::temp_dir().join(format!("aster-new-library-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("Steam").join("steamapps")).unwrap();
        let list = base.join("Steam").join("steamapps").join("libraryfolders.vdf");
        std::fs::write(&list, LIST).unwrap();
        let root = base.join(FOLDER);
        let mut library = NewLibrary::prepare(&root).unwrap();
        assert!(root.join("steamapps").is_dir() && root.join("libraryfolder.vdf").is_file());
        library.register(&base.join("Steam")).unwrap();
        assert_ne!(std::fs::read_to_string(&list).unwrap(), LIST);
        drop(library);
        assert_eq!(std::fs::read_to_string(&list).unwrap(), LIST);
        assert!(!root.exists());
        let kept = NewLibrary::prepare(&root).unwrap();
        kept.keep();
        assert!(root.join("steamapps").is_dir());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
