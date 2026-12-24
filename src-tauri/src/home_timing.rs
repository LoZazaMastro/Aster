//! Item 52: one log line per step of the Home opening over a game and closing again, under the tag
//! [home.timing], each with the high-resolution counter (QueryPerformanceCounter, the clock ETW and
//! PresentMon traces use) and wall time in microseconds. A trace taken on the player's PC can be lined
//! up with these lines, and the log alone shows which step a black frame or a gap falls between.
//! Only Home transitions write here, never the frame loop.

use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The last step written, so a WebView2 failure can say how far it fell from a Home transition.
static LAST: Mutex<Option<(String, Instant)>> = Mutex::new(None);

/// The last Home step and how long ago it was written.
pub(crate) fn last_step() -> Option<(String, Duration)> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(step, at)| (step.clone(), at.elapsed()))
}

fn counter() -> (i64, i64) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
        let (mut now, mut frequency) = (0i64, 0i64);
        QueryPerformanceCounter(&mut now);
        QueryPerformanceFrequency(&mut frequency);
        (now, frequency)
    }
    #[cfg(not(windows))]
    (0, 0)
}

fn line(step: &str, qpc: i64, frequency: i64, epoch_us: u128) -> String {
    format!("[home.timing] {step} qpc={qpc} qpf={frequency} epoch_us={epoch_us}")
}

/// Records `step` (a short fixed name such as "panel-shown") with the current time.
pub(crate) fn mark(step: &str) {
    let (qpc, frequency) = counter();
    let epoch_us = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_micros());
    crate::log::info(&line(step, qpc, frequency, epoch_us));
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((step.to_owned(), Instant::now()));
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_line_carries_the_tag_and_both_clocks() {
        let text = super::line("panel-shown", 42, 10_000_000, 7);
        assert!(text.starts_with("[home.timing] panel-shown "));
        assert!(text.contains("qpc=42") && text.contains("qpf=10000000") && text.contains("epoch_us=7"));
    }
}
