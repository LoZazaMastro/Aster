//! Metadata sources for «Fix association» beyond Steam, the Xbox Store, the PlayStation Store and
//! IGN: Nintendo (eShop Europe catalog), GOG, the Epic Games Store, IGDB, LaunchBox Games Database
//! and Wikipedia. None needs a key. Each search hit carries the fields its result already has; the
//! details call reads the full entry. Fields a source doesn't have are left out.
//!
//! The endpoints follow what Playnite's metadata add-ons query (reimplemented, not copied).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use reqwest::Client;
use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::{art, art_match, local_metadata, model::Game};

const AGENT: &str = concat!("Aster/", env!("CARGO_PKG_VERSION"), " (game launcher)");
const UNAVAILABLE: &str = "Game catalog unavailable";
pub const SOURCES: [&str; 6] = ["nintendo", "gog", "epic", "igdb", "launchbox", "wikipedia"];

const EDITORIAL_FIELDS: [&str; 8] = ["description", "developers", "publishers", "releaseDate", "genres", "features", "metacritic", "userScore"];
const EDITORIAL_LIMIT: u64 = 128 * 1024;
const IGN_EDITORIAL: &str = "_ignEditorial";
const IGN_OBSERVED_AT: &str = "_ignObservedAt";
const IGN_EDITORIAL_TTL_MS: u64 = 24 * 60 * 60 * 1000;

fn editorial_now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).ok()
        .and_then(|age| u64::try_from(age.as_millis()).ok()).unwrap_or_default()
}

pub(crate) fn editorial_path(game: &Game, language: &str) -> Option<std::path::PathBuf> {
    // The Game Pass catalog keeps its completed page separately. Steam may lack a native page.
    if game.id.starts_with(crate::gamepass::ID_PREFIX) { return None; }
    let key = format!("{:x}", Sha256::digest(format!("editorial-1\n{}\n{language}", game.id)));
    Some(crate::paths::get().cache().join("game-editorial").join(format!("{key}.json")))
}

fn read_editorial(path: &std::path::Path) -> Option<Value> {
    let file = std::fs::metadata(path).ok()?;
    if !file.is_file() || file.len() > EDITORIAL_LIMIT { return None; }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn editorial_ign_videos(source: &Value) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    source.as_array().into_iter().flatten().filter_map(crate::ign_metadata::editorial_video)
        .filter(|video| video["url"].as_str().is_some_and(|url| seen.insert(url.to_owned())))
        .take(4).collect()
}

fn read_ign_snapshot(record: &Value, id: &str, language: &str, now: u64) -> Option<Vec<Value>> {
    let observed = record.get("observedAt")?.as_u64()?;
    if record.get("provider")?.as_str()? != "ign" || record.get("id")?.as_str()? != id
        || record.get("language")?.as_str()? != language || observed == 0
        || now.checked_sub(observed)? >= IGN_EDITORIAL_TTL_MS { return None; }
    let videos = editorial_ign_videos(record.get("videos")?);
    (!videos.is_empty()).then_some(videos)
}

pub(crate) fn saved_editorial(path: &std::path::Path, id: &str, language: &str, allow_ign: bool) -> Option<Value> {
    let mut fields = read_editorial(path)?.as_object().cloned()?;
    let record = fields.remove(IGN_EDITORIAL);
    for field in [IGN_OBSERVED_AT, "videos", "trailer"] { fields.remove(field); }
    if allow_ign {
        if let Some(videos) = record.as_ref().and_then(|record| read_ign_snapshot(record, id, language, editorial_now())) {
            // The rail can appear before the catalog finishes. Only the live page picks the default trailer.
            fields.insert("videos".to_owned(), videos.into());
        }
    }
    (!fields.is_empty()).then_some(Value::Object(fields))
}

pub(crate) fn has_video_group(page: &Value) -> bool {
    VIDEO_FIELDS.iter().any(|field| !empty(page.get(*field)))
}

pub(crate) fn take_ign_editorial(page: &mut Value, id: &str, language: &str, enabled: bool) -> Option<Value> {
    let confirmed = page.as_object_mut()?.remove(IGN_OBSERVED_AT).and_then(|at| at.as_u64());
    if !enabled || !has_video_group(page) { return None; }
    let now = editorial_now();
    let videos = confirmed.filter(|at| now.checked_sub(*at).is_some_and(|age| age < IGN_EDITORIAL_TTL_MS))
        .map_or_else(Vec::new, |_| editorial_ign_videos(&page["videos"]));
    // A live provider now owns the rail. An empty record invalidates an older IGN snapshot
    // without extending it when network recovery returns no page or only editorial text.
    let observed = confirmed.filter(|_| !videos.is_empty()).unwrap_or(now);
    Some(json!({ "provider": "ign", "id": id, "language": language, "observedAt": observed, "videos": videos }))
}

pub(crate) fn steam_local_details(page: Option<&Value>, language: &str) -> bool {
    page.is_some_and(|page| page.get("language").and_then(Value::as_str).unwrap_or("english") == language
        && !empty(page.get("description"))
        && ["screenshots", "videos", "trailer"].iter().any(|field| !empty(page.get(*field))))
}

pub(crate) fn restore_steam_details(page: Option<Value>, saved: Value, other_language: bool) -> Value {
    match page {
        Some(Value::Object(mut fields)) if other_language => {
            if let Value::Object(saved) = saved {
                let live_media = VIDEO_FIELDS.iter().any(|field| !empty(fields.get(*field)));
                fields.extend(saved.into_iter().filter(|(field, value)|
                    (!live_media || !VIDEO_FIELDS.contains(&field.as_str())) && !empty(Some(value))));
            }
            Value::Object(fields)
        }
        Some(page) => fill(page, saved),
        None => saved,
    }
}

fn editorial_fields(page: &Value, include_screenshots: bool) -> Option<Value> {
    let mut fields = Value::Object(EDITORIAL_FIELDS.into_iter().filter_map(|field| page.get(field)
        .filter(|value| !value.is_null()).map(|value| (field.to_owned(), value.clone()))).collect());
    if include_screenshots {
        let screenshots = page.get("screenshots").and_then(Value::as_array).into_iter().flatten()
            .filter_map(Value::as_str).filter(|url| reqwest::Url::parse(url).is_ok_and(|url|
                url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
                    && url.query().is_none() && url.fragment().is_none())).take(10).collect::<Vec<_>>();
        if !screenshots.is_empty() { fields["screenshots"] = screenshots.into(); }
    }
    if fields.get("description").and_then(Value::as_str).is_some_and(|text| !text.trim().is_empty())
        || fields.get("screenshots").is_some() {
        Some(fields)
    } else {
        None
    }
}

fn merge_ign_snapshot(fields: &mut Value, previous: Option<&Value>, observed: Option<Value>) {
    let previous = previous.and_then(|record| record.get(IGN_EDITORIAL));
    let timestamp = |record: &Value| record.get("observedAt").and_then(Value::as_u64).unwrap_or_default();
    let latest = match (previous, observed) {
        (Some(previous), Some(observed)) if timestamp(previous) <= editorial_now()
            && timestamp(previous) > timestamp(&observed) => Some(previous.clone()),
        (previous, Some(observed)) if empty(observed.get("videos"))
            && previous.is_none_or(|record| empty(record.get("videos"))) => previous.cloned(),
        (_, Some(observed)) => Some(observed),
        (previous, None) => previous.cloned(),
    };
    if let Some(latest) = latest { fields[IGN_EDITORIAL] = latest; }
}

pub(crate) fn keep_editorial(path: std::path::PathBuf, page: &Value, include_screenshots: bool, observed_ign: Option<Value>) {
    let fields = editorial_fields(page, include_screenshots);
    if fields.is_none() && observed_ign.is_none() { return; }
    let mut fields = fields.unwrap_or_else(|| json!({}));
    let _ = tauri::async_runtime::spawn_blocking(move || {
        static WRITING: Mutex<()> = Mutex::new(());
        let Ok(_writer) = WRITING.lock() else { return };
        let previous = read_editorial(&path);
        if include_screenshots { merge_ign_snapshot(&mut fields, previous.as_ref(), observed_ign); }
        if previous.as_ref() == Some(&fields)
            || serde_json::to_vec(&fields).map_or(true, |bytes| bytes.len() as u64 > EDITORIAL_LIMIT) { return; }
        let Some(dir) = path.parent() else { return };
        if std::fs::create_dir_all(dir).is_err() { return; }
        crate::store::write_json(&path, &fields);
        crate::art_thumbs::prune(dir, 12 * 1024 * 1024);
    });
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SourceHit {
    pub key: String,
    pub title: String,
    pub year: Option<i32>,
    pub cover: Option<String>,
    pub details: Value,
}

pub fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 160 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder().user_agent(AGENT).timeout(std::time::Duration::from_secs(12))
        .build().map_err(|_| UNAVAILABLE.to_string())
}

/// Andrea, 11 Dec: LaunchBox sometimes answered «Game catalog unavailable» and worked again after a few tries
/// by hand. A busy catalog (429, 5xx), a dropped connection or a slow answer is now asked again by Aster
/// itself, twice, after 0.7 s and 1.8 s; each failure says why in aster.log.
async fn text_of(request: reqwest::RequestBuilder, accept: &str) -> Result<String, String> {
    text_of_with_launchbox_search(request, accept, None).await?.ok_or_else(|| UNAVAILABLE.into())
}

async fn text_of_with_launchbox_search(request: reqwest::RequestBuilder, accept: &str, ticket: Option<u64>) -> Result<Option<String>, String> {
    const WAITS: [u64; 2] = [700, 1800];
    let host = request.try_clone().and_then(|copy| copy.build().ok())
        .and_then(|built| built.url().host_str().map(str::to_owned)).unwrap_or_default();
    let paced = host == LAUNCHBOX_HOST;
    let mut attempt = 0;
    loop {
        let Some(copy) = request.try_clone() else { return Err(UNAVAILABLE.into()) };
        if paced && !LAUNCHBOX_GATE.turn(LAUNCHBOX_GAP, LAUNCHBOX_LONGEST_WAIT, || {
            ticket.is_none_or(|ticket| LAUNCHBOX_LATEST_SEARCH.load(Ordering::Acquire) == ticket)
        }).await? { return Ok(None); }
        let outcome = match copy.header("Accept", accept).send().await {
            Ok(response) if host == EPIC_SEARCH_HOST && response.status() == reqwest::StatusCode::FORBIDDEN => {
                *EPIC_SEARCH_PAUSED_UNTIL.lock().unwrap_or_else(|error| error.into_inner()) = Some(Instant::now() + EPIC_SEARCH_PAUSE);
                ("HTTP 403".to_owned(), false)
            }
            // Andrea, 11 Dec: «Catalogo al momento irraggiungibile» from the third or fourth search on. LaunchBox's
            // Cloudflare answers 429 to quick requests; asking again at once kept it closed. Aster now pauses all its
            // LaunchBox requests for a while, and asks this one again once, after the pause.
            Ok(response) if paced && response.status().as_u16() == 429 => {
                let wait = retry_after(response.headers().get("retry-after").and_then(|v| v.to_str().ok()));
                LAUNCHBOX_GATE.pause(wait);
                let again = attempt == 0;
                crate::log::warn(&format!("game catalog {host}: HTTP 429, pausing {} s{}", wait.as_secs(),
                    if again { ", then asking again" } else { "" }));
                if !again { return Err(UNAVAILABLE.into()); }
                attempt = WAITS.len();
                continue;
            }
            Ok(response) if response.status().is_success() => match response.text().await {
                Ok(text) => {
                    if host == EPIC_SEARCH_HOST {
                        *EPIC_SEARCH_PAUSED_UNTIL.lock().unwrap_or_else(|error| error.into_inner()) = None;
                    }
                    return Ok(Some(text));
                }
                Err(error) => (format!("body not read ({})", if error.is_timeout() { "timeout" } else { "connection" }), true),
            },
            Ok(response) => {
                let status = response.status();
                (format!("HTTP {}", status.as_u16()), status.as_u16() == 429 || status.is_server_error())
            }
            Err(error) => (if error.is_timeout() { "timeout".to_owned() } else if error.is_connect() { "no connection".to_owned() }
                else { "request failed".to_owned() }, true),
        };
        let (why, transient) = outcome;
        let again = transient && attempt < WAITS.len();
        crate::log::warn(&format!("game catalog {host}: {why}{}", if again { ", asking again" } else { "" }));
        if !again { return Err(UNAVAILABLE.into()); }
        tokio::time::sleep(std::time::Duration::from_millis(WAITS[attempt])).await;
        attempt += 1;
    }
}

const LAUNCHBOX_HOST: &str = "gamesdb.launchbox-app.com";
/// Time between two requests to LaunchBox's pages, and the pause after it says «too many requests».
const LAUNCHBOX_GAP: std::time::Duration = std::time::Duration::from_millis(1100);
const LAUNCHBOX_PAUSE: std::time::Duration = std::time::Duration::from_secs(8);
const LAUNCHBOX_LONGEST_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
static LAUNCHBOX_GATE: LaunchBoxGate = LaunchBoxGate::new();
static LAUNCHBOX_LATEST_SEARCH: AtomicU64 = AtomicU64::new(0);

struct LaunchBoxGate {
    waiters: tokio::sync::Mutex<()>,
    next: Mutex<Option<tokio::time::Instant>>,
}

impl LaunchBoxGate {
    const fn new() -> Self {
        Self { waiters: tokio::sync::Mutex::const_new(()), next: Mutex::new(None) }
    }

    /// Reserve an actual start after any newer pause. Both queue and sleep use the same deadline.
    /// The caller performs HTTP once this method returns and releases the turn lock.
    async fn turn(&self, gap: Duration, budget: Duration, current: impl Fn() -> bool) -> Result<bool, String> {
        let deadline = tokio::time::Instant::now() + budget;
        tokio::time::timeout_at(deadline, async {
            let _waiting = self.waiters.lock().await;
            loop {
                if !current() { return Ok(false); }
                let at = {
                    let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
                    let now = tokio::time::Instant::now();
                    if now >= deadline { return Err(UNAVAILABLE.into()); }
                    if let Some(at) = next.filter(|at| *at > now) {
                        if at >= deadline { return Err(UNAVAILABLE.into()); }
                        at
                    } else {
                        *next = Some(now + gap);
                        return Ok(true);
                    }
                };
                tokio::time::sleep_until(at).await;
            }
        }).await.unwrap_or_else(|_| Err(UNAVAILABLE.into()))
    }

