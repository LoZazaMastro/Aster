use std::{io::{self, SeekFrom}, time::Duration};

use tauri::http::{header, Method, Request, Response, StatusCode};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt},
    sync::Semaphore,
};

use crate::cinema_torrent::{ActiveTorrentMedia, CinemaDownloads};

const MAX_BODY: u64 = 1024 * 1024;
const STARTUP_BODY: u64 = 128 * 1024;
const FILE_READ_TIMEOUT: Duration = Duration::from_secs(15);
const TORRENT_READ_TIMEOUT: Duration = Duration::from_secs(40);
static MEDIA_READS: Semaphore = Semaphore::const_new(8);

enum VideoSource {
    Active(ActiveTorrentMedia),
    Complete(File),
}

fn response(status: StatusCode) -> tauri::http::response::Builder {
    Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
}

fn empty(status: StatusCode) -> Response<Vec<u8>> {
    response(status).body(Vec::new()).expect("valid media response")
}

fn unavailable() -> Response<Vec<u8>> {
    response(StatusCode::SERVICE_UNAVAILABLE)
        .header(header::RETRY_AFTER, "1")
        .body(Vec::new())
        .expect("valid media response")
}

fn number(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
    value.parse().ok()
}

fn byte_range(header: &str, length: u64, active_torrent: bool) -> Option<(u64, u64)> {
    let last = length.checked_sub(1)?;
    let (first, end) = header.trim().strip_prefix("bytes=")?.split_once('-')?;
    if first.is_empty() {
        let count = number(end)?.min(MAX_BODY);
        return (count > 0).then_some((length.saturating_sub(count), last));
    }
    let first = number(first)?;
    let cap = if active_torrent && first == 0 && end.is_empty() { STARTUP_BODY } else { MAX_BODY };
    let end = if end.is_empty() { last } else { number(end)?.min(last) };
    if first > end { return None; }
    Some((first, end.min(first.saturating_add(cap - 1))))
}

async fn read_exact_at<R: AsyncRead + AsyncSeek + Unpin>(
    input: &mut R,
    offset: u64,
    body: &mut [u8],
) -> io::Result<()> {
    input.seek(SeekFrom::Start(offset)).await?;
    input.read_exact(body).await.map(|_| ())
}

pub async fn respond(downloads: &CinemaDownloads, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    let head = request.method() == Method::HEAD;
    if !head && request.method() != Method::GET {
        return response(StatusCode::METHOD_NOT_ALLOWED)
            .header(header::ALLOW, "GET, HEAD")
            .body(Vec::new())
            .expect("valid media response");
    }
    let Some(id) = request.uri().path().strip_prefix('/') else { return empty(StatusCode::BAD_REQUEST); };
    if id.is_empty() || id.len() > 96 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return empty(StatusCode::BAD_REQUEST);
    }

    let (source, length, mime) = if let Some((path, mime)) = downloads.completed_media(id) {
        let Ok(file) = File::open(path).await else { return empty(StatusCode::NOT_FOUND); };
        let Ok(metadata) = file.metadata().await else { return empty(StatusCode::NOT_FOUND); };
        if !metadata.is_file() { return empty(StatusCode::NOT_FOUND); }
        (VideoSource::Complete(file), metadata.len(), mime)
    } else if let Some(active) = downloads.active_media(id) {
        let (length, mime) = (active.length, active.mime);
        (VideoSource::Active(active), length, mime)
    } else {
        return empty(StatusCode::NOT_FOUND);
    };

    let active_torrent = matches!(&source, VideoSource::Active(_));
    let mut result = response(StatusCode::OK).header(header::CONTENT_TYPE, mime);
    if head {
        return result.header(header::CONTENT_LENGTH, length.to_string())
            .body(Vec::new()).expect("valid media response");
    }
    let (first, last) = if let Some(range) = request.headers().get(header::RANGE) {
        let Some((first, last)) = range.to_str().ok().and_then(|value| byte_range(value, length, active_torrent)) else {
            return response(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{length}"))
                .body(Vec::new()).expect("valid media response");
        };
        result = result.status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {first}-{last}/{length}"));
        (first, last)
    } else if length == 0 {
        return result.header(header::CONTENT_LENGTH, "0").body(Vec::new()).expect("valid media response");
    } else if length <= MAX_BODY {
        (0, length - 1)
    } else {
        return empty(StatusCode::BAD_REQUEST);
    };

    let Ok(_permit) = MEDIA_READS.try_acquire() else { return unavailable(); };
    let mut bytes = vec![0; (last - first + 1) as usize];
    let read = async {
        match source {
            VideoSource::Complete(mut file) => read_exact_at(&mut file, first, &mut bytes).await,
            VideoSource::Active(active) => {
                let mut stream = active.handle.stream(active.file_index).await.map_err(io::Error::other)?;
                read_exact_at(&mut stream, first, &mut bytes).await
            }
        }
    };
    let timeout = if active_torrent { TORRENT_READ_TIMEOUT } else { FILE_READ_TIMEOUT };
    if !matches!(tokio::time::timeout(timeout, read).await, Ok(Ok(()))) { return unavailable(); }
    result.header(header::CONTENT_LENGTH, bytes.len().to_string())
        .body(bytes).expect("valid media response")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_ranges_are_bounded_and_single() {
        assert_eq!(byte_range("bytes=4-9", 20, false), Some((4, 9)));
        assert_eq!(byte_range("bytes=-5", 20, false), Some((15, 19)));
        assert_eq!(byte_range("bytes=2-", MAX_BODY * 2, false), Some((2, MAX_BODY + 1)));
        assert_eq!(byte_range("bytes=20-", 20, false), None);
        assert_eq!(byte_range("bytes=1-4,5-7", 20, false), None);
        assert_eq!(byte_range("bytes=5-1", 20, false), None);
        assert_eq!(byte_range("bytes=0-", 0, true), None);
    }

    #[test]
    fn only_the_first_open_torrent_request_uses_a_smaller_range() {
        let length = MAX_BODY * 3;
        assert_eq!(byte_range("bytes=0-", length, true), Some((0, STARTUP_BODY - 1)));
        assert_eq!(byte_range("bytes=0-", length, false), Some((0, MAX_BODY - 1)));
        assert_eq!(byte_range("bytes=0-524287", length, true), Some((0, 524287)));
        assert_eq!(byte_range("bytes=131072-", length, true), Some((STARTUP_BODY, STARTUP_BODY + MAX_BODY - 1)));
        assert_eq!(byte_range("bytes=0-", 20, true), Some((0, 19)));
    }
}
