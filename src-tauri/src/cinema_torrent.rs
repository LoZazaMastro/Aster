use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, Magnet, ManagedTorrent, Session, SessionOptions, ValidatedTorrentMetaV1Info, torrent_from_bytes};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions}, io::{self, Read, Write}, net::{IpAddr, SocketAddr},
    path::{Component, Path, PathBuf}, sync::{Arc, Mutex, MutexGuard},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering}, time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{watch, Notify};

const MAX_JOBS: usize = 200;
const MAX_METADATA: u64 = 16 * 1024 * 1024;
const RESOLVE_LIMIT: Duration = Duration::from_secs(90);
static NEXT_JOB: AtomicUsize = AtomicUsize::new(0);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentRequest {
    title: String,
    folder: Option<String>,
    #[serde(default)]
    transient: bool,
    magnet: Option<String>,
    info_hash: Option<String>,
    file_idx: Option<usize>,
    trackers: Option<Vec<String>>,
    media_id: Option<String>,
    video_id: Option<String>,
    media: Option<TorrentMedia>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TorrentMedia {
    #[serde(rename = "type")]
    media_type: String,
    title: String,
    poster: Option<String>,
    background: Option<String>,
    logo: Option<String>,
    release_info: Option<String>,
    season: Option<u32>,
    episode: Option<u32>,
    episode_title: Option<String>,
    thumbnail: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct TorrentArtwork {
    poster: Option<PathBuf>,
    background: Option<PathBuf>,
    logo: Option<PathBuf>,
    thumbnail: Option<PathBuf>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TorrentPeers {
    connected: u32,
    seeders: u32,
    uploaded: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status { Queued, Resolving, Downloading, Paused, Complete, Error }

impl Status {
    fn active(self) -> bool { matches!(self, Self::Resolving | Self::Downloading) }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentJob {
    id: String,
    title: String,
    folder: PathBuf,
    status: Status,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    transient: bool,
    received: u64,
    #[serde(default)]
    streamable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    speed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    video_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media: Option<TorrentMedia>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    artwork: Option<TorrentArtwork>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    peers: Option<TorrentPeers>,
}

#[derive(Clone, Serialize, Deserialize)]
struct JobRecord {
    summary: TorrentJob,
    output: PathBuf,
    magnet: String,
    file_idx: Option<usize>,
}

struct Queue {
    jobs: Vec<JobRecord>,
    active: [Option<(String, watch::Sender<bool>)>; 2],
    media: [Option<(String, ActiveTorrentMedia)>; 2],
    load_error: Option<String>,
    relocating: bool,
    deleting: HashSet<String>,
}

struct DownloadsInner {
    app: std::sync::OnceLock<AppHandle>,
    data_dir: PathBuf,
    queue: Mutex<Queue>,
    change: [Notify; 2],
    started: AtomicBool,
    peer_limit: AtomicUsize,
}

#[derive(Clone)]
pub struct CinemaDownloads(Arc<DownloadsInner>);

#[derive(Clone)]
pub struct ActiveTorrentMedia {
    pub handle: Arc<ManagedTorrent>,
    pub file_index: usize,
    pub length: u64,
    pub mime: &'static str,
}

impl CinemaDownloads {
    pub fn new(app_dir: &Path) -> Self {
        let data_dir = app_dir.join("cinema-downloads");
        if let Ok(cache) = streaming_folder(&data_dir, false) {
            if let Ok(entries) = fs::read_dir(&cache) {
                for entry in entries.flatten() {
                    if let Some(id) = entry.file_name().to_str().and_then(|name| name.strip_prefix("Aster-stream-")) {
                        remove_cached_stream(&cache, id);
                    }
                }
            }
        }
        let (jobs, load_error) = match fs::read(data_dir.join("queue.json")) {
            Ok(bytes) => match serde_json::from_slice::<Vec<JobRecord>>(&bytes) {
                Ok(mut records) if records.len() <= MAX_JOBS && records.iter().all(valid_record) => {
                    for record in &mut records {
                        if record.summary.status.active() { record.summary.status = Status::Queued; }
                        record.summary.streamable = record.summary.status == Status::Complete;
                        record.summary.speed = None;
                        record.summary.peers = None;
                        record.summary.artwork = None;
                    }
                    (records, None)
                }
                _ => (Vec::new(), Some("Could not read the Cinema download queue".into())),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Vec::new(), None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        if load_error.is_none() { prune_artwork_cache(&data_dir.join("artwork"), &jobs); }
        Self(Arc::new(DownloadsInner {
            app: Default::default(),
            data_dir, queue: Mutex::new(Queue { jobs, active: [None, None], media: [None, None], load_error, relocating: false, deleting: HashSet::new() }),
            change: [Notify::new(), Notify::new()], started: AtomicBool::new(false), peer_limit: AtomicUsize::new(128),
        }))
    }

    pub fn attach_notifications(&self, app: &AppHandle) {
        let _ = self.0.app.set(app.clone());
    }

    pub fn set_speed_profile(&self, profile: Option<&str>) {
        let peer_limit = match profile {
            Some("balanced") => 32,
            Some("fast") => 64,
            _ => 128,
        };
        self.0.peer_limit.store(peer_limit, Ordering::Relaxed);
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.0.queue.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn telemetry(&self, id: &str) -> Option<TorrentJob> {
        self.queue().jobs.iter().find(|record| record.summary.id == id).map(|record| record.summary.clone())
    }

    pub fn active_media(&self, id: &str) -> Option<ActiveTorrentMedia> {
        let queue = self.queue();
        let record = queue.jobs.iter().find(|record| record.summary.id == id && record.summary.status.active())?;
        let (_, media) = queue.media[usize::from(record.summary.transient)].as_ref().filter(|(job_id, _)| job_id == &record.summary.id)?;
        Some(media.clone())
    }

    pub fn completed_media(&self, id: &str) -> Option<(PathBuf, &'static str)> {
        let record = self.queue().jobs.iter()
            .find(|job| job.summary.id == id && job.summary.status == Status::Complete)?.clone();
        let output = safe_output(&record).ok()?;
        let path = checked_file(&output, record.summary.path.as_deref()?, record.summary.total).ok()?;
        let mime = media_mime(&path)?;
        Some((path, mime))
    }

    fn save(&self, jobs: &[JobRecord]) -> Result<(), String> {
        fs::create_dir_all(&self.0.data_dir).map_err(io_text)?;
        let persistent = jobs.iter().filter(|job| !job.summary.transient).collect::<Vec<_>>();
        let bytes = serde_json::to_vec(&persistent).map_err(|error| error.to_string())?;
        write_atomic(&self.0.data_dir.join("queue.json"), &bytes).map_err(io_text)
    }

    fn wake(&self) {
        if !self.0.started.swap(true, Ordering::AcqRel) {
            for transient in [false, true] {
                let downloads = self.clone();
                tauri::async_runtime::spawn(async move { downloads.work(transient).await });
            }
        }
        for change in &self.0.change { change.notify_one(); }
    }

    fn prefetch_artwork(&self, summary: &TorrentJob) {
        let Some(media) = summary.media.clone() else { return; };
        let root = self.0.data_dir.join("artwork");
        tauri::async_runtime::spawn(async move {
            let sources = [media.poster, media.background, media.logo, media.thumbnail];
            futures::future::join_all(sources.iter().flatten().map(|address| store_artwork(&root, address))).await;
        });
    }

    pub fn recover_pending(&self) {
        let queue = self.queue();
        for record in &queue.jobs { self.prefetch_artwork(&record.summary); }
        let queued = queue.jobs.iter().any(|record| record.summary.status == Status::Queued);
        drop(queue);
        if queued { self.wake(); }
    }

    fn relocate(&self, folder: &Path, persist_destination: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let records = {
            let mut queue = self.queue();
            if let Some(error) = &queue.load_error { return Err(error.clone()); }
            if queue.relocating || queue.active[0].is_some() || !queue.deleting.is_empty() {
                return Err("cinema-relocation-busy".into());
            }
            queue.relocating = true;
            queue.jobs.iter().filter(|record| !record.summary.transient && record.summary.folder != folder).cloned().collect::<Vec<_>>()
        };
        let relocation = Relocation(self);
        let mut copied = Vec::with_capacity(records.len());
        let result = (|| {
            for record in &records {
                copied.push(stage_download(record, folder)?);
            }
            let mut queue = self.queue();
            let mut next = queue.jobs.clone();
            for record in &mut next {
                if let Some(copy) = copied.iter().find(|copy| copy.record.summary.id == record.summary.id) {
                    *record = copy.record.clone();
                }
            }
            self.save(&next)?;
            if let Err(error) = persist_destination() {
                if self.save(&queue.jobs).is_err() {
                    // The new queue may be on disk. Keep both copies when rollback cannot be recorded.
                    queue.jobs = next;
                    for copy in &mut copied { copy.keep_destination = true; }
                }
                return Err(error);
            }
            queue.jobs = next;
            for copy in &mut copied { copy.keep_destination = true; }
            Ok(())
        })();
        if result.is_ok() {
            for copy in &copied { copy.remove_verified_originals(); }
        }
        drop(relocation);
        result
    }

    async fn work(&self, transient: bool) {
        let lane = usize::from(transient);
        loop {
            let next = {
                let mut queue = self.queue();
                let selected = if transient || !queue.relocating {
                    queue.jobs.iter().position(|record| record.summary.transient == transient && record.summary.status == Status::Queued)
                } else { None };
                selected.map(|index| {
                    let record = &mut queue.jobs[index];
                    record.summary.status = Status::Resolving;
                    record.summary.error = None;
                    let record = record.clone();
                    let (stop, stopped) = watch::channel(false);
                    queue.active[lane] = Some((record.summary.id.clone(), stop));
                    (record, stopped)
                })
            };
            let Some((record, mut stopped)) = next else {
                self.0.change[lane].notified().await;
                continue;
            };
            let result = self.transfer(&record, &mut stopped, None).await;
            let mut queue = self.queue();
            queue.active[lane] = None;
            queue.media[lane] = None;
            if let Some(job) = queue.jobs.iter_mut().find(|job| job.summary.id == record.summary.id) {
                if job.summary.status.active() {
                    match result {
                        Ok(path) => {
                            job.summary.status = Status::Complete;
                            job.summary.received = job.summary.total.unwrap_or(job.summary.received);
                            job.summary.path = Some(path);
                            job.summary.streamable = true;
                            if !transient {
                                if let Some(app) = self.0.app.get() {
                                    let _ = app.emit("cinema-download-completed", &job.summary);
                                }
                            }
                        }
                        Err(reason) => {
                            job.summary.status = Status::Error;
                            job.summary.error = Some(reason);
                            job.summary.streamable = false;
                        }
                    }
                }
                job.summary.speed = None;
                job.summary.peers = None;
            } else {
                let _ = fs::remove_file(self.0.data_dir.join(format!("{}.torrent", record.summary.id)));
                if transient { remove_cached_stream(&record.summary.folder, &record.summary.id); }
            }
            if !transient {
                if let Err(error) = self.save(&queue.jobs) {
                    crate::log::warn(&format!("Cinema download queue could not be saved: {error}"));
                }
            }
        }
    }

    async fn transfer(&self, record: &JobRecord, stopped: &mut watch::Receiver<bool>, local_peer: Option<SocketAddr>) -> Result<PathBuf, String> {
        let output = safe_output(record)?;
        if *stopped.borrow() { return Err("Download interrupted".into()); }
        let mut options = SessionOptions { disable_local_service_discovery: true, peer_limit: Some(self.0.peer_limit.load(Ordering::Relaxed)), ..Default::default() };
        if let Some(dht) = &mut options.dht { dht.persistence = None; }
        if local_peer.is_some() { options.dht = None; options.disable_trackers = true; }
        let session = tokio::select! {
            _ = stopped.changed() => return Err("Download interrupted".into()),
            result = Session::new_with_opts(output.clone(), options) => result.map_err(|error| error.to_string())?,
        };
        let result = tokio::select! {
            biased;
            _ = stopped.changed() => Err("Download interrupted".into()),
            result = self.download(&session, record, &output, local_peer) => result,
        };
        session.stop().await;
        result
    }

    async fn download(&self, session: &Arc<Session>, record: &JobRecord, output: &Path, local_peer: Option<SocketAddr>) -> Result<PathBuf, String> {
        let output_folder = output.to_str().ok_or("Invalid download folder")?.to_owned();
        let metadata_path = if record.summary.transient { output.join(".aster-stream.torrent") }
            else { self.0.data_dir.join(format!("{}.torrent", record.summary.id)) };
        let cached = fs::metadata(&metadata_path).ok().filter(|file| file.len() <= MAX_METADATA)
            .and_then(|_| fs::read(&metadata_path).ok());
        let torrent = match cached {
            Some(bytes) => AddTorrent::from_bytes(bytes),
            None => AddTorrent::from_url(record.magnet.as_str()),
        };
        let listed = tokio::time::timeout(RESOLVE_LIMIT, session.add_torrent(torrent, Some(AddTorrentOptions {
            list_only: true, output_folder: Some(output_folder.clone()),
            initial_peers: local_peer.map(|peer| vec![peer]), ..Default::default()
        }))).await.map_err(|_| "Could not find torrent metadata".to_owned())?.map_err(|error| error.to_string())?;
        let AddTorrentResponse::ListOnly(listed) = listed else { return Err("Could not read torrent metadata".into()); };
        if listed.torrent_bytes.len() as u64 > MAX_METADATA { return Err("Torrent metadata is too large".into()); }
        let (index, relative, total) = select_file(&listed.info, record.file_idx, output)?;
        if !metadata_path.is_file() { write_atomic(&metadata_path, &listed.torrent_bytes).map_err(io_text)?; }

        let mut peers = listed.seen_peers;
        if let Some(peer) = local_peer { peers.push(peer); }
        let added = session.add_torrent(AddTorrent::from_bytes(listed.torrent_bytes), Some(AddTorrentOptions {
            output_folder: Some(output_folder), overwrite: true, only_files: Some(vec![index]),
            initial_peers: (!peers.is_empty()).then_some(peers), ..Default::default()
        })).await.map_err(|error| error.to_string())?;
        let handle = added.into_handle().ok_or("Could not start the torrent")?;
        let mime = media_mime(&relative).ok_or("No playable video in torrent")?;
        {
            let mut queue = self.queue();
            if let Some(job) = queue.jobs.iter_mut().find(|job| job.summary.id == record.summary.id && job.summary.status.active()) {
                job.summary.streamable = true;
                job.summary.status = Status::Downloading;
                job.summary.total = Some(total);
                queue.media[usize::from(record.summary.transient)] = Some((record.summary.id.clone(), ActiveTorrentMedia {
                    handle: handle.clone(), file_index: index, length: total, mime,
                }));
            }
        }
        let mut measure = None;
        let mut next_save = Instant::now();
        loop {
            let stats = handle.stats();
            if let Some(error) = stats.error { return Err(error); }
            let received = stats.file_progress.get(index).copied().unwrap_or(0).min(total);
            let peers = stats.live.as_ref().map(|live| TorrentPeers {
                connected: live.snapshot.peer_stats.live,
                seeders: live.snapshot.peer_stats.live_seeders,
                uploaded: stats.uploaded_bytes,
            });
            let now = Instant::now();
            let speed = measure.map(|(bytes, at): (u64, Instant)| {
                (received.saturating_sub(bytes) as f64 / now.duration_since(at).as_secs_f64().max(0.001)) as u64
            });
            measure = Some((received, now));
            {
                let mut queue = self.queue();
                if let Some(job) = queue.jobs.iter_mut().find(|job| job.summary.id == record.summary.id && job.summary.status.active()) {
                    job.summary.status = Status::Downloading;
                    job.summary.received = received;
                    job.summary.total = Some(total);
                    job.summary.speed = speed;
                    job.summary.peers = peers;
                }
                if !record.summary.transient && now >= next_save {
                    self.save(&queue.jobs)?;
                    next_save = now + Duration::from_secs(5);
                }
            }
            if stats.finished { break; }
            tokio::time::sleep(Duration::from_millis(550)).await;
        }
        let path = checked_file(output, &output.join(relative), Some(total))?;
        OpenOptions::new().write(true).open(&path).and_then(|file| file.sync_all()).map_err(io_text)?;
        Ok(path)
    }
}

fn io_text(error: io::Error) -> String { error.to_string() }

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = path.with_extension("writing");
    let mut file = File::create(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temp, path)
}

fn valid_record(record: &JobRecord) -> bool {
    !record.summary.id.is_empty() && record.summary.id.len() < 64
        && record.summary.id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
        && record.summary.folder.is_absolute()
        && record.output.parent() == Some(record.summary.folder.as_path())
        && record.summary.path.as_ref().is_none_or(|path| path.starts_with(&record.output))
}

fn public_tracker(input: &str) -> Option<Url> {
    let url = Url::parse(input).ok()?;
    if !matches!(url.scheme(), "http" | "https" | "udp") || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let host = url.host_str()?.trim_matches(['[', ']']).trim_end_matches('.');
    if !host.contains('.') && !host.contains(':') || host.eq_ignore_ascii_case("localhost")
        || host.to_ascii_lowercase().ends_with(".localhost") || host.to_ascii_lowercase().ends_with(".local") {
        return None;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) if ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_broadcast() ||
            ip.is_documentation() || ip.is_unspecified() || ip.is_multicast() => return None,
        Ok(IpAddr::V6(ip)) if ip.is_loopback() || ip.is_unspecified() || ip.is_unique_local() ||
            ip.is_unicast_link_local() || ip.is_multicast() || ip.to_ipv4_mapped().is_some() => return None,
        _ => {}
    }
    Some(url)
}

fn clean_media(mut media: TorrentMedia) -> Option<TorrentMedia> {
    if !matches!(media.media_type.as_str(), "movie" | "series") { return None; }
    let text = |value: String| value.trim().chars().filter(|ch| !ch.is_control()).take(240).collect::<String>();
    let art = |value: String| {
        if value.len() > 2048 { return None; }
        let url = public_tracker(&value)?;
        (url.scheme() == "https").then(|| url.to_string())
    };
    media.title = text(media.title);
    if media.title.is_empty() { return None; }
    media.release_info = media.release_info.map(text);
    media.episode_title = media.episode_title.map(text);
    media.poster = media.poster.and_then(art);
    media.background = media.background.and_then(art);
    media.logo = media.logo.and_then(art);
    media.thumbnail = media.thumbnail.and_then(art);
    Some(media)
}

const ARTWORK_EXTENSIONS: [&str; 4] = ["jpg", "png", "webp", "gif"];

fn artwork_cache_path(root: &Path, url: &str, extension: &str) -> PathBuf {
    root.join(format!("{:x}.{extension}", Sha256::digest(url.as_bytes())))
}

fn cached_artwork(root: &Path, url: &str) -> Option<PathBuf> {
    let directory = fs::symlink_metadata(root).ok()?;
    if !directory.is_dir() || reparse(&directory) { return None; }
    ARTWORK_EXTENSIONS.iter().map(|extension| artwork_cache_path(root, url, extension)).find(|path|
        fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && !reparse(&meta)))
}

fn prune_artwork_cache(root: &Path, jobs: &[JobRecord]) {
    let Ok(directory) = fs::symlink_metadata(root) else { return; };
    if !directory.is_dir() || reparse(&directory) { return; }
    let kept: std::collections::HashSet<_> = jobs.iter().filter_map(|job| job.summary.media.as_ref()).flat_map(|media|
        [&media.poster, &media.background, &media.logo, &media.thumbnail].into_iter().flatten().map(|source| format!("{:x}", Sha256::digest(source.as_bytes())))
    ).collect();
    let Ok(entries) = fs::read_dir(root) else { return; };
    for entry in entries.flatten() {
        let filename = entry.file_name();
        let Some((key, ext)) = filename.to_str().and_then(|name| name.rsplit_once('.')) else { continue; };
        if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) { continue; }
        if (ext.starts_with("writing-") || ARTWORK_EXTENSIONS.contains(&ext) && !kept.contains(key))
            && fs::symlink_metadata(entry.path()).is_ok_and(|metadata| metadata.is_file() && !reparse(&metadata)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub(crate) fn public_artwork_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [first, second, third, _] = ip.octets();
            first != 0 && first < 224 && !ip.is_private() && !ip.is_loopback()
                && !ip.is_link_local() && !ip.is_documentation()
                && !(first == 100 && (64..128).contains(&second))
                && !(first == 192 && ((second == 0 && third == 0) || (second == 88 && third == 99)))
                && !(first == 198 && (second == 18 || second == 19))
        }
        IpAddr::V6(ip) => {
            let [first, second, ..] = ip.segments();
            (0x2000..0x4000).contains(&first)
                && !(first == 0x2001 && (second < 0x200 || second == 0xdb8))
                && first != 0x2002 && !(first == 0x3fff && second < 0x1000)
        }
    }
}

pub(crate) async fn public_media_response(address: &str, method: reqwest::Method, range: Option<&str>, timeout: Option<Duration>) -> Option<reqwest::Response> {
    let mut url = public_tracker(address)?;
    for _ in 0..4 {
        if url.scheme() != "https" { return None; }
        let host = url.host_str()?.trim_matches(['[', ']']);
        let port = url.port_or_known_default()?;
        let addresses: Vec<_> = tokio::time::timeout(Duration::from_secs(4), tokio::net::lookup_host((host, port)))
            .await.ok()?.ok()?.collect();
        if addresses.is_empty() || addresses.iter().any(|address| !public_artwork_ip(address.ip())) { return None; }
        let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(8)).read_timeout(Duration::from_secs(20)).https_only(true).no_proxy()
            .user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (public media)"))
            .redirect(reqwest::redirect::Policy::none()).resolve_to_addrs(host, &addresses).build().ok()?;
        let mut request = http.request(method.clone(), url.clone()).header(reqwest::header::ACCEPT_ENCODING, "identity");
        if let Some(timeout) = timeout { request = request.timeout(timeout); }
        if let Some(value) = range { request = request.header(reqwest::header::RANGE, value); }
        let response = request.send().await.ok()?;
        if response.status().is_redirection() {
            url = public_tracker(url.join(response.headers().get(reqwest::header::LOCATION)?.to_str().ok()?).ok()?.as_str())?;
            continue;
        }
        return Some(response);
    }
    None
}

pub(crate) async fn fetch_artwork_bytes(address: &str) -> Option<(Vec<u8>, &'static str)> {
    const MAX_BYTES: usize = 6 * 1024 * 1024;
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let _permit = SLOTS.acquire().await.ok()?;
    let mut response = public_media_response(address, reqwest::Method::GET, None, Some(Duration::from_secs(12))).await?;
    if !response.status().is_success() || response.content_length().is_some_and(|size| size > MAX_BYTES as u64) { return None; }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > MAX_BYTES { return None; }
        bytes.extend_from_slice(&chunk);
    }
    let (width, height, mime) = crate::artwork_providers::image_size(&bytes)?;
    if u64::from(width) * u64::from(height) > 40_000_000 { return None; }
    let extension = match mime { "image/jpeg" => "jpg", "image/png" => "png", "image/webp" => "webp", "image/gif" => "gif", _ => return None };
    Some((bytes, extension))
}

#[cfg(test)]
#[test]
fn direct_artwork_allows_only_public_image_destinations() {
    for address in ["0.1.2.3", "100.65.2.1", "127.0.0.1", "172.20.2.1", "169.254.7.1",
        "192.168.1.5", "198.18.0.1", "224.3.2.1", "240.0.1.1", "::1", "::ffff:127.0.0.1",
        "fc00::a", "2001:db8::2", "2002:7f00:1::1"] {
        assert!(!public_artwork_ip(address.parse().unwrap()));
    }
    for address in ["93.184.216.34", "2606:4700:4700::1111"] {
        assert!(public_artwork_ip(address.parse().unwrap()));
    }
}

#[tauri::command]
pub async fn cinema_library_poster(address: String) -> Result<tauri::ipc::Response, String> {
    let (bytes, _) = fetch_artwork_bytes(&address).await.ok_or("Poster unavailable")?;
    Ok(tauri::ipc::Response::new(bytes))
}

async fn store_artwork(root: &Path, address: &str) -> Option<()> {
    if cached_artwork(root, address).is_some() { return Some(()); }
    let (bytes, extension) = fetch_artwork_bytes(address).await?;
    let path = artwork_cache_path(root, address, extension);
    let part = path.with_extension(format!("writing-{}", NEXT_JOB.fetch_add(1, Ordering::Relaxed)));
    let folder = root.to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        fs::create_dir_all(&folder).ok()?;
        if reparse(&fs::symlink_metadata(&folder).ok()?) { return None; }
        let result = (|| {
            let mut file = OpenOptions::new().create_new(true).write(true).open(&part).ok()?;
            file.write_all(&bytes).ok()?;
            file.sync_all().ok()?;
            drop(file);
            fs::rename(&part, &path).ok()
        })();
        if result.is_none() { let _ = fs::remove_file(part); }
        result
    }).await.ok()?
}

