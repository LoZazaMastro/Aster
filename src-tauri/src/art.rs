//! Online lookups: artwork for non-Steam games and store details for the game page.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use futures::stream::{self, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};

use crate::failure::{Code, Failure};
use crate::library::steam_cdn_art;
use crate::model::{now, Art};
use crate::store::{GameAssociation, ResolvedArt};

#[path = "sgdb_response_cache.rs"]
mod sgdb_response_cache;
use sgdb_response_cache::{read as sgdb_read, Error as SgdbReadError};

pub struct Lookup {
    pub id: String,
    pub source: String,
    pub source_id: String,
    pub name: String,
    /// Other names the same game may go by: for a game added from the PC, its exe's product name
    /// and its cleaned file and folder names (local_metadata.rs). Tried in order after `name`.
    pub aliases: Vec<String>,
}

pub fn client() -> reqwest::Client {
    static CLIENT: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("Aster/0.1 (game launcher)")
        .build()
        .unwrap_or_default());
    CLIENT.clone()
}

pub async fn resolve(games: Vec<Lookup>, sgdb_key: String) -> HashMap<String, ResolvedArt> {
    let http = client();
    stream::iter(games)
        .map(|g| {
            let http = http.clone();
            let key = sgdb_key.clone();
            async move {
                let mut art = Art::default();
                let names: Vec<String> = std::iter::once(g.name.clone()).chain(g.aliases.iter().cloned()).take(4).collect();
                if !key.is_empty() {
                    for name in &names {
                        let lookup = Lookup { name: name.clone(), aliases: Vec::new(), id: g.id.clone(), source: g.source.clone(), source_id: g.source_id.clone() };
                        if let Some(a) = steamgriddb(&http, &key, &lookup).await {
                            art.extend(&a);
                            break;
                        }
                    }
                }
                if g.source == "gog" {
                    if let Some(a) = gog(&http, &g.source_id).await {
                        // Andrea, 21 Dec: GOG's portrait is 342×482, not 600×900. It comes after the
                        // 600×900 grids, and is the cover only when there is none.
                        art.extend(&a);
                    }
                }
                let mut steam_app_id = None;
                for name in &names {
                    steam_app_id = steam_search(&http, name).await;
                    if steam_app_id.is_some() { break; }
                }
                if let Some(appid) = steam_app_id {
                    art.extend(&steam_cdn_art(appid));
                }
                (g.id, ResolvedArt { art, steam_app_id, at: now(), aliases: !g.aliases.is_empty(), ..Default::default() })
            }
        })
        .buffer_unordered(6)
        .collect()
        .await
}

/// Lowercase alphanumerics only, so "DOOM Eternal™" and "Doom Eternal" compare equal.
fn normalize(name: &str) -> String {
    name.to_lowercase()
        .replace('&', " and ")
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

pub async fn get_json(req: reqwest::RequestBuilder) -> Option<Value> {
    let res = req.send().await.ok()?;
    if !res.status().is_success() {
        return None;
    }
    res.json().await.ok()
}

pub(crate) async fn steam_apps(http: &reqwest::Client, name: &str) -> Option<Vec<(String, u32)>> {
    let req = http
        .get("https://store.steampowered.com/api/storesearch/")
        .query(&[("term", name), ("l", "english"), ("cc", "US")]);
    let v = get_json(req).await?;
    let items = v.get("items")?.as_array()?;
    Some(
        items
            .iter()
            .filter(|i| i.get("type").and_then(Value::as_str) == Some("app"))
            .filter_map(|i| Some((i.get("name")?.as_str()?.to_string(), u32::try_from(i.get("id")?.as_u64()?).ok()?)))
            .collect(),
    )
}

pub async fn search_associations(query: &str) -> Result<Vec<GameAssociation>, String> {
    let query = query.trim();
    if !(2..=120).contains(&query.chars().count()) || query.chars().any(char::is_control) {
        return Ok(Vec::new());
    }
    let http = client();
    let candidates = steam_apps(&http, query).await.ok_or("Couldn't reach the game catalog")?;
    let mut seen = HashSet::new();
    let candidates: Vec<_> = candidates.into_iter()
        .filter_map(|(title, id)| GameAssociation::steam(id, title, None).checked().ok())
        .filter(|item| seen.insert(item.id))
        .take(24)
        .collect();
    Ok(stream::iter(candidates.into_iter().enumerate())
        .map(|(position, mut item)| {
            let http = http.clone();
            async move {
                if position < 8 {
                    item.year = catalog_release_year(&http, item.id).await;
                }
                item
            }
        })
        .buffered(4)
        .collect().await)
}

pub(crate) async fn catalog_release_year(http: &reqwest::Client, id: u32) -> Option<u16> {
    let id = id.to_string();
    let page = get_json(http.get("https://store.steampowered.com/api/appdetails")
        .query(&[("appids", id.as_str()), ("filters", "release_date"), ("l", "english")])
        .timeout(Duration::from_millis(900))).await?;
    let date = page.get(&id)?.get("data")?.get("release_date")?.get("date")?.as_str()?;
    date.split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| part.len() == 4)
        .filter_map(|part| part.parse::<u16>().ok())
        .find(|year| (1970..=2100).contains(year))
}

pub async fn steam_search(http: &reqwest::Client, name: &str) -> Option<u32> {
    steam_match(http, name).await.map(|(id, _)| id)
}

/// Like `steam_search`, with the matched app's own title.
pub async fn steam_match(http: &reqwest::Client, name: &str) -> Option<(u32, String)> {
    let candidates = steam_apps(http, name).await?;
    let index = crate::art_match::unique(&candidates, |(title,id)| Some((crate::art_match::score(name,title),*id)))?;
    let (title, id) = candidates.into_iter().nth(index)?;
    Some((id, title))
}

/// Words a store title can end on without naming a different game.
const EDITION_WORDS: &[&str] =
    &["standard", "deluxe", "ultimate", "gold", "complete", "definitive", "goty", "game", "of", "the", "year", "crossgen", "edition", "bundle", "for", "windows", "pc", "launcher", "elite", ""];

/// A store title without its edition: "Avowed Standard Edition" is plain "Avowed" on Steam.
fn base_title(name: &str) -> String {
    let mut words: Vec<&str> = name.split_whitespace().collect();
    while words.len() > 1 && EDITION_WORDS.contains(&normalize(words[words.len() - 1]).as_str()) {
        words.pop();
    }
    words.join(" ")
}

/// Logos for a game Aster only knows by name, for its page before it's installed. Exact names
/// only, unlike the library's lookups: a sequel would otherwise wear the first game's logo. Steam
/// has no logo at its usual address for many newer games, so each is checked before it's offered.
pub async fn find_logo(name: &str, sgdb_key: &str) -> Vec<String> {
    let http = client();
    let title = base_title(name);
    let (community, steam) = futures::join!(sgdb_logos(&http, sgdb_key, &title), steam_logo(&http, &title));
    community.into_iter().chain(steam).collect()
}

/// The Steam app with exactly this name, edition aside. For showing things as this game's own,
/// where the first game's would be wrong for a sequel.
pub async fn steam_exact(http: &reqwest::Client, name: &str) -> Option<u32> {
    let title = base_title(name);
    let apps = steam_apps(http, &title).await?;
    apps.iter().find(|(n, _)| normalize(n) == normalize(&title)).map(|&(_, id)| id)
}

