// Aster, © 2026 LoZazaMastro. GPL-3.0-or-later with the terms in NOTICE.md: keep this line.
//! Child side of the sign-in launcher's private P/W/U pipe. Ordinary Aster starts never open it.

use tauri::Webview;

#[tauri::command]
pub fn aster_shell_bootstrap(webview: Webview) -> bool {
    #[cfg(windows)]
    return native::trusted_main(&webview) && native::pending();
    #[cfg(not(windows))]
    {
        let _ = webview;
        false
    }
}

#[tauri::command]
pub fn aster_shell_boot_usable(webview: Webview) -> bool {
    #[cfg(windows)]
    return native::usable(&webview);
    #[cfg(not(windows))]
    {
        let _ = webview;
        false
    }
}

#[tauri::command]
pub fn aster_shell_boot_progress(webview: Webview, milestone: String) {
    #[cfg(windows)]
    native::web_progress(&webview, &milestone);
    #[cfg(not(windows))]
    let _ = (webview, milestone);
}

#[cfg(windows)]
pub(crate) use native::{attach_window, begin, pending, progress, same_executable_parent};

#[cfg(windows)]
mod native {
    use super::*;
    use tauri::Window;
    use std::{
        ffi::{OsStr, OsString},
        fs::File,
        io::Write,
        os::windows::{
            ffi::OsStringExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
        },
        path::{Path, PathBuf},
        sync::{
            atomic::{AtomicU8, Ordering},
            mpsc::{self, SyncSender},
            Arc, Mutex, OnceLock,
        },
    };
    use windows_sys::Win32::{
        Foundation::{
            GetHandleInformation, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, HWND,
            INVALID_HANDLE_VALUE, RECT,
        },
        Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
        Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Pipes::{GetNamedPipeInfo, GetNamedPipeServerProcessId, PIPE_SERVER_END},
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::WindowsAndMessaging::{
            GetClientRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        },
    };

    const WAITING: u8 = 0;
    const WRITING: u8 = 1;
    const SENT: u8 = 2;
    const CLOSED: u8 = 3;
    const WINDOW: u32 = 1 << 31;
    const WEB_STEPS: &[&str] = &[
        "module-ready", "settings", "cached-library", "running-games", "accounts", "initial-state-ready", "update-check",
        "update-waiting", "update-complete", "library-enrichment", "library-scan", "library-ready", "gaming-mode-status",
        "stremio-status", "music-status", "services-ready", "welcome-motion-start", "welcome-ready", "welcome-finished",
        "update-transfer-started", "update-transfer-half", "update-transfer-complete",
    ];
    static CHANNEL: OnceLock<Channel> = OnceLock::new();

    struct Channel {
        sender: SyncSender<u8>,
        result: Arc<AtomicU8>,
        seen: Mutex<u32>,
    }

    fn ready_handle() -> Option<HANDLE> {
        command_line_handle(std::env::args_os().skip(1))
    }

    fn command_line_handle(mut args: impl Iterator<Item = OsString>) -> Option<HANDLE> {
        if args.next().as_deref() != Some(OsStr::new("--gaming-mode"))
            || args.next().as_deref() != Some(OsStr::new(crate::shell_mode::FROM_LAUNCHER))
        {
            return None;
        }
        let arg = args.next()?;
        let digits = arg.to_str()?.strip_prefix("--shell-ready-handle=")?;
        if args.next().is_some()
            || digits.is_empty()
            || digits.len() > usize::BITS as usize / 4
            || !digits.bytes().all(|ch| ch.is_ascii_hexdigit())
        {
            return None;
        }
        let value = usize::from_str_radix(digits, 16).ok()?;
        (value != 0 && value <= isize::MAX as usize).then_some(value as HANDLE)
    }

    pub(crate) fn same_executable_parent() -> bool {
        parent_pid().is_some_and(same_executable)
    }

