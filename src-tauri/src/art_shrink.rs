//! Andrea, 11 Dec: «alcune copertine della libreria di emulazione hanno risoluzioni molto alte (The Getaway,
//! The Getaway Black Monday) e rallentano l'intero sistema … converti automaticamente le immagini scaricate
//! con un limite, sia verticali che quadrate, sia PC che emulati, quando superano una certa soglia».
//!
//! Measured on his PC: chosen covers of 4575×4575 (17.8 MB) and 1941×2912 (16.2 MB) PNGs, shown at a few hundred
//! pixels. art_thumbs scales copies for the page, but from the original every time a new size is asked, and some
//! screens load the original itself. Here every portrait or square picture in Aster's own artwork folders whose
//! long edge passes `CAP` is scaled down once, in place (same file, same format), so everything after it reads a
//! light file. Landscape pictures (backgrounds, curtains) are left as they are: they fill a 4K screen.
//! Files outside Aster's folders (a picture the player keeps elsewhere) are never touched.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::codecs::webp::WebPEncoder;
use image::{ImageEncoder, ImageReader, Limits};

/// Long edge, in pixels, past which a portrait or square picture is scaled down. A cover is drawn at most
/// about 1000 px tall on a 4K screen (the details page); 2048 keeps it sharp there with room to spare.
pub const CAP: u32 = 2048;
/// Wider than this is a landscape picture (background, banner): not capped here.
const PORTRAIT_OR_SQUARE: f64 = 1.25;
const JPEG_QUALITY: u8 = 90;
const MAX_SOURCE_BYTES: u64 = 96 * 1024 * 1024;
/// A new pass over the folders, for pictures chosen or downloaded since the last one.
const EVERY: Duration = Duration::from_secs(10 * 60);

/// Files seen already, by path, size and time: unchanged ones are not even opened again.
static SEEN: Mutex<Option<HashSet<(PathBuf, u64, u128)>>> = Mutex::new(None);

fn folders() -> Vec<PathBuf> {
    let paths = crate::paths::get();
    vec![paths.data().join("art"), paths.cache().join("emulation").join("artwork"), crate::art_thumbs::remote_dir()]
}

/// Starts the passes: the first after Aster has settled, then every ten minutes, on a thread of their own.
pub fn start() {
    let _ = std::thread::Builder::new().name("art-shrink".into()).spawn(|| {
        std::thread::sleep(Duration::from_secs(45));
        loop {
            pass();
            std::thread::sleep(EVERY);
        }
    });
}

/// One pass over every folder. Returns how many pictures were scaled down.
pub fn pass() -> usize {
    let mut shrunk = 0;
    let mut saved: u64 = 0;
    for folder in folders() {
        let mut stack = vec![folder];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(meta) = entry.metadata() else { continue };
                if meta.is_dir() { stack.push(path); continue; }
                if !meta.is_file() || !is_picture(&path) { continue; }
                let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
                let key = (path.clone(), meta.len(), modified);
                if SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).contains(&key) { continue; }
                match shrink(&path, meta.len()) {
                    Ok(Some(after)) => {
                        shrunk += 1;
                        saved += meta.len().saturating_sub(after);
                        // The file changed: it is remembered with its new size and time.
                        if let Ok(new_meta) = fs::metadata(&path) {
                            let new_modified = new_meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
                            SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert((path, new_meta.len(), new_modified));
                        }
                    }
                    Ok(None) => { SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(key); }
                    Err(error) => {
                        crate::log::warn(&format!("artwork: could not scale down {}: {error}", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
                        SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(key);
                    }
                }
            }
        }
    }
    if shrunk > 0 {
        crate::log::info(&format!("artwork: {shrunk} portrait or square pictures over {CAP} px scaled down, {} MB saved", saved / (1024 * 1024)));
    }
    shrunk
}

/// One picture, now (a web picture just fetched into the cache, art_thumbs.rs). Some(new length) when it was scaled down.
pub(crate) fn shrink_file(path: &Path) -> Result<Option<u64>, String> {
    let len = fs::metadata(path).map_err(|e| e.to_string())?.len();
    shrink(path, len)
}

fn is_picture(path: &Path) -> bool {
    matches!(path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("png" | "jpg" | "jpeg" | "webp"))
}

