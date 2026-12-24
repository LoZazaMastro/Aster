//! The DLC of an installed Steam game, for the DLC list in its details, the same list GOG games
//! have.
//!
//! Steam keeps two things on the disk: the game's appmanifest names every DLC whose depots are
//! installed (`InstalledDepots` entries carrying `dlcappid`) and the ones the player turned off
//! (`DisabledDLC`). Everything else needs the account: with Aurelia's session for the player
//! signed in to Steam here, the game's app info gives the whole DLC list (`extended/listofdlc`,
//! depots tagged `dlcappid`) and the licence list says which of them are owned. A DLC with no
//! depot of its own is installed as soon as it is owned, as in Steam. Without the session only
//! the installed DLC can be listed.
//!
//! Names and header art come from Steam's public item data. Installing an owned DLC goes
//! through Aurelia in the same queue as updates (aurelia_library.rs).
//!
//! Part of Aster, GPL-3.0-or-later.
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use aurelia::steam_client::steamworks_info::DlcInfo;
use aurelia::steam_client::SteamClient;
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::failure::{Code, Failure};
use crate::store::AppState;

const NOT_FOUND: &str = "Game not found — refresh the library";
const UNAVAILABLE: Failure = Failure::fixed(Code::SteamDlcUnavailable, "The DLC couldn't be installed");
/// SteamID64 of account number 0.
const BASE: u64 = 76561197960265728;
/// The account's answer is worth waiting for only this long; the installed DLC show anyway.
const ACCOUNT_WAIT: Duration = Duration::from_secs(20);

/// One DLC of a Steam game, shaped like a GOG one (gog_install::Dlc) plus its art.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Dlc {
    id: String,
    title: String,
    owned: bool,
    installed: bool,
    /// Its Steam store page, where it is bought; only for one not owned.
    store_url: Option<String>,
    art: Option<String>,
}

/// What is known of one DLC before names and art are added.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    id: u32,
    name: Option<String>,
    owned: bool,
    installed: bool,
}

/// What the appmanifest says: DLC with installed depots, in the file's order, and those turned off.
fn from_manifest(text: &str) -> (Vec<u32>, BTreeSet<u32>) {
    let document = crate::vdf::parse(text.trim_start_matches('\u{feff}'));
    let Some(state) = document.get("AppState") else { return (Vec::new(), BTreeSet::new()) };
    let mut installed = Vec::new();
    for (_, depot) in state.get("InstalledDepots").map(crate::vdf::Vdf::entries).unwrap_or_default() {
        if let Some(dlc) = depot.str("dlcappid").and_then(|id| id.trim().parse::<u32>().ok()).filter(|id| *id > 0) {
            if !installed.contains(&dlc) { installed.push(dlc); }
        }
    }
    let disabled = ["UserConfig", "MountedConfig"].iter()
        .filter_map(|block| state.path(&[*block, "DisabledDLC"])?.as_str())
        .flat_map(|list| list.split(',').filter_map(|id| id.trim().parse::<u32>().ok()))
        .collect();
    (installed, disabled)
}

/// Without the account: the DLC Steam installed and the player didn't turn off.
fn local_entries(installed: &[u32], disabled: &BTreeSet<u32>) -> Vec<Entry> {
    installed.iter().filter(|id| !disabled.contains(id))
        .map(|&id| Entry { id, name: None, owned: true, installed: true }).collect()
}

/// With the account: every DLC of the game. An installed depot means the DLC is owned even when
/// the licence list missed it (a gift or a family copy), and one turned off waits to be turned on.
fn account_entries(list: &[DlcInfo], owned: &HashSet<u32>, installed: &[u32]) -> Vec<Entry> {
    let mut entries: Vec<Entry> = list.iter().map(|dlc| {
        let owned = owned.contains(&dlc.app_id) || installed.contains(&dlc.app_id);
        Entry { id: dlc.app_id, name: dlc.name.clone(), owned, installed: owned && dlc.content_ready && !dlc.disabled }
    }).collect();
    for &id in installed {
        if !entries.iter().any(|entry| entry.id == id) { entries.push(Entry { id, name: None, owned: true, installed: true }); }
    }
    entries
}

