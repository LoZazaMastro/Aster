use std::{path::{Path, PathBuf}, sync::{Arc, Mutex}, time::{Duration, Instant}};
use serde::Serialize;

#[path = "youtube_music_order.rs"]
mod youtube_music_order;
#[cfg(windows)]
#[path = "youtube_music_native.rs"]
mod native;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    #[default]
    Idle,
    Waiting,
    Verifying,
    Connected,
    Closed,
    Consent,
    TimedOut,
    Failed,
}

#[derive(Clone, Copy, Default, Serialize)]
pub struct YouTubeMusicStatus { phase: Phase }

#[derive(Clone, serde::Deserialize, Serialize)]
pub struct YouTubeMusicItem {
    id: String,
    section: Option<String>,
    description: Option<String>,
    background: Option<String>,
    portrait: Option<String>,
    title: String,
    subtitle: Option<String>,
    art: Option<String>,
    kind: String,
    path: String,
}

#[derive(Clone)]
pub struct YouTubeMusic(Arc<Mutex<MusicSession>>, #[cfg(windows)] Arc<Mutex<Player>>, #[cfg(windows)] tauri::AppHandle);

#[cfg(windows)]
impl YouTubeMusic {
    pub(crate) fn set_preview_gain(&self, gain: f32) -> Result<(), &'static str> {
        let mut player = self.1.lock().map_err(|_| "youtube-music-content")?;
        player.preview_gain = f64::from(gain);
        if let Some(audio) = &player.audio { audio.volume(player.volume * player.preview_gain); }
        Ok(())
    }
}

struct MusicSession {
    app: tauri::AppHandle,
    profile: PathBuf,
    phase: Phase,
    #[cfg(windows)]
    browser: Option<Browser>,
    deadline: Option<Instant>,
    #[cfg(windows)]
    next_account_probe: Option<Instant>,
    catalogue_tracks: Vec<YouTubeMusicItem>,
    #[cfg(windows)]
    details: std::collections::VecDeque<(String, Instant, Vec<YouTubeMusicItem>)>,
}

