//! Retire managed media only after its replacement has been committed to user.json.
use crate::store::{AppState, Settings, UserData};
use serde::Serialize;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
};
use tauri::Manager;

pub(crate) static THEME_DOWNLOADS: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());
pub(crate) const SETUP_MUSIC_ID: &str = "aster-setup-music";
const THEME_BUSY: &str = "Wait for the current theme download to finish";
pub(crate) static SOUNDBITE_DOWNLOADS: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());
pub(crate) const SOUNDBITE_BUSY: &str = "Wait for the current soundbite download to finish";

fn safe_name(id: &str, limit: usize, allow_hyphen: bool) -> String {
    id.chars().take(limit)
        .map(|ch| if ch.is_ascii_alphanumeric() || allow_hyphen && ch == '-' { ch } else { '_' })
        .collect()
}

fn generated_name(path: &Path, directory: &Path, prefix: &str, extensions: &[&str]) -> bool {
    if !path.is_absolute() || path.parent() != Some(directory) ||
        !path.extension().and_then(|value| value.to_str()).is_some_and(|ext| extensions.contains(&ext)) {
        return false;
    }
    let Some(suffix) = path.file_stem().and_then(|value| value.to_str()).and_then(|name| name.strip_prefix(prefix)) else {
        return false;
    };
    let unsigned = |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    // Accept both the old timestamp-only names and timestamp plus a process-local sequence.
    match suffix.split_once('-') {
        Some((stamp, sequence)) => unsigned(stamp) && unsigned(sequence),
        None => unsigned(suffix),
    }
}

fn escaped_name(value: &str, limit: usize, allow_hyphen: bool) -> bool {
    !value.is_empty() && value.len() <= limit && value.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || allow_hyphen && byte == b'-')
}

fn manual_art(path: &Path, root: &Path) -> bool {
    if backup_asset(path, root, crate::pick::IMAGES) { return true; }
    let stem = path.file_stem().and_then(|value| value.to_str()).unwrap_or_default();
    let Some((id, suffix)) = stem.split_once('-') else { return false; };
    let Some((kind, _)) = suffix.split_once('-') else { return false; };
    matches!(kind, "cover" | "square_cover" | "hero" | "logo" | "icon")
        && escaped_name(id, usize::MAX, false)
        && generated_name(path, &root.join("art"), &format!("{id}-{kind}-"), crate::pick::IMAGES)
}

fn game_theme(path: &Path, root: &Path) -> bool {
    let Some(directory) = path.parent() else { return false; };
    directory.parent() == Some(root.join("game-themes").as_path())
        && directory.file_name().and_then(|value| value.to_str())
            .is_some_and(|id| id != SETUP_MUSIC_ID && escaped_name(id, 100, true))
        && generated_name(path, directory, "theme-", crate::curtain_sound::AUDIO_EXTENSIONS)
}

pub(crate) fn theme_downloads_dir(root: &Path, id: &str) -> Option<PathBuf> {
    let name = safe_name(id, 100, true);
    (!name.is_empty()).then(|| root.join("game-themes").join(name))
}

fn sha1_name(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn curtain_audio(path: &Path, root: &Path) -> bool {
    let Some(directory) = path.parent() else { return false; };
    if !path.is_absolute() || directory.parent() != Some(root.join("art").join("curtain-media").as_path()) ||
        !directory.file_name().and_then(|value| value.to_str()).is_some_and(sha1_name) ||
        !path.extension().and_then(|value| value.to_str()).is_some_and(|ext| crate::curtain_sound::AUDIO_EXTENSIONS.contains(&ext)) {
        return false;
    }
    let stem = path.file_stem().and_then(|value| value.to_str()).unwrap_or_default();
    stem.strip_prefix("local-").or_else(|| stem.strip_prefix("iidb-")).is_some_and(sha1_name)
}

fn curtain_image(path: &Path, root: &Path) -> bool {
    let stem = path.file_stem().and_then(|value| value.to_str()).unwrap_or_default();
    let Some((id, _)) = stem.split_once('-') else { return false; };
    escaped_name(id, 100, false)
        && generated_name(path, &root.join("art").join("launch-backgrounds"), &format!("{id}-"), crate::pick::IMAGES)
}

fn backup_asset(path: &Path, root: &Path, extensions: &[&str]) -> bool {
    let Some(directory) = path.parent() else { return false; };
    let portable = root.join("art").join("portable-backups");
    let Some(id) = directory.file_name().and_then(|name| name.to_str()) else { return false; };
    directory.parent() == Some(portable.as_path())
        && escaped_name(id, 60, true)
        && generated_name(path, directory, "", extensions)
}

fn settings_audio(path: &Path, root: &Path) -> bool {
    game_theme(path, root) || curtain_audio(path, root)
        || backup_asset(path, root, crate::curtain_sound::AUDIO_EXTENSIONS)
}

fn settings_background(path: &Path, root: &Path) -> bool {
    curtain_image(path, root) || backup_asset(path, root, crate::pick::IMAGES)
}

pub(crate) fn portable_media_file(root: &Path, path: &Path, image: bool) -> Option<PathBuf> {
    let owned = if image {
        manual_art(path, root) || settings_background(path, root)
    } else {
        settings_audio(path, root)
    };
    if !owned { return None; }
    managed_file(root, path)
}

pub(crate) fn review_artwork_file(root: &Path, path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("review_"))
        && manual_art(path, root) && managed_file(root, path).is_some()
}

