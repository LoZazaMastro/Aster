//! Amazon Games inside Aster: sign-in, library, installs and launches, all native
//! (amazon_download.rs speaks the protocol). No Amazon Games app and no helper program.
#[path = "amazon_signin.rs"]
pub(crate) mod signin;

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Arc},
    time::Duration,
};

use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::Client;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::{
    amazon_download::{self as protocol, Counters, Session},
    diagnostics::transfers::{self, Step},
    failure::{Code, Failure},
    model::Game,
    store::{secret, AppState},
};

pub(crate) const UNAVAILABLE: Failure = Failure::fixed(Code::AmazonCollectionUnavailable, "Amazon Games collection is temporarily unavailable");
const SIGN_IN: Failure = Failure::fixed(Code::AmazonSignInRequired, "Sign in to Amazon Games in Settings to install and play this game");
const PROFILE_ERROR: &str = "Amazon profile unavailable";
/// The manifest of the build in a game's folder, as Amazon served it (nile keeps the same,
/// under its own settings): an update compares the next build with it.
pub(crate) const BUILD_MANIFEST: &str = ".aster-amazon-manifest";

/// Aster's own Amazon data: session (sealed), entitlement list, install registry.
pub(crate) fn root(app: &AppHandle) -> PathBuf { root_in(app.state::<AppState>().dir()) }
pub(crate) fn root_in(data: &Path) -> PathBuf { data.join("amazon-games") }
/// Where earlier Aster versions kept the same account through Nile.
pub(crate) fn legacy(app: &AppHandle) -> PathBuf { legacy_in(app.state::<AppState>().dir()) }
pub(crate) fn legacy_in(data: &Path) -> PathBuf { data.join("amazon-nile").join("nile") }

pub(crate) fn http() -> Result<Client, Failure> {
    // A connection that goes silent no longer holds a download, or Amazon's lock, until Aster is restarted.
    Client::builder().user_agent(protocol::USER_AGENT).connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(60))
        .https_only(true).build().map_err(|_| UNAVAILABLE)
}

fn save_session(app: &AppHandle, s: &Session) -> Result<(), String> {
    let dir = root(app);
    fs::create_dir_all(&dir).map_err(|_| PROFILE_ERROR)?;
    let sealed = secret::seal(&serde_json::to_string(s).map_err(|_| PROFILE_ERROR)?).ok_or(PROFILE_ERROR)?;
    let tmp = dir.join("session.dpapi.new");
    fs::write(&tmp, sealed).and_then(|_| fs::rename(&tmp, dir.join("session.dpapi"))).map_err(|_| PROFILE_ERROR.into())
}

/// Reads a file Nile kept, sealed by earlier Aster versions (base64 inside) or in clear.
fn legacy_file(dir: &Path, name: &str) -> Option<Vec<u8>> {
    if let Some(sealed) = fs::read_to_string(dir.join(format!("{name}.dpapi"))).ok() {
        return secret::open_sealed(&sealed).and_then(|b64| STANDARD.decode(b64).ok());
    }
    fs::read(dir.join(name)).ok()
}

/// A Nile sign-in from an earlier Aster version becomes Aster's own session, once.
fn migrate(app: &AppHandle) -> Option<Session> {
    let dir = legacy(app);
    let user: Value = serde_json::from_slice(&legacy_file(&dir, "current_user.json")?).ok()?;
    let user_id = user.get("user_id")?.as_str()?;
    let account = fs::read_dir(&dir).ok()?.filter_map(Result::ok).find_map(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        let stem = name.strip_suffix(".dpapi").unwrap_or(&name);
        stem.strip_suffix(".enc").filter(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit())).map(|_| stem.to_owned())
    })?;
    let data = protocol::open_nile_account(user_id, &legacy_file(&dir, &account)?)?;
    let mut session = protocol::session_from_registration(&data, "")?;
    session.expires_at = 0; // refresh before first use
    save_session(app, &session).ok()?;
    crate::log::info("Amazon Games: kept the account signed in through an earlier version");
    Some(session)
}

fn stored(app: &AppHandle) -> Option<Session> {
    fs::read_to_string(root(app).join("session.dpapi")).ok().and_then(|s| secret::open_sealed(&s))
        .and_then(|json| serde_json::from_str(&json).ok()).or_else(|| migrate(app))
}

