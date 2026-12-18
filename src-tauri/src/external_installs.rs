//! Observe external client installs without inferring a download percentage.
use std::collections::HashMap;
use std::sync::{atomic::{AtomicU64, Ordering}, LazyLock, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, State};

use crate::{install::{self, Progress}, launcher, model::Game, store::AppState};

const CHECK_EVERY: Duration = Duration::from_secs(8);
const LIMIT: Duration = Duration::from_secs(12 * 3600);
const CLIENT_MISSING: &str = "external-install-client-missing";
const CLIENT_OPEN_FAILED: &str = "external-install-client-open-failed";
const CLIENT_NOT_CONFIRMED: &str = "external-install-no-confirmation";
const CLIENT_MONITOR_EXPIRED: &str = "external-install-monitor-expired";
static WATCHING: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Stores whose own client installs a game Aster then follows until the library finds it.
/// Epic and Amazon are not here: Aster installs those itself (store_game_operations.rs).
pub fn supports(source: &str) -> bool { matches!(source, "gog" | "itch" | "battlenet" | "ea" | "ubisoft") }

fn tracks_client_wait(source: &str) -> bool { matches!(source, "ea" | "ubisoft") }

#[cfg(windows)]
fn protocol_available(scheme: &str) -> bool {
    use winreg::{enums::{HKEY_CLASSES_ROOT, KEY_READ}, RegKey};
    RegKey::predef(HKEY_CLASSES_ROOT).open_subkey_with_flags(format!(r"{scheme}\shell\open\command"), KEY_READ).is_ok()
}

#[cfg(not(windows))]
fn protocol_available(_scheme: &str) -> bool { false }

fn ea_library_target(client: bool) -> &'static str {
    if client { "origin2://library/open" } else { "https://www.ea.com/ea-app" }
}

#[tauri::command]
pub fn open_ea_library(app: AppHandle) -> Result<(), String> {
    if protocol_available("origin2") && launcher::open_store_target(&app, ea_library_target(true)).is_ok() {
        return Ok(());
    }
    launcher::open_store_target(&app, ea_library_target(false))
}

fn target(source: &str, id: &str, client: bool) -> Option<String> {
    match source {
        "ea" if crate::ea_library::valid_offer(id) => Some(if client {format!("origin2://game/launch/?offerIds={}", id.replace(':', "%3A"))}else{"https://www.ea.com/ea-app".into()}),
        "ubisoft" if crate::playnite_catalog::valid_id(source,id) => Some(if client {format!("uplay://install/{id}")}else{"https://ubisoftconnect.com/".into()}),
        "itch" if id.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == id) => {
            Some(if client { format!("itch://install?game_id={id}") } else { "https://itch.io/app".into() })
        }
        "gog" if !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit()) => {
            Some(if client { format!("goggalaxy://openGameView/{id}") } else { "https://www.gog.com/account".into() })
        }
        _ => None,
    }
}

fn open(app: &AppHandle, game: &Game, require_client: bool) -> Result<(), String> {
    #[cfg(windows)]
    match game.source.as_str() {
        "gog" if game.source_id.parse::<u64>().is_ok() => {
            if let Some(client) = crate::library::galaxy_client() {
                return std::process::Command::new(client).arg(format!("/gameId={}",game.source_id)).arg("/command=installGame")
                    .spawn().map(|_|()).map_err(|e|e.to_string());
            }
        }
        "battlenet" => {
            let id = game.source_id.as_str();
            let url = match id {
                "classic-w3x" | "classic-w3c" => "https://battle.net/support/article/256212",
                "classic-d2x" | "classic-d2" => "https://battle.net/support/article/13867",
                _ if id.starts_with("title-") || id.starts_with("classic-") => "https://account.battle.net/games",
                _ if !id.is_empty() && id.len() <= 48 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_')) => {
                    if let Some(client) = crate::library::battle_client() {
                        return std::process::Command::new(client).arg(format!("--game={id}")).spawn().map(|_|()).map_err(|e|e.to_string());
                    }
                    "https://download.battle.net/"
                }
                _ => return Err("Unknown store game".into()),
            };
            return launcher::open_store_target(app,url);
        }
        _ => {}
    }
    let protocol = match game.source.as_str() {
        "ea" => "origin2",
        "ubisoft" => "uplay",
        "itch" => "itch",
        "gog" => "goggalaxy",
        _ => return Err("Install tracking is unavailable for this store".into()),
    };
    let client = protocol_available(protocol);
    if require_client && !client { return Err(CLIENT_MISSING.into()); }
    let uri = target(&game.source, &game.source_id, client).ok_or("Unknown store game")?;
    launcher::open_store_target(app, &uri).map_err(|error| {
        if require_client {
            crate::log::warn(&format!("external install {} opening launcher failed: {error}", game.source));
            CLIENT_OPEN_FAILED.into()
        } else { error }
    })
}

