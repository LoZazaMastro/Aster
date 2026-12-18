//! Epic sign-in in Aster's own window (Settings → General → Accounts): Epic's login page, then the
//! authorization code Epic shows on its redirect endpoint, read without a browser.
use std::time::Duration;

use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder};
use tokio::time::timeout;

const WINDOW: &str = "epic-login";
/// Xbox, PlayStation, Nintendo, Steam and the other buttons on Epic's page sign in through the
/// provider in a pop-up that reports back to Epic's page (window.opener) and closes itself.
const PROVIDER_WINDOW: &str = "epic-login-provider";
/// Where the pop-up's own `window.close()` is sent. When a page closes a pop-up, WebView2 removes
/// the page but the window around it stays, empty and fullscreen over Epic's page; this address
/// lets Aster close the window itself.
const CLOSE_SIGNAL: &str = "aster-close.invalid";
const CLOSE_SCRIPT: &str = "window.close = () => { location.href = 'https://aster-close.invalid/'; };";
const UNAVAILABLE: &str = "Epic sign-in unavailable";

#[cfg(test)]
fn epic_origin(url: &Url) -> bool {
    url.scheme() == "https" && url.host_str() == Some("www.epicgames.com")
        && url.username().is_empty() && url.password().is_none() && url.port().is_none() && url.fragment().is_none()
}

fn login_navigation(url: &Url) -> bool {
    // Sign-in can redirect to the identity provider the player chooses on Epic.
    url.scheme() == "https" && url.username().is_empty() && url.password().is_none() && url.port().is_none()
}

pub(crate) async fn configured_authorization(app: &AppHandle, client_id: &str) -> Result<String, String> {
    let (login, callback) = configured_login_urls(client_id).ok_or(UNAVAILABLE)?;
    complete_authorization(app, login, callback).await
}

fn configured_login_urls(client_id: &str) -> Option<(Url, Url)> {
    if client_id.is_empty() || client_id.len() > 128 || !client_id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)) { return None; }
    let mut callback = Url::parse("https://www.epicgames.com/id/api/redirect").ok()?;
    callback.query_pairs_mut().append_pair("clientId", client_id).append_pair("responseType", "code");
    let mut login = Url::parse("https://www.epicgames.com/id/login").ok()?;
    login.query_pairs_mut().append_pair("redirectUrl", callback.as_str());
    Some((login, callback))
}