impl YouTubeMusic {
    pub fn new(app: tauri::AppHandle, data_root: &Path) -> Self {
        let profile = crate::paths::get().webview("youtube-music-webview");
        #[cfg(windows)]
        let player = Player::new(data_root, app.clone());
        Self(Arc::new(Mutex::new(MusicSession {
            app: app.clone(),
            phase: if profile.join("aster-linked").is_file() { Phase::Connected } else { Phase::Idle },
            profile,
            #[cfg(windows)]
            browser: None,
            deadline: None,
            #[cfg(windows)]
            next_account_probe: None,
            catalogue_tracks: Vec::new(),
            #[cfg(windows)]
            details: Default::default(),
        })), #[cfg(windows)] player, #[cfg(windows)] app)
    }
}

const ORIGIN: &str = "https://music.youtube.com";
const SIGN_IN: &str = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";
const WAIT_LIMIT: Duration = Duration::from_secs(300);
const SIGN_IN_STATE: &str = include_str!("youtube_music_sign_in.js");
const READ_CATALOG: &str = include_str!("youtube_music_catalog.js");
const ARTWORK: &str = include_str!("youtube_music_artwork.js");

fn catalog_expression(saved_artists: bool) -> String {
    format!("(() => {{ const chooseArtwork = {ARTWORK}; const collectSavedArtists = {saved_artists}; return {READ_CATALOG}; }})()")
}

/// Accept only first-party catalogue and playback paths. Renderer callers cannot use the
/// browser as a general navigation or script-evaluation service.
fn content_url(path: &str) -> Option<reqwest::Url> {
    if !path.starts_with('/') || path.starts_with("//") || path.contains(['\\', '\r', '\n', '#']) {
        return None;
    }
    let url = reqwest::Url::parse(&format!("{ORIGIN}{path}")).ok()?;
    let good_id = |value: &str| {
        !value.is_empty() && value.len() <= 150 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    };
    let valid = match url.path() {
        "/" | "/explore" | "/library" | "/library/playlists" | "/library/songs" | "/library/albums" | "/library/artists" | "/search" => true,
        "/watch" => url.query_pairs().any(|(k, v)| k == "v" && v.len() == 11 && good_id(&v)),
        "/playlist" => url.query_pairs().any(|(k, v)| k == "list" && good_id(&v)),
        path => path.strip_prefix("/browse/").or_else(|| path.strip_prefix("/channel/")).is_some_and(good_id),
    };
    (valid && url.origin().ascii_serialization() == ORIGIN).then_some(url)
}

#[cfg(windows)]
use serde_json::Value;
#[cfg(windows)]
use tauri::{Manager, WebviewWindow, WebviewWindowBuilder, WebviewUrl};
#[cfg(windows)]
const ACCOUNT_WINDOW: &str = "ytmusic-account";
#[cfg(windows)]
const VERIFY_WINDOW: &str = "ytmusic-verify";
#[cfg(windows)]
const CONSENT_WINDOW: &str = "ytmusic-consent";
#[cfg(windows)]
const CATALOG_WINDOW: &str = "ytmusic-catalog";


#[cfg(windows)]
fn allowed_page(url: &tauri::Url) -> bool {
    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && (matches!(url.host_str(), Some("music.youtube.com" | "www.youtube.com" | "youtube.com" |
            "accounts.google.com" | "consent.youtube.com" | "consent.google.com" | "accounts.youtube.com"))
            || (url.path() == "/accounts/SetSID" && matches!(url.host_str(), Some(
                "www.google.com" | "www.google.it" | "www.google.co.uk" | "www.google.com.pk" |
                "www.google.de" | "www.google.fr" | "www.google.es" | "www.google.at" |
                "www.google.ch" | "www.google.be" | "www.google.nl" | "www.google.ie"))))
}

#[cfg(windows)]
struct Browser {
    app: tauri::AppHandle,
    profile: PathBuf,
}

#[cfg(windows)]
impl Browser {
    fn window(&self, label: &str, url: &tauri::Url) -> Option<WebviewWindow> {
        self.app.get_window("main")?;
        if let Some(window) = self.app.get_webview_window(label) {
            if label != CATALOG_WINDOW || window.url().ok().as_ref() != Some(url) {
                window.navigate(url.clone()).ok()?;
            }
            return Some(window);
        }
        let account = matches!(label, ACCOUNT_WINDOW | CONSENT_WINDOW);
        let builder = WebviewWindowBuilder::new(&self.app, label, WebviewUrl::External(url.clone()));
        let builder = if label == ACCOUNT_WINDOW {
            builder.decorations(true).resizable(true).center()
        } else if account { crate::login_window::configure(&self.app, builder) } else { builder };
        // WebView2 rejects a second environment with different process options when a
        // Windows policy or runtime override places the profiles in the same data folder.
        let builder = if let Some(args) = crate::login_window::browser_args(&self.app) {
            builder.additional_browser_args(args)
        } else { builder };
        let window = builder
            .title(if label == ACCOUNT_WINDOW { "Google · YouTube Music" } else if account { "Google · Aster" } else { "YouTube Music · Aster" })
            .data_directory(self.profile.clone())
            .inner_size(if account { 620.0 } else { 1280.0 }, 800.0)
            .visible(account).focused(account).skip_taskbar(!account).devtools(false)
            .on_navigation(allowed_page)
            .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
            .build().map_err(|error| crate::log::warn(&format!("YouTube Music WebView2 initialization: {error}"))).ok()?;
        if account { crate::login_window::track(&window); }
        {
            // The catalog and account pages can mount YouTube's own autoplay player.
            // All audio is produced by the native player.
            use windows::core::Interface;
            use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
            let _ = window.with_webview(|view| unsafe {
                if let Ok(audio) = view.controller().CoreWebView2().and_then(|core| core.cast::<ICoreWebView2_8>()) {
                    let _ = audio.SetIsMuted(true);
                }
            });
        }
        Some(window)
    }

    fn evaluate(&self, session: &str, expression: &str, _gesture: bool) -> Option<Value> {
        let window = self.app.get_webview_window(session)?;
        let (tx, rx) = std::sync::mpsc::channel();
        window.eval_with_callback(expression, move |json| {
            let _ = tx.send(serde_json::from_str::<Value>(&json).ok());
        }).ok()?;
        rx.recv_timeout(Duration::from_secs(3)).ok().flatten()
    }

