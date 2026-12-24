use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Url;
use crate::music_portraits::{self, ArtistLookup, PortraitQueue};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
#[cfg(windows)]
use windows::Storage::Streams::{DataReader, IInputStream};

#[path = "music_index.rs"]
mod music_index;
#[path = "music_playlists.rs"]
pub(crate) mod music_playlists;

#[derive(Default)]
pub struct MusicCoverScope {
    paths: Mutex<HashSet<String>>,
    scans: Mutex<HashMap<String, Arc<MusicScanCancel>>>,
    pub(crate) portraits: PortraitQueue,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    title: String,
    path: String,
    artist: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    album_artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    track_number: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disc_number: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disc_total: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disc_subtitle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_seconds: Option<u32>,
    /// Original release year when the tags know it (Kodi's default), else the release year.
    #[serde(skip_serializing_if = "Option::is_none")]
    year: Option<u16>,
    /// Year of this edition when it differs from the original (a reissue or remaster).
    #[serde(skip_serializing_if = "Option::is_none")]
    release_year: Option<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    genres: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    compilation: bool,
    /// Every credited artist, one spelling per artist across the library.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    artists: Vec<String>,
    /// Stable album identity (release MBID, else album artist + title, else folder + title).
    #[serde(skip_serializing_if = "Option::is_none")]
    album_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    album_mbid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_group_mbid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    album_artist_mbid: Option<String>,
    /// Local file: cover beside the music, extracted embedded art or a downloaded cover.
    #[serde(skip_serializing_if = "Option::is_none")]
    cover: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    embedded_cover: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    artist_portrait: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    artist_portrait_source: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    artist_portraits: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    artist_backgrounds: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    artist_mbid: Option<String>,
    /// Beats per minute from the tags (TBPM, BPM, tmpo), for the mascot listening in time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bpm: Option<f32>,
    /// ReplayGain from the tags, in dB: what brings every song to the same loudness (issue #24).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    track_gain: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    album_gain: Option<f32>,
}

/// A ReplayGain tag as taggers write it: "-7.52 dB", "+1.2", "-6,5 dB".
fn parse_gain(value: &str) -> Option<f32> {
    let number: String = value.trim().replace(',', ".").chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.')).collect();
    number.parse::<f32>().ok().filter(|gain| gain.is_finite() && (-30.0..=20.0).contains(gain))
}

/// A BPM tag as written by taggers: "128", "127.96", "128 BPM"; only a plausible tempo.
pub(crate) fn parse_bpm(value: &str) -> Option<f32> {
    let number: String = value.trim().chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
    number.replace(',', ".").parse::<f32>().ok().filter(|bpm| (30.0..=300.0).contains(bpm))
}

#[test]
fn bpm_tags_are_read_only_when_plausible() {
    assert_eq!(parse_bpm("128"), Some(128.0));
    assert_eq!(parse_bpm(" 127,5 BPM"), Some(127.5));
    assert_eq!(parse_bpm("0"), None);
    assert_eq!(parse_bpm("1200"), None);
    assert_eq!(parse_bpm("fast"), None);
}

fn normalized_track_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        path.trim_start_matches(r"\\?\").to_string()
    }
}

/// Year from a date tag; the scanner uses `music_portraits::metadata::year_of` directly.
#[cfg(test)]
fn music_year(value: &str) -> Option<u16> {
    music_portraits::metadata::year_of(value)
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct MusicScanProgress<'a> {
    scan_id: &'a str,
    phase: &'static str,
    checked: usize,
    total: Option<usize>,
    partial: bool,
    unavailable: usize,
}

pub(crate) fn music_scan_progress(app: &AppHandle, scan_id: Option<&str>, phase: &'static str,
    checked: usize, total: Option<usize>, partial: bool, unavailable: usize) {
    if let Some(scan_id) = scan_id {
        let _ = app.emit_to("main", "aster:music-scan-progress", MusicScanProgress { scan_id, phase, checked, total, partial, unavailable });
    }
}

static MUSIC_SCAN: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[tauri::command]
pub async fn music_file(app: AppHandle, path: String) -> Result<Track, String> {
    let track = tauri::async_runtime::spawn_blocking(move || music_index::open_track(Path::new(&path)))
        .await.map_err(|_| "Could not open this track")??;
    app.asset_protocol_scope().allow_file(Path::new(&track.path)).map_err(|_| "Could not open this track")?;
    Ok(track)
}

#[derive(Default)]
struct MusicScanCancel {
    stopped: AtomicBool,
    notify: tokio::sync::Notify,
}

impl MusicScanCancel {
    fn stopped(&self) -> bool { self.stopped.load(Ordering::Acquire) }
    async fn wait(&self) {
        if !self.stopped() { self.notify.notified().await; }
    }
}

struct ScanRegistration<'a> {
    cover: &'a MusicCoverScope,
    id: &'a str,
    cancel: Arc<MusicScanCancel>,
}

impl Drop for ScanRegistration<'_> {
    fn drop(&mut self) { self.cover.scans.lock().unwrap().remove(self.id); }
}

fn valid_music_scan_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

#[tauri::command]
pub(crate) fn cancel_music_scan(app: AppHandle, scan_id: String) -> bool {
    if !valid_music_scan_id(&scan_id) { return false; }
    let covers = app.state::<MusicCoverScope>();
    let active = if let Some(cancel) = covers.scans.lock().unwrap().get(&scan_id) {
        cancel.stopped.store(true, Ordering::Release);
        cancel.notify.notify_one();
        true
    } else { false };
    covers.portraits.cancel_scan(&scan_id) || active
}

// Use the same artist credit for displaying a track and for artwork lookup, including old indexes.
fn normalise_artist_credit(track: &mut Track) {
    let generic = |s: &str| {
        let s = s.trim().to_lowercase();
        s.is_empty() || matches!(s.as_str(), "unknown" | "unknown artist" | "artista sconosciuto")
            || (s.len() <= 3 && s.bytes().all(|b| b.is_ascii_digit()))
    };
    if !generic(&track.artist) { return; }
    for (i, ch) in track.title.char_indices() {
        if !matches!(ch, '-' | '–' | '—') { continue; }
        let name = &track.title[..i];
        let title = &track.title[i + ch.len_utf8()..];
        if name.ends_with(char::is_whitespace) && title.starts_with(char::is_whitespace)
            && !generic(name) && !title.trim().is_empty() {
            track.artist = name.trim().to_owned();
            track.title = title.trim().to_owned();
            return;
        }
    }
    track.artist.clear();
}