fn valid_hash(value: &str) -> bool {
    (value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        || (value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'2'..=b'7')))
}

fn magnet_of(request: &TorrentRequest) -> Result<String, String> {
    let incoming = request.magnet.as_ref().filter(|value| value.len() <= 8192).and_then(|value| Url::parse(value).ok())
        .filter(|url| url.scheme() == "magnet");
    let from_magnet = incoming.as_ref().and_then(|url| url.query_pairs().find_map(|(key, value)| {
        (key == "xt").then(|| value.strip_prefix("urn:btih:").filter(|value| valid_hash(value)).map(str::to_owned)).flatten()
    }));
    let hash = request.info_hash.as_deref().filter(|value| valid_hash(value)).or(from_magnet.as_deref())
        .ok_or("Invalid torrent source")?;
    let mut magnet = Url::parse("magnet:?").expect("valid magnet base");
    let mut query = magnet.query_pairs_mut();
    query.append_pair("xt", &format!("urn:btih:{}", hash.to_ascii_lowercase()));
    let provided = request.trackers.as_deref().unwrap_or_default().iter().take(32).map(String::as_str);
    let embedded = incoming.as_ref().into_iter().flat_map(Url::query_pairs)
        .filter(|(key, _)| key == "tr").take(32).map(|(_, value)| value.into_owned());
    let mut seen = std::collections::HashSet::new();
    for tracker in provided.map(str::to_owned).chain(embedded).take(32) {
        if tracker.len() <= 2048 {
            if let Some(url) = public_tracker(&tracker) {
                if seen.insert(url.clone()) { query.append_pair("tr", url.as_str()); }
            }
        }
    }
    drop(query);
    Ok(magnet.to_string())
}

