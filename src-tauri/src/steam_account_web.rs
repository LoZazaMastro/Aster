//! Steam's own browser transport. The signed-in WebView sends same-origin read requests
//! using its session cookies. No cookie, password or bearer token crosses into Aster.

use super::{STEAM_CLOSED, STEAM_EXPIRED, STEAM_NO_ANSWER, STEAM_TOO_LONG, WALL_GRACE};
use base64::{engine::general_purpose::STANDARD, Engine};
use protobuf::{rt::WireType, CodedInputStream, CodedOutputStream};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tokio::sync::{mpsc, Mutex};

const STORE: &str = "https://store.steampowered.com";
const SHOP: &str = "/points/shop";
const COMMUNITY: &str = "https://steamcommunity.com";
const READ_SCRIPT: &str = include_str!("steam_account.js");
pub(super) const LOGIN: &str = "steam-login";
pub(super) const STORE_READ: &str = "steam-renew";
pub(super) const COMMUNITY_READ: &str = "steam-community-read";

#[derive(Clone, Copy)]
pub(super) enum Site { Store, Community }

impl Site {
    fn location(self, login: bool) -> (&'static str, &'static str, String) {
        match (self, login) {
            (Self::Store, true) => (LOGIN, STORE, format!("{STORE}/login/?redir=points%2Fshop")),
            (Self::Store, false) => (STORE_READ, STORE, format!("{STORE}{SHOP}")),
            (Self::Community, _) => (COMMUNITY_READ, COMMUNITY, format!("{COMMUNITY}/")),
        }
    }

