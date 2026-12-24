//! The two drivers behind «Use controller as Xbox One controller»: whether each is installed, the package
//! Aster installs for it and its checks, and the one elevated step that hands it to Windows
//! (Settings > Devices > Controller drivers, and the setup).
//!
//! Xbox One: the VHF gamepad driver of libvirtualgamepad (MIT). The project's own releases carry a catalog
//! that is not signed: whoever ships the driver signs it. The driver and its INF are downloaded from that
//! release; the catalog signed by SignPath Foundation for those very files comes with Aster.
//! Xbox 360: the USB/IP host controller of usbip-win2 (BSD-2), signed by Microsoft. The project publishes it
//! only inside its own setup program, which also installs tools and a scheduled task, so the six signed
//! files come with Aster instead.
//!
//! Nothing here adds a certificate, turns test signing on or leaves a service or a task behind.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};

const DOWNLOAD_ERROR: &str = "The driver could not be downloaded";
const VERIFY_ERROR: &str = "The driver package failed its checks and was not installed";
const DECLINED: &str = "Windows did not get permission to install the driver";
const INSTALL_ERROR: &str = "The driver could not be installed";
const BUSY_ERROR: &str = "A driver is already being installed";
const UNSUPPORTED: &str = "This driver is not available for this PC";

/// libvirtualgamepad v0.1.0-beta.10: driver 0.1.0.92, the version the signed catalog was made for.
const VHF_ARCHIVE: &str = "https://github.com/Nonary/libvirtualgamepad/releases/download/v0.1.0-beta.10/libvirtualgamepad-0.1.0-beta.10-windows-x64.zip";
const VHF_ARCHIVE_SIZE: u64 = 554_143;
const VHF_ARCHIVE_SHA256: &str = "650cf8281d95d1fb9388f8117cadeab195727e3dcb4105607df45080b15d312c";

/// One file of a driver package, as Aster expects it byte for byte.
struct Pin {
    name: &'static str,
    sha256: &'static str,
    /// Carries its own Authenticode signature. The others are vouched for by the signed catalog.
    signed: bool,
    /// Where the file is inside the downloaded archive; None when it comes with Aster.
    entry: Option<&'static str>,
}

const VHF_FILES: [Pin; 3] = [
    Pin { name: "VibeshineVhfGamepad.cat", sha256: "a7f12837570795b493cbda225e9153a8941d5b84bfe8820daf7739f98c988f57", signed: true, entry: None },
    Pin { name: "VibeshineVhfGamepad.dll", sha256: "d5075fc7f74e9c7ebe6abc46b4db9a6ae690885315ea9538ec3610891dbc676b", signed: false,
        entry: Some("driver/VibeshineVhfGamepad.dll") },
    Pin { name: "VibeshineVhfGamepad.inf", sha256: "01fe8a807b0f19c8b10854d24ccd0d46c5320a1705c16a3c44b0c304dbdcf48d", signed: false,
        entry: Some("driver/VibeshineVhfGamepad.inf") },
];

/// usbip-win2 v.0.9.8.1 (driver 12.1.30.403), the files inside USBip-0.9.8.1-x64.exe.
const USBIP_FILES: [Pin; 6] = [
    Pin { name: "usbip2_filter.cat", sha256: "f259d60bdb5ad9d7a976418bfc9156b788dfcec9b67c8d05d036eb03fb18ffe1", signed: true, entry: None },
    Pin { name: "usbip2_filter.sys", sha256: "b93a5fc3c23d56f9b49634742374e32f269e53f764caa2d5fcb43e3259f7eced", signed: true, entry: None },
    Pin { name: "usbip2_filter.inf", sha256: "b7fe01b04793d2f83cf3407601f2c835f1a10c2618e32a52c8fdef1da6b79bff", signed: false, entry: None },
    Pin { name: "usbip2_ude.cat", sha256: "84dd6cc5985857adf1514a9ee202210ff3ee1384c9be40fd49d6810e23e25f3a", signed: true, entry: None },
    Pin { name: "usbip2_ude.sys", sha256: "abd4fc43dce40e027e4acc884cbfe92433e026206f6565c5ee5284a39441169a", signed: true, entry: None },
    Pin { name: "usbip2_ude.inf", sha256: "1ae9e8dc497929de1a6be1291ae1dca6a19e7fd6c0351e8c266f65dd91f15073", signed: false, entry: None },
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    XboxOne,
    Xbox360,
}

impl Kind {
    const ALL: [Kind; 2] = [Kind::XboxOne, Kind::Xbox360];