fn safe_label(title: &str) -> String {
    let name: String = title.chars().take(60)
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let name = name.trim_matches([' ', '.']);
    if name.is_empty() { "Cinema".into() } else { name.into() }
}

fn reparse(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() { return true; }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 { return true; }
    }
    false
}

fn streaming_folder(data_dir: &Path, create: bool) -> Result<PathBuf, String> {
    if create && !data_dir.exists() { fs::create_dir_all(data_dir).map_err(io_text)?; }
    let metadata = fs::symlink_metadata(data_dir).map_err(io_text)?;
    if !metadata.is_dir() || reparse(&metadata) { return Err("Invalid Cinema storage".into()); }
    let parent = fs::canonicalize(data_dir).map_err(io_text)?;
    let folder = parent.join("stream-cache");
    if create && !folder.exists() {
        match fs::create_dir(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_text(error)),
        }
    }
    let metadata = fs::symlink_metadata(&folder).map_err(io_text)?;
    if !metadata.is_dir() || reparse(&metadata) { return Err("Invalid streaming cache".into()); }
    let canonical = fs::canonicalize(folder).map_err(io_text)?;
    if canonical.parent() != Some(parent.as_path()) { return Err("Invalid streaming cache".into()); }
    Ok(canonical)
}

fn remove_cached_stream(folder: &Path, id: &str) {
    if id.is_empty() || id.len() >= 64 || !id.bytes().all(|value| value.is_ascii_hexdigit() || value == b'-') { return; }
    let path = folder.join(format!("Aster-stream-{id}"));
    if fs::symlink_metadata(&path).ok().is_some_and(|metadata| metadata.is_dir() && !reparse(&metadata)) {
        let _ = fs::remove_dir_all(path);
    }
}

