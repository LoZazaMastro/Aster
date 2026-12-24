use crate::artwork_providers::{ign_square_cover, image_size};
use crate::model::{now, Game};
use crate::store::AppState;
use futures::{stream, StreamExt};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[path = "curtain_batch_selection.rs"]
mod curtain_batch_selection;

const RETRY_MISSING: i64 = 7 * 24 * 3600;
const RETRY_ERROR: i64 = 30 * 60;
pub(crate) const MAX_IMAGE: usize = 16 * 1024 * 1024;
const PARALLEL: usize = 3;
const FLUSH_EVERY: usize = 24;
static WORKER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static BACKGROUND_QUEUED: AtomicBool = AtomicBool::new(false);
static MANUAL_REQUESTED: AtomicBool = AtomicBool::new(false);
static ACTIVE_BATCH: Mutex<Option<Arc<BatchStop>>> = Mutex::new(None);
static NEXT_CACHE_TEMP: AtomicUsize = AtomicUsize::new(0);
static LEGACY_COVER_OFFSET: AtomicUsize = AtomicUsize::new(0);

struct BatchStop {
    request_id: String,
    requested: AtomicBool,
    wake: tokio::sync::Notify,
}

struct ManualLease(Arc<BatchStop>);

impl ManualLease {
    fn acquire(request_id: String) -> Result<Self, &'static str> {
        let mut active = ACTIVE_BATCH.lock().unwrap();
        if active.is_some() { return Err("An artwork update is already running"); }
        let stop = Arc::new(BatchStop { request_id, requested: AtomicBool::new(false), wake: tokio::sync::Notify::new() });
        MANUAL_REQUESTED.store(true, Ordering::Release);
        *active = Some(stop.clone());
        Ok(Self(stop))
    }

    fn cancelled(&self) -> bool { self.0.requested.load(Ordering::Acquire) }
}

impl Drop for ManualLease {
    fn drop(&mut self) {
        let mut active = ACTIVE_BATCH.lock().unwrap();
        *active = None;
        MANUAL_REQUESTED.store(false, Ordering::Release);
    }
}

#[tauri::command]
pub(crate) fn cancel_cover_batch(request_id: String) -> bool {
    let active = ACTIVE_BATCH.lock().unwrap();
    let Some(stop) = active.as_ref().filter(|batch| batch.request_id == request_id) else { return false; };
    stop.requested.store(true, Ordering::Release);
    stop.wake.notify_one();
    true
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct SavedCovers {
    square: Attempt,
    portrait: Attempt,
    #[serde(default)]
    grid_check_after: i64,
    #[serde(default)]
    logo: Attempt,
    #[serde(default)]
    hero: Attempt,
    #[serde(default)]
    curtain: Attempt,
    #[serde(default)]
    imported_logo: bool,
    #[serde(default)]
    imported_hero: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
struct Attempt {
    identity: String,
    file: Option<String>,
    retry_at: i64,
}

impl Attempt {
    fn path(&self, identity: &str, dir: &Path) -> Option<PathBuf> {
        let name = self.file.as_deref().filter(|_| self.identity == identity)?;
        cache_name_parts(name)?;
        Some(dir.join(name))
    }

    fn due(&self, identity: &str, dir: &Path, time: i64, files: Option<&HashSet<std::ffi::OsString>>) -> bool {
        if self.identity != identity { return true; }
        if self.file.is_some() {
            return !self.path(identity, dir).is_some_and(|path| match files {
                Some(names) => path.file_name().is_some_and(|name| names.contains(&cache_file_key(name))),
                None => path.is_file(),
            });
        }
        self.retry_at <= time
    }

}

fn cache_name_parts(name: &str) -> Option<(&str, &str, &str)> {
    let (stem, extension) = name.split_once('.')?;
    let (digest, variant) = stem.split_once('-')?;
    // Older entries and batch checkpoints use the 16-digit DefaultHasher name.
    (matches!(digest.len(), 16 | 64) && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        && matches!(variant, "square" | "portrait" | "logo" | "hero" | "curtain")
        && matches!(extension, "jpg" | "png" | "webp")).then_some((digest, variant, extension))
}

/// Whether this lowercase file name is one of the downloaded covers' (art_cleanup.rs).
pub(crate) fn is_cache_name(name: &str) -> bool {
    cache_name_parts(name).is_some()
}

fn stable_cache_name(id: &str, identity: &str, variant: &str, extension: &str, bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(b"Aster cover cache v1\0");
    for field in [id.as_bytes(), identity.as_bytes(), bytes] {
        digest.update((field.len() as u64).to_be_bytes());
        digest.update(field);
    }
    format!("{:x}-{variant}.{extension}", digest.finalize())
}

fn read_cache_image(path: &Path) -> Option<Vec<u8>> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || !(1..=MAX_IMAGE as u64).contains(&metadata.len()) { return None; }
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(MAX_IMAGE as u64 + 1).read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_IMAGE).then_some(bytes)
}

#[cfg(windows)]
fn move_new_cache_file(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let directory = std::fs::canonicalize(source.parent().expect("cache file directory"))?;
    let absolute = |path: &Path| directory.join(path.file_name().expect("cache file name"))
        .as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
    // Same-directory move without replacement also works on Windows volumes without hard links.
    let (source, target) = (absolute(source), absolute(target));
    if unsafe { MoveFileW(source.as_ptr(), target.as_ptr()) } != 0 { Ok(()) }
    else { Err(io::Error::last_os_error()) }
}

#[cfg(not(windows))]
fn move_new_cache_file(source: &Path, target: &Path) -> io::Result<()> {
    std::fs::hard_link(source, target)
}

fn store_cache_image(dir: &Path, name: &str, bytes: &[u8]) -> bool {
    let target = dir.join(name);
    let same_content = || read_cache_image(&target).as_deref() == Some(bytes);
    if std::fs::symlink_metadata(&target).is_ok() { return same_content(); }
    let temp = dir.join(format!(".cover-{}-{}.tmp", std::process::id(), NEXT_CACHE_TEMP.fetch_add(1, Ordering::Relaxed)));
    let Ok(mut file) = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp) else { return false; };
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let published = written.and_then(|_| move_new_cache_file(&temp, &target)).is_ok();
    let _ = std::fs::remove_file(temp);
    // Another writer may already have published these exact bytes. Never replace a different file.
    published || same_content()
}

fn link_legacy_cache_image(dir: &Path, id: &str, attempt: &Attempt) -> Option<String> {
    let old_name = attempt.file.as_deref()?;
    let (digest, variant, extension) = cache_name_parts(old_name)?;
    if digest.len() != 16 { return None; }
    let legacy = dir.join(old_name);
    let bytes = read_cache_image(&legacy)?;
    let name = stable_cache_name(id, &attempt.identity, variant, extension, &bytes);
    let target = dir.join(&name);
    // Keep old URLs and checkpoints alive, and keep only one copy of the image data.
    (std::fs::hard_link(legacy, &target).is_ok() || read_cache_image(&target).as_deref() == Some(bytes.as_slice()))
        .then_some(name)
}

fn migrate_legacy_cache(state: &AppState, dir: &Path) -> bool {
    let jobs = {
        let cache = state.cache.lock().unwrap();
        let variants = [Variant::Square, Variant::Vertical, Variant::Logo, Variant::Hero, Variant::Curtain];
        let entries = cache.covers.iter().flat_map(|(id, saved)| {
            variants.into_iter().filter_map(move |variant| {
                let attempt = variant.cached(saved);
                let name = attempt.file.as_deref()?;
                let (digest, kind, _) = cache_name_parts(name)?;
                (digest.len() == 16 && kind == variant.cache_name()).then_some((id, variant, attempt, cache_file_key(name.as_ref())))
            })
        }).collect::<Vec<_>>();
        let mut seen = HashSet::new();
        let mut shared = HashSet::new();
        for (_, _, _, name) in &entries {
            if !seen.insert(name) { shared.insert(name); }
        }
        // A shared 64-bit file may have collided. Keep it usable, without certifying it for either entry.
        let entries = entries.iter().filter(|(_, _, _, name)| !shared.contains(name)).collect::<Vec<_>>();
        if entries.is_empty() { return false; }
        let start = LEGACY_COVER_OFFSET.fetch_add(FLUSH_EVERY, Ordering::Relaxed) % entries.len();
        entries.iter().cycle().skip(start).take(FLUSH_EVERY.min(entries.len()))
            .map(|(id, variant, attempt, _)| (id.to_string(), *variant, (**attempt).clone())).collect::<Vec<_>>()
    };
    let updates: Vec<_> = jobs.into_iter().take_while(|_| !MANUAL_REQUESTED.load(Ordering::Acquire)).filter_map(|(id, variant, previous)| {
        let name = link_legacy_cache_image(dir, &id, &previous)?;
        Some((id, variant, previous, name))
    }).collect();
    if updates.is_empty() { return false; }
    let mut cache = state.cache.lock().unwrap();
    let mut changed = false;
    for (id, variant, previous, name) in updates {
        let Some(current) = cache.covers.get_mut(&id).map(|saved| variant.cached_mut(saved)) else { continue; };
        if *current == previous {
            current.file = Some(name);
            changed = true;
        }
    }
    if changed { state.save_cache(&cache); }
    changed
}

fn portrait_identity(game: &Game) -> String {
    with_association(game, game.art.cover.first().cloned().unwrap_or_else(|| format!("{}:{}", game.source, game.source_id)))
}

fn square_identity(game: &Game) -> String {
    with_association(game, game.catalog_title().to_owned())
}

fn art_identity(game: &Game) -> String {
    with_association(game, format!("{}:{}:{:?}:{}", game.source, game.source_id, game.catalog_edition_id, game.catalog_title()))
}

fn curtain_identity(game: &Game) -> String {
    let identity = art_identity(game);
    if is_emulated(game) { format!("console-curtain-v1|{identity}") } else { identity }
}

fn with_association(game: &Game, identity: String) -> String {
    if is_emulated(game) {
        return format!("emulation-v2:{}:{:?}|{identity}", game.artwork_console().unwrap_or_default(), game.emulation_association_id);
    }
    match &game.catalog_identity {
        Some(entry) => format!("association:{entry}|{identity}"),
        None => identity,
    }
}

impl SavedCovers {
    pub(crate) fn apply(&self, game: &mut Game, dir: &Path, manual_square: bool, manual_portrait: bool,
        manual_logo: bool, manual_hero: bool) {
        if let Some(path) = self.curtain.path(&curtain_identity(game), dir).filter(|path| path.is_file()) {
            game.art.launch_background = Some(path.to_string_lossy().into_owned());
        }
        if let Some(path) = self.square.path(&square_identity(game), dir) {
            let at = usize::from(manual_square && !game.art.square_cover.is_empty());
            game.art.square_cover.insert(at, path.to_string_lossy().into_owned());
        }
        if !manual_portrait && !(is_emulated(game) && crate::emulation_review_artwork::has_original_cover(&game.art)) {
            if let Some(path) = self.portrait.path(&portrait_identity(game), dir) {
                game.art.cover.insert(0, path.to_string_lossy().into_owned());
            }
        }
        if !manual_logo {
            if let Some(path) = self.logo.path(&art_identity(game), dir) {
                let path = path.to_string_lossy().into_owned();
                if self.imported_logo || can_probe_logo(game) { game.art.logo.insert(0, path); }
            }
        }
        if !manual_hero && !(is_emulated(game) && crate::emulation_review_artwork::has_prepared_background(&game.art)) {
            if let Some(path) = self.hero.path(&art_identity(game), dir) {
                let path = path.to_string_lossy().into_owned();
                if self.imported_hero { game.art.hero.insert(0, path); }
                else if can_probe_hero(game) {
                    // Keep a real existing background ahead of this fallback and screenshots after it.
                    let (mut art, screenshots): (Vec<_>, Vec<_>) = std::mem::take(&mut game.art.hero)
                        .into_iter().partition(|url| !hero_fallback(game, url));
                    art.push(path);
                    art.extend(screenshots);
                    game.art.hero = art;
                }
            }
        }
    }
}