    fn id(self) -> &'static str {
        match self { Kind::XboxOne => "xbox-one", Kind::Xbox360 => "xbox-360" }
    }

    fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.id() == id)
    }

    fn files(self) -> &'static [Pin] {
        match self { Kind::XboxOne => &VHF_FILES, Kind::Xbox360 => &USBIP_FILES }
    }

    /// Who must have signed the package, as the certificate names them.
    fn signer(self) -> &'static str {
        match self { Kind::XboxOne => "SignPath Foundation", Kind::Xbox360 => "Microsoft Windows Hardware Compatibility Publisher" }
    }

    /// The INF files in the order Windows gets them: the hub filter before the controller it sits on.
    fn infs(self) -> &'static [&'static str] {
        match self { Kind::XboxOne => &["VibeshineVhfGamepad.inf"], Kind::Xbox360 => &["usbip2_filter.inf", "usbip2_ude.inf"] }
    }

    fn hardware_id(self) -> &'static str {
        match self { Kind::XboxOne => r"ROOT\VIBESHINEVIRTUALGAMEPAD", Kind::Xbox360 => r"ROOT\USBIP_WIN2\UDE" }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DriverStatus {
    id: &'static str,
    /// "installed": Aster can open it now. "restart": Windows has it, but it does not answer yet. "missing".
    state: &'static str,
    version: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    id: &'static str,
    /// "download", "verify", "consent" or "install".
    phase: &'static str,
    received: u64,
    total: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallOutcome {
    status: DriverStatus,
    restart_required: bool,
}

static INSTALLING: AtomicBool = AtomicBool::new(false);
static LAST: Mutex<Option<Vec<DriverStatus>>> = Mutex::new(None);

/// Whether Aster can use the driver right now.
pub(crate) fn usable(kind: Kind) -> bool {
    #[cfg(windows)]
    return native::interface_path(kind).is_some();
    #[cfg(not(windows))]
    { let _ = kind; false }
}

fn status(kind: Kind) -> DriverStatus {
    #[cfg(windows)]
    {
        if let Some(path) = native::interface_path(kind) {
            return DriverStatus { id: kind.id(), state: "installed", version: native::driver_version(&path) };
        }
        let state = if native::root_device_present(kind) { "restart" } else { "missing" };
        DriverStatus { id: kind.id(), state, version: None }
    }
    #[cfg(not(windows))]
    DriverStatus { id: kind.id(), state: "missing", version: None }
}

/// Reads both drivers and writes to the log what changed since the last reading; everything the first time.
fn read_all() -> Vec<DriverStatus> {
    let all: Vec<_> = Kind::ALL.into_iter().map(status).collect();
    let mut last = LAST.lock().unwrap_or_else(|error| error.into_inner());
    for (index, now) in all.iter().enumerate() {
        if last.as_ref().and_then(|before| before.get(index)) != Some(now) {
            crate::log::info(&format!("controller driver {}: {}{}", now.id, now.state,
                now.version.as_deref().map(|version| format!(", version {version}")).unwrap_or_default()));
        }
    }
    *last = Some(all.clone());
    all
}

/// At startup, off the main thread: device queries can take a moment on a busy PC.
pub(crate) fn log_at_startup() {
    let _ = std::thread::Builder::new().name("controller-drivers".into()).spawn(|| { read_all(); });
}

#[tauri::command]
pub async fn controller_drivers_status() -> Vec<DriverStatus> {
    tauri::async_runtime::spawn_blocking(read_all).await.unwrap_or_default()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Every file is the pinned one, and each signed file has a valid signature of the expected signer.
/// `log` is off in the elevated copy, which leaves the log to the Aster that started it.
fn verify(kind: Kind, dir: &Path, log: bool) -> Result<(), String> {
    for pin in kind.files() {
        let path = dir.join(pin.name);
        let bytes = std::fs::read(&path).map_err(|_| format!("{} is missing", pin.name))?;
        if sha256(&bytes) != pin.sha256 { return Err(format!("{} is not the pinned file", pin.name)); }
        if !pin.signed { continue; }
        #[cfg(windows)]
        {
            let signer = native::signer(&path).map_err(|code| format!("{} has no valid signature (0x{code:08x})", pin.name))?;
            if log { crate::log::info(&format!("controller driver {}: {} signed by {signer}", kind.id(), pin.name)); }
            if signer != kind.signer() { return Err(format!("{} is signed by {signer}, not by {}", pin.name, kind.signer())); }
        }
    }
    let _ = log;
    Ok(())
}

fn stage_dir(kind: Kind) -> PathBuf {
    std::env::temp_dir().join("aster-controller-driver").join(kind.id())
}

/// Puts the whole package in one folder and returns it: the files that come with Aster as they are, the
/// others from the project's pinned release. Checked before it is returned; never installed otherwise.
async fn prepare(kind: Kind, resources: &Path, log: bool, progress: impl Fn(&'static str, u64, u64)) -> Result<PathBuf, &'static str> {
    let bundled = resources.join(kind.id());
    let dir = if kind.files().iter().all(|pin| pin.entry.is_none()) { bundled } else {
        let dir = stage_dir(kind);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|_| INSTALL_ERROR)?;
        progress("download", 0, VHF_ARCHIVE_SIZE);
        let archive = download(log, |received| progress("download", received, VHF_ARCHIVE_SIZE)).await?;
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).map_err(|_| VERIFY_ERROR)?;
        for pin in kind.files() {
            let target = dir.join(pin.name);
            let Some(entry) = pin.entry else {
                std::fs::copy(bundled.join(pin.name), &target).map_err(|_| VERIFY_ERROR)?;
                continue;
            };
            let mut bytes = Vec::new();
            let mut file = zip.by_name(entry).map_err(|_| VERIFY_ERROR)?;
            // The pinned files are small; anything larger is not them.
            std::io::Read::read_to_end(&mut std::io::Read::take(&mut file, 8 << 20), &mut bytes).map_err(|_| VERIFY_ERROR)?;
            std::fs::write(&target, bytes).map_err(|_| INSTALL_ERROR)?;
        }
        dir
    };
    progress("verify", 0, 0);
    verify(kind, &dir, log).map_err(|reason| {
        if log { crate::log::warn(&format!("controller driver {}: package refused: {reason}", kind.id())); }
        VERIFY_ERROR
    })?;
    if log { crate::log::info(&format!("controller driver {}: package verified", kind.id())); }
    Ok(dir)
}

async fn download(log: bool, received: impl Fn(u64)) -> Result<Vec<u8>, &'static str> {
    use futures::StreamExt;
    let fail = |reason: String| {
        if log { crate::log::warn(&format!("controller driver xbox-one: download failed: {reason}")); }
        DOWNLOAD_ERROR
    };
    let client = reqwest::Client::builder().https_only(true).user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(15)).timeout(std::time::Duration::from_secs(180))
        .build().map_err(|error| fail(error.to_string()))?;
    if log { crate::log::info("controller driver xbox-one: downloading libvirtualgamepad v0.1.0-beta.10"); }
    let reply = client.get(VHF_ARCHIVE).send().await.and_then(reqwest::Response::error_for_status)
        .map_err(|error| fail(error.without_url().to_string()))?;
    if reply.content_length().is_some_and(|length| length != VHF_ARCHIVE_SIZE) { return Err(fail("unexpected size".into())); }
    let mut bytes = Vec::with_capacity(VHF_ARCHIVE_SIZE as usize);
    let mut stream = reply.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| fail(error.without_url().to_string()))?;
        if bytes.len() + chunk.len() > VHF_ARCHIVE_SIZE as usize { return Err(fail("unexpected size".into())); }
        bytes.extend_from_slice(&chunk);
        received(bytes.len() as u64);
    }
    if sha256(&bytes) != VHF_ARCHIVE_SHA256 {
        if log { crate::log::warn("controller driver xbox-one: the downloaded archive is not the pinned release"); }
        return Err(VERIFY_ERROR);
    }
    if log { crate::log::info("controller driver xbox-one: download complete, SHA-256 matches the pinned release"); }
    Ok(bytes)
}

