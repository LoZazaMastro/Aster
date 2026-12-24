//! GOG games installed by Aster itself, with the GOG account signed in under Settings → General → Accounts
//! (external_stores keeps its session): the build list and build manifest from GOG's content
//! system, the depots for the chosen language (and the extras the account owns), secure links to
//! the CDN, the download (gog_download.rs) and the play task GOG's own `goggame-<id>.info` names.
//! No GOG Galaxy and no helper program.
use std::{collections::{BTreeMap, HashSet}, path::Path, sync::{atomic::AtomicBool, Arc}, time::Duration};

use reqwest::Client;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use crate::{
    diagnostics::transfers::{self, Step},
    gog_download::{self, Depot, SecureLink},
    gog_manifest::{self as manifest, BuildManifest},
    failure::{Code, Failure},
    model::Game,
    store::AppState,
};

const CONTENT: &str = "https://content-system.gog.com/products";
const OWNED: &str = "https://embed.gog.com/user/data/games";
const DEPENDENCY_REPOSITORY: &str = "https://content-system.gog.com/dependencies/repository?generation=2";
const DEPENDENCY_META: &str = "https://cdn.gog.com/content-system/v2/dependencies/meta";
const DEPENDENCY_LINK: &str = "https://content-system.gog.com/open_link?generation=2&_version=2&path=/dependencies/store/";
const DEPENDENCY_KEY: &str = "dependencies";
pub(crate) const UNAVAILABLE: Failure = Failure::fixed(Code::GogUnavailable, "GOG is temporarily unavailable. Try again in a moment.");
pub(crate) const SIGN_IN_AGAIN: Failure = Failure::fixed(Code::GogSignInAgain, "Sign in to GOG again in Settings → General → Accounts to install this game");
const MANIFEST_LIMIT: usize = 64 * 1024 * 1024;

pub(crate) fn http() -> Result<Client, Failure> {
    Client::builder().user_agent("Aster/0.1").https_only(true).connect_timeout(Duration::from_secs(20))
        .build().map_err(|_| UNAVAILABLE)
}

fn numeric(id: &str) -> bool { !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit()) }

fn unavailable(stage: &str, reason: &str) -> Failure {
    crate::failure::warn(Code::GogUnavailable, &format!("GOG {stage}: {reason}"));
    UNAVAILABLE
}

