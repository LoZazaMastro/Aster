//! The controller in windows that run as administrator.
//!
//! Windows keeps input from ordinary programs out of elevated windows (UIPI). The one supported way
//! through is UI Access, the permission of the on-screen keyboard and screen readers: the program must
//! ask for it in its manifest, be signed by a certificate this PC trusts and live in a folder only
//! administrators can change. Aster's setup makes that program on this PC, the way AutoHotkey's
//! EnableUIAccess does (see CREDITS.md): a copy of aster.exe whose manifest asks for UI Access, put in
//! Common Files\Aster\Controller whatever folder Aster itself is in, and signed with a certificate made
//! for this PC alone whose private key is deleted as soon as the copy is signed (Setup.cs, ControllerAccess).
//!
//! Only that copy has UI Access, never aster.exe: Windows gives a UI Access process high integrity, and
//! every game, emulator and browser process Aster starts would inherit it. The copy does one thing, a
//! controller session of setup_pad.rs, for a game's elevated setup or for an app or Windows program
//! running as administrator: it reads the physical pad itself, starts no programs and accepts no commands.
//! Without the copy (an older setup, Smart App Control, a refused signature) Aster keeps its earlier
//! ways: the setup's scheduled task, or Windows asking.

use std::{os::windows::ffi::OsStrExt, path::PathBuf, sync::atomic::{AtomicBool, Ordering}};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
    Security::{GetTokenInformation, TokenUIAccess, TOKEN_QUERY},
    System::Threading::{GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject},
    UI::Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
};

use crate::failure::{self, Code};

/// The signed copy's file name. Setup.cs uses the same name.
pub(crate) const HELPER: &str = "aster-uiaccess.exe";

/// The copy's exit code when Windows started it without UI Access (signature or folder refused).
pub(crate) const NO_UI_ACCESS: u32 = 42;

// Once Windows has refused the copy in this session, Aster stops trying until it restarts.
static REFUSED: AtomicBool = AtomicBool::new(false);

fn folder() -> Option<PathBuf> {
    let common = std::env::var_os("CommonProgramW6432").or_else(|| std::env::var_os("CommonProgramFiles"))?;
    Some(PathBuf::from(common).join("Aster").join("Controller"))
}

/// The signed copy, when the setup made one.
pub(crate) fn helper_path() -> Option<PathBuf> {
    folder().map(|dir| dir.join(HELPER)).filter(|path| path.is_file())
}

/// Whether this process is the signed copy.
pub(crate) fn is_helper() -> bool {
    std::env::current_exe().is_ok_and(|exe| named_helper(&exe))
}

fn named_helper(exe: &std::path::Path) -> bool {
    exe.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(HELPER))
}

/// Whether Windows gave this process UI Access.
pub(crate) fn active() -> bool {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 { return false; }
        let mut value: u32 = 0;
        let mut size = 0;
        let ok = GetTokenInformation(token, TokenUIAccess, (&mut value as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32, &mut size);
        CloseHandle(token);
        ok != 0 && value != 0
    }
}

/// The aster.exe the setup installed (its folder in Windows Settings → Apps).
pub(crate) fn installed_aster() -> Option<PathBuf> {
    use winreg::{enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY}, RegKey};
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Aster", KEY_READ | KEY_WOW64_64KEY).ok()?;
    let folder: String = key.get_value("InstallLocation").ok()?;
    Some(std::path::Path::new(folder.trim().trim_matches('"')).join("aster.exe"))
}

/// Whether this aster.exe is the installed one: only that one may start the signed copy.
fn from_installed_aster() -> bool {
    let (Some(installed), Ok(exe)) = (installed_aster(), std::env::current_exe()) else { return false };
    crate::launcher::normalize_path(&installed.to_string_lossy()) == crate::launcher::normalize_path(&exe.to_string_lossy())
}

/// Whether the signed copy can be tried now.
pub(crate) fn available() -> bool {
    !REFUSED.load(Ordering::Acquire) && helper_path().is_some() && from_installed_aster()
}

/// Starts the signed copy with `arguments`. Windows itself grants UI Access while starting it (no
/// prompt); a plain CreateProcess can't, so it goes through the shell. None when the copy is missing
/// or Windows didn't give it UI Access: the caller then takes its earlier path.
pub(crate) fn start(arguments: &str) -> Option<HANDLE> {
    if !available() { return None; }
    let path = helper_path()?;
    let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let dir: Vec<u16> = path.parent()?.as_os_str().encode_wide().chain([0]).collect();
    let args: Vec<u16> = arguments.encode_utf16().chain([0]).collect();
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
        info.lpFile = file.as_ptr();
        info.lpDirectory = dir.as_ptr();
        info.lpParameters = args.as_ptr();
        if ShellExecuteExW(&mut info) == 0 || info.hProcess.is_null() {
            REFUSED.store(true, Ordering::Release);
            failure::warn(Code::UiAccessLaunchFailed, &format!("controller helper did not start (error {})",
                windows_sys::Win32::Foundation::GetLastError()));
            return None;
        }
        // The copy checks its own permission before anything else, so a refusal ends it at once.
        if WaitForSingleObject(info.hProcess, 400) == WAIT_OBJECT_0 {
            let mut code = 0;
            if GetExitCodeProcess(info.hProcess, &mut code) != 0 && code == NO_UI_ACCESS {
                CloseHandle(info.hProcess);
                REFUSED.store(true, Ordering::Release);
                failure::warn(Code::UiAccessMissing, "Windows started the controller helper without UI Access");
                return None;
            }
        }
        Some(info.hProcess)
    }
}

/// The signed copy's own entry point. It runs only the controller session, and only with UI Access:
/// any other use of this copy (Aster itself, an elevated mode) ends here.
pub fn run_helper() {
    if !active() { std::process::exit(NO_UI_ACCESS as i32); }
    match std::env::args().nth(1).as_deref() {
        Some("--setup-pad") => crate::setup_pad::run_setup_pad(),
        // Item 14: the same kind of session for an app or Windows program running as administrator.
        Some("--app-pad") => crate::setup_pad::run_app_pad(),
        _ => std::process::exit(2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helper_lives_in_common_files_not_next_to_aster() {
        if let Some(dir) = folder() {
            let text = dir.to_string_lossy().to_ascii_lowercase();
            assert!(text.ends_with(r"\aster\controller"), "{text}");
        }
        assert!(!is_helper());
    }

    #[test]
    fn only_the_signed_copy_s_name_makes_a_process_the_helper() {
        use std::path::Path;
        assert!(named_helper(Path::new(r"C:\Program Files\Common Files\Aster\Controller\aster-uiaccess.exe")));
        assert!(named_helper(Path::new(r"C:\Program Files\Common Files\Aster\Controller\ASTER-UIACCESS.EXE")));
        for other in [r"C:\Program Files\Aster\aster.exe", r"D:\aster-uiaccess.exe.bak", r"D:\aster-uiaccess\aster.exe", r"D:\uiaccess.exe"] {
            assert!(!named_helper(Path::new(other)), "{other}");
        }
    }
}
