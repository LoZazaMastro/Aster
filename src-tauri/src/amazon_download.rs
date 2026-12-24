//! The Amazon Games protocol, natively: device sign-in, token refresh, entitlements
//! (library), build lookup and file download. Same endpoints the Amazon Games app uses;
//! no Amazon client and no helper program. Only reqwest, tokio and the file system:
//! no app state, so it is tested on its own.
use std::{
    path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Arc},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use futures::{StreamExt, TryStreamExt};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::amazon_manifest::{self, Manifest};
use crate::failure::{Code, Failure};

const API: &str = "https://api.amazon.com";
const DISTRIBUTION: &str = "https://gaming.amazon.com/api/distribution/v2/public";
const ENTITLEMENTS: &str = "https://gaming.amazon.com/api/distribution/entitlements";
const DEVICE_TYPE: &str = "A2UMVHOX7UP4V7";
const APP_NAME: &str = "AGSLauncher for Windows";
const APP_VERSION: &str = "1.0.0";
const CLIENT_AGENT: &str = "com.amazon.agslauncher.win/3.0.9202.1";
pub const USER_AGENT: &str = "AGSLauncher/1.0.0";
const KEY_ID: &str = "d5dc8b8b-86c8-4fc4-ae93-18c0def5314d";
pub(crate) const UNAVAILABLE: Failure = Failure::fixed(Code::AmazonUnavailable, "Amazon Games is temporarily unavailable");
pub const SIGN_IN: Failure = Failure::fixed(Code::AmazonSignIn, "Sign in to Amazon Games");
const WORKERS: usize = 6;

/// What signing in once leaves behind: kept sealed for the Windows user by the caller.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds.
    pub expires_at: u64,
    /// The device serial registered with Amazon; also identifies this "launcher".
    pub serial: String,
    pub user_id: String,
    #[serde(default)]
    pub name: String,
}

fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

impl Session {
    pub fn expired(&self) -> bool { now() + 60 >= self.expires_at }
}

/// One sign-in attempt: PKCE pair and device identity, plus the Amazon page to open.
#[derive(Clone, Debug)]
pub struct Challenge { pub serial: String, pub client_id: String, pub verifier: String, pub url: Url }

fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }

/// Builds a challenge from 32 random bytes (verifier) and 16 random bytes (serial).
pub fn challenge(verifier_seed: [u8; 32], serial_seed: [u8; 16]) -> Challenge {
    let serial = hex(&serial_seed).to_uppercase();
    let client_id = hex(format!("{serial}#{DEVICE_TYPE}").as_bytes());
    let verifier = URL_SAFE_NO_PAD.encode(verifier_seed);
    let code_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse("https://amazon.com/ap/signin").unwrap();
    url.query_pairs_mut()
        .append_pair("openid.ns", "http://specs.openid.net/auth/2.0")
        .append_pair("openid.claimed_id", "http://specs.openid.net/auth/2.0/identifier_select")
        .append_pair("openid.identity", "http://specs.openid.net/auth/2.0/identifier_select")
        .append_pair("openid.mode", "checkid_setup")
        .append_pair("openid.oa2.scope", "device_auth_access")
        .append_pair("openid.ns.oa2", "http://www.amazon.com/ap/ext/oauth/2")
        .append_pair("openid.oa2.response_type", "code")
        .append_pair("openid.oa2.code_challenge_method", "S256")
        .append_pair("openid.oa2.client_id", &format!("device:{client_id}"))
        .append_pair("language", "en_US")
        .append_pair("marketPlaceId", "ATVPDKIKX0DER")
        .append_pair("openid.return_to", "https://www.amazon.com")
        .append_pair("openid.pape.max_auth_age", "0")
        .append_pair("openid.assoc_handle", "amzn_sonic_games_launcher")
        .append_pair("pageId", "amzn_sonic_games_launcher")
        .append_pair("openid.oa2.code_challenge", &code_challenge);
    Challenge { serial, client_id, verifier, url }
}