pub(crate) fn trusted_portrait(raw: &str) -> Option<Url> {
    const DOMAINS: &[&str] = &[
        "steamstatic.com", "steamusercontent.com", "akamaihd.net", "steamgriddb.com",
        "gog-statics.com", "epicgames.com", "unrealengine.com", "images-eds-ssl.xboxlive.com",
        "store-images.s-microsoft.com", "microsoft.com", "ignimgs.com", "playstation.net", "playstation.com",
        "sonyentertainmentnetwork.com", "assets.iisu.network", "images.igdb.com", "nintendo.com", "nintendo.net", "xboxlive.com",
        "images.launchbox-app.com", "alphacoders.com",
    ];
    let url = Url::parse(raw).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https" && url.port().is_none() && url.username().is_empty() && url.password().is_none()
        && DOMAINS.iter().any(|domain| host == *domain || host.strip_suffix(domain).is_some_and(|prefix| prefix.ends_with('.'))))
        .then_some(url)
}

fn portrait_extension(bytes: &[u8]) -> Option<&'static str> {
    let (width, height, mime) = image_size(bytes)?;
    if width < 64 || height <= width || height > 4096 || u64::from(height) > 2 * u64::from(width) { return None; }
    match mime {
        "image/jpeg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/webp" => Some("webp"),
        _ => None,
    }
}

fn store_grid(bytes: &[u8]) -> Option<&'static str> {
    let (600, 900, _) = image_size(bytes)? else { return None };
    portrait_extension(bytes)
}

fn standard_poster(bytes: &[u8]) -> bool {
    image_size(bytes).is_some_and(|(w, h, _)| w >= 600 && u64::from(w) * 3 == u64::from(h) * 2)
}

fn store_game(game: &Game) -> bool {
    !game.is_app() && !is_emulated(game) && game.source != "custom"
}

async fn grid_poster(http: &Client, key: &str, game: &Game) -> Result<Option<Image>, crate::failure::Failure> {
    if key.is_empty() || !store_game(game) { return Ok(None); }
    let choices = crate::art::store_grid_choices(key, automatic_store_path(game),
        matched_steam_id(game), game.catalog_title()).await?;
    let urls = choices.into_iter().filter(|item| !item.animated && !item.sensitive_motion
        && item.width == Some(600) && item.height == Some(900)).map(|item| item.url).collect::<Vec<_>>();
    fetch_image(http, &urls, sgdb_image, store_grid, true).await.map_err(|_| crate::art::SGDB_UNREACHABLE)
}

fn steam_portrait_extension(bytes: &[u8]) -> Option<&'static str> {
    let extension = portrait_extension(bytes)?;
    let (width, height, _) = image_size(bytes)?;
    if matches!((width, height), (600, 900) | (1200, 1800)) && matches!(extension, "jpg" | "png") {
        let cover = image::load_from_memory(bytes).ok()?.to_rgb8();
        if steam_generated_capsule(&cover) { return None; }
    }
    Some(extension)
}

fn steam_generated_capsule(cover: &image::RgbImage) -> bool {
    let (width, height) = cover.dimensions();
    let step = (width / 120).max(1);
    let columns = (step * 3..width - step * 3).step_by(step as usize);
    let row_difference = |row: u32, horizontal: bool| {
        let mut sum = 0;
        for column in columns.clone() {
            let pixel = cover.get_pixel(column, row);
            let beside = if horizontal { cover.get_pixel(column - step, row) } else { cover.get_pixel(column, row - 1) };
            sum += pixel.0.iter().zip(beside.0).map(|(&a, b)| u32::from(a.abs_diff(b))).sum::<u32>();
        }
        f64::from(sum) / (3 * columns.len()) as f64
    };
    let rows = |from: u32, to: u32| height * from / 1000..height * to / 1000;
    let detail = |from, to| {
        let sample = rows(from, to).step_by(step as usize);
        let count = sample.len();
        sample.map(|row| row_difference(row, true)).sum::<f64>() / count as f64
    };
    let seam = |from, to| rows(from, to).map(|row| row_difference(row, false)).fold(0.0, f64::max);
    // Steam's fallback places an old landscape capsule over a full-width blurred fill.
    // Require both seams at the template positions and noticeably softer outer regions.
    let fill = detail(25, 105).max(detail(560, 900));
    let banner = detail(200, 400);
    fill < 6.0 && banner > 9.0 && banner > 3.0 * fill
        && seam(130, 160) > 12.0 && seam(445, 480) > 12.0
}

async fn local_image(candidate: &Path, roots: &[PathBuf], format: impl Fn(&[u8]) -> Option<&'static str>) -> Option<Image> {
    let path = tokio::fs::canonicalize(candidate).await.ok()?;
    if !roots.iter().any(|root| path.starts_with(root)) { return None; }
    let file = tokio::fs::File::open(path).await.ok()?;
    let metadata = file.metadata().await.ok()?;
    if !metadata.is_file() || metadata.len() > MAX_IMAGE as u64 { return None; }
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE as u64 + 1).read_to_end(&mut bytes).await.ok()?;
    if bytes.len() > MAX_IMAGE { return None; }
    let extension = format(&bytes)?;
    Some((bytes, extension))
}

type Image = (Vec<u8>, &'static str);

async fn local_cover_roots(state: &AppState) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for root in std::iter::once(state.art_dir()).chain(crate::library::steam::art_cache_root()) {
        if let Ok(path) = tokio::fs::canonicalize(root).await { roots.push(path); }
    }
    roots
}

async fn existing_portrait(http: &Client, candidates: &[String], roots: &[PathBuf], format: fn(&[u8]) -> Option<&'static str>) -> Result<Option<(Image, bool)>, ()> {
    let mut unavailable = false;
    for (index, candidate) in candidates.iter().take(6).enumerate() {
        let path = Path::new(candidate);
        let image = if path.is_absolute() { Ok(local_image(path, roots, format).await) }
            else { fetch_image(http, std::slice::from_ref(candidate), trusted_portrait, format, false).await };
        match image {
            Ok(Some(image)) => return Ok(Some((image, index == 0))),
            Ok(None) => {},
            Err(()) => unavailable = true,
        }
    }
    if unavailable { Err(()) } else { Ok(None) }
}

async fn fetch_image(
    http: &Client, candidates: &[String], trusted: fn(&str) -> Option<Url>, extension: impl Fn(&[u8]) -> Option<&'static str>,
    verify_missing: bool,
) -> Result<Option<Image>, ()> {
    let mut transient = false;
    for url in candidates.iter().filter_map(|raw| trusted(raw)).take(6) {
        let Ok(mut response) = crate::art::send_art_read(http.get(url).header("Accept", "image/jpeg,image/png,image/webp")).await else {
            transient = true;
            continue;
        };
        if !response.status().is_success() {
            let status = response.status().as_u16();
            transient |= response.status().is_server_error() || status == 429
                || verify_missing && !matches!(status, 404 | 410);
            continue;
        }
        if response.content_length().is_some_and(|size| size > MAX_IMAGE as u64) {
            transient |= verify_missing;
            continue;
        }
        let mut bytes = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) if bytes.len() + chunk.len() <= MAX_IMAGE => bytes.extend_from_slice(&chunk),
                Ok(None) => break,
                Err(_) => { transient = true; bytes.clear(); break; }
                _ => { transient |= verify_missing; bytes.clear(); break; }
            }
        }
        if let Some(extension) = extension(&bytes) { return Ok(Some((bytes, extension))); }
    }
    if transient { Err(()) } else { Ok(None) }
}

async fn record(
    dir: &Path, id: &str, variant: &str, identity: String,
    image: Result<Option<(Vec<u8>, &'static str)>, ()>,
) -> Attempt {
    let mut result = Attempt { identity, file: None, retry_at: now() + RETRY_MISSING };
    match image {
        Ok(Some((bytes, extension))) => {
            let name = stable_cache_name(id, &result.identity, variant, extension, &bytes);
            let directory = dir.to_owned();
            let stored = tokio::task::spawn_blocking(move || store_cache_image(&directory, &name, &bytes).then_some(name)).await;
            if let Ok(Some(name)) = stored {
                result.file = Some(name);
            } else {
                result.retry_at = now() + RETRY_ERROR;
            }
        }
        Err(()) => result.retry_at = now() + RETRY_ERROR,
        Ok(None) => {}
    }
    result
}

fn cache_file_key(name: &std::ffi::OsStr) -> std::ffi::OsString {
    if cfg!(windows) { name.to_ascii_lowercase() } else { name.to_owned() }
}

fn cache_files(dir: &Path) -> std::io::Result<HashSet<std::ffi::OsString>> {
    let mut files = HashSet::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_file() || kind.is_symlink() && entry.path().is_file() {
            files.insert(cache_file_key(&entry.file_name()));
        }
    }
    Ok(files)
}