    fn pause(&self, wait: Duration) {
        let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
        let until = tokio::time::Instant::now() + wait;
        if next.is_none_or(|at| at < until) { *next = Some(until); }
    }
}

/// Retry-After in seconds, kept between 2 and 20; LaunchBox usually sends none.
fn retry_after(value: Option<&str>) -> std::time::Duration {
    value.and_then(|v| v.trim().parse::<u64>().ok()).map(|s| std::time::Duration::from_secs(s.clamp(2, 20)))
        .unwrap_or(LAUNCHBOX_PAUSE)
}

async fn json_of(request: reqwest::RequestBuilder) -> Result<Value, String> {
    serde_json::from_str(&text_of(request, "application/json").await?).map_err(|_| UNAVAILABLE.into())
}

async fn html_of(request: reqwest::RequestBuilder) -> Result<String, String> {
    text_of(request, "text/html").await
}

fn https(url: Option<&str>) -> Option<String> {
    let url = url?.trim();
    let url = if let Some(rest) = url.strip_prefix("//") { format!("https://{rest}") } else { url.to_owned() };
    (url.starts_with("https://") && url.len() < 2048 && !url.chars().any(char::is_whitespace)).then_some(url)
}

fn year_of(details: &Value) -> Option<i32> {
    release_year(details.get("releaseDate").and_then(Value::as_str)?)
}

fn release_year(date: &str) -> Option<i32> {
    date.split(|c: char| !c.is_ascii_digit()).filter(|part| part.len() == 4)
        .filter_map(|part| part.parse().ok()).find(|year| (1950..=2100).contains(year))
}

/// "2015-05-19", "2015.05.19", "2015-05-19T00:00:00+0300" → "2015-05-19".
fn iso_day(text: &str) -> Option<String> {
    let day: String = text.trim().chars().take(10).map(|c| if c == '.' || c == '/' { '-' } else { c }).collect();
    let bytes = day.as_bytes();
    (day.len() == 10 && bytes[4] == b'-' && bytes[7] == b'-' && day.chars().filter(char::is_ascii_digit).count() == 8).then_some(day)
}

const MONTHS: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];

/// "November 6, 2020", "6 November 2020", "Nov 06, 2020" → "2020-11-06"; a lone year is kept.
pub fn english_date(text: &str) -> Option<String> {
    if let Some(day) = iso_day(text) { return Some(day); }
    let words: Vec<String> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
    for (i, word) in words.iter().enumerate() {
        let Some(month) = MONTHS.iter().position(|m| word.len() >= 3 && m.starts_with(word.as_str())) else { continue };
        let number = |w: Option<&String>| w.and_then(|w| w.parse::<u32>().ok());
        let (day, year) = match (number(words.get(i + 1)), number(words.get(i + 2)), number(i.checked_sub(1).and_then(|p| words.get(p)))) {
            (Some(day), Some(year), _) if day <= 31 && year > 1950 => (day, year),
            (_, _, Some(day)) if day <= 31 => match number(words.get(i + 1)) { Some(year) if year > 1950 => (day, year), _ => continue },
            (Some(year), _, _) if year > 1950 => return Some(format!("{year}-{:02}", month + 1)),
            _ => continue,
        };
        return Some(format!("{year}-{:02}-{day:02}", month + 1));
    }
    words.iter().find_map(|w| w.parse::<u32>().ok().filter(|y| (1950..2100).contains(y))).map(|y| y.to_string())
}

/// HTML entities decoded in one pass: every numeric one («&#x27;», «&#39;», as LaunchBox writes «Drake's»)
/// and the named ones these pages use. An unknown or malformed one stays as written.
pub fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let decoded = rest[1..].find(';').filter(|&end| end > 0 && end <= 10).and_then(|end| {
            let name = &rest[1..=end];
            let character = if let Some(code) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                u32::from_str_radix(code, 16).ok().and_then(char::from_u32)
            } else if let Some(code) = name.strip_prefix('#') {
                code.parse::<u32>().ok().and_then(char::from_u32)
            } else {
                Some(match name {
                    "amp" => '&', "quot" => '"', "apos" => '\'', "lt" => '<', "gt" => '>', "nbsp" => ' ',
                    "rsquo" => '’', "lsquo" => '‘', "rdquo" => '”', "ldquo" => '“', "ndash" => '–', "mdash" => '—',
                    "hellip" => '…', "trade" => '™', "reg" => '®', "copy" => '©',
                    _ => return None,
                })
            };
            character.map(|character| (character, end + 2))
        });
        match decoded {
            Some((character, length)) => { out.push(character); rest = &rest[length..]; }
            None => { out.push('&'); rest = &rest[1..]; }
        }
    }
    out.push_str(rest);
    out
}

/// Text without tags and the common entities, paragraphs kept as blank lines.
pub fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for c in text.chars() {
        match c {
            '<' => { in_tag = true; tag.clear(); }
            '>' if in_tag => {
                in_tag = false;
                let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
                if matches!(name.as_str(), "p" | "br" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "tr") && !out.ends_with("\n\n") && !out.is_empty() { out.push_str("\n\n"); }
            }
            _ if in_tag => tag.push(c),
            _ => out.push(c),
        }
    }
    let out = decode_entities(&out);
    out.split("\n\n").map(|p| p.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n\n")
}

fn names(value: Option<&Value>, keys: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |text: &str| {
        let text = text.trim();
        if !text.is_empty() && !out.iter().any(|known| known.eq_ignore_ascii_case(text)) { out.push(text.to_owned()); }
    };
    match value {
        Some(Value::String(text)) => push(text),
        Some(Value::Array(items)) => for item in items {
            if let Some(text) = item.as_str().or_else(|| keys.iter().find_map(|k| item.get(*k)?.as_str())) { push(text) }
        },
        Some(item @ Value::Object(_)) => if let Some(text) = keys.iter().find_map(|k| item.get(*k)?.as_str()) { push(text) },
        _ => {}
    }
    out
}

fn put_list(out: &mut Map<String, Value>, field: &str, list: Vec<String>) {
    if !list.is_empty() && !out.contains_key(field) { out.insert(field.into(), json!(list)); }
}

fn put_text(out: &mut Map<String, Value>, field: &str, text: Option<String>) {
    if let Some(text) = text.filter(|t| !t.trim().is_empty()) { out.entry(field.to_string()).or_insert(json!(text)); }
}

fn put_score(out: &mut Map<String, Value>, field: &str, score: Option<f64>) {
    if let Some(score) = score.filter(|s| s.is_finite() && *s > 0.0 && *s <= 100.0) { out.entry(field.to_string()).or_insert(json!(score.round() as u8)); }
}

fn merge(mut first: Value, second: Value) -> Value {
    if let (Some(into), Some(from)) = (first.as_object_mut(), second.as_object()) {
        for (key, value) in from { into.entry(key.clone()).or_insert_with(|| value.clone()); }
    }
    first
}

pub async fn search(source: &str, query: &str, language: &str) -> Result<Vec<SourceHit>, String> {
    let query = query.trim();
    if query.chars().count() < 2 || query.chars().count() > 160 || query.chars().any(char::is_control) { return Ok(vec![]); }
    let http = client()?;
    let mut hits = match source {
        "nintendo" => nintendo_hits(&json_of(nintendo_request(&http, &format!("title:({})", solr_terms(query)))).await?),
        "gog" => gog_hits(&json_of(gog_search(&http, query, language)).await?),
        "epic" => epic_hits(&json_of(epic_search(&http, query, language)).await?),
        "igdb" => crate::artwork_providers::igdb_playnite(&http, query, None).await?
            .iter().filter_map(igdb_hit).collect(),
        "launchbox" => return launchbox_typed_search(&http, query).await,
        "wikipedia" => wikipedia_hits(&json_of(http.get("https://en.wikipedia.org/w/api.php").query(&[
            ("action", "query"), ("format", "json"), ("list", "search"), ("srlimit", "12"),
            ("srsearch", &format!("{query} video game")), ("srprop", "snippet")])).await?),
        _ => return Err("Unknown metadata source".into()),
    };
    let mut seen = std::collections::HashSet::new();
    hits.retain(|hit| valid_key(&hit.key) && seen.insert(hit.key.clone()));
    // Andrea, 11 Dec: LaunchBox shows every game it finds (about fifty at most); the other catalogs keep 16.
    if source != "launchbox" { hits.truncate(16); }
    Ok(hits)
}

/// A search typed in the association window: the same words within a quarter of an hour are answered from memory,
/// and a search still waiting for LaunchBox's turn when a newer one arrives is dropped (the window only shows the
/// newest), so typing a title letter by letter doesn't spend LaunchBox's patience on «h», «ha», «hal».
async fn launchbox_typed_search(http: &reqwest::Client, query: &str) -> Result<Vec<SourceHit>, String> {
    let ticket = LAUNCHBOX_LATEST_SEARCH.fetch_add(1, Ordering::AcqRel) + 1;
    if let Some(hits) = launchbox_archive_hits(query).await { return Ok(hits); }
    if crate::isolated_data_dir().is_some() { return Ok(Vec::new()); }
    type Remembered = std::collections::HashMap<String, (std::time::Instant, Vec<SourceHit>)>;
    static REMEMBERED: std::sync::Mutex<Option<Remembered>> = std::sync::Mutex::new(None);
    const KEEP: std::time::Duration = std::time::Duration::from_secs(900);
    let words = query.to_lowercase();
    let known = REMEMBERED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default)
        .get(&words).filter(|(at, _)| at.elapsed() < KEEP).map(|(_, hits)| hits.clone());
    if let Some(hits) = known { return Ok(hits); }
    let request = http.get(format!("https://{LAUNCHBOX_HOST}/games/results/{}", encode(query)));
    let Some(html) = text_of_with_launchbox_search(request, "text/html", Some(ticket)).await? else { return Ok(vec![]); };
    let mut hits = launchbox_hits(&html);
    let mut seen = std::collections::HashSet::new();
    hits.retain(|hit| valid_key(&hit.key) && seen.insert(hit.key.clone()));
    let mut remembered = REMEMBERED.lock().unwrap_or_else(|e| e.into_inner());
    let remembered = remembered.get_or_insert_with(Default::default);
    remembered.retain(|_, (at, _)| at.elapsed() < KEEP);
    if remembered.len() >= 64 {
        if let Some(oldest) = remembered.iter().min_by_key(|(_, (at, _))| *at).map(|(key, _)| key.clone()) { remembered.remove(&oldest); }
    }
    remembered.insert(words, (std::time::Instant::now(), hits.clone()));
    Ok(hits)
}

/// The full entry for `key`; `title` finds the search result again where the entry page lacks
/// fields only the result has (GOG genres and rating, Epic tags).
pub async fn details(source: &str, key: &str, title: &str, language: &str) -> Result<Value, String> {
    if !valid_key(key) { return Err(UNAVAILABLE.into()); }
    let http = client()?;
    let listed = |hits: Result<Vec<SourceHit>, String>| hits.ok()
        .and_then(|hits| hits.into_iter().find(|hit| hit.key == key)).map(|hit| hit.details).unwrap_or_else(|| json!({}));
    match source {
        "nintendo" => {
            let found = json_of(nintendo_request(&http, &format!("fs_id:{key}"))).await?;
            nintendo_hits(&found).into_iter().find(|hit| hit.key == key).map(|hit| hit.details).ok_or_else(|| UNAVAILABLE.into())
        }
        "gog" => {
            let locale = gog_locale(language);
            let (product, game, hits) = futures::join!(
                json_of(http.get(format!("https://api.gog.com/products/{key}")).query(&[("expand", "description"), ("locale", locale)])),
                json_of(http.get(format!("https://api.gog.com/v2/games/{key}")).query(&[("locale", locale)])),
                search("gog", title, language));
            let page = gog_details(product.ok().as_ref(), game.ok().as_ref());
            let page = merge(page, listed(hits));
            if page.as_object().is_some_and(Map::is_empty) { Err(UNAVAILABLE.into()) } else { Ok(page) }
        }
        "epic" => {
            let locale = epic_locale(language);
            let (content, hits) = futures::join!(
                json_of(http.get(format!("https://store-content.ak.epicgames.com/api/{locale}/content/products/{key}"))),
                search("epic", title, language));
            let page = merge(content.ok().map(|c| epic_content(&c)).unwrap_or_else(|| json!({})), listed(hits));
            if page.as_object().is_some_and(Map::is_empty) { Err(UNAVAILABLE.into()) } else { Ok(page) }
        }
        "igdb" => {
            let id = numeric_catalog_id(key).ok_or(UNAVAILABLE)?;
            let rows = crate::artwork_providers::igdb_playnite(&http, "", Some(key)).await?;
            rows.iter().find(|row| row.get("id").and_then(igdb_row_id) == Some(id))
                .map(igdb_page).ok_or_else(|| UNAVAILABLE.into())
        }
        "launchbox" => {
            if let Some(id) = crate::emulation_metadata::picker_archive_id(key) {
                let record = crate::emulation_metadata::picker_archive_game(id).await.ok_or(UNAVAILABLE)?;
                let page = launchbox_archive_details(&record);
                if crate::isolated_data_dir().is_none() && ["description", "releaseDate", "cover"].iter().any(|field| page.get(*field).is_none()) {
                    if let Some(web_id) = launchbox_matching_web_id(&http, &record).await {
                        if let Ok(online) = launchbox_web_details(&http, &web_id, &record.title).await { return Ok(merge(page, online)); }
                    }
                }
                return Ok(page);
            }
            let id = key.split('-').next().unwrap_or_default();
            launchbox_web_details(&http, id, title).await
        }
        "wikipedia" => {
            let found = json_of(http.get("https://en.wikipedia.org/w/api.php").query(&[
                ("action", "query"), ("format", "json"), ("pageids", key), ("prop", "extracts|revisions"),
                ("exintro", "1"), ("explaintext", "1"), ("rvprop", "content"), ("rvslots", "main")])).await?;
            let page = found.pointer(&format!("/query/pages/{key}")).ok_or(UNAVAILABLE)?;
            Ok(wikipedia_details(page))
        }
        _ => Err("Unknown metadata source".into()),
    }
}

