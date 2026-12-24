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
    /// What the catalogue knows besides the row's text: shelf, artist, album, length.
    #[serde(default)]
    more: Option<serde_json::Value>,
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
const ASK_CATALOG: &str = include_str!("youtube_music_innertube.js");
const ASK_PLAYER: &str = include_str!("youtube_music_player.js");
/// Lists given before their end (a playlist of thousands of tracks): the page goes on reading the rest,
/// and the next read of the same list gets it whole.
static PARTIAL: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether the last read of this list stopped before its end.
#[tauri::command]
pub fn youtube_music_partial(path: String) -> bool {
    content_url(&path).is_some_and(|url| PARTIAL.lock().unwrap().iter().any(|kept| kept == url.as_str()))
}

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
        // The sign-in is Aster's own sign-in page, as Spotify's: full screen, no frame, over Aster's
        // window, with the pad, Aster's keyboard and Back to leave. Never a window of the PC.
        let builder = if account { crate::login_window::configure(&self.app, builder) } else { builder.inner_size(1280.0, 800.0) };
        // WebView2 rejects a second environment with different process options when a
        // Windows policy or runtime override places the profiles in the same data folder.
        let builder = if let Some(args) = crate::login_window::browser_args(&self.app) {
            builder.additional_browser_args(args)
        } else { builder };
        let window = builder
            .title(if label == ACCOUNT_WINDOW { "Google · YouTube Music" } else if account { "Google · Aster" } else { "YouTube Music · Aster" })
            .data_directory(self.profile.clone())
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
            crate::youtube_audio::account_changed();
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
        if !items.is_empty() && !PARTIAL.lock().unwrap().contains(&key) {
            if self.details.len() >= 12 { self.details.pop_front(); }
            self.details.push_back((key, Instant::now(), items.clone()));
        }
        Ok(items)
    }

    fn saved_artists(&mut self) -> Result<Vec<YouTubeMusicItem>, &'static str> {
        // The service's own list of the library's artists, with their pictures.
        if let Ok(artists) = self.browse_catalog(content_url("/library/artists").unwrap(), true, &catalog_expression(false)) {
            if artists.iter().any(|item| item.kind == "artist") { return Ok(artists); }
        }
        let expression = catalog_expression(true);
        let mut result = self.browse_by(content_url("/library/songs").unwrap(), true, &expression, false)?;
        let mut known: std::collections::HashSet<_> = result.iter().map(|item| item.id.clone()).collect();
        if let Ok(albums) = self.browse_by(content_url("/library/albums").unwrap(), true, &expression, false) {
            result.extend(albums.into_iter().filter(|item| known.insert(item.id.clone())));
        }
        Ok(result)
    }

    /// The list asked of the service itself from inside its own page, the way the page does (and
    /// ytmusicapi, YouTube.js and the players built on them): one answer with every cover and the rest of a
    /// long list, in a fraction of the time a whole page takes to load and be read. Nothing when the page is
    /// not ready or the answer is not the expected one: the page is then read as before.
    fn ask_directly(&mut self, url: &reqwest::Url) -> Option<Value> {
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let browser = self.content_browser().ok()?;
        let there = browser.app.get_webview_window(CATALOG_WINDOW).and_then(|window| window.url().ok())
            .is_some_and(|at| at.origin().ascii_serialization() == ORIGIN);
        if !there { browser.window(CATALOG_WINDOW, &ORIGIN.parse().ok()?)?; }
        let path = serde_json::to_string(&format!("{}{}", url.path(), url.query().map(|query| format!("?{query}")).unwrap_or_default())).ok()?;
        let started = Instant::now();
        // A cold profile takes its time to load the page the questions are asked from.
        let ready_by = started + Duration::from_secs(if there { 4 } else { 14 });
        let until = started + Duration::from_secs(40);
        while Instant::now() < until {
            if browser.requires_consent(CATALOG_WINDOW) { return None; }
            let key = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let script = format!("(() => {{ if (location.origin !== '{ORIGIN}') return {{ failed: 'origin' }}; const jobs = (window.__asterCatalogue ??= {{}}); const key = 'k{key}'; const chooseArtwork = {ARTWORK}; jobs[key] = {{ done: false }}; ({ASK_CATALOG})({{ path: {path} }}).then((value) => {{ jobs[key] = {{ done: true, value }}; }}, () => {{ jobs[key] = {{ done: true, value: {{ failed: 'error' }} }}; }}); return {{ started: true }}; }})()");
            let read = format!("(() => {{ const job = window.__asterCatalogue?.k{key}; if (!job?.done) return null; delete window.__asterCatalogue.k{key}; return job.value; }})()");
            let mut value = browser.evaluate(CATALOG_WINDOW, &script, false).filter(|value| value["started"] == true).map(|_| Value::Null);
            while value.as_ref().is_some_and(Value::is_null) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(60));
                value = Some(browser.evaluate(CATALOG_WINDOW, &read, false).unwrap_or(Value::Null));
            }
            match value {
                Some(value) if value["items"].is_array() => return Some(value),
                // The page has not loaded its own settings yet.
                Some(value) if matches!(value["failed"].as_str(), Some("context" | "origin")) && Instant::now() < ready_by => {}
                None if Instant::now() < ready_by => {}
                Some(value) => {
                    crate::log::warn(&format!("youtube music catalog path={} way=direct refused ({}), the page is read instead",
                        url.path().chars().take(24).collect::<String>(), value["failed"].as_str().unwrap_or("no answer")));
                    return None;
                }
                None => return None,
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        None
    }

    fn browse_catalog(&mut self, url: reqwest::Url, personal: bool, expression: &str) -> Result<Vec<YouTubeMusicItem>, &'static str> {
        self.browse_by(url, personal, expression, true)
    }

    fn browse_by(&mut self, url: reqwest::Url, personal: bool, expression: &str, direct: bool) -> Result<Vec<YouTubeMusicItem>, &'static str> {
        let started = Instant::now();
        let asked = if direct { self.ask_directly(&url) } else { None };
        let way = if asked.is_some() { "direct" } else { "page" };
        let value = match asked {
            Some(value) => value,
            None => {
                let browser = self.content_browser()?;
                browser.window(CATALOG_WINDOW, &url).ok_or("youtube-music-content")?;
                let tab = CATALOG_WINDOW;
                match browser.wait_on(&tab, &url, expression, false) {
                    Some(value) => value,
                    None => {
                        let consent = browser.requires_consent(&tab);
                        crate::log::warn(&format!("youtube music catalog path={} way=page outcome={} read_ms={}",
                            url.path().chars().take(24).collect::<String>(), if consent { "consent" } else { "no answer" }, started.elapsed().as_millis()));
                        return Err(if consent { "youtube-music-consent" } else { "youtube-music-content" });
                    }
                }
            }
        };
        {
            // Counts only: which list came short, by which way and in how long.
            let rows = value["items"].as_array().map(Vec::as_slice).unwrap_or_default();
            let of = |kind: &str| rows.iter().filter(|row| row["kind"] == kind).count();
            crate::log::info(&format!(
                "youtube music catalog path={} way={way} rows={} (tracks={} albums={} artists={} playlists={}) no_cover={} video_frames={} covers_looked_up={} parts={} left={} asked_again={} signed_in={} read_ms={}",
                url.path().chars().take(24).collect::<String>(), rows.len(), of("track"), of("album"), of("artist"), of("playlist"),
                rows.iter().filter(|row| row["art"].is_null()).count(), value["frames"].as_u64().unwrap_or(0), value["lookedUp"].as_u64().unwrap_or(0), value["pages"].as_u64().unwrap_or(0), value["left"].as_u64().unwrap_or(0), value["again"].as_u64().unwrap_or(0),
                value["signedIn"].as_bool().map_or("unknown", |signed| if signed { "yes" } else { "no" }), started.elapsed().as_millis()));
        }
        {
            let mut partial = PARTIAL.lock().unwrap();
            partial.retain(|kept| kept != url.as_str());
            if value["late"] == true {
                if partial.len() >= 24 { partial.remove(0); }
                partial.push(url.as_str().to_owned());
            }
        }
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
    // A list is being looked at: what the first track needs is made ready meanwhile.
    #[cfg(windows)]
    crate::youtube_audio::warm(&service.2);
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
            let selected = YouTubeMusicItem { id, path: path.clone(), title: String::new(), kind: "track".into(), subtitle: None, art: None, section: None, description: None, background: None, portrait: None, more: None };
            order = youtube_music_order::Order::start(&[selected], &path);
        }
        let (order, gen) = service.1.lock().map_err(|_| "youtube-music-content")?.begin(order);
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
                    "remove" => { player.order.remove(pos); None }
                    "jump" => { let mut order = player.order.clone(); order.select(pos); Some(player.begin(order)) }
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

    /// The chosen track is the current one from now on. Andrea, 24 Dec: the song before went on playing
    /// under the new one's screen, and «next» pressed again while a track loaded asked for the same one.
    fn begin(&mut self, order: youtube_music_order::Order) -> TrackRequest {
        let generation = self.reserve();
        self.auto_advance = false;
        self.audio = None;
        self.order = order.clone();
        (order, generation)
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
        Some(self.begin(order))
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
            // The track is still loading, or did not open.
            if self.order.current.is_none() { return Ok(None); }
            return match action {
                "next" => Ok(self.next(false)),
                "previous" => {
                    let mut order = self.order.clone();
                    order.previous();
                    Ok(Some(self.begin(order)))
                }
                "toggle" | "play" if !self.pending => { let order = self.order.clone(); Ok(Some(self.begin(order))) }
                "toggle" | "play" => Ok(None),
                _ => Err("youtube-music-content"),
            };
        };
        match action {
            "next" => Ok(self.next(false)),
            "previous" => {
                let mut order = self.order.clone();
                if audio.elapsed() < 3. {
                    order.previous();
                }
                Ok(Some(self.begin(order)))
            }
            "toggle" | "play" if audio.ended() => { let order = self.order.clone(); Ok(Some(self.begin(order))) }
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
            // Chosen and still loading: named, at its start, not playing yet.
            let Some(current) = self.order.current.as_ref().filter(|_| self.pending) else { return Ok(None) };
            return Ok(Some(serde_json::json!({
                "title":current.title,"artist":current.artist.as_deref().unwrap_or(""),"album":null,"cover":current.art,
                "duration":0.,"elapsed":0.,"volume":self.volume,"playing":false,"starting":true,
                "shuffle":self.shuffle,"repeat":self.repeat,"canShuffle":true,"canRepeat":true
            })));
        };
        if audio.failed() {
            return Err("youtube-music-content");
        }
        let Some(current) = self.order.current.as_ref() else {
            return Ok(None);
        };
        // Between two tracks nothing is heard, but nobody paused: Aster's own music stays still.
        let starting = !audio.playing() && (self.pending && self.seek.is_none_or(|seek| seek.1) || self.auto_advance && audio.ended());
        Ok(Some(serde_json::json!({
            "title": if current.title.is_empty(){&audio.title}else{&current.title},
            "artist":current.artist.as_deref().unwrap_or(""),"album":null,"cover":current.art,
            "duration":audio.duration,"elapsed":audio.elapsed(),"volume":self.volume,"playing":audio.playing(),"starting":starting,
            "shuffle":self.shuffle,"repeat":self.repeat,"canShuffle":true,"canRepeat":true
        })))
    }
}

