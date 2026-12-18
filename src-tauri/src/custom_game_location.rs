use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::model::{Game, Launch};
use crate::store::{AppState, CustomGame};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchKind {
    Exe,
    Lnk,
    Url,
    Bat,
}

impl LaunchKind {
    fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "exe" => Some(Self::Exe),
            "lnk" => Some(Self::Lnk),
            "url" => Some(Self::Url),
            "bat" | "cmd" => Some(Self::Bat),
            _ => None,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomGameLocation {
    path: String,
    browse_from: Option<PathBuf>,
}

fn manual_id(id: &str) -> Result<&str, String> {
    id.strip_prefix("custom:")
        .filter(|id| !id.is_empty() && !crate::linked_folders::managed_game(id))
        .ok_or_else(|| "Only manually added games can change launch location".into())
}

fn read_manual_game(state: &AppState, id: &str) -> Result<CustomGame, String> {
    let id = manual_id(id)?;
    state.user.lock().unwrap().custom.iter()
        .find(|game| game.id == id && game.rom_path.is_none()).cloned()
        .ok_or_else(|| "Only manually added games can change launch location".into())
}

fn parse_kind(path: &str) -> Result<LaunchKind, String> {
    LaunchKind::from_path(Path::new(path)).ok_or_else(|| "Choose an executable, shortcut or script".into())
}

fn checked_path(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    let value = trimmed.strip_prefix('"').and_then(|path| path.strip_suffix('"')).unwrap_or(trimmed);
    let path = Path::new(value);
    if value.chars().any(char::is_control) || !path.is_absolute() {
        return Err("Enter the full path to the launch file".into());
    }
    let kind = parse_kind(value)?;
    if !path.is_file() {
        return Err("The launch file could not be found".into());
    }
    // Resolve the spelling shown by Windows without changing the launch mode of a symbolic link.
    let resolved = crate::library::real_path(value);
    Ok(if LaunchKind::from_path(Path::new(&resolved)) == Some(kind) { resolved } else { value.to_owned() })
}

fn describe(game: &CustomGame) -> CustomGameLocation {
    let browse_from = Path::new(&game.path).parent()
        .and_then(|parent| parent.ancestors().find(|folder| folder.is_absolute() && folder.is_dir()))
        .map(Path::to_path_buf);
    CustomGameLocation { path: game.path.clone(), browse_from }
}

pub(crate) fn same_launch_path(game: &Game, entry: &CustomGame) -> bool {
    match &game.launch {
        Launch::Exe { path, .. } => path == &entry.path,
        Launch::Uri { uri } => uri == &entry.path,
    }
}

pub(crate) fn update_launch_fields(game: &mut Game, updated: Game) {
    let moved = game.install_dir != updated.install_dir;
    game.install_dir = updated.install_dir;
    game.launch = updated.launch;
    game.exe_names = updated.exe_names;
    game.installed = updated.installed;
    if moved { game.size_bytes = None; }
}

/// The user file is authoritative if the rebuildable cache could not be written.
pub(crate) fn restore_launch_paths(state: &AppState) {
    let mut cache = state.cache.lock().unwrap();
    let user = state.user.lock().unwrap();
    let custom: std::collections::HashMap<_, _> = user.custom.iter()
        .filter(|entry| entry.rom_path.is_none() && !crate::linked_folders::managed_game(&entry.id))
        .map(|entry| (entry.id.as_str(), entry)).collect();
    for game in cache.library.iter_mut().filter(|game| game.source == "custom" && !game.is_app()) {
        if let Some(entry) = custom.get(game.source_id.as_str()).filter(|entry| !same_launch_path(game, entry)) {
            update_launch_fields(game, crate::library::custom_game(entry));
        }
    }
}

fn replace(state: &AppState, id: &str, before: &CustomGame, path: String, target: Option<String>) -> Result<Game, String> {
    let mut cache = state.cache.lock().unwrap();
    let mut user = state.user.lock().unwrap();
    let index = user.custom.iter().position(|entry| entry.id == before.id && entry.rom_path.is_none())
        .ok_or("Only manually added games can change launch location")?;
    if user.custom[index].path != before.path {
        return Err("The launch location changed. Reopen Properties and try again".into());
    }
    if crate::linked_folders::visible_custom(&user)
        .any(|entry| entry.id != before.id && entry.rom_path.is_none() && entry.path.eq_ignore_ascii_case(&path)) {
        return Err("That one is already in your library".into());
    }
    let current = user.custom[index].clone();
    user.custom[index].path = path;
    user.custom[index].target = target;
    if let Err(error) = state.save_user_checked(&user) {
        user.custom[index] = current;
        return Err(error);
    }
    let updated = crate::library::custom_game(&user.custom[index]);
    if let Some(game) = cache.library.iter_mut().find(|game| game.id == id) {
        update_launch_fields(game, updated.clone());
    } else {
        cache.library.push(updated.clone());
        cache.library.sort_by_key(|game| crate::library::sort_key(&game.name));
    }
    state.save_cache(&cache);
    Ok(updated)
}

#[tauri::command]
pub async fn get_custom_game_location(app: AppHandle, id: String) -> Result<CustomGameLocation, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        Ok(describe(&read_manual_game(&state, &id)?))
    }).await.map_err(|error| error.to_string())?
}

