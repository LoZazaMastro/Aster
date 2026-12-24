//! Updates for games installed by another store's own client (Epic Games Launcher, GOG Galaxy,
//! Battle.net, EA app), found without starting that client (Andrea, 9 Dec: «Controlla le altre
//! piattaforme per un controllo simile» … «Sì, tutti e tre»). Aster cannot update these games itself:
//! the panel says where to do it, and for Battle.net and the EA app it can hand the update to the
//! client and follow it (external_installs.rs). Only Steam-like public data is asked for; nothing
//! about the player is sent.
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures::{stream, StreamExt};
use serde_json::Value;
use tauri::Manager;

use crate::model::Game;
use crate::store::AppState;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub(crate) struct LauncherUpdate {
    pub id: String,
    pub version: String,
    /// Aster can start this update in the store's client and follow it (Battle.net, EA app).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub actionable: bool,
}

const KEEP: Duration = Duration::from_secs(3 * 60 * 60);
const RETRY: Duration = Duration::from_secs(30 * 60);

/// The newest public build of a title, kept for three hours (thirty minutes after a failure) so the
/// panel's periodic scans never turn into a stream of requests.
static LATEST: Mutex<BTreeMap<String, (Instant, Option<String>)>> = Mutex::new(BTreeMap::new());
/// Epic's answer for every title of the account, kept the same three hours.
static EPIC: Mutex<Option<(Instant, HashMap<String, String>)>> = Mutex::new(None);

async fn remembered<F: std::future::Future<Output = Option<String>>>(key: String, fetch: F) -> Option<String> {
    if let Some((at, value)) = LATEST.lock().unwrap().get(&key).cloned() {
        if at.elapsed() < if value.is_some() { KEEP } else { RETRY } { return value; }
    }
    let value = fetch.await;
    LATEST.lock().unwrap().insert(key, (Instant::now(), value.clone()));
    value
}

fn small_file(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > limit { return None; }
    let mut bytes = Vec::new();
    fs::File::open(path).ok()?.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

fn http() -> Option<reqwest::Client> {
    reqwest::Client::builder().user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (update check)"))
        .timeout(Duration::from_secs(15)).build().ok()
}

// ---- Battle.net ----------------------------------------------------------------------------------

/// What the Battle.net agent records in a game's folder (`.product.db`): the build configuration it
/// installed, as a 32-character hex key, and the region it serves the game from.
#[derive(Debug, PartialEq)]
struct BattleInstall { build_config: String, region: Option<String> }

fn battle_install(db: &[u8]) -> Option<BattleInstall> {
    let hex = |byte: &u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte);
    // A protobuf string of length 32 (0x20) made only of lowercase hex: the first is the build config.
    let build_config = db.windows(34).find(|window| window[0] == 0x20 && window[1..33].iter().all(hex) && !hex(&window[33]))
        .map(|window| String::from_utf8_lossy(&window[1..33]).into_owned())?;
    let region = db.windows(3).find_map(|window| {
        (window[0] == 2).then(|| std::str::from_utf8(&window[1..]).ok()).flatten()
            .filter(|code| matches!(*code, "EU" | "US" | "KR" | "TW" | "CN"))
            .map(str::to_ascii_lowercase)
    });
    Some(BattleInstall { build_config, region })
}

/// Blizzard's public version table: `Region|BuildConfig|CDNConfig|KeyRing|BuildId|VersionsName|ProductConfig`.
fn battle_versions(table: &str) -> Vec<(String, String, String)> {
    let mut lines = table.lines().filter(|line| !line.trim().is_empty() && !line.starts_with("##"));
    let Some(header) = lines.next() else { return Vec::new() };
    let column = |name: &str| header.split('|').position(|field| field.split('!').next() == Some(name));
    let (Some(region), Some(config), Some(version)) = (column("Region"), column("BuildConfig"), column("VersionsName")) else { return Vec::new() };
    lines.filter_map(|line| {
        let fields: Vec<_> = line.split('|').collect();
        Some((fields.get(region)?.to_string(), fields.get(config)?.to_string(), fields.get(version)?.to_string()))
    }).collect()
}

/// The version to install, or None when the installed build is the one Blizzard serves.
fn battle_update(installed: &BattleInstall, versions: &[(String, String, String)]) -> Option<String> {
    if versions.is_empty() || versions.iter().any(|(_, config, _)| config == &installed.build_config) { return None; }
    let row = installed.region.as_ref().and_then(|region| versions.iter().find(|(name, _, _)| name == region))
        .or_else(|| versions.first())?;
    Some(row.2.clone())
}

