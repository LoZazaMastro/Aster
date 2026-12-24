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
use crate::failure::{Code, Failure};

pub const USER_AGENT: &str = "UELauncher/11.0.1-14907503+++Portal+Release-Live Windows/10.0.19041.1.256.64bit";
const WORKERS: usize = 8;
const MEMORY_LIMIT: usize = 768 * 1024 * 1024;
const MAX_CHUNK_FILE: usize = 80 * 1024 * 1024;
pub const JOURNAL: &str = ".aster-resume";
pub const SCRATCH: &str = ".aster-chunks";
const WRITE_ERROR: Failure = Failure::fixed(Code::EpicWriteFailed, "Couldn't write the game files");
pub(crate) const NETWORK_ERROR: &str = "Epic's download servers didn't answer. Check the connection and try again.";
const VERIFICATION: Failure = Failure::fixed(Code::EpicVerificationFailed, "Epic download failed verification");

/// The CDN didn't answer, or answered with `status`: the message names the status as before.
pub(crate) fn network_error(status: Option<u16>) -> Failure {
    match status {
        None => Failure::fixed(Code::EpicNetwork, NETWORK_ERROR),
        Some(code) => Failure::new(Code::EpicNetwork, format!("{NETWORK_ERROR} (HTTP {code})")).with_http(code),
    }
}

/// Where the build's chunks are: CDN folders (tried in order) and keys for encrypted builds.
#[derive(Clone, Debug, Default)]
pub struct Source { pub base_urls: Vec<String>, pub secrets: Secrets }

fn target(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let parts = epic_manifest::safe_relative(name).ok_or("Epic download has an unsafe file path")?;
    Ok(parts.iter().fold(dir.to_owned(), |p, part| p.join(part)))
}

// A slow connection shared across workers stays active while data arrives.
const CHUNK_IDLE: Duration = Duration::from_secs(30);

#[derive(Debug)]
enum ChunkError { Network, Http(u16), TooLarge }

async fn read_chunk(http: &Client, url: &str, idle: Duration, limit: usize) -> Result<Vec<u8>, ChunkError> {
    use tokio::time::{timeout, timeout_at, Instant};
    let mut response = match timeout(idle, http.get(url).send()).await {
        Ok(Ok(response)) => response,
        _ => return Err(ChunkError::Network),
    };
    if !response.status().is_success() { return Err(ChunkError::Http(response.status().as_u16())); }
    let expected = response.content_length().unwrap_or(0);
    if expected > limit as u64 { return Err(ChunkError::TooLarge); }
    let mut data = Vec::with_capacity((expected as usize).min(1 << 20));
    let mut deadline = Instant::now() + idle;
    loop {
        match timeout_at(deadline, response.chunk()).await {
            Ok(Ok(Some(bytes))) => {
                if bytes.is_empty() { continue; }
                if bytes.len() > limit - data.len() { return Err(ChunkError::TooLarge); }
                data.extend_from_slice(&bytes);
                deadline = Instant::now() + idle;
            }
            Ok(Ok(None)) => return Ok(data),
            _ => return Err(ChunkError::Network),
        }
    }
}

async fn fetch_chunk(http: &Client, m: &Manifest, source: &Source, index: usize) -> Result<(usize, Vec<u8>), Failure> {
    let info = m.chunks[index].clone();
    let path = info.path(m.feature_level);
    let mut last = network_error(None);
    for attempt in 0..4u64 {
        if attempt > 0 { crate::install::retry_wait(Duration::from_millis(800 * attempt)).await; }
        for base in &source.base_urls {
            let url = format!("{}/{}", base.trim_end_matches('/'), path);
            let raw = match read_chunk(http, &url, CHUNK_IDLE, MAX_CHUNK_FILE).await {
                Ok(data) => data,
                Err(ChunkError::Network) => { last = network_error(None); continue; }
                Err(ChunkError::Http(code)) => { last = network_error(Some(code)); continue; }
                Err(ChunkError::TooLarge) => return Err(VERIFICATION),
            };
            let (info, secrets) = (info.clone(), source.secrets.clone());
            match tokio::task::spawn_blocking(move || epic_manifest::decode_chunk(&raw, &info, &secrets)).await {
                Ok(Ok(data)) => return Ok((index, data)),
                Ok(Err(epic_manifest::Error::Encrypted)) => return Err(epic_manifest::Error::Encrypted.to_string().into()),
                Ok(Err(e)) => last = e.to_string().into(),
                Err(_) => last = WRITE_ERROR,
            }
        }
    }
    Err(last)
}