fn inside(path: &Path, folder: &Path) -> bool {
    let key = |path: &Path| path.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    Path::new(&key(path)).starts_with(Path::new(&key(folder)))
}

/// Finds `name` in `root` or a few folders below it, as stores put the game's binary in `Binaries\Win64` and the like.
fn find_below(root: &Path, name: &str) -> Option<PathBuf> {
    let mut folders = vec![(root.to_path_buf(), 0)];
    let mut visited = 0;
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            visited += 1;
            if visited > 4000 { return None; }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_file() && entry.file_name().to_string_lossy().eq_ignore_ascii_case(name) {
                return Some(path);
            }
            if kind.is_dir() && depth < 3 { folders.insert(0, (path, depth + 1)); }
        }
    }
    None
}

/// The file a game starts from: a local game's own launch file, a store game's executable when its
/// launch entry or process names point to one inside its install folder; nothing when Aster can't tell.
fn executable(game: &Game, entry: Option<&CustomGame>) -> Option<String> {
    if game.source == "custom" {
        let entry = entry.filter(|entry| entry.rom_path.is_none())?;
        return Some(entry.path.clone()).filter(|path| Path::new(path).is_absolute());
    }
    let root = PathBuf::from(game.install_dir.as_deref()?);
    if let Launch::Exe { path, .. } = &game.launch {
        let path = Path::new(path);
        if inside(path, &root) && path.is_file() { return Some(path.to_string_lossy().into_owned()); }
    }
    game.exe_names.iter().find_map(|name| {
        let direct = root.join(name);
        if direct.is_file() { return Some(direct); }
        let file = Path::new(name).file_name()?.to_str()?;
        find_below(&root, file)
    }).map(|path| crate::library::real_path(&path.to_string_lossy()))
}

