use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use reqwest::Client;
use serde::Serialize;
use serde_json::Value;
use tauri::State;

use crate::model::{Achievement, Game};
use crate::emulator_achievements::Provider;
use crate::store::AppState;

const API: &str = "https://retroachievements.org/API";
const MAX_RESPONSE: usize = 4 * 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    retro_user: String,
    retro_key_saved: bool,
    /// The emulators are signed in too (E59).
    retro_emulators: bool,
    rpcs3_folder: String,
    retro_game: Option<u32>,
}

#[tauri::command]
pub fn achievement_link_status(state: State<'_, AppState>, id: Option<String>) -> Status {
    let user = state.user.lock().unwrap();
    Status {
        retro_user: user.accounts.retro_user.clone(),
        retro_key_saved: !user.accounts.retro_key.trim().is_empty(),
        retro_emulators: !user.accounts.retro_token.is_empty(),
        rpcs3_folder: user.rpcs3_trophy_folder.clone(),
        retro_game: id.and_then(|id| user.retro_games.get(&id).copied()),
    }
}

#[tauri::command]
pub fn set_rpcs3_trophy_folder(state: State<'_, AppState>, folder: String) -> Result<(), String> {
    let value = if folder.is_empty() {
        String::new()
    } else {
        crate::rpcs3_trophies::profile(Path::new(&folder)).ok_or("Choose a trophy folder under the RPCS3 user profile")?;
        folder
    };
    let mut user = state.user.lock().unwrap();
    let original = std::mem::replace(&mut user.rpcs3_trophy_folder, value);
    if let Err(error) = state.save_user_checked(&user) {
        user.rpcs3_trophy_folder = original;
        return Err(error);
    }
    Ok(())
}

/// Andrea, 11 Dec (E92): Aster installs RPCS3 itself, so its trophies are linked by themselves, in the
/// background, with no question: at startup and after each game until a folder is linked. RPCS3 makes the
/// folder on its first run. Settings → RPCS3 trophies still lets the folder be changed or removed; once a
/// folder is there (chosen or found) this does nothing more.
pub(crate) fn auto_link_rpcs3(app: tauri::AppHandle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tauri::Manager;
    static RUNNING: AtomicBool = AtomicBool::new(false);
    // Never a reason for Aster not to start: without its data yet, it simply waits for the next chance.
    let Some(state) = app.try_state::<AppState>() else { return };
    if !state.user.lock().unwrap().rpcs3_trophy_folder.is_empty() { return; }
    if RUNNING.swap(true, Ordering::AcqRel) { return; }
    tauri::async_runtime::spawn(async move {
        let found = crate::emulators::emulator_discover(app.clone(), None).await;
        RUNNING.store(false, Ordering::Release);
        let Ok(found) = found else { return };
        let folders = found.rpcs3_trophy_folders();
        // The first RPCS3 user (00000001) is the one RPCS3 starts with; otherwise the first found.
        let Some(folder) = folders.iter().find(|folder| folder.contains("00000001")).or(folders.first()).cloned() else { return };
        if crate::rpcs3_trophies::profile(Path::new(&folder)).is_none() { return; }
        let Some(state) = app.try_state::<AppState>() else { return };
        let mut user = state.user.lock().unwrap();
        if !user.rpcs3_trophy_folder.is_empty() { return; }
        user.rpcs3_trophy_folder = folder.clone();
        match state.save_user_checked(&user) {
            Ok(()) => crate::log::info(&format!("RPCS3 trophies linked by themselves ({} folder(s) found)", folders.len())),
            Err(error) => {
                user.rpcs3_trophy_folder.clear();
                crate::log::warn(&format!("RPCS3 trophies: the folder found could not be saved: {error}"));
            }
        }
    });
}