async fn bytes(request: reqwest::RequestBuilder, stage: &str) -> Result<Vec<u8>, Failure> {
    let request = request.timeout(Duration::from_secs(90));
    let retry = request.try_clone();
    let result = request.send().await;
    // Metadata requests are reads. Retry a transient gateway response once; the chunk worker
    // already retries calls for the secure link, so let it own that retry budget.
    let transient = stage != "secure-link" && stage != "dependency-link"
        && result.as_ref().is_ok_and(|response| matches!(response.status().as_u16(), 500 | 502 | 503 | 504));
    let result = match (transient, retry) {
        (true, Some(request)) => {
            tokio::time::sleep(Duration::from_millis(300)).await;
            request.send().await
        }
        _ => result,
    };
    let mut response = result.map_err(|error| {
        let reason = if error.is_timeout() { "request timeout" }
            else if error.is_connect() { "connection failed" } else { "request failed" };
        unavailable(stage, reason)
    })?;
    let status = response.status().as_u16();
    match status {
        200..=299 => {}
        401 | 403 => {
            crate::failure::warn(Code::GogSignInAgain, &format!("GOG {stage}: HTTP {status}"));
            // The next attempt asks GOG for a new token instead of the refused one.
            crate::external_stores::gog_forget_access();
            return Err(SIGN_IN_AGAIN);
        }
        404 => {
            crate::failure::warn(Code::GogNoDownload, &format!("GOG {stage}: HTTP 404"));
            return Err(Failure::fixed(Code::GogNoDownload, "GOG has no Windows download for this game"));
        }
        _ => return Err(unavailable(stage, &format!("HTTP {status}"))),
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unavailable(stage, "response body failed"))? {
        if data.len() + chunk.len() > MANIFEST_LIMIT { return Err(unavailable(stage, "response too large")); }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

async fn get_json(request: reqwest::RequestBuilder, stage: &str) -> Result<Value, Failure> {
    serde_json::from_slice(&bytes(request, stage).await?).map_err(|_| unavailable(stage, "invalid JSON"))
}

async fn build_list(http: &Client, token: Option<&str>, id: &str) -> Result<Value, Failure> {
    if !numeric(id) { return Err(UNAVAILABLE.into()); }
    let mut request = http.get(format!("{CONTENT}/{id}/os/windows/builds")).query(&[("generation", "2")]);
    if let Some(token) = token { request = request.bearer_auth(token); }
    get_json(request, "build-list").await
}

pub(crate) async fn latest_build_id(id: &str) -> Result<String, String> {
    let builds = build_list(&http()?, None, id).await?;
    Ok(manifest::installable_build(&builds).map_err(|e| e.to_string())?.id)
}

/// The newest installable build of a game: its manifest and where its depot manifests are.
async fn build(http: &Client, token: Option<&str>, id: &str) -> Result<(BuildManifest, String, String), Failure> {
    let builds = build_list(http, token, id).await?;
    let latest = manifest::installable_build(&builds).map_err(|e| e.to_string())?;
    build_manifest(http, id, &latest).await
}

async fn build_manifest(http: &Client, product: &str, selected: &manifest::Build) -> Result<(BuildManifest, String, String), Failure> {
    let (link, root) = if let Some(root) = manifest::meta_root(&selected.link) {
        (selected.link.clone(), root)
    } else {
        // On some responses the account catalog points at a different CDN endpoint.
        // The public catalog can supply a manifest link for this exact same build.
        let public = build_list(http, None, product).await?;
        manifest::builds(&public).into_iter().filter(|build| build.generation == 2 && build.id == selected.id)
            .find_map(|build| manifest::meta_root(&build.link).map(|root| (build.link, root)))
            .ok_or_else(|| unavailable("build-manifest", "unexpected CDN URL for the selected build"))?
    };
    let raw = bytes(http.get(&link), "build-manifest").await?;
    let mut parsed = manifest::parse_build(&manifest::manifest_json(&raw).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if !parsed.build_id.is_empty() && parsed.build_id != selected.id { return Err(unavailable("build-manifest", "build ID mismatch")); }
    parsed.build_id.clone_from(&selected.id);
    Ok((parsed, root, selected.version.clone()))
}

pub(crate) struct InstallLanguages {
    pub available: Vec<String>,
    pub selected: Option<String>,
    pub size: u64,
    pub sizes: BTreeMap<String, u64>,
}

/// The game's own language depots and their installed sizes, including any owned extras.
fn install_languages(m: &BuildManifest, owned: &HashSet<String>, runtime_bytes: u64,
    existing: Option<&str>, preferred: &str) -> InstallLanguages {
    let owns = |p: &str| owned.contains(p);
    let available = m.languages(&|_| false);
    let selected = existing.map(str::to_owned)
        .or_else(|| manifest::pick_language(&available, None, preferred));
    let bytes = |language| m.size_for(language, &owns).0.saturating_add(runtime_bytes);
    let size = bytes(selected.as_deref());
    let sizes = available.iter().map(|locale| (locale.clone(), bytes(Some(locale.as_str())))).collect();
    InstallLanguages { available, selected, size, sizes }
}

pub(crate) async fn options(state: &AppState, g: &Game, existing: Option<&str>, preferred: &str) -> Result<InstallLanguages, String> {
    let token = crate::external_stores::gog_account(state).await?;
    let http = http()?;
    let (m, _, _) = build(&http, Some(&token), &g.source_id).await?;
    let runtime = game_local_dependencies(&http, &m.dependencies);
    let ownership = async {
        if m.depots.iter().all(|d| d.product_id == m.base_product_id) { return HashSet::new(); }
        owned(&http, &token).await.unwrap_or_default()
    };
    let (runtime, owned) = tokio::join!(runtime, ownership);
    let runtime_bytes = runtime.unwrap_or_default().into_iter().fold(0u64, |sum, (_, bytes)| sum.saturating_add(bytes));
    Ok(install_languages(&m, &owned, runtime_bytes, existing, preferred))
}

/// The languages an installed game can switch to: the base game's language depots in the newest
/// build, the same list the install dialog offers.
pub(crate) async fn installed_languages(state: &AppState, g: &Game) -> Result<Vec<String>, Failure> {
    let token = crate::external_stores::gog_account(state).await?;
    let (m, _, _) = build(&http()?, Some(&token), &g.source_id).await?;
    Ok(m.languages(&|_| false))
}

const PRODUCTS: &str = "https://api.gog.com/products";

/// One DLC of a GOG game, as the game's details list it.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Dlc {
    pub id: String,
    pub title: String,
    pub owned: bool,
    pub installed: bool,
    /// Its page on GOG, where it can be bought.
    pub store_url: Option<String>,
}

fn gog_page(value: Option<&str>) -> Option<String> {
    let url = reqwest::Url::parse(value?).ok()?;
    (url.scheme() == "https" && matches!(url.host_str(), Some("www.gog.com" | "gog.com"))).then(|| url.to_string())
}

/// The DLC GOG lists for a game (the product API Minigalaxy reads, `expand=expanded_dlcs`), with
/// which ones the account owns and which ones the installed copy holds. Older installs didn't
/// record their DLC: the `goggame-<id>.info` file each DLC brings says it is there.
pub(crate) async fn dlcs(state: &AppState, g: &Game, dir: &Path, row: &Value, locale: &str) -> Result<Vec<Dlc>, Failure> {
    if !numeric(&g.source_id) { return Err(UNAVAILABLE.into()); }
    let http = http()?;
    let locale = if locale.len() <= 16 && locale.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { locale } else { "en-US" };
    let info = get_json(http.get(format!("{PRODUCTS}/{}", g.source_id))
        .query(&[("expand", "expanded_dlcs"), ("locale", locale)]), "dlc-list").await?;
    let list = info.get("expanded_dlcs").and_then(Value::as_array).cloned().unwrap_or_default();
    if list.is_empty() { return Ok(Vec::new()); }
    let token = crate::external_stores::gog_account(state).await?;
    let owned = owned(&http, &token).await?;
    let recorded: Option<HashSet<String>> = row.get("dlcs").and_then(Value::as_array)
        .map(|ids| ids.iter().filter_map(Value::as_str).map(str::to_owned).collect());
    Ok(list.iter().filter_map(|dlc| {
        let id = dlc.get("id").and_then(|id| id.as_u64().map(|n| n.to_string()).or_else(|| id.as_str().map(str::to_owned)))
            .filter(|id| numeric(id))?;
        let title = dlc.get("title").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty())?.to_owned();
        let installed = match &recorded {
            Some(ids) => ids.contains(&id),
            None => ordinary_file(&dir.join(format!("goggame-{id}.info"))),
        };
        let store_url = gog_page(dlc.pointer("/links/product_card").and_then(Value::as_str));
        Some(Dlc { owned: owned.contains(&id), installed, store_url, id, title })
    }).collect())
}

async fn owned(http: &Client, token: &str) -> Result<HashSet<String>, Failure> {
    let response = get_json(http.get(OWNED).bearer_auth(token), "ownership").await?;
    let games = response.get("owned").and_then(Value::as_array).ok_or(UNAVAILABLE)?;
    games.iter().map(|value| value.as_u64().map(|id| id.to_string())
        .or_else(|| value.as_str().filter(|id| numeric(id)).map(str::to_owned))
        .ok_or_else(|| UNAVAILABLE.to_owned())).collect()
}

async fn read_depots(http: &Client, root: &str, chosen: Vec<&manifest::Depot>) -> Result<Vec<Depot>, Failure> {
    let mut depots = Vec::new();
    for depot in chosen {
        let path = manifest::galaxy_path(&depot.manifest).ok_or(UNAVAILABLE)?;
        let raw = bytes(http.get(format!("{root}/{path}")), "game-depot").await?;
        let files = manifest::parse_depot(&manifest::manifest_json(&raw).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        depots.push(Depot { product: depot.product_id.clone(), files });
    }
    Ok(depots)
}

fn dependency_cdn_url(value: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(value).ok()?;
    if url.scheme() != "https"
        || !matches!(url.host_str(), Some("gog-cdn-fastly.gog.com" | "gog-cdn.gcdn.co" | "cdn.gog.com"))
        || url.port().is_some() || !url.username().is_empty() || url.password().is_some()
        || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    Some(url)
}

fn dependency_repository_url(value: &str) -> Option<reqwest::Url> {
    let url = dependency_cdn_url(value)?;
    let file = url.path().strip_prefix("/content-system/v2/dependencies/meta/")?;
    let hash = file.rsplit('/').next()?;
    (manifest::galaxy_path(hash)? == file).then_some(url)
}

// GOG separates file-only game runtimes from redistributables that Galaxy executes.
async fn game_local_dependencies(http: &Client, ids: &[String]) -> Result<Vec<(String, u64)>, Failure> {
    if ids.is_empty() { return Ok(Vec::new()); }
    let repository = get_json(http.get(DEPENDENCY_REPOSITORY), "dependency-repository").await?;
    let url = repository.get("repository_manifest").and_then(Value::as_str)
        .and_then(dependency_repository_url).ok_or(UNAVAILABLE)?;
    let raw = bytes(http.get(url), "dependency-manifest").await?;
    let repository = manifest::manifest_json(&raw).map_err(|error| error.to_string())?;
    let depots = repository.get("depots").and_then(Value::as_array).ok_or(UNAVAILABLE)?;
    let mut selected = Vec::new();
    let mut seen = HashSet::new();
    for id in ids {
        if !seen.insert(id) { continue; }
        let Some(depot) = depots.iter().find(|depot| {
            depot.get("dependencyId").and_then(Value::as_str) == Some(id.as_str())
        }) else { continue; };
        if depot.get("internal").and_then(Value::as_bool) != Some(true)
            || depot.pointer("/executable/path").and_then(Value::as_str) != Some("") {
            continue;
        }
        let depot_path = depot.get("manifest").and_then(Value::as_str).and_then(manifest::galaxy_path).ok_or(UNAVAILABLE)?;
        let size = depot.get("size").and_then(Value::as_u64).ok_or(UNAVAILABLE)?;
        selected.push((depot_path, size));
    }
    Ok(selected)
}

/// GOG keeps two kinds of dependency: files that go into the game's folder (above), and setup programs that
/// Galaxy runs once on the PC (Visual C++, DirectX, .NET…). The second kind was left out, so a game could
/// fail to start on a PC that never had them. They are fetched into Aster's own folder and run with the
/// arguments GOG's list gives, as Heroic does (gog/setup.ts): each one once per PC, after the game's files
/// are in, and never failing the install. Windows asks for an administrator when the program needs one.
#[cfg(windows)]
async fn run_redistributables(data: std::path::PathBuf, id: String, dependencies: Vec<String>) {
    if dependencies.is_empty() { return; }
    if let Err(error) = redistributables(&data, &id, &dependencies).await {
        crate::log::warn(&format!("install {id}: GOG's setup programs were not all run: {error}"));
    }
}

#[cfg(windows)]
async fn redistributables(data: &Path, id: &str, dependencies: &[String]) -> Result<(), Failure> {
    let client = http()?;
    let http = &client;
    let repository = get_json(http.get(DEPENDENCY_REPOSITORY), "dependency-repository").await?;
    let url = repository.get("repository_manifest").and_then(Value::as_str)
        .and_then(dependency_repository_url).ok_or(UNAVAILABLE)?;
    let raw = bytes(http.get(url), "dependency-manifest").await?;
    let repository = manifest::manifest_json(&raw).map_err(|error| error.to_string())?;
    let listed = repository.get("depots").and_then(Value::as_array).ok_or(UNAVAILABLE)?;
    let stage = data.join("gog-games").join("redist");
    let cancel = Arc::new(AtomicBool::new(false));
    let mut seen = HashSet::new();
    for dependency in dependencies {
        if !seen.insert(dependency) { continue; }
        let Some(depot) = listed.iter().find(|depot| depot.get("dependencyId").and_then(Value::as_str) == Some(dependency.as_str())) else { continue };
        let program = depot.pointer("/executable/path").and_then(Value::as_str).unwrap_or_default();
        if program.is_empty() { continue; }
        let Some(depot_path) = depot.get("manifest").and_then(Value::as_str).and_then(manifest::galaxy_path) else { continue };
        // Once per PC for each version GOG publishes.
        let mark = stage.join(format!("{}.done", depot_path.replace(['/', '\\'], "-")));
        if mark.is_file() { continue; }
        let raw = bytes(http.get(format!("{DEPENDENCY_META}/{depot_path}")), "dependency-depot").await?;
        let files = manifest::parse_depot(&manifest::manifest_json(&raw).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
        // Only plain, hashed files under GOG's own «__redist» folder are taken.
        if files.items.is_empty() || files.items.iter().any(|item| {
            item.kind == manifest::Kind::Link || !item.path.first().is_some_and(|part| part.eq_ignore_ascii_case("__redist"))
                || (item.kind == manifest::Kind::File && item.sha256.is_none())
        }) { continue; }
        let depots = vec![Depot { product: DEPENDENCY_KEY.into(), files }];
        std::fs::create_dir_all(&stage).map_err(|_| UNAVAILABLE)?;
        if validate_depot_paths(&stage, &[], &depots).is_err() { continue; }
        let names: Vec<String> = payload_files(&depots).map(|item| item.name()).collect();
        let secure_link: SecureLink<'_> = Arc::new(move |product: String| {
            Box::pin(async move {
                if product == DEPENDENCY_KEY { dependency_links(http).await } else { Err(UNAVAILABLE.to_owned()) }
            })
        });
        let mut forward = |_: gog_download::Progress| {};
        gog_download::install(http, &depots, secure_link, &stage, &cancel, &mut forward).await?;
        let Some(exe) = crate::store_game_operations::checked_exe(&stage, &program.replace('/', "\\")) else { continue };
        let arguments = depot.pointer("/executable/arguments").and_then(Value::as_str).unwrap_or_default().to_owned();
        let outcome = tauri::async_runtime::spawn_blocking(move || crate::uninstall::run_installer(&exe, &arguments, Duration::from_secs(900))).await;
        match outcome {
            Ok(Ok(code)) => {
                crate::log::info(&format!("install {id}: GOG's {dependency} was run after the install (exit {code:?})"));
                if code.is_some() {
                    let _ = std::fs::write(&mark, b"");
                    // The setup program is not needed again on this PC.
                    for name in &names { let _ = std::fs::remove_file(stage.join(name)); }
                }
            }
            Ok(Err(error)) => crate::log::warn(&format!("install {id}: GOG's {dependency} was not run: {error}")),
            Err(_) => {}
        }
    }
    Ok(())
}

async fn read_dependency_depots(http: &Client, selected: &[(String, u64)], cancel: &AtomicBool) -> Result<Vec<Depot>, Failure> {
    let mut depots = Vec::new();
    for (path, _) in selected {
        if cancel.load(std::sync::atomic::Ordering::Acquire) { return Err(Failure::canceled()); }
        let raw = bytes(http.get(format!("{DEPENDENCY_META}/{path}")), "dependency-depot").await?;
        let files = manifest::parse_depot(&manifest::manifest_json(&raw).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
        if files.items.is_empty() || files.items.iter().any(|item| {
            item.kind == manifest::Kind::Link || item.support
                || item.path.first().is_none_or(|part| part.eq_ignore_ascii_case("__redist"))
                || (item.kind == manifest::Kind::File && item.sha256.is_none())
        }) {
            return Err(UNAVAILABLE.into());
        }
        depots.push(Depot { product: DEPENDENCY_KEY.into(), files });
    }
    Ok(depots)
}

fn validate_depot_paths(dir: &Path, game: &[Depot], dependencies: &[Depot]) -> Result<(), Failure> {
    let mut files = HashSet::new();
    let mut folders = HashSet::new();
    for (group, strict) in [(game, false), (dependencies, true)] {
        for item in group.iter().flat_map(|depot| &depot.files.items) {
            let name = item.name();
            crate::store_game_operations::validate_inventory_paths(dir, [name.as_str()])?;
            let key = name.to_lowercase();
            let mut path = key.as_str();
            while let Some((folder, _)) = path.rsplit_once('/') {
                if files.contains(folder) { return Err(UNAVAILABLE.into()); }
                folders.insert(folder.to_owned());
                path = folder;
            }
            match item.kind {
                manifest::Kind::File if !item.support => {
                    if folders.contains(&key) || (!files.insert(key) && strict) { return Err(UNAVAILABLE.into()); }
                }
                manifest::Kind::Directory => {
                    if files.contains(&key) { return Err(UNAVAILABLE.into()); }
                    folders.insert(key);
                }
                _ => {}
            }
        }
    }
    Ok(())
}

async fn dependency_links(http: &Client) -> Result<Value, Failure> {
    let mut links = get_json(http.get(DEPENDENCY_LINK), "dependency-link").await?;
    let urls = links.get_mut("urls").and_then(Value::as_array_mut).ok_or(UNAVAILABLE)?;
    urls.retain_mut(|entry| {
        let Some(format) = entry.get_mut("url_format") else { return false; };
        let Some(url) = format.as_str().and_then(dependency_cdn_url) else { return false; };
        if url.path().trim_end_matches('/') != "/content-system/v2/dependencies/store" {
            return false;
        }
        *format = Value::String(url.as_str().trim_end_matches('/').to_owned() + "/{path}");
        true
    });
    if urls.is_empty() { return Err(unavailable("dependency-link", "no compatible CDN URL")); }
    Ok(links)
}

fn payload_files(depots: &[Depot]) -> impl Iterator<Item = &manifest::Item> {
    depots.iter().flat_map(|d| &d.files.items).filter(|item| item.kind == manifest::Kind::File && !item.support)
}

const MISSING_CONFIG: &str = "The game’s DOSBox configuration is missing";
const MISSING_SCUMMVM_CONFIG: &str = "The game's ScummVM configuration is missing";

fn config_path(working: &[String], config: &str, extension: &str) -> Option<String> {
    if config.is_empty() || config.starts_with(['/', '\\']) { return None; }
    let mut path = working.to_vec();
    for component in config.split(['/', '\\']).filter(|part| !part.is_empty() && *part != ".") {
        if component == ".." { path.pop()?; }
        else { path.extend(manifest::safe_relative(component)?); }
    }
    let relative = path.join("/");
    relative.to_ascii_lowercase().ends_with(extension).then_some(relative)
}

fn dosbox_config_paths(program: &str, working_dir: &str, arguments: &str) -> Result<Vec<String>, String> {
    let mut launch_path = manifest::safe_relative(program).ok_or(UNAVAILABLE)?;
    if !launch_path.pop().is_some_and(|name| name.eq_ignore_ascii_case("dosbox.exe")) {
        return Ok(Vec::new());
    }
    let working = manifest::safe_relative(working_dir).unwrap_or(launch_path);
    let args = crate::epic_install::split_args(arguments);
    let mut needed = Vec::new();
    for (index, arg) in args.iter().enumerate() {
        if !arg.eq_ignore_ascii_case("-conf") { continue; }
        let relative = config_path(&working, args.get(index + 1).ok_or(MISSING_CONFIG)?, ".conf").ok_or(MISSING_CONFIG)?;
        if !needed.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&relative)) { needed.push(relative); }
    }
    Ok(needed)
}