/// The new size when `width`×`height` is a portrait or square picture over the cap; None otherwise.
pub fn capped(width: u32, height: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 || width as f64 > height as f64 * PORTRAIT_OR_SQUARE { return None; }
    crate::art_thumbs::fit(width, height, CAP)
}

/// Scales `path` down in place when it needs it. Some(new length) when it did.
fn shrink(path: &Path, len: u64) -> Result<Option<u64>, String> {
    if len > MAX_SOURCE_BYTES { return Ok(None); }
    let reader = || -> Result<ImageReader<std::io::BufReader<fs::File>>, String> {
        let mut reader = ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(20000);
        limits.max_image_height = Some(20000);
        limits.max_alloc = Some(1024 * 1024 * 1024);
        reader.limits(limits);
        Ok(reader)
    };
    // The header only: most pictures fit and are never decoded.
    let (width, height) = reader()?.into_dimensions().map_err(|e| e.to_string())?;
    let Some((w, h)) = capped(width, height) else { return Ok(None) };
    let head = {
        let mut bytes = vec![0u8; 64 * 1024];
        let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
        let read = std::io::Read::read(&mut file, &mut bytes).map_err(|e| e.to_string())?;
        bytes.truncate(read);
        bytes
    };
    // An animated cover keeps every frame: it was picked for its movement.
    if crate::art_thumbs::is_animated(&head) { return Ok(None); }
    let format = reader()?.format();
    let image = reader()?.decode().map_err(|e| e.to_string())?;
    let scaled = crate::art_thumbs::scale(image, w, h, false);
    let mut out = Vec::with_capacity((w * h) as usize);
    // The same format as before: the file keeps its name, and whatever reads it by extension still reads it.
    match format {
        Some(image::ImageFormat::Jpeg) => {
            let rgb = scaled.to_rgb8();
            JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY).write_image(rgb.as_raw(), w, h, image::ExtendedColorType::Rgb8)
                .map_err(|e| e.to_string())?;
        }
        Some(image::ImageFormat::WebP) => {
            let rgba = scaled.to_rgba8();
            WebPEncoder::new_lossless(&mut out).write_image(rgba.as_raw(), w, h, image::ExtendedColorType::Rgba8)
                .map_err(|e| e.to_string())?;
        }
        Some(image::ImageFormat::Png) => {
            let (raw, color) = if scaled.color().has_alpha() {
                (scaled.to_rgba8().into_raw(), image::ExtendedColorType::Rgba8)
            } else {
                (scaled.to_rgb8().into_raw(), image::ExtendedColorType::Rgb8)
            };
            PngEncoder::new_with_quality(&mut out, CompressionType::Default, PngFilter::Adaptive).write_image(&raw, w, h, color)
                .map_err(|e| e.to_string())?;
        }
        _ => return Ok(None),
    }
    let temp = path.with_extension(format!("{}.shrink.tmp", path.extension().and_then(|e| e.to_str()).unwrap_or("img")));
    let written = fs::File::create(&temp).and_then(|mut file| file.write_all(&out).and_then(|_| file.sync_all()));
    if let Err(error) = written.and_then(|_| fs::rename(&temp, path)) {
        let _ = fs::remove_file(&temp);
        return Err(error.to_string());
    }
    Ok(Some(out.len() as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_only_portrait_and_square_pictures_over_the_limit() {
        assert_eq!(capped(4575, 4575), Some((2048, 2048)));
        assert_eq!(capped(1941, 2912), Some((1365, 2048)));
        assert_eq!(capped(1024, 1536), None);
        assert_eq!(capped(2048, 2048), None);
        // Backgrounds and curtains stay as they are.
        assert_eq!(capped(3840, 2160), None);
        assert_eq!(capped(3840, 1240), None);
        assert_eq!(capped(0, 100), None);
    }

    #[test]
    fn scales_a_big_square_png_in_place() {
        let dir = std::env::temp_dir().join(format!("aster-art-shrink-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cover.png");
        image::RgbImage::from_pixel(2600, 2600, image::Rgb([200, 40, 40])).save(&file).unwrap();
        let len = fs::metadata(&file).unwrap().len();
        assert!(shrink(&file, len).unwrap().is_some());
        assert_eq!(image::image_dimensions(&file).unwrap(), (2048, 2048));
        assert_eq!(image::ImageReader::open(&file).unwrap().with_guessed_format().unwrap().format(), Some(image::ImageFormat::Png));
        assert!(shrink(&file, fs::metadata(&file).unwrap().len()).unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
