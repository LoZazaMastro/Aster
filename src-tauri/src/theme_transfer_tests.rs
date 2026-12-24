use super::{read_ranged_theme_body, read_theme_body, RANGE_BYTES};
use std::{path::PathBuf, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Scratch(PathBuf);
impl Scratch {
    fn new(port: u16) -> Self {
        let path = std::env::temp_dir().join(format!(
            "aster-transfer-test-{}-{}",
            std::process::id(),
            port
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn empty(&self) -> bool {
        self.0.read_dir().unwrap().next().is_none()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn header(socket: &mut tokio::net::TcpStream, amount: u64) {
    let mut input = [0; 2048];
    socket.read(&mut input).await.unwrap();
    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {amount}\r\nContent-Type: audio/webm\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
}

async fn request_headers(socket: &mut tokio::net::TcpStream) -> String {
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        headers.push(socket.read_u8().await.unwrap());
    }
    String::from_utf8(headers).unwrap().to_ascii_lowercase()
}

async fn write_range(
    socket: &mut tokio::net::TcpStream,
    start: u64,
    end: u64,
    total: u64,
    body: &[u8],
) {
    assert!(request_headers(socket).await.contains(&format!("\r\nrange: bytes={start}-{}\r\n", start + RANGE_BYTES - 1)));
    socket.write_all(format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nContent-Type: audio/ogg\r\nConnection: close\r\n\r\n",
        end - start + 1,
    ).as_bytes()).await.unwrap();
    socket.write_all(body).await.unwrap();
}

fn test_request(address: std::net::SocketAddr) -> reqwest::RequestBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build().unwrap()
        .get(format!("http://{address}"))
}

#[tokio::test]
async fn downloads_the_whole_track_from_contiguous_ranges() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let folder = Scratch::new(address.port());
    let total = 2 * RANGE_BYTES + 512;
    let mut track: Vec<_> = (0..total).map(|offset| ((offset >> 14) ^ offset) as u8).collect();
    track[..4].copy_from_slice(b"OggS");
    let server = tokio::spawn(async move {
        for start in (0..total).step_by(RANGE_BYTES as usize) {
            let (mut socket, _) = listener.accept().await.unwrap();
            let end = (start + RANGE_BYTES).min(total) - 1;
            write_range(&mut socket, start, end, total, &track[start as usize..=end as usize]).await;
        }
        track
    });
    let mut last = 0;
    let path = read_ranged_theme_body(test_request(address), &folder.0, false, |bytes, size, phase| {
        assert!(bytes >= last);
        assert_eq!(size, Some(total));
        if phase == "processing" {
            assert_eq!(bytes as u64, total);
        }
        last = bytes;
    }).await.unwrap();
    assert_eq!(last as u64, total);
    assert_eq!(path.extension().unwrap(), "ogg");
    assert_eq!(std::fs::read(path).unwrap(), server.await.unwrap());
    assert_eq!(folder.0.read_dir().unwrap().count(), 1);
}

#[tokio::test]
async fn reads_a_complete_response_if_the_first_range_is_ignored() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let folder = Scratch::new(address.port());
    let data = b"OggS complete track";
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        assert!(request_headers(&mut socket).await.contains("\r\nrange: bytes=0-"));
        socket.write_all(format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: audio/ogg\r\nConnection: close\r\n\r\n",
            data.len(),
        ).as_bytes()).await.unwrap();
        socket.write_all(data).await.unwrap();
    });
    let path = read_ranged_theme_body(test_request(address), &folder.0, false, |_, _, _| {}).await.unwrap();
    assert_eq!(std::fs::read(path).unwrap(), data);
    server.await.unwrap();
}

#[tokio::test]
async fn does_not_publish_when_the_next_range_is_truncated_or_its_total_changes() {
    for changed_total in [false, true] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let folder = Scratch::new(address.port());
        let total = RANGE_BYTES + 16;
        let server = tokio::spawn(async move {
            let (mut first, _) = listener.accept().await.unwrap();
            let mut initial = vec![0; RANGE_BYTES as usize];
            initial[..4].copy_from_slice(b"OggS");
            write_range(&mut first, 0, RANGE_BYTES - 1, total, &initial).await;
            drop(first);
            let (mut second, _) = listener.accept().await.unwrap();
            let declared = if changed_total { total + 1 } else { total };
            write_range(&mut second, RANGE_BYTES, declared - 1, declared, b"incomplete").await;
        });
        let error = read_ranged_theme_body(test_request(address), &folder.0, false, |_, _, _| {}).await.unwrap_err();
        assert_eq!(error, "Could not download the audio");
        assert!(folder.empty());
        server.await.unwrap();
    }
}

