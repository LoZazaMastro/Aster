//! The game page of a game added from the PC: a folder import, a linked game folder, a game added
//! by hand, or an emulated game (`custom:*` ids). No store has a page for these, so the page is put
//! together from every catalog Aster already reads, the way a store game's comes from its store:
//!
//! 1. Identity: a selected association fixes the catalog ID and search title. Otherwise, Steam
//!    is tried with the displayed name, product name and cleaned executable, folder and ROM names.
//! 2. Sources, in rounds, so a game Steam knows well asks nothing else: the association and Steam
//!    (with the logo from SteamGridDB); then GOG, the Epic Games Store and the Xbox Store by exact
//!    title, for what is still missing; then IGDB, IGN, LaunchBox, Wikipedia (and Nintendo for emulated
//!    games).
//! 3. Merge: each field is taken from the first source in its own order of preference that has it
//!    ([`PRIORITY`]); the association the player chose always comes first. Trailer and videos come
//!    together from one source.
//!
//! The merged page is kept in cache.json under the names and association it was built from, so a
//! new association or rename builds it again.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::store::{AssociationSource, GameAssociation};

/// Rebuilt after this long when some field was still missing: catalogs fill in over time.
const RETRY_INCOMPLETE: i64 = 3 * 24 * 3600;
/// A complete page is still refreshed now and then, for scores and new trailers.
const RETRY_COMPLETE: i64 = 30 * 24 * 3600;
/// Most names asked of Steam's search per game.
const MAX_NAMES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// What the association the player chose points to.
    Association,
    Steam,
    Xbox,
    Gog,
    Epic,
    Ign,
    Igdb,
    Launchbox,
    Wikipedia,
    Nintendo,
    /// Logos only: SteamGridDB, else Steam's logo for the exact title.
    SteamGridDb,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Self::Association => "association", Self::Steam => "steam", Self::Xbox => "xbox", Self::Gog => "gog",
            Self::Epic => "epic", Self::Ign => "ign", Self::Igdb => "igdb", Self::Launchbox => "launchbox", Self::Wikipedia => "wikipedia",
            Self::Nintendo => "nintendo", Self::SteamGridDb => "steamgriddb",
        }
    }
}

use Source::*;

/// For each field of the page, the sources it is read from, best first. The association is put
/// ahead of all of them. Stores with full pages (Steam, then the Xbox Store) lead on media and
/// scores; store catalogs lead the encyclopedias on text, which they write for the game itself.
pub const PRIORITY: &[(&str, &[Source])] = &[
    ("description", &[Steam, Gog, Epic, Xbox, Igdb, Ign, Launchbox, Nintendo, Wikipedia]),
    ("developers", &[Steam, Gog, Epic, Xbox, Igdb, Launchbox, Nintendo, Wikipedia, Ign]),
    ("publishers", &[Steam, Gog, Epic, Xbox, Igdb, Launchbox, Nintendo, Wikipedia, Ign]),
    ("releaseDate", &[Steam, Gog, Epic, Xbox, Igdb, Nintendo, Launchbox, Wikipedia, Ign]),
    ("genres", &[Steam, Gog, Xbox, Epic, Igdb, Launchbox, Ign, Nintendo, Wikipedia]),
    ("features", &[Steam, Xbox, Gog, Epic, Igdb]),
    ("screenshots", &[Steam, Xbox, Igdb, Ign, Launchbox, Gog, Epic, Nintendo]),
    // "trailer" travels with "videos": see MEDIA.
    ("videos", &[Steam, Xbox, Igdb, Ign, Launchbox, Epic]),
    ("cover", &[Steam, Xbox, Igdb, Ign, Launchbox, Gog, Epic, Nintendo]),
    ("background", &[Steam, Xbox, Igdb, Ign, Launchbox]),
    ("logo", &[Steam, Xbox, Igdb, Ign, Launchbox, SteamGridDb]),
    ("metacritic", &[Steam, Xbox, Launchbox]),
    ("userScore", &[Steam, Xbox, Gog, Igdb, Launchbox, Ign]),
    ("steamAppId", &[Steam]),
    ("language", &[Steam]),
    ("descriptionVersion", &[Steam]),
];

/// Fields taken together from the source that has the first of them: a trailer belongs with the
/// videos it is one of.
const MEDIA: [&str; 2] = ["videos", "trailer"];

/// What a page needs before no further source is asked.
const WANTED: [&str; 8] = ["description", "developers", "publishers", "releaseDate", "genres", "screenshots", "videos", "userScore"];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LocalPage {
    /// The names, association and language the page was built from.
    pub fingerprint: String,
    pub page: Value,
    pub at: i64,
}

impl LocalPage {
    pub fn fresh(&self, fingerprint: &str, now: i64) -> bool {
        let age = now - self.at;
        self.fingerprint == fingerprint && (0..if missing(&self.page).is_empty() { RETRY_COMPLETE } else { RETRY_INCOMPLETE }).contains(&age)
    }

    pub fn matches_association(&self, association: Option<&GameAssociation>) -> bool {
        let mut fields = self.fingerprint.splitn(4, '|');
        let version = fields.next();
        let _language = fields.next();
        match association {
            Some(entry) => version == Some("v2") && fields.next().is_some_and(|key| key == association_key(entry)),
            None => version == Some("v1") && fields.next() == Some(""),
        }
    }
}

/// A page with nothing found: shown as no page at all, as before.
pub fn is_blank(page: &Value) -> bool {
    missing(page).len() == WANTED.len() && ["features", "logo", "background", "association"].iter().all(|f| empty(page.get(*f)))
}

