//! Version checks and upgrades for a particular emulator installation.
use std::path::{Path, PathBuf};

use serde::Serialize;
use crate::emulator_portable::melonds_core;
use crate::store::AppState;

#[derive(Clone, Copy)]
struct Preset {
    url: &'static str,
    package: Option<&'static str>,
    releases: Option<&'static str>,
}

fn preset(id: &str) -> Option<Preset> {
    let (url, package, releases) = match id {
        "retroarch" => ("https://www.retroarch.com/?page=platforms", Some("Libretro.RetroArch"), Some("libretro/RetroArch")),
        // The WinGet entry is frozen at 5.0. Use Dolphin's current official builds.
        "dolphin" => ("https://dolphin-emu.org/download/", None, None),
        "pcsx2" => ("https://pcsx2.net/downloads/", Some("PCSX2Team.PCSX2"), Some("PCSX2/pcsx2")),
        "rpcs3" => ("https://rpcs3.net/download", None, None),
        "ppsspp" => ("https://www.ppsspp.org/download/", Some("PPSSPPTeam.PPSSPP"), Some("hrydgard/ppsspp")),
        "mgba" => ("https://mgba.io/downloads.html", Some("JeffreyPfau.mGBA"), Some("mgba-emu/mgba")),
        "mesen" => ("https://www.mesen.ca/", Some("SourMesen.Mesen2"), Some("nesdev-org/MesenCE")),
        "snes9x" => ("https://github.com/snes9xgit/snes9x/releases", None, Some("snes9xgit/snes9x")),
        "mupen64plus" => ("https://github.com/mupen64plus/mupen64plus-core/releases", None, Some("mupen64plus/mupen64plus-core")),
        "melonds" => ("https://github.com/melonDS-emu/melonDS/releases", Some("melonDS.melonDS"), Some("melonDS-emu/melonDS")),
        "duckstation" => ("https://github.com/stenzek/duckstation/releases", Some("Stenzek.DuckStation"), Some("stenzek/duckstation")),
        "flycast" => ("https://github.com/flyinghead/flycast/releases", None, Some("flyinghead/flycast")),
        "xbased" => ("https://github.com/crazyriddler/xbased/releases", None, Some("crazyriddler/xbased")),
        // The WinGet entry predates the current master and Canary downloads.
        "xenia" => ("https://xenia.jp/download/", None, Some("xenia-project/release-builds-windows")),
        "mame" => ("https://www.mamedev.org/release.html", Some("MAMEdev.MAME"), Some("mamedev/mame")),
        _ => return None,
    };
    Some(Preset { url, package, releases })
}

pub(crate) fn winget_install_package(id: &str) -> Option<&'static str> {
    preset(id)?.package
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    preset: String,
    method: &'static str,
    status: &'static str,
    installed_version: Option<String>,
    latest_version: Option<String>,
    official_url: &'static str,
}

fn executable_path(raw: Option<&str>) -> Option<PathBuf> {
    let path = Path::new(raw?);
    if !path.is_absolute() || !path.extension()?.eq_ignore_ascii_case("exe") { return None; }
    path.canonicalize().ok().filter(|path| path.is_file())
}

#[cfg(windows)]
fn version_of(path: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut ignored = 0;
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), &mut ignored);
        if size == 0 || size > 1024 * 1024 { return None; }
        let mut block = vec![0u32; (size as usize).div_ceil(4)];
        if GetFileVersionInfoW(path.as_ptr(), 0, size, block.as_mut_ptr().cast()) == 0 { return None; }
        let mut query = std::ptr::null_mut();
        let mut bytes = 0;
        if VerQueryValueW(block.as_ptr().cast(), [92u16, 0].as_ptr(), &mut query, &mut bytes) == 0 ||
            query.is_null() || (bytes as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>() { return None; }
        let version = std::ptr::read_unaligned(query.cast::<VS_FIXEDFILEINFO>());
        if version.dwSignature != 0xFE_EF_04_BD { return None; }
        let (ms, ls) = if version.dwProductVersionMS == 0 && version.dwProductVersionLS == 0 {
            (version.dwFileVersionMS, version.dwFileVersionLS)
        } else {
            (version.dwProductVersionMS, version.dwProductVersionLS)
        };
        if ms == 0 && ls == 0 { return None; }
        Some(format!("{}.{}.{}.{}", ms >> 16, ms & 0xffff, ls >> 16, ls & 0xffff))
    }
}

#[cfg(not(windows))]
fn version_of(_path: &Path) -> Option<String> { None }

