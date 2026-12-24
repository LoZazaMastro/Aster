//! Request a Steam install for a selected library, then observe the title's own transfer.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
use tauri::{AppHandle, Manager};

use crate::failure::{Code, Failure};
use crate::install::{self, Progress};
use crate::library::steam::{self, Manifest};
use crate::store::AppState;

fn session_category<'a>(ids: impl Iterator<Item = &'a str>, target: &str) -> &'static str {
    let (mut same, mut other) = (false, false);
    for id in ids {
        if id == target { same = true; } else { other = true; }
        if same && other { return "both"; }
    }
    if same { "self" } else if other { "other" } else { "none" }
}

type SessionContext = (&'static str, &'static str);

// An ACF sample only identifies what the manifest reports. A missing
// live row does not establish that the client stopped or a user paused it.
pub(crate) fn manifest_step(phase: &str, flags: Option<u32>) -> &'static str {
    let Some(flags) = flags.filter(|&n| n & 2048 == 0) else { return "manifest" };
    const PAUSE: u32 = 512 | 8_388_608;
    const WORK: u32 = 131_072 | 262_144 | 524_288 | 1_048_576 | 2_097_152 | 4_194_304;
    match (phase, flags & PAUSE, flags & WORK) {
        ("paused", 512, _) => "manifest-paused",
        ("paused", 8_388_608, _) => "manifest-stopping",
        ("pending", 0, 524_288) => "manifest-allocating",
        ("installing", 0, 131_072) => "manifest-validating",
        ("installing", 0, 262_144) => "manifest-adding-files",
        ("installing", 0, 2_097_152) => "manifest-staging",
        ("installing", 0, 4_194_304) => "manifest-committing",
        _ => "manifest",
    }
}

/// Whether Steam is checking the game's files right now: its Downloads page says so, or, with no
/// live row, the manifest's validating flag does.
fn steam_verifying(live: Option<&crate::steam_update_client::LiveTransfer>, record: Option<Manifest>, phase: Option<&str>) -> bool {
    match live {
        Some(now) => now.step == "verifying",
        None => record.zip(phase).is_some_and(|(m, phase)| manifest_step(phase, Some(m.flags)) == "manifest-validating"),
    }
}

#[derive(Default)]
struct TransferLog {
    milestones: BTreeSet<&'static str>,
    phase: String,
    context: Option<SessionContext>,
    detail: Option<(&'static str, &'static str)>,
    network: Option<(u64, u64, &'static str)>,
    last_detail: Option<Instant>,
    last_drop: Option<Instant>,
    logged_last_byte: bool,
}

impl TransferLog {
    // Capture a change of game even when Steam keeps the same download state.
    // Unknown context (a busy launch tracker) is never treated as a game exit.
    fn sample(&mut self, event: &Progress, context: Option<SessionContext>, step: &'static str,
        counter: &'static str, now: Instant) -> Option<String> {
        let phase_changed = self.phase != event.state;
        let context_changed = context.is_some() && self.context != context;
        let network = (matches!(counter, "item" | "overview") && event.total > 0)
            .then_some((event.downloaded, event.total, counter));
        let lower = self.network.filter(|&(previous, total, _)| network.is_some()
            && total == event.total && event.downloaded < previous);
        self.network = network;
        // A pause or disk step can clear the network counters on the next
        // sample. Keep the final byte once per download phase, never on a
        // rounded percentage or as confirmation of an installed build.
        if phase_changed { self.logged_last_byte = false; }
        let last_byte = event.state == "downloading" && event.total > 0
            && event.downloaded == event.total && matches!(counter, "item" | "overview" | "manifest")
            && !self.logged_last_byte;
        self.logged_last_byte |= last_byte;
        // Keep the first occurrence of each known milestone. Further
        // oscillation is subject to the normal detail sampling interval.
        let first = (step.starts_with("manifest-") || step.starts_with("paused") || matches!(step, "staging" | "patching"
            | "committing" | "verifying" | "stopping" | "queued" | "allocating" | "preparing" | "starting"))
            && self.milestones.insert(step);
        if !phase_changed && !context_changed && !last_byte && !first {
            let due = |last: Option<Instant>| last.is_none_or(|at|
                now.saturating_duration_since(at) >= Duration::from_secs(10));
            let changed = self.detail != Some((step, counter)) && due(self.last_detail);
            if !changed && (lower.is_none() || !due(self.last_drop)) { return None; }
        }
        self.phase.clone_from(&event.state);
        if context.is_some() { self.context = context; }
        self.detail = Some((step, counter));
        self.last_detail = Some(now);
        let mut suffix = context.map(|(playing, launching)| format!(" playing={playing} launching={launching}"))
            .unwrap_or_default();
        suffix.push_str(&format!(" step={step} counter={counter}"));
        if let Some((bytes, _, source)) = lower {
            self.last_drop = Some(now);
            suffix.push_str(&format!(" before={source}/{bytes}"));
        }
        Some(suffix)
    }

    // Keep this sample local to diagnostics. Only a second independent
    // observation can settle the build and produce a terminal result.
    fn confirming(&mut self, app: &AppHandle, id: &str, flags: Option<u32>) {
        if self.phase != "confirming" {
            let event = Progress { id: id.into(), state: "confirming".into(), ..Default::default() };
            self.observe(app, &event, flags, None);
        }
    }

    // A reported space error is a pause, not the end of the transfer.
    // Keep the existing public step and report the cause once per operation.
    fn pause_detail(&mut self, phase: &str, step: &'static str) -> (&'static str, bool) {
        if step != "paused-disk-full" { return (step, false); }
        ("paused-error", phase == "paused" && self.milestones.insert(step))
    }

    fn observe(&mut self, app: &AppHandle, event: &Progress, flags: Option<u32>,
        live: Option<&crate::steam_update_client::LiveTransfer>) {
        let state = app.state::<AppState>();
        let context = state.running.try_lock().ok().map(|running| {
            let category = |detected| session_category(running.iter()
                .filter(|g| g.detected == detected).map(|g| g.id.as_str()), &event.id);
            (category(true), category(false))
        });
        let (step, counter) = live.map_or_else(|| (manifest_step(&event.state, flags), "manifest"), |item| (item.step, item.counter));
        let (step, disk_full) = self.pause_detail(&event.state, step);
        if disk_full {
            crate::log::warn(&format!("Steam transfer {}: cause=disk-full", event.id));
        }
        if let Some(suffix) = self.sample(event, context, step, counter, Instant::now()) {
            crate::log::info(&format!("Steam transfer {}: {} {}/{} flags={flags:?} live={}{suffix}",
                event.id, event.state, event.downloaded, event.total, live.is_some()));
        }
    }
}

#[test]
fn space_warning_is_not_a_terminal_event_and_is_not_repeated() {
    let mut log = TransferLog::default();
    for step in ["paused", "manifest-paused", "paused-item", "paused-all", "paused-deferred", "paused-error", "ambiguous"] {
        assert_eq!(log.pause_detail("paused", step), (step, false));
    }
    assert!(!log.pause_detail("pending", "paused-disk-full").1);
    assert_eq!(log.pause_detail("paused", "paused-disk-full"), ("paused-error", true));
    assert_eq!(log.pause_detail("downloading", "active"), ("active", false));
    assert_eq!(log.pause_detail("paused", "paused-disk-full"), ("paused-error", false));
    assert!(TransferLog::default().pause_detail("paused", "paused-disk-full").1);
}

#[test]
fn transfer_log_records_distinct_milestones_without_repeating_oscillations() {
    let mut log = TransferLog::default();
    let now = Instant::now();
    let event = Progress { state: "installing".into(), ..Default::default() };
    let mut sample = |step| log.sample(&event, None, step, "disk", now);
    assert!(sample("staging").is_some());
    assert!(sample("committing").is_some());
    assert!(sample("verifying").is_some());
    for _ in 0..10 {
        assert!(sample("staging").is_none());
        assert!(sample("committing").is_none());
    }
    assert!(sample("manifest-committing").is_some());
    assert!(sample("manifest-committing").is_none());
}

#[test]
fn transfer_log_unknown_context_at_a_phase_change_keeps_the_known_game() {
    let mut log = TransferLog::default();
    let now = Instant::now();
    let mut sample = |state: &str, context| log.sample(
        &Progress { state: state.into(), ..Default::default() }, context, "queued", "missing", now);
    assert!(sample("pending", Some(("other", "none"))).is_some());
    assert!(sample("downloading", None).is_some());
    assert!(sample("downloading", Some(("other", "none"))).is_none());
    assert!(sample("downloading", Some(("none", "none"))).is_some());
}

#[test]
fn transfer_log_samples_context_even_without_a_phase_change() {
    let mut log = TransferLog::default();
    let event = Progress { state: "pending".into(), ..Default::default() };
    let mut sample = |context| log.sample(&event, context, "queued", "missing", Instant::now());
    assert!(sample(Some(("none", "other"))).unwrap().contains("playing=none launching=other"));
    assert!(sample(None).is_none());
    assert!(sample(Some(("none", "other"))).is_none());
    assert!(sample(Some(("other", "none"))).unwrap().contains("playing=other launching=none"));
    assert!(sample(Some(("other", "none"))).is_none());
    assert!(sample(Some(("none", "none"))).is_some());
}

#[test]
fn transfer_log_keeps_the_last_byte_once_before_steam_hides_the_counter() {
    let total = 11_036_197_232;
    for counter in ["overview", "item", "manifest"] {
        let mut log = TransferLog::default();
        let now = Instant::now();
        let mut sample = |state: &str, done, all, source| {
            let event = Progress { state: state.into(), percent: 100.0,
                downloaded: done, total: all, ..Default::default() };
            log.sample(&event, Some(("other", "none")), "active", source, now)
        };
        assert!(sample("downloading", total - 420, total, counter).is_some());
        assert!(sample("downloading", total - 1, total, counter).is_none());
        assert!(sample("downloading", total, total, "ambiguous").is_none());
        assert!(sample("downloading", total, total, counter).is_some());
        assert!(sample("downloading", total, total, counter).is_none());
        assert!(sample("paused", 0, 0, "hidden").is_some());
        assert!(sample("downloading", total - 1, total, counter).is_some());
        assert!(sample("downloading", total, total, counter).is_some());
        assert!(sample("installing", 1, total, "disk").is_some());
        assert!(sample("installing", total, total, "disk").is_none());
    }
}

#[test]
fn transfer_log_compares_only_adjacent_known_network_counters() {
    let mut log = TransferLog::default();
    let start = Instant::now();
    let mut sample = |second, phase: &str, counter, downloaded, total| {
        let event = Progress { state: phase.into(), downloaded, total, ..Default::default() };
        log.sample(&event, None, "active", counter, start + Duration::from_secs(second))
    };
    assert!(sample(0, "paused", "item", 91, 100).is_some());
    assert!(sample(1, "downloading", "overview", 40, 100).unwrap().contains("before=item/91"));
    for s in 2..11 { assert!(sample(s, "downloading", "overview", 40 - s, 100).is_none()); }
    assert!(sample(11, "downloading", "overview", 20, 100).unwrap().contains("before=overview/30"));
    assert!(!sample(12, "pending", "hidden", 0, 0).unwrap().contains("before="));
    assert!(!sample(13, "downloading", "item", 5, 100).unwrap().contains("before="));
    assert!(!sample(14, "paused", "item", 4, 101).unwrap().contains("before="));
    assert!(!sample(15, "installing", "disk", 1, 101).unwrap().contains("before="));
}

#[test]
fn transfer_context_separates_same_and_unrelated_games() {
    assert_eq!(session_category(std::iter::empty(), "a"), "none");
    assert_eq!(session_category(["a"].into_iter(), "a"), "self");
    assert_eq!(session_category(["b"].into_iter(), "a"), "other");
    assert_eq!(session_category(["a", "b"].into_iter(), "a"), "both");
}


#[cfg(windows)]
use crate::steam_update_client::TransferSession;
#[cfg(not(windows))]
type TransferSession = ();

#[cfg(windows)]
#[path = "steam_fresh.rs"]
mod fresh;
#[path = "steam_install_queue.rs"]
mod queue;

static SUBMIT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub const ID_PREFIX: &str = "steam:";

const TICK: Duration = Duration::from_secs(1);
const STEAM_START: Duration = Duration::from_secs(120);
const CONFIRM_WAIT: Duration = Duration::from_secs(120);
const CLIENT_CHECK: Duration = Duration::from_secs(5);
const MAX_LAUNCH_PROBE: Duration = Duration::from_secs(30 * 60);
const RECORD_GRACE: Duration = Duration::from_secs(20);
/// An install handed to Steam's own window waits for the player to answer there.
const HANDED_WAIT: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Waiting,
    Following,
    Detached,
}

