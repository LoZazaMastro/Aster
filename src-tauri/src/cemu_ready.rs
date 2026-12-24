use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, MoveFileW, BY_HANDLE_FILE_INFORMATION,
};

const SIDECAR: &str = "Cemu-Aster-FrameReady-2.6.exe";
const STOCK_MAX_BYTES: u64 = 128 * 1024 * 1024;
static PIN: OnceLock<Option<Pin>> = OnceLock::new();
static VERIFIED_STOCK: Mutex<Option<FileStamp>> = Mutex::new(None);
static VERIFIED_SIDECAR: Mutex<Option<FileStamp>> = Mutex::new(None);

#[derive(Deserialize)]
struct BinaryPin {
    filename: String,
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Pin {
    official_archive_sha256: String,
    official_exe_sha256: String,
    candidate: BinaryPin,
}

fn pin() -> Option<&'static Pin> {
    PIN.get_or_init(|| {
        serde_json::from_str::<Pin>(include_str!("../cemu-ready-resource.json"))
            .ok()
            .filter(|pin| {
                pin.candidate.filename == SIDECAR && pin.candidate.size <= STOCK_MAX_BYTES
            })
    })
    .as_ref()
}

pub(crate) fn matches_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(SIDECAR)
}

pub(super) fn managed_sidecar(stock: &Path) -> io::Result<Option<PathBuf>> {
    let Some(root) = super::managed_emulator_root(stock, "cemu", "Cemu.exe") else {
        return Ok(None);
    };
    let path = root.join(SIDECAR);
    if path.try_exists()? {
        return path.canonicalize().map(Some);
    }
    Ok(None)
}

pub(crate) fn lock_for_update() -> Result<std::sync::MutexGuard<'static, ()>, &'static str> {
    super::native_settings::lock_launch()
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    volume: u32,
    index: [u32; 2],
    size: u64,
    created: [u32; 2],
    written: [u32; 2],
}

fn file_stamp(file: &File) -> Option<FileStamp> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return None;
    }
    // Filesystems that cannot identify a file can still use the streaming verification.
    if info.nFileIndexLow == 0 && info.nFileIndexHigh == 0 {
        return None;
    }
    Some(FileStamp {
        volume: info.dwVolumeSerialNumber,
        index: [info.nFileIndexHigh, info.nFileIndexLow],
        size: (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow),
        created: [
            info.ftCreationTime.dwHighDateTime,
            info.ftCreationTime.dwLowDateTime,
        ],
        written: [
            info.ftLastWriteTime.dwHighDateTime,
            info.ftLastWriteTime.dwLowDateTime,
        ],
    })
}

fn stream_verified(
    file: &mut File,
    maximum: u64,
    expected_size: Option<u64>,
    expected_hash: &str,
    mut destination: impl Write,
) -> io::Result<bool> {
    let mut digest = Sha256::new();
    let mut done = 0u64;
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut chunk)?;
        if count == 0 {
            break;
        }
        done += count as u64;
        if done > maximum {
            return Ok(false);
        }
        digest.update(&chunk[..count]);
        destination.write_all(&chunk[..count])?;
    }
    Ok(expected_size.is_none_or(|size| size == done)
        && format!("{:x}", digest.finalize()).eq_ignore_ascii_case(expected_hash))
}

fn open_program(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    if !super::rom_discovery::plain_path(path) {
        return Err(io::Error::other("linked Cemu executable"));
    }
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
}

