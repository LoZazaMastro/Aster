use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use reqwest::{Client, RequestBuilder, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::State;

use crate::failure::{Code, Failure};
use crate::store::{secret, AppState};

const API: &str = "https://api.strem.io/api/";
const LINK: &str = "https://link.stremio.com/api/v2/";
const LINK_WINDOW: Duration = Duration::from_secs(300);
const POLL_INTERVAL: Duration = Duration::from_secs(3);
const MAX_RESPONSE: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub struct StremioLink {
    flow: Mutex<Flow>,
    library_updates: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Flow {
    generation: u64,
    pending: Option<Pending>,
    addons: Vec<PrivateAddon>,
    addons_until: Option<Instant>,
    next_addon_id: u64,
}

impl Flow {
    fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
    }
}

struct Pending {
    code: String,
    deadline: Instant,
    next_poll: Instant,
    polling: bool,
}

struct DeviceSession {
    key: String,
    separate: bool,
}

struct PrivateAddon {
    info: AccountAddon,
    url: Url,
}

#[derive(Clone, Serialize)]
pub struct AccountAddon {
    id: String,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkTicket {
    code: String,
    link: String,
    expires_at: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkStatus {
    Idle,
    Pending,
    Expired,
    Linked,
}

#[derive(Serialize)]
pub struct AccountStatus {
    linked: bool,
    profile: Option<String>,
}

fn client() -> Result<&'static Client, String> {
    static HTTP: OnceLock<Result<Client, reqwest::Error>> = OnceLock::new();
    HTTP.get_or_init(|| Client::builder().https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10)).user_agent("Aster/0.1").build())
        .as_ref().map_err(|_| "Stremio connection unavailable".into())
}

async fn read_json(request: RequestBuilder) -> Result<Value, String> {
    read_json_bounded(request, MAX_RESPONSE).await
}

async fn read_json_bounded(request: RequestBuilder, max_response: usize) -> Result<Value, String> {
    let response = request.send().await.map_err(|_| "Could not reach Stremio")?;
    json_response(response, max_response).await
}

