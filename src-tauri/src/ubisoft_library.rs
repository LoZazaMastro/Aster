//! Use the original Playnite Ubisoft Connect 2.11 product-cache decoder.
//! The helper returns only base game IDs and display titles.
use crate::{
    model::{Game, Launch},
    playnite_catalog::valid_id,
};
use serde::Deserialize;
use tauri::{AppHandle, Manager};

#[derive(Deserialize)]
struct Product {
    id: String,
    name: String,
}

fn games(bytes: &[u8]) -> Result<Vec<Game>, String> {
    let items: Vec<Product> =
        serde_json::from_slice(bytes).map_err(|_| "Invalid Ubisoft Connect library")?;
    let found = items.len();
    let list: Vec<Game> = items
        .into_iter()
        .filter(|p| valid_id("ubisoft", &p.id) && !p.name.trim().is_empty())
        .map(|p| {
            let launch = Launch::Uri {
                uri: format!("uplay://launch/{}/0", p.id),
            };
            let mut game = Game::new("ubisoft", p.id, p.name, launch);
            game.installed = false;
            game
        })
        .collect();
    crate::log::info(&format!(
        "ubisoft library from Ubisoft Connect's cache: {found} games found, {} kept, {} dropped (no id or no name)",
        list.len(),
        found - list.len()
    ));
    Ok(list)
}

pub(crate) async fn read_collection(
    app: &AppHandle,
    interactive: bool,
) -> Result<Vec<Game>, String> {
    if !interactive
        && crate::playnite_catalog::saved(app, "ubisoft")?
            .try_exists()
            .map_err(|e| e.to_string())?
    {
        return crate::playnite_catalog::read_collection(app, "ubisoft", false).await;
    }
    let path = app
        .path()
        .resource_dir()
        .map_err(|e| e.to_string())?
        .join("PlayniteCatalog/Ubisoft/UbisoftCatalog.exe");
    let mut cmd = tokio::process::Command::new(path);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let out = cmd
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| e.to_string())?;
    match out.status.code() {
        Some(0) => {
            let list = games(&out.stdout)?;
            if interactive {
                disconnect(app).await?;
            }
            Ok(list)
        }
        Some(4) => Err("Open Ubisoft Connect and let your library sync first.".into()),
        _ => Err("Could not read the Ubisoft Connect game catalog.".into()),
    }
}
pub(crate) async fn read_playnite(app: &AppHandle) -> Result<Vec<Game>, String> {
    crate::playnite_catalog::read_collection(app, "ubisoft", true).await
}
pub(crate) async fn disconnect(app: &AppHandle) -> Result<(), String> {
    crate::playnite_catalog::disconnect(app, "ubisoft").await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_ids_and_preserves_uninstalled_state() {
        let games =
            games(br#"[{"id":"42","name":"Sample"},{"id":"42/8","name":"Invalid"}]"#).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].source_id, "42");
        assert!(!games[0].installed);
    }
}