fn safe_output(record: &JobRecord) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(&record.output).map_err(io_text)?;
    if !metadata.is_dir() || reparse(&metadata) { return Err("Invalid download folder".into()); }
    let folder = fs::canonicalize(&record.summary.folder).map_err(io_text)?;
    let output = fs::canonicalize(&record.output).map_err(io_text)?;
    if output.parent() != Some(folder.as_path()) { return Err("Invalid download folder".into()); }
    Ok(output)
}

fn safe_relative(output: &Path, relative: &Path) -> bool {
    let mut destination = output.to_owned();
    if relative.as_os_str().is_empty() { return false; }
    for component in relative.components() {
        let Component::Normal(name) = component else { return false; };
        let Some(name) = name.to_str() else { return false; };
        if name.ends_with(['.', ' ']) || name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)) {
            return false;
        }
        let stem = name.split('.').next().unwrap_or_default().to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|suffix| matches!(suffix, "1"|"2"|"3"|"4"|"5"|"6"|"7"|"8"|"9"|"¹"|"²"|"³")) {
            return false;
        }
        destination.push(name);
        match fs::symlink_metadata(&destination) {
            Ok(meta) if reparse(&meta) => return false,
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    true
}

fn media_mime(path: &Path) -> Option<&'static str> {
    Some(match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "mpeg" | "mpg" => "video/mpeg",
        "ts" | "m2ts" => "video/mp2t",
        "ogv" => "video/ogg",
        _ => return None,
    })
}

fn select_file<Buffer: AsRef<[u8]>>(info: &ValidatedTorrentMetaV1Info<Buffer>, requested: Option<usize>, output: &Path) -> Result<(usize, PathBuf, u64), String> {
    let mut selected = None;
    let mut names = std::collections::HashSet::new();
    for (index, file) in info.iter_file_details().enumerate() {
        let attrs = file.attrs();
        if attrs.padding { continue; }
        let path = file.filename.to_pathbuf();
        if attrs.symlink || !safe_relative(output, &path) || !names.insert(path.to_string_lossy().to_lowercase()) {
            return Err("Unsafe filename in torrent".into());
        }
        if file.len == 0 || attrs.executable || media_mime(&path).is_none() { continue; }
        if requested == Some(index) || (requested.is_none() && selected.as_ref().is_none_or(|(_, _, size)| file.len > *size)) {
            selected = Some((index, path, file.len));
        }
    }
    selected.ok_or_else(|| "No playable video in torrent".into())
}

fn checked_file(output: &Path, path: &Path, length: Option<u64>) -> Result<PathBuf, String> {
    let relative = path.strip_prefix(output).map_err(|_| "Invalid download path")?;
    if !safe_relative(output, relative) { return Err("Invalid download path".into()); }
    let path = fs::canonicalize(path).map_err(io_text)?;
    let metadata = fs::metadata(&path).map_err(io_text)?;
    if !path.starts_with(output) || !metadata.is_file() || length.is_some_and(|length| metadata.len() != length) {
        return Err("Downloaded video is unavailable".into());
    }
    Ok(path)
}

const DELETE_UNVERIFIED: &str = "cinema-delete-unverified";

