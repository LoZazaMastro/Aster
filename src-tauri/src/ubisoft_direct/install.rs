//! Direct install from Ubisoft's CDN.
//!
//! The flow is the one YoobieRE documented and Optima proved:
//! ownership token -> download-service session -> signed URL for the manifest
//! -> signed URLs for the slices. Slices are compressed, not encrypted, and
//! carry both a compressed and a decompressed SHA-1. Files are written through
//! a `.aster-part` temp file so resume never trusts a half-written file.
//!
//! Ported from Efxlve Launcher (GPL-3.0, https://github.com/efxlve/efxlve_launcher),
//! src-tauri/src/companion/ubi_direct/install.rs.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use futures::StreamExt;
use serde::Serialize;
use sha1::{Digest, Sha1};

use super::manifest::{self, Manifest, ManifestFile, ManifestSlice};
use super::set_aside;
use super::wire;
use super::config;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallProgress {
    pub product_id: u32,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub bytes_per_second: u64,
    pub eta_seconds: u64,
    pub files_done: usize,
    pub total_files: usize,
    pub file: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallSummary {
    pub product_id: u32,
    pub name: String,
    pub install_dir: String,
    pub files: usize,
    pub bytes: u64,
    pub skipped_files: usize,
    /// What the caller records for launches and update checks.
    pub exe: String,
    pub working_dir: String,
    pub launch_args: String,
    pub install_reg: String,
    pub uplay_id: u32,
    pub manifest_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallPlan {
    pub product_id: u32,
    pub name: String,
    pub manifest: String,
    pub install_dir: String,
    pub files: usize,
    pub slices: usize,
    pub bytes: u64,
    /// Bytes the CDN actually transfers (compressed slice sizes).
    pub download_bytes: u64,
    /// The title needs Ubisoft Connect for anti-cheat / online play.
    pub client_only: bool,
    pub compression: String,
    pub slice_layout: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SliceLayout {
    V3Bucket,
    Flat,
}

impl SliceLayout {
    fn label(self) -> &'static str {
        match self {
            Self::V3Bucket => "slices_v3",
            Self::Flat => "slices",
        }
    }
}

fn slice_path(layout: SliceLayout, hash_upper: &str) -> String {
    match layout {
        SliceLayout::V3Bucket => format!(
            "slices_v3/{}/{}",
            manifest::hash_path_char(hash_upper),
            hash_upper
        ),
        SliceLayout::Flat => format!("slices/{hash_upper}"),
    }
}

fn hash_for_slice(slice: &ManifestSlice) -> String {
    if !slice.download_sha1.is_empty() {
        manifest::hex_upper(&slice.download_sha1)
    } else {
        manifest::hex_upper(&slice.content_sha1)
    }
}

fn cancel_set() -> &'static Mutex<HashSet<u32>> {
    static SET: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

fn cancel_notify() -> &'static tokio::sync::Notify {
    static NOTIFY: OnceLock<tokio::sync::Notify> = OnceLock::new();
    NOTIFY.get_or_init(tokio::sync::Notify::new)
}

/// Ask a running or queued install to stop. The part file stays on disk, so
/// the next install resumes from it.
pub(crate) fn cancel(product_id: u32) {
    if let Ok(mut set) = cancel_set().lock() {
        set.insert(product_id);
    }
    cancel_notify().notify_waiters();
}

/// Resolves immediately if `product_id` is already cancelled, or as soon as
/// `cancel(product_id)` is called.
pub(super) async fn wait_cancelled(product_id: u32) {
    loop {
        let notified = cancel_notify().notified();
        if cancelled(product_id) {
            return;
        }
        notified.await;
    }
}

/// `job`, unless the install of `product_id` is canceled first. For the steps that wait on
/// Ubisoft's servers: a cancel doesn't have to wait for them to answer or time out.
pub(crate) async fn unless_cancelled<T>(
    product_id: u32,
    job: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::select! {
        biased;
        _ = wait_cancelled(product_id) => Err(super::CANCELED.to_string()),
        result = job => result,
    }
}

/// What a slice that is tried again failed with, for the log: the reason alone, without the
/// game's file name in front of it.
fn retry_reason(error: &str) -> &str {
    error.rsplit_once(": ").map_or(error, |(_, reason)| reason)
}

pub(crate) fn clear_cancel(product_id: u32) {
    if let Ok(mut set) = cancel_set().lock() {
        set.remove(&product_id);
    }
}

pub(crate) fn cancelled(product_id: u32) -> bool {
    cancel_set()
        .lock()
        .map(|set| set.contains(&product_id))
        .unwrap_or(false)
}

fn sha1_hex(data: &[u8]) -> String {
    let mut hasher = Sha1::new();
    hasher.update(data);
    manifest::hex_upper(&hasher.finalize())
}

fn decompress(method: i32, data: &[u8]) -> Result<Vec<u8>, String> {
    if method == 3 {
        zstd::decode_all(data).map_err(|e| format!("zstd: {e}"))
    } else if method == 1 {
        let looks_zlib = data.len() >= 2 && data[0] == 0x78;
        let raw = |bytes: &[u8]| -> std::io::Result<Vec<u8>> {
            let mut out = Vec::new();
            flate2::read::DeflateDecoder::new(bytes).read_to_end(&mut out)?;
            Ok(out)
        };
        let zlib = |bytes: &[u8]| -> std::io::Result<Vec<u8>> {
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(bytes).read_to_end(&mut out)?;
            Ok(out)
        };
        let attempt = if looks_zlib {
            zlib(data).or_else(|_| raw(data))
        } else {
            raw(data).or_else(|_| zlib(data))
        };
        attempt.map_err(|e| format!("deflate: {e}"))
    } else {
        Ok(data.to_vec())
    }
}

fn verify_and_decompress(
    method: i32,
    raw: &[u8],
    slice: &ManifestSlice,
    file_name: &str,
    index: usize,
) -> Result<Vec<u8>, String> {
    if let Some(expected) = slice.download_size {
        if raw.len() as u32 != expected {
            return Err(format!(
                "integrity: {file_name} slice {index}: compressed size {} != {expected}",
                raw.len()
            ));
        }
    }
    if !slice.download_sha1.is_empty() {
        let got = sha1_hex(raw);
        let want = manifest::hex_upper(&slice.download_sha1);
        if got != want {
            return Err(format!(
                "integrity: {file_name} slice {index}: compressed sha1 {got} != {want}"
            ));
        }
    }
    let out = decompress(method, raw)?;
    if out.len() as u32 != slice.size {
        return Err(format!(
            "integrity: {file_name} slice {index}: size {} != {}",
            out.len(),
            slice.size
        ));
    }
    if !slice.content_sha1.is_empty() {
        let got = sha1_hex(&out);
        let want = manifest::hex_upper(&slice.content_sha1);
        if got != want {
            return Err(format!(
                "integrity: {file_name} slice {index}: content sha1 {got} != {want}"
            ));
        }
    }
    Ok(out)
}

async fn fetch_slice(
    client: &reqwest::Client,
    url: &str,
    slice: &ManifestSlice,
    method: i32,
    file_name: &str,
    index: usize,
) -> Result<Vec<u8>, String> {
    let mut attempt = 0u32;
    loop {
        match client.get(url).send().await {
            Ok(response) => match response.error_for_status() {
                Ok(response) => match read_slice_body(response).await {
                    Ok(bytes) => {
                        return verify_and_decompress(method, &bytes, slice, file_name, index);
                    }
                    Err(error) => {
                        attempt += 1;
                        if attempt >= 3 {
                            return Err(format!(
                                "reading {file_name} slice {index}: {error}"
                            ));
                        }
                    }
                },
                // The address is signed by Ubisoft: an error never carries it (`without_url`).
                Err(error) => {
                    attempt += 1;
                    if attempt >= 3 {
                        return Err(format!("fetching {file_name} slice {index}: {}", error.without_url()));
                    }
                }
            },
            Err(error) => {
                attempt += 1;
                if attempt >= 3 {
                    return Err(format!("fetching {file_name} slice {index}: {}", error.without_url()));
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}

/// Reads a slice chunk by chunk, refusing one far larger than any slice. Up to 16
/// slices run concurrently.
async fn read_slice_body(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    const LIMIT: usize = 64 * 1024 * 1024;
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| error.without_url().to_string())?
    {
        if body.len() + chunk.len() > LIMIT {
            return Err("slice larger than expected".to_string());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn sign_paths(
    demux: &mut wire::Demux,
    download: &mut wire::DownloadService,
    product_id: u32,
    paths: &[String],
) -> Result<Vec<String>, String> {
    let mut urls = Vec::with_capacity(paths.len());
    for chunk in paths.chunks(100) {
        let signed = download.sign(demux, product_id, chunk).await?;
        if signed.len() != chunk.len() {
            return Err(format!(
                "Ubisoft signed {} URLs for {} paths",
                signed.len(),
                chunk.len()
            ));
        }
        urls.extend(signed);
    }
    Ok(urls)
}

/// Sign a window, rebuilding the Demux socket and its ownership/download
/// services when the long-lived session drops. A large install outlives the
/// first ticket and ownership token, so both are re-minted on every retry.
async fn sign_with_reconnect(
    demux: &mut wire::Demux,
    download: &mut wire::DownloadService,
    product_id: u32,
    paths: &[String],
) -> Result<Vec<String>, String> {
    let mut last = String::new();
    for attempt in 0..3u32 {
        match sign_paths(demux, download, product_id, paths).await {
            Ok(urls) => return Ok(urls),
            Err(error) => {
                last = error;
                if attempt == 2 {
                    break;
                }
                crate::install::retry_wait(Duration::from_secs(2 + u64::from(attempt) * 2)).await;
                let (fresh, _) = super::connect_demux_for_player()
                    .await
                    .map_err(|error| format!("{last}; Demux reconnect failed: {error}"))?;
                *demux = fresh;
                let token = demux
                    .ownership_token(product_id)
                    .await
                    .map_err(|error| format!("{last}; ownership token refresh failed: {error}"))?;
                *download = demux
                    .download_service(&token)
                    .await
                    .map_err(|error| format!("{last}; download service reopen failed: {error}"))?;
            }
        }
    }
    Err(last)
}

async fn detect_layout(
    demux: &mut wire::Demux,
    download: &mut wire::DownloadService,
    product_id: u32,
    files: &[ManifestFile],
) -> SliceLayout {
    let sample = files.iter().find_map(|file| {
        file.slices
            .iter()
            .map(hash_for_slice)
            .find(|hash| !hash.is_empty())
    });
    let Some(hash) = sample else {
        return SliceLayout::V3Bucket;
    };
    let candidates = [SliceLayout::V3Bucket, SliceLayout::Flat];
    let paths: Vec<String> = candidates.iter().map(|layout| slice_path(*layout, &hash)).collect();
    let Ok(urls) = sign_paths(demux, download, product_id, &paths).await else {
        return SliceLayout::V3Bucket;
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .ok();
    let Some(client) = client else {
        return SliceLayout::V3Bucket;
    };
    for (layout, url) in candidates.iter().zip(urls.iter()) {
        if client
            .get(url)
            .send()
            .await
            .map(|response| response.status().is_success())
            .unwrap_or(false)
        {
            return *layout;
        }
    }
    SliceLayout::V3Bucket
}

/// Everything the installer and launcher need from the ownership row.
pub(crate) struct Prepared {
    pub manifest: Manifest,
    pub manifest_id: String,
    pub name: String,
    pub download: wire::DownloadService,
    pub layout: SliceLayout,
    pub exe: String,
    pub working_dir: String,
    pub launch_args: String,
    pub install_reg: String,
    pub uplay_id: u32,
}

/// Fetch the product row and its manifest, and keep the download-service
/// session that signed the manifest so the caller can reuse it for slices.
pub(crate) async fn prepare(
    demux: &mut wire::Demux,
    product_id: u32,
) -> Result<Prepared, String> {
    let owned = demux.owned_games().await?;
    let game = owned
        .into_iter()
        .find(|game| game.product_id == product_id && game.owned)
        .ok_or_else(|| format!("product {product_id} is not in the owned library"))?;
    let spec = config::launch_spec(&game.configuration);
    let install_reg = spec.install_reg;
    let uplay_id = game.uplay_id;
    let name = config::game_name(&game.configuration)
        .unwrap_or_else(|| product_id.to_string());
    let manifest_id = if game.latest_manifest.is_empty() {
        demux
            .latest_manifests(&[product_id])
            .await?
            .remove(&product_id)
            .ok_or_else(|| {
                format!(
                    "product {product_id} has no Ubisoft CDN build (Steam-linked or delisted)"
                )
            })?
    } else {
        game.latest_manifest
    };

    let token = demux.ownership_token(product_id).await?;
    let mut download = demux.download_service(&token).await?;
    let manifest_path = format!("manifests/{manifest_id}.manifest");
    let urls = sign_paths(demux, &mut download, product_id, &[manifest_path]).await?;
    let url = urls
        .first()
        .ok_or_else(|| "Ubisoft signed no manifest URL".to_string())?;
    let manifest = manifest::fetch_manifest(url).await?;
    let exe = resolve_executable(&manifest, &spec.exe);
    let layout = detect_layout(demux, &mut download, product_id, &manifest.files).await;
    Ok(Prepared {
        manifest,
        manifest_id,
        name,
        download,
        layout,
        exe,
        working_dir: spec.working_dir,
        launch_args: spec.arguments,
        install_reg,
        uplay_id,
    })
}

/// Fetch the manifest and return a frontend-friendly summary.
pub(crate) async fn probe_plan(
    demux: &mut wire::Demux,
    product_id: u32,
    install_dir: &Path,
) -> Result<InstallPlan, String> {
    let prepared = prepare(demux, product_id).await?;
    let name = prepared.name;
    let manifest = prepared.manifest;
    let download_bytes = manifest
        .files
        .iter()
        .flat_map(|file| &file.slices)
        .map(|slice| u64::from(slice.download_size.unwrap_or(slice.size)))
        .sum();
    Ok(InstallPlan {
        product_id,
        name: name.clone(),
        manifest: String::new(),
        install_dir: install_dir.display().to_string(),
        files: manifest.files.len(),
        slices: manifest.total_slices(),
        bytes: manifest.total_bytes(),
        download_bytes,
        // Ubisoft Connect handles launch and anti-cheat runtime; the files
        // themselves come from the CDN for every owned title.
        client_only: false,
        compression: match manifest.compression_method {
            1 => "deflate".into(),
            3 => "zstd".into(),
            _ => "none".into(),
        },
        slice_layout: prepared.layout.label().into(),
    })
}

fn file_key(name: &str) -> String {
    name.replace('/', "\\").to_ascii_lowercase()
}

/// Whether the file already on disk is the one the manifest asks for, so nothing is written.
fn kept(out_path: &Path, file: &ManifestFile, has_previous: bool, previous: Option<&ManifestFile>) -> bool {
    let Ok(meta) = std::fs::metadata(out_path) else { return false };
    let slices_unchanged = !has_previous
        || previous.is_some_and(|prev| prev.size == file.size && prev.slices == file.slices);
    meta.len() == file.size && slices_unchanged && !manifest::sidecar_path(out_path, set_aside::OLD).exists()
}

/// The room a transfer needs before its first byte.
pub(crate) struct Space {
    /// The folder already holds a build: the files it replaces are kept until the end, so
    /// `bytes` come on top of what is there. Otherwise `bytes` is the whole game.
    pub update: bool,
    pub bytes: u64,
}

/// How much `install` will write into `install_dir` for this manifest.
pub(crate) fn space_needed(manifest: &Manifest, install_dir: &Path) -> Space {
    let previous = manifest::read_local_install(install_dir).ok().map(|(local, _)| local);
    let update = previous.is_some() || set_aside::pending(install_dir);
    if !update {
        return Space { update, bytes: manifest.total_bytes() };
    }
    let previous_files: std::collections::HashMap<String, &ManifestFile> = previous.iter()
        .flat_map(|local| &local.files).map(|file| (file_key(&file.name), file)).collect();
    let mut bytes = 0u64;
    for file in manifest.files.iter().filter(|file| !file.is_dir && !file.slices.is_empty()) {
        let Ok(path) = manifest::safe_install_path(install_dir, &file.name) else { continue };
        if kept(&path, file, previous.is_some(), previous_files.get(&file_key(&file.name)).copied()) { continue; }
        bytes = bytes.saturating_add(file.size);
    }
    // The build's own records are written again beside the old ones.
    bytes = bytes.saturating_add(manifest.raw_bytes.len() as u64 * 4);
    Space { update, bytes }
}

/// Download every file in the manifest. Existing files of the right size are
/// skipped, so a repeated call resumes an interrupted install.
///
/// In a folder that already holds a build (an update, a repair) every file that is replaced is
/// kept beside the new one, and nothing is final when this returns: the caller confirms the
/// change with `set_aside::commit`, or undoes it with `set_aside::roll_back`.
pub(crate) async fn install<F>(
    demux: &mut wire::Demux,
    product_id: u32,
    install_dir: &Path,
    prepared: Prepared,
    mut on_progress: F,
) -> Result<InstallSummary, String>
where
    F: FnMut(InstallProgress) + Send,
{
    if cancelled(product_id) {
        return Err(super::CANCELED.to_string());
    }
    let Prepared {
        manifest,
        manifest_id,
        name,
        mut download,
        layout,
        exe,
        working_dir,
        launch_args,
        install_reg,
        uplay_id,
    } = prepared;

    let total_bytes = manifest.total_bytes();
    let emit_step = (total_bytes / 200).max(4 * 1024 * 1024);
    let mut done_bytes = 0u64;
    let mut last_emit = 0u64;
    let mut skipped_files = 0usize;
    let total_files = manifest.files.len();
    let started = std::time::Instant::now();

    let prev_manifest = manifest::read_local_install(install_dir)
        .ok()
        .map(|(local, _)| local);
    let prev_files: std::collections::HashMap<String, &ManifestFile> = prev_manifest
        .as_ref()
        .map(|local| {
            local
                .files
                .iter()
                .map(|file| (file_key(&file.name), file))
                .collect()
        })
        .unwrap_or_default();

    tokio::fs::create_dir_all(install_dir)
        .await
        .map_err(|e| format!("creating {}: {e}", install_dir.display()))?;

    // A folder that already holds a build is changed under a journal (set_aside.rs).
    let update = prev_manifest.is_some() || set_aside::pending(install_dir);
    if update {
        set_aside::begin(install_dir)
            .map_err(|e| format!("creating {}: {e}", install_dir.join(set_aside::JOURNAL).display()))?;
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| format!("building the CDN client: {e}"))?;

    for (file_index, file) in manifest.files.iter().enumerate() {
        if cancelled(product_id) {
            return Err(super::CANCELED.to_string());
        }
        let out_path = manifest::safe_install_path(install_dir, &file.name)?;
        if let Some(parent) = out_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("creating {}: {e}", parent.display()))?;
        }
        if file.is_dir || file.slices.is_empty() {
            if file.is_dir {
                tokio::fs::create_dir_all(&out_path)
                    .await
                    .map_err(|e| format!("creating {}: {e}", out_path.display()))?;
            } else if file.size == 0 {
                // An empty file. One with content in the old build is set aside like any other.
                match std::fs::metadata(&out_path) {
                    Ok(meta) if meta.len() == 0 => continue,
                    Ok(_) => set_aside::set_aside(install_dir, &out_path)
                        .map_err(|e| format!("renaming {}: {e}", out_path.display()))?,
                    Err(_) if update => set_aside::note_created(install_dir, &file.name)
                        .map_err(|e| format!("writing {}: {e}", out_path.display()))?,
                    Err(_) => {}
                }
                tokio::fs::File::create(&out_path)
                    .await
                    .map_err(|e| format!("creating {}: {e}", out_path.display()))?;
            }
            continue;
        }
        let prev_file = prev_files.get(&file_key(&file.name)).copied();
        let old_path = manifest::sidecar_path(&out_path, set_aside::OLD);
        let existed = out_path.exists();
        if existed {
            if kept(&out_path, file, prev_manifest.is_some(), prev_file) {
                skipped_files += 1;
                done_bytes += file.size;
                continue;
            }
            // The file being replaced must be safe before anything takes its place: one that
            // can't be set aside (in use) stops the transfer instead of being overwritten.
            set_aside::set_aside(install_dir, &out_path)
                .map_err(|e| format!("renaming {}: {e}", out_path.display()))?;
        }
        // New in this build: nothing was there and nothing was set aside for it.
        let created = update && !existed && !old_path.exists();

        let reusable = if old_path.is_file() {
            index_reusable_slices(&old_path, file, prev_file)
        } else {
            std::collections::HashMap::new()
        };

        let tmp_path = manifest::sidecar_path(&out_path, ".aster-part");
        // Resume from the last whole slice in the part file, verifying each
        // full slice's content hash first. A kill during a slice leaves a short
        // tail; a stale or corrupt prefix is truncated to the last valid slice.
        let mut start_index = 0usize;
        if let Ok(meta) = tokio::fs::metadata(&tmp_path).await {
            let part_size = meta.len();
            let (prefix, verified_index) = verified_part_prefix(&tmp_path, &file.slices)
                .await
                .unwrap_or((0, 0));
            start_index = verified_index;
            if prefix != part_size {
                if let Ok(handle) = tokio::fs::OpenOptions::new()
                    .write(true)
                    .open(&tmp_path)
                    .await
                {
                    let _ = handle.set_len(prefix).await;
                }
            }
            done_bytes += prefix;
        }
        let mut out = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&tmp_path)
            .await
            .map_err(|e| format!("creating {}: {e}", tmp_path.display()))?;

        // A file can be gigabytes and thousands of slices. Sign and fetch a
        // window at a time so signed URLs stay fresh and memory stays bounded.
        // Intact slices present in `old_path` are copied locally so an update
        // or repair only signs and downloads the changed slices.
        const WINDOW: usize = 200;
        for start in (start_index..file.slices.len()).step_by(WINDOW) {
            let end = (start + WINDOW).min(file.slices.len());
            let window: &[ManifestSlice] = &file.slices[start..end];
            let mut offset = 0usize;
            let mut failures = 0u32;
            let mut retries = 0u32;
            while offset < window.len() {
                if cancelled(product_id) {
                    return Err(super::CANCELED.to_string());
                }
                let remaining = &window[offset..];
                let slice_base = start + offset;
                let missing: Vec<(usize, ManifestSlice)> = remaining
                    .iter()
                    .enumerate()
                    .filter(|(_, slice)| {
                        slice.content_sha1.is_empty()
                            || !reusable.contains_key(&slice.content_sha1)
                    })
                    .map(|(idx, slice)| (slice_base + idx, slice.clone()))
                    .collect();

                let urls = if missing.is_empty() {
                    Vec::new()
                } else {
                    let paths: Vec<String> = missing
                        .iter()
                        .map(|(_, slice)| slice_path(layout, &hash_for_slice(slice)))
                        .collect();
                    let signed = unless_cancelled(
                        product_id,
                        sign_with_reconnect(demux, &mut download, product_id, &paths),
                    )
                    .await?;
                    if signed.len() != missing.len() {
                        return Err(format!(
                            "{}: signed {} of {} slices",
                            file.name,
                            signed.len(),
                            missing.len()
                        ));
                    }
                    signed
                };

                let file_name = file.name.clone();
                let client = client.clone();
                let method = manifest.compression_method;
                let jobs = urls.into_iter().zip(missing).map(|(url, (abs_index, check))| {
                    let client = client.clone();
                    let file_name = file_name.clone();
                    async move {
                        fetch_slice(&client, &url, &check, method, &file_name, abs_index).await
                    }
                });
                let mut stream = futures::stream::iter(jobs).buffered(16);
                let mut retry = false;
                for slice in remaining {
                    if cancelled(product_id) {
                        return Err(super::CANCELED.to_string());
                    }
                    let bytes = if let Some(local_bytes) =
                        read_reusable_slice(&old_path, &reusable, slice)
                    {
                        local_bytes
                    } else {
                        let next = tokio::select! {
                            biased;
                            _ = wait_cancelled(product_id) => return Err(super::CANCELED.to_string()),
                            next = stream.next() => next,
                        };
                        match next {
                            Some(Ok(bytes)) => {
                                failures = 0;
                                bytes
                            }
                            Some(Err(error)) => {
                                failures += 1;
                                retries += 1;
                                if failures >= 4 || retries >= 12 {
                                    return Err(error);
                                }
                                // Only the code and the bare reason: never a file name or an address.
                                crate::log::info(&format!(
                                    "ubisoft download: slice retry {retries} [{}] ({})",
                                    super::failure(&error).code,
                                    retry_reason(&error)
                                ));
                                retry = true;
                                break;
                            }
                            None => {
                                return Err(format!("{}: missing downloaded slice", file.name));
                            }
                        }
                    };
                    use tokio::io::AsyncWriteExt;
                    out.write_all(&bytes)
                        .await
                        .map_err(|e| format!("writing {}: {e}", tmp_path.display()))?;
                    done_bytes += bytes.len() as u64;
                    offset += 1;
                    if done_bytes - last_emit >= emit_step {
                        last_emit = done_bytes;
                        let elapsed = started.elapsed().as_secs_f64().max(0.001);
                        let bytes_per_second = (done_bytes as f64 / elapsed) as u64;
                        let eta_seconds = if bytes_per_second > 0 {
                            total_bytes.saturating_sub(done_bytes) / bytes_per_second
                        } else {
                            0
                        };
                        on_progress(InstallProgress {
                            product_id,
                            done_bytes,
                            total_bytes,
                            bytes_per_second,
                            eta_seconds,
                            files_done: file_index + 1,
                            total_files,
                            file: file.name.clone(),
                        });
                    }
                }
                if retry {
                    tokio::time::sleep(Duration::from_millis(400 * u64::from(failures))).await;
                }
            }
        }

        {
            use tokio::io::AsyncWriteExt;
            out.flush()
                .await
                .map_err(|e| format!("flushing {}: {e}", tmp_path.display()))?;
        }
        drop(out);

        let written = tokio::fs::metadata(&tmp_path)
            .await
            .map_err(|e| format!("stat {}: {e}", tmp_path.display()))?
            .len();
        if written != file.size {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(format!(
                "{}: wrote {written} bytes but the manifest says {}",
                file.name, file.size
            ));
        }
        if created {
            set_aside::note_created(install_dir, &file.name)
                .map_err(|e| format!("writing {}: {e}", out_path.display()))?;
        }
        tokio::fs::rename(&tmp_path, &out_path)
            .await
            .map_err(|e| format!("renaming {}: {e}", out_path.display()))?;
        // The copy set aside stays until the caller confirms the whole change.
    }

    if let Some(prev) = prev_manifest.as_ref() {
        let dir = install_dir.to_path_buf();
        let prev_clone = prev.clone();
        let next_clone = manifest.clone();
        tokio::task::spawn_blocking(move || set_aside_obsolete_files(&dir, &prev_clone, &next_clone))
            .await
            .map_err(|_| "renaming the files the new build no longer has".to_string())?
            .map_err(|e| format!("renaming the files the new build no longer has: {e}"))?;
    }
    on_progress(InstallProgress {
        product_id,
        done_bytes: total_bytes,
        total_bytes,
        bytes_per_second: 0,
        eta_seconds: 0,
        files_done: total_files,
        total_files,
        file: String::new(),
    });
    // Keep the manifest next to the files so a later signed-out run can verify
    // or re-adopt the install without the ownership service.
    let connects_record = std::fs::read(install_dir.join("uplay_install.state")).ok();
    if update {
        // The old build's records are set aside like its files, so a roll back brings back
        // the build and what says which build it is, together.
        for name in manifest::BUILD_RECORDS {
            let path = install_dir.join(name);
            let saved = if path.is_file() {
                set_aside::set_aside(install_dir, &path)
            } else {
                set_aside::note_created(install_dir, name)
            };
            saved.map_err(|e| format!("renaming {}: {e}", path.display()))?;
        }
        manifest::write_local_cache(install_dir, &manifest, &manifest_id)?;
    } else {
        let _ = manifest::write_local_cache(install_dir, &manifest, &manifest_id);
    }
    manifest::keep_connect_record(install_dir, connects_record.as_deref(), &manifest_id);
    let exe = if exe.is_empty() {
        pick_executable(&manifest)
    } else {
        exe
    };
    Ok(InstallSummary {
        product_id,
        name,
        install_dir: install_dir.display().to_string(),
        files: manifest.files.len(),
        bytes: total_bytes,
        skipped_files,
        exe,
        working_dir,
        launch_args,
        install_reg,
        uplay_id,
        manifest_id,
    })
}

/// Set aside the files that belonged to the previous manifest but are absent from the
/// updated build, leaving launcher/Connect metadata and user files untouched. They go for
/// good with the other old copies when the update is confirmed, and come back if it isn't.
fn set_aside_obsolete_files(install_dir: &Path, prev: &Manifest, next: &Manifest) -> std::io::Result<usize> {
    let wanted: HashSet<String> = next
        .files
        .iter()
        .filter(|file| !file.is_dir)
        .map(|file| file.name.replace('/', "\\").to_ascii_lowercase())
        .collect();
    let mut removed = 0usize;
    for old in &prev.files {
        if old.is_dir {
            continue;
        }
        let key = old.name.replace('/', "\\").to_ascii_lowercase();
        if wanted.contains(&key) {
            continue;
        }
        let Ok(path) = manifest::safe_install_path(install_dir, &old.name) else {
            continue;
        };
        if path.is_file() {
            set_aside::set_aside(install_dir, &path)?;
            // An older copy was already there (the file had been staged for a repair): this
            // one is not needed to go back, and must not stay in the new build.
            if path.is_file() {
                std::fs::remove_file(&path)?;
            }
            removed += 1;
        }
    }
    Ok(removed)
}

/// Bytes and slice count at the start of a `.aster-part` file whose complete
/// slices still match the current manifest's decompressed SHA-1 hashes.
async fn verified_part_prefix(
    path: &Path,
    slices: &[ManifestSlice],
) -> std::io::Result<(u64, usize)> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path).await?;
    let part_size = file.metadata().await?.len();
    let mut offset = 0u64;
    let mut verified = 0usize;
    let mut buf = vec![0u8; 64 * 1024];
    for (index, slice) in slices.iter().enumerate() {
        let size = u64::from(slice.size);
        if offset + size > part_size {
            break;
        }
        let mut hasher = Sha1::new();
        let mut remaining = size;
        let mut complete = true;
        while remaining > 0 {
            let want = remaining.min(buf.len() as u64) as usize;
            match file.read(&mut buf[..want]).await {
                Ok(0) | Err(_) => {
                    complete = false;
                    break;
                }
                Ok(read) => {
                    hasher.update(&buf[..read]);
                    remaining -= read as u64;
                }
            }
        }
        if !complete {
            break;
        }
        if !slice.content_sha1.is_empty() && hasher.finalize().as_slice() != slice.content_sha1.as_slice() {
            break;
        }
        offset += size;
        verified = index + 1;
    }
    Ok((offset, verified))
}

/// Scan an existing local file (`<name>.aster-old`) against the slice boundaries
/// of the previous and current manifests, returning the byte offset of every
/// slice whose SHA-1 matches a wanted `content_sha1`.
fn index_reusable_slices(
    old_path: &Path,
    new_file: &ManifestFile,
    prev_file: Option<&ManifestFile>,
) -> std::collections::HashMap<Vec<u8>, u64> {
    use std::io::{Read, Seek, SeekFrom};
    let wanted: std::collections::HashSet<&[u8]> = new_file
        .slices
        .iter()
        .filter(|slice| !slice.content_sha1.is_empty())
        .map(|slice| slice.content_sha1.as_slice())
        .collect();
    if wanted.is_empty() {
        return std::collections::HashMap::new();
    }
    let Ok(mut handle) = std::fs::File::open(old_path) else {
        return std::collections::HashMap::new();
    };
    let mut reusable = std::collections::HashMap::new();
    let mut layouts: Vec<&[ManifestSlice]> = Vec::new();
    if let Some(prev) = prev_file {
        if !prev.slices.is_empty() {
            layouts.push(&prev.slices);
        }
    }
    layouts.push(&new_file.slices);
    for slices in layouts {
        if handle.seek(SeekFrom::Start(0)).is_err() {
            break;
        }
        let mut offset = 0u64;
        for slice in slices {
            let mut buf = vec![0u8; slice.size as usize];
            if handle.read_exact(&mut buf).is_err() {
                break;
            }
            let mut hasher = Sha1::new();
            hasher.update(&buf);
            let digest = hasher.finalize().to_vec();
            if wanted.contains(digest.as_slice()) {
                reusable.entry(digest).or_insert(offset);
            }
            offset += u64::from(slice.size);
        }
        if reusable.len() >= wanted.len() {
            break;
        }
    }
    reusable
}

fn read_reusable_slice(
    old_path: &Path,
    reusable: &std::collections::HashMap<Vec<u8>, u64>,
    slice: &ManifestSlice,
) -> Option<Vec<u8>> {
    if slice.content_sha1.is_empty() {
        return None;
    }
    let &offset = reusable.get(&slice.content_sha1)?;
    use std::io::{Read, Seek, SeekFrom};
    let mut handle = std::fs::File::open(old_path).ok()?;
    handle.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0u8; slice.size as usize];
    handle.read_exact(&mut buf).ok()?;
    Some(buf)
}

/// Prefer the executable named by `start_game` in the product configuration
/// when it matches a manifest file, and fall back to the largest manifest
/// binary when the configuration names none or points elsewhere.
pub(crate) fn resolve_executable(manifest: &Manifest, configured_exe: &str) -> String {
    let wanted = configured_exe
        .trim()
        .replace('/', "\\")
        .trim_start_matches(".\\")
        .trim_matches('\\')
        .to_string();
    if !wanted.is_empty() {
        if manifest.files.is_empty() {
            return wanted;
        }
        if let Some(hit) = manifest.files.iter().find(|file| {
            !file.is_dir
                && file
                    .name
                    .replace('/', "\\")
                    .trim_matches('\\')
                    .eq_ignore_ascii_case(&wanted)
        }) {
            return hit.name.clone();
        }
        if !wanted.contains('\\') {
            let suffix = format!("\\{}", wanted.to_ascii_lowercase());
            if let Some(hit) = manifest.files.iter().find(|file| {
                !file.is_dir
                    && file
                        .name
                        .replace('/', "\\")
                        .to_ascii_lowercase()
                        .ends_with(&suffix)
            }) {
                return hit.name.clone();
            }
        }
    }
    let picked = pick_executable(manifest);
    if picked.is_empty() {
        wanted
    } else {
        picked
    }
}

/// Pick the game executable out of the manifest. The main binary is the largest
/// `.exe` that is not a redistributable, installer, crash reporter or helper.
/// A title whose launcher lives elsewhere can be pointed at by hand later.
pub(crate) fn pick_executable(manifest: &Manifest) -> String {
    const JUNK: &[&str] = &[
        "vcredist",
        "vc_redist",
        "dxsetup",
        "directx",
        "redist",
        "unins",
        "setup",
        "install",
        "crash",
        "helper",
        "uplayinstaller",
        "dotnet",
        "netfx",
        "activation",
        "cleanup",
        "addon",
        "expansion",
        "dlc",
        "episode",
    ];
    let mut best: Option<&ManifestFile> = None;
    for file in &manifest.files {
        if file.is_dir {
            continue;
        }
        let lower = file.name.to_lowercase();
        if !lower.ends_with(".exe") {
            continue;
        }
        if lower.contains("support/") || lower.contains("support\\") {
            continue;
        }
        if JUNK.iter().any(|junk| lower.contains(junk)) {
            continue;
        }
        if best.map(|current| file.size > current.size).unwrap_or(true) {
            best = Some(file);
        }
    }
    best.map(|file| file.name.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zstd_and_deflate_round_trip() {
        let data = b"the quick brown fox jumps over the lazy dog";
        let zstd = zstd::encode_all(&data[..], 3).unwrap();
        assert_eq!(decompress(3, &zstd).unwrap(), data);
        let mut deflate = Vec::new();
        {
            use flate2::write::ZlibEncoder;
            use std::io::Write;
            let mut encoder = ZlibEncoder::new(&mut deflate, flate2::Compression::default());
            encoder.write_all(data).unwrap();
        }
        assert_eq!(decompress(1, &deflate).unwrap(), data);
    }

    #[test]
    fn a_good_slice_passes_and_a_corrupt_one_fails() {
        let data = b"slice payload".to_vec();
        let slice = ManifestSlice {
            size: data.len() as u32,
            download_size: Some(data.len() as u32),
            download_sha1: sha1_bytes(&data),
            content_sha1: sha1_bytes(&data),
        };
        assert_eq!(
            verify_and_decompress(0, &data, &slice, "game.dat", 0).unwrap(),
            data
        );
        let mut corrupt = data.clone();
        corrupt[0] ^= 0xff;
        let error = verify_and_decompress(0, &corrupt, &slice, "game.dat", 3).unwrap_err();
        assert!(error.contains("sha1"));
    }

    fn sha1_bytes(data: &[u8]) -> Vec<u8> {
        let mut hasher = Sha1::new();
        hasher.update(data);
        hasher.finalize().to_vec()
    }

    #[test]
    fn the_picker_prefers_the_base_game_over_an_addon_binary() {
        let manifest = Manifest {
            files: vec![
                ManifestFile {
                    name: "Anno1404Addon.exe".into(),
                    size: 39_896_504,
                    ..Default::default()
                },
                ManifestFile {
                    name: "Anno1404.exe".into(),
                    size: 38_256_568,
                    ..Default::default()
                },
                ManifestFile {
                    name: "cleanup.exe".into(),
                    size: 120_760,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(pick_executable(&manifest), "Anno1404.exe");
    }

    #[test]
    fn slice_paths_use_the_bucket_layout() {
        assert_eq!(
            slice_path(SliceLayout::V3Bucket, "AB"),
            "slices_v3/b/AB"
        );
        assert_eq!(slice_path(SliceLayout::Flat, "AB"), "slices/AB");
    }

    #[test]
    fn cancel_is_per_product_and_cleared_before_a_new_install() {
        cancel(424242);
        assert!(cancelled(424242));
        assert!(!cancelled(424243));
        clear_cancel(424242);
        assert!(!cancelled(424242));
    }

    #[test]
    fn resolves_configured_executable_before_size_heuristic() {
        let manifest = Manifest {
            files: vec![
                ManifestFile {
                    name: r"bin\Editor.exe".into(),
                    size: 90_000_000,
                    ..Default::default()
                },
                ManifestFile {
                    name: r"bin\Game.exe".into(),
                    size: 20_000_000,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            resolve_executable(&manifest, "bin/game.exe"),
            r"bin\Game.exe"
        );
        assert_eq!(
            resolve_executable(&manifest, "missing.exe"),
            r"bin\Editor.exe"
        );
    }

    #[test]
    fn reuses_intact_slices_and_identifies_only_changed_ones() {
        let root = std::env::temp_dir().join(format!("aster-ubi-patch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let s0 = b"slice-zero-intact";
        let s1_old = b"slice-one-corrupt";
        let s1_new = b"slice-one-updated";
        let s2 = b"slice-two-intact!";

        let old_path = root.join("archive.pck.aster-old");
        let mut disk_bytes = Vec::new();
        disk_bytes.extend_from_slice(s0);
        disk_bytes.extend_from_slice(s1_old);
        disk_bytes.extend_from_slice(s2);
        std::fs::write(&old_path, &disk_bytes).unwrap();

        let make_slice = |data: &[u8]| ManifestSlice {
            size: data.len() as u32,
            download_size: Some(data.len() as u32),
            download_sha1: sha1_bytes(data),
            content_sha1: sha1_bytes(data),
        };
        let target_file = ManifestFile {
            name: "archive.pck".into(),
            size: (s0.len() + s1_new.len() + s2.len()) as u64,
            is_dir: false,
            slices: vec![make_slice(s0), make_slice(s1_new), make_slice(s2)],
        };

        let reusable = index_reusable_slices(&old_path, &target_file, None);
        assert_eq!(reusable.len(), 2);
        assert_eq!(
            read_reusable_slice(&old_path, &reusable, &target_file.slices[0]).as_deref(),
            Some(&s0[..])
        );
        assert!(read_reusable_slice(&old_path, &reusable, &target_file.slices[1]).is_none());
        assert_eq!(
            read_reusable_slice(&old_path, &reusable, &target_file.slices[2]).as_deref(),
            Some(&s2[..])
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn fetches_and_verifies_a_slice_over_http() {
        let data = b"a real slice payload".to_vec();
        let compressed = zstd::encode_all(&data[..], 3).unwrap();
        let slice = ManifestSlice {
            size: data.len() as u32,
            download_size: Some(compressed.len() as u32),
            download_sha1: sha1_bytes(&compressed),
            content_sha1: sha1_bytes(&data),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let body = compressed.clone();
        let server = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![0u8; 4096];
            let _ = socket.read(&mut request).await.unwrap();
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(header.as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
        });
        let client = reqwest::Client::new();
        let out = fetch_slice(
            &client,
            &format!("http://{address}/slice"),
            &slice,
            3,
            "game.dat",
            0,
        )
        .await
        .expect("slice fetch");
        server.await.unwrap();
        assert_eq!(out, data);
    }

    #[tokio::test]
    async fn part_resume_stops_at_the_first_corrupt_slice() {
        let root = std::env::temp_dir().join(format!(
            "aster-ubi-part-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("game.dat.aster-part");
        let s0 = b"first-slice-ok";
        let s1 = b"second-slice-corrupt";
        let s2 = b"third-slice";
        let mut bytes = Vec::new();
        bytes.extend_from_slice(s0);
        bytes.extend_from_slice(b"second-slice-BROKEN");
        bytes.extend_from_slice(s2);
        std::fs::write(&path, bytes).unwrap();
        let make_slice = |data: &[u8]| ManifestSlice {
            size: data.len() as u32,
            content_sha1: sha1_bytes(data),
            ..Default::default()
        };
        let slices = vec![make_slice(s0), make_slice(s1), make_slice(s2)];
        let (prefix, count) = verified_part_prefix(&path, &slices).await.unwrap();
        assert_eq!(count, 1);
        assert_eq!(prefix, s0.len() as u64);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remove_obsolete_files_drops_only_removed_manifest_entries() {
        let root = std::env::temp_dir().join(format!(
            "aster-ubi-obsolete-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("data").join("keep.dat"), b"keep").unwrap();
        std::fs::write(root.join("data").join("old.dat"), b"old").unwrap();
        std::fs::write(root.join("user.ini"), b"user").unwrap();

        let prev = Manifest {
            files: vec![
                ManifestFile {
                    name: r"data\keep.dat".into(),
                    size: 4,
                    ..Default::default()
                },
                ManifestFile {
                    name: r"data\old.dat".into(),
                    size: 3,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let next = Manifest {
            files: vec![ManifestFile {
                name: r"data\keep.dat".into(),
                size: 4,
                ..Default::default()
            }],
            ..Default::default()
        };

        assert_eq!(set_aside_obsolete_files(&root, &prev, &next).unwrap(), 1);
        assert!(root.join("data").join("keep.dat").is_file());
        assert!(!root.join("data").join("old.dat").exists());
        assert!(root.join("user.ini").is_file());
        // Gone from the build, but not lost until the update is confirmed.
        set_aside::roll_back(&root).unwrap();
        assert_eq!(std::fs::read(root.join("data").join("old.dat")).unwrap(), b"old");
        assert_eq!(set_aside_obsolete_files(&root, &prev, &next).unwrap(), 1);
        set_aside::commit(&root).unwrap();
        assert!(!root.join("data").join("old.dat").exists());
        assert!(!root.join("data").join("old.dat.aster-old").exists());
        assert!(root.join("data").join("keep.dat").is_file() && root.join("user.ini").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_update_needs_room_only_for_the_files_it_replaces() {
        let root = std::env::temp_dir().join(format!("aster-ubi-space-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let slice = |data: &[u8]| ManifestSlice { size: data.len() as u32, content_sha1: sha1_bytes(data), ..Default::default() };
        let file = |name: &str, data: &[u8]| ManifestFile { name: name.into(), size: data.len() as u64, is_dir: false, slices: vec![slice(data)] };
        let old = Manifest { files: vec![file("same.pak", b"unchanged"), file("big.pak", b"old content")], ..Default::default() };
        let new = Manifest {
            files: vec![file("same.pak", b"unchanged"), file("big.pak", b"new content!"), file("added.pak", b"extra")],
            ..Default::default()
        };

        // Nothing there yet: the whole game.
        let first = space_needed(&new, &root);
        assert!(!first.update);
        assert_eq!(first.bytes, new.total_bytes());

        // The old build installed: only the changed file and the added one, beside the old copies.
        std::fs::write(root.join("same.pak"), b"unchanged").unwrap();
        std::fs::write(root.join("big.pak"), b"old content").unwrap();
        manifest::write_local_cache(&root, &old, "OLD").unwrap();
        let update = space_needed(&new, &root);
        assert!(update.update);
        assert_eq!(update.bytes, (b"new content!".len() + b"extra".len()) as u64);

        // Already on the new build: nothing.
        assert_eq!(space_needed(&old, &root).bytes, 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_retried_slice_is_logged_without_its_file_name() {
        assert_eq!(
            retry_reason("fetching data/secret level.pak slice 3: HTTP status server error (503 Service Unavailable)"),
            "HTTP status server error (503 Service Unavailable)"
        );
        assert_eq!(retry_reason("slice larger than expected"), "slice larger than expected");
    }

    #[tokio::test]
    async fn a_failed_slice_request_never_names_its_address() {
        // A port nothing listens on: the request fails at once, with the signed query in the URL.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let slice = ManifestSlice::default();
        let error = fetch_slice(
            &reqwest::Client::new(),
            &format!("http://{address}/slices/AB?signature=TOPSECRET"),
            &slice,
            0,
            "game.dat",
            0,
        )
        .await
        .unwrap_err();
        assert!(!error.contains("TOPSECRET") && !error.contains("127.0.0.1"), "{error}");
    }

    #[tokio::test]
    async fn a_cancel_ends_a_step_that_is_still_waiting() {
        const PRODUCT: u32 = 9_999_043;
        clear_cancel(PRODUCT);
        let waiting = tokio::spawn(unless_cancelled(PRODUCT, async {
            tokio::time::sleep(Duration::from_secs(600)).await;
            Ok::<_, String>(())
        }));
        tokio::task::yield_now().await;
        cancel(PRODUCT);
        let ended = tokio::time::timeout(Duration::from_secs(2), waiting).await.expect("ends on cancel").unwrap();
        assert_eq!(ended.unwrap_err(), crate::ubisoft_direct::CANCELED);
        clear_cancel(PRODUCT);
        assert_eq!(unless_cancelled(PRODUCT, async { Ok::<_, String>(7) }).await.unwrap(), 7);
    }

    #[tokio::test]
    async fn wait_cancelled_wakes_queued_waiters_immediately() {
        const PRODUCT: u32 = 9_999_042;
        clear_cancel(PRODUCT);
        let waiter = tokio::spawn(async move {
            wait_cancelled(PRODUCT).await;
        });
        tokio::task::yield_now().await;
        cancel(PRODUCT);
        tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .expect("queued waiter must wake on cancel")
            .expect("waiter task succeeded");
        assert!(cancelled(PRODUCT));
        clear_cancel(PRODUCT);
    }
}
