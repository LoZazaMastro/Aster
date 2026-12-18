use crate::emulation_catalog::console_by_alias;
use crate::emulators::rom_discovery::RomCandidate;
use quick_xml::{events::Event, Reader};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

static CATALOG_DOWNLOAD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const SEARCH_LIMIT: usize = 24;
const SEARCH_INDEXES: usize = 2;
static SEARCH_CACHE: Mutex<Vec<(ArchiveStamp, Arc<SearchIndex>)>> = Mutex::new(Vec::new());
use tokio::io::AsyncWriteExt;

const CATALOG_URL: &str = "https://gamesdb.launchbox-app.com/Metadata.zip";
const MAX_ARCHIVE: u64 = 160 * 1024 * 1024;
const MAX_XML: u64 = 768 * 1024 * 1024;
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const IMAGE_ROOT: &str = "https://images.launchbox-app.com/";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewMetadata {
    pub(crate) title: String,
    pub(crate) database_id: u64,
    pub(crate) year: Option<u16>,
    publisher: Option<String>,
    developer: Option<String>,
    pub(crate) covers: Vec<String>,
    pub(crate) square_covers: Vec<String>,
    /// The region the catalog gives for each of `covers`, empty where it gives none.
    #[serde(skip)]
    cover_regions: Vec<String>,
    pub(crate) backgrounds: Vec<String>,
    pub(crate) logos: Vec<String>,
    #[serde(skip)]
    logo_priorities: Vec<u8>,
}

/// The catalog's region names in the order a dump from `rom_region` would want its box: its own
/// market first, then the world-wide box. `None` for a region the catalog has no boxes by.
pub(crate) fn region_order(rom_region: &str) -> Option<&'static [&'static str]> {
    let has = |codes: &[&str]| rom_region.split(',').map(|part| part.trim().to_ascii_lowercase())
        .any(|part| codes.contains(&part.as_str()));
    if has(&["usa", "u", "us", "ue", "uj", "canada", "ntsc-u", "ntsc-uc", "ntsc"]) {
        Some(&["North America", "United States", "Canada", "World"])
    } else if has(&["europe", "e", "eu", "eur", "pal", "uk", "united kingdom", "italy", "germany", "france", "spain",
        "netherlands", "sweden", "australia", "scandinavia", "g", "f", "s", "i", "a"]) {
        Some(&["Europe", "United Kingdom", "Italy", "Germany", "France", "Spain", "The Netherlands", "Australia", "Oceania", "World"])
    } else if has(&["japan", "j", "jp", "jpn", "jap", "ju", "je", "ntsc-j"]) {
        Some(&["Japan", "Asia", "World"])
    } else if has(&["world", "w"]) {
        Some(&["World", "North America", "Europe"])
    } else { None }
}

/// A regional label is a preference when a provider does not publish an actual language tag.
fn english_logo_priority(region: &str, language: &str) -> Option<u8> {
    let language = language.trim();
    if !language.is_empty() {
        return crate::art::logo_language_is_english(language).then_some(0);
    }
    let region = region.trim().to_ascii_lowercase();
    match region.as_str() {
        "north america" | "united states" | "united states of america" | "usa" | "canada" | "united kingdom"
        | "uk" | "england" | "australia" | "new zealand" | "oceania" => Some(1),
        "world" => Some(2),
        "" => Some(3),
        "europe" => Some(4),
        _ => None,
    }
}

impl ReviewMetadata {
    /// Puts first the boxes of the market the dump is from: a European disc gets the European
    /// box where the catalog has one. The others keep their order after it.
    pub(crate) fn prefer_region(&mut self, rom_region: &str) {
        let Some(order) = region_order(rom_region) else { return; };
        if self.cover_regions.len() != self.covers.len() { return; }
        let mut ranked: Vec<_> = std::mem::take(&mut self.covers).into_iter().zip(std::mem::take(&mut self.cover_regions)).collect();
        ranked.sort_by_key(|(_, region)| order.iter().position(|name| name.eq_ignore_ascii_case(region.trim())).unwrap_or(order.len()));
        (self.covers, self.cover_regions) = ranked.into_iter().unzip();
    }

    pub(crate) fn artwork_only(title: &str) -> Option<Self> {
        let title = title.trim();
        let words = crate::art_match::search_title(title);
        if title.chars().count() > 180 || title.chars().any(char::is_control)
            || words.chars().filter(|character| character.is_alphanumeric()).count() < 3
            || !words.chars().any(char::is_alphabetic) {
            return None;
        }
        let serial = words.split_whitespace().collect::<String>();
        if ["slus", "sles", "scus", "sces", "slps", "slpm", "scps", "sips", "espm", "papx", "pcpx"].iter().any(|prefix| {
            serial.strip_prefix(*prefix).is_some_and(|digits| digits.len() == 5 && digits.bytes().all(|byte| byte.is_ascii_digit()))
        }) {
            return None;
        }
        Some(Self { title: title.to_owned(), database_id: 0, year: None, publisher: None, developer: None,
            covers: Vec::new(), square_covers: Vec::new(), cover_regions: Vec::new(), backgrounds: Vec::new(), logos: Vec::new(), logo_priorities: Vec::new() })
    }
}

#[derive(Deserialize, Serialize)]
struct ArchiveValidator {
    bytes: u64,
    modified: u128,
    checked: i64,
    etag: String,
}

impl ArchiveValidator {
    fn stamp(file: &std::fs::Metadata) -> Option<u128> {
        Some(file.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_nanos())
    }

    fn new(file: &std::fs::Metadata, etag: String) -> Option<Self> {
        if etag.is_empty() || etag.len() > 200 || reqwest::header::HeaderValue::from_str(&etag).is_err() { return None; }
        Some(Self { bytes: file.len(), modified: Self::stamp(file)?, checked: crate::model::now(), etag })
    }

    fn matches(&self, file: &std::fs::Metadata) -> bool {
        self.bytes == file.len() && Some(self.modified) == Self::stamp(file)
            && self.etag.len() <= 200 && reqwest::header::HeaderValue::from_str(&self.etag).is_ok()
    }
}

async fn read_validator(path: &Path, file: Option<&std::fs::Metadata>) -> Option<ArchiveValidator> {
    let file = file?;
    if tokio::fs::metadata(path).await.ok()?.len() > 4096 { return None; }
    let parsed: ArchiveValidator = serde_json::from_slice(&tokio::fs::read(path).await.ok()?).ok()?;
    parsed.matches(file).then_some(parsed)
}

async fn save_validator(path: &Path, file: &std::fs::Metadata, etag: String) {
    let Some(validator) = ArchiveValidator::new(file, etag) else { return };
    let Ok(bytes) = serde_json::to_vec(&validator) else { return };
    let pending = path.with_extension("json.part");
    if tokio::fs::write(&pending, bytes).await.is_ok() && tokio::fs::rename(&pending, path).await.is_ok() { return; }
    let _ = tokio::fs::remove_file(pending).await;
}

enum ArchiveDownload {
    Unchanged,
    Replaced(Option<String>),
}

pub(crate) async fn catalog_archive(dir: &Path, cancelled: &AtomicBool, offline: bool) -> Option<PathBuf> {
    let path = dir.join("launchbox-metadata.zip");
    if offline { return tokio::fs::metadata(&path).await.ok().filter(valid_archive).map(|_| path); }
    let _download = tokio::select! {
        permit = CATALOG_DOWNLOAD.lock() => permit,
        _ = wait_for_cancellation(cancelled) => return None,
    };
    let old = tokio::fs::metadata(&path).await.ok().filter(valid_archive);
    let validator_path = dir.join("launchbox-metadata.http.json");
    let validator = read_validator(&validator_path, old.as_ref()).await;
    let now = crate::model::now();
    if validator.as_ref().is_some_and(|tag| (0..MAX_AGE.as_secs() as i64).contains(&now.saturating_sub(tag.checked)))
        || old.as_ref().and_then(|file| file.modified().ok())
            .and_then(|date| date.elapsed().ok()).is_some_and(|age| age < MAX_AGE) {
        return old.map(|_| path);
    }

    let temporary = dir.join("launchbox-metadata.zip.part");
    let download = tokio::select! {
        outcome = download_archive(&temporary, cancelled, validator.as_ref().map(|tag| tag.etag.as_str())) => outcome,
        _ = wait_for_cancellation(cancelled) => None,
    };
    if !cancelled.load(Ordering::Acquire) {
        match download {
            Some(ArchiveDownload::Unchanged) => {
                if let (Some(file), Some(tag)) = (&old, validator) {
                    save_validator(&validator_path, file, tag.etag).await;
                    return Some(path);
                }
            }
            Some(ArchiveDownload::Replaced(etag)) if tokio::fs::rename(&temporary, &path).await.is_ok() => {
                if let Some(etag) = etag {
                    if let Ok(file) = tokio::fs::metadata(&path).await { save_validator(&validator_path, &file, etag).await; }
                }
                if crate::isolated_data_dir().is_none() { queue_picker_warm(path.clone(), false); }
                return Some(path);
            }
            _ => {}
        }
    }
    let _ = tokio::fs::remove_file(temporary).await;
    old.map(|_| path)
}

fn valid_archive(file: &std::fs::Metadata) -> bool { file.is_file() && (4..=MAX_ARCHIVE).contains(&file.len()) }

