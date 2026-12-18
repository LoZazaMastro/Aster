//! The Windows side of the sign-in launcher's guard (`shell_guard.rs`): the child it owns, the
//! pipe that child reports on, one launcher a session, the recovery chord, and what it can see of
//! the session. It never names a process it did not start, writes no registry value and starts no
//! Explorer: opening the desktop stays in `shell_mode.rs`, handed in as `Desktop`.
//!
//! Contract with the child (Codex's side): `--shell-ready-handle=<hex>` names the write end of an
//! anonymous pipe made here, the only handle the child inherits; it writes `P`, `W`, `U`.

use super::guard::{Child, Signals};
use std::{ffi::OsStr, io, os::windows::ffi::OsStrExt, path::Path, sync::{Arc, Mutex}};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME, GetLastError, SetHandleInformation, ERROR_ALREADY_EXISTS, HANDLE, HANDLE_FLAG_INHERIT, WAIT_TIMEOUT},
    Storage::FileSystem::ReadFile,
    System::{
        Pipes::CreatePipe,
        SystemInformation::GetTickCount,
        RemoteDesktop::{WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION},
        Threading::{
            CreateMutexW, CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess, GetProcessId, GetProcessTimes,
            InitializeProcThreadAttributeList, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
            EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTUPINFOEXW,
        },
    },
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT},
        WindowsAndMessaging::{GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PeekMessageW, MSG, PM_REMOVE, SM_CMONITORS, WM_HOTKEY},
    },
};

struct Owned(HANDLE);
// A kernel handle may be used from any thread.
unsafe impl Send for Owned {}
impl Drop for Owned {
    fn drop(&mut self) { unsafe { CloseHandle(self.0) }; }
}

fn wide(text: &OsStr) -> Vec<u16> { text.encode_wide().chain([0]).collect() }

