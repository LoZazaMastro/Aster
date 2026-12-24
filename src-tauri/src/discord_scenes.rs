//! Only small, static JPEGs for the selected friend's game. Never put original files
//! in the library, the WebView's HTTP cache or the general remote artwork cache.
use crate::{art_thumbs, curtain_background};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const COUNT: usize = 12;
const BYTES: u64 = 2 * 1024 * 1024;
const MAX_FILE: u64 = 256 * 1024;
const MAX_AGE: Duration = Duration::from_secs(7 * 86400);
static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
static DOWNLOAD: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn key(dir: &Path, title: &str) -> PathBuf {
    let title = title
        .to_lowercase()
        .replace(['™', '®'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    dir.join(format!("{:x}.jpg", Sha256::digest(title.as_bytes())))
}

fn prune(dir: &Path, reserve: u64) -> std::io::Result<()> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(".jpg")) else {
            continue;
        };
        if stem.len() != 64
            || !stem.bytes().all(|c| c.is_ascii_hexdigit())
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        let info = entry.metadata()?;
        let modified = info.modified()?;
        if modified.elapsed().unwrap_or_default() > MAX_AGE || info.len() > MAX_FILE {
            fs::remove_file(entry.path())?;
        } else {
            files.push((modified, info.len(), entry.path()));
        }
    }
    files.sort_unstable_by_key(|row| row.0);
    let mut total = reserve + files.iter().map(|row| row.1).sum::<u64>();
    let mut count = files.len() + usize::from(reserve != 0);
    for (_, len, path) in files {
        if total <= BYTES && count <= COUNT {
            break;
        }
        fs::remove_file(path)?;
        total -= len;
        count -= 1;
    }
    Ok(())
}