    fn wait_on(&mut self, session: &str, url: &reqwest::Url, expression: &str, play: bool) -> Option<Value> {
        let route = serde_json::to_string(url.as_str()).ok()?;
        let same_query = if play {
            "actual.getAll('v').length === 1 && expected.searchParams.getAll('v').length === 1 && actual.get('v') === expected.searchParams.get('v')"
        } else {
            "actual.toString() === expected.searchParams.toString()"
        };
        let script = format!("(() => {{ const expected = new URL({route}); const actual = new URLSearchParams(location.search); return location.origin === '{ORIGIN}' && location.pathname === expected.pathname && ({same_query}) ? ({expression}) : null; }})()");
        // First navigation can still be hydrating after eight seconds on a cold profile.
        let until = Instant::now() + Duration::from_secs(if play { 18 } else { 20 });
        while Instant::now() < until {
            if let Some(value) = self.evaluate(session, &script, play).filter(|value| !value.is_null()) {
                return Some(value);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        None
    }

    fn requires_consent(&self, session: &str) -> bool {
        self.app.get_webview_window(session).and_then(|w| w.url().ok())
            .is_some_and(|url| matches!(url.host_str(), Some("consent.youtube.com" | "consent.google.com")))
    }
}

#[cfg(windows)]
pub fn pause_if_open(app: &tauri::AppHandle) {
    if let Some(service) = app.try_state::<YouTubeMusic>() {
        if let Ok(mut player) = service.1.lock() {
            let _ = player.change(YouTubePlayerChange { action: Some("pause".into()), ..Default::default() });
        }
    }
}

#[cfg(windows)]
pub(crate) fn playback_levels(_app: &tauri::AppHandle) -> crate::spotify_pcm::PlaybackLevels {
    native::levels()
}
#[cfg(windows)]
pub fn close_windows(app: &tauri::AppHandle) {
    pause_if_open(app);
    for label in [ACCOUNT_WINDOW, VERIFY_WINDOW, CONSENT_WINDOW, CATALOG_WINDOW] {
        if let Some(window) = app.get_webview_window(label) { let _ = window.destroy(); }
    }
}

#[cfg(windows)]
impl MusicSession {
    fn close_sign_in(&mut self) {
        for label in [ACCOUNT_WINDOW, VERIFY_WINDOW] {
            if let Some(window) = self.app.get_webview_window(label) { let _ = window.destroy(); }
        }
        self.next_account_probe = None;
        self.deadline = None;
    }

    fn start(&mut self) -> Phase {
        self.details.clear();
        if let Some(window) = self.app.get_webview_window(ACCOUNT_WINDOW) {
            let _ = window.show();
            let _ = window.set_focus();
        } else {
            let Ok(browser) = self.content_browser() else { return Phase::Failed; };
            if browser.window(ACCOUNT_WINDOW, &SIGN_IN.parse().unwrap()).is_none() { return Phase::Failed; }
        }
        self.deadline = Some(Instant::now() + WAIT_LIMIT);
        self.next_account_probe = None;
        Phase::Waiting
    }

    fn record_link(&self, signed_in: bool) {
        let marker = self.profile.join("aster-linked");
        if signed_in { let _ = std::fs::write(marker, []); }
        else if marker.is_file() { let _ = std::fs::remove_file(marker); }
    }

    fn verify(&mut self) -> Phase { self.poll() }

    fn poll(&mut self) -> Phase {
        if !matches!(self.phase, Phase::Waiting | Phase::Verifying) { return self.phase; }
        let account = self.app.get_webview_window(ACCOUNT_WINDOW);
        let connected = |label: &str| {
            self.app.get_webview_window(label).and_then(|w| w.url().ok())
                .is_some_and(|url| url.origin().ascii_serialization() == ORIGIN)
                && self.browser.as_ref().and_then(|b| b.evaluate(label, SIGN_IN_STATE, false))
                    .as_ref().and_then(Value::as_str) == Some("connected")
        };
        if connected(ACCOUNT_WINDOW) || connected(VERIFY_WINDOW) {
            self.record_link(true);
            self.close_sign_in();
            return Phase::Connected;
        }
        if self.deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            self.close_sign_in();
            return Phase::TimedOut;
        }
        if account.is_none() {
            self.close_sign_in();
            return Phase::Closed;
        }
        // Google may leave the challenge tab open after phone approval. Ask YouTube
        // Music in the same isolated profile whether its own account is now active.
        let now = Instant::now();
        if self.next_account_probe.is_none_or(|due| now >= due) {
            self.next_account_probe = Some(now + Duration::from_secs(12));
            if let Some(browser) = &self.browser { browser.window(VERIFY_WINDOW, &ORIGIN.parse().unwrap()); }
        }
        Phase::Waiting
    }

    fn content_browser(&mut self) -> Result<&mut Browser, &'static str> {
        std::fs::create_dir_all(&self.profile).map_err(|_| "youtube-music-browser")?;
        Ok(self.browser.get_or_insert_with(|| Browser { app: self.app.clone(), profile: self.profile.clone() }))
    }
    fn browse(&mut self, url: reqwest::Url, personal: bool) -> Result<Vec<YouTubeMusicItem>, &'static str> {
        let detail = matches!(url.path(), "/playlist") || url.path().starts_with("/browse/") || url.path().starts_with("/channel/");
        if !detail { return self.browse_catalog(url, personal, &catalog_expression(false)); }
        let key = url.as_str().to_owned();
        self.details.retain(|(_, time, _)| time.elapsed() < Duration::from_secs(300));
        if let Some((_, _, items)) = self.details.iter().find(|(path, _, _)| path == &key) {
            self.catalogue_tracks = items.iter().filter(|i| i.kind == "track").cloned().collect();
            return Ok(items.clone());
        }
        let items = self.browse_catalog(url, personal, &catalog_expression(false))?;
        if !items.is_empty() {
            if self.details.len() >= 12 { self.details.pop_front(); }
            self.details.push_back((key, Instant::now(), items.clone()));
        }
        Ok(items)
    }

