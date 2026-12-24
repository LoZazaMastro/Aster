use crate::artwork_providers::image_size;
use crate::cover_cache::MAX_IMAGE;
use crate::emulation_metadata::ReviewMetadata;
use crate::emulators::rom_discovery::RomCandidate;
use futures::{stream, StreamExt};
use sha1::Digest;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

const IMAGE_ROOT: &str = "https://images.launchbox-app.com/";
const PARALLEL: usize = 4;
/// Failures in a row after which the image service counts as unreachable for the rest of the import.
const UNREACHABLE_AFTER: usize = 16;
static NEXT_FILE: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Square,
    Portrait,
    Landscape,
}

#[derive(Clone, Copy)]
struct ImageInfo {
    width: u32,
    height: u32,
}

impl ImageInfo {
    fn aspect(self) -> f64 {
        f64::from(self.width) / f64::from(self.height)
    }

    fn shape(self) -> Shape {
        // A disc box scanned at 1000×990 still looks square in the library.
        let aspect = self.aspect();
        if aspect < 0.91 { Shape::Portrait } else if aspect > 1.1 { Shape::Landscape } else { Shape::Square }
    }

    fn original_box(self) -> bool {
        (0.4..=2.0).contains(&self.aspect())
    }

    fn full_hd(self) -> bool {
        self.width >= 1920 && self.height >= 1080
    }

    fn square(self) -> bool {
        self.width == self.height
    }

    fn steam_hero(self) -> bool {
        (self.width, self.height) == (3840, 1240)
    }
}

type ImageFilter = fn(ImageInfo) -> bool;

fn image_info(bytes: &[u8]) -> Option<ImageInfo> {
    let (width, height, mime) = image_size(bytes)?;
    if !(8..=8192).contains(&width) || !(8..=8192).contains(&height)
        || !matches!(mime, "image/jpeg" | "image/png" | "image/webp") {
        return None;
    }
    Some(ImageInfo { width, height })
}

fn decoded_info(bytes: &[u8]) -> Option<ImageInfo> {
    let info = image_info(bytes)?;
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()?;
    Some(info)
}

fn image_file(dir: &Path, url: &str) -> Option<PathBuf> {
    if let Some(file) = url.strip_prefix(IMAGE_ROOT) {
        let (_, extension) = file.rsplit_once('.')?;
        return (!file.starts_with('.') && file.len() <= 80
            && file.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
            && ["jpg", "jpeg", "png", "webp"].iter().any(|allowed| extension.eq_ignore_ascii_case(allowed)))
            .then(|| dir.join(file));
    }
    let url = crate::cover_cache::trusted_portrait(url)?;
    let ext = Path::new(url.path()).extension().and_then(|ext| ext.to_str()).unwrap_or("img").to_ascii_lowercase();
    let ext = if ["jpg", "jpeg", "png", "webp"].contains(&ext.as_str()) { &ext } else { "img" };
    Some(dir.join(format!("{:x}.{ext}", sha1::Sha1::digest(url.as_str().as_bytes()))))
}

async fn cached_image(path: &Path) -> Option<ImageInfo> {
    let metadata = tokio::fs::symlink_metadata(path).await.ok()?;
    if !metadata.is_file() || metadata.len() > MAX_IMAGE as u64 { return None; }
    let bytes = tokio::fs::read(path).await.ok()?;
    tokio::task::spawn_blocking(move || decoded_info(&bytes)).await.ok().flatten()
}

async fn store_image(dir: &Path, path: PathBuf, bytes: Vec<u8>, wanted: impl Fn(ImageInfo) -> bool + Send + 'static) -> Option<(ImageInfo, String)> {
    let temporary = dir.join(format!("{}.{}.part", std::process::id(), NEXT_FILE.fetch_add(1, Ordering::Relaxed)));
    tokio::task::spawn_blocking(move || {
        let found = decoded_info(&bytes).filter(|found| wanted(*found))?;
        if std::fs::write(&temporary, &bytes).is_ok() && std::fs::rename(&temporary, &path).is_ok() {
            return Some((found, path.to_string_lossy().into_owned()));
        }
        let _ = std::fs::remove_file(temporary);
        None
    }).await.ok()?
}

