//! The DLC of an Epic game Aster installed, for the DLC list in its details, the same list GOG
//! and Steam games have.
//!
//! Epic's catalog names a game's DLC (`dlcItemList` when DLC details are asked for, and
//! `mainGameItem` on each DLC); the account's library says which are owned, and the Windows
//! assets which of those have files of their own. One without files is part of the game: owned is
//! installed, as in Epic's launcher.
//!
//! A DLC with files has its own manifest and goes into the game's folder, as Legendary and Epic's
//! launcher put it there. Aster does it as a staged update (store_managed_updates.rs): the game's
//! files are brought into a new copy, checked, the DLC is added beside them, and only then the
//! new copy takes the old one's place. A DLC never replaces a file of the game: if the two
//! disagree about one, nothing is installed. The game's registry row keeps the DLC it holds
//! (`dlcs`), so every later update carries them along.
//!
//! Part of Aster, GPL-3.0-or-later.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::{atomic::AtomicBool, Arc},
};

use futures::StreamExt;
use reqwest::Client;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, State};

use crate::{
    epic_download::{self, Source},
    epic_install::{self, plain_id, CATALOG, LAUNCHER, UNAVAILABLE},
    epic_manifest::{self, Manifest},
    failure::{Code, Failure},
    model::Game,
    store::AppState,
    store_game_operations as operations,
};

const LIBRARY: &str = "https://library-service.live.use1a.on.epicgames.com/library/api/public/items";
const NOT_FOUND: &str = "Game not found — refresh the library";
const NOT_INSTALLABLE: Failure = Failure::fixed(Code::EpicDlcUnavailable, "The DLC couldn't be installed");
/// An available update that is only newer DLC files: the game's own build is current.
const UPDATE_TARGET: &str = "epic-dlc:";
/// Library pages read at most; a page holds up to a few hundred records.
const MAX_PAGES: usize = 100;

/// One DLC of an Epic game, shaped like a Steam one (steam_dlc::Dlc).
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Dlc {
    /// Its catalog item.
    id: String,
    title: String,
    owned: bool,
    installed: bool,
    /// Its page on the Epic Games Store, when the catalog gives one; only for one not owned.
    store_url: Option<String>,
    art: Option<String>,
}

/// A DLC with files for Windows on the account.
#[derive(Debug, Clone, PartialEq)]
struct Asset {
    app: String,
    namespace: String,
    item: String,
    version: String,
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
}

fn assets_of(list: &Value) -> Vec<Asset> {
    list.as_array().into_iter().flatten().filter_map(|asset| {
        let field = |key: &str| text(asset, key).filter(|value| plain_id(value)).map(str::to_owned);
        Some(Asset { app: field("appName")?, namespace: field("namespace")?, item: field("catalogItemId")?,
            version: text(asset, "buildVersion").unwrap_or_default().to_owned() })
    }).collect()
}

async fn assets(http: &Client, token: &str) -> Result<Vec<Asset>, Failure> {
    let list = epic_install::get_json(http.get(format!("{LAUNCHER}/Windows")).bearer_auth(token).query(&[("label", "Live")])).await?;
    if !list.is_array() { return Err(UNAVAILABLE); }
    Ok(assets_of(&list))
}

/// The catalog items of `namespace` on one page of the library, and the next page's cursor.
fn library_page(page: &Value, namespace: &str) -> Option<(Vec<String>, Option<String>)> {
    let items = page.get("records")?.as_array()?.iter()
        .filter(|record| text(record, "namespace") == Some(namespace))
        .filter_map(|record| text(record, "catalogItemId").filter(|id| plain_id(id)).map(str::to_owned)).collect();
    Some((items, page.pointer("/responseMetadata/nextCursor").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_owned)))
}

