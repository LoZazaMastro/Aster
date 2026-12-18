use std::{path::Path, sync::atomic::{AtomicU64, Ordering}, time::{Duration, SystemTime, UNIX_EPOCH}};
use reqwest::Url;
use tauri::State;
use tokio::io::AsyncReadExt;

use crate::{artwork_providers::image_size, AppState};

const MAX_BYTES: usize = 24 * 1024 * 1024;
const INVALID_IMAGE: &str = "Choose a PNG, JPEG or WebP image";
const DOWNLOAD_FAILED: &str = "Could not download the background";
const PROVIDERS: &[&str] = &[
    "steamgriddb.com", "steamstatic.com", "steamcontent.com", "cloudflare.steamstatic.com",
    "store-images.s-microsoft.com", "store-images.microsoft.com", "xboxlive.com",
    "playstation.com", "playstation.net", "sonyentertainmentnetwork.com",
    "assets.iisu.network", "images.igdb.com", "alphacoders.com", "assets.nintendo.com",
];
static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn dimensions(data: &[u8]) -> Option<(u32, u32, &'static str)> {
    if data.starts_with(b"GIF89a") || data.starts_with(b"GIF87a") {
        let width = u16::from_le_bytes(data.get(6..8)?.try_into().ok()?);
        let height = u16::from_le_bytes(data.get(8..10)?.try_into().ok()?);
        return Some((width.into(), height.into(), "image/gif"));
    }
    image_size(data)
}

pub(crate) fn provider_url(url: &Url) -> bool {
    url.scheme() == "https" && url.port().is_none() && url.username().is_empty() &&
        url.password().is_none() && url.host_str().is_some_and(|host| host == "images.launchbox-app.com" ||
            PROVIDERS.iter().any(|provider| host == *provider || host.strip_suffix(provider).is_some_and(|prefix| prefix.ends_with('.'))))
}

pub(crate) async fn download(url: Url) -> Result<Vec<u8>, String> {
    if !provider_url(&url) { return Err(DOWNLOAD_FAILED.into()); }
    let client = reqwest::Client::builder().https_only(true).timeout(Duration::from_secs(32))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 4 && provider_url(attempt.url()) { attempt.follow() }
            else { attempt.stop() }
        })).build().map_err(|_| DOWNLOAD_FAILED)?;
    let mut response = client.get(url).send().await.map_err(|_| DOWNLOAD_FAILED)?
        .error_for_status().map_err(|_| DOWNLOAD_FAILED)?;
    if response.content_length().is_some_and(|size| size > MAX_BYTES as u64) { return Err(INVALID_IMAGE.into()); }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| DOWNLOAD_FAILED)? {
        if bytes.len() + chunk.len() > MAX_BYTES { return Err(INVALID_IMAGE.into()); }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) async fn read_local(source: &str) -> Result<Vec<u8>, String> {
    let source = Path::new(source);
    if !source.is_absolute() { return Err(INVALID_IMAGE.into()); }
    let info = tokio::fs::metadata(source).await.map_err(|_| INVALID_IMAGE)?;
    if !info.is_file() || info.len() > MAX_BYTES as u64 { return Err(INVALID_IMAGE.into()); }
    let file = tokio::fs::File::open(source).await.map_err(|_| INVALID_IMAGE)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).await.map_err(|_| INVALID_IMAGE)?;
    if bytes.len() > MAX_BYTES { return Err(INVALID_IMAGE.into()); }
    Ok(bytes)
}

#[tauri::command]
pub(crate) async fn save_curtain_background(state: State<'_, AppState>, game_id: String, source: String) -> Result<String, String> {
    save_background(&state, &game_id, &source).await
}

