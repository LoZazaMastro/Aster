//! Keep the installer-supplied extractor as the fallback. Install the pinned official release per user.
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};
use tauri::{AppHandle, Manager};
use tokio::{io::AsyncWriteExt, process::Command};

const FAIL: &str = "Could not update yt-dlp";
static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
#[derive(Clone, Default, Serialize)]
pub(crate) struct Progress {
    phase: &'static str,
    percent: u8,
    version: String,
}
static STATUS: Mutex<Option<Progress>> = Mutex::new(None);
fn progress(phase: &'static str, percent: u8, version: &str) {
    *STATUS.lock().unwrap() = Some(Progress {
        phase,
        percent,
        version: version.to_owned(),
    });
}
fn valid_version(tag: &str) -> bool {
    (10..=32).contains(&tag.len())
        && tag
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
}
fn dir(_app: &AppHandle) -> PathBuf {
    crate::paths::get().tools().join("youtube-tools")
}
#[derive(Clone, Deserialize, Serialize)]
struct BinaryPin {
    version: String,
    url: String,
    size: u64,
    sha256: String,
}

fn youtube_pin(id: &str) -> Option<&'static BinaryPin> {
    static PINS: OnceLock<Option<HashMap<String, BinaryPin>>> = OnceLock::new();
    let pin = PINS.get_or_init(||
        serde_json::from_str(include_str!("../external-binaries.json")).ok()
    ).as_ref()?.get(id)?;
    (valid_version(&pin.version) && pin.sha256.len() == 64
        && pin.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        && pin.sha256.bytes().any(|byte| byte != b'0')
        && (1..=128 * 1024 * 1024).contains(&pin.size)
        && pin.url == format!("https://github.com/yt-dlp/yt-dlp/releases/download/{}/yt-dlp.exe", pin.version))
        .then_some(pin)
}

fn verifies(path: &Path, pin: &BinaryPin) -> bool {
    let checked = (|| -> std::io::Result<bool> {
        let metadata = std::fs::symlink_metadata(path)?;
        if !metadata.is_file() || metadata.len() != pin.size { return Ok(false); }
        let mut file = std::fs::File::open(path)?;
        let mut hash = Sha256::new();
        let mut bytes = [0; 64 * 1024];
        loop {
            let count = file.read(&mut bytes)?;
            if count == 0 { break; }
            hash.update(&bytes[..count]);
        }
        Ok(format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&pin.sha256))
    })();
    checked.unwrap_or(false)
}

pub(super) struct Candidate {
    path: PathBuf,
    pin: BinaryPin,
}

impl Candidate {
    /// The hash of a file already checked is not read again while its size and time stay the same:
    /// hashing the whole extractor before every search and preview cost a noticeable pause.
    pub(super) async fn verified(self) -> Option<PathBuf> {
        type Checked = (PathBuf, String, (u64, std::time::SystemTime));
        static CHECKED: Mutex<Vec<Checked>> = Mutex::new(Vec::new());
        let before = file_stamp(&self.path)?;
        if CHECKED.lock().unwrap().iter().any(|(path, hash, stamp)|
            *path == self.path && *hash == self.pin.sha256 && *stamp == before) {
            return Some(self.path);
        }
        let Candidate { path, pin } = self;
        let (path, pin) = tokio::task::spawn_blocking(move || verifies(&path, &pin).then_some((path, pin)))
            .await.ok().flatten()?;
        // Remembered only if the file did not change while it was being read.
        if file_stamp(&path) == Some(before) {
            let mut list = CHECKED.lock().unwrap();
            list.retain(|(known, ..)| *known != path);
            list.push((path.clone(), pin.sha256, before));
        }
        Some(path)
    }
}

fn file_stamp(path: &Path) -> Option<(u64, std::time::SystemTime)> {
    let metadata = std::fs::symlink_metadata(path).ok().filter(|metadata| metadata.is_file())?;
    Some((metadata.len(), metadata.modified().ok()?))
}

/// `current` names the installed update: the nightly's version, size and SHA-256 as checked when it was
/// downloaded. Before the nightlies it held only the pinned release's version, which is still accepted.
fn installed_candidate(dir: &Path) -> Option<Candidate> {
    let current = std::fs::read_to_string(dir.join("current")).ok()?;
    let pin = match serde_json::from_str::<BinaryPin>(&current) {
        Ok(pin) if valid_version(&pin.version) && pin.sha256.len() == 64 => pin,
        Ok(_) => return None,
        Err(_) => youtube_pin("yt-dlp").filter(|pin| pin.version == current)?.clone(),
    };
    let path = dir.join(format!("yt-dlp-{}.exe", pin.version));
    Some(Candidate { path, pin })
}

fn bundled(app: &AppHandle) -> Option<Candidate> {
    let pin = youtube_pin("yt-dlp-bundled")?.clone();
    let path = app.path().resource_dir().ok()?.join("aster-yt-dlp.exe");
    Some(Candidate { path, pin })
}

