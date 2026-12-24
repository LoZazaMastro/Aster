//! Optional store accounts: what never reaches the disk, like games owned but not
//! installed and playtime from other devices.
//!
//! Steam: the player signs in on Steam's own page in a Aster window (email Steam Guard
//! works, no API key, no mobile authenticator). The session lives in the WebView's own
//! cookie jar. Store and Community pages read library and achievement data on the same
//! origin with their own session. The account data goes back to Aster through a local bridge.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tokio::sync::mpsc;

use crate::library::steam_cdn_art;
use crate::model::{now, Achievement, AchievementProgress, Achievements, Game, Launch};
use crate::failure::{Code, Failure};
use crate::store::AppState;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedSteam {
    #[serde(default)]
    pub family_copies: u8,
    #[serde(default)]
    family_pool_size: u8,
    #[serde(default)]
    pub license_revoked: bool,
    /// Opaque cache key for the membership that supplied a borrowed title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    family_scope: Option<String>,
    pub appid: u32,
    pub name: String,
    pub minutes: u64,
    pub last_played: i64,
    #[serde(default)]
    pub achievements: Option<Achievements>,
}

#[path = "steam_account_web.rs"]
mod steam_account_web;
#[path = "steam_account_flow.rs"]
mod steam_account_flow;
pub use steam_account_flow::{steam_family_activity, steam_friend_activity, steam_friends, SteamFriend, steam_achievement_list, refresh_steam_achievements, steam_owned, steam_sign_in, steam_sign_out};
pub(crate) use steam_account_flow::{cached_steam_achievements, carry_steam_achievements, reconcile_steam_catalog, steam_achievement_snapshot, steam_friend_id, steam_friend_key};
#[cfg(windows)]
pub(crate) use steam_account_flow::{signed_in_by_qr, steam_sign_in_as};
pub(crate) use steam_account_flow::identity as steam_identity;

const STEAM_NOT_SIGNED_IN: &str = "Not signed in to Steam";
const STEAM_EXPIRED: &str = "Steam session expired: sign in again";
const STEAM_NO_ANSWER: &str = "Steam did not answer. Try again in a moment.";
const STEAM_TOO_LONG: &str = "Steam took too long to answer";
const STEAM_CLOSED: &str = "Sign-in was closed before it finished";
const WALL_GRACE: Duration = Duration::from_secs(6);

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("Aster/0.1 (game launcher)")
        .build()
        .unwrap_or_default()
}

/// The Web API token is a JWT: its subject is the SteamID64, plus an expiry.
fn parse_token(jwt: &str) -> Option<(u64, i64)> {
    let payload = jwt.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    Some((claims.get("sub")?.as_str()?.parse().ok()?, claims.get("exp")?.as_i64()?))
}

fn parse_steam_owned(body: &Value) -> Result<Vec<OwnedSteam>, String> {
    const INCOMPLETE: &str = "Steam did not return the complete owned library";
    let count = body.pointer("/response/game_count").and_then(Value::as_u64).ok_or(INCOMPLETE)?;
    let games = match body.pointer("/response/games") {
        None if count == 0 => return Ok(Vec::new()),
        Some(Value::Array(rows)) if rows.len() as u64 == count => rows,
        _ => return Err(INCOMPLETE.into()),
    };
    games.iter().map(|g| {
        let appid = g["appid"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0).ok_or(INCOMPLETE)?;
        let name = g["name"].as_str().filter(|v| !v.trim().is_empty()).map(str::to_owned)
            .unwrap_or_else(|| format!("Steam App {appid}"));
        Ok(OwnedSteam { appid, name, minutes: g["playtime_forever"].as_u64().unwrap_or(0),
            last_played: g["rtime_last_played"].as_i64().unwrap_or(0), ..Default::default() })
    }).collect()
}

