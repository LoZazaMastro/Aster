//! Automatic Gaming Mode policy. The UI never waits for a process enumeration or an
//! audio endpoint. A short-lived sibling owns every lease, so a crash of the shell
//! closes the pipe and restores priorities without trusting a PID from disk.
use crate::background_browser::BrowserBudget;
use std::{
    io::{BufRead, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{atomic::{AtomicBool, AtomicU64, Ordering}, mpsc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};
use tauri::AppHandle;
use windows_sys::Win32::{
    System::Threading::CREATE_NO_WINDOW,
    UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

static PROTECTED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static ENABLED: AtomicBool = AtomicBool::new(false);
static EPOCH: AtomicU64 = AtomicU64::new(0);
static PIPE: Mutex<Option<ChildStdin>> = Mutex::new(None);
static WORKER: OnceLock<thread::Thread> = OnceLock::new();
const HEARTBEAT: Duration = Duration::from_secs(1);
const EXPIRY: Duration = Duration::from_secs(3);

pub(crate) fn protect_apps(mut pids: Vec<u32>) {
    pids.sort_unstable();
    pids.dedup();
    let mut previous = PROTECTED.lock().unwrap_or_else(|e| e.into_inner());
    if *previous != pids {
        *previous = pids;
        drop(previous);
        release();
    }
}

#[derive(Default)]
struct Demand {
    last: Option<(u64, u64)>,
    busy: u8,
    quiet: u8,
    needed: bool,
}

impl Demand {
    fn observe(&mut self, times: Option<(u64,u64)>) -> bool {
        let old = std::mem::replace(&mut self.last, times);
        let sample = old.zip(times).and_then(|((old_total,old_idle),(total,idle))| {
            let total = total.checked_sub(old_total)?;
            let busy = total.checked_sub(idle.checked_sub(old_idle)?)?;
            busy.checked_mul(100)?.checked_div(total)
        });
        let Some(load) = sample else {
            self.busy = 0;
            self.quiet = 0;
            self.needed = false;
            return false;
        };
        self.busy = if load >= 70 { self.busy.saturating_add(1) } else { 0 };
        self.quiet = if load < 50 { self.quiet.saturating_add(1) } else { 0 };
        if self.busy >= 3 { self.needed = true; }
        if self.quiet >= 5 { self.needed = false; }
        self.needed
    }
}

fn cpu_times() -> Option<(u64, u64)> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 { return None; }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    // The Windows kernel counter includes idle time.
    Some((ticks(kernel).checked_add(ticks(user))?, ticks(idle)))
}

pub(crate) fn configure(app: &AppHandle, enabled: bool) {
    if !enabled { stop(); return; }
    let worker = WORKER.get_or_init(|| {
        let app = app.clone();
        thread::spawn(move || supervise(app)).thread().clone()
    });
    ENABLED.store(true, Ordering::Release);
    worker.unpark();
}

pub(crate) fn stop() {
    if ENABLED.swap(false, Ordering::AcqRel) { invalidate(); }
}

pub(crate) fn release() {
    if ENABLED.load(Ordering::Acquire) { invalidate(); }
}

fn invalidate() {
    EPOCH.fetch_add(1, Ordering::AcqRel);
    // Closing a pipe wakes the independent guard even while COM is busy here.
    if let Ok(mut pipe) = PIPE.try_lock() { pipe.take(); }
    if let Some(worker) = WORKER.get() { worker.unpark(); }
}

fn sample(app: &AppHandle) -> Option<String> {
    if !crate::gaming_mode::active() || crate::guide::presented()
        || crate::launch_curtain::covering_main() || crate::launcher::app_in_front() {
        return None;
    }
    let window = unsafe { GetForegroundWindow() };
    let game = crate::launcher::confirmed_foreground_game(app, window)?;
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut pid); }
    // Never infer an app's identity from a shared ApplicationFrameHost.
    if pid != game.pid || !BrowserBudget::has_candidate() { return None; }
    let mut line = format!("{} {} {}", window as isize, pid, game.created);
    let mut audio = crate::audio_devices::active_audio_owners()?;
    audio.push(pid);
    audio.extend_from_slice(&PROTECTED.lock().ok()?);
    audio.sort_unstable();
    audio.dedup();
    if audio.len() > 64 || unsafe { GetForegroundWindow() } != window { return None; }
    for id in audio { line.push_str(&format!(" {id}")); }
    line.push('\n');
    Some(line)
}

