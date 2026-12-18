use super::{music_index, normalized_track_path};
use serde::Serialize;
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};
use tauri::{AppHandle, Manager};

const MAX_PLAYLIST_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Serialize)]
pub(crate) struct LocalPlaylist {
    id: String,
    title: String,
    paths: Vec<String>,
}

fn path_key(path: &Path) -> String {
    let path = normalized_track_path(path);
    if cfg!(windows) { path.replace('/', "\\").to_lowercase() } else { path }
}

fn listed_path(directory: &Path, line: &str) -> Option<PathBuf> {
    let value = line.trim().trim_matches('"');
    if value.is_empty() || value.starts_with('#') || value.contains("://") { return None; }
    let path = directory.join(value);
    let path = PathBuf::from(normalized_track_path(&path));
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {},
            Component::ParentDir => { if !resolved.pop() { return None; } },
            _ => resolved.push(component.as_os_str()),
        }
    }
    Some(resolved)
}

fn playlist_text(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    let encoding = encoding_rs::Encoding::for_bom(bytes).map(|(encoding, _)| encoding)
        .unwrap_or_else(|| if std::str::from_utf8(bytes).is_ok() { encoding_rs::UTF_8 } else { encoding_rs::WINDOWS_1252 });
    encoding.decode(bytes).0
}

fn read_playlist(root: &Path, file: &Path, indexed: &HashMap<String, &str>, verified: &mut HashMap<String, bool>) -> Option<LocalPlaylist> {
    let file = file.canonicalize().ok().filter(|path| path.starts_with(root))?;
    let directory = PathBuf::from(normalized_track_path(file.parent()?));
    let mut bytes = Vec::new();
    fs::File::open(&file).ok()?.take(MAX_PLAYLIST_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_PLAYLIST_BYTES { return None; }
    let paths = playlist_text(&bytes).lines().filter_map(|line| {
        let candidate = listed_path(&directory, line)?;
        let key = path_key(&candidate);
        // No path from the playlist is opened. Recheck the indexed file to reject a
        // symlink that now points outside the selected library, including an old index.
        let stored = indexed.get(&key)?;
        let in_folder = verified.entry(key).or_insert_with(|| Path::new(stored).canonicalize().ok()
            .is_some_and(|resolved| resolved.starts_with(root) && path_key(&resolved) == path_key(Path::new(stored))));
        in_folder.then(|| stored.to_string())
    }).collect::<Vec<_>>();
    if paths.is_empty() { return None; }
    Some(LocalPlaylist { id: normalized_track_path(&file), title: file.file_stem()?.to_string_lossy().into_owned(), paths })
}

fn discover(root: &Path, indexed: &HashMap<String, &str>) -> Vec<LocalPlaylist> {
    let mut playlists = Vec::new();
    let mut directories = vec![root.to_path_buf()];
    let mut verified = HashMap::new();
    while let Some(directory) = directories.pop() {
        let Ok(entries) = fs::read_dir(directory) else { continue; };
        for item in entries.flatten() {
            let Ok(kind) = item.file_type() else { continue; };
            let path = item.path();
            let is_playlist = kind.is_file() && path.extension().and_then(|value| value.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("m3u") || ext.eq_ignore_ascii_case("m3u8"));
            if !kind.is_dir() && !is_playlist { continue; }
            let Ok(metadata) = fs::symlink_metadata(&path) else { continue; };
            if crate::replaced_media::reparse_point(&metadata) { continue; }
            if kind.is_dir() { directories.push(path); }
            else if let Some(playlist) = read_playlist(root, &path, indexed, &mut verified) { playlists.push(playlist); }
        }
    }
    playlists.sort_by_cached_key(|playlist| (playlist.title.to_lowercase(), playlist.id.clone()));
    playlists
}

#[tauri::command]
pub(crate) async fn music_playlists(app: AppHandle, folder: String) -> Result<Vec<LocalPlaylist>, String> {
    const UNAVAILABLE: &str = "Could not read local playlists";
    let state = app.state::<crate::store::AppState>();
    let configured = {
        let user = state.user.lock().unwrap();
        let prefs = user.settings.aster.as_ref();
        if let Some(folders) = prefs.and_then(|prefs| prefs.get("musicFolders")).and_then(serde_json::Value::as_array) {
            folders.iter().any(|entry| entry.get("path").and_then(serde_json::Value::as_str) == Some(folder.as_str()))
        } else {
            prefs.and_then(|prefs| prefs.get("musicFolder")).and_then(serde_json::Value::as_str) == Some(folder.as_str())
        }
    };
    if !configured { return Err(UNAVAILABLE.into()); }
    let directory = state.dir().join("music-metadata");
    tauri::async_runtime::spawn_blocking(move || {
        let root = Path::new(&folder).canonicalize().map_err(|_| UNAVAILABLE)?;
        let Some(library) = music_index::saved_library(&root, &directory) else { return Ok(Vec::new()); };
        let indexed = library.tracks.iter().map(|track| (path_key(Path::new(&track.path)), track.path.as_str())).collect();
        Ok(discover(&root, &indexed))
    }).await.map_err(|_| UNAVAILABLE)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_entries_in_order_and_skips_metadata_and_urls() {
        let base = if cfg!(windows) { Path::new(r"C:\Music\Playlists") } else { Path::new("/Music/Playlists") };
        let text = playlist_text(b"\xef\xbb\xbf#EXTM3U\r\n\"../First track.mp3\"\r\n#EXTINF:30,Second\r\nhttps://example.invalid/song.mp3\r\n../Second.mp3\r\n");
        let tracks: Vec<_> = text.lines().filter_map(|line| listed_path(base, line)).collect();
        assert_eq!(tracks, [base.parent().unwrap().join("First track.mp3"), base.parent().unwrap().join("Second.mp3")]);
    }

    #[test]
    fn keeps_indexed_tracks_in_order_and_skips_outside_and_oversized_playlists() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let sandbox = std::env::temp_dir().join(format!("aster-music-playlists-{}-{stamp}", std::process::id()));
        let root = sandbox.join("Music");
        let lists = root.join("Playlists");
        fs::create_dir_all(&lists).unwrap();
        let root = root.canonicalize().unwrap();
        let track = normalized_track_path(&root.join("indexed.mp3"));
        let missing = normalized_track_path(&root.join("missing.mp3"));
        let outside = normalized_track_path(&sandbox.canonicalize().unwrap().join("outside.mp3"));
        for path in [&track, &outside, &normalized_track_path(&root.join("unindexed.mp3"))] { fs::write(path, b"").unwrap(); }
        let repeated = if cfg!(windows) { track.to_uppercase().replace('\\', "/") } else { track.clone() };
        fs::write(lists.join("My playlist.m3u8"), format!("../indexed.mp3\n../unindexed.mp3\n../missing.mp3\n../../outside.mp3\n{repeated}")).unwrap();
        let large = lists.join("Large.m3u");
        fs::write(&large, "../indexed.mp3\n").unwrap();
        fs::OpenOptions::new().write(true).open(large).unwrap().set_len(MAX_PLAYLIST_BYTES + 1).unwrap();
        let indexed = [&track, &missing, &outside].into_iter().map(|path| (path_key(Path::new(path)), path.as_str())).collect();
        let playlists = discover(&root, &indexed);
        fs::remove_dir_all(&sandbox).unwrap();
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].title, "My playlist");
        assert_eq!(playlists[0].paths, [track.clone(), track]);
    }
}
