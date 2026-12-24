//! Optional, consented controller support for a game's elevated prerequisite.
//! No commands or input arrive over IPC. The helper samples the controller itself
//! and checks the interactive desktop and foreground process before every gesture.
use crate::{app_controller::{self, AppController, Scope}, launch_curtain::live_process_creation};
use std::sync::atomic::Ordering;
use std::{ffi::c_void, os::windows::ffi::OsStrExt, sync::{Mutex, OnceLock}, time::{Duration, Instant}};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
        Threading::{GetCurrentThreadId, GetExitCodeProcess, GetProcessIdOfThread, OpenProcess, OpenThread,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SYNCHRONIZE, WaitForSingleObject}},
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
pub(crate) fn partner_setup(name: &str) -> bool {
    matches!(name, "ubisoftconnectinstaller.exe" | "eaappinstaller.exe" | "eaupdater.exe"
        | "rockstar-games-launcher.exe" | "social-club-setup.exe" | "launcherpatcher.exe")
}

// Steam may run the game's own versioned Vulkan runtime before the renderer.
fn vulkan_runtime(name: &str) -> bool {
    let Some(version) = name.strip_prefix("vulkanrt-").and_then(|s| s.strip_suffix("-installer.exe")) else {
        return false;
    };
    let mut parts = version.split('.');
    (0..4).all(|_| parts.next().is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())))
        && parts.next().is_none()
}

pub(crate) fn prerequisite(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    partner_setup(&lower) || vulkan_runtime(&lower) || matches!(lower.as_str(), "dxsetup.exe" | "vcredist_x86.exe" | "vcredist_x64.exe" |
        "vc_redist.x86.exe" | "vc_redist.x64.exe" | "dotnetfx35setup.exe" | "directx_jun2010_redist.exe" |
        "oalinst.exe" | "openalwpp.exe" | "physxloader.exe" | "physx_systemsoftware.exe" |
        "xnafx40_redist.exe" | "dotnetfx40_full_x86_x64.exe" | "dotnetfx40_client_x86_x64.exe" |
        "ue4prereqsetup_x64.exe" | "ue4prereqsetup_x86.exe" | "ueprereqsetup_x64.exe" |
        "vcredist_x86_sp1.exe" | "vcredist_x64_sp1.exe" | "dxwebsetup.exe" | "dotnetfx35.exe" |
        "redupdater.exe" | "rockstarsteamhelper.exe")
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

// What the signed helper was started for. One process serves one kind of target only.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode { Setup, App, Hold }
static MODE: OnceLock<Mode> = OnceLock::new();

fn mode() -> Mode { MODE.get().copied().unwrap_or(Mode::Setup) }

// Item 14: an app or Windows program running as administrator. Only a high-integrity process of
// this desktop qualifies; never Windows' consent prompt (it lives on another desktop anyway) or Aster.
fn elevated_target(target: Instance) -> bool {
    target.live() && app_controller::process_elevated(target.pid)
        && crate::launcher::exe_of(target.pid).is_some_and(|path| drivable_image(&path))
}

// Programs the helper never drives, whoever asks: with administrator rights, a few keys sent to a
// command line, a script host, the registry or the security settings change the whole PC. Task
// Manager, installers and ordinary apps stay reachable.
fn drivable_image(path: &str) -> bool {
    let exe = crate::launcher::normalize_path(path);
    !exe.contains(r"\windows defender\")
        && !matches!(crate::launcher::file_name(&exe), "consent.exe" | "aster.exe" | "aster-uiaccess.exe"
            | "cmd.exe" | "powershell.exe" | "pwsh.exe" | "powershell_ise.exe" | "conhost.exe" | "openconsole.exe"
            | "windowsterminal.exe" | "wt.exe" | "wscript.exe" | "cscript.exe" | "mshta.exe"
            | "regedit.exe" | "regedt32.exe" | "mmc.exe" | "msmpeng.exe" | "securityhealthsystray.exe")
}

// The request also sits in a piece of memory that only the asking Aster holds. A process id, a
// start time and a thread id can be read by any program, so naming them proves nothing; a handle
// in Aster's own table can't be named by another program unless it already controls Aster. The
// helper copies the handle out of its parent and reads the same request there, or does nothing.
const GRANT_BYTES: usize = 256;

fn grant_text(kind: Mode, parent: Instance, target: Instance, worker: u32) -> String {
    let kind = match kind { Mode::Setup => "setup", Mode::App => "app", Mode::Hold => "hold" };
    format!("aster controller session {kind} {} {} {} {} {worker}", parent.pid, parent.birth, target.pid, target.birth)
}

/// Whether the memory copied from the parent holds exactly this request and nothing after it.
fn grant_matches(held: &[u8], expected: &str) -> bool {
    let expected = expected.as_bytes();
    !expected.is_empty() && held.len() > expected.len()
        && &held[..expected.len()] == expected && held[expected.len()..].iter().all(|byte| *byte == 0)
}

struct Grant(usize);

impl Grant {
    fn new(text: &str) -> Option<Self> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_WRITE, PAGE_READWRITE};
        if text.len() >= GRANT_BYTES { return None; }
        unsafe {
            let section = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, 0, GRANT_BYTES as u32, std::ptr::null());
            if section.is_null() { return None; }
            let grant = Self(section as usize);
            let view = MapViewOfFile(section, FILE_MAP_WRITE, 0, 0, GRANT_BYTES);
            if view.Value.is_null() { return None; }
            std::ptr::copy_nonoverlapping(text.as_ptr(), view.Value.cast::<u8>(), text.len());
            UnmapViewOfFile(view);
            Some(grant)
        }
    }

    /// The helper's half: the handle `value` of the parent's table holds this very request.
    fn held_by(parent: u32, value: usize, expected: &str) -> bool {
        use windows_sys::Win32::Foundation::DuplicateHandle;
        use windows_sys::Win32::System::Memory::{MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ};
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, PROCESS_DUP_HANDLE};
        unsafe {
            let process = OpenProcess(PROCESS_DUP_HANDLE, 0, parent);
            if process.is_null() { return false; }
            let mut copy = std::ptr::null_mut();
            let copied = DuplicateHandle(process, value as _, GetCurrentProcess(), &mut copy, FILE_MAP_READ, 0, 0);
            CloseHandle(process);
            if copied == 0 || copy.is_null() { return false; }
            // Anything but a piece of shared memory fails here.
            let view = MapViewOfFile(copy, FILE_MAP_READ, 0, 0, GRANT_BYTES);
            let matches = !view.Value.is_null()
                && grant_matches(std::slice::from_raw_parts(view.Value.cast::<u8>(), GRANT_BYTES), expected);
            if !view.Value.is_null() { UnmapViewOfFile(view); }
            CloseHandle(copy);
            matches
        }
    }
}

impl Drop for Grant {
    fn drop(&mut self) { unsafe { CloseHandle(self.0 as _); } }
}

