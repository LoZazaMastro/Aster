//! Ubisoft Connect's record of a game Aster installed, so Connect knows the game the way it knows
//! its own installs and games that ask Connect for their licence start like any other.
//!
//! Connect lists a game under `HKLM\SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs\<id>`
//! (`InstallDir`, written with forward slashes and a closing slash, and `Language`), and some games
//! read their folder from a value of their own under `HKLM\SOFTWARE\Ubisoft\<game>` (the
//! product's `install_reg`). Efxlve Launcher writes the same keys, for the game's Uplay id and its
//! product id when they differ. All of them need administrator rights: they are written by
//! Aster's own elevated task, the one that already points GOG's keys at a moved game
//! (gog_move.rs), which takes this one narrow request too. Nothing but those keys, for a folder
//! Aster itself installed, is touched.
//!
//! The request reaches the task through a file any program of this account could write, so the
//! elevated side trusts nothing in it that such a program could make up:
//! - every record it writes is also noted under `HKLM\SOFTWARE\Aster\Ubisoft Connect records`,
//!   which only administrators can write. A record is removed only when that note says Aster
//!   wrote it for that folder, or when the folder it names is gone (a record that leads nowhere).
//!   Connect's record of a game Connect installed can't be removed this way.
//! - a record is added only for a real folder shaped the way Aster installs (`…\ubisoft\<id>`,
//!   no link or junction on the way) that carries Aster's mark for that very game, and never
//!   over the record of a game Connect has installed elsewhere.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
use winreg::RegKey;

const INSTALLS: &str = r"SOFTWARE\Ubisoft\Launcher\Installs";
/// What the elevated task itself wrote: `<id>` = the folder, `<id> value` = the game's own value.
const NOTES: &str = r"SOFTWARE\Aster\Ubisoft Connect records";
const MARKER: &str = ".aster-managed-install";
const REQUEST_AGE: Duration = Duration::from_secs(10);
const REPLY_WAIT: Duration = Duration::from_secs(20);

#[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
struct Request {
    nonce: String,
    add: bool,
    /// The Uplay id first (the one Aster's folder is marked with), then the product id if different.
    ids: Vec<String>,
    dir: PathBuf,
    /// The game's own value, as `SOFTWARE\Ubisoft\<game>\<value>`; empty when it has none.
    #[serde(default)]
    game_value: String,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 10 && id.bytes().all(|b| b.is_ascii_digit())
}

/// `SOFTWARE\Ubisoft\<game…>\<value>` from a product's `install_reg`, or None for anything else:
/// another vendor's key, Connect's own keys, or a path that climbs out.
pub(crate) fn game_value(install_reg: &str) -> Option<String> {
    let text = install_reg.trim().replace('/', "\\");
    let upper = text.to_ascii_uppercase();
    let rest_at = ["HKEY_LOCAL_MACHINE\\", "HKLM\\"].iter().find(|p| upper.starts_with(*p)).map(|p| p.len())?;
    let mut parts: Vec<&str> = text[rest_at..].split('\\').collect();
    if parts.len() >= 2 && parts[1].eq_ignore_ascii_case("WOW6432Node") { parts.remove(1); }
    if parts.len() < 4 || !parts[0].eq_ignore_ascii_case("SOFTWARE") || !parts[1].eq_ignore_ascii_case("Ubisoft")
        || parts[2].eq_ignore_ascii_case("Launcher")
        || parts.iter().any(|part| part.trim().is_empty() || *part == "." || *part == "..") {
        return None;
    }
    Some(parts.join("\\"))
}

/// The folder as Connect writes it: forward slashes and a closing slash.
fn connect_style(dir: &Path) -> String {
    format!("{}/", dir.to_string_lossy().replace('\\', "/").trim_end_matches('/'))
}

fn same_folder(recorded: &str, dir: &Path) -> bool {
    let norm = |text: &str| text.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    !recorded.trim().is_empty() && norm(recorded) == norm(&dir.to_string_lossy())
}

