use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::process::Stdio;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::process::Command;

#[path = "youtube_cancel.rs"]
mod cancellation;
#[cfg(windows)]
#[path = "youtube_job.rs"]
mod extractor_job;

const UNAVAILABLE: &str = "YouTube audio is unavailable for this video.";
const VERIFICATION: &str = "YouTube requires verification before providing this audio.";
const SEARCH_FAILED: &str = "Could not search YouTube. Try again.";
const RATE_LIMIT: &str = "YouTube is limiting requests. Try again in a minute.";
static RETRY_AFTER: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

fn extractor_error(stderr: &str, fallback: &'static str) -> &'static str {
    if stderr.contains("429") && stderr.to_ascii_lowercase().contains("too many requests") {
        *RETRY_AFTER.lock().unwrap() = Some(std::time::Instant::now() + Duration::from_secs(60));
        return RATE_LIMIT;
    }
    if stderr.contains("Sign in to confirm") {
        VERIFICATION
    } else {
        fallback
    }
}

static REQUESTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Deserialize, Serialize)]
pub(crate) struct YouTubeResult {
    id: String,
    title: String,
    uploader: Option<String>,
    duration: Option<f64>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct YouTubeAudio {
    id: String,
    pub(crate) title: String,
    pub(crate) url: String,
    #[serde(default)]
    pub(crate) duration: Option<f64>,
    #[serde(default, skip_serializing)]
    pub(crate) http_headers: std::collections::HashMap<String, String>,
}

fn video_id(value: &str) -> bool {
    value.len() == 11
        && value
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-'))
}

pub(crate) fn youtube_media_url(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && host.ends_with(".googlevideo.com"))
    .then_some(url)
}

async fn command_output(
    app: &AppHandle,
    arguments: &[&str],
    target: &str,
    failure: &'static str,
) -> Result<String, &'static str> {
    if !cfg!(windows) {
        return Err(failure);
    }
    let _slot = tokio::time::timeout(Duration::from_secs(15), REQUESTS.acquire())
        .await
        .map_err(|_| failure)?
        .map_err(|_| failure)?;
    if RETRY_AFTER
        .lock()
        .unwrap()
        .is_some_and(|end| end > std::time::Instant::now())
    {
        return Err(RATE_LIMIT);
    }
    let mut last = failure;
    let mut attempted = false;
    for candidate in crate::youtube_tool::candidates(app) {
        let Some(executable) = candidate.verified().await else { continue; };
        match run_extractor(app, &executable, arguments, target, failure).await {
            Ok(output) => {
                if attempted {
                    crate::log::warn(&format!("yt-dlp: the updated extractor failed; {} worked", file_name(&executable)));
                }
                return Ok(output);
            }
            // A limit or a verification request comes from YouTube: another extractor would get the same.
            Err(error) if error == RATE_LIMIT || error == VERIFICATION => return Err(error),
            Err(error) => {
                last = error;
                attempted = true;
            }
        }
    }
    Err(last)
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

async fn run_extractor(
    app: &AppHandle,
    executable: &std::path::Path,
    arguments: &[&str],
    target: &str,
    failure: &'static str,
) -> Result<String, &'static str> {
    let mut job = Command::new(executable);
    let runtime = app.path().resource_dir().map_err(|_| failure)?.join("YouTubeRuntime/qjs.exe");
    if runtime.is_file() {
        job.args(["--js-runtimes", &format!("quickjs:{}", runtime.display())]);
    }
    job.current_dir(executable.parent().ok_or(failure)?)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONHOME")
        .kill_on_drop(true)
        .args([
            "--ignore-config",
            "--no-plugin-dirs",
            "--no-cache-dir",
            "--no-update",
            "--socket-timeout",
            "10",
            "--retries",
            "0",
            "--skip-download",
            "--quiet",
        ])
        .args(arguments)
        .args(["--", target]);
    job.stdout(Stdio::piped());
    #[cfg(windows)]
    let (_job_tree, child) = extractor_job::spawn(&mut job).map_err(|error| {
        crate::log::warn(&format!("yt-dlp ({}) could not start: {error}", file_name(executable)));
        failure
    })?;
    #[cfg(not(windows))]
    let child = job.spawn().map_err(|_| failure)?;
    let output = tokio::time::timeout(Duration::from_secs(90), child.wait_with_output())
        .await
        .map_err(|_| {
            crate::log::warn(&format!("yt-dlp ({}) gave no answer in 90 s", file_name(executable)));
            failure
        })?
        .map_err(|_| failure)?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        // What yt-dlp said, in the log: without it a failure can't be told apart from another.
        let tail: String = error.trim().chars().rev().take(900).collect::<Vec<_>>().into_iter().rev().collect();
        crate::log::warn(&format!("yt-dlp ({}) failed, exit {:?}: {}", file_name(executable), output.status.code(), tail.replace(['\r', '\n'], " | ")));
        return Err(extractor_error(&error, failure));
    }
    if output.stdout.len() > 128 * 1024 {
        return Err(failure);
    }
    String::from_utf8(output.stdout).map_err(|_| failure)
}