fn numeric_catalog_id(value: &str) -> Option<u64> {
    if value.is_empty() || value.len() > 16 || !value.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
    value.parse().ok().filter(|id| *id != 0)
}

fn igdb_row_id(value: &Value) -> Option<u64> {
    value.as_u64().filter(|id| (1..=9_999_999_999_999_999).contains(id))
        .or_else(|| numeric_catalog_id(value.as_str()?))
}

fn igdb_hit(value: &Value) -> Option<SourceHit> {
    let key = igdb_row_id(value.get("id")?)?.to_string();
    let title = value.get("name")?.as_str()?.trim();
    if title.is_empty() || title.chars().count() > 180 || title.chars().any(char::is_control) { return None; }
    let details = igdb_page(value);
    let cover = details.get("cover").and_then(Value::as_str).map(str::to_owned);
    Some(SourceHit { key, title: title.into(), year: year_of(&details), cover, details })
}

pub(crate) fn igdb_match<'a>(hits: &'a [SourceHit], title: &str) -> Option<&'a SourceHit> {
    let index = crate::art_match::unique(hits, |hit| {
        let score = crate::art_match::score(title, &hit.title);
        (score >= 2).then_some((score, numeric_catalog_id(&hit.key)?))
    })?;
    hits.get(index)
}

/// An association the player chose uses its ID. Automatic picks require a unique full title.
pub(crate) async fn igdb_by_title(title: &str, language: &str) -> Option<Value> {
    let query = crate::art_match::search_title(title);
    let hits = search("igdb", &query, language).await.ok()?;
    let hit = igdb_match(&hits, title)?;
    Some(details("igdb", &hit.key, &hit.title, language).await.unwrap_or_else(|_| hit.details.clone()))
}

pub(crate) async fn igdb_association_details(
    state: &crate::store::AppState, key: &str, title: &str, language: &str,
) -> Result<Value, String> {
    let mut page = details("igdb", key, title, language).await?;
    if page.get("videos").is_none() {
        let Some(id) = numeric_catalog_id(key) else { return Ok(page); };
        let Ok(http) = client() else { return Ok(page); };
        if let Some(rows) = crate::artwork_providers::igdb_optional_videos(&http, state, key).await {
            if let Some(exact) = rows.iter().find(|row| row.get("id").and_then(igdb_row_id) == Some(id)) {
                page = merge(page, igdb_page(exact));
            }
        }
    }
    Ok(page)
}

fn igdb_release(value: &Value) -> Option<String> {
    let timestamp = value.as_i64().or_else(|| value.as_str()?.parse().ok());
    if let Some(timestamp) = timestamp {
        let day = time::OffsetDateTime::from_unix_timestamp(timestamp).ok()?.date();
        return (timestamp > 0 && (1970..=2100).contains(&day.year()))
            .then(|| format!("{:04}-{:02}-{:02}", day.year(), day.month() as u8, day.day()));
    }
    iso_day(value.as_str()?)
}

fn youtube_video(id: &str, title: Option<String>) -> Option<Value> {
    if id.len() != 11 || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')) { return None; }
    let mut entry = Map::new();
    entry.insert("url".into(), json!(format!("https://www.youtube.com/watch?v={id}")));
    entry.insert("thumb".into(), json!(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")));
    put_text(&mut entry, "title", title);
    Some(Value::Object(entry))
}

fn igdb_video(video: &Value) -> Option<Value> {
    youtube_video(video.get("video_id")?.as_str()?, video.get("name").and_then(Value::as_str).map(plain))
}

/// IGDB lists a game's videos in the order they were added, so a developer diary can come before
/// the trailer. The first one is what the Trailer button opens: a trailer goes first, the launch
/// one before the others, and material about the game (diaries, accolades, interviews) last.
fn igdb_video_rank(video: &Value) -> u8 {
    let name = video.get("name").and_then(Value::as_str).unwrap_or_default().to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if has(&["accolade", "diary", "diaries", "behind the scenes", "interview", "making of", "review", "podcast"]) { 3 }
    else if has(&["trailer"]) { if has(&["launch", "release"]) { 0 } else { 1 } }
    else { 2 }
}

fn put_videos(out: &mut Map<String, Value>, mut videos: Vec<Value>) {
    let mut seen = std::collections::HashSet::new();
    videos.retain(|video| video["url"].as_str().is_some_and(|url| seen.insert(url.to_owned())));
    videos.truncate(16);
    if let Some(video) = videos.first() {
        out.insert("trailer".into(), video["url"].clone());
        out.insert("videos".into(), json!(videos));
    }
}

fn igdb_page(value: &Value) -> Value {
    use crate::artwork_providers::{igdb_media, igdb_original_image};
    let mut out = Map::new();
    let expanded = |direct, field| igdb_media(value, direct, field);
    let field_list = |direct, field| expanded(direct, field).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let description = ["summary", "storyline"].iter().filter_map(|field| value.get(*field)?.as_str())
        .map(plain).find(|text| !text.is_empty());
    put_text(&mut out, "description", description);
    put_text(&mut out, "releaseDate", value.get("first_release_date").and_then(igdb_release));
    put_score(&mut out, "userScore", value.get("rating").and_then(Value::as_f64));
    put_list(&mut out, "genres", names(expanded("genres", "genres_expanded"), &["name"]));
    put_list(&mut out, "features", names(expanded("game_modes", "game_modes_expanded"), &["name"]));
    let platforms = field_list("platforms", "platforms_expanded").iter()
        .flat_map(|platform| [platform.get("name"), platform.get("alternative_name")])
        .flatten().filter_map(Value::as_str).map(str::to_owned).collect();
    put_list(&mut out, "catalogPlatforms", platforms);
    if let Some(app) = field_list("websites", "websites_expanded").iter()
        .filter_map(|site| steam_catalog_link(site.get("url")?.as_str()?)).next() {
        out.insert("catalogSteamApp".into(), json!(app));
    }
    let credits = field_list("involved_companies", "involved_companies_expanded");
    for (field, role) in [("developers", "developer"), ("publishers", "publisher")] {
        let mut seen = std::collections::HashSet::new();
        let companies = credits.iter().filter(|credit| credit.get(role).and_then(Value::as_bool) == Some(true))
            .filter_map(|credit| igdb_media(credit, "company", "company_expanded")?.get("name")?.as_str())
            .map(plain).filter(|name| !name.is_empty() && seen.insert(name.to_lowercase())).collect();
        put_list(&mut out, field, companies);
    }
    put_text(&mut out, "cover", expanded("cover", "cover_expanded").and_then(igdb_original_image));
    for (field, direct, expanded) in [("background", "artworks", "artworks_expanded"), ("screenshots", "screenshots", "screenshots_expanded")] {
        let mut seen = std::collections::HashSet::new();
        let images = field_list(direct, expanded).iter().filter_map(igdb_original_image)
            .filter(|url| seen.insert(url.clone())).take(32).collect();
        put_list(&mut out, field, images);
    }
    let mut listed: Vec<&Value> = field_list("videos", "videos_expanded").iter().collect();
    listed.sort_by_key(|video| igdb_video_rank(video));
    put_videos(&mut out, listed.into_iter().filter_map(igdb_video).collect());
    Value::Object(out)
}

fn matching_hit<'a>(hits: &'a [SourceHit], title: &str, year: Option<i32>) -> Option<&'a SourceHit> {
    let index = art_match::unique(hits, |hit| Some((art_match::detail_score(title, year, &hit.title, hit.year), hit.key.clone())))?;
    hits.get(index)
}

async fn native_store_page(game: &Game, language: &str, year: Option<i32>) -> Option<Value> {
    match game.source.as_str() {
        "gog" if game.source_id.len() <= 20 && !game.source_id.is_empty() && game.source_id.bytes().all(|byte| byte.is_ascii_digit()) => {
            let (page, shots) = futures::join!(details("gog", &game.source_id, &game.name, language), gog_screenshots(&game.source_id));
            let mut page = page.unwrap_or_else(|_| json!({}));
            if !shots.is_empty() { page["screenshots"] = json!(shots); }
            Some(page)
        }
        "epic" => {
            let hits = epic_automatic_search(&art_match::search_title(&game.name), language).await?;
            let hit = matching_hit(&hits, &game.name, year)?;
            Some(epic_enrich_hit(hit, language).await)
        }
        _ => None,
    }
}

/// Why a catalog gave nothing for a store game's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Miss {
    /// The catalog answered and has no game by that title (or several, none of them certain).
    NoMatch,
    /// The catalog couldn't be read.
    Failed,
    /// The catalog was still answering when its time ran out.
    Timeout,
}

/// The longest one catalog is waited for. The others' answers make the page meanwhile, and the
/// page is never held by the slowest one.
const SOURCE_BUDGET: Duration = Duration::from_secs(20);

async fn within_budget<T>(budget: Duration, lookup: impl std::future::Future<Output = Result<T, Miss>>) -> Result<T, Miss> {
    tokio::time::timeout(budget, lookup).await.unwrap_or(Err(Miss::Timeout))
}

/// The line aster.log gets for a page that ends without a description, and its code: a catalog that
/// ran out of time comes before one that couldn't be read, and that before «no game by that title».
fn details_miss(misses: &[(&'static str, Miss)]) -> (crate::failure::Code, String) {
    use crate::failure::Code;
    let code = if misses.iter().any(|(_, miss)| *miss == Miss::Timeout) { Code::DetailsTimeout }
        else if misses.iter().any(|(_, miss)| *miss == Miss::Failed) { Code::DetailsSourceFailed }
        else { Code::DetailsNoMatch };
    if misses.is_empty() { return (code, "the catalogs that have the game have no description".into()); }
    let why = misses.iter().map(|(source, miss)| format!("{source}: {}", match miss {
        Miss::NoMatch => "no match",
        Miss::Failed => "not read",
        Miss::Timeout => "timeout",
    })).collect::<Vec<_>>().join(", ");
    (code, why)
}

/// How well a Steam title stands for `title`: 2 for the full title, 1 for a numbered title with its
/// subtitle added (art_match.rs), 0 for anything else.
fn steam_title_rank(title: &str, candidate: &str) -> u8 {
    match art_match::detail_score(title, None, candidate, None) {
        6 => 2,
        art_match::SUBTITLED => 1,
        _ => 0,
    }
}

pub(crate) async fn matching_steam_page<F, Fut>(title: &str, reference: &Value, steam_page: F) -> Option<(u32, Value)>
where
    F: Fn(u32) -> Fut,
    Fut: std::future::Future<Output = Option<Value>>,
{
    steam_match(title, reference, steam_page).await.ok()
}

async fn steam_match<F, Fut>(title: &str, reference: &Value, steam_page: F) -> Result<(u32, Value), Miss>
where
    F: Fn(u32) -> Fut,
    Fut: std::future::Future<Output = Option<Value>>,
{
    let query = art_match::detail_search_title(title);
    let candidates = art::steam_apps(&art::client(), &query).await.ok_or(Miss::Failed)?;
    steam_match_among(title, reference, candidates, steam_page).await
}

/// The one Steam page, among Steam's search results, that is certainly this game.
async fn steam_match_among<F, Fut>(title: &str, reference: &Value, candidates: Vec<(String, u32)>, steam_page: F) -> Result<(u32, Value), Miss>
where
    F: Fn(u32) -> Fut,
    Fut: std::future::Future<Output = Option<Value>>,
{
    use futures::{stream, StreamExt};
    // Only the best kind of match is opened: a subtitled title never competes with the full one.
    let best = candidates.iter().map(|(candidate, _)| steam_title_rank(title, candidate)).max().unwrap_or(0);
    if best == 0 { return Err(Miss::NoMatch); }
    let matching = candidates.into_iter().filter(|(candidate, _)| steam_title_rank(title, candidate) == best);
    let pages = stream::iter(matching).map(|(_, id)| {
        let fetch = &steam_page;
        async move {
            let page = fetch(id).await?;
            let verified = page.get("steamCatalogType").and_then(Value::as_str) == Some("game")
                && page.get("steamCatalogTitle").and_then(Value::as_str)
                    .is_some_and(|candidate| steam_title_rank(title, candidate) == best);
            verified.then_some((id, page))
        }
    }).buffered(4).filter_map(std::future::ready).collect::<Vec<_>>().await;
    let index = art_match::unique(&pages, |(id, page)| Some((steam_reference_score(reference, page), *id))).ok_or(Miss::NoMatch)?;
    pages.into_iter().nth(index).ok_or(Miss::NoMatch)
}

pub(crate) fn steam_reference_score(reference: &Value, candidate: &Value) -> u8 {
    let shared_company = ["developers", "publishers"].into_iter().any(|field| {
        reference.get(field).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str)
            .map(same_title).filter(|name| !name.is_empty()).any(|name| {
                candidate.get(field).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str)
                    .any(|company| same_title(company) == name)
            })
    });
    match year_of(reference).zip(year_of(candidate)) {
        Some((first, second)) if first == second => if shared_company { 4 } else { 3 },
        Some((first, second)) if shared_company && first.abs_diff(second) <= 5 => 2,
        Some(_) => 0,
        None => if shared_company { 2 } else { 1 },
    }
}

pub(crate) fn add_steam_videos(page: &mut Value, steam: &Value) {
    let Some(steam_videos) = steam.get("videos").and_then(Value::as_array).filter(|videos| !videos.is_empty()) else { return; };
    if !page.is_object() { *page = json!({}); }
    let mut videos = steam_videos.clone();
    if let Some(native) = page.get("videos").and_then(Value::as_array) {
        videos.extend(native.iter().cloned());
    }
    for primary in [steam.get("trailer"), page.get("trailer")].into_iter().flatten().filter_map(Value::as_str) {
        if !videos.iter().any(|video| video["url"].as_str() == Some(primary)) { videos.push(json!({ "url": primary })); }
    }
    let mut seen = std::collections::HashSet::new();
    videos.retain(|video| video["url"].as_str().is_some_and(|url| seen.insert(url.to_owned())));
    page["videos"] = Value::Array(videos);
    if page.get("metadataSources").is_some_and(Value::is_object) { page["metadataSources"]["videos"] = json!("steam"); }
    if !empty(steam.get("trailer")) {
        page["trailer"] = steam["trailer"].clone();
        if page.get("metadataSources").is_some_and(Value::is_object) { page["metadataSources"]["trailer"] = json!("steam"); }
    }
}

