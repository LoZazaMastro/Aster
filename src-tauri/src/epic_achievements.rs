//! Read the definitions and the linked player's progress from the Epic Games Store.
use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

use reqwest::{header::{HeaderMap, RETRY_AFTER}, Client, StatusCode, Url};
use serde_json::{json, Value};

use crate::{accounts::parse_iso, failure::Code, model::Achievement};

pub(super) const UNAVAILABLE: &str = "Epic achievements are temporarily unavailable";
/// Legacy hidden WebView profile, retained for account disconnection cleanup.
pub(super) const PROFILE: &str = "epic-store-achievements";
const STORE_GRAPHQL: &str = "https://store.epicgames.com/graphql";
const ACHIEVEMENTS_AGENT: &str = "EpicGamesLauncher/15.17.1-35104619+++Portal+Release-Live";
const RESPONSE_LIMIT: usize = 6 * 1024 * 1024;
const MAX_ACHIEVEMENTS: usize = 2000;
/// Shorter than the in-game check (30 s), so an unlock reaches the notice at the next check.
const LIST_TTL: Duration = Duration::from_secs(25);
const PUBLIC_LIST_TTL: Duration = Duration::from_secs(300);
static PUBLIC_CLIENT: OnceLock<Option<Client>> = OnceLock::new();
static PUBLIC_LISTS: OnceLock<Mutex<HashMap<String, (Instant, Vec<Achievement>)>>> = OnceLock::new();

/// Shown when the store denies access to achievements.
pub(super) const BLOCKED: &str = "The Epic Games Store refused the request for achievements. Try again later.";
pub(super) const PROGRESS_UNAVAILABLE: &str = "Epic player progress is temporarily unavailable.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ReadError {
    SessionRejected,
    Unavailable,
    Blocked,
    Challenge,
    RateLimited(Option<Duration>),
    ServiceUnavailable(Option<Duration>),
    TimedOut,
    MissingCatalog,
}

impl ReadError {
    /// The code the log and the achievement page share for this reason.
    pub(super) fn code(self) -> Code {
        match self {
            Self::MissingCatalog => Code::EpicCatalogMissing,
            Self::SessionRejected | Self::Blocked => Code::EpicAchievementsRefused,
            _ => Code::EpicAchievementsUnavailable,
        }
    }

    fn host_delay(self) -> Option<Duration> {
        let delay = match self {
            // The first pause; it grows when the challenge comes back (Backoff).
            Self::Challenge => Backoff::FIRST,
            Self::RateLimited(delay) => delay.unwrap_or(Duration::from_secs(90)),
            Self::ServiceUnavailable(delay) => delay.unwrap_or(Duration::from_secs(60)),
            _ => return None,
        };
        Some(delay.max(Duration::from_secs(30)))
    }

    fn title_delay(self) -> Option<Duration> {
        match self {
            Self::Blocked => Some(Duration::from_secs(120)),
            Self::Unavailable | Self::TimedOut => Some(Duration::from_secs(60)),
            _ => None,
        }
    }
}

const DEFINITIONS: &str = "query Achievement($sandboxId: String!, $locale: String!) {
  Achievement {
    productAchievementsRecordBySandbox(sandboxId: $sandboxId, locale: $locale) {
      totalAchievements
      achievements { achievement {
        name hidden unlockedDisplayName lockedDisplayName
        unlockedDescription lockedDescription unlockedIconLink lockedIconLink rarity { percent }
      } }
    }
  }
}";

const PROGRESS: &str = "query PlayerAchievement($epicAccountId: String!, $sandboxId: String!) {
  PlayerAchievement {
    playerAchievementGameRecordsBySandbox(epicAccountId: $epicAccountId, sandboxId: $sandboxId) {
      records { totalUnlocked playerAchievements { playerAchievement { unlocked unlockDate achievementName } } }
    }
  }
}";

type ListKey = (String, String, String);
type ListResult = Result<PrivateProgress, ReadError>;

#[derive(Clone)]
pub(crate) struct EpicAchievementRow {
    pub(crate) id: String,
    pub(crate) item: Achievement,
}

#[derive(Clone, Default)]
pub(super) struct PrivateProgress {
    pub(super) rows: Vec<EpicAchievementRow>,
    pub(super) complete: bool,
}

#[derive(Default)]
struct PrivateCache {
    generation: u64,
    cooldown: Option<(Instant, ReadError)>,
    lists: HashMap<ListKey, (Instant, ListResult)>,
}

impl PrivateCache {
    fn ready(&self, key: &ListKey) -> Option<ListResult> {
        let now = Instant::now();
        if let Some((_, result)) = self.lists.get(key).filter(|(until, _)| *until > now) {
            return Some(result.clone());
        }
        self.cooldown.filter(|(until, _)| *until > now).map(|(_, error)| Err(error))
    }
}

static PRIVATE_CACHE: OnceLock<Mutex<PrivateCache>> = OnceLock::new();
// The watch and details panel share a request and its result, including a refusal.
static PRIVATE_REQUEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) fn connection_cooldown() -> Option<ReadError> {
    PRIVATE_CACHE.get_or_init(Default::default).lock().unwrap().cooldown
        .filter(|(until, _)| *until > Instant::now()).map(|(_, error)| error)
}

/// The store's language for Aster's interface language.
pub(super) fn locale(language: &str) -> &'static str {
    match language {
        "it" => "it-IT",
        "fr" => "fr-FR",
        "de" => "de-DE",
        "es" => "es-ES",
        "ru" => "ru-RU",
        _ => "en-US",
    }
}

/// The game's achievements with the player's progress. `namespace` is the game's sandbox
/// (its Epic catalog namespace); `account` and `access` are the linked Epic account.
pub(super) async fn list(http: &Client, access: &str, account: &str, namespace: &str, language: &str) -> Result<PrivateProgress, ReadError> {
    private_list(http, access, account, namespace, language).await
}