async fn save_background(state: &AppState, game_id: &str, source: &str) -> Result<String, String> {
    if game_id.is_empty() || game_id.len() > 512 { return Err("Game not found".into()); }
    let bytes = if source.starts_with("https://") {
        download(Url::parse(source).map_err(|_| DOWNLOAD_FAILED)?).await?
    } else { read_local(source).await? };
    let (width, height, mime) = dimensions(&bytes).ok_or(INVALID_IMAGE)?;
    if width > 8192 || height > 8192 || width == 0 || height == 0 { return Err(INVALID_IMAGE.into()); }
    let extension = match mime {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => return Err(INVALID_IMAGE.into()),
    };
    let dir = state.art_dir().join("launch-backgrounds");
    for directory in [state.art_dir(), dir.clone()] {
        if let Err(error) = tokio::fs::create_dir(&directory).await {
            if error.kind() != std::io::ErrorKind::AlreadyExists { return Err(DOWNLOAD_FAILED.into()); }
        }
        let metadata = tokio::fs::symlink_metadata(directory).await.map_err(|_| DOWNLOAD_FAILED)?;
        if !metadata.is_dir() || crate::replaced_media::reparse_point(&metadata) { return Err(DOWNLOAD_FAILED.into()); }
    }
    let game: String = game_id.chars().take(100).map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' }).collect();
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let serial = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!("{game}-{stamp}-{serial}.{extension}"));
    let temporary = path.with_extension("partial");
    tokio::fs::write(&temporary, bytes).await.map_err(|_| DOWNLOAD_FAILED)?;
    if tokio::fs::rename(&temporary, &path).await.is_err() {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(DOWNLOAD_FAILED.into());
    }
    Ok(path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;


    #[cfg(windows)]
    async fn exercise_redirected_profile(remote_sources: &[String]) {
        use std::{fs, os::windows::process::CommandExt, process::Command};
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let work = std::env::temp_dir().join(format!("aster-curtain-junction-{}-{stamp}", std::process::id()));
        let target = work.join("storage");
        let profile = work.join("profile");
        fs::create_dir_all(&target).unwrap();
        let junction = |name: &str, target: &str| {
            let status = Command::new("cmd.exe").current_dir(&work)
                .args(["/d", "/c", "mklink", "/J", name, target])
                .creation_flags(0x08000000).output().unwrap();
            assert!(status.status.success(), "{}", String::from_utf8_lossy(&status.stderr));
        };
        junction("profile", "storage");
        let state = AppState::load(profile.clone());
        let local = work.join("local.png");
        fs::write(&local, include_bytes!("../icons/32x32.png")).unwrap();
        let mut inputs = vec![local.to_string_lossy().into_owned()];
        inputs.extend_from_slice(remote_sources);
        for source in inputs {
            let saved = save_background(&state, "steam:474960", &source).await.unwrap();
            let bytes = fs::read(&saved).unwrap();
            let (width, height, mime) = dimensions(&bytes).unwrap();
            if source.starts_with("https://") {
                assert!(width >= 640 && height >= 300);
                println!("{}: {width}x{height} {mime}, {} bytes", Url::parse(&source).unwrap().host_str().unwrap(), bytes.len());
            } else {
                assert_eq!(bytes, include_bytes!("../icons/32x32.png").as_slice());
            }
            let settings = crate::store::Settings { aster: Some(serde_json::json!({
                "gameMedia": {"steam:474960": {"curtain": {"background": saved}}}
            })), ..Default::default() };
            crate::replaced_media::save_settings(&state, settings).unwrap();
            let reopened = AppState::load(profile.clone());
            assert_eq!(reopened.user.lock().unwrap().settings.aster.as_ref().unwrap()
                .pointer("/gameMedia/steam:474960/curtain/background").unwrap(), &saved);
            assert_eq!(fs::read(&saved).unwrap(), bytes);
        }
        let video_dir = target.join("art/launch-backgrounds");
        fs::rename(&video_dir, target.join("before")).unwrap();
        fs::create_dir(work.join("outside")).unwrap();
        junction(r"storage\art\launch-backgrounds", "outside");
        assert!(save_background(&state, "steam:474960", &local.to_string_lossy()).await.is_err());
        assert!(fs::read_dir(work.join("outside")).unwrap().next().is_none());
        fs::remove_dir(&video_dir).unwrap();
        fs::remove_dir(&profile).unwrap();
        fs::remove_dir_all(work).unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn saves_and_reopens_background_in_redirected_profile() {
        exercise_redirected_profile(&[]).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "requires live artwork provider URLs"]
    async fn saves_live_backgrounds_in_redirected_profile() {
        let urls = ["ASTER_TEST_XBOX_BACKGROUND", "ASTER_TEST_STEAM_BACKGROUND"]
            .map(|variable| std::env::var(variable).expect("provide a live artwork fixture"));
        exercise_redirected_profile(&urls).await;
    }

    #[test]
    fn only_fetches_original_artwork_providers() {
        let accepts = |url| provider_url(&Url::parse(url).unwrap());
        assert!(accepts("https://cdn.steamgriddb.com/hero/example.png"));
        assert!(accepts("https://assets.iisu.network/example.png"));
        assert!(accepts("https://images.launchbox-app.com/example.jpg"));
        assert!(!accepts("https://images.launchbox-app.com.example.org/example.jpg"));
        assert!(!accepts("https://assets.iisu.network.example.org/example.png"));
        assert!(!accepts("https://localhost/example.png"));
        assert!(!accepts("https://user@images.igdb.com/example.jpg"));
        assert!(!accepts("https://images.igdb.com:8123/example.jpg"));
    }
}