static JOBS: Mutex<BTreeMap<u32, Job>> = Mutex::new(BTreeMap::new());
static LAUNCH_PROBES: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

/// The game, its place in Aster's line for Steam's wizard, the disk space held for it, and whether
/// the install was handed to Steam's own window (see `hand_over`).
struct Transfer(u32, Option<queue::Ticket>, std::sync::OnceLock<crate::store_game_operations::disk_space::Reservation>, bool);

impl Transfer {
    fn claim(appid: u32, job: Job) -> Option<Self> {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(&appid) {
            return None;
        }
        jobs.insert(appid, job);
        Some(Self(appid, None, std::sync::OnceLock::new(), false))
    }

    fn detach_pending(&self) -> bool {
        matches!(JOBS.lock().unwrap().get(&self.0), Some(Job::Detached))
    }

    fn begin_following(&self) -> bool {
        self.begin_following_if(|| true) == Some(true)
    }

    // None means the job is gone. A denied opening leaves it cancellable
    // and waiting. Only check the host here, never call the client under JOBS.
    fn begin_following_if(&self, begin: impl FnOnce() -> bool) -> Option<bool> {
        let mut jobs = JOBS.lock().unwrap();
        let job = jobs.get_mut(&self.0)?;
        if *job == Job::Detached { return None; }
        if !begin() { return Some(false); }
        *job = Job::Following;
        Some(true)
    }

    fn finish(self, app: &AppHandle, id: &str, state: &'static str, total: u64, error: Option<Code>) {
        let error = error.map(fail);
        self.finish_with(app, id, state, total, error.as_ref());
    }

    fn finish_with(self, app: &AppHandle, id: &str, state: &'static str, total: u64, error: Option<&Failure>) {
        // A failed transfer reaches the log too: until 9 Dec it showed only in the notifications.
        publish_terminal(app, id, state, total, error, false);
        drop(self);
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        #[cfg(windows)]
        fresh::forget(self.0);
        drop(self.2.take());
        drop(self.1.take());
        JOBS.lock().unwrap().remove(&self.0);
    }
}

struct Probe(u32);

impl Probe {
    fn claim(appid: u32) -> Option<Self> {
        LAUNCH_PROBES.lock().unwrap().insert(appid).then(|| Self(appid))
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        LAUNCH_PROBES.lock().unwrap().remove(&self.0);
    }
}

fn appid_of(id: &str) -> Result<u32, String> {
    id.strip_prefix(ID_PREFIX)
        .and_then(|n| n.parse().ok())
        .filter(|appid| *appid > 0)
        .ok_or_else(|| format!("Not a Steam game: {id}"))
}

pub(crate) fn steam_running(sys: &mut System) -> bool {
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    sys.processes().values().any(|p| p.name().eq_ignore_ascii_case("steam.exe") || p.name().eq_ignore_ascii_case("steam"))
}

fn progress(id: &str, m: &Manifest, phase: &str, steam_up: bool) -> Progress {
    let (downloaded, total) = if phase == "installing" {
        if steam_up && m.staged > 0 { (m.staged.min(m.to_stage), m.to_stage) } else { (0, 0) }
    } else {
        m.downloaded.map(|bytes| (bytes.min(m.to_download), m.to_download)).unwrap_or((0, 0))
    };
    let percent = if total > 0 { (100.0 * downloaded as f64 / total as f64) as f32 } else { 0.0 };
    let state = match (phase, steam_up) {
        ("downloading" | "installing" | "pending", false) => "paused",
        _ => phase,
    };
    Progress { id: id.to_owned(), state: state.to_owned(), percent, downloaded, total, error: None, error_code: None }
}

/// How often the Downloads page is read while following a transfer.
const LIVE_CHECK: Duration = Duration::from_secs(2);
/// Periodically refresh client ownership and stalled speed, even when no bytes change.
const REPORT_INTERVAL: Duration = Duration::from_secs(5);

fn live_transfer(appid: u32) -> Option<crate::steam_update_client::LiveTransfer> {
    #[cfg(windows)]
    { tauri::async_runtime::block_on(crate::steam_update_client::live_transfer(appid)) }
    #[cfg(not(windows))]
    { let _ = appid; None }
}

/// The ways a Steam transfer fails, each with the name the diagnostic report has always used.
/// Whoever finds the problem names the reason with `fail`; nothing compares sentences to learn it.
const TRANSFER_FAILURES: &[(Code, &str)] = &[
    (Code::SteamResidueUnverified, "residue-unverified"),
    (Code::SteamUpdateUnconfirmed, "update-unconfirmed"),
    (Code::SteamInstallUnconfirmed, "install-unconfirmed"),
    (Code::SteamTransferLost, "transfer-lost"),
    (Code::SteamClientUnavailable, "client-unavailable"),
    (Code::SteamNoLibrary, "no-library"),
    (Code::SteamBusy, "busy"),
    (Code::SteamConfirmationRequired, "confirmation-required"),
    (Code::SteamAccountChanged, "account-changed"),
    (Code::SteamDiskFull, "disk-full"),
    (Code::SteamControlUnavailable, "control-unavailable"),
    (Code::SteamLicenseUnverified, "license-unverified"),
    (Code::SteamLicenseRevoked, "license-revoked"),
    (Code::SteamGameUnavailable, "game-unavailable"),
    (Code::SteamInstallPathUnverified, "install-path-unverified"),
    (Code::SteamDirectDownloadIncomplete, "direct-download-incomplete"),
    (Code::SteamDirectRecordMissing, "direct-record-missing"),
];

/// The sentence the player reads for each of those reasons. The only place it is written.
pub(crate) const fn message(code: Code) -> &'static str {
    match code {
        #[cfg(windows)]
        Code::SteamResidueUnverified => fresh::RESIDUE,
        Code::SteamUpdateUnconfirmed => "Steam hasn't confirmed the update",
        Code::SteamTransferLost => "Steam no longer reports this transfer",
        Code::SteamClientUnavailable => "Steam didn't open",
        Code::SteamNoLibrary => "No Steam library available",
        Code::SteamBusy => "Steam is busy",
        Code::SteamConfirmationRequired => "Steam requires your confirmation",
        Code::SteamAccountChanged => "Steam is signed in to a different account",
        Code::SteamDiskFull => "Not enough disk space",
        Code::SteamControlUnavailable => "Steam's background update control isn't available",
        Code::SteamLicenseUnverified => "Could not verify the license",
        Code::SteamLicenseRevoked => crate::steam_access::REVOKED,
        Code::SteamGameUnavailable => "Steam game unavailable",
        Code::SteamInstallPathUnverified => "Aster couldn't verify this installation",
        #[cfg(windows)]
        Code::SteamDirectDownloadIncomplete => crate::aurelia_steam::INCOMPLETE,
        #[cfg(windows)]
        Code::SteamDirectRecordMissing => crate::aurelia_steam::UNVERIFIED,
        _ => "Steam hasn't confirmed the installation",
    }
}

