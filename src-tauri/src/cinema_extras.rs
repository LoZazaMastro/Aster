//! What a film's or a series' page shows beyond its add-on's own details: the people in it with
//! their faces, the critics' scores and the saga it belongs to. The public Wikidata APIs use IMDb
//! IDs, with no key or account; answers are kept for two weeks.

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};
use tokio::{sync::{Mutex, Semaphore}, time::Instant};
use serde_json::{json, Value};

const AGE: Duration = Duration::from_secs(14 * 24 * 3600);
const MAX_ANSWER: usize = 2 * 1024 * 1024;
const PEOPLE: usize = 160;
const LEGACY_PEOPLE_LIMIT: usize = 14;
const PEOPLE_CACHE_VERSION: u8 = 2;
const EMPTY_PEOPLE_AGE: Duration = Duration::from_secs(24 * 3600);
const CAST_ANSWER: usize = 256 * 1024;
const CAST_WAIT: Duration = Duration::from_secs(12);
const PARTS: usize = 40;
const TITLES: usize = 60;
const ROTTEN_TOMATOES: &str = "Q105584";
const METACRITIC: &str = "Q150248";
const LANGUAGES: [&str; 6] = ["en", "it", "fr", "de", "es", "ru"];
const QUERY_GAP: Duration = Duration::from_millis(400);
static QUERY_SLOTS: Semaphore = Semaphore::const_new(2);
static NEXT_QUERY: Mutex<Option<Instant>> = Mutex::const_new(None);
static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| reqwest::Client::builder()
    .user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (cinema details)"))
    .connect_timeout(Duration::from_secs(8)).build().ok());

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Person {
    /// The Wikidata entity, "Q…": what the person's own titles are asked by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    name: String,
    /// "director" or "cast".
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    character: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    photo: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Score {
    /// "rottenTomatoes" or "metacritic".
    source: String,
    /// Out of a hundred.
    value: u8,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Part {
    imdb: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    year: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    release_date: Option<String>,
    /// A series rather than a film: its page is asked for as one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    series: bool,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Saga {
    name: String,
    parts: Vec<Part>,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Extras {
    people: Vec<Person>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    people_version: Option<u8>,
    scores: Vec<Score>,
    #[serde(skip_serializing_if = "Option::is_none")]
    saga: Option<Saga>,
}

#[derive(Serialize)]
pub(crate) struct Cached<T> {
    value: T,
    fresh: bool,
}

type Row = HashMap<String, String>;

fn imdb_id(text: &str) -> Option<&str> {
    let digits = text.strip_prefix("tt")?;
    ((5..=10).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())).then_some(text)
}

fn entity_id(text: &str) -> Option<&str> {
    let digits = text.strip_prefix('Q')?;
    ((1..=12).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())).then_some(text)
}

/// A label Wikidata could not give comes back as the entity's own number: that is not a name.
fn label(row: &Row, key: &str) -> Option<String> {
    let text = row.get(key)?.trim();
    let number = text.strip_prefix('Q').is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()));
    (!text.is_empty() && !number && text.chars().count() <= 120).then(|| text.to_owned())
}

/// The Commons address of a picture, at the width a face in a row needs.
fn photo(row: &Row) -> Option<String> {
    let address = row.get("img")?;
    let file = address.strip_prefix("http://commons.wikimedia.org/wiki/Special:FilePath/")
        .or_else(|| address.strip_prefix("https://commons.wikimedia.org/wiki/Special:FilePath/"))?;
    (!file.is_empty() && file.len() <= 400 && !file.contains(['?', '#', '"', '<', '>', ' ']))
        .then(|| format!("https://commons.wikimedia.org/wiki/Special:FilePath/{file}?width=240"))
}

/// Directors first, then the cast with those who have a face ahead of the others; one entry a person and a role.
fn people(rows: &[Row]) -> Vec<Person> {
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    for row in rows {
        let (Some(name), Some(role)) = (label(row, "pLabel"), row.get("role").filter(|role| *role == "director" || *role == "cast")) else { continue; };
        if !seen.insert((row.get("p").cloned().unwrap_or_else(|| name.clone()), role.clone())) { continue; }
        all.push(Person { id: row.get("p").and_then(|entity| entity_id(entity.rsplit('/').next()?)).map(str::to_owned),
            name, role: role.clone(), character: label(row, "chLabel"), photo: photo(row) });
    }
    // A director who also plays in the film is shown once, as its director.
    let directors: HashSet<String> = all.iter().filter(|person| person.role == "director").map(|person| person.name.clone()).collect();
    all.retain(|person| person.role == "director" || !directors.contains(&person.name));
    all.sort_by_key(|person| (person.role != "director", person.photo.is_none(), person.character.is_none()));
    let directed = all.iter().filter(|person| person.role == "director").count().min(2);
    let mut kept: Vec<Person> = all.iter().filter(|person| person.role == "director").take(2).cloned().collect();
    kept.extend(all.into_iter().filter(|person| person.role == "cast").take(PEOPLE - directed));
    kept
}

/// "93%" and "93/100" are scores; a count of reviews or a rating out of ten is not one of these two.
fn percent(text: &str) -> Option<u8> {
    let text = text.trim();
    let number = text.strip_suffix('%').or_else(|| text.strip_suffix("/100"))?.trim();
    number.parse::<u8>().ok().filter(|value| *value <= 100)
}

fn scores(rows: &[Row]) -> Vec<Score> {
    let mut found = Vec::<Score>::new();
    for (entity, source) in [(ROTTEN_TOMATOES, "rottenTomatoes"), (METACRITIC, "metacritic")] {
        let value = rows.iter().filter(|row| row.get("by").is_some_and(|by| by.rsplit('/').next() == Some(entity)))
            .filter_map(|row| percent(row.get("score")?)).next();
        if let Some(value) = value { found.push(Score { source: source.to_owned(), value }); }
    }
    found
}

/// Dates with only a year or month follow the dated releases within that period.
fn saga_release_date(text: &str) -> Option<(i32, u8, u8)> {
    let mut fields = text.split('T').next()?.split('-');
    let year = fields.next().filter(|field| field.len() == 4)?.parse::<i32>().ok()?;
    let month = fields.next().unwrap_or("00").parse::<u8>().ok()?;
    let day = fields.next().unwrap_or("00").parse::<u8>().ok()?;
    if year < 1 || month > 12 || day > 31 || (month == 0 && day != 0) || fields.next().is_some() {
        return None;
    }
    Some((year, if month == 0 { 13 } else { month }, if day == 0 { 32 } else { day }))
}