/// The product code and installed build to compare. The Agent's own record comes first: its product
/// code is the one the version service knows, while the install UID differs on older games
/// (`prometheus` is `pro`, `hs_beta` is `hsb`). The game folder's `.product.db` is the fallback.
fn battle_installed(game: &Game, agent: Option<&crate::battlenet_agent::Product>) -> Option<(String, BattleInstall)> {
    if let Some(record) = agent.filter(|record| !record.build.is_empty()) {
        return Some((record.code.clone(), BattleInstall { build_config: record.build.clone(), region: record.region.clone() }));
    }
    let product = agent.map_or_else(|| game.source_id.to_ascii_lowercase(), |record| record.code.clone());
    let installed = battle_install(&small_file(&Path::new(game.install_dir.as_deref()?).join(".product.db"), 1024 * 1024)?)?;
    Some((product, installed))
}

async fn battlenet(http: &reqwest::Client, game: &Game, agent: Option<crate::battlenet_agent::Product>, client: bool) -> Option<LauncherUpdate> {
    let (product, installed) = battle_installed(game, agent.as_ref())?;
    if product.is_empty() || product.len() > 32 || !product.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') { return None; }
    let table = remembered(format!("battlenet:{product}"), async {
        let response = http.get(format!("https://us.version.battle.net/v2/products/{product}/versions")).send().await.ok()?.error_for_status().ok()?;
        let text = response.text().await.ok()?;
        (text.len() < 256 * 1024).then_some(text)
    }).await?;
    let version = battle_update(&installed, &battle_versions(&table))?;
    // Aster can hand the update to Battle.net and follow it only when the Agent keeps a record of the game.
    Some(LauncherUpdate { id: game.id.clone(), version, actionable: client && agent.is_some() })
}

// ---- GOG Galaxy ----------------------------------------------------------------------------------

/// The build GOG Galaxy installed, from the game's `goggame-<id>.info`.
fn gog_installed_build(info: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(info).ok()?;
    let build = value.get("buildId").and_then(|build| build.as_str().map(str::to_owned).or_else(|| build.as_u64().map(|n| n.to_string())))?;
    (!build.is_empty() && build.bytes().all(|byte| byte.is_ascii_digit())).then_some(build)
}

async fn gog(game: &Game) -> Option<LauncherUpdate> {
    let id = &game.source_id;
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
    let installed = gog_installed_build(&small_file(&Path::new(game.install_dir.as_deref()?).join(format!("goggame-{id}.info")), 1024 * 1024)?)?;
    // The same public build list Aster reads for the games it installs itself.
    let latest = remembered(format!("gog:{id}"), async { crate::gog_install::latest_build_id(id).await.ok() }).await?;
    (latest != installed).then(|| LauncherUpdate { id: game.id.clone(), version: latest, actionable: false })
}

// ---- EA app ----------------------------------------------------------------------------------------

/// Games the EA app installed whose manifest is behind the build EA serves. The newest version comes
/// from the catalogue data kept at each library sync (ea_offers.rs), so this asks nothing online.
fn ea(games: &[Game]) -> Vec<LauncherUpdate> {
    let offers = crate::ea_offers::load();
    if offers.is_empty() { return Vec::new(); }
    // Aster hands the update to the EA app, so the button is offered only where the app is present.
    let client = crate::external_installs::protocol_available("origin2");
    games.iter().filter(|game| game.source == "ea").filter_map(|game| {
        let (_, version) = crate::ea_offers::available_update(game, &offers)?;
        Some(LauncherUpdate { id: game.id.clone(), version, actionable: client })
    }).collect()
}