/// A Steam transfer failure, named where it is found.
pub(crate) const fn fail(code: Code) -> Failure {
    Failure::fixed(code, message(code))
}

/// The sentence alone, for the commands that answer the renderer with text.
fn text(code: Code) -> String {
    message(code).to_owned()
}

/// The same failure from a part of Aster that still answers with the sentence alone (the account
/// check, the cancel of a fresh install, the download without the Steam window). Their sentences
/// are the ones `message` holds; anything else stays a message without a code.
pub(crate) fn typed(text: impl Into<String>) -> Failure {
    let text = text.into();
    match TRANSFER_FAILURES.iter().find(|(code, _)| message(*code).eq_ignore_ascii_case(&text)) {
        Some(&(code, _)) => Failure::new(code, text),
        None => Failure::from(text),
    }
}

fn report_name(code: Code) -> Option<&'static str> {
    TRANSFER_FAILURES.iter().find_map(|&(known, name)| (known == code).then_some(name))
}

/// For the diagnostic report reading log lines of earlier versions, which wrote the sentence.
pub(crate) fn transfer_failure(text: &str) -> Option<&'static str> {
    report_name(typed(text).code)
}

pub(crate) fn transfer_failure_code(value: &str) -> Option<&'static str> {
    TRANSFER_FAILURES.iter().find_map(|&(_, name)| (name == value).then_some(name))
}

/// What a finished transfer tells the log, the report and the renderer.
struct Terminal {
    /// The word in the log: the state, or the failure's report name.
    outcome: &'static str,
    event: Progress,
}

fn terminal(id: &str, state: &'static str, total: u64, error: Option<&Failure>) -> Terminal {
    let outcome = error.and_then(|failure| report_name(failure.code)).unwrap_or(state);
    let (percent, downloaded) = if state == "done" { (100.0, total) } else { (0.0, 0) };
    // Only a failed transfer shows a message: a cancel that left files behind ends quietly.
    let error = error.filter(|_| state == "error");
    Terminal { outcome, event: Progress { id: id.to_owned(), state: state.to_owned(), percent, downloaded, total,
        error: error.map(|failure| failure.message().to_owned()),
        error_code: error.and_then(|failure| failure.code.published()) } }
}

fn publish_terminal(app: &AppHandle, id: &str, state: &'static str, total: u64, error: Option<&Failure>, confirmed_update: bool) {
    let Terminal { outcome, event } = terminal(id, state, total, error);
    if state == "error" {
        crate::log::warn(&format!("steam transfer {id}: cause={outcome}"));
    }
    crate::log::info(&format!("Steam result {id}: {outcome} total={total}"));
    if confirmed_update { install::publish_update(app, event, "steam"); }
    else { install::publish(app, event); }
}

#[test]
fn a_failed_transfer_reaches_the_player_with_its_code_and_the_report_with_its_name() {
    let lost = terminal("steam:7", "error", 40, Some(&fail(Code::SteamTransferLost)));
    assert_eq!(lost.outcome, "transfer-lost");
    assert_eq!((lost.event.state.as_str(), lost.event.downloaded, lost.event.total), ("error", 0, 40));
    assert_eq!(lost.event.error.as_deref(), Some("Steam no longer reports this transfer"));
    assert_eq!(lost.event.error_code, Some("steam.transfer_lost"));
    // A finished install fills the bar and carries no error, whatever came with it.
    let done = terminal("steam:7", "done", 40, None);
    assert_eq!((done.outcome, done.event.percent, done.event.downloaded), ("done", 100.0, 40));
    assert!(done.event.error.is_none() && done.event.error_code.is_none());
    // A cancel whose cleanup couldn't be checked ends the row without an error message.
    let residue = terminal("steam:7", "untracked", 0, Some(&fail(Code::SteamResidueUnverified)));
    assert_eq!(residue.outcome, "residue-unverified");
    assert!(residue.event.error.is_none() && residue.event.error_code.is_none());
    // A sentence nobody gave a reason keeps its text and gets no code.
    let other = terminal("steam:7", "error", 0, Some(&typed("Something Steam said")));
    assert_eq!((other.outcome, other.event.error.as_deref(), other.event.error_code), ("error", Some("Something Steam said"), None));
}

#[test]
fn a_sentence_from_an_untyped_part_gets_its_reason_and_nothing_else_does() {
    assert!(typed(crate::steam_access::REVOKED).is(Code::SteamLicenseRevoked));
    assert!(typed("steam is busy").is(Code::SteamBusy));
    assert!(typed(String::from("Not enough disk space")).is(Code::SteamDiskFull));
    for text in ["76561198000000000", "Steam is busy: private", "different account", "disk-full", ""] {
        assert!(typed(text).is(Code::Unclassified), "{text}");
        assert_eq!(transfer_failure(text), None);
    }
    // Every reason has its own sentence and its own report name, so none can be taken for another.
    for (index, &(code, name)) in TRANSFER_FAILURES.iter().enumerate() {
        assert_eq!(transfer_failure_code(name), Some(name));
        assert_eq!(transfer_failure(message(code)), Some(name));
        for &(other, other_name) in &TRANSFER_FAILURES[..index] {
            assert!(message(other) != message(code) && other_name != name, "{name}");
        }
    }
}

#[cfg(windows)]
fn cancellation_terminal(result: Result<(), Code>) -> Option<&'static str> {
    match result {
        Ok(()) => Some("canceled"),
        // Steam confirmed removal, but cleanup could not be verified. Retire
        // the row silently: the command reply already carries the warning.
        Err(Code::SteamResidueUnverified) => Some("untracked"),
        Err(_) => None,
    }
}

fn manifest_at(appid: u32, path: &mut Option<PathBuf>) -> Option<Manifest> {
    if path.as_deref().is_none_or(|p| !p.is_file()) {
        *path = steam::manifest_path(appid);
    }
    path.as_deref().and_then(|path| steam::read_title_manifest(appid, path))
}

/// The update Aster asked Steam for: the build installed then, and whether Steam's record flagged it.
#[derive(Clone, Copy)]
struct UpdateFrom { build: u64, flagged: bool }

impl UpdateFrom {
    /// Done once the record is back to installed. A flagged update counts when Steam clears its flag:
    /// an update of only a shared part (on 9 Dec the same 174 MB for twenty Ubisoft games) leaves the
    /// game's build number as it was, and Aster reported each of those finished updates as failed.
    /// One found by the silent check was never flagged, so there the build number must change.
    fn done(self, record: &Manifest) -> bool {
        record.transfer_phase().is_none() && record.flags & 2048 == 0 && record.installed()
            && (self.flagged || record.updated_from(self.build))
    }

    // Only the same pending title may be added to the queue. A silent
    // check can precede Steam setting UpdateRequired during client sign-in.
    fn requestable(self, record: &Manifest) -> bool {
        record.build_id == Some(self.build) && (record.flags == 6 || !self.flagged && record.flags == 4)
    }
}

// A failed Downloads read is not an empty queue. Keep the FIFO ticket while
// Steam reconnects. A stable, readable session can report loss sooner.
struct Confirmation<S> {
    candidate: Option<(Option<S>, u64)>,
    missing: Option<(S, Instant)>,
}

impl<S: Copy + Eq> Confirmation<S> {
    fn new() -> Self {
        Self { candidate: None, missing: None }
    }

    fn settled(&mut self, session: Option<S>, require_client: bool, build: Option<u64>) -> bool {
        let next = build.filter(|_| !require_client || session.is_some()).map(|id| (session, id));
        let confirmed = next.is_some() && self.candidate == next;
        self.candidate = next;
        confirmed
    }

    fn lost(&mut self, last_record: Instant, now: Instant, session: Option<S>, sampled: bool, minimum: Duration) -> bool {
        if !sampled { return false; }
        let age = now.saturating_duration_since(last_record);
        // Give a newly readable client one grace period, even if it returned
        // just before the deadline. Restart loops cannot extend it indefinitely.
        if age >= STEAM_START + RECORD_GRACE { return true; }
        let Some(current) = session else {
            self.missing = None;
            return age >= STEAM_START;
        };
        if self.candidate.is_some() {
            self.missing = None;
            return false;
        }
        match self.missing {
            Some((previous, since)) if previous == current && since >= last_record => {
                age >= minimum && now.saturating_duration_since(since) >= RECORD_GRACE
            }
            _ => {
                self.missing = Some((current, now));
                false
            }
        }
    }
}

