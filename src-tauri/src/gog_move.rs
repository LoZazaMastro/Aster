//! GOG Galaxy's records of where a game is, rewritten when the game moves to another folder.
//!
//! Galaxy keeps two: the machine-wide `HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\<id>` keys (path,
//! exe, workingDir and the commands built on them, one key for the game and one per add-on), and
//! its own database (`galaxy-2.0.db`), whose install paths it trusts first. The database belongs to
//! the player's account and is changed here directly, with Galaxy closed. The keys need
//! administrator rights: they are changed by Aster's own elevated task, the one the setup
//! registers for controllers in setups (setup_pad.rs), which takes this one narrow request too.
//! Nothing but values pointing inside the moved folder, for that game and its add-ons, is touched.
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::{Duration, Instant};

const GAMES: &str = r"SOFTWARE\WOW6432Node\GOG.com\Games";
const TASK: &str = r"\Aster\Setup controller";
const REQUEST_AGE: Duration = Duration::from_secs(10);
// The elevated side compares the registered programs in both folders before it answers.
const REPLY_WAIT: Duration = Duration::from_secs(40);

// ---- Paths ---------------------------------------------------------------------------------

/// A game id as GOG writes it: digits only.
pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|byte| byte.is_ascii_digit())
}

/// A plain local folder: `X:\…`, nothing relative, no `..`, no device or network path.
pub(crate) fn plain_folder(path: &Path) -> bool {
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
        && matches!(parts.next(), Some(Component::RootDir))
        && parts.all(|part| matches!(part, Component::Normal(_)))
}

/// `value` with the folder `from` at its start (after an opening quote, as in a command line)
/// replaced by `to`. None when `value` doesn't point inside `from`.
pub(crate) fn moved_value(value: &str, from: &Path, to: &Path) -> Option<String> {
    let (quote, rest) = match value.strip_prefix('"') { Some(rest) => ("\"", rest), None => ("", value) };
    let base = from.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let head = rest.get(..base.len())?;
    if head.replace('/', "\\").to_lowercase() != base { return None; }
    let tail = &rest[base.len()..];
    if !(tail.is_empty() || tail.starts_with('\\') || tail.starts_with('/')) { return None; }
    Some(format!("{quote}{}{tail}", to.to_string_lossy().trim_end_matches('\\')))
}

/// The folder holds this very game: GOG puts `goggame-<id>.info` in every install.
fn holds_game(dir: &Path, id: &str) -> bool {
    let ordinary = |path: &Path| std::fs::symlink_metadata(path)
        .is_ok_and(|meta| !crate::replaced_media::reparse_point(&meta));
    let info = dir.join(format!("goggame-{id}.info"));
    ordinary(dir) && dir.is_dir() && ordinary(&info) && info.is_file()
}

// ---- The registry, from the elevated task ---------------------------------------------------

#[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
struct Request {
    nonce: String,
    id: String,
    from: PathBuf,
    to: PathBuf,
}

impl Request {
    /// The shape of a request: an id and two separate plain folders, neither inside the other.
    /// What the folders really hold is checked against the registry in `check_move`.
    fn valid(&self) -> bool {
        let inside = |path: &Path, of: &Path| moved_value(&path.to_string_lossy(), of, of).is_some();
        self.nonce.len() == 16 && self.nonce.bytes().all(|b| b.is_ascii_hexdigit())
            && valid_id(&self.id) && plain_folder(&self.from) && plain_folder(&self.to)
            && !inside(&self.to, &self.from) && !inside(&self.from, &self.to)
    }
}

/// Why the elevated side left the keys alone.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Refusal {
    /// Not an id and two plain folders.
    Shape,
    /// The game isn't registered in the folder the request says it left.
    NotRegisteredThere,
    /// The new folder isn't a plain folder holding this game.
    Destination,
    /// The program the keys start isn't in the new folder.
    ExeMissing,
    /// A registered program is still in the old folder and the new folder's one differs from it.
    Changed,
    /// The keys couldn't be read or written.
    Registry,
}