async fn load_image(
    http: &reqwest::Client, dir: &Path, url: &str,
    wanted: impl Fn(ImageInfo) -> bool + Send + 'static, failures: &AtomicUsize,
) -> Option<(ImageInfo, String)> {
    let path = image_file(dir, url)?;
    if let Ok(metadata) = tokio::fs::symlink_metadata(&path).await {
        if !metadata.is_file() || metadata.len() > MAX_IMAGE as u64 { return None; }
        if let Some(found) = cached_image(&path).await {
            return wanted(found).then(|| (found, path.to_string_lossy().into_owned()));
        }
    }
    // A slow or briefly failing service gets a pause and another try. Only a long run of failures in
    // a row means it is unreachable, and then the saved images are kept. Stopping after one batch of
    // failures left every later game of the import without its LaunchBox background.
    let failed = failures.load(Ordering::Relaxed);
    if failed >= UNREACHABLE_AFTER { return None; }
    if failed >= PARALLEL {
        tokio::time::sleep(Duration::from_millis(500 * failed as u64)).await;
        if failures.load(Ordering::Relaxed) >= UNREACHABLE_AFTER { return None; }
    }
    let response = crate::art::send_art_read(http.get(url).header("Accept", "image/jpeg,image/png,image/webp")).await;
    let Ok(mut response) = response else {
        failures.fetch_add(1, Ordering::Relaxed);
        return None;
    };
    let status = response.status();
    if status.as_u16() == 429 || status.is_server_error() {
        failures.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    if !status.is_success() {
        failures.store(0, Ordering::Relaxed);
        return None;
    }
    if response.content_length().is_some_and(|size| size > MAX_IMAGE as u64) { return None; }

    let mut bytes = Vec::new();
    let mut detected = None;
    loop {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(_) => {
                failures.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        };
        if bytes.len().saturating_add(chunk.len()) > MAX_IMAGE { return None; }
        bytes.extend_from_slice(&chunk);
        if detected.is_none() {
            detected = image_info(&bytes);
            if detected.is_some_and(|found| !wanted(found)) {
                failures.store(0, Ordering::Relaxed);
                return None;
            }
        }
    }
    failures.store(0, Ordering::Relaxed);
    detected?;
    store_image(dir, path, bytes, wanted).await
}

#[derive(Clone, Copy)]
enum ArtworkSlot {
    SquareCover,
    Logo,
}

impl ArtworkSlot {
    fn filter(self) -> ImageFilter {
        match self {
            Self::SquareCover => |image| image.shape() == Shape::Square,
            Self::Logo => |_| true,
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Self::SquareCover => "square_cover",
            Self::Logo => "logo",
        }
    }
}

struct ArtworkProviders<'a> {
    state: &'a crate::store::AppState,
    steam_key: String,
    steam_unavailable: AtomicBool,
}

impl ArtworkProviders<'_> {
    fn steam_available(&self) -> bool {
        !self.steam_key.is_empty() && !self.steam_unavailable.load(Ordering::Relaxed)
    }

    fn steam_result<T>(&self, result: Result<T, crate::failure::Failure>) -> Option<T> {
        if result.as_ref().is_err_and(crate::art::sgdb_stops_for_now) {
            self.steam_unavailable.store(true, Ordering::Relaxed);
        }
        result.ok()
    }
}

fn usable_steam_choice(choice: &crate::art::Choice) -> bool {
    !choice.animated && !choice.sensitive_motion
}

async fn steam_choices(providers: &ArtworkProviders<'_>, title: &str, console: &str, kind: &str) -> Vec<crate::art::Choice> {
    if !providers.steam_available() {
        return Vec::new();
    }
    let result = crate::art::emulation_art_choices(&providers.steam_key, kind, title, console).await;
    providers.steam_result(result).unwrap_or_default().into_iter().filter(usable_steam_choice).collect()
}

async fn iidb_cover(
    http: &reqwest::Client, dir: &Path, providers: &ArtworkProviders<'_>,
    title: &str, console: &str, wanted: ImageFilter,
) -> Option<String> {
    let covers = crate::artwork_providers::iidb_console_box_art(http, providers.state, title, console).await.ok()?;
    first_image(http, dir, &covers, wanted, &AtomicUsize::new(0)).await
}