async fn private_list(http: &Client, access: &str, account: &str, namespace: &str, language: &str) -> ListResult {
    let locale = locale(language);
    let key = (account.to_owned(), namespace.to_owned(), locale.to_owned());
    let cache = PRIVATE_CACHE.get_or_init(Default::default);
    if let Some(result) = cache.lock().unwrap().ready(&key) { return result; }
    let _request = PRIVATE_REQUEST.lock().await;
    let generation = {
        let cache = cache.lock().unwrap();
        if let Some(result) = cache.ready(&key) { return result; }
        cache.generation
    };

    let result = read_private_list(http, access, account, namespace, locale).await;
    let now = Instant::now();
    let mut cache = cache.lock().unwrap();
    if let Err(error) = &result {
        // A challenge that reached this point came from every way Aster has to ask: the host is
        // left alone for a pause that grows each time it happens again.
        let delay = if *error == ReadError::Challenge {
            HOST_CHALLENGED.lock().unwrap().begin(now).or_else(|| error.host_delay())
        } else { error.host_delay() };
        if let Some(delay) = delay {
            // Use a monotonic deadline. A server-supplied duration may overflow the platform clock.
            let until = now.checked_add(delay).unwrap_or(now + Duration::from_secs(24 * 60 * 60));
            cache.cooldown = Some((until, *error));
            if *error == ReadError::Challenge {
                crate::failure::warn(error.code(), &format!("[epic achievements] the store challenged every request: nothing asked for {} minutes", delay.as_secs() / 60));
            }
        }
        crate::log::info(&format!("[epic achievements] Personal progress unavailable ({error:?})"));
    } else {
        HOST_CHALLENGED.lock().unwrap().end();
    }
    if generation != cache.generation { return Err(ReadError::SessionRejected); }
    let ttl = match &result { Ok(_) => Some(LIST_TTL), Err(error) => error.title_delay() };
    if let Some(ttl) = ttl {
        cache.lists.retain(|_, (until, _)| *until > now);
        cache.lists.insert(key, (now + ttl, result.clone()));
    }
    result
}

async fn read_private_list(http: &Client, access: &str, account: &str, namespace: &str, locale: &str) -> ListResult {
    let requests = [
        json!({ "query": DEFINITIONS, "variables": { "sandboxId": namespace, "locale": locale } }),
        json!({ "query": PROGRESS, "variables": { "sandboxId": namespace, "epicAccountId": account } }),
    ];
    let (definitions, progress) = tokio::join!(
        store_query(http, access, &requests[0]),
        store_query(http, access, &requests[1]),
    );
    if let Some(error) = [definitions.as_ref().err(), progress.as_ref().err()].into_iter().flatten()
        .copied().max_by_key(|error| (error.host_delay(), *error == ReadError::Blocked, *error == ReadError::SessionRejected))
    {
        return Err(error);
    }
    let (definitions, progress) = (definitions?, progress?);
    let result = parse_private(&definitions, &progress);
    // Record only the kind of reply. Never include player, game, headers or response data.
    if result.is_err() {
        let reason = if data(&definitions, "/data/Achievement/productAchievementsRecordBySandbox").is_err() {
            "definitions missing or rejected"
        } else if data(&progress, "/data/PlayerAchievement/playerAchievementGameRecordsBySandbox/records").is_err() {
            "player records missing or rejected"
        } else {
            "inconsistent achievement data"
        };
        crate::log::info(&format!("[epic achievements] Store reply: {reason}"));
    }
    result.map_err(|_| ReadError::Unavailable)
}

/// Definitions from a public catalog, keyed only by Epic's public sandbox ID.
pub(super) async fn public_catalog(namespace: &str) -> Result<Vec<Achievement>, &'static str> {
    let lists = PUBLIC_LISTS.get_or_init(Default::default);
    if let Some((_, list)) = lists.lock().unwrap().get(namespace).filter(|(at, _)| at.elapsed() < PUBLIC_LIST_TTL) {
        return Ok(list.clone());
    }
    let client = PUBLIC_CLIENT.get_or_init(|| Client::builder().redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5)).build().ok()).as_ref().ok_or(UNAVAILABLE)?;
    let mut url = Url::parse("https://api.egdata.app/sandboxes/").map_err(|_| UNAVAILABLE)?;
    url.path_segments_mut().map_err(|_| UNAVAILABLE)?.pop_if_empty().push(namespace).push("achievements");
    let mut response = client.get(url).send().await.map_err(|_| UNAVAILABLE)?;
    if !response.status().is_success() { return Err(UNAVAILABLE); }
    let bytes = crate::external_stores::response_bytes(&mut response, RESPONSE_LIMIT).await.map_err(|_| UNAVAILABLE)?;
    let payload: Value = serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
    let list = parse_public_catalog(&payload, namespace)?;
    let mut lists = lists.lock().unwrap();
    lists.retain(|_, (at, _)| at.elapsed() < PUBLIC_LIST_TTL);
    lists.insert(namespace.to_owned(), (Instant::now(), list.clone()));
    Ok(list)
}

fn parse_public_catalog(payload: &Value, namespace: &str) -> Result<Vec<Achievement>, &'static str> {
    let groups = payload.as_array().ok_or(UNAVAILABLE)?;
    let mut groups = groups.iter().map(|group| {
        if group.get("sandboxId").and_then(Value::as_str) != Some(namespace) { return Err(UNAVAILABLE); }
        group.get("achievements").and_then(Value::as_array).map(|rows| (group.get("isBase").and_then(Value::as_bool) == Some(true), rows))
            .ok_or(UNAVAILABLE)
    }).collect::<Result<Vec<_>, _>>()?;
    let count = groups.iter().map(|(_, rows)| rows.len()).sum::<usize>();
    if count == 0 || count > MAX_ACHIEVEMENTS { return Err(UNAVAILABLE); }
    groups.sort_by_key(|(base, _)| !base);
    read_rows(groups.into_iter().flat_map(|(_, rows)| rows), &HashMap::new())
        .map(|rows| rows.into_iter().map(|row| row.item).collect())
}

pub(super) fn connection_generation() -> u64 {
    PRIVATE_CACHE.get_or_init(Default::default).lock().unwrap().generation
}

/// Forgets what was read for the previous account.
pub(super) fn forget() {
    let mut cache = PRIVATE_CACHE.get_or_init(Default::default).lock().unwrap();
    cache.generation = cache.generation.wrapping_add(1);
    cache.lists.clear();
}
fn service_error(error: &Value) -> Option<Value> {
    serde_json::from_str(error.get("serviceResponse")?.as_str()?).ok()
}

fn session_rejected(body: &Value) -> bool {
    let invalid = |value: &Value| value.get("errorCode").and_then(Value::as_str)
        == Some("errors.com.epicgames.common.authentication.token_verification_failed");
    invalid(body) || body.get("errors").and_then(Value::as_array).is_some_and(|errors| {
        errors.iter().any(|error| {
            error.pointer("/extensions/statusCode").and_then(Value::as_u64) == Some(401)
                || matches!(error.pointer("/extensions/code").and_then(Value::as_str), Some("UNAUTHENTICATED" | "INVALID_TOKEN"))
                || service_error(error).as_ref().is_some_and(invalid)
        })
    })
}