/// Names, art and store pages added. A DLC the store has no page for is shown only when the player
/// has it. Installed first, then the ones on the account, then the rest, each in Steam's order.
fn finish(entries: Vec<Entry>, store: &HashMap<u32, (String, Option<String>)>) -> Vec<Dlc> {
    let mut list: Vec<Dlc> = entries.into_iter().filter_map(|entry| {
        let known = store.get(&entry.id);
        let title = entry.name.filter(|name| !name.trim().is_empty())
            .or_else(|| known.map(|(name, _)| name.clone()))
            .or_else(|| entry.owned.then(|| format!("DLC {}", entry.id)))?;
        let art = known.and_then(|(_, header)| header.clone())
            .unwrap_or_else(|| format!("https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{}/header.jpg", entry.id));
        Some(Dlc {
            id: entry.id.to_string(),
            title,
            owned: entry.owned,
            installed: entry.installed,
            store_url: (!entry.owned).then(|| format!("https://store.steampowered.com/app/{}/", entry.id)),
            art: Some(art),
        })
    }).collect();
    list.sort_by_key(|dlc| if dlc.installed { 0 } else if dlc.owned { 1 } else { 2 });
    list
}

/// The DLC list and the owned ones, from Aurelia's session for the player signed in to Steam
/// here. None without that session, offline, or when Steam doesn't answer in time.
async fn from_account(appid: u32, language: &'static str) -> Option<(Vec<DlcInfo>, HashSet<u32>)> {
    let player = crate::steam_local_stats::active_user().filter(|player| *player != 0)?;
    if !crate::aurelia_steam::linked_for(player).await { return None; }
    let runtime = crate::aurelia_steam::runtime().ok()?;
    let work = runtime.spawn(async move {
        let mut client = SteamClient::new().ok()?;
        client.restore_session().await.ok()?;
        if client.is_offline() || client.steam_id() != Some(BASE + u64::from(player)) { return None; }
        let list = client.steamworks_dlcs(appid, language).await.ok()?;
        let ids: Vec<u32> = list.iter().map(|dlc| dlc.app_id).collect();
        let owned = client.owned_among(appid, &ids).await.ok()?;
        Some((list, owned))
    });
    tokio::time::timeout(ACCOUNT_WAIT, work).await.ok()?.ok().flatten()
}

/// The DLC of an installed Steam game, for the DLC list in its details.
#[tauri::command]
pub(crate) async fn steam_dlcs(state: State<'_, AppState>, id: String) -> Result<Vec<Dlc>, String> {
    let game = crate::find_game(&state, &id).filter(|game| game.installed && game.source == "steam").ok_or(NOT_FOUND)?;
    let Some(appid) = game.source_id.parse::<u32>().ok().filter(|appid| *appid > 0) else { return Ok(Vec::new()) };
    let language = crate::steam_local_stats::steam_language(&state.user.lock().unwrap_or_else(|e| e.into_inner()).settings.language);
    let (installed, disabled) = crate::library::steam::manifest_path(appid)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| from_manifest(&text))
        .unwrap_or_default();
    let entries = match from_account(appid, language).await {
        Some((list, owned)) => account_entries(&list, &owned, &installed),
        None => local_entries(&installed, &disabled),
    };
    if entries.is_empty() { return Ok(Vec::new()); }
    let ids: Vec<u32> = entries.iter().map(|entry| entry.id).collect();
    let store = crate::steam_store::names_and_headers(&ids, language).await.unwrap_or_default();
    Ok(finish(entries, &store))
}

