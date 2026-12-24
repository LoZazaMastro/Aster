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
    /// Classification of the single prepared arcade image, not of the first search result.
    #[serde(skip_serializing_if = "Option::is_none")]
    arcade_cover_kind: Option<&'static str>,
    pub(crate) square_covers: Vec<String>,
    /// The region the catalog gives for each of `covers`, empty where it gives none.
    #[serde(skip)]
    cover_regions: Vec<String>,
    #[serde(skip)]
    cover_priorities: Vec<u8>,
    pub(crate) backgrounds: Vec<String>,
    pub(crate) logos: Vec<String>,
    #[serde(skip)]
    logo_priorities: Vec<u8>,
    /// The catalog's titles for single markets, with the market: `(region, title)`.
    #[serde(skip)]
    regional_titles: Vec<(String, String)>,
    /// The catalog's main name, kept when `title` became the dump's regional title: artwork is
    /// still looked up by it.
    #[serde(skip)]
    catalog_name: Option<String>,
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
    /// The catalog's region of `covers[index]`, when the catalog gave one for every cover.
    pub(crate) fn cover_region(&self, index: usize) -> Option<&str> {
        (self.cover_regions.len() == self.covers.len()).then(|| self.cover_regions.get(index).map(String::as_str)).flatten()
    }

    /// Drops covers together with their regions and kinds, so each still describes its own picture.
    pub(crate) fn retain_covers(&mut self, mut keep: impl FnMut(&str) -> bool) {
        fn marked<T>(values: &mut Vec<T>, kept: &[bool]) {
            if values.len() != kept.len() { values.clear(); return; }
            let mut index = 0;
            values.retain(|_| { index += 1; kept[index - 1] });
        }
        let kept: Vec<bool> = self.covers.iter().map(|source| keep(source)).collect();
        marked(&mut self.cover_regions, &kept);
        marked(&mut self.cover_priorities, &kept);
        marked(&mut self.covers, &kept);
        if self.covers.is_empty() { self.arcade_cover_kind = None; }
    }

    pub(crate) fn set_prepared_cover(&mut self, console: &str, selected: Option<(usize, String)>) {
        let Some((index, path)) = selected.filter(|(index, _)| *index < self.covers.len()) else {
            self.retain_covers(|_| false);
            return;
        };
        let region = self.cover_region(index).map(str::to_owned);
        let priority = (self.cover_priorities.len() == self.covers.len()).then(|| self.cover_priorities[index]);
        self.covers = vec![path];
        self.cover_regions = region.into_iter().collect();
        self.cover_priorities = priority.into_iter().collect();
        self.arcade_cover_kind = match (console, self.cover_priorities.as_slice()) {
            ("arcade" | "fbneo", [0]) => Some("box"),
            ("arcade" | "fbneo", [1]) => Some("flyer"),
            ("arcade" | "fbneo", [2]) => Some("reconstruction"),
            ("arcade" | "fbneo", [3]) => Some("fanart"),
            _ => None,
        };
    }

    /// Puts first the boxes of the market the dump is from: a European disc gets the European
    /// box where the catalog has one. The others keep their order after it.
    pub(crate) fn prefer_region(&mut self, rom_region: &str) {
        let Some(order) = region_order(rom_region) else { return; };
        if self.cover_regions.len() != self.covers.len() { return; }
        if self.cover_priorities.len() != self.covers.len() { self.cover_priorities = vec![u8::MAX; self.covers.len()]; }
        let mut ranked: Vec<_> = std::mem::take(&mut self.covers).into_iter()
            .zip(std::mem::take(&mut self.cover_regions)).collect();
        // A regional preference must not promote a flyer above an actual box.
        let mut start = 0;
        while start < ranked.len() {
            let end = start + self.cover_priorities[start..].iter().take_while(|rank| **rank == self.cover_priorities[start]).count();
            ranked[start..end].sort_by_key(|(_, region)| order.iter().position(|name| name.eq_ignore_ascii_case(region.trim())).unwrap_or(order.len()));
            start = end;
        }
        (self.covers, self.cover_regions) = ranked.into_iter().unzip();
    }

    /// The name to look artwork up by: the catalog's main one, even when a regional title shows.
    pub(crate) fn lookup_title(&self) -> &str {
        self.catalog_name.as_deref().unwrap_or(&self.title)
    }

    /// Shows the title the game has in the dump's own market, as RomMeta keeps a regional title
    /// with its release: a European «Star Fox 64» dump reads «Lylat Wars». The catalog names the
    /// market of each alternate title; the dump's region picks it (`region_order`, world-wide
    /// names aside). With several names for that market, the one the dump itself carries wins,
    /// and without it none is guessed. Only Latin-script names are taken: the catalog's other
    /// names are native spellings the player's interface may not read.
    pub(crate) fn prefer_regional_title(&mut self, rom_region: &str, dump_titles: &[&str]) {
        let Some(order) = region_order(rom_region) else { return; };
        let market = |region: &str| order.iter().position(|name| !name.eq_ignore_ascii_case("World") && name.eq_ignore_ascii_case(region.trim()));
        let Some(best) = self.regional_titles.iter().filter_map(|(region, _)| market(region)).min() else { return; };
        let mut names: Vec<&str> = Vec::new();
        for (region, title) in &self.regional_titles {
            if market(region) == Some(best) && latin(title) && !names.iter().any(|name| name_key(name) == name_key(title)) {
                names.push(title);
            }
        }
        let dump_keys: Vec<String> = dump_titles.iter().map(|title| name_key(title)).filter(|key| !key.is_empty()).collect();
        let chosen = names.iter().find(|name| dump_keys.contains(&name_key(name))).copied()
            .or_else(|| (names.len() == 1).then(|| names[0]));
        let Some(chosen) = chosen.map(str::to_owned) else { return; };
        if name_key(&chosen) == name_key(&self.title) { return; }
        self.catalog_name = Some(std::mem::replace(&mut self.title, chosen));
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
            covers: Vec::new(), arcade_cover_kind: None, square_covers: Vec::new(), cover_regions: Vec::new(), cover_priorities: Vec::new(),
            backgrounds: Vec::new(), logos: Vec::new(), logo_priorities: Vec::new(), regional_titles: Vec::new(), catalog_name: None })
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

/// Whether a refresh behind the scenes may start: never two at a time, and not again within a
/// minute of the last one (each search asks).
fn refresh_due(running: bool, since_last: Option<Duration>) -> bool {
    !running && since_last.is_none_or(|elapsed| elapsed >= Duration::from_secs(60))
}

/// Looks for a newer catalogue without making anybody wait. `catalog_archive` decides by itself
/// whether the one on disk is old enough to ask, and swaps the new file in with a rename.
fn refresh_catalog_later(dir: PathBuf) {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let Ok(mut last) = LAST.lock() else { return };
        if !refresh_due(RUNNING.load(Ordering::Acquire), last.map(|at| at.elapsed())) { return; }
        *last = Some(std::time::Instant::now());
        RUNNING.store(true, Ordering::Release);
    }
    tauri::async_runtime::spawn(async move {
        catalog_archive(&dir, &AtomicBool::new(false), false).await;
        RUNNING.store(false, Ordering::Release);
    });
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

pub(crate) fn title_article_first(title: &str) -> Cow<'_, str> {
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

/// Written in the Latin alphabet, accents included, with at least one letter.
fn latin(title: &str) -> bool {
    let title = title.trim();
    !title.is_empty() && title.chars().count() <= 180 && !title.chars().any(char::is_control)
        && title.chars().any(char::is_alphabetic)
        && title.chars().filter(|c| c.is_alphabetic()).all(|c| c <= '\u{024F}' || ('\u{1E00}'..='\u{1EFF}').contains(&c))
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

// A trailing + can be the only edition marker (Pokémon Red vs Red++).
// Keep its count for console matching, but leave punctuation between
// words and the broader, interactive search unchanged.
fn edition_key(platform: &str, title: &str) -> String {
    let mut key = name_key(title);
    if !key.is_empty() && !matches!(platform, "arcade" | "fbneo" | "scummvm") {
        for mark in title.chars().rev().take_while(|c| !c.is_alphanumeric()) {
            if matches!(mark, '+' | '＋') { key.push('+'); }
        }
    }
    key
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
        && tag.split(',').all(|lang| matches!(lang.trim(), "En" | "Fr" | "De" | "Es" | "It" | "Ja" | "Nl" | "Pt" | "Ru"
            | "Sv" | "No" | "Da" | "Fi" | "Pl" | "Ko" | "Zh" | "El" | "Cs" | "Hu" | "Tr")));
    version || serial || xiso_market || language_note(tag)
        || ["Arcade Mode", "Simulation Mode"].iter().any(|mode| tag.eq_ignore_ascii_case(mode))
}

/// A note about the copy, led by its language: «(Italian)», «(Italian B33 Finale)», «(English
/// Patched)». It says which dump or translation the file is, never which game, so it is set aside
/// like a region. The whole name is still tried first, and an edition («(Plus)») is left alone.
fn language_note(tag: &str) -> bool {
    let first = tag.split_whitespace().next().unwrap_or_default().trim_end_matches(',').to_lowercase();
    matches!(first.as_str(), "english" | "italian" | "italiano" | "french" | "german" | "spanish" | "portuguese"
        | "japanese" | "russian" | "dutch" | "polish" | "korean" | "chinese" | "ita" | "eng" | "fra" | "ger" | "spa" | "esp")
}

fn fallback_title(console: &str, title: &str) -> String {
    let title = title.trim_end();
    let xiso = console == "xbox" && title.to_ascii_lowercase().ends_with(".xiso");
    let mut base = if xiso { &title[..title.len() - 5] } else { title };
    while let Some((main, tag)) = base.strip_suffix(')').and_then(|title| title.rsplit_once('(')) {
        if !release_tag(tag, xiso) { break; }
        base = main.trim_end();
    }
    let key = edition_key(console, base);
    // Alternate spellings and short titles verified against the catalogue for this console.
    // Keep edition-bearing names intact outside these explicit associations.
    match (console, key.as_str()) {
        ("dreamcast", "gigawing") => "giga wing".into(),
        ("ps3", "disney bolt" | "disney's bolt") => "bolt".into(),
        ("ps3", "london 2012") => "london 2012 the official video game of the olympic games".into(),
        ("ps2", "scarface") => "scarface the world is yours".into(),
        ("ps2", "woody woodpecker") => "woody woodpecker escape from buzz buzzard park".into(),
        ("switch", "new super mario bros u") => "new super mario bros u deluxe".into(),
        ("switch", "pokemon firered") => "pokemon firered version".into(),
        ("switch", "pokemon leafgreen") => "pokemon leafgreen version".into(),
        ("switch", "super mario odissey") => "super mario odyssey".into(),
        _ => key,
    }
}