fn settings_media(settings: &Settings, root: &Path) -> HashSet<PathBuf> {
    let mut files = HashSet::new();
    let Some(aster) = settings.aster.as_ref() else { return files; };
    if let Some(games) = aster.get("gameMedia").and_then(Value::as_object) {
        for media in games.values() {
            for field in ["/theme/src", "/curtain/track/src"] {
                let audio = media.pointer(field).and_then(Value::as_str).map(Path::new);
                if let Some(path) = audio.filter(|path| settings_audio(path, root)) {
                    files.insert(path.to_path_buf());
                }
            }
            let background = media.pointer("/curtain/background").and_then(Value::as_str).map(Path::new);
            if let Some(path) = background.filter(|path| settings_background(path, root)) {
                files.insert(path.to_path_buf());
            }
        }
    }
    if let Some(path) = aster.pointer("/interfaceMusic/track/path").and_then(Value::as_str).map(Path::new) {
        if settings_audio(path, root) { files.insert(path.to_path_buf()); }
    }
    let splash = aster.pointer("/gamingSplash/customLogo").and_then(Value::as_str).map(Path::new);
    if let Some(path) = splash.filter(|path| manual_art(path, root)) {
        files.insert(path.to_path_buf());
    }
    if let Some(roms) = aster.pointer("/emulation/reviewArtwork").and_then(Value::as_object) {
        for slots in roms.values().filter_map(Value::as_object) {
            for path in slots.values().filter_map(Value::as_str).map(Path::new) {
                if path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("review_"))
                    && manual_art(path, root) {
                    files.insert(path.to_path_buf());
                }
            }
        }
    }
    files
}

pub(crate) fn reparse_point(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

fn managed_file(root: &Path, file: &Path) -> Option<PathBuf> {
    let relative = file.strip_prefix(root).ok()?;
    let mut parts = relative.components().peekable();
    // The configured profile itself can be a Windows junction to another drive.
    // Validate each managed descendant relative to that resolved storage root.
    let storage = root.canonicalize().ok()?;
    let mut path = storage.clone();
    while let Some(part) = parts.next() {
        let Component::Normal(part) = part else { return None; };
        path.push(part);
        let info = fs::symlink_metadata(&path).ok()?;
        if reparse_point(&info) { return None; }
        if parts.peek().is_none() {
            let resolved = path.canonicalize().ok()?;
            return (info.is_file() && resolved.starts_with(&storage)).then_some(resolved);
        }
        if !info.is_dir() { return None; }
    }
    None
}

fn local_absolute(path: &Path) -> bool {
    if !path.is_absolute() { return false; }
    #[cfg(windows)]
    if let Some(Component::Prefix(prefix)) = path.components().next() {
        use std::path::Prefix;
        return matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_));
    }
    true
}

fn key(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) { text.to_lowercase() } else { text.into_owned() }
}

fn theme_bucket_key(root: &Path, id: &str) -> Option<String> {
    theme_downloads_dir(root, id).as_deref().map(key)
}

fn strings<'a>(value: &'a Value, values: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => values.push(text),
        Value::Array(items) => items.iter().for_each(|item| strings(item, values)),
        Value::Object(fields) => fields.values().for_each(|item| strings(item, values)),
        _ => (),
    }
}

