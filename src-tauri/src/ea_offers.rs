//! EA's own install-check data for the offers on the signed-in account.
//!
//! The EA app decides whether a game is installed from two catalogue strings per offer,
//! `installCheckOverride` and `executePathOverride`, usually written as a registry reference
//! followed by a relative path: `[HKEY_LOCAL_MACHINE\SOFTWARE\Studio\Game\Install Dir]Game.exe`.
//! Aster's main scan reads the uninstall entries the EA installer writes. Those go missing after a
//! Windows reinstall, a restored drive or a "Locate game" in the EA app, while the game's own
//! registry key is still there. This module keeps the catalogue strings on disk after each library
//! sync, so the offline scan can resolve them the same way the EA app does, and it records the
//! exact content ID behind each offer ID so installed and owned copies pair without guessing from
//! titles. The same request brings the version of each offer's live download, which the update
//! panel compares with the version in the game's installer manifest (launcher_updates.rs), as
//! Maxima does since its PR #30 «Installed game version info».
//!
//! Ported from Maxima (https://github.com/ArmchairDevelopers/Maxima, GPL-3.0), by the
//! ArmchairDevelopers contributors: the `getLegacyCatalogDefs` query fields
//! (maxima-lib/src/core/graphql/getLegacyCatalogDefs.gql), the installed check in
//! maxima-lib/src/core/library.rs and the bracketed registry paths in
//! maxima-lib/src/util/registry.rs. Changes from the original: only the fields needed for the check
//! are requested, both registry views and both hives are read instead of the 64-bit machine hive
//! only, relative parts may not leave the install folder, games kept in a Steam library or an Epic
//! folder are left to those stores, and nothing is written to the registry.

use crate::model::{Game, Launch};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf, Prefix};

const SERVICE: &str = "https://service-aggregation-layer.juno.ea.com/graphql";
const FILE: &str = "ea-offers.json";
/// Offers per request. Large accounts are split so one oversized answer can't fail the rest.
const CHUNK: usize = 60;
const MAX_OFFERS: usize = 4096;
const MAX_TEXT: usize = 1024;
const MAX_XML_SIZE: u64 = 512 * 1024;
const QUERY: &str = "query getLegacyCatalogDefs($offerIds:[String!]!,$locale:Locale){legacyOffers(offerIds:$offerIds,locale:$locale){offerId:id contentId displayType executePathOverride installCheckOverride downloads{downloadType version gameVersion}}}";
const MAX_VERSION: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Offer {
    pub offer: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub install_check: Option<String>,
    #[serde(default)]
    pub execute_path: Option<String>,
    /// The build EA serves now: the version of the offer's live download, and the game version
    /// it names when the two differ. Compared with the installed manifest to show an update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_game: Option<String>,
}

fn path() -> PathBuf {
    crate::paths::get().cache().join(FILE)
}

pub(crate) fn load() -> Vec<Offer> {
    std::fs::read(path())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<Offer>>(&bytes).ok())
        .map(|mut offers| {
            offers.retain(|offer| valid_offer(&offer.offer));
            offers.truncate(MAX_OFFERS);
            offers
        })
        .unwrap_or_default()
}

fn save(offers: &[Offer]) {
    let target = path();
    let Ok(bytes) = serde_json::to_vec(offers) else { return };
    if let Some(dir) = target.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let temp = target.with_extension("json.tmp");
    if std::fs::write(&temp, bytes).is_ok() && std::fs::rename(&temp, &target).is_err() {
        let _ = std::fs::remove_file(&temp);
    }
}

pub(crate) fn forget() {
    let _ = std::fs::remove_file(path());
}

fn valid_offer(id: &str) -> bool {
    crate::ea_library::valid_offer(id)
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty() && text.len() <= MAX_TEXT && !text.chars().any(char::is_control))
        .map(str::to_owned)
}