async fn json_response(mut response: reqwest::Response, max_response: usize) -> Result<Value, String> {
    let status = response.status();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "Stremio response interrupted")? {
        if body.len() + chunk.len() > max_response {
            return Err("Stremio response is too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&body).map_err(|_| "Invalid Stremio response")?;
    if !status.is_success() && value.pointer("/error/code").and_then(Value::as_i64) != Some(101) {
        return Err("Stremio returned an error".into());
    }
    Ok(value)
}

fn result(response: &Value) -> Result<&Value, String> {
    if response.get("error").is_some_and(|error| !error.is_null()) {
        return Err("Stremio returned an error".into());
    }
    response.get("result").ok_or_else(|| "Invalid Stremio response".into())
}

async fn api(method: &str, data: Value) -> Result<Value, String> {
    let response = read_json(client()?.post(format!("{API}{method}")).json(&data)).await?;
    result(&response).cloned()
}

fn https_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    (url.scheme() == "https" && url.host().is_some()
        && url.username().is_empty() && url.password().is_none()).then_some(url)
}

fn account_key(app: &AppState) -> Option<String> {
    let sealed = app.user.lock().unwrap().accounts.stremio_session.clone();
    secret::open_sealed(&sealed).filter(|key| !key.is_empty())
}

// A refused exchange ends the attempt as expired, so it carries a code.
const EXCHANGE_FAILED: Failure = Failure::fixed(Code::StremioExchangeFailed, "Could not exchange the Stremio sign-in code");

async fn poll_device(code: &str) -> Result<Option<DeviceSession>, Failure> {
    let response = read_json(client()?.get(format!("{LINK}read"))
        .query(&[("type", "Read"), ("code", code)])).await?;
    let approval = response.pointer("/result/authKey").and_then(Value::as_str).filter(|key| !key.is_empty());
    let Some(approval) = approval else {
        if response.get("error").is_none_or(Value::is_null)
            || response.pointer("/error/code").and_then(Value::as_i64) == Some(101) {
            return Ok(None);
        }
        return Err("Stremio could not check the sign-in code".into());
    };
    let session = api("loginWithToken", json!({"type":"LoginWithToken","token":approval})).await
        .map_err(|_| EXCHANGE_FAILED)?;
    let key = session.get("authKey").and_then(Value::as_str).filter(|key| !key.is_empty())
        .ok_or(EXCHANGE_FAILED)?;
    Ok(Some(DeviceSession { key: key.into(), separate: key != approval }))
}

fn revoke(session: String) {
    tauri::async_runtime::spawn(async move {
        let _ = api("logout", json!({"type":"Logout","authKey":session})).await;
    });
}

#[tauri::command]
pub async fn stremio_link_begin(app: State<'_, AppState>, link: State<'_, StremioLink>) -> Result<LinkTicket, String> {
    let generation = {
        let mut flow = link.flow.lock().unwrap();
        if account_key(&app).is_some() { return Err("Disconnect your Stremio account first".into()); }
        flow.cancel();
        flow.generation
    };
    let response = read_json(client()?.get(format!("{LINK}create")).query(&[("type", "Create")])).await?;
    let body = result(&response)?;
    let code = body.get("code").and_then(Value::as_str)
        .filter(|code| !code.is_empty() && code.len() <= 64
            && code.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
        .ok_or("Stremio did not return a sign-in code")?.to_owned();
    let address = body.get("link").and_then(Value::as_str).and_then(https_url)
        .filter(|url| url.host_str() == Some("link.stremio.com") && url.port_or_known_default() == Some(443))
        .map(|url| url.to_string()).unwrap_or_else(|| "https://link.stremio.com/".into());
    let now = Instant::now();
    let expires_at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
        + LINK_WINDOW.as_millis() as u64;
    let mut flow = link.flow.lock().unwrap();
    if flow.generation != generation { return Err("Stremio sign-in cancelled".into()); }
    flow.pending = Some(Pending { code: code.clone(), deadline: now + LINK_WINDOW,
        next_poll: now + POLL_INTERVAL, polling: false });
    Ok(LinkTicket { code, link: address, expires_at })
}

#[tauri::command]
pub async fn stremio_link_poll(app: State<'_, AppState>, link: State<'_, StremioLink>) -> Result<LinkStatus, String> {
    let (generation, code, deadline) = {
        let mut flow = link.flow.lock().unwrap();
        let generation = flow.generation;
        let Some(pending) = flow.pending.as_mut() else {
            return Ok(if account_key(&app).is_some() { LinkStatus::Linked } else { LinkStatus::Idle });
        };
        let now = Instant::now();
        if now >= pending.deadline {
            flow.cancel();
            return Ok(LinkStatus::Expired);
        }
        if pending.polling || now < pending.next_poll { return Ok(LinkStatus::Pending); }
        pending.polling = true;
        (generation, pending.code.clone(), pending.deadline)
    };
    let exchange = poll_device(&code).await;
    let sealed = exchange.as_ref().ok().and_then(Option::as_ref).and_then(|session| secret::seal(&session.key));
    let outcome = {
        let mut flow = link.flow.lock().unwrap();
        if flow.generation != generation {
            Ok(LinkStatus::Idle)
        } else if Instant::now() >= deadline {
            flow.cancel();
            Ok(LinkStatus::Expired)
        } else {
            if let Some(pending) = flow.pending.as_mut() {
                pending.polling = false;
                pending.next_poll = Instant::now() + POLL_INTERVAL;
            }
            match (&exchange, sealed) {
                (Ok(Some(_)), Some(sealed)) => {
                    let mut user = app.user.lock().unwrap();
                    let previous = std::mem::replace(&mut user.accounts.stremio_session, sealed);
                    flow.cancel();
                    match app.save_user_checked(&user) {
                        Ok(()) => return Ok(LinkStatus::Linked),
                        Err(error) => {
                            user.accounts.stremio_session = previous;
                            Err(error)
                        }
                    }
                }
                (Ok(Some(_)), None) => {
                    flow.cancel();
                    Err("Could not protect the Stremio session on this PC".into())
                }
                (Ok(None), _) => Ok(LinkStatus::Pending),
                (Err(error), _) if error.is(Code::StremioExchangeFailed) => {
                    flow.cancel();
                    Ok(LinkStatus::Expired)
                }
                (Err(error), _) => Err(error.message().to_owned()),
            }
        }
    };
    if let Ok(Some(session)) = exchange {
        if session.separate { revoke(session.key); }
    }
    outcome
}

#[tauri::command]
pub fn stremio_link_cancel(link: State<'_, StremioLink>) {
    let mut flow = link.flow.lock().unwrap();
    if flow.pending.is_some() { flow.cancel(); }
}

#[tauri::command]
pub fn stremio_account_status(app: State<'_, AppState>) -> AccountStatus {
    use sha2::{Digest, Sha256};
    let profile = account_key(&app).map(|key| format!("{:x}", Sha256::digest(format!("aster-stremio-cache-v1:{key}"))));
    AccountStatus { linked: profile.is_some(), profile }
}

#[tauri::command]
pub fn stremio_account_logout(app: State<'_, AppState>, link: State<'_, StremioLink>) {
    let session = {
        let mut flow = link.flow.lock().unwrap();
        flow.cancel();
        flow.addons.clear();
        flow.addons_until = None;
        let mut user = app.user.lock().unwrap();
        let sealed = std::mem::take(&mut user.accounts.stremio_session);
        app.save_user(&user);
        secret::open_sealed(&sealed)
    };
    if let Some(session) = session.filter(|session| !session.is_empty()) { revoke(session); }
}

fn addon_url(raw: &str) -> Option<Url> {
    let mut url = https_url(raw)?;
    url.set_fragment(None);
    if !url.path().ends_with("/manifest.json") {
        let path = format!("{}/manifest.json", url.path().trim_end_matches('/'));
        url.set_path(&path);
    }
    Some(url)
}

#[tauri::command]
pub async fn stremio_account_addons(app: State<'_, AppState>, link: State<'_, StremioLink>) -> Result<Vec<AccountAddon>, String> {
    let (generation, key) = {
        let flow = link.flow.lock().unwrap();
        let Some(key) = account_key(&app) else { return Ok(Vec::new()); };
        if flow.addons_until.is_some_and(|until| until > Instant::now()) {
            return Ok(flow.addons.iter().map(|addon| addon.info.clone()).collect());
        }
        (flow.generation, key)
    };
    let response = api("addonCollectionGet", json!({"type":"AddonCollectionGet","authKey":key,"update":false})).await?;
    let addons = response.get("addons").and_then(Value::as_array).ok_or("Invalid Stremio add-on collection")?;
    let mut flow = link.flow.lock().unwrap();
    if flow.generation != generation { return Err("Stremio account changed".into()); }
    if flow.addons_until.is_some_and(|until| until > Instant::now()) {
        return Ok(flow.addons.iter().map(|addon| addon.info.clone()).collect());
    }
    let previous = std::mem::take(&mut flow.addons);
    let mut seen = HashSet::new();
    for addon in addons.iter().filter_map(|addon| {
        let url = addon_url(addon.get("transportUrl")?.as_str()?)?;
        if !seen.insert(url.clone()) { return None; }
        let name = addon.pointer("/manifest/name").and_then(Value::as_str).map(str::trim)
            .filter(|name| !name.is_empty() && name.chars().count() <= 120 && !name.chars().any(char::is_control))
            .unwrap_or_else(|| url.host_str().unwrap_or("Add-on")).to_owned();
        Some((url, name))
    }).take(100) {
        let (url, name) = addon;
        let id = previous.iter().find(|item| item.url == url).map(|item| item.info.id.clone())
            .unwrap_or_else(|| {
                flow.next_addon_id = flow.next_addon_id.wrapping_add(1);
                format!("account:{}", flow.next_addon_id)
            });
        flow.addons.push(PrivateAddon { info: AccountAddon { id, name }, url });
    }
    flow.addons_until = Some(Instant::now() + Duration::from_secs(300));
    Ok(flow.addons.iter().map(|addon| addon.info.clone()).collect())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CinemaLibraryItem {
    id: String,
    #[serde(rename = "type")]
    media_type: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    poster: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CinemaAccountEntry {
    #[serde(flatten)]
    item: CinemaLibraryItem,
    saved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    video_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    position: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_watched: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    times_watched: Option<u64>,
}

fn library_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn library_poster(value: Option<&str>) -> Option<String> {
    let value = value.filter(|url| url.len() <= 2048)?;
    https_url(value).map(|url| url.to_string())
}

fn movie_or_series(value: &str) -> bool {
    matches!(value, "movie" | "series")
}

fn milliseconds(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|value| value.is_finite() && *value > 0.0).map(|value| value / 1000.0)
}

fn present_library_item(value: &Value) -> Option<CinemaAccountEntry> {
    let id = value.get("_id")?.as_str()?.trim();
    let name = value.get("name")?.as_str()?.trim();
    let media_type = value.get("type")?.as_str()?;
    if !movie_or_series(media_type) || !library_text(id, 512) || !library_text(name, 400) { return None; }
    let removed = value.get("removed").and_then(Value::as_bool).unwrap_or(false);
    let temporary = value.get("temp").and_then(Value::as_bool).unwrap_or(false);
    let saved = !removed && !temporary;
    let position = if !removed || temporary { milliseconds(value.pointer("/state/timeOffset")) } else { None };
    if !saved && position.is_none() { return None; }
    Some(CinemaAccountEntry {
        item: CinemaLibraryItem { id: id.into(), name: name.into(), media_type: media_type.into(),
            poster: library_poster(value.get("poster").and_then(Value::as_str)) },
        saved,
        video_id: value.pointer("/state/video_id").and_then(Value::as_str).filter(|id| library_text(id, 512)).map(str::to_owned),
        position,
        duration: milliseconds(value.pointer("/state/duration")),
        last_watched: value.pointer("/state/lastWatched").and_then(Value::as_str)
            .filter(|date| library_text(date, 50)).map(str::to_owned),
        times_watched: value.pointer("/state/timesWatched").and_then(Value::as_u64),
    })
}

async fn library_items(key: &str, ids: &[&str], all: bool) -> Result<Vec<Value>, String> {
    let data = json!({"authKey": key, "collection": "libraryItem", "ids": ids, "all": all});
    let request = client()?.post(format!("{API}datastoreGet")).json(&data);
    let response = read_json_bounded(request, 8 * 1024 * 1024).await?;
    result(&response)?.as_array().cloned().ok_or_else(|| "Invalid Stremio library".into())
}

#[tauri::command]
pub async fn cinema_account_library(app: State<'_, AppState>, link: State<'_, StremioLink>) -> Result<Vec<CinemaAccountEntry>, String> {
    let (generation, key) = {
        let flow = link.flow.lock().unwrap();
        let Some(key) = account_key(&app) else { return Ok(Vec::new()); };
        (flow.generation, key)
    };
    let items = library_items(&key, &[], true).await?;
    if link.flow.lock().unwrap().generation != generation { return Err("Stremio account changed".into()); }
    Ok(items.iter().filter_map(present_library_item).collect())
}

fn valid_library_date(value: &str) -> bool {
    let text = value.as_bytes();
    text.len() == 24 && text.iter().enumerate().all(|(n, c)| match n {
        4 | 7 => *c == b'-', 10 => *c == b'T', 13 | 16 => *c == b':', 19 => *c == b'.', 23 => *c == b'Z',
        _ => c.is_ascii_digit(),
    })
}

async fn update_cinema_library(app: &AppState, link: &StremioLink, item: CinemaLibraryItem, at: String,
    update: impl FnOnce(&mut Value, bool) -> bool) -> Result<(), String>
{
    if !movie_or_series(&item.media_type) || !library_text(&item.id, 512) || !library_text(&item.name, 400) || !valid_library_date(&at) {
        return Err("Invalid Stremio library item".into());
    }
    let _update = link.library_updates.lock().await;
    let (generation, key) = {
        let flow = link.flow.lock().unwrap();
        let key = account_key(&app).ok_or("Sign in to Stremio")?;
        (flow.generation, key)
    };
    let current = library_items(&key, &[&item.id], false).await?.into_iter()
        .find(|entry| entry.get("_id").and_then(Value::as_str) == Some(item.id.as_str()));
    if link.flow.lock().unwrap().generation != generation { return Err("Stremio account changed".into()); }
    let existed = current.is_some();
    let mut entry = current.unwrap_or_else(|| json!({
        "_id": item.id, "type": item.media_type, "name": item.name, "poster": library_poster(item.poster.as_deref()),
        "posterShape": "poster", "_ctime": at,
        "state": {"timeWatched": 0, "timeOffset": 0, "overallTimeWatched": 0, "timesWatched": 0, "flaggedWatched": 0,
            "duration": 0, "lastWatched": null, "video_id": null, "watched": null, "noNotif": false},
        "behaviorHints": {"defaultVideoId": null, "hasScheduledVideos": false}
    }));
    if !update(&mut entry, existed) { return Ok(()); }
    entry["_mtime"] = json!(at);
    api("datastorePut", json!({"authKey": key, "collection": "libraryItem", "changes": [entry]})).await?;
    Ok(())
}

#[tauri::command]
pub async fn cinema_account_library_set(app: State<'_, AppState>, link: State<'_, StremioLink>,
    item: CinemaLibraryItem, saved: bool, at: String) -> Result<(), String>
{
    update_cinema_library(&app, &link, item, at, |entry, existed| {
        if !existed && !saved { return false; }
        let temporary = !saved && milliseconds(entry.pointer("/state/timeOffset")).is_some();
        entry["removed"] = json!(!saved);
        entry["temp"] = json!(temporary);
        true
    }).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CinemaAccountProgress {
    video_id: Option<String>,
    position: f64,
    duration: f64,
}

#[tauri::command]
pub async fn cinema_account_progress(app: State<'_, AppState>, link: State<'_, StremioLink>,
    item: CinemaLibraryItem, progress: CinemaAccountProgress, at: String) -> Result<(), String>
{
    let position = progress.position;
    let duration = progress.duration;
    if !position.is_finite() || !duration.is_finite() || position < 0.0 || duration < position || duration > 7.0 * 86400.0
        || progress.video_id.as_deref().is_some_and(|id| !library_text(id, 512))
    {
        return Err("Invalid Stremio playback position".into());
    }
    update_cinema_library(&app, &link, item, at.clone(), |entry, existed| {
        if !existed && position == 0.0 { return false; }
        if !existed {
            entry["removed"] = json!(true);
            entry["temp"] = json!(true);
        }
        if !entry.get("state").is_some_and(Value::is_object) { entry["state"] = json!({}); }
        let state = &mut entry["state"];
        let offset = if duration - position < 15.0 { 0 } else { (position * 1000.0).round() as u64 };
        state["timeOffset"] = json!(offset);
        if let Some(video_id) = progress.video_id {
            state["video_id"] = json!(video_id);
        }
        if duration > 0.0 {
            state["duration"] = json!((duration * 1000.0).round() as u64);
            state["lastWatched"] = json!(at);
        }
        true
    }).await
}

#[cfg(test)]
mod library_tests {
    use super::*;

    #[test]
    fn distinguishes_bookmarks_from_temporarily_watched_items() {
        let saved = json!({"_id":"tt0111161","type":"movie","name":"A film","poster":"https://example.com/poster.png"});
        assert!(present_library_item(&saved).unwrap().saved);

        let temporary = json!({"_id":"tt0475784","type":"series","name":"A series","removed":true,"temp":true,
            "state":{"timeOffset":13750,"duration":60000,"video_id":"tt0475784:1:2"}});
        let resumed = present_library_item(&temporary).unwrap();
        assert!(!resumed.saved);
        assert_eq!(resumed.position, Some(13.75));
        assert_eq!(resumed.duration, Some(60.0));
        assert_eq!(resumed.video_id.as_deref(), Some("tt0475784:1:2"));

        let hidden = json!({"_id":"tt0475784","type":"series","name":"A series","removed":true,
            "state":{"timeOffset":13750}});
        assert!(present_library_item(&hidden).is_none());
    }

    #[test]
    fn only_presents_cinema_entries_and_https_posters() {
        let entry = json!({"_id":"clip","type":"channel","name":"A channel"});
        assert!(present_library_item(&entry).is_none());
        let entry = json!({"_id":"tt1","type":"movie","name":"Film","poster":"http://example.com/art.png"});
        assert!(present_library_item(&entry).unwrap().item.poster.is_none());
    }
}

fn resource_url(mut url: Url, resource: &str, media_type: Option<&str>, media_id: Option<&str>, extra: Option<&str>) -> Result<Url, String> {
    if resource == "manifest" { return Ok(url); }
    if !matches!(resource, "catalog" | "meta" | "stream" | "subtitles") { return Err("Unknown Stremio resource".into()); }
    let segment = |input: Option<&str>, limit: usize| input
        .filter(|value| !value.is_empty() && value.len() <= limit && !value.chars().any(char::is_control))
        .map(|value| utf8_percent_encode(value, NON_ALPHANUMERIC).to_string())
        .ok_or("Invalid Stremio resource");
    let media_type = segment(media_type, 40)?;
    let media_id = segment(media_id, 256)?;
    let extra = extra.unwrap_or("");
    if extra.len() > 512 || !extra.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"%&=+._-*~".contains(&byte)) {
        return Err("Invalid Stremio resource parameters".into());
    }
    let root = url.path().strip_suffix("manifest.json").ok_or("Invalid Stremio add-on address")?;
    let suffix = if extra.is_empty() { String::new() } else { format!("/{extra}") };
    let path = format!("{root}{resource}/{media_type}/{media_id}{suffix}.json");
    url.set_path(&path);
    Ok(url)
}

#[tauri::command]
pub async fn stremio_account_resource(link: State<'_, StremioLink>, addon_id: String, resource: String,
    media_type: Option<String>, media_id: Option<String>, extra: Option<String>) -> Result<Value, String> {
    let (generation, url) = {
        let flow = link.flow.lock().unwrap();
        let addon = flow.addons.iter().find(|addon| addon.info.id == addon_id).ok_or("Stremio add-on unavailable")?;
        (flow.generation, addon.url.clone())
    };
    let url = resource_url(url, &resource, media_type.as_deref(), media_id.as_deref(), extra.as_deref())?;
    let response = crate::cinema_torrent::public_media_response(url.as_str(), reqwest::Method::GET, None, Some(Duration::from_secs(10)))
        .await.ok_or("Could not load Stremio add-on")?;
    let response = json_response(response, MAX_RESPONSE).await.map_err(|_| "Could not load Stremio add-on")?;
    if link.flow.lock().unwrap().generation != generation { return Err("Stremio account changed".into()); }
    Ok(response)
}