// Andrea, 21 Dec: accepting the setup's terms covers the controller in a game's setup; the onboarding
// step and the Settings switch are gone, and an "off" saved by an earlier version no longer applies.
pub(crate) fn supported(window: HWND) -> bool {
    crate::launch_curtain::configuration_navigation_window(window)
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
        // A process keeps its integrity for life: the elevated app checked at the start is still the
        // same one, since its start time is part of the identity compared above.
        if mode() == Mode::App { return Self::Controls; }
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
    if !supported(window) || !app_controller::input_desktop_matches() { return; }
    let Some(target) = Instance::foreground(window) else { return; };
    let Some(parent) = Instance::new(std::process::id()) else { return; };
    let mut state = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    if state.is_some() { return; }
    *state = Some((target, false));
    let hwnd = window as isize;
    if std::thread::Builder::new().name("setup-pad".into()).spawn(move || {
        let _ = start(hwnd as HWND, parent, target);
        *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }).is_err() {
        *state = None;
        crate::log::info("setup pad: worker unavailable");
    }
}

fn start(window: HWND, parent: Instance, target: Instance) -> Option<()> {
    let mut request = crate::launch_curtain::setup_request(target.pid, target.birth)?;
    let exe = std::env::current_exe().ok()?;
    let file: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
    let dir: Vec<_> = exe.parent()?.as_os_str().encode_wide().chain([0]).collect();
    let verb: Vec<_> = "runas".encode_utf16().chain([0]).collect();
    let worker = unsafe { GetCurrentThreadId() };
    // Kept until this session ends: the helper reads it once, when it starts.
    let grant = Grant::new(&grant_text(Mode::Setup, parent, target, worker))?;
    let request_line = format!("{} {} {} {} {} {}", parent.pid, parent.birth, target.pid, target.birth, worker, grant.0);
    let args: Vec<_> = format!("--setup-pad {request_line}").encode_utf16().chain([0]).collect();
    if !supported(window) || Instance::foreground(window) != Some(target) { return None; }
    // First the signed copy with UI Access (ui_access.rs): no administrator process and no prompt.
    // Then the setup's task, where the install folder allows one, then Windows asking.
    let helper = crate::ui_access::start(&format!("--setup-pad {request_line}"));
    let task = if helper.is_some() { Task::Missing } else { through_task(&request_line, &exe) };
    let process = match (helper, task) {
        (Some(process), _) => process,
        (None, Task::Started(process)) => process,
        (None, Task::Failed) => return None,
        // Installed before the task existed, or another account approved the installation: Windows asks.
        (None, Task::Missing) => unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            info.lpDirectory = dir.as_ptr();
            info.lpParameters = args.as_ptr();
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
            info.hProcess
        },
    };
    unsafe {
        let started = Instant::now();
        let mut ready = false;
        while WaitForSingleObject(process, 40) == WAIT_TIMEOUT && request.current() {
            if !ready && started.elapsed() >= Duration::from_millis(300) {
                *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = Some((target, true));
                ready = true;
            }
        }
        // Only the ordinary process writes diagnostics. Record a fixed reason,
        // never the command line, identities, paths, controller data or SDL text.
        if WaitForSingleObject(process, 0) == WAIT_OBJECT_0 {
            let mut code = 0;
            if GetExitCodeProcess(process, &mut code) != 0 && code != 0 {
                crate::log::info(exit_reason(code));
            }
        }
        CloseHandle(process);
    }
    drop(grant);
    Some(())
}

// Item 14: the pad as mouse and keyboard in apps and Windows programs that run as administrator.
// Aster's controller loop calls follow_elevated while such a window of a followed app is in front;
// the signed helper then drives it exactly like Application drives an ordinary app. The helper gets
// no commands: it reads the pad itself and stops as soon as this worker thread ends, which happens
// when the window has not been asked for in a moment, Aster's Home opens or the app ends.
struct Wanted { target: Instance, seen: Instant, running: bool, setback: Option<Setback> }
static WANTED: Mutex<Option<Wanted>> = Mutex::new(None);
const APP_GRACE: Duration = Duration::from_millis(1500);

// The helper ended by itself with an error for this window. The controller loop asks again several
// times a second, so without this the helper would be started, and fail, just as often.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Setback {
    target: Instance,
    failures: u32,
    /// When the helper may be tried again on this window; None: not again while it lives.
    retry: Option<Instant>,
}

/// How long to wait after the helper failed `failures` times in a row on one window.
/// None: the same start would fail the same way, so it is not tried again for that window.
fn retry_delay(code: u32, failures: u32) -> Option<Duration> {
    match code {
        // Aster sees a pad the helper can't use yet (still waking up, or seen only through another
        // program): look again a few times, a few seconds apart.
        NO_CONTROLLER => (failures <= 5).then_some(Duration::from_secs(3)),
        // Wrong files, a refused request or identity: nothing changes by asking again.
        INVALID_REQUEST | UNVERIFIED_TARGET | GRANT_MISSING | DLL_MISSING | DLL_MISMATCH | DLL_LOAD | DLL_SYMBOL
            | crate::ui_access::NO_UI_ACCESS => None,
        // Anything else: 5, 15 and 45 seconds, then no more.
        _ => (failures <= 3).then(|| Duration::from_secs(5 * 3u64.pow(failures - 1))),
    }
}

impl Setback {
    /// The state after a helper session on `target` ended: `code` is its exit code when it ended
    /// by itself, None when Aster ended it (the window left the front, Home opened).
    fn after(previous: Option<Self>, target: Instance, code: Option<u32>, now: Instant) -> Option<Self> {
        let code = code.filter(|code| *code != 0)?;
        let failures = previous.filter(|setback| setback.target == target).map_or(0, |setback| setback.failures) + 1;
        Some(Self { target, failures, retry: retry_delay(code, failures).map(|delay| now + delay) })
    }

    fn holds(self, target: Instance, now: Instant) -> bool {
        self.target == target && self.retry.is_none_or(|at| now < at)
    }
}

pub(crate) fn follow_elevated(window: HWND) {
    // Without a pad there is nothing for the helper to read: it would start and end at once.
    if !crate::guide::gamepad_connected() { return; }
    if !crate::ui_access::available() || !app_controller::input_desktop_matches() {
        static NOTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !NOTED.swap(true, Ordering::AcqRel) {
            crate::failure::log("INFO", crate::failure::Code::UiAccessAppPadUnavailable,
                "an administrator window is in front and the signed controller helper is not available");
        }
        return;
    }
    let Some(target) = Instance::foreground(window) else { return; };
    let mut wanted = WANTED.lock().unwrap_or_else(|e| e.into_inner());
    let entry = wanted.get_or_insert(Wanted { target, seen: Instant::now(), running: false, setback: None });
    if entry.target != target {
        // A different elevated app: the running session sees the change and ends, the next call starts anew.
        if !elevated_target(target) { return; }
        entry.target = target;
    }
    entry.seen = Instant::now();
    if entry.running { return; }
    if !elevated_target(target) {
        // Once per window in front: the log then says why the pad stayed out of an administrator window.
        static LAST: Mutex<Option<Instance>> = Mutex::new(None);
        if LAST.lock().unwrap_or_else(|e| e.into_inner()).replace(target) != Some(target) {
            crate::log::info("elevated pad: the window in front is not an administrator program the helper may drive");
        }
        return;
    }
    if entry.setback.is_some_and(|setback| setback.holds(target, Instant::now())) { return; }
    let Some(parent) = Instance::new(std::process::id()) else { return; };
    entry.running = true;
    if std::thread::Builder::new().name("elevated-pad".into()).spawn(move || {
        let code = app_session(parent, target);
        if let Some(entry) = WANTED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            entry.running = false;
            entry.setback = Setback::after(entry.setback, target, code, Instant::now());
            if entry.setback.is_some_and(|setback| setback.retry.is_none()) {
                crate::failure::warn(crate::failure::Code::UiAccessAppPadGivenUp,
                    "elevated pad: the helper is not started again for this window");
            }
        }
    }).is_err() {
        entry.running = false;
    }
}

