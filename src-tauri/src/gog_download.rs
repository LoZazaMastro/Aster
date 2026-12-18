//! GOG downloads, natively: fetches a build's chunks from GOG's CDN with parallel workers,
//! verifies each one (MD5 before and after inflating), and assembles the game files in the
//! install folder, checking every finished file's MD5 too. Finished files are journaled, so a
//! stopped install resumes where it was. Secure links (the signed CDN addresses, one per product)
//! come from the caller and are asked for again when they expire.
//! Only reqwest, tokio and the file system: no app state, so it is tested on its own.
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    io::{Read, Write},
    path::{Path, PathBuf},
    pin::Pin,
    sync::{atomic::{AtomicBool, Ordering}, Arc},
    time::{Duration, Instant},
};

use futures::StreamExt;
use reqwest::Client;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::gog_manifest::{self as manifest, Chunk, DepotManifest, Endpoint, Item, Kind, Md5};

const WORKERS: usize = 8;
const LINK_LIFETIME: Duration = Duration::from_secs(20 * 60);
pub const JOURNAL: &str = ".aster-resume";
const WRITE_ERROR: &str = "Couldn't write the game files";
const NETWORK_ERROR: &str = "GOG's download servers didn't answer. Check the connection and try again.";

/// Asks GOG for a product's secure link (the JSON `secure_link` answers).
pub type SecureLink<'a> = Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + 'a>> + Send + Sync + 'a>;

/// One depot to install: whose it is (its product) and what it holds.
pub struct Depot { pub product: String, pub files: DepotManifest }

/// Bytes fetched and to fetch, for the progress the player sees.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress { pub downloaded: u64, pub total: u64 }

impl Progress {
    pub fn percent(&self) -> f32 { if self.total == 0 { 0.0 } else { (self.downloaded as f64 / self.total as f64 * 100.0) as f32 } }
}

struct Links<'a> { ask: SecureLink<'a>, scheme: &'static str, cache: tokio::sync::Mutex<HashMap<String, (Instant, Vec<Endpoint>)>> }

impl Links<'_> {
    async fn get(&self, product: &str, fresh: bool) -> Result<Vec<Endpoint>, String> {
        let mut cache = self.cache.lock().await;
        if !fresh {
            if let Some((_, list)) = cache.get(product).filter(|(at, _)| at.elapsed() < LINK_LIFETIME) { return Ok(list.clone()); }
        }
        let list = manifest::endpoints_with(&(self.ask)(product.to_owned()).await?, self.scheme);
        if list.is_empty() { return Err(NETWORK_ERROR.into()); }
        cache.insert(product.to_owned(), (Instant::now(), list.clone()));
        Ok(list)
    }
}

async fn fetch_chunk(http: &Client, links: &Links<'_>, product: &str, chunk: Chunk) -> Result<Vec<u8>, String> {
    let path = manifest::galaxy_path(&chunk.compressed_md5).ok_or("GOG download failed verification")?;
    let mut last = NETWORK_ERROR.to_owned();
    let mut fresh = false;
    for attempt in 0..5u64 {
        if attempt > 0 { tokio::time::sleep(Duration::from_millis(700 * attempt)).await; }
        let endpoints = match links.get(product, fresh).await { Ok(list) => list, Err(error) => { last = error; continue; } };
        fresh = false;
        for endpoint in &endpoints {
            let Ok(response) = http.get(endpoint.url(&path)).timeout(Duration::from_secs(120)).send().await else { continue };
            match response.status().as_u16() {
                200..=299 => {}
                401 | 403 | 410 => { fresh = true; continue; }
                status => { last = format!("{NETWORK_ERROR} (HTTP {status})"); continue; }
            }
            if response.content_length().is_some_and(|n| n != chunk.compressed_size) { last = "GOG download failed verification".into(); continue; }
            let Ok(raw) = response.bytes().await else { continue };
            let wanted = chunk.clone();
            match tokio::task::spawn_blocking(move || manifest::decode_chunk(&raw, &wanted)).await {
                Ok(Ok(data)) => return Ok(data),
                Ok(Err(error)) => last = error.to_string(),
                Err(_) => last = WRITE_ERROR.into(),
            }
        }
    }
    Err(last)
}

fn target(dir: &Path, item: &Item) -> PathBuf { item.path.iter().fold(dir.to_owned(), |p, part| p.join(part)) }