/// The smallest series the title belongs to that holds at least two titles, in order of release.
fn saga(rows: &[Row]) -> Option<Saga> {
    let undated = (i32::MAX, 13, 32);
    let mut series = HashMap::<&str, (String, HashMap<&str, (_, Part)>)>::new();
    for row in rows {
        let (Some(id), Some(name), Some(imdb), Some(title)) = (row.get("series"), label(row, "seriesLabel"), row.get("imdb").and_then(|id| imdb_id(id)), label(row, "mLabel")) else { continue; };
        // A title has a date for each country: its first release is the one that orders the saga.
        let date = row.get("date").and_then(|date| saga_release_date(date)).unwrap_or(undated);
        let parts = &mut series.entry(id).or_insert_with(|| (name, HashMap::new())).1;
        if parts.get(imdb).is_none_or(|(kept, part)| (date, &title) < (*kept, &part.name)) {
            let (year, month, day) = date;
            let release_date = match (month, day) {
                (13, _) => None,
                (_, 32) => Some(format!("{year:04}-{month:02}")),
                _ => Some(format!("{year:04}-{month:02}-{day:02}")),
            };
            let part = Part { imdb: imdb.to_owned(), name: title, year: (date != undated).then_some(year), release_date, series: false };
            parts.insert(imdb, (date, part));
        }
    }
    let (_, (name, parts)) = series.into_iter().filter(|(_, (_, parts))| parts.len() >= 2).min_by_key(|(id, (_, parts))| (parts.len(), id.to_string()))?;
    let mut parts: Vec<_> = parts.into_values().collect();
    parts.sort_by(|(a_date, a), (b_date, b)| (a_date, &a.name, &a.imdb).cmp(&(b_date, &b.name, &b.imdb)));
    parts.truncate(PARTS);
    Some(Saga { name, parts: parts.into_iter().map(|(_, part)| part).collect() })
}

/// The films and series a person played in, voiced or directed, the newest first; one entry a title.
fn titles(rows: &[Row]) -> Vec<Part> {
    let mut found = HashMap::<&str, Part>::new();
    for row in rows {
        let (Some(imdb), Some(name)) = (row.get("imdb").and_then(|id| imdb_id(id)), label(row, "name")) else { continue; };
        let year = row.get("date").and_then(|date| date.get(..4)).and_then(|year| year.parse::<i32>().ok());
        found.entry(imdb).or_insert_with(|| Part { imdb: imdb.to_owned(), name, year, release_date: None, series: row.contains_key("tv") });
    }
    let mut parts: Vec<Part> = found.into_values().collect();
    parts.sort_by(|a, b| (std::cmp::Reverse(a.year.unwrap_or(i32::MIN)), &a.name).cmp(&(std::cmp::Reverse(b.year.unwrap_or(i32::MIN)), &b.name)));
    parts.truncate(TITLES);
    parts
}

fn cache_file(imdb: &str, language: &str, part: &str) -> PathBuf {
    // Older people answers lack entity IDs. Older sagas were sorted by year alone.
    let part = if part == "people" { "people2" } else if part == "saga" { "saga3" } else { part };
    crate::paths::get().cache().join("cinema").join("extras").join(format!("{imdb}.{language}.{part}.json"))
}

fn language_code(language: &str) -> &'static str {
    LANGUAGES.into_iter().find(|known| *known == language).unwrap_or("en")
}

fn person_file(person: &str, language: &str) -> PathBuf {
    crate::paths::get().cache().join("cinema").join("extras").join(format!("person.{person}.{language}.json"))
}

fn read_cache<T: DeserializeOwned>(path: &std::path::Path) -> Option<Cached<T>> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_ANSWER as u64 { return None; }
    let age = SystemTime::now().duration_since(metadata.modified().ok()?).unwrap_or_default();
    let value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    Some(Cached { value, fresh: age <= AGE })
}

fn read_title_cache(path: &std::path::Path, part: &str) -> Option<Cached<Extras>> {
    let mut cached = read_cache::<Extras>(path)?;
    // Keep serving older faces and refresh only the old lists that could have hit the cap.
    cached.fresh &= part != "people"
        || cached.value.people.len() < LEGACY_PEOPLE_LIMIT
        || cached.value.people_version == Some(PEOPLE_CACHE_VERSION);
    if part == "people" && cached.value.people.is_empty() && cached.value.people_version == Some(PEOPLE_CACHE_VERSION) {
        cached.fresh &= fs::metadata(path).and_then(|meta| meta.modified()).ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok()).is_some_and(|age| age <= EMPTY_PEOPLE_AGE);
    }
    Some(cached)
}

async fn query_slot() -> Option<tokio::sync::SemaphorePermit<'static>> {
    let slot = QUERY_SLOTS.acquire().await.ok()?;
    {
        let mut next = NEXT_QUERY.lock().await;
        if let Some(at) = *next {
            // A provider backoff is a temporary miss. Cached data stays usable during it.
            if at.saturating_duration_since(Instant::now()) > QUERY_GAP { return None; }
            tokio::time::sleep_until(at).await;
        }
        *next = Some(Instant::now() + QUERY_GAP);
    }
    Some(slot)
}

async fn query_backoff(headers: &reqwest::header::HeaderMap) {
    let delay = headers.get(reqwest::header::RETRY_AFTER).and_then(|header| header.to_str().ok()).and_then(|value| {
        value.parse::<u64>().ok().map(Duration::from_secs).or_else(|| {
            httpdate::parse_http_date(value).ok().map(|date| date.duration_since(SystemTime::now()).unwrap_or_default())
        })
    }).unwrap_or(Duration::from_secs(60)).max(Duration::from_secs(1));
    let now = Instant::now();
    let until = now.checked_add(delay).unwrap_or_else(|| now + Duration::from_secs(3600));
    let mut next = NEXT_QUERY.lock().await;
    *next = Some(next.unwrap_or(now).max(until));
}

async fn response_json(mut response: reqwest::Response, limit: usize) -> Option<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > limit - bytes.len() { return None; }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).ok()
}

async fn ask(query: &str) -> Option<Vec<Row>> {
    let client = CLIENT.as_ref()?;
    let _slot = query_slot().await?;
    let response = client.get("https://query.wikidata.org/sparql").query(&[("format", "json"), ("query", query)])
        .header(reqwest::header::ACCEPT, "application/sparql-results+json")
        .timeout(Duration::from_secs(25)).send().await.ok()?;
    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        query_backoff(response.headers()).await;
        return None;
    }
    if !response.status().is_success() { return None; }
    let answer = response_json(response, MAX_ANSWER).await?;
    let rows = answer.get("results")?.get("bindings")?.as_array()?;
    Some(rows.iter().map(|row| row.as_object().into_iter().flatten()
        .filter_map(|(key, cell)| Some((key.clone(), cell.get("value")?.as_str()?.to_owned()))).collect()).collect())
}