pub fn is_local(id: &str) -> bool {
    id.starts_with("custom:") && !id.starts_with("custom:app-")
}

fn empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.trim().is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        Some(Value::Object(map)) => map.is_empty(),
        _ => false,
    }
}

/// The wanted fields the page still lacks. Videos count as present with a trailer, a score with
/// either score.
pub fn missing(page: &Value) -> Vec<&'static str> {
    WANTED.iter().copied().filter(|field| match *field {
        "videos" => empty(page.get("videos")) && empty(page.get("trailer")),
        "userScore" => empty(page.get("userScore")) && empty(page.get("metacritic")),
        field => empty(page.get(field)),
    }).collect()
}

/// One page from the sources' pages: each field from the first source, in the field's order with
/// the association ahead, that has it. `metadataSources` records where each field came from.
pub fn merge(pages: &[(Source, Value)]) -> Value {
    merge_pages(pages, false)
}

fn merge_pages(pages: &[(Source, Value)], emulated: bool) -> Value {
    let mut out = Map::new();
    let mut origin = Map::new();
    for (field, order) in PRIORITY {
        // Videos: IGN's files play inside Aster (Details' player, background trailer); LaunchBox only has
        // YouTube links, which opened the YouTube site and never played behind the page (Andrea, E16/E17).
        let order = if emulated { if *field == "videos" { &[Ign, Launchbox, Igdb][..] } else { &[Launchbox, Ign, Igdb][..] } } else { *order };
        let order = std::iter::once(Association).chain(order.iter().copied());
        for source in order {
            let Some((_, page)) = pages.iter().find(|(s, _)| *s == source) else { continue };
            if *field == "videos" {
                if MEDIA.iter().all(|f| empty(page.get(*f))) { continue; }
                for f in MEDIA {
                    if !empty(page.get(f)) {
                        out.insert(f.into(), page[f].clone());
                        origin.insert(f.into(), json!(source.name()));
                    }
                }
                break;
            }
            if !empty(page.get(*field)) {
                out.insert((*field).into(), page[*field].clone());
                origin.insert((*field).into(), json!(source.name()));
                break;
            }
        }
    }
    if !out.contains_key("screenshots") { out.insert("screenshots".into(), json!([])); }
    out.insert("metadataSources".into(), Value::Object(origin));
    Value::Object(out)
}

/// What Steam's client offers, as its store pages and their translations name it. A game of
/// another store has none of it, even when its page was read from Steam.
const STEAM_SERVICES: &[&str] = &["steam", "remote play", "workshop", "trading card", "carte collezionabili", "family sharing",
    "condivisione familiare", "familienbibliothek", "partage familial", "préstamo familiar", "valve anti-cheat"];

fn steam_service(label: &str) -> bool {
    let label = label.to_lowercase();
    STEAM_SERVICES.iter().any(|service| label.contains(service))
}

/// Whether the page's features were read from a Steam page: `metadataSources` says so for a merged
/// page, where the association counts as Steam when it is a Steam app.
pub fn features_from_steam(page: &Value) -> bool {
    match page.pointer("/metadataSources/features").and_then(Value::as_str) {
        Some("steam") => true,
        Some("association") => page.pointer("/association/source").and_then(Value::as_str) == Some("steam"),
        _ => false,
    }
}

/// Takes Steam's own services out of the features of a game that isn't Steam's: Steam Cloud, its
/// trading cards, Remote Play and the like, in any language. `steam_page` says the features came
/// from a Steam page, where «Achievements» are Steam's too. Applied when a page is shown, so pages
/// kept in cache.json are covered as well.
pub fn hide_steam_services(page: &mut Value, steam_page: bool) {
    let Some(features) = page.get_mut("features").and_then(Value::as_array_mut) else { return };
    features.retain(|feature| feature.as_str().is_none_or(|label| {
        !steam_service(label) && !(steam_page && label.trim().eq_ignore_ascii_case("achievements"))
    }));
}

/// The chosen association's own screenshots, trailer and videos replace the page's, each where
/// the association has any. Trailer and videos go together, as in [`merge`].
pub fn take_media(page: &mut Value, association: &Value) {
    if !empty(association.get("screenshots")) { page["screenshots"] = association["screenshots"].clone(); }
    if MEDIA.iter().any(|field| !empty(association.get(*field))) {
        for field in MEDIA {
            page[field] = association.get(field).filter(|value| !empty(Some(value))).cloned().unwrap_or(Value::Null);
        }
    }
}

/// Words a file or folder name carries that aren't part of the game's title.
const BUILD_WORDS: &[&str] = &["win64", "win32", "x64", "x86", "64bit", "32bit", "shipping", "dx9", "dx10", "dx11", "dx12", "vulkan",
    "opengl", "launcher", "gog", "steam", "epic", "repack", "portable", "release", "retail", "final", "client", "game", "pc",
    "windows", "setup", "binaries", "bin", "exe", "debug", "test", "demo", "trial"];
const EXTENSIONS: &[&str] = &["exe", "lnk", "url", "bat", "cmd", "iso", "nsp", "xci", "nsz", "xcz", "cue", "bin", "chd", "rvz", "wbfs",
    "gcm", "cso", "pbp", "nds", "3ds", "cia", "gba", "gbc", "gb", "sfc", "smc", "nes", "n64", "z64", "v64", "elf", "zip", "7z",
    "wua", "wud", "wux", "rpx", "md", "gen", "sms", "pkg", "xex", "gdi", "ccd", "img", "m3u", "dol", "ciso", "vpk", "app"];
