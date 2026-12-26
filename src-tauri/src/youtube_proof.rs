//! Proof-of-origin tokens for yt-dlp, made by a hidden WebView2 page on www.youtube.com.
//!
//! YouTube asks players for a token that its BotGuard challenge produces before it serves
//! audio without a "Sign in to confirm you're not a bot" wall. The page runs that challenge
//! (see youtube_proof.js) and keeps the minter alive, so each video gets its own token in a few
//! milliseconds. The window is never shown, keeps no cookies and is closed when idle.
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

const LABEL: &str = "youtube-proof";
const PAGE: &str = "https://www.youtube.com/robots.txt";
const SCRIPT: &str = "";
/// Used when the integrity token gives no lifetime, and as a ceiling when it gives a longer one.
const LONGEST: Duration = Duration::from_secs(6 * 3600);
const IDLE: Duration = Duration::from_secs(10 * 60);
const START_WAIT: Duration = Duration::from_secs(40);
const MINT_WAIT: Duration = Duration::from_secs(10);

pub(super) struct Proof {
    pub(super) visitor: String,
    /// Bound to the visitor: what yt-dlp sends to the media servers.
    pub(super) session: String,
    /// Bound to the video: for the player request, and for media servers that want that binding.
    pub(super) video: String,
    /// True when the page was made for this request, so a refusal is not a stale token.
    pub(super) fresh: bool,
}

struct Session {
    visitor: String,
    token: String,
    expires: Instant,
    used: Instant,
}

static SESSION: tokio::sync::Mutex<Option<Session>> = tokio::sync::Mutex::const_new(None);
static TICKET: AtomicU64 = AtomicU64::new(1);
static WATCHING: AtomicBool = AtomicBool::new(false);
static WARMING: AtomicBool = AtomicBool::new(false);
static MAIN_HOOKED: AtomicBool = AtomicBool::new(false);

/// Only characters that are safe inside yt-dlp's `--extractor-args` (no `;`, `,` or spaces).
pub(super) fn safe_value(value: &str, longest: usize) -> bool {
    (16..=longest).contains(&value.len())
        && value.bytes().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_' | b'=' | b'%'))
}

fn token_from(value: &Value) -> Option<String> {
    value.as_str().filter(|token| safe_value(token, 400) && !token.contains('%')).map(str::to_owned)
}

pub(super) async fn tokens(app: &AppHandle, video_id: &str) -> Option<Proof> {
    let mut slot = SESSION.lock().await;
    for _ in 0..2 {
        let fresh = ensure(app, &mut slot).await?;
        let argument = serde_json::to_string(video_id).ok()?;
        match job(app, "mint", Some(&argument), MINT_WAIT).await.and_then(|value| token_from(&value).ok_or_else(|| "bad token".into())) {
            Ok(video) => {
                let session = slot.as_mut()?;
                session.used = Instant::now();
                return Some(Proof { visitor: session.visitor.clone(), session: session.token.clone(), video, fresh });
            }
            Err(error) => {
                crate::log::warn(&format!("YouTube proof token for a video: {error}"));
                *slot = None;
                close(app);
                if fresh { return None; }
            }
        }
    }
    None
}

/// Makes sure a live page sits in the slot. Some(true) when it was built just now, None when it could not be.
async fn ensure(app: &AppHandle, slot: &mut Option<Session>) -> Option<bool> {
    if SCRIPT.is_empty() { return None; }
    let live = slot.as_ref().is_some_and(|session| session.expires > Instant::now())
        && app.get_webview_window(LABEL).is_some();
    if live { return Some(false); }
    *slot = None;
    close(app);
    match start(app).await {
        Ok(session) => {
            *slot = Some(session);
            watch_idle(app);
            Some(true)
        }
        Err(error) => {
            crate::log::warn(&format!("YouTube proof token: {error}"));
            close(app);
            None
        }
    }
}

/// True when a page is up and its token still valid, so a request gets its proof in milliseconds.
/// While the page is being built the slot is taken, which also reads as not ready.
pub(super) fn ready(app: &AppHandle) -> bool {
    SESSION.try_lock().is_ok_and(|slot| slot.as_ref().is_some_and(|session| session.expires > Instant::now()))
        && app.get_webview_window(LABEL).is_some()
}

/// Builds the page in the background if there is none, so the proof is ready by the time it is needed.
pub(super) fn warm(app: &AppHandle) {
    if WARMING.swap(true, Ordering::SeqCst) { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut slot = SESSION.lock().await;
        let _ = ensure(&app, &mut slot).await;
        drop(slot);
        WARMING.store(false, Ordering::SeqCst);
    });
}

/// Drops the page and its minter; the next request builds a new one.
pub(super) async fn forget(app: &AppHandle) {
    *SESSION.lock().await = None;
    close(app);
}

fn close(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.destroy();
    }
}