/// One registry value about to change.
struct Change {
    /// The `exe` value of the game's own key.
    main_exe: bool,
    before: String,
    after: String,
}

/// The same folder, whatever the slashes, the case or a closing backslash.
fn same_folder(registered: &str, folder: &Path) -> bool {
    let plain = |text: &str| text.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    !registered.trim().is_empty() && plain(registered.trim()) == plain(&folder.to_string_lossy())
}

/// The file or folder a registry value names: what is between the quotes of a command line, or
/// the whole value.
fn target_of(value: &str) -> &Path {
    Path::new(match value.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(rest),
        None => value.trim(),
    })
}

/// `path` and every folder above it are real ones: no link or junction leads somewhere else.
fn unbroken(path: &Path) -> bool {
    path.ancestors().all(|part| std::fs::symlink_metadata(part)
        .is_ok_and(|meta| !crate::replaced_media::reparse_point(&meta)))
}

fn ordinary_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && !crate::replaced_media::reparse_point(&meta))
}

/// Two files with the very same bytes.
fn same_bytes(one: &Path, other: &Path) -> bool {
    use std::io::Read;
    let (Ok(mut a), Ok(mut b)) = (std::fs::File::open(one), std::fs::File::open(other)) else { return false };
    let size = |file: &std::fs::File| file.metadata().ok().map(|meta| meta.len());
    if size(&a).is_none() || size(&a) != size(&b) { return false; }
    let (mut left, mut right) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let Ok(read) = a.read(&mut left) else { return false };
        if read == 0 { return true; }
        if b.read_exact(&mut right[..read]).is_err() || left[..read] != right[..read] { return false; }
    }
}

/// What the elevated side checks before it writes anything. The request file can be written by
/// any program of the player, so nothing in it is believed: the folder the game leaves must be
/// the one HKLM already names for that game (only administrators write there), and the keys may
/// only follow the game's real files. A registration can move; it can't be pointed at a folder
/// without the program it starts, nor at another program while the registered one still sits in
/// the old folder to compare with.
fn check_move(request: &Request, registered: &str, changes: &[Change]) -> Result<(), Refusal> {
    if !request.valid() { return Err(Refusal::Shape); }
    if !same_folder(registered, &request.from) { return Err(Refusal::NotRegisteredThere); }
    if !unbroken(&request.to) || !holds_game(&request.to, &request.id) { return Err(Refusal::Destination); }
    if !changes.iter().any(|change| change.main_exe) { return Err(Refusal::ExeMissing); }
    for change in changes {
        let (before, after) = (target_of(&change.before), target_of(&change.after));
        if ordinary_file(before) {
            // Still in the old folder (a copy to another drive): the new one must be that same file.
            if !(ordinary_file(after) && unbroken(after) && same_bytes(before, after)) { return Err(Refusal::Changed); }
        } else if change.main_exe {
            if !(ordinary_file(after) && unbroken(after)) { return Err(Refusal::ExeMissing); }
        } else if std::fs::symlink_metadata(after).is_ok() && !unbroken(after) {
            return Err(Refusal::Destination);
        }
    }
    Ok(())
}

fn exchange_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Aster").join("gog-move"))
}

/// Whether the game's keys point at `from`, and the add-ons with it.
fn belongs(id: &str, key: &str, depends_on: &str, game_id: &str) -> bool {
    let own = if game_id.is_empty() { key == id } else { game_id == id };
    own || depends_on.split([',', ' ', ';']).any(|part| part.trim() == id)
}

