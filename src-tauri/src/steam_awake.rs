//! Hold one system request while the main WebView reports active downloads.
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::Value;
use tauri::{AppHandle, Manager};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Power::{
    PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
};
use windows_sys::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT};

use crate::store::AppState;

// The main page renews every 10 s. Chromium can batch background timers once per minute.
const LEASE: Duration = Duration::from_secs(75);

struct SystemRequest(OwnedHandle);

impl SystemRequest {
    fn acquire() -> Option<Self> {
        let mut reason: Vec<u16> = "Aster is downloading content\0".encode_utf16().collect();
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
    Enabled(bool),
    Activity(Option<Instant>),
    Stop,
}

struct SenderState {
    messages: Sender<Message>,
}

fn preference(settings: &Value) -> bool {
    settings.get("keepAwakeForDownloads").filter(|value| !value.is_null())
        .or_else(|| settings.get("keepAwakeForSteamDownloads"))
        .and_then(Value::as_bool)
        // On unless the person turned it off: a download should never stop because the PC fell asleep.
        .unwrap_or(true)
}

fn enabled(app: &AppHandle) -> bool {
    app.state::<AppState>().user.lock().is_ok_and(|user| {
        user.settings.aster.as_ref().is_some_and(preference)
    })
}

// Expiry must not depend on disk access, the settings lock or a responsive WebView.
fn hold_requests<R>(messages: Receiver<Message>, mut enabled: bool, acquire: impl Fn() -> Option<R>) {
    let mut request = None;
    let mut deadline: Option<Instant> = None;
    loop {
        let message = match deadline {
            Some(until) => messages.recv_timeout(until.saturating_duration_since(Instant::now())),
            None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match message {
            Ok(Message::Enabled(on)) => {
                enabled = on;
                if !on { deadline = None; }
            }
            Ok(Message::Activity(until)) => deadline = until,
            Err(RecvTimeoutError::Timeout) => deadline = None,
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return,
        }
        // Activity can arrive just before the preference is saved. It never grants
        // a request on its own and disabling the preference forgets the old signal.
        deadline = deadline.filter(|until| *until > Instant::now());
        if enabled && deadline.is_some() {
            if request.is_none() { request = acquire(); }
        } else {
            request = None;
        }
    }
}

pub(crate) fn watch(app: &AppHandle) {
    let (sender, messages) = mpsc::channel();
    let on = enabled(app);
    if app.manage(SenderState { messages: sender }) {
        std::thread::spawn(move || hold_requests(messages, on, SystemRequest::acquire));
    }
}

pub(crate) fn sync(app: &AppHandle) {
    if let Some(state) = app.try_state::<SenderState>() {
        let _ = state.messages.send(Message::Enabled(enabled(app)));
    }
}

pub(crate) fn activity(app: &AppHandle, active: bool) {
    if let Some(state) = app.try_state::<SenderState>() {
        let until = active.then(|| Instant::now() + LEASE);
        let _ = state.messages.send(Message::Activity(until));
    }
}

pub(crate) fn stop(app: &AppHandle) {
    if let Some(state) = app.try_state::<SenderState>() {
        let _ = state.messages.send(Message::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn download_preference_defaults_on_and_explicit_choice_overrides_legacy() {
        assert!(preference(&json!({})));
        assert!(preference(&json!({"keepAwakeForSteamDownloads":true})));
        assert!(preference(&json!({"keepAwakeForSteamDownloads":false,"keepAwakeForDownloads":true})));
        assert!(preference(&json!({"keepAwakeForSteamDownloads":true,"keepAwakeForDownloads":null})));
        assert!(!preference(&json!({"keepAwakeForSteamDownloads":true,"keepAwakeForDownloads":false})));
        assert!(!preference(&json!({"keepAwakeForDownloads":null,"keepAwakeForSteamDownloads":false})));
        assert!(preference(&json!({"keepAwakeForDownloads":"yes"})));
    }

    struct FakeRequest(Sender<&'static str>);

    impl Drop for FakeRequest {
        fn drop(&mut self) { self.0.send("cleared").unwrap(); }
    }

    fn observe(on: bool, sequence: impl FnOnce(&Sender<Message>)) -> Vec<&'static str> {
        let (sender, messages) = mpsc::channel();
        sequence(&sender);
        drop(sender);
        let (events, results) = mpsc::channel();
        hold_requests(messages, on, || {
            events.send("held").unwrap();
            Some(FakeRequest(events.clone()))
        });
        results.try_iter().collect()
    }

    fn active() -> Message {
        Message::Activity(Some(Instant::now() + LEASE))
    }

    #[test]
    fn download_renewals_share_one_request_and_idle_releases_it() {
        let events = observe(true, |s| {
            s.send(active()).unwrap();
            s.send(active()).unwrap();
            s.send(Message::Enabled(true)).unwrap();
            s.send(Message::Activity(None)).unwrap();
            s.send(active()).unwrap();
            s.send(Message::Stop).unwrap();
            s.send(active()).unwrap();
        });
        assert_eq!(events, ["held", "cleared", "held", "cleared"]);
    }

    #[test]
    fn download_signal_waits_for_preference_and_disabling_revokes_it() {
        assert!(observe(false, |s| s.send(active()).unwrap()).is_empty());
        let events = observe(false, |s| {
            s.send(active()).unwrap();
            s.send(Message::Enabled(true)).unwrap();
            s.send(Message::Enabled(false)).unwrap();
            s.send(Message::Enabled(true)).unwrap();
        });
        assert_eq!(events, ["held", "cleared"]);
        assert_eq!(observe(true, |s| s.send(active()).unwrap()), ["held", "cleared"]);
    }

    #[test]
    fn expired_download_signals_are_ignored_and_failed_requests_retry_on_renewal() {
        let (s, messages) = mpsc::channel();
        s.send(Message::Activity(Some(Instant::now()))).unwrap();
        s.send(active()).unwrap();
        s.send(active()).unwrap();
        s.send(active()).unwrap();
        s.send(Message::Stop).unwrap();
        let attempts = std::cell::Cell::new(0);
        hold_requests(messages, true, || {
            attempts.set(attempts.get() + 1);
            (attempts.get() > 1).then_some(())
        });
        assert_eq!(attempts.get(), 2);
        assert!(observe(true, |s| s.send(Message::Activity(Some(Instant::now()))).unwrap()).is_empty());
    }

    #[test]
    fn stalled_webview_releases_request_without_another_message() {
        let (sender, messages) = mpsc::channel();
        let (events, results) = mpsc::channel();
        let worker = std::thread::spawn(move || hold_requests(messages, true, || {
            events.send("held").unwrap();
            Some(FakeRequest(events.clone()))
        }));
        sender.send(Message::Activity(Some(Instant::now() + Duration::from_millis(500)))).unwrap();
        assert_eq!(results.recv_timeout(Duration::from_secs(3)), Ok("held"));
        assert_eq!(results.recv_timeout(Duration::from_secs(3)), Ok("cleared"));
        sender.send(Message::Stop).unwrap();
        worker.join().unwrap();
    }
}
