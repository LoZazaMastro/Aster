use std::{io::Cursor, path::Path, sync::OnceLock, time::UNIX_EPOCH};

use image::{codecs::png::{CompressionType, FilterType, PngEncoder}, ImageEncoder, ImageFormat, ImageReader, Limits, RgbaImage};
use reqwest::Url;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use crate::{art_thumbs, curtain_background, paths};

const MAX_EDGE: u32 = 8192;
const MAX_PIXELS: u64 = 32_000_000;
const VERSION: &[u8] = b"aster-hero-crop-v1\0";

fn content_bounds(image: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (width, height) = image.dimensions();
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
    for (x, y, pixel) in image.enumerate_pixels() {
        if pixel.0[3] <= 8 { continue; }
        left = left.min(x);
        top = top.min(y);
        right = right.max(x + 1);
        bottom = bottom.max(y + 1);
    }
    if right <= left || bottom <= top || left == 0 || right == width { return None; }
    let (w, h) = (right - left, bottom - top);
    let expected = 16 * u64::from(h);
    let delta = (9 * u64::from(w)).abs_diff(expected);
    (w >= 8 && h >= 8 && delta * 100 <= expected).then_some((left, top, w, h))
}

fn crop(bytes: &[u8]) -> Result<Option<Vec<u8>>, image::ImageError> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::WebP)) || art_thumbs::is_animated(bytes) {
        return Ok(None);
    }
    let (w, h) = ImageReader::with_format(Cursor::new(bytes), reader.format().unwrap()).into_dimensions()?;
    if w > MAX_EDGE || h > MAX_EDGE || u64::from(w) * u64::from(h) > MAX_PIXELS { return Ok(None); }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode()?;
    if !decoded.color().has_alpha() { return Ok(None); }
    let rgba = decoded.into_rgba8();
    let Some((x, y, width, height)) = content_bounds(&rgba) else { return Ok(None); };
    let cut = image::imageops::crop_imm(&rgba, x, y, width, height).to_image();
    let mut encoded = Vec::new();
    PngEncoder::new_with_quality(&mut encoded, CompressionType::Fast, FilterType::Adaptive)
        .write_image(cut.as_raw(), width, height, image::ExtendedColorType::Rgba8)?;
    Ok(Some(encoded))
}

#[derive(serde::Serialize)]
pub(crate) struct HeroCrop {
    path: String,
    width: u32,
    height: u32,
}

async fn cached(app: &AppHandle, path: &Path) -> Option<HeroCrop> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path).await.ok()?;
    let mut header = [0; 24];
    file.read_exact(&mut header).await.ok()?;
    let (width, height, mime) = curtain_background::dimensions(&header)?;
    if mime != "image/png" { return None; }
    app.asset_protocol_scope().allow_file(path).ok()?;
    Some(HeroCrop { path: path.to_string_lossy().into_owned(), width, height })
}