/// Downloads what is missing, checks the package, then asks Windows once for permission and installs it.
#[tauri::command]
pub async fn controller_driver_install(app: AppHandle, id: String) -> Result<InstallOutcome, String> {
    let kind = Kind::parse(&id).ok_or(INSTALL_ERROR)?;
    if INSTALLING.swap(true, Ordering::AcqRel) { return Err(BUSY_ERROR.into()); }
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) { INSTALLING.store(false, Ordering::Release); }
    }
    let _done = Done;
    #[cfg(windows)]
    {
        if !native::supported() {
            crate::log::warn(&format!("controller driver {}: this Windows cannot take it", kind.id()));
            return Err(UNSUPPORTED.into());
        }
        let resources = app.path().resource_dir().map_err(|_| INSTALL_ERROR)?.join("ControllerDrivers");
        let tell = |phase: &'static str, received: u64, total: u64| {
            let _ = app.emit("controller-driver-progress", Progress { id: kind.id(), phase, received, total });
        };
        crate::log::info(&format!("controller driver {}: install requested", kind.id()));
        let dir = prepare(kind, &resources, true, tell).await?;
        tell("consent", 0, 0);
        let events = app.clone();
        let code = tauri::async_runtime::spawn_blocking(move || native::elevate(kind, &dir, || {
            let _ = events.emit("controller-driver-progress", Progress { id: kind.id(), phase: "install", received: 0, total: 0 });
        })).await.map_err(|_| INSTALL_ERROR)?;
        let _ = std::fs::remove_dir_all(stage_dir(kind));
        let code = match code {
            Ok(code) => code,
            Err(declined) => {
                crate::log::warn(&format!("controller driver {}: elevation {}, nothing was changed", kind.id(),
                    if declined { "refused by the person" } else { "could not start" }));
                return Err(if declined { DECLINED } else { INSTALL_ERROR }.into());
            }
        };
        let status = tauri::async_runtime::spawn_blocking(read_all).await.ok()
            .and_then(|all| all.into_iter().find(|status| status.id == kind.id())).ok_or(INSTALL_ERROR)?;
        crate::log::info(&format!("controller driver {}: elevation accepted, installer ended: {} (exit {code}); now {}",
            kind.id(), native::exit_reason(code), status.state));
        return match code {
            native::EXIT_VERIFY => Err(VERIFY_ERROR.into()),
            native::EXIT_UNSUPPORTED => Err(UNSUPPORTED.into()),
            0 | native::EXIT_RESTART | native::EXIT_NOT_READY => {
                let restart_required = code != 0 || status.state != "installed";
                Ok(InstallOutcome { status, restart_required })
            }
            _ => Err(INSTALL_ERROR.into()),
        };
    }
    #[cfg(not(windows))]
    {
        let _ = (app, kind);
        Err(UNSUPPORTED.into())
    }
}

