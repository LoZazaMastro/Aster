//! Finding a game to add by hand, from a gamepad: shortcut suggestions and a file browser.

use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    /// Folders, drives and files with the selected picker kind.
    pub kind: String,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    /// None for the top level (drives).
    pub path: Option<String>,
    pub parent: Option<String>,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub name: String,
    /// The shortcut itself, so it launches with its own arguments and working folder.
    pub path: String,
    pub target: String,
}

const PICKABLE: &[&str] = &["exe", "lnk", "url", "bat", "cmd"];
pub const IMAGES: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "apng"];

/// Folders and launchable files, or with `images` folders and pictures (for picking art).
pub fn list_dir(path: Option<&str>, images: bool, audio: bool, all_files: bool) -> Result<Listing, String> {
    let Some(path) = path else { return Ok(top_level()) };
    let dir = Path::new(path);
    let read = std::fs::read_dir(dir).map_err(|e| format!("Can't open {path}: {e}"))?;
    let mut entries: Vec<Entry> = read
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            let meta = e.metadata().ok()?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
                if meta.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0 {
                    return None;
                }
            }
            #[cfg(not(windows))]
            if name.starts_with('.') || name.starts_with('$') {
                return None;
            }
            if meta.is_dir() {
                return Some(Entry { name, path: p.to_string_lossy().to_string(), kind: "dir".into(), size: None });
            }
            let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
            let kind = match ext.as_str() {
                _ if all_files && meta.is_file() => "file".into(),
                e if images && IMAGES.contains(&e) => "image".to_string(),
                e if audio && crate::curtain_sound::AUDIO_EXTENSIONS.contains(&e) => "audio".to_string(),
                _ if images || audio => return None,
                "cmd" => "bat".into(),
                e if PICKABLE.contains(&e) => ext.clone(),
                _ => return None,
            };
            Some(Entry { name, path: p.to_string_lossy().to_string(), kind, size: Some(meta.len()) })
        })
        .collect();
    // Folders first; then the biggest executables, which are usually the game itself, or
    // pictures by name.
    entries.sort_by(|a, b| {
        let rank = |e: &Entry| if e.kind == "dir" { 0 } else { 1 };
        rank(a).cmp(&rank(b)).then_with(|| match a.kind.as_str() {
            "dir" | "image" | "audio" | "file" => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            _ => b.size.cmp(&a.size),
        })
    });
    Ok(Listing {
        path: Some(path.to_string()),
        parent: Some(dir.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()).filter(|p| !p.is_empty()),
        entries,
    })
}

fn top_level() -> Listing {
    #[cfg(windows)]
    let entries = drives(true);
    #[cfg(not(windows))]
    let entries = vec![Entry { name: "/".into(), path: "/".into(), kind: "drive".into(), size: None }];
    Listing { path: None, parent: None, entries }
}

/// The drives of this PC, for what must stay on it (moving a game).
#[cfg(windows)]
pub(crate) fn windows_drives() -> Vec<Entry> { drives(false) }

/// Issue #22: a music library kept on a NAS was on a drive (Z:, N:) the picker didn't list, and its path
/// had to be typed. Mapped network drives are listed after the local ones, named by their share. The name
/// comes from the mapping itself, so a share that is switched off never keeps the picker waiting.
#[cfg(windows)]
fn network_share(letter: &str) -> Option<String> {
    #[link(name = "mpr")]
    extern "system" { fn WNetGetConnectionW(local: *const u16, remote: *mut u16, length: *mut u32) -> u32; }
    let local: Vec<u16> = letter.encode_utf16().chain([0]).collect();
    let mut remote = [0u16; 520];
    let mut length = remote.len() as u32;
    if unsafe { WNetGetConnectionW(local.as_ptr(), remote.as_mut_ptr(), &mut length) } != 0 { return None; }
    let share = String::from_utf16_lossy(remote.split(|&ch| ch == 0).next().unwrap_or_default()).trim().to_owned();
    (!share.is_empty()).then_some(share)
}