fn referenced_paths(user: &UserData) -> HashSet<String> {
    let mut paths = Vec::new();
    if let Some(aster) = user.settings.aster.as_ref() { strings(aster, &mut paths); }
    for meta in user.meta.values() {
        let art = &meta.art;
        for slot in [&art.cover, &art.square_cover, &art.hero, &art.logo, &art.icon] {
            paths.extend(slot.iter().map(String::as_str));
        }
    }
    paths.extend(user.apps.iter().filter_map(|app| app.icon.as_deref()));
    paths.into_iter().map(Path::new).filter(|path| local_absolute(path))
        .filter_map(|path| path.canonicalize().ok()).map(|path| key(&path)).collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClearedTheme {
    game_id: String,
    src: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ThemeRemoval {
    themes: Vec<ClearedTheme>,
    removed_files: usize,
    failed_files: usize,
}

fn selected_download(root: &Path, id: &str, theme: &Value) -> Option<String> {
    if theme.get("kind").and_then(Value::as_str) == Some("youtube")
        || theme.get("downloaded").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let src = theme.get("src").and_then(Value::as_str)?;
    let path = Path::new(src);
    let regular = theme_downloads_dir(root, id).as_deref() == path.parent() && game_theme(path, root);
    let portable = theme.get("downloaded").and_then(Value::as_bool) == Some(true)
        && backup_asset(path, root, crate::curtain_sound::AUDIO_EXTENSIONS);
    (regular || portable).then(|| src.to_owned())
}

fn scan_game_themes(root: &Path, bucket: &Path, candidates: &mut HashSet<PathBuf>) {
    if !fs::symlink_metadata(bucket).is_ok_and(|meta| meta.is_dir() && !reparse_point(&meta)) { return; }
    if let Ok(entries) = fs::read_dir(bucket) {
        candidates.extend(entries.flatten().map(|entry| entry.path()).filter(|path| game_theme(path, root)));
    }
}

fn remove_downloads(state: &AppState, game_id: Option<&str>, known_collision: bool) -> Result<ThemeRemoval, String> {
    let mut user = state.user.lock().unwrap();
    let root = state.dir();
    let themes_root = root.join("game-themes");
    let games = user.settings.aster.as_ref().and_then(|aster| aster.get("gameMedia")).and_then(Value::as_object);
    let themes: Vec<_> = games.into_iter().flat_map(|games| games.iter())
        .filter(|(id, _)| game_id.is_none_or(|wanted| wanted == id.as_str()))
        .filter_map(|(id, media)| selected_download(root, id, media.get("theme")?)
            .map(|src| ClearedTheme { game_id: id.clone(), src }))
        .collect();
    let mut candidates: HashSet<_> = themes.iter().map(|theme| PathBuf::from(&theme.src)).collect();
    if fs::symlink_metadata(&themes_root).is_ok_and(|meta| meta.is_dir() && !reparse_point(&meta)) {
        match game_id {
            Some(id) => {
                if let Some(bucket) = theme_downloads_dir(root, id) {
                    let bucket_key = key(&bucket);
                    let another_owner = games.is_some_and(|games| games.keys().any(|other| other != id
                        && theme_bucket_key(root, other).as_ref() == Some(&bucket_key)));
                    if !known_collision && !another_owner { scan_game_themes(root, &bucket, &mut candidates); }
                }
            }
            None => {
                if let Ok(entries) = fs::read_dir(&themes_root) {
                    for entry in entries.flatten() { scan_game_themes(root, &entry.path(), &mut candidates); }
                }
            }
        }
    }
    if !themes.is_empty() {
        let previous = user.settings.clone();
        if let Some(games) = user.settings.aster.as_mut().and_then(|aster| aster.get_mut("gameMedia")).and_then(Value::as_object_mut) {
            for theme in &themes {
                if let Some(media) = games.get_mut(&theme.game_id).and_then(Value::as_object_mut) {
                    media.remove("theme");
                }
            }
        }
        if let Err(error) = state.save_user_checked(&user) {
            user.settings = previous;
            return Err(error);
        }
    }
    let references = referenced_paths(&user);
    let (mut removed_files, mut failed_files) = (0, 0);
    for candidate in candidates {
        if let Some(file) = managed_file(root, &candidate).filter(|file| !references.contains(&key(file))) {
            match fs::remove_file(file) {
                Ok(()) => removed_files += 1,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => failed_files += 1,
            }
        }
    }
    Ok(ThemeRemoval { themes, removed_files, failed_files })
}

#[tauri::command]
pub(crate) async fn remove_game_theme_downloads(app: tauri::AppHandle, game_id: Option<String>) -> Result<ThemeRemoval, String> {
    let _exclusive = THEME_DOWNLOADS.try_write().map_err(|_| THEME_BUSY)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let collision = game_id.as_deref().is_some_and(|id| {
            let bucket = theme_bucket_key(state.dir(), id);
            crate::snapshot_inner(&state, false).iter()
                .any(|game| game.id != id && theme_bucket_key(state.dir(), &game.id) == bucket)
        });
        remove_downloads(&state, game_id.as_deref(), collision)
    }).await.map_err(|_| "Could not remove downloaded themes".to_owned())?
}

/// A soundbite Aster downloaded from iiDB (never one the player imported).
fn iidb_soundbite(path: &Path, root: &Path) -> bool {
    curtain_audio(path, root)
        && path.file_stem().and_then(|value| value.to_str()).is_some_and(|stem| stem.starts_with("iidb-"))
}

