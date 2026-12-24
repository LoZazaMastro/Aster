use crate::model::Game;
use serde_json::{json, Value};
use std::{collections::HashSet, sync::atomic::{AtomicU64, Ordering}, time::Duration};
use tauri::{AppHandle, Emitter, Manager, Url, WebviewUrl, WebviewWindowBuilder};

const LABEL: &str = "ea-account-web";
pub(crate) const LINKED: &str = "ea-direct";
const CALLBACK: &str = "https://www.ea.com/static-pages/auth.html";
const ERROR: &str = "The library could not be synchronized";
const SIGN_IN: &str = "Sign in to sync your games.";
const OWNED: &str = "https://service-aggregation-layer.juno.ea.com/graphql";
const QUERY: &str = "779f1cd1355699752e20c0b3877847f4e3010ef5de131c248e98f8eff84f0718";
/// The last access token, kept in memory only: every sync and achievements list used to start
/// its own hidden sign-in page. A refused token is replaced once.
static TOKEN: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);
static CONNECTION_REVISION: AtomicU64 = AtomicU64::new(0);
const TOKEN_REUSE: Duration = Duration::from_secs(20 * 60);

pub(crate) fn connection_revision() -> u64 {
    CONNECTION_REVISION.load(Ordering::Acquire)
}

/// A token for a background request: the kept one when recent, otherwise a silent sign-in.
async fn background_token(app: &AppHandle, fresh: bool) -> Result<(String, bool), String> {
    if !fresh {
        let kept = TOKEN.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((token, _)) = kept.filter(|(_, at)| at.elapsed() < TOKEN_REUSE) {
            return Ok((token, true));
        }
    }
    let token = session(app, false).await?;
    keep_token(&token);
    Ok((token, false))
}

fn keep_token(token: &str) {
    *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = Some((token.to_owned(), std::time::Instant::now()));
}

fn forget_token() {
    *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub(crate) fn valid_offer(id: &str) -> bool {
    id.len() <= 96
        && id.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
}

// Only the exact EA-owned HTTPS callback may complete this Aster login.
fn callback(url: &Url, state: &str) -> Option<Result<String, String>> {
    let mut address = url.clone();
    address.set_fragment(None);
    if address.as_str() != CALLBACK {
        return None;
    }
    let mut params = Url::parse(CALLBACK).ok()?;
    params.set_query(url.fragment());
    if !params
        .query_pairs()
        .any(|(k, v)| k == "state" && v == state)
    {
        return Some(Err(SIGN_IN.into()));
    }
    Some(
        params
            .query_pairs()
            .find(|(k, v)| k == "access_token" && !v.is_empty() && v.len() < 32768)
            .map(|(_, v)| v.into_owned())
            .ok_or_else(|| SIGN_IN.to_owned()),
    )
}

fn login_state() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Cryptography::{
            BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        };
        if unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        } != 0
        {
            return Err(ERROR.into());
        }
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .map_err(|_| ERROR)?;
    }
    use base64::Engine;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

async fn session(app: &AppHandle, interactive: bool) -> Result<String, String> {
    let state = login_state()?;
    let mut login = Url::parse("https://accounts.ea.com/connect/auth").map_err(|_| ERROR)?;
    login.query_pairs_mut().extend_pairs([
        ("client_id", "DX_DROP_JS_WEB_APP"),
        ("response_type", "token"),
        ("redirect_uri", CALLBACK),
        ("state", state.as_str()),
    ]);
    if !interactive {
        login.query_pairs_mut().append_pair("prompt", "none");
    }
    let (send, mut receive) = tokio::sync::mpsc::channel(1);
    let expected = state.clone();
    let mut builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(login))
        .title("EA")
        .data_directory(crate::paths::get().webview(LABEL))
        .visible(interactive)
        .focused(interactive)
        .skip_taskbar(!interactive)
        .devtools(false)
        .on_navigation(move |url| {
            if let Some(result) = callback(url, &expected) {
                let _ = send.try_send(result);
                return false;
            }
            if url.scheme() != "https"
                || !url.username().is_empty()
                || url.password().is_some()
                || url.port().is_some()
            {
                return false;
            }
            let host = url.host_str().unwrap_or_default();
            host == "ea.com"
                || host.ends_with(".ea.com")
                || (interactive
                    && matches!(
                        host,
                        "accounts.google.com"
                            | "appleid.apple.com"
                            | "login.live.com"
                            | "account.live.com"
                            | "auth.api.sonyentertainmentnetwork.com"
                            | "ca.account.sony.com"
                            | "my.account.sony.com"
                            | "steamcommunity.com"
                    ))
        });
    if interactive {
        builder = crate::login_window::configure(app, builder);
    }
    let view = builder.build().map_err(|_| ERROR)?;
    if interactive {
        crate::login_window::track(&view);
    }
    let deadline =
        std::time::Instant::now() + Duration::from_secs(if interactive { 600 } else { 35 });
    let result = loop {
        match tokio::time::timeout(Duration::from_millis(250), receive.recv()).await {
            Ok(Some(result)) => break result,
            Ok(None) => break Err("Sign-in was closed before it finished".into()),
            Err(_) => {}
        }
        if app.get_webview_window(LABEL).is_none() {
            break Err("Sign-in was closed before it finished".into());
        }
        if let Some(result) = view.url().ok().and_then(|url| callback(&url, &state)) {
            break result;
        }
        if std::time::Instant::now() >= deadline {
            break Err(ERROR.into());
        }
    };
    let _ = view.close();
    result
}

