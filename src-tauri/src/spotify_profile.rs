use std::{
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tauri::Manager;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::{Client, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[cfg(windows)]
#[path = "spotify_home.rs"]
mod home;

const REDIRECT: &str = "http://127.0.0.1:43821/callback";
const PLAYBACK_REDIRECT: &str = "http://127.0.0.1:8898/login";
const SCOPES: &str = "user-library-read user-follow-read user-read-recently-played playlist-read-private playlist-read-collaborative";
const API: &str = "https://api.spotify.com/v1";
const ACCOUNT: &str = "https://accounts.spotify.com";

#[derive(Clone, Default, Serialize, Deserialize)]
struct Grant {
    client_id: String,
    refresh_token: String,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
}

#[derive(Default)]
struct Account {
    grant: Grant,
    access: Option<(String, Instant)>,
    generation: u64,
    pending: bool,
    error: Option<&'static str>,
}

#[derive(Clone)]
pub struct SpotifyProfile {
    account: Arc<Mutex<Account>>,
    refresh: Arc<tokio::sync::Mutex<()>>,
    #[cfg(windows)]
    home_cache: Arc<tokio::sync::Mutex<Option<HomeCache>>>,
    path: PathBuf,
    client: Client,
}

#[cfg(windows)]
struct HomeCache {
    generation: u64,
    session_id: String,
    username: String,
    fetched: Instant,
    shelves: Value,
}

#[derive(Serialize)]
pub struct ProfileStatus {
    configured: bool,
    linked: bool,
    pending: bool,
    error: Option<&'static str>,
}

impl SpotifyProfile {
    pub fn new(dir: &Path) -> Self {
        let path = dir.join("spotify-profile.bin");
        let mut grant: Grant = std::fs::read(&path).ok().and_then(|bytes| crate::store::secret::unprotect(&bytes))
            .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        if grant.client_id.is_empty() {
            if let Some(id) = option_env!("ASTER_SPOTIFY_CLIENT_ID").filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())) {
                grant.client_id = id.to_owned();
            }
        }
        Self {
            account: Arc::new(Mutex::new(Account { grant, ..Account::default() })),
            refresh: Arc::new(tokio::sync::Mutex::new(())),
            #[cfg(windows)]
            home_cache: Arc::default(),
            path,
            client: Client::builder().timeout(Duration::from_secs(12))
                .redirect(reqwest::redirect::Policy::none()).user_agent("Aster").build().unwrap_or_default(),
        }
    }

    fn status(&self) -> ProfileStatus {
        let account = self.account.lock().unwrap();
        ProfileStatus {
            configured: !account.grant.client_id.is_empty(),
            linked: !account.grant.refresh_token.is_empty(),
            pending: account.pending,
            error: account.error,
        }
    }

    fn store(&self, grant: &Grant) -> Result<(), &'static str> {
        let bytes = serde_json::to_vec(grant).map_err(|_| "spotify-profile-save")?;
        let encrypted = crate::store::secret::protect(&bytes).ok_or("spotify-profile-save")?;
        let tmp = self.path.with_extension("bin.tmp");
        std::fs::write(&tmp, encrypted).and_then(|()| std::fs::rename(&tmp, &self.path))
            .map_err(|_| "spotify-profile-save")
    }

    async fn exchange(&self, form: &[(&str, &str)]) -> Result<Token, &'static str> {
        let response = self.client.post(format!("{ACCOUNT}/api/token")).form(form).send().await
            .map_err(|_| "spotify-profile-unavailable")?;
        if matches!(response.status(), StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED) {
            return Err("spotify-profile-authorization");
        }
        response.error_for_status().map_err(|_| "spotify-profile-unavailable")?.json().await
            .map_err(|_| "spotify-profile-unavailable")
    }

    async fn access(&self) -> Result<(u64, String), &'static str> {
        let _refresh = self.refresh.lock().await;
        let (generation, grant) = {
            let account = self.account.lock().unwrap();
            if let Some((token, _)) = account.access.as_ref().filter(|(_, expires)| *expires > Instant::now()) {
                return Ok((account.generation, token.clone()));
            }
            if account.grant.refresh_token.is_empty() { return Err("spotify-profile-link"); }
            (account.generation, account.grant.clone())
        };
        let token = self.exchange(&[
            ("grant_type", "refresh_token"), ("client_id", &grant.client_id), ("refresh_token", &grant.refresh_token),
        ]).await;
        let mut account = self.account.lock().unwrap();
        if account.generation != generation { return Err("spotify-profile-link"); }
        let token = match token {
            Err("spotify-profile-authorization") => {
                let disconnected = Grant { client_id: grant.client_id, refresh_token: String::new() };
                self.store(&disconnected)?;
                account.grant = disconnected;
                return Err("spotify-profile-link");
            }
            result => result?,
        };
        if let Some(refresh_token) = token.refresh_token {
            let rotated = Grant { refresh_token, ..grant };
            self.store(&rotated)?;
            account.grant = rotated;
        }
        account.access = Some((token.access_token.clone(), expires(token.expires_in)));
        Ok((generation, token.access_token))
    }

    async fn get(&self, path: &str, params: &[(&str, &str)]) -> Result<Value, &'static str> {
        let url = Url::parse_with_params(&format!("{API}{path}"), params).map_err(|_| "spotify-profile-unavailable")?;
        let (generation, token) = self.access().await?;
        let response = self.client.get(url).bearer_auth(token).send().await
            .map_err(|_| "spotify-profile-unavailable")?;
        match response.status() {
            StatusCode::TOO_MANY_REQUESTS => return Err("spotify-profile-rate"),
            StatusCode::FORBIDDEN => return Err("spotify-profile-forbidden"),
            StatusCode::UNAUTHORIZED => return Err("spotify-profile-authorization"),
            _ => {}
        }
        let value = response.error_for_status().map_err(|_| "spotify-profile-unavailable")?
            .json::<Value>().await.map_err(|_| "spotify-profile-unavailable")?;
        if self.account.lock().unwrap().generation != generation { return Err("spotify-profile-link"); }
        Ok(value)
    }

    async fn browse(&self, request: Browse) -> Result<Value, &'static str> {
        // Saved tracks have no upper limit: a long library is read to its end.
        let offset = request.offset.unwrap_or_default().min(1_000_000).to_string();
        let query = request.query.as_deref().unwrap_or_default().trim();
        let id = request.id.as_deref().unwrap_or_default();
        let params = [("limit", "50"), ("offset", offset.as_str())];
        match request.kind.as_str() {
            "recent" => self.get("/me/player/recently-played", &[("limit","50")]).await,
            "tracks" => self.get("/me/tracks", &params).await,
            "albums" => self.get("/me/albums", &params).await,
            "playlists" => self.get("/me/playlists", &params).await,
            "artists" => {
                let mut params = vec![("type", "artist"), ("limit", "50")];
                if let Some(after) = request.after.as_deref().filter(|value| valid_id(value)) {
                    params.push(("after", after));
                }
                self.get("/me/following", &params).await
            }
            "search" if !query.is_empty() && query.chars().count() <= 160 => {
                self.get("/search", &[("q", query), ("type", "track,album,artist,playlist"), ("limit", "10"), ("offset", &offset)]).await
            }
            "album" if valid_id(id) => self.get(&format!("/albums/{id}"), &[]).await,
            "artist-albums" if valid_id(id) => self.get(&format!("/artists/{id}/albums"), &params).await,
            "album-tracks" if valid_id(id) => self.get(&format!("/albums/{id}/tracks"), &params).await,
            "playlist" if valid_id(id) => self.get(&format!("/playlists/{id}/items"), &params).await,
            "artist" if valid_id(id) => {
                let artist = format!("/artists/{id}");
                let works = format!("{artist}/albums");
                let top = format!("{artist}/top-tracks");
                let (metadata, albums, popular) = tokio::join!(
                    self.get(&artist, &[]), self.get(&works, &params), self.get(&top, &[]),
                );
                Ok(json!({ "artist": metadata?, "albums": albums.ok(), "popular": popular.ok() }))
            }
            _ => Err("spotify-profile-unavailable"),
        }
    }
}

