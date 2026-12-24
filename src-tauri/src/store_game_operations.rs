//! Epic Games, GOG, Amazon Games and Ubisoft installs, launches and uninstalls inside Aster, natively
//! (epic_install.rs, gog_install.rs, amazon_games.rs, store_ubisoft.rs), for the accounts signed in under
//! Settings → General → Accounts. Games go to a game folder (`<folder>\<store>\<id>`): Aster's own
//! (`<data>\Games`) or one the player chose in the install dialog, marked as Aster's own;
//! installs made by the stores' own apps are never adopted or removed here.
use crate::{
    amazon_games, amazon_manifest,
    diagnostics::transfers::{self, Step},
    failure::{Code, Failure},
    install::{self, Progress},
    model::{Game, Launch},
    store::AppState,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock, Mutex,
    },
};
use tauri::{AppHandle, Emitter, Manager};

#[path = "store_disk_space.rs"]
pub(crate) mod disk_space;
#[path = "store_managed_updates.rs"]
mod managed_updates;
pub(crate) use managed_updates::{available_updates, extend_inventory, fits_beside, record_inventory, start_change, start_update, validate_inventory_paths, AvailableUpdate, Change};
#[path = "store_game_move.rs"]
mod game_move;
pub(crate) use game_move::{destinations as move_destinations, drives, epic_destinations, move_install, Drive, MoveDestination};
#[cfg(windows)]
pub(crate) use game_move::{gog_destinations, move_epic_launcher, move_gog_galaxy};
#[path = "store_amazon_updates.rs"]
mod amazon_updates;
#[path = "store_ubisoft.rs"]
mod ubisoft;
pub(crate) use ubisoft::{can_verify as ubisoft_can_verify, start_verify as ubisoft_verify};
pub(crate) use managed_updates::{can_check_files, start_file_check};

const BAD: &str = "Aster couldn't verify this installation";
/// One game already has an install, update, move or removal of its own under way. Other games
/// of the same store are free: only downloads wait for each other.
const GAME_BUSY: &str = "This game is still being installed, updated or moved. Wait for it to finish, or cancel it first.";
/// The download is whole, but the program the store names isn't in it. The files stay.
pub(crate) const PROGRAM_MISSING: Failure = Failure::fixed(Code::StoreProgramMissing, "The download finished but the game's program wasn't found");
const PROGRAM_OUTSIDE: &str = "Choose a program inside the game's folder";
/// A folder being removed carries this ending until its last file is gone.
const REMOVING: &str = ".aster-removing";
const PREFIX: &str = ".aster-managed-install";
static JOBS: LazyLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = LazyLock::new(Default::default);
static EPIC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static AMAZON_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static GOG_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Also keeps every Ubisoft transfer on one Demux socket: Ubisoft allows one per account.
static UBISOFT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Game folders the player chose in the install dialog, most recent first (beside Aster's own).
const LOCATIONS: &str = "install-locations.json";
/// Downloads under way or interrupted, with what each one created: a canceled or failed download
/// (or one interrupted by a crash, then canceled) leaves nothing behind.
const PENDING: &str = "install-pending.json";
static PENDING_LOCK: Mutex<()> = Mutex::new(());
/// The install registries are read, changed and written back as a whole: one writer at a time,
/// whichever game or store it works for.
static REGISTRY_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Store {
    Epic,
    Gog,
    Amazon,
    Ubisoft,
}

/// The first entry owns the store until it has verified and published the result or
/// finished cleanup. Admission happens before spawning so task scheduling cannot reorder it.
static QUEUES: LazyLock<Mutex<HashMap<Store, Vec<String>>>> = LazyLock::new(Default::default);
static CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();

struct StoreTicket {
    app: AppHandle,
    store: Store,
    id: String,
}

impl StoreTicket {
    fn enqueue(app: &AppHandle, store: Store, id: &str, source: Option<&'static str>) -> Self {
        let mut queues = QUEUES.lock().unwrap();
        let queue = queues.entry(store).or_default();
        queue.push(id.to_owned());
        install::queued(app, id, source, queue.len() - 1);
        crate::log::info(&format!("install {id} accepted, {} ahead", queue.len() - 1));
        Self { app: app.clone(), store, id: id.into() }
    }

    async fn wait(&self, cancel: &AtomicBool) -> Result<(), Failure> {
        loop {
            let changed = CHANGED.notified();
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            if QUEUES.lock().unwrap().get(&self.store).and_then(|q| q.first()) == Some(&self.id) {
                return Ok(());
            }
            changed.await;
        }
    }
}

impl Drop for StoreTicket {
    fn drop(&mut self) {
        let mut queues = QUEUES.lock().unwrap();
        if let Some(queue) = queues.get_mut(&self.store) {
            queue.retain(|id| id != &self.id);
            for (position, id) in queue.iter().enumerate() {
                install::set_position(&self.app, id, position);
            }
        }
        CHANGED.notify_waiters();
    }
}

/// Reserve one title while opening its executable or removing it. Other titles can keep downloading.
struct GameOperation(Option<String>);
impl GameOperation {
    fn claim(id: &str) -> Result<Self, String> {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(id) {
            crate::failure::log("INFO", Code::StoreGameBusy, &format!("{id}: another operation on this game is under way"));
            return Err(GAME_BUSY.into());
        }
        jobs.insert(id.to_owned(), Arc::new(AtomicBool::new(false)));
        Ok(Self(Some(id.to_owned())))
    }

    // Serialize the paused event with start/cancel. Once it is visible,
    // a new request must claim its own job, never the finishing one.
    fn pause(&mut self, cancel: &AtomicBool, publish: impl FnOnce()) -> bool {
        let mut jobs = JOBS.lock().unwrap();
        if cancel.load(Ordering::Acquire) { return false; }
        let Some(id) = self.0.take() else { return false };
        jobs.remove(&id);
        publish();
        true
    }
}
impl Drop for GameOperation {
    fn drop(&mut self) {
        if let Some(id) = &self.0 { JOBS.lock().unwrap().remove(id); }
    }
}

pub(crate) async fn wait_for_store<'a>(
    lock: &'a tokio::sync::Mutex<()>, cancel: &AtomicBool, id: &str,
) -> Result<tokio::sync::MutexGuard<'a, ()>, Failure> {
    use std::time::{Duration, Instant};
    // Keep the same waiter across timeouts so a canceled job can leave the queue promptly
    // without changing the order of the remaining jobs.
    let mut waiting = std::pin::pin!(lock.lock());
    let mut log_at = Instant::now() + Duration::from_secs(30);
    loop {
        if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
        if let Ok(guard) = tokio::time::timeout(Duration::from_millis(500), &mut waiting).await {
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            return Ok(guard);
        }
        if Instant::now() >= log_at {
            crate::log::info(&format!("install {id} queued behind another store operation"));
            log_at = Instant::now() + Duration::from_secs(300);
        }
    }
}

impl Store {
    async fn wait(self, cancel: &AtomicBool, id: &str) -> Result<tokio::sync::MutexGuard<'static, ()>, Failure> {
        wait_for_store(self.lock(), cancel, id).await
    }

    fn lock(self) -> &'static tokio::sync::Mutex<()> {
        match self {
            Self::Epic => &EPIC_LOCK,
            Self::Gog => &GOG_LOCK,
            Self::Amazon => &AMAZON_LOCK,
            Self::Ubisoft => &UBISOFT_LOCK,
        }
    }
}

fn provider(game: &Game) -> Option<Store> {
    let id = game.source_id.as_str();
    let forbidden = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if id.is_empty()
        || id.len() > 160
        || !id.as_bytes()[0].is_ascii_alphanumeric()
        || id.ends_with('.')
        || forbidden.contains(&id.split('.').next()?.to_ascii_uppercase().as_str())
        || !id.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
        || game.id != format!("{}:{id}", game.source)
    {
        return None;
    }
    match game.source.as_str() {
        "epic" => Some(Store::Epic),
        "gog" if id.bytes().all(|b| b.is_ascii_digit()) && id.len() <= 20 => Some(Store::Gog),
        // Claims for other launchers ("web.…") have nothing to download from Amazon.
        "amazon" if !id.starts_with("web.") => Some(Store::Amazon),
        // Ubisoft Connect's numeric game id, the one `uplay://launch` takes.
        "ubisoft" if id.bytes().all(|b| b.is_ascii_digit()) && id.len() <= 10 => Some(Store::Ubisoft),
        _ => None,
    }
}

/// Whether this store game is one Aster installs itself. Epic and Amazon games always are (signed
/// in or not: the page then says to sign in); GOG and Ubisoft games when that account is signed in
/// to Aster (`signed_in`), otherwise GOG Galaxy and Ubisoft Connect install them as before
/// (external_installs.rs).
pub(crate) fn installable_with(game: &Game, signed_in: bool) -> bool {
    match provider(game) {
        Some(Store::Gog | Store::Ubisoft) => signed_in,
        Some(_) => true,
        None => false,
    }
}
/// An interrupted Aster download still belongs to Aster after sign-out.
/// The install command checks the session again before resuming.
pub(crate) fn pending_signed_in(data: &Path) -> HashSet<String> {
    let _guard = PENDING_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    read_pending(data).into_keys().filter(|id| id.starts_with("gog:") || id.starts_with("ubisoft:")).collect()
}

pub(crate) fn handles_install(game: &Game, signed_in: bool, interrupted: &HashSet<String>) -> bool {
    installable_with(game, signed_in || (!game.installed && interrupted.contains(&game.id)))
}

pub(crate) fn installable(state: &AppState, game: &Game) -> bool {
    let needs_session = matches!(game.source.as_str(), "gog" | "ubisoft");
    let session = match game.source.as_str() {
        "gog" => gog_signed_in(state),
        "ubisoft" => crate::ubisoft_direct::signed_in(state),
        _ => false,
    };
    if !needs_session || session || game.installed {
        return installable_with(game, session);
    }
    handles_install(game, false, &pending_signed_in(state.dir()))
}
fn gog_signed_in(state: &AppState) -> bool {
    state.user.lock().unwrap().accounts.external_store_sessions.contains_key("gog")
}

/// Game folders chosen in the install dialog, most recent first.
fn chosen_roots(app: &AppHandle) -> Vec<PathBuf> {
    let file = app.state::<AppState>().dir().join(LOCATIONS);
    fs::read(file).ok().and_then(|d| serde_json::from_slice::<Vec<String>>(&d).ok()).unwrap_or_default()
        .into_iter().map(PathBuf::from).filter(|p| p.is_absolute()).collect()
}
fn remember_root(app: &AppHandle, root: &Path) -> Result<(), String> {
    static ROOTS: Mutex<()> = Mutex::new(());
    let _guard = ROOTS.lock().unwrap_or_else(|e| e.into_inner());
    let mut roots = chosen_roots(app);
    roots.retain(|p| p != root);
    roots.insert(0, root.to_owned());
    // This is also the list of roots used to locate installed games. Never evict an older drive.
    let list: Vec<String> = roots.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let file = app.state::<AppState>().dir().join(LOCATIONS);
    let tmp = file.with_extension("json.new");
    fs::write(&tmp, serde_json::to_vec_pretty(&list).map_err(|_| BAD)?).and_then(|_| fs::rename(&tmp, &file)).map_err(|_| BAD.into())
}

