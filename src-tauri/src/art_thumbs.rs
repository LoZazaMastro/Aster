//! Downscaled copies of local artwork, served on the `aster-thumb` protocol.
//!
//! The library shows hundreds of covers at about 300 px, and the Home's background is a screen
//! wide; the files on disk are 1200×1800 covers and 3840 px heroes of 1–5 MB. Through the `asset`
//! protocol every one of them is read whole (on Windows on the UI thread, one at a time, since
//! that handler is synchronous), copied to WebView2 and decoded at full size by the page.
//!
//! `http://aster-thumb.localhost/<encoded path>?max=<px>` (`aster-thumb://localhost/...` off
//! Windows) answers with the picture scaled so that its long edge is at most `max`, from a disk
//! cache keyed by path, size, modification time and `max`. The handler is asynchronous: the work
//! runs on blocking threads, a few at a time, never on the UI thread. Only files the asset scope
//! already allows are served. Pictures that are small already, animated, or in a format the
//! `image` crate can't read come back as they are, so the page needs no second request.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::UNIX_EPOCH;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::{DynamicImage, ImageEncoder, ImageReader, Limits};

/// Bump when the output changes (filter, quality, format), so old files are not served again.
const VERSION: u32 = 1;
pub const MIN_EDGE: u32 = 64;
pub const MAX_EDGE: u32 = 3840;
/// Pictures this small (in bytes) that already fit are cheaper to send than to re-encode.
const KEEP_ORIGINAL_BYTES: u64 = 640 * 1024;
/// Nothing bigger is decoded: a corrupt header must not allocate gigabytes.
const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
const JPEG_QUALITY: u8 = 86;
/// The disk cache is trimmed to this size, oldest files first.
// 768 MB was nearly full with the PC and emulated libraries together (699 MB): copies got pruned and made again.
pub const CACHE_BUDGET: u64 = 1536 * 1024 * 1024;
/// At most this many pictures are decoded at once: the rest wait. Cache hits never wait (see `handle`).
const PARALLEL_DECODES: usize = 3;

pub struct Thumb {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

/// The size asked for, rounded up to a multiple of 64 so the cache doesn't fill with near-copies.
pub fn clamp_edge(max: u32) -> u32 {
    let max = max.clamp(MIN_EDGE, MAX_EDGE);
    max.div_ceil(64) * 64
}

/// `/C%3A%5Cart%5Cx.jpg?max=640` → (`C:\art\x.jpg`, 640). The query is optional.
pub fn parse_request(path: &str, query: Option<&str>) -> Option<(PathBuf, u32)> {
    let encoded = path.strip_prefix('/').unwrap_or(path);
    if encoded.is_empty() {
        return None;
    }
    let decoded = percent_encoding::percent_decode_str(encoded).decode_utf8().ok()?;
    let file = PathBuf::from(decoded.as_ref());
    if !file.is_absolute() || file.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return None;
    }
    let max = query
        .unwrap_or("")
        .split('&')
        .find_map(|pair| pair.strip_prefix("max="))
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(640);
    Some((file, clamp_edge(max)))
}

pub fn mime_for(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        _ => return None,
    })
}

/// FNV-1a: stable across builds and platforms, unlike `DefaultHasher`.
fn fnv1a(parts: &[&[u8]]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in part.iter() {
            hash ^= *byte as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// A file name for this picture at this size. Any change to the source (size or time) gives a new
/// name, so a replaced cover is never shown from the old copy.
pub fn cache_name(path: &Path, len: u64, modified_nanos: u128, max: u32) -> String {
    let lower = path.to_string_lossy().to_lowercase();
    let hash = fnv1a(&[lower.as_bytes(), &len.to_le_bytes(), &modified_nanos.to_le_bytes(), &max.to_le_bytes(), &VERSION.to_le_bytes()]);
    format!("{hash:016x}-{max}")
}

/// Animated covers stay as they are: a still frame would lose what the player picked them for.
pub fn is_animated(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"GIF8") {
        return true;
    }
    // WebP: RIFF....WEBPVP8X with the animation flag.
    if bytes.len() >= 21 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" && &bytes[12..16] == b"VP8X" {
        return bytes[20] & 0x02 != 0;
    }
    // APNG: an acTL chunk before the first IDAT.
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        let mut offset = 8usize;
        while offset + 8 <= bytes.len() {
            let len = u32::from_be_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]]) as usize;
            let kind = &bytes[offset + 4..offset + 8];
            if kind == b"acTL" {
                return true;
            }
            if kind == b"IDAT" {
                return false;
            }
            offset = offset.saturating_add(12).saturating_add(len);
        }
    }
    false
}

/// Scale so the long edge is at most `max`; None when it fits already.
pub fn fit(width: u32, height: u32, max: u32) -> Option<(u32, u32)> {
    let long = width.max(height);
    if long <= max || width == 0 || height == 0 {
        return None;
    }
    let scale = max as f64 / long as f64;
    Some((((width as f64 * scale).round() as u32).max(1), ((height as f64 * scale).round() as u32).max(1)))
}