fn follow(app: &AppHandle, id: &str, job: Transfer, mut path: Option<PathBuf>, first: Option<Manifest>, resumed: Option<steam::TransferRevision>) {
    let mut sys = System::new();
    let start = Instant::now();
    let mut following = false;
    let mut saw_client = false;
    let mut next_client_check = start;
    let mut last_record = start;
    let mut total = 0;
    let mut first = first;
    let mut live: Option<crate::steam_update_client::LiveTransfer> = None;
    let mut session: Option<TransferSession> = None;
    let mut next_live = start;
    let mut next_report = start;
    let mut transfer_log = TransferLog::default();
    let mut confirmation = Confirmation::new();
    let mut revision = None;
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut read_failed = false;

    loop {
        if job.detach_pending() {
            return job.finish(app, id, "untracked", total, None);
        }
        let current = if path.is_some() {
            path.as_deref().and_then(|path| steam::read_title_manifest(job.0, path))
        } else {
            first.take().or_else(|| manifest_at(job.0, &mut path))
        };
        let phase = current.and_then(|m| m.transfer_phase());

        // Steam can report a queue entry before creating its manifest, and replace the
        // manifest while applying a patch. Keep observing the same title across both gaps.
        let sampled = Instant::now() >= next_live;
        if sampled {
            #[cfg(windows)]
            {
                // Never count a cached queue read twice for a completed build.
                let after = confirmation.candidate.is_some().then(Instant::now);
                let read = tauri::async_runtime::block_on(crate::steam_update_client::read_transfers(after));
                let snapshot = read.ok().filter(|(s, _)| job.1.as_ref().is_none_or(|ticket| ticket.accepts(*s)));
                read_failed = snapshot.is_none();
                session = snapshot.as_ref().map(|(s, _)| *s);
                live = snapshot.and_then(|(_, items)| items.get(&job.0).cloned());
            }
            #[cfg(not(windows))]
            {
                session = None;
                live = live_transfer(job.0);
            }
            next_live = Instant::now() + LIVE_CHECK;
        }
        #[cfg(windows)]
        if let Some((attempt, reply, _control)) = fresh::observe(job.0, current, live.as_ref()) {
            // Serialize cancellation with this transfer's publisher. No stale
            // progress can recreate a row after the terminal event.
            let result = tauri::async_runtime::block_on(attempt.cancel(app, id));
            let failure = result.as_ref().err().map(|text| typed(text.as_str()));
            if let Some(state) = cancellation_terminal(failure.as_ref().map_or(Ok(()), |failure| Err(failure.code))) {
                job.finish_with(app, id, state, total, failure.as_ref());
                let _ = reply.send(result);
                return;
            }
            let _ = reply.send(result);
            next_live = Instant::now();
            continue;
        }
        // Steam sometimes replaces an ACF while committing. Confirm the same
        // installed build twice, after its download has left the live queue.
        let mut installed = current.filter(|m| sampled && live.is_none() && phase.is_none()
            && m.installed() && m.flags & 2048 == 0)
            .and_then(|m| steam::installed_build_at(job.0, path.as_deref()?).filter(|build| Some(*build) == m.build_id));
        if resumed.is_some() {
            let next = installed.and_then(|_| steam::transfer_revision(job.0, path.as_deref()?, &current?));
            if next.is_none() { installed = None; }
            if next != revision { confirmation.candidate = None; }
            revision = next;
        }
        if confirmation.settled(session, job.1.is_some(), installed) {
            let total = total.max(current.map_or(0, |m| m.to_download));
            if let Some(before) = &resumed {
                if revision.as_ref().is_some_and(|after| after.changed_from(before)) {
                    return publish_terminal(app, id, "done", total, None, true);
                }
                // A tentative update that rolled back must not inherit the
                // update flag on a successful terminal event.
                if before.new_build_pending() {
                    return job.finish(app, id, "untracked", total, None);
                }
            }
            return job.finish(app, id, "done", total, None);
        }
        if confirmation.candidate.is_some() {
            transfer_log.confirming(app, id, current.map(|m| m.flags));
            next_live = Instant::now();
        }
        let event = if let Some(now) = &live {
            if now.phase == "downloading" && now.total > 0 { total = now.total; }
            Some(Progress { id: id.into(), state: now.phase.into(), percent: now.percent,
                downloaded: now.downloaded, total: now.total, error: None, error_code: None })
        } else if let (Some(m), Some(phase)) = (current, phase) {
            if m.to_download > 0 { total = m.to_download; }
            Some(progress(id, &m, phase, phase == "paused" || steam_running(&mut sys)))
        } else { None };
        if let Some(event) = event {
            if !following && !job.begin_following() {
                return job.finish(app, id, "untracked", total, None);
            }
            following = true;
            last_record = Instant::now();
            let held = holds_queue(read_failed, &event.state, current, || install::queued_behind(id));
            if !held {
                transfer_log.observe(app, &event, current.map(|m| m.flags), live.as_ref());
            }
            let confirmed_phase = live.as_ref().filter(|now| !now.stopping).map(|now| now.phase);
            if job.1.as_ref().is_some_and(|ticket| !ticket.observe(confirmed_phase)) {
                next_live = Instant::now();
                std::thread::sleep(TICK);
                continue;
            }
            let position = live.as_ref().map(|now| now.position).unwrap_or_default();
            let controls = live.as_ref().is_some_and(|now| now.controllable);
            #[cfg(windows)]
            let candidate = controls && fresh::candidate(job.0);
            #[cfg(not(windows))]
            let candidate = false;
            let now = Instant::now();
            if !held && (now >= next_report || !install::steam_report_matches(&event, controls, position, candidate)) {
                install::publish_steam(app, event, controls, position);
                next_report = now + REPORT_INTERVAL;
            }
            if !held { install::show_phase(app, id, steam_verifying(live.as_ref(), current, phase).then_some(install::Phase::Verifying)); }
        }
        if following || job.1.is_some() {
            let wait = if following { RECORD_GRACE } else { CONFIRM_WAIT };
            if confirmation.lost(last_record, Instant::now(), session, sampled, wait) {
                let reason = if following { Code::SteamTransferLost } else { Code::SteamInstallUnconfirmed };
                return job.finish(app, id, "error", total, Some(reason));
            }
        } else if Instant::now() >= next_client_check {
            let running = steam_running(&mut sys);
            if saw_client && !running {
                return job.finish(app, id, "untracked", 0, None);
            }
            match unanswered(job.3, saw_client, last_record.elapsed()) {
                Some(Unanswered::LeftToSteam) => {
                    // The player closed Steam's window or left it open: nothing failed.
                    crate::log::info(&format!("Steam operation {}: no install started from Steam's own window", job.0));
                    return job.finish(app, id, "untracked", 0, None);
                }
                Some(Unanswered::Failed) => return job.finish(app, id, "error", 0, Some(Code::SteamInstallUnconfirmed)),
                None => {}
            }
            if !running && start.elapsed() >= STEAM_START {
                return job.finish(app, id, "error", 0, Some(Code::SteamClientUnavailable));
            }
            saw_client |= running;
            next_client_check = Instant::now() + CLIENT_CHECK;
        }
        std::thread::sleep(TICK);
    }
}

/// Request an installed title's pending update without opening a client window.
pub async fn start_update(app: &AppHandle, id: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        let appid = appid_of(id)?;
        if queue_updates(app, &[appid]).await?.contains(&appid) { return Ok(()); }
        Err(text(Code::SteamUpdateUnconfirmed))
    }
    #[cfg(not(windows))]
    {
        let _ = (app, id);
        Err(text(Code::SteamControlUnavailable))
    }
}

