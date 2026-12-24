use reqwest::{Client, RequestBuilder, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use crate::failure::{Code, Failure};
use crate::store::{secret, AppState};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PLAYNITE_IGDB: &str = "https://api2.playnite.link/api/igdb";
const IIDB: &str = "https://iidb-api.iisu.network/api/v1";
const PS: &str = "https://web.np.playstation.com/api/graphql/v1//op";
const IGN: &str = "https://mollusk.apis.ign.com/graphql";
const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_HEADER: usize = 256 * 1024;
const UNAVAILABLE: &str = "Artwork provider unavailable";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind { Cover, Wide, Hero, Logo, Icon }

impl Kind {
    fn parse(value: &str) -> Result<Self, String> {
        Ok(match value {
            "cover" | "grid_p" => Self::Cover,
            "wide" | "landscape" | "grid_l" => Self::Wide,
            "hero" => Self::Hero,
            "logo" => Self::Logo,
            "icon" => Self::Icon,
            _ => return Err("Unknown kind of art".into()),
        })
    }

    fn accepts(self, width: u32, height: u32) -> bool {
        let w = u64::from(width);
        let h = u64::from(height);
        match self {
            Self::Cover => w * 10 <= h * 13,
            Self::Icon => w * 10 >= h * 8 && w * 10 <= h * 13,
            Self::Wide | Self::Hero => w * 4 >= h * 5,
            Self::Logo => true,
        }
    }
}

#[derive(Default)]
struct Credentials {
    key: Option<String>,
    client_id: Option<String>,
    access_token: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderGame {
    id: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_year: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    page_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    platform: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderChoice {
    url: String,
    thumb: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    asset_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    page_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    product_id: Option<String>,
    content_kind: &'static str,
    label: String,
}

type Rows = Vec<Value>;

fn http() -> Result<Client, String> {
    Client::builder().user_agent("Aster Artwork")
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build().map_err(|_| UNAVAILABLE.into())
}

fn input(value: &str) -> Result<&str, String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 160 || value.chars().any(char::is_control) {
        Err("Enter a game title".into())
    } else { Ok(value) }
}

fn credential(explicit: Option<&str>, environment: &str) -> Option<String> {
    explicit.map(str::to_owned).or_else(|| std::env::var(environment).ok())
        .filter(|s| !s.trim().is_empty() && s.len() < 2048 && s.bytes().all(|b| b.is_ascii_graphic()))
}

fn text<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| value.get(key)?.as_str().filter(|text| !text.is_empty()))
}

fn rows(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn number(value: &Value, keys: &[&str]) -> Option<u32> {
    keys.iter().find_map(|key| {
        let item = value.get(key)?;
        item.as_u64().and_then(|v| u32::try_from(v).ok())
            .or_else(|| item.as_str()?.parse().ok()).filter(|n| (1..=65535).contains(n))
    })
}

fn identity(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        let set = value.get(key)?;
        set.as_str().map(str::to_owned).or_else(|| set.as_u64().map(|n| n.to_string()))
    }).filter(|id| !id.is_empty())
}

fn provider_id(value: &str) -> Option<&str> {
    (!value.is_empty() && value.len() <= 100 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))).then_some(value)
}

fn numeric_id(value: &str) -> Option<&str> {
    (value.len() <= 16 && value.parse::<u64>().ok()? > 0).then_some(value)
}

fn words(value: &str) -> String {
    let mut normalized = String::new();
    let mut space = false;
    for ch in value.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            if space { normalized.push(' '); space = false; }
            normalized.push(ch);
        } else if !normalized.is_empty() { space = true; }
    }
    normalized
}

fn slug(value: &str) -> String { words(value).replace(' ', "-") }

fn title_score(query: &str, candidate: &str) -> u8 {
    let q = words(query);
    let c = words(candidate);
    if q.is_empty() || c.is_empty() { return 0; }
    if q == c { return 3; }
    if c.strip_prefix(&q).is_some_and(|ending| ending.starts_with(' ')) { return 2; }
    if q.chars().count() > 6 && c.split_whitespace().collect::<Vec<_>>().windows(q.split_whitespace().count())
        .any(|tokens| tokens.iter().copied().eq(q.split_whitespace())) { return 1; }
    0
}

fn checked_url(raw: &str, hosts: &[&str]) -> Option<Url> {
    let raw = raw.trim();
    let raw = if raw.starts_with("//") { format!("https:{raw}") }
        else if let Some(rest) = raw.strip_prefix("http://") { format!("https://{rest}") }
        else { raw.to_owned() };
    let url = Url::parse(&raw).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
        && url.port().is_none() && hosts.iter().any(|base| host == *base || host.strip_suffix(base).is_some_and(|prefix| prefix.ends_with('.')))).then_some(url)
}

fn mime_of(url: &Url) -> Option<String> {
    let path = url.path().to_ascii_lowercase();
    if path.contains("/f_jpg/") || path.ends_with(".jpg") || path.ends_with(".jpeg") { return Some("image/jpeg".into()); }
    for ext in ["png", "webp", "avif", "gif"] {
        if path.ends_with(&format!(".{ext}")) { return Some(format!("image/{ext}")); }
    }
    None
}

fn candidate(raw: &str, thumb: Option<&str>, image_hosts: &[&str], width: Option<u32>, height: Option<u32>,
    game: &ProviderGame, screenshot: bool, label: &str) -> Option<ProviderChoice> {
    let url = checked_url(raw, image_hosts)?;
    let thumb = thumb.and_then(|link| checked_url(link, image_hosts)).unwrap_or_else(|| url.clone());
    Some(ProviderChoice { mime: mime_of(&url), url: url.into(), thumb: thumb.into(), asset_id: None, width, height,
        product_id: Some(game.id.clone()), page_url: game.page_url.clone(),
        content_kind: if screenshot { "screenshot" } else { "artwork" }, label: label.into() })
}

async fn read(mut response: reqwest::Response, limit: usize, partial: bool) -> Result<Vec<u8>, Failure> {
    let status = response.status().as_u16();
    if !response.status().is_success() { return Err(Failure::new(Code::ArtworkHttp, format!("HTTP {status}")).with_http(status)); }
    if !partial && response.content_length().is_some_and(|size| size > limit as u64) { return Err(UNAVAILABLE.into()); }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
        let left = limit.saturating_sub(body.len());
        if chunk.len() > left {
            if !partial { return Err(UNAVAILABLE.into()); }
            body.extend(&chunk[..left]);
            break;
        }
        body.extend(&chunk);
        if partial && body.len() >= limit { break; }
    }
    Ok(body)
}

async fn fetch(request: RequestBuilder) -> Result<Value, String> {
    let response = crate::art::send_art_read(request).await.map_err(|_| UNAVAILABLE)?;
    if matches!(response.status().as_u16(), 401 | 403) { return Err("Artwork provider access denied".into()); }
    let body = read(response, MAX_BODY, false).await?;
    let value: Value = serde_json::from_slice(&body).map_err(|_| UNAVAILABLE)?;
    if value.get("errors").is_some_and(|errors| !rows(Some(errors)).is_empty()) { return Err(UNAVAILABLE.into()); }
    Ok(value)
}

async fn page(request: RequestBuilder) -> Result<Option<String>, Failure> {
    let response = crate::art::send_art_read(request).await.map_err(|_| UNAVAILABLE)?;
    if response.status() == reqwest::StatusCode::NOT_FOUND { return Ok(None); }
    let body = read(response, MAX_BODY, false).await?;
    Ok(Some(String::from_utf8_lossy(&body).into_owned()))
}

pub(crate) fn image_size(data: &[u8]) -> Option<(u32, u32, &'static str)> {
    let be = |p: usize| Some(u32::from(u16::from_be_bytes(data.get(p..p + 2)?.try_into().ok()?)));
    let be32 = |p: usize| Some(u32::from_be_bytes(data.get(p..p + 4)?.try_into().ok()?));
    let le = |p: usize| Some(u32::from(u16::from_le_bytes(data.get(p..p + 2)?.try_into().ok()?)));
    let le24 = |p: usize| Some(u32::from_le_bytes([*data.get(p)?, *data.get(p + 1)?, *data.get(p + 2)?, 0]));
    let result = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        (be32(16)?, be32(20)?, "image/png")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        (le(6)?, le(8)?, "image/gif")
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        match data.get(12..16)? {
            b"VP8X" => (le24(24)? + 1, le24(27)? + 1, "image/webp"),
            b"VP8 " => (le(26)? & 0x3fff, le(28)? & 0x3fff, "image/webp"),
            b"VP8L" => {
                let bits = u32::from_le_bytes(data.get(21..25)?.try_into().ok()?);
                ((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1, "image/webp")
            }
            _ => return None,
        }
    } else if data.starts_with(b"\xff\xd8") {
        let mut index = 2;
        loop {
            if *data.get(index)? != 0xff { return None; }
            index += 1;
            if *data.get(index)? == 0xff { continue; }
            let marker = *data.get(index)?;
            index += 1;
            if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
                break (be(index + 5)?, be(index + 3)?, "image/jpeg");
            }
            if marker == 0xda || marker == 0xd9 { return None; }
            let segment = be(index)?;
            if segment < 2 { return None; }
            index += segment as usize;
        }
    } else { return None; };
    (result.0 > 0 && result.1 > 0).then_some(result)
}

pub(crate) async fn image_dimensions(http: &Client, address: &str) -> Option<(u32, u32, &'static str)> {
    let url = Url::parse(address).ok()?;
    let referer = format!("{}/", url.origin().ascii_serialization());
    for ranged in [true, false] {
        let mut request = http.get(url.clone())
            .header("Accept", "image/png,image/jpeg,image/webp,image/gif,*/*;q=0.1")
            .header("Referer", &referer);
        if ranged {
            request = request.header("Range", format!("bytes=0-{}", MAX_HEADER - 1));
        }
        if let Ok(response) = request.send().await {
            if let Ok(bytes) = read(response, MAX_HEADER, true).await {
                if let Some(info) = image_size(&bytes) { return Some(info); }
            }
        }
    }
    None
}

