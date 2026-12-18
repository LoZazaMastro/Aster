//! Album covers for albums without any local artwork (no cover file beside the music and
//! nothing embedded), as Kodi's Universal Album Scraper does: Cover Art Archive through the
//! MusicBrainz release or release group, then TheAudioDB with its public project key.
//! One lookup at a time, MusicBrainz at most once a second (shared limiter in `json`),
//! results and misses kept on disk so a library is never looked up twice.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

use super::{json, metadata as meta};

const EVENT: &str = "aster:music-album-cover";
// v2: 1200 px covers (v1 kept 500 px ones, too small for the full-screen Music Home).
const CACHE_FILE: &str = "music-album-covers-v2.json";
const NEGATIVE_TTL: i64 = 14 * 86_400;
const MAX_IMAGE_BYTES: usize = 6 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 20_000;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct AlbumLookup {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub release: Option<String>,
    pub release_group: Option<String>,
}

impl AlbumLookup {
    fn key(&self) -> String {
        match (&self.release, &self.release_group) {
            (Some(release), _) => format!("release:{release}"),
            (None, Some(group)) => format!("group:{group}"),
            _ => format!("name:{}|{}", meta::artist_key(&self.artist), meta::title_key(&self.title)),
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Entry {
    checked: i64,
    file: Option<String>,
}

#[derive(Default)]
struct State {
    cache: Option<HashMap<String, Entry>>,
    waiting: VecDeque<AlbumLookup>,
    queued: HashSet<String>,
    running: bool,
    directory: PathBuf,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CoverReady {
    album_id: String,
    cover: String,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Default::default)
}

fn cache_path(app: &AppHandle) -> PathBuf {
    app.state::<crate::store::AppState>().dir().join(CACHE_FILE)
}

fn loaded<'a>(state: &'a mut State, app: &AppHandle) -> &'a mut HashMap<String, Entry> {
    state.cache.get_or_insert_with(|| {
        std::fs::read(cache_path(app)).ok().filter(|data| data.len() <= 8 * 1024 * 1024)
            .and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
    })
}

fn save(app: &AppHandle, cache: &HashMap<String, Entry>) {
    let file = cache_path(app);
    if let Ok(data) = serde_json::to_vec(cache) {
        let temporary = file.with_extension("tmp");
        if std::fs::write(&temporary, data).is_ok() { let _ = std::fs::rename(temporary, file); }
    }
}

/// Covers already downloaded in an earlier session, ready for the first paint.
pub(crate) fn known(app: &AppHandle, albums: &[AlbumLookup]) -> HashMap<String, String> {
    let mut state = state().lock().unwrap();
    let cache = loaded(&mut state, app);
    albums.iter().filter_map(|album| {
        let file = cache.get(&album.key())?.file.clone()?;
        Path::new(&file).is_file().then(|| (album.id.clone(), file))
    }).collect()
}

/// Queues the albums that still lack a cover. Covers arrive through `aster:music-album-cover`.
pub(crate) fn enqueue(app: &AppHandle, albums: Vec<AlbumLookup>, directory: &Path) {
    let now = crate::model::now();
    let mut state = state().lock().unwrap();
    state.directory = directory.to_path_buf();
    let cache = loaded(&mut state, app).clone();
    for album in albums {
        if album.title.trim().is_empty() { continue; }
        let key = album.key();
        match cache.get(&key) {
            Some(Entry { file: Some(file), .. }) if Path::new(file).is_file() => continue,
            Some(Entry { file: None, checked }) if now - checked < NEGATIVE_TTL => continue,
            _ => {}
        }
        if state.queued.insert(key) { state.waiting.push_back(album); }
    }
    if state.running || state.waiting.is_empty() { return; }
    state.running = true;
    drop(state);
    let app = app.clone();
    tauri::async_runtime::spawn(async move { work(app).await });
}

async fn work(app: AppHandle) {
    let mut failures = 0;
    let mut dirty = 0;
    loop {
        let (album, directory) = {
            let mut state = state().lock().unwrap();
            let Some(album) = state.waiting.pop_front() else { state.running = false; break; };
            (album, state.directory.clone())
        };
        let key = album.key();
        let found = tokio::time::timeout(Duration::from_secs(30), find(&album, &directory)).await.unwrap_or(Err(()));
        let mut state = state().lock().unwrap();
        state.queued.remove(&key);
        match found {
            Err(()) => {
                failures += 1;
                if failures >= 3 {
                    // Offline or the services are down: try again at the next scan.
                    state.waiting.clear();
                    state.queued.clear();
                    state.running = false;
                    break;
                }
            }
            Ok(file) => {
                failures = 0;
                let cache = loaded(&mut state, &app);
                if cache.len() >= MAX_CACHE_ENTRIES {
                    if let Some(oldest) = cache.iter().filter(|(_, entry)| entry.file.is_none())
                        .min_by_key(|(_, entry)| entry.checked).map(|(key, _)| key.clone()) { cache.remove(&oldest); }
                }
                cache.insert(key, Entry { checked: crate::model::now(), file: file.clone() });
                dirty += 1;
                if dirty >= 8 { save(&app, cache); dirty = 0; }
                if let Some(file) = file {
                    if app.asset_protocol_scope().allow_file(Path::new(&file)).is_ok() {
                        let _ = app.emit_to("main", EVENT, CoverReady { album_id: album.id.clone(), cover: file });
                    }
                }
            }
        }
    }
    if dirty > 0 {
        let mut state = state().lock().unwrap();
        let cache = loaded(&mut state, &app).clone();
        drop(state);
        save(&app, &cache);
    }
}

/// HTTPS only, and redirects only between Cover Art Archive and the Internet Archive.
fn image_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(15))
        .user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (https://github.com/LoZazaMastro)"))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 6 || !permitted_host(attempt.url()) { attempt.stop() } else { attempt.follow() }
        }))
        .build().expect("album cover client"))
}