const CREDIT_FIELDS: &str = "rank value { ... on ItemValue { id local:labelWithLanguageFallback(languageCode:$lang){value} english:labelWithLanguageFallback(languageCode:\"en\"){value} } }\n\
    character:qualifiers(propertyId:\"P453\"){value{... on ItemValue{local:labelWithLanguageFallback(languageCode:$lang){value} english:labelWithLanguageFallback(languageCode:\"en\"){value}}}}\n\
    namedRole:qualifiers(propertyId:\"P4633\"){value{... on StringValue{content}}}";
const PEOPLE_PICTURES: &str = r#"query($ids:[ItemId!]!, $lang:LanguageCode!){itemsById(ids:$ids){
    id local:labelWithLanguageFallback(languageCode:$lang){value} english:labelWithLanguageFallback(languageCode:"en"){value}
    image:bestStatements(propertyId:"P18"){value{... on CommonsMediaValue{content}}}}}"#;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CastError { Throttled, Unserved, Ambiguous, Unavailable }

impl CastError {
    fn reason(self) -> &'static str {
        match self { Self::Throttled => "backoff", Self::Unserved => "unserved", Self::Ambiguous => "ambiguous", Self::Unavailable => "unavailable" }
    }

    fn may_fallback(self, saved: bool) -> bool {
        self == Self::Unserved || (self == Self::Unavailable && !saved)
    }
}

async fn cast_api(query: &str, variables: Value) -> Result<Value, CastError> {
    use reqwest::StatusCode;
    let client = CLIENT.as_ref().ok_or(CastError::Unavailable)?;
    let _slot = query_slot().await.ok_or(CastError::Throttled)?;
    let response = client.post("https://www.wikidata.org/w/api.php?action=wbgraphql&format=json")
        .json(&json!({"query": query, "variables": variables})).timeout(Duration::from_secs(8))
        .send().await.map_err(|_| CastError::Unavailable)?;
    let status = response.status();
    let headers = response.headers().clone();
    if status == StatusCode::TOO_MANY_REQUESTS || (status == StatusCode::SERVICE_UNAVAILABLE && headers.contains_key(reqwest::header::RETRY_AFTER)) {
        query_backoff(&headers).await;
        return Err(CastError::Throttled);
    }
    if status.is_client_error() || status == StatusCode::NOT_IMPLEMENTED { return Err(CastError::Unserved); }
    if !status.is_success() { return Err(CastError::Unavailable); }
    let mut answer = response_json(response, CAST_ANSWER).await.ok_or(CastError::Unavailable)?;
    let throttled = |value: &Value| value.as_str().is_some_and(|code|
        ["ratelimited", "maxlag", "THROTTLED", "RATE_LIMITED"].iter().any(|known| code.eq_ignore_ascii_case(known)));
    if throttled(&answer["error"]["code"]) || answer["errors"].as_array().is_some_and(|errors|
        errors.iter().any(|error| throttled(&error["extensions"]["code"]))) {
        query_backoff(&headers).await;
        return Err(CastError::Throttled);
    }
    if !answer["error"].is_null() || answer["errors"].as_array().is_some_and(|errors| !errors.is_empty()) {
        return Err(CastError::Unserved);
    }
    answer.get_mut("data").filter(|data| data.is_object()).map(std::mem::take).ok_or(CastError::Unserved)
}

fn cast_label(value: &Value) -> Option<&str> {
    ["local", "english"].iter().filter_map(|field| value[*field]["value"].as_str()).map(str::trim)
        .find(|name| !name.is_empty() && name.chars().count() <= 120 && entity_id(name).is_none())
}

fn cast_credits(title: &Value, imdb: &str) -> Result<Vec<Row>, CastError> {
    if title["__typename"] == "ExternalIdNonUnique" { return Err(CastError::Ambiguous); }
    if title["__typename"] != "Item" || title["id"].as_str().and_then(entity_id).is_none()
        || !title["imdb"].as_array().is_some_and(|ids| ids.iter().any(|id|
            matches!(id["rank"].as_str(), Some("NORMAL" | "PREFERRED")) && id["value"]["content"].as_str() == Some(imdb))) {
        return Err(CastError::Unserved);
    }
    let mut known = HashMap::<(&str, &str), usize>::new();
    let mut directors = HashSet::new();
    let mut rows = Vec::<Row>::new();
    for (field, role) in [("director", "director"), ("cast", "cast"), ("voice", "cast")] {
        let statements = title[field].as_array().ok_or(CastError::Unserved)?;
        let mut recognized = statements.is_empty();
        for statement in statements {
            if statement["rank"] == "DEPRECATED" { recognized = true; continue; }
            if !matches!(statement["rank"].as_str(), Some("NORMAL" | "PREFERRED")) { continue; }
            let value = &statement["value"];
            let Some(id) = value["id"].as_str().and_then(entity_id) else { continue };
            recognized = true;
            if role == "director" {
                if directors.len() == 2 && !directors.contains(id) { continue; }
                directors.insert(id);
            } else if directors.contains(id) { continue; }
            let character = statement["character"].as_array().into_iter().flatten().find_map(|q| cast_label(&q["value"]))
                .or_else(|| statement["namedRole"].as_array().into_iter().flatten().filter_map(|q| q["value"]["content"].as_str())
                    .map(str::trim).find(|name| !name.is_empty() && name.chars().count() <= 120 && entity_id(name).is_none()));
            if let Some(index) = known.get(&(id, role)) {
                if let Some(character) = character { rows[*index].entry("chLabel".into()).or_insert_with(|| character.to_owned()); }
                continue;
            }
            if rows.len() == PEOPLE { continue; }
            known.insert((id, role), rows.len());
            let mut row = Row::from([("p".into(), id.to_owned()), ("role".into(), role.to_owned())]);
            if let Some(name) = cast_label(value) { row.insert("pLabel".into(), name.to_owned()); }
            if let Some(character) = character { row.insert("chLabel".into(), character.to_owned()); }
            rows.push(row);
        }
        if !recognized { return Err(CastError::Unserved); }
    }
    Ok(rows)
}

fn commons_image(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 200 || name.chars().any(|ch| ch.is_control() || "/\\?#<>:".contains(ch)) { return None; }
    let mut url = reqwest::Url::parse("https://commons.wikimedia.org/wiki/Special:FilePath/").ok()?;
    url.path_segments_mut().ok()?.pop_if_empty().push(&name.replace(' ', "_"));
    Some(url.into())
}