    fn saved_artists(&mut self) -> Result<Vec<YouTubeMusicItem>, &'static str> {
        let expression = catalog_expression(true);
        let mut result = self.browse_catalog(content_url("/library/songs").unwrap(), true, &expression)?;
        let mut known: std::collections::HashSet<_> = result.iter().map(|item| item.id.clone()).collect();
        if let Ok(albums) = self.browse_catalog(content_url("/library/albums").unwrap(), true, &expression) {
            result.extend(albums.into_iter().filter(|item| known.insert(item.id.clone())));
        }
        Ok(result)
    }

    fn browse_catalog(&mut self, url: reqwest::Url, personal: bool, expression: &str) -> Result<Vec<YouTubeMusicItem>, &'static str> {
        let browser = self.content_browser()?;
        browser.window(CATALOG_WINDOW, &url).ok_or("youtube-music-content")?;
        let tab = CATALOG_WINDOW;
        let value = match browser.wait_on(&tab, &url, expression, false) {
            Some(value) => value,
            None => {
                let consent = browser.requires_consent(&tab);
                return Err(if consent { "youtube-music-consent" } else { "youtube-music-content" });
            }
        };
        let verified = value["signedIn"].as_bool();
        if verified == Some(true) {
            self.phase = Phase::Connected;
            self.record_link(true);
        } else if verified == Some(false) {
            if self.phase == Phase::Connected { self.details.clear(); }
            self.phase = Phase::Idle;
            self.record_link(false);
        }
        if personal && verified != Some(true) { return Err("youtube-music-not-connected"); }
        let mut items: Vec<YouTubeMusicItem> = serde_json::from_value(value["items"].clone()).map_err(|_| "youtube-music-content")?;
        items.retain(|item| content_url(&item.path).is_some());
        // Only play a sequence from a selected collection, rather than mixing unrelated
        // suggestions from the homepage or search.
        self.catalogue_tracks = if url.path() == "/playlist" || url.path().starts_with("/browse/MPRE") || url.path().starts_with("/browse/VL") {
            items.clone()
        } else {
            Vec::new()
        };
        Ok(items)
    }

}

async fn operation<T: Send + 'static>(
    service: &YouTubeMusic, f: impl FnOnce(&mut MusicSession) -> T + Send + 'static,
) -> Result<T, &'static str> {
    let session = service.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut state = session.lock().map_err(|_| "youtube-music-browser")?;
        Ok(f(&mut state))
    }).await.map_err(|_| "youtube-music-browser")?
}

#[tauri::command]
pub async fn youtube_music_start(service: tauri::State<'_, YouTubeMusic>) -> Result<YouTubeMusicStatus, &'static str> {
    let session = service.0.clone();
    let (status, started) = operation(&service, |state| {
        #[cfg(windows)]
        { state.phase = state.start(); }
        #[cfg(not(windows))]
        { state.phase = Phase::Failed; }
        (YouTubeMusicStatus { phase: state.phase }, state.deadline)
    }).await?;
    #[cfg(windows)]
    if status.phase == Phase::Waiting {
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(550)).await;
                let session = session.clone();
                let waiting = tauri::async_runtime::spawn_blocking(move || {
                    let Ok(mut state) = session.lock() else { return false; };
                    if state.deadline != started || state.phase != Phase::Waiting { return false; }
                    state.phase = state.poll();
                    state.phase == Phase::Waiting
                }).await.unwrap_or(false);
                if !waiting { break; }
            }
        });
    }
    Ok(status)
}