fn graphql_denial(body: &Value) -> Option<ReadError> {
    body.get("errors")?.as_array()?.iter().filter_map(|error| {
        match (error.pointer("/extensions/statusCode").and_then(Value::as_u64),
            error.pointer("/extensions/code").and_then(Value::as_str))
        {
            (Some(429), _) | (_, Some("RATE_LIMITED")) => Some(ReadError::RateLimited(None)),
            (Some(503), _) => Some(ReadError::ServiceUnavailable(None)),
            (Some(403), _) | (_, Some("FORBIDDEN" | "PERMISSION_DENIED")) => Some(ReadError::Blocked),
            _ => None,
        }
    }).max_by_key(|error| error.host_delay())
}

fn retry_after(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        return value.parse().ok().map(Duration::from_secs);
    }
    httpdate::parse_http_date(value).ok()?.duration_since(now).ok()
}

fn response_status(status: StatusCode, headers: &HeaderMap) -> Result<(), ReadError> {
    if headers.get("cf-mitigated").is_some_and(|value| value == "challenge") {
        return Err(ReadError::Challenge);
    }
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::UNAUTHORIZED => Err(ReadError::SessionRejected),
        StatusCode::FORBIDDEN if headers.get("www-authenticate").and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("invalid_token")) => Err(ReadError::SessionRejected),
        StatusCode::FORBIDDEN => Err(ReadError::Blocked),
        StatusCode::TOO_MANY_REQUESTS => Err(ReadError::RateLimited(retry_after(headers, SystemTime::now()))),
        StatusCode::SERVICE_UNAVAILABLE => Err(ReadError::ServiceUnavailable(retry_after(headers, SystemTime::now()))),
        _ => Err(ReadError::Unavailable),
    }
}

/// A pause that grows each time it has to start again: 30 minutes, then an hour, up to 8 hours.
/// Kept in memory for the session; a request that goes through ends it.
#[derive(Default)]
struct Backoff { until: Option<Instant>, strikes: u32 }

impl Backoff {
    const FIRST: Duration = Duration::from_secs(30 * 60);
    const LONGEST: Duration = Duration::from_secs(8 * 60 * 60);

    fn active(&self, now: Instant) -> bool { self.until.is_some_and(|until| now < until) }

    /// Starts the pause and tells how long it is. Nothing while one is already running, so two
    /// requests refused together count once.
    fn begin(&mut self, now: Instant) -> Option<Duration> {
        if self.active(now) { return None; }
        let delay = Self::FIRST.saturating_mul(1 << self.strikes.min(8)).min(Self::LONGEST);
        self.strikes = self.strikes.saturating_add(1);
        self.until = Some(now.checked_add(delay).unwrap_or(now));
        Some(delay)
    }

    fn end(&mut self) { *self = Self::default(); }
}

/// Cloudflare challenged Aster's own connection to the store's GraphQL: it is left alone for the
/// pause, and requests go straight through the system's transport, which the store accepts.
static DIRECT_CHALLENGED: Mutex<Backoff> = Mutex::new(Backoff { until: None, strikes: 0 });
/// Both ways were challenged: nothing at all is asked of the host for the pause.
static HOST_CHALLENGED: Mutex<Backoff> = Mutex::new(Backoff { until: None, strikes: 0 });

async fn store_query(http: &Client, access: &str, request: &Value) -> Result<Value, ReadError> {
    // The shared store client is HTTPS-only and never follows redirects. Override its
    // user agent for this endpoint only. Both transports send the same JSON bytes.
    let payload = request.to_string();
    if DIRECT_CHALLENGED.lock().unwrap().active(Instant::now()) {
        return curl_query(access, &payload).await;
    }
    let mut response = http.post(STORE_GRAPHQL).bearer_auth(access)
        .header(reqwest::header::USER_AGENT, ACHIEVEMENTS_AGENT)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(payload.clone()).send().await
        .map_err(|error| if error.is_timeout() { ReadError::TimedOut } else { ReadError::Unavailable })?;
    if let Err(mut error) = response_status(response.status(), response.headers()) {
        let status = response.status();
        if error == ReadError::Blocked {
            if let Ok(bytes) = crate::external_stores::response_bytes(&mut response, 8192).await {
                error = refusal(&bytes);
            }
        }
        if error == ReadError::Challenge {
            // One line when the pause starts, not one per request: this used to be written twice
            // every half minute for as long as a game ran.
            if let Some(pause) = DIRECT_CHALLENGED.lock().unwrap().begin(Instant::now()) {
                crate::failure::warn(error.code(), &format!("[epic achievements] Store GraphQL HTTP {} (Challenge): direct requests paused for {} minutes",
                    status.as_u16(), pause.as_secs() / 60));
            }
        } else {
            crate::failure::warn(error.code(), &format!("[epic achievements] Store GraphQL HTTP {} ({error:?})", status.as_u16()));
        }
        return after_http_error(status, error, || curl_query(access, &payload)).await;
    }
    DIRECT_CHALLENGED.lock().unwrap().end();
    let bytes = crate::external_stores::response_bytes(&mut response, RESPONSE_LIMIT).await
        .map_err(|_| ReadError::Unavailable)?;
    graphql_body(&bytes)
}

fn refusal(body: &[u8]) -> ReadError {
    if serde_json::from_slice(body).is_ok_and(|value| session_rejected(&value)) {
        ReadError::SessionRejected
    } else {
        ReadError::Blocked
    }
}

fn graphql_body(bytes: &[u8]) -> Result<Value, ReadError> {
    let body = serde_json::from_slice(bytes).map_err(|_| ReadError::Unavailable)?;
    match graphql_denial(&body) {
        Some(error) if error.host_delay().is_some() => Err(error),
        _ if session_rejected(&body) => Err(ReadError::SessionRejected),
        Some(error) => Err(error),
        None => Ok(body),
    }
}

async fn after_http_error<F: std::future::Future<Output = Result<Value, ReadError>>>(
    status: StatusCode, error: ReadError, retry: impl FnOnce() -> F,
) -> Result<Value, ReadError> {
    if status != StatusCode::FORBIDDEN { return Err(error); }
    // Preserve the original backoff if the system transport is unavailable.
    match retry().await {
        Err(ReadError::Unavailable | ReadError::TimedOut) => Err(error),
        result => result,
    }
}

#[cfg(not(windows))]
async fn curl_query(_: &str, _: &str) -> Result<Value, ReadError> {
    Err(ReadError::Unavailable)
}

