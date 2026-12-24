use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};
use tokio::time::Instant;

#[path = "artist_artwork.rs"]
pub(crate) mod artist_artwork;
#[path = "music_metadata.rs"]
pub(crate) mod metadata;
#[path = "music_album_art.rs"]
pub(crate) mod album_art;

const EVENT: &str = "aster:music-portrait";
const LEFT_EVENT: &str = "aster:music-artist-images";
const CACHE_VERSION: &str = "music-artist-portraits-v1.json";
const POSITIVE_TTL: i64 = 60 * 86_400;
const NEGATIVE_TTL: i64 = 3 * 86_400;
const MUSICBRAINZ: &str = "musicbrainz.org";
const MAX_SCAN_WATCHERS: usize = 32;
const RETRY_DELAY: Duration = Duration::from_secs(60);

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Portrait {
    pub(crate) url: String,
    pub(crate) source: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub(crate) struct Cached {
    checked: i64,
    pub(crate) portrait: Option<Portrait>,
    #[serde(default)]
    pub(crate) background: Option<String>,
    #[serde(default)]
    background_checked: bool,
}

#[derive(Clone)]
pub(crate) struct ArtistLookup {
    pub(crate) name: String,
    pub(crate) mbid: Option<String>,
    pub(crate) track: Option<String>,
}

impl ArtistLookup {
    fn key(&self) -> String {
        self.mbid.clone().unwrap_or_else(|| self.name.trim().to_lowercase())
    }
}

#[derive(Default)]
pub(crate) struct PortraitQueue {
    cache: OnceLock<Mutex<HashMap<String, Cached>>>,
    jobs: Mutex<Jobs>,
    changed: tokio::sync::Notify,
}

#[derive(Default)]
struct Jobs {
    workers: usize,
    active: HashSet<String>,
    untracked: HashSet<String>,
    waiting: VecDeque<PendingArtist>,
    scans: Vec<ArtistScan>,
    blocked_until: Option<Instant>,
}

struct PendingArtist {
    artist: ArtistLookup,
    retried: bool,
    missing_only: bool,
}

enum NextArtist {
    Idle,
    Wait(Instant),
    Lookup(PendingArtist),
}

impl Jobs {
    fn queue_artist(&mut self, scan: &mut ArtistScan, key: String, artist: ArtistLookup, missing_only: bool) {
        scan.waiting.insert(key.clone(), artist.name.clone());
        if scan.id.is_empty() { self.untracked.insert(key.clone()); }
        if self.active.insert(key) {
            self.waiting.push_back(PendingArtist { artist, retried: false, missing_only });
        }
    }

    fn needed(&self, key: &str) -> bool {
        self.untracked.contains(key) || self.scans.iter().any(|scan| scan.waiting.contains_key(key))
    }

    fn cancel_scan(&mut self, scan_id: &str) -> bool {
        let before = self.scans.len();
        self.scans.retain(|scan| scan.id != scan_id);
        if self.scans.len() == before { return false; }
        let mut retained = VecDeque::new();
        while let Some(pending) = self.waiting.pop_front() {
            let key = pending.artist.key();
            if self.needed(&key) { retained.push_back(pending); }
            else { self.active.remove(&key); }
        }
        self.waiting = retained;
        true
    }
    fn next(&mut self, now: Instant) -> NextArtist {
        if self.waiting.is_empty() {
            self.workers = self.workers.saturating_sub(1);
            return NextArtist::Idle;
        }
        if let Some(until) = self.blocked_until.filter(|until| now < *until) {
            return NextArtist::Wait(until);
        }
        self.blocked_until = None;
        NextArtist::Lookup(self.waiting.pop_front().unwrap())
    }
}

#[derive(Default)]
struct NetworkRecovery {
    failures: u8,
    waited: bool,
}

#[derive(PartialEq, Eq, Debug)]
enum ProviderFailure {
    RetryArtist,
    Wait,
    Unavailable,
}

impl NetworkRecovery {
    fn fail(&mut self) -> ProviderFailure {
        self.failures += 1;
        if self.failures < 3 { return ProviderFailure::RetryArtist; }
        self.failures = 0;
        if std::mem::replace(&mut self.waited, true) { ProviderFailure::Unavailable } else { ProviderFailure::Wait }
    }
}

struct ArtistScan {
    id: String,
    waiting: HashMap<String, String>,
    checked: usize,
    total: usize,
    unavailable: usize,
    partial: bool,
}

impl ArtistScan {
    fn publish(&self, app: &AppHandle, waiting_for_provider: bool) {
        let phase = if self.waiting.is_empty() {
            if self.partial { "partial" } else { "ready" }
        } else if waiting_for_provider { "portraitsWaiting" } else { "portraits" };
        crate::aster_services::music_scan_progress(app, Some(&self.id), phase, self.checked, Some(self.total), self.partial, self.unavailable);
    }

    fn finish_unavailable(&mut self) {
        self.checked += self.waiting.len();
        self.unavailable += self.waiting.len();
        self.waiting.clear();
    }
}

fn cache_path(app: &AppHandle) -> std::path::PathBuf {
    app.state::<crate::store::AppState>().dir().join(CACHE_VERSION)
}

impl PortraitQueue {
    pub(crate) fn cancel_scan(&self, scan_id: &str) -> bool {
        let removed = self.jobs.lock().unwrap().cancel_scan(scan_id);
        if removed { self.changed.notify_one(); }
        removed
    }

    fn cache(&self, file: &Path) -> &Mutex<HashMap<String, Cached>> {
        self.cache.get_or_init(|| Mutex::new(
            std::fs::metadata(file).ok().filter(|info| info.len() <= 8 * 1024 * 1024)
                .and_then(|_| std::fs::read(file).ok())
                .and_then(|data| serde_json::from_slice::<HashMap<String, Cached>>(&data).ok())
                .unwrap_or_default()
        ))
    }

    pub(crate) fn cached(&self, app: &AppHandle, artist: &ArtistLookup) -> Option<Cached> {
        self.cache(&cache_path(app)).lock().unwrap().get(&artist.key()).and_then(|item| {
            let mut entry = item.clone();
            entry.portrait = entry.portrait.filter(|p| artist_artwork::image_url(&p.url).is_some());
            entry.background = entry.background.filter(|url| artist_artwork::image_url(url).is_some());
            entry.drop_portrait_as_background();
            Some(entry)
        })
    }
}

pub(crate) use metadata::musicbrainz_id;

#[derive(Clone)]
struct LocalArtistInfo {
    biography: Option<String>,
    mbid: Option<String>,
}

fn local_artists() -> &'static Mutex<HashMap<String, LocalArtistInfo>> {
    static LOCAL: OnceLock<Mutex<HashMap<String, LocalArtistInfo>>> = OnceLock::new();
    LOCAL.get_or_init(Default::default)
}

/// Biographies and MusicBrainz ids from `artist.nfo` files, found by the last scans.
pub(crate) fn remember_local_artists(artists: &[metadata::LocalArtist]) {
    let mut local = local_artists().lock().unwrap();
    for artist in artists {
        if artist.biography.is_none() && artist.mbid.is_none() { continue; }
        if local.len() >= 4096 { break; }
        local.insert(metadata::artist_key(&artist.name), LocalArtistInfo { biography: artist.biography.clone(), mbid: artist.mbid.clone() });
    }
}

fn commons_url(raw: &str, host: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    (url.scheme() == "https" && url.host_str() == Some(host) && url.port().is_none()
        && url.username().is_empty() && url.password().is_none()).then_some(url)
}