/// Everything the account owns in the game's namespace. An answer cut short is a failure: half a
/// library would show DLC the player bought as not owned.
async fn owned_items(http: &Client, token: &str, namespace: &str) -> Result<HashSet<String>, Failure> {
    let mut owned = HashSet::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let mut request = http.get(LIBRARY).bearer_auth(token).query(&[("includeMetadata", "true")]);
        if let Some(cursor) = &cursor { request = request.query(&[("cursor", cursor)]); }
        let page = epic_install::request_json(request, UNAVAILABLE).await?;
        let (items, next) = library_page(&page, namespace).ok_or(UNAVAILABLE)?;
        owned.extend(items);
        if next.is_none() { return Ok(owned); }
        if next == cursor { break; }
        cursor = next;
    }
    Err(UNAVAILABLE)
}

async fn catalog_item(http: &Client, token: &str, namespace: &str, item: &str, locale: &str) -> Result<Value, Failure> {
    let request = http.get(format!("{CATALOG}/{namespace}/bulk/items")).bearer_auth(token)
        .query(&[("id", item), ("includeDLCDetails", "true"), ("includeMainGameDetails", "true"), ("country", "US"), ("locale", locale)]);
    let mut data = epic_install::request_json(request, UNAVAILABLE).await?;
    data.get_mut(item).map(Value::take).filter(Value::is_object).ok_or(UNAVAILABLE)
}

fn art_of(item: &Value) -> Option<String> {
    let images = item.get("keyImages")?.as_array()?;
    ["DieselGameBox", "OfferImageWide", "DieselStoreFrontWide", "DieselGameBoxTall", "OfferImageTall", "Thumbnail"].iter()
        .find_map(|kind| images.iter().find(|image| text(image, "type") == Some(kind)))
        .or_else(|| images.first())
        .and_then(|image| text(image, "url")).filter(|url| url.starts_with("https://")).map(str::to_owned)
}

