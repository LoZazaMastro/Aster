//! Epic Games installs and launches inside Aster, natively, with the account signed in
//! in Settings (external_stores keeps its session): build lookup on Epic's launcher API,
//! manifest download, chunk download and assembly (epic_download.rs), and launch with the
//! exchange-code parameters Epic's own launcher passes to games.
use std::{
    collections::BTreeMap,
    path::Path,
    process::Command,
    sync::{atomic::AtomicBool, Arc},
    time::Duration,
};

use reqwest::Client;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::{
    diagnostics::transfers::{self, Step},
    epic_download::{self, Source},
    epic_manifest::{self, Secrets},
    failure::{Code, Failure},
    model::Game,
    store::AppState,
};

pub(crate) const LAUNCHER: &str = "https://launcher-public-service-prod06.ol.epicgames.com/launcher/api/public/assets";
pub(crate) const CATALOG: &str = "https://catalog-public-service-prod06.ol.epicgames.com/catalog/api/shared/namespace";
const EXCHANGE: &str = "https://account-public-service-prod03.ol.epicgames.com/account/api/oauth/exchange";
const ECOMMERCE: &str = "https://ecommerceintegration-public-service-ecomprod02.ol.epicgames.com/ecommerceintegration/api/public/platforms/EPIC/identities";
pub(crate) const UNAVAILABLE: Failure = Failure::fixed(Code::EpicUnavailable, "Epic Games is temporarily unavailable. Try again in a moment.");
pub(crate) const SIGN_IN_AGAIN: Failure = Failure::fixed(Code::EpicSignInAgain, "Sign in to Epic Games again in Settings to install and play this game");
const NO_WINDOWS_DOWNLOAD: Failure = Failure::fixed(Code::EpicNoDownload, "Epic has no Windows download for this game");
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

pub(crate) fn manifest_file_hashes(manifest: &epic_manifest::Manifest) -> Option<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    for file in manifest.files.iter().filter(|file| file.symlink.is_empty()) {
        let path = epic_manifest::safe_relative(&file.name)?.join("/").to_lowercase();
        if file.sha == [0; 20] { return None; }
        let hash = file.sha.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        if files.insert(path, hash).is_some() { return None; }
    }
    (!files.is_empty()).then_some(files)
}

pub(crate) fn http() -> Result<Client, Failure> {
    Client::builder().user_agent(epic_download::USER_AGENT).connect_timeout(Duration::from_secs(20))
        .build().map_err(|_| UNAVAILABLE)
}

pub(crate) async fn get_json(request: reqwest::RequestBuilder) -> Result<Value, Failure> {
    request_json(request, NO_WINDOWS_DOWNLOAD).await
}

fn check_status(status: u16, missing: Failure) -> Result<(), Failure> {
    match status {
        200..=299 => Ok(()),
        401 | 403 => Err(SIGN_IN_AGAIN),
        404 => Err(missing),
        _ => Err(UNAVAILABLE),
    }
}

pub(crate) async fn request_json(request: reqwest::RequestBuilder, missing: Failure) -> Result<Value, Failure> {
    let response = request.timeout(Duration::from_secs(60)).send().await.map_err(|_| UNAVAILABLE)?;
    check_status(response.status().as_u16(), missing)?;
    let bytes = response.bytes().await.map_err(|_| UNAVAILABLE)?;
    serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)
}

