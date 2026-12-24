//! An opt-in Nintendo DS core update for the official RetroArch 1.22.2 bundle.
//! Leave the bundled DLL and every saved profile in place. Custom paths and
//! custom builds never opt in, even if they have the same file name.
use super::{directory, download, installed_package, package, plain_path, DownloadSource,
    Extraction, Staging, BUSY, FAILED, INSTALL, INVALID, PACKAGE_MARK};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const RELEASE: DownloadSource = DownloadSource {
    url: "https://github.com/JesseTG/melonds-ds/releases/download/v1.4.0/melondsds_libretro-win32-x86_64-Release.zip",
    sha256: "f03af0318fee91a83880f438b369a1368fea6b5c1524a09dde849ca8fa68603f",
    bytes: 2_732_973,
};
const BUNDLE: &str = "retroarch.exe";
const CORE: &str = "melondsds_libretro.dll";
const UPDATE: &str = ".aster-melondsds-1.4.0";
const ARCHIVE_ROOT: &str = "melondsds_libretro-win32-x86_64-Release";
const ORIGINAL: [(&str, u64, &str); 2] = [
    (BUNDLE, 18_641_482, "81c11b6f24932bf7918f05eee8928035bff3887335fd2a081507c75e9d94d06a"),
    ("cores/melondsds_libretro.dll", 4_846_263, "e4c3b13ccec6bbea4ea2c0ad6b29d79dd602677c230c6f9acfa3014dc3436739"),
];
const CONTENTS: [(&str, u64, &str); 3] = [
    ("cores/melondsds_libretro.dll", 9_670_091, "c7e6b58c667075a2a9868f2c3ba7a98e24200410a6da3051a7c555f1f0eef8ef"),
    ("info/melondsds_libretro.info", 2_209, "cf783ae21ea6265af4a8bd5848cfe26e40aab33d45c65c55b08a9d8d740062c8"),
    ("cores/melondsds-LICENSE.txt", 122_534, "03567229d97e95c45251ab1b0603e9e9489a042a9bf87f07f582e12ea454221c"),
];

pub(crate) fn stock_arguments(binary: &Path, args: &[String]) -> bool {
    matches!(args, [flag, core, token] if flag == "-L" && token == "{rom}"
        && binary.parent().is_some_and(|root| root.join("cores").join(CORE) == Path::new(core)))
}

fn matches_hash(path: &Path, size: u64, sha: &str) -> bool {
    if !path.ancestors().all(plain_path) || !path.is_file() { return false; }
    let Ok(file) = File::open(path) else { return false; };
    let mut digest = Sha256::new();
    io::copy(&mut file.take(size + 1), &mut digest).ok() == Some(size)
        && format!("{:x}", digest.finalize()) == sha
}

fn verified(folder: &Path, files: &[(&str, u64, &str)]) -> bool {
    files.iter().all(|&(name, size, sha)| matches_hash(&folder.join(name), size, sha))
}

fn managed_root(binary: &Path) -> Option<PathBuf> {
    let bundle = package("retroarch")?;
    let root = directory().join("retroarch");
    if root.join(BUNDLE) != binary || !root.join(PACKAGE_MARK).ancestors().all(plain_path)
        || !root.join(PACKAGE_MARK).metadata().is_ok_and(|m| m.is_file() && m.len() == 64)
        || installed_package(&root).as_deref() != Some(bundle.source.sha256)
        || !verified(&root, &ORIGINAL) { return None; }
    Some(root)
}

fn absent(folder: &Path) -> bool {
    fs::symlink_metadata(folder).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

pub(crate) fn available(binary: &Path) -> bool {
    managed_root(binary).is_some_and(|root| absent(&root.join(UPDATE)))
}

pub(crate) fn selected(binary: &Path) -> Option<String> {
    let folder = binary.parent()?.join(UPDATE);
    if !plain_path(&folder) || !folder.is_dir() { return None; }
    managed_root(binary)?;
    verified(&folder, &CONTENTS).then(|| folder.join("cores").join(CORE).to_string_lossy().into_owned())
}

fn unpack_core(archive: File, output: &Path) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(archive).map_err(|_| INVALID)?;
    let mut target = Extraction { output, remaining: 10_000_000 };
    for (name, size, _) in CONTENTS {
        let mut entry = zip.by_name(&format!("{ARCHIVE_ROOT}/{name}")).map_err(|_| INVALID)?;
        if entry.is_symlink() || entry.is_dir() || entry.size() != size { return Err(INVALID.into()); }
        target.write(Path::new(name), false, size, &mut entry)?;
    }
    if !verified(output, &CONTENTS) { return Err(INVALID.into()); }
    Ok(())
}

pub(crate) async fn install(binary: PathBuf) -> Result<(), String> {
    let _guard = INSTALL.try_lock().map_err(|_| "An emulator update is already running")?;
    let expected = binary.clone();
    let stage = tauri::async_runtime::spawn_blocking(move || {
        if !available(&expected) { return Err(INVALID.to_owned()); }
        if crate::emulators::managed_binary_running(&expected).unwrap_or(true) { return Err(BUSY.into()); }
        Staging::create(&directory()).map_err(|_| FAILED.to_owned())
    }).await.map_err(|_| FAILED)??;
    let archive = download("melonDS DS", &RELEASE, &stage.0.join("core.zip"), None, |_, _| {}).await?
        .ok_or(FAILED)?;
    tauri::async_runtime::spawn_blocking(move || {
        let output = stage.0.join("verified");
        unpack_core(archive, &output)?;
        let root = managed_root(&binary).ok_or(INVALID)?;
        if crate::emulators::managed_binary_running(&binary).unwrap_or(true) { return Err(BUSY.into()); }
        let dest = root.join(UPDATE);
        if !absent(&dest) { return Err(INVALID.into()); }
        // On Windows a directory rename never replaces a pre-existing directory.
        fs::rename(output, dest).map_err(|_| FAILED.to_owned())
    }).await.map_err(|_| FAILED)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn melonds_update_leaves_custom_paths_and_options_alone() {
        let root = std::env::temp_dir();
        let exe = root.join(BUNDLE);
        let mut args = vec!["-L".to_owned(), root.join("cores").join(CORE).to_string_lossy().into_owned(), "{rom}".into()];
        assert!(stock_arguments(&exe, &args));
        args.push("--appendconfig".into());
        assert!(!stock_arguments(&exe, &args));
        args.pop();
        args[1] = root.join("personal").join(CORE).to_string_lossy().into_owned();
        assert!(!stock_arguments(&exe, &args));
        assert!(!stock_arguments(&exe, &[]));
    }

    #[test]
    fn melonds_update_rejects_replaced_or_truncated_files() {
        let stage = Staging::create(&std::env::temp_dir()).unwrap();
        let file = stage.0.join(CORE);
        let expected = format!("{:x}", Sha256::digest(b"abc"));
        assert!(absent(&file));
        fs::write(&file, b"abc").unwrap();
        assert!(!absent(&file));
        assert!(matches_hash(&file, 3, &expected));
        assert!(!matches_hash(&file, 2, &expected));
        fs::write(&file, b"xbc").unwrap();
        assert!(!matches_hash(&file, 3, &expected));
    }
}