/// The folder used for the last install (Settings: `aster.installFolder`), which the install dialog
/// suggests again.
fn last_folder(app: &AppHandle) -> Option<PathBuf> {
    let state = app.state::<AppState>();
    let raw = state.user.lock().unwrap().settings.aster.as_ref()?.get("installFolder")?.as_str()?.to_owned();
    checked_root(&raw).ok()
}

/// Where Aster's games are: the folder for new installs (`%LOCALAPPDATA%\Aster\Games`) first, then
/// the one earlier versions installed into, where those games stay, then the folders the player
/// chose in the install dialog.
fn install_roots(app: &AppHandle) -> Vec<PathBuf> {
    let mut roots = crate::paths::get().game_roots();
    for root in chosen_roots(app).into_iter().chain(last_folder(app)) {
        if !roots.contains(&root) { roots.push(root); }
    }
    roots
}
/// The folder the install dialog suggests: the last one used, else the last one chosen before
/// Aster kept it in Settings, else Aster's own.
fn default_root(app: &AppHandle) -> PathBuf {
    last_folder(app).or_else(|| chosen_roots(app).into_iter().find(|p| p.is_dir()))
        .unwrap_or_else(|| crate::paths::get().game_roots()[0].clone())
}
/// The folder a game installs into: the one chosen in the install dialog, else where part of it
/// already is (an update or a resumed download), otherwise the one for new installs.
fn install_root(app: &AppHandle, g: &Game, chosen: Option<&Path>) -> PathBuf {
    if let Some(root) = chosen { return root.to_owned(); }
    if let Some(record) = pending_for(app, &g.id) { return PathBuf::from(record.root); }
    let roots = install_roots(app);
    roots.iter().find(|base| desired(base, g).join(PREFIX).is_file()).cloned().unwrap_or_else(|| default_root(app))
}

/// A folder picked in the install dialog: an existing, ordinary folder given by its full path.
fn checked_root(raw: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(raw.trim());
    if raw.trim().is_empty() || !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Choose a folder on this PC for the game".into());
    }
    if !path.is_dir() || !ordinary(&path) { return Err("Aster can't install games in this folder".into()); }
    Ok(path)
}

/// What the install dialog chose: the game folder and the game's language.
#[derive(Default, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallChoice {
    pub location: Option<String>,
    pub language: Option<String>,
    pub xbox_volume_id: Option<String>,
    /// The game's program, picked by the player after a download whose own program wasn't found.
    pub program: Option<String>,
    /// The store's own client installs it: the player chose it, or Aster's own install of this game didn't
    /// work. Andrea, 23 Dec: when Aster's own way fails, the right screen of the other program opens, in
    /// front and driven by mouse, keyboard or pad, so nobody is left stuck.
    #[serde(default)]
    pub client: bool,
}

/// What the install dialog offers for one game.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallOptions {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    steam_libraries: Vec<crate::steam_install::SteamLibrary>,
    /// The suggested game folder (Aster adds `<store>\<id>` inside it).
    location: String,
    /// Free space there, when Windows says.
    free_bytes: Option<u64>,
    /// Languages to choose from (codes like `it-IT`); none when the store has no choice to make.
    languages: Vec<String>,
    language: Option<String>,
    language_locked: bool,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    size_by_language: std::collections::BTreeMap<String, u64>,
    /// Whether the language is chosen at install time (GOG: other languages aren't downloaded)
    /// rather than passed to the game at launch (Epic).
    downloads_language: bool,
    /// Bytes on disk, when the store says before downloading.
    size_bytes: Option<u64>,
    /// Bytes an interrupted download of this game already has in `location`: they count as room.
    partial_bytes: Option<u64>,
}

/// Languages Epic's games read from the `-epiclocale` launch parameter.
pub(crate) const EPIC_LANGUAGES: [&str; 16] = ["ar", "de", "en", "es-ES", "es-MX", "fr", "it", "ja", "ko", "pl", "pt-BR", "ru", "th", "tr", "zh-Hans", "zh-Hant"];

pub(crate) fn epic_language(app_language: &str) -> String {
    let lower = app_language.to_ascii_lowercase();
    let primary = lower.split(['-', '_']).next().unwrap_or_default().to_owned();
    EPIC_LANGUAGES.iter().find(|l| l.eq_ignore_ascii_case(&lower)).or_else(|| match primary.as_str() {
        "es" => Some(&"es-ES"), "pt" => Some(&"pt-BR"), "zh" => Some(&"zh-Hans"),
        _ => EPIC_LANGUAGES.iter().find(|l| **l == primary),
    }).unwrap_or(&"en").to_string()
}

/// Free bytes on the drive holding `dir`.
pub(crate) fn free_bytes(dir: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
        };
        if ok != 0 { return Some(free); }
    }
    let _ = dir;
    None
}

/// The install dialog's choices for a game Aster installs itself.
pub(crate) async fn options(app: &AppHandle, g: &Game, app_language: &str) -> Result<InstallOptions, String> {
    if g.source == "steam" {
        let steam_libraries = crate::steam_install::libraries().await?;
        let preferred = steam_libraries.iter().find(|item| item.is_default)
            .or_else(|| steam_libraries.first()).ok_or("No Steam library available")?;
        return Ok(InstallOptions {
            location: preferred.location.clone(), free_bytes: preferred.free_bytes, steam_libraries,
            languages: vec![], language: None, language_locked: false, size_by_language: Default::default(),
            downloads_language: false, size_bytes: g.size_bytes, partial_bytes: None,
        });
    }
    let store = provider(g).ok_or(BAD)?;
    if !signed_in(app, g) { return Err(sign_in_needed(g).into()); }
    let roots = install_roots(app);
    let pending = pending_for(app, &g.id);
    let partial = pending.as_ref().map(|r| PathBuf::from(&r.root))
        .or_else(|| roots.iter().find(|base| desired(base, g).join(PREFIX).is_file()).cloned());
    let partial_dir = partial.as_ref().map(|base| desired(base, g));
    let language_locked = store == Store::Gog && partial.is_some();
    let root = partial.unwrap_or_else(|| default_root(app));
    let target = root.clone();
    let (partial_bytes, free) = tauri::async_runtime::spawn_blocking(move || {
        let partial = partial_dir.as_deref().map(disk_space::estimate).filter(|n| *n > 0);
        let free = target.ancestors().find(|p| p.is_dir()).and_then(|path| disk_space::available(path, None));
        (partial, free)
    }).await.map_err(|_| BAD)?;
    let (languages, language, size, size_by_language) = match store {
        // Epic's launch locale is separate from the publisher's selective-download tags.
        Store::Epic => (Vec::new(), Some(epic_language(app_language)), None, Default::default()),
        Store::Gog => {
            let previous = pending.as_ref().and_then(|r| r.language.as_deref());
            let preferred = if language_locked { "en" } else { app_language };
            let choices = crate::gog_install::options(&app.state::<AppState>(), g, previous, preferred).await?;
            (choices.available, choices.selected, Some(choices.size).filter(|s| *s > 0), choices.sizes)
        }
        Store::Amazon | Store::Ubisoft => (Vec::new(), None, None, Default::default()),
    };
    Ok(InstallOptions { steam_libraries: vec![], location: root.to_string_lossy().into_owned(), free_bytes: free, languages, language,
        language_locked, size_by_language, downloads_language: store == Store::Gog,
        size_bytes: size.or(g.size_bytes), partial_bytes })
}
fn checked_path_any(roots: &[PathBuf], g: &Game, row: &Value) -> Option<PathBuf> {
    roots.iter().find_map(|base| checked_path(base, g, row))
}
fn install_info_any(roots: &[PathBuf], g: &Game, row: &Value) -> Option<(PathBuf, PathBuf)> {
    roots.iter().find_map(|base| install_info(base, g, row))
}
fn desired(base: &Path, g: &Game) -> PathBuf {
    base.join(&g.source).join(&g.source_id)
}

fn epic_registry_paths(dir: &Path) -> Vec<PathBuf> {
    vec![dir.join("epic-games").join("installed.json"), dir.join("epic-legendary").join("installed.json")]
}

/// Aster's own registry for a store, then the one earlier versions kept through Legendary/Nile.
fn registries(app: &AppHandle, store: Store) -> Vec<PathBuf> {
    registry_files(app.state::<AppState>().dir(), store)
}

fn registry_files(dir: &Path, store: Store) -> Vec<PathBuf> {
    match store {
        Store::Epic => epic_registry_paths(dir),
        Store::Gog => vec![dir.join("gog-games").join("installed.json")],
        Store::Ubisoft => vec![dir.join("ubisoft-games").join("installed.json")],
        Store::Amazon => vec![amazon_games::root_in(dir).join("installed.json"), amazon_games::legacy_in(dir).join("installed.json")],
    }
}

fn parse_registry(data: &[u8], store: Store) -> Option<HashMap<String, Value>> {
    let data: Value = serde_json::from_slice(data).ok()?;
    match store {
        Store::Amazon => data.as_array()?.iter().map(|row| Some((row["id"].as_str()?.to_owned(), row.clone()))).collect(),
        Store::Epic | Store::Gog | Store::Ubisoft => Some(data.as_object()?.iter().map(|(id, row)| (id.clone(), row.clone())).collect()),
    }
}

fn read_registry(app: &AppHandle, store: Store) -> HashMap<String, Value> {
    read_registry_paths(&registries(app, store), store)
}

fn read_registry_paths(paths: &[PathBuf], store: Store) -> HashMap<String, Value> {
    let mut rows = HashMap::new();
    // The legacy registry first: Aster's own wins.
    for path in paths.iter().rev() {
        rows.extend(fs::read(path).ok().and_then(|d| parse_registry(&d, store)).unwrap_or_default());
    }
    rows
}

pub(crate) fn epic_install_namespace(state: &AppState, id: &str) -> Option<String> {
    let rows = read_registry_paths(&epic_registry_paths(state.dir()), Store::Epic);
    rows.get(id)?.get("namespace")?.as_str().map(str::to_owned)
}

/// Catalog identity for the same installation that is about to be played.
pub(crate) fn epic_cloud_catalog(state: &AppState, game: &Game, install: &Path) -> Option<(String, String)> {
    let rows = read_registry_paths(&epic_registry_paths(state.dir()), Store::Epic);
    let row = rows.get(&game.source_id)?;
    if Path::new(row.get("install_path")?.as_str()?).canonicalize().ok()? != install.canonicalize().ok()? {
        return None;
    }
    let namespace = row.get("namespace")?.as_str()?.to_owned();
    let item = row.get("catalog_item_id")?.as_str()?.to_owned();
    Some((namespace, item))
}

/// An installed game Aster manages: its folder and its registry row.
pub(crate) fn managed_row(app: &AppHandle, g: &Game) -> Option<(PathBuf, Value)> {
    let store = provider(g)?;
    if !g.installed || !g.managed_install || matches!(store, Store::Amazon | Store::Ubisoft) { return None; }
    let row = read_registry(app, store).remove(&g.source_id)?;
    let (dir, _) = install_info_any(&install_roots(app), g, &row)?;
    Some((dir, row))
}

/// The language an installed Epic game is started in (`-epiclocale`): its files are all on the
/// disk, so another language takes effect the next time it starts.
pub(crate) fn set_epic_language(app: &AppHandle, g: &Game, language: &str) -> Result<(), String> {
    if provider(g) != Some(Store::Epic) { return Err(BAD.into()); }
    let (_, mut row) = managed_row(app, g).ok_or(BAD)?;
    row["language"] = Value::String(language.to_owned());
    write_registry(app, Store::Epic, &g.source_id, Some(row))
}