fn scummvm_config_paths(program: &str, working_dir: &str, arguments: &str) -> Result<Vec<String>, String> {
    let mut launch_path = manifest::safe_relative(program).ok_or(UNAVAILABLE)?;
    if !launch_path.pop().is_some_and(|name| name.eq_ignore_ascii_case("scummvm.exe")) { return Ok(Vec::new()); }
    let working = manifest::safe_relative(working_dir).unwrap_or(launch_path);
    let args = crate::epic_install::split_args(arguments);
    let mut configs = Vec::new();
    for (index, arg) in args.iter().enumerate() {
        let config = if matches!(arg.as_str(), "-c" | "--config") {
            args.get(index + 1).map(String::as_str).ok_or(MISSING_SCUMMVM_CONFIG)?
        } else if let Some(value) = arg.strip_prefix("--config=").or_else(|| arg.strip_prefix("-c")) {
            value
        } else { continue };
        let path = config_path(&working, config, ".ini").ok_or(MISSING_SCUMMVM_CONFIG)?;
        if !configs.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&path)) { configs.push(path); }
    }
    Ok(configs)
}

fn ordinary_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|entry| entry.is_file() && entry.len() > 0 && !crate::replaced_media::reparse_point(&entry))
}

fn ordinary_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|entry| entry.is_dir() && !crate::replaced_media::reparse_point(&entry))
}