    fn parent_pid() -> Option<u32> {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return None;
        }
        let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut has_entry = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
        while has_entry {
            if entry.th32ProcessID == std::process::id() {
                return Some(entry.th32ParentProcessID);
            }
            has_entry = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
        }
        None
    }

    fn strip_verbatim(path: &Path) -> &Path {
        let Some(text) = path.to_str() else {
            return path;
        };
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            let bytes = rest.as_bytes();
            if bytes.first().is_some_and(u8::is_ascii_alphabetic)
                && bytes.get(1) == Some(&b':')
                && bytes.get(2) == Some(&b'\\')
            {
                return Path::new(rest);
            }
        }
        path
    }

    /// `Setup.cs` moves a running `aster.exe` aside to `aster.exe.<32-hex>.aster-old` during
    /// `--update`; the sign-in launcher keeps running under that renamed image until reboot.
    fn is_moved_aside_name(parent: &str, own: &str) -> bool {
        let Some(prefix) = parent.get(..own.len()) else {
            return false;
        };
        if !prefix.eq_ignore_ascii_case(own) {
            return false;
        }
        let Some(rest) = parent.get(own.len()..).and_then(|tail| tail.strip_prefix('.')) else {
            return false;
        };
        let Some(guid) = rest.get(..32) else {
            return false;
        };
        let Some(suffix) = rest.get(32..) else {
            return false;
        };
        guid.bytes().all(|byte| byte.is_ascii_hexdigit())
            && suffix.eq_ignore_ascii_case(".aster-old")
    }

    fn same_or_replaced_executable(parent: &Path, own: &Path) -> bool {
        let (parent, own) = (strip_verbatim(parent), strip_verbatim(own));
        if parent.as_os_str().eq_ignore_ascii_case(own.as_os_str()) {
            return true;
        }
        let (Some(parent_dir), Some(own_dir)) = (parent.parent(), own.parent()) else {
            return false;
        };
        if !parent_dir.is_absolute()
            || !parent_dir.as_os_str().eq_ignore_ascii_case(own_dir.as_os_str())
        {
            return false;
        }
        let (Some(parent_name), Some(own_name)) = (
            parent.file_name().and_then(OsStr::to_str),
            own.file_name().and_then(OsStr::to_str),
        ) else {
            return false;
        };
        is_moved_aside_name(parent_name, own_name)
    }

    fn same_executable(pid: u32) -> bool {
        let Some(own) = std::env::current_exe().ok() else {
            return false;
        };
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return false;
        }
        let process = unsafe { OwnedHandle::from_raw_handle(process) };
        let mut image = vec![0u16; 32768];
        let mut size = image.len() as u32;
        if unsafe {
            QueryFullProcessImageNameW(process.as_raw_handle(), 0, image.as_mut_ptr(), &mut size)
        } == 0
        {
            return false;
        }
        let parent = PathBuf::from(OsString::from_wide(&image[..size as usize]));
        same_or_replaced_executable(&parent, &own)
    }

    fn inherited_writer() -> Option<File> {
        let handle = ready_handle()?;
        let mut peer = 0;
        let mut pipe_flags = 0;
        let mut handle_flags = 0;
        let null = std::ptr::null_mut();
        let valid = unsafe {
            GetFileType(handle) == FILE_TYPE_PIPE
                && GetHandleInformation(handle, &mut handle_flags) != 0
                && handle_flags & HANDLE_FLAG_INHERIT != 0
                && GetNamedPipeInfo(handle, &mut pipe_flags, null, null, null) != 0
                && pipe_flags & PIPE_SERVER_END == 0
                && GetNamedPipeServerProcessId(handle, &mut peer) != 0
        };
        if !valid || parent_pid() != Some(peer) || !same_executable(peer) {
            return None;
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        // WebView2, games and second launches must not keep this pipe alive.
        if unsafe { SetHandleInformation(handle.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) } == 0 {
            return None;
        }
        Some(handle.into())
    }

    pub(crate) fn begin() {
        let Some(mut writer) = inherited_writer() else {
            return;
        };
        let (sender, queue) = mpsc::sync_channel(32);
        let result = Arc::new(AtomicU8::new(WAITING));
        let status = result.clone();
        // A stopped supervisor or full pipe must never block the UI or the startup thread.
        let thread = std::thread::Builder::new()
            .name("shell-startup-signal".into())
            .spawn(move || {
                while let Ok(signal) = queue.recv() {
                    if signal == 0 || writer.write_all(&[signal]).is_err() {
                        break;
                    }
                    if signal == b'U' {
                        status.store(SENT, Ordering::Release);
                        return;
                    }
                }
                status.store(CLOSED, Ordering::Release);
            });
        if thread.is_ok() {
            let _ = CHANNEL.set(Channel {
                sender,
                result,
                seen: Mutex::new(0),
            });
        }
    }

    pub(crate) fn pending() -> bool {
        CHANNEL
            .get()
            .is_some_and(|channel| channel.result.load(Ordering::Acquire) <= WRITING)
    }

    fn mark(channel: &Channel, bit: u32, signal: u8) -> bool {
        let Ok(mut seen) = channel.seen.lock() else {
            return false;
        };
        // Publish the bit only after sending, so a concurrent U cannot overtake W.
        if *seen & bit != 0 {
            return true;
        }
        if channel.result.load(Ordering::Acquire) != WAITING
            || channel.sender.try_send(signal).is_err()
        {
            return false;
        }
        *seen |= bit;
        true
    }

    pub(crate) fn progress(phase: &'static str) {
        let Some(channel) = CHANNEL.get() else { return };
        let bit = match phase {
            "enter" => 1 << 0,
            "setup-enter" => 1 << 1,
            "data-folders-ready" => 1 << 2,
            "log-ready" => 1 << 3,
            "state-loaded" => 1 << 4,
            "library-cache-ready" => 1 << 5,
            "webview-page-finished" => 1 << 6,
            "services-ready" => 1 << 7,
            "setup-complete" => 1 << 8,
            _ => return,
        };
        mark(channel, bit, b'P');
    }

    pub(super) fn web_progress(webview: &Webview, milestone: &str) {
        let Some(channel) = CHANNEL.get() else { return };
        if !pending() || !trusted_main(webview) { return; }
        let Some(index) = WEB_STEPS.iter().position(|step| *step == milestone) else { return };
        mark(channel, 1 << (9 + index), b'P');
    }

    pub(super) fn trusted_main(webview: &Webview) -> bool {
        if webview.window().label() != "main" {
            return false;
        }
        webview
            .url()
            .is_ok_and(|url| trusted_location(webview.label(), &url))
    }

    fn trusted_location(label: &str, url: &tauri::Url) -> bool {
        label == "main"
            && matches!(url.scheme(), "http" | "https")
            && url.host_str() == Some("tauri.localhost")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && matches!(url.path(), "/" | "/index.html")
    }

    fn window_is_usable(window: &Window) -> bool {
        let Ok(hwnd) = window.hwnd() else {
            return false;
        };
        let hwnd = hwnd.0 as HWND;
        let mut process = 0;
        let mut client = RECT::default();
        let mut cloaked = 0u32;
        unsafe {
            !hwnd.is_null()
                && GetWindowThreadProcessId(hwnd, &mut process) != 0
                && process == std::process::id()
                && IsWindowVisible(hwnd) != 0
                && IsIconic(hwnd) == 0
                && GetClientRect(hwnd, &mut client) != 0
                && client.right > client.left
                && client.bottom > client.top
                && DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED as u32,
                    (&mut cloaked as *mut u32).cast(),
                    4,
                ) >= 0
                && cloaked == 0
        }
    }

    pub(crate) fn attach_window(window: Window) {
        let Some(channel) = CHANNEL.get() else { return };
        if !crate::gaming_mode::active() {
            // The native startup deliberately fell back to the desktop.
            let _ = channel.sender.try_send(0);
            return;
        }
        if window_is_usable(&window) {
            mark(channel, WINDOW, b'W');
        }
        let observed = window.clone();
        window.on_window_event(move |event| {
            if matches!(
                event,
                tauri::WindowEvent::Focused(true) | tauri::WindowEvent::Resized(_)
            ) && pending()
                && window_is_usable(&observed)
            {
                mark(channel, WINDOW, b'W');
            }
        });
    }

    pub(super) fn usable(webview: &Webview) -> bool {
        let Some(channel) = CHANNEL.get() else {
            return false;
        };
        if !trusted_main(webview) {
            return false;
        }
        if channel.result.load(Ordering::Acquire) == SENT {
            return true;
        }
        if !crate::gaming_mode::active() || !window_is_usable(&webview.window()) {
            return false;
        }
        if mark(channel, WINDOW, b'W')
            && channel
                .result
                .compare_exchange(WAITING, WRITING, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            && channel.sender.try_send(b'U').is_err()
        {
            channel.result.store(CLOSED, Ordering::Release);
        }
        channel.result.load(Ordering::Acquire) == SENT
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn handle_is_bound_to_the_shell_startup_arguments() {
            let parse = |args: &[&str]| command_line_handle(args.iter().map(OsString::from));
            assert_eq!(
                parse(&["--gaming-mode", "--from-shell", "--shell-ready-handle=3Ac"]).unwrap()
                    as usize,
                0x3ac
            );
            for args in [
                &["--gaming-mode", "--shell-ready-handle=3ac"][..],
                &["--from-shell", "--gaming-mode", "--shell-ready-handle=3ac"],
                &[
                    "--gaming-mode",
                    "--from-shell",
                    "--shell-ready-handle=0x3ac",
                ],
                &["--gaming-mode", "--from-shell", "--shell-ready-handle=0"],
                &[
                    "--gaming-mode",
                    "--from-shell",
                    "--shell-ready-handle=fffffffffffffffff",
                ],
                &[
                    "--gaming-mode",
                    "--from-shell",
                    "--shell-ready-handle=3ac",
                    "--isolated-qa",
                ],
            ] {
                assert!(parse(args).is_none());
            }
        }

        #[test]
        fn boot_ipc_is_bound_to_the_main_local_webview() {
            let trusted = |label, url| trusted_location(label, &tauri::Url::parse(url).unwrap());
            assert!(trusted("main", "http://tauri.localhost/"));
            assert!(trusted("main", "https://tauri.localhost/index.html#/setup"));
            assert!(!trusted("panel", "http://tauri.localhost/"));
            assert!(!trusted("main", "https://tauri.localhost:8000/"));
            assert!(!trusted("main", "https://tauri.localhost.example/"));
            assert!(!trusted("main", "https://tauri.localhost/external.html"));
        }

        #[test]
        fn channel_queues_window_once_before_usable() {
            let (sender, queue) = mpsc::sync_channel(3);
            let result = Arc::new(AtomicU8::new(WAITING));
            let channel = Channel {
                sender,
                result,
                seen: Mutex::new(0),
            };
            assert!(mark(&channel, 1, b'P'));
            assert!(mark(&channel, WINDOW, b'W'));
            assert!(mark(&channel, WINDOW, b'W'));
            channel.result.store(WRITING, Ordering::Release);
            assert!(!mark(&channel, 2, b'P'));
            channel.sender.try_send(b'U').unwrap();
            assert_eq!(queue.try_iter().collect::<Vec<_>>(), b"PWU");
        }

        #[test]
        fn parent_matches_same_executable_or_update_backup_in_same_folder() {
            let own = Path::new(r"C:\Program Files\Aster\aster.exe");
            for accepted in [
                r"C:\Program Files\Aster\aster.exe",
                r"c:\program files\aster\ASTER.EXE",
                r"\\?\C:\Program Files\Aster\aster.exe",
                r"C:\Program Files\Aster\aster.exe.0123456789abcdef0123456789abcdef.aster-old",
                r"c:\program files\aster\ASTER.EXE.0123456789ABCDEF0123456789abcdef.ASTER-OLD",
                r"\\?\C:\Program Files\Aster\aster.exe.0123456789abcdef0123456789abcdef.aster-old",
            ] {
                assert!(same_or_replaced_executable(Path::new(accepted), own), "{accepted}");
            }
            for rejected in [
                r"C:\Temp\aster.exe",
                r"C:\Temp\aster.exe.0123456789abcdef0123456789abcdef.aster-old",
                r"C:\Program Files\Aster\sub\aster.exe.0123456789abcdef0123456789abcdef.aster-old",
                r"C:\Program Files\Aster\other.exe.0123456789abcdef0123456789abcdef.aster-old",
                r"C:\Program Files\Aster\aster.exe.official.bak",
                r"C:\Program Files\Aster\aster.exe.0123456789abcdef0123456789abcde.aster-old",
                r"C:\Program Files\Aster\aster.exe.0123456789abcdef0123456789abcdef0.aster-old",
                r"C:\Program Files\Aster\aster.exe.0123456789abcdef0123456789abcdeg.aster-old",
                r"C:\Program Files\Aster\aster.exe.0123456789abcdef0123456789abcdef.aster-old.exe",
                r"C:\Program Files\Aster\aster.exe.0123456789abcdef0123456789abcdef.old",
                r"aster.exe.0123456789abcdef0123456789abcdef.aster-old",
            ] {
                assert!(!same_or_replaced_executable(Path::new(rejected), own), "{rejected}");
            }
            assert!(!same_or_replaced_executable(
                Path::new(r"C:\Program Files\Aster\äster.exe"),
                own,
            ));
        }
    }
}
