//! GOG downloads, natively: fetches a build's chunks from GOG's CDN with parallel workers,
//! verifies each one (MD5 before and after inflating), and assembles the game files in the
//! install folder, checking every finished file's MD5 too. Finished files are journaled, so a
//! stopped install resumes where it was. Secure links (the signed CDN addresses, one per product)
//! come from the caller and are asked for again when they expire.
//! Only reqwest, tokio and the file system: no app state, so it is tested on its own.
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{atomic::{AtomicBool, Ordering}, Arc},
    time::{Duration, Instant},
};

use futures::StreamExt;
use reqwest::Client;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::failure::{Code, Failure};
use crate::gog_manifest::{self as manifest, Chunk, DepotManifest, Endpoint, Item, Kind, Md5};

const WORKERS: usize = 8;
const LINK_LIFETIME: Duration = Duration::from_secs(20 * 60);
pub const JOURNAL: &str = ".aster-resume";
const WRITE_ERROR: Failure = Failure::fixed(Code::GogWriteFailed, "Couldn't write the game files");
pub(crate) const NETWORK_ERROR: &str = "GOG's download servers didn't answer. Check the connection and try again.";
const VERIFICATION: Failure = Failure::fixed(Code::GogVerificationFailed, "GOG download failed verification");

/// The CDN didn't answer, or answered with `status`: the message names the status as before.
pub(crate) fn network_error(status: Option<u16>) -> Failure {
    match status {
        None => Failure::fixed(Code::GogNetwork, NETWORK_ERROR),
        Some(code) => Failure::new(Code::GogNetwork, format!("{NETWORK_ERROR} (HTTP {code})")).with_http(code),
    }
}

/// Asks GOG for a product's secure link (the JSON `secure_link` answers).
pub type SecureLink<'a> = Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<Value, Failure>> + Send + 'a>> + Send + Sync + 'a>;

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
    async fn get(&self, product: &str, fresh: bool) -> Result<Vec<Endpoint>, Failure> {
        let mut cache = self.cache.lock().await;
        if !fresh {
            if let Some((_, list)) = cache.get(product).filter(|(at, _)| at.elapsed() < LINK_LIFETIME) { return Ok(list.clone()); }
        }
        let list = manifest::endpoints_with(&(self.ask)(product.to_owned()).await?, self.scheme);
        if list.is_empty() { return Err(network_error(None)); }
        cache.insert(product.to_owned(), (Instant::now(), list.clone()));
        Ok(list)
    }
}

async fn fetch_chunk(http: &Client, links: &Links<'_>, product: &str, chunk: Chunk) -> Result<Vec<u8>, Failure> {
    let path = manifest::galaxy_path(&chunk.compressed_md5).ok_or(VERIFICATION)?;
    let mut last = network_error(None);
    let mut fresh = false;
    for attempt in 0..5u64 {
        if attempt > 0 { crate::install::retry_wait(Duration::from_millis(700 * attempt)).await; }
        let endpoints = match links.get(product, fresh).await { Ok(list) => list, Err(error) => { last = error; continue; } };
        fresh = false;
        for endpoint in &endpoints {
            let Ok(response) = http.get(endpoint.url(&path)).timeout(Duration::from_secs(120)).send().await else { continue };
            match response.status().as_u16() {
                200..=299 => {}
                401 | 403 | 410 => { fresh = true; continue; }
                status => { last = network_error(Some(status)); continue; }
            }
            if response.content_length().is_some_and(|n| n != chunk.compressed_size) { last = VERIFICATION; continue; }
            let Ok(raw) = response.bytes().await else { continue };
            let wanted = chunk.clone();
            match tokio::task::spawn_blocking(move || manifest::decode_chunk(&raw, &wanted)).await {
                Ok(Ok(data)) => return Ok(data),
                Ok(Err(manifest::Error::Corrupt)) => last = VERIFICATION,
                Ok(Err(error)) => last = error.to_string().into(),
                Err(_) => last = WRITE_ERROR,
            }
        }
    }
    Err(last)
}

fn target(dir: &Path, item: &Item) -> PathBuf { item.path.iter().fold(dir.to_owned(), |p, part| p.join(part)) }

