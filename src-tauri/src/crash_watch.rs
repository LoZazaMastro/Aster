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
        if let Some(main) = app.get_webview("main") { watch_processes(&main); }
        let app = app.clone();
        let _ = std::thread::Builder::new().name("main-thread-watch".into()).spawn(move || {
            let mut stuck_since: Option<u64> = None;
            loop {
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
                        crate::log::warn(&format!("main thread unresponsive for {} s (aster pid {}, foreground pid {})",
                            silent / 1000, std::process::id(), foreground_pid));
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
                let mut detail = String::new();
                if let Ok(more) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                    let mut reason = Default::default();
                    let mut code = 0i32;
                    let _ = more.Reason(&mut reason);
                    let _ = more.ExitCode(&mut code);
                    detail = format!(" reason={} exit=0x{:08x}", reason.0, code as u32);
                }
                crate::log::warn(&format!("webview {label}: a WebView2 process failed, kind={}{detail}", kind.0));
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
        crate::log::write(level, &format!("{}: {}", record.target(), crate::log::emulation_line(&text)));
    }

    fn flush(&self) {}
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