fn selected_soundbite(root: &Path, track: &Value) -> Option<String> {
    let src = track.get("src").and_then(Value::as_str)?;
    let path = Path::new(src);
    let portable = track.get("downloaded").and_then(Value::as_bool) == Some(true)
        && backup_asset(path, root, crate::curtain_sound::AUDIO_EXTENSIONS);
    (iidb_soundbite(path, root) || portable).then(|| src.to_owned())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SoundbiteRemoval {
    soundbites: Vec<ClearedTheme>,
    removed_files: usize,
    failed_files: usize,
}

/// Clears every Launch Curtain soundbite downloaded by Aster and deletes its
/// files, including downloads no game uses. Themes, imported soundbites and
/// files that something else still references are kept.
fn remove_soundbites(state: &AppState) -> Result<SoundbiteRemoval, String> {
    let mut user = state.user.lock().unwrap();
    let root = state.dir();
    let games = user.settings.aster.as_ref().and_then(|aster| aster.get("gameMedia")).and_then(Value::as_object);
    let soundbites: Vec<_> = games.into_iter().flat_map(|games| games.iter())
        .filter_map(|(id, media)| selected_soundbite(root, media.pointer("/curtain/track")?)
            .map(|src| ClearedTheme { game_id: id.clone(), src }))
        .collect();
    let mut candidates: HashSet<_> = soundbites.iter().map(|sound| PathBuf::from(&sound.src)).collect();
    let media_root = root.join("art").join("curtain-media");
    let plain_dir = |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !reparse_point(&meta));
    if plain_dir(&media_root) {
        for bucket in fs::read_dir(&media_root).into_iter().flatten().flatten().map(|entry| entry.path()) {
            if !plain_dir(&bucket) { continue; }
            if let Ok(entries) = fs::read_dir(&bucket) {
                candidates.extend(entries.flatten().map(|entry| entry.path()).filter(|path| iidb_soundbite(path, root)));
            }
        }
    }
    if !soundbites.is_empty() {
        let previous = user.settings.clone();
        if let Some(games) = user.settings.aster.as_mut().and_then(|aster| aster.get_mut("gameMedia")).and_then(Value::as_object_mut) {
            for sound in &soundbites {
                if let Some(curtain) = games.get_mut(&sound.game_id).and_then(|media| media.get_mut("curtain")).and_then(Value::as_object_mut) {
                    curtain.remove("track");
                }
            }
        }
        if let Err(error) = state.save_user_checked(&user) {
            user.settings = previous;
            return Err(error);
        }
    }
    let references = referenced_paths(&user);
    let (mut removed_files, mut failed_files) = (0, 0);
    for candidate in candidates {
        if let Some(file) = managed_file(root, &candidate).filter(|file| !references.contains(&key(file))) {
            match fs::remove_file(file) {
                Ok(()) => removed_files += 1,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => failed_files += 1,
            }
        }
    }
    Ok(SoundbiteRemoval { soundbites, removed_files, failed_files })
}

#[tauri::command]
pub(crate) async fn remove_game_soundbite_downloads(app: tauri::AppHandle) -> Result<SoundbiteRemoval, String> {
    let _exclusive = SOUNDBITE_DOWNLOADS.try_write().map_err(|_| SOUNDBITE_BUSY)?;
    tauri::async_runtime::spawn_blocking(move || remove_soundbites(&app.state::<AppState>()))
        .await.map_err(|_| "Could not remove downloaded soundbites".to_owned())?
}

fn retire(state: &AppState, user: &UserData, candidates: impl IntoIterator<Item = PathBuf>) {
    let mut candidates = candidates.into_iter().peekable();
    if candidates.peek().is_none() { return; }
    let referenced = referenced_paths(user);
    for old in candidates {
        if let Some(file) = managed_file(state.dir(), &old).filter(|file| !referenced.contains(&key(file))) {
            // Its scaled copies go with it: their names come from the file, so nothing would find them later.
            if crate::art_thumbs::mime_for(&file).is_some() {
                crate::art_thumbs::forget(&file, &crate::paths::get().cache().join("art-thumbs"));
            }
            if let Err(error) = fs::remove_file(file) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    crate::log::warn("Could not remove replaced managed media");
                }
            }
        }
    }
}