async fn complete_authorization(app: &AppHandle, login: Url, callback: Url) -> Result<String, String> {
    let builder = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::External(login))
        .data_directory(crate::paths::get().main_webview().to_path_buf());
    let window = crate::login_window::configure(app, builder).title("Epic Games · Aster")
        .incognito(true).on_navigation(login_navigation)
        .on_new_window({
            let app = app.clone();
            move |url, features| provider_popup(&app, url, features)
        })
        .build().map_err(|_| UNAVAILABLE)?;
    crate::login_window::track(&window);
    let expected = serde_json::to_string(callback.as_str()).map_err(|_| UNAVAILABLE)?;
    let script = format!(r#"(() => {{
        if (location.href !== {expected} || document.contentType !== 'application/json') return null;
        try {{ return JSON.parse(document.querySelector('pre')?.textContent || document.body.innerText).authorizationCode || null; }}
        catch {{ return null; }}
    }})()"#);
    let result = timeout(Duration::from_secs(600), async {
        loop {
            let current = app.get_webview_window(WINDOW).ok_or("Epic sign-in cancelled")?;
            if current.url().ok().as_ref() == Some(&callback) {
                let (tx, mut rx) = tokio::sync::mpsc::channel(1);
                if current.eval_with_callback(&script, move |json| {
                    let code = serde_json::from_str::<String>(&json).ok().filter(|s| valid_code(s));
                    let _ = tx.try_send(code);
                }).is_ok() {
                    if let Ok(Some(Some(code))) = timeout(Duration::from_secs(2), rx.recv()).await { return Ok(code); }
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }).await.unwrap_or_else(|_| Err("Epic sign-in expired"));
    close_provider_windows(app);
    let _ = window.close();
    result.map_err(str::to_owned)
}

/// Closes every provider pop-up still open.
fn close_provider_windows(app: &AppHandle) {
    for (label, window) in app.webview_windows() {
        if label.starts_with(PROVIDER_WINDOW) { let _ = window.close(); }
    }
}

/// Closes the given windows after the current WebView2 event has returned: closing a window from
/// inside a new-window or navigation handler stalls the request on Windows.
fn close_later(app: &AppHandle, labels: Vec<String>) {
    if labels.is_empty() { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for label in labels {
            if let Some(window) = app.get_webview_window(&label) { let _ = window.close(); }
        }
    });
}

/// The provider's pop-up, created by Aster so it stays tied to Epic's page (same session, and
/// `window.opener` to report the sign-in back). Only https pages, one pop-up at a time, and none
/// of its own.
fn provider_popup(app: &AppHandle, url: Url, features: tauri::webview::NewWindowFeatures) -> tauri::webview::NewWindowResponse<tauri::Wry> {
    use tauri::webview::NewWindowResponse;
    if !login_navigation(&url) && url.as_str() != "about:blank" { return NewWindowResponse::Deny; }
    // A closed pop-up keeps its label until Windows has torn it down, so a second press right after
    // closing the first would collide: each pop-up gets a label of its own.
    let previous: Vec<String> = app.webview_windows().into_keys().filter(|label| label.starts_with(PROVIDER_WINDOW)).collect();
    close_later(app, previous);
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let label = format!("{PROVIDER_WINDOW}-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let Ok(blank) = "about:blank".parse::<Url>() else { return NewWindowResponse::Deny };
    // WebView2 can only host the pop-up in the opener's own environment and profile: the same data
    // folder, browser arguments (login_window::configure) and InPrivate mode. A mismatch leaves the
    // request pending and Epic's window frozen.
    crate::log::info(&format!("Epic sign-in provider window: opening {}", url.host_str().unwrap_or("about:blank")));
    let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(blank)).window_features(features)
        .data_directory(crate::paths::get().main_webview().to_path_buf()).incognito(true);
    let window = crate::login_window::configure(app, builder).title("Epic Games · Aster")
        .initialization_script(CLOSE_SCRIPT)
        .on_navigation({
            let (app, label) = (app.clone(), label.clone());
            move |next| {
                if next.host_str() == Some(CLOSE_SIGNAL) {
                    close_later(&app, vec![label.clone()]);
                    return false;
                }
                login_navigation(next) || next.as_str() == "about:blank"
            }
        })
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .build();
    match window {
        Ok(window) => {
            crate::log::info("Epic sign-in provider window: created");
            crate::login_window::track(&window);
            NewWindowResponse::Create { window }
        }
        Err(error) => {
            crate::log::warn(&format!("Epic sign-in provider window: {error}"));
            NewWindowResponse::Deny
        }
    }
}

fn valid_code(code: &str) -> bool {
    (1..=1024).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configured_epic_client_returns_to_its_own_callback() {
        let (login, callback) = configured_login_urls("fixture-client").unwrap();
        assert_eq!(login.host_str(), Some("www.epicgames.com"));
        assert_eq!(login.path(), "/id/login");
        assert_eq!(login.query_pairs().find(|(name, _)| name == "redirectUrl").unwrap().1, callback.as_str());
        assert!(epic_origin(&callback));
        assert_eq!(callback.path(), "/id/api/redirect");
        assert!(callback.query_pairs().any(|(k,v)| k == "clientId" && v == "fixture-client"));
        for invalid in ["", "id&responseType=token", "bad/id"] { assert!(configured_login_urls(invalid).is_none()); }
        assert!(!valid_code("one\nsecond") && valid_code("abc-_.~9"));
    }
}
