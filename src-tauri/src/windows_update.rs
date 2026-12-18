//! Windows Update inside Settings: what is waiting, split into Windows' own updates and drivers,
//! and one install that runs in an elevated copy of Aster (Windows asks for consent once).

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

mod amd;

/// The startup log needs only model names, independent of the Windows Update service.
#[cfg(windows)]
pub(crate) fn present_gpu_models() -> Vec<String> {
    amd::pci_adapters().unwrap_or_default().into_iter().map(|adapter| adapter.name).collect()
}

const UNAVAILABLE: &str = "Windows Update is unavailable";
const OPEN_ERROR: &str = "Could not open Windows Update";
const INSTALL_ERROR: &str = "Could not start installing Windows updates";
const INSTALL_DECLINED: &str = "Windows did not get permission to install updates";
const INSTALL_BUSY: &str = "An update is already being installed";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsUpdateStatus {
    updates: Vec<AvailableUpdate>,
    restart_required: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AvailableUpdate {
    id: String,
    title: String,
    /// Windows files drivers apart and leaves them optional; so does the page.
    driver: bool,
    provider: Option<String>,
    article: Option<String>,
}

/// What the elevated copy writes while it works, and the page reads back.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct InstallProgress {
    pid: u32,
    total: u32,
    index: u32,
    title: String,
    /// "search", "download", "install" or "done".
    phase: String,
    installed: u32,
    failed: u32,
    restart_required: bool,
    #[serde(default)]
    running: bool,
}

fn progress_path() -> std::path::PathBuf {
    std::env::temp_dir().join("aster-windows-update.json")
}

fn valid_id(id: &str) -> bool {
    id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

async fn on_own_thread<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // A thread of its own: pool threads are shared, and one left in a single-threaded COM
        // apartment by other work would refuse the multithreaded one WUA is used from here.
        std::thread::spawn(work).join().map_err(|_| UNAVAILABLE.to_owned())?
    }).await.map_err(|_| UNAVAILABLE.to_owned())?
}

#[tauri::command]
pub async fn windows_update_status() -> Result<WindowsUpdateStatus, String> {
    #[cfg(windows)]
    return on_own_thread(native::status).await;
    #[cfg(not(windows))]
    Err(UNAVAILABLE.into())
}

/// Starts the install of every Windows update plus the drivers the player ticked.
#[tauri::command]
pub async fn windows_update_install(drivers: Vec<String>) -> Result<(), String> {
    if drivers.len() > 64 || !drivers.iter().all(|id| valid_id(id)) { return Err(INSTALL_ERROR.into()); }
    #[cfg(windows)]
    return on_own_thread(move || native::start_install(&drivers)).await;
    #[cfg(not(windows))]
    Err(INSTALL_ERROR.into())
}

#[tauri::command]
pub async fn amd_driver_available() -> Result<bool, String> {
    #[cfg(windows)]
    return on_own_thread(|| amd::adapters().map(|adapters| !adapters.is_empty()).map_err(|_| UNAVAILABLE.into())).await;
    #[cfg(not(windows))]
    Ok(false)
}

#[tauri::command]
pub async fn amd_driver_inventory() -> Result<Vec<amd::Installed>, String> {
    #[cfg(windows)]
    return on_own_thread(|| amd::adapters().map(|adapters| amd::installed(&adapters)).map_err(|_| UNAVAILABLE.into())).await;
    #[cfg(not(windows))]
    Ok(Vec::new())
}

#[tauri::command]
pub fn windows_update_progress() -> Option<InstallProgress> {
    let mut progress: InstallProgress = serde_json::from_slice(&std::fs::read(progress_path()).ok()?).ok()?;
    #[cfg(windows)]
    { progress.running = progress.phase != "done" && native::alive(progress.pid); }
    Some(progress)
}

