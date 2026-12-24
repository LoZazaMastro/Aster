use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, Url, Webview, WebviewUrl, WebviewWindowBuilder};
use tauri::webview::NewWindowResponse;

pub const OAUTH: &str = "spotify-authorization";
const SITE: &str = "https://open.spotify.com/";

fn is_provider(url: &Url) -> bool {
    url.scheme() == "https" && url.port_or_known_default() == Some(443)
        && url.username().is_empty() && url.password().is_none()
        && matches!(url.host_str(), Some("accounts.spotify.com" | "open.spotify.com" | "www.spotify.com"
            | "accounts.google.com" | "appleid.apple.com" | "account.apple.com" | "www.facebook.com" | "m.facebook.com"))
}

pub fn remember_browser_link(app: &AppHandle) -> Result<(), &'static str> {
    let dir = profile(app);
    std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join("aster-linked"), []))
        .map_err(|_| "spotify-profile-storage")
}

fn profile(_app: &AppHandle) -> std::path::PathBuf { crate::paths::get().webview("spotify-webview") }

pub fn account_window(app: &AppHandle, label: &'static str, url: Url) -> Result<(), String> {
    if app.get_window("main").is_none() { return Err("Aster closed".into()); }
    if let Some(existing) = app.get_webview_window(label) {
        return existing.set_focus().map_err(|e| e.to_string());
    }
    let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::External(url))
        .title("Spotify · Aster").data_directory(profile(app))
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_navigation(move |url| is_provider(url) || (label == OAUTH
            && url.scheme() == "http" && url.host_str() == Some("127.0.0.1") && matches!((url.port(),url.path()), (Some(43821),"/callback") | (Some(8898),"/login"))));
    if let Some(args) = app.config().app.windows.first().and_then(|w| w.additional_browser_args.as_deref()) {
        builder = builder.additional_browser_args(args);
    }
    let window = crate::login_window::configure(app, builder).build().map_err(|e| e.to_string())?;
    crate::login_window::track(&window);
    Ok(())
}

pub fn close_windows(app: &AppHandle) {
    player_sounds(false);
    for label in [OAUTH, WEB_CATALOG, WEB_COLLECTION, WEB_SEARCH, WEB_LIBRARY, WEB_PLAYER] {
        if let Some(window) = app.get_webview_window(label) { let _ = window.destroy(); }
    }
}

#[tauri::command]
pub async fn spotify_web_status(app: AppHandle, caller: Webview) -> Result<bool, String> {
    if caller.label() != "main" { return Err("Invalid Spotify caller".into()); }
    let marker = profile(&app).join("aster-linked");
    Ok(marker.is_file())
}

#[tauri::command]
pub async fn spotify_web_disconnect(app: AppHandle, caller: Webview) -> Result<(), String> {
    if caller.label() != "main" { return Err("Invalid Spotify caller".into()); }
    player_sounds(false);
    for label in [OAUTH, WEB_CATALOG, WEB_COLLECTION, WEB_SEARCH, WEB_LIBRARY, WEB_PLAYER] {
        if let Some(view) = app.get_webview_window(label) { let _ = view.close(); }
    }
    {
        let mut builder = WebviewWindowBuilder::new(&app, "spotify-web-signout", WebviewUrl::External(SITE.parse().unwrap()))
            .data_directory(profile(&app)).visible(false).focused(false).skip_taskbar(true)
            .on_navigation(is_provider).on_new_window(|_, _| NewWindowResponse::Deny);
        if let Some(args) = app.config().app.windows.first().and_then(|w| w.additional_browser_args.as_deref()) {
            builder = builder.additional_browser_args(args);
        }
        let view = builder.build().map_err(|e| e.to_string())?;
        let result = view.clear_all_browsing_data();
        let _ = view.close();
        result.map_err(|e| e.to_string())?;
    }
    let marker = profile(&app).join("aster-linked");
    match std::fs::remove_file(marker) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::is_provider;
    #[test]
    fn allow_only_provider_navigation() {
        assert!(is_provider(&"https://open.spotify.com/".parse().unwrap()));
        for url in ["http://accounts.spotify.com/", "https://unrelated.invalid/", "https://open.spotify.com:444/", "https://spotify.com@accounts.google.com/"] {
            assert!(!is_provider(&url.parse().unwrap()), "{url}");
        }
    }
}
const WEB_CATALOG: &str = "spotify-web-catalog";
static CATALOG_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const WEB_COLLECTION: &str = "spotify-web-collection";
const WEB_SEARCH: &str = "spotify-web-search";
const WEB_LIBRARY: &str = "spotify-web-library";
static COLLECTION_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static SEARCH_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static LIBRARY_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const WEB_ERROR: &str = "Could not load Spotify";
/// The web player is signed out: Spotify has to be linked again.
const SIGNED_OUT: &str = "spotify-web-signed-out";
fn web_target(kind: &str, id: &str) -> Result<Url, String> {
    let mut url = Url::parse(SITE).map_err(|_| WEB_ERROR)?;
    if kind == "home" { return Ok(url); }
    let valid_id = id.len() == 22 && id.bytes().all(|c| c.is_ascii_alphanumeric());
    let mut path = url.path_segments_mut().map_err(|_| WEB_ERROR)?;
    match kind {
        "library" => { path.push("collection"); match id {
            "all" | "" => {}, "tracks" | "albums" | "artists" | "playlists" => { path.push(id); },
            _ => return Err(WEB_ERROR.into()),
        }; }
        "album" | "artist" | "playlist" | "track" if valid_id => { path.push(kind); path.push(id); }
        "search" if !id.trim().is_empty() && id.len() <= 1024 => { path.push("search"); path.push(id); }
        _ => return Err(WEB_ERROR.into()),
    };
    drop(path);
    Ok(url)
}