fn delete_download_file(record: &JobRecord, data_dir: &Path) -> Result<(), String> {
    let title = format!("{} - {}", safe_label(&record.summary.title), record.summary.id);
    if record.summary.transient || !valid_record(record) || record.output.file_name().and_then(|name| name.to_str()) != Some(title.as_str()) {
        return Err(DELETE_UNVERIFIED.into());
    }
    if !fs::canonicalize(&record.summary.folder).is_ok_and(|parent| parent.is_dir()) {
        return Err(DELETE_UNVERIFIED.into());
    }
    let output = match fs::symlink_metadata(&record.output) {
        Ok(_) => safe_output(record).map_err(|_| DELETE_UNVERIFIED.to_owned())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io_text(error)),
    };
    let cached = data_dir.join(format!("{}.torrent", record.summary.id));
    let relative = match fs::symlink_metadata(&cached) {
        Ok(metadata) if metadata.is_file() && !reparse(&metadata) && metadata.len() <= MAX_METADATA => {
            let mut bytes = Vec::new();
            File::open(&cached).and_then(|file| file.take(MAX_METADATA + 1).read_to_end(&mut bytes)).map_err(io_text)?;
            if bytes.len() as u64 > MAX_METADATA { return Err(DELETE_UNVERIFIED.into()); }
            let torrent = torrent_from_bytes(&bytes).map_err(|_| DELETE_UNVERIFIED.to_owned())?;
            if Magnet::parse(&record.magnet).ok().and_then(|magnet| magnet.as_id20()) != Some(torrent.info_hash) {
                return Err(DELETE_UNVERIFIED.into());
            }
            let info = torrent.info.data.validate().map_err(|_| DELETE_UNVERIFIED.to_owned())?;
            let (_, path, _) = select_file(&info, record.file_idx, &output).map_err(|_| DELETE_UNVERIFIED.to_owned())?;
            Some(path)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Some(path) = &record.summary.path {
                Some(path.strip_prefix(&record.output).map_err(|_| DELETE_UNVERIFIED.to_owned())?.to_owned())
            } else if record.summary.received > 0 || record.summary.total.is_some() {
                return Err(DELETE_UNVERIFIED.into());
            } else { None }
        }
        _ => return Err(DELETE_UNVERIFIED.into()),
    };

    if let Some(relative) = relative {
        if !safe_relative(&output, &relative) || media_mime(&relative).is_none() {
            return Err(DELETE_UNVERIFIED.into());
        }
        let path = output.join(relative);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() && !reparse(&metadata) => {
                let owned = checked_file(&output, &path, None).map_err(|_| DELETE_UNVERIFIED.to_owned())?;
                fs::remove_file(owned).map_err(io_text)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            _ => return Err(DELETE_UNVERIFIED.into()),
        }
        let mut parent = path.parent().filter(|parent| *parent != output);
        while let Some(directory) = parent {
            if fs::remove_dir(directory).is_err() { break; }
            parent = directory.parent().filter(|next| *next != output);
        }
    }
    let _ = fs::remove_dir(output);
    Ok(())
}

struct DownloadDeletion {
    downloads: CinemaDownloads,
    id: String,
}

impl Drop for DownloadDeletion {
    fn drop(&mut self) { self.downloads.queue().deleting.remove(&self.id); }
}

impl CinemaDownloads {
    async fn delete_download(&self, id: String) -> Result<(), String> {
        let (record, stop) = {
            let mut queue = self.queue();
            if let Some(error) = &queue.load_error { return Err(error.clone()); }
            if queue.relocating || queue.deleting.contains(&id) { return Err("Cinema download queue is busy".into()); }
            let index = queue.jobs.iter().position(|job| job.summary.id == id && !job.summary.transient).ok_or("Unknown download")?;
            let previous = queue.jobs[index].clone();
            if previous.summary.status.active() || previous.summary.status == Status::Queued {
                let summary = &mut queue.jobs[index].summary;
                summary.status = Status::Paused;
                summary.streamable = false;
                summary.speed = None;
                summary.peers = None;
                if let Err(error) = self.save(&queue.jobs) {
                    queue.jobs[index] = previous;
                    return Err(error);
                }
            }
            queue.deleting.insert(id.clone());
            let stop = queue.active.iter().flatten().find(|(active, _)| active == &id).map(|(_, stop)| stop.clone());
            (queue.jobs[index].clone(), stop)
        };
        let deletion = DownloadDeletion { downloads: self.clone(), id };
        if let Some(stop) = stop {
            let _ = stop.send(true);
            tokio::time::timeout(Duration::from_secs(20), stop.closed()).await.map_err(|_| "Could not stop download")?;
        }
        tauri::async_runtime::spawn_blocking(move || {
            let downloads = &deletion.downloads;
            delete_download_file(&record, &downloads.0.data_dir)?;
            {
                let mut queue = downloads.queue();
                let next = queue.jobs.iter().filter(|job| job.summary.id != deletion.id).cloned().collect::<Vec<_>>();
                downloads.save(&next)?;
                queue.jobs = next;
            }
            let _ = fs::remove_file(downloads.0.data_dir.join(format!("{}.torrent", deletion.id)));
            Ok(())
        }).await.map_err(|_| "Could not delete download".to_owned())?
    }
}

struct Relocation<'a>(&'a CinemaDownloads);

impl Drop for Relocation<'_> {
    fn drop(&mut self) {
        self.0.queue().relocating = false;
        self.0.0.change[0].notify_one();
    }
}

struct StagedDownload {
    record: JobRecord,
    source: PathBuf,
    files: Vec<(PathBuf, [u8; 32])>,
    directories: Vec<PathBuf>,
    keep_destination: bool,
}

impl Drop for StagedDownload {
    fn drop(&mut self) {
        if !self.keep_destination && safe_output(&self.record).is_ok() {
            let _ = fs::remove_dir_all(&self.record.output);
        }
    }
}

impl StagedDownload {
    fn remove_verified_originals(&self) {
        if !fs::symlink_metadata(&self.source).is_ok_and(|metadata| metadata.is_dir() && !reparse(&metadata))
            || !fs::canonicalize(&self.source).is_ok_and(|path| path == self.source) { return; }
        for (relative, digest) in &self.files {
            if !safe_relative(&self.source, relative) || !safe_relative(&self.record.output, relative) { continue; }
            let path = self.source.join(relative);
            if hash_file(&path).ok().as_ref() == Some(digest)
                && hash_file(&self.record.output.join(relative)).ok().as_ref() == Some(digest) {
                let _ = fs::remove_file(path);
            }
        }
        for relative in self.directories.iter().rev() {
            if safe_relative(&self.source, relative) { let _ = fs::remove_dir(self.source.join(relative)); }
        }
        let _ = fs::remove_dir(&self.source);
    }
}

fn hash_file(path: &Path) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hash.finalize().into())
}

fn stage_download(record: &JobRecord, folder: &Path) -> Result<StagedDownload, String> {
    let source = safe_output(record)?;
    if folder.starts_with(&source) { return Err("Invalid download folder".into()); }
    let target = folder.join(source.file_name().ok_or("Invalid download folder")?);
    fs::create_dir(&target).map_err(io_text)?;
    let mut record = record.clone();
    record.summary.folder = folder.to_owned();
    record.summary.path = record.summary.path.as_ref().and_then(|file| file.strip_prefix(&source).ok()).map(|file| target.join(file));
    record.output = target.clone();
    let mut stage = StagedDownload { record, source, files: Vec::new(), directories: Vec::new(), keep_destination: false };
    let mut relative = vec![PathBuf::new()];
    while let Some(directory) = relative.pop() {
        for entry in fs::read_dir(stage.source.join(&directory)).map_err(io_text)? {
            let entry = entry.map_err(io_text)?;
            let path = directory.join(entry.file_name());
            if !safe_relative(&stage.source, &path) || !safe_relative(&target, &path) { return Err("Invalid download path".into()); }
            let metadata = fs::symlink_metadata(entry.path()).map_err(io_text)?;
            if metadata.is_dir() {
                fs::create_dir(target.join(&path)).map_err(io_text)?;
                stage.directories.push(path.clone());
                relative.push(path);
            } else if metadata.is_file() {
                let destination = target.join(&path);
                let mut output = OpenOptions::new().create_new(true).write(true).open(&destination).map_err(io_text)?;
                let mut input = File::open(entry.path()).map_err(io_text)?;
                let length = io::copy(&mut input, &mut output).map_err(io_text)?;
                output.sync_all().map_err(io_text)?;
                let digest = hash_file(&entry.path()).map_err(io_text)?;
                if length != metadata.len() || hash_file(&destination).map_err(io_text)? != digest {
                    return Err("cinema-relocation-verify".into());
                }
                stage.files.push((path, digest));
            } else { return Err("Invalid download path".into()); }
        }
    }
    if stage.record.summary.status == Status::Complete {
        let path = stage.record.summary.path.as_deref().ok_or("Downloaded video is unavailable")?;
        checked_file(&target, path, stage.record.summary.total)?;
    }
    Ok(stage)
}

