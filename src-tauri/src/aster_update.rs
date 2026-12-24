//! «Aster updates» in Settings: the latest GitHub release of Aster, its notes, and installing it.
//!
//! The check reads `releases/latest` of the public repository. Installing downloads the release's setup
//! (`*Setup*.exe`), checks its size and the SHA-256 GitHub publishes for it, and starts it elevated with
//! `--update`: the setup installs over the current folder without a window and writes its progress to a
//! file Aster reads, so the player sees one bar. Aster keeps running meanwhile (the setup moves aside the
//! files Aster holds open), and restarts afterwards with `restart`, in the mode it is in.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const REPOSITORY: &str = "LoZazaMastro/Aster";
pub const RELAUNCH: &str = "--relaunch-after";
/// The exit code that asks the sign-in launcher (shell_mode.rs) to start Aster again: an unclean exit after
/// Aster has been running is restarted, not answered with the desktop.
const RESTART_EXIT: i32 = 75;

const CHECK_ERROR: &str = "Couldn't reach GitHub to check for updates";
const NO_INSTALLER: &str = "This release has no installer for Windows yet";
const DOWNLOAD_ERROR: &str = "The update couldn't be downloaded";
const DAMAGED: &str = "The downloaded update is damaged. Try again";
const DECLINED: &str = "Windows didn't get permission to install the update";
const INSTALL_ERROR: &str = "The update couldn't be installed";
#[cfg(windows)]
const BLOCKED: &str = "Windows blocked the update. Download it from Aster's page on GitHub";
const RESTART_ERROR: &str = "Aster couldn't restart. Close it and open it again";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub published: Option<String>,
    pub url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    pub current: String,
    /// The latest release, when it is newer than this copy.
    pub release: Option<Release>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "phase")]
pub enum UpdateEvent {
    /// `share`: 0..=1 of the whole update (download, then installation).
    Progress { share: f64 },
    Installing,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// "v1.2.3", "1.2" → [1, 2, 3] / [1, 2, 0]. Anything after a '-' or '+' (pre-release, build) is ignored.
fn version_parts(text: &str) -> Option<[u64; 3]> {
    let core = text.trim().trim_start_matches(['v', 'V']).split(['-', '+']).next()?;
    let mut parts = [0u64; 3];
    let mut count = 0;
    for (index, piece) in core.split('.').enumerate() {
        if index >= 3 { return None; }
        parts[index] = piece.parse().ok()?;
        count += 1;
    }
    (count > 0).then_some(parts)
}

pub fn newer(candidate: &str, current: &str) -> bool {
    matches!((version_parts(candidate), version_parts(current)), (Some(a), Some(b)) if a > b)
}

fn setup_asset(assets: &[GithubAsset]) -> Option<&GithubAsset> {
    let installer = |asset: &&GithubAsset| {
        let name = asset.name.to_ascii_lowercase();
        name.ends_with(".exe") && name.contains("setup")
    };
    assets.iter().find(installer)
}

fn release_from(github: GithubRelease) -> Result<Option<Release>, String> {
    if github.draft || github.prerelease { return Ok(None); }
    let Some(version) = version_parts(&github.tag_name) else { return Ok(None) };
    let asset = setup_asset(&github.assets).ok_or(NO_INSTALLER)?;
    let sha256 = asset.digest.as_deref().and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|hex| hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase);
    Ok(Some(Release {
        version: format!("{}.{}.{}", version[0], version[1], version[2]),
        notes: github.body.unwrap_or_default(),
        published: github.published_at,
        url: asset.browser_download_url.clone(),
        size: asset.size,
        sha256,
    }))
}

fn client(version: &str) -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(format!("Aster/{version} (game launcher; +https://github.com/{REPOSITORY})"))
        .connect_timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap_or_default()
}