fn steam_achievement(appid: u32, a: &Value, unlocked: &[&str]) -> Option<Achievement> {
    let icon = a.get("icon").and_then(Value::as_str).unwrap_or_default();
    let got = !icon.is_empty() && unlocked.contains(&icon);
    let image = if got { icon } else { a.get("icon_gray").and_then(Value::as_str).unwrap_or(icon) };
    let name = a.get("localized_name")?.as_str()?;
    Some(Achievement {
        // Without an API name the icon alone is no identity: DLC often reuses the base game's artwork.
        provider_id: a.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
            .or_else(|| (!icon.is_empty()).then(|| format!("{icon}:{name}"))),
        name: name.to_string(),
        description: a.get("localized_desc").and_then(Value::as_str).unwrap_or_default().to_string(),
        icon: (!image.is_empty()).then(|| format!("https://cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/{appid}/{image}")),
        unlocked: got,
        unlocked_at: None,
        rarity: a.get("player_percent_unlocked").and_then(Value::as_str).and_then(|p| p.parse().ok()),
        gamerscore: None,
        progress: None,
        secret: !got && a.get("hidden").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn steam_progress(p: &Value) -> Option<Achievements> {
    let total = p.get("total")?.as_u64()? as u32;
    let unlocked = p.get("unlocked").and_then(Value::as_u64).unwrap_or(0) as u32;
    (total > 0).then(|| Achievements {
        unlocked,
        total,
        percent: (100.0 * unlocked as f64 / total as f64).round() as u8,
        gamerscore: None,
        gamerscore_total: None,
    })
}

// ---- Xbox ---------------------------------------------------------------------------
//
// Microsoft sign-in in a Aster window, then the usual Xbox Live hops: user token, then an
// XSTS token that the title and stats services accept.

/// Aster's own app registration (public client, personal Microsoft accounts).
const XBOX_CLIENT_ID: &str = "21eaa04f-e328-4cb4-a047-f0f9175f3690";
/// The same string at every step: Live rejects a token request whose scopes differ in
/// any way from what the player consented to.
const XBOX_SCOPE: &str = "Xboxlive.signin Xboxlive.offline_access";
// The Live endpoints, not login.microsoftonline.com: personal-account app registrations
// count as "first party" there and can't be granted Xbox Live (AADSTS65002).
const LIVE_TOKEN: &str = "https://login.live.com/oauth20_token.srf";
/// Microsoft lists an account's purchases only to the sign-in of xbox.com (measured by unifideck and
/// nexorious: any other application gets an empty list). It is made with a code on Microsoft's own page.
const XBOX_PURCHASES_CLIENT: &str = "1f907974-e22b-4810-a9de-d9647380c97e";
const XBOX_PURCHASES_SCOPE: &str = "XboxLive.signin offline_access";
const MS_DEVICE_CODE: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const MS_TOKEN: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const MS_LINK: &str = "https://www.microsoft.com/link";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct XboxSession {
    #[serde(with = "crate::store::secret")]
    pub token: String,
    pub uhs: String,
    pub xuid: String,
    pub gamertag: String,
    pub not_after: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XboxTitle {
    pub pfn: String,
    pub name: String,
    pub minutes: u64,
    pub last_played: i64,
    pub image: Option<String>,
    /// Store id like 9PCR3Z2MSM4T; the Xbox app opens its game page by it.
    #[serde(default)]
    pub product_id: Option<String>,
    #[serde(default)]
    pub achievements: Option<Achievements>,
    /// Xbox Live's numeric title id, which the achievements service goes by.
    #[serde(default)]
    pub title_id: String,
    /// Keep the previous shortlist of uninstalled titles until ownership has its own source.
    #[serde(default)]
    pub local_only: bool,
    /// What the Store says about a `local_only` title: bought (true) or not (false, Game Pass
    /// included, which has its own tab). Nothing until the Store has answered.
    #[serde(default)]
    pub store_owned: Option<bool>,
    /// When the Store answered, unix seconds.
    #[serde(default)]
    pub store_checked: i64,
    #[serde(default)]
    store_answer_schema: u8,
    /// The title's other Store products with a PC build (editions, bundles). The account can
    /// hold any of them, so the Store is asked about each; the bought one becomes `product_id`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_products: Vec<String>,
    /// Xbox Live doesn't list a PC version for it; the Store catalog has a PC build.
    #[serde(default)]
    pub pc_per_catalog: bool,
    /// Known from the account's purchases alone: never started, so the history doesn't have it.
    #[serde(default)]
    from_purchases: bool,
    /// Xbox Live names the PC among the devices the game was played on. That alone lists a game only on a
    /// PC whose Store knows nothing of this account (`xbox_store_vouches`): the history keeps every Game
    /// Pass game ever started, long after it left the subscription.
    #[serde(default)]
    played_on_pc: bool,
    /// The Store's last answer was «through a subscription»: on Game Pass now, not bought.
    #[serde(default)]
    store_pass: bool,
}

/// The Store on this PC knows this account: it called at least one of its games bought or on Game Pass.
/// Its «not on the account» can then be believed. A Store signed in to someone else says no to everything.
fn xbox_store_vouches(titles: &[XboxTitle]) -> bool {
    titles.iter().any(|t| t.local_only && (t.store_owned == Some(true) || t.store_pass))
}

#[path = "xbox_collection.rs"]
mod xbox_collection;

const LIVE_AUTHORIZE: &str = "https://login.live.com/oauth20_authorize.srf";
/// Registered as a redirect URI on the app; the sign-in window never actually loads it.
const LIVE_REDIRECT: &str = "https://login.live.com/oauth20_desktop.srf";
const XBOX_WINDOW: &str = "xbox-login";

fn ms_error(v: &Value) -> String {
    v.get("error_description")
        .or_else(|| v.get("error"))
        .and_then(Value::as_str)
        .map(|e| e.lines().next().unwrap_or(e).to_string())
        .unwrap_or_else(|| "Microsoft sign-in failed".into())
}

/// Microsoft's sign-in page in a Aster window, as Playnite does it. The code arrives on the
/// redirect, which Aster intercepts. (Sign-in by code at microsoft.com/link can't work:
/// that page is a Microsoft first-party app and can't grant Xbox Live to third parties.)
pub async fn xbox_sign_in(app: &AppHandle) -> Result<String, String> {
    if let Some(w) = app.get_webview_window(XBOX_WINDOW) {
        let _ = w.set_focus();
        return Err("Microsoft sign-in is already open".into());
    }
    match xbox_sign_in_by_code(app).await {
        Ok(gamertag) => Ok(gamertag),
        Err(CodeSignIn::Failed(error)) => Err(error),
        // Microsoft gives no code to this sign-in any more: the one of before still signs in.
        Err(CodeSignIn::Unavailable(why)) => {
            crate::log::warn(&format!("xbox sign-in: no code from Microsoft ({why}), the sign-in of before is used"));
            xbox_sign_in_classic(app).await
        }
    }
}

enum CodeSignIn { Unavailable(String), Failed(String) }

fn set_xbox_client(app: &AppHandle, client: u8) {
    xbox_collection::forget();
    let state = app.state::<AppState>();
    let mut user = state.user.lock().unwrap();
    if user.accounts.xbox_client != client {
        user.accounts.xbox_client = client;
        state.save_user(&user);
    }
}

/// The sign-in Microsoft lists the purchases for: a code asked here, confirmed on Microsoft's page in an
/// Aster window (the code is already written in it), and the answer awaited meanwhile.
async fn xbox_sign_in_by_code(app: &AppHandle) -> Result<String, CodeSignIn> {
    use CodeSignIn::{Failed, Unavailable};
    let http = client();
    let asked = http.post(MS_DEVICE_CODE).form(&[("client_id", XBOX_PURCHASES_CLIENT), ("scope", XBOX_PURCHASES_SCOPE)])
        .send().await.map_err(|e| Failed(format!("Couldn't reach Microsoft: {e}")))?;
    if !asked.status().is_success() { return Err(Unavailable(format!("HTTP {}", asked.status().as_u16()))); }
    let asked: Value = asked.json().await.map_err(|_| Unavailable("unreadable answer".into()))?;
    let text = |key: &str| asked.get(key).and_then(Value::as_str).filter(|value| !value.is_empty()).map(str::to_owned);
    let (Some(user_code), Some(device_code)) = (text("user_code"), text("device_code")) else { return Err(Unavailable("no code in the answer".into())) };
    let mut interval = asked.get("interval").and_then(Value::as_u64).unwrap_or(5).clamp(2, 30);
    let expires = asked.get("expires_in").and_then(Value::as_u64).unwrap_or(900).clamp(60, 900);

    let mut url = Url::parse(MS_LINK).map_err(|e| Failed(e.to_string()))?;
    url.query_pairs_mut().append_pair("otc", &user_code);
    let mut builder = WebviewWindowBuilder::new(app, XBOX_WINDOW, WebviewUrl::External(url))
        .data_directory(crate::paths::get().main_webview().to_path_buf());
    if let Some(args) = app.config().app.windows.first().and_then(|w| w.additional_browser_args.clone()) {
        builder = builder.additional_browser_args(&args);
    }
    // Written into the page's field when Microsoft's page left it empty.
    let fill = format!(r#"(()=>{{const c={};let n=0;const t=setInterval(()=>{{const i=document.querySelector('input[name="otc"],#otc');if(i&&!i.value){{Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(i,c);i.dispatchEvent(new Event('input',{{bubbles:true}}));i.dispatchEvent(new Event('change',{{bubbles:true}}));}}if(++n>24||(i&&i.value))clearInterval(t);}},250);}})()"#,
        serde_json::to_string(&user_code).unwrap_or_default());
    crate::log::info("xbox sign-in: opened, by code");
    let w = crate::login_window::configure(app, builder)
        .title("Sign in to XBOX")
        .inner_size(980.0, 760.0)
        .center()
        .always_on_top(true)
        .on_page_load(move |window, p| {
            if p.event() == PageLoadEvent::Finished {
                crate::login_window::apply_scrollbar(&window);
                let path = p.url().path().to_owned();
                crate::log::info(&format!("xbox sign-in: showing {}{path}", p.url().host_str().unwrap_or_default()));
                if path.ends_with("remoteconnect.srf") { let _ = window.eval(&fill); }
            }
        })
        .build()
        .map_err(|e| Failed(e.to_string()))?;
    crate::login_window::track(&w);
    let (tx, mut rx) = mpsc::unbounded_channel::<()>();
    w.on_window_event(move |e| {
        if matches!(e, WindowEvent::Destroyed) {
            crate::log::info("xbox sign-in: window closed");
            let _ = tx.send(());
        }
    });

    let started = std::time::Instant::now();
    let mut closed = false;
    let answer = loop {
        if !closed {
            tokio::select! {
                _ = rx.recv() => closed = true,
                _ = tokio::time::sleep(Duration::from_secs(interval)) => {}
            }
        }
        let v: Value = match http.post(MS_TOKEN).form(&[("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("client_id", XBOX_PURCHASES_CLIENT), ("device_code", device_code.as_str())]).send().await {
            Ok(response) => response.json().await.unwrap_or_default(),
            Err(_) if !closed => continue,
            Err(e) => break Err(format!("Couldn't reach Microsoft: {e}")),
        };
        if v.get("access_token").and_then(Value::as_str).is_some() { break Ok(v); }
        match v.get("error").and_then(Value::as_str) {
            Some("authorization_pending") | None if closed => break Err("Sign-in was closed before it finished".into()),
            Some("authorization_pending") | None => {}
            Some("slow_down") => interval += 5,
            Some("expired_token") => break Err("Microsoft sign-in timed out".into()),
            Some(_) => break Err(ms_error(&v)),
        }
        if started.elapsed() > Duration::from_secs(expires) { break Err("Microsoft sign-in timed out".into()); }
    };
    if let Some(w) = app.get_webview_window(XBOX_WINDOW) { let _ = w.close(); }
    let v = answer.map_err(Failed)?;
    let access = v.get("access_token").and_then(Value::as_str).unwrap_or_default();
    let refresh = v.get("refresh_token").and_then(Value::as_str).unwrap_or_default().to_string();
    if refresh.is_empty() { return Err(Failed("Microsoft sign-in failed".into())); }
    let session = xbox_live(access).await.map_err(Failed)?;
    save_xbox(app, &refresh, &session, None);
    set_xbox_client(app, 1);
    crate::log::info("xbox: signed in, with the sign-in that lists the purchases");
    Ok(session.gamertag)
}

async fn xbox_sign_in_classic(app: &AppHandle) -> Result<String, String> {
    let mut url = Url::parse(LIVE_AUTHORIZE).map_err(|e| e.to_string())?;
    url.query_pairs_mut()
        .append_pair("client_id", XBOX_CLIENT_ID)
        .append_pair("response_type", "code")
        .append_pair("scope", XBOX_SCOPE)
        .append_pair("redirect_uri", LIVE_REDIRECT)
        .append_pair("prompt", "select_account");

    let (tx, mut rx) = mpsc::unbounded_channel::<Result<String, String>>();
    let tx_nav = tx.clone();
    let mut builder = WebviewWindowBuilder::new(app, XBOX_WINDOW, WebviewUrl::External(url))
        .data_directory(crate::paths::get().main_webview().to_path_buf());
    if let Some(args) = app.config().app.windows.first().and_then(|w| w.additional_browser_args.clone()) {
        builder = builder.additional_browser_args(&args);
    }
    // Host and path only: the query carries the code.
    let page = |u: &Url| format!("{}{}", u.host_str().unwrap_or_default(), u.path());
    crate::log::info("xbox sign-in: opened");
    let w = crate::login_window::configure(app, builder)
        .title("Sign in to XBOX")
        .inner_size(980.0, 760.0)
        .center()
        .always_on_top(true)
        .on_page_load(move |window, p| {
            if p.event() == PageLoadEvent::Finished {
                crate::login_window::apply_scrollbar(&window);
                crate::log::info(&format!("xbox sign-in: showing {}", page(p.url())));
            }
        })
        .on_navigation(move |u| {
            if !u.as_str().starts_with(LIVE_REDIRECT) {
                crate::log::info(&format!("xbox sign-in: going to {}", page(u)));
                return true;
            }
            crate::log::info("xbox sign-in: Microsoft answered");
            let get = |k: &str| u.query_pairs().find(|(key, _)| key == k).map(|(_, v)| v.to_string());
            let _ = tx_nav.send(match (get("code"), get("error_description").or_else(|| get("error"))) {
                (Some(code), _) => Ok(code),
                (None, Some(e)) => Err(e),
                (None, None) => Err("Microsoft sign-in failed".into()),
            });
            false
        })
        .build()
        .map_err(|e| e.to_string())?;
    crate::login_window::track(&w);
    let tx_close = Arc::new(tx);
    w.on_window_event(move |e| {
        if matches!(e, WindowEvent::Destroyed) {
            crate::log::info("xbox sign-in: window closed");
            let _ = tx_close.send(Err("Sign-in was closed before it finished".into()));
        }
    });

    let outcome = tokio::time::timeout(Duration::from_secs(15 * 60), rx.recv()).await;
    if let Some(w) = app.get_webview_window(XBOX_WINDOW) {
        let _ = w.close();
    }
    let code = match outcome {
        Ok(Some(r)) => r?,
        _ => return Err("Microsoft sign-in timed out".into()),
    };

    let v: Value = client()
        .post(LIVE_TOKEN)
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", XBOX_CLIENT_ID),
            ("code", &code),
            ("redirect_uri", LIVE_REDIRECT),
            ("scope", XBOX_SCOPE),
        ])
        .send()
        .await
        .map_err(|e| format!("Couldn't reach Microsoft: {e}"))?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let access = v.get("access_token").and_then(Value::as_str).ok_or_else(|| ms_error(&v))?;
    let refresh = v.get("refresh_token").and_then(Value::as_str).unwrap_or_default().to_string();
    let session = xbox_live(access).await?;
    save_xbox(app, &refresh, &session, None);
    set_xbox_client(app, 0);
    crate::log::info("xbox: signed in");
    Ok(session.gamertag)
}

pub const XBOX_NOT_SIGNED_IN: &str = "Not signed in to Xbox";
pub const XBOX_RECONNECT: &str = "Your Xbox session expired. Reconnect your account.";
const XBOX_TITLE_UNKNOWN: &str = "Xbox Live could not identify this game.";
const XBOX_ACHIEVEMENTS_UNAVAILABLE: &str = "Xbox Live could not load these achievements.";
/// Internal: Xbox Live refused the session (401 / 403). The session is renewed once before
/// the player is asked to reconnect. Decisions read Code::XboxAccountRefused and the status, not these words.
const XBOX_REFUSED_401: &str = "xbox-session-refused";
const XBOX_REFUSED_403: &str = "xbox-session-forbidden";
/// Title ids already resolved for a game (by package family name and products), so a game
/// session doesn't ask the play history again every poll.
static XBOX_TITLE_IDS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, u32>>> =
    std::sync::LazyLock::new(Default::default);
/// The service config id each title's achievement rows carry, and the title each game last
/// resolved to: what Xbox Live's real-time feed of a game's achievements is addressed by.
static XBOX_SCIDS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
    std::sync::LazyLock::new(Default::default);
static XBOX_GAME_TITLES: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, u32>>> =
    std::sync::LazyLock::new(Default::default);
const XBOX_ACHIEVEMENTS_INVALID: &str = "Xbox Live returned an invalid achievement list.";

/// Where to follow a game's achievements as they change: the Authorization header, the
/// account's xuid and the title's service config id. None until the game's list was read once.
pub(crate) async fn xbox_live_feed(app: &AppHandle, game_id: &str, fresh: bool) -> Option<(String, String, String)> {
    let title = XBOX_GAME_TITLES.lock().unwrap_or_else(|e| e.into_inner()).get(game_id).copied()?;
    let scid = XBOX_SCIDS.lock().unwrap_or_else(|e| e.into_inner()).get(&title.to_string()).cloned()?;
    let session = xbox_session_renewed(app, fresh).await.ok()?;
    Some((xbox_auth(&session), session.xuid.clone(), scid))
}

/// A service config id as Xbox Live writes it: a GUID.
fn checked_scid(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    let groups: Vec<&str> = value.split('-').collect();
    let shape = [8, 4, 4, 4, 12];
    (groups.len() == 5 && groups.iter().zip(shape).all(|(group, len)| group.len() == len && group.bytes().all(|b| b.is_ascii_hexdigit())))
        .then_some(value)
}

fn xbox_session_usable(session: &XboxSession) -> bool {
    !session.token.is_empty()
        && !session.uhs.is_empty()
        && session.xuid.parse::<u64>().is_ok_and(|id| id > 0)
}

/// An XSTS token for one service, from the Xbox Live user token.
async fn xbox_xsts(http: &reqwest::Client, user_token: &str, relying_party: &str) -> Result<reqwest::Response, String> {
    http.post("https://xsts.auth.xboxlive.com/xsts/authorize")
        .header("x-xbl-contract-version", "1")
        .json(&serde_json::json!({
            "Properties": { "SandboxId": "RETAIL", "UserTokens": [user_token] },
            "RelyingParty": relying_party,
            "TokenType": "JWT",
        }))
        .send()
        .await
        .map_err(|e| format!("Couldn't reach Xbox Live: {e}"))
}

/// Microsoft access token → Xbox Live user token → XSTS token for xboxlive.com.
async fn xbox_live(access_token: &str) -> Result<XboxSession, String> {
    let http = client();
    let user: Value = http
        .post("https://user.auth.xboxlive.com/user/authenticate")
        .header("x-xbl-contract-version", "1")
        .json(&serde_json::json!({
            "Properties": { "AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": format!("d={access_token}") },
            "RelyingParty": "http://auth.xboxlive.com",
            "TokenType": "JWT",
        }))
        .send()
        .await
        .map_err(|e| format!("Couldn't reach Xbox Live: {e}"))?
        .json()
        .await
        .map_err(|_| "Xbox Live refused the Microsoft sign-in".to_string())?;
    let user_token = user.get("Token").and_then(Value::as_str).ok_or("Xbox Live refused the Microsoft sign-in")?;

    let res = xbox_xsts(&http, user_token, "http://xboxlive.com").await?;
    if res.status().as_u16() == 401 {
        // XErr codes: no Xbox profile yet, child account, region…
        let body: Value = res.json().await.unwrap_or_default();
        return Err(match body.get("XErr").and_then(Value::as_u64) {
            Some(2148916233) => "This Microsoft account has no Xbox profile yet. Create one at xbox.com first.".into(),
            Some(2148916238) => "Child accounts need a parent's permission for Xbox Live.".into(),
            _ => "Xbox Live refused the sign-in".into(),
        });
    }
    let xsts: Value = res.json().await.map_err(|e| e.to_string())?;
    let claims = xsts.pointer("/DisplayClaims/xui/0").ok_or("Xbox Live sent no profile")?;
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    xbox_collection::keep_user_token(&s(claims, "xid"), user_token);
    Ok(XboxSession {
        token: s(&xsts, "Token"),
        uhs: s(claims, "uhs"),
        xuid: s(claims, "xid"),
        gamertag: s(claims, "gtg"),
        not_after: parse_iso(&s(&xsts, "NotAfter")).unwrap_or_else(|| now() + 3600),
    })
}

fn save_xbox(app: &AppHandle, refresh: &str, session: &XboxSession, previous: Option<&str>) -> bool {
    let state = app.state::<AppState>();
    let mut user = state.user.lock().unwrap();
    if previous.is_some_and(|old| old != user.accounts.xbox_refresh) { return false; }
    if !refresh.is_empty() {
        user.accounts.xbox_refresh = refresh.to_string();
    }
    user.accounts.xbox_gamertag = session.gamertag.clone();
    user.accounts.xbox_session = session.clone();
    state.save_user(&user);
    true
}

/// A live XSTS session, refreshed through the Microsoft refresh token when it expires.
async fn xbox_session(app: &AppHandle) -> Result<XboxSession, String> {
    xbox_session_renewed(app, false).await
}

/// `fresh` renews even a session that still looks valid, because Xbox Live just refused it.
async fn xbox_session_renewed(app: &AppHandle, fresh: bool) -> Result<XboxSession, String> {
    static RENEW: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _renew = RENEW.lock().await;
    let (refresh, session, by_code) = {
        let state = app.state::<AppState>();
        let user = state.user.lock().unwrap();
        (user.accounts.xbox_refresh.clone(), user.accounts.xbox_session.clone(), user.accounts.xbox_client == 1)
    };
    // Each refresh token is renewed where it was made.
    let (token_url, client_id, scope) = if by_code { (MS_TOKEN, XBOX_PURCHASES_CLIENT, XBOX_PURCHASES_SCOPE) } else { (LIVE_TOKEN, XBOX_CLIENT_ID, XBOX_SCOPE) };
    if refresh.is_empty() {
        return Err(XBOX_NOT_SIGNED_IN.into());
    }
    if !fresh && session.not_after > now() + 300 && xbox_session_usable(&session) {
        return Ok(session);
    }
    let v: Value = client()
        .post(token_url)
        .form(&[("grant_type", "refresh_token"), ("client_id", client_id), ("refresh_token", &refresh), ("scope", scope)])
        .send()
        .await
        .map_err(|e| format!("Couldn't reach Microsoft: {e}"))?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let access = v.get("access_token").and_then(Value::as_str).ok_or_else(|| {
        match v.get("error").and_then(Value::as_str) {
            Some("invalid_grant" | "invalid_token" | "interaction_required") => XBOX_RECONNECT.to_string(),
            _ => "Couldn't reach Microsoft to renew your Xbox session.".to_string(),
        }
    })?;
    let next_refresh = v.get("refresh_token").and_then(Value::as_str).unwrap_or(&refresh).to_string();
    let session = xbox_live(access).await?;
    if !xbox_session_usable(&session) {
        return Err(XBOX_RECONNECT.into());
    }
    if !save_xbox(app, &next_refresh, &session, Some(&refresh)) { return Err(XBOX_NOT_SIGNED_IN.into()); }
    crate::log::info("xbox: session refreshed");
    Ok(session)
}

/// Issue #21, «Xbox library is incomplete»: asked without a size, Xbox Live answers with the 1000 most recent
/// entries (apps and console games included) and says nothing about the rest, so an account with a long
/// history lost its older PC games. The whole history is asked first; the plain request stays as the
/// way back when Xbox Live refuses the size.
async fn xbox_title_history(http: &reqwest::Client, session: &XboxSession) -> Result<Vec<Value>, String> {
    match xbox_title_history_page(http, session, Some(10_000)).await {
        Ok(titles) => {
            if titles.len() >= 1000 { crate::log::info(&format!("xbox history: {} entries with the whole history asked", titles.len())); }
            Ok(titles)
        }
        Err(error) if error == XBOX_RECONNECT => Err(error),
        Err(_) => {
            crate::log::info("xbox history: the whole history was refused, the default size is asked");
            xbox_title_history_page(http, session, None).await
        }
    }
}

async fn xbox_title_history_page(http: &reqwest::Client, session: &XboxSession, size: Option<u32>) -> Result<Vec<Value>, String> {
    let sized: Vec<(&str, String)> = size.map(|size| ("maxItems", size.to_string())).into_iter().collect();
    let mut body: Value = http
        .get(format!("https://titlehub.xboxlive.com/users/xuid({})/titles/titlehistory/decoration/detail,image,achievement", session.xuid))
        .query(&sized)
        .header("Authorization", xbox_auth(session))
        .header("x-xbl-contract-version", "2")
        .header("Accept-Language", "en-US")
        // The whole history is a long answer: on a slow line the usual wait cut it, and the 1000 most recent
        // entries took its place.
        .timeout(Duration::from_secs(if size.is_some() { 60 } else { 15 }))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| {
            if error.status() == Some(reqwest::StatusCode::UNAUTHORIZED) { XBOX_RECONNECT.to_string() }
            else { "Xbox Live could not load your title history.".to_string() }
        })?
        .json()
        .await
        .map_err(|_| "Xbox Live could not load your title history.".to_string())?;
    let has_more = ["/pagingInfo/continuationToken", "/continuationToken"].into_iter()
        .any(|path| body.pointer(path).and_then(Value::as_str).is_some_and(|token| !token.is_empty()));
    if has_more {
        crate::log::info("xbox history: the response marks the first page as incomplete");
    }
    match body.get_mut("titles").map(Value::take) {
        Some(Value::Array(titles)) => Ok(titles),
        _ => Err("Xbox Live could not load your title history.".into()),
    }
}

fn xbox_auth(session: &XboxSession) -> String {
    format!("XBL3.0 x={};{}", session.uhs, session.token)
}

/// PC games on the account with last-played times and minutes played.
pub async fn xbox_titles(app: &AppHandle, installed: &[String]) -> Result<Vec<XboxTitle>, String> {
    let session = xbox_session(app).await?;
    let http = client();
    let history = xbox_title_history(&http, &session).await?;
    let games: Vec<&Value> = history.iter()
        .filter(|title| title.get("type").and_then(Value::as_str) == Some("Game"))
        .filter(|title| title.get("pfn").and_then(Value::as_str).is_some_and(|pfn| !pfn.is_empty()))
        .collect();
    let titles: Vec<&Value> = games.iter().copied().filter(|title| has_pc_version(title)).collect();
    // Counts only: which filter leaves a library short is the first thing to know when it looks empty.
    crate::log::info(&format!("xbox history: {} entries, {} games with a package, {} played on a PC, {} with a PC version",
        history.len(), games.len(), games.iter().filter(|title| is_pc_title(title)).count(), titles.len()));
    let devices = summarize_platforms(games.iter().flat_map(|game| xbox_devices(game)));
    let platforms = summarize_platforms(games.iter().flat_map(|game| xbox_availabilities(game)).flat_map(xbox_offer_platforms));
    crate::log::info(&format!("xbox history platform counts: devices [{devices}] · offers [{platforms}]"));
    // The history holds only what was started at least once, on any device: a game bought and
    // never started isn't in it. These counts say where the rest of the history went.
    let is_game = |title: &&Value| title.get("type").and_then(Value::as_str) == Some("Game");
    let on_pc = |title: &&Value| xbox_devices(title).any(|device| ["PC", "Win32", "Windows"].iter().any(|pc| device.eq_ignore_ascii_case(pc)));
    let unpackaged = history.iter().filter(is_game).count() - games.len();
    let unpackaged_pc = history.iter().filter(is_game)
        .filter(|title| !title.get("pfn").and_then(Value::as_str).is_some_and(|pfn| !pfn.is_empty())).filter(on_pc).count();
    let listed = titles.iter().filter(|title| was_listed_from_history(title)).count();
    let unasked = titles.iter().filter(|title| !was_listed_from_history(title) && xbox_pc_product_id(title).is_none()).count();
    crate::log::info(&format!(
        "xbox history left out: {} not games, {unpackaged} games without a package ({unpackaged_pc} of them played on a PC), {} games without a PC version; kept: {listed} listed as they are, {} listed only if the Store says bought ({unasked} of them have no Store id to ask about)",
        history.len() - history.iter().filter(is_game).count(), games.len() - titles.len(), titles.len() - listed));

    let ids: Vec<String> = titles.iter().filter(|title| was_listed_from_history(title) || title.get("pfn")
        .and_then(Value::as_str).is_some_and(|family| installed.iter().any(|pfn| pfn.eq_ignore_ascii_case(family))))
        .filter_map(|title| xbox_json_title_id(title).map(|id| id.to_string())).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let minutes = if ids.is_empty() { Default::default() } else { xbox_minutes(&http, &xbox_auth(&session), &session.xuid, &ids).await };

    let mut list: Vec<XboxTitle> = titles
        .iter()
        .filter_map(|t| {
            let id = xbox_json_title_id(t).map(|id| id.to_string()).unwrap_or_default();
            let product = xbox_pc_product_id(t);
            Some(XboxTitle {
                pfn: t.get("pfn")?.as_str()?.to_string(),
                name: t.get("name")?.as_str()?.replace("(PC)", "").trim().to_string(),
                minutes: minutes.get(&id).copied().unwrap_or(0),
                last_played: t.pointer("/titleHistory/lastTimePlayed").and_then(Value::as_str).and_then(parse_iso).unwrap_or(0),
                image: t.get("displayImage").and_then(Value::as_str).map(String::from),
                product_id: product.map(String::from),
                achievements: t.get("achievement").and_then(xbox_achievements),
                title_id: id,
                local_only: !was_listed_from_history(t),
                store_owned: None,
                store_checked: 0,
                store_answer_schema: 0,
                other_products: xbox_pc_product_ids(t).into_iter()
                    .filter(|other| !product.is_some_and(|id| id.eq_ignore_ascii_case(other))).map(String::from).collect(),
                pc_per_catalog: false,
                from_purchases: false,
                played_on_pc: xbox_devices(t).any(|device| device.eq_ignore_ascii_case("PC")),
                store_pass: false,
            })
        })
        .collect();
    let per_catalog = xbox_titles_per_catalog(&http, &history, &list).await;
    list.extend(per_catalog);
    xbox_collection::complete(app, &http, &mut list).await;
    Ok(list)
}

/// A history entry `xbox_titles` keeps on Xbox Live's word alone.
fn in_xbox_pc_list(title: &Value) -> bool {
    title.get("type").and_then(Value::as_str) == Some("Game")
        && title.get("pfn").and_then(Value::as_str).is_some_and(|pfn| !pfn.is_empty())
        && has_pc_version(title)
}

/// Xbox Live's labels miss PC builds: a console game that came to PC later (backward compatible
/// ones did), a game the history holds without a package name, a game it files as an app. The
/// rest of the history is looked up in the public Store catalog, and what has a PC build there
/// is asked about like every other title. Nothing joins the Library on the catalog's word alone.
async fn xbox_titles_per_catalog(http: &reqwest::Client, history: &[Value], listed: &[XboxTitle]) -> Vec<XboxTitle> {
    let rest: Vec<(&Value, Vec<&str>)> = history.iter().filter(|title| !in_xbox_pc_list(title))
        .map(|title| (title, xbox_all_product_ids(title))).collect();
    let mut ids: Vec<String> = rest.iter().flat_map(|(_, ids)| ids.iter().map(|id| id.to_ascii_uppercase())).collect();
    ids.sort();
    ids.dedup();
    let facts = xbox_product_facts(http, &ids).await;
    let fact = |id: &str| facts.get(&id.to_ascii_uppercase());
    let (mut no_id, mut console, mut silent, mut repeated, mut unpackaged) = (0, 0, 0, 0, 0);
    let mut found: Vec<XboxTitle> = Vec::new();
    for (title, ids) in &rest {
        if ids.is_empty() { no_id += 1; continue; }
        let on_pc = xbox_devices(title).any(|device| ["PC", "Win32", "Windows"].iter().any(|pc| device.eq_ignore_ascii_case(pc)));
        // A universal package runs on a PC or on a console; only one started on a PC is taken as a PC build.
        let pc: Vec<&str> = ids.iter().copied()
            .filter(|id| fact(*id).is_some_and(|fact| fact.game && (fact.desktop || (fact.universal && on_pc)))).collect();
        if pc.is_empty() {
            if ids.iter().any(|id| fact(*id).is_some()) { console += 1 } else { silent += 1 }
            continue;
        }
        let pfn = pc.iter().filter_map(|id| fact(*id)).map(|fact| fact.pfn.as_str()).find(|pfn| !pfn.is_empty())
            .or_else(|| title.get("pfn").and_then(Value::as_str).filter(|pfn| !pfn.is_empty()));
        let (Some(pfn), Some(name)) = (pfn, title.get("name").and_then(Value::as_str)) else { unpackaged += 1; continue };
        let same = |known: &XboxTitle| known.pfn.eq_ignore_ascii_case(pfn)
            || xbox_title_products(known).any(|product| pc.iter().any(|id| id.eq_ignore_ascii_case(product)));
        if listed.iter().chain(found.iter()).any(same) { repeated += 1; continue; }
        found.push(XboxTitle {
            pfn: pfn.to_string(),
            name: name.replace("(PC)", "").trim().to_string(),
            minutes: 0,
            last_played: title.pointer("/titleHistory/lastTimePlayed").and_then(Value::as_str).and_then(parse_iso).unwrap_or(0),
            image: title.get("displayImage").and_then(Value::as_str).map(String::from),
            product_id: Some(pc[0].to_string()),
            achievements: title.get("achievement").and_then(xbox_achievements),
            title_id: xbox_json_title_id(title).map(|id| id.to_string()).unwrap_or_default(),
            local_only: true,
            store_owned: None,
            store_checked: 0,
            store_answer_schema: 0,
            other_products: pc[1..].iter().map(|id| id.to_string()).collect(),
            pc_per_catalog: true,
            from_purchases: false, played_on_pc: false, store_pass: false,
        });
    }
    crate::log::info(&format!(
        "xbox history beyond the PC list: {} entries; {} have a PC build in the Store catalog and are asked about; left out: {console} with no PC build (console only), {no_id} without a Store id, {silent} the catalog didn't answer for, {unpackaged} with a PC build but no package name, {repeated} already in the PC list",
        rest.len(), found.len()));
    if !found.is_empty() {
        // Game names only, so a missing game can be looked for here.
        let names: Vec<&str> = found.iter().take(60).map(|title| title.name.as_str()).collect();
        crate::log::info(&format!("xbox history: PC builds the catalog knows and Xbox Live doesn't label: {}{}",
            names.join(", "), if found.len() > names.len() { ", …" } else { "" }));
    }
    found
}

/// What the public Store catalog says about a product, kept between runs in the cache folder.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct XboxProductFacts {
    game: bool,
    /// A package for Windows' desktop.
    desktop: bool,
    /// A universal package: PC, console, or both.
    universal: bool,
    pfn: String,
    at: i64,
    title: String,
    image: Option<String>,
    /// What a bundle without a package of its own installs.
    parts: Vec<String>,
    /// Facts kept by an older Aster have no title: they are looked up once more.
    schema: u8,
}
const XBOX_PRODUCT_SCHEMA: u8 = 1;

/// The product's cover, as the Store shows it.
fn catalog_cover(product: &Value) -> Option<String> {
    let images = product.pointer("/LocalizedProperties/0/Images")?.as_array()?;
    let uri = ["Poster", "BoxArt", "BrandedKeyArt", "Tile"].iter()
        .find_map(|purpose| images.iter().find(|image| image.get("ImagePurpose").and_then(Value::as_str) == Some(purpose)))?
        .get("Uri")?.as_str()?;
    let uri = if uri.starts_with("//") { format!("https:{uri}") } else { uri.to_string() };
    uri.starts_with("http").then_some(uri)
}

const XBOX_PRODUCTS_FILE: &str = "xbox-products.json";
/// A product without a PC build is looked up again after this long: console games do gain one.
const XBOX_PRODUCT_RECHECK: i64 = 7 * 24 * 3600;
/// Products the catalog didn't answer for, asked once per run rather than at every scan.
static XBOX_PRODUCTS_SILENT: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(Default::default);

/// The facts and, for a bundle that has no package of its own, the products it installs.
fn catalog_product_facts(product: &Value, at: i64) -> (XboxProductFacts, Vec<String>) {
    let packages = crate::gamepass::all_packages(product);
    let depends = |package: &Value, platform: &str| package.get("PlatformDependencies").and_then(Value::as_array).is_some_and(|list| {
        list.iter().any(|d| d.get("PlatformName").and_then(Value::as_str).is_some_and(|name| name.eq_ignore_ascii_case(platform)))
    });
    let desktop = packages.iter().find(|package| depends(**package, "Windows.Desktop")).copied();
    let universal = packages.iter().find(|package| depends(**package, "Windows.Universal")).copied();
    let pfn = desktop.or(universal).and_then(|package| package.get("PackageFamilyName").and_then(Value::as_str)).filter(|pfn| !pfn.is_empty())
        .or_else(|| product.pointer("/Properties/PackageFamilyName").and_then(Value::as_str))
        .unwrap_or_default().to_string();
    let bundled: Vec<String> = if packages.is_empty() {
        product.get("DisplaySkuAvailabilities").and_then(Value::as_array).into_iter().flatten()
            .filter_map(|sku| sku.pointer("/Sku/Properties/BundledSkus").and_then(Value::as_array)).flatten()
            .filter_map(|item| item.get("BigId").and_then(Value::as_str))
            .filter(|id| crate::xbox_store::checked(id).is_ok()).map(|id| id.to_ascii_uppercase()).collect()
    } else { Vec::new() };
    let game = product.get("ProductKind").and_then(Value::as_str) == Some("Game");
    (XboxProductFacts {
        game, desktop: desktop.is_some(), universal: universal.is_some(), pfn, at, title: crate::gamepass::product_title(product),
        image: catalog_cover(product), parts: bundled.clone(), schema: XBOX_PRODUCT_SCHEMA,
    }, bundled)
}

/// Catalog facts for these products (ids in upper case): the ones kept from before, and a
/// lookup for the new ones and for the ones that had no PC build long enough ago.
async fn xbox_product_facts(http: &reqwest::Client, ids: &[String]) -> BTreeMap<String, XboxProductFacts> {
    let file = crate::paths::get().cache().join(XBOX_PRODUCTS_FILE);
    let mut known: BTreeMap<String, XboxProductFacts> = std::fs::read(&file).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    let stale = now() - XBOX_PRODUCT_RECHECK;
    let wanted: Vec<String> = {
        let silent = XBOX_PRODUCTS_SILENT.lock().unwrap_or_else(|e| e.into_inner());
        ids.iter().filter(|id| !silent.contains(*id) && !known.get(*id).is_some_and(|fact| fact.schema == XBOX_PRODUCT_SCHEMA && (fact.desktop || fact.at > stale))).cloned().collect()
    };
    if wanted.is_empty() { return known; }
    let market = crate::gamepass::market("en-US");
    let at = now();
    let mut bundles: Vec<(String, Vec<String>)> = Vec::new();
    let mut answered = 0;
    for product in crate::gamepass::products(http, &wanted, &market, "en-US").await {
        let Some(id) = product.get("ProductId").and_then(Value::as_str).map(str::to_ascii_uppercase) else { continue };
        let (fact, bundled) = catalog_product_facts(&product, at);
        if !bundled.is_empty() { bundles.push((id.clone(), bundled)); }
        known.insert(id, fact);
        answered += 1;
    }
    // A bundle installs other products: it has a PC build when one of them has.
    let mut parts: Vec<String> = bundles.iter().flat_map(|(_, parts)| parts.iter())
        .filter(|id| !known.get(*id).is_some_and(|fact| fact.schema == XBOX_PRODUCT_SCHEMA)).cloned().collect();
    parts.sort();
    parts.dedup();
    for product in crate::gamepass::products(http, &parts, &market, "en-US").await {
        let Some(id) = product.get("ProductId").and_then(Value::as_str).map(str::to_ascii_uppercase) else { continue };
        known.insert(id, catalog_product_facts(&product, at).0);
    }
    for (id, parts) in &bundles {
        let part = |desktop: bool| parts.iter().filter_map(|part| known.get(part))
            .find(|fact| fact.game && if desktop { fact.desktop } else { fact.universal }).cloned();
        let Some(part) = part(true).or_else(|| part(false)) else { continue };
        if let Some(bundle) = known.get_mut(id) {
            bundle.desktop = part.desktop;
            bundle.universal = part.universal;
            if bundle.pfn.is_empty() { bundle.pfn = part.pfn; }
        }
    }
    {
        let mut silent = XBOX_PRODUCTS_SILENT.lock().unwrap_or_else(|e| e.into_inner());
        silent.extend(wanted.iter().filter(|id| !known.contains_key(*id)).cloned());
    }
    crate::log::info(&format!("xbox catalog: {} products looked up, {answered} answered, {} kept from before",
        wanted.len(), ids.iter().filter(|id| !wanted.contains(*id)).count()));
    if let Ok(bytes) = serde_json::to_vec(&known) {
        let _ = std::fs::create_dir_all(crate::paths::get().cache());
        let part = file.with_extension("json.part");
        if std::fs::write(&part, bytes).is_err() || std::fs::rename(&part, &file).is_err() {
            crate::log::warn("xbox catalog: the product facts could not be kept");
        }
    }
    known
}

/// Titlehub's `achievement` decoration. Newer titles often report no achievement total,
/// only gamerscore, so the percentage comes from Xbox Live itself.
fn xbox_achievements(a: &Value) -> Option<Achievements> {
    let n = |k: &str| a.get(k).and_then(Value::as_u64).unwrap_or(0) as u32;
    let (unlocked, total, score, score_total) = (n("currentAchievements"), n("totalAchievements"), n("currentGamerscore"), n("totalGamerscore"));
    if total == 0 && score_total == 0 {
        return None;
    }
    let percent = a.get("progressPercentage").and_then(Value::as_f64).unwrap_or_else(|| {
        if score_total > 0 { 100.0 * score as f64 / score_total as f64 } else { 100.0 * unlocked as f64 / total as f64 }
    });
    Some(Achievements {
        unlocked,
        total,
        percent: percent.round().clamp(0.0, 100.0) as u8,
        gamerscore: (score_total > 0).then_some(score),
        gamerscore_total: (score_total > 0).then_some(score_total),
    })
}

/// Titlehub leaves the achievement count out for most newer titles. Counts learned before
/// carry over, and installed games, the ones Home shows, get theirs from their list.
pub async fn xbox_counts(app: &AppHandle, titles: &mut [XboxTitle], known: &[XboxTitle], installed: &[String]) {
    for t in titles.iter_mut() {
        let Some(a) = t.achievements.as_mut().filter(|a| a.total == 0) else { continue };
        let total = known.iter().find(|k| k.title_id == t.title_id).and_then(|k| k.achievements.as_ref()).map(|k| k.total);
        if let Some(total) = total.filter(|&n| n > 0) {
            a.count(a.unlocked, total);
        }
    }
    let todo: Vec<String> = titles
        .iter()
        .filter(|t| installed.iter().any(|pfn| pfn.eq_ignore_ascii_case(&t.pfn)) && t.achievements.as_ref().is_some_and(|a| a.total == 0))
        .map(|t| t.title_id.clone())
        .collect();
    let lists = futures::future::join_all(todo.iter().map(|id| xbox_achievement_list(app, id))).await;
    for (id, list) in todo.iter().zip(lists) {
        match list {
            Ok(list) if !list.is_empty() => {
                if let Some(a) = titles.iter_mut().find(|t| &t.title_id == id).and_then(|t| t.achievements.as_mut()) {
                    a.count(list.iter().filter(|x| x.unlocked).count() as u32, list.len() as u32);
                }
            }
            Ok(_) => {}
            Err(e) => crate::log::warn(&format!("xbox achievements for {id}: {e}")),
        }
    }
}

/// A bought game is asked about again after this long: it can be refunded meanwhile.
const XBOX_OWNERSHIP_TTL: i64 = 7 * 24 * 3600;
/// "Not bought" is asked again much sooner: a game bought today must not wait a week to show up.
/// Asking about a whole history takes the Store some twenty seconds, in the background.
const XBOX_NOT_OWNED_TTL: i64 = 6 * 3600;
/// 2: every PC product of a title is asked about, not only the first one the history names.
const XBOX_OWNERSHIP_SCHEMA: u8 = 2;
static XBOX_OWNERSHIP_ASKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Games in the Xbox history with a PC version that history alone can't vouch for (`local_only`)
/// join the Library when the Store says they were bought. Earlier answers carry over; the rest
/// are asked in the background, one product at a time, so the Library never waits on the Store,
/// and the Library is refreshed when a bought game turns up.
pub(crate) fn carry_xbox_store_answers(titles: &mut [XboxTitle], known: &[XboxTitle]) {
    for title in titles.iter_mut().filter(|title| title.local_only) {
        carry_xbox_store_answer(title, known);
    }
}

pub(crate) fn check_xbox_ownership(app: &AppHandle, titles: &[XboxTitle]) {
    let ask = xbox_ownership_questions(titles, now());
    let owned = titles.iter().filter(|t| t.local_only && t.store_owned == Some(true)).count();
    crate::log::info(&format!("xbox ownership: {} from history only, {owned} bought per the Store, {} products to ask about",
        titles.iter().filter(|t| t.local_only).count(), ask.len()));
    crate::log::info(&format!("xbox library from the account: {}", xbox_library_counts(titles, None)));
    if ask.is_empty() || XBOX_OWNERSHIP_ASKING.swap(true, std::sync::atomic::Ordering::SeqCst) { return; }
    let app = app.clone();
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let state = app.state::<AppState>();
        let mut all = std::collections::HashMap::new();
        let mut pending = std::collections::HashMap::new();
        let mut found = 0;
        // Answers are kept in small groups, and at once when a game turns out bought, so closing
        // Aster midway loses at most a few, and bought games reach the Library while the rest is asked.
        type Answers = std::collections::HashMap<String, crate::install::Ownership>;
        let mut keep = |all: &Answers, pending: &mut Answers, last: bool| {
            if pending.is_empty() && !(last && found > 0) { return; }
            let added = {
                let mut cache = state.cache.lock().unwrap();
                // Every answer so far: a title with several products is settled by all of them together.
                let added = apply_xbox_ownership(&mut cache.owned_xbox, all, now());
                if added > 0 || last && found > 0 {
                    let titles = cache.owned_xbox.clone();
                    merge_xbox(&mut cache.library, &titles);
                    cache.library.sort_by_cached_key(|g| crate::library::sort_key(&g.name));
                }
                state.save_cache(&cache);
                added
            };
            pending.clear();
            found += added;
            if added > 0 || last && found > 0 { let _ = tauri::Emitter::emit(&app, "linked-library-refreshed", ()); }
        };
        crate::install::ownership_each(&ask, std::time::Duration::from_secs(10 * 60), |product, answer| {
            all.insert(product.to_string(), answer);
            pending.insert(product.to_string(), answer);
            if answer != crate::install::Ownership::None || pending.len() >= 10 { keep(&all, &mut pending, false); }
        });
        keep(&all, &mut pending, true);
        let bought = all.values().filter(|a| **a == crate::install::Ownership::Owned).count();
        let pass = all.values().filter(|a| **a == crate::install::Ownership::Pass).count();
        crate::log::info(&format!("xbox ownership: asked {}, answered {}, bought {bought}, game pass {pass}, {found} added, {} s",
            ask.len(), all.len(), started.elapsed().as_secs()));
        let titles = state.cache.lock().unwrap().owned_xbox.clone();
        crate::log::info(&format!("xbox library after the Store answered: {}", xbox_library_counts(&titles, Some(&all))));
        XBOX_OWNERSHIP_ASKING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
}

/// One line of counts: what the account owns per the Store, what the Library lists of it, and
/// what it leaves out, by reason. With this run's answers, "not bought" is split further.
fn xbox_library_counts(titles: &[XboxTitle], answers: Option<&std::collections::HashMap<String, crate::install::Ownership>>) -> String {
    // Where the Store knows nothing of the account, a game played on a PC is listed as it is.
    let vouched = xbox_store_vouches(titles);
    let local = || titles.iter().filter(|t| t.local_only && !(t.played_on_pc && !vouched));
    let owned = local().filter(|t| t.store_owned == Some(true)).count();
    let as_they_are = titles.len() - local().count();
    let not_bought = local().filter(|t| t.store_owned == Some(false)).count();
    let split = answers.map(|answers| {
        let on_pass = local().filter(|t| t.store_owned == Some(false)).filter(|t| xbox_title_products(t).any(|id| {
            answers.iter().any(|(product, answer)| product.eq_ignore_ascii_case(id) && *answer == crate::install::Ownership::Pass)
        })).count();
        format!(" ({on_pass} of them on Game Pass only)")
    }).unwrap_or_default();
    format!(
        "owned per the Store {owned} ({} of them have a PC build Xbox Live doesn't label); listed {} ({as_they_are} from history as they are, {owned} bought); left out: {not_bought} not bought per the Store{split} (Game Pass, a trial, or the Store signed in to another account), {} the Store hasn't answered for, {} without a Store id",
        local().filter(|t| t.store_owned == Some(true) && t.pc_per_catalog).count(),
        as_they_are + owned,
        local().filter(|t| t.store_owned.is_none() && t.product_id.is_some()).count(),
        local().filter(|t| t.store_owned.is_none() && t.product_id.is_none()).count())
}

fn xbox_title_products(title: &XboxTitle) -> impl Iterator<Item = &str> {
    title.product_id.as_deref().into_iter().chain(title.other_products.iter().map(String::as_str))
}

/// Makes `product` the one the title installs and opens by; the one it had stays among the others.
fn prefer_xbox_product(title: &mut XboxTitle, product: &str) {
    if title.product_id.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(product)) { return; }
    title.other_products.retain(|id| !id.eq_ignore_ascii_case(product));
    if let Some(previous) = title.product_id.replace(product.to_string()) { title.other_products.insert(0, previous); }
}

fn carry_xbox_store_answer(title: &mut XboxTitle, known: &[XboxTitle]) {
    // The account's purchases have already settled it.
    if title.product_id.is_none() || title.store_owned == Some(true) { return; }
    let prior = known.iter().find(|entry| {
        entry.pfn.eq_ignore_ascii_case(&title.pfn)
            && xbox_title_products(entry).any(|id| xbox_title_products(title).any(|own| own.eq_ignore_ascii_case(id)))
            && entry.store_checked > 0
            // Keep bought games. Older negative answers may be missing or subscription replies.
            && (entry.store_owned == Some(true)
                || (entry.store_owned == Some(false) && entry.store_answer_schema == XBOX_OWNERSHIP_SCHEMA))
    });
    if let Some(prior) = prior {
        title.store_owned = prior.store_owned;
        title.store_pass = prior.store_pass;
        title.store_checked = prior.store_checked;
        title.store_answer_schema = prior.store_answer_schema;
        // The edition the Store said was bought is the one to install.
        if let Some(bought) = prior.product_id.as_deref().filter(|_| prior.store_owned == Some(true)) {
            prefer_xbox_product(title, bought);
        }
    }
}

/// Store ids to ask about: every PC product of the titles history alone can't vouch for, never
/// answered or answered long enough ago.
fn xbox_ownership_questions(titles: &[XboxTitle], now: i64) -> Vec<String> {
    let due = |t: &XboxTitle| t.store_checked <= 0
        || t.store_checked <= now - if t.store_owned == Some(true) { XBOX_OWNERSHIP_TTL } else { XBOX_NOT_OWNED_TTL };
    let mut ask: Vec<String> = titles.iter()
        .filter(|t| t.local_only && due(*t))
        .flat_map(|t| xbox_title_products(t).map(String::from))
        .collect();
    ask.sort_by_key(|id| id.to_ascii_uppercase());
    ask.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    ask
}

/// Writes the Store's answers on the titles; returns how many became bought. Titles the Store
/// didn't answer for keep what they had.
fn apply_xbox_ownership(titles: &mut [XboxTitle], answers: &std::collections::HashMap<String, crate::install::Ownership>, checked: i64) -> usize {
    let mut found = 0;
    for t in titles.iter_mut().filter(|t| t.local_only) {
        let asked = xbox_title_products(t).count();
        let answered: Vec<(String, crate::install::Ownership)> = xbox_title_products(t).filter_map(|id| {
            answers.iter().find(|(k, _)| k.eq_ignore_ascii_case(id)).map(|(_, a)| (id.to_string(), *a))
        }).collect();
        if answered.is_empty() { continue; }
        match answered.iter().find(|(_, answer)| *answer == crate::install::Ownership::Owned) {
            Some((bought, _)) => {
                if t.store_owned != Some(true) { found += 1; }
                prefer_xbox_product(t, bought);
                t.store_owned = Some(true);
                t.store_pass = false;
            }
            // The bought edition may be one the Store hasn't answered for yet.
            None if t.store_owned == Some(true) && answered.len() < asked => continue,
            None => {
                t.store_owned = Some(false);
                t.store_pass = answered.iter().any(|(_, answer)| *answer == crate::install::Ownership::Pass);
            }
        }
        t.store_checked = checked;
        t.store_answer_schema = XBOX_OWNERSHIP_SCHEMA;
    }
    found
}

fn checked_xbox_title(value: u32) -> Option<u32> {
    (value > 0 && value < u32::MAX).then_some(value)
}

fn xbox_json_title_id(title: &Value) -> Option<u32> {
    let id = title.get("titleId")?;
    checked_xbox_title(id.as_u64().and_then(|id| u32::try_from(id).ok()).or_else(|| id.as_str()?.parse().ok())?)
}

fn xbox_devices(title: &Value) -> impl Iterator<Item = &str> {
    title.get("devices").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str)
}