/// `aster.exe --install-controller-driver <id> <folder>`, started elevated from Settings: checks the
/// package again in a folder only administrators can change, and installs it. The exit code is the answer.
pub fn install_from_command_line() {
    #[cfg(windows)]
    {
        let arguments: Vec<String> = std::env::args().skip(2).collect();
        let code = match arguments.as_slice() {
            [id, dir] => Kind::parse(id).map_or(native::EXIT_USAGE, |kind| native::install(kind, Path::new(dir))),
            _ => native::EXIT_USAGE,
        };
        std::process::exit(code as i32);
    }
}

/// `aster.exe --install-controller-drivers`, started by the setup at every installation and update:
/// the same install for each driver that is not there yet. The setup already has
/// administrator rights, given at its own Windows prompt.
pub fn install_all_from_command_line() {
    #[cfg(windows)]
    {
        let Some(resources) = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("ControllerDrivers"))) else {
            std::process::exit(native::EXIT_USAGE as i32);
        };
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
            std::process::exit(native::EXIT_INSTALL as i32);
        };
        let mut worst = 0;
        for kind in Kind::ALL {
            if native::interface_path(kind).is_some() { continue; }
            let code = match runtime.block_on(prepare(kind, &resources, false, |_, _, _| {})) {
                Ok(dir) => native::install(kind, &dir),
                Err(reason) if reason == DOWNLOAD_ERROR => native::EXIT_DOWNLOAD,
                Err(_) => native::EXIT_VERIFY,
            };
            let _ = std::fs::remove_dir_all(stage_dir(kind));
            // A restart is the mildest outcome to report; any failure outranks it.
            if code != 0 && (worst == 0 || worst == native::EXIT_RESTART) { worst = code; }
        }
        std::process::exit(worst as i32);
    }
}