fn read_page(
    data: &Value,
    games: &mut Vec<Game>,
    ids: &mut HashSet<String>,
) -> Result<Option<String>, String> {
    if data["errors"].as_array().is_some_and(|e| !e.is_empty()) {
        return Err(ERROR.into());
    }
    let page = data.pointer("/data/me/ownedGameProducts").ok_or(ERROR)?;
    for row in page["items"].as_array().ok_or(ERROR)? {
        let id = row["originOfferId"].as_str().ok_or(ERROR)?;
        let title = row
            .pointer("/product/name")
            .and_then(Value::as_str)
            .ok_or(ERROR)?;
        if !valid_offer(id) {
            return Err(ERROR.into());
        }
        if ids.insert(id.to_owned()) {
            games.push(crate::external_stores::entry("ea", id.into(), title, None).ok_or(ERROR)?);
        }
    }
    match page.get("next") {
        Some(Value::Null) => Ok(None),
        Some(Value::String(cursor)) if !cursor.is_empty() && cursor.len() <= 1024 => {
            Ok(Some(cursor.clone()))
        }
        _ => Err(ERROR.into()),
    }
}

pub(crate) async fn read_collection(
    app: &AppHandle,
    interactive: bool,
) -> Result<Vec<Game>, String> {
    if interactive {
        let token = session(app, true).await?;
        keep_token(&token);
        return read_owned(&token).await;
    }
    let (token, kept) = background_token(app, false).await?;
    match read_owned(&token).await {
        Err(_) if kept => {
            forget_token();
            read_owned(&background_token(app, true).await?.0).await
        }
        other => other,
    }
}

async fn read_owned(token: &str) -> Result<Vec<Game>, String> {
    let http = crate::external_stores::client()?;
    let mut cursor = "0".to_owned();
    let mut cursors = HashSet::new();
    let mut ids = HashSet::new();
    let mut games = Vec::new();
    loop {
        if !cursors.insert(cursor.clone()) || cursors.len() > 2048 {
            return Err(ERROR.into());
        }
        let variables = json!({
            "isMac":false, "addFieldsToPreloadGames":true, "locale":"en", "limit":500, "next":cursor,
            "type":["DIGITAL_FULL_GAME","PACKAGED_FULL_GAME"], "entitlementEnabled":true,
            "storefronts":["EA","STEAM","EPIC"], "platforms":["PC"], "ownershipMethods":[
                "UNKNOWN","ASSOCIATION","PURCHASE","REDEMPTION","GIFT_RECEIPT","ENTITLEMENT_GRANT",
                "DIRECT_ENTITLEMENT","PRE_ORDER_PURCHASE","VAULT","XGP_VAULT","STEAM","STEAM_VAULT",
                "STEAM_SUBSCRIPTION","EPIC","EPIC_VAULT","EPIC_SUBSCRIPTION"]
        }).to_string();
        let ext = json!({"persistedQuery":{"version":1,"sha256Hash":QUERY}}).to_string();
        let data = crate::external_stores::json(http.get(OWNED).bearer_auth(token).query(&[
            ("operationName", "getPreloadedOwnedGames"),
            ("variables", &variables),
            ("extensions", &ext),
        ]))
        .await?;
        match read_page(&data, &mut games, &mut ids)? {
            Some(next) => cursor = next,
            None => {
                // Keep EA's own install check for these offers, for the offline scan.
                crate::ea_offers::refresh(token, &games).await;
                return Ok(games);
            }
        }
    }
}
pub(crate) struct AchievementRow {
    pub(crate) key: Option<(String, String)>,
    pub(crate) row_id: Option<String>,
    pub(crate) item: crate::model::Achievement,
}

