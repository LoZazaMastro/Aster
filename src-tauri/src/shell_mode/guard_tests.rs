//! A made-up session on a made-up clock: every failure is a script, every run repeats exactly.
use super::*;
use std::collections::VecDeque;
use std::path::Path;

fn s(seconds: u64) -> Duration { Duration::from_secs(seconds) }
fn ms(millis: u64) -> Duration { Duration::from_millis(millis) }
const TICK: Duration = Duration::from_millis(250);

/// How one start of Aster behaves, in time since that start.
#[derive(Clone, Copy, Default)]
struct Script {
    /// A startup step this often, `steps` times.
    step_every: Option<Duration>,
    steps: u32,
    window: Option<Duration>,
    ui: Option<Duration>,
    exit: Option<(Duration, bool)>,
    /// Aster opens the Windows desktop itself (it could not go fullscreen).
    opens_desktop: Option<Duration>,
    /// Ignores a request for Desktop Mode.
    deaf: bool,
    unkillable: bool,
}

fn healthy() -> Script { Script { step_every: Some(ms(200)), steps: 8, window: Some(ms(700)), ui: Some(s(2)), ..Script::default() } }
fn crash_at(at: Duration) -> Script { Script { exit: Some((at, false)), ..Script::default() } }
fn hang() -> Script { Script { step_every: Some(ms(200)), steps: 3, ..Script::default() } }
fn black() -> Script { Script { ui: None, deaf: true, ..healthy() } }

#[derive(Default)]
struct Sim {
    now: Duration,
    scripts: VecDeque<Script>,
    /// The Aster started last: its script, when it started, how it ended.
    run: Option<(Script, Duration, Option<bool>)>,
    desktop: bool,
    desktop_at: Option<Duration>,
    /// Explorer fails to come up this many times.
    broken_opens: u32,
    chord: Vec<(Duration, Duration)>,
    /// Nobody can be looking: no display, or the session is not the interactive one.
    dark: Vec<(Duration, Duration)>,
    ending_at: Option<Duration>,
    /// The PC sleeps at .0 for .1.
    sleep: Option<(Duration, Duration)>,
    log: Vec<(Duration, Do)>,
}

impl Sim {
    fn with(scripts: impl IntoIterator<Item = Script>) -> Self { Self { scripts: scripts.into_iter().collect(), ..Self::default() } }
    fn did(&self) -> Vec<Do> { self.log.iter().map(|(_, what)| *what).collect() }
    fn at(&self, what: Do) -> Duration { self.log.iter().find(|(_, did)| *did == what).unwrap_or_else(|| panic!("{what:?} never happened: {:?}", self.log)).0 }
    fn starts(&self) -> usize { self.log.iter().filter(|(_, what)| *what == Do::Start).count() }
    fn aster_running(&self) -> bool { matches!(self.run, Some((_, _, None))) }
    fn ending(&self) -> bool { self.ending_at.is_some_and(|at| self.now >= at) }
}

impl Host for Sim {
    fn seen(&mut self) -> Seen {
        let now = self.now;
        let within = |spans: &[(Duration, Duration)]| spans.iter().any(|(from, to)| *from <= now && now < *to);
        let (mut child, mut signals) = (Child::None, Signals::default());
        if let Some((script, started, ended)) = &mut self.run {
            let age = now - *started;
            if ended.is_none() {
                if let Some((at, clean)) = script.exit { if age >= at { *ended = Some(clean); } }
                if script.opens_desktop.is_some_and(|at| age >= at) { self.desktop = true; }
            }
            signals = Signals {
                progress: script.step_every.map_or(0, |every| ((age.as_millis() / every.as_millis()) as u32).min(script.steps)),
                window: script.window.is_some_and(|at| age >= at),
                ui: script.ui.is_some_and(|at| age >= at),
            };
            child = ended.map_or(Child::Running, |clean| Child::Exited { clean });
        }
        Seen { now, child, signals, desktop_open: self.desktop, desktop_handoff: false, chord: within(&self.chord), chord_confirmed: false,
            watchable: !within(&self.dark), ending: self.ending() }
    }

