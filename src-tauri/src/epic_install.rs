//! Epic Games installs and launches inside Aster, natively, with the account signed in
//! in Settings (external_stores keeps its session): build lookup on Epic's launcher API,
//! manifest download, chunk download and assembly (epic_download.rs), and launch with the
//! exchange-code parameters Epic's own launcher passes to games.
use std::{
    collections::BTreeMap,
    path::Path,
    process::Command,
    sync::atomic::AtomicBool,
    time::Duration,
};

use reqwest::Client;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::{
    epic_download::{self, Source},
    epic_manifest::{self, Secrets},
    model::Game,
    store::AppState,
};

const LAUNCHER: &str = "https://launcher-public-service-prod06.ol.epicgames.com/launcher/api/public/assets";
const CATALOG: &str = "https://catalog-public-service-prod06.ol.epicgames.com/catalog/api/shared/namespace";
const EXCHANGE: &str = "https://account-public-service-prod03.ol.epicgames.com/account/api/oauth/exchange";
const ECOMMERCE: &str = "https://ecommerceintegration-public-service-ecomprod02.ol.epicgames.com/ecommerceintegration/api/public/platforms/EPIC/identities";
const UNAVAILABLE: &str = "Epic Games is temporarily unavailable. Try again in a moment.";
const MANIFEST_TARGET_PREFIX: &str = "epic-manifest-sha1:";

pub(crate) fn update_manifest_hash(target: &str) -> Option<&str> {
    target.strip_prefix(MANIFEST_TARGET_PREFIX).filter(|hash| valid_manifest_hash(hash))
}

pub(crate) fn matches_manifest_hash(hash: Option<&str>, expected: &str) -> bool {
    hash.is_some_and(|hash| hash.eq_ignore_ascii_case(expected))
}

fn valid_manifest_hash(hash: &str) -> bool {
    hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) struct LiveManifest {
    pub target: String,
    pub files: BTreeMap<String, String>,
}

pub(crate) fn payload_fingerprint(files: &BTreeMap<String, String>) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    for (name, hash) in files {
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(hash.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

fn manifest_file_hashes(manifest: &epic_manifest::Manifest) -> Option<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    for file in manifest.files.iter().filter(|file| file.symlink.is_empty()) {
        let path = epic_manifest::safe_relative(&file.name)?.join("/").to_lowercase();
        if file.sha == [0; 20] { return None; }
        let hash = file.sha.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        if files.insert(path, hash).is_some() { return None; }
    }
    (!files.is_empty()).then_some(files)
}

pub(crate) fn http() -> Result<Client, String> {
    Client::builder().user_agent(epic_download::USER_AGENT).connect_timeout(Duration::from_secs(20))
        .build().map_err(|_| UNAVAILABLE.into())
}

async fn get_json(request: reqwest::RequestBuilder) -> Result<Value, String> {
    let response = request.timeout(Duration::from_secs(60)).send().await.map_err(|_| UNAVAILABLE)?;
    match response.status().as_u16() {
        200..=299 => {}
        401 | 403 => return Err("Sign in to Epic Games again in Settings to install and play this game".into()),
        404 => return Err("Epic has no Windows download for this game".into()),
        _ => return Err(UNAVAILABLE.into()),
    }
    let bytes = response.bytes().await.map_err(|_| UNAVAILABLE)?;
    serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE.into())
}