fn read_journal(dir: &Path) -> HashSet<String> {
    std::fs::read_to_string(dir.join(JOURNAL)).map(|t| t.lines().map(str::to_owned).collect()).unwrap_or_default()
}

/// Lists finished files in the journal again, for a download that ended whole but can't be
/// registered yet: the next try checks them against the manifest instead of fetching them.
pub fn remember_finished(dir: &Path, names: &[String]) {
    let journal: String = names.iter().map(|name| format!("{name}\n")).collect();
    let _ = std::fs::write(dir.join(JOURNAL), journal);
}

/// Opens `path` for a file about to be written whole. Whatever has that name goes first: it
/// may be a second name for a file of the installed game (an update's stage is seeded with hard
/// links), and writing into it would change the installed copy too.
fn create_fresh(path: &Path) -> std::io::Result<std::fs::File> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    std::fs::File::create(path)
}

/// Use the whole-file digest when available, otherwise verify each chunk.
/// A small container entry without a digest must be read from its depot again.
async fn verified_journal_file(path: &Path, item: &Item, cancel: &AtomicBool, buffer: &mut [u8]) -> Result<bool, Failure> {
    use tokio::io::AsyncReadExt;
    let Ok(meta) = tokio::fs::symlink_metadata(path).await else { return Ok(false) };
    if !meta.is_file() || meta.len() != item.size() { return Ok(false); }
    let Ok(mut file) = tokio::fs::File::open(path).await else { return Ok(false) };
    let mut sha = item.sha256.as_ref().map(|_| Sha256::new());
    let chunks = sha.is_none() && item.md5.is_none();
    if chunks && item.chunks.is_empty() { return Ok(meta.len() == 0); }
    let count = if chunks { item.chunks.len() } else { 1 };
    for i in 0..count {
        let mut left = if chunks { item.chunks[i].size } else { meta.len() };
        let mut md5 = Md5::new();
        while left > 0 {
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            let n = left.min(buffer.len() as u64) as usize;
            if file.read_exact(&mut buffer[..n]).await.is_err() { return Ok(false); }
            if let Some(hash) = &mut sha { hash.update(&buffer[..n]); }
            if sha.is_none() || item.md5.is_some() { md5.update(&buffer[..n]); }
            left -= n as u64;
        }
        let expected = if chunks { Some(&item.chunks[i].md5) } else { item.md5.as_ref() };
        if expected.is_some_and(|s| md5.hex() != *s) { return Ok(false); }
    }
    Ok(sha.zip(item.sha256.as_ref()).is_none_or(|(hash, expected)| format!("{:x}", hash.finalize()) == *expected))
}

/// What the install writes, in order: (depot index, item index).
async fn plan(depots: &[Depot], dir: &Path, finished: &HashSet<String>, cancel: &AtomicBool) -> Result<Vec<(usize, usize)>, Failure> {
    let mut out = Vec::new();
    let mut buffer = Vec::new();
    for (d, depot) in depots.iter().enumerate() {
        for (i, item) in depot.files.items.iter().enumerate() {
            if item.kind != Kind::File || item.support { continue; }
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            // Journals written from an inventory name files in lower case.
            if finished.contains(&item.name()) || finished.contains(&item.name().to_lowercase()) {
                if buffer.is_empty() { buffer.resize(256 * 1024, 0); }
                if verified_journal_file(&target(dir, item), item, cancel, &mut buffer).await? { continue; }
            }
            out.push((d, i));
        }
    }
    Ok(out)
}

async fn wait_cancel(cancel: &AtomicBool) { while !cancel.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(150)).await; } }

/// What a download still has to write, once the files its folder already holds are checked.
pub struct Planned(Vec<(usize, usize)>);

/// Checks what `dir` already has (a resumed download, or an update's stage seeded from the
/// installed copy) against `depots`, and removes every journaled file that is not theirs: it
/// would be written again anyway, and gone it no longer counts as room the download already has.
pub async fn check_existing(depots: &[Depot], dir: &Path, cancel: &AtomicBool) -> Result<Planned, Failure> {
    let journal = read_journal(dir);
    let todo = plan(depots, dir, &journal, cancel).await?;
    for &(d, i) in &todo {
        let item = &depots[d].files.items[i];
        if journal.contains(&item.name()) || journal.contains(&item.name().to_lowercase()) {
            let _ = std::fs::remove_file(target(dir, item));
        }
    }
    Ok(Planned(todo))
}

