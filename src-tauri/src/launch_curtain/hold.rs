//! The launch surface may lose focus to the very game it is waiting for.
//! Read only Back and Escape while this specific launch owns the cover.
//! The input is observed, never redirected or sent to the foreground program.
use super::{ACTIVE, PREPARING, Timing};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tauri::ipc::Channel;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};

const HOLD: Duration = Duration::from_secs(2);
static WATCH: AtomicU64 = AtomicU64::new(0);
static BACK: AtomicU64 = AtomicU64::new(0);

// SDL runs independently of the focused WebView. A release must split two
// presses even if they both arrive between ticks of the launch timer.
#[derive(Default)]
pub(crate) struct BackSample {
    pad: Option<u32>,
    sequence: u32,
    setup_press: bool,
}

impl BackSample {
    pub(crate) fn update(&mut self, read: impl FnOnce() -> Option<u32>) {
        let ticket = WATCH.load(Ordering::Acquire);
        if ticket == 0 {
            if self.pad.take().is_some() { BACK.store(0, Ordering::Release); }
            return;
        }
        let now = crate::guide::uptime_ms() as u32;
        let stamp = self.sample(read(), now, || setup_owns_back(ticket));
        BACK.store(stamp, Ordering::Release);
    }

    fn sample(&mut self, pad: Option<u32>, now: u32, owns_back: impl FnOnce() -> bool) -> u64 {
        if self.pad != pad {
            self.sequence = self.sequence.wrapping_add(1).max(1);
            self.pad = pad;
            // SDL samples Back before the controller sends Escape. The page can
            // close before the hold timer wakes, so keep its press until release.
            self.setup_press = pad.is_some() && owns_back();
        }
        if self.setup_press || pad.is_none() { return 0; }
        (u64::from(self.sequence) << 32) | u64::from(now)
    }
}

fn setup_owns_back(ticket: u64) -> bool {
    use crate::app_controller::Scope;
    let front = unsafe { super::GetForegroundWindow() };
    let current = || ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .filter(|r| r.serial == ticket && r.cover && !r.revealed)
        .and_then(|r| r.configuration).filter(|c| c.handle == front as isize);
    let Some(setup) = current() else { return false; };
    // The controller checks the launch window, process birth and input access.
    // Elevated pages without active assistance still need the hold gesture.
    super::configuration_navigation_window(front)
        && matches!(Scope::configuration(front), Scope::LaunchConfiguration | Scope::AssistedSetup)
        && current() == Some(setup) && unsafe { super::GetForegroundWindow() } == front
}

fn fresh(stamp: u64, now: u32) -> Option<u32> {
    (stamp != 0 && now.wrapping_sub(stamp as u32) < 120).then_some((stamp >> 32) as u32)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Source { Esc, Pad(u32) }

#[derive(Default)]
struct Timer {
    held: Option<(Source, Instant)>,
    released: Option<(Instant, Duration)>,
}

// The critically damped return is also the clock. Keep in sync with
// hideResidual() in LaunchScene.tsx. At 10% remaining, a new hold needs 1.8 s.
fn residual(elapsed: Duration, since_release: Duration) -> Duration {
    if since_release >= Duration::from_millis(320) { return Duration::ZERO; }
    let t = since_release.as_secs_f64() * 26.0;
    elapsed.min(HOLD).mul_f64((1.0 + t) * (-t).exp())
}
impl Timer {
    fn tick(&mut self, now: Instant, esc: bool, pad: Option<u32>) -> Option<&'static str> {
        if let Some((device, start)) = self.held {
            let down = match device { Source::Esc => esc, Source::Pad(key) => pad == Some(key) };
            if down {
                return (now.saturating_duration_since(start) >= HOLD).then_some("dismiss");
            }
        }
        let previous = self.held.take();
        if let Some(device) = pad.map(Source::Pad).or_else(|| esc.then_some(Source::Esc)) {
            let credit = self.released.take().map_or(Duration::ZERO, |(at, elapsed)|
                residual(elapsed, now.saturating_duration_since(at)));
            self.held = Some((device, now - credit));
            Some(if device == Source::Esc { "keys" } else { "pad" })
        } else {
            if let Some((_, start)) = previous {
                self.released = Some((now, now.saturating_duration_since(start)));
                Some("reset")
            } else { None }
        }
    }
}

// Use the same lock order as begin(), and keep the ticket across cloud sync.
// Another press of Play, even for this same title, supersedes this one.
fn visible(ticket: u64, dismiss: bool) -> bool {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let mut pending = PREPARING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = pending.as_mut() {
        if p.serial != ticket || p.dismissed { return false; }
        if dismiss { p.dismissed = true; }
        return true;
    }
    let Some(r) = active.as_mut().filter(|r| r.serial == ticket && r.cover && !r.revealed) else { return false; };
    if dismiss { r.cover = false; }
    true
}

