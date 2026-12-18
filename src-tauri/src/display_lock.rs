//! The display lock (display-lock/display_lock.c): loaded into a game so that it cannot change the
//! TV's mode, the way gamescope keeps a game at the screen's own size. Andrea, 17 Dec: Assassin's
//! Creed Syndicate switched the TV fourteen times between 1280x1024, 4096x2160 and 3840x2160 and
//! minimized itself on each switch.
//!
//! Only for a verified game launched by Aster, 64-bit, with the compositor on: the player turns the
//! compositor off for games with anti-cheat, and then nothing is loaded into them.

#[cfg(windows)]
static LIBRARY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/aster_display_lock.dll"));

#[cfg(windows)]
static DONE: std::sync::Mutex<Vec<(u32, u64)>> = std::sync::Mutex::new(Vec::new());

/// The DLL, written once per version into Aster's tools folder.
#[cfg(windows)]
fn library_path() -> Option<std::path::PathBuf> {
    if LIBRARY.is_empty() { return None; }
    let dir = crate::paths::get().tools().to_path_buf();
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("aster_display_lock.dll");
    let same = std::fs::read(&path).is_ok_and(|bytes| bytes == LIBRARY);
    if !same {
        // A game still holding the previous copy keeps it locked: write beside it and use that.
        if std::fs::write(&path, LIBRARY).is_err() {
            let fresh = dir.join(format!("aster_display_lock-{}.dll", std::process::id()));
            std::fs::write(&fresh, LIBRARY).ok()?;
            return Some(fresh);
        }
    }
    Some(path)
}

/// Load the lock into the game process `pid` (born at `birth`), once.
#[cfg(windows)]
pub(crate) fn protect(pid: u32, birth: u64, game_id: &str) {
    {
        let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
        if done.contains(&(pid, birth)) { return; }
        done.retain(|&(p, _)| p != pid);
        done.push((pid, birth));
    }
    let id = game_id.to_string();
    std::thread::spawn(move || {
        let outcome = load_into(pid);
        crate::log::info(&format!("display lock {id}: pid={pid} {outcome}"));
    });
}

#[cfg(windows)]
fn load_into(pid: u32) -> &'static str {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Memory::{VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE};
    use windows_sys::Win32::System::Threading::{
        CreateRemoteThread, IsWow64Process, OpenProcess, WaitForSingleObject, PROCESS_CREATE_THREAD,
        PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
    };
    let Some(path) = library_path() else { return "not available in this build" };
    let wide: Vec<u16> = path.as_os_str().encode_wide_z();
    unsafe {
        let process = OpenProcess(PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION
            | PROCESS_VM_READ | PROCESS_VM_WRITE, 0, pid);
        if process.is_null() { return "not opened"; }
        let mut wow = 0;
        if IsWow64Process(process, &mut wow) == 0 || wow != 0 {
            CloseHandle(process);
            return "skipped: 32-bit game";
        }
        let bytes = wide.len() * 2;
        let remote = VirtualAllocEx(process, std::ptr::null(), bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if remote.is_null() { CloseHandle(process); return "no memory"; }
        let mut written = 0;
        let kernel = GetModuleHandleW(windows_sys::w!("kernel32.dll"));
        let load = GetProcAddress(kernel, windows_sys::s!("LoadLibraryW"));
        let outcome = if WriteProcessMemory(process, remote, wide.as_ptr().cast(), bytes, &mut written) == 0 || load.is_none() {
            "not written"
        } else {
            let start: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32 = std::mem::transmute(load);
            let thread = CreateRemoteThread(process, std::ptr::null(), 0, Some(start), remote, 0, std::ptr::null_mut());
            if thread.is_null() {
                "not started"
            } else {
                let finished = WaitForSingleObject(thread, 5000) == WAIT_OBJECT_0;
                CloseHandle(thread);
                if finished { "loaded" } else { "still loading" }
            }
        };
        if outcome != "still loading" { VirtualFreeEx(process, remote, 0, MEM_RELEASE); }
        CloseHandle(process);
        outcome
    }
}

#[cfg(windows)]
trait WideZ { fn encode_wide_z(&self) -> Vec<u16>; }
#[cfg(windows)]
impl WideZ for std::ffi::OsStr {
    fn encode_wide_z(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().chain(std::iter::once(0)).collect()
    }
}

#[cfg(not(windows))]
pub(crate) fn protect(_pid: u32, _birth: u64, _game_id: &str) {}