async fn missing_artwork(
    http: &reqwest::Client, dir: &Path, providers: &ArtworkProviders<'_>,
    title: &str, console: &str, slot: ArtworkSlot,
) -> Option<String> {
    let wanted = slot.filter();
    let choices = steam_choices(providers, title, console, slot.kind()).await;
    let sources = choices.into_iter().map(|choice| choice.url).collect::<Vec<_>>();
    let steam_filter: ImageFilter = if matches!(slot, ArtworkSlot::SquareCover) { ImageInfo::square } else { wanted };
    if let Some(path) = first_image(http, dir, &sources, steam_filter, &AtomicUsize::new(0)).await {
        return Some(path);
    }
    if matches!(slot, ArtworkSlot::SquareCover) {
        return iidb_cover(http, dir, providers, title, console, wanted).await;
    }
    None
}

async fn first_image(
    http: &reqwest::Client, dir: &Path, sources: &[String], wanted: ImageFilter, failures: &AtomicUsize,
) -> Option<String> {
    for source in sources {
        if let Some((_, path)) = load_image(http, dir, source, wanted, failures).await { return Some(path); }
    }
    None
}

async fn launchbox_background(
    http: &reqwest::Client, dir: &Path, sources: &[String], failures: &AtomicUsize,
) -> (Option<String>, Option<String>) {
    let mut smaller = None;
    for source in sources {
        let wanted: ImageFilter = if smaller.is_none() {
            |image| image.shape() == Shape::Landscape
        } else {
            |image| image.shape() == Shape::Landscape && image.full_hd()
        };
        if let Some((image, path)) = load_image(http, dir, source, wanted, failures).await {
            if image.full_hd() { return (Some(path), smaller); }
            smaller = Some(path);
        }
    }
    (None, smaller)
}

async fn preferred_background(
    http: &reqwest::Client, dir: &Path, launchbox: &[String], title: &str, console: &str,
    providers: &ArtworkProviders<'_>, failures: &AtomicUsize,
) -> Option<String> {
    let (preferred, smaller) = launchbox_background(http, dir, launchbox, failures).await;
    if preferred.is_some() { return preferred; }
    let steam_id = if providers.steam_available() {
        providers.steam_result(crate::art::emulation_art_game(&providers.steam_key, title, console).await).flatten()
    } else { None };
    let steam_failures = AtomicUsize::new(0);
    if let Some(id) = steam_id {
        let result = crate::art::emulation_hero_choices(&providers.steam_key, id, true).await;
        let sources = providers.steam_result(result).unwrap_or_default().into_iter()
            .filter(usable_steam_choice).map(|choice| choice.url).collect::<Vec<_>>();
        if let Some(path) = first_image(http, dir, &sources, ImageInfo::steam_hero, &steam_failures).await {
            return Some(path);
        }
    }
    let landscape: ImageFilter = |image| image.shape() == Shape::Landscape;
    if let Ok(sources) = crate::artwork_providers::iidb_console_backgrounds(http, providers.state, title, console).await {
        if let Some(path) = first_image(http, dir, &sources, landscape, &AtomicUsize::new(0)).await {
            return Some(path);
        }
    }
    if let Some(id) = steam_id.filter(|_| providers.steam_available()) {
        let result = crate::art::emulation_hero_choices(&providers.steam_key, id, false).await;
        let mut choices = providers.steam_result(result).unwrap_or_default();
        choices.sort_by_key(|choice| std::cmp::Reverse(u64::from(choice.width.unwrap_or_default()) * u64::from(choice.height.unwrap_or_default())));
        let sources = choices.into_iter().filter(usable_steam_choice)
            .filter(|choice| (choice.width, choice.height) != (Some(3840), Some(1240)))
            .map(|choice| choice.url).collect::<Vec<_>>();
        let other_hero = |image: ImageInfo| image.shape() == Shape::Landscape && !image.steam_hero();
        if let Some(path) = first_image(http, dir, &sources, other_hero, &AtomicUsize::new(0)).await {
            return Some(path);
        }
    }
    if smaller.is_some() { return smaller; }
    let sources = crate::artwork_providers::igdb_console_backgrounds(http, providers.state, title, console).await.ok()?;
    first_image(http, dir, &sources, |_| true, &AtomicUsize::new(0)).await
}