#[derive(Clone, Copy, PartialEq)]
enum Reading {
    /// The library as it was saved; the folder is read only when nothing was saved for it.
    Saved,
    /// The folder is read again, because someone asked.
    Rescan,
    /// The folder is listed behind a library already on screen; nothing comes back when it is as it was.
    Check,
}

/// Folders read file by file since Aster started: the check behind the screen has nothing to add to them.
static MUSIC_WALKED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Music folders already opened to the interface in this session.
static MUSIC_FOLDERS_OPEN: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
static MUSIC_FOLDERS_ASKED: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
/// How long a library waits for its folder to answer before it is shown anyway.
const FOLDER_ANSWER: Duration = Duration::from_millis(1500);

/// Issue #24: every track was opened to the interface one by one, and each of those asks the drive
/// where the file really is. With 15000 files on a network drive that was the three minutes behind
/// a loader at every start. The folder is opened once instead, and only when it answers: a drive
/// that is off would otherwise hold every picture of the interface until it gives up.
async fn open_music_folder(app: &AppHandle, root: &Path) {
    if root.as_os_str().is_empty() || MUSIC_FOLDERS_OPEN.lock().unwrap().as_ref().is_some_and(|open| open.contains(root)) { return; }
    // A folder already being asked is not asked twice, nor waited for twice.
    if !MUSIC_FOLDERS_ASKED.lock().unwrap().get_or_insert_with(HashSet::new).insert(root.to_path_buf()) { return; }
    let (scope_app, folder) = (app.clone(), root.to_path_buf());
    let opening = tauri::async_runtime::spawn_blocking(move || {
        let asked = std::time::Instant::now();
        let reachable = std::fs::metadata(&folder).is_ok_and(|info| info.is_dir());
        let open = reachable && scope_app.asset_protocol_scope().allow_directory(&folder, true).is_ok();
        if open { MUSIC_FOLDERS_OPEN.lock().unwrap().get_or_insert_with(HashSet::new).insert(folder.clone()); }
        if let Some(asked) = MUSIC_FOLDERS_ASKED.lock().unwrap().as_mut() { asked.remove(&folder); }
        let line = format!("music: folder answered={reachable}, opened to the interface={open}, {} ms", asked.elapsed().as_millis());
        if open { crate::log::info(&line); } else { crate::log::warn(&line); }
    });
    if tokio::time::timeout(FOLDER_ANSWER, opening).await.is_err() {
        crate::log::warn("music: the folder does not answer yet, the saved library is shown meanwhile");
    }
}

#[tauri::command]
pub async fn music_library(app: AppHandle, folder: String, enrich_artists: Option<bool>, scan_id: Option<String>, retry_missing: Option<bool>, rescan: Option<bool>, missing_only: Option<bool>) -> Result<Vec<Track>, String> {
    // The folders are walked only when asked (`rescan`: the refresh in Settings, a retry, the
    // setup) or when this folder has no saved library yet; otherwise the saved one is read.
    let reading = if rescan.unwrap_or(false) { Reading::Rescan } else { Reading::Saved };
    Ok(read_music_library(app, folder, enrich_artists, scan_id, retry_missing, reading, missing_only).await?.unwrap_or_default())
}

/// What the Music tab asks once the saved library is on screen: the folder is listed again and only
/// new or changed files are read. `None` when nothing changed; the saved library stays as it is.
#[tauri::command]
pub async fn music_library_check(app: AppHandle, folder: String, scan_id: Option<String>) -> Result<Option<Vec<Track>>, String> {
    read_music_library(app, folder, None, scan_id, None, Reading::Check, None).await
}