#[tauri::command]
pub async fn set_retro_game(state: State<'_, AppState>, id: String, retro_game: Option<u32>) -> Result<(), String> {
    let game = crate::find_game(&state, &id).ok_or("Game not found")?;
    if game.source != "custom" || game.is_app() || Provider::for_game(&game).is_some() || retro_game == Some(0) {
        return Err("Choose an imported game and its RetroAchievements ID".into());
    }
    let verified = if let Some(retro_game) = retro_game {
        let (account, key, original) = {
            let user = state.user.lock().unwrap();
            (user.accounts.retro_user.clone(), user.accounts.retro_key.clone(), user.retro_games.get(&id).copied())
        };
        if !valid_identity(&account, &key) { return Err("Connect RetroAchievements in Settings".into()); }
        let data = query("API_GetGameInfoAndUserProgress.php", &account, &key, Some(retro_game)).await?;
        retro_list(&data, retro_game)?;
        Some((account, key, original))
    } else {
        None
    };
    let mut user = state.user.lock().unwrap();
    if let Some((account, key, original)) = verified {
        if user.accounts.retro_user != account || user.accounts.retro_key != key || user.retro_games.get(&id).copied() != original {
            return Err("RetroAchievements settings changed. Try again.".into());
        }
    }
    if user.retro_games.get(&id).copied() == retro_game { return Ok(()); }
    let original = user.retro_games.remove(&id);
    if let Some(value) = retro_game { user.retro_games.insert(id.clone(), value); }
    if let Err(error) = state.save_user_checked(&user) {
        user.retro_games.remove(&id);
        if let Some(value) = original { user.retro_games.insert(id, value); }
        return Err(error);
    }
    Ok(())
}

fn valid_identity(account: &str, key: &str) -> bool {
    !account.is_empty() && account.len() <= 40 && account.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_') &&
        (24..=128).contains(&key.len()) && key.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

pub(crate) fn client() -> Result<&'static Client, String> {
    static CLIENT: OnceLock<Result<Client, reqwest::Error>> = OnceLock::new();
    CLIENT.get_or_init(|| Client::builder().https_only(true).redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12)).user_agent("Aster/0.1").build())
        .as_ref().map_err(|_| "RetroAchievements unavailable".into())
}

async fn query(route: &str, account: &str, key: &str, game: Option<u32>) -> Result<Value, String> {
    let mut request = client()?.get(format!("{API}/{route}")).query(&[("u", account), ("y", key)]);
    if let Some(id) = game { request = request.query(&[("g", id)]); }
    read_answer(request).await
}

async fn read_answer(request: reqwest::RequestBuilder) -> Result<Value, String> {
    let mut response = request.send().await.map_err(|_| "RetroAchievements unavailable")?;
    if !response.status().is_success() {
        return Err("RetroAchievements could not verify the account or game".into());
    }
    let mut content = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "RetroAchievements unavailable")? {
        if content.len() + chunk.len() > MAX_RESPONSE { return Err("RetroAchievements response too large".into()); }
        content.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&content).map_err(|_| "RetroAchievements unavailable".into())
}

#[tauri::command]
pub async fn link_retro_achievements(state: State<'_, AppState>, account: String, key: String, password: Option<String>) -> Result<(), String> {
    let account = account.trim();
    let mut key = key.trim().to_owned();
    let password = password.unwrap_or_default();
    // Andrea, 11 Dec (E59): the password only adds the emulators to an account already connected: the key stays.
    if key.is_empty() && !password.is_empty() {
        let user = state.user.lock().unwrap();
        if user.accounts.retro_user.eq_ignore_ascii_case(account) { key = user.accounts.retro_key.clone(); }
    }
    if account.is_empty() != key.is_empty() || (!account.is_empty() && !valid_identity(account, &key)) {
        return Err("Enter your RetroAchievements username and Web API key".into());
    }
    if !account.is_empty() {
        let profile = query("API_GetUserProfile.php", account, &key, None).await?;
        if profile.get("User").and_then(Value::as_str).filter(|user| !user.is_empty()).is_none() {
            return Err("RetroAchievements could not verify the account or game".into());
        }
    }
    let token = if account.is_empty() { Some(String::new()) }
        else if password.is_empty() { None }
        else { Some(emulator_token(account, &password).await?) };
    let (settings, login) = {
        let mut user = state.user.lock().unwrap();
        let same_account = user.accounts.retro_user.eq_ignore_ascii_case(account);
        let old_user = std::mem::replace(&mut user.accounts.retro_user, account.to_owned());
        let old_key = std::mem::replace(&mut user.accounts.retro_key, key.clone());
        // A new account without a password leaves the emulators signed out rather than on the old account.
        let next_token = token.clone().unwrap_or_else(|| if same_account { user.accounts.retro_token.clone() } else { String::new() });
        let old_token = std::mem::replace(&mut user.accounts.retro_token, next_token);
        if let Err(error) = state.save_user_checked(&user) {
            user.accounts.retro_user = old_user;
            user.accounts.retro_key = old_key;
            user.accounts.retro_token = old_token;
            return Err(error);
        }
        let changed = user.accounts.retro_token != old_token || !same_account;
        (user.settings.clone(), changed.then(|| (user.accounts.retro_user.clone(), user.accounts.retro_token.clone())))
    };
    if let Some((user, token)) = login {
        tauri::async_runtime::spawn_blocking(move || {
            let login = (!token.is_empty()).then(|| crate::emulators::retro_login::Login { user: &user, token: &token });
            crate::emulators::retro_login::apply_all(&settings, login.as_ref());
        }).await.map_err(|_| "Could not save the emulator settings")?;
    }
    Ok(())
}