fn read_journal(dir: &Path) -> HashSet<String> {
    std::fs::read_to_string(dir.join(JOURNAL)).map(|t| t.lines().map(str::to_owned).collect()).unwrap_or_default()
}

/// What the install writes, in order: (depot index, item index). Support files (for GOG's own
/// installer) and links are left out; files a previous attempt finished are skipped.
fn verified_journal_hash(path: &Path, expected: &str, cancel: &AtomicBool) -> Result<bool, String> {
    let Ok(mut file) = std::fs::File::open(path) else { return Ok(false); };
    let mut buffer = vec![0; 256 * 1024];
    let mut hash = Sha256::new();
    loop {
        if cancel.load(Ordering::Acquire) { return Err("canceled".into()); }
        let Ok(count) = file.read(&mut buffer) else { return Ok(false); };
        if count == 0 { break; }
        hash.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hash.finalize()) == expected)
}

fn plan(depots: &[Depot], dir: &Path, finished: &HashSet<String>, cancel: &AtomicBool) -> Result<Vec<(usize, usize)>, String> {
    let mut out = Vec::new();
    for (d, depot) in depots.iter().enumerate() {
        for (i, item) in depot.files.items.iter().enumerate() {
            if item.kind != Kind::File || item.support { continue; }
            if cancel.load(Ordering::Acquire) { return Err("canceled".into()); }
            let path = target(dir, item);
            let mut done = finished.contains(&item.name())
                && std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == item.size());
            if let Some(expected) = &item.sha256 {
                done = done && verified_journal_hash(&path, expected, cancel)?;
            }
            if !done { out.push((d, i)); }
        }
    }
    Ok(out)
}

async fn wait_cancel(cancel: &AtomicBool) { while !cancel.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(150)).await; } }

/// Installs `depots` into `dir`. `report` is called as work advances.
pub async fn install(http: &Client, depots: &[Depot], secure_link: SecureLink<'_>, dir: &Path, cancel: &AtomicBool,
    report: &mut (dyn FnMut(Progress) + Send)) -> Result<(), String> {
    install_with(http, depots, Links { ask: secure_link, scheme: "https://", cache: Default::default() }, dir, cancel, report).await
}