#[tokio::test]
async fn refuses_a_full_response_after_a_range_has_been_written() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let folder = Scratch::new(address.port());
    let total = RANGE_BYTES + 16;
    let server = tokio::spawn(async move {
        let (mut first, _) = listener.accept().await.unwrap();
        let mut initial = vec![0; RANGE_BYTES as usize];
        initial[..4].copy_from_slice(b"OggS");
        write_range(&mut first, 0, RANGE_BYTES - 1, total, &initial).await;
        drop(first);
        let (mut second, _) = listener.accept().await.unwrap();
        assert!(request_headers(&mut second).await.contains(&format!("\r\nrange: bytes={RANGE_BYTES}-")));
        second.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: audio/ogg\r\nContent-Length: 16\r\nConnection: close\r\n\r\nOggS payload     ").await.unwrap();
    });
    let error = read_ranged_theme_body(test_request(address), &folder.0, false, |_, _, _| {}).await.unwrap_err();
    assert_eq!(error, "Could not download the audio");
    assert!(folder.empty());
    server.await.unwrap();
}

#[tokio::test]
async fn cancellation_during_the_next_range_removes_the_partial_file_promptly() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let folder = Scratch::new(address.port());
    let total = RANGE_BYTES + 16;
    let (second_sent, second_started) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut first, _) = listener.accept().await.unwrap();
        let mut initial = vec![0; RANGE_BYTES as usize];
        initial[..4].copy_from_slice(b"OggS");
        write_range(&mut first, 0, RANGE_BYTES - 1, total, &initial).await;
        drop(first);
        let (mut second, _) = listener.accept().await.unwrap();
        write_range(&mut second, RANGE_BYTES, total - 1, total, b"incomplete").await;
        second_sent.send(()).unwrap();
        std::future::pending::<()>().await;
    });
    let path = folder.0.clone();
    let transfer = tokio::spawn(async move {
        read_ranged_theme_body(test_request(address), &path, false, |_, _, _| {}).await
    });
    tokio::time::timeout(Duration::from_secs(2), second_started).await.unwrap().unwrap();
    transfer.abort();
    let cancelled = tokio::time::timeout(Duration::from_secs(1), transfer).await.unwrap().unwrap_err();
    assert!(cancelled.is_cancelled());
    assert!(folder.empty());
    server.abort();
}

#[tokio::test]
async fn streams_large_webm_across_old_limit() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let folder = Scratch::new(address.port());
    const SIZE: u64 = 49 * 1024 * 1024;
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        header(&mut socket, SIZE).await;
        let mut block = [0u8; 32768];
        block[..4].copy_from_slice(&[0x1a, 0x45, 0xdf, 0xa3]);
        for _ in 0..SIZE / (block.len() as u64) {
            socket.write_all(&block).await.unwrap();
            block[0] = 0;
        }
    });
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://{address}"))
        .send()
        .await
        .unwrap();
    let mut last = 0;
    let result = read_theme_body(response, &folder.0, "audio/webm", |bytes, total, _| {
        assert!(bytes >= last);
        assert_eq!(total, Some(SIZE));
        last = bytes;
    })
    .await
    .unwrap();
    server.await.unwrap();
    assert_eq!(last as u64, SIZE);
    assert_eq!(result.extension().unwrap(), "webm");
    assert_eq!(std::fs::metadata(&result).unwrap().len(), SIZE);
    assert_eq!(folder.0.read_dir().unwrap().count(), 1);
}

#[tokio::test]
async fn failed_or_stalled_transfer_removes_its_partial_file() {
    for stalled in [false, true] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let folder = Scratch::new(address.port());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            header(&mut socket, 8 * 1024).await;
            socket.write_all(b"OggS partial test").await.unwrap();
            if stalled {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .read_timeout(Duration::from_millis(400))
            .build()
            .unwrap();
        let response = client
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap();
        assert!(
            read_theme_body(response, &folder.0, "audio/ogg", |_, _, _| {})
                .await
                .is_err()
        );
        assert!(folder.empty());
        server.abort();
    }
}
#[tokio::test]
async fn cancelling_a_transfer_cleans_staging_without_publishing_a_track() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let folder = Scratch::new(address.port());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        header(&mut socket, 1_000_000).await;
        socket
            .write_all(b"OggS waiting for cancellation")
            .await
            .unwrap();
        std::future::pending::<()>().await;
    });
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://{address}"))
        .send()
        .await
        .unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let destination = folder.0.clone();
    let reader = tokio::spawn(async move {
        let mut tx = Some(tx);
        read_theme_body(response, &destination, "audio/ogg", |_, _, _| {
            if let Some(tx) = tx.take() {
                let _ = tx.send(());
            }
        })
        .await
    });
    rx.await.unwrap();
    reader.abort();
    assert!(reader.await.unwrap_err().is_cancelled());
    server.abort();
    assert!(folder.empty());
}
#[tokio::test]
async fn media_server_429_reports_youtube_rate_limit() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0; 2048];
        socket.read(&mut buf).await.unwrap();
        socket
            .write_all(
                b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
    });
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://{address}"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        super::check_response(&response).unwrap_err(),
        "YouTube is limiting requests. Try again in a minute."
    );
    server.await.unwrap();
}