fn original_box_range(console: &str, japan: bool) -> (f64, f64) {
    match console {
        "n64" | "snes" | "sfc" if japan => (0.55, 0.92),
        "n64" | "snes" | "sfc" => (1.18, 1.60),
        "ps1" | "dreamcast" => (0.84, 1.22),
        "ps2" | "gc" | "wii" | "wiiu" | "xbox" | "xbox360" => (0.60, 0.84),
        "ps3" => (0.75, 0.98),
        "switch" => (0.53, 0.74),
        "psp" => (0.49, 0.71),
        "mega-drive" => (0.61, 0.85),
        _ => (0.40, 2.0),
    }
}

/// The catalog's regions whose boxes follow the Japanese shape.
fn eastern_region(region: &str) -> bool {
    ["Japan", "Asia", "Korea", "China", "Taiwan", "Hong Kong"].iter().any(|name| region.trim().eq_ignore_ascii_case(name))
}

fn original_box_for_console(info: ImageInfo, range: (f64, f64), longbox: bool) -> bool {
    info.width >= 96 && info.height >= 96 && ((range.0..=range.1).contains(&info.aspect())
        || longbox && (0.56..=0.74).contains(&info.aspect()))
}

fn explicitly_special(source: &str) -> bool {
    let name = source.rsplit('/').next().unwrap_or(source).to_ascii_lowercase();
    let name = name.replace(['-', '_', '+'], " ");
    ["players choice", "player's choice", "greatest hits", "platinum hits", "limited edition",
        "collectors edition", "collector's edition", "special edition", "essentials edition"]
        .iter().any(|label| name.contains(label))
}

async fn launchbox_front(
    http: &reqwest::Client, dir: &Path, metadata: &ReviewMetadata, console: &str,
    region: Option<&str>, failures: &AtomicUsize,
) -> Option<(usize, String)> {
    let markets = region.and_then(crate::emulation_metadata::region_order).unwrap_or_default();
    let catalog_id = metadata.database_id;
    if metadata.covers.is_empty() { return None; }
    let id = catalog_id.to_string();
    crate::log::emulation("INFO", "cover", &id, format_args!(
        "console={console} LaunchBox region order={markets:?} candidates={}", metadata.covers.len()));
    let japan_market = markets.first() == Some(&"Japan");
    let longbox = console == "ps1" && matches!(metadata.year, Some(1995..=1997))
        && (markets.is_empty() || markets.first() == Some(&"North America"));
    // Point 200: a Super Famicom or Japanese N64 box stands upright, the western ones lie on their side. The
    // shape follows the picture's own region, so a game LaunchBox only has in its Japanese box keeps it
    // (976 SNES and 84 N64 games on 18 Dec). Boxes of the market's own shape still come first, in the
    // market's order, so a game that had an original box keeps the same one; without a market, the West's.
    let eastern = |index: usize| metadata.cover_region(index).map_or(japan_market, eastern_region);
    let mut order: Vec<usize> = (0..metadata.covers.len()).collect();
    // Only where the two shapes differ (N64, SNES): elsewhere the catalog's order is kept as it was.
    if original_box_range(console, true) != original_box_range(console, false) {
        order.sort_by_key(|&index| eastern(index) != japan_market);
    }
    for index in order {
        let source = &metadata.covers[index];
        let range = original_box_range(console, eastern(index));
        let candidate = index + 1;
        let wanted = move |info: ImageInfo| {
            let accepted = original_box_for_console(info, range, longbox);
            if !accepted {
                crate::log::emulation("INFO", "cover", &catalog_id.to_string(), format_args!(
                    "LaunchBox candidate={candidate} rejected: size={}x{} or aspect outside {range:?}",
                    info.width, info.height));
            }
            accepted
        };
        if let Some((_, path)) = load_image(http, dir, source, wanted, failures).await {
            crate::log::emulation("INFO", "cover", &id, format_args!("LaunchBox selected candidate={candidate}"));
            return Some((index, path));
        }
    }
    None
}