fn plain_id(value: &str) -> bool {
    !value.is_empty() && value.len() < 128 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// One authenticated Windows Live assets request for all installed Epic games.
pub(crate) async fn windows_versions(app: &AppHandle) -> Result<std::collections::HashMap<String, String>, String> {
    let (token, _, _) = crate::external_stores::epic_account(&app.state::<AppState>()).await?;
    let http = http()?;
    let assets = get_json(http.get(format!("{LAUNCHER}/Windows")).bearer_auth(token).query(&[("label", "Live")])).await?;
    Ok(assets.as_array().ok_or(UNAVAILABLE)?.iter().filter_map(|asset| Some((
        asset.get("appName")?.as_str()?.to_owned(),
        asset.get("buildVersion")?.as_str()?.to_owned(),
    ))).collect())
}

/// Namespace, catalog item and live build version for one game on the account.
async fn locate(http: &Client, token: &str, app_name: &str) -> Result<(String, String, String), String> {
    let assets = get_json(http.get(format!("{LAUNCHER}/Windows")).bearer_auth(token).query(&[("label", "Live")])).await?;
    let item = assets.as_array().and_then(|a| a.iter().find(|i| i["appName"] == app_name))
        .ok_or("This game isn't on your Epic account, or has no Windows version")?;
    let field = |k: &str| item.get(k).and_then(Value::as_str).filter(|v| plain_id(v)).map(str::to_owned).ok_or(UNAVAILABLE);
    Ok((field("namespace")?, field("catalogItemId")?, item.get("buildVersion").and_then(Value::as_str).unwrap_or_default().to_owned()))
}

/// Store attributes that change how the game must be started.
async fn attributes(http: &Client, token: &str, namespace: &str, item: &str) -> Value {
    let url = format!("{CATALOG}/{namespace}/bulk/items");
    let data = get_json(http.get(url).bearer_auth(token).query(&[("id", item), ("includeDLCDetails", "false"), ("includeMainGameDetails", "false"), ("country", "US"), ("locale", "en")])).await;
    let info = data.ok().and_then(|d| d.get(item).cloned()).unwrap_or(Value::Null);
    let attr = |k: &str| info.pointer(&format!("/customAttributes/{k}/value")).and_then(Value::as_str).map(str::to_owned);
    json!({
        "title": info.get("title").and_then(Value::as_str),
        "requires_ot": attr("OwnershipToken").is_some_and(|v| v.eq_ignore_ascii_case("true")),
        "can_run_offline": attr("CanRunOffline").map_or(true, |v| v.eq_ignore_ascii_case("true")),
        "additional_command_line": attr("AdditionalCommandline").unwrap_or_default(),
    })
}

/// Manifest URLs (the CDN mirrors, signed), the hash of the manifest and keys for encrypted builds.
pub(crate) fn manifest_location(v: &Value) -> Result<(Vec<String>, Source, String), String> {
    let element = v.pointer("/elements/0").ok_or(UNAVAILABLE)?;
    let hash = element.get("hash").and_then(Value::as_str).unwrap_or_default().to_owned();
    let mut urls = Vec::new();
    let mut source = Source { base_urls: Vec::new(), secrets: Secrets::new() };
    for m in element.get("manifests").and_then(Value::as_array).ok_or(UNAVAILABLE)? {
        let Some(uri) = m.get("uri").and_then(Value::as_str).filter(|u| u.starts_with("https://")) else { continue };
        let base = uri.rsplit_once('/').map(|(b, _)| b.to_owned()).ok_or(UNAVAILABLE)?;
        if !source.base_urls.contains(&base) { source.base_urls.push(base); }
        let query: Vec<String> = m.get("queryParams").and_then(Value::as_array).into_iter().flatten()
            .filter_map(|p| Some(format!("{}={}", p.get("name")?.as_str()?, p.get("value")?.as_str()?))).collect();
        urls.push(if query.is_empty() { uri.to_owned() } else { format!("{uri}?{}", query.join("&")) });
    }
    if let Some(secrets) = element.get("secrets").and_then(Value::as_object) {
        source.secrets = secrets.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect();
    }
    if urls.is_empty() { return Err(UNAVAILABLE.into()); }
    Ok((urls, source, hash))
}

async fn live_manifest_location(http: &Client, token: &str, namespace: &str, item: &str, app_name: &str)
    -> Result<(Vec<String>, Source, String), String> {
    if ![namespace, item, app_name].into_iter().all(plain_id) { return Err(UNAVAILABLE.into()); }
    let api = get_json(http.get(format!("{LAUNCHER}/v2/platform/Windows/namespace/{namespace}/catalogItem/{item}/app/{app_name}/label/Live")).bearer_auth(token)).await?;
    manifest_location(&api)
}

async fn fetch_manifest(http: &Client, urls: &[String], source: &Source, hash: &str)
    -> Result<epic_manifest::Manifest, String> {
    for url in urls {
        let Ok(response) = http.get(url).timeout(Duration::from_secs(120)).send().await else { continue };
        if !response.status().is_success() { continue; }
        let Ok(bytes) = response.bytes().await else { continue };
        let expected = (!hash.is_empty()).then_some(hash);
        return epic_manifest::parse(&bytes, expected, &source.secrets).map_err(|e| e.to_string());
    }
    Err(UNAVAILABLE.into())
}

/// Verifies a new Windows Live manifest even if Epic kept the same version label.
pub(crate) async fn same_version_manifest(app: &AppHandle, g: &Game, row: &Value, version: &str, recovery: bool)
    -> Result<Option<LiveManifest>, String> {
    let (token, _, _) = crate::external_stores::epic_account(&app.state::<AppState>()).await?;
    let http = http()?;
    let (namespace, item) = if recovery {
        let (namespace, item, live_version) = locate(&http, &token, &g.source_id).await?;
        if live_version != version { return Err(UNAVAILABLE.into()); }
        (namespace, item)
    } else {
        (row["namespace"].as_str().ok_or(UNAVAILABLE)?.to_owned(),
            row["catalog_item_id"].as_str().ok_or(UNAVAILABLE)?.to_owned())
    };
    let (urls, source, hash) = live_manifest_location(&http, &token, &namespace, &item, &g.source_id).await?;
    if !valid_manifest_hash(&hash) { return Err(UNAVAILABLE.into()); }
    if !recovery && matches_manifest_hash(row["epic_manifest_sha1"].as_str(), &hash) {
        return Ok(None);
    }
    let manifest = fetch_manifest(&http, &urls, &source, &hash).await?;
    if manifest.build_version != version || manifest.app_name != g.source_id { return Err(UNAVAILABLE.into()); }
    let files = manifest_file_hashes(&manifest).ok_or(UNAVAILABLE)?;
    Ok(Some(LiveManifest { target: format!("{MANIFEST_TARGET_PREFIX}{}", hash.to_ascii_lowercase()), files }))
}

/// Downloads and assembles the game in `dir`; returns its row for the install registry.
pub(crate) async fn install(app: &AppHandle, g: &Game, dir: &Path, language: Option<&str>, cancel: &AtomicBool,
    report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<Value, String> {
    install_version(app, g, dir, language, None, cancel, report).await
}

pub(crate) async fn install_version(app: &AppHandle, g: &Game, dir: &Path, language: Option<&str>, expected: Option<&str>,
    cancel: &AtomicBool, report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<Value, String> {
    let state = app.state::<AppState>();
    let (token, _, _) = crate::external_stores::epic_account(&state).await?;
    let http = http()?;
    let (namespace, item, _) = locate(&http, &token, &g.source_id).await?;
    let (urls, source, hash) = live_manifest_location(&http, &token, &namespace, &item, &g.source_id).await?;
    let manifest_hash = valid_manifest_hash(&hash).then(|| hash.to_ascii_lowercase());
    let expected_manifest = expected.and_then(update_manifest_hash);
    if expected_manifest.is_some_and(|target| !matches_manifest_hash(manifest_hash.as_deref(), target)) {
        return Err("The available update changed. Check for updates again.".into());
    }
    let m = fetch_manifest(&http, &urls, &source, &hash).await?;
    let official_app = m.app_name == g.source_id;
    if expected_manifest.is_some() && !official_app
        || expected_manifest.is_none() && expected.is_some_and(|version| version != m.build_version) {
        return Err("The available update changed. Check for updates again.".into());
    }
    let files: Vec<_> = m.files.iter().filter(|file| file.symlink.is_empty()).map(|file| file.name.clone()).collect();
    crate::store_game_operations::validate_inventory_paths(dir, files.iter().map(String::as_str))?;
    let plan_bytes = m.files.iter().map(|f| f.size()).sum::<u64>();
    crate::store_game_operations::ensure_space(dir, plan_bytes)?;
    let attrs = attributes(&http, &token, &namespace, &item).await;
    let mut forward = |p: epic_manifest::Progress| report(p.percent(), p.downloaded, p.download_total);
    // The existing journal can reuse same-sized files from an earlier download.
    // Only a fresh transfer verified every file against this particular manifest.
    let fresh = !dir.join(".aster-resume").try_exists().unwrap_or(true);
    epic_download::install(&http, &m, &source, dir, cancel, &mut forward).await?;
    crate::store_game_operations::record_inventory(dir, &files, cancel)?;
    let executable = m.launch_exe.replace('\\', "/");
    let manifest_hash = manifest_hash.filter(|_| fresh && official_app);
    let payload = if manifest_hash.is_some() {
        manifest_file_hashes(&m).as_ref().map(payload_fingerprint)
    } else {
        None
    };
    Ok(json!({
        "app_name": g.source_id, "title": attrs["title"].as_str().unwrap_or(&g.name), "version": m.build_version,
        "epic_manifest_sha1": manifest_hash, "epic_payload_fingerprint": payload,
        "install_path": dir.to_string_lossy(), "executable": executable, "launch_parameters": m.launch_command,
        "install_size": plan_bytes, "namespace": namespace, "catalog_item_id": item,
        "requires_ot": attrs["requires_ot"], "can_run_offline": attrs["can_run_offline"],
        "additional_command_line": attrs["additional_command_line"],
        "prereq": { "name": m.prereq_name, "path": m.prereq_path, "args": m.prereq_args },
        "platform": "Windows", "language": language,
    }))
}

/// Splits a command line the way Windows programs read it: spaces separate, quotes group.
pub(crate) fn split_args(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut any) = (false, false);
    for c in line.chars() {
        match c {
            '"' => { quoted = !quoted; any = true; }
            c if c.is_whitespace() && !quoted => { if any { out.push(std::mem::take(&mut current)); any = false; } }
            c => { current.push(c); any = true; }
        }
    }
    if any { out.push(current); }
    out
}

/// The arguments Epic's launcher adds for a game: exchange code, app, account, locale, sandbox.
pub(crate) fn epic_arguments(app_name: &str, code: &str, account_id: &str, display_name: &str, locale: &str, namespace: &str, ovt: Option<&Path>) -> Vec<String> {
    let mut args = vec![
        "-AUTH_LOGIN=unused".to_owned(), format!("-AUTH_PASSWORD={code}"), "-AUTH_TYPE=exchangecode".into(),
        format!("-epicapp={app_name}"), "-epicenv=Prod".into(),
    ];
    if let Some(path) = ovt { args.push(format!("-epicovt={}", path.display())); }
    args.extend(["-EpicPortal".to_owned(), format!("-epicusername={display_name}"), format!("-epicuserid={account_id}"),
        format!("-epiclocale={locale}"), format!("-epicsandboxid={namespace}")]);
    args
}

fn locale() -> String {
    std::env::var("LANG").ok().and_then(|l| l.split(['_', '.', '-']).next().map(str::to_owned)).filter(|l| l.len() == 2).unwrap_or_else(|| "en".into())
}

async fn launch_tokens(app: &AppHandle, row: &Value) -> Result<(Vec<String>, Option<std::path::PathBuf>), String> {
    let state = app.state::<AppState>();
    let (token, account_id, display_name) = crate::external_stores::epic_account(&state).await?;
    let http = http()?;
    let code = get_json(http.get(EXCHANGE).bearer_auth(&token)).await?.get("code").and_then(Value::as_str)
        .filter(|c| plain_id(c)).ok_or(UNAVAILABLE)?.to_owned();
    let namespace = row["namespace"].as_str().unwrap_or_default();
    let item = row["catalog_item_id"].as_str().unwrap_or_default();
    let mut ovt = None;
    if row["requires_ot"].as_bool() == Some(true) && plain_id(namespace) && plain_id(item) {
        let response = http.post(format!("{ECOMMERCE}/{account_id}/ownershipToken")).bearer_auth(&token)
            .form(&[("nsCatalogItemId", format!("{namespace}:{item}"))]).timeout(Duration::from_secs(30)).send().await.map_err(|_| UNAVAILABLE)?;
        if !response.status().is_success() { return Err(UNAVAILABLE.into()); }
        let dir = app.state::<AppState>().dir().join("epic-games").join("ownership");
        std::fs::create_dir_all(&dir).map_err(|_| UNAVAILABLE)?;
        let path = dir.join(format!("{namespace}{item}.ovt"));
        std::fs::write(&path, response.bytes().await.map_err(|_| UNAVAILABLE)?).map_err(|_| UNAVAILABLE)?;
        ovt = Some(path);
    }
    let app_name = row["app_name"].as_str().unwrap_or_default();
    // The language chosen in the install dialog, else the system's.
    let language = row["language"].as_str().filter(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .map(str::to_owned).unwrap_or_else(locale);
    Ok((epic_arguments(app_name, &code, &account_id, &display_name, &language, namespace, ovt.as_deref()), ovt))
}

/// Starts an installed game with the parameters Epic's online services expect.
pub(crate) fn launch(app: &AppHandle, row: &Value, exe: &Path, extra: &[std::ffi::OsString]) -> Result<Option<u32>, String> {
    // Token requests take a moment: done off the calling thread, waited for briefly.
    let (tx, rx) = std::sync::mpsc::channel();
    let (task_app, task_row) = (app.clone(), row.clone());
    std::thread::spawn(move || { let _ = tx.send(tauri::async_runtime::block_on(launch_tokens(&task_app, &task_row))); });
    let can_run_offline = row["can_run_offline"].as_bool() == Some(true);
    let (epic, context) = match rx.recv_timeout(Duration::from_secs(20)) {
        Ok(Ok((args, _))) => (args, "exchange_arguments_supplied"),
        Ok(Err(error)) => {
            if !can_run_offline {
                crate::log::warn("Epic launch context=blocked_auth_error");
                return Err(error);
            }
            (Vec::new(), "offline_auth_error")
        }
        Err(error) => {
            let timed_out = error == std::sync::mpsc::RecvTimeoutError::Timeout;
            if !can_run_offline {
                crate::log::warn(if timed_out { "Epic launch context=blocked_auth_timeout" } else { "Epic launch context=blocked_auth_interrupted" });
                return Err(UNAVAILABLE.into());
            }
            (Vec::new(), if timed_out { "offline_auth_timeout" } else { "offline_auth_interrupted" })
        }
    };
    let mut command = Command::new(exe);
    // Epic launchers such as RunFallGuys are console executables. Keep the
    // bootstrap process console-free while allowing the game's own windows.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    command.args(split_args(row["launch_parameters"].as_str().unwrap_or_default()))
        .args(split_args(row["additional_command_line"].as_str().unwrap_or_default()))
        .args(epic).args(extra);
    if let Some(parent) = exe.parent() { command.current_dir(parent); }
    let child = command.spawn().map_err(|error| format!("Couldn't start the game: {error}"))?;
    crate::log::info(&format!("Epic launch context={context} pid={}", child.id()));
    Ok(Some(child.id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_api_answers_give_signed_urls_cdn_folders_and_keys() {
        let v = json!({"elements":[{"hash":"ab","manifests":[
            {"uri":"https://cdn1.example/Builds/X/CloudDir/a.manifest","queryParams":[{"name":"f_token","value":"1_2"}]},
            {"uri":"https://cdn2.example/Builds/X/CloudDir/a.manifest"},
            {"uri":"http://insecure.example/a.manifest"}],
            "secrets":{"00000001000000020000000300000004":"00ff"}}]});
        let (urls, source, hash) = manifest_location(&v).unwrap();
        assert_eq!(urls, vec!["https://cdn1.example/Builds/X/CloudDir/a.manifest?f_token=1_2", "https://cdn2.example/Builds/X/CloudDir/a.manifest"]);
        assert_eq!(source.base_urls, vec!["https://cdn1.example/Builds/X/CloudDir", "https://cdn2.example/Builds/X/CloudDir"]);
        assert_eq!(source.secrets["00000001000000020000000300000004"], "00ff");
        assert_eq!(hash, "ab");
        assert!(manifest_location(&json!({"elements":[]})).is_err());
    }

    #[test]
    fn update_target_requires_a_complete_manifest_hash() {
        let hash = "c790f61b79772f9a20df0b4e6be4b2ecd9fb972e";
        assert_eq!(update_manifest_hash(&format!("{MANIFEST_TARGET_PREFIX}{hash}")), Some(hash));
        let upper = format!("{MANIFEST_TARGET_PREFIX}{}", hash.to_ascii_uppercase());
        assert!(matches_manifest_hash(update_manifest_hash(&upper), hash));
        assert!(!matches_manifest_hash(None, hash));
        assert_eq!(update_manifest_hash("1.820.5.1v5"), None);
        assert_eq!(update_manifest_hash("epic-manifest-sha1:1234"), None);
    }

    #[test]
    fn launch_arguments_match_what_epic_games_expect() {
        let args = epic_arguments("Fortnite", "CODE", "acc", "Player One", "it", "fn", None);
        assert_eq!(args, ["-AUTH_LOGIN=unused", "-AUTH_PASSWORD=CODE", "-AUTH_TYPE=exchangecode", "-epicapp=Fortnite", "-epicenv=Prod",
            "-EpicPortal", "-epicusername=Player One", "-epicuserid=acc", "-epiclocale=it", "-epicsandboxid=fn"]);
        assert!(epic_arguments("a", "c", "i", "n", "en", "s", Some(Path::new("C:/x.ovt"))).contains(&"-epicovt=C:/x.ovt".to_owned()));
        assert_eq!(split_args(r#"-a "two words" -b=1  "#), ["-a", "two words", "-b=1"]);
        assert!(split_args("").is_empty());
    }
}
