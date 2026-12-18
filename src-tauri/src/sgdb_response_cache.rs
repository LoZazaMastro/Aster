use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use reqwest::{RequestBuilder, StatusCode};
use serde_json::Value;
use sha2::{Digest, Sha256};

const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 512;
const HIT_TTL: Duration = Duration::from_secs(30 * 60);
const MISS_TTL: Duration = Duration::from_secs(5 * 60);

type Key = [u8; 32];
type Body = Result<Arc<[u8]>, StatusCode>;

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(Cache::default()));
// Duplicate reads share a lock. Fixed stripes let concurrent searches proceed without retaining
// one lock per title or filter combination for the life of Aster.
static IN_FLIGHT: LazyLock<[tokio::sync::Mutex<()>; 64]> =
    LazyLock::new(|| std::array::from_fn(|_| tokio::sync::Mutex::new(())));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error {
    Transport,
    InvalidJson,
    Status(StatusCode),
}

struct Entry {
    body: Body,
    expires: Instant,
    accessed: u64,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<Key, Entry>,
    bytes: usize,
    sequence: u64,
}

fn weight(body: &Body) -> usize { body.as_ref().map_or(0, |bytes| bytes.len()) }

impl Cache {
    fn remove(&mut self, key: &Key) {
        if let Some(entry) = self.entries.remove(key) { self.bytes -= weight(&entry.body); }
    }

    fn get(&mut self, key: &Key, at: Instant) -> Option<Body> {
        if self.entries.get(key)?.expires <= at {
            self.remove(key);
            return None;
        }
        self.sequence += 1;
        let entry = self.entries.get_mut(key)?;
        entry.accessed = self.sequence;
        Some(entry.body.clone())
    }

    fn put(&mut self, key: Key, body: Body, expires: Instant) {
        let bytes = weight(&body);
        if bytes > MAX_CACHE_BYTES { return; }
        self.remove(&key);
        while self.bytes + bytes > MAX_CACHE_BYTES || self.entries.len() >= MAX_ENTRIES {
            let Some(oldest) = self.entries.iter().min_by_key(|(_, entry)| entry.accessed).map(|(key, _)| *key) else { break; };
            self.remove(&oldest);
        }
        self.sequence += 1;
        self.bytes += bytes;
        self.entries.insert(key, Entry { body, expires, accessed: self.sequence });
    }
}

fn request_key(request: &reqwest::Request) -> Option<Key> {
    if *request.method() != reqwest::Method::GET { return None; }
    let auth = request.headers().get(reqwest::header::AUTHORIZATION)?;
    let mut digest = Sha256::new();
    digest.update(request.url().as_str().as_bytes());
    digest.update([0]);
    digest.update(auth.as_bytes());
    Some(digest.finalize().into())
}

fn cached(key: &Key) -> Option<Result<Value, Error>> {
    let body = CACHE.lock().unwrap_or_else(|error| error.into_inner()).get(key, Instant::now())?;
    Some(match body {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| Error::InvalidJson),
        Err(status) => Err(Error::Status(status)),
    })
}

fn store(key: Option<Key>, body: Body, ttl: Duration) {
    if let Some(key) = key {
        CACHE.lock().unwrap_or_else(|error| error.into_inner()).put(key, body, Instant::now() + ttl);
    }
}

pub(super) async fn read(request: RequestBuilder) -> Result<Value, Error> {
    let key = request.try_clone().and_then(|request| request.build().ok()).as_ref().and_then(request_key);
    let _pending = if let Some(key) = key.as_ref() {
        if let Some(hit) = cached(key) { return hit; }
        let pending = IN_FLIGHT[usize::from(key[0]) % IN_FLIGHT.len()].lock().await;
        if let Some(hit) = cached(key) { return hit; }
        Some(pending)
    } else { None };

    let response = super::send_art_read(request).await.map_err(|_| Error::Transport)?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND { store(key, Err(status), MISS_TTL); }
    if !status.is_success() { return Err(Error::Status(status)); }
    let bytes = response.bytes().await.map_err(|_| Error::Transport)?;
    let value = serde_json::from_slice::<Value>(&bytes).map_err(|_| Error::InvalidJson)?;
    if let Some(data) = value.get("data") {
        let ttl = if data.as_array().is_some_and(Vec::is_empty) { MISS_TTL } else { HIT_TTL };
        if bytes.len() <= MAX_CACHE_BYTES { store(key, Ok(bytes.as_ref().into()), ttl); }
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn byte_limit_evicts_the_oldest_access_and_expired_entries_are_misses() {
        let mut cache = Cache::default();
        let now = Instant::now();
        let bytes: Arc<[u8]> = vec![0; MAX_CACHE_BYTES / 2].into();
        cache.put([1; 32], Ok(bytes.clone()), now + HIT_TTL);
        cache.put([2; 32], Ok(bytes.clone()), now + HIT_TTL);
        assert!(cache.get(&[1; 32], now).is_some());
        cache.put([3; 32], Ok(bytes), now + MISS_TTL);
        assert!(cache.get(&[2; 32], now).is_none());
        assert!(cache.get(&[1; 32], now + MISS_TTL).is_some());
        assert!(cache.get(&[3; 32], now + MISS_TTL).is_none());
        assert_eq!(cache.bytes, MAX_CACHE_BYTES / 2);
    }

    #[test]
    fn request_keys_keep_accounts_and_gallery_filters_separate() {
        let http = reqwest::Client::new();
        let key = |token, filter| {
            request_key(&http.get("https://www.steamgriddb.com/api/v2/grids/game/1")
                .bearer_auth(token).query(&[("dimensions", filter)]).build().unwrap()).unwrap()
        };
        assert_eq!(key("a", "600x900"), key("a", "600x900"));
        assert_ne!(key("a", "600x900"), key("b", "600x900"));
        assert_ne!(key("a", "600x900"), key("a", "512x512"));
    }

    #[tokio::test]
    async fn concurrent_and_repeated_reads_hit_the_network_only_when_needed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let server_calls = calls.clone();
        let server = std::thread::spawn(move || {
            for mut connection in listener.incoming().take(6).map(Result::unwrap) {
                connection.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut stream = BufReader::new(&connection);
                let mut line = String::new();
                stream.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap().to_owned();
                while !line.is_empty() && line != "\r\n" { line.clear(); stream.read_line(&mut line).unwrap(); }
                server_calls.fetch_add(1, Ordering::SeqCst);
                let (status, body) = match path.as_str() {
                    "/missing" => ("404 Not Found", "{}"),
                    "/restricted" => ("403 Forbidden", "{}"),
                    _ => ("200 OK", r#"{"data":[{"id":42}]}"#),
                };
                write!(connection, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let http = reqwest::Client::builder().timeout(Duration::from_secs(3)).build().unwrap();
        let request = |path, key| http.get(format!("{base}/{path}")).bearer_auth(key);
        for _ in 0..3 {
            let results = futures::future::join_all((0..6).map(|_| read(request("gallery", "first")))).await;
            assert!(results.into_iter().all(|result| result.unwrap()["data"][0]["id"] == 42));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        for _ in 0..3 {
            assert_eq!(read(request("missing", "first")).await, Err(Error::Status(StatusCode::NOT_FOUND)));
            assert_eq!(read(request("restricted", "first")).await, Err(Error::Status(StatusCode::FORBIDDEN)));
        }
        assert!(read(request("gallery", "second")).await.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 6);
        server.join().unwrap();
    }
}