async fn store_fallback_catalog(source: &str, query: &str, title: &str, year: Option<i32>, language: &str) -> Result<Value, Miss> {
    let hits = search(source, query, language).await.map_err(|_| Miss::Failed)?;
    let hit = matching_hit(&hits, title, year).ok_or(Miss::NoMatch)?;
    let mut page = details(source, &hit.key, &hit.title, language).await.unwrap_or_else(|_| hit.details.clone());
    if page.get("cover").is_none() {
        if let Some(cover) = &hit.cover { page["cover"] = json!(cover); }
    }
    Ok(page)
}

async fn store_fallback_ign(query: &str, title: &str, year: Option<i32>) -> Result<Value, Miss> {
    let hits = crate::ign_metadata::search(query).await.map_err(|_| Miss::Failed)?;
    let index = art_match::unique(&hits, |hit| Some((art_match::detail_score(title, year, &hit.title, hit.year), hit.slug.clone())))
        .ok_or(Miss::NoMatch)?;
    let hit = &hits[index];
    let Ok(mut page) = crate::ign_metadata::details_with_media(&hit.slug).await else { return Ok(hit.details.clone()); };
    if page.get("videos").and_then(Value::as_array).is_some_and(|videos| !videos.is_empty()) {
        page[IGN_OBSERVED_AT] = editorial_now().into();
    }
    Ok(page)
}

fn fill_store_catalog(page: Value, fallback: Value) -> Value {
    let observed = (!has_video_group(&page)).then(|| fallback.get(IGN_OBSERVED_AT).and_then(Value::as_u64)).flatten();
    let mut merged = fill(page, fallback);
    if let Some(observed) = observed { merged[IGN_OBSERVED_AT] = observed.into(); }
    merged
}

/// Keep the store's page intact and fill its missing fields from the first source that has them.
pub(crate) async fn store_page<F, Fut>(game: &Game, base: Option<Value>, language: &str, steam_page: F) -> Option<Value>
where
    F: Fn(u32) -> Fut,
    Fut: std::future::Future<Output = Option<Value>>,
{
    type StoreCache = HashMap<(String, String, String, Option<i32>), (Instant, Option<Value>)>;
    static KNOWN: OnceLock<Mutex<StoreCache>> = OnceLock::new();
    let mut page = base.unwrap_or_else(|| json!({}));
    let title = &game.name;
    if title.trim().is_empty() || title.chars().count() > 160 || game.source == "steam" && local_metadata::missing(&page).is_empty() {
        return (!local_metadata::is_blank(&page)).then_some(page);
    }
    let year = year_of(&page).or_else(|| game.release_date.as_deref().and_then(release_year));
    let key = (game.id.clone(), title.clone(), language.to_owned(), year);
    let cache = KNOWN.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((_, saved)) = cache.lock().unwrap().get(&key).filter(|(at, page)| {
        at.elapsed() < if page.is_some() { Duration::from_secs(900) } else { Duration::from_secs(90) }
    }).cloned() {
        return saved.map(|saved| {
            let steam = saved.get("steamMedia").cloned();
            let mut merged = fill_store_catalog(page.clone(), saved);
            if let Some(steam) = steam { add_steam_videos(&mut merged, &steam); }
            merged
        }).or_else(|| (!local_metadata::is_blank(&page)).then_some(page));
    }
    let mut recovered = native_store_page(game, language, year).await.unwrap_or_else(|| json!({}));
    recovered = fill(recovered, json!({ "genres": game.genres, "releaseDate": game.release_date }));
    page = fill(page, recovered.clone());
    let year = year_of(&page).or(year);
    let query = art_match::detail_search_title(title);
    // Each catalog is asked within its own time, so a slow or broken one costs the page only its part.
    let mut misses: Vec<(&'static str, Miss)> = Vec::new();
    let steam = if game.source != "steam" {
        match within_budget(SOURCE_BUDGET, steam_match(title, &page, steam_page)).await {
            Ok((_, page)) => Some(page),
            Err(miss) => { misses.push(("steam", miss)); None }
        }
    } else { None };
    if let Some(mut fallback) = steam.clone() {
        local_metadata::hide_steam_services(&mut fallback, true);
        page = fill(page, fallback.clone());
        recovered = fill(recovered, fallback);
    }
    if !local_metadata::missing(&page).is_empty() {
        let (igdb, ign, launchbox) = futures::join!(
            within_budget(SOURCE_BUDGET, store_fallback_catalog("igdb", &query, title, year, language)),
            within_budget(SOURCE_BUDGET, store_fallback_ign(&query, title, year)),
            within_budget(SOURCE_BUDGET, store_fallback_catalog("launchbox", &query, title, year, "english")),
        );
        for (source, fallback) in [("igdb", igdb), ("ign", ign), ("launchbox", launchbox)] {
            match fallback {
                Ok(fallback) => {
                    page = fill_store_catalog(page, fallback.clone());
                    recovered = fill_store_catalog(recovered, fallback);
                }
                Err(miss) => misses.push((source, miss)),
            }
        }
    }
    if let Some(steam) = steam.filter(|page| !empty(page.get("videos"))) {
        add_steam_videos(&mut page, &steam);
        recovered["steamMedia"] = json!({ "videos": steam["videos"], "trailer": steam["trailer"] });
    }
    // The next game with an empty page can be told from aster.log alone: which catalog said what.
    if empty(page.get("description")) {
        let (code, why) = details_miss(&misses);
        crate::failure::warn(code, &format!("game details {} «{title}» ({}): no description; {why}", game.id, game.source));
    }
    let mut cache = cache.lock().unwrap();
    if cache.len() >= 96 {
        if let Some(oldest) = cache.iter().min_by_key(|(_, (at, _))| *at).map(|(key, _)| key.clone()) {
            cache.remove(&oldest);
        }
    }
    cache.insert(key, (Instant::now(), (!local_metadata::is_blank(&recovered)).then_some(recovered)));
    (!local_metadata::is_blank(&page)).then_some(page)
}

/// Fields of a game page that a second source may fill when the first left them empty.
const PAGE_FIELDS: [&str; 12] = ["description", "developers", "publishers", "releaseDate", "genres", "features",
    "screenshots", "metacritic", "userScore", "cover", "background", "logo"];
const VIDEO_FIELDS: [&str; 2] = ["videos", "trailer"];

fn empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.trim().is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        _ => false,
    }
}

/// `first`, with the page fields it lacks taken from `second`.
pub fn fill(mut first: Value, second: Value) -> Value {
    if !first.is_object() { first = json!({}); }
    for field in PAGE_FIELDS {
        if empty(first.get(field)) && !empty(second.get(field)) { first[field] = second[field].clone(); }
    }
    if VIDEO_FIELDS.iter().all(|field| empty(first.get(*field))) {
        for field in VIDEO_FIELDS {
            if !empty(second.get(field)) { first[field] = second[field].clone(); }
        }
    }
    first
}

/// "Diablo® III: Eternal Collection" → "diabloiiieternalcollection".
pub(crate) fn same_title(text: &str) -> String {
    text.to_lowercase().replace('&', "and").chars().filter(|c| c.is_alphanumeric()).collect()
}

/// The Epic Games Store's own page for the game with exactly this title.
pub(crate) async fn epic_by_title(title: &str, language: &str) -> Option<Value> {
    let hits = epic_automatic_search(title, language).await?;
    let wanted = same_title(title);
    let hit = hits.iter().find(|hit| same_title(&hit.title) == wanted)?;
    Some(epic_enrich_hit(hit, language).await)
}

/// GOG's screenshots for a product, at full size.
pub(crate) async fn gog_screenshots(id: &str) -> Vec<String> {
    let Ok(http) = client() else { return vec![] };
    let Ok(game) = json_of(http.get(format!("https://api.gog.com/v2/games/{id}")).query(&[("locale", "en-US")])).await else { return vec![] };
    gog_screenshot_urls(&game)
}

pub fn gog_screenshot_urls(game: &Value) -> Vec<String> {
    game.pointer("/_embedded/screenshots").and_then(Value::as_array).into_iter().flatten()
        .filter_map(|shot| shot.pointer("/_links/self/href").and_then(Value::as_str))
        .filter_map(|href| https(Some(&href.replace("_{formatter}", ""))))
        .take(24).collect()
}

/// The English Wikipedia article whose title is the game's (a "(video game)" suffix allowed).
pub(crate) async fn wikipedia_by_title(title: &str) -> Option<Value> {
    let hits = search("wikipedia", title, "en").await.ok()?;
    let wanted = same_title(title);
    let hit = hits.into_iter().find(|hit| {
        let name = hit.title.trim_end_matches(')').rsplit_once(" (").map_or(hit.title.as_str(), |(name, _)| name);
        same_title(name) == wanted
    })?;
    details("wikipedia", &hit.key, &hit.title, "en").await.ok()
}

fn encode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

// Nintendo: the eShop Europe catalog (Solr), as Playnite's Nintendo add-on.

fn solr_terms(query: &str) -> String {
    query.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| format!("{w}*")).collect::<Vec<_>>().join(" AND ")
}

fn nintendo_request(http: &reqwest::Client, q: &str) -> reqwest::RequestBuilder {
    http.get("https://search.nintendo-europe.com/en/select").query(&[
        ("q", q), ("fq", "type:GAME"), ("rows", "20"), ("start", "0"), ("wt", "json"), ("sort", "score desc"),
    ])
}

pub fn nintendo_hits(body: &Value) -> Vec<SourceHit> {
    body.pointer("/response/docs").and_then(Value::as_array).into_iter().flatten().filter_map(|doc| {
        let key = doc.get("fs_id").and_then(|v| v.as_str().map(String::from).or_else(|| v.as_u64().map(|n| n.to_string())))?;
        let title = doc.get("title").and_then(Value::as_str)?.trim().to_string();
        let mut out = Map::new();
        put_text(&mut out, "description", doc.get("excerpt").and_then(Value::as_str).map(plain));
        put_list(&mut out, "developers", names(doc.get("developer"), &[]));
        put_list(&mut out, "publishers", names(doc.get("publisher"), &[]));
        put_list(&mut out, "genres", names(doc.get("pretty_game_categories_txt"), &[]));
        let released = doc.get("dates_released_dts").and_then(|d| d.as_array().and_then(|a| a.first()).or(Some(d)))
            .and_then(Value::as_str).and_then(iso_day);
        put_text(&mut out, "releaseDate", released);
        let details = Value::Object(out);
        let cover = https(doc.get("image_url_sq_s").and_then(Value::as_str)).or_else(|| https(doc.get("image_url").and_then(Value::as_str)));
        Some(SourceHit { year: year_of(&details), key, title, cover, details })
    }).collect()
}

// GOG: catalog search, product and v2 game pages, as Playnite's GOG metadata add-on.

fn gog_locale(language: &str) -> &'static str {
    match language.split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "it" | "italian" => "it-IT", "de" | "german" => "de-DE", "fr" | "french" => "fr-FR", "es" | "spanish" => "es-ES", "ru" | "russian" => "ru-RU",
        _ => "en-US",
    }
}

fn gog_search(http: &reqwest::Client, query: &str, language: &str) -> reqwest::RequestBuilder {
    http.get("https://catalog.gog.com/v1/catalog").query(&[
        ("limit", "20"), ("locale", gog_locale(language)), ("query", &format!("like:{query}")), ("order", "desc:score"), ("productType", "in:game,pack"),
    ])
}

pub fn gog_hits(body: &Value) -> Vec<SourceHit> {
    body.get("products").and_then(Value::as_array).into_iter().flatten().filter_map(|p| {
        let key = p.get("id").and_then(|v| v.as_str().map(String::from).or_else(|| v.as_u64().map(|n| n.to_string())))?;
        let title = p.get("title").and_then(Value::as_str)?.trim().to_string();
        let mut out = Map::new();
        put_list(&mut out, "developers", names(p.get("developers"), &["name"]));
        put_list(&mut out, "publishers", names(p.get("publishers"), &["name"]));
        put_list(&mut out, "genres", names(p.get("genres"), &["name"]));
        put_text(&mut out, "releaseDate", p.get("releaseDate").and_then(Value::as_str).and_then(iso_day));
        // GOG's rating is out of 50.
        put_score(&mut out, "userScore", p.get("reviewsRating").and_then(Value::as_f64).map(|r| r * 2.0));
        let details = Value::Object(out);
        let cover = https(p.get("coverVertical").and_then(Value::as_str));
        Some(SourceHit { year: year_of(&details), key, title, cover, details })
    }).collect()
}

fn gog_description(field: &Value) -> Option<String> {
    let description = plain(field.as_str()?);
    let mut cleaned = String::new();
    for paragraph in description.split("\n\n").filter(|paragraph| !paragraph.is_empty()) {
        // GOG sometimes leaves an untranslated feature key as an entire list item.
        if paragraph.strip_prefix("product_feature_")
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())) {
            continue;
        }
        if !cleaned.is_empty() { cleaned.push_str("\n\n"); }
        cleaned.push_str(paragraph);
    }
    (!cleaned.is_empty()).then_some(cleaned)
}

pub fn gog_details(product: Option<&Value>, game: Option<&Value>) -> Value {
    let mut out = Map::new();
    let description = [
        product.and_then(|product| product.pointer("/description/full")),
        product.and_then(|product| product.pointer("/description/lead")),
        game.and_then(|game| game.get("description")),
        game.and_then(|game| game.get("overview")),
    ].into_iter().flatten().find_map(gog_description);
    put_text(&mut out, "description", description);
    if let Some(product) = product {
        put_text(&mut out, "releaseDate", product.get("release_date").and_then(Value::as_str).and_then(iso_day));
    }
    if let Some(game) = game {
        let embedded = game.get("_embedded");
        if let Some(embedded) = embedded {
            put_list(&mut out, "developers", names(embedded.get("developers"), &["name"]));
            put_list(&mut out, "publishers", names(embedded.get("publisher"), &["name"]));
            put_list(&mut out, "genres", names(embedded.get("tags"), &["name"]));
            put_list(&mut out, "features", names(embedded.get("features"), &["name"]));
            put_text(&mut out, "releaseDate", embedded.pointer("/product/globalReleaseDate").and_then(Value::as_str).and_then(iso_day));
        }
    }
    Value::Object(out)
}