#[cfg(windows)]
fn drives(network: bool) -> Vec<Entry> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW},
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
        UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_DISPLAYNAME},
    };

    let logical = unsafe { GetLogicalDrives() };
    // The picker runs off the renderer, and the shell uses its own localized display names.
    let com = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
    let entries = (b'A'..=b'Z').filter_map(|letter| {
        if logical & (1 << (letter - b'A')) == 0 { return None; }
        let path = format!("{}:\\", letter as char);
        let wide: Vec<_> = path.encode_utf16().chain([0]).collect();
        let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
        if kind == 4 {
            if !network { return None; }
            let letter = format!("{}:", letter as char);
            let name = network_share(&letter).map(|share| format!("{share} ({letter})")).unwrap_or(letter);
            return Some((true, Entry { name, path, kind: "drive".into(), size: None }));
        }
        if !matches!(kind, 2 | 3 | 5 | 6) { return None; }
        let mut file = SHFILEINFOW::default();
        let has_display = unsafe {
            SHGetFileInfoW(wide.as_ptr(), 0, &mut file, std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_DISPLAYNAME)
        } != 0;
        let decoded = |chars: &[u16]| String::from_utf16_lossy(chars.split(|&ch| ch == 0).next().unwrap_or_default()).trim().to_owned();
        let letter = format!("{}:", letter as char);
        let name = if has_display {
            decoded(&file.szDisplayName)
        } else {
            let mut label = [0u16; 261];
            let read = unsafe {
                GetVolumeInformationW(wide.as_ptr(), label.as_mut_ptr(), label.len() as u32,
                    null_mut(), null_mut(), null_mut(), null_mut(), 0)
            };
            let label = if read != 0 { decoded(&label) } else { String::new() };
            if label.is_empty() { letter.clone() } else { format!("{label} ({letter})") }
        };
        let name = if name.is_empty() { letter } else { name };
        Some((false, Entry { name, path, kind: "drive".into(), size: None }))
    }).collect::<Vec<_>>();
    if com >= 0 { unsafe { CoUninitialize() }; }
    let mut entries = entries;
    entries.sort_by_key(|(remote, _)| *remote);
    entries.into_iter().map(|(_, entry)| entry).collect()
}

#[cfg(all(test, windows))]
#[test]
fn picker_root_contains_shell_named_drive_roots_only() {
    let root = list_dir(None, false, false, false).unwrap();
    assert!(!root.entries.is_empty());
    assert!(root.path.is_none() && root.parent.is_none());
    for entry in &root.entries {
        assert_eq!(entry.kind, "drive");
        assert_eq!(entry.path.as_bytes().get(1..), Some(&b":\\"[..]));
        assert!(!entry.name.is_empty() && !entry.name.starts_with("Drive "));
        if let Ok(children) = list_dir(Some(&entry.path), true, false, false) {
            assert!(children.parent.is_none());
        }
    }
}


#[cfg(windows)]
/// Engines and store SDKs ship next to a game's exe; office apps, browsers and tools have none.
const GAME_MARKERS: &[&str] = &[
    "UnityPlayer.dll", "GameAssembly.dll", "steam_api64.dll", "steam_api.dll", "EOSSDK-Win64-Shipping.dll",
    "galaxy64.dll", "galaxy.dll", "bink2w64.dll", "binkw64.dll", "binkw32.dll", "fmod.dll", "fmodstudio.dll",
    "nvngx_dlss.dll", "PhysX3_x64.dll", "openvr_api.dll",
];

#[cfg(windows)]
/// Checks the exe's folder and a few above it: Unreal keeps the exe in Binaries\Win64.
fn looks_like_game(exe: &Path) -> bool {
    let stem = exe.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    exe.ancestors().skip(1).take(4).any(|dir| {
        GAME_MARKERS.iter().any(|m| dir.join(m).is_file())
            || dir.join("Engine").join("Binaries").is_dir()
            || dir.join(format!("{stem}_Data")).is_dir()
    })
}