// A short name is useful only on the system where it was checked. Keep the
// full title and database ID together: another edition, a renamed entry or
// a replacement in a later catalogue should send the player to the picker.
const COMMON_NAMES: &[(&str, &str, &str, u64)] = &[
    ("nes", "legend of zelda", "the legend of zelda", 113),
    ("nes", "zelda ii", "zelda ii the adventure of link", 2758),
    ("snes", "donkey kong country 2", "donkey kong country 2 diddy's kong quest", 1525),
    ("snes", "final fantasy 6", "final fantasy vi", 108333),
    ("snes", "yoshis island", "super mario world 2 yoshi's island", 137),
    ("snes", "zelda a link to the past", "the legend of zelda a link to the past", 1318),
    ("n64", "kirby 64", "kirby 64 the crystal shards", 262),
    ("n64", "majoras mask", "the legend of zelda majora's mask", 175),
    ("n64", "mario 64", "super mario 64", 216),
    ("n64", "smash bros", "super smash bros", 404),
    ("n64", "zelda ocarina of time", "the legend of zelda ocarina of time", 161),
    ("gb", "links awakening", "the legend of zelda link's awakening", 3193),
    ("gb", "metroid ii", "metroid ii return of samus", 6771),
    ("gb", "pokemon yellow", "pokemon yellow version", 2359),
    ("gb", "super mario land 2", "super mario land 2 6 golden coins", 1727),
    ("gbc", "links awakening dx", "the legend of zelda link's awakening dx", 8625),
    ("gbc", "zelda oracle of ages", "the legend of zelda oracle of ages", 6122),
    ("gba", "pokemon leafgreen", "pokemon leafgreen version", 2314),
    ("gba", "pokemon sapphire", "pokemon sapphire version", 2364),
    ("gba", "super mario advance 4", "super mario advance 4 super mario bros 3", 2350),
    ("nds", "dragon quest ix", "dragon quest ix sentinels of the starry skies", 11043),
    ("nds", "pokemon black", "pokemon black version", 2370),
    ("nds", "pokemon heartgold", "pokemon heartgold version", 2368),
    ("nds", "pokemon pearl", "pokemon pearl version", 2366),
    ("nds", "pokemon platinum", "pokemon platinum version", 2367),
    ("nds", "pokemon white", "pokemon white version", 2371),
    ("nds", "zelda phantom hourglass", "the legend of zelda phantom hourglass", 2245),
    ("3ds", "majoras mask 3d", "the legend of zelda majora's mask 3d", 23870),
    ("3ds", "zelda a link between worlds", "the legend of zelda a link between worlds", 18165),
    ("3ds", "zelda ocarina of time 3d", "the legend of zelda ocarina of time 3d", 12698),
    ("gc", "eternal darkness", "eternal darkness sanity's requiem", 6970),
    ("gc", "mario sunshine", "super mario sunshine", 2236),
    ("gc", "metroid prime 2", "metroid prime 2 echoes", 6426),
    ("gc", "smash bros melee", "super smash bros melee", 5654),
    ("gc", "zelda four swords adventures", "the legend of zelda four swords adventures", 6996),
    ("gc", "zelda twilight princess", "the legend of zelda twilight princess", 448239),
    ("wii", "mario galaxy", "super mario galaxy", 40),
    ("wii", "mario galaxy 2", "super mario galaxy 2", 163727),
    ("wii", "metroid prime 3", "metroid prime 3 corruption", 233),
    ("wii", "smash bros brawl", "super smash bros brawl", 3518),
    ("wii", "zelda skyward sword", "the legend of zelda skyward sword", 448795),
    ("wiiu", "zelda breath of the wild", "the legend of zelda breath of the wild", 123994),
    ("switch", "links awakening", "the legend of zelda link's awakening", 168410),
    ("switch", "smash bros ultimate", "super smash bros ultimate", 158007),
    ("switch", "zelda breath of the wild", "the legend of zelda breath of the wild", 129189),
    ("switch", "zelda tears of the kingdom", "the legend of zelda tears of the kingdom", 215519),
    ("ps1", "abes oddysee", "oddworld abe's oddysee", 2420),
    ("ps1", "crash bandicoot 2", "crash bandicoot 2 cortex strikes back", 5689),
    ("ps1", "ctr", "ctr crash team racing", 1007),
    ("ps1", "legend of dragoon", "the legend of dragoon", 6772),
    ("ps1", "resident evil 3", "resident evil 3 nemesis", 1013),
    ("ps2", "dragon quest viii", "dragon quest viii journey of the cursed king", 7226),
    ("ps2", "pes 2013", "pes 2013 pro evolution soccer", 16231),
    ("ps2", "simpsons hit and run", "the simpsons hit and run", 5420),
    ("ps2", "star wars battlefront 2", "star wars battlefront ii", 4780),
    ("ps3", "last of us", "the last of us", 10392),
    ("ps3", "ni no kuni", "ni no kuni wrath of the white witch", 14536),
    ("psp", "crisis core", "crisis core final fantasy vii", 81),
    ("vita", "danganronpa 2", "danganronpa 2 goodbye despair", 21150),
    ("master-system", "wonder boy iii", "wonder boy iii the dragon's trap", 3108),
    ("mega-drive", "fifa 98", "fifa 98 road to world cup", 34065),
    ("mega-drive", "lion king", "the lion king", 669),
    ("mega-drive", "mortal kombat 2", "mortal kombat ii", 642),
    ("mega-drive", "phantasy star 4", "phantasy star iv", 127),
    ("mega-drive", "shinobi iii", "shinobi iii return of the ninja master", 120),
    ("saturn", "albert odyssey", "albert odyssey legend of eldean", 9611),
    ("dreamcast", "capcom vs snk 2", "capcom vs snk 2 millionaire fighting 2001", 14993),
    ("dreamcast", "house of the dead 2", "the house of the dead 2", 3961),
    ("dreamcast", "rayman 2", "rayman 2 the great escape", 3957),
    ("dreamcast", "shenmue 2", "shenmue ii", 16260),
    ("dreamcast", "typing of the dead", "the typing of the dead", 11074),
    ("xbox", "burnout 3", "burnout 3 takedown", 6011),
    ("xbox", "crimson skies", "crimson skies high road to revenge", 30255),
    ("xbox", "jsrf", "jsrf jet set radio future", 6082),
    ("xbox", "max payne 2", "max payne 2 the fall of max payne", 8012),
    ("xbox360", "call of duty 4", "call of duty 4 modern warfare", 7159),
    ("xbox360", "fable 2", "fable ii", 807),
    ("xbox360", "guitar hero iii", "guitar hero iii legends of rock", 7488),
    ("xbox360", "kameo", "kameo elements of power", 7496),
];

// name_key never emits control characters. Keep these requests separate
// from ordinary names, alternate spellings and whole-subtitle matches.
const COMMON_PREFIX: char = '\x01';

fn common_key(console: &str, key: &str, title: &str, file: Option<&str>) -> Option<String> {
    let plain = |raw: &str| raw.chars().all(|c| c.is_alphanumeric() || c.is_whitespace()
        || matches!(c, '.' | '\'' | '’' | '‘' | '&' | '-' | ':'));
    if matches!(console, "arcade" | "fbneo" | "scummvm") || !plain(title) { return None; }
    if file.is_some_and(|file| !plain(file)) { return None; }
    COMMON_NAMES.iter().find(|&&(system, short, _, _)| system == console && short == key)
        .map(|&(_, _, full, _)| format!("{COMMON_PREFIX}{full}"))
}

// A MAME description may contain a release date or set number, but other
// parentheses distinguish different games, e.g. 1942 (PlayChoice-10).
// Keep the full name first. Match a fallback only to an unambiguous title
// or alias, never to a subtitle or a different arcade set.
const ARCADE_DESCRIPTION: char = '\x02';

fn arcade_description_key(raw: &str) -> Option<String> {
    let title = raw.trim_end();
    let title = title.strip_suffix("[!]").unwrap_or(title).trim_end();
    let (main, tag) = title.strip_suffix(')')?.rsplit_once(" (")?;
    let title = name_key(main);
    if title.is_empty() || main.trim_end().ends_with(['+', '＋']) { return None; }
    let lower = tag.trim().to_ascii_lowercase();
    let known = match (title.as_str(), lower.as_str()) {
        ("pac man" | "pacman", "midway") | ("galaga", "namco rev. a" | "namco rev. b") => true,
        _ => {
            let (region, rest) = lower.split_once(' ')?;
            if !matches!(region.trim_end_matches(','), "world" | "japan" | "usa" | "us" | "europe" | "asia") {
                return None;
            }
            if let Some(set) = rest.strip_prefix("set ") {
                set.parse::<u8>().is_ok_and(|n| n > 0) && set.bytes().all(|b| b.is_ascii_digit())
            } else {
                rest.len() == 6 && rest.bytes().all(|b| b.is_ascii_digit())
                    && matches!(rest[2..4].parse::<u8>(), Ok(1..=12))
                    && matches!(rest[4..].parse::<u8>(), Ok(1..=31))
            }
        }
    };
    known.then(|| format!("{ARCADE_DESCRIPTION}{title}"))
}