fn commons_image(raw: &str) -> Option<Url> {
    let mut url = commons_url(raw, "upload.wikimedia.org").or_else(|| commons_url(raw, "thumb.wikimedia.org"))?;
    if !url.path().starts_with("/wikipedia/commons/") { return None; }
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

fn exact_artist(result: &Value, artist: &str) -> Option<String> {
    let name = metadata::artist_key(artist);
    let named = |value: &Value| value.as_str().is_some_and(|value| metadata::artist_key(value) == name);
    let candidates = result.get("artists")?.as_array()?;
    // An artist is also the one its record names it: «The Original J.B.s» is an alias of «The J.B.'s».
    let mut ids = candidates.iter().filter(|candidate| {
        candidate.get("type").and_then(Value::as_str).is_some_and(|kind| matches!(kind, "Person" | "Group" | "Orchestra" | "Choir" | "Character" | "Other"))
            && (named(&candidate["name"]) || candidate["aliases"].as_array().is_some_and(|aliases| aliases.iter().any(|alias| named(&alias["name"]))))
    }).filter_map(|candidate| musicbrainz_id(candidate.get("id")?.as_str()?));
    let exact = ids.next()?;
    ids.next().is_none().then_some(exact)
}

fn wikidata_item(artist: &Value) -> Option<String> {
    let mut matches = artist.get("relations")?.as_array()?.iter().filter_map(|relation| {
        if relation.get("type")?.as_str()? != "wikidata" { return None; }
        let url = commons_url(relation.pointer("/url/resource")?.as_str()?, "www.wikidata.org")?;
        let id = url.path().strip_prefix("/wiki/").or_else(|| url.path().strip_prefix("/entity/"))?;
        let digits = id.strip_prefix('Q')?;
        (!digits.is_empty() && digits.len() <= 14 && digits.bytes().all(|byte| byte.is_ascii_digit())).then(|| id.to_owned())
    });
    let item = matches.next()?;
    matches.all(|entry| entry == item).then_some(item)
}

fn image_file(data: &Value) -> Option<&str> {
    data.pointer("/claims/P18")?.as_array()?.iter()
        .filter(|claim| claim.get("rank").and_then(Value::as_str) != Some("deprecated"))
        .max_by_key(|claim| claim.get("rank").and_then(Value::as_str) == Some("preferred"))
        .and_then(|claim| claim.pointer("/mainsnak/datavalue/value")?.as_str())
        .filter(|name| name.len() <= 240 && !name.contains(['|', '#', '/', '\\'])
            && name.rsplit_once('.').is_some_and(|(_, ext)| matches!(ext.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif")))
}

fn image_info(data: &Value) -> Option<Portrait> {
    let info = data.pointer("/query/pages/0/imageinfo/0")?;
    let url = commons_image(info.get("thumburl").or_else(|| info.get("url"))?.as_str()?)?;
    let source = info.get("descriptionurl")?.as_str()?;
    if !commons_url(source, "commons.wikimedia.org").is_some_and(|url| url.path().starts_with("/wiki/File:")) {
        return None;
    }
    Some(Portrait { url: url.into(), source: source.to_owned() })
}

fn request_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (https://github.com/LoZazaMastro)"))
        .build().expect("public artist metadata client"))
}

async fn json(url: Url) -> Result<Value, ()> {
    static LAST_MUSICBRAINZ: tokio::sync::Mutex<Option<tokio::time::Instant>> = tokio::sync::Mutex::const_new(None);
    if url.host_str() == Some(MUSICBRAINZ) {
        let mut last_musicbrainz = LAST_MUSICBRAINZ.lock().await;
        if let Some(started) = *last_musicbrainz {
            tokio::time::sleep_until(started + Duration::from_millis(1100)).await;
        }
        *last_musicbrainz = Some(tokio::time::Instant::now());
    }
    let mut response = request_client().get(url).send().await.map_err(|_| ())?.error_for_status().map_err(|_| ())?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
        if body.len() + chunk.len() > 768 * 1024 { return Err(()); }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| ())
}

/// Other ways the same artist may be filed: without its «The», and each side of «A - B».
pub(crate) fn other_names(name: &str) -> Vec<String> {
    let name = name.trim();
    let mut names: Vec<String> = Vec::new();
    if name.to_lowercase().starts_with("the ") {
        if let Some(rest) = name.get(4..) { names.push(rest.trim().to_owned()); }
    }
    if name.contains(" - ") { names.extend(name.split(" - ").map(|part| part.trim().to_owned())); }
    names.retain(|other| other.chars().count() >= 2 && other != name);
    names
}

/// The MusicBrainz id the artist's own files give it, when they do.
pub(crate) fn musicbrainz_of_files(name: &str) -> Option<String> {
    local_artists().lock().unwrap().get(&metadata::artist_key(name)).and_then(|artist| artist.mbid.clone())
}

/// The artist's MusicBrainz id: the one its files carry, or the one artist MusicBrainz knows by this name
/// or by this alias. Asked once per name.
pub(crate) async fn musicbrainz_of(artist: &ArtistLookup) -> Result<Option<String>, ()> {
    if let Some(id) = &artist.mbid { return Ok(Some(id.clone())); }
    static KNOWN: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    let known = KNOWN.get_or_init(Default::default);
    let key = metadata::artist_key(&artist.name);
    if let Some(found) = known.lock().unwrap().get(&key) { return Ok(found.clone()); }
    let local = local_artists().lock().unwrap().get(&key).and_then(|artist| artist.mbid.clone());
    let found = if local.is_some() { local } else {
        let mut url = Url::parse("https://musicbrainz.org/ws/2/artist").map_err(|_| ())?;
        let quoted = artist.name.replace('\\', "\\\\").replace('"', "\\\"");
        url.query_pairs_mut().append_pair("query", &format!("artist:\"{quoted}\" OR alias:\"{quoted}\""))
            .append_pair("limit", "20").append_pair("fmt", "json");
        exact_artist(&json(url).await?, &artist.name)
    };
    let mut known = known.lock().unwrap();
    if known.len() >= 20_000 { known.clear(); }
    known.insert(key, found.clone());
    Ok(found)
}

async fn linked_wikidata_artist(artist: &ArtistLookup) -> Result<Option<String>, ()> {
    let base = "https://musicbrainz.org/ws/2/artist";
    let Some(id) = musicbrainz_of(artist).await? else { return Ok(None); };
    let mut url = Url::parse(&format!("{base}/{id}")).map_err(|_| ())?;
    url.query_pairs_mut().append_pair("inc", "url-rels").append_pair("fmt", "json");
    let metadata = json(url).await?;
    if metadata.get("id").and_then(Value::as_str) != Some(id.as_str()) { return Ok(None); }
    // The same answer names the artist's page on Discogs: kept for the portrait Discogs may have.
    if let Some(discogs) = discogs_item(&metadata) {
        let mut known = discogs_ids().lock().unwrap();
        if known.len() >= 20_000 { known.clear(); }
        known.insert(artist.key(), discogs);
    }
    Ok(wikidata_item(&metadata))
}

/// Discogs' key and secret for Aster (free, from a Discogs account, under Settings › Developers). Empty:
/// Discogs is not asked. Kodi's artist scraper reads the same pictures the same way, through the link
/// MusicBrainz keeps to the artist's Discogs page, so the artist is never guessed from its name.
const DISCOGS_KEY: &str = "";
const DISCOGS_SECRET: &str = "";

fn discogs_ids() -> &'static Mutex<HashMap<String, String>> {
    static KNOWN: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    KNOWN.get_or_init(Default::default)
}

fn discogs_item(artist: &Value) -> Option<String> {
    let mut matches = artist.get("relations")?.as_array()?.iter().filter_map(|relation| {
        if relation.get("type")?.as_str()? != "discogs" { return None; }
        let url = commons_url(relation.pointer("/url/resource")?.as_str()?, "www.discogs.com")?;
        let id = url.path().strip_prefix("/artist/")?;
        (!id.is_empty() && id.len() <= 12 && id.bytes().all(|byte| byte.is_ascii_digit())).then(|| id.to_owned())
    });
    let item = matches.next()?;
    matches.all(|entry| entry == item).then_some(item)
}

fn discogs_image(raw: &str) -> bool {
    ["i.discogs.com", "img.discogs.com"].iter().any(|host| commons_url(raw, host).is_some_and(|url| url.query().is_none()))
}

fn discogs_picture(data: &Value, id: &str) -> Option<Portrait> {
    let images = data.get("images")?.as_array()?;
    let image = images.iter().find(|image| image["type"].as_str() == Some("primary")).or_else(|| images.first())?;
    let url = image["uri"].as_str().filter(|url| discogs_image(url))?;
    if image["width"].as_u64().is_some_and(|width| width < 300) { return None; }
    Some(Portrait { url: url.into(), source: format!("https://www.discogs.com/artist/{id}") })
}

async fn discogs_portrait(artist: &ArtistLookup) -> Option<Portrait> {
    if DISCOGS_KEY.is_empty() || DISCOGS_SECRET.is_empty() { return None; }
    // The link comes with the MusicBrainz answer the Wikidata lookup already asked for.
    let _ = wikidata_of(artist).await;
    let id = discogs_ids().lock().unwrap().get(&artist.key()).cloned()?;
    let mut url = Url::parse(&format!("https://api.discogs.com/artists/{id}")).ok()?;
    url.query_pairs_mut().append_pair("key", DISCOGS_KEY).append_pair("secret", DISCOGS_SECRET);
    discogs_picture(&json(url).await.ok()?, &id)
}

/// A picture hosted by Wikimedia for one Wikipedia (an article's lead picture that is not on Commons).
fn wikipedia_image(raw: &str) -> Option<Url> {
    let mut url = commons_url(raw, "upload.wikimedia.org")?;
    let mut parts = url.path().strip_prefix("/wikipedia/")?.split('/');
    let site = parts.next()?;
    if site.is_empty() || site.len() > 12 || !site.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') || parts.next().is_none() { return None; }
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

fn valid_portrait(raw: &str) -> bool {
    commons_image(raw).is_some() || wikipedia_image(raw).is_some() || discogs_image(raw) || ["cdn-images.dzcdn.net", "e-cdns-images.dzcdn.net"]
        .iter().any(|host| commons_url(raw, host).is_some_and(|url| url.path().starts_with("/images/artist/")))
}

fn matched_recording(data: &Value, artist: &str, title: &str) -> Option<Portrait> {
    let normalize = |value: &str| value.chars().filter(|ch| ch.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let title = normalize(title);
    if title.is_empty() { return None; }
    let mut matches = data["data"].as_array()?.iter().filter(|row| {
        row["artist"]["name"].as_str().is_some_and(|name| name.trim().to_lowercase() == artist.trim().to_lowercase())
            && ["title", "title_short"].iter().any(|field| row[*field].as_str().is_some_and(|value| normalize(value) == title))
    });
    let row = matches.next()?;
    let artist_id = row["artist"]["id"].as_u64()?;
    if artist_id == 0 || matches.any(|other| other["artist"]["id"].as_u64() != Some(artist_id)) { return None; }
    let url = row["artist"]["picture_xl"].as_str()?;
    if !valid_portrait(url) || url.contains("/artist//") { return None; }
    Some(Portrait { url: url.into(), source: format!("https://www.deezer.com/artist/{artist_id}") })
}

async fn fetch(artist: &ArtistLookup) -> Result<Option<Portrait>, ()> {
    if let Some(track) = artist.track.as_ref().filter(|track| !track.is_empty()) {
        let quote = |text: &str| text.replace(['"', '\\'], " ").chars().take(180).collect::<String>();
        let mut url = Url::parse("https://api.deezer.com/search").map_err(|_| ())?;
        url.query_pairs_mut().append_pair("q", &format!("artist:\"{}\" track:\"{}\"", quote(&artist.name), quote(track)))
            .append_pair("limit", "10");
        if let Ok(data) = json(url).await {
            if let Some(image) = matched_recording(&data, &artist.name, track) { return Ok(Some(image)); }
        }
    }
    if let Some(image) = deezer_artist(artist).await { return Ok(Some(image)); }
    if let Some(image) = fetch_commons(artist).await? { return Ok(Some(image)); }
    if let Some(image) = wikipedia_lead(artist).await { return Ok(Some(image)); }
    Ok(discogs_portrait(artist).await)
}

/// Andrea, 22 Dec: «potresti espandere le source da cui vengono prese? Possibilmente in risoluzioni decenti?»
/// Portraits: TheAudioDB (by name, then by MusicBrainz id), Deezer by a song of the artist, Deezer by the
/// artist's name, Wikidata's picture on Commons, the lead picture of the artist's Wikipedia article.
/// Backgrounds: TheAudioDB's fan art, then a wide photo from the artist's own category on Commons.
/// Deezer by name: the one artist with exactly this name, or the one followed at least twice as much as its
/// namesakes (Deezer often files the same band twice, «THE FATBACK BAND» and «Fatback Band»).
fn named_deezer_artist(data: &Value, artist: &str) -> Option<Portrait> {
    let name = metadata::artist_key(artist);
    let mut rows: Vec<&Value> = data["data"].as_array()?.iter()
        .filter(|row| row["name"].as_str().is_some_and(|value| metadata::artist_key(value) == name)).collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row["nb_fan"].as_u64().unwrap_or(0)));
    let first = rows.first()?;
    let fans = first["nb_fan"].as_u64().unwrap_or(0);
    if rows.get(1).is_some_and(|second| fans < 2 * second["nb_fan"].as_u64().unwrap_or(0).max(1)) { return None; }
    let id = first["id"].as_u64().filter(|id| *id != 0)?;
    let url = first["picture_xl"].as_str()?;
    if !valid_portrait(url) || url.contains("/artist//") { return None; }
    Some(Portrait { url: url.into(), source: format!("https://www.deezer.com/artist/{id}") })
}

async fn deezer_named(name: &str) -> Option<Value> {
    let mut url = Url::parse("https://api.deezer.com/search/artist").ok()?;
    url.query_pairs_mut().append_pair("q", &name.chars().take(180).collect::<String>()).append_pair("limit", "10");
    json(url).await.ok()
}

async fn deezer_artist(artist: &ArtistLookup) -> Option<Portrait> {
    for name in std::iter::once(artist.name.trim().to_owned()).chain(other_names(&artist.name)) {
        let Some(data) = deezer_named(&name).await else { continue; };
        if let Some(found) = named_deezer_artist(&data, &name) { return Some(found); }
    }
    None
}

/// Every picture Deezer has under this name, for the person choosing by hand: namesakes included.
pub(crate) async fn deezer_choices(name: &str) -> Vec<String> {
    let mut found = Vec::new();
    for name in std::iter::once(name.trim().to_owned()).chain(other_names(name)) {
        let Some(data) = deezer_named(&name).await else { continue; };
        let key = metadata::artist_key(&name);
        found.extend(data["data"].as_array().into_iter().flatten()
            .filter(|row| row["name"].as_str().is_some_and(|value| metadata::artist_key(value) == key))
            .filter_map(|row| row["picture_xl"].as_str().filter(|url| valid_portrait(url) && !url.contains("/artist//")).map(str::to_owned)));
    }
    found
}

/// The artist's Wikidata item, asked once per artist and kept for the next question about it.
async fn wikidata_of(artist: &ArtistLookup) -> Result<Option<String>, ()> {
    static KNOWN: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    let known = KNOWN.get_or_init(Default::default);
    let key = artist.key();
    if let Some(found) = known.lock().unwrap().get(&key) { return Ok(found.clone()); }
    let found = linked_wikidata_artist(artist).await?;
    let mut known = known.lock().unwrap();
    if known.len() >= 20_000 { known.clear(); }
    known.insert(key, found.clone());
    Ok(found)
}

fn lead_image(data: &Value) -> Option<Portrait> {
    let page = data.pointer("/query/pages/0")?;
    let title = page.get("title")?.as_str()?;
    let raw = page.pointer("/thumbnail/source")?.as_str()?;
    let url = commons_image(raw).or_else(|| wikipedia_image(raw))?;
    let lower = url.path().to_ascii_lowercase();
    if !(lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".png") || lower.ends_with(".webp")) { return None; }
    let mut source = Url::parse("https://en.wikipedia.org/wiki/").ok()?;
    source.path_segments_mut().ok()?.pop_if_empty().push(&title.replace(' ', "_"));
    Some(Portrait { url: url.into(), source: source.into() })
}