/// Store apps ship the same SDKs as their games, but Aster already covers them.
#[cfg(windows)]
const LAUNCHERS: &[&str] = &[
    "\\steam.exe", "\\epicgameslauncher.exe", "\\galaxyclient.exe", "\\upc.exe", "\\ubisoftconnect.exe",
    "\\eadesktop.exe", "\\battle.net.exe", "\\battle.net launcher.exe", "\\playnite.desktopapp.exe",
];

/// Start menu and desktop shortcuts to games, minus tools, docs and uninstallers.
#[cfg(windows)]
pub fn suggestions(known_dirs: &[String]) -> Vec<Suggestion> {
    const QUERY: &str = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$ErrorActionPreference = 'SilentlyContinue'
$sh = New-Object -ComObject WScript.Shell
$roots = @("$env:APPDATA\Microsoft\Windows\Start Menu\Programs", "$env:ProgramData\Microsoft\Windows\Start Menu\Programs", [Environment]::GetFolderPath('Desktop'), "$env:PUBLIC\Desktop")
$out = foreach ($r in $roots) {
  if (Test-Path -LiteralPath $r) {
    Get-ChildItem -LiteralPath $r -Recurse -Filter *.lnk | ForEach-Object {
      $t = $sh.CreateShortcut($_.FullName).TargetPath
      if ($t -like '*.exe') { [pscustomobject]@{ name = $_.BaseName; path = $_.FullName; target = $t } }
    }
  }
}
ConvertTo-Json -InputObject @($out) -Compress
"#;
    let Some(text) = powershell(QUERY) else { return Vec::new() };
    let Ok(mut found) = serde_json::from_str::<Vec<Suggestion>>(text.trim().trim_start_matches('\u{feff}')) else { return Vec::new() };
    let junk = [
        "uninstall", "readme", "help", "manual", "website", "support", "update", "setup", "config", "settings",
        "crash", "report", "license", "documentation", "release notes", "changelog", "feedback", "redist",
    ];
    let known: Vec<String> = known_dirs.iter().map(|d| d.to_lowercase()).collect();
    found.retain(|s| {
        let name = s.name.to_lowercase();
        let target = s.target.to_lowercase();
        !junk.iter().any(|j| name.contains(j))
            && !target.starts_with(r"c:\windows")
            && Path::new(&s.target).is_file()
            && !known.iter().any(|d| target.starts_with(d.as_str()))
            && !LAUNCHERS.iter().any(|l| target.ends_with(l))
            && looks_like_game(Path::new(&s.target))
    });
    found.sort_by_key(|s| s.name.to_lowercase());
    found.dedup_by(|a, b| a.target.eq_ignore_ascii_case(&b.target));
    found
}

#[cfg(not(windows))]
pub fn suggestions(_known_dirs: &[String]) -> Vec<Suggestion> {
    Vec::new()
}

