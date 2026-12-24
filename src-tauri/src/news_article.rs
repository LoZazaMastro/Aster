//! Article pages for the news reader that only a browser gets: Google News article links (the publisher's
//! address is resolved by a script on news.google.com) and publishers that answer plain HTTP clients with a
//! bot check (Cloudflare «Just a moment…», Akamai «Access Denied», DataDome). The page opens in a hidden,
//! muted WebView2 window of Aster — the same engine that shows the article when the user presses
//! «Open original article» — and the reader gets back its address and HTML. Nothing runs in the page but a
//! read of `document`; the window is closed as soon as the article is there, or after 20 seconds.
mod google;
mod structured;

use std::time::Duration;
use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Manager, Url, Webview, WebviewUrl, WebviewWindowBuilder};

const LABEL: &str = "news-article-page";
const ERROR: &str = "Could not load the article";
const MAX_HTML: usize = 2 * 1024 * 1024;
static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Reader requests waiting for the window: a background picture lookup steps aside for them.
static READERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

// The state of the page, as JSON: address, whether it finished loading, whether it still is a bot check or
// a Google redirect, and the HTML once it is the article.
const READ: &str = r##"(() => {
  const title = document.title || "";
  const host = location.hostname;
  const waiting = /^(just a moment|attention required|client challenge|un instant|verifying|please wait|checking your browser)/i.test(title)
    || host === "news.google.com" || host === "consent.google.com" || !!document.querySelector("#challenge-form, #cf-challenge-running, .cf-turnstile");
  const ready = document.readyState === "complete" && !waiting;
  return { url: location.href, ready, size: document.documentElement.outerHTML.length,
    html: ready ? document.documentElement.outerHTML.slice(0, 2097152) : "" };
})()"##;

fn web_page(url: &Url) -> bool {
    matches!(url.scheme(), "https" | "http") && url.username().is_empty() && url.password().is_none()
}

/// The window is never shown, never focused and never listed: Aster keeps the foreground and the pad.
/// Hidden (`visible(false)`, nothing calls `show()` on this label), undecorated, 1 px off screen at
/// -32000, out of the taskbar, and on Windows a no-activate tool window, so it is not in Alt-Tab either.
/// WebView2 still lays the page out: its controller is kept "visible" inside the hidden window, the
/// way spotify_web.rs reads open.spotify.com.
fn hidden_window(app: &AppHandle, url: Url) -> Result<tauri::WebviewWindow, String> {
    if let Some(stale) = app.get_webview_window(LABEL) { let _ = stale.destroy(); }
    let mut builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(url))
        .title("Aster").visible(false).focused(false).skip_taskbar(true).decorations(false).shadow(false)
        .resizable(false).minimizable(false).maximizable(false).closable(false).always_on_bottom(true)
        .position(-32000.0, -32000.0).inner_size(1.0, 1.0).devtools(false)
        .data_directory(crate::paths::get().webview("news-webview"))
        .on_navigation(web_page).on_new_window(|_, _| NewWindowResponse::Deny);
    if let Some(args) = crate::login_window::browser_args(app) { builder = builder.additional_browser_args(args); }
    let window = builder.build().map_err(|_| ERROR)?;
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = window.hwnd() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW};
        unsafe {
            let style = GetWindowLongPtrW(hwnd.0, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd.0, GWL_EXSTYLE, (style & !(WS_EX_APPWINDOW as isize)) | (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize);
        }
    }
    #[cfg(target_os = "windows")]
    {
        use windows::core::Interface;
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
        let _ = window.with_webview(|view| unsafe {
            // Renders inside the hidden window (lazy articles need layout), never heard.
            let _ = view.controller().SetIsVisible(true);
            if let Ok(audio) = view.controller().CoreWebView2().and_then(|core| core.cast::<ICoreWebView2_8>()) {
                let _ = audio.SetIsMuted(true);
            }
        });
    }
    Ok(window)
}

/// Destroys the window however the read ends: article, timeout, error or a cancelled request.
struct Closing(tauri::WebviewWindow);
impl Drop for Closing {
    fn drop(&mut self) { let _ = self.0.destroy(); }
}

/// Called when the main window goes: no reader page may outlive Aster.
pub fn close_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) { let _ = window.destroy(); }
}

