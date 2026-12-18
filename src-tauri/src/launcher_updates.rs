//! Updates for games installed by another store's own client (Epic Games Launcher, GOG Galaxy,
//! Battle.net), found without starting that client (Andrea, 9 Dec: «Controlla le altre piattaforme per
//! un controllo simile» … «Sì, tutti e tre»). Aster cannot update these games itself: the panel says
//! where to do it. Only Steam-like public data is asked for; nothing about the player is sent.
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

async fn battlenet(http: &reqwest::Client, game: &Game) -> Option<LauncherUpdate> {
    let product = game.source_id.to_ascii_lowercase();
    if product.is_empty() || product.len() > 32 || !product.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') { return None; }
    let installed = battle_install(&small_file(&Path::new(game.install_dir.as_deref()?).join(".product.db"), 1024 * 1024)?)?;
    let table = remembered(format!("battlenet:{product}"), async {
        let response = http.get(format!("https://us.version.battle.net/v2/products/{product}/versions")).send().await.ok()?.error_for_status().ok()?;
        let text = response.text().await.ok()?;
        (text.len() < 256 * 1024).then_some(text)
    }).await?;
    let version = battle_update(&installed, &battle_versions(&table))?;
    Some(LauncherUpdate { id: game.id.clone(), version })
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
    (latest != installed).then(|| LauncherUpdate { id: game.id.clone(), version: latest })
}

// ---- Epic Games Launcher -------------------------------------------------------------------------

/// Each installed title's `AppName` and `AppVersionString`, from the launcher's manifests.
fn epic_installed_versions() -> HashMap<String, String> {
    let program_data = std::env::var_os("PROGRAMDATA").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\ProgramData".into());
    let Ok(entries) = fs::read_dir(program_data.join(r"Epic\EpicGamesLauncher\Data\Manifests")) else { return HashMap::new() };
    entries.flatten().take(8192)
        .filter(|entry| entry.path().extension().is_some_and(|value| value.eq_ignore_ascii_case("item")))
        .filter_map(|entry| epic_item_version(&small_file(&entry.path(), 1024 * 1024)?))
        .collect()
}

fn epic_item_version(bytes: &[u8]) -> Option<(String, String)> {
    let item: Value = serde_json::from_slice(bytes).ok()?;
    if item.get("bIsIncompleteInstall").and_then(Value::as_bool) == Some(true) { return None; }
    let field = |key: &str| item.get(key).and_then(Value::as_str).filter(|value| !value.is_empty()).map(str::to_owned);
    Some((field("AppName")?, field("AppVersionString")?))
}

// ---- The panel's question -------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn launcher_available_updates(app: tauri::AppHandle, sources: Vec<String>) -> Result<Vec<LauncherUpdate>, String> {
    let games: Vec<Game> = app.state::<AppState>().cache.lock().unwrap().library.iter()
        .filter(|game| game.installed && !game.managed_install && sources.contains(&game.source)
            && matches!(game.source.as_str(), "battlenet" | "gog" | "epic"))
        .cloned().collect();
    if games.is_empty() { return Ok(Vec::new()); }
    let Some(http) = http() else { return Ok(Vec::new()) };
    let others: Vec<Game> = games.iter().filter(|game| game.source != "epic").cloned().collect();
    let mut found: Vec<LauncherUpdate> = stream::iter(others).map(|game| {
        let http = http.clone();
        async move { if game.source == "gog" { gog(&game).await } else { battlenet(&http, &game).await } }
    }).buffer_unordered(4).filter_map(std::future::ready).collect().await;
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
            let installed = tauri::async_runtime::spawn_blocking(epic_installed_versions).await.unwrap_or_default();
            found.extend(games.iter().filter(|game| game.source == "epic").filter_map(|game| {
                let (have, latest) = (installed.get(&game.source_id)?, live.get(&game.source_id)?);
                (have != latest).then(|| LauncherUpdate { id: game.id.clone(), version: latest.clone() })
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
    fn gog_and_epic_read_the_installed_version_their_clients_record() {
        assert_eq!(gog_installed_build(br#"{"gameId":"1207658924","buildId":"55136646249319552"}"#).as_deref(), Some("55136646249319552"));
        assert_eq!(gog_installed_build(br#"{"gameId":"1207658924"}"#), None);
        assert_eq!(epic_item_version(br#"{"AppName":"Fortnite","AppVersionString":"++Fortnite+Release-33.10-CL-1"}"#),
            Some(("Fortnite".into(), "++Fortnite+Release-33.10-CL-1".into())));
        assert_eq!(epic_item_version(br#"{"AppName":"Fortnite","AppVersionString":"x","bIsIncompleteInstall":true}"#), None);
    }
}