fn automatic_keys(console: &str, title: &str, file: Option<&str>) -> Vec<String> {
    let mut keys = Vec::new();
    let mut push = |key| {
        if !keys.contains(&key) { keys.push(key); }
    };
    for raw in [Some(title), file].into_iter().flatten() { push(edition_key(console, raw)); }
    for raw in [Some(title), file].into_iter().flatten() { push(fallback_title(console, raw)); }
    // No-Intro separates regional titles with a spaced tilde. Prefer the
    // complete catalogue name, then try the leading regional name.
    for raw in [Some(title), file].into_iter().flatten() {
        if let Some((first, other)) = raw.split_once(" ~ ").or_else(|| raw.split_once(" ～ ")) {
            if first.chars().any(char::is_alphabetic) && other.chars().any(char::is_alphabetic) {
                push(fallback_title(console, first));
            }
        }
    }
    if matches!(console, "arcade" | "fbneo") {
        for raw in [Some(title), file].into_iter().flatten() {
            if let Some(key) = arcade_description_key(raw) { push(key); }
        }
    }
    // A modified game may still carry the original serial. A missing
    // edition in the catalogue must not silently select the base game.
    let mut suffixes = keys.iter().filter(|key| key.ends_with('+'))
        .map(|key| key.len() - key.trim_end_matches('+').len());
    if let Some(count) = suffixes.next() {
        if suffixes.any(|other| other != count) { return Vec::new(); }
        keys.retain(|key| key.ends_with('+'));
    }
    // Stronger evidence from another name or an edition tag always wins.
    if let [key] = keys.as_slice() {
        if let Some(common) = common_key(console, key, title, file) { keys.push(common); }
    }
    keys.retain(|key| !key.is_empty());
    keys
}

