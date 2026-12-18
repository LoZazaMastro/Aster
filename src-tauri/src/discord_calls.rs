use super::{conversation_id, discord_workspace, execute_script_capped, requires_login, PANEL};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, Webview};
use tokio::sync::Notify;

static GENERATION: AtomicU64 = AtomicU64::new(0);
static ACTION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) fn handle(value: &str) -> bool {
    if conversation_id(value) { return true; }
    let Some(uuid) = value.strip_prefix("ring-") else { return false };
    uuid.len() == 36 && uuid.as_bytes()[14] == b'4' && matches!(uuid.as_bytes()[19], b'8' | b'9' | b'a' | b'b')
        && uuid.bytes().enumerate().all(|(index, ch)| if matches!(index, 8 | 13 | 18 | 23) { ch == b'-' }
            else { ch.is_ascii_digit() || (b'a'..=b'f').contains(&ch) })
}

#[derive(Deserialize, Default)]
struct Snapshot {
    ring: Option<String>,
    conversation: Option<String>,
    caller: Option<String>,
    avatar: Option<String>,
    mic: String,
    rtc: String,
    busy: bool,
    #[serde(default, rename = "messageRevision")]
    message_revision: u64,
    #[serde(default)]
    messages: Vec<MessageNotice>,
    #[serde(default)]
    reception: Option<Reception>,
    #[serde(default, rename = "answerStage")]
    answer_stage: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reception {
    subscribed: bool,
    account_ready: bool,
    raw_messages: u64,
    raw_calls: u64,
    message_rooms: u64,
    call_rooms: u64,
    #[serde(default)]
    transport_stage: String,
}

fn transport_stage(value: &str) -> &'static str {
    match value {
        "chunk-list-missing" => "chunk list missing",
        "chunk-loader-starting" => "chunk loader starting",
        "runtime-probe-failed" => "runtime probe failed",
        "runtime-callback-missing" => "runtime callback missing",
        "runtime-cache-missing" => "runtime cache missing",
        "runtime-cache-empty" => "runtime cache empty",
        "dispatcher-not-found" => "dispatcher not found",
        "dispatcher-ambiguous" => "dispatcher ambiguous",
        "dispatcher-found" => "dispatcher found",
        "dispatcher-subscribe-failed" => "dispatcher subscription failed",
        "subscribed" => "dispatcher subscribed",
        _ => "starting",
    }
}

#[derive(Deserialize)]
struct MessageNotice {
    id: String,
    channel: String,
    dm: bool,
    mentioned: bool,
    title: String,
    body: String,
    avatar: Option<String>,
}

fn message_text(value: &str, limit: usize) -> String {
    value.trim().chars().filter(|ch| !ch.is_control()).take(limit).collect()
}

fn emit_message(app: &AppHandle, message: &MessageNotice) -> bool {
    if !conversation_id(&message.id) || !conversation_id(&message.channel) {
        return true;
    }
    let title = message_text(&message.title, 100);
    let body = message_text(&message.body, 300);
    if title.is_empty() || body.is_empty() {
        return true;
    }
    let avatar = message.avatar.as_deref().and_then(caller_avatar);
    app.emit_to("main", "aster-discord-message", json!({
        "id": message.id, "channel": message.channel, "dm": message.dm, "mentioned": message.mentioned,
        "title": title, "body": body, "avatar": avatar
    })).is_ok()
}

fn caller_avatar(value: &str) -> Option<String> {
    let url = reqwest::Url::parse(value).ok()?;
    (url.scheme() == "https" && matches!(url.host_str(), Some("cdn.discordapp.com" | "media.discordapp.net"))
        && url.username().is_empty() && url.password().is_none() && url.port().is_none()
        && (url.path().starts_with("/avatars/") || url.path().starts_with("/embed/avatars/")))
        .then(|| url.to_string())
}

fn mic_phase(value: &str) -> &'static str {
    match value {
        "requested" => "requested", "available" => "available", "denied" => "denied",
        "missing" => "missing", "busy" => "busy", "error" => "error", "idle" => "idle", _ => "unobserved",
    }
}

fn rtc_phase(value: &str) -> &'static str {
    match value {
        "new" => "new", "connecting" => "connecting", "connected" => "connected", "disconnected" => "disconnected",
        "failed" => "failed", "closed" => "closed", "idle" => "idle", _ => "unobserved",
    }
}