#[cfg(windows)]
mod native {
    use super::Kind;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use windows_sys::core::GUID;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_DevNode_Registry_PropertyW, CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW, CM_Get_Device_Interface_ListW,
        CM_Get_Device_Interface_List_SizeW, CM_Locate_DevNodeW, DiInstallDevice, SetupDiCallClassInstaller, SetupDiCreateDeviceInfoList,
        SetupDiCreateDeviceInfoW, SetupDiDestroyDeviceInfoList, SetupDiGetDeviceInstallParamsW, SetupDiSetDeviceRegistryPropertyW,
        SP_DEVINFO_DATA, SP_DEVINSTALL_PARAMS_W,
    };
    use windows_sys::Win32::Foundation::DEVPROPKEY;

    pub(super) const EXIT_RESTART: u32 = 3010;
    pub(super) const EXIT_USAGE: u32 = 64;
    pub(super) const EXIT_UNSUPPORTED: u32 = 65;
    pub(super) const EXIT_VERIFY: u32 = 66;
    pub(super) const EXIT_STAGE: u32 = 67;
    pub(super) const EXIT_DEVICE: u32 = 68;
    pub(super) const EXIT_NOT_READY: u32 = 69;
    pub(super) const EXIT_INSTALL: u32 = 70;
    pub(super) const EXIT_DOWNLOAD: u32 = 71;

    /// What an exit code of the elevated copy means, for the log.
    pub(super) fn exit_reason(code: u32) -> &'static str {
        match code {
            0 => "installed",
            EXIT_RESTART => "installed, Windows asks for a restart",
            EXIT_UNSUPPORTED => "this Windows cannot take the driver",
            EXIT_VERIFY => "the package failed its checks, nothing installed",
            EXIT_STAGE => "Windows refused the driver package",
            EXIT_DEVICE => "the device for the driver could not be created",
            EXIT_NOT_READY => "installed, but the driver does not answer yet",
            EXIT_DOWNLOAD => "the driver could not be downloaded",
            _ => "the installer failed",
        }
    }

    // libvirtualgamepad/protocol.h, interface version 2.
    const VHF_INTERFACE: GUID = GUID { data1: 0x27debbf5, data2: 0x1d1e, data3: 0x4e9c, data4: [0x90, 0x6d, 0xd1, 0x04, 0xb1, 0x41, 0x8b, 0x2b] };
    // usbip-win2 include/usbip/vhci.h, GUID_DEVINTERFACE_USBIP_VHCI.
    const USBIP_INTERFACE: GUID = GUID { data1: 0xb4030c06, data2: 0xdc5f, data3: 0x4fcc, data4: [0x87, 0xeb, 0xe5, 0x51, 0x5a, 0x09, 0x35, 0xc0] };
    const SYSTEM_CLASS: GUID = GUID { data1: 0x4d36e97d, data2: 0xe325, data3: 0x11ce, data4: [0xbf, 0xc1, 0x08, 0x00, 0x2b, 0xe1, 0x03, 0x18] };
    const USB_CLASS: GUID = GUID { data1: 0x36fc9e60, data2: 0xc465, data3: 0x11cf, data4: [0x80, 0x56, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00] };
    const DEVICE_INSTANCE_ID: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID { data1: 0x78c34fc8, data2: 0x104a, data3: 0x4aca, data4: [0x9e, 0xa4, 0x52, 0x4d, 0x52, 0x99, 0x6e, 0x57] }, pid: 256 };
    const DEVICE_DRIVER_VERSION: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID { data1: 0xa8b865dd, data2: 0x2e3d, data3: 0x4094, data4: [0xad, 0x97, 0xe5, 0x93, 0xa7, 0x0c, 0x75, 0xd6] }, pid: 3 };
    const TRUST_VERIFY: GUID = GUID { data1: 0x00aac56b, data2: 0xcd44, data3: 0x11d0, data4: [0x8c, 0xc2, 0x00, 0xc0, 0x4f, 0xc2, 0x95, 0xee] };

    #[repr(C)]
    struct TrustFile { size: u32, path: *const u16, handle: *mut c_void, subject: *const GUID }
    #[repr(C)]
    struct TrustData {
        size: u32, policy: *mut c_void, sip: *mut c_void, ui: u32, revocation: u32, choice: u32, file: *mut TrustFile,
        state_action: u32, state: *mut c_void, url: *const u16, provider_flags: u32, ui_context: u32, signature: *mut c_void,
    }
    #[repr(C)]
    struct ProviderCertificate { size: u32, certificate: *const c_void }
    #[repr(C)]
    struct ProviderSigner { size: u32, verified_at: [u32; 2], chain_length: u32, chain: *const ProviderCertificate }

    // The crate's own bindings for these need features Aster does not build with.
    #[link(name = "cfgmgr32", kind = "raw-dylib")]
    extern "system" {
        fn CM_Get_Device_Interface_PropertyW(interface: *const u16, key: *const DEVPROPKEY, kind: *mut u32, buffer: *mut u8, size: *mut u32, flags: u32) -> u32;
        fn CM_Get_DevNode_PropertyW(node: u32, key: *const DEVPROPKEY, kind: *mut u32, buffer: *mut u8, size: *mut u32, flags: u32) -> u32;
    }
    #[link(name = "wintrust", kind = "raw-dylib")]
    extern "system" {
        fn WinVerifyTrust(window: *mut c_void, action: *const GUID, data: *mut TrustData) -> i32;
        fn WTHelperProvDataFromStateData(state: *mut c_void) -> *mut c_void;
        fn WTHelperGetProvSignerFromChain(provider: *mut c_void, signer: u32, counter_signer: i32, counter_index: u32) -> *const ProviderSigner;
    }
    #[link(name = "crypt32", kind = "raw-dylib")]
    extern "system" {
        fn CertGetNameStringW(certificate: *const c_void, kind: u32, flags: u32, parameter: *const c_void, name: *mut u16, length: u32) -> u32;
    }

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> { text.encode_wide().chain([0]).collect() }

    fn interface(kind: Kind) -> GUID {
        match kind { Kind::XboxOne => VHF_INTERFACE, Kind::Xbox360 => USBIP_INTERFACE }
    }

    /// The first present device interface of the driver, NUL-terminated: what Aster opens to use it.
    pub(crate) fn interface_path(kind: Kind) -> Option<Vec<u16>> {
        let guid = interface(kind);
        let mut size = 0;
        if unsafe { CM_Get_Device_Interface_List_SizeW(&mut size, &guid, null(), 0) } != 0 || !(2..=32768).contains(&size) { return None; }
        let mut paths = vec![0u16; size as usize];
        if unsafe { CM_Get_Device_Interface_ListW(&guid, null(), paths.as_mut_ptr(), size, 0) } != 0 || paths[0] == 0 { return None; }
        let end = paths.iter().position(|unit| *unit == 0)?;
        paths.truncate(end + 1);
        Some(paths)
    }

    fn text(buffer: &[u8], size: u32) -> Option<String> {
        let units: Vec<u16> = buffer[..(size as usize).min(buffer.len())].chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]])).take_while(|unit| *unit != 0).collect();
        Some(String::from_utf16_lossy(&units)).filter(|text| !text.is_empty())
    }

    /// The version of the driver package bound to the device behind this interface, as Windows reports it.
    pub(super) fn driver_version(path: &[u16]) -> Option<String> {
        let mut buffer = [0u8; 1024];
        let (mut kind, mut size) = (0, buffer.len() as u32);
        if unsafe { CM_Get_Device_Interface_PropertyW(path.as_ptr(), &DEVICE_INSTANCE_ID, &mut kind, buffer.as_mut_ptr(), &mut size, 0) } != 0 { return None; }
        let instance: Vec<u16> = text(&buffer, size)?.encode_utf16().chain([0]).collect();
        let mut node = 0;
        if unsafe { CM_Locate_DevNodeW(&mut node, instance.as_ptr(), 0) } != 0 { return None; }
        size = buffer.len() as u32;
        if unsafe { CM_Get_DevNode_PropertyW(node, &DEVICE_DRIVER_VERSION, &mut kind, buffer.as_mut_ptr(), &mut size, 0) } != 0 { return None; }
        text(&buffer, size)
    }

    /// A device made for the driver is registered under the root enumerator, working or not.
    pub(super) fn root_device_present(kind: Kind) -> bool {
        let filter: Vec<u16> = "ROOT".encode_utf16().chain([0]).collect();
        let mut size = 0;
        // 1: the filter names an enumerator.
        if unsafe { CM_Get_Device_ID_List_SizeW(&mut size, filter.as_ptr(), 1) } != 0 || !(2..=1 << 20).contains(&size) { return false; }
        let mut ids = vec![0u16; size as usize];
        if unsafe { CM_Get_Device_ID_ListW(filter.as_ptr(), ids.as_mut_ptr(), size, 1) } != 0 { return false; }
        let wanted = kind.hardware_id();
        ids.split(|unit| *unit == 0).filter(|id| !id.is_empty()).any(|id| {
            let id: Vec<u16> = id.iter().copied().chain([0]).collect();
            let mut node = 0;
            // 1: a device that is registered but not there now counts too.
            if unsafe { CM_Locate_DevNodeW(&mut node, id.as_ptr(), 1) } != 0 { return false; }
            let mut buffer = [0u16; 512];
            let (mut kind, mut length) = (0, (buffer.len() * 2) as u32);
            // 2: the hardware IDs, one string after the other.
            if unsafe { CM_Get_DevNode_Registry_PropertyW(node, 2, &mut kind, buffer.as_mut_ptr().cast(), &mut length, 0) } != 0 { return false; }
            buffer[..(length as usize / 2).min(buffer.len())].split(|unit| *unit == 0)
                .any(|hardware| String::from_utf16_lossy(hardware).eq_ignore_ascii_case(wanted))
        })
    }

    /// Both packages are for 64-bit Intel/AMD Windows 10 version 2004 or later.
    pub(super) fn supported() -> bool {
        use windows_sys::Win32::System::SystemInformation::{GetNativeSystemInfo, SYSTEM_INFO};
        let mut system: SYSTEM_INFO = unsafe { std::mem::zeroed() };
        unsafe { GetNativeSystemInfo(&mut system) };
        // 9: x64. An x64 Aster also runs on ARM, where these drivers do not load.
        let x64 = unsafe { system.Anonymous.Anonymous.wProcessorArchitecture } == 9;
        let build = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
            .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion").ok()
            .and_then(|key| key.get_value::<String, _>("CurrentBuildNumber").ok())
            .and_then(|build| build.parse::<u32>().ok()).unwrap_or(0);
        x64 && build >= 19041
    }

    /// Who signed the file, when Windows finds its Authenticode signature valid; else Windows' error.
    pub(super) fn signer(path: &Path) -> Result<String, u32> {
        let path = wide(path.as_os_str());
        let mut file = TrustFile { size: std::mem::size_of::<TrustFile>() as u32, path: path.as_ptr(), handle: null_mut(), subject: null() };
        let mut data = TrustData {
            size: std::mem::size_of::<TrustData>() as u32, policy: null_mut(), sip: null_mut(),
            ui: 2,          // no window
            revocation: 0,  // the whole chain is not checked online: installing must work without a connection
            choice: 1,      // a file
            file: &mut file,
            state_action: 1, // verify, and keep what was found until it is closed
            state: null_mut(), url: null(),
            provider_flags: 0x1000, // nothing is fetched from the network
            ui_context: 0, signature: null_mut(),
        };
        let status = unsafe { WinVerifyTrust(null_mut(), &TRUST_VERIFY, &mut data) };
        let name = (status == 0).then(|| unsafe {
            let provider = WTHelperProvDataFromStateData(data.state);
            if provider.is_null() { return None; }
            let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
            if signer.is_null() || (*signer).chain_length == 0 || (*signer).chain.is_null() { return None; }
            let certificate = (*(*signer).chain).certificate;
            if certificate.is_null() { return None; }
            let mut name = [0u16; 256];
            // 4: the name a person reads, the certificate's common name.
            let length = CertGetNameStringW(certificate, 4, 0, null(), name.as_mut_ptr(), name.len() as u32) as usize;
            (length > 1).then(|| String::from_utf16_lossy(&name[..length - 1]))
        }).flatten();
        data.state_action = 2;
        unsafe { WinVerifyTrust(null_mut(), &TRUST_VERIFY, &mut data) };
        if status != 0 { return Err(status as u32); }
        name.ok_or(0x800b_0100) // TRUST_E_NOSIGNATURE
    }

    /// Starts this program again as administrator for the install: Windows shows its own prompt.
    /// Ok: the helper's exit code. Err(true): the person refused. Err(false): it could not be started.
    pub(super) fn elevate(kind: Kind, dir: &Path, started: impl FnOnce()) -> Result<u32, bool> {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
        use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
        let exe = std::env::current_exe().map_err(|_| false)?;
        let folder = dir.to_string_lossy();
        // A quote cannot be part of a Windows path; a trailing backslash would swallow the closing one.
        if folder.contains('"') { return Err(false); }
        let (file, verb) = (wide(exe.as_os_str()), wide("runas".as_ref()));
        let arguments = wide(format!("--install-controller-driver {} \"{}\"", kind.id(), folder.trim_end_matches('\\')).as_ref());
        unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            info.lpParameters = arguments.as_ptr();
            if ShellExecuteExW(&mut info) == 0 { return Err(GetLastError() == ERROR_CANCELLED); }
            if info.hProcess.is_null() { return Err(false); }
            started();
            WaitForSingleObject(info.hProcess, INFINITE);
            let mut code = EXIT_INSTALL;
            let read = GetExitCodeProcess(info.hProcess, &mut code);
            CloseHandle(info.hProcess);
            if read == 0 { return Err(false); }
            Ok(code)
        }
    }

    fn windows_folder() -> PathBuf {
        std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
    }

    /// Windows' own pnputil, without a console window. `install` also puts the driver on devices already there.
    fn pnputil(inf: &Path, install: bool) -> Option<u32> {
        let mut command = std::process::Command::new(windows_folder().join(r"System32\pnputil.exe"));
        command.arg("/add-driver").arg(inf);
        if install { command.arg("/install"); }
        // CREATE_NO_WINDOW
        let status = command.creation_flags(0x0800_0000).status().ok()?;
        status.code().map(|code| code as u32)
    }

    fn needs_restart(set: isize, device: &SP_DEVINFO_DATA) -> bool {
        let mut parameters: SP_DEVINSTALL_PARAMS_W = unsafe { std::mem::zeroed() };
        parameters.cbSize = std::mem::size_of::<SP_DEVINSTALL_PARAMS_W>() as u32;
        // DI_NEEDRESTART | DI_NEEDREBOOT
        unsafe { SetupDiGetDeviceInstallParamsW(set as _, device, &mut parameters) != 0 && parameters.Flags & 0x180 != 0 }
    }

    /// Registers the root device the driver attaches to and installs the staged driver on it, the way
    /// each project's own installer does (devnode install / the device setup tool). Ok(true): restart needed.
    fn create_root_device(kind: Kind) -> Result<bool, ()> {
        let (class, name) = match kind {
            Kind::XboxOne => (SYSTEM_CLASS, "VIBESHINEVIRTUALGAMEPAD"),
            Kind::Xbox360 => (USB_CLASS, "USB"),
        };
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // A list of strings: one more NUL ends it.
        let hardware: Vec<u8> = kind.hardware_id().encode_utf16().chain([0, 0]).flat_map(u16::to_le_bytes).collect();
        unsafe {
            let set = SetupDiCreateDeviceInfoList(&class, null_mut()) as isize;
            if set == -1 { return Err(()); }
            let mut device: SP_DEVINFO_DATA = std::mem::zeroed();
            device.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            let mut registered = false;
            let result = (|| {
                // 1: Windows picks the instance number.
                if SetupDiCreateDeviceInfoW(set as _, name.as_ptr(), &class, null(), null_mut(), 1, &mut device) == 0 { return Err(()); }
                // 1: the hardware IDs.
                if SetupDiSetDeviceRegistryPropertyW(set as _, &mut device, 1, hardware.as_ptr(), hardware.len() as u32) == 0 { return Err(()); }
                // 0x19: register the device.
                if SetupDiCallClassInstaller(0x19, set as _, &device) == 0 { return Err(()); }
                registered = true;
                let mut restart = needs_restart(set, &device);
                let mut reboot = 0;
                // Only this new device: the best driver Windows has for it is the one just staged.
                if DiInstallDevice(null_mut(), set as _, &device, null(), 0, &mut reboot) == 0 { return Err(()); }
                restart |= reboot != 0 || needs_restart(set, &device);
                Ok(restart)
            })();
            // A device the driver did not take is not left behind. 5: remove.
            if result.is_err() && registered { SetupDiCallClassInstaller(5, set as _, &device); }
            SetupDiDestroyDeviceInfoList(set as _);
            result
        }
    }

    /// The elevated install. `source` is not trusted: it may be a folder anyone can write to, so the files
    /// are read once, checked, and written to a new folder of the administrator's before Windows gets them.
    pub(super) fn install(kind: Kind, source: &Path) -> u32 {
        if !supported() { return EXIT_UNSUPPORTED; }
        let mut seed = [0u8; 8];
        if getrandom::getrandom(&mut seed).is_err() { return EXIT_INSTALL; }
        let dir = windows_folder().join("Temp").join(format!("AsterControllerDriver-{}", super::hex(&seed)));
        if std::fs::create_dir(&dir).is_err() { return EXIT_INSTALL; }
        let code = install_from(kind, source, &dir);
        let _ = std::fs::remove_dir_all(&dir);
        code
    }

    fn install_from(kind: Kind, source: &Path, dir: &Path) -> u32 {
        for pin in kind.files() {
            let Ok(bytes) = std::fs::read(source.join(pin.name)) else { return EXIT_VERIFY; };
            if super::sha256(&bytes) != pin.sha256 { return EXIT_VERIFY; }
            if std::fs::write(dir.join(pin.name), bytes).is_err() { return EXIT_INSTALL; }
        }
        if super::verify(kind, dir, false).is_err() { return EXIT_VERIFY; }
        let existing = root_device_present(kind);
        let mut restart = false;
        for inf in kind.infs() {
            match pnputil(&dir.join(inf), existing) {
                // 259: staged, and no device there needed it.
                Some(0 | 259) => {}
                Some(EXIT_RESTART) => restart = true,
                _ => return EXIT_STAGE,
            }
        }
        if !existing {
            match create_root_device(kind) {
                Ok(needed) => restart |= needed,
                Err(()) => return EXIT_DEVICE,
            }
        }
        // The driver's interface appears a moment after Windows starts the device.
        for _ in 0..40 {
            if interface_path(kind).is_some() { return if restart { EXIT_RESTART } else { 0 }; }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        if restart { EXIT_RESTART } else { EXIT_NOT_READY }
    }
}

#[cfg(windows)]
pub(crate) use native::interface_path;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pin_is_a_full_sha256_and_each_package_has_its_signed_catalog() {
        for kind in Kind::ALL {
            assert_eq!(Kind::parse(kind.id()), Some(kind));
            assert!(kind.files().iter().all(|pin| pin.sha256.len() == 64 && pin.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())));
            for inf in kind.infs() {
                assert!(kind.files().iter().any(|pin| pin.name == *inf));
                let catalog = inf.replace(".inf", ".cat");
                assert!(kind.files().iter().any(|pin| pin.name == catalog && pin.signed));
            }
        }
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