fn xbox_availabilities(title: &Value) -> impl Iterator<Item = &Value> {
    title.pointer("/detail/availabilities").and_then(Value::as_array).into_iter().flatten()
}

fn xbox_offer_platforms(offer: &Value) -> impl Iterator<Item = &str> {
    offer.get("Platforms").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str)
}

fn is_pc_platform(platform: &str) -> bool {
    ["PC", "Windows.Desktop", "Windows.PC"].iter().any(|pc| platform.eq_ignore_ascii_case(pc))
}

fn summarize_platforms<'a>(values: impl Iterator<Item = &'a str>) -> String {
    const KNOWN: &[&str] = &[
        "PC", "Win32", "Windows", "Windows.Desktop", "Windows.PC", "Windows.Universal",
        "XboxOne", "XboxSeries", "XboxSeriesX", "Xbox360", "Windows.Xbox", "Mobile", "Android", "iOS", "Cloud", "Scarlett",
    ];
    let mut counts = BTreeMap::new();
    for value in values {
        // A service value can be arbitrary. Log only recognized platform names and totals.
        let label = KNOWN.iter().copied().find(|label| value.eq_ignore_ascii_case(label)).unwrap_or("other");
        *counts.entry(label).or_insert(0_u32) += 1;
    }
    counts.into_iter().map(|(label, count)| format!("{label} {count}")).collect::<Vec<_>>().join(", ")
}