pub(crate) fn plain_id(value: &str) -> bool {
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
async fn locate(http: &Client, token: &str, app_name: &str) -> Result<(String, String, String), Failure> {
    let assets = get_json(http.get(format!("{LAUNCHER}/Windows")).bearer_auth(token).query(&[("label", "Live")])).await?;
    let item = assets.as_array().and_then(|a| a.iter().find(|i| i["appName"] == app_name))
        .ok_or("This game isn't on your Epic account, or has no Windows version")?;
    let field = |k: &str| item.get(k).and_then(Value::as_str).filter(|v| plain_id(v)).map(str::to_owned).ok_or(UNAVAILABLE);
    Ok((field("namespace")?, field("catalogItemId")?, item.get("buildVersion").and_then(Value::as_str).unwrap_or_default().to_owned()))
}

/// Store attributes that change how the game must be started.
async fn attributes(http: &Client, token: &str, namespace: &str, item: &str) -> Result<Value, Failure> {
    let url = format!("{CATALOG}/{namespace}/bulk/items");
    let request = http.get(url).bearer_auth(token).query(&[("id", item), ("includeDLCDetails", "false"),
        ("includeMainGameDetails", "false"), ("country", "US"), ("locale", "en")]);
    // A missing catalog entry says nothing about the availability of the Windows build.
    let data = request_json(request, UNAVAILABLE).await?;
    catalog_attributes(&data, namespace, item)
}

fn catalog_attributes(data: &Value, namespace: &str, item: &str) -> Result<Value, Failure> {
    let info = data.get(item).filter(|v| v.is_object()).ok_or(UNAVAILABLE)?;
    if info.get("id").is_some_and(|id| id.as_str() != Some(item))
        || info.get("namespace").is_some_and(|ns| ns.as_str() != Some(namespace))
        || (info.get("id").is_none() && !info["title"].as_str().is_some_and(|s| !s.trim().is_empty())) {
        return Err(UNAVAILABLE.into());
    }
    // Some games have no custom attributes. A malformed routing or launch
    // attribute, however, must never be treated as an absent one.
    if let Some(attrs) = info.get("customAttributes") {
        let attrs = attrs.as_object().ok_or(UNAVAILABLE)?;
        for key in ["ThirdPartyManagedApp", "ThirdPartyManagedProvider", "partnerLinkType",
                    "OwnershipToken", "CanRunOffline", "AdditionalCommandLine", "AdditionalCommandline"] {
            if attrs.get(key).is_some_and(|entry| !entry["value"].is_string()) {
                return Err(UNAVAILABLE.into());
            }
        }
    }
    Ok(store_attributes(info))
}

fn store_attributes(info: &Value) -> Value {
    let attr = |k: &str| info.pointer(&format!("/customAttributes/{k}/value")).and_then(Value::as_str)
        .map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
    json!({
        "title": info.get("title").and_then(Value::as_str),
        "requires_ot": attr("OwnershipToken").is_some_and(|v| v.eq_ignore_ascii_case("true")),
        "can_run_offline": attr("CanRunOffline").map_or(true, |v| v.eq_ignore_ascii_case("true")),
        // Epic spells it with a capital L for games (Legendary: Game.additional_command_line) and with a
        // small one for the partner launchers.
        "additional_command_line": attr("AdditionalCommandLine").or_else(|| attr("AdditionalCommandline")).unwrap_or_default(),
        // Legendary's `third_party_store`, Heroic's `thirdPartyManagedApp`.
        "third_party_store": attr("ThirdPartyManagedApp").or_else(|| attr("ThirdPartyManagedProvider")),
        "partner_link_type": attr("partnerLinkType"),
    })
}

/// A store other than Epic installs and starts this game (EA app, Ubisoft Connect).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThirdParty { Ea, Ubisoft, Other }

fn third_party(attrs: &Value) -> Option<ThirdParty> {
    let store = attrs["third_party_store"].as_str()?.trim().to_ascii_lowercase();
    Some(match store.as_str() {
        "origin" | "the ea app" => ThirdParty::Ea,
        "ubisoftconnect" => ThirdParty::Ubisoft,
        _ => ThirdParty::Other,
    })
}

/// Legendary and Heroic never download these from Epic: the other store installs them, in its own folder.
fn third_party_refusal(kind: ThirdParty) -> &'static str {
    match kind {
        ThirdParty::Ea => "This game is installed and played through the EA app",
        ThirdParty::Ubisoft => "This game is installed and played through Ubisoft Connect",
        ThirdParty::Other => "This game is installed and played through another store's app",
    }
}

const NEEDS_UBISOFT_CONNECT: &str = "This game starts through Ubisoft Connect. Install Ubisoft Connect, then try again.";

/// Downloaded from Epic, but started through Ubisoft Connect: a Ubisoft partner link, the Uplay
/// prerequisite or Uplay's launch stub (Legendary's `uplay_required`).
fn needs_ubisoft_connect(partner_link_type: Option<&str>, prereq_path: &str, executable: &str) -> bool {
    let prereq = prereq_path.to_ascii_lowercase();
    let program = executable.rsplit(['/', '\\']).next().unwrap_or_default();
    partner_link_type.is_some_and(|kind| kind.trim().eq_ignore_ascii_case("ubisoft"))
        || prereq.contains("uplay") || prereq.contains("ubisoft")
        || program.eq_ignore_ascii_case("UplayLaunch.exe")
}

fn row_needs_ubisoft_connect(row: &Value) -> bool {
    row["requires_ubisoft_connect"].as_bool() == Some(true) || needs_ubisoft_connect(
        row["partner_link_type"].as_str(),
        row.pointer("/prereq/path").and_then(Value::as_str).unwrap_or_default(),
        row["executable"].as_str().unwrap_or_default(),
    )
}

