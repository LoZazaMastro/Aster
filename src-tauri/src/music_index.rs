//! Fingerprint local track metadata without changing the user's audio files.
//!
//! Order of sources, as in Kodi: files beside the music (cover.jpg/folder.jpg, artist.jpg,
//! fanart.jpg, album.nfo, artist.nfo) → tags (including MusicBrainz ids and embedded
//! artwork) → online lookups, which happen later and only for what is still missing.

use super::{normalise_artist_credit, normalized_track_path, Track};
use crate::music_portraits::metadata::{self as meta, ArtKind, LocalArtist};
use lofty::{config::ParseOptions, file::{AudioFile, TaggedFileExt}, picture::PictureType, probe::Probe, tag::ItemKey};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, AtomicUsize, Ordering}, Mutex},
    time::UNIX_EPOCH,
};

// Issue #24: a library of 15,000 FLAC files went past the old 24 MB, so nothing was kept and every
// opening read every file again.
const CACHE_LIMIT: u64 = 512 * 1024 * 1024;
const MAX_EMBEDDED_COVER: usize = 8 * 1024 * 1024;
const MAX_SIDECAR_BYTES: u64 = 256 * 1024;
const MAX_TAG_WORKERS: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
struct Fingerprint {
    size: u64,
    modified_nanos: u64,
}

impl Fingerprint {
    fn of(metadata: &fs::Metadata) -> Option<Self> {
        let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
        Some(Self { size: metadata.len(), modified_nanos: modified.try_into().ok()? })
    }
}

#[derive(Deserialize, Serialize)]
struct CachedTrack {
    stamp: Fingerprint,
    track: Track,
    artist_mbid: Option<String>,
}

/// Images and `.nfo` files of one folder, noted while walking the library.
#[derive(Default)]
struct Sidecars {
    images: Vec<String>,
    album_nfo: bool,
    artist_nfo: bool,
}

pub(super) struct Scan {
    pub tracks: Vec<Track>,
    pub partial: bool,
    pub artists: Vec<LocalArtist>,
    /// Albums still without artwork after the local sources, for an online lookup.
    pub missing_covers: Vec<crate::music_portraits::album_art::AlbumLookup>,
    /// The folder every track of this library is in, as the tracks' own paths spell it.
    pub root: PathBuf,
}

fn cache_file(directory: &Path, root: &Path) -> PathBuf {
    let path = normalized_track_path(root);
    let path = if cfg!(windows) { path.to_lowercase() } else { path };
    // v2: genres, MusicBrainz release ids, compilation flag, multiple artists, embedded covers.
    // v3: embedded covers read even beside a small cover file, one file per distinct picture.
    // v4: BPM (Andrea, 19 Dec), so tracks already cached are read once more.
    // v5: ReplayGain (issue #24).
    directory.join(format!("v5-{:x}.json", Sha1::digest(path.as_bytes())))
}

/// The library as the last complete scan returned it, beside the per-file tag cache: what the
/// app reads at startup, so opening the music does not walk the folders again.
#[derive(Deserialize, Serialize)]
struct SavedLibrary {
    tracks: Vec<Track>,
    #[serde(default)]
    artists: Vec<LocalArtist>,
    #[serde(default)]
    missing_covers: Vec<crate::music_portraits::album_art::AlbumLookup>,
}

fn library_file(directory: &Path, root: &Path) -> PathBuf {
    cache_file(directory, root).with_extension("library.json")
}

/// What the folder held when its library was last saved: every audio file and every picture or
/// `.nfo` beside the music, with size and date. The same listing again means nothing changed.
fn listing_file(directory: &Path, root: &Path) -> PathBuf {
    cache_file(directory, root).with_extension("listing")
}

fn root_key(folder: &Path) -> String {
    let key = folder.to_string_lossy().trim().trim_end_matches(['\\', '/']).to_owned();
    if cfg!(windows) { key.to_lowercase() } else { key }
}

/// Issue #24: finding where a folder really is asks its drive, and a network drive that is slow or
/// off answers after a long while or never. The answer of the last scan is kept, so the saved
/// library opens without asking the drive anything.
pub(super) fn remembered_root(directory: &Path, folder: &Path) -> Option<PathBuf> {
    let data = fs::read(directory.join("roots.json")).ok().filter(|data| data.len() <= 1024 * 1024)?;
    let roots: HashMap<String, String> = serde_json::from_slice(&data).ok()?;
    roots.get(&root_key(folder)).filter(|root| !root.is_empty()).map(PathBuf::from)
}

fn remember_root(directory: &Path, folder: &Path, root: &Path) {
    let file = directory.join("roots.json");
    let mut roots: HashMap<String, String> = fs::read(&file).ok().filter(|data| data.len() <= 1024 * 1024)
        .and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default();
    let (key, value) = (root_key(folder), normalized_track_path(root));
    if roots.get(&key) == Some(&value) || fs::create_dir_all(directory).is_err() { return; }
    roots.insert(key, value);
    let Ok(encoded) = serde_json::to_vec(&roots) else { return; };
    let temporary = file.with_extension("json.tmp");
    if fs::write(&temporary, encoded).is_ok() { let _ = fs::rename(temporary, file); }
}

/// The saved library of a folder, read without touching the folder itself; `None` when it was
/// never scanned completely (or held nothing), which is when the caller scans it.
pub(super) fn saved_library(root: &Path, cache_directory: &Path) -> Option<Scan> {
    let root = remembered_root(cache_directory, root)
        .or_else(|| root.canonicalize().ok().filter(|root| root.is_dir()))?;
    let file = fs::File::open(library_file(cache_directory, &root)).ok()?;
    let mut data = Vec::new();
    if file.take(CACHE_LIMIT + 1).read_to_end(&mut data).is_err() || data.len() as u64 > CACHE_LIMIT { return None; }
    let saved: SavedLibrary = serde_json::from_slice(&data).ok()?;
    if saved.tracks.is_empty() { return None; }
    Some(Scan { tracks: saved.tracks, partial: false, artists: saved.artists, missing_covers: saved.missing_covers, root: plain(&root) })
}

fn save_library(directory: &Path, root: &Path, scan: &Scan, listing: &str) {
    let path = library_file(directory, root);
    // A scan that could not read everything must not replace a fuller library. With nothing saved yet it
    // is kept all the same: one unreadable folder must not make every opening walk the whole library.
    if scan.partial && saved_library(root, directory).is_some_and(|saved| saved.tracks.len() >= scan.tracks.len()) { return; }
    if scan.tracks.is_empty() {
        // A folder emptied on purpose must not keep showing the music it held.
        if !scan.partial { let _ = fs::remove_file(&path); let _ = fs::remove_file(listing_file(directory, root)); }
        return;
    }
    if fs::create_dir_all(directory).is_err() { return; }
    let saved = SavedLibrary { tracks: scan.tracks.clone(), artists: scan.artists.clone(), missing_covers: scan.missing_covers.clone() };
    let Ok(encoded) = serde_json::to_vec(&saved) else { return; };
    if encoded.len() as u64 > CACHE_LIMIT {
        crate::log::warn(&format!("music: library of {} tracks not kept, {} MB is over the limit", scan.tracks.len(), encoded.len() >> 20));
        let _ = fs::remove_file(path);
        return;
    }
    let temporary = path.with_extension("json.tmp");
    let size = encoded.len();
    let kept = fs::write(&temporary, encoded).is_ok() && fs::rename(temporary, path).is_ok();
    // Only a complete reading is a listing to compare the next one with.
    let listing_file = listing_file(directory, root);
    if kept && !scan.partial { let _ = fs::write(listing_file, listing); } else { let _ = fs::remove_file(listing_file); }
    crate::log::info(&format!("music: library of {} tracks {}, {} KB, complete={}", scan.tracks.len(),
        if kept { "kept for the next openings" } else { "could not be written" }, size >> 10, !scan.partial));
}