fn read(dir: &Path, path: &Path) -> Option<Vec<u8>> {
    let _guard = WRITE.lock().ok()?;
    prune(dir, 0).ok()?;
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > MAX_FILE {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if !bytes.starts_with(&[0xff, 0xd8])
        || !bytes.ends_with(&[0xff, 0xd9])
        || !curtain_background::dimensions(&bytes)
            .is_some_and(|(w, h, _)| w <= 800 && w > h && h > 0)
    {
        let _ = fs::remove_file(path);
        return None;
    }
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
    Some(bytes)
}

fn save(dir: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let _guard = WRITE
        .lock()
        .map_err(|_| std::io::Error::other("cache busy"))?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_FILE || path.exists() {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    prune(dir, bytes.len() as u64)?;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    if let Err(e) = file.write_all(bytes) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(e);
    }
    Ok(())
}

fn jpeg(bytes: Vec<u8>) -> Option<Vec<u8>> {
    let (w, h, _) = curtain_background::dimensions(&bytes)?;
    if w <= h
        || h < 80
        || u64::from(w) * u64::from(h) > 16_000_000
        || art_thumbs::is_animated(&bytes)
    {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let frame = if w > 800 {
        image.thumbnail(800, 800)
    } else {
        image
    };
    let mut buf = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 84)
        .encode_image(&frame.to_rgb8())
        .ok()?;
    (buf.len() as u64 <= MAX_FILE).then_some(buf)
}

async fn get(dir: PathBuf, title: &str, state: &crate::AppState) -> Option<Vec<u8>> {
    let path = key(&dir, title);
    let (base, file) = (dir.clone(), path.clone());
    if let Some(hit) = tokio::task::spawn_blocking(move || read(&base, &file))
        .await
        .ok()?
    {
        return Some(hit);
    }
    // Never queue a local hit behind another friend's network request.
    use super::SceneProvider::*;
    let _slot = DOWNLOAD.acquire().await.ok()?;
    for (provider, name) in [(Grid, "SteamGridDB"), (Steam, "Steam"), (Xbox, "Xbox")] {
        let urls = super::activity_sources(state, title, provider).await;
        // A listing may succeed while its CDN fails or serves unusable art.
        // Leave time in the overall budget for the next provider.
        let listed = urls.len();
        if let Ok(Some(image)) = tokio::time::timeout(Duration::from_secs(8), fetch_scene(urls)).await {
            // The log says which source answered, never the friend or the game.
            crate::log::info(&format!("friend scene: {name} image kept, {} KB", image.len() / 1024));
            return tokio::task::spawn_blocking(move || {
                if let Err(reason) = save(&dir, &path, &image) {
                    crate::log::warn(&format!("friend scene: not saved ({reason})"));
                }
                image
            }).await.ok();
        }
        crate::log::info(&format!("friend scene: {name} gave {listed} addresses, none usable"));
    }
    None
}

async fn fetch_scene(urls: Vec<String>) -> Option<Vec<u8>> {
    for src in urls {
        let Ok(url) = reqwest::Url::parse(&src) else {
            continue;
        };
        let Ok(Ok(bytes)) =
            tokio::time::timeout(Duration::from_secs(5), curtain_background::download(url)).await
        else {
            continue;
        };
        let result = tokio::task::spawn_blocking(move || jpeg(bytes)).await.ok()?;
        if result.is_some() {
            return result;
        }
    }
    None
}

pub(super) async fn lookup(title: &str, state: &crate::AppState) -> Vec<String> {
    let dir = crate::paths::get().cache().join("discord-scenes");
    // Nothing waits on this: the card shows the friend at once and the picture when it arrives.
    let request = tokio::time::timeout(Duration::from_secs(30), get(dir, title, state)).await;
    request
        .ok()
        .flatten()
        .map(|data| format!("data:image/jpeg;base64,{}", STANDARD.encode(data)))
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scenes_are_bounded_by_size_age_and_count() {
        let dir = std::env::temp_dir().join(format!("aster-qa-scenes-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        assert_eq!(key(&dir, "SMITE  2™"), key(&dir, "smite 2"));
        let paths: Vec<_> = (0..30).map(|i| key(&dir, &format!("test{i}"))).collect();
        for path in &paths[..16] {
            save(&dir, path, &[1; 100]).unwrap();
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), COUNT);
        for path in &paths[16..] {
            save(&dir, path, &vec![1; MAX_FILE as usize]).unwrap();
        }
        let files = fs::read_dir(&dir).unwrap().flatten().collect::<Vec<_>>();
        assert_eq!(files.len() as u64, BYTES / MAX_FILE);
        let stale = files[0].path();
        fs::OpenOptions::new()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(SystemTime::now() - MAX_AGE - Duration::from_secs(1))
            .unwrap();
        prune(&dir, 0).unwrap();
        assert!(!stale.exists());
        for path in paths {
            if path.exists() {
                fs::remove_file(path).unwrap();
            }
        }
        fs::remove_dir(dir).unwrap();
    }
    #[tokio::test]
    #[ignore = "Opt-in live artwork QA, needs ASTER_SCENE_QA pointing to a fresh folder"]
    async fn live_activities() {
        let dir = PathBuf::from(std::env::var_os("ASTER_SCENE_QA").unwrap());
        assert!(dir.is_absolute() && !dir.exists());
        fs::create_dir(&dir).unwrap();
        let state = crate::AppState::load(dir.clone());
        let cache = dir.join("cache");
        for (i, title) in ["Cuphead", "SMITE 2"].iter().enumerate() {
            for turn in 1..=3 {
                let started = std::time::Instant::now();
                let bytes = get(cache.clone(), title, &state)
                    .await
                    .expect("Missing real artwork");
                let (w, h, _) = curtain_background::dimensions(&bytes).unwrap();
                println!(
                    "{title} pass={turn} ms={} bytes={} {w}x{h}",
                    started.elapsed().as_millis(),
                    bytes.len()
                );
                assert_eq!(fs::read(key(&cache, title)).unwrap(), bytes);
                let out = dir.join(format!("test-{}.jpg", i + 1));
                if turn == 1 {
                    fs::write(out, &bytes).unwrap();
                } else {
                    assert_eq!(fs::read(out).unwrap(), bytes);
                }
            }
        }
    }
}