#[cfg(windows)]
pub async fn queue_updates(app: &AppHandle, appids: &[u32]) -> Result<Vec<u32>, String> {
    if appids.is_empty() { return Ok(Vec::new()); }
    let player = || crate::steam_access::verified_player(&app.state::<AppState>())?
        .ok_or_else(|| text(Code::SteamConfirmationRequired));
    let player_id = player()?;
    // Each submission sees the previous one's queue positions. Release this
    // lock as soon as the observers take over, even if a game stays paused.
    let _submit = SUBMIT.lock().await;
    if player()? != player_id { return Err(text(Code::SteamAccountChanged)); }
    let mut plans = BTreeMap::new();
    let mut requested = Vec::new();
    let mut started = Vec::new();
    let mut seen = BTreeSet::new();
    for &appid in appids {
        if appid == 0 || !seen.insert(appid) { continue; }
        let id = format!("{ID_PREFIX}{appid}");
        if install::updating(&id) { started.push(appid); continue; }
        let Some(path) = steam::manifest_path(appid) else { continue };
        let Some(before) = steam::read_title_manifest(appid, &path) else { continue };
        let Some(build) = before.build_id.filter(|id| *id != 0) else { continue };
        if before.flags & 4 == 0 || before.flags & 2048 != 0 { continue; }
        if before.transfer_phase().is_some() {
            follow_passive_update(app, appid, path, before);
            if install::updating(&id) { started.push(appid); }
            continue;
        }
        let flagged = before.flags == 6;
        if !flagged && before.flags != 4 { continue; }
        let pending = if flagged { steam::pending_update(appid) } else { steam::silently_outdated(appid) };
        if !pending.is_some_and(|(file, version)| file == path && version == build) {
            // A stale row may still be visible after Steam finished the update.
            // Retire it without starting Steam or claiming we installed a patch.
            if install::updating(&id) {
                started.push(appid);
            } else if steam::read_title_manifest(appid, &path).is_some_and(|record| record.flags == 4) {
                install::publish_update(app, Progress { id, state: "untracked".into(), ..Default::default() }, "steam");
                started.push(appid);
            }
            continue;
        }
        requested.push(appid);
        plans.insert(appid, (path, UpdateFrom { build, flagged }));
    }
    let response = crate::steam_update_client::queue_updates(&requested, player_id, |appid| {
        // A game can start while another submission waits for Steam to sign in.
        let id = format!("{ID_PREFIX}{appid}");
        if app.state::<AppState>().running.lock().unwrap().iter().any(|game| game.id == id) { return false; }
        if !crate::find_game(&app.state::<AppState>(), &id)
            .is_some_and(|game| game.source == "steam" && game.installed && !game.steam_license_revoked) {
            return false;
        }
        plans.get(&appid).is_some_and(|(path, from)| {
            steam::action_matches(appid, path, steam::InstalledAction::Update)
                && steam::read_title_manifest(appid, path).is_some_and(|record| from.requestable(&record))
        })
    }).await;
    if player()? != player_id { return Err(text(Code::SteamAccountChanged)); }
    // Steam may finish a small patch or start a scheduled update while
    // signing in, before it can reply to our request.
    started.extend(requested.into_iter().filter(|id| {
        if response.as_ref().is_ok_and(|ids| ids.contains(id)) { return true; }
        let Some((path, from)) = plans.get(id) else { return false; };
        steam::read_title_manifest(*id, path).is_some_and(|record| {
            from.done(&record) || record.flags & 4 != 0 && record.transfer_phase().is_some()
        })
    }));
    if started.is_empty() { response?; }
    let mut jobs = Vec::new();
    for &appid in &started {
        let Some((path, from)) = plans.remove(&appid) else { continue };
        let Some(job) = Transfer::claim(appid, Job::Following) else { continue };
        let id = format!("{ID_PREFIX}{appid}");
        install::publish_update(app, Progress { id: id.clone(), state: "pending".into(), ..Default::default() }, "steam");
        jobs.push((job, id, path, from, Instant::now(), None, Confirmation::new(), TransferLog::default()));
    }
    if jobs.is_empty() { return Ok(started); }
    let app = app.clone();
    std::thread::spawn(move || {
        let mut sys = System::new();
        while !jobs.is_empty() {
            let after = jobs.iter().any(|entry| entry.6.candidate.is_some()).then(Instant::now);
            let snapshot = tauri::async_runtime::block_on(crate::steam_update_client::read_transfers(after))
                .ok().filter(|(session, _)| session.for_player(player_id));
            let read_failed = snapshot.is_none();
            let session = snapshot.as_ref().map(|(session, _)| *session);
            let live = snapshot.map(|(_, items)| items).unwrap_or_default();
            let up = steam_running(&mut sys);
            jobs.retain_mut(|(job, id, path, from, seen, previous, confirmation, transfer_log)| {
                let current = steam::read_title_manifest(job.0, path);
                let phase = current.and_then(|m| m.transfer_phase());
                let installed = current.filter(|m| !live.contains_key(&job.0) && phase.is_none() && from.done(m)
                    && steam::installed_build_at(job.0, path).is_some_and(|build| Some(build) == m.build_id));
                if confirmation.settled(session, true, installed.and_then(|m| m.build_id)) {
                    publish_terminal(&app, id, "done", installed.map_or(0, |m| m.to_download), None, true);
                    return false;
                }
                if confirmation.candidate.is_some() {
                    transfer_log.confirming(&app, id, current.map(|m| m.flags));
                }
                let (event, position) = if let Some(now) = live.get(&job.0) {
                    (Progress { id: id.clone(), state: now.phase.into(), percent: now.percent,
                        downloaded: now.downloaded, total: now.total, error: None, error_code: None }, now.position)
                } else if let (Some(m), Some(phase)) = (current, phase) {
                    (progress(id, &m, phase, up), 0)
                } else if confirmation.lost(*seen, Instant::now(), session, true, STEAM_START) {
                    publish_terminal(&app, id, "error", 0, Some(&fail(Code::SteamUpdateUnconfirmed)), false);
                    return false;
                } else { return true };
                *seen = Instant::now();
                if holds_queue(read_failed, &event.state, current, || install::queued_behind(id)) { return true; }
                let controls = live.get(&job.0).is_some_and(|now| now.controllable);
                let key = (event.state.clone(), event.percent, event.downloaded, event.total, position, controls);
                transfer_log.observe(&app, &event, current.map(|m| m.flags), live.get(&job.0));
                if previous.as_ref() != Some(&key) {
                    *previous = Some(key);
                    install::publish_steam(&app, event, controls, position);
                }
                let verifying = steam_verifying(live.get(&job.0), current, phase);
                install::show_phase(&app, id, verifying.then_some(install::Phase::Verifying));
                true
            });
            if !jobs.is_empty() { std::thread::sleep(LIVE_CHECK); }
        }
    });
    Ok(started)
}

// A failed Downloads read does not promote an already queued title. Manifests
// can retain partial bytes, or lose their counters while a game is waiting.
fn holds_queue(read_failed: bool, state: &str, record: Option<Manifest>, queued: impl FnOnce() -> bool) -> bool {
    const ACTIVE_STEPS: u32 = 131_072 | 262_144 | 524_288 | 1_048_576 | 2_097_152 | 4_194_304;
    read_failed && matches!(state, "pending" | "downloading" | "installing")
        && record.is_some_and(|m| m.flags & ACTIVE_STEPS == 0) && queued()
}

#[test]
fn failed_reads_keep_queued_titles_without_hiding_a_confirmed_step() {
    for flags in [2, 1026, 1030] {
        let record = Some(Manifest { flags, ..Default::default() });
        for state in ["pending", "downloading", "installing"] {
            assert!(holds_queue(true, state, record, || true));
            assert!(!holds_queue(false, state, record, || true));
            assert!(!holds_queue(true, state, record, || false));
        }
        for state in ["paused", "done", "error", "canceled"] {
            assert!(!holds_queue(true, state, record, || true));
        }
        for bit in [131_072, 262_144, 524_288, 1_048_576, 2_097_152, 4_194_304] {
            let active = Some(Manifest { flags: flags | bit, ..Default::default() });
            assert!(!holds_queue(true, "pending", active, || true));
            assert!(!holds_queue(true, "downloading", active, || true));
            assert!(!holds_queue(true, "installing", active, || true));
        }
    }
}

