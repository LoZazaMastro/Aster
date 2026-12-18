//! Epic Games downloads, natively: fetches a build's chunks from the CDN with parallel
//! workers, verifies each one, and assembles the game files in the install folder.
//! Chunks arrive in the order the writer first needs them; a chunk that later files read
//! again stays cached (in memory up to a limit, then in a scratch folder in the install
//! folder). Finished files are journaled, so a stopped install resumes where it was.
//! Only reqwest, tokio and the file system: no app state, so it is tested on its own.
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, Ordering}, Arc},
    time::{Duration, Instant},
};

use futures::StreamExt;
use reqwest::Client;
use sha1::{Digest, Sha1};

use crate::epic_manifest::{self, Manifest, Progress, Secrets};

pub const USER_AGENT: &str = "UELauncher/11.0.1-14907503+++Portal+Release-Live Windows/10.0.19041.1.256.64bit";
const WORKERS: usize = 8;
const MEMORY_LIMIT: usize = 768 * 1024 * 1024;
const MAX_CHUNK_FILE: usize = 80 * 1024 * 1024;
pub const JOURNAL: &str = ".aster-resume";
pub const SCRATCH: &str = ".aster-chunks";
const WRITE_ERROR: &str = "Couldn't write the game files";
const NETWORK_ERROR: &str = "Epic's download servers didn't answer. Check the connection and try again.";

/// Where the build's chunks are: CDN folders (tried in order) and keys for encrypted builds.
#[derive(Clone, Debug, Default)]
pub struct Source { pub base_urls: Vec<String>, pub secrets: Secrets }

fn target(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let parts = epic_manifest::safe_relative(name).ok_or("Epic download has an unsafe file path")?;
    Ok(parts.iter().fold(dir.to_owned(), |p, part| p.join(part)))
}

async fn fetch_chunk(http: &Client, m: &Manifest, source: &Source, index: usize) -> Result<(usize, Vec<u8>), String> {
    let info = m.chunks[index].clone();
    let path = info.path(m.feature_level);
    let mut last = NETWORK_ERROR.to_owned();
    for attempt in 0..4u64 {
        if attempt > 0 { tokio::time::sleep(Duration::from_millis(800 * attempt)).await; }
        for base in &source.base_urls {
            let url = format!("{}/{}", base.trim_end_matches('/'), path);
            let Ok(response) = http.get(&url).send().await else { continue };
            if !response.status().is_success() { last = format!("{NETWORK_ERROR} (HTTP {})", response.status().as_u16()); continue; }
            if response.content_length().is_some_and(|n| n as usize > MAX_CHUNK_FILE) { return Err("Epic download failed verification".into()); }
            let Ok(raw) = response.bytes().await else { continue };
            let (info, secrets) = (info.clone(), source.secrets.clone());
            match tokio::task::spawn_blocking(move || epic_manifest::decode_chunk(&raw, &info, &secrets)).await {
                Ok(Ok(data)) => return Ok((index, data)),
                Ok(Err(epic_manifest::Error::Encrypted)) => return Err(epic_manifest::Error::Encrypted.to_string()),
                Ok(Err(e)) => last = e.to_string(),
                Err(_) => last = WRITE_ERROR.into(),
            }
        }
    }
    Err(last)
}

enum Cached { Memory(Arc<Vec<u8>>), Disk(PathBuf) }

struct Cache { entries: HashMap<usize, Cached>, memory: usize, scratch: PathBuf }

impl Cache {
    fn keep(&mut self, index: usize, data: Arc<Vec<u8>>) -> Result<(), String> {
        if self.memory + data.len() <= MEMORY_LIMIT {
            self.memory += data.len();
            self.entries.insert(index, Cached::Memory(data));
            return Ok(());
        }
        std::fs::create_dir_all(&self.scratch).map_err(|_| WRITE_ERROR)?;
        let path = self.scratch.join(format!("{index}.bin"));
        std::fs::write(&path, data.as_slice()).map_err(|_| WRITE_ERROR)?;
        self.entries.insert(index, Cached::Disk(path));
        Ok(())
    }
    fn get(&self, index: usize) -> Result<Option<Arc<Vec<u8>>>, String> {
        match self.entries.get(&index) {
            None => Ok(None),
            Some(Cached::Memory(data)) => Ok(Some(data.clone())),
            Some(Cached::Disk(path)) => std::fs::read(path).map(|d| Some(Arc::new(d))).map_err(|_| WRITE_ERROR.into()),
        }
    }
    fn drop_entry(&mut self, index: usize) {
        match self.entries.remove(&index) {
            Some(Cached::Memory(data)) => self.memory -= data.len(),
            Some(Cached::Disk(path)) => { let _ = std::fs::remove_file(path); }
            None => {}
        }
    }
}

fn read_journal(dir: &Path) -> HashSet<String> {
    std::fs::read_to_string(dir.join(JOURNAL)).map(|t| t.lines().map(str::to_owned).collect()).unwrap_or_default()
}