/// Andrea, 19 Dec: the extractor follows yt-dlp's nightly builds, where fixes for YouTube's changes land first
/// (https://github.com/yt-dlp/yt-dlp-nightly-builds/releases). Each release publishes `SHA2-256SUMS` next to
/// `yt-dlp.exe`, the same file `yt-dlp -U` checks: the download must match its size and that hash.
const NIGHTLY_REPO: &str = "https://github.com/yt-dlp/yt-dlp-nightly-builds/releases/download/";

#[derive(Deserialize)]
struct Release { tag_name: String, assets: Vec<Asset> }
#[derive(Deserialize)]
struct Asset { name: String, size: u64, browser_download_url: String }

fn nightly_asset<'a>(release: &'a Release, name: &str) -> Option<&'a Asset> {
    let url = format!("{NIGHTLY_REPO}{}/{name}", release.tag_name);
    release.assets.iter().find(|asset| asset.name == name && asset.browser_download_url == url)
}

/// The hash `SHA2-256SUMS` gives for `yt-dlp.exe` (lines are `<hash>  <file>`).
fn listed_hash(sums: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == "yt-dlp.exe" && hash.len() == 64
            && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
    })
}

async fn latest_nightly(client: &Client) -> Result<BinaryPin, &'static str> {
    let release: Release = client.get("https://api.github.com/repos/yt-dlp/yt-dlp-nightly-builds/releases/latest")
        .header("Accept", "application/vnd.github+json")
        .send().await.map_err(|_| FAIL)?.error_for_status().map_err(|_| FAIL)?
        .json().await.map_err(|_| FAIL)?;
    if !valid_version(&release.tag_name) { return Err(FAIL); }
    let exe = nightly_asset(&release, "yt-dlp.exe").filter(|asset| (1..=128 * 1024 * 1024).contains(&asset.size)).ok_or(FAIL)?;
    let sums = nightly_asset(&release, "SHA2-256SUMS").filter(|asset| asset.size <= 64 * 1024).ok_or(FAIL)?;
    let sums = client.get(&sums.browser_download_url).send().await.map_err(|_| FAIL)?
        .error_for_status().map_err(|_| FAIL)?.text().await.map_err(|_| FAIL)?;
    Ok(BinaryPin { version: release.tag_name.clone(), url: exe.browser_download_url.clone(), size: exe.size,
        sha256: listed_hash(&sums).ok_or(FAIL)? })
}