impl Timing {
    pub(crate) fn watch_hold(&self, channel: Channel<(String, u64)>) {
        let ticket = self.0;
        {
            let preparing = PREPARING.lock().unwrap_or_else(|e| e.into_inner());
            if !preparing.as_ref().is_some_and(|p| p.serial == ticket && !p.dismissed) { return; }
            WATCH.store(ticket, Ordering::Release);
        }
        tauri::async_runtime::spawn(async move {
            let mut timer = Timer::default();
            let mut wait_for_release = false;
            while WATCH.load(Ordering::Acquire) == ticket && visible(ticket, false) {
                let esc = unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE)) } < 0;
                let pad = fresh(BACK.load(Ordering::Acquire), crate::guide::uptime_ms() as u32);
                // Back belongs to the panel until the physical key is released. A held
                // press used to leave Window Management must never dismiss the game.
                wait_for_release = crate::guide::presented() || wait_for_release && (esc || pad.is_some());
                let signal = if wait_for_release {
                    let reset = timer.held.is_some();
                    timer = Timer::default();
                    reset.then_some("reset")
                } else {
                    timer.tick(Instant::now(), esc, pad)
                };
                if let Some(signal) = signal {
                    if signal == "dismiss" && !visible(ticket, true) { break; }
                    let credit = timer.held.map_or(0, |(_, start)| start.elapsed().as_millis() as u64);
                    if channel.send((signal.to_owned(), credit)).is_err() || signal == "dismiss" { break; }
                }
                tokio::time::sleep(Duration::from_millis(12)).await;
            }
            let _ = WATCH.compare_exchange(ticket, 0, Ordering::AcqRel, Ordering::Acquire);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closing_a_setup_never_transfers_its_back_press_to_the_cover() {
        let start = Instant::now();
        let mut sample = BackSample::default();
        let mut timer = Timer::default();
        assert_eq!(sample.sample(None, 0, || panic!("idle")), 0);
        assert_eq!(sample.sample(Some(7), 1, || true), 0);
        for ms in [12, 120, 2001, 4000] {
            let pad = fresh(sample.sample(Some(7), ms, || panic!("already routed")), ms);
            assert_eq!(pad, None);
            assert_eq!(timer.tick(start + Duration::from_millis(ms.into()), false, pad), None);
        }
        assert_eq!(sample.sample(None, 4012, || panic!("release")), 0);
        let press = fresh(sample.sample(Some(7), 4024, || false), 4024);
        assert_eq!(timer.tick(start + HOLD * 3, false, press), Some("pad"));
        let held = fresh(sample.sample(Some(7), 6024, || panic!("held")), 6024);
        assert_eq!(timer.tick(start + HOLD * 4, false, held), Some("dismiss"));
    }

    #[test]
    fn a_setup_press_leaves_keyboard_escape_and_another_pad_independent() {
        let mut sample = BackSample::default();
        let start = Instant::now();
        let mut timer = Timer::default();
        let pad = fresh(sample.sample(Some(4), 10, || true), 10);
        assert_eq!(timer.tick(start, true, pad), Some("keys"));
        let pad = fresh(sample.sample(Some(4), 2010, || panic!("held")), 2010);
        assert_eq!(timer.tick(start + HOLD, true, pad), Some("dismiss"));
        assert!(fresh(sample.sample(Some(5), 2020, || false), 2020).is_some());
    }

    #[test]
    fn a_fully_retracted_hold_restarts_from_zero() {
        let start = Instant::now();
        for src in [None, Some(1)] {
            let mut timer = Timer::default();
            for ms in [0, 100, 550, 1700] {
                assert!(timer.tick(start + Duration::from_millis(ms), src.is_none(), src).is_some());
                assert_eq!(timer.tick(start + Duration::from_millis(ms+25), false, None), Some("reset"));
            }
            let t = start + Duration::from_secs(4);
            assert_eq!(timer.tick(t, false, None), None);
            assert!(timer.tick(t, src.is_none(), src).is_some());
            assert_eq!(timer.tick(t + HOLD - Duration::from_millis(1), src.is_none(), src), None);
            assert_eq!(timer.tick(t + HOLD, src.is_none(), src), Some("dismiss"));
        }
    }
    #[test]
    fn pressing_again_reuses_only_the_visible_arc() {
        let start = Instant::now();
        for pause in [1, 16, 65, 110, 150, 210, 319, 320, 900] {
            let press = Duration::from_millis(1200);
            let delay = Duration::from_millis(pause);
            let credit = residual(press, delay);
            if pause == 65 { assert!((595..=597).contains(&credit.as_millis())); }
            if pause >= 320 { assert!(credit.is_zero()); }
            let mut timer = Timer::default();
            assert_eq!(timer.tick(start, true, None), Some("keys"));
            assert_eq!(timer.tick(start + press, false, None), Some("reset"));
            let resumed = start + press + delay;
            assert_eq!(timer.tick(resumed, false, Some(7)), Some("pad"));
            let due = resumed + HOLD - credit;
            assert_eq!(timer.tick(due - Duration::from_millis(1), false, Some(7)), None);
            assert_eq!(timer.tick(due, false, Some(7)), Some("dismiss"));
        }
    }
    #[test]
    fn changing_pad_or_switching_to_escape_starts_from_zero() {
        let t = Instant::now();
        let mut timer = Timer::default();
        assert_eq!(timer.tick(t, false, Some(1)), Some("pad"));
        assert_eq!(timer.tick(t + HOLD, false, Some(3)), Some("pad"));
        assert_eq!(timer.tick(t + HOLD * 2, true, None), Some("keys"));
        assert_eq!(timer.tick(t + HOLD * 3, true, None), Some("dismiss"));
    }
    #[test]
    fn idle_and_stale_sdl_samples_cannot_finish_a_hold() {
        assert_eq!(fresh(0, 50), None);
        let sample = (4u64 << 32) | u64::from(u32::MAX - 10);
        assert_eq!(fresh(sample, 5), Some(4));
        assert_eq!(fresh(sample, 109), None);
        let mut timer = Timer::default();
        assert_eq!(timer.tick(Instant::now(), false, None), None);
        assert_eq!(timer.tick(Instant::now() + HOLD * 50, false, None), None);
    }
}