pub(crate) fn schedule(app: AppHandle) {
    static EMULATED_CURTAINS_QUEUED: AtomicBool = AtomicBool::new(false);
    if crate::isolated_data_dir().is_none() && !EMULATED_CURTAINS_QUEUED.swap(true, Ordering::AcqRel) {
        schedule_art_variants(app.clone(), None, &[Variant::Curtain]);
    }
    if MANUAL_REQUESTED.load(Ordering::Acquire) || BACKGROUND_QUEUED.swap(true, Ordering::AcqRel) { return; }
    tauri::async_runtime::spawn(async move {
        let _worker = WORKER.lock().await;
        // A running pass can leave at most one follow-up for newly discovered games.
        BACKGROUND_QUEUED.store(false, Ordering::Release);
        if MANUAL_REQUESTED.load(Ordering::Acquire) { return; }
        let state = app.state::<AppState>();
        let dir = state.art_dir().join("cover-cache");
        if tokio::fs::create_dir_all(&dir).await.is_err() { return; }
        let prepare_app = app.clone();
        let prepare_dir = dir.clone();
        let Ok(work) = tauri::async_runtime::spawn_blocking(move || {
            let state = prepare_app.state::<AppState>();
            if migrate_legacy_cache(&state, &prepare_dir) {
                let _ = prepare_app.emit("cover-cache-updated", ());
            }
            let games = crate::snapshot_inner(&state, false);
            let files = cache_files(&prepare_dir).ok();
            let cache = state.cache.lock().unwrap();
            let mut existing = cache.covers.clone();
            let time = now();
            let user = state.user.lock().unwrap();
            let connected = !user.settings.steamgriddb_key.trim().is_empty();
            let mut work = games.into_iter().filter(|game| !game.is_app() && !game.hidden).filter_map(|game| {
                let saved = existing.remove(&game.id).unwrap_or_default();
                let square = game.art.square_cover.is_empty() && saved.square.due(&square_identity(&game), &prepare_dir, time, files.as_ref());
                let portrait = game.art.cover.first().is_some_and(|first| first.starts_with("https://"))
                    && saved.portrait.due(&portrait_identity(&game), &prepare_dir, time, files.as_ref())
                    && game.art.cover.iter().any(|candidate| trusted_portrait(candidate).is_some());
                let automatic = !game.custom_cover && crate::saved_artwork(&user, &crate::artwork_keys(&cache, &game.id, Some(&game)), "cover").is_none();
                let check_grid = automatic && connected && store_game(&game)
                    && (portrait || saved.grid_check_after <= time || saved.portrait.identity != portrait_identity(&game)
                        || (saved.portrait.file.is_some() && saved.portrait.due(&portrait_identity(&game), &prepare_dir, time, files.as_ref())));
                let portrait = automatic && portrait;
                (square || portrait || check_grid).then_some((game, saved, square, portrait, check_grid))
            }).collect::<Vec<_>>();
            drop(user);
            drop(cache);
            work.sort_by_key(|(game, ..)| (!game.installed, !game.favorite, std::cmp::Reverse(game.last_played)));
            work
        }).await else { return; };
        if work.is_empty() || MANUAL_REQUESTED.load(Ordering::Acquire) { return; }
        let Ok(http) = Client::builder().user_agent("Aster Artwork")
            .timeout(Duration::from_secs(8)).redirect(reqwest::redirect::Policy::none()).build() else { return; };
        let sgdb_key = state.user.lock().unwrap().settings.steamgriddb_key.trim().to_owned();
        let roots = local_cover_roots(&state).await;
        let grid_paused = AtomicBool::new(false);
        let mut jobs = stream::iter(work).map(|(game, mut saved, square, portrait, check_grid)| {
            let grid_paused = &grid_paused;
            let roots = &roots;
            let http = &http;
            let dir = &dir;
            let key = &sgdb_key;
            let state = &state;
            async move {
                if MANUAL_REQUESTED.load(Ordering::Acquire) { return None; }
                let get_square = async {
                    if !square { return None; }
                    let key = if grid_paused.load(Ordering::Relaxed) { "" } else { key };
                    let result = fetched_square(http, state, key, &game).await.map_err(|_| ());
                    Some(record(dir, &game.id, "square", square_identity(&game), result).await)
                };
                let get_portrait = async {
                    if !portrait && !check_grid { return (None, 0); }
                    let format: fn(&[u8]) -> Option<&'static str> = if game.source == "steam" { steam_portrait_extension } else { portrait_extension };
                    let identity = portrait_identity(&game);
                    let cached = saved.portrait.path(&identity, dir);
                    let mut cached_missing = false;
                    let mut result = if portrait {
                        fetch_image(http, &game.art.cover, trusted_portrait, format, false).await
                    } else {
                        let mut local = match cached {
                            Some(path) => local_image(&path, roots, format).await,
                            None => None,
                        };
                        cached_missing = saved.portrait.file.is_some() && local.is_none();
                        if local.is_none() {
                            if let Some(path) = game.art.cover.first().map(Path::new).filter(|path| path.is_absolute()) {
                                local = local_image(path, roots, format).await;
                            }
                        }
                        Ok(local)
                    };
                    let mut next = 0;
                    let mut write = portrait;
                    if check_grid {
                        let mut standard = result.as_ref().ok().and_then(Option::as_ref).is_some_and(|(data, _)| standard_poster(data));
                        // Steam's library cache can hold its own cover at 300×450 only. Fetch the same
                        // cover from Steam's CDN at full size before reaching for a community grid:
                        // the store cover stays unless the person picked another (Andrea, 21 Dec).
                        if !standard && game.source == "steam" {
                            if let Some(appid) = steam_id(&game) {
                                let cdn = crate::library::steam_cdn_art(appid).cover;
                                if let Ok(Some(image)) = fetch_image(http, &cdn, trusted_portrait, format, false).await {
                                    if standard_poster(&image.0) {
                                        result = Ok(Some(image));
                                        write = true;
                                        standard = true;
                                    }
                                }
                            }
                        }
                        if standard {
                            next = i64::MAX;
                        } else {
                            let grid = if grid_paused.load(Ordering::Relaxed) || key.is_empty() {
                                Err(crate::failure::Failure::from(""))
                            } else { grid_poster(http, key, &game).await };
                            match grid {
                                Ok(Some(grid)) => { result = Ok(Some(grid)); next = i64::MAX; write = true; }
                                Ok(None) => next = now() + RETRY_MISSING,
                                Err(error) => {
                                    if crate::art::sgdb_stops_for_now(&error) {
                                        grid_paused.store(true, Ordering::Relaxed);
                                    }
                                    next = now() + RETRY_ERROR;
                                }
                            }
                        }
                    }
                    if !write {
                        if saved.portrait.identity != identity || cached_missing {
                            return (Some(Attempt { identity, file: None, retry_at: next }), next);
                        }
                        return (None, next);
                    }
                    let attempt = record(dir, &game.id, "portrait", identity, result).await;
                    if next == i64::MAX && attempt.file.is_none() {
                        next = now() + RETRY_ERROR;
                        if !portrait && !cached_missing && saved.portrait.file.is_some() && saved.portrait.identity == attempt.identity {
                            return (None, next);
                        }
                    }
                    (Some(attempt), next)
                };
                let (new_square, (new_portrait, next)) = tokio::join!(get_square, get_portrait);
                if portrait || check_grid { saved.grid_check_after = next; }
                let changed = new_square.as_ref().is_some_and(|entry| entry.file.is_some())
                    || new_portrait.as_ref().is_some_and(|entry| entry.file.is_some());
                if let Some(entry) = new_square { saved.square = entry; }
                if let Some(entry) = new_portrait { saved.portrait = entry; }
                Some((game.id, game.catalog_identity, saved, changed))
            }
        }).buffer_unordered(PARALLEL);
        let mut pending = Vec::with_capacity(FLUSH_EVERY);
        while let Some(entry) = jobs.next().await {
            if let Some(entry) = entry {
                pending.push(entry);
                if pending.len() == FLUSH_EVERY { flush(&app, &state, &mut pending); }
            }
        }
        flush(&app, &state, &mut pending);
    });
}

type PendingCover = (String, Option<String>, SavedCovers, bool);

fn current_catalog(user: &crate::store::UserData, id: &str, expected: Option<&str>) -> bool {
    let active = crate::local_metadata::is_local(id).then(|| user.meta.get(id)
        .and_then(|meta| meta.association.as_ref()).map(crate::local_metadata::association_key)).flatten();
    active.as_deref() == expected
}

fn flush(app: &AppHandle, state: &AppState, pending: &mut Vec<PendingCover>) {
    if pending.is_empty() { return; }
    let changed = {
        let mut cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        pending.retain(|(id, entry, _, _)| current_catalog(&user, id, entry.as_deref()));
        if pending.is_empty() { return; }
        let changed = pending.iter().any(|(_, _, _, changed)| *changed);
        cache.covers.extend(pending.drain(..).map(|(id, _, saved, _)| (id, saved)));
        state.save_cache(&cache);
        changed
    };
    if changed { let _ = app.emit("cover-cache-updated", ()); }
}


#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CoverBatchProgress {
    variant: String,
    total: usize,
    checked: usize,
    updated: usize,
    skipped: usize,
    already_available: usize,
    protected: usize,
    missing: usize,
    failed: usize,
    issues: Vec<BatchIssue>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unavailable_sources: Vec<&'static str>,
    installed_only: bool,
    cancelled: bool,
    resumable: bool,
}

#[derive(Clone, Serialize)]
struct BatchIssue { title: String, reason: String, provider: Option<String> }

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum BatchAction { Inspect, Start, Resume }

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum BatchOutcome { Updated, Available, Protected, Missing, Failed }

impl CoverBatchProgress {
    fn count(&mut self, outcome: BatchOutcome) {
        self.checked += 1;
        match outcome {
            BatchOutcome::Updated => self.updated += 1,
            BatchOutcome::Available => self.already_available += 1,
            BatchOutcome::Protected => self.protected += 1,
            BatchOutcome::Missing => self.missing += 1,
            BatchOutcome::Failed => self.failed += 1,
        }
        self.skipped = self.already_available + self.protected;
    }
}

type BatchCatalog = BTreeMap<String, String>;

#[derive(Deserialize, Serialize)]
struct BatchCompletion {
    outcome: BatchOutcome,
    asset: Option<Attempt>,
}

#[derive(Deserialize, Serialize)]
struct BatchCheckpoint {
    version: u8,
    variant: String,
    catalog: BatchCatalog,
    completed: BTreeMap<String, BatchCompletion>,
}

const MAX_CHECKPOINT: u64 = 8 * 1024 * 1024;

impl BatchCheckpoint {
    async fn read(path: &Path, variant: Variant, catalog: &BatchCatalog) -> Option<Self> {
        let mut bytes = Vec::new();
        tokio::fs::File::open(path).await.ok()?.take(MAX_CHECKPOINT + 1).read_to_end(&mut bytes).await.ok()?;
        if bytes.len() as u64 > MAX_CHECKPOINT { return None; }
        let checkpoint: Self = serde_json::from_slice(&bytes).ok()?;
        (checkpoint.version == 1 && checkpoint.variant == variant.name() && &checkpoint.catalog == catalog).then_some(checkpoint)
    }

    async fn save(&self, path: &Path) -> Result<(), ()> {
        let bytes = serde_json::to_vec(self).map_err(|_| ())?;
        if bytes.len() as u64 > MAX_CHECKPOINT { return Err(()); }
        let temporary = path.with_extension("json.tmp");
        let mut file = tokio::fs::File::create(&temporary).await.map_err(|_| ())?;
        file.write_all(&bytes).await.map_err(|_| ())?;
        file.sync_all().await.map_err(|_| ())?;
        drop(file);
        tokio::fs::rename(temporary, path).await.map_err(|_| ())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Variant { Vertical, Square, Logo, Hero, Curtain }

impl Variant {
    fn parse(value: &str) -> Result<Self, &'static str> {
        match value { "vertical" => Ok(Self::Vertical), "square" => Ok(Self::Square), "logo" => Ok(Self::Logo), "hero" => Ok(Self::Hero), "curtain" => Ok(Self::Curtain), _ => Err("Unknown cover shape") }
    }

    fn name(self) -> &'static str {
        match self { Self::Vertical => "vertical", Self::Square => "square", Self::Logo => "logo", Self::Hero => "hero", Self::Curtain => "curtain" }
    }

    fn cache_name(self) -> &'static str {
        match self { Self::Vertical => "portrait", _ => self.name() }
    }

    fn identity(self, game: &Game) -> String {
        match self {
            Self::Vertical => portrait_identity(game),
            Self::Square => square_identity(game),
            Self::Logo | Self::Hero => art_identity(game),
            Self::Curtain => curtain_identity(game),
        }
    }

    fn cached(self, saved: &SavedCovers) -> &Attempt {
        match self {
            Self::Vertical => &saved.portrait,
            Self::Square => &saved.square,
            Self::Logo => &saved.logo,
            Self::Hero => &saved.hero,
            Self::Curtain => &saved.curtain,
        }
    }

    fn cached_mut(self, saved: &mut SavedCovers) -> &mut Attempt {
        match self {
            Self::Vertical => &mut saved.portrait,
            Self::Square => &mut saved.square,
            Self::Logo => &mut saved.logo,
            Self::Hero => &mut saved.hero,
            Self::Curtain => &mut saved.curtain,
        }
    }
}

impl BatchCompletion {
    fn restore(&self, variant: Variant, saved: &mut SavedCovers, dir: &Path, identity: &str) -> Option<bool> {
        if matches!(self.outcome, BatchOutcome::Protected | BatchOutcome::Failed) { return None; }
        if self.outcome != BatchOutcome::Updated { return Some(false); }
        let asset = self.asset.as_ref()?;
        if !asset.path(identity, dir).is_some_and(|path| path.is_file()) { return None; }
        let current = variant.cached_mut(saved);
        if current.path(identity, dir).is_some_and(|path| path.is_file())
            && (current.file == asset.file || current.retry_at > asset.retry_at) {
            return Some(false);
        }
        *current = asset.clone();
        Some(true)
    }
}

fn selected_cover_is_manual(meta: Option<&crate::store::GameMeta>, variant: Variant) -> bool {
    meta.is_some_and(|meta| match variant {
        Variant::Vertical => !meta.art.cover.is_empty(),
        Variant::Square => !meta.art.square_cover.is_empty(),
        Variant::Logo => !meta.art.logo.is_empty(),
        Variant::Hero => !meta.art.hero.is_empty(),
        Variant::Curtain => false,
    })
}

fn manual_art(user: &crate::store::UserData, id: &str, variant: Variant) -> bool {
    if variant != Variant::Curtain { return selected_cover_is_manual(user.meta.get(id), variant); }
    user.settings.aster.as_ref().and_then(|prefs| prefs.get("gameMedia"))
        .and_then(|games| games.get(id)).and_then(|prefs| prefs.pointer("/curtain/background"))
        .and_then(serde_json::Value::as_str).is_some_and(|path| !path.trim().is_empty())
}

fn eligible_for_batch(game: &Game) -> bool {
    !game.is_app() && !game.hidden
}