/// The lead picture of the artist's English Wikipedia article, for artists Wikidata has no picture of.
async fn article_title(artist: &ArtistLookup) -> Option<String> {
    let entity = wikidata_of(artist).await.ok()??;
    let mut url = Url::parse("https://www.wikidata.org/w/api.php").ok()?;
    url.query_pairs_mut().append_pair("action", "wbgetentities").append_pair("ids", &entity)
        .append_pair("props", "sitelinks").append_pair("sitefilter", "enwiki").append_pair("format", "json");
    let links = json(url).await.ok()?;
    let title = links.pointer(&format!("/entities/{entity}/sitelinks/enwiki/title"))?.as_str()?.to_owned();
    (!title.is_empty() && title.len() <= 240).then_some(title)
}

/// The pictures of the artist's English Wikipedia article, with their sizes.
async fn article_files(artist: &ArtistLookup) -> Option<Value> {
    let title = article_title(artist).await?;
    let mut url = Url::parse("https://en.wikipedia.org/w/api.php").ok()?;
    url.query_pairs_mut().append_pair("action", "query").append_pair("generator", "images").append_pair("gimlimit", "50")
        .append_pair("titles", &title).append_pair("prop", "imageinfo").append_pair("iiprop", "url|size|mime")
        .append_pair("iiurlwidth", "1920").append_pair("format", "json").append_pair("formatversion", "2");
    json(url).await.ok()
}

async fn wikipedia_lead(artist: &ArtistLookup) -> Option<Portrait> {
    let title = article_title(artist).await?;
    let mut url = Url::parse("https://en.wikipedia.org/w/api.php").ok()?;
    url.query_pairs_mut().append_pair("action", "query").append_pair("titles", &title)
        .append_pair("prop", "pageimages").append_pair("piprop", "thumbnail").append_pair("pithumbsize", "1000")
        .append_pair("format", "json").append_pair("formatversion", "2");
    lead_image(&json(url).await.ok()?)
}

/// A wide photo for the background out of the files of the artist's category on Commons: a JPEG, at least
/// 1280 wide, shaped like a screen, the closest to 16:9 first. Logos, signatures, records and the like are left out.
fn category_background(data: &Value, portrait: Option<&str>) -> Option<String> {
    wide_photos(data, portrait).into_iter().next()
}

/// The photographs among the files of a Commons category or of a Wikipedia article: width, height, address.
fn photos(data: &Value) -> Vec<(u32, u32, String)> {
    const NOT_A_PHOTO: [&str; 16] = ["logo", "signature", "autograph", "cover", "album", "poster", "map", "grave", "tomb",
        "plaque", "star", "statue", "house", "street", "ticket", "wordmark"];
    data.pointer("/query/pages").and_then(Value::as_array).into_iter().flatten().filter_map(|page| {
        let title = page.get("title")?.as_str()?.to_lowercase();
        if NOT_A_PHOTO.iter().any(|word| title.contains(word)) { return None; }
        let info = page.pointer("/imageinfo/0")?;
        if info.get("mime")?.as_str()? != "image/jpeg" { return None; }
        let (width, height) = (info.get("width")?.as_u64()? as u32, info.get("height")?.as_u64()? as u32);
        if height == 0 { return None; }
        let raw = info.get("thumburl").or_else(|| info.get("url"))?.as_str()?;
        Some((width, height, String::from(commons_image(raw).or_else(|| wikipedia_image(raw))?)))
    }).collect()
}

/// The file a picture's address names, whatever the width it is served at («1920px-Name.jpg» is «Name.jpg»).
fn file_name(url: &str) -> &str {
    let name = url.rsplit('/').next().unwrap_or(url);
    match name.split_once("px-") {
        Some((width, rest)) if !width.is_empty() && width.bytes().all(|byte| byte.is_ascii_digit()) => rest,
        _ => name,
    }
}

/// Photographs shaped like a screen, at least 1280 wide, the closest to 16:9 first.
fn wide_photos(data: &Value, portrait: Option<&str>) -> Vec<String> {
    let mut found: Vec<(u32, u32, String)> = photos(data).into_iter().filter_map(|(width, height, url)| {
        let shape = width as f64 / height as f64;
        if width < 1280 || !(1.3..=2.4).contains(&shape) { return None; }
        if portrait.is_some_and(|portrait| file_name(portrait) == file_name(&url)) { return None; }
        Some((((shape - 16.0 / 9.0).abs() * 100.0) as u32, u32::MAX - width, url))
    }).collect();
    found.sort();
    found.into_iter().map(|(_, _, url)| url).collect()
}

/// Photographs shaped like a portrait, at least 500 wide, the largest first.
fn tall_photos(data: &Value) -> Vec<String> {
    let mut found: Vec<(u32, String)> = photos(data).into_iter().filter_map(|(width, height, url)| {
        let shape = width as f64 / height as f64;
        (width >= 500 && (0.55..=1.25).contains(&shape)).then_some((u32::MAX - width, url))
    }).collect();
    found.sort();
    found.into_iter().map(|(_, url)| url).collect()
}

/// What the picker offers besides TheAudioDB and Deezer: Wikidata's picture, the lead picture of the
/// Wikipedia article, then every fitting photograph of the Commons category and of the article.
pub(crate) async fn photo_choices(artist: &ArtistLookup, portrait: bool) -> Vec<String> {
    // Asked first and alone: the answers below all start from it, and it is kept for them.
    let _ = wikidata_of(artist).await;
    let (category, article) = tokio::join!(category_files(artist), article_files(artist));
    let mut found = Vec::new();
    if portrait {
        if let Ok(Some(picture)) = fetch_commons(artist).await { found.push(picture.url); }
        if let Some(picture) = wikipedia_lead(artist).await { found.push(picture.url); }
    }
    for files in [category.ok().flatten(), article].into_iter().flatten() {
        found.extend(if portrait { tall_photos(&files) } else { wide_photos(&files, None) });
    }
    found
}