/// Scales with each pixel's colour weighted by its opacity. Averaged as stored, the invisible pixels
/// around a logo or a cut-out cover (black or white under zero alpha) bleed into its edge as a dark
/// or light rim once it is shrunk.
pub(crate) fn scale(image: DynamicImage, w: u32, h: u32, crop: bool) -> DynamicImage {
    let resize = |image: DynamicImage| if crop {
        image.resize_to_fill(w, h, image::imageops::FilterType::Triangle)
    } else { image.thumbnail_exact(w, h) };
    if !image.color().has_alpha() { return resize(image); }
    let mut rgba = image.to_rgba8();
    if rgba.pixels().all(|pixel| pixel.0[3] == 255) { return resize(image); }
    drop(image);
    for pixel in rgba.pixels_mut() {
        let alpha = u16::from(pixel.0[3]);
        for channel in &mut pixel.0[..3] { *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8; }
    }
    let mut scaled = resize(DynamicImage::ImageRgba8(rgba)).into_rgba8();
    for pixel in scaled.pixels_mut() {
        let alpha = u16::from(pixel.0[3]);
        if alpha == 0 { pixel.0[..3].fill(0); continue; }
        for channel in &mut pixel.0[..3] { *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8; }
    }
    DynamicImage::ImageRgba8(scaled)
}

fn has_transparency(image: &DynamicImage) -> bool {
    if !image.color().has_alpha() {
        return false;
    }
    image.to_rgba8().pixels().any(|pixel| pixel.0[3] < 255)
}

/// Decodes, scales and encodes: JPEG for opaque art, PNG where it has transparency (logos, cut-out covers).
/// None when the picture is best served as it is: animated, small already, or a heavy file that
/// fits and comes out no lighter. A picture that was scaled down is always kept, even when its file
/// is no smaller than a heavily compressed original: the page decodes fewer pixels, and the copy is
/// made once instead of at every request.
pub fn make_thumbnail(bytes: &[u8], max: u32) -> Result<Option<Thumb>, String> {
    encode_thumbnail(bytes, max, false)
}

fn encode_thumbnail(bytes: &[u8], max: u32, portrait: bool) -> Result<Option<Thumb>, String> {
    if is_animated(bytes) {
        return Ok(None);
    }
    let reader = || -> Result<ImageReader<std::io::Cursor<&[u8]>>, String> {
        let mut reader = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(16384);
        limits.max_image_height = Some(16384);
        limits.max_alloc = Some(512 * 1024 * 1024);
        reader.limits(limits);
        Ok(reader)
    };
    // The header first: a picture that fits already is never decoded here.
    let (width, height) = reader()?.into_dimensions().map_err(|e| e.to_string())?;
    // Epic returns 675×900 for a 600×900 request. Crop the centre of portrait
    // art only, keeping square icons and landscape fallbacks intact.
    let crop = portrait && width < height && (width, height) != (600, 900);
    let (w, h) = match fit(width, height, max) {
        _ if crop => (600, 900),
        Some(size) => size,
        // Fits, but a heavy file (a 2.5 MB PNG background): the same pixels as a JPEG decode far faster.
        None if bytes.len() as u64 > KEEP_ORIGINAL_BYTES => (width, height),
        None => return Ok(None),
    };
    let image = reader()?.decode().map_err(|e| e.to_string())?;
    // `thumbnail_exact` averages every source pixel under each output pixel (an area filter): no
    // aliasing when shrinking, and 2–3× faster than a Triangle resize of a 3840 px background.
    let resized = (w, h) != (width, height);
    let scaled = if crop || resized { scale(image, w, h, crop) } else { image };
    let mut out = Vec::with_capacity((w * h) as usize / 4);
    if has_transparency(&scaled) {
        let rgba = scaled.to_rgba8();
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, PngFilter::Adaptive)
            .write_image(rgba.as_raw(), w, h, image::ExtendedColorType::Rgba8)
            .map_err(|e| e.to_string())?;
        Ok((resized || out.len() < bytes.len()).then_some(Thumb { bytes: out, mime: "image/png" }))
    } else {
        let rgb = scaled.to_rgb8();
        JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
            .write_image(rgb.as_raw(), w, h, image::ExtendedColorType::Rgb8)
            .map_err(|e| e.to_string())?;
        Ok((resized || out.len() < bytes.len()).then_some(Thumb { bytes: out, mime: "image/jpeg" }))
    }
}

/// The file and the cache name for this picture at this size.
fn source(path: &Path, max: u32) -> Result<(&'static str, String), String> {
    let original_mime = mime_for(path).ok_or("not a picture")?;
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_SOURCE_BYTES {
        return Err("not a usable file".into());
    }
    let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    Ok((original_mime, cache_name(path, meta.len(), modified, max)))
}

