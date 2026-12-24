//! Andrea, 11 Dec (E88): twice Aster stopped while Spotify started during a game, and the log simply ended:
//! no panic, no Windows report. What can end or freeze Aster without a Rust panic now leaves a line:
//!   · a native crash (the exception code and the module it happened in);
//!   · the main thread (windows, the page's messages) not answering for seconds;
//!   · a WebView2 process (page, GPU, browser) that failed.

#[cfg(windows)]
mod native {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, Instant};
    use tauri::{AppHandle, Manager};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    #[repr(C)]
    struct ExceptionRecord {
        code: u32,
        flags: u32,
        record: *mut ExceptionRecord,
        address: *mut c_void,
    }

    #[repr(C)]
    struct ExceptionPointers {
        record: *const ExceptionRecord,
        context: *mut c_void,
    }

    type Filter = unsafe extern "system" fn(*const ExceptionPointers) -> i32;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetUnhandledExceptionFilter(filter: Option<Filter>) -> *mut c_void;
        fn GetModuleHandleExW(flags: u32, address: *const u16, module: *mut *mut c_void) -> i32;
        fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
    }

    const FROM_ADDRESS: u32 = 0x4;
    const UNCHANGED_REFCOUNT: u32 = 0x2;

    fn module_of(address: *mut c_void) -> String {
        unsafe {
            let mut module = std::ptr::null_mut();
            if GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, address as *const u16, &mut module) == 0 {
                return "unknown module".into();
            }
            let mut name = [0u16; 260];
            let length = GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) as usize;
            let path = String::from_utf16_lossy(&name[..length.min(name.len())]);
            let file = path.rsplit('\\').next().unwrap_or(&path).to_owned();
            format!("{file} +0x{:x}", address as usize - module as usize)
        }
    }

    unsafe extern "system" fn on_crash(pointers: *const ExceptionPointers) -> i32 {
        let record = unsafe { pointers.as_ref().and_then(|p| p.record.as_ref()) };
        match record {
            Some(record) => crate::log::native_crash(&format!("native exception 0x{:08x} in {} (thread {:?})",
                record.code, module_of(record.address), std::thread::current().name().unwrap_or("unnamed"))),
            None => crate::log::native_crash("native exception with no record"),
        }
        0 // EXCEPTION_CONTINUE_SEARCH: Windows ends the process as before.
    }

    static BEAT: AtomicU64 = AtomicU64::new(0);
    static QUEUED: AtomicBool = AtomicBool::new(false);

    pub(crate) fn install(app: &AppHandle) {
        unsafe { SetUnhandledExceptionFilter(Some(on_crash)); }
        let started = Instant::now();
        follow_views(app);
        let app = app.clone();
        let _ = std::thread::Builder::new().name("main-thread-watch".into()).spawn(move || {
            let mut stuck_since: Option<u64> = None;
            loop {
                follow_views(&app);
                if !QUEUED.swap(true, Ordering::AcqRel) && app.run_on_main_thread(move || {
                    BEAT.store(started.elapsed().as_millis() as u64, Ordering::Release);
                    QUEUED.store(false, Ordering::Release);
                }).is_err() { break; }
                std::thread::sleep(Duration::from_secs(1));
                let now = started.elapsed().as_millis() as u64;
                let silent = now.saturating_sub(BEAT.load(Ordering::Acquire));
                match stuck_since {
                    None if silent >= 5_000 => {
                        stuck_since = Some(now - silent);
                        let mut foreground_pid = 0;
                        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut foreground_pid)); }
                        crate::log::warn(&format!("main thread unresponsive for {} s (aster pid {}, foreground pid {}){}",
                            silent / 1000, std::process::id(), foreground_pid, super::held_by()));
                    }
                    Some(since) if silent < 2_000 => {
                        crate::log::warn(&format!("main thread responsive again after {} s", now.saturating_sub(since) / 1000));
                        stuck_since = None;
                    }
                    _ => {}
                }
            }
        });
    }

    /// Labels of the views already followed. A label that disappears and comes back is a view
    /// recreated, and is followed again.
    static WATCHED: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);
    static FAILURES: std::sync::Mutex<super::Dedupe> = std::sync::Mutex::new(super::Dedupe::new());

    /// Follows every WebView2 view Aster has, the ones opened later included (checked each second).
    pub(crate) fn follow_views(app: &AppHandle) {
        let labels: Vec<(String, tauri::Webview)> = app.webviews().into_iter().collect();
        let mut watched = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
        let watched = watched.get_or_insert_with(Default::default);
        let gone: Vec<String> = watched.iter().filter(|label| !labels.iter().any(|(l, _)| l == *label)).cloned().collect();
        for label in gone { watched.remove(&label); super::note_view_gone(&label); }
        for (label, view) in labels {
            if watched.insert(label.clone()) {
                // Home's panel and the app views come and go all the time; only a view back
                // after the browser process fell is a recreation worth a line.
                if super::note_view_back(&label) && super::after_browser_exit(Instant::now()) {
                    crate::failure::warn(crate::failure::Code::WebviewRecreated, &format!("webview {label}: view created again"));
                }
                watch_processes(&view);
            }
        }
    }

    pub(crate) fn watch_processes(webview: &tauri::Webview) {
        use std::sync::Mutex;
        use webview2_com::ProcessFailedEventHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2ProcessFailedEventArgs2, COREWEBVIEW2_PROCESS_FAILED_KIND,
            COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
        };
        use windows::core::Interface;
        static RELOAD_WINDOW: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
        let label = webview.label().to_owned();
        let _ = webview.with_webview(move |view| unsafe {
            let Ok(core) = view.controller().CoreWebView2() else { return };
            let core_for_reload = core.clone();
            let handler = ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                let _ = args.ProcessFailedKind(&mut kind);
                let (mut reason, mut code) = (None, None);
                if let Ok(more) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                    let mut value = Default::default();
                    let mut exit = 0i32;
                    if more.Reason(&mut value).is_ok() { reason = Some(value.0); }
                    if more.ExitCode(&mut exit).is_ok() { code = Some(exit); }
                }
                let failure = super::Failed { kind: kind.0, reason, exit: code };
                if failure.code() == crate::failure::Code::WebviewBrowserExited { super::note_browser_exit(Instant::now()); }
                let first = FAILURES.lock().unwrap_or_else(|e| e.into_inner()).note(failure, Instant::now());
                if first {
                    let home = crate::home_timing::last_step();
                    crate::failure::warn(failure.code(), &super::failure_line(&label, failure, home.as_ref()));
                    // Near a Home transition the failure also goes on the Home timeline, so a flash or a
                    // black frame between two steps can be told apart from a process that fell.
                    if home.is_some_and(|(_, ago)| ago < super::HOME_NEAR) {
                        crate::home_timing::mark(&format!("webview-{}", failure.code().as_str().trim_start_matches("webview.")));
                    }
                }
                if label == "main"
                    && (kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                        || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED)
                {
                    let allow = if let Ok(mut guard) = RELOAD_WINDOW.lock() {
                        let (start, count) = guard.get_or_insert((Instant::now(), 0));
                        if start.elapsed() > Duration::from_secs(60) {
                            *start = Instant::now();
                            *count = 0;
                        }
                        *count += 1;
                        *count <= 4
                    } else {
                        false
                    };
                    if allow {
                        let res = core_for_reload.Reload();
                        crate::log::info(&format!("webview main: auto-reload after crash -> {res:?}"));
                    }
                }
                Ok(())
            }));
            let mut token = Default::default();
            let _ = core.add_ProcessFailed(&handler, &mut token);
        });
    }
}