fn needs_prompt(manifest: Option<Manifest>) -> bool {
    manifest.is_none_or(|m| !m.installed() && m.transfer_phase().is_none())
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SteamLibrary {
    pub(crate) location: String,
    pub(crate) free_bytes: Option<u64>,
    pub(crate) is_default: bool,
}

/// The Steam libraries a game can be installed into, for the install dialog. Steam itself
/// answers when its UI connection is open. Otherwise they are read from Steam's own list on
/// disk, so the dialog works on a PC whose Steam has no such connection.
pub(crate) async fn libraries() -> Result<Vec<SteamLibrary>, String> {
    #[cfg(windows)]
    {
        use crate::steam_update_client as client;
        // A closed Steam is started for this only when the install will need Steam anyway: with
        // Aster's own Steam session the download needs neither Steam nor its connection.
        if client::available() || client::reachable() && !crate::aurelia_steam::linked_now() {
            match client::installation::libraries().await {
                Ok(found) => return Ok(found),
                Err(error) => crate::failure::log("INFO", error.code, "Steam libraries: Steam didn't answer, reading its list on disk"),
            }
        }
        let found = tauri::async_runtime::spawn_blocking(|| steam::steam_root().map(|root| libraries_on_disk(&root)))
            .await.ok().flatten().unwrap_or_default();
        if found.is_empty() { return Err(text(Code::SteamNoLibrary)); }
        Ok(found)
    }
    #[cfg(not(windows))]
    { Err(text(Code::SteamNoLibrary)) }
}

/// Steam's libraries as `steamapps/libraryfolders.vdf` lists them, each with the room left on
/// its drive. A library on a drive that isn't connected now is left out: it can't take an install.
#[cfg(windows)]
fn libraries_on_disk(root: &std::path::Path) -> Vec<SteamLibrary> {
    use crate::store_game_operations::disk_space;
    // While Steam rewrites its list the file may not read whole: Steam's own folder is always one.
    let folders = steam::cancellation_libraries(root).unwrap_or_else(|| vec![root.to_path_buf()]);
    let own = root.to_string_lossy();
    let mut found: Vec<SteamLibrary> = Vec::new();
    for folder in folders {
        let apps = folder.join("steamapps");
        if !folder.is_absolute() || !apps.is_dir() { continue; }
        let location = folder.to_string_lossy().into_owned();
        // The registry and the list can spell Steam's own folder with different capitals.
        if found.iter().any(|known| known.location.eq_ignore_ascii_case(&location)) { continue; }
        let is_default = location.eq_ignore_ascii_case(&own);
        found.push(SteamLibrary { free_bytes: disk_space::available(&apps, None), is_default, location });
    }
    found
}

#[cfg(all(windows, test))]
#[test]
fn the_install_dialog_reads_steams_libraries_from_its_list_on_disk() {
    let base = std::env::temp_dir().join(format!("aster-steam-libraries-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (root, second, unplugged) = (base.join("Steam"), base.join("Games").join("SteamLibrary"), base.join("Gone"));
    for folder in [&root, &second] { std::fs::create_dir_all(folder.join("steamapps")).unwrap(); }
    let quoted = |path: &std::path::Path| path.to_string_lossy().replace('\\', "\\\\");
    // The shape Steam writes: numbered entries, each with its path and the games it holds.
    let list = format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t\t\"label\"\t\t\"\"\n\t\t\"contentid\"\t\t\"42\"\n\t\t\"totalsize\"\t\t\"0\"\n\t\t\"apps\"\n\t\t{{\n\t\t\t\"228980\"\t\t\"437\"\n\t\t}}\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t\t\"apps\"\n\t\t{{\n\t\t}}\n\t}}\n\t\"2\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
        quoted(&root).to_uppercase(), quoted(&second), quoted(&unplugged));
    std::fs::write(root.join("steamapps").join("libraryfolders.vdf"), list).unwrap();
    let found = libraries_on_disk(&root);
    let places: Vec<_> = found.iter().map(|library| (library.location.to_lowercase(), library.is_default)).collect();
    assert_eq!(places, [(root.to_string_lossy().to_lowercase(), true), (second.to_string_lossy().to_lowercase(), false)]);
    assert!(found.iter().all(|library| library.free_bytes.is_some()), "each library says how much room is left");
    // A list that can't be read still leaves Steam's own folder to install into.
    std::fs::write(root.join("steamapps").join("libraryfolders.vdf"), "\"libraryfolders\" { \"0\" {").unwrap();
    let alone = libraries_on_disk(&root);
    assert_eq!(alone.len(), 1);
    assert!(alone[0].is_default && alone[0].location == root.to_string_lossy());
    // No Steam folder at all: nothing to offer.
    assert!(libraries_on_disk(&unplugged).is_empty());
    std::fs::remove_dir_all(&base).unwrap();
}

pub(crate) async fn continue_transfer(id: &str) -> Result<(), String> {
    let appid = appid_of(id)?;
    #[cfg(windows)]
    {
        if let Some(reply) = queue::resume(appid, id)? {
            return reply.await.map_err(|_| text(Code::SteamBusy))?;
        }
        let _control = fresh::control(appid)?;
        crate::steam_update_client::continue_transfer(appid).await
    }
    #[cfg(not(windows))]
    { let _ = appid; Err("Steam is unavailable".into()) }
}

pub(crate) enum Submission {
    Submitted,
    Canceled,
    /// No wizard request was sent. The ticket stays at the head of the queue.
    Deferred,
}

/// How a new install reaches the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// Aster's own Steam session downloads the game: no Steam window, no Steam connection.
    Direct,
    /// Steam's install wizard, answered through Steam's UI connection.
    Wizard,
    /// `steam://install/<appid>`: Steam asks in its own window and Aster follows the result.
    Handoff,
}

/// Aster never switches Steam's UI connection on. Where it is missing, the install goes through
/// Aster's own Steam session when one is signed in, and otherwise to Steam itself.
fn install_route(own_session: bool, connection: bool) -> Route {
    if own_session { Route::Direct } else if connection { Route::Wizard } else { Route::Handoff }
}

/// A wizard that never got to ask Steam (no connection after all, or Steam didn't open) leaves the
/// install to Steam's own window. Any answer from Steam, a refusal included, is final.
fn wizard_unreachable(reason: Code) -> bool {
    matches!(reason, Code::SteamControlUnavailable | Code::SteamClientUnavailable)
}

/// What to make of an install nobody has confirmed yet.
#[derive(Debug, PartialEq, Eq)]
enum Unanswered {
    /// Handed to Steam's own window and never started there: the player's choice, not a failure.
    LeftToSteam,
    Failed,
}

fn unanswered(handed: bool, saw_client: bool, waited: Duration) -> Option<Unanswered> {
    if !saw_client { return None; }
    if handed { (waited >= HANDED_WAIT).then_some(Unanswered::LeftToSteam) }
    else { (waited >= CONFIRM_WAIT).then_some(Unanswered::Failed) }
}

#[test]
fn an_install_never_needs_steams_connection_switched_on() {
    // Aster's own session comes first, with or without the connection.
    assert_eq!(install_route(true, true), Route::Direct);
    assert_eq!(install_route(true, false), Route::Direct);
    // Without it, the wizard only where Steam already offers the connection.
    assert_eq!(install_route(false, true), Route::Wizard);
    assert_eq!(install_route(false, false), Route::Handoff);
    // Only a wizard that never reached Steam is handed over; what Steam answered stands.
    assert!(wizard_unreachable(Code::SteamControlUnavailable) && wizard_unreachable(Code::SteamClientUnavailable));
    for answered in [Code::SteamBusy, Code::SteamDiskFull, Code::SteamNoLibrary, Code::SteamAccountChanged,
        Code::SteamConfirmationRequired, Code::SteamInstallUnconfirmed, Code::SteamLicenseUnverified, Code::Unclassified] {
        assert!(!wizard_unreachable(answered), "{answered}");
    }
}

#[test]
fn an_install_left_in_steams_own_window_ends_quietly() {
    let second = Duration::from_secs(1);
    assert_eq!(unanswered(true, false, HANDED_WAIT * 2), None);
    assert_eq!(unanswered(false, false, CONFIRM_WAIT * 2), None);
    assert_eq!(unanswered(false, true, CONFIRM_WAIT - second), None);
    assert_eq!(unanswered(false, true, CONFIRM_WAIT), Some(Unanswered::Failed));
    // The player gets the time to read and answer Steam's window.
    assert_eq!(unanswered(true, true, CONFIRM_WAIT), None);
    assert_eq!(unanswered(true, true, HANDED_WAIT - second), None);
    assert_eq!(unanswered(true, true, HANDED_WAIT), Some(Unanswered::LeftToSteam));
}

/// Without Steam's UI connection Aster can't answer Steam's install wizard, and it never turns
/// that connection on. Steam installs the game from its own window, opened with the address
/// every launcher uses for this (Playnite and Lutris do the same), brought in front and driven
/// with the pad like any other store window. Aster follows the game's record from there.
fn hand_over(app: &AppHandle, id: &str, mut job: Transfer, appid: u32) {
    drop(job.1.take());
    if job.detach_pending() { return job.finish(app, id, "canceled", 0, None); }
    job.3 = true;
    crate::log::info(&format!("Steam operation {appid}: install handed to Steam's own window"));
    #[cfg(windows)]
    crate::launcher::follow_client_window(app, &["steamwebhelper.exe", "steam.exe"], Duration::from_secs(90));
    if let Err(error) = crate::launcher::open_external(&format!("steam://install/{appid}")) {
        crate::failure::warn(Code::SteamClientUnavailable, &format!("Steam operation {appid}: Steam's install address didn't open: {error}"));
        return job.finish(app, id, "error", 0, Some(Code::SteamClientUnavailable));
    }
    install::publish(app, Progress { id: id.to_owned(), state: "client".into(), ..Default::default() });
    follow(app, id, job, None, None, None)
}

fn submit(app: &AppHandle, job: &Transfer, location: Option<String>, session: TransferSession) -> Result<Submission, Failure> {
    #[cfg(windows)]
    {
        let mut attempt = None;
        let result = tauri::async_runtime::block_on(crate::steam_update_client::installation::install(
            app, session, job.0, location.clone(), &job.2, || {
                attempt = location.as_deref().and_then(|root| fresh::Attempt::before(job.0, root));
            }, |begin| job.begin_following_if(begin),
        ));
        // A lost submission may still be observed, but never owned.
        if matches!(&result, Ok(Submission::Submitted)) {
            if let Some(attempt) = attempt { attempt.register(); }
        }
        result
    }
    #[cfg(not(windows))]
    { let _ = (app, job, location, session); Err(fail(Code::SteamControlUnavailable)) }
}

#[derive(Debug, PartialEq, Eq)]
enum StartAction {
    Ignore,
    Follow,
    Submit,
    MissingLocation,
}

fn start_action(already_installed: bool, requested: bool, manifest: Option<Manifest>) -> StartAction {
    if already_installed && !manifest.is_some_and(|m| m.transfer_phase().is_some()) {
        StartAction::Ignore
    } else if already_installed || !needs_prompt(manifest) {
        StartAction::Follow
    } else if requested {
        StartAction::Submit
    } else {
        StartAction::MissingLocation
    }
}

fn installation_player(requested: bool, player: Option<u32>) -> Result<Option<std::num::NonZeroU32>, String> {
    if !requested { return Ok(None); }
    player.and_then(std::num::NonZeroU32::new).map(Some)
        .ok_or_else(|| text(Code::SteamConfirmationRequired))
}

/// Reserve the requested order before workers touch the disks. A restored
/// transfer has no destination choice and must never submit a new install.
pub fn start(app: &AppHandle, id: &str, already_installed: bool, location: Option<String>, player: Option<u32>) -> Result<(), String> {
    let appid = appid_of(id)?;
    let requested = !already_installed && location.as_ref().is_some_and(|root| !root.is_empty());
    let player = installation_player(requested, player)?;
    let Some(mut job) = Transfer::claim(appid, if requested { Job::Waiting } else { Job::Following }) else { return Ok(()) };
    if let Some(player) = player {
        job.1 = Some(queue::Ticket::enqueue(app, appid, id, player));
    }
    let (app, id) = (app.clone(), id.to_owned());
    std::thread::spawn(move || {
        let path = steam::manifest_path(appid);
        let manifest = path.as_deref().and_then(|path| steam::read_title_manifest(appid, path));
        match start_action(already_installed, requested, manifest) {
            StartAction::Ignore => return,
            StartAction::MissingLocation => return job.finish(&app, &id, "error", 0, Some(Code::SteamNoLibrary)),
            StartAction::Follow => {
                // Steam already owns this transfer. Never turn a withdrawn
                // request into a new observer.
                if requested {
                    if !queue::withdraw(&app, appid) {
                        return job.finish(&app, &id, "canceled", 0, None);
                    }
                    drop(job.1.take());
                    if !job.begin_following() {
                        return job.finish(&app, &id, "untracked", 0, None);
                    }
                }
                let resumed = publish_follow(&app, &id, appid, path.as_deref(), manifest.filter(|_| already_installed));
                #[cfg(windows)]
                let path = if !requested && !already_installed && manifest.is_some_and(|m| m.downloading()) {
                    steam::steam_root().and_then(|root| {
                        steam::restored_download(&root, appid, path.as_deref()?, || {
                            tauri::async_runtime::block_on(crate::steam_update_client::installation::active_library(appid))
                        })
                    }).or(path)
                } else { path };
                return follow(&app, &id, job, path, manifest, resumed);
            }
            StartAction::Submit => {}
        }
        // A request for a new install always comes with its verified player.
        let Some(player) = player else { return job.finish(&app, &id, "error", 0, Some(Code::SteamConfirmationRequired)) };
        #[cfg(windows)]
        let connection = || crate::steam_update_client::connection_expected();
        #[cfg(not(windows))]
        let connection = || true;
        #[cfg(windows)]
        let own_session = crate::aurelia_steam::linked();
        #[cfg(not(windows))]
        let own_session = false;
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut route = install_route(own_session, connection());
        // A new install goes through Aurelia when its Steam session is set up: no Steam window,
        // no place in Steam's queue. Steam's own install stays for everything Aurelia declines
        // before writing a file.
        #[cfg(windows)]
        if route == Route::Direct {
            // Leave Steam's queue to the installs that need it while this one downloads.
            drop(job.1.take());
            if job.detach_pending() { return job.finish(&app, &id, "canceled", 0, None); }
            let root = location.clone().unwrap_or_default();
            match crate::aurelia_steam::install(&app, &id, appid, &root, player.get(), &job.2) {
                crate::aurelia_steam::Outcome::Installed(total) => return job.finish(&app, &id, "done", total, None),
                crate::aurelia_steam::Outcome::Canceled => return job.finish(&app, &id, "canceled", 0, None),
                crate::aurelia_steam::Outcome::Failed(error) => return job.finish_with(&app, &id, "error", 0, Some(&typed(error))),
                crate::aurelia_steam::Outcome::Unavailable(_) => {
                    if job.detach_pending() { return job.finish(&app, &id, "canceled", 0, None); }
                    route = install_route(false, connection());
                    if route == Route::Wizard { job.1 = Some(queue::Ticket::enqueue(&app, appid, &id, player)); }
                }
            }
        }
        if route == Route::Wizard {
            let Some(ticket) = job.1.as_ref() else { return job.finish(&app, &id, "untracked", 0, None) };
            let root = location.unwrap_or_default();
            let selected = PathBuf::from(&root).join("steamapps").join(format!("appmanifest_{appid}.acf"));
            match ticket.submit(&job, &id, root) {
                Ok(Submission::Canceled) => return job.finish(&app, &id, "canceled", 0, None),
                Ok(_) => return follow(&app, &id, job, Some(selected), None, None),
                Err(error) => {
                    if job.detach_pending() {
                        return job.finish(&app, &id, "untracked", 0, None);
                    }
                    // A reply may be lost after the client queued the request.
                    // Adopt only a record for this title, never repeat the command.
                    let changed = ticket.player_changed();
                    if !changed && !(needs_prompt(steam::read_title_manifest(appid, &selected)) && live_transfer(appid).is_none()) {
                        return follow(&app, &id, job, Some(selected), None, None);
                    }
                    // Nothing was sent and nothing started: Steam's own window can still install it.
                    if changed || !wizard_unreachable(error.code) {
                        return job.finish_with(&app, &id, "error", 0, Some(&error));
                    }
                    crate::failure::log("INFO", error.code, &format!("Steam operation {appid}: the wizard never reached Steam"));
                }
            }
        }
        hand_over(&app, &id, job, appid);
    });
    Ok(())
}

#[test]
fn new_installation_requires_a_verified_player_but_observation_does_not() {
    assert!(installation_player(true, None).is_err());
    assert!(installation_player(true, Some(0)).is_err());
    assert_eq!(installation_player(true, Some(17)).unwrap().unwrap().get(), 17);
    assert_eq!(installation_player(false, None), Ok(None));
    assert_eq!(installation_player(false, Some(17)), Ok(None));
}

fn launch_waiting_for_confirmation(id: &str) -> bool {
    #[cfg(windows)]
    {
        crate::launch_curtain::watching(id)
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        false
    }
}

/// A normal play request can make Steam start an update. Observe only after its title record
/// reports a transfer, and let Steam continue its original play request after installation.
pub fn observe_launch(app: &AppHandle, id: &str) {
    let Ok(appid) = appid_of(id) else { return };
    let Some(probe) = Probe::claim(appid) else { return };
    let (app, id) = (app.clone(), id.to_owned());
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut path = None;
        while start.elapsed() < MAX_LAUNCH_PROBE {
            let confirming = launch_waiting_for_confirmation(&id);
            if start.elapsed() >= STEAM_START && !confirming {
                return;
            }
            if let Some(m) = manifest_at(appid, &mut path).filter(|m| m.transfer_phase().is_some()) {
                if let Some(job) = Transfer::claim(appid, Job::Following) {
                    drop(probe);
                    let resumed = publish_follow(&app, &id, appid, path.as_deref(), Some(m));
                    follow(&app, &id, job, path, Some(m), resumed);
                }
                return;
            }
            if !confirming && app.state::<AppState>().running.lock().unwrap().iter().any(|game| game.id == id && game.detected) {
                return;
            }
            std::thread::sleep(TICK);
        }
    });
}