pub(crate) fn signed_in(app: &AppHandle) -> bool {
    root(app).join("session.dpapi").is_file() || legacy_file(&legacy(app), "current_user.json").is_some()
}

/// The account session with a valid access token.
pub(crate) async fn session(app: &AppHandle, http: &Client) -> Result<Session, Failure> {
    let mut s = stored(app).ok_or(SIGN_IN)?;
    if s.expired() {
        protocol::refresh(http, &mut s).await.map_err(|e| if e.is(Code::AmazonSignIn) { SIGN_IN } else { e })?;
        save_session(app, &s)?;
    }
    Ok(s)
}

fn games(rows: &[Value]) -> Result<Vec<Game>, String> {
    if rows.len() > 50_000 { return Err(UNAVAILABLE.into()); }
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for row in rows {
        let product = &row["product"];
        if product["productLine"] == "Twitch:FuelEntitlement" { continue; }
        let Some(id) = product["id"].as_str() else { continue };
        let title = product["title"].as_str().unwrap_or(id);
        let art = &product["productDetail"];
        let cover = [&art["details"]["boxArtUrl"], &art["details"]["coverUrl"], &art["iconUrl"], &art["details"]["pgCrownImageUrl"]]
            .iter().filter_map(|v| v.as_str()).find(|u| u.starts_with("https://"));
        if seen.insert(id) {
            if let Some(game) = crate::external_stores::entry("amazon", id.to_owned(), title, cover) { result.push(game); }
        }
    }
    Ok(result)
}

/// What install and launch need per product: entitlement id and SKU.
fn save_library(app: &AppHandle, rows: &[Value]) -> Result<(), String> {
    let slim: Vec<Value> = rows.iter().filter_map(|r| Some(json!({
        "id": r.get("id")?.as_str()?, "product_id": r.pointer("/product/id")?.as_str()?,
        "sku": r.pointer("/product/sku").and_then(Value::as_str).unwrap_or_default(),
        "title": r.pointer("/product/title").and_then(Value::as_str).unwrap_or_default(),
    }))).collect();
    fs::create_dir_all(root(app)).map_err(|_| PROFILE_ERROR)?;
    fs::write(root(app).join("library.json"), serde_json::to_vec(&slim).map_err(|_| PROFILE_ERROR)?).map_err(|_| PROFILE_ERROR.into())
}

pub(crate) fn entitlement(app: &AppHandle, product_id: &str) -> Option<(String, String)> {
    if let Some(rows) = fs::read(root(app).join("library.json")).ok().and_then(|b| serde_json::from_slice::<Vec<Value>>(&b).ok()) {
        if let Some(r) = rows.iter().find(|r| r["product_id"] == product_id) {
            return Some((r["id"].as_str()?.to_owned(), r["sku"].as_str().unwrap_or_default().to_owned()));
        }
    }
    // Library synced by Nile in earlier versions: full entitlement records.
    let rows: Vec<Value> = serde_json::from_slice(&fs::read(legacy(app).join("library.json")).ok()?).ok()?;
    let r = rows.iter().find(|r| r.pointer("/product/id").and_then(Value::as_str) == Some(product_id))?;
    Some((r["id"].as_str()?.to_owned(), r.pointer("/product/sku").and_then(Value::as_str).unwrap_or_default().to_owned()))
}

pub(crate) async fn read_collection(app: &AppHandle, interactive: bool) -> Result<Vec<Game>, String> {
    let epoch = signin::current_epoch();
    let client = http()?;
    let s = match session(app, &client).await {
        Ok(s) => s,
        Err(_) if interactive => {
            let s = signin::login(app, &client, epoch).await?;
            save_session(app, &s)?;
            s
        }
        Err(_) => return Err(protocol::SIGN_IN.into()),
    };
    let rows = protocol::entitlements(&client, &s).await?;
    save_library(app, &rows)?;
    games(&rows)
}

pub(crate) async fn disconnect(app: &AppHandle) -> Result<(), String> {
    if let (Ok(client), Some(s)) = (http(), stored(app)) { protocol::deregister(&client, &s).await; }
    for name in ["session.dpapi", "library.json"] { let _ = fs::remove_file(root(app).join(name)); }
    // Earlier versions' Nile account files; installs and their registry stay.
    if let Ok(entries) = fs::read_dir(legacy(app)) {
        for e in entries.filter_map(Result::ok) {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".dpapi").unwrap_or(&name);
            if stem == "current_user.json" || stem.ends_with(".enc") || stem == "library.json" || stem == "syncpoint.raw" {
                let _ = fs::remove_file(e.path());
            }
        }
    }
    Ok(())
}