/// One ProcessFailed report: COREWEBVIEW2_PROCESS_FAILED_KIND, and with the newer
/// interface COREWEBVIEW2_PROCESS_FAILED_REASON and the process exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Failed { kind: i32, reason: Option<i32>, exit: Option<i32> }

/// A Home step this close to a failure is put next to it on the Home timeline.
#[cfg_attr(not(windows), allow(dead_code))]
const HOME_NEAR: std::time::Duration = std::time::Duration::from_secs(10);
/// One failure of a process every view shares (browser, GPU) reaches each view: within this
/// time the same report from another view is counted, not written again.
const SAME_FAILURE: std::time::Duration = std::time::Duration::from_secs(3);

impl Failed {
    /// Microsoft's process-related events page: the browser process takes every view with it and
    /// they must be created again; a renderer that exited or hangs needs its page reloaded; the GPU
    /// process and the utility helpers are started again by WebView2 itself.
    fn code(self) -> crate::failure::Code {
        use crate::failure::Code;
        match self.kind {
            0 => Code::WebviewBrowserExited,
            1 => Code::WebviewRendererExited,
            2 => Code::WebviewRendererUnresponsive,
            3 => Code::WebviewFrameExited,
            6 => Code::WebviewGpuExited,
            _ => Code::WebviewHelperExited,
        }
    }

    /// What the failure means for what the player sees.
    fn effect(self) -> &'static str {
        match self.kind {
            0 => "every view is gone until it is created again",
            1 => "this page is blank until it is reloaded",
            2 => "this page is frozen, its renderer does not answer",
            3 => "a frame inside the page went blank",
            6 => "WebView2 restarts its GPU process by itself; at most a flash",
            _ => "WebView2 restarts the helper by itself; nothing to see",
        }
    }

    /// Reports from several views about one process: the browser and GPU processes are shared.
    fn shared(self) -> bool { !matches!(self.kind, 1..=3) }
}