pub fn register_body(code: &str, c: &Challenge) -> Value {
    json!({
        "auth_data": {
            "authorization_code": code, "client_domain": "DeviceLegacy", "client_id": c.client_id,
            "code_algorithm": "SHA-256", "code_verifier": c.verifier, "use_global_authentication": false,
        },
        "registration_data": {
            "app_name": APP_NAME, "app_version": APP_VERSION, "device_model": "Windows", "device_name": null,
            "device_serial": c.serial, "device_type": DEVICE_TYPE, "domain": "Device", "os_version": "10.0.19044.0",
        },
        "requested_extensions": ["customer_info", "device_info"],
        "requested_token_type": ["bearer", "mac_dms"],
        "user_context_map": {},
    })
}

fn seconds(v: &Value) -> Option<u64> { v.as_u64().or_else(|| v.as_str()?.parse().ok()) }

/// Reads the `response.success` part of a device registration (also what Nile stored).
pub fn session_from_registration(success: &Value, fallback_serial: &str) -> Option<Session> {
    let bearer = success.pointer("/tokens/bearer")?;
    let text = |v: Option<&Value>| v.and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= 8192).map(str::to_owned);
    Some(Session {
        access_token: text(bearer.get("access_token"))?,
        refresh_token: text(bearer.get("refresh_token"))?,
        expires_at: now() + bearer.get("expires_in").and_then(seconds).unwrap_or(3600),
        serial: text(success.pointer("/extensions/device_info/device_serial_number")).unwrap_or_else(|| fallback_serial.to_owned()),
        user_id: text(success.pointer("/extensions/customer_info/user_id"))?,
        name: text(success.pointer("/extensions/customer_info/given_name")).unwrap_or_default(),
    })
}

fn transient(status: u16) -> bool {
    matches!(status, 408 | 429 | 500 | 502 | 503 | 504)
}

fn refresh_revoked(body: &[u8]) -> bool {
    body.len() <= 8192 && serde_json::from_slice::<Value>(body).ok()
        .is_some_and(|v| v.get("error").and_then(Value::as_str) == Some("invalid_grant"))
}

/// Only read operations can safely be replayed. Never log the signed URL or request body.
async fn read_bytes(request: reqwest::RequestBuilder, operation: &str, replay: bool) -> Result<Vec<u8>, Failure> {
    for attempt in 0..3 {
        let mut delay = 1u64 << attempt;
        let response = request.try_clone().ok_or(UNAVAILABLE)?.send().await;
        match response {
            Ok(response) if response.status().is_success() => {
                if let Ok(bytes) = response.bytes().await { return Ok(bytes.to_vec()); }
                crate::failure::warn(Code::AmazonUnavailable, &format!("Amazon {operation}: incomplete response"));
            }
            Ok(response) => {
                let status = response.status().as_u16();
                let code = if matches!(status, 401 | 403) { Code::AmazonSignIn } else { Code::AmazonUnavailable };
                crate::failure::warn(code, &format!("Amazon {operation}: HTTP {status}"));
                if matches!(status, 401 | 403) && operation != "manifest" { return Err(SIGN_IN); }
                // A refresh token Amazon no longer accepts never works again: the account signs in anew.
                if status == 400 && operation == "token" {
                    if response.bytes().await.is_ok_and(|body| refresh_revoked(&body)) {
                        crate::failure::warn(Code::AmazonSignIn, "Amazon token: the stored sign-in is no longer accepted");
                        return Err(SIGN_IN);
                    }
                    break;
                }
                if !transient(status) { break; }
                if let Some(after) = response.headers().get("retry-after").and_then(|h| h.to_str().ok()) {
                    let Some(seconds) = after.parse::<u64>().ok().filter(|n| *n <= 15) else { break };
                    delay = delay.max(seconds);
                }
            }
            Err(error) => {
                crate::failure::warn(Code::AmazonUnavailable, &format!("Amazon {operation}: transport failure, timeout={}", error.is_timeout()));
                if error.is_builder() { break; }
            }
        }
        if !replay || attempt == 2 { break; }
        crate::install::retry_wait(Duration::from_secs(delay)).await;
    }
    Err(UNAVAILABLE)
}

