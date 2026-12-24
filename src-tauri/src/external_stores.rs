use std::{collections::{HashMap, HashSet}, io::Read, sync::{Mutex, OnceLock}, time::{Duration, Instant}};

use futures::{stream, StreamExt};
use reqwest::{Client, RequestBuilder, Url};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, State};
use crate::connected_catalogs::Catalog;

use crate::{failure::{Code, Failure}, model::{Achievement, Game, Launch}, store::{secret, AppState, Sources}};

#[path = "gog_galaxy.rs"]
mod galaxy;
#[path = "epic_achievements.rs"]
mod epic;

const EPIC_LAUNCHER_CLIENT: &str = "34a02cf8f4414e29b15921876da36f9a";
const EPIC_LAUNCHER_SECRET: &str = "daafbccc737745039dffe53d94fc76cf";
// GOG Galaxy's public client (the one Heroic's gogdl and Playnite sign in with).
const GOG_GALAXY_CLIENT: &str = "46899977096215655";
const GOG_GALAXY_SECRET: &str = "9d85c43b1482497dbbce61f6e4aa173a433796eeae2ca8c5f6129f2dc4de46d9";
const EPIC_TOKEN: &str = "https://account-public-service-prod03.ol.epicgames.com/account/api/oauth/token";
const EPIC_ASSETS: &str = "https://launcher-public-service-prod06.ol.epicgames.com/launcher/api/public/assets/Windows";
const EPIC_ACHIEVEMENT_ERROR: &str = epic::UNAVAILABLE;
const EPIC_LINK_REQUIRED: &str = "Link your Epic account to view achievements";
const EPIC_CATALOG_REQUIRED: &str = "Epic has no matching achievement catalog entry for this game";
const MAX_ACHIEVEMENTS: usize = 2000;

const GOG_TOKEN: &str = "https://auth.gog.com/token";
const GOG_CALLBACK: &str = "https://embed.gog.com/on_login_success?origin=client";
const GOG_ACHIEVEMENT_ERROR: &str = "GOG achievements are temporarily unavailable";
const GOG_LINK_REQUIRED: &str = "Link your GOG account to view achievements";
const EPIC_LINK: Failure = Failure::fixed(Code::EpicLinkRequired, EPIC_LINK_REQUIRED);
const EPIC_CATALOG: Failure = Failure::fixed(Code::EpicCatalogMissing, EPIC_CATALOG_REQUIRED);
const EPIC_ACHIEVEMENTS_UNAVAILABLE: Failure = Failure::fixed(Code::EpicAchievementsUnavailable, EPIC_ACHIEVEMENT_ERROR);
const EPIC_REFRESH_FAILED: Failure = Failure::fixed(Code::EpicRefreshFailed, "Could not refresh the Epic account");
const EPIC_SAVE_FAILED: Failure = Failure::fixed(Code::EpicSaveFailed, "Could not save the Epic account");
const GOG_LINK: Failure = Failure::fixed(Code::GogLinkRequired, "Link your GOG account");
const REQUEST_LIMIT: usize = 12 * 1024 * 1024;

static FLOWS: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
static MUTATIONS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static LIBRARY_REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static EPIC_SESSION: Mutex<Option<EpicSession>> = Mutex::new(None);
static GOG_SESSION: Mutex<Option<GogSession>> = Mutex::new(None);
static GOG_ACHIEVEMENT_APPS: OnceLock<Mutex<HashMap<String, Timed<Option<GogTitleApp>>>>> = OnceLock::new();
static GOG_ACHIEVEMENT_SESSIONS: OnceLock<Mutex<HashMap<String, Timed<GogAchievementSession>>>> = OnceLock::new();

type Timed<T> = (Instant, T);

#[derive(Clone)]
struct GogTitleApp {
    client: String,
    secret: String,
}

#[derive(Clone)]
struct GogAchievementSession {
    sealed_refresh: String,
    access: String,
    user: String,
}

struct GogSession {
    sealed_refresh: String,
    access: String,
    user: Option<String>,
    expires: Instant,
}

#[derive(Clone)]
pub(crate) struct EpicSession {
    sealed_refresh: String,
    pub(crate) access: String,
    pub(crate) account_id: String,
    display_name: String,
    expires: Instant,
}

fn flow() -> &'static Mutex<HashMap<String, Instant>> {
    FLOWS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn config(provider: &str) -> Option<(&'static str, &'static str)> {
    match provider {
        // Builds without their own Epic application use the public client Epic's launcher
        // signs in with: the same account, library, downloads and launch tokens.
        "epic" => option_env!("ASTER_EPIC_OAUTH_CLIENT").zip(option_env!("ASTER_EPIC_OAUTH_SECRET"))
            .or(Some((EPIC_LAUNCHER_CLIENT, EPIC_LAUNCHER_SECRET))),
        // Likewise GOG falls back to GOG Galaxy's public client: library, achievements and downloads.
        "gog" => option_env!("ASTER_GOG_OAUTH_CLIENT").zip(option_env!("ASTER_GOG_OAUTH_SECRET"))
            .or(Some((GOG_GALAXY_CLIENT, GOG_GALAXY_SECRET))),
        _ => None,
    }
}

pub(crate) fn client() -> Result<&'static Client, String> {
    static HTTP: OnceLock<Result<Client, reqwest::Error>> = OnceLock::new();
    HTTP.get_or_init(|| Client::builder().https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10)).user_agent("Aster/0.1").build())
        .as_ref().map_err(|_| "Store status unavailable".into())
}

pub(crate) async fn json(request: RequestBuilder) -> Result<Value, String> {
    let mut response = request.send().await.map_err(|_| "Store status unavailable")?;
    if !response.status().is_success() { return Err("Store status unavailable".into()); }
    let data = response_bytes(&mut response, REQUEST_LIMIT).await?;
    serde_json::from_slice(&data).map_err(|_| "Store status unavailable".into())
}

pub(crate) async fn response_bytes(response: &mut reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "Store status unavailable")? {
        if data.len().saturating_add(chunk.len()) > limit { return Err("Store status unavailable".into()); }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    galaxy_available: bool,
    galaxy_linked: bool,
    available: bool,
    connected: bool,
    games: usize,
    /// Ubisoft only: the account signed in to Aster for its own installs, by its display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    install_account: Option<String>,
}

fn status(state: &AppState, provider: &str) -> Status {
    let cache = state.cache.lock().unwrap();
    let user = state.user.lock().unwrap();
    let galaxy_linked = provider == "gog" && user.accounts.gog_galaxy_account.is_some();
    let connected = if provider == "ea" { user.accounts.linked_catalogs.contains(crate::ea_library::LINKED) } else {
        user.accounts.linked_catalogs.contains(provider) || (provider == "amazon" && user.accounts.amazon_linked)
            || galaxy_linked || user.accounts.external_store_sessions.get(provider)
                .and_then(|value| secret::open_sealed(value)).is_some()
    };
    Status {
        galaxy_available: provider == "gog" && galaxy::database_path().is_some_and(|path| path.is_file()),
        galaxy_linked,
        available: matches!(provider, "amazon" | "epic" | "itch" | "ea" | "ubisoft" | "battlenet" | "gog") || config(provider).is_some(),
        connected,
        games: cache.owned_external.get(provider).filter(|_| connected).map_or(0, Vec::len),
        install_account: (provider == "ubisoft").then(|| {
            serde_json::from_str::<Value>(&user.accounts.ubisoft_session).ok()
                .map(|session| session["nameOnPlatform"].as_str().unwrap_or_default().to_owned())
        }).flatten(),    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    url: String,
    requires_code: bool,
}

#[tauri::command]
pub fn external_store_status(state: State<'_, AppState>, provider: String) -> Status {
    status(&state, &provider)
}

async fn link_catalog(app: &AppHandle, state: &AppState, catalog: Catalog) -> Result<Status, String> {
    if !catalog.sync(app, state, true).await? { return Err("Account linking unavailable".into()); }
    Ok(status(state, catalog.provider()))
}

#[tauri::command]
pub async fn link_store_catalog(app: AppHandle, state: State<'_, AppState>, provider: String, from_playnite: Option<bool>) -> Result<Status, String> {
    // GOG signs in with its own account (OAuth); the web-page catalog is kept only for libraries linked before.
    if provider == "gog" { return link_gog_account(&app, &state).await; }
    let catalog = match provider.as_str() { "ea" => Catalog::Ea, "ubisoft" => Catalog::Ubisoft, "itch" => Catalog::Itch, "battlenet" => Catalog::BattleNet, _ => return Err("Account linking unavailable".into()) };
    if from_playnite == Some(true) {
        if provider != "ubisoft" || !catalog.sync_with_method(&app,&state,true,true).await? { return Err("Account linking unavailable".into()); }
        return Ok(status(&state,&provider));
    }
    link_catalog(&app, &state, catalog).await
}

#[tauri::command]
pub async fn link_amazon_library(app: AppHandle, state: State<'_, AppState>) -> Result<Status, String> {
    link_catalog(&app, &state, Catalog::Amazon).await
}

#[tauri::command]
pub async fn link_epic_library(app: AppHandle, state: State<'_, AppState>) -> Result<Status, String> {
    static LOGIN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _login = LOGIN.try_lock().map_err(|_| "Epic sign-in already open")?;
    let current = status(&state, "epic");
    if current.connected { return Ok(current); }
    let (id, private) = config("epic").ok_or("Account linking unavailable")?;
    let input = crate::epic_signin::configured_authorization(&app, id).await?;
    let _guard = MUTATIONS.lock().await;
    store_authorized(&state, "epic".into(), input, id, private).await
}

#[tauri::command]
pub async fn link_gog_galaxy(state: State<'_, AppState>) -> Result<Status, String> {
    let _guard = MUTATIONS.lock().await;
    let (account, games) = galaxy::read().await?;
    {
        let mut cache = state.cache.lock().unwrap();
        let mut user = state.user.lock().unwrap();
        if user.accounts.linked_catalogs.contains("gog") || user.accounts.external_store_sessions.contains_key("gog") ||
            user.accounts.gog_galaxy_account.as_ref().is_some_and(|linked| linked != &account) {
            return Err("Account linking unavailable".into());
        }
        let previous = user.accounts.gog_galaxy_account.replace(account);
        if let Err(error) = state.save_user_checked(&user) {
            user.accounts.gog_galaxy_account = previous;
            return Err(error);
        }
        cache.owned_external.insert("gog".into(), games);
        state.save_cache(&cache);
    }
    Ok(status(&state, "gog"))
}

async fn link_gog_account(app: &AppHandle, state: &AppState) -> Result<Status, String> {
    use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
    static LOGIN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _login = LOGIN.try_lock().map_err(|_| "Sign-in already in progress")?;
    let current = status(state, "gog");
    // A library read from GOG Galaxy on this PC can be upgraded to a signed-in account (Aster's own
    // installs); any other connection stays as it is.
    if current.connected && !current.galaxy_linked { return Ok(current); }
    let (id, private) = config("gog").ok_or("Account linking unavailable")?;
    let mut login = Url::parse("https://auth.gog.com/auth").unwrap();
    login.query_pairs_mut().append_pair("client_id", id).append_pair("redirect_uri", GOG_CALLBACK)
        .append_pair("response_type", "code").append_pair("layout", "client2");
    let label = "gog-authorization";
    let (send, mut receive) = tokio::sync::mpsc::channel(1);
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::External(login))
        .incognito(true).title("GOG · Aster").data_directory(crate::paths::get().main_webview().to_path_buf())
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .on_navigation(move |url| {
            if !crate::store_web_catalog::Store::Gog.allows(url, true) { return false; }
            if url.host_str() == Some("embed.gog.com") && url.path() == "/on_login_success" {
                let result = code(url.as_str(), "gog").ok_or("Sign-in was closed before it finished");
                let _ = send.try_send(result);
                return false;
            }
            true
        });
    let window = crate::login_window::configure(app, builder).build().map_err(|_| "Account linking unavailable")?;
    crate::login_window::track(&window);
    let result = tokio::time::timeout(Duration::from_secs(600), async {
        loop {
            match tokio::time::timeout(Duration::from_millis(250), receive.recv()).await {
                Ok(Some(result)) => return result,
                Ok(None) => return Err("Sign-in was closed before it finished"),
                Err(_) if app.get_webview_window(label).is_none() => return Err("Sign-in was closed before it finished"),
                Err(_) => {}
            }
        }
    }).await.unwrap_or(Err("Sign-in was closed before it finished"));
    let _ = window.close();
    let input = result?;
    let _guard = MUTATIONS.lock().await;
    store_authorized(state, "gog".into(), input, id, private).await
}