#[tauri::command]
pub async fn youtube_music_status(service: tauri::State<'_, YouTubeMusic>, verify: Option<bool>) -> Result<YouTubeMusicStatus, &'static str> {
    operation(&service, move |state| {
        #[cfg(windows)]
        { state.phase = if verify == Some(true) { state.verify() } else { state.poll() }; }
        #[cfg(not(windows))]
        let _ = verify;
        YouTubeMusicStatus { phase: state.phase }
    }).await
}

#[tauri::command]
pub async fn youtube_music_cancel(service: tauri::State<'_, YouTubeMusic>) -> Result<YouTubeMusicStatus, &'static str> {
    operation(&service, |state| {
        if matches!(state.phase, Phase::Waiting | Phase::Verifying) {
            #[cfg(windows)]
            state.close_sign_in();
            state.phase = Phase::Idle;
        }
        YouTubeMusicStatus { phase: state.phase }
    }).await
}

#[tauri::command]
pub async fn youtube_music_consent(app: tauri::AppHandle, service: tauri::State<'_, YouTubeMusic>) -> Result<bool, &'static str> {
    #[cfg(windows)]
    {
        let host = app.clone();
        operation(&service, move |state| {
            let browser = state.content_browser()?;
            let target = host.get_webview_window(CATALOG_WINDOW).and_then(|window| window.url().ok())
                .filter(|url| allowed_page(url) && matches!(url.host_str(), Some("consent.google.com" | "consent.youtube.com")))
                .unwrap_or_else(|| ORIGIN.parse().unwrap());
            browser.window(CONSENT_WINDOW, &target).ok_or("youtube-music-browser")?;
            Ok::<_, &'static str>(())
        }).await??;
        let deadline = tokio::time::Instant::now() + WAIT_LIMIT;
        while let Some(window) = app.get_webview_window(CONSENT_WINDOW) {
            if window.url().ok().is_some_and(|url| url.host_str() == Some("music.youtube.com")) {
                let _ = window.close();
                return Ok(true);
            }
            if tokio::time::Instant::now() >= deadline { let _ = window.close(); break; }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    Ok(false)
}

#[tauri::command]
pub async fn youtube_music_disconnect(service: tauri::State<'_, YouTubeMusic>) -> Result<YouTubeMusicStatus, &'static str> {
    #[cfg(windows)]
    { let mut player = service.1.lock().map_err(|_| "youtube-music-content")?; player.reset(); }
    operation(&service, |state| {
        #[cfg(windows)]
        {
            let browser = state.content_browser()?;
            let window = browser.app.get_webview_window(CATALOG_WINDOW)
                .or_else(|| browser.window(CATALOG_WINDOW, &ORIGIN.parse().unwrap()))
                .ok_or("youtube-music-browser")?;
            window.clear_all_browsing_data().map_err(|_| "youtube-music-browser")?;
            close_windows(&state.app);
            state.browser = None;
            state.record_link(false);
            state.catalogue_tracks.clear();
            state.details.clear();
            state.deadline = None;
        }
        state.phase = Phase::Idle;
        Ok(YouTubeMusicStatus { phase: state.phase })
    }).await?
}

#[tauri::command]
pub async fn youtube_music_browse(
    service: tauri::State<'_, YouTubeMusic>, section: String, query: Option<String>, path: Option<String>,
) -> Result<Vec<YouTubeMusicItem>, &'static str> {
    let (url, personal) = match (path, query.filter(|query| !query.trim().is_empty()), section.as_str()) {
        (Some(path), _, _) => {
            let url = content_url(&path).filter(|url| url.path() != "/watch");
            let personal = url.as_ref().is_some_and(|url| url.path().starts_with("/library"));
            (url, personal)
        },
        (None, Some(query), _) => {
            let mut url = content_url("/search").unwrap();
            url.query_pairs_mut().append_pair("q", &query.trim().chars().take(160).collect::<String>());
            (Some(url), false)
        }
        (None, None, "home") => (content_url("/"), false),
        (None, None, "library") => (content_url("/library"), true),
        _ => (None, false),
    };
    let url = url.ok_or("youtube-music-content")?;
    #[cfg(windows)]
    { operation(&service, move |state| {
        let home = url.path() == "/";
        if url.path() == "/library/artists" { return state.saved_artists(); }
        match state.browse(url, personal) {
            Ok(mut items) if home && !items.iter().any(|item| item.kind == "album" || item.kind == "playlist") => {
                let supplemental = state.browse(content_url("/explore").unwrap(), false);
                if items.is_empty() { return supplemental; }
                if let Ok(extra) = supplemental {
                    let mut seen: std::collections::HashSet<_> = items.iter().map(|item| (item.kind.clone(), item.id.clone())).collect();
                    items.extend(extra.into_iter().filter(|item| seen.insert((item.kind.clone(), item.id.clone()))));
                }
                Ok(items)
            },
            Err("youtube-music-content") if home => state.browse(content_url("/explore").unwrap(), false),
            result => result,
        }
    }).await? }
    #[cfg(not(windows))]
    { let _ = (service, url, personal); Err("youtube-music-browser") }
}

#[tauri::command]
pub async fn youtube_music_open(service: tauri::State<'_, YouTubeMusic>, path: String, queue: Option<Vec<YouTubeMusicItem>>) -> Result<(), &'static str> {
    let url = content_url(&path).filter(|url| url.path() == "/watch").ok_or("youtube-music-content")?;
    #[cfg(windows)]
    {
        let items = match queue {
            Some(items) => items,
            None => operation(&service, |state| state.catalogue_tracks.clone()).await?,
        };
        if items.len() > 2500 { return Err("youtube-music-content"); }
        let mut order = youtube_music_order::Order::start(&items, &path);
        if order.current.is_none() {
            let id = video_id(&url)?;
            let selected = YouTubeMusicItem { id, path: path.clone(), title: String::new(), kind: "track".into(), subtitle: None, art: None, section: None, description: None, background: None, portrait: None };
            order = youtube_music_order::Order::start(&[selected], &path);
        }
        let gen = service.1.lock().map_err(|_| "youtube-music-content")?.reserve();
        load_order(service.2.clone(), service.1.clone(), order, gen).await
    }
    #[cfg(not(windows))]
    { let _ = (service, url, queue); Err("youtube-music-browser") }
}
#[cfg(test)]
mod tests {
    use super::content_url;
    #[test]
    fn catalogue_and_playback_stay_on_the_pinned_origin() {
        for path in ["/", "/library", "/search?q=ab", "/watch?v=dQw4w9WgXcQ", "/playlist?list=PL_A", "/browse/MPREb_foo"] {
            assert!(content_url(path).is_some(), "{path}");
        }
        for path in ["https://music.youtube.com", "//accounts.google.com/ServiceLogin", "/\\evil.example", "/watch?v=x", "/redirect?q=https://example.net", "/browse/../foo", "/playlist?list=a%2Fb"] {
            assert!(content_url(path).is_none(), "{path}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn remote_views_are_pinned_to_the_service() {
        for url in [
            "https://music.youtube.com/",
            "https://accounts.google.com/ServiceLogin",
            "https://www.google.it/accounts/SetSID",
            "https://www.google.co.uk/accounts/SetSID",
        ] {
            assert!(super::allowed_page(&url.parse().unwrap()));
        }
        for url in [
            "https://accounts.google.com.attacker.invalid/",
            "https://www.google.it.attacker.invalid/accounts/SetSID",
            "https://www.google.it/accounts/SetSIDextra",
            "https://www.google.it/url",
            "http://www.google.it/accounts/SetSID",
            "https://music.youtube.com:1234/",
            "https://user@music.youtube.com/",
            "file:///C:/tmp",
        ] {
            assert!(!super::allowed_page(&url.parse().unwrap()));
        }
    }
}

#[derive(Default, serde::Deserialize, Serialize)]
pub struct YouTubePlayerChange { action: Option<String>, position: Option<f64>, volume: Option<f64>, shuffle: Option<bool>, repeat: Option<String> }

#[tauri::command]
pub async fn youtube_music_player(
    service: tauri::State<'_, YouTubeMusic>, change: Option<YouTubePlayerChange>,
) -> Result<Option<serde_json::Value>, &'static str> {
    #[cfg(windows)]
    {
        let change_play = change.as_ref().and_then(|c| c.action.as_deref()).is_some_and(|s| matches!(s,"play"|"toggle"));
        let request = {
            let _switch = crate::music_exclusive::SWITCH.lock().unwrap();
            let mut player = service.1.lock().map_err(|_| "youtube-music-content")?;
            let request = player.change(change.unwrap_or_default())?;
            if change_play && request.is_none() && player.audio.as_ref().is_some_and(native::Audio::playing) {
                crate::music_exclusive::youtube_started(&service.2);
            }
            request
        };
        if let Some((order, generation)) = request { load_order(service.2.clone(), service.1.clone(), order, generation).await?; }
        let mut player = service.1.lock().map_err(|_| "youtube-music-content")?;
        player.snapshot()
    }
    #[cfg(not(windows))]
    { let _ = (service, change); Ok(None) }
}
#[derive(serde::Deserialize, Serialize)]
pub struct YouTubeQueueChange { action: String, id: String, uri: String }

#[tauri::command]
pub async fn youtube_music_queue(
    service: tauri::State<'_, YouTubeMusic>, change: Option<YouTubeQueueChange>,
) -> Result<Option<serde_json::Value>, &'static str> {
    #[cfg(windows)]
    {
        let request = {
            let mut player = service.1.lock().map_err(|_| "youtube-music-content")?;
            if let Some(change) = change {
                let pos = player.order.locate(&change.id, &change.uri).ok_or("youtube-music-content")?;
                match change.action.as_str() {
                    "remove" => { if player.pending { player.invalidate(); } player.order.remove(pos); None }
                    "jump" => { let mut order = player.order.clone(); order.select(pos); Some((order,player.reserve())) }
                    _ => return Err("youtube-music-content"),
                }
            } else { None }
        };
        if let Some((order,generation)) = request { load_order(service.2.clone(),service.1.clone(),order,generation).await?; }
        let player = service.1.lock().map_err(|_| "youtube-music-content")?;
        Ok(player.order.current.as_ref().map(|_| player.order.snapshot()))
    }
    #[cfg(not(windows))]
    { let _ = (service, change); Ok(None) }
}

#[cfg(windows)]
fn video_id(url: &reqwest::Url) -> Result<String, &'static str> {
    let mut ids = url.query_pairs().filter(|(k, _)| k == "v");
    let value = ids.next().ok_or("youtube-music-content")?.1;
    if ids.next().is_some() || value.len() != 11 {
        return Err("youtube-music-content");
    }
    Ok(value.into_owned())
}

#[cfg(windows)]
struct Player {
    audio: Option<native::Audio>,
    order: youtube_music_order::Order,
    volume_path: PathBuf,
    volume: f64,
    preview_gain: f64,
    shuffle: bool,
    repeat: String,
    generation: u64,
    cancel: tokio::sync::watch::Sender<bool>,
    pending: bool,
    auto_advance: bool,
    seek: Option<(f64, bool)>,
}

#[cfg(windows)]
type TrackRequest = (youtube_music_order::Order, u64);

#[cfg(windows)]
impl Player {
    fn new(dir: &Path, app: tauri::AppHandle) -> Arc<Mutex<Self>> {
        let volume_path = dir.join("youtube-music-volume");
        let player = Arc::new(Mutex::new(Self {
            audio: None,
            order: Default::default(),
            volume: crate::music_volume::load(&volume_path).unwrap_or(1.),
            preview_gain: 1.0,
            volume_path,
            shuffle: false,
            repeat: "off".into(),
            generation: 0,
            cancel: tokio::sync::watch::channel(false).0,
            pending: false,
            auto_advance: false,
            seek: None,
        }));
        let weak = Arc::downgrade(&player);
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(450)).await;
                let Some(state) = weak.upgrade() else {
                    break;
                };
                let next = {
                    let Ok(mut player) = state.lock() else {
                        break;
                    };
                    if player.pending
                        || !player.auto_advance
                        || !player.audio.as_ref().is_some_and(native::Audio::ended)
                    {
                        continue;
                    }
                    player.auto_advance = false;
                    if player.audio.as_mut().is_some_and(native::Audio::failed) {
                        continue;
                    }
                    player.next(true)
                };
                if let Some((order, generation)) = next {
                    if load_order(app.clone(), state, order, generation)
                        .await
                        .is_err()
                    {
                        crate::log::warn("YouTube Music could not start the next track");
                    }
                }
            }
        });
        player
    }

    fn invalidate(&mut self) {
        self.cancel.send_replace(true);
        self.generation = self.generation.wrapping_add(1);
        self.pending = false;
        self.seek = None;
    }

    fn reserve(&mut self) -> u64 {
        self.invalidate();
        self.cancel = tokio::sync::watch::channel(false).0;
        self.pending = true;
        self.generation
    }

    fn reset(&mut self) {
        self.invalidate();
        self.auto_advance = false;
        self.audio = None;
        self.order = Default::default();
    }

    fn next(&mut self, automatic: bool) -> Option<TrackRequest> {
        self.order.current.as_ref()?;
        let mut order = self.order.clone();
        if !(automatic && self.repeat == "one") {
            if !order.next.is_empty() {
                let index = if self.shuffle {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .subsec_nanos() as usize
                        % order.next.len()
                } else {
                    0
                };
                order.advance(index);
            } else if self.repeat == "all" {
                order.rewind();
            } else {
                return None;
            }
        }
        Some((order, self.reserve()))
    }

    fn change(
        &mut self,
        change: YouTubePlayerChange,
    ) -> Result<Option<TrackRequest>, &'static str> {
        if let Some(volume) = change.volume.filter(|n| n.is_finite()) {
            self.volume = volume.clamp(0., 1.);
            crate::music_volume::save(&self.volume_path, self.volume);
            if let Some(audio) = &self.audio {
                audio.volume(self.volume * self.preview_gain);
            }
        }
        if let Some(shuffle) = change.shuffle {
            self.shuffle = shuffle;
        }
        if let Some(repeat) = change.repeat {
            if !matches!(repeat.as_str(), "off" | "one" | "all") {
                return Err("youtube-music-content");
            }
            self.repeat = repeat;
        }
        if let Some(position) = change.position {
            let Some(audio) = &self.audio else {
                return Ok(None);
            };
            if !position.is_finite() || position < 0. || audio.duration <= 0. {
                return Err("youtube-music-content");
            }
            let seek = (
                position.min((audio.duration - 0.05).max(0.)),
                audio.playing(),
            );
            let generation = self.reserve();
            self.seek = Some(seek);
            return Ok(Some((self.order.clone(), generation)));
        }
        let Some(action) = change.action.as_deref() else {
            return Ok(None);
        };
        if action == "pause" || (action == "toggle" && (self.audio.as_ref().is_some_and(native::Audio::playing) || self.audio.is_none() && self.pending)) {
            self.invalidate();
            self.auto_advance = false;
            if let Some(audio) = &self.audio {
                audio.pause();
            }
            return Ok(None);
        }
        let Some(audio) = &self.audio else {
            return Ok(None);
        };
        match action {
            "next" => Ok(self.next(false)),
            "previous" => {
                let mut order = self.order.clone();
                if audio.elapsed() < 3. {
                    order.previous();
                }
                Ok(Some((order, self.reserve())))
            }
            "toggle" | "play" if audio.ended() => Ok(Some((self.order.clone(), self.reserve()))),
            "toggle" | "play" => {
                audio.play();
                self.auto_advance = true;
                Ok(None)
            }
            _ => Err("youtube-music-content"),
        }
    }

    fn snapshot(&mut self) -> Result<Option<Value>, &'static str> {
        let Some(audio) = self.audio.as_mut() else {
            return Ok(None);
        };
        if audio.failed() {
            return Err("youtube-music-content");
        }
        let Some(current) = self.order.current.as_ref() else {
            return Ok(None);
        };
        Ok(Some(serde_json::json!({
            "title": if current.title.is_empty(){&audio.title}else{&current.title},
            "artist":current.artist.as_deref().unwrap_or(""),"album":null,"cover":current.art,
            "duration":audio.duration,"elapsed":audio.elapsed(),"volume":self.volume,"playing":audio.playing(),
            "shuffle":self.shuffle,"repeat":self.repeat,"canShuffle":true,"canRepeat":true
        })))
    }
}

