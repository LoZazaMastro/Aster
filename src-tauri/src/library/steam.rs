use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::Scan;
use crate::model::{Art, Game, Launch};
use crate::vdf::{self, Vdf};

/// Tools and runtimes that Steam installs as "apps" but nobody wants on a game shelf.
const BLOCKED_IDS: &[u32] = &[228980, 250820, 993090, 1070560, 1391110, 1628350, 1493710, 2180100, 1826330, 1161040];

const STEAMID64_BASE: u64 = 76561197960265728;

pub fn scan(linked: Option<u64>) -> Scan {
    let Some(root) = steam_root() else { return Scan::default() };
    let usage = user_playtime(&root, linked, crate::steam_local_stats::active_user());
    let mut out = Scan { asset_dirs: vec![root.join("appcache").join("librarycache")], ..Default::default() };
    // Without the list of libraries only the main one is read: the others' games keep their last entry.
    if let Err(error) = fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) {
        if super::read_failed(&error) { out.skip_record("steam", &format!("libraryfolders.vdf: {error}")); }
    }
    for (id, path) in manifest_locations(&root, None) {
        let Some(apps) = path.parent() else { continue };
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                if super::read_failed(&error) { out.skip_record("steam", &format!("appmanifest_{id}.acf: {error}")); }
                continue;
            }
        };
        if let Some(game) = manifest_game(&root, apps, id, &path, &text, &usage, &mut out) {
            out.games.push(game);
        }
    }
    out
}

/// One appmanifest's game. A manifest that cannot be parsed is reported and skipped; one that
/// simply describes no installed game (an update in progress, a tool) is skipped quietly.
fn manifest_game(root: &Path, apps: &Path, id: u32, path: &Path, text: &str, usage: &HashMap<u32, (u64, i64)>,
    out: &mut Scan) -> Option<Game> {
    let manifest = vdf::parse(text);
    let Some(state) = manifest.get("AppState") else {
        out.skip_record("steam", &format!("appmanifest_{id}.acf: no AppState"));
        return None;
    };
    if state.str("appid").and_then(|v| v.parse::<u32>().ok()) != Some(id) { return None; }
    if state.str("SizeOnDisk") == Some("0") && copy_state(id, path) == Some(CopyState::Empty) { return None; }
    game_from_manifest(root, apps, state, usage)
}

/// Every library's `steamapps` folder: its appmanifest files say what is installed, and the
/// first one also holds libraryfolders.vdf, which lists the others.
#[cfg(windows)]
pub(crate) fn watched_folders() -> Vec<PathBuf> {
    let Some(root) = steam_root() else { return Vec::new() };
    library_paths(&root, None).into_iter().map(|(path, _)| path.join("steamapps")).collect()
}

pub(crate) fn steam_client() -> Option<PathBuf> {
    let client = steam_root()?.join("steam.exe");
    client.is_file().then_some(client)
}

/// The folder of an installed Steam app, tools included (they are not in the library).
#[cfg(windows)]
pub(crate) fn app_install_dir(appid: u32) -> Option<PathBuf> {
    let root = steam_root()?;
    library_paths(&root, None).into_iter().find_map(|(library, _)| {
        let apps = library.join("steamapps");
        let text = fs::read_to_string(apps.join(format!("appmanifest_{appid}.acf"))).ok()?;
        let manifest = vdf::parse(&text);
        let state = manifest.get("AppState")?;
        let flags: u32 = state.str("StateFlags").and_then(|s| s.parse().ok()).unwrap_or(0);
        if flags & 4 == 0 { return None; }
        let folder = state.str("installdir")?.to_owned();
        if folder.is_empty() || folder == "." || folder == ".." || folder.contains(['\\', '/', ':'])
            || folder.chars().any(char::is_control)
        {
            return None;
        }
        let dir = apps.join("common").join(folder);
        dir.is_dir().then_some(dir)
    })
}

fn installed_app(state: &Vdf) -> Option<(u32, String)> {
    let appid: u32 = state.str("appid")?.parse().ok()?;
    let name = state.str("name")?.trim().to_string();
    let flags: u32 = state.str("StateFlags").and_then(|s| s.parse().ok()).unwrap_or(0);
    // Bit 4 = fully installed; other bits (update queued, etc.) may ride along.
    if flags & 4 == 0 || is_blocked(appid, &name) {
        return None;
    }
    Some((appid, name))
}

pub(crate) fn installed_folders(apps: &Path) -> Vec<(PathBuf, String)> {
    let Ok(entries) = fs::read_dir(apps) else { return Vec::new(); };
    entries.flatten().filter_map(|entry| {
        let file = entry.file_name();
        let appid = file.to_str()?.strip_prefix("appmanifest_")?.strip_suffix(".acf")?.parse::<u32>().ok()?;
        let path = entry.path();
        let info = fs::symlink_metadata(&path).ok()?;
        if !info.is_file() || info.len() > 1_048_576 || crate::replaced_media::reparse_point(&info) { return None; }
        let document = vdf::parse(&fs::read_to_string(path).ok()?);
        let state = document.get("AppState")?;
        let (id, title) = installed_app(state)?;
        if id != appid { return None; }
        let folder = state.str("installdir")?;
        if folder.is_empty() || folder == "." || folder == ".." || folder.contains(['\\', '/', ':'])
            || folder.chars().any(char::is_control) { return None; }
        Some((apps.join("common").join(folder), title))
    }).collect()
}

fn game_from_manifest(root: &Path, apps: &Path, state: &Vdf, usage: &HashMap<u32, (u64, i64)>) -> Option<Game> {
    let (appid, name) = installed_app(state)?;
    let mut game = Game::new("steam", appid.to_string(), name, Launch::Uri { uri: format!("steam://rungameid/{appid}") });
    if let Some(dir) = state.str("installdir") {
        game.install_dir = Some(apps.join("common").join(dir).to_string_lossy().to_string());
    }
    game.size_bytes = state.str("SizeOnDisk").and_then(|s| s.parse().ok());
    game.steam_app_id = Some(appid);
    game.art = local_art(root, appid);
    game.art.extend(&cdn_art(appid));
    if let Some(&(minutes, last)) = usage.get(&appid) {
        game.playtime_minutes = minutes;
        game.last_played = played_date(minutes, last);
    }
    Some(game)
}

/// Steam's actual per-title transfer counters and state.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Manifest {
    pub flags: u32,
    pub build_id: Option<u64>,
    pub to_download: u64,
    pub downloaded: Option<u64>,
    pub to_stage: u64,
    pub staged: u64,
}

impl Manifest {
    /// "Update required" joins the installed bit while the game is being removed.
    pub fn installed(&self) -> bool {
        self.flags & 4 != 0 && self.flags & 2 == 0
    }

    pub(crate) fn updated_from(&self, build: u64) -> bool {
        self.installed() && self.build_id.is_some_and(|id| id > 0 && id != build)
    }

    /// Steam got to this game; until then it sits in the queue.
    pub fn started(&self) -> bool {
        self.flags & 1024 != 0
    }

    /// On its way for the first time, as opposed to an update of a game that can already play.
    pub fn downloading(&self) -> bool {
        self.flags & 2 != 0 && self.flags & 4 == 0
    }

    /// An installed title requiring an update does not imply Steam has started transferring it.
    pub fn transfer_phase(&self) -> Option<&'static str> {
        const UNINSTALLING: u32 = 2048;
        const UPDATE_RUNNING: u32 = 256;
        const UPDATE_PAUSED: u32 = 512;
        const VALIDATING: u32 = 131_072;
        const ADDING_FILES: u32 = 262_144;
        const PREALLOCATING: u32 = 524_288;
        const DOWNLOADING: u32 = 1_048_576;
        const STAGING: u32 = 2_097_152;
        const COMMITTING: u32 = 4_194_304;
        const UPDATE_STOPPING: u32 = 8_388_608;

        if self.flags & UNINSTALLING != 0 {
            return None;
        }
        if self.flags & (UPDATE_PAUSED | UPDATE_STOPPING) != 0 {
            return Some("paused");
        }
        if self.flags & DOWNLOADING != 0 {
            return Some("downloading");
        }
        if self.flags & (VALIDATING | ADDING_FILES | STAGING | COMMITTING) != 0 {
            return Some("installing");
        }
        if self.flags & PREALLOCATING != 0 {
            return Some("pending");
        }
        if self.started() || self.flags & UPDATE_RUNNING != 0 {
            if (self.to_stage > 0 && self.staged >= self.to_stage)
                || (self.to_download > 0 && self.downloaded.is_some_and(|bytes| bytes >= self.to_download))
            {
                return Some("installing");
            }
            if self.to_download > 0 && self.downloaded.is_some_and(|bytes| bytes > 0) {
                return Some("downloading");
            }
            return Some("pending");
        }
        (self.downloading() && self.flags & (32 | 128) == 0).then_some("pending")
    }
}

fn parse_manifest(text: &str) -> Option<Manifest> {
    let manifest = vdf::parse(text.trim_start_matches('\u{feff}'));
    manifest_fields(manifest.get("AppState")?)
}