#[derive(Deserialize)]
pub struct Browse {
    kind: String,
    query: Option<String>,
    id: Option<String>,
    offset: Option<u32>,
    after: Option<String>,
}

fn expires(seconds: u64) -> Instant {
    Instant::now() + Duration::from_secs(seconds.min(86400).saturating_sub(45))
}

fn valid_id(value: &str) -> bool {
    value.len() == 22 && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn random() -> Result<String, &'static str> {
    use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut bytes = [0; 32];
    let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), 32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status == 0 { Ok(URL_SAFE_NO_PAD.encode(bytes)) } else { Err("spotify-profile-authorization") }
}

fn callback_target(target: &str, state: &str, redirect: &str) -> Option<Result<String, &'static str>> {
    let redirect = Url::parse(redirect).ok()?;
    let (path, query) = target.split_once('?')?;
    if path != redirect.path() { return None; }
    let mut url = redirect;
    url.set_query(Some(query));
    let mut params = url.query_pairs();
    if params.find(|(key, _)| key == "state")?.1 != state { return None; }
    Some(url.query_pairs().find(|(key, value)| key == "code" && !value.is_empty() && value.len() < 3072)
        .map(|(_, code)| code.into_owned()).ok_or("spotify-profile-authorization"))
}

fn wait_for_code(listener: TcpListener, state: &str, redirect: &str, open: impl Fn() -> bool) -> Result<String, &'static str> {
    listener.set_nonblocking(true).map_err(|_| "spotify-profile-callback")?;
    let until = Instant::now() + Duration::from_secs(180);
    while Instant::now() < until && open() {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let mut data = [0; 8192];
                let mut request = Vec::new();
                while request.len() < data.len() && !request.ends_with(b"\r\n\r\n") {
                    let Ok(length) = stream.read(&mut data[..1024]) else { break };
                    if length == 0 { break; }
                    request.extend_from_slice(&data[..length]);
                    if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") { break; }
                }
                let callback = std::str::from_utf8(&request).ok().and_then(|request| {
                    let parts: Vec<_> = request.lines().next()?.split_ascii_whitespace().collect();
                    if parts.len() != 3 || parts[0] != "GET" { return None; }
                    callback_target(parts[1], state, redirect)
                });
                let (status, body) = match &callback {
                    Some(Ok(_)) => ("200 OK", "Return to Aster to finish connecting Spotify."),
                    _ => ("400 Bad Request", "Return to Aster to try again."),
                };
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                if let Some(result) = callback { return result; }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(80)),
            Err(_) => return Err("spotify-profile-callback"),
        }
    }
    Err("spotify-profile-authorization")
}