async fn prepare_game(
    http: &reqwest::Client, dir: &Path, mut metadata: ReviewMetadata, console: &str,
    region: Option<&str>, providers: &ArtworkProviders<'_>, failures: &AtomicUsize,
) -> ReviewMetadata {
    let id = metadata.database_id.to_string();
    // Regions stay with their covers: the shape check reads each cover's own region.
    metadata.retain_covers(|source| !explicitly_special(source) || {
        crate::log::emulation("INFO", "cover", &id, format_args!("LaunchBox candidate rejected: labeled edition"));
        false
    });
    let (front, square) = tokio::join!(
        launchbox_front(http, dir, &metadata, console, region, failures),
        missing_artwork(http, dir, providers, metadata.lookup_title(), console, ArtworkSlot::SquareCover),
    );
    metadata.set_prepared_cover(console, front);
    metadata.square_covers = square.filter(|path| metadata.covers.first() != Some(path)).into_iter().collect();
    metadata.backgrounds = preferred_background(http, dir, &metadata.backgrounds, metadata.lookup_title(), console, providers, failures)
        .await.into_iter().collect();
    let logo = ArtworkSlot::Logo;
    let logo_path = match first_image(http, dir, &metadata.logos, logo.filter(), failures).await {
        Some(path) => Some(path),
        None => missing_artwork(http, dir, providers, metadata.lookup_title(), console, logo).await,
    };
    metadata.logos = logo_path.into_iter().collect();
    metadata
}

pub(crate) async fn download(
    dir: &Path, state: &crate::store::AppState, games: &mut [RomCandidate],
    assignments: &crate::emulation_metadata::RomAssignments, cancelled: &AtomicBool,
    mut report: impl FnMut(usize, usize),
) {
    let work: Vec<_> = games.iter().enumerate().filter_map(|(index, game)| {
        let key = crate::emulators::emulation_path_key(game.path());
        let console = game.reviewed_platform(assignments.get(&key).map(String::as_str))?;
        let title = game.catalog_title();
        let metadata = game.review_metadata().cloned().or_else(|| ReviewMetadata::artwork_only(title))?;
        Some((index, console.to_owned(), game.region().map(str::to_owned), metadata))
    }).collect();
    if work.is_empty() || cancelled.load(Ordering::Acquire) { return; }
    let Ok(http) = reqwest::Client::builder()
        .user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (emulation artwork)"))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        // Large LaunchBox backgrounds arrive slowly with four downloads at once: a stalled one is cut by the
        // read timeout, a slow but moving one is allowed to finish.
        .read_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(90)).build() else { return; };
    let total = work.len();
    let mut done = 0;
    report(done, total);
    let providers = ArtworkProviders {
        state, steam_key: state.user.lock().unwrap().settings.steamgriddb_key.trim().to_owned(),
        steam_unavailable: AtomicBool::new(false),
    };
    let http = &http;
    let providers = &providers;
    let failures = &AtomicUsize::new(0);
    let mut pending = stream::iter(work.into_iter().map(|(index, console, region, game)| async move {
        (index, prepare_game(http, dir, game, &console, region.as_deref(), providers, failures).await)
    })).buffer_unordered(PARALLEL);
    while let Some((index, prepared)) = tokio::select! {
        next = pending.next() => next,
        _ = crate::emulation_metadata::wait_for_cancellation(cancelled) => None,
    } {
        if prepared.database_id != 0 || !prepared.covers.is_empty() || !prepared.square_covers.is_empty() || !prepared.backgrounds.is_empty() || !prepared.logos.is_empty() {
            games[index].set_metadata(prepared);
        }
        done += 1;
        if done == total || done % PARALLEL == 0 { report(done, total); }
    }
}

/// A corrected association gets the game's whole record: what the catalog knows of it and its four
/// pictures, prepared exactly as the scan prepares them.
#[tauri::command]
pub(crate) async fn emulation_association_metadata(
    app: tauri::AppHandle, platform: String, database_id: u64, region: Option<String>,
) -> Result<ReviewMetadata, String> {
    let console = crate::emulation_catalog::console_by_id(&platform).ok_or("Unknown emulation console")?.id;
    if database_id == 0 { return Err("Invalid value".into()); }
    let isolated = crate::isolated_data_dir().is_some();
    let dir = crate::paths::get().cache().join("emulation");
    let cancelled = std::sync::Arc::new(AtomicBool::new(false));
    let archive = crate::emulation_metadata::catalog_archive(&dir, &cancelled, isolated).await
        .ok_or("The emulation catalog is unavailable")?;
    let reading = cancelled.clone();
    let metadata = tauri::async_runtime::spawn_blocking(move || {
        let selected = std::collections::HashSet::from([(console, database_id)]);
        crate::emulation_metadata::exact_ids(&archive, &selected, &reading)
            .and_then(|mut found| found.remove(&(console, database_id)))
    }).await.ok().flatten().ok_or("The emulation catalog could not be read")?;
    Ok(prepared_record(&app, metadata, console, region.as_deref()).await)
}