fn semver(raw: &str) -> Option<[u32; 4]> {
    let numbers = raw.strip_prefix('v').unwrap_or(raw);
    let mut parts = numbers.split('.');
    let mut version = [0; 4];
    for (index, part) in parts.by_ref().enumerate() {
        if index >= version.len() || !part.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
        version[index] = part.parse().ok()?;
    }
    numbers.contains('.').then_some(version)
}

#[cfg(windows)]
pub(crate) fn file_version_at_least(path: &Path, minimum: [u32; 4]) -> bool {
    version_of(path).and_then(|value| semver(&value)).is_some_and(|version| version >= minimum)
}

fn official_version(preset: &str, raw: &str) -> Option<[u32; 4]> {
    if let Some(version) = semver(raw) { return Some(version); }
    match preset {
        "duckstation" => semver(&raw.replace('-', ".")),
        "xenia" => semver(raw.strip_suffix("-master")?),
        "mame" => Some([0, raw.strip_prefix("mame0")?.parse().ok()?, 0, 0]),
        _ => None,
    }
}

#[cfg(windows)]
fn winget() -> Option<PathBuf> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let exe = base.join("Microsoft/WindowsApps/winget.exe");
    exe.is_file().then_some(exe)
}

#[cfg(windows)]
fn expected_binary(package: &str, target: &Path) -> bool {
    let files: &[&str] = match package {
        "Libretro.RetroArch" => &["retroarch.exe"],
        "PCSX2Team.PCSX2" => &["pcsx2-qt.exe"],
        "PPSSPPTeam.PPSSPP" => &["PPSSPPWindows.exe", "PPSSPPWindows64.exe", "PPSSPPWindowsARM64.exe"],
        "JeffreyPfau.mGBA" => &["mGBA.exe"],
        "SourMesen.Mesen2" => &["Mesen.exe"],
        "melonDS.melonDS" => &["melonDS.exe"],
        "Stenzek.DuckStation" => &["duckstation-qt-x64-ReleaseLTCG.exe", "duckstation-qt-ARM64-ReleaseLTCG.exe"],
        "MAMEdev.MAME" => &["mame.exe"],
        _ => return false,
    };
    target.file_name().is_some_and(|name| files.iter().any(|file| name.eq_ignore_ascii_case(file)))
}

#[cfg(windows)]
fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

#[cfg(windows)]
fn registered_executable_matches(target: &Path, directory: Option<&str>, explicit: Option<&str>) -> bool {
    let path = |raw: &str| PathBuf::from(raw.trim().trim_matches('"'));
    let directory = directory.and_then(|raw| {
        let value = path(raw);
        value.is_absolute().then(|| value.canonicalize().ok()).flatten()
            .filter(|folder| folder.is_dir() && folder.parent().is_some())
    });
    if let Some(explicit) = explicit {
        let value = path(explicit);
        return value.is_absolute() && value.canonicalize().is_ok_and(|exe| same_path(&exe, target));
    }
    directory.zip(target.parent()).is_some_and(|(folder, parent)| same_path(&folder, parent))
}

#[cfg(windows)]
fn matching_install(target: &Path, package: &str) -> Option<&'static str> {
    use std::collections::HashMap;
    use winreg::{enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY}, RegKey};
    if !expected_binary(package, target) { return None; }
    let legacy_product_code = match package {
        "Libretro.RetroArch" => "RetroArch",
        "PCSX2Team.PCSX2" => "{13CEE6E5-8EB3-47D3-882E-E9DBB6A3251C}}_is1",
        "PPSSPPTeam.PPSSPP" => "PPSSPP_is1",
        "JeffreyPfau.mGBA" => "mGBA_is1",
        _ => "",
    };
    let mut verified = None;
    for (hive, scope) in [(HKEY_CURRENT_USER, "user"), (HKEY_LOCAL_MACHINE, "machine")] {
        let mut registrations = HashMap::new();
        let hive = RegKey::predef(hive);
        for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
            let Ok(key) = hive.open_subkey_with_flags(r"Software\Microsoft\Windows\CurrentVersion\Uninstall", KEY_READ | view) else { continue; };
            for entry in key.enum_keys().take(4096).flatten() {
                let Ok(app) = key.open_subkey(&entry) else { continue; };
                let package_id: Option<String> = app.get_value("WinGetPackageIdentifier").ok();
                let is_known = if let Some(id) = package_id {
                    id.eq_ignore_ascii_case(package) && app.get_value::<String, _>("WinGetSourceIdentifier").is_ok_and(|source|
                        source.eq_ignore_ascii_case("Microsoft.Winget.Source_8wekyb3d8bbwe"))
                } else {
                    entry.eq_ignore_ascii_case(legacy_product_code) || (package == "MAMEdev.MAME" && app.get_value::<String, _>("DisplayName").is_ok_and(|name|
                        ["MAME (x64)", "MAME (ARM64)"].iter().any(|value| name.eq_ignore_ascii_case(value))))
                };
                if !is_known { continue; }
                let directory: Option<String> = app.get_value("InstallLocation").ok();
                let explicit: Option<String> = app.get_value("PortableTargetFullPath").ok().or_else(|| {
                    let icon: String = app.get_value("DisplayIcon").ok()?;
                    let value = icon.rsplit_once(',').filter(|(_, index)| index.trim().parse::<i32>().is_ok()).map_or(icon.as_str(), |(path, _)| path);
                    let value = value.trim().trim_matches('"');
                    expected_binary(package, Path::new(value)).then(|| value.to_owned())
                });
                let matches = registered_executable_matches(target, directory.as_deref(), explicit.as_deref());
                let identity = (entry.to_lowercase(), directory.map(|path| path.to_lowercase()), explicit.map(|path| path.to_lowercase()));
                registrations.insert(identity, matches);
            }
        }
        // In one scope a sole registration must identify this executable. The same
        // registration can appear in both registry views.
        if registrations.len() == 1 && registrations.values().next() == Some(&true) {
            if verified.replace(scope).is_some() { return None; }
        }
    }
    verified
}