/// Installs the build described by `m` into `dir`. `report` is called as work advances.
pub async fn install(http: &Client, m: &Manifest, source: &Source, dir: &Path, cancel: &AtomicBool,
    report: &mut (dyn FnMut(Progress) + Send)) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|_| WRITE_ERROR)?;
    let finished = read_journal(dir);
    let done = |f: &epic_manifest::FileEntry| finished.contains(&f.name)
        && target(dir, &f.name).ok().and_then(|p| std::fs::metadata(p).ok()).is_some_and(|meta| meta.len() == f.size());
    let plan = epic_manifest::plan(m, &done).map_err(|e| e.to_string())?;
    let mut progress = Progress { downloaded: 0, download_total: plan.download_bytes, written: 0, write_total: plan.write_bytes };
    report(progress);
    let mut uses = plan.uses.clone();
    let mut cache = Cache { entries: HashMap::new(), memory: 0, scratch: dir.join(SCRATCH) };
    let _ = std::fs::remove_dir_all(&cache.scratch);
    let chunks = futures::stream::iter(plan.chunk_order.clone().into_iter().map(|i| fetch_chunk(http, m, source, i))).buffered(WORKERS);
    futures::pin_mut!(chunks);
    let mut journal = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(JOURNAL)).map_err(|_| WRITE_ERROR)?;
    let mut last_report = Instant::now();
    let index_of: HashMap<epic_manifest::Guid, usize> = m.chunks.iter().enumerate().map(|(i, c)| (c.guid, i)).collect();

    for &fi in &plan.files {
        let f = &m.files[fi];
        let path = target(dir, &f.name)?;
        if let Some(parent) = path.parent() { std::fs::create_dir_all(parent).map_err(|_| WRITE_ERROR)?; }
        let mut out = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&path).map_err(|_| WRITE_ERROR)?);
        let mut hasher = Sha1::new();
        for part in &f.parts {
            if cancel.load(Ordering::Acquire) { return Err("canceled".into()); }
            let index = *index_of.get(&part.guid).ok_or("Epic manifest unreadable")?;
            let data = match cache.get(index)? {
                Some(data) => data,
                None => loop {
                    let next = tokio::select! {
                        next = chunks.next() => next,
                        _ = async { while !cancel.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(150)).await; } } => return Err("canceled".into()),
                    };
                    let (got, data) = next.ok_or("Epic manifest unreadable")??;
                    progress.downloaded += m.chunks[got].file_size;
                    let data = Arc::new(data);
                    if got == index { cache.keep(got, data.clone())?; break data; }
                    cache.keep(got, data)?;
                },
            };
            let (start, end) = (part.offset as usize, part.offset as usize + part.size as usize);
            let slice = data.get(start..end).ok_or("Epic download failed verification")?;
            hasher.update(slice);
            out.write_all(slice).map_err(|_| WRITE_ERROR)?;
            progress.written += part.size as u64;
            let left = uses.get_mut(&index).ok_or("Epic manifest unreadable")?;
            *left -= 1;
            if *left == 0 { cache.drop_entry(index); }
            if last_report.elapsed() >= Duration::from_millis(250) { report(progress); last_report = Instant::now(); }
        }
        out.flush().map_err(|_| WRITE_ERROR)?;
        drop(out);
        if f.sha != [0; 20] && hasher.finalize().as_slice() != f.sha {
            return Err(format!("Epic download failed verification ({})", f.name));
        }
        writeln!(journal, "{}", f.name).map_err(|_| WRITE_ERROR)?;
    }
    report(progress);
    drop(journal);
    let _ = std::fs::remove_file(dir.join(JOURNAL));
    let _ = std::fs::remove_dir_all(&cache.scratch);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serves the sample manifest's chunks from a local HTTP server and installs them.
    #[tokio::test]
    async fn installs_resumes_and_cancels_from_a_cdn() {
        use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};
        let (bytes, raws, _) = epic_manifest::tests::sample();
        let m = epic_manifest::parse(&bytes, None, &Secrets::new()).unwrap();
        let files: HashMap<String, Vec<u8>> = m.chunks.iter().zip(raws).map(|(c, raw)| (format!("/cdn/{}", c.path(m.feature_level)), raw)).collect();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let served = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = served.clone();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let files = files.clone();
                let counter = counter.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req.split_whitespace().nth(1).unwrap_or("").to_owned();
                    let (status, body) = match files.get(&path) { Some(b) => ("200 OK", b.clone()), None => ("404 Not Found", vec![]) };
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let _ = sock.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                });
            }
        });
        let dir = std::env::temp_dir().join(format!("aster-epic-dl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let source = Source { base_urls: vec![format!("http://{addr}/missing"), format!("http://{addr}/cdn")], secrets: Secrets::new() };
        let http = Client::new();
        // Canceled before anything is written.
        let cancel = AtomicBool::new(true);
        assert_eq!(install(&http, &m, &source, &dir, &cancel, &mut |_| {}).await, Err("canceled".into()));
        let cancel = AtomicBool::new(false);
        let mut last = Progress::default();
        install(&http, &m, &source, &dir, &cancel, &mut |p| last = p).await.unwrap();
        assert_eq!(last.percent(), 100.0);
        assert_eq!(std::fs::read(dir.join("Bin").join("Game.exe")).unwrap().len(), 700);
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap().len(), 250);
        assert!(dir.join("empty.dat").is_file() && !dir.join(JOURNAL).exists() && !dir.join(SCRATCH).exists());
        // Resume: a journal naming a finished file means only the rest is fetched.
        std::fs::write(dir.join(JOURNAL), "a.txt\nBin/Game.exe\n").unwrap();
        let before = served.load(std::sync::atomic::Ordering::SeqCst);
        install(&http, &m, &source, &dir, &cancel, &mut |_| {}).await.unwrap();
        assert_eq!(served.load(std::sync::atomic::Ordering::SeqCst), before);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