fn steam_id(game: &Game) -> Option<u32> {
    game.source_id.parse::<u32>().ok().filter(|id| *id > 0)
}

fn generated_steam_asset(game: &Game, url: &str, names: &[&str]) -> bool {
    let native_id = (game.source == "steam").then(|| steam_id(game)).flatten();
    let ids = [game.catalog_edition_id, game.steam_app_id, native_id];
    url.strip_prefix("https://cdn.cloudflare.steamstatic.com/steam/apps/")
        .and_then(|path| path.split_once('/'))
        .is_some_and(|(id, name)| {
            names.contains(&name) && id.parse::<u32>().ok().is_some_and(|id| ids.contains(&Some(id)))
        })
}

fn can_probe_logo(game: &Game) -> bool {
    game.art.logo.iter().all(|url| generated_steam_asset(game, url, &["logo.png"]))
}

fn screenshot_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else { return false; };
    let path = url.path().to_ascii_lowercase();
    path.split('/').any(|name| matches!(name, "screenshot" | "screenshots"))
        || path.rsplit('/').next().is_some_and(|file| file.starts_with("ss_"))
}

fn hero_fallback(game: &Game, url: &str) -> bool {
    screenshot_url(url) || generated_steam_asset(game, url, &["header.jpg"])
}

fn can_probe_hero(game: &Game) -> bool {
    game.art.hero.iter().all(|url| hero_fallback(game, url)
        || generated_steam_asset(game, url, &["library_hero.jpg"]))
}

fn sgdb_image(raw: &str) -> Option<Url> {
    trusted_portrait(raw).filter(|url| url.host_str().is_some_and(|host| host == "steamgriddb.com" || host.ends_with(".steamgriddb.com")))
}

fn native_cover_url(raw: &str) -> Option<Url> {
    let url = trusted_portrait(raw)?;
    let host = url.host_str()?;
    let domains = ["store-images.s-microsoft.com", "store-images.microsoft.com", "xboxlive.com",
        "gog-statics.com", "epicgames.com", "unrealengine.com"];
    domains.iter().any(|domain| host == *domain || host.strip_suffix(domain)
        .is_some_and(|prefix| prefix.ends_with('.'))).then_some(url)
}
fn asset_extension(bytes: &[u8]) -> Option<&'static str> {
    asset_extension_up_to(bytes, 4096)
}

fn asset_extension_up_to(bytes: &[u8], limit: u32) -> Option<&'static str> {
    let (width, height, mime) = image_size(bytes)?;
    if !(8..=limit).contains(&width) || !(8..=limit).contains(&height) { return None; }
    match mime {
        "image/jpeg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/webp" => Some("webp"),
        _ => None,
    }
}

fn square_extension(bytes: &[u8]) -> Option<&'static str> {
    let (width, height, _) = image_size(bytes)?;
    (width >= 64 && width == height).then(|| asset_extension(bytes)).flatten()
}

fn emulated_square_extension(bytes: &[u8]) -> Option<&'static str> {
    let (width, height, _) = image_size(bytes)?;
    (width == height).then(|| asset_extension_up_to(bytes, 8192)).flatten()
}

fn hero_extension(bytes: &[u8]) -> Option<&'static str> {
    let (width, height, _) = image_size(bytes)?;
    (width >= 128 && width > height).then(|| asset_extension(bytes)).flatten()
}

fn is_emulated(game: &Game) -> bool {
    game.emulated_title_path.is_some() || game.id.starts_with("custom:emu-")
}

async fn fetched_square(http: &Client, state: &AppState, key: &str, game: &Game) -> Result<Option<Image>, String> {
    if is_emulated(game) {
        let Some(console) = game.artwork_console() else { return Ok(None); };
        let ign = crate::artwork_providers::ign_square_cover_for_console(http, game.catalog_title(), console).await;
        if matches!(&ign, Ok(Some(_))) { return ign; }
        let steam = if key.is_empty() { Ok(None) } else { async {
            let options = crate::art::emulation_art_choices(key, "square_cover", game.catalog_title(), console).await?;
            let urls = options.into_iter().filter(|option| !option.animated && !option.sensitive_motion)
                .map(|option| option.url).collect::<Vec<_>>();
            fetch_image(http, &urls, sgdb_image, emulated_square_extension, true).await
                .map_err(|_| "Could not reach SteamGridDB".to_owned())
        }.await };
        if matches!(&steam, Ok(Some(_))) { return steam; }
        let iidb = crate::artwork_providers::iidb_console_box_art(http, state, game.catalog_title(), console).await;
        let iidb = match iidb {
            Ok(urls) => fetch_image(http, &urls, trusted_portrait, square_extension, true).await
                .map_err(|_| "Could not reach iiDB".to_owned()),
            Err(error) => Err(error),
        };
        if matches!(&iidb, Ok(Some(_))) { return iidb; }
        return steam.and(ign).and(iidb);
    }
    // Native catalogs already supply square box art for some editions, notably
    // delisted Xbox demos. Reuse the actual cover when its bytes verify as square.
    let store_image = fetch_image(http, &game.art.cover, native_cover_url, square_extension, false).await;
    if let Ok(Some(image)) = store_image { return Ok(Some(image)); }
    let ign = ign_square_cover(http, game.catalog_title()).await;
    if ign.as_ref().is_ok_and(|image| image.is_some()) || key.is_empty() { return ign; }
    let id = matched_steam_id(game);
    let options = crate::art::exact_missing_art_choices(key, "square_cover", automatic_store_path(game), id, game.catalog_title()).await?;
    let urls = options.into_iter().map(|option| option.url).collect::<Vec<_>>();
    fetch_image(http, &urls, sgdb_image, square_extension, true).await.map_err(|_| "Could not reach SteamGridDB")?.map_or(ign, |image| Ok(Some(image)))
}

fn automatic_store_path(game: &Game) -> Option<String> {
    if game.catalog_edition_id.is_some() { return None; }
    crate::art::sgdb_store_path(&game.source, &game.source_id)
}

fn matched_steam_id(game: &Game) -> Option<u32> {
    game.catalog_edition_id.or_else(|| (game.source == "steam").then(|| steam_id(game)).flatten()).or(game.steam_app_id)
}

async fn missing_art(http: &Client, key: &str, game: &Game, variant: Variant) -> Result<Option<Image>, String> {
    if variant == Variant::Vertical && store_game(game) { return grid_poster(http, key, game).await.map_err(String::from); }
    let id = matched_steam_id(game);
    let kind = if variant == Variant::Vertical { "cover" } else { variant.name() };
    let choices = if key.is_empty() { vec![] } else if is_emulated(game) {
        let Some(console) = game.artwork_console() else { return Ok(None); };
        crate::art::emulation_art_choices(key, kind, game.catalog_title(), console).await?
    } else { crate::art::exact_missing_art_choices(key, kind, automatic_store_path(game), id, game.catalog_title()).await? };
    let urls = choices.into_iter().map(|choice| choice.url).collect::<Vec<_>>();
    let format: fn(&[u8]) -> Option<&'static str> = match variant {
        Variant::Vertical => portrait_extension,
        Variant::Hero => hero_extension,
        _ => asset_extension,
    };
    fetch_image(http, &urls, sgdb_image, format, true).await.map_err(|_| "Could not reach SteamGridDB".into())
}

fn curtain_image(tier: curtain_batch_selection::Tier, bytes: &[u8]) -> Option<&'static str> {
    let (width, height, mime) = image_size(bytes)?;
    if !tier.accepts(width, height) { return None; }
    match mime {
        "image/jpeg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/webp" => Some("webp"),
        _ => None,
    }
}

#[derive(Default)]
struct LaunchBoxCurtains {
    urls: std::collections::HashMap<u64, Vec<String>>,
    cache: Option<PathBuf>,
}

async fn launchbox_curtains<'a>(
    games: impl Iterator<Item = &'a Game>, stop: Option<Arc<BatchStop>>,
) -> LaunchBoxCurtains {
    let ids = games.filter(|game| is_emulated(game)).filter_map(|game| {
        let console = crate::emulation_catalog::console_by_id(game.artwork_console()?)?;
        Some((console.id, game.emulation_association_id?))
    }).collect::<HashSet<_>>();
    if ids.is_empty() { return LaunchBoxCurtains::default(); }
    let dir = crate::paths::get().cache().join("emulation");
    let cache = tokio::fs::canonicalize(dir.join("artwork")).await.ok();
    let result = tokio::task::spawn_blocking(move || {
        let cancelled = AtomicBool::new(false);
        let cancelled = stop.as_ref().map_or(&cancelled, |stop| &stop.requested);
        crate::emulation_metadata::exact_ids(&dir.join("launchbox-metadata.zip"), &ids, cancelled)
            .map(|catalog| catalog.into_iter().map(|((_, id), metadata)| (id, metadata.backgrounds)).collect())
    }).await.ok().flatten();
    LaunchBoxCurtains { urls: result.unwrap_or_default(), cache }
}

fn launchbox_cached_file(cache: &Path, url: &str) -> Option<PathBuf> {
    let name = url.strip_prefix("https://images.launchbox-app.com/")?;
    (!name.starts_with('.') && name.len() <= 80 && name.bytes().all(|byte|
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))).then(|| cache.join(name))
}

async fn find_curtain_image(http: &Client, state: &AppState, key: &str, game: &Game,
    cancelled: impl Fn() -> bool, unavailable: &[&str], launchbox: &LaunchBoxCurtains) -> Result<Option<Image>, String> {
    use crate::artwork_providers::{batch_urls, image_dimensions};
    use curtain_batch_selection::{EMULATED_TIERS, TIERS};

    let emulated = is_emulated(game);
    let console = game.artwork_console();
    if emulated && console.is_none() { return Ok(None); }
    let tiers = if emulated { EMULATED_TIERS.as_slice() } else { TIERS.as_slice() };

    // Reuse a provider's catalog and byte dimensions when its lower tier is reached.
    let mut candidates = BTreeMap::new();
    let mut failure = None;
    for (index, &tier) in tiers.iter().enumerate() {
        if cancelled() { return Ok(None); }
        if unavailable.contains(&tier.provider) { continue; }
        if let std::collections::btree_map::Entry::Vacant(slot) = candidates.entry(tier.provider) {
            let result = if let Some(console) = console.filter(|_| emulated) {
                match tier.provider {
                    "launchbox" => match game.emulation_association_id {
                        Some(id) => match launchbox.urls.get(&id) {
                            Some(urls) => Ok(urls.clone()),
                            None => crate::metadata_sources::launchbox_emulation_gallery(game.catalog_title(), console).await.map(|mut gallery|
                                gallery.remove("background").unwrap_or_default().into_iter().map(|image| image.url).collect()),
                        },
                        None => Ok(Vec::new()),
                    },
                    "iidb" => crate::artwork_providers::iidb_console_backgrounds(http, state, game.catalog_title(), console).await,
                    "igdb" => crate::artwork_providers::igdb_console_curtains(http, state, game.catalog_title(), console).await,
                    "steamgriddb" => crate::art::emulation_art_choices(key, "hero", game.catalog_title(), console).await
                        .map(|items| items.into_iter().map(|item| item.url).collect()).map_err(String::from),
                    _ => Ok(Vec::new()),
                }
            } else if tier.provider == "steamgriddb" {
                crate::art::exact_missing_art_choices(key, "hero", automatic_store_path(game),
                    matched_steam_id(game), game.catalog_title()).await
                    .map(|items| items.into_iter().map(|item| item.url).collect()).map_err(String::from)
            } else {
                batch_urls(http, state, tier.provider, "curtain", game.catalog_title()).await
            };
            let mut verified = Vec::new();
            match result {
                Ok(urls) => {
                    let mut seen = HashSet::new();
                    for url in urls.into_iter().filter(|url| trusted_portrait(url).is_some()).take(12) {
                        if cancelled() { return Ok(None); }
                        if !seen.insert(url.clone()) { continue; }
                        let cached = if emulated && tier.provider == "launchbox" {
                            launchbox.cache.as_ref().and_then(|root| launchbox_cached_file(root, &url))
                                .filter(|file| crate::emulators::rom_discovery::plain_path(file))
                        } else { None };
                        if let Some(path) = cached.as_deref() {
                            if let Ok(file) = tokio::fs::File::open(path).await {
                                let mut header = Vec::new();
                                if file.take(128 * 1024).read_to_end(&mut header).await.is_ok() {
                                    if let Some((w, h, "image/jpeg" | "image/png" | "image/webp")) = image_size(&header) {
                                        verified.push((url, w, h, cached));
                                        continue;
                                    }
                                }
                            }
                        }
                        if let Some((w, h, mime)) = image_dimensions(http, &url).await {
                            if matches!(mime, "image/jpeg" | "image/png" | "image/webp") {
                                verified.push((url, w, h, None));
                            }
                        }
                    }
                }
                Err(error) => {
                    let reason = format!("{}: {error}", tier.provider);
                    if emulated {
                        crate::log::emulation("WARN", "curtain", &game.id, format_args!(
                            "provider={} catalog request failed: {error}", tier.provider));
                    }
                    failure = Some(reason);
                }
            }
            slot.insert(verified);
        }
        let qualified = candidates[&tier.provider].iter().filter(|(_, w, h, _)| tier.accepts(*w, *h));
        if let Some(root) = launchbox.cache.as_ref() {
            for (_, _, _, file) in qualified.clone() {
                if let Some(path) = file {
                    if let Some(image) = local_image(path, std::slice::from_ref(root), |bytes| curtain_image(tier, bytes)).await {
                        crate::log::emulation("INFO", "curtain", &game.id, format_args!(
                            "selected tier={} provider={} locally cached", index + 1, tier.provider));
                        return Ok(Some(image));
                    }
                }
            }
        }
        let urls: Vec<_> = qualified.map(|(url, _, _, _)| url.clone()).collect();
        match fetch_image(http, &urls, trusted_portrait, |bytes| curtain_image(tier, bytes), true).await {
            Ok(Some(image)) => {
                if emulated {
                    crate::log::emulation("INFO", "curtain", &game.id, format_args!(
                        "selected tier={} provider={}", index + 1, tier.provider));
                }
                return Ok(Some(image));
            }
            Err(()) => {
                if emulated {
                    crate::log::emulation("WARN", "curtain", &game.id, format_args!(
                        "tier={} provider={} image download failed", index + 1, tier.provider));
                }
                failure = Some(format!("{}: image download failed", tier.provider));
            }
            Ok(None) => {}
        }
    }
    if emulated && failure.is_none() {
        crate::log::emulation("INFO", "curtain", &game.id, format_args!("no source qualified in {} tiers", tiers.len()));
    }
    failure.map_or(Ok(None), Err)
}