/// Reads one `legacyOffers` answer. Rows that aren't full games or carry a malformed ID are
/// skipped; an answer with errors and no data is refused as a whole.
fn read_offers(data: &Value, titles: &std::collections::HashMap<String, String>) -> Result<Vec<Offer>, ()> {
    let rows = data.pointer("/data/legacyOffers").and_then(Value::as_array).ok_or(())?;
    Ok(rows
        .iter()
        .filter(|row| row["displayType"].as_str().map_or(true, |kind| kind.eq_ignore_ascii_case("FullGame")))
        .filter_map(|row| {
            let offer = text(&row["offerId"]).filter(|id| valid_offer(id))?;
            let (latest, latest_game) = live_download(&row["downloads"]);
            Some(Offer {
                title: titles.get(&offer).cloned().unwrap_or_default(),
                content: text(&row["contentId"]).filter(|id| valid_offer(id)),
                install_check: text(&row["installCheckOverride"]),
                execute_path: text(&row["executePathOverride"]),
                latest,
                latest_game,
                offer,
            })
        })
        .collect())
}

fn version_text(value: &Value) -> Option<String> {
    text(value).filter(|version| version.len() <= MAX_VERSION)
}

/// The download the EA app installs: the only one listed, otherwise the one marked LIVE, the
/// same choice Maxima makes (maxima-ui get_games.rs). Nothing when EA lists no such download.
fn live_download(downloads: &Value) -> (Option<String>, Option<String>) {
    let rows = downloads.as_array().map(Vec::as_slice).unwrap_or_default();
    let row = if rows.len() == 1 {
        rows.first()
    } else {
        rows.iter().find(|row| row["downloadType"].as_str().is_some_and(|kind| kind.eq_ignore_ascii_case("LIVE")))
    };
    let Some(row) = row else { return (None, None) };
    (version_text(&row["version"]), version_text(&row["gameVersion"]))
}

/// The version an EA installer manifest records: `buildMetaData/gameVersion@version` in the
/// current format, the root's `gameVersion` attribute in the older one (as Maxima reads them in
/// maxima-lib/src/core/manifest/dip.rs and pre_dip.rs).
fn manifest_version(text: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')).ok()?;
    let root = doc.root_element();
    let current = root
        .children()
        .filter(|node| node.has_tag_name("buildMetaData"))
        .flat_map(|node| node.children())
        .find(|node| node.has_tag_name("gameVersion"))
        .and_then(|node| node.attribute("version"));
    current
        .or_else(|| root.attribute("gameVersion"))
        .map(str::trim)
        .filter(|version| !version.is_empty() && version.len() <= MAX_VERSION && !version.chars().any(char::is_control))
        .map(str::to_owned)
}

fn read_manifest(root: &Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(root.join("__Installer").join("installerdata.xml"))
        .ok()?
        .take(MAX_XML_SIZE + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= MAX_XML_SIZE).then_some(text)
}

/// Every content ID of the EA game in `root`: the EA app names the game's licence after one of them.
pub(crate) fn content_ids(root: &Path) -> Vec<String> {
    let Some(text) = read_manifest(root) else { return Vec::new() };
    let Ok(doc) = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')) else { return Vec::new() };
    let mut ids: Vec<String> = Vec::new();
    for id in doc.descendants().filter(|node| node.has_tag_name("contentID")).filter_map(|node| node.text()).map(str::trim) {
        if ids.len() < 16 && id.len() <= 64 && !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            && !ids.iter().any(|known| known == id) { ids.push(id.to_owned()); }
    }
    ids
}

/// The installed version of an EA game in `root`: its installer manifest first, then the
/// `Version` value the installer writes next to the install folder in the game's registry key.
pub(crate) fn installed_version(root: &Path, offer: Option<&Offer>) -> Option<String> {
    installed_version_with(root, offer, &read_value)
}