/// Product name from the exe's version resource, e.g. "Dying Light 2 Stay Human".
#[cfg(windows)]
pub fn product_name(exe: &str) -> Option<String> {
    use std::{ffi::{c_void, OsStr}, os::windows::ffi::OsStrExt, ptr, slice};
    use windows::{core::PCWSTR, Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW}};

    let path: Vec<u16> = OsStr::new(exe).encode_wide().chain(Some(0)).collect();
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(path.as_ptr()), None) };
    if size == 0 || size > 1_048_576 { return None; }
    let mut info = vec![0u32; (size as usize).div_ceil(4)];
    unsafe { GetFileVersionInfoW(PCWSTR(path.as_ptr()), None, size, info.as_mut_ptr().cast()).ok()?; }
    let query = |key: &str, characters: bool| -> Option<&[u16]> {
        let name: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
        let mut value: *mut c_void = ptr::null_mut();
        let mut count = 0u32;
        if !unsafe { VerQueryValueW(info.as_ptr().cast(), PCWSTR(name.as_ptr()), &mut value, &mut count).as_bool() } || value.is_null() { return None; }
        let words = if characters { count as usize } else { count as usize / 2 };
        let offset = (value as usize).checked_sub(info.as_ptr() as usize)?;
        if offset % 2 != 0 || offset.checked_add(words.checked_mul(2)?)? > info.len() * 4 { return None; }
        Some(unsafe { slice::from_raw_parts(value.cast(), words) })
    };
    let mut translations: Vec<(u16, u16)> = query(r"\VarFileInfo\Translation", false)
        .into_iter().flat_map(|words| words.chunks_exact(2))
        .take(16).map(|pair| (pair[0], pair[1])).collect();
    translations.extend([(0x0409, 0x04b0), (0x0409, 0x04e4)]);
    for field in ["ProductName", "FileDescription"] {
        for &(language, code_page) in &translations {
            let key = format!(r"\StringFileInfo\{language:04x}{code_page:04x}\{field}");
            let Some(value) = query(&key, true) else { continue };
            let name = String::from_utf16_lossy(value);
            let name = name.trim_end_matches('\0').trim();
            let generic = ["unreal engine", "unity", "bootstrap", "launcher", "game"];
            if !name.is_empty() && !generic.contains(&name.to_ascii_lowercase().as_str()) { return Some(name.to_owned()); }
        }
    }
    None
}

#[cfg(not(windows))]
pub fn product_name(_exe: &str) -> Option<String> {
    None
}

/// What a shortcut runs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shortcut {
    pub target: String,
    /// As written in the shortcut, to be passed on as they are.
    pub arguments: String,
    pub working_dir: String,
    /// Set to run as administrator, which only the shell can ask for.
    pub elevated: bool,
}

/// Reads a shortcut through the Shell's own interface. WScript.Shell loses characters like the ’
/// in "Kirby’s", and PowerShell takes that ’ for a quote, so shortcuts named after such a game
/// couldn't be read at all.
#[cfg(windows)]
pub fn shortcut(lnk: &str) -> Option<Shortcut> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ};
    use windows::Win32::UI::Shell::{IShellLinkDataList, IShellLinkW, ShellLink, SLDF_RUNAS_USER};

    let path: Vec<u16> = std::ffi::OsStr::new(lnk).encode_wide().chain(Some(0)).collect();
    // COM on a thread of its own: the caller's may be set up for something else.
    std::thread::spawn(move || unsafe {
        let ready = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let read = || -> windows::core::Result<Shortcut> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.cast::<IPersistFile>()?.Load(PCWSTR(path.as_ptr()), STGM_READ)?;
            let mut buf = vec![0u16; 32_768];
            let mut text = |get: &dyn Fn(&mut [u16]) -> windows::core::Result<()>| -> windows::core::Result<String> {
                buf.fill(0);
                get(&mut buf)?;
                Ok(String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]))
            };
            let target = text(&|b| link.GetPath(b, std::ptr::null_mut(), 0))?;
            let arguments = text(&|b| link.GetArguments(b))?;
            let working_dir = text(&|b| link.GetWorkingDirectory(b))?;
            let flags = link.cast::<IShellLinkDataList>().and_then(|d| d.GetFlags()).unwrap_or(0);
            Ok(Shortcut { target, arguments, working_dir, elevated: flags & SLDF_RUNAS_USER.0 as u32 != 0 })
        };
        let shortcut = read();
        if ready {
            CoUninitialize();
        }
        shortcut.map_err(|e| crate::log::warn(&format!("shortcut not read: {e}"))).ok()
    })
    .join()
    .ok()
    .flatten()
}

#[cfg(not(windows))]
pub fn shortcut(_lnk: &str) -> Option<Shortcut> {
    None
}

/// Where a shortcut points.
pub fn shortcut_target(lnk: &str) -> Option<String> {
    shortcut(lnk).map(|s| s.target).filter(|t| !t.is_empty())
}