type Key = (&'static str, String);

fn catalog_platform(platform: &'static str) -> &'static str {
    if platform == "fbneo" { "arcade" } else { platform }
}

fn front_priority(kind: &str, arcade: bool) -> Option<u8> {
    match kind {
        "Box - Front" => Some(0),
        "Advertisement Flyer - Front" if arcade => Some(1),
        "Box - Front - Reconstructed" if arcade => Some(2),
        "Fanart - Box - Front" if arcade => Some(3),
        _ => None,
    }
}

// Keep a set identifier distinct from ordinary title keys. In particular
// "gtg" is Golden Tee Golf, even when a game has "GTG" as a title alias.
fn set_key(short: &str) -> Option<String> {
    (!short.is_empty() && short.len() <= 64 && short.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .then(|| format!("\0{}", short.to_ascii_lowercase()))
}

#[derive(Default)]
struct ArcadeSets {
    names: HashMap<String, Option<(String, Option<u16>)>>,
    candidates: HashMap<String, Vec<(u64, Option<u16>)>>,
}

impl ArcadeSets {
    fn from_zip(zip: &mut zip::ZipArchive<File>, wanted: &HashSet<Key>, search: bool, cancelled: &AtomicBool) -> Self {
        const MAX_MAME_XML: u64 = 96 * 1024 * 1024;
        zip.by_name("Mame.xml").ok().filter(|input| input.size() <= MAX_MAME_XML)
            .and_then(|input| Self::read(BufReader::new(input.take(MAX_MAME_XML)), wanted, search, cancelled))
            .unwrap_or_default()
    }

    fn read(input: impl BufRead, wanted: &HashSet<Key>, search: bool, cancelled: &AtomicBool) -> Option<Self> {
        let mut reader = Reader::from_reader(input);
        let mut buffer = Vec::new();
        let mut root = false;
        let mut sets = Self::default();
        loop {
            if cancelled.load(Ordering::Acquire) { return None; }
            buffer.clear();
            match reader.read_event_into(&mut buffer).ok()? {
                Event::Start(tag) if !root && tag.name().as_ref() == "LaunchBox" => root = true,
                Event::Start(tag) if root && tag.name().as_ref() == "MameFile" => {
                    // CloneOf describes ROM dependencies. A clone can have its own
                    // title and artwork, so only its own Name is evidence here.
                    let [file, name, year, non_arcade]: [String; 4] = fields(&mut reader, &mut buffer,
                        &["FileName", "Name", "Year", "IsNonArcade"])?.try_into().ok()?;
                    let Some(key) = set_key(&file) else { continue; };
                    if !search && !wanted.contains(&("arcade", key.clone())) { continue; }
                    let title = name_key(&name);
                    let value = (non_arcade.eq_ignore_ascii_case("false") && !title.is_empty()
                        && name.chars().count() <= 180 && !name.chars().any(char::is_control))
                        .then(|| (title, year.parse().ok()));
                    sets.names.entry(key).and_modify(|old| {
                        if old != &value { *old = None; }
                    }).or_insert(value);
                    if sets.names.len() > 100_000 { return None; }
                }
                // LaunchBox also includes ControllerSupport and MameListItem
                // records at the same level. Neither carries game identity.
                Event::Start(tag) if root => {
                    let name = tag.name().as_ref().to_owned();
                    buffer.clear();
                    reader.read_to_end_into(quick_xml::name::QName(&name), &mut buffer).ok()?;
                }
                Event::End(tag) if root && tag.name().as_ref() == "LaunchBox" => break,
                Event::Start(_) | Event::DocType(_) | Event::Eof => return None,
                _ => {}
            }
        }
        sets.index_names();
        Some(sets)
    }

    fn record(&mut self, key: &str, id: u64, year: Option<u16>) -> bool {
        let Some(ids) = self.candidates.get_mut(key) else { return false; };
        if !ids.contains(&(id, year)) { ids.push((id, year)); }
        true
    }

    // Mame.xml gives these machines a generic title that also belongs to an
    // unrelated release. Require the exact set, original year, full title
    // and matching catalog alias. A bare acronym such as GTG is not evidence.
    fn distinct_edition(short: &str, title: &str, year: Option<u16>) -> Option<(&'static str, u64)> {
        Some(match (short, title, year?) {
            ("\0pc_1942", "1942", 1987) => ("1942 playchoice 10", 177628),
            ("\0jpopnics", "jumping pop", 1992) => ("jumping pop nics", 165034),
            ("\0minferno", "inferno", 1978) => ("inferno meadows", 164897),
            ("\0mosaicf2", "mosaic", 1999) => ("mosaic f2 system", 165035),
            ("\0pairsnb", "pairs", 1989) => ("pairs nichibutsu", 164857),
            _ => return None,
        })
    }

    fn index_names(&mut self) {
        for (short, entry) in &self.names {
            let Some((title, year)) = entry else { continue; };
            if let Some((edition, _)) = Self::distinct_edition(short, title, *year) {
                self.candidates.entry(edition.to_owned()).or_default();
                self.candidates.entry(name_key(&short[1..])).or_default();
            } else {
                self.candidates.entry(title.clone()).or_default();
            }
        }
    }

    fn resolve(&self, short: &str, name: &Option<(String, Option<u16>)>) -> Option<u64> {
        let (title, year) = name.as_ref()?;
        if let Some((edition, expected)) = Self::distinct_edition(short, title, *year) {
            for key in [edition, name_key(&short[1..]).as_str()] {
                let [(id, _)] = self.candidates.get(key)?.as_slice() else { return None; };
                if *id != expected { return None; }
            }
            return Some(expected);
        }
        let ids = self.candidates.get(title)?;
        if let [(id, _)] = ids.as_slice() { return Some(*id); }
        // Revisions often postdate the original. Year breaks a tie only.
        let mut same_year = ids.iter().filter(|(_, released)| year.is_some() && year == released);
        let (id, _) = same_year.next()?;
        same_year.next().is_none().then_some(*id)
    }
}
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

fn subtitle_key(platform: &str, title: &str) -> Option<String> {
    let title = title_article_first(title);
    let (start, width) = [":", " - ", " – ", " — "].into_iter()
        .filter_map(|separator| title.find(separator).map(|start| (start, separator.len())))
        .min_by_key(|&(start, _)| start)?;
    let subtitle = edition_key(platform, &title[start + width..]);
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

fn read_catalog_with_sets(
    input: impl BufRead, wanted: &HashSet<Key>, selected: &HashSet<CatalogId>,
    search: Option<&'static str>, cancelled: &AtomicBool, mut sets: ArcadeSets,
) -> Option<CatalogResults> {
    let platforms: HashSet<_> = wanted.iter().map(|(platform, _)| *platform)
        .chain(selected.iter().map(|(platform, _)| *platform))
        .chain(search).map(catalog_platform).collect();
    let search_platform = search.map(catalog_platform);
    if platforms.is_empty() { return Some(CatalogResults::default()); }
    let descriptions: HashMap<_, _> = wanted.iter().filter(|(platform, _)| *platform == "arcade")
        .filter_map(|key| key.1.strip_prefix(ARCADE_DESCRIPTION).map(|name| (name, key))).collect();
    let mut common = HashMap::new();
    if wanted.iter().any(|(_, key)| key.starts_with(COMMON_PREFIX)) {
        for &(system, _, full, id) in COMMON_NAMES {
            let key = (system, format!("{COMMON_PREFIX}{full}"));
            if wanted.contains(&key) { common.insert((system, full.to_owned()), (key, id)); }
        }
    }
    let fields_game = ["DatabaseID", "Platform", "Name", "ReleaseYear", "ReleaseDate", "Developer", "Publisher", "ReleaseType"];
    let fields_game = if common.is_empty() { &fields_game[..7] } else { &fields_game[..] };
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
                    let mut values = fields(&mut reader, &mut buffer, fields_game)?;
                    let release = if common.is_empty() { None } else { values.pop() };
                    let [id, platform, title, year, date, developer, publisher]: [String; 7] = values.try_into().ok()?;
                    let Some(platform) = exact_console(&platform).filter(|platform| platforms.contains(platform)) else { continue; };
                    let Ok(id) = id.parse::<u64>() else { continue; };
                    if title.is_empty() || title.chars().count() > 180 || title.chars().any(char::is_control) { continue; }
                    let key = (platform, edition_key(platform, &title));
                    if let Some((request, expected)) = common.get(&key) {
                        if release.as_deref() == Some("Released") && id == *expected {
                            record_match(&mut titles, request.clone(), id);
                        } else {
                            titles.insert(request.clone(), None);
                        }
                    }
                    let year = year.parse().ok().or_else(|| date.get(..4)?.parse().ok());
                    if platform == "arcade" && !descriptions.is_empty() {
                        if let Some(&request) = descriptions.get(key.1.as_str()) { record_match(&mut titles, request.clone(), id); }
                    }
                    let candidate = platform == "arcade" && sets.record(&key.1, id, year);
                    if selected.contains(&(platform, id)) || (platform == "arcade" && selected.contains(&("fbneo", id)))
                        || (candidate && search_platform != Some("arcade")) {
                        selected_ids.insert(id);
                    }
                    record_apostrophe_variant(&mut spelling, wanted, &key, id);
                    if wanted.contains(&key) { record_title(&mut titles, key, id); }
                    // A ROM title may use just the game's subtitle (Skyrim). Require the
                    // whole subtitle so a sequel, expansion or edition cannot win on a fragment.
                    if !wanted.is_empty() {
                        if let Some(key) = subtitle_key(platform, &title).map(|name| (platform, name)).filter(|key| wanted.contains(key)) {
                            record_match(&mut subtitles, key, id);
                        }
                    }
                    let metadata = ReviewMetadata { title, database_id: id, year,
                        developer: (!developer.is_empty()).then_some(developer),
                        publisher: (!publisher.is_empty()).then_some(publisher),
                        covers: Vec::new(), arcade_cover_kind: None, square_covers: Vec::new(), cover_regions: Vec::new(), cover_priorities: Vec::new(),
                        backgrounds: Vec::new(), logos: Vec::new(), logo_priorities: Vec::new(), regional_titles: Vec::new(), catalog_name: None };
                    if games.insert(id, (platform, metadata)).is_some() { return None; }
                }
                "GameAlternateName" if image_ids.is_none() => {
                    let [id, title, region]: [String; 3] = fields(&mut reader, &mut buffer, &["DatabaseID", "AlternateName", "Region"])?.try_into().ok()?;
                    let Ok(id) = id.parse::<u64>() else { continue; };
                    // A name the catalog gives one market, kept with it for the dumps of that market.
                    if let Some((_, game)) = games.get_mut(&id).filter(|_| !region.trim().is_empty() && latin(&title)) {
                        if game.regional_titles.len() < 12 { game.regional_titles.push((region.trim().to_owned(), title.trim().to_owned())); }
                    }
                    let Some((platform, game)) = games.get(&id) else { continue; };
                    let key = (*platform, edition_key(platform, &title));
                    if let Some((request, expected)) = common.get(&key) {
                        if id != *expected { titles.insert(request.clone(), None); }
                    }
                    if *platform == "arcade" && !descriptions.is_empty() {
                        if let Some(&request) = descriptions.get(key.1.as_str()) { record_match(&mut titles, request.clone(), id); }
                    }
                    if *platform == "arcade" && sets.record(&key.1, id, game.year) && search_platform != Some("arcade") {
                        selected_ids.insert(id);
                    }
                    if search_platform == Some(*platform) && !key.1.is_empty() {
                        let alternatives = search_aliases.entry(id).or_default();
                        let alias = key.1.trim_end_matches('+');
                        if alternatives.len() < 24 && !alternatives.iter().any(|name| name == alias) {
                            alternatives.push(alias.to_owned());
                        }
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
                    let front = front_priority(&kind, *platform == "arcade");
                    let limit = if relevant.contains(&id) { 24 }
                    else if Some(*platform) == search_platform && front.is_some() { 4 }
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
                    if let Some(priority) = front {
                        let index = game.cover_priorities.partition_point(|rank| *rank <= priority);
                        if index >= limit { continue; }
                        let Some(url) = art_url(&name).filter(|url| !game.covers.contains(url)) else { continue; };
                        game.covers.insert(index, url);
                        game.cover_regions.insert(index, region);
                        game.cover_priorities.insert(index, priority);
                        game.covers.truncate(limit);
                        game.cover_regions.truncate(limit);
                        game.cover_priorities.truncate(limit);
                    } else if kind == "Fanart - Background" && game.backgrounds.len() < limit {
                        if let Some(url) = art_url(&name).filter(|url| !game.backgrounds.contains(url)) { game.backgrounds.push(url); }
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
        (*found_platform == catalog_platform(platform)).then(|| ((platform, id), metadata.clone()))
    }).collect();
    let mut ambiguous = HashSet::new();
    let mut matches: HashMap<_, _> = title_matches(&titles, &aliases, &spelling, &subtitles).filter_map(|(key, id)| {
        let Some(id) = id else { ambiguous.insert(key.clone()); return None; };
        let (_, metadata) = games.get(id)?;
        Some((key.clone(), metadata.clone()))
    }).collect();
    for (short, name) in &sets.names {
        let key = ("arcade", short.clone());
        let Some(id) = sets.resolve(short, name) else {
            if wanted.contains(&key) { ambiguous.insert(key); }
            continue;
        };
        if search_platform == Some("arcade") {
            search_aliases.entry(id).or_default().push(name_key(&short[1..]));
        }
        if wanted.contains(&key) {
            matches.insert(key, games.get(&id)?.1.clone());
        }
    }
    let search = search.map(|platform| SearchIndex {
        platform,
        entries: games.into_iter().filter_map(|(id, (console, metadata))| {
            (console == catalog_platform(platform)).then(|| IndexedGame {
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
    let arcade_search = search.map(catalog_platform) == Some("arcade");
    let sets = if arcade_search || wanted.iter().any(|(platform, key)| *platform == "arcade" && key.starts_with('\0')) {
        ArcadeSets::from_zip(&mut zip, wanted, arcade_search, cancelled)
    } else { ArcadeSets::default() };
    let input = zip.by_name("Metadata.xml").ok()?;
    if input.size() > MAX_XML { return None; }
    read_catalog_with_sets(BufReader::new(input), wanted, selected, search, cancelled, sets)
}

pub(crate) fn exact_ids(
    path: &Path, selected: &HashSet<CatalogId>, cancelled: &AtomicBool,
) -> Option<HashMap<CatalogId, ReviewMetadata>> {
    Some(catalog(path, &HashSet::new(), selected, None, cancelled)?.identified)
}

// ScummVM appends optional variant, demo, medium, platform and language
// markers in order. Never shorten a qualified engine ID or a user's alias.
fn scummvm_target_game(target: &str) -> &str {
    let Some((game, rest)) = target.split_once('-') else { return target; };
    if game.is_empty() || game.contains(':') { return target; }
    let mut previous = 0;
    for part in rest.split('-') {
        let rank = match part {
            "ega" | "vga" if matches!(game, "monkey" | "loom" | "indy3") => 1,
            "v1" | "v2" if matches!(game, "maniac" | "zak") => 1,
            "demo" => 2,
            "cd" | "dvd" => 3,
            "2gs" | "apple2" | "3do" | "acorn" | "amiga" | "atari8" | "st" | "c64" | "cpc" |
            "pc98" | "wii" | "fm" | "linux" | "mac" | "pce" | "nes" | "sega" | "win" |
            "psx" | "ps2" | "cdi" | "ios" | "android" | "md" | "saturn" => 4,
            "ar" | "bg" | "ca" | "zh" | "cn" | "tw" | "hr" | "cs" | "da" | "nl" | "gb" |
            "us" | "et" | "fi" | "be" | "fr" | "de" | "el" | "he" | "hu" | "it" | "ja" |
            "ko" | "lt" | "lv" | "nb" | "fa" | "pl" | "br" | "pt" | "ru" | "sr" | "sk" |
            "es" | "eu" | "sv" | "th" | "tr" | "uk" | "jp" | "kr" | "cz" | "gr" | "hb" |
            "nz" | "se" => 5,
            _ => return target,
        };
        if rank <= previous { return target; }
        previous = rank;
    }
    game
}

// Libretro hooks can also refer to arbitrary user-defined targets. Only accept
// exact IDs and a reviewed set of short forms. In particular, "atlantis" alone
// can designate either scumm:atlantis or cryomni3d:atlantis.
fn scummvm_title(hook: &str) -> Option<&'static str> {
    let id = hook.trim().to_ascii_lowercase();
    let id = scummvm_target_game(&id);
    let full: &str = match id {
        "sky" => "sky:sky",
        "sword1" => "sword1:sword1",
        "sword2" => "sword2:sword2",
        "simon1" => "agos:simon1",
        "simon2" => "agos:simon2",
        "comi" | "dig" | "ft" | "indy3" | "loom" | "maniac" | "monkey" | "monkey2" |
        "samnmax" | "tentacle" | "zak" => &format!("scumm:{id}"),
        "queen" => "queen:queen",
        "monkey4" => "grim:monkey4",
        qualified if qualified.contains(':') => qualified,
        _ => return None,
    };
    let mut titles = include_str!("scummvm-titles.tsv").lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(candidate, _)| *candidate == full);
    let (_, title) = titles.next()?;
    titles.next().is_none().then_some(title)
}

fn scummvm_hook_text(text: &str, stem: &str) -> Option<&'static str> {
    if text.len() > 400 { return None; }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.lines().count() > 1 { return None; }
    // Batocera also supports empty files named after the target.
    scummvm_title(if text.trim().is_empty() { stem } else { text })
}

fn scummvm_hook(path: &Path) -> Option<&'static str> {
    use crate::emulators::rom_discovery::{network_rom_path, plain_path};
    if !path.is_absolute() || !path.extension()?.eq_ignore_ascii_case("scummvm")
        || network_rom_path(path) || !path.ancestors().all(plain_path) || !path.is_file() {
        return None;
    }
    let mut text = String::new();
    File::open(path).ok()?.take(401).read_to_string(&mut text).ok()?;
    scummvm_hook_text(&text, path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default())
}

/// The record a game is shown with. One the player picked for this console is never swapped for
/// an automatic match by name, not even when the catalog cannot return it this time: the game
/// then keeps what it already has instead of taking another game's title and pictures.
fn chosen_or_automatic<'a>(catalog: &'a CatalogResults, association: Option<&CatalogId>, console: &'static str,
    keys: Vec<String>) -> Option<&'a ReviewMetadata> {
    match association.filter(|(platform, _)| *platform == console) {
        Some(id) => catalog.identified.get(id),
        None => automatic_match(catalog, console, keys),
    }
}

fn automatic_match<'a>(catalog: &'a CatalogResults, console: &'static str, keys: Vec<String>) -> Option<&'a ReviewMetadata> {
    for title in keys {
        let key = (catalog_platform(console), title);
        if catalog.ambiguous.contains(&key) { return None; }
        if let Some(game) = catalog.matches.get(&key) { return Some(game); }
    }
    None
}

pub(crate) fn enrich(
    path: &Path, games: &mut [RomCandidate], assignments: &RomAssignments, associations: &RomAssociations,
    cancelled: &AtomicBool, offline: bool,
) -> Option<()> {
    let mut hooks = HashMap::new();
    let mut key_for = |game: &RomCandidate| {
        let path = crate::emulators::emulation_path_key(game.path());
        let console = game.reviewed_platform(assignments.get(&path).map(String::as_str))?;
        // The title the game's code gave comes first. Request 154: where it finds nothing, the name of the
        // file is tried too (the code says «Beowulf», the file and the catalog «Beowulf - The Game»): the
        // catalog still has to hold exactly one game with that name on that console.
        let mut keys = automatic_keys(console, game.catalog_title(), game.file_title());
        if console == "scummvm" {
            // Read once across the two passes. Keep named files and explicit
            // associations ahead of fallback metadata inferred from a hook.
            let title = hooks.entry(path.clone()).or_insert_with(|| scummvm_hook(Path::new(game.path())));
            if let Some(title) = title {
                let key = name_key(title);
                if !keys.contains(&key) { keys.push(key); }
            }
        }
        if catalog_platform(console) == "arcade" {
            let file = Path::new(game.path());
            if file.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip") || ext.eq_ignore_ascii_case("7z")) {
                if let Some(short) = file.file_stem().and_then(|stem| stem.to_str()).and_then(set_key) { keys.insert(0, short); }
            }
        }
        Some((path, console, keys))
    };
    let mut wanted = HashSet::new();
    let mut selected = HashSet::new();
    for game in games.iter() {
        let Some((path, console, keys)) = key_for(game) else { continue; };
        wanted.extend(keys.into_iter().map(|title| (catalog_platform(console), title)));
        if let Some(&id) = associations.get(&path).filter(|(platform, _)| *platform == console) {
            selected.insert(id);
        }
    }
    let results = catalog(path, &wanted, &selected, None, cancelled)?;
    for game in games {
        let Some((path, console, keys)) = key_for(game) else { continue; };
        let picked = associations.get(&path).is_some_and(|(platform, _)| *platform == console);
        let details = chosen_or_automatic(&results, associations.get(&path), console, keys);
        if let Some(details) = details {
            let mut details = details.clone();
            if let Some(region) = game.region() {
                details.prefer_region(region);
                // A record the player picked keeps the title it was picked with.
                if !picked { details.prefer_regional_title(region, &[game.catalog_title(), game.file_title().unwrap_or_default()]); }
            }
            if offline {
                details.retain_covers(|_| false);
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

// Refresh the existing disk cache in place when bringing in arcade aliases and art.
const PICKER_MAGIC: &[u8; 8] = b"ASTERLB4";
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
    let mut sets = ArcadeSets::from_zip(&mut zip, &HashSet::new(), true, &AtomicBool::new(false));
    let mut alternate_fronts = HashMap::<usize, Vec<(u8, String)>>::new();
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
                    if titles.platforms[platform_id as usize] == "Arcade" { sets.record(&name, id, year); }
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
                    if titles.platforms[item.platform as usize] == "Arcade" { sets.record(&title, id, item.year); }
                    if !title.is_empty() && item.aliases.len() < 24 && item.name != title && !item.aliases.contains(&title) {
                        item.aliases.push(title);
                    }
                }
                "GameImage" => {
                    let [id, name, kind]: [String; 3] = fields(&mut reader, &mut buffer, &["DatabaseID", "FileName", "Type"])?.try_into().ok()?;
                    let Ok(id) = id.parse() else { continue };
                    let Some(&at) = games.get(&id) else { continue };
                    if !safe_image_file(&name) { continue; }
                    let item = &mut titles.entries[at];
                    let kind = match kind.as_str() {
                        "Box - Front" => 0, "Fanart - Background" => 1, "Clear Logo" => 2,
                        label if label.starts_with("Screenshot - ") => 3,
                        label if titles.platforms[item.platform as usize] == "Arcade" => {
                            if let Some(priority) = front_priority(label, true) {
                                let fronts = alternate_fronts.entry(at).or_default();
                                let pos = fronts.partition_point(|(rank, _)| *rank <= priority);
                                if pos < 24 {
                                    fronts.insert(pos, (priority, name));
                                    fronts.truncate(24);
                                }
                            }
                            continue;
                        }
                        _ => continue,
                    };
                    write_picker_media(&mut output, &mut offset, item, kind, name)?;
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
    for (short, name) in &sets.names {
        let Some(&at) = sets.resolve(short, name).and_then(|id| games.get(&id)) else { continue; };
        let item = &mut titles.entries[at];
        let key = name_key(&short[1..]);
        if item.name != key && !item.aliases.contains(&key) { item.aliases.push(key); }
    }
    for (at, fronts) in alternate_fronts {
        for (_, name) in fronts {
            write_picker_media(&mut output, &mut offset, &mut titles.entries[at], 0, name)?;
        }
    }
    titles.entries.sort_unstable_by_key(|item| item.id);
    serde_json::to_writer(&mut output, &titles).ok()?;
    output.write_all(&offset.to_le_bytes()).ok()?;
    output.flush().ok()?;
    output.get_ref().sync_all().ok()?;
    let total = output.get_ref().metadata().ok()?.len();
    if total > PICKER_MAX_FILE || total.saturating_sub(offset + 8) > PICKER_MAX_TABLE { return None; }
    Some(())
}

fn write_picker_media(output: &mut impl Write, offset: &mut u64, item: &mut PickerTitle, kind: u8, name: String) -> Option<()> {
    output.write_all(&item.last_media.to_le_bytes()).ok()?;
    output.write_all(&[kind, name.len() as u8]).ok()?;
    output.write_all(name.as_bytes()).ok()?;
    item.last_media = *offset;
    *offset += 10 + name.len() as u64;
    if kind == 0 && item.cover.is_none() { item.cover = Some(name); }
    (*offset <= PICKER_MAX_FILE.saturating_sub(PICKER_MAX_TABLE)).then_some(())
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
    let isolated = crate::isolated_data_dir().is_some();
    // The catalogue already on disk answers at once, however old; a newer one is fetched behind
    // the search (about 110 MB: on a slow line it used to hold the picker until it was all down).
    // Only a PC that has no catalogue yet waits for the download.
    let path = match catalog_archive(&dir, &cancelled, true).await {
        Some(path) => { if !isolated { refresh_catalog_later(dir); } path }
        None => catalog_archive(&dir, &cancelled, isolated).await.ok_or("The emulation catalog is unavailable")?,
    };
    tauri::async_runtime::spawn_blocking(move || {
        search_index(&path, platform, &cancelled).map(|index| index.find(&query))
            .ok_or_else(|| "The emulation catalog could not be read".to_owned())
    }).await.map_err(|_| "The emulation catalog could not be read".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_catalog(input: impl BufRead, wanted: &HashSet<Key>, selected: &HashSet<CatalogId>,
        search: Option<&'static str>, cancelled: &AtomicBool) -> Option<CatalogResults> {
        read_catalog_with_sets(input, wanted, selected, search, cancelled, ArcadeSets::default())
    }

    #[test]
    fn a_picked_record_is_never_replaced_by_a_name_match() {
        let record = |title: &str, id| ReviewMetadata { title: title.into(), database_id: id, year: None, developer: None,
            publisher: None, covers: Vec::new(), arcade_cover_kind: None, square_covers: Vec::new(), cover_regions: Vec::new(),
            cover_priorities: Vec::new(), backgrounds: Vec::new(), logos: Vec::new(), logo_priorities: Vec::new(), regional_titles: Vec::new(), catalog_name: None };
        let mut results = CatalogResults::default();
        results.matches.insert(("snes", "final fantasy iii".into()), record("Final Fantasy III", 10));
        let keys = || vec!["final fantasy iii".to_owned()];
        // The picked record is missing from this catalog: nothing, rather than the record found by name.
        assert!(chosen_or_automatic(&results, Some(&("snes", 20)), "snes", keys()).is_none());
        results.identified.insert(("snes", 20), record("Final Fantasy VI", 20));
        assert_eq!(chosen_or_automatic(&results, Some(&("snes", 20)), "snes", keys()).unwrap().database_id, 20);
        // A pick made for another console does not hold here, and no pick leaves the name match.
        assert_eq!(chosen_or_automatic(&results, Some(&("gba", 20)), "snes", keys()).unwrap().database_id, 10);
        assert_eq!(chosen_or_automatic(&results, None, "snes", keys()).unwrap().database_id, 10);
    }

    #[test]
    fn arcade_specific_sets_require_their_own_title_and_alias() {
        let mut sets = ArcadeSets::default();
        for (short, title, year) in [("pc_1942", "1942", 1987), ("1942", "1942", 1984),
            ("gtg", "golden tee golf", 1990), ("minferno", "inferno", 1978)] {
            sets.names.insert(set_key(short).unwrap(), Some((title.to_owned(), Some(year))));
        }
        sets.index_names();
        let id = |sets: &ArcadeSets, alias| {
            let key = set_key(alias).unwrap();
            sets.resolve(&key, &sets.names[&key])
        };
        sets.record("1942", 202, Some(1984));
        sets.record("golden tee golf", 999, Some(1990));
        sets.record("gtg", 36925, Some(1983));
        assert_eq!(id(&sets, "gtg"), Some(999));
        assert_eq!(id(&sets, "1942"), Some(202));
        assert_eq!(id(&sets, "pc_1942"), None);
        sets.record("1942 playchoice 10", 177628, Some(1986));
        assert_eq!(id(&sets, "pc_1942"), None);
        sets.record("pc 1942", 177628, Some(1986));
        assert_eq!(id(&sets, "pc_1942"), Some(177628));
        sets.record("pc 1942", 202, Some(1984));
        assert_eq!(id(&sets, "pc_1942"), None);
        sets.record("inferno meadows", 164897, Some(1978));
        sets.record("minferno", 164897, Some(1978));
        sets.record("inferno meadows", 42, Some(1978));
        assert_eq!(id(&sets, "minferno"), None);
    }

    #[test]
    fn arcade_release_descriptions_do_not_discard_editions() {
        for (raw, expected) in [
            ("Street Fighter II - The World Warrior (World 910522)", "street fighter ii the world warrior"),
            ("Pac-Man (Midway)", "pac man"),
            ("Puck Man (Japan set 1)", "puck man"),
            ("Puck Man (Japan, set 1)", "puck man"),
            ("Galaga (Namco rev. B) [!]", "galaga"),
            ("1942 (PlayChoice-10) (World 910522)", "1942 playchoice 10"),
        ] {
            for platform in ["arcade", "fbneo"] {
                let keys = automatic_keys(platform, raw, None);
                assert_eq!(keys.first(), Some(&name_key(raw)));
                assert_eq!(keys.last(), Some(&format!("{ARCADE_DESCRIPTION}{expected}")));
            }
            assert!(automatic_keys("snes", raw, None).iter().all(|key| !key.starts_with(ARCADE_DESCRIPTION)));
        }
        for raw in ["1942 (PlayChoice-10)", "Attack (Exidy)", "Pac-Man (Midway, speedup hack)",
            "Galaga (bootleg)", "Galaga (World 900035)", "Galaga (Japan set 0)", "Rally (Midway)",
            "Galaga (Namco rev. B) [hack]", "Metal Slug+ (US 910522)", "sf2ua", "(Unknown)"] {
            assert!(arcade_description_key(raw).is_none(), "{raw}");
        }
    }

    #[test]
    fn arcade_release_descriptions_require_agreement_across_aliases() {
        let xml = b"<LaunchBox>\
            <Game><DatabaseID>1</DatabaseID><Platform>Arcade</Platform><Name>Galaga</Name></Game>\
            <Game><DatabaseID>2</DatabaseID><Platform>Arcade</Platform><Name>Pac-Man</Name></Game>\
            <Game><DatabaseID>3</DatabaseID><Platform>Arcade</Platform><Name>1942</Name></Game>\
            <Game><DatabaseID>4</DatabaseID><Platform>Arcade</Platform><Name>1942 (PlayChoice-10)</Name></Game>\
            <GameAlternateName><DatabaseID>2</DatabaseID><AlternateName>Galaga</AlternateName></GameAlternateName>\
            <GameAlternateName><DatabaseID>2</DatabaseID><AlternateName>Puck Man</AlternateName></GameAlternateName>\
            </LaunchBox>";
        let cases = [("Galaga (Namco rev. B)", None), ("Galaga", Some(1)),
            ("Puck Man (Japan, set 1)", Some(2)), ("1942 (PlayChoice-10) (World 910522)", Some(4))];
        let wanted = cases.iter().flat_map(|(name, _)| automatic_keys("arcade", name, None))
            .map(|key| ("arcade", key)).collect();
        let results = read_catalog(&xml[..], &wanted, &HashSet::new(), None, &AtomicBool::new(false)).unwrap();
        for (name, id) in cases {
            for platform in ["arcade", "fbneo"] {
                assert_eq!(automatic_match(&results, platform, automatic_keys(platform, name, None))
                    .map(|game| game.database_id), id, "{name}");
            }
        }
    }

    #[test]
    fn scummvm_generated_targets_and_empty_hooks_respect_game_identity() {
        for (target, qualified) in [("monkey-vga", "scumm:monkey"), ("monkey2-amiga-de", "scumm:monkey2"),
            ("tentacle-demo", "scumm:tentacle"), ("sky-cd", "sky:sky"), ("queen-cd-fr", "queen:queen"),
            ("zak-fm", "scumm:zak"), ("monkey4", "grim:monkey4")] {
            assert!(scummvm_title(qualified).is_some());
            assert_eq!(scummvm_title(target), scummvm_title(qualified), "{target}");
            assert_eq!(scummvm_hook_text("", target), scummvm_title(qualified));
        }
        assert_eq!(scummvm_hook_text("\r\n", "sky"), scummvm_title("sky"));
        assert_eq!(scummvm_hook_text("\u{feff}sky:sky\r\n", "monkey"), scummvm_title("sky"));
        for bad in ["monkey-1", "atlantis-cd", "monkey-custom", "unknown-cd", "-cd", "scumm:monkey-cd",
            "sky-cd-cd", "queen-de-cd", "monkey-amiga-mac", "monkey2-de-it", "sky-ega",
            "sky-remastered", "sky-addon", "queen-cd-1", "tentacle--fr"] {
            assert_eq!(scummvm_title(bad), None, "{bad}");
        }
        assert_eq!(scummvm_hook_text(&" ".repeat(401), "sky"), None);
        assert_eq!(scummvm_hook_text("monkey\nsky", "sky"), None);
        assert_eq!(scummvm_hook_text("unknown", "sky"), None);
    }

    #[test]
    fn scummvm_shortcuts_use_only_reviewed_unambiguous_names() {
        let rows = include_str!("scummvm-titles.tsv").lines().filter_map(|line| line.split_once('\t'));
        let (mut ids, mut names) = (HashSet::new(), HashSet::new());
        for (id, name) in rows {
            assert!(ids.insert(id) && names.insert(name_key(name)), "{id}");
            assert_eq!(scummvm_title(id), Some(name));
        }
        assert_eq!(ids.len(), 282);
        assert_eq!(scummvm_title("sky:sky\r\n"), Some("Beneath a Steel Sky"));
        assert_eq!(scummvm_title("sky"), Some("Beneath a Steel Sky"));
        assert_eq!(scummvm_title(" MONKEY2 "), Some("Monkey Island 2: LeChuck's Revenge"));
        assert_eq!(scummvm_title("scumm:atlantis"), Some("Indiana Jones and the Fate of Atlantis"));
        for bad in ["atlantis", "driller", "carnival", "monkey-1", "sky:sky\nunknown", "unknown:sky", "--path=sky"] {
            assert_eq!(scummvm_title(bad), None, "{bad}");
        }
    }

    #[test]
    fn scummvm_hooks_remain_in_their_own_launchbox_platform() {
        let xml = r#"<LaunchBox>
            <Game><DatabaseID>10071</DatabaseID><Platform>MS-DOS</Platform><Name>Beneath a Steel Sky</Name></Game>
            <Game><DatabaseID>142976</DatabaseID><Platform>ScummVM</Platform><Name>Beneath a Steel Sky</Name></Game>
            </LaunchBox>"#;
        let key = name_key(scummvm_title("sky:sky").unwrap());
        let wanted = [("scummvm", key.clone())].into_iter().collect();
        let results = read_catalog(xml.as_bytes(), &wanted, &HashSet::new(), None, &AtomicBool::new(false)).unwrap();
        assert_eq!(automatic_match(&results, "scummvm", vec![key.clone()]).unwrap().database_id, 142976);
        assert!(automatic_match(&results, "dos", vec![key]).is_none());
    }

    #[test]
    fn arcade_set_identifiers_respect_aliases_years_and_clone_titles() {
        let cancelled = AtomicBool::new(false);
        let mut xml = String::from("<LaunchBox>");
        for (short, title, year, skip) in [
            ("gtg", "Golden Tee Golf", 1989, false), ("assaultp", "Assault Plus", 1988, false),
            ("cobracom", "Cobra-Command", 1988, false), ("cobram3", "Cobra Command", 1984, false),
            ("bldyroar", "Bloody Roar", 1997, false), ("unknown", "Unlisted", 2024, false),
            ("conflict", "Assault", 1988, false), ("CONFLICT", "Assault Plus", 1988, false),
            ("device", "Assault", 1988, true),
        ] {
            xml.push_str(&format!("<MameFile><FileName>{short}</FileName><Name>{title}</Name><Year>{year}</Year>\
                <CloneOf>assault</CloneOf><IsNonArcade>{skip}</IsNonArcade></MameFile>"));
        }
        xml.push_str("<ControllerSupport><Name>Joystick</Name></ControllerSupport>\
            <MameListItem><FileName>gridlee</FileName></MameListItem></LaunchBox>");
        let mut wanted = HashSet::new();
        let mut metadata = String::from("<LaunchBox>");
        for (id, name, year) in [
            (1, "Goal to Go", 1983), (2, "Golden Tee Golf", 1989), (3, "Assault", 1988),
            (4, "Assault Plus", 1988), (5, "Cobra-Command", 1988), (6, "Cobra Command", 1984),
            (7, "Bloody Roar: Hyper Beast Duo", 1997), (8, "Beastorizer", 1997),
        ] {
            metadata.push_str(&format!("<Game><DatabaseID>{id}</DatabaseID><Platform>Arcade</Platform>\
                <Name>{name}</Name><ReleaseYear>{year}</ReleaseYear></Game>"));
        }
        for (id, alias) in [(1, "GTG"), (7, "Bloody Roar"), (8, "Bloody Roar")] {
            metadata.push_str(&format!("<GameAlternateName><DatabaseID>{id}</DatabaseID>\
                <AlternateName>{alias}</AlternateName></GameAlternateName>"));
        }
        metadata.push_str("</LaunchBox>");
        let keys = |short: &str| vec![set_key(short).unwrap(), name_key(short), name_key("Assault")];
        let cases = [("GTG", Some(2)), ("assaultp", Some(4)), ("cobracom", Some(5)), ("cobram3", Some(6)),
            ("bldyroar", None), ("unknown", None), ("conflict", None), ("device", None)];
        for (short, _) in cases {
            wanted.extend(keys(short).into_iter().map(|name| ("arcade", name)));
        }
        let sets = ArcadeSets::read(xml.as_bytes(), &wanted, false, &cancelled).unwrap();
        let results = read_catalog_with_sets(metadata.as_bytes(), &wanted, &HashSet::new(), None, &cancelled, sets).unwrap();
        for (short, expected) in cases {
            for platform in ["arcade", "fbneo"] {
                assert_eq!(automatic_match(&results, platform, keys(short)).map(|game| game.database_id), expected, "{short}");
            }
        }
        assert!(set_key("sf2ua (USA)").is_none());
        assert!(ArcadeSets::read(xml.as_bytes(), &wanted, false, &AtomicBool::new(true)).is_none());
        assert!(ArcadeSets::read(b"<!DOCTYPE x><LaunchBox/>".as_slice(), &wanted, false, &cancelled).is_none());
    }

    #[test]
    fn arcade_fronts_keep_original_art_first_in_scan_search_and_picker() {
        let root = std::env::temp_dir().join(format!("aster-arcade-art-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let archive = root.join("catalog.zip");
        let index = root.join("picker.index");
        let mut zip = zip::ZipWriter::new(File::create_new(&archive).unwrap());
        let mame = "<LaunchBox><MameFile><Name>Gridlee</Name><FileName>grid</FileName>\
            <IsNonArcade>false</IsNonArcade></MameFile><MameListItem><Name>Gridlee</Name></MameListItem></LaunchBox>";
        let mut xml = String::from("<LaunchBox>\
            <Game><DatabaseID>1</DatabaseID><Name>Gridlee</Name><Platform>Arcade</Platform></Game>\
            <Game><DatabaseID>2</DatabaseID><Name>Gridlee</Name><Platform>Sony Playstation</Platform></Game>\
            <GameAlternateName><DatabaseID>1</DatabaseID><AlternateName>Grid Test</AlternateName></GameAlternateName>");
        for id in [1, 2] {
            for (kind, file, region) in [
                ("Fanart - Box - Front", "fan.jpg", "Japan"), ("Box - 3D", "3d.png", ""),
                ("Box - Front - Reconstructed", "reconstructed.jpg", "Japan"), ("Arcade - Cabinet", "cab.jpg", ""),
                ("Advertisement Flyer - Front", "flyer.jpg", "Japan"), ("Box - Front", "../unsafe.jpg", ""),
                ("Box - Front", "box.jpg", "Europe"), ("Advertisement Flyer - Back", "back.jpg", ""),
            ] {
                xml.push_str(&format!("<GameImage><DatabaseID>{id}</DatabaseID><Type>{kind}</Type>\
                    <FileName>{file}</FileName><Region>{region}</Region></GameImage>"));
            }
        }
        xml.push_str("</LaunchBox>");
        for (name, body) in [("Mame.xml", mame), ("Metadata.xml", xml.as_str())] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        drop(zip.finish().unwrap());
        let cancelled = AtomicBool::new(false);
        let wanted = HashSet::from([("arcade", set_key("grid").unwrap())]);
        let mut results = catalog(&archive, &wanted, &HashSet::new(), None, &cancelled).unwrap();
        let game = results.matches.get_mut(&("arcade", set_key("grid").unwrap())).unwrap();
        game.prefer_region("Japan");
        let covers = ["box.jpg", "flyer.jpg", "reconstructed.jpg", "fan.jpg"].map(|name| art_url(name).unwrap());
        assert_eq!(game.covers, covers);
        for (index, kind) in ["box", "flyer", "reconstruction", "fanart"].into_iter().enumerate() {
            for platform in ["arcade", "fbneo"] {
                let mut prepared = game.clone();
                prepared.set_prepared_cover(platform, Some((index, "cached.jpg".into())));
                assert_eq!(prepared.covers, ["cached.jpg"]);
                assert_eq!(prepared.cover_region(0), game.cover_region(index));
                assert_eq!(serde_json::to_value(&prepared).unwrap()["arcadeCoverKind"], kind);
                prepared.retain_covers(|_| false);
                assert!(serde_json::to_value(&prepared).unwrap().get("arcadeCoverKind").is_none());
            }
        }
        for platform in ["ps1", "arcade"] {
            let mut unknown = game.clone();
            if platform == "arcade" { unknown.cover_priorities.clear(); }
            unknown.prefer_region("USA");
            unknown.set_prepared_cover(platform, Some((0, "chosen.jpg".into())));
            assert!(unknown.arcade_cover_kind.is_none());
        }
        let mut filtered = game.clone();
        filtered.retain_covers(|source| source != covers[0].as_str());
        filtered.set_prepared_cover("fbneo", Some((0, "cached.jpg".into())));
        assert_eq!(filtered.arcade_cover_kind, Some("flyer"));
        filtered.set_prepared_cover("fbneo", None);
        assert!(filtered.covers.is_empty() && filtered.arcade_cover_kind.is_none());
        let selected = HashSet::from([("fbneo", 1), ("arcade", 1), ("ps1", 2), ("ps1", 1)]);
        let exact = exact_ids(&archive, &selected, &cancelled).unwrap();
        assert_eq!(exact[&("fbneo", 1)].covers, covers);
        assert_eq!(exact[&("arcade", 1)].covers, covers);
        assert_eq!(exact[&("ps1", 2)].covers, [art_url("box.jpg").unwrap()]);
        assert!(!exact.contains_key(&("ps1", 1)));
        let results = catalog(&archive, &HashSet::new(), &HashSet::new(), Some("fbneo"), &cancelled).unwrap();
        let hits = results.search.unwrap().find("grid");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].platform, "fbneo");
        assert_eq!(hits[0].covers, covers);
        let stamp = picker_archive_stamp(&archive).unwrap();
        build_picker_catalog(&index, &archive, &stamp).unwrap();
        let picker = read_picker_index(&index, &stamp).unwrap();
        assert_eq!(picker.game(1).unwrap().media["cover"], covers);
        assert_eq!(picker.game(2).unwrap().media["cover"], [art_url("box.jpg").unwrap()]);
        assert_eq!(picker.find("grid")[0].id, 1);
        drop(picker);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "reads a local LaunchBox snapshot supplied via ASTER_QA_LAUNCHBOX_ZIP"]
    fn arcade_launchbox_snapshot_resolves_real_mame_and_fbneo_sets() {
        let path = PathBuf::from(std::env::var_os("ASTER_QA_LAUNCHBOX_ZIP").expect("Provide the QA LaunchBox ZIP"));
        let cases = [("mslug", 442210), ("sf2ua", 5548), ("gridlee", 25593),
            ("pacman", 26634), ("dkong", 7862), ("1942", 202)];
        let wanted = cases.iter().map(|(short, _)| ("arcade", set_key(short).unwrap())).collect();
        let results = catalog(&path, &wanted, &HashSet::new(), None, &AtomicBool::new(false)).unwrap();
        for (short, id) in cases {
            for platform in ["arcade", "fbneo"] {
                let game = automatic_match(&results, platform, vec![set_key(short).unwrap()])
                    .unwrap_or_else(|| panic!("Missing {short} on {platform}"));
                assert_eq!(game.database_id, id, "{short}");
                assert!(!game.covers.is_empty(), "{short}");
                if short == "gridlee" && game.covers[0].ends_with("/e867424f-43a2-495d-998c-984746ac860f.jpg") {
                    let mut prepared = game.clone();
                    prepared.set_prepared_cover(platform, Some((0, "validated.jpg".into())));
                    assert_eq!(prepared.arcade_cover_kind, Some("fanart"));
                }
                assert!(game.covers.iter().all(|url| url.starts_with(IMAGE_ROOT)));
                assert!(game.cover_priorities.windows(2).all(|pair| pair[0] <= pair[1]));
                eprintln!("{platform}/{short}: {} covers, first rank {}", game.covers.len(), game.cover_priorities[0]);
            }
        }
    }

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
    fn regional_alias_is_a_last_resort() {
        let title = "Mega Man ~ Rockman";
        let keys = automatic_keys("nes", title, None);
        assert_eq!(keys.first(), Some(&name_key(title)));
        assert_eq!(keys.last(), Some(&name_key("Mega Man")));
        assert!(!automatic_keys("nes", "Mega Man - The Wily Wars", None).contains(&name_key("Mega Man")));
    }

    #[test]
    fn edition_markers_survive_titles_aliases_and_serial_fallbacks() {
        let xml = br#"<LaunchBox>
            <Game><DatabaseID>1</DatabaseID><Platform>Nintendo Game Boy</Platform><Name>Pokemon Red Version</Name></Game>
            <Game><DatabaseID>2</DatabaseID><Platform>Nintendo Game Boy</Platform><Name>Pokemon Red++</Name></Game>
            <Game><DatabaseID>3</DatabaseID><Platform>Nintendo Game Boy</Platform><Name>Game: Special Quest +</Name></Game>
            <GameAlternateName><DatabaseID>1</DatabaseID><AlternateName>Pokemon Red</AlternateName></GameAlternateName>
            <GameAlternateName><DatabaseID>2</DatabaseID><AlternateName>Pokemon Red Version++</AlternateName></GameAlternateName>
        </LaunchBox>"#;
        let cases = [
            ("Pokemon Red", None, Some(1)), ("Pokémon Red Version", None, Some(1)),
            ("Pokemon Red+", None, None), ("Pokemon Red++", None, Some(2)),
            ("Pokemon Red ＋＋", None, Some(2)), ("Pokemon Red Version + +", None, Some(2)),
            ("Pokemon Red Version", Some("Pokemon Red++"), Some(2)),
            ("Pokemon Red Version", Some("Pokemon Red + (1.0)"), None),
            ("Pokemon Red++", Some("Pokemon Red+"), None),
            ("Special Quest", None, None), ("Special Quest+", None, Some(3)),
        ];
        let wanted = cases.iter().flat_map(|&(title, file, _)| {
            automatic_keys("gb", title, file).into_iter().map(|name| ("gb", name))
        }).collect();
        let results = read_catalog(&xml[..], &wanted, &HashSet::new(), Some("gb"), &AtomicBool::new(false)).unwrap();
        for (title, file, id) in cases {
            let result = automatic_match(&results, "gb", automatic_keys("gb", title, file));
            assert_eq!(result.map(|entry| entry.database_id), id, "{title} {file:?}");
        }
        assert_eq!(results.search.unwrap().find("pokemon red").len(), 2);
        for system in ["arcade", "fbneo", "scummvm"] {
            assert_eq!(automatic_keys(system, "Sample++", None), automatic_keys(system, "Sample", None));
        }
        assert_eq!(edition_key("switch", "World + Bowser’s Fury"), name_key("World Bowser's Fury"));
    }

    #[test]
    #[ignore = "reads a local LaunchBox snapshot supplied via ASTER_QA_LAUNCHBOX_ZIP"]
    fn launchbox_snapshot_distinguishes_originals_and_plus_editions() {
        let path = PathBuf::from(std::env::var_os("ASTER_QA_LAUNCHBOX_ZIP").expect("Provide the QA LaunchBox ZIP"));
        let cases = [
            ("gb", "Pokemon Red", 2356), ("gb", "Pokemon Red++", 128628),
            ("gb", "Pokemon Red Version++", 128628), ("gb", "Pokemon Red Plus Plus", 128628),
            ("nes", "Super Mario Bros. 3", 112), ("nes", "Super Mario Bros 3+", 417956),
            ("nes", "Final Fantasy", 2854), ("nes", "Final Fantasy++", 162213),
            ("nes", "Super Turrican", 2125), ("nes", "Super Turrican +", 182417),
            ("snes", "Chrono Trigger", 1255), ("snes", "Chrono Trigger +", 445091),
            ("sega-cd", "Sonic CD", 129), ("sega-cd", "Sonic CD++", 142663),
            ("mega-drive", "Streets of Rage", 971), ("mega-drive", "Streets of Rage +", 450517),
            ("switch", "Super Mario 3D World + Bowsers Fury", 195306),
        ];
        let wanted = cases.iter().flat_map(|&(platform, title, _)| {
            automatic_keys(platform, title, None).into_iter().map(move |name| (platform, name))
        }).collect();
        let results = catalog(&path, &wanted, &HashSet::new(), None, &AtomicBool::new(false)).unwrap();
        for (platform, title, id) in cases {
            let result = automatic_match(&results, platform, automatic_keys(platform, title, None));
            assert_eq!(result.map(|entry| entry.database_id), Some(id), "{platform}: {title}");
        }
    }

    #[test]
    fn common_names_do_not_cross_consoles_editions_or_modified_roms() {
        let short = |platform, raw: &str, file: Option<&str>| {
            automatic_keys(platform, raw, file).iter().any(|key| key.starts_with(COMMON_PREFIX))
        };
        assert!(short("gc", "Metroid Prime 2", None));
        assert!(short("n64", "Majoras Mask", Some("MAJORAS MASK")));
        assert!(short("ps2", "Star Wars Battlefront 2", None));
        assert!(!short("gc", "Metroid Prime 2", Some("Metroid Prime 2 Randomizer")));
        for raw in ["Metroid Prime 2 +", "Metroid Prime 2 (Hack)", "Metroid Prime 2 [h1]",
            "Metroid Prime 2 HD", "Metroid Prime 2 Demo", "Metroid Prime 2 ~ Other"] {
            assert!(!short("gc", raw, None), "{raw}");
        }
        for (platform, raw) in [("arcade", "CTR"), ("fbneo", "CTR"), ("scummvm", "CTR"),
            ("ps2", "CTR"), ("ps1", "Spyro"), ("xbox360", "BioShock"), ("vita", "Minecraft"),
            ("switch", "Mario Kart 8"), ("gba", "Pokemon Ruby"), ("nes", "Super Mario Bros. 3 +")] {
            assert!(!short(platform, raw, None), "{platform}: {raw}");
        }
    }

    #[test]
    fn common_names_require_an_unambiguous_released_catalog_record() {
        let resolve = |release: &str, id: u64, title: &str, extra: &str| {
            let xml = format!("<LaunchBox><Game><DatabaseID>{id}</DatabaseID><Platform>Sony Playstation</Platform>\
                <Name>{title}</Name><ReleaseType>{release}</ReleaseType></Game>{extra}</LaunchBox>");
            let keys = automatic_keys("ps1", "CTR", None);
            let wanted = keys.iter().cloned().map(|title| ("ps1", title)).collect();
            let results = read_catalog(xml.as_bytes(), &wanted, &HashSet::new(), None, &AtomicBool::new(false)).unwrap();
            automatic_match(&results, "ps1", keys).map(|entry| entry.database_id)
        };
        let name = "CTR: Crash Team Racing";
        assert_eq!(resolve("Released", 1007, name, ""), Some(1007));
        for release in ["ROM Hack", "Homebrew", "Demo", ""] {
            assert_eq!(resolve(release, 1007, name, ""), None);
        }
        assert_eq!(resolve("Released", 555, name, ""), None);
        assert_eq!(resolve("Released", 1007, "CTR: Crash Team Racing Deluxe", ""), None);
        let other = |title: &str| format!("<Game><DatabaseID>555</DatabaseID>\
            <Platform>Sony Playstation</Platform><Name>{title}</Name><ReleaseType>Released</ReleaseType></Game>");
        assert_eq!(resolve("Released", 1007, name, &other("CTR")), Some(555));
        assert_eq!(resolve("Released", 1007, name, &other(name)), None);
        let collision = other("Other") + "<GameAlternateName><DatabaseID>555</DatabaseID>\
            <AlternateName>CTR: Crash Team Racing</AlternateName></GameAlternateName>";
        assert_eq!(resolve("Released", 1007, name, &collision), None);
    }

    #[test]
    #[ignore = "reads a local LaunchBox snapshot supplied via ASTER_QA_LAUNCHBOX_ZIP"]
    fn launchbox_snapshot_verifies_common_console_names() {
        let path = PathBuf::from(std::env::var_os("ASTER_QA_LAUNCHBOX_ZIP").expect("Provide the QA LaunchBox ZIP"));
        let mut wanted = HashSet::new();
        let mut unique = HashSet::new();
        for &(platform, short, _, _) in COMMON_NAMES {
            assert!(unique.insert((platform, short)), "{platform}: {short}");
            wanted.extend(automatic_keys(platform, short, None).into_iter().map(|key| (platform, key)));
        }
        let results = catalog(&path, &wanted, &HashSet::new(), None, &AtomicBool::new(false)).unwrap();
        for &(platform, short, full, id) in COMMON_NAMES {
            let keys = automatic_keys(platform, short, None);
            let entry = automatic_match(&results, platform, keys).unwrap_or_else(|| panic!("{platform}: {short}"));
            assert_eq!(entry.database_id, id, "{platform}: {short}");
            assert_eq!(name_key(&entry.title), full, "{platform}: {short}");
        }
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
    fn a_note_about_the_copys_language_is_set_aside_but_an_edition_stays() {
        // Any game, any console: the rule replaced a correction written for one file name.
        assert_eq!(fallback_title("ps2", "Psychonauts (Italian B33 Finale)"), "psychonauts");
        assert_eq!(fallback_title("ps1", "Suikoden II (Italian)"), fallback_title("ps1", "Suikoden II"));
        assert_eq!(fallback_title("gba", "Mother 3 (English Patched) (1.3)"), fallback_title("gba", "Mother 3"));
        assert_eq!(fallback_title("snes", "Tales of Phantasia (ITA)"), fallback_title("snes", "Tales of Phantasia"));
        assert_eq!(fallback_title("ps1", "Gran Turismo 2 (Plus)"), "gran turismo 2 plus");
        assert!(!language_note("Collector's Edition") && !language_note("Italy") && !language_note(""));
        // The whole name comes first, so a catalogue entry with the note in its title still wins.
        let keys = automatic_keys("ps2", "Psychonauts (Italian B33 Finale)", None);
        assert_eq!(keys.last().map(String::as_str), Some("psychonauts"));
        assert!(keys.len() > 1 && keys[0] != "psychonauts");
    }

    #[test]
    fn a_refresh_behind_the_search_never_runs_twice_at_once() {
        assert!(refresh_due(false, None));
        assert!(!refresh_due(true, None));
        assert!(!refresh_due(true, Some(Duration::from_secs(3600))));
        assert!(!refresh_due(false, Some(Duration::from_secs(59))));
        assert!(refresh_due(false, Some(Duration::from_secs(60))));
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
    fn dropping_a_cover_keeps_each_region_with_its_own_box() {
        let mut game = ReviewMetadata::artwork_only("Some Game").unwrap();
        game.covers = ["na-greatest-hits.jpg", "jp.jpg", "eu.jpg"].map(str::to_owned).to_vec();
        game.cover_regions = ["North America", "Japan", "Europe"].map(str::to_owned).to_vec();
        game.cover_priorities = vec![0, 0, 1];
        game.retain_covers(|source| !source.contains("greatest"));
        assert_eq!(game.covers, ["jp.jpg", "eu.jpg"]);
        assert_eq!(game.cover_priorities, [0, 1]);
        assert_eq!([game.cover_region(0), game.cover_region(1), game.cover_region(2)], [Some("Japan"), Some("Europe"), None]);
        // Without one region per cover, none is claimed.
        game.cover_regions.pop();
        assert_eq!(game.cover_region(0), None);
        game.retain_covers(|_| true);
        assert_eq!((game.covers.len(), game.cover_region(0)), (2, None));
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

    #[test]
    fn a_dump_shows_the_title_of_its_own_market() {
        let xml = r#"<LaunchBox>
            <Game><DatabaseID>4</DatabaseID><Platform>Nintendo 64</Platform><Name>Star Fox 64</Name></Game>
            <GameAlternateName><AlternateName>Lylatwars</AlternateName><DatabaseID>4</DatabaseID><Region>Europe</Region></GameAlternateName>
            <GameAlternateName><AlternateName>Lylat Wars</AlternateName><DatabaseID>4</DatabaseID><Region>Australia</Region></GameAlternateName>
            <GameAlternateName><AlternateName>Lylat Wars</AlternateName><DatabaseID>4</DatabaseID><Region>Europe</Region></GameAlternateName>
            <GameAlternateName><AlternateName>スターフォックス64</AlternateName><DatabaseID>4</DatabaseID><Region>Japan</Region></GameAlternateName>
            <GameAlternateName><AlternateName>Star Fox 64 3D Classic</AlternateName><DatabaseID>4</DatabaseID></GameAlternateName>
        </LaunchBox>"#;
        let wanted = HashSet::from([("n64", name_key("Star Fox 64"))]);
        let results = read_catalog(xml.as_bytes(), &wanted, &HashSet::new(), None, &AtomicBool::new(false)).unwrap();
        let found = automatic_match(&results, "n64", vec![name_key("Star Fox 64")]).unwrap();
        // Two European spellings: the dump's own name decides, and without it nothing is guessed.
        let mut europe = found.clone();
        europe.prefer_regional_title("Europe", &["Lylat Wars"]);
        assert_eq!((europe.title.as_str(), europe.lookup_title()), ("Lylat Wars", "Star Fox 64"));
        let mut unnamed = found.clone();
        unnamed.prefer_regional_title("Europe", &["Star Fox 64"]);
        assert_eq!((unnamed.title.as_str(), unnamed.catalog_name.as_deref()), ("Star Fox 64", None));
        // A PAL dump from Australia reads the European names first; Japan's is not in the Latin alphabet.
        let mut australia = found.clone();
        australia.prefer_regional_title("Australia", &["Lylat Wars"]);
        assert_eq!(australia.title, "Lylat Wars");
        let mut single = found.clone();
        single.regional_titles.retain(|(_, title)| title == "Lylatwars");
        single.prefer_regional_title("Europe", &[]);
        assert_eq!(single.title, "Lylatwars");
        let mut japan = found.clone();
        japan.prefer_regional_title("Japan", &[]);
        assert_eq!(japan.title, "Star Fox 64");
        let mut usa = found.clone();
        usa.prefer_regional_title("USA", &[]);
        assert_eq!((usa.title.as_str(), usa.lookup_title()), ("Star Fox 64", "Star Fox 64"));
    }
}