/// Downloads the game into `dir`; returns its row for the install registry.
pub(crate) async fn install(app: &AppHandle, g: &Game, dir: &Path, cancel: &AtomicBool,
    report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<Value, Failure> {
    let client = http()?;
    // Only session and entitlement lookups share state with library sync.
    let account = crate::store_game_operations::wait_for_store(
        crate::connected_catalogs::Catalog::Amazon.lock(), cancel, &g.id,
    ).await?;
    let check = || if cancel.load(std::sync::atomic::Ordering::Acquire) { Err(Failure::canceled()) } else { Ok(()) };
    let s = session(app, &client).await?;
    check()?;
    transfers::step(&g.id, Step::Catalog);
    if entitlement(app, &g.source_id).is_none() { save_library(app, &protocol::entitlements(&client, &s).await?)?; }
    check()?;
    let (entitlement_id, sku) = entitlement(app, &g.source_id).ok_or("This game isn't in your Amazon Games library")?;
    transfers::step(&g.id, Step::Manifest);
    let (base, version) = protocol::game_download(&client, &s, &entitlement_id).await?;
    drop(account);
    check()?;
    let (manifest, listing) = protocol::manifest(&client, &base).await?;
    transfers::step(&g.id, Step::Space);
    let _space = crate::store_game_operations::disk_space::ensure_space(dir, manifest.size()).await?;
    transfers::step(&g.id, Step::Payload);
    let counters = Arc::new(Counters::default());
    let job = protocol::install(&client, &base, &manifest, dir, cancel, counters.clone());
    futures::pin_mut!(job);
    loop {
        tokio::select! {
            result = &mut job => { result?; break; }
            _ = tokio::time::sleep(Duration::from_millis(300)) => {
                let (done, total) = (counters.done.load(std::sync::atomic::Ordering::Relaxed), counters.total.load(std::sync::atomic::Ordering::Relaxed));
                report(if total == 0 { 0.0 } else { (done as f64 / total as f64 * 100.0) as f32 }, done, total);
            }
        }
    }
    report(100.0, manifest.size(), manifest.size());
    // Kept for the first update, which removes the files a newer build no longer has. An
    // install without it is whole all the same.
    let _ = fs::write(dir.join(BUILD_MANIFEST), &listing);
    Ok(json!({ "id": g.source_id, "entitlement_id": entitlement_id, "sku": sku, "version": version,
        "path": dir.to_string_lossy(), "size": manifest.size() }))
}

/// Environment the Amazon Games app gives a game it starts (entitlement, SKU, player name).
pub(crate) fn launch_environment(app: &AppHandle, g: &Game, row: &Value) -> Vec<(String, String)> {
    let (entitlement_id, sku) = row.get("entitlement_id").and_then(Value::as_str).map(|e| (e.to_owned(), row["sku"].as_str().unwrap_or_default().to_owned()))
        .or_else(|| entitlement(app, &g.source_id)).unwrap_or_default();
    let name = stored(app).map(|s| s.name).unwrap_or_default();
    let sdk = root(app).join("SDK").join("Amazon Games Services");
    vec![
        ("FUEL_DIR".into(), sdk.join("Legacy").to_string_lossy().into_owned()),
        ("AMAZON_GAMES_SDK_PATH".into(), sdk.join("AmazonGamesSDK").to_string_lossy().into_owned()),
        ("AMAZON_GAMES_FUEL_ENTITLEMENT_ID".into(), entitlement_id),
        ("AMAZON_GAMES_FUEL_PRODUCT_SKU".into(), sku),
        ("AMAZON_GAMES_FUEL_DISPLAY_NAME".into(), name),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn entitlements_deduplicate_and_skip_internal_entitlements() {
        let v = serde_json::json!([
            {"id":"e1","product":{"id":"a","title":"First"}}, {"id":"e2","product":{"id":"b","title":"Second"}},
            {"id":"e1","product":{"id":"a","title":"First"}}, {"product":{"productLine":"Twitch:FuelEntitlement"}}
        ]);
        assert_eq!(games(v.as_array().unwrap()).unwrap().len(), 2);
        assert!(games(&[]).unwrap().is_empty());
    }
}
