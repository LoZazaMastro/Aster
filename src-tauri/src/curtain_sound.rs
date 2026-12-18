//! The Launch Curtain's local, per-game soundbite files.
use crate::soundbite_mix::SoundbiteMix;
use crate::store::AppState;
use reqwest::Url;
use serde::Serialize;
use sha1::{Digest, Sha1};
use std::{io::Read, path::Path, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter, State};

#[path = "youtube_cancel.rs"]
mod cancellation;

static TEMP_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

const AUDIO_HOST: &str = "assets.iisu.network";
const MAX_BYTES: usize = 24 * 1024 * 1024;
const IMPORT_ERROR: &str = "Could not import the soundbite";
const DOWNLOAD_ERROR: &str = "Could not download the iiDB soundbite";
const MEDIA_ERROR: &str = "Unsupported audio file";

pub(crate) const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "ogg", "m4a", "aac", "flac", "opus", "webm"];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedSoundbite {
    path: String,
    title: String,
}

pub(crate) fn iidb_audio_url(raw: &str) -> Option<Url> {
    if raw.len() > 4096 { return None; }
    let url = Url::parse(raw).ok()?;
    (url.scheme() == "https"
        && url.host_str() == Some(AUDIO_HOST)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none())
        .then_some(url)
}

pub(crate) fn audio_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 12 { return None; }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") { return Some("wav"); }
    if bytes.starts_with(b"OggS") { return Some("ogg"); }
    if bytes.starts_with(b"fLaC") { return Some("flac"); }
    if bytes.get(4..8) == Some(b"ftyp") { return Some("m4a"); }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) { return Some("webm"); }
    if bytes.starts_with(b"ID3") { return Some("mp3"); }
    if bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0 {
        if bytes[1] & 0xf6 == 0xf0 { return Some("aac"); }
        if bytes[1] & 0x18 != 0x08 && bytes[1] & 0x06 != 0 { return Some("mp3"); }
    }
    None
}

fn save(state: &AppState, game_id: &str, title: &str, bytes: &[u8], online: bool) -> Result<SavedSoundbite, String> {
    let extension = audio_extension(bytes).ok_or(MEDIA_ERROR)?;
    let bucket = format!("{:x}", Sha1::digest(game_id.as_bytes()));
    let prefix = if online { "iidb" } else { "local" };
    let filename = format!("{prefix}-{:x}.{extension}", Sha1::digest(bytes));
    let dir = state.art_dir().join("curtain-media").join(bucket);
    let path = dir.join(filename);
    if !path.is_file() {
        std::fs::create_dir_all(&dir).map_err(|_| IMPORT_ERROR)?;
        // Keep the current soundbite reachable while saving its replacement.
        let serial = TEMP_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = dir.join(format!(".{}-{serial}.tmp", std::process::id()));
        let result = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &path));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
            if !path.is_file() { return Err(IMPORT_ERROR.into()); }
        }
    }
    Ok(SavedSoundbite {
        path: path.to_string_lossy().into_owned(),
        title: title.trim().chars().take(180).collect(),
    })
}

#[tauri::command]
pub(crate) async fn import_curtain_soundbite(
    state: State<'_, AppState>, game_id: String, path: String,
) -> Result<SavedSoundbite, String> {
    let result = tauri::async_runtime::spawn_blocking(move || {
        let path = Path::new(&path);
        if !path.is_absolute() || !path.is_file() { return Err(IMPORT_ERROR); }
        let supported = path.extension().and_then(|s| s.to_str())
            .is_some_and(|ext| AUDIO_EXTENSIONS.iter().any(|allowed| ext.eq_ignore_ascii_case(allowed)));
        if !supported { return Err(MEDIA_ERROR); }
        let file = std::fs::File::open(path).map_err(|_| IMPORT_ERROR)?;
        let metadata = file.metadata().map_err(|_| IMPORT_ERROR)?;
        if !metadata.is_file() || metadata.len() > MAX_BYTES as u64 { return Err(IMPORT_ERROR); }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|_| IMPORT_ERROR)?;
        if bytes.len() > MAX_BYTES { return Err(IMPORT_ERROR); }
        let title = path.file_stem().and_then(|name| name.to_str()).unwrap_or("Soundbite");
        Ok((bytes, title.to_owned()))
    }).await.map_err(|_| IMPORT_ERROR)??;
    save(&state, &game_id, &result.1, &result.0, false)
}

