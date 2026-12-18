//! Epic Games, GOG and Amazon Games installs, launches and uninstalls inside Aster, natively
//! (epic_install.rs, gog_install.rs, amazon_games.rs), for the accounts signed in under
//! Settings → General → Accounts. Games go to a game folder (`<folder>\<store>\<id>`): Aster's own
//! (`<data>\Games`) or one the player chose in the install dialog, marked as Aster's own;
//! installs made by the stores' own apps are never adopted or removed here.
use crate::{
    amazon_games, amazon_manifest,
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

#[path = "store_managed_updates.rs"]
mod managed_updates;
pub(crate) use managed_updates::{available_updates, record_inventory, start_update, validate_inventory_paths, AvailableUpdate};
#[path = "store_game_move.rs"]
mod game_move;
pub(crate) use game_move::{drives, move_install, Drive};

const BAD: &str = "Aster couldn't verify this installation";
const BUSY: &str = "A store operation is already running";
const PREFIX: &str = ".aster-managed-install";
static JOBS: LazyLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = LazyLock::new(Default::default);
static EPIC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static GOG_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Game folders the player chose in the install dialog, most recent first (beside Aster's own).
const LOCATIONS: &str = "install-locations.json";
/// Downloads under way or interrupted, with what each one created: a canceled or failed download
/// (or one interrupted by a crash, then canceled) leaves nothing behind.
const PENDING: &str = "install-pending.json";
static PENDING_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, PartialEq)]
enum Store {
    Epic,
    Gog,
    Amazon,
}

impl Store {
    fn lock(self) -> &'static tokio::sync::Mutex<()> {
        match self {
            Self::Epic => &EPIC_LOCK,
            Self::Gog => &GOG_LOCK,
            Self::Amazon => crate::connected_catalogs::Catalog::Amazon.lock(),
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
        _ => None,
    }
}

/// Whether this store game is one Aster installs itself. Epic and Amazon games always are (signed
/// in or not: the page then says to sign in); GOG games when the GOG account is signed in to Aster,
/// otherwise GOG Galaxy installs them as before (external_installs.rs).
pub(crate) fn installable_with(game: &Game, gog_signed_in: bool) -> bool {
    match provider(game) {
        Some(Store::Gog) => gog_signed_in,
        Some(_) => true,
        None => false,
    }
}
pub(crate) fn installable(state: &AppState, game: &Game) -> bool {
    let gog = game.source == "gog" && gog_signed_in(state);
    installable_with(game, gog)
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
    let mut roots = chosen_roots(app);
    roots.retain(|p| p != root);
    roots.insert(0, root.to_owned());
    roots.truncate(16);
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
}

/// What the install dialog offers for one game.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallOptions {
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
const EPIC_LANGUAGES: [&str; 16] = ["ar", "de", "en", "es-ES", "es-MX", "fr", "it", "ja", "ko", "pl", "pt-BR", "ru", "th", "tr", "zh-Hans", "zh-Hant"];

