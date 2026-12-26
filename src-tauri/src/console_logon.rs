//! Living-room Windows sign-in for Gaming Mode (SteamOS-style console flow).
//!
//! Two complementary pieces:
//! 1. **Automatic Windows sign-in at boot (`AutoAdminLogon`)**: stores the current Windows account's
//!    password encrypted in Windows LSA Secrets (`LsaStorePrivateData`, key `DefaultPassword`) —
//!    never in plaintext in the registry, never in Aster's files, and never passed through the
//!    WebView or command-line arguments. The elevated one-shot helper (`aster.exe --windows-autologon`)
//!    prompts via Windows' own `CredUIPromptForWindowsCredentialsW`, validates the password with
//!    `LogonUserW(LOGON32_LOGON_INTERACTIVE)` before touching Winlogon, and handles Windows 11's
//!    `DevicePasswordLessBuildVersion` setting cleanly (restoring it on disable/uninstall).
//! 2. **Lock Windows when leaving Gaming Mode (`LockWorkStation`)**: requires the native Windows
//!    lock screen (password, PIN or Windows Hello) whenever the user exits Gaming Mode to the
//!    Windows desktop, including desktop-recovery paths in the headless shell launcher (`--shell`).
//!    Mirrored to `%LOCALAPPDATA%\Aster\Data\shell-lock-on-exit` so the headless launcher can check
//!    it without loading `AppState`.

use serde::Serialize;
use std::path::{Path, PathBuf};

/// CLI flag for the elevated one-shot helper started from Settings or uninstall.
pub const CLI_FLAG: &str = "--windows-autologon";

const LOCK_MARKER: &str = "shell-lock-on-exit";
const DECLINED: &str = "Windows needs your permission for this change. Nothing was changed.";
const CANCELLED: &str = "Windows sign-in setup was cancelled.";
const FAILED: &str = "Windows could not update automatic sign-in.";
const ACCOUNT_MISMATCH: &str = "Could not verify the signed-in Windows account.";
const VALIDATION_FAILED: &str = "The Windows password could not be verified. Check that this account has a password (not Windows Hello only) and try again.";

/// Current Windows automatic sign-in status for Settings.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AutoLogonStatus {
    /// Whether Windows `AutoAdminLogon` is enabled for the current signed-in user.
    pub enabled: bool,
    /// Whether Aster itself configured the active `AutoAdminLogon` entry.
    pub managed_by_aster: bool,
    /// If `AutoAdminLogon` is currently configured for a *different* Windows account, its name.
    pub other_user: Option<String>,
    /// Current interactive Windows user (`DOMAIN\User` or `User`).
    pub account: String,
    /// Whether Windows 11's "only allow Windows Hello sign-in" policy is currently active.
    pub passwordless_policy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Enable { expected_account: String, owner_hwnd: usize },
    Disable,
    CleanupUninstall,
}

impl Action {
    fn parse(args: &[String]) -> Option<Self> {
        match args {
            [verb, account] if verb == "enable" && !account.trim().is_empty() => {
                Some(Self::Enable { expected_account: account.clone(), owner_hwnd: 0 })
            }
            [verb, account, hwnd] if verb == "enable" && !account.trim().is_empty() => {
                Some(Self::Enable { expected_account: account.clone(), owner_hwnd: hwnd.parse().ok()? })
            }
            [verb] if verb == "disable" => Some(Self::Disable),
            [verb] if verb == "cleanup-uninstall" => Some(Self::CleanupUninstall),
            _ => None,
        }
    }
}

/// Formats `domain` and `user` as a canonical `DOMAIN\User` identifier (or bare `User` if domain is empty).
fn format_account(domain: &str, user: &str) -> String {
    let domain = domain.trim();
    let user = user.trim();
    if domain.is_empty() { user.to_owned() } else { format!("{domain}\\{user}") }
}

/// Whether two Windows account strings represent the same account (matching either exact `DOMAIN\User`,
/// bare `User` when one side omits the domain, or matching UPN).
fn same_account(configured_domain: &str, configured_user: &str, session_domain: &str, session_user: &str, session_upn: Option<&str>) -> bool {
    let cfg_user = configured_user.trim();
    let cfg_domain = configured_domain.trim();
    if cfg_user.is_empty() { return false; }
    if let Some(upn) = session_upn.map(str::trim).filter(|u| !u.is_empty()) {
        if cfg_user.eq_ignore_ascii_case(upn)
            || cfg_user.strip_prefix("MicrosoftAccount\\").is_some_and(|rest| rest.eq_ignore_ascii_case(upn))
            || (cfg_domain.eq_ignore_ascii_case("MicrosoftAccount") && cfg_user.eq_ignore_ascii_case(upn))
        {
            return true;
        }
    }
    if let Some((d, u)) = cfg_user.split_once('\\') {
        return d.eq_ignore_ascii_case(session_domain.trim()) && u.eq_ignore_ascii_case(session_user.trim());
    }
    if !cfg_user.eq_ignore_ascii_case(session_user.trim()) {
        return false;
    }
    cfg_domain.is_empty() || cfg_domain == "." || cfg_domain.eq_ignore_ascii_case(session_domain.trim())
}