    fn act(&mut self, what: Do) {
        if !matches!(what, Do::Wait | Do::Rest) { self.log.push((self.now, what)); }
        assert!(!self.ending() || what == Do::Wait, "{what:?} while Windows was ending the session");
        match what {
            Do::Start => {
                assert!(!self.desktop, "Aster started over an open desktop");
                assert!(!self.aster_running(), "a second Aster was started");
                assert!(self.starts() <= LIMITS.max_starts as usize, "too many starts: {:?}", self.log);
                self.run = Some((self.scripts.pop_front().unwrap_or_else(healthy), self.now, None));
            }
            Do::AskDesktop => if let Some((script, _, None)) = self.run { if !script.deaf { self.desktop_at = Some(self.now + s(1)); } },
            Do::EndAster => if let Some((script, _, ended)) = &mut self.run { if ended.is_none() && !script.unkillable { *ended = Some(false); } },
            Do::OpenDesktop(_) => {
                assert!(!self.desktop, "Explorer was started over an open desktop");
                if self.broken_opens > 0 { self.broken_opens -= 1; } else { self.desktop_at = Some(self.now + s(2)); }
            }
            Do::Wait | Do::Rest | Do::Exit => {}
        }
    }

    fn pause(&mut self) {
        self.now += TICK;
        if let Some((at, long)) = self.sleep { if self.now >= at { self.now += long; self.sleep = None; } }
        if self.desktop_at.is_some_and(|at| at <= self.now) { (self.desktop, self.desktop_at) = (true, None); }
    }
}