async fn install_with(http: &Client, depots: &[Depot], links: Links<'_>, dir: &Path, cancel: &AtomicBool,
    report: &mut (dyn FnMut(Progress) + Send)) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|_| WRITE_ERROR)?;
    for depot in depots {
        for item in depot.files.items.iter().filter(|i| i.kind == Kind::Directory) {
            std::fs::create_dir_all(target(dir, item)).map_err(|_| WRITE_ERROR)?;
        }
    }
    let todo = plan(depots, dir, &read_journal(dir), cancel)?;
    // Small files that only live in their depot's container need that container first.
    let containers: Vec<usize> = (0..depots.len()).filter(|d| {
        todo.iter().any(|(x, i)| x == d && depots[*x].files.items[*i].chunks.is_empty() && depots[*x].files.items[*i].sfc.is_some())
    }).collect();
    let mut progress = Progress {
        downloaded: 0,
        total: todo.iter().map(|(d, i)| depots[*d].files.items[*i].compressed_size()).sum::<u64>()
            + containers.iter().flat_map(|d| &depots[*d].files.small_files).map(|c| c.compressed_size).sum::<u64>(),
    };
    report(progress);
    let mut small: HashMap<usize, Vec<u8>> = HashMap::new();
    for &d in &containers {
        let mut data = Vec::new();
        for chunk in &depots[d].files.small_files {
            if cancel.load(Ordering::Acquire) { return Err("canceled".into()); }
            let bytes = tokio::select! {
                result = fetch_chunk(http, &links, &depots[d].product, chunk.clone()) => result?,
                _ = wait_cancel(cancel) => return Err("canceled".into()),
            };
            data.extend(bytes);
            progress.downloaded += chunk.compressed_size;
            report(progress);
        }
        small.insert(d, data);
    }

    let wanted: Vec<(String, Chunk)> = todo.iter()
        .flat_map(|(d, i)| depots[*d].files.items[*i].chunks.iter().map(|c| (depots[*d].product.clone(), c.clone())))
        .collect();
    let links = &links;
    let chunks = futures::stream::iter(wanted.into_iter().map(|(product, chunk)| async move {
        let size = chunk.compressed_size;
        fetch_chunk(http, links, &product, chunk).await.map(|data| (size, data))
    })).buffered(WORKERS);
    futures::pin_mut!(chunks);
    let mut journal = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(JOURNAL)).map_err(|_| WRITE_ERROR)?;
    let mut last_report = Instant::now();

    for &(d, i) in &todo {
        let item = &depots[d].files.items[i];
        let path = target(dir, item);
        if let Some(parent) = path.parent() { std::fs::create_dir_all(parent).map_err(|_| WRITE_ERROR)?; }
        let mut out = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&path).map_err(|_| WRITE_ERROR)?);
        let mut hasher = Md5::new();
        let mut sha256 = item.sha256.as_ref().map(|_| Sha256::new());
        if item.chunks.is_empty() {
            if let Some((offset, size)) = item.sfc {
                let data = small.get(&d).and_then(|c| c.get(offset as usize..(offset + size) as usize)).ok_or("GOG download failed verification")?;
                hasher.update(data);
                if let Some(hash) = &mut sha256 { hash.update(data); }
                out.write_all(data).map_err(|_| WRITE_ERROR)?;
            }
        }
        for _ in &item.chunks {
            if cancel.load(Ordering::Acquire) { return Err("canceled".into()); }
            let next = tokio::select! {
                next = chunks.next() => next,
                _ = wait_cancel(cancel) => return Err("canceled".into()),
            };
            let (size, data) = next.ok_or(WRITE_ERROR)??;
            hasher.update(&data);
            if let Some(hash) = &mut sha256 { hash.update(&data); }
            out.write_all(&data).map_err(|_| WRITE_ERROR)?;
            progress.downloaded += size;
            if last_report.elapsed() >= Duration::from_millis(250) { report(progress); last_report = Instant::now(); }
        }
        out.flush().map_err(|_| WRITE_ERROR)?;
        drop(out);
        let sha256_changed = sha256.zip(item.sha256.as_ref())
            .is_some_and(|(hash, expected)| format!("{:x}", hash.finalize()) != *expected);
        if sha256_changed || item.md5.as_deref().is_some_and(|md5| hasher.hex() != md5) {
            return Err(format!("GOG download failed verification ({})", item.name()));
        }
        writeln!(journal, "{}", item.name()).map_err(|_| WRITE_ERROR)?;
    }
    report(progress);
    drop(journal);
    let _ = std::fs::remove_file(dir.join(JOURNAL));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gog_manifest::tests::chunk;
    use serde_json::json;

    /// Serves chunks from a local HTTP server (answering 403 until the link is renewed once) and
    /// installs a depot made of a two-chunk file, a one-chunk file, a container-only small file,
    /// a folder and a support file; then checks resume, a corrupt chunk and cancel.
    #[tokio::test]
    async fn installs_verifies_resumes_and_cancels() {
        use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};
        let part1: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
        let part2 = b"tail of the big file".to_vec();
        let whole: Vec<u8> = part1.iter().chain(&part2).copied().collect();
        let (c1, r1) = chunk(&part1);
        let (c2, r2) = chunk(&part2);
        let (c3, r3) = chunk(b"{\"playTasks\":[]}");
        let container = b"abcdefgh".to_vec();
        let (c4, r4) = chunk(&container);
        let (c5, r5) = chunk(b"never downloaded");
        let mut served: HashMap<String, Vec<u8>> = HashMap::new();
        for (c, raw) in [(&c1, r1), (&c2, r2), (&c3, r3), (&c4, r4), (&c5, r5)] {
            served.insert(format!("/store/{}", manifest::galaxy_path(c["compressedMd5"].as_str().unwrap()).unwrap()), raw);
        }
        let corrupt = Arc::new(AtomicBool::new(false));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (files, bad) = (Arc::new(served), corrupt.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { break };
                let (files, bad) = (files.clone(), bad.clone());
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).to_string();
                    let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    let (status, mut body) = if path.starts_with("/expired/") { ("403 Forbidden", Vec::new()) }
                        else { files.get(&path).map(|b| ("200 OK", b.clone())).unwrap_or(("404 Not Found", Vec::new())) };
                    if bad.load(Ordering::Relaxed) && !body.is_empty() { body[0] ^= 0xff; }
                    let head = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });
        let base = format!("http://{addr}");
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = asked.clone();
        // The first link has expired; the second works (the CDN answers 403 to the first).
        let link: SecureLink<'_> = Arc::new(move |_product| {
            let n = counter.fetch_add(1, Ordering::SeqCst);
            let base = base.clone();
            Box::pin(async move { Ok(json!({"urls":[{"url_format":"{base_url}{path}","parameters":{"base_url": base, "path": if n == 0 { "/expired" } else { "/store" }}}]})) })
        });
        let depot = || Depot { product: "1".into(), files: manifest::parse_depot(&json!({"depot":{"items":[
            {"type":"DepotFile","path":"bin\\Game.exe","md5":manifest::md5_hex(&whole),
                "sha256":format!("{:x}", Sha256::digest(&whole)),"chunks":[c1.clone(), c2.clone()]},
            {"type":"DepotFile","path":"goggame-1.info","chunks":[c3.clone()]},
            {"type":"DepotFile","path":"tiny.txt","chunks":[],"sfcRef":{"offset":2,"size":3}},
            {"type":"DepotFile","path":"setup.exe","flags":["support"],"chunks":[c5.clone()]},
            {"type":"DepotDirectory","path":"saves"}],
            "smallFilesContainer":{"chunks":[c4.clone()]}}})).unwrap() };
        let http = Client::new();
        let dir = std::env::temp_dir().join(format!("aster-gog-{}-{}", std::process::id(), Instant::now().elapsed().as_nanos()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut seen = Vec::new();
        let cancel = AtomicBool::new(false);
        let result = install_local(&http, &[depot()], link.clone(), &dir, &cancel, &mut |p| seen.push(p)).await;
        result.unwrap();
        assert_eq!(std::fs::read(dir.join("bin").join("Game.exe")).unwrap(), whole);
        assert_eq!(std::fs::read(dir.join("tiny.txt")).unwrap(), b"cde");
        assert!(dir.join("saves").is_dir() && !dir.join("setup.exe").exists() && !dir.join(JOURNAL).exists());
        let last = *seen.last().unwrap();
        assert_eq!(last.downloaded, last.total);
        assert!(asked.load(Ordering::SeqCst) >= 2, "an expired link is asked for again");

        // Resume: finished files are kept and nothing is fetched again.
        std::fs::write(dir.join(JOURNAL), "bin/Game.exe\ngoggame-1.info\ntiny.txt\n").unwrap();
        corrupt.store(true, Ordering::Relaxed);
        let mut seen = Vec::new();
        install_local(&http, &[depot()], link.clone(), &dir, &cancel, &mut |p| seen.push(p)).await.unwrap();
        assert_eq!(seen.last().unwrap().total, 0);

        // A runtime in the journal with the right length but wrong SHA-256 must be fetched again.
        let executable = dir.join("bin").join("Game.exe");
        std::fs::write(&executable, vec![0; whole.len()]).unwrap();
        std::fs::write(dir.join(JOURNAL), "bin/Game.exe\ngoggame-1.info\ntiny.txt\n").unwrap();
        corrupt.store(false, Ordering::Relaxed);
        install_local(&http, &[depot()], link.clone(), &dir, &cancel, &mut |_| {}).await.unwrap();
        assert_eq!(std::fs::read(&executable).unwrap(), whole);
        corrupt.store(true, Ordering::Relaxed);

        // A corrupt chunk fails verification; a canceled install stops.
        std::fs::remove_file(dir.join("goggame-1.info")).unwrap();
        let error = install_local(&http, &[depot()], link.clone(), &dir, &cancel, &mut |_| {}).await.unwrap_err();
        assert!(error.contains("verification"), "{error}");
        corrupt.store(false, Ordering::Relaxed);
        cancel.store(true, Ordering::Release);
        std::fs::remove_file(dir.join("bin").join("Game.exe")).unwrap();
        assert_eq!(install_local(&http, &[depot()], link, &dir, &cancel, &mut |_| {}).await.unwrap_err(), "canceled");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// `install` against the local test server, which speaks plain http.
    async fn install_local(http: &Client, depots: &[Depot], link: SecureLink<'_>, dir: &Path, cancel: &AtomicBool,
        report: &mut (dyn FnMut(Progress) + Send)) -> Result<(), String> {
        install_with(http, depots, Links { ask: link, scheme: "http://", cache: Default::default() }, dir, cancel, report).await
    }
}