fn package_versions(stdout: &str, package: &str) -> Option<(String, Option<String>)> {
    let mut found = stdout.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        fields.find(|value| value.eq_ignore_ascii_case(package))?;
        let installed = fields.next()?;
        let next = fields.next().filter(|value| !value.eq_ignore_ascii_case("winget"));
        Some((installed.to_owned(), next.map(str::to_owned)))
    });
    let row = found.next()?;
    found.next().is_none().then_some(row)
}

#[cfg(windows)]
fn managed(preset: &Preset, executable: &Path) -> Option<(String, Option<String>)> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
    let package = preset.package?;
    let scope = matching_install(executable, package)?;
    let manager = winget()?;
    let result = std::process::Command::new(&manager)
        .args(["list", "--id", package, "--exact", "--source", "winget", "--scope", scope, "--disable-interactivity"])
        .creation_flags(CREATE_NO_WINDOW).output().ok()?;
    if !result.status.success() { return None; }
    package_versions(&String::from_utf8_lossy(&result.stdout), package)
}

async fn official_released(repo: Option<&str>) -> Option<String> {
    let repo = repo?;
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let result = crate::art::get_json(crate::art::client().get(url).header("Accept", "application/vnd.github+json")).await?;
    let tag = result.get("tag_name")?.as_str()?;
    (tag.len() <= 80).then(|| tag.to_owned())
}

static UPGRADING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tauri::command]
pub async fn emulator_check_update(state: tauri::State<'_, AppState>, preset: String, executable: Option<String>) -> Result<Status, String> {
    let info = self::preset(&preset).ok_or("Unknown emulator")?;
    let mut result = Status {
        preset, method: "official", status: "notInstalled", installed_version: None,
        latest_version: None, official_url: info.url,
    };
    if result.preset == "retroarch" {
        if let Some(raw) = executable.as_deref().map(PathBuf::from) {
            let configured = crate::emulators::has_bundled_melonds(&state.user.lock().unwrap().settings, &raw);
            if configured && tauri::async_runtime::spawn_blocking(move || melonds_core::available(&raw)).await.unwrap_or(false) {
                result.method = "melondsds";
                result.status = "updateAvailable";
                result.installed_version = Some("1.2.0".into());
                result.latest_version = Some("1.4.0".into());
                return Ok(result);
            }
        }
    }
    let Some(executable) = executable_path(executable.as_deref()) else { return Ok(result); };
    #[cfg(windows)]
    {
        let path = executable.clone();
        let managed = tauri::async_runtime::spawn_blocking(move || managed(&info, &path)).await.ok().flatten();
        if let Some((installed, latest)) = managed {
            result.method = "winget";
            result.status = if latest.is_some() { "updateAvailable" } else { "upToDate" };
            result.installed_version = Some(installed);
            result.latest_version = latest;
            return Ok(result);
        }
    }
    result.installed_version = version_of(&executable);
    let xenia_edition_unknown = result.preset == "xenia" && !executable.file_name().is_some_and(|name| name.eq_ignore_ascii_case("xenia.exe"));
    result.latest_version = if xenia_edition_unknown { None } else { official_released(info.releases).await };
    let installed = result.installed_version.as_deref().and_then(semver);
    let latest = result.latest_version.as_deref().and_then(|tag| official_version(&result.preset, tag));
    result.status = match installed.zip(latest) {
        Some((installed, latest)) if installed < latest => "updateAvailable",
        Some(_) => "upToDate",
        None => "versionUnknown",
    };
    Ok(result)
}

