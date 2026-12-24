use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::emulators::rom_discovery::plain_path;
use crate::failure::{Code, Failure};

#[path = "xenia_patches.rs"]
pub(crate) mod xenia_patches;
#[path = "melonds_core.rs"]
pub(crate) mod melonds_core;

const FAILED: &str = "The emulator installation did not finish successfully";
const INVALID: &str = "The emulator package could not be verified";
const DOWNLOAD_INTERRUPTED: Failure = Failure::fixed(Code::EmulatorDownloadInterrupted, "The emulator download was interrupted");
const MAX_EXTRACTED: u64 = 512 * 1024 * 1024;
static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) struct DownloadSource {
    pub(crate) url: &'static str,
    /// Empty only for Eden's nightly builds, which publish no checksum: they are taken over HTTPS from
    /// Eden's own server alone (Andrea, 9 Dec: «Gli update li prendi da qui per Eden»).
    pub(crate) sha256: &'static str,
    pub(crate) bytes: u64,
}

impl DownloadSource {
    /// What names this exact file: its SHA-256, or a hash of its address when no checksum is published
    /// (each nightly has its own address).
    fn key(&self) -> String {
        if !self.sha256.is_empty() { return self.sha256.to_owned(); }
        format!("{:x}", Sha256::digest(self.url.as_bytes()))
    }
}

pub(crate) struct Package {
    id: &'static str,
    source: DownloadSource,
    executable: &'static str,
}

impl Package {
    fn download_size(&self) -> u64 {
        self.source.bytes + if self.id == "retroarch" { RETROARCH_CORES.bytes } else { 0 }
    }
}

const RETROARCH_ROOT: &str = "RetroArch-Win64";
const RETROARCH_CORES: DownloadSource = DownloadSource {
    url: "https://buildbot.libretro.com/stable/1.22.2/windows/x86_64/RetroArch_cores.7z",
    sha256: "86b871e11b9b4772ac644b40a38f2c8e9449da1f355eae7da08aa061148547b0",
    bytes: 229_761_684,
};
const RETROARCH_PLATFORMS: &[(&str, &str, &[&str])] = &[
    ("sega-cd", "genesis_plus_gx_libretro.dll", &["chd", "cue"]),
    ("fbneo", "fbneo_libretro.dll", &["zip", "7z"]),
    ("dos", "dosbox_pure_libretro.dll", &["dosz", "zip"]),
    ("scummvm", "scummvm_libretro.dll", &["scummvm"]),
    ("nes", "fceumm_libretro.dll", &["nes", "unif", "unf"]),
    ("fds", "fceumm_libretro.dll", &["fds"]),
    ("snes", "snes9x_libretro.dll", &["sfc", "smc", "swc", "fig"]),
    ("gb", "mgba_libretro.dll", &["gb"]),
    ("gbc", "mgba_libretro.dll", &["gbc"]),
    ("gba", "mgba_libretro.dll", &["gba", "zip", "7z"]),
    ("n64", "mupen64plus_next_libretro.dll", &["n64", "v64", "z64"]),
    ("nds", "melondsds_libretro.dll", &["nds"]),
    ("master-system", "genesis_plus_gx_libretro.dll", &["sms"]),
    ("mega-drive", "genesis_plus_gx_libretro.dll", &["gen", "mdx", "md", "smd", "bin"]),
];

pub(crate) fn retroarch_extensions(platform: &str) -> &'static [&'static str] {
    RETROARCH_PLATFORMS.iter().find(|(id, _, _)| *id == platform).map_or(&[], |(_, _, extensions)| *extensions)
}

pub(crate) fn retroarch_core_name(platform: &str) -> Option<&'static str> {
    RETROARCH_PLATFORMS.iter().find(|(id, _, _)| *id == platform).map(|(_, file, _)| *file)
}

pub(crate) fn retroarch_cores(folder: &Path) -> BTreeMap<&'static str, String> {
    let cores = folder.join("cores");
    if !plain_path(&cores) { return BTreeMap::new(); }
    RETROARCH_PLATFORMS.iter().filter_map(|(id, filename, _)| {
        let path = cores.join(filename);
        (path.is_file() && plain_path(&path)).then(|| (*id, crate::library::real_path(&path.to_string_lossy())))
    }).collect()
}

pub(crate) fn package(preset: &str) -> Option<Package> {
    if !cfg!(all(windows, target_arch = "x86_64")) { return None; }
    Some(match preset {
        "flycast" => Package {
            id: "flycast",
            source: DownloadSource {
                url: "https://github.com/flyinghead/flycast/releases/download/v2.7/flycast-win64-2.7.zip",
                sha256: "7edf489ba6b3053703a18ce8233767eb71a2d89e4bda0421b312c2167a739161",
                bytes: 9_885_102,
            },
            executable: "flycast.exe",
        },
        // Original Xbox. xbased emulates the console's kernel itself, so it needs no BIOS, MCPX or hard
        // disk image, and it reads ISO, XISO, CHD, CCI and game folders.
        "xbased" => Package {
            id: "xbased",
            source: DownloadSource {
                url: "https://github.com/crazyriddler/xbased/releases/download/v1.4.4/xbased-1.4.4-windows-x64.zip",
                sha256: "3b213011c77807c34ee3ba1ba19909be7e7a39c186d1d0ea794a9799229c6eb0",
                bytes: 12_366_578,
            },
            executable: "xbased.exe",
        },
        "ppsspp" => Package {
            id: "ppsspp",
            source: DownloadSource {
                url: "https://github.com/hrydgard/ppsspp/releases/download/v1.20.4/PPSSPP-v1.20.4-Windows-x64.zip",
                sha256: "fbc9cd2f5131b159a92424e5c458c35ce43ba603cdded64dfc98e4bd4f17ff93",
                bytes: 20_390_334,
            },
            executable: "PPSSPPWindows64.exe",
        },
        "xenia" => Package {
            id: "xenia",
            source: DownloadSource {
                url: "https://github.com/xenia-canary/xenia-canary/releases/download/60622f4/xenia_canary_windows.7z",
                sha256: "545847cd235deeb317e945fd323fd377c6b7d0cc9d247474fbfd076f322dfbb9",
                bytes: 4_042_226,
            },
            executable: "xenia_canary.exe",
        },
        "pcsx2" => Package {
            id: "pcsx2",
            source: DownloadSource {
                url: "https://github.com/PCSX2/pcsx2/releases/download/v2.8.2/pcsx2-v2.8.2-windows-x64-Qt.7z",
                sha256: "7dfc829ca1994cc1045ac49f05e39b6cf968b72e6a374c40e05c2a2b4ac200b4",
                bytes: 25_670_075,
            },
            executable: "pcsx2-qt.exe",
        },
        "rpcs3" => Package {
            id: "rpcs3",
            source: DownloadSource {
                url: "https://github.com/RPCS3/rpcs3-binaries-win/releases/download/build-67d376314e61f6505b59cbe63734dacbac8528b4/rpcs3-v0.0.44-20684-67d37631_win64_msvc.7z",
                sha256: "b7b82dc14fc0071494e531299451a8b0d1dac5351ca22358890f59de199eb3d9",
                bytes: 37_601_087,
            },
            executable: "rpcs3.exe",
        },
        "retroarch" => Package {
            id: "retroarch",
            source: DownloadSource {
                url: "https://buildbot.libretro.com/stable/1.22.2/windows/x86_64/RetroArch.7z",
                sha256: "b2139b1d0f9d4526dc6b5ce23cbb3efdc766096fa6f2c3df016818b486ac6372",
                bytes: 202_509_078,
            },
            executable: "retroarch.exe",
        },
        "dolphin" => Package {
            id: "dolphin",
            source: DownloadSource {
                url: "https://dl.dolphin-emu.org/releases/2609b/dolphin-2609b-x64.7z",
                sha256: "926eb7594d885b4fba8fd9807058d90618efab4b3d75d1ef297022ba14925133",
                bytes: 20_028_240,
            },
            executable: "Dolphin.exe",
        },
        "cemu" => Package {
            id: "cemu",
            source: DownloadSource {
                url: "https://github.com/cemu-project/Cemu/releases/download/v2.6/cemu-2.6-windows-x64.zip",
                sha256: "a6bcc2bc42a362d10213819948f3152fae7d47f70067f25939b51d3ddcfb0896",
                bytes: 26_374_093,
            },
            executable: "Cemu.exe",
        },
        "azahar" => Package {
            id: "azahar",
            source: DownloadSource {
                url: "https://github.com/azahar-emu/azahar/releases/download/2127.1/azahar-windows-mxe-2127.1.zip",
                sha256: "36fb9a0c76b12cf9a539a4061fa51f421de6ec1f0cc377b6cef2f3089675fede",
                bytes: 94_280_089,
            },
            executable: "azahar.exe",
        },
        "eden" => Package {
            id: "eden",
            source: DownloadSource {
                url: "https://stable.eden-emu.dev/v0.2.1/Eden-Windows-v0.2.1-amd64-msvc-standard.zip",
                sha256: "ff498e5da9630216926ac3cbe9fb493b14930665c728a40a8f5b59507fdd7ebf",
                bytes: 31_319_001,
            },
            executable: "eden.exe",
        },
        "vita3k" => Package {
            id: "vita3k",
            source: DownloadSource {
                url: "https://github.com/Vita3K/Vita3K-builds/releases/download/4509/vita3k-4509-c4db4171-windows-x86_64.7z",
                sha256: "38f80c85265ee56af92b801b9895043d7f7d1b0a403b13f275b92084ff7c0606",
                bytes: 24_870_235,
            },
            executable: "Vita3K.exe",
        },
        "duckstation" => Package {
            id: "duckstation",
            source: DownloadSource {
                url: "https://github.com/stenzek/duckstation/releases/download/v0.1-12777/duckstation-windows-x64-release.zip",
                sha256: "6e3d9840cff53593cf1b8fc8540be163449c3606b1d17ae31d5f8b4db4944278",
                bytes: 75_137_257,
            },
            executable: "duckstation-qt-x64-ReleaseLTCG.exe",
        },
        // mGBA's releases carry no checksum on GitHub: this one is the file's own SHA-256, as Scoop publishes it.
        "mgba" => Package {
            id: "mgba",
            source: DownloadSource {
                url: "https://github.com/mgba-emu/mgba/releases/download/0.10.5/mGBA-0.10.5-win64.7z",
                sha256: "b497a57c7d9093834dadc64f33a90f7c411439c21fdb8a0143255a45ea37563a",
                bytes: 14_156_919,
            },
            executable: "mGBA.exe",
        },
        "mesen" => Package {
            id: "mesen",
            source: DownloadSource {
                url: "https://github.com/nesdev-org/MesenCE/releases/download/2.2.1/Mesen_2.2.1_Windows.zip",
                sha256: "c19e10b3b3865eb0e86e4d01bf09a5027a4452081c04b5bd5b6cbbf76e346fd6",
                bytes: 34_259_023,
            },
            executable: "Mesen.exe",
        },
        "melonds" => Package {
            id: "melonds",
            source: DownloadSource {
                url: "https://github.com/melonDS-emu/melonDS/releases/download/1.1/melonDS-1.1-windows-x86_64.zip",
                sha256: "9f3f8a244103be20b5b657af5b0ed1b2a66bb20a7181476a6d294c9a53d4f8c8",
                bytes: 19_484_283,
            },
            executable: "melonDS.exe",
        },
        "mednafen" => Package {
            id: "mednafen",
            source: DownloadSource {
                url: "https://mednafen.github.io/releases/files/mednafen-1.32.1-win64.zip",
                sha256: "3b680ce6b50a17bcbb2ac611e38962ee469e399b412cc435ffacd6e7f6fb1982",
                bytes: 7_144_801,
            },
            executable: "mednafen.exe",
        },
        "mame" => Package {
            id: "mame",
            source: DownloadSource {
                url: "https://github.com/mamedev/mame/releases/download/mame0289/mame0289b_x64.exe",
                sha256: "a1aa7912168c9d1b05e611906bc21b8b9be3935822aead36d12a1da363150b7d",
                bytes: 87_626_249,
            },
            executable: "mame.exe",
        },
        _ => return None,
    })
}