fn installed_version_with(root: &Path, offer: Option<&Offer>, read: &dyn Fn(&str, &str, &str) -> Option<String>) -> Option<String> {
    read_manifest(root).as_deref().and_then(manifest_version).or_else(|| {
        let (hive, key, _, _) = split_reference(offer?.install_check.as_deref()?)?;
        let version = read(hive, key, "Version")?;
        let version = version.trim();
        (version.len() <= MAX_VERSION && version.bytes().any(|b| b.is_ascii_digit())
            && version.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')))
            .then(|| version.to_owned())
    })
}

/// Dotted numbers compared part by part, trailing zeros ignored ("1.2" is "1.2.0.0").
fn numbers(version: &str) -> Option<Vec<u64>> {
    let mut parts: Vec<u64> = version
        .trim()
        .split(['.', ','])
        .map(|part| part.trim())
        .map(|part| if part.bytes().all(|b| b.is_ascii_digit()) { part.parse().ok() } else { None })
        .collect::<Option<_>>()?;
    while parts.len() > 1 && parts.last() == Some(&0) {
        parts.pop();
    }
    Some(parts)
}

fn same_version(a: &str, b: &str) -> bool {
    match (numbers(a), numbers(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a.trim().eq_ignore_ascii_case(b.trim()),
    }
}

/// The version to show as an update, or None when nothing says the installed copy is behind.
///
/// An update is reported only when the comparison means something: the installed version and the
/// one EA serves are both dotted numbers and the installed one is lower. Versions that are words,
/// dates with letters or build tags can only be told apart, not ordered, and "different" is not
/// "older": those never produce an update. EA lists a download version and sometimes a separate
/// game version, and a manifest may carry either, so the copy must be older than both when both
/// are numbers. A copy newer than EA's (a beta branch) is never offered the older build.
fn update_from(installed: &str, offer: &Offer) -> Option<String> {
    let latest = offer.latest.as_deref()?;
    let game = offer.latest_game.as_deref();
    if same_version(installed, latest) || game.is_some_and(|game| same_version(installed, game)) {
        return None;
    }
    let have = numbers(installed)?;
    if have >= numbers(latest)? {
        return None;
    }
    if game.and_then(numbers).is_some_and(|game| have >= game) {
        return None;
    }
    Some(latest.to_owned())
}

/// Whether an update that started from the version `start` has arrived, given the version
/// installed now: the manifest changed and the copy is no longer behind what EA serves. A change
/// to a version that can't be ordered counts as arrived, because the EA app rewrote the manifest
/// and nothing says more is due; a change to a build still behind (a first patch of several)
/// does not.
pub(crate) fn reached(installed: &str, start: &str, offer: Option<&Offer>) -> bool {
    if same_version(installed, start) {
        return false;
    }
    offer.map_or(true, |offer| update_from(installed, offer).is_none())
}

/// The catalogue entry for an installed game, by the content ID or the offer ID it carries.
pub(crate) fn offer_of<'a>(offers: &'a [Offer], id: &str) -> Option<&'a Offer> {
    offers.iter().find(|offer| offer.offer.eq_ignore_ascii_case(id))
        .or_else(|| offers.iter().find(|offer| offer.content.as_deref().is_some_and(|content| content.eq_ignore_ascii_case(id))))
}

/// The installed version and the newer one EA serves, for a game installed by the EA app.
pub(crate) fn available_update(game: &Game, offers: &[Offer]) -> Option<(String, String)> {
    let offer = offer_of(offers, &game.source_id)?;
    let root = Path::new(game.install_dir.as_deref()?);
    let installed = installed_version(root, Some(offer))?;
    let latest = update_from(&installed, offer)?;
    Some((installed, latest))
}

/// Called after a successful library sync with the token it used. Best effort: a refused or
/// failed request keeps the previous file, so the offline scan never loses games it could see.
pub(crate) async fn refresh(token: &str, owned: &[Game]) {
    let titles: std::collections::HashMap<String, String> = owned
        .iter()
        .filter(|game| valid_offer(&game.source_id))
        .take(MAX_OFFERS)
        .map(|game| (game.source_id.clone(), game.name.clone()))
        .collect();
    if titles.is_empty() {
        return;
    }
    let Ok(http) = crate::external_stores::client() else { return };
    let ids: Vec<&String> = titles.keys().collect();
    let mut offers = Vec::new();
    for chunk in ids.chunks(CHUNK) {
        let request = http.post(SERVICE).bearer_auth(token).json(&json!({
            "operationName": "getLegacyCatalogDefs",
            "query": QUERY,
            "variables": {"offerIds": chunk, "locale": "en"},
        }));
        match crate::external_stores::json(request).await.ok().and_then(|data| read_offers(&data, &titles).ok()) {
            Some(rows) => offers.extend(rows),
            None => {
                crate::log::warn("EA install-check data unavailable; keeping the previous copy");
                return;
            }
        }
    }
    offers.sort_by(|a, b| a.offer.cmp(&b.offer));
    offers.dedup_by(|a, b| a.offer == b.offer);
    save(&offers);
}

/// The EA content ID behind an offer ID, when the catalogue named one.
pub(crate) fn content_for(offers: &[Offer], offer: &str) -> Option<String> {
    offers.iter().find(|item| item.offer == offer).and_then(|item| item.content.clone())
}