#[cfg(any(windows, test))]
fn valid_ubisoft_handler(path: &Path, is_file: impl FnOnce(&Path) -> bool) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    path.is_absolute() && ["UbisoftConnect.exe", "upc.exe", "Uplay.exe", "UbisoftGameLauncher.exe", "UbisoftGameLauncher64.exe"]
        .iter().any(|known| name.eq_ignore_ascii_case(known)) && is_file(path)
}

/// Resolve the active uplay: handler through the Windows shell. The registry
/// key can survive uninstallation, and the client may be installed on any drive.
#[cfg(windows)]
fn ubisoft_connect_installed() -> bool {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE};
    let mut buffer = vec![0u16; 32768];
    let mut length = buffer.len() as u32;
    let status = unsafe {
        AssocQueryStringW(ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, windows_sys::w!("uplay"),
            std::ptr::null(), buffer.as_mut_ptr(), &mut length)
    };
    if status != 0 || length < 2 || length as usize > buffer.len() { return false; }
    let executable = OsString::from_wide(&buffer[..length as usize - 1]);
    valid_ubisoft_handler(Path::new(&executable), Path::is_file)
}

#[cfg(not(windows))]
fn ubisoft_connect_installed() -> bool { true }

/// Manifest URLs (the CDN mirrors, signed), the hash of the manifest and keys for encrypted builds.
pub(crate) fn manifest_location(v: &Value) -> Result<(Vec<String>, Source, String), Failure> {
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

pub(crate) async fn live_manifest_location(http: &Client, token: &str, namespace: &str, item: &str, app_name: &str)
    -> Result<(Vec<String>, Source, String), Failure> {
    if ![namespace, item, app_name].into_iter().all(plain_id) { return Err(UNAVAILABLE.into()); }
    let api = get_json(http.get(format!("{LAUNCHER}/v2/platform/Windows/namespace/{namespace}/catalogItem/{item}/app/{app_name}/label/Live")).bearer_auth(token)).await?;
    manifest_location(&api)
}

async fn fetch_manifest(http: &Client, urls: &[String], source: &Source, hash: &str)
    -> Result<epic_manifest::Manifest, Failure> {
    fetch_manifest_bytes(http, urls, source, hash).await.map(|(manifest, _)| manifest)
}

/// The manifest and the bytes it was read from, as the CDN served them.
pub(crate) async fn fetch_manifest_bytes(http: &Client, urls: &[String], source: &Source, hash: &str)
    -> Result<(epic_manifest::Manifest, Vec<u8>), Failure> {
    for url in urls {
        let Ok(response) = http.get(url).timeout(Duration::from_secs(120)).send().await else { continue };
        if !response.status().is_success() { continue; }
        let Ok(bytes) = response.bytes().await else { continue };
        let expected = (!hash.is_empty()).then_some(hash);
        return epic_manifest::parse(&bytes, expected, &source.secrets).map(|manifest| (manifest, bytes.to_vec()))
            .map_err(|e| e.to_string().into());
    }
    Err(UNAVAILABLE.into())
}

/// Manifests of the builds Aster installed, kept so the next update can tell which chunks the
/// installed files already hold (Legendary keeps them the same way): one folder per game, one
/// file per manifest, named by the hash Epic announced for it.
fn kept_manifest(data: &Path, app_name: &str, hash: &str) -> Option<std::path::PathBuf> {
    (plain_id(app_name) && valid_manifest_hash(hash))
        .then(|| data.join("epic-games").join("manifests").join(app_name).join(format!("{}.manifest", hash.to_ascii_lowercase())))
}

/// Keeps the manifest of the build just downloaded, and drops the ones of builds that are
/// neither it nor the one still installed (`keep`).
fn keep_manifest(data: &Path, app_name: &str, hash: &str, bytes: &[u8], keep: Option<&str>) {
    let Some(path) = kept_manifest(data, app_name, hash) else { return };
    let Some(folder) = path.parent() else { return };
    if std::fs::create_dir_all(folder).is_err() { return; }
    let temporary = path.with_extension("manifest.new");
    if std::fs::write(&temporary, bytes).and_then(|_| std::fs::rename(&temporary, &path)).is_err() {
        let _ = std::fs::remove_file(&temporary);
        return;
    }
    let kept = [Some(path.clone()), keep.and_then(|hash| kept_manifest(data, app_name, hash))];
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let other = entry.path();
        if other.extension().is_some_and(|x| x == "manifest") && !kept.iter().flatten().any(|k| *k == other) {
            let _ = std::fs::remove_file(other);
        }
    }
}