fn ledger_path(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("aster-shell-guard-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(name);
    let _ = std::fs::remove_file(&path);
    path
}

fn fresh(name: &str) -> Guard { Guard::new(LIMITS, Ledger::at(ledger_path(name)), "build-1", false, true) }
/// A later sign-in on the same PC: the same ledger, kept.
fn sign_in(path: &Path, exe: &str) -> Guard { Guard::new(LIMITS, Ledger::at(path), exe, false, true) }

fn play(sim: &mut Sim, guard: &mut Guard, long: Duration) {
    let end = sim.now + long;
    drive(guard, sim, |seen, _| seen.now >= end);
}

#[test]
fn a_good_start_is_left_alone_and_closing_aster_opens_the_desktop() {
    let (mut sim, mut guard) = (Sim::with([Script { exit: Some((s(3600), true)), ..healthy() }]), fresh("good"));
    play(&mut sim, &mut guard, s(3000));
    assert_eq!(sim.did(), [Do::Start]);
    assert_eq!(guard.ledger.load(), Record { pending: false, failed: 0, exe: "build-1".into() });
    play(&mut sim, &mut guard, s(700));
    assert_eq!(sim.did(), [Do::Start, Do::OpenDesktop(Why::Closed)]);
    assert!(sim.desktop);
}

#[test]
fn a_crash_before_the_window_is_retried_once_then_the_desktop_opens() {
    let (mut sim, mut guard) = (Sim::with([crash_at(ms(400)), crash_at(ms(400)), healthy()]), fresh("crash"));
    play(&mut sim, &mut guard, s(60));
    assert_eq!(sim.did(), [Do::Start, Do::Start, Do::OpenDesktop(Why::Crashed)]);
    assert!(sim.at(Do::OpenDesktop(Why::Crashed)) < s(2));
    assert!(sim.desktop && !sim.aster_running());
    assert_eq!(guard.ledger.failed(), 1);
}

#[test]
fn an_aster_missing_or_broken_by_an_update_cannot_loop() {
    // The start itself fails, at once, every time.
    let (mut sim, mut guard) = (Sim::with([crash_at(Duration::ZERO); 5]), fresh("missing"));
    play(&mut sim, &mut guard, s(600));
    assert_eq!(sim.did(), [Do::Start, Do::Start, Do::OpenDesktop(Why::Crashed)]);
    assert!(sim.desktop);
}

#[test]
fn a_start_stuck_before_the_window_ends_in_the_desktop_without_a_second_try() {
    let (mut sim, mut guard) = (Sim::with([hang(), healthy()]), fresh("stuck"));
    play(&mut sim, &mut guard, s(600));
    assert_eq!(sim.did(), [Do::Start, Do::EndAster, Do::OpenDesktop(Why::Stalled)]);
    // 3 steps in 0.6 s, then 30 s of nothing.
    assert!((s(30)..s(32)).contains(&sim.at(Do::EndAster)), "{:?}", sim.at(Do::EndAster));
    assert!(sim.desktop && !sim.aster_running());
    assert_eq!(guard.ledger.failed(), 1);
}

#[test]
fn a_window_that_stays_black_ends_in_the_desktop() {
    let (mut sim, mut guard) = (Sim::with([black(), healthy()]), fresh("black"));
    play(&mut sim, &mut guard, s(600));
    assert_eq!(sim.did(), [Do::Start, Do::EndAster, Do::OpenDesktop(Why::Black)]);
    // The last step comes at 1.6 s, then the page has its full budget.
    assert!((LIMITS.ui + s(1)..LIMITS.ui + s(3)).contains(&sim.at(Do::EndAster)), "{:?}", sim.at(Do::EndAster));
    assert!(sim.desktop);
}

#[test]
fn a_black_window_that_cannot_be_ended_still_gets_a_desktop() {
    let (mut sim, mut guard) = (Sim::with([Script { unkillable: true, ..black() }]), fresh("unkillable"));
    play(&mut sim, &mut guard, s(600));
    assert_eq!(sim.did(), [Do::Start, Do::EndAster, Do::OpenDesktop(Why::Black)]);
    assert_eq!(sim.at(Do::OpenDesktop(Why::Black)) - sim.at(Do::EndAster), LIMITS.end);
    assert!(sim.desktop);
}

#[test]
fn a_slow_start_that_keeps_advancing_is_never_taken_for_a_hang() {
    // On a slow PC, distinct milestones can legitimately extend startup well beyond two minutes.
    let slow = Script { step_every: Some(s(25)), steps: 15, window: Some(s(240)), ui: Some(s(330)), ..Script::default() };
    let (mut sim, mut guard) = (Sim::with([slow]), fresh("slow"));
    play(&mut sim, &mut guard, s(900));
    assert_eq!(sim.did(), [Do::Start]);
    assert!(sim.aster_running() && !sim.desktop);
    assert_eq!(guard.ledger.failed(), 0);
}

#[test]
fn a_finite_report_cannot_keep_the_watchdog_waiting_after_progress_stops() {
    let mut signals = Signals::default();
    signals.feed(&[b'P'; 64]);
    assert_eq!(signals.progress, 32);
    let noisy = Script { step_every: Some(s(1)), steps: 32, window: Some(s(5)), ..Script::default() };
    let (mut sim, mut guard) = (Sim::with([noisy]), fresh("noisy"));
    play(&mut sim, &mut guard, s(300));
    assert_eq!(sim.at(Do::EndAster), s(32) + LIMITS.ui);
    assert_eq!(sim.did(), [Do::Start, Do::EndAster, Do::OpenDesktop(Why::Black)]);
}

#[test]
fn time_does_not_run_while_nobody_can_be_looking() {
    // A streaming PC with no display until a client connects 20 minutes later: Aster shows nothing
    // until then, and is ready 5 s after.
    let headless = Script { step_every: Some(ms(200)), steps: 5, window: Some(s(1202)), ui: Some(s(1205)), ..Script::default() };
    let (mut sim, mut guard) = (Sim { dark: vec![(Duration::ZERO, s(1200))], ..Sim::with([headless]) }, fresh("headless"));
    play(&mut sim, &mut guard, s(1500));
    assert_eq!(sim.did(), [Do::Start]);
    // The same black window gets only the full visible-page budget after a display appears.
    let (mut sim, mut guard) = (Sim { dark: vec![(Duration::ZERO, s(1200))], ..Sim::with([black()]) }, fresh("headless-black"));
    play(&mut sim, &mut guard, s(1500));
    assert!((s(1199) + LIMITS.ui..s(1202) + LIMITS.ui).contains(&sim.at(Do::EndAster)),
        "{:?}", sim.at(Do::EndAster));
}

#[test]
fn a_pc_that_sleeps_during_the_start_does_not_look_hung() {
    let slow = Script { step_every: Some(s(10)), steps: 2, window: Some(s(22)), ui: Some(s(8 * 3600 + 40)), ..Script::default() };
    let (mut sim, mut guard) = (Sim { sleep: Some((s(25), s(8 * 3600))), ..Sim::with([slow]) }, fresh("sleep"));
    play(&mut sim, &mut guard, s(9 * 3600));
    assert_eq!(sim.did(), [Do::Start]);
}

#[test]
fn sign_ins_that_keep_failing_stop_trying_until_aster_works_or_is_updated() {
    let path = ledger_path("repeat");
    for failed in 1..=2 {
        let (mut sim, mut guard) = (Sim::with([hang()]), sign_in(&path, "build-1"));
        play(&mut sim, &mut guard, s(120));
        assert_eq!(sim.did(), [Do::Start, Do::EndAster, Do::OpenDesktop(Why::Stalled)]);
        assert_eq!(guard.ledger.failed(), failed);
    }
    // Third and fourth sign-in: straight to the desktop, Aster is not even started.
    for _ in 0..2 {
        let (mut sim, mut guard) = (Sim::with([hang()]), sign_in(&path, "build-1"));
        play(&mut sim, &mut guard, s(120));
        assert_eq!(sim.did(), [Do::OpenDesktop(Why::RepeatedFailures)]);
        assert!(sim.at(Do::OpenDesktop(Why::RepeatedFailures)).is_zero() && sim.desktop);
    }
    // Aster, opened from the desktop, works: the next sign-in is Gaming Mode again.
    Ledger::at(&path).healthy();
    let (mut sim, mut guard) = (Sim::default(), sign_in(&path, "build-1"));
    play(&mut sim, &mut guard, s(120));
    assert_eq!(sim.did(), [Do::Start]);

    // An update is a new chance too, without anyone opening Aster.
    let path = ledger_path("repeat-update");
    for _ in 0..3 { play(&mut Sim::with([hang()]), &mut sign_in(&path, "build-1"), s(120)); }
    assert_eq!(Ledger::at(&path).failed(), 2);
    let (mut sim, mut guard) = (Sim::default(), sign_in(&path, "build-2"));
    play(&mut sim, &mut guard, s(120));
    assert_eq!(sim.did(), [Do::Start]);
    assert_eq!(guard.ledger.failed(), 0);
}

#[test]
fn a_pc_switched_off_on_a_stuck_screen_counts_as_a_failed_sign_in() {
    let path = ledger_path("power");
    for _ in 0..2 {
        // The launcher is gone 10 s into a start that shows nothing: nobody records how it went.
        let (mut sim, mut guard) = (Sim::with([hang()]), sign_in(&path, "build-1"));
        play(&mut sim, &mut guard, s(10));
        assert_eq!(sim.did(), [Do::Start]);
    }
    let (mut sim, mut guard) = (Sim::default(), sign_in(&path, "build-1"));
    play(&mut sim, &mut guard, s(10));
    assert_eq!(sim.did(), [Do::OpenDesktop(Why::RepeatedFailures)]);
}

#[test]
fn a_damaged_or_unwritable_ledger_never_blocks_a_sign_in() {
    for (name, content) in [("damaged-1", "garbage"), ("damaged-2", ""), ("damaged-3", "1 1"), ("damaged-4", "1 x 9 build-1"),
        ("damaged-5", "2 0 9 build-1"), ("damaged-6", "1 0 99999999999999999999 build-1")] {
        let path = ledger_path(name);
        std::fs::write(&path, content).unwrap();
        let (mut sim, mut guard) = (Sim::default(), sign_in(&path, "build-1"));
        play(&mut sim, &mut guard, s(30));
        assert_eq!(sim.did(), [Do::Start], "{name}");
    }
    // A folder that does not exist: nothing can be written, Gaming Mode still starts and still recovers.
    let nowhere = ledger_path("gone").join("missing").join("ledger");
    let (mut sim, mut guard) = (Sim::with([hang()]), sign_in(&nowhere, "build-1"));
    play(&mut sim, &mut guard, s(120));
    assert_eq!(sim.did(), [Do::Start, Do::EndAster, Do::OpenDesktop(Why::Stalled)]);
    // A build path with spaces is kept whole.
    let path = ledger_path("spaces");
    play(&mut Sim::with([hang()]), &mut sign_in(&path, "C:\\Program Files\\Aster 1 2"), s(120));
    assert_eq!(Ledger::at(&path).load(), Record { pending: false, failed: 1, exe: "C:\\Program Files\\Aster 1 2".into() });
}

#[test]
fn esc_or_shift_at_sign_in_opens_the_desktop_and_is_not_a_failure() {
    let path = ledger_path("emergency");
    let (mut sim, mut guard) = (Sim::default(), Guard::new(LIMITS, Ledger::at(&path), "build-1", true, true));
    play(&mut sim, &mut guard, s(60));
    assert_eq!(sim.did(), [Do::OpenDesktop(Why::Emergency)]);
    assert!(sim.desktop && !path.exists());
}

#[test]
fn the_chord_brings_the_desktop_from_a_working_aster_without_ending_it() {
    let (mut sim, mut guard) = (Sim { chord: vec![(s(100), s(103))], ..Sim::default() }, fresh("chord"));
    play(&mut sim, &mut guard, s(300));
    assert_eq!(sim.did(), [Do::Start, Do::AskDesktop]);
    assert_eq!(sim.at(Do::AskDesktop), s(100) + LIMITS.chord);
    assert!(sim.desktop && sim.aster_running());
}

#[test]
fn the_chord_ends_an_aster_that_is_alive_but_deaf() {
    // Ready, then black or without input: Aster does not answer the request.
    let (mut sim, mut guard) = (Sim { chord: vec![(s(100), s(102))], ..Sim::with([Script { deaf: true, ..healthy() }]) }, fresh("deaf"));
    play(&mut sim, &mut guard, s(300));
    assert_eq!(sim.did(), [Do::Start, Do::AskDesktop, Do::EndAster, Do::OpenDesktop(Why::Chord)]);
    assert_eq!(sim.at(Do::EndAster) - sim.at(Do::AskDesktop), LIMITS.ask);
    assert!(sim.at(Do::OpenDesktop(Why::Chord)) < s(108) && sim.desktop);
    // It had worked before: not a failed sign-in.
    assert_eq!(guard.ledger.failed(), 0);
}

#[test]
fn the_chord_works_during_a_start_and_needs_no_controller() {
    let (mut sim, mut guard) = (Sim { chord: vec![(s(5), s(8))], ..Sim::with([hang()]) }, fresh("chord-start"));
    play(&mut sim, &mut guard, s(60));
    assert_eq!(sim.did(), [Do::Start, Do::EndAster, Do::OpenDesktop(Why::Chord)]);
    assert!(sim.at(Do::OpenDesktop(Why::Chord)) < s(7));
}

#[test]
fn a_short_press_does_nothing_and_a_long_hold_counts_once() {
    let (mut sim, mut guard) = (Sim { chord: vec![(s(50), s(51)), (s(60), s(61))], ..Sim::default() }, fresh("tap"));
    play(&mut sim, &mut guard, s(300));
    assert_eq!(sim.did(), [Do::Start]);
    // Held for five minutes on a deaf Aster: one request, one end, one desktop.
    let (mut sim, mut guard) = (Sim { chord: vec![(s(50), s(350))], ..Sim::with([Script { deaf: true, ..healthy() }]) }, fresh("hold"));
    play(&mut sim, &mut guard, s(600));
    assert_eq!(sim.did(), [Do::Start, Do::AskDesktop, Do::EndAster, Do::OpenDesktop(Why::Chord)]);
}

#[test]
fn an_explorer_already_open_or_another_launcher_means_hands_off() {
    let (mut sim, mut guard) = (Sim { desktop: true, ..Sim::default() }, fresh("explorer"));
    play(&mut sim, &mut guard, s(60));
    assert!(sim.did().is_empty());
    // A second launcher, by hand or by Windows: it leaves at once, whatever the session looks like.
    let (mut sim, mut guard) = (Sim::default(), Guard::new(LIMITS, Ledger::at(ledger_path("second")), "build-1", false, false));
    play(&mut sim, &mut guard, s(60));
    assert_eq!(sim.did(), [Do::Exit]);
}

#[test]
fn starts_are_counted_for_the_whole_sign_in() {
    // A crash every 130 s is never "quick": today's launcher would restart it for ever.
    let (mut sim, mut guard) = (Sim::with([Script { exit: Some((s(130), false)), ..healthy() }; 6]), fresh("slow-loop"));
    play(&mut sim, &mut guard, s(3600));
    assert_eq!(sim.did(), [Do::Start, Do::Start, Do::Start, Do::OpenDesktop(Why::Crashed)]);
    assert!(sim.desktop);
}

#[test]
fn a_crash_after_a_long_session_brings_aster_back_once() {
    let long = Script { exit: Some((s(3 * 3600), false)), ..healthy() };
    let (mut sim, mut guard) = (Sim::with([long]), fresh("long"));
    play(&mut sim, &mut guard, s(4 * 3600));
    assert_eq!(sim.did(), [Do::Start, Do::Start]);
    assert!(sim.aster_running() && !sim.desktop);
    assert_eq!(guard.ledger.failed(), 0);
}

#[test]
fn a_desktop_that_does_not_open_is_tried_three_times_and_then_only_on_the_chord() {
    let (mut sim, mut guard) = (Sim { broken_opens: 2, ..Sim::with([crash_at(ms(100)); 2]) }, fresh("desktop-late"));
    play(&mut sim, &mut guard, s(120));
    assert_eq!(sim.did()[2..], [Do::OpenDesktop(Why::Crashed); 3]);
    assert!(sim.desktop);

    let (mut sim, mut guard) = (Sim { broken_opens: 4, chord: vec![(s(200), s(203))], ..Sim::with([crash_at(ms(100)); 2]) }, fresh("desktop-broken"));
    play(&mut sim, &mut guard, s(190));
    assert_eq!(sim.did()[2..], [Do::OpenDesktop(Why::Crashed); 3]);
    assert!(!sim.desktop);
    play(&mut sim, &mut guard, s(100));
    assert_eq!(sim.did()[2..], [Do::OpenDesktop(Why::Crashed); 4]);
    assert_eq!(sim.starts(), 2);
}

#[test]
fn nothing_is_started_while_windows_ends_the_session() {
    // Sign-out ends Aster uncleanly: today's launcher counts a crash and starts it again.
    let killed = Script { exit: Some((s(601), false)), ..healthy() };
    let (mut sim, mut guard) = (Sim { ending_at: Some(s(600)), ..Sim::with([killed]) }, fresh("sign-out"));
    play(&mut sim, &mut guard, s(700));
    assert_eq!(sim.did(), [Do::Start]);
    assert!(!sim.desktop);
    assert_eq!(guard.ledger.failed(), 0);
}

#[test]
fn signing_out_during_startup_does_not_count_as_a_failed_sign_in() {
    let path = ledger_path("sign-out-during-start");
    let mut first = sign_in(&path, "same-build");
    let mut sim = Sim { ending_at: Some(s(5)), ..Sim::with([hang()]) };
    play(&mut sim, &mut first, s(30));
    assert_eq!(sim.did(), [Do::Start]);
    assert!(!first.ledger.load().pending);
    let mut next = sign_in(&path, "same-build");
    play(&mut Sim::with([healthy()]), &mut next, ms(1000));
    assert_eq!(next.ledger.failed(), 0);
}

#[test]
fn a_deferred_desktop_request_gives_aster_the_full_response_window() {
    let mut guard = fresh("deferred-desktop");
    let mut seen = Seen { now: Duration::ZERO, child: Child::None, signals: Signals::default(),
        desktop_open: false, desktop_handoff: false, chord: false, chord_confirmed: false, watchable: true, ending: false };
    assert_eq!(guard.step(&seen), Do::Start);
    seen.child = Child::Running;
    seen.signals = Signals { progress: 1, window: true, ui: true };
    seen.now = ms(250);
    assert_eq!(guard.step(&seen), Do::Wait);
    seen.chord = true;
    seen.now = ms(500);
    assert_eq!(guard.step(&seen), Do::Wait);
    seen.now = s(2);
    assert_eq!(guard.step(&seen), Do::AskDesktop);
    seen.ending = true;
    seen.now = s(8);
    assert_eq!(guard.step(&seen), Do::Wait);
    guard.dispatched(Do::AskDesktop, ms(8250));
    seen.ending = false;
    seen.now = ms(8500);
    assert_eq!(guard.step(&seen), Do::Wait);
    seen.now = ms(13250);
    assert_eq!(guard.step(&seen), Do::EndAster);
}

#[test]
fn an_aster_that_fell_back_to_the_desktop_itself_is_left_running() {
    // No screen to go fullscreen on: Aster opens Explorer and stays in Desktop Mode; its page is ready later.
    let fallback = Script { opens_desktop: Some(s(3)), ui: Some(s(200)), window: None, ..healthy() };
    let (mut sim, mut guard) = (Sim::with([fallback]), fresh("fallback"));
    play(&mut sim, &mut guard, s(600));
    assert_eq!(sim.did(), [Do::Start]);
    assert!(sim.desktop && sim.aster_running());
    assert_eq!(guard.ledger.failed(), 0);
}

#[test]
fn leaving_for_the_desktop_and_coming_back_keeps_the_guard_on() {
    // Desktop Mode by choice (Explorer opens), later Gaming Mode again (Explorer leaves), then a crash.
    let (mut sim, mut guard) = (Sim::with([Script { exit: Some((s(900), false)), ..healthy() }]), fresh("round-trip"));
    play(&mut sim, &mut guard, s(100));
    sim.desktop = true;
    play(&mut sim, &mut guard, s(100));
    sim.desktop = false;
    play(&mut sim, &mut guard, s(1000));
    assert_eq!(sim.did(), [Do::Start, Do::Start]);
    // The same crash with the desktop open: nothing to recover.
    let (mut sim, mut guard) = (Sim::with([Script { exit: Some((s(900), false)), ..healthy() }]), fresh("round-trip-2"));
    play(&mut sim, &mut guard, s(100));
    sim.desktop = true;
    play(&mut sim, &mut guard, s(1000));
    assert_eq!(sim.did(), [Do::Start]);
}

#[test]
fn what_aster_says_on_the_pipe_is_read_whatever_else_arrives() {
    let mut signals = Signals::default();
    signals.feed(b"PP\r\nx\0P");
    assert_eq!(signals, Signals { progress: 3, window: false, ui: false });
    signals.feed(b"WUWU");
    assert_eq!(signals, Signals { progress: 3, window: true, ui: true });
    signals.feed(&[0xFF; 64]);
    assert_eq!(signals, Signals { progress: 3, window: true, ui: true });
}

/// Thousands of made-up sessions: whatever Aster does, the session ends usable, with no loop.
#[test]
fn any_mix_of_failures_ends_with_a_working_aster_or_a_desktop() {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = |below: u64| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed % below };
    let path = ledger_path("fuzz");
    for round in 0..3000 {
        let mut scripts = Vec::new();
        for _ in 0..4 {
            let pick = |value: Duration, chance: u64, roll: u64| (roll < chance).then_some(value);
            scripts.push(Script {
                step_every: pick(ms(100 + next(40_000)), 3, next(4)), steps: next(12) as u32,
                window: pick(ms(next(90_000)), 3, next(4)), ui: pick(ms(next(200_000)), 2, next(3)),
                exit: pick(ms(next(400_000)), 1, next(2)).map(|at| (at, next(3) == 0)),
                opens_desktop: pick(ms(next(60_000)), 1, next(8)), deaf: next(2) == 0, unkillable: next(6) == 0,
            });
        }
        let dark_from = ms(next(300_000));
        let chord_from = ms(next(900_000));
        let mut sim = Sim { broken_opens: next(3) as u32, dark: vec![(dark_from, dark_from + ms(next(240_000)))],
            chord: if next(3) == 0 { vec![(chord_from, chord_from + ms(next(6_000)))] } else { vec![] }, ..Sim::with(scripts) };
        let _ = std::fs::remove_file(&path);
        let mut guard = sign_in(&path, "build-1");
        // The asserts in `Sim::act` hold at every step: no second Aster, no Explorer over a desktop, three starts at most.
        play(&mut sim, &mut guard, s(1800));
        let ready = sim.aster_running() && sim.seen().signals.ui;
        assert!(sim.desktop || ready, "round {round}: neither a desktop nor a ready Aster after 30 minutes: {:?}", sim.log);
    }
}