/// The path is the folder itself: resolving every link, junction and short name on the way
/// leads to the same place it names.
fn real_folder(dir: &Path) -> bool {
    let Ok(resolved) = std::fs::canonicalize(dir) else { return false };
    let resolved = resolved.to_string_lossy().into_owned();
    let resolved = resolved.strip_prefix(r"\\?\").unwrap_or(&resolved);
    let norm = |text: &str| text.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(resolved) == norm(&dir.to_string_lossy())
}

/// `…\ubisoft\<id>`: the only shape of folder Aster installs a Ubisoft game into.
fn aster_shaped(dir: &Path, id: &str) -> bool {
    dir.file_name().is_some_and(|name| name == id)
        && dir.parent().and_then(Path::file_name).is_some_and(|name| name.eq_ignore_ascii_case("ubisoft"))
}

/// Whether the folder `dir` no longer exists at all (not merely unreadable).
fn gone(dir: &Path) -> bool {
    matches!(std::fs::symlink_metadata(dir), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
}

/// Whether `dir` is a game Ubisoft Connect installed that Aster may remove: a real folder below a
/// drive (never the drive itself, never through a link) that holds Connect's own install state.
pub(crate) fn connect_install(dir: &Path) -> bool {
    crate::gog_move::plain_folder(dir) && dir.parent().is_some_and(|parent| parent != dir) && dir.file_name().is_some()
        && std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir() && !crate::replaced_media::reparse_point(&meta))
        && real_folder(dir) && dir.join("uplay_install.state").is_file()
}

/// Whether a record naming `dir` may be removed: one the elevated task noted as its own for
/// that folder, or one whose folder is gone. `noted` is what the task wrote down when it added
/// the record, read from the administrators-only key.
fn removable(noted: Option<&str>, dir: &Path) -> bool {
    noted.is_some_and(|folder| same_folder(folder, dir)) || gone(dir)
}

impl Request {
    /// Everything the elevated side checks before it touches a key.
    fn valid(&self) -> bool {
        let ordinary = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| !crate::replaced_media::reparse_point(&meta));
        let ours = || {
            let marker = self.dir.join(MARKER);
            aster_shaped(&self.dir, &self.ids[0]) && real_folder(&self.dir)
                && ordinary(&self.dir) && self.dir.is_dir() && ordinary(&marker)
                && std::fs::read_to_string(&marker).ok().as_deref() == Some(format!("ubisoft:{}", self.ids[0]).as_str())
                && self.dir.join("uplay_install.state").is_file()
        };
        self.nonce.len() == 16 && self.nonce.bytes().all(|b| b.is_ascii_hexdigit())
            && (1..=2).contains(&self.ids.len()) && self.ids.iter().all(|id| valid_id(id))
            && crate::gog_move::plain_folder(&self.dir)
            && (self.game_value.is_empty() || game_value(&format!("HKLM\\{}", self.game_value)).as_deref() == Some(self.game_value.as_str()))
            // A record is only added for a folder Aster installed; one is removed only where it
            // still names that same folder and is Aster's to remove (checked per key in `apply`).
            && (!self.add || ours())
    }
}

fn exchange_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Aster").join("ubisoft-installs"))
}

