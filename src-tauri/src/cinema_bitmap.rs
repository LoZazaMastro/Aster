use std::io::Cursor;
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{DynamicImage, ImageFormat};
use super::*;

#[derive(serde::Serialize)]
pub struct Frame {
    at: f64,
    image: Option<Picture>,
}

#[derive(serde::Serialize)]
pub struct Picture {
    png: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

fn crop(bytes: &[u8]) -> Result<Option<Picture>, &'static str> {
    let rgba = image::load_from_memory_with_format(bytes, ImageFormat::Png).map_err(|_| READ_FAILED)?.into_rgba8();
    let (w, h) = rgba.dimensions();
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for (x, y, pixel) in rgba.enumerate_pixels() {
        if pixel[3] > 0 {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    if right <= left { return Ok(None); }
    let cropped = image::imageops::crop_imm(&rgba, left, top, right-left, bottom-top).to_image();
    let mut data = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(cropped).write_to(&mut data, ImageFormat::Png).map_err(|_| READ_FAILED)?;
    Ok(Some(Picture {
        png: STANDARD.encode(data.into_inner()), x: f64::from(left)/f64::from(w), y: f64::from(top)/f64::from(h),
        width: f64::from(right-left)/f64::from(w), height: f64::from(bottom-top)/f64::from(h),
    }))
}

// FFmpeg's tee muxer writes PNG packets and their matching timestamp/size records.
// Transparent packets clear the current picture, including during long silent scenes.
fn decode(bytes: &[u8], metadata: &[u8], start: f64) -> Result<Vec<Frame>, &'static str> {
    let mut cursor: usize = 0;
    let mut previous: Option<&[u8]> = None;
    let mut transparent: Option<&[u8]> = None;
    let mut frames = Vec::new();
    let mut encoded_size = 0;
    for row in String::from_utf8_lossy(metadata).lines().filter(|line| line.starts_with("0,")) {
        let mut fields = row.split(',').map(str::trim);
        let pts = fields.nth(2).and_then(|v| v.parse::<i64>().ok()).ok_or(READ_FAILED)?;
        let len = fields.nth(1).and_then(|v| v.parse::<usize>().ok()).ok_or(READ_FAILED)?;
        let end = cursor.checked_add(len).ok_or(READ_FAILED)?;
        let packet = bytes.get(cursor..end).ok_or(READ_FAILED)?;
        cursor = end;
        if Some(packet) == previous { continue; }
        let image = if Some(packet) == transparent { None } else { crop(packet)? };
        if image.is_none() { transparent = Some(packet); }
        if let Some(ref image) = image { encoded_size += image.png.len(); }
        if encoded_size > 16 * 1024 * 1024 { return Err(READ_FAILED); }
        frames.push(Frame { at: start + pts as f64 / 1000., image });
        previous = Some(packet);
    }
    if cursor != bytes.len() { return Err(READ_FAILED); }
    Ok(frames)
}

pub async fn render(mut command: Command, ordinal: u16, start: f64, duration: f64) -> Result<Vec<Frame>, &'static str> {
    const MAX: u64 = 24 * 1024 * 1024;
    let graph = format!("[0:s:{ordinal}]scale=w='min(3840,iw)':h='min(2160,ih)':force_original_aspect_ratio=decrease,format=rgba[sub]");
    command.args(["-filter_complex", &graph, "-map", "[sub]", "-enc_time_base", "1:1000", "-fps_mode", "passthrough",
        "-c:v", "png", "-pred", "none", "-compression_level", "6", "-t", &duration.to_string(), "-f", "tee", "[f=image2pipe]pipe:1|[f=framecrc]pipe:2"]).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|_| START_FAILED)?;
    let mut pngs = child.stdout.take().ok_or(START_FAILED)?.take(MAX + 1);
    let mut metadata = child.stderr.take().ok_or(START_FAILED)?.take(256 * 1024 + 1);
    let mut pictures = Vec::new();
    let mut records = Vec::new();
    let read = async {
        let (_, _) = tokio::try_join!(pngs.read_to_end(&mut pictures), metadata.read_to_end(&mut records)).map_err(|_| READ_FAILED)?;
        if pictures.len() as u64 > MAX || records.len() > 256 * 1024 { return Err(READ_FAILED); }
        if !child.wait().await.map_err(|_| READ_FAILED)?.success() { return Err(READ_FAILED); }
        Ok(())
    };
    tokio::time::timeout(Duration::from_secs(35), read).await.map_err(|_| START_TIMEOUT)??;
    tokio::task::spawn_blocking(move || decode(&pictures, &records, start)).await.map_err(|_| READ_FAILED)?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires ASTER_TEST_FFMPEG, ASTER_TEST_BITMAP_MOVIE and ASTER_TEST_BITMAP_ORDINAL"]
    async fn selected_movie_track_renders_at_seek() {
        let ffmpeg = PathBuf::from(std::env::var_os("ASTER_TEST_FFMPEG").unwrap());
        let mut command = ffmpeg_command(ffmpeg, 600.);
        command.args(["-t", "75", "-protocol_whitelist", "file", "-i"])
            .arg(std::env::var_os("ASTER_TEST_BITMAP_MOVIE").unwrap());
        let ordinal = std::env::var("ASTER_TEST_BITMAP_ORDINAL").unwrap().parse().unwrap();
        let frames = render(command, ordinal, 600., 75.).await.unwrap();
        assert!(frames.windows(2).all(|pair| pair[0].at <= pair[1].at));
        let images: Vec<_> = frames.iter().filter_map(|f| f.image.as_ref()).collect();
        assert!(!images.is_empty() && images.len() < frames.len());
        assert!(images.iter().all(|p| p.width > 0. && p.width <= 1. && p.height > 0. && p.height <= 1.));
        eprintln!("{} positioned bitmaps, {} changes, {} PNG base64 bytes", images.len(), frames.len(),
            images.iter().map(|p| p.png.len()).sum::<usize>());
    }

    #[tokio::test]
    #[ignore = "requires ASTER_TEST_FFMPEG and synthetic PGS/DVD MKVs in ASTER_TEST_BITMAP_DIR"]
    async fn both_decoders_produce_positioned_transparent_pictures() {
        let dir = PathBuf::from(std::env::var_os("ASTER_TEST_BITMAP_DIR").unwrap());
        for name in ["pgs.mkv", "dvd.mkv"] {
            let mut cmd = ffmpeg_command(PathBuf::from(std::env::var_os("ASTER_TEST_FFMPEG").unwrap()), 0.);
            cmd.args(["-protocol_whitelist","file","-i"]).arg(dir.join(name));
            let frames = render(cmd, 0, 0., 18.).await.unwrap();
            let picture = frames.iter().find_map(|f| f.image.as_ref()).unwrap();
            assert!((picture.x - 300./640.).abs() < 0.01 && (picture.y - 300./360.).abs() < 0.01, "{name}");
            assert!(!picture.png.is_empty());
            assert!(frames.iter().any(|f| f.image.is_none() && (f.at - 4.).abs() < 0.02), "{name}");
            assert!(frames.iter().any(|f| f.image.is_some() && (f.at - 9.).abs() < 0.02), "{name}");
        }
    }
}
