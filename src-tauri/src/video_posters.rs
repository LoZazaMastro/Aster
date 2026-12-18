use tauri::{AppHandle, State};
use crate::store::AppState;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PageKey(String, String, Option<String>);

impl PageKey {
    pub(crate) fn new(state: &AppState, id: &str, language: &str) -> Self {
        Self(id.to_owned(), language.to_owned(), crate::game_association(state, id).as_ref().map(crate::local_metadata::association_key))
    }
}

pub(crate) fn remember_page(key: &PageKey, page: &serde_json::Value) {
    #[cfg(windows)]
    windows::remember(key, page);
    #[cfg(not(windows))]
    let _ = (key, page);
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Poster {
    path: String,
    can_improve: bool,
}

#[tauri::command]
pub(crate) async fn game_video_poster(app: AppHandle, state: State<'_, AppState>, id: String, video: String, language: String,
    cache_only: Option<bool>, improve: Option<bool>) -> Result<Option<Poster>, String> {
    #[cfg(windows)]
    { Ok(windows::poster(&app, &state, &id, &video, &language, cache_only.unwrap_or(false), improve.unwrap_or(false)).await) }
    #[cfg(not(windows))]
    { let _ = (app, state, id, video, language, cache_only, improve); Ok(None) }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use reqwest::{Client, Url, StatusCode, header};
    use sha2::{Digest, Sha256};
    use std::{collections::VecDeque, path::{Path, PathBuf}, process::Stdio, sync::{LazyLock, Mutex}, time::{Duration, Instant}};
    use tauri::Manager;
    use tokio::{fs, io::{AsyncSeekExt, AsyncWriteExt}, process::Command, sync::Semaphore};

    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    const MAX_VIDEO: u64 = 64 * MIB;
    const JPEG_BUDGET: u64 = 24 * MIB;
    const SCENE_PREFIX: u64 = 2 * MIB;
    const INITIAL_RETRY: Duration = Duration::from_secs(90);
    const SCENE_RETRY: Duration = Duration::from_secs(30 * 60);
    const ATTEMPT_LIMIT: usize = 256;
    static JOB: Semaphore = Semaphore::const_new(1);
    type Attempts = VecDeque<(String, bool, Instant)>;
    static ATTEMPTS: Mutex<Attempts> = Mutex::new(VecDeque::new());
    type PageVideos = Vec<(String, Url)>;
    static PAGES: Mutex<VecDeque<(PageKey, PageVideos)>> = Mutex::new(VecDeque::new());
    static HTTP: LazyLock<Option<Client>> = LazyLock::new(|| Client::builder()
        .user_agent(crate::ign_metadata::AGENT).redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5)).build().ok());

    fn clip(value: &serde_json::Value) -> Option<(String, Url)> {
        let playback = value["url"].as_str()?;
        let playback_url = crate::ign_metadata::video_asset(playback)?;
        let source = value["posterVideo"].as_str().and_then(crate::ign_metadata::video_asset).unwrap_or(playback_url);
        Some((playback.to_owned(), source))
    }

    pub(super) fn remember(key: &PageKey, page: &serde_json::Value) {
        let clips: PageVideos = page["videos"].as_array().into_iter().flatten().filter_map(clip).take(8).collect();
        if clips.is_empty() { return; }
        if let Ok(mut pages) = PAGES.lock() {
            pages.retain(|(existing, _)| existing != key);
            pages.push_front((key.clone(), clips));
            pages.truncate(48);
        }
    }

    fn source(state: &AppState, id: &str, video: &str, language: &str) -> Option<Url> {
        let key = PageKey::new(state, id, language);
        if let Ok(pages) = PAGES.lock() {
            if let Some((_, clips)) = pages.iter().find(|(existing, _)| existing == &key) {
                if let Some((_, url)) = clips.iter().find(|(playback, _)| playback == video) {
                    return Some(url.clone());
                }
            }
        }
        // A persisted local page can be shown while the complete current page is still loading.
        let association = crate::game_association(state, id);
        let cache = state.cache.lock().ok()?;
        let entry = cache.local_meta.get(id)?;
        if !entry.matches_association(association.as_ref()) || entry.fingerprint.split('|').nth(1) != Some(language) { return None; }
        let source = entry.page.pointer("/metadataSources/videos").and_then(serde_json::Value::as_str);
        let is_ign = source == Some("ign") || (source == Some("association") && association
            .is_some_and(|entry| matches!(entry.source, crate::store::AssociationSource::Ign)));
        is_ign.then_some(())?;
        clip(entry.page["videos"].as_array()?.iter().find(|value| value["url"].as_str() == Some(video))?).map(|(_, url)| url)
    }

    fn poster_key(version: &str, url: &Url) -> String {
        format!("{:x}", Sha256::digest(format!("{version}\n{url}")))
    }

    async fn cached_poster(app: &AppHandle, dir: &Path, url: &Url, playback: &Url) -> Option<Poster> {
        for (version, can_improve) in [("frame-4", false), ("frame-3", true), ("frame-2", true)] {
            for source in std::iter::once(url).chain((playback != url).then_some(playback)) {
                let jpg = dir.join(format!("{}.jpg", poster_key(version, source)));
                if ready(&jpg).await {
                    if let Some(path) = expose(app, &jpg) { return Some(Poster { path, can_improve }); }
                }
            }
        }
        None
    }

    fn should_generate(poster: Option<&Poster>, improve: bool) -> bool {
        if improve { poster.is_some_and(|poster| poster.can_improve) } else { poster.is_none() }
    }

    fn begin_attempt(attempts: &mut Attempts, url: &Url, improve: bool, now: Instant) -> bool {
        // Only the retry identity drops the signature. Authorization and JPEG keys use the full URL.
        let mut identity = url.clone();
        identity.set_query(None);
        let identity: String = identity.into();
        attempts.retain(|(_, scene, last)| {
            now.saturating_duration_since(*last) < if *scene { SCENE_RETRY } else { INITIAL_RETRY }
        });
        if attempts.iter().any(|(existing, mode, _)| existing == &identity && *mode == improve) { return false; }
        if attempts.len() >= ATTEMPT_LIMIT { attempts.pop_front(); }
        attempts.push_back((identity, improve, now));
        true
    }

    pub(super) async fn poster(app: &AppHandle, state: &AppState, id: &str, video: &str, language: &str, cache_only: bool, improve: bool) -> Option<Poster> {
        if video.len() > 4096 { return None; }
        let url = source(state, id, video, language)?;
        let playback = crate::ign_metadata::video_asset(video)?;
        let dir = crate::paths::get().cache().join("trailer-posters");
        let cached = cached_poster(app, &dir, &url, &playback).await;
        if cache_only || !should_generate(cached.as_ref(), improve) { return cached; }
        let _slot = JOB.acquire().await.ok()?;
        if source(state, id, video, language).as_ref() != Some(&url) { return None; }
        let cached = cached_poster(app, &dir, &url, &playback).await;
        if !should_generate(cached.as_ref(), improve) { return cached; }
        if !ATTEMPTS.lock().is_ok_and(|mut attempts| begin_attempt(&mut attempts, &url, improve, Instant::now())) {
            return cached;
        }
        let Some(ffmpeg) = crate::cinema_transcode::ffmpeg(app) else { return cached; };
        let staging = dir.join("staging");
        if fs::create_dir_all(&staging).await.is_err() { return cached; }
        let key = poster_key(if improve { "frame-4" } else { "frame-2" }, &url);
        let jpg = dir.join(format!("{key}.jpg"));
        let input = staging.join(format!("{key}-{}.mp4", std::process::id()));
        let output = staging.join(format!("{key}-{}.jpg", std::process::id()));
        let started = Instant::now();
        let generated = tokio::time::timeout(Duration::from_secs(10), generate(ffmpeg, &url, &input, &output, improve))
            .await.ok().flatten().is_some();
        let _ = fs::remove_file(&input).await;
        let distinct = if let Some(previous) = cached.as_ref().filter(|_| generated) {
            let (old, new) = tokio::join!(fs::read(&previous.path), fs::read(&output));
            !matches!((old, new), (Ok(old), Ok(new)) if old == new)
        } else { true };
        let stored = generated && distinct && fs::rename(&output, &jpg).await.is_ok();
        let result = if stored { "ready" } else if cached.is_some() { "kept" } else { "missing" };
        crate::log::info(&format!("trailer poster: mode={} result={result} elapsed_ms={}",
            if improve { "scene" } else { "initial" }, started.elapsed().as_millis()));
        if stored {
            let _ = tauri::async_runtime::spawn_blocking(move || crate::art_thumbs::prune(&dir, JPEG_BUDGET));
            if let Some(path) = expose(app, &jpg) { return Some(Poster { path, can_improve: !improve }); }
        }
        let _ = fs::remove_file(&output).await;
        cached
    }

    fn expose(app: &AppHandle, jpg: &Path) -> Option<String> {
        app.asset_protocol_scope().allow_file(jpg).ok()?;
        Some(jpg.to_string_lossy().into_owned())
    }

    async fn ready(jpg: &Path) -> bool {
        let Ok(meta) = fs::metadata(jpg).await else { return false };
        if !meta.is_file() || !(10..=256 * KIB).contains(&meta.len()) { return false; }
        fs::read(jpg).await.is_ok_and(|bytes| bytes.starts_with(&[0xff, 0xd8]) && bytes.ends_with(&[0xff, 0xd9]))
    }

    fn content_range(value: &str) -> Option<(u64, u64, u64)> {
        let (range, total) = value.strip_prefix("bytes ")?.split_once('/')?;
        let (first, last) = range.split_once('-')?;
        let (first, last, total) = (first.parse().ok()?, last.parse().ok()?, total.parse().ok()?);
        (first <= last && last < total && total <= MAX_VIDEO).then_some((first, last, total))
    }

    struct Range { bytes: Vec<u8>, total: u64, etag: Option<header::HeaderValue> }

    async fn range(url: &Url, first: u64, last: u64, match_etag: Option<&header::HeaderValue>) -> Option<Range> {
        let client = HTTP.as_ref()?;
        let mut request = client.get(url.clone()).header(header::RANGE, format!("bytes={first}-{last}"))
            .header(header::ACCEPT_ENCODING, "identity");
        if let Some(etag) = match_etag { request = request.header(header::IF_MATCH, etag.clone()); }
        let mut response = request.send().await.ok()?;
        if response.status() != StatusCode::PARTIAL_CONTENT || response.headers().get(header::CONTENT_ENCODING)
            .is_some_and(|encoding| encoding.as_bytes() != b"identity") { return None; }
        let (start, end, total) = content_range(response.headers().get(header::CONTENT_RANGE)?.to_str().ok()?)?;
        if start != first || end != last.min(total - 1) { return None; }
        let size = (end - start + 1) as usize;
        let etag = response.headers().get(header::ETAG).filter(|tag| tag.as_bytes().starts_with(b"\"")).cloned();
        if match_etag.is_some_and(|expected| etag.as_ref().is_some_and(|actual| actual != expected)) { return None; }
        let mut bytes = Vec::with_capacity(size);
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > size - bytes.len() { return None; }
            bytes.extend_from_slice(&chunk);
        }
        (bytes.len() == size).then_some(Range { bytes, total, etag })
    }

    fn has_movie_header(mut bytes: &[u8]) -> bool {
        while bytes.len() >= 8 {
            let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
            let (size, header) = if size == 1 && bytes.len() >= 16 {
                let large = u64::from_be_bytes(bytes[8..16].try_into().unwrap());
                (usize::try_from(large).unwrap_or(usize::MAX), 16)
            } else { (size, 8) };
            if size < header || size > bytes.len() { return false; }
            if &bytes[4..8] == b"moov" { return true; }
            bytes = &bytes[size..];
        }
        false
    }

    async fn generate(ffmpeg: PathBuf, url: &Url, input: &Path, output: &Path, improve: bool) -> Option<()> {
        let prefix_end = if improve { SCENE_PREFIX } else { 256 * KIB };
        let prefix = range(url, 0, prefix_end - 1, None).await?;
        let mut file = fs::File::create(input).await.ok()?;
        file.write_all(&prefix.bytes).await.ok()?;
        let mut tail_start = prefix.total;
        let end = prefix.bytes.len() as u64;
        if end < prefix.total && !has_movie_header(&prefix.bytes) {
            tail_start = (prefix.total.saturating_sub(128 * KIB)).max(end);
            let tail = range(url, tail_start, prefix.total - 1, prefix.etag.as_ref()).await?;
            if tail.total != prefix.total { return None; }
            file.seek(std::io::SeekFrom::Start(tail_start)).await.ok()?;
            file.write_all(&tail.bytes).await.ok()?;
        }
        file.flush().await.ok()?;
        if extract(&ffmpeg, input, output, improve).await { return Some(()); }
        if improve { return None; }
        let expanded_end = (3 * MIB).min(tail_start);
        if expanded_end > end {
            let part = range(url, end, expanded_end - 1, prefix.etag.as_ref()).await?;
            if part.total != prefix.total { return None; }
            file.seek(std::io::SeekFrom::Start(end)).await.ok()?;
            file.write_all(&part.bytes).await.ok()?;
        }
        if tail_start < prefix.total {
            let expanded_tail = (prefix.total.saturating_sub(MIB)).max(expanded_end);
            if expanded_tail < tail_start {
                let part = range(url, expanded_tail, tail_start - 1, prefix.etag.as_ref()).await?;
                if part.total != prefix.total { return None; }
                file.seek(std::io::SeekFrom::Start(expanded_tail)).await.ok()?;
                file.write_all(&part.bytes).await.ok()?;
            }
        }
        file.flush().await.ok()?;
        drop(file);
        extract(&ffmpeg, input, output, false).await.then_some(())
    }

    const FRAME_FILTER: &str = concat!("blackframe=amount=0:threshold=24,metadata=mode=select:key=lavfi.blackframe.pblack:value=98:function=less,",
        "signalstats,metadata=mode=select:key=lavfi.signalstats.YAVG:value=38:function=greater,",
        "scale=384:216:force_original_aspect_ratio=decrease:out_range=full,pad=384:216:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuvj420p");
    const SCENE_FILTER: &str = "setpts=PTS-STARTPTS,select=gte(t\\,14),";

    async fn extract(ffmpeg: &Path, input: &Path, output: &Path, improve: bool) -> bool {
        if fs::remove_file(output).await.is_err_and(|error| error.kind() != std::io::ErrorKind::NotFound) {
            return false;
        }
        let filter = if improve { format!("{SCENE_FILTER}{FRAME_FILTER}") } else { FRAME_FILTER.to_owned() };
        let Ok(mut child) = Command::new(ffmpeg).creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
            .kill_on_drop(true).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-xerror", "-filter_threads", "1",
                "-protocol_whitelist", "file", "-f", "mov", "-enable_drefs", "0", "-probesize", "1048576",
                "-analyzeduration", "2000000", "-threads", "1", "-i"])
            .arg(input).args(["-map", "0:V:0", "-an", "-sn", "-dn", "-frames:v", "1", "-threads", "1",
                "-vf"]).arg(filter).args(["-q:v", "4", "-update", "1"]).arg(output).spawn() else { return false };
        match tokio::time::timeout(Duration::from_secs(3), child.wait()).await {
            Ok(Ok(status)) if status.success() => ready(output).await,
            Err(_) => { let _ = child.kill().await; false }
            _ => false,
        }
    }
}
