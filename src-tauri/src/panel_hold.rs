//! The game stays still while the Control Center is over it.
//!
//! Andrea, 23 Dec: «noi dobbiamo trovare delle soluzioni che vadano bene per tutti i giochi in generale».
//! Many games read the pad without looking at which window is in front, and Windows has no way to take a pad
//! away from one program only. So the game itself rests while the panel is over it, as on a console, whatever
//! it uses to read the pad, and goes on as the panel leaves.
//!
//! - Windows 11 ties the rest to a handle: if Aster ends in any way, the game goes on by itself. On Windows 10
//!   a note on disk lets the next Aster wake a game left behind.
//! - A game with an anti-cheat is never touched.
//! - A game with an open network session breathes for a moment every so often, with the pad at rest, so that
//!   the other side does not take it for gone.
//! - If Aster's own interface stops answering, the game goes on at once.

use std::{path::PathBuf, sync::{atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering}, Mutex}, time::{Duration, Instant}};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND},
    System::{LibraryLoader::{GetModuleHandleW, GetProcAddress}, Threading::OpenProcess},
};

const PROCESS_SUSPEND_RESUME: u32 = 0x0800;
const PROCESS_SET_INFORMATION: u32 = 0x0200;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
/// How long a game with a network session rests at a time, and how long it breathes.
const REST: Duration = Duration::from_secs(12);
const BREATH: Duration = Duration::from_millis(350);
/// The interface did not answer for this long: something waits for the game.
const STUCK: Duration = Duration::from_millis(1500);

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSuspendProcess(process: HANDLE) -> i32;
    fn NtResumeProcess(process: HANDLE) -> i32;
}
type CreateChange = unsafe extern "system" fn(*mut HANDLE, u32, *const std::ffi::c_void, HANDLE, u64) -> i32;
type Change = unsafe extern "system" fn(HANDLE, HANDLE, i32, *const std::ffi::c_void, usize, u64) -> i32;

/// Windows 11's calls. They are missing on Windows 10.
fn state_change() -> Option<(CreateChange, Change)> {
    unsafe {
        let ntdll = GetModuleHandleW(windows_sys::w!("ntdll.dll"));
        if ntdll.is_null() { return None; }
        let create = GetProcAddress(ntdll, c"NtCreateProcessStateChange".as_ptr().cast())?;
        let change = GetProcAddress(ntdll, c"NtChangeProcessState".as_ptr().cast())?;
        Some((std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateChange>(create),
            std::mem::transmute::<unsafe extern "system" fn() -> isize, Change>(change)))
    }
}

/// A process at rest. Dropping it lets the process go on.
struct Still { process: HANDLE, state: HANDLE }
unsafe impl Send for Still {}