pub(crate) fn cover_directory(cache_directory: &Path) -> PathBuf {
    cache_directory.join("covers")
}

fn read_cache(path: &Path) -> HashMap<String, CachedTrack> {
    let Ok(file) = fs::File::open(path) else { return HashMap::new(); };
    let mut data = Vec::new();
    if file.take(CACHE_LIMIT + 1).read_to_end(&mut data).is_err() || data.len() as u64 > CACHE_LIMIT {
        return HashMap::new();
    }
    serde_json::from_slice(&data).unwrap_or_default()
}

fn write_cache(path: &Path, tracks: &HashMap<String, CachedTrack>) {
    let Some(parent) = path.parent() else { return; };
    if fs::create_dir_all(parent).is_err() { return; }
    let Ok(encoded) = serde_json::to_vec(tracks) else { return; };
    if encoded.len() as u64 > CACHE_LIMIT {
        crate::log::warn(&format!("music: tags of {} files not kept, {} MB is over the limit", tracks.len(), encoded.len() >> 20));
        return;
    }
    let temporary = path.with_extension("tmp");
    if fs::write(&temporary, encoded).is_ok() { let _ = fs::rename(temporary, path); }
}

fn audio_file(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
        crate::curtain_sound::AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
    })
}

fn sidecar_name(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    if lower == "album.nfo" { return Some("album"); }
    if lower == "artist.nfo" { return Some("artist"); }
    let extension = lower.rsplit_once('.')?.1;
    matches!(extension, "jpg" | "jpeg" | "png" | "webp" | "gif").then_some("image")
}

fn image_extension(mime: &[u8]) -> Option<&'static str> {
    if mime.starts_with(&[0xff, 0xd8, 0xff]) { Some("jpg") }
    else if mime.starts_with(b"\x89PNG\r\n\x1a\n") { Some("png") }
    else if mime.starts_with(b"RIFF") && mime.get(8..12) == Some(b"WEBP") { Some("webp") }
    else if mime.starts_with(b"GIF87a") || mime.starts_with(b"GIF89a") { Some("gif") }
    else { None }
}

/// Where embedded artwork is extracted, one file per distinct picture (an album whose tracks
/// carry the same front cover shares one file).
struct EmbeddedCovers {
    directory: PathBuf,
    written: Mutex<HashSet<String>>,
}

impl EmbeddedCovers {
    fn save(&self, bytes: &[u8]) -> Option<String> {
        let extension = image_extension(bytes)?;
        let file = self.directory.join(format!("{}.{extension}", &format!("{:x}", Sha1::digest(bytes))[..24]));
        let name = normalized_track_path(&file);
        if !self.written.lock().unwrap().insert(name.clone()) { return Some(name); }
        fs::create_dir_all(&self.directory).ok()?;
        let temporary = file.with_extension(format!("{extension}.tmp"));
        fs::write(&temporary, bytes).ok()?;
        fs::rename(&temporary, &file).ok()?;
        Some(name)
    }
}

/// A path without the `\\?\` prefix, so folders from the walk and from track paths compare equal.
fn plain(path: &Path) -> PathBuf {
    PathBuf::from(normalized_track_path(path))
}

fn album_folder(path: &Path) -> PathBuf {
    let Some(folder) = path.parent() else { return PathBuf::new(); };
    let disc = folder.file_name().and_then(|name| name.to_str()).and_then(meta::disc_folder);
    match (disc, folder.parent()) {
        (Some(_), Some(parent)) => plain(parent),
        _ => plain(folder),
    }
}