async fn fetch_background(artist: &ArtistLookup, portrait: Option<&str>) -> Result<Option<String>, ()> {
    if let Some(files) = category_files(artist).await? {
        if let Some(found) = category_background(&files, portrait) { return Ok(Some(found)); }
    }
    // No wide photo in the category: one of the artist's Wikipedia article.
    Ok(article_files(artist).await.and_then(|files| category_background(&files, portrait)))
}

async fn category_files(artist: &ArtistLookup) -> Result<Option<Value>, ()> {
    let Some(entity) = wikidata_of(artist).await? else { return Ok(None); };
    let mut url = Url::parse("https://www.wikidata.org/w/api.php").map_err(|_| ())?;
    url.query_pairs_mut().append_pair("action", "wbgetclaims").append_pair("entity", &entity)
        .append_pair("property", "P373").append_pair("format", "json");
    let claims = json(url).await?;
    let Some(category) = claims.pointer("/claims/P373/0/mainsnak/datavalue/value").and_then(Value::as_str)
        .filter(|name| !name.is_empty() && name.len() <= 240 && !name.contains(['|', '#'])) else { return Ok(None); };
    let mut url = Url::parse("https://commons.wikimedia.org/w/api.php").map_err(|_| ())?;
    url.query_pairs_mut().append_pair("action", "query").append_pair("generator", "categorymembers")
        .append_pair("gcmtitle", &format!("Category:{category}")).append_pair("gcmtype", "file").append_pair("gcmlimit", "80")
        .append_pair("prop", "imageinfo").append_pair("iiprop", "url|size|mime").append_pair("iiurlwidth", "1920")
        .append_pair("format", "json").append_pair("formatversion", "2");
    Ok(Some(json(url).await?))
}

async fn fetch_commons(artist: &ArtistLookup) -> Result<Option<Portrait>, ()> {
    let Some(entity) = wikidata_of(artist).await? else { return Ok(None); };
    let mut url = Url::parse("https://www.wikidata.org/w/api.php").map_err(|_| ())?;
    url.query_pairs_mut().append_pair("action", "wbgetclaims").append_pair("entity", &entity)
        .append_pair("property", "P18").append_pair("format", "json");
    let claims = json(url).await?;
    let Some(file) = image_file(&claims) else { return Ok(None); };
    let mut url = Url::parse("https://commons.wikimedia.org/w/api.php").map_err(|_| ())?;
    url.query_pairs_mut().append_pair("action", "query").append_pair("titles", &format!("File:{file}"))
        .append_pair("prop", "imageinfo").append_pair("iiprop", "url").append_pair("iiurlwidth", "1000")
        .append_pair("format", "json").append_pair("formatversion", "2");
    let file_details = json(url).await?;
    Ok(image_info(&file_details))
}

const BIO_LANGUAGES: [&str; 6] = ["en", "it", "de", "es", "fr", "ru"];
const MAX_BIO_CACHE: usize = 256;

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct ArtistBio {
    description: String,
    source: String,
    language: String,
}

struct ArtistDescriptions {
    source: String,
    localized: HashMap<&'static str, String>,
}

impl ArtistDescriptions {
    fn from_wikidata(data: &Value, id: &str) -> Option<Self> {
        let entity = data.get("entities")?.get(id)?;
        if entity.get("id").and_then(Value::as_str) != Some(id) { return None; }
        let descriptions = entity.get("descriptions")?;
        let localized: HashMap<_, _> = BIO_LANGUAGES.into_iter().filter_map(|language| {
            let entry = descriptions.get(language)?;
            if entry.get("language")?.as_str()? != language { return None; }
            let description = entry.get("value")?.as_str()?.trim();
            (!description.is_empty() && description.chars().count() <= 250
                && !description.chars().any(char::is_control)).then(|| (language, description.to_owned()))
        }).collect();
        (!localized.is_empty()).then(|| Self { source: format!("https://www.wikidata.org/wiki/{id}"), localized })
    }

    fn in_language(&self, language: &str) -> Option<ArtistBio> {
        let requested = language.split(['-', '_']).next()?.to_ascii_lowercase();
        let (language, description) = self.localized.get_key_value(requested.as_str())
            .or_else(|| self.localized.get_key_value("en"))?;
        Some(ArtistBio { description: description.clone(), source: self.source.clone(), language: (*language).into() })
    }
}

fn biography_excerpt(extract: &str) -> Option<String> {
    let mut text = String::new();
    for paragraph in extract.lines().map(str::trim)
        .filter(|line| line.chars().count() > 40 && !line.starts_with('='))
    {
        if !text.is_empty() { text.push(' '); }
        text.push_str(paragraph);
        if text.chars().count() >= 280 { break; }
    }
    if text.is_empty() { return None; }
    if text.chars().count() <= 650 { return Some(text); }
    let short: String = text.chars().take(650).collect();
    if let Some(end) = short.rfind(". ").filter(|end| *end > 220) { return Some(short[..=end].to_owned()); }
    Some(format!("{}…", short.rsplit_once(' ').map(|(part, _)| part).unwrap_or(&short)))
}

async fn fetch_artist_descriptions(artist: &ArtistLookup, requested: &str) -> Result<Option<ArtistDescriptions>, ()> {
    let Some(id) = linked_wikidata_artist(artist).await? else { return Ok(None); };
    let mut url = Url::parse("https://www.wikidata.org/w/api.php").map_err(|_| ())?;
    url.query_pairs_mut().append_pair("action", "wbgetentities").append_pair("ids", &id)
        .append_pair("props", "descriptions|sitelinks").append_pair("sitefilter", &BIO_LANGUAGES.map(|lang| format!("{lang}wiki")).join("|")).append_pair("languages", &BIO_LANGUAGES.join("|"))
        .append_pair("format", "json");
    let data = json(url).await?;
    if data.get("error").is_some() { return Err(()); }
    let requested = BIO_LANGUAGES.iter().copied().find(|lang| *lang == requested).unwrap_or("en");
    for lang in [requested, "en"] {
        let Some(title) = data["entities"][&id]["sitelinks"][format!("{lang}wiki")]["title"].as_str() else { continue };
        let host = format!("{lang}.wikipedia.org");
        let mut url = Url::parse(&format!("https://{host}/w/api.php")).map_err(|_| ())?;
        url.query_pairs_mut().append_pair("action", "query").append_pair("format", "json")
            .append_pair("formatversion", "2").append_pair("prop", "extracts|info")
            .append_pair("inprop", "url").append_pair("explaintext", "1")
            .append_pair("exchars", "1200").append_pair("titles", title);
        if let Ok(page) = json(url).await {
            let page = &page["query"]["pages"][0];
            let Some(source) = page["fullurl"].as_str().filter(|url| commons_url(url, &host).is_some()) else { continue; };
            if let Some(text) = page["extract"].as_str().and_then(biography_excerpt) {
                return Ok(Some(ArtistDescriptions { source: source.to_owned(), localized: [(lang, text)].into() }));
            }
        }
        if requested == "en" { break; }
    }
    Ok(ArtistDescriptions::from_wikidata(&data, &id))
}

async fn named_artist_bio(name: &str, requested: &str) -> Option<ArtistDescriptions> {
    // A missing MusicBrainz relationship must not hide an exact musician article.
    for lang in [requested, "en"] {
        let lang = BIO_LANGUAGES.iter().copied().find(|known| *known == lang).unwrap_or("en");
        let host = format!("{lang}.wikipedia.org");
        let mut url = Url::parse(&format!("https://{host}/api/rest_v1/page/summary/")).ok()?;
        url.path_segments_mut().ok()?.pop_if_empty().push(&name.replace(' ', "_"));
        if let Ok(data) = json(url).await {
            let description = data["description"].as_str().unwrap_or("").to_lowercase();
            let musician = ["music", "singer", "songwriter", "band", "rapper", "cantant", "chante", "groupe", "sänger", "sängerin", "cantor", "cantaut", "grupo", "músic", "compos", "jazz", "pianist", "artista", "artiste", "duo"].iter().any(|term| description.contains(term));
            if musician && data["type"].as_str() == Some("standard") {
                if let (Some(text), Some(source)) = (data["extract"].as_str().and_then(biography_excerpt), data["content_urls"]["desktop"]["page"].as_str().filter(|s| commons_url(s, &host).is_some())) {
                    return Some(ArtistDescriptions { source: source.into(), localized: [(lang, text)].into() });
                }
            }
        }
        if lang == "en" { break; }
    }
    None
}
const BIO_CACHE_FILE: &str = "music-artist-bios-v1.json";
const BIO_POSITIVE_TTL: i64 = 30 * 86_400;
const BIO_NEGATIVE_TTL: i64 = 3 * 86_400;

#[derive(Clone, Deserialize, Serialize)]
struct StoredBio {
    checked: i64,
    bio: Option<ArtistBio>,
}

type BioDisk = HashMap<String, StoredBio>;

fn bio_disk(app: &AppHandle) -> &'static Mutex<BioDisk> {
    static DISK: OnceLock<Mutex<BioDisk>> = OnceLock::new();
    DISK.get_or_init(|| {
        let file = app.state::<crate::store::AppState>().dir().join(BIO_CACHE_FILE);
        Mutex::new(std::fs::read(file).ok().filter(|data| data.len() <= 4 * 1024 * 1024)
            .and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default())
    })
}

fn store_bio(app: &AppHandle, key: String, bio: Option<ArtistBio>) {
    let data = {
        let mut disk = bio_disk(app).lock().unwrap();
        if disk.len() >= 2048 {
            if let Some(oldest) = disk.iter().min_by_key(|(_, entry)| entry.checked).map(|(key, _)| key.clone()) { disk.remove(&oldest); }
        }
        disk.insert(key, StoredBio { checked: crate::model::now(), bio });
        serde_json::to_vec(&*disk)
    };
    if let Ok(data) = data {
        let file = app.state::<crate::store::AppState>().dir().join(BIO_CACHE_FILE);
        let temporary = file.with_extension("tmp");
        if std::fs::write(&temporary, data).is_ok() { let _ = std::fs::rename(temporary, file); }
    }
}

