use reqwest::{header, RequestBuilder, Response, StatusCode, Url};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::io::AsyncWriteExt;

const MAX_THEME_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// One request per 8 MiB: a theme of a few megabytes arrives in one round trip instead of one
/// per megabyte. Still a ranged request, which the server does not slow down.
const RANGE_BYTES: u64 = 8 * 1024 * 1024;
const DOWNLOAD_ERROR: &str = "Could not download the audio";
const WRITE_ERROR: &str = "Could not save the audio";

pub(super) fn check_response(response: &reqwest::Response) -> Result<(), String> {
    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err("YouTube is limiting requests. Try again in a minute.".into());
    }
    if !response.status().is_success() {
        return Err(DOWNLOAD_ERROR.into());
    }
    Ok(())
}
struct Staging(PathBuf);
impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(super) fn youtube_theme_request(url: Url, user_agent: Option<&str>) -> Result<RequestBuilder, String> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(25))
        .read_timeout(Duration::from_secs(45))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 3 && crate::youtube_audio::youtube_media_url(attempt.url().as_str()).is_some() {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| DOWNLOAD_ERROR)?;
    let mut request = client.get(url);
    if let Some(agent) = user_agent.and_then(|value| header::HeaderValue::from_str(value).ok()) {
        request = request.header(header::USER_AGENT, agent);
    }
    Ok(request)
}

/// `with_video` admits the MP4 of YouTube's embedded player; its sound is taken out of it afterwards.
fn audio_mime(response: &Response, with_video: bool) -> Result<String, String> {
    let mime = response.headers().get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if !mime.starts_with("audio/") && mime != "application/octet-stream" && !(with_video && mime == "video/mp4") {
        return Err("Choose a direct audio file".into());
    }
    Ok(mime)
}

#[derive(Clone, Copy)]
struct ContentRange {
    end: u64,
    total: u64,
}

fn content_range(response: &Response, start: u64) -> Result<ContentRange, String> {
    let invalid = || DOWNLOAD_ERROR.to_owned();
    if response.status() != StatusCode::PARTIAL_CONTENT {
        return Err(invalid());
    }
    let value = response.headers().get(header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("bytes "))
        .ok_or_else(invalid)?;
    let (interval, total) = value.split_once('/').ok_or_else(invalid)?;
    let (begin, end) = interval.split_once('-').ok_or_else(invalid)?;
    let begin = begin.parse::<u64>().map_err(|_| invalid())?;
    let end = end.parse::<u64>().map_err(|_| invalid())?;
    let total = total.parse::<u64>().map_err(|_| invalid())?;
    if total > MAX_THEME_BYTES {
        return Err("The audio file is too large".into());
    }
    if begin != start || start >= total || end != (start + RANGE_BYTES - 1).min(total - 1) {
        return Err(invalid());
    }
    if response.content_length().is_some_and(|size| size != end - start + 1) {
        return Err(invalid());
    }
    Ok(ContentRange { end, total })
}

async fn request_range(request: &RequestBuilder, start: u64) -> Result<Response, String> {
    let end = start + RANGE_BYTES - 1;
    let response = request.try_clone().ok_or(DOWNLOAD_ERROR)?
        .header(header::RANGE, format!("bytes={start}-{end}"))
        .header(header::ACCEPT_ENCODING, "identity")
        .send().await.map_err(|_| DOWNLOAD_ERROR)?;
    check_response(&response)?;
    Ok(response)
}

struct RangedBody {
    request: RequestBuilder,
    current: ContentRange,
    with_video: bool,
}