fn scummvm_config_present(dir: &Path, relative: &str) -> bool {
    let path = dir.join(relative);
    ordinary_file(&path) && path.ancestors().skip(1).take_while(|parent| *parent != dir).all(ordinary_folder)
}

const BENEATH_PRODUCT: &str = "1207658695";
const BENEATH_INI: &str = "beneath.ini";

const SKY_LANGUAGES: [(&str, &str, u16); 8] = [
    ("gb", "English (GB)", 60600), ("de", "German", 60608), ("fr", "French", 60616),
    ("us", "English (US)", 60624), ("se", "Swedish", 60632), ("it", "Italian", 60640),
    ("br", "Portuguese", 60648), ("es", "Spanish", 60656),
];

fn sky_locale(locale: &str) -> Option<&'static str> {
    let locale = locale.to_ascii_lowercase();
    if locale == "en-us" { return Some("us"); }
    match locale.split('-').next()? {
        "en" => Some("gb"), "de" => Some("de"), "fr" => Some("fr"), "it" => Some("it"),
        "sv" => Some("se"), "pt" => Some("br"), "es" => Some("es"), _ => None,
    }
}

fn sky_text_exists(index: &[u8], resource: u16) -> bool {
    let Some((count, entries)) = index.split_first_chunk::<4>() else { return false; };
    let count = u32::from_le_bytes(*count) as usize;
    count > 0 && count <= u16::MAX as usize && entries.get(..count * 8).is_some_and(|table| {
        table.chunks_exact(8).any(|entry| u16::from_le_bytes([entry[0], entry[1]]) == resource)
    })
}

fn beneath_config(info: &Value, script: &Value, index: &[u8], selected: Option<&str>) -> Option<String> {
    let declared = info["languages"].as_array()?;
    let locale = selected.or_else(|| (declared.len() == 1).then(|| declared[0].as_str()).flatten())?;
    if info["gameId"].as_str()? != BENEATH_PRODUCT || !declared.iter().any(|entry| entry.as_str().is_some_and(|value| value.eq_ignore_ascii_case(locale))) { return None; }
    let preferred = sky_locale(locale)?;
    let actions = script["actions"].as_array()?;
    if script["productId"].as_str()? != BENEATH_PRODUCT || actions.len() > 64 { return None; }
    let applicable = |action: &Value, selected_only: bool| action["languages"].as_array().is_some_and(|items| {
        items.iter().any(|item| item.as_str().is_some_and(|value| value.eq_ignore_ascii_case(locale) || (!selected_only && value == "*")))
    });
    let has = |operation: &str, matches: &dyn Fn(&Value) -> bool| actions.iter().any(|action| {
        let data = &action["install"];
        data["action"].as_str() == Some(operation) && applicable(action, false) && matches(&data["arguments"])
    });
    let ini_key = |args: &Value, section: &str, key: &str| args["filename"] == r"{app}\beneath.ini" && args["section"] == section
        && args["keyType"] == "string" && args["keyName"] == key;
    let base = has("supportData", &|args| args["type"] == "folder" && args["target"] == "{app}/saves" && args["saveGameData"] == true)
        && [("path", "{app}"), ("savepath", r"{app}\saves")].into_iter().all(|(key, value)| {
            has("setIni", &|args| ini_key(args, "beneath", key) && args["keyValue"] == value)
        });
    if !base { return None; }
    let regional = |key| actions.iter().filter(|action| applicable(action, true)).filter_map(|action| {
        let data = &action["install"];
        let args = &data["arguments"];
        (data["action"] == "setIni" && ini_key(args, "beneath", key)).then(|| args["keyValue"].as_str()).flatten()
    }).last();
    let same_language = |code: &str| code == preferred || (matches!(preferred, "gb" | "us") && matches!(code, "gb" | "us"));
    let recipe_language = regional("language").map(|code| if code == "en" { "gb" } else { code });
    let choose = |code| SKY_LANGUAGES.into_iter().find(|(value, _, resource)| *value == code && sky_text_exists(index, *resource));
    let (code, name, _) = recipe_language.filter(|value| same_language(value)).and_then(choose)
        .or_else(|| choose(preferred)).or_else(|| (preferred == "us").then(|| choose("gb")).flatten())?;
    let recipe_gui = regional("guioptions").and_then(|value| value.strip_prefix("lang_"));
    let gui = recipe_gui.filter(|value| *value == name || (*value == "English" && matches!(code, "gb" | "us"))).unwrap_or(name);
    let updates = if has("setIni", &|args| ini_key(args, "scummvm", "updates_check") && args["keyValue"] == "0") {
        "[scummvm]\r\nupdates_check=0\r\n\r\n"
    } else { "" };
    Some(format!("{updates}[beneath]\r\ngameid=sky\r\npath=..\r\nsavepath=..\\saves\r\nguioptions=lang_{gui}\r\nlanguage={code}\r\n"))
}

fn bounded_config_file(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    use std::{fs, io::Read};
    if !ordinary_file(path) { return Err(MISSING_SCUMMVM_CONFIG.into()); }
    let mut bytes = Vec::new();
    fs::File::open(path).and_then(|file| file.take(max + 1).read_to_end(&mut bytes)).map_err(|_| MISSING_SCUMMVM_CONFIG)?;
    if bytes.len() as u64 > max { return Err(MISSING_SCUMMVM_CONFIG.into()); }
    Ok(bytes)
}

fn repair_beneath_config(dir: &Path, language: Option<&str>) -> Result<(), String> {
    use std::{fs, io::Write, sync::atomic::{AtomicU64, Ordering}};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if !["sky.dsk", "sky.cpt"].into_iter().all(|name| ordinary_file(&dir.join(name))) {
        return Err(MISSING_SCUMMVM_CONFIG.into());
    }
    let failure = |_| MISSING_SCUMMVM_CONFIG.to_owned();
    let metadata = |ext| -> Result<Value, String> {
        let bytes = bounded_config_file(&dir.join(format!("goggame-{BENEATH_PRODUCT}.{ext}")), 64 * 1024)?;
        serde_json::from_slice(&bytes).map_err(|_| MISSING_SCUMMVM_CONFIG.into())
    };
    let index = bounded_config_file(&dir.join("sky.dnr"), 4 + u16::MAX as u64 * 8)?;
    let contents = beneath_config(&metadata("info")?, &metadata("script")?, &index, language).ok_or(MISSING_SCUMMVM_CONFIG)?;
    let config = dir.join(BENEATH_INI);
    if fs::symlink_metadata(&config).is_ok() { return Err(MISSING_SCUMMVM_CONFIG.into()); }
    let saves = dir.join("saves");
    if let Err(error) = fs::create_dir(&saves) {
        if error.kind() != std::io::ErrorKind::AlreadyExists { return Err(MISSING_SCUMMVM_CONFIG.into()); }
    }
    if !ordinary_folder(&saves) { return Err(MISSING_SCUMMVM_CONFIG.into()); }
    let temporary = dir.join(format!(".aster-beneath-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&temporary).map_err(failure)?;
    let result = file.write_all(contents.as_bytes()).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| crate::emulator_bios::publish_file(&temporary, &config, false));
    let _ = fs::remove_file(temporary);
    result.map_err(failure)
}

fn ensure_scummvm_config(dir: &Path, configs: &[String], product: &str, language: Option<&str>) -> Result<Option<&'static str>, String> {
    if configs.iter().all(|path| scummvm_config_present(dir, path)) { return Ok(None); }
    if product == BENEATH_PRODUCT && configs == [BENEATH_INI] {
        repair_beneath_config(dir, language)?;
        return Ok(Some(BENEATH_INI));
    }
    Err(MISSING_SCUMMVM_CONFIG.into())
}