impl Still {
    fn new(pid: u32, birth: u64) -> Result<Self, i32> {
        unsafe {
            let process = OpenProcess(PROCESS_SUSPEND_RESUME | PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() { return Err(windows_sys::Win32::Foundation::GetLastError() as i32); }
            let still = Self { process, state: std::ptr::null_mut() };
            // The handle keeps the id from being used again: what it opened is the game itself, or nothing.
            if crate::launch_curtain::live_process_creation(pid) != Some(birth) { return Err(0); }
            still.rest(pid, birth)
        }
    }

    unsafe fn rest(mut self, pid: u32, birth: u64) -> Result<Self, i32> {
        if let Some((create, change)) = state_change() {
            let mut state = std::ptr::null_mut();
            if create(&mut state, 1, std::ptr::null(), self.process, 0) >= 0 {
                let answer = change(state, self.process, 0, std::ptr::null(), 0, 0);
                if answer >= 0 {
                    self.state = state;
                    return Ok(self);
                }
                CloseHandle(state);
            }
        }
        note(Some((pid, birth)));
        let answer = NtSuspendProcess(self.process);
        if answer < 0 {
            note(None);
            CloseHandle(self.process);
            self.process = std::ptr::null_mut();
            return Err(answer);
        }
        Ok(self)
    }
}

impl Drop for Still {
    fn drop(&mut self) {
        unsafe {
            if !self.state.is_null() {
                if let Some((_, change)) = state_change() { change(self.state, self.process, 1, std::ptr::null(), 0, 0); }
                CloseHandle(self.state);
            } else if RESTED.swap(false, Ordering::AcqRel) {
                NtResumeProcess(self.process);
                note(None);
            }
            if !self.process.is_null() { CloseHandle(self.process); }
        }
    }
}

/// Windows 10: a game is at rest and only Aster can wake it.
static RESTED: AtomicBool = AtomicBool::new(false);
static NOTE: Mutex<Option<PathBuf>> = Mutex::new(None);

fn note(game: Option<(u32, u64)>) {
    RESTED.store(game.is_some(), Ordering::Release);
    let Some(path) = NOTE.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
    let _ = match game {
        Some((pid, birth)) => std::fs::write(path, format!("{pid} {birth}")),
        None => std::fs::remove_file(path),
    };
}

fn left_behind(text: &str) -> Option<(u32, u64)> {
    let (pid, birth) = text.trim().split_once(' ')?;
    Some((pid.parse().ok()?, birth.parse().ok()?))
}

/// At the start: a game left at rest by an Aster that ended with the panel open goes on.
pub(crate) fn start(app: &AppHandle) {
    let Ok(folder) = app.path().app_local_data_dir() else { return };
    let path = folder.join("held-game");
    let game = std::fs::read_to_string(&path).ok().and_then(|text| left_behind(&text));
    let _ = std::fs::remove_file(&path);
    *NOTE.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
    let Some((pid, birth)) = game else { return };
    unsafe {
        let process = OpenProcess(PROCESS_SUSPEND_RESUME | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() { return; }
        if crate::launch_curtain::live_process_creation(pid) == Some(birth) {
            NtResumeProcess(process);
            crate::log::info("Control Center: a game left at rest by the previous Aster goes on");
        }
        CloseHandle(process);
    }
}

/// Counts the requests: one made for a panel that has left never stops the game.
static TURN: AtomicU64 = AtomicU64::new(0);
static WANTED: AtomicU32 = AtomicU32::new(0);
static HELD: Mutex<Option<(Still, Instant)>> = Mutex::new(None);
static PAD_AT_REST: AtomicBool = AtomicBool::new(true);
static ANSWERED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn note_pad(held: bool) { PAD_AT_REST.store(!held, Ordering::Relaxed); }
pub(crate) fn active() -> bool { WANTED.load(Ordering::Acquire) != 0 }
pub(crate) fn holds(pid: u32) -> bool { pid != 0 && WANTED.load(Ordering::Acquire) == pid }

/// Lets the game go. `Some(how long)` when one was at rest.
pub(crate) fn release(why: &str) -> Option<Duration> {
    TURN.fetch_add(1, Ordering::AcqRel);
    let pid = WANTED.swap(0, Ordering::AcqRel);
    let (still, since) = HELD.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    drop(still);
    crate::log::info(&format!("Control Center: game pid={pid} goes on after {} ms ({why})", since.elapsed().as_millis()));
    Some(since.elapsed())
}

/// The game goes on before the front goes back to it: what it had queued up meanwhile is read while it still
/// knows it is behind, so a press made in the panel is not taken for one of its own.
pub(crate) fn release_before_return(window: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_NULL};
    if release("the panel closed").is_none_or(|held| held < Duration::from_millis(300)) || window.is_null() { return; }
    let mut answer = 0;
    unsafe { SendMessageTimeoutW(window, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 120, &mut answer) };
    std::thread::sleep(Duration::from_millis(40));
}

/// The Control Center is over this window: its game rests until `release`.
pub(crate) fn hold(app: &AppHandle, window: HWND, pid: u32, birth: u64) {
    if pid == 0 || pid == std::process::id() { return; }
    release("another panel");
    let turn = TURN.fetch_add(1, Ordering::AcqRel) + 1;
    WANTED.store(pid, Ordering::Release);
    let (app, window) = (app.clone(), window as isize);
    let started = std::thread::Builder::new().name("panel-hold".into()).spawn(move || watch(app, window, pid, birth, turn));
    if started.is_err() { WANTED.store(0, Ordering::Release); }
}

fn current(turn: u64) -> bool { TURN.load(Ordering::Acquire) == turn }

fn rest(pid: u32, birth: u64, turn: u64) -> Result<bool, i32> {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if !current(turn) { return Ok(false); }
    *held = Some((Still::new(pid, birth)?, Instant::now()));
    Ok(true)
}

fn watch(app: AppHandle, window: isize, pid: u32, birth: u64, turn: u64) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_NULL};
    let give_up = |reason: &str| {
        crate::log::info(&format!("Control Center: game pid={pid} left running, {reason}"));
        let _ = WANTED.compare_exchange(pid, 0, Ordering::AcqRel, Ordering::Acquire);
    };
    let Some(exe) = crate::launcher::exe_of(pid) else { return give_up("its program cannot be read") };
    if let Some(name) = crate::setup_pad::anti_cheat(std::path::Path::new(&exe)) {
        return give_up(&format!("anti-cheat ({name})"));
    }
    let (udp, tcp) = sessions(pid);
    // The game first learns that it is behind: it pauses, stops its rumble and gives the screen back.
    let mut answer = 0;
    unsafe { SendMessageTimeoutW(window as HWND, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 250, &mut answer) };
    std::thread::sleep(Duration::from_millis(60));
    let way = if state_change().is_some() { "handle" } else { "suspend" };
    match rest(pid, birth, turn) {
        Ok(true) => crate::log::info(&format!("Control Center: game pid={pid} at rest, way={way} udp={udp} tcp={tcp}")),
        Ok(false) => return,
        Err(code) => return give_up(&format!("Windows refused (0x{code:X})")),
    }
    let mut rested = Instant::now();
    let mut breaths = 0u32;
    let mut asked: Option<(u64, Instant)> = None;
    while current(turn) {
        std::thread::sleep(Duration::from_millis(100));
        match asked {
            Some((ask, at)) if ANSWERED.load(Ordering::Acquire) < ask => {
                if at.elapsed() >= STUCK {
                    if current(turn) { release("Aster's window was waiting for it"); }
                    return;
                }
            }
            Some((_, at)) if at.elapsed() < Duration::from_millis(500) => {}
            _ => {
                static ASKED: AtomicU64 = AtomicU64::new(0);
                let ask = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
                asked = Some((ask, Instant::now()));
                let _ = app.run_on_main_thread(move || { ANSWERED.fetch_max(ask, Ordering::AcqRel); });
            }
        }
        if udp > 0 && rested.elapsed() >= REST && PAD_AT_REST.load(Ordering::Relaxed) {
            {
                let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
                if !current(turn) { return; }
                *held = None;
            }
            std::thread::sleep(BREATH);
            breaths += 1;
            if breaths == 1 { crate::log::info("Control Center: the game has a network session, it breathes every 12 s"); }
            match rest(pid, birth, turn) {
                Ok(true) => rested = Instant::now(),
                Ok(false) => return,
                Err(code) => return give_up(&format!("Windows refused to stop it again (0x{code:X})")),
            }
        }
    }
}

