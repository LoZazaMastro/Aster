//! Windows bsdtar can skip a RAR5 member whose name is outside the current code page.
//! Read the same system library's wide names. Only Rust creates files, never archive links.
use super::{free_space, plain_path, CANCELLED, UNREADABLE};
use std::{
    ffi::{c_void, OsString},
    fs,
    io::{Read, Write},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::{LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
        SystemInformation::GetSystemDirectoryW},
};

pub(super) fn system_file(name: &str) -> Option<PathBuf> {
    let mut dir = vec![0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
    if len == 0 || len >= dir.len() { return None; }
    Some(PathBuf::from(OsString::from_wide(&dir[..len])).join(name))
}

type Handle = *mut c_void;
type Status = unsafe extern "C" fn(Handle) -> i32;
type Wide = unsafe extern "C" fn(Handle) -> *const u16;

struct Library(HMODULE);
impl Drop for Library {
    fn drop(&mut self) { unsafe { FreeLibrary(self.0); } }
}
struct Reader(Handle, Status);
impl Drop for Reader {
    fn drop(&mut self) { unsafe { (self.1)(self.0); } }
}

pub(super) fn inside(name: &str) -> Option<PathBuf> {
    let mut result = PathBuf::new();
    for part in name.trim_end_matches(['/', '\\']).split(['/', '\\']) {
        if part.is_empty() || part.ends_with(['.', ' ']) || part.encode_utf16().count() > 255
            || part.chars().any(|c| c.is_control() || r#":<>"|?*"#.contains(c)) { return None; }
        let stem = part.split('.').next()?.trim_end().to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$")
            || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n)) { return None; }
        result.push(part);
    }
    (!result.as_os_str().is_empty()).then_some(result)
}

// Walk from the fresh staging directory. Never create through a junction or open an
// existing file, even if a member is repeated under a differently cased name.
pub(super) fn create_dirs(root: &Path, relative: &Path) -> Result<(), &'static str> {
    let mut next = root.to_path_buf();
    for part in relative.iter() {
        next.push(part);
        if let Err(e) = fs::create_dir(&next) {
            if e.kind() != std::io::ErrorKind::AlreadyExists || !plain_path(&next) || !next.is_dir() {
                return Err(UNREADABLE);
            }
        }
    }
    Ok(())
}