/// Keeps the selective-download tags read for an Epic game installed before Aster recorded them,
/// so the manifest is read only once.
pub(crate) fn set_epic_install_tags(app: &AppHandle, g: &Game, tags: &[String]) -> Result<(), String> {
    if provider(g) != Some(Store::Epic) { return Err(BAD.into()); }
    let (_, mut row) = managed_row(app, g).ok_or(BAD)?;
    row["install_tags"] = Value::from(tags.to_vec());
    write_registry(app, Store::Epic, &g.source_id, Some(row))
}

/// Rewrites one store's registries with `id` set to `row`, or removed when `row` is None.
fn write_registry(app: &AppHandle, store: Store, id: &str, row: Option<Value>) -> Result<(), String> {
    let _writer = REGISTRY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for (i, path) in registries(app, store).iter().enumerate() {
        let exists = path.is_file();
        if i == 1 && !exists { continue; }
        let mut rows = if exists { fs::read(path).ok().and_then(|d| parse_registry(&d, store)).ok_or(BAD)? } else { HashMap::new() };
        let changed = match (&row, i) {
            (Some(value), 0) => { rows.insert(id.to_owned(), value.clone()); true }
            _ => rows.remove(id).is_some(),
        };
        if !changed { continue; }
        let data = match store {
            Store::Epic | Store::Gog | Store::Ubisoft => serde_json::to_vec_pretty(&rows.into_iter().collect::<serde_json::Map<_, _>>()),
            Store::Amazon => serde_json::to_vec_pretty(&rows.into_values().collect::<Vec<_>>()),
        }.map_err(|_| BAD)?;
        if let Some(parent) = path.parent() { fs::create_dir_all(parent).map_err(|_| BAD)?; }
        let tmp = path.with_extension("json.new");
        fs::write(&tmp, data).and_then(|_| fs::rename(&tmp, path)).map_err(|_| BAD)?;
    }
    Ok(())
}

fn ordinary(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !crate::replaced_media::reparse_point(&m))
}
fn checked_path(base: &Path, g: &Game, row: &Value) -> Option<PathBuf> {
    provider(g)?;
    let dir = managed_updates::registered_path(base, g, row)?;
    if ![base, dir.parent()?, &dir].iter().all(|p| ordinary(p)) || !dir.is_dir() {
        return None;
    }
    if fs::read_to_string(dir.join(PREFIX)).ok()?.as_str() != g.id {
        return None;
    }
    let actual = row.get(if g.source == "amazon" { "path" } else { "install_path" })?.as_str()?;
    (fs::canonicalize(actual).ok()? == fs::canonicalize(&dir).ok()?).then_some(dir)
}
pub(crate) fn checked_exe(dir: &Path, raw: &str) -> Option<PathBuf> {
    let value = raw.replace('\\', "/");
    let mut p = dir.to_owned();
    for part in Path::new(&value).components() {
        match part {
            Component::Normal(child) => p.push(child),
            Component::CurDir => continue,
            _ => return None,
        }
        if !ordinary(&p) {
            return None;
        }
    }
    (p.is_file()
        && p.extension()?.eq_ignore_ascii_case("exe")
        && p.canonicalize().ok()?.starts_with(dir.canonicalize().ok()?))
    .then_some(p)
}

/// The launch plan an Amazon game ships in fuel.json: program, arguments, working folder.
fn amazon_plan(dir: &Path) -> Option<(PathBuf, Vec<String>, PathBuf)> {
    let fuel = dir.join("fuel.json");
    if ordinary(&fuel) {
        if let Some(plan) = fs::read_to_string(&fuel).ok().and_then(|t| amazon_manifest::fuel(&t)) {
            let exe = checked_exe(dir, &plan.command)?;
            let cwd = plan.working_dir.as_deref().and_then(|w| {
                let parts = amazon_manifest::safe_relative(w)?;
                Some(parts.iter().fold(dir.to_owned(), |p, s| p.join(s)))
            }).filter(|p| p.is_dir()).unwrap_or_else(|| dir.to_owned());
            return Some((exe, plan.args, cwd));
        }
    }
    // Installs from earlier versions recorded the program Nile resolved.
    let record = dir.join(".aster-managed-command");
    if !ordinary(&record) { return None; }
    Some((checked_exe(dir, &fs::read_to_string(record).ok()?)?, Vec::new(), dir.to_owned()))
}

fn install_info(base: &Path, g: &Game, row: &Value) -> Option<(PathBuf, PathBuf)> {
    let dir = checked_path(base, g, row)?;
    let exe = if g.source == "amazon" {
        amazon_plan(&dir)?.0
    } else {
        checked_exe(&dir, row.get("executable")?.as_str()?)?
    };
    Some((dir, exe))
}
fn persist_info(g: &mut Game, dir: PathBuf, exe: PathBuf, row: &Value) {
    g.installed = true;
    g.managed_install = true;
    g.install_dir = Some(dir.to_string_lossy().into_owned());
    if let Some(name) = exe.file_name().and_then(|s| s.to_str()) {
        if !g.exe_names.iter().any(|s| s.eq_ignore_ascii_case(name)) {
            g.exe_names.push(name.to_owned())
        }
    }
    g.size_bytes = row
        .get(if g.source == "amazon" { "size" } else { "install_size" })
        .and_then(Value::as_u64)
        .or(g.size_bytes);
    g.launch = Launch::Exe {
        path: exe.to_string_lossy().into_owned(),
        args: Vec::new(),
        cwd: g.install_dir.clone(),
    };
}
pub(crate) fn apply_installed(app: &AppHandle, games: &mut [Game]) {
    let base = install_roots(app);
    for (store, name) in [(Store::Epic, "epic"), (Store::Gog, "gog"), (Store::Amazon, "amazon"), (Store::Ubisoft, "ubisoft")] {
        let entries = read_registry(app, store);
        for g in games.iter_mut().filter(|g| g.source == name) {
            if let Some((row, (dir, exe))) = entries
                .get(&g.source_id)
                .and_then(|r| Some((r, install_info_any(&base, g, r)?)))
            {
                persist_info(g, dir, exe, row)
            }
        }
    }
}
pub(crate) fn scan_installed(app: &AppHandle, games: &mut Vec<Game>, sources: &crate::store::Sources) {
    let base = install_roots(app);
    // A Ubisoft game Aster installed is also listed by Ubisoft Connect, which Aster tells of it
    // (store_ubisoft.rs): Connect's entry for that same folder is Aster's install, one game.
    if sources.ubisoft {
        let rows = read_registry(app, Store::Ubisoft);
        for g in games.iter_mut().filter(|g| g.source == "ubisoft" && !g.managed_install) {
            let Some(row) = rows.get(&g.source_id) else { continue };
            let Some((dir, exe)) = install_info_any(&base, g, row) else { continue };
            let same = g.install_dir.as_deref().and_then(|d| fs::canonicalize(d.trim_end_matches(['\\', '/'])).ok())
                .is_some_and(|d| fs::canonicalize(&dir).ok().as_ref() == Some(&d));
            if !same { continue; }
            if g.name == g.source_id { if let Some(title) = row["title"].as_str().filter(|t| !t.is_empty()) { g.name = title.to_owned(); } }
            persist_info(g, dir, exe, row);
        }
    }
    let state = app.state::<AppState>();
    let cache = state.cache.lock().unwrap();
    let mut present: HashSet<String> = games.iter().map(|game| game.id.clone()).collect();
    for (store, name, enabled) in [(Store::Epic, "epic", sources.epic), (Store::Gog, "gog", sources.gog), (Store::Amazon, "amazon", sources.amazon),
        (Store::Ubisoft, "ubisoft", sources.ubisoft)] {
        if !enabled {
            continue;
        }
        for (id, row) in read_registry(app, store) {
            let key = format!("{name}:{id}");
            if present.contains(&key) {
                continue;
            }
            let known = cache
                .library
                .iter()
                .chain(cache.owned_external.get(name).into_iter().flatten())
                .find(|game| game.id == key);
            let title = row["title"].as_str().unwrap_or(&id);
            let Some(mut game) = known
                .cloned()
                .or_else(|| crate::external_stores::entry(name, id.clone(), title, None))
            else {
                continue;
            };
            if let Some((dir, exe)) = install_info_any(&base, &game, &row) {
                persist_info(&mut game, dir, exe, &row);
                present.insert(key);
                games.push(game);
            }
        }
    }
}

fn row_for(app: &AppHandle, g: &Game) -> Option<Value> {
    read_registry(app, provider(g)?).remove(&g.source_id)
}

pub(crate) fn managed(app: &AppHandle, g: &Game) -> bool {
    provider(g).is_some() && (!g.installed || g.managed_install)
        && row_for(app, g).is_some_and(|r| install_info_any(&install_roots(app), g, &r).is_some())
}

/// Whether the store account this game belongs to is signed in to Aster.
pub(crate) fn signed_in(app: &AppHandle, g: &Game) -> bool {
    match provider(g) {
        Some(Store::Epic) => crate::external_stores::epic_signed_in(&app.state::<AppState>()),
        Some(Store::Gog) => gog_signed_in(&app.state::<AppState>()),
        Some(Store::Amazon) => app.state::<AppState>().user.lock().unwrap().accounts.amazon_linked && amazon_games::signed_in(app),
        Some(Store::Ubisoft) => crate::ubisoft_direct::signed_in(&app.state::<AppState>()),
        None => false,
    }
}

/// What to tell the player when an Epic, GOG, Amazon or Ubisoft game can't install from Aster yet.
pub(crate) fn sign_in_needed(g: &Game) -> Failure {
    let store = match g.source.as_str() { "epic" => "Epic Games", "gog" => "GOG", "ubisoft" => "Ubisoft", _ => "Amazon Games" };
    Failure::new(Code::StoreSignInNeeded, format!("Sign in to {store} in Settings → General → Accounts to install this game"))
}

#[cfg_attr(not(windows), allow(dead_code))]
const NO_ROOM: &str = "There isn't enough free space in the chosen folder for this game. Choose a folder on another drive.";
/// Whether `needed` bytes fit in `free`, with room to spare for the file system (the install
/// dialog asks the same: StoreInstallDialog.tsx).
#[cfg_attr(not(windows), allow(dead_code))]
fn fits(free: u64, needed: u64) -> bool {
    needed.checked_add(needed / 50).and_then(|n| n.checked_add(256 << 20)).is_some_and(|minimum| free >= minimum)
}

fn dir_size(dir: &Path) -> u64 {
    let mut total = 0;
    let mut pending = vec![dir.to_owned()];
    while let Some(next) = pending.pop() {
        let Ok(entries) = fs::read_dir(next) else { continue };
        for e in entries.filter_map(Result::ok) {
            match e.metadata() { Ok(m) if m.is_dir() => pending.push(e.path()), Ok(m) => total += m.len(), _ => {} }
        }
    }
    total
}

