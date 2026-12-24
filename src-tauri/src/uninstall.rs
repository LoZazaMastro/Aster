//! Remove games through their provider and report completion only after verifying local state.

use std::path::Path;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};

use crate::model::Game;

/// Maximum time to observe a pending removal.
const STEAM_WAIT: Duration = Duration::from_secs(600);

/// Prints nothing, or "error <message>" when Windows refuses.
#[cfg(windows)]
const REMOVE: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
try {
  $p = Get-AppxPackage | Where-Object { $_.PackageFamilyName -eq '{family}' }
  if (-not $p) { 'error This game is no longer installed'; exit }
  $p | Remove-AppxPackage
} catch {
  'error {0}' -f ($_.Exception.Message -split "`n")[0]
}
"#;

/// Package family names are letters, digits, dots, dashes and underscores; anything else never
/// reaches a script.
fn checked(family: &str) -> Result<&str, String> {
    (!family.is_empty() && family.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')))
        .then_some(family)
        .ok_or_else(|| format!("Not a Store package: {family}"))
}

#[cfg(windows)]
fn remove_package(family: &str) -> Result<(), String> {
    let out = crate::install::powershell(&REMOVE.replace("{family}", checked(family)?)).output().map_err(|e| format!("Couldn't start the uninstaller: {e}"))?;
    match String::from_utf8_lossy(&out.stdout).lines().find_map(|l| l.trim().strip_prefix("error ")) {
        Some(message) => Err(message.trim().to_string()),
        None => Ok(()),
    }
}

#[cfg(not(windows))]
fn remove_package(family: &str) -> Result<(), String> {
    checked(family)?;
    Err("Uninstalling needs Windows".into())
}

const STEAM_BUSY: u32 = 64 | 256 | 2048 | 4096 | 65536 | 131072 | 262144 | 524288 | 1048576 | 2097152 | 4194304 | 8388608;
const STEAM_UNINSTALLING: u32 = 2048;
/// Without the manifest changing or going away in this time, Steam didn't take it.
const STEAM_START: Duration = Duration::from_secs(60);
const WHERE: &str = "Steam didn't say where this game is";

// Steam may accept the request before the manifest shows it. Keep the title
// reserved until verification ends, independently of the short UI guard.
#[cfg(any(windows, test))]
static REMOVING: std::sync::Mutex<std::collections::BTreeSet<u32>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

#[cfg(any(windows, test))]
struct SteamRemoval(u32);

#[cfg(any(windows, test))]
impl SteamRemoval {
    fn claim(appid: u32) -> Option<Self> {
        REMOVING.lock().unwrap_or_else(|e| e.into_inner()).insert(appid).then(|| Self(appid))
    }
}

#[cfg(any(windows, test))]
impl Drop for SteamRemoval {
    fn drop(&mut self) {
        REMOVING.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

fn steam_flags(text: &str) -> Option<(u32, u32, String)> {
    let manifest = crate::vdf::parse(text.trim_start_matches('\u{feff}'));
    let state = manifest.get("AppState")?;
    Some((state.str("appid")?.parse().ok()?, state.str("StateFlags")?.parse().ok()?, state.str("installdir")?.to_owned()))
}

/// The manifest describes exactly this installed game, and Steam isn't busy with it.
fn steam_install_confirmed(text: &str, appid: u32, folder: &str) -> bool {
    steam_flags(text).is_some_and(|(id, flags, dir)| id == appid && dir.eq_ignore_ascii_case(folder)
        && flags & 4 != 0 && flags & STEAM_BUSY == 0)
}

/// Steam removes the files; the manifest going away says it's done. It sits two folders above the
/// game: steamapps/common/<game>.
#[cfg(windows)]
fn steam(app: &AppHandle, game: &Game) -> Result<(), String> {
    use crate::steam_update_client::removal::{request_uninstall, UninstallRequest};
    let appid: u32 = game.source_id.parse().ok().filter(|id| *id > 0).ok_or(WHERE)?;
    let _removal = SteamRemoval::claim(appid).ok_or("Steam is busy with this game. Try again when it has finished")?;
    let dir = Path::new(game.install_dir.as_deref().ok_or(WHERE)?);
    let folder = dir.file_name().and_then(|name| name.to_str()).ok_or(WHERE)?;
    let apps = dir.parent().and_then(Path::parent)
        .filter(|apps| apps.file_name().is_some_and(|name| name.eq_ignore_ascii_case("steamapps")))
        .ok_or(WHERE)?;
    let manifest = apps.join(format!("appmanifest_{appid}.acf"));
    if game.id != format!("steam:{appid}") || dir != apps.join("common").join(folder) { return Err(WHERE.into()); }
    // A library reached through a link, one listed twice, a record left on another drive or a paused update
    // leave Aster unsure of the copy. It then removes no file itself: Steam, which knows its own, is asked.
    let certain = dir.is_dir()
        && crate::library::steam::action_matches(appid, &manifest, crate::library::steam::InstalledAction::Remove);
    let text = std::fs::read_to_string(&manifest).map_err(|_| "This game is no longer installed".to_owned())?;
    if !steam_install_confirmed(&text, appid, folder) {
        return Err("Steam is busy with this game. Try again when it has finished".into());
    }
    // With Steam closed Aurelia removes the game itself (aurelia_library.rs); an open Steam does it.
    if certain {
        match crate::aurelia_library::uninstall(appid, &manifest) {
            crate::aurelia_library::Removal::Done => {
                // What Steam's own uninstall takes away with the game and this one left on the disk.
                for left in [apps.join("workshop").join("content").join(appid.to_string()),
                    apps.join("downloading").join(appid.to_string()), apps.join("shadercache").join(appid.to_string())] {
                    if left.is_dir() { let _ = std::fs::remove_dir_all(&left); }
                }
                let _ = std::fs::remove_file(apps.join("workshop").join(format!("appworkshop_{appid}.acf")));
                gone(app, &game.id);
                return Ok(());
            }
            crate::aurelia_library::Removal::Failed(error) => return Err(error),
            crate::aurelia_library::Removal::Declined => {}
        }
    } else {
        crate::log::info(&format!("steam uninstall appid={appid}: copy not certain (folder_present={}), left to Steam", dir.is_dir()));
    }
    let guard = crate::steam_update_client::menu_guard(appid)?;
    let outcome = tauri::async_runtime::block_on(request_uninstall(appid));
    drop(guard);
    crate::log::info(&format!("steam uninstall appid={appid} outcome={outcome:?}"));
    // Steam's own window finishes the removal: in front and followed by the pad, as for an install.
    let mut handed = false;
    match outcome {
        UninstallRequest::Accepted | UninstallRequest::Lost => {}
        // No link to Steam's page on this PC: the address every launcher uses (Playnite, Lutris).
        UninstallRequest::Unsupported => {
            crate::launcher::follow_client_window(app, &["steamwebhelper.exe", "steam.exe"], Duration::from_secs(90));
            crate::launcher::open_external(&format!("steam://uninstall/{appid}"))
                .map_err(|_| "Steam isn't ready to uninstall games for Aster right now".to_owned())?;
            crate::log::info(&format!("steam uninstall appid={appid}: handed to Steam's own window"));
            handed = true;
        }
        UninstallRequest::Prompted => {
            crate::launcher::follow_client_window(app, &["steamwebhelper.exe", "steam.exe"], Duration::from_secs(90));
            if let Some(window) = crate::steam_dialog_frame::asking_steam_window() { crate::launcher::focus_window(window); }
            crate::log::info(&format!("steam uninstall appid={appid}: Steam asks in its own window, brought in front"));
            handed = true;
        }
        UninstallRequest::Failed(_) => return Err("Steam couldn't uninstall this game".into()),
    }
    // This runs on the blocking pool. Keep the activity and any later batch items
    // pending until Steam is done, including when its initial response was lost.
    let start = Instant::now();
    let mut started = false;
    let mut absent = false;
    while start.elapsed() < STEAM_WAIT {
        std::thread::sleep(Duration::from_millis(500));
        if !apps.is_dir() { return Err(WHERE.into()); }
        let missing = matches!(manifest.try_exists(), Ok(false));
        // A record left on another drive was there before and stays: this copy's own one is the answer.
        if missing && absent && apps.is_dir() && (!certain || crate::library::steam::manifest_path(appid).is_none()) {
            gone(app, &game.id);
            return Ok(());
        }
        absent = missing;
        if let Some(state) = crate::library::steam::read_manifest(&manifest) {
            started |= state.flags & STEAM_UNINSTALLING != 0;
        }
        if !handed && !started && !absent && start.elapsed() >= STEAM_START {
            return Err("Steam didn't start uninstalling this game".into());
        }
    }
    Err("Steam is taking too long to uninstall this game".into())
}

fn gone(app: &AppHandle, id: &str) {
    crate::log::info(&format!("uninstalled {id}"));
    let _ = app.emit("game-uninstalled", id);
}

/// What a removal says when the folder isn't provably the game's: nothing was touched.
const UNVERIFIED: &str = "Installation could not be verified";
const DECLINED: &str = "Windows needs your permission for this change. Nothing was changed.";
const NOT_REMOVED: &str = "The game's own uninstaller didn't remove it";
/// After its uninstaller ended, a game's last files can take a moment to go.
const SETTLE: Duration = Duration::from_secs(60);

/// Runs a setup program that came with a game and waits for it. Windows asks for an administrator when the
/// program needs one. Its exit code, or None when it is still running after `limit`.
#[cfg(windows)]
pub(crate) fn run_installer(exe: &Path, arguments: &str, limit: Duration) -> Result<Option<u32>, String> {
    Ok(Uninstaller::open(exe, arguments)?.wait(limit))
}

/// A game's uninstaller, running. Windows asks for an administrator when the program needs one, which a
/// plain process start can't do.
#[cfg(windows)]
struct Uninstaller(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Uninstaller {
    fn open(exe: &Path, arguments: &str) -> Result<Self, String> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_CANCELLED};
        use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |text: &std::ffi::OsStr| text.encode_wide().chain([0]).collect::<Vec<u16>>();
        let (file, line) = (wide(exe.as_os_str()), wide(arguments.as_ref()));
        let folder = exe.parent().map(|folder| wide(folder.as_os_str()));
        unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
            info.lpFile = file.as_ptr();
            info.lpParameters = line.as_ptr();
            info.lpDirectory = folder.as_ref().map_or(std::ptr::null(), |folder| folder.as_ptr());
            info.nShow = SW_SHOWNORMAL;
            if ShellExecuteExW(&mut info) == 0 {
                let error = GetLastError();
                crate::log::warn(&format!("uninstaller not started, Windows error {error}"));
                return Err(if error == ERROR_CANCELLED { DECLINED } else { NOT_REMOVED }.into());
            }
            if info.hProcess.is_null() { return Err(NOT_REMOVED.into()); }
            Ok(Self(info.hProcess))
        }
    }

    /// Its exit code, or None when it is still running after `limit`.
    fn wait(&self, limit: Duration) -> Option<u32> {
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
        let mut code = 0;
        unsafe {
            (WaitForSingleObject(self.0, limit.as_millis() as u32) == WAIT_OBJECT_0 && GetExitCodeProcess(self.0, &mut code) != 0).then_some(code)
        }
    }
}

#[cfg(windows)]
impl Drop for Uninstaller {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// Andrea, 23 Dec: uninstalling The Saboteur only opened the EA app on its library. The game's own uninstaller
/// removes it without a window: the choice was already confirmed in Aster, Windows asks for its permission.
#[cfg(windows)]
fn ea(app: &AppHandle, game: &Game, exe: &Path) -> Result<(), String> {
    let folder = Path::new(game.install_dir.as_deref().ok_or("Install folder unknown")?);
    let marker = folder.join("__Installer").join("installerdata.xml");
    if !folder.is_absolute() || !marker.is_file() { return Err("Installation could not be verified".into()); }
    let running = Uninstaller::open(exe, "uninstall_game -autologging -quiet")?;
    let start = Instant::now();
    let code = running.wait(STEAM_WAIT);
    crate::log::info(&format!("uninstall {}: EA's uninstaller ended={} code={} after {} s", game.id, code.is_some(),
        code.map_or_else(|| "none".into(), |code| format!("0x{code:x}")), start.elapsed().as_secs()));
    let ended = Instant::now();
    loop {
        let volume_available = folder.ancestors().last().is_some_and(Path::is_dir);
        let playable = matches!(crate::library::external_install_state("ea", &game.source_id), crate::library::ExternalInstall::Complete);
        if crate::client_lifecycle::removed(volume_available, &marker, false, playable) {
            gone(app, &game.id);
            return Ok(());
        }
        if ended.elapsed() >= SETTLE {
            crate::log::warn(&format!("uninstall {}: still installed, playable={playable}", game.id));
            return Err(NOT_REMOVED.into());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Andrea, 23 Dec: a Ubisoft game is removed by Aster, never in Ubisoft Connect's window. The choice was already
/// confirmed in Aster. The folder is the one Connect itself records for this game and holds Connect's install
/// state; it is first renamed, which Windows refuses while any of its files is in use, so the game is either
/// left whole or removed. Connect's records of it go through Aster's elevated task (ubisoft_installs.rs).
#[cfg(windows)]
fn ubisoft(app: &AppHandle, game: &Game) -> Result<(), String> {
    use crate::ubisoft_installs::{connect_install, registered, unregister, Outcome};
    const IN_USE: &str = "Close the game first";
    let key = game.source_id.as_str();
    if !crate::playnite_catalog::valid_id("ubisoft", key) { return Err("Invalid store game".into()); }
    let text = game.install_dir.as_deref().ok_or("Install folder unknown")?.replace('/', "\\");
    let folder = std::path::PathBuf::from(text.trim_end_matches('\\'));
    if !registered(key, &folder) || !connect_install(&folder) {
        crate::log::warn(&format!("uninstall {}: the folder is not the one Ubisoft Connect records, nothing removed", game.id));
        return Err(UNVERIFIED.into());
    }
    crate::launcher::launch_windows::end_ubisoft_quiet();
    crate::ubisoft_direct::close_idle_client();
    let name = folder.file_name().ok_or(UNVERIFIED)?.to_string_lossy().into_owned();
    let aside = folder.with_file_name(format!("{name}.aster-removing"));
    if aside.exists() && std::fs::remove_dir_all(&aside).is_err() { return Err(IN_USE.into()); }
    if let Err(error) = std::fs::rename(&folder, &aside) {
        crate::log::warn(&format!("uninstall {}: the folder is in use ({:?}), nothing removed", game.id, error.kind()));
        return Err(IN_USE.into());
    }
    let start = Instant::now();
    let mut left = std::fs::remove_dir_all(&aside).is_err();
    // A file held for a moment (a scan, Connect closing): tried again before the folder is given up.
    for _ in 0..3 {
        if !left { break; }
        std::thread::sleep(Duration::from_secs(1));
        left = std::fs::remove_dir_all(&aside).is_err();
    }
    let record = unregister(key, None, &folder, "");
    crate::log::info(&format!("uninstall {}: removed by Aster in {} s, files left={left}, Connect's record removed={}", game.id,
        start.elapsed().as_secs(), match record { Outcome::Done => "yes", Outcome::NoRights => "no (no administrator rights)", Outcome::Failed => "no" }));
    gone(app, &game.id);
    Ok(())
}

/// Uninstalls a game. True when its store was opened instead, where the person finishes it.
pub fn start(app: &AppHandle, game: &Game) -> Result<bool, String> {
    crate::log::info(&format!("uninstall {}", game.id));
    #[cfg(windows)]
    if game.source == "ubisoft" {
        match ubisoft(app, game) {
            // Aster can't be sure of the folder: Ubisoft Connect's own window removes it, in front and driven
            // by mouse, keyboard or pad.
            Err(error) if error == UNVERIFIED => crate::log::info(&format!("uninstall {}: Ubisoft Connect opens instead", game.id)),
            done => return done.map(|()| false),
        }
    }
    #[cfg(windows)]
    if game.source == "ea" {
        if let Some(exe) = crate::library::ea_uninstaller(&game.source_id) { return ea(app, game, &exe).map(|()| false); }
        crate::log::info(&format!("uninstall {}: no uninstaller of its own, the EA app opens", game.id));
    }
    by_source(app, game)?;
    Ok(matches!(game.source.as_str(), "itch" | "battlenet" | "gog" | "ea" | "ubisoft" | "epic"))
}

fn by_source(app: &AppHandle, game: &Game) -> Result<(), String> {
    match game.source.as_str() {
        #[cfg(windows)]
        "gog" | "battlenet" => {
            let removal = if game.source == "gog" {crate::library::gog_removal(game)} else {crate::library::battle_removal(game)};
            // A game Battle.net records without an uninstaller in Windows: its own page in Battle.net removes it.
            if removal.is_none() && game.source == "battlenet" {
                let uid = game.source_id.clone();
                let plain = !uid.is_empty() && uid.len() <= 48 && uid.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
                if let Some(client) = crate::library::battle_client().filter(|_| plain) {
                    crate::log::info(&format!("uninstall {}: no uninstaller of its own, Battle.net opens on the game", game.id));
                    return crate::launcher::open_install_client(app, "battlenet", &client, || {
                        std::process::Command::new(&client).arg(format!("--game={uid}")).spawn().map(|_| ()).map_err(|e| e.to_string())
                    });
                }
            }
            let removal = removal.ok_or("The registered game uninstaller could not be verified")?;
            Uninstaller::open(&removal.exe, &removal.arguments)?;
            let (app,id) = (app.clone(),game.id.clone());
            std::thread::spawn(move || {
                let start = Instant::now();
                while start.elapsed() < STEAM_WAIT {
                    std::thread::sleep(Duration::from_secs(2));
                    if matches!(removal.marker.try_exists(), Ok(false)) && removal.registry.open_subkey(&removal.key)
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) { return gone(&app,&id); }
                }
            });
            Ok(())
        }
        #[cfg(windows)]
        "itch" => {
            use crate::library::{cave_state, CaveState};
            if !matches!(cave_state(&game.source_id), Some(CaveState::Playable | CaveState::Present)) {
                return Err("The itch.io installation could not be verified".into());
            }
            crate::launcher::open_external("itch://library/installed")?;
            let (app, id, game_id) = (app.clone(), game.id.clone(), game.source_id.clone());
            std::thread::spawn(move || {
                let start = Instant::now();
                while start.elapsed() < STEAM_WAIT {
                    std::thread::sleep(Duration::from_secs(2));
                    if cave_state(&game_id) == Some(CaveState::Absent) { return gone(&app, &id); }
                }
            });
            Ok(())
        }
        #[cfg(windows)]
        "ea" | "ubisoft" => {
            let source=game.source.clone();
            let key=game.source_id.clone();
            if !crate::playnite_catalog::valid_id(&source,&key){return Err("Invalid store game".into())}
            let folder=std::path::PathBuf::from(game.install_dir.as_ref().ok_or("Install folder unknown")?);
            if !folder.is_absolute() || !folder.is_dir() ||
                !matches!(crate::library::external_install_state(&source,&key),crate::library::ExternalInstall::Complete){
                return Err("Installation could not be verified".into());
            }
            let marker=if source=="ea"{folder.join("__Installer").join("installerdata.xml")}else{folder.clone()};
            let url=if source=="ea"{"origin2://library/open".to_owned()}else{format!("uplay://uninstall/{key}")};
            // Andrea, 18 Dec: the store's window where the uninstall is confirmed opens like a game's setup window
            // (framed, pad as mouse and keyboard), for Ubisoft Connect and any other launcher that asks for it.
            if source=="ubisoft" {
                crate::launcher::launch_windows::end_ubisoft_quiet();
                crate::launcher::follow_client_window(app,&["UbisoftConnect.exe","upc.exe","uplay.exe"],Duration::from_secs(20));
            } else {
                crate::launcher::follow_client_window(app,&["EADesktop.exe","EALauncher.exe"],Duration::from_secs(20));
            }
            crate::launcher::open_external(&url)?;
            let (app,id)=(app.clone(),game.id.clone());
            std::thread::spawn(move||{
                let start=Instant::now();
                while start.elapsed()<STEAM_WAIT {
                    std::thread::sleep(Duration::from_secs(5));
                    let registry_absent=source=="ubisoft" && winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
                        .open_subkey_with_flags(format!(r"SOFTWARE\Ubisoft\Launcher\Installs\{key}"),winreg::enums::KEY_READ|winreg::enums::KEY_WOW64_32KEY)
                        .is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound);
                    let volume_available=folder.ancestors().last().is_some_and(|drive|drive.is_dir());
                    let playable=matches!(crate::library::external_install_state(&source,&key),crate::library::ExternalInstall::Complete);
                    if crate::client_lifecycle::removed(volume_available,&marker,registry_absent,playable) {
                        return gone(&app,&id);
                    }
                }
            });
            Ok(())
        }
        // A game Epic's launcher installed (Aster's own installs never come here). The launcher has no address
        // that removes one game: its library opens in front, where the player removes it, and Aster waits for
        // the game to go, as Playnite does. Without the launcher nothing changes.
        #[cfg(windows)]
        "epic" if crate::external_installs::protocol_available("com.epicgames.launcher") => {
            let key = game.source_id.clone();
            let folder = std::path::PathBuf::from(game.install_dir.as_ref().ok_or("Install folder unknown")?);
            if !folder.is_absolute() || !folder.is_dir()
                || !matches!(crate::library::external_install_state("epic", &key), crate::library::ExternalInstall::Complete) {
                return Err("Installation could not be verified".into());
            }
            crate::launcher::follow_client_window(app, &["EpicGamesLauncher.exe"], Duration::from_secs(20));
            crate::launcher::open_external("com.epicgames.launcher://store/library")?;
            crate::log::info(&format!("uninstall {}: Epic's launcher opens on its library", game.id));
            let (app, id) = (app.clone(), game.id.clone());
            std::thread::spawn(move || {
                let start = Instant::now();
                while start.elapsed() < STEAM_WAIT {
                    std::thread::sleep(Duration::from_secs(5));
                    let volume_available = folder.ancestors().last().is_some_and(|drive| drive.is_dir());
                    let playable = matches!(crate::library::external_install_state("epic", &key), crate::library::ExternalInstall::Complete);
                    // The launcher's own record of the game is the registration: once it is gone the game is.
                    if crate::client_lifecycle::removed(volume_available, &folder, true, playable) { return gone(&app, &id); }
                }
            });
            Ok(())
        }
        "xbox" => remove_package(&game.source_id).map(|_| gone(app, &game.id)),
        #[cfg(windows)]
        "steam" => steam(app, game).inspect_err(|error| {
            // Steam's explicit replies are logged by steam(). Cover the
            // checks before and after the request without logging error text.
            if let Some(reason) = incomplete_removal(error) {
                if let Some(id) = game.id.strip_prefix("steam:").and_then(|id| id.parse::<u32>().ok()) {
                    if id > 0 && game.id == format!("steam:{id}") {
                        crate::log::warn(&format!("Steam uninstall incomplete steam:{id}: {reason}"));
                    }
                }
            }
        }),
        _ => Err("Aster can only uninstall Xbox and Steam games for now".into()),
    }
}

#[cfg(windows)]
fn incomplete_removal(error: &str) -> Option<&'static str> {
    Some(match error {
        WHERE | "This game is no longer installed" => "unverified",
        "Steam is busy" | "Steam is busy with this game. Try again when it has finished" => "busy",
        "Return to Aster to continue" => "host-unavailable",
        "Steam didn't start uninstalling this game" => "not-started",
        "Steam is taking too long to uninstall this game" => "timeout",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn steam_uninstall_unconfirmed_checks_do_not_repeat_replies_or_copy_errors() {
        assert_eq!(incomplete_removal(WHERE), Some("unverified"));
        assert_eq!(incomplete_removal("Steam is busy"), Some("busy"));
        assert_eq!(incomplete_removal("Return to Aster to continue"), Some("host-unavailable"));
        assert_eq!(incomplete_removal("Steam didn't start uninstalling this game"), Some("not-started"));
        assert_eq!(incomplete_removal("Steam is taking too long to uninstall this game"), Some("timeout"));
        assert_eq!(incomplete_removal("Steam couldn't uninstall this game"), None);
        assert_eq!(incomplete_removal("file C:\\Users\\private"), None);
    }

    #[test]
    fn one_removal_per_steam_game_at_a_time() {
        let first = SteamRemoval::claim(4_000_001).unwrap();
        std::thread::spawn(|| {
            assert!(SteamRemoval::claim(4_000_001).is_none());
            assert!(SteamRemoval::claim(4_000_002).is_some());
        }).join().unwrap();
        assert!(SteamRemoval::claim(4_000_001).is_none());
        drop(first);
        assert!(SteamRemoval::claim(4_000_001).is_some());
    }

    #[test]
    fn steam_uninstall_needs_the_exact_idle_install() {
        let manifest = |id: u32, flags: u32, dir: &str| format!(r#""AppState" {{ "appid" "{id}" "StateFlags" "{flags}" "installdir" "{dir}" }}"#);
        assert!(steam_install_confirmed(&manifest(570, 4, "dota 2 beta"), 570, "dota 2 beta"));
        assert!(steam_install_confirmed(&manifest(570, 4, "Dota 2 Beta"), 570, "dota 2 beta"));
        // Update queued or paused: still uninstallable, as in Steam.
        assert!(steam_install_confirmed(&manifest(570, 6, "dota 2 beta"), 570, "dota 2 beta"));
        assert!(steam_install_confirmed(&manifest(570, 1542, "dota 2 beta"), 570, "dota 2 beta"));
        assert!(!steam_install_confirmed(&manifest(571, 4, "dota 2 beta"), 570, "dota 2 beta"));
        assert!(!steam_install_confirmed(&manifest(570, 4, "other"), 570, "dota 2 beta"));
        assert!(!steam_install_confirmed(&manifest(570, 2, "dota 2 beta"), 570, "dota 2 beta"));
        for busy in [64, 256, 2048, 4096, 65536, 131072] {
            assert!(!steam_install_confirmed(&manifest(570, 4 | busy, "dota 2 beta"), 570, "dota 2 beta"), "{busy}");
        }
        assert!(!steam_install_confirmed("not a manifest", 570, "dota 2 beta"));
        assert_eq!(steam_flags(&format!("\u{feff}{}", manifest(570, 2052, "x"))).map(|(_, f, _)| f & STEAM_UNINSTALLING), Some(2048));
    }

    #[test]
    fn checks_package_names() {
        assert!(checked("CRITICALREFLEX.Mouthwashing_20ymd9g5r2c54").is_ok());
        assert!(checked("x'; Remove-Item C:\\").is_err());
        assert!(checked("").is_err());
    }
}