/// The hidden page of the previous reading under the same label may still be closing (closing a
/// window only asks for it): a new page with that label can be made once the old one is gone.
async fn free_label(app: &AppHandle, label: &str) -> bool {
    for _ in 0..40 {
        let Some(old) = app.get_webview_window(label) else { return true };
        let _ = old.destroy();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    app.get_webview_window(label).is_none()
}

/// The saved tracks read so far reach the list Aster already keeps: the last rows read are known
/// rows in the same order, and with the known rows after them the count is the one Spotify
/// announces. Saved tracks are added at the top, so nothing further down can have changed and
/// the reading can stop there. A removal or a change further down changes the count and keeps
/// the reading going.
fn caught_up(fresh: &[&str], known: &[String], total: Option<u64>) -> bool {
    const ANCHOR: usize = 20;
    let Some(total) = total else { return false };
    if known.is_empty() || fresh.is_empty() { return false; }
    let place: HashMap<&str, usize> = known.iter().enumerate().map(|(at, uri)| (uri.as_str(), at)).collect();
    let anchor = &fresh[fresh.len().saturating_sub(ANCHOR)..];
    if anchor.len() < ANCHOR.min(total as usize) { return false; }
    let Some(positions) = anchor.iter().map(|uri| place.get(uri).copied()).collect::<Option<Vec<_>>>() else { return false };
    if positions.windows(2).any(|pair| pair[1] != pair[0] + 1) { return false; }
    let read: std::collections::HashSet<&str> = fresh.iter().copied().collect();
    let rest = known[positions[positions.len() - 1] + 1..].iter().filter(|uri| !read.contains(uri.as_str())).count();
    (read.len() + rest) as u64 == total
}

/// What a reading was asked for, as the log may say it. The words of a search and the id of an
/// album, an artist or a playlist (a private playlist's id is private) are never written: only
/// how long they are. The lists of the Library have fixed names, which say nothing of the user.
fn logged(kind: &str, id: &str) -> String {
    match kind {
        "home" => "kind=home".to_owned(),
        "library" if matches!(id, "" | "all" | "tracks" | "albums" | "artists" | "playlists") =>
            format!("kind=library list={}", if id.is_empty() { "all" } else { id }),
        "album" | "artist" | "playlist" | "track" | "search" | "library" => format!("kind={kind} chars={}", id.chars().count()),
        // The kind comes from the caller too: an unknown one is not repeated.
        _ => "kind=other".to_owned(),
    }
}

/// How long the page's header must have been showing before the page is left early: its title
/// comes a moment before the rest of it (the owner or artist, the description).
const DETAIL_SETTLE: Duration = Duration::from_millis(400);

/// Whether the hidden page can be left before it has been scrolled to its end. Only when
/// Spotify itself has given the track list (`list_read`), so the page's rows would be thrown
/// away, and the page has shown its header for a moment (`detail_shown`: for how long). An
/// artist's page is always read to its end: its albums come only from the page.
fn page_no_longer_needed(kind: &str, list_read: bool, detail_shown: Option<Duration>) -> bool {
    list_read && matches!(kind, "playlist" | "album") && detail_shown.is_some_and(|shown| shown >= DETAIL_SETTLE)
}

fn track_uris(catalog: &serde_json::Value) -> Vec<&str> {
    catalog["tracks"].as_array().into_iter().flatten().filter_map(|track| track["uri"].as_str()).collect()
}

/// The page of Spotify's web player that plays for an account Spotify refuses to Aster's own
/// player. It is never shown: no window of Spotify may appear, for any reason.
pub(crate) const WEB_PLAYER: &str = "spotify-web-player";
static PLAYER_SOUNDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the sound of Spotify comes from the hidden page: Windows then lists it as a WebView2
/// media session, which is Aster's own music and not another program's.
pub(crate) fn player_active() -> bool { PLAYER_SOUNDS.load(std::sync::atomic::Ordering::Relaxed) }
pub(crate) fn player_sounds(on: bool) { PLAYER_SOUNDS.store(on, std::sync::atomic::Ordering::Relaxed); }

/// The hidden page of the player: the one already open, or a new one. `true` when it was made now.
pub(crate) fn player_window(app: &AppHandle) -> Result<(tauri::WebviewWindow, bool), String> {
    if app.get_window("main").is_none() { return Err("Aster closed".into()); }
    if let Some(window) = app.get_webview_window(WEB_PLAYER) { return Ok((window, false)); }
    let window = hidden_web(app, WEB_PLAYER, Url::parse(SITE).map_err(|_| WEB_ERROR)?, false)?;
    // Far outside every screen and deaf to the mouse: even shown by mistake it could not be seen.
    let _ = window.set_position(tauri::PhysicalPosition::new(-32000, -32000));
    let _ = window.set_ignore_cursor_events(true);
    Ok((window, true))
}

/// Puts the page of the player away again if anything made it visible. `true` when it had to.
pub(crate) fn keep_player_unseen(window: &tauri::WebviewWindow) -> bool {
    if !window.is_visible().unwrap_or(false) { return false; }
    let _ = window.hide();
    true
}

pub(crate) fn close_player(app: &AppHandle) {
    player_sounds(false);
    if let Some(window) = app.get_webview_window(WEB_PLAYER) { let _ = window.destroy(); }
}

pub(crate) async fn player_value(window: &tauri::WebviewWindow, script: &str) -> Option<serde_json::Value> {
    web_value(window, script).await
}

fn private_web(app: &AppHandle, label: &'static str, url: Url) -> Result<tauri::WebviewWindow, String> {
    hidden_web(app, label, url, true)
}

fn hidden_web(app: &AppHandle, label: &'static str, url: Url, muted: bool) -> Result<tauri::WebviewWindow, String> {
    let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::External(url))
        .title("Spotify").inner_size(1360.0,1080.0).data_directory(profile(app)).visible(false).focused(false).skip_taskbar(true)
        .devtools(false).on_navigation(is_provider).on_new_window(|_, _| NewWindowResponse::Deny);
    if let Some(args) = crate::login_window::browser_args(app) { builder = builder.additional_browser_args(args); }
    let window = builder.build().map_err(|_| WEB_ERROR)?;
    #[cfg(target_os = "windows")]
    {
        use windows::core::Interface;
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
        let _ = window.with_webview(move |view| unsafe {
            let _ = view.controller().SetIsVisible(true);
            if let Ok(audio) = view.controller().CoreWebView2().and_then(|core| core.cast::<ICoreWebView2_8>()) {
                let _ = audio.SetIsMuted(muted);
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    let _ = muted;
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = window.hwnd() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE,
            WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        };
        unsafe {
            let style = GetWindowLongPtrW(hwnd.0, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd.0, GWL_EXSTYLE,
                (style & !(WS_EX_APPWINDOW as isize)) | (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize);
        }
    }
    Ok(window)
}

async fn web_value(window: &tauri::WebviewWindow, script: &str) -> Option<serde_json::Value> {
    if !window.url().ok().is_some_and(|url| url.scheme()=="https" && url.host_str()==Some("open.spotify.com")) {return None;}
    let (send,mut recv)=tokio::sync::mpsc::channel(1);
    window.eval_with_callback(script, move |answer| { let _=send.try_send(serde_json::from_str::<serde_json::Value>(&answer).ok()); }).ok()?;
    tokio::time::timeout(Duration::from_secs(2),recv.recv()).await.ok()??.filter(|value| !value.is_null())
}

#[path="spotify_visual_identity.rs"]
mod visual_identity;
#[path="spotify_tracklist.rs"]
mod tracklist;

type IdentityArt = (Option<String>, Option<String>);
type IdentityLookup = Arc<tokio::sync::OnceCell<Option<IdentityArt>>>;
static IDENTITIES: LazyLock<Mutex<HashMap<String, (Instant, IdentityLookup)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
const IDENTITY_KEEP: Duration = Duration::from_secs(120);
const IDENTITY_LIMIT: usize = 256;

/// `None` when Spotify could not be asked (no session yet, a timeout, an error): the card is
/// left out of the answer so the page asks again later, instead of remembering it as a card
/// without pictures. `Some((None,None))` only when Spotify answered and keeps none.
async fn identity_art(app: &AppHandle, kind: &str, id: &str) -> Option<IdentityArt> {
    use librespot::{core::SpotifyUri, protocol::extension_kind::ExtensionKind};
    let session = app.state::<crate::spotify_connect::SpotifyConnect>().home_session()?;
    let Ok(uri) = SpotifyUri::from_uri(&format!("spotify:{kind}:{id}")) else { return Some((None, None)); };
    let key = format!("{}:{kind}:{id}", session.session_id());
    let lookup = {
        let mut known = IDENTITIES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        known.retain(|_, (started, _)| started.elapsed() < IDENTITY_KEEP);
        if let Some((_, lookup)) = known.get(&key) { Arc::clone(lookup) }
        else {
            let lookup = Arc::new(tokio::sync::OnceCell::new());
            if known.len() >= IDENTITY_LIMIT {
                if let Some(oldest) = known.iter().filter(|(_, (_, lookup))| lookup.initialized())
                    .min_by_key(|(_, (started, _))| *started).map(|(key, _)| key.clone()) {
                    known.remove(&oldest);
                }
            }
            if known.len() < IDENTITY_LIMIT { known.insert(key.clone(), (Instant::now(), Arc::clone(&lookup))); }
            lookup
        }
    };
    let answer = lookup.get_or_init(|| async {
        let spclient = session.spclient();
        let metadata = spclient.get_metadata(ExtensionKind::VISUAL_IDENTITY_TRAIT, &uri);
        match tokio::time::timeout(Duration::from_millis(1400), metadata).await {
            Ok(Ok(data)) => Some(visual_identity::assets(&data, kind == "artist")),
            _ => None,
        }
    }).await.clone();
    if answer.is_none() {
        let mut known = IDENTITIES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if known.get(&key).is_some_and(|(_, stored)| Arc::ptr_eq(stored, &lookup)) { known.remove(&key); }
    }
    answer
}

/// The sharpest square picture and the wide banner of Home cards, from Spotify's visual
/// identity (as Spot5 reads it for its Home hero). Six requests at a time, 48 cards at most.
#[tauri::command]
pub async fn spotify_card_art(app: AppHandle, cards: Vec<(String,String)>) -> std::collections::HashMap<String,(Option<String>,Option<String>)> {
    use futures::{StreamExt, stream};
    let valid = cards.into_iter()
        .filter(|(kind,id)| matches!(kind.as_str(),"album"|"artist"|"playlist") && id.len()==22 && id.bytes().all(|c| c.is_ascii_alphanumeric()))
        .take(48);
    stream::iter(valid).map(|(kind,id)| { let app=app.clone(); async move {
        identity_art(&app,&kind,&id).await.map(|art|(format!("{kind}:{id}"),art))
    }}).buffer_unordered(6).filter_map(|answer| async move {answer}).collect().await
}

async fn card_thumbnail(client: reqwest::Client, key: String, index: usize, url: String) -> Option<(String,usize,String)> {
    let response = client.get("https://open.spotify.com/oembed").query(&[("url",url)])
        .send().await.ok()?.error_for_status().ok()?;
    let body = response.json::<serde_json::Value>().await.ok()?;
    let thumbnail = body["thumbnail_url"].as_str()?.to_owned();
    thumbnail.starts_with("https://").then_some((key,index,thumbnail))
}

async fn complete_card_art(catalog: &mut serde_json::Value) {
    use futures::{StreamExt, stream::FuturesUnordered};
    use serde_json::Value;
    let mut missing = Vec::new();
    // Home cards appear in several provider shelves. A later shelf can be
    // visible immediately even when its entity is beyond the first 24 albums.
    let home_ids: std::collections::HashSet<&str> = catalog["sections"].as_array().into_iter().flatten()
        .filter_map(|s|s["items"].as_array()).flatten().filter_map(|item|item["id"].as_str()).collect();
    for (kind,key) in [("album","albums"),("artist","artists"),("playlist","playlists")] {
        for (index,item) in catalog[key].as_array().into_iter().flatten().enumerate() {
            let Some(id)=item["id"].as_str() else { continue };
            if index>=24 && !home_ids.contains(id) {continue;}
            if item["cover"].as_str().is_none() && id.len()==22 && id.bytes().all(|c| c.is_ascii_alphanumeric()) {
                missing.push((key.to_owned(),index,format!("https://open.spotify.com/{kind}/{id}")));
            }
        }
    }
    if missing.is_empty() {return;}
    let Ok(client)=reqwest::Client::builder().timeout(Duration::from_secs(2)).build() else {return};
    let mut requests = FuturesUnordered::new();
    let mut remaining = missing.into_iter();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        while requests.len() < 5 {
            let Some((key,index,url)) = remaining.next() else {break};
            requests.push(card_thumbnail(client.clone(),key,index,url));
        }
        match tokio::time::timeout_at(deadline, requests.next()).await {
            Ok(Some(Some((key,index,url)))) => catalog[key][index]["cover"] = Value::String(url),
            Ok(Some(None)) => continue,
            _ => break,
        }
    }
}

#[tauri::command]
pub async fn spotify_web_catalog(
    app: AppHandle,
    caller: Webview,
    kind: String,
    id: String,
    known: Option<Vec<String>>,
    reading_id: String,
) -> Result<serde_json::Value, String> {
    if caller.label()!="main" || !profile(&app).join("aster-linked").is_file() {return Err(WEB_ERROR.into());}
    let url=web_target(&kind,&id)?;
    let (label,gate) = match kind.as_str() {
        "library" => (WEB_LIBRARY,&LIBRARY_GATE), "search" => (WEB_SEARCH,&SEARCH_GATE),
        "home" => (WEB_CATALOG,&CATALOG_GATE), _ => (WEB_COLLECTION,&COLLECTION_GATE),
    };
    let target=logged(&kind,&id);
    let queued=Instant::now();
    let _gate=gate.lock().await;
    let waited=queued.elapsed();
    if !free_label(&app,label).await {
        crate::log::warn(&format!("spotify web catalog {target}: the previous hidden page did not close"));
        return Err(WEB_ERROR.into());
    }
    let view=private_web(&app,label,url).inspect_err(|_| crate::log::warn(&format!("spotify web catalog {target}: hidden page not created")))?;
    // The track list itself comes from Spotify while the page is read: the page keeps only a
    // screenful of a long list drawn, so its rows are used only when Spotify cannot be asked.
    let has_list=matches!(kind.as_str(),"playlist"|"album"|"artist");
    let mut whole_list=has_list.then(|| {
        let (app,kind,id)=(app.clone(),kind.clone(),id.clone());
        tauri::async_runtime::spawn(async move { tracklist::read(&app,&kind,&id).await })
    });
    // Spotify's answer, once it has come (it usually comes well before the page is read).
    let mut list_answer: Option<Result<tracklist::Tracklist,crate::failure::Code>>=None;
    let mut detail_since=None;
    // The saved tracks Aster keeps from a previous reading: the reading stops once it reaches them.
    let known=known.filter(|_| kind=="library" && id=="tracks").unwrap_or_default();
    let mut reached_known=false;
    let filter=serde_json::to_string(&id).unwrap_or_default();
    let script=format!("window.__asterLibraryFilter={filter}; window.__asterCatalogSummary=false; {}",include_str!("spotify_web_catalog.js"));
    // A long list is scanned with answers that only give its size: sending every row back on
    // every step would make each step slower as the list grows.
    let summary=format!("window.__asterLibraryFilter={filter}; window.__asterCatalogSummary=true; {}",include_str!("spotify_web_catalog.js"));
    let started=tokio::time::Instant::now();
    let mut best=None;
    let mut last_count=(0usize,0usize,0usize,false);
    let mut stable_since=started;
    // A Library list (the saved tracks, or the lists of the sidebar) can be thousands of rows
    // long: it is read for as long as rows keep arriving, never cut after a fixed time.
    let long_list=kind=="library";
    let mut timed_out=false;
    let mut last_progress=started;
    let mut sent=0usize;
    let answer=loop {
        // Looked at between two steps of the page, without waiting for it.
        if let Some(task)=whole_list.as_mut() {
            if let Some(done)=futures::FutureExt::now_or_never(task) {
                list_answer=Some(done.unwrap_or(Err(crate::failure::Code::SpotifyTracksUnavailable)));
                whole_list=None;
            }
        }
        if let Some(value)=web_value(&view,if long_list {&summary} else {&script}).await {
            // The web player shows its sign-in button: the session has ended. A page that is still
            // restoring the session can show it for a moment, so only a lasting one counts.
            if value["signedOut"].as_bool()==Some(true) {
                if started.elapsed()>=Duration::from_secs(6) {break Err(SIGNED_OUT.to_owned());}
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
            let count=if value["summary"].as_bool()==Some(true) {
                let number=|key:&str| value[key].as_u64().unwrap_or(0) as usize;
                (number("entries"),number("art"),number("sections"),value["detail"].as_bool()==Some(true))
            } else {
                let rows = ["tracks","albums","artists","playlists"].iter().filter_map(|key|value[*key].as_array()).flatten();
                let (entries,art) = rows.fold((0,0),|(n,c),item|(n+1,c+usize::from(item["cover"].is_string())));
                (entries,art,value["sections"].as_array().map_or(0,Vec::len),value["detail"].is_object())
            };
            let scanned=value["scanned"].as_bool()==Some(true);
            if best.is_none() || count>last_count {
                last_count=count;
                stable_since=tokio::time::Instant::now();
                if long_list {
                    // The rows read so far, in order, for the page to show while the rest arrives.
                    if best.is_none() || (count.0>sent && last_progress.elapsed()>=Duration::from_millis(1500)) {
                        if let Some(full)=web_value(&view,&script).await.filter(|full| full["summary"].is_null() && full["signedOut"].is_null()) {
                            use tauri::Emitter;
                            let mut partial=full.clone();
                            if let Some(object)=partial.as_object_mut() {object.remove("scanned"); object.remove("total");}
                            let _=app.emit_to("main","spotify-web-catalog-progress",serde_json::json!({"readingId":reading_id,"kind":kind,"id":id,"catalog":partial}));
                            last_progress=tokio::time::Instant::now();
                            sent=count.0;
                            reached_known=caught_up(&track_uris(&full),&known,full["total"].as_u64());
                            best=Some(full);
                            if reached_known {break best.ok_or_else(|| WEB_ERROR.to_owned());}
                        }
                    }
                } else {
                    best=Some(value);
                }
            }
            // Spotify has already given the track list: the page is not scrolled to its end for
            // rows that would be thrown away. It is left as soon as it shows what is around the list.
            if count.3 && detail_since.is_none() {detail_since=Some(tokio::time::Instant::now());}
            let list_read=matches!(list_answer,Some(Ok(_)));
            if page_no_longer_needed(&kind,list_read,detail_since.map(|since| since.elapsed())) {
                break best.ok_or_else(|| WEB_ERROR.to_owned());
            }
            if scanned && started.elapsed()>=Duration::from_secs(if kind=="home" {5} else {0}) && stable_since.elapsed()>=Duration::from_millis(if kind=="home" {1250} else {400}) {
                if long_list { if let Some(full)=web_value(&view,&script).await.filter(|full| full["summary"].is_null() && full["signedOut"].is_null()) {best=Some(full);} }
                break best.ok_or_else(|| WEB_ERROR.to_owned());
            }
        }
        let stalled=if long_list {stable_since.elapsed()>Duration::from_secs(15) || started.elapsed()>Duration::from_secs(900)}
            else {started.elapsed()>Duration::from_secs(22)};
        if stalled {
            timed_out=true;
            if long_list { if let Some(full)=web_value(&view,&script).await.filter(|full| full["summary"].is_null() && full["signedOut"].is_null()) {best=Some(full);} }
            break best.ok_or_else(|| WEB_ERROR.to_owned());
        }
        tokio::time::sleep(Duration::from_millis(if kind=="home" {220} else {90})).await;
    };
    // Destroyed rather than closed: the next reading makes a page with the same label.
    let _=view.destroy();
    drop(_gate);
    let page_tracks=answer.as_ref().ok().and_then(|catalog| catalog["tracks"].as_array()).map_or(0,Vec::len);
    let mut answer=answer;
    let mut list_source="page";
    let mut list_short=false;
    if let Some(task)=whole_list {
        // The page was read first: Spotify's answer is waited for.
        list_answer=Some(match tokio::time::timeout(Duration::from_secs(120),task).await {
            Ok(Ok(result)) => result,
            _ => Err(crate::failure::Code::SpotifyTracksUnavailable),
        });
    }
    if has_list {
        match list_answer {
            Some(Ok(list)) => {
                list_source="spotify";
                list_short=!list.count.complete();
                if list_short {
                    crate::log::warn(&format!("[{}] spotify track list {target}: {} of {} entries read",
                        crate::failure::Code::SpotifyTracksIncomplete,list.count.accounted,list.count.listed));
                }
                let listed=list.count.listed;
                let tracks=serde_json::Value::Array(list.tracks);
                match &mut answer {
                    Ok(catalog) => {
                        catalog["tracks"]=tracks;
                        if let Some(detail)=catalog["detail"].as_object_mut() { detail.insert("trackCount".into(),listed.into()); }
                    }
                    // The page could not be read but Spotify gave the list: shown without the page's extras.
                    Err(error) if error!=SIGNED_OUT => {
                        answer=Ok(serde_json::json!({"tracks":tracks,"albums":[],"artists":[],"playlists":[]}));
                    }
                    Err(_) => {}
                }
            }
            Some(Err(code)) => crate::log::warn(&format!("[{code}] spotify track list {target}: read from the page instead")),
            None => {}
        }
        // Rows from the page only, counted as Spotify's own answer is: the list is whole when
        // every entry the page announces is accounted for (a song added twice and a podcast
        // episode are entries without a row of their own). A list that announces no number is
        // never taken as whole.
        if list_source=="page" {
            if let Ok(catalog)=&mut answer {
                let announced=catalog["total"].as_u64();
                let accounted=catalog["accounted"].as_u64().map_or(page_tracks,|entries| entries as usize);
                list_short=match announced {
                    Some(total) => !tracklist::Count{listed:total as usize,accounted}.complete(),
                    None => kind!="artist",
                };
                if let (Some(total),Some(detail))=(announced,catalog["detail"].as_object_mut()) { detail.insert("trackCount".into(),total.into()); }
            }
        }
    }
    let rows=answer.as_ref().ok().map_or(0,|catalog| ["tracks","albums","artists","playlists"].iter()
        .filter_map(|key| catalog[*key].as_array()).map(Vec::len).sum::<usize>());
    let announced=answer.as_ref().ok().and_then(|catalog| catalog["total"].as_u64());
    let count=|key: &str| answer.as_ref().ok().and_then(|catalog| catalog[key].as_array()).map_or(0,Vec::len);
    crate::log::info(&format!("spotify web catalog {target} rows={rows} (tracks={} albums={} artists={} playlists={}) total={} list={list_source} known={} reached_known={reached_known} timed_out={timed_out} queued_ms={} read_ms={} outcome={}",
        count("tracks"), count("albums"), count("artists"), count("playlists"),
        announced.map_or("-".into(),|total| total.to_string()), known.len(), waited.as_millis(), started.elapsed().as_millis(),
        if answer.is_ok() {"ok"} else {"error"}));
    let mut catalog=answer?;
    // Fewer saved tracks than Spotify announces, or a reading that stopped: shown, but marked
    // so that it is neither cached nor kept as the whole list.
    let tracks=catalog["tracks"].as_array().map_or(0,Vec::len) as u64;
    // Less than half the saved tracks Aster keeps, without reaching them: the list did not show
    // whole (it is never taken as "you have none").
    let short=!reached_known && (catalog["total"].as_u64().is_some_and(|total| tracks+(total/100).max(2)<total)
        || (id=="tracks" && !known.is_empty() && tracks*2 < known.len() as u64));
    if let Some(object)=catalog.as_object_mut() {
        object.remove("scanned");
        object.remove("total");
        object.remove("accounted");
        if (long_list && (timed_out || short)) || list_short {object.insert("incomplete".into(),serde_json::Value::Bool(true));}
        // The rows after those read are the ones Aster already keeps, unchanged.
        if reached_known {object.insert("continuesKnown".into(),serde_json::Value::Bool(true));}
    }
    let has_detail = catalog["detail"].is_object();
    let has_cover = catalog["detail"]["cover"].is_string();
    let detail_art = async {
        if !has_detail { return (None, None); }
        let (square, banner) = identity_art(&app, &kind, &id).await.unwrap_or_default();
        if square.is_some() || has_cover { return (square, banner); }
        let cover = match reqwest::Client::builder().timeout(Duration::from_secs(2)).build() {
            Ok(client) => card_thumbnail(client, String::new(), 0, format!("https://open.spotify.com/{kind}/{id}"))
                .await.map(|(_, _, cover)| cover),
            Err(_) => None,
        };
        (cover, banner)
    };
    let ((), (square, banner)) = tokio::join!(complete_card_art(&mut catalog), detail_art);
    if let Some(detail) = catalog["detail"].as_object_mut() {
        if let Some(url)=square {detail.insert("cover".into(),serde_json::Value::String(url));}
        if let Some(url)=banner {detail.insert("background".into(),serde_json::Value::String(url));}
    }
    if kind=="home" {
        let art: std::collections::HashMap<String,String> = ["albums","artists","playlists"].iter()
            .filter_map(|key|catalog[*key].as_array()).flatten()
            .filter_map(|card|Some((card["id"].as_str()?.to_owned(),card["cover"].as_str()?.to_owned()))).collect();
        for section in catalog["sections"].as_array_mut().into_iter().flatten() {
            for card in section["items"].as_array_mut().into_iter().flatten() {
                if !card["cover"].is_string() {
                    if let Some(url)=card["id"].as_str().and_then(|id|art.get(id)) {card["cover"]=serde_json::Value::String(url.clone());}
                }
            }
        }
    }
    Ok(catalog)
}


#[cfg(test)]
mod reading_tests {
    use std::time::Duration;

    use super::{caught_up, logged, page_no_longer_needed, DETAIL_SETTLE};

    #[test]
    fn the_log_never_gets_a_search_or_an_id() {
        let search = "a very private search";
        let line = logged("search", search);
        assert_eq!(line, "kind=search chars=21");
        assert!(!line.contains("private"));
        let id = "37i9dQZF1DXcBWIGoYBM5M";
        for kind in ["playlist", "album", "artist", "track"] {
            let line = logged(kind, id);
            assert_eq!(line, format!("kind={kind} chars=22"));
            assert!(!line.contains(id));
        }
        // Letters outside ASCII count once each, not by their bytes.
        assert_eq!(logged("search", "città"), "kind=search chars=5");
        assert_eq!(logged("home", ""), "kind=home");
        assert_eq!(logged("library", "tracks"), "kind=library list=tracks");
        assert_eq!(logged("library", ""), "kind=library list=all");
        // Nothing the caller wrote is repeated, not even an unknown kind or Library list.
        assert_eq!(logged("library", "my secret"), "kind=library chars=9");
        assert_eq!(logged("my secret", "x"), "kind=other");
    }

    #[test]
    fn the_page_is_left_early_only_when_spotify_gave_the_list() {
        let shown = Some(DETAIL_SETTLE);
        assert!(page_no_longer_needed("playlist", true, shown));
        assert!(page_no_longer_needed("album", true, shown));
        // No answer from Spotify (or a failed one): the page's rows are the list.
        assert!(!page_no_longer_needed("playlist", false, shown));
        // The header is not there yet, or has only just appeared.
        assert!(!page_no_longer_needed("playlist", true, None));
        assert!(!page_no_longer_needed("playlist", true, Some(Duration::from_millis(100))));
        // An artist's albums, and every other page, come from the page itself.
        for kind in ["artist", "home", "library", "search"] {
            assert!(!page_no_longer_needed(kind, true, shown), "{kind}");
        }
    }

    fn list(from: usize, to: usize) -> Vec<String> { (from..to).map(|n| format!("spotify:track:{n}")).collect() }
    fn read(rows: &[String]) -> Vec<&str> { rows.iter().map(String::as_str).collect() }

    #[test]
    fn an_unchanged_library_stops_after_its_first_rows() {
        let known = list(0, 3000);
        assert!(caught_up(&read(&known[..40]), &known, Some(3000)));
        // Too few rows read to be sure of the order.
        assert!(!caught_up(&read(&known[..10]), &known, Some(3000)));
        // No count announced: never assumed.
        assert!(!caught_up(&read(&known[..40]), &known, None));
        assert!(!caught_up(&read(&known[..40]), &[], Some(3000)));
    }

    #[test]
    fn added_and_readded_tracks_are_read_then_the_rest_is_kept() {
        let known = list(0, 3000);
        let mut fresh = list(5000, 5003);
        fresh.extend(known[..40].iter().cloned());
        assert!(caught_up(&read(&fresh), &known, Some(3003)));
        // A track saved again moves to the top: the same count, read once.
        let mut again = vec![known[1500].clone()];
        again.extend(known[..40].iter().cloned());
        assert!(caught_up(&read(&again), &known, Some(3000)));
    }

    #[test]
    fn a_removal_or_a_change_further_down_keeps_the_reading_going() {
        let known = list(0, 3000);
        assert!(!caught_up(&read(&known[..40]), &known, Some(2999)));
        // One added at the top and one removed further down: the count looks unchanged.
        let mut fresh = list(5000, 5001);
        fresh.extend(known[..40].iter().cloned());
        assert!(!caught_up(&read(&fresh), &known, Some(3000)));
        // Rows out of the known order are not an anchor.
        let mut shuffled = known[..40].to_vec();
        shuffled.swap(30, 31);
        assert!(!caught_up(&read(&shuffled), &known, Some(3000)));
    }

    #[test]
    fn a_short_library_read_whole_is_caught_up() {
        let known = list(0, 5);
        assert!(caught_up(&read(&known), &known, Some(5)));
    }
}