/// The store page the catalog itself names; Epic gives no address for the others.
fn page_of(item: &Value) -> Option<String> {
    let attribute = |key: &str| item.pointer(&format!("/customAttributes/{key}/value")).and_then(Value::as_str);
    let slug = text(item, "productSlug").or_else(|| attribute("com.epicgames.app.productSlug")).or_else(|| attribute("productSlug"))?
        .trim().trim_matches('/').trim_end_matches("/home");
    (!slug.is_empty() && slug.len() < 200 && slug.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_/".contains(&b)))
        .then(|| format!("https://store.epicgames.com/p/{slug}"))
}

/// Epic also lists DLC withdrawn from the store, and builds for other systems only.
fn on_offer(item: &Value) -> bool {
    let releases = item.get("releaseInfo").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let platforms: Vec<&str> = releases.iter().filter_map(|r| r.get("platform")?.as_array()).flatten().filter_map(Value::as_str).collect();
    text(item, "status").is_none_or(|status| status.eq_ignore_ascii_case("ACTIVE"))
        && (platforms.is_empty() || platforms.iter().any(|p| p.starts_with("Win")))
}

/// `recorded` are the DLC in the installed copy's row; `with_files` those with a Windows build.
fn describe(item: &Value, owned: &HashSet<String>, with_files: &HashSet<String>, recorded: &HashSet<String>) -> Option<Dlc> {
    let id = text(item, "id").filter(|id| plain_id(id))?.to_owned();
    let in_copy = recorded.contains(&id);
    let has = in_copy || owned.contains(&id) || with_files.contains(&id);
    if !has && !on_offer(item) { return None; }
    Some(Dlc {
        title: text(item, "title")?.to_owned(),
        owned: has,
        installed: in_copy || (has && !with_files.contains(&id)),
        store_url: if has { None } else { page_of(item) },
        art: art_of(item),
        id,
    })
}

fn recorded(row: &Value) -> HashSet<String> {
    row.get("dlcs").and_then(Value::as_object).into_iter().flatten().map(|(id, _)| id.clone()).collect()
}

fn is_dlc_of(item: &Value, game: &str) -> bool {
    item.pointer("/mainGameItem/id").and_then(Value::as_str) == Some(game)
        || item.get("mainGameItemList").and_then(Value::as_array).is_some_and(|list| list.iter().any(|main| text(main, "id") == Some(game)))
}

async fn list(state: &AppState, row: &Value, locale: &str) -> Result<Vec<Dlc>, Failure> {
    let (Some(namespace), Some(game)) = (text(row, "namespace").filter(|v| plain_id(v)), text(row, "catalog_item_id").filter(|v| plain_id(v)))
        else { return Ok(Vec::new()) };
    let (token, _, _) = crate::external_stores::epic_account(state).await?;
    let http = epic_install::http()?;
    let (base, owned, assets) = tokio::try_join!(
        catalog_item(&http, &token, namespace, game, locale), owned_items(&http, &token, namespace), assets(&http, &token))?;
    let mut items: Vec<Value> = base.get("dlcItemList").and_then(Value::as_array).cloned().unwrap_or_default();
    let known: HashSet<String> = items.iter().filter_map(|item| text(item, "id")).map(str::to_owned).collect();
    let with_files: HashSet<String> = assets.into_iter().filter(|asset| asset.namespace == namespace).map(|asset| asset.item).collect();
    // What the account has in the game's namespace beyond that list: each item says itself
    // whether it belongs to this game.
    let mut others: Vec<String> = owned.iter().chain(&with_files).filter(|id| *id != game && !known.contains(*id)).cloned().collect();
    others.sort();
    others.dedup();
    others.truncate(200);
    let (http, token) = (&http, token.as_str());
    let found: Vec<Option<Value>> = futures::stream::iter(others.into_iter()
        .map(|id| async move { catalog_item(http, token, namespace, &id, locale).await.ok() })).buffered(8).collect().await;
    items.extend(found.into_iter().flatten().filter(|item| is_dlc_of(item, game)));
    let recorded = recorded(row);
    let mut seen = HashSet::new();
    let mut dlcs: Vec<Dlc> = items.iter().filter_map(|item| describe(item, &owned, &with_files, &recorded))
        .filter(|dlc| seen.insert(dlc.id.clone())).collect();
    dlcs.sort_by_key(|dlc| if dlc.installed { 0 } else if dlc.owned { 1 } else { 2 });
    Ok(dlcs)
}

fn installed(app: &AppHandle, state: &AppState, id: &str) -> Option<(Game, Value)> {
    let game = crate::find_game(state, id).filter(|game| game.installed && game.source == "epic")?;
    let (_, row) = operations::managed_row(app, &game)?;
    Some((game, row))
}

/// The DLC of an Epic game Aster installed.
#[tauri::command]
pub(crate) async fn epic_dlcs(app: AppHandle, state: State<'_, AppState>, id: String, locale: String) -> Result<Vec<Dlc>, String> {
    let Some((_, row)) = installed(&app, &state, &id) else { return Ok(Vec::new()) };
    let locale = if !locale.is_empty() && locale.len() <= 16 && locale.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { locale.as_str() } else { "en-US" };
    list(&state, &row, locale).await.map_err(String::from)
}

/// Installs DLC the account owns and the installed copy lacks, in the same queue as updates.
#[tauri::command]
pub(crate) async fn epic_install_dlc(app: AppHandle, state: State<'_, AppState>, id: String, dlcs: Vec<String>) -> Result<(), String> {
    let (game, _) = installed(&app, &state, &id).ok_or(NOT_FOUND)?;
    if state.running.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|running| running.id == game.id) {
        return Err("Close the game first".into());
    }
    let mut wanted: Vec<String> = dlcs.into_iter().filter(|dlc| plain_id(dlc)).collect();
    wanted.sort();
    wanted.dedup();
    wanted.truncate(64);
    if wanted.is_empty() { return Err(NOT_INSTALLABLE.into()); }
    crate::log::info(&format!("[epic.dlc] {}: installing {} DLC", game.id, wanted.len()));
    operations::start_change(&app, &game, operations::Change { language: None, dlcs: wanted }).await
}