#[tauri::command]
pub(crate) async fn search_youtube_audio(
    app: AppHandle,
    query: String,
) -> Result<Vec<YouTubeResult>, String> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 160 || query.chars().any(char::is_control) {
        return Ok(vec![]);
    }
    let output = command_output(
        &app,
        &[
            "--flat-playlist",
            "--print",
            "%(.{id,title,uploader,duration})j",
        ],
        &format!("ytsearch12:{query}"),
        SEARCH_FAILED,
    )
    .await?;
    Ok(output
        .lines()
        .filter_map(|row| serde_json::from_str::<YouTubeResult>(row).ok())
        .filter(|row| video_id(&row.id) && !row.title.trim().is_empty())
        .take(12)
        .collect())
}

#[tauri::command]
pub(crate) async fn resolve_youtube_audio(
    app: AppHandle,
    id: String,
) -> Result<YouTubeAudio, String> {
    if !video_id(&id) {
        return Err(UNAVAILABLE.into());
    }
    let output = command_output(
        &app,
        &[
            "--no-playlist",
            "-f",
            "ba[ext=m4a][protocol=https]/ba[ext=webm][protocol=https]",
            "--print",
            "%(.{id,title,duration,url,http_headers})j",
        ],
        &format!("https://www.youtube.com/watch?v={id}"),
        UNAVAILABLE,
    )
    .await?;
    output
        .lines()
        .find_map(|row| serde_json::from_str::<YouTubeAudio>(row).ok())
        .filter(|row| row.id == id && youtube_media_url(&row.url).is_some())
        .ok_or_else(|| UNAVAILABLE.into())
}

#[tauri::command]
pub(crate) async fn download_youtube_audio(
    app: AppHandle,
    id: String,
    game_id: String,
    request_id: Option<String>,
) -> Result<crate::aster_services::DownloadedTheme, String> {
    let operation = download(&app, id, game_id, request_id.as_deref());
    let Some(key) = request_id.as_deref() else { return operation.await; };
    let (ticket, mut cancelled) = cancellation::Ticket::register(key)?;
    let result = tokio::select! {
        biased;
        _ = &mut cancelled => Err(cancellation::CANCELLED.to_owned()),
        result = operation => result,
    };
    if ticket.finish() { return result; }
    // Cancellation and final rename can complete on separate runtime threads.
    if let Ok(theme) = result { theme.discard(); }
    Err(cancellation::CANCELLED.to_owned())
}

#[tauri::command]
pub(crate) fn cancel_youtube_audio(request_id: String) -> bool {
    cancellation::cancel(&request_id)
}

async fn download(app: &AppHandle, id: String, game_id: String, request_id: Option<&str>)
    -> Result<crate::aster_services::DownloadedTheme, String>
{
    let _download = if game_id == crate::replaced_media::SETUP_MUSIC_ID {
        None
    } else {
        Some(crate::replaced_media::THEME_DOWNLOADS.try_read()
            .map_err(|_| "Wait for theme removal to finish")?)
    };
    let media = resolve_youtube_audio(app.clone(), id).await?;
    let url = youtube_media_url(&media.url).ok_or(UNAVAILABLE)?;
    let agent = media
        .http_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
        .map(|(_, value)| value.as_str());
    crate::aster_services::save_downloaded_theme(
        app.clone(),
        url,
        game_id,
        media.title,
        request_id,
        agent,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_extractor_failures_and_keeps_audio_headers_private() {
        assert_eq!(
            extractor_error("Sign in to confirm your age", UNAVAILABLE),
            VERIFICATION
        );
        assert_eq!(
            extractor_error("Video unavailable", UNAVAILABLE),
            UNAVAILABLE
        );
        assert_eq!(
            extractor_error("HTTP Error 429: Too Many Requests", UNAVAILABLE),
            RATE_LIMIT
        );
        assert!(RETRY_AFTER.lock().unwrap().is_some());
        let audio: YouTubeAudio = serde_json::from_str(r#"{"id":"12345678901","title":"Track","url":"https://example.com","http_headers":{"User-Agent":"test agent"}}"#).unwrap();
        assert_eq!(audio.http_headers["User-Agent"], "test agent");
        assert!(serde_json::to_value(audio)
            .unwrap()
            .get("http_headers")
            .is_none());
    }
}