/// The record's pictures, checked and saved as at review: its original box first. Without the network
/// (or in an isolated instance) only the facts come back, never a picture that was not checked and saved.
pub(crate) async fn prepared_record(
    app: &tauri::AppHandle, mut metadata: ReviewMetadata, console: &'static str, region: Option<&str>,
) -> ReviewMetadata {
    use tauri::Manager;
    let isolated = crate::isolated_data_dir().is_some();
    let dir = crate::paths::get().cache().join("emulation");
    if let Some(region) = region.filter(|region| region.len() <= 64) { metadata.prefer_region(region); }
    let artwork_dir = dir.join("artwork");
    let http = reqwest::Client::builder()
        .user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (emulation artwork)"))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        // Large LaunchBox backgrounds arrive slowly with four downloads at once: a stalled one is cut by the
        // read timeout, a slow but moving one is allowed to finish.
        .read_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(90)).build().ok();
    let ready = !isolated && tokio::fs::create_dir_all(&artwork_dir).await.is_ok()
        && app.asset_protocol_scope().allow_directory(&artwork_dir, true).is_ok();
    let Some(http) = http.filter(|_| ready) else {
        // As in a scan without the network: the facts, and no picture that was not checked and saved.
        metadata.retain_covers(|_| false);
        metadata.backgrounds.clear();
        metadata.logos.clear();
        return metadata;
    };
    let state = app.state::<crate::store::AppState>();
    let providers = ArtworkProviders {
        state: &state, steam_key: state.user.lock().unwrap().settings.steamgriddb_key.trim().to_owned(),
        steam_unavailable: AtomicBool::new(false),
    };
    prepare_game(&http, &artwork_dir, metadata, console, region, &providers, &AtomicUsize::new(0)).await
}

/// Request 150: the onboarding's «Square» example is the game's own IGN square cover (as the library
/// shows it), never a crop of its box. Only IGN is asked; nothing is shown when it has no exact cover.
#[tauri::command]
pub(crate) async fn emulation_square_example(app: tauri::AppHandle, title: String, console: String) -> Result<Option<String>, String> {
    use tauri::Manager;
    let console = crate::emulation_catalog::console_by_id(&console).ok_or("Unknown emulation console")?.id;
    if title.trim().is_empty() || title.chars().count() > 160 { return Err("Invalid value".into()); }
    let dir = crate::paths::get().cache().join("emulation").join("artwork");
    if tokio::fs::create_dir_all(&dir).await.is_err() || app.asset_protocol_scope().allow_directory(&dir, true).is_err() {
        return Ok(None);
    }
    let wanted = ArtworkSlot::SquareCover.filter();
    let identifier = format!("ign-square:{console}:{}", crate::art_match::search_title(&title));
    let digest = sha1::Sha1::digest(identifier.as_bytes());
    for ext in ["jpg", "png", "webp"] {
        let path = dir.join(format!("{digest:x}.{ext}"));
        if cached_image(&path).await.is_some_and(wanted) { return Ok(Some(path.to_string_lossy().into_owned())); }
    }
    let Ok(http) = reqwest::Client::builder()
        .user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (emulation artwork)"))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        // Large LaunchBox backgrounds arrive slowly with four downloads at once: a stalled one is cut by the
        // read timeout, a slow but moving one is allowed to finish.
        .read_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(90)).build() else { return Ok(None) };
    let Ok(Some((bytes, ext))) = crate::artwork_providers::ign_square_cover_for_console(&http, &title, console).await else { return Ok(None) };
    Ok(store_image(&dir, dir.join(format!("{digest:x}.{ext}")), bytes, wanted).await.map(|(_, path)| path))
}

