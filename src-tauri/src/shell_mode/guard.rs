//! The sign-in launcher's decisions when Aster is the Windows shell, as one state machine with no
//! system call: what it sees goes in (`Seen`), what to do comes out (`Do`). Prototype for
//! `shell_mode.rs::launcher`, which today waits for Aster's exit and nothing else.
//!
//! What it adds to the current launcher:
//! - Aster reports its startup over a pipe; a start that stops advancing, or a window whose page
//!   never becomes ready, ends in the Windows desktop instead of an empty or black screen;
//! - a key chord, read by the launcher itself, brings the desktop at any moment, also when Aster
//!   is alive but deaf;
//! - starts are counted per sign-in and failed sign-ins are remembered on disk, so neither a crash
//!   loop nor a broken update can repeat at every sign-in;
//! - time is counted only while someone could be looking (a display, an interactive session) and a
//!   sleeping PC does not look like a hang;
//! - nothing is started while Windows is ending the session, or when a desktop or another launcher
//!   is already there.

use std::{path::PathBuf, time::Duration};

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Before the window: this long without a new startup step is a hang.
    pub stall: Duration,
    /// After the window: the page has this long to say it is ready.
    pub ui: Duration,
    /// A crash sooner than this after a start counts in a row with the previous one.
    pub quick: Duration,
    /// Starts of Aster in one sign-in, whatever the reason.
    pub max_starts: u32,
    /// The chord must be held this long.
    pub chord: Duration,
    /// Aster has this long to open the desktop itself when asked.
    pub ask: Duration,
    /// Once the registry handoff starts, give Explorer enough time to take the desktop.
    pub handoff: Duration,
    /// An Aster told to end has this long to go.
    pub end: Duration,
    pub desktop_retry: Duration,
    pub desktop_tries: u32,
    /// Sign-ins that failed in a row before Gaming Mode is skipped.
    pub skip_after: u32,
    /// The most one look can add to a watched time: a PC that slept does not age a start.
    pub step_cap: Duration,
}

/// Aster's slowest start in 41 logged runs took 3.8 s to its last native step.
pub const LIMITS: Limits = Limits {
    stall: Duration::from_secs(30), ui: Duration::from_secs(90),
    quick: Duration::from_secs(120), max_starts: 3,
    chord: Duration::from_millis(1500), ask: Duration::from_secs(5), handoff: Duration::from_secs(40),
    end: Duration::from_secs(5),
    desktop_retry: Duration::from_secs(5), desktop_tries: 3, skip_after: 2, step_cap: Duration::from_secs(2),
};

/// What Aster has said about its own start, one byte a fact, on the pipe the launcher gave it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Signals {
    /// Startup steps passed (`P`).
    pub progress: u32,
    /// The window is on screen (`W`).
    pub window: bool,
    /// The page is ready for input (`U`).
    pub ui: bool,
}