/// A game played on a PC: Xbox Live lists PC among its devices and, where the Store says
/// which platforms its listings are for, one of them is Windows' desktop. Console-only games and
/// games only ever streamed (cloud) list neither.
fn is_pc_title(title: &Value) -> bool {
    let on_pc = xbox_devices(title).any(|device| ["PC", "Win32", "Windows"].iter().any(|pc| device.eq_ignore_ascii_case(pc)));
    let mut platforms = xbox_availabilities(title).flat_map(xbox_offer_platforms).peekable();
    on_pc && (platforms.peek().is_none() || platforms.any(|p| is_pc_platform(p) || p.eq_ignore_ascii_case("Windows.Universal")))
}

/// Availability on PC, irrespective of how the account got access to the game.
fn has_pc_version(title: &Value) -> bool {
    is_pc_title(title) || xbox_availabilities(title).flat_map(xbox_offer_platforms).any(is_pc_platform)
}

// Match the old library behavior. Broader recognition can enrich games found on disk,
// but history alone cannot add the newly recognized games as if they were purchases.
fn was_listed_from_history(title: &Value) -> bool {
    let mut platforms = xbox_availabilities(title).flat_map(xbox_offer_platforms).peekable();
    let no_offers = platforms.peek().is_none();
    let legacy_pc_device = xbox_devices(title).any(|device| matches!(device, "PC" | "Win32" | "Windows"));
    (no_offers && legacy_pc_device) || platforms.any(|platform| {
        matches!(platform, "Windows.Desktop" | "Windows.PC") || (legacy_pc_device && platform == "Windows.Universal")
    })
}

