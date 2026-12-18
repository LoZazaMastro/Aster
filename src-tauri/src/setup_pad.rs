//! Optional, consented controller support for a game's elevated prerequisite.
//! No commands or input arrive over IPC. The helper samples the controller itself
//! and checks the interactive desktop and foreground process before every gesture.
use crate::{app_controller::{self, AppController, Scope}, launch_curtain::live_process_creation};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{ffi::c_void, os::windows::ffi::OsStrExt, sync::{Mutex, OnceLock}, time::{Duration, Instant}};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
        Threading::{GetCurrentThreadId, GetExitCodeProcess, GetProcessIdOfThread, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
            THREAD_SYNCHRONIZE, WaitForSingleObject}},
    UI::{Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
        WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible}},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Instance { pid: u32, birth: u64 }

impl Instance {
    fn new(pid: u32) -> Option<Self> {
        (pid != 0).then_some(Self { pid, birth: live_process_creation(pid)? })
    }
    fn live(self) -> bool { live_process_creation(self.pid) == Some(self.birth) }
    fn foreground(window: HWND) -> Option<Self> {
        let mut pid = 0;
        unsafe {
            if window.is_null() || GetForegroundWindow() != window || IsWindowVisible(window) == 0
                || IsIconic(window) != 0 || GetWindowThreadProcessId(window, &mut pid) == 0 { return None; }
        }
        Self::new(pid)
    }
}

// A hint for play-time / renderer classification only. An unknown wizard
// doesn't need to be listed here to get the controller.
pub(crate) fn prerequisite(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "dxsetup.exe" | "vcredist_x86.exe" | "vcredist_x64.exe" |
        "vc_redist.x86.exe" | "vc_redist.x64.exe" | "dotnetfx35setup.exe" | "directx_jun2010_redist.exe" |
        "oalinst.exe" | "openalwpp.exe" | "physxloader.exe" | "physx_systemsoftware.exe" |
        "xnafx40_redist.exe" | "dotnetfx40_full_x86_x64.exe" | "dotnetfx40_client_x86_x64.exe" |
        "ue4prereqsetup_x64.exe" | "ue4prereqsetup_x86.exe" | "ueprereqsetup_x64.exe" |
        "vcredist_x86_sp1.exe" | "vcredist_x64_sp1.exe" | "dxwebsetup.exe" | "dotnetfx35.exe" |
        "social-club-setup.exe" | "rockstar-games-launcher.exe" | "redupdater.exe" | "rockstarsteamhelper.exe")
}