/// The emulators sign in with RetroAchievements' own login token, the one EmuDeck and the emulators ask for with the
/// password. The password is sent once to retroachievements.org and never stored.
async fn emulator_token(account: &str, password: &str) -> Result<String, String> {
    if password.len() > 256 { return Err("RetroAchievements did not accept the password".into()); }
    let response = client()?.post("https://retroachievements.org/dorequest.php")
        .form(&[("r", "login2"), ("u", account), ("p", password)])
        .send().await.map_err(|_| "RetroAchievements unavailable")?;
    let status = response.status();
    let data: Value = response.json().await.map_err(|_| "RetroAchievements unavailable")?;
    let token = data.get("Token").and_then(Value::as_str).unwrap_or_default();
    if !status.is_success() || data.get("Success").and_then(Value::as_bool) != Some(true)
        || token.is_empty() || token.len() > 128 || !token.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err("RetroAchievements did not accept the password".into());
    }
    Ok(token.to_owned())
}
// RetroAchievements v1 sends UTC date strings with a space before the time.
fn retro_date(value: &str) -> Option<i64> {
    let (date, clock) = value.split_once(' ').or_else(|| value.split_once('T'))?;
    let mut date = date.split('-');
    let year = date.next()?.parse().ok()?;
    let month = time::Month::try_from(date.next()?.parse::<u8>().ok()?).ok()?;
    let day = date.next()?.parse().ok()?;
    if date.next().is_some() { return None; }
    let clock = clock.strip_suffix('Z').unwrap_or(clock);
    let clock = match clock.split_once('.') {
        Some((base, fraction)) if !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit()) => base,
        Some(_) => return None,
        None => clock,
    };
    let mut clock = clock.split(':');
    let hour = clock.next()?.parse().ok()?;
    let minute = clock.next()?.parse().ok()?;
    let second = clock.next()?.parse().ok()?;
    if clock.next().is_some() { return None; }
    let date = time::Date::from_calendar_date(year, month, day).ok()?;
    let clock = time::Time::from_hms(hour, minute, second).ok()?;
    Some(time::PrimitiveDateTime::new(date, clock).assume_utc().unix_timestamp())
}

fn retro_entry(row: &Value, unlocked: bool, unlocked_at: Option<i64>) -> Option<Achievement> {
    let name = row.get("Title").and_then(Value::as_str).filter(|v| !v.is_empty())?;
    let badge = row.get("BadgeName").and_then(Value::as_str).filter(|value|
        !value.is_empty() && value.len() <= 20 && value.bytes().all(|byte| byte.is_ascii_digit()));
    let icon = badge.map(|badge| format!("https://media.retroachievements.org/Badge/{badge}{}.png", if unlocked { "" } else { "_lock" }));
    Some(Achievement {
        provider_id: None,
        name: name.to_owned(), description: row.get("Description").and_then(Value::as_str).unwrap_or_default().to_owned(),
        icon, unlocked, unlocked_at, rarity: None, gamerscore: None, progress: None, secret: false,
    })
}