async fn start(app: &AppHandle) -> Result<Session, String> {
    let page: tauri::Url = PAGE.parse().map_err(|_| "page address")?;
    // A page just closed can take a moment to go; building the new one before then fails with
    // «a webview with label youtube-proof already exists».
    for _ in 0..20 {
        if app.get_webview_window(LABEL).is_none() { break; }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(page))
        .title("Aster")
        .data_directory(crate::paths::get().webview(LABEL))
        .incognito(true)
        .visible(false)
        .focused(false)
        .skip_taskbar(true)
        .devtools(false)
        .inner_size(320.0, 240.0)
        // The page stays on robots.txt: a plain YouTube document with no player and no consent page.
        .on_navigation(|url| url.as_str() == PAGE)
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny);
    // Controllers sharing a WebView2 environment must agree on browser arguments.
    let builder = match crate::login_window::browser_args(app) {
        Some(args) => builder.additional_browser_args(args),
        None => builder,
    };
    builder.build().map_err(|error| format!("hidden page: {error}"))?;
    close_with_main(app);
    let deadline = Instant::now() + Duration::from_secs(20);
    let ready = format!("location.href === {} && document.readyState === 'complete'", serde_json::to_string(PAGE).unwrap_or_default());
    loop {
        if evaluate(app, &ready).await.and_then(|value| value.as_bool()) == Some(true) { break; }
        if Instant::now() >= deadline { return Err("the page did not load".into()); }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let value = job(app, "start", None, START_WAIT).await?;
    let visitor = value["visitor"].as_str().filter(|visitor| safe_value(visitor, 400)).ok_or("no visitor data")?.to_owned();
    let token = token_from(&value["gvs"]).ok_or("bad token")?;
    let lifetime = value["ttl"].as_f64().filter(|seconds| *seconds > 600.0)
        .map(|seconds| Duration::from_secs_f64(seconds - 300.0).min(LONGEST))
        .unwrap_or(LONGEST);
    crate::log::info(&format!("YouTube proof token ready for {} min", lifetime.as_secs() / 60));
    let now = Instant::now();
    Ok(Session { visitor, token, expires: now + lifetime, used: now })
}

/// Runs one call of the page script and waits for its result.
async fn job(app: &AppHandle, method: &str, argument: Option<&str>, wait: Duration) -> Result<Value, String> {
    let ticket = TICKET.fetch_add(1, Ordering::Relaxed);
    let window = app.get_webview_window(LABEL).ok_or("the page closed")?;
    let extra = argument.map(|value| format!(", {value}")).unwrap_or_default();
    // The script defines itself only once; sending it each time covers a page that reloaded.
    window
        .eval(format!("{SCRIPT}\nwindow.__asterProof.{method}({ticket}{extra});"))
        .map_err(|_| "the page did not run the script")?;
    let poll = format!("window.__asterProof ? window.__asterProof.take({ticket}) : null");
    let deadline = Instant::now() + wait;
    loop {
        tokio::time::sleep(Duration::from_millis(150)).await;
        if let Some(result) = evaluate(app, &poll).await.filter(|value| !value.is_null()) {
            if let Some(error) = result["error"].as_str() {
                return Err(error.chars().take(200).collect());
            }
            return Ok(result["value"].clone());
        }
        if Instant::now() >= deadline {
            return Err(format!("{method} gave no answer in {} s", wait.as_secs()));
        }
    }
}

async fn evaluate(app: &AppHandle, expression: &str) -> Option<Value> {
    let window = app.get_webview_window(LABEL)?;
    let (send, receive) = tokio::sync::oneshot::channel::<String>();
    let send = std::sync::Mutex::new(Some(send));
    window
        .eval_with_callback(expression, move |json| {
            if let Some(send) = send.lock().ok().and_then(|mut slot| slot.take()) {
                let _ = send.send(json);
            }
        })
        .ok()?;
    let json = tokio::time::timeout(Duration::from_secs(3), receive).await.ok()?.ok()?;
    serde_json::from_str(&json).ok()
}

/// A hidden window would otherwise keep Aster running after the main window has gone.
fn close_with_main(app: &AppHandle) {
    let Some(main) = app.get_webview_window("main") else { return; };
    if MAIN_HOOKED.swap(true, Ordering::SeqCst) { return; }
    let handle = app.clone();
    main.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            close(&handle);
        }
    });
}

fn watch_idle(app: &AppHandle) {
    if WATCHING.swap(true, Ordering::SeqCst) { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let mut slot = SESSION.lock().await;
            if slot.as_ref().is_some_and(|session| session.used.elapsed() < IDLE) { continue; }
            *slot = None;
            close(&app);
            WATCHING.store(false, Ordering::SeqCst);
            break;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_token_characters_reach_yt_dlp() {
        let token = "MnQ2X0hX-b6a_LZ9Ckq5yQwqD0X1aG8sV7tR2pUeI4oN3mLkJhGfDsA==";
        assert!(safe_value(token, 400));
        assert_eq!(token_from(&Value::String(token.into())).as_deref(), Some(token));
        assert!(safe_value("CgtJb2VhZ3ZPdm5ZQSiK%3D%3D", 400));
        assert!(token_from(&Value::String("CgtJb2VhZ3ZPdm5ZQSiK%3D%3D".into())).is_none());
        for bad in ["short", "aaaaaaaaaaaaaaaaaaaa;player_client=web", "aaaaaaaaaaaaaaaaaaaa,web.gvs+x", "aaaaaaaaaaaaaaaa aaaa"] {
            assert!(!safe_value(bad, 400), "{bad}");
        }
        assert!(token_from(&Value::Null).is_none());
    }
}