/// Signs a Ubisoft account in to Aster for its own installs (ubisoft_direct/): the player types
/// on Ubisoft's own page, Aster keeps only the session it hands back. When no Ubisoft library is
/// linked yet, the account's games become the library, read while Ubisoft Connect is closed.
#[tauri::command]
pub async fn link_ubisoft_account(app: AppHandle, state: State<'_, AppState>) -> Result<Status, String> {
    static LOGIN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _login = LOGIN.try_lock().map_err(|_| "Sign-in already in progress")?;
    crate::ubisoft_direct::init(&app);
    if !crate::ubisoft_direct::signed_in(&state) {
        crate::ubisoft_direct::sign_in(&app).await?;
    }
    let linked = Catalog::Ubisoft.linked(&state.user.lock().unwrap().accounts);
    // The player has just asked for this: a Connect idle in the tray is closed so that the library can be read.
    if !linked { let _ = tauri::async_runtime::spawn_blocking(crate::ubisoft_direct::close_idle_client).await; }
    if !linked && !crate::ubisoft_direct::client_running() {
        // A library that can't be read now comes with the next sign-in or a linked catalog.
        if let Ok(games) = ubisoft_owned_games().await {
            let _guard = MUTATIONS.lock().await;
            let mut cache = state.cache.lock().unwrap();
            cache.owned_external.insert("ubisoft".into(), games);
            state.save_cache(&cache);
        }
    }
    Ok(status(&state, "ubisoft"))
}

async fn ubisoft_owned_games() -> Result<Vec<Game>, String> {
    let (mut demux, _) = crate::ubisoft_direct::connect_demux().await?;
    let owned = demux.owned_games().await?;
    Ok(ubisoft_account_games(&owned))
}

/// The library an account's rows make, with the count of each stage in the log.
fn ubisoft_account_games(owned: &[crate::ubisoft_direct::codec::OwnedGame]) -> Vec<Game> {
    let (rows, count) = crate::ubisoft_direct::owned_library_counted(owned);
    crate::log::info(&format!(
        "ubisoft account library: {} rows from Ubisoft, {} games kept ({} of them started by Ubisoft Connect only); dropped: {} not owned, {} add-ons, {} without a way to start, {} other store's copies, {} without a name, {} editions of a game already listed",
        count.rows, count.games, count.client_only, count.not_owned, count.addons, count.no_start, count.other_store, count.unnamed, count.repeated));
    rows.into_iter().map(|(id, name)| {
        let launch = Launch::Uri { uri: format!("uplay://launch/{id}/0") };
        let mut game = Game::new("ubisoft", id, name, launch);
        game.installed = false;
        game
    }).collect()
}

/// Keeps the account's library current whenever Aster has just read the account's games for an
/// install or an update check: the list is otherwise read only at sign-in. A library linked from
/// Ubisoft Connect or Playnite is left alone.
pub(crate) fn refresh_ubisoft_account_library(app: &AppHandle, owned: &[crate::ubisoft_direct::codec::OwnedGame]) {
    use tauri::{Emitter, Manager};
    let state = app.state::<AppState>();
    if Catalog::Ubisoft.linked(&state.user.lock().unwrap().accounts) { return; }
    let ids = |games: &[Game]| games.iter().map(|game| game.id.clone()).collect::<HashSet<_>>();
    let before = state.cache.lock().unwrap().owned_external.get("ubisoft").map(|games| ids(games));
    // Nothing to compare or log when the list is the one already shown.
    let (rows, _) = crate::ubisoft_direct::owned_library_counted(owned);
    let now: HashSet<String> = rows.iter().map(|(id, _)| format!("ubisoft:{id}")).collect();
    if before.as_ref() == Some(&now) { return; }
    let games = ubisoft_account_games(owned);
    {
        let mut cache = state.cache.lock().unwrap();
        // Signed out, or a library linked, while the account's games were being read.
        let user = state.user.lock().unwrap();
        if user.accounts.ubisoft_session.is_empty() || Catalog::Ubisoft.linked(&user.accounts) { return; }
        drop(user);
        crate::log::info(&format!("ubisoft account library: {} games before, {} now", before.map_or(0, |ids| ids.len()), games.len()));
        cache.owned_external.insert("ubisoft".into(), games);
        state.save_cache(&cache);
    }
    let _ = app.emit("linked-library-refreshed", ());
}

/// Signs the Ubisoft account out of Aster. Games Aster installed stay and keep starting; new
/// installs and updates go back to Ubisoft Connect until the next sign-in.
#[tauri::command]
pub async fn ubisoft_sign_out(state: State<'_, AppState>) -> Result<Status, String> {
    let _guard = MUTATIONS.lock().await;
    crate::ubisoft_direct::sign_out(&state)?;
    if !Catalog::Ubisoft.linked(&state.user.lock().unwrap().accounts) {
        let mut cache = state.cache.lock().unwrap();
        if cache.owned_external.remove("ubisoft").is_some() { state.save_cache(&cache); }
    }
    crate::log::info("ubisoft account signed out");
    Ok(status(&state, "ubisoft"))
}

#[tauri::command]
pub fn external_store_begin(provider: String) -> Result<Link, String> {
    let (id, _) = config(&provider).ok_or("Account linking unavailable")?;
    let url = if provider == "epic" {
        let mut callback = Url::parse("https://www.epicgames.com/id/api/redirect").unwrap();
        callback.query_pairs_mut().append_pair("clientId", id).append_pair("responseType", "code");
        let mut login = Url::parse("https://www.epicgames.com/id/login").unwrap();
        login.query_pairs_mut().append_pair("redirectUrl", callback.as_str());
        login
    } else {
        let mut login = Url::parse("https://auth.gog.com/auth").unwrap();
        login.query_pairs_mut().append_pair("client_id", id).append_pair("redirect_uri", GOG_CALLBACK)
            .append_pair("response_type", "code").append_pair("layout", "client2");
        login
    };
    flow().lock().unwrap().insert(provider, Instant::now() + Duration::from_secs(300));
    Ok(Link { url: url.into(), requires_code: true })
}

fn code(raw: &str, provider: &str) -> Option<String> {
    let raw = raw.trim();
    let value = if raw.starts_with('{') && provider == "epic" {
        serde_json::from_str::<Value>(raw).ok()?.get("authorizationCode")?.as_str()?.to_owned()
    } else if raw.starts_with("https://") {
        let url = Url::parse(raw).ok()?;
        let expected = if provider == "epic" { ("www.epicgames.com", "/id/api/redirect") } else { ("embed.gog.com", "/on_login_success") };
        if url.host_str()? != expected.0 || url.path() != expected.1 || !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        if provider == "gog" && (url.port().is_some() || url.fragment().is_some() || raw.chars().any(char::is_control)) {
            return None;
        }
        let mut codes = url.query_pairs().filter(|(name, _)| name == "code");
        let value = codes.next()?.1.into_owned();
        if provider == "gog" && codes.next().is_some() { return None; }
        value
    } else {
        raw.to_owned()
    };
    (!value.is_empty() && value.len() <= 4096 &&
        value.bytes().all(|ch| ch.is_ascii_alphanumeric() || b"._~-".contains(&ch))).then_some(value)
}