// Epic: the store's search, and the product page content, as Playnite's Epic library.

const EPIC_SEARCH_HOST: &str = "store.epicgames.com";
const EPIC_SEARCH_PAUSE: Duration = Duration::from_secs(60);
static EPIC_SEARCH_PAUSED_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

async fn epic_automatic_search(title: &str, language: &str) -> Option<Vec<SourceHit>> {
    // Let explicit association searches try the store even during a background pause.
    if EPIC_SEARCH_PAUSED_UNTIL.lock().unwrap_or_else(|error| error.into_inner())
        .is_some_and(|until| until > Instant::now()) {
        return None;
    }
    search("epic", title, language).await.ok()
}

async fn epic_enrich_hit(hit: &SourceHit, language: &str) -> Value {
    let Ok(http) = client() else { return hit.details.clone() };
    let locale = epic_locale(language);
    let key = &hit.key;
    let Ok(content) = json_of(http.get(format!("https://store-content.ak.epicgames.com/api/{locale}/content/products/{key}"))).await
        else { return hit.details.clone() };
    merge(epic_content(&content), hit.details.clone())
}

fn epic_locale(language: &str) -> &'static str {
    match gog_locale(language) { "it-IT" => "it", "de-DE" => "de", "fr-FR" => "fr", "es-ES" => "es-ES", "ru-RU" => "ru", _ => "en-US" }
}

const EPIC_SEARCH: &str = "query searchStoreQuery($keywords: String, $locale: String, $country: String!) {
  Catalog { searchStore(keywords: $keywords, locale: $locale, country: $country, category: \"games/edition/base\", count: 20) {
    elements { title description releaseDate productSlug urlSlug developerDisplayName publisherDisplayName
      seller { name } keyImages { type url } tags { name groupName }
      catalogNs { mappings(pageType: \"productHome\") { pageSlug } } }
  } }
}";

fn epic_search(http: &reqwest::Client, query: &str, language: &str) -> reqwest::RequestBuilder {
    let country = match epic_locale(language) { "it" => "IT", "de" => "DE", "fr" => "FR", "es-ES" => "ES", "ru" => "RU", _ => "US" };
    http.post("https://store.epicgames.com/graphql").header("Content-Type", "application/json")
        .json(&json!({ "query": EPIC_SEARCH, "variables": { "keywords": query, "locale": epic_locale(language), "country": country } }))
}

pub fn epic_hits(body: &Value) -> Vec<SourceHit> {
    body.pointer("/data/Catalog/searchStore/elements").and_then(Value::as_array).into_iter().flatten().filter_map(|e| {
        let key = e.pointer("/catalogNs/mappings/0/pageSlug").and_then(Value::as_str)
            .or_else(|| e.get("productSlug").and_then(Value::as_str).map(|s| s.trim_end_matches("/home")))
            .or_else(|| e.get("urlSlug").and_then(Value::as_str))?.to_string();
        let title = e.get("title").and_then(Value::as_str)?.trim().to_string();
        let mut out = Map::new();
        put_text(&mut out, "description", e.get("description").and_then(Value::as_str).map(plain));
        put_list(&mut out, "developers", names(e.get("developerDisplayName"), &[]));
        put_list(&mut out, "publishers", names(e.get("publisherDisplayName").or_else(|| e.pointer("/seller/name")), &[]));
        let genres: Vec<Value> = e.get("tags").and_then(Value::as_array).into_iter().flatten()
            .filter(|tag| tag.get("groupName").and_then(Value::as_str) == Some("genre")).cloned().collect();
        put_list(&mut out, "genres", names(Some(&Value::Array(genres)), &["name"]));
        put_text(&mut out, "releaseDate", e.get("releaseDate").and_then(Value::as_str).and_then(iso_day));
        let details = Value::Object(out);
        let images = e.get("keyImages").and_then(Value::as_array).cloned().unwrap_or_default();
        let cover = ["OfferImageTall", "DieselStoreFrontTall", "Thumbnail"].iter().find_map(|kind| images.iter()
            .find(|i| i.get("type").and_then(Value::as_str) == Some(kind)).and_then(|i| https(i.get("url").and_then(Value::as_str))));
        Some(SourceHit { year: year_of(&details), key, title, cover, details })
    }).collect()
}

pub fn epic_content(content: &Value) -> Value {
    let mut out = Map::new();
    let pages = content.get("pages").and_then(Value::as_array).cloned().unwrap_or_default();
    let page = pages.iter().find(|p| p.get("type").and_then(Value::as_str) == Some("productHome")).or(pages.first());
    let data = page.and_then(|p| p.get("data"));
    if let Some(about) = data.and_then(|d| d.get("about")) {
        put_text(&mut out, "description", about.get("description").or_else(|| about.get("shortDescription")).and_then(Value::as_str).map(plain));
        put_list(&mut out, "developers", names(about.get("developerAttribution"), &[]));
        put_list(&mut out, "publishers", names(about.get("publisherAttribution"), &[]));
    }
    if let Some(meta) = data.and_then(|d| d.get("meta")) {
        put_text(&mut out, "releaseDate", meta.get("releaseDate").and_then(Value::as_str).and_then(iso_day));
        put_list(&mut out, "developers", names(meta.get("developer"), &[]));
        put_list(&mut out, "publishers", names(meta.get("publisher"), &[]));
    }
    Value::Object(out)
}

// LaunchBox Games Database: its website's search results and game page. (Playnite's add-on
// downloads the whole database instead, which is far heavier.)

pub fn launchbox_hits(html: &str) -> Vec<SourceHit> {
    let mut hits = Vec::new();
    for part in html.split("/games/details/").skip(1) {
        let id: String = part.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        if id.is_empty() || !id.chars().next().is_some_and(|c| c.is_ascii_digit()) { continue; }
        let Some(close) = part.find('>') else { continue };
        let anchor = &part[close + 1..part.find("</a>").unwrap_or(part.len()).max(close + 1)];
        let tag = &part[..close];
        let title_attr = tag.split("title=\"").nth(1).and_then(|t| t.split('"').next()).map(plain);
        let heading = anchor.split("<h3").nth(1).or_else(|| anchor.split("<h2").nth(1))
            .and_then(|h| h.split_once('>')).map(|(_, rest)| plain(rest.split("</h").next().unwrap_or_default()));
        let title = heading.or(title_attr).unwrap_or_else(|| plain(anchor));
        let title = title.lines().next().unwrap_or_default().trim().to_string();
        if title.is_empty() || title.len() > 180 { continue; }
        let cover = anchor.split("src=\"").nth(1).and_then(|s| s.split('"').next()).and_then(|s| https(Some(s)));
        let year = plain(anchor).split(|c: char| !c.is_ascii_digit()).filter_map(|w| w.parse::<i32>().ok()).find(|y| (1950..2100).contains(y));
        let key = id.split('-').next().unwrap_or_default().to_string();
        let card = dom_query::Document::from(anchor);
        let platform = card.select(".cardTitle p").nodes().first().map(|node| node.text().trim().to_owned())
            .filter(|value| !value.is_empty() && value.len() <= 100);
        hits.push(SourceHit { key, title, year, cover, details: json!({ "platform": platform }) });
    }
    hits
}

/// The value written after a label on the page ("Developers", "Release Date"…).
fn labelled<'a>(text: &'a [String], labels: &[&str]) -> Option<&'a str> {
    text.iter().position(|line| labels.iter().any(|l| line.trim_end_matches(':').eq_ignore_ascii_case(l)))
        .and_then(|i| text.get(i + 1)).map(String::as_str)
}

async fn launchbox_archive_hits(title: &str) -> Option<Vec<SourceHit>> {
    let rows = crate::emulation_metadata::picker_archive_search(title).await?;
    if rows.is_empty() { return None; }
    Some(rows.into_iter().map(|record| SourceHit {
        key: format!("archive-{}", record.id), title: record.title, year: record.year.map(i32::from),
        cover: record.cover, details: json!({"platform": record.platform.as_ref()}),
    }).collect())
}

fn launchbox_archive_details(record: &crate::emulation_metadata::PickerArchiveGame) -> Value {
    let text = |value: &str| (!value.is_empty()).then(|| value.to_owned());
    let list = |value: &str| value.split(';').map(str::trim).filter(|item| !item.is_empty()).map(str::to_owned).collect();
    let mut page = Map::new();
    put_text(&mut page, "catalogTitle", Some(record.title.clone()));
    put_text(&mut page, "catalogPlatform", Some(record.platform.to_string()));
    put_text(&mut page, "description", text(&record.overview));
    put_list(&mut page, "developers", list(&record.developer));
    put_list(&mut page, "publishers", list(&record.publisher));
    put_list(&mut page, "genres", list(&record.genres));
    let date = record.release.get(..10).filter(|date| date.as_bytes().iter().enumerate()
        .all(|(at, byte)| if at == 4 || at == 7 { *byte == b'-' } else { byte.is_ascii_digit() }));
    put_text(&mut page, "releaseDate", date.and_then(text));
    if let Some(id) = record.steam_app_id { page.insert("catalogSteamApp".into(), json!(id)); }
    put_score(&mut page, "userScore", record.community_rating.parse::<f64>().ok()
        .filter(|score| (0.0..=5.0).contains(score)).map(|score| score * 20.0));
    put_videos(&mut page, catalog_youtube(&record.video, None).into_iter().collect());
    for (&field, media) in &record.media {
        if field == "cover" { put_text(&mut page, field, media.first().cloned()); }
        else { put_list(&mut page, field, media.clone()); }
    }
    Value::Object(page)
}

async fn launchbox_matching_web_id(http: &Client, record: &crate::emulation_metadata::PickerArchiveGame) -> Option<String> {
    launchbox_web_id(http, &record.title, &record.platform, record.year.map(i32::from)).await
}

async fn launchbox_web_id(http: &Client, title: &str, platform: &str, year: Option<i32>) -> Option<String> {
    let exact_title = same_title(title);
    let platform_matches = |online: &str| online.eq_ignore_ascii_case(platform)
        || crate::emulation_metadata::exact_console(online).is_some_and(|id|
            crate::emulation_metadata::exact_console(platform) == Some(id) || platform.eq_ignore_ascii_case(id));
    let mut matches = launchbox_html_search(http, title).await.ok()?.into_iter().filter(|hit|
        same_title(&hit.title) == exact_title && hit.details.get("platform").and_then(Value::as_str).is_some_and(platform_matches)
            && hit.year.zip(year).is_none_or(|(web, archive)| web == archive));
    let first = matches.next()?;
    matches.next().is_none().then_some(first.key)
}

async fn launchbox_web_details(http: &Client, id: &str, title: &str) -> Result<Value, String> {
    if numeric_catalog_id(id).is_none() { return Err(UNAVAILABLE.into()); }
    let (details, gallery) = futures::join!(
        html_of(http.get(format!("https://gamesdb.launchbox-app.com/games/details/{id}"))),
        html_of(http.get(format!("https://gamesdb.launchbox-app.com/games/images/{id}"))),
    );
    let details = details.unwrap_or_default();
    let mut page = launchbox_details(&details);
    let images = gallery.map(|html| launchbox_images(&html, title, true)).unwrap_or_else(|_| json!({}));
    if let Some(cover) = images.get("cover") { page["cover"] = cover.clone(); }
    page = merge(page, images);
    page = merge(page, launchbox_images(&details, title, false));
    if page.as_object().is_some_and(Map::is_empty) { Err(UNAVAILABLE.into()) } else { Ok(page) }
}

/// Games found by the LaunchBox Games Database search, for the artwork picker's own LaunchBox source.
pub(crate) async fn launchbox_search(title: &str) -> Result<Vec<SourceHit>, String> {
    if art_match::search_title(title).is_empty() { return Ok(Vec::new()); }
    if let Some(hits) = launchbox_archive_hits(title).await { return Ok(hits); }
    if crate::isolated_data_dir().is_some() { return Ok(Vec::new()); }
    launchbox_html_search(&client()?, title).await
}

async fn launchbox_html_search(http: &Client, title: &str) -> Result<Vec<SourceHit>, String> {
    let results = html_of(http.get(format!(
        "https://gamesdb.launchbox-app.com/games/results/{}", encode(title),
    ))).await?;
    let mut ids = std::collections::HashSet::new();
    Ok(launchbox_hits(&results).into_iter()
        // Andrea, 11 Dec: no limit on the games shown; LaunchBox itself answers with at most about fifty.
        .filter(|hit| numeric_catalog_id(&hit.key).is_some() && ids.insert(hit.key.clone())).collect())
}

/// Every gallery image of one LaunchBox game, grouped as cover, background, logo and screenshots.
/// The gallery labels each image with the catalog title, so that title is read from the game page.
type LaunchBoxGallery = std::collections::BTreeMap<&'static str, Vec<LaunchBoxImage>>;

pub(crate) async fn launchbox_emulation_gallery(title: &str, console: &str) -> Result<LaunchBoxGallery, String> {
    if crate::isolated_data_dir().is_some() { return Ok(LaunchBoxGallery::new()); }
    let http = client()?;
    if let Some(id) = launchbox_web_id(&http, title, console, None).await {
        return launchbox_web_gallery(&http, &id).await;
    }
    Ok(LaunchBoxGallery::new())
}

pub(crate) async fn launchbox_gallery(id: &str, requested: &'static str) -> Result<LaunchBoxGallery, String> {
    if let Some(id) = crate::emulation_metadata::picker_archive_id(id) {
        let mut record = crate::emulation_metadata::picker_archive_game(id).await.ok_or(UNAVAILABLE)?;
        if let Some(urls) = record.media.remove(requested) {
            let images = urls.into_iter().map(|url| LaunchBoxImage { url, size: None, rank: 0 }).collect();
            return Ok([(requested, images)].into());
        }
        if crate::isolated_data_dir().is_none() {
            let http = client()?;
            if let Some(web_id) = launchbox_matching_web_id(&http, &record).await {
                return launchbox_web_gallery(&http, &web_id).await;
            }
        }
        return Ok(LaunchBoxGallery::new());
    }
    launchbox_web_gallery(&client()?, id).await
}