/// Applies the game theme "Volume normalization" and "Surround audio (upmix)"
/// options to a downloaded soundbite with Aster's bundled FFmpeg. Soundbites
/// play through a plain audio element, so the processing is baked into the
/// saved file. Any failure keeps the original download.
#[cfg(windows)]
async fn mixed(app: &AppHandle, bytes: Vec<u8>, mix: SoundbiteMix) -> Vec<u8> {
    if !mix.active() { return bytes; }
    match process(app, &bytes, mix).await {
        Ok(Some(processed)) => processed,
        Ok(None) => bytes,
        Err(error) => {
            crate::log::warn(&format!("soundbite processing skipped: {error}"));
            bytes
        }
    }
}

#[cfg(not(windows))]
async fn mixed(_app: &AppHandle, bytes: Vec<u8>, _mix: SoundbiteMix) -> Vec<u8> { bytes }

#[cfg(windows)]
struct Workspace(std::path::PathBuf);

#[cfg(windows)]
impl Drop for Workspace {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

#[cfg(windows)]
async fn ffmpeg_run(ffmpeg: &Path, args: Vec<String>) -> Result<String, String> {
    let mut command = tokio::process::Command::new(ffmpeg);
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .args(args);
    let output = tokio::time::timeout(Duration::from_secs(60), command.output()).await
        .map_err(|_| "ffmpeg timed out".to_owned())?
        .map_err(|error| error.to_string())?;
    let log = String::from_utf8_lossy(&output.stderr).into_owned();
    if output.status.success() { Ok(log) } else { Err(log.lines().last().unwrap_or("ffmpeg failed").to_owned()) }
}

#[cfg(windows)]
async fn process(app: &AppHandle, bytes: &[u8], mix: SoundbiteMix) -> Result<Option<Vec<u8>>, String> {
    let ffmpeg = crate::cinema_transcode::ffmpeg(app).ok_or("aster-ffmpeg.exe not found")?;
    let extension = audio_extension(bytes).ok_or(MEDIA_ERROR)?;
    let serial = TEMP_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let work = Workspace(std::env::temp_dir().join(format!("aster-soundbite-{}-{serial}", std::process::id())));
    tokio::fs::create_dir_all(&work.0).await.map_err(|error| error.to_string())?;
    let input = work.0.join(format!("source.{extension}"));
    let output = work.0.join("mixed.flac");
    tokio::fs::write(&input, bytes).await.map_err(|error| error.to_string())?;
    let source = input.to_string_lossy().into_owned();
    let probe = crate::soundbite_mix::parse_probe(&ffmpeg_run(&ffmpeg, crate::soundbite_mix::probe_args(&source)).await?);
    let Some(filter) = crate::soundbite_mix::filter_chain(mix, &probe) else { return Ok(None) };
    let target = output.to_string_lossy().into_owned();
    ffmpeg_run(&ffmpeg, crate::soundbite_mix::encode_args(&source, &target, &filter)).await?;
    let processed = tokio::fs::read(&output).await.map_err(|error| error.to_string())?;
    // A multichannel FLAC is larger than the source; keep a generous ceiling.
    if processed.len() > 4 * MAX_BYTES || audio_extension(&processed) != Some("flac") {
        return Err("unexpected ffmpeg output".into());
    }
    Ok(Some(processed))
}

#[tauri::command]
pub(crate) async fn download_curtain_soundbite(
    app: AppHandle, state: State<'_, AppState>, game_id: String, url: String, title: String, mix: Option<SoundbiteMix>, request_id: Option<String>,
) -> Result<SavedSoundbite, String> {
    // Removing downloaded soundbites waits for this download, and the other way round.
    let _download = crate::replaced_media::SOUNDBITE_DOWNLOADS.try_read().map_err(|_| crate::replaced_media::SOUNDBITE_BUSY)?;
    let url = iidb_audio_url(&url).ok_or(DOWNLOAD_ERROR)?;
    let started = Instant::now();
    let report = |received: usize, total: Option<u64>, phase: &str| {
        if let Some(request_id) = &request_id {
            let _ = app.emit_to("main", "aster:theme-download-progress", serde_json::json!({
                "requestId": request_id, "received": received, "total": total, "phase": phase,
                "elapsedMs": started.elapsed().as_millis()
            }));
        }
    };
    let prepare = read_soundbite(&app, url, mix.unwrap_or_default(), &report);
    let bytes = if let Some(key) = request_id.as_deref() {
        let (ticket, mut stop) = cancellation::Ticket::register(key)?;
        let result = tokio::select! {
            biased;
            _ = &mut stop => Err(cancellation::CANCELLED.to_owned()),
            result = prepare => result,
        };
        if !ticket.finish() { return Err(cancellation::CANCELLED.into()); }
        result?
    } else {
        prepare.await?
    };
    // Saving is atomic and may reuse an existing file. Cancellation stops before this boundary.
    report(bytes.len(), None, "saving");
    save(&state, &game_id, &title, &bytes, true)
}

#[tauri::command]
pub(crate) fn cancel_curtain_soundbite(request_id: String) -> bool {
    cancellation::cancel(&request_id)
}

async fn read_soundbite(
    app: &AppHandle, url: Url, mix: SoundbiteMix, report: &impl Fn(usize, Option<u64>, &str),
) -> Result<Vec<u8>, String> {
    report(0, None, "downloading");
    let http = reqwest::Client::builder()
        .user_agent("Aster iiDB integration")
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build().map_err(|_| DOWNLOAD_ERROR)?;
    let mut response = http.get(url)
        .header("Accept", "audio/*,video/webm,application/octet-stream")
        .header("Referer", "https://iidb.iisu.network/")
        .send().await.map_err(|_| DOWNLOAD_ERROR)?;
    if !response.status().is_success() || response.content_length().is_some_and(|size| size > MAX_BYTES as u64) {
        return Err(DOWNLOAD_ERROR.into());
    }
    let total = response.content_length();
    let mut reported = Instant::now();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| DOWNLOAD_ERROR)? {
        if chunk.len() > MAX_BYTES.saturating_sub(bytes.len()) { return Err(DOWNLOAD_ERROR.into()); }
        bytes.extend(chunk);
        if reported.elapsed() >= Duration::from_millis(150) {
            report(bytes.len(), total, "downloading");
            reported = Instant::now();
        }
    }
    audio_extension(&bytes).ok_or(MEDIA_ERROR)?;
    report(bytes.len(), total, "processing");
    Ok(mixed(app, bytes, mix).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_iidb_media_url() {
        assert!(iidb_audio_url("https://assets.iisu.network/clip.wav").is_some());
        for raw in ["https://assets.iisu.network.example/clip.wav", "https://assets.iisu.network:444/clip.wav",
            "http://assets.iisu.network/clip.wav", "https://secret@assets.iisu.network/clip.wav"] {
            assert!(iidb_audio_url(raw).is_none());
        }
    }

    #[test]
    fn verifies_audio_container_independently_of_filename() {
        assert_eq!(audio_extension(b"RIFFxxxxWAVEfmt "), Some("wav"));
        assert_eq!(audio_extension(b"ID3abcdefghijkl"), Some("mp3"));
        assert_eq!(audio_extension(b"<!doctype html>"), None);
        assert_eq!(audio_extension(b"RIFFxxxxWEBPVP8"), None);
    }
}