fn row_scummvm_configs(row: &Value) -> Result<Vec<String>, String> {
    scummvm_config_paths(row["executable"].as_str().ok_or(UNAVAILABLE)?, row["working_dir"].as_str().unwrap_or_default(),
        row["arguments"].as_str().unwrap_or_default())
}

pub(super) fn needs_scummvm_repair(dir: &Path, row: &Value) -> bool {
    row_scummvm_configs(row).is_ok_and(|paths| paths.iter().any(|path| !scummvm_config_present(dir, path)))
}

pub(super) fn repair_scummvm_offline(dir: &Path, row: &Value) -> Result<Option<&'static str>, String> {
    ensure_scummvm_config(dir, &row_scummvm_configs(row)?, row["id"].as_str().unwrap_or_default(), row["language"].as_str())
}

fn missing_config(dir: &Path, config: &[String]) -> bool {
    config.iter().any(|file| !std::fs::symlink_metadata(dir.join(file))
        .is_ok_and(|entry| entry.is_file() && !entry.file_type().is_symlink()))
}

pub(super) fn needs_dosbox_repair(dir: &Path, row: &Value) -> bool {
    let Some(program) = row["executable"].as_str() else { return false; };
    dosbox_config_paths(program, row["working_dir"].as_str().unwrap_or_default(),
        row["arguments"].as_str().unwrap_or_default()).is_ok_and(|paths| missing_config(dir, &paths))
}

// Only emulator configuration files named by the play task can come from support/app.
fn support_configs(depots: &[Depot], needed: &[String], files: &[String]) -> Result<Vec<Depot>, String> {
    select_support_configs(depots, needed, files, Some(MISSING_CONFIG))
}

fn select_support_configs(depots: &[Depot], needed: &[String], files: &[String], missing_error: Option<&str>) -> Result<Vec<Depot>, String> {
    let mut pending: HashSet<_> = needed.iter().map(|name| name.to_ascii_lowercase()).collect();
    for name in files { pending.remove(&name.to_ascii_lowercase()); }
    let mut selected = Vec::new();
    for depot in depots {
        let mut items = Vec::new();
        for item in &depot.files.items {
            if !item.support || item.kind != manifest::Kind::File || !(1..=256 * 1024).contains(&item.size())
                || !item.path.first().is_some_and(|part| part.eq_ignore_ascii_case("app")) {
                continue;
            }
            if !pending.remove(&item.path[1..].join("/").to_ascii_lowercase()) { continue; }
            let mut item = item.clone();
            item.support = false;
            item.path.remove(0);
            items.push(item);
        }
        if !items.is_empty() {
            selected.push(Depot { product: depot.product.clone(), files: manifest::DepotManifest {
                items, small_files: depot.files.small_files.clone(),
            } });
        }
    }
    if let Some(error) = missing_error.filter(|_| !pending.is_empty()) { return Err(error.into()); }
    Ok(selected)
}

/// Earlier Aster releases kept the build ID but did not store their file inventory.
/// Admit only files still matching that exact build’s authoritative manifest hashes.
pub(crate) async fn recover_inventory(app: &AppHandle, g: &Game, dir: &Path, row: &Value,
    cancel: &Arc<AtomicBool>) -> Result<(), Failure> {
    let current_id = row.get("build_id").and_then(Value::as_str).ok_or(UNAVAILABLE)?;
    let token = crate::external_stores::gog_account(&app.state::<AppState>()).await?;
    let http = http()?;
    let builds = build_list(&http, Some(&token), &g.source_id).await?;
    let selected = manifest::builds(&builds).into_iter().find(|build| build.generation == 2 && build.id == current_id)
        .ok_or("Aster could not verify the previously installed GOG build")?;
    let (m, root, _) = build_manifest(&http, &g.source_id, &selected).await?;
    let owned = owned(&http, &token).await?;
    let language = row.get("language").and_then(Value::as_str);
    let mut depots = read_depots(&http, &root, m.depots_for(language, &|id| owned.contains(id))).await?;
    let selected = game_local_dependencies(&http, &m.dependencies).await?;
    let dependencies = read_dependency_depots(&http, &selected, cancel).await?;
    validate_depot_paths(dir, &depots, &dependencies)?;
    depots.extend(dependencies);
    let path = dir.to_owned();
    let stopped = Arc::clone(cancel);
    let files = tokio::task::spawn_blocking(move || verified_payload_files(&path, &depots, &stopped))
        .await.map_err(|_| UNAVAILABLE)??;
    crate::store_game_operations::record_inventory(dir, files, cancel).await
}

fn verified_payload_files(dir: &Path, depots: &[Depot], cancel: &AtomicBool) -> Result<Vec<String>, Failure> {
    use std::{fs, io::{BufReader, Read}, sync::atomic::Ordering};

    let mut files = Vec::new();
    let mut buffer = vec![0; 256 * 1024];
    for item in payload_files(depots) {
        if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
        if item.md5.is_none() && item.sha256.is_none() { continue; }
        let path = item.path.iter().fold(dir.to_owned(), |path, part| path.join(part));
        if !fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == item.size()) { continue; }
        let mut file = BufReader::new(fs::File::open(&path).map_err(|_| UNAVAILABLE)?);
        let mut md5 = item.md5.as_ref().map(|_| manifest::Md5::new());
        let mut sha256 = item.sha256.as_ref().map(|_| Sha256::new());
        loop {
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            let amount = file.read(&mut buffer).map_err(|_| UNAVAILABLE)?;
            if amount == 0 { break; }
            if let Some(hash) = &mut md5 { hash.update(&buffer[..amount]); }
            if let Some(hash) = &mut sha256 { hash.update(&buffer[..amount]); }
        }
        let md5_matches = md5.zip(item.md5.as_ref()).is_none_or(|(hash, expected)| hash.hex() == *expected);
        let sha256_matches = sha256.zip(item.sha256.as_ref())
            .is_none_or(|(hash, expected)| format!("{:x}", hash.finalize()) == *expected);
        if md5_matches && sha256_matches { files.push(item.name()); }
    }
    if files.is_empty() { return Err("Aster could not verify the previously installed GOG build".into()); }
    Ok(files)
}

/// The depots with only the game files named in `wanted` (lower-case paths, forward slashes):
/// what a repair downloads. A depot's small-files container stays whole, its files are cut from it.
fn depots_of(depots: Vec<Depot>, wanted: &HashSet<String>) -> Vec<Depot> {
    depots.into_iter().filter_map(|mut depot| {
        depot.files.items.retain(|item| item.kind == manifest::Kind::File && !item.support
            && wanted.contains(&item.name().to_lowercase()));
        (!depot.files.items.is_empty()).then_some(depot)
    }).collect()
}