fn wake_on_client_event(child: &Webview, ready: Arc<Notify>) {
    use webview2_com::{take_pwstr, WebMessageReceivedEventHandler};
    use windows::core::PWSTR;
    let _ = child.with_webview(move |webview| unsafe {
        let Ok(core) = webview.controller().CoreWebView2() else { return };
        let last = std::sync::Mutex::new(None::<Instant>);
        let handler = WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut raw = PWSTR::null();
            if args.TryGetWebMessageAsString(&mut raw).is_err() || take_pwstr(raw) != "aster-discord-events" {
                return Ok(());
            }
            let mut source = PWSTR::null();
            args.Source(&mut source)?;
            if reqwest::Url::parse(&take_pwstr(source)).is_ok_and(|url| discord_workspace(&url)) {
                if let Ok(mut last) = last.lock() {
                    if last.is_none_or(|at| at.elapsed() >= Duration::from_millis(100)) {
                        *last = Some(Instant::now());
                        ready.notify_one();
                    }
                }
            }
            Ok(())
        }));
        let mut token = 0;
        let _ = core.add_WebMessageReceived(&handler, &mut token);
    });
}

pub(super) fn watch(app: &AppHandle) {
    let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    let child = app.get_webview(PANEL);
    crate::webview_memory::discord_call_active(child.as_ref(), false);
    let ready = Arc::new(Notify::new());
    if let Some(child) = child { wake_on_client_event(&child, ready.clone()); }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut previous: Option<String> = None;
        let mut previous_caller = (None, None, None);
        let mut message_revision = 0;
        let mut message_ack: Option<String> = None;
        let mut phases = ("", "");
        let mut reception_state = "";
        let mut previous_transport = "";
        let mut previous_answer = "";
        let mut reception_milestones = [false; 4];
        let mut activity = false;
        let mut failed_polls: u32 = 0;
        loop {
            tokio::select! {
                _ = ready.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(700)) => {}
            }
            if GENERATION.load(Ordering::Acquire) != generation { break; }
            let child = app.get_webview(PANEL);
            let mut snapshot = Snapshot::default();
            if let Some(child) = child.as_ref().filter(|w| !requires_login(w) && w.url().is_ok_and(|url| discord_workspace(&url))) {
                let script = format!("window.__asterDiscordCalls?.status({}) ?? null", json!(message_ack));
                match execute_script_capped(child, script, 16_000).await {
                    Ok(value) => { failed_polls = 0; snapshot = serde_json::from_value(value).unwrap_or_default() }
                    Err(_) => {
                        if reception_state != "poll unavailable" {
                            reception_state = "poll unavailable";
                            crate::log::info("discord reception: poll unavailable");
                        }
                        failed_polls += 1;
                        // About five seconds without an answer: a call that was ringing can no
                        // longer be answered, so its banner must not hold the screen.
                        if failed_polls == 7 {
                            if let Some(old) = previous.take() {
                                crate::log::info("discord call: ring ended, client not answering");
                                let _ = app.emit_to("main", "aster-discord-call", json!({"channel":old, "ringing":false}));
                            }
                        }
                        // The hidden client stays on. A page that has not answered for about a
                        // minute (crashed renderer, error page after a network loss) is loaded
                        // again, then every five minutes while it stays silent.
                        if failed_polls == 85 || (failed_polls > 85 && (failed_polls - 85) % 430 == 0) {
                            if let Ok(destination) = tauri::Url::parse("https://discord.com/channels/@me") {
                                crate::log::info("discord reception: reloading the hidden client");
                                let _ = child.navigate(destination);
                            }
                        }
                        continue;
                    }
                }
            }
            if GENERATION.load(Ordering::Acquire) != generation { break; }
            let next_reception = match snapshot.reception.as_ref() {
                None => "workspace not ready",
                Some(status) if !status.subscribed => "waiting for client events",
                Some(status) if !status.account_ready => "listening for events, account not ready",
                _ => "listening for events, account ready",
            };
            if next_reception != reception_state {
                reception_state = next_reception;
                crate::log::info(&format!("discord reception: {next_reception}"));
            }
            if let Some(status) = snapshot.reception.as_ref() {
                let next_transport = transport_stage(&status.transport_stage);
                if next_transport != previous_transport {
                    previous_transport = next_transport;
                    crate::log::info(&format!("discord reception: transport {next_transport}"));
                }
                // One milestone per workspace generation. No account IDs, channel IDs or content.
                for (logged, (count, label)) in reception_milestones.iter_mut().zip([
                    (status.raw_messages, "first message event observed"),
                    (status.message_rooms, "first direct message room resolved"),
                    (status.raw_calls, "first call event observed"),
                    (status.call_rooms, "first incoming call room resolved"),
                ]) {
                    if count > 0 && !*logged {
                        *logged = true;
                        crate::log::info(&format!("discord reception: {label}"));
                    }
                }
            }
            for message in snapshot.messages.iter().take(6) {
                if !emit_message(&app, message) { break; }
                message_ack = Some(message.id.clone());
            }
            if snapshot.message_revision != message_revision {
                if snapshot.message_revision != 0 { let _ = app.emit_to("main", "aster-discord-activity", ()); }
                message_revision = snapshot.message_revision;
            }
            let ring = snapshot.ring.filter(|id| handle(id));
            let conversation = snapshot.conversation.filter(|id| conversation_id(id));
            let caller = snapshot.caller.filter(|name| !name.trim().is_empty() && name.chars().count() <= 100 && !name.chars().any(char::is_control));
            let avatar = snapshot.avatar.as_deref().and_then(caller_avatar);
            let details = (caller.clone(), avatar.clone(), conversation.clone());
            let changed_identity = previous_caller != details;
            if changed_identity { previous_caller = details; }
            if ring != previous {
                if let Some(old) = previous.take() {
                    let _ = app.emit_to("main", "aster-discord-call", json!({"channel":old, "ringing":false}));
                }
                if let Some(id) = &ring {
                    crate::log::info("discord call: incoming controls available");
                    let _ = app.emit_to("main", "aster-discord-call", json!({"channel":id, "ringing":true, "caller":caller, "avatar":avatar, "conversation":conversation}));
                }
                previous = ring;
            } else if let Some(id) = previous.as_deref().filter(|_| changed_identity) {
                let _ = app.emit_to("main", "aster-discord-call", json!({"channel":id, "ringing":true, "caller":caller, "avatar":avatar, "conversation":conversation, "refresh":true}));
            }
            let next = (mic_phase(&snapshot.mic), rtc_phase(&snapshot.rtc));
            if next != phases {
                if next.0 != phases.0 { crate::log::info(&format!("discord call: microphone {}", next.0)); }
                if next.1 != phases.1 { crate::log::info(&format!("discord call: RTC {}", next.1)); }
                phases = next;
            }
            let next_answer = match snapshot.answer_stage.as_deref() {
                Some("client-control") => "client control",
                Some("dispatcher-missing") => "dispatcher missing",
                Some("media-unsupported") => "media unsupported",
                Some("selection-requested") => "selection requested",
                Some("selection-observed") => "selection observed",
                _ => "",
            };
            if next_answer != previous_answer {
                previous_answer = next_answer;
                if !next_answer.is_empty() { crate::log::info(&format!("discord call: answer {next_answer}")); }
            }
            let active = snapshot.busy || previous.is_some();
            if active != activity {
                crate::webview_memory::discord_call_active(child.as_ref(), active);
                activity = active;
            }
            if child.is_none() { break; }
        }
    });
}

