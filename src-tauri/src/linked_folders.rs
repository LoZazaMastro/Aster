use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Component, Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use tauri::{AppHandle, Emitter, Manager};

use crate::{
    folder_import::{below_managed_install, linked_support_executable, path_in_folder, path_key, scan_linked, scan_linked_preview, ScanIssue},
    library,
    model::now,
    store::{AppState, Cache, CustomGame, UserData},
};

const GAME_PREFIX: &str = "linked-game-";
const POLL: Duration = Duration::from_secs(12);
static SCAN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ExclusionKind {
    File,
    Directory,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exclusion {
    path: String,
    kind: ExclusionKind,
}

impl Exclusion {
    pub fn matches(&self, candidate: &str) -> bool {
        let candidate = path_key(candidate);
        let exception = path_key(&self.path);
        match self.kind {
            ExclusionKind::File => candidate == exception,
            ExclusionKind::Directory => Path::new(&candidate).starts_with(Path::new(&exception)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Status {
    Ready,
    Offline,
    Partial,
}

/// A linked game started from another executable than the one it was found by. Its id comes from
/// the first executable's path, so the choice is kept here and every sync honours it: the game keeps
/// its id, playtime and metadata, and neither executable turns up as a game of its own.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutableChoice {
    game: String,
    path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderLink {
    id: String,
    path: String,
    enabled: bool,
    members: Vec<String>,
    status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scan_issue: Option<ScanIssue>,
    last_sync: Option<i64>,
    exclusions: Vec<Exclusion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    executables: Vec<ExecutableChoice>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    id: String,
    path: String,
    game_count: usize,
    game_ids: Vec<String>,
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    scan_issue: Option<ScanIssue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_sync: Option<i64>,
    exclusions: Vec<Exclusion>,
}

/// One executable the import review offers, with the library id it gets once its folder is linked.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewGame {
    game_id: String,
    path: String,
    name: String,
    group: String,
    recommended: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderPreview {
    path: String,
    games: Vec<PreviewGame>,
    truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    scan_issue: Option<ScanIssue>,
}

/// Paths in one apply call, so a hostile caller can't make the store grow without bound.
const APPLY_LIMIT: usize = 20_000;

pub fn managed_game(id: &str) -> bool {
    id.starts_with(GAME_PREFIX)
}

fn active_ids(folders: &[FolderLink]) -> HashSet<&str> {
    folders.iter().filter(|folder| folder.enabled)
        .flat_map(|folder| folder.members.iter().map(String::as_str))
        .collect()
}

pub fn visible_custom(user: &UserData) -> impl Iterator<Item = &CustomGame> {
    let active = active_ids(&user.linked_game_folders);
    user.custom.iter().filter(move |game| !managed_game(&game.id) || active.contains(game.id.as_str()))
}

fn installed_store_games(cache: &Cache) -> impl Iterator<Item = &crate::model::Game> {
    cache.library.iter().filter(|game| game.installed && !game.is_app() && game.source != "custom")
}

fn managed_install_folders(cache: &Cache) -> HashSet<String> {
    installed_store_games(cache).filter_map(|game| game.install_dir.as_deref()).map(path_key).collect()
}

fn views(user: &UserData, cache: &Cache) -> Vec<FolderView> {
    user.linked_game_folders.iter().filter(|folder| folder.enabled).map(|folder| {
        let mut game_ids: Vec<_> = folder.members.iter().map(|id| format!("custom:{id}")).collect();
        game_ids.extend(installed_store_games(cache).filter(|game| {
            let directories = game.install_dir.iter().map(String::as_str);
            let executable = match &game.launch {
                crate::model::Launch::Exe { path, .. } => Some(path.as_str()),
                _ => None,
            };
            directories.chain(executable).any(|path| path_in_folder(path, &folder.path)
                && !folder.exclusions.iter().any(|exception| exception.matches(path)))
        }).map(|game| game.id.clone()));
        game_ids.sort_unstable();
        game_ids.dedup();
        FolderView { id: folder.id.clone(), path: folder.path.clone(), game_count: game_ids.len(), game_ids,
            status: folder.status, scan_issue: folder.scan_issue, last_sync: folder.last_sync, exclusions: folder.exclusions.clone() }
    }).collect()
}

fn stable_id(prefix: &str, path: &str) -> String {
    format!("{prefix}{:x}", Sha1::digest(path_key(path).as_bytes()))
}

fn exclusion_path(root: &str, path: &str, kind: ExclusionKind, verify: bool) -> Result<String, String> {
    let path = Path::new(path.trim());
    if !path.is_absolute() || path.components().any(|part| matches!(part, Component::ParentDir)) {
        return Err("Select a file or folder inside the linked folder".into());
    }
    let path = path.components().collect::<PathBuf>().to_string_lossy().into_owned();
    let actual = if verify {
        if let Ok(metadata) = fs::metadata(&path) {
            if (kind == ExclusionKind::File && !metadata.is_file())
                || (kind == ExclusionKind::Directory && !metadata.is_dir()) {
                return Err("The exception type does not match the selected item".into());
            }
        }
        library::real_path(&path)
    } else {
        path
    };
    let root = path_key(root);
    let key = path_key(&actual);
    if key == root || !Path::new(&key).starts_with(Path::new(&root)) {
        return Err("Select a file or folder inside the linked folder".into());
    }
    Ok(actual)
}

struct ScanResult {
    folder: FolderLink,
    additions: Vec<CustomGame>,
}

fn reconcile(mut folder: FolderLink, known: &HashSet<String>, games: &HashMap<String, String>,
    managed: &HashSet<String>, explicit: bool) -> ScanResult {
    let before = folder.clone();
    let current: HashSet<_> = folder.members.iter().filter_map(|id| games.get(id)).map(|path| path_key(path)).collect();
    let mut additions = Vec::new();
    // Chosen executables that are still there; a missing one gives the game back its own.
    let excluded = |path: &str| folder.exclusions.iter().any(|exception| exception.matches(path));
    let chosen: Vec<ExecutableChoice> = folder.executables.iter()
        .filter(|choice| games.contains_key(&choice.game) && Path::new(&choice.path).is_file() && !excluded(&choice.path))
        .cloned().collect();
    match scan_linked(&folder.path, known, &folder.exclusions, &current, managed) {
        Ok(scan) => {
            folder.status = if scan.truncated { Status::Partial } else { Status::Ready };
            folder.scan_issue = scan.scan_issue;
            if scan.truncated {
                folder.members.retain(|id| games.get(id).is_some_and(|path| {
                    !fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                }));
            } else {
                folder.members.clear();
            }
            for candidate in scan.candidates {
                let id = stable_id(GAME_PREFIX, &candidate.path);
                if chosen.iter().any(|choice| choice.game == id || path_key(&choice.path) == path_key(&candidate.path)) { continue; }
                folder.members.push(id.clone());
                if !games.contains_key(&id) {
                    additions.push(CustomGame {
                        id, name: candidate.name, path: candidate.path, args: Vec::new(), target: None, rom_path: None, emulator_profile: None,
                    });
                }
            }
        }
        Err(_) => {
            folder.status = Status::Offline;
            folder.scan_issue = None;
        }
    }
    if folder.status != Status::Offline {
        folder.members.extend(chosen.iter().map(|choice| choice.game.clone()));
    }
    let excluded = |path: &str| folder.exclusions.iter().any(|exception| exception.matches(path));
    // An executable the player chose stays, even one a scan would skip (a protected-game launcher).
    let picked = |id: &String| chosen.iter().any(|choice| &choice.game == id);
    folder.members.retain(|id| games.get(id).is_none_or(|path| !excluded(path) && !known.contains(&path_key(path))
        && !below_managed_install(Path::new(path), managed) && (picked(id) || !linked_support_executable(Path::new(path)))));
    folder.members.sort_unstable();
    folder.members.dedup();
    if explicit || folder != before {
        folder.last_sync = Some(now());
    }
    ScanResult { folder, additions }
}

pub fn refresh_cache(user: &UserData, cache: &mut Cache) -> Vec<PathBuf> {
    let active = active_ids(&user.linked_game_folders);
    let mut cached = HashSet::new();
    cache.library.retain(|game| {
        if game.source != "custom" || !managed_game(&game.source_id) { return true; }
        let visible = active.contains(game.source_id.as_str());
        if visible { cached.insert(game.source_id.clone()); }
        visible
    });
    let added: Vec<_> = user.custom.iter().filter(|game| {
        active.contains(game.id.as_str()) && !cached.contains(&game.id)
    }).map(library::custom_game).collect();
    let dirs = added.iter().filter_map(|game| game.install_dir.as_ref().map(PathBuf::from))
        .filter(|dir| dir.parent().is_some()).collect();
    cache.library.extend(added);
    cache.library.sort_by_key(|game| library::sort_key(&game.name));
    dirs
}

enum Change {
    Link(String),
    /// Links (or keeps) a folder with the review's choices: `include` executables lose any file
    /// exception, `exclude` ones get one, so a sync keeps exactly the chosen executable per game.
    Apply { path: String, include: Vec<String>, exclude: Vec<String> },
    /// Starts a linked game from another executable inside its folder, keeping its id.
    Executable { game: String, path: String },
    Sync(Option<String>),
    Unlink(String),
    Exception { id: String, path: String, kind: ExclusionKind, excluded: bool },
    RemoveGame(String),
    Automatic(String),
}

fn find_folder<'a>(folders: &'a mut [FolderLink], id: &str) -> Result<&'a mut FolderLink, String> {
    folders.iter_mut().find(|folder| folder.enabled && folder.id == id)
        .ok_or_else(|| "The linked folder no longer exists".into())
}

fn link_folder(folders: &mut Vec<FolderLink>, path: &str) -> Result<String, String> {
    let root = crate::folder_import::root(path)?;
    let path = library::real_path(&root.to_string_lossy());
    let id = stable_id("folder-", &path);
    if let Some(folder) = folders.iter_mut().find(|folder| folder.id == id) {
        folder.enabled = true;
    } else {
        folders.push(FolderLink {
            id: id.clone(), path, enabled: true, members: Vec::new(), status: Status::Ready,
            scan_issue: None, last_sync: None, exclusions: Vec::new(), executables: Vec::new(),
        });
    }
    Ok(id)
}

fn apply_choices(folder: &mut FolderLink, include: &[String], exclude: &[String]) -> Result<(), String> {
    let same = |item: &Exclusion, path: &str| item.kind == ExclusionKind::File && path_key(&item.path) == path_key(path);
    for path in include {
        let path = exclusion_path(&folder.path, path, ExclusionKind::File, false)?;
        folder.exclusions.retain(|item| !same(item, &path));
    }
    for path in exclude {
        let path = exclusion_path(&folder.path, path, ExclusionKind::File, true)?;
        if !folder.exclusions.iter().any(|item| same(item, &path)) {
            folder.exclusions.push(Exclusion { path, kind: ExclusionKind::File });
        }
    }
    Ok(())
}

fn update(app: &AppHandle, change: Change) -> Result<Vec<FolderView>, String> {
    let state = app.state::<AppState>();
    let removing = matches!(&change, Change::RemoveGame(_) | Change::Unlink(_));
    let (mut folders, known, mut games, managed) = {
        let cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        let known = crate::installed_executable_keys(&user, &cache, false);
        let games: HashMap<_, _> = user.custom.iter().filter(|game| managed_game(&game.id))
            .map(|game| (game.id.clone(), game.path.clone())).collect();
        (user.linked_game_folders.clone(), known, games, managed_install_folders(&cache))
    };
    let mut explicit = true;
    let mut relocated: Option<(String, String)> = None;
    let scan = match change {
        Change::Link(path) => Some(link_folder(&mut folders, &path)?),
        Change::Apply { path, include, exclude } => {
            if include.len() + exclude.len() > APPLY_LIMIT { return Err("Select fewer games".into()); }
            let id = link_folder(&mut folders, &path)?;
            apply_choices(find_folder(&mut folders, &id)?, &include, &exclude)?;
            Some(id)
        }
        Change::Sync(Some(id)) => {
            find_folder(&mut folders, &id)?;
            Some(id)
        }
        Change::Sync(None) => Some(String::new()),
        Change::Unlink(id) => {
            let folder = find_folder(&mut folders, &id)?;
            folder.enabled = false;
            folder.members.clear();
            None
        }
        Change::Exception { id, path, kind, excluded } => {
            let folder = find_folder(&mut folders, &id)?;
            let path = exclusion_path(&folder.path, &path, kind, excluded)?;
            folder.exclusions.retain(|item| item.kind != kind || path_key(&item.path) != path_key(&path));
            if excluded { folder.exclusions.push(Exclusion { path, kind }); }
            Some(id)
        }
        Change::Executable { game, path } => {
            let folder = folders.iter_mut().find(|folder| folder.enabled && folder.members.contains(&game))
                .ok_or("The linked game no longer exists")?;
            let path = linked_executable(&folder.path, &path)?;
            let key = path_key(&path);
            if games.iter().any(|(id, other)| id != &game && path_key(other) == key)
                || folder.executables.iter().any(|choice| choice.game != game && path_key(&choice.path) == key)
                || known.contains(&key) {
                return Err("That one is already in your library".into());
            }
            folder.executables.retain(|choice| choice.game != game);
            if stable_id(GAME_PREFIX, &path) != game {
                folder.executables.push(ExecutableChoice { game: game.clone(), path: path.clone() });
            }
            // Choosing an executable takes it out of the folder's exceptions.
            folder.exclusions.retain(|item| item.kind != ExclusionKind::File || path_key(&item.path) != key);
            games.insert(game.clone(), path.clone());
            relocated = Some((game.clone(), path));
            let id = folder.id.clone();
            Some(id)
        }
        Change::RemoveGame(id) => {
            let path = games.get(&id).ok_or("The linked game no longer exists")?;
            for folder in folders.iter_mut().filter(|folder| folder.enabled && folder.members.contains(&id)) {
                folder.members.retain(|member| member != &id);
                let exception = Exclusion { path: path.clone(), kind: ExclusionKind::File };
                if !folder.exclusions.contains(&exception) { folder.exclusions.push(exception); }
            }
            None
        }
        Change::Automatic(id) => {
            explicit = false;
            Some(id)
        }
    };
    let mut additions = Vec::new();
    if let Some(id) = scan {
        for folder in folders.iter_mut().filter(|folder| folder.enabled && (id.is_empty() || folder.id == id)) {
            let result = reconcile(folder.clone(), &known, &games, &managed, explicit);
            *folder = result.folder;
            for game in result.additions {
                games.insert(game.id.clone(), game.path.clone());
                additions.push(game);
            }
        }
    }
    let (rows, dirs, library_changed) = {
        let mut cache = state.cache.lock().unwrap();
        let mut user = state.user.lock().unwrap();
        let known = crate::installed_executable_keys(&user, &cache, false);
        let managed = managed_install_folders(&cache);
        for folder in &mut folders {
            folder.members.retain(|id| games.get(id).is_some_and(|path| !known.contains(&path_key(path))
                && !below_managed_install(Path::new(path), &managed)));
        }
        let active = active_ids(&folders);
        additions.retain(|game| active.contains(game.id.as_str()));
        if user.linked_game_folders == folders { return Ok(views(&user, &cache)); }
        let previous_active = active_ids(&user.linked_game_folders);
        let library_changed = active != previous_active;
        let removed: Vec<_> = if removing {
            previous_active.difference(&active).map(|id| format!("custom:{id}")).collect()
        } else { Vec::new() };
        let previous = std::mem::replace(&mut user.linked_game_folders, folders);
        let old_count = user.custom.len();
        let moved = relocated.as_ref().and_then(|(game, path)| {
            let entry = user.custom.iter_mut().find(|entry| &entry.id == game)?;
            let before = (entry.path.clone(), entry.target.clone());
            entry.path = path.clone();
            entry.target = None;
            Some((game.clone(), before))
        });
        let added_meta: Vec<_> = additions.iter().filter_map(|game| {
            let id = format!("custom:{}", game.id);
            if user.meta.contains_key(&id) { return None; }
            user.meta.entry(id.clone()).or_default().added_at = Some(now());
            Some(id)
        }).collect();
        user.custom.extend(additions);
        let media = if removed.is_empty() { None } else {
            let previous_settings = user.settings.clone();
            let previous_art: Vec<_> = removed.iter().filter_map(|id| user.meta.get(id).map(|meta| (id, meta.art.clone()))).collect();
            let files = crate::replaced_media::remove_library_media(&mut user, &removed, &HashSet::new(), state.dir());
            Some((previous_settings, previous_art, files))
        };
        if let Err(error) = state.save_user_checked(&user) {
            user.linked_game_folders = previous;
            user.custom.truncate(old_count);
            if let Some((game, (path, target))) = moved {
                if let Some(entry) = user.custom.iter_mut().find(|entry| entry.id == game) { entry.path = path; entry.target = target; }
            }
            for id in added_meta { user.meta.remove(&id); }
            if let Some((settings, art, _)) = media {
                user.settings = settings;
                for (id, art) in art { if let Some(meta) = user.meta.get_mut(id) { meta.art = art; } }
            }
            return Err(error);
        }
        if let Some((_, _, files)) = media {
            for id in &removed {
                cache.art.remove(id);
                cache.covers.remove(id);
                cache.linked_cover_sources.remove(id);
                cache.linked_cover_associations.remove(id);
            }
            crate::replaced_media::retire_library_media(&state, &user, files);
        }
        let mut relaunch = Vec::new();
        if let Some(entry) = moved.and_then(|(game, _)| user.custom.iter().find(|entry| entry.id == game)) {
            let updated = library::custom_game(entry);
            if let Some(game) = cache.library.iter_mut().find(|game| game.id == updated.id) {
                crate::custom_game_location::update_launch_fields(game, updated.clone());
            }
            relaunch.extend(updated.install_dir.map(PathBuf::from).filter(|dir| dir.parent().is_some()));
            if !library_changed { state.save_cache(&cache); }
        }
        let mut dirs = if library_changed {
            let dirs = refresh_cache(&user, &mut cache);
            state.save_cache(&cache);
            dirs
        } else {
            Vec::new()
        };
        let library_changed = library_changed || !relaunch.is_empty();
        dirs.extend(relaunch);
        (views(&user, &cache), dirs, library_changed)
    };
    crate::allow_assets(app, &dirs);
    let _ = app.emit("linked-game-folders-updated", ());
    if library_changed { let _ = app.emit("linked-library-refreshed", ()); }
    if !dirs.is_empty() { crate::cover_cache::schedule(app.clone()); }
    Ok(rows)
}

/// An executable inside a linked folder, spelled as Windows shows it.
fn linked_executable(root: &str, path: &str) -> Result<String, String> {
    let trimmed = path.trim();
    let value = trimmed.strip_prefix('"').and_then(|path| path.strip_suffix('"')).unwrap_or(trimmed);
    let candidate = Path::new(value);
    if !candidate.is_absolute() || candidate.components().any(|part| matches!(part, Component::ParentDir))
        || !candidate.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe")) {
        return Err("Choose an executable inside the game’s linked folder".into());
    }
    if !candidate.is_file() { return Err("The launch file could not be found".into()); }
    let actual = library::real_path(value);
    let key = path_key(&actual);
    let root = path_key(root);
    if !Path::new(&key).starts_with(Path::new(&root)) || key == root {
        return Err("Choose an executable inside the game’s linked folder".into());
    }
    Ok(actual)
}

/// Starts linked game `game` (its id without `custom:`) from `path`, an executable in its folder.
pub async fn set_executable(app: AppHandle, game: String, path: String) -> Result<(), String> {
    execute(app, Change::Executable { game, path }).await.map(|_| ())
}

async fn execute(app: AppHandle, change: Change) -> Result<Vec<FolderView>, String> {
    let _scan = SCAN.lock().await;
    tauri::async_runtime::spawn_blocking(move || update(&app, change)).await.map_err(|error| error.to_string())?
}

pub async fn remove_game(app: AppHandle, id: String) -> Result<(), String> {
    execute(app, Change::RemoveGame(id)).await.map(|_| ())
}

#[tauri::command]
pub fn list_linked_game_folders(state: tauri::State<'_, AppState>) -> Vec<FolderView> {
    let cache = state.cache.lock().unwrap();
    views(&state.user.lock().unwrap(), &cache)
}

#[tauri::command]
pub async fn link_game_folder(app: AppHandle, path: String) -> Result<Vec<FolderView>, String> {
    execute(app, Change::Link(path)).await
}

/// Lists what linking `path` would add, without linking it.
#[tauri::command]
pub async fn preview_linked_game_folder(app: AppHandle, path: String) -> Result<FolderPreview, String> {
    let (known, managed) = {
        let state = app.state::<AppState>();
        let cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        (crate::installed_executable_keys(&user, &cache, false), managed_install_folders(&cache))
    };
    tauri::async_runtime::spawn_blocking(move || preview(&path, &known, &managed))
        .await.map_err(|error| error.to_string())?
}

fn preview(path: &str, known: &HashSet<String>, managed: &HashSet<String>) -> Result<FolderPreview, String> {
    let root = crate::folder_import::root(path)?;
    let path = library::real_path(&root.to_string_lossy());
    let scan = scan_linked_preview(&path, known, managed)?;
    let games = scan.candidates.into_iter().map(|candidate| PreviewGame {
        game_id: format!("custom:{}", stable_id(GAME_PREFIX, &candidate.path)),
        path: candidate.path, name: candidate.name, group: candidate.group, recommended: candidate.recommended,
    }).collect();
    Ok(FolderPreview { path, games, truncated: scan.truncated, scan_issue: scan.scan_issue })
}

/// Links `path` keeping only the executables the import review left checked.
#[tauri::command]
pub async fn apply_linked_game_folder(app: AppHandle, path: String, include: Vec<String>, exclude: Vec<String>) -> Result<Vec<FolderView>, String> {
    execute(app, Change::Apply { path, include, exclude }).await
}

#[tauri::command]
pub async fn sync_linked_game_folders(app: AppHandle, id: Option<String>) -> Result<Vec<FolderView>, String> {
    execute(app, Change::Sync(id)).await
}

#[tauri::command]
pub async fn unlink_game_folder(app: AppHandle, id: String) -> Result<Vec<FolderView>, String> {
    execute(app, Change::Unlink(id)).await
}

#[tauri::command]
pub async fn set_linked_game_folder_exclusion(
    app: AppHandle, id: String, path: String, kind: ExclusionKind, excluded: bool,
) -> Result<Vec<FolderView>, String> {
    execute(app, Change::Exception { id, path, kind, excluded }).await
}

pub fn watch(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut next = 0usize;
        loop {
            tokio::time::sleep(POLL).await;
            let id = {
                let state = app.state::<AppState>();
                let user = state.user.lock().unwrap();
                let folders: Vec<_> = user.linked_game_folders.iter().filter(|folder| folder.enabled).collect();
                folders.get(next.checked_rem(folders.len()).unwrap_or(0)).map(|folder| folder.id.clone())
            };
            if let Some(id) = id {
                next = next.wrapping_add(1);
                if let Err(error) = execute(app.clone(), Change::Automatic(id)).await {
                    crate::log::warn(&format!("Linked game folder scan: {error}"));
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("aster-linked-folders-{}-{}", std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn executable(&self, relative: &str) -> String {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut pe = [0; 158];
            pe[0..2].copy_from_slice(b"MZ");
            pe[60] = 64;
            pe[64..68].copy_from_slice(b"PE\0\0");
            pe[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
            pe[84] = 70;
            pe[86] = 2;
            pe[88..90].copy_from_slice(&0x020bu16.to_le_bytes());
            pe[156] = 2;
            fs::write(&path, pe).unwrap();
            library::real_path(&path.to_string_lossy())
        }

        fn folder(&self) -> FolderLink {
            FolderLink {
                id: "test".into(),
                path: library::real_path(&self.0.to_string_lossy()),
                enabled: true,
                members: Vec::new(),
                status: Status::Ready,
                scan_issue: None,
                last_sync: None,
                exclusions: Vec::new(),
                executables: Vec::new(),
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn preview_and_sync_find_deeply_nested_games() {
        let fixture = Fixture::new();
        let folders = ["Catalog", "Game", "build", "release", "nested", "data", "v2", "win64", "binaries", "retail"];
        let relative = format!("{}/DeepGame.exe", folders.join("/"));
        let game = fixture.executable(&relative);
        fixture.executable("Catalog/Game/__CommonRedist/Installer.exe");
        let folder = fixture.folder();

        let reviewed = preview(&folder.path, &HashSet::new(), &HashSet::new()).unwrap();
        assert_eq!(reviewed.scan_issue, None);
        assert!(!reviewed.truncated);
        assert_eq!(reviewed.games.len(), 1);
        assert_eq!(reviewed.games[0].path, game);
        let synced = reconcile(folder, &HashSet::new(), &HashMap::new(), &HashSet::new(), false);
        assert_eq!(synced.folder.status, Status::Ready);
        assert_eq!(synced.additions.len(), 1);
        assert_eq!(synced.additions[0].path, game);
    }

    #[cfg(windows)]
    #[test]
    fn preview_and_sync_report_unreadable_executables() {
        use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};

        let fixture = Fixture::new();
        let game = fixture.executable("ReadOnlyShare/Game.exe");
        let _lock = OpenOptions::new().read(true).share_mode(0).open(game).unwrap();
        let folder = fixture.folder();
        assert_eq!(preview(&folder.path, &HashSet::new(), &HashSet::new()).unwrap().scan_issue, Some(ScanIssue::UnreadableEntries));
        let synced = reconcile(folder, &HashSet::new(), &HashMap::new(), &HashSet::new(), false);
        assert_eq!(synced.folder.status, Status::Partial);
        assert_eq!(synced.folder.scan_issue, Some(ScanIssue::UnreadableEntries));
    }

    #[test]
    fn steam_folders_use_the_installed_title_and_skip_launch_helpers_and_transfers() {
        let fixture = Fixture::new();
        let game = fixture.executable("steamapps/common/Container/ZZGame.exe");
        fixture.executable("steamapps/common/Container/AGameTrial.exe");
        fixture.executable("steamapps/common/Container/EAAntiCheat.GameServiceLauncher.exe");
        fixture.executable("steamapps/common/Container/Anti-Cheat/Additional.exe");
        fixture.executable("steamapps/common/Stale/Undocumented.exe");
        fixture.executable("steamapps/downloading/12345/Transfer.exe");
        fs::write(fixture.0.join("steamapps/appmanifest_12345.acf"), r#""AppState" {
            "appid" "12345" "name" "Official Steam Title" "StateFlags" "4" "installdir" "Container"
        }"#).unwrap();
        let result = reconcile(fixture.folder(), &HashSet::new(), &HashMap::new(), &HashSet::new(), true);
        assert_eq!(result.folder.status, Status::Ready);
        assert_eq!(result.additions.len(), 1);
        assert_eq!(result.additions[0].path, game);
        assert_eq!(result.additions[0].name, "Official Steam Title");

        let mut cache = Cache::default();
        let mut known = crate::model::Game::new("steam", "12345", "Official Steam Title",
            crate::model::Launch::Uri { uri: "steam://rungameid/12345".into() });
        known.installed = true;
        known.install_dir = fixture.0.join("steamapps/common/Container").to_str().map(str::to_owned);
        cache.library.push(known);
        let managed = managed_install_folders(&cache);
        let result = reconcile(fixture.folder(), &HashSet::new(), &HashMap::new(), &managed, true);
        assert!(result.additions.is_empty());
        let user = UserData { linked_game_folders: vec![result.folder], ..UserData::default() };
        let rows = views(&user, &cache);
        assert_eq!(rows[0].game_count, 1);
        assert_eq!(rows[0].game_ids, vec!["steam:12345"]);
    }

    #[test]
    fn detects_changes_preserves_disconnected_games_and_reuses_metadata() {
        let fixture = Fixture::new();
        let first = fixture.executable("Alpha/Alpha.exe");
        fixture.executable("Alpha/Uninstall.exe");
        let manual = fixture.executable("Manual/Manual.exe");
        fixture.executable("Manual/Auxiliary.exe");
        let known = HashSet::from([path_key(&manual)]);
        let result = reconcile(fixture.folder(), &known, &HashMap::new(), &HashSet::new(), true);
        assert_eq!(result.folder.status, Status::Ready);
        assert_eq!(result.additions.len(), 1);
        let first_id = result.additions[0].id.clone();
        let added = HashMap::from([(first_id.clone(), first.clone())]);

        let mut offline = result.folder.clone();
        offline.path = fixture.0.join("missing").to_string_lossy().into_owned();
        let unavailable = reconcile(offline, &known, &added, &HashSet::new(), false);
        assert_eq!(unavailable.folder.status, Status::Offline);
        assert_eq!(unavailable.folder.members, vec![first_id.clone()]);

        fs::remove_file(&first).unwrap();
        let second = fixture.executable("Beta/Beta.exe");
        let update = reconcile(result.folder, &known, &added, &HashSet::new(), false);
        assert_eq!(update.folder.members, vec![stable_id(GAME_PREFIX, &second)]);
        assert_eq!(update.additions.len(), 1);
        assert_eq!(update.additions[0].path, second);

        fixture.executable("Alpha/Alpha.exe");
        let restored = reconcile(update.folder, &known, &added, &HashSet::new(), true);
        assert!(restored.folder.members.contains(&first_id));
        assert!(restored.additions.iter().all(|game| game.id != first_id));
    }

    #[test]
    fn the_review_offers_every_executable_and_a_sync_keeps_the_chosen_one() {
        let fixture = Fixture::new();
        let main = fixture.executable("Turning Point/TurningPoint.exe");
        let alternative = fixture.executable("Turning Point/TurningPointLauncher.exe");
        let other = fixture.executable("Other/Other.exe");
        let shown = preview(&fixture.0.to_string_lossy(), &HashSet::new(), &HashSet::new()).unwrap();
        let paths: HashSet<_> = shown.games.iter().map(|game| game.path.clone()).collect();
        assert_eq!(paths, HashSet::from([main.clone(), alternative.clone(), other.clone()]));
        let group = |path: &str| shown.games.iter().find(|game| game.path == path).unwrap().group.clone();
        assert_eq!(group(&main), group(&alternative));
        assert_ne!(group(&main), group(&other));
        let id = |path: &str| shown.games.iter().find(|game| game.path == path).unwrap().game_id.clone();
        assert_eq!(id(&alternative), format!("custom:{}", stable_id(GAME_PREFIX, &alternative)));

        let mut folder = fixture.folder();
        apply_choices(&mut folder, &[alternative.clone()], &[main.clone(), other.clone()]).unwrap();
        let linked = reconcile(folder, &HashSet::new(), &HashMap::new(), &HashSet::new(), true);
        assert_eq!(linked.additions.iter().map(|game| game.path.clone()).collect::<Vec<_>>(), vec![alternative.clone()]);

        let mut folder = linked.folder;
        apply_choices(&mut folder, &[main.clone(), other.clone()], &[alternative.clone()]).unwrap();
        assert_eq!(folder.exclusions.len(), 1);
        assert!(apply_choices(&mut folder, &[], &[fixture.0.to_string_lossy().into_owned()]).is_err());
    }

    #[test]
    fn a_chosen_executable_keeps_the_game_across_syncs() {
        let fixture = Fixture::new();
        let main = fixture.executable("Clockwork Kingdom/Game.exe");
        let launcher = fixture.executable("Clockwork Kingdom/Tools/Launcher.exe");
        let first = reconcile(fixture.folder(), &HashSet::new(), &HashMap::new(), &HashSet::new(), true);
        assert_eq!(first.additions.len(), 1);
        let id = first.additions[0].id.clone();
        assert_eq!(id, stable_id(GAME_PREFIX, &main));

        let mut folder = first.folder;
        folder.executables.push(ExecutableChoice { game: id.clone(), path: launcher.clone() });
        let games = HashMap::from([(id.clone(), launcher.clone())]);
        let synced = reconcile(folder, &HashSet::new(), &games, &HashSet::new(), false);
        assert_eq!(synced.folder.members, vec![id.clone()]);
        assert!(synced.additions.is_empty(), "neither executable becomes a game of its own");

        fs::remove_file(&launcher).unwrap();
        let fallback = reconcile(synced.folder, &HashSet::new(), &HashMap::from([(id.clone(), main.clone())]), &HashSet::new(), false);
        assert_eq!(fallback.folder.members, vec![id]);
        assert!(linked_executable(&fixture.0.to_string_lossy(), &fixture.0.join("..").join("x.exe").to_string_lossy()).is_err());
        assert!(linked_executable(&fixture.0.to_string_lossy(), &main).is_ok());
    }

    #[test]
    fn directory_and_file_exceptions_reconcile_by_path_segments() {
        let fixture = Fixture::new();
        let alpha = fixture.executable("Alpha/First.exe");
        let extra = fixture.executable("Alpha Extra/Second.exe");
        let mut folder = fixture.folder();
        let directory = fixture.0.join("Alpha");
        #[cfg(windows)]
        let directory = directory.to_string_lossy().to_uppercase();
        #[cfg(not(windows))]
        let directory = directory.to_string_lossy().into_owned();
        let first = Exclusion { path: directory, kind: ExclusionKind::Directory };
        assert!(first.matches(&alpha));
        assert!(!first.matches(&extra));
        folder.exclusions.push(first);
        folder.exclusions.push(Exclusion { path: extra.clone(), kind: ExclusionKind::File });
        let skipped = reconcile(folder, &HashSet::new(), &HashMap::new(), &HashSet::new(), true);
        assert!(skipped.additions.is_empty());
        assert!(skipped.folder.members.is_empty());
        assert!(Path::new(&alpha).is_file() && Path::new(&extra).is_file());

        let mut folder = skipped.folder;
        folder.exclusions.remove(0);
        let restored = reconcile(folder, &HashSet::new(), &HashMap::new(), &HashSet::new(), true);
        assert_eq!(restored.additions.len(), 1);
        assert_eq!(restored.additions[0].path, alpha);
        assert!(exclusion_path(&restored.folder.path, &restored.folder.path, ExclusionKind::Directory, false).is_err());
        assert!(exclusion_path(&restored.folder.path, &extra, ExclusionKind::Directory, true).is_err());
    }

    #[test]
    fn detaching_keeps_the_manual_game_and_archives_linked_game_data() {
        let fixture = Fixture::new();
        let linked = fixture.executable("Linked.exe");
        let manual = fixture.executable("Manual.exe");
        let mut user: UserData = serde_json::from_str("{}").unwrap();
        let result = reconcile(fixture.folder(), &HashSet::from([path_key(&manual)]), &HashMap::new(), &HashSet::new(), true);
        user.linked_game_folders.push(result.folder);
        user.custom.extend(result.additions);
        user.custom[0].name = "Personal label".into();
        user.custom[0].args.push("--fullscreen".into());
        user.custom.push(CustomGame {
            id: "manual".into(), name: "Manual".into(), path: manual, args: Vec::new(), target: None, rom_path: None, emulator_profile: None,
        });
        assert_eq!(visible_custom(&user).count(), 2);
        user.linked_game_folders[0].enabled = false;
        let stored = serde_json::to_vec(&user).unwrap();
        let mut user: UserData = serde_json::from_slice(&stored).unwrap();
        assert_eq!(visible_custom(&user).map(|game| game.id.as_str()).collect::<Vec<_>>(), vec!["manual"]);
        assert_eq!(user.custom[0].path, linked);
        assert_eq!(user.custom[0].name, "Personal label");
        assert_eq!(user.custom[0].args, vec!["--fullscreen"]);
        assert!(Path::new(&user.custom[0].path).is_file());
        user.linked_game_folders[0].enabled = true;
        assert_eq!(visible_custom(&user).count(), 2);
    }
}