/// TheAudioDB biography (public project key), in the requested language or English.
async fn audiodb_bio(artist: &ArtistLookup, language: &str) -> Option<ArtistBio> {
    let mut url = Url::parse("https://www.theaudiodb.com/api/v1/json/123/search.php").ok()?;
    url.query_pairs_mut().append_pair("s", &artist.name);
    let data = json(url).await.ok()?;
    let row = artist_artwork::selected_artist(&data, artist.name.trim())?;
    if let (Some(expected), Some(found)) = (&artist.mbid, row["strMusicBrainzID"].as_str().filter(|id| !id.is_empty())) {
        if !expected.eq_ignore_ascii_case(found) { return None; }
    }
    let id = row["idArtist"].as_str().filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))?;
    [language, "en"].into_iter().find_map(|lang| {
        let text = row[format!("strBiography{}", lang.to_ascii_uppercase())].as_str()?;
        Some(ArtistBio { description: biography_excerpt(text)?, source: format!("https://www.theaudiodb.com/artist/{id}"), language: lang.into() })
    })
}

#[tauri::command]
pub(crate) async fn music_artist_bio(app: AppHandle, artist: String, language: String, mbid: Option<String>) -> Option<ArtistBio> {
    let name = artist.trim();
    if name.is_empty() || name.chars().count() > 160 || name.chars().any(char::is_control) { return None; }
    let language = language.split(['-', '_']).next().unwrap_or("en").to_ascii_lowercase();
    // 1. artist.nfo beside the music.
    let local = local_artists().lock().unwrap().get(&metadata::artist_key(name)).cloned();
    if let Some(text) = local.as_ref().and_then(|local| local.biography.as_deref()).and_then(|text| metadata::short_biography(text, 650)) {
        return Some(ArtistBio { description: text, source: String::new(), language });
    }
    let mbid = mbid.and_then(|id| musicbrainz_id(&id)).or_else(|| local.and_then(|local| local.mbid));
    let artist = ArtistLookup { name: name.into(), mbid, track: None };
    let key = (artist.key(), language.clone());
    let disk_key = format!("{}|{}", key.0, key.1);
    // 2. Disk cache: never ask again within the TTL.
    if let Some(stored) = bio_disk(&app).lock().unwrap().get(&disk_key) {
        let ttl = if stored.bio.is_some() { BIO_POSITIVE_TTL } else { BIO_NEGATIVE_TTL };
        if crate::model::now() - stored.checked < ttl { return stored.bio.clone(); }
    }
    type Cache = HashMap<(String, String), (Instant, Option<ArtistDescriptions>)>;
    static CACHE: OnceLock<tokio::sync::Mutex<Cache>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().await;
    cache.retain(|_, (time, descriptions)| time.elapsed() < Duration::from_secs(if descriptions.is_some() { 86_400 } else { 900 }));
    if let Some((_, descriptions)) = cache.get(&key) {
        return descriptions.as_ref().and_then(|all| all.in_language(&language));
    }
    drop(cache);
    // 3. Wikipedia through MusicBrainz/Wikidata, or the exact article; then TheAudioDB.
    let linked = tokio::time::timeout(Duration::from_secs(8), fetch_artist_descriptions(&artist, &language));
    let direct = tokio::time::timeout(Duration::from_secs(8), named_artist_bio(name, &language));
    let (linked, direct) = tokio::join!(linked, direct);
    let reached = matches!(linked, Ok(Ok(_)));
    let descriptions = linked.ok().and_then(Result::ok).flatten().or_else(|| direct.ok().flatten());
    let mut current = descriptions.as_ref().and_then(|all| all.in_language(&language));
    if current.is_none() {
        current = tokio::time::timeout(Duration::from_secs(8), audiodb_bio(&artist, &language)).await.ok().flatten();
    }
    let mut cache = CACHE.get_or_init(Default::default).lock().await;
    if cache.len() >= MAX_BIO_CACHE {
        if let Some(oldest) = cache.iter().min_by_key(|(_, (time, _))| time).map(|(key, _)| key.clone()) {
            cache.remove(&oldest);
        }
    }
    cache.insert(key, (Instant::now(), descriptions));
    drop(cache);
    // A network failure is not "no biography": only answers are kept on disk.
    if reached || current.is_some() { store_bio(&app, disk_key, current.clone()); }
    current
}

/// Letters and digits alone, lower case: how a title is compared with an article's.
fn folded(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The record's own name: «(Deluxe Edition)», «[Remastered]» and « - 2011 Remaster» are editions of it.
fn album_plain_title(album: &str) -> String {
    let mut title = album.trim();
    loop {
        let cut = title.strip_suffix(')').and_then(|rest| rest.rfind('(')).or_else(|| title.strip_suffix(']').and_then(|rest| rest.rfind('[')));
        match cut { Some(at) if at > 0 => title = title[..at].trim_end(), _ => break }
    }
    if let Some((name, edition)) = title.rsplit_once(" - ") {
        let edition = edition.to_lowercase();
        if ["remaster", "deluxe", "edition", "version", "anniversary", "expanded", "bonus"].iter().any(|word| edition.contains(word)) { title = name.trim_end(); }
    }
    title.to_owned()
}

/// The opening of an article, as paragraphs: whole sentences, about a screen's worth.
fn album_excerpt(extract: &str) -> Option<String> {
    let mut text = String::new();
    for paragraph in extract.lines().map(str::trim).filter(|line| line.chars().count() > 40 && !line.starts_with('=')) {
        if text.chars().count() + paragraph.chars().count() > 760 && !text.is_empty() { break; }
        if !text.is_empty() { text.push('\n'); }
        text.push_str(paragraph);
    }
    if text.is_empty() { return None; }
    if text.chars().count() <= 760 { return Some(text); }
    let short: String = text.chars().take(760).collect();
    if let Some(end) = short.rfind(". ").filter(|end| *end > 220) { return Some(short[..=end].to_owned()); }
    Some(format!("{}…", short.rsplit_once(' ').map(|(part, _)| part).unwrap_or(&short)))
}

/// An article's opening says it is a record, before it says it is a song.
fn about_a_record(opening: &str) -> bool {
    let opening: String = opening.chars().take(420).collect::<String>().to_lowercase();
    let first = |words: &[&str]| words.iter().filter_map(|word| opening.find(word)).min();
    let record = first(&["album", "álbum", "альбом", "soundtrack", "colonna sonora", "mixtape", "extended play", " ep ", "bande originale", "アルバム", "专辑", "專輯", "앨범", "albümü", "albumi", "albumu", "płyta", "άλμπουμ", "อัลบั้ม"]);
    let song = first(&[" song ", " single ", "singolo", "canzone", "chanson", "canción", " lied ", "песня", "sencillo"]);
    match (record, song) { (Some(record), Some(song)) => record < song, (Some(_), None) => true, _ => false }
}

async fn album_article(album: &str, artist: &str, requested: &str) -> Result<Option<ArtistBio>, ()> {
    let plain = album_plain_title(album);
    let (wanted, by) = (folded(&plain), folded(artist));
    if wanted.is_empty() || by.is_empty() { return Ok(None); }
    let mut reached = false;
    for lang in [requested, "en"] {
        let host = format!("{lang}.wikipedia.org");
        let Ok(mut search) = Url::parse(&format!("https://{host}/w/api.php")) else { continue };
        search.query_pairs_mut().append_pair("action", "query").append_pair("format", "json").append_pair("formatversion", "2")
            .append_pair("list", "search").append_pair("srlimit", "5").append_pair("srsearch", &format!("{plain} {artist}"));
        let Ok(hits) = json(search).await else { if lang == "en" { break; } continue };
        reached = true;
        let titles: Vec<String> = hits["query"]["search"].as_array().into_iter().flatten()
            .filter_map(|hit| hit["title"].as_str()).filter(|title| folded(title).contains(&wanted) && folded(title) != by)
            .take(3).map(str::to_owned).collect();
        for title in titles {
            let Ok(mut url) = Url::parse(&format!("https://{host}/w/api.php")) else { continue };
            url.query_pairs_mut().append_pair("action", "query").append_pair("format", "json").append_pair("formatversion", "2")
                .append_pair("prop", "extracts|info|pageprops").append_pair("inprop", "url").append_pair("explaintext", "1")
                .append_pair("exintro", "1").append_pair("redirects", "1").append_pair("titles", &title);
            let Ok(page) = json(url).await else { continue };
            let page = &page["query"]["pages"][0];
            if page["pageprops"].get("disambiguation").is_some() { continue; }
            let Some(extract) = page["extract"].as_str() else { continue };
            // The record of this artist, not another work of the same name.
            if !folded(extract).contains(&by) || !about_a_record(extract) { continue; }
            let Some(source) = page["fullurl"].as_str().filter(|url| commons_url(url, &host).is_some()) else { continue };
            if let Some(description) = album_excerpt(extract) {
                return Ok(Some(ArtistBio { description, source: source.to_owned(), language: lang.to_owned() }));
            }
        }
        if lang == "en" { break; }
    }
    if reached { Ok(None) } else { Err(()) }
}

/// What a record is, in the interface language where its article exists, in English otherwise: shown on the
/// album pages of local music and of Spotify, as YouTube Music's own pages show theirs.
#[tauri::command]
pub(crate) async fn music_album_about(app: AppHandle, album: String, artist: String, language: String) -> Option<ArtistBio> {
    let (album, artist) = (album.trim(), artist.trim());
    let fine = |text: &str| !text.is_empty() && text.chars().count() <= 200 && !text.chars().any(char::is_control);
    if !fine(album) || !fine(artist) || metadata::is_various_artists(artist) { return None; }
    let language = language.split(['-', '_']).next().unwrap_or("en").to_ascii_lowercase();
    let language = if (2..=3).contains(&language.len()) && language.bytes().all(|b| b.is_ascii_lowercase()) { language } else { "en".to_owned() };
    let key = format!("album|{}|{}|{language}", folded(&album_plain_title(album)), folded(artist));
    if let Some(stored) = bio_disk(&app).lock().unwrap().get(&key) {
        let ttl = if stored.bio.is_some() { BIO_POSITIVE_TTL } else { BIO_NEGATIVE_TTL };
        if crate::model::now() - stored.checked < ttl { return stored.bio.clone(); }
    }
    // The first artist of a credit names the record in its article.
    let first = metadata::split_artist_credit(artist).into_iter().next().unwrap_or_else(|| artist.to_owned());
    let found = tokio::time::timeout(Duration::from_secs(8), album_article(album, &first, &language)).await.ok()?.ok()?;
    store_bio(&app, key, found.clone());
    found
}

#[derive(Clone, Serialize)]
struct PortraitReady {
    artist: String,
    portrait: Option<String>,
    background: Option<String>,
    source: Option<String>,
    #[serde(rename = "scanId", skip_serializing_if = "Option::is_none")]
    scan_id: Option<String>,
}

// Keep provider URLs in the index. Only files derived from validated URLs in
// Aster's own cache may enter the asset scope, never paths read from JSON.
fn image_stem(directory: &Path, url: &str) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    directory.join(format!("{:x}", Sha256::digest(url.as_bytes())))
}