pub(crate) fn directory() -> PathBuf {
    let paths = crate::paths::get();
    paths.root().unwrap_or_else(|| paths.data()).join("Emulators")
}

struct Staging(PathBuf);

impl Staging {
    fn create(root: &Path) -> io::Result<Self> {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let path = root.join(format!(".incoming-{}-{nonce}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn safe_member(path: &Path) -> bool {
    path.components().all(|component| match component {
        Component::Normal(name) => name.to_str().is_some_and(|name| !name.ends_with(['.', ' ']) &&
            !name.contains([':', '<', '>', '|', '?', '*', '"', '\\', '/']) &&
            !name.chars().any(|c| c.is_control()) &&
            !matches!(name.split('.').next().unwrap_or_default().to_ascii_uppercase().as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9" |
                "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9")),
        _ => false,
    }) && path.file_name().is_some()
}

struct Extraction<'a> {
    output: &'a Path,
    remaining: u64,
}

impl Extraction<'_> {
    fn write(&mut self, relative: &Path, directory: bool, size: u64, input: &mut dyn Read) -> Result<(), String> {
        if !safe_member(relative) { return Err(INVALID.into()); }
        let path = self.output.join(relative);
        if directory {
            return fs::create_dir_all(&path).map_err(|_| FAILED.into());
        }
        self.remaining = self.remaining.checked_sub(size).ok_or(INVALID)?;
        fs::create_dir_all(path.parent().ok_or(INVALID)?).map_err(|_| FAILED)?;
        let mut file = OpenOptions::new().create_new(true).write(true).open(&path).map_err(|_| INVALID)?;
        if io::copy(&mut input.take(size + 1), &mut file).map_err(|_| INVALID)? != size {
            return Err(INVALID.into());
        }
        #[cfg(windows)]
        if path.extension().and_then(|value| value.to_str()).is_some_and(|ext| ["exe", "dll"].iter().any(|name| ext.eq_ignore_ascii_case(name))) {
            // Preserve the usual Windows trust prompt when the archive was acquired by Aster.
            let mut zone = path.into_os_string();
            zone.push(":Zone.Identifier");
            fs::write(zone, "[ZoneTransfer]\r\nZoneId=3\r\n").map_err(|_| FAILED)?;
        }
        Ok(())
    }
}

fn unpack_7z(
    archive: File,
    extraction: &mut Extraction<'_>,
    memory_kib: usize,
    max_entries: usize,
    max_unpacked: u64,
    selected: Option<&HashSet<PathBuf>>,
) -> Result<(), String> {
    let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(archive, sevenz_rust2::Password::empty(), memory_kib)
        .map_err(|_| INVALID)?;
    reader.set_thread_count(1);
    let files = &reader.archive().files;
    if files.len() > max_entries || files.iter().try_fold(max_unpacked, |budget, entry|
        budget.checked_sub(entry.size())).is_none() { return Err(INVALID.into()); }
    reader.for_each_entries(|entry, input| {
        let attributes = entry.windows_attributes();
        let mode = (attributes >> 16) & 0o170000;
        let expected_mode = if entry.is_directory() { 0o040000 } else { 0o100000 };
        let path = Path::new(entry.name());
        if !safe_member(path) || entry.is_anti_item() || attributes & 0x400 != 0 || attributes & 0x8000 != 0 && mode != 0 && mode != expected_mode {
            return Err(io::Error::other(INVALID).into());
        }
        if selected.is_none_or(|paths| paths.contains(path)) {
            extraction.write(path, entry.is_directory(), entry.size(), input).map_err(io::Error::other)?;
        }
        // Continue drains and checks CRC even for skipped files in the solid block.
        Ok(true)
    }).map_err(|error| {
        crate::failure::warn(Code::EmulatorExtractionFailed, &format!("emulator 7z: extraction failed ({error})"));
        INVALID.to_owned()
    })
}

/// The folder holding the emulator's program: the archive's top, or the one folder an archive wraps it in.
fn executable_folder(output: &Path, expected_exe: &str) -> Option<PathBuf> {
    let present = |folder: &Path| fs::metadata(folder.join(expected_exe)).is_ok_and(|meta| meta.is_file() && meta.len() >= 2);
    if present(output) { return Some(output.to_owned()); }
    let mut entries = fs::read_dir(output).ok()?.flatten();
    let only = entries.next()?;
    if entries.next().is_some() || !only.file_type().ok()?.is_dir() { return None; }
    present(&only.path()).then(|| only.path())
}

fn unpack(archive: File, output: &Path, expected_exe: &str, seven_zip_memory_kib: Option<usize>, max_extracted: u64) -> Result<PathBuf, String> {
    fs::create_dir(output).map_err(|_| FAILED)?;
    let mut extraction = Extraction { output, remaining: max_extracted };
    if let Some(memory_kib) = seven_zip_memory_kib {
        unpack_7z(archive, &mut extraction, memory_kib, 4096, max_extracted, None)?;
    } else {
        let mut zip = zip::ZipArchive::new(archive).map_err(|_| INVALID)?;
        // xbased alone ships about 3,000 entries (its mods and cheats folders).
        if zip.len() > 8192 { return Err(INVALID.into()); }
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index).map_err(|_| INVALID)?;
            let path = entry.enclosed_name().ok_or(INVALID)?;
            if entry.is_symlink() { return Err(INVALID.into()); }
            extraction.write(&path, entry.is_dir(), entry.size(), &mut entry)?;
        }
    }
    executable_folder(output, expected_exe).ok_or_else(|| INVALID.into())
}

fn mame_archive(mut verified_wrapper: File, staging: &Path) -> Result<File, String> {
    // This offset belongs to the pinned MAME 0.289 x64 executable. Use only its 7z payload.
    verified_wrapper.seek(SeekFrom::Start(205_824)).map_err(|_| INVALID)?;
    let mut output = OpenOptions::new().create_new(true).read(true).write(true)
        .open(staging.join("mame.7z")).map_err(|_| FAILED)?;
    if io::copy(&mut verified_wrapper, &mut output).map_err(|_| FAILED)? != 87_420_425 {
        return Err(INVALID.into());
    }
    output.seek(SeekFrom::Start(0)).map_err(|_| FAILED)?;
    Ok(output)
}

fn unpack_retroarch(base: File, cores: File, output: &Path, expected_exe: &str) -> Result<PathBuf, String> {
    fs::create_dir(output).map_err(|_| FAILED)?;
    let base_budget = 544 * 1024 * 1024;
    let mut extraction = Extraction { output, remaining: base_budget };
    unpack_7z(base, &mut extraction, 96 * 1024, 16_384, base_budget, None)?;
    let contents = output.join(RETROARCH_ROOT);
    if !contents.join(expected_exe).is_file() { return Err(INVALID.into()); }
    unpack_retroarch_cores(cores, output, &retroarch_core_paths())?;
    Ok(contents)
}