/// Runs a PowerShell script without a window and returns what it printed.
#[cfg(windows)]
pub(crate) fn run_powershell(script: &str) -> Option<String> {
    powershell(script)
}

#[cfg(all(test, windows))]
pub(crate) mod tests {
    use super::*;

    /// Writes a shortcut the way Eden does for a game, named after it.
    pub(crate) fn save(lnk: &std::path::Path, target: &str, arguments: &str, dir: &str) {
        use windows::core::{Interface, HSTRING};
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        let (lnk, target, arguments, dir) = (HSTRING::from(lnk.as_os_str()), HSTRING::from(target), HSTRING::from(arguments), HSTRING::from(dir));
        std::thread::spawn(move || unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap();
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&target).unwrap();
            link.SetArguments(&arguments).unwrap();
            link.SetWorkingDirectory(&dir).unwrap();
            link.cast::<IPersistFile>().unwrap().Save(&lnk, true).unwrap();
            drop(link);
            CoUninitialize();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn reads_a_shortcut_named_with_a_curly_apostrophe() {
        let dir = std::env::temp_dir().join(format!("aster-lnk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lnk = dir.join("Kirby’s Return to Dream Land Deluxe.lnk");
        let arguments = r#"-f -g "C:/ROMS\Kirby’s Return to Dream Land Deluxe [01006B601380E000].xci""#;
        save(&lnk, r"C:\Eden\eden.exe", arguments, r"C:\Eden");
        let read = shortcut(lnk.to_str().unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
        let read = read.unwrap();
        assert_eq!((read.target.as_str(), read.arguments.as_str(), read.working_dir.as_str(), read.elevated), (r"C:\Eden\eden.exe", arguments, r"C:\Eden", false));
    }
}

#[cfg(windows)]
fn powershell(script: &str) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

fn valid_folder_name(name: &str) -> bool {
    if name.is_empty() || name.encode_utf16().count() > 255 || name != name.trim() || name.ends_with('.')
        || name.chars().any(|ch| ch.is_control() || "\\/:*?\"<>|".contains(ch)) {
        return false;
    }
    let base = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") { return false; }
    !base.strip_prefix("COM").or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

fn create_child_folder(parent: &Path, name: &str) -> Result<Entry, &'static str> {
    if !valid_folder_name(name) { return Err("Enter a valid folder name"); }
    if !parent.is_absolute() || !parent.is_dir() { return Err("Open a folder or drive first"); }
    let path = parent.join(name);
    std::fs::create_dir(&path).map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => "A file or folder with this name already exists",
        std::io::ErrorKind::PermissionDenied => "You do not have permission to create a folder here",
        _ => "Could not create the folder",
    })?;
    Ok(Entry { name: name.into(), path: path.to_string_lossy().into_owned(), kind: "dir".into(), size: None })
}

#[tauri::command]
pub async fn create_folder(parent: String, name: String) -> Result<Entry, &'static str> {
    tauri::async_runtime::spawn_blocking(move || create_child_folder(Path::new(&parent), &name))
        .await.map_err(|_| "Could not create the folder")?
}

#[cfg(test)]
#[test]
fn folder_creation_stays_inside_the_current_directory_and_never_replaces() {
    for invalid in ["", ".", "..", "bad/name", "bad\\name", "NUL.txt", "COM¹", "trailing.", "trim me "] {
        assert!(!valid_folder_name(invalid), "{invalid:?}");
    }
    assert!(valid_folder_name("Film e serie"));
    let root = std::env::temp_dir().join(format!("aster-folder-fixture-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let made = create_child_folder(&root, "Film e serie").unwrap();
    let duplicate = create_child_folder(&root, "Film e serie").unwrap_err();
    assert_eq!(Path::new(&made.path).parent(), Some(root.as_path()));
    assert_eq!(duplicate, "A file or folder with this name already exists");
    std::fs::remove_dir(&made.path).unwrap();
    std::fs::remove_dir(&root).unwrap();
}