fn eligible_image(path: &str, windows: &str) -> bool {
    let exe = crate::launcher::normalize_path(path);
    !windows.is_empty() && !exe.starts_with(&crate::launcher::normalize_dir(windows))
        && !exe.contains(r"\windows defender\") && !exe.contains(r"\microsoft\windows defender\")
        && !matches!(crate::launcher::file_name(&exe), "regedit.exe" | "cmd.exe" | "consent.exe" |
            "powershell.exe" | "pwsh.exe" | "securityhealthsystray.exe" | "msmpeng.exe" | "mmc.exe" |
            "explorer.exe" | "taskmgr.exe" | "rundll32.exe" | "msiexec.exe" | "aster.exe")
}

fn identified(target: Instance) -> bool {
    static WINDOWS: OnceLock<String> = OnceLock::new();
    let windows = WINDOWS.get_or_init(|| std::env::var("SystemRoot").unwrap_or_default());
    target.live() && crate::launcher::exe_of(target.pid).is_some_and(|p| eligible_image(&p, windows))
}

static RUNNING: Mutex<Option<(Instance, bool)>> = Mutex::new(None);
// The parent keeps exactly one worker alive for this launch and target. The
// helper only waits on that thread, without accepting messages or commands.
struct Lifetime(usize);
impl Lifetime {
    fn alive(&self) -> bool { unsafe { WaitForSingleObject(self.0 as _, 0) == WAIT_TIMEOUT } }
}
impl Drop for Lifetime {
    fn drop(&mut self) { unsafe { CloseHandle(self.0 as _); } }
}
static AUTHORIZED: OnceLock<(Instance, Instance, Lifetime)> = OnceLock::new();
// Even versions allow a new offer. A disable/enable pair must invalidate a
// previous Y press even if both changes occur between two worker polls.
#[derive(Default)]
struct Preference(AtomicU64);

impl Preference {
    fn sync(&self, prefs: Option<&serde_json::Value>) {
        let enabled = prefs.and_then(|p| p.get("setupPad")).and_then(serde_json::Value::as_bool) != Some(false);
        let _ = self.0.try_update(Ordering::AcqRel, Ordering::Acquire, |version| {
            ((version & 1 == 0) != enabled).then_some(version.wrapping_add(1))
        });
    }

    fn current(&self) -> Option<u64> {
        let version = self.0.load(Ordering::Acquire);
        (version & 1 == 0).then_some(version)
    }
}

static PREFERENCE: Preference = Preference(AtomicU64::new(0));

pub(crate) fn sync_preference(settings: &crate::store::Settings) {
    PREFERENCE.sync(settings.aster.as_ref());
}

pub(crate) fn supported(window: HWND) -> bool {
    PREFERENCE.current().is_some()
        && crate::launch_curtain::configuration_navigation_window(window)
        && Instance::foreground(window).is_some_and(identified)
}

pub(crate) fn active(window: HWND) -> bool {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .is_some_and(|&(target, ready)| ready && Instance::foreground(window) == Some(target))
}

pub(crate) fn pending() -> bool {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

// An installer may disable every control while copying files. The foreground
// process still owns this session, but receives no gestures until it is ready.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Front { Away, Progress, Controls }

impl Front {
    fn check(window: HWND) -> Self {
        let Some((parent, target, worker)) = AUTHORIZED.get() else { return Self::Away; };
        if !worker.alive() || Instance::foreground(window) != Some(*target) || !parent.live()
            || !app_controller::input_desktop_matches() { return Self::Away; }
        if crate::launch_curtain::configuration_controls(window) { Self::Controls } else { Self::Progress }
    }

    fn refresh(self, last_seen: &mut Instant, now: Instant) -> bool {
        if now.saturating_duration_since(*last_seen) >= Duration::from_secs(30) { return false; }
        if self != Self::Away { *last_seen = now; }
        true
    }

    fn accepts_input(self) -> bool { self == Self::Controls }
}

pub(crate) fn is_target(window: HWND) -> bool {
    Front::check(window).accepts_input()
}

// Only an explicit Y press in Aster can ask Windows. Refusal leaves the setup intact.
pub(crate) fn request(window: HWND) {
    let Some(version) = PREFERENCE.current() else { return; };
    if !supported(window) || !app_controller::input_desktop_matches() { return; }
    let Some(target) = Instance::foreground(window) else { return; };
    let Some(parent) = Instance::new(std::process::id()) else { return; };
    let mut state = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    if state.is_some() { return; }
    *state = Some((target, false));
    let hwnd = window as isize;
    if std::thread::Builder::new().name("setup-pad".into()).spawn(move || {
        let _ = start(hwnd as HWND, parent, target, version);
        *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }).is_err() {
        *state = None;
        crate::log::info("setup pad: worker unavailable");
    }
}

fn start(window: HWND, parent: Instance, target: Instance, version: u64) -> Option<()> {
    let mut request = crate::launch_curtain::setup_request(target.pid, target.birth)?;
    let exe = std::env::current_exe().ok()?;
    let file: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
    let dir: Vec<_> = exe.parent()?.as_os_str().encode_wide().chain([0]).collect();
    let verb: Vec<_> = "runas".encode_utf16().chain([0]).collect();
    let worker = unsafe { GetCurrentThreadId() };
    let args: Vec<_> = format!("--setup-pad {} {} {} {} {}", parent.pid, parent.birth, target.pid, target.birth, worker)
        .encode_utf16().chain([0]).collect();
    if !supported(window) || Instance::foreground(window) != Some(target) { return None; }
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpDirectory = dir.as_ptr();
        info.lpParameters = args.as_ptr();
        if PREFERENCE.current() != Some(version) { return None; }
        if ShellExecuteExW(&mut info) == 0 {
            crate::log::info(if GetLastError() == ERROR_CANCELLED {
                "setup pad: consent cancelled"
            } else { "setup pad: helper launch failed" });
            return None;
        }
        if info.hProcess.is_null() {
            crate::log::info("setup pad: no process handle");
            return None;
        }
        let started = Instant::now();
        let mut ready = false;
        while PREFERENCE.current() == Some(version)
            && WaitForSingleObject(info.hProcess, 40) == WAIT_TIMEOUT
            && PREFERENCE.current() == Some(version)
            && request.current() {
            if !ready && started.elapsed() >= Duration::from_millis(300) {
                *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = Some((target, true));
                ready = true;
            }
        }
        // Only the ordinary process writes diagnostics. Record a fixed reason,
        // never the command line, identities, paths, controller data or SDL text.
        if WaitForSingleObject(info.hProcess, 0) == WAIT_OBJECT_0 {
            let mut code = 0;
            if GetExitCodeProcess(info.hProcess, &mut code) != 0 && code != 0 {
                crate::log::info(exit_reason(code));
            }
        }
        CloseHandle(info.hProcess);
    }
    Some(())
}

fn arguments(mut args: impl Iterator<Item=String>) -> Option<(Instance, Instance, u32)> {
    let mut read = || Some(Instance { pid: args.next()?.parse().ok()?, birth: args.next()?.parse().ok()? });
    let parent = read()?;
    let target = read()?;
    let worker = args.next()?.parse().ok()?;
    (parent.pid != target.pid && parent.pid != 0 && target.pid != 0 && parent.birth != 0 && target.birth != 0
        && worker != 0 && args.next().is_none()).then_some((parent, target, worker))
}

const INVALID_REQUEST: u32 = 31;
const UNVERIFIED_TARGET: u32 = 32;
const THREAD_UNAVAILABLE: u32 = 33;
const WORKER_EXPIRED: u32 = 34;
const DLL_MISSING: u32 = 35;
const DLL_MISMATCH: u32 = 36;
const DLL_LOAD: u32 = 37;
const DLL_SYMBOL: u32 = 38;
const SDL_INIT: u32 = 39;
const SDL_LIST: u32 = 40;
const NO_CONTROLLER: u32 = 41;

fn exit_reason(code: u32) -> &'static str {
    match code {
        INVALID_REQUEST => "setup pad: invalid request",
        UNVERIFIED_TARGET => "setup pad: identity check failed",
        THREAD_UNAVAILABLE => "setup pad: worker inaccessible",
        WORKER_EXPIRED => "setup pad: worker expired",
        DLL_MISSING => "setup pad: SDL unavailable",
        DLL_MISMATCH => "setup pad: SDL hash mismatch",
        DLL_LOAD => "setup pad: SDL load failed",
        DLL_SYMBOL => "setup pad: SDL function missing",
        SDL_INIT => "setup pad: SDL initialization failed",
        SDL_LIST => "setup pad: controller enumeration failed",
        NO_CONTROLLER => "setup pad: no usable controller",
        _ => "setup pad: unexpected helper exit",
    }
}