fn retroarch_core_paths() -> HashSet<PathBuf> {
    RETROARCH_PLATFORMS.iter()
        .map(|(_, file, _)| Path::new(RETROARCH_ROOT).join("cores").join(file)).collect()
}

fn unpack_retroarch_cores(cores: File, output: &Path, selected: &HashSet<PathBuf>) -> Result<(), String> {
    let mut extraction = Extraction { output, remaining: 224 * 1024 * 1024 };
    unpack_7z(cores, &mut extraction, 96 * 1024, 256, 1500 * 1024 * 1024, Some(selected))?;
    if selected.iter().any(|path| !output.join(path).is_file()) { return Err(INVALID.into()); }
    Ok(())
}

// An earlier Aster release may have installed fewer cores from the same RetroArch release.
// Only repair a matching managed package. Leave custom binaries and settings in place.
fn missing_retroarch_cores(target: &Path, package: &Package) -> Result<HashSet<PathBuf>, String> {
    let cores = target.join("cores");
    let exe = target.join(package.executable);
    if package.id != "retroarch" || package.source.sha256.is_empty()
        || !target.ancestors().all(plain_path) || !plain_path(&cores) || !cores.is_dir()
        || !plain_path(&exe) || !exe.is_file() || !plain_path(&target.join(PACKAGE_MARK))
        || installed_package(target).as_deref() != Some(package.source.sha256) {
        return Err("Choose emulator executable".into());
    }
    let mut missing = HashSet::new();
    for member in retroarch_core_paths() {
        let path = cores.join(member.file_name().ok_or(INVALID)?);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && plain_path(&path) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => { missing.insert(member); }
            _ => return Err(FAILED.into()),
        }
    }
    Ok(missing)
}

fn add_retroarch_cores(target: &Path, package: &Package, stage: &Path, selected: &HashSet<PathBuf>) -> Result<(), String> {
    let missing = missing_retroarch_cores(target, package)?;
    if !missing.is_subset(selected) || missing.iter().any(|member| {
        let file = stage.join(member);
        !file.ancestors().all(plain_path) || !file.is_file()
    }) { return Err(FAILED.into()); }
    for member in missing {
        let destination = target.join("cores").join(member.file_name().ok_or(INVALID)?);
        // The staging directory is on the same volume. Linking publishes a complete file
        // without replacing a DLL created by someone else during extraction.
        fs::hard_link(stage.join(member), destination).map_err(|_| FAILED)?;
    }
    Ok(())
}

fn prepare_root(root: &Path) -> Result<(), String> {
    let parent = root.parent().filter(|parent| parent.is_absolute()).ok_or(FAILED)?;
    if !parent.ancestors().all(plain_path) { return Err(FAILED.into()); }
    match fs::create_dir(root) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists &&
            plain_path(root) && root.is_dir() => Ok(()),
        Err(_) => Err(FAILED.into()),
    }
}

pub(crate) async fn download(id: &str, package: &DownloadSource, path: &Path, cancelled: Option<&AtomicBool>,
    progress: impl Fn(&str, u64),
) -> Result<Option<File>, Failure> {
    use reqwest::header::{ACCEPT_ENCODING, CONTENT_RANGE, RANGE};
    use reqwest::StatusCode;

    let is_cancelled = || cancelled.is_some_and(|flag| flag.load(Ordering::Acquire));
    let wait = || async {
        if let Some(flag) = cancelled { crate::emulation_metadata::wait_for_cancellation(flag).await; }
        else { std::future::pending::<()>().await; }
    };
    if is_cancelled() { return Ok(None); }
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if !metadata.is_file() || !plain_path(path) { return Err(FAILED.into()); }
    }
    let mut options = tokio::fs::OpenOptions::new();
    options.create(true).read(true).write(true);
    #[cfg(windows)]
    options.share_mode(0).custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    let mut file = options.open(path).await.map_err(|_| FAILED)?;
    let mut offset = file.metadata().await.map_err(|_| FAILED)?.len();
    if offset > package.bytes {
        file.set_len(0).await.map_err(|_| FAILED)?;
        offset = 0;
    }
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::custom(|redirect| {
            let allowed = matches!(redirect.url().host_str(), Some("github.com" | "release-assets.githubusercontent.com" |
                "objects.githubusercontent.com" | "buildbot.libretro.com" | "dl.dolphin-emu.org" | "stable.eden-emu.dev" | "nightly.eden-emu.dev" |
                "mednafen.github.io"));
            if allowed && redirect.previous().len() < 5 { redirect.follow() } else { redirect.error("Unexpected package redirect") }
        }))
        .user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(12))
        .timeout(std::time::Duration::from_secs(600))
        .build().map_err(|_| FAILED)?;
    let mut response = if offset < package.bytes {
        let mut request = client.get(package.url).header(ACCEPT_ENCODING, "identity");
        if offset != 0 { request = request.header(RANGE, format!("bytes={offset}-")); }
        let response = tokio::select! {
            biased;
            _ = wait() => return Ok(None),
            response = request.send() => response.map_err(|_| DOWNLOAD_INTERRUPTED)?,
        };
        if response.status().is_server_error() || response.status() == StatusCode::REQUEST_TIMEOUT {
            return Err(DOWNLOAD_INTERRUPTED);
        }
        if response.status() == StatusCode::OK {
            file.set_len(0).await.map_err(|_| FAILED)?;
            offset = 0;
        } else {
            let expected = format!("bytes {offset}-{}/{}", package.bytes - 1, package.bytes);
            let received = response.headers().get(CONTENT_RANGE).and_then(|header| header.to_str().ok());
            if offset == 0 || response.status() != StatusCode::PARTIAL_CONTENT || received != Some(expected.as_str()) {
                return Err(FAILED.into());
            }
        }
        Some(response)
    } else { None };

    let mut digest = Sha256::new();
    let mut read = 0;
    let mut buffer = vec![0; 64 * 1024];
    while read < offset {
        if is_cancelled() { return Ok(None); }
        let bytes = (offset - read).min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..bytes]).await.map_err(|_| FAILED)?;
        digest.update(&buffer[..bytes]);
        read += bytes as u64;
    }
    progress("download", offset);
    let mut received = offset;
    if let Some(response) = response.as_mut() {
        let status = response.status().as_u16();
        let mut last_update = std::time::Instant::now();
        while let Some(chunk) = tokio::select! {
            biased;
            _ = wait() => {
                file.flush().await.map_err(|_| FAILED)?;
                return Ok(None);
            }
            chunk = response.chunk() => chunk.map_err(|_| DOWNLOAD_INTERRUPTED)?,
        } {
            if chunk.len() as u64 > package.bytes - received { return Err(INVALID.into()); }
            file.write_all(&chunk).await.map_err(|_| FAILED)?;
            digest.update(&chunk);
            received += chunk.len() as u64;
            if received == package.bytes || last_update.elapsed() >= std::time::Duration::from_millis(80) {
                progress("download", received);
                last_update = std::time::Instant::now();
            }
        }
        crate::log::info(&format!("emulator {id}: download HTTP {status}, offset {offset}, {} new bytes", received - offset));
    }
    file.sync_all().await.map_err(|_| FAILED)?;
    if received != package.bytes { return Err(DOWNLOAD_INTERRUPTED); }
    if !package.sha256.is_empty() && format!("{:x}", digest.finalize()) != package.sha256 {
        file.set_len(0).await.map_err(|_| FAILED)?;
        return Err(INVALID.into());
    }
    file.seek(SeekFrom::Start(0)).await.map_err(|_| FAILED)?;
    Ok(Some(file.into_std().await))
}

async fn download_resumable(id: &str, package: &DownloadSource, path: &Path, cancelled: Option<&AtomicBool>,
    progress: impl Fn(&str, u64),
) -> Result<Option<File>, String> {
    // R121, 9 Dec: buildbot.libretro.com dropped TLS handshakes for about a minute and two retries within
    // two seconds gave up; the first-run setup has no one watching, so it waits longer before failing.
    for delay_ms in [500, 1500, 4000, 10000, 20000] {
        match download(id, package, path, cancelled, &progress).await {
            Err(error) if error.is(Code::EmulatorDownloadInterrupted) => {
                crate::log::info(&format!("emulator {id}: retrying interrupted archive download"));
                let delay = tokio::time::sleep(std::time::Duration::from_millis(delay_ms));
                if let Some(flag) = cancelled {
                    tokio::select! {
                        biased;
                        _ = crate::emulation_metadata::wait_for_cancellation(flag) => return Ok(None),
                        _ = delay => {}
                    }
                } else { delay.await; }
            }
            result => return result.map_err(String::from),
        }
    }
    download(id, package, path, cancelled, progress).await.map_err(String::from)
}

struct DownloadedPackage {
    archive: File,
    archive_path: PathBuf,
    cores: Option<(File, PathBuf)>,
}

fn retroarch_cores_download(root: &Path) -> PathBuf {
    root.join(format!(".retroarch-cores-{}.download", RETROARCH_CORES.sha256))
}

async fn download_package(root: &Path, package: &Package, cancelled: Option<&AtomicBool>,
    progress: impl Fn(&str, u64),
) -> Result<Option<DownloadedPackage>, String> {
    let archive_path = root.join(format!(".{}-{}.download", package.id, package.source.key()));
    let Some(archive) = download_resumable(package.id, &package.source, &archive_path, cancelled, &progress).await? else { return Ok(None); };
    let cores = if package.id == "retroarch" {
        let path = retroarch_cores_download(root);
        let Some(file) = download_resumable("retroarch cores", &RETROARCH_CORES, &path, cancelled, |phase, received| {
            progress(phase, package.source.bytes + received);
        }).await? else { return Ok(None); };
        Some((file, path))
    } else { None };
    Ok(Some(DownloadedPackage { archive, archive_path, cores }))
}