/// Writes or removes the records, elevated. All of them or none.
fn apply(request: &Request) -> Result<(), ()> {
    let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
    let installs_view = KEY_WOW64_32KEY;
    if request.add {
        // A game Connect itself installed somewhere else keeps its own record.
        for id in &request.ids {
            if let Ok(key) = machine.open_subkey_with_flags(format!(r"{INSTALLS}\{id}"), KEY_READ | installs_view) {
                let current: String = key.get_value("InstallDir").unwrap_or_default();
                let elsewhere = !current.trim().is_empty() && !same_folder(&current, &request.dir)
                    && Path::new(&current.replace('/', "\\")).join("uplay_install.state").is_file();
                if elsewhere { return Err(()); }
            }
        }
        let mut written: Vec<String> = Vec::new();
        let undo = |written: &[String]| for id in written {
            let _ = machine.open_subkey_with_flags(INSTALLS, KEY_READ | KEY_SET_VALUE | installs_view)
                .and_then(|parent| parent.delete_subkey_all(id));
        };
        for id in &request.ids {
            let existed = machine.open_subkey_with_flags(format!(r"{INSTALLS}\{id}"), KEY_READ | installs_view).is_ok();
            let made = machine.create_subkey_with_flags(format!(r"{INSTALLS}\{id}"), KEY_READ | KEY_SET_VALUE | installs_view);
            let Ok((key, _)) = made else { undo(&written); return Err(()) };
            if !existed { written.push(id.clone()); }
            let language: String = key.get_value("Language").ok().filter(|l: &String| !l.trim().is_empty()).unwrap_or_else(|| "en-US".into());
            if key.set_value("InstallDir", &connect_style(&request.dir)).is_err() || key.set_value("Language", &language).is_err() {
                undo(&written);
                return Err(());
            }
        }
        // Written down where only administrators can write: what makes these records Aster's
        // to remove later. Without the note the records are taken back.
        let folder = connect_style(&request.dir);
        let noted = machine.create_subkey_with_flags(NOTES, KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY).and_then(|(notes, _)| {
            for id in &request.ids { notes.set_value(id, &folder)?; }
            if request.game_value.is_empty() { let _ = notes.delete_value(value_note(&request.ids[0])); }
            else { notes.set_value(value_note(&request.ids[0]), &request.game_value)?; }
            Ok(())
        });
        if noted.is_err() {
            undo(&written);
            return Err(());
        }
        if let Some((key, name)) = request.game_value.rsplit_once('\\') {
            let value = request.dir.to_string_lossy().into_owned();
            for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
                if let Ok((sub, _)) = machine.create_subkey_with_flags(key, KEY_READ | KEY_SET_VALUE | view) {
                    let _ = sub.set_value(name, &value);
                }
            }
        }
        return Ok(());
    }
    let notes = machine.open_subkey_with_flags(NOTES, KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY).ok();
    let noted = |name: &str| notes.as_ref().and_then(|notes| notes.get_value::<String, _>(name).ok());
    // Which of the records naming this folder are there, and whether each is Aster's to remove.
    // One that isn't refuses the whole request: nothing is removed.
    let mut removing = Vec::new();
    for id in &request.ids {
        let Ok(key) = machine.open_subkey_with_flags(format!(r"{INSTALLS}\{id}"), KEY_READ | installs_view) else { continue };
        let current: String = key.get_value("InstallDir").unwrap_or_default();
        if !same_folder(&current, &request.dir) { continue; }
        if !removable(noted(id).as_deref(), &request.dir) { return Err(()); }
        removing.push(id);
    }
    // The game's own value goes only if the task wrote that very value, or its folder is gone.
    let own_value = noted(&value_note(&request.ids[0])).is_some_and(|value| value.eq_ignore_ascii_case(&request.game_value))
        || gone(&request.dir);
    for id in removing {
        let parent = machine.open_subkey_with_flags(INSTALLS, KEY_READ | KEY_SET_VALUE | installs_view).map_err(|_| ())?;
        parent.delete_subkey_all(id).map_err(|_| ())?;
        if let Some(notes) = &notes { let _ = notes.delete_value(id); }
    }
    // Windows' own list of programs: Connect's entry for a game whose folder is gone.
    if gone(&request.dir) {
        const PROGRAMS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
        if let Ok(programs) = machine.open_subkey_with_flags(PROGRAMS, KEY_READ | KEY_SET_VALUE | KEY_WOW64_32KEY) {
            for id in &request.ids {
                let name = format!("Uplay Install {id}");
                let location: String = programs.open_subkey_with_flags(&name, KEY_READ | KEY_WOW64_32KEY)
                    .and_then(|key| key.get_value("InstallLocation")).unwrap_or_default();
                if same_folder(&location, &request.dir) { let _ = programs.delete_subkey_all(&name); }
            }
        }
    }
    if let Some((key, name)) = request.game_value.rsplit_once('\\').filter(|_| own_value) {
        for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
            if let Ok(sub) = machine.open_subkey_with_flags(key, KEY_READ | KEY_SET_VALUE | view) {
                let current: String = sub.get_value(name).unwrap_or_default();
                if same_folder(&current, &request.dir) { let _ = sub.delete_value(name); }
            }
        }
        if let Some(notes) = &notes { let _ = notes.delete_value(value_note(&request.ids[0])); }
    }
    Ok(())
}

/// The name under which the task notes the game's own value it wrote for `id`.
fn value_note(id: &str) -> String {
    format!("{id} value")
}

/// The elevated task's half: one fresh request, checked, carried out, answered. False when no
/// request of this kind is waiting, so the task goes on with its usual work.
pub fn run_task_request() -> bool {
    let Some(dir) = exchange_dir() else { return false };
    let file = dir.join("request");
    let Ok(meta) = std::fs::metadata(&file) else { return false };
    let fresh = meta.modified().ok().and_then(|at| at.elapsed().ok()).is_some_and(|age| age <= REQUEST_AGE);
    let text = std::fs::read_to_string(&file).ok();
    let _ = std::fs::remove_file(&file);
    if !fresh { return false; }
    let Some(request) = text.and_then(|text| serde_json::from_str::<Request>(&text).ok()) else { return true };
    let ok = request.valid() && apply(&request).is_ok();
    let _ = std::fs::write(dir.join("reply"), format!("{} {}", request.nonce, if ok { "ok" } else { "failed" }));
    true
}