/// What an update offers when only the copy's DLC have newer files.
pub(crate) fn update_target(row: &Value, live: &HashMap<String, String>) -> Option<String> {
    let dlcs = row.get("dlcs")?.as_object()?;
    let newer: Vec<String> = dlcs.values().filter_map(|dlc| {
        let (app, version) = (text(dlc, "app_name")?, text(dlc, "version")?);
        live.get(app).filter(|now| !now.is_empty() && now.as_str() != version).map(|now| format!("{app}={now}"))
    }).collect();
    if newer.is_empty() { return None; }
    let files: BTreeMap<String, String> = newer.into_iter().map(|entry| (entry, String::new())).collect();
    Some(format!("{UPDATE_TARGET}{}", epic_install::payload_fingerprint(&files)))
}

pub(crate) fn is_update_target(version: &str) -> bool { version.starts_with(UPDATE_TARGET) }

/// Brings into `dir`, a stage that already holds the whole game, the DLC the installed copy had
/// (`old`, its registry row) and the ones just asked for, and records them in the new `row`.
pub(crate) async fn complete(app: &AppHandle, dir: &Path, row: &mut Value, old: &Value, wanted: &[String],
    cancel: &Arc<AtomicBool>, report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<(), Failure> {
    let mut ids: Vec<String> = recorded(old).into_iter().chain(wanted.iter().cloned()).collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() { return Ok(()); }
    let (token, _, _) = crate::external_stores::epic_account(&app.state::<AppState>()).await?;
    let http = epic_install::http()?;
    let assets = assets(&http, &token).await?;
    let mut held = serde_json::Map::new();
    let mut bytes = row["install_size"].as_u64().unwrap_or_default();
    for id in ids {
        let Some(asset) = assets.iter().find(|asset| asset.item == id) else {
            if wanted.contains(&id) { return Err(NOT_INSTALLABLE); }
            // Refunded, or withdrawn by its publisher: the updated game goes on without it.
            crate::failure::log("INFO", Code::EpicDlcUnavailable, &format!("Epic DLC {id} is no longer on the account; the update leaves it out"));
            continue;
        };
        let (urls, source, hash) = epic_install::live_manifest_location(&http, &token, &asset.namespace, &asset.item, &asset.app).await?;
        let (manifest, _) = epic_install::fetch_manifest_bytes(&http, &urls, &source, &hash).await?;
        if manifest.app_name != asset.app { return Err(NOT_INSTALLABLE); }
        add(&http, &manifest, &source, dir, cancel, &mut |p| report(p.percent(), p.downloaded, p.download_total)).await?;
        bytes += manifest.files.iter().map(|file| file.size()).sum::<u64>();
        // The asset list's own label: later checks compare it with the same list.
        let version = if asset.version.is_empty() { &manifest.build_version } else { &asset.version };
        held.insert(id, json!({ "app_name": asset.app, "version": version }));
    }
    row["install_size"] = bytes.into();
    if !held.is_empty() { row["dlcs"] = Value::Object(held); }
    Ok(())
}

/// The size of the manifest's files `dir` doesn't have yet.
pub(crate) fn missing_bytes(manifest: &Manifest, dir: &Path) -> u64 {
    manifest.files.iter().filter(|file| file.symlink.is_empty())
        .filter(|file| epic_manifest::safe_relative(&file.name).is_none_or(|parts| !dir.join(parts.join("/")).is_file()))
        .map(|file| file.size()).sum()
}

/// Adds one DLC's files to a stage whose inventory lists the game's. Nothing in that inventory is
/// ever replaced or removed; files of the DLC the stage already has are checked and kept.
async fn add(http: &Client, manifest: &Manifest, source: &Source, dir: &Path, cancel: &Arc<AtomicBool>,
    report: &mut (dyn FnMut(epic_manifest::Progress) + Send)) -> Result<(), Failure> {
    if manifest.files.is_empty() { return Ok(()); }
    let hashes = epic_install::manifest_file_hashes(manifest).ok_or(NOT_INSTALLABLE)?;
    let names: Vec<String> = manifest.files.iter().filter(|file| file.symlink.is_empty()).map(|file| file.name.clone()).collect();
    operations::validate_inventory_paths(dir, names.iter().map(String::as_str))?;
    if !operations::fits_beside(dir, hashes, cancel).await? {
        crate::failure::warn(Code::EpicDlcUnavailable, &format!("Epic DLC {} disagrees with the game about a file; not installed", manifest.app_name));
        return Err(NOT_INSTALLABLE);
    }
    let journal: String = names.iter().map(|name| format!("{name}\n")).collect();
    tokio::fs::write(dir.join(epic_download::JOURNAL), journal).await.map_err(|_| NOT_INSTALLABLE)?;
    let existing = epic_download::check_existing(manifest, dir, cancel).await?;
    // The stage already counts the game's own files: room is needed for what is still missing.
    let _space = operations::disk_space::ensure_space_beside(dir, missing_bytes(manifest, dir)).await?;
    epic_download::install_checked(http, manifest, source, dir, existing, None, cancel, report).await?;
    operations::extend_inventory(dir, names, cancel).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(ids: &[&str]) -> HashSet<String> { ids.iter().map(|id| (*id).to_owned()).collect() }

    #[test]
    fn library_pages_keep_only_the_games_namespace_and_name_the_next_page() {
        let page = json!({ "responseMetadata": { "nextCursor": "abc" }, "records": [
            { "namespace": "ns", "catalogItemId": "dlc1", "appName": "One" },
            { "namespace": "ns", "catalogItemId": "dlc2" },
            { "namespace": "other", "catalogItemId": "dlc3" },
            { "namespace": "ns" }, { "namespace": "ns", "catalogItemId": "../x" } ] });
        assert_eq!(library_page(&page, "ns"), Some((vec!["dlc1".into(), "dlc2".into()], Some("abc".into()))));
        assert_eq!(library_page(&json!({ "records": [], "responseMetadata": { "nextCursor": null } }), "ns"), Some((vec![], None)));
        assert_eq!(library_page(&json!({ "error": "x" }), "ns"), None);
    }

    #[test]
    fn licence_files_and_the_installed_copy_decide_the_state() {
        let item = |id: &str| json!({ "id": id, "title": format!("DLC {id}"), "status": "ACTIVE" });
        let (owned, files, copy) = (set(&["licence", "files", "installed"]), set(&["files", "installed", "asset"]), set(&["installed"]));
        let state = |id: &str| describe(&item(id), &owned, &files, &copy).map(|dlc| (dlc.owned, dlc.installed));
        assert_eq!(state("licence"), Some((true, true)), "no files of its own: part of the game");
        assert_eq!(state("files"), Some((true, false)));
        assert_eq!(state("installed"), Some((true, true)));
        assert_eq!(state("asset"), Some((true, false)), "an asset is only listed for its owner");
        assert_eq!(state("none"), Some((false, false)));
        assert_eq!(describe(&json!({ "id": "none", "title": " " }), &owned, &files, &copy), None);
    }

    #[test]
    fn withdrawn_and_foreign_dlc_show_only_to_their_owner() {
        let retired = json!({ "id": "a", "title": "A", "status": "SUNSET" });
        let mac = json!({ "id": "a", "title": "A", "releaseInfo": [{ "platform": ["Mac"] }] });
        let both = json!({ "id": "a", "title": "A", "releaseInfo": [{ "platform": ["Mac"] }, { "platform": ["Windows"] }] });
        let none = HashSet::new();
        assert!(describe(&retired, &none, &none, &none).is_none());
        assert!(describe(&mac, &none, &none, &none).is_none());
        assert!(describe(&both, &none, &none, &none).is_some());
        assert!(describe(&retired, &set(&["a"]), &none, &none).is_some_and(|dlc| dlc.installed));
    }

    #[test]
    fn only_a_slug_from_the_catalog_makes_a_store_page() {
        let slug = |value: &str| page_of(&json!({ "customAttributes": { "com.epicgames.app.productSlug": { "value": value } } }));
        assert_eq!(slug("control/home").as_deref(), Some("https://store.epicgames.com/p/control"));
        assert_eq!(slug("control--awe").as_deref(), Some("https://store.epicgames.com/p/control--awe"));
        assert_eq!(slug("x?y=1"), None);
        assert_eq!(page_of(&json!({ "title": "A" })), None);
        let art = json!({ "keyImages": [{ "type": "Thumbnail", "url": "https://a/t.jpg" }, { "type": "DieselGameBox", "url": "https://a/w.jpg" }] });
        assert_eq!(art_of(&art).as_deref(), Some("https://a/w.jpg"));
        assert!(is_dlc_of(&json!({ "mainGameItem": { "id": "game" } }), "game") && !is_dlc_of(&json!({}), "game"));
    }

    #[test]
    fn a_newer_dlc_build_is_an_update_of_the_game() {
        let row = json!({ "dlcs": { "item": { "app_name": "Dlc", "version": "1" } } });
        let live = |version: &str| HashMap::from([("Dlc".to_owned(), version.to_owned())]);
        assert_eq!(update_target(&row, &live("1")), None);
        assert_eq!(update_target(&row, &HashMap::new()), None);
        assert_eq!(update_target(&json!({}), &live("2")), None);
        let target = update_target(&row, &live("2")).unwrap();
        assert!(is_update_target(&target) && target != update_target(&row, &live("3")).unwrap());
        assert!(!is_update_target("1.0.0"));
    }

    /// Serves the sample manifest's chunks and adds them to a folder that already holds a game.
    #[tokio::test]
    async fn a_dlc_goes_in_beside_the_game_and_never_over_it() {
        use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};
        let (bytes, raws, _) = epic_manifest::tests::sample();
        let manifest = epic_manifest::parse(&bytes, None, &Default::default()).unwrap();
        let files: HashMap<String, Vec<u8>> = manifest.chunks.iter().zip(raws)
            .map(|(chunk, raw)| (format!("/{}", chunk.path(manifest.feature_level)), raw)).collect();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buffer = vec![0u8; 4096];
                let read = socket.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
                let body = files.get(request.split_whitespace().nth(1).unwrap_or("")).cloned().unwrap_or_default();
                let _ = socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await;
                let _ = socket.write_all(&body).await;
            }
        });
        let source = Source { base_urls: vec![format!("http://{address}")], secrets: Default::default() };
        let cancel = Arc::new(AtomicBool::new(false));
        let root = std::env::temp_dir().join(format!("aster-epic-dlc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let dir = root.join("game");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("game.pak"), b"base").unwrap();
        operations::record_inventory(&dir, vec!["game.pak".into()], &cancel).await.unwrap();
        for _ in 0..2 {
            // The second time everything is there already, as on a later update.
            add(&Client::new(), &manifest, &source, &dir, &cancel, &mut |_| {}).await.unwrap();
            assert_eq!(std::fs::read(dir.join("game.pak")).unwrap(), b"base");
            assert_eq!(std::fs::read(dir.join("Bin").join("Game.exe")).unwrap().len(), 700);
            assert!(!dir.join(epic_download::JOURNAL).exists());
        }
        // The game's files and the DLC's are one inventory now.
        let own = |name: &str| BTreeMap::from([(name.to_owned(), "0".repeat(40))]);
        assert!(!operations::fits_beside(&dir, own("game.pak"), &cancel).await.unwrap());
        assert!(!operations::fits_beside(&dir, own("bin/game.exe"), &cancel).await.unwrap());
        assert!(operations::fits_beside(&dir, own("new.pak"), &cancel).await.unwrap());

        // A game with its own, different, a.txt keeps it and the DLC is refused.
        let dir = root.join("other");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"the game's").unwrap();
        operations::record_inventory(&dir, vec!["a.txt".into()], &cancel).await.unwrap();
        assert_eq!(add(&Client::new(), &manifest, &source, &dir, &cancel, &mut |_| {}).await, Err(NOT_INSTALLABLE));
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"the game's");
        assert!(!dir.join("Bin").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