fn spawn_guard() -> std::io::Result<Child> {
    Command::new(std::env::current_exe()?).arg("--gaming-background")
        .creation_flags(CREATE_NO_WINDOW).stdin(Stdio::piped())
        .stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

fn supervise(app: AppHandle) {
    let mut child: Option<Child> = None;
    let mut demand = Demand::default();
    let mut generation = 0;
    loop {
        if let Some(process) = child.as_mut() {
            if process.try_wait().ok().flatten().is_some() {
                child = None;
                crate::log::info("gaming: browser monitoring ended");
                PIPE.lock().unwrap_or_else(|e| e.into_inner()).take();
            }
        }
        let epoch = EPOCH.load(Ordering::Acquire);
        if generation != epoch {
            generation = epoch;
            PIPE.lock().unwrap_or_else(|e| e.into_inner()).take();
            demand = Demand::default();
            thread::park_timeout(HEARTBEAT);
            continue;
        }
        if !ENABLED.load(Ordering::Acquire) {
            if child.is_some() { thread::park_timeout(HEARTBEAT); } else { thread::park(); }
            continue;
        }
        let start = Instant::now();
        // Idle sessions never enumerate endpoints or create a supervisor.
        let data = demand.observe(cpu_times()).then(|| sample(&app)).flatten()
            .filter(|_| start.elapsed() < HEARTBEAT);
        let mut fresh = None;
        if data.is_some() && child.is_none() {
            if let Ok(mut guard) = spawn_guard() {
                fresh = guard.stdin.take();
                child = Some(guard);
                crate::log::info("gaming: CPU demand sustained, checking idle browsers");
            }
        }
        {
            let mut pipe = PIPE.lock().unwrap_or_else(|e| e.into_inner());
            if epoch == EPOCH.load(Ordering::Acquire) && ENABLED.load(Ordering::Acquire) {
                if fresh.is_some() { *pipe = fresh; }
                if let (Some(message), Some(input)) = (data, pipe.as_mut()) {
                    if input.write_all(message.as_bytes()).is_err() { pipe.take(); }
                } else { pipe.take(); }
            }
        }
        thread::park_timeout(HEARTBEAT);
    }
}

fn checked_sample(line: &str) -> Option<Vec<u32>> {
    let mut fields = line.split_ascii_whitespace();
    let hwnd = fields.next()?.parse::<isize>().ok()? as windows_sys::Win32::Foundation::HWND;
    let pid = fields.next()?.parse::<u32>().ok()?;
    let born = fields.next()?.parse::<u64>().ok()?;
    if hwnd.is_null() || pid == 0 || unsafe { GetForegroundWindow() } != hwnd { return None; }
    let mut actual = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut actual); }
    if actual != pid || crate::launch_curtain::live_process_creation(pid)? != born { return None; }
    let audio: Vec<u32> = fields.map(str::parse).collect::<Result<_, _>>().ok()?;
    (audio.len() <= 64 && !audio.contains(&0)).then_some(audio)
}

pub(crate) fn follow(mut budget: BrowserBudget, lines: mpsc::Receiver<String>, timeout: Duration) {
    while let Ok(message) = lines.recv_timeout(timeout) {
        let Some(audio) = checked_sample(&message) else { break; };
        budget.refresh(&audio);
    }
    for _ in 0..3 {
        budget.restore();
        if budget.count() == 0 { break; }
        thread::sleep(Duration::from_millis(40));
    }
}

pub fn watch_background_budget() {
    if !crate::shell_ready::same_executable_parent() { return; }
    let (writer, lines) = mpsc::sync_channel(0);
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break; };
            if line.len() > 1024 || writer.send(line).is_err() { break; }
        }
    });
    follow(BrowserBudget::default(), lines, EXPIRY);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::{GetPriorityClass, NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS};

    #[test]
    #[ignore = "read-only check of Windows CPU and audio endpoints"]
    fn check_live_counters() {
        let first = cpu_times().unwrap();
        let endpoints = crate::audio_devices::active_audio_owners();
        let _visible = BrowserBudget::has_candidate();
        std::thread::sleep(Duration::from_millis(100));
        let next = cpu_times().unwrap();
        assert!(next.0 > first.0 && next.1 >= first.1);
        assert!(endpoints.is_some(), "uncertain audio snapshot, must not adjust processes");
    }

    #[test]
    fn only_sustained_cpu_pressure_can_request_work_and_a_drop_releases_it() {
        let mut demand = Demand::default();
        let mut clock = (1000, 100);
        assert!(!demand.observe(Some(clock)));
        for (load, needed) in [(95, false), (10, false), (70, false), (85, false), (85, true),
            (60, true), (20, true), (35, true), (40, true), (20, true), (10, false)] {
            clock.0 += 100;
            clock.1 += 100 - load;
            assert_eq!(demand.observe(Some(clock)), needed);
        }
        assert!(!demand.observe(None));
        assert!(!demand.observe(Some(clock)));
        assert!(!demand.observe(Some(clock)));
        assert!(!demand.observe(Some((1,1))));
    }

    #[test]
    fn rejects_missing_or_invalid_foreground() {
        for msg in ["", "0 1 4", "1 0 0", "1 1 0", "missing"] {
            assert!(checked_sample(msg).is_none());
        }
    }

    #[test]
    fn closed_pipe_timeout_and_stale_focus_restore_owned_child() {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "background_browser::tests::fixture_wait"])
            .env("ASTER_BROWSER_TEST_CHILD", "1")
            .creation_flags(CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let class = || unsafe { GetPriorityClass(child.as_raw_handle()) };
        for mode in 0..3 {
            let mut budget = BrowserBudget::default();
            assert!(budget.limit_fixture(child.id()));
            assert_eq!(class(), BELOW_NORMAL_PRIORITY_CLASS);
            let (tx, rx) = mpsc::channel();
            let start = Instant::now();
            if mode == 0 { drop(tx); } else if mode == 1 { tx.send("0 1 0".into()).unwrap(); }
            follow(budget, rx, Duration::from_millis(40));
            assert_eq!(class(), NORMAL_PRIORITY_CLASS);
            assert!(start.elapsed() < Duration::from_millis(250));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}
