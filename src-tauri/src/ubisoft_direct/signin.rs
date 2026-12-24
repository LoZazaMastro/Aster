//! The Ubisoft sign-in: Ubisoft's own login page in an Aster window. The player types their
//! credentials there, on Ubisoft's page; Aster never sees or keeps the password. The page script
//! watches the session answer the login page receives and hands it back through a navigation
//! Aster intercepts, the way Efxlve Launcher does (src-tauri/src/companion/ubisoft_login.rs).

use std::time::Duration;

use base64::Engine;
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder};

use super::Session;
use crate::store::AppState;

/// Ubisoft's sign-in page, for the application Aster's session belongs to. The overlay page used before
/// is no sign-in page any more: on 23 Dec it only answered «Ubisoft services are temporarily unavailable».
const LOGIN_PAGE: &str = "https://connect.ubisoft.com/login";
const AFTER_LOGIN: &str = "https://connect.ubisoft.com/ready";

/// The language Ubisoft's page is asked for, from Aster's own.
fn page_language(aster: &str) -> &'static str {
    match aster.split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "it" => "it-IT", "fr" => "fr-FR", "de" => "de-DE", "es" => "es-ES", "ru" => "ru-RU", "pt" => "pt-BR",
        "pl" => "pl-PL", "nl" => "nl-NL", "ja" => "ja-JP", "ko" => "ko-KR", "zh" => "zh-CN", "tr" => "tr-TR",
        "sv" => "sv-SE", "da" => "da-DK", "fi" => "fi-FI", "nb" | "no" => "nb-NO", "cs" => "cs-CZ", "hu" => "hu-HU",
        "ar" => "ar-AE", "th" => "th-TH", "uk" => "uk-UA",
        _ => "en-US",
    }
}

fn login_page(language: &str) -> Option<Url> {
    let mut page = Url::parse(LOGIN_PAGE).ok()?;
    page.query_pairs_mut().append_pair("appId", super::APP_ID).append_pair("genomeId", super::GENOME_ID)
        .append_pair("lang", page_language(language)).append_pair("nextUrl", AFTER_LOGIN);
    Some(page)
}
const HANDOFF_HOST: &str = "ubisoft-session.aster.invalid";
const LABEL: &str = "ubisoft-authorization";
const CLOSED: &str = "Sign-in was closed before it finished";