fn retro_list(data: &Value, game: u32) -> Result<Vec<Achievement>, String> {
    let actual = data.get("ID").and_then(Value::as_u64);
    if actual != Some(u64::from(game)) { return Err("RetroAchievements game ID did not match".into()); }
    let items = match data.get("Achievements") {
        Some(Value::Object(items)) if items.len() <= 3000 => items,
        Some(Value::Array(items)) if items.is_empty() => return Ok(Vec::new()),
        _ => return Err("RetroAchievements progress unavailable".into()),
    };
    let mut list = Vec::with_capacity(items.len());
    for row in items.values() {
        let dates = ["DateEarnedHardcore", "DateEarned"].map(|field|
            row.get(field).and_then(Value::as_str).filter(|value| !value.is_empty()));
        let unlocked = dates.iter().any(Option::is_some);
        let unlocked_at = dates.into_iter().flatten().find_map(retro_date);
        list.push(retro_entry(row, unlocked, unlocked_at).ok_or("RetroAchievements progress unavailable")?);
    }
    Ok(list)
}

pub async fn custom_achievements(state: &AppState, mut game: Game) -> Result<Vec<Achievement>, String> {
    if let Some(provider) = Provider::for_game(&game) {
        let folder = {
            let user = state.user.lock().unwrap();
            // The library can have been deserialized from disk before the new scan.
            if game.emulated_title_path.is_none() {
                game.emulated_title_path = user.custom.iter().find(|entry| entry.id == game.source_id)
                    .and_then(|entry| entry.rom_path.clone());
            }
            user.rpcs3_trophy_folder.clone()
        };
        return tauri::async_runtime::spawn_blocking(move || provider.list(&game, &folder))
            .await.map_err(|_| "Could not load local achievements")?;
    }
    let (account, key, id) = retro_context(state, &game).await?;
    let data = query("API_GetGameInfoAndUserProgress.php", &account, &key, Some(id)).await?;
    retro_list(&data, id)
}

pub(crate) fn notification_provider(game: &Game) -> Option<&'static str> {
    match Provider::for_game(game) {
        Some(Provider::Rpcs3) => Some("rpcs3"),
        Some(Provider::ShadPs4) => Some("shadps4"),
        Some(Provider::Vita3k) => Some("vita3k"),
        Some(Provider::Xenia) => Some("xenia"),
        None if game.source == "custom" && !game.is_app() && game.emulation_platform.as_deref()
            .and_then(crate::retro_identify::console).is_some() => Some("retroachievements"),
        None => None,
    }
}

/// Recent unlocks carry an achievement ID and confirmed title and timestamp.
/// https://api-docs.retroachievements.org/v1/get-user-recent-achievements
pub(crate) async fn retro_recent_unlocks(state: &AppState, game: &Game, started_at: i64, checked_at: i64)
    -> Result<Vec<(u32, Achievement)>, String> {
    let (account, key, id) = retro_context(state, game).await?;
    let minutes = (checked_at.saturating_sub(started_at) / 60 + 1).clamp(5, 60);
    let request = client()?.get(format!("{API}/API_GetUserRecentAchievements.php"))
        .query(&[("u", &account), ("y", &key)]).query(&[("m", minutes)]);
    let data = read_answer(request).await?;
    let user = state.user.lock().unwrap();
    if user.accounts.retro_user != account || user.accounts.retro_key != key
        || user.retro_games.get(&game.id).is_some_and(|id_now| *id_now != id) {
        return Err("RetroAchievements settings changed. Try again.".into());
    }
    drop(user);
    retro_recent_rows(&data, id, started_at, checked_at)
}

fn retro_recent_rows(data: &Value, game: u32, started_at: i64, checked_at: i64) -> Result<Vec<(u32, Achievement)>, String> {
    let rows = data.as_array().filter(|rows| rows.len() <= 3000).ok_or("RetroAchievements progress unavailable")?;
    Ok(rows.iter().filter_map(|row| {
        if row.get("GameID").and_then(Value::as_u64) != Some(u64::from(game)) { return None; }
        let id = u32::try_from(row.get("AchievementID")?.as_u64()?).ok().filter(|id| *id != 0)?;
        let when = retro_date(row.get("Date")?.as_str()?)?;
        if !(started_at..=checked_at).contains(&when) { return None; }
        Some((id, retro_entry(row, true, Some(when))?))
    }).collect())
}