/// Detach the media for an explicit library removal. The caller still owns the
/// user-data transaction and retires the captured copies only after committing it.
pub(crate) fn remove_library_media(user: &mut UserData, ids: &[String], roms: &HashSet<String>, root: &Path) -> Vec<PathBuf> {
    let before = settings_media(&user.settings, root);
    if let Some(aster) = user.settings.aster.as_mut() {
        if let Some(games) = aster.get_mut("gameMedia").and_then(Value::as_object_mut) {
            for id in ids { games.remove(id); }
        }
        if let Some(artwork) = aster.pointer_mut("/emulation/reviewArtwork").and_then(Value::as_object_mut) {
            artwork.retain(|rom, _| !roms.contains(rom));
        }
    }
    let after = settings_media(&user.settings, root);
    let mut candidates: Vec<_> = before.difference(&after).cloned().collect();
    for id in ids {
        if let Some(meta) = user.meta.get_mut(id) {
            let art = std::mem::take(&mut meta.art);
            candidates.extend([art.cover, art.square_cover, art.hero, art.logo, art.icon].into_iter().flatten()
                .map(PathBuf::from).filter(|path| manual_art(path, root)));
        }
        let soundbite_bucket = root.join("art").join("curtain-media").join(format!("{:x}", Sha1::digest(id.as_bytes())));
        if fs::symlink_metadata(&soundbite_bucket).is_ok_and(|meta| meta.is_dir() && !reparse_point(&meta)) {
            candidates.extend(fs::read_dir(soundbite_bucket).into_iter().flatten().flatten().map(|entry| entry.path())
                .filter(|path| curtain_audio(path, root)));
        }
    }
    candidates
}

pub(crate) fn retire_library_media(state: &AppState, user: &UserData, candidates: Vec<PathBuf>) {
    retire(state, user, candidates);
}

pub(crate) fn retire_library_media_after_downloads(app: tauri::AppHandle, candidates: Vec<PathBuf>) {
    if candidates.is_empty() { return; }
    tauri::async_runtime::spawn(async move {
        for _ in 0..480 {
            if let (Ok(themes), Ok(soundbites)) = (THEME_DOWNLOADS.try_write(), SOUNDBITE_DOWNLOADS.try_write()) {
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    let state = app.state::<AppState>();
                    let user = state.user.lock().unwrap();
                    retire_library_media(&state, &user, candidates);
                }).await;
                drop((themes, soundbites));
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        crate::log::info("library media cleanup postponed because downloads are still active");
    });
}

pub(crate) fn save_settings(state: &AppState, mut settings: Settings) -> Result<bool, String> {
    let mut user = state.user.lock().unwrap();
    if let Some(media) = settings.aster.as_mut().and_then(|aster| aster.get_mut("gameMedia"))
        .and_then(Value::as_object_mut) {
        // A settings form can finish a save after a library entry was removed.
        // Keep media from older profiles, and allow a game added back in this session.
        let removed = state.removed_custom_media.lock().unwrap();
        if !removed.is_empty() {
            media.retain(|id, _| id.strip_prefix("custom:").is_none_or(|id|
                !removed.contains(id) || user.custom.iter().any(|game| game.id == id)));
        }
    }
    // A settings form can have opened before removal or before a manual import restored the library.
    crate::emulators::set_emulation_library_removed(&mut settings, crate::emulators::emulation_library_removed(&user.settings))?;
    let previous_files = settings_media(&user.settings, state.dir());
    let next_files = settings_media(&settings, state.dir());
    // A queued save can otherwise try to restore a soundbite after a replacement retired it.
    if next_files.difference(&previous_files).any(|path| managed_file(state.dir(), path).is_none()) {
        return Err("Could not save changes".into());
    }
    let previous = std::mem::replace(&mut user.settings, settings);
    if let Err(error) = state.save_user_checked(&user) {
        user.settings = previous;
        return Err(error);
    }
    retire(state, &user, previous_files.difference(&next_files).cloned());
    Ok(user.settings.steamgriddb_key != previous.steamgriddb_key)
}

#[cfg(test)]
fn save_art(state: &AppState, id: &str, kind: &str, source: Option<String>, copied: bool) -> Result<(), String> {
    save_art_across_aliases(state, id, &[id.to_owned()], kind, source, copied).map(|_| ())
}