fn manifest_fields(state: &Vdf) -> Option<Manifest> {
    let number = |key: &str| state.str(key).and_then(|s| s.parse().ok());
    Some(Manifest {
        flags: state.str("StateFlags")?.parse().ok()?,
        build_id: number("buildid"),
        to_download: number("BytesToDownload").unwrap_or_default(),
        downloaded: number("BytesDownloaded"),
        to_stage: number("BytesToStage").unwrap_or_default(),
        staged: number("BytesStaged").unwrap_or_default(),
    })
}
pub fn read_manifest(path: &Path) -> Option<Manifest> {
    parse_manifest(&fs::read_to_string(path).ok()?)
}

pub fn manifest_path(appid: u32) -> Option<PathBuf> {
    let root = steam_root()?;
    manifest_locations(&root, Some(appid)).remove(&appid)
}

/// A read-only recovery can observe another volume only when Steam identifies it.
/// Catalog selection, explicit installs, updates and removal keep their own paths.
#[cfg(any(windows, test))]
pub(crate) fn restored_download(
    root: &Path, id: u32, preferred: &Path, active_library: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    let candidate = || {
        let mut original = false;
        let mut other = None;
        for (library, _) in library_paths(root, None) {
            let apps = library.join("steamapps");
            let path = apps.join(format!("appmanifest_{id}.acf"));
            if !path.try_exists().ok()? { continue; }
            if !ordinary_directory(&library) || !ordinary_directory(&apps) { return None; }
            let text = read_update_manifest(&path)?;
            let document = vdf::parse_strict(text.trim_start_matches('\u{feff}'))?;
            let state = document.get("AppState")?;
            if document.entries().len() != 1 || ["appid", "StateFlags"].iter().any(|key| {
                state.entries().iter().filter(|(k, _)| k.eq_ignore_ascii_case(key)).count() != 1
            }) || state.str("appid")?.parse::<u32>().ok()? != id { return None; }
            let record = manifest_fields(state)?;
            if !record.downloading() || !matches!(record.transfer_phase(), Some("downloading" | "paused")) { return None; }
            if path == preferred {
                original = true;
            } else {
                if other.is_some() || record.transfer_phase() != Some("downloading") { return None; }
                let staging = apps.join("downloading");
                if !ordinary_directory(&staging) || !ordinary_directory(&staging.join(id.to_string())) {
                    return None;
                }
                other = Some((library, path));
            }
        }
        original.then_some(other?)
    };
    let (library, path) = candidate()?;
    if active_library()? != library || candidate()?.1 != path { return None; }
    Some(path)
}

pub(crate) fn app_manifest_locations() -> Vec<(u32, PathBuf)> {
    steam_root().map(|root| manifest_locations(&root, None).into_iter().collect()).unwrap_or_default()
}

