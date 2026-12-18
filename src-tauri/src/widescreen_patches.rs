//! Settings › Emulation › «Download every Widescreen Patch available for your games» (Andrea, 9 Dec, 137).
//!
//! Only PlayStation 2 needs a download. DuckStation, Dolphin, Flycast and xemu carry their widescreen fixes
//! inside the emulator, and Aster turns them on with «Apply Widescreen Patches when available». PCSX2 reads its
//! patches from `resources/patches.zip`, which its authors publish on their own, newer than any PCSX2 release,
//! at github.com/PCSX2/pcsx2_patches. Aster takes the newest one, checks it against GitHub's SHA-256, and puts it
//! in every PCSX2 folder the player has, keeping the file it replaces beside it as `patches.zip.previous`.
//! It covers every PS2 game PCSX2 has a patch for, so each game of the library finds its own.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use crate::emulator_portable::{download, github_asset, DownloadSource};
use crate::store::AppState;

const REPO: &str = "PCSX2/pcsx2_patches";
const NO_PCSX2: &str = "Set up PCSX2 first: the Widescreen Patches are for PlayStation 2 games";
const NO_RELEASE: &str = "The Widescreen Patches could not be found online. Try again later";
const NOT_WRITTEN: &str = "The Widescreen Patches could not be saved in PCSX2's folder";

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidescreenPatchesReport {
    /// PCSX2 folders that now have the newest patches (updated now, or already up to date).
    folders: usize,
    /// Of those, the ones whose patches were replaced now.
    updated: usize,
    bytes: u64,
}

/// Each PCSX2 the player has: Aster's own copy and the ones set up in emulator profiles, by their
/// `resources` folder, which must already hold PCSX2's patches.zip.
fn resource_folders(app: &AppHandle) -> Vec<PathBuf> {
    let settings = app.state::<AppState>().user.lock().unwrap().settings.clone();
    let mut folders = vec![crate::emulator_portable::directory().join("pcsx2").join("resources")];
    folders.extend(crate::emulators::bios_targets(&settings).into_iter()
        .filter(|target| target.preset == "pcsx2")
        .filter_map(|target| Some(Path::new(&target.executable).parent()?.join("resources"))));
    let mut seen = HashSet::new();
    folders.into_iter()
        .filter(|folder| folder.join("patches.zip").is_file())
        .filter(|folder| seen.insert(folder.to_string_lossy().to_lowercase()))
        .collect()
}

fn sha256(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest).ok()?;
    Some(format!("{:x}", digest.finalize()))
}

#[tauri::command]
pub async fn widescreen_patches_download(app: AppHandle) -> Result<WidescreenPatchesReport, String> {
    let folders = resource_folders(&app);
    if folders.is_empty() { return Err(NO_PCSX2.into()); }

    let request = crate::art::client().get(format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .header("Accept", "application/vnd.github+json");
    let release = crate::art::get_json(request).await.ok_or(NO_RELEASE)?;
    let (url, digest, bytes) = github_asset(REPO, &release, |name| name == "patches.zip").ok_or(NO_RELEASE)?;
    let stale: Vec<&PathBuf> = folders.iter().filter(|folder| sha256(&folder.join("patches.zip")).as_deref() != Some(digest.as_str())).collect();
    crate::log::info(&format!("widescreen patches: {} PCSX2 folder(s), {} to update", folders.len(), stale.len()));
    if stale.is_empty() { return Ok(WidescreenPatchesReport { folders: folders.len(), updated: 0, bytes }); }

    // One download, kept in Aster's cache, copied into each folder.
    let cache = crate::paths::get().cache().join("widescreen-patches");
    fs::create_dir_all(&cache).map_err(|_| NOT_WRITTEN)?;
    let downloaded = cache.join(format!("{digest}.zip"));
    if sha256(&downloaded).as_deref() != Some(digest.as_str()) {
        let source = DownloadSource { url: Box::leak(url.into_boxed_str()), sha256: Box::leak(digest.clone().into_boxed_str()), bytes };
        let partial = cache.join(format!("{digest}.part"));
        let file = download("widescreen-patches", &source, &partial, None, |_, _| {}).await?.ok_or(NO_RELEASE)?;
        drop(file);
        fs::rename(&partial, &downloaded).map_err(|_| NOT_WRITTEN)?;
    }

    let mut updated = 0;
    for folder in &stale {
        let target = folder.join("patches.zip");
        let incoming = folder.join("patches.zip.download");
        let written = fs::copy(&downloaded, &incoming).is_ok()
            && fs::rename(&target, folder.join("patches.zip.previous")).is_ok()
            && fs::rename(&incoming, &target).is_ok();
        if written { updated += 1; } else {
            let _ = fs::remove_file(&incoming);
            crate::log::warn(&format!("widescreen patches: could not replace the file in {}", folder.display()));
        }
    }
    if updated == 0 { return Err(NOT_WRITTEN.into()); }
    Ok(WidescreenPatchesReport { folders: folders.len() - stale.len() + updated, updated, bytes })
}