fn xbox_pc_product_id(title: &Value) -> Option<&str> {
    let mut unclassified = None;
    for offer in xbox_availabilities(title) {
        let Some(id) = offer.get("ProductId").and_then(Value::as_str).filter(|id| !id.is_empty()) else { continue };
        let mut platforms = xbox_offer_platforms(offer).peekable();
        if platforms.peek().is_none() && unclassified.is_none() {
            unclassified = Some(id);
        } else if platforms.any(is_pc_platform) {
            return Some(id);
        }
    }
    unclassified
}

/// Every Store product of the title that a PC can install, the one `xbox_pc_product_id` picks first.
fn xbox_pc_product_ids(title: &Value) -> Vec<&str> {
    let (mut pc, mut unclassified): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    for offer in xbox_availabilities(title) {
        let Some(id) = offer.get("ProductId").and_then(Value::as_str).filter(|id| crate::xbox_store::checked(id).is_ok()) else { continue };
        let mut platforms = xbox_offer_platforms(offer).peekable();
        let list = if platforms.peek().is_none() { &mut unclassified } else if platforms.any(is_pc_platform) { &mut pc } else { continue };
        if !list.iter().any(|known| known.eq_ignore_ascii_case(id)) { list.push(id); }
    }
    if pc.is_empty() { unclassified } else { pc }
}

/// Every Store product the history names for the title, whatever it is for.
fn xbox_all_product_ids(title: &Value) -> Vec<&str> {
    let mut ids: Vec<&str> = Vec::new();
    for id in xbox_availabilities(title).filter_map(|offer| offer.get("ProductId").and_then(Value::as_str)) {
        if crate::xbox_store::checked(id).is_ok() && !ids.iter().any(|known| known.eq_ignore_ascii_case(id)) { ids.push(id); }
    }
    ids
}

fn single_title(mut ids: impl Iterator<Item = u32>) -> Option<u32> {
    let first = ids.next()?;
    ids.all(|id| id == first).then_some(first)
}

fn cached_xbox_title(titles: &[XboxTitle], pfn: &str, products: &[&str]) -> Option<u32> {
    let id_of = |title: &XboxTitle| title.title_id.parse::<u32>().ok().and_then(checked_xbox_title);
    if !pfn.is_empty() {
        if let Some(id) = single_title(titles.iter().filter(|title| title.pfn.eq_ignore_ascii_case(pfn)).filter_map(id_of)) {
            return Some(id);
        }
    }
    products.iter().find_map(|product| {
        single_title(titles.iter().filter(|title| title.product_id.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(product))).filter_map(id_of))
    })
}

fn live_xbox_title(titles: &[Value], pfn: &str, products: &[&str]) -> Option<u32> {
    let resolve = |matches: Vec<&Value>| {
        single_title(matches.iter().copied().filter(|title| is_pc_title(title)).filter_map(xbox_json_title_id))
            .or_else(|| single_title(matches.into_iter().filter_map(xbox_json_title_id)))
    };
    if !pfn.is_empty() {
        let matches = titles.iter().filter(|title| title.get("pfn").and_then(Value::as_str).is_some_and(|id| id.eq_ignore_ascii_case(pfn))).collect();
        if let Some(id) = resolve(matches) { return Some(id); }
    }
    products.iter().find_map(|product| {
        let matches = titles.iter().filter(|title| {
            title.pointer("/detail/availabilities").and_then(Value::as_array).is_some_and(|items| {
                items.iter().any(|item| item.get("ProductId").and_then(Value::as_str).is_some_and(|id| id.eq_ignore_ascii_case(product)))
            })
        }).collect();
        resolve(matches)
    })
}

fn gdk_xbox_identity(contents: &str) -> (Option<u32>, Option<String>) {
    let Ok(doc) = roxmltree::Document::parse(contents) else { return (None, None) };
    let root = doc.root_element();
    if !root.has_tag_name("Game") { return (None, None) }
    let node = |name| root.children().find(|child| child.has_tag_name(name)).and_then(|child| child.text()).map(str::trim);
    // MicrosoftGame.config stores the TitleId in hexadecimal; Xbox Live wants decimal.
    let id = node("TitleId").and_then(|value| {
        let hex = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")).unwrap_or(value);
        u32::from_str_radix(hex, 16).ok().and_then(checked_xbox_title)
    });
    let store = node("StoreId").filter(|id| crate::xbox_store::checked(id).is_ok()).map(String::from);
    (id, store)
}

pub(crate) fn installed_xbox_identity(dir: &str) -> (Option<u32>, Option<String>) {
    let path = std::path::Path::new(dir).join("MicrosoftGame.config");
    if !path.metadata().is_ok_and(|meta| meta.is_file() && meta.len() <= 256 * 1024) { return (None, None) }
    std::fs::read_to_string(path).ok().map(|contents| gdk_xbox_identity(&contents)).unwrap_or_default()
}