/// Verify and retain the archives used by the portable installer. A cancelled download remains resumable.
pub(crate) async fn prepare_download(package: Package, cancelled: &AtomicBool,
    progress: impl Fn(u64, u64),
) -> Result<(), String> {
    let _installing = tokio::select! {
        biased;
        _ = crate::emulation_metadata::wait_for_cancellation(cancelled) => return Ok(()),
        guard = INSTALL.lock() => guard,
    };
    if cancelled.load(Ordering::Acquire) { return Ok(()); }
    let root = directory();
    prepare_root(&root)?;
    if root.join(package.id).exists() { return Ok(()); }
    let total = package.download_size();
    download_package(&root, &package, Some(cancelled), |_, received| progress(received, total)).await.map(drop)
}

/// An installation the user asked for. Only a second one of these is refused: a download Aster is
/// preparing on its own (after the scan, the update at startup) is waited for instead of failing at once.
static USER_INSTALL: AtomicBool = AtomicBool::new(false);
struct UserInstall;
impl Drop for UserInstall {
    fn drop(&mut self) { USER_INSTALL.store(false, Ordering::Release); }
}

pub(crate) async fn install(app: AppHandle, package: Package) -> Result<(), String> {
    if USER_INSTALL.swap(true, Ordering::AcqRel) { return Err("An emulator installation is already in progress".into()); }
    let _user = UserInstall;
    let id = package.id;
    install_reporting(package, move |phase, received, total| {
        let _ = app.emit_to("main", "aster:emulator-install-progress", serde_json::json!({
            "preset": id, "phase": phase, "received": received, "total": total
        }));
    }).await
}

/// An installation Aster starts on its own (the move from xemu to xbased): it shows in the activity
/// menu as a row of its own, like an update, instead of in a setup window.
pub(crate) async fn install_in_background(app: &AppHandle, package: Package) -> Result<(), String> {
    let id = package.id;
    let version = package.source.url.rsplit('/').nth(1).unwrap_or_default().to_owned();
    let result = install_reporting(package, |phase, received, total| {
        let phase = if phase == "extract" { "install" } else { phase };
        report_update(app, id, phase, received, total, &version, false);
    }).await;
    report_update(app, id, if result.is_ok() { "done" } else { "failed" }, 0, 0, &version, false);
    result
}

async fn install_reporting(package: Package, report: impl Fn(&str, u64, u64)) -> Result<(), String> {
    let _installing = INSTALL.lock().await;
    let root = directory();
    prepare_root(&root)?;
    recover_interrupted(&root);
    let target = root.join(package.id);
    let repair = if target.exists() {
        let missing = missing_retroarch_cores(&target, &package)?;
        if missing.is_empty() { return Ok(()); }
        Some(missing)
    } else { None };
    let install_xenia_patches = package.id == "xenia";
    let stage = Staging::create(&root).map_err(|_| FAILED)?;
    let total = if repair.is_some() { RETROARCH_CORES.bytes } else { package.download_size() };
    let progress = |phase: &str, received: u64| report(phase, received, total);
    if let Some(selected) = repair {
        let path = retroarch_cores_download(&root);
        let archive = download_resumable("retroarch cores", &RETROARCH_CORES, &path, None, &progress).await?.ok_or(FAILED)?;
        progress("extract", total);
        return tauri::async_runtime::spawn_blocking(move || {
            unpack_retroarch_cores(archive, &stage.0, &selected)?;
            add_retroarch_cores(&target, &package, &stage.0, &selected)?;
            remove_downloads(package.id, std::iter::once(path));
            crate::log::info("emulator retroarch: missing cores restored from verified archive");
            Ok(())
        }).await.map_err(|_| FAILED)?;
    }
    let DownloadedPackage { archive, archive_path, cores } = download_package(&root, &package, None, &progress).await?.ok_or(FAILED)?;
    progress("extract", total);
    tauri::async_runtime::spawn_blocking(move || {
        let (cores, extra_path) = cores.map_or((None, None), |(file, path)| (Some(file), Some(path)));
        let contents = build_contents(&stage.0, &package, archive, cores)?;
        fs::rename(&contents, &target).map_err(|_| FAILED)?;
        remove_downloads(package.id, std::iter::once(archive_path).chain(extra_path));
        crate::log::info(&format!("emulator {}: portable archive verified ({})", package.id, package.source.sha256));
        Ok::<(), Failure>(())
    }).await.map_err(|_| FAILED)??;
    if install_xenia_patches { xenia_patches::provision(&root).await; }
    Ok(())
}

/// Which package an Aster install came from: the archive's SHA-256, written inside the emulator's folder.
const PACKAGE_MARK: &str = ".aster-package";
const UPDATE_RECEIPT: &str = ".aster-update-source";
/// Every emulator Aster installs itself, in `package()`.
const PORTABLE: &[&str] = &["flycast", "xbased", "ppsspp", "xenia", "pcsx2", "rpcs3", "retroarch", "dolphin", "cemu",
    "azahar", "eden", "vita3k", "duckstation", "mednafen", "mame", "mgba", "mesen", "melonds"];
const BUSY: Failure = Failure::fixed(Code::EmulatorBusy, "The emulator is open");

fn remove_downloads(id: &str, paths: impl Iterator<Item = PathBuf>) {
    for path in paths {
        if let Err(error) = fs::remove_file(path) {
            crate::failure::warn(Code::EmulatorCleanupFailed, &format!("emulator {id}: could not remove download ({error})"));
        }
    }
}

/// The verified archives unpacked into `stage`, with the folders and settings files that keep the
/// emulator portable. Returns the folder that becomes `Emulators\<id>`.
fn build_contents(stage: &Path, package: &Package, archive: File, cores: Option<File>) -> Result<PathBuf, String> {
    let contents = stage.join("contents");
    let contents = if let Some(file) = cores {
        unpack_retroarch(archive, file, &contents, package.executable)?
    } else {
        let mame = package.id == "mame";
        let archive = if mame { mame_archive(archive, stage)? } else { archive };
        let memory_kib = (mame || package.source.url.ends_with(".7z")).then_some(match package.id {
            "rpcs3" => 224 * 1024, // 192 MiB dictionary plus decoder and BCJ2 overhead
            "vita3k" => 128 * 1024, // 96 MiB dictionary plus decoder and BCJ2 overhead
            _ => 96 * 1024,
        });
        let max_extracted = if mame { 600 * 1024 * 1024 } else { MAX_EXTRACTED };
        // Dolphin, Cemu and Azahar put everything in one folder named after the version («Cemu_2.6»).
        unpack(archive, &contents, package.executable, memory_kib, max_extracted)?
    };
    let data_directory = match package.id {
        "rpcs3" | "cemu" | "vita3k" | "melonds" => Some("portable"),
        "azahar" | "eden" => Some("user"),
        _ => None,
    };
    if let Some(directory) = data_directory {
        fs::create_dir_all(contents.join(directory)).map_err(|_| FAILED)?;
    }
    if package.id == "eden" {
        if let Err(error) = crate::emulators::emulator_language::eden(&contents.join("user")) {
            crate::failure::warn(Code::EmulatorSetupFailed, &error);
        }
        // Andrea, 11 Dec: fullscreen and the other defaults are set here, once, not at every launch.
        if let Err(error) = crate::eden_setup::defaults(&contents.join("user")) {
            crate::failure::warn(Code::EmulatorSetupFailed, &format!("Eden defaults: {error}"));
        }
    }
    let marker = match package.id {
        "pcsx2" | "mgba" => Some(("portable.ini", "")),
        // With this file beside it Mesen keeps its data here and does not open its wizard at the first start. Empty on
        // purpose: Mesen then writes its own first settings, Xbox controller included; with "{}" it would skip those.
        "mesen" => Some(("settings.json", "")),
        // Andrea, 11 Dec (E79): overscan crop and exact-framerate sync start off (RetroArch crops by default).
        // E85/E86: RetroArch's menu opens with Start + Back; Home stays Aster's (button 99 does not exist, so the
        // controller profile's Home binding no longer applies).
        "retroarch" => Some(("retroarch.cfg", "config_save_on_exit = \"true\"\nvideo_crop_overscan = \"false\"\nvrr_runloop_enable = \"false\"\n\
            input_menu_toggle_gamepad_combo = \"4\"\ninput_menu_toggle_btn = \"99\"\naudio_driver = \"xaudio\"\n")),
        "dolphin" | "duckstation" => Some(("portable.txt", "")),
        _ => None,
    };
    if let Some((name, content)) = marker {
        let mut config = OpenOptions::new().create_new(true).write(true)
            .open(contents.join(name)).map_err(|_| FAILED)?;
        config.write_all(content.as_bytes()).map_err(|_| FAILED)?;
        config.sync_all().map_err(|_| FAILED)?;
    }
    if package.id == "xbased" {
        crate::emulators::xbased_setup::initialize_portable(&contents).map_err(|_| FAILED)?;
    } else if package.id == "pcsx2" {
        crate::emulators::pcsx2_video::initialize_portable(&contents).map_err(|error| error.to_owned())?;
    } else if package.id == "duckstation" {
        crate::emulators::duckstation_video::initialize_portable(&contents).map_err(|error| error.to_owned())?;
    }
    fs::write(contents.join(PACKAGE_MARK), package.source.key()).map_err(|_| FAILED)?;
    Ok(contents)
}