fn visit_manifest_locations(
    root: &Path, only: Option<u32>, vacant: Option<&mut std::collections::BTreeSet<u32>>,
    mut visit: impl FnMut(u32, bool, PathBuf),
) {
    let include_indexed_paths = vacant.is_some();
    for (library, owned) in library_paths(root, vacant) {
        let apps = library.join("steamapps");
        if let Some(id) = only {
            let path = apps.join(format!("appmanifest_{id}.acf"));
            if path.is_file() || include_indexed_paths && owned.contains(&id) { visit(id, owned.contains(&id), path); }
        } else {
            if include_indexed_paths {
                for id in &owned { visit(*id, true, apps.join(format!("appmanifest_{id}.acf"))); }
            }
            let Ok(entries) = fs::read_dir(&apps) else { continue };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(id) = name.to_str().and_then(|s| s.strip_prefix("appmanifest_")).and_then(|s| s.strip_suffix(".acf")).and_then(|s| s.parse().ok()) else { continue };
                let listed = owned.contains(&id);
                if !include_indexed_paths || !listed { visit(id, listed, entry.path()); }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CopyState {
    Installed { flags: u32 },
    Empty,
}

fn entry_exists(path: &Path) -> Option<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Some(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

/// Inspect the exact record and its own folder. A date, title, or pending
/// transfer alone cannot identify the installed volume.
fn copy_state(id: u32, path: &Path) -> Option<CopyState> {
    let text = read_update_manifest(path)?;
    let document = vdf::parse_strict(text.trim_start_matches('\u{feff}'))?;
    let state = document.get("AppState")?;
    if document.entries().len() != 1 || ["appid", "installdir", "StateFlags", "SizeOnDisk", "buildid"].iter().any(|key| {
        state.entries().iter().filter(|(k, _)| k.eq_ignore_ascii_case(key)).count() > 1
    }) || installed_app(state)?.0 != id { return None; }
    let record = manifest_fields(state)?;
    if record.flags & 2048 != 0 { return None; }
    let apps = path.parent()?;
    if !ordinary_directory(apps.parent()?) || !ordinary_directory(apps) { return None; }
    let common = apps.join("common");
    let game = install_directory(path, state)?;
    let size = match state.get("SizeOnDisk") {
        Some(value) => Some(value.as_str()?.parse::<u64>().ok()?),
        None => None,
    };
    if entry_exists(&common)? {
        if !ordinary_directory(&common) { return None; }
        if entry_exists(&game)? {
            if !ordinary_directory(&game) { return None; }
            if let Some(item) = fs::read_dir(&game).ok()?.next() {
                let info = fs::symlink_metadata(item.ok()?.path()).ok()?;
                if crate::replaced_media::reparse_point(&info) || size == Some(0) { return None; }
                return record.build_id.filter(|v| *v > 0).map(|_| CopyState::Installed { flags: record.flags });
            }
        }
    }
    if size != Some(0) || !matches!(record.flags, 4 | 6) { return None; }
    for subdir in ["downloading", "temp"] {
        let base = apps.join(subdir);
        if entry_exists(&base)? && (!ordinary_directory(&base) || entry_exists(&base.join(id.to_string()))?) {
            return None;
        }
    }
    Some(CopyState::Empty)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstalledAction { Update, Remove }

/// Steam acts by AppID. A second manifest always precludes removal. Updating
/// past an empty remnant requires a single positive index on the installed disk.
fn action_path(root: &Path, id: u32, action: InstalledAction) -> Option<PathBuf> {
    let mut selected = None;
    let mut remnant = false;
    for (library, registered) in checked_libraries(root, Some(id))? {
        let path = library.join("steamapps").join(format!("appmanifest_{id}.acf"));
        if !entry_exists(&path)? {
            if registered.is_some() && (registered != Some(0) || !missing_on_mounted_library(&library, id)) {
                return None;
            }
            continue;
        }
        match copy_state(id, &path)? {
            CopyState::Installed { flags: 4 | 6 } if selected.is_none() => selected = Some((path, registered)),
            CopyState::Empty if action == InstalledAction::Update && registered == Some(0) => remnant = true,
            _ => return None,
        }
    }
    let (path, registered) = selected?;
    (!remnant || registered.is_some_and(|value| value > 0)).then_some(path)
}

#[cfg(windows)]
pub(crate) fn action_matches(id: u32, expected: &Path, action: InstalledAction) -> bool {
    steam_root().and_then(|root| action_path(&root, id, action)).as_deref() == Some(expected)
}

/// Moving a game can leave an obsolete manifest on another volume. Steam indexes the
/// owning volume in libraryfolders.vdf; older clients omit this index.
fn manifest_locations(root: &Path, only: Option<u32>) -> BTreeMap<u32, PathBuf> {
    catalog_paths(root, only, &mut Default::default())
}

fn catalog_paths(root: &Path, only: Option<u32>, duplicates: &mut std::collections::BTreeSet<u32>) -> BTreeMap<u32, PathBuf> {
    let mut found = BTreeMap::<u32, (bool, PathBuf)>::new();
    visit_manifest_locations(root, only, None, |id, listed, path| {
        let prefer = match found.get(&id) {
            None => true,
            Some((was_listed, previous)) => {
                duplicates.insert(id);
                let rank = |listed: bool, path: &Path| {
                    let present = matches!(copy_state(id, path), Some(CopyState::Installed { .. }));
                    let flags = read_manifest(path).map(|m| (m.flags & 4 != 0, m.started() || m.flags & 256 != 0));
                    (present, listed, flags)
                };
                rank(listed, &path) > rank(*was_listed, previous)
            }
        };
        if prefer { found.insert(id, (listed, path)); }
    });
    found.into_iter().map(|(id, (_, path))| (id, path)).collect()
}

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SteamAvailableUpdate {
    app_id: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    scheduled_at: Option<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    actionable: bool,
    #[serde(skip)]
    installed_build: Option<u64>,
}

fn available_update(id: u32, text: &str) -> Option<SteamAvailableUpdate> {
    if id == 0 || !text.trim_end().ends_with('}') { return None; }
    let document = vdf::parse(text.trim_start_matches('\u{feff}'));
    let state = document.get("AppState")?;
    let (manifest_id, title) = installed_app(state)?;
    let flags: u32 = state.str("StateFlags")?.parse().ok()?;
    // The local client records 0x2 | 0x4 for an installed app with a pending update.
    // Other flags can describe a transfer, removed data or an unknown state.
    let scheduled_at = state.str("ScheduledAutoUpdate").and_then(|time| time.parse().ok()).filter(|time| *time > 0);
    let installed_build = state.str("buildid").and_then(|id| id.parse().ok()).filter(|id| *id > 0);
    (manifest_id == id && !title.is_empty() && flags == (0x2 | 0x4))
        .then(|| SteamAvailableUpdate { app_id: id.to_string(), title, scheduled_at, actionable: false, installed_build })
}

fn read_update_manifest(path: &Path) -> Option<String> {
    const LIMIT: u64 = 1_048_576;
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > LIMIT || crate::replaced_media::reparse_point(&info) { return None; }
    let mut text = String::new();
    fs::File::open(path).ok()?.take(LIMIT + 1).read_to_string(&mut text).ok()?;
    if text.len() as u64 > LIMIT { return None; }
    text.trim_end().ends_with('}').then_some(text)
}

fn read_available_update(id: u32, path: &Path) -> Option<SteamAvailableUpdate> {
    let update = available_update(id, &read_update_manifest(path)?)?;
    (copy_state(id, path) != Some(CopyState::Empty)).then_some(update)
}

#[cfg(windows)]
pub(crate) fn pending_update(id: u32) -> Option<(PathBuf, u64)> {
    let root = steam_root()?;
    let build = available_updates_in(&root, Some(id)).ok()?.pop()?.installed_build?;
    let path = manifest_locations(&root, Some(id)).remove(&id)?;
    if read_available_update(id, &path)?.installed_build? != build {
        return None;
    }
    Some((path, build))
}

/// Destructive operations are addressed only by AppID. Reject ambiguous
/// copies, including those normally hidden by the library's move heuristic.
#[cfg(windows)]
pub(crate) fn unique_transfer(id: u32, expected: &Path) -> Option<(Manifest, String)> {
    let root = steam_root()?;
    let mut matching = 0;
    for (library, _) in library_paths(&root, None) {
        let path = library.join("steamapps").join(format!("appmanifest_{id}.acf"));
        if path.try_exists().ok()? {
            if path.canonicalize().ok()? != expected.canonicalize().ok()? { return None; }
            matching += 1;
        }
    }
    if matching != 1 { return None; }
    let text = read_update_manifest(expected)?;
    Some((parse_manifest(&text)?, text))
}

pub(crate) fn read_title_manifest(id: u32, path: &Path) -> Option<Manifest> {
    let text = read_update_manifest(path)?;
    let document = vdf::parse(text.trim_start_matches('\u{feff}'));
    let state = document.get("AppState")?;
    let manifest_id = state.str("appid")?.parse::<u32>().ok()?;
    if id != manifest_id { return None; }
    manifest_fields(state)
}

/// A completed Steam entry must refer to the game folder on the same volume.
/// A cached library entry or a provisional download directory isn't enough.
pub(crate) fn installed_build_at(id: u32, path: &Path) -> Option<u64> {
    let text = read_update_manifest(path)?;
    let document = vdf::parse(text.trim_start_matches('\u{feff}'));
    let state = document.get("AppState")?;
    let record = manifest_fields(state)?;
    if state.str("appid")?.parse::<u32>().ok()? != id || !record.installed()
        || record.flags & 2048 != 0 || record.transfer_phase().is_some() { return None; }
    let build = record.build_id.filter(|n| *n != 0)?;
    let dir = install_directory(path, state)?;
    fs::read_dir(dir).ok()?.next()?.ok()?;
    Some(build)
}

// A component can be updated while the game keeps its build. Compare only
// revisions of the same installed depots, never counters, sizes or timestamps.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TransferRevision {
    folder: PathBuf,
    build: u64,
    target: Option<u64>,
    depots: BTreeMap<u32, u64>,
}

impl TransferRevision {
    pub(crate) fn new_build_pending(&self) -> bool {
        self.target.is_some_and(|target| target != self.build)
    }

    pub(crate) fn changed_from(&self, before: &Self) -> bool {
        self.folder == before.folder && (self.build != before.build || self.depots.iter().any(|(id, revision)|
            before.depots.get(id).is_some_and(|old| old != revision)))
    }
}

pub(crate) fn transfer_revision(id: u32, path: &Path, observed: &Manifest) -> Option<TransferRevision> {
    let text = read_update_manifest(path)?;
    let document = vdf::parse_strict(text.trim_start_matches('\u{feff}'))?;
    let state = document.get("AppState")?;
    // Byte counters can advance between the queue sample and this read.
    // Bind the revision to its title, state and build instead.
    let record = manifest_fields(state)?;
    if document.entries().len() != 1 || id == 0 || state.str("appid")?.parse::<u32>().ok()? != id
        || state.str("SizeOnDisk") == Some("0") || observed.flags & 4 == 0
        || observed.flags & (32 | 128 | 2048 | 131_072) != 0
        || record.flags != observed.flags || record.build_id != observed.build_id { return None; }
    if observed.transfer_phase().is_none() && state.get("UpdateResult").is_some_and(|s| s.as_str() != Some("0")) {
        return None;
    }
    if ["appid", "installdir", "StateFlags", "buildid", "TargetBuildID", "InstalledDepots", "UpdateResult"].iter()
        .any(|key| state.entries().iter().filter(|(k, _)| k.eq_ignore_ascii_case(key)).count() > 1) {
        return None;
    }
    let build = observed.build_id.filter(|value| *value != 0)?;
    let target = state.str("TargetBuildID").and_then(|s| s.parse().ok()).filter(|value| *value != 0);
    let folder = install_directory(path, state)?;
    if ![path.parent()?, folder.parent()?, &folder].into_iter().all(ordinary_directory) { return None; }
    fs::read_dir(&folder).ok()?.next()?.ok()?;
    let mut depots = BTreeMap::new();
    if let Some(items) = state.get("InstalledDepots") {
        for (key, depot) in items.entries() {
            let Some(number) = key.parse::<u32>().ok().filter(|n| *n > 0) else { continue };
            if depot.entries().iter().filter(|(k, _)| k.eq_ignore_ascii_case("manifest")).count() > 1 { return None; }
            if let Some(revision) = depot.str("manifest").and_then(|s| s.parse::<u64>().ok()).filter(|n| *n > 0) {
                if depots.insert(number, revision).is_some() { return None; }
            }
        }
    }
    Some(TransferRevision { folder, build, target, depots })
}

fn read_active_update(id: u32, path: &Path) -> Option<Manifest> {
    let text = read_update_manifest(path)?;
    let document = vdf::parse(text.trim_start_matches('\u{feff}'));
    let state = document.get("AppState")?;
    let (manifest_id, _) = installed_app(state)?;
    if id == 0 || manifest_id != id { return None; }
    let manifest = manifest_fields(state)?;
    manifest.transfer_phase().is_some().then_some(manifest)
}

fn install_directory(path: &Path, state: &Vdf) -> Option<PathBuf> {
    let folder = state.str("installdir")?;
    if folder.trim().is_empty() || folder.ends_with(['.', ' '])
        || folder.contains(['/', '\\', ':']) || folder.chars().any(char::is_control) { return None; }
    Some(path.parent()?.join("common").join(folder))
}

fn ordinary_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|info| info.is_dir() && !crate::replaced_media::reparse_point(&info))
}

fn missing_on_mounted_library(root: &Path, id: u32) -> bool {
    let apps = root.join("steamapps");
    fs::symlink_metadata(apps.join(format!("appmanifest_{id}.acf")))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        && ordinary_directory(root) && ordinary_directory(&apps) && fs::read_dir(apps).is_ok()
}

fn update_has_content(id: u32, path: &Path, build: u64) -> Option<()> {
    let text = read_update_manifest(path)?;
    if available_update(id, &text)?.installed_build? != build { return None; }
    let document = vdf::parse(text.trim_start_matches('\u{feff}'));
    let apps = path.parent()?;
    let common = apps.join("common");
    let game = install_directory(path, document.get("AppState")?)?;
    if ![apps.parent()?, apps, &common, &game].into_iter().all(ordinary_directory) { return None; }
    fs::read_dir(game).ok()?.next()?.ok()?;
    Some(())
}

fn available_updates_in(root: &Path, only: Option<u32>) -> Result<Vec<SteamAvailableUpdate>, String> {
    fs::read_dir(root.join("steamapps")).map_err(|_| "Could not read the Steam library".to_owned())?;
    let mut found = BTreeMap::<u32, (bool, Option<SteamAvailableUpdate>)>::new();
    let mut vacant = std::collections::BTreeSet::new();
    let mut unlisted = BTreeMap::new();
    let mut duplicates = std::collections::BTreeSet::new();
    visit_manifest_locations(root, only, Some(&mut vacant), |id, listed, path| {
        if found.contains_key(&id) { duplicates.insert(id); }
        let result = read_available_update(id, &path);
        if !listed {
            unlisted.entry(id).and_modify(|candidate| *candidate = None).or_insert(Some(path));
        }
        match found.get_mut(&id) {
            None => { found.insert(id, (listed, result)); }
            Some(previous) if listed && !previous.0 => { *previous = (listed, result); }
            Some(previous) if previous.0 == listed => {
                match (&mut previous.1, result) {
                    // A missing or contrary manifest with equal authority overrides the update.
                    (_, None) => previous.1 = None,
                    // A schedule can be displayed only if all equally authoritative copies agree.
                    (Some(current), Some(next)) => {
                        if current.scheduled_at != next.scheduled_at {
                            current.scheduled_at = None;
                        }
                        if current.installed_build != next.installed_build {
                            current.installed_build = None;
                        }
                    }
                    (None, Some(_)) => {}
                }
            }
            _ => {}
        }
    });
    Ok(found.into_iter().filter_map(|(id, (listed, update))| {
        if duplicates.contains(&id) {
            if let Some(path) = action_path(root, id, InstalledAction::Update) {
                return read_available_update(id, &path);
            }
            if !listed && vacant.contains(&id) { return None; }
            // Keep a schedule agreed by Steam's records, but never offer an
            // action on a build that cannot be attributed to one library.
            return update.map(|mut row| { row.installed_build = None; row });
        }
        let update = update?;
        if !listed && vacant.contains(&id) {
            // Recover only one unambiguous, installed copy. Recheck its build before reporting it.
            update_has_content(id, unlisted.get(&id)?.as_deref()?, update.installed_build?)?;
        }
        Some(update)
    }).collect())
}

/// An installed title Steam has not checked yet: its record says up to date only because Steam has
/// been closed since the update came out (Andrea, 9 Dec: «finché steam non si avvia qui non compare
/// proprio niente»). Titles on a beta branch are left to Steam, which knows that branch's build.
#[derive(Debug, Clone, PartialEq)]
struct UpToDateClaim { appid: u32, title: String, installed_build: u64 }

fn up_to_date_claim(id: u32, text: &str) -> Option<UpToDateClaim> {
    let document = vdf::parse(text.trim_start_matches('\u{feff}'));
    let state = document.get("AppState")?;
    let (manifest_id, title) = installed_app(state)?;
    let flags: u32 = state.str("StateFlags")?.parse().ok()?;
    if state.str("SizeOnDisk") == Some("0") { return None; }
    let beta = ["UserConfig", "MountedConfig"].iter()
        .filter_map(|key| state.get(key)?.str("BetaKey"))
        .any(|branch| !branch.trim().is_empty() && !branch.eq_ignore_ascii_case("public"));
    let installed_build = state.str("buildid")?.parse().ok().filter(|id| *id > 0)?;
    (manifest_id == id && id != 0 && !title.is_empty() && flags == 4 && !beta)
        .then_some(UpToDateClaim { appid: id, title, installed_build })
}

/// The build Steam serves to everyone, from api.steamcmd.net, a public mirror of Steam's app info:
/// Valve offers no public endpoint for it, and the client is the only other source. Andrea chose it
/// over starting Steam (9 Dec). Only the app ID is sent; answers are kept for three hours.
async fn public_build(http: &reqwest::Client, appid: u32) -> Option<u64> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<BTreeMap<u32, (Instant, Option<u64>)>> = Mutex::new(BTreeMap::new());
    const KEEP: Duration = Duration::from_secs(3 * 60 * 60);
    const RETRY: Duration = Duration::from_secs(30 * 60);
    if let Some((at, build)) = CACHE.lock().unwrap().get(&appid).copied() {
        if at.elapsed() < if build.is_some() { KEEP } else { RETRY } { return build; }
    }
    let build = async {
        let response = http.get(format!("https://api.steamcmd.net/v1/info/{appid}")).send().await.ok()?.error_for_status().ok()?;
        if response.content_length().is_some_and(|size| size > 4 * 1024 * 1024) { return None; }
        let body: serde_json::Value = response.json().await.ok()?;
        public_build_in(&body, appid)
    }.await;
    CACHE.lock().unwrap().insert(appid, (Instant::now(), build));
    build
}

fn public_build_in(body: &serde_json::Value, appid: u32) -> Option<u64> {
    if body["status"].as_str() != Some("success") { return None; }
    body["data"][appid.to_string()]["depots"]["branches"]["public"]["buildid"].as_str()?.parse().ok().filter(|id| *id > 0)
}

/// Updates Steam would find once started, for the titles it has not checked.
async fn silent_updates(claims: Vec<UpToDateClaim>) -> Vec<SteamAvailableUpdate> {
    use futures::{stream, StreamExt};
    let Ok(http) = reqwest::Client::builder().user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (Steam update check)"))
        .timeout(std::time::Duration::from_secs(15)).build() else { return Vec::new() };
    stream::iter(claims).map(|claim| {
        let http = http.clone();
        async move {
            let latest = public_build(&http, claim.appid).await?;
            CHECKED.lock().unwrap().insert(claim.appid, latest);
            (latest != claim.installed_build).then(|| SteamAvailableUpdate {
                app_id: claim.appid.to_string(), title: claim.title, scheduled_at: None, actionable: false,
                installed_build: Some(claim.installed_build),
            })
        }
    }).buffer_unordered(4).filter_map(std::future::ready).collect().await
}

/// A title the silent check found outdated, for an update request made while Steam's record still
/// says up to date: its record and installed build, as pending_update gives them for a flagged title.
pub(crate) fn silently_outdated(id: u32) -> Option<(PathBuf, u64)> {
    let path = manifest_locations(&steam_root()?, Some(id)).remove(&id)?;
    let claim = up_to_date_claim(id, &read_update_manifest(&path)?)?;
    let latest = CHECKED.lock().unwrap().get(&id).copied()?;
    (latest != claim.installed_build).then_some((path, claim.installed_build))
}

static CHECKED: std::sync::Mutex<BTreeMap<u32, u64>> = std::sync::Mutex::new(BTreeMap::new());

#[tauri::command]
pub(crate) async fn steam_available_updates(app: tauri::AppHandle, state: tauri::State<'_, crate::store::AppState>) -> Result<Vec<SteamAvailableUpdate>, String> {
    let installed: std::collections::BTreeSet<u32> = state.cache.lock().unwrap().library.iter()
        .filter(|game| game.source == "steam" && game.installed)
        .filter_map(|game| game.source_id.parse().ok()).collect();
    let installed_ids = installed.clone();
    let (mut available, claims) = tauri::async_runtime::spawn_blocking(move || {
        let Some(root) = steam_root() else { return Ok((Vec::new(), Vec::new())); };
        let available = available_updates_in(&root, None)?;
        let mut claims = Vec::new();
        if !installed.is_empty() {
            let mut duplicates = std::collections::BTreeSet::new();
            for (id, path) in catalog_paths(&root, None, &mut duplicates) {
                if !installed.contains(&id) { continue; }
                if let Some(manifest) = read_active_update(id, &path) {
                    crate::steam_install::follow_passive_update(&app, id, path, manifest);
                } else if let Some(claim) = read_update_manifest(&path).and_then(|text| up_to_date_claim(id, &text)) {
                    if !duplicates.contains(&id) || action_path(&root, id, InstalledAction::Update).as_ref() == Some(&path) {
                        claims.push(claim);
                    }
                }
            }
        }
        Ok::<_, String>((available, claims))
    }).await.map_err(|_| "Could not read the Steam library".to_owned())??;
    // Aurelia's check, with its Steam session, compares each installed depot with the one Steam
    // serves on the game's branch: more exact than the public build, and it needs no Steam.
    #[cfg(windows)]
    let checked = crate::aurelia_library::found_updates();
    #[cfg(not(windows))]
    let checked: Option<Vec<(u32, String)>> = None;
    // Steam checks only while it runs: with it closed, ask which builds are current without starting it.
    let steam_closed = !crate::steam_install::steam_running(&mut sysinfo::System::new());
    if steam_closed && !claims.is_empty() && checked.is_none() {
        available.extend(silent_updates(claims).await);
    }
    #[cfg(windows)]
    // With Steam closed the update stays actionable: A starts Steam in the background first.
    if !available.is_empty() && crate::steam_update_client::reachable() {
        for update in &mut available { update.actionable = update.installed_build.is_some(); }
    }
    // Aurelia downloads these itself, so each can be started at once.
    for (appid, title) in checked.unwrap_or_default() {
        if !installed_ids.contains(&appid) { continue; }
        match available.iter_mut().find(|update| update.app_id == appid.to_string()) {
            Some(update) => update.actionable = true,
            None => available.push(SteamAvailableUpdate {
                app_id: appid.to_string(), title, scheduled_at: None, actionable: true, installed_build: None,
            }),
        }
    }
    Ok(available)
}

/// Games Steam is installing, whoever asked it to.
pub fn downloading() -> Vec<u32> {
    app_manifest_locations().into_iter().filter_map(|(appid, path)| {
        read_manifest(&path).is_some_and(|manifest| manifest.transfer_phase().is_some()).then_some(appid)
    }).collect()
}

fn is_blocked(appid: u32, name: &str) -> bool {
    let n = name.to_lowercase();
    BLOCKED_IDS.contains(&appid)
        || n.contains("redistributable")
        || n.contains("steamworks")
        || n.contains("steam linux runtime")
        || n.contains("dedicated server")
        || n.starts_with("proton ")
}

/// Art served by Steam's public CDN. Works for most titles; newer ones may only have header art.
pub fn cdn_art(appid: u32) -> Art {
    let base = format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{appid}");
    Art {
        cover: vec![format!("{base}/library_600x900_2x.jpg"), format!("{base}/library_600x900.jpg")],
        hero: vec![format!("{base}/library_hero.jpg"), format!("{base}/header.jpg")],
        logo: vec![format!("{base}/logo.png")],
        icon: vec![format!("{base}/header.jpg")],
        ..Art::default()
    }
}

pub(crate) fn art_cache_root() -> Option<PathBuf> {
    Some(steam_root()?.join("appcache").join("librarycache"))
}

/// Images Steam already downloaded into its library cache: instant and available offline.
fn local_art(root: &Path, appid: u32) -> Art {
    let cache = root.join("appcache").join("librarycache");
    let mut found: Vec<PathBuf> = Vec::new();

    // Current layout: librarycache/<appid>/[<hash>/]<name>
    collect_files(&cache.join(appid.to_string()), 2, &mut found);
    // Legacy layout: librarycache/<appid>_<name>
    for name in ["library_600x900_2x.jpg", "library_600x900.jpg", "library_hero.jpg", "logo.png", "header.jpg"] {
        let p = cache.join(format!("{appid}_{name}"));
        if p.is_file() {
            found.push(p);
        }
    }

    let pick = |names: &[&str]| -> Vec<String> {
        names
            .iter()
            .flat_map(|want| {
                found.iter().filter(move |p| {
                    let f = p.file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
                    f == *want || f.ends_with(&format!("_{want}"))
                })
            })
            .map(|p| p.to_string_lossy().to_string())
            .collect()
    };

    Art {
        cover: pick(&["library_600x900_2x.jpg", "library_600x900.jpg", "library_capsule.jpg"]),
        hero: pick(&["library_hero.jpg"]),
        logo: pick(&["logo_2x.png", "logo.png"]),
        icon: pick(&["header.jpg"]),
        ..Art::default()
    }
}

fn collect_files(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 1 {
                collect_files(&path, depth - 1, out);
            }
        } else {
            out.push(path);
        }
    }
}