pub(super) async fn apply(child: &Webview, op: &str, channel: &str) -> Result<Value, String> {
    let Ok(_lock) = ACTION.try_lock() else { return Ok(json!({"ok":false, "error":"failed"})); };
    let args = (json!(op), json!(channel));
    let script = format!("window.__asterDiscordCalls?.step({}, {}) ?? 'unavailable'", args.0, args.1);
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if requires_login(child) { return Ok(json!({"ok":false,"error":"login"})); }
        if !child.url().is_ok_and(|url| discord_workspace(&url)) { return Ok(json!({"ok":false,"error":"lost"})); }
        let status = execute_script_capped(child, script.clone(), 128).await?;
        let reason = match status.as_str() {
            Some("done") => return Ok(json!({"ok":true,"data":true})),
            Some("pending") if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(120)).await;
                continue;
            }
            Some("pending" | "timeout") => "timeout",
            Some("mic-denied") => "mic-denied", Some("mic-missing") => "mic-missing",
            Some("mic-busy") => "mic-busy", Some("mic-error") => "mic-error", Some("rtc-failed") => "rtc-failed",
            Some("lost") => "lost", Some("notfound") => "notfound", Some("busy") => "busy", _ => "unavailable",
        };
        crate::log::warn(&format!("discord call: action {op} ended reason={reason}"));
        return Ok(json!({"ok":false,"error":reason}));
    }
}