/// An empty file beside the copies: this picture, at this size, is served as it is (it fits, is
/// animated, or `image` can't read it). Without it the file was read and examined again at every
/// request, behind the pictures being decoded, and again by `prepare` at every start.
fn original_marker(cache_dir: &Path, name: &str) -> PathBuf {
    cache_dir.join(format!("{name}.orig"))
}

/// Andrea, 23 Dec: copies of pictures that are no longer shown must not stay. A copy carries the day it
/// was last asked for as its file time (nothing else reads that time: the name comes from the source). Set
/// at most once per session and only when it is a day old, so a hit costs one look at the file.
fn mark_used(copy: &Path) {
    use std::sync::Mutex;
    static MARKED: Mutex<Option<std::collections::HashSet<PathBuf>>> = Mutex::new(None);
    if !MARKED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(copy.to_owned()) { return; }
    let now = std::time::SystemTime::now();
    let fresh = fs::metadata(copy).and_then(|meta| meta.modified())
        .is_ok_and(|time| now.duration_since(time).is_ok_and(|age| age < std::time::Duration::from_secs(24 * 3600)));
    if !fresh {
        let _ = fs::File::options().write(true).open(copy).and_then(|file| file.set_modified(now));
    }
}

/// The names, without extension, of every copy this picture can have: each size, plain and store portrait.
pub(crate) fn copy_names(path: &Path) -> Vec<String> {
    (MIN_EDGE..=MAX_EDGE).step_by(64).filter_map(|max| source(path, max).ok())
        .flat_map(|(_, name)| [format!("{name}-portrait"), name]).collect()
}

/// Removes every copy of this picture, before the picture itself goes. Returns how many files.
pub(crate) fn forget(path: &Path, cache_dir: &Path) -> usize {
    copy_names(path).iter().flat_map(|name| ["jpg", "png", "orig"].map(|ext| cache_dir.join(format!("{name}.{ext}"))))
        .filter(|copy| fs::remove_file(copy).is_ok()).count()
}

/// Removes the copies nothing has asked for in `age`. Returns how many files and bytes.
pub(crate) fn prune_unused(cache_dir: &Path, age: std::time::Duration, now: std::time::SystemTime) -> (usize, u64) {
    let (mut files, mut bytes) = (0, 0);
    for entry in fs::read_dir(cache_dir).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || !meta.modified().is_ok_and(|time| now.duration_since(time).is_ok_and(|passed| passed >= age)) { continue; }
        if fs::remove_file(entry.path()).is_ok() {
            files += 1;
            bytes += meta.len();
        }
    }
    (files, bytes)
}

fn read_cached(cache_dir: &Path, name: &str) -> Option<Thumb> {
    for (ext, mime) in [("jpg", "image/jpeg"), ("png", "image/png")] {
        let copy = cache_dir.join(format!("{name}.{ext}"));
        if let Ok(bytes) = fs::read(&copy) {
            if !bytes.is_empty() {
                mark_used(&copy);
                return Some(Thumb { bytes, mime });
            }
        }
    }
    None
}

/// The copy made already, if there is one: a file read, no decoding. None when it must be made
/// (or when the picture is served as it is, which `load_or_make` decides).
pub fn cached(path: &Path, max: u32, cache_dir: &Path) -> Result<Option<Thumb>, String> {
    cached_image(path, max, cache_dir, false)
}

fn cached_image(path: &Path, max: u32, cache_dir: &Path, portrait: bool) -> Result<Option<Thumb>, String> {
    let (original_mime, name) = source(path, max)?;
    let name = if portrait { format!("{name}-portrait") } else { name };
    if let Some(thumb) = read_cached(cache_dir, &name) {
        return Ok(Some(thumb));
    }
    let marker = original_marker(cache_dir, &name);
    if marker.exists() {
        mark_used(&marker);
        return Ok(Some(Thumb { bytes: fs::read(path).map_err(|e| e.to_string())?, mime: original_mime }));
    }
    Ok(None)
}

/// Whether the copy is made already, without reading it (`prepare` checks a whole library at a time).
pub fn is_cached(path: &Path, max: u32, cache_dir: &Path) -> bool {
    let Ok((_, name)) = source(path, max) else { return false };
    let copy = ["jpg", "png"].iter().map(|ext| cache_dir.join(format!("{name}.{ext}")))
        .find(|copy| fs::metadata(copy).is_ok_and(|meta| meta.len() > 0))
        .or_else(|| Some(original_marker(cache_dir, &name)).filter(|marker| marker.exists()));
    if let Some(copy) = &copy { mark_used(copy); }
    copy.is_some()
}

/// The scaled picture from the cache, made now if it isn't there. Errors mean "serve nothing";
/// a picture that can't be scaled is served as it is.
pub fn load_or_make(path: &Path, max: u32, cache_dir: &Path) -> Result<Thumb, String> {
    load_image(path, max, cache_dir, false)
}