/// Unlike a library scan, a destructive request cannot use just the default
/// library when Steam is replacing its index.
#[cfg(windows)]
pub(crate) fn cancellation_libraries(root: &Path) -> Option<Vec<PathBuf>> {
    Some(checked_libraries(root, None)?.into_iter().map(|(path, _)| path).collect())
}

fn checked_libraries(root: &Path, appid: Option<u32>) -> Option<Vec<(PathBuf, Option<u64>)>> {
    let text = read_update_manifest(&root.join("steamapps").join("libraryfolders.vdf"))?;
    let parsed = vdf::parse_strict(text.trim_start_matches('\u{feff}'))?;
    let folders = parsed.get("libraryfolders")?.entries();
    if parsed.entries().len() != 1 || folders.is_empty() { return None; }
    let mut paths = Vec::new();
    for (index, entry) in folders {
        // Older files also contain named timestamps alongside numbered paths.
        if index.parse::<u32>().is_err() { continue; }
        let path = PathBuf::from(entry.str("path").or_else(|| entry.as_str())?);
        if !path.is_absolute() || entry.entries().iter().filter(|(k, _)| k.eq_ignore_ascii_case("path")).count() > 1 {
            return None;
        }
        let mut size = None;
        if let Some(id) = appid {
            if entry.entries().iter().filter(|(key, _)| key.eq_ignore_ascii_case("apps")).count() > 1 { return None; }
            if let Some(apps) = entry.get("apps") {
                if apps.as_str().is_some() { return None; }
                for (key, value) in apps.entries() {
                    if key.parse::<u32>().ok() == Some(id) {
                        if size.is_some() { return None; }
                        size = Some(value.as_str()?.parse().ok()?);
                    }
                }
            }
        }
        // SteamPath in the registry can differ in case from the default
        // volume in the index. Normalize that spelling, not distinct roots.
        let path = if appid.is_some() && path != root && path.as_os_str().eq_ignore_ascii_case(root.as_os_str()) {
            if path.canonicalize().ok()? != root.canonicalize().ok()? { return None; }
            root.to_path_buf()
        } else { path };
        paths.push((path, size));
    }
    if paths.is_empty() { return None; }
    if !paths.iter().any(|(p, _)| p == root) { paths.push((root.to_path_buf(), None)); }
    Some(paths)
}