fn cast_pictures(data: &Value, ids: &[String], rows: &mut [Row]) -> Result<(), CastError> {
    let items = data["itemsById"].as_array().ok_or(CastError::Unserved)?;
    let index: HashMap<_, _> = items.iter().filter_map(|value| Some((value["id"].as_str().and_then(entity_id)?, value))).collect();
    if index.len() != ids.len() || index.values().any(|value| !value["image"].is_array())
        || ids.iter().any(|id| !index.contains_key(id.as_str())) { return Err(CastError::Unserved); }
    for row in rows {
        let Some(value) = row.get("p").and_then(|id| index.get(id.as_str())) else { continue };
        if let Some(name) = cast_label(value) { row.insert("pLabel".into(), name.to_owned()); }
        if let Some(image) = value["image"].as_array().into_iter().flatten()
            .find_map(|image| image["value"]["content"].as_str().and_then(commons_image)) { row.insert("img".into(), image); }
    }
    Ok(())
}

async fn graphql_people(imdb: &str, language: &str) -> Result<Vec<Person>, CastError> {
    let query = format!(r#"query($imdb:String!, $lang:LanguageCode!){{title:itemByExternalId(property:"P345",externalId:$imdb){{
        __typename ... on Item{{id imdb:statements(propertyId:"P345"){{rank value{{... on ExternalIdValue{{content}}}}}}
        director:statements(propertyId:"P57"){{{CREDIT_FIELDS}}} cast:statements(propertyId:"P161"){{{CREDIT_FIELDS}}}
        voice:statements(propertyId:"P725"){{{CREDIT_FIELDS}}}}} ... on ExternalIdNonUnique{{items}} }} }}"#);
    let data = cast_api(&query, json!({"imdb": imdb, "lang": language})).await?;
    let mut rows = cast_credits(&data["title"], imdb)?;
    let ids: Vec<_> = rows.iter().filter_map(|row| row.get("p").cloned()).collect();
    for batch in ids.chunks(50) {
        let data = cast_api(PEOPLE_PICTURES, json!({"ids": batch, "lang": language})).await?;
        cast_pictures(&data, batch, &mut rows)?;
    }
    let people = people(&rows);
    if people.is_empty() && !rows.is_empty() { return Err(CastError::Unserved); }
    Ok(people)
}

fn cast_replacement(mut people: Vec<Person>, saved: Option<&Extras>, authoritative: bool) -> Option<Extras> {
    if people.is_empty() && (!authoritative || saved.is_some_and(|extras| !extras.people.is_empty())) { return None; }
    if let Some(saved) = saved.filter(|_| !authoritative) {
        if people.len() < saved.people.len() { return None; }
        for person in people.iter_mut().filter(|person| person.id.is_some() && person.photo.is_none()) {
            person.photo = saved.people.iter().find(|old| old.id == person.id && old.role == person.role)
                .and_then(|old| old.photo.clone());
        }
    }
    Some(Extras { people, people_version: Some(PEOPLE_CACHE_VERSION), ..Extras::default() })
}

async fn title_people(imdb: &str, language: &str, question: &str, saved: Option<&Extras>) -> Option<Extras> {
    let start = Instant::now();
    let saved_credits = saved.is_some_and(|extras| !extras.people.is_empty());
    let reply = tokio::time::timeout(CAST_WAIT, graphql_people(imdb, language)).await.unwrap_or(Err(CastError::Unavailable));
    let (result, code) = match reply {
        Ok(people) => {
            let result = cast_replacement(people, saved, true);
            let code = match result.as_ref() {
                Some(extras) if extras.people.is_empty() => "confirmed-empty",
                Some(_) => "graphql",
                None => "empty-kept-cache",
            };
            (result, code)
        }
        Err(error) if error.may_fallback(saved_credits) => {
            let result = ask(question).await.and_then(|rows| cast_replacement(people(&rows), saved, false));
            let code = if result.is_some() { "sparql" } else if saved.is_some() { "fallback-kept-cache" } else { "fallback-miss" };
            (result, code)
        }
        Err(error) => (None, error.reason()),
    };
    let shown = result.as_ref().or(saved).map_or(0, |extras| extras.people.len());
    crate::log::info(&format!("cinema cast: result={code} count={shown} cache={} elapsed_ms={}",
        result.is_none() && saved.is_some(), start.elapsed().as_millis()));
    result
}

/// Joins are run in the order written, starting from the one title: left to itself the service
/// sometimes starts from every score or every cast member there is and takes a quarter of a minute.
const ORDER: &str = "hint:Query hint:optimizer \"None\".";

fn query(part: &str, imdb: &str, language: &str) -> Option<String> {
    let labels = format!("SERVICE wikibase:label {{ bd:serviceParam wikibase:language \"{language},mul,en\". }}");
    Some(match part {
        // A film's cast, and the voices of an animated one.
        "people" => format!("SELECT ?p ?pLabel ?img ?role ?chLabel WHERE {{ {ORDER} ?f wdt:P345 \"{imdb}\". {{ ?f p:P161 ?st. ?st ps:P161 ?p. OPTIONAL {{ ?st pq:P453 ?ch }} BIND(\"cast\" AS ?role) }} UNION {{ ?f p:P725 ?st. ?st ps:P725 ?p. OPTIONAL {{ ?st pq:P453 ?ch }} BIND(\"cast\" AS ?role) }} UNION {{ ?f wdt:P57 ?p. BIND(\"director\" AS ?role) }} OPTIONAL {{ ?p wdt:P18 ?img }} {labels} }} LIMIT {PEOPLE}"),
        "scores" => format!("SELECT ?score ?by WHERE {{ {ORDER} ?f wdt:P345 \"{imdb}\". ?f p:P444 ?s. ?s ps:P444 ?score. ?s pq:P447 ?by. }} LIMIT 40"),
        "saga" => format!("SELECT ?series ?seriesLabel ?imdb ?mLabel (MIN(?released) AS ?date) WHERE {{ {ORDER} ?f wdt:P345 \"{imdb}\". ?f wdt:P179 ?series. ?m wdt:P179 ?series. ?m wdt:P345 ?imdb. OPTIONAL {{ ?m wdt:P577 ?released }} {labels} }} GROUP BY ?series ?seriesLabel ?imdb ?mLabel LIMIT 400"),
        _ => return None,
    })
}