pub(crate) fn entry(provider: &str, id: String, title: &str, cover: Option<&str>) -> Option<Game> {
    let title = title.trim();
    if id.is_empty() || id.len() > 160 || !id.bytes().all(|ch| ch.is_ascii_alphanumeric() || (b"-_".contains(&ch) || (provider == "amazon" && ch == b'.') || (provider == "ea" && (ch == b':' || ch == b'.'))))
        || title.is_empty() || title.chars().count() > 220 || title.chars().any(char::is_control) {
        return None;
    }
    let url = match provider {
        "epic" => "https://store.epicgames.com/download",
        "amazon" => "https://luna.amazon.com/claims",
        "battlenet" => "https://account.battle.net/games",
        "ea" => "https://www.ea.com/ea-app",
        "ubisoft" => "https://ubisoftconnect.com/",
        "itch" => "https://itch.io/my-collections",
        _ => "https://www.gog.com/account",
    };
    let mut game = Game::new(provider, id, title, Launch::Uri { uri: url.into() });
    game.installed = false;
    if let Some(image) = cover.and_then(|value| {
        let url = Url::parse(value).ok().or_else(|| value.starts_with("//").then(|| Url::parse(&format!("https:{value}")).ok()).flatten())?;
        (url.scheme() == "https" && url.username().is_empty() && url.password().is_none()).then_some(url)
    }) {
        game.art.cover.push(image.into());
    }
    Some(game)
}

/// GOG's account list names an image by its hash alone (`//images-2.gog-statics.com/<hash>`), which
/// answers 404; the same hash with an extension is the original image (Andrea, 10 Dec, E61).
fn gog_image(value: &str) -> String {
    let name = value.rsplit('/').next().unwrap_or_default();
    if value.contains("gog-statics.com/") && !name.is_empty() && !name.contains('.') { format!("{value}.jpg") } else { value.to_owned() }
}

async fn gog_library(http: &Client, token: &str) -> Result<Vec<Game>, String> {
    let mut games = Vec::new();
    let mut seen = HashSet::new();
    let mut last = 1;
    for page in 1..=250 {
        let response = json(http.get("https://embed.gog.com/account/getFilteredProducts")
            .bearer_auth(token).query(&[("mediaType", 1), ("page", page)])).await?;
        if page == 1 {
            last = response.get("totalPages").and_then(Value::as_u64).filter(|pages| *pages <= 250)
                .ok_or("Store status unavailable")? as u32;
        }
        let products = response.get("products").and_then(Value::as_array).ok_or("Store status unavailable")?;
        for product in products {
            if product.pointer("/worksOn/Windows").and_then(Value::as_bool) == Some(false) { continue; }
            let Some(id) = product.get("id").and_then(Value::as_u64) else { continue };
            let Some(title) = product.get("title").and_then(Value::as_str) else { continue };
            if seen.insert(id) {
                let image = product.get("image").and_then(Value::as_str).map(gog_image);
                games.extend(entry("gog", id.to_string(), title, image.as_deref()));
            }
        }
        if page >= last { break; }
    }
    Ok(games)
}

async fn epic_library(http: &Client, token: &str) -> Result<(Vec<Game>, bool), String> {
    let assets = json(http.get(EPIC_ASSETS).bearer_auth(token).query(&[("label", "Live")])).await?;
    let assets = assets.as_array().filter(|items| items.len() <= 4000).ok_or("Store status unavailable")?;
    let entries: Vec<_> = assets.iter().filter_map(|item| Some((
        item.get("appName")?.as_str()?.to_owned(),
        item.get("namespace")?.as_str()?.to_owned(),
        item.get("catalogItemId")?.as_str()?.to_owned(),
    // Unreal Engine assets live in the namespace «ue»: never games (Legendary skips them the same way).
    ))).filter(|(_, namespace, _)| namespace != "ue")
        .filter(|(_, namespace, id)| [namespace, id].iter().all(|part| !part.is_empty() && part.len() < 100 &&
        part.bytes().all(|ch| ch.is_ascii_alphanumeric() || ch == b'-' || ch == b'_'))).collect();
    let (games, complete) = stream::iter(entries.into_iter().map(|(app, namespace, item)| async move {
        let url = format!("https://catalog-public-service-prod06.ol.epicgames.com/catalog/api/shared/namespace/{namespace}/bulk/items");
        // One answer lost among hundreds must not throw the whole refresh away: asked once more.
        let ask = || json(http.get(url.as_str()).bearer_auth(token)
            .query(&[("id", item.as_str()), ("includeDLCDetails", "false"), ("includeMainGameDetails", "false")]));
        let value = match ask().await { Ok(value) => value, Err(_) => ask().await? };
        let Some(data) = value.get(&item) else { return Ok(None) };
        if data.get("mainGameItem").is_some_and(|item| !item.is_null()) { return Ok(None); }
        let Some(title) = data.get("title").and_then(Value::as_str) else { return Ok(None) };
        let cover = data.get("keyImages").and_then(Value::as_array).and_then(|images| images.iter()
            .find(|image| matches!(image.get("type").and_then(Value::as_str), Some("DieselGameBoxTall" | "OfferImageTall")))
            .and_then(|image| image.get("url")).and_then(Value::as_str));
        Ok::<_, String>(entry("epic", app, title, cover))
    })).buffered(12).fold((Vec::new(), true), |(mut games, complete), result| async move {
        match result {
            Ok(game) => {
                games.extend(game);
                (games, complete)
            }
            Err(_) => (games, false),
        }
    }).await;
    if !assets.is_empty() && games.is_empty() { return Err("Store status unavailable".into()); }
    Ok((games, complete))
}

#[tauri::command]
pub async fn external_store_finish(state: State<'_, AppState>, provider: String, code: String) -> Result<Status, String> {
    let (id, private) = config(&provider).ok_or("Account linking unavailable")?;
    let invalid = if provider == "gog" { "Paste the full address copied after signing in to GOG." } else { "Enter the code from the sign-in page." };
    let input = self::code(&code, &provider).ok_or(invalid)?;
    let _guard = MUTATIONS.lock().await;
    let deadline = flow().lock().unwrap().remove(&provider).ok_or("Request a new code")?;
    if Instant::now() >= deadline { return Err("Request a new code".into()); }
    store_authorized(&state, provider, input, id, private).await
}

async fn store_authorized(state: &AppState, provider: String, input: String, id: &str, private: &str) -> Result<Status, String> {
    let http = client()?;
    let token = if provider == "epic" {
        json(http.post(EPIC_TOKEN).basic_auth(id, Some(private)).form(&[
            ("grant_type", "authorization_code"), ("code", &input), ("token_type", "eg1")
        ])).await?
    } else {
        json(http.get(GOG_TOKEN).query(&[
            ("client_id", id), ("client_secret", private), ("grant_type", "authorization_code"),
            ("redirect_uri", GOG_CALLBACK), ("code", &input)
        ])).await?
    };
    let access = token.get("access_token").and_then(Value::as_str).ok_or("Store status unavailable")?;
    let refresh = token.get("refresh_token").and_then(Value::as_str).filter(|value| !value.is_empty()).ok_or("Store status unavailable")?;
    let games = if provider == "epic" { epic_library(http, access).await?.0 } else { gog_library(http, access).await? };
    let sealed = secret::seal(refresh).ok_or("Store status unavailable")?;
    {
        let mut cache = state.cache.lock().unwrap();
        let mut user = state.user.lock().unwrap();
        if user.accounts.linked_catalogs.contains(&provider) { return Err("Account linking unavailable".into()); }
        // Signing in replaces a GOG Galaxy library link: the account's own library takes its place.
        let galaxy = if provider == "gog" { user.accounts.gog_galaxy_account.take() } else { None };
        let old = user.accounts.external_store_sessions.insert(provider.clone(), sealed);
        let old_link = user.accounts.external_store_links.remove(&provider);
        if let Some(link) = crate::playtime_sync::random_id() {
            user.accounts.external_store_links.insert(provider.clone(), link);
        }
        if let Err(error) = state.save_user_checked(&user) {
            user.accounts.external_store_sessions.remove(&provider);
            user.accounts.external_store_links.remove(&provider);
            if let Some(link) = old_link { user.accounts.external_store_links.insert(provider.clone(), link); }
            if provider == "gog" { user.accounts.gog_galaxy_account = galaxy; }
            if let Some(previous) = old { user.accounts.external_store_sessions.insert(provider, previous); }
            return Err(error);
        }
        if provider == "epic" {
            EPIC_SESSION.lock().unwrap().take();
            epic::forget();
        }
        cache.owned_external.insert(provider.clone(), games);
        state.save_cache(&cache);
    }
    Ok(status(&state, &provider))
}

#[tauri::command]
pub async fn external_store_disconnect(app: AppHandle, state: State<'_, AppState>, provider: String) -> Result<(), String> {
    if let Some(catalog) = Catalog::connected(&state, &provider) { return catalog.disconnect(&app, &state).await; }
    let _guard = MUTATIONS.lock().await;
    flow().lock().unwrap().remove(&provider);
    {
        let mut cache = state.cache.lock().unwrap();
        let mut user = state.user.lock().unwrap();
        let galaxy = if provider == "gog" { user.accounts.gog_galaxy_account.take() } else { None };
        let old = user.accounts.external_store_sessions.remove(&provider);
        let old_link = user.accounts.external_store_links.remove(&provider);
        if let Err(error) = state.save_user_checked(&user) {
            if let Some(link) = old_link { user.accounts.external_store_links.insert(provider.clone(), link); }
            if provider == "gog" { user.accounts.gog_galaxy_account = galaxy; }
            if let Some(previous) = old { user.accounts.external_store_sessions.insert(provider, previous); }
            return Err(error);
        }
        if provider == "epic" {
            EPIC_SESSION.lock().unwrap().take();
            epic::forget();
        }
        if provider == "gog" { gog_forget_access(); }
        cache.owned_external.remove(&provider);
        state.save_cache(&cache);
    }
    // The store page used for achievements keeps no sign-in, only the site's own cookies.
    if provider == "epic" { let _ = crate::store_web_catalog::clear_profile(&app, epic::PROFILE).await; }
    Ok(())
}

fn safe_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 160
        && value.bytes().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
}

fn token(value: &Value, field: &str) -> Option<String> {
    value.get(field)?.as_str().filter(|value| !value.is_empty() && value.len() <= 8192
        && value.bytes().all(|byte| byte.is_ascii_graphic())).map(str::to_owned)
}