fn stored_image(directory: &Path, url: &str) -> Option<std::path::PathBuf> {
    let lookup = |url: &str| {
        let stem = image_stem(directory, url);
        ["jpg", "png", "webp"].into_iter().map(|ext| stem.with_extension(ext)).find(|path| path.is_file())
    };
    lookup(url).or_else(|| {
        let old = artist_artwork::image_url(url)?;
        lookup(artist_artwork::r2_copy(&old)?.as_str())
    })
}

impl Cached {
    /// Older caches may use the wide thumbnail for both images. Keep the
    /// portrait and let the next lookup find a separate backdrop.
    fn drop_portrait_as_background(&mut self) {
        if self.portrait.as_ref().zip(self.background.as_ref()).is_some_and(|(p, bg)| artist_artwork::same_image(&p.url, bg)) {
            self.background = None;
        }
    }

    fn has_files(&self, directory: &Path) -> bool {
        self.portrait.as_ref().is_none_or(|p| stored_image(directory, &p.url).is_some())
            && self.background.as_ref().is_none_or(|url| stored_image(directory, url).is_some())
    }

    pub(crate) fn for_display(mut self, app: &AppHandle) -> Self {
        let directory = image_directory(app);
        let local = |url: &str| {
            let path = stored_image(&directory, url)?;
            app.asset_protocol_scope().allow_file(&path).ok()?;
            Some(path.to_string_lossy().trim_start_matches(r"\\?\").to_owned())
        };
        if let Some(p) = &mut self.portrait {
            if let Some(path) = local(&p.url) { p.url = path; }
        }
        if let Some(path) = self.background.as_deref().and_then(local) { self.background = Some(path); }
        self
    }
}

fn image_directory(app: &AppHandle) -> std::path::PathBuf {
    app.state::<crate::store::AppState>().dir().join("music-metadata").join("artists")
}

/// Long edge of a kept artist picture: a portrait is drawn small, a background fills the screen.
const PORTRAIT_EDGE: u32 = 1000;
const BACKGROUND_EDGE: u32 = 1920;

/// Andrea, 22 Dec: «metti sempre il filtro di resize dell'immagine per evitare di avere caricamenti infiniti».
/// A picture larger than `edge` is scaled down before it is kept; one that fits is kept as it came.
fn fitted(bytes: Vec<u8>, edge: u32) -> Vec<u8> {
    let Some((width, height, _)) = crate::artwork_providers::image_size(&bytes) else { return bytes; };
    if width.max(height) <= edge { return bytes; }
    let Ok(picture) = image::load_from_memory(&bytes) else { return bytes; };
    let scaled = picture.resize(edge, edge, image::imageops::FilterType::Lanczos3).to_rgb8();
    let mut out = Vec::new();
    if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88).encode_image(&scaled).is_err() || out.is_empty() { return bytes; }
    out
}

/// Pictures kept by earlier versions at their full size are scaled down once, in Aster's own folder.
fn fit_kept_images(directory: std::path::PathBuf) {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| { std::thread::spawn(move || {
        let Ok(entries) = std::fs::read_dir(&directory) else { return; };
        let (mut scaled, mut saved) = (0u32, 0u64);
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(info) = entry.metadata() else { continue; };
            if !info.is_file() || info.len() < 700 * 1024 || info.len() > 32 * 1024 * 1024 { continue; }
            if !matches!(path.extension().and_then(|ext| ext.to_str()), Some("jpg" | "png" | "webp")) { continue; }
            let Ok(bytes) = std::fs::read(&path) else { continue; };
            let before = bytes.len();
            let after = fitted(bytes, BACKGROUND_EDGE);
            if after.len() >= before || album_art::image_extension(&after) != path.extension().and_then(|ext| ext.to_str()) { continue; }
            let temporary = path.with_extension("fit.part");
            if std::fs::write(&temporary, &after).and_then(|_| std::fs::rename(&temporary, &path)).is_ok() {
                scaled += 1;
                saved += (before - after.len()) as u64;
            } else { let _ = std::fs::remove_file(temporary); }
        }
        if scaled > 0 { crate::log::info(&format!("music: {scaled} artist pictures kept at full size scaled down, {} MB saved", saved / (1024 * 1024))); }
    }); });
}

async fn cache_image(directory: &Path, url: &str, edge: u32) -> Result<(), ()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static WRITER: AtomicU64 = AtomicU64::new(0);
    if stored_image(directory, url).is_some() { return Ok(()); }
    let bytes = artist_artwork::download_image(url).await.map_err(|_| ())?;
    let stem = image_stem(directory, url);
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = fitted(bytes, edge);
        let ext = album_art::image_extension(&bytes).ok_or(())?;
        let path = stem.with_extension(ext);
        std::fs::create_dir_all(path.parent().ok_or(())?).map_err(|_| ())?;
        let temp = path.with_extension(format!("{}.part", WRITER.fetch_add(1, Ordering::Relaxed)));
        if std::fs::write(&temp, bytes).and_then(|_| std::fs::rename(&temp, &path)).is_err() {
            let _ = std::fs::remove_file(temp);
            if !path.is_file() { return Err(()); }
        }
        Ok(())
    }).await.map_err(|_| ())?
}

fn complete_artwork(entry: &Cached) -> bool {
    entry.portrait.as_ref().is_some_and(|p| artist_artwork::image_url(&p.url).is_some())
        && entry.background.as_deref().is_some_and(|url| artist_artwork::image_url(url).is_some()
            && entry.portrait.as_ref().is_none_or(|p| !artist_artwork::same_image(&p.url, url)))
}

fn choose_art<T>(previous: Option<T>, found: Option<T>, missing_only: bool) -> Option<T> {
    if missing_only { previous.or(found) } else { found.or(previous) }
}

// An older scan could use the wide image as the portrait. Only move it
// when the provider now supplies a distinct portrait and the same wide art.
fn pair_art(previous: &Cached, thumb: Option<Portrait>, background: Option<String>, missing_only: bool)
    -> (Option<Portrait>, Option<String>)
{
    if missing_only && previous.background.is_none() {
        if let (Some(old), Some(new), Some(bg)) = (&previous.portrait, &thumb, &background) {
            if artist_artwork::legacy_wide(&old.url) && artist_artwork::same_image(&old.url, bg)
                && !artist_artwork::same_image(&new.url, bg) {
                return (thumb, Some(old.url.clone()));
            }
        }
    }
    (choose_art(previous.portrait.clone(), thumb, missing_only),
        choose_art(previous.background.clone(), background, missing_only))
}

fn flush_cache(queue: &PortraitQueue, file: &Path) {
    let cache = queue.cache(file).lock().unwrap();
    if let Ok(data) = serde_json::to_vec(&*cache) {
        if data.len() > 8 * 1024 * 1024 { return; }
        let temporary = file.with_extension("tmp");
        if std::fs::write(&temporary, data).is_ok() { let _ = std::fs::rename(temporary, file); }
    }
}

pub(crate) fn enqueue(app: &AppHandle, artists: Vec<ArtistLookup>, scan_id: Option<String>, partial: bool, retry_missing: bool, missing_only: bool, cancelled: impl Fn() -> bool) {
    let state = app.state::<crate::aster_services::MusicCoverScope>();
    let queue = &state.portraits;
    let file = cache_path(app);
    let now = crate::model::now();
    let mut jobs = queue.jobs.lock().unwrap();
    if cancelled() { return; }
    let directory = image_directory(app);
    let blocked = jobs.blocked_until.is_some_and(|until| Instant::now() < until);
    let mut scan = ArtistScan { id: scan_id.unwrap_or_default(), waiting: HashMap::new(),
        checked: 0, total: 0, unavailable: 0, partial };
    let mut seen = HashSet::new();
    {
        let cache = queue.cache(&file).lock().unwrap();
        for artist in artists.into_iter().filter(|artist| !artist.name.is_empty() && artist.name.len() <= 160) {
            let key = artist.key();
            if !seen.insert(key.clone()) { continue; }
            scan.total += 1;
            if let Some(entry) = cache.get(&key).filter(|entry| {
                if !entry.has_files(&directory) { return false; }
                if missing_only { return complete_artwork(entry); }
                // A background equal to the portrait counts as missing (see `drop_portrait_as_background`).
                let missing = !complete_artwork(entry);
                if !entry.background_checked || (retry_missing && missing) { return false; }
                let ttl = if missing { NEGATIVE_TTL } else { POSITIVE_TTL };
                now - entry.checked < ttl && entry.portrait.as_ref().is_none_or(|portrait| artist_artwork::image_url(&portrait.url).is_some())
            }) {
                scan.checked += 1;
                if entry.portrait.is_none() && entry.background.is_none() { scan.unavailable += 1; }
                continue;
            }
            jobs.queue_artist(&mut scan, key, artist, missing_only);
        }
    }
    if !scan.id.is_empty() {
        scan.publish(app, blocked);
        if !scan.waiting.is_empty() {
            if jobs.scans.len() >= MAX_SCAN_WATCHERS {
                let mut previous = jobs.scans.remove(0);
                previous.finish_unavailable();
                previous.publish(app, false);
            }
            jobs.scans.push(scan);
        }
    }
    let count = jobs.waiting.len().min(3usize.saturating_sub(jobs.workers));
    jobs.workers += count;
    let left = jobs.active.len();
    drop(jobs);
    fit_kept_images(directory);
    crate::log::info(&format!("music: artist pictures, {} artists asked, {left} to look up (missing only: {missing_only})", seen.len()));
    // The activity menu shows the pictures being looked up, whoever asked for them.
    let _ = app.emit_to("main", LEFT_EVENT, serde_json::json!({ "left": left }));
    for _ in 0..count { start_worker(app.clone(), file.clone()); }
}