async fn post_json(request: reqwest::RequestBuilder, operation: &str) -> Result<Value, Failure> {
    let bytes = read_bytes(request, operation, matches!(operation, "entitlements" | "game download")).await?;
    if bytes.len() > 64 * 1024 * 1024 { return Err(UNAVAILABLE); }
    serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)
}

pub async fn register(http: &Client, code: &str, c: &Challenge) -> Result<Session, Failure> {
    let v = post_json(http.post(format!("{API}/auth/register")).json(&register_body(code, c)), "register").await?;
    session_from_registration(v.pointer("/response/success").ok_or(SIGN_IN)?, &c.serial).ok_or(SIGN_IN)
}

pub async fn refresh(http: &Client, s: &mut Session) -> Result<(), Failure> {
    let v = post_json(http.post(format!("{API}/auth/token")).json(&json!({
        "source_token": s.refresh_token, "source_token_type": "refresh_token", "requested_token_type": "access_token",
        "app_name": APP_NAME, "app_version": APP_VERSION,
    })), "token").await?;
    s.access_token = v.get("access_token").and_then(Value::as_str).filter(|t| !t.is_empty()).ok_or(SIGN_IN)?.to_owned();
    s.expires_at = now() + v.get("expires_in").and_then(seconds).unwrap_or(3600);
    Ok(())
}

pub async fn deregister(http: &Client, s: &Session) {
    let _ = http.post(format!("{API}/auth/deregister")).header("Authorization", format!("bearer {}", s.access_token))
        .json(&json!({"request_metadata": {"app_name": APP_NAME, "app_version": APP_VERSION}})).send().await;
}

fn distribution(http: &Client, url: &str, target: &str, token: &str, body: &Value) -> reqwest::RequestBuilder {
    http.post(url).header("X-Amz-Target", target).header("x-amzn-token", token).header("UserAgent", CLIENT_AGENT)
        .header("Content-Encoding", "amz-1.0").json(body)
}

pub fn hardware_hash(serial: &str) -> String { hex(&Sha256::digest(serial.as_bytes())).to_uppercase() }

/// Every entitlement on the account (paged), de-duplicated by product.
pub async fn entitlements(http: &Client, s: &Session) -> Result<Vec<Value>, Failure> {
    let mut all: Vec<Value> = Vec::new();
    let mut next: Option<String> = None;
    for _ in 0..1000 {
        let body = json!({
            "Operation": "GetEntitlements", "clientId": "Sonic", "syncPoint": null, "nextToken": next,
            "maxResults": 50, "productIdFilter": null, "keyId": KEY_ID, "hardwareHash": hardware_hash(&s.serial),
        });
        let v = post_json(distribution(http, ENTITLEMENTS, "com.amazon.animusdistributionservice.entitlement.AnimusEntitlementsService.GetEntitlements", &s.access_token, &body), "entitlements").await?;
        all.extend(v.get("entitlements").and_then(Value::as_array).ok_or(UNAVAILABLE)?.iter().cloned());
        next = v.get("nextToken").and_then(Value::as_str).map(str::to_owned);
        if next.is_none() { break; }
    }
    let mut seen = std::collections::HashSet::new();
    all.retain(|e| e.pointer("/product/id").and_then(Value::as_str).is_some_and(|id| seen.insert(id.to_owned())));
    Ok(all)
}