#[tauri::command]
pub(crate) async fn hero_crop(app: AppHandle, source: String) -> Result<Option<HeroCrop>, ()> {
    if source.len() > 4096 { return Ok(None); }
    let mut hash = Sha256::new();
    hash.update(VERSION);
    hash.update(source.as_bytes());
    let remote = if source.starts_with("https://") {
        let url = Url::parse(&source).map_err(|_| ())?;
        if !curtain_background::provider_url(&url) { return Ok(None); }
        Some(url)
    } else {
        let path = Path::new(&source);
        if !path.is_absolute() || !app.asset_protocol_scope().is_allowed(path) { return Ok(None); }
        let metadata = tokio::fs::metadata(path).await.map_err(|_| ())?;
        if !metadata.is_file() { return Ok(None); }
        hash.update(metadata.len().to_le_bytes());
        let modified = metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map_or(0, |time| time.as_nanos());
        hash.update(modified.to_le_bytes());
        None
    };
    let extension = Path::new(remote.as_ref().map_or(source.as_str(), Url::path)).extension().and_then(|ext| ext.to_str());
    if extension.is_some_and(|ext| ["jpg", "jpeg", "gif", "svg", "bmp"].iter().any(|known| ext.eq_ignore_ascii_case(known))) {
        return Ok(None);
    }
    let hash = hash.finalize();
    let dir = paths::get().cache().join("art-thumbs");
    let stem = format!("hero-{hash:x}");
    let target = dir.join(format!("{stem}.png"));
    let original = dir.join(format!("{stem}.orig"));
    static SLOTS: OnceLock<[tokio::sync::Mutex<()>; 4]> = OnceLock::new();
    let slots = SLOTS.get_or_init(|| std::array::from_fn(|_| tokio::sync::Mutex::new(())));
    let _slot = slots[usize::from(hash[0]) % slots.len()].lock().await;
    if let Some(variant) = cached(&app, &target).await { return Ok(Some(variant)); }
    if original.is_file() { return Ok(None); }
    let bytes = match remote {
        Some(url) => {
            // The art protocol may already hold this source. Use it before asking the provider again.
            let cached = art_thumbs::remote_cached(&art_thumbs::remote_dir(), url.as_str());
            let original = match cached.as_deref().and_then(Path::to_str) {
                Some(path) => curtain_background::read_local(path).await.ok(),
                None => None,
            };
            match original {
                Some(bytes) => Ok(bytes),
                None => curtain_background::download(url).await,
            }
        }
        None => curtain_background::read_local(&source).await,
    }.map_err(|_| ())?;
    let variant = tokio::task::spawn_blocking(move || crop(&bytes)).await.map_err(|_| ())?;
    tokio::fs::create_dir_all(&dir).await.map_err(|_| ())?;
    match variant {
        Ok(Some(bytes)) => {
            let pending = dir.join(format!("{stem}.{}.tmp", std::process::id()));
            if tokio::fs::write(&pending, bytes).await.is_err() || tokio::fs::rename(&pending, &target).await.is_err() {
                let _ = tokio::fs::remove_file(pending).await;
                return Err(());
            }
            art_thumbs::maybe_prune(&dir);
            Ok(cached(&app, &target).await)
        }
        Ok(None) | Err(_) => {
            let _ = tokio::fs::write(&original, []).await;
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_a_wide_canvas_to_the_original_composition() {
        let mut canvas = RgbaImage::from_pixel(384, 124, image::Rgba([1, 2, 3, 8]));
        for y in 0..124 {
            for x in 82..302 { canvas.put_pixel(x, y, image::Rgba([40, 50, 60, 255])); }
        }
        let mut input = Vec::new();
        PngEncoder::new(&mut input).write_image(canvas.as_raw(), 384, 124, image::ExtendedColorType::Rgba8).unwrap();
        let cut = image::load_from_memory(&crop(&input).unwrap().unwrap()).unwrap().into_rgba8();
        assert_eq!(cut.dimensions(), (220, 124));
        assert_eq!(cut, image::imageops::crop_imm(&canvas, 82, 0, 220, 124).to_image());
    }

    #[test]
    fn leaves_opaque_empty_one_sided_and_wrong_ratio_art_alone() {
        let opaque = image::Rgba([40, 50, 60, 255]);
        assert!(content_bounds(&RgbaImage::from_pixel(384, 124, opaque)).is_none());
        assert!(content_bounds(&RgbaImage::new(384, 124)).is_none());
        let canvas = |start, width| {
            let mut canvas = RgbaImage::new(384, 124);
            for y in 0..124 {
                for x in start..start + width { canvas.put_pixel(x, y, opaque); }
            }
            canvas
        };
        assert!(content_bounds(&canvas(0, 220)).is_none());
        assert!(content_bounds(&canvas(72, 230)).is_none());
        assert_eq!(content_bounds(&canvas(72, 222)), Some((72, 0, 222, 124)));
    }
}