/// The manifest of the installed build, when Aster kept it and it still is the file Epic
/// announced under that hash. Games installed before manifests were kept have none: their
/// update reuses whole files only.
fn installed_manifest(data: &Path, app_name: &str, row: &Value, secrets: &Secrets) -> Option<epic_manifest::Manifest> {
    let hash = row["epic_manifest_sha1"].as_str()?;
    let path = kept_manifest(data, app_name, hash)?;
    let info = std::fs::symlink_metadata(&path).ok()?;
    if !info.is_file() || info.len() > MAX_LOCAL_MANIFEST { return None; }
    let manifest = epic_manifest::parse(&std::fs::read(path).ok()?, Some(hash), secrets).ok()?;
    (manifest.app_name == app_name).then_some(manifest)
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
pub(crate) async fn install(app: &AppHandle, g: &Game, dir: &Path, language: Option<&str>, cancel: &Arc<AtomicBool>,
    report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<Value, Failure> {
    install_version(app, g, dir, language, None, None, cancel, report).await
}

/// `installed` is the copy an update starts from: its folder and its registry row.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn install_version(app: &AppHandle, g: &Game, dir: &Path, language: Option<&str>, expected: Option<&str>,
    installed: Option<(&Path, &Value)>, cancel: &Arc<AtomicBool>, report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<Value, Failure> {
    let state = app.state::<AppState>();
    let (token, _, _) = crate::external_stores::epic_account(&state).await?;
    let http = http()?;
    transfers::step(&g.id, Step::Catalog);
    let (namespace, item, _) = locate(&http, &token, &g.source_id).await?;
    // Before any download or space check: nothing of a game another store manages lands here.
    let attrs = attributes(&http, &token, &namespace, &item).await?;
    if let Some(kind) = third_party(&attrs) {
        crate::log::info(&format!("Epic install {} refused: managed by {kind:?}", g.source_id));
        return Err(third_party_refusal(kind).into());
    }
    transfers::step(&g.id, Step::Manifest);
    let (urls, source, hash) = live_manifest_location(&http, &token, &namespace, &item, &g.source_id).await?;
    let manifest_hash = valid_manifest_hash(&hash).then(|| hash.to_ascii_lowercase());
    let expected_manifest = expected.and_then(update_manifest_hash);
    if expected_manifest.is_some_and(|target| !matches_manifest_hash(manifest_hash.as_deref(), target)) {
        return Err("The available update changed. Check for updates again.".into());
    }
    let (m, manifest_bytes) = fetch_manifest_bytes(&http, &urls, &source, &hash).await?;
    let official_app = m.app_name == g.source_id;
    if expected_manifest.is_some() && !official_app
        || expected_manifest.is_none() && expected.is_some_and(|version| version != m.build_version) {
        return Err("The available update changed. Check for updates again.".into());
    }
    let files: Vec<_> = m.files.iter().filter(|file| file.symlink.is_empty()).map(|file| file.name.clone()).collect();
    crate::store_game_operations::validate_inventory_paths(dir, files.iter().map(String::as_str))?;
    let plan_bytes = m.files.iter().map(|f| f.size()).sum::<u64>();
    // What the folder already has is checked first, and what isn't this build's leaves it: the
    // space count then credits only files that stay, so an update is asked for room for what
    // changes and never for less than it will write.
    let existing = epic_download::check_existing(&m, dir, cancel).await?;
    transfers::step(&g.id, Step::Space);
    let _space = if installed.is_some_and(|(_, row)| row.get("dlcs").is_some()) {
        // The stage also holds the copy's DLC: they are no room for the game's own files.
        crate::store_game_operations::disk_space::ensure_space_beside(dir, crate::epic_dlc::missing_bytes(&m, dir)).await?
    } else {
        crate::store_game_operations::disk_space::ensure_space(dir, plan_bytes).await?
    };
    let mut forward = |p: epic_manifest::Progress| report(p.percent(), p.downloaded, p.download_total);
    let data = state.dir().to_owned();
    let previous = match installed {
        Some((_, row)) if official_app => {
            let (data, app_name, row, secrets) = (data.clone(), g.source_id.clone(), row.clone(), source.secrets.clone());
            tokio::task::spawn_blocking(move || installed_manifest(&data, &app_name, &row, &secrets)).await.ok().flatten()
        }
        _ => None,
    };
    let reuse = previous.as_ref().zip(installed).map(|(manifest, (folder, _))| epic_download::Installed { manifest, dir: folder });
    // A journal (a resumed download, or an update's stage seeded from the installed copy) only
    // names candidates: the download hashes each one against this manifest before keeping it,
    // so what ends up in `dir` is this manifest's payload either way.
    transfers::step(&g.id, Step::Payload);
    epic_download::install_checked(&http, &m, &source, dir, existing, reuse.as_ref(), cancel, &mut forward).await?;
    if let Some(hash) = manifest_hash.as_deref().filter(|_| official_app) {
        let keep = installed.and_then(|(_, row)| row["epic_manifest_sha1"].as_str());
        keep_manifest(&data, &g.source_id, hash, &manifest_bytes, keep);
    }
    transfers::step(&g.id, Step::Inventory);
    crate::store_game_operations::record_inventory(dir, files, cancel).await?;
    let executable = m.launch_exe.replace('\\', "/");
    let ubisoft_connect = needs_ubisoft_connect(attrs["partner_link_type"].as_str(), &m.prereq_path, &executable);
    let manifest_hash = manifest_hash.filter(|_| official_app);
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
        "partner_link_type": attrs["partner_link_type"], "requires_ubisoft_connect": ubisoft_connect,
        "prereq": { "name": m.prereq_name, "path": m.prereq_path, "args": m.prereq_args },
        "platform": "Windows", "language": language, "install_tags": install_tags(&m),
    }))
}