/// Where a build lives: the base URL its manifest and files hang from, and its version.
pub async fn game_download(http: &Client, s: &Session, entitlement_id: &str) -> Result<(Url, String), Failure> {
    let v = post_json(distribution(http, DISTRIBUTION, "com.amazon.animusdistributionservice.external.AnimusDistributionService.GetGameDownload",
        &s.access_token, &json!({"entitlementId": entitlement_id, "Operation": "GetGameDownload"})), "game download").await?;
    let url = Url::parse(v.get("downloadUrl").and_then(Value::as_str).ok_or(UNAVAILABLE)?).map_err(|_| UNAVAILABLE)?;
    if url.scheme() != "https" { return Err(UNAVAILABLE); }
    Ok((url, v.get("versionId").and_then(Value::as_str).unwrap_or_default().to_owned()))
}

/// The build Amazon serves now for each of `products`, by product id: one request for all of
/// them, as nile's update check does (GetLiveVersionIds).
pub async fn live_versions(http: &Client, s: &Session, products: &[String]) -> Result<std::collections::HashMap<String, String>, Failure> {
    let v = post_json(distribution(http, DISTRIBUTION, "com.amazon.animusdistributionservice.external.AnimusDistributionService.GetLiveVersionIds",
        &s.access_token, &json!({"adgProductIds": products, "Operation": "GetLiveVersions"})), "live versions").await?;
    live_versions_in(&v).ok_or(UNAVAILABLE)
}

fn live_versions_in(v: &Value) -> Option<std::collections::HashMap<String, String>> {
    Some(v.get("adgProductIdToVersionIdMap")?.as_object()?.iter()
        .filter_map(|(id, version)| Some((id.clone(), version.as_str().filter(|version| !version.is_empty())?.to_owned()))).collect())
}

/// `<downloadUrl>/<suffix>` keeping the signed query string of the download URL.
pub fn below(base: &Url, suffix: &str) -> Url {
    let mut url = base.clone();
    let path = format!("{}/{}", base.path().trim_end_matches('/'), suffix);
    url.set_path(&path);
    url
}

pub async fn manifest(http: &Client, base: &Url) -> Result<(Manifest, Vec<u8>), Failure> {
    let bytes = read_bytes(http.get(below(base, "manifest.proto")), "manifest", true).await?;
    let parsed = amazon_manifest::parse(&bytes).map_err(|e| e.to_string())?;
    Ok((parsed, bytes))
}

/// Nile kept its account as AES-256-CBC (key = SHA-256 of the user id) with the IV itself
/// encrypted (ECB) in front. Lets a player who signed in through earlier Aster versions
/// keep their session.
pub fn open_nile_account(user_id: &str, encrypted: &[u8]) -> Option<Value> {
    use aes::cipher::{BlockDecrypt, KeyInit, generic_array::GenericArray};
    if encrypted.len() < 32 || encrypted.len() % 16 != 0 { return None; }
    let key = Sha256::digest(user_id.as_bytes());
    let cipher = aes::Aes256::new(GenericArray::from_slice(&key));
    let mut iv = GenericArray::clone_from_slice(&encrypted[..16]);
    cipher.decrypt_block(&mut iv);
    let mut previous: [u8; 16] = iv.into();
    let mut out = Vec::with_capacity(encrypted.len() - 16);
    for block in encrypted[16..].chunks(16) {
        let mut b = GenericArray::clone_from_slice(block);
        cipher.decrypt_block(&mut b);
        out.extend(b.iter().zip(previous).map(|(x, p)| x ^ p));
        previous = block.try_into().ok()?;
    }
    let pad = *out.last()? as usize;
    if pad == 0 || pad > 16 || out.len() < pad || !out[out.len() - pad..].iter().all(|b| *b as usize == pad) { return None; }
    out.truncate(out.len() - pad);
    serde_json::from_slice(&out).ok()
}

fn target(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let parts = amazon_manifest::safe_relative(name).ok_or("Amazon download has an unsafe file path")?;
    Ok(parts.iter().fold(dir.to_owned(), |p, part| p.join(part)))
}