fn reason_name(reason: i32) -> &'static str {
    match reason {
        0 => "unexpected",
        1 => "unresponsive",
        2 => "terminated",
        3 => "crashed",
        4 => "launch_failed",
        5 => "out_of_memory",
        6 => "profile_deleted",
        _ => "other",
    }
}

/// What was last written, so a shared failure reported by every view is one line.
struct Dedupe { last: Option<(Failed, std::time::Instant)> }

impl Dedupe {
    const fn new() -> Self { Self { last: None } }

    /// Whether this report must be written: false for the same shared failure from another view.
    fn note(&mut self, failure: Failed, now: std::time::Instant) -> bool {
        if self.last.is_some_and(|(last, at)| failure.shared() && last == failure
            && now.saturating_duration_since(at) < SAME_FAILURE) {
            return false;
        }
        self.last = Some((failure, now));
        true
    }
}

fn failure_line(label: &str, failure: Failed, home: Option<&(String, std::time::Duration)>) -> String {
    let reason = failure.reason.map_or("unknown", reason_name);
    let exit = failure.exit.map_or_else(|| "unknown".to_owned(), |code| format!("0x{:08x}", code as u32));
    let home = home.map_or_else(|| "none".to_owned(), |(step, ago)| format!("{step} {} ms before", ago.as_millis()));
    format!("webview {label}: WebView2 process failed, kind={} reason={reason} exit={exit}: {}; last Home step: {home}",
        failure.kind, failure.effect())
}

/// The command the page asked for that is running right now, so a main thread that stops answering can be
/// told apart from one that is only busy: the log line names what held it.
static RUNNING: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);

pub(crate) struct Running;

impl Running {
    pub(crate) fn start(command: &str) -> Self {
        *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = Some((command.to_owned(), std::time::Instant::now()));
        Self
    }
}

impl Drop for Running {
    fn drop(&mut self) { *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = None; }
}

/// « while it ran the command x for n s», or nothing when no command of the page is running.
#[cfg_attr(not(windows), allow(dead_code))]
fn held_by() -> String {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .filter(|(_, since)| since.elapsed() >= std::time::Duration::from_secs(1))
        .map(|(command, since)| format!(", while it ran the command {command} for {} s", since.elapsed().as_secs()))
        .unwrap_or_default()
}

static BROWSER_EXIT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
/// A view opened again this soon after the browser process exited is its recreation.
const RECREATION_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);

#[cfg_attr(not(windows), allow(dead_code))]
fn note_browser_exit(now: std::time::Instant) {
    *BROWSER_EXIT.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
}

#[cfg_attr(not(windows), allow(dead_code))]
fn after_browser_exit(now: std::time::Instant) -> bool {
    BROWSER_EXIT.lock().unwrap_or_else(|e| e.into_inner())
        .is_some_and(|at| now.saturating_duration_since(at) < RECREATION_WINDOW)
}

/// Views seen closed, so their return reads as a recreation rather than a first start.
static CLOSED_VIEWS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

#[cfg_attr(not(windows), allow(dead_code))]
fn note_view_gone(label: &str) {
    let mut closed = CLOSED_VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    if !closed.iter().any(|l| l == label) { closed.push(label.to_owned()); }
}

