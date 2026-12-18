use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static TRACE: OnceLock<Mutex<Trace>> = OnceLock::new();

struct Trace {
    entered: Instant,
    process_age_ms: u64,
    seen: HashSet<&'static str>,
    pending: Vec<(&'static str, u64)>,
    logging: bool,
}

pub(crate) fn begin() {
    let trace = Trace {
        entered: Instant::now(),
        process_age_ms: process_age_ms().unwrap_or_default(),
        seen: HashSet::new(),
        pending: Vec::new(),
        logging: false,
    };
    let _ = TRACE.set(Mutex::new(trace));
    mark("enter");
}

pub(crate) fn mark(phase: &'static str) {
    record(phase, phase);
}

pub(crate) fn cached_library(hit: bool) {
    record("cached-library", if hit { "cached-library-hit" } else { "cached-library-miss" });
}

fn record(key: &'static str, phase: &'static str) {
    let Some(trace) = TRACE.get() else { return };
    let Ok(mut trace) = trace.lock() else { return };
    if !trace.seen.insert(key) { return; }
    #[cfg(windows)]
    crate::shell_ready::progress(phase);
    let elapsed = trace.process_age_ms.saturating_add(trace.entered.elapsed().as_millis() as u64);
    if trace.logging {
        write(phase, elapsed);
    } else {
        trace.pending.push((phase, elapsed));
    }
}

pub(crate) fn log_ready() {
    let Some(trace) = TRACE.get() else { return };
    let Ok(mut trace) = trace.lock() else { return };
    for (phase, elapsed) in trace.pending.drain(..) {
        write(phase, elapsed);
    }
    trace.logging = true;
}

fn write(phase: &str, elapsed: u64) {
    crate::log::info(&format!("startup native {phase} elapsed_ms={elapsed}"));
}

#[cfg(windows)]
fn process_age_ms() -> Option<u64> {
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    // FILETIME is in 100 ns ticks since 1601, whereas SystemTime uses the Unix epoch.
    const WINDOWS_TO_UNIX_MS: u64 = 11_644_473_600_000;
    let mut created = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let mut exited = created;
    let mut kernel = created;
    let mut user = created;
    let result = unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) };
    if result == 0 { return None; }
    let created_ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    let created_ms = (created_ticks / 10_000).checked_sub(WINDOWS_TO_UNIX_MS)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
    now.checked_sub(created_ms)
}

#[cfg(not(windows))]
fn process_age_ms() -> Option<u64> { None }