type ImageDimensions = (u32, u32, &'static str);
type LaunchBoxProbe = tokio::sync::OnceCell<Option<(ImageDimensions, Instant)>>;

const LAUNCHBOX_PROBE_LIMIT: usize = 512;
const LAUNCHBOX_PROBE_MAX_URL_BYTES: usize = 512;
const LAUNCHBOX_PROBE_TTL: Duration = Duration::from_secs(5 * 60);

async fn launchbox_image_dimensions(http: &Client, address: &str) -> Option<ImageDimensions> {
    if address.len() > LAUNCHBOX_PROBE_MAX_URL_BYTES {
        return image_dimensions(http, address).await;
    }
    use std::sync::Arc;
    static PROBES: OnceLock<Mutex<HashMap<String, Arc<LaunchBoxProbe>>>> = OnceLock::new();
    let probes = PROBES.get_or_init(|| Mutex::new(HashMap::new()));
    let probe = {
        let mut entries = probes.lock().unwrap();
        if entries.get(address).and_then(|entry| entry.get()).and_then(|value| *value)
            .is_some_and(|(_, completed)| completed.elapsed() >= LAUNCHBOX_PROBE_TTL) {
            entries.remove(address);
        }
        if let Some(existing) = entries.get(address) {
            existing.clone()
        } else {
            if entries.len() >= LAUNCHBOX_PROBE_LIMIT {
                entries.retain(|_, entry| entry.get().is_some() || Arc::strong_count(entry) > 1);
            }
            if entries.len() >= LAUNCHBOX_PROBE_LIMIT {
                let oldest = entries.iter()
                    .filter_map(|(url, entry)| Some((url, entry.get()?.as_ref()?.1)))
                    .min_by_key(|(_, completed)| *completed).map(|(url, _)| url.clone());
                if let Some(oldest) = oldest { entries.remove(&oldest); }
            }
            let probe = Arc::new(LaunchBoxProbe::new());
            if entries.len() < LAUNCHBOX_PROBE_LIMIT {
                entries.insert(address.to_owned(), probe.clone());
            }
            probe
        }
    };
    let outcome = probe.get_or_init(|| async {
        image_dimensions(http, address).await.map(|dimensions| (dimensions, Instant::now()))
    }).await;
    if let Some((dimensions, _)) = *outcome {
        return Some(dimensions);
    }
    // A disconnected gallery can be reopened immediately after the network comes back.
    let mut entries = probes.lock().unwrap();
    if entries.get(address).is_some_and(|current| Arc::ptr_eq(current, &probe)) {
        entries.remove(address);
    }
    None
}

async fn finish(http: &Client, picks: Vec<ProviderChoice>, kind: Kind) -> Vec<ProviderChoice> {
    use futures::{stream, StreamExt};
    let mut unique = HashSet::new();
    let work = stream::iter(picks.into_iter().filter(|item| unique.insert(item.url.clone())).enumerate())
        .map(|(order, mut item)| async move {
            if item.width.is_none() || item.height.is_none() {
                let dimensions = if item.label == "LaunchBox" {
                    launchbox_image_dimensions(http, &item.url).await
                } else {
                    image_dimensions(http, &item.url).await
                };
                if let Some((w, h, mime)) = dimensions {
                    item.width = Some(w);
                    item.height = Some(h);
                    item.mime = Some(mime.into());
                }
            }
            // Andrea, 10 Dec: LaunchBox labels its box fronts, so they are covers whatever their shape; the
            // Nintendo 64 boxes lie on their side (about 1.43:1) and the shape check dropped all of them.
            let labelled_box = kind == Kind::Cover && item.label == "LaunchBox";
            let qualifies = item.width.zip(item.height).map_or(kind == Kind::Logo || labelled_box, |(w, h)| labelled_box || kind.accepts(w, h));
            qualifies.then_some((order, item))
        }).buffer_unordered(6).collect::<Vec<_>>().await;
    let mut found: Vec<_> = work.into_iter().flatten().collect();
    found.sort_by_key(|(order, item)| {
        let pixels = u64::from(item.width.unwrap_or(0)) * u64::from(item.height.unwrap_or(0));
        (std::cmp::Reverse(pixels), *order)
    });
    found.into_iter().map(|(_, item)| item).collect()
}

/// Whether a provider's platform name (LaunchBox's «Nintendo 64») matches Aster's platform id.
fn same_console(name: Option<&str>, console: &str) -> bool {
    name.is_some_and(|name| if console == "windows" {
        name.trim().eq_ignore_ascii_case("Windows")
    } else {
        crate::emulation_metadata::exact_console(name) == Some(console)
    })
}

fn selection<T, F, G>(hits: &[T], query: &str, chosen: Option<&str>, id: F, title: G) -> Vec<usize>
where F: Fn(&T) -> Option<String>, G: Fn(&T) -> Option<&str> {
    if let Some(chosen) = chosen {
        return hits.iter().position(|hit| id(hit).is_some_and(|value| value.eq_ignore_ascii_case(chosen))).into_iter().collect();
    }
    let mut matches: Vec<_> = hits.iter().enumerate().filter_map(|(index, hit)| {
        let score = title_score(query, title(hit)?);
        (score > 0).then_some((score, index))
    }).collect();
    matches.sort_by_key(|(score, index)| (std::cmp::Reverse(*score), *index));
    matches.into_iter().map(|(_, index)| index).collect()
}


fn store_language(value: &str) -> &str {
    match value.split('-').next().unwrap_or_default() {
        "it" => "it-IT", "de" => "de-DE", "fr" => "fr-FR", "es" => "es-ES", "ru" => "ru-RU", _ => "en-US",
    }
}

fn release_year(value: &Value) -> Option<i32> {
    let number = value.as_i64().or_else(|| value.as_str()?.parse().ok());
    let year = if let Some(number) = number {
        if (1940..=2150).contains(&number) { number as i32 }
        else if number.abs_diff(0) < 10_000 { return None; }
        else { time::OffsetDateTime::from_unix_timestamp(number).ok()?.year() }
    } else {
        let date = value.as_str()?;
        if date.as_bytes().get(4) != Some(&b'-') { return None; }
        date.get(..4)?.parse().ok()?
    };
    (1940..=2150).contains(&year).then_some(year)
}

fn game_year(value: &Value) -> Option<i32> {
    ["/initial_release_year", "/first_release_date", "/release_date", "/releaseDate", "/releaseYear",
        "/MarketProperties/0/OriginalReleaseDate", "/metadata/releaseDate", "/release/date", "/releaseDate/start"]
        .iter().find_map(|field| value.pointer(field).and_then(release_year))
}

fn xbox_title(value: &Value) -> Option<&str> {
    text(rows(value.get("LocalizedProperties")).first()?, &["ProductTitle"])
}

async fn xbox(http: &Client, query: &str, selected: Option<&str>, language: &str) -> Result<Rows, String> {
    let market = crate::gamepass::market(language);
    let ids = if let Some(selected) = selected {
        vec![crate::xbox_store::checked(selected)?.to_owned()]
    } else {
        let response = fetch(http.get("https://displaycatalog.mp.microsoft.com/v7.0/productFamilies/autosuggest")
            .query(&[("market", market.as_str()), ("languages", language), ("query", query), ("productFamilyNames", "Games")])).await?;
        rows(response.pointer("/Results/0/Products")).iter().filter_map(|hit| {
            (text(hit, &["Type"])? == "Game").then_some(())?;
            Some(crate::xbox_store::checked(text(hit, &["ProductId"])?).ok()?.to_owned())
        }).take(10).collect::<Vec<_>>()
    };
    if ids.is_empty() { return Ok(vec![]); }
    let endpoint = "https://displaycatalog.mp.microsoft.com/v7.0/products";
    let big_ids = ids.join(",");
    let response = fetch(http.get(endpoint).query(&[
        ("bigIds", big_ids.as_str()), ("market", market.as_str()), ("languages", language), ("fieldsTemplate", "Details"),
    ])).await?;
    Ok(rows(response.get("Products").or_else(|| response.get("products"))).to_vec())
}

fn xbox_game(value: &Value) -> Option<ProviderGame> {
    let id = provider_id(text(value, &["ProductId"])?)?;
    let title = xbox_title(value)?;
    let page_url = format!("https://www.xbox.com/games/store/{}/{id}", slug(title));
    Some(ProviderGame { platform: None, release_year: game_year(value), id: id.into(), title: title.into(), page_url: Some(page_url) })
}

const XBOX_MEDIA: &[&str] = &["store-images.s-microsoft.com", "store-images.microsoft.com", "xboxlive.com"];

fn xbox_choices(value: &Value, game: &ProviderGame, kind: Kind) -> Vec<ProviderChoice> {
    rows(rows(value.get("LocalizedProperties")).first().and_then(|entry| entry.get("Images"))).iter().filter_map(|image| {
        let role = text(image, &["ImagePurpose", "imagePurpose"])?.to_ascii_lowercase();
        let accepted = match kind {
            Kind::Cover => ["poster", "boxart", "boxartlg", "tile", "brandedkeyart", "featurepromotionalsquareart"].contains(&role.as_str()),
            Kind::Wide | Kind::Hero => ["superheroart", "hero", "titledheroart", "imagegallery", "screenshot"].contains(&role.as_str()),
            Kind::Icon => role == "logo",
            Kind::Logo => false,
        };
        if !accepted { return None; }
        let width = number(image, &["Width", "width"]);
        let height = number(image, &["Height", "height"]);
        let mut url = checked_url(text(image, &["Uri", "uri", "Url", "url"])?, XBOX_MEDIA)?;
        let resized = matches!(url.host_str(), Some("store-images.s-microsoft.com" | "store-images.microsoft.com"));
        let thumb = if resized {
            if let Some((width, height)) = width.zip(height).filter(|(w, h)| (1..=16_384).contains(w) && (1..=16_384).contains(h)) {
                let mut thumb = url.clone();
                let thumb_width = width.min(640);
                let thumb_height = (height * thumb_width / width).max(1);
                thumb.set_query(Some(&format!("w={thumb_width}&h={thumb_height}&q=85")));
                url.set_query(Some(&format!("w={width}&h={height}&q=100")));
                Some(thumb)
            } else { None }
        } else { None };
        candidate(url.as_str(), thumb.as_ref().map(Url::as_str), XBOX_MEDIA, width, height,
            game, matches!(role.as_str(), "imagegallery" | "screenshot"), &game.title)
    }).collect()
}

async fn ps_search(http: &Client, query: &str, language: &str) -> Result<Rows, String> {
    const HASH: &str = "4df6284f982e57bec70f23c77e2c219dc792eb19af7fb3d3a81767aa3f1958aa";
    let preferred = language.split_once('-').unwrap_or(("en", "US"));
    let mut success = false;
    let options = if preferred == ("en", "US") { vec![preferred] } else { vec![preferred, ("en", "US")] };
    for (lang, country) in options {
        let variables = json!({"countryCode": country, "languageCode": lang, "nextCursor": "", "pageOffset": 0, "pageSize": 20, "searchTerm": query}).to_string();
        let ext = json!({"persistedQuery":{"version":1,"sha256Hash":HASH}}).to_string();
        let marker = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let correlation = format!("{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}",
            marker & 0xffff_ffff, (marker >> 12) & 0xffff, (marker >> 20) & 0xfff, (marker >> 32) & 0xfff, (marker >> 5) & 0xffff_ffff_ffff);
        let request = http.get(PS)
            .header("Content-Type", "application/json")
            .query(&[("operationName", "getSearchResults"), ("variables", variables.as_str()), ("extensions", ext.as_str())])
            .header("Origin", "https://store.playstation.com")
            .header("Referer", "https://store.playstation.com/")
            .header("apollographql-client-name", "@sie-ppr-web-store/app")
            .header("apollographql-client-version", "0.113.0")
            .header("X-PSN-App-Ver", "@sie-ppr-web-store/app/0.113.0-")
            .header("X-PSN-Store-Locale-Override", format!("{lang}-{country}"))
            .header("X-PSN-Correlation-ID", &correlation)
            .header("X-PSN-Request-ID", &correlation);
        if let Ok(response) = fetch(request).await {
            success = true;
            let found = rows(response.pointer("/data/universalSearch/results"));
            if !found.is_empty() { return Ok(found.to_vec()); }
        }
    }
    if success { Ok(vec![]) } else { Err(UNAVAILABLE.into()) }
}

fn ps_game(value: &Value, language: &str) -> Option<ProviderGame> {
    let title = text(value, &["name", "title"])?;
    let id = identity(value, &["id", "productId", "conceptId"])?;
    provider_id(&id)?;
    let href = text(value, &["url", "href"]).and_then(|url| checked_url(url, &["store.playstation.com"])).map(|url| url.to_string());
    let page_url = href.or_else(|| {
        let route = if id.bytes().all(|byte| byte.is_ascii_digit()) { "concept" } else { "product" };
        Some(format!("https://store.playstation.com/{}/{route}/{id}", language.to_ascii_lowercase()))
    });
    Some(ProviderGame { platform: None, release_year: game_year(value), title: title.into(), id, page_url })
}

fn ps_choices(value: &Value, game: &ProviderGame, kind: Kind) -> Vec<ProviderChoice> {
    rows(value.get("media")).iter().filter_map(|image| {
        let role = text(image, &["role"])?.to_ascii_uppercase();
        let accepted = match kind {
            Kind::Cover => matches!(role.as_str(), "MASTER" | "PORTRAIT_BANNER"),
            Kind::Wide | Kind::Hero => matches!(role.as_str(), "BACKGROUND" | "SIXTEEN_BY_NINE_BANNER" | "EDITION_KEY_ART" | "SCREENSHOT"),
            Kind::Logo => role == "LOGO",
            Kind::Icon => false,
        };
        if !accepted || text(image, &["type"]).is_some_and(|value| value.eq_ignore_ascii_case("video")) { return None; }
        candidate(text(image, &["url", "src", "imageUrl"])?, None,
            &["playstation.com", "playstation.net", "sonyentertainmentnetwork.com"],
            None, None, game, role == "SCREENSHOT", &game.title)
    }).collect()
}

/// A PlayStation Store game for the association picker.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlayStationHit {
    id: String,
    title: String,
    year: Option<i32>,
    cover: Option<String>,
    /// What the search result itself says (genres, publisher, rating when listed).
    details: Value,
}