#[tauri::command]
pub fn spotify_profile_status(profile: tauri::State<'_, SpotifyProfile>) -> ProfileStatus {
    profile.status()
}

#[tauri::command]
pub async fn spotify_profile_link(app: tauri::AppHandle, profile: tauri::State<'_, SpotifyProfile>, receiver: tauri::State<'_, crate::spotify_connect::SpotifyConnect>, client_id: String, playback: Option<bool>) -> Result<(), &'static str> {
    let mut account = profile.account.lock().unwrap();
    if account.pending { return Ok(()); }
    let playback = playback.unwrap_or(false);
    let input = client_id.trim();
    let client_id = if playback { librespot::core::config::SessionConfig::default().client_id } else if input.is_empty() { account.grant.client_id.clone() } else { input.to_owned() };
    if client_id.len() != 32 || !client_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("spotify-profile-client");
    }
    let (redirect, port) = if playback { (PLAYBACK_REDIRECT, 8898) } else { (REDIRECT, 43821) };
    // Spotify answers only at the address it knows, so the port cannot change: say that it is taken.
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|error| {
        crate::log::warn(&format!("spotify: port {port} for the sign-in reply is not free ({:?})", error.kind()));
        "spotify-port-busy"
    })?;
    let state = random()?;
    let verifier = random()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let url = Url::parse_with_params(&format!("{ACCOUNT}/authorize"), &[
        ("response_type", "code"), ("client_id", &client_id), ("scope", if playback { "streaming" } else { SCOPES }),
        ("redirect_uri", redirect), ("code_challenge_method", "S256"), ("code_challenge", &challenge), ("state", &state),
    ]).map_err(|_| "spotify-profile-authorization")?;
    crate::spotify_web::account_window(&app, crate::spotify_web::OAUTH, url).map_err(|_| "spotify-profile-authorization")?;
    account.pending = true;
    account.error = None;
    drop(account);

    let profile = profile.inner().clone();
    let receiver = receiver.inner().clone();
    tauri::async_runtime::spawn(async move {
        let result = async {
            let host = app.clone();
            let code = tauri::async_runtime::spawn_blocking(move || wait_for_code(listener, &state, redirect, || host.get_webview_window(crate::spotify_web::OAUTH).is_some()))
                .await.map_err(|_| "spotify-profile-callback")??;
            if let Some(login) = app.get_webview_window(crate::spotify_web::OAUTH) { let _ = login.close(); }
            let token = profile.exchange(&[
                ("grant_type", "authorization_code"), ("client_id", &client_id),
                ("code", &code), ("redirect_uri", redirect), ("code_verifier", &verifier),
            ]).await?;
            if playback {
                receiver.authorize_playback(client_id, token.access_token).await?;
                crate::spotify_web::remember_browser_link(&app)?;
                return Ok(());
            }
            let refresh_token = token.refresh_token.ok_or("spotify-profile-authorization")?;
            let grant = Grant { client_id, refresh_token };
            let mut account = profile.account.lock().unwrap();
            profile.store(&grant)?;
            account.generation += 1;
            account.grant = grant;
            account.access = Some((token.access_token, expires(token.expires_in)));
            Ok::<_, &'static str>(())
        }.await;
        let mut account = profile.account.lock().unwrap();
        if let Some(login) = app.get_webview_window(crate::spotify_web::OAUTH) { let _ = login.close(); }
        account.error = result.err();
        account.pending = false;
    });
    Ok(())
}