async fn retro_context(state: &AppState, game: &Game) -> Result<(String, String, u32), String> {
    let (account, key, stored, rom) = {
        let user = state.user.lock().unwrap();
        let rom = user.custom.iter().find(|entry| entry.id == game.source_id).and_then(|entry| {
            let platform = crate::emulators::game_emulation_platform(entry, &user.settings)?;
            Some((entry.rom_path.clone()?, platform))
        });
        (user.accounts.retro_user.clone(), user.accounts.retro_key.clone(), user.retro_games.get(&game.id).copied(), rom)
    };
    if !valid_identity(&account, &key) { return Err("Connect RetroAchievements in Settings".into()); }
    let id = match stored {
        Some(id) => id,
        None => identify(state, game, &account, &key, rom).await?,
    };
    Ok((account, key, id))
}

/// Andrea, 11 Dec (E60): an emulated game without an ID finds its RetroAchievements game by itself, and keeps it.
async fn identify(state: &AppState, game: &Game, account: &str, key: &str, rom: Option<(String, &'static str)>) -> Result<u32, String> {
    use crate::retro_identify::{self as identify, Found};
    let Some((path, platform)) = rom else { return Err("Set this game’s RetroAchievements ID in its achievement list".into()) };
    let console = identify::console(platform).ok_or(identify::CONSOLE_UNSUPPORTED)?;
    let list = identify::game_list(console, account, key).await?;
    let rom_path = path.clone();
    let hash = tauri::async_runtime::spawn_blocking(move || identify::rom_hash(Path::new(&rom_path), platform))
        .await.ok().flatten();
    let stem = Path::new(&path).file_stem().and_then(|stem| stem.to_str()).unwrap_or_default().to_owned();
    let id = match identify::find(&list, hash.as_deref(), &[game.name.as_str(), stem.as_str()]) {
        Found::Game(id) => id,
        Found::VersionUnsupported => return Err(identify::VERSION_UNSUPPORTED.into()),
        Found::Missing => return Err(identify::NOT_FOUND.into()),
    };
    crate::log::info(&format!("retroachievements: {} recognised as game {id} ({})", game.id, if hash.is_some() { "ROM fingerprint or title" } else { "title" }));
    let mut user = state.user.lock().unwrap();
    if !user.retro_games.contains_key(&game.id) {
        user.retro_games.insert(game.id.clone(), id);
        if state.save_user_checked(&user).is_err() { user.retro_games.remove(&game.id); }
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn refuses_mismatched_title_and_reads_unlocked_badges() {
        let payload = json!({"ID":42,"Achievements":{"1":{"Title":"Completed","Description":"Task",
            "BadgeName":"0103","DateEarned":"2023-11-14 22:13:20"},"2":{"Title":"Open","BadgeName":"0105"}}});
        assert!(retro_list(&payload, 41).is_err());
        let rows = retro_list(&payload, 42).unwrap();
        let earned = rows.iter().find(|row| row.name == "Completed").unwrap();
        assert!(earned.unlocked && earned.icon.as_deref().is_some_and(|url| url.ends_with("0103.png")));
        assert_eq!(earned.unlocked_at, Some(1_700_000_000));
        assert!(rows.iter().any(|row| !row.unlocked && row.icon.as_deref().is_some_and(|url| url.ends_with("0105_lock.png"))));
        assert!(retro_list(&json!({"ID":42}), 42).is_err());
    }

    #[test]
    fn recent_unlocks_only_match_the_game_and_session() {
        let payload = json!([
            {"GameID":42,"AchievementID":7,"Title":"Now","Date":"2023-11-14 22:13:20","BadgeName":"0103"},
            {"GameID":43,"AchievementID":8,"Title":"Other game","Date":"2023-11-14 22:13:20"},
            {"GameID":42,"AchievementID":9,"Title":"Previous play","Date":"2023-11-14 22:13:19"},
            {"GameID":42,"AchievementID":10,"Title":"Future","Date":"2023-11-14 22:13:22"},
            {"GameID":42,"AchievementID":11,"Title":"Bad date","Date":"2023-02-31 22:13:20"}
        ]);
        let result = retro_recent_rows(&payload, 42, 1_700_000_000, 1_700_000_001).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!((result[0].0, result[0].1.unlocked_at), (7, Some(1_700_000_000)));
        assert_eq!(retro_date("2023-11-14T22:13:20.501Z"), Some(1_700_000_000));
        assert!(retro_recent_rows(&json!({"Message":"rate limited"}), 42, 1_700_000_000, 1_700_000_001).is_err());
    }
}
