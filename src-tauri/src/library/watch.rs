//! Keeps the library current without full rescans. Store clients write what they have installed
//! to a handful of folders and registry keys; Windows tells us when one of them changes, and only
//! the store whose data changed is read again, once its client has finished writing.
//!
//! The approach (kernel change notifications on folders and keys, a settle delay for bursts of
//! writes, rescanning only the affected store) follows launchme by uxandai.

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::model::Game;

static FULL_SCANS: AtomicUsize = AtomicUsize::new(0);
static FULL_SCAN_GENERATION: AtomicUsize = AtomicUsize::new(0);

/// Held for the length of a full rescan. A store refresh that overlaps one is dropped and tried
/// again afterwards, so an older scan never overwrites a newer one.
pub(crate) struct FullScan(());

impl FullScan {
    pub(crate) fn start() -> Self {
        FULL_SCANS.fetch_add(1, Ordering::SeqCst);
        FULL_SCAN_GENERATION.fetch_add(1, Ordering::SeqCst);
        FullScan(())
    }
}

impl Drop for FullScan {
    fn drop(&mut self) {
        FULL_SCAN_GENERATION.fetch_add(1, Ordering::SeqCst);
        FULL_SCANS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// None while a full rescan runs; otherwise a value that changes whenever one starts or ends.
#[cfg_attr(not(windows), allow(dead_code))]
fn full_scan_epoch() -> Option<usize> {
    (FULL_SCANS.load(Ordering::SeqCst) == 0).then(|| FULL_SCAN_GENERATION.load(Ordering::SeqCst))
}

/// Collects the stores whose files changed and says when to rescan them: once nothing has
/// changed for `quiet` (clients write many files in a row), or at the latest `limit` after the
/// first change, so a long download still shows up now and then.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct Debounce {
    quiet: Duration,
    limit: Duration,
    first: Option<Instant>,
    last: Option<Instant>,
    stores: BTreeSet<&'static str>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Debounce {
    pub(crate) fn new(quiet: Duration, limit: Duration) -> Self {
        Debounce { quiet, limit, first: None, last: None, stores: BTreeSet::new() }
    }

    pub(crate) fn note(&mut self, stores: &[&'static str], now: Instant) {
        if stores.is_empty() { return; }
        self.stores.extend(stores.iter().copied());
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    /// How long until `take` has something; None while nothing is pending.
    pub(crate) fn wait(&self, now: Instant) -> Option<Duration> {
        let (first, last) = (self.first?, self.last?);
        let due = (last + self.quiet).min(first + self.limit);
        Some(due.saturating_duration_since(now))
    }

    /// The stores to rescan now, or nothing if they are still being written to.
    pub(crate) fn take(&mut self, now: Instant) -> Vec<&'static str> {
        if self.wait(now) != Some(Duration::ZERO) { return Vec::new(); }
        self.first = None;
        self.last = None;
        std::mem::take(&mut self.stores).into_iter().collect()
    }
}

/// Replaces the games of `stores` in `library` with a fresh scan of those stores. Apps and games
/// added by hand are left alone. False, and nothing touched, when the scan found the same games.
pub(crate) fn merge_stores(library: &mut Vec<Game>, stores: &[&str], mut fresh: Vec<Game>) -> bool {
    let ours = |game: &Game| stores.contains(&game.source.as_str()) && !game.is_app()
        && !game.id.starts_with("app:") && !game.id.starts_with("custom:");
    fresh.retain(|game| ours(game));
    let mut seen = HashSet::new();
    fresh.retain(|game| seen.insert(game.id.clone()));
    if fingerprint(library.iter().filter(|game| ours(game))) == fingerprint(fresh.iter()) {
        return false;
    }
    library.retain(|game| !ours(game));
    library.extend(fresh);
    library.sort_by_cached_key(|game| super::sort_key(&game.name));
    true
}

fn fingerprint<'a>(games: impl Iterator<Item = &'a Game>) -> Vec<(String, String)> {
    let mut list: Vec<_> = games.map(|game| (game.id.clone(), serde_json::to_string(game).unwrap_or_default())).collect();
    list.sort();
    list
}

#[cfg(windows)]
pub(crate) use native::{refresh_now, start};

#[cfg(not(windows))]
pub(crate) fn start(_app: tauri::AppHandle) {}

#[cfg(not(windows))]
pub(crate) fn refresh_now(_app: &tauri::AppHandle, _stores: &[&'static str]) {}

#[cfg(windows)]
mod native {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use tauri::{AppHandle, Emitter, Manager};
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::Storage::FileSystem::{
        FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
        FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    };
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_NOTIFY,
        KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME, REG_NOTIFY_THREAD_AGNOSTIC,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE};

    use super::{full_scan_epoch, merge_stores, Debounce};
    use crate::store::{AppState, Sources};

    const QUIET: Duration = Duration::from_millis(1500);
    const LIMIT: Duration = Duration::from_secs(8);
    /// WaitForMultipleObjects takes at most 64 handles.
    const MAX_SOURCES: usize = 63;
    /// Only when there is nothing at all to watch, or waiting failed: look again later.
    const IDLE_LOOK: Duration = Duration::from_secs(300);
    const FILE_CHANGES: u32 = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE;
    const KEY_CHANGES: u32 = REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET;
    const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Hive { Machine, User }

    #[derive(Clone, PartialEq, Eq, Debug)]
    enum Place { Folder(PathBuf), Key(Hive, String, u32) }

    #[derive(Clone, PartialEq, Eq, Debug)]
    struct Target { place: Place, subtree: bool, filter: u32 }

    /// A folder that doesn't exist yet (a store installed later) is followed through its nearest
    /// existing parent, for new subfolders only; the set is rebuilt after every change.
    fn folder_target(folder: PathBuf) -> Option<Target> {
        if folder.is_dir() {
            return Some(Target { place: Place::Folder(folder), subtree: false, filter: FILE_CHANGES });
        }
        let parent = folder.ancestors().skip(1).find(|dir| dir.is_dir())?;
        Some(Target { place: Place::Folder(parent.to_path_buf()), subtree: false, filter: FILE_NOTIFY_CHANGE_DIR_NAME })
    }

    /// The same for a registry key: its nearest existing parent, for new subkeys only.
    fn key_target(hive: Hive, path: &str, view: u32) -> Option<Target> {
        let mut at = path;
        let mut exact = true;
        loop {
            if let Some(key) = open_key(hive, at, view) {
                unsafe { RegCloseKey(key) };
                return Some(if exact {
                    Target { place: Place::Key(hive, at.to_owned(), view), subtree: true, filter: KEY_CHANGES }
                } else {
                    Target { place: Place::Key(hive, at.to_owned(), view), subtree: false, filter: REG_NOTIFY_CHANGE_NAME }
                });
            }
            at = at.rsplit_once('\\')?.0;
            exact = false;
        }
    }

    /// What each store reads in library::scan_all, and which stores to rescan when it changes.
    /// Xbox isn't here: its games come from the package list and a PowerShell query, which a
    /// full rescan still covers.
    fn wanted() -> Vec<(Target, Vec<&'static str>)> {
        let mut out: Vec<(Target, Vec<&'static str>)> = Vec::new();
        let mut add = |target: Option<Target>, store: &'static str| {
            let Some(target) = target else { return };
            match out.iter_mut().find(|(known, _)| *known == target) {
                Some((_, stores)) => if !stores.contains(&store) { stores.push(store) },
                None => out.push((target, vec![store])),
            }
        };
        for folder in super::super::steam::watched_folders() {
            add(folder_target(folder), "steam");
        }
        for folder in super::super::epic::watched_folders() {
            add(folder_target(folder), "epic");
        }
        // The databases amazon_itch.rs opens, with their journal files beside them.
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            add(folder_target(Path::new(&local).join(r"Amazon Games\Data\Games\Sql")), "amazon");
        }
        if let Some(roaming) = std::env::var_os("APPDATA") {
            add(folder_target(Path::new(&roaming).join(r"itch\db")), "itch");
        }
        add(key_target(Hive::Machine, r"SOFTWARE\WOW6432Node\GOG.com\Games", 0), "gog");
        add(key_target(Hive::Machine, r"SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs", 0), "ubisoft");
        // EA and Battle.net games are found through their uninstall entries.
        for (hive, view) in [(Hive::Machine, KEY_WOW64_64KEY), (Hive::Machine, KEY_WOW64_32KEY), (Hive::User, 0)] {
            let target = key_target(hive, UNINSTALL, view);
            add(target.clone(), "ea");
            add(target, "battlenet");
        }
        out
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open_key(hive: Hive, path: &str, view: u32) -> Option<HKEY> {
        let root = match hive { Hive::Machine => HKEY_LOCAL_MACHINE, Hive::User => HKEY_CURRENT_USER };
        let path = wide(path);
        let mut key: HKEY = std::ptr::null_mut();
        let opened = unsafe { RegOpenKeyExW(root, path.as_ptr(), 0, KEY_NOTIFY | view, &mut key) };
        (opened == ERROR_SUCCESS && !key.is_null()).then_some(key)
    }

    /// One armed notification. Folder handles stay signalled until FindNextChangeNotification;
    /// key events are manual-reset and armed again by hand.
    struct Source { target: Target, stores: Vec<&'static str>, handle: HANDLE, key: Option<HKEY> }

    impl Source {
        fn open(target: Target, stores: Vec<&'static str>) -> Option<Self> {
            match &target.place {
                Place::Folder(folder) => {
                    let path = wide(&folder.to_string_lossy());
                    let handle = unsafe { FindFirstChangeNotificationW(path.as_ptr(), target.subtree as i32, target.filter) };
                    if handle == INVALID_HANDLE_VALUE || handle.is_null() { return None; }
                    Some(Source { target, stores, handle, key: None })
                }
                Place::Key(hive, path, view) => {
                    let key = open_key(*hive, path, *view)?;
                    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
                    if event.is_null() {
                        unsafe { RegCloseKey(key) };
                        return None;
                    }
                    let source = Source { target, stores, handle: event, key: Some(key) };
                    source.rearm().then_some(source)
                }
            }
        }

        fn rearm(&self) -> bool {
            match self.key {
                None => unsafe { FindNextChangeNotification(self.handle) != 0 },
                Some(key) => unsafe {
                    ResetEvent(self.handle);
                    RegNotifyChangeKeyValue(key, self.target.subtree as i32, self.target.filter | REG_NOTIFY_THREAD_AGNOSTIC,
                        self.handle, 1) == ERROR_SUCCESS
                },
            }
        }
    }

    impl Drop for Source {
        fn drop(&mut self) {
            unsafe {
                match self.key {
                    None => { FindCloseChangeNotification(self.handle); }
                    Some(key) => { RegCloseKey(key); CloseHandle(self.handle); }
                }
            }
        }
    }

    /// Keeps the watches that are still wanted, so nothing written meanwhile is missed, and
    /// opens the new ones (another Steam library, a store installed since).
    fn rebuild(sources: &mut Vec<Source>) {
        let wanted = wanted();
        sources.retain(|source| wanted.iter().any(|(target, _)| *target == source.target));
        for (target, stores) in wanted {
            if let Some(source) = sources.iter_mut().find(|source| source.target == target) {
                source.stores = stores;
                continue;
            }
            if sources.len() >= MAX_SOURCES { break; }
            if let Some(source) = Source::open(target, stores) {
                sources.push(source);
            }
        }
    }

    /// Blocks until a source fires or `timeout` passes; the indices of every source that fired.
    fn wait(sources: &[Source], timeout: Option<Duration>) -> Vec<usize> {
        if sources.is_empty() {
            std::thread::sleep(timeout.unwrap_or(IDLE_LOOK));
            return Vec::new();
        }
        let handles: Vec<HANDLE> = sources.iter().map(|source| source.handle).collect();
        let ms = timeout.map_or(INFINITE, |d| d.as_millis().min(u128::from(INFINITE - 1)) as u32);
        let result = unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, ms) };
        if result == WAIT_TIMEOUT { return Vec::new(); }
        if result == WAIT_FAILED {
            std::thread::sleep(timeout.unwrap_or(IDLE_LOOK));
            return Vec::new();
        }
        handles.iter().enumerate()
            .filter(|(_, handle)| unsafe { WaitForSingleObject(**handle, 0) } == WAIT_OBJECT_0)
            .map(|(index, _)| index).collect()
    }

    pub(crate) fn start(app: AppHandle) {
        let spawned = std::thread::Builder::new().name("library-watch".into()).spawn(move || run(app));
        if let Err(error) = spawned {
            crate::log::warn(&format!("library watch: {error}"));
        }
    }

    fn run(app: AppHandle) {
        let mut sources = Vec::new();
        rebuild(&mut sources);
        crate::log::info(&format!("library watch: {} folders and keys", sources.len()));
        let mut pending = Debounce::new(QUIET, LIMIT);
        loop {
            let fired = wait(&sources, pending.wait(Instant::now()));
            let now = Instant::now();
            let mut broken = Vec::new();
            for index in fired {
                pending.note(&sources[index].stores, now);
                // A folder that was deleted or a drive that went away can't be armed again.
                if !sources[index].rearm() { broken.push(index); }
            }
            for index in broken.iter().rev() {
                sources.remove(*index);
            }
            let stores = pending.take(Instant::now());
            if !stores.is_empty() {
                if !refresh(&app, &stores) {
                    pending.note(&stores, Instant::now());
                }
                rebuild(&mut sources);
            } else if !broken.is_empty() || sources.is_empty() {
                rebuild(&mut sources);
            }
        }
    }

    fn enabled(sources: &Sources, store: &str) -> bool {
        match store {
            "steam" => sources.steam,
            "epic" => sources.epic,
            "gog" => sources.gog,
            "ubisoft" => sources.ubisoft,
            "amazon" => sources.amazon,
            "ea" => sources.ea,
            "battlenet" => sources.battlenet,
            "itch" => sources.itch,
            _ => false,
        }
    }

    /// Reads `stores` again at once, e.g. when a game has finished moving. A full rescan running
    /// meanwhile reads them anyway.
    pub(crate) fn refresh_now(app: &AppHandle, stores: &[&'static str]) {
        let _ = refresh(app, stores);
    }

    /// Rescans `stores` and merges them into the cached library, like the full rescan in lib.rs
    /// does for every store. False when a full rescan overlapped: try again once it's over.
    fn refresh(app: &AppHandle, stores: &[&'static str]) -> bool {
        let Some(epoch) = full_scan_epoch() else { return false };
        let state = app.state::<AppState>();
        let (settings, steam_profile) = {
            let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
            (user.settings.clone(), crate::accounts::steam_identity(&user.accounts).1)
        };
        let stores: Vec<&str> = stores.iter().copied().filter(|store| enabled(&settings.sources, store)).collect();
        if stores.is_empty() { return true; }
        let started = Instant::now();
        let mut scan = super::super::scan_only(&settings, &stores, steam_profile);
        // Games Aster installed itself for these stores, as in the full rescan.
        let mut only = settings.sources.clone();
        only.epic &= stores.contains(&"epic");
        only.gog &= stores.contains(&"gog");
        only.amazon &= stores.contains(&"amazon");
        crate::store_game_operations::scan_installed(app, &mut scan.games, &only);
        crate::allow_assets(app, &scan.asset_dirs);
        let changed = {
            let mut cache = state.cache.lock().unwrap_or_else(|e| e.into_inner());
            let mut user = state.user.lock().unwrap_or_else(|e| e.into_inner());
            if full_scan_epoch() != Some(epoch) { return false; }
            if stores.contains(&"steam") && user.settings.sources.steam
                && (user.accounts.steam_signed_in || user.accounts.steam_account_id.is_some()) {
                // Owned games that aren't installed come from the last account list.
                crate::accounts::merge_steam(&mut scan.games, &cache.owned_steam);
            }
            // A game moving to another folder keeps the entry it had until its move is over.
            super::super::moving::hold(&cache.library, &mut scan.games, Some(stores.as_slice()));
            // A store that could not be read, wholly or in part, keeps the games it had.
            super::super::keep_last_known(&cache.library, &mut scan.games, &scan.unreadable, &scan.partial);
            let changed = merge_stores(&mut cache.library, &stores, scan.games);
            if changed {
                let t = crate::model::now();
                let mut user_changed = false;
                for game in cache.library.iter().filter(|g| g.installed && stores.contains(&g.source.as_str())) {
                    let meta = user.meta.entry(game.id.clone()).or_insert_with(|| {
                        user_changed = true;
                        // A game the scan hides by default stays hidden until the player says otherwise.
                        crate::store::GameMeta { hidden: game.hidden, ..Default::default() }
                    });
                    if meta.added_at.is_none() {
                        meta.added_at = Some(t);
                        user_changed = true;
                    }
                }
                for dir in scan.asset_dirs {
                    if !cache.asset_dirs.contains(&dir) { cache.asset_dirs.push(dir); }
                }
                if user_changed { state.save_user(&user); }
                state.save_cache(&cache);
            }
            changed
        };
        crate::log::info(&format!("library watch: {} rescanned in {} ms{}", stores.join(", "),
            started.elapsed().as_millis(), if changed { ", library updated" } else { ", no change" }));
        if changed {
            // The same signal linked folders and store accounts use: the frontend reads the library again.
            let _ = app.emit("linked-library-refreshed", ());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Launch;

    fn game(source: &str, id: &str, name: &str) -> Game {
        Game::new(source, id, name, Launch::Uri { uri: String::new() })
    }

    #[test]
    fn debounce_waits_for_quiet_and_never_past_the_limit() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut pending = Debounce::new(ms(1500), ms(8000));
        assert_eq!(pending.wait(start), None);
        assert!(pending.take(start).is_empty());

        pending.note(&["steam"], start);
        assert_eq!(pending.wait(start), Some(ms(1500)));
        assert!(pending.take(start + ms(1000)).is_empty());
        // Another write pushes the rescan back, and the stores add up.
        pending.note(&["epic", "steam"], start + ms(1000));
        assert!(pending.take(start + ms(2000)).is_empty());
        assert_eq!(pending.take(start + ms(2500)), ["epic", "steam"]);
        assert_eq!(pending.wait(start + ms(2500)), None);

        // A client that never stops writing is still rescanned at the limit.
        let mut busy = Debounce::new(ms(1500), ms(8000));
        for step in 0..10 {
            busy.note(&["steam"], start + ms(step * 1000));
        }
        assert_eq!(busy.wait(start + ms(7000)), Some(ms(1000)));
        assert_eq!(busy.take(start + ms(8000)), ["steam"]);
        assert!(busy.take(start + ms(8000)).is_empty());
    }

    #[test]
    fn merge_replaces_only_the_rescanned_store() {
        let mut library = vec![game("steam", "10", "Alpha"), game("epic", "e1", "Beta"), game("custom", "c1", "Mine")];
        let mut same = game("steam", "10", "Alpha");
        assert!(!merge_stores(&mut library, &["steam"], vec![same.clone()]));
        assert_eq!(library.len(), 3);

        same.installed = false;
        let fresh = vec![same, game("steam", "20", "Gamma"), game("epic", "e2", "Ignored")];
        assert!(merge_stores(&mut library, &["steam"], fresh));
        let ids: Vec<_> = library.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["steam:10", "epic:e1", "steam:20", "custom:c1"]);
        assert!(!library[0].installed);

        // A store whose games are all gone loses them; the others stay.
        assert!(merge_stores(&mut library, &["epic"], Vec::new()));
        assert!(library.iter().all(|g| g.source != "epic"));
        assert_eq!(library.len(), 3);
        assert!(!merge_stores(&mut library, &["epic"], Vec::new()));
    }

    #[test]
    fn merge_drops_duplicates_from_the_fresh_scan() {
        let mut library = Vec::new();
        assert!(merge_stores(&mut library, &["gog"], vec![game("gog", "1", "One"), game("gog", "1", "One again")]));
        assert_eq!(library.len(), 1);
        assert_eq!(library[0].name, "One");
    }

    #[test]
    fn a_full_scan_blocks_store_refreshes_until_it_ends() {
        let before = full_scan_epoch();
        let scan = FullScan::start();
        assert_eq!(full_scan_epoch(), None);
        drop(scan);
        let after = full_scan_epoch();
        assert!(after.is_some());
        assert_ne!(before, after);
    }
}