#[cfg(all(windows, test))]
#[test]
fn cancellation_requires_a_readable_unambiguous_library_index() {
    let root = std::env::temp_dir().join(format!("aster-fresh-index-{}", std::process::id()));
    let apps = root.join("steamapps");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&apps).unwrap();
    let file = apps.join("libraryfolders.vdf");
    assert!(cancellation_libraries(&root).is_none());
    for bad in [
        r#""libraryfolders" { "0" { "path" "D:\\A" }"#,
        r#""libraryfolders" { "0" { "path" "D:\\A" "Path" "E:\\B" } }"#,
        r#""libraryfolders" { "0" { "path" "relative" } }"#,
        r#""libraryfolders" { "0" { "apps" {} } }"#,
        r#""libraryfolders" {}"#,
    ] {
        fs::write(&file, bad).unwrap();
        assert!(cancellation_libraries(&root).is_none());
    }
    fs::write(&file, r#""libraryfolders" { "1" "D:\\A" "2" { "path" "E:\\B" } }"#).unwrap();
    assert_eq!(cancellation_libraries(&root).unwrap(), [PathBuf::from(r"D:\A"), PathBuf::from(r"E:\B"), root.clone()]);
    fs::remove_file(file).unwrap();
    fs::remove_dir(apps).unwrap();
    fs::remove_dir(root).unwrap();
}

fn library_paths(
    root: &Path, mut vacant: Option<&mut std::collections::BTreeSet<u32>>,
) -> Vec<(PathBuf, std::collections::HashSet<u32>)> {
    let mut out = vec![(root.to_path_buf(), std::collections::HashSet::new())];
    let Ok(text) = fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) else { return out };
    let parsed = vdf::parse(&text);
    let Some(folders) = parsed.get("libraryfolders") else { return out };
    for (_, entry) in folders.entries() {
        // Newer files nest `{ "path" … }`; older ones map index → path directly.
        let path = entry.str("path").or_else(|| entry.as_str());
        if let Some(p) = path {
            let p = PathBuf::from(p);
            let key = p.to_string_lossy().to_lowercase();
            let mut owned = std::collections::HashSet::new();
            for (id, size) in entry.get("apps").into_iter().flat_map(|apps| apps.entries()) {
                let Ok(id) = id.parse::<u32>() else { continue };
                // Steam can leave a zero-byte entry on the old volume after uninstall.
                // Never infer absence from an offline drive, a denied read or a broken link.
                if let Some(ids) = vacant.as_deref_mut() {
                    if size.as_str() == Some("0") && missing_on_mounted_library(&p, id) {
                        ids.insert(id);
                        continue;
                    }
                }
                owned.insert(id);
            }
            if let Some((_, ids)) = out.iter_mut().find(|(o, _)| o.to_string_lossy().to_lowercase() == key) {
                ids.extend(owned);
            } else {
                out.push((p, owned));
            }
        }
    }
    out
}

/// Steam's own playtime (minutes) and last-played time per app for the active account.
/// Steam can write LastPlayed during library initialization even for untouched games.
pub(crate) fn played_date(minutes: u64, last: i64) -> Option<i64> {
    const STEAM_BEGAN: i64 = 1_063_000_000;
    (minutes > 0 && last > STEAM_BEGAN && last <= crate::model::now()).then_some(last)
}

fn user_playtime(root: &Path, linked: Option<u64>, active: Option<u32>) -> HashMap<u32, (u64, i64)> {
    let mut out = HashMap::new();
    let Some(config) = local_config_path(root, linked, active) else { return out };
    let Ok(text) = fs::read_to_string(config) else { return out };
    let parsed = vdf::parse(&text);
    let Some(apps) = parsed.path(&["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"]) else { return out };
    for (key, app) in apps.entries() {
        let Ok(appid) = key.parse::<u32>() else { continue };
        let minutes = app.str("Playtime").and_then(|s| s.parse().ok()).unwrap_or(0);
        let last = app.str("LastPlayed").and_then(|s| s.parse().ok()).unwrap_or(0);
        if minutes > 0 {
            out.insert(appid, (minutes, last));
        }
    }
    out
}

/// The account Steam last signed in with: SteamID64 and persona name.
pub fn current_user() -> Option<(u64, String)> {
    let root = steam_root()?;
    recent_user(&root)
}

fn recent_user(root: &Path) -> Option<(u64, String)> {
    let text = fs::read_to_string(root.join("config").join("loginusers.vdf")).ok()?;
    let parsed = vdf::parse(&text);
    let (id, user) = parsed.get("users")?.entries().iter().max_by_key(|(_, u)| {
        let most_recent = u.str("MostRecent") == Some("1");
        let ts: u64 = u.str("Timestamp").and_then(|s| s.parse().ok()).unwrap_or(0);
        (most_recent, ts)
    })?;
    Some((id.parse().ok()?, user.str("PersonaName").unwrap_or_default().to_string()))
}