/// Rewrite the keys of `request.id` and its add-ons from `from` to `to`. Done elevated.
/// All of them or none: a value that can't be written puts back the ones already written.
fn rewrite_keys(request: &Request) -> Result<usize, Refusal> {
    use winreg::{enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE}, RegKey, RegValue};
    if !request.valid() { return Err(Refusal::Shape); }
    let games = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(GAMES, KEY_READ).map_err(|_| Refusal::Registry)?;
    // The values to write and, beside each, what changes in it.
    let mut planned: Vec<(std::rc::Rc<RegKey>, String)> = Vec::new();
    let mut changes: Vec<Change> = Vec::new();
    // The folder HKLM names for the game itself (not an add-on).
    let mut registered = String::new();
    for key in games.enum_keys().flatten().take(8192).collect::<Vec<_>>() {
        let Ok(sub) = games.open_subkey_with_flags(&key, KEY_READ) else { continue };
        let get = |name: &str| sub.get_value::<String, _>(name).unwrap_or_default();
        if !belongs(&request.id, &key, &get("dependsOn"), &get("gameID")) { continue; }
        // Only keys whose folder is the one that moved.
        if moved_value(&get("path"), &request.from, &request.to).is_none() { continue; }
        let Ok(writable) = games.open_subkey_with_flags(&key, KEY_READ | KEY_SET_VALUE) else { return Err(Refusal::Registry) };
        let writable = std::rc::Rc::new(writable);
        let main = get("dependsOn").trim().is_empty();
        if main { registered = get("path"); }
        let values: Vec<(String, RegValue)> = sub.enum_values().flatten().collect();
        for (name, value) in values {
            // GOG writes plain strings; anything else is left as it is.
            if value.vtype != winreg::enums::RegType::REG_SZ { continue; }
            let Ok(text) = sub.get_value::<String, _>(&name) else { continue };
            if let Some(next) = moved_value(&text, &request.from, &request.to) {
                let main_exe = main && name.eq_ignore_ascii_case("exe");
                planned.push((writable.clone(), name));
                changes.push(Change { main_exe, before: text, after: next });
            }
        }
    }
    check_move(request, &registered, &changes)?;
    for (done, ((key, name), change)) in planned.iter().zip(&changes).enumerate() {
        if key.set_value(name, &change.after).is_err() {
            for ((key, name), change) in planned.iter().zip(&changes).take(done) { let _ = key.set_value(name, &change.before); }
            return Err(Refusal::Registry);
        }
    }
    Ok(planned.len())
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
    // A stale request is dropped and the task does its usual work.
    if !fresh { return false; }
    let Some(request) = text.and_then(|text| serde_json::from_str::<Request>(&text).ok()) else { return true };
    let ok = match rewrite_keys(&request) {
        Ok(_) => true,
        Err(why) => {
            // The reason only: the request's own words are not to be trusted, nor worth keeping.
            crate::failure::warn(crate::failure::Code::GogMoveRefused, &format!("gog move: request refused ({why:?})"));
            false
        }
    };
    let _ = std::fs::write(dir.join("reply"), format!("{} {}", request.nonce, if ok { "ok" } else { "failed" }));
    true
}

fn schtasks(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    let Some(system) = std::env::var_os("SystemRoot") else { return false };
    std::process::Command::new(Path::new(&system).join("System32").join("schtasks.exe"))
        .args(args)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .status().is_ok_and(|status| status.success())
}

/// Starts the elevated task, which then carries out whichever request is waiting (this one, or
/// Ubisoft Connect's records in ubisoft_installs.rs).
pub(crate) fn run_task() -> bool {
    // Never where ordinary programs can change aster.exe (install_trust.rs).
    crate::setup_pad::task_trusted() && schtasks(&["/Run", "/TN", TASK])
}