fn xbox_locale(app: &AppHandle) -> &'static str {
    let state = app.state::<AppState>();
    let user = state.user.lock().unwrap();
    match user.settings.language.as_str() {
        "it" => "it-IT",
        "fr" => "fr-FR",
        "de" => "de-DE",
        "es" => "es-ES",
        "ru" => "ru-RU",
        _ => "en-US",
    }
}

pub async fn xbox_game_achievements(
    app: &AppHandle, game: Option<&Game>, product: Option<&str>, primary: Option<&str>, known: &[XboxTitle],
) -> Result<(u32, Vec<Achievement>), String> {
    // Authorization errors must surface even when the cache has no entry for this game.
    let session = xbox_session(app).await?;
    let local = game.and_then(|game| game.install_dir.clone());
    let (local_title, local_product) = match local {
        Some(dir) => tauri::async_runtime::spawn_blocking(move || installed_xbox_identity(&dir)).await.unwrap_or_default(),
        None => (None, None),
    };
    let launch_product = game.and_then(|game| match &game.launch {
        Launch::Uri { uri } => Url::parse(uri).ok().filter(|url| url.scheme() == "msxbox").and_then(|url| {
            url.query_pairs().find(|(key, _)| key.eq_ignore_ascii_case("productId")).map(|(_, value)| value.into_owned())
        }),
        _ => None,
    });
    let products: Vec<&str> = [local_product.as_deref(), primary, product, launch_product.as_deref()].into_iter()
        .flatten().filter(|id| crate::xbox_store::checked(id).is_ok()).collect();
    let pfn = game.map_or("", |game| game.source_id.trim());
    let http = client();
    let key = format!("{}|{}", pfn.to_ascii_lowercase(), products.join(",").to_ascii_uppercase());
    let remembered = XBOX_TITLE_IDS.lock().unwrap_or_else(|e| e.into_inner()).get(&key).copied();
    let title = if let Some(id) = local_title.or(remembered).or_else(|| cached_xbox_title(known, pfn, &products)) {
        id
    } else {
        let titles = xbox_title_history(&http, &session).await?;
        match live_xbox_title(&titles, pfn, &products) {
            Some(id) => id,
            // A game never played isn't in the play history: the Store catalog still knows its title id.
            None => catalog_xbox_title(&http, &products).await.ok_or(XBOX_TITLE_UNKNOWN)?,
        }
    };
    XBOX_TITLE_IDS.lock().unwrap_or_else(|e| e.into_inner()).insert(key, title);
    if let Some(game) = game { XBOX_GAME_TITLES.lock().unwrap_or_else(|e| e.into_inner()).insert(game.id.clone(), title); }
    let list = xbox_title_achievements(app, &http, session, &title.to_string()).await?;
    Ok((title, list))
}

/// Every achievement of an Xbox title with the player's progress, unlocked ones first.
pub async fn xbox_achievement_list(app: &AppHandle, title_id: &str) -> Result<Vec<Achievement>, String> {
    let session = xbox_session(app).await?;
    xbox_title_achievements(app, &client(), session, title_id).await
}

/// The list, renewing the session once when Xbox Live refuses it before asking to reconnect.
async fn xbox_title_achievements(app: &AppHandle, http: &reqwest::Client, session: XboxSession, title_id: &str) -> Result<Vec<Achievement>, String> {
    let language = xbox_locale(app);
    let refused = |error: Failure| match (error.code, error.http) {
        (Code::XboxAccountRefused, Some(401)) => XBOX_RECONNECT.to_string(),
        (Code::XboxAccountRefused, _) => XBOX_ACHIEVEMENTS_UNAVAILABLE.to_string(),
        _ => error.into(),
    };
    match xbox_achievement_page_list(http, &session, title_id, language).await {
        Err(error) if error.is(Code::XboxAccountRefused) => {
            crate::log::info("xbox achievements: session refused, renewing it once");
            let session = xbox_session_renewed(app, true).await?;
            xbox_achievement_page_list(http, &session, title_id, language).await.map_err(refused)
        }
        other => other.map_err(refused),
    }
}

/// The Xbox title id the Store catalog lists for these products (`AlternateIds`, `XboxTitleId`).
async fn catalog_xbox_title(http: &reqwest::Client, products: &[&str]) -> Option<u32> {
    if products.is_empty() { return None }
    let ids: Vec<String> = products.iter().map(|id| id.to_ascii_uppercase()).collect();
    let found = catalog_title_id(&crate::gamepass::products(http, &ids, "US", "en-US").await);
    if let Some(id) = found { crate::log::info(&format!("xbox achievements: title {id} found in the Store catalog")); }
    found
}

fn catalog_title_id(products: &[Value]) -> Option<u32> {
    products.iter().filter_map(|product| product.get("AlternateIds")?.as_array()).flatten().find_map(|id| {
        if id.get("IdType")?.as_str()? != "XboxTitleId" { return None }
        id.get("Value")?.as_str()?.trim().parse().ok().and_then(checked_xbox_title)
    })
}

/// Only the title's own permanent achievements: Xbox Live can also return challenges and
/// rows tied to another title.
fn xbox_row_belongs(row: &Value, title_id: &str) -> bool {
    let persistent = row.get("achievementType").and_then(Value::as_str).is_none_or(|kind| kind.eq_ignore_ascii_case("Persistent"));
    let titles = row.get("titleAssociations").and_then(Value::as_array).filter(|list| !list.is_empty());
    let ours = titles.is_none_or(|list| list.iter().any(|title| {
        let id = title.get("id");
        id.and_then(Value::as_u64).map(|id| id.to_string()).or_else(|| id.and_then(Value::as_str).map(str::to_owned)).as_deref() == Some(title_id)
    }));
    persistent && ours
}

fn xbox_achievement_page<'a>(body: &'a Value, title_id: &str) -> Result<(Vec<Achievement>, Option<&'a str>), String> {
    let records = body.get("achievements").and_then(Value::as_array).ok_or(XBOX_ACHIEVEMENTS_INVALID)?;
    let mut list = Vec::new();
    let mut understood = 0;
    for record in records {
        if !xbox_row_belongs(record, title_id) { understood += 1; continue }
        if let Some(scid) = record.get("serviceConfigId").and_then(Value::as_str).and_then(checked_scid) {
            XBOX_SCIDS.lock().unwrap_or_else(|e| e.into_inner()).insert(title_id.to_owned(), scid);
        }
        if let Some(entry) = xbox_achievement(record) { understood += 1; list.push(entry); }
    }
    if !records.is_empty() && understood == 0 { return Err(XBOX_ACHIEVEMENTS_INVALID.into()) }
    let continuation = body.pointer("/pagingInfo/continuationToken").and_then(Value::as_str).filter(|token| !token.is_empty());
    Ok((list, continuation))
}

async fn xbox_achievement_page_list(http: &reqwest::Client, session: &XboxSession, title_id: &str, language: &str) -> Result<Vec<Achievement>, Failure> {
    let mut list = Vec::new();
    let mut token = None::<String>;
    for _ in 0..20 {
        let mut request = http
            .get(format!("https://achievements.xboxlive.com/users/xuid({})/achievements", session.xuid))
            .query(&[("titleId", title_id), ("maxItems", "100")])
            .header("Authorization", xbox_auth(session))
            .header("x-xbl-contract-version", "2")
            .header("Accept-Language", language);
        if let Some(ref next) = token {
            request = request.query(&[("continuationToken", next)]);
        }
        let body: Value = request
            .send().await.and_then(reqwest::Response::error_for_status)
            .map_err(|error| match error.status() {
                Some(reqwest::StatusCode::UNAUTHORIZED) => Failure::fixed(Code::XboxAccountRefused, XBOX_REFUSED_401).with_http(401),
                Some(reqwest::StatusCode::FORBIDDEN) => Failure::fixed(Code::XboxAccountRefused, XBOX_REFUSED_403).with_http(403),
                _ => XBOX_ACHIEVEMENTS_UNAVAILABLE.into(),
            })?
            .json().await.map_err(|_| Failure::from(XBOX_ACHIEVEMENTS_INVALID))?;
        let (page, next) = xbox_achievement_page(&body, title_id)?;
        list.extend(page);
        let Some(next) = next else {
            // Unlocked ones newest first, then the ones under way, furthest along first.
            list.sort_by_key(|entry| (!entry.unlocked, -entry.unlocked_at.unwrap_or(0),
                std::cmp::Reverse(entry.progress.map_or(0, |p| p.current * 1000 / p.target.max(1)))));
            return Ok(list);
        };
        if token.as_deref() == Some(next) { return Err(XBOX_ACHIEVEMENTS_INVALID.into()) }
        token = Some(next.to_string());
    }
    Err(XBOX_ACHIEVEMENTS_INVALID.into())
}

/// Counted progress of a locked achievement: one requirement with a numeric target, already started.
fn xbox_progress(a: &Value) -> Option<AchievementProgress> {
    let requirements = a.pointer("/progression/requirements")?.as_array()?;
    let [requirement] = requirements.as_slice() else { return None };
    let number = |key: &str| requirement.get(key).and_then(|value| value.as_u64().or_else(|| value.as_str()?.trim().parse().ok()));
    let target = number("target").filter(|&target| target > 1)?;
    let current = number("current").filter(|&current| current > 0 && current < target)?;
    Some(AchievementProgress { current, target })
}

fn xbox_achievement(a: &Value) -> Option<Achievement> {
    // A revoked unlock counts as locked again.
    let unlocked = a.get("progressState")?.as_str()? == "Achieved" && !a.get("isRevoked").and_then(Value::as_bool).unwrap_or(false);
    let secret = !unlocked && a.get("isSecret").and_then(Value::as_bool).unwrap_or(false);
    let text = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let locked_text = Some(text("lockedDescription")).filter(|line| !line.trim().is_empty() || secret).unwrap_or_else(|| text("description"));
    Some(Achievement {
        provider_id: a.get("id").and_then(Value::as_str).map(str::to_owned),
        name: a.get("name")?.as_str()?.to_string(),
        description: if unlocked { text("description") } else { locked_text },
        icon: a
            .get("mediaAssets")
            .and_then(Value::as_array)
            .and_then(|m| m.iter().find(|x| x.get("type").and_then(Value::as_str) == Some("Icon")))
            .and_then(|x| x.get("url")?.as_str())
            .map(String::from),
        unlocked,
        // Locked ones carry year 1 here.
        unlocked_at: a.pointer("/progression/timeUnlocked").and_then(Value::as_str).and_then(parse_iso).filter(|&t| unlocked && t > 0),
        rarity: a.pointer("/rarity/currentPercentage").and_then(Value::as_f64).map(|r| r as f32),
        gamerscore: a
            .get("rewards")
            .and_then(Value::as_array)
            .and_then(|r| r.iter().find(|x| x.get("type").and_then(Value::as_str) == Some("Gamerscore")))
            .and_then(|x| x.get("value")?.as_str()?.parse().ok()),
        progress: if unlocked { None } else { xbox_progress(a) },
        secret,
    })
}

/// Minutes played per title id. Xbox Live answers slower the more titles one request names
/// (246 took 17 s, past the client's timeout), so they go in batches, all at once.
async fn xbox_minutes(http: &reqwest::Client, auth: &str, xuid: &str, ids: &[&str]) -> std::collections::HashMap<String, u64> {
    let batches = ids.chunks(50).map(|chunk| xbox_minutes_batch(http, auth, xuid, chunk));
    let mut minutes = std::collections::HashMap::new();
    for batch in futures::future::join_all(batches).await {
        match batch {
            Ok(found) => minutes.extend(found),
            Err(e) => crate::log::warn(&format!("xbox playtime: {e}")),
        }
    }
    minutes
}

async fn xbox_minutes_batch(http: &reqwest::Client, auth: &str, xuid: &str, ids: &[&str]) -> Result<Vec<(String, u64)>, String> {
    let body = serde_json::json!({
        "arrangebyfield": "xuid",
        "xuids": [xuid],
        "stats": ids.iter().map(|id| serde_json::json!({ "name": "MinutesPlayed", "titleid": id })).collect::<Vec<_>>(),
    });
    let v: Value = http
        .post("https://userstats.xboxlive.com/batch")
        .header("Authorization", auth)
        .header("x-xbl-contract-version", "2")
        .json(&body)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    Ok(v.pointer("/statlistscollection/0/stats")
        .and_then(Value::as_array)
        .map(|stats| {
            stats
                .iter()
                .filter_map(|s| {
                    let id = s.get("titleid")?.as_str()?.to_string();
                    let value = s.get("value")?.as_str()?.parse().ok()?;
                    Some((id, value))
                })
                .collect()
        })
        .unwrap_or_default())
}

/// Title history links its art over plain http, which the page's content policy refuses, and at
/// full size, a megabyte or more per cover.
fn cover_url(image: &str) -> String {
    let url = image.strip_prefix("http://").map_or_else(|| image.to_string(), |rest| format!("https://{rest}"));
    if url.contains("store-images.") && !url.contains('?') {
        format!("{url}?w=600")
    } else {
        url
    }
}