const IMPORT_VARIANTS: [Variant; 5] = [Variant::Vertical, Variant::Square, Variant::Logo, Variant::Hero, Variant::Curtain];

fn import_candidates(game: &Game, variant: Variant) -> &[String] {
    match variant {
        Variant::Vertical => &game.art.cover,
        Variant::Square => &game.art.square_cover,
        Variant::Logo => &game.art.logo,
        Variant::Hero => &game.art.hero,
        Variant::Curtain => game.art.launch_background.as_slice(),
    }
}

fn master_background_extension(bytes: &[u8]) -> Option<&'static str> {
    let (width, height, _) = image_size(bytes)?;
    let tier = curtain_batch_selection::TIERS.iter().find(|tier| tier.accepts(width, height))?;
    curtain_image(*tier, bytes)
}

async fn import_image(http: &Client, state: &AppState, key: &str, game: &Game, variant: Variant,
    unavailable: &[&str], launchbox: &LaunchBoxCurtains) -> Result<Option<Image>, ()> {
    if variant == Variant::Curtain && is_emulated(game) {
        return find_curtain_image(http, state, key, game, || MANUAL_REQUESTED.load(Ordering::Acquire), unavailable, launchbox)
            .await.map_err(|_| ());
    }
    let format: fn(&[u8]) -> Option<&'static str> = match variant {
        Variant::Vertical if game.source == "steam" => steam_portrait_extension,
        Variant::Vertical => portrait_extension,
        Variant::Square if is_emulated(game) => emulated_square_extension,
        Variant::Square => square_extension,
        Variant::Logo => asset_extension,
        Variant::Hero => hero_extension,
        Variant::Curtain => master_background_extension,
    };
    let mut candidates = import_candidates(game, variant).to_vec();
    if variant == Variant::Curtain {
        candidates.extend(game.art.hero.iter().filter(|url| game.art.launch_background.as_ref() != Some(*url)).cloned());
    }
    if matches!(variant, Variant::Hero | Variant::Curtain) {
        candidates.retain(|url| !hero_fallback(game, url));
    }
    let first = fetch_image(http, &candidates, trusted_portrait, format, true).await;
    if variant == Variant::Vertical && store_game(game) && !key.is_empty()
        && matches!(&first, Ok(Some((data, _))) if !standard_poster(data)) {
        if let Ok(Some(image)) = grid_poster(http, key, game).await { return Ok(Some(image)); }
    }
    if matches!(&first, Ok(Some(_))) { return first; }
    let mut transient = first.is_err();
    let fallback = match variant {
        Variant::Curtain => find_curtain_image(http, state, key, game, || false, unavailable, launchbox).await,
        Variant::Square => fetched_square(http, state, key, game).await,
        _ => missing_art(http, key, game, variant).await,
    };
    match fallback {
        Ok(Some(image)) => return Ok(Some(image)),
        Ok(None) => {}
        Err(_) => transient = true,
    }
    if variant != Variant::Curtain && !is_emulated(game) {
        let providers = if variant == Variant::Hero { &["igdb", "xbox", "playstation", "iidb", "nintendo", "launchbox"][..] }
            else { &["xbox", "playstation", "iidb", "igdb", "nintendo", "launchbox"][..] };
        for &provider in providers {
            if unavailable.contains(&provider) { continue; }
            match crate::artwork_providers::batch_urls(http, state, provider, variant.name(), game.catalog_title()).await {
                Ok(urls) => match fetch_image(http, &urls, trusted_portrait, format, true).await {
                    Ok(Some(image)) => return Ok(Some(image)),
                    Ok(None) => {}
                    Err(()) => transient = true,
                },
                Err(_) => transient = true,
            }
        }
    }
    if transient { Err(()) } else { Ok(None) }
}

/// Keep the artwork of newly imported games available locally. Unknown IDs and unrelated games
/// never reach the provider lookups. Each pass shares the Artwork worker with the other queues.
pub(crate) fn schedule_import_art(app: AppHandle, ids: Vec<String>) {
    schedule_art_variants(app, Some(ids), &IMPORT_VARIANTS);
}

pub(crate) fn schedule_emulated_curtains(app: AppHandle, ids: Vec<String>) {
    if crate::isolated_data_dir().is_none() {
        schedule_art_variants(app, Some(ids), &[Variant::Curtain]);
    }
}

fn schedule_art_variants(app: AppHandle, ids: Option<Vec<String>>, variants: &'static [Variant]) {
    if ids.as_ref().is_some_and(Vec::is_empty) { return; }
    let ids = ids.map(|ids| ids.into_iter().collect::<HashSet<_>>());
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let dir = state.art_dir().join("cover-cache");
        if tokio::fs::create_dir_all(&dir).await.is_err() { return; }
        let prepare_app = app.clone();
        let prepare_dir = dir.clone();
        let Ok(games) = tauri::async_runtime::spawn_blocking(move || {
            let state = prepare_app.state::<AppState>();
            let mut games = crate::snapshot_inner(&state, false);
            games.retain(|game| eligible_for_batch(game) &&
                ids.as_ref().map_or_else(|| is_emulated(game), |ids| ids.contains(&game.id)));
            if variants == [Variant::Curtain] {
                let cache = state.cache.lock().unwrap();
                let user = state.user.lock().unwrap();
                let files = cache_files(&prepare_dir).ok();
                let time = now();
                games.retain(|game| !manual_art(&user, &game.id, Variant::Curtain) &&
                    cache.covers.get(&game.id).is_none_or(|saved|
                        saved.curtain.due(&curtain_identity(game), &prepare_dir, time, files.as_ref())));
            }
            games.sort_by_key(|game| (!game.installed, !game.favorite, std::cmp::Reverse(game.last_played)));
            games
        }).await else { return; };
        if games.is_empty() { return; }
        let Ok(http) = Client::builder().user_agent("Aster Artwork")
            .timeout(Duration::from_secs(8)).redirect(reqwest::redirect::Policy::none()).build() else { return; };
        let key = state.user.lock().unwrap().settings.steamgriddb_key.trim().to_owned();
        let mut unavailable = vec![];
        if key.is_empty() { unavailable.push("steamgriddb"); }
        if !crate::artwork_providers::iidb_batch_available(&state) { unavailable.push("iidb"); }
        let launchbox = if variants.contains(&Variant::Curtain) {
            launchbox_curtains(games.iter(), None).await
        } else { LaunchBoxCurtains::default() };
        let jobs: Vec<_> = games.into_iter().flat_map(|game| {
            let game = Arc::new(game);
            variants.iter().copied().map(move |variant| (Arc::clone(&game), variant))
        }).collect();
        let mut unflushed = 0;
        for batch in jobs.chunks(PARALLEL) {
            let _worker = WORKER.lock().await;
            let work = {
                // Snapshot and scan take cache before user when both are needed.
                let cache = state.cache.lock().unwrap();
                let user = state.user.lock().unwrap();
                let time = now();
                batch.iter().filter_map(|(game, variant)| {
                    let variant = *variant;
                    if manual_art(&user, &game.id, variant) { return None; }
                    let identity = variant.identity(game);
                    if cache.covers.get(&game.id).is_some_and(|saved| !variant.cached(saved).due(&identity, &dir, time, None)) {
                        return None;
                    }
                    let local = |raw: &String| {
                        let path = Path::new(raw);
                        path.is_absolute() && path.is_file()
                    };
                    (!import_candidates(game, variant).first().is_some_and(local))
                        .then(|| (Arc::clone(game), variant, identity))
                }).collect::<Vec<_>>()
            };
            if work.is_empty() { continue; }
            let mut work = stream::iter(work).map(|(game, variant, identity): (Arc<Game>, Variant, String)| {
                let (http, state, key, dir, unavailable, launchbox) =
                    (&http, &state, &key, &dir, &unavailable, &launchbox);
                async move {
                    let image = import_image(http, state, key, &game, variant, unavailable, launchbox).await;
                    if variant == Variant::Curtain && is_emulated(&game) && MANUAL_REQUESTED.load(Ordering::Acquire) {
                        return None;
                    }
                    let attempt = record(dir, &game.id, variant.cache_name(), identity, image).await;
                    Some((game.id.clone(), game.catalog_identity.clone(), variant, attempt))
                }
            }).buffer_unordered(PARALLEL);
            let mut pending = Vec::with_capacity(batch.len());
            while let Some(entry) = work.next().await { if let Some(entry) = entry { pending.push(entry); } }
            let mut changed = false;
            {
                let mut cache = state.cache.lock().unwrap();
                let user = state.user.lock().unwrap();
                pending.retain(|(id, entry, variant, _)| current_catalog(&user, id, entry.as_deref()) && !manual_art(&user, id, *variant));
                drop(user);
                unflushed += pending.len();
                for (id, _, variant, attempt) in pending {
                    let saved = cache.covers.entry(id).or_default();
                    let stored = attempt.file.is_some();
                    changed |= stored;
                    if variant == Variant::Logo { saved.imported_logo = stored; }
                    if variant == Variant::Hero { saved.imported_hero = stored; }
                    *variant.cached_mut(saved) = attempt;
                }
                if unflushed >= FLUSH_EVERY {
                    state.save_cache(&cache);
                    unflushed = 0;
                }
            }
            if changed { let _ = app.emit("cover-cache-updated", ()); }
        }
        if unflushed != 0 { state.save_cache(&state.cache.lock().unwrap()); }
    });
}