/// Makes the game's folder `<root>\<store>\<id>` ready, writing down first (in the pending
/// record) every folder this creates, so a cancel removes exactly those.
fn prepare_install(app: &AppHandle, g: &Game, chosen: Option<&Path>, language: Option<&str>) -> Result<PathBuf, String> {
    let base = install_root(app, g, chosen);
    let dir = desired(&base, g);
    let data = app.state::<AppState>().dir().to_owned();
    if transfer_committed(&data, &g.id)? { return Err(BAD.into()); }
    // An interrupted download of this game elsewhere goes first: the new one starts clean.
    if let Some(old) = read_pending(&data).remove(&g.id).filter(|r| Path::new(&r.dir) != dir) {
        discard(&data, &g.id, &old)?;
    }
    let missing = missing_folders(&dir);
    note_pending(&data, &g.id, |record| {
        record.root = base.to_string_lossy().into_owned();
        record.dir = dir.to_string_lossy().into_owned();
        record.program_missing = false;
        if language.is_some() { record.language = language.map(str::to_owned); }
        for path in &missing {
            let path = path.to_string_lossy().into_owned();
            if !record.created.contains(&path) { record.created.push(path); }
        }
    })?;
    for path in [&base, &base.join(&g.source)] {
        fs::create_dir_all(path).map_err(|_| BAD)?;
        if !ordinary(path) {
            return Err(BAD.into());
        }
    }
    if !dir.exists() {
        fs::create_dir(&dir).map_err(|_| BAD)?;
    }
    if !ordinary(&dir) {
        return Err(BAD.into());
    }
    let mark = dir.join(PREFIX);
    if mark.exists() {
        if !ordinary(&mark) || fs::read_to_string(mark).ok().as_deref() != Some(&g.id) {
            return Err(BAD.into());
        }
    } else {
        if fs::read_dir(&dir).map_err(|_| BAD)?.next().is_some() {
            return Err("The destination already contains unrelated files".into());
        }
        fs::write(&mark, &g.id).map_err(|_| BAD)?;
    }
    Ok(dir)
}

/// What one download created, kept in `install-pending.json` until it finishes.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Pending {
    /// The folder chosen for it: the game goes in `<root>\<store>\<id>`.
    root: String,
    /// The game's folder.
    dir: String,
    language: Option<String>,
    /// Folders the download created, outermost first (the game's folder among them).
    created: Vec<String>,
    /// Last progress, for an interrupted download's page.
    percent: f32,
    downloaded: u64,
    total: u64,
    /// The download finished without the program the store names: shown as such after a restart too.
    program_missing: bool,
    /// The program the player picked for it, relative to the game's folder.
    program: Option<String>,
}

impl Pending {
    fn checkpoint(&mut self, percent: f32, downloaded: u64, total: u64) {
        self.percent = percent.clamp(0.0, 99.9);
        self.downloaded = downloaded;
        self.total = total.max(downloaded);
    }
}

fn read_pending(data: &Path) -> HashMap<String, Pending> {
    fs::read(data.join(PENDING)).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
}
fn write_pending(data: &Path, rows: &HashMap<String, Pending>) -> Result<(), String> {
    let file = data.join(PENDING);
    if rows.is_empty() {
        return match fs::remove_file(&file) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(BAD.into()), _ => Ok(()) };
    }
    fs::create_dir_all(data).map_err(|_| BAD)?;
    let tmp = file.with_extension("json.new");
    fs::write(&tmp, serde_json::to_vec_pretty(rows).map_err(|_| BAD)?).and_then(|_| fs::rename(&tmp, &file)).map_err(|_| BAD.into())
}
/// Changes (or starts) the record of one download.
fn note_pending(data: &Path, id: &str, change: impl FnOnce(&mut Pending)) -> Result<(), String> {
    let _guard = PENDING_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut rows = read_pending(data);
    change(rows.entry(id.to_owned()).or_default());
    write_pending(data, &rows)
}
fn forget_pending(data: &Path, id: &str) -> Result<(), String> {
    let _guard = PENDING_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut rows = read_pending(data);
    if rows.remove(id).is_none() { return Ok(()); }
    write_pending(data, &rows)
}
fn pending_for(app: &AppHandle, id: &str) -> Option<Pending> {
    let data = app.state::<AppState>().dir().to_owned();
    let record = read_pending(&data).remove(id)?;
    (transfer_committed(&data, id) == Ok(false)).then_some(record)
}

/// The folders above and including `dir` that don't exist yet, outermost first.
fn missing_folders(dir: &Path) -> Vec<PathBuf> {
    let mut missing: Vec<PathBuf> = dir.ancestors().take_while(|p| !p.as_os_str().is_empty() && fs::symlink_metadata(p).is_err())
        .map(Path::to_owned).collect();
    missing.reverse();
    missing
}

// An installation is committed before the pending journal is cleared. A
// crash, failed journal rewrite or failed legacy migration can leave both.
// A stale transfer must never turn into an uninstall, including on retry.
fn transfer_committed(data: &Path, id: &str) -> Result<bool, String> {
    let (source, sid) = id.split_once(':').ok_or(BAD)?;
    let store = match source {
        "epic" => Store::Epic,
        "gog" => Store::Gog,
        "amazon" => Store::Amazon,
        "ubisoft" => Store::Ubisoft,
        _ => return Err(BAD.into()),
    };
    for path in registry_files(data, store) {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(BAD.into()),
        };
        let rows = parse_registry(&bytes, store).ok_or(BAD)?;
        if rows.keys().any(|key| key.eq_ignore_ascii_case(sid)) { return Ok(true); }
    }
    Ok(false)
}

/// Removes everything a download wrote: the game's folder (all of it when the download created
/// it, only its contents when it was there already and empty), then the folders it created
/// around it once they're empty, then its record. Never touches a folder holding anything else:
/// one without Aster's mark for this game and not created by the download stays as it is.
fn discard(data: &Path, id: &str, record: &Pending) -> Result<(), String> {
    if transfer_committed(data, id)? { return Err(BAD.into()); }
    let dir = PathBuf::from(&record.dir);
    let ours = |p: &Path| record.created.iter().any(|c| Path::new(c) == p);
    let expected = id.split_once(':').is_some_and(|(store, sid)| Path::new(&record.root).join(store).join(sid) == dir);
    if expected && fs::symlink_metadata(&dir).is_ok() {
        let marked = fs::read_to_string(dir.join(PREFIX)).ok().as_deref() == Some(id);
        if !ordinary(&dir) {
            // A link where the game's folder was: only the link goes, never what it points to.
            if ours(&dir) { let _ = fs::remove_dir(&dir).or_else(|_| fs::remove_file(&dir)); }
        } else if ours(&dir) || marked {
            let whole = ours(&dir);
            retry(|| if whole { fs::remove_dir_all(&dir) } else { empty_folder(&dir) })
                .map_err(|_| "Some of the download's files are in use. Close any program using them and cancel again.")?;
        }
    }
    // Innermost first; a folder that holds anything else stays.
    for path in record.created.iter().rev().map(PathBuf::from).filter(|p| *p != dir) {
        if ordinary(&path) { let _ = fs::remove_dir(&path); }
    }
    forget_pending(data, id)
}
fn empty_folder(dir: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_dir() && !crate::replaced_media::reparse_point(&meta) { fs::remove_dir_all(&path)? }
        else if meta.is_dir() { fs::remove_dir(&path)? }
        else { fs::remove_file(&path)? }
    }
    Ok(())
}
/// Windows keeps a file busy a moment after it's closed (an antivirus reading it): a few tries.
fn retry(mut job: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let mut last = Ok(());
    for attempt in 0..6u64 {
        if attempt > 0 { std::thread::sleep(std::time::Duration::from_millis(250 * attempt)); }
        last = job();
        if last.is_ok() { return last; }
    }
    last
}

/// Renames a game's folder to its removal name, beside it. None when Windows refuses (a file in
/// it is open) or an older leftover under that name isn't this game's to clear.
fn set_aside(dir: &Path, id: &str) -> Option<PathBuf> {
    let name = dir.file_name()?.to_str()?;
    let doomed = dir.with_file_name(format!("{name}{REMOVING}"));
    if fs::symlink_metadata(&doomed).is_ok() && (!managed_updates::owns_tree(&doomed, id) || fs::remove_dir_all(&doomed).is_err()) {
        return None;
    }
    retry(|| fs::rename(dir, &doomed)).ok()?;
    Some(doomed)
}

/// Deletes what earlier removals of this store's games couldn't: folders with the removal
/// ending, beside the games and among their update generations, that carry Aster's mark for
/// the game their name says. Anything else is left alone.
fn sweep_set_aside(store_dir: &Path, source: &str) -> usize {
    let mut removed = 0;
    let mut sweep = |parent: &Path, id: Option<&str>| {
        let Ok(entries) = fs::read_dir(parent) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(REMOVING)) else { continue };
            let owner = format!("{source}:{}", id.unwrap_or(stem));
            if managed_updates::owns_tree(&entry.path(), &owner) && fs::remove_dir_all(entry.path()).is_ok() { removed += 1; }
        }
    };
    if !ordinary(store_dir) { return 0; }
    sweep(store_dir, None);
    let versions = store_dir.join(".aster-versions");
    if ordinary(&versions) {
        for game in fs::read_dir(&versions).into_iter().flatten().flatten() {
            let path = game.path();
            if !ordinary(&path) { continue; }
            if let Some(id) = game.file_name().to_str() { sweep(&path, Some(id)); }
        }
    }
    removed
}

/// Removes what this game's download left, if any (a cancel, a failure, a crash then a cancel).
async fn discard_download(app: &AppHandle, id: &str) -> Result<(), String> {
    let data = app.state::<AppState>().dir().to_owned();
    let Some(record) = read_pending(&data).remove(id) else { return Ok(()) };
    let id = id.to_owned();
    tauri::async_runtime::spawn_blocking(move || discard(&data, &id, &record)).await.map_err(|_| BAD)?
}

/// Downloads a crash or a closed Aster interrupted: shown as paused on their game's page, where
/// they go on or are canceled (and removed).
pub(crate) fn interrupted(app: &AppHandle) -> Vec<Progress> {
    let running: HashSet<String> = JOBS.lock().unwrap().keys().cloned().collect();
    let data = app.state::<AppState>().dir().to_owned();
    read_pending(&data).into_iter().filter(|(id, _)| {
        !running.contains(id) && transfer_committed(&data, id) == Ok(false)
    }).map(|(id, record)| {
        let downloaded = if record.downloaded > 0 { record.downloaded } else { dir_size(Path::new(&record.dir)) };
        let missing = record.program_missing.then_some(PROGRAM_MISSING);
        Progress { id, state: "paused".into(), percent: record.percent, downloaded, total: record.total.max(downloaded),
            error: missing.as_ref().map(|failure| failure.to_string()), error_code: missing.and_then(|failure| failure.code.published()) }
    }).collect()
}

fn safe_tree(dir: &Path) -> bool {
    let mut pending = vec![dir.to_owned()];
    while let Some(next) = pending.pop() {
        let Ok(entries) = fs::read_dir(next) else {
            return false;
        };
        for e in entries {
            let Ok(entry) = e else { return false };
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                return false;
            };
            if crate::replaced_media::reparse_point(&meta) {
                return false;
            }
            if meta.is_dir() {
                pending.push(path)
            }
        }
    }
    true
}
fn progress(app: &AppHandle, g: &Game, state: &str, p: f32, bytes: u64, total: u64, err: Option<String>) {
    install::publish(
        app,
        Progress { id: g.id.clone(), state: state.into(), percent: p, downloaded: bytes, total, error: err, error_code: None },
    );
}