// An activity is a title, never a library entry or a URL supplied by a contact.
fn activity_title(raw: &str) -> Option<&str> {
    let title = raw.trim();
    (!raw.chars().any(char::is_control) && title.chars().count() <= 120
        && title.chars().any(char::is_alphanumeric) && !title.contains("://")
        && !title.contains(['\\', '@']) && !title.starts_with('/')).then_some(title)
}

fn activity_heroes(urls: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    urls.into_iter().filter(|raw| {
        if raw.len() > 2048 || raw.chars().any(char::is_control) { return false; }
        let Ok(url) = reqwest::Url::parse(raw) else { return false; };
        crate::curtain_background::provider_url(&url) && seen.insert(url)
    }).take(3).collect()
}

#[path = "discord_scenes.rs"]
mod discord_scenes;

/// Only a game title leaves this command. No write to the library or artwork selection.
#[tauri::command]
pub(crate) async fn discord_game_art(state: tauri::State<'_, crate::AppState>, title: String) -> Result<Vec<String>, String> {
    let Some(title) = activity_title(&title) else { return Ok(Vec::new()); };
    Ok(discord_scenes::lookup(title, &state).await)
}

#[derive(Clone, Copy)]
enum SceneProvider { Grid, Steam, Xbox }

async fn activity_sources(state: &crate::AppState, title: &str, provider: SceneProvider) -> Vec<String> {
    let budget = Duration::from_secs(5);
    if matches!(provider, SceneProvider::Steam) {
        let http = client();
        return match tokio::time::timeout(budget, steam_exact(&http, title)).await {
            // The store's wide capsule stands in where a game has no library background.
            Ok(Some(appid)) => activity_heroes(steam_cdn_art(appid).hero.into_iter().take(1)
                .chain([format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{appid}/capsule_616x353.jpg")])
                .chain(steam_cdn_art(appid).hero.into_iter().skip(1))),
            _ => Vec::new(),
        };
    }
    if matches!(provider, SceneProvider::Xbox) {
        let http = client();
        let fallback = crate::artwork_providers::batch_urls(&http, state, "xbox", "curtain", title);
        return match tokio::time::timeout(budget, fallback).await {
            Ok(Ok(urls)) => activity_heroes(urls),
            _ => Vec::new(),
        };
    }
    let key = state.user.lock().unwrap().settings.steamgriddb_key.trim().to_owned();
    if !key.is_empty() {
        let request = exact_missing_art_choices(&key, "hero", None, None, title);
        if let Ok(Ok(items)) = tokio::time::timeout(budget, request).await {
            let urls = activity_heroes(items.into_iter()
                .filter(|item| !item.animated && !item.sensitive_motion
                    && item.width.zip(item.height).is_none_or(|(w, h)| w > h))
                // The card is a few hundred pixels wide: the provider's reduced copy, not the 4K original.
                .map(|item| if item.thumb.is_empty() { item.url } else { item.thumb }));
            if !urls.is_empty() { return urls; }
        }
    }
    Vec::new()
}

async fn steam_logo(http: &reqwest::Client, title: &str) -> Option<String> {
    let appid = steam_exact(http, title).await?;
    let url = steam_cdn_art(appid).logo.into_iter().next()?;
    http.head(&url).send().await.ok()?.status().is_success().then_some(url)
}

async fn sgdb_logos(http: &reqwest::Client, key: &str, title: &str) -> Vec<String> {
    if key.is_empty() {
        return Vec::new();
    }
    let auth = format!("Bearer {key}");
    let list = sgdb_search(http, &auth, title).await.unwrap_or_default();
    let Some(gid) = list.iter().find(|g| g.get("name").and_then(Value::as_str).is_some_and(|n| normalize(n) == normalize(title))).and_then(|g| g.get("id")?.as_u64()) else {
        return Vec::new();
    };
    let response = sgdb_read(http.get(format!("{SGDB}/logos/game/{gid}"))
        .query(&[("types", "static")]).header("Authorization", &auth)).await.ok();
    let items = response.as_ref().and_then(|value| value.get("data")).and_then(Value::as_array);
    english_logo_items(items.map_or(&[][..], Vec::as_slice)).into_iter()
        .filter_map(|item| item.get("url")?.as_str().map(str::to_owned)).take(2).collect()
}

async fn gog(http: &reqwest::Client, id: &str) -> Option<Art> {
    let v = gog_product(http, id).await.ok()??;
    let links = v.get("_links")?;
    let href = |k: &str| links.get(k).and_then(|l| l.get("href")).and_then(Value::as_str).map(String::from);
    Some(Art {
        cover: href("boxArtImage").map(|box_art| {
            let vertical = gog_vertical_cover(&box_art);
            if vertical == box_art { vec![box_art] } else { vec![vertical, box_art] }
        }).unwrap_or_default(),
        hero: [href("galaxyBackgroundImage"), href("backgroundImage")].into_iter().flatten().collect(),
        logo: href("logo").into_iter().collect(),
        icon: href("iconSquare").into_iter().collect(),
        ..Art::default()
    })
}

async fn gog_product(http: &reqwest::Client, id: &str) -> Result<Option<Value>, String> {
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok(None);
    }
    let response = http.get(format!("https://api.gog.com/v2/games/{id}")).query(&[("locale", "en-US")])
        .send().await.map_err(|_| "Could not reach GOG")?;
    if response.status() == reqwest::StatusCode::NOT_FOUND { return Ok(None); }
    let product = response.error_for_status().map_err(|_| "Could not reach GOG")?
        .json().await.map_err(|_| "Could not read the GOG product")?;
    Ok(Some(product))
}

#[tauri::command]
pub(crate) async fn gog_portrait(product_id: String) -> Result<Option<String>, String> {
    let artwork = gog_product(&client(), &product_id).await?;
    let Some(link) = artwork.as_ref().and_then(|value| value.pointer("/_links/boxArtImage/href").and_then(Value::as_str)) else {
        return Ok(None);
    };
    let Ok(url) = reqwest::Url::parse(link) else { return Ok(None); };
    let approved = url.scheme() == "https" && url.port().is_none() && url.username().is_empty()
        && url.password().is_none() && url.query().is_none() && url.fragment().is_none()
        && matches!(url.host_str(), Some("images.gog-statics.com" | "images-1.gog-statics.com"
            | "images-2.gog-statics.com" | "images-3.gog-statics.com" | "images-4.gog-statics.com"));
    // Keep the original in the portrait cache. The UI can request the Galaxy
    // variant without losing an existing offline copy or changing cache keys.
    Ok(approved.then(|| url.into()))
}

/// Older GOG products can return a 171×241 box. Try Galaxy's 342×482
/// variant first, with the original next in the list if the variant is absent.
fn gog_vertical_cover(href: &str) -> String {
    let Some((base, name)) = href.rsplit_once('/') else { return href.to_owned() };
    let Some((hash, ext)) = name.split_once('.') else { return href.to_owned() };
    let plain = (32..=64).contains(&hash.len()) && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
    if matches!(base, "https://images.gog-statics.com" | "https://images-1.gog-statics.com"
        | "https://images-2.gog-statics.com" | "https://images-3.gog-statics.com" | "https://images-4.gog-statics.com")
        && plain && ext.eq_ignore_ascii_case("jpg") {
        format!("{base}/{hash}_glx_vertical_cover.{ext}")
    } else {
        href.to_owned()
    }
}

const SGDB: &str = "https://www.steamgriddb.com/api/v2";

/// The SteamGridDB game for a name. `loose` settles for the top result when no name matches,
/// which is fine when the player looks at what comes back, not for picking art unseen.
async fn sgdb_game(http: &reqwest::Client, auth: &str, name: &str, loose: bool) -> Option<u64> {
    let list = sgdb_search(http, auth, name).await?;
    exact_sgdb_id(&list, name).or_else(|| if loose { list.first()?.get("id")?.as_u64() } else { None })
}

pub(crate) fn sgdb_search_request(http: &reqwest::Client, auth: &str, name: &str) -> Option<reqwest::RequestBuilder> {
    let mut search = reqwest::Url::parse(&format!("{SGDB}/search/autocomplete")).ok()?;
    search.path_segments_mut().ok()?.push(name);
    Some(http.get(search).header("Authorization", auth))
}

async fn sgdb_search(http: &reqwest::Client, auth: &str, name: &str) -> Option<Vec<Value>> {
    sgdb_checked_data(sgdb_search_request(http, auth, name)?).await.ok()
}

pub(crate) const SGDB_KEY_REJECTED: &str = "SteamGridDB rejected the API key";
const SGDB_REJECTED: Failure = Failure::fixed(Code::SgdbKeyRejected, SGDB_KEY_REJECTED);
const SGDB_LIMITED: Failure = Failure::fixed(Code::SgdbRateLimited, "SteamGridDB request limit reached");
pub(crate) const SGDB_UNREACHABLE: Failure = Failure::fixed(Code::SgdbUnreachable, "Could not reach SteamGridDB");

/// A rejected key or the request limit: further SteamGridDB reads in the same pass would fail the same way.
pub(crate) fn sgdb_stops_for_now(error: &Failure) -> bool {
    error.is(Code::SgdbKeyRejected) || error.is(Code::SgdbRateLimited)
}

/// Retry idempotent artwork reads once on a brief transport or service outage.
pub(crate) async fn send_art_read(request: reqwest::RequestBuilder) -> Result<reqwest::Response, reqwest::Error> {
    let retry = request.try_clone();
    let result = request.send().await;
    let Some(retry) = retry else { return result; };
    let delay = match &result {
        Err(error) if error.is_connect() || error.is_timeout() => Duration::from_millis(300),
        Ok(response) if matches!(response.status().as_u16(), 429 | 502 | 503 | 504) => {
            match response.headers().get("retry-after") {
                Some(value) => match value.to_str().ok().and_then(|s| s.parse::<u64>().ok()).filter(|n| *n <= 2) {
                    Some(seconds) => Duration::from_secs(seconds), None => return result,
                },
                None if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS => return result,
                None => Duration::from_millis(450),
            }
        }
        _ => return result,
    };
    drop(result);
    tokio::time::sleep(delay).await;
    retry.send().await
}

pub(crate) async fn sgdb_checked_data(request: reqwest::RequestBuilder) -> Result<Vec<Value>, Failure> {
    use reqwest::StatusCode as Status;
    match sgdb_read(request).await {
        Ok(response) => response.get("data").and_then(Value::as_array).cloned()
            .ok_or(Failure::fixed(Code::SgdbInvalidResponse, "Invalid SteamGridDB response")),
        Err(SgdbReadError::Status(Status::UNAUTHORIZED | Status::FORBIDDEN)) => Err(SGDB_REJECTED),
        Err(SgdbReadError::Status(Status::TOO_MANY_REQUESTS)) => Err(SGDB_LIMITED),
        Err(SgdbReadError::Status(Status::NOT_FOUND)) => Ok(Vec::new()),
        Err(_) => Err(SGDB_UNREACHABLE),
    }
}

pub(crate) fn logo_language_is_english(language: &str) -> bool {
    let language = language.trim();
    language.eq_ignore_ascii_case("english") || language.split(['-', '_']).next()
        .is_some_and(|code| code.eq_ignore_ascii_case("en") || code.eq_ignore_ascii_case("eng"))
}

fn english_logo_items(items: &[Value]) -> Vec<&Value> {
    let mut ranked = items.iter().filter_map(|item| {
        let mut languages = item.get("language").and_then(Value::as_str).into_iter()
            .chain(item.get("languages").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str))
            .filter(|language| !language.trim().is_empty()).peekable();
        let rank = if languages.peek().is_none() { 1 } else if languages.any(logo_language_is_english) { 0 } else { return None; };
        Some((rank, item))
    }).collect::<Vec<_>>();
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked.into_iter().map(|(_, item)| item).collect()
}