/// Watches the login page's session request. `rememberMe` is forced on so the answer carries
/// the long-lived token; a two-step login's intermediate answer is skipped.
const WATCH_SCRIPT: &str = r#"
(function () {
  if (window.__asterUbiHooks) return;
  window.__asterUbiHooks = true;
  if (location.hostname !== "connect.cdn.ubisoft.com" && location.hostname !== "connect.ubisoft.com") return;
  var session = null;
  var timer = null;
  function b64(text) {
    var bytes = new TextEncoder().encode(text);
    var bin = "";
    for (var i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
    return btoa(bin);
  }
  function withRememberMe(body) {
    try {
      if (!body || typeof body !== "string") return body;
      var data = JSON.parse(body);
      if (data && typeof data === "object" && !data.rememberMe) {
        data.rememberMe = true;
        return JSON.stringify(data);
      }
    } catch (e) {}
    return body;
  }
  function payload(data) {
    if (typeof data === "string") {
      try { data = JSON.parse(data); } catch (e) { return null; }
    }
    if (!data || typeof data !== "object") return null;
    if (data.payload && typeof data.payload === "object") data = data.payload;
    if (data.twoFactorAuthenticationTicket) return null;
    if (!data.ticket || !data.sessionId) return null;
    return {
      ticket: data.ticket,
      sessionId: data.sessionId,
      userId: data.userId || data.profileId || "",
      nameOnPlatform: data.nameOnPlatform || data.username || "",
      rememberMeTicket: data.rememberMeTicket || ""
    };
  }
  function handoff() {
    if (!session || window.__asterUbiSent) return;
    window.__asterUbiSent = true;
    clearTimeout(timer);
    var top = window.top || window;
    try { top.location.replace("https://ubisoft-session.aster.invalid/#" + b64(JSON.stringify(session))); }
    catch (e) { location.replace("https://ubisoft-session.aster.invalid/#" + b64(JSON.stringify(session))); }
  }
  function inspect(url, method, text) {
    if (!url) return;
    if (url.indexOf("/profiles/sessions") !== -1 && method === "POST") {
      var live = payload(text);
      if (!live) return;
      // At once: the sign-in page leaves for its next address right after this answer, and nothing
      // set here would outlive that.
      session = live;
      handoff();
    } else if (url.indexOf("/configcache/api/postauth") !== -1) {
      handoff();
    }
  }
  var open = XMLHttpRequest.prototype.open;
  var send = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function (method, url) {
    this.__asterUrl = String(url || "");
    this.__asterMethod = String(method || "").toUpperCase();
    return open.apply(this, arguments);
  };
  XMLHttpRequest.prototype.send = function (body) {
    var xhr = this;
    if (xhr.__asterMethod === "POST" && xhr.__asterUrl.indexOf("/profiles/sessions") !== -1) body = withRememberMe(body);
    xhr.addEventListener("load", function () {
      if (xhr.status !== 200) return;
      var text = "";
      try { text = xhr.responseText; } catch (e) { text = ""; }
      inspect(xhr.__asterUrl, xhr.__asterMethod, text);
    });
    return send.call(this, body);
  };
  var origFetch = window.fetch;
  if (origFetch) {
    window.fetch = function (input, init) {
      var url = (typeof input === "string") ? input : (input && input.url) || "";
      var method = (init && init.method) ? String(init.method).toUpperCase()
        : (input && typeof input !== "string" && input.method) ? String(input.method).toUpperCase() : "GET";
      var args = [input, init];
      if (method === "POST" && url.indexOf("/profiles/sessions") !== -1 && init && init.body) {
        var next = {};
        for (var key in init) next[key] = init[key];
        next.body = withRememberMe(init.body);
        args = [input, next];
      }
      return origFetch.apply(this, args).then(function (response) {
        if (response && response.ok) {
          response.clone().text().then(function (text) { inspect(url, method, text); }).catch(function () {});
        }
        return response;
      });
    };
  }
  if (location.href.indexOf("two-fa-email") !== -1) {
    var tries = 0;
    var poll = setInterval(function () {
      tries += 1;
      var box = document.getElementById("rdCheckbox");
      if (box && !box.checked) box.checked = true;
      var device = document.querySelector("input[name='deviceName']");
      if (device && !device.value) device.value = "Aster";
      if (tries >= 240) clearInterval(poll);
    }, 250);
  }
})();
"#;

fn session_from(url: &Url) -> Option<Session> {
    if url.scheme() != "https" || url.host_str() != Some(HANDOFF_HOST) { return None; }
    let raw = base64::engine::general_purpose::STANDARD.decode(url.fragment()?.trim()).ok()?;
    let session: Session = serde_json::from_slice(&raw).ok()?;
    session.usable().then_some(session)
}

/// Opens Ubisoft's login page and waits for the session it hands over; then keeps it sealed in
/// the profile. A sign-in is the only time Aster takes a brand-new session.
pub(crate) async fn sign_in(app: &AppHandle) -> Result<Session, String> {
    static LOGIN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _login = LOGIN.try_lock().map_err(|_| "Sign-in already in progress")?;
    super::init(app);
    let language = app.state::<AppState>().user.lock().unwrap().settings.language.clone();
    let login = login_page(&language).ok_or("Account linking unavailable")?;
    let (send, mut receive) = tokio::sync::mpsc::channel::<Session>(1);
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(login))
        .incognito(true).title("Ubisoft · Aster")
        .data_directory(crate::paths::get().main_webview().to_path_buf())
        .initialization_script_for_all_frames(WATCH_SCRIPT)
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .on_navigation(move |url| {
            if url.host_str() == Some(HANDOFF_HOST) {
                if let Some(session) = session_from(url) { let _ = send.try_send(session); }
                return false;
            }
            url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
        });
    let window = crate::login_window::configure(app, builder).build().map_err(|_| "Account linking unavailable")?;
    crate::login_window::track(&window);
    let result = tokio::time::timeout(Duration::from_secs(600), async {
        loop {
            match tokio::time::timeout(Duration::from_millis(250), receive.recv()).await {
                Ok(Some(session)) => return Ok(session),
                Ok(None) => return Err(CLOSED),
                Err(_) if app.get_webview_window(LABEL).is_none() => return Err(CLOSED),
                Err(_) => {}
            }
        }
    }).await.unwrap_or(Err(CLOSED));
    let _ = window.close();
    let session = result?;
    super::save(&app.state::<AppState>(), &session)?;
    crate::log::info("ubisoft account signed in");
    Ok(session)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sign_in_page_is_ubisofts_own_for_asters_application_and_language() {
        let page = login_page("it").unwrap();
        assert_eq!(page.host_str(), Some("connect.ubisoft.com"));
        assert_eq!(page.path(), "/login");
        let asked: std::collections::HashMap<_, _> = page.query_pairs().into_owned().collect();
        assert_eq!(asked["appId"], crate::ubisoft_direct::APP_ID);
        assert_eq!(asked["lang"], "it-IT");
        assert_eq!(asked["nextUrl"], "https://connect.ubisoft.com/ready");
        assert_eq!(page_language("pt-BR"), "pt-BR");
        assert_eq!(page_language("xx"), "en-US");
    }

    #[test]
    fn only_the_handoff_address_carries_a_session() {
        let json = r#"{"ticket":"t","sessionId":"s","userId":"u","nameOnPlatform":"n","rememberMeTicket":"r"}"#;
        let fragment = base64::engine::general_purpose::STANDARD.encode(json);
        let url = Url::parse(&format!("https://{HANDOFF_HOST}/#{fragment}")).unwrap();
        let session = session_from(&url).unwrap();
        assert_eq!((session.ticket.as_str(), session.remember.as_str()), ("t", "r"));
        let other = Url::parse(&format!("https://example.com/#{fragment}")).unwrap();
        assert!(session_from(&other).is_none());
        let empty = base64::engine::general_purpose::STANDARD.encode(r#"{"ticket":"t"}"#);
        assert!(session_from(&Url::parse(&format!("https://{HANDOFF_HOST}/#{empty}")).unwrap()).is_none());
    }
}