/// The offer ID whose catalogue entry names this content ID.
pub(crate) fn offer_for(offers: &[Offer], content: &str) -> Option<String> {
    offers
        .iter()
        .find(|item| item.content.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(content)))
        .map(|item| item.offer.clone())
}

fn local_path(value: &str) -> Option<PathBuf> {
    let path = PathBuf::from(value.trim().trim_matches('"'));
    match path.components().next() {
        Some(Component::Prefix(prefix))
            if path.is_absolute() && matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) =>
        {
            Some(path)
        }
        _ => None,
    }
}

/// A relative part made only of plain names, so it can't climb out of the folder.
fn relative(text: &str) -> Option<PathBuf> {
    let text = text.trim().trim_start_matches(['\\', '/']);
    let path = PathBuf::from(text.replace('/', "\\"));
    path.components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
        .then_some(path)
}

/// Splits `[HIVE\Key\Path\Value]rest` into its registry reference and the relative part.
fn split_reference(text: &str) -> Option<(&str, &str, &str, &str)> {
    let inner = text.trim().strip_prefix('[')?;
    let (reference, rest) = inner.split_once(']')?;
    let (hive, key) = reference.split_once('\\')?;
    let (key, value) = key.rsplit_once('\\')?;
    if key.is_empty() || value.is_empty() {
        return None;
    }
    Some((hive, key, value, rest))
}

#[cfg(windows)]
fn read_value(hive: &str, key: &str, value: &str) -> Option<String> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    let hive = match hive.to_ascii_uppercase().as_str() {
        "HKEY_LOCAL_MACHINE" | "HKLM" => HKEY_LOCAL_MACHINE,
        "HKEY_CURRENT_USER" | "HKCU" => HKEY_CURRENT_USER,
        _ => return None,
    };
    // The EA installer writes through the 32-bit view; a few newer titles use the native one.
    [KEY_WOW64_32KEY, KEY_WOW64_64KEY].into_iter().find_map(|view| {
        winreg::RegKey::predef(hive)
            .open_subkey_with_flags(key, KEY_READ | view)
            .ok()?
            .get_value::<String, _>(value)
            .ok()
            .filter(|text| !text.trim().is_empty() && text.len() <= 4096)
    })
}

#[cfg(not(windows))]
fn read_value(_: &str, _: &str, _: &str) -> Option<String> {
    None
}

/// Resolves a catalogue path into the folder named by its registry reference and the full path.
fn resolve_with(text: &str, read: &dyn Fn(&str, &str, &str) -> Option<String>) -> Option<(PathBuf, PathBuf)> {
    let (hive, key, value, rest) = split_reference(text)?;
    let base = local_path(&read(hive, key, value)?)?;
    let full = base.join(relative(rest)?);
    Some((base, full))
}

fn excluded(root: &Path) -> bool {
    // An EA game bought on Steam or Epic is that store's install: it is already listed there.
    root.components().any(|part| part.as_os_str().eq_ignore_ascii_case("steamapps")) || root.join(".egstore").is_dir()
}

/// The content ID and launcher candidates from the game's own installer manifest.
fn manifest(root: &Path) -> Option<(Option<String>, Vec<String>)> {
    use std::io::Read;
    let file = root.join("__Installer").join("installerdata.xml");
    let mut text = String::new();
    std::fs::File::open(file).ok()?.take(MAX_XML_SIZE + 1).read_to_string(&mut text).ok()?;
    if text.len() as u64 > MAX_XML_SIZE {
        return None;
    }
    let doc = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')).ok()?;
    let content = doc
        .descendants()
        .filter(|node| node.has_tag_name("contentID"))
        .filter_map(|node| node.text())
        .map(str::trim)
        .find(|id| valid_offer(id))
        .map(str::to_owned);
    let flagged = |launcher: roxmltree::Node, name: &str| {
        launcher.children().any(|child| {
            child.has_tag_name(name) && child.text().is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
        })
    };
    let candidates = doc
        .descendants()
        .filter(|node| {
            node.has_tag_name("filePath")
                && node.parent().is_some_and(|p| p.has_tag_name("launcher") && !flagged(p, "trial") && !flagged(p, "hidden"))
        })
        .filter_map(|node| node.text())
        .map(str::trim)
        .filter_map(|path| if path.starts_with('[') { path.split_once(']').map(|(_, p)| p) } else { Some(path) })
        .filter(|path| !path.to_ascii_lowercase().contains("trial"))
        .take(12)
        .map(str::to_owned)
        .collect();
    Some((content, candidates))
}