impl Signals {
    pub fn feed(&mut self, bytes: &[u8]) {
        for byte in bytes {
            match byte {
                // The native and web senders have fewer than 32 distinct startup steps combined.
                b'P' => self.progress = (self.progress + 1).min(32),
                b'W' => self.window = true,
                b'U' => self.ui = true,
                _ => {}
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Child {
    None,
    Running,
    Exited { clean: bool },
}

/// One look at the session.
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    /// Monotonic time since the launcher started.
    pub now: Duration,
    pub child: Child,
    /// Of the Aster running now.
    pub signals: Signals,
    /// Explorer's desktop is there (`GetShellWindow`).
    pub desktop_open: bool,
    /// This child has started transferring the shell registration to Explorer.
    pub desktop_handoff: bool,
    /// The recovery chord is down right now.
    pub chord: bool,
    /// A separately confirmed pair of shortcut presses.
    pub chord_confirmed: bool,
    /// Someone could be looking: a display is attached and this is the interactive session.
    pub watchable: bool,
    /// Windows is ending the session (`SM_SHUTTINGDOWN`).
    pub ending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why { Emergency, RepeatedFailures, Closed, Crashed, Stalled, Black, Chord }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Do {
    Wait,
    /// Start Aster in Gaming Mode, with a fresh pipe.
    Start,
    /// Ask the running Aster for Desktop Mode, as a second launch does.
    AskDesktop,
    /// End the Aster this launcher started. Never anything else.
    EndAster,
    OpenDesktop(Why),
    /// Nothing more to do: a desktop is there.
    Rest,
    /// Another launcher owns the session.
    Exit,
}

/// Failed sign-ins, remembered across them in one small file. A file that is missing, damaged or
/// cannot be written never stops a sign-in: it reads as "no failure on record".
pub struct Ledger { path: Option<PathBuf> }

#[derive(Debug, Default, PartialEq)]
struct Record { pending: bool, failed: u32, exe: String }

impl Ledger {
    pub fn at(path: impl Into<PathBuf>) -> Self { Self { path: Some(path.into()) } }

    pub fn unavailable() -> Self { Self { path: None } }

    fn load(&self) -> Record {
        let Some(path) = self.path.as_ref() else { return Record::default() };
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let mut parts = text.trim_end_matches(['\r', '\n']).splitn(4, ' ');
        let record = (|| {
            if parts.next()? != "1" { return None; }
            let pending = match parts.next()? { "0" => false, "1" => true, _ => return None };
            Some(Record { pending, failed: parts.next()?.parse().ok()?, exe: parts.next()?.to_owned() })
        })();
        record.unwrap_or_default()
    }

    fn save(&self, record: &Record) {
        let Some(path) = self.path.as_ref() else { return };
        let temporary = path.with_extension("tmp");
        let text = format!("1 {} {} {}\n", u8::from(record.pending), record.failed, record.exe);
        if std::fs::write(&temporary, text).is_ok() { let _ = std::fs::rename(&temporary, path); }
    }

    /// A sign-in begins with this build of Aster (`exe`: its size and date). False: Gaming Mode
    /// failed too many sign-ins in a row with this same build, and is skipped.
    fn begin(&self, exe: &str, skip_after: u32) -> bool {
        let mut record = self.load();
        // An update is a new chance.
        if record.exe != exe { record = Record { exe: exe.to_owned(), ..Record::default() }; }
        // The last sign-in never said how it went: the PC was switched off on a stuck screen.
        if record.pending { record.failed = record.failed.saturating_add(1); record.pending = false; }
        let go = record.failed < skip_after;
        record.pending = go;
        self.save(&record);
        go
    }

    /// Aster's page became ready, from the launcher or started by hand from the desktop.
    pub fn healthy(&self) {
        let mut record = self.load();
        (record.pending, record.failed) = (false, 0);
        self.save(&record);
    }

    fn fail(&self) {
        let mut record = self.load();
        (record.pending, record.failed) = (false, record.failed.saturating_add(1));
        self.save(&record);
    }

    /// The sign-in ended by the player's own choice: neither a success nor a failure.
    fn settle(&self) {
        let mut record = self.load();
        if record.pending { record.pending = false; self.save(&record); }
    }

    fn resume(&self) {
        let mut record = self.load();
        if !record.pending { record.pending = true; self.save(&record); }
    }

    #[cfg(test)]
    fn failed(&self) -> u32 { self.load().failed }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Begin,
    Starting,
    /// Aster is running and either ready, or in Desktop Mode by its own choice.
    Up,
    Asking { since: Duration },
    Ending { why: Why, since: Duration },
    Desktop { why: Why, tries: u32, last: Duration },
    Resting,
}

pub struct Guard {
    limits: Limits,
    ledger: Ledger,
    exe: String,
    emergency: bool,
    alone: bool,
    phase: Phase,
    starts: u32,
    crashes: u32,
    started_at: Duration,
    last: Option<Duration>,
    idle: Duration,
    progress: (u32, bool),
    healthy: bool,
    chord_since: Option<Duration>,
    chord_used: bool,
    ending_session: bool,
}

impl Guard {
    /// `emergency`: Esc or Shift was held right after sign-in. `alone`: no other launcher runs.
    pub fn new(limits: Limits, ledger: Ledger, exe: &str, emergency: bool, alone: bool) -> Self {
        Self { limits, ledger, exe: exe.to_owned(), emergency, alone, phase: Phase::Begin, starts: 0, crashes: 0,
            started_at: Duration::ZERO, last: None, idle: Duration::ZERO, progress: (0, false), healthy: false,
            chord_since: None, chord_used: false, ending_session: false }
    }

    #[cfg(test)]
    fn starts(&self) -> u32 { self.starts }

    pub fn starting(&self) -> bool { self.phase == Phase::Starting }
    pub fn asking_for_desktop(&self) -> bool { matches!(self.phase, Phase::Asking { .. }) }

    /// Begin an action's timeout when the host really sends it. Windows can cancel a sign-out
    /// after a decision has been made, and the previous timestamp cannot stand for delivery.
    pub fn dispatched(&mut self, action: Do, now: Duration) {
        match (self.phase, action) {
            (Phase::Starting, Do::Start) => self.started_at = now,
            (Phase::Asking { .. }, Do::AskDesktop) => self.phase = Phase::Asking { since: now },
            (Phase::Ending { why, .. }, Do::EndAster) => {
                self.phase = Phase::Ending { why, since: now };
                if !self.healthy {
                    if why == Why::Chord { self.ledger.settle(); } else { self.ledger.fail(); }
                }
            }
            (Phase::Desktop { why, tries, .. }, Do::OpenDesktop(_)) => self.phase = Phase::Desktop { why, tries, last: now },
            _ => {}
        }
    }

    /// The chord counts once each time it is held long enough.
    fn chord(&mut self, seen: &Seen) -> bool {
        if !seen.chord { (self.chord_since, self.chord_used) = (None, false); return seen.chord_confirmed; }
        let since = *self.chord_since.get_or_insert(seen.now);
        if self.chord_used || seen.now.saturating_sub(since) < self.limits.chord { return false; }
        self.chord_used = true;
        true
    }

    fn start(&mut self, seen: &Seen) -> Do {
        self.starts += 1;
        (self.started_at, self.idle, self.progress, self.healthy) = (seen.now, Duration::ZERO, (0, false), false);
        self.phase = Phase::Starting;
        Do::Start
    }

    fn rest(&mut self, seen: &Seen) -> Do {
        if seen.child == Child::Running { self.phase = Phase::Up; Do::Wait } else { self.phase = Phase::Resting; Do::Rest }
    }

    fn desktop(&mut self, why: Why, seen: &Seen) -> Do {
        if seen.desktop_open { return self.rest(seen); }
        self.phase = Phase::Desktop { why, tries: 1, last: seen.now };
        Do::OpenDesktop(why)
    }

    fn end(&mut self, why: Why, seen: &Seen) -> Do {
        self.phase = Phase::Ending { why, since: seen.now };
        Do::EndAster
    }

    fn exited(&mut self, clean: bool, seen: &Seen) -> Do {
        if seen.desktop_open || clean {
            if !self.healthy { self.ledger.settle(); }
            return self.desktop(Why::Closed, seen);
        }
        let ran = seen.now.saturating_sub(self.started_at);
        self.crashes = if ran < self.limits.quick { self.crashes + 1 } else { 1 };
        if self.crashes >= 2 || self.starts >= self.limits.max_starts {
            if !self.healthy { self.ledger.fail(); }
            return self.desktop(Why::Crashed, seen);
        }
        self.start(seen)
    }

    fn ready(&mut self) {
        if !self.healthy { self.healthy = true; self.ledger.healthy(); }
    }

    pub fn step(&mut self, seen: &Seen) -> Do {
        let passed = self.last.map_or(Duration::ZERO, |last| seen.now.saturating_sub(last)).min(self.limits.step_cap);
        self.last = Some(seen.now);
        // Windows is signing out or shutting down: whatever happens to Aster now is not a failure,
        // and nothing may be started.
        if seen.ending {
            if self.starts > 0 && !self.ending_session { self.ledger.settle(); }
            self.ending_session = true;
            self.chord_since = None;
            return Do::Wait;
        }
        if self.ending_session && self.starting() { self.ledger.resume(); }
        self.ending_session = false;
        let chord = self.chord(seen);
        match self.phase {
            Phase::Begin => {
                if !self.alone { self.phase = Phase::Resting; return Do::Exit; }
                if seen.desktop_open { self.phase = Phase::Resting; return Do::Rest; }
                if self.emergency { return self.desktop(Why::Emergency, seen); }
                if !self.ledger.begin(&self.exe, self.limits.skip_after) { return self.desktop(Why::RepeatedFailures, seen); }
                self.start(seen)
            }
            Phase::Starting => {
                if let Child::Exited { clean } = seen.child { return self.exited(clean, seen); }
                if chord { return self.end(Why::Chord, seen); }
                if seen.signals.ui { self.ready(); self.phase = Phase::Up; return Do::Wait; }
                // Aster opened the desktop itself (it could not go fullscreen): the PC is usable.
                if seen.desktop_open { self.phase = Phase::Up; return Do::Wait; }
                let progress = (seen.signals.progress, seen.signals.window);
                if progress != self.progress { (self.progress, self.idle) = (progress, Duration::ZERO); }
                else if seen.watchable && !seen.desktop_handoff { self.idle += passed; }
                let (limit, why) = if progress.1 { (self.limits.ui, Why::Black) } else { (self.limits.stall, Why::Stalled) };
                if self.idle >= limit { return self.end(why, seen); }
                Do::Wait
            }
            Phase::Up => {
                if let Child::Exited { clean } = seen.child { return self.exited(clean, seen); }
                if seen.signals.ui { self.ready(); }
                if chord && !seen.desktop_open { self.phase = Phase::Asking { since: seen.now }; return Do::AskDesktop; }
                Do::Wait
            }
            Phase::Asking { since } => {
                if let Child::Exited { clean } = seen.child { return self.exited(clean, seen); }
                if seen.desktop_open { self.phase = Phase::Up; return Do::Wait; }
                let limit = if seen.desktop_handoff { self.limits.handoff } else { self.limits.ask };
                if seen.now.saturating_sub(since) >= limit { return self.end(Why::Chord, seen); }
                Do::Wait
            }
            Phase::Ending { why, since } => {
                if seen.child != Child::Running || seen.now.saturating_sub(since) >= self.limits.end { return self.desktop(why, seen); }
                Do::Wait
            }
            Phase::Desktop { why, tries, last } => {
                if seen.desktop_open { return self.rest(seen); }
                // Out of tries, the chord still asks for one more.
                let again = chord || (tries < self.limits.desktop_tries && seen.now.saturating_sub(last) >= self.limits.desktop_retry);
                if !again { return Do::Wait; }
                self.phase = Phase::Desktop { why, tries: if chord { tries } else { tries + 1 }, last: seen.now };
                Do::OpenDesktop(why)
            }
            Phase::Resting => Do::Rest,
        }
    }
}

/// What the launcher runs on: the real session, or a made-up one in the tests.
#[cfg(test)]
trait Host {
    fn seen(&mut self) -> Seen;
    fn act(&mut self, what: Do);
    /// Waits for the next look.
    fn pause(&mut self);
}

/// The launcher's whole loop. `done` ends it (the real launcher never ends: it rests).
#[cfg(test)]
fn drive(guard: &mut Guard, host: &mut impl Host, mut done: impl FnMut(&Seen, Do) -> bool) {
    loop {
        let seen = host.seen();
        let what = guard.step(&seen);
        guard.dispatched(what, seen.now);
        host.act(what);
        if done(&seen, what) { return; }
        host.pause();
    }
}

#[cfg(test)]
#[path = "guard_tests.rs"]
mod tests;