fn epic_language(app_language: &str) -> String {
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
    let store = provider(g).ok_or(BAD)?;
    if !signed_in(app, g) { return Err(sign_in_needed(g)); }
    let roots = install_roots(app);
    let pending = pending_for(app, &g.id);
    let partial = pending.as_ref().map(|r| PathBuf::from(&r.root))
        .or_else(|| roots.iter().find(|base| desired(base, g).join(PREFIX).is_file()).cloned());
    let partial_bytes = partial.as_ref().map(|base| dir_size(&desired(base, g))).filter(|b| *b > 0);
    let language_locked = store == Store::Gog && partial.is_some();
    let root = partial.unwrap_or_else(|| default_root(app));
    let free = free_bytes(if root.is_dir() { &root } else { root.ancestors().find(|p| p.is_dir()).unwrap_or(&root) });
    let (languages, language, size, size_by_language) = match store {
        // Epic's launch locale is separate from the publisher's selective-download tags.
        Store::Epic => (Vec::new(), Some(epic_language(app_language)), None, Default::default()),
        Store::Gog => {
            let previous = pending.as_ref().and_then(|r| r.language.as_deref());
            let preferred = if language_locked { "en" } else { app_language };
            let choices = crate::gog_install::options(&app.state::<AppState>(), g, previous, preferred).await?;
            (choices.available, choices.selected, Some(choices.size).filter(|s| *s > 0), choices.sizes)
        }
        Store::Amazon => (Vec::new(), None, None, Default::default()),
    };
    Ok(InstallOptions { location: root.to_string_lossy().into_owned(), free_bytes: free, languages, language,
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
    let dir = app.state::<AppState>().dir().to_owned();
    match store {
        Store::Epic => epic_registry_paths(&dir),
        Store::Gog => vec![dir.join("gog-games").join("installed.json")],
        Store::Amazon => vec![amazon_games::root(app).join("installed.json"), amazon_games::legacy(app).join("installed.json")],
    }
}

fn parse_registry(data: &[u8], store: Store) -> Option<HashMap<String, Value>> {
    let data: Value = serde_json::from_slice(data).ok()?;
    match store {
        Store::Amazon => data.as_array()?.iter().map(|row| Some((row["id"].as_str()?.to_owned(), row.clone()))).collect(),
        Store::Epic | Store::Gog => Some(data.as_object()?.iter().map(|(id, row)| (id.clone(), row.clone())).collect()),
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

/// Rewrites one store's registries with `id` set to `row`, or removed when `row` is None.
fn write_registry(app: &AppHandle, store: Store, id: &str, row: Option<Value>) -> Result<(), String> {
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
            Store::Epic | Store::Gog => serde_json::to_vec_pretty(&rows.into_iter().collect::<serde_json::Map<_, _>>()),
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
    for (store, name) in [(Store::Epic, "epic"), (Store::Gog, "gog"), (Store::Amazon, "amazon")] {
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
    let state = app.state::<AppState>();
    let cache = state.cache.lock().unwrap();
    let mut present: HashSet<String> = games.iter().map(|game| game.id.clone()).collect();
    for (store, name, enabled) in [(Store::Epic, "epic", sources.epic), (Store::Gog, "gog", sources.gog), (Store::Amazon, "amazon", sources.amazon)] {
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
        None => false,
    }
}

/// What to tell the player when an Epic, GOG or Amazon game can't install from Aster yet.
pub(crate) fn sign_in_needed(g: &Game) -> String {
    let store = match g.source.as_str() { "epic" => "Epic Games", "gog" => "GOG", _ => "Amazon Games" };
    format!("Sign in to {store} in Settings → General → Accounts to install this game")
}

#[cfg_attr(not(windows), allow(dead_code))]
const NO_ROOM: &str = "There isn't enough free space in the chosen folder for this game. Choose a folder on another drive.";
/// Whether `needed` bytes fit in `free`, with room to spare for the file system (the install
/// dialog asks the same: StoreInstallDialog.tsx).
#[cfg_attr(not(windows), allow(dead_code))]
fn fits(free: u64, needed: u64) -> bool {
    free >= needed.saturating_add(needed / 50).saturating_add(256 << 20)
}

/// Refuses an install that won't fit, with room to spare for the file system.
pub(crate) fn ensure_space(dir: &Path, needed: u64) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
        };
        let existing = dir_size(dir);
        if ok != 0 && !fits(free.saturating_add(existing), needed) {
            return Err(NO_ROOM.into());
        }
    }
    #[cfg(not(windows))]
    let _ = (dir, needed);
    Ok(())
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
    // An interrupted download of this game elsewhere goes first: the new one starts clean.
    if let Some(old) = read_pending(&data).remove(&g.id).filter(|r| Path::new(&r.dir) != dir) {
        discard(&data, &g.id, &old)?;
    }
    let missing = missing_folders(&dir);
    note_pending(&data, &g.id, |record| {
        record.root = base.to_string_lossy().into_owned();
        record.dir = dir.to_string_lossy().into_owned();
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
    total: u64,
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
    read_pending(app.state::<AppState>().dir()).remove(id)
}

/// The folders above and including `dir` that don't exist yet, outermost first.
fn missing_folders(dir: &Path) -> Vec<PathBuf> {
    let mut missing: Vec<PathBuf> = dir.ancestors().take_while(|p| !p.as_os_str().is_empty() && fs::symlink_metadata(p).is_err())
        .map(Path::to_owned).collect();
    missing.reverse();
    missing
}

/// Removes everything a download wrote: the game's folder (all of it when the download created
/// it, only its contents when it was there already and empty), then the folders it created
/// around it once they're empty, then its record. Never touches a folder holding anything else:
/// one without Aster's mark for this game and not created by the download stays as it is.
fn discard(data: &Path, id: &str, record: &Pending) -> Result<(), String> {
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
    read_pending(app.state::<AppState>().dir()).into_iter().filter(|(id, _)| !running.contains(id)).map(|(id, record)| {
        let downloaded = dir_size(Path::new(&record.dir));
        Progress { id, state: "paused".into(), percent: record.percent, downloaded, total: record.total.max(downloaded), error: None }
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
        Progress { id: g.id.clone(), state: state.into(), percent: p, downloaded: bytes, total, error: err },
    );
}

async fn install_one(app: &AppHandle, g: &Game, choice: &InstallChoice, cancel: &AtomicBool) -> Result<(), String> {
    let store = provider(g).ok_or(BAD)?;
    let _guard = store.lock().lock().await;
    if cancel.load(Ordering::Acquire) {
        return Err("canceled".into());
    }
    if !signed_in(app, g) {
        return Err(sign_in_needed(g));
    }
    let chosen = choice.location.as_deref().map(checked_root).transpose()?;
    if let Some(row) = row_for(app, g) {
        if checked_path_any(&install_roots(app), g, &row).is_none() {
            return Err("The registry names an installation outside Aster's game folder".into());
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
    progress(app, g, "downloading", 0.0, 0, 0, None);
    let data = app.state::<AppState>().dir().to_owned();
    let mut last = std::time::Instant::now();
    let mut noted = std::time::Instant::now();
    let mut report = |percent: f32, done: u64, total: u64| {
        if last.elapsed().as_millis() >= 250 || percent >= 100.0 {
            last = std::time::Instant::now();
            progress(app, g, "downloading", percent.min(99.9), done, total, None);
        }
        // Now and then, for the page of a download a crash interrupts.
        if noted.elapsed().as_secs() >= 5 {
            noted = std::time::Instant::now();
            let _ = note_pending(&data, &g.id, |r| { r.percent = percent.min(99.9); r.total = total; });
        }
    };
    let row = match store {
        Store::Epic => crate::epic_install::install(app, g, &dir, language, cancel, &mut report).await?,
        Store::Gog => crate::gog_install::install(app, g, &dir, language, cancel, &mut report).await?,
        Store::Amazon => amazon_games::install(app, g, &dir, cancel, &mut report).await?,
    };
    if cancel.load(Ordering::Acquire) {
        return Err("canceled".into());
    }
    progress(app, g, "installing", 100.0, 0, 0, None);
    write_registry(app, store, &g.source_id, Some(row))?;
    if !managed(app, g) {
        let _ = write_registry(app, store, &g.source_id, None);
        return Err("The download finished but the game's program wasn't found".into());
    }
    // Installed: the folder joins the ones Aster looks in, and the download's record goes.
    let base = dir.parent().and_then(Path::parent).map(Path::to_owned);
    if let Some(root) = base.filter(|r| !crate::paths::get().game_roots().contains(r)) { remember_root(app, &root)?; }
    let _ = forget_pending(&data, &g.id);
    Ok(())
}
pub(crate) fn start(app: &AppHandle, g: &Game, choice: InstallChoice) -> Result<(), String> {
    if !installable(&app.state::<AppState>(), g) {
        return Err(BAD.into());
    }
    if !signed_in(app, g) {
        return Err(sign_in_needed(g));
    }
    let token = Arc::new(AtomicBool::new(false));
    {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(&g.id) {
            return Ok(());
        }
        jobs.insert(g.id.clone(), token.clone());
    }
    progress(app, g, "pending", 0.0, 0, 0, None);
    let app = app.clone();
    let g = g.clone();
    tauri::async_runtime::spawn(async move {
        let result = install_one(&app, &g, &choice, &token).await;
        JOBS.lock().unwrap().remove(&g.id);
        match result {
            Ok(()) => {
                update(&app, &g, true);
                progress(&app, &g, "done", 100.0, 0, 0, None)
            }
            // Nothing of a download that didn't finish stays on the PC.
            Err(e) if e == "canceled" => match discard_download(&app, &g.id).await {
                Ok(()) => progress(&app, &g, "canceled", 0.0, 0, 0, None),
                Err(left) => {
                    crate::log::warn(&format!("install {} canceled, cleanup failed: {left}", g.id));
                    progress(&app, &g, "error", 0.0, 0, 0, Some(left))
                }
            },
            Err(e) => {
                crate::log::warn(&format!("install {} failed: {e}", g.id));
                if let Err(left) = discard_download(&app, &g.id).await {
                    crate::log::warn(&format!("install {} cleanup failed: {left}", g.id));
                }
                progress(&app, &g, "error", 0.0, 0, 0, Some(e))
            }
        }
    });
    Ok(())
}
/// Stops a download Aster is running, or removes what an interrupted one left; false when this
/// game has neither.
pub(crate) fn cancel(app: &AppHandle, id: &str) -> bool {
    if let Some(token) = JOBS.lock().unwrap().get(id) {
        token.store(true, Ordering::Release);
        return true;
    }
    if !read_pending(app.state::<AppState>().dir()).contains_key(id) { return false; }
    let (app, id) = (app.clone(), id.to_owned());
    tauri::async_runtime::spawn(async move {
        let p = |state: &str, error: Option<String>| Progress { id: id.clone(), state: state.into(), percent: 0.0, downloaded: 0, total: 0, error };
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
    let _guard = store.lock().try_lock().map_err(|_| BUSY)?;
    let row = row_for(app, g).ok_or(BAD)?;
    let dir = checked_path_any(&install_roots(app), g, &row).ok_or(BAD)?;
    if !safe_tree(&dir) {
        return Err("The installation contains an unexpected filesystem link".into());
    }
    let store_dir = install_roots(app).into_iter().find(|base| checked_path(base, g, &row).as_ref() == Some(&dir))
        .ok_or(BAD)?.join(&g.source);
    let target = dir.clone();
    let game = g.clone();
    tauri::async_runtime::spawn_blocking(move || {
        fs::remove_dir_all(&target)?;
        if store != Store::Amazon { managed_updates::remove_retired(&game, &store_dir, &target); }
        Ok::<(), std::io::Error>(())
    }).await
        .map_err(|_| BAD)?.map_err(|_| "Some game files are in use. Close the game and try again.")?;
    write_registry(app, store, &g.source_id, None)?;
    update(app, g, false);
    let _ = app.emit("game-uninstalled", &g.id);
    Ok(())
}
pub(crate) fn launch(app: &AppHandle, g: &Game, extra: &[std::ffi::OsString]) -> Result<Option<u32>, String> {
    let store = provider(g).ok_or(BAD)?;
    let _operation = store.lock().try_lock().map_err(|_| BUSY)?;
    if JOBS.lock().unwrap().contains_key(&g.id) { return Err(BUSY.into()); }
    let row = row_for(app, g).ok_or(BAD)?;
    let (dir, exe) = install_info_any(&install_roots(app), g, &row).ok_or(BAD)?;
    match store {
        Store::Epic => crate::epic_install::launch(app, &row, &exe, extra),
        Store::Gog => crate::gog_install::launch(&dir, &exe, &row, extra),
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

    fn game(provider: &str, id: &str) -> Game {
        crate::external_stores::entry(provider, id.into(), "Aster QA", None).unwrap()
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