/// Computes the reported status from raw registry/session values (pure, unit-tested).
fn classify_status(
    auto_admin_logon: Option<&str>,
    default_domain: Option<&str>,
    default_user: Option<&str>,
    managed_flag: bool,
    passwordless_policy: bool,
    session_domain: &str,
    session_user: &str,
    session_upn: Option<&str>,
) -> AutoLogonStatus {
    let account = format_account(session_domain, session_user);
    let active = auto_admin_logon.is_some_and(|v| v.trim() == "1");
    let cfg_user = default_user.unwrap_or("").trim();
    let cfg_domain = default_domain.unwrap_or("").trim();
    if !active || cfg_user.is_empty() {
        return AutoLogonStatus { enabled: false, managed_by_aster: false, other_user: None, account, passwordless_policy };
    }
    if same_account(cfg_domain, cfg_user, session_domain, session_user, session_upn) {
        AutoLogonStatus { enabled: true, managed_by_aster: managed_flag, other_user: None, account, passwordless_policy }
    } else {
        let other = if cfg_user.contains('\\') || cfg_user.contains('@') || cfg_domain.is_empty() {
            cfg_user.to_owned()
        } else {
            format_account(cfg_domain, cfg_user)
        };
        AutoLogonStatus { enabled: false, managed_by_aster: false, other_user: Some(other), account, passwordless_policy }
    }
}

fn lock_marker_path() -> Option<PathBuf> {
    let root = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute())?;
    Some(root.join(crate::paths::ROOT_NAME).join("Data").join(LOCK_MARKER))
}

/// Mirrors `settings.aster.gamingLockOnExit` to `%LOCALAPPDATA%\Aster\Data\shell-lock-on-exit`
/// so the headless `--shell` launcher and exit-recovery helper can read it without loading `AppState`.
pub fn sync_lock_marker(enabled: bool) {
    let Some(path) = lock_marker_path() else { return };
    sync_lock_marker_at(&path, enabled);
}