pub(crate) async fn wait_for_cancellation(cancelled: &AtomicBool) {
    while !cancelled.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn download_archive(path: &Path, cancelled: &AtomicBool, etag: Option<&str>) -> Option<ArchiveDownload> {
    if cancelled.load(Ordering::Acquire) { return None; }
    let http = reqwest::Client::builder()
        .user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (emulation metadata)"))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(Duration::from_secs(12))
        // About 110 MB: two minutes in all cut every download below ~1 MB/s and threw it away. A stalled
        // connection is still caught by the read timeout.
        .timeout(Duration::from_secs(900)).build().ok()?;
    let request = http.get(CATALOG_URL);
    let request = if let Some(etag) = etag { request.header(reqwest::header::IF_NONE_MATCH, etag) } else { request };
    let response = request.send().await.ok()?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED && etag.is_some() { return Some(ArchiveDownload::Unchanged); }
    let mut response = response.error_for_status().ok()?;
    let etag = response.headers().get(reqwest::header::ETAG).and_then(|value| value.to_str().ok()).map(str::to_owned);
    let expected = response.content_length().filter(|len| (4..=MAX_ARCHIVE).contains(len))?;
    tokio::fs::create_dir_all(path.parent()?).await.ok()?;
    let mut file = tokio::fs::File::create(path).await.ok()?;
    let mut bytes = 0u64;
    while let Some(chunk) = response.chunk().await.ok()? {
        bytes = bytes.checked_add(chunk.len() as u64)?;
        if cancelled.load(Ordering::Acquire) || bytes > expected { return None; }
        file.write_all(&chunk).await.ok()?;
    }
    if bytes != expected { return None; }
    file.flush().await.ok()?;
    drop(file);
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let archive = File::open(path).ok()?;
        let mut contents = zip::ZipArchive::new(archive).ok()?;
        let size = contents.by_name("Metadata.xml").ok()?.size();
        (size <= MAX_XML).then_some(())
    }).await.ok()??;
    Some(ArchiveDownload::Replaced(etag))
}

fn title_article_first(title: &str) -> Cow<'_, str> {
    let Some((main, tail)) = title.split_once(',') else { return title.into() };
    let tail = tail.trim_start();
    let article_end = tail.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(tail.len());
    let (article, subtitle) = tail.split_at(article_end);
    if main.trim().is_empty() || !["the", "a", "an"].iter().any(|value| article.eq_ignore_ascii_case(value)) {
        return title.into();
    }
    let rest = subtitle.trim_start();
    if !rest.is_empty() && !rest.starts_with([':', '–', '—']) && !rest.starts_with("- ") { return title.into(); }
    format!("{article} {}{subtitle}", main.trim_end()).into()
}

/// The letter without its accent, for the ones game titles are written with: a file named
/// `Pokemon` or `Okami` is the game the catalog spells `Pokémon` or `Ōkami`.
fn plain_letter(character: char) -> char {
    match character {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
        'ç' | 'č' | 'ć' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ě' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
        'ñ' | 'ń' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ō' | 'ø' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
        'ý' | 'ÿ' => 'y',
        'š' | 'ś' => 's',
        'ž' | 'ź' | 'ż' => 'z',
        other => other,
    }
}