async fn launchbox_web_gallery(http: &Client, id: &str) -> Result<LaunchBoxGallery, String> {
    numeric_catalog_id(id).ok_or(UNAVAILABLE)?;
    let details = launchbox_details(&html_of(http.get(format!("https://gamesdb.launchbox-app.com/games/details/{id}"))).await?);
    let title = details["catalogTitle"].as_str().ok_or(UNAVAILABLE)?.to_owned();
    let gallery = html_of(http.get(format!("https://gamesdb.launchbox-app.com/games/images/{id}"))).await?;
    Ok(launchbox_image_entries(&gallery, &title, true))
}

fn launchbox_image_url(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    let extension = url.path().rsplit_once('.')?.1.to_ascii_lowercase();
    (url.scheme() == "https" && url.host_str() == Some("images.launchbox-app.com") && url.port().is_none()
        && url.username().is_empty() && url.password().is_none()
        && matches!(extension.as_str(), "jpg" | "jpeg" | "png" | "webp")).then(|| url.to_string())
}

fn tag_end(fragment: &str) -> Option<usize> {
    let mut quote = None;
    for (index, ch) in fragment.char_indices() {
        if let Some(delimiter) = quote {
            if ch == delimiter { quote = None; }
        } else if matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if ch == '>' {
            return Some(index);
        }
    }
    None
}

pub(crate) struct LaunchBoxImage {
    pub(crate) url: String,
    pub(crate) size: Option<(u32, u32)>,
    rank: u64,
}

fn launchbox_image_entries(html: &str, title: &str, full_size: bool) -> std::collections::BTreeMap<&'static str, Vec<LaunchBoxImage>> {
    use crate::artwork_providers::{attribute, dimensions};
    let title = title.trim().to_lowercase();
    let prefix = format!("{title} - ");
    let (element, label, address) = if full_size { ("<a ", "data-title", "href") } else { ("<img ", "alt", "src") };
    let mut images: std::collections::BTreeMap<&str, Vec<LaunchBoxImage>> = Default::default();
    for (index, marker) in html.match_indices(element) {
        let fragment = &html[index + marker.len()..];
        let Some(end) = tag_end(fragment) else { continue; };
        let tag = &fragment[..end];
        if full_size && attribute(tag, "data-gallery") != Some("gallery") { continue; }
        let Some(label) = attribute(tag, label).map(|name| plain(name).to_lowercase()) else { continue; };
        let Some(kind) = label.strip_prefix(&prefix) else { continue; };
        let field = if kind.starts_with("box - front image") || kind.starts_with("box - front (") { "cover" }
            else if kind.starts_with("fanart - background") { "background" }
            else if kind.starts_with("clear logo") { "logo" }
            else if kind.starts_with("screenshot - ") { "screenshots" }
            else { continue; };
        let Some(url) = attribute(tag, address).and_then(launchbox_image_url) else { continue; };
        let size = attribute(tag, "data-footer").and_then(dimensions).or_else(|| dimensions(kind));
        let rank = size.map_or(0, |(w,h)| {
            let area = u64::from(w) * u64::from(h);
            if field == "cover" && (w > h || h > 4096) { 0 } else { area }
        });
        let field_images = images.entry(field).or_default();
        if !field_images.iter().any(|existing| existing.url == url) {
            field_images.push(LaunchBoxImage { url, size, rank });
        }
    }
    for items in images.values_mut() {
        items.sort_by_key(|image| std::cmp::Reverse(image.rank));
    }
    images
}

fn launchbox_images(html: &str, title: &str, full_size: bool) -> Value {
    let mut out = Map::new();
    for (field, items) in launchbox_image_entries(html, title, full_size) {
        if field == "cover" {
            put_text(&mut out, "cover", items.into_iter().next().map(|image| image.url));
        } else {
            put_list(&mut out, field, items.into_iter().map(|image| image.url).collect());
        }
    }
    Value::Object(out)
}

fn catalog_youtube(raw: &str, title: Option<String>) -> Option<Value> {
    let raw = raw.replace("&amp;", "&");
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    if url.scheme() != "https" || url.port().is_some() || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let id = match url.host_str()? {
        "youtu.be" => url.path().strip_prefix('/')?.to_owned(),
        "www.youtube.com" | "youtube.com" | "m.youtube.com" if url.path() == "/watch" => {
            let mut ids = url.query_pairs().filter_map(|(key, value)| (key == "v").then_some(value));
            let id = ids.next()?.into_owned();
            if ids.next().is_some() { return None; }
            id
        }
        "www.youtube.com" | "youtube.com" | "m.youtube.com" => url.path().strip_prefix("/embed/")
            .or_else(|| url.path().strip_prefix("/shorts/"))?.to_owned(),
        _ => return None,
    };
    youtube_video(&id, title)
}

fn launchbox_videos(html: &str) -> Vec<Value> {
    use crate::artwork_providers::attribute;
    html.split("<dt").skip(1).filter_map(|field| {
        let (heading, tail) = field.split_once("</dt>")?;
        let (_, label) = heading.split_once('>')?;
        let label = plain(label).to_ascii_lowercase();
        if !matches!(label.as_str(), "video" | "trailer") { return None; }
        let (_, definition) = tail.split_once("<dd")?;
        definition.split_once("</dd>").map(|(value, _)| value)
    }).flat_map(|definition| {
        definition.split("<a ").skip(1).filter_map(|part| {
            let (tag, text) = part.split_once('>')?;
            let url = attribute(tag, "href")?;
            let title = text.split_once("</a>").map(|(name, _)| plain(name))
                .filter(|name| !name.starts_with("https://"));
            catalog_youtube(url, title)
        })
    }).collect()
}

pub fn launchbox_details(html: &str) -> Value {
    let mut out = Map::new();
    let document = dom_query::Document::from(html);
    if let Some(heading) = document.select("main h1").nodes().first() {
        put_text(&mut out, "catalogTitle", Some(heading.text().trim().to_owned()));
    }
    let meta = |name: &str| html.split(&format!("{name}\" content=\"")).nth(1).and_then(|s| s.split('"').next()).map(plain);
    put_text(&mut out, "cover", meta("og:image").as_deref().and_then(launchbox_image_url));
    let body = html.split("<body").nth(1).unwrap_or(html);
    let lines: Vec<String> = plain(&body.replace("</td>", "</td><br>").replace("</dt>", "</dt><br>").replace("</dd>", "</dd><br>").replace("</span>", "</span><br>")
        .replace("</h3>", "</h3><br>").replace("</label>", "</label><br>")).split("\n\n").map(str::to_owned).collect();
    let overview = labelled(&lines, &["Overview", "Description"]).map(str::to_owned).filter(|t| t.len() > 40);
    put_text(&mut out, "description", overview.or_else(|| meta("og:description")).or_else(|| meta("name=\"description")));
    let split = |text: Option<&str>| text.map(|t| t.split([',', ';']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()).unwrap_or_default();
    put_list(&mut out, "developers", split(labelled(&lines, &["Developers", "Developer"])));
    put_list(&mut out, "publishers", split(labelled(&lines, &["Publishers", "Publisher"])));
    put_list(&mut out, "genres", split(labelled(&lines, &["Genres", "Genre"])));
    put_text(&mut out, "releaseDate", labelled(&lines, &["Release Date", "Released"]).and_then(english_date));
    put_text(&mut out, "catalogPlatform", labelled(&lines, &["Platform"]).map(str::to_owned));
    if let Some(app) = html.split("href=\"https://store.steampowered.com/app/").skip(1)
        .filter_map(|tail| tail.split('"').next()).find_map(|tail| steam_catalog_link(&format!("https://store.steampowered.com/app/{tail}"))) {
        out.insert("catalogSteamApp".into(), json!(app));
    }
    // The community rating is out of 5 stars.
    put_score(&mut out, "userScore", labelled(&lines, &["Community Rating", "Rating"])
        .and_then(|r| r.split_whitespace().next()?.parse::<f64>().ok()).filter(|r| *r <= 5.0).map(|r| r * 20.0));
    put_videos(&mut out, launchbox_videos(html));
    Value::Object(out)
}

pub(crate) fn includes_console(page: &Value, console: &str) -> bool {
    page.get("catalogPlatforms").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str)
        .chain(page.get("catalogPlatform").and_then(Value::as_str))
        .any(|platform| crate::emulation_metadata::exact_console(platform) == Some(console))
}

fn steam_catalog_link(raw: &str) -> Option<u32> {
    let url = reqwest::Url::parse(raw).ok()?;
    if url.scheme() != "https" || url.host_str() != Some("store.steampowered.com") || url.port().is_some()
        || !url.username().is_empty() || url.password().is_some() { return None; }
    url.path().strip_prefix("/app/")?.split('/').next()?.parse().ok().filter(|id| *id != 0)
}

// Wikipedia: the English article's introduction and its video game infobox.

pub fn wikipedia_hits(body: &Value) -> Vec<SourceHit> {
    body.pointer("/query/search").and_then(Value::as_array).into_iter().flatten().filter_map(|hit| {
        let key = hit.get("pageid")?.as_u64()?.to_string();
        let title = hit.get("title").and_then(Value::as_str)?.trim().to_string();
        let snippet = hit.get("snippet").and_then(Value::as_str).map(plain).unwrap_or_default();
        let year = snippet.split(|c: char| !c.is_ascii_digit()).filter_map(|w| w.parse::<i32>().ok()).find(|y| (1970..2100).contains(y));
        Some(SourceHit { key, title, year, cover: None, details: json!({}) })
    }).collect()
}

/// A wikitext value as plain entries: links by their text, templates like {{ubl|A|B}} and
/// {{plainlist|* A * B}} split, references and comments dropped.
fn wiki_values(raw: &str) -> Vec<String> {
    let mut text = raw.to_string();
    for (open, close) in [("<!--", "-->"), ("<ref", "</ref>")] {
        while let Some(start) = text.find(open) {
            let end = text[start..].find(close).map(|e| start + e + close.len())
                .or_else(|| text[start..].find("/>").map(|e| start + e + 2)).unwrap_or(text.len());
            text.replace_range(start..end, "");
        }
    }
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '[' if chars.peek() == Some(&'[') => { chars.next(); let mut link = String::new();
                while let Some(c) = chars.next() { if c == ']' && chars.peek() == Some(&']') { chars.next(); break; } link.push(c); }
                out.push_str(link.rsplit('|').next().unwrap_or_default()); }
            '{' | '}' if chars.peek() == Some(&c) => { chars.next(); out.push('|'); }
            '*' | '\n' => out.push('|'),
            _ => out.push(c),
        }
    }
    let skip = ["ubl", "unbulleted list", "plainlist", "plain list", "flatlist", "hlist", "vgrelease", "video game release", "collapsible list", "nowrap", "start date", "release date", "efn", "ill"];
    plain(&out.replace("<br>", "|").replace("<br/>", "|").replace("<br />", "|")).split(['|', ',']).map(str::trim)
        .filter(|v| !v.is_empty() && !v.contains('=') && !skip.iter().any(|s| v.eq_ignore_ascii_case(s)))
        .map(|v| v.trim_matches(['\'', '"', ',']).trim().to_string()).filter(|v| !v.is_empty()).collect()
}

fn infobox_field(wikitext: &str, names: &[&str]) -> Option<String> {
    let start = wikitext.to_ascii_lowercase().find("{{infobox video game")?;
    let infobox = &wikitext[start..];
    let mut lines = infobox.split("\n|").skip(1);
    lines.find_map(|line| {
        let (key, value) = line.split_once('=')?;
        names.iter().any(|n| key.trim().eq_ignore_ascii_case(n)).then(|| value.to_string())
    })
}