fn sync_lock_marker_at(path: &Path, enabled: bool) {
    if enabled {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, b"1");
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// Whether the on-disk marker requests locking Windows when leaving Gaming Mode.
pub fn lock_marker_present() -> bool {
    lock_marker_path().is_some_and(|path| path.is_file())
}

/// Reads `settings.aster.gamingLockOnExit` from `AppState` and keeps the on-disk marker in sync.
pub fn sync_from_app(app: &tauri::AppHandle) -> bool {
    use tauri::Manager;
    let enabled = app.try_state::<crate::store::AppState>()
        .and_then(|state| state.user.lock().ok()
            .and_then(|user| user.settings.aster.as_ref()
                .and_then(|prefs| prefs.get("gamingLockOnExit"))
                .and_then(serde_json::Value::as_bool)))
        .unwrap_or(false);
    sync_lock_marker(enabled);
    enabled
}

/// Locks the Windows session if `gamingLockOnExit` is enabled in Aster settings.
pub fn lock_if_enabled(app: &tauri::AppHandle) -> bool {
    if !sync_from_app(app) { return false; }
    lock_workstation()
}

/// Locks the Windows session if the on-disk marker says Gaming Mode exit requires Windows sign-in.
/// Used by the headless `--shell` launcher and `--recover-desktop-on-exit` helper.
pub fn lock_if_marker_present() -> bool {
    if !lock_marker_present() { return false; }
    lock_workstation()
}

/// Calls Win32 `LockWorkStation()` to bring up the native Windows lock screen.
pub fn lock_workstation() -> bool {
    #[cfg(windows)]
    {
        let ok = unsafe { windows_sys::Win32::System::Shutdown::LockWorkStation() } != 0;
        if ok {
            crate::log::info("console logon: Windows workstation locked on Gaming Mode exit");
        } else {
            crate::log::warn(&format!("console logon: LockWorkStation failed ({})", std::io::Error::last_os_error()));
        }
        ok
    }
    #[cfg(not(windows))]
    { false }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use windows_sys::core::GUID;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, LocalFree, ERROR_CANCELLED, ERROR_INSUFFICIENT_BUFFER,
        ERROR_LOGON_FAILURE, ERROR_SUCCESS, HANDLE, HWND,
    };
    use windows_sys::Win32::Security::Authentication::Identity::{
        GetUserNameExW, LsaClose, LsaNtStatusToWinError, LsaOpenPolicy, LsaStorePrivateData,
        LSA_HANDLE, LSA_OBJECT_ATTRIBUTES, LSA_UNICODE_STRING, NameUserPrincipal, POLICY_CREATE_SECRET,
    };
    use windows_sys::Win32::Security::Credentials::{
        CredPackAuthenticationBufferW, CredUIPromptForWindowsCredentialsW,
        CredUnPackAuthenticationBufferW, CREDUIWIN_GENERIC, CREDUIWIN_IN_CRED_ONLY, CREDUI_INFOW,
    };
    use windows_sys::Win32::Security::{
        LogonUserW, LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT,
    };
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::System::Power::{
        PowerEnumerate, PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex,
        PowerSetActiveScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex, ACCESS_SCHEME,
    };
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSDomainName, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName, WTS_CURRENT_SESSION,
    };
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY};
    use winreg::RegKey;

    const WINLOGON_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
    const PASSWORDLESS_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\PasswordLess\Device";
    const PASSWORDLESS_VALUE: &str = "DevicePasswordLessBuildVersion";
    const ASTER_AUTOLOGON_KEY: &str = r"SOFTWARE\Aster\AutoLogon";
    const PREVIOUS_CONSOLE_LOCK_SUBKEY: &str = "PreviousConsoleLock";
    const LSA_DEFAULT_PASSWORD: &str = "DefaultPassword";
    /// Windows power subgroup `SUB_NONE` (`NO_SUBGROUP_GUID`).
    const SUB_NONE: GUID = GUID::from_u128(0xfea3413e_7e05_4911_9a71_700331f1c294);
    /// Windows power setting `CONSOLELOCK` ("Require a password on wakeup").
    const CONSOLE_LOCK: GUID = GUID::from_u128(0x0e796bdb_100d_47d6_a2d5_f7d2daa51f51);

    // Exit codes for the elevated one-shot helper.
    const EXIT_OK: i32 = 0;
    const EXIT_FAILED: i32 = 1;
    const EXIT_CANCELLED: i32 = 2;
    const EXIT_VALIDATION_FAILED: i32 = 3;
    const EXIT_ACCOUNT_MISMATCH: i32 = 4;

    /// UTF-16 buffer that zeroes its contents with volatile writes before freeing.
    struct ZeroizedWide(Vec<u16>);

    impl ZeroizedWide {
        fn with_len(len: usize) -> Self { Self(vec![0u16; len]) }

        fn as_trimmed_slice(&self) -> &[u16] {
            let end = self.0.iter().position(|&c| c == 0).unwrap_or(self.0.len());
            &self.0[..end]
        }

        fn as_ptr(&self) -> *const u16 { self.0.as_ptr() }
        fn as_mut_ptr(&mut self) -> *mut u16 { self.0.as_mut_ptr() }
    }

    impl Drop for ZeroizedWide {
        fn drop(&mut self) {
            for unit in &mut self.0 {
                unsafe { std::ptr::write_volatile(unit, 0) };
            }
            std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn zeroize_bytes(ptr: *mut u8, len: usize) {
        if ptr.is_null() || len == 0 { return; }
        for i in 0..len {
            unsafe { std::ptr::write_volatile(ptr.add(i), 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }

    fn wide(text: &str) -> Vec<u16> {
        std::ffi::OsStr::new(text).encode_wide().chain(std::iter::once(0)).collect()
    }

    /// The Windows account signed in to the current interactive session (`(domain, user)`).
    fn session_user() -> Option<(String, String)> {
        let read = |class| unsafe {
            let mut buffer = null_mut();
            let mut bytes = 0;
            if WTSQuerySessionInformationW(null_mut(), WTS_CURRENT_SESSION, class, &mut buffer, &mut bytes) == 0 {
                return None;
            }
            let units = std::slice::from_raw_parts(buffer as *const u16, (bytes as usize / 2).saturating_sub(1));
            let text = String::from_utf16_lossy(units);
            WTSFreeMemory(buffer.cast());
            Some(text.trim_end_matches('\0').to_owned())
        };
        let domain = read(WTSDomainName)?;
        let user = read(WTSUserName)?;
        if user.trim().is_empty() { return None; }
        Some((domain, user))
    }

    /// Returns the caller's UPN (e.g. `user@outlook.com` for a Microsoft Account) only when this
    /// process is running as the interactive session user itself (never an alternate UAC admin).
    fn current_user_upn(session_domain: &str, session_user: &str) -> Option<String> {
        let own_user = std::env::var("USERNAME").unwrap_or_default();
        let own_domain = std::env::var("USERDOMAIN").unwrap_or_default();
        if !own_user.eq_ignore_ascii_case(session_user)
            || (!own_domain.is_empty() && !own_domain.eq_ignore_ascii_case(session_domain))
        {
            return None;
        }
        let mut size = 0u32;
        unsafe { GetUserNameExW(NameUserPrincipal, null_mut(), &mut size) };
        if size == 0 { return None; }
        let mut buf = vec![0u16; size as usize];
        if !unsafe { GetUserNameExW(NameUserPrincipal, buf.as_mut_ptr(), &mut size) } {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let upn = String::from_utf16_lossy(&buf[..len]).trim().to_owned();
        upn.contains('@').then_some(upn)
    }

    fn read_winlogon_string(key: &RegKey, name: &str) -> Option<String> {
        key.get_value::<String, _>(name).ok().filter(|v| !v.trim().is_empty())
    }

    fn passwordless_enabled() -> bool {
        RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(PASSWORDLESS_KEY, KEY_READ | KEY_WOW64_64KEY)
            .and_then(|key| key.get_value::<u32, _>(PASSWORDLESS_VALUE))
            .is_ok_and(|value| value != 0)
    }

    fn aster_managed() -> bool {
        RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(ASTER_AUTOLOGON_KEY, KEY_READ | KEY_WOW64_64KEY)
            .and_then(|key| key.get_value::<u32, _>("Managed"))
            .is_ok_and(|v| v == 1)
    }

    pub fn status() -> Result<AutoLogonStatus, String> {
        let (domain, user) = session_user().ok_or_else(|| ACCOUNT_MISMATCH.to_owned())?;
        let upn = current_user_upn(&domain, &user);
        let winlogon = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(WINLOGON_KEY, KEY_READ | KEY_WOW64_64KEY)
            .ok();
        let auto_admin = winlogon.as_ref().and_then(|k| read_winlogon_string(k, "AutoAdminLogon"));
        let def_domain = winlogon.as_ref().and_then(|k| read_winlogon_string(k, "DefaultDomainName"));
        let def_user = winlogon.as_ref().and_then(|k| read_winlogon_string(k, "DefaultUserName"));
        Ok(classify_status(
            auto_admin.as_deref(),
            def_domain.as_deref(),
            def_user.as_deref(),
            aster_managed(),
            passwordless_enabled(),
            &domain,
            &user,
            upn.as_deref(),
        ))
    }

    /// Launches `aster.exe --windows-autologon ...` elevated with `runas` so Windows asks for
    /// administrator consent once and keeps all credentials strictly inside the elevated process.
    pub fn set(enabled: bool, owner_hwnd: usize) -> Result<AutoLogonStatus, String> {
        let exe = std::env::current_exe().map_err(|_| FAILED.to_owned())?;
        let params = if enabled {
            let (domain, user) = session_user().ok_or_else(|| ACCOUNT_MISMATCH.to_owned())?;
            let account = format_account(&domain, &user);
            let escaped = account.replace('"', "");
            if owner_hwnd != 0 {
                format!("{CLI_FLAG} enable \"{escaped}\" {owner_hwnd}")
            } else {
                format!("{CLI_FLAG} enable \"{escaped}\"")
            }
        } else {
            format!("{CLI_FLAG} disable")
        };
        let (file, verb, line) = (wide(&exe.to_string_lossy()), wide("runas"), wide(&params));
        let exit_code = unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
            info.hwnd = owner_hwnd as HWND;
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            info.lpParameters = line.as_ptr();
            if ShellExecuteExW(&mut info) == 0 {
                return Err(if GetLastError() == ERROR_CANCELLED { DECLINED } else { FAILED }.into());
            }
            if info.hProcess.is_null() { return Err(FAILED.into()); }
            WaitForSingleObject(info.hProcess, INFINITE);
            let mut code = EXIT_FAILED as u32;
            let read = GetExitCodeProcess(info.hProcess, &mut code);
            CloseHandle(info.hProcess);
            if read == 0 { EXIT_FAILED } else { code as i32 }
        };
        match exit_code {
            EXIT_OK => {
                crate::log::info(if enabled {
                    "console logon: Windows automatic sign-in enabled"
                } else {
                    "console logon: Windows automatic sign-in disabled"
                });
                status()
            }
            EXIT_CANCELLED => Err(CANCELLED.into()),
            EXIT_VALIDATION_FAILED => Err(VALIDATION_FAILED.into()),
            EXIT_ACCOUNT_MISMATCH => Err(ACCOUNT_MISMATCH.into()),
            _ => Err(FAILED.into()),
        }
    }

    /// Validates `(user, domain, password)` against Windows' interactive logon path.
    fn verify_interactive_logon(user: &str, domain: &str, password: &ZeroizedWide) -> bool {
        let user_w = wide(user);
        let domain_w = wide(domain);
        let domain_ptr = if domain.trim().is_empty() { null() } else { domain_w.as_ptr() };
        let mut token: HANDLE = null_mut();
        let ok = unsafe {
            LogonUserW(
                user_w.as_ptr(),
                domain_ptr,
                password.as_ptr(),
                LOGON32_LOGON_INTERACTIVE,
                LOGON32_PROVIDER_DEFAULT,
                &mut token,
            ) != 0
        };
        if !token.is_null() {
            unsafe { CloseHandle(token) };
        }
        ok
    }

    /// Prompts the user via Windows' native credential dialog (`CredUIPromptForWindowsCredentialsW`)
    /// with the account name pre-filled and locked, returning the entered password in a zeroized buffer.
    fn prompt_password(account_display: &str, owner_hwnd: usize, auth_error: u32) -> Result<ZeroizedWide, i32> {
        let user_w = wide(account_display);
        let empty_w = wide("");
        let mut in_len = 0u32;
        unsafe {
            CredPackAuthenticationBufferW(0, user_w.as_ptr(), empty_w.as_ptr(), null_mut(), &mut in_len);
        }
        let mut in_buf = vec![0u8; in_len as usize];
        let packed = if in_len > 0 {
            unsafe {
                CredPackAuthenticationBufferW(0, user_w.as_ptr(), empty_w.as_ptr(), in_buf.as_mut_ptr(), &mut in_len) != 0
            }
        } else {
            false
        };

        let caption = wide("Aster — Windows automatic sign-in");
        let message = wide(&format!(
            "Enter the Windows password for {account_display} to sign in automatically at startup. Windows stores it encrypted in LSA Secrets."
        ));
        let ui = CREDUI_INFOW {
            cbSize: std::mem::size_of::<CREDUI_INFOW>() as u32,
            hwndParent: owner_hwnd as HWND,
            pszMessageText: message.as_ptr(),
            pszCaptionText: caption.as_ptr(),
            hbmBanner: null_mut(),
        };

        let mut package = 0u32;
        let mut out_buf: *mut c_void = null_mut();
        let mut out_len = 0u32;
        let flags = CREDUIWIN_GENERIC | if packed { CREDUIWIN_IN_CRED_ONLY } else { 0 };
        let result = unsafe {
            CredUIPromptForWindowsCredentialsW(
                &ui,
                auth_error,
                &mut package,
                if packed { in_buf.as_ptr().cast() } else { null() },
                if packed { in_len } else { 0 },
                &mut out_buf,
                &mut out_len,
                null_mut(),
                flags,
            )
        };
        if result == ERROR_CANCELLED { return Err(EXIT_CANCELLED); }
        if result != ERROR_SUCCESS || out_buf.is_null() || out_len == 0 {
            if !out_buf.is_null() {
                zeroize_bytes(out_buf.cast(), out_len as usize);
                unsafe { CoTaskMemFree(out_buf) };
            }
            return Err(EXIT_FAILED);
        }

        let unpack = (|| -> Result<ZeroizedWide, i32> {
            let (mut user_len, mut domain_len, mut pass_len) = (0u32, 0u32, 0u32);
            let first = unsafe {
                CredUnPackAuthenticationBufferW(
                    0, out_buf, out_len,
                    null_mut(), &mut user_len,
                    null_mut(), &mut domain_len,
                    null_mut(), &mut pass_len,
                )
            };
            if first == 0 && unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
                return Err(EXIT_FAILED);
            }
            let mut u = ZeroizedWide::with_len(user_len.max(1) as usize);
            let mut d = ZeroizedWide::with_len(domain_len.max(1) as usize);
            let mut p = ZeroizedWide::with_len(pass_len.max(1) as usize);
            let ok = unsafe {
                CredUnPackAuthenticationBufferW(
                    0, out_buf, out_len,
                    u.as_mut_ptr(), &mut user_len,
                    d.as_mut_ptr(), &mut domain_len,
                    p.as_mut_ptr(), &mut pass_len,
                ) != 0
            };
            if !ok { return Err(EXIT_FAILED); }
            Ok(p)
        })();

        zeroize_bytes(out_buf.cast(), out_len as usize);
        unsafe { CoTaskMemFree(out_buf) };
        unpack
    }

    /// Stores (or clears when `secret` is `None`) the `DefaultPassword` LSA private data secret.
    fn set_lsa_default_password(secret: Option<&ZeroizedWide>) -> Result<(), i32> {
        let mut attrs: LSA_OBJECT_ATTRIBUTES = unsafe { std::mem::zeroed() };
        attrs.Length = std::mem::size_of::<LSA_OBJECT_ATTRIBUTES>() as u32;
        let mut policy: LSA_HANDLE = 0;
        let status = unsafe { LsaOpenPolicy(null(), &attrs, POLICY_CREATE_SECRET as u32, &mut policy) };
        if status != 0 || policy == 0 {
            return Err(EXIT_FAILED);
        }

        let mut key_units: Vec<u16> = LSA_DEFAULT_PASSWORD.encode_utf16().collect();
        let key_bytes = (key_units.len() * 2) as u16;
        let key_lsa = LSA_UNICODE_STRING {
            Length: key_bytes,
            MaximumLength: key_bytes,
            Buffer: key_units.as_mut_ptr(),
        };

        let result = match secret {
            Some(pass) => {
                let slice = pass.as_trimmed_slice();
                let mut copy = ZeroizedWide(slice.to_vec());
                let mut empty = [0u16; 1];
                let len_bytes = (copy.0.len().min((u16::MAX / 2) as usize) * 2) as u16;
                let data_lsa = LSA_UNICODE_STRING {
                    Length: len_bytes,
                    MaximumLength: len_bytes,
                    Buffer: if copy.0.is_empty() { empty.as_mut_ptr() } else { copy.0.as_mut_ptr() },
                };
                unsafe { LsaStorePrivateData(policy, &key_lsa, &data_lsa) }
            }
            None => unsafe { LsaStorePrivateData(policy, &key_lsa, null()) },
        };

        unsafe { LsaClose(policy) };
        if result == 0 {
            Ok(())
        } else {
            let win_err = unsafe { LsaNtStatusToWinError(result) };
            // Deleting a secret that does not exist (ERROR_FILE_NOT_FOUND = 2) is already clean.
            if secret.is_none() && win_err == 2 { Ok(()) } else { Err(EXIT_FAILED) }
        }
    }

    fn active_power_scheme() -> Option<GUID> {
        let mut allocated = null_mut();
        if unsafe { PowerGetActiveScheme(null_mut(), &mut allocated) } != 0 || allocated.is_null() {
            return None;
        }
        let guid = unsafe { *allocated };
        unsafe { LocalFree(allocated.cast()) };
        Some(guid)
    }

    fn power_schemes() -> Vec<GUID> {
        let mut schemes: Vec<GUID> = (0..256)
            .map_while(|index| {
                let mut guid = GUID::from_u128(0);
                let mut size = std::mem::size_of::<GUID>() as u32;
                let res = unsafe {
                    PowerEnumerate(
                        null_mut(),
                        null(),
                        null(),
                        ACCESS_SCHEME,
                        index,
                        (&mut guid as *mut GUID).cast(),
                        &mut size,
                    )
                };
                (res == 0 && size as usize == std::mem::size_of::<GUID>()).then_some(guid)
            })
            .collect();
        if schemes.is_empty() {
            if let Some(active) = active_power_scheme() {
                schemes.push(active);
            }
        }
        schemes
    }

    /// Turns off Windows' "Require a password on wakeup" (`CONSOLELOCK`) across all power schemes
    /// so waking from standby in the living room returns straight to Gaming Mode, recording each
    /// scheme's previous AC/DC values so disable/uninstall can restore them verbatim.
    fn disable_console_lock_on_wake(aster_key: &RegKey) {
        let Ok((saved_key, _)) = aster_key.create_subkey_with_flags(
            PREVIOUS_CONSOLE_LOCK_SUBKEY,
            KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
        ) else {
            return;
        };
        let mut changed = false;
        for scheme in power_schemes() {
            let (mut ac, mut dc) = (1u32, 1u32);
            let ac_ok = unsafe { PowerReadACValueIndex(null_mut(), &scheme, &SUB_NONE, &CONSOLE_LOCK, &mut ac) } == 0;
            let dc_ok = unsafe { PowerReadDCValueIndex(null_mut(), &scheme, &SUB_NONE, &CONSOLE_LOCK, &mut dc) } == 0;
            if (!ac_ok || ac == 0) && (!dc_ok || dc == 0) { continue; }
            let id = format_guid(scheme.data1, scheme.data2, scheme.data3, scheme.data4);
            if saved_key.get_value::<String, _>(&id).is_err() {
                let _ = saved_key.set_value(&id, &format_lock_pair(ac_ok.then_some(ac), dc_ok.then_some(dc)));
            }
            if ac_ok && ac != 0 && unsafe { PowerWriteACValueIndex(null_mut(), &scheme, &SUB_NONE, &CONSOLE_LOCK, 0) } == 0 {
                changed = true;
            }
            if dc_ok && dc != 0 && unsafe { PowerWriteDCValueIndex(null_mut(), &scheme, &SUB_NONE, &CONSOLE_LOCK, 0) } == 0 {
                changed = true;
            }
        }
        if changed {
            if let Some(active) = active_power_scheme() {
                unsafe { PowerSetActiveScheme(null_mut(), &active) };
            }
        }
    }

    /// Restores any `CONSOLELOCK` AC/DC values Aster changed when automatic sign-in was enabled.
    fn restore_console_lock_on_wake(aster_key: &RegKey) {
        let Ok(saved_key) = aster_key.open_subkey_with_flags(
            PREVIOUS_CONSOLE_LOCK_SUBKEY,
            KEY_READ | KEY_WOW64_64KEY,
        ) else {
            return;
        };
        let mut changed = false;
        for entry in saved_key.enum_values().flatten() {
            let (name, _) = entry;
            let Ok(encoded) = saved_key.get_value::<String, _>(&name) else { continue };
            let Some((d1, d2, d3, d4)) = parse_guid(&name) else { continue };
            let Some((ac, dc)) = parse_lock_pair(&encoded) else { continue };
            let scheme = GUID { data1: d1, data2: d2, data3: d3, data4: d4 };
            if let Some(ac) = ac {
                if unsafe { PowerWriteACValueIndex(null_mut(), &scheme, &SUB_NONE, &CONSOLE_LOCK, ac) } == 0 {
                    changed = true;
                }
            }
            if let Some(dc) = dc {
                if unsafe { PowerWriteDCValueIndex(null_mut(), &scheme, &SUB_NONE, &CONSOLE_LOCK, dc) } == 0 {
                    changed = true;
                }
            }
        }
        if changed {
            if let Some(active) = active_power_scheme() {
                unsafe { PowerSetActiveScheme(null_mut(), &active) };
            }
        }
    }

    fn apply_enable(expected_account: &str, owner_hwnd: usize) -> Result<(), i32> {
        let (domain, user) = session_user().ok_or(EXIT_ACCOUNT_MISMATCH)?;
        let actual_account = format_account(&domain, &user);
        if !actual_account.eq_ignore_ascii_case(expected_account.trim()) {
            return Err(EXIT_ACCOUNT_MISMATCH);
        }
        let upn = current_user_upn(&domain, &user);
        let display_account = upn.as_deref().unwrap_or(&actual_account);

        let mut auth_error = 0u32;
        let (validated_domain, validated_user, password) = {
            let mut attempt = 0;
            loop {
                let password = prompt_password(display_account, owner_hwnd, auth_error)?;
                if verify_interactive_logon(&user, &domain, &password) {
                    break (domain.clone(), user.clone(), password);
                }
                if let Some(ref upn_name) = upn {
                    if verify_interactive_logon(upn_name, "", &password) {
                        break (String::new(), upn_name.clone(), password);
                    }
                }
                attempt += 1;
                if attempt >= 3 {
                    return Err(EXIT_VALIDATION_FAILED);
                }
                auth_error = ERROR_LOGON_FAILURE;
            }
        };

        // Store the password in Windows LSA Secrets first; only write Winlogon values once that succeeds.
        set_lsa_default_password(Some(&password))?;
        drop(password);

        let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
        let (winlogon, _) = machine
            .create_subkey_with_flags(WINLOGON_KEY, KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY)
            .map_err(|_| {
                let _ = set_lsa_default_password(None);
                EXIT_FAILED
            })?;

        let write_winlogon = (|| -> std::io::Result<()> {
            // Never leave a plaintext DefaultPassword value in the registry.
            let _ = winlogon.delete_value("DefaultPassword");
            let _ = winlogon.delete_value("AutoLogonCount");
            winlogon.set_value("DefaultUserName", &validated_user)?;
            winlogon.set_value("DefaultDomainName", &validated_domain)?;
            winlogon.set_value("AutoAdminLogon", &"1")?;
            Ok(())
        })();
        if write_winlogon.is_err() {
            let _ = set_lsa_default_password(None);
            return Err(EXIT_FAILED);
        }

        // Record Aster's ownership and relax Windows 11's Hello-only passwordless flag if needed,
        // remembering its previous value so disable/uninstall can restore it verbatim.
        if let Ok((aster_key, _)) = machine.create_subkey_with_flags(
            ASTER_AUTOLOGON_KEY,
            KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
        ) {
            let _ = aster_key.set_value("Managed", &1u32);
            let _ = aster_key.set_value("User", &actual_account);
            if let Ok(pwless) = machine.open_subkey_with_flags(
                PASSWORDLESS_KEY,
                KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
            ) {
                if let Ok(prev) = pwless.get_value::<u32, _>(PASSWORDLESS_VALUE) {
                    if prev != 0 {
                        // Preserve the earliest saved value if Aster already changed it once.
                        if aster_key.get_value::<u32, _>("PreviousPasswordLess").is_err() {
                            let _ = aster_key.set_value("PreviousPasswordLess", &prev);
                        }
                        let _ = pwless.set_value(PASSWORDLESS_VALUE, &0u32);
                    }
                }
            }
            disable_console_lock_on_wake(&aster_key);
        }
        Ok(())
    }

    fn apply_disable(only_if_managed: bool) -> Result<(), i32> {
        let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
        let managed = aster_managed();
        if only_if_managed && !managed {
            return Ok(());
        }

        // Remove the LSA Secret and any plaintext registry copy, and turn off AutoAdminLogon.
        set_lsa_default_password(None)?;
        if let Ok(winlogon) = machine.open_subkey_with_flags(WINLOGON_KEY, KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY) {
            let _ = winlogon.set_value("AutoAdminLogon", &"0");
            let _ = winlogon.delete_value("DefaultPassword");
            let _ = winlogon.delete_value("AutoLogonCount");
        }

        // Restore Windows 11's DevicePasswordLessBuildVersion and sleep wakeup lock if Aster changed them.
        if let Ok(aster_key) = machine.open_subkey_with_flags(ASTER_AUTOLOGON_KEY, KEY_READ | KEY_WOW64_64KEY) {
            if let Ok(prev) = aster_key.get_value::<u32, _>("PreviousPasswordLess") {
                if let Ok(pwless) = machine.open_subkey_with_flags(
                    PASSWORDLESS_KEY,
                    KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
                ) {
                    let _ = pwless.set_value(PASSWORDLESS_VALUE, &prev);
                }
            }
            restore_console_lock_on_wake(&aster_key);
        }
        if let Ok(aster_root) = machine.open_subkey_with_flags(r"SOFTWARE\Aster", KEY_SET_VALUE | KEY_WOW64_64KEY) {
            let _ = aster_root.delete_subkey_all("AutoLogon");
        }
        Ok(())
    }

    pub fn run_from_command_line() -> ! {
        let args: Vec<String> = std::env::args().skip(2).collect();
        let code = match Action::parse(&args) {
            Some(Action::Enable { expected_account, owner_hwnd }) => {
                match apply_enable(&expected_account, owner_hwnd) {
                    Ok(()) => EXIT_OK,
                    Err(code) => code,
                }
            }
            Some(Action::Disable) => match apply_disable(false) {
                Ok(()) => EXIT_OK,
                Err(code) => code,
            },
            Some(Action::CleanupUninstall) => match apply_disable(true) {
                Ok(()) => EXIT_OK,
                Err(code) => code,
            },
            None => EXIT_FAILED,
        };
        std::process::exit(code);
    }
}

/// Formats a Windows GUID into lowercase canonical `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` form.
fn format_guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> String {
    let tail = u64::from_be_bytes(d4);
    format!("{d1:08x}-{d2:04x}-{d3:04x}-{:04x}-{:012x}", tail >> 48, tail & 0xffff_ffff_ffff)
}

/// Parses a canonical `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` GUID string.
fn parse_guid(text: &str) -> Option<(u32, u16, u16, [u8; 8])> {
    let mut parts = text.trim().split('-');
    let (a, b, c, d, e) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || a.len() != 8 || b.len() != 4 || c.len() != 4 || d.len() != 4 || e.len() != 12 {
        return None;
    }
    let d1 = u32::from_str_radix(a, 16).ok()?;
    let d2 = u16::from_str_radix(b, 16).ok()?;
    let d3 = u16::from_str_radix(c, 16).ok()?;
    let hi = u16::from_str_radix(d, 16).ok()?;
    let lo = u64::from_str_radix(e, 16).ok()?;
    let tail = ((hi as u64) << 48) | lo;
    Some((d1, d2, d3, tail.to_be_bytes()))
}

fn format_lock_pair(ac: Option<u32>, dc: Option<u32>) -> String {
    let fmt = |v: Option<u32>| v.map_or_else(|| "-".to_owned(), |n| n.to_string());
    format!("{},{}", fmt(ac), fmt(dc))
}

fn parse_lock_pair(text: &str) -> Option<(Option<u32>, Option<u32>)> {
    let (ac, dc) = text.trim().split_once(',')?;
    let parse_side = |s: &str| match s.trim() {
        "-" => Some(None),
        num => num.parse::<u32>().ok().map(Some),
    };
    Some((parse_side(ac)?, parse_side(dc)?))
}

/// Entry point for `aster.exe --windows-autologon ...` (elevated one-shot helper).
pub fn run_from_command_line() {
    #[cfg(windows)]
    native::run_from_command_line();
    #[cfg(not(windows))]
    std::process::exit(1);
}

#[tauri::command]
pub async fn windows_autologon_status() -> Result<AutoLogonStatus, String> {
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn_blocking(native::status)
            .await
            .map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    {
        Ok(AutoLogonStatus::default())
    }
}

#[tauri::command]
pub async fn windows_autologon_set(app: tauri::AppHandle, enabled: bool) -> Result<AutoLogonStatus, String> {
    #[cfg(windows)]
    {
        use tauri::Manager;
        let owner_hwnd = app.get_window("main")
            .and_then(|w| w.hwnd().ok())
            .map(|h| h.0 as usize)
            .unwrap_or(0);
        tauri::async_runtime::spawn_blocking(move || native::set(enabled, owner_hwnd))
            .await
            .map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = (app, enabled);
        Err(FAILED.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_actions_parse_strictly() {
        let s = |xs: &[&str]| xs.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            Action::parse(&s(&["enable", r"PC\David"])),
            Some(Action::Enable { expected_account: r"PC\David".into(), owner_hwnd: 0 })
        );
        assert_eq!(
            Action::parse(&s(&["enable", r"PC\David", "12345"])),
            Some(Action::Enable { expected_account: r"PC\David".into(), owner_hwnd: 12345 })
        );
        assert_eq!(Action::parse(&s(&["disable"])), Some(Action::Disable));
        assert_eq!(Action::parse(&s(&["cleanup-uninstall"])), Some(Action::CleanupUninstall));
        for bad in [
            &[][..],
            &["enable"][..],
            &["enable", "   "][..],
            &["enable", r"PC\David", "not-a-number"][..],
            &["disable", "extra"][..],
            &["unknown"][..],
        ] {
            assert_eq!(Action::parse(&s(bad)), None, "unexpectedly parsed {bad:?}");
        }
    }

    #[test]
    fn account_matching_handles_local_domain_and_microsoft_accounts() {
        assert!(same_account("DESKTOP", "David", "DESKTOP", "David", None));
        assert!(same_account("", "david", "DESKTOP", "David", None));
        assert!(same_account(".", "David", "DESKTOP", "David", None));
        assert!(same_account("", r"DESKTOP\David", "DESKTOP", "David", None));
        assert!(!same_account("OTHER", "David", "DESKTOP", "David", None));
        assert!(!same_account("DESKTOP", "Guest", "DESKTOP", "David", None));

        // Microsoft Account UPN matches regardless of how Winlogon formats it.
        assert!(same_account("", "david@outlook.com", "DESKTOP", "David", Some("david@outlook.com")));
        assert!(same_account("", r"MicrosoftAccount\david@outlook.com", "DESKTOP", "David", Some("david@outlook.com")));
        assert!(same_account("MicrosoftAccount", "david@outlook.com", "DESKTOP", "David", Some("david@outlook.com")));
        assert!(!same_account("", "other@outlook.com", "DESKTOP", "David", Some("david@outlook.com")));
    }

    #[test]
    fn status_distinguishes_current_user_other_user_and_disabled() {
        let disabled = classify_status(Some("0"), Some("PC"), Some("David"), false, true, "PC", "David", None);
        assert!(!disabled.enabled && !disabled.managed_by_aster && disabled.other_user.is_none() && disabled.passwordless_policy);

        let mine = classify_status(Some("1"), Some("PC"), Some("David"), true, false, "PC", "David", None);
        assert!(mine.enabled && mine.managed_by_aster && mine.other_user.is_none());

        let other = classify_status(Some("1"), Some("PC"), Some("Alice"), false, false, "PC", "David", None);
        assert!(!other.enabled && !other.managed_by_aster && other.other_user.as_deref() == Some(r"PC\Alice"));
    }

    #[test]
    fn lock_marker_round_trip() {
        let dir = std::env::temp_dir().join(format!("aster-console-logon-test-{}", std::process::id()));
        let marker = dir.join(LOCK_MARKER);
        sync_lock_marker_at(&marker, true);
        assert!(marker.is_file());
        sync_lock_marker_at(&marker, false);
        assert!(!marker.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn power_scheme_guid_and_lock_pair_round_trip() {
        let guid_str = "381b4222-f694-41f0-9685-ff5bb260df2e";
        let (d1, d2, d3, d4) = parse_guid(guid_str).expect("valid GUID");
        assert_eq!(format_guid(d1, d2, d3, d4), guid_str);
        assert_eq!(parse_guid("not-a-guid"), None);
        assert_eq!(parse_guid("381b4222-f694-41f0-9685-ff5bb260df2e-extra"), None);

        assert_eq!(parse_lock_pair(&format_lock_pair(Some(1), Some(1))), Some((Some(1), Some(1))));
        assert_eq!(parse_lock_pair(&format_lock_pair(Some(1), None)), Some((Some(1), None)));
        assert_eq!(parse_lock_pair(&format_lock_pair(None, Some(0))), Some((None, Some(0))));
        assert_eq!(parse_lock_pair("invalid"), None);
    }
}