pub async fn check(current: String) -> Result<UpdateCheck, String> {
    let address = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
    let response = client(&current).get(address).header("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(15)).send().await
        .map_err(|error| { crate::log::warn(&format!("aster update: check failed: {error}")); CHECK_ERROR.to_owned() })?;
    // No release published yet: nothing to offer.
    if response.status() == reqwest::StatusCode::NOT_FOUND { return Ok(UpdateCheck { current, release: None }); }
    if !response.status().is_success() {
        crate::log::warn(&format!("aster update: GitHub answered {}", response.status()));
        return Err(CHECK_ERROR.into());
    }
    let github: GithubRelease = response.json().await.map_err(|_| CHECK_ERROR.to_owned())?;
    let release = release_from(github)?.filter(|release| newer(&release.version, &current));
    Ok(UpdateCheck { current, release })
}

fn updates_folder() -> PathBuf {
    crate::paths::get().cache().join("Updates")
}

/// Downloads the setup of `release` into Cache\Updates, reporting 0..=1. The file is checked against the size
/// and digest GitHub gave; a damaged copy is removed.
async fn download(release: &Release, current: &str, progress: impl Fn(f64)) -> Result<PathBuf, String> {
    use futures::StreamExt;
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncWriteExt;
    let folder = updates_folder();
    tokio::fs::create_dir_all(&folder).await.map_err(|_| DOWNLOAD_ERROR.to_owned())?;
    // Earlier downloads are of no use any more.
    if let Ok(mut entries) = tokio::fs::read_dir(&folder).await {
        while let Ok(Some(entry)) = entries.next_entry().await { let _ = tokio::fs::remove_file(entry.path()).await; }
    }
    let target = folder.join(format!("Aster-Setup-{}.exe", release.version));
    let partial = target.with_extension("part");
    let response = client(current).get(&release.url).send().await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| { crate::log::warn(&format!("aster update: download failed: {error}")); DOWNLOAD_ERROR.to_owned() })?;
    let total = response.content_length().unwrap_or(release.size).max(1);
    let mut file = tokio::fs::File::create(&partial).await.map_err(|_| DOWNLOAD_ERROR.to_owned())?;
    let mut hash = Sha256::new();
    let mut received = 0u64;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| { crate::log::warn(&format!("aster update: download broke off: {error}")); DOWNLOAD_ERROR.to_owned() })?;
        hash.update(&chunk);
        file.write_all(&chunk).await.map_err(|_| DOWNLOAD_ERROR.to_owned())?;
        received += chunk.len() as u64;
        progress((received as f64 / total as f64).min(1.0));
    }
    file.flush().await.map_err(|_| DOWNLOAD_ERROR.to_owned())?;
    drop(file);
    let digest = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    // A setup GitHub publishes without its SHA-256 is never run: the size alone proves nothing.
    let intact = received == release.size && release.sha256.as_deref().is_some_and(|expected| expected == digest);
    if !intact {
        crate::log::warn(&format!("aster update: download rejected, {received} of {} bytes, digest match {}",
            release.size, release.sha256.as_deref().map_or("not published".into(), |expected| (expected == digest).to_string())));
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(DAMAGED.into());
    }
    tokio::fs::rename(&partial, &target).await.map_err(|_| DOWNLOAD_ERROR.to_owned())?;
    Ok(target)
}

/// Share of the bar given to the download; the installation fills the rest.
const DOWNLOAD_SHARE: f64 = 0.6;