#[tauri::command]
pub async fn cinema_torrent_relocate(app: AppHandle, downloads: State<'_, CinemaDownloads>, folder: String) -> Result<String, String> {
    let downloads = downloads.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let destination = Path::new(folder.trim());
        if !destination.is_absolute() { return Err("Invalid download folder".into()); }
        let canonical = fs::canonicalize(destination).map_err(io_text)?;
        if !canonical.is_dir() { return Err("Invalid download folder".into()); }
        let display = destination.to_str().ok_or("Invalid download folder")?.to_owned();
        downloads.relocate(&canonical, || {
            let state = app.state::<crate::store::AppState>();
            let mut user = state.user.lock().unwrap();
            let previous = user.settings.aster.clone();
            let preferences = user.settings.aster.get_or_insert_with(|| serde_json::json!({}));
            let values = preferences.as_object_mut().ok_or("Invalid settings")?;
            values.insert("cinemaDownloadFolder".into(), serde_json::json!(&display));
            if let Err(error) = state.save_user_checked(&user) {
                user.settings.aster = previous;
                return Err(error);
            }
            Ok(())
        })?;
        Ok(display)
    }).await.map_err(|_| "Could not move Cinema downloads".to_owned())?
}

#[tauri::command]
pub async fn cinema_torrent_enqueue(downloads: State<'_, CinemaDownloads>, request: TorrentRequest) -> Result<TorrentJob, String> {
    let magnet = magnet_of(&request)?;
    let folder = if request.transient {
        streaming_folder(&downloads.0.data_dir, true)?
    } else {
        let destination = Path::new(request.folder.as_deref().unwrap_or("").trim());
        if !destination.is_absolute() { return Err("Invalid download folder".into()); }
        fs::canonicalize(destination).map_err(io_text)?
    };
    if !folder.is_dir() { return Err("Invalid download folder".into()); }
    let title: String = request.title.trim().chars().take(240).collect();
    if title.is_empty() { return Err("Missing download title".into()); }
    let summary = {
        let mut queue = downloads.queue();
        if !request.transient {
            if let Some(error) = &queue.load_error { return Err(error.clone()); }
            if queue.relocating { return Err("Cinema download folder is being changed".into()); }
        }
        if let Some(existing) = queue.jobs.iter().find(|record| record.magnet == magnet && record.file_idx == request.file_idx && record.summary.transient == request.transient && record.summary.folder == folder) {
            if queue.deleting.contains(&existing.summary.id) { return Err("Cinema download queue is busy".into()); }
            downloads.wake();
            return Ok(existing.summary.clone());
        }
        if request.transient && queue.jobs.iter().any(|record| record.summary.transient) {
            return Err("A Cinema stream is already open".into());
        }
        if !request.transient && queue.jobs.iter().filter(|job| !job.summary.transient).count() >= MAX_JOBS {
            return Err("The Cinema download queue is full".into());
        }
        let serial = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
        let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let id = format!("{time:x}-{serial:x}");
        let output = folder.join(if request.transient { format!("Aster-stream-{id}") } else { format!("{} - {id}", safe_label(&title)) });
        fs::create_dir(&output).map_err(io_text)?;
        let summary = TorrentJob {
            id, title, folder, status: Status::Queued, transient: request.transient, received: 0, streamable: false, total: None, path: None, speed: None, error: None,
            media_id: request.media_id, video_id: request.video_id,
            media: if request.transient { None } else { request.media.and_then(clean_media) }, artwork: None, peers: None,
        };
        queue.jobs.push(JobRecord { summary: summary.clone(), output: output.clone(), magnet, file_idx: request.file_idx });
        if !request.transient {
            if let Err(error) = downloads.save(&queue.jobs) {
                queue.jobs.pop();
                let _ = fs::remove_dir(&output);
                return Err(error);
            }
        }
        summary
    };
    downloads.prefetch_artwork(&summary);
    downloads.wake();
    Ok(summary)
}

#[tauri::command]
pub fn cinema_torrent_telemetry(downloads: State<'_, CinemaDownloads>, id: String) -> Option<TorrentJob> {
    downloads.telemetry(&id)
}

#[derive(Serialize)]
pub struct CinemaMpvTarget {
    wid: String,
    file: Option<String>,
}

/// Embed mpv in Aster's main window, even while that window hosts another webview.
/// A local target may only refer to a completed download in this queue.
#[cfg(windows)]
#[tauri::command]
pub async fn cinema_mpv_target(webview: tauri::Webview, downloads: State<'_, CinemaDownloads>, id: Option<String>) -> Result<Option<CinemaMpvTarget>, String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetWindowThreadProcessId, GA_ROOT};
    let window = webview.window();
    if webview.label() != "main" || window.label() != "main"
        || !webview.url().is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https") && url.host_str() == Some("tauri.localhost")
                && url.port().is_none() && url.username().is_empty() && url.password().is_none()
                && matches!(url.path(), "/" | "/index.html")
        })
        || id.as_ref().is_some_and(|id| id.is_empty() || id.len() > 96
            || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    {
        return Ok(None);
    }
    let Ok(handle) = window.hwnd() else { return Ok(None) };
    let hwnd = handle.0;
    // mpv expects a positive unsigned 32-bit Windows window ID, even in a 64-bit build.
    let wid = hwnd as usize as u32;
    let mut owner = 0;
    if wid == 0 || unsafe { GetWindowThreadProcessId(hwnd, &mut owner) } == 0
        || owner != std::process::id() || unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd
    {
        return Ok(None);
    }
    let file = if let Some(id) = id {
        let downloads = downloads.inner().clone();
        let resolved = tauri::async_runtime::spawn_blocking(move || {
            if downloads.telemetry(&id)?.transient { return None; }
            let (path, _) = downloads.completed_media(&id)?;
            path.into_os_string().into_string().ok()
        }).await.ok().flatten();
        let Some(file) = resolved else { return Ok(None) };
        Some(file)
    } else { None };
    Ok(Some(CinemaMpvTarget { wid: wid.to_string(), file }))
}

#[tauri::command]
pub async fn cinema_torrent_jobs(app: AppHandle, downloads: State<'_, CinemaDownloads>) -> Result<Vec<TorrentJob>, String> {
    let records = {
        let queue = downloads.queue();
        if let Some(error) = &queue.load_error { return Err(error.clone()); }
        queue.jobs.clone()
    };
    downloads.wake();
    let scope = app.asset_protocol_scope();
    let artwork_root = downloads.0.data_dir.join("artwork");
    Ok(records.into_iter().map(|record| {
        let mut summary = record.summary.clone();
        if let Some(media) = &summary.media {
            let path = |source: Option<&str>| {
                let path = cached_artwork(&artwork_root, source?)?;
                scope.allow_file(&path).ok()?;
                Some(path)
            };
            summary.artwork = Some(TorrentArtwork {
                poster: path(media.poster.as_deref()), background: path(media.background.as_deref()),
                logo: path(media.logo.as_deref()), thumbnail: path(media.thumbnail.as_deref()),
            });
        }
        if let Some(path) = &summary.path {
            let approved = safe_output(&record).and_then(|output| checked_file(&output, path, summary.total))
                .and_then(|path| scope.allow_file(&path).map(|()| path).map_err(|error| error.to_string()));
            match approved {
                Ok(path) => summary.path = Some(path),
                Err(_) => {
                    summary.status = Status::Error;
                    summary.streamable = false;
                    summary.path = None;
                    summary.error = Some("Downloaded video is unavailable".into());
                }
            }
        }
        summary
    }).collect())
}