fn progress(app: &AppHandle, id: &str, state: &str, error: Option<String>) {
    install::publish(app, Progress {
        id: id.to_owned(), state: state.to_owned(), percent: if state == "done" { 100.0 } else { 0.0 },
        error, ..Default::default()
    });
}

pub fn start(app: &AppHandle, game: Game, ask_client: bool) -> Result<(), String> {
    if game.installed || game.is_app() || !supports(&game.source) {
        return Err("Install tracking is unavailable for this store".into());
    }
    let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
    {
        let mut watching = WATCHING.lock().unwrap();
        if watching.contains_key(&game.id) { return Ok(()); }
        if watching.len() >= 24 { return Err("Too many tracked installations".into()); }
        watching.insert(game.id.clone(), ticket);
    }
    let bounded_wait = tracks_client_wait(&game.source);
    let opened = if ask_client { open(app, &game, bounded_wait) } else { Ok(()) };
    {
        let mut watching = WATCHING.lock().unwrap();
        if watching.get(&game.id) != Some(&ticket) { return Ok(()); }
        if let Err(error) = opened {
            watching.remove(&game.id);
            return Err(error);
        }
        progress(app, &game.id, "client", None);
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let began = Instant::now();
        let mut last_evidence = began;
        let mut last_state = "client";
        loop {
            if WATCHING.lock().unwrap().get(&game.id) != Some(&ticket) { break; }
            let detected = crate::library::external_install_state(&game.source, &game.source_id);
            if matches!(&detected, crate::library::ExternalInstall::Incomplete) { last_evidence = Instant::now(); }
            let no_confirmation = bounded_wait && crate::client_lifecycle::launcher_wait_expired(&detected, last_evidence.elapsed());
            let mut watching = WATCHING.lock().unwrap();
            let current = watching.get(&game.id) == Some(&ticket);
            let state = crate::client_lifecycle::install_event(detected, no_confirmation || began.elapsed() >= LIMIT, current);
            if !current { break; } // stop() already cleared this ticket; a newer one may own this ID.
            if state == "done" {
                watching.remove(&game.id);
                progress(&app, &game.id, state, None);
                break;
            }
            if state == "untracked" {
                watching.remove(&game.id);
                let reason = bounded_wait.then(|| if no_confirmation { CLIENT_NOT_CONFIRMED } else { CLIENT_MONITOR_EXPIRED });
                if let Some(reason) = reason { crate::log::info(&format!("external install {}: {reason}", game.source)); }
                progress(&app, &game.id, "untracked", reason.map(str::to_owned));
                break;
            }
            if state != last_state {
                last_state = state;
                progress(&app, &game.id, state, None);
            }
            drop(watching);
            std::thread::sleep(CHECK_EVERY);
        }
    });
    Ok(())
}

pub fn stop(app: &AppHandle, id: &str) {
    let mut watching = WATCHING.lock().unwrap();
    let removed = watching.remove(id).is_some();
    let bounded_wait = id.split_once(':').is_some_and(|(source, _)| tracks_client_wait(source));
    if removed || !bounded_wait { progress(app, id, "untracked", None); }
}

#[tauri::command]
pub async fn open_install_client(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    let game = crate::find_game(&state, &id).ok_or("Game not found")?;
    if game.source == "steam" {
        let target = crate::steam_install::client_target(&id)?;
        return launcher::open_external_window(app, target).await;
    }
    if game.source == "ea" { return open_ea_library(app); }
    tauri::async_runtime::spawn_blocking(move || open(&app, &game, false)).await.map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn resume_external_install(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    let game = crate::find_game(&state, &id).ok_or("Game not found")?;
    start(&app, game, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ea_library_uses_the_client_or_official_download_site() {
        assert_eq!(ea_library_target(true), "origin2://library/open");
        assert_eq!(ea_library_target(false), "https://www.ea.com/ea-app");
    }

    #[test]
    fn epic_and_amazon_never_open_their_store_apps() {
        for (source, id) in [("amazon", "amzn1.adg.product.fixture"), ("epic", "An_Offer")] {
            assert!(!supports(source));
            assert!(target(source, id, true).is_none() && target(source, id, false).is_none());
        }
    }

    #[test]
    fn selects_only_known_clients_and_keeps_gog_identity() {
        assert_eq!(target("gog", "1207654321", true).as_deref(), Some("goggalaxy://openGameView/1207654321"));
        assert_eq!(target("gog", "1207654321", false).as_deref(), Some("https://www.gog.com/account"));
        assert!(target("gog", "1?open=https://example.com", true).is_none());
        assert!(target("epic", "../bad", true).is_none());
        assert!(target("steam", "1200", true).is_none());
    }
}