/// Names that say nothing of the game.
const GENERIC_NAMES: &[&str] = &["game", "games", "launcher", "start", "play", "run", "setup", "bin", "binaries", "main", "app",
    "application", "client", "unitycrashhandler64", "unitycrashhandler32", "crashreporter", "uninstall", "unins000", "config", "settings"];

/// A file or folder name as a title: "HollowKnight_v1.5-Win64-Shipping.exe" → "Hollow Knight";
/// "Super Mario Odyssey (USA) [v1.3.0].nsp" → "Super Mario Odyssey". None when nothing that could
/// name a game is left.
pub fn clean_title(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let raw = raw.rsplit(['\\', '/']).next().unwrap_or(raw);
    // The extension of a program, shortcut or ROM.
    let raw = match raw.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) => stem,
        _ => raw,
    };
    // Bracketed tags: regions, versions, dump flags.
    let mut text = String::new();
    let mut depth = 0usize;
    for c in raw.chars() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => text.push(c),
            _ => {}
        }
    }
    let version = |word: &str| {
        let lower = word.to_lowercase();
        lower.len() > 1 && lower.starts_with('v') && lower[1..].chars().all(|c| c.is_ascii_digit())
    };
    let build = |word: &str| {
        let lower = word.to_lowercase();
        BUILD_WORDS.contains(&lower.as_str()) || version(word)
            || (lower.starts_with('b') && lower.len() > 3 && lower[1..].chars().all(|c| c.is_ascii_digit()))
    };
    let digits = |word: &str| word.chars().all(|c| c.is_ascii_digit());
    let mut words: Vec<&str> = text.split(|c: char| c.is_whitespace() || matches!(c, '_' | '.' | '-' | '+')).filter(|w| !w.is_empty()).collect();
    // A version ends the title: "Celeste v1.4.0" → "Celeste".
    if let Some(cut) = words.iter().position(|w| version(w)).filter(|&i| i > 0) { words.truncate(cut); }
    loop {
        let n = words.len();
        if n > 1 && build(words[n - 1]) { words.pop(); continue; }
        // "1.0.3" left at the end: two or more numbers in a row.
        if n > 2 && digits(words[n - 1]) && digits(words[n - 2]) {
            while words.len() > 1 && words.last().is_some_and(|w| digits(w)) { words.pop(); }
            continue;
        }
        break;
    }
    while words.len() > 1 && build(words[0]) { words.remove(0); }
    if words.iter().all(|w| build(w)) { return None; }
    // Word boundaries in joined names: "HollowKnight", "witcher3".
    let words: Vec<String> = words.iter().map(|word| {
        let chars: Vec<char> = word.chars().collect();
        let mut out = String::new();
        for (i, &c) in chars.iter().enumerate() {
            if i > 0 {
                let prev = chars[i - 1];
                let next = chars.get(i + 1).copied();
                let lower_upper = prev.is_lowercase() && c.is_uppercase();
                let acronym_end = prev.is_uppercase() && c.is_uppercase() && next.is_some_and(char::is_lowercase);
                let letter_digit = prev.is_alphabetic() && c.is_ascii_digit();
                if lower_upper || acronym_end || letter_digit { out.push(' '); }
            }
            out.push(c);
        }
        out
    }).collect();
    let title = words.join(" ");
    let key = normalized(&title);
    let letters = title.chars().filter(|c| c.is_alphabetic()).count();
    (letters >= 2 && title.chars().count() <= 120 && !GENERIC_NAMES.contains(&key.as_str())).then_some(title)
}

fn normalized(text: &str) -> String {
    text.to_lowercase().replace('&', "and").chars().filter(|c| c.is_alphanumeric()).collect()
}

/// What a game added from the PC is known by, for finding it in the catalogs.
#[derive(Debug, Clone, Default)]
pub struct Identity {
    pub association: Option<String>,
    pub name: String,
    pub product_name: Option<String>,
    pub exe: Option<String>,
    pub folder: Option<String>,
    pub rom: Option<String>,
}

/// The names to try, best first, without repeats: what the player chose and sees come first, as
/// they are; the file names come last, cleaned.
pub fn title_candidates(identity: &Identity) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |title: Option<String>| {
        let Some(title) = title.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty() && t.chars().count() <= 160) else { return };
        let key = normalized(&title);
        if key.chars().count() >= 2 && !GENERIC_NAMES.contains(&key.as_str()) && !out.iter().any(|known| normalized(known) == key) { out.push(title); }
    };
    push(identity.association.clone());
    push(Some(identity.name.clone()));
    push(identity.product_name.clone());
    push(identity.rom.as_deref().and_then(clean_title));
    push(identity.exe.as_deref().and_then(clean_title));
    push(identity.folder.as_deref().and_then(clean_title));
    out
}

/// What the cached page was built from: when this changes, the page is built again.
pub fn fingerprint(candidates: &[String], association: Option<&GameAssociation>, language: &str) -> String {
    let version = if association.is_some() { "v2" } else { "v3" };
    let key = association.map(association_key).unwrap_or_default();
    format!("{version}|{language}|{key}|{}", candidates.join("|"))
}

pub fn association_key(entry: &GameAssociation) -> String {
    format!("{}:{}:{}", entry.source.name(), entry.id, entry.key.as_deref().unwrap_or_default())
}