async fn read_music_library(app: AppHandle, folder: String, enrich_artists: Option<bool>, scan_id: Option<String>, retry_missing: Option<bool>, reading: Reading, missing_only: Option<bool>) -> Result<Option<Vec<Track>>, String> {
    let scan_id = scan_id.filter(|id| valid_music_scan_id(id));
    let covers = app.state::<MusicCoverScope>();
    let registration = if let Some(id) = scan_id.as_deref() {
        let mut scans = covers.scans.lock().unwrap();
        if scans.contains_key(id) { return Err("Music scan already running".into()); }
        let cancel = Arc::new(MusicScanCancel::default());
        scans.insert(id.to_owned(), cancel.clone());
        Some(ScanRegistration { cover: covers.inner(), id, cancel })
    } else { None };
    let directory = app.state::<crate::store::AppState>().dir().join("music-metadata");
    let asked = std::time::Instant::now();
    // The saved library is read before the turn for the folders is waited for: a folder being read
    // for minutes (this one or another) must not keep what is already known off the screen.
    let saved = if reading == Reading::Saved {
        let (folder, directory) = (folder.clone(), directory.clone());
        tauri::async_runtime::spawn_blocking(move || music_index::saved_library(Path::new(&folder), &directory))
            .await.map_err(|e| e.to_string())?
    } else { None };
    let _queue = if saved.is_some() { None } else {
        Some(if let Some(registration) = &registration {
            tokio::select! {
                _ = registration.cancel.wait() => return Err("Music scan cancelled".into()),
                permit = MUSIC_SCAN.acquire() => permit,
            }
        } else { MUSIC_SCAN.acquire().await }.map_err(|_| "Music folder unavailable")?)
    };
    let cancel = registration.as_ref().map(|registration| registration.cancel.clone());
    let scan_cancel = cancel.clone();
    let cancelled = || cancel.as_ref().is_some_and(|cancel| cancel.stopped());
    let progress_app = app.clone();
    let progress_id = scan_id.clone();
    let walked_folder = folder.clone();
    let check_directory = directory.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        if let Some(saved) = saved {
            crate::log::info(&format!("music: library read from the kept copy, {} tracks, {} ms", saved.tracks.len(), asked.elapsed().as_millis()));
            return Ok(Some((saved, false)));
        }
        let walked = MUSIC_WALKED.lock().unwrap().as_ref().is_some_and(|walked| walked.contains(&folder));
        if reading == Reading::Check && walked { return Ok(None); }
        if reading == Reading::Saved { crate::log::info("music: no kept library for this folder, its files are read"); }
        // Andrea, 22 Dec: a library being read shows in the activity menu, whoever asked for it.
        let activity = |phase: &str, checked: usize, total: Option<usize>| {
            let _ = progress_app.emit_to("main", "aster:music-reading", serde_json::json!({ "phase": phase, "checked": checked, "total": total }));
        };
        let progress = |phase: &'static str, checked: usize, total: Option<usize>, partial: bool| {
            music_scan_progress(&progress_app, progress_id.as_deref(), phase, checked, total, partial, 0);
            activity(phase, checked, total);
        };
        let stopped = || scan_cancel.as_ref().is_some_and(|cancel| cancel.stopped());
        let scan = if reading == Reading::Check {
            music_index::check_tracks(Path::new(&folder), &directory, progress, stopped)
        } else {
            music_index::scan_tracks_until_cancelled(Path::new(&folder), Some(&directory), progress, stopped).map(Some)
        };
        activity("done", 0, None);
        if scan.is_ok() { MUSIC_WALKED.lock().unwrap().get_or_insert_with(HashSet::new).insert(folder); }
        scan.map(|scan| scan.map(|scan| (scan, true)))
    }).await.map_err(|e| e.to_string())??;
    let Some((mut result, read_now)) = result else {
        // Nothing changed, and the folder has just answered: its files can be played and shown.
        let root = tauri::async_runtime::spawn_blocking(move || music_index::remembered_root(&check_directory, Path::new(&walked_folder)))
            .await.ok().flatten();
        if let Some(root) = root { open_music_folder(&app, &root).await; }
        return Ok(None);
    };
    // Andrea, 22 Dec: the pictures of the artists come with the import itself, with no option to switch on
    // and no button to press; a library only read back from its kept copy asks for nothing.
    let enrich_artists = Some(read_now || enrich_artists.unwrap_or(false));
    if cancelled() { return Err("Music scan cancelled".into()); }
    let mut tracks = std::mem::take(&mut result.tracks);
    let mut partial = result.partial;
    // The library is made ready for the screen: still work, still said (issue #22).
    music_scan_progress(&app, scan_id.as_deref(), "library", 0, None, partial, 0);
    let preparing = std::time::Instant::now();
    let root = std::mem::take(&mut result.root);
    open_music_folder(&app, &root).await;
    let scope = app.asset_protocol_scope();
    // Whatever is in the music folder came with the folder; what is kept elsewhere (covers taken
    // out of the tags, downloaded pictures) is opened file by file, each file once.
    let mut opened: HashMap<String, bool> = HashMap::new();
    let mut readable = |path: &str| (!root.as_os_str().is_empty() && Path::new(path).starts_with(&root))
        || *opened.entry(path.to_owned()).or_insert_with(|| scope.allow_file(Path::new(path)).is_ok());
    tracks.retain(|track| {
        let allowed = readable(&track.path);
        partial |= !allowed;
        allowed
    });
    covers.paths.lock().unwrap().extend(tracks.iter().map(|track| track.path.clone()));
    // Local artwork (covers beside the music, extracted embedded art, artist folders).
    for track in &mut tracks {
        if track.cover.as_ref().is_some_and(|cover| !readable(cover)) { track.cover = None; }
        track.artist_portraits.retain(|_, image| readable(image.as_str()));
        track.artist_backgrounds.retain(|_, image| readable(image.as_str()));
    }
    // Album covers downloaded in an earlier session are ready for the first paint.
    let known = music_portraits::album_art::known(&app, &result.missing_covers);
    if !known.is_empty() {
        for track in &mut tracks {
            let Some(cover) = track.album_id.as_ref().and_then(|id| known.get(id)) else { continue; };
            if track.cover.is_none() && readable(cover) { track.cover = Some(cover.clone()); }
        }
        result.missing_covers.retain(|album| !known.contains_key(&album.id));
    }
    let local_artists: HashMap<String, (bool, bool)> = result.artists.iter().map(|artist| (artist.name.clone(),
        (artist.portrait.is_some(), artist.background.is_some()))).collect();
    music_portraits::remember_local_artists(&result.artists);
    let mut artists = std::collections::BTreeMap::<String, Option<ArtistLookup>>::new();
    for track in &mut tracks {
        if cancelled() { return Err("Music scan cancelled".into()); }
        let names: Vec<_> = track.artists.iter().map(|name| name.trim()).filter(|name| !name.is_empty())
            .filter(|name| local_artists.get(*name).is_none_or(|(portrait, background)| !(*portrait && *background))).collect();
        let solo = track.artists.len() == 1;
        for name in names {
            let identity = ArtistLookup { name: name.to_owned(), mbid: if solo { track.artist_mbid.clone() } else { None },
                track: Some(track.title.clone()) };
            let first = artists.entry(name.to_owned()).or_insert_with(|| Some(identity.clone()));
            if let Some(known) = first {
                match (&known.mbid, &identity.mbid) {
                    (Some(left), Some(right)) if left != right => *first = None,
                    (None, Some(_)) => known.mbid = identity.mbid,
                    _ => {}
                }
            }
        }
    }
    let mut cached = std::collections::HashMap::new();
    for artist in artists.values().flatten() {
        if let Some(portrait) = covers.portraits.cached(&app, artist) {
            cached.insert(artist.name.as_str(), portrait.for_display(&app));
        }
    }
    for track in &mut tracks {
        for name in &track.artists {
            if let Some(art) = cached.get(name.as_str()) {
                // A picture beside the music wins over one found online.
                if let Some(p) = &art.portrait { track.artist_portraits.entry(name.clone()).or_insert_with(|| p.url.clone()); }
                if let Some(bg) = &art.background { track.artist_backgrounds.entry(name.clone()).or_insert_with(|| bg.clone()); }
            }
        }
        if let Some(first) = track.artists.first() {
            if let Some(local) = track.artist_portraits.get(first).filter(|image| !image.starts_with("https://")) {
                track.artist_portrait = Some(local.clone());
            } else if let Some(portrait) = cached.get(first.as_str()).and_then(|art| art.portrait.as_ref()) {
                track.artist_portrait = Some(portrait.url.clone());
                track.artist_portrait_source = Some(portrait.source.clone());
            }
        }
    }
    crate::log::info(&format!("music: library made ready for the screen in {} ms, {} artists", preparing.elapsed().as_millis(), artists.len()));
    if enrich_artists.unwrap_or(false) {
        let missing_only = missing_only.unwrap_or(false);
        let requests = if missing_only {
            // The cache already filters invalid URLs. A local image can complete a cached pair.
            artists.values().flatten().filter(|artist| {
                let (portrait, background) = local_artists.get(&artist.name).copied().unwrap_or_default();
                let online = cached.get(artist.name.as_str());
                !(portrait || online.is_some_and(|item| item.portrait.as_ref().is_some_and(|p| !p.url.starts_with("https://"))))
                    || !(background || online.is_some_and(|item| item.background.as_ref().is_some_and(|url| !url.starts_with("https://"))))
            }).cloned().collect()
        } else {
            drop(cached);
            let cache = app.state::<crate::store::AppState>().dir().join("music-metadata");
            music_portraits::album_art::enqueue(&app, result.missing_covers, &music_index::cover_directory(&cache));
            artists.into_values().flatten().collect()
        };
        music_portraits::enqueue(&app, requests, scan_id.clone(), partial, retry_missing.unwrap_or(false), missing_only, cancelled);
    } else {
        music_scan_progress(&app, scan_id.as_deref(), if partial { "partial" } else { "ready" },
            tracks.len(), Some(tracks.len()), partial, 0);
    }
    crate::log::info(&format!("music: library ready, {} tracks, {} ms in all, artist pictures asked={}",
        tracks.len(), asked.elapsed().as_millis(), enrich_artists.unwrap_or(false)));
    Ok(Some(tracks))
}