async fn file_matches(path: &Path, file: &amazon_manifest::File) -> bool {
    let Ok(meta) = tokio::fs::metadata(path).await else { return false };
    if meta.len() != file.size { return false; }
    if file.hash_algorithm != 0 { return true; }
    let path = path.to_owned();
    let expected = file.hash.clone();
    tokio::task::spawn_blocking(move || {
        let mut hasher = Sha256::new();
        let mut f = std::fs::File::open(path).ok()?;
        std::io::copy(&mut f, &mut hasher).ok()?;
        Some(hasher.finalize().as_slice() == expected.as_slice())
    }).await.ok().flatten().unwrap_or(false)
}

/// The files of `m` that `dir` lacks or holds with other content: what an update has to fetch.
/// Every file is read and hashed, so what is left out is known to be the build's own.
pub async fn differing(m: &Manifest, dir: &Path, cancel: &Arc<AtomicBool>) -> Result<Manifest, Failure> {
    let checks = futures::stream::iter(0..m.files.len()).map(|i| {
        let (file, cancel, path) = (m.files[i].clone(), cancel.clone(), target(dir, &m.files[i].path));
        async move {
            let path = path?;
            tokio::task::spawn_blocking(move || {
                let same = same_content(&path, &file, &cancel);
                if cancel.load(Ordering::Acquire) { Err(Failure::canceled()) } else { Ok((!same).then_some(file)) }
            }).await.map_err(|_| UNAVAILABLE)?
        }
    }).buffered(4);
    futures::pin_mut!(checks);
    let mut files = Vec::new();
    while let Some(checked) = checks.next().await { files.extend(checked?); }
    Ok(Manifest { files, dirs: Vec::new() })
}

/// `file_matches`, stopping at a cancel (which reads as a difference: the caller checks the flag).
fn same_content(path: &Path, file: &amazon_manifest::File, cancel: &AtomicBool) -> bool {
    use std::io::Read;
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() || meta.len() != file.size { return false; }
    if file.hash_algorithm != 0 { return true; }
    let Ok(mut input) = std::fs::File::open(path) else { return false };
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        if cancel.load(Ordering::Acquire) { return false; }
        match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => hasher.update(&buffer[..read]),
            Err(_) => return false,
        }
    }
    hasher.finalize().as_slice() == file.hash.as_slice()
}

/// Download counters shared with whoever reports progress.
#[derive(Default)]
pub struct Counters { pub done: AtomicU64, pub total: AtomicU64 }

async fn fetch_file(http: &Client, base: &Url, dir: &Path, f: &amazon_manifest::File, cancel: &AtomicBool, counters: &Counters) -> Result<(), Failure> {
    let path = target(dir, &f.path)?;
    if let Some(parent) = path.parent() { tokio::fs::create_dir_all(parent).await.map_err(|_| "Couldn't write the game files")?; }
    if file_matches(&path, f).await { counters.done.fetch_add(f.size, Ordering::Relaxed); return Ok(()); }
    let partial = path.with_extension(format!("{}aster-part", path.extension().map(|e| format!("{}.", e.to_string_lossy())).unwrap_or_default()));
    let mut last_error = UNAVAILABLE;
    for attempt in 0..3u64 {
        if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
        if attempt > 0 { crate::install::retry_wait(Duration::from_secs(2 * attempt)).await; }
        let mut written = 0u64;
        let result: Result<(), Failure> = async {
            let response = http.get(below(base, &format!("files/{}", f.hash_hex()))).send().await.map_err(|_| UNAVAILABLE)?;
            if !response.status().is_success() { return Err(UNAVAILABLE); }
            let mut out = tokio::fs::File::create(&partial).await.map_err(|_| "Couldn't write the game files")?;
            let mut hasher = Sha256::new();
            let mut stream = response.bytes_stream().map_err(|_| UNAVAILABLE);
            while let Some(chunk) = stream.next().await {
                if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
                let chunk = chunk?;
                written += chunk.len() as u64;
                if written > f.size { return Err("Amazon download failed verification".into()); }
                hasher.update(&chunk);
                out.write_all(&chunk).await.map_err(|_| "Couldn't write the game files")?;
                counters.done.fetch_add(chunk.len() as u64, Ordering::Relaxed);
            }
            out.flush().await.map_err(|_| "Couldn't write the game files")?;
            drop(out);
            if written != f.size || (f.hash_algorithm == 0 && hasher.finalize().as_slice() != f.hash.as_slice()) {
                return Err("Amazon download failed verification".into());
            }
            tokio::fs::rename(&partial, &path).await.map_err(|_| Failure::from("Couldn't write the game files"))
        }.await;
        match result {
            Ok(()) => return Ok(()),
            Err(e) if e.is(Code::StoreCanceled) => { let _ = tokio::fs::remove_file(&partial).await; return Err(e); }
            Err(e) => { counters.done.fetch_sub(written.min(counters.done.load(Ordering::Relaxed)), Ordering::Relaxed); last_error = e; }
        }
    }
    let _ = tokio::fs::remove_file(&partial).await;
    Err(last_error)
}