// UpdateRequired can also appear during repair. It permits observation,
// but does not by itself establish that the game is being updated.
fn resuming_update(m: Manifest) -> bool {
    const INSTALLED_AND_OUTDATED: u32 = 4 | 2;
    const REPAIR_OR_REMOVAL: u32 = 32 | 128 | 131_072 | 2048;
    m.flags & INSTALLED_AND_OUTDATED == INSTALLED_AND_OUTDATED
        && m.flags & REPAIR_OR_REMOVAL == 0
        && m.build_id.is_some_and(|build| build != 0)
        && m.transfer_phase().is_some()
}

fn publish_follow(app: &AppHandle, id: &str, appid: u32, path: Option<&std::path::Path>,
    installed: Option<Manifest>) -> Option<steam::TransferRevision> {
    let revision = installed.filter(|m| resuming_update(*m))
        .and_then(|m| steam::transfer_revision(appid, path?, &m));
    let pending = Progress { id: id.into(), state: "pending".into(), ..Default::default() };
    if revision.as_ref().is_some_and(|record| record.new_build_pending()) {
        install::publish_update(app, pending, "steam");
    } else {
        install::publish(app, pending);
    }
    revision
}

#[test]
fn resumed_updates_exclude_repairs_and_new_downloads() {
    let active = |flags| resuming_update(Manifest {
        flags, build_id: Some(12), to_download: 100, downloaded: Some(42), to_stage: 300, staged: 0,
    });
    let download = 1_048_576;
    assert!(active(6 | download));
    assert!(active(6 | 512));
    for flags in [2 | download, 4 | download, 6 | 131_072, 4 | 131_072, 6 | 2048 | download,
        6 | 32 | download, 6 | 128 | download, 6, 4, 2052] {
        assert!(!active(flags));
    }
}

/// Observe a Steam-started update from its manifest without talking to the client.
pub(crate) fn follow_passive_update(app: &AppHandle, appid: u32, path: PathBuf, manifest: Manifest) {
    let Some(job) = Transfer::claim(appid, Job::Following) else { return; };
    let app = app.clone();
    let id = format!("{ID_PREFIX}{appid}");
    let resumed = publish_follow(&app, &id, appid, Some(&path), Some(manifest));
    std::thread::spawn(move || follow(&app, &id, job, Some(path), Some(manifest), resumed));
}

/// Before dispatch, stop waiting. Once Steam owns the transfer, pause
/// only that title and let the existing observer report its new state.
pub async fn cancel(app: &AppHandle, id: &str) -> Result<(), String> {
    let appid = appid_of(id)?;
    #[cfg(windows)]
    if crate::aurelia_steam::cancel(appid) { return Ok(()); }
    if queue::withdraw_resume(app, appid) { return Ok(()); }
    {
        let mut jobs = JOBS.lock().unwrap();
        if let Some(job) = jobs.get_mut(&appid) {
            if *job == Job::Waiting || *job == Job::Detached {
                *job = Job::Detached;
                queue::CHANGED.notify_all();
                return Ok(());
            }
        }
    }
    #[cfg(windows)]
    {
        let _control = fresh::control(appid)?;
        crate::steam_update_client::pause_transfer(appid).await
    }
    #[cfg(not(windows))]
    { Err(text(Code::SteamControlUnavailable)) }
}

pub(crate) fn cancelable(id: &str) -> bool {
    #[cfg(windows)]
    { appid_of(id).is_ok_and(|appid| queue::waiting(appid) || fresh::cancelable(appid)) }
    #[cfg(not(windows))]
    { let _ = id; false }
}

pub(crate) fn can_request_cancellation(app: &AppHandle, id: &str) -> bool {
    #[cfg(windows)]
    {
        let Ok(appid) = appid_of(id) else { return false };
        let state = app.state::<AppState>();
        if let Some(local) = queue::withdrawal(appid) {
            return local.verify(&state).is_ok();
        }
        crate::steam_access::verify(&state).is_ok() && fresh::cancelable(appid)
    }
    #[cfg(not(windows))]
    { let _ = (app, id); false }
}

pub(crate) fn withdrawal_id(app: &AppHandle, id: &str) -> Option<String> {
    let local = queue::withdrawal(appid_of(id).ok()?)?;
    local.verify(&app.state::<AppState>()).ok()?;
    Some(local.reference())
}