#[tauri::command]
pub async fn windows_update_open(app: AppHandle) -> Result<(), String> {
    #[cfg(windows)]
    return crate::launcher::open_external_window(app, "ms-settings:windowsupdate".into()).await.map_err(|error| {
        crate::log::warn(&format!("Windows Update Settings: {error}"));
        OPEN_ERROR.to_owned()
    });
    #[cfg(not(windows))]
    {
        let _ = app;
        Err(OPEN_ERROR.into())
    }
}

/// `aster.exe --install-windows-updates [driver ids]`, elevated: downloads and installs, one update
/// at a time so the page can say which one, and leaves the outcome in the progress file.
pub fn install_from_command_line() {
    #[cfg(windows)]
    {
        let drivers: Vec<String> = std::env::args().skip(2).filter(|id| valid_id(id)).collect();
        native::install(&drivers);
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::{os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle}, sync::Mutex};
    use windows::{
        core::{Interface, BSTR, Result as WinResult},
        Win32::{
            Foundation::{VARIANT_FALSE, VARIANT_TRUE},
            System::{
                Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
                UpdateAgent::{
                    ISystemInformation, IUpdate, IUpdateCollection, IUpdateSearcher, IUpdateSession,
                    IWindowsDriverUpdate, SystemInformation, UpdateCollection, UpdateSession,
                    orcSucceeded, orcSucceededWithErrors, utDriver,
                },
            },
        },
    };

    const CHECK_ERROR: &str = "Could not check for Windows updates";
    const WAITING: &str = "IsInstalled=0 and IsHidden=0";
    static INSTALL_START: Mutex<Option<OwnedHandle>> = Mutex::new(None);

    struct Com;
    impl Com {
        fn initialize() -> WinResult<Self> {
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
            Ok(Self)
        }
    }
    impl Drop for Com {
        fn drop(&mut self) { unsafe { CoUninitialize() }; }
    }

    fn log_error(context: &str, error: &windows::core::Error) {
        crate::log::warn(&format!("Windows Update {context}: HRESULT {:08X}", error.code().0 as u32));
    }

    fn restart_required() -> WinResult<bool> {
        unsafe {
            let system: ISystemInformation = CoCreateInstance(&SystemInformation, None, CLSCTX_INPROC_SERVER)?;
            Ok(system.RebootRequired()?.0 != 0)
        }
    }

    fn session() -> WinResult<IUpdateSession> {
        unsafe {
            let session: IUpdateSession = CoCreateInstance(&UpdateSession, None, CLSCTX_INPROC_SERVER)?;
            session.SetClientApplicationID(&BSTR::from("Aster"))?;
            Ok(session)
        }
    }

    /// Asks Microsoft first; without a connection, what Windows already knows is still worth showing.
    fn waiting(searcher: &IUpdateSearcher) -> WinResult<Vec<IUpdate>> {
        unsafe {
            searcher.SetCanAutomaticallyUpgradeService(VARIANT_FALSE)?;
            let mut found = None;
            for online in [VARIANT_TRUE, VARIANT_FALSE] {
                searcher.SetOnline(online)?;
                match searcher.Search(&BSTR::from(WAITING)) {
                    Ok(result) => { found = Some(result); break; }
                    Err(error) if online == VARIANT_TRUE => log_error("online search", &error),
                    Err(error) => return Err(error),
                }
            }
            let updates = found.expect("the offline search returns or fails").Updates()?;
            (0..updates.Count()?).map(|index| updates.get_Item(index)).collect()
        }
    }

    fn is_driver(update: &IUpdate) -> bool {
        unsafe { update.Type().map(|kind| kind == utDriver).unwrap_or(false) }
    }

    fn describe(update: &IUpdate) -> WinResult<AvailableUpdate> {
        unsafe {
            let driver = is_driver(update);
            let provider = driver.then(|| update.cast::<IWindowsDriverUpdate>().ok()?.DriverManufacturer().ok())
                .flatten().map(|name| name.to_string()).filter(|name| !name.trim().is_empty());
            let article = update.KBArticleIDs().ok().and_then(|ids| (ids.Count().ok()? > 0).then(|| ids.get_Item(0).ok()).flatten())
                .map(|id| format!("KB{id}"));
            Ok(AvailableUpdate {
                id: update.Identity()?.UpdateID()?.to_string(),
                title: update.Title()?.to_string(),
                driver, provider, article,
            })
        }
    }

    pub fn status() -> Result<WindowsUpdateStatus, String> {
        let _com = Com::initialize().map_err(|error| { log_error("COM", &error); UNAVAILABLE.to_owned() })?;
        let searcher = session().and_then(|session| unsafe { session.CreateUpdateSearcher() })
            .map_err(|error| { log_error("session", &error); UNAVAILABLE.to_owned() })?;
        let updates = waiting(&searcher).map_err(|error| { log_error("search", &error); CHECK_ERROR.to_owned() })?;
        Ok(WindowsUpdateStatus {
            updates: updates.iter().filter_map(|update| describe(update).ok()).collect(),
            restart_required: restart_required().map_err(|error| log_error("reboot status", &error)).unwrap_or(false),
        })
    }

    pub fn alive(pid: u32) -> bool {
        use windows_sys::Win32::{Foundation::{CloseHandle, WAIT_TIMEOUT}, System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE}};
        unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if process.is_null() { return false; }
            let running = WaitForSingleObject(process, 0) == WAIT_TIMEOUT;
            CloseHandle(process);
            running
        }
    }

    pub fn start_install(drivers: &[String]) -> Result<(), String> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::{
            Foundation::{GetLastError, ERROR_CANCELLED, WAIT_TIMEOUT},
            System::Threading::WaitForSingleObject,
            UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
        };
        let mut pending = match INSTALL_START.try_lock() {
            Ok(pending) => pending,
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Err(INSTALL_BUSY.into()),
        };
        let started = pending.as_ref().is_some_and(|handle| unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } == WAIT_TIMEOUT);
        if started || super::windows_update_progress().is_some_and(|progress| progress.running) {
            return Err(INSTALL_BUSY.into());
        }
        *pending = None;
        let wide = |text: &std::ffi::OsStr| text.encode_wide().chain([0]).collect::<Vec<u16>>();
        let exe = std::env::current_exe().map_err(|_| INSTALL_ERROR.to_owned())?;
        let (file, verb) = (wide(exe.as_os_str()), wide("runas".as_ref()));
        let arguments = wide(format!("--install-windows-updates {}", drivers.join(" ")).as_ref());
        let _ = std::fs::remove_file(progress_path());
        unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            info.lpParameters = arguments.as_ptr();
            if ShellExecuteExW(&mut info) == 0 {
                let declined = GetLastError() == ERROR_CANCELLED;
                crate::log::warn(&format!("Windows Update install: not started, declined={declined}"));
                return Err(if declined { INSTALL_DECLINED } else { INSTALL_ERROR }.into());
            }
            if !info.hProcess.is_null() { *pending = Some(OwnedHandle::from_raw_handle(info.hProcess)); }
        }
        crate::log::info("Windows Update install: elevated helper started");
        Ok(())
    }

    // Both helper verbs share one machine-wide installer slot. Only the owner writes progress.
    struct InstallSlot(OwnedHandle);
    impl InstallSlot {
        fn try_take() -> Option<Self> {
            use windows_sys::Win32::{Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0}, System::Threading::{CreateMutexW, WaitForSingleObject}};
            let name: Vec<_> = "Global\\LoZazaMastro.Aster.WindowsUpdateInstall".encode_utf16().chain([0]).collect();
            let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            if handle.is_null() { return None; }
            let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
            match unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } {
                WAIT_OBJECT_0 | WAIT_ABANDONED => Some(Self(handle)),
                _ => None,
            }
        }
    }
    impl Drop for InstallSlot {
        fn drop(&mut self) { unsafe { windows_sys::Win32::System::Threading::ReleaseMutex(self.0.as_raw_handle()); } }
    }

    fn report(progress: &InstallProgress) {
        let (path, draft) = (progress_path(), progress_path().with_extension("tmp"));
        if serde_json::to_vec(progress).ok().and_then(|json| std::fs::write(&draft, json).ok()).is_some() {
            let _ = std::fs::rename(draft, path);
        }
    }

    fn only(update: &IUpdate) -> WinResult<IUpdateCollection> {
        unsafe {
            let collection: IUpdateCollection = CoCreateInstance(&UpdateCollection, None, CLSCTX_INPROC_SERVER)?;
            collection.Add(update)?;
            Ok(collection)
        }
    }

    /// True when the update went in; the second value says whether it wants a restart.
    fn install_one(session: &IUpdateSession, update: &IUpdate, progress: &mut InstallProgress) -> WinResult<(bool, bool)> {
        unsafe {
            if update.EulaAccepted()?.0 == 0 { update.AcceptEula()?; }
            let done = |code| code == orcSucceeded || code == orcSucceededWithErrors;
            if update.IsDownloaded()?.0 == 0 {
                progress.phase = "download".into();
                report(progress);
                let downloader = session.CreateUpdateDownloader()?;
                downloader.SetUpdates(&only(update)?)?;
                if !done(downloader.Download()?.ResultCode()?) { return Ok((false, false)); }
            }
            progress.phase = "install".into();
            report(progress);
            let installer = session.CreateUpdateInstaller()?;
            installer.SetUpdates(&only(update)?)?;
            let result = installer.Install()?;
            Ok((done(result.ResultCode()?), result.RebootRequired()?.0 != 0))
        }
    }

    pub fn install(drivers: &[String]) {
        let Some(_slot) = InstallSlot::try_take() else { return };
        let mut progress = InstallProgress { pid: std::process::id(), phase: "search".into(), ..Default::default() };
        report(&progress);
        let outcome = (|| -> WinResult<()> {
            let _com = Com::initialize()?;
            let session = session()?;
            let chosen: Vec<IUpdate> = waiting(&unsafe { session.CreateUpdateSearcher() }?)?.into_iter().filter(|update| {
                !is_driver(update) || unsafe { update.Identity().and_then(|identity| identity.UpdateID()) }
                    .is_ok_and(|id| drivers.iter().any(|wanted| wanted.eq_ignore_ascii_case(&id.to_string())))
            }).collect();
            progress.total = chosen.len() as u32;
            for (index, update) in chosen.iter().enumerate() {
                progress.index = index as u32 + 1;
                progress.title = unsafe { update.Title() }.map(|title| title.to_string()).unwrap_or_default();
                match install_one(&session, update, &mut progress) {
                    Ok((true, restart)) => { progress.installed += 1; progress.restart_required |= restart; }
                    Ok((false, _)) => progress.failed += 1,
                    Err(error) => { log_error(&format!("install of {}", progress.title), &error); progress.failed += 1; }
                }
            }
            Ok(())
        })();
        if let Err(error) = outcome {
            log_error("install", &error);
            progress.failed = progress.failed.max(1);
        }
        progress.restart_required |= restart_required().unwrap_or(false);
        progress.phase = "done".into();
        report(&progress);
        crate::log::info(&format!("Windows Update install: installed={} failed={} restart={}", progress.installed, progress.failed, progress.restart_required));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_update_identifiers_reach_the_command_line() {
        assert!(valid_id("0f8fad5b-d9cb-469f-a165-70867728950e"));
        assert!(!valid_id("0f8fad5b-d9cb-469f-a165-70867728950e\" /x"));
        assert!(!valid_id("--shell"));
    }

    #[test]
    fn progress_survives_the_file() {
        let written = InstallProgress { pid: 7, total: 3, index: 2, title: "KB".into(), phase: "install".into(), ..Default::default() };
        let read: InstallProgress = serde_json::from_slice(&serde_json::to_vec(&written).unwrap()).unwrap();
        assert_eq!((read.index, read.total, read.phase.as_str(), read.running), (2, 3, "install", false));
    }
}