fn executable_under(root: &Path, path: &Path) -> Option<PathBuf> {
    let path = path.canonicalize().ok()?;
    (path.starts_with(root) && path.is_file() && path.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")))
        .then_some(path)
}

#[derive(Debug)]
enum Check {
    Missing,
    Partial,
    Ready(Game),
}

fn check(offer: &Offer, read: &dyn Fn(&str, &str, &str) -> Option<String>) -> Check {
    let Some((base, marker)) = offer.install_check.as_deref().and_then(|text| resolve_with(text, read)) else {
        return Check::Missing;
    };
    let Ok(root) = base.canonicalize() else { return Check::Missing };
    if !marker.exists() || excluded(&root) {
        return Check::Missing;
    }
    let (content, candidates) = manifest(&root).unwrap_or_default();
    let exe = offer
        .execute_path
        .as_deref()
        .and_then(|text| resolve_with(text, read))
        .and_then(|(_, path)| executable_under(&root, &path))
        .or_else(|| {
            candidates
                .iter()
                .filter_map(|candidate| executable_under(&root, &root.join(relative(candidate)?)))
                .next()
        });
    let Some(exe) = exe else { return Check::Partial };
    let id = content.or_else(|| offer.content.clone()).unwrap_or_else(|| offer.offer.clone());
    let title = offer.title.trim().replace(['™', '®'], "");
    if title.is_empty() || !valid_offer(&id) {
        return Check::Partial;
    }
    let launch = Launch::Uri { uri: format!("origin2://game/launch/?offerIds={}", id.replace(':', "%3A")) };
    let mut game = Game::new("ea", &id, title, launch);
    game.install_dir = Some(crate::library::real_path(&root.to_string_lossy()));
    game.exe_names.extend(crate::model::exe_name(&exe.to_string_lossy()));
    Check::Ready(game)
}

/// Installed games the EA catalogue's own check finds, for the offline library scan.
pub(crate) fn installed_games() -> Vec<Game> {
    load()
        .iter()
        .filter_map(|offer| match check(offer, &read_value) {
            Check::Ready(game) => Some(game),
            _ => None,
        })
        .collect()
}

/// The catalogue's view of one ID (offer or content): `Some(true)` installed, `Some(false)`
/// folder present without its executable, `None` when the catalogue doesn't place it.
pub(crate) fn install_state(id: &str) -> Option<bool> {
    let offers = load();
    let mut partial = false;
    for offer in offers.iter().filter(|offer| {
        offer.offer.eq_ignore_ascii_case(id) || offer.content.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(id))
    }) {
        match check(offer, &read_value) {
            Check::Ready(_) => return Some(true),
            Check::Partial => partial = true,
            Check::Missing => {}
        }
    }
    partial.then_some(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn reads_catalogue_rows_and_skips_extras_and_bad_ids() {
        let titles = HashMap::from([("Origin.OFR.50.0001".to_string(), "Example".to_string())]);
        let data = json!({"data":{"legacyOffers":[
            {"offerId":"Origin.OFR.50.0001","contentId":"1234","displayType":"FullGame",
             "installCheckOverride":"[HKEY_LOCAL_MACHINE\\SOFTWARE\\Studio\\Game\\Install Dir]__Installer\\installerdata.xml",
             "executePathOverride":null},
            {"offerId":"Origin.OFR.50.0002","displayType":"Addon"},
            {"offerId":"../escape","displayType":"FullGame"}
        ]}});
        let rows = read_offers(&data, &titles).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Example");
        assert_eq!(rows[0].content.as_deref(), Some("1234"));
        assert!(rows[0].execute_path.is_none());
        assert!(read_offers(&json!({"errors":[{}]}), &titles).is_err());
        assert_eq!(offer_for(&rows, "1234").as_deref(), Some("Origin.OFR.50.0001"));
        assert_eq!(content_for(&rows, "Origin.OFR.50.0001").as_deref(), Some("1234"));
    }

    #[test]
    fn registry_references_stay_inside_the_install_folder() {
        assert_eq!(
            split_reference(r"[HKEY_LOCAL_MACHINE\SOFTWARE\Studio\Game\Install Dir]bin\game.exe"),
            Some(("HKEY_LOCAL_MACHINE", r"SOFTWARE\Studio\Game", "Install Dir", r"bin\game.exe"))
        );
        assert!(split_reference(r"C:\Games\game.exe").is_none());
        assert!(split_reference(r"[HKEY_LOCAL_MACHINE\Install Dir]game.exe").is_none());
        assert!(relative(r"..\..\Windows\system32\cmd.exe").is_none());
        assert!(relative(r"\bin/game.exe").is_some());
        let read = |_: &str, _: &str, _: &str| Some(r"\\server\share\Game".to_string());
        assert!(resolve_with(r"[HKEY_LOCAL_MACHINE\SOFTWARE\S\G\Install Dir]game.exe", &read).is_none());
    }

    #[test]
    fn finds_a_game_whose_uninstall_entry_is_gone() {
        use std::fs;
        let root = std::env::temp_dir().join(format!("aster-ea-offer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("__Installer")).unwrap();
        let dir = root.to_string_lossy().into_owned();
        let read = move |hive: &str, key: &str, value: &str| {
            (hive == "HKEY_LOCAL_MACHINE" && key == r"SOFTWARE\Studio\Game" && value == "Install Dir").then(|| dir.clone())
        };
        let offer = Offer {
            offer: "Origin.OFR.50.0001".into(),
            content: Some("1234".into()),
            title: "Example™".into(),
            install_check: Some(r"[HKEY_LOCAL_MACHINE\SOFTWARE\Studio\Game\Install Dir]__Installer\installerdata.xml".into()),
            execute_path: None,
            ..Default::default()
        };
        assert!(matches!(check(&offer, &read), Check::Missing));
        fs::write(
            root.join("__Installer").join("installerdata.xml"),
            r#"<DiPManifest><contentIDs><contentID>1234</contentID></contentIDs><runtime><launcher><filePath>[HKEY_LOCAL_MACHINE\SOFTWARE\Studio\Game\Install Dir]Game.exe</filePath></launcher></runtime></DiPManifest>"#,
        )
        .unwrap();
        assert!(matches!(check(&offer, &read), Check::Partial));
        fs::write(root.join("Game.exe"), b"test").unwrap();
        let Check::Ready(game) = check(&offer, &read) else { panic!("expected an installed game") };
        assert_eq!(game.id, "ea:1234");
        assert_eq!(game.name, "Example");
        fs::create_dir(root.join(".egstore")).unwrap();
        assert!(matches!(check(&offer, &read), Check::Missing));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn reads_the_live_download_and_the_installed_manifest_version() {
        let one = json!([{"downloadType":"LIVE","version":"1.0.3.12","gameVersion":"1.0.3"}]);
        assert_eq!(live_download(&one), (Some("1.0.3.12".into()), Some("1.0.3".into())));
        let several = json!([{"downloadType":"PRELOAD","version":"2.0"},{"downloadType":"LIVE","version":"1.9","gameVersion":null}]);
        assert_eq!(live_download(&several), (Some("1.9".into()), None));
        assert_eq!(live_download(&json!([{"downloadType":"PRELOAD","version":"2.0"},{"downloadType":"BETA","version":"2.1"}])), (None, None));
        assert_eq!(live_download(&Value::Null), (None, None));

        let dip = r#"<DiPManifest version="4.0"><buildMetaData><gameVersion version="1.0.3.12"/></buildMetaData><contentIDs><contentID>1234</contentID></contentIDs></DiPManifest>"#;
        assert_eq!(manifest_version(dip).as_deref(), Some("1.0.3.12"));
        let older = r#"<game gameVersion="1.0.2.0" manifestVersion="3.0"><contentIDs><contentID>1234</contentID></contentIDs></game>"#;
        assert_eq!(manifest_version(older).as_deref(), Some("1.0.2.0"));
        assert_eq!(manifest_version("<game><contentIDs/></game>"), None);
    }

    #[test]
    fn offers_an_update_only_for_an_older_install() {
        let offer = Offer { offer: "Origin.OFR.50.0001".into(), latest: Some("1.0.3.12".into()), latest_game: Some("1.0.3".into()), ..Default::default() };
        assert_eq!(update_from("1.0.2.0", &offer).as_deref(), Some("1.0.3.12"));
        assert_eq!(update_from("1.0.3.12", &offer), None);
        assert_eq!(update_from("1.0.3.0", &offer), None);
        assert_eq!(update_from("1.1.0", &offer), None);
        assert_eq!(update_from("1.0", &Offer::default()), None);
    }

    #[test]
    fn versions_that_cannot_be_ordered_never_invent_an_update() {
        let serves = |latest: &str, game: Option<&str>| Offer {
            offer: "Origin.OFR.50.0001".into(),
            latest: Some(latest.into()),
            latest_game: game.map(str::to_owned),
            ..Default::default()
        };
        // Words and tags: equal or different, there is no telling which is newer.
        let named = serves("Season 4", None);
        assert_eq!(update_from("season 4", &named), None);
        assert_eq!(update_from("Season 3", &named), None);
        assert_eq!(update_from("1.0.0.0", &named), None);
        let tagged = serves("1.0.71.21316-retail", None);
        assert_eq!(update_from("1.0.70.20000", &tagged), None);
        assert_eq!(update_from("1.0.70.20000-retail", &tagged), None);
        assert_eq!(update_from("r358912", &serves("r360001", None)), None);
        assert_eq!(update_from("+1.0", &serves("2.0", None)), None);
        assert_eq!(update_from("", &serves("2.0", None)), None);
        // Four-part builds as EA manifests write them.
        let sims = serves("1.108.335.1020", None);
        assert_eq!(update_from("1.107.151.1020", &sims).as_deref(), Some("1.108.335.1020"));
        assert_eq!(update_from("1.108.335.1020", &sims), None);
        assert_eq!(update_from("1.109.185.1030", &sims), None);
        // Compared as numbers, not as text: 10 is after 9.
        assert_eq!(update_from("1.9.0.0", &serves("1.10.0.0", None)).as_deref(), Some("1.10.0.0"));
        assert_eq!(update_from("1.10.0.0", &serves("1.9.0.0", None)), None);
        // The download and the game are numbered apart: the copy must be behind both.
        let apart = serves("358.0.1", Some("1.0.82.99"));
        assert_eq!(update_from("1.0.80.0", &apart).as_deref(), Some("358.0.1"));
        assert_eq!(update_from("1.0.82.99", &apart), None);
        assert_eq!(update_from("1.0.83.0", &apart), None);
        // A game version that is a word doesn't stop a comparison the download version allows.
        assert_eq!(update_from("2.0.0.28384", &serves("2.0.1.30112", Some("Title Update 7"))).as_deref(), Some("2.0.1.30112"));
    }

    #[test]
    fn an_update_has_arrived_when_the_copy_is_no_longer_behind() {
        let offer = Offer { offer: "Origin.OFR.50.0001".into(), latest: Some("1.108.335.1020".into()), ..Default::default() };
        assert!(!reached("1.107.151.1020", "1.107.151.1020", Some(&offer)));
        // The same build written with a trailing zero is not a change.
        assert!(!reached("1.107.151.1020.0", "1.107.151.1020", Some(&offer)));
        // A first patch of several: still behind.
        assert!(!reached("1.107.200.1020", "1.107.151.1020", Some(&offer)));
        assert!(reached("1.108.335.1020", "1.107.151.1020", Some(&offer)));
        // EA moved on since the catalogue was read.
        assert!(reached("1.109.185.1030", "1.107.151.1020", Some(&offer)));
        // The new manifest names its build in words, or the catalogue is gone: a change is all there is.
        assert!(reached("Season 5", "1.107.151.1020", Some(&offer)));
        assert!(reached("1.0.3", "1.0.2", None));
        assert!(!reached("1.0.2", "1.0.2", None));
    }

    #[test]
    fn the_registry_version_stands_in_for_a_missing_manifest() {
        let root = std::env::temp_dir().join(format!("aster-ea-version-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let offer = Offer {
            offer: "Origin.OFR.50.0001".into(),
            install_check: Some(r"[HKEY_LOCAL_MACHINE\SOFTWARE\Studio\Game\Install Dir]Game.exe".into()),
            ..Default::default()
        };
        let read = |_: &str, key: &str, value: &str| (key == r"SOFTWARE\Studio\Game" && value == "Version").then(|| "1.0.2.0".to_string());
        assert_eq!(installed_version_with(&root, Some(&offer), &read).as_deref(), Some("1.0.2.0"));
        let odd = |_: &str, _: &str, _: &str| Some("not a version!".to_string());
        assert_eq!(installed_version_with(&root, Some(&offer), &odd), None);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