/// The task's definition as schtasks prints it (UTF-16 or the console's code page).
fn task_xml() -> Option<String> {
    use std::os::windows::process::CommandExt;
    let system = std::env::var_os("SystemRoot")?;
    let out = std::process::Command::new(Path::new(&system).join("System32").join("schtasks.exe"))
        .args(["/Query", "/TN", TASK, "/XML"])
        .stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .output().ok()?;
    if !out.status.success() { return None; }
    let bytes = out.stdout;
    Some(if bytes.len() >= 2 && bytes.iter().skip(1).step_by(2).take(64).all(|b| *b == 0) {
        String::from_utf16_lossy(&bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect::<Vec<_>>())
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// How this account's token stands: already elevated, holding a linked elevated token (an
/// administrator under UAC), or neither.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Rights { Elevated, CanElevate, Standard }

fn account_rights() -> Rights {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{CheckTokenMembership, CreateWellKnownSid, GetTokenInformation, TokenElevationType,
        TokenElevationTypeFull, TokenElevationTypeLimited, WinBuiltinAdministratorsSid, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 { return Rights::Standard; }
        let mut kind = 0i32;
        let mut size = 0u32;
        let read = GetTokenInformation(token, TokenElevationType, (&mut kind as *mut i32).cast(), 4, &mut size);
        CloseHandle(token);
        if read != 0 && kind == TokenElevationTypeFull { return Rights::Elevated; }
        if read != 0 && kind == TokenElevationTypeLimited { return Rights::CanElevate; }
        // UAC off: an administrator's token is the full one already.
        let mut sid = [0u8; 68];
        let mut sid_size = sid.len() as u32;
        if CreateWellKnownSid(WinBuiltinAdministratorsSid, std::ptr::null_mut(), sid.as_mut_ptr().cast(), &mut sid_size) == 0 {
            return Rights::Standard;
        }
        let mut member = 0;
        if CheckTokenMembership(std::ptr::null_mut(), sid.as_mut_ptr().cast(), &mut member) != 0 && member != 0 { Rights::Elevated } else { Rights::Standard }
    }
}

/// The task really runs with administrator rights: it asks for the highest rights, and this
/// account has them to give. On a standard account it would start without them.
fn runs_elevated(xml: Option<&str>, rights: Rights) -> bool {
    let highest = xml.is_some_and(|xml| xml.split("<RunLevel>").nth(1)
        .and_then(|rest| rest.split("</RunLevel>").next())
        .is_some_and(|level| matches!(level.trim(), "HighestAvailable" | "Highest")));
    highest && rights != Rights::Standard
}

/// Whether GOG's keys can be changed through the elevated task, as the session started, and now
/// (checked again at most once a minute).
pub(crate) enum Availability { Never, Lost, Ready }

pub(crate) fn availability() -> Availability {
    static AT_START: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static CHECKED: std::sync::Mutex<Option<(Instant, bool)>> = std::sync::Mutex::new(None);
    let check = || crate::setup_pad::task_trusted() && runs_elevated(task_xml().as_deref(), account_rights());
    let mut checked = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
    let at_start = *AT_START.get_or_init(|| {
        let value = check();
        *checked = Some((Instant::now(), value));
        value
    });
    if !at_start { return Availability::Never; }
    let now = match *checked {
        Some((at, value)) if at.elapsed() < Duration::from_secs(60) => value,
        _ => { let value = check(); *checked = Some((Instant::now(), value)); value }
    };
    if now { Availability::Ready } else { Availability::Lost }
}

/// Ask the elevated task to point the game's keys at `to`. Waits for its answer.
pub(crate) fn point_keys(id: &str, from: &Path, to: &Path) -> Result<(), ()> {
    use std::hash::{BuildHasher, Hasher};
    let dir = exchange_dir().ok_or(())?;
    std::fs::create_dir_all(&dir).map_err(|_| ())?;
    let reply = dir.join("reply");
    let _ = std::fs::remove_file(&reply);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    let nonce = format!("{:016x}", hasher.finish());
    let request = Request { nonce: nonce.clone(), id: id.to_owned(), from: from.to_owned(), to: to.to_owned() };
    std::fs::write(dir.join("request"), serde_json::to_vec(&request).map_err(|_| ())?).map_err(|_| ())?;
    if !run_task() {
        let _ = std::fs::remove_file(dir.join("request"));
        return Err(());
    }
    let deadline = Instant::now() + REPLY_WAIT;
    while Instant::now() < deadline {
        if let Some(answer) = std::fs::read_to_string(&reply).ok().and_then(|text| text.strip_prefix(&nonce).map(|rest| rest.trim().to_owned())) {
            let _ = std::fs::remove_file(&reply);
            return (answer == "ok").then_some(()).ok_or(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_file(dir.join("request"));
    crate::log::warn("gog move: the elevated task didn't answer");
    Err(())
}

// ---- Galaxy's database ----------------------------------------------------------------------

pub(crate) fn galaxy_database() -> PathBuf {
    let program_data = std::env::var_os("PROGRAMDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    program_data.join("GOG.com").join("Galaxy").join("storage").join("galaxy-2.0.db")
}

/// Every path column of Galaxy's database pointing inside `from` now points inside `to`, in one
/// transaction. The tables are read from the database itself, so a Galaxy update that renames
/// one still gets its paths moved. Ok without a database: Galaxy then only has the keys.
pub(crate) fn rewrite_database(db: &Path, from: &Path, to: &Path) -> Result<(), ()> {
    use crate::library::sqlite::Database;
    use std::ffi::CString;
    if !db.is_file() { return Ok(()); }
    let base = Database::read_write(db).ok_or(())?;
    let quote = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let tables = base.query(c"SELECT name FROM sqlite_master WHERE type = 'table'", |row| row.text(0).map(str::to_owned)).ok_or(())?;
    let from_text = from.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_owned();
    let to_text = to.to_string_lossy().trim_end_matches('\\').to_owned();
    base.query(c"BEGIN IMMEDIATE", |_| Some(())).ok_or(())?;
    let work = || -> Option<()> {
        for table in &tables {
            let info = CString::new(format!("PRAGMA table_info({})", quote(table))).ok()?;
            let columns = base.query(&info, |row| row.text(1).map(str::to_owned))?;
            for column in columns.iter().filter(|name| { let name = name.to_lowercase(); name.contains("path") || name.contains("location") }) {
                let c = quote(column);
                // Equal to the folder, or inside it; either slash, any case.
                let sql = CString::new(format!(
                    "UPDATE {t} SET {c} = ?2 || substr({c}, length(?1) + 1) WHERE typeof({c}) = 'text' AND \
                     (lower(replace({c}, '/', '\\')) = lower(?1) OR lower(replace(substr({c}, 1, length(?1) + 1), '/', '\\')) = lower(?1) || '\\')",
                    t = quote(table))).ok()?;
                base.query_args(&sql, &[&from_text, &to_text], |_| Some(()))?;
            }
        }
        Some(())
    };
    if work().is_some() && base.query(c"COMMIT", |_| Some(())).is_some() { return Ok(()); }
    let _ = base.query(c"ROLLBACK", |_| Some(()));
    Err(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_inside_the_moved_folder_change() {
        let (from, to) = (Path::new(r"C:\GOG Games\Witcher"), Path::new(r"D:\GOG Games\Witcher"));
        assert_eq!(moved_value(r"C:\GOG Games\Witcher", from, to).as_deref(), Some(r"D:\GOG Games\Witcher"));
        assert_eq!(moved_value(r"c:\gog games\witcher\bin\witcher.exe", from, to).as_deref(), Some(r"D:\GOG Games\Witcher\bin\witcher.exe"));
        assert_eq!(moved_value(r#""C:\GOG Games\Witcher\unins000.exe" /SILENT"#, from, to).as_deref(),
            Some(r#""D:\GOG Games\Witcher\unins000.exe" /SILENT"#));
        assert_eq!(moved_value(r"C:\GOG Games\Witcher 2", from, to), None, "another game beside it");
        assert_eq!(moved_value(r"-bootstrap", from, to), None);
        assert_eq!(moved_value("", from, to), None);
    }

    #[test]
    fn the_elevated_side_takes_only_a_game_id_and_two_plain_folders() {
        assert!(valid_id("1207658924"));
        for id in ["", "12a", "1/2", "..", &"9".repeat(21)] { assert!(!valid_id(id)); }
        assert!(plain_folder(Path::new(r"D:\GOG Games\Witcher")));
        for path in [r"GOG Games", r"D:\GOG Games\..\Windows", r"\\server\share\x", r"\\?\C:\x", r"C:relative"] {
            assert!(!plain_folder(Path::new(path)), "{path}");
        }
        let request = |from: &str, to: &str| Request { nonce: "0123456789abcdef".into(), id: "42".into(), from: from.into(), to: to.into() };
        assert!(request(r"C:\GOG Games\X", r"D:\Games\X").valid());
        assert!(!request(r"C:\GOG Games\X", r"c:\gog games\x").valid(), "the same folder");
        assert!(!request(r"C:\GOG Games\X", r"C:\GOG Games\X\inside").valid());
        assert!(!request(r"C:\GOG Games\X\inside", r"C:\GOG Games\X").valid());
        assert!(!same_folder(r"C:\GOG Games\X", Path::new(r"C:\")), "a whole drive is never the game's folder");
        assert!(!Request { nonce: "nope".into(), ..request(r"C:\GOG Games\X", r"D:\Games\X") }.valid());
        assert!(!Request { id: "4/2".into(), ..request(r"C:\GOG Games\X", r"D:\Games\X") }.valid());
    }

    #[test]
    fn the_keys_only_follow_the_registered_game() {
        let root = std::env::temp_dir().join(format!("aster-gog-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (old, new) = (root.join("old").join("Game"), root.join("new").join("Game"));
        for dir in [&old, &new] { std::fs::create_dir_all(dir.join("bin")).unwrap(); }
        let text = |path: PathBuf| path.to_string_lossy().into_owned();
        let request = Request { nonce: "0123456789abcdef".into(), id: "42".into(), from: old.clone(), to: new.clone() };
        let changes = || vec![
            Change { main_exe: false, before: text(old.clone()), after: text(new.clone()) },
            Change { main_exe: true, before: text(old.join("bin").join("game.exe")), after: text(new.join("bin").join("game.exe")) },
            Change { main_exe: false, before: format!("\"{}\" /SILENT", text(old.join("unins000.exe"))), after: format!("\"{}\" /SILENT", text(new.join("unins000.exe"))) },
        ];
        let registered = text(old.clone()).to_uppercase() + "\\";
        let check = || check_move(&request, &registered, &changes());

        // A copy to another drive: both folders hold the game.
        for dir in [&old, &new] {
            std::fs::write(dir.join("bin").join("game.exe"), b"the game").unwrap();
            std::fs::write(dir.join("unins000.exe"), b"the uninstaller").unwrap();
        }
        assert_eq!(check(), Err(Refusal::Destination), "the game's own file isn't in the new folder");
        std::fs::write(new.join("goggame-42.info"), b"{}").unwrap();
        assert_eq!(check(), Ok(()));

        // Anybody can write the request: the folder it names must be the one the registry has.
        assert_eq!(check_move(&request, &text(root.join("elsewhere")), &changes()), Err(Refusal::NotRegisteredThere));
        assert_eq!(check_move(&request, &text(root.join("old")), &changes()), Err(Refusal::NotRegisteredThere), "a folder above is not the game's");
        assert_eq!(check_move(&request, "", &changes()), Err(Refusal::NotRegisteredThere), "no key for the game");
        assert_eq!(check_move(&request, &registered, &changes()[..1]), Err(Refusal::ExeMissing), "a key without its program");

        // Another program under the registered name, while the real one is still there to compare.
        std::fs::write(new.join("unins000.exe"), b"something else!").unwrap();
        assert_eq!(check(), Err(Refusal::Changed));
        std::fs::write(new.join("unins000.exe"), b"the uninstaller").unwrap();
        std::fs::write(new.join("bin").join("game.exe"), b"not game").unwrap();
        assert_eq!(check(), Err(Refusal::Changed));
        std::fs::remove_file(new.join("bin").join("game.exe")).unwrap();
        assert_eq!(check(), Err(Refusal::Changed), "the program is missing from the new folder");

        // A move on the same drive: the old folder is gone, the new one must still hold the program.
        std::fs::remove_dir_all(&old).unwrap();
        assert_eq!(check(), Err(Refusal::ExeMissing));
        std::fs::write(new.join("bin").join("game.exe"), b"the game").unwrap();
        assert_eq!(check(), Ok(()));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_registry_value_names_one_file() {
        assert_eq!(target_of(r#""C:\G\unins000.exe" /SILENT"#), Path::new(r"C:\G\unins000.exe"));
        assert_eq!(target_of(r"C:\G\bin\game.exe "), Path::new(r"C:\G\bin\game.exe"));
        assert!(same_folder(r"c:/gog games/x/", Path::new(r"C:\GOG Games\X")));
        assert!(!same_folder(r"C:\GOG Games\X 2", Path::new(r"C:\GOG Games\X")));
    }

    #[test]
    fn the_option_needs_a_task_that_really_runs_elevated() {
        let task = |level: &str| format!("<Task><Principals><Principal><RunLevel>{level}</RunLevel></Principal></Principals></Task>");
        assert!(runs_elevated(Some(&task("HighestAvailable")), Rights::CanElevate));
        assert!(runs_elevated(Some(&task("HighestAvailable")), Rights::Elevated));
        assert!(!runs_elevated(Some(&task("HighestAvailable")), Rights::Standard), "a standard account never gets the rights");
        assert!(!runs_elevated(Some(&task("LeastPrivilege")), Rights::CanElevate));
        assert!(!runs_elevated(Some("<Task></Task>"), Rights::Elevated));
        assert!(!runs_elevated(None, Rights::Elevated), "no task");
    }

    #[test]
    fn add_ons_move_with_their_game() {
        assert!(belongs("42", "42", "", ""));
        assert!(belongs("42", "1", "", "42"));
        assert!(belongs("42", "7", "42", "7"));
        assert!(!belongs("42", "7", "", "7"));
        assert!(!belongs("42", "420", "", ""));
    }

    #[test]
    fn galaxy_database_paths_follow_the_game_in_one_transaction() {
        let dir = std::env::temp_dir().join(format!("aster-gog-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("galaxy-2.0.db");
        {
            let base = crate::library::sqlite::Database::create_fixture(&db, &[
                c"CREATE TABLE InstalledBaseProducts (productId INTEGER, installationPath TEXT)",
                c"INSERT INTO InstalledBaseProducts VALUES (42, 'C:\\GOG Games\\Witcher'), (7, 'C:\\GOG Games\\Witcher 2')",
                c"CREATE TABLE Other (id INTEGER, note TEXT)",
                c"INSERT INTO Other VALUES (1, 'C:\\GOG Games\\Witcher')",
            ]);
            drop(base);
        }
        rewrite_database(&db, Path::new(r"C:\GOG Games\Witcher"), Path::new(r"D:\GOG Games\Witcher")).unwrap();
        let base = crate::library::sqlite::Database::read_only(&db).unwrap();
        let paths = base.query(c"SELECT installationPath FROM InstalledBaseProducts ORDER BY productId DESC", |row| row.text(0).map(str::to_owned)).unwrap();
        assert_eq!(paths, vec![r"D:\GOG Games\Witcher".to_owned(), r"C:\GOG Games\Witcher 2".to_owned()]);
        let note = base.query(c"SELECT note FROM Other", |row| row.text(0).map(str::to_owned)).unwrap();
        assert_eq!(note, vec![r"C:\GOG Games\Witcher".to_owned()], "a column that isn't a path is left alone");
        drop(base);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