/// Downloads into `stage` the files of the installed build named in `wanted` (lower-case paths,
/// forward slashes), for a repair; returns the names written. The build is the one the registry
/// row names, as long as GOG still lists it: a file of another build is never fetched. The
/// installed game is not read or written here.
pub(crate) async fn fetch_installed_files(app: &AppHandle, g: &Game, row: &Value, stage: &Path,
    wanted: &HashSet<String>, cancel: &Arc<AtomicBool>,
    report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<Vec<String>, Failure> {
    let installed = row.get("build_id").and_then(Value::as_str).ok_or(UNAVAILABLE)?;
    let state = app.state::<AppState>();
    let state: &AppState = &state;
    let token = crate::external_stores::gog_account(state).await?;
    let client = http()?;
    let http = &client;
    let builds = build_list(http, Some(&token), &g.source_id).await?;
    let selected = manifest::builds(&builds).into_iter().find(|build| build.generation == 2 && build.id == installed)
        .ok_or(UNAVAILABLE)?;
    let (m, root, _) = build_manifest(http, &g.source_id, &selected).await?;
    let owned = owned(http, &token).await?;
    let language = row.get("language").and_then(Value::as_str);
    let mut depots = read_depots(http, &root, m.depots_for(language, &|id| owned.contains(id))).await?;
    let selected = game_local_dependencies(http, &m.dependencies).await?;
    let dependencies = read_dependency_depots(http, &selected, cancel).await?;
    validate_depot_paths(stage, &depots, &dependencies)?;
    depots.extend(dependencies);
    let depots = depots_of(depots, wanted);
    let names: Vec<String> = payload_files(&depots).map(|item| item.name()).collect();
    if names.is_empty() { return Ok(names); }
    let _space = crate::store_game_operations::disk_space::ensure_space(stage, payload_files(&depots).map(|item| item.size()).sum()).await?;
    // Asked for with a fresh token each time, as an install does.
    let secure_link: SecureLink<'_> = Arc::new(move |product: String| {
        Box::pin(async move {
            if product == DEPENDENCY_KEY { return dependency_links(http).await; }
            if !numeric(&product) { return Err(UNAVAILABLE.to_owned()); }
            let token = crate::external_stores::gog_account(state).await?;
            get_json(http.get(format!("{CONTENT}/{product}/secure_link"))
                .query(&[("generation", "2"), ("_version", "2"), ("path", "/")]).bearer_auth(token), "secure-link").await
        })
    });
    let mut forward = |p: gog_download::Progress| report(p.percent().min(99.0), p.downloaded, p.total);
    gog_download::install(http, &depots, secure_link, stage, cancel, &mut forward).await?;
    Ok(names)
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
    install_from(&app.state::<AppState>(), g, dir, language, expected, installed, cancel, report).await
}