const COVER_TIMEOUT: Duration = Duration::from_millis(1500);
const MAX_COVER_BYTES: u64 = 2 * 1024 * 1024;
static MUSIC_COVER_JOBS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn cover_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() as u64 > MAX_COVER_BYTES { return None; }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        None
    }
}

fn encode_cover(bytes: &[u8], mime: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine};
    format!("data:{mime};base64,{}", STANDARD.encode(bytes))
}

#[cfg(windows)]
fn cover_reader(size: u64, input: windows::core::Result<IInputStream>) -> Option<(DataReader, u32)> {
    if !(1..=MAX_COVER_BYTES).contains(&size) { return None; }
    Some((DataReader::CreateDataReader(&input.ok()?).ok()?, size as u32))
}

#[cfg(windows)]
async fn read_cover((reader, size): (DataReader, u32)) -> Option<String> {
    if reader.LoadAsync(size).ok()?.await.ok()? != size { return None; }
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    Some(encode_cover(&bytes, cover_mime(&bytes)?))
}

fn local_music_cover(path: &str) -> Option<String> {
    use lofty::config::{apply_global_options, GlobalOptions, ParseOptions};
    use lofty::file::TaggedFileExt;
    use lofty::picture::PictureType;
    use lofty::probe::Probe;

    let canonical = Path::new(path).canonicalize().ok()?;
    if normalized_track_path(&canonical) != path { return None; }
    apply_global_options(GlobalOptions::new().allocation_limit(8 * 1024 * 1024));
    let track = Probe::open(&canonical).ok().and_then(|probe| probe.options(ParseOptions::new().read_properties(false)).read().ok());
    if let Some(track) = track {
        let picture = track.tags().iter().flat_map(|tag| tag.pictures())
            .filter(|picture| matches!(picture.pic_type(), PictureType::CoverFront | PictureType::Other))
            .filter_map(|picture| cover_mime(picture.data()).map(|mime| (picture, mime)))
            .max_by_key(|(picture, _)| picture.pic_type() == PictureType::CoverFront);
        if let Some((picture, mime)) = picture { return Some(encode_cover(picture.data(), mime)); }
    }
    let folder = canonical.parent()?;
    ["cover.jpg", "cover.jpeg", "cover.png", "cover.webp", "folder.jpg", "folder.png", "front.jpg", "front.png"]
        .into_iter().find_map(|name| local_cover_file(folder, name))
}

fn local_cover_file(folder: &Path, name: &str) -> Option<String> {
    use std::io::Read;
    let file = folder.join(name).canonicalize().ok()?;
    if file.parent()? != folder { return None; }
    let reader = std::fs::File::open(file).ok()?;
    if !reader.metadata().ok()?.is_file() { return None; }
    let mut bytes = Vec::new();
    reader.take(MAX_COVER_BYTES + 1).read_to_end(&mut bytes).ok()?;
    Some(encode_cover(&bytes, cover_mime(&bytes)?))
}

#[tauri::command]
pub async fn music_cover(app: AppHandle, path: String) -> Option<String> {
    if !app.state::<MusicCoverScope>().paths.lock().unwrap().contains(&path) { return None; }
    tokio::time::timeout(COVER_TIMEOUT, async move {
        let permit = MUSIC_COVER_JOBS.acquire().await.ok()?;
        tauri::async_runtime::spawn_blocking(move || {
            let _permit = permit;
            local_music_cover(&path)
        }).await.ok()?
    }).await.ok().flatten()
}

const MAX_LYRICS_BYTES: u64 = 512 * 1024;

/// Reads `song.lrc` beside `song.mp3`. Only a regular file in the track's own folder is read.
fn local_music_lyrics(path: &str) -> Option<String> {
    use std::io::Read;
    let canonical = Path::new(path).canonicalize().ok()?;
    if normalized_track_path(&canonical) != path { return None; }
    let folder = canonical.parent()?;
    let mut name = canonical.file_stem()?.to_os_string();
    name.push(".lrc");
    let file = folder.join(name).canonicalize().ok()?;
    if file.parent()? != folder { return None; }
    let reader = std::fs::File::open(file).ok()?;
    if !reader.metadata().ok()?.is_file() { return None; }
    let mut bytes = Vec::new();
    reader.take(MAX_LYRICS_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_LYRICS_BYTES { return None; }
    let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).into_owned();
    (!text.trim().is_empty()).then_some(text)
}

/// Sidecar lyrics for a track from a scanned library; read-only and limited in size.
#[tauri::command]
pub async fn music_lyrics(app: AppHandle, path: String) -> Option<String> {
    if !app.state::<MusicCoverScope>().paths.lock().unwrap().contains(&path) { return None; }
    tauri::async_runtime::spawn_blocking(move || local_music_lyrics(&path)).await.ok().flatten()
}