/// Artwork returned by the scan is already validated and stored in Aster's artwork cache.
pub(crate) fn prepared_art(covers: &[String], squares: &[String], backgrounds: &[String], logos: &[String]) -> crate::model::Art {
    let directory = prepared_directory();
    let cached = |source: &str| is_prepared_file(&directory, source);
    let mut art = crate::model::Art::default();
    art.cover.extend(covers.iter().filter(|path| cached(path) && launchbox_filename(path)
        && prepared_image_info(path).is_some_and(ImageInfo::original_box)).take(1).cloned());
    art.square_cover.extend(squares.iter().filter(|path| cached(path) && !launchbox_filename(path)
        && prepared_image_info(path).is_some_and(|info| info.shape() == Shape::Square)).take(1).cloned());
    art.hero.extend(backgrounds.iter().filter(|source| cached(source)).take(1).cloned());
    art.logo.extend(logos.iter().filter(|source| cached(source)).take(1).cloned());
    art
}

fn prepared_image_info(path: &str) -> Option<ImageInfo> {
    let mut header = Vec::new();
    std::fs::File::open(path).ok()?.take(128 * 1024).read_to_end(&mut header).ok()?;
    image_info(&header)
}

fn launchbox_filename(source: &str) -> bool {
    // The catalog's flat filenames survive in our artwork directory. Other providers are keyed
    // by the SHA-1 of their URL (or IGN's lookup key), including in caches made by older builds.
    Path::new(source).file_stem().and_then(|stem| stem.to_str())
        .is_some_and(|stem| !(stem.len() == 40 && stem.bytes().all(|byte| byte.is_ascii_hexdigit())))
}

pub(crate) fn prepared_directory() -> PathBuf {
    crate::paths::get().cache().join("emulation").join("artwork")
}

/// A full, uncropped catalog front takes precedence over generated crops.
/// The file name alone does not distinguish an arcade flyer or fanart from a box.
pub(crate) fn has_original_cover(art: &crate::model::Art) -> bool {
    art.cover.first().is_some_and(|source| launchbox_filename(source) && is_prepared_file(&prepared_directory(), source))
}

pub(crate) fn has_prepared_background(art: &crate::model::Art) -> bool {
    art.hero.iter().any(|source| is_prepared_file(&prepared_directory(), source))
}

pub(crate) fn prefer_cached_original(art: &mut crate::model::Art, directory: &Path, console: Option<&str>) {
    let original = |source: &String| launchbox_filename(source) && is_prepared_file(directory, source);
    if let Some(index) = art.cover.iter().position(original) {
        art.cover[..=index].rotate_right(1);
    } else if matches!(console, Some("ps1" | "dreamcast" | "saturn")) {
        if let Some(source) = art.square_cover.iter().find(|source| original(source)) {
            art.cover.insert(0, source.clone());
        }
    }
}

pub(crate) fn restrict_automatic_covers(art: &mut crate::model::Art, directory: &Path, console: &str, title: &str, name: &str) {
    prefer_cached_original(art, directory, Some(console));
    art.cover.retain(|source| source.starts_with(IMAGE_ROOT) ||
        (launchbox_filename(source) && is_prepared_file(directory, source)));
    let ign = [title, name].map(|title| {
        let identifier = format!("ign-square:{console}:{}", crate::art_match::search_title(title));
        format!("{:x}", sha1::Sha1::digest(identifier.as_bytes()))
    });
    art.square_cover.retain(|source| !is_prepared_file(directory, source) || (!launchbox_filename(source)
        && Path::new(source).file_stem().and_then(|stem| stem.to_str()).is_none_or(|stem| !ign.iter().any(|id| id == stem))));
}

fn is_prepared_file(directory: &Path, source: &str) -> bool {
    let path = Path::new(source);
    path.parent() == Some(directory) && crate::emulators::rom_discovery::plain_path(path) && path.is_file()
}