#[tauri::command]
pub(crate) async fn refresh_cover_batch(app: AppHandle, variant: String, request_id: String, action: Option<BatchAction>, installed_only: Option<bool>) -> Result<CoverBatchProgress, String> {
    let variant = Variant::parse(&variant)?;
    let action = action.unwrap_or(BatchAction::Start);
    let inspecting = action == BatchAction::Inspect;
    let state = app.state::<AppState>();
    let installed_only = variant == Variant::Curtain && installed_only == Some(true);
    let scope = if installed_only { "-installed" } else { "" };
    let checkpoint_path = state.dir().join(format!("artwork-batch-{}{scope}.json", variant.name()));
    let lease = if inspecting { None } else { Some(ManualLease::acquire(request_id)?) };
    let key = state.user.lock().unwrap().settings.steamgriddb_key.trim().to_string();
    let mut unavailable_sources = Vec::new();
    if variant == Variant::Curtain {
        if !crate::artwork_providers::iidb_batch_available(&state) { unavailable_sources.push("iiDB"); }
        if key.is_empty() { unavailable_sources.push("SteamGridDB"); }
    }
    let unavailable = unavailable_sources.iter().map(|name| if *name == "iiDB" { "iidb" } else { "steamgriddb" }).collect::<Vec<_>>();


    // The scheduled worker finishes only its in-flight items when an explicit refresh is waiting.
    let _worker = if let Some(lease) = lease.as_ref() {
        Some(tokio::select! {
            biased;
            _ = lease.0.wake.notified() => {
                let _ = tokio::fs::remove_file(&checkpoint_path).await;
                return Ok(CoverBatchProgress { variant: variant.name().into(), cancelled: true, ..CoverBatchProgress::default() });
            }
            lock = WORKER.lock() => lock,
        })
    } else {
        None
    };
    let dir = state.art_dir().join("cover-cache");
    let mut games = crate::snapshot_inner(&state, false);
    games.retain(eligible_for_batch);
    if installed_only { games.retain(|game| game.installed); }
    games.sort_by_key(|game| (!game.installed, !game.favorite, std::cmp::Reverse(game.last_played)));
    let catalog = games.iter().map(|game| (game.id.clone(), variant.identity(game))).collect();
    let saved_checkpoint = BatchCheckpoint::read(&checkpoint_path, variant, &catalog).await;
    if action == BatchAction::Resume && saved_checkpoint.is_none() {
        return Err("The library changed. Open the artwork update again.".into());
    }
    let resumable = saved_checkpoint.is_some();
    let mut checkpoint = saved_checkpoint.unwrap_or_else(|| BatchCheckpoint {
        version: 1, variant: variant.name().into(), catalog, completed: BTreeMap::new(),
    });
    let states = state.cache.lock().unwrap().covers.clone();
    let manual = {
        let user = state.user.lock().unwrap();
        games.iter().filter(|game| manual_art(&user, &game.id, variant) || (variant == Variant::Vertical && game.custom_cover))
            .map(|game| game.id.clone()).collect::<HashSet<_>>()
    };
    let names: BTreeMap<_,_> = games.iter().map(|game| (game.id.clone(),game.name.clone())).collect();
    let total = games.len();
    let mut progress = CoverBatchProgress { variant: variant.name().into(), total, installed_only, unavailable_sources, ..CoverBatchProgress::default() };
    let mut restored = Vec::new();
    let work = games.into_iter().filter_map(|game| {
        if manual.contains(&game.id) {
            checkpoint.completed.remove(&game.id);
            progress.count(BatchOutcome::Protected);
            return None;
        }
        if (variant == Variant::Logo && !can_probe_logo(&game)) || (variant == Variant::Hero && !can_probe_hero(&game)) {
            progress.count(BatchOutcome::Available);
            return None;
        }
        let mut saved = states.get(&game.id).cloned().unwrap_or_default();
        let identity = variant.identity(&game);
        if let Some(completed) = checkpoint.completed.get(&game.id) {
            if let Some(recovered) = completed.restore(variant, &mut saved, &dir, &identity) {
                if recovered { restored.push((game.id, game.catalog_identity, saved, true)); }
                progress.count(completed.outcome);
                return None;
            }
            checkpoint.completed.remove(&game.id);
        }
        Some((game, saved, identity))
    }).collect::<Vec<_>>();
    if inspecting || (resumable && action == BatchAction::Start) {
        progress.resumable = resumable;
        return Ok(progress);
    }
    let lease = lease.expect("inspecting has already returned");
    tokio::fs::create_dir_all(&dir).await.map_err(|_| "Could not create the cover cache")?;
    let http = Client::builder().user_agent("Aster Artwork")
        .timeout(Duration::from_secs(8)).redirect(reqwest::redirect::Policy::none()).build()
        .map_err(|_| "Could not start the cover update")?;
    let local_roots = local_cover_roots(&state).await;
    {
        let user = state.user.lock().unwrap();
        let before = restored.len();
        restored.retain(|(id, entry, _, _)| current_catalog(&user, id, entry.as_deref()) && !manual_art(&user, id, variant));
        let changed = before - restored.len();
        progress.updated -= changed;
        progress.protected += changed;
        progress.skipped += changed;
    }
    flush(&app, &state, &mut restored);
    if !work.is_empty() { let _ = checkpoint.save(&checkpoint_path).await; }
    let _ = app.emit("cover-batch-progress", &progress);
    let launchbox = if variant == Variant::Curtain {
        launchbox_curtains(work.iter().map(|(game, _, _)| game), Some(lease.0.clone())).await
    } else { LaunchBoxCurtains::default() };
    let mut jobs = stream::iter(work).map(|(game, mut saved, identity)| {
        let http = &http;
        let dir = &dir;
        let key = &key;
        let state = &state;
        let local_roots = &local_roots;
        let lease = &lease;
        let unavailable = &unavailable;
        let launchbox = &launchbox;
        async move {
            // Let work already underway finish its atomic write and prevent any new fetches.
            if lease.cancelled() { return None; }
            let (slot, format): (_, fn(&[u8]) -> Option<&'static str>) = match variant {
                Variant::Vertical if game.source == "steam" => (&mut saved.portrait, steam_portrait_extension),
                Variant::Vertical => (&mut saved.portrait, portrait_extension),
                Variant::Square if is_emulated(&game) => (&mut saved.square, emulated_square_extension),
                Variant::Square => (&mut saved.square, square_extension),
                Variant::Logo => (&mut saved.logo, asset_extension),
                Variant::Hero => (&mut saved.hero, hero_extension),
                Variant::Curtain => (&mut saved.curtain, asset_extension),
            };
            if variant == Variant::Curtain && slot.path(&identity, dir).is_some_and(|path| path.is_file()) {
                return Some((game.id, game.catalog_identity, saved, false, true, false, None));
            }
            let cached = match slot.path(&identity, dir) {
                Some(path) => local_image(&path, local_roots, format).await,
                None => None,
            };
            if cached.is_some() && !(variant == Variant::Vertical && !key.is_empty() && store_game(&game)
                && cached.as_ref().is_some_and(|(data, _)| !standard_poster(data))) {
                return Some((game.id, game.catalog_identity, saved, false, true, false, None));
            }
            let mut reason = None;
            let found = match variant {
                Variant::Curtain => find_curtain_image(http, state, key, &game, || lease.cancelled(), unavailable, launchbox).await
                    .map_err(|error| { reason = Some(error); }),
                Variant::Square => {
                    if !game.art.square_cover.is_empty() {
                        return Some((game.id, game.catalog_identity, saved, false, true, false, None));
                    }
                    fetched_square(http, state, key, &game).await.map_err(|error| { reason=Some(error); })
                }
                Variant::Hero if is_emulated(&game) && crate::emulation_review_artwork::has_prepared_background(&game.art) => {
                    return Some((game.id, game.catalog_identity, saved, false, true, false, None));
                }
                Variant::Logo | Variant::Hero => {
                    let candidates = if variant == Variant::Logo { game.art.logo.clone() }
                        else { game.art.hero.iter().filter(|url| !hero_fallback(&game, url)).cloned().collect() };
                    let existing = fetch_image(http, &candidates, trusted_portrait, format, true).await;
                    match existing {
                        Ok(Some(_)) => return Some((game.id, game.catalog_identity, saved, false, true, false, None)),
                        _ if lease.cancelled() => return None,
                        _ => match missing_art(http, key, &game, variant).await {
                            Ok(None) if existing.is_err() => Err(()),
                            Ok(image) => Ok(image),
                            Err(error) => { reason=Some(error); Err(()) },
                        },
                    }
                }
                Variant::Vertical if is_emulated(&game) && crate::emulation_review_artwork::has_original_cover(&game.art) => {
                    return Some((game.id, game.catalog_identity, saved, false, true, false, None));
                }
                Variant::Vertical => {
                    let existing = match cached {
                        Some(image) => Ok(Some((image, true))),
                        None => existing_portrait(http, &game.art.cover, local_roots, format).await,
                    };
                    match existing {
                        Ok(Some(((ref bytes, _), _))) if store_game(&game) && !key.is_empty() && !standard_poster(bytes) => {
                            match grid_poster(http, key, &game).await {
                                Ok(Some(grid)) => Ok(Some(grid)),
                                Ok(None) => return Some((game.id, game.catalog_identity, saved, false, true, false, None)),
                                Err(error) => return Some((game.id, game.catalog_identity, saved, false, false, false, Some(error.into()))),
                            }
                        }
                        Ok(Some((_, true))) => return Some((game.id, game.catalog_identity, saved, false, true, false, None)),
                        Ok(Some((already, false))) => Ok(Some(already)),
                        _ => match missing_art(http, key, &game, variant).await {
                            Ok(None) if existing.is_err() => Err(()),
                            Ok(found) => Ok(found),
                            Err(error) => { reason = Some(error); Err(()) }
                        },
                    }
                }
            };
            let mut found = found;
            if variant != Variant::Curtain && !is_emulated(&game) && !matches!(found, Ok(Some(_))) {
                if found.is_err() && reason.is_none() { reason=Some("Could not retrieve the artwork".to_owned()); }
                let providers = if variant == Variant::Hero { &["igdb", "xbox", "playstation", "iidb", "nintendo", "launchbox"][..] }
                    else { &["xbox", "playstation", "iidb", "igdb", "nintendo", "launchbox"][..] };
                for &provider in providers {
                    if lease.cancelled() { return None; }
                    match crate::artwork_providers::batch_urls(http, state, provider, variant.name(), game.catalog_title()).await {
                        Ok(urls) => match fetch_image(http, &urls, trusted_portrait, format, true).await {
                            Ok(Some(image)) => { found=Ok(Some(image)); reason=None; break; }
                            Err(()) => { reason.get_or_insert_with(|| format!("{provider}: image download failed")); }
                            _ => {}
                        },
                        Err(error) => { reason.get_or_insert_with(|| format!("{provider}: {error}")); }
                    }
                }
                if reason.is_some() { found=Err(()); }
            }
            let missing = matches!(&found, Ok(None));
            let attempt = record(dir, &game.id, variant.cache_name(), identity.clone(), found).await;
            let changed = attempt.file.is_some();
            if changed || slot.identity != identity || slot.file.is_none() { *slot = attempt; }
            Some((game.id, game.catalog_identity, saved, changed, false, missing, reason))
        }
    }).buffer_unordered(PARALLEL);
    let mut pending = Vec::with_capacity(FLUSH_EVERY);
    while let Some(result) = jobs.next().await {
        let Some(result) = result else { continue; };
        let (id, entry, saved, changed, existing, missing, reason) = result;
        let manual_art = {
            let user = state.user.lock().unwrap();
            !current_catalog(&user, &id, entry.as_deref()) || manual_art(&user, &id, variant)
        };
        let outcome = if manual_art { BatchOutcome::Protected }
            else if existing { BatchOutcome::Available }
            else if changed { BatchOutcome::Updated }
            else if missing { BatchOutcome::Missing }
            else { BatchOutcome::Failed };
        progress.count(outcome);
        if matches!(outcome, BatchOutcome::Failed | BatchOutcome::Missing) {
            let title=names.get(&id).cloned().unwrap_or_else(||id.clone());
            let title=title.replace(['\r','\n'], " ");
            if outcome == BatchOutcome::Failed {
                let reason=reason.unwrap_or_else(|| "Could not save the artwork".into());
                let reason = if id.starts_with("custom:emu-") {
                    let reason = crate::log::emulation_line(&reason);
                    crate::log::emulation("WARN", "artwork", &id, format_args!("batch variant={} {reason}", variant.name()));
                    reason
                } else {
                    crate::log::warn(&format!("artwork batch {} | {title} | {reason}",variant.name()));
                    reason
                };
                if progress.issues.len()==8 {progress.issues.remove(0);}
                let (provider,reason)=reason.split_once(": ").map_or((None,reason.as_str()),|(source,msg)|(Some(source.to_owned()),msg));
                progress.issues.push(BatchIssue { title, reason:reason.to_owned(), provider });
            } else if id.starts_with("custom:emu-") {
                crate::log::emulation("INFO", "artwork", &id, format_args!("batch variant={} unavailable", variant.name()));
            } else { crate::log::info(&format!("artwork batch {} | {title} | unavailable",variant.name())); }
        }
        if !manual_art {
            let asset = changed.then(|| variant.cached(&saved).clone());
            checkpoint.completed.insert(id.clone(), BatchCompletion { outcome, asset });
            pending.push((id, entry, saved, changed));
        }
        if pending.len() == FLUSH_EVERY {
            flush(&app, &state, &mut pending);
        }
        if progress.checked % 6 == 0 {
            let _ = checkpoint.save(&checkpoint_path).await;
            let _ = app.emit("cover-batch-progress", &progress);
        }
    }
    flush(&app, &state, &mut pending);
    let _ = tokio::fs::remove_file(&checkpoint_path).await;
    progress.cancelled = lease.cancelled();
    let _ = app.emit("cover-batch-progress", &progress);
    Ok(progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_cache_name_frames_the_game_identity_and_bytes() {
        assert_eq!(
            stable_cache_name("game", "entry", "square", "png", b"cover"),
            "0ebc2faa012f8fe3601ef5d39ac60368318fa5abae3a2a6dbc5be6c5a6d891e3-square.png",
        );
        assert_ne!(
            stable_cache_name("a", "bc", "square", "png", b"cover"),
            stable_cache_name("ab", "c", "square", "png", b"cover"),
        );
        assert!(cache_name_parts("0123456789abcdef-square.png").is_some());
        assert!(cache_name_parts("../0123456789abcdef-square.png").is_none());
    }

    #[test]
    fn legacy_migration_keeps_consumed_paths_and_refuses_different_content() {
        let dir = std::env::temp_dir().join(format!("aster-cover-legacy-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let old = "0123456789abcdef-square.png";
        let legacy = dir.join(old);
        let bytes = b"existing cover";
        let attempt = Attempt { identity: "title".into(), file: Some(old.into()), retry_at: 4 };
        let canonical = stable_cache_name("game", &attempt.identity, "square", "png", bytes);
        let target = dir.join(&canonical);
        std::fs::write(&legacy, bytes).unwrap();
        std::fs::write(&target, b"different contents").unwrap();
        assert_eq!(link_legacy_cache_image(&dir, "game", &attempt), None);
        assert_eq!(std::fs::read(&target).unwrap(), b"different contents");
        std::fs::remove_file(&target).unwrap();
        assert_eq!(link_legacy_cache_image(&dir, "game", &attempt), Some(canonical.clone()));
        assert_eq!(link_legacy_cache_image(&dir, "game", &attempt), Some(canonical.clone()));
        assert_eq!(std::fs::read(attempt.path("title", &dir).unwrap()).unwrap(), bytes);
        let migrated = Attempt { file: Some(canonical), ..attempt };
        assert_eq!(std::fs::read(migrated.path("title", &dir).unwrap()).unwrap(), bytes);
        std::fs::remove_file(legacy).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), bytes);
        std::fs::remove_file(target).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn concurrent_cache_writers_publish_only_complete_matching_bytes() {
        let dir = std::env::temp_dir().join(format!("aster-cover-publish-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let bytes = b"new cover";
        let name = stable_cache_name("game", "title", "portrait", "jpg", bytes);
        std::thread::scope(|thread| {
            let first = thread.spawn(|| store_cache_image(&dir, &name, bytes));
            let second = thread.spawn(|| store_cache_image(&dir, &name, bytes));
            assert!(first.join().unwrap());
            assert!(second.join().unwrap());
        });
        assert!(!store_cache_image(&dir, &name, b"unrelated cover"));
        let target = dir.join(name);
        assert_eq!(std::fs::read(&target).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_file(target).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn cached_files_match_individual_checks_and_detect_removal() {
        let dir = std::env::temp_dir().join(format!("aster-cover-file-set-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let filename = "0123456789abcdef-square.jpg";
        let sample = Attempt { identity: "test".into(), file: Some(filename.into()), retry_at: 0 };
        std::fs::write(dir.join(filename), b"image").unwrap();
        let files = cache_files(&dir).unwrap();
        assert!(!sample.due("test", &dir, 0, Some(&files)));
        assert_eq!(sample.due("test", &dir, 0, None), sample.due("test", &dir, 0, Some(&files)));
        assert!(sample.due("renamed", &dir, 0, Some(&files)));
        std::fs::remove_file(dir.join(filename)).unwrap();
        assert!(sample.due("test", &dir, 0, Some(&cache_files(&dir).unwrap())));
        std::fs::remove_dir(dir).unwrap();
    }

    /// Optional dry run: accepts only a title/store-ID fixture and never records or applies any image.
    #[tokio::test]
    #[ignore = "uses public artwork services and an explicit title-list fixture"]
    async fn square_artwork_readonly_audit() {
        #[derive(Deserialize)]
        #[serde(rename_all="camelCase")]
        struct Row { source: String, source_id: String, name: String, steam_app_id: Option<u32>, #[serde(default)] cover: Vec<String> }
        let input=std::env::var("ASTER_TEST_ARTWORK_TITLES").expect("title-list fixture");
        let output=std::env::var("ASTER_TEST_ARTWORK_REPORT").expect("QA report path");
        let rows:Vec<Row>=serde_json::from_slice(&std::fs::read(input).unwrap()).unwrap();
        let empty=PathBuf::from(std::env::var("ASTER_TEST_SCRATCH").unwrap()).join("art-audit-empty-profile");
        let state=AppState::load(empty);
        let http=Client::builder().user_agent("Aster Artwork").timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::none()).build().unwrap();
        let key=std::env::var("ASTER_TEST_SGDB_KEY").unwrap_or_default();
        let jobs=stream::iter(rows).map(|row| {
            let state=&state; let http=&http; let key=&key;
            async move {
                let mut game=Game::new(&row.source,&row.source_id,&row.name,Launch::Uri{uri:String::new()});
                game.steam_app_id=row.steam_app_id;
                game.art.cover=row.cover;
                let mut error=None;
                let mut available=None;
                match fetched_square(http,state,key,&game).await {
                    Ok(Some((data,_))) => available=Some(("store/IGN/SteamGridDB",data.len())),
                    Err(e)=>error=Some(e),
                    Ok(None)=>{}
                }
                if available.is_none() {
                    for provider in ["xbox","playstation","iidb","igdb","nintendo"] {
                        match crate::artwork_providers::batch_urls(http,state,provider,"square",&row.name).await {
                            Ok(urls)=>match fetch_image(http,&urls,trusted_portrait,square_extension,true).await {
                                Ok(Some((bytes,_)))=>{available=Some((provider,bytes.len()));break;}
                                Err(())=>{error.get_or_insert_with(|| format!("{provider}: image download failed"));}
                                _=>{}
                            },
                            Err(e)=>{error.get_or_insert_with(||format!("{provider}: {e}"));}
                        }
                    }
                }
                let (outcome,provider,bytes)=match available {
                    Some((provider,bytes))=>("available",Some(provider),bytes), None if error.is_some()=>("error",None,0),None=>("missing",None,0),
                };
                serde_json::json!({"title":row.name,"source":row.source,"outcome":outcome,"provider":provider,"bytes":bytes,"steamGridDbKeyConfigured":!key.trim().is_empty(),"error":if available.is_none(){error}else{None}})
            }
        }).buffer_unordered(PARALLEL);
        let mut report=Vec::new();
        tokio::pin!(jobs);
        while let Some(row)=jobs.next().await {
            report.push(row);
            std::fs::write(&output,serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        }
        println!("Checked {} individual artwork searches",report.len());
    }

    #[tokio::test]
    #[ignore = "uses the live IGN and SteamGridDB services and an authorized test key"]
    async fn square_falls_back_to_a_valid_steamgrid_image_when_ign_cannot_match_the_name() {
        let key = std::env::var("ASTER_TEST_SGDB_KEY").expect("set the SteamGridDB test key");
        let http = Client::builder().user_agent("Aster Artwork").timeout(Duration::from_secs(12))
            .redirect(reqwest::redirect::Policy::none()).build().unwrap();
        let game = Game::new("steam", "620", "Aster artwork regression fixture 620", Launch::Uri { uri: "steam://rungameid/620".into() });
        let scratch = std::env::temp_dir().join(format!("aster-cover-audit-{}", std::process::id()));
        let state = AppState::load(scratch);
        assert!(matches!(fetched_square(&http, &state, "", &game).await, Ok(None)));
        let (bytes, extension) = fetched_square(&http, &state, &key, &game).await.unwrap().expect("SteamGridDB square cover");
        assert_eq!(square_extension(&bytes), Some(extension));
    }

    #[test]
    fn official_cover_candidates_preserve_aspect_and_origin() {
        let official = "https://store-images.s-microsoft.com/image/apps.fixture?w=600";
        assert_eq!(native_cover_url(official).as_ref().map(Url::as_str), Some(official));
        assert!(native_cover_url("https://store-images.s-microsoft.com.example.org/image").is_none());
        assert!(native_cover_url("https://cdn2.steamgriddb.com/grid/community.png").is_none());
        let mut game = Game::new("gog", "1435828767", "Morrowind", Launch::Uri { uri: String::new() });
        assert_eq!(automatic_store_path(&game).as_deref(), Some("gog/1435828767"));
        game.catalog_edition_id = Some(22320);
        assert!(automatic_store_path(&game).is_none());
        assert_eq!(matched_steam_id(&game), Some(22320));
    }

    #[test]
    fn rejects_the_legacy_steam_banner_without_rejecting_a_real_portrait() {
        let cover = image::RgbImage::from_fn(600, 900, |x, y| {
            let fill = 32 + (x / 8) as u8;
            let detail = if (x / 6 + y / 6) % 2 == 0 { 65 } else { 182 };
            let tone = if (130..414).contains(&y) { detail } else { fill };
            image::Rgb([tone, tone, tone])
        });
        let full = image::RgbImage::from_fn(600, 900, |x, y| {
            let tone = if (x / 6 + y / 6) % 2 == 0 { 65 } else { 182 };
            image::Rgb([tone, tone, tone])
        });
        let png = |image: image::RgbImage| {
            let mut output = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(image).write_to(&mut output, image::ImageFormat::Png).unwrap();
            output.into_inner()
        };
        let legacy = png(cover);
        assert_eq!(portrait_extension(&legacy), Some("png"));
        assert_eq!(steam_portrait_extension(&legacy), None);
        assert_eq!(steam_portrait_extension(&png(full)), Some("png"));
    }
    use crate::model::Launch;

    #[test]
    fn checkpoint_is_atomic_and_only_resumes_the_exact_variant_and_catalog() {
        tauri::async_runtime::block_on(async {
            let directory = std::env::temp_dir().join(format!("aster-cover-checkpoint-{}", std::process::id()));
            tokio::fs::create_dir_all(&directory).await.unwrap();
            let checkpoint_path = directory.join("checkpoint.json");
            let catalog = BTreeMap::from([("steam:42".to_owned(), "edition-42".to_owned()), ("steam:73".to_owned(), "edition-73".to_owned())]);
            let mut checkpoint = BatchCheckpoint {
                version: 1, variant: "logo".into(), catalog: catalog.clone(), completed: BTreeMap::new(),
            };
            checkpoint.save(&checkpoint_path).await.unwrap();
            checkpoint.completed.insert("steam:42".into(), BatchCompletion { outcome: BatchOutcome::Missing, asset: None });
            checkpoint.save(&checkpoint_path).await.unwrap();
            // An incomplete replacement cannot change the last checkpoint.
            tokio::fs::write(checkpoint_path.with_extension("json.tmp"), b"{incomplete").await.unwrap();
            let recovered = BatchCheckpoint::read(&checkpoint_path, Variant::Logo, &catalog).await.unwrap();
            assert_eq!(recovered.completed["steam:42"].outcome, BatchOutcome::Missing);
            assert!(!recovered.completed.contains_key("steam:73"));
            assert!(BatchCheckpoint::read(&checkpoint_path, Variant::Hero, &catalog).await.is_none());
            let different = BTreeMap::from([("steam:42".to_owned(), "different-edition".to_owned()), ("steam:73".to_owned(), "edition-73".to_owned())]);
            assert!(BatchCheckpoint::read(&checkpoint_path, Variant::Logo, &different).await.is_none());
            tokio::fs::remove_dir_all(directory).await.unwrap();
        });
    }

    #[test]
    fn resume_reconciles_downloads_not_yet_flushed_to_the_art_cache() {
        let directory = std::env::temp_dir().join(format!("aster-cover-resume-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let filename = "0000000000000042-logo.png";
        let mut saved = SavedCovers::default();
        let completion = BatchCompletion {
            outcome: BatchOutcome::Updated,
            asset: Some(Attempt { identity: "edition-42".into(), file: Some(filename.into()), retry_at: 0 }),
        };
        assert_eq!(completion.restore(Variant::Logo, &mut saved, &directory, "edition-42"), None);
        std::fs::write(directory.join(filename), b"managed fixture asset").unwrap();
        assert_eq!(completion.restore(Variant::Logo, &mut saved, &directory, "edition-73"), None);
        assert_eq!(completion.restore(Variant::Logo, &mut saved, &directory, "edition-42"), Some(true));
        assert_eq!(completion.restore(Variant::Logo, &mut saved, &directory, "edition-42"), Some(false));
        assert_eq!(saved.logo.file.as_deref(), Some(filename));
        assert!(saved.hero.file.is_none());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn resume_adopts_the_refreshed_square_and_keeps_a_newer_cache_entry() {
        let directory = std::env::temp_dir().join(format!("aster-square-resume-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let image = |file: &str, retry_at| {
            std::fs::write(directory.join(file), b"managed fixture asset").unwrap();
            Attempt { identity: "edition-42".into(), file: Some(file.into()), retry_at }
        };
        let previous = image("0000000000000041-square.png", 10);
        let refresh = image("0000000000000042-square.png", 20);
        let later = image("0000000000000043-square.png", 30);
        let completion = BatchCompletion { outcome: BatchOutcome::Updated, asset: Some(refresh) };
        let mut saved = SavedCovers { square: previous, ..SavedCovers::default() };
        assert_eq!(completion.restore(Variant::Square, &mut saved, &directory, "edition-42"), Some(true));
        assert_eq!(saved.square.file.as_deref(), Some("0000000000000042-square.png"));
        saved.square = later;
        assert_eq!(completion.restore(Variant::Square, &mut saved, &directory, "edition-42"), Some(false));
        assert_eq!(saved.square.file.as_deref(), Some("0000000000000043-square.png"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn hero_repair_preserves_real_and_manual_artwork() {
        let dir = Path::new("assets");
        let mut game = Game::new("steam", "42", "Title", Launch::Uri { uri: "steam://rungameid/42".into() });
        let screenshot = "https://cdn.cloudflare.steamstatic.com/steam/apps/42/ss_example.jpg";
        let album = "https://cdn.cloudflare.steamstatic.com/steam/apps/42/library_hero.jpg";
        let header = "https://cdn.cloudflare.steamstatic.com/steam/apps/42/header.jpg";
        let other_screenshot = "https://images.example/screenshots/one.jpg?size=1024";
        game.art.hero = vec![screenshot.into(), album.into(), header.into(), other_screenshot.into()];
        assert!(can_probe_hero(&game));
        let saved = SavedCovers {
            hero: Attempt { identity: art_identity(&game), file: Some("0000000000000001-hero.png".into()), retry_at: 0 },
            ..SavedCovers::default()
        };
        saved.apply(&mut game, dir, false, false, false, false);
        assert_eq!(game.art.hero[0], album);
        assert!(game.art.hero[1].ends_with("-hero.png"));
        assert_eq!(&game.art.hero[2..], [screenshot, header, other_screenshot]);
        game.art.hero = vec!["F:\\screenshots\\manually-selected.jpg".into()];
        assert!(!can_probe_hero(&game));
        saved.apply(&mut game, dir, false, false, false, false);
        assert_eq!(game.art.hero.len(), 1);
    }

    #[test]
    fn cancellation_targets_the_active_request_only() {
        let active = ManualLease::acquire("job-test".into()).unwrap();
        assert!(!cancel_cover_batch("old-job".into()));
        assert!(!active.cancelled());
        assert!(ManualLease::acquire("new-job".into()).is_err());
        assert!(cancel_cover_batch("job-test".into()));
        assert!(active.cancelled());
        drop(active);
        assert!(!cancel_cover_batch("job-test".into()));
    }


    #[test]
    fn logo_repair_checks_only_missing_and_synthetic_candidates() {
        let dir = Path::new("assets");
        let mut game = Game::new("steam", "42", "Title", Launch::Uri { uri: "steam://rungameid/42".into() });
        assert!(can_probe_logo(&game));
        let known_steam_logo = crate::library::steam::cdn_art(42).logo.remove(0);
        game.art.logo.push(known_steam_logo.clone());
        assert!(can_probe_logo(&game));

        let logo = Attempt { identity: art_identity(&game), file: Some("0000000000000001-logo.png".into()), retry_at: 0 };
        let saved = SavedCovers { logo, ..SavedCovers::default() };
        saved.apply(&mut game, dir, false, false, false, false);
        let cached = dir.join("0000000000000001-logo.png").to_string_lossy().into_owned();
        assert_eq!(game.art.logo, [cached, known_steam_logo]);

        game.art.logo = vec!["F:\\approved\\manual.png".into()];
        assert!(!can_probe_logo(&game));
        saved.apply(&mut game, dir, false, false, false, false);
        assert_eq!(game.art.logo, ["F:\\approved\\manual.png"]);

        game.art.logo.clear();
        game.catalog_edition_id = Some(73);
        saved.apply(&mut game, dir, false, false, false, false);
        assert!(game.art.logo.is_empty());
    }


    #[test]
    fn cover_variants_stay_independent_and_respect_user_overrides() {
        let path = Path::new("covers");
        let mut game = Game::new("steam", "42", "Title", Launch::Uri { uri: "steam://rungameid/42".into() });
        game.art.cover.push("portrait".into());
        game.art.square_cover.push("selected-square".into());
        let saved = SavedCovers {
            square: Attempt { identity: "Title".into(), file: Some("0000000000000001-square.jpg".into()), retry_at: 0 },
            portrait: Attempt { identity: "portrait".into(), file: Some("0000000000000002-portrait.webp".into()), retry_at: 0 },
            ..SavedCovers::default()
        };
        saved.apply(&mut game, path, true, false, false, false);
        assert_eq!(game.art.square_cover[0], "selected-square");
        assert!(game.art.square_cover[1].ends_with("-square.jpg"));
        assert!(game.art.cover[0].ends_with("-portrait.webp"));
        assert_eq!(game.art.cover[1], "portrait");
        assert!(saved.square.path("Other title", path).is_none());
        assert!(saved.portrait.path("new manual art", path).is_none());
    }

    #[test]
    fn imported_logo_and_hero_are_available_locally_without_overwriting_manual_art() {
        let dir = Path::new("cover-cache");
        let mut game = Game::new("local", "imported", "Title", Launch::Uri { uri: String::new() });
        let logo = "https://images.launchbox-app.com/logo.png";
        let hero = "https://images.launchbox-app.com/background.jpg";
        game.art.logo.push(logo.into());
        game.art.hero.push(hero.into());
        let saved = SavedCovers {
            logo: Attempt { identity: art_identity(&game), file: Some("0000000000000001-logo.png".into()), retry_at: 0 },
            hero: Attempt { identity: art_identity(&game), file: Some("0000000000000002-hero.jpg".into()), retry_at: 0 },
            imported_logo: true,
            imported_hero: true,
            ..SavedCovers::default()
        };
        saved.apply(&mut game, dir, false, false, true, true);
        assert_eq!(game.art.logo, [logo]);
        assert_eq!(game.art.hero, [hero]);
        saved.apply(&mut game, dir, false, false, false, false);
        assert!(game.art.logo[0].ends_with("-logo.png"));
        assert!(game.art.hero[0].ends_with("-hero.jpg"));
        assert_eq!(game.art.logo[1], logo);
        assert_eq!(game.art.hero[1], hero);
    }

    #[test]
    fn verified_steam_cover_can_fill_an_empty_slot_and_respects_manual_selection() {
        let dir = Path::new("covers");
        let mut game = Game::new("steam", "42", "Title", Launch::Uri { uri: "steam://rungameid/42".into() });
        let saved = SavedCovers {
            portrait: Attempt { identity: portrait_identity(&game), file: Some("0000000000000002-portrait.webp".into()), retry_at: 0 },
            ..SavedCovers::default()
        };
        saved.apply(&mut game, dir, false, true, false, false);
        assert!(game.art.cover.is_empty());
        saved.apply(&mut game, dir, false, false, false, false);
        assert!(game.art.cover[0].ends_with("-portrait.webp"));

        assert!(eligible_for_batch(&game));
        game.source = "gog".into();
        assert!(eligible_for_batch(&game));
        assert_eq!(matched_steam_id(&game), None);
        game.steam_app_id = Some(42);
        assert_eq!(matched_steam_id(&game), Some(42));
        game.hidden = true;
        assert!(!eligible_for_batch(&game));
    }

    #[test]
    fn dimensions_reject_landscape_square_and_extremely_tall_covers() {
        let png = |width: u32, height: u32| {
            let mut bytes = vec![0u8; 24];
            bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
            bytes[16..20].copy_from_slice(&width.to_be_bytes());
            bytes[20..24].copy_from_slice(&height.to_be_bytes());
            bytes
        };
        assert_eq!(portrait_extension(&png(600, 900)), Some("png"));
        assert_eq!(store_grid(&png(600, 900)), Some("png"));
        assert!(standard_poster(&png(1200, 1800)));
        for dimensions in [(675, 900), (342, 482), (660, 930), (300, 450), (900, 600)] {
            let bytes = png(dimensions.0, dimensions.1);
            assert!(!standard_poster(&bytes));
            assert_eq!(store_grid(&bytes), None);
        }
        for (width, height) in [(900, 600), (512, 512), (64, 900), (32, 40)] {
            assert_eq!(portrait_extension(&png(width, height)), None);
        }
    }

    #[test]
    fn automatic_portrait_download_is_limited_to_known_artwork_hosts() {
        assert!(trusted_portrait("https://shared.fastly.steamstatic.com/store/capsule.jpg").is_some());
        assert!(trusted_portrait("https://images.launchbox-app.com/cover.jpg").is_some());
        assert!(trusted_portrait("https://images.launchbox-app.com.evil.test/cover.jpg").is_none());
        assert!(trusted_portrait("https://steamstatic.com.evil.test/cover").is_none());
        assert!(trusted_portrait("https://user@steamstatic.com/cover").is_none());
        assert!(trusted_portrait("https://127.0.0.1/cover").is_none());
        assert!(trusted_portrait("http://steamstatic.com/cover").is_none());
    }
}