async fn epic_session(state: &AppState, http: &Client) -> Result<EpicSession, Failure> {
    refresh_epic_session(state, http, None).await
}

fn epic_refresh_revoked(body: &Value) -> bool {
    body.get("error").and_then(Value::as_str) == Some("invalid_grant")
        || body.get("errorCode").and_then(Value::as_str)
            .is_some_and(|code| code.ends_with(".invalid_refresh_token"))
}

async fn refresh_epic_session(state: &AppState, http: &Client, rejected: Option<&EpicSession>) -> Result<EpicSession, Failure> {
    let _guard = MUTATIONS.lock().await;
    let sealed_refresh = state.user.lock().unwrap().accounts.external_store_sessions.get("epic")
        .cloned().ok_or(EPIC_LINK)?;
    let (client_id, private) = config("epic").ok_or("Account linking unavailable")?;
    {
        let mut cache = EPIC_SESSION.lock().unwrap();
        if let Some(existing) = cache.as_ref()
            .filter(|saved| saved.sealed_refresh == sealed_refresh && saved.expires > Instant::now()) {
            if rejected.is_none_or(|old| old.account_id == existing.account_id && old.access != existing.access) {
                return Ok(existing.clone());
            }
        }
        if rejected.is_some_and(|old| old.sealed_refresh != sealed_refresh) {
            return Err(EPIC_LINK);
        }
        if rejected.is_some() { cache.take(); }
    }
    let refresh = secret::open_sealed(&sealed_refresh).ok_or(EPIC_LINK)?;
    let mut reply = http.post(EPIC_TOKEN).basic_auth(client_id, Some(private))
        .form(&[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("token_type", "eg1")])
        .send().await.map_err(|_| EPIC_REFRESH_FAILED)?;
    let status = reply.status();
    if !status.is_success() {
        crate::failure::warn(Code::EpicRefreshFailed, &format!("[epic session] Account refresh returned HTTP {}", status.as_u16()));
        if matches!(status.as_u16(), 400 | 401 | 403)
            && response_bytes(&mut reply, 8192).await.ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()).as_ref().is_some_and(epic_refresh_revoked)
        {
            return Err(EPIC_LINK);
        }
        return Err(EPIC_REFRESH_FAILED.with_http(status.as_u16()));
    }
    let data = response_bytes(&mut reply, REQUEST_LIMIT).await.map_err(|_| EPIC_REFRESH_FAILED)?;
    let response: Value = serde_json::from_slice(&data).map_err(|_| EPIC_REFRESH_FAILED)?;
    let access = token(&response, "access_token").ok_or(EPIC_ACHIEVEMENTS_UNAVAILABLE)?;
    let account_id = response.get("account_id").and_then(Value::as_str).filter(|id| safe_id(id))
        .ok_or(EPIC_ACHIEVEMENTS_UNAVAILABLE)?.to_owned();

    let sealed_refresh = save_rotated_refresh(state, "epic", sealed_refresh, &refresh, &response)
        .map_err(|_| EPIC_SAVE_FAILED)?;
    let validity = response.get("expires_in").and_then(Value::as_u64).unwrap_or(60);
    let display_name = response.get("displayName").and_then(Value::as_str).unwrap_or_default().to_owned();
    let session = EpicSession { access, account_id, display_name, sealed_refresh, expires: Instant::now() + Duration::from_secs(validity.saturating_sub(30).min(1800)) };
    *EPIC_SESSION.lock().unwrap() = Some(session.clone());
    Ok(session)
}

/// The signed-in Epic account for game downloads and launches: access token, account id
/// and display name, refreshed with the session stored at sign-in.
pub(crate) async fn epic_account(state: &AppState) -> Result<(String, String, String), Failure> {
    let session = epic_session(state, client()?).await.map_err(|error|
        if error.is(Code::EpicLinkRequired) { Failure::fixed(Code::EpicLinkRequired, "Sign in to Epic Games in Settings to install and play this game") } else { error })?;
    Ok((session.access, session.account_id, session.display_name))
}

pub(crate) async fn epic_playtime_account(state: &AppState, rejected: Option<&EpicSession>) -> Result<EpicSession, String> {
    refresh_epic_session(state, client()?, rejected).await.map_err(String::from)
}

/// The account id and display name of this run's Epic session, without any request: for a
/// launch while Epic cannot be reached. None when no session was made or the account changed.
pub(crate) fn epic_known_account(state: &AppState) -> Option<(String, String)> {
    let sealed = state.user.lock().unwrap().accounts.external_store_sessions.get("epic").cloned()?;
    EPIC_SESSION.lock().unwrap().as_ref().filter(|saved| saved.sealed_refresh == sealed)
        .map(|saved| (saved.account_id.clone(), saved.display_name.clone()))
}

pub(crate) fn epic_signed_in(state: &AppState) -> bool {
    state.user.lock().unwrap().accounts.external_store_sessions.contains_key("epic")
}

fn user_has_refresh(user: &crate::store::UserData, provider: &str, sealed: &str) -> bool {
    user.accounts.external_store_sessions.get(provider).is_some_and(|value| value == sealed)
}

fn save_rotated_refresh(
    state: &AppState, provider: &str, sealed: String, refresh: &str, response: &Value,
) -> Result<String, String> {
    let Some(rotated) = token(response, "refresh_token").filter(|value| value != refresh) else {
        return Ok(sealed);
    };
    let next = secret::seal(&rotated).ok_or("Store status unavailable")?;
    let mut user = state.user.lock().unwrap();
    if !user_has_refresh(&user, provider, &sealed) { return Err("Store status unavailable".into()); }
    user.accounts.external_store_sessions.insert(provider.into(), next.clone());
    if let Err(error) = state.save_user_checked(&user) {
        user.accounts.external_store_sessions.insert(provider.into(), sealed);
        return Err(error);
    }
    Ok(next)
}

fn gog_user_id(response: &Value) -> Option<String> {
    response.get("user_id").and_then(|id| id.as_u64().map(|number| number.to_string())
        .or_else(|| id.as_str().map(str::to_owned))).filter(|id| gog_number_id(id))
}

async fn gog_session(state: &AppState, http: &Client) -> Result<(String, String, Option<String>), Failure> {
    let _guard = MUTATIONS.lock().await;
    let sealed = state.user.lock().unwrap().accounts.external_store_sessions.get("gog")
        .cloned().ok_or(GOG_LINK)?;
    let (id, private) = config("gog").ok_or("Account linking unavailable")?;
    // Each refresh spends the stored token and rotates it: a still valid access token is used again.
    if let Some(saved) = GOG_SESSION.lock().unwrap().as_ref()
        .filter(|saved| saved.sealed_refresh == sealed && saved.expires > Instant::now()) {
        return Ok((saved.access.clone(), sealed, saved.user.clone()));
    }
    let refresh = secret::open_sealed(&sealed).ok_or(GOG_LINK)?;
    let response = json(http.get(GOG_TOKEN).query(&[
        ("client_id", id), ("client_secret", private), ("grant_type", "refresh_token"),
        ("refresh_token", &refresh),
    ])).await?;
    let access = token(&response, "access_token").ok_or("Store status unavailable")?;
    let sealed = save_rotated_refresh(state, "gog", sealed, &refresh, &response)?;
    let user = gog_user_id(&response);
    // Without a stated lifetime the token is not kept.
    let validity = response.get("expires_in").and_then(Value::as_u64).unwrap_or(0).saturating_sub(60).min(1800);
    *GOG_SESSION.lock().unwrap() = (validity > 0).then(|| GogSession {
        sealed_refresh: sealed.clone(), access: access.clone(), user: user.clone(), expires: Instant::now() + Duration::from_secs(validity),
    });
    Ok((access, sealed, user))
}

/// Drops the kept GOG access token, so the next request signs in afresh: for a token GOG refused.
pub(crate) fn gog_forget_access() {
    GOG_SESSION.lock().unwrap().take();
}

/// The signed-in GOG account's access token, for game downloads (refreshed with the session
/// stored at sign-in).
pub(crate) async fn gog_account(state: &AppState) -> Result<String, Failure> {
    let (access, _, _) = gog_session(state, client()?).await.map_err(|error|
        // The same words as store_game_operations::sign_in_needed, so the install waits as a paused one.
        if error.is(Code::GogLinkRequired) { Failure::fixed(Code::StoreSignInNeeded, "Sign in to GOG in Settings → General → Accounts to install this game") } else { error })?;
    Ok(access)
}

pub(crate) async fn gog_playtime_account(state: &AppState) -> Result<(String, String), String> {
    let (access, _, user) = gog_session(state, client()?).await?;
    Ok((access, user.ok_or("GOG user unavailable")?))
}

fn record_library_refresh(
    library: &mut HashMap<String, Vec<Game>>, user: &crate::store::UserData,
    provider: &str, sealed: &str, games: Vec<Game>,
) -> bool {
    // The player can disconnect or replace the account while its catalog is loading.
    if !user_has_refresh(user, provider, sealed) { return false; }
    library.insert(provider.into(), games);
    true
}

async fn refresh_owned(state: &AppState, http: &Client, provider: &str) -> Result<bool, String> {
    if provider == "gog" {
        let linked = {
            let user = state.user.lock().unwrap();
            if !user.settings.sources.gog { return Ok(false); }
            user.accounts.gog_galaxy_account.clone()
        };
        if let Some(linked) = linked {
            let (account, games) = galaxy::read().await?;
            if account != linked { return Err("The library could not be synchronized".into()); }
            let mut cache = state.cache.lock().unwrap();
            let user = state.user.lock().unwrap();
            if user.accounts.gog_galaxy_account.as_ref() != Some(&account) { return Ok(false); }
            cache.owned_external.insert("gog".into(), games);
            state.save_cache(&cache);
            return Ok(true);
        }
    }
    let enabled = {
        let user = state.user.lock().unwrap();
        let sources = &user.settings.sources;
        let enabled = if provider == "epic" { sources.epic } else { sources.gog };
        enabled && user.accounts.external_store_sessions.contains_key(provider)
    };
    if !enabled { return Ok(false); }
    let (games, sealed) = if provider == "epic" {
        let account = epic_session(state, http).await?;
        let (games, complete) = epic_library(http, &account.access).await?;
        if !complete { return Ok(false); }
        (games, account.sealed_refresh)
    } else {
        let (access, sealed, _) = gog_session(state, http).await?;
        (gog_library(http, &access).await.inspect_err(|_| gog_forget_access())?, sealed)
    };
    let mut cache = state.cache.lock().unwrap();
    let user = state.user.lock().unwrap();
    let refreshed = record_library_refresh(&mut cache.owned_external, &user, provider, &sealed, games);
    if refreshed { state.save_cache(&cache); }
    Ok(refreshed)
}