/// All useful disk results are published together, even when one of the remote sources is slow.
#[tauri::command]
pub(crate) async fn cinema_title_cache(imdb: String, language: String, include_saga: bool) -> Result<HashMap<&'static str, Cached<Extras>>, String> {
    let imdb = imdb_id(&imdb).ok_or("Unknown title")?;
    let language = language_code(&language);
    Ok(["people", "scores", "saga"].into_iter().filter(|part| *part != "saga" || include_saga)
        .filter_map(|part| read_title_cache(&cache_file(imdb, language, part), part).map(|cached| (part, cached))).collect())
}

/// Each missing part can finish independently. `ask` paces the shared public service.
#[tauri::command]
pub(crate) async fn cinema_title_extras(imdb: String, language: String, part: String) -> Result<Extras, String> {
    let imdb = imdb_id(&imdb).ok_or("Unknown title")?.to_owned();
    let language = language_code(&language);
    let question = query(&part, &imdb, language).ok_or("Unknown part")?;
    let path = cache_file(&imdb, language, &part);
    let saved = read_title_cache(&path, &part);
    if let Some(Cached { value, fresh: true }) = saved { return Ok(value); }
    let extras = if part == "people" {
        let previous = saved.as_ref().map(|cached| &cached.value);
        let Some(extras) = title_people(&imdb, language, &question, previous).await else {
            return saved.map(|cached| cached.value).ok_or_else(|| "The details are unavailable".into());
        };
        extras
    } else {
        let rows = ask(&question).await.ok_or("The details are unavailable")?;
        if part == "scores" { Extras { scores: scores(&rows), ..Extras::default() } }
        else { Extras { saga: saga(&rows), ..Extras::default() } }
    };
    if let Some(dir) = path.parent() {
        if fs::create_dir_all(dir).is_ok() { crate::store::write_json(&path, &extras); }
    }
    Ok(extras)
}

#[tauri::command]
pub(crate) async fn cinema_person_cache(person: String, language: String) -> Result<Option<Cached<Vec<Part>>>, String> {
    let person = entity_id(&person).ok_or("Unknown person")?;
    Ok(read_cache(&person_file(person, language_code(&language))))
}

/// The titles of one person, asked by the entity the people of a title came with. Kept for two weeks, like the rest.
#[tauri::command]
pub(crate) async fn cinema_person_titles(person: String, language: String) -> Result<Vec<Part>, String> {
    let person = entity_id(&person).ok_or("Unknown person")?.to_owned();
    let language = language_code(&language);
    let path = person_file(&person, language);
    if let Some(Cached { value, fresh: true }) = read_cache(&path) { return Ok(value); }
    // Episodes carry an IMDb id and a cast too: they are left out, a series is one title.
    let question = format!("SELECT ?imdb (SAMPLE(COALESCE(?l1, ?l2, ?l3)) AS ?name) (SAMPLE(?k) AS ?tv) (MIN(COALESCE(?released, ?started)) AS ?date) WHERE {{ {ORDER} {{ ?m wdt:P161 wd:{person}. }} UNION {{ ?m wdt:P57 wd:{person}. }} UNION {{ ?m wdt:P725 wd:{person}. }} ?m wdt:P345 ?imdb. FILTER NOT EXISTS {{ ?m wdt:P31 wd:Q21191270 }} OPTIONAL {{ VALUES ?k {{ wd:Q5398426 wd:Q63952888 wd:Q1259759 wd:Q117467246 wd:Q581714 }} ?m wdt:P31 ?k. }} OPTIONAL {{ ?m wdt:P577 ?released }} OPTIONAL {{ ?m wdt:P580 ?started }} OPTIONAL {{ ?m rdfs:label ?l1. FILTER(LANG(?l1) = \"{language}\") }} OPTIONAL {{ ?m rdfs:label ?l2. FILTER(LANG(?l2) = \"mul\") }} OPTIONAL {{ ?m rdfs:label ?l3. FILTER(LANG(?l3) = \"en\") }} }} GROUP BY ?imdb LIMIT 600");
    let rows = ask(&question).await.ok_or("The details are unavailable")?;
    let parts = titles(&rows);
    if let Some(dir) = path.parent() {
        if fs::create_dir_all(dir).is_ok() { crate::store::write_json(&path, &parts); }
    }
    Ok(parts)
}

/// A credit as the add-on names it: a name and "director" or "cast".
#[derive(Deserialize)]
pub(crate) struct Credit {
    name: String,
    role: String,
}

const NAMED: usize = 40;