#[cfg(any(windows, test))]
fn curl_config(access: &str, payload: &str) -> Result<String, ReadError> {
    if access.is_empty() || access.len() > 8192 || !access.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(ReadError::SessionRejected);
    }
    // Both strings are ASCII here. JSON quoting escapes the same quotes, backslashes
    // and line breaks as curl config. Never interpolate data into a command line.
    Ok(format!(
        "url = \"{STORE_GRAPHQL}\"\nrequest = \"POST\"\nuser-agent = \"{ACHIEVEMENTS_AGENT}\"\n\
         header = \"Accept: application/json\"\nheader = \"Content-Type: application/json\"\n\
         header = {}\ndata-binary = {}\n",
        json!(format!("Authorization: Bearer {access}")), json!(payload)
    ))
}

#[cfg(windows)]
async fn curl_query(access: &str, payload: &str) -> Result<Value, ReadError> {
    use std::{ffi::OsString, fs::OpenOptions, os::windows::{ffi::OsStringExt, fs::{MetadataExt, OpenOptionsExt}}, path::PathBuf, process::Stdio};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use windows_sys::Win32::{Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ},
        System::SystemInformation::GetSystemDirectoryW};

    let config = curl_config(access, payload)?;
    let mut dir = [0u16; 512];
    let len = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
    if len == 0 || len >= dir.len() { return Err(ReadError::Unavailable); }
    let exe = PathBuf::from(OsString::from_wide(&dir[..len])).join("curl.exe");
    let io_error = |_| ReadError::Unavailable;
    let pin = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(&exe).map_err(io_error)?;
    let metadata = pin.metadata().map_err(io_error)?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(ReadError::Unavailable);
    }

    // Disable curlrc before reading options. Pass even the URL through stdin, with no
    // redirect following, no inherited cookies and no diagnostic stream in the log.
    let mut child = tokio::process::Command::new(exe)
        .args(["--disable", "--silent", "--proto", "=https", "--max-time", "20",
            "--max-filesize", &RESPONSE_LIMIT.to_string(), "--write-out",
            "\n%{http_code}\n%header{cf-mitigated}\n%header{retry-after}\n%header{www-authenticate}", "--config", "-"])
        .creation_flags(0x08000000).kill_on_drop(true)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().map_err(io_error)?;
    drop(pin);
    tokio::time::timeout(Duration::from_secs(25), async {
        let mut stdin = child.stdin.take().ok_or(ReadError::Unavailable)?;
        stdin.write_all(config.as_bytes()).await.map_err(io_error)?;
        drop(stdin);
        let mut output = Vec::new();
        const LIMIT: usize = RESPONSE_LIMIT + 8192;
        child.stdout.take().ok_or(ReadError::Unavailable)?.take((LIMIT + 1) as u64)
            .read_to_end(&mut output).await.map_err(io_error)?;
        if output.len() > LIMIT { return Err(ReadError::Unavailable); }
        match child.wait().await.map_err(io_error)?.code() {
            Some(0) => curl_response(&output),
            Some(28) => Err(ReadError::TimedOut),
            _ => Err(ReadError::Unavailable),
        }
    }).await.map_err(|_| ReadError::TimedOut)?
}

#[cfg(any(windows, test))]
fn curl_response(output: &[u8]) -> Result<Value, ReadError> {
    let mut parts = output.rsplitn(5, |b| *b == b'\n');
    let mut headers = HeaderMap::new();
    for key in ["www-authenticate", "retry-after", "cf-mitigated"] {
        let raw = parts.next().ok_or(ReadError::Unavailable)?;
        if !raw.is_empty() {
            headers.insert(key, reqwest::header::HeaderValue::from_bytes(raw).map_err(|_| ReadError::Unavailable)?);
        }
    }
    let status = StatusCode::from_bytes(parts.next().ok_or(ReadError::Unavailable)?).map_err(|_| ReadError::Unavailable)?;
    let body = parts.next().filter(|body| body.len() <= RESPONSE_LIMIT).ok_or(ReadError::Unavailable)?;
    if let Err(mut error) = response_status(status, &headers) {
        if error == ReadError::Blocked { error = refusal(body); }
        crate::failure::warn(error.code(), &format!("[epic achievements] Store GraphQL HTTP {} via curl ({error:?})", status.as_u16()));
        return Err(error);
    }
    graphql_body(body)
}


/// The response's data at `path`; GraphQL errors make it unavailable.
fn data<'a>(body: &'a Value, path: &str) -> Result<&'a Value, &'static str> {
    if body.get("errors").is_some_and(|errors| !errors.is_null() && errors.as_array().is_none_or(|list| !list.is_empty())) {
        return Err(UNAVAILABLE);
    }
    body.pointer(path).ok_or(UNAVAILABLE)
}

/// Epic answers "not found" for a sandbox that has no achievements at all.
fn no_achievements(body: &Value) -> bool {
    let Some(errors) = body.get("errors").and_then(Value::as_array) else { return false };
    body.pointer("/data/Achievement/productAchievementsRecordBySandbox").is_none_or(Value::is_null)
        && !errors.is_empty() && errors.iter().all(|error| {
            let status = service_error(error)
                .and_then(|response| response.get("numericErrorCode").or(response.get("status")).and_then(Value::as_u64));
            let message = error.get("message").and_then(Value::as_str).unwrap_or_default().to_ascii_lowercase();
            status == Some(404) || error.pointer("/extensions/statusCode").and_then(Value::as_u64) == Some(404)
                || message.contains("not found") || message.contains("not_found")
        })
}

fn text(value: &Value, field: &str, limit: usize) -> Option<String> {
    let value = value.get(field)?.as_str()?.trim();
    if value.is_empty() || value.chars().any(|ch| ch.is_control() && !ch.is_whitespace()) { return None; }
    Some(value.chars().take(limit).collect())
}

/// Achievement art served by Epic over HTTPS.
pub(super) fn icon(value: Option<&str>) -> Option<String> {
    let url = Url::parse(value?.trim()).ok()?;
    let host = url.host_str()?;
    let epic = [".epicgames.com", ".unrealengine.com", ".epicgames.dev"].iter().any(|domain| host.ends_with(domain));
    if url.scheme() != "https" || url.port().is_some() || !url.username().is_empty() || url.password().is_some() || !epic {
        return None;
    }
    Some(url.into())
}