fn load_image(path: &Path, max: u32, cache_dir: &Path, portrait: bool) -> Result<Thumb, String> {
    let (original_mime, name) = source(path, max)?;
    let name = if portrait { format!("{name}-portrait") } else { name };
    if let Some(thumb) = read_cached(cache_dir, &name) {
        return Ok(thumb);
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if original_marker(cache_dir, &name).exists() {
        return Ok(Thumb { bytes, mime: original_mime });
    }
    let made = match encode_thumbnail(&bytes, max, portrait) {
        Ok(Some(thumb)) => thumb,
        // Fits already, animated, or no lighter (`Ok(None)`); or a format `image` can't read (AVIF,
        // ICO…), which the page's decoder may manage: the original, untouched, and remembered as such.
        Ok(None) | Err(_) => {
            if fs::create_dir_all(cache_dir).is_ok() {
                let _ = fs::File::create(original_marker(cache_dir, &name));
            }
            return Ok(Thumb { bytes, mime: original_mime });
        }
    };
    let ext = if made.mime == "image/png" { "png" } else { "jpg" };
    if fs::create_dir_all(cache_dir).is_ok() {
        let target = cache_dir.join(format!("{name}.{ext}"));
        // Two requests for the same copy can make it at once (the page and `prepare`): each writes
        // its own temporary file, and the rename keeps one whole copy either way.
        static TEMPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let serial = TEMPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp = cache_dir.join(format!("{name}.{ext}.{}-{serial}.tmp", std::process::id()));
        let written = fs::File::create(&temp).and_then(|mut file| file.write_all(&made.bytes).and_then(|_| file.sync_all()));
        if written.is_ok() && fs::rename(&temp, &target).is_ok() {
            maybe_prune(cache_dir);
        } else {
            let _ = fs::remove_file(&temp);
        }
    }
    Ok(made)
}

/// Removes the least recently written files until the folder is under `budget` bytes.
/// Returns how many bytes it freed.
pub fn prune(cache_dir: &Path, budget: u64) -> u64 {
    let Ok(entries) = fs::read_dir(cache_dir) else { return 0 };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            meta.is_file().then(|| (meta.modified().unwrap_or(UNIX_EPOCH), meta.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    if total <= budget {
        return 0;
    }
    files.sort_by_key(|(time, _, _)| *time);
    let mut freed = 0;
    for (_, len, path) in files {
        if total <= budget * 9 / 10 {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total -= len;
            freed += len;
        }
    }
    freed
}

pub(crate) fn maybe_prune(cache_dir: &Path) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static WRITES: AtomicUsize = AtomicUsize::new(0);
    if WRITES.fetch_add(1, Ordering::Relaxed) % 256 == 0 {
        prune(cache_dir, CACHE_BUDGET);
    }
}

fn decode_slots() -> Arc<tokio::sync::Semaphore> {
    static SLOTS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    SLOTS.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(PARALLEL_DECODES))).clone()
}

/// Makes the thumbnails the page is about to ask for (the library's covers, the Home's
/// backgrounds) while nothing else is happening, one at a time: a request from the page waits for
/// at most the picture in progress. Returns how many are ready. A second call while one runs does nothing.
pub async fn prepare(items: Vec<(PathBuf, u32)>, cache_dir: PathBuf) -> usize {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::AcqRel) {
        return 0;
    }
    let mut ready = 0;
    for (path, max) in items {
        let max = clamp_edge(max);
        // Copies made on an earlier run are only checked: no decode slot taken from the page.
        let (probe_path, probe_cache) = (path.clone(), cache_dir.clone());
        if matches!(tauri::async_runtime::spawn_blocking(move || is_cached(&probe_path, max, &probe_cache)).await, Ok(true)) {
            ready += 1;
            continue;
        }
        let Ok(slot) = decode_slots().acquire_owned().await else { break };
        let cache = cache_dir.clone();
        let made = tauri::async_runtime::spawn_blocking(move || load_or_make(&path, max, &cache).is_ok()).await;
        drop(slot);
        if matches!(made, Ok(true)) {
            ready += 1;
        }
    }
    RUNNING.store(false, Ordering::Release);
    ready
}

fn response(status: u16, thumb: Option<Thumb>) -> tauri::http::Response<Vec<u8>> {
    let builder = tauri::http::Response::builder()
        .status(status)
        // The accent colour reads these pixels through a canvas: same rule as the asset protocol.
        .header("Access-Control-Allow-Origin", "*");
    match thumb {
        Some(thumb) => builder
            .header("Content-Type", thumb.mime)
            .header("Content-Length", thumb.bytes.len().to_string())
            .header("Cache-Control", "no-cache")
            .body(thumb.bytes),
        None => builder.body(Vec::new()),
    }
    .expect("valid thumbnail response")
}

/// Andrea, 11 Dec: The Getaway: Black Monday stayed heavy after R148: its chosen cover is a LaunchBox address,
/// 6096×8579 (52 million pixels), decoded whole by the page at every showing, and on his profile 664 chosen pictures
/// are web addresses. `/remote?url=<address>&max=<px>` fetches such a picture once into `Cache\remote-art` and
/// serves it scaled like a local one. The page keeps the address itself as the fallback (artLoader.ts).
pub const REMOTE_BUDGET: u64 = 1024 * 1024 * 1024;

