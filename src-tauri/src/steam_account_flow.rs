use super::{
    parse_steam_owned, parse_token, steam_achievement, steam_account_web, steam_progress,
    OwnedSteam, STEAM_EXPIRED, STEAM_NOT_SIGNED_IN, STEAM_NO_ANSWER,
};
use crate::model::{Achievement, Achievements};
use crate::store::{Accounts, AppState};
use serde_json::{json, Value};
use steam_account_web::{fields, Call, Site};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder};

type Identity = (bool, Option<u64>);
type Replies = Vec<Result<Vec<u8>, String>>;

pub(crate) fn identity(accounts: &Accounts) -> Identity {
    let id = accounts.steam_account_id.or_else(|| parse_token(&accounts.steam_token).map(|(id, _)| id));
    (accounts.steam_signed_in, id)
}

fn current(app: &AppHandle) -> Identity {
    identity(&app.state::<AppState>().user.lock().unwrap().accounts)
}

fn save_link(app: &AppHandle, id: Option<u64>, expected: Option<Identity>) -> Result<bool, String> {
    let state = app.state::<AppState>();
    let mut cache = state.cache.lock().unwrap();
    let mut user = state.user.lock().unwrap();
    let before = identity(&user.accounts);
    if expected.is_some_and(|expected| expected != before) { return Ok(false); }
    if before.0 == id.is_some() && user.accounts.steam_account_id == id && user.accounts.steam_token.is_empty() {
        return Ok(true);
    }
    let old_token = std::mem::take(&mut user.accounts.steam_token);
    let old_id = std::mem::replace(&mut user.accounts.steam_account_id, id);
    user.accounts.steam_signed_in = id.is_some();
    if let Err(error) = state.save_user_checked(&user) {
        user.accounts.steam_signed_in = before.0;
        user.accounts.steam_account_id = old_id;
        user.accounts.steam_token = old_token;
        return Err(error);
    }
    if id.is_some() && before.1.is_some() && before.1 != id {
        cache.owned_steam.clear();
        cache.library.retain(|game| game.installed || game.source != "steam");
        state.save_cache(&cache);
    }
    Ok(true)
}

async fn read_linked(app: &AppHandle, site: Site, recover: bool, calls: Vec<Call>) -> Result<(u64, Replies), String> {
    static RECOVERY_TRIED: AtomicBool = AtomicBool::new(false);
    let before = current(app);
    if !before.0 && (!recover || RECOVERY_TRIED.swap(true, Ordering::Relaxed)) {
        return Err(STEAM_NOT_SIGNED_IN.into());
    }
    let result = steam_account_web::read(app, site, false, before.1.filter(|_| before.0), calls).await;
    match result {
        Ok((id, answers)) if save_link(app, Some(id), Some(before))? => Ok((id, answers)),
        Ok(_) => Err(STEAM_NOT_SIGNED_IN.into()),
        Err(_) if !before.0 => Err(STEAM_NOT_SIGNED_IN.into()),
        Err(error) => {
            if error == STEAM_EXPIRED && matches!(site, Site::Store) {
                let state = app.state::<AppState>();
                let mut user = state.user.lock().unwrap();
                if identity(&user.accounts) == before {
                    // Retain the previous owner's ID until a new explicit sign-in.
                    user.accounts.steam_signed_in = false;
                    state.save_user(&user);
                }
            }
            Err(error)
        }
    }
}

fn one_answer(mut replies: Replies) -> Result<Vec<u8>, String> {
    replies.pop().ok_or_else(|| STEAM_NO_ANSWER.to_string())?
}

pub async fn steam_sign_in(app: &AppHandle) -> Result<(), String> {
    let (id, replies) = steam_account_web::read(app, Site::Store, true, None, vec![Call::owned()?]).await?;
    save_link(app, Some(id), None)?;
    crate::log::info("steam: signed in via the web session");
    match one_answer(replies).and_then(|bytes| decode_owned(&bytes)) {
        Ok(owned) => {
            let state = app.state::<AppState>();
            let mut cache = state.cache.lock().unwrap();
            let user = state.user.lock().unwrap();
            if identity(&user.accounts) == (true, Some(id)) {
                cache.owned_steam = owned;
                state.save_cache(&cache);
            }
        }
        Err(error) => crate::log::warn(&format!("steam: signed in, library sync will retry ({error})")),
    }
    Ok(())
}

pub async fn steam_owned(app: &AppHandle) -> Result<(u64, Vec<OwnedSteam>), String> {
    let (id, replies) = read_linked(app, Site::Store, false, vec![Call::owned()?]).await?;
    Ok((id, decode_owned(&one_answer(replies)?)?))
}

