use super::{json, ArtistLookup};
use reqwest::Url;
use serde_json::Value;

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
    let path = url.path().to_ascii_lowercase();
    if ["%2f", "%5c", "%00", "%25"].iter().any(|escape| path.contains(escape)) { return None; }
    url.set_fragment(None);
    let host = url.host_str()?;
    let permitted = (matches!(
        host,
        "www.theaudiodb.com" | "theaudiodb.com" | "r2.theaudiodb.com"
    ) && url.path().starts_with("/images/media/artist/"))
        || (host == "assets.fanart.tv" && url.path().starts_with("/fanart/music/"))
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
        if !list.iter().any(|known| same_image(known, &url)) && list.len() < 48 {
            list.push(url);
        }
    }
}

async fn search_artist(name: &str) -> Result<Value, ()> {
    let mut url = Url::parse("https://www.theaudiodb.com/api/v1/json/123/search.php").unwrap();
    url.query_pairs_mut().append_pair("s", name);
    json(url).await
}

/// The artist by its MusicBrainz id: the exact one when the name alone names several, or none.
async fn artist_by_id(mbid: &str) -> Result<Value, ()> {
    let mut url = Url::parse("https://www.theaudiodb.com/api/v1/json/123/artist-mb.php").unwrap();
    url.query_pairs_mut().append_pair("i", mbid);
    json(url).await
}

/// fanart.tv's project key for Aster (fanart.tv asks every program for its own, free, from a fanart.tv
/// account). Empty: fanart.tv is not asked. It is the widest collection of artist backgrounds (1920×1080)
/// and has 1000×1000 portraits, looked up by MusicBrainz id only.
const FANART_PROJECT_KEY: &str = "";

fn fanart_pick(list: &Value) -> Option<String> {
    list.as_array()?.iter()
        .filter_map(|item| Some((item["likes"].as_str().and_then(|likes| likes.parse::<u32>().ok()).unwrap_or(0), image_url(item["url"].as_str()?)?)))
        .max_by_key(|(likes, _)| *likes).map(|(_, url)| url.into())
}

/// The most liked portrait and background fanart.tv has for this MusicBrainz artist.
async fn fanart_images(mbid: &str) -> (Option<super::Portrait>, Option<String>) {
    if FANART_PROJECT_KEY.is_empty() || super::musicbrainz_id(mbid).is_none() { return (None, None); }
    let Ok(mut url) = Url::parse(&format!("https://webservice.fanart.tv/v3/music/{mbid}")) else { return (None, None); };
    url.query_pairs_mut().append_pair("api_key", FANART_PROJECT_KEY);
    let Ok(data) = json(url).await else { return (None, None); };
    (fanart_pick(&data["artistthumb"]).map(|url| super::Portrait { url, source: format!("https://fanart.tv/artist/{mbid}/") }),
        fanart_pick(&data["artistbackground"]))
}

pub(super) async fn scan_images(artist: &ArtistLookup) -> Result<(Option<super::Portrait>, Option<String>), ()> {
    let (portrait, background, mbid) = audiodb_images(artist).await?;
    let Some(mbid) = artist.mbid.clone().or(mbid) else { return Ok((portrait, background)); };
    if portrait.is_some() && background.is_some() { return Ok((portrait, background)); }
    let (thumb, wide) = fanart_images(&mbid).await;
    Ok((portrait.or(thumb), background.or(wide)))
}

/// TheAudioDB's record of the artist: by its name, by the other ways the name may be filed, then by the
/// MusicBrainz id of its files or the one MusicBrainz gives for the name or an alias of it.
async fn audiodb_row(artist: &ArtistLookup) -> Result<Option<Value>, ()> {
    for name in std::iter::once(artist.name.trim().to_owned()).chain(super::other_names(&artist.name)) {
        let data = search_artist(&name).await?;
        if let Some(row) = selected_artist(&data, &name) { return Ok(Some(row.clone())); }
    }
    let Some(mbid) = super::musicbrainz_of(artist).await.ok().flatten() else { return Ok(None); };
    let by_id = artist_by_id(&mbid).await.unwrap_or(Value::Null);
    Ok(by_id["artists"].as_array().and_then(|rows| rows.first())
        .filter(|row| row["strMusicBrainzID"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(&mbid))).cloned())
}