/// One helper session. Its exit code when the helper ended by itself, None when Aster ended it
/// or it never started.
fn app_session(parent: Instance, target: Instance) -> Option<u32> {
    let still_wanted = || !crate::guide::presented() && target.live()
        && WANTED.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
            .is_some_and(|entry| entry.target == target && entry.seen.elapsed() < APP_GRACE);
    let worker = unsafe { GetCurrentThreadId() };
    let grant = Grant::new(&grant_text(Mode::App, parent, target, worker))?;
    let line = format!("--app-pad {} {} {} {} {worker} {}", parent.pid, parent.birth, target.pid, target.birth, grant.0);
    let process = crate::ui_access::start(&line)?;
    crate::log::info("elevated pad: helper session started");
    let mut ended = None;
    unsafe {
        while WaitForSingleObject(process, 40) == WAIT_TIMEOUT && still_wanted() {}
        if WaitForSingleObject(process, 0) == WAIT_OBJECT_0 {
            let mut code = 0;
            if GetExitCodeProcess(process, &mut code) != 0 {
                ended = Some(code);
                if code != 0 {
                    crate::failure::warn(crate::failure::Code::UiAccessAppPadEnded, &exit_reason(code).replacen("setup pad", "elevated pad", 1));
                }
            }
        }
        CloseHandle(process);
    }
    drop(grant);
    ended
}

// The task the setup registers when its terms are accepted (Setup.cs PadTask) starts the helper
// elevated without a prompt. A task takes no arguments, so the request travels in a file of this
// account, read once; the helper still checks every identity itself, exactly as when Windows asks.
const TASK: &str = r"\Aster\Setup controller";
const REQUEST_AGE: Duration = Duration::from_secs(10);

enum Task { Started(windows_sys::Win32::Foundation::HANDLE), Missing, Failed }