/// The selective-download tags the publisher put on the game's files, as Legendary and Epic's
/// launcher read them. Games that tag their language files this way offer a language choice in
/// their Properties (game_language.rs).
fn install_tags(m: &epic_manifest::Manifest) -> Vec<String> {
    let mut tags: Vec<String> = m.files.iter().flat_map(|file| &file.install_tags)
        .filter(|tag| !tag.is_empty() && tag.len() <= 32).cloned().collect();
    tags.sort();
    tags.dedup();
    tags.truncate(128);
    tags
}

const MAX_LOCAL_MANIFEST: u64 = 256 * 1024 * 1024;

/// The tags of a manifest kept in the game's `.egstore` folder, as Epic's launcher leaves it beside
/// a game it installed, when it is this game at the installed build.
fn local_manifest_tags(dir: &Path, app_name: &str, version: &str) -> Option<Vec<String>> {
    for entry in std::fs::read_dir(dir.join(".egstore")).ok()?.take(64).flatten() {
        let path = entry.path();
        if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("manifest")) { continue; }
        let Ok(info) = std::fs::symlink_metadata(&path) else { continue };
        if !info.is_file() || info.len() > MAX_LOCAL_MANIFEST { continue; }
        let Ok(bytes) = std::fs::read(&path) else { continue };
        let Ok(m) = epic_manifest::parse(&bytes, None, &Secrets::new()) else { continue };
        if m.app_name == app_name && (version.is_empty() || m.build_version == version) { return Some(install_tags(&m)); }
    }
    None
}

/// The selective-download tags of a game Aster installed before it kept them in the install
/// registry: from a manifest already in the game folder, otherwise from the manifest of the same
/// build on Epic's servers. Only the manifest is read, never the game's files.
pub(crate) async fn installed_tags(app: &AppHandle, g: &Game, dir: &Path, row: &Value) -> Result<Vec<String>, Failure> {
    let version = row["version"].as_str().unwrap_or_default().to_owned();
    let local = (dir.to_owned(), g.source_id.clone(), version.clone());
    let found = tauri::async_runtime::spawn_blocking(move || local_manifest_tags(&local.0, &local.1, &local.2)).await.ok().flatten();
    if let Some(tags) = found { return Ok(tags); }
    let (token, _, _) = crate::external_stores::epic_account(&app.state::<AppState>()).await?;
    let http = http()?;
    let (namespace, item) = match (row["namespace"].as_str(), row["catalog_item_id"].as_str()) {
        (Some(namespace), Some(item)) => (namespace.to_owned(), item.to_owned()),
        _ => {
            let (namespace, item, _) = locate(&http, &token, &g.source_id).await?;
            (namespace, item)
        }
    };
    let (urls, source, hash) = live_manifest_location(&http, &token, &namespace, &item, &g.source_id).await?;
    let m = fetch_manifest(&http, &urls, &source, &hash).await?;
    // A newer build on Epic may tag other files: wait for the update, which records its own tags.
    if m.app_name != g.source_id || (!version.is_empty() && m.build_version != version) { return Err(UNAVAILABLE); }
    Ok(install_tags(&m))
}

/// The manifest with only the files named in `wanted` (lower-case paths, forward slashes): what
/// a repair downloads. Links and files the manifest gives no hash for are left out.
fn manifest_of(m: &epic_manifest::Manifest, wanted: &std::collections::HashSet<String>) -> epic_manifest::Manifest {
    let mut part = m.clone();
    part.files.retain(|file| file.symlink.is_empty() && file.sha != [0; 20]
        && epic_manifest::safe_relative(&file.name).is_some_and(|path| wanted.contains(&path.join("/").to_lowercase())));
    part
}