async fn audiodb_images(artist: &ArtistLookup) -> Result<(Option<super::Portrait>, Option<String>, Option<String>), ()> {
    let Some(row) = audiodb_row(artist).await? else { return Ok((None, None, None)); };
    if let (Some(expected), Some(found)) = (&artist.mbid, row["strMusicBrainzID"].as_str().filter(|id| !id.is_empty())) {
        if !expected.eq_ignore_ascii_case(found) { return Ok((None, None, None)); }
    }
    let mbid = row["strMusicBrainzID"].as_str().and_then(super::musicbrainz_id);
    let first = |fields: &[&str], skip: Option<&str>| fields.iter()
        .find_map(|field| image_url(row[*field].as_str()?).map(String::from).filter(|url| skip.is_none_or(|old| !same_image(old, url))));
    let portrait = first(PORTRAITS, None).map(|url| super::Portrait { url, source: "https://www.theaudiodb.com/".into() });
    // The wide thumbnail can appear in both lists. Reserve the chosen portrait for the avatar.
    let background = first(BACKGROUNDS, portrait.as_ref().map(|p| p.url.as_str()));
    Ok((portrait, background, mbid))
}

#[tauri::command]
pub(crate) async fn artist_artwork_search(
    app: tauri::AppHandle,
    artist: String,
    kind: String,
) -> Result<Vec<String>, String> {
    use tauri::Manager;
    let artist = artist.trim();
    if artist.is_empty() || artist.chars().count() > 180 {
        return Err("Invalid artist".into());
    }
    let (portrait, fields) = match kind.as_str() {
        "portrait" => (true, PORTRAITS),
        "background" => (false, BACKGROUNDS),
        _ => return Err("Invalid image type".into()),
    };
    let lookup = ArtistLookup { name: artist.to_owned(), mbid: None, track: None };
    let mut results = Vec::new();
    // The picture the automatic search chose comes first: what is on screen is always among the choices.
    let scope = app.state::<crate::aster_services::MusicCoverScope>();
    let local = super::musicbrainz_of_files(artist).map(|mbid| ArtistLookup { mbid: Some(mbid), ..lookup.clone() });
    for known in [Some(&lookup), local.as_ref()].into_iter().flatten() {
        let Some(saved) = scope.portraits.cached(&app, known) else { continue; };
        let shown = if portrait { saved.portrait.map(|picture| picture.url) } else { saved.background };
        if let Some(url) = shown { append(&mut results, &url); }
    }
    // Every source the automatic search asks, and all they have instead of the first picture only.
    let (audio, deezer, photos) = tokio::join!(
        audiodb_row(&lookup),
        async { if portrait { super::deezer_choices(artist).await } else { Vec::new() } },
        super::photo_choices(&lookup, portrait),
    );
    if let Ok(Some(row)) = &audio {
        for field in fields {
            if let Some(value) = row[*field].as_str() {
                append(&mut results, value);
            }
        }
    }
    for url in deezer.iter().chain(&photos) { append(&mut results, url); }
    crate::log::info(&format!("music: artist picture choices, {kind}: {} in all (TheAudioDB {}, Deezer {}, Wikipedia and Commons {})",
        results.len(), if matches!(audio, Ok(Some(_))) { "yes" } else { "no" }, deezer.len(), photos.len()));
    if results.is_empty() && audio.is_err() {
        return Err("Artist artwork service unavailable".into());
    }
    Ok(results)
}

#[tauri::command]
pub(crate) async fn artist_artwork_download(image: String) -> Result<tauri::ipc::Response, String> {
    download_image(&image).await.map(tauri::ipc::Response::new)
}

// Resolve once inside the connector. Never perform a second, unchecked lookup
// or let a proxy choose a different endpoint for an image redirect.
struct ArtworkResolver;

fn valid_addresses(addresses: &[std::net::SocketAddr]) -> bool {
    !addresses.is_empty() && addresses.iter().all(|a| crate::cinema_torrent::public_artwork_ip(a.ip()))
}

impl reqwest::dns::Resolve for ArtworkResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(), 443)).await?.collect();
            if !valid_addresses(&addresses) {
                return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into());
            }
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn artwork_client() -> Option<&'static reqwest::Client> {
    static HTTP: std::sync::OnceLock<Option<reqwest::Client>> = std::sync::OnceLock::new();
    HTTP.get_or_init(|| reqwest::Client::builder()
        .https_only(true).no_proxy()
        .dns_resolver(std::sync::Arc::new(ArtworkResolver))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (https://github.com/LoZazaMastro)"))
        .build().ok()).as_ref()
}