pub(crate) struct AchievementSnapshot {
    pub(crate) player: String,
    pub(crate) rows: Vec<AchievementRow>,
}

fn achievement_rows(value: &Value) -> Result<Vec<AchievementRow>, String> {
    let unavailable = "Achievements unavailable for this game";
    if value["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        return Err(unavailable.into());
    }
    let sets = value
        .pointer("/data/achievements")
        .and_then(Value::as_array)
        .ok_or(unavailable)?;
    let mut rows = Vec::new();
    let mut ids = HashSet::new();
    let valid_key = |key: &str| !key.is_empty() && key.len() <= 160 && !key.chars().any(char::is_control);
    for set in sets {
        let set_id = set["id"].as_str().unwrap_or_default();
        for row in set["achievements"].as_array().ok_or(unavailable)? {
            let id = row["id"].as_str().ok_or(unavailable)?;
            if !ids.insert((set_id, id)) {
                continue;
            }
            let unlocked = row["awardCount"].as_i64().ok_or(unavailable)? > 0;
            let row_id = valid_key(id).then(|| id.to_owned());
            let key = row_id.as_ref().filter(|_| valid_key(set_id)).map(|id| (set_id.into(), id.clone()));
            rows.push(AchievementRow { key, row_id, item: crate::model::Achievement {
                provider_id: None,
                name: row["name"].as_str().ok_or(unavailable)?.into(),
                description: row["description"].as_str().unwrap_or_default().into(),
                unlocked,
                unlocked_at: if unlocked {
                    row["date"].as_str().and_then(crate::accounts::parse_iso)
                } else {
                    None
                },
                icon: None,
                rarity: None,
                gamerscore: None,
                progress: None,
                secret: false,
            } });
        }
    }
    Ok(rows)
}

pub(crate) async fn achievements(
    app: &AppHandle,
    offer: &str,
) -> Result<Vec<crate::model::Achievement>, String> {
    Ok(achievement_snapshot(app, offer).await?.rows.into_iter().map(|row| row.item).collect())
}

pub(crate) async fn achievement_snapshot(app: &AppHandle, offer: &str) -> Result<AchievementSnapshot, String> {
    if !valid_offer(offer) {
        return Err("Achievements unavailable for this game".into());
    }
    let _guard = crate::connected_catalogs::Catalog::Ea.lock().lock().await;
    if !app
        .state::<crate::store::AppState>()
        .user
        .lock()
        .unwrap()
        .accounts
        .linked_catalogs
        .contains(LINKED)
    {
        return Err(SIGN_IN.into());
    }
    let (token, kept) = background_token(app, false).await?;
    match achievements_with(&token, offer).await {
        Err(_) if kept => {
            forget_token();
            achievements_with(&background_token(app, true).await?.0, offer).await
        }
        other => other,
    }
}

async fn achievements_with(token: &str, offer: &str) -> Result<AchievementSnapshot, String> {
    let http = crate::external_stores::client()?;
    let identity = crate::external_stores::json(
        http.post(OWNED)
            .bearer_auth(&token)
            .json(&json!({"query":"query { me { player { psd } } }"})),
    )
    .await?;
    let player = identity
        .pointer("/data/me/player/psd")
        .and_then(Value::as_str)
        .ok_or(ERROR)?;
    let query = "query GetAchievements($offerId:String!,$playerPsd:String!,$locale:Locale!){achievements(offerId:$offerId,playerPsd:$playerPsd,showHidden:true,locale:$locale){id achievements{id name description awardCount date}}}";
    let data = crate::external_stores::json(
        http.post(OWNED)
            .bearer_auth(&token)
            .json(&json!({"operationName":"GetAchievements","query":query,
            "variables":{"offerId":offer,"playerPsd":player,"locale":"US"}})),
    )
    .await?;
    Ok(AchievementSnapshot { player: player.into(), rows: achievement_rows(&data)? })
}

pub(crate) async fn disconnect(app: &AppHandle) -> Result<(), String> {
    CONNECTION_REVISION.fetch_add(1, Ordering::AcqRel);
    forget_token();
    crate::ea_offers::forget();
    crate::store_web_catalog::clear_profile(app, LABEL).await
}