pub(crate) async fn playstation_search(query: &str, language: &str) -> Result<Vec<PlayStationHit>, String> {
    let query = input(query)?;
    let language = store_language(language);
    let found = ps_search(&http()?, query, language).await?;
    let mut seen = HashSet::new();
    Ok(found.iter().filter_map(|value| {
        let game = ps_game(value, language)?;
        if !seen.insert(game.id.clone()) { return None; }
        let cover = rows(value.get("media")).iter()
            .filter(|image| text(image, &["type"]).is_none_or(|kind| !kind.eq_ignore_ascii_case("video")))
            .find(|image| text(image, &["role"]).is_some_and(|role| matches!(role.to_ascii_uppercase().as_str(), "MASTER" | "PORTRAIT_BANNER")))
            .and_then(|image| text(image, &["url", "src", "imageUrl"]))
            .and_then(|url| checked_url(url, &["playstation.com", "playstation.net", "sonyentertainmentnetwork.com"]))
            .map(|url| url.to_string());
        Some(PlayStationHit { details: crate::playstation_metadata::extract(value), id: game.id, title: game.title, year: game.release_year, cover })
    }).take(16).collect())
}

async fn ign_search(http: &Client, query: &str) -> Result<Rows, String> {
    const HASH: &str = "e1c2e012a21b4a98aaa618ef1b43eb0cafe9136303274a34f5d9ea4f2446e884";
    let variables = json!({"term": query, "count": 16, "objectType":"Game"}).to_string();
    let ext = json!({"persistedQuery":{"version":1,"sha256Hash":HASH}}).to_string();
    let response = fetch(http.get(IGN)
        .header("Content-Type", "application/json")
        .query(&[("operationName", "SearchObjectsByName"), ("variables", variables.as_str()), ("extensions", ext.as_str())])
        .header("Origin", "https://www.ign.com").header("Referer", "https://www.ign.com/")
        .header("apollographql-client-name", "kraken").header("apollographql-client-version", "v0.67.0")
        .header("x-apollo-operation-name", "SearchObjectsByName")).await?;
    response.pointer("/data/searchObjectsByName/objects").and_then(Value::as_array)
        .cloned().ok_or_else(|| UNAVAILABLE.into())
}

fn ign_game(value: &Value) -> Option<ProviderGame> {
    let title = value.pointer("/metadata/names/name").and_then(Value::as_str).or_else(|| text(value, &["name"]))?;
    let href = text(value, &["url"]);
    let page_url = href.and_then(|path| Url::parse("https://www.ign.com/").ok()?.join(path).ok())
        .and_then(|url| checked_url(url.as_str(), &["ign.com"]))
        .map(|url| url.to_string());
    let id = identity(value, &["id", "slug"]).or_else(|| Some(slug(title)))?;
    provider_id(&id)?;
    let year = rows(value.get("objectRegions")).iter().flat_map(|region| rows(region.get("releases")))
        .filter_map(|release| release.get("date").and_then(release_year)).min().or_else(|| game_year(value));
    let platform = listed_platforms(rows(value.get("objectRegions")).iter().flat_map(|region| rows(region.get("releases")))
        .filter_map(|release| release.get("platform")));
    Some(ProviderGame { platform, release_year: year, id, title: title.into(), page_url })
}

fn ign_choices(value: &Value, game: &ProviderGame) -> Vec<ProviderChoice> {
    let Some(image) = value.get("primaryImage") else { return vec![]; };
    text(image, &["url"]).and_then(|url| candidate(url, None, &["ign.com", "ignimgs.com"],
        number(image, &["width"]), number(image, &["height"]), game, false, &game.title)).into_iter().collect()
}


fn ign_on_console(value: &Value, console: &str) -> bool {
    rows(value.get("objectRegions")).iter().flat_map(|region| rows(region.get("releases")))
        .flat_map(|release| rows(release.get("platformAttributes")))
        .any(|platform| ["slug", "name"].into_iter().any(|field| {
            platform.get(field).and_then(Value::as_str).and_then(crate::emulation_metadata::exact_console) == Some(console)
        }))
}

fn ign_exact_cover(values: &[Value], title: &str, console: Option<&str>) -> Option<ProviderChoice> {
    let index = crate::art_match::unique(values, |value| {
        if console.is_some_and(|console| !ign_on_console(value, console)) { return None; }
        let game = ign_game(value)?;
        Some((crate::art_match::score(title, &game.title), game.id))
    })?;
    let value = &values[index];
    ign_choices(value, &ign_game(value)?).into_iter().next()
}

/// Resolve the game's editorial square cover directly from IGN's game search.
pub(crate) async fn ign_square_cover(http: &Client, title: &str) -> Result<Option<(Vec<u8>, &'static str)>, String> {
    ign_square_cover_matching(http, title, None).await
}

pub(crate) async fn ign_square_cover_for_console(http: &Client, title: &str, console: &str) -> Result<Option<(Vec<u8>, &'static str)>, String> {
    ign_square_cover_matching(http, title, Some(console)).await
}

async fn ign_square_cover_matching(http: &Client, title: &str, console: Option<&str>) -> Result<Option<(Vec<u8>, &'static str)>, String> {
    let Ok(title) = input(title) else { return Ok(None) };
    let mut values = ign_search(http, title).await?;
    let cleaned = crate::art_match::search_title(title);
    if ign_exact_cover(&values, title, console).is_none() && words(&cleaned) != words(title) {
        values.extend(ign_search(http, &cleaned).await?);
    }
    let Some(choice) = ign_exact_cover(&values, title, console) else { return Ok(None) };
    let response = crate::art::send_art_read(http.get(&choice.url).header("Accept", "image/jpeg,image/png,image/webp")).await.map_err(|_| UNAVAILABLE)?;
    if matches!(response.status().as_u16(), 404 | 410) { return Ok(None); }
    let bytes = read(response, crate::cover_cache::MAX_IMAGE, false).await?;
    let Some((width, height, mime)) = image_size(&bytes) else { return Ok(None) };
    // Square within the bounds the rest of Aster uses (0.91–1.1), not to the pixel.
    let aspect = width as f64 / height.max(1) as f64;
    if !(0.91..=1.1).contains(&aspect) || !(64..=4096).contains(&width) { return Ok(None); }
    let extension = match mime {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        _ => return Ok(None),
    };
    Ok(Some((bytes, extension)))
}

fn ii_key(credentials: &Credentials) -> Result<String, String> {
    credential(credentials.key.as_deref(), "ASTER_IIDB_API_KEY").ok_or_else(|| "iiDB API key required".into())
}

async fn iidb_response(request: RequestBuilder) -> Result<reqwest::Response, String> {
    let response = crate::art::send_art_read(request).await.map_err(|_| UNAVAILABLE)?;
    match response.status().as_u16() {
        200..=299 => Ok(response),
        401 => Err("iiDB API key invalid".into()),
        429 => Err("iiDB request limit reached".into()),
        403 => Err("Artwork provider access denied".into()),
        _ => Err(UNAVAILABLE.into()),
    }
}

async fn iidb_fetch(request: RequestBuilder) -> Result<Value, String> {
    let response = iidb_response(request).await?;
    let data = read(response, MAX_BODY, false).await?;
    serde_json::from_slice(&data).map_err(|_| UNAVAILABLE.into())
}

pub(crate) async fn iidb_console_box_art(http: &Client, state: &AppState, title: &str, console: &str) -> Result<Vec<String>, String> {
    iidb_console_art(http, state, title, console, "boxart", &["boxart"]).await
}

pub(crate) async fn iidb_console_backgrounds(http: &Client, state: &AppState, title: &str, console: &str) -> Result<Vec<String>, String> {
    iidb_console_art(http, state, title, console, "hero,banner,background", &["hero", "banner", "background"]).await
}

async fn iidb_console_art(http: &Client, state: &AppState, title: &str, console: &str,
    slots: &str, kinds: &[&str]) -> Result<Vec<String>, String> {
    let credentials = load_credentials(state, "iidb");
    let Ok(key) = ii_key(&credentials) else { return Ok(Vec::new()); };
    let response = iidb_fetch(http.get(format!("{IIDB}/resolve")).header("X-API-Key", key)
        .query(&[("title", title), ("title_match", "exact"), ("preferred_console", console),
            ("artwork", "recommended"), ("slots", slots), ("candidates_per_slot", "6"),
            ("console_id", console), ("animated", "false"), ("include", "asset_metadata")])).await?;
    if response.pointer("/match/status").and_then(Value::as_str) != Some("matched") { return Ok(Vec::new()); }
    let artwork = response.get("artwork");
    let mut seen = HashSet::new();
    Ok(kinds.iter().flat_map(|kind| rows(artwork.and_then(|art| art.get(*kind)))).filter_map(|asset| {
        if !kinds.contains(&asset.get("type").and_then(Value::as_str)?)
            || asset.get("is_animated").and_then(Value::as_bool) == Some(true)
            || asset.get("console_id").and_then(Value::as_str).and_then(crate::emulation_metadata::exact_console) != Some(console) {
            return None;
        }
        let url = checked_url(text(asset, &["url"])?, &["assets.iisu.network"])?;
        let url = url.to_string();
        seen.insert(url.clone()).then_some(url)
    }).collect())
}