fn read_track(path: &Path, size: u64, covers: Option<&EmbeddedCovers>) -> Track {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let (artist, title) = name.split_once(" - ").unwrap_or(("", &name));
    let tags = |properties, pictures| Probe::open(path).ok().and_then(|probe| {
        probe.options(ParseOptions::new().read_properties(properties).read_cover_art(pictures)).read().ok()
    });
    let pictures = covers.is_some();
    let tagged = if size < 1024 * 1024 * 1024 {
        tags(true, pictures).or_else(|| tags(true, false)).or_else(|| tags(false, false))
    } else { tags(false, false) };
    let values = |key: ItemKey| -> Vec<String> {
        let Some(file) = tagged.as_ref() else { return Vec::new(); };
        let mut found: Vec<String> = Vec::new();
        for tag in file.primary_tag().into_iter().chain(file.tags()) {
            for value in tag.get_strings(key) {
                for part in value.split('\0').map(str::trim).filter(|part| !part.is_empty()) {
                    if !found.iter().any(|known| known == part) { found.push(part.to_owned()); }
                }
            }
            if !found.is_empty() { break; }
        }
        found
    };
    let field = |key: ItemKey| values(key).into_iter().next();
    let position = |key| field(key).and_then(|value| value.split('/').next()?.trim().parse::<u16>().ok()).filter(|number| *number > 0);
    let total = |key, pair| field(key).and_then(|value| value.parse::<u16>().ok())
        .or_else(|| field(pair).and_then(|value| value.split_once('/')?.1.trim().parse::<u16>().ok())).filter(|number| *number > 0);
    let duration = tagged.as_ref().map(|file| file.properties().duration().as_secs()).and_then(|seconds| u32::try_from(seconds).ok())
        .filter(|seconds| *seconds > 0);
    let mbid = |key| field(key).and_then(|value| meta::musicbrainz_id(value.split(['/', ';']).next().unwrap_or("")));
    let credit = field(ItemKey::TrackArtist).unwrap_or_else(|| artist.to_owned());
    // ARTISTS holds every artist separately; otherwise split the display credit.
    let listed = values(ItemKey::TrackArtists);
    let artists = if listed.is_empty() { meta::split_artist_credit(&credit) }
        else { listed.iter().flat_map(|name| meta::split_artist_credit(name)).collect() };
    let album_artists = values(ItemKey::AlbumArtists);
    let album_artist = field(ItemKey::AlbumArtist).or_else(|| (!album_artists.is_empty()).then(|| album_artists.join("; ")));
    let original = field(ItemKey::OriginalReleaseDate).and_then(|value| meta::year_of(&value));
    let release = [ItemKey::ReleaseDate, ItemKey::RecordingDate, ItemKey::Year].into_iter()
        .filter_map(&field).find_map(|value| meta::year_of(&value));
    let genres = meta::normalize_genres(values(ItemKey::Genre).iter().map(String::as_str));
    let compilation = field(ItemKey::FlagCompilation).is_some_and(|value| meta::truthy(&value))
        || field(ItemKey::MusicBrainzReleaseType).is_some_and(|value| value.to_ascii_lowercase().contains("compilation"))
        || album_artist.as_deref().is_some_and(meta::is_various_artists);
    let album = field(ItemKey::AlbumTitle);
    // The front cover first, then the sharpest picture (files often carry a small copy too).
    let picture = tagged.as_ref().and_then(|file| file.tags().iter().flat_map(|tag| tag.pictures())
        .filter(|picture| matches!(picture.pic_type(), PictureType::CoverFront | PictureType::Other | PictureType::Media))
        .filter(|picture| picture.data().len() <= MAX_EMBEDDED_COVER && image_extension(picture.data()).is_some())
        .max_by_key(|picture| {
            let size = meta::image_size(picture.data()).unwrap_or((0, 0));
            (picture.pic_type() == PictureType::CoverFront, size.0.min(size.1), picture.data().len())
        }));
    let embedded_cover = picture.is_some();
    let cover = picture.zip(covers).and_then(|(picture, covers)| covers.save(picture.data()));
    Track {
        title: field(ItemKey::TrackTitle).unwrap_or_else(|| title.to_owned()),
        artist: credit,
        album,
        album_artist,
        track_number: position(ItemKey::TrackNumber),
        disc_number: position(ItemKey::DiscNumber),
        disc_total: total(ItemKey::DiscTotal, ItemKey::DiscNumber),
        disc_subtitle: field(ItemKey::SetSubtitle),
        duration_seconds: duration.or_else(|| field(ItemKey::Length).and_then(|value| value.parse::<u32>().ok())
            .map(|ms| ms / 1000).filter(|seconds| *seconds > 0)),
        // The original release year, as Kodi does; a reissue keeps its own year apart.
        year: original.or(release),
        release_year: release.filter(|year| original.is_some_and(|original| original != *year)),
        genres,
        compilation,
        artists,
        album_id: None,
        album_mbid: mbid(ItemKey::MusicBrainzReleaseId),
        release_group_mbid: mbid(ItemKey::MusicBrainzReleaseGroupId),
        album_artist_mbid: mbid(ItemKey::MusicBrainzReleaseArtistId),
        cover,
        embedded_cover,
        artist_portrait: None,
        artist_portrait_source: None,
        artist_portraits: Default::default(),
        artist_backgrounds: Default::default(),
        artist_mbid: mbid(ItemKey::MusicBrainzArtistId),
        bpm: [ItemKey::Bpm, ItemKey::IntegerBpm].into_iter().filter_map(&field).find_map(|value| super::parse_bpm(&value)),
        track_gain: field(ItemKey::ReplayGainTrackGain).and_then(|value| super::parse_gain(&value)),
        album_gain: field(ItemKey::ReplayGainAlbumGain).and_then(|value| super::parse_gain(&value)),
        path: normalized_track_path(path),
    }
}

pub(super) fn open_track(path: &Path) -> Result<Track, String> {
    if !path.is_absolute() {
        return Err("Could not open this track".into());
    }
    let path = fs::canonicalize(path).map_err(|_| "Could not open this track")?;
    let info = fs::metadata(&path).map_err(|_| "Could not open this track")?;
    if !info.is_file() || info.len() == 0 || !audio_file(&path) {
        return Err("Could not open this track".into());
    }
    let mut tracks = vec![read_track(&path, info.len(), None)];
    let folder = path.parent().map(plain).unwrap_or_default();
    let mut sidecars = HashMap::new();
    if let Ok(entries) = fs::read_dir(&folder) {
        let mut found = Sidecars::default();
        for entry in entries.flatten().take(4096) {
            if let Some(name) = entry.file_name().to_str() { note_sidecar(&mut found, name); }
        }
        sidecars.insert(folder.clone(), found);
    }
    finish(&mut tracks, &sidecars, &FolderCovers::default(), &folder, &|_, _| {});
    Ok(tracks.pop().unwrap())
}

fn note_sidecar(folder: &mut Sidecars, name: &str) {
    match sidecar_name(name) {
        Some("album") => folder.album_nfo = true,
        Some("artist") => folder.artist_nfo = true,
        Some(_) if folder.images.len() < 64 => folder.images.push(name.to_owned()),
        _ => {}
    }
}