fn https_url(value: &str) -> Result<Url, String> {
    let url = Url::parse(value).map_err(|_| "Use a valid HTTPS URL")?;
    if url.scheme() != "https" || url.host().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err("Use a valid HTTPS URL".into());
    }
    Ok(url)
}

fn http() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .https_only(true)
        .user_agent("Aster/0.1 (Windows game launcher)")
        .redirect(reqwest::redirect::Policy::limited(4))
        .build().expect("HTTPS client"))
}

#[derive(Serialize)]
pub struct PublicDocument {
    url: String,
    text: String,
}

async fn public_document(url: Url) -> Result<PublicDocument, String> {
    let mut response = http().get(url).send().await.map_err(|_| "Could not reach the service")?
        .error_for_status().map_err(|_| "The service returned an error")?;
    let url = response.url().to_string();
    let content_type = response.headers().get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok()).unwrap_or_default().to_owned();
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "The service response was interrupted")? {
        if data.len() + chunk.len() > 2 * 1024 * 1024 { return Err("The response is too large".into()); }
        data.extend_from_slice(&chunk);
    }
    Ok(PublicDocument { url, text: decode_text(&data, &content_type) })
}

async fn public_text(url: Url) -> Result<String, String> {
    public_document(url).await.map(|document| document.text)
}

/// Pages and feeds in ISO-8859-1 or Windows-1252 (Corriere della Sera, older RSS) would show «�» for every
/// accented letter if read as UTF-8: honour the BOM, the HTTP charset, then <meta charset> / <?xml encoding?>.
fn decode_text(data: &[u8], content_type: &str) -> String {
    let label_in = |text: &str, key: &str| -> Option<String> {
        let lower = text.to_ascii_lowercase();
        let start = lower.find(key)? + key.len();
        let rest = lower[start..].trim_start_matches(|c: char| c == '"' || c == '\'' || c.is_whitespace());
        let label: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
        (!label.is_empty()).then_some(label)
    };
    let head = String::from_utf8_lossy(&data[..data.len().min(4096)]);
    let encoding = encoding_rs::Encoding::for_bom(data).map(|(encoding, _)| encoding)
        .or_else(|| label_in(content_type, "charset=").and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes())))
        .or_else(|| label_in(&head, "charset=").and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes())))
        .or_else(|| label_in(&head, "encoding=").and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes())))
        .unwrap_or(encoding_rs::UTF_8);
    if encoding == encoding_rs::UTF_8 { return String::from_utf8_lossy(data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data)).into_owned(); }
    encoding.decode(data).0.into_owned()
}


#[derive(Serialize)]
pub struct DownloadedTheme {
    path: String,
    folder: String,
    title: String,
}

impl DownloadedTheme {
    pub(crate) fn discard(self) { let _ = std::fs::remove_file(self.path); }
}

fn audio_extension(bytes: &[u8], mime: &str) -> Option<&'static str> {
    if bytes.starts_with(b"ID3") || bytes.first() == Some(&0xff) && bytes.get(1).is_some_and(|b| b & 0xe0 == 0xe0) {
        return Some(if mime == "audio/aac" { "aac" } else { "mp3" });
    }
    if bytes.starts_with(b"fLaC") { return Some("flac"); }
    if bytes.starts_with(&[0x1a,0x45,0xdf,0xa3]) && mime == "audio/webm" { return Some("webm"); }
    if bytes.starts_with(b"OggS") { return Some("ogg"); }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") { return Some("wav"); }
    if bytes.get(4..8) == Some(b"ftyp") && matches!(mime, "audio/mp4" | "audio/x-m4a") { return Some("m4a"); }
    // Only reachable for the embedded player's file, which theme_transfer admits on request.
    if bytes.get(4..8) == Some(b"ftyp") && mime == "video/mp4" { return Some("mp4"); }
    None
}

/// Keep only the sound of the embedded player's MP4: its AAC track is copied as it is, without re-encoding.
#[cfg(windows)]
async fn keep_audio_only(app: &AppHandle, video: &Path) -> Result<PathBuf, String> {
    const FAILED: &str = "Could not download the audio";
    let ffmpeg = crate::cinema_transcode::ffmpeg(app).ok_or(FAILED)?;
    let audio = video.with_extension("m4a");
    let mut command = tokio::process::Command::new(ffmpeg);
    command.creation_flags(0x08000000)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .args(["-nostdin", "-v", "error", "-y", "-i"]).arg(video)
        .args(["-map", "0:a:0", "-vn", "-c:a", "copy", "-movflags", "+faststart", "-f", "ipod"]).arg(&audio);
    let finished = tokio::time::timeout(std::time::Duration::from_secs(60), command.status()).await;
    let _ = std::fs::remove_file(video);
    let ok = matches!(finished, Ok(Ok(status)) if status.success())
        && std::fs::metadata(&audio).is_ok_and(|file| file.len() > 0);
    if !ok {
        let _ = std::fs::remove_file(&audio);
        return Err(FAILED.into());
    }
    Ok(audio)
}

#[cfg(not(windows))]
async fn keep_audio_only(_app: &AppHandle, video: &Path) -> Result<PathBuf, String> {
    let _ = std::fs::remove_file(video);
    Err("Could not download the audio".into())
}

#[path = "theme_transfer.rs"]
mod theme_transfer;
#[cfg(test)]
use theme_transfer::read_theme_body;

pub(crate) async fn save_downloaded_theme(app: AppHandle, url: Url, game_id: String, title: String, request_id: Option<&str>, user_agent: Option<&str>, with_video: bool) -> Result<DownloadedTheme, String> {

    let request = theme_transfer::youtube_theme_request(url, user_agent)?;
    let folder = crate::replaced_media::theme_downloads_dir(app.state::<crate::store::AppState>().dir(), &game_id)
        .ok_or("Game not found")?;
    let title = title.trim();
    let title = if title.is_empty() { "Theme".into() } else {
        title.chars().filter(|ch| !ch.is_control()).take(150).collect()
    };
    let started = std::time::Instant::now();
    let mut path = theme_transfer::read_ranged_theme_body(request, &folder, with_video, |received, total, phase| {
        if let Some(request_id) = request_id {
            let _ = app.emit_to("main", "aster:theme-download-progress", serde_json::json!({
                "requestId": request_id, "received": received, "total": total, "phase": phase,
                "elapsedMs": started.elapsed().as_millis()
            }));
        }
    }).await?;
    if path.extension().is_some_and(|extension| extension == "mp4") {
        path = keep_audio_only(&app, &path).await?;
    }
    if app.asset_protocol_scope().allow_file(&path).is_err() {
        let _ = std::fs::remove_file(&path);
        return Err("Could not open the downloaded audio".into());
    }
    Ok(DownloadedTheme { path: folder_path(&path), folder: folder_path(&folder), title })
}