#[tauri::command]
pub async fn get_game_executable(app: AppHandle, id: String) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let game = state.cache.lock().unwrap().library.iter().find(|game| game.id == id).cloned();
        let Some(game) = game.filter(|game| !game.is_app()) else { return Ok(None) };
        let entry = state.user.lock().unwrap().custom.iter().find(|entry| entry.id == game.source_id).cloned();
        Ok(executable(&game, entry.as_ref()))
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn set_custom_game_location(app: AppHandle, id: String, path: String) -> Result<Vec<Game>, String> {
    // A folder's game keeps its id through the folder link, which remembers the chosen executable.
    if let Some(game) = id.strip_prefix("custom:").filter(|game| crate::linked_folders::managed_game(game)) {
        crate::linked_folders::set_executable(app.clone(), game.to_owned(), path).await?;
        return Ok(crate::snapshot(&app.state::<AppState>()));
    }
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let before = read_manual_game(&state, &id)?;
        let path = checked_path(&path)?;
        let kind = parse_kind(&path)?;
        let target = if kind == LaunchKind::Lnk { crate::pick::shortcut_target(&path) } else { None };
        let updated = replace(&state, &id, &before, path, target)?;
        if let Some(dir) = updated.install_dir.map(PathBuf::from).filter(|dir| dir.parent().is_some()) {
            crate::allow_assets(&app, &[dir]);
        }
        Ok(crate::snapshot(&state))
    }).await.map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn relocating_preserves_user_data_and_recovers_from_a_stale_cache() {
        let root = std::env::temp_dir().join(format!("aster-location-test-{}-{}", std::process::id(), crate::model::now()));
        fs::create_dir(&root).unwrap();
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
        }
        let _scratch = Scratch(root.clone());
        let folder = root.join("New installation");
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("Game.exe");
        fs::write(&file, b"").unwrap();
        let state = AppState::load(root.clone());
        let before = CustomGame {
            id: "example".into(), name: "Saved title".into(), path: root.join("Old.exe").to_string_lossy().into_owned(),
            args: vec!["--safe-mode".into()], rom_path: None, emulator_profile: None, target: None,
        };
        let old = crate::library::custom_game(&before);
        {
            let mut user = state.user.lock().unwrap();
            user.custom.push(before.clone());
            let meta = user.meta.entry(old.id.clone()).or_default();
            meta.favorite = true;
            meta.tracked_minutes = 42;
            meta.art.cover.push("custom-cover.png".into());
            user.settings.aster = Some(serde_json::json!({"gameMetadata": { "custom:example": {"description": "Saved description"} }}));
            state.save_user_checked(&user).unwrap();
        }
        state.cache.lock().unwrap().library.push(old.clone());
        assert!(checked_path("relative.exe").is_err());
        assert!(checked_path(&folder.join("not-a-game.txt").to_string_lossy()).is_err());
        let from_clipboard = format!("\"{}\"", file.display());
        let new_path = checked_path(&from_clipboard).unwrap();
        let updated = replace(&state, &old.id, &before, new_path.clone(), None).unwrap();
        assert_eq!(updated.id, old.id);
        assert_eq!(updated.name, old.name);
        let expected_folder = crate::library::real_path(folder.to_str().unwrap());
        assert_eq!(updated.install_dir.as_deref(), Some(expected_folder.as_str()));
        assert!(matches!(&updated.launch, Launch::Exe { path, args, .. } if path == &new_path && args == &before.args));
        let script = folder.join("Launch.cmd");
        fs::write(&script, b"").unwrap();
        let script_path = checked_path(&script.to_string_lossy()).unwrap();
        let current = read_manual_game(&state, &old.id).unwrap();
        let scripted = replace(&state, &old.id, &current, script_path.clone(), None).unwrap();
        assert!(matches!(&scripted.launch, Launch::Uri { uri } if uri == &script_path));
        let current = read_manual_game(&state, &old.id).unwrap();
        assert_eq!(current.args, before.args);
        replace(&state, &old.id, &current, new_path.clone(), None).unwrap();
        {
            let mut cache = state.cache.lock().unwrap();
            cache.library = vec![old.clone()];
            state.save_cache(&cache);
        }
        let restored = AppState::load(root);
        restore_launch_paths(&restored);
        let games = crate::snapshot(&restored);
        let game = games.iter().find(|game| game.id == old.id).unwrap();
        assert!(matches!(&game.launch, Launch::Exe { path, args, .. } if path == &new_path && args == &before.args));
        assert!(game.favorite);
        assert_eq!(game.playtime_minutes, 42);
        assert_eq!(game.art.cover.first().map(String::as_str), Some("custom-cover.png"));
        assert_eq!(restored.user.lock().unwrap().settings.aster.as_ref().unwrap()["gameMetadata"]["custom:example"]["description"], "Saved description");
    }
}
