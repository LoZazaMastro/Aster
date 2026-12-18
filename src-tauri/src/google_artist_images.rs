use reqwest::{Client, Url};
use serde::Serialize;
use serde_json::Value;
use std::{collections::VecDeque, time::{Duration, Instant}};

const SEARCH_API: &str = "https://www.searchapi.io/api/v1/search";
const RESULT_LIMIT: usize = 16;
const CACHE_TIME: Duration = Duration::from_secs(15 * 60);
const MAX_RESPONSE: usize = 512 * 1024;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct PortraitChoice {
    pub(super) image: String,
    pub(super) thumbnail: String,
    pub(super) google: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    publisher: Option<String>,
}

struct Cached {
    artist: String,
    time: Instant,
    results: Result<Vec<PortraitChoice>, ()>,
}

static CACHE: tokio::sync::Mutex<VecDeque<Cached>> = tokio::sync::Mutex::const_new(VecDeque::new());
static REQUESTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn https_url(value: &str) -> Option<Url> {
    if value.len() > 4096 { return None; }
    let url = Url::parse(value).ok()?;
    (url.scheme() == "https" && url.host_str().is_some() && url.port().is_none()
        && url.username().is_empty() && url.password().is_none() && url.fragment().is_none()).then_some(url)
}

fn thumbnail_url(value: &str) -> Option<Url> {
    let url = https_url(value)?;
    let host = url.host_str()?;
    let google_cdn = host.strip_prefix("encrypted-tbn").and_then(|host| host.strip_suffix(".gstatic.com"))
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()));
    (google_cdn && url.path() == "/images").then_some(url)
}

fn decode(payload: &Value) -> Result<Vec<PortraitChoice>, ()> {
    if payload.get("error").is_some() { return Err(()); }
    let mut images = Vec::<PortraitChoice>::new();
    for row in payload["images"].as_array().into_iter().flatten() {
        let original = &row["original"];
        let oversized = original["width"].as_u64().zip(original["height"].as_u64())
            .is_some_and(|(width, height)| width.saturating_mul(height) > 40_000_000);
        if oversized { continue; }
        let Some(url) = original["link"].as_str().and_then(https_url) else { continue; };
        let image = url.to_string();
        let Some(thumbnail) = row["thumbnail"].as_str().and_then(thumbnail_url).map(String::from) else { continue; };
        if images.iter().any(|entry| entry.image == image || entry.thumbnail == thumbnail) { continue; }
        let publisher = row["source"]["name"].as_str()
            .map(|name| name.chars().filter(|ch| !ch.is_control()).take(72).collect::<String>().trim().to_owned())
            .filter(|name| !name.is_empty()).or_else(|| url.host_str().map(str::to_owned));
        images.push(PortraitChoice { image, thumbnail, google: true, publisher });
        if images.len() == RESULT_LIMIT { break; }
    }
    Ok(images)
}

pub(super) fn mix(existing: Vec<String>, google: Vec<PortraitChoice>) -> Vec<PortraitChoice> {
    let mut existing = existing.into_iter().map(|image| PortraitChoice {
        thumbnail: image.clone(), image, google: false, publisher: None,
    });
    let mut google = google.into_iter();
    let mut result = Vec::<PortraitChoice>::new();
    loop {
        let pair = [existing.next(), google.next()];
        if pair.iter().all(Option::is_none) { return result; }
        for item in pair.into_iter().flatten() {
            if !result.iter().any(|entry| entry.image == item.image) { result.push(item); }
        }
    }
}

async fn request(artist: &str, key: &str) -> Result<Vec<PortraitChoice>, ()> {
    let mut url = Url::parse(SEARCH_API).map_err(|_| ())?;
    let query = format!("{artist} music artist portrait");
    url.query_pairs_mut().extend_pairs([("engine", "google_images"), ("q", query.as_str()), ("safe", "active")]);
    let client = Client::builder()
        .user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (artist artwork)"))
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
        .timeout(Duration::from_secs(4))
        .build().map_err(|_| ())?;
    let mut response = client.get(url).bearer_auth(key).send().await.map_err(|_| ())?;
    if !response.status().is_success() || response.content_length().is_some_and(|len| len > MAX_RESPONSE as u64) {
        return Err(());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
        if body.len() + chunk.len() > MAX_RESPONSE { return Err(()); }
        body.extend_from_slice(&chunk);
    }
    decode(&serde_json::from_slice(&body).map_err(|_| ())?)
}