fn permitted_host(url: &Url) -> bool {
    url.scheme() == "https" && url.port().is_none() && url.username().is_empty() && url.host_str().is_some_and(|host| {
        host == "coverartarchive.org" || host == "archive.org" || host.ends_with(".archive.org")
            || matches!(host, "www.theaudiodb.com" | "theaudiodb.com" | "r2.theaudiodb.com")
    })
}

pub(crate) fn image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) { Some("jpg") }
    else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") { Some("png") }
    else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") { Some("webp") }
    else { None }
}

/// `Ok(None)`: the services answered and have no cover. `Err`: try again later.
async fn download(url: Url) -> Result<Option<Vec<u8>>, ()> {
    if !permitted_host(&url) { return Ok(None); }
    let mut response = image_client().get(url).send().await.map_err(|_| ())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND { return Ok(None); }
    if !response.status().is_success() { return Err(()); }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
        if bytes.len() + chunk.len() > MAX_IMAGE_BYTES { return Ok(None); }
        bytes.extend_from_slice(&chunk);
    }
    Ok(image_extension(&bytes).is_some().then_some(bytes))
}

/// The one release group whose title and artist credit match exactly; none when ambiguous.
pub(crate) fn matched_release_group(data: &Value, title: &str, artist: &str) -> Option<String> {
    let title = meta::title_key(title);
    let artist = meta::artist_key(artist);
    let mut ids = data["release-groups"].as_array()?.iter().filter(|group| {
        group["title"].as_str().is_some_and(|value| meta::title_key(value) == title)
            && group["artist-credit"].as_array().is_some_and(|credit| {
                let joined: String = credit.iter().map(|part| format!("{}{}",
                    part["name"].as_str().unwrap_or(""), part["joinphrase"].as_str().unwrap_or(""))).collect();
                meta::artist_key(&joined) == artist
                    || credit.first().and_then(|part| part["name"].as_str()).is_some_and(|name| meta::artist_key(name) == artist)
            })
    }).filter_map(|group| meta::musicbrainz_id(group["id"].as_str()?));
    let first = ids.next()?;
    ids.all(|other| other == first).then_some(first)
}

fn audiodb_album_thumb(data: &Value, title: &str) -> Option<Url> {
    let title = meta::title_key(title);
    let mut rows = data["album"].as_array()?.iter().filter(|row| row["strAlbum"].as_str().is_some_and(|value| meta::title_key(value) == title));
    let row = rows.next()?;
    if rows.next().is_some() { return None; }
    let mut url = Url::parse(row["strAlbumThumb"].as_str()?.trim()).ok()?;
    if url.scheme() == "http" { url.set_scheme("https").ok()?; }
    // "…/x.jpg/preview" and "…/x.jpg/small" are reduced copies: ask for the full picture.
    let full = url.path().trim_end_matches("/preview").trim_end_matches("/small").trim_end_matches("/medium").to_owned();
    url.set_path(&full);
    (permitted_host(&url) && url.path().starts_with("/images/media/album/")).then_some(url)
}