fn exchange_dir() -> Option<std::path::PathBuf> {
    Some(std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Aster").join("setup-pad"))
}

fn through_task(request_line: &str, exe: &std::path::Path) -> Task {
    use std::hash::{BuildHasher, Hasher};
    use std::os::windows::process::CommandExt;
    // Installed where ordinary programs can write: the task is never used, Windows asks instead.
    if !task_trusted() { return Task::Missing; }
    let Some(dir) = exchange_dir() else { return Task::Missing };
    let Some(system) = std::env::var_os("SystemRoot") else { return Task::Missing };
    if std::fs::create_dir_all(&dir).is_err() { return Task::Missing; }
    let (request, reply) = (dir.join("request"), dir.join("reply"));
    let _ = std::fs::remove_file(&reply);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    let nonce = format!("{:016x}", hasher.finish());
    if std::fs::write(&request, format!("{nonce} {request_line}")).is_err() { return Task::Missing; }
    let ran = std::process::Command::new(std::path::Path::new(&system).join("System32").join("schtasks.exe"))
        .args(["/Run", "/TN", TASK])
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .status().is_ok_and(|status| status.success());
    if !ran {
        let _ = std::fs::remove_file(&request);
        return Task::Missing;
    }
    let deadline = Instant::now() + REQUEST_AGE;
    while Instant::now() < deadline {
        let pid = std::fs::read_to_string(&reply).ok()
            .and_then(|text| text.strip_prefix(&nonce).and_then(|rest| rest.trim().parse::<u32>().ok()));
        if let Some(pid) = pid {
            let _ = std::fs::remove_file(&reply);
            let same = crate::launcher::exe_of(pid).is_some_and(|path| path.eq_ignore_ascii_case(&exe.to_string_lossy()));
            let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if same && !process.is_null() { return Task::Started(process); }
            if !process.is_null() { unsafe { CloseHandle(process); } }
            crate::log::info("setup pad: task helper not verified");
            return Task::Failed;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    // The task ran but no helper answered: never ask Windows on top, a late helper may still start.
    let _ = std::fs::remove_file(&request);
    crate::log::info("setup pad: task helper did not answer");
    Task::Failed
}

// The helper's half: take the request once, answer with this process id, then run as usual.
pub fn run_setup_pad_task() {
    if task_entry_refused() { std::process::exit(INVALID_REQUEST as i32); }
    let Some(line) = task_request() else { std::process::exit(INVALID_REQUEST as i32) };
    let hold = line.strip_prefix("hold ");
    let words: Vec<String> = hold.unwrap_or(&line).split_whitespace().map(str::to_owned).collect();
    let ended = if hold.is_some() { hold_still(words.into_iter()) } else { assist(words.into_iter(), Mode::Setup) };
    if let Err(code) = ended { std::process::exit(code as i32); }
}

// Andrea, 23 Dec: «per i giochi che hanno un avvio come amministratore, i pulsanti del pannello di controllo
// passano in background anche al gioco». Such a game reads the pad from behind, and Windows lets only an
// administrator hold it still. The setup's task does: its helper pauses the game while the panel is over it
// and lets it go as soon as this worker thread ends, however it ends (the panel closed, Aster gone).
static HOLD_WANTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static HOLD_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn hold_game(pid: u32) {
    HOLD_WANTED.store(pid, Ordering::Release);
    if HOLD_BUSY.swap(true, Ordering::AcqRel) { return; }
    if std::thread::Builder::new().name("elevated-hold".into()).spawn(move || {
        if hold_session(pid).is_none() { crate::log::info("Control Center: the administrator game could not be held still"); }
        HOLD_BUSY.store(false, Ordering::Release);
    }).is_err() { HOLD_BUSY.store(false, Ordering::Release); }
}

pub(crate) fn release_game() { HOLD_WANTED.store(0, Ordering::Release); }
pub(crate) fn holding() -> bool { HOLD_WANTED.load(Ordering::Acquire) != 0 }

fn hold_session(pid: u32) -> Option<()> {
    let (parent, target) = (Instance::new(std::process::id())?, Instance::new(pid)?);
    if !holdable(target) { return None; }
    let exe = std::env::current_exe().ok()?;
    let worker = unsafe { GetCurrentThreadId() };
    let grant = Grant::new(&grant_text(Mode::Hold, parent, target, worker))?;
    let line = format!("hold {} {} {} {} {worker} {}", parent.pid, parent.birth, target.pid, target.birth, grant.0);
    let Task::Started(process) = through_task(&line, &exe) else { return None };
    crate::log::info("Control Center: administrator game held still while the panel is over it");
    unsafe {
        while HOLD_WANTED.load(Ordering::Acquire) == pid && WaitForSingleObject(process, 8) == WAIT_TIMEOUT {}
        let mut code = 0;
        if WaitForSingleObject(process, 0) == WAIT_OBJECT_0 && GetExitCodeProcess(process, &mut code) != 0 && code != 0 {
            crate::log::info(exit_reason(code));
        }
        CloseHandle(process);
    }
    drop(grant);
    Some(())
}

/// A game running as administrator, never a part of Windows, and never one an anti-cheat watches.
fn holdable(target: Instance) -> bool {
    elevated_target(target) && identified(target)
        && crate::launcher::exe_of(target.pid).is_some_and(|path| !anti_cheat_beside(std::path::Path::new(&path)))
}

fn anti_cheat_beside(exe: &std::path::Path) -> bool { anti_cheat(exe).is_some() }

/// The anti-cheat a game comes with: a file or folder next to its program, or the program's own name when
/// its anti-cheat lives elsewhere on the PC.
pub(crate) fn anti_cheat(exe: &std::path::Path) -> Option<String> {
    const ELSEWHERE: [&str; 9] = ["valorant-win64-shipping.exe", "league of legends.exe", "overwatch.exe", "cod.exe",
        "cs2.exe", "dota2.exe", "tf_win64.exe", "destiny2.exe", "robloxplayerbeta.exe"];
    let own = exe.file_name()?.to_string_lossy().to_ascii_lowercase();
    if ELSEWHERE.contains(&own.as_str()) { return Some(own); }
    exe.ancestors().skip(1).take(3).filter(|folder| folder.parent().is_some())
        .filter_map(|folder| std::fs::read_dir(folder).ok()).flatten().flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|name| anti_cheat_name(name))
}

fn anti_cheat_name(name: &str) -> bool {
    let name: String = name.to_ascii_lowercase().chars().filter(char::is_ascii_alphanumeric).collect();
    ["easyanticheat", "battleye", "eaanticheat", "startprotectedgame", "anticheat", "gameguard", "xigncode", "equ8", "randgrid", "faceit", "punkbuster", "vanguard"].iter().any(|known| name.starts_with(known))
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSuspendProcess(process: windows_sys::Win32::Foundation::HANDLE) -> i32;
    fn NtResumeProcess(process: windows_sys::Win32::Foundation::HANDLE) -> i32;
}

/// The helper's half.
fn hold_still(args: impl Iterator<Item=String>) -> Result<(), u32> {
    const PROCESS_SUSPEND_RESUME: u32 = 0x0800;
    let (_, parent, target) = authorize(args, Mode::Hold)?;
    let Some((_, _, worker)) = AUTHORIZED.get() else { return Err(WORKER_EXPIRED) };
    unsafe {
        let process = OpenProcess(PROCESS_SUSPEND_RESUME, 0, target.pid);
        if process.is_null() { return Err(HOLD_REFUSED); }
        // The panel may have closed while this was starting.
        if !worker.alive() { CloseHandle(process); return Ok(()); }
        if NtSuspendProcess(process) < 0 { CloseHandle(process); return Err(HOLD_REFUSED); }
        // Well within the task's own time limit, which would leave the game still.
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(1800) && parent.live() && target.live()
            && WaitForSingleObject(worker.0 as _, 250) == WAIT_TIMEOUT {}
        NtResumeProcess(process);
        CloseHandle(process);
    }
    Ok(())
}

fn task_request() -> Option<String> {
    let dir = exchange_dir()?;
    let request = dir.join("request");
    let fresh = std::fs::metadata(&request).ok()?.modified().ok()?
        .elapsed().is_ok_and(|age| age <= REQUEST_AGE);
    let text = std::fs::read_to_string(&request).ok();
    let _ = std::fs::remove_file(&request);
    let (nonce, line) = text?.trim().split_once(' ').map(|(n, l)| (n.to_owned(), l.to_owned()))?;
    if !fresh || nonce.len() != 16 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    std::fs::write(dir.join("reply"), format!("{nonce} {}", std::process::id())).ok()?;
    Some(line)
}
// Somebody who had Aster before the setup registered this task (an update, or an older installer)
// is asked once, in Aster, to accept it. Accepting starts Aster elevated a single time to register
// it; a refused or closed Windows prompt changes nothing, and the question comes back at the next start.
const OTHER_ACCOUNT: i32 = 2;
const NOT_INSTALLED: i32 = 3;
const REGISTER_FAILED: i32 = 4;
const FOLDER_OPEN: i32 = 5;

fn schtasks(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    let Some(system) = std::env::var_os("SystemRoot") else { return false };
    std::process::Command::new(std::path::Path::new(&system).join("System32").join("schtasks.exe"))
        .args(args)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .status().is_ok_and(|status| status.success())
}

/// Whether the task may be created, kept and used: this is the copy the setup installed, and
/// nobody but an administrator can change it, the libraries next to it, its folder or a folder
/// above (install_trust.rs). Read again each time: permissions can change while Aster runs.
pub(crate) fn task_trusted() -> bool {
    installed_exe().is_some_and(|exe| crate::install_trust::sealed_install(&exe))
}

/// Removes a task left where it should not be: Aster is installed in a folder ordinary programs
/// can write to, so the task would start whatever they put in aster.exe's place as administrator.
/// Windows lets only an administrator remove it. Aster never asks for those rights just for this:
/// until a moment it legitimately has them (the player accepted Windows' own prompt for a setup,
/// or the setup runs again) the task stays, unused, and the log says so.
pub(crate) fn retire_loose_task() {
    use crate::install_trust::{task_fate, TaskFate};
    let Some(exe) = installed_exe() else { return };
    let sealed = crate::install_trust::sealed_install(&exe);
    if task_fate(sealed, !sealed && schtasks(&["/Query", "/TN", TASK])) != TaskFate::Remove { return; }
    if schtasks(&["/Delete", "/F", "/TN", TASK]) {
        crate::failure::log("INFO", crate::failure::Code::SetupTaskRemoved,
            "setup task removed: Aster's folder can be changed without administrator rights");
    } else if !crate::install_trust::elevated() {
        static NOTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !NOTED.swap(true, Ordering::AcqRel) {
            crate::failure::warn(crate::failure::Code::SetupTaskRemovalWaiting,
                "setup task left in place and not used: removing it needs administrator rights");
        }
    } else {
        crate::failure::warn(crate::failure::Code::SetupTaskRemovalWaiting, "setup task could not be removed");
    }
}

/// Started by the task itself. Where the folder is not tight this copy does nothing with the
/// rights it was given, except removing the task.
pub(crate) fn task_entry_refused() -> bool {
    if task_trusted() { return false; }
    retire_loose_task();
    true
}

// Only the copy the setup installed may be started elevated by the task. A development or moved
// copy is never registered.
fn installed_exe() -> Option<std::path::PathBuf> {
    use winreg::{enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY}, RegKey};
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Aster", KEY_READ | KEY_WOW64_64KEY).ok()?;
    let folder: String = key.get_value("InstallLocation").ok()?;
    let installed = std::path::Path::new(folder.trim().trim_matches('"')).join("aster.exe");
    let exe = std::env::current_exe().ok()?;
    crate::launcher::normalize_path(&installed.to_string_lossy()).eq(&crate::launcher::normalize_path(&exe.to_string_lossy()))
        .then_some(exe)
}

fn other_account_marker() -> Option<std::path::PathBuf> { exchange_dir().map(|dir| dir.join("other-account")) }

#[tauri::command]
pub(crate) async fn setup_pad_permission_needed() -> bool {
    tauri::async_runtime::spawn_blocking(|| {
        permission_needed(task_trusted(), crate::ui_access::available,
            || other_account_marker().is_some_and(|marker| marker.exists()),
            || schtasks(&["/Query", "/TN", TASK]))
    }).await.unwrap_or(false)
}

/// Only the installed copy is ever asked, and only where its folder may hold the task (elsewhere
/// Windows goes on asking each time); the signed copy needs no task; an account that isn't this
/// one already approved it once (its rights aren't ours, asking again would change nothing); and a
/// task already there, from the setup or an earlier yes, means there is nothing to ask.
fn permission_needed(installed: bool, signed_copy: impl FnOnce() -> bool, other_account: impl FnOnce() -> bool,
    task_exists: impl FnOnce() -> bool) -> bool {
    installed && !signed_copy() && !other_account() && !task_exists()
}

#[test]
fn the_permission_is_asked_only_of_an_installed_copy_without_it() {
    let ask = |installed, signed, other, task| permission_needed(installed, || signed, || other, || task);
    // Updated from 1.0.0 without the task: asked.
    assert!(ask(true, false, false, false));
    // Fresh install, the setup registered the task; or accepted earlier; or updated again after a yes.
    assert!(!ask(true, false, false, true));
    // Portable or development copy, or installed where ordinary programs can write: never.
    assert!(!ask(false, false, false, false));
    assert!(!ask(false, false, false, true));
    // The signed copy with UI Access is there: nothing to ask, task or not.
    assert!(!ask(true, true, false, false));
    // Another account approved it once: never again.
    assert!(!ask(true, false, true, false));
    // The task was removed: asked again at the next start.
    assert!(ask(true, false, false, false));
}

#[tauri::command]
pub(crate) async fn setup_pad_permission_grant() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| -> Result<String, String> {
        let exe = installed_exe().ok_or("Aster isn't installed with its setup")?;
        if !crate::install_trust::sealed_install(&exe) { return Ok("unavailable".into()); }
        let user = std::env::var("USERNAME").map_err(|_| "No user name")?;
        let domain = std::env::var("USERDOMAIN").unwrap_or_default();
        let file: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
        let dir: Vec<_> = exe.parent().ok_or("No folder")?.as_os_str().encode_wide().chain([0]).collect();
        let verb: Vec<_> = "runas".encode_utf16().chain([0]).collect();
        let args: Vec<_> = format!("--register-setup-pad-task \"{domain}\\{user}\"").encode_utf16().chain([0]).collect();
        unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            info.lpDirectory = dir.as_ptr();
            info.lpParameters = args.as_ptr();
            if ShellExecuteExW(&mut info) == 0 {
                return Ok(if GetLastError() == ERROR_CANCELLED { "cancelled" } else { "failed" }.into());
            }
            if info.hProcess.is_null() { return Ok("failed".into()); }
            WaitForSingleObject(info.hProcess, 60_000);
            let mut code = 1;
            GetExitCodeProcess(info.hProcess, &mut code);
            CloseHandle(info.hProcess);
            Ok(match code as i32 {
                0 => { crate::log::info("setup pad: permission granted"); "granted" }
                OTHER_ACCOUNT => {
                    // Another account approved it: its rights aren't this user's. Don't ask again.
                    if let Some(marker) = other_account_marker() {
                        let _ = std::fs::create_dir_all(marker.parent().unwrap_or(&marker));
                        let _ = std::fs::write(marker, "");
                    }
                    "unavailable"
                }
                FOLDER_OPEN => "unavailable",
                _ => "failed",
            }.into())
        }
    }).await.map_err(|error| error.to_string())?
}