async fn iidb_search(http: &Client, query: &str, credentials: &Credentials, images_only: bool) -> Result<Rows, String> {
    let key = ii_key(credentials)?;
    let response = iidb_fetch(http.get(format!("{IIDB}/search/parents")).header("X-API-Key", key)
        .query(&[("q", query), ("assets_only", if images_only { "true" } else { "false" }), ("limit", "20")])).await?;
    response.as_array().cloned().or_else(|| ["results", "items", "parents"].into_iter()
        .find_map(|name| response.get(name)?.as_array().cloned())).ok_or_else(|| UNAVAILABLE.to_owned())
}

fn iidb_game(value: &Value) -> Option<ProviderGame> {
    let id = identity(value, &["parent_id", "id"])?;
    numeric_id(&id)?;
    let title = text(value, &["name", "title"])?;
    let platform = value.get("primary_platform").and_then(|platform| platform.as_str()
        .or_else(|| text(platform, &["name", "title", "id"]))).filter(|value| !value.is_empty()).map(str::to_owned);
    Some(ProviderGame { platform, release_year: game_year(value), id, title: title.into(), page_url: Some("https://iidb.iisu.network/".into()) })
}

#[derive(Deserialize, Serialize)]
struct GalleryCursor {
    id: String,
    groups: BTreeMap<String, String>,
}

#[derive(Serialize)]
pub(crate) struct ProviderPage {
    options: Vec<ProviderChoice>,
    next: Option<String>,
}

async fn iidb_choices(http: &Client, game: &ProviderGame, kind: Kind, credentials: &Credentials) -> Result<Vec<ProviderChoice>, String> {
    iidb_gallery(http, game, kind, credentials, false, None).await.map(|page| page.0)
}

async fn iidb_gallery(http: &Client, game: &ProviderGame, kind: Kind, credentials: &Credentials,
    square: bool, cursors: Option<&BTreeMap<String, String>>) -> Result<(Vec<ProviderChoice>, BTreeMap<String, String>), String> {
    let id = numeric_id(&game.id).ok_or("Unknown artwork game")?;
    let key = ii_key(credentials)?;
    let asset_types = match kind {
        Kind::Cover if square => &["boxart"][..],
        Kind::Cover => &["boxart", "iisu_boxart"][..],
        // `background` is a resolve slot. The gallery exposes its candidates as hero and banner assets.
        Kind::Wide => &["banner", "hero", "screenshot"][..],
        Kind::Hero => &["hero", "banner", "screenshot"][..],
        Kind::Icon => &["icon"][..],
        Kind::Logo => &["logo"][..],
    };
    let active = asset_types.iter().filter_map(|&asset_type| {
        let after = match cursors { Some(cursors) => cursors.get(asset_type)?.as_str(), None => "" };
        Some((asset_type, after))
    }).collect::<Vec<_>>();
    if active.is_empty() { return Ok((Vec::new(), BTreeMap::new())); }
    let url = format!("{IIDB}/assets/parents/{id}/gallery");
    let response = if let [(asset_type, after)] = active.as_slice() {
        let mut request = http.get(&url).header("X-API-Key", &key)
            .query(&[("asset_type", *asset_type), ("limit", "24")]);
        if !after.is_empty() { request = request.query(&[("cursor", *after)]); }
        iidb_fetch(request).await?
    } else {
        let pages = active.iter().map(|&(asset_type, after)| {
            let mut page = json!({ "asset_type": asset_type, "limit": 24 });
            if !after.is_empty() { page["cursor"] = json!(after); }
            page
        }).collect::<Vec<_>>();
        iidb_fetch(http.post(&url).header("X-API-Key", &key).json(&json!({ "pages": pages }))).await?
    };
    iidb_gallery_page(&response, &active, game)
}

fn iidb_gallery_page(response: &Value, active: &[(&str, &str)], game: &ProviderGame) -> Result<(Vec<ProviderChoice>, BTreeMap<String, String>), String> {
    let mut next = BTreeMap::new();
    let mut picks = Vec::new();
    for &(asset_type, after) in active {
        let group = if active.len() == 1 { response }
            else { response.get("groups").and_then(|groups| groups.get(asset_type)).ok_or(UNAVAILABLE)? };
        let items = group.get("items").and_then(Value::as_array).ok_or(UNAVAILABLE)?;
        let page = group.get("page").ok_or(UNAVAILABLE)?;
        if page.get("has_more").and_then(Value::as_bool).ok_or(UNAVAILABLE)? {
            let cursor = page.get("next_cursor").and_then(Value::as_str).filter(|value| !value.is_empty() && *value != after)
                .ok_or(UNAVAILABLE)?;
            next.insert(asset_type.to_owned(), cursor.to_owned());
        };
        picks.extend(items.iter().filter_map(|image| {
            let url = text(image, &["url", "raw_url"])?;
            let resolution = image.get("resolution");
            let dimensions = resolution.and_then(Value::as_str).and_then(dimensions);
            let w = number(image, &["width"]).or_else(|| number(resolution?, &["width"])).or(dimensions.map(|pair| pair.0));
            let h = number(image, &["height"]).or_else(|| number(resolution?, &["height"])).or(dimensions.map(|pair| pair.1));
            let label = text(image, &["display_name", "name"]).unwrap_or(&game.title);
            let mut item = candidate(url, text(image, &["thumbnail_url"]), &["assets.iisu.network"], w, h, game, asset_type == "screenshot", label)?;
            item.asset_id = identity(image, &["id", "asset_id"]);
            item.mime = text(image, &["mime_type"]).filter(|m| m.starts_with("image/")).map(str::to_owned).or(item.mime);
            Some(item)
        }));
    }
    Ok((picks, next))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IidbSoundbite {
    id: String,
    title: String,
    game_title: String,
    url: String,
    preview_url: String,
    duration_ms: Option<u32>,
}

fn iidb_soundbite(item: &Value, game: &ProviderGame) -> Option<IidbSoundbite> {
    if text(item, &["type"]) != Some("soundbite") { return None; }
    let url = crate::curtain_sound::iidb_audio_url(text(item, &["url", "raw_url"])?)?.to_string();
    let preview_url = text(item, &["preview_url"])
        .and_then(crate::curtain_sound::iidb_audio_url)
        .map(|url| url.to_string()).unwrap_or_else(|| url.clone());
    Some(IidbSoundbite {
        id: identity(item, &["id"]).unwrap_or_else(|| url.clone()),
        title: text(item, &["display_name", "name"]).unwrap_or("iiDB Soundbite").into(),
        game_title: game.title.clone(),
        url, preview_url,
        duration_ms: item.get("duration_ms").and_then(Value::as_u64).and_then(|value| value.try_into().ok()),
    })
}

#[tauri::command]
pub(crate) async fn search_curtain_soundbites(
    state: tauri::State<'_, AppState>, query: String, automatic: Option<bool>,
) -> Result<Vec<IidbSoundbite>, String> {
    let query = input(&query)?;
    let http = http()?;
    let credentials = load_credentials(&state, "iidb");
    let key = ii_key(&credentials)?;
    let game = if let Some(id) = query.strip_prefix("iidb:").and_then(numeric_id) {
        ProviderGame { platform: None, release_year: None, id: id.to_owned(), title: String::new(), page_url: None }
    } else {
        let automatic = automatic.unwrap_or(false);
        let search_term = if automatic { crate::art_match::search_title(query) } else { query.to_owned() };
        let search = iidb_search(&http, &search_term, &credentials, false).await?;
        let games = search.iter().filter_map(iidb_game).collect::<Vec<_>>();
        let best = if automatic {
            crate::art_match::unique(&games, |game| Some((crate::art_match::score(query, &game.title), game.id.clone())))
        } else {
            selection(&games, query, None, |game| Some(game.id.clone()), |game| Some(game.title.as_str())).into_iter().next()
        };
        let Some(best) = best else { return Ok(vec![]) };
        games[best].clone()
    };
    let mut cursor = None::<String>;
    let mut cursors = HashSet::new();
    let mut ids = HashSet::new();
    let mut soundbites = Vec::new();
    loop {
        let mut request = http.get(format!("{IIDB}/assets/parents/{}/gallery", game.id))
            .header("X-API-Key", &key).query(&[("asset_type", "soundbite"), ("limit", "40")]);
        if let Some(after) = &cursor { request = request.query(&[("cursor", after)]); }
        let response = iidb_fetch(request).await?;
        soundbites.extend(rows(response.get("items")).iter().filter_map(|item| iidb_soundbite(item, &game))
            .filter(|soundbite| ids.insert(soundbite.id.clone())));
        let page = &response["page"];
        if page["has_more"].as_bool() != Some(true) { break; }
        let next = page["next_cursor"].as_str().filter(|v| !v.is_empty()).ok_or(UNAVAILABLE)?;
        if !cursors.insert(next.to_owned()) { return Err(UNAVAILABLE.into()); }
        cursor = Some(next.to_owned());
    }
    Ok(soundbites)
}

/// The same keyless catalog path used by the Playnite integration.
pub(crate) async fn igdb_playnite(http: &Client, query: &str, id: Option<&str>) -> Result<Vec<Value>, String> {
    type Cache = HashMap<String, (Instant, Rows)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    const MAX_AGE: Duration = Duration::from_secs(600);
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let (key, request) = if let Some(id) = id {
        let id = numeric_id(id).ok_or("Unknown artwork game")?;
        (format!("game/{id}"), http.get(format!("{PLAYNITE_IGDB}/game/{id}")))
    } else {
        (format!("search/{}", query.to_lowercase()),
            http.post(format!("{PLAYNITE_IGDB}/search")).json(&json!({ "searchTerm": query })))
    };
    if let Some(value) = cache.lock().unwrap().get(&key)
        .filter(|(at, _)| at.elapsed() < MAX_AGE).map(|(_, values)| values.clone()) {
        return Ok(value);
    }
    let response = fetch(request.header("Accept", "application/json")).await?;
    let data = response.get("data").ok_or(UNAVAILABLE)?;
    let values = if id.is_some() {
        data.as_object().map(|_| vec![data.clone()]).unwrap_or_default()
    } else {
        data.as_array().ok_or(UNAVAILABLE)?.clone()
    };

    let mut cache = cache.lock().unwrap();
    cache.retain(|_, (at, _)| at.elapsed() < MAX_AGE);
    if cache.len() >= 96 {
        if let Some(oldest) = cache.iter().min_by_key(|(_, (at, _))| *at).map(|(key, _)| key.clone()) {
            cache.remove(&oldest);
        }
    }
    cache.insert(key, (Instant::now(), values.clone()));
    Ok(values)
}

async fn igdb_official(http: &Client, query: &str, selected: Option<&str>, credentials: &Credentials,
    fields: &str) -> Result<Option<Rows>, String> {
    let Some(client) = credential(credentials.client_id.as_deref(), "ASTER_IGDB_CLIENT_ID") else { return Ok(None); };
    let Some(token) = credential(credentials.access_token.as_deref(), "ASTER_IGDB_ACCESS_TOKEN") else { return Ok(None); };
    let filter = if let Some(selected) = selected {
        format!("where id = {};", numeric_id(selected).ok_or("Unknown artwork game")?)
    } else {
        format!("search {};", serde_json::to_string(query).map_err(|_| UNAVAILABLE)?)
    };
    let body = format!("{filter} fields {fields}; limit 16;");
    let response = fetch(http.post("https://api.igdb.com/v4/games").header("Client-ID", client).bearer_auth(token)
        .header("Accept", "application/json").header("Content-Type", "text/plain").body(body)).await?;
    Ok(Some(rows(Some(&response)).to_vec()))
}

pub(crate) async fn igdb_optional_videos(http: &Client, state: &AppState, id: &str) -> Option<Vec<Value>> {
    let credentials = load_credentials(state, "igdb");
    igdb_official(http, "", Some(id), &credentials, "id,videos.video_id,videos.name").await.ok().flatten()
}

fn listed_platforms<'a>(values: impl Iterator<Item = &'a Value>) -> Option<String> {
    let labels: Vec<_> = values.filter_map(|value| value.as_str().or_else(|| text(value, &["name"])))
        .filter(|value| !value.is_empty() && value.len() <= 60).take(4).collect();
    (!labels.is_empty()).then(|| labels.join(" / "))
}