/// Where the installed copy holds a chunk's data: file, offset, length.
type Held = HashMap<String, (PathBuf, u64, u64)>;

fn read_at(path: &Path, at: u64, size: u64) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    if !std::fs::symlink_metadata(path).ok()?.is_file() { return None; }
    let mut input = std::fs::File::open(path).ok()?;
    input.seek(SeekFrom::Start(at)).ok()?;
    let mut data = vec![0; usize::try_from(size).ok()?];
    input.read_exact(&mut data).ok()?;
    Some(data)
}

/// GOG cuts every file into chunks named by the MD5 of their data, and a file that changes
/// between builds usually keeps most of them where they were. For each file still to write,
/// the installed copy's file of the same name is read at each chunk's place: what hashes to
/// the chunk's MD5 is taken from the disk instead of the CDN (gogdl patches updates from the
/// installed files the same way). Nothing is trusted but the hash.
fn held_chunks(depots: &[Depot], todo: &[(usize, usize)], installed: Option<&Path>, cancel: &AtomicBool) -> Result<Held, Failure> {
    let mut held = Held::new();
    let Some(installed) = installed else { return Ok(held) };
    for &(d, i) in todo {
        let item = &depots[d].files.items[i];
        let path = target(installed, item);
        let Ok(length) = std::fs::symlink_metadata(&path).map(|info| if info.is_file() { info.len() } else { 0 }) else { continue };
        let mut at = 0u64;
        for chunk in &item.chunks {
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            let start = at;
            at += chunk.size;
            if at > length { break; }
            if held.contains_key(&chunk.md5) { continue; }
            if read_at(&path, start, chunk.size).is_some_and(|data| manifest::md5_hex(&data) == chunk.md5) {
                held.insert(chunk.md5.clone(), (path.clone(), start, chunk.size));
            }
        }
    }
    Ok(held)
}

fn read_held(held: &Held, chunk: &Chunk) -> Option<Vec<u8>> {
    let (path, at, size) = held.get(&chunk.md5)?;
    if *size != chunk.size { return None; }
    read_at(path, *at, *size).filter(|data| manifest::md5_hex(data) == chunk.md5)
}
/// Installs `depots` into `dir`. `report` is called as work advances.
pub async fn install(http: &Client, depots: &[Depot], secure_link: SecureLink<'_>, dir: &Path, cancel: &AtomicBool,
    report: &mut (dyn FnMut(Progress) + Send)) -> Result<(), Failure> {
    install_checked(http, depots, secure_link, dir, None, None, cancel, report).await
}

/// The same, after `check_existing`, and for an update with the installed build to take
/// unchanged chunks from: the folder of the installed copy.
#[allow(clippy::too_many_arguments)]
pub async fn install_checked(http: &Client, depots: &[Depot], secure_link: SecureLink<'_>, dir: &Path, planned: Option<Planned>,
    installed: Option<&Path>, cancel: &AtomicBool, report: &mut (dyn FnMut(Progress) + Send)) -> Result<(), Failure> {
    let links = Links { ask: secure_link, scheme: "https://", cache: Default::default() };
    install_with(http, depots, links, dir, planned, installed, cancel, report).await
}