/// Whether this view had been seen closed before: it is a recreation.
#[cfg_attr(not(windows), allow(dead_code))]
fn note_view_back(label: &str) -> bool {
    let mut closed = CLOSED_VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    let before = closed.len();
    closed.retain(|l| l != label);
    closed.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::failure::Code;
    use std::time::{Duration, Instant};

    #[test]
    fn each_process_failure_has_its_own_code_and_effect() {
        let of = |kind| Failed { kind, reason: Some(3), exit: Some(-1) };
        assert_eq!(of(0).code(), Code::WebviewBrowserExited);
        assert_eq!(of(1).code(), Code::WebviewRendererExited);
        assert_eq!(of(2).code(), Code::WebviewRendererUnresponsive);
        assert_eq!(of(3).code(), Code::WebviewFrameExited);
        assert_eq!(of(6).code(), Code::WebviewGpuExited);
        assert_eq!(of(4).code(), Code::WebviewHelperExited);
        assert_eq!(of(9).code(), Code::WebviewHelperExited);
        assert!(of(6).effect().contains("by itself"));
        let line = failure_line("main", of(6), Some(&("panel-shown".into(), Duration::from_millis(240))));
        assert!(line.contains("kind=6 reason=crashed exit=0xffffffff") && line.contains("panel-shown 240 ms before"), "{line}");
        assert!(failure_line("main", Failed { kind: 1, reason: None, exit: None }, None).contains("reason=unknown exit=unknown"));
    }

    #[test]
    fn a_shared_failure_reported_by_every_view_is_written_once() {
        let mut seen = Dedupe::new();
        let now = Instant::now();
        let gpu = Failed { kind: 6, reason: Some(3), exit: Some(5) };
        assert!(seen.note(gpu, now));
        assert!(!seen.note(gpu, now + Duration::from_millis(40)));
        assert!(!seen.note(gpu, now + Duration::from_secs(1)));
        // Later, it is a new failure.
        assert!(seen.note(gpu, now + Duration::from_secs(5)));
        // A renderer belongs to one view: two renderers exiting together are both written.
        let page = Failed { kind: 1, reason: Some(3), exit: Some(5) };
        assert!(seen.note(page, now + Duration::from_secs(6)));
        assert!(seen.note(page, now + Duration::from_secs(6)));
    }

    #[test]
    fn a_view_closed_and_opened_again_is_a_recreation() {
        assert!(!note_view_back("test-view"));
        note_view_gone("test-view");
        assert!(note_view_back("test-view"));
        assert!(!note_view_back("test-view"));
        let now = Instant::now();
        note_browser_exit(now);
        assert!(after_browser_exit(now + Duration::from_secs(5)));
        assert!(!after_browser_exit(now + RECREATION_WINDOW));
    }
}

/// E88: Spotify's player (librespot) reported its trouble only through the `log` crate, and nobody listened:
/// when it gave up, aster.log said nothing. Its warnings and errors (and those of the audio output under it)
/// now go to aster.log, at most 30 lines a minute.
struct LibraryLog;

impl ::log::Log for LibraryLog {
    fn enabled(&self, metadata: &::log::Metadata) -> bool {
        metadata.level() <= ::log::Level::Warn
            && ["librespot", "rodio", "cpal"].iter().any(|name| metadata.target().starts_with(name))
    }

    fn log(&self, record: &::log::Record) {
        use std::sync::Mutex;
        use std::time::{Duration, Instant};
        static WINDOW: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
        if !self.enabled(record.metadata()) { return; }
        {
            let mut window = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
            let (start, count) = window.get_or_insert((Instant::now(), 0));
            if start.elapsed() > Duration::from_secs(60) { *start = Instant::now(); *count = 0; }
            *count += 1;
            if *count > 30 { return; }
        }
        let level = if record.level() == ::log::Level::Error { "ERROR" } else { "WARN" };
        let text: String = record.args().to_string().chars().take(400).collect();
        // Never a credential in the log.
        let lower = text.to_ascii_lowercase();
        if ["token", "authorization", "bearer", "password", "credential"].iter().any(|word| lower.contains(word)) {
            crate::log::write(level, &format!("{}: (message withheld: it mentions credentials)", record.target()));
            return;
        }
        crate::log::write(level, &format!("{}: {}", record.target(), crate::log::emulation_line(&spelled_for_the_log(&text))));
    }

    fn flush(&self) {}
}

/// Spotify's player says «error audio key 0 1» and «Unable to load key (…); refusal code Some((0, 1))». The log
/// cuts a line at the word «key» followed by a space, as it would a secret, so the one thing worth reading (the
/// code of the refusal) never reached it (the UK player's report, 23 Dec). These lines carry codes, not keys.
fn spelled_for_the_log(text: &str) -> String {
    text.replace("audio key ", "audiokey ").replace("load key ", "load key, ")
}

#[test]
fn spotifys_refusal_code_reaches_the_log() {
    for said in ["error audio key 0 1", "Unable to load key (try after a 500 ms pause): Service unavailable; refusal code Some((0, 1))",
        "Unable to load key for about a minute and a half; the track is skipped"] {
        let logged = crate::log::emulation_line(&spelled_for_the_log(said));
        assert!(!logged.contains("[redacted]"), "{logged}");
    }
    assert!(crate::log::emulation_line(&spelled_for_the_log("error audio key 0 1")).ends_with("0 1"));
}

static LIBRARY_LOG: LibraryLog = LibraryLog;

fn listen_to_libraries() {
    if ::log::set_logger(&LIBRARY_LOG).is_ok() { ::log::set_max_level(::log::LevelFilter::Warn); }
}

#[cfg(windows)]
pub(crate) fn install(app: &tauri::AppHandle) {
    listen_to_libraries();
    native::install(app);
}

#[cfg(not(windows))]
pub(crate) fn install(_app: &tauri::AppHandle) { listen_to_libraries(); }
