//! Installed games from the Amazon Games and itch.io clients.
use std::collections::HashSet;
use std::env;
use std::path::{Component, Path, PathBuf, Prefix};

use super::Scan;
use crate::model::{Game, Launch};

const AMAZON_INSTALLED: &std::ffi::CStr = c"
    SELECT Id, ProductTitle, InstallDirectory
    FROM DbSet
    WHERE Installed = 1
    LIMIT 10000";

const ITCH_INSTALLED: &std::ffi::CStr = c"
    SELECT g.id, g.title, l.path, c.install_folder_name, c.custom_install_folder
    FROM caves AS c
    JOIN games AS g ON g.id = c.game_id
    LEFT JOIN install_locations AS l ON l.id = c.install_location_id
    ORDER BY c.installed_at DESC, c.id
    LIMIT 10000";

const ITCH_INSTALLED_LEGACY: &std::ffi::CStr = c"
    SELECT g.id, g.title, l.path, c.install_folder_name, NULL
    FROM caves AS c
    JOIN games AS g ON g.id = c.game_id
    JOIN install_locations AS l ON l.id = c.install_location_id
    ORDER BY c.installed_at DESC, c.id
    LIMIT 10000";

pub fn scan_amazon() -> Scan {
    let Some(data) = app_data("LOCALAPPDATA") else { return Scan::default() };
    let path = data.join(r"Amazon Games\Data\Games\Sql\GameInstallInfo.sqlite");
    database_scan("amazon", &path, amazon_games)
}

pub fn scan_itch() -> Scan {
    let Some(data) = app_data("APPDATA") else { return Scan::default() };
    let path = data.join(r"itch\db\butler.db");
    database_scan("itch", &path, itch_games)
}

/// A store whose database is there but cannot be opened or queried keeps its last known games;
/// a store that is not installed (no database) simply has none.
fn database_scan(store: &'static str, path: &Path, read: fn(sqlite::Database) -> Option<Scan>) -> Scan {
    let present = path.is_file();
    match sqlite::Database::read_only(path).and_then(read) {
        Some(scan) => scan,
        None => {
            let mut out = Scan::default();
            if present { out.store_unreadable(store, &format!("{} could not be read", path.file_name().unwrap_or_default().to_string_lossy())); }
            out
        }
    }
}

fn app_data(var: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(env::var_os(var)?);
    local_path(dir.to_str()?).then_some(dir)
}

fn local_path(value: &str) -> bool {
    if value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
        return false;
    }
    let path = Path::new(value);
    let mut parts = path.components();
    matches!(
        parts.next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    ) && parts.next() == Some(Component::RootDir)
        && !parts.any(|c| matches!(c, Component::ParentDir))
}