pub(crate) async fn cancel_fresh(app: &AppHandle, id: &str, queued_only: bool, withdrawal: Option<&str>) -> Result<(), String> {
    #[cfg(windows)]
    {
        let appid = appid_of(id)?;
        if queued_only {
            let stale = "Steam hasn't confirmed the cancellation. Check the download status.";
            let local = queue::withdrawal(appid).ok_or(stale)?;
            if withdrawal != Some(local.reference().as_str()) { return Err(stale.into()); }
            local.verify(&app.state::<AppState>())?;
            return local.take(app).then_some(()).ok_or_else(|| stale.into());
        }
        if withdrawal.is_some() { return Err(text(Code::SteamBusy)); }
        crate::steam_access::verify(&app.state::<AppState>())?;
        if queue::waiting(appid) { return Err(text(Code::SteamBusy)); }
        fresh::request(appid).await
    }
    #[cfg(not(windows))]
    { let _ = (app, id, queued_only, withdrawal); Err(text(Code::SteamControlUnavailable)) }
}

/// Aster ids of the Steam downloads or updates Steam has already queued or started.
pub fn under_way() -> Vec<String> {
    steam::downloading().into_iter().map(|appid| format!("{ID_PREFIX}{appid}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_loss_requires_a_stable_readable_queue_or_the_deadline() {
        let mut check = Confirmation::new();
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        assert!(!check.lost(start, at(1), Some(10), true, RECORD_GRACE));
        assert!(!check.lost(start, at(20), None, true, RECORD_GRACE));
        assert!(!check.lost(start, at(40), Some(10), true, RECORD_GRACE));
        assert!(!check.lost(start, at(59), Some(11), true, RECORD_GRACE));
        assert!(!check.lost(start, at(79), Some(11), false, RECORD_GRACE));
        assert!(check.lost(start, at(80), Some(11), true, RECORD_GRACE));
        assert!(!check.lost(at(81), at(82), Some(11), true, RECORD_GRACE));
        assert!(!check.lost(start, at(119), None, true, RECORD_GRACE));
        assert!(check.lost(start, at(120), None, true, RECORD_GRACE));
    }

    #[test]
    fn update_and_first_confirmation_keep_their_full_wait_after_reconnection() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut check = Confirmation::new();
        assert!(!check.lost(start, at(1), Some(1), true, STEAM_START));
        assert!(!check.lost(start, at(100), Some(1), true, STEAM_START));
        assert!(!check.lost(start, at(118), None, true, STEAM_START));
        assert!(!check.lost(start, at(120), Some(2), true, STEAM_START));
        assert!(!check.lost(start, at(139), Some(2), true, STEAM_START));
        assert!(check.lost(start, at(140), Some(3), true, STEAM_START));
    }

    #[test]
    fn completion_does_not_cross_a_failed_read_restart_or_build_change() {
        let mut check = Confirmation::new();
        assert!(!check.settled(None, true, Some(7)));
        assert!(!check.settled(None, true, Some(7)));
        assert!(!check.settled(Some(1), true, Some(7)));
        assert!(!check.settled(None, true, Some(7)));
        assert!(!check.settled(Some(1), true, Some(7)));
        assert!(!check.settled(Some(2), true, Some(7)));
        assert!(!check.settled(Some(2), true, None));
        assert!(!check.settled(Some(2), true, Some(7)));
        assert!(!check.settled(Some(2), true, Some(8)));
        assert!(check.settled(Some(2), true, Some(8)));
        // A passive observer without a client channel can still use the manifest.
        assert!(!check.settled(None, false, Some(9)));
        assert!(check.settled(None, false, Some(9)));
    }

    const STARTED: Manifest = Manifest { flags: 1026, build_id: Some(21), to_download: 400, downloaded: Some(100), to_stage: 800, staged: 200 };

    #[cfg(windows)]
    #[test]
    fn only_a_confirmed_removal_retires_the_transfer() {
        assert_eq!(cancellation_terminal(Ok(())), Some("canceled"));
        // What the cancel of a fresh install answers when Steam removed the game but files may remain.
        assert_eq!(cancellation_terminal(Err(typed(fresh::RESIDUE).code)), Some("untracked"));
        assert_eq!(cancellation_terminal(Err(Code::SteamBusy)), None);
        assert_eq!(cancellation_terminal(Err(Code::Unclassified)), None);
    }

    #[test]
    fn applying_files_never_falls_back_to_download_bytes() {
        for (m, running) in [
            (Manifest { to_stage: 0, ..STARTED }, true),
            (Manifest { staged: 0, ..STARTED }, true),
            (STARTED, false),
        ] {
            let item = progress("steam:1", &m, "installing", running);
            assert_eq!((item.downloaded, item.total), (0, 0));
        }
        let item = progress("steam:1", &STARTED, "installing", true);
        assert_eq!((item.downloaded, item.total), (200, 800));
    }

    #[test]
    fn a_requested_update_completes_only_on_an_installed_new_build() {
        let installed = Manifest { flags: 4, ..STARTED };
        assert!(installed.updated_from(20));
        assert!(!installed.updated_from(21));
        assert!(!STARTED.updated_from(20));
        assert!(!(Manifest { build_id: None, ..installed }).updated_from(20));
    }

    #[test]
    fn a_flagged_update_of_a_shared_part_completes_with_the_same_build() {
        // 9 Dec: twenty Ubisoft games took the same 174 MB and kept their build numbers.
        let installed = Manifest { flags: 4, ..STARTED };
        let still_flagged = Manifest { flags: 6, ..STARTED };
        assert!(UpdateFrom { build: 21, flagged: true }.done(&installed));
        assert!(!UpdateFrom { build: 21, flagged: true }.done(&still_flagged));
        assert!(!UpdateFrom { build: 21, flagged: false }.done(&installed));
        assert!(UpdateFrom { build: 20, flagged: false }.done(&installed));
    }

    #[test]
    fn only_a_matching_pending_update_can_be_submitted_or_completed() {
        let flagged = UpdateFrom { build: 21, flagged: true };
        let silent = UpdateFrom { build: 21, flagged: false };
        let record = |flags| Manifest { flags, ..STARTED };
        assert!(flagged.requestable(&record(6)));
        assert!(silent.requestable(&record(6)));
        assert!(silent.requestable(&record(4)));
        assert!(!flagged.requestable(&record(4)));
        assert!(!flagged.requestable(&Manifest { build_id: Some(22), ..record(6) }));
        for flags in [4 | 512, 6 | 512, 4 | 256, 4 | 2048, 4 | 4_194_304, 2] {
            assert!(!flagged.requestable(&record(flags)));
            assert!(!silent.requestable(&record(flags)));
            assert!(!flagged.done(&record(flags)));
        }
        assert!(flagged.done(&record(4)));
        assert!(!silent.done(&record(4)));
    }

    #[test]
    fn delayed_manifest_never_converts_recovery_into_a_new_request() {
        let installed = Some(Manifest { flags: 4, ..STARTED });
        assert_eq!(start_action(false, true, None), StartAction::Submit);
        assert_eq!(start_action(false, false, None), StartAction::MissingLocation);
        for requested in [false, true] {
            assert_eq!(start_action(true, requested, None), StartAction::Ignore);
            assert_eq!(start_action(true, requested, installed), StartAction::Ignore);
            assert_eq!(start_action(false, requested, installed), StartAction::Follow);
            assert_eq!(start_action(false, requested, Some(STARTED)), StartAction::Follow);
            assert_eq!(start_action(true, requested, Some(STARTED)), StartAction::Follow);
        }
    }

    #[test]
    fn does_not_resubmit_an_existing_transfer_or_installation() {
        assert!(needs_prompt(None));
        assert!(!needs_prompt(Some(STARTED)));
        assert!(!needs_prompt(Some(Manifest { flags: 4, ..STARTED })));
    }

    #[test]
    fn reads_app_ids() {
        assert_eq!(appid_of("steam:105600"), Ok(105600));
        assert!(appid_of("gamepass:9NBLGGH").is_err());
        assert!(appid_of("steam:0").is_err());
        assert!(appid_of("steam:1 & calc").is_err());
    }

    #[test]
    fn reports_the_exact_title_counter_instead_of_scaled_disk_writes() {
        let manifest = Manifest { downloaded: Some(130), ..STARTED };
        let p = progress("steam:1", &manifest, "downloading", true);
        assert_eq!((p.state.as_str(), p.percent, p.downloaded, p.total), ("downloading", 32.5, 130, 400));
    }

    #[test]
    fn uses_the_correct_counter_for_each_transfer_phase() {
        let manifest = Manifest { downloaded: None, staged: 400, ..STARTED };
        let p = progress("steam:1", &manifest, "installing", true);
        assert_eq!((p.state.as_str(), p.percent, p.downloaded, p.total), ("installing", 50.0, 400, 800));
        assert_eq!(progress("steam:1", &STARTED, "downloading", false).state, "paused");
        assert_eq!(progress("steam:1", &STARTED, "downloading", true).state, "downloading");
    }

    #[test]
    fn an_install_and_a_launch_cannot_both_own_the_same_transfer() {
        let id = u32::MAX;
        let first = Transfer::claim(id, Job::Waiting).unwrap();
        assert!(Transfer::claim(id, Job::Following).is_none());
        assert!(first.begin_following());
        assert!(!first.detach_pending());
        drop(first);
        assert!(Transfer::claim(id, Job::Following).is_some());
    }
    #[test]
    fn a_duplicate_probe_cannot_release_another_launch() {
        let appid = u32::MAX - 1;
        let first = Probe::claim(appid).unwrap();
        assert!(Probe::claim(appid).is_none());
        assert!(Probe::claim(appid).is_none());
        drop(first);
        assert!(Probe::claim(appid).is_some());
    }
}