/// Exact title match against a catalog's hits, editions and marks aside. Without one, the only hit that
/// adds a subtitle to a numbered title («Crash Bandicoot 4» → «Crash Bandicoot 4: It's About Time»).
fn exact<'a, T>(hits: &'a [T], wanted: &str, title: impl Fn(&T) -> &str) -> Option<&'a T> {
    let bare = |hit: &T| {
        let name = title(hit);
        name.trim_end_matches(')').rsplit_once(" (").map_or(name, |(name, _)| name).to_owned()
    };
    let key = |name: &str| crate::metadata_sources::same_title(&crate::art_match::search_title(name));
    let same = key(wanted);
    if let Some(hit) = hits.iter().find(|hit| key(&bare(hit)) == same) { return Some(hit); }
    let mut subtitled = hits.iter().filter(|hit|
        crate::art_match::detail_score(wanted, None, &bare(hit), None) == crate::art_match::SUBTITLED);
    let hit = subtitled.next()?;
    let one = key(&bare(hit));
    subtitled.all(|other| key(&bare(other)) == one).then_some(hit)
}

#[test]
fn a_numbered_local_game_takes_the_only_subtitled_catalog_entry() {
    fn pick<'a>(wanted: &str, hits: &'a [&'a str]) -> Option<&'a str> { exact(hits, wanted, |hit| *hit).copied() }
    assert_eq!(pick("Crash Bandicoot 4", &["Crash Bandicoot", "Crash Bandicoot 4: It's About Time (PC)"]),
        Some("Crash Bandicoot 4: It's About Time (PC)"));
    // The game's own entry always comes first, and two different subtitles are never guessed between.
    assert_eq!(pick("Borderlands 3", &["Borderlands 3: Director's Cut", "Borderlands 3"]), Some("Borderlands 3"));
    assert_eq!(pick("Borderlands 3", &["Borderlands 3: Director's Cut", "Borderlands 3: Bounty of Blood"]), None);
    assert_eq!(pick("Call of Duty", &["Call of Duty: Black Ops"]), None);
}

pub struct Request {
    pub candidates: Vec<String>,
    pub association: Option<GameAssociation>,
    /// The association's own page, already read by the caller.
    pub association_page: Option<Value>,
    /// The Store's ("it-it").
    pub catalog_language: String,
    pub sgdb_key: String,
    pub emulated: bool,
    pub emulation_catalog: Option<crate::store::EmulationCatalogMatch>,
    pub rom_console: Option<String>,
    /// Shown while the next rounds are still asked (Andrea, 11 Dec: the page fills in as things arrive).
    pub progress: Option<Progress>,
}

/// Receives the page as it stands between rounds.
pub type Progress = std::sync::Arc<dyn Fn(&Value) + Send + Sync>;

pub struct Built {
    pub page: Value,
    /// The Steam app the page was matched to by name (not one the association names).
    pub matched_steam: Option<u32>,
}

/// Reads the sources round by round and merges them. `steam_page` reads a Steam app's page
/// (cache first).
pub async fn build<F, Fut>(request: Request, steam_page: F) -> Built
where
    F: Fn(u32) -> Fut,
    Fut: std::future::Future<Output = Option<Value>>,
{
    if request.emulated { return build_emulated(request, steam_page).await; }
    let mut pages: Vec<(Source, Value)> = Vec::new();
    if let Some(page) = request.association_page.clone().filter(|p| !empty(Some(p))) {
        pages.push((Association, page));
    }
    let associated_steam = request.association.as_ref().and_then(GameAssociation::steam_id);
    // Round 1: Steam, by the association, the earlier match, or the names in turn.
    let mut matched_steam = None;
    let mut title = request.association.as_ref().map(|a| a.title.clone()).or_else(|| request.candidates.first().cloned()).unwrap_or_default();
    if associated_steam.is_none() {
        let fallback = json!({});
        let reference = request.association_page.as_ref().unwrap_or(&fallback);
        let mut steam = None;
        if request.association.is_some() {
            steam = crate::metadata_sources::matching_steam_page(&title, reference, &steam_page).await;
        } else {
            for name in request.candidates.iter().take(MAX_NAMES) {
                if let Some(found) = crate::metadata_sources::matching_steam_page(name, reference, &steam_page).await {
                    steam = Some(found);
                    title = name.clone();
                    break;
                }
            }
        }
        if let Some((appid, mut page)) = steam {
            page["steamAppId"] = json!(appid);
            pages.push((Steam, page));
            matched_steam = Some(appid);
        }
    }
    if title.trim().is_empty() { return Built { page: merge(&pages), matched_steam }; }
    let logo = crate::art::find_logo(&title, &request.sgdb_key).await;
    if !logo.is_empty() { pages.push((SteamGridDb, json!({ "logo": logo }))); }

    // Round 2: the stores' catalogs by exact title.
    let merged = merge(&pages);
    if let Some(progress) = &request.progress { progress(&merged); }
    if !missing(&merged).is_empty() || request.association.is_some() && (empty(merged.get("cover")) || empty(merged.get("background"))) {
        let associated = |source: AssociationSource| request.association.as_ref().is_some_and(|a| a.source == source);
        let gog = async {
            if associated(AssociationSource::Gog) { return None; }
            let hits = crate::metadata_sources::search("gog", &title, &request.catalog_language).await.ok()?;
            let hit = exact(&hits, &title, |h| h.title.as_str())?;
            let (page, shots) = futures::join!(crate::metadata_sources::details("gog", &hit.key, &hit.title, &request.catalog_language),
                crate::metadata_sources::gog_screenshots(&hit.key));
            let mut page = page.unwrap_or_else(|_| hit.details.clone());
            if !shots.is_empty() { page["screenshots"] = json!(shots); }
            Some(page)
        };
        let epic = async {
            if associated(AssociationSource::Epic) { return None; }
            crate::metadata_sources::epic_by_title(&title, &request.catalog_language).await
        };
        let xbox = async {
            if associated(AssociationSource::Xbox) { return None; }
            let hits = crate::xbox_store::search(&title, &request.catalog_language).await.ok()?;
            let hit = exact(&hits, &title, |h| h.game().name.as_str())?;
            let product = hit.game().id.strip_prefix(crate::xbox_store::ID_PREFIX)?.to_owned();
            crate::xbox_store::details(crate::xbox_store::checked(&product).ok()?, &request.catalog_language, &request.sgdb_key).await
        };
        let (gog, epic, xbox) = futures::join!(gog, epic, xbox);
        pages.extend([(Gog, gog), (Epic, epic), (Xbox, xbox)].into_iter().filter_map(|(s, p)| Some((s, p?))));
    }

    // Round 3: databases and encyclopedias, for the text still missing.
    let merged = merge(&pages);
    if !missing(&merged).is_empty() || request.association.is_some() && (empty(merged.get("cover")) || empty(merged.get("background"))) {
        let associated = |source: AssociationSource| request.association.as_ref().is_some_and(|a| a.source == source);
        let media_missing = ["cover", "background", "screenshots"].iter().any(|field| empty(merged.get(*field)))
            || MEDIA.iter().all(|field| empty(merged.get(*field)));
        let launchbox = async {
            if associated(AssociationSource::Launchbox) { return None; }
            let hits = crate::metadata_sources::search("launchbox", &title, "en").await.ok()?;
            let hit = exact(&hits, &title, |h| h.title.as_str())?;
            let mut page = crate::metadata_sources::details("launchbox", &hit.key, &hit.title, "en")
                .await.unwrap_or_else(|_| json!({}));
            if empty(page.get("cover")) {
                if let Some(cover) = &hit.cover { page["cover"] = json!(cover); }
            }
            Some(page)
        };
        let ign = async {
            if associated(AssociationSource::Ign) { return None; }
            let hits = crate::ign_metadata::search(&title).await.ok()?;
            let hit = exact(&hits, &title, |h| h.title.as_str())?;
            let page = if media_missing { crate::ign_metadata::details_with_media(&hit.slug).await }
                else { crate::ign_metadata::details(&hit.slug).await };
            Some(page.unwrap_or_else(|_| hit.details.clone()))
        };
        let igdb = async {
            if associated(AssociationSource::Igdb) { return None; }
            crate::metadata_sources::igdb_by_title(&title, &request.catalog_language).await
        };
        let wikipedia = async {
            if associated(AssociationSource::Wikipedia) { return None; }
            crate::metadata_sources::wikipedia_by_title(&title).await
        };
        let (launchbox, ign, igdb, wikipedia) = futures::join!(launchbox, ign, igdb, wikipedia);
        pages.extend([(Launchbox, launchbox), (Ign, ign), (Igdb, igdb), (Wikipedia, wikipedia)].into_iter().filter_map(|(s, p)| Some((s, p?))));
    }
    let mut page = merge(&pages);
    if let Some((_, steam)) = pages.iter().find(|(source, _)| *source == Steam) {
        if request.association.is_some() { crate::metadata_sources::add_steam_videos(&mut page, steam); }
    }
    Built { page, matched_steam }
}

async fn build_emulated<F, Fut>(request: Request, steam_page: F) -> Built
where
    F: Fn(u32) -> Fut,
    Fut: std::future::Future<Output = Option<Value>>,
{
    use crate::{ign_metadata, metadata_sources as catalog};
    use futures::{stream, StreamExt};

    let identity = request.emulation_catalog.as_ref();
    let console = identity.map(|entry| entry.console.as_str()).or(request.rom_console.as_deref());
    let title = identity.map(|entry| entry.title.as_str()).or_else(|| request.candidates.first().map(String::as_str));
    let mut pages = Vec::new();
    if let Some(page) = request.association_page { pages.push((Association, page)); }
    let Some((console, title)) = console.zip(title) else {
        return Built { page: merge_pages(&pages, true), matched_steam: None };
    };
    let expected_title = catalog::same_title(title);
    let matches_title = |candidate: &str| catalog::same_title(candidate) == expected_title;
    let known_year = identity.and_then(|entry| entry.year);
    let matches_year = |year: Option<i32>| known_year.zip(year).map_or(true, |(expected, found)| i32::from(expected).abs_diff(found) <= 1);

    let verify_launchbox = |page: &Value| catalog::includes_console(page, console)
        && page.get("catalogTitle").and_then(Value::as_str).is_some_and(matches_title);
    let saved_launchbox = if let Some(entry) = identity {
        catalog::details("launchbox", &entry.id.to_string(), title, "en").await.ok()
            .filter(verify_launchbox)
    } else { None };
    let launchbox = if saved_launchbox.is_some() { saved_launchbox } else {
        let hits = catalog::search("launchbox", title, "en").await.unwrap_or_default();
        let mut verified = stream::iter(hits.into_iter().filter(|hit| matches_title(&hit.title)).take(8)).map(|hit| async move {
            catalog::details("launchbox", &hit.key, &hit.title, "en").await.ok().filter(verify_launchbox)
        }).buffered(4).filter_map(std::future::ready).take(2).collect::<Vec<_>>().await;
        (verified.len() == 1).then(|| verified.remove(0))
    };
    if let Some(page) = launchbox { pages.push((Launchbox, page)); }

    let current = merge_pages(&pages, true);
    if let Some(progress) = &request.progress { progress(&current); }
    let youtube_only = current.get("videos").and_then(Value::as_array)
        .is_some_and(|videos| !videos.is_empty() && videos.iter().all(|video| video.to_string().contains("youtu")));
    let need_media = youtube_only || ["videos", "screenshots", "logo", "background"].iter().any(|field| empty(current.get(*field)));
    if !missing(&current).is_empty() || need_media || pages.iter().all(|(source, page)| *source != Launchbox || empty(page.get("catalogSteamApp"))) {
        let ign = async {
            let hits = ign_metadata::search(title).await.ok()?;
            let mut matching = hits.into_iter().filter(|hit| matches_title(&hit.title) && matches_year(
                hit.details.get("catalogPlatformDates").and_then(|dates| dates.get(console)).and_then(Value::as_str)
                    .and_then(|day| day.get(..4)).and_then(|year| year.parse().ok()))
                && catalog::includes_console(&hit.details, console));
            let hit = matching.next().filter(|_| matching.next().is_none())?;
            let page = if need_media { ign_metadata::details_with_media(&hit.slug).await } else { ign_metadata::details(&hit.slug).await };
            let mut page = page.unwrap_or_else(|_| json!({}));
            if let Some(date) = page.get("catalogPlatformDates").and_then(|dates| dates.get(console))
                .or_else(|| hit.details.get("catalogPlatformDates")?.get(console)).cloned() {
                page["releaseDate"] = date;
            } else {
                if let Some(fields) = page.as_object_mut() { fields.remove("releaseDate"); }
            }
            let mut found = hit.details;
            if let Some(fields) = found.as_object_mut() { fields.remove("releaseDate"); }
            Some(catalog::fill(page, found))
        };
        let igdb = async {
            let hits = catalog::search("igdb", title, &request.catalog_language).await.ok()?;
            let mut matching = hits.into_iter().filter(|hit| matches_title(&hit.title) && matches_year(hit.year)
                && catalog::includes_console(&hit.details, console));
            let hit = matching.next().filter(|_| matching.next().is_none())?;
            Some(catalog::details("igdb", &hit.key, &hit.title, &request.catalog_language).await
                .ok().filter(|page| catalog::includes_console(page, console)).unwrap_or(hit.details))
        };
        let (ign, igdb) = futures::join!(ign, igdb);
        pages.extend([(Ign, ign), (Igdb, igdb)].into_iter().filter_map(|(source, page)| Some((source, page?))));
    }

    // A source whose YouTube videos were all taken down counts as having none: the next source's come in.
    for (_, data) in pages.iter_mut() { crate::youtube_check::drop_unavailable(data).await; }
    let mut page = merge_pages(&pages, true);
    if !request.association.as_ref().is_some_and(|entry| entry.source == AssociationSource::Steam) {
        let verified_app = pages.iter().filter(|(source, _)| matches!(source, Launchbox | Igdb))
            .find_map(|(_, data)| u32::try_from(data.get("catalogSteamApp")?.as_u64()?).ok());
        let linked = if let Some(id) = verified_app {
            steam_page(id).await.filter(|steam| steam.get("steamCatalogType").and_then(Value::as_str) == Some("game")
                && steam.get("steamCatalogTitle").and_then(Value::as_str).is_some_and(matches_title)
                && !empty(steam.get("videos")))
        } else { None };
        let steam = if linked.is_some() { linked }
        else if pages.iter().any(|(source, _)| matches!(source, Launchbox | Ign | Igdb)) {
            let reference = merge_pages(&pages.iter().filter(|(source, _)| *source != Association).cloned().collect::<Vec<_>>(), true);
            catalog::matching_steam_page(title, &reference, &steam_page).await.map(|(_, steam)| steam)
                .filter(|steam| catalog::steam_reference_score(&reference, steam) == 4)
        } else { None };
        if let Some(steam) = steam { catalog::add_steam_videos(&mut page, &steam); }
    }
    Built { page, matched_steam: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_field_comes_from_its_first_source_and_gaps_fill_from_the_next() {
        let pages = vec![
            (Wikipedia, json!({"description": "Encyclopedia text", "developers": ["Wiki Dev"], "releaseDate": "2017"})),
            (Gog, json!({"description": "GOG text", "genres": ["Adventure"], "userScore": 90, "screenshots": ["https://gog/1"]})),
            (Steam, json!({"description": "", "developers": ["Team Cherry"], "screenshots": [], "videos": [], "trailer": null, "metacritic": 87})),
            (Xbox, json!({"videos": [{"url": "https://xbox/v"}], "trailer": "https://xbox/t.mpd", "screenshots": ["https://xbox/1"], "features": ["Single player"]})),
        ];
        let page = merge(&pages);
        // Steam's description is empty: GOG's comes next, ahead of Wikipedia's.
        assert_eq!(page["description"], "GOG text");
        assert_eq!(page["developers"], json!(["Team Cherry"]));
        assert_eq!(page["releaseDate"], "2017");
        assert_eq!(page["genres"], json!(["Adventure"]));
        assert_eq!(page["screenshots"], json!(["https://xbox/1"]));
        assert_eq!(page["features"], json!(["Single player"]));
        assert_eq!(page["metacritic"], 87);
        assert_eq!(page["userScore"], 90);
        assert_eq!(page["metadataSources"]["description"], "gog");
        assert_eq!(page["metadataSources"]["screenshots"], "xbox");
        assert_eq!(page["metadataSources"]["developers"], "steam");
    }

    #[test]
    fn the_association_leads_every_field_it_has() {
        let pages = vec![
            (Steam, json!({"description": "Steam text", "genres": ["Action"], "screenshots": ["https://steam/1"]})),
            (Association, json!({"description": "Chosen text", "genres": []})),
        ];
        let page = merge(&pages);
        assert_eq!(page["description"], "Chosen text");
        assert_eq!(page["genres"], json!(["Action"]));
        assert_eq!(page["screenshots"], json!(["https://steam/1"]));
        assert_eq!(page["metadataSources"]["description"], "association");
    }

    #[test]
    fn trailer_and_videos_come_from_one_source() {
        let pages = vec![
            (Steam, json!({"videos": [{"url": "https://steam/v"}], "trailer": null})),
            (Xbox, json!({"videos": [{"url": "https://xbox/v"}], "trailer": "https://xbox/t.mpd"})),
        ];
        let page = merge(&pages);
        assert_eq!(page["videos"], json!([{"url": "https://steam/v"}]));
        assert!(page.get("trailer").is_none());
        // The Xbox Store comes before Epic: its videos, and no trailer from Epic beside them.
        let page = merge(&[(Epic, json!({"trailer": "https://epic/t"})), (Xbox, json!({"videos": [{"url": "x"}]}))]);
        assert_eq!(page["videos"], json!([{"url": "x"}]));
        assert!(page.get("trailer").is_none());
    }

    #[test]
    fn nothing_found_is_an_empty_page_with_no_screenshots() {
        let page = merge(&[]);
        assert_eq!(page["screenshots"], json!([]));
        assert_eq!(missing(&page).len(), WANTED.len());
        assert!(is_blank(&page) && !is_blank(&json!({"logo": ["https://l"]})));
        let full = json!({"description": "d", "developers": ["a"], "publishers": ["b"], "releaseDate": "2020", "genres": ["g"],
            "screenshots": ["s"], "trailer": "t", "metacritic": 80});
        assert!(missing(&full).is_empty());
    }

    #[test]
    fn file_names_become_titles() {
        assert_eq!(clean_title("HollowKnight.exe").as_deref(), Some("Hollow Knight"));
        assert_eq!(clean_title(r"C:\Games\Stray\Hk_Project-Win64-Shipping.exe").as_deref(), Some("Hk Project"));
        assert_eq!(clean_title("Super Mario Odyssey (USA) [v1.3.0].nsp").as_deref(), Some("Super Mario Odyssey"));
        assert_eq!(clean_title("DOOM_Eternal_x64").as_deref(), Some("DOOM Eternal"));
        assert_eq!(clean_title("Celeste v1.4.0.0").as_deref(), Some("Celeste"));
        assert_eq!(clean_title("witcher3.exe").as_deref(), Some("witcher 3"));
        assert_eq!(clean_title("Hades II").as_deref(), Some("Hades II"));
        assert_eq!(clean_title("Game.exe"), None);
        assert_eq!(clean_title("launcher.exe"), None);
        assert_eq!(clean_title("Win64"), None);
        assert_eq!(clean_title("Cyberpunk 2077").as_deref(), Some("Cyberpunk 2077"));
    }

    #[test]
    fn candidates_put_the_players_names_first_without_repeats() {
        let identity = Identity {
            association: Some("Hollow Knight".into()),
            name: "hollow knight".into(),
            product_name: Some("Hollow Knight: Silksong".into()),
            exe: Some(r"D:\Games\HK\hollow_knight.exe".into()),
            folder: Some(r"D:\Games\Team Cherry Collection".into()),
            rom: None,
        };
        assert_eq!(title_candidates(&identity), ["Hollow Knight", "Hollow Knight: Silksong", "Team Cherry Collection"]);
        let bare = Identity { name: "Launcher".into(), exe: Some("Game.exe".into()), folder: Some(r"D:\Games\Outer Wilds".into()), ..Default::default() };
        assert_eq!(title_candidates(&bare), ["Outer Wilds"]);
    }

    #[test]
    fn pages_are_rebuilt_when_their_inputs_change_or_they_age() {
        let names = vec!["Celeste".to_string()];
        let steam = GameAssociation::steam(504230, "Celeste".into(), None);
        let print = fingerprint(&names, None, "italian");
        assert_ne!(print, fingerprint(&names, Some(&steam), "italian"));
        assert_ne!(print, fingerprint(&names, None, "english"));
        assert_ne!(print, fingerprint(&["Celeste Classic".to_string()], None, "italian"));
        let incomplete = LocalPage { fingerprint: print.clone(), page: json!({"description": "d"}), at: 1_000 };
        assert!(incomplete.fresh(&print, 1_000 + 60));
        assert!(!incomplete.fresh(&print, 1_000 + RETRY_INCOMPLETE + 1));
        assert!(!incomplete.fresh("other", 1_000));
        assert!(is_local("custom:linked-game-abc") && is_local("custom:emu-x") && !is_local("custom:app-x") && !is_local("steam:1"));
    }

    #[test]
    fn associated_pages_require_the_current_catalog_entry_and_resolution_version() {
        let selected = GameAssociation::steam(100, "Fixture".into(), None);
        let other = GameAssociation::steam(200, "Fixture".into(), None);
        let mut page = LocalPage { fingerprint: "v1|english|steam:100:|Fixture".into(), ..Default::default() };
        assert!(!page.matches_association(Some(&selected)));
        page.fingerprint = fingerprint(&["Fixture".into()], Some(&selected), "english");
        assert!(page.matches_association(Some(&selected)));
        assert!(!page.matches_association(Some(&other)));
        assert!(!page.matches_association(None));
    }

    #[test]
    fn steam_services_are_hidden_for_games_of_other_stores() {
        let mut page = json!({"features": ["Single-player", "Steam Cloud", "Achievements", "Full controller support",
            "Carte collezionabili di Steam", "Remote Play Together", "Condivisione familiare", "Steam Workshop", "Online Co-op"]});
        hide_steam_services(&mut page, true);
        assert_eq!(page["features"], json!(["Single-player", "Full controller support", "Online Co-op"]));
        // Another store's own achievements and cloud saves stay.
        let mut gog = json!({"features": ["Achievements", "Cloud saves", "Overlay"]});
        hide_steam_services(&mut gog, false);
        assert_eq!(gog["features"], json!(["Achievements", "Cloud saves", "Overlay"]));
        // A page kept in cache.json says where its features came from.
        assert!(features_from_steam(&json!({"metadataSources": {"features": "steam"}})));
        assert!(features_from_steam(&json!({"metadataSources": {"features": "association"}, "association": {"source": "steam"}})));
        assert!(!features_from_steam(&json!({"metadataSources": {"features": "association"}, "association": {"source": "igdb"}})));
        assert!(!features_from_steam(&json!({"metadataSources": {"features": "gog"}})));
        let mut none = json!({"description": "d"});
        hide_steam_services(&mut none, true);
        assert_eq!(none, json!({"description": "d"}));
    }

    #[test]
    fn a_new_association_replaces_every_media_field_of_the_previous_one() {
        // The page built for the previous association is not this association's.
        let old = GameAssociation::steam(4455590, "RUNTIME".into(), None);
        let new = GameAssociation { source: AssociationSource::Launchbox, id: 0, key: Some("11542".into()), title: "Forza Horizon".into(), year: Some(2012) };
        let names = vec!["Forza Horizon".to_string()];
        let kept = LocalPage { fingerprint: fingerprint(&names, Some(&old), "italian"), page: json!({"trailer": "old"}), at: 10 };
        assert!(!kept.matches_association(Some(&new)));
        assert!(!kept.fresh(&fingerprint(&names, Some(&new), "italian"), 11));
        // A page from before associations had their own version is rebuilt too.
        let legacy = LocalPage { fingerprint: "v1|italian|launchbox:0:11542|Forza Horizon|forza|runtime".into(), ..Default::default() };
        assert!(!legacy.matches_association(Some(&new)));
        // The new page holds only what the new association and its fallbacks have: nothing is
        // merged with the previous page, and a field nobody has stays empty.
        let page = merge(&[
            (Association, json!({"description": "LaunchBox text", "background": ["https://lb/bg"], "screenshots": []})),
            (Igdb, json!({"screenshots": ["https://igdb/1", "https://igdb/2"], "background": ["https://igdb/bg"]})),
            (Ign, json!({"trailer": "https://ign/launch.mp4", "videos": [{"url": "https://ign/launch.mp4"}], "screenshots": ["https://ign/1"]})),
            (Launchbox, json!({"trailer": "https://www.youtube.com/watch?v=x", "videos": [{"url": "https://www.youtube.com/watch?v=x"}]})),
        ]);
        assert_eq!(page["background"], json!(["https://lb/bg"]));
        assert_eq!(page["screenshots"], json!(["https://igdb/1", "https://igdb/2"]));
        assert_eq!(page["trailer"], "https://ign/launch.mp4");
        assert_eq!(page["videos"], json!([{"url": "https://ign/launch.mp4"}]));
        assert_eq!(page["metadataSources"]["screenshots"], "igdb");
        assert_eq!(page["metadataSources"]["videos"], "ign");
        assert!(merge(&[(Association, json!({"description": "d"}))]).get("trailer").is_none());
    }

    #[test]
    fn a_store_games_page_takes_the_associations_media_where_it_has_any() {
        let native = json!({"screenshots": ["old/1"], "trailer": "old/t", "videos": [{"url": "old/t"}, {"url": "old/2"}]});
        let mut page = native.clone();
        take_media(&mut page, &json!({"screenshots": ["new/1"], "trailer": "new/t"}));
        assert_eq!(page["screenshots"], json!(["new/1"]));
        assert_eq!(page["trailer"], "new/t");
        // The previous videos don't stay beside the new trailer.
        assert!(page["videos"].is_null());
        let mut page = native.clone();
        take_media(&mut page, &json!({"description": "text only", "screenshots": []}));
        assert_eq!(page, native);
    }

    #[test]
    fn missing_media_falls_through_igdb_ign_and_launchbox_independently() {
        let page = merge(&[
            (Steam, json!({"description": "Store text"})),
            (Igdb, json!({"screenshots": ["https://igdb/shot"]})),
            (Ign, json!({"trailer": "https://ign/video"})),
            (Launchbox, json!({"background": "https://launchbox/background", "screenshots": ["https://launchbox/shot"]})),
        ]);
        assert_eq!(page["screenshots"], json!(["https://igdb/shot"]));
        assert_eq!(page["trailer"], "https://ign/video");
        assert_eq!(page["background"], "https://launchbox/background");
    }
}