/// Open UDP sockets and connections to other computers of a process.
fn sessions(pid: u32) -> (usize, usize) {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, GetExtendedUdpTable,
        MIB_TCPROW_OWNER_PID, MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS, UDP_TABLE_OWNER_PID};
    fn rows<T: Copy>(read: impl Fn(*mut std::ffi::c_void, &mut u32) -> u32) -> Vec<T> {
        let mut size = 0u32;
        read(std::ptr::null_mut(), &mut size);
        for _ in 0..3 {
            size = size.saturating_add(4096).min(8 << 20);
            let mut data = vec![0u32; size as usize / 4 + 1];
            if read(data.as_mut_ptr().cast(), &mut size) != 0 { continue; }
            let count = data[0] as usize;
            let room = (data.len() * 4 - 4) / std::mem::size_of::<T>();
            let first = unsafe { data.as_ptr().add(1) }.cast::<T>();
            return (0..count.min(room)).map(|index| unsafe { first.add(index).read_unaligned() }).collect();
        }
        Vec::new()
    }
    const IPV4: u32 = 2;
    let local = |address: u32| address.to_ne_bytes()[0] == 127;
    let udp = rows::<MIB_UDPROW_OWNER_PID>(|data, size| unsafe { GetExtendedUdpTable(data, size, 0, IPV4, UDP_TABLE_OWNER_PID, 0) });
    let tcp = rows::<MIB_TCPROW_OWNER_PID>(|data, size| unsafe { GetExtendedTcpTable(data, size, 0, IPV4, TCP_TABLE_OWNER_PID_CONNECTIONS, 0) });
    (udp.iter().filter(|row| row.dwOwningPid == pid && !local(row.dwLocalAddr)).count(),
        tcp.iter().filter(|row| row.dwOwningPid == pid && row.dwState == 5 && !local(row.dwRemoteAddr)).count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_left_behind_names_one_process_at_one_time() {
        assert_eq!(left_behind("4120 133790000000000000\n"), Some((4120, 133790000000000000)));
        assert_eq!(left_behind("4120"), None);
        assert_eq!(left_behind("x 1"), None);
    }

    #[test]
    fn a_request_for_a_panel_that_left_is_not_current() {
        let turn = TURN.fetch_add(1, Ordering::AcqRel) + 1;
        assert!(current(turn));
        assert!(release("test").is_none());
        assert!(!current(turn));
    }
}