#[cfg(windows)]
async fn load_order(
    app: tauri::AppHandle,
    state: Arc<Mutex<Player>>,
    order: youtube_music_order::Order,
    generation: u64,
) -> Result<(), &'static str> {
    let result: Result<Option<native::Audio>, &'static str> = async {
        let current = order.current.as_ref().ok_or("youtube-music-content")?;
        let url = content_url(&current.uri).ok_or("youtube-music-content")?;
        let (volume, offset, mut cancel) = {
            let player = state.lock().map_err(|_| "youtube-music-content")?;
            if player.generation != generation { return Ok(None); }
            (player.volume * player.preview_gain, player.seek.map_or(0., |s| s.0), player.cancel.subscribe())
        };
        let id = video_id(&url)?;
        let media = tokio::select! {
            biased;
            _ = cancel.wait_for(|value| *value) => return Ok(None),
            result = crate::youtube_audio::resolve_youtube_audio(app.clone(), id) =>
                result.map_err(|_| "youtube-music-content")?,
        };
        let host = app.clone();
        let audio = tauri::async_runtime::spawn_blocking(move || {
            native::Audio::open(&host, media, volume, offset, Some(cancel))
        })
        .await
        .map_err(|_| "youtube-music-content")??;
        Ok(Some(audio))
    }
    .await;
    let _switch = crate::music_exclusive::SWITCH.lock().unwrap();
    let mut player = state.lock().map_err(|_| "youtube-music-content")?;
    if player.generation != generation {
        return Ok(());
    }
    player.pending = false;
    if let Some(audio) = result? {
        audio.volume(player.volume * player.preview_gain);
        player.audio = Some(audio);
        player.order = order;
        let play = player.seek.take().is_none_or(|s| s.1);
        if play {
            player.audio.as_ref().unwrap().play();
            crate::music_exclusive::youtube_started(&app);
        }
        player.auto_advance = play;
    }
    Ok(())
}

#[cfg(all(windows,test))]
mod cancellation_tests {
    use super::*;
    #[test]
    fn toggle_during_preroll_cancels_the_pending_source_without_cancelling_its_replacement() {
        let mut player = Player { audio: None, order: Default::default(), volume_path: PathBuf::new(),
            volume: 0., preview_gain: 1., shuffle: false, repeat: "off".into(), generation: 0, cancel: tokio::sync::watch::channel(false).0,
            pending: false, auto_advance: false, seek: None };
        let first = player.reserve();
        let old = player.cancel.subscribe();
        player.change(YouTubePlayerChange { action: Some("toggle".into()), ..Default::default() }).unwrap();
        assert!(*old.borrow());
        assert!(!player.pending);
        let next = player.reserve();
        let current = player.cancel.subscribe();
        assert_ne!(first,next);
        assert!(!*current.borrow());
        player.reset();
        assert!(*current.borrow());
    }
}