#[tauri::command]
pub fn spotify_profile_unlink(profile: tauri::State<'_, SpotifyProfile>) -> Result<(), &'static str> {
    let mut account = profile.account.lock().unwrap();
    if account.pending { return Err("spotify-profile-authorization"); }
    let grant = Grant { client_id: account.grant.client_id.clone(), refresh_token: String::new() };
    profile.store(&grant)?;
    let generation = account.generation + 1;
    *account = Account { grant, generation, ..Account::default() };
    Ok(())
}

#[tauri::command]
pub async fn spotify_profile_browse(profile: tauri::State<'_, SpotifyProfile>, request: Browse) -> Result<Value, &'static str> {
    profile.browse(request).await
}

#[cfg(windows)]
#[tauri::command]
pub async fn spotify_profile_home(profile: tauri::State<'_, SpotifyProfile>, receiver: tauri::State<'_, crate::spotify_connect::SpotifyConnect>, timezone: String) -> Result<Value, &'static str> {
    let mut cache = profile.home_cache.lock().await;
    let (generation, token) = profile.access().await?;
    let session = receiver.home_session().ok_or("spotify-home-session")?;
    let session_id = session.session_id();
    let username = session.username();
    if let Some(entry) = cache.as_ref().filter(|entry| {
        entry.generation == generation && entry.session_id == session_id && entry.username == username
            && entry.fetched.elapsed() < Duration::from_secs(600)
    }) {
        return Ok(entry.shelves.clone());
    }
    let identity = profile.get("/me", &[]).await?;
    if identity.get("id").and_then(Value::as_str) != Some(username.as_str()) {
        return Err("spotify-home-account");
    }
    let shelves = tokio::time::timeout(Duration::from_secs(60), home::load(&profile.client, &session, &token, &timezone))
        .await.map_err(|_| "spotify-home-timeout")??;
    let same_receiver = receiver.home_session().is_some_and(|active| active.session_id() == session_id && active.username() == username);
    if profile.account.lock().unwrap().generation != generation || !same_receiver {
        return Err("spotify-home-account");
    }
    if shelves["partial"] != true {
        *cache = Some(HomeCache { generation, session_id, username, fetched: Instant::now(), shelves: shelves.clone() });
    }
    Ok(shelves)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_needs_expected_route_and_state() {
        assert_eq!(callback_target("/login?state=right&code=abc", "right", PLAYBACK_REDIRECT), Some(Ok("abc".into())));
        assert!(callback_target("/callback?state=right&code=abc", "right", PLAYBACK_REDIRECT).is_none());
        assert!(callback_target("/callback?state=wrong&code=abc", "right", REDIRECT).is_none());
        assert!(callback_target("/other?state=right&code=abc", "right", REDIRECT).is_none());
        assert_eq!(callback_target("/callback?state=right&code=A%2BB", "right", REDIRECT), Some(Ok("A+B".into())));
        assert_eq!(callback_target("/callback?state=right&error=access_denied", "right", REDIRECT), Some(Err("spotify-profile-authorization")));
    }
}

#[cfg(test)]
mod native_playback_live {
    use super::*;
    #[test]
    #[ignore = "requires Spotify account authorization and a Windows audio device"]
    fn authorized_native_audio() {
        let consent = std::env::var_os("ASTER_SPOTIFY_TEST_CONSENT");
        let target = std::env::var_os("ASTER_SPOTIFY_TEST_PROFILE").expect("authorized profile");
        tauri::async_runtime::block_on(async {
            let dir = PathBuf::from(target);
            let receiver = crate::spotify_connect::SpotifyConnect::new(dir.clone());
            if let Some(consent) = consent {
                let profile = SpotifyProfile::new(&dir);
                let client = librespot::core::config::SessionConfig::default().client_id;
                let state = random().unwrap();
                let verifier = random().unwrap();
                let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
                let listener = TcpListener::bind(("127.0.0.1",8898)).unwrap();
                let url = Url::parse_with_params("https://accounts.spotify.com/authorize",&[
                    ("response_type","code"),("client_id",&client),("scope","streaming"),
                    ("redirect_uri",PLAYBACK_REDIRECT),("code_challenge_method","S256"),("code_challenge",&challenge),("state",&state),
                ]).unwrap();
                let mut browser=std::process::Command::new(consent).arg(url.as_str()).spawn().unwrap();
                eprintln!("Waiting for Spotify authorization in Aster");
                let result=tauri::async_runtime::spawn_blocking(move || {
                    let result=wait_for_code(listener,&state,PLAYBACK_REDIRECT,||true);
                    let _=browser.kill(); let _=browser.wait();result
                }).await.unwrap().expect("authorization callback");
                let token=profile.exchange(&[("grant_type","authorization_code"),("client_id",&client),("code",&result),("redirect_uri",PLAYBACK_REDIRECT),("code_verifier",&verifier)]).await.expect("token exchange");
                receiver.authorize_playback(client,token.access_token).await.expect("native receiver registration");
            } else {
                receiver.restore();
                let mut ready = false;
                for _ in 0..160 {
                    let status = serde_json::to_value(receiver.status()).unwrap();
                    if status["state"] == "connected" { ready = true; break; }
                    if status["state"] == "error" { break; }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                assert!(ready, "saved Spotify receiver did not register");
            }
            eprintln!("Native receiver registered");
            receiver.play_catalog(vec!["spotify:track:4cOdK2wGLETKBW3PvgPWqT".into()],0,None).await.expect("native playback");
            let mut sampled=false;
            for _ in 0..90 {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let levels=serde_json::to_value(receiver.playback_levels()).unwrap();
                if levels["energy"].as_f64().unwrap_or(0.)>0. && receiver.media(None,false).unwrap().is_some_and(|m|m.playing&&m.elapsed>1.) {sampled=true;break;}
            }
            let _=receiver.media(Some("pause"),false);
            receiver.stop();
            assert!(sampled,"no decoded audio or track progression");
            eprintln!("PASS native decoded PCM and track progressed; playback stopped");
        });
    }
}