/// The same event with the failure's code beside its message.
fn progress_failure(app: &AppHandle, g: &Game, state: &str, p: f32, bytes: u64, total: u64, failure: &Failure) {
    install::publish(app, Progress { id: g.id.clone(), state: state.into(), percent: p, downloaded: bytes, total,
        error: Some(failure.to_string()), error_code: failure.code.published() });
}

// Epic weights download and disk work equally. The last network byte can
// precede the last write, and a rounded f32 can reach 100 one chunk early.
fn payload_report(store: Store, percent: f32, bytes: u64, total: u64, due: bool) -> Option<(&'static str, f32)> {
    let measured = store == Store::Epic && total > 0;
    let installing = if measured { bytes >= total } else { percent >= 100.0 };
    if installing {
        Some(("installing", percent.min(100.0)))
    } else if due {
        Some(("downloading", if measured && percent >= 100.0 { 99.9 } else { percent }))
    } else {
        None
    }
}

#[test]
fn epic_last_chunk_reports_installation_without_waiting_for_the_next_sample() {
    assert_eq!(payload_report(Store::Epic, 99.0, 98, 100, true), Some(("downloading", 99.0)));
    assert_eq!(payload_report(Store::Epic, 99.5, 100, 100, false), Some(("installing", 99.5)));
    assert_eq!(payload_report(Store::Epic, 100.0, 100, 100, false), Some(("installing", 100.0)));
    assert_eq!(payload_report(Store::Epic, 100.0, u32::MAX as u64 - 1, u32::MAX as u64, true), Some(("downloading", 99.9)));
    assert_eq!(payload_report(Store::Epic, 100.0, 0, 0, false), Some(("installing", 100.0)));
    for store in [Store::Gog, Store::Amazon] {
        assert_eq!(payload_report(store, 99.0, 100, 100, false), None);
        assert_eq!(payload_report(store, 99.0, 100, 100, true), Some(("downloading", 99.0)));
        assert_eq!(payload_report(store, 100.0, 100, 100, false), Some(("installing", 100.0)));
    }
}