async fn find(album: &AlbumLookup, directory: &Path) -> Result<Option<String>, ()> {
    // The 1200 px thumbnail first (sharp on a full-screen backdrop), 500 px when the archive
    // has no large one. The original upload can weigh tens of megabytes.
    let mut candidates = Vec::new();
    if let Some(release) = &album.release {
        candidates.push(format!("https://coverartarchive.org/release/{release}/front-1200"));
        candidates.push(format!("https://coverartarchive.org/release/{release}/front-500"));
    }
    let mut group = album.release_group.clone();
    if group.is_none() && album.release.is_none() && !album.artist.trim().is_empty() {
        let quote = |text: &str| text.replace(['"', '\\'], " ").chars().take(160).collect::<String>();
        let mut url = Url::parse("https://musicbrainz.org/ws/2/release-group").map_err(|_| ())?;
        url.query_pairs_mut()
            .append_pair("query", &format!("releasegroup:\"{}\" AND artist:\"{}\"", quote(&album.title), quote(&album.artist)))
            .append_pair("limit", "10").append_pair("fmt", "json");
        group = matched_release_group(&json(url).await?, &album.title, &album.artist);
    }
    if let Some(group) = &group {
        candidates.push(format!("https://coverartarchive.org/release-group/{group}/front-1200"));
        candidates.push(format!("https://coverartarchive.org/release-group/{group}/front-500"));
    }
    let mut bytes = None;
    for candidate in candidates {
        let Ok(url) = Url::parse(&candidate) else { continue; };
        if let Some(found) = download(url).await? { bytes = Some(found); break; }
    }
    if bytes.is_none() && !album.artist.trim().is_empty() && !meta::is_various_artists(&album.artist) {
        let mut url = Url::parse("https://www.theaudiodb.com/api/v1/json/123/searchalbum.php").map_err(|_| ())?;
        url.query_pairs_mut().append_pair("s", &album.artist).append_pair("a", &album.title);
        if let Ok(data) = json(url).await {
            if let Some(thumb) = audiodb_album_thumb(&data, &album.title) { bytes = download(thumb).await.unwrap_or(None); }
        }
    }
    let Some(bytes) = bytes else { return Ok(None); };
    let extension = image_extension(&bytes).ok_or(())?;
    std::fs::create_dir_all(directory).map_err(|_| ())?;
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in album.key().bytes() { hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3); }
    let file = directory.join(format!("online-{hash:016x}.{extension}"));
    let temporary = file.with_extension("download");
    std::fs::write(&temporary, &bytes).map_err(|_| ())?;
    std::fs::rename(&temporary, &file).map_err(|_| ())?;
    Ok(Some(file.to_string_lossy().trim_start_matches(r"\\?\").to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_one_release_group_by_title_and_credit() {
        let id = "9162580e-5df4-32de-80cc-f45a8d8a9b1d";
        let other = "1162580e-5df4-32de-80cc-f45a8d8a9b1d";
        let data = json!({"release-groups": [
            {"id": id, "title": "Abbey Road", "artist-credit": [{"name": "The Beatles", "joinphrase": ""}]},
            {"id": other, "title": "Abbey Road (Remastered)", "artist-credit": [{"name": "The Beatles"}]}
        ]});
        assert_eq!(matched_release_group(&data, "abbey road", "Beatles").as_deref(), Some(id));
        assert!(matched_release_group(&data, "Abbey Road", "The Rolling Stones").is_none());
        let twice = json!({"release-groups": [
            {"id": id, "title": "Greatest Hits", "artist-credit": [{"name": "Queen"}]},
            {"id": other, "title": "Greatest Hits", "artist-credit": [{"name": "Queen"}]}
        ]});
        assert!(matched_release_group(&twice, "Greatest Hits", "Queen").is_none(), "ambiguous titles are skipped");
        let duet = json!({"release-groups": [{"id": id, "title": "Love", "artist-credit": [
            {"name": "Tony Bennett", "joinphrase": " & "}, {"name": "Lady Gaga"}]}]});
        assert!(matched_release_group(&duet, "Love", "Tony Bennett & Lady Gaga").is_some());
    }

    #[test]
    fn only_follows_cover_art_hosts() {
        assert!(permitted_host(&Url::parse("https://coverartarchive.org/release/x/front-500").unwrap()));
        assert!(permitted_host(&Url::parse("https://ia800.us.archive.org/1/items/x.jpg").unwrap()));
        assert!(!permitted_host(&Url::parse("https://archive.org.evil.test/x.jpg").unwrap()));
        assert!(!permitted_host(&Url::parse("http://coverartarchive.org/x").unwrap()));
        let data = json!({"album": [{"strAlbum": "Discovery", "strAlbumThumb": "http://www.theaudiodb.com/images/media/album/thumb/x.jpg"}]});
        assert_eq!(audiodb_album_thumb(&data, "discovery").unwrap().as_str(), "https://www.theaudiodb.com/images/media/album/thumb/x.jpg");
        assert!(audiodb_album_thumb(&data, "Homework").is_none());
        let reduced = json!({"album": [{"strAlbum": "Discovery", "strAlbumThumb": "https://www.theaudiodb.com/images/media/album/thumb/x.jpg/preview"}]});
        assert_eq!(audiodb_album_thumb(&reduced, "Discovery").unwrap().as_str(), "https://www.theaudiodb.com/images/media/album/thumb/x.jpg");
    }

    #[test]
    fn album_keys_prefer_musicbrainz_ids() {
        let album = AlbumLookup { id: "a".into(), title: "The Wall".into(), artist: "Pink Floyd".into(), release: None, release_group: None };
        assert_eq!(album.key(), "name:pink floyd|the wall");
        assert_eq!(AlbumLookup { release_group: Some("g".into()), ..album.clone() }.key(), "group:g");
        assert_eq!(AlbumLookup { release: Some("r".into()), release_group: Some("g".into()), ..album }.key(), "release:r");
    }
}