pub async fn install(release: Release, current: String, events: tauri::ipc::Channel<UpdateEvent>) -> Result<(), String> {
    if !newer(&release.version, &current) { return Err(INSTALL_ERROR.into()); }
    let report = |share: f64| { let _ = events.send(UpdateEvent::Progress { share }); };
    report(0.0);
    let setup = download(&release, &current, |share| report(share * DOWNLOAD_SHARE)).await?;
    let _ = events.send(UpdateEvent::Installing);
    crate::log::info(&format!("aster update: installing {}", release.version));
    let progress = updates_folder().join("install-progress.txt");
    let events_for_install = events.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        native::run_setup(&setup, &progress, |percent| {
            let _ = events_for_install.send(UpdateEvent::Progress { share: DOWNLOAD_SHARE + (1.0 - DOWNLOAD_SHARE) * percent });
        })
    }).await.map_err(|_| INSTALL_ERROR.to_owned())?;
    match result {
        Ok(code) => {
            crate::log::info(&format!("aster update: {} installed (setup exit {code})", release.version));
            report(1.0);
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// Starts this Aster again once the update is installed, in the mode it is in now.
pub fn restart(app: &tauri::AppHandle) -> Result<(), String> {
    #[cfg(windows)]
    {
        // Started by Windows as this account's shell: the launcher starts Aster again after an unclean exit.
        if crate::shell_mode::launched_as_shell() {
            crate::log::info("aster update: restarting through the sign-in launcher");
            app.exit(RESTART_EXIT);
            return Ok(());
        }
        let mode = if crate::gaming_mode::active() { "--gaming-mode" } else { "--desktop-mode" };
        let exe = std::env::current_exe().map_err(|_| RESTART_ERROR.to_owned())?;
        std::process::Command::new(&exe).args([RELAUNCH, &std::process::id().to_string(), mode]).spawn()
            .map_err(|error| { crate::log::warn(&format!("aster update: relaunch helper not started: {error}")); RESTART_ERROR.to_owned() })?;
        // Aster holds this session's desktop: the copy that follows takes it over, so Explorer must not come back
        // in between. The helper opens it if that copy doesn't start.
        if crate::shell_mode::uses_live_shell() { crate::shell_mode::hand_over_desktop(); }
        crate::log::info(&format!("aster update: restarting in {mode}"));
        app.exit(0);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        app.restart();
    }
}

/// `aster.exe --relaunch-after <pid> <mode>`: waits for that Aster to end, then starts Aster in `mode`.
pub fn relaunch_from_command_line() {
    #[cfg(windows)]
    {
        let mut args = std::env::args().skip(2);
        let Some(pid) = args.next().and_then(|pid| pid.parse::<u32>().ok()) else { return };
        let mode = match args.next().as_deref() { Some("--gaming-mode") => "--gaming-mode", _ => "--desktop-mode" };
        native::wait_for_exit(pid, std::time::Duration::from_secs(30));
        let Ok(exe) = std::env::current_exe() else { return };
        let started = std::process::Command::new(&exe).arg(mode).spawn();
        let gaming = mode == "--gaming-mode";
        let failed = match started {
            Err(_) => true,
            // A copy that ends at once never took the desktop over.
            Ok(mut child) => {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
                loop {
                    if let Ok(Some(_)) = child.try_wait() { break true; }
                    if std::time::Instant::now() >= deadline { break false; }
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
            }
        };
        if failed && gaming && !crate::shell_mode::desktop_open() { let _ = crate::shell_mode::open_desktop(); }
    }
}

#[cfg(windows)]
mod native {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::Path;
    use std::time::Duration;

    pub fn wait_for_exit(pid: u32, limit: Duration) {
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if process.is_null() { return; }
        let process = unsafe { OwnedHandle::from_raw_handle(process) };
        unsafe { WaitForSingleObject(process.as_raw_handle(), limit.as_millis().min(u32::MAX as u128) as u32) };
    }

    /// Runs `setup --update <progress file>` elevated and waits for it, passing its percentage on as 0..=1.
    pub fn run_setup(setup: &Path, progress: &Path, report: impl Fn(f64)) -> Result<u32, String> {
        use base64::Engine;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::{
            Foundation::{GetLastError, ERROR_CANCELLED, WAIT_TIMEOUT},
            System::Threading::{GetExitCodeProcess, WaitForSingleObject},
            UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
        };
        let _ = std::fs::remove_file(progress);
        let wide = |text: &std::ffi::OsStr| text.encode_wide().chain([0]).collect::<Vec<u16>>();
        let place = base64::engine::general_purpose::STANDARD.encode(progress.to_string_lossy().as_bytes());
        let (file, verb, arguments) = (wide(setup.as_os_str()), wide("runas".as_ref()), wide(format!("--update {place}").as_ref()));
        let process = unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            info.lpParameters = arguments.as_ptr();
            if ShellExecuteExW(&mut info) == 0 {
                let error = GetLastError();
                crate::log::warn(&format!("aster update: setup not started, error {error}"));
                return Err(if error == ERROR_CANCELLED { super::DECLINED }
                    else if crate::launcher::blocked_by_windows(error as i32) { super::BLOCKED }
                    else { super::INSTALL_ERROR }.into());
            }
            if info.hProcess.is_null() { return Err(super::INSTALL_ERROR.into()); }
            OwnedHandle::from_raw_handle(info.hProcess)
        };
        // Permission given: the screen stops asking for it.
        report(0.0);
        let mut last = -1.0;
        while unsafe { WaitForSingleObject(process.as_raw_handle(), 250) } == WAIT_TIMEOUT {
            if let Some(percent) = std::fs::read_to_string(progress).ok().and_then(|text| text.trim().parse::<f64>().ok()) {
                let share = (percent / 100.0).clamp(0.0, 1.0);
                if share > last { last = share; report(share); }
            }
        }
        let mut code = 1u32;
        unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) };
        let _ = std::fs::remove_file(progress);
        match code {
            0 | 3010 => Ok(code),
            1602 | 1223 => Err(super::DECLINED.into()),
            other => {
                crate::log::warn(&format!("aster update: setup ended with {other}"));
                Err(super::INSTALL_ERROR.into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("v1.0.10", "1.0.9"));
        assert!(newer("2.0", "1.9.9"));
        assert!(!newer("v1.0.0", "1.0.0"));
        assert!(!newer("1.0.0-beta", "1.0.0"));
        assert!(!newer("latest", "1.0.0"));
        assert!(!newer("1.2.3.4", "1.0.0"));
    }

    fn asset(name: &str, digest: Option<&str>) -> GithubAsset {
        GithubAsset { name: name.into(), browser_download_url: format!("https://example.invalid/{name}"), size: 10, digest: digest.map(Into::into) }
    }

    #[test]
    fn the_setup_is_the_release_asset() {
        let digest = format!("sha256:{}", "A".repeat(64));
        let github = GithubRelease { tag_name: "v1.1.0".into(), body: Some("## New\n- Thing".into()), published_at: None, draft: false, prerelease: false,
            assets: vec![asset("Aster-1.1.0.msi", None), asset("Aster Setup.exe", Some(&digest))] };
        let release = release_from(github).unwrap().unwrap();
        assert_eq!(release.version, "1.1.0");
        assert!(release.url.ends_with("Aster Setup.exe"));
        assert_eq!(release.sha256.as_deref(), Some("a".repeat(64).as_str()));
    }

    #[test]
    fn drafts_and_prereleases_are_not_offered() {
        let github = GithubRelease { tag_name: "v9.0.0".into(), body: None, published_at: None, draft: false, prerelease: true, assets: vec![asset("Aster Setup.exe", None)] };
        assert_eq!(release_from(github), Ok(None));
    }
}