pub fn wikipedia_details(page: &Value) -> Value {
    let mut out = Map::new();
    put_text(&mut out, "description", page.get("extract").and_then(Value::as_str).map(|t| t.trim().to_string()));
    let wikitext = page.pointer("/revisions/0/slots/main/*").or_else(|| page.pointer("/revisions/0/*")).and_then(Value::as_str).unwrap_or_default();
    for (field, keys) in [("developers", &["developer"][..]), ("publishers", &["publisher"][..]), ("genres", &["genre"][..])] {
        put_list(&mut out, field, infobox_field(wikitext, keys).map(|v| wiki_values(&v)).unwrap_or_default());
    }
    let released = infobox_field(wikitext, &["released", "release"]).and_then(|raw| {
        let lower = raw.to_ascii_lowercase();
        if let Some(i) = lower.find("start date") {
            let parts: Vec<u32> = raw[i..].split(['|', '}']).skip(1).take(3).filter_map(|p| p.trim().parse().ok()).collect();
            return match parts.as_slice() {
                [y, m, d] => Some(format!("{y}-{m:02}-{d:02}")),
                [y, m] => Some(format!("{y}-{m:02}")),
                [y] => Some(y.to_string()),
                _ => None,
            };
        }
        wiki_values(&raw).iter().find_map(|v| english_date(v).filter(|d| d.len() > 4)).or_else(|| english_date(&raw))
    });
    put_text(&mut out, "releaseDate", released);
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_media_merges_steam_without_losing_native_choices() {
        let mut game = json!({"trailer":"https://store.example/native.mp4","description":"Native description",
            "videos":[{"url":"https://store.example/preferred.mp4"},{"url":"https://video.akamai.steamstatic.com/trailer.mpd"}]});
        let steam = json!({"trailer":"https://video.akamai.steamstatic.com/trailer.mpd",
            "videos":[{"url":"https://video.akamai.steamstatic.com/trailer.mpd","title":"Steam trailer"}]});
        add_steam_videos(&mut game, &steam);
        add_steam_videos(&mut game, &steam);
        assert_eq!(game["description"], "Native description");
        assert_eq!(game["trailer"], steam["trailer"]);
        assert_eq!(game["videos"].as_array().unwrap().len(), 3);
        assert_eq!(game["videos"][1]["url"], "https://store.example/preferred.mp4");
        assert_eq!(game["videos"][2]["url"], "https://store.example/native.mp4");

        let epic = json!({"releaseDate":"2021-12-16","publishers":["Square Enix"]});
        assert_eq!(steam_reference_score(&epic, &json!({"releaseDate":"2022-06-17","publishers":["Square Enix"]})), 2);
        assert_eq!(steam_reference_score(&epic, &json!({"releaseDate":"2022-06-17","publishers":["Different publisher"]})), 0);
    }

    #[test]
    fn launchbox_waits_follow_retry_after_within_bounds() {
        use std::time::Duration;
        assert_eq!(retry_after(None), LAUNCHBOX_PAUSE);
        assert_eq!(retry_after(Some("5")), Duration::from_secs(5));
        assert_eq!(retry_after(Some("0")), Duration::from_secs(2));
        assert_eq!(retry_after(Some("3600")), Duration::from_secs(20));
        assert_eq!(retry_after(Some("Wed, 21 Oct 2026 07:28:00 GMT")), LAUNCHBOX_PAUSE);
    }

    /// Andrea, 21 Dec: «Crash Bandicoot 4» from Battle.net opened an empty page. Steam has it only as
    /// «Crash Bandicoot™ 4: It’s About Time», which the full-title rule refused.
    #[test]
    fn a_store_game_listed_without_its_subtitle_finds_its_steam_page() {
        let crash = "Crash Bandicoot™ 4: It’s About Time";
        assert_eq!(steam_title_rank("Crash Bandicoot 4", crash), 1);
        assert_eq!(steam_title_rank("Crash Bandicoot 4: It's About Time", crash), 2);
        assert_eq!(steam_title_rank("Crash Bandicoot", crash), 0);
        assert_eq!(steam_title_rank("Call of Duty", "Call of Duty®: Black Ops 4"), 0);
        assert_eq!(steam_title_rank("Call of Duty: Black Ops 4", "Call of Duty®: Black Ops 4"), 2);
        assert_eq!(steam_title_rank("STAR WARS Jedi: Fallen Order™", "STAR WARS Jedi: Fallen Order"), 2);
        assert_eq!(steam_title_rank("Diablo IV", "Diablo® IV"), 2);
        assert_eq!(steam_title_rank("Overwatch 2", "Overwatch® 2"), 2);
        // An edition is never Steam's page for the plain game, as before.
        assert_eq!(steam_title_rank("Control", "Control Ultimate Edition"), 0);
    }

    #[tokio::test]
    async fn steam_page_for_a_subtitled_title_is_verified_and_never_guessed_between_two() {
        const CRASH: &str = "Crash Bandicoot™ 4: It’s About Time";
        // Steam's catalog as a table: app, title, kind.
        let catalog = |id: u32| async move {
            let (title, kind) = match id {
                1378990 => (CRASH, "game"),
                7 => ("Crash Bandicoot 4: Soundtrack", "music"),
                8 => ("Borderlands 3", "game"),
                9 => ("Borderlands 3: Bounty of Blood", "dlc"),
                10 => ("Tekken 8: First Round", "game"),
                11 => ("Tekken 8: Second Round", "game"),
                _ => return None,
            };
            Some(json!({ "steamCatalogType": kind, "steamCatalogTitle": title, "description": "text" }))
        };
        let found = |title: &'static str, ids: &'static [u32]| async move {
            let mut listed = Vec::new();
            for id in ids { listed.push((catalog(*id).await.unwrap()["steamCatalogTitle"].as_str().unwrap().to_owned(), *id)); }
            steam_match_among(title, &json!({}), listed, catalog).await.map(|(id, _)| id)
        };
        // Battle.net's name for the game, and Steam's only result for it.
        assert_eq!(found("Crash Bandicoot 4", &[1378990]).await, Ok(1378990));
        // A soundtrack sold under the game's name is not the game.
        assert_eq!(found("Crash Bandicoot 4", &[7, 1378990]).await, Ok(1378990));
        assert_eq!(found("Crash Bandicoot 4", &[7]).await, Err(Miss::NoMatch));
        // The game's own page is opened; its subtitled add-on is not even looked at.
        assert_eq!(found("Borderlands 3", &[9, 8]).await, Ok(8));
        // Two games that both add a subtitle: nothing says which one, so neither.
        assert_eq!(found("Tekken 8", &[10, 11]).await, Err(Miss::NoMatch));
        assert_eq!(found("Crash Bandicoot", &[1378990]).await, Err(Miss::NoMatch));
    }

    #[tokio::test]
    async fn a_catalog_that_never_answers_costs_only_its_own_time() {
        let never = within_budget(Duration::from_millis(30), std::future::pending::<Result<Value, Miss>>());
        let quick = within_budget(Duration::from_millis(30), async { Ok::<_, Miss>(json!({ "description": "text" })) });
        let refused = within_budget(Duration::from_millis(30), async { Err::<Value, _>(Miss::Failed) });
        let started = Instant::now();
        let (never, quick, refused) = futures::join!(never, quick, refused);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(never, Err(Miss::Timeout));
        assert_eq!(quick.unwrap()["description"], "text");
        assert_eq!(refused, Err(Miss::Failed));
    }

    #[test]
    fn a_page_without_a_description_says_why_with_one_code() {
        use crate::failure::Code;
        let all = [("steam", Miss::NoMatch), ("igdb", Miss::NoMatch), ("ign", Miss::NoMatch), ("launchbox", Miss::NoMatch)];
        assert_eq!(details_miss(&all), (Code::DetailsNoMatch,
            "steam: no match, igdb: no match, ign: no match, launchbox: no match".into()));
        assert_eq!(details_miss(&[("steam", Miss::NoMatch), ("igdb", Miss::Failed)]).0, Code::DetailsSourceFailed);
        let slow = details_miss(&[("steam", Miss::Failed), ("launchbox", Miss::Timeout)]);
        assert_eq!(slow, (Code::DetailsTimeout, "steam: not read, launchbox: timeout".into()));
        assert_eq!(details_miss(&[]).0, Code::DetailsNoMatch);
    }

    #[tokio::test]
    async fn launchbox_waiter_respects_retry_after_received_while_waiting() {
        use tokio::time::Instant;
        let gate = LaunchBoxGate::new();
        let gap = Duration::from_millis(40);
        let budget = Duration::from_secs(2);
        assert!(gate.turn(gap, budget, || true).await.unwrap());

        let mut second = std::pin::pin!(gate.turn(gap, budget, || true));
        assert!(futures::poll!(second.as_mut()).is_pending());
        let pause = Duration::from_millis(120);
        let earliest = Instant::now() + pause;
        gate.pause(pause);

        assert!(second.await.unwrap());
        assert!(Instant::now() >= earliest);
    }

    #[tokio::test]
    async fn launchbox_simultaneous_starts_are_ordered_and_spaced() {
        use tokio::time::Instant;
        let gate = LaunchBoxGate::new();
        let gap = Duration::from_millis(35);
        let budget = Duration::from_secs(2);
        gate.pause(gap);
        let start = || async {
            assert!(gate.turn(gap, budget, || true).await.unwrap());
            Instant::now()
        };
        let (first, second, third) = tokio::join!(biased; start(), start(), start());
        for (earlier, later) in [(first, second), (second, third)] {
            assert!(later >= earlier + gap - Duration::from_millis(2));
        }
    }

    #[tokio::test]
    async fn launchbox_turn_budget_counts_time_in_queue() {
        let gate = LaunchBoxGate::new();
        let gap = Duration::from_millis(30);
        gate.pause(Duration::from_secs(1));
        let mut waiting = std::pin::pin!(gate.turn(gap, Duration::from_secs(3), || true));
        assert!(futures::poll!(waiting.as_mut()).is_pending());

        let short = gate.turn(gap, Duration::from_millis(30), || true);
        let result = tokio::time::timeout(Duration::from_millis(500), short).await.unwrap();
        assert_eq!(result, Err(UNAVAILABLE.into()));
        assert!(futures::poll!(waiting.as_mut()).is_pending());
    }

    #[tokio::test]
    async fn launchbox_superseded_query_relinquishes_its_pending_turn() {
        let gate = LaunchBoxGate::new();
        let gap = Duration::from_millis(45);
        let budget = Duration::from_secs(2);
        let latest = AtomicU64::new(1);
        gate.pause(gap);
        let mut outdated = std::pin::pin!(gate.turn(gap, budget, || latest.load(Ordering::Acquire) == 1));
        assert!(futures::poll!(outdated.as_mut()).is_pending());
        latest.store(2, Ordering::Release);

        assert!(!outdated.await.unwrap());
        let current = futures::poll!(std::pin::pin!(gate.turn(gap, budget, || latest.load(Ordering::Acquire) == 2)));
        assert!(matches!(current, std::task::Poll::Ready(Ok(true))));
    }

    #[test]
    fn launchbox_titles_decode_numeric_and_named_entities() {
        assert_eq!(decode_entities("Uncharted 3: Drake&#x27;s Deception"), "Uncharted 3: Drake's Deception");
        assert_eq!(decode_entities("Collector&#39;s &amp; Friends&#X2122;"), "Collector's & Friends™");
        assert_eq!(decode_entities("Fish &amp;amp; Chips"), "Fish &amp; Chips");
        assert_eq!(decode_entities("A & B &unknown; &#xZZ; &"), "A & B &unknown; &#xZZ; &");
        let html = r#"<a href="/games/details/12345-uncharted-3"><h3>Uncharted 3: Drake&#x27;s Deception</h3> 2011</a>"#;
        assert_eq!(launchbox_hits(html)[0].title, "Uncharted 3: Drake's Deception");
    }

    #[test]
    fn verified_media_launchbox_identity_uses_visible_title_and_console() {
        let page = launchbox_details(r#"<main><h1>Game &amp; Friend</h1><dl><dt>Platform</dt>
            <dd>Sony Playstation 3</dd></dl><a href="https://store.steampowered.com/app/123/Game/">Steam</a></main>"#);
        assert_eq!(page["catalogTitle"], "Game & Friend");
        assert_eq!(page["catalogSteamApp"], 123);
        assert!(includes_console(&page, "ps3"));
        assert!(!includes_console(&page, "xbox360"));
        assert!(steam_catalog_link("https://store.steampowered.com.invalid/app/123").is_none());
    }

    #[test]
    fn launchbox_background_gallery_preserves_every_image() {
        let markup = (1..=35).map(|id| format!(
            r#"<a href="https://images.launchbox-app.com/{id}.jpg" data-gallery="gallery" data-title="Example - Fanart - Background Image">"#,
        )).collect::<Vec<_>>().join("\n");
        assert_eq!(launchbox_images(&markup, "Example", true)["background"].as_array().unwrap().len(), 35);
    }

    #[test]
    fn launchbox_exact_entry_uses_full_gallery_and_only_its_labeled_video() {
        let details = r#"<body>
            <dt>Wikipedia</dt><dd><a href="https://www.youtube.com/watch?v=wrong123456">Unrelated</a></dd>
            <dt class="label"> Video </dt><dd><a href="https://www.youtube.com/watch?v=ABk80zm2CUE">https://www.youtube.com/watch?v=ABk80zm2CUE</a></dd>
            <img src="https://images.launchbox-app.com/thumb.jpg" alt="Forza Horizon - Screenshot - Gameplay (null) - 1280x720">
        </body>"#;
        let gallery = r#"
            <a href="https://images.launchbox-app.com/small.jpg" data-gallery="gallery" data-title="Forza Horizon - Fanart - Background Image" data-footer="1280 x 720 JPEG</br><a data-gameimageid='34'>Edit</a>">
            <a href="https://images.launchbox-app.com/hero.jpg" data-gallery="gallery" data-title="Forza Horizon - Fanart - Background Image (World)" data-footer="3840 x 2160 JPEG</br><a data-gameimageid='35'>Edit</a>">
            <a href="https://images.launchbox-app.com/game.jpg" data-gallery="gallery" data-title="Forza Horizon - Screenshot - Gameplay Image">
            <a href="https://images.launchbox-app.com/logo.png" data-gallery="gallery" data-title="Forza Horizon - Clear Logo Image">
            <a href="https://images.launchbox-app.com/front.jpg" data-gallery="gallery" data-title="Forza Horizon - Box - Front Image (North America)">
            <a href="https://images.launchbox-app.com/sequel.jpg" data-gallery="gallery" data-title="Forza Horizon 5 - Screenshot - Gameplay Image">
            <a href="https://images.launchbox-app.com.attacker.invalid/fake.jpg" data-gallery="gallery" data-title="Forza Horizon - Screenshot - Gameplay Image">
        "#;
        let entries = launchbox_image_entries(gallery, "Forza Horizon", true);
        assert_eq!(entries["background"].iter().map(|image| image.size).collect::<Vec<_>>(),
            vec![Some((3840, 2160)), Some((1280, 720))]);
        let images = launchbox_images(gallery, "Forza Horizon", true);
        assert_eq!(images["background"], json!([
            "https://images.launchbox-app.com/hero.jpg", "https://images.launchbox-app.com/small.jpg"
        ]));
        assert_eq!(images["screenshots"], json!(["https://images.launchbox-app.com/game.jpg"]));
        assert_eq!(images["logo"], json!(["https://images.launchbox-app.com/logo.png"]));
        assert_eq!(images["cover"], "https://images.launchbox-app.com/front.jpg");
        let page = merge(merge(launchbox_details(details), images), launchbox_images(details, "Forza Horizon", false));
        assert_eq!(page["trailer"], "https://www.youtube.com/watch?v=ABk80zm2CUE");
        assert_eq!(page["videos"].as_array().unwrap().len(), 1);
        assert!(page["videos"][0].get("title").is_none());
        assert_eq!(page["screenshots"], json!(["https://images.launchbox-app.com/game.jpg"]));
    }

    #[test]
    fn igdb_matches_the_original_forza_horizon_without_crossing_to_another_release() {
        let rows = json!([
            { "id": 141503, "name": "Forza Horizon 5", "first_release_date": 1636416000 },
            { "id": 111318, "name": "Forza Horizon 4: Deluxe Edition", "first_release_date": 1538438400 },
            { "id": 3047, "name": "Forza Horizon", "first_release_date": 1350950400 },
        ]);
        let mut hits: Vec<_> = rows.as_array().unwrap().iter().filter_map(igdb_hit).collect();
        let original = igdb_match(&hits, "Forza Horizon").unwrap();
        assert_eq!(original.key, "3047");
        assert_eq!(original.year, Some(2012));
        assert_eq!(igdb_match(&hits, "Forza Horizon 5").unwrap().key, "141503");
        assert!(igdb_match(&hits, "Forza Horizon 4").is_none());
        hits.push(igdb_hit(&json!({"id":999, "name":"Forza Horizon"})).unwrap());
        assert!(igdb_match(&hits, "Forza Horizon").is_none());
    }

    #[test]
    fn igdb_reads_expanded_metadata_and_keeps_only_supported_media() {
        let record = json!({
            "id": 3047, "name": "Forza Horizon", "first_release_date": 1350950400,
            "summary": "<p>Open-road racing.</p>", "rating": 83.48, "aggregated_rating": 81.88,
            "cover_expanded": {"image_id": "cover_fixture"},
            "artworks_expanded": [{"image_id":"art_fixture"},{"image_id":"../../invalid"}],
            "screenshots_expanded": [{"image_id":"shot_fixture"},{"image_id":"shot_fixture"}],
            "game_modes_expanded": [{"name": "Single player"}], "genres_expanded": [{"name": "Racing"}],
            "involved_companies_expanded": [
                {"developer": true, "company_expanded": {"name": "Playground Games"}},
                {"publisher": true, "company_expanded": {"name": "Microsoft Studios"}}
            ],
            "videos_expanded": [{"video_id": "AbC012xy-_z", "name": "Trailer"},
                {"video_id": "AbC012xy-_z"}, {"video_id": "/not-an-id_"}, 123],
        });
        let page = igdb_page(&record);
        assert_eq!(page["description"], "Open-road racing.");
        assert_eq!(page["releaseDate"], "2012-10-23");
        assert_eq!(page["genres"], json!(["Racing"]));
        assert_eq!(page["features"], json!(["Single player"]));
        assert_eq!(page["developers"], json!(["Playground Games"]));
        assert_eq!(page["publishers"], json!(["Microsoft Studios"]));
        assert_eq!(page["userScore"], 83);
        assert!(page.get("metacritic").is_none());
        let host = "https://images.igdb.com/igdb/image/upload/t_original/";
        assert_eq!(page["cover"], format!("{host}cover_fixture.jpg"));
        assert_eq!(page["background"], json!([format!("{host}art_fixture.jpg")]));
        assert_eq!(page["screenshots"], json!([format!("{host}shot_fixture.jpg")]));
        assert_eq!(page["videos"], json!([{
            "url": "https://www.youtube.com/watch?v=AbC012xy-_z",
            "thumb": "https://i.ytimg.com/vi/AbC012xy-_z/hqdefault.jpg",
            "title": "Trailer"
        }]));
        assert_eq!(page["trailer"], page["videos"][0]["url"]);
        let channel = json!({"websites_expanded":[{"url":"https://www.youtube.com/@Forza"}]});
        assert!(igdb_page(&channel).get("trailer").is_none());
    }

    #[test]
    fn igdb_puts_the_trailer_before_the_material_about_the_game() {
        let record = json!({"videos_expanded": [
            {"video_id": "aaaaaaaaaaa", "name": "Dev Diary"},
            {"video_id": "bbbbbbbbbbb", "name": "Gameplay Video"},
            {"video_id": "ccccccccccc", "name": "Accolades Trailer"},
            {"video_id": "ddddddddddd", "name": "Trailer"},
            {"video_id": "eeeeeeeeeee", "name": "Launch Trailer"},
            {"video_id": "fffffffffff"},
        ]});
        let page = igdb_page(&record);
        let order: Vec<&str> = page["videos"].as_array().unwrap().iter()
            .map(|video| &video["url"].as_str().unwrap()[32..33]).collect();
        assert_eq!(order, ["e", "d", "b", "f", "a", "c"]);
        assert_eq!(page["trailer"], "https://www.youtube.com/watch?v=eeeeeeeeeee");
    }

    #[test]
    fn dates() {
        assert_eq!(iso_day("2015.05.19").as_deref(), Some("2015-05-19"));
        assert_eq!(iso_day("2015-05-19T00:00:00+0300").as_deref(), Some("2015-05-19"));
        assert_eq!(english_date("November 6, 2020").as_deref(), Some("2020-11-06"));
        assert_eq!(english_date("6 November 2020").as_deref(), Some("2020-11-06"));
        assert_eq!(english_date("Released in 2019").as_deref(), Some("2019"));
    }

    #[test]
    fn nintendo_docs() {
        let body = json!({"response":{"docs":[{"fs_id":"1234567","title":"Super Mario Odyssey","excerpt":"Explore <b>huge</b> kingdoms.","publisher":"Nintendo",
            "developer":"Nintendo EPD","pretty_game_categories_txt":["Platformer","Action"],"dates_released_dts":["2017-10-27T00:00:00Z"],
            "image_url_sq_s":"//fs-prod-cdn.nintendo-europe.com/media/images/sq.jpg"}]}});
        let hits = nintendo_hits(&body);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].key, "1234567");
        assert_eq!(hits[0].year, Some(2017));
        assert_eq!(hits[0].cover.as_deref(), Some("https://fs-prod-cdn.nintendo-europe.com/media/images/sq.jpg"));
        assert_eq!(hits[0].details, json!({"description":"Explore huge kingdoms.","developers":["Nintendo EPD"],"publishers":["Nintendo"],
            "genres":["Platformer","Action"],"releaseDate":"2017-10-27"}));
    }

    #[test]
    fn store_pages_keep_their_own_fields_and_take_the_rest() {
        let own = json!({ "description": "GOG text", "developers": [], "screenshots": ["https://gog/1.jpg"] });
        let steam = json!({ "description": "Steam text", "developers": ["Studio"], "screenshots": ["https://steam/1.jpg"],
            "videos": [{ "url": "https://v" }], "features": ["Single player"], "other": 1 });
        let page = fill(own, steam);
        assert_eq!(page["description"], "GOG text");
        assert_eq!(page["developers"], json!(["Studio"]));
        assert_eq!(page["screenshots"], json!(["https://gog/1.jpg"]));
        assert_eq!(page["videos"][0]["url"], "https://v");
        assert!(page.get("other").is_none());
        assert_eq!(same_title("Diablo® III"), same_title("diablo iii"));
        assert_eq!(same_title("Beyond Good & Evil"), "beyondgoodandevil");
        let game = json!({ "_embedded": { "screenshots": [
            { "_links": { "self": { "href": "https://images.gog-statics.com/abc_{formatter}.jpg" } } },
            { "_links": { "self": { "href": "javascript:alert(1)" } } } ] } });
        assert_eq!(gog_screenshot_urls(&game), vec!["https://images.gog-statics.com/abc.jpg".to_string()]);
    }

    #[test]
    fn store_metadata_priority_preserves_native_text_and_keeps_videos_together() {
        let native = json!({ "description": "Original store", "trailer": "https://native/trailer", "genres": [] });
        let steam = json!({ "description": "Steam", "developers": ["Studio"], "videos": [{"url":"https://steam/video"}] });
        let igdb = json!({ "genres": ["Action"], "developers": ["Someone else"], "releaseDate": "2019-08-27" });
        let ign = json!({ "genres": ["Adventure"], "screenshots": ["https://ign/screenshot"] });
        let launchbox = json!({ "screenshots": ["https://launchbox/screenshot"], "publishers": ["Publisher"] });
        let page = [steam, igdb, ign, launchbox].into_iter().fold(native, fill);
        assert_eq!(page["description"], "Original store");
        assert_eq!(page["developers"], json!(["Studio"]));
        assert_eq!(page["genres"], json!(["Action"]));
        assert_eq!(page["screenshots"], json!(["https://ign/screenshot"]));
        assert_eq!(page["publishers"], json!(["Publisher"]));
        assert_eq!(page["trailer"], "https://native/trailer");
        assert!(page.get("videos").is_none());
        assert_eq!(year_of(&page), Some(2019));
        assert_eq!(release_year("27 ago 2020"), Some(2020));
    }

    #[test]
    fn gog_catalog_and_pages() {
        let body = json!({"products":[{"id":"1207658924","title":"The Witcher 3","releaseDate":"2015.05.18","developers":["CD PROJEKT RED"],
            "publishers":["CD PROJEKT RED"],"genres":[{"name":"Role-playing"}],"reviewsRating":47,"coverVertical":"https://images.gog-statics.com/x.jpg"}]});
        let hits = gog_hits(&body);
        assert_eq!(hits[0].details["userScore"], 94);
        assert_eq!(hits[0].year, Some(2015));
        let product = json!({"description":{"lead":"Lead","full":"<p>Full</p><ul><li>product_feature_2099051765</li><li>text</li></ul>"},"release_date":"2015-05-19T00:00:00+0300"});
        let game = json!({"_embedded":{"developers":[{"name":"CD PROJEKT RED"}],"publisher":{"name":"CD PROJEKT"},"features":[{"name":"Single-player"}],"tags":[{"name":"RPG"}]}});
        let page = gog_details(Some(&product), Some(&game));
        assert_eq!(page["description"], "Full\n\ntext");
        assert_eq!(page["publishers"], json!(["CD PROJEKT"]));
        assert_eq!(page["features"], json!(["Single-player"]));
        assert_eq!(page["releaseDate"], "2015-05-19");
    }

    #[test]
    fn gog_description_uses_first_editorial_text() {
        let product = json!({"description":{"full":"<li>product_feature_2099051765</li>","lead":"A product_feature_1 reference."}});
        assert_eq!(gog_details(Some(&product), None)["description"], "A product_feature_1 reference.");
        let product = json!({"description":{"full":null,"lead":"<p>&nbsp;</p>"}});
        let game = json!({"description":"product_feature_12345","overview":"Overview"});
        assert_eq!(gog_details(Some(&product), Some(&game))["description"], "Overview");
        let game = json!({"description":{},"overview":"product_feature_12345"});
        assert!(gog_details(Some(&product), Some(&game)).get("description").is_none());
    }

    #[test]
    fn epic_search_and_content() {
        let body = json!({"data":{"Catalog":{"searchStore":{"elements":[{"title":"Alan Wake 2","description":"Horror","releaseDate":"2023-10-27T00:00:00.000Z",
            "developerDisplayName":"Remedy","publisherDisplayName":"Epic Games Publishing","catalogNs":{"mappings":[{"pageSlug":"alan-wake-2"}]},
            "tags":[{"name":"Horror","groupName":"genre"},{"name":"Windows","groupName":"platform"}],"keyImages":[{"type":"OfferImageTall","url":"https://cdn1.epicgames.com/x.jpg"}]}]}}}});
        let hits = epic_hits(&body);
        assert_eq!(hits[0].key, "alan-wake-2");
        assert_eq!(hits[0].details["genres"], json!(["Horror"]));
        let content = json!({"pages":[{"type":"productHome","data":{"about":{"description":"**Long** text","developerAttribution":"Remedy Entertainment"},"meta":{"releaseDate":"2023-10-27T00:00:00.000Z"}}}]});
        let page = epic_content(&content);
        assert_eq!(page["developers"], json!(["Remedy Entertainment"]));
        assert_eq!(page["releaseDate"], "2023-10-27");
    }

    #[test]
    fn launchbox_pages() {
        let results = r#"<div><a class="list-item" href="/games/details/2297-half-life-2"><img src="https://images.launchbox-app.com/c.jpg"><h3>Half-Life 2</h3><p>2004</p></a>
            <a href="/games/details/5000-portal"><h3>Portal</h3></a></div>"#;
        let hits = launchbox_hits(results);
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[0].key.as_str(), hits[0].title.as_str(), hits[0].year), ("2297", "Half-Life 2", Some(2004)));
        let page = r#"<html><head><meta property="og:description" content="Short."><meta property="og:image" content="https://images.launchbox-app.com/c.jpg"></head><body><table>
            <tr><td>Overview</td><td>Gordon Freeman returns to fight the Combine in City 17, in a much longer text here.</td></tr>
            <tr><td>Release Date</td><td>November 16, 2004</td></tr><tr><td>Developers</td><td>Valve</td></tr>
            <tr><td>Publishers</td><td>Valve, Sierra</td></tr><tr><td>Genres</td><td>Shooter; Action</td></tr>
            <tr><td>Community Rating</td><td>4.6 / 5</td></tr></table></body></html>"#;
        let details = launchbox_details(page);
        assert_eq!(details["cover"], "https://images.launchbox-app.com/c.jpg");
        assert_eq!(details["releaseDate"], "2004-11-16");
        assert_eq!(details["publishers"], json!(["Valve", "Sierra"]));
        assert_eq!(details["genres"], json!(["Shooter", "Action"]));
        assert_eq!(details["userScore"], 92);
        assert!(details["description"].as_str().unwrap().starts_with("Gordon"));
    }

    #[test]
    fn wikipedia_infobox() {
        let page = json!({"extract":"Hades is a roguelike game.","revisions":[{"slots":{"main":{"*":
            "{{Short description|x}}\n{{Infobox video game\n| title = Hades\n| developer = [[Supergiant Games]]\n| publisher = {{ubl|Supergiant Games|[[Private Division]]<ref>x</ref>}}\n| genre = [[Roguelike]], [[action role-playing game|Action RPG]]\n| released = {{Start date|2020|9|17}}\n}}\nText"}}}]});
        let found = wikipedia_details(&page);
        assert_eq!(found["developers"], json!(["Supergiant Games"]));
        assert_eq!(found["publishers"], json!(["Supergiant Games", "Private Division"]));
        assert_eq!(found["genres"], json!(["Roguelike", "Action RPG"]));
        assert_eq!(found["releaseDate"], "2020-09-17");
        assert_eq!(wikipedia_hits(&json!({"query":{"search":[{"pageid":123,"title":"Hades (video game)","snippet":"a 2020 game"}]}}))[0].year, Some(2020));
    }
}