    fn ready(self, path: &str) -> bool {
        match self {
            Self::Store => matches!(path.trim_end_matches('/'), SHOP | "/account"),
            Self::Community => path == "/",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Call {
    method: &'static str,
    input: String,
    account_scoped: bool,
    post: bool,
}

impl Call {
    pub(super) fn owned() -> Result<Self, String> {
        Self::new("GetOwnedGames", true, false, |out| {
            out.write_bool(2, true)?;
            out.write_bool(3, true)?;
            out.write_bool(6, false)
        })
    }

    pub(super) fn progress(appids: &[u32]) -> Result<Self, String> {
        Self::new("GetAchievementsProgress", true, true, |out| {
            for id in appids { out.write_uint32(3, *id)?; }
            Ok(())
        })
    }

    pub(super) fn schema(appid: u32) -> Result<Self, String> {
        Self::new("GetGameAchievements", false, false, |out| {
            out.write_uint32(1, appid)?;
            out.write_string(2, "english")
        })
    }

    pub(super) fn earned(appid: u32) -> Result<Self, String> {
        Self::new("GetTopAchievementsForGames", true, false, |out| {
            out.write_string(2, "english")?;
            out.write_uint32(3, 1000)?;
            out.write_uint32(4, appid)
        })
    }

    fn new(method: &'static str, account_scoped: bool, post: bool, write: impl FnOnce(&mut CodedOutputStream<'_>) -> protobuf::Result<()>) -> Result<Self, String> {
        let mut bytes = Vec::new();
        let mut out = CodedOutputStream::vec(&mut bytes);
        write(&mut out).and_then(|_| out.flush()).map_err(|_| STEAM_NO_ANSWER)?;
        drop(out);
        Ok(Self { method, input: STANDARD.encode(bytes), account_scoped, post })
    }
}

#[derive(Deserialize)]
struct Answer {
    status: u16,
    result: Option<u32>,
    body: Option<String>,
}

impl Answer {
    fn data(self) -> Result<Vec<u8>, String> {
        if self.status == 200 && self.result == Some(1) {
            if let Some(body) = self.body {
                return STANDARD.decode(body).map_err(|_| STEAM_NO_ANSWER.into());
            }
        }
        Err(STEAM_NO_ANSWER.into())
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Report {
    steam_id: Option<String>,
    login_required: bool,
    answers: Vec<Answer>,
}

impl Report {
    fn read(self, expected: Option<u64>, count: usize) -> Result<(u64, Vec<Result<Vec<u8>, String>>), String> {
        let id = self.steam_id.and_then(|id| id.parse::<u64>().ok())
            .filter(|id| (76_561_197_960_265_729..=76_561_202_255_233_023).contains(id))
            .ok_or(STEAM_NO_ANSWER)?;
        if expected.is_some_and(|expected| id != expected) { return Err(STEAM_EXPIRED.into()); }
        if self.answers.len() != count { return Err(STEAM_NO_ANSWER.into()); }
        if !self.answers.is_empty() && self.answers.iter().all(|answer| answer.status == 401) {
            return Err(STEAM_EXPIRED.into());
        }
        Ok((id, self.answers.into_iter().map(Answer::data).collect()))
    }
}

enum Event { Report(Report), LoginRequired, Closed }

pub(super) async fn read(
    app: &AppHandle,
    site: Site,
    login: bool,
    account: Option<u64>,
    calls: Vec<Call>,
) -> Result<(u64, Vec<Result<Vec<u8>, String>>), String> {
    // Both hidden readers share the player's browser profile. Serialize their lifetimes
    // so background library and achievements requests cannot replace one another's window.
    static HIDDEN: Mutex<()> = Mutex::const_new(());
    let _hidden = if login { None } else { Some(HIDDEN.lock().await) };
    let (label, origin, url) = site.location(login);
    if !login {
        // Holding the lock, no other reader owns a hidden window: one still there is the last
        // reader's, closing (a close is not immediate) or left behind by a request given up.
        // Without this the next background read failed with «Steam sign-in is already open».
        for attempt in 0..60 {
            let Some(window) = app.get_webview_window(label) else { break };
            if attempt == 20 { let _ = window.destroy(); }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    if let Some(window) = app.get_webview_window(label) {
        if login { let _ = window.set_focus(); }
        return Err("Steam sign-in is already open".into());
    }
    let mut challenge = [0; 18];
    getrandom::getrandom(&mut challenge).map_err(|_| STEAM_NO_ANSWER)?;
    let bridge = format!("https://aster.invalid/steam/{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(challenge));
    let bridge_url = Url::parse(&bridge).map_err(|_| STEAM_NO_ANSWER)?;
    let expected = account.map(|id| id.to_string());
    let parameters = format!("{},{},{},{}",
        serde_json::to_string(&bridge).map_err(|_| STEAM_NO_ANSWER)?,
        serde_json::to_string(&calls).map_err(|_| STEAM_NO_ANSWER)?,
        serde_json::to_string(&expected).map_err(|_| STEAM_NO_ANSWER)?,
        serde_json::to_string(origin).map_err(|_| STEAM_NO_ANSWER)?);
    let (send, mut recv) = mpsc::unbounded_channel();
    let page_send = send.clone();
    let report_send = send.clone();
    let origin = Url::parse(origin).map_err(|_| STEAM_NO_ANSWER)?.origin();
    let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::External(Url::parse(&url).map_err(|_| STEAM_NO_ANSWER)?))
        .data_directory(crate::paths::get().main_webview().to_path_buf());
    if let Some(args) = app.config().app.windows.first().and_then(|w| w.additional_browser_args.as_ref()) {
        builder = builder.additional_browser_args(args);
    }
    if login { builder = crate::login_window::configure(app, builder); }
    // Hidden library and achievement reads must never take Windows focus from the player's screen.
    let window = builder.title("Sign in to Steam").inner_size(980.0, 760.0).center()
        .always_on_top(login).visible(login).focused(login).focusable(login).skip_taskbar(!login)
        .on_page_load(move |view, page| {
            if page.event() != PageLoadEvent::Finished { return; }
            if login { crate::login_window::apply_scrollbar(&view); }
            if page.url().origin() != origin { return; }
            if site.ready(page.url().path()) {
                if let Ok(path) = serde_json::to_string(page.url().path()) {
                    let _ = view.eval(format!("{READ_SCRIPT}({parameters},{path})"));
                }
            } else if !login && page.url().path().starts_with("/login") {
                let _ = page_send.send(Event::LoginRequired);
            }
        })
        .on_navigation(move |url| {
            if url.host_str() != Some("aster.invalid") { return true; }
            if url.origin() == bridge_url.origin() && url.path() == bridge_url.path() {
                let report = url.fragment().filter(|part| part.len() <= 1_600_000)
                    .and_then(|part| percent_encoding::percent_decode_str(part).decode_utf8().ok())
                    .and_then(|part| serde_json::from_str::<Report>(&part).ok());
                if let Some(report) = report {
                    let _ = report_send.send(Event::Report(report));
                }
            }
            false
        }).build().map_err(|e| e.to_string())?;
    if login { crate::login_window::track(&window); }
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) { let _ = send.send(Event::Closed); }
    });

    let deadline = tokio::time::Instant::now() + if login { Duration::from_secs(900) } else { Duration::from_secs(30) };
    let mut login_deadline = None;
    let result = loop {
        let until = login_deadline.map_or(deadline, |wall: tokio::time::Instant| deadline.min(wall));
        match tokio::time::timeout_at(until, recv.recv()).await {
            Ok(None | Some(Event::Closed)) => break Err(STEAM_CLOSED.into()),
            Ok(Some(Event::Report(report))) if !report.login_required => break report.read(account, calls.len()),
            Ok(Some(_)) if !login => {
                // Allow Steam's refresh-and-redirect to finish before calling the session expired.
                login_deadline.get_or_insert_with(|| tokio::time::Instant::now() + WALL_GRACE);
            }
            Ok(Some(_)) => {}
            Err(_) => break Err(if login_deadline.is_some() { STEAM_EXPIRED } else { STEAM_TOO_LONG }.into()),
        }
    };
    let _ = window.close();
    result
}

pub(super) fn fields(
    bytes: &[u8],
    mut read: impl FnMut(u32, &mut CodedInputStream<'_>) -> protobuf::Result<bool>,
) -> Result<(), String> {
    let mut input = CodedInputStream::from_bytes(bytes);
    let mut scan = || -> protobuf::Result<()> {
        while let Some(tag) = input.read_raw_tag_or_eof()? {
            if !read(tag, &mut input)? {
                let wire = WireType::new(tag & 7).ok_or_else(|| std::io::Error::other("invalid protobuf wire type"))?;
                input.skip_field(wire)?;
            }
        }
        Ok(())
    };
    scan().map_err(|_| STEAM_NO_ANSWER.into())
}