fn name_key(title: &str) -> String {
    let title = title_article_first(title);
    title.chars().flat_map(char::to_lowercase)
        .map(|character| match plain_letter(character) {
            '’' | '‘' | '\'' => '\'',
            // Spelled out below, so that "Ratchet & Clank" and "Ratchet and Clank" are one name.
            '&' => '&',
            c if c.is_alphanumeric() => c,
            _ => ' ',
        }).collect::<String>().replace('&', " and ").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn release_tag(tag: &str, xiso: bool) -> bool {
    let tag = tag.trim();
    let (prefix, digits) = tag.split_once('.').unwrap_or_default();
    let version = !prefix.is_empty() && prefix.bytes().all(|byte| byte.is_ascii_digit())
        && !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    let mut parts = tag.split_whitespace();
    let code = parts.next().unwrap_or_default().replace('-', "");
    let serial = code.len() == 9 && code.as_bytes()[..4].iter().all(u8::is_ascii_uppercase)
        && code.as_bytes()[4..].iter().all(u8::is_ascii_digit)
        && parts.next().is_none_or(|region| matches!(region, "EU" | "US" | "USA" | "JP" | "JPN" | "ASIA"))
        && parts.next().is_none();
    let xiso_market = xiso && (region_order(tag).is_some() || tag.split(',').count() > 1
        && tag.split(',').all(|lang| matches!(lang.trim(), "En" | "Fr" | "De" | "Es" | "It" | "Ja" | "Nl" | "Pt" | "Ru")));
    version || serial || xiso_market || ["Arcade Mode", "Simulation Mode"].iter().any(|mode| tag.eq_ignore_ascii_case(mode))
}

fn fallback_title(console: &str, title: &str) -> String {
    let title = title.trim_end();
    let xiso = console == "xbox" && title.to_ascii_lowercase().ends_with(".xiso");
    let mut base = if xiso { &title[..title.len() - 5] } else { title };
    while let Some((main, tag)) = base.strip_suffix(')').and_then(|title| title.rsplit_once('(')) {
        if !release_tag(tag, xiso) { break; }
        base = main.trim_end();
    }
    let key = name_key(base);
    // Alternate spellings and short titles verified against the catalogue for this console.
    // Keep edition-bearing names intact outside these explicit associations.
    match (console, key.as_str()) {
        ("dreamcast", "gigawing") => "giga wing".into(),
        ("ps3", "disney bolt" | "disney's bolt") => "bolt".into(),
        ("ps3", "london 2012") => "london 2012 the official video game of the olympic games".into(),
        ("ps2", "psychonauts italian b33 finale") => "psychonauts".into(),
        ("ps2", "scarface") => "scarface the world is yours".into(),
        ("ps2", "woody woodpecker") => "woody woodpecker escape from buzz buzzard park".into(),
        ("switch", "new super mario bros u") => "new super mario bros u deluxe".into(),
        ("switch", "pokemon firered") => "pokemon firered version".into(),
        ("switch", "pokemon leafgreen") => "pokemon leafgreen version".into(),
        ("switch", "super mario odissey") => "super mario odyssey".into(),
        _ => key,
    }
}

fn automatic_keys(console: &str, title: &str, file: Option<&str>) -> Vec<String> {
    let mut keys = Vec::new();
    let mut push = |key| {
        if !keys.contains(&key) { keys.push(key); }
    };
    for raw in [Some(title), file].into_iter().flatten() { push(name_key(raw)); }
    for raw in [Some(title), file].into_iter().flatten() { push(fallback_title(console, raw)); }
    keys.retain(|key| !key.is_empty());
    keys
}

type Key = (&'static str, String);
type TitleMatches = HashMap<Key, Option<u64>>;
pub(crate) type CatalogId = (&'static str, u64);
pub(crate) type RomAssociations = HashMap<String, CatalogId>;
pub(crate) type RomAssignments = HashMap<String, String>;

#[derive(Serialize)]
pub(crate) struct MetadataSearchResult {
    id: u64,
    title: String,
    year: Option<u16>,
    platform: &'static str,
    covers: Vec<String>,
}

#[derive(Default)]
struct CatalogResults {
    matches: HashMap<Key, ReviewMetadata>,
    ambiguous: HashSet<Key>,
    identified: HashMap<CatalogId, ReviewMetadata>,
    search: Option<SearchIndex>,
}

fn search_rank(name: &str, query: &str) -> Option<u8> {
    if name == query { Some(0) }
    else if name.starts_with(query) { Some(1) }
    else if name.contains(query) { Some(2) }
    else { None }
}

#[derive(PartialEq, Eq)]
struct ArchiveStamp {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}

struct IndexedGame {
    title_key: String,
    alias_keys: Vec<String>,
    metadata: ReviewMetadata,
}

struct SearchIndex {
    platform: &'static str,
    entries: Vec<IndexedGame>,
}

impl SearchIndex {
    fn find(&self, query: &str) -> Vec<MetadataSearchResult> {
        let mut matches = self.entries.iter().filter_map(|entry| {
            let priority = search_rank(&entry.title_key, query).into_iter()
                .chain(entry.alias_keys.iter().filter_map(|alias| search_rank(alias, query))).min()?;
            Some((priority, entry))
        }).collect::<Vec<_>>();
        matches.sort_unstable_by(|(priority, entry), (next, other)| {
            (priority, &entry.title_key, entry.metadata.year, entry.metadata.database_id)
                .cmp(&(next, &other.title_key, other.metadata.year, other.metadata.database_id))
        });
        matches.into_iter().take(SEARCH_LIMIT).map(|(_, entry)| MetadataSearchResult {
            id: entry.metadata.database_id,
            title: entry.metadata.title.clone(),
            year: entry.metadata.year,
            platform: self.platform,
            covers: entry.metadata.covers.clone(),
        }).collect()
    }
}

fn search_index(path: &Path, platform: &'static str, cancelled: &AtomicBool) -> Option<Arc<SearchIndex>> {
    let file = std::fs::metadata(path).ok()?;
    let stamp = ArchiveStamp { path: path.to_owned(), size: file.len(), modified: file.modified().ok()? };
    // A cold lookup coalesces with rapid typing. Warm queries reuse normalized titles and covers.
    let mut indexes = SEARCH_CACHE.lock().ok()?;
    indexes.retain(|(cached, _)| cached == &stamp);
    let index = indexes.iter().position(|(_, index)| index.platform == platform);
    let retained = match index {
        Some(index) => indexes.remove(index),
        None => {
            let index = catalog(path, &HashSet::new(), &HashSet::new(), Some(platform), cancelled)?.search?;
            (stamp, Arc::new(index))
        }
    };
    let index = retained.1.clone();
    if indexes.len() == SEARCH_INDEXES { indexes.remove(0); }
    indexes.push(retained);
    Some(index)
}

fn record_match(hits: &mut TitleMatches, key: Key, id: u64) {
    hits.entry(key).and_modify(|previous| {
        if *previous != Some(id) { *previous = None; }
    }).or_insert(Some(id));
}

fn record_title(hits: &mut TitleMatches, key: Key, id: u64) {
    // The catalogue has duplicate Switch entries for the same Z-A release. Keep its verified
    // Game Freak / The Pokémon Company entry when present, without choosing for other titles.
    const LEGENDS_Z_A: u64 = 442130;
    if key.0 == "switch" && key.1 == "pokemon legends z a" {
        if id == LEGENDS_Z_A {
            hits.insert(key, Some(id));
            return;
        }
        if hits.get(&key) == Some(&Some(LEGENDS_Z_A)) { return; }
    }
    record_match(hits, key, id);
}

fn record_apostrophe_variant(hits: &mut TitleMatches, wanted: &HashSet<Key>, key: &Key, id: u64) {
    if !key.1.contains('\'') { return; }
    let variant = (key.0, key.1.replace('\'', ""));
    if wanted.contains(&variant) { record_match(hits, variant, id); }
}

fn subtitle_key(title: &str) -> Option<String> {
    let title = title_article_first(title);
    let (start, width) = [":", " - ", " – ", " — "].into_iter()
        .filter_map(|separator| title.find(separator).map(|start| (start, separator.len())))
        .min_by_key(|&(start, _)| start)?;
    let subtitle = name_key(&title[start + width..]);
    // Edition and chapter labels alone can be unique in the catalog without identifying a game.
    const QUALIFIERS: &[&str] = &[
        "anniversary", "chapter", "collection", "complete", "definitive", "deluxe", "demo", "disc", "edition",
        "enhanced", "episode", "first", "game", "gold", "goty", "legendary", "pack", "part", "patch", "premium",
        "remake", "remaster", "remastered", "second", "special", "third", "ultimate", "update", "version", "volume", "year",
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
        "and", "the",
    ];
    let numbered_section = subtitle.split_whitespace().next().is_some_and(|word| {
        matches!(word, "chapter" | "disc" | "episode" | "part" | "volume")
    });
    subtitle.split_whitespace().any(|word| {
        !QUALIFIERS.contains(&word)
            && !(numbered_section && word.bytes().all(|byte| matches!(byte, b'i' | b'v' | b'x' | b'l' | b'c' | b'd' | b'm')))
            && word.chars().filter(|character| character.is_alphabetic()).take(3).count() == 3
    }).then_some(subtitle)
}

fn title_matches<'a>(titles: &'a TitleMatches, aliases: &'a TitleMatches, spelling: &'a TitleMatches, subtitles: &'a TitleMatches)
    -> impl Iterator<Item = (&'a Key, &'a Option<u64>)> {
    // Even an ambiguous exact title or alias blocks the subtitle fallback. Do not silently
    // choose a different game just because the more specific evidence could not decide.
    let exact = |key: &Key| titles.contains_key(key) || aliases.contains_key(key);
    titles.iter().chain(aliases.iter().filter(|(key, _)| !titles.contains_key(*key)))
        .chain(spelling.iter().filter(move |(key, _)| !exact(key)))
        .chain(subtitles.iter().filter(move |(key, _)| !exact(key) && !spelling.contains_key(*key)))
}

fn safe_image_file(name: &str) -> bool {
    let Some((_, extension)) = name.rsplit_once('.') else { return false; };
    !name.starts_with('.') && name.len() <= 80 && name.bytes().all(|byte|
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && ["jpg", "jpeg", "png", "webp"].iter().any(|allowed| extension.eq_ignore_ascii_case(allowed))
}

fn art_url(name: &str) -> Option<String> {
    safe_image_file(name).then(|| format!("{IMAGE_ROOT}{name}"))
}

pub(crate) fn exact_console(platform: &str) -> Option<&'static str> {
    let id = match platform {
        "Sony Playstation" => "ps1",
        "Sony Playstation 2" => "ps2",
        "Sony Playstation 3" => "ps3",
        "Sony Playstation Vita" => "vita",
        "Sony PSP" => "psp",
        "Nintendo Game Boy" => "gb",
        "Nintendo Game Boy Color" => "gbc",
        "Nintendo Game Boy Advance" => "gba",
        "Nintendo Famicom Disk System" => "fds",
        _ => return console_by_alias(platform).map(|console| console.id),
    };
    Some(id)
}

fn fields(reader: &mut Reader<impl BufRead>, buffer: &mut Vec<u8>, wanted: &[&str]) -> Option<Vec<String>> {
    let mut values = vec![String::new(); wanted.len()];
    let mut level = 0;
    let mut active = None;
    loop {
        buffer.clear();
        match reader.read_event_into(buffer).ok()? {
            Event::Start(tag) => {
                if level == 0 { active = wanted.iter().position(|key| *key == tag.name().as_ref()); }
                level += 1;
            }
            Event::End(_) if level == 0 => return Some(values),
            Event::End(_) => {
                level -= 1;
                if level == 0 { active = None; }
            }
            Event::Text(text) if level == 1 => {
                if let Some(index) = active {
                    let value = text.xml10_content();
                    if values[index].len() + value.len() <= 1024 { values[index].push_str(&value); }
                }
            }
            Event::CData(text) if level == 1 => {
                if let Some(index) = active {
                    let value = text.xml10_content();
                    if values[index].len() + value.len() <= 1024 { values[index].push_str(&value); }
                }
            }
            Event::GeneralRef(reference) if level == 1 => {
                if let Some(index) = active {
                    let decoded = reference.resolve_char_ref().ok()?.or_else(|| {
                        match reference.as_ref() {
                            "amp" => Some('&'), "apos" => Some('\''), "quot" => Some('"'),
                            "lt" => Some('<'), "gt" => Some('>'), _ => None,
                        }
                    })?;
                    if values[index].len() < 1020 { values[index].push(decoded); }
                }
            }
            Event::Eof | Event::DocType(_) => return None,
            _ => {}
        }
    }
}

fn read_catalog(
    input: impl BufRead, wanted: &HashSet<Key>, selected: &HashSet<CatalogId>,
    search: Option<&'static str>, cancelled: &AtomicBool,
) -> Option<CatalogResults> {
    let platforms: HashSet<_> = wanted.iter().map(|(platform, _)| *platform)
        .chain(selected.iter().map(|(platform, _)| *platform))
        .chain(search).collect();
    if platforms.is_empty() { return Some(CatalogResults::default()); }
    let mut reader = Reader::from_reader(input);
    let mut buffer = Vec::new();
    let mut root = false;
    let mut games = HashMap::new();
    let mut titles = HashMap::new();
    let mut aliases = HashMap::new();
    let mut spelling = HashMap::new();
    let mut subtitles = HashMap::new();
    let mut search_aliases: HashMap<u64, Vec<String>> = HashMap::new();
    let mut selected_ids = HashSet::new();
    let mut image_ids = None;
    loop {
        if cancelled.load(Ordering::Acquire) { return None; }
        buffer.clear();
        match reader.read_event_into(&mut buffer).ok()? {
            Event::Start(tag) if !root && tag.name().as_ref() == "LaunchBox" => root = true,
            Event::Start(tag) if root => match tag.name().as_ref() {
                "Game" if image_ids.is_none() => {
                    let [id, platform, title, year, date, developer, publisher]: [String; 7] = fields(
                        &mut reader, &mut buffer, &["DatabaseID", "Platform", "Name", "ReleaseYear", "ReleaseDate", "Developer", "Publisher"],
                    )?.try_into().ok()?;
                    let Some(platform) = exact_console(&platform).filter(|platform| platforms.contains(platform)) else { continue; };
                    let Ok(id) = id.parse::<u64>() else { continue; };
                    if title.is_empty() || title.chars().count() > 180 || title.chars().any(char::is_control) { continue; }
                    let key = (platform, name_key(&title));
                    if selected.contains(&(platform, id)) { selected_ids.insert(id); }
                    record_apostrophe_variant(&mut spelling, wanted, &key, id);
                    if wanted.contains(&key) { record_title(&mut titles, key, id); }
                    // A ROM title may use just the game's subtitle (Skyrim). Require the
                    // whole subtitle so a sequel, expansion or edition cannot win on a fragment.
                    if !wanted.is_empty() {
                        if let Some(key) = subtitle_key(&title).map(|name| (platform, name)).filter(|key| wanted.contains(key)) {
                            record_match(&mut subtitles, key, id);
                        }
                    }
                    let year = year.parse().ok().or_else(|| date.get(..4)?.parse().ok());
                    let metadata = ReviewMetadata { title, database_id: id, year,
                        developer: (!developer.is_empty()).then_some(developer),
                        publisher: (!publisher.is_empty()).then_some(publisher),
                        covers: Vec::new(), square_covers: Vec::new(), cover_regions: Vec::new(), backgrounds: Vec::new(), logos: Vec::new(), logo_priorities: Vec::new() };
                    if games.insert(id, (platform, metadata)).is_some() { return None; }
                }
                "GameAlternateName" if image_ids.is_none() => {
                    let [id, title]: [String; 2] = fields(&mut reader, &mut buffer, &["DatabaseID", "AlternateName"])?.try_into().ok()?;
                    let Ok(id) = id.parse::<u64>() else { continue; };
                    let Some((platform, _)) = games.get(&id) else { continue; };
                    let key = (*platform, name_key(&title));
                    if search == Some(*platform) && !key.1.is_empty() {
                        let alternatives = search_aliases.entry(id).or_default();
                        if alternatives.len() < 24 && !alternatives.contains(&key.1) { alternatives.push(key.1.clone()); }
                    }
                    record_apostrophe_variant(&mut spelling, wanted, &key, id);
                    if wanted.contains(&key) { record_match(&mut aliases, key, id); }
                }
                "GameImage" => {
                    let relevant = image_ids.get_or_insert_with(|| {
                        title_matches(&titles, &aliases, &spelling, &subtitles).filter_map(|(_, id)| *id)
                            .chain(selected_ids.iter().copied()).collect::<HashSet<_>>()
                    });
                    let [id, name, kind, region, language]: [String; 5] = fields(&mut reader, &mut buffer,
                        &["DatabaseID", "FileName", "Type", "Region", "Language"])?.try_into().ok()?;
                    let Ok(id) = id.parse::<u64>() else { continue; };
                    let Some((platform, game)) = games.get_mut(&id) else { continue; };
                    let limit = if relevant.contains(&id) { 24 }
                    else if Some(*platform) == search && kind == "Box - Front" { 4 }
                    else { continue; };
                    if kind == "Clear Logo" {
                        let Some(priority) = english_logo_priority(&region, &language) else { continue; };
                        let Some(url) = art_url(&name) else { continue; };
                        if game.logos.contains(&url) { continue; }
                        let index = game.logo_priorities.partition_point(|rank| *rank <= priority);
                        if index < limit {
                            game.logos.insert(index, url);
                            game.logo_priorities.insert(index, priority);
                            game.logos.truncate(limit);
                            game.logo_priorities.truncate(limit);
                        }
                        continue;
                    }
                    let front = kind == "Box - Front";
                    let images = match kind.as_str() {
                        "Box - Front" => &mut game.covers,
                        "Fanart - Background" => &mut game.backgrounds,
                        _ => continue,
                    };
                    if images.len() < limit {
                        if let Some(url) = art_url(&name).filter(|url| !images.contains(url)) {
                            images.push(url);
                            if front { game.cover_regions.push(region); }
                        }
                    }
                }
                "Game" | "GameAlternateName" => return None,
                _ => {
                    let name = tag.name().as_ref().to_owned();
                    buffer.clear();
                    reader.read_to_end_into(quick_xml::name::QName(&name), &mut buffer).ok()?;
                }
            },
            Event::End(tag) if root && tag.name().as_ref() == "LaunchBox" => break,
            Event::Start(_) | Event::DocType(_) | Event::Eof => return None,
            _ => {}
        }
    }
    let identified = selected.into_iter().filter_map(|&(platform, id)| {
        let (found_platform, metadata) = games.get(&id)?;
        (*found_platform == platform).then(|| ((platform, id), metadata.clone()))
    }).collect();
    let mut ambiguous = HashSet::new();
    let matches = title_matches(&titles, &aliases, &spelling, &subtitles).filter_map(|(key, id)| {
        let Some(id) = id else { ambiguous.insert(key.clone()); return None; };
        let (_, metadata) = games.get(id)?;
        Some((key.clone(), metadata.clone()))
    }).collect();
    let search = search.map(|platform| SearchIndex {
        platform,
        entries: games.into_iter().filter_map(|(id, (console, metadata))| {
            (console == platform).then(|| IndexedGame {
                title_key: name_key(&metadata.title),
                alias_keys: search_aliases.remove(&id).unwrap_or_default(),
                metadata,
            })
        }).collect(),
    });
    Some(CatalogResults { matches, ambiguous, identified, search })
}

fn catalog(
    path: &Path, wanted: &HashSet<Key>, selected: &HashSet<CatalogId>,
    search: Option<&'static str>, cancelled: &AtomicBool,
) -> Option<CatalogResults> {
    let mut zip = zip::ZipArchive::new(File::open(path).ok()?).ok()?;
    let input = zip.by_name("Metadata.xml").ok()?;
    if input.size() > MAX_XML { return None; }
    read_catalog(BufReader::new(input), wanted, selected, search, cancelled)
}

pub(crate) fn exact_ids(
    path: &Path, selected: &HashSet<CatalogId>, cancelled: &AtomicBool,
) -> Option<HashMap<CatalogId, ReviewMetadata>> {
    Some(catalog(path, &HashSet::new(), selected, None, cancelled)?.identified)
}

fn automatic_match<'a>(catalog: &'a CatalogResults, console: &'static str, keys: Vec<String>) -> Option<&'a ReviewMetadata> {
    for title in keys {
        let key = (console, title);
        if catalog.ambiguous.contains(&key) { return None; }
        if let Some(game) = catalog.matches.get(&key) { return Some(game); }
    }
    None
}

pub(crate) fn enrich(
    path: &Path, games: &mut [RomCandidate], assignments: &RomAssignments, associations: &RomAssociations,
    cancelled: &AtomicBool, offline: bool,
) -> Option<()> {
    let key_for = |game: &RomCandidate| {
        let path = crate::emulators::emulation_path_key(game.path());
        let console = game.reviewed_platform(assignments.get(&path).map(String::as_str))?;
        // The title the game's code gave comes first. Request 154: where it finds nothing, the name of the
        // file is tried too (the code says «Beowulf», the file and the catalog «Beowulf - The Game»): the
        // catalog still has to hold exactly one game with that name on that console.
        let keys = automatic_keys(console, game.catalog_title(), game.file_title());
        Some((path, console, keys))
    };
    let mut wanted = HashSet::new();
    let mut selected = HashSet::new();
    for game in games.iter() {
        let Some((path, console, keys)) = key_for(game) else { continue; };
        wanted.extend(keys.into_iter().map(|title| (console, title)));
        if let Some(&id) = associations.get(&path).filter(|(platform, _)| *platform == console) {
            selected.insert(id);
        }
    }
    let results = catalog(path, &wanted, &selected, None, cancelled)?;
    for game in games {
        let Some((path, console, keys)) = key_for(game) else { continue; };
        let details = associations.get(&path).and_then(|id: &CatalogId| results.identified.get(id))
            .filter(|_| associations.get(&path).is_some_and(|(platform, _)| *platform == console))
            .or_else(|| automatic_match(&results, console, keys));
        if let Some(details) = details {
            let mut details = details.clone();
            if let Some(region) = game.region() { details.prefer_region(region); }
            if offline {
                details.covers.clear();
                details.backgrounds.clear();
                details.logos.clear();
            }
            game.set_metadata(details);
        }
    }
    Some(())
}

/// The snapshot's identifiers are distinct from those of the HTML site's routes.
pub(crate) fn picker_archive_id(key: &str) -> Option<u64> {
    let id = key.strip_prefix("archive-")?;
    if id.is_empty() || id.len() > 19 || !id.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
    id.parse().ok().filter(|id| *id != 0)
}

#[derive(Clone)]
pub(crate) struct PickerArchiveGame {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) platform: Arc<str>,
    pub(crate) year: Option<u16>,
    pub(crate) release: String,
    pub(crate) developer: String,
    pub(crate) publisher: String,
    pub(crate) overview: String,
    pub(crate) genres: String,
    pub(crate) video: String,
    pub(crate) community_rating: String,
    pub(crate) steam_app_id: Option<u32>,
    pub(crate) media: std::collections::BTreeMap<&'static str, Vec<String>>,
}

pub(crate) struct PickerArchiveHit {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) platform: Arc<str>,
    pub(crate) year: Option<u16>,
    pub(crate) cover: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct PickerFields {
    release: String,
    developer: String,
    publisher: String,
    overview: String,
    genres: String,
    video: String,
    community_rating: String,
    steam_app_id: Option<u32>,
}

#[derive(Serialize, Deserialize)]
struct PickerTitle {
    id: u64,
    title: String,
    platform: u16,
    year: Option<u16>,
    cover: Option<String>,
    name: String,
    aliases: Vec<String>,
    fields: u64,
    last_media: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct PickerTitleIndex {
    platforms: Vec<String>,
    entries: Vec<PickerTitle>,
}

struct PickerArchiveIndex {
    titles: PickerTitleIndex,
    file: Mutex<File>,
    table_start: u64,
}

const PICKER_MAGIC: &[u8; 8] = b"ASTERLB2";
const PICKER_HEADER: u64 = 32;
const PICKER_MAX_FILE: u64 = 768 * 1024 * 1024;
const PICKER_MAX_TABLE: u64 = 100 * 1024 * 1024;
const PICKER_MEDIA: [&str; 4] = ["cover", "background", "logo", "screenshots"];

impl PickerArchiveIndex {
    fn find(&self, query: &str) -> Vec<PickerArchiveHit> {
        let mut results = self.titles.entries.iter().filter_map(|item| {
            let rank = search_rank(&item.name, query).into_iter()
                .chain(item.aliases.iter().filter_map(|alias| search_rank(alias, query))).min()?;
            Some((rank, item, self.titles.platforms.get(item.platform as usize)?))
        }).collect::<Vec<_>>();
        results.sort_unstable_by(|(priority, item, platform), (next, other, other_platform)| {
            (priority, &item.name, platform, item.year, item.id)
                .cmp(&(next, &other.name, other_platform, other.year, other.id))
        });
        results.into_iter().map(|(_, item, platform)| PickerArchiveHit {
            id: item.id, title: item.title.clone(), platform: platform.as_str().into(), year: item.year,
            cover: item.cover.as_deref().and_then(art_url),
        }).collect()
    }

    fn game(&self, id: u64) -> Option<PickerArchiveGame> {
        let position = self.titles.entries.binary_search_by_key(&id, |item| item.id).ok()?;
        let item = &self.titles.entries[position];
        let platform = self.titles.platforms.get(item.platform as usize)?;
        let mut file = self.file.lock().ok()?;
        if !(PICKER_HEADER..self.table_start).contains(&item.fields) { return None; }
        file.seek(SeekFrom::Start(item.fields)).ok()?;
        let mut len = [0; 4];
        file.read_exact(&mut len).ok()?;
        let len = u32::from_le_bytes(len);
        if len > 32 * 1024 || item.fields + 4 + u64::from(len) > self.table_start { return None; }
        let mut body = vec![0; len as usize];
        file.read_exact(&mut body).ok()?;
        let fields: PickerFields = serde_json::from_slice(&body).ok()?;
        let mut media = std::collections::BTreeMap::<&'static str, Vec<String>>::new();
        let mut next = item.last_media;
        for _ in 0..2048 {
            if next == 0 { break; }
            if !(PICKER_HEADER..self.table_start).contains(&next) || next + 10 > self.table_start { return None; }
            file.seek(SeekFrom::Start(next)).ok()?;
            let mut item = [0; 10];
            file.read_exact(&mut item).ok()?;
            let prev = u64::from_le_bytes(item[..8].try_into().ok()?);
            let kind = *PICKER_MEDIA.get(item[8] as usize)?;
            let len = item[9] as usize;
            if prev >= next || !(1..=80).contains(&len) || next + 10 + len as u64 > self.table_start { return None; }
            let mut name = [0; 80];
            file.read_exact(&mut name[..len]).ok()?;
            if let Some(url) = std::str::from_utf8(&name[..len]).ok().and_then(art_url) {
                media.entry(kind).or_default().push(url);
            }
            next = prev;
        }
        for images in media.values_mut() {
            images.reverse();
            let mut seen = HashSet::new();
            images.retain(|url| seen.insert(url.clone()));
        }
        Some(PickerArchiveGame {
            id, title: item.title.clone(), platform: platform.as_str().into(), year: item.year,
            release: fields.release, developer: fields.developer, publisher: fields.publisher,
            overview: fields.overview, genres: fields.genres, video: fields.video,
            community_rating: fields.community_rating, steam_app_id: fields.steam_app_id, media,
        })
    }
}

fn picker_archive_header(stamp: &ArchiveStamp) -> Option<[u8; PICKER_HEADER as usize]> {
    let mut header = [0; PICKER_HEADER as usize];
    header[..8].copy_from_slice(PICKER_MAGIC);
    header[8..16].copy_from_slice(&stamp.size.to_le_bytes());
    let modified = stamp.modified.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_nanos();
    header[16..].copy_from_slice(&modified.to_le_bytes());
    Some(header)
}

fn read_picker_index(path: &Path, stamp: &ArchiveStamp) -> Option<PickerArchiveIndex> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if !(PICKER_HEADER + 8..=PICKER_MAX_FILE).contains(&size) { return None; }
    let mut header = [0; PICKER_HEADER as usize];
    file.read_exact(&mut header).ok()?;
    if header != picker_archive_header(stamp)? { return None; }
    file.seek(SeekFrom::End(-8)).ok()?;
    let mut footer = [0; 8];
    file.read_exact(&mut footer).ok()?;
    let table_start = u64::from_le_bytes(footer);
    if !(PICKER_HEADER..size - 8).contains(&table_start) { return None; }
    let table_len = size - 8 - table_start;
    if table_len > PICKER_MAX_TABLE { return None; }
    file.seek(SeekFrom::Start(table_start)).ok()?;
    let titles: PickerTitleIndex = serde_json::from_reader(BufReader::new((&mut file).take(table_len))).ok()?;
    if titles.entries.is_empty() || titles.entries.windows(2).any(|pair| pair[0].id >= pair[1].id) { return None; }
    Some(PickerArchiveIndex { titles, file: Mutex::new(file), table_start })
}

fn build_picker_catalog(path: &Path, archive: &Path, stamp: &ArchiveStamp) -> Option<()> {
    let mut zip = zip::ZipArchive::new(File::open(archive).ok()?).ok()?;
    let member = zip.by_name("Metadata.xml").ok()?;
    if member.size() > MAX_XML { return None; }
    let mut reader = Reader::from_reader(BufReader::new(member));
    let mut output = BufWriter::with_capacity(256 * 1024, File::create(path).ok()?);
    output.write_all(&picker_archive_header(stamp)?).ok()?;
    let mut offset = PICKER_HEADER;
    let mut buffer = Vec::new();
    let mut root = false;
    let mut titles = PickerTitleIndex::default();
    let mut games = HashMap::<u64, usize>::new();
    let mut platforms = HashMap::<String, u16>::new();
    loop {
        buffer.clear();
        match reader.read_event_into(&mut buffer).ok()? {
            Event::Start(tag) if !root && tag.name().as_ref() == "LaunchBox" => root = true,
            Event::Start(tag) if root => match tag.name().as_ref() {
                "Game" => {
                    let [id, title, platform, year, release, developer, publisher, overview, genres, video, community_rating, steam]: [String; 12] =
                        fields(&mut reader, &mut buffer, &["DatabaseID", "Name", "Platform", "ReleaseYear", "ReleaseDate",
                            "Developer", "Publisher", "Overview", "Genres", "VideoURL", "CommunityRating", "SteamAppId"])?.try_into().ok()?;
                    let id = match id.parse::<u64>() { Ok(id) if id != 0 => id, _ => continue };
                    if title.is_empty() || title.chars().count() > 180 || title.chars().any(char::is_control) || platform.is_empty() { continue; }
                    let name = name_key(&title);
                    if name.is_empty() { continue; }
                    let platform_id = match platforms.get(&platform).copied() {
                        Some(value) => value,
                        None => {
                            let id = u16::try_from(titles.platforms.len()).ok()?;
                            titles.platforms.push(platform.clone());
                            platforms.insert(platform, id);
                            id
                        }
                    };
                    let year = year.parse().ok().or_else(|| release.get(..4)?.parse().ok());
                    let data = serde_json::to_vec(&PickerFields { release, developer, publisher, overview, genres, video,
                        community_rating, steam_app_id: steam.parse().ok().filter(|id| *id != 0) }).ok()?;
                    let len = u32::try_from(data.len()).ok()?;
                    if len > 32 * 1024 || games.insert(id, titles.entries.len()).is_some() { return None; }
                    output.write_all(&len.to_le_bytes()).ok()?;
                    output.write_all(&data).ok()?;
                    titles.entries.push(PickerTitle { id, title, platform: platform_id, name, year, cover: None,
                        aliases: Vec::new(), fields: offset, last_media: 0 });
                    offset += 4 + u64::from(len);
                }
                "GameAlternateName" => {
                    let [id, title]: [String; 2] = fields(&mut reader, &mut buffer, &["DatabaseID", "AlternateName"])?.try_into().ok()?;
                    let Ok(id) = id.parse() else { continue };
                    let Some(&at) = games.get(&id) else { continue };
                    let item = &mut titles.entries[at];
                    let title = name_key(&title);
                    if !title.is_empty() && item.aliases.len() < 24 && item.name != title && !item.aliases.contains(&title) {
                        item.aliases.push(title);
                    }
                }
                "GameImage" => {
                    let [id, name, kind]: [String; 3] = fields(&mut reader, &mut buffer, &["DatabaseID", "FileName", "Type"])?.try_into().ok()?;
                    let kind = match kind.as_str() {
                        "Box - Front" => 0u8, "Fanart - Background" => 1, "Clear Logo" => 2,
                        label if label.starts_with("Screenshot - ") => 3, _ => continue,
                    };
                    let Ok(id) = id.parse() else { continue };
                    let Some(&at) = games.get(&id) else { continue };
                    if !safe_image_file(&name) { continue; }
                    let item = &mut titles.entries[at];
                    output.write_all(&item.last_media.to_le_bytes()).ok()?;
                    output.write_all(&[kind, name.len() as u8]).ok()?;
                    output.write_all(name.as_bytes()).ok()?;
                    item.last_media = offset;
                    offset += 10 + name.len() as u64;
                    if kind == 0 && item.cover.is_none() { item.cover = Some(name); }
                }
                _ => {
                    let name = tag.name().as_ref().to_owned();
                    buffer.clear();
                    reader.read_to_end_into(quick_xml::name::QName(&name), &mut buffer).ok()?;
                }
            },
            Event::End(tag) if root && tag.name().as_ref() == "LaunchBox" => break,
            Event::Start(_) | Event::DocType(_) | Event::Eof => return None,
            _ => {}
        }
        if offset > PICKER_MAX_FILE.saturating_sub(PICKER_MAX_TABLE) { return None; }
    }
    if titles.entries.is_empty() { return None; }
    titles.entries.sort_unstable_by_key(|item| item.id);
    serde_json::to_writer(&mut output, &titles).ok()?;
    output.write_all(&offset.to_le_bytes()).ok()?;
    output.flush().ok()?;
    output.get_ref().sync_all().ok()?;
    let total = output.get_ref().metadata().ok()?.len();
    if total > PICKER_MAX_FILE || total.saturating_sub(offset + 8) > PICKER_MAX_TABLE { return None; }
    Some(())
}

static PICKER_DISK: Mutex<()> = Mutex::new(());
static PICKER_CACHE: Mutex<Option<(ArchiveStamp, Arc<PickerArchiveIndex>, std::time::Instant)>> = Mutex::new(None);
const PICKER_IDLE: Duration = Duration::from_secs(90);

fn picker_archive_stamp(path: &Path) -> Option<ArchiveStamp> {
    let file = std::fs::metadata(path).ok()?;
    Some(ArchiveStamp { path: path.to_owned(), size: file.len(), modified: file.modified().ok()? })
}

fn prepared_picker_path(stamp: &ArchiveStamp) -> Option<PathBuf> {
    let index = stamp.path.with_extension("picker-v2.index");
    let mut file = File::open(&index).ok()?;
    let mut header = [0; PICKER_HEADER as usize];
    file.read_exact(&mut header).ok()?;
    (header == picker_archive_header(stamp)? && file.metadata().ok()?.len() > PICKER_HEADER + 8).then_some(index)
}

fn prepare_picker_disk(stamp: &ArchiveStamp, force: bool) -> Option<PathBuf> {
    let _build = PICKER_DISK.lock().ok()?;
    if !force {
        if let Some(path) = prepared_picker_path(stamp) { return Some(path); }
    }
    let index = stamp.path.with_extension("picker-v2.index");
    let temporary = index.with_extension("index.part");
    let written = build_picker_catalog(&temporary, &stamp.path, stamp).is_some()
        && picker_archive_stamp(&stamp.path).as_ref() == Some(stamp)
        && std::fs::rename(&temporary, &index).is_ok();
    if !written { let _ = std::fs::remove_file(temporary); return None; }
    Some(index)
}

fn picker_archive_index(path: &Path, allow_build: bool) -> Option<Arc<PickerArchiveIndex>> {
    let stamp = picker_archive_stamp(path)?;
    // Share a prepared generation across both pickers, rapid searches, and the gallery.
    let mut cached = PICKER_CACHE.lock().ok()?;
    if let Some((old, index, accessed)) = &mut *cached {
        if *old == stamp { *accessed = std::time::Instant::now(); return Some(index.clone()); }
    }
    let index_path = if allow_build { prepare_picker_disk(&stamp, false)? } else { prepared_picker_path(&stamp)? };
    let index = Arc::new(match read_picker_index(&index_path, &stamp) {
        Some(index) => index,
        None if allow_build => read_picker_index(&prepare_picker_disk(&stamp, true)?, &stamp)?,
        None => return None,
    });
    *cached = Some((stamp, index.clone(), std::time::Instant::now()));
    Some(index)
}

fn picker_idle_time(cached: &mut Option<(ArchiveStamp, Arc<PickerArchiveIndex>, std::time::Instant)>, now: std::time::Instant) -> Option<Duration> {
    let (_, _, last) = cached.as_ref()?;
    let idle = now.saturating_duration_since(*last);
    if idle >= PICKER_IDLE { *cached = None; None } else { Some(PICKER_IDLE - idle) }
}

static PICKER_WARMING: AtomicBool = AtomicBool::new(false);
static PICKER_REAPING: AtomicBool = AtomicBool::new(false);

fn queue_picker_warm(path: PathBuf, force: bool) {
    if PICKER_WARMING.swap(true, Ordering::AcqRel) { return; }
    let worker = std::thread::Builder::new().name("LaunchBox catalog".into()).spawn(move || {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
        // If the archive is replaced while this worker prepares it, give the newer generation its turn.
        for attempt in 0..2 {
            let Some(stamp) = picker_archive_stamp(&path) else { break; };
            let _ = prepare_picker_disk(&stamp, force && attempt == 0);
            if picker_archive_stamp(&path).as_ref() == Some(&stamp) { break; }
        }
        PICKER_WARMING.store(false, Ordering::Release);
    });
    if worker.is_err() { PICKER_WARMING.store(false, Ordering::Release); }
}

fn schedule_picker_expiry() {
    if PICKER_REAPING.swap(true, Ordering::AcqRel) { return; }
    tauri::async_runtime::spawn(async {
        loop {
            let wait = {
                let Ok(mut cached) = PICKER_CACHE.lock() else { break; };
                let now = std::time::Instant::now();
                let wait = picker_idle_time(&mut cached, now);
                if wait.is_none() { PICKER_REAPING.store(false, Ordering::Release); }
                wait
            };
            let Some(wait) = wait else { return };
            tokio::time::sleep(wait).await;
        }
        PICKER_REAPING.store(false, Ordering::Release);
    });
}

async fn cached_picker_archive() -> Option<Arc<PickerArchiveIndex>> {
    static REFRESH: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let dir = crate::paths::get().cache().join("emulation");
    let cached = catalog_archive(&dir, &AtomicBool::new(false), true).await;
    let isolated = crate::isolated_data_dir().is_some();
    if !isolated {
        let needs_update = cached.as_ref().and_then(|path| std::fs::metadata(path).ok())
            .and_then(|file| file.modified().ok()).and_then(|date| date.elapsed().ok()).is_none_or(|age| age >= MAX_AGE);
        if needs_update {
            if let Ok(mut last) = REFRESH.lock() {
                if last.is_none_or(|time| time.elapsed() >= Duration::from_secs(60)) {
                    *last = Some(std::time::Instant::now());
                    tauri::async_runtime::spawn(async move { catalog_archive(&dir, &AtomicBool::new(false), false).await });
                }
            }
        }
    }
    let path = cached?;
    if !isolated && picker_archive_stamp(&path).as_ref().and_then(prepared_picker_path).is_none() {
        // Never hold the first interactive search behind the initial XML parse. The old
        // generation (if already open) can continue answering while the new file is built.
        queue_picker_warm(path.clone(), false);
        let mut cached = PICKER_CACHE.lock().ok()?;
        let (old, index, accessed) = cached.as_mut()?;
        if old.path != path { return None; }
        *accessed = std::time::Instant::now();
        return Some(index.clone());
    }
    let for_read = path.clone();
    let index = tauri::async_runtime::spawn_blocking(move || picker_archive_index(&for_read, isolated)).await.ok()?;
    match index {
        Some(index) => { schedule_picker_expiry(); Some(index) }
        None => { if !isolated { queue_picker_warm(path, true); } None }
    }
}

pub(crate) async fn picker_archive_search(title: &str) -> Option<Vec<PickerArchiveHit>> {
    let query = name_key(title);
    if !(2..=180).contains(&query.chars().count()) { return None; }
    let index = cached_picker_archive().await?;
    tauri::async_runtime::spawn_blocking(move || index.find(&query)).await.ok()
}

pub(crate) async fn picker_archive_game(id: u64) -> Option<PickerArchiveGame> {
    let index = cached_picker_archive().await?;
    tauri::async_runtime::spawn_blocking(move || index.game(id)).await.ok()?
}

#[tauri::command]
pub(crate) async fn emulation_metadata_search(platform: String, query: String) -> Result<Vec<MetadataSearchResult>, String> {
    let platform = crate::emulation_catalog::console_by_id(&platform).ok_or("Unknown emulation console")?.id;
    let query = name_key(query.trim());
    if query.chars().count() < 2 { return Ok(Vec::new()); }
    if query.chars().count() > 180 { return Err("Invalid game title".into()); }
    let dir = crate::paths::get().cache().join("emulation");
    let cancelled = AtomicBool::new(false);
    let path = catalog_archive(&dir, &cancelled, crate::isolated_data_dir().is_some()).await
        .ok_or("The emulation catalog is unavailable")?;
    tauri::async_runtime::spawn_blocking(move || {
        search_index(&path, platform, &cancelled).map(|index| index.find(&query))
            .ok_or_else(|| "The emulation catalog could not be read".to_owned())
    }).await.map_err(|_| "The emulation catalog could not be read".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_resolves_verified_title_variants_in_their_own_console() {
        let cases = [
            ("ps3", "Sony Playstation 3", "Disney Bolt", "Bolt", 15153),
            ("ps3", "Sony Playstation 3", "Disney’s Bolt", "Bolt", 15153),
            ("dreamcast", "Sega Dreamcast", "GigaWing", "Giga Wing", 8132),
            ("ps1", "Sony Playstation", "Gran Turismo 2 (Arcade Mode)", "Gran Turismo 2", 1008),
            ("ps1", "Sony Playstation", "Gran Turismo 2 (Simulation Mode)", "Gran Turismo 2", 1008),
            ("ps3", "Sony Playstation 3", "ICO™ & Shadow of the Colossus® Classics HD (BCES-01097 EU)",
                "The ICO & Shadow of the Colossus Collection", 12379),
            ("xbox", "Microsoft Xbox", "Jet Set Radio Future (Europe) (En,Fr,De,Es,It).xiso",
                "JSRF: Jet Set Radio Future", 6082),
            ("ps3", "Sony Playstation 3", "London 2012", "London 2012: The Official Video Game of the Olympic Games", 14435),
            ("ps2", "Sony Playstation 2", "Psychonauts (Italian B33 Finale)", "Psychonauts", 1004),
            ("ps2", "Sony Playstation 2", "Scarface", "Scarface: The World Is Yours", 5364),
            ("ps2", "Sony Playstation 2", "Tony Hawk's Underground (1.02)", "Tony Hawk's Underground", 4774),
            ("ps2", "Sony Playstation 2", "Woody Woodpecker", "Woody Woodpecker: Escape from Buzz Buzzard Park", 23853),
            ("switch", "Nintendo Switch", "Kirbys Dream Buffet", "Kirby's Dream Buffet", 214455),
            ("switch", "Nintendo Switch", "Kirbys Return to Dream Land Deluxe", "Kirby's Return to Dream Land Deluxe", 215520),
            ("switch", "Nintendo Switch", "Luigis Mansion 2 HD", "Luigi's Mansion 2 HD", 448533),
            ("switch", "Nintendo Switch", "Luigis Mansion 3", "Luigi's Mansion 3", 171964),
            ("switch", "Nintendo Switch", "New Super Mario Bros U", "New Super Mario Bros. U Deluxe", 162252),
            ("switch", "Nintendo Switch", "Pokémon FireRed", "Pokémon FireRed Version", 470378),
            ("switch", "Nintendo Switch", "Pokémon LeafGreen", "Pokémon LeafGreen Version", 470379),
            ("switch", "Nintendo Switch", "Super Mario Odissey", "Super Mario Odyssey", 136132),
        ];
        let mut xml = String::from("<LaunchBox>");
        let mut ids = HashSet::new();
        let mut wanted = HashSet::new();
        for (console, platform, raw, title, id) in cases {
            if ids.insert(id) {
                let title = title.replace('&', "&amp;");
                xml.push_str(&format!("<Game><DatabaseID>{id}</DatabaseID><Platform>{platform}</Platform><Name>{title}</Name></Game>"));
            }
            wanted.extend(automatic_keys(console, raw, None).into_iter().map(|title| (console, title)));
        }
        xml.push_str(r#"
            <Game><DatabaseID>20</DatabaseID><Platform>Sony Playstation</Platform><Name>Gran Turismo 2: Bonus Disc</Name></Game>
            <Game><DatabaseID>21</DatabaseID><Platform>Sega Dreamcast</Platform><Name>Giga Wing 2</Name></Game>
            <Game><DatabaseID>22</DatabaseID><Platform>Sony Playstation 2</Platform><Name>Disney Bolt</Name></Game>
            <Game><DatabaseID>23</DatabaseID><Platform>Nintendo Wii U</Platform><Name>New Super Mario Bros. U</Name></Game>
            <GameAlternateName><DatabaseID>12379</DatabaseID><AlternateName>ICO &amp; Shadow of the Colossus Classics HD</AlternateName></GameAlternateName>
            <GameAlternateName><DatabaseID>6082</DatabaseID><AlternateName>Jet Set Radio Future</AlternateName></GameAlternateName>
            <GameImage><DatabaseID>214455</DatabaseID><Type>Box - Front</Type><FileName>kirby.jpg</FileName></GameImage>
        </LaunchBox>"#);
        let results = read_catalog(xml.as_bytes(), &wanted, &HashSet::new(), None, &AtomicBool::new(false)).unwrap();
        for (console, _, raw, _, id) in cases {
            assert_eq!(automatic_match(&results, console, automatic_keys(console, raw, None))
                .map(|game| game.database_id), Some(id), "{console}: {raw}");
        }
        let kirby = automatic_match(&results, "switch", automatic_keys("switch", "Kirbys Dream Buffet", None)).unwrap();
        assert_eq!(kirby.covers, ["https://images.launchbox-app.com/kirby.jpg"]);
    }

    #[test]
    fn scan_preserves_ambiguity_before_trying_another_title() {
        let xml = br#"<LaunchBox>
            <Game><DatabaseID>1</DatabaseID><Platform>Nintendo Switch</Platform><Name>One's Game</Name></Game>
            <Game><DatabaseID>2</DatabaseID><Platform>Nintendo Switch</Platform><Name>Ones' Game</Name></Game>
            <Game><DatabaseID>3</DatabaseID><Platform>Nintendo Switch</Platform><Name>Other Game</Name></Game>
        </LaunchBox>"#;
        let keys = automatic_keys("switch", "Ones Game", Some("Other Game"));
        let wanted = keys.iter().cloned().map(|title| ("switch", title)).collect();
        let results = read_catalog(xml.as_slice(), &wanted, &HashSet::new(), None, &AtomicBool::new(false)).unwrap();
        assert!(automatic_match(&results, "switch", keys).is_none());
        assert_eq!(fallback_title("ps1", "Gran Turismo 2 (Plus)"), "gran turismo 2 plus");
        assert_eq!(fallback_title("ps3", "ICO (Collector's Edition)"), "ico collector's edition");
        assert_eq!(fallback_title("gba", "Pokémon FireRed"), "pokemon firered");
    }

    #[test]
    fn scan_prefers_the_verified_switch_duplicate_when_present() {
        let first = "<Game><DatabaseID>442130</DatabaseID><Platform>Nintendo Switch</Platform><Name>Pokémon Legends: Z-A</Name></Game>";
        let duplicates = "<Game><DatabaseID>463091</DatabaseID><Platform>Nintendo Switch</Platform><Name>Pokémon Legends Z-A</Name></Game>
            <Game><DatabaseID>484658</DatabaseID><Platform>Nintendo Switch</Platform><Name>Pokémon™ Legends: Z-A</Name></Game>";
        let key = ("switch", name_key("Pokémon Legends Z A"));
        let wanted = HashSet::from([key.clone()]);
        for (primary, fallback, expected) in [(first, duplicates, Some(442130)), (duplicates, first, Some(442130)), ("", duplicates, None)] {
            let xml = format!("<LaunchBox>{primary}{fallback}</LaunchBox>");
            let results = read_catalog(xml.as_bytes(), &wanted, &HashSet::new(), None, &AtomicBool::new(false)).unwrap();
            assert_eq!(results.matches.get(&key).map(|game| game.database_id), expected);
        }
    }

    #[test]
    fn inverted_articles_keep_the_subtitle_and_require_a_title_boundary() {
        assert_eq!(name_key("Getaway, The"), name_key("The Getaway"));
        assert_eq!(name_key("Getaway, The - Black Monday"), name_key("The Getaway: Black Monday"));
        assert_eq!(name_key("Adventure, An: Second Visit"), name_key("An Adventure: Second Visit"));
        assert_eq!(name_key("I, the Jury"), "i the jury");
        assert_ne!(name_key("The Getaway"), name_key("Getaway, The - Black Monday"));
    }

    #[test]
    fn clear_logos_prefer_english_and_use_world_art_when_language_is_unknown() {
        assert_eq!(english_logo_priority("Japan", "en-US"), Some(0));
        assert_eq!(english_logo_priority("United States", "fr-CA"), None);
        assert!(english_logo_priority("United Kingdom", "") < english_logo_priority("World", ""));
        assert!(english_logo_priority("World", "") < english_logo_priority("", ""));
        assert_eq!(english_logo_priority("Germany", ""), None);
    }

    #[test]
    fn the_box_of_the_dump_s_own_market_comes_first() {
        let boxes = |rom_region: &str| {
            let mut game = ReviewMetadata::artwork_only("Some Game").unwrap();
            game.covers = ["na.jpg", "plain.jpg", "jp.jpg", "eu.jpg", "world.jpg"].map(str::to_owned).to_vec();
            game.cover_regions = ["North America", "", "Japan", "Europe", "World"].map(str::to_owned).to_vec();
            game.prefer_region(rom_region);
            game.covers
        };
        assert_eq!(boxes("Europe"), ["eu.jpg", "world.jpg", "na.jpg", "plain.jpg", "jp.jpg"]);
        assert_eq!(boxes("J"), ["jp.jpg", "world.jpg", "na.jpg", "plain.jpg", "eu.jpg"]);
        assert_eq!(boxes("Japan, USA"), boxes("USA"));
        assert_eq!(boxes("Japan, Europe"), boxes("Europe"));
        assert_eq!(boxes("USA, Europe"), ["na.jpg", "world.jpg", "plain.jpg", "jp.jpg", "eu.jpg"]);
        // A region the catalog has no boxes by leaves the catalog's order.
        assert_eq!(boxes("Korea"), ["na.jpg", "plain.jpg", "jp.jpg", "eu.jpg", "world.jpg"]);
    }

    #[test]
    fn the_file_name_finds_the_game_its_code_names_too_briefly() {
        // Request 154: the disc says «Beowulf», the file «Beowulf - The Game (Europe)», the catalog «Beowulf: The Game».
        let xml = br#"<LaunchBox>
            <Game><DatabaseID>5</DatabaseID><Platform>Sony Playstation 3</Platform><Name>Beowulf: The Game</Name><ReleaseYear>2007</ReleaseYear></Game>
        </LaunchBox>"#;
        let code = ("ps3", name_key("Beowulf"));
        let file = ("ps3", name_key("Beowulf - The Game"));
        let wanted = HashSet::from([code.clone(), file.clone()]);
        let results = read_catalog(&xml[..], &wanted, &HashSet::new(), None, &AtomicBool::new(false)).unwrap();
        assert!(!results.matches.contains_key(&code));
        assert_eq!(results.matches.get(&file).map(|game| game.database_id), Some(5));
    }

    #[test]
    fn accents_and_the_ampersand_do_not_make_two_names_of_one() {
        assert_eq!(name_key("Pokemon - Emerald Version"), name_key("Pokémon: Emerald Version"));
        assert_eq!(name_key("OKAMI"), name_key("Ōkami"));
        assert_eq!(name_key("Ratchet and Clank 3"), name_key("Ratchet & Clank 3"));
        assert_eq!(name_key("Sam&Max"), "sam and max");
        assert_ne!(name_key("Pokemon Red"), name_key("Pokemon Blue"));
    }

    #[test]
    fn search_and_saved_identity_exclude_other_generations() {
        let xml = br#"<LaunchBox>
            <Game><DatabaseID>100</DatabaseID><Platform>Sony Playstation 2</Platform><Name>Spider-Man 2</Name><ReleaseYear>2004</ReleaseYear></Game>
            <Game><DatabaseID>201</DatabaseID><Platform>Sony Playstation 5</Platform><Name>Marvel's Spider-Man 2</Name><ReleaseYear>2023</ReleaseYear></Game>
            <Game><DatabaseID>300</DatabaseID><Platform>Nintendo Game Boy Advance</Platform><Name>Spider-Man 2</Name></Game>
            <GameAlternateName><DatabaseID>201</DatabaseID><AlternateName>Spider-Man 2</AlternateName></GameAlternateName>
            <GameImage><DatabaseID>100</DatabaseID><Type>Box - Front</Type><FileName>ps2.jpg</FileName></GameImage>
            <GameImage><DatabaseID>201</DatabaseID><Type>Box - Front</Type><FileName>ps5.jpg</FileName></GameImage>
        </LaunchBox>"#;
        let selected = [("ps2", 100), ("ps2", 201), ("ps2", 300)].into_iter().collect();
        let wanted = [("ps2", name_key("Spider Man 2"))].into_iter().collect();
        let query = name_key("Spider-Man");
        let matches = read_catalog(xml.as_slice(), &wanted, &selected, Some("ps2"), &AtomicBool::new(false)).unwrap();
        assert_eq!(matches.identified.len(), 1);
        assert_eq!(matches.matches[&("ps2", name_key("Spider Man 2"))].title, "Spider-Man 2");
        let results = matches.search.unwrap().find(&query);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, 100);
        assert_eq!(results[0].year, Some(2004));
        assert_eq!(results[0].covers, ["https://images.launchbox-app.com/ps2.jpg"]);
    }

    #[test]
    fn canonical_titles_and_art_are_scoped_to_one_console_and_one_entry() {
        let xml = br#"<LaunchBox>
            <Game><DatabaseID>1</DatabaseID><Platform>Sony Playstation 3</Platform><Name>A &amp; B: 2</Name></Game>
            <Game><DatabaseID>2</DatabaseID><Platform>Microsoft Xbox</Platform><Name>A &amp; B: 2</Name></Game>
            <Game><DatabaseID>3</DatabaseID><Platform>Microsoft Xbox 360</Platform><Name>A &amp; B: 2</Name></Game>
            <Game><DatabaseID>4</DatabaseID><Platform>Sony Playstation 3</Platform><Name>Alternate Edition</Name></Game>
            <GameAlternateName><DatabaseID>1</DatabaseID><AlternateName>Alias &#50;</AlternateName></GameAlternateName>
            <GameAlternateName><DatabaseID>4</DatabaseID><AlternateName>Alias 2</AlternateName></GameAlternateName>
            <GameImage><DatabaseID>1</DatabaseID><Type>Box - Front</Type><FileName>ps3.jpg</FileName></GameImage>
            <GameImage><DatabaseID>1</DatabaseID><Type>Clear Logo</Type><FileName>ps3-logo.png</FileName></GameImage>
            <GameImage><DatabaseID>1</DatabaseID><Type>Box - Front</Type><FileName>../other.png</FileName></GameImage>
            <GameImage><DatabaseID>2</DatabaseID><Type>Box - Front</Type><FileName>xbox.jpg</FileName></GameImage>
            <GameImage><DatabaseID>3</DatabaseID><Type>Fanart - Background</Type><FileName>x360.png</FileName></GameImage>
        </LaunchBox>"#;
        let wanted = [("ps3", "a & b 2"), ("ps3", "alias 2"), ("xbox", "a & b 2"), ("xbox360", "a & b 2")]
            .into_iter().map(|(console, title)| (console, name_key(title))).collect();
        let matches = read_catalog(xml.as_slice(), &wanted, &HashSet::new(), None, &AtomicBool::new(false)).unwrap().matches;
        assert_eq!(matches.len(), 3);
        assert_eq!(matches[&("ps3", name_key("a & b 2"))].covers, ["https://images.launchbox-app.com/ps3.jpg"]);
        assert_eq!(matches[&("ps3", name_key("a & b 2"))].logos, ["https://images.launchbox-app.com/ps3-logo.png"]);
        assert_eq!(matches[&("xbox", name_key("a & b 2"))].covers, ["https://images.launchbox-app.com/xbox.jpg"]);
        assert_eq!(matches[&("xbox360", name_key("a & b 2"))].backgrounds, ["https://images.launchbox-app.com/x360.png"]);
        assert!(read_catalog(xml.as_slice(), &wanted, &HashSet::new(), None, &AtomicBool::new(true)).is_none());
    }

    #[test]
    fn scan_resolves_a_unique_subtitle_without_guessing_an_edition_or_sequel() {
        let xml = br#"<LaunchBox>
            <Game><DatabaseID>8575</DatabaseID><Platform>Sony Playstation 3</Platform><Name>The Elder Scrolls V: Skyrim</Name><ReleaseYear>2011</ReleaseYear></Game>
            <Game><DatabaseID>16637</DatabaseID><Platform>Sony Playstation 3</Platform><Name>The Elder Scrolls V: Skyrim Legendary Edition</Name></Game>
            <Game><DatabaseID>23267</DatabaseID><Platform>Sony Playstation 3</Platform><Name>The Elder Scrolls V: Skyrim: Dragonborn</Name></Game>
            <Game><DatabaseID>2382</DatabaseID><Platform>Windows</Platform><Name>Skyrim</Name></Game>
            <Game><DatabaseID>94</DatabaseID><Platform>Sony Playstation 3</Platform><Name>Series A: Shared Name</Name></Game>
            <Game><DatabaseID>95</DatabaseID><Platform>Sony Playstation 3</Platform><Name>Series B: Shared Name</Name></Game>
            <Game><DatabaseID>96</DatabaseID><Platform>Sony Playstation 3</Platform><Name>Series C: Known Alias</Name></Game>
            <Game><DatabaseID>97</DatabaseID><Platform>Sony Playstation 3</Platform><Name>Another Game</Name></Game>
            <Game><DatabaseID>98</DatabaseID><Platform>Sony Playstation 3</Platform><Name>A Sequel 2</Name></Game>
            <Game><DatabaseID>99</DatabaseID><Platform>Sony Playstation 3</Platform><Name>Shared Exact</Name></Game>
            <Game><DatabaseID>100</DatabaseID><Platform>Sony Playstation 3</Platform><Name>Shared Exact</Name></Game>
            <Game><DatabaseID>101</DatabaseID><Platform>Sony Playstation 3</Platform><Name>Series A: Shared Exact</Name></Game>
            <Game><DatabaseID>102</DatabaseID><Platform>Sony Playstation 3</Platform><Name>Racing Game: Complete Edition</Name></Game>
            <Game><DatabaseID>103</DatabaseID><Platform>Sony Playstation 3</Platform><Name>Adventure: Episode 1</Name></Game>
            <Game><DatabaseID>104</DatabaseID><Platform>Sony Playstation 3</Platform><Name>Adventure: Part XII</Name></Game>
            <GameAlternateName><DatabaseID>97</DatabaseID><AlternateName>Known Alias</AlternateName></GameAlternateName>
            <GameImage><DatabaseID>8575</DatabaseID><Type>Box - Front</Type><FileName>skyrim.jpg</FileName></GameImage>
            <GameImage><DatabaseID>8575</DatabaseID><Type>Fanart - Background</Type><FileName>background.jpg</FileName></GameImage>
            <GameImage><DatabaseID>8575</DatabaseID><Type>Clear Logo</Type><FileName>skyrim-logo.png</FileName></GameImage>
        </LaunchBox>"#;
        let wanted = ["Skyrim", "Skyrim Legendary Edition", "Shared Name", "Shared Exact", "Known Alias", "A Sequel", "Dragonborn", "Sky", "Complete Edition", "Episode 1", "Part XII"].into_iter()
            .map(|title| ("ps3", name_key(title))).collect();
        let selected = [("ps3", 16637)].into_iter().collect();
        let cancelled = AtomicBool::new(false);
        let results = read_catalog(xml.as_slice(), &wanted, &selected, None, &cancelled).unwrap();
        let skyrim = &results.matches[&("ps3", name_key("Skyrim"))];
        assert_eq!((skyrim.database_id, skyrim.year), (8575, Some(2011)));
        assert_eq!(skyrim.covers, ["https://images.launchbox-app.com/skyrim.jpg"]);
        assert_eq!(skyrim.backgrounds, ["https://images.launchbox-app.com/background.jpg"]);
        assert_eq!(skyrim.logos, ["https://images.launchbox-app.com/skyrim-logo.png"]);
        assert_eq!(results.matches[&("ps3", name_key("Known Alias"))].database_id, 97);
        assert_eq!(results.matches[&("ps3", name_key("Skyrim Legendary Edition"))].database_id, 16637);
        assert_eq!(results.identified[&("ps3", 16637)].database_id, 16637);
        for missing in ["Shared Name", "Shared Exact", "A Sequel", "Dragonborn", "Sky", "Complete Edition", "Episode 1", "Part XII"] {
            assert!(!results.matches.contains_key(&("ps3", name_key(missing))), "{missing}");
        }
    }
}