pub(super) async fn read_ranged_theme_body(
    request: RequestBuilder,
    folder: &Path,
    with_video: bool,
    report: impl FnMut(usize, Option<u64>, &'static str),
) -> Result<PathBuf, String> {
    let response = request_range(&request, 0).await?;
    let mime = audio_mime(&response, with_video)?;
    if response.status() == StatusCode::OK {
        // The server can ignore Range. The first response can still be a complete file.
        return read_theme_body(response, folder, &mime, report).await;
    }
    let current = content_range(&response, 0)?;
    write_theme_body(response, folder, &mime, Some(RangedBody { request, current, with_video }), report).await
}

pub(super) async fn read_theme_body(
    response: Response,
    folder: &Path,
    mime: &str,
    report: impl FnMut(usize, Option<u64>, &'static str),
) -> Result<PathBuf, String> {
    write_theme_body(response, folder, mime, None, report).await
}

/// Commit only a whole audio file. Keep one HTTP chunk and at most 12 signature bytes in memory.
async fn write_theme_body(
    mut response: reqwest::Response,
    folder: &Path,
    mime: &str,
    mut ranged: Option<RangedBody>,
    mut report: impl FnMut(usize, Option<u64>, &'static str),
) -> Result<PathBuf, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let total = ranged.as_ref().map(|body| body.current.total).or_else(|| response.content_length());
    if total.is_some_and(|n| n > MAX_THEME_BYTES) {
        return Err("The audio file is too large".into());
    }
    tokio::fs::create_dir_all(folder)
        .await
        .map_err(|_| WRITE_ERROR)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence =
        (u128::from(std::process::id()) << 64) | u128::from(NEXT.fetch_add(1, Ordering::Relaxed));
    let path = folder.join(format!("theme-{stamp}-{sequence}.partial"));
    // Create and take ownership together; the guard must never remove a file it did not create.
    let descriptor = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|_| WRITE_ERROR)?;
    let staging = Staging(path);
    let mut file = tokio::fs::File::from_std(descriptor);
    let mut prefix = Vec::with_capacity(12);
    let mut received = 0usize;
    let mut last_report = Instant::now();
    report(0, total, "downloading");
    loop {
        let expected = ranged.as_ref().map(|body| body.current.end + 1).or(total);
        while let Some(chunk) = response.chunk().await.map_err(|_| DOWNLOAD_ERROR)? {
            let next = received.checked_add(chunk.len()).ok_or("The audio file is too large")?;
            if next as u64 > MAX_THEME_BYTES {
                return Err("The audio file is too large".into());
            }
            if expected.is_some_and(|end| next as u64 > end) {
                return Err(DOWNLOAD_ERROR.into());
            }
            if prefix.len() < 12 {
                prefix.extend_from_slice(&chunk[..chunk.len().min(12 - prefix.len())]);
                if prefix.len() == 12 && super::audio_extension(&prefix, mime).is_none() {
                    return Err("Choose a direct audio file".into());
                }
            }
            file.write_all(&chunk).await.map_err(|_| WRITE_ERROR)?;
            received = next;
            if last_report.elapsed() >= Duration::from_millis(125) {
                report(received, total, "downloading");
                last_report = Instant::now();
            }
        }
        let received = received as u64;
        if expected.is_some_and(|end| received != end) {
            return Err(DOWNLOAD_ERROR.into());
        }
        let Some(body) = ranged.as_mut().filter(|body| received < body.current.total) else {
            break;
        };
        response = request_range(&body.request, received).await?;
        let next = content_range(&response, received)?;
        if next.total != body.current.total || audio_mime(&response, body.with_video)? != mime {
            return Err(DOWNLOAD_ERROR.into());
        }
        body.current = next;
    }
    let extension = super::audio_extension(&prefix, mime).ok_or("Choose a direct audio file")?;
    report(received, total, "processing");
    file.flush().await.map_err(|_| WRITE_ERROR)?;
    drop(file);
    let destination = staging.0.with_extension(extension);
    // No suspension point between rename and the caller taking ownership of the finished path.
    std::fs::rename(&staging.0, &destination).map_err(|_| WRITE_ERROR)?;
    Ok(destination)
}

#[cfg(test)]
#[path = "theme_transfer_tests.rs"]
mod tests;