/// Andrea, 11 Dec (E93): RetroArch's WASAPI driver falls back to EXCLUSIVE mode when the shared one fails
/// (HDMI at 8 channels), and then nothing else can sound: no soundbite, no Aster sounds, no music, Spotify
/// stopped. XAudio cannot take the output for itself. New installations start with it (marker above); the ones
/// Aster already installed move to it once, at startup, when RetroArch is not running. A driver chosen later
/// in Settings stays as chosen.
pub(crate) fn migrate_retroarch_audio() {
    let folder = directory().join("retroarch");
    let config = folder.join("retroarch.cfg");
    let done = folder.join(".aster-audio-xaudio");
    if done.exists() || !config.is_file() { return; }
    let running = {
        let mut processes = sysinfo::System::new();
        processes.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, sysinfo::ProcessRefreshKind::nothing());
        processes.processes().values().any(|process| process.name().eq_ignore_ascii_case("retroarch.exe"))
    };
    // RetroArch saves its settings when it quits: a change made now would be written over.
    if running { return; }
    let Ok(text) = fs::read_to_string(&config) else { return };
    let mut changed = false;
    let lines: Vec<String> = text.lines().map(|line| {
        if line.trim_start().starts_with("audio_driver") && line.contains("\"wasapi\"") {
            changed = true;
            "audio_driver = \"xaudio\"".to_owned()
        } else { line.to_owned() }
    }).collect();
    if changed {
        let mut out = lines.join("\n");
        out.push('\n');
        if fs::write(&config, out).is_err() { crate::log::warn("RetroArch audio: could not switch to XAudio"); return; }
        crate::log::info("RetroArch audio: WASAPI (which can take the output for itself) switched to XAudio");
    }
    let _ = fs::write(&done, "");
}

/// Settings files: the player's copy wins over the one a new version ships.
fn keeps_settings(path: &Path) -> bool {
    path.extension().and_then(|value| value.to_str()).is_some_and(|ext| ["ini", "cfg", "toml", "json", "xml", "yml", "yaml",
        "conf", "txt", "opt", "rmp", "aster-original", "aster-backup"].iter().any(|name| ext.eq_ignore_ascii_case(name)))
}

/// Saves, memory cards, states and console storage are the player's even when a new version
/// ships a file with the same name; the new copy never replaces them.
fn player_data(path: &Path) -> bool {
    const FOLDERS: [&str; 18] = ["memcards", "saves", "savestates", "sstates", "states", "save", "nand", "sdmc",
        "sysdata", "mlc01", "dev_hdd0", "content", "title", "card a", "bios", "nvram", "savedata", "ppsspp_state"];
    const EXTENSIONS: [&str; 16] = ["ps2", "mcd", "mcr", "srm", "sav", "state", "sstate", "p2s", "dsv", "eep", "fla", "raw", "gci", "nvm", "vmu", "qcow2"];
    path.components().any(|part| part.as_os_str().to_str().is_some_and(|name| FOLDERS.iter().any(|folder| name.eq_ignore_ascii_case(folder))))
        || path.extension().and_then(|value| value.to_str()).is_some_and(|ext| EXTENSIONS.iter().any(|name| ext.eq_ignore_ascii_case(name)))
        || path.file_name().and_then(|value| value.to_str()).is_some_and(|name| {
            let name = name.to_ascii_lowercase();
            name == "eeprom.bin" || name.ends_with(".bin") && (name.starts_with("vmu_save_") || name.contains("_vmu_save_"))
        })
}

fn program_file(path: &Path) -> bool {
    path.extension().and_then(|value| value.to_str()).is_some_and(|ext| ["exe", "dll"].iter().any(|name| ext.eq_ignore_ascii_case(name)))
}

/// Folders an emulator ships as data of its own: a new version's copy always wins there, even for
/// .txt and .ini files. xbased's patch lists and cheat files are updated with every release, and an old
/// mods/patches.txt kept over the new one would hide the new patches.
fn shipped_folders(id: &str) -> &'static [&'static str] {
    match id {
        "xbased" => &["mods", "cheats", "shaders", "fonts", "licenses"],
        _ => &[],
    }
}

fn shipped(relative: &Path, folders: &[&str]) -> bool {
    relative.components().next().and_then(|part| part.as_os_str().to_str())
        .is_some_and(|first| folders.iter().any(|folder| first.eq_ignore_ascii_case(folder)))
}

/// Keep the entire old tree recoverable until the new tree is in place.
#[cfg(test)]
fn carry_user_data(old: &Path, new: &Path, merge: bool, profile_root: &Path) -> io::Result<()> {
    carry_user_data_except(old, new, merge, profile_root, &[])
}

fn carry_user_data_except(old: &Path, new: &Path, merge: bool, profile_root: &Path, fresh_wins: &[&str]) -> io::Result<()> {
    for entry in fs::read_dir(old)? {
        let entry = entry?;
        if entry.file_name() == UPDATE_RECEIPT { continue; }
        let from = entry.path();
        let to = new.join(entry.file_name());
        let metadata = fs::symlink_metadata(&from)?;
        let existing = match fs::symlink_metadata(&to) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if linked_entry(&metadata) || existing.as_ref().is_some_and(linked_entry) {
            return Err(io::Error::other("linked emulator data"));
        }
        if metadata.is_dir() {
            if existing.as_ref().is_some_and(|entry| !entry.is_dir()) {
                return Err(io::Error::other("emulator data directory conflicts with a file"));
            }
            if existing.is_none() { fs::create_dir(&to)?; }
            carry_user_data_except(&from, &to, existing.is_some(), profile_root, fresh_wins)?;
            continue;
        }
        if !metadata.is_file() || existing.as_ref().is_some_and(|entry| !entry.is_file()) {
            return Err(io::Error::other("emulator data file conflicts with a directory"));
        }
        if existing.is_some() {
            let relative = from.strip_prefix(profile_root).map_err(|_| io::Error::other("invalid emulator data path"))?;
            if !(keeps_settings(relative) || player_data(relative) && !program_file(relative)) || entry.file_name() == PACKAGE_MARK
                || shipped(relative, fresh_wins) { continue; }
            fs::remove_file(&to)?;
        } else if merge && program_file(&from) {
            continue;
        }
        let mut output = OpenOptions::new().write(true).create_new(true).open(&to)?;
        let copied = io::copy(&mut File::open(&from)?, &mut output)?;
        if copied != metadata.len() {
            return Err(io::Error::other("emulator data changed while being copied"));
        }
        if let Ok(modified) = metadata.modified() {
            output.set_times(fs::FileTimes::new().set_modified(modified))?;
        }
        output.sync_all()?;
        fs::set_permissions(&to, metadata.permissions())?;
    }
    Ok(())
}

fn linked_entry(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 { return true; }
    }
    metadata.file_type().is_symlink()
}

/// Puts `fresh` in place of `target`, carrying the player's data over. The old version is deleted. Renaming the old folder fails while the emulator (or a game in it) runs, and then nothing changes.
fn replace_installed(root: &Path, target: &Path, fresh: &Path) -> Result<(), Failure> {
    let name = target.file_name().and_then(|name| name.to_str()).ok_or(FAILED)?;
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let backup_name = format!(".previous-intact-{name}-{nonce}");
    let previous = root.join(&backup_name);
    fs::rename(target, &previous).map_err(|_| BUSY)?;
    let result = (|| {
        carry_user_data_except(&previous, fresh, true, &previous, shipped_folders(name))?;
        let mut receipt = OpenOptions::new().write(true).create_new(true).open(fresh.join(UPDATE_RECEIPT))?;
        receipt.write_all(backup_name.as_bytes())?;
        receipt.sync_all()?;
        drop(receipt);
        fs::rename(fresh, target)
    })();
    if let Err(error) = result {
        crate::failure::warn(Code::EmulatorUpdateFailed, &format!("emulator {name}: rolling back an interrupted replacement ({error})"));
        if fs::rename(&previous, target).is_err() {
            crate::failure::warn(Code::EmulatorUpdateFailed, &format!("emulator {name}: the previous version stays in {}", previous.display()));
        }
        return Err(FAILED.into());
    }
    recycle(&previous, name);
    Ok(())
}

/// Andrea, 9 Dec: an update replaces the old version, it does not keep it («è un aggiornamento!»). What is
/// left here is the old tree after the player's data have been committed to the new version.
fn recycle(path: &Path, id: &str) {
    match fs::remove_dir_all(path) {
        Ok(()) => crate::log::info(&format!("emulator {id}: previous version deleted")),
        Err(error) => crate::failure::warn(Code::EmulatorCleanupFailed, &format!("emulator {id}: could not delete the previous version ({error})")),
    }
}