/// Installed games gain account playtime; the rest open their page in the Xbox app to
/// install, or the Microsoft Store when Live sent no store id.
pub fn merge_xbox(games: &mut Vec<Game>, titles: &[XboxTitle]) {
    let vouched = xbox_store_vouches(titles);
    for t in titles {
        let last = (t.last_played > 0).then_some(t.last_played);
        // Listed: what the Store says is bought. Listing every game played on a PC, as Playnite does, filled
        // the Library with Game Pass games that had left the subscription (23 Dec: 254 listed, 46 of them
        // bought); Game Pass has its own tab. Only where the Store knows nothing of this account, signed in
        // to another one or to none, the games played on a PC stay: there its «no» says nothing.
        let local_only = t.local_only && t.store_owned != Some(true) && !(t.played_on_pc && !vouched);
        if let Some(g) = games.iter_mut().find(|g| g.source == "xbox" && g.source_id.eq_ignore_ascii_case(&t.pfn) && (!local_only || g.installed)) {
            g.playtime_minutes = g.playtime_minutes.max(t.minutes);
            g.last_played = g.last_played.max(last);
            g.achievements = t.achievements.clone();
            continue;
        }
        // A UWP Xbox game (no MicrosoftGame.config) is found through the account title it belongs to.
        #[cfg(windows)]
        if let Some(mut g) = crate::library::installed_uwp_game(&t.pfn, &t.name) {
            g.playtime_minutes = t.minutes;
            g.last_played = last;
            g.art.cover.extend(t.image.as_deref().map(cover_url));
            g.achievements = t.achievements.clone();
            games.push(g);
            continue;
        }
        if local_only {
            continue;
        }
        let uri = match &t.product_id {
            Some(id) => format!("msxbox://game/?productId={id}"),
            None => format!("ms-windows-store://pdp/?PFN={}", t.pfn),
        };
        let mut g = Game::new("xbox", t.pfn.clone(), t.name.clone(), Launch::Uri { uri });
        g.installed = false;
        g.playtime_minutes = t.minutes;
        g.last_played = last;
        g.art.cover.extend(t.image.as_deref().map(cover_url));
        g.achievements = t.achievements.clone();
        games.push(g);
    }
}

/// `2026-10-28T12:34:56.1234567Z` → unix seconds (UTC only, which is all Xbox Live sends).
pub(crate) fn parse_iso(s: &str) -> Option<i64> {
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let mut t = time.trim_end_matches('Z').split(':');
    let (h, min) = (t.next()?.parse::<i64>().ok()?, t.next()?.parse::<i64>().ok()?);
    let sec = t.next().and_then(|x| x.split('.').next()?.parse::<i64>().ok()).unwrap_or(0);
    // Days from civil (Howard Hinnant).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146097 + doe - 719468) * 86400 + h * 3600 + min * 60 + sec)
}

// A loan without a matching membership can describe files still on disk,
// but it cannot offer a new installation from an old local scan.
fn can_offer_steam_install(game: &OwnedSteam) -> bool {
    !game.license_revoked && (game.family_copies == 0 || game.family_scope.is_some())
}