fn start_worker(app: AppHandle, file: std::path::PathBuf) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<crate::aster_services::MusicCoverScope>();
        let queue = &state.portraits;
        let mut recovery = NetworkRecovery::default();
        let mut dirty = 0;
        loop {
            let next = {
                let mut jobs = queue.jobs.lock().unwrap();
                let paused = jobs.blocked_until.is_some();
                let _ = app.emit_to("main", LEFT_EVENT, serde_json::json!({ "left": jobs.active.len() }));
                let next = jobs.next(Instant::now());
                if paused && matches!(&next, NextArtist::Lookup(_)) {
                    for scan in &jobs.scans {
                        scan.publish(&app, false);
                    }
                }
                next
            };
            let mut pending = match next {
                NextArtist::Idle => break,
                NextArtist::Wait(until) => {
                    tokio::select! {
                        _ = tokio::time::sleep_until(until) => {},
                        _ = queue.changed.notified() => {},
                    }
                    continue;
                }
                NextArtist::Lookup(pending) => pending,
            };
            let key = pending.artist.key();
            let retry = recovery.failures == 0 && !pending.retried;
            let completed = {
                let previous = queue.cached(&app, &pending.artist).unwrap_or_default();
                let collect = || async {
                    let directory = image_directory(&app);
                    let art = if complete_artwork(&previous) && !previous.has_files(&directory) {
                        Ok((previous.portrait.clone(), previous.background.clone()))
                    } else { artist_artwork::scan_images(&pending.artist).await };
                    let background_checked = art.is_ok();
                    let (thumb, background) = art.unwrap_or_default();
                    let (mut portrait, mut background) = pair_art(&previous, thumb, background, pending.missing_only);
                    if portrait.is_none() {
                        match fetch(&pending.artist).await {
                            Ok(found) => portrait = found,
                            Err(()) if background.is_none() => return Err(()),
                            _ => {}
                        }
                    }
                    if background.is_none() {
                        if let Ok(found) = fetch_background(&pending.artist, portrait.as_ref().map(|p| p.url.as_str())).await { background = found; }
                    }
                    if !background_checked && portrait.is_none() && background.is_none() { return Err(()); }
                    let mut failed = false;
                    if let Some(p) = &portrait {
                        if cache_image(&directory, &p.url, PORTRAIT_EDGE).await.is_err() {
                            portrait = previous.portrait.clone().filter(|old| stored_image(&directory, &old.url).is_some());
                            failed = true;
                        }
                    }
                    if let Some(url) = &background {
                        if portrait.as_ref().is_some_and(|p| artist_artwork::same_image(&p.url, url)) {
                            background = None;
                        } else if cache_image(&directory, url, BACKGROUND_EDGE).await.is_err() {
                            background = previous.background.clone().filter(|old| stored_image(&directory, old).is_some());
                            failed = true;
                        }
                    }
                    if failed && portrait.is_none() && background.is_none() { return Err(()); }
                    let background_checked = background_checked && !failed;
                    let mut entry = Cached { checked: crate::model::now(), portrait, background, background_checked };
                    entry.drop_portrait_as_background();
                    Ok(entry)
                };
                let lookup = async {
                    let result = collect().await;
                    if result.is_err() && retry {
                        tokio::time::sleep(Duration::from_millis(1250)).await;
                        (collect().await, true)
                    } else {
                        (result, false)
                    }
                };
                tokio::pin!(lookup);
                loop {
                    {
                        let mut jobs = queue.jobs.lock().unwrap();
                        if !jobs.needed(&key) { jobs.active.remove(&key); break None; }
                    }
                    tokio::select! {
                        biased;
                        _ = queue.changed.notified() => {},
                        found = &mut lookup => break Some(found),
                    }
                }
            };
            let Some((result, retried)) = completed else { continue; };
            let display = result.as_ref().ok().map(|entry| entry.clone().for_display(&app));
            pending.retried |= retried;
            let mut jobs = queue.jobs.lock().unwrap();
            if !jobs.needed(&key) { jobs.active.remove(&key); continue; }
            if result.is_err() {
                match recovery.fail() {
                    ProviderFailure::Wait => {
                        pending.retried = true;
                        jobs.waiting.push_front(pending);
                        jobs.blocked_until = Some(Instant::now() + RETRY_DELAY);
                        for scan in &jobs.scans { scan.publish(&app, true); }
                        continue;
                    }
                    // An exhausted lookup concerns this artist; untouched artists still need a lookup.
                    ProviderFailure::Unavailable => {}
                    ProviderFailure::RetryArtist if !pending.retried => {
                        pending.retried = true;
                        jobs.waiting.push_back(pending);
                        continue;
                    }
                    ProviderFailure::RetryArtist => {}
                }
            } else {
                recovery = NetworkRecovery::default();
            }
            jobs.active.remove(&key);
            jobs.untracked.remove(&key);
            if let Ok(entry) = &result {
                queue.cache(&file).lock().unwrap().insert(key.clone(), entry.clone());
                dirty += 1;
                if dirty >= 8 { flush_cache(queue, &file); dirty = 0; }
            }
            if let Ok(entry) = &result {
                let host = |url: Option<&str>| url.and_then(|url| Url::parse(url).ok()).and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_else(|| "none".into());
                crate::log::info(&format!("music: artist pictures of «{}»: portrait {}, background {}", pending.artist.name,
                    host(entry.portrait.as_ref().map(|picture| picture.url.as_str())), host(entry.background.as_deref())));
            }
            let art = display.as_ref().filter(|art| art.portrait.is_some() || art.background.is_some());
            let emit = |artist: String, scan_id| {
                if let Some(art) = art {
                    let _ = app.emit_to("main", EVENT, PortraitReady { artist, scan_id,
                        portrait: art.portrait.as_ref().map(|p| p.url.clone()), background: art.background.clone(),
                        source: art.portrait.as_ref().map(|p| p.source.clone()) });
                }
            };
            let mut tagged = false;
            jobs.scans.retain_mut(|scan| {
                let Some(name) = scan.waiting.remove(&key) else { return true; };
                scan.checked += 1;
                if art.is_none() { scan.unavailable += 1; }
                tagged = true;
                emit(name, Some(scan.id.clone()));
                scan.publish(&app, false);
                !scan.waiting.is_empty()
            });
            if !tagged { emit(pending.artist.name, None); }
        }
        if dirty > 0 { flush_cache(queue, &file); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn missing_artwork_moves_only_a_confirmed_wide_image() {
        let portrait = |url: &str| Some(Portrait { url: url.into(), source: String::new() });
        let old = "https://www.theaudiodb.com/images/media/artist/widethumb/demo.jpg";
        let wide = old.replace("www.", "r2.");
        let square = wide.replace("widethumb", "thumb");
        let backdrop = wide.replace("widethumb", "fanart");
        let mut previous = Cached { portrait: portrait(old), ..Default::default() };
        let (p, b) = pair_art(&previous, portrait(&square), Some(wide.clone()), true);
        assert_eq!(p.unwrap().url, square);
        assert_eq!(b.as_deref(), Some(old));
        assert_eq!(pair_art(&previous, None, Some(wide.clone()), true).0.unwrap().url, old);
        previous.background = Some(backdrop.clone());
        assert!(complete_artwork(&previous));
        let (p, b) = pair_art(&previous, portrait(&square), Some(wide.clone()), true);
        assert_eq!(p.unwrap().url, old);
        assert_eq!(b.as_deref(), Some(backdrop.as_str()));
        previous.background = Some(wide);
        assert!(!complete_artwork(&previous));
        previous.drop_portrait_as_background();
        assert!(previous.background.is_none());
        previous.portrait = portrait(&square);
        assert_eq!(pair_art(&previous, portrait(old), Some(square.clone()), true).0.unwrap().url, square);
    }

    #[test]
    fn missing_only_keeps_existing_artist_art_even_when_expired() {
        let url = "https://www.theaudiodb.com/images/media/artist/thumb/demo.jpg".to_owned();
        let mut entry = Cached::default();
        assert!(!complete_artwork(&entry));
        entry.portrait = Some(Portrait { url: url.clone(), source: String::new() });
        assert!(!complete_artwork(&entry));
        entry.background = Some(url.replace("/thumb/", "/fanart/"));
        assert!(complete_artwork(&entry));
        entry.background = Some("invalid".into());
        assert!(!complete_artwork(&entry));
        assert_eq!(choose_art(Some("old"), Some("new"), true), Some("old"));
        assert_eq!(choose_art(None, Some("new"), true), Some("new"));
        assert_eq!(choose_art(Some("old"), Some("new"), false), Some("new"));
    }

    #[test]
    fn a_saved_background_equal_to_the_portrait_is_not_complete() {
        let wide = "https://www.theaudiodb.com/images/media/artist/widethumb/demo.jpg".to_owned();
        let fanart = "https://www.theaudiodb.com/images/media/artist/fanart/demo.jpg".to_owned();
        let mut entry = Cached { checked: 1, portrait: Some(Portrait { url: wide.clone(), source: String::new() }),
            background: Some(wide.clone()), background_checked: true };
        assert!(!complete_artwork(&entry), "the same picture twice must be looked up again");
        entry.drop_portrait_as_background();
        assert_eq!(entry.background, None);
        assert_eq!(entry.portrait.as_ref().map(|p| p.url.as_str()), Some(wide.as_str()));
        entry.background = Some(fanart.clone());
        assert!(complete_artwork(&entry));
        entry.drop_portrait_as_background();
        assert_eq!(entry.background, Some(fanart));
    }

    #[test]
    fn cancelling_a_scan_removes_only_its_unshared_artists() {
        let scan = |id: &str| ArtistScan {
            id: id.to_owned(), waiting: HashMap::new(), checked: 0, total: 0, unavailable: 0, partial: false,
        };
        let artist = |name: &str| ArtistLookup { name: name.to_owned(), mbid: None, track: None };
        let mut jobs = Jobs::default();
        let mut first = scan("first");
        let mut second = scan("second");
        let mut untracked = scan("");
        jobs.queue_artist(&mut first, "only".into(), artist("only"), false);
        jobs.queue_artist(&mut first, "shared".into(), artist("shared"), false);
        jobs.queue_artist(&mut second, "shared".into(), artist("shared"), false);
        jobs.queue_artist(&mut first, "background".into(), artist("background"), false);
        jobs.queue_artist(&mut untracked, "background".into(), artist("background"), false);
        jobs.scans.extend([first, second]);
        assert!(jobs.cancel_scan("first"));
        assert!(!jobs.needed("only"));
        assert!(!jobs.active.contains("only"));
        assert!(jobs.needed("shared"));
        assert!(jobs.needed("background"));
        assert_eq!(jobs.waiting.len(), 2);
        assert!(jobs.cancel_scan("second"));
        assert!(!jobs.needed("shared"));
        assert_eq!(jobs.waiting.len(), 1);
        assert!(jobs.needed("background"));
    }

    #[test]
    fn portraits_require_matching_recording_and_artist() {
        let data = serde_json::json!({"data":[{"title":"Word Up!", "artist":{"id":42,"name":"Cameo",
            "picture_xl":"https://cdn-images.dzcdn.net/images/artist/test/1000.jpg"}}]});
        assert!(matched_recording(&data, "Cameo", "Word Up").is_some());
        assert!(matched_recording(&data, "Another artist", "Word Up").is_none());
        assert!(matched_recording(&data, "Cameo", "Wrong recording").is_none());
    }

    #[test]
    fn queues_large_libraries_and_retains_new_requests_during_the_cooldown() {
        let now = Instant::now();
        let until = now + RETRY_DELAY;
        let mut jobs = Jobs { blocked_until: Some(until), workers: 1, ..Jobs::default() };
        let mut scan = ArtistScan { id: "fixture".into(), waiting: HashMap::new(),
            checked: 0, total: 402, unavailable: 0, partial: false };
        for index in 0..402 {
            let artist = ArtistLookup { name: format!("Artist {index}"), mbid: None, track: None };
            jobs.queue_artist(&mut scan, artist.key(), artist, false);
        }

        let mut second = ArtistScan { id: "refresh".into(), waiting: HashMap::new(),
            checked: 0, total: 1, unavailable: 0, partial: true };
        let artist = ArtistLookup { name: "Artist 0".into(), mbid: None, track: None };
        jobs.queue_artist(&mut second, artist.key(), artist, false);
        assert_eq!(jobs.waiting.len(), 402);
        assert_eq!(scan.waiting.len(), 402);
        assert_eq!(second.waiting.len(), 1);
        assert!(matches!(jobs.next(now), NextArtist::Wait(wake) if wake == until));
        assert_eq!(jobs.waiting.len(), 402);
        assert!(matches!(jobs.next(until), NextArtist::Lookup(pending) if pending.artist.name == "Artist 0"));
        assert_eq!(jobs.waiting.len(), 401);
        scan.finish_unavailable();
        second.finish_unavailable();
        assert_eq!((scan.checked, scan.unavailable, scan.partial), (402, 402, false));
        assert_eq!((second.checked, second.unavailable, second.partial), (1, 1, true));
    }

    #[test]
    fn pauses_and_resumes_once_before_reporting_provider_unavailability() {
        let mut recovery = NetworkRecovery::default();
        for expected in [ProviderFailure::RetryArtist, ProviderFailure::RetryArtist, ProviderFailure::Wait,
            ProviderFailure::RetryArtist, ProviderFailure::RetryArtist, ProviderFailure::Unavailable] {
            assert_eq!(recovery.fail(), expected);
        }
    }

    #[test]
    fn an_artist_is_also_found_under_its_other_names() {
        assert_eq!(other_names("The Fatback Band"), vec!["Fatback Band".to_owned()]);
        assert_eq!(other_names("Funk Factory -  Michael Urbaniak"), vec!["Funk Factory".to_owned(), "Michael Urbaniak".to_owned()]);
        assert!(other_names("Moby").is_empty());
        let id = "11111111-1111-4111-8111-111111111111";
        assert_eq!(exact_artist(&json!({"artists":[{"id":id,"type":"Group","name":"The J.B.'s","aliases":[{"name":"The Original J.B.s"}]}]}), "The Original J.B.s").as_deref(), Some(id));
        let twice = json!({"data":[{"id":1,"name":"THE FATBACK BAND","nb_fan":5623,"picture_xl":"https://cdn-images.dzcdn.net/images/artist/aa/1000x1000-000000-80-0-0.jpg"},
            {"id":2,"name":"Fatback Band","nb_fan":2336,"picture_xl":"https://cdn-images.dzcdn.net/images/artist/bb/1000x1000-000000-80-0-0.jpg"}]});
        assert!(named_deezer_artist(&twice, "The Fatback Band").is_some_and(|found| found.url.contains("/aa/")));
    }

    #[test]
    fn photographs_are_sorted_into_portraits_and_backgrounds() {
        let file = |title: &str, width: u32, height: u32| json!({"title": title, "imageinfo": [{"mime": "image/jpeg", "width": width, "height": height,
            "thumburl": format!("https://upload.wikimedia.org/wikipedia/commons/thumb/a/ab/{title}/1920px-{title}")}]});
        let data = json!({"query": {"pages": [file("Stage.jpg", 4000, 2250), file("Face.jpg", 1200, 1500), file("Logo.jpg", 3000, 1600)]}});
        assert_eq!(wide_photos(&data, None).len(), 1);
        assert!(wide_photos(&data, Some("https://upload.wikimedia.org/wikipedia/commons/thumb/a/ab/Stage.jpg/1000px-Stage.jpg")).is_empty());
        assert!(tall_photos(&data).first().is_some_and(|url| url.ends_with("Face.jpg")));
    }

    #[test]
    fn matches_artists_without_guessing_which_duplicate_is_correct() {
        let one = "3c50d6dd-e55c-408f-9e8c-8b37ba38bd7a";
        let two = "3c50d6dd-e55c-408f-9e8c-8b37ba38bd7b";
        assert_eq!(exact_artist(&json!({"artists":[{"id":one,"type":"Person","name":"Ann Peebles"}]}), "ann peebles").as_deref(), Some(one));
        assert!(exact_artist(&json!({"artists":[{"id":one,"type":"Person","name":"Ann Peebles"},{"id":two,"type":"Group","name":"Ann Peebles"}]}), "Ann Peebles").is_none());
        assert!(exact_artist(&json!({"artists":[{"id":one,"type":"Person","name":"Ann Peebles Tribute"}]}), "Ann Peebles").is_none());
    }

    #[test]
    fn accepts_exact_wikidata_and_commons_resources() {
        let artist = json!({"relations":[{"type":"wikidata","url":{"resource":"https://www.wikidata.org/wiki/Q123"}}]});
        assert_eq!(wikidata_item(&artist).as_deref(), Some("Q123"));
        assert!(commons_image("https://upload.wikimedia.org.evil.test/wikipedia/commons/1/11/example.jpg").is_none());
        let info = json!({"query":{"pages":[{"imageinfo":[{
            "thumburl":"https://thumb.wikimedia.org/wikipedia/commons/thumb/1/11/example.jpg/480px-example.jpg?utm_source=commons",
            "descriptionurl":"https://commons.wikimedia.org/wiki/File:example.jpg"
        }]}]}});
        let portrait = image_info(&info).unwrap();
        assert_eq!(portrait.source, "https://commons.wikimedia.org/wiki/File:example.jpg");
        assert_eq!(portrait.url, "https://thumb.wikimedia.org/wikipedia/commons/thumb/1/11/example.jpg/480px-example.jpg");
    }

    #[test]
    fn biographies_include_the_next_paragraph_when_the_introduction_is_short() {
        let intro = "A duo founded by two musicians from the same city.";
        let second = "The musicians released their first album together after moving abroad.";
        assert_eq!(biography_excerpt(&format!("{intro}\n\n== History ==\n{second}")), Some(format!("{intro} {second}")));
        assert!(biography_excerpt("== History ==").is_none());
        assert!(biography_excerpt(&"é ".repeat(700)).unwrap().chars().count() <= 651);
    }

    #[test]
    fn artist_biography_uses_the_exact_entity_and_available_language() {
        let source = json!({"entities": {"Q123": {"id": "Q123", "descriptions": {
            "en": {"language": "en", "value": "American singer"},
            "it": {"language": "it", "value": "cantante statunitense"},
            "es": {"language": "fr", "value": "mislabeled translation"},
            "de": {"language": "de", "value": " "}
        }}}});
        assert!(ArtistDescriptions::from_wikidata(&source, "Q124").is_none());
        let descriptions = ArtistDescriptions::from_wikidata(&source, "Q123").unwrap();
        let italian = descriptions.in_language("it-IT").unwrap();
        assert_eq!(italian.language, "it");
        assert_eq!(italian.description, "cantante statunitense");
        assert_eq!(italian.source, "https://www.wikidata.org/wiki/Q123");
        assert_eq!(descriptions.in_language("es").unwrap().description, "American singer");
        assert_eq!(descriptions.in_language("de-DE").unwrap().language, "en");
        let empty = json!({"entities": {"Q123": {"id": "Q123", "descriptions": {}}}});
        assert!(ArtistDescriptions::from_wikidata(&empty, "Q123").is_none());
    }
}