/// Installs DLC the account owns and the installed game lacks, through Aurelia in the same queue
/// as updates. Each one lands in the game's folder and its appmanifest, as Steam puts it there.
#[tauri::command]
pub(crate) async fn steam_install_dlc(app: AppHandle, state: State<'_, AppState>, id: String, dlcs: Vec<String>) -> Result<(), String> {
    let game = crate::find_game(&state, &id).filter(|game| game.installed && game.source == "steam").ok_or(NOT_FOUND)?;
    let mut wanted: Vec<u32> = dlcs.iter().filter_map(|dlc| dlc.trim().parse::<u32>().ok()).filter(|dlc| *dlc > 0).collect();
    wanted.sort_unstable();
    wanted.dedup();
    wanted.truncate(64);
    if wanted.is_empty() { return Err(UNAVAILABLE.into()); }
    crate::log::info(&format!("[steam.dlc] {}: installing {wanted:?}", game.id));
    crate::aurelia_library::install_dlc(&app, &game.id, wanted).map_err(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#""AppState"
{
	"appid"		"100"
	"InstalledDepots"
	{
		"101"
		{
			"manifest"		"1"
			"size"		"10"
		}
		"102"
		{
			"manifest"		"2"
			"size"		"20"
			"dlcappid"		"200"
		}
		"103"
		{
			"manifest"		"3"
			"size"		"30"
			"dlcappid"		"201"
		}
	}
	"UserConfig"
	{
		"language"		"italian"
		"DisabledDLC"		"201,305"
	}
}"#;

    fn info(app_id: u32, name: &str, content_ready: bool, disabled: bool) -> DlcInfo {
        DlcInfo { app_id, name: Some(name.into()), content_ready, disabled }
    }

    #[test]
    fn the_appmanifest_names_installed_and_disabled_dlc() {
        let (installed, disabled) = from_manifest(MANIFEST);
        assert_eq!(installed, [200, 201]);
        assert_eq!(disabled.into_iter().collect::<Vec<_>>(), [201, 305]);
        let local = local_entries(&[200, 201], &BTreeSet::from([201]));
        assert_eq!(local.iter().map(|entry| entry.id).collect::<Vec<_>>(), [200]);
        assert!(local[0].installed && local[0].owned);
    }

    #[test]
    fn ownership_and_depots_decide_the_state() {
        let list = [
            info(200, "Depot on disk", true, false),
            info(300, "No depot, owned", true, false),
            info(301, "Owned, not downloaded", false, false),
            info(302, "Not owned", true, false),
            info(303, "Owned but turned off", true, true),
        ];
        let owned = HashSet::from([300, 301, 303]);
        let entries = account_entries(&list, &owned, &[200, 400]);
        let state = |id: u32| entries.iter().find(|entry| entry.id == id).map(|entry| (entry.owned, entry.installed));
        assert_eq!(state(200), Some((true, true)), "an installed depot means it is owned");
        assert_eq!(state(300), Some((true, true)), "no depot: owned is installed");
        assert_eq!(state(301), Some((true, false)));
        assert_eq!(state(302), Some((false, false)));
        assert_eq!(state(303), Some((true, false)));
        assert_eq!(state(400), Some((true, true)), "installed but missing from the list");
    }

    #[test]
    fn the_list_has_names_art_and_store_pages() {
        let entries = vec![
            Entry { id: 302, name: None, owned: false, installed: false },
            Entry { id: 301, name: Some("Pack".into()), owned: true, installed: false },
            Entry { id: 500, name: None, owned: false, installed: false },
            Entry { id: 200, name: None, owned: true, installed: true },
        ];
        let store = HashMap::from([(302, ("Store name".to_owned(), Some("https://example.invalid/h.jpg".to_owned())))]);
        let list = finish(entries, &store);
        assert_eq!(list.iter().map(|dlc| dlc.id.as_str()).collect::<Vec<_>>(), ["200", "301", "302"], "500 has no page and isn't owned");
        assert_eq!(list[0].title, "DLC 200");
        assert_eq!(list[2].title, "Store name");
        assert_eq!(list[2].art.as_deref(), Some("https://example.invalid/h.jpg"));
        assert_eq!(list[2].store_url.as_deref(), Some("https://store.steampowered.com/app/302/"));
        assert!(list[1].store_url.is_none());
        assert!(list[1].art.as_deref().is_some_and(|art| art.contains("/apps/301/header.jpg")));
    }
}