fn sgdb_urls(v: Option<Value>) -> Vec<String> {
    v.and_then(|v| v.get("data").cloned())
        .and_then(|d| d.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|i| i.get("url").and_then(Value::as_str).map(String::from))
        .take(2)
        .collect()
}

/// SGDB indexes several launchers by their native product IDs. GOG in particular
/// associates GOTY and localized store names directly with their correct game.
pub(crate) fn sgdb_store_path(source: &str, id: &str) -> Option<String> {
    let platform = match source {
        "steam" | "gog" if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => source,
        "ubisoft" if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => "uplay",
        "epic" if !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) => "egs",
        _ => return None,
    };
    Some(format!("{platform}/{id}"))
}

async fn steamgriddb(http: &reqwest::Client, key: &str, game: &Lookup) -> Option<Art> {
    let auth = format!("Bearer {key}");
    let store_id = if let Some(path) = sgdb_store_path(&game.source, &game.source_id) {
        sgdb_read(http.get(format!("{SGDB}/games/{path}")).header("Authorization", &auth)).await.ok()
            .and_then(|row| row.pointer("/data/id")?.as_u64())
    } else { None };
    let gid = match store_id {
        Some(gid) => gid,
        None => sgdb_game(http, &auth, &game.name, false).await?,
    };

    let (grids, heroes, logos) = futures::join!(
        sgdb_read(http.get(format!("{SGDB}/grids/game/{gid}")).query(&[("dimensions", "600x900"), ("types", "static")]).header("Authorization", &auth)),
        sgdb_read(http.get(format!("{SGDB}/heroes/game/{gid}")).query(&[("types", "static")]).header("Authorization", &auth)),
        sgdb_read(http.get(format!("{SGDB}/logos/game/{gid}")).query(&[("types", "static")]).header("Authorization", &auth)),
    );
    Some(Art { cover: sgdb_urls(grids.ok()), hero: sgdb_urls(heroes.ok()), logo: sgdb_urls(logos.ok()), ..Art::default() })
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub url: String,
    pub thumb: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<ArtworkAuthor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub animated: bool,
    #[serde(rename = "sensitiveMotion", skip_serializing_if = "std::ops::Not::not")]
    pub sensitive_motion: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArtworkAuthor {
    pub name: String,
}

#[derive(Default, serde::Deserialize)]
pub struct ChoiceFilters {
    dimensions: Option<String>,
    #[serde(default)]
    sizes: Vec<String>,
    mime: Option<String>,
    #[serde(default)]
    mimes: Vec<String>,
    style: Option<String>,
    #[serde(default)]
    styles: Vec<String>,
    #[serde(rename = "type")]
    animation: Option<String>,
    #[serde(default)]
    tags: ChoiceTags,
    aspect: Option<String>,
    minimum: Option<u32>,
    #[serde(skip)]
    emulation_square: bool,
}

#[derive(Default, serde::Deserialize)]
struct ChoiceTags {
    #[serde(default)]
    nsfw: bool,
    #[serde(default)]
    humor: bool,
    #[serde(default)]
    epilepsy: bool,
    untagged: Option<bool>,
}

fn artwork_filter_values(values: &[String], legacy: Option<&str>, valid: impl Fn(&str) -> bool) -> Option<String> {
    let values = values.iter().map(String::as_str).take(24).filter(|value| valid(value)).collect::<Vec<_>>();
    if !values.is_empty() {
        return Some(values.join(","));
    }
    legacy.filter(|value| valid(value)).map(str::to_owned)
}

fn sgdb_icon_size(value: &str) -> Option<&str> {
    let size = match value.split_once('x') {
        Some((width, height)) if width == height => width,
        Some(_) => return None,
        None => value,
    };
    matches!(size, "32" | "64" | "96" | "128" | "192" | "256" | "512" | "1024").then_some(size)
}

fn artwork_choice_matches(item: &Value, kind: &str, filters: &ChoiceFilters) -> bool {
    if filters.aspect.is_none() && filters.minimum.is_none() {
        return true;
    }
    let Some(width) = item.get("width").and_then(Value::as_u64).filter(|value| *value > 0) else { return false; };
    let Some(height) = item.get("height").and_then(Value::as_u64).filter(|value| *value > 0) else { return false; };
    let aspect = width as f64 / height as f64;
    let shape = if aspect < 0.91 { "portrait" } else if aspect > 1.1 { "landscape" } else { "square" };
    let measure = match kind {
        "cover" | "square_cover" => height,
        "icon" => width.min(height),
        _ => width,
    };
    filters.aspect.as_deref().is_none_or(|value| value == shape) && filters.minimum.is_none_or(|minimum| measure >= u64::from(minimum))
}

/// SteamGridDB's images of one kind for a game, best rated first, for the player to pick from.
pub async fn choices(key: &str, kind: &str, store_path: Option<String>, steam_app_id: Option<u32>, name: &str, filters: &ChoiceFilters, selected: Option<u64>, cursor: Option<&str>) -> Result<ChoicePage, String> {
    choices_with_matching(key, kind, store_path, steam_app_id, name, filters, false, selected, cursor).await.map_err(String::from)
}

pub(crate) async fn exact_missing_art_choices(
    key: &str, kind: &str, store_path: Option<String>, steam_app_id: Option<u32>, name: &str,
) -> Result<Vec<Choice>, Failure> {
    choices_with_matching(key, kind, store_path, steam_app_id, name, &ChoiceFilters::default(), true, None, None).await.map(|page| page.options)
}

pub(crate) async fn store_grid_choices(
    key: &str, store_path: Option<String>, steam_app_id: Option<u32>, name: &str,
) -> Result<Vec<Choice>, Failure> {
    let filters = ChoiceFilters { dimensions: Some("600x900".into()), ..ChoiceFilters::default() };
    choices_with_matching(key, "cover", store_path, steam_app_id, name, &filters, true, None, None).await.map(|page| page.options)
}

pub(crate) async fn emulation_art_choices(key: &str, kind: &str, title: &str, console: &str) -> Result<Vec<Choice>, Failure> {
    let Some(id) = emulation_art_game(key, title, console).await? else { return Ok(Vec::new()); };
    let filters = ChoiceFilters { emulation_square: kind == "square_cover", ..ChoiceFilters::default() };
    choices_with_matching(key, kind, None, None, title, &filters, true, Some(id), None).await.map(|page| page.options)
}

pub(crate) async fn emulation_hero_choices(key: &str, id: u64, high_resolution: bool) -> Result<Vec<Choice>, Failure> {
    let filters = ChoiceFilters { dimensions: high_resolution.then(|| "3840x1240".to_owned()), ..ChoiceFilters::default() };
    choices_with_matching(key, "hero", None, None, "", &filters, true, Some(id), None).await.map(|page| page.options)
}

pub(crate) async fn emulation_art_game(key: &str, title: &str, console: &str) -> Result<Option<u64>, Failure> {
    if let Some(id) = emulation_art_game_named(key, title, console).await? { return Ok(Some(id)); }
    // Request 153: catalogs name games with their subtitle («Alpha Protocol: The Espionage RPG») where
    // SteamGridDB often has only the main title. Only when the full title finds nothing.
    match main_title(title) {
        Some(main) => emulation_art_game_named(key, main, console).await,
        None => Ok(None),
    }
}

/// The title before its subtitle, when there is one and it keeps at least two words or six letters.
fn main_title(title: &str) -> Option<&str> {
    let cut = [": ", " - ", " – "].iter().filter_map(|separator| title.find(separator)).min()?;
    let main = title[..cut].trim();
    (main.split_whitespace().count() >= 2 || main.chars().filter(|c| c.is_alphanumeric()).count() >= 6).then_some(main)
}

async fn emulation_art_game_named(key: &str, title: &str, console: &str) -> Result<Option<u64>, Failure> {
    let http = client();
    let auth = format!("Bearer {key}");
    let Some(request) = sgdb_search_request(&http, &auth, title) else { return Ok(None); };
    let candidates = sgdb_checked_data(request).await?;
    let mut explicit = Vec::new();
    // SteamGridDB rarely says which consoles a game came out on. Where it says nothing for any of the
    // candidates, the title decides, as it does when the art is picked by hand.
    let mut named = Vec::new();
    let mut told = false;
    for candidate in candidates.iter().filter(|value| {
        value.get("name").and_then(Value::as_str).is_some_and(|name| crate::art_match::score(title, name) >= 2)
    }).take(8) {
        let Some(id) = candidate.get("id").and_then(Value::as_u64) else { continue; };
        use reqwest::StatusCode as Status;
        let data = match sgdb_read(http.get(format!("{SGDB}/games/id/{id}")).header("Authorization", &auth)).await {
            Ok(data) => data,
            Err(SgdbReadError::Status(Status::TOO_MANY_REQUESTS)) => return Err(SGDB_LIMITED),
            Err(SgdbReadError::Status(Status::UNAUTHORIZED | Status::FORBIDDEN)) => return Err(SGDB_REJECTED),
            Err(SgdbReadError::Status(_)) => continue,
            Err(SgdbReadError::InvalidJson) => return Err(Failure::fixed(Code::SgdbInvalidResponse, "Could not read the SteamGridDB game")),
            Err(SgdbReadError::Transport) => return Err(SGDB_UNREACHABLE),
        };
        told |= data.get("data").and_then(|data| data.get("platforms")).and_then(Value::as_array).is_some_and(|platforms| !platforms.is_empty());
        if sgdb_console(data.get("data"), console) { explicit.push(candidate.clone()); }
        named.push(candidate.clone());
    }
    Ok(emulation_sgdb_id(told, &explicit, &named, title))
}

/// Request 153. SteamGridDB's platforms are mostly stores (steam, gog, egs), so a game that also came out
/// on PC (Alpha Protocol) lists platforms without its console. That used to discard every candidate and leave
/// the scan with no square cover while the picker, which goes by the title, found it at once. The game listed
/// for the console still wins; failing that, the one game whose name matches the title unambiguously.
fn emulation_sgdb_id(told: bool, explicit: &[Value], named: &[Value], title: &str) -> Option<u64> {
    if !told { return best_named_sgdb_id(named, title); }
    exact_sgdb_id(explicit, title).or_else(|| exact_sgdb_id(named, title))
}

fn sgdb_console(data: Option<&Value>, console: &str) -> bool {
    data.and_then(|data| data.get("platforms")).and_then(Value::as_array).is_some_and(|platforms| {
        platforms.iter().any(|platform| {
            platform.as_str().or_else(|| platform.get("name").and_then(Value::as_str))
                .and_then(crate::emulation_metadata::exact_console) == Some(console)
        })
    })
}

/// The candidate whose name is closest to the title; between equals, the one SteamGridDB lists first.
fn best_named_sgdb_id(items: &[Value], name: &str) -> Option<u64> {
    let mut best: Option<(u8, u64)> = None;
    for item in items {
        let (Some(found), Some(id)) = (item.get("name").and_then(Value::as_str), item.get("id").and_then(Value::as_u64)) else { continue; };
        let score = crate::art_match::score(name, found);
        if score >= 2 && best.is_none_or(|(top, _)| score > top) { best = Some((score, id)); }
    }
    best.map(|(_, id)| id)
}

fn exact_sgdb_id(items: &[Value], name: &str) -> Option<u64> {
    let index = crate::art_match::unique(items, |item| {
        Some((crate::art_match::score(name, item.get("name")?.as_str()?), item.get("id")?.as_u64()?))
    })?;
    items[index].get("id")?.as_u64()
}

/// An unmapped GOG edition may use its original game's SGDB entry. Require the
/// store's original release date as well as the full base name. This separates
/// e.g. Tomb Raider (2013) from the identically named 1996 release.
fn gog_edition_base(name: &str) -> Option<String> {
    let title = crate::art_match::search_title(name);
    [" game of the year edition", " goty edition", " goty", " complete edition", " gold edition", " definitive edition"]
        .iter().find_map(|suffix| title.strip_suffix(suffix).filter(|s| !s.is_empty()).map(str::to_owned))
}

fn dated_edition_id(rows: &[Value], base: &str, release: i64) -> Option<u64> {
    let index = crate::art_match::unique(rows, |item| {
        let date = item.get("release_date")?.as_i64()?;
        if date.abs_diff(release) > 86_400 { return None; }
        let score = crate::art_match::score(base, item.get("name")?.as_str()?);
        (score >= 2).then_some((score, item.get("id")?.as_u64()?))
    })?;
    rows[index].get("id")?.as_u64()
}

async fn sgdb_gog_edition(http: &reqwest::Client, auth: &str, store_path: Option<&str>, name: &str) -> Result<Option<u64>, Failure> {
    let Some(id) = store_path.and_then(|s| s.strip_prefix("gog/")) else { return Ok(None); };
    let Some(base) = gog_edition_base(name) else { return Ok(None); };
    let response = send_art_read(http.get(format!("https://api.gog.com/v2/games/{id}")).query(&[("locale", "en-US")]))
        .await.map_err(|_| "Could not reach GOG")?;
    if response.status() == reqwest::StatusCode::NOT_FOUND { return Ok(None); }
    let product: Value = response.error_for_status().map_err(|_| "Could not reach GOG")?
        .json().await.map_err(|_| "Could not reach GOG")?;
    let Some(release) = product.pointer("/_embedded/product/globalReleaseDate").and_then(Value::as_str)
        .and_then(|date| date.get(..19)).and_then(crate::accounts::parse_iso) else { return Ok(None); };
    let request = sgdb_search_request(http, auth, &base).ok_or(SGDB_UNREACHABLE)?;
    Ok(dated_edition_id(&sgdb_checked_data(request).await?, &base, release))
}
pub(crate) struct ChoicePage {
    pub(crate) options: Vec<Choice>,
    pub(crate) next: Option<String>,
    pub(crate) fingerprint: Option<String>,
}

fn empty_choice_page() -> ChoicePage {
    ChoicePage { options: Vec::new(), next: None, fingerprint: None }
}

async fn choices_with_matching(key: &str, kind: &str, store_path: Option<String>, steam_app_id: Option<u32>, name: &str, filters: &ChoiceFilters, exact: bool, selected: Option<u64>, cursor: Option<&str>) -> Result<ChoicePage, Failure> {
    let (path, dimensions) = match kind {
        "cover" if exact => ("grids", Some("600x900,342x482,660x930")),
        "cover" => ("grids", None),
        "square_cover" if exact && !filters.emulation_square => ("grids", Some("512x512,1024x1024")),
        "square_cover" => ("grids", None),
        "hero" => ("heroes", None),
        "logo" => ("logos", None),
        "icon" => ("icons", None),
        other => return Err(format!("Unknown kind of art: {other}").into()),
    };
    let http = client();
    let auth = format!("Bearer {key}");
    let dimensions = if kind == "icon" {
        artwork_filter_values(&filters.sizes, filters.dimensions.as_deref(), |value| sgdb_icon_size(value).is_some())
            .map(|sizes| sizes.split(',').filter_map(sgdb_icon_size).collect::<Vec<_>>().join(","))
    } else {
        artwork_filter_values(&filters.sizes, filters.dimensions.as_deref(), |value| {
            value.split_once('x').is_some_and(|(w, h)| [w, h].into_iter().all(|side| {
                side.parse::<u32>().is_ok_and(|pixels| (8..=10000).contains(&pixels))
            }))
        }).or_else(|| dimensions.map(str::to_owned))
    };
    let animation = match filters.animation.as_deref() {
        Some("both") if !exact => "static,animated",
        Some("animated") if !exact => "animated",
        _ => "static",
    };
    let style = artwork_filter_values(&filters.styles, filters.style.as_deref(), |value| matches!(value,
        "alternate" | "white_logo" | "no_logo" | "blurred" | "material" | "official" | "white" | "black" | "custom"));
    let mime = artwork_filter_values(&filters.mimes, filters.mime.as_deref(), |value| matches!(value,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/vnd.microsoft.icon"));
    let include = |enabled| if enabled && !exact { "any" } else { "false" };
    let only_tags = !exact && filters.tags.untagged == Some(false);
    let tags = [("nsfw", filters.tags.nsfw), ("humor", filters.tags.humor), ("epilepsy", filters.tags.epilepsy)];
    let one_of = tags.iter().filter_map(|(key, enabled)| enabled.then_some(*key)).collect::<Vec<_>>().join(",");
    if only_tags && one_of.is_empty() { return Ok(empty_choice_page()); }
    let list = |game: String, page: u32| {
        let mut req = http
            .get(format!("{SGDB}/{path}/{game}"))
            .query(&[("types", animation), ("nsfw", include(filters.tags.nsfw)),
                ("humor", include(filters.tags.humor)), ("epilepsy", include(filters.tags.epilepsy))])
            .header("Authorization", &auth);
        if let Some(d) = dimensions.as_deref() { req = req.query(&[("dimensions", d)]); }
        if let Some(d) = style.as_deref() { req = req.query(&[("styles", d)]); }
        if let Some(d) = mime.as_deref() { req = req.query(&[("mimes", d)]); }
        if only_tags { req = req.query(&[("oneoftag", &one_of)]); }
        async move {
            if !exact || filters.emulation_square { req = req.query(&[("page", page)]); }
            sgdb_checked_data(req).await
        }
    };
    let valid_shape = |item: &Value| match kind {
        "cover" if exact => verified_portrait_dimensions(item),
        "square_cover" if filters.emulation_square => square_dimensions(item, 8..=8192),
        "square_cover" => verified_square_dimensions(item),
        _ => true,
    };
    let mut found = Vec::new();
    let steam = steam_app_id.map(|id| format!("steam/{id}"));
    let mut paths = Vec::new();
    if let Some(id) = selected {
        paths.push(format!("game/{id}"));
    } else {
        paths.extend(store_path.clone());
        if let Some(path) = steam {
            if !paths.contains(&path) { paths.push(path); }
        }
    }
    let mut matched_path = None;
    let mut page = 0;
    if let Some(cursor) = cursor {
        let (route, offset) = cursor.rsplit_once('|').ok_or("Invalid value")?;
        page = offset.parse::<u32>().ok().filter(|page| *page > 0).ok_or("Invalid value")?;
        let game_id = route.strip_prefix("game/").and_then(|value| value.parse::<u64>().ok()).filter(|value| *value > 0);
        if !paths.iter().any(|path| path == route) && !(selected.is_none() && game_id.is_some()) {
            return Err("Invalid value".into());
        }
        found = list(route.to_owned(), page).await?;
        matched_path = Some(route.to_owned());
    } else {
        'routes: for path in paths {
            let mut first_url = None;
            let page_limit = if filters.emulation_square { 4 } else { 1 };
            for offset in 0..page_limit {
                found = list(path.clone(), offset).await?;
                if found.is_empty() { break; }
                let current = found.first().and_then(|item| item.get("url")).and_then(Value::as_str).map(str::to_owned);
                if exact { found.retain(valid_shape); }
                if !found.is_empty() { matched_path = Some(path); break 'routes; }
                if current.is_some() && current == first_url { break; }
                first_url = current;
            }
        }
    }
    if cursor.is_none() && selected.is_none() && found.is_empty() {
        let gid = if exact {
            let request = sgdb_search_request(&http, &auth, name).ok_or(SGDB_UNREACHABLE)?;
            let mut games = sgdb_checked_data(request).await?;
            let cleaned = crate::art_match::search_title(name);
            if exact_sgdb_id(&games, name).is_none() && normalize(&cleaned) != normalize(name) {
                let request = sgdb_search_request(&http, &auth, &cleaned).ok_or(SGDB_UNREACHABLE)?;
                games.extend(sgdb_checked_data(request).await?);
            }
            match exact_sgdb_id(&games, name) {
                Some(gid) => gid,
                None => match sgdb_gog_edition(&http, &auth, store_path.as_deref(), name).await? {
                    Some(gid) => gid,
                    None => return Ok(empty_choice_page()),
                },
            }
        } else {
            let request = sgdb_search_request(&http, &auth, name).ok_or(SGDB_UNREACHABLE)?;
            let games = sgdb_checked_data(request).await?;
            exact_sgdb_id(&games, name).or_else(|| games.first()?.get("id")?.as_u64())
                .ok_or("SteamGridDB found no game for this title")?
        };
        let route = format!("game/{gid}");
        found = list(route.clone(), page).await?;
        matched_path = Some(route);
    }
    let next = if !exact && !found.is_empty() {
        matched_path.zip(page.checked_add(1)).map(|(route, page)| format!("{route}|{page}"))
    } else { None };
    let fingerprint = next.as_ref().map(|_| {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        for item in &found { item.get("url").and_then(Value::as_str).hash(&mut hash); }
        format!("{:x}", hash.finish())
    });
    let items = if exact && kind == "logo" { english_logo_items(&found) } else { found.iter().collect() };
    let options = items.into_iter().filter(|item| valid_shape(item) && (exact || artwork_choice_matches(item, kind, filters)))
        .filter_map(|i| {
            let url = i.get("url")?.as_str()?.to_string();
            let thumb = i.get("thumb").and_then(Value::as_str).map(String::from).unwrap_or_else(|| url.clone());
            let dimension = |key| i.get(key).and_then(Value::as_u64).and_then(|value| u32::try_from(value).ok()).filter(|value| *value > 0);
            let mime = i.get("mime").and_then(Value::as_str).map(str::to_owned);
            let clean_text = |value: &Value| value.as_str().map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned);
            let author = i.get("author").and_then(|author| author.get("name")).and_then(clean_text)
                .map(|name| ArtworkAuthor { name });
            let notes = i.get("notes").and_then(clean_text);
            let animated = i.get("animated").and_then(Value::as_bool).unwrap_or_else(|| animation == "animated"
                || i.get("type").and_then(Value::as_str) == Some("animated") || mime.as_deref() == Some("image/gif"));
            let sensitive_motion = i.get("epilepsy").and_then(Value::as_bool).unwrap_or(false)
                || i.get("nsfw").and_then(Value::as_bool).unwrap_or(false);
            Some(Choice { url, thumb, mime, width: dimension("width"), height: dimension("height"), author, notes, animated, sensitive_motion })
        }).collect();
    Ok(ChoicePage { options, next, fingerprint })
}

fn verified_portrait_dimensions(item: &Value) -> bool {
    match (item.get("width").and_then(Value::as_u64), item.get("height").and_then(Value::as_u64)) {
        (Some(width), Some(height)) => width >= 64 && height > width && height <= 4096 && height <= 2 * width,
        _ => false,
    }
}

fn verified_square_dimensions(item: &Value) -> bool {
    square_dimensions(item, 64..=4096)
}

fn square_dimensions(item: &Value, size: std::ops::RangeInclusive<u64>) -> bool {
    match (item.get("width").and_then(Value::as_u64), item.get("height").and_then(Value::as_u64)) {
        (Some(width), Some(height)) => width == height && size.contains(&width),
        _ => false,
    }
}

/// The game's main trailer as a DASH manifest: Steam serves trailers only as DASH or HLS.
/// Steam's trailers for the page's media rail, in the shape the catalog's come in.
fn videos(d: &Value) -> Vec<Value> {
    d.get("movies").and_then(Value::as_array).into_iter().flatten()
        .filter_map(|m| Some(json!({ "url": steam_movie_url(m)?, "thumb": m.get("thumbnail"), "title": m.get("name"), "source": "steam" })))
        .take(6)
        .collect()
}

fn steam_movie_url(movie: &Value) -> Option<&str> {
    [movie.get("dash_h264").and_then(Value::as_str), movie.get("dash_av1").and_then(Value::as_str), movie.pointer("/mp4/max").and_then(Value::as_str),
        movie.pointer("/webm/max").and_then(Value::as_str), movie.pointer("/mp4/480").and_then(Value::as_str),
        movie.pointer("/webm/480").and_then(Value::as_str)]
        .into_iter().flatten().find(|url| reqwest::Url::parse(url).is_ok_and(|url| {
            let host = url.host_str().unwrap_or_default();
            url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
                && (host.ends_with(".steamstatic.com") || host.ends_with(".steamcontent.com"))
        }))
}

/// What Steam says about how a game plays, in the requested language: single player, co-op,
/// controller support and the like, without its storefront extras.
fn features(d: &Value) -> Vec<Value> {
    const WANTED: &[u64] = &[2, 1, 38, 9, 39, 24, 27, 28, 18, 23, 22];
    let list = d.get("categories").and_then(Value::as_array).cloned().unwrap_or_default();
    WANTED
        .iter()
        .filter_map(|id| {
            let found = list.iter().find(|c| c.get("id").and_then(Value::as_u64) == Some(*id))?;
            // Steam Achievements: Aster calls them just «Achievements» (translated by the page).
            if *id == 22 { return Some(json!("Achievements")); }
            found.get("description").cloned()
        })
        .collect()
}

fn trailer(d: &Value) -> Option<String> {
    let movies = d.get("movies")?.as_array()?;
    let playable = || movies.iter().filter_map(|movie| Some((movie, steam_movie_url(movie)?)));
    playable().find(|(movie, _)| movie.get("highlight").and_then(Value::as_bool) == Some(true))
        .or_else(|| playable().next()).map(|(_, url)| url.to_owned())
}

pub(crate) fn store_description<'a>(fields: impl IntoIterator<Item = Option<&'a str>>) -> Option<String> {
    fields.into_iter().flatten().find_map(|value| {
        let value = value.trim();
        if value.is_empty() { return None; }
        let markup = value.as_bytes().windows(2).any(|pair| pair[0] == b'<' &&
            (pair[1].is_ascii_alphabetic() || pair[1] == b'!' || pair[1] == b'/'));
        let text = if markup {
            let document = dom_query::Document::from(value);
            document.select("script,style,noscript,iframe").remove();
            document.formatted_text().to_string()
        } else if value.contains('&') {
            value.lines().map(|line| dom_query::Document::from(line).text().to_string())
                .collect::<Vec<_>>().join("\n")
        } else { value.to_owned() };
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    })
}

#[cfg(test)]
mod description_tests {
    use super::store_description;

    #[test]
    fn full_text_keeps_paragraphs_and_decodes_entities_before_short_fallback() {
        let html = "<p>One &amp; two</p><script>hidden()</script><p>Final paragraph</p>";
        let text = store_description([Some(html), Some("short")]).unwrap();
        assert!(text.starts_with("One & two") && text.ends_with("Final paragraph"));
        assert!(text.contains('\n') && !text.contains("hidden"));
        assert_eq!(store_description([Some("<img src='none'>"), Some("Short")]).as_deref(), Some("Short"));
        assert_eq!(store_description([Some("One &amp; two\nFinal")]).as_deref(), Some("One & two\nFinal"));
    }
}

/// The share of positive Steam reviews (0–100), from the store's review summary.
pub fn review_score(reviews: &Value) -> Option<u8> {
    let summary = reviews.get("query_summary")?;
    let total = summary.get("total_reviews")?.as_u64().filter(|n| *n > 0)?;
    let positive = summary.get("total_positive")?.as_u64()?.min(total);
    Some(((positive * 100 + total / 2) / total) as u8)
}

fn family_rating_for_store_game(game: &Value) -> bool {
    if game.get("type").and_then(Value::as_str) != Some("game") { return false; }
    let ratings = &game["ratings"];
    let pegi = ratings.pointer("/pegi/rating").and_then(Value::as_str).map(str::trim).filter(|rating| !rating.is_empty());
    let esrb = ratings.pointer("/esrb/rating").and_then(Value::as_str).map(|rating| rating.trim().to_ascii_lowercase())
        .filter(|rating| !rating.is_empty());
    if pegi.is_none() && esrb.is_none() || pegi.is_some_and(|rating| rating != "3") ||
        esrb.as_deref().is_some_and(|rating| !matches!(rating, "e" | "everyone" | "ec" | "early childhood")) { return false; }
    if game.pointer("/content_descriptors/ids").and_then(Value::as_array).is_some_and(|ids| !ids.is_empty()) { return false; }
    ["pegi", "esrb"].into_iter().all(|agency| {
        let label = &ratings[agency];
        let descriptors = ["descriptors", "description", "content_descriptors"].into_iter()
            .filter_map(|field| label.get(field)).map(Value::to_string).collect::<Vec<_>>().join(" ").to_lowercase();
        !["viol", "gewalt", "насили", "blood", "blut", "sang", "кров", "gore"].iter().any(|term| descriptors.contains(term))
    })
}

/// Description, genres, screenshots and the trailer from the Steam store.
pub async fn steam_details(appid: u32, language: &str) -> Option<Value> {
    steam_details_progressive(appid, language, None).await
}

pub async fn steam_details_progressive(appid: u32, language: &str, progress: Option<&crate::local_metadata::Progress>) -> Option<Value> {
    let req = client()
        .get("https://store.steampowered.com/api/appdetails")
        .query(&[("appids", appid.to_string()), ("l", language.to_string())]);
    let reviews = client()
        .get(format!("https://store.steampowered.com/appreviews/{appid}"))
        .query(&[("json", "1"), ("language", "all"), ("purchase_type", "all"), ("num_per_page", "0"), ("filter", "summary")]);
    let page = async {
        let response = get_json(req).await.ok_or(())?;
        let page = steam_details_page(appid, language, &response).ok_or(())?;
        if let Some(progress) = progress { progress(&page); }
        Ok::<_, ()>(page)
    };
    let score = async { Ok::<_, ()>(get_json(reviews).await.as_ref().and_then(review_score)) };
    let (mut page, score) = futures::try_join!(page, score).ok()?;
    page["userScore"] = score.into();
    Some(page)
}

fn steam_details_page(appid: u32, language: &str, response: &Value) -> Option<Value> {
    let d = response.get(appid.to_string())?.get("data")?;
    if d.as_object().is_none_or(|fields| fields.is_empty()) { return None; }
    let list = |key: &str, field: &str| -> Vec<Value> {
        d.get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.get(field).cloned()).collect())
            .unwrap_or_default()
    };
    let page = json!({
        "steamCatalogType": d.get("type"),
        "steamCatalogTitle": d.get("name"),
        "steamVideoVersion": 2,
        "familySafe": family_rating_for_store_game(d),
        "description": store_description(["detailed_description", "about_the_game", "short_description"].map(|key| d.get(key).and_then(Value::as_str))),
        "descriptionVersion": 2,
        "genres": list("genres", "description"),
        "developers": d.get("developers"),
        "publishers": d.get("publishers"),
        "releaseDate": d.get("release_date").and_then(|r| r.get("date")),
        "metacritic": d.get("metacritic").and_then(|m| m.get("score")),
        "screenshots": list("screenshots", "path_full").into_iter().take(10).collect::<Vec<_>>(),
        "background": d.get("background_raw"),
        "trailer": trailer(d),
        "videos": videos(d),
        "features": features(d),
        "language": language,
    });
    (!crate::local_metadata::is_blank(&page)).then_some(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gog_box_art_takes_the_sharper_galaxy_vertical_cover() {
        let hash = "e7f0f2a2a6d5c49e8a5a9fd0b6d7a7ad1b3b7c8a3b8b0f0c5d9c4f6b1a2e3d4c";
        assert_eq!(gog_vertical_cover(&format!("https://images.gog-statics.com/{hash}.jpg")),
            format!("https://images.gog-statics.com/{hash}_glx_vertical_cover.jpg"));
        assert_eq!(gog_vertical_cover(&format!("https://images-3.gog-statics.com/{hash}.jpg")),
            format!("https://images-3.gog-statics.com/{hash}_glx_vertical_cover.jpg"));
        for unchanged in [
            format!("https://images.gog-statics.com/{hash}_glx_vertical_cover.jpg"),
            format!("https://images.gog-statics.com/{hash}_392.jpg"),
            format!("https://images.gog-statics.com/{hash}.png"),
            format!("https://images.gog-statics.com.evil.test/{hash}.jpg"),
            format!("https://example.test/other.gog-statics.com/{hash}.jpg"),
            format!("http://images.gog-statics.com/{hash}.jpg"),
            format!("https://images-5.gog-statics.com/{hash}.jpg"),
            "https://images.gog-statics.com/not-a-hash.jpg".to_owned(),
            "https://cdn.steamgriddb.com/grid/abc.jpg".to_owned(),
        ] {
            assert_eq!(gog_vertical_cover(&unchanged), unchanged);
        }
    }

    #[test]
    fn activity_lookup_takes_a_title_and_returns_only_trusted_backgrounds() {
        assert_eq!(activity_title("  Forza Horizon 6™ "), Some("Forza Horizon 6™"));
        assert_eq!(activity_title("大神 絶景版"), Some("大神 絶景版"));
        for bad in ["", " ", "\nTest", "https://example.com", r"C:\title", "/game", "@someone", &"x".repeat(121)] {
            assert_eq!(activity_title(bad), None);
        }
        let heroes = activity_heroes([
            "file:///image.png", "http://cdn.steamgriddb.com/a", "https://cdn.steamgriddb.com.fake.org/a",
            "https://user@cdn.steamgriddb.com/a", "https://cdn.steamgriddb.com:81/a",
            "https://cdn.steamgriddb.com/hero/alpha.png", "https://cdn.steamgriddb.com/hero/alpha.png",
            "https://cdn.cloudflare.steamstatic.com/steam/apps/1/library_hero.jpg",
            "https://store-images.s-microsoft.com/image/a", "https://cdn.steamgriddb.com/hero/extra.png",
        ].map(str::to_owned));
        assert_eq!(heroes, [
            "https://cdn.steamgriddb.com/hero/alpha.png",
            "https://cdn.cloudflare.steamstatic.com/steam/apps/1/library_hero.jpg",
            "https://store-images.s-microsoft.com/image/a",
        ]);
    }

    #[test]
    fn emulated_art_keeps_a_pc_release_listed_only_on_stores() {
        let alpha = json!({"id": 7, "name": "Alpha Protocol"});
        let other = json!({"id": 9, "name": "Alpha Protocol 2"});
        // SteamGridDB lists platforms, none of them the console: the one game with the title still counts.
        assert_eq!(emulation_sgdb_id(true, &[], &[alpha.clone(), other.clone()], "Alpha Protocol"), Some(7));
        // The game listed for the console wins.
        assert_eq!(emulation_sgdb_id(true, &[other.clone()], &[alpha.clone(), other.clone()], "Alpha Protocol 2"), Some(9));
        // Two different games with the same name stay unassigned.
        let twin = json!({"id": 8, "name": "Alpha Protocol"});
        assert_eq!(emulation_sgdb_id(true, &[], &[alpha, twin], "Alpha Protocol"), None);
    }

    #[test]
    fn emulated_art_main_title_drops_only_a_real_subtitle() {
        assert_eq!(main_title("Alpha Protocol: The Espionage RPG"), Some("Alpha Protocol"));
        assert_eq!(main_title("Star Wars - Racer Revenge"), Some("Star Wars"));
        assert_eq!(main_title("Rez"), None);
        assert_eq!(main_title("Ico: Remastered"), None);
    }

    #[test]
    fn verified_media_steam_selects_a_playable_highlight() {
        let page = json!({"movies":[
            {"highlight":true,"dash_h264":"http://media.example/unknown.mpd"},
            {"dash_h264":"https://video.akamai.steamstatic.com/other.mpd"},
            {"highlight":true,"dash_h264":"https://video.akamai.steamstatic.com/preferred.mpd"},
            {"mp4":{"max":"https://video.akamai.steamstatic.com/legacy.mp4"}}
        ]});
        assert_eq!(trailer(&page).as_deref(), Some("https://video.akamai.steamstatic.com/preferred.mpd"));
        assert_eq!(videos(&page).len(), 3);
    }

    #[tokio::test]
    async fn artwork_retry_preserves_not_found_and_rate_limits() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (statuses, expected) in [(vec![503,200],200), (vec![404],404), (vec![401],401), (vec![429],429)] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/art",listener.local_addr().unwrap());
            let server=tokio::spawn(async move {
                for status in statuses {
                    let (mut stream,_)=listener.accept().await.unwrap();
                    let mut data=[0;2048];stream.read(&mut data).await.unwrap();
                    let limit=if status==429 {"Retry-After: 60\r\n"} else {""};
                    let reply=format!("HTTP/1.1 {status} response\r\n{limit}Content-Length: 0\r\nConnection: close\r\n\r\n");
                    stream.write_all(reply.as_bytes()).await.unwrap();
                }
            });
            let response=send_art_read(client().get(url)).await.unwrap();
            assert_eq!(response.status().as_u16(),expected);
            server.await.unwrap();
        }
    }

    #[test]
    fn exact_automatic_covers_reject_different_editions_and_ambiguous_titles() {
        let titles = vec![
            json!({"id": 3, "name": "Assassin's Creed III"}),
            json!({"id": 5, "name": "Assassin's Creed III Remastered"}),
        ];
        assert_eq!(exact_sgdb_id(&titles, "Assassin’s Creed III Remastered"), Some(5));
        assert_eq!(exact_sgdb_id(&titles, "Assassin's Creed III Remastered Gold Edition"), None);
        let mut repeated = titles;
        repeated.push(json!({"id": 8, "name": "Assassin's Creed III Remastered"}));
        assert_eq!(exact_sgdb_id(&repeated, "Assassin's Creed III Remastered"), None);
        assert!(verified_portrait_dimensions(&json!({"width": 600, "height": 900})));
        assert!(!verified_portrait_dimensions(&json!({"width": 900, "height": 600})));
    }

    #[test]
    fn same_named_edition_needs_the_matching_store_release() {
        let base = gog_edition_base("Tomb Raider GOTY").unwrap();
        let rows = [json!({"id": 1, "name":"Tomb Raider", "release_date": 846201600}),
            json!({"id": 2, "name":"Tomb Raider", "release_date": 1362355200})];
        assert_eq!(dated_edition_id(&rows, &base, 1362441600), Some(2));
        assert_eq!(dated_edition_id(&rows, &base, 1500000000), None);
        assert!(gog_edition_base("Mortal Shell Tech Beta").is_none());
        assert!(gog_edition_base("Thief Remastered").is_none());
    }

    #[test]
    fn native_ids_are_used_only_for_their_own_store() {
        assert_eq!(sgdb_store_path("gog", "1435828767").as_deref(), Some("gog/1435828767"));
        assert_eq!(sgdb_store_path("ubisoft", "353").as_deref(), Some("uplay/353"));
        assert_eq!(sgdb_store_path("epic", "Example_App-1").as_deref(), Some("egs/Example_App-1"));
        assert_eq!(sgdb_store_path("gog", "123/456"), None);
        assert_eq!(sgdb_store_path("xbox", "353"), None);
    }

    #[test]
    fn strips_editions_from_titles() {
        assert_eq!(base_title("Avowed Standard Edition"), "Avowed");
        assert_eq!(base_title("Call of Duty®: Black Ops 7 - Cross-Gen Bundle"), "Call of Duty®: Black Ops 7");
        assert_eq!(base_title("Fallout 4: Game of the Year Edition"), "Fallout 4:");
        assert_eq!(base_title("Minecraft Dungeons II"), "Minecraft Dungeons II");
        assert_eq!(base_title("Gold"), "Gold");
    }
}