fn local_config_path(root: &Path, linked: Option<u64>, active: Option<u32>) -> Option<PathBuf> {
    let userdata = root.join("userdata");
    let number = |id: u64| u32::try_from(id.checked_sub(STEAMID64_BASE)?).ok().filter(|n| *n != 0);
    // The local time is merged into the linked player's web catalog. A newer
    // file on a shared PC is not evidence that the file belongs to that player.
    let account = if let Some(linked) = linked {
        number(linked)?
    } else if let Some(active) = active.filter(|id| *id != 0) {
        active
    } else if root.join("config").join("loginusers.vdf").try_exists().ok()? {
        number(recent_user(root)?.0)?
    } else {
        // A single offline profile remains useful without loginusers.vdf.
        // Count directories even when the second profile has no history yet.
        let mut only = None;
        for entry in fs::read_dir(&userdata).ok()? {
            let entry = entry.ok()?;
            let Some(number) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
            if number == 0 || !entry.file_type().ok()?.is_dir() { continue; }
            if only.replace(number).is_some() { return None; }
        }
        only?
    };
    let path = userdata.join(account.to_string()).join("config").join("localconfig.vdf");
    path.is_file().then_some(path)
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    #[test]
    fn steam_playtime_follows_the_selected_profile_even_when_a_different_player_is_active() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
        }
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("aster-usage-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let _fixture = Fixture(root.clone());
        let write = |id: u32, minutes: u64| {
            let config = root.join("userdata").join(id.to_string()).join("config");
            fs::create_dir_all(&config).unwrap();
            fs::write(config.join("localconfig.vdf"), format!(r#""UserLocalConfigStore" {{ "Software" {{ "Valve" {{ "Steam" {{ "apps" {{ "42" {{ "Playtime" "{minutes}" "LastPlayed" "1600000000" }} }} }} }} }} }}"#)).unwrap();
        };
        let played = |linked, active| user_playtime(&root, linked, active).get(&42).copied();
        let expected = Some((99, 1_600_000_000));
        write(7, 99);
        assert_eq!(played(None, None), expected);
        assert_eq!(played(None, Some(0)), expected);
        assert_eq!(played(Some(STEAMID64_BASE+8), Some(7)), None);
        assert_eq!(played(None, Some(8)), None);
        fs::create_dir(root.join("userdata/8")).unwrap();
        assert_eq!(played(None, None), None);
        write(8, 10);
        assert_eq!(played(None, None), None);
        let config = root.join("config");
        fs::create_dir(&config).unwrap();
        fs::write(config.join("loginusers.vdf"), format!(r#""users" {{ "{}" {{ "MostRecent" "1" }} }}"#, STEAMID64_BASE+7)).unwrap();
        assert_eq!(played(None, None), expected);
        assert_eq!(played(Some(STEAMID64_BASE+7), Some(8)), expected);
        assert_eq!(played(Some(STEAMID64_BASE+8), Some(7)), Some((10, 1_600_000_000)));
        assert_eq!(played(None, Some(8)), Some((10, 1_600_000_000)));
        fs::remove_file(root.join("userdata/7/config/localconfig.vdf")).unwrap();
        assert_eq!(played(None, None), None);
        assert_eq!(played(Some(STEAMID64_BASE+7), Some(8)), None);
    }
}

#[cfg(windows)]
pub(crate) fn steam_root() -> Option<PathBuf> {
    use super::reg;
    reg::hkcu_str(r"Software\Valve\Steam", "SteamPath")
        .map(|p| PathBuf::from(p.replace('/', "\\")))
        .filter(|p| p.is_dir())
        .or_else(|| reg::hklm_str(r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath").map(PathBuf::from).filter(|p| p.is_dir()))
        .or_else(|| Some(PathBuf::from(r"C:\Program Files (x86)\Steam")).filter(|p| p.is_dir()))
}

#[cfg(not(windows))]
pub(crate) fn steam_root() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    [home.join("Library/Application Support/Steam"), home.join(".steam/steam"), home.join(".local/share/Steam")]
        .into_iter()
        .find(|p| p.join("steamapps").is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(flags: u32) -> Manifest {
        let text = format!("\"AppState\"\n{{\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"BytesToDownload\"\t\t\"608111824\"\n\t\"BytesToStage\"\t\t\"803964902\"\n\t\"BytesStaged\"\t\t\"13699237\"\n}}\n");
        parse_manifest(&text).unwrap()
    }

    #[test]
    fn a_corrupt_appmanifest_is_reported_and_the_others_stay() {
        let root = std::env::temp_dir().join(format!("aster-steam-corrupt-{}", std::process::id()));
        let apps = root.join("steamapps");
        fs::create_dir_all(&apps).unwrap();
        let good = "\"AppState\"\n{\n\t\"appid\"\t\t\"440\"\n\t\"name\"\t\t\"Good Game\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"Good\"\n}\n";
        let mut out = Scan::default();
        let usage = HashMap::new();
        let game = manifest_game(&root, &apps, 440, &apps.join("appmanifest_440.acf"), good, &usage, &mut out);
        assert_eq!(game.map(|g| g.name), Some("Good Game".into()));
        assert!(out.partial.is_empty());
        let broken = manifest_game(&root, &apps, 441, &apps.join("appmanifest_441.acf"), "\u{0}\u{0}garbage", &usage, &mut out);
        assert!(broken.is_none());
        assert_eq!(out.partial, ["steam"]);
        assert!(out.unreadable.is_empty());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn complete_bytes_are_not_an_installation() {
        let m = |flags| Manifest { flags, build_id: Some(9), to_download: 100, downloaded: Some(100), to_stage: 100, staged: 100 };
        for flags in [2, 6, 1026, 1028, 1030, 1542, 1026 | 2_097_152, 1026 | 4_194_304, 4 | 4_194_304, 4 | 131_072] {
            let record = m(flags);
            assert!(!(record.installed() && record.transfer_phase().is_none()), "{flags} counted as settled");
        }
        let settled = m(4);
        assert!(settled.installed() && settled.transfer_phase().is_none());
    }

    #[test]
    fn reads_a_download_from_the_manifest() {
        let m = manifest(1026);
        assert_eq!((m.to_download, m.to_stage, m.staged), (608111824, 803964902, 13699237));
        assert!(m.started() && m.downloading() && !m.installed());
    }

    #[test]
    fn tells_the_states_apart() {
        assert!(manifest(2).downloading() && !manifest(2).started());
        assert!(manifest(4).installed() && !manifest(4).downloading());
        // Being uninstalled, and an update of a game that can already play.
        assert!(!manifest(38).installed() && !manifest(38).downloading());
        assert!(!manifest(1030).downloading());
    }

    #[test]
    fn reads_per_title_download_bytes_when_steam_reports_them() {
        let m = parse_manifest(r#""AppState" { "StateFlags" "1026" "BytesDownloaded" "25" "BytesToDownload" "100" }"#).unwrap();
        assert_eq!(m.downloaded, Some(25));
        assert_eq!(m.transfer_phase(), Some("downloading"));
        assert_eq!(manifest(2).downloaded, None);
    }

    #[test]
    fn separates_required_updates_and_actual_transfer_phases() {
        assert_eq!(manifest(4).transfer_phase(), None);
        assert_eq!(manifest(6).transfer_phase(), None);
        assert_eq!(manifest(2).transfer_phase(), Some("pending"));
        assert_eq!(manifest(38).transfer_phase(), None);
        assert_eq!(manifest(6 | 1024).transfer_phase(), Some("pending"));
        assert_eq!(manifest(6 | 512).transfer_phase(), Some("paused"));
        assert_eq!(manifest(6 | 1_048_576 | 2_097_152).transfer_phase(), Some("downloading"));
        assert_eq!(manifest(6 | 2_097_152).transfer_phase(), Some("installing"));
        assert_eq!(manifest(6 | 2048 | 2_097_152).transfer_phase(), None);
    }

    fn app_manifest(id: u32, flags: u32, title: &str) -> String {
        format!(r#""AppState" {{ "appid" "{id}" "name" "{title}" "StateFlags" "{flags}" }}"#)
    }

    #[test]
    fn steam_update_detection_requires_installed_pending_state() {
        let update = available_update(42, &app_manifest(42, 6, "A game")).unwrap();
        assert_eq!((update.app_id.as_str(), update.title.as_str()), ("42", "A game"));
        assert_eq!(serde_json::to_value(&update).unwrap(), serde_json::json!({"appId": "42", "title": "A game"}));
        let checked = |text: &str| up_to_date_claim(42, text).map(|claim| claim.installed_build);
        assert_eq!(checked(r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "4" "buildid" "19" }"#), Some(19));
        // Steam already knows (6), a beta branch, or no build: left to Steam.
        assert_eq!(checked(r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "6" "buildid" "19" }"#), None);
        assert_eq!(checked(r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "4" "buildid" "19" "UserConfig" { "BetaKey" "beta" } }"#), None);
        assert_eq!(checked(r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "4" "buildid" "19" "UserConfig" { "BetaKey" "" } }"#), Some(19));
        assert_eq!(checked(r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "4" }"#), None);
        // api.steamcmd.net's answer for Sonic Racing: CrossWorlds on 9 Dec (trimmed).
        let body = serde_json::json!({ "status": "success", "data": { "2486820": { "depots": { "branches": { "public": { "buildid": "26725454" } } } } } });
        assert_eq!(public_build_in(&body, 2486820), Some(26725454));
        assert_eq!(public_build_in(&body, 42), None);
        assert_eq!(public_build_in(&serde_json::json!({ "status": "failed" }), 2486820), None);
        let scheduled = r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "6" "ScheduledAutoUpdate" "1800000000" }"#;
        assert_eq!(available_update(42, scheduled).unwrap().scheduled_at, Some(1_800_000_000));
        assert_eq!(available_update(42, &scheduled.replace("1800000000", "0")), Some(update));

        let stale_counters = r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "4" "BytesToDownload" "50000" "BytesDownloaded" "10000" "TargetBuildID" "23" "buildid" "19" }"#;
        assert_eq!(available_update(42, stale_counters), None);
        for flags in [2, 6 | 256, 6 | 512, 6 | 1024, 6 | 1_048_576, 6 | 2_097_152, 6 | 2048, 6 | 32, 6 | 128] {
            assert_eq!(available_update(42, &app_manifest(42, flags, "A game")), None, "flags={flags}");
        }
        assert_eq!(available_update(41, scheduled), None);
        assert_eq!(available_update(42, scheduled.trim_end_matches('}')), None);
        assert_eq!(available_update(42, &app_manifest(42, 6, " ")), None);
    }

    #[test]
    fn installed_files_resolve_empty_copies_but_do_not_authorize_removal() {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!("aster-duplicate-{}-{nonce}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let root = base.join("steam");
        let old = base.join("F");
        let new = base.join("G");
        for library in [&root, &old, &new] {
            fs::create_dir_all(library.join("steamapps")).unwrap();
        }
        let index = |origin: &str, active: &str, reverse: bool| {
            let from = old.to_string_lossy().replace('\\', "\\\\");
            let to = new.to_string_lossy().replace('\\', "\\\\");
            let a = format!(r#""0" {{ "path" "{from}" "apps" {{ {origin} }} }}"#);
            let b = format!(r#""1" {{ "path" "{to}" "apps" {{ {active} }} }}"#);
            let entries = if reverse { format!("{b} {a}") } else { format!("{a} {b}") };
            fs::write(root.join("steamapps/libraryfolders.vdf"), format!(r#""libraryfolders" {{ {entries} }}"#)).unwrap();
        };
        let empty = r#""42" "0""#;
        let listed = r#""42" "100""#;
        let file = "steamapps/appmanifest_42.acf";
        let a = old.join(file);
        let b = new.join(file);
        let dir = "steamapps/common/Test";
        fs::create_dir_all(new.join(dir)).unwrap();
        fs::write(new.join(dir).join("content"), "fixture").unwrap();
        let installed = r#""AppState" { "appid" "42" "name" "Test" "StateFlags" "6" "buildid" "101" "SizeOnDisk" "100" "installdir" "Test" }"#;
        let stale = installed.replace("\"100\"", "\"0\"").replace("\"101\"", "\"99\"");
        fs::write(&b, installed).unwrap();
        let update = || action_path(&root, 42, InstalledAction::Update);
        let remove = || action_path(&root, 42, InstalledAction::Remove);
        let check = |actionable: bool| {
            for id in [Some(42), None] {
                assert_eq!(manifest_locations(&root, id)[&42], b);
                let found = available_updates_in(&root, id).unwrap();
                assert_eq!(found.iter().filter_map(|row| row.installed_build).collect::<Vec<_>>(),
                    if actionable { vec![101] } else { vec![] });
            }
        };
        for reverse in [true, false] {
            index(empty, "", reverse);
            check(true);
            assert_eq!(remove().as_ref(), Some(&b));
            fs::write(&a, &stale).unwrap();
            check(false);
            assert_eq!(update(), None);
            assert_eq!(remove(), None);
            fs::write(&b, installed.replace("\"6\"", "\"4\"")).unwrap();
            assert!(available_updates_in(&root, None).unwrap().is_empty());
            fs::write(&b, installed).unwrap();
            index(empty, listed, reverse);
            for flags in ["4", "6"] {
                fs::write(&a, stale.replace("\"6\"", &format!("\"{flags}\""))).unwrap();
                check(true);
                assert_eq!(update().as_ref(), Some(&b));
                assert_eq!(remove(), None);
            }
            fs::write(&b, installed.replace("\"6\"", "\"4\"")).unwrap();
            assert!(available_updates_in(&root, None).unwrap().is_empty());
            fs::write(&b, installed).unwrap();
            fs::remove_file(&a).unwrap();
        }
        index(listed, listed, false);
        assert!(update().is_none() && remove().is_none());
        index(empty, listed, false);
        for bad in [
            stale.replace("\"42\"", "\"7\""), stale.replace("\"6\"", "\"1026\""),
            stale.replace("\"42\"", "\"42\" \"AppID\" \"42\""), stale.replace('}', ""),
            stale.replace("\"6\"", "\"2052\""), stale.replace("\"0\"", "\"123\""),
        ] {
            fs::write(&a, bad).unwrap();
            check(false);
            assert!(update().is_none() && remove().is_none());
        }
        fs::write(&a, &stale).unwrap();
        let staging = old.join("steamapps/downloading/42");
        fs::create_dir_all(&staging).unwrap();
        assert!(update().is_none() && remove().is_none());
        fs::remove_dir(&staging).unwrap();
        fs::create_dir_all(old.join(dir)).unwrap();
        fs::write(old.join(dir).join("other"), "content").unwrap();
        assert!(update().is_none() && remove().is_none());
        fs::write(&a, installed).unwrap();
        for reverse in [false, true] {
            index(listed, listed, reverse);
            assert!(manifest_locations(&root, None).contains_key(&42));
            assert!(update().is_none() && remove().is_none());
            assert!(available_updates_in(&root, None).unwrap().iter().all(|row| row.installed_build.is_none()));
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn resumed_update_requires_a_new_revision_of_an_installed_component_or_game() {
        let apps = std::env::temp_dir().join(format!("aster-restore-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&apps).unwrap();
        let file = apps.join("appmanifest_42.acf");
        let game = apps.join("common").join("Demo");
        fs::create_dir_all(&game).unwrap();
        let sample = |flags, build, target, depot, revision, extra| {
            let text = format!(r#""AppState" {{ "appid" "42" "StateFlags" "{flags}" "buildid" "{build}"
                "TargetBuildID" "{target}" "installdir" "Demo" "InstalledDepots"
                {{ "{depot}" {{ "manifest" "{revision}" }} }} {extra} }}"#);
            fs::write(&file, &text).unwrap();
            transfer_revision(42, &file, &parse_manifest(&text).unwrap())
        };
        assert!(sample(1030, 7, 8, 41, 101, "").is_none());
        fs::write(game.join("data"), b"fixture").unwrap();
        let pending = sample(1030, 7, 8, 41, 101, "").unwrap();
        assert!(pending.new_build_pending());
        let earlier = Manifest { downloaded: Some(20), ..read_title_manifest(42, &file).unwrap() };
        assert_eq!(transfer_revision(42, &file, &earlier).unwrap(), pending);
        let before = sample(1030, 7, 7, 41, 101, "").unwrap();
        assert!(!before.new_build_pending());
        assert!(sample(4, 8, 8, 41, 101, "").unwrap().changed_from(&pending));
        assert!(sample(4, 7, 7, 41, 102, "").unwrap().changed_from(&before));
        assert!(!sample(4, 7, 7, 41, 101, "").unwrap().changed_from(&pending));
        assert!(!sample(4, 7, 7, 42, 102, "").unwrap().changed_from(&before));
        assert!(sample(4, 8, 8, 41, 102, r#""UpdateResult" "5""#).is_none());
        assert!(sample(4, 8, 8, 41, 102, r#""buildid" "8""#).is_none());
        assert!(sample(4 | 128, 8, 8, 41, 102, "").is_none());
        let observed = read_title_manifest(42, &file).unwrap();
        let _ = sample(4, 8, 8, 41, 102, "");
        assert!(transfer_revision(42, &file, &observed).is_none());
        assert!(transfer_revision(43, &file, &read_title_manifest(42, &file).unwrap()).is_none());
        fs::remove_file(file).unwrap();
        fs::remove_file(game.join("data")).unwrap();
        fs::remove_dir(&game).unwrap();
        fs::remove_dir(apps.join("common")).unwrap();
        fs::remove_dir(apps).unwrap();
    }

    #[test]
    fn completion_requires_a_matching_installed_folder() {
        let path = std::env::temp_dir().join(format!("aster-steam-finish-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&path).unwrap();
        let file = path.join("appmanifest_42.acf");
        let write = |flags| fs::write(&file, format!(r#""AppState" {{ "appid" "42" "StateFlags" "{flags}" "buildid" "3" "installdir" "Demo" }}"#)).unwrap();
        write(4);
        assert_eq!(installed_build_at(42, &file), None);
        let folder = path.join("common").join("Demo");
        fs::create_dir_all(&folder).unwrap();
        assert_eq!(installed_build_at(42, &file), None);
        fs::write(folder.join("content"), "game").unwrap();
        assert_eq!(installed_build_at(42, &file), Some(3));
        assert_eq!(installed_build_at(43, &file), None);
        for flags in [2, 6, 2052, 4_194_308] {
            write(flags);
            assert_eq!(installed_build_at(42, &file), None);
        }
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn only_a_confirmed_live_library_can_redirect_a_restored_download() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
        }
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!("aster-restored-{}-{nonce}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let fixture = Fixture(base);
        let root = fixture.0.join("steam");
        let other = fixture.0.join("B");
        let first = root.join("steamapps");
        let second = other.join("steamapps");
        fs::create_dir_all(&first).unwrap();
        let folder = second.join("downloading/4242");
        fs::create_dir_all(&folder).unwrap();
        let file = "appmanifest_4242.acf";
        let a = first.join(file);
        let b = second.join(file);
        let partial = r#""AppState" { "appid" "4242" "name" "Game" "StateFlags" "1026" "BytesToDownload" "100" "BytesDownloaded" "50" "installdir" "Game" }"#;
        fs::write(&a, partial).unwrap();
        fs::write(&b, partial).unwrap();
        let index = |apps: &str| {
            let escape = |dir: &Path| dir.to_string_lossy().replace('\\', "\\\\");
            fs::write(first.join("libraryfolders.vdf"), format!(
                r#""libraryfolders" {{ "0" {{ "path" "{}" "apps" {{ {apps} }} }} "1" {{ "path" "{}" "apps" {{ }} }} }}"#,
                escape(&root), escape(&other))).unwrap();
        };
        let restore = || restored_download(&root, 4242, &a, || Some(other.clone()));
        for listed in ["", r#""4242" "123""#] {
            index(listed);
            assert_eq!(manifest_locations(&root, None)[&4242], a);
            assert_eq!(manifest_locations(&root, Some(4242))[&4242], a);
            assert_eq!(restore().as_ref(), Some(&b));
            assert!(restored_download(&root, 4242, &a, || None).is_none());
            assert!(restored_download(&root, 4242, &a, || Some(root.clone())).is_none());
        }
        for file in [&a, &b] {
            for invalid in [
                partial.replace("1026", "4"), partial.replace("1026", "1030"),
                partial.replace("1026", "2"), partial.replace("1026", "2048"),
                partial.replace("4242", "7"), partial.replace("4242", "4242\" \"appid\" \"7"),
                partial.replace("1026", "1026\" \"stateflags\" \"4"), partial.replace('}', ""),
            ] {
                fs::write(file, invalid).unwrap();
                assert!(restored_download(&root, 4242, &a, || panic!("invalid candidate")).is_none());
                assert_eq!(manifest_locations(&root, None)[&4242], a);
            }
            fs::write(file, partial).unwrap();
        }
        assert!(restored_download(&root, 4242, &a, || {
            fs::write(&a, partial.replace("1026", "4")).unwrap();
            Some(other.clone())
        }).is_none());
        fs::write(&a, partial).unwrap();
        fs::remove_dir(&folder).unwrap();
        assert!(restore().is_none());
        fs::write(&folder, b"not a directory").unwrap();
        assert!(restore().is_none());
        fs::remove_file(b).unwrap();
        assert!(restored_download(&root, 4242, &a, || panic!("no duplicate")).is_none());
    }

    #[test]
    fn zero_size_index_after_uninstall_recovers_only_a_single_live_update() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
        }
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!("aster-metro-{}-{nonce}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let fixture = Fixture(base);
        let root = fixture.0.join("steam");
        let old = fixture.0.join("F");
        let active = fixture.0.join("G");
        let old_apps = old.join("steamapps");
        let apps = active.join("steamapps");
        let file = "appmanifest_286690.acf";
        let game = apps.join("common/Metro 2033 Redux");
        let pending = r#""AppState" { "appid" "286690" "name" "Metro 2033 Redux" "StateFlags" "6" "buildid" "26162904" "installdir" "Metro 2033 Redux" }"#;
        fs::create_dir_all(root.join("steamapps")).unwrap();
        fs::create_dir_all(&game).unwrap();
        let index = |size: &str, reversed: bool| {
            let from = old.to_string_lossy().replace('\\', "\\\\");
            let to = active.to_string_lossy().replace('\\', "\\\\");
            let a = format!(r#""0" {{ "path" "{from}" "apps" {{ "286690" "{size}" }} }}"#);
            let b = format!(r#""1" {{ "path" "{to}" "apps" {{ }} }}"#);
            let entries = if reversed { format!("{b} {a}") } else { format!("{a} {b}") };
            fs::write(root.join("steamapps/libraryfolders.vdf"), format!(r#""libraryfolders" {{ {entries} }}"#)).unwrap();
        };
        let check = |expected: bool| {
            for id in [None, Some(286690)] {
                let updates = available_updates_in(&root, id).unwrap();
                assert_eq!(updates.len(), usize::from(expected));
                if expected {
                    assert_eq!(updates[0].app_id, "286690");
                    assert_eq!(updates[0].installed_build, Some(26162904));
                    assert_eq!(manifest_locations(&root, id)[&286690], apps.join(file));
                }
            }
        };
        index("0", false);
        fs::create_dir_all(&old_apps).unwrap();
        check(false); // The actual post-uninstall state: neither disk contains the game.
        fs::write(apps.join(file), pending).unwrap();
        check(false); // No content.
        fs::write(game.join("content"), "fixture").unwrap();
        check(true);
        index("0", true);
        check(true);
        fs::remove_dir(&old_apps).unwrap();
        check(false); // An inaccessible library is not evidence that the game was removed.
        fs::create_dir(&old_apps).unwrap();
        for size in ["14900", "?", ""] {
            index(size, false);
            check(false);
        }
        index("0", false);
        for conflicting in ["broken", &app_manifest(286690, 4, "Metro 2033 Redux")] {
            fs::write(old_apps.join(file), conflicting).unwrap();
            check(false);
        }
        fs::write(old_apps.join(file), pending).unwrap();
        fs::write(apps.join(file), app_manifest(286690, 4, "Metro 2033 Redux")).unwrap();
        assert_eq!(manifest_locations(&root, None)[&286690], old_apps.join(file));
        assert_eq!(available_updates_in(&root, None).unwrap().len(), 1);
        fs::write(apps.join(file), pending).unwrap();
        fs::remove_file(old_apps.join(file)).unwrap();
        fs::write(root.join("steamapps").join(file), pending).unwrap();
        check(false); // Two unlisted manifests.
        fs::remove_file(root.join("steamapps").join(file)).unwrap();
        for bad in [pending.replace("26162904", "0"), pending.replace("286690", "1532690"),
            pending.replace("\"6\"", "\"4\""), pending.replace("\"6\"", "\"1026\"")] {
            fs::write(apps.join(file), bad).unwrap();
            check(false);
        }
    }

    #[test]
    fn steam_update_detection_uses_authoritative_manifests_once() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
        }
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let fixture = Fixture(std::env::temp_dir().join(format!("aster-steam-updates-{}-{nonce}", std::process::id())));
        fs::create_dir(&fixture.0).unwrap();
        let root = fixture.0.join("steam");
        let external = fixture.0.join("other");

        assert!(available_updates_in(&root, None).is_err());
        fs::create_dir_all(root.join("steamapps")).unwrap();
        fs::create_dir_all(external.join("steamapps")).unwrap();
        let root_vdf = root.to_string_lossy().replace('\\', "\\\\");
        let external_vdf = external.to_string_lossy().replace('\\', "\\\\");
        fs::write(root.join("steamapps/libraryfolders.vdf"), format!(r#""libraryfolders" {{
            "0" {{ "path" "{root_vdf}" "apps" {{ "20" "100" "21" "100" }} }}
            "1" {{ "path" "{external_vdf}" "apps" {{ "12" "100" "14" "100" "16" "100" "17" "100" "20" "100" "21" "100" }} }}
        }}"#)).unwrap();
        let write = |folder: &Path, id, flags| fs::write(folder.join(format!("steamapps/appmanifest_{id}.acf")), app_manifest(id, flags, "A game")).unwrap();
        for (id, original, second) in [(11, 6, 6), (12, 6, 4), (13, 6, 4), (14, 4, 6), (16, 6, 6)] {
            write(&root, id, original);
            if id != 16 { write(&external, id, second); }
        }
        write(&root, 17, 6);
        fs::create_dir(root.join("steamapps/appmanifest_15.acf")).unwrap();
        fs::create_dir(external.join("steamapps/appmanifest_16.acf")).unwrap();
        for (folder, id, scheduled) in [
            (&root, 20, 1_800_000_000), (&external, 20, 1_800_000_001),
            (&root, 21, 1_800_000_000), (&external, 21, 1_800_000_000),
        ] {
            let manifest = format!(r#""AppState" {{ "appid" "{id}" "name" "A game" "StateFlags" "6" "ScheduledAutoUpdate" "{scheduled}" }}"#);
            fs::write(folder.join(format!("steamapps/appmanifest_{id}.acf")), manifest).unwrap();
        }
        let found = available_updates_in(&root, None).unwrap();
        let results = found.iter().map(|row| (row.app_id.as_str(), row.scheduled_at)).collect::<Vec<_>>();
        assert_eq!(results, [("11", None), ("14", None), ("20", None), ("21", Some(1_800_000_000))]);
    }
}
