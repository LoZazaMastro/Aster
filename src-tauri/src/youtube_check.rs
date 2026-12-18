//! Andrea, 11 Dec: «nelle pagine dei giochi non voglio vedere trailer senza miniature». Catalogs (LaunchBox,
//! IGDB) keep YouTube links to videos that were removed or made private: YouTube answers their thumbnail with its
//! grey placeholder and the player with «Video non disponibile». Before a page is shown, every YouTube video is
//! asked about once (YouTube's public oEmbed endpoint) and the unavailable ones leave the page.

use futures::{stream, StreamExt};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const AGENT: &str = concat!("Aster/", env!("CARGO_PKG_VERSION"));
/// An answer is kept this long: a video taken down stays down, one that answered is checked again now and then.
const KEEP: Duration = Duration::from_secs(6 * 60 * 60);
static ANSWERS: Mutex<Option<HashMap<String, (bool, Instant)>>> = Mutex::new(None);

/// The 11-character id of a YouTube link (watch, youtu.be, embed, shorts), http or https.
pub(crate) fn video_id(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw.trim().replace("&amp;", "&").as_str()).ok()?;
    if !matches!(url.scheme(), "http" | "https") { return None; }
    let id = match url.host_str()? {
        "youtu.be" => url.path().trim_start_matches('/').to_owned(),
        "www.youtube.com" | "youtube.com" | "m.youtube.com" | "www.youtube-nocookie.com" if url.path() == "/watch" =>
            url.query_pairs().find(|(key, _)| key == "v")?.1.into_owned(),
        "www.youtube.com" | "youtube.com" | "m.youtube.com" | "www.youtube-nocookie.com" => url.path().strip_prefix("/embed/")
            .or_else(|| url.path().strip_prefix("/shorts/"))?.to_owned(),
        _ => return None,
    };
    (id.len() == 11 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))).then_some(id)
}

/// Whether YouTube still serves the video. Only a clear «not there» (404, 401 private, 403) counts as
/// unavailable: no network, a timeout or anything unexpected leaves the video on the page.
async fn available(client: &reqwest::Client, id: &str) -> bool {
    if let Some((answer, at)) = ANSWERS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).get(id) {
        if at.elapsed() < KEEP { return *answer; }
    }
    let url = format!("https://www.youtube.com/oembed?format=json&url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3D{id}");
    let Ok(response) = client.get(url).send().await else { return true };
    let answer = !matches!(response.status().as_u16(), 400 | 401 | 403 | 404 | 410);
    ANSWERS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new)
        .insert(id.to_owned(), (answer, Instant::now()));
    answer
}

/// A page shown before the check (Andrea, 11 Dec: the page fills in as things arrive): its YouTube videos
/// stay only when already known to be available, so none appears and then goes away.
pub(crate) fn known_only(page: &Value) -> Value {
    let mut page = page.clone();
    let answers = ANSWERS.lock().unwrap_or_else(|e| e.into_inner());
    let confirmed = |raw: &str| video_id(raw).is_none_or(|id| answers.as_ref()
        .and_then(|known| known.get(&id)).is_some_and(|(answer, at)| *answer && at.elapsed() < KEEP));
    if let Some(videos) = page.get_mut("videos").and_then(Value::as_array_mut) {
        videos.retain(|video| video_url(video).is_none_or(confirmed));
    }
    if page.get("trailer").and_then(Value::as_str).is_some_and(|trailer| !confirmed(trailer)) {
        page["trailer"] = Value::Null;
    }
    page
}

fn video_url(video: &Value) -> Option<&str> {
    video.get("url").and_then(Value::as_str).or_else(|| video.as_str())
}

/// Removes the page's YouTube videos that are no longer available, and a YouTube trailer that went with them.
pub(crate) async fn drop_unavailable(page: &mut Value) {
    let mut ids: Vec<String> = page.get("videos").and_then(Value::as_array).into_iter().flatten()
        .filter_map(video_url).filter_map(video_id).collect();
    if let Some(trailer) = page.get("trailer").and_then(Value::as_str).and_then(video_id) { ids.push(trailer); }
    ids.sort();
    ids.dedup();
    if ids.is_empty() { return; }
    let Ok(client) = reqwest::Client::builder().user_agent(AGENT).timeout(Duration::from_secs(6)).build() else { return };
    let answers: HashMap<String, bool> = stream::iter(ids).map(|id| {
        let client = client.clone();
        async move { let answer = available(&client, &id).await; (id, answer) }
    }).buffer_unordered(6).collect().await;
    let gone = |raw: &str| video_id(raw).is_some_and(|id| answers.get(&id) == Some(&false));
    if let Some(videos) = page.get_mut("videos").and_then(Value::as_array_mut) {
        videos.retain(|video| !video_url(video).is_some_and(gone));
    }
    if page.get("trailer").and_then(Value::as_str).is_some_and(gone) {
        let next = page.get("videos").and_then(Value::as_array).and_then(|videos| videos.first()).and_then(video_url).map(str::to_owned);
        page["trailer"] = next.map_or(Value::Null, Value::String);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_id_of_every_youtube_link() {
        assert_eq!(video_id("http://www.youtube.com/watch?v=EFXTvZUPgtA").as_deref(), Some("EFXTvZUPgtA"));
        assert_eq!(video_id("https://youtu.be/EFXTvZUPgtA").as_deref(), Some("EFXTvZUPgtA"));
        assert_eq!(video_id("https://www.youtube.com/embed/EFXTvZUPgtA?autoplay=1").as_deref(), Some("EFXTvZUPgtA"));
        assert_eq!(video_id("https://www.youtube.com/watch?v=short"), None);
        assert_eq!(video_id("https://ign.com/videos/x.mp4"), None);
    }
}
