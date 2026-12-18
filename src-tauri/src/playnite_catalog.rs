//! Explicit, read-only import from the Playnite library selected by the player.
use crate::model::{Game, Launch};
use serde::Deserialize;
use std::{collections::BTreeSet, path::PathBuf};
use tauri::{AppHandle, Manager};

#[derive(Deserialize)]
struct Row {
    id: String,
    name: String,
}
#[derive(Deserialize)]
struct ResultSet {
    path: PathBuf,
    items: Vec<Row>,
}

pub(crate) fn valid_id(provider: &str, id: &str) -> bool {
    match provider {
        "ubisoft" => id
            .parse::<u64>()
            .is_ok_and(|n| n > 0 && n.to_string() == id),
        "ea" => crate::ea_library::valid_offer(id),
        _ => false,
    }
}
pub(crate) fn saved(app: &AppHandle, provider: &str) -> Result<PathBuf, String> {
    let _ = app;
    Ok(crate::paths::get().local_file(&format!("playnite-{provider}-database.json")))
}
pub(crate) async fn read_collection(
    app: &AppHandle,
    provider: &'static str,
    interactive: bool,
) -> Result<Vec<Game>, String> {
    let settings = saved(app, provider)?;
    let path = std::fs::read(&settings)
        .ok()
        .and_then(|b| serde_json::from_slice::<PathBuf>(&b).ok())
        .or_else(|| {
            std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Playnite/library/games.db"))
        })
        .unwrap_or_default();
    let exe = app
        .path()
        .resource_dir()
        .map_err(|e| e.to_string())?
        .join("PlayniteCatalog/Catalog.exe");
    let mut cmd = tokio::process::Command::new(exe);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let output = cmd
        .arg(provider)
        .arg(path)
        .arg(if interactive { "choose" } else { "refresh" })
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(match output.status.code() {
            Some(3) => "Selection cancelled",
            _ => "Could not read the selected Playnite library",
        }
        .into());
    }
    let rows: ResultSet =
        serde_json::from_slice(&output.stdout).map_err(|_| "Invalid Playnite library response")?;
    let mut games = Vec::new();
    let mut seen = BTreeSet::new();
    for row in rows.items {
        if !valid_id(provider, &row.id)
            || row.name.trim().is_empty()
            || !seen.insert(row.id.clone())
        {
            continue;
        }
        let uri = if provider == "ubisoft" {
            format!("uplay://launch/{}/0", row.id)
        } else {
            format!("origin2://game/launch/?offerIds={}", row.id.replace(':', "%3A"))
        };
        let mut g = Game::new(provider, row.id, row.name, Launch::Uri { uri });
        g.installed = false;
        games.push(g)
    }
    if interactive {
        if let Some(dir) = settings.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?
        }
        std::fs::write(
            settings,
            serde_json::to_vec(&rows.path).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(games)
}
pub(crate) async fn disconnect(app: &AppHandle, provider: &str) -> Result<(), String> {
    match std::fs::remove_file(saved(app, provider)?) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_foreign_offer_and_protocol_payloads() {
        assert!(valid_id("ea", "Origin.OFR.50.0.1"));
        assert!(valid_id("ea", "OFB-EAST:123"));
        assert!(valid_id("ubisoft", "123"));
        assert!(!valid_id("ubisoft", "123/4"));
        assert!(!valid_id("ea", "a&another=1"));
    }
}

pub(crate) async fn achievements(
    app: &AppHandle,
    game: &Game,
    choose: bool,
) -> Result<Vec<crate::model::Achievement>, String> {
    let valid = match game.source.as_str() {
        "ea" => valid_id("ea", &game.source_id),
        "battlenet" => game.source_id.eq_ignore_ascii_case("wow"),
        _ => false,
    };
    if !valid {
        return Err("Achievements unavailable for this game".into());
    }
    let state = app.state::<crate::store::AppState>();
    let selected = state
        .user
        .lock()
        .unwrap()
        .success_story_profiles
        .get(&game.source)
        .cloned();
    if !choose && selected.is_none() {
        return Err("Select a Playnite profile to read its SuccessStory achievements".into());
    }
    let initial = selected
        .or_else(|| {
            std::env::var_os("APPDATA").map(|v| PathBuf::from(v).join("Playnite/library/games.db"))
        })
        .unwrap_or_default();
    let exe = app
        .path()
        .resource_dir()
        .map_err(|e| e.to_string())?
        .join("PlayniteCatalog/Catalog.exe");
    let mut cmd = tokio::process::Command::new(exe);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let output = cmd
        .arg(&game.source)
        .arg(initial)
        .arg(if choose {
            "choose-achievements"
        } else {
            "read-achievements"
        })
        .arg(&game.source_id)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(match output.status.code() {
            Some(3) => "Selection cancelled",
            Some(6) => "No unique store ID for this game in the selected Playnite profile",
            Some(7) => {
                "No verified SuccessStory achievements for this game in the selected profile"
            }
            _ => "Could not read the selected Playnite library",
        }
        .into());
    }
    #[derive(Deserialize)]
    struct Snapshot {
        path: PathBuf,
        items: Vec<crate::model::Achievement>,
    }
    let snapshot: Snapshot =
        serde_json::from_slice(&output.stdout).map_err(|_| "Invalid Playnite library response")?;
    if choose {
        let mut user = state.user.lock().unwrap();
        let previous = user.success_story_profiles.insert(game.source.clone(), snapshot.path);
        if let Err(error) = state.save_user_checked(&user) {
            if let Some(path) = previous {
                user.success_story_profiles.insert(game.source.clone(),path);
            } else {
                user.success_story_profiles.remove(&game.source);
            }
            return Err(error);
        }
    }
    Ok(snapshot.items)
}

#[tauri::command]
pub async fn choose_success_story_profile(app: AppHandle, id: String) -> Result<(), String> {
    let game =
        crate::find_game(&app.state::<crate::store::AppState>(), &id).ok_or("Game not found")?;
    achievements(&app, &game, true).await.map(|_| ())
}