fn update_installed(library: &mut Vec<Game>, games: Vec<Game>) -> usize {
    let count = games.len();
    let installed_ids: std::collections::HashSet<_> =
        games.iter().map(|game| game.id.as_str()).collect();
    library.retain(|game| {
        game.source != "ea" || (!game.installed && !installed_ids.contains(game.id.as_str()))
    });
    library.extend(games);
    library.sort_by_cached_key(|game| crate::library::sort_key(&game.name));
    count
}

#[tauri::command]
pub(crate) async fn scan_installed_ea_games(app: AppHandle) -> Result<usize, String> {
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("EA app scanning requires Windows.".into())
    }
    #[cfg(windows)]
    tauri::async_runtime::spawn_blocking(move || {
        let games = crate::library::scan_ea().games;
        let state = app.state::<crate::store::AppState>();
        let mut cache = state.cache.lock().unwrap();
        let mut user = state.user.lock().unwrap();
        if !user.settings.sources.ea {
            return Err("Enable the EA app library source first.".into());
        }
        let now = crate::now();
        for game in &games {
            user.meta
                .entry(game.id.clone())
                .or_default()
                .added_at
                .get_or_insert(now);
        }
        state.save_user_checked(&user)?;
        let count = update_installed(&mut cache.library, games);
        state.save_cache(&cache);
        drop(user);
        drop(cache);
        let _ = app.emit("linked-library-refreshed", ());
        Ok(count)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Launch;
    #[test]
    fn accepts_only_its_own_ea_authorization_response() {
        let ok = Url::parse(&format!("{CALLBACK}#access_token=test&state=one")).unwrap();
        assert_eq!(callback(&ok, "one").unwrap().unwrap(), "test");
        assert!(callback(&ok, "other").unwrap().is_err());
        let elsewhere =
            Url::parse("https://example.com/static-pages/auth.html#access_token=t&state=one")
                .unwrap();
        assert!(callback(&elsewhere, "one").is_none());
        let expired = Url::parse(&format!("{CALLBACK}#error=login_required&state=one")).unwrap();
        assert!(callback(&expired, "one").unwrap().is_err());
    }
    #[test]
    fn imports_owned_uninstalled_offers_and_requires_a_complete_response() {
        let mut games = Vec::new();
        let mut seen = HashSet::new();
        let item = json!({"originOfferId":"OFB-EAST:123","product":{"name":"Example"}});
        let page = |items: Vec<Value>, next: Option<&str>| json!({"data":{"me":{"ownedGameProducts":{"next":next,"items":items}}}});
        assert_eq!(
            read_page(
                &page(vec![item.clone()], Some("500")),
                &mut games,
                &mut seen
            )
            .unwrap()
            .as_deref(),
            Some("500")
        );
        assert!(read_page(&page(vec![item], None), &mut games, &mut seen)
            .unwrap()
            .is_none());
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, "ea:OFB-EAST:123");
        assert!(!games[0].installed);
        assert!(read_page(&json!({"errors":[{}]}), &mut games, &mut seen).is_err());
        assert!(read_page(&json!({"data":{"me":null}}), &mut games, &mut seen).is_err());
    }
    #[test]
    fn maps_ea_awards_for_the_current_player() {
        let result = achievement_rows(&json!({"data":{"achievements":[{"id":"set","achievements":[
            {"id":"a","name":"First","awardCount":1,"date":"2026-02-10T12:30:00Z"},
            {"id":"b","name":"Second","awardCount":0,"date":"0001-01-01T00:00:00Z"}
        ]}]}}))
        .unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].key, Some(("set".into(), "a".into())));
        assert!(result[0].item.unlocked && result[0].item.unlocked_at.is_some());
        assert!(!result[1].item.unlocked && result[1].item.unlocked_at.is_none());
    }
    fn game(source: &str, id: &str) -> Game {
        Game::new(
            source,
            id,
            id,
            Launch::Uri {
                uri: format!("test:{id}"),
            },
        )
    }
    #[test]
    fn ea_local_scan_replaces_only_installed_ea_games_and_reports_zero() {
        let mut owned = game("ea", "new");
        owned.installed = false;
        let mut library = vec![game("steam", "one"), game("ea", "old"), owned];
        assert_eq!(update_installed(&mut library, vec![game("ea", "new")]), 1);
        assert_eq!(update_installed(&mut library, vec![game("ea", "new")]), 1);
        assert_eq!(library.len(), 2);
        assert_eq!(update_installed(&mut library, vec![]), 0);
        assert_eq!(library.len(), 1);
        assert_eq!(library[0].source, "steam");
    }
}
