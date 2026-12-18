use super::{json, request_client, ArtistLookup};
use reqwest::Url;
use serde_json::Value;
use std::future::Future;
use tokio::sync::{Mutex, oneshot};

#[path = "google_artist_images.rs"]
mod google_artist_images;

const BACKGROUNDS: &[&str] = &[
    "strArtistFanart",
    "strArtistFanart2",
    "strArtistFanart3",
    "strArtistFanart4",
    "strArtistWideThumb",
    "strArtistBanner",
];
const PORTRAITS: &[&str] = &["strArtistThumb", "strArtistWideThumb"];

pub(super) fn image_url(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let host = url.host_str()?;
    let permitted = (matches!(
        host,
        "www.theaudiodb.com" | "theaudiodb.com" | "r2.theaudiodb.com"
    ) && url.path().starts_with("/images/media/artist/"))
        || super::valid_portrait(url.as_str());
    permitted.then_some(url)
}

pub(super) fn selected_artist<'a>(payload: &'a Value, name: &str) -> Option<&'a Value> {
    let name = super::metadata::artist_key(name);
    let mut rows = payload["artists"].as_array()?.iter().filter(|row| {
        ["strArtist", "strArtistAlternate"].iter().any(|field| {
            row[*field]
                .as_str()
                .is_some_and(|value| super::metadata::artist_key(value) == name)
        })
    });
    let row = rows.next()?;
    rows.next().is_none().then_some(row)
}

fn append(list: &mut Vec<String>, raw: &str) {
    if let Some(url) = image_url(raw) {
        let url = url.to_string();
        if !list.contains(&url) && list.len() < 24 {
            list.push(url);
        }
    }
}

async fn search_artist(name: &str) -> Result<Value, ()> {
    let mut url = Url::parse("https://www.theaudiodb.com/api/v1/json/123/search.php").unwrap();
    url.query_pairs_mut().append_pair("s", name);
    json(url).await
}

pub(super) async fn scan_images(artist: &ArtistLookup) -> Result<(Option<super::Portrait>, Option<String>), ()> {
    let data = search_artist(&artist.name).await?;
    let Some(row) = selected_artist(&data, artist.name.trim()) else { return Ok((None, None)); };
    if let (Some(expected), Some(found)) = (&artist.mbid, row["strMusicBrainzID"].as_str().filter(|id| !id.is_empty())) {
        if !expected.eq_ignore_ascii_case(found) { return Ok((None, None)); }
    }
    let first = |fields: &[&str]| fields.iter().find_map(|field| image_url(row[*field].as_str()?).map(String::from));
    let portrait = first(PORTRAITS).map(|url| super::Portrait { url, source: "https://www.theaudiodb.com/".into() });
    Ok((portrait, first(BACKGROUNDS)))
}

#[tauri::command]
pub(crate) async fn artist_artwork_search(
    artist: String,
    kind: String,
) -> Result<Vec<String>, String> {
    let artist = artist.trim();
    if artist.is_empty() || artist.chars().count() > 180 {
        return Err("Invalid artist".into());
    }
    let fields = match kind.as_str() {
        "portrait" => PORTRAITS,
        "background" => BACKGROUNDS,
        _ => return Err("Invalid image type".into()),
    };
    let audio = search_artist(artist).await;
    let row = audio
        .as_ref()
        .ok()
        .and_then(|data| selected_artist(data, artist));
    let mut results = Vec::new();
    if let Some(row) = row {
        for field in fields {
            if let Some(value) = row[*field].as_str() {
                append(&mut results, value);
            }
        }
    }
    let mut provider_failed = audio.is_err();
    if results.is_empty() && kind == "portrait" {
        let lookup = ArtistLookup {
            name: artist.to_owned(),
            mbid: None,
            track: None,
        };
        match super::fetch_commons(&lookup).await {
            Ok(Some(portrait)) => results.push(portrait.url),
            Err(_) => provider_failed = true,
            _ => {}
        }
    }
    if results.is_empty() && provider_failed {
        return Err("Artist artwork service unavailable".into());
    }
    Ok(results)
}

#[tauri::command]
pub(crate) async fn artist_artwork_download(image: String) -> Result<tauri::ipc::Response, String> {
    let url = image_url(&image).ok_or("Invalid artist image")?;
    let referer = if super::valid_portrait(url.as_str()) {
        "https://commons.wikimedia.org/"
    } else {
        "https://www.theaudiodb.com/"
    };
    let mut response = request_client()
        .get(url)
        .header("Referer", referer)
        .send()
        .await
        .map_err(|_| "Artist image unavailable")?
        .error_for_status()
        .map_err(|_| "Artist image unavailable")?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Image transfer failed")?
    {
        if bytes.len() + chunk.len() > 24 * 1024 * 1024 {
            return Err("Image too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub(crate) async fn artist_portrait_search(
    caller: tauri::Webview,
    artist: String,
) -> Result<Vec<google_artist_images::PortraitChoice>, String> {
    let artist = artist.trim();
    if caller.label() != "main" || artist.is_empty() || artist.chars().count() > 180 {
        return Err("Invalid artist".into());
    }
    static LATEST: Mutex<Option<oneshot::Sender<()>>> = Mutex::const_new(None);
    latest_portrait_search(&LATEST, async {
        let (existing, google) = tokio::join!(
            artist_artwork_search(artist.to_owned(), "portrait".to_owned()),
            google_artist_images::search(artist),
        );
        if existing.is_err() && google.as_ref().map_or(true, Vec::is_empty) {
            return Err("Artist artwork service unavailable".into());
        }
        Ok(google_artist_images::mix(existing.unwrap_or_default(), google.unwrap_or_default()))
    }).await.unwrap_or_else(|| Ok(Vec::new()))
}

/// There is one portrait picker in the main window. Replacing it drops both
/// old source requests and frees their Google search permits.
async fn latest_portrait_search<T>(
    latest: &Mutex<Option<oneshot::Sender<()>>>,
    search: impl Future<Output = T>,
) -> Option<T> {
    let (cancel, superseded) = oneshot::channel();
    *latest.lock().await = Some(cancel);
    tokio::select! {
        biased;
        _ = superseded => None,
        result = search => Some(result),
    }
}

#[tauri::command]
pub(crate) async fn artist_portrait_download(caller: tauri::Webview, image: String) -> Result<tauri::ipc::Response, String> {
    if caller.label() != "main" || !google_artist_images::can_download(&image).await {
        return Err("Invalid artist image".into());
    }
    let (bytes, _) = crate::cinema_torrent::fetch_artwork_bytes(&image).await.ok_or("Artist image unavailable")?;
    Ok(tauri::ipc::Response::new(bytes))
}