async fn install_one(app: &AppHandle, g: &Game, choice: &InstallChoice, cancel: &Arc<AtomicBool>,
    latest: &mut Option<(f32, u64, u64)>) -> Result<(), Failure> {
    let store = provider(g).ok_or(BAD)?;
    let _guard = store.wait(cancel, &g.id).await?;
    if cancel.load(Ordering::Acquire) {
        return Err(Failure::canceled());
    }
    if !signed_in(app, g) {
        return Err(sign_in_needed(g));
    }
    let chosen = choice.location.as_deref().map(checked_root).transpose()?;
    if let Some(row) = row_for(app, g) {
        if checked_path_any(&install_roots(app), g, &row).is_none() {
            // A folder deleted by hand, or a removal that stopped halfway, leaves a row with nothing
            // behind it. It goes, and the install starts over; any other mismatch is still refused.
            if !orphan_row(g, &row) {
                return Err("The registry names an installation outside Aster's game folder".into());
            }
            write_registry(app, store, &g.source_id, None)?;
            crate::failure::warn(Code::StoreOrphanRecordRemoved, &format!("install {}: dropped a registry row whose folder or mark is gone", g.id));
        }
    }
    let pending_language = pending_for(app, &g.id).and_then(|r| r.language);
    let language = if store == Store::Gog { pending_language.or_else(|| choice.language.clone()) }
        else { choice.language.clone().or(pending_language) };
    let language = language.as_deref().filter(|l| !l.is_empty() && l.len() <= 16
        && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    let dir = prepare_install(app, g, chosen.as_deref(), language)?;
    if !safe_tree(&dir) {
        return Err(BAD.into());
    }
    let data = app.state::<AppState>().dir().to_owned();
    if let Some(picked) = choice.program.as_deref() {
        let program = picked_program(&dir, picked).ok_or(PROGRAM_OUTSIDE)?;
        note_pending(&data, &g.id, |record| record.program = Some(program))?;
    }
    crate::log::info(&format!("install {} started", g.id));
    progress(app, g, "downloading", 0.0, 0, 0, None);
    transfers::step(&g.id, Step::Account);
    // A download that goes on first checks the files it already wrote, before its first report.
    let mut checking = match store {
        Store::Epic => dir.join(crate::epic_download::JOURNAL).is_file(),
        Store::Gog => dir.join(crate::gog_download::JOURNAL).is_file(),
        Store::Amazon | Store::Ubisoft => false,
    };
    if checking { install::show_phase(app, &g.id, Some(install::Phase::Verifying)); }
    let mut last = std::time::Instant::now();
    let mut noted = std::time::Instant::now();
    let mut report = |percent: f32, done: u64, total: u64| {
        if std::mem::take(&mut checking) { install::show_phase(app, &g.id, None); }
        if done > 0 { *latest = Some((percent, done, total)); }
        if let Some((phase, value)) = payload_report(store, percent, done, total, last.elapsed().as_millis() >= 250) {
            last = std::time::Instant::now();
            progress(app, g, phase, value, done, total, None);
            if store == Store::Epic && phase == "installing" { transfers::step(&g.id, Step::Payload); }
        }
        // Now and then, for the page of a download a crash interrupts.
        if done > 0 && noted.elapsed().as_secs() >= 5 {
            noted = std::time::Instant::now();
            let _ = note_pending(&data, &g.id, |r| r.checkpoint(percent, done, total));
        }
    };
    let row = install::for_transfer(app, &g.id, async {
        Ok::<_, Failure>(match store {
            Store::Epic => crate::epic_install::install(app, g, &dir, language, cancel, &mut report).await?,
            Store::Gog => crate::gog_install::install(app, g, &dir, language, cancel, &mut report).await?,
            Store::Amazon => amazon_games::install(app, g, &dir, cancel, &mut report).await?,
            Store::Ubisoft => ubisoft::install(app, g, &dir, cancel, &mut report).await?,
        })
    }).await?;
    if cancel.load(Ordering::Acquire) {
        return Err(Failure::canceled());
    }
    transfers::step(&g.id, Step::Registry);
    progress(app, g, "installing", 100.0, 0, 0, None);
    // The install dialog's last folder may already belong to a different queued game.
    // Validate the actual target before publishing a registry entry or changing search roots.
    let root = dir.parent().and_then(Path::parent).ok_or(BAD)?;
    let mut row = row;
    if !install_info(root, g, &row).is_some_and(|(path, _)| path == dir) {
        if checked_path(root, g, &row).as_ref() != Some(&dir) { return Err(BAD.into()); }
        // The files are all there and verified; only the program the store names is missing
        // (a launcher that isn't an .exe, a path the build no longer has). The player's own
        // pick, when there is one, takes its place.
        let picked = chosen_program(&data, &g.id).filter(|program| checked_exe(&dir, program).is_some());
        let Some(program) = picked else {
            let named = row.get("executable").and_then(Value::as_str).unwrap_or_default();
            crate::failure::warn(Code::StoreProgramMissing, &format!("install {}: the store names {named:?} as the program, and the download has no such program", g.id));
            return Err(PROGRAM_MISSING);
        };
        crate::log::info(&format!("install {}: using the program the player picked", g.id));
        row["executable"] = Value::String(program);
    }
    if !crate::paths::get().game_roots().iter().any(|r| r == root) { remember_root(app, root)?; }
    // Ubisoft Connect learns of the game only as it's committed, and forgets it if that fails.
    let row = if store == Store::Ubisoft { ubisoft::record_with_connect(app, g, row, &dir).await } else { row };
    let committed = write_registry(app, store, &g.source_id, Some(row.clone()));
    if committed.is_err() && store == Store::Ubisoft { ubisoft::forget_connect_record(&row, &dir).await; }
    committed?;
    if forget_pending(&data, &g.id).is_err() {
        crate::failure::warn(Code::StoreCleanupFailed, &format!("install {} committed with stale journal", g.id));
    }
    #[cfg(windows)]
    run_prerequisites(store, g, &dir, &row);
    Ok(())
}

/// What a store ships inside a game to be run once after the install (Visual C++, DirectX…). Epic's own
/// launcher, Legendary and Heroic run it; without it a game can fail to start on a PC that never had them.
/// It runs after the game is installed and never fails the install; Windows asks for an administrator if
/// the program needs one.
#[cfg(windows)]
fn run_prerequisites(store: Store, g: &Game, dir: &Path, row: &Value) {
    let quoted = |args: Vec<String>| args.into_iter()
        .map(|arg| if arg.contains(' ') && !arg.contains('"') { format!("\"{arg}\"") } else { arg }).collect::<Vec<_>>().join(" ");
    let listed: Vec<(String, String)> = match store {
        Store::Epic => row.pointer("/prereq/path").and_then(Value::as_str).filter(|path| !path.trim().is_empty())
            .map(|path| (path.to_owned(), row.pointer("/prereq/args").and_then(Value::as_str).unwrap_or_default().to_owned()))
            .into_iter().collect(),
        Store::Amazon => std::fs::read_to_string(dir.join("fuel.json")).ok()
            .map(|text| crate::amazon_manifest::post_install(&text)).unwrap_or_default()
            .into_iter().map(|(command, args)| (command, quoted(args))).collect(),
        _ => Vec::new(),
    };
    let steps: Vec<(PathBuf, String)> = listed.into_iter().filter_map(|(program, args)| {
        // Ubisoft Connect's own setup is another program: Aster never installs it by itself.
        let lower = program.to_ascii_lowercase();
        if lower.contains("uplay") || lower.contains("ubisoft") { return None; }
        checked_exe(dir, &program).map(|exe| (exe, args))
    }).collect();
    if steps.is_empty() { return; }
    let id = g.id.clone();
    std::thread::spawn(move || for (exe, args) in steps {
        let name = exe.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        match crate::uninstall::run_installer(&exe, &args, std::time::Duration::from_secs(900)) {
            Ok(code) => crate::log::info(&format!("install {id}: {name}, shipped with the game, was run after the install (exit {code:?})")),
            Err(error) => crate::log::warn(&format!("install {id}: {name}, shipped with the game, was not run: {error}")),
        }
    });
}
pub(crate) fn start(app: &AppHandle, g: &Game, choice: InstallChoice) -> Result<(), String> {
    if !installable(&app.state::<AppState>(), g) {
        return Err(BAD.into());
    }
    if !signed_in(app, g) {
        return Err(sign_in_needed(g).into());
    }
    let store = provider(g).ok_or(BAD)?;
    let token = Arc::new(AtomicBool::new(false));
    let ticket = {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(&g.id) {
            // A finishing or non-transfer operation cannot supply progress to a new request.
            return if install::active().iter().any(|row| row.id == g.id && row.state != "paused") {
                Ok(())
            } else {
                Err(install::TRANSFER_BUSY.into())
            };
        }
        jobs.insert(g.id.clone(), token.clone());
        StoreTicket::enqueue(app, store, &g.id, None)
    };
    let app = app.clone();
    let g = g.clone();
    tauri::async_runtime::spawn(async move {
        let mut job = GameOperation(Some(g.id.clone()));
        let mut latest = None;
        let result = match ticket.wait(&token).await {
            Ok(()) => install_one(&app, &g, &choice, &token, &mut latest).await,
            Err(error) => Err(error),
        };
        if let Err(error) = &result {
            if error.is(Code::StoreProgramMissing) { keep_finished_download(&app, &g, store); }
            if let Some(mut record) = retryable_install(store, error).then(|| pending_for(&app, &g.id)).flatten() {
                if let Some((percent, done, total)) = latest {
                    record.checkpoint(percent, done, total);
                    let _ = note_pending(app.state::<AppState>().dir(), &g.id, |r| r.checkpoint(percent, done, total));
                }
                // Publish the pause before waking the next game, while JOBS still
                // prevents a resume of this id. If cancellation won, hold the
                // store until cleanup and the terminal notification have finished.
                let mut held = Some(ticket);
                if !job.pause(&token, || {
                    progress_failure(&app, &g, "paused", record.percent, record.downloaded, record.total, error);
                    drop(held.take());
                }) {
                    cancel_download(&app, &g).await;
                }
                return;
            }
        }
        match result {
            Ok(()) => {
                update(&app, &g, true);
                crate::log::info(&format!("install {} done", g.id));
                progress(&app, &g, "done", 100.0, 0, 0, None)
            }
            Err(e) if e.is(Code::StoreCanceled) => cancel_download(&app, &g).await,
            Err(e) => {
                crate::failure::warn(e.code.or(Code::StoreInstallFailed), &format!("install {} failed: {e}", g.id));
                if let Err(left) = discard_download(&app, &g.id).await {
                    crate::failure::warn(Code::StoreCleanupFailed, &format!("install {} cleanup failed: {left}", g.id));
                }
                progress_failure(&app, &g, "error", 0.0, 0, 0, &e)
            }
        }
        drop(ticket);
    });
    Ok(())
}
async fn cancel_download(app: &AppHandle, g: &Game) {
    match discard_download(app, &g.id).await {
        Ok(()) => progress(app, g, "canceled", 0.0, 0, 0, None),
        Err(left) => {
            crate::failure::warn(Code::StoreCleanupFailed, &format!("install {} canceled, cleanup failed: {left}", g.id));
            progress(app, g, "error", 0.0, 0, 0, Some(left))
        }
    }
}

/// A whole download without its program stays where it is, marked so its page says why after a
/// restart too. Its journal lists the files again, so the next try checks them instead of
/// fetching them (GOG writes its own before it gives up: gog_install.rs).
fn keep_finished_download(app: &AppHandle, g: &Game, store: Store) {
    let data = app.state::<AppState>().dir().to_owned();
    let Some(record) = read_pending(&data).remove(&g.id) else { return };
    if store == Store::Epic {
        if let Err(error) = managed_updates::journal_from_inventory(Path::new(&record.dir)) {
            crate::failure::warn(Code::StoreCleanupFailed, &format!("install {}: the finished files couldn't be listed for the next try: {error}", g.id));
        }
    }
    let _ = note_pending(&data, &g.id, |record| { record.program_missing = true; record.percent = 99.9; });
}

/// Whether `dir` is the stage of an update (`<root>\<store>\.aster-versions\<id>\<generation>`)
/// rather than the folder of a first download.
pub(crate) fn is_update_stage(dir: &Path) -> bool {
    dir.parent().and_then(Path::parent).and_then(Path::file_name).is_some_and(|name| name == ".aster-versions")
}

/// The program the player picked for a download whose own wasn't found, relative to its folder.
pub(crate) fn chosen_program(data: &Path, id: &str) -> Option<String> {
    read_pending(data).remove(id)?.program
}

/// The folder of a finished download that waits for its program, where the picker opens.
pub(crate) fn pending_folder(app: &AppHandle, id: &str) -> Option<String> {
    let record = read_pending(app.state::<AppState>().dir()).remove(id)?;
    (record.program_missing && Path::new(&record.dir).is_dir()).then_some(record.dir)
}

/// A program picked in the game's folder, as the path the registry keeps: relative, with
/// forward slashes, an .exe that really is inside `dir`.
fn picked_program(dir: &Path, picked: &str) -> Option<String> {
    let inside = fs::canonicalize(picked.trim()).ok()?;
    let relative = inside.strip_prefix(fs::canonicalize(dir).ok()?).ok()?;
    let parts: Vec<&str> = relative.components().map(|part| match part {
        Component::Normal(name) => name.to_str(),
        _ => None,
    }).collect::<Option<_>>()?;
    let program = parts.join("/");
    checked_exe(dir, &program).map(|_| program)
}

/// Whether a registry row no longer has an installation behind it: the drive it names is
/// there, but the game's folder is gone or no longer carries Aster's mark for this game.
/// A row on a drive that isn't connected is no orphan: its game comes back with the drive.
fn orphan_row(g: &Game, row: &Value) -> bool {
    let Some(path) = row.get(if g.source == "amazon" { "path" } else { "install_path" }).and_then(Value::as_str) else { return true };
    let dir = Path::new(path);
    if !dir.is_absolute() { return true; }
    if !dir.ancestors().last().is_some_and(Path::is_dir) { return false; }
    let gone = |error: &std::io::Error| error.kind() == std::io::ErrorKind::NotFound;
    match fs::symlink_metadata(dir) {
        Err(error) => gone(&error),
        Ok(meta) if !meta.is_dir() || crate::replaced_media::reparse_point(&meta) => false,
        Ok(_) => match fs::read_to_string(dir.join(PREFIX)) {
            Ok(mark) => mark != g.id,
            Err(error) => gone(&error),
        },
    }
}

fn retryable_install(store: Store, error: &Failure) -> bool {
    if error.is(Code::StoreSignInNeeded) { return true; }
    // Amazon too: its installer keeps the files already there with the right hash (amazon_download.rs), so the
    // whole download is never thrown away for a program the store names wrongly.
    if error.is(Code::StoreProgramMissing) { return true; }
    match store {
        Store::Epic => error.is(Code::EpicUnavailable) || error.is(Code::EpicSignInAgain) || download_interrupted(error, Code::EpicNetwork),
        Store::Gog => error.is(Code::GogUnavailable) || error.is(Code::GogSignInAgain) || download_interrupted(error, Code::GogNetwork),
        Store::Amazon => error.is(Code::AmazonUnavailable) || error.is(Code::AmazonSignIn),
        // The part files stay: the download goes on from them once Connect is closed, the
        // account signed in again or Ubisoft's servers answer.
        Store::Ubisoft => error.is(Code::UbisoftNetwork) || error.is(Code::UbisoftSignInAgain) || error.is(Code::UbisoftClientRunning),
    }
}

// Expired CDN links are refreshed by the store on an explicit resume. Only the store's own
// "servers didn't answer" failure counts, with no status or one of these.
fn download_interrupted(error: &Failure, network: Code) -> bool {
    error.is(network) && error.http.is_none_or(|status| matches!(status, 401 | 403 | 408 | 410 | 425 | 429 | 500..=599))
}
#[test]
fn a_finished_download_without_its_program_waits_for_the_player() {
    // The files stay and the page offers the picker, for every store that can go on from them.
    for store in [Store::Epic, Store::Gog, Store::Ubisoft, Store::Amazon] { assert!(retryable_install(store, &PROGRAM_MISSING)); }
    assert_eq!(PROGRAM_MISSING.code.published(), Some("store.program_missing"));

    let dir = std::env::temp_dir().join(format!("aster-picked-program-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let game = dir.join("game");
    fs::create_dir_all(game.join("bin")).unwrap();
    fs::write(game.join("bin").join("Game.exe"), b"MZ").unwrap();
    fs::write(game.join("readme.txt"), b"text").unwrap();
    fs::write(dir.join("Other.exe"), b"MZ").unwrap();
    let pick = |path: PathBuf| picked_program(&game, &path.to_string_lossy());
    assert_eq!(pick(game.join("bin").join("Game.exe")).as_deref(), Some("bin/Game.exe"));
    // Through `..` it still is the same file; anything outside the folder, or no program, is refused.
    assert_eq!(pick(game.join("bin").join("..").join("bin").join("Game.exe")).as_deref(), Some("bin/Game.exe"));
    assert_eq!(pick(dir.join("Other.exe")), None);
    assert_eq!(pick(game.join("..").join("Other.exe")), None);
    assert_eq!(pick(game.join("readme.txt")), None);
    assert_eq!(pick(game.join("bin").join("Missing.exe")), None);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_registry_row_without_its_folder_is_an_orphan_only_on_a_present_drive() {
    let dir = std::env::temp_dir().join(format!("aster-orphan-row-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let folder = dir.join("gog").join("1");
    fs::create_dir_all(&folder).unwrap();
    let g = crate::external_stores::entry("gog", "1".into(), "Orphan test", None).unwrap();
    assert_eq!(g.id, "gog:1");
    let row = |path: &Path| serde_json::json!({ "install_path": path.to_string_lossy() });
    // The folder with this game's mark is an installation.
    fs::write(folder.join(PREFIX), "gog:1").unwrap();
    assert!(!orphan_row(&g, &row(&folder)));
    // Another game's mark, no mark, no folder: nothing of this game is there.
    fs::write(folder.join(PREFIX), "gog:2").unwrap();
    assert!(orphan_row(&g, &row(&folder)));
    fs::remove_file(folder.join(PREFIX)).unwrap();
    assert!(orphan_row(&g, &row(&folder)));
    fs::remove_dir_all(&folder).unwrap();
    assert!(orphan_row(&g, &row(&folder)));
    // A file in the folder's place is not Aster's to judge, and a row without a usable path is no installation.
    fs::write(&folder, b"file").unwrap();
    assert!(!orphan_row(&g, &row(&folder)));
    assert!(orphan_row(&g, &serde_json::json!({})));
    assert!(orphan_row(&g, &serde_json::json!({ "install_path": "relative\\folder" })));
    // A drive that isn't connected keeps its games.
    #[cfg(windows)]
    {
        let absent = ('D'..='Z').rev().map(|letter| format!("{letter}:\\")).find(|drive| !Path::new(drive).exists());
        if let Some(drive) = absent { assert!(!orphan_row(&g, &row(&Path::new(&drive).join("Games").join("gog").join("1")))); }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_removed_game_is_set_aside_first_and_leftovers_are_swept_by_their_mark() {
    let dir = std::env::temp_dir().join(format!("aster-set-aside-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let store = dir.join("gog");
    let marked = |path: &Path, id: &str| { fs::create_dir_all(path).unwrap(); fs::write(path.join(PREFIX), id).unwrap(); fs::write(path.join("data.bin"), b"data").unwrap(); };
    let game = store.join("1");
    marked(&game, "gog:1");
    let doomed = set_aside(&game, "gog:1").unwrap();
    assert_eq!(doomed, store.join(format!("1{REMOVING}")));
    assert!(!game.exists() && doomed.join("data.bin").is_file());
    // A reinstall can use the name at once; removing it again clears the older leftover of the same game.
    marked(&game, "gog:1");
    assert_eq!(set_aside(&game, "gog:1"), Some(doomed.clone()));
    // A folder under the removal name that isn't this game's blocks nothing and is never deleted.
    let other = store.join("2");
    marked(&other, "gog:2");
    let foreign = store.join(format!("2{REMOVING}"));
    fs::create_dir_all(&foreign).unwrap();
    fs::write(foreign.join("keep.txt"), b"mine").unwrap();
    assert_eq!(set_aside(&other, "gog:2"), None);
    assert!(other.join("data.bin").is_file());
    // The sweep removes marked leftovers beside the games and among update generations only.
    let generation = store.join(".aster-versions").join("3").join(format!("{}{REMOVING}", "a".repeat(40)));
    marked(&generation, "gog:3");
    let live = store.join(".aster-versions").join("3").join("b".repeat(40));
    marked(&live, "gog:3");
    assert_eq!(sweep_set_aside(&store, "gog"), 2);
    assert!(!doomed.exists() && !generation.exists());
    assert!(foreign.join("keep.txt").is_file() && live.join("data.bin").is_file() && other.join("data.bin").is_file());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_game_at_work_never_blocks_another_of_the_same_store() {
    let first = GameOperation::claim("gog:busy-test-1").unwrap();
    assert_eq!(GameOperation::claim("gog:busy-test-1").err().as_deref(), Some(GAME_BUSY));
    let second = GameOperation::claim("gog:busy-test-2");
    assert!(second.is_ok());
    drop(first);
    assert!(GameOperation::claim("gog:busy-test-1").is_ok());
}

#[test]
fn managed_pause_releases_the_old_job_and_respects_cancel() {
    let id = "epic:PauseOwnershipTest";
    let mut old = GameOperation::claim(id).unwrap();
    let canceled = AtomicBool::new(true);
    assert!(!old.pause(&canceled, || panic!("canceled before pause")));
    assert!(GameOperation::claim(id).is_err());
    canceled.store(false, Ordering::Release);
    assert!(old.pause(&canceled, || {}));
    let resumed = GameOperation::claim(id).unwrap();
    drop(old);
    assert!(GameOperation::claim(id).is_err());
    drop(resumed);
    assert!(GameOperation::claim(id).is_ok());
}

#[test]
fn managed_pause_accepts_only_recognized_retryable_responses() {
    let stores = [(Store::Epic, Code::EpicNetwork, crate::epic_download::network_error as fn(Option<u16>) -> Failure),
        (Store::Gog, Code::GogNetwork, crate::gog_download::network_error)];
    for (store, network, error) in stores {
        assert!(download_interrupted(&error(None), network) && retryable_install(store, &error(None)));
        for code in [403, 408, 429, 503] {
            assert!(download_interrupted(&error(Some(code)), network));
            assert!(error(Some(code)).message().ends_with(&format!(" (HTTP {code})")));
        }
        for code in [400, 200, 404] {
            assert!(!download_interrupted(&error(Some(code)), network) && !retryable_install(store, &error(Some(code))));
        }
        // The same words without the code are not the store's own failure.
        assert!(!download_interrupted(&Failure::from(error(None).message()), network));
        for other in [Failure::canceled(), "Couldn't write the game files".into(), "Epic download failed verification".into(), "Not enough space".into()] {
            assert!(!download_interrupted(&other, network) && !retryable_install(store, &other));
        }
    }
    assert!(retryable_install(Store::Epic, &crate::epic_install::UNAVAILABLE));
    assert!(retryable_install(Store::Gog, &crate::gog_install::SIGN_IN_AGAIN));
    assert!(retryable_install(Store::Amazon, &crate::amazon_download::SIGN_IN));
    assert!(!retryable_install(Store::Amazon, &crate::amazon_games::UNAVAILABLE));
    assert!(!retryable_install(Store::Epic, &crate::gog_install::UNAVAILABLE));
    assert!(retryable_install(Store::Gog, &Failure::fixed(Code::StoreSignInNeeded, "Sign in to GOG")));
}

#[test]
fn managed_pause_accepts_old_journals_and_keeps_real_transfer_counts() {
    let mut pending: Pending = serde_json::from_str(r#"{"percent":33,"total":4096}"#).unwrap();
    assert_eq!(pending.downloaded, 0);
    pending.checkpoint(28.0, 3250000, 12000000);
    assert_eq!((pending.percent, pending.downloaded, pending.total), (28.0, 3250000, 12000000));
    pending.checkpoint(100.0, 9, 0);
    assert_eq!((pending.percent, pending.downloaded, pending.total), (99.9, 9, 9));
}

/// Stops a download Aster is running, or removes what an interrupted one left; false when this
/// game has neither.
pub(crate) fn cancel(app: &AppHandle, id: &str) -> bool {
    if let Some(token) = JOBS.lock().unwrap().get(id) {
        token.store(true, Ordering::Release);
        CHANGED.notify_waiters();
        return true;
    }
    if !read_pending(app.state::<AppState>().dir()).contains_key(id) { return false; }
    let Ok(job) = GameOperation::claim(id) else { return false };
    let (app, id) = (app.clone(), id.to_owned());
    tauri::async_runtime::spawn(async move {
        let _job = job;
        let p = |state: &str, error: Option<String>| Progress { id: id.clone(), state: state.into(), percent: 0.0, downloaded: 0, total: 0, error, error_code: None };
        match discard_download(&app, &id).await {
            Ok(()) => install::publish(&app, p("canceled", None)),
            Err(left) => install::publish(&app, p("error", Some(left))),
        }
    });
    true
}
fn update(app: &AppHandle, g: &Game, installed: bool) {
    let state = app.state::<AppState>();
    let mut cache = state.cache.lock().unwrap();
    let set = |item: &mut Game| {
        if installed {
            apply_installed(app, std::slice::from_mut(item));
        } else {
            item.installed = false;
            item.install_dir = None;
            item.exe_names.clear();
            item.size_bytes = None;
            if let Some(base) = crate::external_stores::entry(&item.source, item.source_id.clone(), &item.name, None) {
                item.launch = base.launch;
            }
        }
    };
    if let Some(row) = cache
        .owned_external
        .get_mut(&g.source)
        .and_then(|v| v.iter_mut().find(|r| r.id == g.id))
    {
        set(row)
    }
    if installed {
        if let Some(row) = cache.library.iter_mut().find(|r| r.id == g.id) {
            set(row);
        } else {
            let mut row = g.clone();
            set(&mut row);
            cache.library.push(row);
        }
    } else {
        cache.library.retain(|row| row.id != g.id || !row.managed_install);
    }
    state.save_cache(&cache);
}
pub(crate) async fn uninstall(app: &AppHandle, g: &Game) -> Result<(), String> {
    let store = provider(g).ok_or(BAD)?;
    // Only this game is reserved: another game of the same store may be downloading meanwhile.
    let _operation = GameOperation::claim(&g.id)?;
    let row = row_for(app, g).ok_or(BAD)?;
    let dir = checked_path_any(&install_roots(app), g, &row).ok_or(BAD)?;
    if !safe_tree(&dir) {
        return Err("The installation contains an unexpected filesystem link".into());
    }
    let store_dir = install_roots(app).into_iter().find(|base| checked_path(base, g, &row).as_ref() == Some(&dir))
        .ok_or(BAD)?.join(&g.source);
    // A stale journal must not reappear as a paused install after the
    // registered copy is removed. Never discard data from another location.
    {
        let data = app.state::<AppState>().dir().to_owned();
        if let Some(record) = read_pending(&data).get(&g.id) {
            if Path::new(&record.dir) == dir { forget_pending(&data, &g.id)?; }
        }
    }
    // Check processes outside Aster immediately before touching the files.
    // The folder is set aside under another name first: Windows refuses that while any file in
    // it is open, so a game still in use stays whole and registered. Only then does the row go,
    // and the files last; whatever can't be deleted yet is swept later, never left registered.
    let handle = app.clone();
    let target = dir.clone();
    let game = g.clone();
    let doomed = tauri::async_runtime::spawn_blocking(move || {
        if managed_updates::game_running(&handle, &game, &target) { return Err("Close the game first"); }
        set_aside(&target, &game.id).ok_or("Some game files are in use. Close the game and try again.")
    }).await
        .map_err(|_| BAD)??;
    if let Err(error) = write_registry(app, store, &g.source_id, None) {
        let _ = fs::rename(&doomed, &dir);
        return Err(error);
    }
    let game = g.clone();
    let active = dir.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        if retry(|| fs::remove_dir_all(&doomed)).is_err() {
            crate::failure::warn(Code::StoreRetiredCopyKept, &format!("uninstall {}: some files are still in use; they go at the next start", game.id));
        }
        if store != Store::Amazon { managed_updates::remove_retired(&game, &store_dir, &active); }
        sweep_set_aside(&store_dir, &game.source);
    }).await;
    if store == Store::Ubisoft { ubisoft::forget_connect_record(&row, &dir).await; }
    update(app, g, false);
    let _ = app.emit("game-uninstalled", &g.id);
    Ok(())
}
pub(crate) fn launch(app: &AppHandle, g: &Game, extra: &[std::ffi::OsString]) -> Result<Option<u32>, String> {
    let store = provider(g).ok_or(BAD)?;
    let _operation = GameOperation::claim(&g.id)?;
    let row = row_for(app, g).ok_or(BAD)?;
    let (dir, exe) = install_info_any(&install_roots(app), g, &row).ok_or(BAD)?;
    match store {
        Store::Epic => crate::epic_install::launch(app, &row, &exe, extra),
        Store::Gog => crate::gog_install::launch(&dir, &exe, &row, extra),
        Store::Ubisoft => ubisoft::launch(&g.source_id, &dir, &exe, &row, extra),
        Store::Amazon => {
            let (exe, args, cwd) = amazon_plan(&dir).ok_or(BAD)?;
            let child = std::process::Command::new(&exe)
                .args(args).args(extra).current_dir(cwd)
                .envs(amazon_games::launch_environment(app, g, &row))
                .spawn().map_err(|error| format!("Couldn't start the game: {error}"))?;
            Ok(Some(child.id()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn amazon_download_does_not_reserve_catalog_and_cancel_wins_at_handoff() {
        assert!(!std::ptr::eq(Store::Amazon.lock(), crate::connected_catalogs::Catalog::Amazon.lock()));
        let catalog = tokio::sync::Mutex::new(());
        let sync = catalog.lock().await;
        let cancel = AtomicBool::new(false);
        let mut queued = std::pin::pin!(wait_for_store(&catalog, &cancel, "amazon:test"));
        assert!(futures::poll!(&mut queued).is_pending());
        cancel.store(true, Ordering::Release);
        drop(sync);
        assert!(matches!(queued.await, Err(error) if error.is(Code::StoreCanceled)));
        assert!(catalog.try_lock().is_ok());
    }

    #[test]
    fn unrelated_games_can_launch_during_a_download() {
        let first = GameOperation::claim("epic:TestA").unwrap();
        assert!(GameOperation::claim("epic:TestA").is_err());
        let _other = GameOperation::claim("epic:TestB").unwrap();
        drop(first);
        assert!(GameOperation::claim("epic:TestA").is_ok());
    }

    fn game(provider: &str, id: &str) -> Game {
        crate::external_stores::entry(provider, id.into(), "Aster QA", None).unwrap()
    }

    #[test]
    fn signed_out_gog_only_keeps_its_own_interrupted_install() {
        let mut a = game("gog", "1234");
        let b = game("gog", "1235");
        let interrupted = HashSet::from([a.id.clone()]);
        assert!(handles_install(&a, false, &interrupted));
        assert!(!handles_install(&b, false, &interrupted));
        assert!(handles_install(&b, true, &interrupted));
        a.installed = true;
        assert!(!handles_install(&a, false, &interrupted));
    }

    #[test]
    fn only_a_registered_installation_with_matching_marker_and_executable_is_adopted() {
        let temp = std::env::temp_dir().join(format!(
            "aster-store-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let item = game("epic", "QAExample");
        let dir = desired(&temp, &item);
        fs::create_dir_all(&dir).unwrap();
        let row = json!({"install_path":dir, "executable":"game.exe", "install_size":2400});
        fs::write(dir.join("game.exe"), []).unwrap();
        assert!(install_info(&temp, &item, &row).is_none());
        fs::write(dir.join(PREFIX), &item.id).unwrap();
        let (path, exe) = install_info(&temp, &item, &row).unwrap();
        let mut copy = item.clone();
        persist_info(&mut copy, path, exe, &row);
        assert!(copy.installed && copy.managed_install);
        assert_eq!(copy.size_bytes, Some(2400));
        assert!(checked_exe(&dir, "../game.exe").is_none());
        fs::remove_dir_all(temp).unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aster-{name}-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Plays a download into `root` the way prepare_install does: record first, then folders,
    /// mark and some partial data (journal, scratch chunks, a half-written file).
    fn partial_download(data: &Path, root: &Path, id: &str) -> PathBuf {
        let (store, sid) = id.split_once(':').unwrap();
        let dir = root.join(store).join(sid);
        let missing = missing_folders(&dir);
        note_pending(data, id, |r| {
            r.root = root.to_string_lossy().into_owned();
            r.dir = dir.to_string_lossy().into_owned();
            r.created.extend(missing.iter().map(|p| p.to_string_lossy().into_owned()));
        }).unwrap();
        fs::create_dir_all(dir.join(".aster-chunks")).unwrap();
        fs::write(dir.join(PREFIX), id).unwrap();
        fs::write(dir.join(".aster-resume"), "a.pak\n").unwrap();
        fs::write(dir.join(".aster-chunks").join("7.bin"), [1u8; 64]).unwrap();
        fs::create_dir_all(dir.join("Bin")).unwrap();
        fs::write(dir.join("Bin").join("Game.exe.aster-part"), [0u8; 32]).unwrap();
        dir
    }

    #[test]
    fn a_canceled_download_leaves_nothing_and_keeps_what_was_there_before() {
        let data = scratch("pending-data");
        let games = scratch("pending-games");
        // The player's folder already holds other things, and another store's folder.
        fs::write(games.join("notes.txt"), "mine").unwrap();
        fs::create_dir_all(games.join("gog").join("1207664643")).unwrap();
        fs::write(games.join("gog").join("1207664643").join("save.dat"), "mine").unwrap();
        // A whole new root (Aster's own Games folder on a first install) goes too.
        let fresh = games.join("Aster").join("Games");
        let dir = partial_download(&data, &fresh, "epic:QAExample");
        assert!(dir.join(".aster-chunks").join("7.bin").is_file());
        let record = read_pending(&data).remove("epic:QAExample").unwrap();
        assert_eq!(record.created.first().map(PathBuf::from), Some(games.join("Aster")));
        discard(&data, "epic:QAExample", &record).unwrap();
        assert!(!games.join("Aster").exists());
        assert!(read_pending(&data).is_empty() && !data.join(PENDING).exists());

        // Into a folder that exists, with a store folder holding another game: only the game's folder goes.
        let dir = partial_download(&data, &games, "gog:1");
        let record = read_pending(&data).remove("gog:1").unwrap();
        assert_eq!(record.created, vec![dir.to_string_lossy().into_owned()]);
        discard(&data, "gog:1", &record).unwrap();
        assert!(!dir.exists());
        assert_eq!(fs::read_to_string(games.join("gog").join("1207664643").join("save.dat")).unwrap(), "mine");
        assert_eq!(fs::read_to_string(games.join("notes.txt")).unwrap(), "mine");
        fs::remove_dir_all(data).unwrap();
        fs::remove_dir_all(games).unwrap();
    }

    #[test]
    fn an_interrupted_download_is_remembered_across_restarts_and_removed_when_canceled() {
        let data = scratch("pending-restart");
        let games = scratch("pending-restart-games");
        let dir = partial_download(&data, &games, "amazon:amzn1.adg.product.1");
        note_pending(&data, "amazon:amzn1.adg.product.1", |r| { r.percent = 41.0; r.total = 9000; r.language = Some("it".into()); }).unwrap();
        // "Restart": nothing in memory, only the record on disk.
        let rows = read_pending(&data);
        let record = &rows["amazon:amzn1.adg.product.1"];
        assert_eq!((record.percent, record.total, record.language.as_deref()), (41.0, 9000, Some("it")));
        assert!(dir_size(&dir) >= 96);
        discard(&data, "amazon:amzn1.adg.product.1", record).unwrap();
        assert!(!games.join("amazon").exists() && games.is_dir());
        // A second cancel of the same download finds nothing to do.
        assert!(read_pending(&data).is_empty());
        fs::remove_dir_all(data).unwrap();
        fs::remove_dir_all(games).unwrap();
    }

    #[test]
    fn stale_transfer_cannot_discard_a_committed_game() {
        for (store, folder) in [("epic", "epic-games"), ("epic", "epic-legendary"), ("gog", "gog-games"),
            ("amazon", "amazon-games"), ("amazon", "amazon-nile/nile")] {
            let data = scratch("stale-journal");
            let id = format!("{store}:123");
            let dir = partial_download(&data, &data.join("games"), &id);
            let record = read_pending(&data).remove(&id).unwrap();
            let registry = data.join(folder).join("installed.json");
            fs::create_dir_all(registry.parent().unwrap()).unwrap();
            fs::write(dir.join("game.exe"), b"keep").unwrap();
            let row = if store == "amazon" { serde_json::json!([{"id":"123", "install_path":dir}]) }
                else { serde_json::json!({"123":{"install_path":dir}}) };
            fs::write(&registry, row.to_string()).unwrap();
            assert_eq!(transfer_committed(&data, &id), Ok(true));
            assert!(discard(&data, &id, &record).is_err());
            assert_eq!(fs::read(dir.join("game.exe")).unwrap(), b"keep");
            fs::write(&registry, b"{").unwrap();
            assert!(transfer_committed(&data, &id).is_err());
            assert!(discard(&data, &id, &record).is_err());
            assert!(read_pending(&data).contains_key(&id));
            fs::write(&registry, if store == "amazon" { r#"[{"id":"456"}]"# } else { r#"{"456":{}}"# }).unwrap();
            assert_eq!(transfer_committed(&data, &id), Ok(false));
            discard(&data, &id, &record).unwrap();
            assert!(!dir.exists());
            fs::remove_dir_all(data).unwrap();
        }
    }

    #[test]
    fn cleanup_never_empties_a_folder_that_is_not_the_downloads_own() {
        let data = scratch("pending-foreign");
        let games = scratch("pending-foreign-games");
        let dir = games.join("epic").join("Other");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("keep.txt"), "mine").unwrap();
        // The record names a folder Aster didn't create and that has no Aster mark for this game.
        let record = Pending { root: games.to_string_lossy().into_owned(), dir: dir.to_string_lossy().into_owned(), ..Default::default() };
        discard(&data, "epic:Other", &record).unwrap();
        assert_eq!(fs::read_to_string(dir.join("keep.txt")).unwrap(), "mine");
        // Nor one outside `<root>\<store>\<id>`, even marked.
        fs::write(games.join(PREFIX), "epic:Other").unwrap();
        let record = Pending { root: games.to_string_lossy().into_owned(), dir: games.to_string_lossy().into_owned(),
            created: vec![games.to_string_lossy().into_owned()], ..Default::default() };
        discard(&data, "epic:Other", &record).unwrap();
        assert!(dir.join("keep.txt").is_file());
        // An empty game folder that was there before keeps existing; what the download put in it goes.
        let empty = games.join("epic").join("Was");
        fs::create_dir_all(&empty).unwrap();
        fs::write(empty.join(PREFIX), "epic:Was").unwrap();
        fs::create_dir_all(empty.join("Bin")).unwrap();
        fs::write(empty.join("Bin").join("x.bin"), [0u8; 8]).unwrap();
        let record = Pending { root: games.to_string_lossy().into_owned(), dir: empty.to_string_lossy().into_owned(), ..Default::default() };
        discard(&data, "epic:Was", &record).unwrap();
        assert!(empty.is_dir() && fs::read_dir(&empty).unwrap().next().is_none());
        fs::remove_dir_all(data).unwrap();
        fs::remove_dir_all(games).unwrap();
    }

    #[test]
    fn room_to_spare_matches_the_install_dialog() {
        let gb = 1u64 << 30;
        assert!(fits(11 * gb, 10 * gb));
        assert!(!fits(10 * gb, 10 * gb));
        assert!(!fits(10 * gb + (200 << 20), 10 * gb));
        assert!(fits(0u64.saturating_add(300 << 20), 0));
    }

    #[test]
    fn install_dialog_languages_and_folders_are_checked() {
        assert_eq!(epic_language("it"), "it");
        assert_eq!(epic_language("es"), "es-ES");
        assert_eq!(epic_language("pt-PT"), "pt-BR");
        assert_eq!(epic_language("xx"), "en");
        assert!(checked_root("").is_err());
        assert!(checked_root("relative\\folder").is_err());
        let temp = std::env::temp_dir();
        assert_eq!(checked_root(&temp.to_string_lossy()).unwrap(), temp);
        assert!(checked_root(&temp.join("..").to_string_lossy()).is_err());
    }

    #[test]
    fn amazon_games_launch_from_their_fuel_plan() {
        let temp = std::env::temp_dir().join(format!("aster-fuel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(temp.join("Bin")).unwrap();
        fs::write(temp.join("Bin").join("Game.exe"), []).unwrap();
        fs::write(temp.join("fuel.json"), r#"{ "Main": { "Command": "Bin\\Game.exe", "Args": ["-x"], "WorkingSubdirOverride": "Bin", }, }"#).unwrap();
        let (exe, args, cwd) = amazon_plan(&temp).unwrap();
        assert!(exe.ends_with("Game.exe") && args == ["-x"] && cwd.ends_with("Bin"));
        fs::write(temp.join("fuel.json"), r#"{"Main":{"Command":"..\\evil.exe"}}"#).unwrap();
        assert!(amazon_plan(&temp).is_none());
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn registries_read_both_formats_and_web_claims_are_not_installable() {
        let epic = parse_registry(br#"{"A":{"install_path":"x"}}"#, Store::Epic).unwrap();
        assert!(epic.contains_key("A"));
        let amazon = parse_registry(br#"[{"id":"amzn1.adg.product.1","path":"x"}]"#, Store::Amazon).unwrap();
        assert!(amazon.contains_key("amzn1.adg.product.1"));
        assert!(parse_registry(b"[]", Store::Epic).is_none());
        assert!(installable_with(&game("amazon", "amzn1.adg.product.1"), false));
        assert!(!installable_with(&game("amazon", "web.claim"), true));
        assert!(!installable_with(&game("gog", "123"), false));
        assert!(installable_with(&game("gog", "123"), true));
        assert!(!installable_with(&game("gog", "12a"), true));
        let gog = parse_registry(br#"{"1207664643":{"install_path":"x"}}"#, Store::Gog).unwrap();
        assert!(gog.contains_key("1207664643"));
    }
}