fn install_folder(value: &str) -> Option<String> {
    if !local_path(value) {
        return None;
    }
    let resolved = Path::new(value).canonicalize().ok()?;
    let name = resolved.to_str()?;
    if !local_path(name) || !resolved.is_dir() || resolved.file_name().is_none() {
        return None;
    }
    Some(name.strip_prefix(r"\\?\").unwrap_or(name).to_owned())
}

fn only_folder_name(value: &str) -> bool {
    let mut parts = Path::new(value).components();
    matches!(parts.next(), Some(Component::Normal(_)))
        && parts.next().is_none()
        && !value.contains(['/', '\\', ':'])
        && !value.chars().any(char::is_control)
}

fn title(value: &str) -> Option<&str> {
    let name = value.trim();
    (!name.is_empty() && name.chars().count() <= 220 && !name.chars().any(char::is_control))
        .then_some(name)
}

fn amazon_game(row: sqlite::Row<'_>) -> Option<Game> {
    let id = row.text(0)?;
    if id.is_empty() || id.len() > 160 ||
        !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')) {
        return None;
    }
    let name = title(row.text(1)?)?;
    let install_dir = install_folder(row.text(2)?)?;
    let launch = Launch::Uri { uri: format!("amazon-games://play/{id}") };
    let mut game = Game::new("amazon", id, name, launch);
    game.install_dir = Some(install_dir);
    Some(game)
}

fn itch_game(row: sqlite::Row<'_>) -> Option<Game> {
    let id = row.text(0)?.parse::<u64>().ok().filter(|id| *id > 0)?;
    let name = title(row.text(1)?)?;
    let install_dir = if let Some(custom) = row.text(4).filter(|value| !value.is_empty()) {
        install_folder(custom)?
    } else {
        let base = row.text(2)?;
        let folder = row.text(3)?;
        if !local_path(base) || !only_folder_name(folder) {
            return None;
        }
        install_folder(Path::new(base).join(folder).to_str()?)?
    };
    // The itch app selects the cave and its launch options. Aster tracks the resulting game.
    let launch = Launch::Uri { uri: format!("itch://install?game_id={id}&launch") };
    let mut game = Game::new("itch", id.to_string(), name, launch);
    game.install_dir = Some(install_dir);
    Some(game)
}

fn amazon_games(db: sqlite::Database) -> Option<Scan> {
    Some(Scan { games: db.query(AMAZON_INSTALLED, amazon_game)?, ..Default::default() })
}

fn itch_games(db: sqlite::Database) -> Option<Scan> {
    let mut games = db.query(ITCH_INSTALLED, itch_game)
        .or_else(|| db.query(ITCH_INSTALLED_LEGACY, itch_game))?;
    let mut seen = HashSet::new();
    games.retain(|game| seen.insert(game.id.clone()));
    Some(Scan { games, ..Default::default() })
}

#[derive(Debug, PartialEq)]
pub(crate) enum CaveState { Absent, Present, Playable }

/// A failed read is unknown. Only a successful query with zero rows confirms removal.
pub(crate) fn cave_state(id: &str) -> Option<CaveState> {
    let path = app_data("APPDATA")?.join(r"itch\db\butler.db");
    read_cave_state(&sqlite::Database::read_only(&path)?, id)
}

fn read_cave_state(db: &sqlite::Database, id: &str) -> Option<CaveState> {
    let game_id = id.parse::<u64>().ok().filter(|&n| n > 0 && n <= i64::MAX as u64)?;
    let rows = |custom: &str| {
        let query = std::ffi::CString::new(format!(
            "SELECT c.game_id, g.title, l.path, c.install_folder_name, {custom}
             FROM caves c LEFT JOIN games g ON g.id=c.game_id
             LEFT JOIN install_locations l ON l.id=c.install_location_id WHERE c.game_id={game_id}"
        )).ok()?;
        db.query(&query, |row| Some(itch_game(row).is_some()))
    };
    let found = rows("c.custom_install_folder").or_else(|| rows("NULL"))?;
    Some(if found.is_empty() { CaveState::Absent }
        else if found.contains(&true) { CaveState::Playable } else { CaveState::Present })
}

pub(crate) mod sqlite {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::path::Path;
    use std::ptr::{null, null_mut, NonNull};

    const OK: c_int = 0;
    const ROW: c_int = 100;
    const DONE: c_int = 101;
    const READ_ONLY: c_int = 1;
    const PRIVATE_CACHE: c_int = 0x0004_0000;

    #[link(name = "winsqlite3")]
    unsafe extern "C" {
        fn sqlite3_open_v2(name: *const c_char, db: *mut *mut c_void, flags: c_int, vfs: *const c_char) -> c_int;
        fn sqlite3_close(db: *mut c_void) -> c_int;
        fn sqlite3_busy_timeout(db: *mut c_void, ms: c_int) -> c_int;
        fn sqlite3_prepare_v2(db: *mut c_void, sql: *const c_char, bytes: c_int, stmt: *mut *mut c_void, tail: *mut *const c_char) -> c_int;
        fn sqlite3_finalize(stmt: *mut c_void) -> c_int;
        fn sqlite3_bind_text(stmt: *mut c_void, index: c_int, value: *const c_char, length: c_int, destructor: Option<unsafe extern "C" fn(*mut c_void)>) -> c_int;
        fn sqlite3_step(stmt: *mut c_void) -> c_int;
        fn sqlite3_column_text(stmt: *mut c_void, column: c_int) -> *const u8;
        fn sqlite3_column_bytes(stmt: *mut c_void, column: c_int) -> c_int;
    }

    pub struct Database(NonNull<c_void>);
    struct Statement(NonNull<c_void>);
    pub struct Row<'a>(&'a Statement);

    impl Database {
        pub fn read_only(path: &Path) -> Option<Self> {
            if !path.is_file() {
                return None;
            }
            let name = CString::new(path.to_str()?).ok()?;
            Self::open(&name, READ_ONLY | PRIVATE_CACHE)
        }

        /// An existing database opened for writing; never creates one.
        pub fn read_write(path: &Path) -> Option<Self> {
            const READ_WRITE: c_int = 2;
            if !path.is_file() {
                return None;
            }
            let name = CString::new(path.to_str()?).ok()?;
            let db = Self::open(&name, READ_WRITE | PRIVATE_CACHE)?;
            unsafe { sqlite3_busy_timeout(db.0.as_ptr(), 3000) };
            Some(db)
        }

        #[cfg(test)]
        pub(crate) fn create_fixture(path: &Path, sql: &[&CStr]) -> Self {
            const READ_WRITE: c_int = 2;
            const CREATE: c_int = 4;
            let name = CString::new(path.to_str().unwrap()).unwrap();
            let db = Self::open(&name, READ_WRITE | CREATE | PRIVATE_CACHE).unwrap();
            for statement in sql {
                assert!(db.query(statement, |_| Some(())).is_some());
            }
            db
        }

        fn open(name: &CStr, flags: c_int) -> Option<Self> {
            let mut db = null_mut();
            let status = unsafe { sqlite3_open_v2(name.as_ptr(), &mut db, flags, null()) };
            let db = Self(NonNull::new(db)?);
            if status != OK {
                return None;
            }
            unsafe { sqlite3_busy_timeout(db.0.as_ptr(), 150) };
            Some(db)
        }

        pub fn query<T>(&self, sql: &CStr, convert: impl FnMut(Row<'_>) -> Option<T>) -> Option<Vec<T>> {
            self.query_args(sql, &[], convert)
        }

        pub fn query_args<T>(&self, sql: &CStr, args: &[&str], mut convert: impl FnMut(Row<'_>) -> Option<T>) -> Option<Vec<T>> {
            let args = args.iter().map(|value| CString::new(*value)).collect::<Result<Vec<_>, _>>().ok()?;
            let mut stmt = null_mut();
            let status = unsafe { sqlite3_prepare_v2(self.0.as_ptr(), sql.as_ptr(), -1, &mut stmt, null_mut()) };
            let stmt = Statement(NonNull::new(stmt)?);
            if status != OK {
                return None;
            }

            for (index, arg) in args.iter().enumerate() {
                // The C strings outlive the prepared statement (SQLITE_STATIC).
                if unsafe { sqlite3_bind_text(stmt.0.as_ptr(), (index + 1) as c_int, arg.as_ptr(), -1, None) } != OK { return None; }
            }
            let mut rows = Vec::new();
            loop {
                match unsafe { sqlite3_step(stmt.0.as_ptr()) } {
                    ROW => rows.extend(convert(Row(&stmt))),
                    DONE => return Some(rows),
                    _ => return None,
                }
            }
        }

        #[cfg(test)]
        pub(crate) fn memory_fixture(sql: &[&CStr]) -> Self {
            const READ_WRITE: c_int = 2;
            const CREATE: c_int = 4;
            let db = Self::open(c":memory:", READ_WRITE | CREATE | PRIVATE_CACHE).unwrap();
            for statement in sql {
                assert!(db.query(statement, |_| Some(())).is_some());
            }
            db
        }
    }

    impl Row<'_> {
        pub fn text(&self, column: c_int) -> Option<&str> {
            let stmt = self.0.0.as_ptr();
            let text = unsafe { sqlite3_column_text(stmt, column) };
            if text.is_null() {
                return None;
            }
            let len = usize::try_from(unsafe { sqlite3_column_bytes(stmt, column) }).ok()?;
            if len > 4096 {
                return None;
            }
            std::str::from_utf8(unsafe { std::slice::from_raw_parts(text, len) }).ok()
        }
    }

    impl Drop for Database {
        fn drop(&mut self) {
            unsafe { sqlite3_close(self.0.as_ptr()) };
        }
    }

    impl Drop for Statement {
        fn drop(&mut self) {
            unsafe { sqlite3_finalize(self.0.as_ptr()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;

    use super::*;

    fn quote(path: &Path) -> String {
        path.to_str().unwrap().replace('\'', "''")
    }

    #[test]
    fn amazon_imports_only_installed_games_with_valid_ids() {
        let local = quote(&env::current_dir().unwrap());
        let rows = CString::new(format!(
            "INSERT INTO DbSet VALUES ('amzn1.adg.product.fixture','Fixture','{local}',1),\
             ('owned','Owned','{local}',0), ('unsafe?arg=x','Invalid','{local}',1)"
        )).unwrap();
        let db = sqlite::Database::memory_fixture(&[
            c"CREATE TABLE DbSet(Id TEXT, ProductTitle TEXT, InstallDirectory TEXT, Installed INTEGER)",
            &rows,
        ]);
        let games = amazon_games(db).unwrap().games;
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, "amazon:amzn1.adg.product.fixture");
        assert!(games[0].installed);
        assert!(matches!(&games[0].launch, Launch::Uri { uri } if uri == "amazon-games://play/amzn1.adg.product.fixture"));
    }

    #[test]
    fn itch_launches_a_safe_installed_cave_and_deduplicates_legacy_rows() {
        let cwd = env::current_dir().unwrap();
        let base = quote(cwd.parent().unwrap());
        let folder = cwd.file_name().unwrap().to_str().unwrap().replace('\'', "''");
        let location = CString::new(format!("INSERT INTO install_locations VALUES ('a','{base}')")).unwrap();
        let caves = CString::new(format!(
            "INSERT INTO caves VALUES ('1',12,'a','{folder}','2026-11-25'),\
             ('2',12,'a','{folder}','2026-11-24'),\
             ('3',13,'a','../{folder}','2026-11-23')"
        )).unwrap();
        let db = sqlite::Database::memory_fixture(&[
            c"CREATE TABLE games(id INTEGER, title TEXT)",
            c"CREATE TABLE caves(id TEXT, game_id INTEGER, install_location_id TEXT, install_folder_name TEXT, installed_at TEXT)",
            c"CREATE TABLE install_locations(id TEXT, path TEXT)",
            c"INSERT INTO games VALUES (12,'Fixture'), (13,'Invalid')",
            &location, &caves,
        ]);
        assert_eq!(read_cave_state(&db, "12"), Some(CaveState::Playable));
        assert_eq!(read_cave_state(&db, "13"), Some(CaveState::Present));
        assert_eq!(read_cave_state(&db, "14"), Some(CaveState::Absent));
        assert_eq!(read_cave_state(&db, "12 OR 1=1"), None);
        assert_eq!(read_cave_state(&sqlite::Database::memory_fixture(&[]), "12"), None);
        let games = itch_games(db).unwrap().games;
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, "itch:12");
        assert!(matches!(&games[0].launch, Launch::Uri { uri } if uri == "itch://install?game_id=12&launch"));
        assert!(!only_folder_name(r"..\Fixture"));
        assert!(!local_path(r"\\remote\share\Fixture"));
    }

    #[test]
    fn a_corrupt_database_keeps_the_store_instead_of_emptying_it() {
        // A database without the expected table: the query fails, the store is not read.
        assert!(amazon_games(sqlite::Database::memory_fixture(&[c"CREATE TABLE other(x INTEGER)"])).is_none());
        let dir = env::temp_dir().join(format!("aster-amazon-corrupt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("GameInstallInfo.sqlite");
        std::fs::write(&file, b"this is not a database").unwrap();
        let scan = database_scan("amazon", &file, amazon_games);
        assert!(scan.games.is_empty());
        assert_eq!(scan.unreadable, ["amazon"]);
        // No database at all: the client is not installed, nothing to keep.
        let missing = database_scan("amazon", &dir.join("missing.sqlite"), amazon_games);
        assert!(missing.unreadable.is_empty() && missing.games.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