/// The signed-in page is there to be asked.
#[cfg(windows)]
pub(crate) fn page_open(app: &tauri::AppHandle) -> bool {
    app.get_webview_window(CATALOG_WINDOW).and_then(|window| window.url().ok()).is_some_and(|url| url.origin().ascii_serialization() == ORIGIN)
}

/// The cookies of the account Aster's own YouTube Music page is signed in with, for a request to youtube.com.
#[cfg(windows)]
pub(crate) async fn account_cookies(app: &tauri::AppHandle) -> Option<Vec<(String, String)>> {
    let window = app.get_webview_window(CATALOG_WINDOW)?;
    tauri::async_runtime::spawn_blocking(move || {
        let cookies = window.cookies_for_url("https://www.youtube.com/".parse().ok()?).ok()?;
        Some(cookies.iter().map(|cookie| (cookie.name().to_owned(), cookie.value().to_owned())).collect())
    }).await.ok().flatten()
}

/// The service's own player, asked from inside the signed-in page for the audio of one track (see
/// youtube_music_player.js). Nothing when the page is not open or does not answer.
#[cfg(windows)]
pub(crate) async fn page_player(app: &tauri::AppHandle, id: &str, timestamp: u64) -> Option<Value> {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let window = app.get_webview_window(CATALOG_WINDOW)?;
    if window.url().ok()?.origin().ascii_serialization() != ORIGIN { return None; }
    let key = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let id = serde_json::to_string(id).ok()?;
    let start = format!("(() => {{ const jobs = (window.__asterPlayer ??= {{}}); jobs.k{key} = null; ({ASK_PLAYER})({id}, {timestamp}).then((value) => {{ jobs.k{key} = value; }}, () => {{ jobs.k{key} = {{ failed: 'error' }}; }}); return true; }})()");
    let read = format!("(() => {{ const value = window.__asterPlayer?.k{key}; if (!value) return null; delete window.__asterPlayer.k{key}; return value; }})()");
    tauri::async_runtime::spawn_blocking(move || {
        let evaluate = |script: &str| {
            let (tx, rx) = std::sync::mpsc::channel();
            window.eval_with_callback(script, move |json| { let _ = tx.send(serde_json::from_str::<Value>(&json).ok()); }).ok()?;
            rx.recv_timeout(Duration::from_secs(2)).ok().flatten()
        };
        if evaluate(&start)? != Value::Bool(true) { return None; }
        let until = Instant::now() + Duration::from_secs(4);
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(40));
            let Some(value) = evaluate(&read).filter(|value| !value.is_null()) else { continue };
            return Some(value);
        }
        None
    }).await.ok().flatten()
}