pub(super) async fn search(artist: &str) -> Result<Vec<PortraitChoice>, ()> {
    let Ok(key) = std::env::var("ASTER_GOOGLE_IMAGES_API_KEY") else { return Ok(Vec::new()); };
    if key.trim().is_empty() { return Ok(Vec::new()); }
    let cached = |entry: &&Cached| {
        let max_age = if entry.results.is_ok() { CACHE_TIME } else { Duration::from_secs(12) };
        entry.artist == artist && entry.time.elapsed() < max_age
    };
    if let Some(entry) = CACHE.lock().await.iter().find(cached) {
        return entry.results.clone();
    }
    let _permit = REQUESTS.acquire().await.map_err(|_| ())?;
    let results = request(artist, key.trim()).await;
    let mut cache = CACHE.lock().await;
    cache.retain(|entry| entry.artist != artist);
    if cache.len() >= 64 { cache.pop_front(); }
    cache.push_back(Cached { artist: artist.to_owned(), time: Instant::now(), results: results.clone() });
    results
}

pub(super) async fn can_download(image: &str) -> bool {
    CACHE.lock().await.iter().filter_map(|entry| entry.results.as_ref().ok())
        .flatten().any(|choice| choice.image == image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn image(url: &str, thumb: &str) -> Value {
        json!({ "original": { "link": url }, "thumbnail": thumb })
    }

    #[test]
    fn google_results_use_originals_and_only_google_thumbnails() {
        let thumb = "https://encrypted-tbn0.gstatic.com/images?q=tbn:original";
        let only = "https://images.example.com/photo.jpg";
        let data = json!({ "images": [
            { "original": { "link": only }, "thumbnail": thumb, "source": { "name": "Publisher" } },
            image("http://images.example.com/no.jpg", thumb),
            image("https://images.example.com/duplicate.jpg", thumb),
            image("https://images.example.com/spoof.jpg", "https://encrypted-tbn0.gstatic.com.attacker.test/images"),
            image("https://user@images.example.com/pw.jpg", "https://encrypted-tbn1.gstatic.com/images"),
            { "original": { "link": "https://images.example.com/huge.jpg", "width": 10000, "height": 10000 },
                "thumbnail": "https://encrypted-tbn3.gstatic.com/images" },
            { "thumbnail": "https://encrypted-tbn2.gstatic.com/images" }
        ]});
        let results = decode(&data).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].image, only);
        assert_eq!(results[0].thumbnail, thumb);
        assert!(results[0].google);
        assert_eq!(results[0].publisher.as_deref(), Some("Publisher"));
        assert!(decode(&json!({"error":"bad key"})).is_err());
    }

    #[test]
    fn mixer_alternates_and_keeps_each_original_once() {
        let first = "https://existing.example/one.jpg".to_owned();
        let second = "https://existing.example/two.jpg".to_owned();
        let google = "https://publisher.example/three.jpg".to_owned();
        let choice = |image: String| PortraitChoice { thumbnail: image.clone(), image, google: true, publisher: None };
        let mixed = mix(vec![first.clone(), second.clone()], vec![choice(first.clone()), choice(google.clone())]);
        assert_eq!(mixed.iter().map(|entry| entry.image.clone()).collect::<Vec<_>>(), vec![first, second, google]);
        assert_eq!(mixed.iter().map(|entry| entry.google).collect::<Vec<_>>(), [false, false, true]);
        let alternated = mix(vec!["A".into(), "B".into()], vec![choice("C".into()), choice("D".into())]);
        assert_eq!(alternated.iter().map(|entry| entry.image.as_str()).collect::<Vec<_>>(), ["A", "C", "B", "D"]);
    }
}