// SDL instance IDs change on reconnect. Keep live devices open and never
// retain a selected handle across a close, even if SDL reuses its address.
fn reconcile_pads<T: Copy>(pads: &mut Vec<(u32, T)>, ids: &[u32], mut connected: impl FnMut(T) -> bool,
    mut open: impl FnMut(u32) -> Option<T>, mut close: impl FnMut(T)) {
    pads.retain(|&(id, pad)| {
        if ids.contains(&id) && connected(pad) { return true; }
        close(pad);
        false
    });
    for &id in ids {
        if id == 0 || pads.iter().any(|&(known, _)| id == known) { continue; }
        if let Some(pad) = open(id) { pads.push((id, pad)); }
    }
}

pub fn run_setup_pad() {
    if let Err(code) = assist() { std::process::exit(code as i32); }
}

fn assist() -> Result<(), u32> {
    let (parent, target, tid) = arguments(std::env::args().skip(2)).ok_or(INVALID_REQUEST)?;
    let path = crate::launcher::exe_of(parent.pid).ok_or(UNVERIFIED_TARGET)?;
    let exe = std::env::current_exe().map_err(|_| UNVERIFIED_TARGET)?;
    if !parent.live() || !exe.to_string_lossy().eq_ignore_ascii_case(&path) || !identified(target) {
        return Err(UNVERIFIED_TARGET);
    }
    let thread = unsafe { OpenThread(THREAD_SYNCHRONIZE | THREAD_QUERY_LIMITED_INFORMATION, 0, tid) };
    if thread.is_null() { return Err(THREAD_UNAVAILABLE); }
    let worker = Lifetime(thread as usize);
    if unsafe { GetProcessIdOfThread(thread) } != parent.pid || !worker.alive()
        || AUTHORIZED.set((parent, target, worker)).is_err() { return Err(WORKER_EXPIRED); }
    // Load only Aster's shipped SDL. No search in the setup's working directory.
    let dll = exe.with_file_name("SDL3.dll");
    let bytes = std::fs::read(&dll).map_err(|_| DLL_MISSING)?;
    use sha2::{Digest, Sha256};
    if format!("{:X}", Sha256::digest(&bytes)) != "C9BD23F2277803CB72DFE4C0F13DAC7711A05AE29273420B4E49F63753FA5C95" { return Err(DLL_MISMATCH); }
    let wide: Vec<_> = dll.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let lib = LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if lib.is_null() { return Err(DLL_LOAD); }
        macro_rules! function {
            ($name:literal,$ty:ty) => {{
                let Some(f) = GetProcAddress(lib, concat!($name, "\0").as_ptr()) else { return Err(DLL_SYMBOL); };
                std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(f)
            }};
        }
        let hint = function!("SDL_SetHint", unsafe extern "C" fn(*const u8, *const u8) -> bool);
        let init = function!("SDL_Init", unsafe extern "C" fn(u32) -> bool);
        let list = function!("SDL_GetGamepads", unsafe extern "C" fn(*mut i32) -> *mut u32);
        let free = function!("SDL_free", unsafe extern "C" fn(*mut c_void));
        let open = function!("SDL_OpenGamepad", unsafe extern "C" fn(u32) -> *mut c_void);
        let virtual_pad = function!("SDL_IsJoystickVirtual", unsafe extern "C" fn(u32) -> bool);
        let connected = function!("SDL_GamepadConnected", unsafe extern "C" fn(*mut c_void) -> bool);
        let update = function!("SDL_UpdateGamepads", unsafe extern "C" fn());
        let close = function!("SDL_CloseGamepad", unsafe extern "C" fn(*mut c_void));
        let quit = function!("SDL_Quit", unsafe extern "C" fn());
        let pressed = function!("SDL_GetGamepadButton", app_controller::ButtonReader);
        let axis = function!("SDL_GetGamepadAxis", app_controller::AxisReader);
        hint(c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS".as_ptr().cast(), c"1".as_ptr().cast());
        if !init(0x2000) { return Err(SDL_INIT); }
        let mut pads = Vec::new();
        let refresh = |pads: &mut Vec<(u32, *mut c_void)>| {
            let mut count = 0;
            let ids = list(&mut count);
            if ids.is_null() { return false; }
            let current = std::slice::from_raw_parts(ids, count.clamp(0, 16) as usize);
            reconcile_pads(pads, current, |pad| connected(pad), |id| {
                if virtual_pad(id) { return None; }
                let pad = open(id);
                (!pad.is_null()).then_some(pad)
            }, |pad| close(pad));
            free(ids.cast());
            true
        };
        if !refresh(&mut pads) { quit(); return Err(SDL_LIST); }
        if pads.is_empty() { quit(); return Err(NO_CONTROLLER); }
        let mut controller = AppController::default();
        let mut selected = None;
        let mut visible = Instant::now();
        let mut presented = std::ptr::null_mut();
        let start = visible;
        let mut scanned = start;
        while AUTHORIZED.get().is_some_and(|(_, _, thread)| thread.alive())
            && parent.live() && target.live()
            && start.elapsed() < Duration::from_secs(1800) && pads.iter().any(|&(_, p)| connected(p)) {
            update();
            if scanned.elapsed() >= Duration::from_secs(1) {
                if pads.iter().any(|&(id, p)| Some(id) == selected && !connected(p)) {
                    selected = None;
                    controller.reset();
                }
                // A failed refresh leaves the existing, still-connected handles intact.
                refresh(&mut pads);
                scanned = Instant::now();
            }
            let window = GetForegroundWindow();
            let front = Front::check(window);
            if !front.refresh(&mut visible, Instant::now()) { break; }
            if front.accepts_input() {
                if presented != window {
                    crate::launch_curtain::present_configuration(window, target.pid);
                    presented = window;
                }
                // Require a fresh gesture, then neutralize again before delivering an action.
                let active = |&(_, pad): &(u32, *mut c_void)| connected(pad)
                    && ((0..4).any(|i| axis(pad, i).unsigned_abs() > 9000) || (0..15).any(|i| pressed(pad, i)));
                let last = pads.iter().copied().find(|&(id, p)| Some(id) == selected && connected(p));
                let chosen = last.filter(active).or_else(|| pads.iter().copied().find(active))
                    .or(last).or_else(|| pads.iter().copied().find(|&(_, pad)| connected(pad)));
                selected = chosen.map(|(id, _)| id);
                if let Some((id, pad)) = chosen {
                    controller.tick(window, Scope::SetupPad, id, pad, axis, pressed);
                } else {
                    controller.reset();
                }
            } else {
                controller.reset();
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        for (_, pad) in pads { close(pad); }
        quit();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_reconnects_with_another_controller_present_without_reopening_it() {
        let mut pads = vec![(1, 10), (2, 20)];
        let mut closed = Vec::new();
        let mut opened = Vec::new();
        reconcile_pads(&mut pads, &[2, 3, 3, 4], |_| true, |id| {
            opened.push(id);
            (id != 4).then_some(id * 10)
        }, |pad| closed.push(pad));
        assert_eq!(closed, [10]);
        assert_eq!(opened, [3, 4]);
        assert_eq!(pads, [(2, 20), (3, 30)]);
        reconcile_pads(&mut pads, &[2, 3], |p| p != 30, |id| Some(id * 11), |pad| closed.push(pad));
        assert_eq!(closed, [10, 30]);
        assert_eq!(pads, [(2, 20), (3, 33)]);
        reconcile_pads(&mut pads, &[], |_| true, |_| None, |pad| closed.push(pad));
        assert!(pads.is_empty());
        assert_eq!(closed, [10, 30, 20, 33]);
    }

    #[test]
    fn setup_progress_keeps_the_session_without_accepting_any_commands() {
        let start = Instant::now();
        let mut last = start;
        for seconds in 1..=90 {
            let front = Front::Progress;
            assert!(front.refresh(&mut last, start + Duration::from_secs(seconds)));
            assert!(!front.accepts_input());
        }
        assert!(Front::Controls.refresh(&mut last, start + Duration::from_secs(91)));
        assert!(Front::Controls.accepts_input());
        assert!(Front::Away.refresh(&mut last, start + Duration::from_secs(120)));
        assert!(!Front::Away.accepts_input());
        assert!(!Front::Away.refresh(&mut last, start + Duration::from_secs(121)));
        assert!(!Front::Controls.refresh(&mut last, start + Duration::from_secs(122)));
    }

    #[test]
    fn setup_failure_reports_do_not_echo_arbitrary_exit_values() {
        assert_ne!(exit_reason(DLL_MISSING), exit_reason(DLL_MISMATCH));
        assert_ne!(exit_reason(NO_CONTROLLER), exit_reason(SDL_LIST));
        assert_eq!(exit_reason(0xdeadbeef), "setup pad: unexpected helper exit");
    }

    #[test]
    fn setup_preference_revokes_a_pending_request_even_after_immediate_reenable() {
        let pref = Preference::default();
        pref.sync(None);
        let first = pref.current().expect("offer for an existing profile");
        pref.sync(Some(&serde_json::json!({"setupPad": true, "language": "it"})));
        assert_eq!(pref.current(), Some(first));
        pref.sync(Some(&serde_json::json!({"setupPad": false})));
        assert_eq!(pref.current(), None);
        pref.sync(Some(&serde_json::json!({"setupPad": false, "theme": "dark"})));
        assert_eq!(pref.current(), None);
        pref.sync(Some(&serde_json::json!({"setupPad": true})));
        let second = pref.current().expect("offer again after enabling");
        assert_ne!(first, second);
        pref.sync(Some(&serde_json::json!({"setupPad": true})));
        assert_eq!(pref.current(), Some(second));
    }

    #[test]
    fn only_a_specific_setup_and_live_parent_can_be_named() {
        let parse = |s: &str| arguments(s.split_whitespace().map(str::to_owned));
        assert!(parse("20 200 30 300 44").is_some());
        for invalid in ["20 200 30 300", "20 200 30 300 44 action", "20 200 20 300 44", "20 200 0 300 44", "20 200 30 0 44", "20 200 30 300 0"] {
            assert!(parse(invalid).is_none());
        }
        assert!(prerequisite("DXSETUP.EXE"));
        assert!(prerequisite("vc_redist.x64.exe"));
        assert!(eligible_image(r"F:\Games\Demo\FutureWizard.exe", r"C:\Windows"));
        for path in [r"C:\Windows\regedit.exe", r"C:\Windows\System32\unknown.exe",
            r"D:\Tools\cmd.exe", r"C:\Program Files\Windows Defender\tool.exe"] {
            assert!(!eligible_image(path, r"C:\Windows"));
        }
        for other in ["otherdxsetup.exe", "setup.exe", "steam.exe", "cmd.exe", "consent.exe", "game.exe"] {
            assert!(!prerequisite(other));
        }
        assert!(!is_target(std::ptr::null_mut()));
    }
}