fn verified(
    path: &Path,
    expected_size: Option<u64>,
    expected_hash: &str,
    cache: &Mutex<Option<FileStamp>>,
) -> bool {
    (|| -> io::Result<bool> {
        let mut file = open_program(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.len() > STOCK_MAX_BYTES
            || expected_size.is_some_and(|size| size != metadata.len())
        {
            return Ok(false);
        }
        let stamp = file_stamp(&file);
        let mut last = cache.lock().ok();
        if stamp.is_some() && last.as_ref().is_some_and(|last| **last == stamp) {
            return Ok(true);
        }
        if !stream_verified(
            &mut file,
            STOCK_MAX_BYTES,
            expected_size,
            expected_hash,
            io::sink(),
        )? {
            return Ok(false);
        }
        if let Some(last) = last.as_mut() {
            **last = stamp;
        }
        Ok(true)
    })()
    .unwrap_or(false)
}

fn install_sidecar(resource: &Path, sidecar: &Path, pin: &BinaryPin) -> io::Result<()> {
    let mut input = open_program(resource)?;
    if input.metadata()?.len() != pin.size {
        return Err(io::Error::other("incorrect Cemu resource size"));
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = sidecar.with_file_name(format!(".aster-cemu-{}-{nonce}.exe", std::process::id()));
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    let copied = stream_verified(
        &mut input,
        pin.size,
        Some(pin.size),
        &pin.sha256,
        &mut output,
    )
    .and_then(|verified| {
        if !verified {
            return Err(io::Error::other("incorrect Cemu resource hash"));
        }
        output.sync_all()
    });
    drop(output);
    let result = copied.and_then(|_| {
        let copied_stamp = open_program(&temp).ok().and_then(|file| file_stamp(&file));
        let source: Vec<u16> = temp.as_os_str().encode_wide().chain([0]).collect();
        let target: Vec<u16> = sidecar.as_os_str().encode_wide().chain([0]).collect();
        // MoveFileW publishes to the same directory without replacing a file that arrived concurrently.
        if unsafe { MoveFileW(source.as_ptr(), target.as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if copied_stamp.is_some()
            && open_program(sidecar)
                .ok()
                .and_then(|file| file_stamp(&file))
                == copied_stamp
        {
            if let Ok(mut last) = VERIFIED_SIDECAR.lock() {
                *last = copied_stamp;
            }
        }
        Ok(())
    });
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn cemu_updates_off(root: &Path) -> bool {
    let settings = root.join("portable/settings.xml");
    if !settings.ancestors().all(super::rom_discovery::plain_path) {
        return false;
    }
    let Ok(Some(raw)) =
        crate::emulator_bios::read_firmware_config(&settings, "Cannot read Cemu settings")
    else {
        return false;
    };
    let Ok(xml) = roxmltree::Document::parse(raw.trim_start_matches('\u{feff}')) else {
        return false;
    };
    let mut updates = xml
        .root_element()
        .children()
        .filter(|node| node.has_tag_name("check_update"));
    let disabled = updates
        .next()
        .and_then(|node| node.text())
        .is_some_and(|value| matches!(value.trim(), "false" | "0"));
    disabled && updates.next().is_none()
}

fn scoped_rom(path: &Path, args: &[String]) -> bool {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rpx"))
    {
        return false;
    }
    let [options @ .., launch_option, game] = args else {
        return false;
    };
    if !matches!(launch_option.as_str(), "-g" | "--game")
        || !Path::new(game)
            .canonicalize()
            .is_ok_and(|arg| arg.as_path() == path)
    {
        return false;
    }
    !options.iter().any(|arg| {
        matches!(
            arg.split('=')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "--" | "-g"
                | "--game"
                | "-game"
                | "-t"
                | "--title-id"
                | "-title-id"
                | "-e"
                | "--extract"
                | "-extract"
        )
    })
}

pub(crate) fn select(
    app: &AppHandle,
    stock: &Path,
    rom: &Path,
    args: &[String],
) -> Result<Option<PathBuf>, &'static str> {
    let Some(pin) = pin() else {
        return Ok(None);
    };
    if !scoped_rom(rom, args)
        || !stock
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(OsStr::new("Cemu.exe")))
    {
        return Ok(None);
    }
    let Some(root) = super::managed_emulator_root(stock, "cemu", "Cemu.exe") else {
        return Ok(None);
    };
    let marker = root.join(".aster-package");
    if !root.ancestors().all(super::rom_discovery::plain_path)
        || !super::rom_discovery::plain_path(&marker)
        || !cemu_updates_off(&root)
    {
        return Ok(None);
    }
    let official = crate::emulator_bios::read_firmware_config(&marker, "Cannot read Cemu package");
    if !matches!(official, Ok(Some(marker)) if marker.trim() == pin.official_archive_sha256)
        || !verified(stock, None, &pin.official_exe_sha256, &VERIFIED_STOCK)
    {
        crate::log::info("Cemu: installed version differs from the one the TV-frame runtime was made for, starting Cemu itself");
        return Ok(None);
    }
    let sidecar = root.join(SIDECAR);
    if matches!(sidecar.try_exists(), Ok(false)) {
        let Ok(resources) = app.path().resource_dir() else {
            return Ok(None);
        };
        let source = resources.join("CemuReady").join(SIDECAR);
        let _ = install_sidecar(&source, &sidecar, &pin.candidate);
    }
    if !verified(
        &sidecar,
        Some(pin.candidate.size),
        &pin.candidate.sha256,
        &VERIFIED_SIDECAR,
    ) {
        crate::log::warn("Cemu: the TV-frame runtime is missing or changed, starting Cemu itself");
        return Ok(None);
    }
    if super::managed_binary_running(stock).unwrap_or(true) {
        return Err("Close the emulator before starting another game");
    }
    Ok(Some(sidecar))
}