/// Downloads every file of the build into `dir`, verifying each against the manifest.
/// Files already present with the right hash are kept: a stopped install resumes.
pub async fn install(http: &Client, base: &Url, m: &Manifest, dir: &Path, cancel: &AtomicBool, counters: Arc<Counters>) -> Result<(), Failure> {
    counters.total.store(m.size(), Ordering::Relaxed);
    for d in &m.dirs {
        if let Ok(path) = target(dir, d) { tokio::fs::create_dir_all(path).await.map_err(|_| "Couldn't write the game files")?; }
    }
    // By index: a closure over `&File` trips rustc's higher-ranked lifetime check once spawned.
    let results = futures::stream::iter(0..m.files.len()).map(|i| fetch_file(http, base, dir, &m.files[i], cancel, &counters))
        .buffer_unordered(WORKERS);
    futures::pin_mut!(results);
    while let Some(result) = results.next().await { result?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn temporary_service_failures_are_distinct_from_auth_and_missing_resources() {
        for status in [408, 429, 500, 502, 503, 504] { assert!(super::transient(status)); }
        for status in [400, 401, 403, 404, 501] { assert!(!super::transient(status)); }
    }

    use super::*;

    #[test]
    fn challenge_matches_the_amazon_device_sign_in_contract() {
        let c = challenge([7; 32], [0xAB; 16]);
        assert_eq!(c.serial, "AB".repeat(16));
        assert_eq!(c.client_id, hex(format!("{}#A2UMVHOX7UP4V7", "AB".repeat(16)).as_bytes()));
        let q: std::collections::HashMap<_, _> = c.url.query_pairs().into_owned().collect();
        assert_eq!(q["openid.oa2.client_id"], format!("device:{}", c.client_id));
        assert_eq!(q["openid.oa2.code_challenge"], URL_SAFE_NO_PAD.encode(Sha256::digest(c.verifier.as_bytes())));
        assert_eq!(q["openid.return_to"], "https://www.amazon.com");
        assert_eq!(URL_SAFE_NO_PAD.decode(&c.verifier).unwrap().len(), 32);
        assert_eq!(c.url.host_str(), Some("amazon.com"));
        let body = register_body("CODE", &c);
        assert_eq!(body["auth_data"]["code_verifier"], c.verifier);
        assert_eq!(body["registration_data"]["device_serial"], c.serial);
    }

    #[test]
    fn registration_and_nile_records_become_a_session() {
        let success = json!({"tokens":{"bearer":{"access_token":"Atna|a","refresh_token":"Atnr|r","expires_in":"3600"}},
            "extensions":{"device_info":{"device_serial_number":"SERIAL"},"customer_info":{"user_id":"amzn1.account.X","given_name":"Andrea"}}});
        let s = session_from_registration(&success, "FALLBACK").unwrap();
        assert_eq!((s.serial.as_str(), s.user_id.as_str(), s.name.as_str()), ("SERIAL", "amzn1.account.X", "Andrea"));
        assert!(!s.expired());
        assert!(session_from_registration(&json!({"tokens":{}}), "x").is_none());
    }

    #[test]
    fn nile_account_files_decrypt_with_the_user_key() {
        use aes::cipher::{BlockEncrypt, KeyInit, generic_array::GenericArray};
        let user = "amzn1.account.TEST";
        let clear = br#"{"tokens":{"bearer":{"refresh_token":"r"}}}"#;
        let key = Sha256::digest(user.as_bytes());
        let cipher = aes::Aes256::new(GenericArray::from_slice(&key));
        let iv = [3u8; 16];
        let mut padded = clear.to_vec(); let pad = 16 - padded.len() % 16; padded.extend(std::iter::repeat(pad as u8).take(pad));
        let mut out = Vec::new();
        let mut enc_iv = GenericArray::clone_from_slice(&iv); cipher.encrypt_block(&mut enc_iv); out.extend(enc_iv);
        let mut prev = iv;
        for block in padded.chunks(16) {
            let mut b = GenericArray::clone_from_slice(&block.iter().zip(prev).map(|(x, p)| x ^ p).collect::<Vec<_>>());
            cipher.encrypt_block(&mut b); prev = b.into(); out.extend(b);
        }
        assert_eq!(open_nile_account(user, &out).unwrap()["tokens"]["bearer"]["refresh_token"], "r");
        assert!(open_nile_account("someone else", &out).is_none());
    }

    #[test]
    fn live_versions_are_read_by_product_and_empty_ones_left_out() {
        let answer = json!({"adgProductIdToVersionIdMap": {"amzn1.adg.product.a": "v2", "amzn1.adg.product.b": "", "amzn1.adg.product.c": null}});
        let versions = live_versions_in(&answer).unwrap();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions["amzn1.adg.product.a"], "v2");
        assert!(live_versions_in(&json!({"message": "no"})).is_none());
    }

    #[tokio::test]
    async fn only_files_that_differ_from_the_build_are_left_to_fetch() {
        let dir = std::env::temp_dir().join(format!("aster-amazon-differing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Bin")).unwrap();
        std::fs::write(dir.join("Bin").join("Game.exe"), b"same").unwrap();
        std::fs::write(dir.join("data.pak"), b"old!").unwrap();
        let file = |path: &str, data: &[u8]| amazon_manifest::File { path: path.into(), size: data.len() as u64, hash_algorithm: 0, hash: Sha256::digest(data).to_vec() };
        let build = Manifest { files: vec![file("Bin\\Game.exe", b"same"), file("data.pak", b"new!"), file("extra\\new.bin", b"x")], dirs: vec!["Bin".into()] };
        let cancel = Arc::new(AtomicBool::new(false));
        let left = differing(&build, &dir, &cancel).await.unwrap();
        assert_eq!(left.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), vec!["data.pak", "extra\\new.bin"]);
        assert!(left.dirs.is_empty());
        cancel.store(true, Ordering::Release);
        assert!(differing(&build, &dir, &cancel).await.is_err_and(|e| e.is(Code::StoreCanceled)));
        let unsafe_build = Manifest { files: vec![file("..\\outside.bin", b"x")], dirs: Vec::new() };
        assert!(differing(&unsafe_build, &dir, &Arc::new(AtomicBool::new(false))).await.is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_urls_keep_the_signed_query() {
        let base = Url::parse("https://d.example.com/builds/abc?sig=1&exp=2").unwrap();
        assert_eq!(below(&base, "files/ff00").as_str(), "https://d.example.com/builds/abc/files/ff00?sig=1&exp=2");
        assert_eq!(below(&base, "manifest.proto").path(), "/builds/abc/manifest.proto");
        assert_eq!(hardware_hash("S").len(), 64);
    }
}