async fn read(window: &tauri::WebviewWindow) -> Option<serde_json::Value> { run(window, READ).await }

async fn run(window: &tauri::WebviewWindow, script: &str) -> Option<serde_json::Value> {
    let (send, mut recv) = tokio::sync::mpsc::channel(1);
    window.eval_with_callback(script, move |answer| { let _ = send.try_send(serde_json::from_str::<serde_json::Value>(&answer).ok()); }).ok()?;
    tokio::time::timeout(Duration::from_secs(3), recv.recv()).await.ok()??.filter(|value| value.is_object())
}

#[derive(serde::Serialize)]
pub struct NewsArticlePage {
    url: String,
    html: String,
    /// The story as the page's own data describes it (Next.js / Apollo state, JSON-LD), when it has any:
    /// see structured.rs. The reader prefers its body over the markup where it is complete.
    #[serde(skip_serializing_if = "Option::is_none")]
    article: Option<structured::StructuredArticle>,
    /// Only for `picture: true` requests: the article's picture (see `article_picture`).
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<String>,
}

#[tauri::command]
pub async fn news_article_page(app: AppHandle, caller: Webview, url: String, picture: Option<bool>) -> Result<NewsArticlePage, String> {
    if caller.label() != "main" { return Err(ERROR.into()); }
    let target = Url::parse(&url).map_err(|_| ERROR)?;
    if target.scheme() != "https" || !web_page(&target) || target.host_str().is_none() { return Err(ERROR.into()); }
    // A card's picture rides on the same command (no new IPC surface): only `url` (the publisher's address
    // for a Google News link) and `image` are filled.
    if picture == Some(true) { return article_picture(&app, target).await; }
    // One page at a time; later requests wait their turn (tokio's Mutex is a fair FIFO queue).
    READERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let _gate = GATE.lock().await;
    READERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    let closing = Closing(hidden_window(&app, target)?);
    let window = &closing.0;
    let started = tokio::time::Instant::now();
    let mut last_size = 0u64;
    let answer = loop {
        tokio::time::sleep(Duration::from_millis(450)).await;
        if let Some(state) = read(window).await {
            let size = state["size"].as_u64().unwrap_or(0);
            // Ready and no longer growing: lazy article bodies have arrived.
            if state["ready"].as_bool() == Some(true) && size == last_size && size > 0 {
                let html = state["html"].as_str().unwrap_or_default();
                let address = state["url"].as_str().unwrap_or_default();
                if html.len() <= MAX_HTML && Url::parse(address).is_ok_and(|url| url.scheme() == "https") {
                    let article = structured::read(html, address);
                    if structured_site(address) && article.as_ref().is_none_or(|article| article.blocks.is_empty() && article.body_html.is_none()) {
                        capture(address, html);
                    }
                    break Ok(NewsArticlePage { url: address.to_owned(), html: html.to_owned(), article, image: None });
                }
                break Err(ERROR.to_owned());
            }
            last_size = size;
        }
        if started.elapsed() > Duration::from_secs(20) { break Err(ERROR.to_owned()); }
    };
    drop(closing);
    answer
}

// ——— Diagnostics ———————————————————————————————————————————————————————————————————————————————————

/// Sites whose reader rule says the page data holds the story (newsSiteRules.ts `structured: true`).
fn structured_site(address: &str) -> bool {
    Url::parse(address).ok().and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|host| ["eurosport.it", "eurosport.com", "eurosport.fr", "eurosport.de", "eurosport.es"].iter()
            .any(|site| host == *site || host.ends_with(&format!(".{site}"))))
}

const CAPTURES: usize = 5;

/// Keeps the page whose data the extractor could not read (Logs/news-capture/<host>-<id>.html, the last five),
/// so structured.rs can be fitted to the real markup.
fn capture(address: &str, html: &str) {
    let folder = crate::paths::get().logs().join("news-capture");
    if std::fs::create_dir_all(&folder).is_err() { return; }
    let host: String = Url::parse(address).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default()
        .chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    let id = structured::article_id(address).unwrap_or_else(|| {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        address.hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    });
    let mut end = html.len().min(MAX_HTML);
    while !html.is_char_boundary(end) { end -= 1; }
    let path = folder.join(format!("{host}-{id}.html"));
    if std::fs::write(&path, format!("<!-- {address} -->\n{}", &html[..end])).is_err() { return; }
    prune_captures(&folder, CAPTURES);
}