fn folder_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[tauri::command]
pub async fn aster_public_data(url: String) -> Result<String, String> {
    public_text(https_url(&url)?).await
}

#[tauri::command]
pub async fn aster_public_document(url: String) -> Result<PublicDocument, String> {
    public_document(https_url(&url)?).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Weather {
    place: String,
    unit: &'static str,
    current: serde_json::Value,
    hourly: serde_json::Value,
    daily: serde_json::Value,
    zone: String,
    wind_unit: &'static str,
    precipitation_unit: &'static str,
    pressure_unit: &'static str,
    visibility_unit: &'static str,
    retrieved_at: i64,
}

#[tauri::command]
pub async fn aster_weather(city: String, language: String, imperial: bool) -> Result<Weather, String> {
    let mut location = "https://geocoding-api.open-meteo.com/v1/search".parse::<Url>().unwrap();
    location.query_pairs_mut().append_pair("name", city.trim()).append_pair("count", "1").append_pair("language", &language);
    let (latitude, longitude, place) = if let Some((lat, lon)) = city.split_once(',').and_then(|(a, b)| {
        let (a, b) = (a.trim().parse::<f64>().ok()?, b.trim().parse::<f64>().ok()?);
        ((-90.0..=90.0).contains(&a) && (-180.0..=180.0).contains(&b)).then_some((a, b))
    }) {
        (lat, lon, city.trim().to_string())
    } else {
        let found: serde_json::Value = serde_json::from_str(&public_text(location).await?).map_err(|_| "Invalid weather response")?;
        let first = &found["results"][0];
        let lat = first["latitude"].as_f64().ok_or("Location not found")?;
        let lon = first["longitude"].as_f64().ok_or("Location not found")?;
        let place = [first["name"].as_str(), first["country"].as_str()].into_iter().flatten().collect::<Vec<_>>().join(", ");
        (lat, lon, place)
    };
    let mut url = "https://api.open-meteo.com/v1/forecast".parse::<Url>().unwrap();
    let unit = if imperial { "fahrenheit" } else { "celsius" };
    let wind = if imperial { "mph" } else { "kmh" };
    let precipitation = if imperial { "inch" } else { "mm" };
    url.query_pairs_mut()
        .append_pair("latitude", &latitude.to_string()).append_pair("longitude", &longitude.to_string())
        .append_pair("current", "temperature_2m,weather_code,apparent_temperature,relative_humidity_2m,wind_speed_10m,wind_gusts_10m,wind_direction_10m,visibility,precipitation,pressure_msl,is_day")
        .append_pair("hourly", "temperature_2m,weather_code,precipitation_probability,is_day")
        .append_pair("daily", "temperature_2m_max,temperature_2m_min,weather_code,precipitation_probability_max,sunrise,sunset,uv_index_max")
        .append_pair("forecast_days", "5").append_pair("timezone", "auto")
        .append_pair("temperature_unit", unit).append_pair("wind_speed_unit", wind)
        .append_pair("precipitation_unit", precipitation);
    let forecast: serde_json::Value = serde_json::from_str(&public_text(url).await?).map_err(|_| "Invalid weather response")?;
    Ok(Weather {
        place, unit: if imperial { "°F" } else { "°C" },
        current: forecast["current"].clone(), hourly: forecast["hourly"].clone(), daily: forecast["daily"].clone(),
        zone: forecast["timezone"].as_str().unwrap_or("UTC").to_string(),
        wind_unit: if imperial { "mph" } else { "km/h" },
        precipitation_unit: if imperial { "in" } else { "mm" },
        pressure_unit: "hPa",
        visibility_unit: if imperial { "ft" } else { "m" },
        retrieved_at: crate::model::now(),
    })
}

#[derive(Default, Serialize)]
pub struct MediaSession {
    app: String,
    title: String,
    artist: String,
    playing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    cover: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    album: Option<String>,
}

#[cfg(windows)]
async fn media_cover(
    props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Option<String> {
    let request = props.Thumbnail().ok()?.OpenReadAsync().ok()?;
    let reader = {
        let stream = request.await.ok()?;
        cover_reader(stream.Size().ok()?, stream.GetInputStreamAt(0))?
    };
    read_cover(reader).await
}

#[cfg(windows)]
async fn media(action: Option<String>, include_cover: bool, provider: Option<String>) -> Result<MediaSession, String> {
    use windows::Media::Control::{GlobalSystemMediaTransportControlsSessionManager as Manager, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status};
    let stringify = |error: windows::core::Error| error.to_string();
    let manager = Manager::RequestAsync().map_err(stringify)?.await.map_err(stringify)?;
    let session = match provider.as_deref() {
        None => manager.GetCurrentSession().ok(),
        Some("spotify") => {
            let from_spotify = |session: &windows::Media::Control::GlobalSystemMediaTransportControlsSession| {
                session.SourceAppUserModelId().ok().is_some_and(|app| {
                    let app = app.to_string().to_ascii_lowercase();
                    let executable = app.rsplit(['/', '\\']).next().unwrap_or(&app);
                    matches!(executable, "spotify" | "spotify.exe") || app.starts_with("spotifyab.spotifymusic_")
                })
            };
            let current = manager.GetCurrentSession().ok().filter(from_spotify);
            current.or_else(|| {
                let sessions = manager.GetSessions().ok()?;
                (0..sessions.Size().ok()?).filter_map(|index| sessions.GetAt(index).ok()).find(from_spotify)
            })
        }
        _ => return Err("Unknown music provider".into()),
    };
    let Some(session) = session else { return Ok(MediaSession::default()); };
    let app = session.SourceAppUserModelId().map(|value| value.to_string()).unwrap_or_default();
    let props = session.TryGetMediaPropertiesAsync().map_err(stringify)?.await.map_err(stringify)?;
    let title = props.Title().map(|value| value.to_string()).unwrap_or_default();
    let artist = props.Artist().map(|value| value.to_string()).unwrap_or_default();
    let source = app.to_ascii_lowercase();
    let executable = source.rsplit(['/', '\\']).next().unwrap_or(&source);
    // Spotify played by its web player in Aster's hidden page is Aster's own music, shown by its own player.
    if executable == "aster.exe" || source.starts_with("aster.")
        || (executable == "msedgewebview2.exe" && crate::spotify_web::player_active())
        || (artist.trim().is_empty() && title.trim().eq_ignore_ascii_case("aster")) {
        return Ok(MediaSession::default());
    }
    match action.as_deref() {
        Some("toggle") => { session.TryTogglePlayPauseAsync().map_err(stringify)?.await.map_err(stringify)?; }
        Some("next") => { session.TrySkipNextAsync().map_err(stringify)?.await.map_err(stringify)?; }
        Some("previous") => { session.TrySkipPreviousAsync().map_err(stringify)?.await.map_err(stringify)?; }
        _ => {}
    }
    let props = if action.is_some() {
        session.TryGetMediaPropertiesAsync().map_err(stringify)?.await.map_err(stringify)?
    } else { props };
    let status = session.GetPlaybackInfo().and_then(|info| info.PlaybackStatus()).ok();
    let cover = if include_cover {
        tokio::time::timeout(COVER_TIMEOUT, media_cover(&props)).await.ok().flatten()
    } else {
        None
    };
    Ok(MediaSession {
        app,
        title: props.Title().map(|x| x.to_string()).unwrap_or(title),
        artist: props.Artist().map(|x| x.to_string()).unwrap_or(artist),
        album: props.AlbumTitle().ok().map(|value| value.to_string()).filter(|value| !value.trim().is_empty()),
        playing: status == Some(Status::Playing),
        cover,
    })
}

/// Whether any program other than Aster is playing through Windows' media controls (Spotify's desktop app,
/// a browser, a video player). Aster's own sound must never start over it: a Cinema trailer did.
#[tauri::command]
pub async fn other_media_playing() -> bool {
    #[cfg(windows)]
    {
        use windows::Media::Control::{GlobalSystemMediaTransportControlsSessionManager as Manager, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status};
        let Ok(request) = Manager::RequestAsync() else { return false };
        let Ok(manager) = request.await else { return false };
        let (other, webview) = {
            let Ok(sessions) = manager.GetSessions() else { return false };
            let count = sessions.Size().unwrap_or(0);
            let mut webview = false;
            let other = (0..count).filter_map(|index| sessions.GetAt(index).ok()).any(|session| {
                let source = session.SourceAppUserModelId().map(|value| value.to_string().to_ascii_lowercase()).unwrap_or_default();
                let executable = source.rsplit(['/', '\\']).next().unwrap_or(&source);
                let playing = session.GetPlaybackInfo().and_then(|info| info.PlaybackStatus()).ok() == Some(Status::Playing);
                if playing && executable == "msedgewebview2.exe" { webview = true; }
                // Aster's own sessions (its music, a trailer, the interface soundtrack), as aster_media_session tells them.
                let aster = executable == "aster.exe" || source.starts_with("aster.") || executable == "msedgewebview2.exe";
                !aster && playing
            });
            (other, webview)
        };
        if other { return true; }
        // Every program built on WebView2 shows up here as msedgewebview2.exe, Aster included. Such a
        // session belongs to somebody else only when another program's WebView2 is making sound and
        // Aster's own is not.
        webview && tauri::async_runtime::spawn_blocking(crate::audio_devices::foreign_webview_audio)
            .await.ok().flatten() == Some(true)
    }
    #[cfg(not(windows))]
    { false }
}

#[tauri::command]
pub async fn aster_media_session(action: Option<String>, include_cover: Option<bool>, provider: Option<String>) -> Result<MediaSession, String> {
    #[cfg(windows)]
    { media(action, include_cover.unwrap_or(false), provider).await }
    #[cfg(not(windows))]
    { let _ = (action, include_cover, provider); Ok(MediaSession::default()) }
}

#[tauri::command]
pub async fn open_aster_connect(app: AppHandle) -> Result<(), String> {
    #[cfg(windows)]
    if crate::launcher::open_external_window(app.clone(), "spotify:".into()).await.is_ok() { return Ok(()); }
    crate::launcher::open_external_window(app, "https://open.spotify.com/".into()).await
}
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn theme_http_body_reports_transferred_bytes_with_and_without_a_total() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        const FIRST: &[u8] = b"OggS-fixture";
        const SECOND: &[u8] = b"-second";
        let expected = [FIRST, SECOND].concat();
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(6)).build().unwrap();
        for total in [Some(expected.len() as u64), None] {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let address = listener.local_addr().unwrap();
            let (seen, mut progress) = tokio::sync::mpsc::unbounded_channel();
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(socket.read_u8().await.unwrap());
                    assert!(request.len() < 8192);
                }
                let length = total.map(|n| format!("Content-Length: {n}\r\n")).unwrap_or_default();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: audio/ogg\r\n{length}Connection: close\r\n\r\n").as_bytes()).await.unwrap();
                assert_eq!(progress.recv().await, Some(0));
                // Cross the reporting interval and withhold the last bytes until the reader reports the first.
                tokio::time::sleep(Duration::from_millis(170)).await;
                socket.write_all(FIRST).await.unwrap();
                assert_eq!(progress.recv().await, Some(FIRST.len()));
                socket.write_all(SECOND).await.unwrap();
                socket.shutdown().await.unwrap();
            });
            let response = client.get(format!("http://{address}/theme.ogg")).send().await.unwrap();
            let mut events = Vec::new();
            let folder = std::env::temp_dir().join(format!("aster-transfer-{}-{}", std::process::id(), address.port()));
            let path = read_theme_body(response, &folder, "audio/ogg", |received, total, phase| {
                events.push((received, total, phase));
                if phase == "downloading" && received <= FIRST.len() { let _ = seen.send(received); }
            }).await.unwrap();
            server.await.unwrap();
            let bytes = std::fs::read(&path).unwrap();
            std::fs::remove_file(path).unwrap();
            std::fs::remove_dir(folder).unwrap();
            assert_eq!(bytes, expected);
            assert_eq!(audio_extension(&bytes, "audio/ogg"), Some("ogg"));
            assert_eq!(events.first(), Some(&(0, total, "downloading")));
            assert!(events.contains(&(FIRST.len(), total, "downloading")));
            assert_eq!(events.last(), Some(&(expected.len(), total, "processing")));
            assert!(events.windows(2).all(|w| w[0].0 <= w[1].0));
        }
    }

    #[test]
    fn reads_embedded_music_cover() {
        let art = include_bytes!("../icons/128x128.png");
        let mut picture = b"\0image/png\0\x03\0".to_vec();
        picture.extend_from_slice(art);
        let body = (10 + picture.len()) as u32;
        let mut mp3 = b"ID3\x03\0\0".to_vec();
        mp3.extend((0..4).rev().map(|n| ((body >> (n * 7)) & 0x7f) as u8));
        mp3.extend_from_slice(b"APIC");
        mp3.extend_from_slice(&(picture.len() as u32).to_be_bytes());
        mp3.extend_from_slice(&[0, 0]);
        mp3.extend(picture);
        let mut silent_frame = [0; 417];
        silent_frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
        for _ in 0..20 {
            mp3.extend_from_slice(&silent_frame);
        }
        let path = std::env::temp_dir().join(format!("aster-cover-test-{}.mp3", std::process::id()));
        std::fs::write(&path, mp3).unwrap();
        let canonical = normalized_track_path(&path.canonicalize().unwrap());
        let cover = local_music_cover(&canonical);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(cover, Some(encode_cover(art, "image/png")));
    }

    #[test]
    fn scans_nested_music_and_ignores_other_files() {
        let path = std::env::temp_dir().join(format!("aster-music-test-{}", std::process::id()));
        let album = path.join("album");
        std::fs::create_dir_all(&album).unwrap();
        std::fs::write(path.join("Meadow.ogg"), []).unwrap();
        std::fs::write(album.join("Band - Sunrise.FLAC"), []).unwrap();
        std::fs::write(album.join("notes.txt"), []).unwrap();
        let tracks = music_index::scan_tracks(&path, None, |_, _, _, _| {}).unwrap().tracks;
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].title, "Meadow");
        assert_eq!((&tracks[1].artist[..], &tracks[1].title[..]), ("Band", "Sunrise"));
        for file in [path.join("Meadow.ogg"), album.join("Band - Sunrise.FLAC"), album.join("notes.txt")] {
            std::fs::remove_file(file).unwrap();
        }
        std::fs::remove_dir(album).unwrap();
        std::fs::remove_dir(path).unwrap();
    }

    #[test]
    fn recognizes_tag_dates_without_inventing_a_year() {
        assert_eq!(music_year("1973-08-23"), Some(1973));
        assert_eq!(music_year("2004"), Some(2004));
        assert_eq!(music_year("0000"), None);
        assert_eq!(music_year("unknown"), None);
    }

    #[test]
    fn reads_album_sidecar_cover_without_confusing_it_with_a_portrait() {
        let folder = std::env::temp_dir().join(format!("aster-album-art-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let song = folder.join("song.mp3");
        std::fs::write(&song, []).unwrap();
        let picture = b"\x89PNG\r\n\x1a\nsidecar";
        let artist = folder.join("artist.png");
        let album = folder.join("cover.png");
        std::fs::write(&artist, picture).unwrap();
        let path = normalized_track_path(&song.canonicalize().unwrap());
        assert_eq!(local_music_cover(&path), None);
        std::fs::write(&album, picture).unwrap();
        assert_eq!(local_music_cover(&path), Some(encode_cover(picture, "image/png")));
        for entry in [song, artist, album] { std::fs::remove_file(entry).unwrap(); }
        std::fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn reads_sidecar_lyrics_beside_the_track_only() {
        let folder = std::env::temp_dir().join(format!("aster-lyrics-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let song = folder.join("Band - Song.flac");
        std::fs::write(&song, []).unwrap();
        let path = normalized_track_path(&song.canonicalize().unwrap());
        assert_eq!(local_music_lyrics(&path), None);
        let lyrics = folder.join("Band - Song.lrc");
        std::fs::write(&lyrics, b"\xEF\xBB\xBF[00:01.00]Hello").unwrap();
        assert_eq!(local_music_lyrics(&path).as_deref(), Some("[00:01.00]Hello"));
        std::fs::write(&lyrics, vec![b'a'; MAX_LYRICS_BYTES as usize + 1]).unwrap();
        assert_eq!(local_music_lyrics(&path), None);
        for entry in [song, lyrics] { std::fs::remove_file(entry).unwrap(); }
        std::fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn public_service_urls_require_https_and_no_credentials() {
        assert!(https_url("https://example.invalid/data").is_ok());
        for input in ["http://example.invalid", "file:///test", "https://name:pass@example.invalid", "/relative"] {
            assert!(https_url(input).is_err());
        }
    }

    #[test]
    fn macedonian_rss_preserves_cyrillic_titles_and_image_links() {
        let feed = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel><title>Екипа</title><item>
<title>Ѓорѓи ќе игра во Скопје</title>
<description><![CDATA[<img src="https://ekipa.mk/slika.jpg">]]></description>
</item></channel></rss>"#;
        for mime in ["application/rss+xml", "application/rss+xml; charset=UTF-8"] {
            assert_eq!(decode_text(feed.as_bytes(), mime), feed);
        }
        let url = https_url("https://filmplus.mk/филм/").unwrap();
        assert_eq!(url.path(), "/%D1%84%D0%B8%D0%BB%D0%BC/");
    }

    #[test]
    fn public_text_honours_the_declared_charset() {
        let latin = b"<meta charset=\"iso-8859-1\"><p>citt\xe0 pi\xf9</p>";
        assert_eq!(decode_text(latin, "text/html"), "<meta charset=\"iso-8859-1\"><p>citt\u{e0} pi\u{f9}</p>");
        assert_eq!(decode_text(b"<p>citt\xe0</p>", "text/html; charset=ISO-8859-1"), "<p>citt\u{e0}</p>");
        assert_eq!(decode_text("<p>città</p>".as_bytes(), "text/html; charset=utf-8"), "<p>città</p>");
        assert_eq!(decode_text(b"<?xml version='1.0' encoding='windows-1252'?><t>\x93ok\x94</t>", ""),
            "<?xml version='1.0' encoding='windows-1252'?><t>\u{201c}ok\u{201d}</t>");
        assert_eq!(decode_text(b"\xEF\xBB\xBF<p>ok</p>", ""), "<p>ok</p>");
    }
}