enum Cached { Memory(Arc<Vec<u8>>), Disk(PathBuf) }

struct Cache { entries: HashMap<usize, Cached>, memory: usize, scratch: PathBuf }

impl Cache {
    fn keep(&mut self, index: usize, data: Arc<Vec<u8>>) -> Result<(), Failure> {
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
    fn get(&self, index: usize) -> Result<Option<Arc<Vec<u8>>>, Failure> {
        match self.entries.get(&index) {
            None => Ok(None),
            Some(Cached::Memory(data)) => Ok(Some(data.clone())),
            Some(Cached::Disk(path)) => std::fs::read(path).map(|d| Some(Arc::new(d))).map_err(|_| WRITE_ERROR),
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

/// The journal's names, compared without regard to case or slash direction: a journal may come
/// from this download, from an update's seeded stage or from an inventory, which spell alike
/// only that way.
fn journal_key(name: &str) -> String { name.replace('\\', "/").to_lowercase() }

fn read_journal(dir: &Path) -> HashSet<String> {
    std::fs::read_to_string(dir.join(JOURNAL)).map(|t| t.lines().map(journal_key).collect()).unwrap_or_default()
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

/// A journal entry can belong to a different build with a same-sized file.
/// Read only manifest paths and reuse the buffer across all candidates.
async fn verified_files(m: &Manifest, dir: &Path, cancel: &AtomicBool) -> Result<HashSet<String>, Failure> {
    use tokio::io::AsyncReadExt;
    let journal = read_journal(dir);
    let mut verified = HashSet::new();
    if journal.is_empty() { return Ok(verified); }
    let mut buffer = vec![0; 256 * 1024];
    'file: for f in &m.files {
        if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
        if !f.symlink.is_empty() || f.sha == [0; 20] || !journal.contains(&journal_key(&f.name)) { continue; }
        let path = target(dir, &f.name)?;
        let Ok(meta) = tokio::fs::symlink_metadata(&path).await else { continue };
        if !meta.is_file() || meta.len() != f.size() { continue; }
        let Ok(mut input) = tokio::fs::File::open(&path).await else { continue };
        let mut hash = Sha1::new();
        let mut left = meta.len();
        while left > 0 {
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            let n = left.min(buffer.len() as u64) as usize;
            if input.read_exact(&mut buffer[..n]).await.is_err() { continue 'file; }
            hash.update(&buffer[..n]);
            left -= n as u64;
        }
        if hash.finalize().as_slice() == f.sha { verified.insert(f.name.clone()); }
    }
    Ok(verified)
}

/// The files a download's folder already holds for this manifest, each one hashed against it.
pub struct Existing(HashSet<String>);

/// Checks what `dir` already has (a resumed download, or an update's stage seeded from the
/// installed copy) and removes every journaled file that is not this manifest's: it would be
/// written again anyway, and gone it no longer counts as room the download already has.
pub async fn check_existing(m: &Manifest, dir: &Path, cancel: &AtomicBool) -> Result<Existing, Failure> {
    let journal = read_journal(dir);
    let finished = verified_files(m, dir, cancel).await?;
    for f in m.files.iter().filter(|f| f.symlink.is_empty() && !finished.contains(&f.name) && journal.contains(&journal_key(&f.name))) {
        let _ = std::fs::remove_file(target(dir, &f.name)?);
    }
    Ok(Existing(finished))
}

/// The build already on the disk, for an update: its manifest and the folder its files are in.
pub struct Installed<'a> { pub manifest: &'a Manifest, pub dir: &'a Path }

/// Where the installed build holds a piece of a chunk: in which file, at which offset.
struct Held { file: usize, at: u64, offset: u32, size: u32 }

/// Chunk data read back from the installed build instead of the CDN, the way Legendary and
/// Epic's launcher patch a game: a file that changed usually keeps most of its chunks, and
/// every chunk has the same GUID in both manifests. What is read this way is never trusted on
/// its own: the finished file must hash as the new manifest says.
struct Reuse<'a> { installed: &'a Installed<'a>, held: HashMap<epic_manifest::Guid, Vec<Held>>, open: Option<(usize, std::fs::File)> }

impl<'a> Reuse<'a> {
    fn new(installed: &'a Installed<'a>) -> Self {
        let mut held: HashMap<epic_manifest::Guid, Vec<Held>> = HashMap::new();
        for (file, entry) in installed.manifest.files.iter().enumerate() {
            if !entry.symlink.is_empty() { continue; }
            let mut at = 0u64;
            for part in &entry.parts {
                held.entry(part.guid).or_default().push(Held { file, at, offset: part.offset, size: part.size });
                at += part.size as u64;
            }
        }
        Self { installed, held, open: None }
    }

    /// The installed file and offset holding all of `part`, if any does.
    fn find(&self, part: &epic_manifest::ChunkPart) -> Option<(usize, u64)> {
        let end = part.offset as u64 + part.size as u64;
        self.held.get(&part.guid)?.iter()
            .find(|h| h.offset <= part.offset && end <= h.offset as u64 + h.size as u64)
            .map(|h| (h.file, h.at + (part.offset - h.offset) as u64))
    }

    fn read(&mut self, file: usize, at: u64, size: u32) -> Option<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        if self.open.as_ref().is_none_or(|(open, _)| *open != file) {
            let path = target(self.installed.dir, &self.installed.manifest.files[file].name).ok()?;
            if !std::fs::symlink_metadata(&path).ok()?.is_file() { return None; }
            self.open = Some((file, std::fs::File::open(path).ok()?));
        }
        let input = &mut self.open.as_mut()?.1;
        input.seek(SeekFrom::Start(at)).ok()?;
        let mut data = vec![0; size as usize];
        input.read_exact(&mut data).ok()?;
        Some(data)
    }
}

/// Installs the build described by `m` into `dir`. `report` is called as work advances.
#[cfg(test)]
pub async fn install(http: &Client, m: &Manifest, source: &Source, dir: &Path, cancel: &AtomicBool,
    report: &mut (dyn FnMut(Progress) + Send)) -> Result<(), Failure> {
    std::fs::create_dir_all(dir).map_err(|_| WRITE_ERROR)?;
    let existing = check_existing(m, dir, cancel).await?;
    install_checked(http, m, source, dir, existing, None, cancel, report).await
}

/// The same, after `check_existing`, and for an update with the installed build to take
/// unchanged chunks from. If a file built with such chunks doesn't hash as it must (the
/// installed copy was changed on this PC), the rest is fetched from the CDN only: the files
/// already finished stay, they were verified.
#[allow(clippy::too_many_arguments)]
pub async fn install_checked(http: &Client, m: &Manifest, source: &Source, dir: &Path, existing: Existing,
    installed: Option<&Installed<'_>>, cancel: &AtomicBool, report: &mut (dyn FnMut(Progress) + Send)) -> Result<(), Failure> {
    std::fs::create_dir_all(dir).map_err(|_| WRITE_ERROR)?;
    let mut distrusted = false;
    match assemble(http, m, source, dir, existing.0, installed, &mut distrusted, cancel, report).await {
        Err(_) if distrusted => {
            crate::log::info("Epic update: a file built from the installed copy failed its check; the rest comes from the download only");
            let finished = verified_files(m, dir, cancel).await?;
            assemble(http, m, source, dir, finished, None, &mut false, cancel, report).await
        }
        result => result,
    }
}

#[allow(clippy::too_many_arguments)]
async fn assemble(http: &Client, m: &Manifest, source: &Source, dir: &Path, finished: HashSet<String>,
    installed: Option<&Installed<'_>>, distrusted: &mut bool, cancel: &AtomicBool,
    report: &mut (dyn FnMut(Progress) + Send)) -> Result<(), Failure> {
    let mut reuse = installed.map(Reuse::new);
    let plan = {
        let held = |f: &epic_manifest::FileEntry, part: &epic_manifest::ChunkPart| {
            f.sha != [0; 20] && reuse.as_ref().is_some_and(|r| r.find(part).is_some())
        };
        epic_manifest::plan_with(m, &|f| finished.contains(&f.name), &held).map_err(|e| e.to_string())?
    };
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
        let mut out = std::io::BufWriter::with_capacity(1 << 20, create_fresh(&path).map_err(|_| WRITE_ERROR)?);
        let mut hasher = Sha1::new();
        let mut reused = false;
        for part in &f.parts {
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            let index = *index_of.get(&part.guid).ok_or("Epic manifest unreadable")?;
            let (start, end) = (part.offset as usize, part.offset as usize + part.size as usize);
            // The plan left this part's chunk out of the download: the installed build has it.
            let held = if f.sha != [0; 20] { reuse.as_ref().and_then(|r| r.find(part)) } else { None };
            if let Some((file, at)) = held {
                let data = match reuse.as_mut().and_then(|r| r.read(file, at, part.size)) {
                    Some(data) => { reused = true; data }
                    // The installed file is gone or shorter than it was: this one chunk is fetched.
                    None => {
                        let (_, chunk) = tokio::select! {
                            chunk = fetch_chunk(http, m, source, index) => chunk?,
                            _ = async { while !cancel.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(150)).await; } } => return Err(Failure::canceled()),
                        };
                        chunk.get(start..end).ok_or(VERIFICATION)?.to_vec()
                    }
                };
                hasher.update(&data);
                out.write_all(&data).map_err(|_| WRITE_ERROR)?;
                progress.written += part.size as u64;
                if last_report.elapsed() >= Duration::from_millis(250) { report(progress); last_report = Instant::now(); }
                continue;
            }
            let data = match cache.get(index)? {
                Some(data) => data,
                None => loop {
                    let next = tokio::select! {
                        next = chunks.next() => next,
                        _ = async { while !cancel.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(150)).await; } } => return Err(Failure::canceled()),
                    };
                    let (got, data) = next.ok_or("Epic manifest unreadable")??;
                    let size = m.chunks[got].file_size;
                    progress.downloaded += size;
                    // Report the last verified download before writing the remaining files.
                    if size > 0 && progress.downloaded == progress.download_total {
                        report(progress);
                        last_report = Instant::now();
                    }
                    let data = Arc::new(data);
                    if got == index { cache.keep(got, data.clone())?; break data; }
                    cache.keep(got, data)?;
                },
            };
            let slice = data.get(start..end).ok_or(VERIFICATION)?;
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
            *distrusted = reused;
            return Err(Failure::new(Code::EpicVerificationFailed, format!("Epic download failed verification ({})", f.name)));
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
        assert_eq!(install(&http, &m, &source, &dir, &cancel, &mut |_| {}).await, Err(Failure::canceled()));
        let cancel = AtomicBool::new(false);
        let mut last = Progress::default();
        let mut network_finished = false;
        install(&http, &m, &source, &dir, &cancel, &mut |p| {
            if p.download_total > 0 && p.downloaded == p.download_total && p.written < p.write_total {
                network_finished = true;
            }
            last = p;
        }).await.unwrap();
        assert!(network_finished);
        assert_eq!(last.percent(), 100.0);
        assert_eq!(std::fs::read(dir.join("Bin").join("Game.exe")).unwrap().len(), 700);
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap().len(), 250);
        assert!(dir.join("empty.dat").is_file() && !dir.join(JOURNAL).exists() && !dir.join(SCRATCH).exists());
        // Resume: a journal naming a finished file means only the rest is fetched.
        std::fs::write(dir.join(JOURNAL), "a.txt\nBin/Game.exe\n").unwrap();
        let before = served.load(std::sync::atomic::Ordering::SeqCst);
        install(&http, &m, &source, &dir, &cancel, &mut |_| {}).await.unwrap();
        assert_eq!(served.load(std::sync::atomic::Ordering::SeqCst), before);
        let original = std::fs::read(dir.join("a.txt")).unwrap();
        let mut changed = original.clone();
        changed[10] ^= 1;
        std::fs::write(dir.join("a.txt"), changed).unwrap();
        std::fs::write(dir.join(JOURNAL), "a.txt\nBin/Game.exe\n../other\n").unwrap();
        assert_eq!(verified_files(&m, &dir, &AtomicBool::new(true)).await, Err(Failure::canceled()));
        assert_eq!(verified_files(&m, &dir, &cancel).await.unwrap(), HashSet::from(["Bin/Game.exe".to_owned()]));
        install(&http, &m, &source, &dir, &cancel, &mut |_| {}).await.unwrap();
        assert!(served.load(std::sync::atomic::Ordering::SeqCst) > before);
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), original);

        // An update takes the chunks the installed build already has from its files: nothing is fetched.
        use std::sync::atomic::Ordering::SeqCst;
        let stage = dir.with_extension("stage");
        let _ = std::fs::remove_dir_all(&stage);
        let old = Installed { manifest: &m, dir: &dir };
        let before = served.load(SeqCst);
        let existing = check_existing(&m, &stage, &cancel).await.unwrap();
        install_checked(&http, &m, &source, &stage, existing, Some(&old), &cancel, &mut |_| {}).await.unwrap();
        assert_eq!(served.load(SeqCst), before);
        assert_eq!(std::fs::read(stage.join("a.txt")).unwrap(), original);
        assert_eq!(std::fs::read(stage.join("Bin").join("Game.exe")).unwrap().len(), 700);

        // An installed file changed on this PC fails the new file's check: the download takes over,
        // and the installed copy is left exactly as it was.
        let mut changed = original.clone();
        changed[10] ^= 1;
        std::fs::write(dir.join("a.txt"), &changed).unwrap();
        std::fs::remove_dir_all(&stage).unwrap();
        let existing = check_existing(&m, &stage, &cancel).await.unwrap();
        install_checked(&http, &m, &source, &stage, existing, Some(&old), &cancel, &mut |_| {}).await.unwrap();
        assert!(served.load(SeqCst) > before);
        assert_eq!(std::fs::read(stage.join("a.txt")).unwrap(), original);
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), changed);

        // A stage seeded with a second name for an installed file never writes through it: the
        // differing file is removed from the stage and written anew.
        std::fs::remove_dir_all(&stage).unwrap();
        std::fs::create_dir_all(&stage).unwrap();
        if std::fs::hard_link(dir.join("a.txt"), stage.join("a.txt")).is_ok() {
            std::fs::write(stage.join(JOURNAL), "a.txt\n").unwrap();
            let existing = check_existing(&m, &stage, &cancel).await.unwrap();
            assert!(!stage.join("a.txt").exists(), "a seeded file that differs leaves the stage before the space count");
            install_checked(&http, &m, &source, &stage, existing, None, &cancel, &mut |_| {}).await.unwrap();
            assert_eq!(std::fs::read(stage.join("a.txt")).unwrap(), original);
            assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), changed);
        }
        let _ = std::fs::remove_dir_all(&stage);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Paused loopback sockets exercise the actual response stream without a production timeout override.
    async fn local_chunk(headers: &'static [u8], parts: &'static [&'static [u8]], delay: Duration) -> String {
        use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            if socket.read(&mut request).await.is_err() { return; }
            if socket.write_all(headers).await.is_err() { return; }
            for part in parts {
                tokio::time::sleep(delay).await;
                if socket.write_all(part).await.is_err() { return; }
            }
            // Keep the connection open until the test client stops reading.
            while matches!(socket.read(&mut request).await, Ok(n) if n > 0) {}
        });
        format!("http://{addr}/chunk")
    }

    #[tokio::test]
    async fn silence_before_or_during_a_chunk_is_retryable() {
        let http = Client::builder().no_proxy().build().unwrap();
        for headers in [b"".as_slice(), b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\npart".as_slice()] {
            let url = local_chunk(headers, &[], Duration::ZERO).await;
            let result = tokio::time::timeout(Duration::from_secs(5),
                read_chunk(&http, &url, Duration::from_millis(300), MAX_CHUNK_FILE)).await.expect("stalled response");
            assert!(matches!(result, Err(ChunkError::Network)));
        }
    }

    #[tokio::test]
    async fn a_slow_chunk_can_outlast_the_idle_limit() {
        let http = Client::builder().no_proxy().build().unwrap();
        let url = local_chunk(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\n",
            &[b"a", b"b", b"c", b"d", b"e", b"f"], Duration::from_millis(250)).await;
        let result = read_chunk(&http, &url, Duration::from_secs(1), 6).await.unwrap();
        assert_eq!(result.as_slice(), b"abcdef");
    }

    #[tokio::test]
    async fn a_chunk_cannot_exceed_the_limit_or_hide_an_http_error() {
        let http = Client::builder().no_proxy().build().unwrap();
        let idle = Duration::from_secs(3);
        for headers in [
            b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\n".as_slice(),
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nabcd\r\n3\r\nefg\r\n0\r\n\r\n".as_slice(),
        ] {
            let url = local_chunk(headers, &[], Duration::ZERO).await;
            assert!(matches!(read_chunk(&http, &url, idle, 6).await, Err(ChunkError::TooLarge)));
        }
        let url = local_chunk(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n", &[], Duration::ZERO).await;
        assert!(matches!(read_chunk(&http, &url, idle, 6).await, Err(ChunkError::Http(403))));
    }
}