pub fn remote_dir() -> PathBuf {
    crate::paths::get().cache().join("remote-art")
}

/// `url=https%3A%2F%2F…&max=640` → (address, size). Only http(s) addresses of pictures.
pub fn parse_remote(query: Option<&str>) -> Option<(String, u32)> {
    let mut url = None;
    let mut max = 640;
    for pair in query.unwrap_or("").split('&') {
        if let Some(value) = pair.strip_prefix("url=") {
            url = Some(percent_encoding::percent_decode_str(value).decode_utf8().ok()?.into_owned());
        } else if let Some(value) = pair.strip_prefix("max=") {
            max = value.parse().unwrap_or(640);
        }
    }
    let url = url?;
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")).then_some((url, clamp_edge(max)))
}

/// The file name of the address in the cache: its hash, with the picture's own extension.
pub fn remote_name(url: &str, content_type: Option<&str>) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    let from_path = ["jpg", "jpeg", "png", "webp", "gif"].into_iter().find(|ext| path.ends_with(&format!(".{ext}")));
    let from_type = content_type.and_then(|kind| match kind.split(';').next().unwrap_or("").trim() {
        "image/jpeg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/webp" => Some("webp"),
        "image/gif" => Some("gif"),
        _ => None,
    });
    format!("{:016x}.{}", fnv1a(&[url.as_bytes()]), from_path.or(from_type).unwrap_or("jpg"))
}

/// The name a web picture has in the cache, without its extension.
pub(crate) fn remote_stem(url: &str) -> String {
    remote_name(url, None).split('.').next().unwrap_or_default().to_owned()
}

pub(crate) fn remote_cached(dir: &Path, url: &str) -> Option<PathBuf> {
    let stem = remote_name(url, None);
    let stem = stem.split('.').next().unwrap_or_default().to_owned();
    fs::read_dir(dir).ok()?.flatten().map(|entry| entry.path())
        .find(|path| path.file_stem().and_then(|s| s.to_str()) == Some(stem.as_str())
            && path.extension().and_then(|e| e.to_str()).is_some_and(|e| e != "tmp")
            && fs::metadata(path).is_ok_and(|meta| meta.len() > 0))
}

/// The address's picture on disk, fetched now if it isn't there.
async fn remote_file(url: &str) -> Result<PathBuf, String> {
    let dir = remote_dir();
    if let Some(path) = remote_cached(&dir, url) {
        return Ok(path);
    }
    let response = crate::art::client().get(url).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    let kind = response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_owned);
    if kind.as_deref().is_some_and(|kind| !kind.starts_with("image/")) {
        return Err("not a picture".into());
    }
    if response.content_length().is_some_and(|len| len > MAX_SOURCE_BYTES) {
        return Err("too large".into());
    }
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_SOURCE_BYTES {
        return Err("not a usable picture".into());
    }
    let target = dir.join(remote_name(url, kind.as_deref()));
    let temp_dir = dir.clone();
    let written = tauri::async_runtime::spawn_blocking(move || -> Result<PathBuf, String> {
        fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;
        static TEMPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let serial = TEMPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp = temp_dir.join(format!("{}.{}-{serial}.tmp", target.file_name().and_then(|n| n.to_str()).unwrap_or("art"), std::process::id()));
        let result = fs::File::create(&temp).and_then(|mut file| file.write_all(&bytes).and_then(|_| file.sync_all()))
            .and_then(|_| fs::rename(&temp, &target));
        if let Err(error) = result {
            let _ = fs::remove_file(&temp);
            return Err(error.to_string());
        }
        // A huge original (52 million pixels) is capped once here, not decoded whole for every size asked.
        if let Err(error) = crate::art_shrink::shrink_file(&target) {
            crate::log::warn(&format!("artwork: could not scale down a web picture: {error}"));
        }
        maybe_prune_remote(&temp_dir);
        Ok(target)
    }).await.map_err(|e| e.to_string())??;
    Ok(written)
}

fn maybe_prune_remote(dir: &Path) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static WRITES: AtomicUsize = AtomicUsize::new(0);
    if WRITES.fetch_add(1, Ordering::Relaxed) % 128 == 0 {
        prune(dir, REMOTE_BUDGET);
    }
}