/// Seconds since 1970 for an RFC 3339 time (`Z` or `±HH:MM`), between 2001 and 3000.
pub(super) fn unlock_date(value: &str) -> Option<i64> {
    let value = value.trim();
    if !value.is_ascii() || value.len() < 20 || value.len() > 40 { return None; }
    let (stamp, offset) = if let Some(stamp) = value.strip_suffix('Z').or_else(|| value.strip_suffix('z')) {
        (stamp, 0)
    } else {
        let split = value.len() - 6;
        let (stamp, zone) = value.split_at(split);
        let sign = match zone.as_bytes()[0] { b'+' => 1, b'-' => -1, _ => return None };
        let (hours, minutes) = zone[1..].split_once(':')?;
        if hours.len() != 2 || minutes.len() != 2 { return None; }
        let (hours, minutes) = (hours.parse::<i64>().ok()?, minutes.parse::<i64>().ok()?);
        if hours > 23 || minutes > 59 { return None; }
        (stamp, sign * (hours * 3600 + minutes * 60))
    };
    let bytes = stamp.as_bytes();
    let shape = b"0000-00-00T00:00:00";
    if bytes.len() < shape.len() || !bytes.iter().zip(shape).all(|(byte, expected)|
        if *expected == b'0' { byte.is_ascii_digit() } else { byte == expected }) {
        return None;
    }
    if let Some(fraction) = stamp.get(19..).filter(|rest| !rest.is_empty()) {
        if !fraction.starts_with('.') || fraction.len() < 2 || !fraction[1..].bytes().all(|byte| byte.is_ascii_digit()) { return None; }
    }
    let number = |range: std::ops::Range<usize>| stamp[range].parse::<u32>().ok();
    let (month, day, hour, minute, second) = (number(5..7)?, number(8..10)?, number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 { return None; }
    parse_iso(&stamp[..19]).map(|seconds| seconds - offset)
        .filter(|seconds| (978_307_200..=32_503_680_000).contains(seconds))
}

/// The player's unlocks by achievement key, with the date when Epic gives one.
fn unlocks(progress: &Value) -> Result<(HashMap<String, Option<i64>>, bool), &'static str> {
    let records = data(progress, "/data/PlayerAchievement/playerAchievementGameRecordsBySandbox")?;
    // Playhub distinguishes an explicit null (no player record yet) from an absent
    // field. Keep Epic's definitions in the first case, without seeding the watcher.
    let records = match records.get("records") {
        Some(Value::Null) => return Ok((HashMap::new(), false)),
        Some(Value::Array(list)) => list.iter().collect::<Vec<_>>(),
        Some(record @ Value::Object(_)) => vec![record],
        _ => return Err(UNAVAILABLE),
    };
    let mut earned = HashMap::new();
    let mut complete = true;
    for record in records {
        let expected = record.get("totalUnlocked").and_then(Value::as_u64);
        complete &= expected.is_some();
        let rows = match record.get("playerAchievements") {
            None | Some(Value::Null) if expected == Some(0) => continue,
            Some(Value::Null) if expected.is_none() => continue,
            Some(Value::Array(rows)) if rows.len() <= MAX_ACHIEVEMENTS => rows,
            _ => return Err(UNAVAILABLE),
        };
        let mut distinct = HashSet::new();
        for row in rows {
            let entry = row.get("playerAchievement").unwrap_or(row);
            let name = entry.get("achievementName").and_then(Value::as_str).filter(|name| !name.is_empty() && name.len() <= 256);
            let (Some(name), Some(is_unlocked)) = (name, entry.get("unlocked").and_then(Value::as_bool)) else {
                complete = false;
                continue;
            };
            if !is_unlocked { continue; }
            distinct.insert(name);
            let date = entry.get("unlockDate").and_then(Value::as_str).and_then(unlock_date);
            // The earliest date wins when Epic repeats an achievement.
            earned.entry(name.to_owned())
                .and_modify(|known: &mut Option<i64>| *known = match (*known, date) {
                    (Some(known), Some(new)) => Some(known.min(new)),
                    (known, new) => known.or(new),
                })
                .or_insert(date);
        }
        // Never discard actual named unlocks because a summary count is stale.
        // A positive count with no identifiable rows cannot be shown as all locked.
        if expected.is_some_and(|count| count > 0) && distinct.is_empty() { return Err(UNAVAILABLE); }
        complete &= expected == Some(distinct.len() as u64);
    }
    Ok((earned, complete))
}

/// Joins the definitions and private progress while keeping the provider ID for the watcher.
fn parse_private(definitions: &Value, progress: &Value) -> Result<PrivateProgress, &'static str> {
    if no_achievements(definitions) { return Ok(PrivateProgress::default()); }
    let definition = data(definitions, "/data/Achievement/productAchievementsRecordBySandbox")?;
    let expected = definition.get("totalAchievements").and_then(Value::as_u64);
    let rows = match definition {
        Value::Null => return Ok(PrivateProgress::default()),
        _ => match definition.get("achievements") {
            None | Some(Value::Null) if expected.unwrap_or_default() == 0 => return Ok(PrivateProgress::default()),
            Some(Value::Array(rows)) if rows.len() <= MAX_ACHIEVEMENTS => rows,
            _ => return Err(UNAVAILABLE),
        },
    };
    if rows.is_empty() { return if expected.unwrap_or_default() == 0 { Ok(PrivateProgress::default()) } else { Err(UNAVAILABLE) }; }
    let (earned, complete) = unlocks(progress)?;
    let rows = read_rows(rows.iter(), &earned)?;
    let complete = complete && expected == Some(rows.len() as u64)
        && rows.iter().filter(|row| row.item.unlocked).count() == earned.len();
    Ok(PrivateProgress { rows, complete })
}

#[cfg(test)]
fn parse(definitions: &Value, progress: &Value) -> Result<Vec<Achievement>, &'static str> {
    parse_private(definitions, progress).map(|result| result.rows.into_iter().map(|row| row.item).collect())
}

fn read_rows<'a>(rows: impl Iterator<Item = &'a Value>, earned: &HashMap<String, Option<i64>>) -> Result<Vec<EpicAchievementRow>, &'static str> {
    let mut keys = HashSet::new();
    let mut list = Vec::new();
    for row in rows {
        let entry = row.get("achievement").unwrap_or(row);
        let id = entry.get("name").and_then(Value::as_str).filter(|id| !id.is_empty() && id.len() <= 256).ok_or(UNAVAILABLE)?;
        if !keys.insert(id) { continue; }
        let unlocked_at = earned.get(id).copied();
        let unlocked = unlocked_at.is_some();
        let secret = !unlocked && entry.get("hidden").and_then(Value::as_bool).unwrap_or(false);
        if secret {
            list.push(EpicAchievementRow { id: id.to_owned(), item: Achievement { provider_id: Some(id.to_owned()),
                name: String::new(), description: String::new(), icon: None, unlocked: false,
                unlocked_at: None, rarity: rarity(entry), gamerscore: None, progress: None, secret: true,
            }});
            continue;
        }
        let (title, detail, art) = if unlocked {
            ("unlockedDisplayName", "unlockedDescription", "unlockedIconLink")
        } else {
            ("lockedDisplayName", "lockedDescription", "lockedIconLink")
        };
        let (other_title, other_detail, other_art) = if unlocked {
            ("lockedDisplayName", "lockedDescription", "lockedIconLink")
        } else {
            ("unlockedDisplayName", "unlockedDescription", "unlockedIconLink")
        };
        let name = text(entry, title, 220).or_else(|| text(entry, other_title, 220)).unwrap_or_else(|| id.chars().take(220).collect());
        let description = text(entry, detail, 1200).or_else(|| text(entry, other_detail, 1200)).unwrap_or_default();
        let icon = icon(entry.get(art).and_then(Value::as_str)).or_else(|| icon(entry.get(other_art).and_then(Value::as_str)));
        list.push(EpicAchievementRow { id: id.to_owned(), item: Achievement { provider_id: Some(id.to_owned()),
            name, description, icon, unlocked, unlocked_at: unlocked_at.flatten(),
            rarity: rarity(entry), gamerscore: None, progress: None, secret: false,
        }});
    }
    Ok(list)
}