#[cfg(not(windows))]
pub(crate) fn page_open(_app: &tauri::AppHandle) -> bool { false }
#[cfg(not(windows))]
pub(crate) async fn account_cookies(_app: &tauri::AppHandle) -> Option<Vec<(String, String)>> { None }
#[cfg(not(windows))]
pub(crate) async fn page_player(_app: &tauri::AppHandle, _id: &str, _timestamp: u64) -> Option<serde_json::Value> { None }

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
        let started = Instant::now();
        // An address that does not open is asked for once more, by the routes that are left.
        for attempt in 0..2 {
            let media = tokio::select! {
                biased;
                _ = cancel.wait_for(|value| *value) => return Ok(None),
                result = crate::youtube_audio::stream(&app, &id, attempt == 0) => result.map_err(|_| "youtube-music-content")?,
            };
            let (host, stop) = (app.clone(), cancel.clone());
            let opened = tauri::async_runtime::spawn_blocking(move || {
                native::Audio::open(&host, media, volume, offset, Some(stop))
            })
            .await
            .map_err(|_| "youtube-music-content")?;
            match opened {
                Ok(audio) => {
                    crate::log::info(&format!("youtube music: track ready in {} ms (seek={}, attempt {})", started.elapsed().as_millis(), offset > 0., attempt + 1));
                    return Ok(Some(audio));
                }
                Err(_) if *cancel.borrow() => return Ok(None),
                Err(error) if attempt == 1 => {
                    crate::log::warn(&format!("youtube music: the track did not open after {} ms", started.elapsed().as_millis()));
                    return Err(error);
                }
                Err(_) => crate::youtube_audio::forget_stream(&id),
            }
        }
        Ok(None)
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
        // The tracks after this one are asked for while this one plays, one at a time: «next» then starts at once.
        // Another choice stops the asking.
        let upcoming: Vec<String> = if player.shuffle { Vec::new() } else {
            player.order.next.iter().take(4).filter_map(|entry| content_url(&entry.uri)).filter_map(|url| video_id(&url).ok()).collect()
        };
        if !upcoming.is_empty() {
            let (app, mut stop) = (app.clone(), player.cancel.subscribe());
            tauri::async_runtime::spawn(async move {
                let ready = async {
                    for id in &upcoming { let _ = crate::youtube_audio::stream(&app, id, true).await; }
                    crate::youtube_audio::improve(&app, &upcoming[0]).await;
                };
                tokio::select! { biased; _ = stop.wait_for(|value| *value) => {} _ = ready => {} }
            });
        }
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