fn decode_owned(bytes: &[u8]) -> Result<Vec<OwnedSteam>, String> {
    let mut games = Vec::new();
    let mut count = None;
    fields(bytes, |tag, wire| {
        match tag {
            8 => count = Some(wire.read_uint32()?),
            18 => games.push(wire.read_bytes()?),
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    let games = games.iter().map(|bytes| {
        let (mut appid, mut name, mut minutes, mut last_played) = (0, None, 0, 0);
        fields(bytes, |tag, wire| {
            match tag {
                8 => appid = wire.read_int32()?,
                18 => name = Some(wire.read_string()?),
                32 => minutes = wire.read_int32()?.max(0),
                88 => last_played = wire.read_uint32()?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok::<_, String>(json!({ "appid": appid, "name": name, "playtime_forever": minutes, "rtime_last_played": last_played }))
    }).collect::<Result<Vec<_>, _>>()?;
    parse_steam_owned(&json!({ "response": { "game_count": count, "games": games } }))
}

fn rows(bytes: &[u8], row_tag: u32) -> Result<Vec<Vec<u8>>, String> {
    let mut rows = Vec::new();
    fields(bytes, |tag, wire| {
        if tag != row_tag { return Ok(false); }
        rows.push(wire.read_bytes()?);
        Ok(true)
    })?;
    Ok(rows)
}

pub async fn steam_achievements(app: &AppHandle, account: u64, owned: &mut [OwnedSteam]) -> Result<(), String> {
    let ids: Vec<_> = owned.iter().filter(|game| game.minutes > 0).map(|game| game.appid).collect();
    for group in ids.chunks(400) {
        let batches: Vec<_> = group.chunks(100).collect();
        let calls = batches.iter().map(|ids| Call::progress(ids)).collect::<Result<_, _>>()?;
        let (id, replies) = read_linked(app, Site::Store, false, calls).await?;
        if id != account { return Err(STEAM_NOT_SIGNED_IN.into()); }
        for (requested, reply) in batches.into_iter().zip(replies) {
            let progress = decode_progress(&reply?)?;
            for game in owned.iter_mut().filter(|game| requested.contains(&game.appid)) {
                game.achievements = progress.get(&game.appid).cloned();
            }
        }
    }
    Ok(())
}

fn decode_progress(bytes: &[u8]) -> Result<HashMap<u32, Achievements>, String> {
    let mut progress = HashMap::new();
    for row in rows(bytes, 10)? {
        let (mut appid, mut unlocked, mut total) = (0, 0, 0);
        fields(&row, |tag, wire| {
            match tag {
                8 => appid = wire.read_uint32()?,
                16 => unlocked = wire.read_uint32()?,
                24 => total = wire.read_uint32()?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        if let Some(item) = steam_progress(&json!({ "unlocked": unlocked, "total": total })) {
            progress.insert(appid, item);
        }
    }
    Ok(progress)
}

pub async fn steam_achievement_list(app: &AppHandle, appid: u32) -> Result<Vec<Achievement>, String> {
    match achievement_snapshot(app, appid, true).await {
        Ok((_, list, _)) => Ok(list),
        Err(error) => {
            if (error == STEAM_NO_ANSWER || error == super::STEAM_TOO_LONG)
                && store_confirms_no_achievements(appid).await
            {
                return Ok(Vec::new());
            }
            Err(error)
        }
    }
}

async fn store_confirms_no_achievements(appid: u32) -> bool {
    let request = crate::art::client()
        .get("https://store.steampowered.com/api/appdetails")
        .query(&[("appids", appid.to_string())])
        .timeout(std::time::Duration::from_secs(3));
    crate::art::get_json(request).await.is_some_and(|page| no_achievements(appid, &page))
}

fn no_achievements(appid: u32, page: &Value) -> bool {
    let entry = &page[appid.to_string()];
    let data = &entry["data"];
    if entry["success"] != true || data["steam_appid"] != appid || data["type"] != "game" {
        return false;
    }
    // Steam omits the achievement section for games without category 22.
    let Some(categories) = data["categories"].as_array() else { return false };
    !categories.is_empty()
        && categories.iter().all(|category| category["id"].as_u64().is_some_and(|id| id != 22))
        && (data.get("achievements").is_none() || data["achievements"]["total"] == 0)
}

pub(crate) async fn steam_achievement_snapshot(app: &AppHandle, appid: u32) -> Result<(u64, Vec<Achievement>, bool), String> {
    achievement_snapshot(app, appid, false).await
}

async fn achievement_snapshot(app: &AppHandle, appid: u32, recover: bool) -> Result<(u64, Vec<Achievement>, bool), String> {
    let (id, schema) = read_linked(app, Site::Store, recover, vec![Call::schema(appid)?]).await?;
    let schema = one_answer(schema)?;
    let definitions = rows(&schema, 10)?;
    if definitions.is_empty() {
        return Ok((id, Vec::new(), false));
    }
    let (community_id, earned) = read_linked(app, Site::Community, false, vec![Call::earned(appid)?]).await?;
    if id != community_id { return Err(STEAM_EXPIRED.into()); }
    let (confirmed, icons) = decode_earned(appid, &one_answer(earned)?)?;
    let unlocked: Vec<&str> = icons.iter().map(String::as_str).collect();
    let mut list = Vec::new();
    for row in definitions {
        let mut achievement = serde_json::Map::new();
        fields(&row, |tag, wire| {
            let (key, value) = match tag {
                18 => ("localized_name", wire.read_string()?.into()),
                26 => ("localized_desc", wire.read_string()?.into()),
                34 => ("icon", wire.read_string()?.into()),
                42 => ("icon_gray", wire.read_string()?.into()),
                48 => ("hidden", wire.read_bool()?.into()),
                58 => ("player_percent_unlocked", wire.read_string()?.into()),
                _ => return Ok(false),
            };
            achievement.insert(key.into(), value);
            Ok(true)
        })?;
        if let Some(item) = steam_achievement(appid, &Value::Object(achievement), &unlocked) {
            list.push(item);
        }
    }
    list.sort_by_key(|item| !item.unlocked);
    Ok((id, list, confirmed))
}

fn decode_earned(appid: u32, bytes: &[u8]) -> Result<(bool, Vec<String>), String> {
    for row in rows(bytes, 10)? {
        let mut id = 0;
        let mut achievements = Vec::new();
        fields(&row, |tag, wire| {
            match tag {
                8 => id = wire.read_uint32()?,
                26 => achievements.push(wire.read_bytes()?),
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        if id != appid { continue; }
        let mut icons = Vec::new();
        for achievement in achievements {
            fields(&achievement, |tag, wire| {
                if tag != 42 { return Ok(false); }
                icons.push(wire.read_string()?);
                Ok(true)
            })?;
        }
        return Ok((true, icons));
    }
    Ok((false, Vec::new()))
}

pub async fn steam_sign_out(app: &AppHandle) {
    for label in [steam_account_web::LOGIN, steam_account_web::STORE_READ, steam_account_web::COMMUNITY_READ] {
        if let Some(window) = app.get_webview_window(label) { let _ = window.destroy(); }
    }
    if let Err(error) = save_link(app, None, None) {
        crate::log::warn(&format!("steam: could not save sign-out ({error})"));
    }
    let mut builder = WebviewWindowBuilder::new(app, "steam-signout", WebviewUrl::External(Url::parse("about:blank").unwrap()))
        .data_directory(crate::paths::get().main_webview().to_path_buf()).visible(false);
    if let Some(args) = app.config().app.windows.first().and_then(|w| w.additional_browser_args.as_ref()) {
        builder = builder.additional_browser_args(args);
    }
    if let Ok(window) = builder.build() {
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _ = window.clear_all_browsing_data();
            let _ = window.close();
        }).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_complete_matching_store_entry_can_confirm_missing_achievements() {
        let mut page = json!({"42":{"success":true,"data":{"type":"game","steam_appid":42,"categories":[{"id":2}]}}});
        assert!(no_achievements(42, &page));
        assert!(!no_achievements(43, &page));
        page["42"]["data"]["achievements"] = json!({"total":51});
        assert!(!no_achievements(42, &page));
        page["42"]["data"]["achievements"] = json!({"total":0});
        for categories in [json!([{"id":22}]), json!([]), json!([{}]), Value::Null] {
            page["42"]["data"]["categories"] = categories;
            assert!(!no_achievements(42, &page));
        }
    }

    #[test]
    fn reads_steam_browser_owned_games_and_rejects_truncation() {
        let body = [8, 1, 18, 12, 8, 42, 18, 4, b'T', b'e', b's', b't', 32, 9, 88, 6];
        let games = decode_owned(&body).unwrap();
        assert_eq!((games[0].appid, games[0].name.as_str(), games[0].minutes, games[0].last_played), (42, "Test", 9, 6));
        assert!(decode_owned(&body[..body.len() - 1]).is_err());
        assert!(decode_owned(&[8, 1]).is_err());
        assert!(decode_owned(&[8, 0]).unwrap().is_empty());
    }

    #[test]
    fn steam_browser_distinguishes_zero_unlocks_from_missing_progress() {
        assert_eq!(decode_earned(42, &[10, 2, 8, 42]).unwrap(), (true, Vec::new()));
        assert_eq!(decode_earned(42, &[10, 2, 8, 43]).unwrap(), (false, Vec::new()));
        assert_eq!(decode_earned(42, &[10, 7, 8, 42, 26, 3, 42, 1, b'a']).unwrap(), (true, vec!["a".into()]));
        assert_eq!(decode_progress(&[10, 6, 8, 42, 16, 1, 24, 3]).unwrap()[&42].percent, 33);
    }
}