#[allow(clippy::too_many_arguments)]
async fn install_with(http: &Client, depots: &[Depot], links: Links<'_>, dir: &Path, planned: Option<Planned>,
    installed: Option<&Path>, cancel: &AtomicBool, report: &mut (dyn FnMut(Progress) + Send)) -> Result<(), Failure> {
    std::fs::create_dir_all(dir).map_err(|_| WRITE_ERROR)?;
    for depot in depots {
        for item in depot.files.items.iter().filter(|i| i.kind == Kind::Directory) {
            std::fs::create_dir_all(target(dir, item)).map_err(|_| WRITE_ERROR)?;
        }
    }
    let todo = match planned {
        Some(Planned(todo)) => todo,
        None => plan(depots, dir, &read_journal(dir), cancel).await?,
    };
    let held = held_chunks(depots, &todo, installed, cancel)?;
    // Small files that only live in their depot's container need that container first.
    let containers: Vec<usize> = (0..depots.len()).filter(|d| {
        todo.iter().any(|(x, i)| x == d && depots[*x].files.items[*i].chunks.is_empty() && depots[*x].files.items[*i].sfc.is_some())
    }).collect();
    let mut progress = Progress {
        downloaded: 0,
        total: todo.iter().flat_map(|(d, i)| &depots[*d].files.items[*i].chunks)
            .filter(|chunk| !held.contains_key(&chunk.md5)).map(|chunk| chunk.compressed_size).sum::<u64>()
            + containers.iter().flat_map(|d| &depots[*d].files.small_files).map(|c| c.compressed_size).sum::<u64>(),
    };
    report(progress);
    let mut small: HashMap<usize, Vec<u8>> = HashMap::new();
    for &d in &containers {
        let mut data = Vec::new();
        for chunk in &depots[d].files.small_files {
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            let bytes = tokio::select! {
                result = fetch_chunk(http, &links, &depots[d].product, chunk.clone()) => result?,
                _ = wait_cancel(cancel) => return Err(Failure::canceled()),
            };
            data.extend(bytes);
            progress.downloaded += chunk.compressed_size;
            report(progress);
        }
        small.insert(d, data);
    }

    let wanted: Vec<(String, Chunk)> = todo.iter()
        .flat_map(|(d, i)| depots[*d].files.items[*i].chunks.iter().map(|c| (depots[*d].product.clone(), c.clone())))
        .filter(|(_, chunk)| !held.contains_key(&chunk.md5))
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
        let mut out = std::io::BufWriter::with_capacity(1 << 20, create_fresh(&path).map_err(|_| WRITE_ERROR)?);
        let mut hasher = Md5::new();
        let mut sha256 = item.sha256.as_ref().map(|_| Sha256::new());
        if item.chunks.is_empty() {
            if let Some((offset, size)) = item.sfc {
                let data = small.get(&d).and_then(|c| c.get(offset as usize..(offset + size) as usize)).ok_or(VERIFICATION)?;
                hasher.update(data);
                if let Some(hash) = &mut sha256 { hash.update(data); }
                out.write_all(data).map_err(|_| WRITE_ERROR)?;
            }
        }
        for chunk in &item.chunks {
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            let (size, data) = if held.contains_key(&chunk.md5) {
                match read_held(&held, chunk) {
                    Some(data) => (0, data),
                    // The installed file changed on this PC or is gone: this one chunk is fetched.
                    None => tokio::select! {
                        result = fetch_chunk(http, links, &depots[d].product, chunk.clone()) => (0, result?),
                        _ = wait_cancel(cancel) => return Err(Failure::canceled()),
                    },
                }
            } else {
                let next = tokio::select! {
                    next = chunks.next() => next,
                    _ = wait_cancel(cancel) => return Err(Failure::canceled()),
                };
                next.ok_or(WRITE_ERROR)??
            };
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
            return Err(Failure::new(Code::GogVerificationFailed, format!("GOG download failed verification ({})", item.name())));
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
            {"type":"DepotFile","path":"tiny.txt","md5":manifest::md5_hex(b"cde"),"chunks":[],"sfcRef":{"offset":2,"size":3}},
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

        // Same length, different contents. No path outside the selected depot is planned.
        let info = dir.join("goggame-1.info");
        let mut changed = std::fs::read(&info).unwrap();
        changed[0] ^= 1;
        std::fs::write(&info, changed).unwrap();
        let mut selected = depot();
        let names = HashSet::from(["bin/Game.exe", "goggame-1.info", "tiny.txt", "../other"].map(str::to_owned));
        assert_eq!(plan(std::slice::from_ref(&selected), &dir, &names, &cancel).await.unwrap(), vec![(0, 1)]);
        selected.files.items[2].md5 = None;
        assert_eq!(plan(std::slice::from_ref(&selected), &dir, &names, &cancel).await.unwrap(), vec![(0, 1), (0, 2)]);
        std::fs::write(dir.join("tiny.txt"), b"bad").unwrap();
        assert_eq!(plan(&[depot()], &dir, &names, &cancel).await.unwrap(), vec![(0, 1), (0, 2)]);

        // A runtime in the journal with the right length but wrong SHA-256 must be fetched again.
        let executable = dir.join("bin").join("Game.exe");
        std::fs::write(&executable, vec![0; whole.len()]).unwrap();
        std::fs::write(dir.join(JOURNAL), "bin/Game.exe\ngoggame-1.info\ntiny.txt\n").unwrap();
        corrupt.store(false, Ordering::Relaxed);
        install_local(&http, &[depot()], link.clone(), &dir, &cancel, &mut |_| {}).await.unwrap();
        assert_eq!(std::fs::read(&executable).unwrap(), whole);
        corrupt.store(true, Ordering::Relaxed);

        // An update takes the chunks the installed copy still has from its files: with the
        // server answering rubbish, the new copy is complete all the same.
        let chunked = || { let mut depot = depot(); depot.files.items.retain(|item| item.sfc.is_none()); depot.files.small_files.clear(); depot };
        let local = |depots: Vec<Depot>, stage: PathBuf, installed: PathBuf, link: SecureLink<'static>| {
            let http = http.clone();
            async move {
                let mut seen = Vec::new();
                let links = Links { ask: link, scheme: "http://", cache: Default::default() };
                let stop = AtomicBool::new(false);
                install_with(&http, &depots, links, &stage, None, Some(&installed), &stop, &mut |p| seen.push(p)).await.map(|_| seen)
            }
        };
        let stage = dir.with_extension("stage");
        let _ = std::fs::remove_dir_all(&stage);
        let seen = local(vec![chunked()], stage.clone(), dir.clone(), link.clone()).await.unwrap();
        assert_eq!(seen.last().unwrap().total, 0);
        assert_eq!(std::fs::read(stage.join("bin").join("Game.exe")).unwrap(), whole);
        // A chunk the installed file no longer has is the only one fetched, and the installed
        // copy is left as it was.
        corrupt.store(false, Ordering::Relaxed);
        let mut edited = whole.clone();
        *edited.last_mut().unwrap() ^= 1;
        std::fs::write(&executable, &edited).unwrap();
        std::fs::remove_dir_all(&stage).unwrap();
        let seen = local(vec![chunked()], stage.clone(), dir.clone(), link.clone()).await.unwrap();
        assert_eq!(seen.last().unwrap().total, c2["compressedSize"].as_u64().unwrap());
        assert_eq!(std::fs::read(stage.join("bin").join("Game.exe")).unwrap(), whole);
        assert_eq!(std::fs::read(&executable).unwrap(), edited);
        // A journaled file that isn't this build's leaves the folder before the space count.
        std::fs::write(stage.join("bin").join("Game.exe"), &edited).unwrap();
        std::fs::write(stage.join(JOURNAL), "bin/game.exe\ngoggame-1.info\n").unwrap();
        let Planned(todo) = check_existing(&[chunked()], &stage, &cancel).await.unwrap();
        assert_eq!(todo, vec![(0, 0)]);
        assert!(!stage.join("bin").join("Game.exe").exists() && stage.join("goggame-1.info").is_file());
        std::fs::remove_dir_all(&stage).unwrap();
        std::fs::write(&executable, &whole).unwrap();
        corrupt.store(true, Ordering::Relaxed);

        // A corrupt chunk fails verification; a canceled install stops.
        std::fs::remove_file(dir.join("goggame-1.info")).unwrap();
        let error = install_local(&http, &[depot()], link.clone(), &dir, &cancel, &mut |_| {}).await.unwrap_err();
        assert!(error.message().contains("verification"), "{error}");
        corrupt.store(false, Ordering::Relaxed);
        cancel.store(true, Ordering::Release);
        std::fs::remove_file(dir.join("bin").join("Game.exe")).unwrap();
        assert_eq!(install_local(&http, &[depot()], link, &dir, &cancel, &mut |_| {}).await.unwrap_err(), Failure::canceled());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// `install` against the local test server, which speaks plain http.
    async fn install_local(http: &Client, depots: &[Depot], link: SecureLink<'_>, dir: &Path, cancel: &AtomicBool,
        report: &mut (dyn FnMut(Progress) + Send)) -> Result<(), Failure> {
        install_with(http, depots, Links { ask: link, scheme: "http://", cache: Default::default() }, dir, None, None, cancel, report).await
    }
}