/// How a request to the elevated task ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Done,
    /// This account can't run the task with administrator rights: nothing was written.
    NoRights,
    Failed,
}

fn ask(request: Request) -> Outcome {
    use std::hash::{BuildHasher, Hasher};
    match crate::gog_move::availability() {
        crate::gog_move::Availability::Ready => {}
        _ => return Outcome::NoRights,
    }
    let Some(dir) = exchange_dir() else { return Outcome::Failed };
    if std::fs::create_dir_all(&dir).is_err() { return Outcome::Failed; }
    let reply = dir.join("reply");
    let _ = std::fs::remove_file(&reply);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    let nonce = format!("{:016x}", hasher.finish());
    let request = Request { nonce: nonce.clone(), ..request };
    let Ok(bytes) = serde_json::to_vec(&request) else { return Outcome::Failed };
    if std::fs::write(dir.join("request"), bytes).is_err() { return Outcome::Failed; }
    if !crate::gog_move::run_task() {
        let _ = std::fs::remove_file(dir.join("request"));
        return Outcome::Failed;
    }
    let deadline = Instant::now() + REPLY_WAIT;
    while Instant::now() < deadline {
        if let Some(answer) = std::fs::read_to_string(&reply).ok().and_then(|text| text.strip_prefix(&nonce).map(|rest| rest.trim().to_owned())) {
            let _ = std::fs::remove_file(&reply);
            return if answer == "ok" { Outcome::Done } else { Outcome::Failed };
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_file(dir.join("request"));
    Outcome::Failed
}

/// The ids Connect knows this game by: the Uplay id, then the product id when it differs.
fn ids(uplay: &str, product: Option<u64>) -> Vec<String> {
    let mut ids = vec![uplay.to_owned()];
    if let Some(product) = product.filter(|p| *p != 0).map(|p| p.to_string()) {
        if product != uplay { ids.push(product); }
    }
    ids
}

/// Records the game Aster installed in `dir` with Ubisoft Connect. Blocks for the task's answer.
pub(crate) fn register(uplay: &str, product: Option<u64>, dir: &Path, install_reg: &str) -> Outcome {
    if !valid_id(uplay) { return Outcome::Failed; }
    ask(Request { nonce: String::new(), add: true, ids: ids(uplay, product), dir: dir.to_owned(),
        game_value: game_value(install_reg).unwrap_or_default() })
}

/// Removes Connect's record of the game in `dir`, where it still names that folder.
pub(crate) fn unregister(uplay: &str, product: Option<u64>, dir: &Path, install_reg: &str) -> Outcome {
    if !valid_id(uplay) { return Outcome::Failed; }
    ask(Request { nonce: String::new(), add: false, ids: ids(uplay, product), dir: dir.to_owned(),
        game_value: game_value(install_reg).unwrap_or_default() })
}

/// Whether Connect's record of this game names `dir`.
pub(crate) fn registered(uplay: &str, dir: &Path) -> bool {
    valid_id(uplay) && RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(format!(r"{INSTALLS}\{uplay}"), KEY_READ | KEY_WOW64_32KEY)
        .and_then(|key| key.get_value::<String, _>("InstallDir"))
        .is_ok_and(|current| same_folder(&current, dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_ubisoft_games_own_value_is_taken() {
        assert_eq!(game_value(r"HKEY_LOCAL_MACHINE\SOFTWARE\Ubisoft\Beyond Good & Evil\Install path").as_deref(),
            Some(r"SOFTWARE\Ubisoft\Beyond Good & Evil\Install path"));
        assert_eq!(game_value(r"HKLM\SOFTWARE\WOW6432Node\Ubisoft\Far Cry 3\InstallDir").as_deref(),
            Some(r"SOFTWARE\Ubisoft\Far Cry 3\InstallDir"));
        for refused in [r"HKLM\SOFTWARE\Ubisoft\Launcher\Installs\1\InstallDir", r"HKLM\SOFTWARE\Microsoft\Windows\Run",
            r"HKLM\SOFTWARE\Ubisoft\..\Microsoft\X", r"HKCU\Software\Ubisoft\X\Y", r"HKLM\SOFTWARE\Ubisoft\X", ""] {
            assert_eq!(game_value(refused), None, "{refused}");
        }
    }

    #[test]
    fn folders_are_written_and_compared_as_connect_writes_them() {
        assert_eq!(connect_style(Path::new(r"D:\Games\ubisoft\46")), "D:/Games/ubisoft/46/");
        assert!(same_folder("D:/Games/ubisoft/46/", Path::new(r"d:\games\ubisoft\46")));
        assert!(!same_folder("D:/Games/ubisoft/460/", Path::new(r"D:\Games\ubisoft\46")));
        assert!(!same_folder("", Path::new(r"D:\Games\ubisoft\46")));
        assert_eq!(ids("46", Some(599)), vec!["46".to_owned(), "599".to_owned()]);
        assert_eq!(ids("46", Some(46)), vec!["46".to_owned()]);
    }

    #[test]
    fn a_record_is_added_only_for_a_folder_aster_installed() {
        let root = test_root("installs");
        let dir = root.join("ubisoft").join("46");
        std::fs::create_dir_all(&dir).unwrap();
        let request = |add: bool| Request { nonce: "0123456789abcdef".into(), add, ids: vec!["46".into()], dir: dir.clone(), game_value: String::new() };
        assert!(!request(true).valid(), "no marker, no manifest state");
        std::fs::write(dir.join(MARKER), "ubisoft:46").unwrap();
        std::fs::write(dir.join("uplay_install.state"), b"x").unwrap();
        assert!(request(true).valid());
        assert!(!Request { ids: vec!["47".into()], ..request(true) }.valid(), "another game's id");
        assert!(!Request { ids: vec!["4a".into()], ..request(false) }.valid());
        assert!(!Request { nonce: "nope".into(), ..request(false) }.valid());
        assert!(!Request { game_value: r"SOFTWARE\Microsoft\X\Y".into(), ..request(true) }.valid());

        // The same two files anywhere else don't make a folder Aster's.
        let loose = root.join("somewhere").join("46");
        std::fs::create_dir_all(&loose).unwrap();
        std::fs::write(loose.join(MARKER), "ubisoft:46").unwrap();
        std::fs::write(loose.join("uplay_install.state"), b"x").unwrap();
        assert!(!Request { dir: loose, ..request(true) }.valid(), "not `ubisoft\\<id>`");
        // Nor does a path that only leads there through a junction or another spelling.
        let detour = root.join("ubisoft").join(".").join("46");
        assert!(!Request { dir: detour, ..request(true) }.valid());

        std::fs::remove_dir_all(&root).unwrap();
        assert!(request(false).valid(), "a record can go after its folder has");
    }

    /// A temporary folder by its real, long path (the system's own can be a short `~1` name).
    fn test_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("aster-ubi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let real = std::fs::canonicalize(&root).unwrap().to_string_lossy().into_owned();
        PathBuf::from(real.strip_prefix(r"\\?\").unwrap_or(&real))
    }

    #[test]
    fn a_folder_reached_through_a_junction_is_not_the_folder_itself() {
        let root = test_root("real");
        let game = root.join("ubisoft").join("46");
        std::fs::create_dir_all(&game).unwrap();
        assert!(real_folder(&game));
        assert!(aster_shaped(&game, "46") && !aster_shaped(&game, "47") && !aster_shaped(&root, "46"));
        // A junction named like a games folder that leads into someone else's.
        let link = root.join("link");
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(root.join("ubisoft"))
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|status| status.success());
        if made {
            assert!(link.join("46").is_dir());
            assert!(!real_folder(&link.join("46")), "the path names one place and leads to another");
            std::fs::remove_dir(&link).unwrap();
        }
        assert!(!real_folder(&root.join("missing")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_a_record_aster_wrote_or_one_that_leads_nowhere_is_removed() {
        let root = test_root("removable");
        let game = root.join("ubisoft").join("46");
        std::fs::create_dir_all(&game).unwrap();
        // A game that is there and that the task never noted: Connect's own, it stays.
        assert!(!removable(None, &game));
        assert!(!removable(Some("D:/Other/ubisoft/46/"), &game), "noted for another folder");
        assert!(!removable(Some(""), &game));
        // Noted by the task for this very folder, as Connect spells it.
        assert!(removable(Some(&connect_style(&game)), &game));
        // The folder is gone (uninstalled, moved away): the record leads nowhere.
        std::fs::remove_dir_all(&game).unwrap();
        assert!(gone(&game) && removable(None, &game));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