/// A name as people read it: the add-on can send HTML entities («Beverly D&apos;Angelo», even «&amp;apos;»).
fn decoded_name(name: &str) -> String {
    let mut text = name.to_owned();
    for _ in 0..2 {
        if !text.contains('&') { break; }
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some(start) = rest.find('&') {
            out.push_str(&rest[..start]);
            let tail = &rest[start..];
            let decoded = tail[1..].find(';').filter(|end| (2..=8).contains(end)).and_then(|end| {
                let code = &tail[1..1 + end];
                let ch = match code.to_ascii_lowercase().as_str() {
                    "amp" => Some('&'), "apos" => Some('\''), "quot" => Some('"'), "lt" => Some('<'), "gt" => Some('>'),
                    "nbsp" => Some(' '), "rsquo" => Some('’'), "lsquo" => Some('‘'),
                    lower => lower.strip_prefix("#x").map(|hex| u32::from_str_radix(hex, 16))
                        .or_else(|| lower.strip_prefix('#').map(str::parse::<u32>))
                        .and_then(Result::ok).and_then(char::from_u32).filter(|ch| *ch != '\0'),
                }?;
                Some((ch, end + 2))
            });
            match decoded {
                Some((ch, length)) => { out.push(ch); rest = &tail[length..]; }
                None => { out.push('&'); rest = &tail[1..]; }
            }
        }
        out.push_str(rest);
        text = out;
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The letters of a Latin accented letter without the accent; other characters are kept.
fn unaccented(ch: char) -> char {
    const FROM: &str = "àáâãäåāăąçćčďèéêëēėęěìíîïīįłñńňòóôõöøōőřśšşťùúûüūůűųýÿžźż";
    const TO: &str = "aaaaaaaaacccdeeeeeeeeiiiiiilnnnoooooooorsssstuuuuuuuuyyzzz";
    FROM.chars().position(|known| known == ch).and_then(|index| TO.chars().nth(index)).unwrap_or(ch)
}

/// What two spellings of one name share: no entities, accents, case, apostrophes or punctuation.
fn name_key(name: &str) -> String {
    decoded_name(name).to_lowercase().chars().map(unaccented)
        .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' }).collect::<String>()
        .split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The people already confirmed on other titles: a title's own credits link each name to its entity.
/// A name that only ever led to one entity is that person on any title; homonyms stay unknown.
/// Faces come from every answer kept, by entity.
fn known_people(dir: &std::path::Path) -> (HashMap<String, HashSet<String>>, HashMap<String, String>) {
    let mut names = HashMap::<String, HashSet<String>>::new();
    let mut faces = HashMap::<String, String>::new();
    let Ok(entries) = fs::read_dir(dir) else { return (names, faces) };
    for entry in entries.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let (confirmed, people) = if file.ends_with(".people2.json") {
            (true, read_cache::<Extras>(&entry.path()).map(|cached| cached.value.people))
        } else if file.ends_with(".named.json") {
            (false, read_cache::<Vec<Person>>(&entry.path()).map(|cached| cached.value))
        } else { continue };
        for person in people.into_iter().flatten() {
            let Some(id) = person.id else { continue };
            if let Some(photo) = person.photo { faces.entry(id.clone()).or_insert(photo); }
            if confirmed { names.entry(name_key(&person.name)).or_default().insert(id); }
        }
    }
    (names, faces)
}

/// A credit answered from the people confirmed on other titles, without asking anyone.
fn known_person(names: &HashMap<String, HashSet<String>>, faces: &HashMap<String, String>, name: &str, role: &str) -> Option<Person> {
    let ids = names.get(&name_key(name)).filter(|ids| ids.len() == 1)?;
    let id = ids.iter().next()?.clone();
    Some(Person { photo: faces.get(&id).cloned(), id: Some(id), name: name.to_owned(), role: role.to_owned(), character: None })
}

/// A name that can be asked about as it is: short, and with nothing that would end the quoted text.
fn plain_name(name: &str) -> Option<&str> {
    let name = name.trim();
    ((2..=80).contains(&name.chars().count()) && !name.chars().any(|ch| ch.is_control() || "\"\\{}<>".contains(ch))).then_some(name)
}

fn named_question(names: &[&str]) -> String {
    // People's names are filed under English or under «mul», the label shared by every language.
    let values: String = names.iter().map(|name| format!("\"{name}\"@en \"{name}\"@mul ")).collect();
    format!("SELECT ?n ?p ?img ?links WHERE {{ {ORDER} VALUES ?name {{ {values}}} ?p rdfs:label ?name. ?p wdt:P31 wd:Q5. ?p wdt:P345 ?nm. ?p wikibase:sitelinks ?links. OPTIONAL {{ ?p wdt:P18 ?img }} BIND(STR(?name) AS ?n) }} LIMIT 600")
}

/// For each name, the person of that name with an IMDb page who is written about the most.
fn named_people(rows: &[Row], credits: &[(String, String)]) -> Vec<Person> {
    credits.iter().map(|(name, role)| {
        let best = rows.iter().filter(|row| row.get("n") == Some(name))
            .filter_map(|row| Some((row.get("p").and_then(|entity| entity_id(entity.rsplit('/').next()?))?, row)))
            .max_by_key(|(_, row)| (row.get("links").and_then(|count| count.parse::<u32>().ok()).unwrap_or(0), photo(row).is_some()));
        Person { id: best.map(|(id, _)| id.to_owned()), name: name.clone(), role: role.clone(), character: None,
            photo: best.and_then(|(_, row)| photo(row)) }
    }).collect()
}

/// Andrea, 14 Dec: people the add-on names but the title's own Wikidata page does not link (or whose page could
/// not be read) had no face and could not be opened. They are looked up by name; those not found are remembered
/// too, so the same names are not asked again for two weeks.
#[tauri::command]
pub(crate) async fn cinema_named_people(imdb: String, language: String, people: Vec<Credit>) -> Result<Vec<Person>, String> {
    let imdb = imdb_id(&imdb).ok_or("Unknown title")?.to_owned();
    let path = cache_file(&imdb, language_code(&language), "named");
    let mut seen = HashSet::new();
    let credits: Vec<(String, String)> = people.iter()
        .filter(|credit| credit.role == "director" || credit.role == "cast")
        .filter_map(|credit| Some((plain_name(&decoded_name(&credit.name))?.to_owned(), credit.role.clone())))
        .filter(|credit| seen.insert(credit.clone())).take(NAMED).collect();
    let saved = read_cache::<Vec<Person>>(&path).filter(|cached| cached.fresh).map(|cached| cached.value).unwrap_or_default();
    let has = |list: &[Person], credit: &(String, String)| list.iter().any(|person| person.name == credit.0 && person.role == credit.1);
    let mut missing: Vec<_> = credits.iter().filter(|credit| !has(&saved, credit)).cloned().collect();
    let mut all = saved;
    // The same person met on another title keeps that title's entity and face, even while Wikidata
    // holds requests back.
    if !missing.is_empty() {
        let (names, faces) = path.parent().map(known_people).unwrap_or_default();
        let reused: Vec<Person> = missing.iter().filter_map(|(name, role)| known_person(&names, &faces, name, role)).collect();
        if !reused.is_empty() {
            missing.retain(|credit| !has(&reused, credit));
            crate::log::info(&format!("cinema names: reused={} with_face={}", reused.len(),
                reused.iter().filter(|person| person.photo.is_some()).count()));
            all.extend(reused);
            if missing.is_empty() {
                if let Some(dir) = path.parent() {
                    if fs::create_dir_all(dir).is_ok() { crate::store::write_json(&path, &all); }
                }
            }
        }
    }
    if !missing.is_empty() {
        let mut names: Vec<&str> = missing.iter().map(|(name, _)| name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        let Some(rows) = ask(&named_question(&names)).await else {
            // What was already known is still an answer; the rest is asked again later.
            let known: Vec<Person> = all.into_iter().filter(|person| person.id.is_some() && has_credit(&credits, person)).collect();
            return if known.is_empty() { Err("The details are unavailable".into()) } else { Ok(known) };
        };
        let found = named_people(&rows, &missing);
        crate::log::info(&format!("cinema names: asked={} found={} with_face={}", missing.len(),
            found.iter().filter(|person| person.id.is_some()).count(), found.iter().filter(|person| person.photo.is_some()).count()));
        all.extend(found);
        if let Some(dir) = path.parent() {
            if fs::create_dir_all(dir).is_ok() { crate::store::write_json(&path, &all); }
        }
    }
    Ok(all.into_iter().filter(|person| person.id.is_some() && has_credit(&credits, person)).collect())
}

fn has_credit(credits: &[(String, String)], person: &Person) -> bool {
    credits.iter().any(|(name, role)| *name == person.name && *role == person.role)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_person_is_the_best_known_of_that_name() {
        assert_eq!(plain_name("  Chris Evans "), Some("Chris Evans"));
        assert_eq!(plain_name("A\" } DROP"), None);
        assert_eq!(plain_name("X"), None);
        let question = named_question(&["Joe Russo"]);
        assert!(question.contains("\"Joe Russo\"@en \"Joe Russo\"@mul"));
        assert!(question.find(ORDER).unwrap() < question.find("VALUES").unwrap());
        let rows = [
            row(&[("n", "Joe Russo"), ("p", "http://www.wikidata.org/entity/Q1"), ("links", "3")]),
            row(&[("n", "Joe Russo"), ("p", "http://www.wikidata.org/entity/Q2"), ("links", "40"),
                ("img", "http://commons.wikimedia.org/wiki/Special:FilePath/Joe.jpg")]),
        ];
        let credits = [("Joe Russo".to_owned(), "director".to_owned()), ("Nobody Known".to_owned(), "cast".to_owned())];
        let people = named_people(&rows, &credits);
        assert_eq!(people[0].id.as_deref(), Some("Q2"));
        assert!(people[0].photo.as_deref().is_some_and(|photo| photo.contains("Joe.jpg")));
        assert_eq!(people[0].role, "director");
        assert_eq!(people[1].id, None);
    }

    fn row(cells: &[(&str, &str)]) -> Row {
        cells.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect()
    }

    #[test]
    fn directors_lead_and_faces_come_before_names_alone() {
        let found = people(&[
            row(&[("p", "e/1"), ("pLabel", "No Face"), ("role", "cast")]),
            row(&[("p", "e/2"), ("pLabel", "Has Face"), ("role", "cast"), ("chLabel", "Hero"), ("img", "http://commons.wikimedia.org/wiki/Special:FilePath/A%20B.jpg")]),
            row(&[("p", "e/3"), ("pLabel", "The Director"), ("role", "director")]),
            row(&[("p", "e/3"), ("pLabel", "The Director"), ("role", "cast")]),
            row(&[("p", "e/4"), ("pLabel", "Q12345"), ("role", "cast")]),
        ]);
        assert_eq!(found.iter().map(|person| person.name.as_str()).collect::<Vec<_>>(), ["The Director", "Has Face", "No Face"]);
        assert_eq!(found[1].photo.as_deref(), Some("https://commons.wikimedia.org/wiki/Special:FilePath/A%20B.jpg?width=240"));
        assert_eq!(found[1].character.as_deref(), Some("Hero"));
    }

    #[test]
    fn cast_does_not_promote_a_lost_or_ambiguous_result() {
        let cached = cast_replacement(people(&[row(&[("p", "Q42"), ("pLabel", "A Name"), ("role", "cast")])]), None, true).unwrap();
        assert!(cast_replacement(Vec::new(), Some(&cached), true).is_none());
        assert!(cast_replacement(Vec::new(), None, false).is_none());
        assert!(cast_replacement(Vec::new(), None, true).is_some());
        assert!(!CastError::Throttled.may_fallback(false));
        assert!(!CastError::Ambiguous.may_fallback(false));
        assert!(!CastError::Unavailable.may_fallback(true));
        assert!(CastError::Unavailable.may_fallback(false));
        assert!(CastError::Unserved.may_fallback(true));
        assert_eq!(cast_credits(&json!({"__typename":"ExternalIdNonUnique"}), "tt1160419"), Err(CastError::Ambiguous));
        assert_eq!(cast_credits(&Value::Null, "tt1160419"), Err(CastError::Unserved));
        let title = json!({"__typename":"Item","id":"Q42","imdb":[{"rank":"NORMAL","value":{"content":"tt1160419"}}],
            "cast":[],"voice":[],"director":[]});
        assert!(cast_credits(&title, "tt1160419").unwrap().is_empty());
        assert_eq!(cast_credits(&title, "tt1111111"), Err(CastError::Unserved));
    }

    #[test]
    fn wikidata_retry_after_keeps_long_and_http_date_delays() {
        tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(async {
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(reqwest::header::RETRY_AFTER, reqwest::header::HeaderValue::from_static("7200"));
            query_backoff(&headers).await;
            assert!(query_slot().await.is_none());
            let at = NEXT_QUERY.lock().await.take().unwrap();
            assert!(at.saturating_duration_since(Instant::now()) > Duration::from_secs(7195));

            let date = httpdate::fmt_http_date(SystemTime::now() + Duration::from_secs(125));
            headers.insert(reqwest::header::RETRY_AFTER, reqwest::header::HeaderValue::from_str(&date).unwrap());
            query_backoff(&headers).await;
            let at = NEXT_QUERY.lock().await.take().unwrap();
            assert!(at.saturating_duration_since(Instant::now()) > Duration::from_secs(120));
        });
    }

    #[test]
    fn cast_upgrade_only_reopens_legacy_lists_that_hit_the_limit() {
        let dir = std::env::temp_dir().join(format!("aster-cast-cache-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("cast.json");
        let one = Person { id: Some("Q42".into()), name: "One".into(), role: "cast".into(), character: None, photo: None };
        let mut extra = Extras { people: vec![one.clone(); LEGACY_PEOPLE_LIMIT - 1], ..Extras::default() };
        fs::write(&path, serde_json::to_vec(&extra).unwrap()).unwrap();
        assert!(read_title_cache(&path, "people").unwrap().fresh);
        extra.people.push(one);
        fs::write(&path, serde_json::to_vec(&extra).unwrap()).unwrap();
        assert!(!read_title_cache(&path, "people").unwrap().fresh);
        extra.people_version = Some(PEOPLE_CACHE_VERSION);
        fs::write(&path, serde_json::to_vec(&extra).unwrap()).unwrap();
        assert!(read_title_cache(&path, "people").unwrap().fresh);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn only_the_two_critics_scores_out_of_a_hundred_are_read() {
        let found = scores(&[
            row(&[("score", "8.8/10"), ("by", "http://www.wikidata.org/entity/Q37312")]),
            row(&[("score", "91%"), ("by", "http://www.wikidata.org/entity/Q105584")]),
            row(&[("score", "8.2/10"), ("by", "http://www.wikidata.org/entity/Q105584")]),
            row(&[("score", "92/100"), ("by", "http://www.wikidata.org/entity/Q150248")]),
        ]);
        assert_eq!(found, [Score { source: "rottenTomatoes".into(), value: 91 }, Score { source: "metacritic".into(), value: 92 }]);
    }

    #[test]
    fn the_saga_is_the_smallest_series_in_order_of_first_release() {
        let found = saga(&[
            row(&[("series", "s/big"), ("seriesLabel", "Everything"), ("imdb", "tt0000003"), ("mLabel", "Prequel"), ("date", "2012-12-14T00:00:00Z")]),
            row(&[("series", "s/big"), ("seriesLabel", "Everything"), ("imdb", "tt0000001"), ("mLabel", "First"), ("date", "2001-12-19T00:00:00Z")]),
            row(&[("series", "s/big"), ("seriesLabel", "Everything"), ("imdb", "tt0000002"), ("mLabel", "Second"), ("date", "2002-12-18T00:00:00Z")]),
            row(&[("series", "s/small"), ("seriesLabel", "Trilogy"), ("imdb", "tt0000002"), ("mLabel", "A later release"), ("date", "2003-01-10T00:00:00Z")]),
            row(&[("series", "s/small"), ("seriesLabel", "Trilogy"), ("imdb", "tt0000002"), ("mLabel", "A December"), ("date", "2002-12-18T00:00:00Z")]),
            row(&[("series", "s/small"), ("seriesLabel", "Trilogy"), ("imdb", "tt0000001"), ("mLabel", "Z January"), ("date", "2002-01-19T00:00:00Z")]),
            row(&[("series", "s/small"), ("seriesLabel", "Trilogy"), ("imdb", "tt0000003"), ("mLabel", "Unknown day"), ("date", "2002-01")]),
            row(&[("series", "s/big"), ("seriesLabel", "Everything"), ("imdb", "tt0000004"), ("mLabel", "Other title")]),
            row(&[("series", "s/alone"), ("seriesLabel", "Alone"), ("imdb", "tt0000001"), ("mLabel", "First")]),
        ]).unwrap();
        assert_eq!(found.name, "Trilogy");
        assert_eq!(found.parts.iter().map(|part| (part.imdb.as_str(), part.release_date.as_deref())).collect::<Vec<_>>(), [
            ("tt0000001", Some("2002-01-19")), ("tt0000003", Some("2002-01")), ("tt0000002", Some("2002-12-18")),
        ]);
    }

    #[test]
    fn every_part_asks_from_the_title_outwards() {
        for part in ["people", "scores", "saga"] {
            let text = query(part, "tt0120737", "it").unwrap();
            assert!(text.find(ORDER).unwrap() < text.find("wdt:P345 \"tt0120737\"").unwrap(), "{part}");
        }
        assert!(query("everything", "tt0120737", "it").is_none());
    }

    #[test]
    fn a_persons_titles_come_newest_first_once_each() {
        let found = titles(&[
            row(&[("imdb", "tt0000001"), ("name", "Old Film"), ("date", "1999-01-01T00:00:00Z")]),
            row(&[("imdb", "tt0000002"), ("name", "A Series"), ("date", "2020-05-01T00:00:00Z"), ("tv", "http://www.wikidata.org/entity/Q5398426")]),
            row(&[("imdb", "tt0000002"), ("name", "A Series"), ("date", "2020-05-01T00:00:00Z")]),
            row(&[("imdb", "tt0000003"), ("name", "Undated")]),
            row(&[("imdb", "nm0000004"), ("name", "Not a title")]),
            row(&[("imdb", "tt0000005")]),
        ]);
        assert_eq!(found.iter().map(|part| (part.imdb.as_str(), part.series)).collect::<Vec<_>>(),
            [("tt0000002", true), ("tt0000001", false), ("tt0000003", false)]);
        assert_eq!(entity_id("Q38111"), Some("Q38111"));
        assert!(entity_id("Q38111. } #").is_none());
    }

    #[test]
    fn only_an_imdb_title_id_is_asked_about() {
        assert_eq!(imdb_id("tt0120737"), Some("tt0120737"));
        assert!(imdb_id("tt0120737\" } #").is_none());
        assert!(imdb_id("nm0000001").is_none());
    }

    #[test]
    fn credited_names_are_read_as_people_read_them() {
        assert_eq!(decoded_name("Beverly D&apos;Angelo"), "Beverly D'Angelo");
        assert_eq!(decoded_name("Beverly D&amp;apos;Angelo"), "Beverly D'Angelo");
        assert_eq!(decoded_name("Beverly D&#39;Angelo"), "Beverly D'Angelo");
        assert_eq!(decoded_name("Beverly D&#x2019;Angelo"), "Beverly D’Angelo");
        assert_eq!(decoded_name("Tom &  Jerry &unknown; &;"), "Tom & Jerry &unknown; &;");
        assert_eq!(decoded_name("&#0;x"), "&#0;x");
        assert_eq!(name_key("Beverly D&apos;Angelo"), name_key("Beverly D’Angelo"));
        assert_eq!(name_key("Penélope  Cruz"), "penelope cruz");
    }

    #[test]
    fn a_name_seen_under_one_entity_keeps_it_and_homonyms_stay_unknown() {
        let mut names = HashMap::new();
        names.insert(name_key("Tom Holland"), HashSet::from(["Q2023710".to_owned()]));
        names.insert(name_key("John Smith"), HashSet::from(["Q1".to_owned(), "Q2".to_owned()]));
        let faces = HashMap::from([("Q2023710".to_owned(), "face".to_owned())]);
        let tom = known_person(&names, &faces, "Tom Holland", "cast").expect("known");
        assert_eq!((tom.id.as_deref(), tom.photo.as_deref(), tom.role.as_str()), (Some("Q2023710"), Some("face"), "cast"));
        assert!(known_person(&names, &faces, "John Smith", "cast").is_none());
        assert!(known_person(&names, &faces, "Someone Else", "cast").is_none());
    }

    #[test]
    fn people_confirmed_on_other_titles_are_found_on_disk() {
        let dir = std::env::temp_dir().join(format!("aster-known-people-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let tom = Person { id: Some("Q2023710".into()), name: "Tom Holland".into(), role: "cast".into(), character: None, photo: Some("face".into()) };
        let guess = Person { id: Some("Q9".into()), name: "Guessed Name".into(), role: "cast".into(), character: None, photo: Some("other".into()) };
        crate::store::write_json(&dir.join("tt1.it.people2.json"), &Extras { people: vec![tom], people_version: Some(PEOPLE_CACHE_VERSION), ..Extras::default() });
        crate::store::write_json(&dir.join("tt2.it.named.json"), &vec![guess]);
        let (names, faces) = known_people(&dir);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(names.get("tom holland").map(HashSet::len), Some(1));
        // A name only guessed by a lookup is no identity for other titles, but its face is kept.
        assert!(!names.contains_key("guessed name"));
        assert_eq!(faces.get("Q9").map(String::as_str), Some("other"));
    }
}