fn prune_captures(folder: &std::path::Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = entries.flatten()
        .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "html"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path()))).collect();
    files.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    for (_, old) in files.into_iter().skip(keep) { let _ = std::fs::remove_file(old); }
}

// ——— Card pictures ————————————————————————————————————————————————————————————————————————————————

/// The page's picture as soon as its <head> has one, or the whole page once it has loaded.
const READ_PICTURE: &str = r##"(() => {
  const title = document.title || "";
  const host = location.hostname;
  const waiting = /^(just a moment|attention required|client challenge|un instant|verifying|please wait|checking your browser)/i.test(title)
    || host === "news.google.com" || host === "consent.google.com" || !!document.querySelector("#challenge-form, #cf-challenge-running, .cf-turnstile");
  const meta = document.querySelector('meta[property="og:image"], meta[property="og:image:secure_url"], meta[name="twitter:image"], meta[name="twitter:image:src"]');
  const ready = !waiting && (document.readyState === "complete" || !!meta);
  return { url: location.href, ready, html: ready ? document.documentElement.outerHTML.slice(0, 2097152) : "" };
})()"##;

fn blocked_page(html: &str) -> bool {
    let mut end = html.len().min(60_000);
    while !html.is_char_boundary(end) { end -= 1; }
    let lower = html[..end].to_ascii_lowercase();
    let title = lower.split("<title").nth(1).and_then(|rest| rest.split_once('>')).map(|(_, rest)| rest.split("</title").next().unwrap_or_default().trim().to_owned()).unwrap_or_default();
    ["just a moment", "attention required", "access denied", "forbidden", "are you a robot", "captcha", "pardon our interruption", "request blocked", "verifying"]
        .iter().any(|word| title.starts_with(word))
        || title.contains("not available in your region") || title.contains("unavailable in your region")
        || (html.len() < 60_000 && ["cf-browser-verification", "cf_chl_", "captcha-delivery.com", "errors.edgesuite.net", "px-captcha"].iter().any(|marker| lower.contains(marker)))
}

fn picture_of(html: &str, address: &str) -> Result<Option<String>, String> {
    if html.trim().is_empty() || blocked_page(html) || !Url::parse(address).is_ok_and(|url| web_page(&url) && url.scheme() == "https") {
        return Err(ERROR.into());
    }
    Ok(structured::read(html, address).and_then(|story| story.hero).and_then(|hero| usable_picture(&hero)))
}

/// A publisher's script that had no picture can leave the word «undefined» or «null» where the
/// address goes; resolved against the page it looks like a picture and fails on the card.
fn usable_picture(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    let name = url.path_segments().and_then(|mut parts| parts.next_back()).unwrap_or_default();
    let placeholder = ["undefined", "null", "nan", "[object object]"].iter().any(|word| name.eq_ignore_ascii_case(word))
        || name.eq_ignore_ascii_case("%5Bobject%20Object%5D");
    (url.scheme() == "https" && !placeholder).then(|| url.to_string())
}

/// The page in the hidden window for its picture only: it waits while the reader needs the window and gives it
/// back as soon as a reader request arrives.
// Only a successfully read page can establish that there is no image. A temporary
// failure must not be stored as a six-hour negative entry by the client.
async fn picture_from_browser(app: &AppHandle, target: Url) -> Result<(Option<String>, String), String> {
    use std::sync::atomic::Ordering;
    let queued = tokio::time::Instant::now();
    let gate = loop {
        if READERS.load(Ordering::SeqCst) == 0 {
            if let Ok(gate) = GATE.try_lock() { break gate; }
        }
        if queued.elapsed() > Duration::from_secs(45) { return Err(ERROR.into()); }
        tokio::time::sleep(Duration::from_millis(400)).await;
    };
    let closing = Closing(hidden_window(app, target)?);
    let started = tokio::time::Instant::now();
    let found = loop {
        tokio::time::sleep(Duration::from_millis(350)).await;
        if READERS.load(Ordering::SeqCst) > 0 || started.elapsed() > Duration::from_secs(12) { break Err(ERROR.into()); }
        let Some(state) = run(&closing.0, READ_PICTURE).await else { continue };
        if state["ready"].as_bool() != Some(true) { continue; }
        let address = state["url"].as_str().unwrap_or_default().to_owned();
        let html = state["html"].as_str().unwrap_or_default();
        break picture_of(html, &address).map(|image| (image, address));
    };
    drop(closing);
    drop(gate);
    found
}