#[cfg(all(test, windows))]
pub(super) async fn install_current(state: &AppState, g: &Game, dir: &Path, language: Option<&str>, expected: Option<&str>,
    cancel: &Arc<AtomicBool>, report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<Value, Failure> {
    install_from(state, g, dir, language, expected, None, cancel, report).await
}

#[allow(clippy::too_many_arguments)]
async fn install_from(state: &AppState, g: &Game, dir: &Path, language: Option<&str>, expected: Option<&str>,
    installed: Option<(&Path, &Value)>, cancel: &Arc<AtomicBool>, report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<Value, Failure> {
    let token = crate::external_stores::gog_account(state).await?;
    let http = http()?;
    transfers::step(&g.id, Step::Manifest);
    let selected = build(&http, Some(&token), &g.source_id).await?;
    if expected.is_some_and(|build_id| build_id != selected.0.build_id) {
        return Err("The available update changed. Check for updates again.".into());
    }
    transfers::step(&g.id, Step::Catalog);
    let mut ownership = owned(&http, &token).await;
    // One more try: without this list the game installs without the DLC the player owns.
    if ownership.is_err() && !cancel.load(std::sync::atomic::Ordering::Acquire) { ownership = owned(&http, &token).await; }
    let owned = if expected.is_some() { ownership? } else {
        ownership.unwrap_or_else(|_| {
            crate::log::warn("GOG install: owned DLC list unavailable, installing the base game only");
            HashSet::new()
        })
    };
    install_selected(state, &http, selected, &owned, g, dir, language, installed, cancel, report).await
}

#[cfg(all(test, windows))]
pub(crate) const JILL_OLD_BUILD: &str = "51686657627601624";
#[cfg(all(test, windows))]
pub(crate) const JILL_NEW_BUILD: &str = "52095484978836882";
#[cfg(all(test, windows))]
pub(crate) const JILL_PRODUCT: &str = "1129701343";

#[cfg(all(test, windows))]
pub(crate) async fn install_jill_probe_baseline(state: &AppState, g: &Game, dir: &Path, cancel: &Arc<AtomicBool>,
    report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<Value, Failure> {
    if g.source != "gog" || g.source_id != JILL_PRODUCT { return Err("qa-unexpected-product".into()); }
    let token = crate::external_stores::gog_account(state).await?;
    let http = http()?;
    let owned = owned(&http, &token).await?;
    if !owned.contains(JILL_PRODUCT) { return Err("qa-entitlement-missing".into()); }
    let catalog = build_list(&http, Some(&token), JILL_PRODUCT).await?;
    let current = manifest::installable_build(&catalog).map_err(|_| "qa-target-build-missing")?;
    if current.id != JILL_NEW_BUILD { return Err("qa-target-build-changed".into()); }
    let previous = manifest::builds(&catalog).into_iter()
        .find(|build| build.generation == 2 && build.id == JILL_OLD_BUILD)
        .ok_or("qa-baseline-build-missing")?;
    let selected = build_manifest(&http, JILL_PRODUCT, &previous).await?;
    install_selected(state, &http, selected, &owned, g, dir, Some("en-US"), None, cancel, report).await
}

#[allow(clippy::too_many_arguments)]
async fn install_selected(state: &AppState, http: &Client, selected: (BuildManifest, String, String),
    owned: &HashSet<String>, g: &Game, dir: &Path, language: Option<&str>, installed: Option<(&Path, &Value)>, cancel: &Arc<AtomicBool>,
    report: &mut (dyn FnMut(f32, u64, u64) + Send)) -> Result<Value, Failure> {
    let (m, root, version) = selected;
    let languages = m.languages(&|p| owned.contains(p));
    let selected = manifest::pick_language(&languages, language, language.unwrap_or("en"));
    // An update's stage starts from the installed files and their journal: there the language
    // is only a preference, as it always was for updates.
    if dir.join(gog_download::JOURNAL).is_file() && !crate::store_game_operations::is_update_stage(dir) && language.is_some_and(|previous|
        selected.as_deref().is_none_or(|selected| !previous.eq_ignore_ascii_case(selected))) {
        return Err("The language of this download is no longer available. Cancel the download and start again.".into());
    }
    let language = selected;
    let chosen = m.depots_for(language.as_deref(), &|p: &str| owned.contains(p));
    if chosen.is_empty() { return Err(Failure::fixed(Code::GogNoDownload, "GOG has no Windows download for this game")); }
    // The DLC whose files this install holds, for the DLC list in the game's details.
    let mut dlcs: Vec<String> = chosen.iter().map(|depot| depot.product_id.clone())
        .filter(|product| *product != m.base_product_id).collect();
    dlcs.sort();
    dlcs.dedup();
    let (disk, _) = m.size_for(language.as_deref(), &|p: &str| owned.contains(p));
    transfers::step(&g.id, Step::Depots);
    let selected = game_local_dependencies(http, &m.dependencies).await?;
    let disk = selected.iter().fold(disk, |size, (_, extra)| size.saturating_add(*extra));
    let mut depots = read_depots(http, &root, chosen).await?;
    let dependencies = read_dependency_depots(http, &selected, cancel).await?;
    validate_depot_paths(dir, &depots, &dependencies)?;
    depots.extend(dependencies);
    // What the folder already has is checked first, and what isn't this build's leaves it: the
    // space count then credits only files that stay, so an update is asked for room for what
    // changes and never for less than it will write. Only file lists were fetched so far.
    let planned = gog_download::check_existing(&depots, dir, cancel).await?;
    transfers::step(&g.id, Step::Space);
    let _space = crate::store_game_operations::disk_space::ensure_space(dir, disk).await?;
    let mut files: Vec<_> = payload_files(&depots).map(|item| item.name()).collect();

    // Secure links are asked for with a fresh token each time: a long download outlives one.
    let secure_link: SecureLink<'_> = Arc::new(move |product: String| {
        Box::pin(async move {
            if product == DEPENDENCY_KEY { return dependency_links(http).await; }
            if !numeric(&product) { return Err(UNAVAILABLE.to_owned()); }
            let token = crate::external_stores::gog_account(state).await?;
            get_json(http.get(format!("{CONTENT}/{product}/secure_link"))
                .query(&[("generation", "2"), ("_version", "2"), ("path", "/")]).bearer_auth(token), "secure-link").await
        })
    });
    let mut payload_progress = gog_download::Progress::default();
    let mut forward = |p: gog_download::Progress| {
        report(p.percent().min(99.0), p.downloaded, p.total);
        payload_progress = p;
    };
    transfers::step(&g.id, Step::Payload);
    gog_download::install_checked(http, &depots, secure_link.clone(), dir, Some(planned), installed.map(|(folder, _)| folder), cancel, &mut forward).await?;
    // The setup programs Galaxy would run for this game: beside the install, never part of its outcome.
    #[cfg(windows)]
    if installed.is_none() {
        tauri::async_runtime::spawn(run_redistributables(state.dir().to_path_buf(), g.id.clone(), m.dependencies.clone()));
    }

    let info = std::fs::read_to_string(dir.join(format!("goggame-{}.info", m.base_product_id))).unwrap_or_default();
    // The play task GOG ships, or the program the player picked after a download without one.
    let program = |path: &str| crate::store_game_operations::checked_exe(dir, path).is_some();
    let task = manifest::play_task(&info).filter(|task| program(&task.path)).or_else(|| {
        // An update keeps the program the installed copy starts with, when the new build still has it.
        let kept = installed.and_then(|(_, row)| row["executable"].as_str()).map(str::to_owned);
        let picked = crate::store_game_operations::chosen_program(state.dir(), &g.id).or(kept).filter(|path| program(path))?;
        Some(manifest::PlayTask { path: picked, arguments: String::new(), working_dir: String::new() })
    });
    let Some(task) = task else {
        // Everything is downloaded and verified: list it again, so the next try checks the
        // files instead of fetching them, and leave them where they are.
        gog_download::remember_finished(dir, &files);
        crate::failure::warn(Code::StoreProgramMissing, &format!("install {}: goggame-{}.info names no program the download has", g.id, m.base_product_id));
        return Err(crate::store_game_operations::PROGRAM_MISSING);
    };
    let needed = dosbox_config_paths(&task.path, &task.working_dir, &task.arguments)?;
    let scummvm = scummvm_config_paths(&task.path, &task.working_dir, &task.arguments)?;
    let mut configured = support_configs(&depots, &needed, &files)?;
    if !scummvm.is_empty() {
        let existing_scummvm = scummvm.iter().filter(|path| scummvm_config_present(dir, path));
        let supplied: Vec<_> = files.iter().chain(existing_scummvm).cloned().collect();
        configured.extend(select_support_configs(&depots, &scummvm, &supplied, None)?);
    }
    let mut total_progress = payload_progress;
    if !configured.is_empty() {
        transfers::step(&g.id, Step::Support);
        validate_depot_paths(dir, &depots, &configured)?;
        let mut forward = |p: gog_download::Progress| {
            let all = gog_download::Progress {
                downloaded: payload_progress.downloaded + p.downloaded,
                total: payload_progress.total + p.total,
            };
            report(all.percent().clamp(99.0, 100.0), all.downloaded, all.total);
            total_progress = all;
        };
        gog_download::install(http, &configured, secure_link, dir, cancel, &mut forward).await?;
        files.extend(payload_files(&configured).map(|item| item.name()));
    }
    if missing_config(dir, &needed) { return Err(MISSING_CONFIG.into()); }
    let generated_config = ensure_scummvm_config(dir, &scummvm, &m.base_product_id, language.as_deref())?;
    report(100.0, total_progress.downloaded, total_progress.total);
    transfers::step(&g.id, Step::Inventory);
    crate::store_game_operations::record_inventory(dir, files, cancel).await?;
    let title = m.products.iter().find(|(id, _)| *id == m.base_product_id).map(|(_, name)| name.as_str())
        .filter(|name| !name.is_empty()).unwrap_or(&g.name);
    Ok(json!({
        "id": g.source_id, "title": title, "version": version, "build_id": m.build_id,
        "install_path": dir.to_string_lossy(), "executable": task.path.replace('\\', "/"),
        "arguments": task.arguments, "working_dir": task.working_dir.replace('\\', "/"),
        "language": language, "install_size": disk, "platform": "windows", "generated_config": generated_config,
        "dlcs": dlcs,
    }))
}

/// Starts an installed game the way its play task says: program, arguments, working folder.
pub(crate) fn launch(dir: &Path, exe: &Path, row: &Value, extra: &[std::ffi::OsString]) -> Result<Option<u32>, String> {
    if needs_dosbox_repair(dir, row) { return Err(MISSING_CONFIG.into()); }
    let working_dir = row["working_dir"].as_str().unwrap_or_default();
    let arguments = row["arguments"].as_str().unwrap_or_default();
    repair_scummvm_offline(dir, row)?;
    let cwd = Some(working_dir).filter(|w| !w.is_empty()).and_then(manifest::safe_relative)
        .map(|parts| parts.iter().fold(dir.to_owned(), |p, s| p.join(s)))
        .filter(|p| p.is_dir())
        .or_else(|| exe.parent().map(Path::to_owned))
        .unwrap_or_else(|| dir.to_owned());
    let mut command = std::process::Command::new(exe);
    if exe.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.eq_ignore_ascii_case("scummvm.exe")) {
        // ScummVM creates a status console that can take focus before the game window.
        command.arg("--no-console");
    }
    let child = command.args(crate::epic_install::split_args(arguments))
        .args(extra).current_dir(cwd)
        .spawn().map_err(|error| format!("Couldn't start the game: {error}"))?;
    Ok(Some(child.id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repair_downloads_only_the_named_game_files() {
        let item = |path: &str, kind: manifest::Kind, support: bool| manifest::Item {
            path: path.split('/').map(str::to_owned).collect(), kind, chunks: vec![], md5: None, sha256: None, support, sfc: None,
        };
        let small = manifest::Chunk { md5: "a".repeat(32), size: 4, compressed_md5: "b".repeat(32), compressed_size: 3 };
        let depots = vec![
            Depot { product: "1".into(), files: manifest::DepotManifest { small_files: vec![small.clone()], items: vec![
                item("Game.exe", manifest::Kind::File, false), item("Data", manifest::Kind::Directory, false),
                item("Data/Level.pak", manifest::Kind::File, false), item("Data/Other.pak", manifest::Kind::File, false),
                item("setup.ini", manifest::Kind::File, true),
            ] } },
            Depot { product: "2".into(), files: manifest::DepotManifest { small_files: vec![], items: vec![item("Extra.pak", manifest::Kind::File, false)] } },
        ];
        let wanted = HashSet::from(["game.exe", "data", "data/level.pak", "setup.ini", "missing.pak"].map(str::to_owned));
        let part = depots_of(depots, &wanted);
        assert_eq!(part.len(), 1, "a depot with nothing to fetch is left out");
        assert_eq!(part[0].product, "1");
        assert_eq!(part[0].files.small_files, [small]);
        assert_eq!(payload_files(&part).map(|item| item.name()).collect::<Vec<_>>(), ["Game.exe", "Data/Level.pak"]);
        assert_eq!(part[0].files.items.len(), 2, "no folder and no installer file");
    }

    #[test]
    fn runtime_repository_accepts_only_the_official_cdn_and_exact_digest_path() {
        const TAIL: &str = "/content-system/v2/dependencies/meta/29/e3/29e3a805a0334ce7a1c85cecc2c78d9e";
        for host in ["cdn.gog.com", "gog-cdn-fastly.gog.com", "gog-cdn.gcdn.co"] {
            let url = format!("https://{host}{TAIL}");
            assert_eq!(dependency_repository_url(&url).unwrap().as_str(), url);
        }
        for origin in ["http://gog-cdn.gcdn.co", "https://bad.gcdn.co", "https://gog-cdn.gcdn.co.example",
            "https://example.gog.com", "https://gog-cdn.gcdn.co@evil.example", "https://user@gog-cdn.gcdn.co",
            "https://cdn.gog.com:444"] {
            assert!(dependency_repository_url(&format!("{origin}{TAIL}")).is_none(), "{origin}");
        }
        let origin = "https://gog-cdn.gcdn.co";
        for path in [TAIL.replace("dependencies/meta", "meta"), TAIL.replace("29/e3", "00/e3"),
            format!("{TAIL}/more"), format!("{TAIL}?name=dosbox"), format!("{TAIL}#repository")] {
            assert!(dependency_repository_url(&format!("{origin}{path}")).is_none(), "{path}");
        }
    }

    #[test]
    fn install_languages_use_the_base_game_and_size_each_choice() {
        let depot = |product: &str, language: &str, size| manifest::Depot {
            product_id: product.into(), languages: vec![language.into()], size,
            manifest: String::new(), compressed_size: 0,
        };
        let m = BuildManifest { base_product_id: "1".into(), depots: vec![
            depot("1", "*", 100), depot("1", "en-US", 9), depot("1", "de-DE", 16),
            depot("2", "fr-FR", 31), depot("2", "de-DE", 2),
        ], ..Default::default() };
        let owned = HashSet::from(["2".into()]);
        let fresh = install_languages(&m, &owned, 5, None, "en");
        assert_eq!(fresh.available, ["en-US", "de-DE"]);
        assert_eq!(fresh.selected.as_deref(), Some("en-US"));
        assert_eq!((fresh.size, fresh.sizes["de-DE"]), (114, 123));
        let pending = install_languages(&m, &owned, 5, Some("de-DE"), "en");
        assert_eq!(pending.selected.as_deref(), Some("de-DE"));
        assert_eq!(pending.size, 123);
    }

    #[test]
    fn dosbox_configuration_stays_inside_the_game_and_uses_its_working_folder() {
        let paths = dosbox_config_paths("DOSBOX/dosbox.exe", "DOSBOX",
            r#"-conf "..\dosbox_jill.conf" -conf "..\dosbox_jill_single.conf" -noconsole"#).unwrap();
        assert_eq!(paths, ["dosbox_jill.conf", "dosbox_jill_single.conf"]);
        assert!(dosbox_config_paths("DOSBOX/dosbox.exe", "DOSBOX", r"-conf ..\..\outside.conf").is_err());
        assert!(dosbox_config_paths("DOSBOX/dosbox.exe", "DOSBOX", r"-conf C:\outside.conf").is_err());
        assert!(dosbox_config_paths("game.exe", ".", "-conf another-format").unwrap().is_empty());
    }

    #[test]
    fn only_dosbox_configs_named_by_the_play_task_are_selected() {
        let entry = |path: &[&str]| manifest::Item {
            path: path.iter().map(|value| (*value).to_owned()).collect(),
            kind: manifest::Kind::File, chunks: Vec::new(), md5: None, sha256: None,
            support: true, sfc: Some((0, 9)),
        };
        let depots = vec![Depot { product: "123".into(), files: manifest::DepotManifest {
            items: vec![entry(&["app", "required.conf"]), entry(&["app", "extra.conf"]),
                entry(&["app", "DOSBOX", "dosbox.exe"])],
            small_files: Vec::new(),
        } }];
        let configs = support_configs(&depots, &["required.conf".into()], &[]).unwrap();
        assert_eq!(payload_files(&configs).map(|item| item.name()).collect::<Vec<_>>(), ["required.conf"]);
        assert!(support_configs(&depots, &["missing.conf".into()], &[]).is_err());
        assert!(support_configs(&depots, &["required.conf".into()], &["required.conf".into()]).unwrap().is_empty());
    }

    #[test]
    fn scummvm_ini_follows_only_the_game_play_task_inside_the_install() {
        assert_eq!(scummvm_config_paths("ScummVM/scummvm.exe", "ScummVM", r#"-c "..\beneath.ini" beneath"#).unwrap(), ["beneath.ini"]);
        assert_eq!(scummvm_config_paths("ScummVM/scummvm.exe", "", "--config=../pack.ini game").unwrap(), ["pack.ini"]);
        assert!(scummvm_config_paths("scummvm.exe", "", "-c ../../other.ini game").is_err());
        assert!(scummvm_config_paths("scummvm.exe", "", r"-c C:\game.ini game").is_err());
        assert!(scummvm_config_paths("other.exe", "", "-c arbitrary.ini game").unwrap().is_empty());
    }

    #[test]
    fn scummvm_keeps_existing_files_and_fails_before_spawn_if_repair_is_unknown() {
        let dir = std::env::temp_dir().join(format!("aster-gog-ini-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("beneath.ini");
        let configs = ["beneath.ini".into()];
        assert!(ensure_scummvm_config(&dir, &configs, "123", Some("it-IT")).is_err());
        assert!(ensure_scummvm_config(&dir, &configs, BENEATH_PRODUCT, Some("it-IT")).is_err());
        std::fs::write(&file, b"[private target]\nmy_setting=true\n").unwrap();
        assert!(ensure_scummvm_config(&dir, &configs, BENEATH_PRODUCT, Some("it-IT")).is_ok());
        assert_eq!(std::fs::read(&file).unwrap(), b"[private target]\nmy_setting=true\n");
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn sky_uses_the_installed_locale_and_the_verified_text_resource() {
        let script = json!({"productId": BENEATH_PRODUCT, "actions": [
            {"languages":["*"], "install":{"action":"supportData", "arguments":{"type":"folder","target":"{app}/saves","saveGameData":true}}},
            {"languages":["*"], "install":{"action":"setIni", "arguments":{"filename":r"{app}\beneath.ini","section":"beneath","keyType":"string","keyName":"path","keyValue":"{app}"}}},
            {"languages":["*"], "install":{"action":"setIni", "arguments":{"filename":r"{app}\beneath.ini","section":"beneath","keyType":"string","keyName":"savepath","keyValue":r"{app}\saves"}}}
        ]});
        let mut index = vec![8, 0, 0, 0];
        for id in (60600..=60656_u16).step_by(8) {
            index.extend(id.to_le_bytes());
            index.extend([0; 6]);
        }
        for (locale, expected) in [("en-US", "us"), ("en-GB", "gb"), ("de-DE", "de"), ("fr-FR", "fr"),
            ("sv-SE", "se"), ("it-IT", "it"), ("pt-PT", "br"), ("es-ES", "es")] {
            let info = json!({"gameId": BENEATH_PRODUCT, "languages":[locale]});
            let expected = format!("language={expected}\r\n");
            assert!(beneath_config(&info, &script, &index, Some(locale)).unwrap().contains(&expected));
            assert!(beneath_config(&info, &script, &index, None).unwrap().contains(&expected));
            assert!(beneath_config(&info, &script, &index[..4], Some(locale)).is_none());
        }
        let info = json!({"gameId": BENEATH_PRODUCT, "languages":["ru-RU"]});
        assert!(beneath_config(&info, &script, &index, Some("ru-RU")).is_none());
        let info = json!({"gameId": BENEATH_PRODUCT, "languages":["it-IT"]});
        assert!(beneath_config(&info, &script, &index, Some("fr-FR")).is_none());
    }

    #[test]
    fn scummvm_activity_repair_uses_the_installed_play_task() {
        let root = std::env::temp_dir().join(format!("aster-gog-repair-check-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut row = json!({"id": BENEATH_PRODUCT, "language":"it-IT", "executable":"ScummVM/scummvm.exe",
            "working_dir":"ScummVM", "arguments":r#"-c "..\beneath.ini" beneath"#});
        assert!(needs_scummvm_repair(&root, &row));
        std::fs::write(root.join(BENEATH_INI), b"[beneath]\r\ngameid=sky\r\n").unwrap();
        assert!(!needs_scummvm_repair(&root, &row));
        row["arguments"] = json!(r"-c ..\..\external.ini external");
        assert!(!needs_scummvm_repair(&root, &row));
        assert!(repair_scummvm_offline(&root, &row).is_err());
        std::fs::remove_file(root.join(BENEATH_INI)).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