#[tauri::command]
pub async fn cinema_torrent_action(downloads: State<'_, CinemaDownloads>, id: String, action: String) -> Result<(), String> {
    if action == "delete" { return downloads.delete_download(id).await; }
    {
        let mut queue = downloads.queue();
        if queue.deleting.contains(&id) { return Err("Cinema download queue is busy".into()); }
        let index = queue.jobs.iter().position(|job| job.summary.id == id).ok_or("Unknown download")?;
        let transient = queue.jobs[index].summary.transient;
        if !transient {
            if let Some(error) = &queue.load_error { return Err(error.clone()); }
            if queue.relocating { return Err("Cinema download folder is being changed".into()); }
        }
        let previous = queue.jobs.clone();
        let job = &mut queue.jobs[index];
        let operation = if action == "cancel" {
            // A stale confirmation must leave a completed download in the library.
            if transient || matches!(job.summary.status, Status::Complete | Status::Error) { return Ok(()); }
            "remove"
        } else { action.as_str() };
        match operation {
            "pause" if job.summary.status.active() || job.summary.status == Status::Queued => {
                job.summary.status = Status::Paused;
                job.summary.speed = None;
                job.summary.peers = None;
                job.summary.streamable = false;
            }
            "resume" if matches!(job.summary.status, Status::Paused | Status::Error | Status::Complete) => {
                job.summary.status = Status::Queued;
                job.summary.error = None;
                job.summary.path = None;
                job.summary.streamable = false;
            }
            "remove" => { queue.jobs.remove(index); }
            "pause" | "resume" => return Ok(()),
            _ => return Err("Unknown download action".into()),
        }
        if !transient {
            if let Err(error) = downloads.save(&queue.jobs) {
                queue.jobs = previous;
                return Err(error);
            }
        }
        if matches!(operation, "pause" | "remove") {
            if let Some((_, stop)) = queue.active.iter().flatten().find(|(active_id, _)| active_id == &id) {
                let _ = stop.send(true);
            } else if operation == "remove" && previous[index].summary.transient {
                remove_cached_stream(&previous[index].summary.folder, &id);
            }
        }
        if operation == "remove" { let _ = fs::remove_file(downloads.0.data_dir.join(format!("{id}.torrent"))); }
    }
    downloads.wake();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_returns_only_the_selected_jobs_current_in_memory_counters() {
        let root = std::env::temp_dir().join(format!("aster-telemetry-test-{}-{}", std::process::id(), NEXT_JOB.fetch_add(1, Ordering::Relaxed)));
        let downloads = CinemaDownloads::new(&root);
        for (id, received) in [("a", 100), ("b", 200)] {
            let summary = serde_json::from_value(serde_json::json!({
                "id": id, "title": id, "folder": root, "status":"downloading", "received":received,
                "speed":42, "peers":{"connected":3,"seeders":1,"uploaded":12}
            })).unwrap();
            downloads.queue().jobs.push(JobRecord { summary, output: root.join(id), magnet: String::new(), file_idx: None });
        }
        let first = downloads.telemetry("b").unwrap();
        assert_eq!(first.received, 200);
        assert_eq!(first.peers.unwrap().connected, 3);
        downloads.queue().jobs[1].summary.received = 345;
        assert_eq!(downloads.telemetry("b").unwrap().received, 345);
        assert_eq!(downloads.telemetry("a").unwrap().received, 100);
        assert!(downloads.telemetry("unknown").is_none());
        assert!(!root.exists());
    }

    #[tokio::test]
    async fn deletes_one_download_after_its_worker_stops() {
        let temp = fs::canonicalize(std::env::temp_dir()).unwrap();
        let root = temp.join(format!("aster-cinema-delete-{}-{}", std::process::id(), NEXT_JOB.fetch_add(1, Ordering::Relaxed)));
        let folder = root.join("downloads");
        fs::create_dir_all(&folder).unwrap();
        let folder = fs::canonicalize(folder).unwrap();
        let downloads = CinemaDownloads::new(&root);
        let mut records = Vec::new();
        for (id, status) in [("a1", Status::Complete), ("a2", Status::Downloading), ("a3", Status::Paused)] {
            let output = folder.join(format!("Fixture - {id}"));
            fs::create_dir(&output).unwrap();
            let path = output.join("fixture.mp4");
            fs::write(&path, b"fixture").unwrap();
            fs::write(output.join("notes.txt"), b"user data").unwrap();
            let summary = TorrentJob {
                id: id.into(), title: "Fixture".into(), folder: folder.clone(), status, transient: false, received: 7,
                streamable: status.active(), total: Some(7), path: (status == Status::Complete).then_some(path),
                error: None, speed: None, media_id: None, video_id: None, media: None, artwork: None, peers: None,
            };
            records.push(JobRecord { summary, output, magnet: "no metadata needed".into(), file_idx: None });
        }
        let mut bytes = b"d4:infod6:lengthi7e4:name11:fixture.mp412:piece lengthi16384e6:pieces20:".to_vec();
        bytes.extend([0; 20]);
        bytes.extend(b"ee");
        let torrent = torrent_from_bytes(&bytes).unwrap();
        records[1].magnet = format!("magnet:?xt=urn:btih:{}", torrent.info_hash.as_string());
        downloads.save(&records).unwrap();
        fs::write(downloads.0.data_dir.join("a2.torrent"), bytes).unwrap();
        downloads.queue().jobs = records.clone();
        let (stop, mut stopped) = watch::channel(false);
        downloads.queue().active[0] = Some(("a2".into(), stop));

        downloads.delete_download("a1".into()).await.unwrap();
        assert!(!records[0].output.join("fixture.mp4").exists());
        assert_eq!(fs::read(records[0].output.join("notes.txt")).unwrap(), b"user data");
        let finish_worker = async {
            stopped.changed().await.unwrap();
            assert!(*stopped.borrow());
            assert!(records[1].output.join("fixture.mp4").is_file());
            assert!(downloads.queue().deleting.contains("a2"));
            downloads.queue().active[0] = None;
            drop(stopped);
        };
        let (result, ()) = tokio::join!(downloads.delete_download("a2".into()), finish_worker);
        result.unwrap();
        assert!(!records[1].output.join("fixture.mp4").exists());
        assert_eq!(fs::read(records[1].output.join("notes.txt")).unwrap(), b"user data");
        assert!(!downloads.0.data_dir.join("a2.torrent").exists());
        assert_eq!(downloads.delete_download("a3".into()).await.unwrap_err(), DELETE_UNVERIFIED);
        let restored = CinemaDownloads::new(&root);
        assert_eq!(restored.queue().jobs.iter().map(|job| job.summary.id.as_str()).collect::<Vec<_>>(), ["a3"]);
        assert_eq!(fs::read(records[2].output.join("fixture.mp4")).unwrap(), b"fixture");
        assert_eq!(root.parent(), Some(temp.as_path()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn relocates_complete_and_paused_downloads_after_verification() {
        let root = std::env::temp_dir().join(format!("aster-cinema-move-{}-{}", std::process::id(), NEXT_JOB.fetch_add(1, Ordering::Relaxed)));
        let source = root.join("source");
        let target = root.join("target");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir(&target).unwrap();
        let source = fs::canonicalize(source).unwrap();
        let target = fs::canonicalize(target).unwrap();
        let downloads = CinemaDownloads::new(&root);
        for (id, status) in [("a1", Status::Complete), ("a2", Status::Paused)] {
            let output = source.join(id);
            fs::create_dir_all(output.join("season-one")).unwrap();
            let file = output.join("season-one").join("episode.mp4");
            fs::write(&file, b"fixture").unwrap();
            let summary = TorrentJob {
                id: id.into(), title: "Fixture".into(), folder: source.clone(), status, transient: false,
                received: 7, total: Some(7), streamable: false, speed: None, error: None,
                path: (status == Status::Complete).then_some(file),
                media_id: None, video_id: None, media: None, artwork: None, peers: None,
            };
            downloads.queue().jobs.push(JobRecord { summary, output, magnet: "fixture".into(), file_idx: Some(0) });
        }
        downloads.save(&downloads.queue().jobs).unwrap();
        assert_eq!(downloads.relocate(&target, || Err("simulated settings failure".into())).unwrap_err(), "simulated settings failure");
        assert!(source.join("a1/season-one/episode.mp4").is_file());
        assert!(source.join("a2/season-one/episode.mp4").is_file());
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
        assert!(CinemaDownloads::new(&root).queue().jobs.iter().all(|record| record.summary.folder == source));

        fs::create_dir(target.join("a2")).unwrap();
        assert!(downloads.relocate(&target, || panic!("collision must come before persistence")).is_err());
        assert!(!target.join("a1").exists());
        assert!(source.join("a1/season-one/episode.mp4").is_file());
        fs::remove_dir(target.join("a2")).unwrap();

        let (stop, _) = watch::channel(false);
        downloads.queue().active[0] = Some(("a1".into(), stop));
        assert_eq!(downloads.relocate(&target, || Ok(())).unwrap_err(), "cinema-relocation-busy");
        downloads.queue().active[0] = None;

        downloads.relocate(&target, || {
            assert!(source.join("a1/season-one/episode.mp4").is_file());
            assert!(source.join("a2/season-one/episode.mp4").is_file());
            Ok(())
        }).unwrap();
        assert_eq!(fs::read_dir(&source).unwrap().count(), 0);
        let restored = CinemaDownloads::new(&root);
        assert_eq!(restored.queue().jobs[1].summary.status, Status::Paused);
        assert_eq!(fs::read(restored.completed_media("a1").unwrap().0).unwrap(), b"fixture");
        assert_eq!(fs::read(target.join("a2/season-one/episode.mp4")).unwrap(), b"fixture");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn preserves_metadata_without_remote_art_and_resolves_a_cached_poster() {
        let mut media: TorrentMedia = serde_json::from_value(serde_json::json!({
            "type":"series", "title":"Episode collection", "season":2, "episode":3,
            "poster":"https://images.example/poster.jpg", "background":"https://127.0.0.1/bad.jpg", "episodeTitle":"A chapter",
        })).unwrap();
        media = clean_media(media).unwrap();
        assert!(media.background.is_none());
        assert_eq!(media.season, Some(2));
        assert_eq!(media.episode, Some(3));
        assert_eq!(media.episode_title.as_deref(), Some("A chapter"));
        let root = std::env::temp_dir().join(format!("aster-cinema-art-{}-{}", std::process::id(), NEXT_JOB.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&root).unwrap();
        let url = media.poster.as_deref().unwrap();
        let path = artwork_cache_path(&root, url, "jpg");
        fs::write(&path, b"offline fixture").unwrap();
        assert_eq!(cached_artwork(&root, url), Some(path));
        assert_eq!(cached_artwork(&root, "https://images.example/another.jpg"), None);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn leaves_unsupported_magnet_fields_and_private_trackers_out() {
        let request = TorrentRequest {
            title: "Fixture".into(),
            folder: Some("unused".into()),
            transient: false,
            info_hash: None,
            magnet: Some(format!(
                "magnet:?xt=urn:btih:{}&x.pe=127.0.0.1%3A7&tr=udp%3A%2F%2F127.0.0.1%3A7",
                "a".repeat(40)
            )),
            trackers: Some(vec!["https://tracker.example/announce".into(), "http://10.0.0.1/a".into()]),
            file_idx: None, media_id: None, video_id: None, media: None,
        };
        let magnet = Url::parse(&magnet_of(&request).unwrap()).unwrap();
        let pairs = magnet.query_pairs().into_owned().collect::<Vec<_>>();
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0], ("xt".into(), format!("urn:btih:{}", "a".repeat(40))));
        assert_eq!(pairs[1], ("tr".into(), "https://tracker.example/announce".into()));
    }

    #[test]
    fn rejects_unsafe_windows_torrent_paths() {
        let root = Path::new("unallocated-test-folder");
        for path in ["../movie.mkv", "NUL.mp4", "folder/COM1.mkv", "track.mp4:extra",
                     "folder./movie.mp4", "C:\\windows\\clip.mkv"] {
            assert!(!safe_relative(root, Path::new(path)), "{path}");
        }
        assert!(safe_relative(root, Path::new("season/episode.mp4")));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "uses explicitly selected scratch storage and loopback sockets"]
    async fn local_torrent_pause_and_resume_recovers_the_selected_file() {
        use librqbit::{CreateTorrentOptions, ListenerOptions};
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
        let root = PathBuf::from(std::env::var_os("ASTER_TEST_SCRATCH").expect("choose scratch folder"));
        assert!(root.is_absolute());
        let root = root.join(format!("torrent-{}", SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        let seed_root = root.join("seed");
        let destination = root.join("target");
        let output = destination.join("job");
        fs::create_dir_all(&seed_root).unwrap();
        fs::create_dir_all(&output).unwrap();
        let destination = fs::canonicalize(destination).unwrap();
        let output = fs::canonicalize(output).unwrap();
        let source = seed_root.join("fixture.mp4");
        let payload: Vec<u8> = (0..1_048_576).map(|index| (index % 251) as u8).collect();
        fs::write(&source, &payload).unwrap();

        let seed = Session::new_with_opts(seed_root, SessionOptions {
            dht: None, disable_trackers: true, disable_local_service_discovery: true, ipv4_only: true,
            listen: Some(ListenerOptions { listen_addr: "127.0.0.1:0".parse().unwrap(), ..Default::default() }),
            ratelimits: librqbit::limits::LimitsConfig { upload_bps: std::num::NonZeroU32::new(76_800), download_bps: None },
            ..Default::default()
        }).await.unwrap();
        let (metadata, handle) = seed.create_and_serve_torrent(&source, CreateTorrentOptions {
            piece_length: Some(16_384), ..Default::default()
        }).await.unwrap();
        handle.wait_until_completed().await.unwrap();
        let peer = seed.listen_addr().unwrap();

        let downloads = CinemaDownloads::new(&root);
        let record = JobRecord {
            summary: TorrentJob {
                id: "a1".into(), title: "Fixture".into(), folder: destination, status: Status::Resolving, transient: false,
                received: 16384, streamable: false, total: Some(payload.len() as u64), path: None, error: None, speed: None,
                media_id: Some("fixture".into()), video_id: Some("fixture:1".into()),
                media: None, artwork: None, peers: None,
            },
            output, magnet: metadata.as_magnet().to_string(), file_idx: Some(0),
        };
        downloads.queue().jobs.push(record.clone());
        downloads.save(std::slice::from_ref(&record)).unwrap();
        write_atomic(&downloads.0.data_dir.join("a1.torrent"), &metadata.as_bytes().unwrap()).unwrap();
        fs::write(record.output.join("fixture.mp4"), &payload[..16_384]).unwrap();
        let (pause, mut stopped) = watch::channel(false);
        let interrupt = async {
            let partial = tokio::time::timeout(Duration::from_secs(12), async {
                let verified = loop {
                    let received = downloads.queue().jobs[0].summary.received;
                    if (16385..payload.len() as u64).contains(&received) { break received; }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                };
                let media = downloads.active_media("a1").expect("validated active media");
                assert_eq!(media.length, payload.len() as u64);
                let mut stream = media.handle.stream(media.file_index).await.unwrap();
                let mut bytes = [0u8; 2048];
                stream.seek(io::SeekFrom::Start(96_000)).await.unwrap();
                stream.read_exact(&mut bytes).await.unwrap();
                assert_eq!(bytes, payload[96_000..98_048]);
                verified
            }).await;
            let _ = pause.send(true);
            partial.expect("verified network progress before pause")
        };
        let (result, progress) = tokio::join!(downloads.transfer(&record, &mut stopped, Some(peer)), interrupt);
        assert!(result.is_err());
        assert!(progress > 16_384);
        let reloaded = CinemaDownloads::new(&root);
        assert_eq!(reloaded.queue().jobs[0].summary.status, Status::Queued);
        assert!(reloaded.active_media("a1").is_none());
        pause.send(false).unwrap();
        stopped.borrow_and_update();
        let path = tokio::time::timeout(Duration::from_secs(40), reloaded.transfer(&record, &mut stopped, Some(peer)))
            .await.unwrap().unwrap();
        assert_eq!(fs::read(path).unwrap(), payload);
        seed.stop().await;
    }
}