#[tauri::command]
pub async fn external_store_sync(app: AppHandle, state: State<'_, AppState>, provider: String) -> Result<Status, String> {
    if let Some(catalog) = Catalog::connected(&state, &provider) {
        if !catalog.sync(&app, &state, false).await? { return Err("The library could not be synchronized".into()); }
        return Ok(status(&state, &provider));
    }
    if !matches!(provider.as_str(), "epic" | "gog") {
        return Err("Account linking unavailable".into());
    }
    let _guard = LIBRARY_REFRESH.lock().await;
    if !status(&state, &provider).connected {
        return Err("Sign in to sync your games.".into());
    }
    let refreshed = refresh_owned(&state, client()?, &provider).await?;
    if !refreshed {
        return Err("The library could not be synchronized".into());
    }
    Ok(status(&state, &provider))
}

pub async fn refresh_linked(app: &AppHandle, state: &AppState) -> bool {
    // Concurrent refreshes would load the same catalog and could commit it out of order.
    let Ok(_guard) = LIBRARY_REFRESH.try_lock() else { return false };
    let Ok(http) = client() else { return false };
    let sources = state.user.lock().unwrap().settings.sources.clone();
    use futures::{stream, StreamExt};
    let providers = [
        ("epic", sources.epic), ("amazon", sources.amazon), ("gog", sources.gog),
        ("itch", sources.itch), ("battlenet", sources.battlenet),
        ("ea", sources.ea), ("ubisoft", sources.ubisoft),
    ];
    let mut pending = Vec::new();
    for (name, enabled) in providers {
        if enabled {
            pending.push(async move {
                match Catalog::connected(state, name) {
                    Some(catalog) => catalog.sync(app, state, false).await,
                    None if matches!(name, "epic" | "gog") => refresh_owned(state, http, name).await,
                    None => Ok(false),
                }.unwrap_or(false)
            });
        }
    }
    let results = stream::iter(pending).buffer_unordered(3).collect::<Vec<_>>().await;
    results.into_iter().any(|updated| updated)
}

fn epic_launch_namespace(game: &Game) -> Option<String> {
    let Launch::Uri { uri } = &game.launch else { return None; };
    let url = Url::parse(uri).ok()?;
    if url.scheme() != "com.epicgames.launcher" || url.host_str()? != "apps" { return None; }
    let path = percent_encoding::percent_decode_str(url.path().strip_prefix('/')?).decode_utf8().ok()?;
    let (namespace, rest) = path.split_once(':')?;
    let (item, app) = rest.split_once(':')?;
    (app == game.source_id && safe_id(namespace) && safe_id(item)).then(|| namespace.to_owned())
}

fn epic_asset_namespace(assets: &Value, app: &str) -> Result<String, epic::ReadError> {
    let assets = assets.as_array().filter(|items| items.len() <= 4000).ok_or(epic::ReadError::Unavailable)?;
    let set: HashSet<&str> = assets.iter().filter(|item| item.get("appName").and_then(Value::as_str) == Some(app))
        .filter_map(|item| item.get("namespace").and_then(Value::as_str).filter(|namespace| safe_id(namespace))).collect();
    if set.len() != 1 { return Err(epic::ReadError::MissingCatalog); }
    set.into_iter().next().map(str::to_owned).ok_or(epic::ReadError::MissingCatalog)
}

fn text(value: &Value, field: &str, limit: usize) -> Option<String> {
    let value = value.get(field)?.as_str()?.trim();
    if value.is_empty() || value.chars().any(|ch| ch.is_control() && !ch.is_whitespace()) { return None; }
    Some(value.chars().take(limit).collect())
}