/// Restore a previous tree if the target is missing. Remove complete backups
/// from the new updater only when the replacement was installed.
fn recover_interrupted(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else { return };
    let mut backups = Vec::new();
    // What an Aster that was closed or crashed during an extraction left behind (another process id: this
    // one's installs hold INSTALL, as every caller of this function does).
    let own = format!(".incoming-{}-", std::process::id());
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".incoming-") && !name.starts_with(&own) {
            let path = entry.path();
            if path.is_dir() && plain_path(&path) { let _ = fs::remove_dir_all(&path); }
            continue;
        }
        let intact = name.starts_with(".previous-intact-");
        let prefix = if intact { ".previous-intact-" } else { ".previous-" };
        let Some((id, nonce)) = name.strip_prefix(prefix).and_then(|rest| rest.rsplit_once('-')) else { continue };
        let Ok(nonce) = nonce.parse::<u128>() else { continue };
        let previous = entry.path();
        if !PORTABLE.contains(&id) || !previous.is_dir() || !plain_path(&previous) { continue; }
        backups.push((intact, nonce, root.join(id), previous, name));
    }
    // Prefer a complete tree over a legacy tree, and the newest when several exist.
    backups.sort_unstable_by_key(|(intact, nonce, ..)| std::cmp::Reverse((*intact, *nonce)));
    for (intact, _, target, previous, name) in backups {
        let Some(id) = target.file_name().and_then(|name| name.to_str()) else { continue; };
        match fs::symlink_metadata(&target) {
            Ok(meta) if intact && meta.is_dir() && !linked_entry(&meta) => {
                let receipt = target.join(UPDATE_RECEIPT);
                if receipt.is_file() && plain_path(&receipt)
                    && fs::read_to_string(receipt).is_ok_and(|committed| committed == name)
                {
                    recycle(&previous, id);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if fs::rename(&previous, &target).is_ok() {
                    crate::log::info(&format!("emulator {id}: interrupted update undone"));
                }
            }
            // A legacy backup next to a target may hold the only copy of some data.
            _ => {}
        }
    }
}

fn installed_package(target: &Path) -> Option<String> {
    fs::read_to_string(target.join(PACKAGE_MARK)).ok().map(|value| value.trim().to_owned())
}

/// Where each emulator publishes its Windows builds on GitHub, and which release file is the portable one.
/// RetroArch, Dolphin, Eden and Mednafen publish elsewhere, and MAME's installer has no fixed layout: those
/// keep the package this Aster ships.
fn github_release(id: &str) -> Option<(&'static str, fn(&str) -> bool)> {
    Some(match id {
        "flycast" => ("flyinghead/flycast", |name| name.starts_with("flycast-win64-") && name.ends_with(".zip")),
        "xbased" => ("crazyriddler/xbased", |name| name.starts_with("xbased-") && name.ends_with("-windows-x64.zip")),
        "ppsspp" => ("hrydgard/ppsspp", |name| name.starts_with("ppsspp-v") && name.ends_with("-windows-x64.zip")),
        "xenia" => ("xenia-canary/xenia-canary", |name| name == "xenia_canary_windows.7z"),
        "pcsx2" => ("PCSX2/pcsx2", |name| name.starts_with("pcsx2-v") && name.ends_with("-windows-x64-qt.7z")),
        "rpcs3" => ("RPCS3/rpcs3-binaries-win", |name| name.starts_with("rpcs3-v") && name.ends_with("_win64_msvc.7z")),
        "cemu" => ("cemu-project/Cemu", |name| name.starts_with("cemu-") && name.ends_with("-windows-x64.zip")),
        "azahar" => ("azahar-emu/azahar", |name| name.starts_with("azahar-windows-mxe-") && name.ends_with(".zip")),
        "vita3k" => ("Vita3K/Vita3K-builds", |name| name.starts_with("vita3k-") && name.ends_with("-windows-x86_64.7z")),
        "duckstation" => ("stenzek/duckstation", |name| name == "duckstation-windows-x64-release.zip"),
        "mgba" => ("mgba-emu/mgba", |name| name.starts_with("mgba-") && name.ends_with("-win64.7z")),
        "mesen" => ("nesdev-org/MesenCE", |name| name.starts_with("mesen_") && name.ends_with("_windows.zip")),
        "melonds" => ("melonDS-emu/melonDS", |name| name.starts_with("melonds-") && name.ends_with("-windows-x86_64.zip")),
        _ => return None,
    })
}

/// The portable file of a GitHub release, from the release's JSON: its address must be that project's own
/// release download, and GitHub's SHA-256 of the file must be there, so the download can be verified.
pub(crate) fn github_asset(repo: &str, release: &serde_json::Value, matches: fn(&str) -> bool) -> Option<(String, String, u64)> {
    let prefix = format!("https://github.com/{repo}/releases/download/");
    release.get("assets")?.as_array()?.iter().find_map(|asset| {
        let name = asset.get("name")?.as_str()?.to_ascii_lowercase();
        if !matches(&name) { return None; }
        let url = asset.get("browser_download_url")?.as_str()?;
        let digest = asset.get("digest")?.as_str()?.strip_prefix("sha256:")?.to_ascii_lowercase();
        let size = asset.get("size")?.as_u64()?;
        (url.starts_with(&prefix) && !url.contains("..") && digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            && (1..=1536 * 1024 * 1024).contains(&size)).then(|| (url.to_owned(), digest, size))
    })
}

/// Andrea's choice for request 127: the newest release the emulator's authors published. `Err` when GitHub
/// cannot be asked or the release has no verifiable file: then nothing changes, rather than going back to
/// the older package this Aster ships.
async fn newest(id: &'static str) -> Result<(Package, String), String> {
    let pinned = package(id).ok_or(FAILED)?;
    if id == "eden" { return newest_eden(pinned).await; }
    let Some((repo, matches)) = github_release(id) else {
        let version = pinned.source.url.rsplit('/').next().unwrap_or_default().to_owned();
        return Ok((pinned, version));
    };
    let request = crate::art::client().get(format!("https://api.github.com/repos/{repo}/releases/latest"))
        .header("Accept", "application/vnd.github+json");
    let release = crate::art::get_json(request).await.ok_or("GitHub did not answer")?;
    let tag = release.get("tag_name").and_then(serde_json::Value::as_str).filter(|tag| tag.len() <= 80).unwrap_or_default().to_owned();
    // The newest release is the one this Aster already knows, with its own checksum: nothing to look up.
    // Older releases (Cemu's) carry no checksum on GitHub, and every check used to end as a failure.
    if !tag.is_empty() && pinned.source.url.contains(&format!("/{tag}/")) { return Ok((pinned, tag)); }
    let (url, sha256, bytes) = github_asset(repo, &release, matches).ok_or("the release has no verifiable Windows file")?;
    // A handful of short strings per start, for as long as Aster runs.
    let source = DownloadSource { url: Box::leak(url.into_boxed_str()), sha256: Box::leak(sha256.into_boxed_str()), bytes };
    Ok((Package { id, source, executable: pinned.executable }, tag))
}

/// The Windows x64 build of an Eden nightly, from the release's notes: only a link to Eden's nightly server,
/// in that release's own folder.
fn eden_windows_build(tag: &str, notes: &str) -> Option<String> {
    if tag.is_empty() || tag.len() > 80 || !tag.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.') { return None; }
    let prefix = format!("https://nightly.eden-emu.dev/{tag}/Eden-Windows-");
    notes.match_indices(&prefix).find_map(|(start, _)| {
        let link: String = notes[start..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '-' | '_')).collect();
        let file = &link[prefix.len()..];
        (file.ends_with("-amd64-msvc-standard.zip") && !link.contains("..")).then_some(link)
    })
}

/// Eden publishes its builds as nightlies on its own Forgejo (Andrea's choice for Switch).
async fn newest_eden(pinned: Package) -> Result<(Package, String), String> {
    let request = crate::art::client().get("https://git.eden-emu.dev/api/v1/repos/eden-ci/nightly/releases/latest");
    let release = crate::art::get_json(request).await.ok_or("Eden's server did not answer")?;
    let tag = release.get("tag_name").and_then(serde_json::Value::as_str).unwrap_or_default().to_owned();
    let notes = release.get("body").and_then(serde_json::Value::as_str).unwrap_or_default();
    let url = eden_windows_build(&tag, notes).ok_or("the nightly has no Windows build")?;
    let head = crate::art::client().head(&url).send().await.map_err(|_| "Eden's server did not answer")?;
    // The answer has no body: its length is in the header only.
    let bytes = head.status().is_success().then(|| head.headers().get(reqwest::header::CONTENT_LENGTH)?.to_str().ok()?.parse::<u64>().ok()).flatten()
        .filter(|size| (1..=1536 * 1024 * 1024).contains(size)).ok_or("the nightly has no size")?;
    let source = DownloadSource { url: Box::leak(url.into_boxed_str()), sha256: "", bytes };
    Ok((Package { id: "eden", source, executable: pinned.executable }, tag))
}

/// Request 127: 45 seconds after every start, each emulator Aster installed is brought to the newest version,
/// in the background and without windows. The player's data move into the new version and the old one is
/// deleted. An emulator that is open is left alone until the next start.
pub(crate) fn update_in_background(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        {
            let _installing = INSTALL.lock().await;
            xenia_patches::provision(&directory()).await;
        }
        // Let the start finish first: the library, the window and the store come before the emulators.
        tokio::time::sleep(std::time::Duration::from_secs(45)).await;
        let root = directory();
        if !root.is_dir() || !plain_path(&root) { return; }
        {
            let _installing = INSTALL.lock().await;
            recover_interrupted(&root);
        }
        for id in PORTABLE {
            let target = root.join(id);
            if !target.is_dir() || !plain_path(&target) { continue; }
            let (package, version) = match newest(id).await {
                Ok(found) => found,
                Err(error) => { crate::log::info(&format!("emulator {id}: no update check this time ({error})")); continue; }
            };
            if installed_package(&target) == Some(package.source.key()) { continue; }
            let cancel = std::sync::Arc::new(AtomicBool::new(false));
            if let Ok(mut running) = UPDATE_CANCEL.lock() { running.push((id, cancel.clone())); }
            let result = update(&app, &root, &target, package, &version, &cancel).await;
            if let Ok(mut running) = UPDATE_CANCEL.lock() { running.retain(|(running, _)| running != id); }
            let phase = match result {
                Ok(true) => { crate::log::info(&format!("emulator {id}: updated to {version}")); "done" }
                Ok(false) => {
                    crate::failure::warn(Code::EmulatorUpdateCancelled, &format!("emulator {id}: update to {version} cancelled, it is offered again at the next start"));
                    "cancelled"
                }
                Err(error) if error.is(Code::EmulatorBusy) => {
                    crate::log::info(&format!("emulator {id}: update waits for the next start, the emulator is open"));
                    "waiting"
                }
                Err(error) => {
                    crate::failure::warn(error.code.or(Code::EmulatorUpdateFailed), &format!("emulator {id}: update failed ({error})"));
                    "failed"
                }
            };
            report_update(&app, id, phase, 0, 0, &version, false);
        }
    });
}