fn rarity(entry: &Value) -> Option<f32> {
    entry.pointer("/rarity/percent").and_then(Value::as_f64)
        .filter(|value| value.is_finite() && (0.0..=100.0).contains(value)).map(|value| value as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_catalog_orders_base_first_and_keeps_secret_definitions_private() {
        let payload = json!([
            { "sandboxId": "ghostrunner", "isBase": false, "achievements": [
                { "name": "first", "lockedDisplayName": "Duplicate in DLC" },
                { "name": "hidden", "hidden": true, "unlockedDisplayName": "Spoiler" }
            ] },
            { "sandboxId": "ghostrunner", "isBase": true, "achievements": [
                { "name": "first", "lockedDisplayName": "First", "lockedIconLink": "https://shared-static-prod.epicgames.com/first.png" }
            ] }
        ]);
        let entries = parse_public_catalog(&payload, "ghostrunner").unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "First");
        assert!(entries[0].icon.is_some());
        assert!(entries[1].secret);
        assert!(entries[1].name.is_empty() && entries[1].description.is_empty() && entries[1].icon.is_none());
        assert!(entries.iter().all(|entry| !entry.unlocked && entry.unlocked_at.is_none()));
    }

    #[test]
    fn public_catalog_requires_a_nonempty_list_for_the_exact_sandbox() {
        assert!(parse_public_catalog(&json!([]), "ghostrunner").is_err());
        let other_game = json!([{ "sandboxId": "different", "achievements": [{ "name": "other" }] }]);
        assert!(parse_public_catalog(&other_game, "ghostrunner").is_err());
    }

    fn fixture(name: &str) -> Value {
        let text = match name {
            "definitions" => include_str!("../tests/fixtures/epic/definitions.json"),
            "progress" => include_str!("../tests/fixtures/epic/progress.json"),
            "progress_unplayed" => include_str!("../tests/fixtures/epic/progress_unplayed.json"),
            "progress_denied" => include_str!("../tests/fixtures/epic/progress_denied.json"),
            "no_achievements" => include_str!("../tests/fixtures/epic/no_achievements.json"),
            "not_found" => include_str!("../tests/fixtures/epic/not_found.json"),
            _ => unreachable!(),
        };
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn joins_definitions_with_unlocks_and_dates() {
        let list = parse(&fixture("definitions"), &fixture("progress")).unwrap();
        assert_eq!(list.len(), 5, "duplicated keys are listed once");

        let first = &list[0];
        assert_eq!((first.name.as_str(), first.description.as_str()), ("Prima vittoria", "Vinci la prima sfida"));
        assert!(first.unlocked && !first.secret);
        assert_eq!(first.unlocked_at, Some(1_793_190_896));
        assert_eq!(first.rarity, Some(24.5));
        assert_eq!(first.icon.as_deref(), Some("https://cdn1.epicgames.com/sandbox/achievements/first_unlocked.png"));

        let locked = &list[1];
        assert!(!locked.unlocked && !locked.secret && locked.unlocked_at.is_none());
        assert_eq!((locked.name.as_str(), locked.description.as_str()), ("Collezionista", "Trova tutti gli oggetti"));
        assert_eq!(locked.icon.as_deref(), Some("https://cdn1.epicgames.com/sandbox/achievements/collector_locked.png"));
        assert_eq!(locked.rarity, Some(3.2));

        let secret = &list[2];
        assert!(secret.secret && !secret.unlocked && secret.name.is_empty() && secret.description.is_empty() && secret.icon.is_none());

        let revealed = &list[3];
        assert!(revealed.unlocked && !revealed.secret);
        assert_eq!(revealed.name, "Il finale");
        assert_eq!(revealed.unlocked_at, Some(1_793_183_696), "offsets are turned into UTC");
        assert!(revealed.icon.is_none(), "art from other hosts is dropped");
        assert_eq!(revealed.rarity, None, "out-of-range rarity is dropped");

        let fallback = &list[4];
        assert!(fallback.unlocked && fallback.unlocked_at.is_none(), "an unlock without a readable date still counts");
        assert_eq!(fallback.name, "Explorer", "the other side's title fills a missing one");
    }

    #[test]
    fn single_record_joins_by_id_and_reveals_only_earned_secrets() {
        let progress = json!({"data":{"PlayerAchievement":{"playerAchievementGameRecordsBySandbox":{
            "records":{"totalUnlocked":2,"playerAchievements":[
                {"playerAchievement":{"achievementName":"SECRET_ROOM","unlocked":true,"unlockDate":null}},
                {"playerAchievement":{"achievementName":"COLLECTOR","unlocked":false}},
                {"playerAchievement":{"achievementName":"FIRST_WIN","unlocked":true,"unlockDate":"2026-10-28T12:34:56Z"}},
                {"playerAchievement":{"achievementName":"FIRST_WIN","unlocked":true,"unlockDate":"2026-10-29T12:34:56Z"}}
            ]}
        }}}});
        let report = parse_private(&fixture("definitions"), &progress).unwrap();
        assert!(report.complete);
        assert_eq!(report.rows.len(), 5);
        let earned: Vec<_> = report.rows.iter().filter(|row| row.item.unlocked)
            .map(|row| (row.id.as_str(), row.item.unlocked_at)).collect();
        assert_eq!(earned, [("FIRST_WIN", Some(1_793_190_896)), ("SECRET_ROOM", None)]);
        assert!(!report.rows[2].item.secret);
        assert_eq!(report.rows[2].item.name, "La stanza segreta");
        assert!(report.rows[3].item.secret);
    }

    #[test]
    fn explicit_null_keeps_epic_definitions_without_creating_a_watch_baseline() {
        for records in [Value::Null, json!({"totalUnlocked":null,"playerAchievements":null})] {
            let progress = json!({"errors":null,"data":{"PlayerAchievement":{"playerAchievementGameRecordsBySandbox":{
                "records":records
            }}}});
            let report = parse_private(&fixture("definitions"), &progress).unwrap();
            assert!(!report.complete);
            assert_eq!(report.rows.len(), 5);
            assert!(report.rows.iter().all(|row| !row.item.unlocked && row.item.unlocked_at.is_none()));
            assert!(report.rows[2].item.secret);
            let mut denied = progress;
            denied["errors"] = json!([{"message":"Access denied"}]);
            assert!(parse_private(&fixture("definitions"), &denied).is_err());
        }
    }

    #[test]
    fn mismatched_total_keeps_confirmed_unlocks_without_notifying() {
        let progress = json!({"data":{"PlayerAchievement":{"playerAchievementGameRecordsBySandbox":{
            "records":[{"totalUnlocked":2,"playerAchievements":[
                {"playerAchievement":{"achievementName":"FIRST_WIN","unlocked":true}}
            ]}]
        }}}});
        let report = parse_private(&fixture("definitions"), &progress).unwrap();
        assert!(!report.complete);
        assert!(report.rows[0].item.unlocked);
        assert_eq!(report.rows.iter().filter(|row| row.item.unlocked).count(), 1);
    }

    #[test]
    fn absent_player_data_is_not_an_explicit_zero() {
        let definitions = fixture("definitions");
        for result in [json!({}), json!({"records":[{}]}), json!({"records":{"totalUnlocked":3,"playerAchievements":[]}})] {
            let progress = json!({"data":{"PlayerAchievement":{"playerAchievementGameRecordsBySandbox":result}}});
            assert!(parse_private(&definitions, &progress).is_err());
        }
        let zero = json!({"data":{"PlayerAchievement":{"playerAchievementGameRecordsBySandbox":{
            "records":[{"totalUnlocked":0,"playerAchievements":null}]
        }}}});
        let report = parse_private(&definitions, &zero).unwrap();
        assert!(report.complete && report.rows.iter().all(|row| !row.item.unlocked));
    }

    #[test]
    fn unplayed_games_list_everything_locked() {
        let list = parse(&fixture("definitions"), &fixture("progress_unplayed")).unwrap();
        assert_eq!(list.len(), 5);
        assert!(list.iter().all(|item| !item.unlocked && item.unlocked_at.is_none()));
    }

    #[test]
    fn incomplete_personal_progress_does_not_report_every_achievement_locked() {
        let incomplete = json!({ "data": { "PlayerAchievement": { "playerAchievementGameRecordsBySandbox": {
            "records": [{ "totalUnlocked": 3, "playerAchievements": null }]
        } } } });
        assert!(parse(&fixture("definitions"), &incomplete).is_err());
    }

    #[test]
    fn incomplete_definitions_do_not_report_a_game_without_achievements() {
        let incomplete = json!({ "data": { "Achievement": { "productAchievementsRecordBySandbox": {
            "totalAchievements": 45, "achievements": null
        } } } });
        assert!(parse(&incomplete, &fixture("progress_unplayed")).is_err());
    }

    #[test]
    fn games_without_achievements_give_an_empty_list() {
        assert!(parse(&fixture("no_achievements"), &fixture("progress_denied")).unwrap().is_empty());
        assert!(parse(&fixture("not_found"), &Value::Null).unwrap().is_empty());
        let empty = json!({"data":{"Achievement":{"productAchievementsRecordBySandbox":{"totalAchievements":0,"achievements":[]}}}});
        assert!(parse(&empty, &Value::Null).unwrap().is_empty());
    }

    #[test]
    fn refused_progress_is_an_error_not_a_locked_list() {
        assert_eq!(parse(&fixture("definitions"), &fixture("progress_denied")), Err(UNAVAILABLE));
        assert_eq!(parse(&json!({"errors":[{"message":"Internal error"}]}), &fixture("progress")), Err(UNAVAILABLE));
        assert_eq!(parse(&json!({"unexpected":true}), &fixture("progress")), Err(UNAVAILABLE));
    }

    #[test]
    fn icons_are_epic_https_only() {
        assert!(icon(Some("https://evil.example/https://cdn1.epicgames.com/a.png")).is_none());
        assert!(icon(Some("https://user@cdn1.epicgames.com/a.png")).is_none());
        assert!(icon(Some("http://cdn1.epicgames.com/a.png")).is_none());
        assert!(icon(Some("https://cdn1.epicgames.com:8443/a.png")).is_none());
        assert!(icon(Some("https://epicgames.com.evil.example/a.png")).is_none());
        assert!(icon(Some("https://cdn1.epicgames.com/a.png")).is_some());
    }

    #[test]
    fn unlock_dates_are_checked() {
        assert_eq!(unlock_date("2026-10-28T12:34:56Z"), Some(1_793_190_896));
        assert_eq!(unlock_date("2026-10-28T12:34:56.1234567Z"), Some(1_793_190_896));
        assert_eq!(unlock_date("2026-10-28T12:34:56+00:00"), Some(1_793_190_896));
        assert_eq!(unlock_date("2026-10-28T14:34:56+02:00"), Some(1_793_190_896));
        assert_eq!(unlock_date("2026-10-28T07:34:56-05:00"), Some(1_793_190_896));
        for invalid in ["", "2026-10-28", "2026-10-28T12:34:56", "2026-13-28T12:34:56Z", "2026-10-28T12:34:56.Z",
            "1970-01-01T00:00:00Z", "32000000000000-10-28T12:34:56Z", "2026-10-28T12:34:56+25:00", "2026-10-28 12:34:56Z"] {
            assert_eq!(unlock_date(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn graphql_denials_distinguish_bad_session_from_permission() {
        let stale_session = fixture("progress_denied");
        assert!(session_rejected(&stale_session));
        assert_eq!(graphql_denial(&stale_session), None);
        let denied = json!({"errors": [{"message": "Access denied", "extensions": {"code": "FORBIDDEN"}}]});
        assert_eq!(graphql_denial(&denied), Some(ReadError::Blocked));
        assert!(!session_rejected(&denied));
        assert_eq!(graphql_denial(&fixture("not_found")), None);
        assert!(!session_rejected(&fixture("not_found")));
    }

    #[test]
    fn a_challenge_pauses_for_longer_each_time_and_counts_once() {
        let start = Instant::now();
        let minutes = |m: u64| Duration::from_secs(m * 60);
        let mut pause = Backoff::default();
        assert!(!pause.active(start));
        assert_eq!(pause.begin(start), Some(minutes(30)));
        assert_eq!(pause.begin(start + minutes(1)), None, "a second refusal during the pause starts nothing");
        assert!(pause.active(start + minutes(29)) && !pause.active(start + minutes(30)));
        let mut now = start + minutes(30);
        for expected in [60, 120, 240, 480, 480, 480] {
            assert_eq!(pause.begin(now), Some(minutes(expected)));
            now += minutes(expected);
        }
        pause.end();
        assert!(!pause.active(now));
        assert_eq!(pause.begin(now), Some(minutes(30)), "an answer that went through starts the count again");
        assert_eq!(ReadError::Challenge.host_delay(), Some(minutes(30)));
    }

    #[test]
    fn only_a_forbidden_post_uses_the_system_transport_once() {
        let mut calls = 0;
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        runtime.block_on(async {
            for status in [StatusCode::UNAUTHORIZED, StatusCode::FOUND, StatusCode::TOO_MANY_REQUESTS, StatusCode::SERVICE_UNAVAILABLE] {
                let error = response_status(status, &HeaderMap::new()).unwrap_err();
                let result = after_http_error(status, error, || { calls += 1; async { Ok(Value::Null) } }).await;
                assert_eq!(result, Err(error));
            }
            assert_eq!(calls, 0);
            let result = after_http_error(StatusCode::FORBIDDEN, ReadError::Challenge, || {
                calls += 1;
                async { curl_response(b"{\n\"data\":{}}\n200\n\n\n") }
            }).await;
            assert_eq!(result, Ok(json!({"data":{}})));
            assert_eq!(calls, 1);
            let result = after_http_error(StatusCode::FORBIDDEN, ReadError::Blocked, || {
                calls += 1;
                async { curl_response(b"denied\n403\nchallenge\n\n") }
            }).await;
            assert_eq!(result, Err(ReadError::Challenge));
            assert_eq!(calls, 2);
            let failed = after_http_error(StatusCode::FORBIDDEN, ReadError::Challenge, || async { Err(ReadError::Unavailable) }).await;
            assert_eq!(failed, Err(ReadError::Challenge));
        });
    }

    #[test]
    fn system_transport_preserves_authentication_and_backoff() {
        assert_eq!(curl_response(b"{}\n401\n\n\n"), Err(ReadError::SessionRejected));
        assert_eq!(curl_response(b"{}\n403\n\n\nBearer error=\"invalid_token\""), Err(ReadError::SessionRejected));
        let rejection = format!("{}\n403\n\n\n", fixture("progress_denied"));
        assert_eq!(curl_response(rejection.as_bytes()), Err(ReadError::SessionRejected));
        assert_eq!(curl_response(b"{}\n403\n\n\n"), Err(ReadError::Blocked));
        assert_eq!(curl_response(b"{}\n429\n\n120\n"), Err(ReadError::RateLimited(Some(Duration::from_secs(120)))));
        assert_eq!(curl_response(b"{}\n503\n\n\n"), Err(ReadError::ServiceUnavailable(None)));
        assert_eq!(curl_response(b"{}\n302\n\n\n"), Err(ReadError::Unavailable));
        assert_eq!(curl_response(b"{}\n200"), Err(ReadError::Unavailable));
        let denied = br#"{"errors":[{"extensions":{"statusCode":403,"code":"INVALID_TOKEN"}}]}"#;
        assert_eq!(graphql_body(denied), Err(ReadError::SessionRejected));
    }

    #[test]
    fn system_config_has_one_store_url_and_preserves_the_request() {
        let payload = json!({"query":PROGRESS,"variables":{"sandboxId":"title","epicAccountId":"synthetic"}}).to_string();
        let config = curl_config("synthetic", &payload).unwrap();
        let lines: Vec<_> = config.lines().collect();
        assert_eq!(lines.len(), 7);
        assert_eq!(lines[0], "url = \"https://store.epicgames.com/graphql\"");
        assert_eq!(lines[1], "request = \"POST\"");
        assert_eq!(lines[2], "user-agent = \"EpicGamesLauncher/15.17.1-35104619+++Portal+Release-Live\"");
        let body = lines[6].strip_prefix("data-binary = ").unwrap();
        assert_eq!(serde_json::from_str::<String>(body).unwrap(), payload);
        assert!(curl_config("invalid\r\nurl=other", &payload).is_err());
    }

    #[test]
    fn store_http_distinguishes_session_refusal_from_service_failure() {
        let mut headers = HeaderMap::new();
        assert!(response_status(StatusCode::OK, &headers).is_ok());
        assert_eq!(response_status(StatusCode::UNAUTHORIZED, &headers), Err(ReadError::SessionRejected));
        assert_eq!(response_status(StatusCode::FORBIDDEN, &headers), Err(ReadError::Blocked));
        assert_eq!(response_status(StatusCode::TOO_MANY_REQUESTS, &headers), Err(ReadError::RateLimited(None)));
        assert_eq!(response_status(StatusCode::SERVICE_UNAVAILABLE, &headers), Err(ReadError::ServiceUnavailable(None)));
        for status in [StatusCode::FOUND, StatusCode::NOT_FOUND, StatusCode::BAD_GATEWAY] {
            assert_eq!(response_status(status, &headers), Err(ReadError::Unavailable));
        }
        headers.insert(RETRY_AFTER, "180".parse().unwrap());
        assert_eq!(response_status(StatusCode::TOO_MANY_REQUESTS, &headers), Err(ReadError::RateLimited(Some(Duration::from_secs(180)))));
        headers.insert("cf-mitigated", "challenge".parse().unwrap());
        assert_eq!(response_status(StatusCode::FORBIDDEN, &headers), Err(ReadError::Challenge));
        assert_eq!(response_status(StatusCode::SERVICE_UNAVAILABLE, &headers), Err(ReadError::Challenge));
    }

    #[test]
    fn retry_after_uses_a_delay_or_http_date() {
        let mut headers = HeaderMap::new();
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        for value in ["18446744073709551616", "soon", "+180"] {
            headers.insert(RETRY_AFTER, value.parse().unwrap());
            assert_eq!(retry_after(&headers, now), None);
        }
        headers.insert(RETRY_AFTER, httpdate::fmt_http_date(now + Duration::from_secs(120)).parse().unwrap());
        assert_eq!(retry_after(&headers, now), Some(Duration::from_secs(120)));
        assert_eq!(retry_after(&headers, now + Duration::from_secs(121)), None);
    }

    #[test]
    fn languages_map_to_store_locales() {
        assert_eq!(locale("it"), "it-IT");
        assert_eq!(locale("xx"), "en-US");
    }
}