fn igdb_game(value: &Value) -> Option<ProviderGame> {
    let id = identity(value, &["id"])?;
    numeric_id(&id)?;
    let title = text(value, &["name"])?;
    let page_url = text(value, &["url"]).and_then(|url| checked_url(url, &["igdb.com"])).map(|url| url.to_string());
    let platform = listed_platforms(rows(igdb_media(value, "platforms", "platforms_expanded")).iter());
    Some(ProviderGame { platform, release_year: game_year(value), id, title: title.into(), page_url })
}

pub(crate) fn igdb_media<'a>(value: &'a Value, direct: &str, expanded: &str) -> Option<&'a Value> {
    value.get(expanded).filter(|item| item.is_object() || item.as_array().is_some_and(|items| !items.is_empty()))
        .or_else(|| value.get(direct))
}

pub(crate) fn igdb_original_image(image: &Value) -> Option<String> {
    let id = text(image, &["image_id"])?;
    if id.len() > 100 || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')) {
        return None;
    }
    Some(format!("https://images.igdb.com/igdb/image/upload/t_original/{id}.jpg"))
}

fn igdb_choices(value: &Value, game: &ProviderGame, kind: Kind) -> Vec<ProviderChoice> {
    let media_field = |direct, expanded| igdb_media(value, direct, expanded);
    let media: Vec<(&Value, bool)> = match kind {
        Kind::Cover => media_field("cover", "cover_expanded").map(|image| (image, false)).into_iter().collect(),
        Kind::Wide | Kind::Hero => rows(media_field("artworks", "artworks_expanded")).iter().map(|item| (item, false))
            .chain(rows(media_field("screenshots", "screenshots_expanded")).iter().map(|item| (item, true))).collect(),
        Kind::Logo | Kind::Icon => vec![],
    };
    media.into_iter().filter_map(|(image, screenshot)| {
        let url = igdb_original_image(image)?;
        let thumbnail = url.replace("/t_original/", "/t_720p/");
        candidate(&url, Some(&thumbnail),
            &["images.igdb.com"], number(image, &["width"]), number(image, &["height"]), game, screenshot, &game.title)
    }).collect()
}

fn igdb_console_match(value: &Value, console: &str) -> Option<bool> {
    let mut names = rows(igdb_media(value, "platforms", "platforms_expanded")).iter()
        .flat_map(|platform| [platform.as_str(), text(platform, &["name"]), text(platform, &["alternative_name"])])
        .flatten().peekable();
    names.peek()?;
    Some(names.any(|name| crate::emulation_metadata::exact_console(name) == Some(console)))
}

pub(crate) async fn igdb_console_backgrounds(http: &Client, state: &AppState, title: &str, console: &str) -> Result<Vec<String>, String> {
    igdb_console_backgrounds_matching(http, state, title, console, false).await
}

pub(crate) async fn igdb_console_curtains(http: &Client, state: &AppState, title: &str, console: &str) -> Result<Vec<String>, String> {
    igdb_console_backgrounds_matching(http, state, title, console, true).await
}

async fn igdb_console_backgrounds_matching(
    http: &Client, state: &AppState, title: &str, console: &str, strict: bool,
) -> Result<Vec<String>, String> {
    let query = crate::art_match::search_title(title);
    let credentials = load_credentials(state, "igdb");
    let hits = game_rows(http, "igdb", &query, None, "en-US", &credentials).await?;
    let identified_console = hits.iter().any(|(game, value)| {
        crate::art_match::score(title, &game.title) >= 2 && igdb_console_match(value, console) == Some(true)
    });
    let Some(index) = crate::art_match::unique(&hits, |(game, value)| {
        let console_match = igdb_console_match(value, console);
        if console_match == Some(false) || (strict || identified_console) && console_match != Some(true) { return None; }
        let score = crate::art_match::score(title, &game.title);
        (score >= 2).then(|| (score, game.id.clone()))
    }) else { return Ok(Vec::new()); };
    let (game, value) = &hits[index];
    let mut choices = igdb_choices(value, game, Kind::Hero);
    if choices.iter().all(|choice| choice.content_kind == "screenshot") {
        match igdb_playnite(http, &query, Some(&game.id)).await {
            Ok(detailed) => if let Some(value) = detailed.first() {
                if igdb_console_match(value, console) == Some(false) { return Ok(Vec::new()); }
                let expanded = igdb_choices(value, game, Kind::Hero);
                if !expanded.is_empty() { choices = expanded; }
            },
            Err(error) if choices.is_empty() => return Err(error),
            Err(_) => {}
        }
    }
    let (artwork, screenshots): (Vec<_>, Vec<_>) = choices.into_iter().partition(|choice| choice.content_kind != "screenshot");
    Ok(artwork.into_iter().take(6).chain(screenshots.into_iter().take(6)).map(|choice| choice.url).collect())
}

async fn igdb_gallery(http: &Client, game: &ProviderGame, credentials: &Credentials,
    cursors: Option<&BTreeMap<String, String>>) -> Result<Option<(Vec<ProviderChoice>, BTreeMap<String, String>)>, String> {
    let Some(client) = credential(credentials.client_id.as_deref(), "ASTER_IGDB_CLIENT_ID") else { return Ok(None); };
    let Some(token) = credential(credentials.access_token.as_deref(), "ASTER_IGDB_ACCESS_TOKEN") else { return Ok(None); };
    let id = numeric_id(&game.id).ok_or("Unknown artwork game")?;
    const LIMIT: usize = 24;
    let mut next = BTreeMap::new();
    let mut media = serde_json::Map::new();
    for kind in ["artworks", "screenshots"] {
        let offset = match cursors {
            Some(active) => match active.get(kind) {
                Some(offset) => offset.parse::<usize>().map_err(|_| "Invalid value")?,
                None => continue,
            },
            None => 0,
        };
        let body = format!("fields image_id,width,height; where game = {id}; sort id asc; limit {LIMIT}; offset {offset};");
        let response = fetch(http.post(format!("https://api.igdb.com/v4/{kind}")).header("Client-ID", &client).bearer_auth(&token)
            .header("Accept", "application/json").header("Content-Type", "text/plain").body(body)).await?;
        let count = response.as_array().ok_or(UNAVAILABLE)?.len();
        if count == LIMIT {
            next.insert(kind.to_owned(), offset.checked_add(count).ok_or("Invalid value")?.to_string());
        }
        media.insert(kind.to_owned(), response);
    }
    Ok(Some((igdb_choices(&Value::Object(media), game, Kind::Hero), next)))
}

fn matches_square(asset: &ProviderChoice) -> Option<bool> {
    let (width, height) = asset.width.zip(asset.height)?;
    Some((0.91..=1.1).contains(&(f64::from(width) / f64::from(height))))
}

fn html_value(value: &str) -> String {
    value.replace("&amp;", "&").replace("&#39;", "'").replace("&quot;", "\"").replace("&#x2F;", "/").replace("\\/", "/").replace("\\u0026", "&")
}

pub(crate) fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let token = format!(" {name}=");
    let value = tag.strip_prefix(token.trim_start()).or_else(|| tag.split_once(&token).map(|(_, value)| value))?;
    let quote = value.chars().next()?;
    if matches!(quote, '\'' | '"') { value.get(1..)?.split_once(quote).map(|(body, _)| body) }
    else { value.split_whitespace().next() }
}

fn property(html: &str, attribute_name: &str, name: &str) -> Option<String> {
    html.split('<').filter_map(|fragment| fragment.split_once('>').map(|(start, _)| start))
        .find_map(|tag| (attribute(tag, attribute_name)? == name).then(|| attribute(tag, "content").map(html_value)).flatten())
}

pub(crate) fn dimensions(value: &str) -> Option<(u32, u32)> {
    for (index, _) in value.match_indices(['x', 'X', '×']) {
        let left = value[..index].trim_end();
        let right = value[index..].chars().next()?.len_utf8();
        let right = value[index + right..].trim_start();
        let width: String = left.chars().rev().take_while(char::is_ascii_digit).take(5).collect::<Vec<_>>().into_iter().rev().collect();
        let height: String = right.chars().take_while(char::is_ascii_digit).take(5).collect();
        if width.len() >= 3 && height.len() >= 3 {
            if let (Ok(w), Ok(h)) = (width.parse(), height.parse()) { return Some((w, h)); }
        }
    }
    None
}

const NINTENDO_MEDIA: &[&str] = &["assets.nintendo.com"];

fn nintendo_image(raw: &str, kind: Kind, thumbnail: bool) -> Option<String> {
    let full = checked_url(raw, NINTENDO_MEDIA);
    if kind == Kind::Cover && !thumbnail {
        if let Some(url) = &full {
            return Some(url.as_str().replace("/f_auto/", "/f_jpg/"));
        }
    }
    let cloudinary = full.as_ref().and_then(|url| url.path().strip_prefix("/image/upload/"));
    let id = if let Some(path) = cloudinary {
        let mut parts = path.split('/');
        let first = parts.find(|segment| {
            !segment.is_empty() && !segment.split(',').all(|token| {
                let prefix = token.split_once('_').map(|(key, _)| key);
                matches!(prefix, Some("ar" | "b" | "c" | "dpr" | "e" | "f" | "fl" | "g" | "h" | "q" | "r" | "w" | "x" | "y" | "z"))
            })
        })?;
        std::iter::once(first).chain(parts).collect::<Vec<_>>().join("/")
    } else if let Some(url) = full {
        return Some(url.into());
    } else {
        raw.trim_start_matches('/').to_owned()
    };
    if id.is_empty() || id.len() > 250 || id.split('/').any(|part| part.is_empty() || part == "..")
        || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_/.".contains(&byte)) { return None; }
    let transform = if thumbnail { "f_jpg,q_auto/c_limit,w_540/" } else { "f_jpg/" };
    Some(format!("https://assets.nintendo.com/image/upload/{transform}{id}"))
}