fn gog_number_id(value: &str) -> bool {
    (1..=20).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn gog_manifest_url(link: &str) -> Option<Url> {
    let url = Url::parse(link).ok()?;
    let host = url.host_str()?;
    let digest = url.path_segments()?.next_back()?;
    let cdn = host == "gog-cdn-fastly.gog.com"
        || host.strip_prefix("gog-cdn-fastly-").and_then(|name| name.strip_suffix(".gog.com"))
            .is_some_and(|name| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'));
    (cdn && url.scheme() == "https" && url.port().is_none() && url.username().is_empty()
        && url.password().is_none() && url.query().is_none() && url.fragment().is_none()
        && digest.len() == 32 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(url)
}

async fn gog_title_app(http: &Client, id: &str) -> Result<Option<GogTitleApp>, String> {
    let cache = GOG_ACHIEVEMENT_APPS.get_or_init(Default::default);
    if let Some(value) = cache.lock().unwrap().get(id).filter(|(until, _)| *until > Instant::now()).map(|(_, app)| app.clone()) {
        return Ok(value);
    }
    let builds = json(http.get(format!("https://content-system.gog.com/products/{id}/os/windows/builds?generation=2")))
        .await.map_err(|_| GOG_ACHIEVEMENT_ERROR)?;
    let entries = builds.get("items").and_then(Value::as_array).ok_or(GOG_ACHIEVEMENT_ERROR)?;
    let app = if let Some(entry) = entries.first() {
        let url = entry.get("link").and_then(Value::as_str).and_then(gog_manifest_url).ok_or(GOG_ACHIEVEMENT_ERROR)?;
        let mut response = http.get(url).send().await.map_err(|_| GOG_ACHIEVEMENT_ERROR)?;
        if !response.status().is_success() { return Err(GOG_ACHIEVEMENT_ERROR.into()); }
        let data = response_bytes(&mut response, REQUEST_LIMIT).await.map_err(|_| GOG_ACHIEVEMENT_ERROR)?;
        let mut decoded = Vec::new();
        flate2::read::ZlibDecoder::new(data.as_slice()).take(REQUEST_LIMIT as u64 + 1)
            .read_to_end(&mut decoded).map_err(|_| GOG_ACHIEVEMENT_ERROR)?;
        if decoded.len() > REQUEST_LIMIT { return Err(GOG_ACHIEVEMENT_ERROR.into()); }
        let manifest: Value = serde_json::from_slice(&decoded).map_err(|_| GOG_ACHIEVEMENT_ERROR)?;
        match (manifest.get("clientId").and_then(Value::as_str).filter(|id| !id.is_empty()), token(&manifest, "clientSecret")) {
            (Some(client), Some(secret)) if gog_number_id(client) => Some(GogTitleApp { client: client.into(), secret }),
            (None, None) => None,
            _ => return Err(GOG_ACHIEVEMENT_ERROR.into()),
        }
    } else {
        None
    };
    let mut cache = cache.lock().unwrap();
    cache.retain(|_, (until, _)| *until > Instant::now());
    if cache.len() < 128 {
        cache.insert(id.to_string(), (Instant::now() + Duration::from_secs(60 * 60), app.clone()));
    }
    Ok(app)
}

async fn gog_achievement_session(state: &AppState, http: &Client, app: &GogTitleApp) -> Result<GogAchievementSession, String> {
    let _guard = MUTATIONS.lock().await;
    let sealed_refresh = state.user.lock().unwrap().accounts.external_store_sessions.get("gog")
        .cloned().ok_or(GOG_LINK_REQUIRED)?;
    let cache = GOG_ACHIEVEMENT_SESSIONS.get_or_init(Default::default);
    if let Some(value) = cache.lock().unwrap().get(&app.client)
        .filter(|(until, item)| *until > Instant::now() && item.sealed_refresh == sealed_refresh).map(|(_, session)| session.clone()) {
        return Ok(value);
    }
    let refresh = secret::open_sealed(&sealed_refresh).ok_or(GOG_LINK_REQUIRED)?;
    let response = json(http.get(GOG_TOKEN).query(&[
        ("client_id", app.client.as_str()), ("client_secret", app.secret.as_str()), ("grant_type", "refresh_token"),
        // As Galaxy and Comet ask for a game's token: the account's own sign-in stays as it is.
        ("refresh_token", &refresh), ("without_new_session", "1"),
    ])).await.map_err(|_| GOG_ACHIEVEMENT_ERROR)?;
    // A game-scoped refresh token is unrelated to the library account's persisted session.
    let user = gog_user_id(&response).ok_or(GOG_ACHIEVEMENT_ERROR)?;
    let access = token(&response, "access_token").ok_or(GOG_ACHIEVEMENT_ERROR)?;
    let session = GogAchievementSession { sealed_refresh, access, user };
    let validity = response.get("expires_in").and_then(Value::as_u64).unwrap_or(120).saturating_sub(20).min(1800);
    let mut cache = cache.lock().unwrap();
    cache.retain(|_, (until, item)| *until > Instant::now() && item.sealed_refresh == session.sealed_refresh);
    if cache.len() < 32 {
        cache.insert(app.client.clone(), (Instant::now() + Duration::from_secs(validity), session.clone()));
    }
    Ok(session)
}

/// The GOG game's own app and a token for it, for its cloud saves (cloud_saves.rs). None when the
/// game has no app of its own (then it has no cloud saves). `without_new_session` keeps the
/// account's sign-in as it is, as GOG Galaxy does for these tokens.
pub(crate) async fn gog_cloud_account(state: &AppState, product: &str) -> Result<Option<(String, String, String)>, String> {
    let http = client()?;
    let Some(app) = gog_title_app(http, product).await? else { return Ok(None) };
    let _guard = MUTATIONS.lock().await;
    let sealed = state.user.lock().unwrap().accounts.external_store_sessions.get("gog").cloned().ok_or(GOG_LINK_REQUIRED)?;
    let refresh = secret::open_sealed(&sealed).ok_or(GOG_LINK_REQUIRED)?;
    let response = json(http.get(GOG_TOKEN).query(&[
        ("client_id", app.client.as_str()), ("client_secret", app.secret.as_str()), ("grant_type", "refresh_token"),
        ("refresh_token", &refresh), ("without_new_session", "1"),
    ])).await?;
    let user = gog_user_id(&response).ok_or("GOG user unavailable")?;
    let access = token(&response, "access_token").ok_or("Store status unavailable")?;
    Ok(Some((app.client, access, user)))
}
fn gog_achievement_icon(value: Option<&str>) -> Option<String> {
    let url = Url::parse(value?).ok()?;
    let host = url.host_str()?;
    if url.scheme() != "https" || url.port().is_some() || !url.username().is_empty() || url.password().is_some()
        || !(host.ends_with(".gog.com") || host.ends_with(".gog-statics.com")) {
        return None;
    }
    Some(url.to_string())
}

/// GOG writes the unlock time with a zone that has no colon (`2019-07-21T17:17:59+0000`), which
/// the shared reader doesn't take: every achievement then looked locked.
fn gog_unlock_date(value: &str) -> Option<i64> {
    let value = value.trim();
    epic::unlock_date(value).or_else(|| {
        if !value.is_ascii() { return None; }
        let (stamp, zone) = value.split_at(value.len().checked_sub(5)?);
        if !matches!(zone.as_bytes()[0], b'+' | b'-') || !zone[1..].bytes().all(|byte| byte.is_ascii_digit()) { return None; }
        epic::unlock_date(&format!("{stamp}{}:{}", &zone[..3], &zone[3..]))
    })
}

fn gog_achievement(row: &Value) -> Option<(String, Achievement)> {
    let id = text(row, "achievement_key", 256).or_else(|| text(row, "achievement_id", 256))?;
    let date = row.get("date_unlocked");
    let unlocked_at = date.and_then(|value| value.as_str().and_then(gog_unlock_date).or_else(|| {
        let seconds = value.as_i64()?;
        let seconds = if seconds > 32_503_680_000 { seconds / 1000 } else { seconds };
        (978_307_200..=32_503_680_000).contains(&seconds).then_some(seconds)
    }));
    let unlocked = unlocked_at.is_some();
    let secret = !unlocked && row.get("visible").and_then(Value::as_bool) == Some(false);
    let icon = if secret { None } else {
        let preferred = if unlocked { "image_url_unlocked" } else { "image_url_locked" };
        gog_achievement_icon(row.get(preferred).and_then(Value::as_str))
            .or_else(|| gog_achievement_icon(row.get("image_url_unlocked").and_then(Value::as_str)))
    };
    let name = if secret { String::new() } else { text(row, "name", 220).unwrap_or_else(|| id.clone()) };
    let description = if secret { String::new() } else { text(row, "description", 1200).unwrap_or_default() };
    let rarity = row.get("rarity").and_then(Value::as_f64).filter(|value| (0.0..=100.0).contains(value)).map(|value| value as f32);
    Some((id.clone(), Achievement { provider_id: Some(id), name, description, icon, unlocked, unlocked_at, rarity, gamerscore: None, progress: None, secret }))
}

pub(crate) use galaxy::AchievementFeed as GogAchievementFeed;

pub(crate) async fn watch_gog_achievements(account: &str, game: &str) -> Option<GogAchievementFeed> {
    #[cfg(windows)]
    {
        if !gog_number_id(game) { return None; }
        galaxy::watch_database(galaxy::database_path()?, account.to_owned(), format!("gog_{game}")).await
    }
    #[cfg(not(windows))]
    {
        let _ = (account, game);
        None
    }
}

async fn gog_achievements(state: &AppState, game: &Game) -> Result<Vec<Achievement>, String> {
    let local = { let user = state.user.lock().unwrap(); user.accounts.gog_galaxy_account.clone().map(|account| (account, user.settings.language.clone())) };
    if let Some((account, language)) = local {
        let list = galaxy::achievements(account, game.source_id.clone(), language).await?;
        log_gog_achievements(&game.id, "GOG Galaxy on this PC", &list, 0);
        return Ok(list);
    }
    {
        let user = state.user.lock().unwrap();
        if user.accounts.linked_catalogs.contains("gog") { return Err("To view achievements, sign out of GOG and sign in again with your account.".into()); }
        if !user.accounts.external_store_sessions.contains_key("gog") { return Err(GOG_LINK_REQUIRED.into()); }
    }
    if !gog_number_id(&game.source_id) { return Err(GOG_ACHIEVEMENT_ERROR.into()); }
    let http = client()?;
    let Some(app) = gog_title_app(http, &game.source_id).await? else { return Ok(Vec::new()) };
    let session = gog_achievement_session(state, http, &app).await?;
    let address = format!("https://gameplay.gog.com/clients/{}/users/{}/achievements", app.client, session.user);
    let locale = epic::locale(&state.user.lock().unwrap().settings.language);
    let mut results = Vec::new();
    let mut ids = HashSet::new();
    let mut pages = HashSet::new();
    let mut page: Option<String> = None;
    let mut unread_dates = 0;
    for _ in 0..50 {
        // Names and descriptions in the player's language, through the locale header Comet uses.
        let mut request = http.get(&address).bearer_auth(&session.access).header("X-Gog-Lc", locale);
        if let Some(token) = &page { request = request.query(&[("page_token", token)]); }
        let mut response = request.send().await.map_err(|_| GOG_ACHIEVEMENT_ERROR)?;
        if response.status() == reqwest::StatusCode::NOT_FOUND && page.is_none() { break; }
        if !response.status().is_success() { return Err(GOG_ACHIEVEMENT_ERROR.into()); }
        let bytes = response_bytes(&mut response, REQUEST_LIMIT).await.map_err(|_| GOG_ACHIEVEMENT_ERROR)?;
        let payload: Value = serde_json::from_slice(&bytes).map_err(|_| GOG_ACHIEVEMENT_ERROR)?;
        let items = payload.get("items").and_then(Value::as_array).ok_or(GOG_ACHIEVEMENT_ERROR)?;
        if items.len() > MAX_ACHIEVEMENTS { return Err(GOG_ACHIEVEMENT_ERROR.into()); }
        for row in items {
            let Some((id, item)) = gog_achievement(row) else { continue };
            // GOG gave an unlock time and Aster read none: the game would look locked again.
            if !item.unlocked && row.get("date_unlocked").is_some_and(|date| !date.is_null() && date.as_str() != Some("")) { unread_dates += 1; }
            if ids.insert(id) { results.push(item); }
            if results.len() > MAX_ACHIEVEMENTS { return Err(GOG_ACHIEVEMENT_ERROR.into()); }
        }
        page = payload.get("page_token").and_then(Value::as_str).filter(|token| !token.is_empty() && *token != "0").map(str::to_owned);
        let Some(next) = &page else { break };
        if next.len() > 4096 || !pages.insert(next.clone()) { return Err(GOG_ACHIEVEMENT_ERROR.into()); }
    }
    if page.is_some() { return Err(GOG_ACHIEVEMENT_ERROR.into()); }
    if !user_has_refresh(&state.user.lock().unwrap(), "gog", &session.sealed_refresh) { return Err(GOG_LINK_REQUIRED.into()); }
    log_gog_achievements(&game.id, "GOG's site", &results, unread_dates);
    Ok(results)
}

/// One line per game with what was read, again only when the counts change: the list is read
/// over and over while a game runs.
fn log_gog_achievements(game: &str, from: &str, list: &[Achievement], unread_dates: usize) {
    static LOGGED: OnceLock<Mutex<HashMap<String, (usize, usize, usize)>>> = OnceLock::new();
    let counts = (list.len(), list.iter().filter(|item| item.unlocked).count(), unread_dates);
    let mut logged = LOGGED.get_or_init(Default::default).lock().unwrap();
    if logged.get(game) == Some(&counts) { return; }
    if logged.len() >= 512 { logged.clear(); }
    logged.insert(game.to_owned(), counts);
    let line = format!("gog achievements {game} ({from}): {} read, {} unlocked, {} with an unlock time Aster couldn't read",
        counts.0, counts.1, counts.2);
    if unread_dates > 0 { crate::log::warn(&line) } else { crate::log::info(&line) }
}

fn known_epic_namespace(state: &AppState, game: &Game) -> Option<String> {
    epic_launch_namespace(game).or_else(|| {
        crate::store_game_operations::epic_install_namespace(state, &game.source_id).filter(|id| safe_id(id))
    })
}

pub async fn epic_achievement_catalog(state: &AppState, game: &Game) -> Result<Vec<Achievement>, String> {
    if game.source != "epic" || !safe_id(&game.source_id) { return Err(EPIC_CATALOG_REQUIRED.into()); }
    let namespace = match known_epic_namespace(state, game) {
        Some(namespace) => namespace,
        None => {
            let http = client()?;
            let account = epic_session(state, http).await?;
            epic_catalog_namespace(http, game, &account).await.map_err(|reason| match reason {
                epic::ReadError::MissingCatalog => EPIC_CATALOG,
                _ => EPIC_ACHIEVEMENTS_UNAVAILABLE,
            })?
        }
    };
    epic::public_catalog(&namespace).await.map_err(String::from)
}

#[derive(PartialEq, Eq)]
pub(crate) struct EpicAchievementScope {
    pub(crate) game: String,
    pub(crate) namespace: String,
    pub(crate) account: String,
    generation: u64,
    link: Option<String>,
}

pub(crate) struct EpicAchievementSnapshot {
    pub(crate) scope: EpicAchievementScope,
    pub(crate) rows: Vec<epic::EpicAchievementRow>,
    pub(crate) complete: bool,
}

pub async fn achievement_list(state: &AppState, game: &Game) -> Result<Vec<Achievement>, String> {
    match game.source.as_str() {
        "gog" => gog_achievements(state, game).await,
        "epic" => epic_achievement_snapshot(state, game).await
            .map(|snapshot| snapshot.rows.into_iter().map(|row| row.item).collect()).map_err(String::from),
        _ => Err("Achievements are unavailable for this store".into()),
    }
}

pub(crate) async fn epic_achievement_snapshot(state: &AppState, game: &Game) -> Result<EpicAchievementSnapshot, Failure> {
    if game.source != "epic" || !safe_id(&game.source_id) { return Err(EPIC_CATALOG); }
    if let Some(reason) = epic::connection_cooldown() {
        let linked = state.user.lock().unwrap().accounts.external_store_sessions.contains_key("epic");
        return Err(if linked { epic_progress_error(reason) } else { EPIC_LINK });
    }
    let http = client()?;
    let (language, link, generation) = {
        let user = state.user.lock().unwrap();
        (user.settings.language.clone(), user.accounts.external_store_links.get("epic").cloned(), epic::connection_generation())
    };
    let mut account = epic_session(state, http).await?;
    let namespace = known_epic_namespace(state, game);
    for attempt in 0..=1 {
        match epic_read_achievements(http, game, &account, namespace.as_deref(), &language).await {
            Ok((namespace, progress)) => {
                let user = state.user.lock().unwrap();
                if !user_has_refresh(&user, "epic", &account.sealed_refresh)
                    || user.accounts.external_store_links.get("epic") != link.as_ref()
                    || epic::connection_generation() != generation
                {
                    return Err(EPIC_LINK);
                }
                let scope = EpicAchievementScope { game: game.id.clone(), namespace, account: account.account_id, generation, link };
                return Ok(EpicAchievementSnapshot { scope, rows: progress.rows, complete: progress.complete });
            }
            Err(epic::ReadError::SessionRejected) if attempt == 0 => {
                account = refresh_epic_session(state, http, Some(&account)).await?;
            }
            Err(reason) => return Err(epic_progress_error(reason)),
        }
    }
    Err(EPIC_ACHIEVEMENTS_UNAVAILABLE)
}
fn epic_progress_error(reason: epic::ReadError) -> Failure {
    match reason {
        epic::ReadError::MissingCatalog => EPIC_CATALOG,
        epic::ReadError::SessionRejected | epic::ReadError::Blocked => Failure::fixed(Code::EpicAchievementsRefused, epic::BLOCKED),
        epic::ReadError::Unavailable => EPIC_ACHIEVEMENTS_UNAVAILABLE,
        epic::ReadError::Challenge | epic::ReadError::RateLimited(_) | epic::ReadError::ServiceUnavailable(_)
        | epic::ReadError::TimedOut => Failure::fixed(Code::EpicAchievementsUnavailable, epic::PROGRESS_UNAVAILABLE),
    }
}

async fn epic_read_achievements(http: &Client, game: &Game, account: &EpicSession,
    known_namespace: Option<&str>, language: &str) -> Result<(String, epic::PrivateProgress), epic::ReadError> {
    let namespace = match known_namespace {
        Some(namespace) => namespace.to_owned(),
        None => epic_catalog_namespace(http, game, account).await?,
    };
    let progress = epic::list(http, &account.access, &account.account_id, &namespace, language).await?;
    Ok((namespace, progress))
}
async fn epic_catalog_namespace(http: &Client, game: &Game, account: &EpicSession) -> Result<String, epic::ReadError> {
    use epic::ReadError;
    let mut reply = http.get(EPIC_ASSETS).bearer_auth(&account.access).query(&[("label", "Live")])
        .send().await.map_err(|_| ReadError::Unavailable)?;
    let status = reply.status();
    if !status.is_success() {
        let error = if status.as_u16() == 401 { ReadError::SessionRejected } else { ReadError::Unavailable };
        crate::failure::warn(error.code(), &format!("[epic achievements] Catalog returned HTTP {}", status.as_u16()));
        return Err(error);
    }
    let data = response_bytes(&mut reply, REQUEST_LIMIT).await.map_err(|_| ReadError::Unavailable)?;
    let assets = serde_json::from_slice(&data).map_err(|_| ReadError::Unavailable)?;
    epic_asset_namespace(&assets, &game.source_id).map_err(|error| {
        crate::failure::warn(error.code(), "[epic achievements] Could not resolve a unique catalog namespace");
        error
    })
}

/// A title reduced to its letters and digits: «Burnout™ Paradise Remastered» and
/// «Burnout Paradise Remastered» meet.
pub(crate) fn ea_title_key(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// EA's installer names an installed game by its content id and the account by its offer id:
/// the account's offer for an installed game, found by title.
pub(crate) fn ea_owned_offer<'a>(installed: &Game, owned: &'a [Game]) -> Option<&'a str> {
    // EA's catalogue names the content id behind each offer: an exact pair beats a title match.
    if let Some(offer) = crate::ea_offers::offer_for(&crate::ea_offers::load(), &installed.source_id) {
        if let Some(game) = owned.iter().find(|game| game.source_id == offer) { return Some(game.source_id.as_str()); }
    }
    let key = ea_title_key(&installed.name);
    if key.is_empty() { return None }
    owned.iter().find(|game| ea_title_key(&game.name) == key).map(|game| game.source_id.as_str())
}

/// An installed Epic game named after its install folder takes the account's title, and its art when it has none.
fn fill_epic_from_account(games: &mut [Game], owned: &[Game]) {
    let owned: HashMap<&str, &Game> = owned.iter().map(|game| (game.id.as_str(), game)).collect();
    for game in games.iter_mut().filter(|game| game.source == "epic") {
        let Some(account) = owned.get(game.id.as_str()) else { continue };
        let folder = game.install_dir.as_deref().and_then(|dir| std::path::Path::new(dir).file_name()).and_then(|name| name.to_str());
        if folder == Some(game.name.as_str()) && !account.name.is_empty() {
            game.name = account.name.clone();
        }
        if game.art.cover.is_empty() && game.art.hero.is_empty() {
            game.art = account.art.clone();
        }
    }
}

pub fn merge(games: &mut Vec<Game>, library: &HashMap<String, Vec<Game>>, accounts: &crate::store::Accounts, sources: &Sources) {
    let mut present: HashSet<String> = games.iter().map(|game| game.id.clone()).collect();
    // An installed EA game is already there under its content id: its owned copy would show twice.
    let installed_ea: HashSet<String> = games.iter().filter(|game| game.source == "ea" && game.installed)
        .map(|game| ea_title_key(&game.name)).filter(|key| !key.is_empty()).collect();
    for (provider, owned) in library {
        let linked = accounts.has_external_library(provider);
        if !linked || !match provider.as_str() {
            "epic" => sources.epic, "gog" => sources.gog, "amazon" => sources.amazon, "ea" => sources.ea, "ubisoft" => sources.ubisoft, "itch" => sources.itch, "battlenet" => sources.battlenet, _ => false
        } { continue; }
        // The Epic Launcher Preview records no title or art for an installed game: the account's copy has them.
        if provider == "epic" {
            fill_epic_from_account(games, owned);
        }
        // Also pair by the content id EA's catalogue gives for each offer, when titles differ.
        let (offers, content_ids): (Vec<crate::ea_offers::Offer>, HashSet<String>) = if provider == "ea" {
            (crate::ea_offers::load(), games.iter().filter(|game| game.source == "ea" && game.installed)
                .map(|game| game.source_id.to_ascii_lowercase()).collect())
        } else { Default::default() };
        games.extend(owned.iter()
            .filter(|game| provider != "ea" || !installed_ea.contains(&ea_title_key(&game.name)))
            .filter(|game| provider != "ea" || !crate::ea_offers::content_for(&offers, &game.source_id)
                .is_some_and(|content| content_ids.contains(&content.to_ascii_lowercase())))
            .filter(|game| present.insert(game.id.clone())).cloned());
    }
}

#[cfg(all(test, windows))]
pub(crate) mod live_probe {
    use super::*;
    use std::path::PathBuf;

    pub(crate) fn load_profile(opt_in: &str) -> AppState {
        assert!(matches!(std::env::var(opt_in).as_deref(), Ok("2026-12-05")),
            "The live probe requires its dated opt-in");
        assert!(crate::isolated_data_dir().is_none(), "Close the isolated profile first");
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
        let mut processes = System::new();
        processes.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
        assert!(!processes.processes().values().any(|process| {
            let name = process.name();
            name.eq_ignore_ascii_case("aster.exe") || name.eq_ignore_ascii_case("mantel.exe")
        }), "Close the running Aster instance before a live probe");

        let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("Windows local data folder"))
            .join(crate::paths::ROOT_NAME);
        let root = root.canonicalize().expect("The default Aster profile must already exist");
        let dir = root.join("Data");
        assert!(root.join(crate::paths::ROOT_MARKER).is_file()
            && dir.join("user.json").is_file()
            && dir.join("cache.json").is_file(), "No configured default profile");
        let migration: Value = std::fs::read(root.join(crate::migrate::RECORD)).ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .expect("Expected an existing profile migration record");
        assert!(migration["rewritten"].as_bool() == Some(true)
            && migration["pending"].as_array().is_some_and(Vec::is_empty),
            "The profile must already have completed migration");

        // Use the ordinary state loader without starting Tauri or its background services.
        let roaming = std::env::var_os("APPDATA")
            .map(|path| PathBuf::from(path).join("com.lozazamastro.aster"));
        crate::paths::init(crate::paths::Paths::unified(&root, roaming.as_deref()));
        let report_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent()
            .and_then(std::path::Path::parent).expect("Expected Aster checkout")
            .join("work").join("qa").join("r81-live-store-probe");
        assert!(report_dir.is_dir(), "Expected Aster QA directory");
        crate::log::init(&report_dir, "Store QA");
        AppState::load(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gog_account_images_get_an_extension() {
        assert_eq!(gog_image("//images-2.gog-statics.com/40c7aa91"), "//images-2.gog-statics.com/40c7aa91.jpg");
        assert_eq!(gog_image("https://images.gog-statics.com/abc.png"), "https://images.gog-statics.com/abc.png");
        assert_eq!(gog_image("https://example.test/cover"), "https://example.test/cover");
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "Reads Epic achievements using the existing linked account"]
    async fn live_epic_ghostrunner_achievements() {
        let state = super::live_probe::load_profile("ASTER_QA_EPIC_ACHIEVEMENTS_LIVE");
        assert!(option_env!("ASTER_EPIC_OAUTH_CLIENT").is_some()
            && option_env!("ASTER_EPIC_OAUTH_SECRET").is_some(), "Compile with the release Epic application configuration");
        assert!(epic_signed_in(&state), "Epic outcome=existing-session-required");

        const ID: &str = "ea8df71f923649a193ab1c1fded7e1b3";
        let game = state.cache.lock().unwrap().library.iter().find(|game| {
            game.source == "epic" && game.source_id == ID && game.installed && game.managed_install
        }).cloned().expect("Epic outcome=installed-fixture-missing");
        assert!(crate::store_game_operations::epic_install_namespace(&state, ID)
            .is_some_and(|namespace| safe_id(&namespace)), "Epic outcome=installed-namespace-missing");
        let list: Vec<Achievement> = epic_achievement_snapshot(&state, &game).await
            .map(|snapshot| snapshot.rows.into_iter().map(|row| row.item).collect())
            .unwrap_or_else(|reason| {
                let status = match reason.code {
                    Code::EpicLinkRequired => "existing-session-rejected",
                    Code::EpicCatalogMissing => "catalog-entry-missing",
                    Code::EpicAchievementsRefused => "provider-refused",
                    Code::EpicRefreshFailed => "session-refresh-failed",
                    Code::EpicSaveFailed => "session-save-failed",
                    _ => "service-unavailable",
                };
                panic!("Epic Ghostrunner outcome={status}");
            });
        let unlocked = list.iter().filter(|achievement| achievement.unlocked).count();
        println!("Epic Ghostrunner total={} unlocked={} locked={}", list.len(), unlocked, list.len() - unlocked);
        assert_eq!(list.len(), 45, "Epic Ghostrunner catalog count");
    }

    #[test]
    fn linked_store_catalogs_include_owned_games_and_prefer_installed_entries() {
        let id = "amzn1.adg.product.example".to_owned();
        let mut installed = entry("amazon", id.clone(), "Installed", None).unwrap();
        installed.installed = true;
        let remote = entry("amazon", id, "Cloud", None).unwrap();
        let second = entry("amazon", "amzn1.adg.product.second".into(), "Second", None).unwrap();
        let library = HashMap::from([("amazon".into(), vec![remote, second])]);
        let mut accounts = crate::store::Accounts::default();
        let mut sources = Sources::default();
        sources.amazon = true;
        let mut games = vec![installed];
        merge(&mut games, &library, &accounts, &sources);
        assert_eq!(games.len(), 1);
        accounts.amazon_linked = true;
        merge(&mut games, &library, &accounts, &sources);
        assert_eq!(games.len(), 2);
        assert!(games[0].installed);
        assert_eq!(games[0].name, "Installed");
        assert!(!games[1].installed);
        sources.amazon = false;
        games.truncate(1);
        merge(&mut games, &library, &accounts, &sources);
        assert_eq!(games.len(), 1);
    }

    #[test]
    fn installed_ea_games_hide_their_owned_copy_and_lend_its_offer() {
        let mut installed = entry("ea", "1065728".into(), "Burnout Paradise Remastered", None).unwrap();
        installed.installed = true;
        let owned = vec![
            entry("ea", "Origin.OFR.50.0002535".into(), "Burnout\u{2122} Paradise Remastered", None).unwrap(),
            entry("ea", "Origin.OFR.50.0002403".into(), "Unravel Two", None).unwrap(),
        ];
        assert_eq!(ea_owned_offer(&installed, &owned), Some("Origin.OFR.50.0002535"));
        let library = HashMap::from([("ea".into(), owned)]);
        let mut accounts = crate::store::Accounts::default();
        accounts.linked_catalogs.insert(crate::ea_library::LINKED.into());
        let mut sources = Sources::default();
        sources.ea = true;
        let mut games = vec![installed];
        merge(&mut games, &library, &accounts, &sources);
        assert_eq!(games.iter().map(|game| game.name.as_str()).collect::<Vec<_>>(), ["Burnout Paradise Remastered", "Unravel Two"]);
        assert_eq!(ea_title_key("Mirror's Edge\u{2122} Catalyst"), "mirrorsedgecatalyst");
        assert_ne!(ea_title_key("Mirror's Edge"), ea_title_key("Mirror's Edge Catalyst"));
    }

    #[test]
    fn gog_signs_in_with_galaxys_public_client_unless_the_build_has_its_own() {
        let (id, _) = config("gog").expect("GOG sign-in is always available");
        if option_env!("ASTER_GOG_OAUTH_CLIENT").is_none() { assert_eq!(id, GOG_GALAXY_CLIENT); }
        assert!(config("steam").is_none());
    }

    #[test]
    fn gog_callback_accepts_only_the_exact_https_endpoint_and_one_code() {
        assert_eq!(code("https://embed.gog.com/on_login_success?origin=client&code=synthetic-code", "gog").as_deref(), Some("synthetic-code"));
        assert_eq!(code("synthetic-code", "gog").as_deref(), Some("synthetic-code"));
        for invalid in [
            "http://embed.gog.com/on_login_success?code=synthetic-code",
            "https://embed.gog.com.evil.invalid/on_login_success?code=synthetic-code",
            "https://embed.gog.com:444/on_login_success?code=synthetic-code",
            "https://user@embed.gog.com/on_login_success?code=synthetic-code",
            "https://embed.gog.com/on_login_success/extra?code=synthetic-code",
            "https://embed.gog.com/on_login_success?code=synthetic-code#extra",
            "https://embed.gog.com/on_login_success?code=one&code=two",
            "https://embed.gog.com/on_login_success?code=synthetic%0Acode",
            "https://embed.gog.com/on_login_success?origin=client",
        ] {
            assert!(code(invalid, "gog").is_none());
        }
    }
    use serde_json::json;

    #[test]
    fn late_library_refresh_cannot_repopulate_a_disconnected_or_replaced_account() {
        let mut user = crate::store::UserData::default();
        let mut owned = HashMap::new();
        let games = || vec![entry("gog", "123".into(), "Fixture", None).unwrap()];
        assert!(!record_library_refresh(&mut owned, &user, "gog", "old-session", games()));
        assert!(!owned.contains_key("gog"));

        user.accounts.external_store_sessions.insert("gog".into(), "new-session".into());
        assert!(record_library_refresh(&mut owned, &user, "gog", "new-session", games()));
        assert!(!record_library_refresh(&mut owned, &user, "gog", "old-session", Vec::new()));
        assert_eq!(owned["gog"][0].source_id, "123");
    }

    #[test]
    fn gog_manifest_allows_the_official_per_title_cdn_only() {
        let digest = "0133456789abcdef0123456789abcdef";
        assert!(gog_manifest_url(&format!("https://gog-cdn-fastly-cp77.gog.com/content-system/{digest}")).is_some());
        assert!(gog_manifest_url(&format!("https://gog-cdn-fastly.gog.com/content-system/{digest}")).is_some());
        for host in ["gog-cdn-fastly.gog.com.example", "user@gog-cdn-fastly.gog.com", "api.gog.com"] {
            assert!(gog_manifest_url(&format!("https://{host}/content-system/{digest}")).is_none());
        }
        assert!(gog_manifest_url(&format!("https://gog-cdn-fastly.gog.com/content-system/{digest}?x=1")).is_none());
    }

    #[test]
    fn gog_only_reports_unlocks_confirmed_by_dates_and_hides_locked_secrets() {
        let (_, complete) = gog_achievement(&json!({
            "achievement_key":"done", "name":"First mission", "description":"Finish a mission",
            "date_unlocked":"2026-10-28T12:34:56.1234567Z",
            "image_url_unlocked":"https://images.gog-statics.com/award.png", "rarity":32.4
        })).unwrap();
        assert!(complete.unlocked && complete.icon.is_some());
        assert_eq!(complete.unlocked_at, Some(1793190896));
        // The shape GOG's own service answers with.
        assert_eq!(gog_unlock_date("2026-10-28T12:34:56+0000"), Some(1793190896));
        assert_eq!(gog_unlock_date("2026-10-28T14:34:56+0200"), Some(1793190896));
        assert_eq!(gog_unlock_date("2026-10-28T12:34:56"), None);
        let (_, site) = gog_achievement(&json!({"achievement_key":"site", "date_unlocked":"2026-10-28T12:34:56+0000"})).unwrap();
        assert!(site.unlocked);
        let (_, hidden) = gog_achievement(&json!({
            "achievement_key":"hidden", "name":"Do not show", "visible":false,
            "date_unlocked":"unknown", "image_url_unlocked":"https://images.gog-statics.com/secret.png"
        })).unwrap();
        assert!(hidden.secret && !hidden.unlocked && hidden.name.is_empty() && hidden.icon.is_none());
    }

    #[test]
    fn epic_uses_exact_app_ids_without_ambiguous_namespace() {
        let game = Game::new("epic", "GameApp", "Display name", Launch::Uri {
            uri: "com.epicgames.launcher://apps/sandbox-123%3AItem%3AGameApp?action=launch&silent=true".into(),
        });
        assert_eq!(epic_launch_namespace(&game).as_deref(), Some("sandbox-123"));
        let entries = json!([
            {"appName":"gameapp","namespace":"other"},
            {"appName":"GameApp","namespace":"exact"},
            {"appName":"GameApp","namespace":"exact"}
        ]);
        assert_eq!(epic_asset_namespace(&entries, "GameApp").unwrap(), "exact");
        assert_eq!(epic_asset_namespace(&entries, "Game"), Err(epic::ReadError::MissingCatalog));
        assert_eq!(epic_asset_namespace(&json!([
            {"appName":"GameApp","namespace":"one"},{"appName":"GameApp","namespace":"two"}
        ]), "GameApp"), Err(epic::ReadError::MissingCatalog));
        assert_eq!(epic_asset_namespace(&json!({}), "GameApp"), Err(epic::ReadError::Unavailable));
        assert_eq!(epic_progress_error(epic::ReadError::MissingCatalog).message(), EPIC_CATALOG_REQUIRED);
        assert!(epic_progress_error(epic::ReadError::MissingCatalog).is(Code::EpicCatalogMissing));
    }
}