async fn executable(app: &AppHandle) -> Option<PathBuf> {
    for candidate in candidates(app) {
        if let Some(path) = candidate.verified().await { return Some(path); }
    }
    None
}
/// The extractors to try, in order: the updated one, then the installer's own.
/// An update that stops working (a nightly with a regression, a runtime it no longer accepts)
/// must never leave game themes without a working extractor.
pub(super) fn candidates(app: &AppHandle) -> Vec<Candidate> {
    let mut list: Vec<_> = installed_candidate(&dir(app)).into_iter().collect();
    if let Some(own) = bundled(app) {
        list.push(own);
    }
    list
}
async fn version(path: &Path) -> Option<String> {
    let mut cmd = Command::new(path);
    cmd.args(["--ignore-config", "--version"])
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let output = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let version = std::str::from_utf8(&output.stdout).ok()?.trim();
    valid_version(version).then(|| version.to_owned())
}
#[tauri::command]
pub(crate) async fn youtube_tool_status(app: AppHandle) -> Result<Progress, &'static str> {
    if let Some(status) = STATUS.lock().unwrap().clone() {
        return Ok(status);
    }
    let active = executable(&app).await.ok_or(FAIL)?;
    Ok(Progress {
        phase: "ready",
        percent: 0,
        version: version(&active).await.unwrap_or_default(),
    })
}
#[tauri::command]
pub(crate) async fn update_youtube_tool(app: AppHandle) -> Result<Progress, &'static str> {
    let Ok(_lock) = LOCK.try_lock() else {
        return Ok(STATUS.lock().unwrap().clone().unwrap_or_default());
    };
    progress("checking", 0, "");
    let result = update(&dir(&app), executable(&app).await).await;
    if result.is_err() {
        progress("failed", 0, "");
    }
    result.map(|()| STATUS.lock().unwrap().clone().unwrap_or_default())
}
async fn update(dir: &Path, active: Option<PathBuf>) -> Result<(), &'static str> {
    let client = Client::builder()
        .user_agent("Aster yt-dlp updater")
        .timeout(Duration::from_secs(150))
        .build()
        .map_err(|_| FAIL)?;
    // The newest nightly; the pinned release only if GitHub can't be asked for it.
    let pin = match latest_nightly(&client).await {
        Ok(pin) => pin,
        Err(_) => youtube_pin("yt-dlp").ok_or(FAIL)?.clone(),
    };
    let tag = pin.version.as_str();
    if let Some(active) = active.as_deref() {
        if active.parent() == Some(dir) && verifies(active, &pin) {
            progress("complete", 100, tag);
            return Ok(());
        }
    }
    let size = pin.size;
    let expected = pin.sha256.as_str();
    let url = pin.url.as_str();

    tokio::fs::create_dir_all(&dir).await.map_err(|_| FAIL)?;
    let pending = dir.join(format!("yt-dlp-{tag}.{}.partial.exe", std::process::id()));
    let result = async {
        let mut response = client
            .get(url)
            .send()
            .await
            .map_err(|_| FAIL)?
            .error_for_status()
            .map_err(|_| FAIL)?;
        let mut file = tokio::fs::File::create(&pending).await.map_err(|_| FAIL)?;
        let mut hash = Sha256::new();
        let mut received = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(|_| FAIL)? {
            received += chunk.len() as u64;
            if received > size {
                return Err(FAIL);
            }
            hash.update(&chunk);
            file.write_all(&chunk).await.map_err(|_| FAIL)?;
            progress("downloading", (received * 90 / size) as u8, tag);
        }
        file.sync_all().await.map_err(|_| FAIL)?;
        drop(file);
        progress("verifying", 92, tag);
        if received != size || !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected) {
            return Err(FAIL);
        }
        if version(&pending).await.as_deref() != Some(tag) {
            return Err(FAIL);
        }
        let target = dir.join(format!("yt-dlp-{tag}.exe"));
        tokio::fs::rename(&pending, &target)
            .await
            .map_err(|_| FAIL)?;
        let pointer = dir.join(format!("current.{}.tmp", std::process::id()));
        tokio::fs::write(&pointer, serde_json::to_string(&pin).map_err(|_| FAIL)?).await.map_err(|_| FAIL)?;
        tokio::fs::rename(pointer, dir.join("current"))
            .await
            .map_err(|_| FAIL)?;
        if let Some(previous) = active.filter(|path| path.parent() == Some(dir) && path != &target) {
            let _ = tokio::fs::remove_file(previous).await;
        }
        progress("complete", 100, tag);
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&pending).await;
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;

    fn installed(dir: &Path) -> Option<PathBuf> {
        let candidate = installed_candidate(dir)?;
        verifies(&candidate.path, &candidate.pin).then_some(candidate.path)
    }

    #[test]
    fn nightly_hash_is_read_only_for_the_windows_executable() {
        let hash = "a".repeat(64);
        let sums = format!("{}  yt-dlp\n{hash}  yt-dlp.exe\n{}  yt-dlp_x86.exe\n", "b".repeat(64), "c".repeat(64));
        assert_eq!(listed_hash(&sums), Some(hash));
        assert_eq!(listed_hash("short  yt-dlp.exe"), None);
        let release = Release { tag_name: "2026.12.18.232715".into(), assets: vec![
            Asset { name: "yt-dlp.exe".into(), size: 1, browser_download_url: "https://example.com/yt-dlp.exe".into() },
        ] };
        assert!(nightly_asset(&release, "yt-dlp.exe").is_none());
    }

    #[test]
    fn installed_nightly_is_recognised_by_its_recorded_hash() {
        let dir = std::env::temp_dir().join(format!("aster-youtube-nightly-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let body = b"nightly fixture";
        let pin = BinaryPin { version: "2026.12.18.232715".into(), url: String::new(), size: body.len() as u64,
            sha256: format!("{:x}", Sha256::digest(body)) };
        std::fs::write(dir.join("current"), serde_json::to_string(&pin).unwrap()).unwrap();
        std::fs::write(dir.join("yt-dlp-2026.12.18.232715.exe"), body).unwrap();
        assert!(installed(&dir).is_some());
        std::fs::write(dir.join("yt-dlp-2026.12.18.232715.exe"), b"changed fixture").unwrap();
        assert!(installed(&dir).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[tokio::test]
    #[ignore = "downloads the pinned official executable into a disposable directory"]
    async fn update_from_official_release_and_repeat() {
        let path = std::env::temp_dir().join(format!(
            "aster-extractor-release-test-{}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        let result = update(&path, None).await;
        let active = installed(&path);
        let reported = if let Some(active) = active.as_ref() {
            version(active).await
        } else {
            None
        };
        let repeated = if result.is_ok() {
            update(&path, active).await
        } else {
            result
        };
        std::fs::remove_dir_all(path).unwrap();
        assert!(result.is_ok() && repeated.is_ok() && reported.is_some());
        eprintln!("Verified official executable {}", reported.unwrap());
    }
    #[test]
    fn extractor_has_both_immutable_release_pins() {
        assert!(youtube_pin("yt-dlp").is_some());
        assert!(youtube_pin("yt-dlp-bundled").is_some());
        assert!(youtube_pin("unlisted-program").is_none());
    }

    #[test]
    fn extractor_selector_rejects_unpinned_versions_and_modified_files() {
        let dir = std::env::temp_dir().join(format!(
            "aster-youtube-selector-test-{}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let pin = youtube_pin("yt-dlp").unwrap();
        std::fs::write(dir.join("current"), "2026.11.24.232653").unwrap();
        std::fs::write(dir.join("yt-dlp-2026.11.24.232653.exe"), b"fixture").unwrap();
        assert!(installed(&dir).is_none());
        std::fs::write(dir.join("current"), &pin.version).unwrap();
        let exe = dir.join(format!("yt-dlp-{}.exe", pin.version));
        let file = std::fs::File::create(exe).unwrap();
        file.set_len(pin.size).unwrap();
        drop(file);
        assert!(installed(&dir).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

}