fn nintendo_product<'a>(value: &'a Value, title: &str, depth: u8) -> Option<&'a Value> {
    if depth == 0 { return None; }
    if (value.get("productImageSquare").is_some() || value.get("productGallery").is_some() || value.get("productImage").is_some())
        && text(value, &["title", "name"]).is_some_and(|name| title_score(title, name) > 0) { return Some(value); }
    if let Some(object) = value.as_object() {
        return object.values().find_map(|node| nintendo_product(node, title, depth - 1));
    }
    value.as_array()?.iter().find_map(|node| nintendo_product(node, title, depth - 1))
}

fn nintendo_family(url: &str) -> Option<&str> {
    let path = url.split_once("/store/software/")?.1;
    let (hardware, tail) = path.split_once('/')?;
    let (product, _) = tail.split_once('/')?;
    (product.len() >= 10 && product.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| &path[..hardware.len() + product.len() + 1])
}

fn nintendo_choices(markup: &str, game: &ProviderGame, kind: Kind) -> Vec<ProviderChoice> {
    let mut found = Vec::new();
    let make = |raw: &str, screenshot: bool| {
        let url = nintendo_image(raw, kind, false)?;
        let thumb = if kind == Kind::Cover { None } else { nintendo_image(raw, kind, true) };
        candidate(&url, thumb.as_deref(), NINTENDO_MEDIA, None, None, game, screenshot, &game.title)
    };
    let image_source = |item: &Value| -> Option<String> {
        item.as_str().or_else(|| text(item, &["publicId", "url"])).map(str::to_owned)
    };
    if let Some(data) = markup.split("<script").filter_map(|fragment| fragment.split_once('>'))
        .find_map(|(tag, body)| {
            (attribute(tag, "id")? == "__NEXT_DATA__").then(|| serde_json::from_str::<Value>(body.split_once("</script>")?.0).ok()).flatten()
        }) {
        if let Some(product) = nintendo_product(&data, &game.title, 20) {
            if kind == Kind::Cover {
                let square = product.get("productImageSquare").or_else(|| product.get(r#"productImage({"shape":"square"})"#));
                found.extend(square.and_then(image_source).and_then(|url| make(&url, false)));
            } else {
                found.extend(product.get("productImage").and_then(image_source).and_then(|url| make(&url, false)));
                found.extend(rows(product.get("productGallery")).iter().filter_map(|image| {
                    let image_type = text(image, &["resourceType", "type"]);
                    if image_type.is_some_and(|kind| kind != "image") { return None; }
                    make(text(image, &["publicId", "url"])?, true)
                }));
            }
        }
    }
    let preview = property(markup, "property", "og:image");
    if let Some(url) = &preview { found.extend(make(url, false)); }
    let family = preview.as_deref().and_then(nintendo_family);
    let name = slug(&game.title);
    let mut used: HashSet<_> = found.iter().map(|item| item.url.clone()).collect();
    for (tag, _) in markup.split('<').filter_map(|fragment| fragment.split_once('>')) {
        if !(tag.starts_with("img ") || tag.starts_with("a ")) { continue; }
        let Some(raw) = attribute(tag, "href").or_else(|| attribute(tag, "src")) else { continue; };
        let raw = html_value(raw);
        if checked_url(&raw, NINTENDO_MEDIA).is_none() || raw.to_ascii_lowercase().contains("/video/") { continue; }
        if !slug(&raw).contains(&name) && !family.is_some_and(|key| nintendo_family(&raw) == Some(key)) { continue; }
        if kind == Kind::Cover && !raw.contains("ar_1:1") && !raw.contains("ar_1%3A1") && !raw.contains("1x1") { continue; }
        if let Some(item) = make(&raw, kind != Kind::Cover) {
            if used.insert(item.url.clone()) { found.push(item); }
        }
        if found.len() >= 20 { break; }
    }
    found
}

async fn nintendo(http: &Client, query: &str, selected: Option<&str>) -> Result<Vec<(ProviderGame, String)>, Failure> {
    let id = slug(query);
    let ids = if let Some(value) = selected {
        vec![provider_id(value).ok_or("Unknown artwork game")?.to_owned()]
    } else {
        let mut choices = vec![format!("{id}-switch"), format!("{id}-switch-2")];
        if id.ends_with("-switch") || id.ends_with("-switch-2") { choices.insert(0, id); }
        choices
    };
    let calls = ids.into_iter().map(|id| async move {
        let href = format!("https://www.nintendo.com/us/store/products/{id}/");
        let Some(markup) = page(http.get(&href)).await? else { return Ok(None); };
        let browser_title = property(&markup, "property", "og:title").or_else(|| {
            let title = markup.split_once("<title>")?.1.split_once("</title>")?.0;
            Some(html_value(title))
        });
        let name = browser_title.as_deref().map(|title| title.split_once(" for Nintendo").map_or(title, |(name, _)| name)).unwrap_or(query);
        if selected.is_none() && (browser_title.is_none() || title_score(query, name) == 0) { return Ok(None); }
        let release_year = ["releaseDate", "datePublished"].into_iter().find_map(|field| {
            let (_, rest) = markup.split_once(&format!("\"{field}\""))?;
            let raw = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?.split_once('"')?.0;
            release_year(&Value::String(raw.to_owned()))
        });
        let game = ProviderGame { platform: None, id, title: name.into(), release_year, page_url: Some(href) };
        Ok::<_, Failure>(Some((game, markup)))
    });
    let mut found = Vec::new();
    let mut error = None;
    let mut available = false;
    for result in futures::future::join_all(calls).await {
        match result {
            Ok(hit) => { available = true; found.extend(hit); }
            Err(err) => error = Some(err),
        }
    }
    if available { Ok(found) } else { Err(error.unwrap_or_else(|| UNAVAILABLE.into())) }
}

/// LaunchBox Games Database: one game of its search, as the artwork picker lists it.
fn launchbox_game(value: &Value) -> Option<ProviderGame> {
    let id = text(value, &["id"])?.to_owned();
    Some(ProviderGame {
        title: text(value, &["name"])?.into(), release_year: value.get("year").and_then(Value::as_i64).map(|year| year as i32),
        page_url: crate::emulation_metadata::picker_archive_id(&id).is_none().then(|| format!("https://gamesdb.launchbox-app.com/games/details/{id}")), id,
        platform: text(value, &["platform"]).map(str::to_owned),
    })
}

/// The gallery of one LaunchBox game: box fronts as covers, fan art backgrounds as heroes, clear logos.
async fn launchbox_choices(game: &ProviderGame, kind: Kind) -> Result<Vec<ProviderChoice>, String> {
    let field = match kind { Kind::Cover => "cover", Kind::Hero => "background", Kind::Logo => "logo", _ => return Ok(vec![]) };
    let mut gallery = crate::metadata_sources::launchbox_gallery(&game.id, field).await?;
    Ok(gallery.remove(field).unwrap_or_default().into_iter().filter_map(|image| {
        let (width, height) = image.size.unzip();
        candidate(&image.url, None, &["images.launchbox-app.com"], width, height, game, false, "LaunchBox")
    }).collect())
}

fn supports(provider: &str, kind: Kind) -> bool {
    match provider {
        "xbox" => kind != Kind::Logo,
        "playstation" => kind != Kind::Icon,
        "igdb" | "nintendo" => matches!(kind, Kind::Cover | Kind::Wide | Kind::Hero),
        "iidb" => true,
        "ign" => kind == Kind::Cover,
        "launchbox" => matches!(kind, Kind::Cover | Kind::Hero | Kind::Logo),
        _ => false,
    }
}

async fn game_rows(http: &Client, provider: &str, query: &str, selected: Option<&str>, language: &str,
    credentials: &Credentials) -> Result<Vec<(ProviderGame, Value)>, String> {
    let values = match provider {
        "xbox" => xbox(http, query, selected, language).await?,
        "playstation" => ps_search(http, query, language).await?,
        "ign" => ign_search(http, query).await?,
        "igdb" => igdb_playnite(http, query, selected).await?,
        "iidb" if selected.is_some() => {
            let id = numeric_id(selected.unwrap_or_default()).ok_or("Unknown artwork game")?;
            vec![json!({"id": id, "name": query})]
        }
        "iidb" => iidb_search(http, query, credentials, true).await?,
        "launchbox" if selected.is_some() => vec![json!({"id": selected.unwrap_or_default(), "name": query})],
        "launchbox" => crate::metadata_sources::launchbox_search(query).await?.into_iter()
            .map(|hit| json!({"id": hit.key, "name": hit.title, "year": hit.year, "platform": hit.details.get("platform")})).collect(),
        _ => return Err("Unknown artwork provider".into()),
    };
    Ok(values.into_iter().filter_map(|value| {
        let game = match provider {
            "xbox" => xbox_game(&value),
            "playstation" => ps_game(&value, language),
            "ign" => ign_game(&value),
            "igdb" => igdb_game(&value),
            "iidb" => iidb_game(&value),
            "launchbox" => launchbox_game(&value),
            _ => None,
        }?;
        Some((game, value))
    }).collect())
}

/// Candidate URLs for automatic recovery. The image itself is checked again by cover_cache.
async fn nintendo_catalog_art(http: &Client, title: &str, query: &str, variant: &str) -> Result<Option<String>, String> {
    let field = match variant {
        "square" => "image_url_sq_s",
        "hero" => "image_url_h16x9_s",
        _ => return Ok(None),
    };
    let terms = words(query);
    if terms.is_empty() { return Ok(None); }
    let result = fetch(http.get("https://search.nintendo-europe.com/en/select").query(&[
        ("q", terms.as_str()), ("fq", "type:GAME"), ("rows", "30"), ("wt", "json"),
        ("fl", "fs_id,title,image_url_sq_s,image_url_h16x9_s"),
    ])).await?;
    let docs = result.pointer("/response/docs").and_then(Value::as_array).ok_or(UNAVAILABLE)?;
    let selected = crate::art_match::unique(docs, |doc| {
        Some((crate::art_match::score(title, text(doc, &["title"])?), text(doc, &["fs_id"])?.to_owned()))
    });
    Ok(selected.and_then(|idx| text(&docs[idx], &[field]))
        .and_then(|raw| checked_url(raw, &["www.nintendo.com"]))
        .filter(|url| url.path().starts_with("/eu/media/")).map(|url| url.to_string()))
}

pub(crate) async fn batch_urls(http: &Client, state: &AppState, provider: &str, variant: &str, title: &str) -> Result<Vec<String>, String> {
    let kind = match variant { "square" | "vertical" => Kind::Cover, "logo" => Kind::Logo, "hero" | "curtain" => Kind::Hero, _ => return Ok(vec![]) };
    if !supports(provider, kind) { return Ok(vec![]); }
    let credentials = load_credentials(state, provider);
    if provider == "iidb" && ii_key(&credentials).is_err() { return Ok(vec![]); }
    let query = crate::art_match::search_title(input(title)?);
    let choices = if provider == "nintendo" {
        if variant == "vertical" { return Ok(vec![]); }
        let catalog = nintendo_catalog_art(http, title, &query, variant).await;
        if let Ok(Some(url)) = &catalog { return Ok(vec![url.clone()]); }
        let hits = match nintendo(http, &query, None).await {
            Ok(hits) => hits,
            // Nintendo US serves a generic HTTP 406 for unknown product slugs.
            // Only the independent, successful catalog lookup establishes no match.
            Err(reason) if reason.http == Some(406) && catalog.is_ok() => return Ok(vec![]),
            Err(reason) => return Err(reason.into()),
        };
        if hits.is_empty() { catalog?; }
        let Some(idx) = crate::art_match::unique(&hits, |(game,_)| Some((crate::art_match::score(title, &game.title),game.id.clone()))) else {return Ok(vec![])};
        nintendo_choices(&hits[idx].1, &hits[idx].0, kind)
    } else {
        let hits = game_rows(http, provider, &query, None, "en-US", &credentials).await?;
        let Some(idx) = crate::art_match::unique(&hits, |(game,_)| Some((crate::art_match::score(title, &game.title),game.id.clone()))) else {return Ok(vec![])};
        let (game,value) = &hits[idx];
        match provider {
            "xbox" if variant == "curtain" => {
                // TitledHeroArt and gallery images are not the clean background assets.
                let mut clean = value.clone();
                if let Some(images) = clean.pointer_mut("/LocalizedProperties/0/Images").and_then(Value::as_array_mut) {
                    images.retain(|image| text(image, &["ImagePurpose", "imagePurpose"]).is_some_and(|role| {
                        role.eq_ignore_ascii_case("SuperHeroArt") || role.eq_ignore_ascii_case("Hero")
                    }));
                }
                xbox_choices(&clean,game,kind)
            },
            "playstation" if variant == "curtain" => {
                let mut clean = value.clone();
                if let Some(images) = clean.get_mut("media").and_then(Value::as_array_mut) {
                    images.retain(|image| text(image, &["role"]).is_some_and(|role| role.eq_ignore_ascii_case("BACKGROUND")));
                }
                ps_choices(&clean,game,kind)
            },
            "xbox" => xbox_choices(value,game,kind),
            "playstation" => ps_choices(value,game,kind),
            "iidb" => iidb_choices(http,game,kind,&credentials).await?,
            "launchbox" => launchbox_choices(game,kind).await?,
            "igdb" => {
                let choices = igdb_choices(value,game,kind);
                if choices.is_empty() {
                    igdb_playnite(http,&query,Some(&game.id)).await?.first().map(|data| igdb_choices(data,game,kind)).unwrap_or_default()
                } else { choices }
            },
            _ => vec![],
        }
    };
    Ok(choices.into_iter().filter(|c| c.content_kind != "screenshot" && c.width.zip(c.height).is_none_or(|(w,h)| match variant {
        "square" => w == h, "vertical" => h > w, "hero" | "curtain" => w > h, _ => true,
    })).map(|c| c.url).take(if variant == "curtain" { 12 } else { 6 }).collect())
}

pub(crate) fn iidb_batch_available(state: &AppState) -> bool {
    ii_key(&load_credentials(state, "iidb")).is_ok()
}

const SECRET_FIELDS: [(&str, &str); 3] = [
    ("iidb", "key"), ("igdb", "clientId"), ("igdb", "accessToken"),
];

fn load_credentials(state: &AppState, provider: &str) -> Credentials {
    let user = state.user.lock().unwrap();
    let read = |field| user.accounts.artwork_secrets.get(&format!("{provider}:{field}"))
        .and_then(|value| secret::open_sealed(value));
    Credentials { key: read("key"), client_id: read("clientId"), access_token: read("accessToken") }
}

#[tauri::command]
pub(crate) fn artwork_provider_keys(state: tauri::State<'_, AppState>) -> Vec<String> {
    let user = state.user.lock().unwrap();
    SECRET_FIELDS.iter().filter_map(|(provider, field)| {
        let entry = format!("{provider}:{field}");
        user.accounts.artwork_secrets.get(&entry).and_then(|value| secret::open_sealed(value)).map(|_| entry)
    }).collect()
}

#[tauri::command]
pub(crate) async fn set_artwork_provider_key(
    state: tauri::State<'_, AppState>, provider: String, field: String, value: String,
) -> Result<(), String> {
    if !SECRET_FIELDS.contains(&(provider.as_str(), field.as_str())) {
        return Err("Unknown artwork credential".into());
    }
    let value = value.trim();
    if value.len() > 512 || value.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err("Invalid artwork credential".into());
    }
    if provider == "iidb" && !value.is_empty() {
        // The access response contains account data. Only its status is needed.
        iidb_response(http()?.get(format!("{IIDB}/me/access")).header("X-API-Key", value)).await?;
    }
    let sealed = if value.is_empty() { None } else {
        Some(secret::seal(value).ok_or("Could not protect the artwork credential")?)
    };
    let entry = format!("{provider}:{field}");
    let mut user = state.user.lock().unwrap();
    let previous = user.accounts.artwork_secrets.remove(&entry);
    if let Some(sealed) = sealed {
        user.accounts.artwork_secrets.insert(entry.clone(), sealed);
    }
    if let Err(error) = state.save_user_checked(&user) {
        user.accounts.artwork_secrets.remove(&entry);
        if let Some(previous) = previous {
            user.accounts.artwork_secrets.insert(entry, previous);
        }
        return Err(error);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn artwork_provider_games(state: tauri::State<'_, AppState>,
    provider: String, query: String, language: Option<String>, platform: Option<String>) -> Result<Vec<ProviderGame>, String> {
    let query = input(&query)?;
    let http = http()?;
    let language = store_language(language.as_deref().unwrap_or("en"));
    if provider == "steamgriddb" {
        let key = state.user.lock().unwrap().settings.steamgriddb_key.clone();
        if key.trim().is_empty() { return Err("Set a SteamGridDB API key first".into()); }
        let request = crate::art::sgdb_search_request(&http, &format!("Bearer {}", key.trim()), query)
            .ok_or("Could not reach SteamGridDB")?;
        let hits = crate::art::sgdb_checked_data(request).await?;
        return Ok(hits.iter().filter_map(|hit| {
            let id = hit.get("id")?.as_u64()?.to_string();
            Some(ProviderGame { platform: None, id, title: text(hit, &["name"])?.into(), release_year: game_year(hit), page_url: None })
        }).take(20).collect());
    }
    let credentials = load_credentials(&state, &provider);
    if provider == "nintendo" {
        return Ok(nintendo(&http, query, None).await?.into_iter().map(|(game, _)| game).collect());
    }
    let hits = game_rows(&http, &provider, query, None, language, &credentials).await?;
    let ids = selection(&hits, query, None, |(game, _)| Some(game.id.clone()), |(game, _)| Some(game.title.as_str()));
    let mut seen = HashSet::new();
    // Andrea, 11 Dec: LaunchBox shows every game it finds (it answers with about fifty at most); the others keep 12.
    let limit = if provider == "launchbox" { usize::MAX } else { 12 };
    let console = platform.as_deref().filter(|id| crate::emulation_catalog::console_by_id(id).is_some());
    Ok(ids.into_iter().map(|index| &hits[index].0).filter(|game|
        (provider != "launchbox" || console.is_none_or(|id| same_console(game.platform.as_deref(), id)))
            && seen.insert(game.id.clone())).take(limit).cloned().collect())
}

#[tauri::command]
pub(crate) async fn artwork_provider_choices(state: tauri::State<'_, AppState>, provider: String,
    kind: String, query: String, product_id: Option<String>, language: Option<String>, cursor: Option<String>,
    platform: Option<String>) -> Result<ProviderPage, String> {
    let query = input(&query)?;
    let square = kind == "square_cover";
    let kind = Kind::parse(if square { "cover" } else { &kind })?;
    if !supports(&provider, kind) { return Err("Artwork type unavailable from this provider".into()); }
    let http = http()?;
    let language = store_language(language.as_deref().unwrap_or("en"));
    let cursor = cursor.as_deref().map(|cursor| {
        if cursor.len() > 4096 || !matches!(provider.as_str(), "iidb" | "igdb") { return Err("Invalid value"); }
        serde_json::from_str::<GalleryCursor>(cursor).map_err(|_| "Invalid value")
    }).transpose()?;
    let chosen = cursor.as_ref().map(|cursor| cursor.id.as_str()).or(product_id.as_deref()).filter(|id| !id.is_empty());
    let credentials = load_credentials(&state, &provider);
    let mut continuation = None;
    let mut set_continuation = |game: &ProviderGame, groups: BTreeMap<String, String>| -> Result<(), String> {
        if !groups.is_empty() {
            continuation = Some(serde_json::to_string(&GalleryCursor { id: game.id.clone(), groups }).map_err(|_| UNAVAILABLE)?);
        }
        Ok(())
    };
    let active_groups = cursor.as_ref().map(|cursor| &cursor.groups);
    let found = if provider == "nintendo" {
        nintendo(&http, query, chosen).await?.iter().flat_map(|(game, markup)| nintendo_choices(markup, game, kind)).collect()
    } else {
        let hits = game_rows(&http, &provider, query, chosen, language, &credentials).await?;
        let mut selected = selection(&hits, query, chosen, |(game, _)| Some(game.id.clone()), |(game, _)| Some(game.title.as_str()));
        // Andrea, 10 Dec (E75): LaunchBox lists one entry per platform. For an emulated game the edition of
        // its own console comes first; the first title match was often the Windows one, with tall boxes only.
        if chosen.is_none() {
            if let Some(console) = platform.as_deref().filter(|id| !id.is_empty()) {
                if provider == "launchbox" && crate::emulation_catalog::console_by_id(console).is_some() {
                    selected.retain(|index| same_console(hits[*index].0.platform.as_deref(), console));
                } else {
                    selected.sort_by_key(|index| !same_console(hits[*index].0.platform.as_deref(), console));
                }
            }
        }
        let Some(index) = selected.first() else { return Ok(ProviderPage { options: vec![], next: None }); };
        let (game, value) = &hits[*index];
        match provider.as_str() {
            "xbox" => xbox_choices(value, game, kind),
            "playstation" => ps_choices(value, game, kind),
            "igdb" => {
                let gallery = if matches!(kind, Kind::Wide | Kind::Hero) {
                    igdb_gallery(&http, game, &credentials, active_groups).await
                } else { Ok(None) };
                if matches!(gallery, Err(_)) && cursor.is_some() { gallery.as_ref().map_err(Clone::clone)?; }
                if let Ok(Some((picks, groups))) = gallery {
                    set_continuation(game, groups)?;
                    return Ok(ProviderPage { options: finish(&http, picks, kind).await, next: continuation });
                }
                let mut media = igdb_choices(value, game, kind);
                if square { media.retain(|asset| matches_square(asset) != Some(false)); }
                if chosen.is_none() && media.is_empty() {
                    let mut last_error = None;
                    let mut reached_details = false;
                    for index in selected.into_iter().take(4) {
                        let (candidate, _) = &hits[index];
                        if crate::metadata_sources::same_title(&candidate.title) != crate::metadata_sources::same_title(&game.title) {
                            continue;
                        }
                        match igdb_playnite(&http, query, Some(&candidate.id)).await {
                            Ok(details) => {
                                reached_details = true;
                                if let Some(details) = details.first() {
                                    media = igdb_choices(details, candidate, kind);
                                    if square { media.retain(|asset| matches_square(asset) != Some(false)); }
                                }
                                if !media.is_empty() { break; }
                            }
                            Err(error) => last_error = Some(error),
                        }
                    }
                    if !reached_details {
                        if let Some(error) = last_error { return Err(error); }
                    }
                }
                media
            }
            "iidb" => {
                let (picks, groups) = iidb_gallery(&http, game, kind, &credentials, square, active_groups).await?;
                set_continuation(game, groups)?;
                picks
            },
            "ign" => ign_choices(value, game),
            "launchbox" => launchbox_choices(game, kind).await?,
            _ => vec![],
        }
    };
    let mut choices = finish(&http, found, kind).await;
    if square {
        choices.retain(|asset| matches_square(asset) == Some(true));
    }
    Ok(ProviderPage { options: choices, next: continuation })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn launchbox_probes_share_successes_and_retry_after_an_outage() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/cover.png", listener.local_addr().unwrap());
        let requests = Arc::new(AtomicUsize::new(0));
        let observed = requests.clone();
        let server = tokio::spawn(async move {
            let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x02\x58\0\0\x03\x84";
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = BufReader::new(&mut stream);
                let mut line = String::new();
                while request.read_line(&mut line).await.unwrap() > 0 && line != "\r\n" {
                    line.clear();
                }
                if observed.fetch_add(1, Ordering::Relaxed) < 2 {
                    stream.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                } else {
                    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 24\r\nConnection: close\r\n\r\n").await.unwrap();
                    stream.write_all(png).await.unwrap();
                }
            }
        });
        let client = Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        assert_eq!(launchbox_image_dimensions(&client, &address).await, None);
        let expected = Some((600, 900, "image/png"));
        let (first, duplicate) = tokio::join!(
            launchbox_image_dimensions(&client, &address),
            launchbox_image_dimensions(&client, &address),
        );
        assert_eq!((first, duplicate), (expected, expected));
        assert_eq!(launchbox_image_dimensions(&client, &address).await, expected);
        assert_eq!(requests.load(Ordering::Relaxed), 3);
        server.abort();
    }

    #[tokio::test]
    #[ignore = "uses the live public IGN games and image services"]
    async fn live_square_art_recovers_three_reported_unavailable_titles() {
        let http = http().unwrap();
        for (name, dimension) in [("RiME: Windows Edition", 1024), ("Descenders Next (Game Preview)", 1024),
            ("The Witcher 3: Wild Hunt — Remastered", 2160)] {
            let (bytes, _) = ign_square_cover(&http, name).await.unwrap().expect(name);
            let (width, height, _) = image_size(&bytes).expect(name);
            assert_eq!((width, height), (dimension, dimension), "{name}");
        }
    }

    #[test]
    fn launchbox_edition_of_the_games_console_is_recognised() {
        // Andrea, 10 Dec (E75): Indiana Jones and the Infernal Machine is on LaunchBox for Windows and N64.
        assert!(same_console(Some("Nintendo 64"), "n64"));
        assert!(!same_console(Some("Windows"), "n64"));
        assert!(!same_console(None, "n64"));
        assert!(same_console(Some("Sony Playstation"), "ps1"));
    }

    #[test]
    fn release_year_belongs_to_each_provider_result() {
        assert_eq!(game_year(&json!({"release_date": 1378314000})), Some(2013));
        assert_eq!(game_year(&json!({"release_date": 659145600})), Some(1990));
        let original = iidb_game(&json!({"parent_id": 21, "name": "Castle of Illusion", "initial_release_year": 1990})).unwrap();
        let remake = iidb_game(&json!({"parent_id": 73, "name": "Castle of Illusion", "initial_release_year": 2013})).unwrap();
        assert_ne!(original.id, remake.id);
        assert_eq!((original.release_year, remake.release_year), (Some(1990), Some(2013)));
        assert_eq!(game_year(&json!({"release_date": 0, "created_at":"2026-08-12"})), None);
        assert_eq!(game_year(&json!({"MarketProperties":[{"OriginalReleaseDate":"2016-04-05T00:00:00Z"}]})), Some(2016));
        let ign = ign_game(&json!({"id":"game-uuid","name":"Castle","objectRegions":[{"releases":[{"date":"2014-03-20"}]},{"releases":[{"date":"2013-09-03"}]}]})).unwrap();
        assert_eq!(ign.release_year, Some(2013));
    }

    #[tokio::test]
    async fn iidb_connection_checks_status_without_exposing_account_data() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (status, expected) in [(200, None), (401, Some("iiDB API key invalid")), (429, Some("iiDB request limit reached"))] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/api/v1/me/access", listener.local_addr().unwrap());
            let answer = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") && request.len() < 8192 {
                    request.push(stream.read_u8().await.unwrap());
                }
                let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
                assert!(request.starts_with("get /api/v1/me/access http/1.1\r\n"));
                assert!(request.contains("\r\nx-api-key: fixture\r\n"));
                stream.write_all(format!("HTTP/1.1 {status} Response\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
            });
            let result = iidb_response(http().unwrap().get(url).header("X-API-Key", "fixture")).await;
            assert_eq!(result.err().as_deref(), expected);
            answer.await.unwrap();
        }
    }

    #[test]
    fn parses_iidb_soundbites_and_uses_only_provider_audio_urls() {
        let game = ProviderGame { platform: None, release_year: None, id: "123".into(), title: "Game".into(), page_url: None };
        let example = json!({
            "id": 42, "type": "soundbite", "display_name": "Clip", "duration_ms": 6500,
            "url": "https://assets.iisu.network/clip.wav", "preview_url": "https://example.com/clip.wav"
        });
        let clip = iidb_soundbite(&example, &game).unwrap();
        assert_eq!(clip.id, "42");
        assert_eq!(clip.title, "Clip");
        assert_eq!(clip.game_title, "Game");
        assert_eq!(clip.duration_ms, Some(6500));
        assert_eq!(clip.preview_url, clip.url);
        assert!(iidb_soundbite(&json!({"type":"hero","url":"https://assets.iisu.network/clip.wav"}), &game).is_none());
        assert!(iidb_soundbite(&json!({"type":"soundbite","url":"https://example.com/clip.wav"}), &game).is_none());
    }

    #[test]
    fn ign_bulk_cover_requires_an_unambiguous_exact_game_with_a_trusted_image() {
        let row = |id, title, url| json!({
            "id": id, "metadata": {"names": {"name": title}}, "primaryImage": {"url": url},
        });
        let cdn = "https://assets-prd.ignimgs.com/balatro.jpg";
        let hits = [row("other", "Balatro 2", cdn), row("game", "Balatro", cdn)];
        assert_eq!(ign_exact_cover(&hits, "BALATRO™", None).unwrap().product_id.as_deref(), Some("game"));
        assert!(ign_exact_cover(&hits[..1], "Balatro", None).is_none());
        assert!(ign_exact_cover(&[hits[1].clone(), row("duplicate", "Balatro", cdn)], "Balatro", None).is_none());
        assert!(ign_exact_cover(&[row("game", "Balatro", "https://ignimgs.com.example/balatro.jpg")], "Balatro", None).is_none());
    }

    #[test]
    fn selects_exact_games_and_never_substitutes_an_explicit_missing_id() {
        let rows = [("sequel", "DOOM II"), ("base", "Doom")];
        let pick = |selected| selection(&rows, "Doom", selected, |(id, _)| Some(id.to_string()), |(_, title)| Some(*title));
        assert_eq!(pick(None), vec![1, 0]);
        assert_eq!(pick(Some("sequel")), vec![0]);
        assert!(pick(Some("unknown")).is_empty());
        assert_eq!(title_score("Fable III", "Fable Anniversary"), 0);
    }

    #[test]
    fn validates_hosts_and_recovers_provider_formats() {
        assert!(checked_url("//store-images.s-microsoft.com/path", &["store-images.s-microsoft.com"]).is_some());
        assert!(checked_url("https://assets.iisu.network.bad.example/image.png", &["assets.iisu.network"]).is_none());
        assert!(checked_url("https://user@assets.iisu.network/sample.png", &["assets.iisu.network"]).is_none());
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.resize(24, 0);
        png[16..20].copy_from_slice(&3840_u32.to_be_bytes());
        png[20..24].copy_from_slice(&1240_u32.to_be_bytes());
        assert_eq!(image_size(&png), Some((3840, 1240, "image/png")));
        assert!(Kind::Hero.accepts(3840, 1240));
        assert!(!Kind::Cover.accepts(3840, 1240));
    }

    #[test]
    fn extracts_catalog_content_and_samples_for_the_actual_kind() {
        let xbox = json!({"ProductId":"9NXFX68ZNKK0","LocalizedProperties":[{"ProductTitle":"Doom","Images":[
          {"ImagePurpose":"Poster","Uri":"//store-images.s-microsoft.com/poster","Width":600,"Height":900},
          {"ImagePurpose":"Screenshot","Uri":"//store-images.s-microsoft.com/shot","Width":1920,"Height":1080}
        ]}]});
        let game = xbox_game(&xbox).unwrap();
        assert_eq!(xbox_choices(&xbox, &game, Kind::Cover)[0].width, Some(600));
        assert_eq!(xbox_choices(&xbox, &game, Kind::Hero)[0].content_kind, "screenshot");
        let nintendo = ProviderGame { platform: None, release_year: None, id: "celeste-switch".into(), title: "Celeste".into(), page_url: None };
        let html = r#"<script type="application/json" id="__NEXT_DATA__">{"props":{"title":"Celeste","productGallery":[{"publicId":"gaming/celeste/intro","resourceType":"image"}],"productImageSquare":"gaming/celeste/cover"}}</script>"#;
        assert_eq!(nintendo_choices(html, &nintendo, Kind::Hero)[0].content_kind, "screenshot");
        assert_eq!(nintendo_choices(html, &nintendo, Kind::Cover)[0].content_kind, "artwork");
        let public = r#"<meta property="og:image" content="https://assets.nintendo.com/image/upload/store/software/switch/70010000006442/cover.jpg">
          <a href="https://assets.nintendo.com/image/upload/store/software/switch/70010000006442/scene.jpg">
          <a href="https://assets.nintendo.com/image/upload/store/software/switch/70010000009999/unrelated.jpg">"#;
        let pics = nintendo_choices(public, &nintendo, Kind::Hero);
        assert_eq!(pics.len(), 2);
        assert!(pics[1].url.ends_with("/scene.jpg"));
        let igdb = json!({"id":1,"name":"Doom","cover":{"image_id":"x1","width":600,"height":900},
          "screenshots":[{"image_id":"x2","width":1920,"height":1080}]});
        let game = igdb_game(&igdb).unwrap();
        assert!(igdb_choices(&igdb, &game, Kind::Cover)[0].url.ends_with("/x1.jpg"));
        assert_eq!(igdb_choices(&igdb, &game, Kind::Hero)[0].content_kind, "screenshot");
    }
}