/// Why the RAR5 reader stopped. Only `Decoder` may be retried with another extractor: Windows' libarchive
/// 3.8.9 rejects blocks that 7-Zip and RAR read correctly (16 Dec: «Block checksum error» in the verified
/// Tony Hawk's Underground pack, «Unsupported block header size» in Tekken Tag Tournament's).
pub(super) enum Failure { Decoder, Refused(&'static str) }

impl From<&'static str> for Failure {
    fn from(reason: &'static str) -> Self { Failure::Refused(reason) }
}

/// None means no RAR5 support. A security or I/O error must never retry through a
/// different extractor with looser checks.
pub(super) fn extract(archive: &Path, staging: &Path, stop: &AtomicBool) -> Option<Result<(), Failure>> {
    let mut magic = [0; 8];
    fs::File::open(archive).and_then(|mut file| file.read_exact(&mut magic)).ok()?;
    if &magic != b"Rar!\x1a\x07\x01\x00" { return None; }
    let file: Vec<_> = system_file("archiveint.dll")?.as_os_str().encode_wide().chain([0]).collect();
    let handle = unsafe { LoadLibraryExW(file.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if handle.is_null() { return None; }
    let lib = Library(handle);
    // libarchive 3 on Windows has a 16-bit mode_t. Do not assume a future DLL's ABI.
    // The DLL outlives the reader and every exported function pointer below.
    unsafe {
        macro_rules! api {
            ($name:ident, $ty:ty) => {{
                let p = GetProcAddress(lib.0, concat!(stringify!($name), "\0").as_ptr())?;
                std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(p)
            }};
        }
        let version = api!(archive_version_number, unsafe extern "C" fn() -> i32);
        if !(3_004_000..3_999_000).contains(&version()) { return None; }
        let new = api!(archive_read_new, unsafe extern "C" fn() -> Handle);
        let free = api!(archive_read_free, Status);
        let rar = api!(archive_read_support_format_rar5, Status);
        let open = api!(archive_read_open_filename_w, unsafe extern "C" fn(Handle, *const u16, usize) -> i32);
        let next = api!(archive_read_next_header, unsafe extern "C" fn(Handle, *mut Handle) -> i32);
        let path = api!(archive_entry_pathname_w, Wide);
        let symlink = api!(archive_entry_symlink_w, Wide);
        let hardlink = api!(archive_entry_hardlink_w, Wide);
        let kind = api!(archive_entry_filetype, unsafe extern "C" fn(Handle) -> u16);
        let size = api!(archive_entry_size, unsafe extern "C" fn(Handle) -> i64);
        let data = api!(archive_read_data, unsafe extern "C" fn(Handle, *mut u8, usize) -> isize);
        let error = api!(archive_error_string, unsafe extern "C" fn(Handle) -> *const std::ffi::c_char);
        let raw = new();
        if raw.is_null() { return Some(Err(UNREADABLE.into())); }
        let reader = Reader(raw, free);
        if rar(reader.0) != 0 { return None; }
        let src: Vec<_> = archive.as_os_str().encode_wide().chain([0]).collect();
        if !plain_path(staging) || open(reader.0, src.as_ptr(), 256 * 1024) != 0 { return Some(Err(UNREADABLE.into())); }
        let mut budget = free_space(staging).unwrap_or(u64::MAX);
        let mut buf = vec![0u8; 256 * 1024];
        let mut wrote_file = false;
        let decoder = |member: &str| {
            let text = error(reader.0);
            let text = if text.is_null() { String::new() } else { std::ffi::CStr::from_ptr(text).to_string_lossy().into_owned() };
            crate::log::warn(&format!("textures: Windows' RAR reader stopped at {member}: {text}"));
            Failure::Decoder
        };
        Some((|| {
            loop {
                if stop.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
                let mut entry = null_mut();
                match next(reader.0, &mut entry) {
                    1 if wrote_file => return Ok(()), // ARCHIVE_EOF
                    0 if !entry.is_null() => {}
                    _ => return Err(decoder("a header")),
                }
                if !symlink(entry).is_null() || !hardlink(entry).is_null() { return Err(UNREADABLE.into()); }
                let ptr = path(entry);
                if ptr.is_null() { return Err(UNREADABLE.into()); }
                let len = (0..32768).find(|&n| *ptr.add(n) == 0).ok_or(UNREADABLE)?;
                let name = String::from_utf16(std::slice::from_raw_parts(ptr, len)).map_err(|_| UNREADABLE)?;
                let relative = inside(&name).ok_or(UNREADABLE)?;
                let expected = u64::try_from(size(entry)).map_err(|_| UNREADABLE)?;
                match kind(entry) {
                    0o040000 if expected == 0 => { create_dirs(staging, &relative)?; continue; }
                    0o100000 => {}
                    _ => return Err(UNREADABLE.into()),
                }
                budget = budget.checked_sub(expected).ok_or("Not enough free space for this Texture Pack")?;
                create_dirs(staging, relative.parent().ok_or(UNREADABLE)?)?;
                let mut out = fs::File::create_new(staging.join(relative)).map_err(|_| UNREADABLE)?;
                let mut remaining = expected;
                loop {
                    if stop.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
                    let n = usize::try_from(data(reader.0, buf.as_mut_ptr(), buf.len())).map_err(|_| decoder(&name))?;
                    if n == 0 { break; }
                    remaining = remaining.checked_sub(n as u64).ok_or(UNREADABLE)?;
                    out.write_all(buf.get(..n).ok_or(UNREADABLE)?).map_err(|_| UNREADABLE)?;
                }
                if remaining != 0 { return Err(decoder(&name)); }
                wrote_file = true;
            }
        })())
    }
}

/// 7-Zip 26.06 as shipped with Aster (resources/7-Zip, unmodified). Each file must match before it runs.
const BUNDLED: [(&str, &str); 2] = [
    ("7z.exe", "dc0493429fe28136fcb177a0e77c9875cbb3b0bff5f2f8eeba4df302e98cef76"),
    ("7z.dll", "500db9eb17f3c21b729ba41dd02ecfe1823da05028c7e4ba129084cc74cc364e"),
];

fn sha256(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut file = fs::File::open(path).ok()?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).ok()?;
    Some(format!("{:x}", hash.finalize()))
}

/// Aster's own 7-Zip, beside aster.exe; a 7-Zip the person installed only when that copy is missing or altered.
fn seven_zip() -> Option<PathBuf> {
    let bundled = std::env::current_exe().ok()?.parent()?.join("7-Zip");
    if BUNDLED.iter().all(|(name, hash)| sha256(&bundled.join(name)).as_deref() == Some(*hash)) {
        return Some(bundled.join("7z.exe"));
    }
    crate::log::warn("textures: Aster's own 7-Zip is missing or does not match; looking for an installed one");
    use winreg::{enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE}, RegKey};
    [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER].into_iter().find_map(|hive| {
        let key = RegKey::predef(hive).open_subkey("SOFTWARE\\7-Zip").ok()?;
        ["Path64", "Path"].into_iter().find_map(|name| key.get_value::<String, _>(name).ok())
            .map(|dir| PathBuf::from(dir).join("7z.exe")).filter(|exe| exe.is_absolute() && exe.is_file())
    })
}

/// Every extracted item is a plain file or folder with a name Aster would have written itself.
fn plain_tree(root: &Path, depth: u8) -> Result<(), &'static str> {
    if depth == 0 { return Err(UNREADABLE); }
    for entry in fs::read_dir(root).map_err(|_| UNREADABLE)? {
        let path = entry.map_err(|_| UNREADABLE)?.path();
        let name = path.file_name().and_then(|name| name.to_str()).ok_or(UNREADABLE)?;
        if !plain_path(&path) || inside(name).is_none() { return Err(UNREADABLE); }
        if path.is_dir() { plain_tree(&path, depth - 1)?; } else if !path.is_file() { return Err(UNREADABLE); }
    }
    Ok(())
}

/// After Windows' reader gave up on a verified archive: the same archive through an installed 7-Zip,
/// into the same fresh staging folder, then checked as strictly as Aster's own extraction.
pub(super) fn extract_with_seven_zip(archive: &Path, staging: &Path, stop: &AtomicBool) -> Result<(), &'static str> {
    let Some(seven) = seven_zip() else {
        crate::log::warn("textures: no usable 7-Zip, so this RAR archive cannot be unpacked");
        return Err(UNREADABLE);
    };
    let _ = fs::remove_dir_all(staging);
    fs::create_dir(staging).map_err(|_| UNREADABLE)?;
    let mut command = std::process::Command::new(&seven);
    command.arg("x").arg("-y").arg("-bso0").arg("-bsp0").arg(format!("-o{}", staging.display())).arg("--").arg(archive)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().map_err(|_| UNREADABLE)?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(status)) => {
                crate::log::warn(&format!("textures: 7-Zip exit code {:?}", status.code()));
                return Err(UNREADABLE);
            }
            Ok(None) if !stop.load(Ordering::Acquire) => std::thread::sleep(std::time::Duration::from_millis(200)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(if other.is_ok() { CANCELLED } else { UNREADABLE });
            }
        }
    }
    plain_tree(staging, 32)?;
    crate::log::info("textures: unpacked with 7-Zip after Windows' RAR reader stopped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_bundled_seven_zip_matches_its_pins() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources").join("7-Zip");
        for (name, hash) in BUNDLED { assert_eq!(sha256(&dir.join(name)).as_deref(), Some(hash), "{name}"); }
    }

    #[test]
    fn unicode_members_stay_inside_staging_and_exclude_devices_and_streams() {
        assert!(inside("SLUS-20743/replacements/image — копия.dds").is_some());
        for path in ["", "/", "../mal", "safe/../mal", "safe\\..\\mal", r"C:\evil", r"\\server\share",
            "x:alt", "foo/NUL.png", "LPT¹.txt", "a./data", "dir /x", "COM1", "C:relative", "x//file"] {
            assert!(inside(path).is_none(), "{path}");
        }
    }
}