/// The `aster-thumb` protocol. Registered with `register_asynchronous_uri_scheme_protocol`.
pub fn handle<R: tauri::Runtime>(
    context: tauri::UriSchemeContext<'_, R>,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    use tauri::Manager;
    if context.webview_label() != "main" {
        return responder.respond(response(403, None));
    }
    let app = context.app_handle().clone();
    let portrait = request.uri().query().is_some_and(|q| q.split('&').any(|p| p == "portrait=1"));
    if request.uri().path() == "/remote" {
        let Some((url, max)) = parse_remote(request.uri().query()) else {
            return responder.respond(response(400, None));
        };
        let cache_dir = crate::paths::get().cache().join("art-thumbs");
        tauri::async_runtime::spawn(async move {
            // The download never holds a decode slot: only the scaling does.
            let path = match remote_file(&url).await {
                Ok(path) => path,
                Err(_) => return responder.respond(response(502, None)),
            };
            let (probe_path, probe_cache) = (path.clone(), cache_dir.clone());
            if let Ok(Ok(Some(thumb))) = tauri::async_runtime::spawn_blocking(move || cached_image(&probe_path, max, &probe_cache, portrait)).await {
                return responder.respond(response(200, Some(thumb)));
            }
            let Ok(_slot) = decode_slots().acquire_owned().await else {
                return responder.respond(response(500, None));
            };
            match tauri::async_runtime::spawn_blocking(move || load_image(&path, max, &cache_dir, portrait)).await {
                Ok(Ok(thumb)) => responder.respond(response(200, Some(thumb))),
                Ok(Err(_)) => responder.respond(response(404, None)),
                Err(_) => responder.respond(response(500, None)),
            }
        });
        return;
    }
    let Some((path, max)) = parse_request(request.uri().path(), request.uri().query()) else {
        return responder.respond(response(400, None));
    };
    // Same files as the asset protocol, no others.
    if mime_for(&path).is_none() || !app.asset_protocol_scope().is_allowed(&path) {
        return responder.respond(response(403, None));
    }
    let cache_dir = crate::paths::get().cache().join("art-thumbs");
    tauri::async_runtime::spawn(async move {
        // A copy made already is a file read: it never waits behind pictures being decoded, so the
        // covers seen before come back at once even while new ones are being made.
        let (probe_path, probe_cache) = (path.clone(), cache_dir.clone());
        if let Ok(Ok(Some(thumb))) = tauri::async_runtime::spawn_blocking(move || cached_image(&probe_path, max, &probe_cache, portrait)).await {
            return responder.respond(response(200, Some(thumb)));
        }
        let Ok(_slot) = decode_slots().acquire_owned().await else {
            return responder.respond(response(500, None));
        };
        let made = tauri::async_runtime::spawn_blocking(move || load_image(&path, max, &cache_dir, portrait)).await;
        match made {
            Ok(Ok(thumb)) => responder.respond(response(200, Some(thumb))),
            Ok(Err(_)) => responder.respond(response(404, None)),
            Err(_) => responder.respond(response(500, None)),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_portraits_use_a_separate_two_by_three_copy() {
        for (width, height) in [(675, 900), (1200, 1600), (400, 800)] {
            let input = image::RgbImage::from_pixel(width, height, image::Rgb([90, 100, 120]));
            let mut jpeg = Vec::new();
            JpegEncoder::new(&mut jpeg).encode_image(&input).unwrap();
            let output = encode_thumbnail(&jpeg, 960, true).unwrap().unwrap();
            let image = image::load_from_memory(&output.bytes).unwrap();
            assert_eq!((image.width(), image.height()), (600, 900));
        }
    }

    #[test]
    fn reads_remote_addresses_and_names_them_by_picture_type() {
        let (url, max) = parse_remote(Some("url=https%3A%2F%2Fimages.launchbox-app.com%2Fr2_a.jpg&max=600")).unwrap();
        assert_eq!((url.as_str(), max), ("https://images.launchbox-app.com/r2_a.jpg", 640));
        assert!(parse_remote(Some("url=file%3A%2F%2F%2FC%3A%2Fx.jpg")).is_none());
        assert!(parse_remote(Some("max=600")).is_none());
        assert!(remote_name("https://x.test/a.PNG?w=600", None).ends_with(".png"));
        assert!(remote_name("https://x.test/image?id=1", Some("image/webp")).ends_with(".webp"));
        assert!(remote_name("https://x.test/image?id=1", None).ends_with(".jpg"));
        assert_eq!(remote_name("https://x.test/a.jpg", None), remote_name("https://x.test/a.jpg", Some("image/png")));
    }

    #[test]
    fn rounds_and_clamps_the_size() {
        assert_eq!(clamp_edge(1), 64);
        assert_eq!(clamp_edge(640), 640);
        assert_eq!(clamp_edge(641), 704);
        assert_eq!(clamp_edge(99_999), 3840);
    }

    #[test]
    fn reads_the_path_and_size_from_the_address() {
        #[cfg(windows)]
        {
            let (path, max) = parse_request("/C%3A%5CAster%5Cart%5Cab-portrait.jpg", Some("max=600")).unwrap();
            assert_eq!(max, 640);
            assert_eq!(path, PathBuf::from(r"C:\Aster\art\ab-portrait.jpg"));
            assert!(parse_request("/C%3A%5CAster%5C..%5Cx.png", None).is_none());
        }
        assert!(parse_request("/", None).is_none());
        assert!(parse_request("/relative%2Fx.jpg", None).is_none());
        #[cfg(not(windows))]
        {
            assert!(parse_request("/%2Fhome%2F..%2Fetc%2Fx.png", None).is_none());
            let (unix, default) = parse_request("/%2Fhome%2Fa%2Fb.png", None).unwrap();
            assert_eq!(unix, PathBuf::from("/home/a/b.png"));
            assert_eq!(default, 640);
        }
    }

    #[test]
    fn cache_names_follow_the_file() {
        let path = Path::new("/art/a.jpg");
        let a = cache_name(path, 10, 5, 640);
        assert_eq!(a, cache_name(Path::new("/ART/A.jpg"), 10, 5, 640));
        assert_ne!(a, cache_name(path, 11, 5, 640));
        assert_ne!(a, cache_name(path, 10, 6, 640));
        assert_ne!(a, cache_name(path, 10, 5, 704));
        assert!(a.ends_with("-640"));
    }

    #[test]
    fn fits_the_long_edge() {
        assert_eq!(fit(1200, 1800, 640), Some((427, 640)));
        assert_eq!(fit(3840, 1240, 1920), Some((1920, 620)));
        assert_eq!(fit(600, 900, 960), None);
        assert_eq!(fit(0, 900, 64), None);
    }

    #[test]
    fn spots_animated_pictures() {
        assert!(is_animated(b"GIF89a...."));
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
        webp.extend_from_slice(&[0, 0, 0, 0, 0x02]);
        assert!(is_animated(&webp));
        webp[20] = 0x10;
        assert!(!is_animated(&webp));
        let mut apng = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        apng.extend_from_slice(&[0, 0, 0, 0]);
        apng.extend_from_slice(b"acTL");
        apng.extend_from_slice(&[0, 0, 0, 0]);
        assert!(is_animated(&apng));
    }

    fn sample(width: u32, height: u32, alpha: bool) -> Vec<u8> {
        let mut image = image::RgbaImage::new(width, height);
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            *pixel = image::Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, if alpha && x < 4 { 0 } else { 255 }]);
        }
        let mut out = Vec::new();
        PngEncoder::new(&mut out).write_image(image.as_raw(), width, height, image::ExtendedColorType::Rgba8).unwrap();
        out
    }

    #[test]
    fn scales_opaque_art_to_jpeg_and_keeps_transparency_in_png() {
        let opaque = make_thumbnail(&sample(600, 900, false), 320).unwrap().unwrap();
        assert_eq!(opaque.mime, "image/jpeg");
        let decoded = image::load_from_memory(&opaque.bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (213, 320));
        let cut_out = make_thumbnail(&sample(600, 900, true), 320).unwrap().unwrap();
        assert_eq!(cut_out.mime, "image/png");
        assert!(make_thumbnail(&sample(100, 150, false), 320).unwrap().is_none());
        assert!(make_thumbnail(b"not a picture", 320).is_err());
    }

    #[test]
    fn invisible_pixels_leave_no_rim_on_a_shrunk_logo() {
        // White logo on invisible black: the edge stays white and half transparent, never grey.
        let mut logo = image::RgbaImage::new(2, 2);
        for (x, _, pixel) in logo.enumerate_pixels_mut() {
            *pixel = if x == 0 { image::Rgba([255, 255, 255, 255]) } else { image::Rgba([0, 0, 0, 0]) };
        }
        let shrunk = scale(DynamicImage::ImageRgba8(logo), 1, 1, false).into_rgba8();
        let [r, g, b, a] = shrunk.get_pixel(0, 0).0;
        assert!((120..=135).contains(&a), "alpha {a}");
        assert!(r >= 250 && g >= 250 && b >= 250, "colour {r} {g} {b}");
    }

    #[test]
    fn caches_on_disk_and_falls_back_to_the_original() {
        let dir = std::env::temp_dir().join(format!("aster-thumbs-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("cover.png");
        fs::write(&source, sample(1200, 1800, false)).unwrap();
        let cache = dir.join("cache");
        let first = load_or_make(&source, 640, &cache).unwrap();
        assert_eq!(first.mime, "image/jpeg");
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
        let second = load_or_make(&source, 640, &cache).unwrap();
        assert_eq!(first.bytes, second.bytes);
        // The cache alone: the copy just made, and nothing for a size not made yet.
        assert_eq!(cached(&source, 640, &cache).unwrap().unwrap().bytes, first.bytes);
        assert!(cached(&source, 704, &cache).unwrap().is_none());
        assert!(is_cached(&source, 640, &cache) && !is_cached(&source, 704, &cache));
        // Small enough already: served as it is, and remembered as such (an empty marker, no copy).
        let small = dir.join("small.png");
        fs::write(&small, sample(200, 300, false)).unwrap();
        assert!(!is_cached(&small, 640, &cache));
        let same = load_or_make(&small, 640, &cache).unwrap();
        assert_eq!(same.bytes, fs::read(&small).unwrap());
        assert_eq!(same.mime, "image/png");
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 2);
        assert!(is_cached(&small, 640, &cache));
        let again = cached(&small, 640, &cache).unwrap().unwrap();
        assert_eq!((again.bytes, again.mime), (same.bytes, "image/png"));
        // Unreadable data with a picture's name: the original bytes, for the page to try.
        let broken = dir.join("broken.jpg");
        fs::write(&broken, b"nope").unwrap();
        assert_eq!(load_or_make(&broken, 640, &cache).unwrap().bytes, b"nope");
        assert!(load_or_make(&dir.join("notes.txt"), 640, &cache).is_err());
        assert!(load_or_make(&dir.join("missing.png"), 640, &cache).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_a_scaled_copy_even_when_its_file_is_no_smaller() {
        // A flat picture compresses to almost nothing as a PNG: its 1024 px JPEG is the larger file.
        let dir = std::env::temp_dir().join(format!("aster-thumbs-flat-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut flat = Vec::new();
        PngEncoder::new(&mut flat)
            .write_image(image::RgbImage::from_pixel(1100, 1100, image::Rgb([40, 90, 160])).as_raw(), 1100, 1100, image::ExtendedColorType::Rgb8)
            .unwrap();
        let made = make_thumbnail(&flat, 1024).unwrap().unwrap();
        assert!(made.bytes.len() > flat.len(), "{} <= {}", made.bytes.len(), flat.len());
        // The same picture where it fits: re-encoding gains nothing, so it is served as it is.
        assert!(make_thumbnail(&flat, 1152).unwrap().is_none());
        let source = dir.join("flat.png");
        fs::write(&source, &flat).unwrap();
        let cache = dir.join("cache");
        let first = load_or_make(&source, 1024, &cache).unwrap();
        assert_eq!(image::load_from_memory(&first.bytes).unwrap().width(), 1024);
        assert!(is_cached(&source, 1024, &cache));
        assert_eq!(cached(&source, 1024, &cache).unwrap().unwrap().bytes, first.bytes);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn copies_made_at_once_stay_whole() {
        let dir = std::env::temp_dir().join(format!("aster-thumbs-race-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("cover.png");
        fs::write(&source, sample(1200, 1800, false)).unwrap();
        let cache = dir.join("cache");
        let made: Vec<_> = (0..4)
            .map(|_| {
                let (source, cache) = (source.clone(), cache.clone());
                std::thread::spawn(move || load_or_make(&source, 512, &cache).unwrap().bytes)
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        let names: Vec<_> = fs::read_dir(&cache).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        let kept = cached(&source, 512, &cache).unwrap().unwrap();
        assert!(made.contains(&kept.bytes));
        assert_eq!(image::load_from_memory(&kept.bytes).unwrap().height(), 512);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prepares_ahead_of_time() {
        let dir = std::env::temp_dir().join(format!("aster-thumbs-prepare-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("hero.png");
        fs::write(&source, sample(1600, 500, false)).unwrap();
        let cache = dir.join("cache");
        let items = vec![(source.clone(), 640), (source.clone(), 1280), (dir.join("gone.png"), 640)];
        assert_eq!(tauri::async_runtime::block_on(prepare(items, cache.clone())), 2);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_replaced_picture_loses_its_copies_and_unused_ones_go() {
        let dir = std::env::temp_dir().join(format!("aster-thumb-forget-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("cache");
        fs::create_dir_all(&cache).unwrap();
        let (picture, other) = (dir.join("cover.jpg"), dir.join("other.jpg"));
        fs::write(&picture, b"one").unwrap();
        fs::write(&other, b"another").unwrap();
        let name = |path: &Path, max| source(path, max).unwrap().1;
        for file in [format!("{}.jpg", name(&picture, 320)), format!("{}-portrait.png", name(&picture, 960)),
            format!("{}.orig", name(&picture, 3840)), format!("{}.jpg", name(&other, 320))] {
            fs::write(cache.join(file), b"copy").unwrap();
        }
        assert_eq!(copy_names(&picture).len(), 120);
        assert_eq!(forget(&picture, &cache), 3);
        assert!(is_cached(&other, 320, &cache) && !is_cached(&picture, 320, &cache));
        let now = std::time::SystemTime::now();
        let week = std::time::Duration::from_secs(7 * 24 * 3600);
        assert_eq!(prune_unused(&cache, week, now).0, 0);
        assert_eq!(prune_unused(&cache, week, now + week * 2).0, 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prunes_the_oldest_files_first() {
        let dir = std::env::temp_dir().join(format!("aster-thumbs-prune-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for n in 0..5 {
            fs::write(dir.join(format!("{n}.jpg")), vec![0u8; 1000]).unwrap();
            let time = std::time::SystemTime::now() - std::time::Duration::from_secs(100 - n);
            fs::File::options().write(true).open(dir.join(format!("{n}.jpg"))).unwrap().set_modified(time).unwrap();
        }
        assert_eq!(prune(&dir, 10_000), 0);
        let freed = prune(&dir, 3000);
        assert_eq!(freed, 3000);
        let left: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert!(left.contains(&"4.jpg".to_string()) && left.contains(&"3.jpg".to_string()));
        let _ = fs::remove_dir_all(&dir);
    }
}