#[tauri::command]
pub async fn emulator_update(state: tauri::State<'_, AppState>, preset: String, executable: Option<String>,
    core_version: Option<String>) -> Result<Status, String> {
    let _guard = UPGRADING.try_lock().map_err(|_| "An emulator update is already running")?;
    let mut current = emulator_check_update(state.clone(), preset.clone(), executable.clone()).await?;
    if current.method == "melondsds" || core_version.is_some() {
        // A stale confirmation must never start a package manager or switch targets.
        if current.method != "melondsds" || current.status != "updateAvailable"
            || core_version.is_none() || core_version != current.latest_version {
            return Err("Emulator installation changed. Check for updates again".into());
        }
        melonds_core::install(PathBuf::from(executable.ok_or("Emulator installation not found")?)).await?;
        current.status = "updated";
        current.installed_version = current.latest_version.clone();
        return Ok(current);
    }
    if current.method != "winget" {
        if current.status != "upToDate" { current.status = "manualUpdate"; }
        return Ok(current);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;
        if current.status == "upToDate" { return Ok(current); }
        let info = self::preset(&preset).ok_or("Unknown emulator")?;
        let package = info.package.ok_or("Windows Package Manager unavailable")?;
        let requested = executable.clone();
        let outcome = tauri::async_runtime::spawn_blocking(move || {
            let scope = executable_path(requested.as_deref()).and_then(|path| matching_install(&path, package))
                .ok_or("Emulator installation changed. Check for updates again")?;
            let manager = winget().ok_or("Windows Package Manager unavailable")?;
            std::process::Command::new(manager)
                .args(["upgrade", "--id", package, "--exact", "--source", "winget", "--scope", scope, "--interactive"])
                .creation_flags(CREATE_NEW_CONSOLE).status().map_err(|_| "Could not update the emulator")
        }).await.map_err(|_| "Could not update the emulator")??;
        current.status = match outcome.code().map(|code| code as u32) {
            Some(0) => "updated",
            Some(0x8A15002B) => "upToDate",
            Some(3010 | 0x8A150109 | 0x8A15010A) => "restartRequired",
            Some(0x8A15010C) => return Err("Installation cancelled".into()),
            _ => return Err("Could not update the emulator".into()),
        };
        if current.status == "updated" {
            let refreshed = emulator_check_update(state, preset, executable).await?;
            current.installed_version = refreshed.installed_version;
            current.latest_version = refreshed.latest_version;
        }
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_the_exact_package_and_compares_numeric_versions() {
        assert_eq!(package_versions("Example Id 1.0.0\nDolphin DolphinEmulator.Dolphin 5.0 6.0 winget",
            "DolphinEmulator.Dolphin"), Some(("5.0".into(), Some("6.0".into()))));
        assert_eq!(package_versions("RetroArch Libretro.RetroArch 1.21.0 winget", "Libretro.RetroArch"),
            Some(("1.21.0".into(), None)));
        assert!(semver("v1.9.10").unwrap() < semver("v1.10.1").unwrap());
        assert_eq!(semver("development-build"), None);
        assert_eq!(official_version("duckstation", "v0.1-11894"), Some([0, 1, 11894, 0]));
        assert_eq!(official_version("mame", "mame0289"), Some([0, 289, 0, 0]));
        assert_eq!(official_version("xenia", "v1.0.2844-master"), Some([1, 0, 2844, 0]));
    }

    #[cfg(windows)]
    #[test]
    fn registered_update_targets_only_the_selected_installed_executable() {
        let fixture = std::env::temp_dir().join(format!("aster-emu-update-{}", std::process::id()));
        let portable = fixture.join("separate-portable");
        std::fs::create_dir_all(&portable).unwrap();
        let selected = fixture.join("melonDS.exe");
        let other = portable.join("melonDS.exe");
        std::fs::write(&selected, []).unwrap();
        std::fs::write(&other, []).unwrap();
        let target = selected.canonicalize().unwrap();
        let wrong_target = other.canonicalize().unwrap();
        assert!(expected_binary("melonDS.melonDS", &target));
        assert!(!expected_binary("Stenzek.DuckStation", &target));
        assert!(registered_executable_matches(&target, fixture.to_str(), None));
        assert!(!registered_executable_matches(&wrong_target, fixture.to_str(), None));
        assert!(!registered_executable_matches(&target, fixture.to_str(), other.to_str()));
        assert!(registered_executable_matches(&wrong_target, fixture.to_str(), other.to_str()));
        std::fs::remove_dir_all(fixture).unwrap();
    }
}