/// A fresh catalog replaces remote entries, but never removes installed files
/// or changes the launch command of a local game when a shared license expires.
pub fn merge_steam(games: &mut Vec<Game>, owned: &[OwnedSteam]) {
    let active: std::collections::HashSet<_> = owned.iter().filter(|g| can_offer_steam_install(g)).map(|g| g.appid).collect();
    games.retain_mut(|game| {
        if game.source != "steam" { return true; }
        game.steam_family_copies = 0;
        game.steam_family_pool_size = 0;
        game.steam_license_revoked = false;
        game.installed || game.source_id.parse::<u32>().is_ok_and(|id| active.contains(&id))
    });
    for o in owned {
        let id = format!("steam:{}", o.appid);
        let last = crate::library::steam::played_date(o.minutes, o.last_played);
        if let Some(g) = games.iter_mut().find(|g| g.id == id) {
            if o.license_revoked {
                g.steam_license_revoked = g.installed;
                continue;
            }
            g.steam_family_copies = o.family_copies;
            g.steam_family_pool_size = o.family_pool_size.max(o.family_copies);
            g.playtime_minutes = g.playtime_minutes.max(o.minutes);
            g.last_played = g.last_played.max(last);
            if o.achievements.is_some() { g.achievements = o.achievements.clone(); }
            continue;
        }
        if !can_offer_steam_install(o) { continue; }
        let mut g = Game::new("steam", o.appid.to_string(), o.name.clone(), Launch::Uri { uri: format!("steam://install/{}", o.appid) });
        g.installed = false;
        g.steam_app_id = Some(o.appid);
        g.steam_family_copies = o.family_copies;
        g.steam_family_pool_size = o.family_pool_size.max(o.family_copies);
        g.art = steam_cdn_art(o.appid);
        g.playtime_minutes = o.minutes;
        g.last_played = last;
        g.achievements = o.achievements.clone();
        games.push(g);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history_title(pfn: &str, product: &str) -> XboxTitle {
        XboxTitle {
            pfn: pfn.into(), name: pfn.into(), minutes: 0, last_played: 0, image: None,
            product_id: Some(product.into()), achievements: None, title_id: "1".into(),
            local_only: true, store_owned: None, store_checked: 0, store_answer_schema: 0,
            other_products: Vec::new(), pc_per_catalog: false, from_purchases: false, played_on_pc: false, store_pass: false,
        }
    }

    #[test]
    fn xbox_history_titles_join_the_library_only_when_the_store_says_bought() {
        use crate::install::Ownership;
        let mut titles = vec![history_title("Bought", "9AAA"), history_title("Pass", "9BBB"), history_title("Silent", "9CCC")];
        assert_eq!(xbox_ownership_questions(&titles, 0), vec!["9AAA", "9BBB", "9CCC"]);
        let answers = std::collections::HashMap::from([("9aaa".to_string(), Ownership::Owned), ("9BBB".to_string(), Ownership::Pass)]);
        assert_eq!(apply_xbox_ownership(&mut titles, &answers, 100), 1);
        assert_eq!((titles[0].store_owned, titles[1].store_owned, titles[2].store_owned), (Some(true), Some(false), None));
        // Answered titles aren't asked again until the answer is old; the silent one is.
        assert_eq!(xbox_ownership_questions(&titles, 50), vec!["9CCC"]);
        let mut games = Vec::new();
        merge_xbox(&mut games, &titles);
        assert_eq!(games.iter().map(|g| g.source_id.as_str()).collect::<Vec<_>>(), vec!["Bought"]);
        assert!(titles[1].store_pass && !titles[0].store_pass);
        // A Store that knows nothing of the account cannot hide a game played on a PC…
        let mut played = history_title("Played", "9DDD");
        played.played_on_pc = true;
        played.store_owned = Some(false);
        let mut listed = Vec::new();
        merge_xbox(&mut listed, &[played.clone()]);
        assert_eq!(listed.iter().map(|g| g.source_id.as_str()).collect::<Vec<_>>(), vec!["Played"]);
        // …one that knows it can: the game left Game Pass and was never bought.
        let mut listed = Vec::new();
        merge_xbox(&mut listed, &[titles[0].clone(), played]);
        assert_eq!(listed.iter().map(|g| g.source_id.as_str()).collect::<Vec<_>>(), vec!["Bought"]);
        // Asking again must not drop a game the Store stopped answering for.
        assert_eq!(apply_xbox_ownership(&mut titles, &Default::default(), 200), 0);
        assert_eq!(titles[0].store_owned, Some(true));
    }

    #[test]
    fn an_xbox_title_is_bought_when_any_of_its_pc_products_is() {
        use crate::install::Ownership;
        let mut titles = vec![history_title("Editions", "9AAA")];
        titles[0].other_products = vec!["9BBB".into()];
        assert_eq!(xbox_ownership_questions(&titles, 0), vec!["9AAA", "9BBB"]);
        let first = std::collections::HashMap::from([("9AAA".to_string(), Ownership::None)]);
        assert_eq!(apply_xbox_ownership(&mut titles, &first, 100), 0);
        assert_eq!(titles[0].store_owned, Some(false));
        let both = std::collections::HashMap::from([("9AAA".to_string(), Ownership::None), ("9BBB".to_string(), Ownership::Owned)]);
        assert_eq!(apply_xbox_ownership(&mut titles, &both, 200), 1);
        assert_eq!((titles[0].store_owned, titles[0].product_id.as_deref()), (Some(true), Some("9BBB")));
        // A lone "no" for the other edition doesn't undo it.
        assert_eq!(apply_xbox_ownership(&mut titles, &first, 300), 0);
        assert_eq!(titles[0].store_owned, Some(true));
        // "Not bought" is asked again within the day, "bought" only after a week.
        titles.push(history_title("Other", "9CCC"));
        titles[1].store_owned = Some(false);
        titles[1].store_checked = 200;
        assert_eq!(xbox_ownership_questions(&titles, 200 + XBOX_NOT_OWNED_TTL), vec!["9CCC"]);
    }

    #[test]
    fn the_store_catalog_tells_a_pc_build_from_a_console_one() {
        use serde_json::json;
        let product = |platforms: &[&str]| {
            let packages: Vec<Value> = platforms.iter().map(|name| {
                let family = if *name == "Windows.Xbox" { "" } else { "Pc.Family_x" };
                json!({"PackageFamilyName": family, "PlatformDependencies": [{"PlatformName": name}]})
            }).collect();
            json!({"ProductKind": "Game", "Properties": {"PackageFamilyName": "Console.Family_x"},
                "DisplaySkuAvailabilities": [{"Sku": {"Properties": {"Packages": packages}}}]})
        };
        let (fact, bundled) = catalog_product_facts(&product(&["Windows.Xbox", "Windows.Desktop"]), 1);
        assert!(fact.game && fact.desktop && bundled.is_empty());
        assert_eq!(fact.pfn, "Pc.Family_x");
        let (fact, _) = catalog_product_facts(&product(&["Windows.Xbox"]), 1);
        assert!(!fact.desktop && !fact.universal);
        let bundle = json!({"ProductKind": "Game", "DisplaySkuAvailabilities": [{"Sku": {"Properties": {"BundledSkus": [{"BigId": "9nblggh4v0fr"}]}}}]});
        assert_eq!(catalog_product_facts(&bundle, 1).1, vec!["9NBLGGH4V0FR"]);
    }
    #[test]
    fn steam_owned_preserves_missing_app_info_and_rejects_partial_catalogs() {
        use serde_json::json;
        assert!(parse_steam_owned(&json!({"response":{}})).is_err());
        assert!(parse_steam_owned(&json!({"response":{"game_count":2,"games":[{"appid":4}]}})).is_err());
        assert!(parse_steam_owned(&json!({"response":{"game_count":0}})).unwrap().is_empty());
        let games = parse_steam_owned(&json!({"response":{"game_count":2,"games":[{"appid":4,"name":"Fixture","playtime_forever":8},{"appid":5}]}})).unwrap();
        assert_eq!(games[0].minutes, 8);
        assert_eq!(games[1].name, "Steam App 5");
    }

    #[test]
    fn keeps_only_pc_titles() {
        use serde_json::json;
        assert!(is_pc_title(&json!({"devices":["PC","XboxSeries"]})));
        assert!(is_pc_title(&json!({"devices":["Win32"],"detail":{"availabilities":[{"Platforms":["Windows.Xbox","Windows.Desktop"]}]}})));
        assert!(!is_pc_title(&json!({"devices":["XboxOne","XboxSeries"]})));
        assert!(!is_pc_title(&json!({"devices":["PC"],"detail":{"availabilities":[{"Platforms":["Windows.Xbox"]}]}})));
        assert!(!is_pc_title(&json!({})));
    }

    #[test]
    fn lists_console_played_games_that_have_a_pc_version() {
        use serde_json::json;
        assert!(has_pc_version(&json!({"devices":["XboxSeries"],"detail":{"availabilities":[{"Platforms":["Windows.Xbox","Windows.Desktop"]}]}})));
        let alias = json!({"devices":["XboxSeries"],"detail":{"availabilities":[{"Platforms":["pC"]}]}});
        assert!(has_pc_version(&alias));
        assert!(!is_pc_title(&alias));
        assert!(!was_listed_from_history(&alias));
        assert!(is_pc_title(&json!({"devices":["pc"],"detail":{"availabilities":[{"Platforms":["PC"]}]}})));
        assert!(has_pc_version(&json!({"devices":["PC"]})));
        assert!(was_listed_from_history(&json!({"devices":["PC"]})));
        assert!(!has_pc_version(&json!({"devices":["XboxSeries"],"detail":{"availabilities":[{"Platforms":["Windows.Xbox"]}]}})));
        assert!(!has_pc_version(&json!({"devices":["XboxOne"],"detail":{"availabilities":[{"Platforms":["XboxOne","Windows.Universal"]}]}})));
        assert!(!has_pc_version(&json!({"devices":["XboxOne"]})));
    }

    #[test]
    fn xbox_history_prefers_the_windows_product_and_logs_only_allowed_values() {
        use serde_json::json;
        let title = json!({"detail":{"availabilities":[
            {"Platforms":["XboxOne"],"ProductId":"console"},
            {"ProductId":"unspecified"},
            {"Platforms":["pc"],"ProductId":"windows"}
        ]}});
        assert_eq!(xbox_pc_product_id(&title), Some("windows"));
        assert_eq!(xbox_pc_product_id(&json!({"detail":{"availabilities":[
            {"Platforms":["XboxOne"],"ProductId":"console"}
        ]}})), None);
        assert_eq!(summarize_platforms(["pc", "PC", "XboxOne", "arbitrary"].into_iter()), "PC 2, XboxOne 1, other 1");
    }

    #[test]
    fn broadened_xbox_history_enriches_installed_games_without_adding_unproved_purchases() {
        let title: XboxTitle = serde_json::from_value(serde_json::json!({
            "pfn":"Installed.Package", "name":"Fixture", "minutes":15, "lastPlayed":42, "localOnly":true
        })).unwrap();
        let mut games = Vec::new();
        merge_xbox(&mut games, std::slice::from_ref(&title));
        assert!(games.is_empty());
        let mut game = Game::new("xbox", "Installed.Package", "Fixture", Launch::Uri { uri: "test:".into() });
        game.installed = true;
        games.push(game);
        merge_xbox(&mut games, &[title]);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].playtime_minutes, 15);
    }

    #[test]
    fn asks_for_covers_over_https_at_their_size() {
        assert_eq!(cover_url("http://store-images.s-microsoft.com/image/apps.1.2"), "https://store-images.s-microsoft.com/image/apps.1.2?w=600");
        assert_eq!(cover_url("https://store-images.microsoft.com/image/apps.1.2"), "https://store-images.microsoft.com/image/apps.1.2?w=600");
        assert_eq!(cover_url("http://images-eds.xboxlive.com/image?url=abc"), "https://images-eds.xboxlive.com/image?url=abc");
    }

    #[test]
    fn steam_family_refresh_tracks_installed_copies_and_revokes_only_remote_rows() {
        let mut game = Game::new("steam", "42", "Local", Launch::Uri { uri: "steam://rungameid/42".into() });
        game.installed = true;
        game.playtime_minutes = 17;
        let mut games = vec![game];
        let mut loan = OwnedSteam { appid: 42, name: "Shared".into(), minutes: 0, last_played: 0,
            family_copies: 2, family_scope: None, ..Default::default() };
        let remote = OwnedSteam { appid: 43, family_scope: Some("current".into()), ..loan.clone() };
        merge_steam(&mut games, &[loan.clone(), remote]);
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].steam_family_copies, 2);
        assert!(!games[1].installed);
        loan.family_copies = 1;
        merge_steam(&mut games, &[loan]);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].steam_family_copies, 1);
        assert_eq!(games[0].steam_family_pool_size, 1);
        merge_steam(&mut games, &[OwnedSteam { appid: 42, license_revoked: true, ..Default::default() }]);
        assert!(games[0].steam_license_revoked);
        assert_eq!(games[0].steam_family_pool_size, 0);
        merge_steam(&mut games, &[]);
        assert_eq!(games.len(), 1);
        assert!(!games[0].steam_license_revoked);
        assert_eq!(games[0].steam_family_copies, 0);
        assert_eq!(games[0].playtime_minutes, 17);
        assert!(matches!(&games[0].launch, Launch::Uri { uri } if uri == "steam://rungameid/42"));
    }

    #[test]
    fn an_unverified_steam_loan_cannot_reappear_as_installable_after_a_local_scan() {
        let loan = OwnedSteam { appid: 42, family_copies: 2, family_scope: None, ..Default::default() };
        let purchased = OwnedSteam { appid: 43, ..Default::default() };
        let mut games = Vec::new();
        merge_steam(&mut games, &[loan.clone(), purchased.clone()]);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, "steam:43");
        let verified = OwnedSteam { family_scope: Some("current".into()), ..loan.clone() };
        merge_steam(&mut games, &[verified, purchased.clone()]);
        assert_eq!(games.len(), 2);
        merge_steam(&mut games, &[loan, purchased]);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, "steam:43");
    }

    #[test]
    fn takes_steams_dates_near_1970_as_unknown() {
        let owned = |last_played| OwnedSteam { family_copies: 0, family_scope: None, appid: 400, name: "Portal".into(), minutes: 22, last_played, ..Default::default() };
        let mut games = Vec::new();
        merge_steam(&mut games, &[owned(86400)]);
        assert_eq!(games[0].last_played, None);
        let mut games = Vec::new();
        merge_steam(&mut games, &[owned(1_700_000_000)]);
        assert_eq!(games[0].last_played, Some(1_700_000_000));
    }

    #[test]
    fn ignores_steam_initialization_date_without_playtime() {
        let mut games = Vec::new();
        let no_playtime = OwnedSteam { family_copies: 0, family_scope: None, appid: 33230, name: "Assassin's Creed II".into(), minutes: 0, last_played: 1_747_158_487, ..Default::default() };
        let played = OwnedSteam { family_copies: 0, family_scope: None, appid: 3159330, name: "Assassin's Creed Shadows".into(), minutes: 248, last_played: 1_747_158_486, ..Default::default() };
        merge_steam(&mut games, &[no_playtime, played]);
        assert_eq!(games[0].last_played, None);
        assert_eq!(games[1].last_played, Some(1_747_158_486));
    }

    #[test]
    fn parses_xbox_dates() {
        assert_eq!(parse_iso("1970-01-02T00:00:00Z"), Some(86400));
        assert_eq!(parse_iso("2026-10-28T12:34:56.1234567Z"), Some(1793190896));
    }

    #[test]
    fn xbox_pc_manifest_identifies_hexadecimal_title_and_store_product() {
        let sample = r#"<Game configVersion="1"><TitleId>6AF77944</TitleId><StoreId>9NZTKMP36L8J</StoreId></Game>"#;
        assert_eq!(gdk_xbox_identity(sample), (Some(1794603332), Some("9NZTKMP36L8J".into())));
        assert_eq!(gdk_xbox_identity("<Game><TitleId>FFFFFFFF</TitleId></Game>"), (None, None));
        assert_eq!(gdk_xbox_identity("<Game><TitleId>10000000</TitleId></Game>").0, Some(0x10000000));
        assert_eq!(gdk_xbox_identity("<Game><Nested><TitleId>1234</TitleId></Nested></Game>"), (None, None));
    }

    #[test]
    fn xbox_live_resolves_exact_product_or_package_and_prefers_pc() {
        let titles = [
            serde_json::json!({"name":"Same name","titleId":"42","devices":["XboxOne"],"detail":{"availabilities":[{"ProductId":"AAA"}]}}),
            serde_json::json!({"name":"Another name","pfn":"GameFamily_Foo","titleId":71,"devices":["Win32"],"detail":{"availabilities":[{"ProductId":"AAA"},{"ProductId":"BBB"}]}}),
        ];
        assert_eq!(live_xbox_title(&titles, "gamefamily_foo", &[]), Some(71));
        assert_eq!(live_xbox_title(&titles, "", &["aaa"]), Some(71));
        assert_eq!(live_xbox_title(&titles, "unknown", &["bbb"]), Some(71));
        assert_eq!(live_xbox_title(&titles, "Same name", &["unknown"]), None);
        assert_eq!(live_xbox_title(&titles[..1], "", &["AAA"]), Some(42));
    }

    #[test]
    fn xbox_live_distinguishes_empty_data_from_bad_reply() {
        let empty = serde_json::json!({"achievements":[],"pagingInfo":{"continuationToken":null}});
        let (list, next) = xbox_achievement_page(&empty, "1").unwrap();
        assert!(list.is_empty());
        assert_eq!(next, None);
        assert_eq!(xbox_achievement_page(&serde_json::json!({"message":"denied"}), "1").unwrap_err(), XBOX_ACHIEVEMENTS_INVALID);
        assert_eq!(xbox_achievement_page(&serde_json::json!({"achievements":[{"bad":1}]}), "1").unwrap_err(), XBOX_ACHIEVEMENTS_INVALID);
        let more = serde_json::json!({"achievements":[],"pagingInfo":{"continuationToken":"next"}});
        assert_eq!(xbox_achievement_page(&more, "1").unwrap().1, Some("next"));
    }

    #[test]
    fn xbox_keeps_only_the_titles_permanent_achievements() {
        let row = |name: &str, kind: &str, title: u64| serde_json::json!({
            "name": name, "progressState": "Achieved", "achievementType": kind, "titleAssociations": [{"id": title}],
        });
        let body = serde_json::json!({"achievements": [row("Ours", "Persistent", 42), row("Challenge", "Challenge", 42), row("Other game", "Persistent", 7)]});
        let (list, _) = xbox_achievement_page(&body, "42").unwrap();
        assert_eq!(list.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Ours"]);
        // Every row filtered out is still a valid, empty answer.
        let only_challenges = serde_json::json!({"achievements": [row("Challenge", "Challenge", 42)]});
        assert!(xbox_achievement_page(&only_challenges, "42").unwrap().0.is_empty());
    }

    #[test]
    fn xbox_reads_progress_revoked_unlocks_and_locked_text() {
        let progress = |requirements: Value, state: &str| xbox_achievement(&serde_json::json!({
            "name": "Collector", "description": "Find 50 relics.", "lockedDescription": "", "progressState": state,
            "progression": {"requirements": requirements},
        })).unwrap();
        let started = progress(serde_json::json!([{"current": "12", "target": "50"}]), "InProgress");
        assert_eq!(started.progress, Some(AchievementProgress { current: 12, target: 50 }));
        assert_eq!(started.description, "Find 50 relics.");
        assert_eq!(progress(serde_json::json!([{"current": null, "target": "50"}]), "NotStarted").progress, None);
        assert_eq!(progress(serde_json::json!([{"current": "1", "target": "1"}]), "InProgress").progress, None);
        assert_eq!(progress(serde_json::json!([{"current": "1", "target": "5"}, {"current": "2", "target": "5"}]), "InProgress").progress, None);
        assert_eq!(progress(serde_json::json!([{"current": "50", "target": "50"}]), "Achieved").progress, None);
        let revoked = xbox_achievement(&serde_json::json!({"name": "Gone", "progressState": "Achieved", "isRevoked": true})).unwrap();
        assert!(!revoked.unlocked);
    }

    #[test]
    fn xbox_title_id_comes_from_the_store_catalog() {
        let products = [serde_json::json!({"AlternateIds": [
            {"IdType": "LegacyWindowsStoreProductId", "Value": "abc"},
            {"IdType": "XboxTitleId", "Value": "1879711255"},
        ]})];
        assert_eq!(catalog_title_id(&products), checked_xbox_title(1879711255));
        assert_eq!(catalog_title_id(&[serde_json::json!({"AlternateIds": []})]), None);
    }

    #[test]
    fn reads_xbox_achievements() {
        let a = |v: Value| xbox_achievements(&v);
        let full = a(serde_json::json!({"currentAchievements": 12, "totalAchievements": 50, "currentGamerscore": 230, "totalGamerscore": 1000, "progressPercentage": 23}));
        assert_eq!(full, Some(Achievements { unlocked: 12, total: 50, percent: 23, gamerscore: Some(230), gamerscore_total: Some(1000) }));
        let no_total = a(serde_json::json!({"currentAchievements": 3, "totalAchievements": 0, "currentGamerscore": 45, "totalGamerscore": 1000}));
        assert_eq!(no_total.map(|x| (x.total, x.percent)), Some((0, 5)));
        assert_eq!(a(serde_json::json!({"currentAchievements": 0, "totalAchievements": 0, "currentGamerscore": 0, "totalGamerscore": 0})), None);
    }

    #[test]
    fn reads_steam_progress() {
        let p = steam_progress(&serde_json::json!({"appid": 730, "unlocked": 1, "total": 3, "percentage": 33.3}));
        assert_eq!(p.map(|a| (a.unlocked, a.total, a.percent)), Some((1, 3, 33)));
        assert_eq!(steam_progress(&serde_json::json!({"appid": 1, "unlocked": 0, "total": 0})), None);
    }

    #[test]
    fn reads_achievement_lists() {
        let x = xbox_achievement(&serde_json::json!({
            "name": "Emergence Begins", "description": "Unlock during Act 1.", "lockedDescription": "Hidden",
            "isSecret": true, "progressState": "Achieved",
            "progression": {"timeUnlocked": "1970-01-02T00:00:00.0000000Z"},
            "mediaAssets": [{"type": "Icon", "url": "https://img/x"}],
            "rewards": [{"type": "Gamerscore", "value": "15"}], "rarity": null
        }))
        .unwrap();
        assert_eq!((x.unlocked, x.unlocked_at, x.gamerscore, x.secret, x.icon.as_deref()), (true, Some(86400), Some(15), false, Some("https://img/x")));
        let locked = xbox_achievement(&serde_json::json!({
            "name": "Later", "lockedDescription": "Keep going", "isSecret": true, "progressState": "NotStarted",
            "progression": {"timeUnlocked": "0001-01-01T00:00:00.0000000Z"}
        }))
        .unwrap();
        assert_eq!((locked.unlocked, locked.unlocked_at, locked.secret, locked.description.as_str()), (false, None, true, "Keep going"));

        let s = serde_json::json!({"localized_name": "Timber!!", "localized_desc": "Chop", "icon": "a.jpg", "icon_gray": "b.jpg", "hidden": false, "player_percent_unlocked": "87.0"});
        let got = steam_achievement(105600, &s, &["a.jpg"]).unwrap();
        assert!(got.unlocked && got.icon.unwrap().ends_with("/105600/a.jpg"));
        let not = steam_achievement(105600, &s, &[]).unwrap();
        assert!(!not.unlocked && not.icon.unwrap().ends_with("/b.jpg") && not.rarity == Some(87.0));
    }

    #[test]
    fn reads_web_api_token() {
        let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"sub":"76561198000000000","exp":2000000000}"#);
        assert_eq!(parse_token(&format!("h.{claims}.s")), Some((76561198000000000, 2000000000)));
    }

}
