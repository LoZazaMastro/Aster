//! A temporary system power request, backed by fresh Steam download bytes.
use std::collections::HashMap;
use std::fs;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

use sysinfo::System;
use tauri::{AppHandle, Manager};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Power::{PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest};
use windows_sys::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT};

use crate::library::steam::{self, Manifest};
use crate::steam_install::steam_running;
use crate::store::AppState;

const POLL: Duration = Duration::from_secs(3);
const STALE_AFTER: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Bytes {
    downloaded: u64,
    total: u64,
}

impl Bytes {
    fn from_manifest(manifest: Manifest) -> Option<Self> {
        let downloaded = manifest.downloaded?;
        let total = manifest.to_download;
        (manifest.transfer_phase() == Some("downloading") && downloaded < total)
            .then_some(Self { downloaded, total })
    }
}

struct Observation {
    bytes: Bytes,
    advanced_at: Option<Instant>,
}

#[derive(Default)]
struct TransferActivity(HashMap<PathBuf, Observation>);

impl TransferActivity {
    fn observe(&mut self, at: Instant, samples: impl Iterator<Item = (PathBuf, Bytes)>) -> Option<Instant> {
        let previous = std::mem::take(&mut self.0);
        let mut latest_deadline = None;
        for (path, bytes) in samples {
            let advanced_at = previous.get(&path).and_then(|old| {
                if old.bytes.total != bytes.total || old.bytes.downloaded > bytes.downloaded { return None; }
                if old.bytes.downloaded < bytes.downloaded { Some(at) } else { old.advanced_at }
            });
            self.0.insert(path, Observation { bytes, advanced_at });
            if let Some(deadline) = advanced_at.map(|time| time + STALE_AFTER).filter(|time| *time > at) {
                latest_deadline = latest_deadline.max(Some(deadline));
            }
        }
        latest_deadline
    }
}

struct ManifestSample {
    stamp: Option<(SystemTime, u64)>,
    bytes: Option<Bytes>,
}

#[derive(Default)]
struct SteamManifests(HashMap<PathBuf, ManifestSample>);

impl SteamManifests {
    fn sample(&mut self) -> Vec<(PathBuf, Bytes)> {
        let previous = std::mem::take(&mut self.0);
        steam::app_manifest_locations().into_iter().filter_map(|(_, path)| {
            let metadata = fs::metadata(&path).ok()?;
            let stamp = metadata.modified().ok().map(|time| (time, metadata.len()));
            let bytes = match previous.get(&path) {
                Some(sample) if stamp.is_some() && sample.stamp == stamp => sample.bytes,
                _ => steam::read_manifest(&path).and_then(Bytes::from_manifest),
            };
            self.0.insert(path.clone(), ManifestSample { stamp, bytes });
            bytes.map(|bytes| (path, bytes))
        }).collect()
    }
}

struct SystemRequest(OwnedHandle);

impl SystemRequest {
    fn acquire() -> Option<Self> {
        let mut reason: Vec<u16> = "Aster is monitoring an active Steam download\0".encode_utf16().collect();
        // The current REASON_CONTEXT version is zero.
        let mut context = REASON_CONTEXT { Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING, ..Default::default() };
        context.Reason.SimpleReasonString = reason.as_mut_ptr();
        let handle = unsafe { PowerCreateRequest(&context) };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() { return None; }
        let request = unsafe { OwnedHandle::from_raw_handle(handle) };
        if unsafe { PowerSetRequest(request.as_raw_handle(), PowerRequestSystemRequired) } == 0 { return None; }
        Some(Self(request))
    }
}

impl Drop for SystemRequest {
    fn drop(&mut self) {
        unsafe { PowerClearRequest(self.0.as_raw_handle(), PowerRequestSystemRequired); }
    }
}

enum Message {
    Activity(Option<Instant>),
    Stop,
}

enum Sampler { Refresh, Stop }

struct SenderState {
    lease: Sender<Message>,
    sampler: Sender<Sampler>,
    enabled: AtomicBool,
}

fn wait_for_sample(messages: &Receiver<Sampler>, polling: bool) -> bool {
    if polling {
        matches!(messages.recv_timeout(POLL), Ok(Sampler::Refresh) | Err(RecvTimeoutError::Timeout))
    } else {
        matches!(messages.recv(), Ok(Sampler::Refresh))
    }
}

fn enabled(app: &AppHandle) -> bool {
    app.state::<AppState>().user.lock().is_ok_and(|user| {
        user.settings.aster.as_ref().and_then(|settings| settings.get("keepAwakeForSteamDownloads"))
            .and_then(|setting| setting.as_bool()).unwrap_or(false)
    })
}