// The elevated half. The account Windows signed in to this session must be the one running
// elevated, and it must be the one that asked; otherwise nothing is registered.
pub fn register_setup_pad_task() {
    std::process::exit(match register_task() { Ok(()) => 0, Err(code) => code });
}

fn session_user() -> Option<(String, String)> {
    use windows_sys::Win32::System::RemoteDesktop::{WTSDomainName, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName,
        WTS_CURRENT_SESSION};
    let read = |class| unsafe {
        let mut buffer = std::ptr::null_mut();
        let mut bytes = 0;
        if WTSQuerySessionInformationW(std::ptr::null_mut(), WTS_CURRENT_SESSION, class, &mut buffer, &mut bytes) == 0 { return None; }
        let units = std::slice::from_raw_parts(buffer as *const u16, (bytes as usize / 2).saturating_sub(1));
        let text = String::from_utf16_lossy(units);
        WTSFreeMemory(buffer.cast());
        Some(text.trim_end_matches('\0').to_owned())
    };
    Some((read(WTSDomainName)?, read(WTSUserName)?))
}

fn register_task() -> Result<(), i32> {
    let exe = installed_exe().ok_or(NOT_INSTALLED)?;
    // Checked again here, with the rights that would create it: no task where ordinary programs
    // can change aster.exe, and one left by an earlier version goes now.
    if !crate::install_trust::sealed_install(&exe) {
        retire_loose_task();
        return Err(FOLDER_OPEN);
    }
    let asked = std::env::args().nth(2).ok_or(OTHER_ACCOUNT)?;
    let (domain, user) = session_user().ok_or(OTHER_ACCOUNT)?;
    let own = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    let session = format!("{domain}\\{user}");
    if !session.eq_ignore_ascii_case(&asked) || !session.eq_ignore_ascii_case(&own) { return Err(OTHER_ACCOUNT); }
    let escape = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let xml = format!("<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n\
<RegistrationInfo><Author>Aster</Author><Description>Lets Aster use the controller in a game's setup that needs administrator rights.</Description></RegistrationInfo>\n\
<Principals><Principal id=\"Author\"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>\n\
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\
<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><AllowHardTerminate>true</AllowHardTerminate><StartWhenAvailable>false</StartWhenAvailable>\
<AllowStartOnDemand>true</AllowStartOnDemand><Enabled>true</Enabled><Hidden>false</Hidden><ExecutionTimeLimit>PT35M</ExecutionTimeLimit>\
<Priority>4</Priority><IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings></Settings>\n\
<Actions Context=\"Author\"><Exec><Command>{command}</Command><Arguments>--setup-pad-task</Arguments></Exec></Actions>\n</Task>\n",
        user = escape(&session), command = escape(&exe.to_string_lossy()));
    let file = std::env::temp_dir().join(format!("aster-setup-controller-{}.xml", std::process::id()));
    let mut bytes = vec![0xFF, 0xFE];
    for unit in xml.encode_utf16() { bytes.extend_from_slice(&unit.to_le_bytes()); }
    std::fs::write(&file, bytes).map_err(|_| REGISTER_FAILED)?;
    let created = schtasks(&["/Create", "/F", "/TN", TASK, "/XML", &file.to_string_lossy()]);
    let _ = std::fs::remove_file(&file);
    created.then_some(()).ok_or(REGISTER_FAILED)
}
fn arguments(mut args: impl Iterator<Item=String>) -> Option<(Instance, Instance, u32, usize)> {
    let mut read = || Some(Instance { pid: args.next()?.parse().ok()?, birth: args.next()?.parse().ok()? });
    let parent = read()?;
    let target = read()?;
    let worker = args.next()?.parse().ok()?;
    let grant = args.next()?.parse().ok()?;
    (parent.pid != target.pid && parent.pid != 0 && target.pid != 0 && parent.birth != 0 && target.birth != 0
        && worker != 0 && grant != 0 && args.next().is_none()).then_some((parent, target, worker, grant))
}