// ---- The panel's question -------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn launcher_available_updates(app: tauri::AppHandle, sources: Vec<String>) -> Result<Vec<LauncherUpdate>, String> {
    let games: Vec<Game> = app.state::<AppState>().cache.lock().unwrap().library.iter()
        .filter(|game| game.installed && !game.managed_install && sources.contains(&game.source)
            && matches!(game.source.as_str(), "battlenet" | "gog" | "epic" | "ea"))
        .cloned().collect();
    if games.is_empty() { return Ok(Vec::new()); }
    let ea_games: Vec<Game> = games.iter().filter(|game| game.source == "ea").cloned().collect();
    let ea_found = if ea_games.is_empty() { Vec::new() } else {
        tauri::async_runtime::spawn_blocking(move || ea(&ea_games)).await.unwrap_or_default()
    };
    let Some(http) = http() else { return Ok(ea_found) };
    let others: Vec<Game> = games.iter().filter(|game| matches!(game.source.as_str(), "gog" | "battlenet")).cloned().collect();
    let (agent, client) = if others.iter().any(|game| game.source == "battlenet") {
        tauri::async_runtime::spawn_blocking(|| (crate::battlenet_agent::products(), crate::library::battle_client().is_some()))
            .await.unwrap_or_default()
    } else { Default::default() };
    let mut found: Vec<LauncherUpdate> = stream::iter(others).map(|game| {
        let http = http.clone();
        let record = agent.iter().find(|record| record.uid.eq_ignore_ascii_case(&game.source_id)).cloned();
        async move { if game.source == "gog" { gog(&game).await } else { battlenet(&http, &game, record, client).await } }
    }).buffer_unordered(4).filter_map(std::future::ready).collect().await;
    found.extend(ea_found);
    // Epic answers for the whole account at once, and only with the account connected in Aster: without
    // it there is nothing to compare with, and nothing is shown.
    if games.iter().any(|game| game.source == "epic") {
        let cached = EPIC.lock().unwrap().as_ref().filter(|(at, _)| at.elapsed() < KEEP).map(|(_, live)| live.clone());
        let live = match cached {
            Some(live) => Some(live),
            None => crate::epic_install::windows_versions(&app).await.ok().inspect(|live| {
                *EPIC.lock().unwrap() = Some((Instant::now(), live.clone()));
            }),
        };
        if let Some(live) = live {
            // Both Epic launchers' records, read by the same code that fills the library.
            let installed = tauri::async_runtime::spawn_blocking(crate::library::epic_installed_versions).await.unwrap_or_default();
            found.extend(games.iter().filter(|game| game.source == "epic").filter_map(|game| {
                let (have, latest) = (installed.get(&game.source_id)?, live.get(&game.source_id)?);
                (have != latest).then(|| LauncherUpdate { id: game.id.clone(), version: latest.clone(), actionable: false })
            }));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battle_net_compares_the_installed_build_with_blizzards() {
        // The shape of Crash Bandicoot 4's `.product.db` on 9 Dec, trimmed to the fields read here.
        let mut db = b"\n\x04wlby\x12\x04wlby\x1a\x02EU".to_vec();
        db.extend(b"b\x20a3821180eceeda683cf6c7794172f390r\x20a3821180eceeda683cf6c7794172f390");
        let installed = battle_install(&db).unwrap();
        assert_eq!(installed, BattleInstall { build_config: "a3821180eceeda683cf6c7794172f390".into(), region: Some("eu".into()) });
        let table = "Region!STRING:0|BuildConfig!HEX:16|CDNConfig!HEX:16|KeyRing!HEX:16|BuildId!DEC:4|VersionsName!String:0|ProductConfig!HEX:16\n## seqn = 523010\n\
            us|a3821180eceeda683cf6c7794172f390|65ee|| 4062021|1.1.04062021|cb84\neu|a3821180eceeda683cf6c7794172f390|65ee||4062021|1.1.04062021|cb84\n";
        let versions = battle_versions(table);
        assert_eq!(versions.len(), 2);
        assert_eq!(battle_update(&installed, &versions), None);
        let newer = table.replace("eu|a3821180eceeda683cf6c7794172f390|65ee||4062021|1.1.04062021", "eu|ffff1180eceeda683cf6c7794172f390|65ee||4062099|1.2.0")
            .replace("us|a3821180eceeda683cf6c7794172f390|65ee|| 4062021|1.1.04062021", "us|ffff1180eceeda683cf6c7794172f390|65ee||4062099|1.2.0");
        assert_eq!(battle_update(&installed, &battle_versions(&newer)), Some("1.2.0".into()));
        // No answer, or nothing readable: no update shown.
        assert_eq!(battle_update(&installed, &[]), None);
        assert_eq!(battle_install(b"no build here"), None);
    }

    #[test]
    fn battle_net_asks_for_the_agents_product_code_not_the_install_uid() {
        let build = "ffff1180eceeda683cf6c7794172f390";
        let db = crate::battlenet_agent::tests::record("prometheus", "pro", "D:/Games/Overwatch", (true, true, true), build, None);
        let record = crate::battlenet_agent::parse(&db).pop().unwrap();
        let game = Game::new("battlenet", "prometheus", "Overwatch", crate::model::Launch::Uri { uri: String::new() });
        let (product, installed) = battle_installed(&game, Some(&record)).unwrap();
        assert_eq!(product, "pro");
        assert_eq!(installed, BattleInstall { build_config: build.into(), region: Some("eu".into()) });
        // Without the Agent's record and without a game folder there is nothing to compare.
        assert!(battle_installed(&game, None).is_none());
    }

    #[test]
    fn gog_reads_the_installed_build_galaxy_records() {
        assert_eq!(gog_installed_build(br#"{"gameId":"1207658924","buildId":"55136646249319552"}"#).as_deref(), Some("55136646249319552"));
        assert_eq!(gog_installed_build(br#"{"gameId":"1207658924"}"#), None);
    }
}