fn provider(url: &Url) -> Option<&'static str> {
    match url.host_str()? {
        "www.theaudiodb.com" | "theaudiodb.com" | "r2.theaudiodb.com" => Some("https://www.theaudiodb.com/"),
        "upload.wikimedia.org" | "thumb.wikimedia.org" => Some("https://commons.wikimedia.org/"),
        "cdn-images.dzcdn.net" | "e-cdns-images.dzcdn.net" => Some("https://www.deezer.com/"),
        "assets.fanart.tv" => Some("https://fanart.tv/"),
        "i.discogs.com" | "img.discogs.com" => Some("https://www.discogs.com/"),
        _ => None,
    }
}

// Only published, full-size TheAudioDB assets have a known equivalent on R2.
// Do not forward arbitrary paths, parameters or tokens to another host.
fn audio_asset(url: &Url) -> Option<(&str, &str)> {
    if !matches!(url.host_str()?, "www.theaudiodb.com" | "theaudiodb.com" | "r2.theaudiodb.com")
        || url.query().is_some() { return None; }
    let (kind, file) = url.path().strip_prefix("/images/media/artist/")?.split_once('/')?;
    let (name, ext) = file.rsplit_once('.')?;
    (matches!(kind, "thumb" | "widethumb" | "fanart" | "banner")
        && matches!(ext, "jpg" | "jpeg" | "png" | "webp")
        && !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
        .then_some((kind, file))
}

pub(super) fn same_image(left: &str, right: &str) -> bool {
    if left == right { return true; }
    if left.rsplit('/').next() != right.rsplit('/').next() { return false; }
    let (Some(a), Some(b)) = (image_url(left), image_url(right)) else { return false; };
    audio_asset(&a).is_some_and(|id| Some(id) == audio_asset(&b))
}

pub(super) fn legacy_wide(url: &str) -> bool {
    image_url(url).is_some_and(|url| matches!(audio_asset(&url), Some(("widethumb", _))))
}

pub(super) fn r2_copy(url: &Url) -> Option<Url> {
    if !matches!(url.host_str()?, "theaudiodb.com" | "www.theaudiodb.com") { return None; }
    audio_asset(url)?;
    let mut moved = url.clone();
    moved.set_host(Some("r2.theaudiodb.com")).ok()?;
    Some(moved)
}

fn next_image(visited: &[Url], status: u16, location: Option<&str>) -> Option<Url> {
    if visited.len() >= 4 { return None; }
    let from = visited.last()?;
    let moved = match status {
        301 | 302 | 303 | 307 | 308 => {
            let raw = location?.trim();
            if raw.is_empty() || raw.len() > 4096 || raw.contains('\\') { return None; }
            let target = from.join(raw).ok()?;
            if target.scheme() != "https" { return None; }
            image_url(target.as_str())?
        }
        404 | 410 => r2_copy(from)?,
        _ => return None,
    };
    (provider(from)? == provider(&moved)? && !visited.contains(&moved)).then_some(moved)
}

pub(super) async fn download_image(image: &str) -> Result<Vec<u8>, String> {
    let url = image_url(image).ok_or("Invalid artist image")?;
    // The entire chain shares the original deadline, including body transfer.
    tokio::time::timeout(std::time::Duration::from_secs(8), fetch_image(url))
        .await.map_err(|_| "Artist image unavailable")?
}

async fn fetch_image(url: Url) -> Result<Vec<u8>, String> {
    const UNAVAILABLE: &str = "Artist image unavailable";
    const LIMIT: usize = 24 * 1024 * 1024;
    let client = artwork_client().ok_or(UNAVAILABLE)?;
    let referer = provider(&url).ok_or(UNAVAILABLE)?;
    let mut visited = vec![url];
    let mut response = loop {
        let response = client.get(visited.last().unwrap().clone())
            .header(reqwest::header::REFERER, referer)
            .send().await.map_err(|_| UNAVAILABLE)?;
        if response.status() == reqwest::StatusCode::OK { break response; }
        let mut locations = response.headers().get_all(reqwest::header::LOCATION).iter();
        let location = locations.next().and_then(|value| value.to_str().ok());
        if locations.next().is_some() { return Err(UNAVAILABLE.into()); }
        let next = next_image(&visited, response.status().as_u16(), location).ok_or(UNAVAILABLE)?;
        visited.push(next);
    };
    if response.content_length().is_some_and(|len| len > LIMIT as u64) {
        return Err("Image too large".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "Image transfer failed")? {
        if chunk.len() > LIMIT - bytes.len() { return Err("Image too large".into()); }
        bytes.extend_from_slice(&chunk);
    }
    let (width, height, _) = crate::artwork_providers::image_size(&bytes).ok_or(UNAVAILABLE)?;
    if u64::from(width) * u64::from(height) > 40_000_000 { return Err("Image too large".into()); }
    Ok(bytes)
}

#[cfg(test)]
mod download_tests {
    use super::*;
    const THUMB: &str = "https://www.theaudiodb.com/images/media/artist/thumb/abc.jpg";

    #[test]
    fn artist_redirects_stay_within_the_original_image_service() {
        let start = [image_url(THUMB).unwrap()];
        for code in [301, 302, 303, 307, 308] {
            let moved = next_image(&start, code, Some("//r2.theaudiodb.com/images/media/artist/thumb/abc.jpg")).unwrap();
            assert!(same_image(THUMB, moved.as_str()));
            assert_eq!(next_image(&start, code, Some("other.jpg")).unwrap().path(), "/images/media/artist/thumb/other.jpg");
        }
        for target in ["http://www.theaudiodb.com/images/media/artist/thumb/abc.jpg",
            "https://www.theaudiodb.com.evil.test/images/media/artist/thumb/photo.jpg",
            "//127.0.0.1/images/media/artist/thumb/x", "//[::1]/images/media/artist/thumb/x",
            "//r2.theaudiodb.com:8443/images/media/artist/thumb/a.jpg",
            "//user:abc@r2.theaudiodb.com/images/media/artist/thumb/a.jpg",
            "https://upload.wikimedia.org/wikipedia/commons/thumb/a.jpg",
            "/images/media/artist/../other", "/images/media/artist/thumb/%2f..%2flogin",
            "/login", "#loop", "", "data:image/jpeg;base64,abc", "file:///C:/test", "ftp://www.theaudiodb.com/images/media/artist/foo"] {
            assert!(next_image(&start, 302, Some(target)).is_none(), "{target}");
        }
        for code in [204, 206, 300, 304, 305, 306, 401, 403, 429, 500] {
            assert!(next_image(&start, code, Some("other.jpg")).is_none());
        }
        assert!(next_image(&start, 301, None).is_none());
    }

    #[test]
    fn legacy_artist_cdn_fallback_is_bounded_and_never_repeats_a_request() {
        let mut visited = vec![image_url(THUMB).unwrap()];
        let moved = next_image(&visited, 404, None).unwrap();
        assert_eq!(moved.host_str(), Some("r2.theaudiodb.com"));
        assert_eq!(moved.path(), visited[0].path());
        visited.push(moved);
        assert!(next_image(&visited, 302, Some(THUMB)).is_none());
        assert!(next_image(&visited, 404, None).is_none());
        for path in ["one.jpg", "two.jpg"] {
            visited.push(next_image(&visited, 301, Some(path)).unwrap());
        }
        assert!(next_image(&visited, 302, Some("three.jpg")).is_none());
        for path in ["abc.jpg?x=y", "subfolder/abc.jpg", "artist.html", "abc.jpg/medium"] {
            assert!(next_image(&[visited[0].join(path).unwrap()], 404, None).is_none());
        }
    }

    #[test]
    fn artist_resolution_rejects_mixed_and_non_public_addresses() {
        let valid = "1.1.1.1:443".parse().unwrap();
        assert!(valid_addresses(&[valid]));
        assert!(!valid_addresses(&[]));
        for denied in ["127.0.0.1:443", "169.254.169.254:443", "10.1.1.1:443", "100.72.33.1:443",
            "[::1]:443", "[fc00::1]:443", "[::ffff:192.168.1.2]:443"] {
            assert!(!valid_addresses(&[valid, denied.parse().unwrap()]));
        }
    }
}