/// Whether a controller is a program's doing and not a pad in somebody's hands: its device sits
/// under one of the known virtual buses. `chain` is the device and what it hangs from, each as its
/// instance id and its driver's service name.
pub(crate) fn virtual_device(chain: &[(String, String)]) -> bool {
    chain.iter().any(|(instance, service)| {
        ["vigembus", "scpvbus", "vjoy"].iter().any(|bus| service.eq_ignore_ascii_case(bus))
            || instance.to_ascii_uppercase().starts_with(r"ROOT\VIBESHINEVIRTUALGAMEPAD\")
    })
}

/// A virtual pad is left out while a pad of flesh and metal is connected: then nothing a program
/// feeds into a virtual one reaches an administrator window. Alone, it is still used: a player
/// whose only visible pad is a remapper's virtual one keeps the controller.
fn pad_usable(is_virtual: bool, physical_connected: bool) -> bool {
    !is_virtual || !physical_connected
}

/// The device a device path such as `\\?\HID#VID_045E&PID_028E&IG_00#3&1a2b&0&0000#{guid}` opens:
/// `HID\VID_045E&PID_028E&IG_00\3&1a2b&0&0000`. None for anything that is not such a path.
fn instance_of(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\").or_else(|| path.strip_prefix(r"\\.\"))?;
    let device = rest.rsplit_once("#{").map_or(rest, |(device, _)| device);
    let parts: Vec<&str> = device.split('#').collect();
    (parts.len() == 3 && parts.iter().all(|part| !part.is_empty() && !part.contains('\\'))).then(|| parts.join(r"\"))
}

/// The device behind an SDL pad's path and everything above it. Empty when the path isn't a
/// device Windows can look up (a pad SDL only sees through XInput).
pub(crate) fn device_chain(path: &str) -> Vec<(String, String)> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{CM_Get_DevNode_Registry_PropertyW, CM_Get_Device_IDW,
        CM_Get_Parent, CM_Locate_DevNodeW, CM_DRP_SERVICE, CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS};
    let text = |units: &[u16]| String::from_utf16_lossy(units.split(|unit| *unit == 0).next().unwrap_or_default());
    let mut chain = Vec::new();
    let Some(instance) = instance_of(path) else { return chain };
    let instance: Vec<u16> = instance.encode_utf16().chain([0]).collect();
    unsafe {
        let mut node = 0;
        if CM_Locate_DevNodeW(&mut node, instance.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS { return chain; }
        for _ in 0..8 {
            let mut id = [0u16; 512];
            if CM_Get_Device_IDW(node, id.as_mut_ptr(), id.len() as u32, 0) != CR_SUCCESS { break; }
            let mut service = [0u16; 128];
            let mut size = (service.len() * 2) as u32;
            let named = CM_Get_DevNode_Registry_PropertyW(node, CM_DRP_SERVICE, std::ptr::null_mut(),
                service.as_mut_ptr().cast(), &mut size, 0) == CR_SUCCESS;
            chain.push((text(&id), if named { text(&service) } else { String::new() }));
            let mut parent = 0;
            if CM_Get_Parent(&mut parent, node, 0) != CR_SUCCESS { break; }
            node = parent;
        }
    }
    chain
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
// 42 is ui_access::NO_UI_ACCESS.
const GRANT_MISSING: u32 = 43;
const HOLD_REFUSED: u32 = 44;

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
        GRANT_MISSING => "setup pad: the request was not found in Aster",
        HOLD_REFUSED => "setup pad: Windows did not let the game be held still",
        crate::ui_access::NO_UI_ACCESS => "setup pad: helper without UI Access",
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

// A brief USB or radio reset changes the SDL instance ID. Keep the existing
// grant only while its original worker, target and parent are still alive.
#[derive(Default)]
struct Reconnect {
    absent_since: Option<Instant>,
}

impl Reconnect {
    fn waiting(&mut self, now: Instant, available: bool) -> bool {
        if available {
            self.absent_since = None;
            return false;
        }
        self.absent_since.get_or_insert(now);
        true
    }

    fn expired(&self, now: Instant) -> bool {
        self.absent_since.is_some_and(|since| now.saturating_duration_since(since) >= Duration::from_secs(10))
    }
}

pub fn run_setup_pad() {
    // Windows has just asked and the player said yes: the one moment this copy has the rights
    // to remove a task that should not be there (retire_loose_task).
    if !crate::ui_access::is_helper() && crate::install_trust::elevated() { retire_loose_task(); }
    if let Err(code) = assist(std::env::args().skip(2), Mode::Setup) { std::process::exit(code as i32); }
}

/// The signed helper only: the pad in an app or Windows program running as administrator.
pub fn run_app_pad() {
    if !crate::ui_access::is_helper() { std::process::exit(INVALID_REQUEST as i32); }
    if let Err(code) = assist(std::env::args().skip(2), Mode::App) { std::process::exit(code as i32); }
}

/// Checks who asks, for what and on which program, before the helper does anything at all.
fn authorize(args: impl Iterator<Item=String>, kind: Mode) -> Result<(std::path::PathBuf, Instance, Instance), u32> {
    if MODE.set(kind).is_err() { return Err(INVALID_REQUEST); }
    let (parent, target, tid, grant) = arguments(args).ok_or(INVALID_REQUEST)?;
    let path = crate::launcher::exe_of(parent.pid).ok_or(UNVERIFIED_TARGET)?;
    let exe = std::env::current_exe().map_err(|_| UNVERIFIED_TARGET)?;
    // The signed copy lives apart from Aster: its parent must be the aster.exe the setup installed.
    let expected = if crate::ui_access::is_helper() {
        crate::ui_access::installed_aster().ok_or(UNVERIFIED_TARGET)?
    } else { exe.clone() };
    let eligible = match kind { Mode::Setup => identified(target), Mode::App => elevated_target(target), Mode::Hold => holdable(target) };
    if !parent.live() || !expected.to_string_lossy().eq_ignore_ascii_case(&path) || !eligible {
        return Err(UNVERIFIED_TARGET);
    }
    let thread = unsafe { OpenThread(THREAD_SYNCHRONIZE | THREAD_QUERY_LIMITED_INFORMATION, 0, tid) };
    if thread.is_null() { return Err(THREAD_UNAVAILABLE); }
    let worker = Lifetime(thread as usize);
    if unsafe { GetProcessIdOfThread(thread) } != parent.pid || !worker.alive()
        || AUTHORIZED.set((parent, target, worker)).is_err() { return Err(WORKER_EXPIRED); }
    // The same request must sit in memory that Aster itself holds (Grant).
    if !Grant::held_by(parent.pid, grant, &grant_text(kind, parent, target, tid)) { return Err(GRANT_MISSING); }
    Ok((exe, parent, target))
}

fn assist(args: impl Iterator<Item=String>, kind: Mode) -> Result<(), u32> {
    let (exe, parent, target) = authorize(args, kind)?;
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
        // Not needed to run: without it no pad is told apart as driver-made.
        let pad_path = GetProcAddress(lib, c"SDL_GetGamepadPathForID".as_ptr().cast()).map(|f|
            std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn(u32) -> *const std::ffi::c_char>(f));
        let connected = function!("SDL_GamepadConnected", unsafe extern "C" fn(*mut c_void) -> bool);
        let update = function!("SDL_UpdateGamepads", unsafe extern "C" fn());
        let close = function!("SDL_CloseGamepad", unsafe extern "C" fn(*mut c_void));
        let quit = function!("SDL_Quit", unsafe extern "C" fn());
        let pressed = function!("SDL_GetGamepadButton", app_controller::ButtonReader);
        let axis = function!("SDL_GetGamepadAxis", app_controller::AxisReader);
        hint(c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS".as_ptr().cast(), c"1".as_ptr().cast());
        if !init(0x2000) { return Err(SDL_INIT); }
        let mut pads = Vec::new();
        // The pads a program made through a virtual bus driver, by SDL id (pad_usable).
        let driver_made = std::cell::RefCell::new(std::collections::HashSet::<u32>::new());
        let refresh = |pads: &mut Vec<(u32, *mut c_void)>| {
            let mut count = 0;
            let ids = list(&mut count);
            if ids.is_null() { return false; }
            let current = std::slice::from_raw_parts(ids, count.clamp(0, 16) as usize);
            driver_made.borrow_mut().retain(|id| current.contains(id));
            reconcile_pads(pads, current, |pad| connected(pad), |id| {
                if virtual_pad(id) { return None; }
                let path = pad_path.map_or(std::ptr::null(), |read| read(id));
                let made = !path.is_null()
                    && virtual_device(&device_chain(&std::ffi::CStr::from_ptr(path).to_string_lossy()));
                let pad = open(id);
                if !pad.is_null() && made { driver_made.borrow_mut().insert(id); }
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
        let mut reconnect = Reconnect::default();
        // An app can stay open for hours; Aster starts a new session after this one in any case.
        let lifetime = Duration::from_secs(if kind == Mode::App { 4 * 3600 } else { 1800 });
        let scope = if kind == Mode::App { Scope::ElevatedApp } else { Scope::SetupPad };
        while AUTHORIZED.get().is_some_and(|(_, _, thread)| thread.alive())
            && parent.live() && target.live()
            && start.elapsed() < lifetime && !reconnect.expired(Instant::now()) {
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
            if reconnect.waiting(Instant::now(), pads.iter().any(|&(_, p)| connected(p))) {
                selected = None;
                controller.reset();
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            if front.accepts_input() {
                if presented != window {
                    // An elevated app is framed like every window Aster opens (window_maximizer.rs);
                    // Aster itself can't resize it, Windows keeps it out of reach just like the input.
                    if kind == Mode::App { crate::window_maximizer::fit_elevated(window, target.pid); }
                    else { crate::launch_curtain::present_configuration(window, target.pid); }
                    presented = window;
                }
                // Require a fresh gesture, then neutralize again before delivering an action.
                let made = driver_made.borrow();
                let physical = pads.iter().any(|&(id, pad)| !made.contains(&id) && connected(pad));
                let usable = |&(id, pad): &(u32, *mut c_void)| connected(pad) && pad_usable(made.contains(&id), physical);
                let active = |entry: &(u32, *mut c_void)| usable(entry)
                    && ((0..4).any(|i| axis(entry.1, i).unsigned_abs() > 9000) || (0..15).any(|i| pressed(entry.1, i)));
                let last = pads.iter().copied().find(|entry| Some(entry.0) == selected && usable(entry));
                let chosen = last.filter(active).or_else(|| pads.iter().copied().find(active))
                    .or(last).or_else(|| pads.iter().copied().find(usable));
                selected = chosen.map(|(id, _)| id);
                if let Some((id, pad)) = chosen {
                    controller.tick(window, scope, id, pad, axis, pressed);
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
    fn a_radio_reset_requires_a_new_pad_and_does_not_extend_the_grace_period() {
        let start = Instant::now();
        let mut reconnect = Reconnect::default();
        assert!(!reconnect.waiting(start, true));
        assert!(reconnect.waiting(start, false));
        assert!(reconnect.waiting(start + Duration::from_secs(7), false));
        assert!(!reconnect.expired(start + Duration::from_millis(9999)));
        assert!(reconnect.expired(start + Duration::from_secs(10)));

        let mut reconnect = Reconnect::default();
        assert!(reconnect.waiting(start, false));
        assert!(!reconnect.waiting(start + Duration::from_secs(2), true));
        assert!(!reconnect.expired(start + Duration::from_secs(20)));
        let mut pads = vec![(3, 10)];
        let mut closed = vec![];
        reconcile_pads(&mut pads, &[], |_| false, |_| None, |pad| closed.push(pad));
        reconcile_pads(&mut pads, &[9], |_| true, |_| Some(20), |_| unreachable!());
        assert_eq!(closed, [10]);
        assert_eq!(pads, [(9, 20)]);
    }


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
        // Every code the helper can end with says something of its own, the signed copy's included.
        let codes = [INVALID_REQUEST, UNVERIFIED_TARGET, THREAD_UNAVAILABLE, WORKER_EXPIRED, DLL_MISSING, DLL_MISMATCH, DLL_LOAD,
            DLL_SYMBOL, SDL_INIT, SDL_LIST, NO_CONTROLLER, crate::ui_access::NO_UI_ACCESS, GRANT_MISSING, HOLD_REFUSED];
        let reasons: std::collections::HashSet<_> = codes.iter().map(|code| exit_reason(*code)).collect();
        assert_eq!(reasons.len(), codes.len());
        assert!(!reasons.contains("setup pad: unexpected helper exit"));
    }

    #[test]
    fn a_failing_helper_is_not_started_over_and_over() {
        let now = Instant::now();
        let (window, other) = (Instance { pid: 30, birth: 300 }, Instance { pid: 31, birth: 310 });
        // Aster ended the session, or the helper ended cleanly: nothing held back.
        assert_eq!(Setback::after(None, window, None, now), None);
        assert_eq!(Setback::after(None, window, Some(0), now), None);
        // No pad the helper can use: a few tries three seconds apart, then no more for this window.
        let mut setback = None;
        for failure in 1..=5 {
            setback = Setback::after(setback, window, Some(NO_CONTROLLER), now);
            let held = setback.expect("held back");
            assert_eq!((held.failures, held.retry), (failure, Some(now + Duration::from_secs(3))));
            assert!(held.holds(window, now + Duration::from_millis(2999)));
            assert!(!held.holds(window, now + Duration::from_secs(3)));
        }
        let last = Setback::after(setback, window, Some(NO_CONTROLLER), now).expect("held back");
        assert!(last.retry.is_none() && last.holds(window, now + Duration::from_secs(3600)));
        // Another window is never held back by this one's failures, and starts its own count.
        assert!(!last.holds(other, now));
        assert_eq!(Setback::after(Some(last), other, Some(NO_CONTROLLER), now).map(|s| s.failures), Some(1));
        // A refused identity, a missing library or no UI Access: the same start fails the same way.
        for code in [INVALID_REQUEST, UNVERIFIED_TARGET, GRANT_MISSING, DLL_MISSING, DLL_MISMATCH, crate::ui_access::NO_UI_ACCESS] {
            assert_eq!(retry_delay(code, 1), None, "{code}");
        }
        // Anything else: longer each time, three times.
        assert_eq!([1, 2, 3, 4].map(|n| retry_delay(SDL_INIT, n).map(|d| d.as_secs())), [Some(5), Some(15), Some(45), None]);
        assert_eq!(retry_delay(0xdead, 4), None);
        // A session that worked in between clears the count.
        let again = Setback::after(Setback::after(setback, window, Some(0), now), window, Some(SDL_LIST), now);
        assert_eq!(again.map(|s| s.failures), Some(1));
    }

    #[test]
    fn a_game_with_an_anti_cheat_is_never_held_still() {
        for name in ["EasyAntiCheat", "EasyAntiCheat_EOS", "BattlEye", "EAAntiCheat.GameServiceLauncher.exe", "start_protected_game.exe"] {
            assert!(anti_cheat_name(name), "{name}");
        }
        for name in ["SMB1R.exe", "Engine", "battle", "easy"] { assert!(!anti_cheat_name(name), "{name}"); }
        // A request to hold a game is no request to drive a setup or an app.
        let (parent, target) = (Instance { pid: 20, birth: 200 }, Instance { pid: 30, birth: 300 });
        assert_ne!(grant_text(Mode::Hold, parent, target, 44), grant_text(Mode::App, parent, target, 44));
        assert_ne!(grant_text(Mode::Hold, parent, target, 44), grant_text(Mode::Setup, parent, target, 44));
    }

    #[test]
    fn the_request_must_be_the_one_aster_holds() {
        let (parent, target) = (Instance { pid: 20, birth: 200 }, Instance { pid: 30, birth: 300 });
        let text = grant_text(Mode::App, parent, target, 44);
        let mut held = vec![0u8; GRANT_BYTES];
        held[..text.len()].copy_from_slice(text.as_bytes());
        assert!(grant_matches(&held, &text));
        // Another window, another worker, another kind of session: not this request.
        assert!(!grant_matches(&held, &grant_text(Mode::App, parent, Instance { pid: 31, birth: 300 }, 44)));
        assert!(!grant_matches(&held, &grant_text(Mode::App, parent, target, 45)));
        assert!(!grant_matches(&held, &grant_text(Mode::Setup, parent, target, 44)));
        assert!(!grant_matches(&held, &grant_text(Mode::App, Instance { pid: 20, birth: 201 }, target, 44)));
        // A longer text that only starts the same way, empty memory, or memory with no room for an end.
        held[text.len()] = b'9';
        assert!(!grant_matches(&held, &text));
        assert!(!grant_matches(&vec![0u8; GRANT_BYTES], &text));
        assert!(!grant_matches(text.as_bytes(), &text));
        assert!(!grant_matches(&held, ""));
        // The real thing: a handle of this process holds the request; any other handle value doesn't.
        let grant = Grant::new(&text).expect("shared memory");
        assert!(Grant::held_by(std::process::id(), grant.0, &text));
        assert!(!Grant::held_by(std::process::id(), grant.0, &grant_text(Mode::Setup, parent, target, 44)));
        assert!(!Grant::held_by(std::process::id(), grant.0 + 0x4000_0000, &text));
        let value = grant.0;
        drop(grant);
        assert!(!Grant::held_by(std::process::id(), value, &text));
    }

    #[test]
    fn a_driver_made_pad_gives_way_to_a_real_one() {
        let chain = |entries: &[(&str, &str)]| entries.iter().map(|(id, service)| ((*id).to_owned(), (*service).to_owned())).collect::<Vec<_>>();
        // A pad on USB or Bluetooth.
        assert!(!virtual_device(&chain(&[(r"HID\VID_054C&PID_0CE6&MI_03\7&1", "HidUsb"), (r"USB\VID_054C&PID_0CE6&MI_03\6&2", "HidUsb"),
            (r"USB\VID_054C&PID_0CE6\5&3", "usbccgp"), (r"USB\ROOT_HUB30\4&4", "USBHUB3"), (r"PCI\VEN_8086&DEV_A36D\3&5", "USBXHCI")])));
        assert!(!virtual_device(&chain(&[(r"HID\VID_045E&PID_0B13&IG_00\9&1", "xinputhid"), (r"BTHLEDEVICE\{00001812}\8&2", "HidBth")])));
        // The same Xbox 360 identity made by a virtual bus; Aster's own mirror of a DualSense.
        assert!(virtual_device(&chain(&[(r"HID\VID_045E&PID_028E&IG_00\3&1", "HidUsb"), (r"USB\VID_045E&PID_028E\01", "xusb22"),
            (r"ROOT\SYSTEM\0001", "ViGEmBus"), (r"HTREE\ROOT\0", "")])));
        assert!(virtual_device(&chain(&[(r"HID\VID_045E&PID_0B12\1&2", "HidUsb"), (r"root\vibeshinevirtualgamepad\0003", "")])));
        assert!(virtual_device(&chain(&[(r"HID\VID_1234&PID_BEAD\1&2", "vjoy")])));
        // A path Windows can't look up (a pad seen only through XInput) is not called virtual.
        assert!(!virtual_device(&[]));
        assert_eq!(instance_of(r"\\?\HID#VID_045E&PID_028E&IG_00#3&1a2b&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}").as_deref(),
            Some(r"HID\VID_045E&PID_028E&IG_00\3&1a2b&0&0000"));
        for other in ["XInput#0", r"\\?\HID#VID_045E", r"\\?\C:\pad", ""] {
            assert_eq!(instance_of(other), None, "{other}");
        }
        // Used alone, left out next to a real pad.
        assert!(pad_usable(true, false));
        assert!(!pad_usable(true, true));
        assert!(pad_usable(false, true) && pad_usable(false, false));
    }

    #[test]
    fn the_helper_never_drives_a_command_line_or_the_registry() {
        for path in [r"C:\Windows\System32\cmd.exe", r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            r"C:\Program Files\PowerShell\7\pwsh.exe", r"C:\Windows\regedit.exe", r"C:\Windows\System32\mmc.exe",
            r"C:\Windows\System32\consent.exe", r"C:\Windows\System32\wscript.exe", r"C:\Windows\System32\conhost.exe",
            r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.0\WindowsTerminal.exe",
            r"C:\Program Files\Windows Defender\MSASCui.exe", r"D:\Games\Aster\aster.exe",
            r"C:\Program Files\Common Files\Aster\Controller\aster-uiaccess.exe"] {
            assert!(!drivable_image(path), "{path}");
        }
        // What the player opens from Aster and Windows starts as administrator.
        for path in [r"C:\Windows\System32\Taskmgr.exe", r"D:\Apps\MSI Afterburner\MSIAfterburner.exe",
            r"C:\Program Files\HWiNFO64\HWiNFO64.exe", r"C:\Windows\System32\msiexec.exe"] {
            assert!(drivable_image(path), "{path}");
        }
    }

    #[test]
    fn only_a_specific_setup_and_live_parent_can_be_named() {
        let parse = |s: &str| arguments(s.split_whitespace().map(str::to_owned));
        assert!(parse("20 200 30 300 44 1284").is_some());
        for invalid in ["20 200 30 300", "20 200 30 300 44", "20 200 30 300 44 1284 action", "20 200 20 300 44 1284",
            "20 200 0 300 44 1284", "20 200 30 0 44 1284", "20 200 30 300 0 1284", "20 200 30 300 44 0", "20 200 30 300 44 x"] {
            assert!(parse(invalid).is_none());
        }
        for setup in ["VulkanRT-1.1.108.0-Installer.exe", "EAappInstaller.exe", "UbisoftConnectInstaller.exe"] {
            assert!(prerequisite(setup), "{setup}");
        }
        for other in ["vulkanrt-1.2.3.4-game.exe", "vulkanrt-..3.4-installer.exe", "vulkanrt-1.2.3.x-installer.exe"] {
            assert!(!prerequisite(other), "{other}");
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