pub(crate) fn retain_prepared_art(art: &mut crate::model::Art, directory: &Path) -> bool {
    for slot in [&mut art.cover, &mut art.square_cover, &mut art.hero, &mut art.logo] {
        slot.retain(|source| is_prepared_file(directory, source));
    }
    prefer_cached_original(art, directory, None);
    art.icon.clear();
    art.launch_background = None;
    !art.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_japanese_box_is_judged_by_its_own_region() {
        let jp = ImageInfo { width: 1608, height: 2231 };
        let usa = ImageInfo { width: 1373, height: 1000 };
        for region in ["Japan", "asia ", "Korea"] { assert!(eastern_region(region)); }
        for region in ["North America", "Europe", "World", ""] { assert!(!eastern_region(region)); }
        // A dump without a market: the Japanese box is accepted as Japanese, the western one as western.
        assert!(original_box_for_console(jp, original_box_range("snes", eastern_region("Japan")), false));
        assert!(original_box_for_console(usa, original_box_range("snes", eastern_region("North America")), false));
        assert!(!original_box_for_console(usa, original_box_range("n64", eastern_region("Japan")), false));
    }

    #[test]
    fn original_box_shape_allows_western_n64_and_playstation_longboxes() {
        let jp = ImageInfo { width: 1608, height: 2231 };
        let usa = ImageInfo { width: 1373, height: 1000 };
        assert!(!original_box_for_console(jp, original_box_range("n64", false), false));
        assert!(original_box_for_console(usa, original_box_range("n64", false), false));
        assert!(original_box_for_console(jp, original_box_range("n64", true), false));
        assert!(original_box_for_console(ImageInfo { width: 612, height: 1000 },
            original_box_range("ps1", false), true));
        assert!(explicitly_special("https://images.launchbox-app.com/Title-Greatest-Hits.jpg"));
        assert!(!explicitly_special("https://images.launchbox-app.com/uuid.jpg"));
    }

    #[test]
    fn review_artwork_accepts_only_provider_files() {
        let dir = Path::new("review-cache");
        assert_eq!(image_file(dir, "https://images.launchbox-app.com/r2_cover.jpg"), Some(dir.join("r2_cover.jpg")));
        assert!(image_file(dir, "https://images.launchbox-app.com/../cover.jpg").is_none());
        assert!(image_file(dir, "https://images.launchbox-app.com/cover.jpg?tracker=1").is_none());
        assert!(image_file(dir, "https://images.launchbox-app.com.example/cover.jpg").is_none());
    }

    fn png_info(width: u32, height: u32) -> ImageInfo {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        image_info(&bytes).unwrap()
    }

    #[test]
    fn disc_boxes_and_downloaded_squares_use_different_checks() {
        assert!(png_info(1000, 990).shape() == Shape::Square);
        assert!(!png_info(1000, 990).square());
        assert!(png_info(768, 768).square());
        assert!(png_info(600, 900).shape() == Shape::Portrait);
        assert!(png_info(1920, 1080).shape() == Shape::Landscape);
    }

    #[test]
    fn catalog_boxes_keep_their_original_shape() {
        for (width, height) in [(640, 960), (900, 940), (1500, 1050), (2085, 1472)] {
            assert!(png_info(width, height).original_box());
        }
        assert!(launchbox_filename("box-region.png"));
        assert!(!launchbox_filename("0123456789abcdef0123456789abcdef01234567.png"));
    }

    #[test]
    fn background_tiers_follow_actual_image_dimensions() {
        assert!(png_info(1920, 1080).full_hd());
        assert!(!png_info(1919, 1080).full_hd());
        assert!(!png_info(1920, 1079).full_hd());
        assert!(png_info(3840, 1240).steam_hero());
        assert!(!png_info(3840, 2160).steam_hero());
    }

    #[tokio::test]
    async fn launchbox_background_keeps_looking_after_a_smaller_image() {
        let dir = std::env::temp_dir().join(format!("aster-launchbox-background-{}-{}", std::process::id(), NEXT_FILE.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&dir).unwrap();
        let paths = [("small.png", 800, 600), ("wide-short.png", 3840, 1000), ("full.png", 1920, 1080)];
        for (name, width, height) in paths {
            image::RgbImage::new(width, height).save(dir.join(name)).unwrap();
        }
        let sources = paths.map(|(name, _, _)| format!("{IMAGE_ROOT}{name}"));
        let client = reqwest::Client::new();
        let offline = AtomicUsize::new(PARALLEL);
        let without_full = launchbox_background(&client, &dir, &sources[..2], &offline).await;
        let (preferred, smaller) = launchbox_background(&client, &dir, &sources, &offline).await;
        std::fs::remove_dir_all(&dir).unwrap();
        let file = |path: Option<String>| path.and_then(|path| Path::new(&path).file_name()?.to_str().map(str::to_owned));
        assert_eq!(file(preferred).as_deref(), Some("full.png"));
        assert_eq!(file(smaller).as_deref(), Some("small.png"));
        assert_eq!(without_full.0, None);
        assert_eq!(file(without_full.1).as_deref(), Some("small.png"));
    }
}