#[cfg(test)]
pub(super) fn scan_tracks(
    root: &Path,
    cache_directory: Option<&Path>,
    progress: impl Fn(&'static str, usize, Option<usize>, bool) + Sync,
) -> Result<Scan, String> {
    scan_tracks_until_cancelled(root, cache_directory, progress, || false)
}

fn read_sidecar(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() { return None; }
    let mut bytes = Vec::new();
    file.take(MAX_SIDECAR_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_SIDECAR_BYTES { return None; }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Applies `album.nfo` from the album folder (or its disc folder): the file a user keeps
/// beside the music is trusted over tags for album-level facts.
fn apply_album_nfo(track: &mut Track, nfo: &meta::AlbumNfo) {
    if track.album.is_none() { track.album.clone_from(&nfo.title); }
    if nfo.release_mbid.is_some() { track.album_mbid.clone_from(&nfo.release_mbid); }
    if nfo.release_group_mbid.is_some() { track.release_group_mbid.clone_from(&nfo.release_group_mbid); }
    if !nfo.artists.is_empty() && track.album_artist.is_none() { track.album_artist = Some(nfo.artists.join("; ")); }
    if nfo.artist_mbid.is_some() && track.album_artist_mbid.is_none() { track.album_artist_mbid.clone_from(&nfo.artist_mbid); }
    if let Some(compilation) = nfo.compilation { track.compilation = compilation; }
    if nfo.year.is_some() { track.year = nfo.year; track.release_year = nfo.release_year; }
    if track.genres.is_empty() { track.genres.clone_from(&nfo.genres); }
}

fn folder_image(sidecars: &HashMap<PathBuf, Sidecars>, folder: &Path, kind: ArtKind) -> Option<String> {
    let name = meta::pick_art(sidecars.get(folder)?.images.iter().map(String::as_str), kind)?;
    Some(normalized_track_path(&folder.join(name)))
}

/// Pixel size of a picture on disk, from its header only.
fn image_file_size(path: &Path) -> Option<(u32, u32)> {
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() { return None; }
    // A JPEG keeps its size after the EXIF block, which can hold a large thumbnail.
    let mut bytes = Vec::new();
    file.take(1024 * 1024).read_to_end(&mut bytes).ok()?;
    meta::image_size(&bytes)
}

/// Album covers beside the music in one folder, with their pixel size, read once per folder.
#[derive(Default)]
struct FolderCovers(Mutex<HashMap<PathBuf, Vec<meta::CoverCandidate>>>);

impl FolderCovers {
    fn of(&self, sidecars: &HashMap<PathBuf, Sidecars>, folder: &Path) -> Vec<meta::CoverCandidate> {
        if let Some(known) = self.0.lock().unwrap().get(folder) { return known.clone(); }
        let found: Vec<meta::CoverCandidate> = sidecars.get(folder).map(|found| found.images.iter().filter_map(|name| {
            let rank = meta::album_art_rank(name)?;
            let file = folder.join(name);
            Some(meta::CoverCandidate { size: image_file_size(&file), path: normalized_track_path(&file), rank })
        }).collect()).unwrap_or_default();
        self.0.lock().unwrap().insert(folder.to_path_buf(), found.clone());
        found
    }
}

/// Resolves albums, album artists, compilations and artist spellings over the whole library
/// and attaches local artwork. Returns the artists found in artist folders.
fn finish(tracks: &mut [Track], sidecars: &HashMap<PathBuf, Sidecars>, folder_covers: &FolderCovers, root: &Path,
    progress: &dyn Fn(usize, usize)) -> Vec<LocalArtist> {
    let mut nfo_cache: HashMap<PathBuf, Option<meta::AlbumNfo>> = HashMap::new();
    let mut folders = Vec::with_capacity(tracks.len());
    // Two passes over the library: albums, then their pictures. The bar counts both.
    let all = tracks.len() * 2;
    let half = tracks.len();
    for (done, track) in tracks.iter_mut().enumerate() {
        if done % 64 == 0 { progress(done, all); }
        let credit = track.artist.clone();
        normalise_artist_credit(track);
        if track.artist.is_empty() { track.artists.clear(); }
        else if track.artists.is_empty() || track.artist != credit { track.artists = meta::split_artist_credit(&track.artist); }
        let path = PathBuf::from(&track.path);
        let folder = path.parent().map(plain).unwrap_or_default();
        let base = album_folder(&path);
        for candidate in [&folder, &base] {
            if !sidecars.get(candidate).is_some_and(|found| found.album_nfo) { continue; }
            let nfo = nfo_cache.entry(candidate.clone()).or_insert_with(|| {
                read_sidecar(&candidate.join("album.nfo")).and_then(|xml| meta::parse_album_nfo(&xml))
            });
            if let Some(nfo) = nfo { apply_album_nfo(track, nfo); break; }
        }
        folders.push((folder, base));
    }

    // One spelling per artist across the library.
    let names = meta::canonical_artist_names(tracks.iter().flat_map(|track| track.artists.iter().map(String::as_str)));
    for track in tracks.iter_mut() {
        for name in &mut track.artists {
            if let Some(canonical) = names.get(&meta::artist_key(name)) { name.clone_from(canonical); }
        }
    }

    let inputs: Vec<meta::AlbumInput> = tracks.iter().zip(&folders).map(|(track, (_, base))| meta::AlbumInput {
        album: track.album.clone(),
        folder: normalized_track_path(base),
        album_artist: track.album_artist.clone(),
        artists: track.artists.clone(),
        release_mbid: track.album_mbid.clone(),
        compilation: track.compilation,
        disc: track.disc_number,
        track: track.track_number,
        year: track.year,
    }).collect();
    let resolved = meta::resolve_albums(&inputs);

    // Every picture an album could use: files beside its tracks (album and disc folders) and
    // the artwork extracted from its tags. The sharpest wins, never a small copy of it.
    let mut existing: HashMap<String, bool> = HashMap::new();
    let mut embedded_sizes: HashMap<String, Option<(u32, u32)>> = HashMap::new();
    let mut album_candidates: HashMap<String, (Vec<meta::CoverCandidate>, HashMap<String, usize>)> = HashMap::new();
    let mut album_folders: HashMap<String, (PathBuf, String)> = HashMap::new();
    for (index, track) in tracks.iter_mut().enumerate() {
        if index % 64 == 0 { progress(half + index, all); }
        // Embedded covers extracted earlier may have been cleaned from the cache.
        if let Some(cover) = track.cover.clone() {
            if !*existing.entry(cover.clone()).or_insert_with(|| Path::new(&cover).is_file()) { track.cover = None; }
        }
        let (folder, base) = &folders[index];
        let mut files = folder_covers.of(sidecars, folder);
        if base != folder { files.extend(folder_covers.of(sidecars, base)); }
        let embedded = track.cover.clone().map(|path| {
            let size = *embedded_sizes.entry(path.clone()).or_insert_with(|| image_file_size(Path::new(&path)));
            meta::CoverCandidate { path, size, rank: meta::EMBEDDED_COVER_RANK }
        });
        let Some(album) = &resolved[index] else {
            files.extend(embedded);
            track.cover = meta::best_cover(&files).map(|best| best.path.clone());
            continue;
        };
        track.album = Some(album.title.clone());
        if track.disc_number.is_none() { track.disc_number = album.disc; }
        track.compilation = album.compilation;
        let display = if album.compilation { meta::VARIOUS_ARTISTS.to_owned() } else {
            names.get(&meta::artist_key(&album.album_artist)).cloned().unwrap_or_else(|| album.album_artist.clone())
        };
        track.album_artist = (!display.is_empty()).then_some(display.clone());
        track.album_id = Some(album.id.clone());
        let (candidates, embedded_counts) = album_candidates.entry(album.id.clone()).or_default();
        for file in files { if !candidates.iter().any(|known| known.path == file.path) { candidates.push(file); } }
        if let Some(embedded) = embedded {
            *embedded_counts.entry(embedded.path.clone()).or_default() += 1;
            if !candidates.iter().any(|known| known.path == embedded.path) { candidates.push(embedded); }
        }
        album_folders.entry(album.id.clone()).or_insert_with(|| (base.clone(), display));
    }
    let album_art: HashMap<String, String> = album_candidates.into_iter().filter_map(|(id, (candidates, embedded_counts))| {
        // A compilation can carry each single's own artwork: of the embedded pictures, keep the
        // one most tracks share (the record's cover), then compare it with the files.
        let shared = embedded_counts.values().copied().max().unwrap_or(0);
        let kept: Vec<meta::CoverCandidate> = candidates.into_iter()
            .filter(|candidate| candidate.rank != meta::EMBEDDED_COVER_RANK || embedded_counts.get(&candidate.path) == Some(&shared))
            .collect();
        Some((id, meta::best_cover(&kept)?.path.clone()))
    }).collect();
    for track in tracks.iter_mut() {
        if let Some(art) = track.album_id.as_ref().and_then(|id| album_art.get(id)) { track.cover = Some(art.clone()); }
    }

    // Artist folder: the parent of an album folder, named after its album artist (or with an
    // artist.nfo naming it), inside the library.
    let mut artists: HashMap<String, LocalArtist> = HashMap::new();
    for (base, artist) in album_folders.into_values() {
        if artist.is_empty() || meta::is_various_artists(&artist) { continue; }
        let key = meta::artist_key(&artist);
        if artists.contains_key(&key) { continue; }
        let Some(folder) = base.parent().filter(|folder| folder.starts_with(root)) else { continue; };
        let Some(found) = sidecars.get(folder) else { continue; };
        let nfo = found.artist_nfo.then(|| read_sidecar(&folder.join("artist.nfo")).and_then(|xml| meta::parse_artist_nfo(&xml))).flatten();
        let named = folder.file_name().and_then(|name| name.to_str()).is_some_and(|name| meta::artist_key(name) == key)
            || nfo.as_ref().and_then(|nfo| nfo.name.as_deref()).is_some_and(|name| meta::artist_key(name) == key);
        if !named { continue; }
        let local = |names: &[String]| names.iter().filter(|name| !name.contains("://"))
            .map(|name| folder.join(name)).find(|file| file.parent() == Some(folder) && file.is_file())
            .map(|file| normalized_track_path(&file));
        let portrait = nfo.as_ref().and_then(|nfo| local(&nfo.thumbs)).or_else(|| folder_image(sidecars, folder, ArtKind::ArtistPortrait));
        let background = nfo.as_ref().and_then(|nfo| local(&nfo.fanart)).or_else(|| folder_image(sidecars, folder, ArtKind::ArtistBackground));
        let biography = nfo.as_ref().and_then(|nfo| nfo.biography.clone());
        let mbid = nfo.as_ref().and_then(|nfo| nfo.mbid.clone());
        if portrait.is_none() && background.is_none() && biography.is_none() && mbid.is_none() { continue; }
        artists.insert(key, LocalArtist { name: artist, mbid, portrait, background, biography });
    }
    for track in tracks.iter_mut() {
        for name in &track.artists {
            let Some(local) = artists.get(&meta::artist_key(name)) else { continue; };
            if let Some(portrait) = &local.portrait { track.artist_portraits.insert(name.clone(), portrait.clone()); }
            if let Some(background) = &local.background { track.artist_backgrounds.insert(name.clone(), background.clone()); }
            if track.artists.len() == 1 && track.artist_mbid.is_none() { track.artist_mbid.clone_from(&local.mbid); }
        }
    }
    artists.into_values().collect()
}

pub(super) fn scan_tracks_until_cancelled(
    root: &Path,
    cache_directory: Option<&Path>,
    progress: impl Fn(&'static str, usize, Option<usize>, bool) + Sync,
    cancelled: impl Fn() -> bool + Sync,
) -> Result<Scan, String> {
    read_folder(root, cache_directory, progress, cancelled, false)?.ok_or_else(|| "Music folder unavailable".into())
}

/// The check that runs behind a library already on screen: the folder is listed again and, when
/// the listing is the one of the saved library, nothing else is done (`None`). Otherwise the tags
/// of the new or changed files are read and the library is put in order and saved again.
pub(super) fn check_tracks(
    root: &Path,
    cache_directory: &Path,
    progress: impl Fn(&'static str, usize, Option<usize>, bool) + Sync,
    cancelled: impl Fn() -> bool + Sync,
) -> Result<Option<Scan>, String> {
    crate::log::info("music: background check started");
    let started = std::time::Instant::now();
    let checked = read_folder(root, Some(cache_directory), progress, cancelled, true);
    if let Err(reason) = &checked {
        crate::log::warn(&format!("music: background check stopped after {} ms ({reason}), the saved library stays", started.elapsed().as_millis()));
    }
    checked
}

fn read_folder(
    root: &Path,
    cache_directory: Option<&Path>,
    progress: impl Fn(&'static str, usize, Option<usize>, bool) + Sync,
    cancelled: impl Fn() -> bool + Sync,
    only_if_changed: bool,
) -> Result<Option<Scan>, String> {
    if cancelled() { return Err("Music scan cancelled".into()); }
    let started = std::time::Instant::now();
    let folder = root;
    let root = root.canonicalize().map_err(|_| "Music folder unavailable")?;
    if !root.is_dir() { return Err("Music folder unavailable".into()); }
    if let Some(directory) = cache_directory { remember_root(directory, folder, &root); }
    let cache_file = cache_directory.map(|directory| cache_file(directory, &root));
    // The v4 cache of this folder is replaced by the v5 one: Aster's own files, nothing of the user's.
    if let Some(current) = cache_file.as_deref() {
        let previous = current.with_file_name(current.file_name().and_then(|name| name.to_str()).unwrap_or("").replacen("v5-", "v4-", 1));
        if previous != current {
            let _ = fs::remove_file(previous.with_extension("library.json"));
            let _ = fs::remove_file(&previous);
        }
    }
    // One line per audio file and per picture or `.nfo` beside the music: path, size, date.
    let mut listing: Vec<String> = Vec::new();
    let listed = |path: &Path, metadata: &fs::Metadata| {
        let stamp = Fingerprint::of(metadata);
        format!("{}|{}|{}", normalized_track_path(path), metadata.len(), stamp.map_or(0, |stamp| stamp.modified_nanos))
    };
    let mut files = Vec::new();
    let mut sidecars: HashMap<PathBuf, Sidecars> = HashMap::new();
    let mut directories = vec![(root.clone(), true)];
    let mut checked = 0;
    let mut partial = false;
    progress("files", 0, None, false);
    while let Some((directory, is_root)) = directories.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            if is_root { return Err("Music folder unavailable".into()); }
            partial = true;
            continue;
        };
        let mut found = Sidecars::default();
        for entry in entries {
            if cancelled() { return Err("Music scan cancelled".into()); }
            checked += 1;
            if checked % 256 == 0 { progress("files", files.len(), None, partial); }
            let Ok(entry) = entry else { partial = true; continue; };
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { partial = true; continue; };
            if kind.is_file() && !audio_file(&path) {
                if let Some(name) = entry.file_name().to_str() {
                    if sidecar_name(name).is_some() {
                        if let Ok(metadata) = entry.metadata() { listing.push(listed(&path, &metadata)); }
                    }
                    note_sidecar(&mut found, name);
                }
                continue;
            }
            if !kind.is_dir() && !kind.is_file() { continue; }
            // Issue #24: size and date come with the folder's own listing. Asking each file for them
            // again was one more question to the drive per file, 15000 of them on a network drive.
            let Ok(metadata) = entry.metadata() else { partial = true; continue; };
            if crate::replaced_media::reparse_point(&metadata) { continue; }
            if kind.is_dir() {
                directories.push((path, false));
            } else {
                listing.push(listed(&path, &metadata));
                files.push((path, metadata));
            }
        }
        if !found.images.is_empty() || found.album_nfo || found.artist_nfo { sidecars.insert(plain(&directory), found); }
    }

    let total = files.len();
    listing.sort_unstable();
    let listing = format!("{:x}", listing.iter().fold(Sha1::new(), |hash, line| hash.chain_update(line.as_bytes()).chain_update(b"\n")).finalize());
    if only_if_changed {
        // A folder that could not be read whole says nothing about what changed in it.
        if partial {
            crate::log::warn(&format!("music: background check finished, {total} files listed in {} ms, some folders could not be read: the saved library stays",
                started.elapsed().as_millis()));
            return Ok(None);
        }
        let same = cache_directory.is_some_and(|directory| library_file(directory, &root).is_file()
            && fs::read_to_string(listing_file(directory, &root)).is_ok_and(|saved| saved == listing));
        if same {
            crate::log::info(&format!("music: background check finished, {total} files listed, 0 changed, {} ms", started.elapsed().as_millis()));
            return Ok(None);
        }
    }
    let mut cached = cache_file.as_deref().map(read_cache).unwrap_or_default();
    let walked = std::time::Instant::now();
    progress("tags", 0, Some(total), partial);
    let covers = cache_directory.map(|directory| EmbeddedCovers { directory: cover_directory(directory), written: Mutex::default() });
    let folder_covers = FolderCovers::default();
    // Reuse unchanged files; read the rest on a few threads (tags are mostly I/O).
    let mut slots: Vec<Option<Track>> = Vec::with_capacity(total);
    let mut stamps = Vec::with_capacity(total);
    let mut pending = Vec::new();
    for (index, (path, metadata)) in files.iter().enumerate() {
        let key = normalized_track_path(path);
        let stamp = Fingerprint::of(metadata);
        let reused = cached.remove(&key).filter(|row| Some(row.stamp) == stamp).map(|previous| {
            let mut track = previous.track;
            track.path.clone_from(&key);
            track.artist_mbid = previous.artist_mbid.and_then(|id| meta::musicbrainz_id(&id));
            track
        });
        if reused.is_none() { pending.push(index); }
        slots.push(reused);
        stamps.push((key, stamp));
    }
    crate::log::info(&format!("music: scan found {total} audio files, {} to read, {} known from before, every folder read={}",
        pending.len(), total - pending.len(), !partial));
    let (changed, gone) = (pending.len(), cached.len());
    let done = AtomicUsize::new(total - pending.len());
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let results = Mutex::new(Vec::with_capacity(pending.len()));
    let workers = std::thread::available_parallelism().map_or(2, usize::from).clamp(1, MAX_TAG_WORKERS).min(pending.len().max(1));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                if stop.load(Ordering::Relaxed) { break; }
                if cancelled() { stop.store(true, Ordering::Relaxed); break; }
                let Some(&index) = pending.get(next.fetch_add(1, Ordering::Relaxed)) else { break; };
                let (path, metadata) = &files[index];
                let folder = path.parent().map(plain).unwrap_or_default();
                // Skip the embedded art only when a sharp cover file sits beside the music: a
                // small folder.jpg (Windows Media Player writes 200 px ones) must not win.
                let sharp_folder_art = [folder.clone(), album_folder(path)].iter().any(|folder| {
                    folder_covers.of(&sidecars, folder).iter().any(|candidate| candidate.size
                        .is_some_and(|(width, height)| width.min(height) >= meta::SHARP_COVER_SIDE))
                });
                let track = read_track(path, metadata.len(), covers.as_ref().filter(|_| !sharp_folder_art));
                results.lock().unwrap().push((index, track));
                let finished = done.fetch_add(1, Ordering::Relaxed) + 1;
                if finished % 32 == 0 || finished == total { progress("tags", finished, Some(total), partial); }
            });
        }
    });
    if stop.load(Ordering::Relaxed) || cancelled() { return Err("Music scan cancelled".into()); }
    for (index, track) in results.into_inner().unwrap() { slots[index] = Some(track); }
    progress("tags", total, Some(total), partial);

    let mut tracks = Vec::with_capacity(total);
    let mut next_cache = HashMap::new();
    for (mut track, (key, stamp)) in slots.into_iter().flatten().zip(stamps) {
        track.artist_portrait = None;
        track.artist_portrait_source = None;
        track.artist_portraits.clear();
        track.artist_backgrounds.clear();
        if let Some(stamp) = stamp {
            next_cache.insert(key, CachedTrack { stamp, artist_mbid: track.artist_mbid.clone(), track: track.clone() });
        }
        tracks.push(track);
    }
    if cancelled() { return Err("Music scan cancelled".into()); }
    // Issue #22: with 15000 files read, Continue stayed off for minutes and nothing said why. What comes
    // after the tags (kept copy, albums, pictures) has its own phase on the bar and its times in the log.
    progress("albums", 0, Some(total * 2), partial);
    let kept = std::time::Instant::now();
    if let Some(file) = cache_file.as_deref() {
        // A temporary access error should not discard valid fingerprints for an unreadable subtree.
        if partial { next_cache.extend(cached); }
        write_cache(file, &next_cache);
    }
    let kept = kept.elapsed().as_millis();
    let grouping = std::time::Instant::now();
    let artists = finish(&mut tracks, &sidecars, &folder_covers, &plain(&root),
        &|done, all| progress("albums", done, Some(all), partial));
    progress("albums", total * 2, Some(total * 2), partial);
    crate::log::info(&format!("music: after the tags, the tag copy was kept in {kept} ms, albums and pictures took {} ms",
        grouping.elapsed().as_millis()));
    tracks.sort_by_cached_key(|track| (meta::artist_key(&track.artist), track.title.to_lowercase(), track.path.clone()));
    let mut missing = HashMap::new();
    for track in &tracks {
        if track.cover.is_some() || track.embedded_cover { continue; }
        let Some(id) = &track.album_id else { continue; };
        missing.entry(id.clone()).or_insert_with(|| crate::music_portraits::album_art::AlbumLookup {
            id: id.clone(),
            title: track.album.clone().unwrap_or_default(),
            artist: track.album_artist.clone().unwrap_or_default(),
            release: track.album_mbid.clone(),
            release_group: track.release_group_mbid.clone(),
        });
    }
    // Albums where a track has embedded art never need an online cover.
    let embedded: HashSet<&str> = tracks.iter().filter(|track| track.embedded_cover || track.cover.is_some())
        .filter_map(|track| track.album_id.as_deref()).collect();
    let missing_covers = missing.into_values().filter(|album| !embedded.contains(album.id.as_str())).collect();
    crate::log::info(&format!("music: scan done, {} tracks, tags and grouping took {} s", tracks.len(), walked.elapsed().as_secs()));
    let scan = Scan { tracks, partial, artists, missing_covers, root: plain(&root) };
    let saving = std::time::Instant::now();
    if let Some(directory) = cache_directory { save_library(directory, &root, &scan, &listing); }
    crate::log::info(&format!("music: the library was written in {} ms", saving.elapsed().as_millis()));
    if only_if_changed {
        crate::log::info(&format!("music: background check finished, {total} files listed, {changed} new or changed, {gone} no longer there, {} ms",
            started.elapsed().as_millis()));
    }
    Ok(Some(scan))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(seconds: u32) -> Vec<u8> {
        let bytes = seconds * 8_000 * 2;
        let mut content = b"RIFF".to_vec();
        content.extend((36 + bytes).to_le_bytes());
        content.extend(b"WAVEfmt ");
        content.extend(16u32.to_le_bytes());
        content.extend(1u16.to_le_bytes());
        content.extend(1u16.to_le_bytes());
        content.extend(8_000u32.to_le_bytes());
        content.extend(16_000u32.to_le_bytes());
        content.extend(2u16.to_le_bytes());
        content.extend(16u16.to_le_bytes());
        content.extend(b"data");
        content.extend(bytes.to_le_bytes());
        content.resize(content.len() + bytes as usize, 0);
        content
    }

    #[test]
    fn scans_audio_properties_reuses_unchanged_tags_and_drops_missing_files() {
        let stamp = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let test = std::env::temp_dir().join(format!("aster-music-index-{}-{stamp}", std::process::id()));
        let library = test.join("library");
        let cache = test.join("cache");
        fs::create_dir_all(&library).unwrap();
        let track = library.join("Artist - Song.wav");
        fs::write(&track, wave(1)).unwrap();
        let processed = Mutex::new(Vec::new());
        let first = scan_tracks(&library, Some(&cache), |phase, checked, total, _|
            processed.lock().unwrap().push((phase, checked, total))).unwrap();
        assert!(!first.partial);
        assert_eq!(first.tracks[0].duration_seconds, Some(1));
        assert!(processed.lock().unwrap().contains(&("tags", 1, Some(1))));
        assert_eq!(fs::read(&track).unwrap(), wave(1));

        let cache_path = cache_file(&cache, &library.canonicalize().unwrap());
        let mut cached = read_cache(&cache_path);
        cached.values_mut().next().unwrap().track.title = "Unchanged tags sentinel".into();
        write_cache(&cache_path, &cached);
        let second = scan_tracks(&library, Some(&cache), |_, _, _, _| {}).unwrap();
        assert_eq!(second.tracks[0].title, "Unchanged tags sentinel");

        fs::write(&track, wave(2)).unwrap();
        let changed = scan_tracks(&library, Some(&cache), |_, _, _, _| {}).unwrap();
        assert_eq!(changed.tracks[0].duration_seconds, Some(2));
        assert_eq!(changed.tracks[0].title, "Song");
        // The saved library is what the last scan returned, read back without touching the files.
        let saved = saved_library(&library, &cache).unwrap();
        assert_eq!((saved.tracks.len(), saved.tracks[0].duration_seconds, &saved.tracks[0].title[..]), (1, Some(2), "Song"));
        fs::remove_file(&track).unwrap();
        let stale = saved_library(&library, &cache).unwrap();
        assert_eq!(stale.tracks[0].path, changed.tracks[0].path);
        assert!(saved_library(&test.join("missing"), &cache).is_none());
        assert!(scan_tracks(&library, Some(&cache), |_, _, _, _| {}).unwrap().tracks.is_empty());
        // A library that held nothing is scanned again rather than shown empty.
        assert!(saved_library(&library, &cache).is_none());
        fs::remove_dir_all(test).unwrap();
    }

    #[test]
    fn scans_past_the_previous_track_cutoff() {
        let stamp = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let library = std::env::temp_dir().join(format!("aster-music-large-{}-{stamp}", std::process::id()));
        let upper = library.join("upper");
        let lower = library.join("lower");
        fs::create_dir_all(&upper).unwrap();
        fs::create_dir_all(&lower).unwrap();
        for (folder, count) in [(&upper, 7_500), (&lower, 7_501)] {
            for number in 0..count {
                fs::File::create(folder.join(format!("{number}.mp3"))).unwrap();
            }
        }
        let scan = scan_tracks(&library, None, |_, _, _, _| {}).unwrap();
        fs::remove_dir_all(library).unwrap();
        assert_eq!(scan.tracks.len(), 15_001);
        assert!(!scan.partial);
    }

    #[test]
    fn reads_rich_tags_compilations_and_embedded_covers() {
        use lofty::{config::WriteOptions, picture::{MimeType, Picture}, tag::{Accessor, Tag, TagExt, TagType}};
        let stamp = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let test = std::env::temp_dir().join(format!("aster-music-tags-{}-{stamp}", std::process::id()));
        let library = test.join("library").join("Now 50");
        let cache = test.join("cache");
        fs::create_dir_all(&library).unwrap();
        let jpeg = [0xff, 0xd8, 0xff, 0xe0, 0, 0x10, b'J', b'F', b'I', b'F'];
        for (number, artist, file) in [(1, "Madonna feat. Prince", "a.wav"), (2, "Blur", "b.wav")] {
            let path = library.join(file);
            fs::write(&path, wave(1)).unwrap();
            let mut tag = Tag::new(TagType::Id3v2);
            tag.set_title(format!("Song {number}"));
            tag.set_artist(artist.into());
            tag.set_album("Now 50 (Disc 1)".into());
            tag.set_track(number);
            tag.set_genre("Pop; Dance".into());
            tag.insert_text(ItemKey::FlagCompilation, "1".into());
            tag.insert_text(ItemKey::OriginalReleaseDate, "2001-11-19".into());
            tag.insert_text(ItemKey::RecordingDate, "2011".into());
            tag.insert_text(ItemKey::MusicBrainzReleaseGroupId, "9162580E-5df4-32de-80cc-f45a8d8a9b1d".into());
            if number == 1 { tag.push_picture(Picture::unchecked(jpeg.to_vec()).pic_type(PictureType::CoverFront).mime_type(MimeType::Jpeg).build()); }
            tag.save_to_path(&path, WriteOptions::default()).unwrap();
        }
        let scan = scan_tracks(&test.join("library"), Some(&cache), |_, _, _, _| {}).unwrap();
        let by_title = |title: &str| scan.tracks.iter().find(|track| track.title == title).unwrap();
        let first = by_title("Song 1");
        let second = by_title("Song 2");
        assert_eq!(first.artists, ["Madonna", "Prince"]);
        assert_eq!(first.album.as_deref(), Some("Now 50"));
        assert_eq!(first.disc_number, Some(1));
        assert_eq!(first.album_artist.as_deref(), Some(meta::VARIOUS_ARTISTS));
        assert!(first.compilation && second.compilation);
        assert_eq!(first.album_id, second.album_id);
        assert_eq!((first.year, first.release_year), (Some(2001), Some(2011)));
        assert_eq!(first.genres, ["Pop", "Dance"]);
        assert_eq!(first.release_group_mbid.as_deref(), Some("9162580e-5df4-32de-80cc-f45a8d8a9b1d"));
        assert!(first.embedded_cover && !second.embedded_cover);
        let cover = first.cover.clone().unwrap();
        assert_eq!(fs::read(&cover).unwrap(), jpeg);
        assert_eq!(second.cover.as_deref(), Some(cover.as_str()), "the album shares its only cover");
        assert!(scan.missing_covers.is_empty());
        let again = scan_tracks(&test.join("library"), Some(&cache), |_, _, _, _| {}).unwrap();
        assert_eq!(again.tracks.iter().find(|track| track.title == "Song 2").unwrap().cover.as_deref(), Some(cover.as_str()));
        fs::remove_dir_all(test).unwrap();
    }

    /// A JPEG header of the given size (the scanner only reads headers).
    fn jpeg_of(side: u16) -> Vec<u8> {
        let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x04, 0, 0, 0xff, 0xc0, 0x00, 0x11, 0x08];
        bytes.extend(side.to_be_bytes());
        bytes.extend(side.to_be_bytes());
        bytes.extend([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1, 0xff, 0xd9]);
        bytes
    }

    #[test]
    fn the_sharpest_cover_wins_and_a_soundtrack_stays_one_album() {
        use lofty::{config::WriteOptions, picture::{MimeType, Picture}, tag::{Accessor, Tag, TagExt, TagType}};
        let stamp = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let test = std::env::temp_dir().join(format!("aster-music-covers-{}-{stamp}", std::process::id()));
        let root = test.join("library");
        let cache = test.join("cache");
        // A 200 px Folder.jpg (as Windows Media Player writes) beside tracks with a 1400 px front cover.
        let album = root.join("Daft Punk").join("Discovery");
        fs::create_dir_all(&album).unwrap();
        fs::write(album.join("Folder.jpg"), jpeg_of(200)).unwrap();
        fs::write(album.join("AlbumArtSmall.jpg"), jpeg_of(75)).unwrap();
        let big = jpeg_of(1400);
        for (number, title) in [(1, "One More Time"), (2, "Aerodynamic")] {
            let path = album.join(format!("{number:02} {title}.wav"));
            fs::write(&path, wave(1)).unwrap();
            let mut tag = Tag::new(TagType::Id3v2);
            tag.set_title(title.into());
            tag.set_artist("Daft Punk".into());
            tag.set_album("Discovery".into());
            tag.set_track(number);
            tag.push_picture(Picture::unchecked(jpeg_of(300)).pic_type(PictureType::Other).mime_type(MimeType::Jpeg).build());
            tag.push_picture(Picture::unchecked(big.clone()).pic_type(PictureType::CoverFront).mime_type(MimeType::Jpeg).build());
            tag.save_to_path(&path, WriteOptions::default()).unwrap();
        }
        // A sharp cover.jpg beside the music wins over a smaller embedded picture.
        let sharp = root.join("Radiohead").join("Kid A");
        fs::create_dir_all(&sharp).unwrap();
        fs::write(sharp.join("cover.jpg"), jpeg_of(1600)).unwrap();
        fs::write(sharp.join("folder.jpg"), jpeg_of(500)).unwrap();
        fs::write(sharp.join("Radiohead - Idioteque.wav"), wave(1)).unwrap();
        // A soundtrack ripped into one folder per track artist, without album artist.
        for (number, artist) in [(1, "James Brown"), (2, "Little Richard"), (3, "James Brown"), (4, "Sister Rosetta Tharpe")] {
            let folder = root.join(artist).join("Get On Up");
            fs::create_dir_all(&folder).unwrap();
            let path = folder.join(format!("{number:02}.wav"));
            fs::write(&path, wave(1)).unwrap();
            let mut tag = Tag::new(TagType::Id3v2);
            tag.set_title(format!("Song {number}"));
            tag.set_artist(artist.into());
            tag.set_album("Get On Up: The James Brown Story".into());
            tag.set_track(number);
            tag.save_to_path(&path, WriteOptions::default()).unwrap();
        }
        let scan = scan_tracks(&root, Some(&cache), |_, _, _, _| {}).unwrap();
        let by_title = |title: &str| scan.tracks.iter().find(|track| track.title == title).unwrap();
        let cover = by_title("One More Time").cover.clone().unwrap();
        assert!(!cover.ends_with("Folder.jpg"), "the 200 px folder.jpg must not hide the embedded cover: {cover}");
        assert_eq!(fs::read(&cover).unwrap(), big, "the front cover at full size, not the small copy");
        assert_eq!(by_title("Aerodynamic").cover.as_deref(), Some(cover.as_str()));
        assert!(by_title("Idioteque").cover.as_deref().unwrap().ends_with("cover.jpg"));
        let soundtrack: Vec<&Track> = scan.tracks.iter().filter(|track| track.album.as_deref() == Some("Get On Up: The James Brown Story")).collect();
        assert_eq!(soundtrack.len(), 4);
        assert!(soundtrack.iter().all(|track| track.album_id == soundtrack[0].album_id), "one album, not one per artist");
        assert!(soundtrack.iter().all(|track| track.compilation && track.album_artist.as_deref() == Some(meta::VARIOUS_ARTISTS)));
        fs::remove_dir_all(test).unwrap();
    }

    #[test]
    fn uses_local_artwork_nfo_and_disc_folders() {
        let stamp = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let library = std::env::temp_dir().join(format!("aster-music-local-{}-{stamp}", std::process::id()));
        let artist = library.join("Pink Floyd");
        let album = artist.join("The Wall");
        for disc in ["CD1", "CD2"] { fs::create_dir_all(album.join(disc)).unwrap(); }
        fs::write(album.join("CD1").join("Pink Floyd - In the Flesh.wav"), wave(1)).unwrap();
        fs::write(album.join("CD2").join("Pink Floyd - Hey You.wav"), wave(1)).unwrap();
        fs::write(album.join("folder.jpg"), [0xff, 0xd8, 0xff, 0xe0]).unwrap();
        fs::write(album.join("album.nfo"), "<album><title>The Wall</title><genre>Rock</genre><originalreleasedate>1979-11-30</originalreleasedate></album>").unwrap();
        fs::write(artist.join("artist.jpg"), [0xff, 0xd8, 0xff, 0xe0]).unwrap();
        fs::write(artist.join("fanart.jpg"), [0xff, 0xd8, 0xff, 0xe0]).unwrap();
        fs::write(artist.join("artist.nfo"), "<artist><name>Pink Floyd</name><biography>English rock band formed in London in 1965.</biography></artist>").unwrap();
        let scan = scan_tracks(&library, None, |_, _, _, _| {}).unwrap();
        let canonical = library.canonicalize().unwrap();
        fs::remove_dir_all(&library).unwrap();
        assert_eq!(scan.tracks.len(), 2);
        let first = &scan.tracks[0];
        assert_eq!(first.album.as_deref(), Some("The Wall"));
        assert_eq!(first.album_id, scan.tracks[1].album_id);
        assert_eq!(first.album_artist.as_deref(), Some("Pink Floyd"));
        assert_eq!(first.year, Some(1979));
        assert_eq!(first.genres, ["Rock"]);
        assert!(first.cover.as_deref().unwrap().ends_with("folder.jpg"));
        assert!(first.artist_portraits["Pink Floyd"].ends_with("artist.jpg"));
        assert!(first.artist_backgrounds["Pink Floyd"].ends_with("fanart.jpg"));
        assert_eq!(scan.artists.len(), 1);
        assert!(scan.artists[0].biography.as_deref().unwrap().starts_with("English rock band"));
        assert!(scan.missing_covers.is_empty());
        assert!(canonical.is_absolute());
    }
}