/// Whether the manifest Epic serves now is the one this game was installed from.
fn serves_installed_build(row: &Value, live_hash: &str) -> bool {
    valid_manifest_hash(live_hash) && matches_manifest_hash(row["epic_manifest_sha1"].as_str(), live_hash)
}

/// Downloads into `stage` the files of the installed build named in `wanted` (lower-case paths,
/// forward slashes), for a repair; returns the names written. Only while Epic still serves the
/// very manifest the game was installed from: a file of another build is never fetched. The
/// installed game is not read or written here.
pub(crate) async fn fetch_installed_files(app: &AppHandle, g: &Game, row: &Value, stage: &Path,
    wanted: &std::collections::HashSet<String>, cancel: &Arc<AtomicBool>,
    report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<Vec<String>, Failure> {
    let (token, _, _) = crate::external_stores::epic_account(&app.state::<AppState>()).await?;
    let http = http()?;
    let namespace = row["namespace"].as_str().ok_or(UNAVAILABLE)?;
    let item = row["catalog_item_id"].as_str().ok_or(UNAVAILABLE)?;
    let (urls, source, hash) = live_manifest_location(&http, &token, namespace, item, &g.source_id).await?;
    if !serves_installed_build(row, &hash) { return Err(UNAVAILABLE); }
    let m = fetch_manifest(&http, &urls, &source, &hash).await?;
    if m.app_name != g.source_id || row["version"].as_str() != Some(m.build_version.as_str()) { return Err(UNAVAILABLE); }
    let part = manifest_of(&m, wanted);
    let names: Vec<String> = part.files.iter().map(|file| file.name.clone()).collect();
    if names.is_empty() { return Ok(names); }
    crate::store_game_operations::validate_inventory_paths(stage, names.iter().map(String::as_str))?;
    let _space = crate::store_game_operations::disk_space::ensure_space(stage, part.files.iter().map(|file| file.size()).sum()).await?;
    let existing = epic_download::check_existing(&part, stage, cancel).await?;
    let mut forward = |p: epic_manifest::Progress| report(p.percent(), p.downloaded, p.download_total);
    epic_download::install_checked(&http, &part, &source, stage, existing, None, cancel, &mut forward).await?;
    Ok(names)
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

/// The language Aster itself is shown in. It was read from the `LANG` variable, which Windows does not set:
/// every Epic game started in English.
fn locale(app: &AppHandle) -> String {
    let language = app.state::<AppState>().user.lock().unwrap().settings.language.clone();
    let short: String = language.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
    if short.len() == 2 { short } else { "en".into() }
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
        .map(str::to_owned).unwrap_or_else(|| locale(app));
    Ok((epic_arguments(app_name, &code, &account_id, &display_name, &language, namespace, ovt.as_deref()), ovt))
}

/// What Epic's launcher still passes offline: everything but the exchange code and the ownership
/// token. Only with the account this run already knows; nothing is requested here.
fn offline_arguments(app: &AppHandle, row: &Value) -> Vec<String> {
    let Some((account_id, display_name)) = crate::external_stores::epic_known_account(&app.state::<AppState>()) else { return Vec::new() };
    let language = row["language"].as_str().filter(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .map(str::to_owned).unwrap_or_else(|| locale(app));
    epic_arguments(row["app_name"].as_str().unwrap_or_default(), "", &account_id, &display_name, &language,
        row["namespace"].as_str().unwrap_or_default(), None)
}

/// Starts an installed game with the parameters Epic's online services expect.
pub(crate) fn launch(app: &AppHandle, row: &Value, exe: &Path, extra: &[std::ffi::OsString]) -> Result<Option<u32>, String> {
    // Without the client, the game's own Uplay stub opens a window outside Aster or exits.
    if row_needs_ubisoft_connect(row) && !ubisoft_connect_installed() {
        crate::failure::warn(Code::LaunchEpicBlocked, "Epic launch context=blocked_ubisoft_connect_missing");
        return Err(NEEDS_UBISOFT_CONNECT.into());
    }
    // Token requests take a moment: done off the calling thread, waited for briefly.
    let (tx, rx) = std::sync::mpsc::channel();
    let (task_app, task_row) = (app.clone(), row.clone());
    std::thread::spawn(move || { let _ = tx.send(tauri::async_runtime::block_on(launch_tokens(&task_app, &task_row))); });
    let can_run_offline = row["can_run_offline"].as_bool() == Some(true);
    let (epic, context) = match rx.recv_timeout(Duration::from_secs(20)) {
        Ok(Ok((args, _))) => (args, "exchange_arguments_supplied"),
        Ok(Err(error)) => {
            if !can_run_offline {
                crate::failure::warn(Code::LaunchEpicBlocked, "Epic launch context=blocked_auth_error");
                return Err(error);
            }
            (offline_arguments(app, row), "offline_auth_error")
        }
        Err(error) => {
            let timed_out = error == std::sync::mpsc::RecvTimeoutError::Timeout;
            if !can_run_offline {
                crate::failure::warn(Code::LaunchEpicBlocked, if timed_out { "Epic launch context=blocked_auth_timeout" } else { "Epic launch context=blocked_auth_interrupted" });
                return Err(UNAVAILABLE.into());
            }
            (offline_arguments(app, row), if timed_out { "offline_auth_timeout" } else { "offline_auth_interrupted" })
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
    fn a_repair_downloads_only_the_named_files_of_the_installed_build() {
        let file = |name: &str, sha: u8, symlink: &str| epic_manifest::FileEntry {
            name: name.into(), symlink: symlink.into(), sha: [sha; 20], flags: 0, install_tags: vec![], parts: vec![],
        };
        let m = epic_manifest::Manifest { build_version: "1.0".into(), files: vec![
            file("Bin\\Game.exe", 1, ""), file("Data/a.pak", 2, ""), file("Data/b.pak", 0, ""),
            file("link", 3, "Data/a.pak"), file("../out", 4, ""),
        ], ..Default::default() };
        let wanted = std::collections::HashSet::from(["bin/game.exe", "data/b.pak", "link", "../out", "data/missing.pak"].map(str::to_owned));
        let part = manifest_of(&m, &wanted);
        // No file without a hash, no link, nothing outside the folder, nothing that wasn't asked for.
        assert_eq!(part.files.iter().map(|file| file.name.as_str()).collect::<Vec<_>>(), ["Bin\\Game.exe"]);
        assert_eq!((part.build_version.as_str(), &part.chunks), ("1.0", &m.chunks));

        let hash = "c790f61b79772f9a20df0b4e6be4b2ecd9fb972e";
        assert!(serves_installed_build(&json!({ "epic_manifest_sha1": hash }), &hash.to_ascii_uppercase()));
        assert!(!serves_installed_build(&json!({ "epic_manifest_sha1": hash }), &hash.replace('c', "d")));
        // An install from before the manifest hash was kept, and an answer without one.
        assert!(!serves_installed_build(&json!({ "version": "1.0" }), hash));
        assert!(!serves_installed_build(&json!({ "epic_manifest_sha1": "" }), ""));
    }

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

    fn catalog_item(attributes: Value) -> Value {
        json!({ "title": "QA", "customAttributes": attributes })
    }

    #[test]
    fn catalog_failure_never_implies_a_missing_windows_build_or_offline_permission() {
        for status in [401, 403] {
            assert_eq!(check_status(status, UNAVAILABLE), Err(SIGN_IN_AGAIN));
        }
        for status in [404, 429, 503] {
            assert_eq!(check_status(status, UNAVAILABLE), Err(UNAVAILABLE));
        }
        assert_eq!(check_status(404, NO_WINDOWS_DOWNLOAD), Err(NO_WINDOWS_DOWNLOAD));
        assert_eq!(check_status(200, UNAVAILABLE), Ok(()));
        for data in [
            Value::Null, json!({}), json!({"other":{"title":"QA"}}), json!({"game":null}),
            json!({"game":[]}), json!({"game":{}}), json!({"game":{"id":"other","title":"QA"}}),
            json!({"game":{"id":"game","namespace":"wrong"}}), json!({"game": catalog_item(json!([]))}),
            json!({"game": catalog_item(json!({"ThirdPartyManagedApp":{"value":true}}))}),
            json!({"game": catalog_item(json!({"CanRunOffline":{}}))}),
        ] {
            assert_eq!(catalog_attributes(&data, "ns", "game"), Err(UNAVAILABLE.to_owned()));
        }
    }

    #[test]
    fn valid_catalog_entry_preserves_defaults_and_partner_routing() {
        let valid = json!({"game":{"id":"game","namespace":"ns","title":"QA"}});
        assert_eq!(catalog_attributes(&valid, "ns", "game").unwrap(), store_attributes(&valid["game"]));
        let routed = json!({"game": catalog_item(json!({
            "ThirdPartyManagedProvider":{"value":"The EA App"}, "CanRunOffline":{"value":"false"}
        }))});
        let attrs = catalog_attributes(&routed, "ns", "game").unwrap();
        assert_eq!(third_party(&attrs), Some(ThirdParty::Ea));
        assert_eq!(attrs["can_run_offline"], false);
    }

    #[test]
    fn ubisoft_handler_checks_the_actual_executable_without_assuming_an_install_folder() {
        let base = if cfg!(windows) { "R:/Games ü/Custom folder" } else { "/games ü/custom folder" };
        for name in ["UbisoftConnect.exe", "UPLAY.EXE", "upc.exe", "UbisoftGameLauncher64.exe"] {
            let exe = Path::new(base).join(name);
            assert!(valid_ubisoft_handler(&exe, |path| path == exe.as_path()));
            assert!(!valid_ubisoft_handler(&exe, |_| false));
        }
        assert!(!valid_ubisoft_handler(Path::new("Uplay.exe"), |_| true));
        assert!(!valid_ubisoft_handler(&Path::new(base).join("other.exe"), |_| true));
    }

    #[test]
    fn games_another_store_manages_are_recognised_like_legendary_and_heroic() {
        let kind = |attributes: Value| third_party(&store_attributes(&catalog_item(attributes)));
        assert_eq!(kind(json!({ "ThirdPartyManagedApp": { "value": "Origin" } })), Some(ThirdParty::Ea));
        assert_eq!(kind(json!({ "ThirdPartyManagedApp": { "value": "The EA App" } })), Some(ThirdParty::Ea));
        assert_eq!(kind(json!({ "ThirdPartyManagedApp": { "value": " UbisoftConnect " } })), Some(ThirdParty::Ubisoft));
        // The provider attribute counts only when the app attribute is missing or empty.
        assert_eq!(kind(json!({ "ThirdPartyManagedApp": { "value": "" }, "ThirdPartyManagedProvider": { "value": "the ea app" } })), Some(ThirdParty::Ea));
        assert_eq!(kind(json!({ "ThirdPartyManagedProvider": { "value": "Battle.net" } })), Some(ThirdParty::Other));
        // A Ubisoft partner link alone still downloads from Epic.
        assert_eq!(kind(json!({ "partnerLinkType": { "value": "ubisoft" } })), None);
        assert_eq!(kind(json!({ "CanRunOffline": { "value": "true" } })), None);
        assert_eq!(third_party(&store_attributes(&Value::Null)), None);
        for store in [ThirdParty::Ea, ThirdParty::Ubisoft, ThirdParty::Other] {
            assert!(third_party_refusal(store).starts_with("This game is installed and played through "));
        }
    }

    #[test]
    fn store_attributes_keep_their_defaults() {
        let attrs = store_attributes(&catalog_item(json!({ "partnerLinkType": { "value": "ubisoft" } })));
        assert_eq!(attrs["requires_ot"], false);
        assert_eq!(attrs["can_run_offline"], true);
        assert_eq!(attrs["additional_command_line"], "");
        assert_eq!(attrs["partner_link_type"], "ubisoft");
        assert!(attrs["third_party_store"].is_null());
    }

    #[test]
    fn ubisoft_connect_is_required_by_partner_link_prerequisite_or_stub() {
        assert!(needs_ubisoft_connect(Some("ubisoft"), "", "ACValhalla.exe"));
        assert!(needs_ubisoft_connect(Some(" Ubisoft "), "", "game.exe"));
        assert!(needs_ubisoft_connect(None, "Redist/UbisoftConnectInstaller.exe", "game.exe"));
        assert!(needs_ubisoft_connect(None, r"Support\UplayInstaller.exe", "game.exe"));
        assert!(needs_ubisoft_connect(None, "", r"bin\UplayLaunch.exe"));
        assert!(needs_ubisoft_connect(None, "", "UPLAYLAUNCH.EXE"));
        assert!(!needs_ubisoft_connect(Some("ea"), "", "game.exe"));
        assert!(!needs_ubisoft_connect(None, "EasyAntiCheat/EasyAntiCheat_EOS_Setup.exe", "RunFallGuys.exe"));
        assert!(!needs_ubisoft_connect(None, "", "MyUplayLauncherTool.exe"));
        // Rows written before Aster recorded the flag are judged from their prerequisite and program.
        assert!(row_needs_ubisoft_connect(&json!({ "executable": "UplayLaunch.exe", "prereq": { "path": "" } })));
        assert!(row_needs_ubisoft_connect(&json!({ "executable": "x.exe", "requires_ubisoft_connect": true })));
        assert!(!row_needs_ubisoft_connect(&json!({ "executable": "Fortnite.exe", "prereq": { "path": "" } })));
    }
}