/// The picture of an article for its card on the News board, for feeds that carry none (Google News, Eurosport).
/// Plain HTTP on the user's network first (the reader's path); the hidden window only when the publisher turns
/// plain clients away, and then at lower priority than the reader. `url` is the publisher's address when known.
async fn article_picture(app: &AppHandle, target: Url) -> Result<NewsArticlePage, String> {
    let answer = |image: Option<String>, url: String| NewsArticlePage {
        url, html: String::new(), article: None, image,
    };
    let google = target.host_str() == Some("news.google.com");
    let publisher = if google { google::resolve(&target).await } else { Some(target.to_string()) };
    if let Some(address) = &publisher {
        if let Ok(html) = crate::aster_services::aster_public_data(address.clone()).await {
            if let Ok(image) = picture_of(&html, address) {
                // A page that answered without a picture: a browser would find none either.
                return Ok(answer(image, address.clone()));
            }
        }
    }
    let start = publisher.as_deref().and_then(|address| Url::parse(address).ok()).unwrap_or(target);
    let (image, address) = picture_from_browser(app, start).await?;
    Ok(answer(image, address))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_blocked_pages() {
        assert!(!blocked_page(&format!("{}è", "a".repeat(59_999))));
        assert!(blocked_page("<HTML><HEAD>\n<TITLE>Access Denied</TITLE></HEAD><BODY>errors.edgesuite.net</BODY></HTML>"));
        assert!(blocked_page("<html><head><title>Eurosport is not available in your region</title></head></html>"));
        assert!(!blocked_page("<html><head><title>Sinner e Alcaraz - Eurosport</title></head><body><p>Testo</p></body></html>"));
    }

    #[test]
    fn only_a_readable_page_can_report_a_missing_picture() {
        let address = "https://example.org/article";
        assert!(picture_of("", address).is_err());
        assert!(picture_of("<title>Access denied</title>", address).is_err());
        assert!(picture_of("<html>error</html>", "chrome-error://chromewebdata/").is_err());
        assert_eq!(picture_of("<html><title>A report</title><article>Text</article></html>", address), Ok(None));
    }

    #[test]
    fn a_placeholder_is_not_a_picture() {
        assert_eq!(usable_picture("https://media.npr.org/assets/img/2026/12/07/photo.jpg").as_deref(),
            Some("https://media.npr.org/assets/img/2026/12/07/photo.jpg"));
        assert_eq!(usable_picture("https://www.npr.org/2026/12/07/g-s1-157811/undefined"), None);
        assert_eq!(usable_picture("https://example.com/story/NULL"), None);
        assert_eq!(usable_picture("https://example.com/undefined/photo.jpg").as_deref(), Some("https://example.com/undefined/photo.jpg"));
        assert_eq!(usable_picture("http://example.com/photo.jpg"), None);
        assert_eq!(usable_picture("not an address"), None);
    }

    #[test]
    fn keeps_the_last_captures() {
        let folder = std::env::temp_dir().join(format!("aster-news-capture-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for index in 0..8 {
            std::fs::write(folder.join(format!("www.eurosport.it-{index}.html")), "x").unwrap();
            let time = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + index * 60);
            std::fs::File::options().write(true).open(folder.join(format!("www.eurosport.it-{index}.html"))).unwrap().set_modified(time).unwrap();
        }
        prune_captures(&folder, CAPTURES);
        let mut left: Vec<String> = std::fs::read_dir(&folder).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, (3..8).map(|index| format!("www.eurosport.it-{index}.html")).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(folder);
        assert!(structured_site("https://www.eurosport.it/tennis/x_sto1/story.shtml"));
        assert!(!structured_site("https://www.ilpost.it/2026/11/30/x/"));
    }
}