pub(crate) fn save_art_across_aliases(
    state: &AppState, id: &str, aliases: &[String], kind: &str, source: Option<String>, copied: bool,
) -> Result<Vec<String>, String> {
    if crate::model::Art::default().slot(kind).is_none() { return Err("Unknown kind of art".into()); }
    let mut user = state.user.lock().unwrap();
    let mut originals = Vec::new();
    let mut previous = Vec::new();
    // An override survives the Xbox catalog id changing to its registered Windows package id.
    // Update every verified alias in the same commit, so resetting also clears legacy overrides.
    for key in aliases {
        let had_meta = user.meta.contains_key(key);
        if !had_meta && source.is_none() { continue; }
        let slot = user.meta.entry(key.clone()).or_default().art.slot_mut(kind).unwrap();
        let old = std::mem::replace(slot, source.iter().cloned().collect());
        previous.extend(old.iter().cloned());
        originals.push((key, had_meta, old));
    }
    if let Err(error) = state.save_user_checked(&user) {
        for (key, had_meta, original) in originals.into_iter().rev() {
            if had_meta {
                *user.meta.get_mut(key).and_then(|meta| meta.art.slot_mut(kind)).unwrap() = original;
            } else {
                user.meta.remove(key);
            }
        }
        if copied {
            let prefix = format!("{}-{kind}-", safe_name(id, usize::MAX, false));
            let staged_file = source.as_deref().map(Path::new)
                .filter(|path| generated_name(path, &state.art_dir(), &prefix, crate::pick::IMAGES))
                .map(Path::to_path_buf);
            retire(state, &user, staged_file);
        }
        return Err(error);
    }
    let mut seen = std::collections::HashSet::new();
    previous.retain(|image| seen.insert(image.clone()));
    let old_files = previous.iter().map(PathBuf::from).filter(|path| manual_art(path, state.dir()));
    retire(state, &user, old_files);
    crate::art_cleanup::replaced_web(&user, &previous);
    Ok(previous)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{sync::atomic::{AtomicU64, Ordering}, time::{SystemTime, UNIX_EPOCH}};

    const ID: &str = "custom:fixture";
    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static COUNT: AtomicU64 = AtomicU64::new(0);
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let path = std::env::temp_dir().join(format!("aster-media-{}-{now}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }
        fn create(&self, path: impl AsRef<Path>) -> PathBuf {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"fixture").unwrap();
            path
        }
        fn state(&self) -> AppState { AppState::load(self.0.clone()) }
    }

    impl Drop for Fixture {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    fn media(theme: Option<&Path>, background: Option<&Path>, sound: Option<&Path>) -> Settings {
        Settings { aster: Some(json!({"gameMedia": { (ID): {
            "theme": { "src": theme }, "curtain": { "background": background, "track": { "src": sound } }
        }}})), ..Default::default() }
    }

    #[test]
    fn deleting_theme_downloads_respects_scope_and_local_streaming_and_shared_files() {
        let dir = Fixture::new();
        let state = dir.state();
        let shared = dir.create("game-themes/custom_fixture/theme-100-0.m4a");
        let orphan = dir.create("game-themes/custom_fixture/theme-101.mp3");
        let other = dir.create("game-themes/custom_other/theme-102-1.ogg");
        let in_bucket_manual = dir.create("game-themes/custom_manual/theme-103-2.wav");
        let local_music = dir.create("music/theme-104-3.mp3");
        let arbitrary = dir.create("game-themes/custom_fixture/notes.mp3");
        let setup_music = dir.create("game-themes/aster-setup-music/theme-105-0.ogg");
        let url = "https://www.youtube.com/watch?v=abcdefghijk";
        save_settings(&state, Settings { aster: Some(json!({"gameMedia": {
            (ID): { "theme": { "src": shared }, "curtain": {"brightness": 70} },
            "custom:other": { "theme": { "src": other, "downloaded": true }, "curtain": {"track": {"src": shared}} },
            "custom:manual": { "theme": { "src": in_bucket_manual, "downloaded": false } },
            "custom:local": { "theme": { "src": local_music } },
            "custom:stream": { "theme": { "src": url, "kind": "youtube" } }
        }})), ..Default::default() }).unwrap();

        let game = remove_downloads(&state, Some(ID), false).unwrap();
        assert_eq!(game.themes.len(), 1);
        assert_eq!(game.removed_files, 1);
        assert!(!orphan.is_file());
        assert!(other.is_file() && shared.is_file());
        let all = remove_downloads(&state, None, false).unwrap();
        assert_eq!(all.themes.len(), 1);
        assert_eq!(all.removed_files, 1);
        assert!(!other.is_file());
        assert!(shared.is_file() && local_music.is_file() && in_bucket_manual.is_file() && arbitrary.is_file());
        assert!(setup_music.is_file());
        let stored = state.user.lock().unwrap();
        let media = stored.settings.aster.as_ref().unwrap().get("gameMedia").unwrap();
        assert!(media[ID].get("theme").is_none());
        assert_eq!(media[ID]["curtain"]["brightness"], 70);
        assert_eq!(media["custom:stream"]["theme"]["src"], url);
        assert!(media["custom:manual"].get("theme").is_some());
    }

    #[test]
    fn deleting_themes_never_touches_soundbites() {
        let dir = Fixture::new();
        let state = dir.state();
        let theme = dir.create("game-themes/custom_fixture/theme-100-0.m4a");
        let bucket = "c".repeat(40);
        let downloaded = dir.create(format!("art/curtain-media/{bucket}/iidb-{}.ogg", "d".repeat(40)));
        let unused = dir.create(format!("art/curtain-media/{bucket}/iidb-{}.wav", "e".repeat(40)));
        save_settings(&state, Settings { aster: Some(json!({"gameMedia": {
            (ID): { "theme": { "src": theme, "downloaded": true },
                "curtain": { "track": { "src": downloaded, "kind": "local", "downloaded": true } } }
        }})), ..Default::default() }).unwrap();
        let removal = remove_downloads(&state, None, false).unwrap();
        assert_eq!((removal.themes.len(), removal.removed_files), (1, 1));
        assert!(!theme.exists());
        assert!(downloaded.is_file() && unused.is_file());
        let stored = state.user.lock().unwrap();
        assert_eq!(stored.settings.aster.as_ref().unwrap()["gameMedia"][ID]["curtain"]["track"]["src"], json!(downloaded));
    }

    #[test]
    fn deleting_soundbites_keeps_themes_imports_and_shared_files() {
        let dir = Fixture::new();
        let state = dir.state();
        let theme = dir.create("game-themes/custom_fixture/theme-100-0.m4a");
        let bucket = "c".repeat(40);
        let downloaded = dir.create(format!("art/curtain-media/{bucket}/iidb-{}.flac", "d".repeat(40)));
        let unused = dir.create(format!("art/curtain-media/{bucket}/iidb-{}.wav", "e".repeat(40)));
        let shared = dir.create(format!("art/curtain-media/{bucket}/iidb-{}.ogg", "f".repeat(40)));
        let imported = dir.create(format!("art/curtain-media/{bucket}/local-{}.mp3", "a".repeat(40)));
        let stray = dir.create(format!("art/curtain-media/{bucket}/notes.mp3"));
        save_settings(&state, Settings { aster: Some(json!({
            "gameMedia": {
                (ID): { "theme": { "src": theme, "downloaded": true },
                    "curtain": { "brightness": 70, "track": { "src": downloaded, "title": "Clip" } } },
                "custom:shared": { "curtain": { "track": { "src": shared, "downloaded": true } } },
                "custom:imported": { "curtain": { "track": { "src": imported } } },
                "custom:theme-as-sound": { "curtain": { "track": { "src": theme } } }
            },
            "interfaceMusic": { "track": { "path": shared } }
        })), ..Default::default() }).unwrap();

        let removal = remove_soundbites(&state).unwrap();
        let mut cleared: Vec<_> = removal.soundbites.iter().map(|sound| sound.game_id.as_str()).collect();
        cleared.sort();
        assert_eq!(cleared, ["custom:fixture", "custom:shared"]);
        assert_eq!((removal.removed_files, removal.failed_files), (2, 0));
        assert!(!downloaded.exists() && !unused.exists());
        assert!(shared.is_file(), "still used as background music");
        assert!(theme.is_file() && imported.is_file() && stray.is_file());
        let stored = state.user.lock().unwrap();
        let media = &stored.settings.aster.as_ref().unwrap()["gameMedia"];
        assert!(media[ID]["curtain"].get("track").is_none());
        assert_eq!(media[ID]["curtain"]["brightness"], 70);
        assert_eq!(media[ID]["theme"]["src"], json!(theme));
        assert_eq!(media["custom:imported"]["curtain"]["track"]["src"], json!(imported));
        assert_eq!(media["custom:theme-as-sound"]["curtain"]["track"]["src"], json!(theme));
        drop(stored);
        let again = remove_soundbites(&state).unwrap();
        assert_eq!((again.soundbites.len(), again.removed_files), (0, 0));
    }

    #[test]
    fn a_soundbite_download_and_removal_cannot_hold_the_storage_together() {
        let download = SOUNDBITE_DOWNLOADS.try_read().unwrap();
        assert!(SOUNDBITE_DOWNLOADS.try_write().is_err());
        drop(download);
        assert!(THEME_DOWNLOADS.try_write().is_ok(), "themes use their own lock");
    }

    #[test]
    fn deleting_a_game_skips_unattributed_files_in_a_colliding_bucket() {
        let dir = Fixture::new();
        let state = dir.state();
        let orphan = dir.create("game-themes/custom_fixture/theme-110.m4a");
        assert_eq!(theme_downloads_dir(state.dir(), "custom_fixture"), theme_downloads_dir(state.dir(), ID));
        assert_eq!(remove_downloads(&state, Some(ID), true).unwrap().removed_files, 0);
        assert!(orphan.is_file());
        assert_eq!(remove_downloads(&state, None, false).unwrap().removed_files, 1);
        assert!(!orphan.is_file());
    }

    #[test]
    fn a_download_and_removal_cannot_hold_the_storage_together() {
        let download = THEME_DOWNLOADS.try_read().unwrap();
        assert!(THEME_DOWNLOADS.try_write().is_err());
        drop(download);
        let removal = THEME_DOWNLOADS.try_write().unwrap();
        assert!(THEME_DOWNLOADS.try_read().is_err());
        drop(removal);
    }

    #[test]
    fn library_removal_commits_during_a_download_and_ignores_queued_settings() {
        let dir = Fixture::new();
        let state = dir.state();
        let theme = dir.create("game-themes/custom_fixture/theme-100-0.m4a");
        let custom = crate::store::CustomGame {
            id: "fixture".into(), name: "Fixture".into(), path: "fixture.exe".into(),
            args: vec![], rom_path: None, emulator_profile: None, target: None,
        };
        state.user.lock().unwrap().custom.push(custom.clone());
        let settings = media(Some(&theme), None, None);
        save_settings(&state, settings.clone()).unwrap();

        let download = THEME_DOWNLOADS.blocking_read();
        let retired = crate::remove_library_entry(&state, ID, "custom:", true).unwrap();
        assert_eq!(retired, vec![theme.clone()]);
        assert!(theme.is_file());
        save_settings(&state, settings.clone()).unwrap();
        assert!(state.user.lock().unwrap().settings.aster.as_ref().unwrap()["gameMedia"].get(ID).is_none());
        drop(download);

        {
            let mut user = state.user.lock().unwrap();
            user.custom.push(custom);
        }
        save_settings(&state, settings).unwrap();
        retire_library_media(&state, &state.user.lock().unwrap(), retired);
        assert!(theme.is_file(), "the game re-added during cleanup still refers to this theme");
    }

    #[test]
    fn saves_before_retiring_only_unshared_managed_art_and_leaves_originals() {
        let dir = Fixture::new();
        let state = dir.state();
        let first = dir.create("art/custom_fixture-cover-100-0.png");
        let replacement = dir.create("art/custom_fixture-cover-101-0.png");
        let original = dir.create("pictures/original.png");
        save_art(&state, ID, "cover", Some(first.to_string_lossy().into_owned()), false).unwrap();
        save_art(&state, "other", "hero", Some(first.to_string_lossy().into_owned()), false).unwrap();
        save_art(&state, ID, "cover", Some(replacement.to_string_lossy().into_owned()), false).unwrap();
        assert!(first.is_file());
        save_art(&state, "other", "hero", None, false).unwrap();
        assert!(!first.exists());
        save_art(&state, ID, "cover", None, false).unwrap();
        assert!(!replacement.exists());
        save_art(&state, ID, "cover", Some(original.to_string_lossy().into_owned()), false).unwrap();
        save_art(&state, ID, "cover", None, false).unwrap();
        assert!(original.is_file());
    }

    #[test]
    fn replaces_audio_and_background_and_keeps_a_sound_shared_with_the_theme() {
        let dir = Fixture::new();
        let state = dir.state();
        let theme = dir.create("game-themes/custom_fixture/theme-100-0.m4a");
        let background = dir.create("art/launch-backgrounds/custom_fixture-100-0.gif");
        let bucket = "b".repeat(40);
        let sound = dir.create(format!("art/curtain-media/{bucket}/local-{}.ogg", "a".repeat(40)));
        let replacement = dir.create("game-themes/custom_fixture/theme-101-0.mp3");
        save_settings(&state, media(Some(&theme), Some(&background), Some(&sound))).unwrap();
        save_settings(&state, media(Some(&replacement), None, Some(&theme))).unwrap();
        assert!(theme.is_file());
        assert!(replacement.is_file());
        assert!(!background.exists());
        assert!(!sound.exists());
        save_settings(&state, media(Some(&replacement), None, None)).unwrap();
        assert!(!theme.exists());
        assert!(save_settings(&state, media(Some(&theme), None, None)).is_err());
        assert!(replacement.is_file());
    }

    #[test]
    fn failed_settings_and_art_saves_keep_the_last_committed_files() {
        let dir = Fixture::new();
        let state = dir.state();
        let theme = dir.create("game-themes/custom_fixture/theme-100-0.m4a");
        let cover = dir.create("art/custom_fixture-cover-100-0.png");
        let staged = dir.create("art/custom_fixture-cover-101-0.png");
        save_settings(&state, media(Some(&theme), None, None)).unwrap();
        save_art(&state, ID, "cover", Some(cover.to_string_lossy().into_owned()), false).unwrap();
        let committed = fs::read(dir.0.join("user.json")).unwrap();
        fs::create_dir(dir.0.join("user.json.tmp")).unwrap();
        assert!(save_settings(&state, Settings::default()).is_err());
        assert!(save_art(&state, ID, "cover", Some(staged.to_string_lossy().into_owned()), true).is_err());
        assert!(theme.is_file() && cover.is_file());
        assert!(!staged.exists());
        assert_eq!(fs::read(dir.0.join("user.json")).unwrap(), committed);
        let user = state.user.lock().unwrap();
        assert_eq!(user.meta[ID].art.cover, [cover.to_string_lossy().into_owned()]);
        assert!(settings_media(&user.settings, state.dir()).contains(&theme));
    }
}