/// One argument as `CommandLineToArgvW` reads it back.
fn quoted(argument: &str) -> String {
    if !argument.is_empty() && !argument.contains([' ', '\t', '"']) { return argument.to_owned(); }
    let mut out = String::from('"');
    let mut slashes = 0;
    for character in argument.chars() {
        match character {
            '\\' => slashes += 1,
            '"' => { out.extend(std::iter::repeat_n('\\', slashes * 2 + 1)); slashes = 0; out.push('"'); continue; }
            _ => { out.extend(std::iter::repeat_n('\\', slashes)); slashes = 0; }
        }
        if character != '\\' { out.push(character); }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}

/// The Aster this launcher started: its process handle, and what it has said on its pipe.
pub struct Started {
    process: Owned,
    signals: Arc<Mutex<Signals>>,
}

impl Started {
    /// Starts `exe` with `arguments` plus `--shell-ready-handle=<hex>`. The child inherits that one
    /// handle and nothing else, whatever other inheritable handles this process holds.
    pub fn start(exe: &Path, arguments: &[&str]) -> io::Result<Self> {
        let failed = || io::Error::last_os_error();
        let (mut read, mut write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
        if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 { return Err(failed()); }
        let (read, write) = (Owned(read), Owned(write));
        if unsafe { SetHandleInformation(write.0, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 { return Err(failed()); }

        let mut size = 0;
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
        let mut attributes = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        let list = attributes.as_mut_ptr().cast();
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) } == 0 { return Err(failed()); }
        let inherited = [write.0];
        let listed = unsafe {
            UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, inherited.as_ptr().cast(),
                std::mem::size_of_val(&inherited), std::ptr::null_mut(), std::ptr::null())
        };
        let mut line = quoted(&exe.to_string_lossy());
        for argument in arguments { line.push(' '); line.push_str(&quoted(argument)); }
        line.push_str(&format!(" --shell-ready-handle={:x}", write.0 as usize));
        let mut line = wide(OsStr::new(&line));
        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = list;
        let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        let created = listed != 0 && unsafe {
            CreateProcessW(wide(exe.as_os_str()).as_ptr(), line.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 1,
                EXTENDED_STARTUPINFO_PRESENT, std::ptr::null(), std::ptr::null(), &startup.StartupInfo, &mut process)
        } != 0;
        let error = failed();
        unsafe { DeleteProcThreadAttributeList(list) };
        // The launcher's own copy of the write end goes at once: the pipe then ends when the child's does.
        drop(write);
        if !created { return Err(error); }
        unsafe { CloseHandle(process.hThread) };

        let signals = Arc::new(Mutex::new(Signals::default()));
        let heard = signals.clone();
        let process = Owned(process.hProcess);
        let reader = std::thread::Builder::new().name("shell-startup-reader".into()).spawn(move || {
            // The whole handle moves to this thread, which closes it when the pipe ends.
            let read = read;
            let mut bytes = [0u8; 64];
            loop {
                let mut count = 0;
                if unsafe { ReadFile(read.0, bytes.as_mut_ptr(), bytes.len() as u32, &mut count, std::ptr::null_mut()) } == 0 || count == 0 { return; }
                heard.lock().unwrap_or_else(|error| error.into_inner()).feed(&bytes[..count as usize]);
            }
        });
        if let Err(error) = reader {
            unsafe { TerminateProcess(process.0, 1); }
            return Err(error);
        }
        Ok(Self { process, signals })
    }

    pub fn state(&self) -> Child {
        if unsafe { WaitForSingleObject(self.process.0, 0) } == WAIT_TIMEOUT { return Child::Running; }
        let mut code = 1;
        Child::Exited { clean: unsafe { GetExitCodeProcess(self.process.0, &mut code) } != 0 && code == 0 }
    }

    pub fn signals(&self) -> Signals { *self.signals.lock().unwrap_or_else(|error| error.into_inner()) }

    pub fn pid(&self) -> Option<u32> {
        let pid = unsafe { GetProcessId(self.process.0) };
        (pid != 0).then_some(pid)
    }

    pub fn identity(&self) -> Option<(u32, u64)> {
        Some((self.pid()?, process_creation_time(self.process.0)?))
    }

    /// Ends this process, through the handle received when it was started: never by name or id.
    pub fn end(&self) -> bool { unsafe { TerminateProcess(self.process.0, 1) != 0 } }
}

pub fn process_creation_time(process: HANDLE) -> Option<u64> {
    let (mut created, mut exit, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    if unsafe { GetProcessTimes(process, &mut created, &mut exit, &mut kernel, &mut user) } == 0 { return None; }
    Some(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}


/// Windows drops this session-local claim when the process ends.
pub struct OnlyLauncher { _mutex: Owned }

impl OnlyLauncher {
    pub fn claim() -> io::Result<Option<Self>> {
        let name = wide(OsStr::new(r"Local\LoZazaMastro.Aster.SignInLauncher"));
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() { return Err(io::Error::last_os_error()); }
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        Ok((!existed).then_some(Self { _mutex: Owned(handle) }))
    }
}

/// Reserve the keyboard shortcut for this thread. Count continuous key state, independently of
/// repeat settings. A new shortcut message resets the duration if its release fell between polls.
pub struct RecoveryChord {
    pressed: bool,
    taps: RecoveryTaps,
}

#[derive(Default)]
struct RecoveryTaps {
    foreground: Option<(isize, u32)>,
    first: Option<u32>,
}

impl RecoveryTaps {
    const MIN_INTERVAL: u32 = 200;
    const MAX_INTERVAL: u32 = 2_000;
    const MAX_EVENT_AGE: u32 = 600;

    fn sample(&mut self, foreground: Option<(isize, u32)>, raw_all_zero: bool,
        notification: Option<u32>, now: u32) -> bool {
        if self.foreground != foreground {
            self.foreground = foreground;
            self.first = None;
            return false;
        }
        if foreground.is_none() || !raw_all_zero {
            self.first = None;
            return false;
        }
        let Some(at) = notification else {
            if self.first.is_some_and(|first| now.wrapping_sub(first) > Self::MAX_INTERVAL) {
                self.first = None;
            }
            return false;
        };
        if now.wrapping_sub(at) > Self::MAX_EVENT_AGE {
            self.first = None;
            return false;
        }
        let Some(first) = self.first.replace(at) else { return false };
        let span = at.wrapping_sub(first);
        if span > Self::MAX_INTERVAL { return false; }
        self.first = None;
        span >= Self::MIN_INTERVAL
    }
}

fn shortcut_foreground() -> Option<(isize, u32)> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() || unsafe { IsWindowVisible(hwnd) } == 0 || unsafe { IsIconic(hwnd) } != 0 {
        return None;
    }
    let mut pid = 0;
    (unsafe { GetWindowThreadProcessId(hwnd, &mut pid) } != 0 && pid != 0).then_some((hwnd as isize, pid))
}

impl RecoveryChord {
    const ID: i32 = 1;
    const KEY: i32 = b'D' as i32;
    const MODS: u32 = MOD_CONTROL | MOD_ALT | MOD_SHIFT;

    pub fn register() -> Option<Self> {
        let mut message = MSG::default();
        unsafe { PeekMessageW(&mut message, std::ptr::null_mut(), WM_HOTKEY, WM_HOTKEY, 0); }
        let options = Self::MODS | MOD_NOREPEAT;
        (unsafe { RegisterHotKey(std::ptr::null_mut(), Self::ID, options, Self::KEY as u32) } != 0)
            .then(|| Self { pressed: false, taps: RecoveryTaps::default() })
    }

    /// Returns continuous hold and, independently, a double press when key reads give no state.
    pub fn sample(&mut self, enabled: bool) -> (bool, bool) {
        let foreground = enabled.then(shortcut_foreground).flatten();
        let mut message = MSG::default();
        let mut notification = None;
        let mut multiple = false;
        while unsafe { PeekMessageW(&mut message, std::ptr::null_mut(), WM_HOTKEY, WM_HOTKEY, PM_REMOVE) } != 0 {
            let modifiers = message.lParam as u32 & 0xffff;
            let key = message.lParam as u32 >> 16;
            if message.hwnd.is_null() && message.wParam == Self::ID as usize
                && modifiers & !MOD_NOREPEAT == Self::MODS && key == Self::KEY as u32
            {
                multiple |= notification.replace(message.time).is_some();
            }
        }
        if !enabled {
            self.pressed = false;
            self.taps = RecoveryTaps::default();
            return (false, false);
        }
        let raw = [0x11, 0x12, 0x10, Self::KEY].map(|key| unsafe { GetAsyncKeyState(key) });
        let started = notification.is_some();
        let down = raw.iter().all(|state| *state < 0);
        self.pressed = down && (self.pressed || started);
        let foreground = foreground.filter(|identity| shortcut_foreground() == Some(*identity));
        let twice = self.taps.sample(foreground, !multiple && raw.iter().all(|state| *state == 0),
            notification, unsafe { GetTickCount() });
        (self.pressed && !started, twice)
    }
}

impl Drop for RecoveryChord {
    fn drop(&mut self) { unsafe { UnregisterHotKey(std::ptr::null_mut(), Self::ID); } }
}

/// Someone could be looking: a display is attached and the session is not locked. Anything that
/// cannot be read counts as "yes": a wrong "no" would stop the guard's clock for good.
pub fn watchable(aster_pid: Option<u32>) -> bool {
    if unsafe { GetSystemMetrics(SM_CMONITORS) } == 0 { return false; }
    // Full occlusion by another startup app can suspend WebView's frame callbacks while it is healthy.
    let front = unsafe { GetForegroundWindow() };
    if let Some(aster) = aster_pid.filter(|_| !front.is_null() && unsafe { IsWindowVisible(front) } != 0) {
        let mut owner = 0;
        if unsafe { GetWindowThreadProcessId(front, &mut owner) } != 0 && owner != aster { return false; }
    }
    let (mut data, mut size) = (std::ptr::null_mut::<u16>(), 0u32);
    if unsafe { WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut data, &mut size) } == 0 || data.is_null() { return true; }
    let info = data.cast::<WTSINFOEXW>();
    // WTS_SESSIONSTATE_LOCK is 0 and WTS_SESSIONSTATE_UNLOCK is 1 since Windows 8.
    let locked = size as usize >= std::mem::size_of::<WTSINFOEXW>() && unsafe { (*info).Level == 1 && (*info).Data.WTSInfoExLevel1.SessionFlags == 0 };
    unsafe { WTSFreeMemory(data.cast()) };
    !locked
}