/// The updates running now, each with the switch that stops it. One runs at a time, but the list keeps
/// the cancel tied to the emulator the player picked in the activity menu.
static UPDATE_CANCEL: std::sync::Mutex<Vec<(&'static str, std::sync::Arc<AtomicBool>)>> = std::sync::Mutex::new(Vec::new());

/// One emulator's update or background install, as a row of the activity menu (src/emulatorUpdates.ts).
/// `phase` is download, install, done, cancelled, waiting (the emulator is open) or failed.
fn report_update(app: &AppHandle, id: &str, phase: &str, received: u64, total: u64, version: &str, cancellable: bool) {
    let _ = app.emit_to("main", "aster:emulator-update", serde_json::json!({
        "preset": id, "phase": phase, "received": received, "total": total, "version": version, "cancellable": cancellable,
    }));
}

/// The player stopped an emulator update from the activity menu. What was downloaded stays, so the next
/// start goes on from there.
#[tauri::command]
pub fn emulator_update_cancel(preset: String) {
    if let Ok(running) = UPDATE_CANCEL.lock() {
        for (id, flag) in running.iter() {
            if *id == preset { flag.store(true, Ordering::Release); }
        }
    }
}

/// Half-downloaded archives of versions that are no longer the newest.
fn remove_stale_downloads(root: &Path, id: &str, current: &str) {
    let Ok(entries) = fs::read_dir(root) else { return };
    let prefix = format!(".{id}-");
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(&prefix) && name.ends_with(".download") && name != current {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// `Ok(false)` when the player cancelled it.
async fn update(app: &AppHandle, root: &Path, target: &Path, package: Package, version: &str, cancel: &AtomicBool) -> Result<bool, Failure> {
    let _installing = INSTALL.lock().await;
    if package.id != "retroarch" {
        remove_stale_downloads(root, package.id, &format!(".{}-{}.download", package.id, package.source.key()));
    }
    let id = package.id;
    let total = package.download_size();
    report_update(app, id, "download", 0, total, version, true);
    let downloaded = download_package(root, &package, Some(cancel), |_, received| {
        report_update(app, id, "download", received, total, version, true);
    }).await?;
    let Some(DownloadedPackage { archive, archive_path, cores }) = downloaded else { return Ok(false) };
    if cancel.load(Ordering::Acquire) { return Ok(false); }
    report_update(app, id, "install", total, total, version, false);
    let (root, target) = (root.to_owned(), target.to_owned());
    tauri::async_runtime::spawn_blocking(move || {
        let stage = Staging::create(&root).map_err(|_| FAILED)?;
        let (cores, extra_path) = cores.map_or((None, None), |(file, path)| (Some(file), Some(path)));
        let fresh = build_contents(&stage.0, &package, archive, cores)?;
        #[cfg(windows)]
        let _cemu_launch = (id == "cemu").then(crate::emulators::cemu_ready::lock_for_update).transpose().map_err(|_| BUSY)?;
        if crate::emulators::managed_binary_running(&target.join(package.executable)).unwrap_or(true) {
            return Err(BUSY);
        }
        replace_installed(&root, &target, &fresh)?;
        // The archive stays while the emulator is open, so the next start does not download it again.
        remove_downloads(package.id, std::iter::once(archive_path).chain(extra_path));
        Ok::<(), Failure>(())
    }).await.map_err(|_| FAILED)??;
    let _ = app.emit_to("main", "aster:emulator-updated", serde_json::json!({ "preset": id }));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn retroarch_fixture(root: &Path) -> (PathBuf, Package) {
        let package = Package {
            id: "retroarch",
            executable: "retroarch.exe",
            source: DownloadSource { url: "", sha256: "fixture", bytes: 1 },
        };
        let target = root.join(package.id);
        fs::create_dir_all(target.join("cores")).unwrap();
        fs::write(target.join(package.executable), "old binary").unwrap();
        fs::write(target.join(PACKAGE_MARK), package.source.sha256).unwrap();
        (target, package)
    }

    #[test]
    fn retroarch_adds_only_missing_cores_and_preserves_concurrent_changes() {
        let root = Staging::create(&std::env::temp_dir()).unwrap();
        let (target, package) = retroarch_fixture(&root.0);
        let cores = target.join("cores");
        let extra = ["fbneo_libretro.dll", "dosbox_pure_libretro.dll", "scummvm_libretro.dll"];
        for &(_, file, _) in RETROARCH_PLATFORMS {
            if !extra.contains(&file) { fs::write(cores.join(file), "original").unwrap(); }
        }
        fs::write(target.join("retroarch.cfg"), "settings").unwrap();
        fs::write(cores.join("custom.dll"), "mine").unwrap();
        let selected = missing_retroarch_cores(&target, &package).unwrap();
        assert_eq!(selected.len(), extra.len());
        {
            let stage = Staging::create(&root.0).unwrap();
            let extracted = stage.0.join(RETROARCH_ROOT).join("cores");
            fs::create_dir_all(&extracted).unwrap();
            fs::write(extracted.join(extra[0]), "new").unwrap();
            assert!(add_retroarch_cores(&target, &package, &stage.0, &selected).is_err());
            assert!(!cores.join(extra[0]).exists());
            for name in extra { fs::write(extracted.join(name), "new").unwrap(); }
            fs::write(cores.join(extra[2]), "manual").unwrap();
            add_retroarch_cores(&target, &package, &stage.0, &selected).unwrap();
        }
        assert!(missing_retroarch_cores(&target, &package).unwrap().is_empty());
        for (file, expected) in [(extra[0], "new"), (extra[1], "new"), (extra[2], "manual"),
            ("genesis_plus_gx_libretro.dll", "original"), ("custom.dll", "mine")] {
            assert_eq!(fs::read_to_string(cores.join(file)).unwrap(), expected);
        }
        assert_eq!(fs::read_to_string(target.join(package.executable)).unwrap(), "old binary");
        assert_eq!(fs::read_to_string(target.join("retroarch.cfg")).unwrap(), "settings");
    }

    #[test]
    fn retroarch_refuses_foreign_packages_and_obstructed_cores() {
        let root = Staging::create(&std::env::temp_dir()).unwrap();
        let (target, mut package) = retroarch_fixture(&root.0);
        let marker = target.join(PACKAGE_MARK);
        fs::remove_file(&marker).unwrap();
        assert!(missing_retroarch_cores(&target, &package).is_err());
        fs::write(&marker, "other version").unwrap();
        assert!(missing_retroarch_cores(&target, &package).is_err());
        fs::write(&marker, package.source.sha256).unwrap();
        fs::create_dir(target.join("cores/fbneo_libretro.dll")).unwrap();
        assert!(missing_retroarch_cores(&target, &package).is_err());
        fs::remove_dir(target.join("cores/fbneo_libretro.dll")).unwrap();
        package.id = "dolphin";
        assert!(missing_retroarch_cores(&target, &package).is_err());
    }

    #[test]
    fn saves_and_memory_cards_are_the_players_even_when_the_new_version_ships_one() {
        for path in ["memcards/Mcd001.ps2", "User/GC/EUR/Card A/x.gci", "saves/a.srm", "user/sdmc/file.bin", "content/save.dat",
            "bios/xbox_hdd.qcow2", "nvram/gridlee/nvram", "data/vmu_save_A2.bin", "data/MK-51035_vmu_save_A1.bin", "memstick/PSP/SAVEDATA/game/file.bin"] {
            assert!(player_data(Path::new(path)), "{path}");
        }
        for path in ["resources/GameIndex.bin", "Sys/GC/font_western.bin", "duckstation.exe"] {
            assert!(!player_data(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn an_update_keeps_core_preferences_remaps_and_the_original_config() {
        let stage = Staging::create(&std::env::temp_dir()).unwrap();
        let target = stage.0.join("retroarch");
        let fresh = stage.0.join("fresh");
        let settings = [
            "retroarch.cfg",
            "retroarch.cfg.aster-original",
            "retroarch.cfg.aster-backup",
            "retroarch.cfg.aster-defaults.json",
            "config/Genesis Plus GX/Genesis Plus GX.opt",
            "config/Genesis Plus GX/Genesis Plus GX.opt.aster-preferences.json",
            "config/remaps/Genesis Plus GX/Genesis Plus GX.rmp",
        ];
        for path in settings {
            for (folder, contents) in [(&target, "player"), (&fresh, "default")] {
                let file = folder.join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, contents).unwrap();
            }
        }
        replace_installed(&stage.0, &target, &fresh).unwrap();
        for path in settings {
            assert_eq!(fs::read_to_string(target.join(path)).unwrap(), "player", "{path}");
        }
    }

    #[test]
    fn an_update_keeps_the_players_data_and_settings_and_takes_the_new_programs() {
        let stage = Staging::create(&std::env::temp_dir()).unwrap();
        let root = stage.0.clone();
        let target = root.join("saves").join("duckstation");
        let fresh = root.join("fresh");
        for (folder, files) in [(&target, &[("duckstation.exe", "old program"), ("old-plugin.dll", "old"), ("settings.ini", "mine"),
            ("memcards/shared_card_1.mcd", "save"), ("bios/scph1001.bin", "bios"), ("translations/it.qm", "old")][..]),
            (&fresh, &[("duckstation.exe", "new program"), ("settings.ini", "default"), ("translations/it.qm", "new"),
            ("memcards/shared_card_1.mcd", "shipped save"), ("bios/scph1001.bin", "shipped bios"),
            ("resources/font.ttf", "font"), ("portable.txt", ""), (PACKAGE_MARK, "new-sha")][..])] {
            for (path, data) in files {
                let path = folder.join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, *data).unwrap();
            }
        }
        replace_installed(&root, &target, &fresh).unwrap();
        let read = |path: &str| fs::read_to_string(target.join(path)).ok();
        assert_eq!(read("duckstation.exe").as_deref(), Some("new program"));
        assert_eq!(read("translations/it.qm").as_deref(), Some("new"));
        assert_eq!(read("settings.ini").as_deref(), Some("mine"));
        assert_eq!(read("memcards/shared_card_1.mcd").as_deref(), Some("save"));
        assert_eq!(read("bios/scph1001.bin").as_deref(), Some("bios"));
        assert_eq!(read("old-plugin.dll"), None);
        assert_eq!(installed_package(&target).as_deref(), Some("new-sha"));
        assert!(!fresh.exists());
    }

    #[test]
    fn the_newest_github_build_is_taken_only_with_the_projects_address_and_githubs_hash() {
        let (repo, matches) = github_release("pcsx2").unwrap();
        let digest = "ab".repeat(32);
        let asset = |name: &str, url: &str, digest: Option<&str>| serde_json::json!({
            "name": name, "browser_download_url": url, "size": 60_000_000, "digest": digest.map(|value| format!("sha256:{value}")) });
        let good = "https://github.com/PCSX2/pcsx2/releases/download/v2.9.0/pcsx2-v2.9.0-windows-x64-Qt.7z";
        let release = serde_json::json!({ "assets": [asset("pcsx2-v2.9.0-linux-appimage-x64-Qt.AppImage", good, Some(&digest)),
            asset("pcsx2-v2.9.0-windows-x64-Qt.7z", good, Some(&digest))] });
        assert_eq!(github_asset(repo, &release, matches), Some((good.to_owned(), digest.clone(), 60_000_000)));
        let elsewhere = serde_json::json!({ "assets": [asset("pcsx2-v2.9.0-windows-x64-Qt.7z", "https://example.com/pcsx2.7z", Some(&digest))] });
        assert_eq!(github_asset(repo, &elsewhere, matches), None);
        let unverified = serde_json::json!({ "assets": [asset("pcsx2-v2.9.0-windows-x64-Qt.7z", good, None)] });
        assert_eq!(github_asset(repo, &unverified, matches), None);
        assert!(github_release("eden").is_none() && github_release("mame").is_none());
    }

    #[test]
    fn edens_nightly_is_the_windows_x64_build_on_its_own_server() {
        let tag = "v1796709313.34de325f73";
        let notes = "| [PGO zip](https://nightly.eden-emu.dev/v1796709313.34de325f73/Eden-Windows-34de325f73-amd64-clang-pgo.zip) |\n\
            | [zip](https://nightly.eden-emu.dev/v1796709313.34de325f73/Eden-Windows-34de325f73-amd64-msvc-standard.zip) |\n\
            [elsewhere](https://example.com/v1796709313.34de325f73/Eden-Windows-x-amd64-msvc-standard.zip)";
        assert_eq!(eden_windows_build(tag, notes).as_deref(),
            Some("https://nightly.eden-emu.dev/v1796709313.34de325f73/Eden-Windows-34de325f73-amd64-msvc-standard.zip"));
        assert_eq!(eden_windows_build("../x", notes), None);
        assert_eq!(eden_windows_build("v2.other", notes), None);
        let nightly = DownloadSource { url: "https://nightly.eden-emu.dev/a/Eden.zip", sha256: "", bytes: 1 };
        let next = DownloadSource { url: "https://nightly.eden-emu.dev/b/Eden.zip", sha256: "", bytes: 1 };
        assert_eq!(nightly.key().len(), 64);
        assert_ne!(nightly.key(), next.key());
    }

    #[test]
    fn a_versioned_wrapper_folder_is_found() {
        let stage = Staging::create(&std::env::temp_dir()).unwrap();
        fs::create_dir_all(stage.0.join("Cemu_2.7")).unwrap();
        fs::write(stage.0.join("Cemu_2.7/Cemu.exe"), "MZ").unwrap();
        assert_eq!(executable_folder(&stage.0, "Cemu.exe"), Some(stage.0.join("Cemu_2.7")));
        fs::write(stage.0.join("readme.txt"), "x").unwrap();
        assert_eq!(executable_folder(&stage.0, "Cemu.exe"), None);
    }

    #[test]
    fn an_interrupted_update_puts_the_old_version_back() {
        let stage = Staging::create(&std::env::temp_dir()).unwrap();
        let previous = stage.0.join(".previous-intact-pcsx2-123");
        let legacy = stage.0.join(".previous-pcsx2-124");
        let fresh = stage.0.join("fresh");
        fs::create_dir_all(previous.join("memcards")).unwrap();
        fs::write(previous.join("memcards/Mcd001.ps2"), "save").unwrap();
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join(PACKAGE_MARK), "partial").unwrap();
        fs::create_dir(&fresh).unwrap();
        carry_user_data(&previous, &fresh, true, &previous).unwrap();
        fs::remove_dir_all(&fresh).unwrap();
        recover_interrupted(&stage.0);
        assert_eq!(fs::read_to_string(stage.0.join("pcsx2/memcards/Mcd001.ps2")).unwrap(), "save");
        assert!(!previous.exists());
        assert!(legacy.exists());
    }

    #[test]
    fn a_failed_merge_keeps_the_complete_emulator_and_legacy_backups() {
        let stage = Staging::create(&std::env::temp_dir()).unwrap();
        let target = stage.0.join("pcsx2");
        let fresh = stage.0.join("fresh");
        let legacy = stage.0.join(".previous-pcsx2-123");
        fs::create_dir_all(target.join("memcards")).unwrap();
        fs::write(target.join("memcards/Mcd001.ps2"), "save").unwrap();
        fs::write(target.join(PACKAGE_MARK), "old").unwrap();
        fs::create_dir(&fresh).unwrap();
        fs::write(fresh.join("memcards"), "conflicting file").unwrap();
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join("old-save"), "legacy").unwrap();

        assert!(replace_installed(&stage.0, &target, &fresh).is_err());
        recover_interrupted(&stage.0);
        assert_eq!(fs::read_to_string(target.join("memcards/Mcd001.ps2")).unwrap(), "save");
        assert_eq!(installed_package(&target).as_deref(), Some("old"));
        assert_eq!(fs::read_to_string(legacy.join("old-save")).unwrap(), "legacy");
    }

    #[test]
    fn recovery_deletes_only_the_backup_named_in_the_update_receipt() {
        let stage = Staging::create(&std::env::temp_dir()).unwrap();
        let target = stage.0.join("pcsx2");
        let committed = stage.0.join(".previous-intact-pcsx2-123");
        let unrelated = stage.0.join(".previous-intact-pcsx2-124");
        for folder in [&target, &committed, &unrelated] { fs::create_dir(folder).unwrap(); }
        fs::write(target.join(UPDATE_RECEIPT), ".previous-intact-pcsx2-123").unwrap();
        recover_interrupted(&stage.0);
        assert!(!committed.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn limits_extraction_members_to_normal_relative_paths() {
        assert!(safe_member(Path::new("portable/emulator.exe")));
        for invalid in ["../outside", "file.exe:stream", "release/NUL.txt", "release/file.", "./file"] {
            assert!(!safe_member(Path::new(invalid)), "{invalid}");
        }
    }

    #[test]
    fn extracts_the_complete_package_with_its_companions() {
        let stage = Staging::create(&std::env::temp_dir()).unwrap();
        let zip_path = stage.0.join("fixture.zip");
        let mut zip = zip::ZipWriter::new(File::create(&zip_path).unwrap());
        for (path, data) in [("test.exe", b"MZfixture".as_slice()), ("bin/notice.txt", b"portable notice".as_slice())] {
            zip.start_file(path, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        let target = stage.0.join("contents");
        unpack(File::open(&zip_path).unwrap(), &target, "test.exe", None, MAX_EXTRACTED).unwrap();
        assert_eq!(fs::read(target.join("test.exe")).unwrap(), b"MZfixture");
        assert_eq!(fs::read(target.join("bin/notice.txt")).unwrap(), b"portable notice");
        #[cfg(windows)]
        assert!(fs::read_to_string(target.join("test.exe:Zone.Identifier")).unwrap().contains("ZoneId=3"));
        assert!(unpack(File::open(zip_path).unwrap(), &stage.0.join("missing"), "not-in-archive.exe", None, MAX_EXTRACTED).is_err());
    }
}