// Own expiry on a separate thread so a slow Steam library drive cannot keep Windows awake.
fn hold_requests<R>(messages: Receiver<Message>, enabled: impl Fn() -> bool, acquire: impl Fn() -> Option<R>) {
    let mut request = None;
    let mut deadline: Option<Instant> = None;
    loop {
        let message = match deadline {
            Some(until) => messages.recv_timeout(until.saturating_duration_since(Instant::now())),
            None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match message {
            Ok(Message::Activity(Some(until))) if until > Instant::now() && enabled() => {
                if request.is_none() { request = acquire(); }
                deadline = request.as_ref().map(|_| until);
            }
            Ok(Message::Activity(_)) | Err(RecvTimeoutError::Timeout) => {
                request = None;
                deadline = None;
            }
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

pub(crate) fn watch(app: &AppHandle) {
    let (sender, messages) = mpsc::channel();
    let (sampler, controls) = mpsc::channel();
    app.manage(SenderState { lease: sender.clone(), sampler, enabled: AtomicBool::new(enabled(app)) });
    let request_app = app.clone();
    std::thread::spawn(move || hold_requests(messages, || enabled(&request_app), SystemRequest::acquire));

    let app = app.clone();
    std::thread::spawn(move || {
        let mut sys = System::new();
        let mut manifests = SteamManifests::default();
        let mut activity = TransferActivity::default();
        loop {
            let polling = enabled(&app);
            let deadline = if polling && steam_running(&mut sys) {
                let started = Instant::now();
                let samples = manifests.sample();
                activity.observe(started, samples.into_iter())
            } else {
                manifests.0.clear();
                activity.0.clear();
                None
            };
            if sender.send(Message::Activity(deadline)).is_err() || !wait_for_sample(&controls, polling) { break; }
        }
    });
}

pub(crate) fn sync(app: &AppHandle) {
    if let Some(state) = app.try_state::<SenderState>() {
        let on = enabled(app);
        if state.enabled.swap(on, Ordering::AcqRel) == on { return; }
        if !on { let _ = state.lease.send(Message::Activity(None)); }
        let _ = state.sampler.send(Sampler::Refresh);
    }
}

pub(crate) fn stop(app: &AppHandle) {
    if let Some(state) = app.try_state::<SenderState>() {
        let _ = state.sampler.send(Sampler::Stop);
        let _ = state.lease.send(Message::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_sampler_wakes_on_preference_and_both_states_stop_on_shutdown() {
        let (send, controls) = mpsc::channel();
        send.send(Sampler::Refresh).unwrap();
        assert!(wait_for_sample(&controls, false));
        send.send(Sampler::Stop).unwrap();
        assert!(!wait_for_sample(&controls, true));
        send.send(Sampler::Stop).unwrap();
        assert!(!wait_for_sample(&controls, false));
        drop(send);
        assert!(!wait_for_sample(&controls, false));
    }

    const ACTIVE: Manifest = Manifest { flags: 1_048_576, build_id: None, downloaded: Some(20), to_download: 100, staged: 0, to_stage: 0 };

    #[test]
    fn ignores_queued_paused_missing_and_completed_transfers() {
        for manifest in [
            Manifest { flags: 2, ..ACTIVE },
            Manifest { flags: ACTIVE.flags | 512, ..ACTIVE },
            Manifest { flags: ACTIVE.flags | 8_388_608, ..ACTIVE },
            Manifest { flags: 2_097_152, ..ACTIVE },
            Manifest { downloaded: None, ..ACTIVE },
            Manifest { downloaded: Some(100), ..ACTIVE },
        ] {
            assert!(Bytes::from_manifest(manifest).is_none());
        }
        assert!(Bytes::from_manifest(ACTIVE).is_some());
    }

    #[test]
    fn only_recent_growth_in_the_same_transfer_can_hold_a_request() {
        let mut activity = TransferActivity::default();
        let now = Instant::now();
        let sample = |downloaded, total| [(PathBuf::from("appmanifest_42.acf"), Bytes { downloaded, total })].into_iter();
        assert_eq!(activity.observe(now, sample(20, 100)), None);
        assert_eq!(activity.observe(now + POLL, sample(20, 100)), None);
        let growth = now + POLL * 2;
        assert_eq!(activity.observe(growth, sample(30, 100)), Some(growth + STALE_AFTER));
        assert_eq!(activity.observe(growth + POLL, sample(30, 100)), Some(growth + STALE_AFTER));
        assert_eq!(activity.observe(growth + STALE_AFTER, sample(30, 100)), None);
        let resumed = growth + STALE_AFTER + POLL;
        assert!(activity.observe(resumed, sample(40, 100)).is_some());
        assert_eq!(activity.observe(resumed + POLL, sample(45, 200)), None);
        assert!(activity.observe(resumed + POLL * 2, sample(50, 200)).is_some());
        assert_eq!(activity.observe(resumed + POLL * 3, std::iter::empty()), None);
        assert_eq!(activity.observe(resumed + POLL * 4, sample(60, 200)), None);
    }

    #[test]
    fn request_expires_even_if_sampling_stalls_and_stop_releases_it() {
        struct FakeRequest(Sender<&'static str>);
        impl Drop for FakeRequest {
            fn drop(&mut self) { self.0.send("cleared").unwrap(); }
        }
        let (sender, messages) = mpsc::channel();
        let (events, results) = mpsc::channel();
        let worker = std::thread::spawn(move || hold_requests(messages, || true, || {
            events.send("held").unwrap();
            Some(FakeRequest(events.clone()))
        }));
        let expect = |event| assert_eq!(results.recv_timeout(Duration::from_secs(2)), Ok(event));
        sender.send(Message::Activity(Some(Instant::now() + Duration::from_millis(500)))).unwrap();
        expect("held");
        expect("cleared");
        sender.send(Message::Activity(Some(Instant::now() + Duration::from_secs(30)))).unwrap();
        expect("held");
        sender.send(Message::Activity(None)).unwrap();
        expect("cleared");
        sender.send(Message::Activity(Some(Instant::now() + Duration::from_secs(30)))).unwrap();
        expect("held");
        sender.send(Message::Stop).unwrap();
        expect("cleared");
        worker.join().unwrap();
    }
}
