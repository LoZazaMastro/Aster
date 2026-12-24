use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::Scan;
use crate::model::{Art, Game, Launch};
use crate::vdf::{self, Vdf};

/// Tools and runtimes that Steam installs as "apps" but nobody wants on a game shelf.
const BLOCKED_IDS: &[u32] = &[228980, 250820, 993090, 1070560, 1391110, 1628350, 1493710, 2180100, 1826330, 1161040];

const STEAMID64_BASE: u64 = 76561197960265728;

pub fn scan() -> Scan {
    let Some(root) = steam_root() else { return Scan::default() };
    let usage = user_playtime(&root);
    let mut games = Vec::new();

    for (_, path) in manifest_locations(&root, None) {
        let Some(apps) = path.parent() else { continue };
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let manifest = vdf::parse(&text);
        let Some(state) = manifest.get("AppState") else { continue };
        if let Some(game) = game_from_manifest(&root, apps, state, &usage) {
            games.push(game);
        }
    }

    Scan { games, asset_dirs: vec![root.join("appcache").join("librarycache")] }
}

pub(crate) fn steam_client() -> Option<PathBuf> {
    let client = steam_root()?.join("steam.exe");
    client.is_file().then_some(client)
}

/// Resolves the installed directory for any Steam app (including tools such as Lossless Scaling).
pub(crate) fn app_install_dir(appid: u32) -> Option<PathBuf> {
    let root = steam_root()?;
    for (lib, _) in library_paths(&root) {
        let apps = lib.join("steamapps");
        let manifest_path = apps.join(format!("appmanifest_{appid}.acf"));
        let Ok(text) = fs::read_to_string(&manifest_path) else { continue };
        let parsed = vdf::parse(&text);
        let Some(state) = parsed.get("AppState") else { continue };
        let flags: u32 = state.str("StateFlags").and_then(|s| s.parse().ok()).unwrap_or(0);
        if flags & 4 == 0 {
            continue;
        }
        let Some(folder) = state.str("installdir") else { continue };
        if folder.is_empty() || folder == "." || folder == ".." || folder.contains(['\\', '/', ':'])
            || folder.chars().any(char::is_control)
        {
            continue;
        }
        let dir = apps.join("common").join(folder);
        if dir.is_dir() {
            return Some(dir);
        }
    }
    None
}

fn installed_app(state: &Vdf) -> Option<(u32, String)> {
    let appid: u32 = state.str("appid")?.parse().ok()?;
    let name = state.str("name")?.trim().to_string();
    let flags: u32 = state.str("StateFlags").and_then(|s| s.parse().ok()).unwrap_or(0);
    // Bit 4 = fully installed; other bits (update queued, etc.) may ride along.
    if flags & 4 == 0 || is_blocked(appid, &name) {
        return None;
    }
    Some((appid, name))
}

pub(crate) fn installed_folders(apps: &Path) -> Vec<(PathBuf, String)> {
    let Ok(entries) = fs::read_dir(apps) else { return Vec::new(); };
    entries.flatten().filter_map(|entry| {
        let file = entry.file_name();
        let appid = file.to_str()?.strip_prefix("appmanifest_")?.strip_suffix(".acf")?.parse::<u32>().ok()?;
        let path = entry.path();
        let info = fs::symlink_metadata(&path).ok()?;
        if !info.is_file() || info.len() > 1_048_576 || crate::replaced_media::reparse_point(&info) { return None; }
        let document = vdf::parse(&fs::read_to_string(path).ok()?);
        let state = document.get("AppState")?;
        let (id, title) = installed_app(state)?;
        if id != appid { return None; }
        let folder = state.str("installdir")?;
        if folder.is_empty() || folder == "." || folder == ".." || folder.contains(['\\', '/', ':'])
            || folder.chars().any(char::is_control) { return None; }
        Some((apps.join("common").join(folder), title))
    }).collect()
}

fn game_from_manifest(root: &Path, apps: &Path, state: &Vdf, usage: &HashMap<u32, (u64, i64)>) -> Option<Game> {
    let (appid, name) = installed_app(state)?;
    let mut game = Game::new("steam", appid.to_string(), name, Launch::Uri { uri: format!("steam://rungameid/{appid}") });
    if let Some(dir) = state.str("installdir") {
        game.install_dir = Some(apps.join("common").join(dir).to_string_lossy().to_string());
    }
    game.size_bytes = state.str("SizeOnDisk").and_then(|s| s.parse().ok());
    game.steam_app_id = Some(appid);
    game.art = local_art(root, appid);
    game.art.extend(&cdn_art(appid));
    if let Some(&(minutes, last)) = usage.get(&appid) {
        game.playtime_minutes = minutes;
        game.last_played = played_date(minutes, last);
    }
    Some(game)
}

/// Steam's actual per-title transfer counters and state.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Manifest {
    pub flags: u32,
    pub build_id: Option<u64>,
    pub to_download: u64,
    pub downloaded: Option<u64>,
    pub to_stage: u64,
    pub staged: u64,
}

impl Manifest {
    /// "Update required" joins the installed bit while the game is being removed.
    pub fn installed(&self) -> bool {
        self.flags & 4 != 0 && self.flags & 2 == 0
    }

    pub(crate) fn updated_from(&self, build: u64) -> bool {
        self.installed() && self.build_id.is_some_and(|id| id > 0 && id != build)
    }

    /// Steam got to this game; until then it sits in the queue.
    pub fn started(&self) -> bool {
        self.flags & 1024 != 0
    }

    /// On its way for the first time, as opposed to an update of a game that can already play.
    pub fn downloading(&self) -> bool {
        self.flags & 2 != 0 && self.flags & 4 == 0
    }

    /// An installed title requiring an update does not imply Steam has started transferring it.
    pub fn transfer_phase(&self) -> Option<&'static str> {
        const UNINSTALLING: u32 = 2048;
        const UPDATE_RUNNING: u32 = 256;
        const UPDATE_PAUSED: u32 = 512;
        const VALIDATING: u32 = 131_072;
        const ADDING_FILES: u32 = 262_144;
        const PREALLOCATING: u32 = 524_288;
        const DOWNLOADING: u32 = 1_048_576;
        const STAGING: u32 = 2_097_152;
        const COMMITTING: u32 = 4_194_304;
        const UPDATE_STOPPING: u32 = 8_388_608;

        if self.flags & UNINSTALLING != 0 {
            return None;
        }
        if self.flags & (UPDATE_PAUSED | UPDATE_STOPPING) != 0 {
            return Some("paused");
        }
        if self.flags & DOWNLOADING != 0 {
            return Some("downloading");
        }
        if self.flags & (VALIDATING | ADDING_FILES | STAGING | COMMITTING) != 0 {
            return Some("installing");
        }
        if self.flags & PREALLOCATING != 0 {
            return Some("pending");
        }
        if self.started() || self.flags & UPDATE_RUNNING != 0 {
            if (self.to_stage > 0 && self.staged >= self.to_stage)
                || (self.to_download > 0 && self.downloaded.is_some_and(|bytes| bytes >= self.to_download))
            {
                return Some("installing");
            }
            if self.to_download > 0 && self.downloaded.is_some_and(|bytes| bytes > 0) {
                return Some("downloading");
            }
            return Some("pending");
        }
        (self.downloading() && self.flags & (32 | 128) == 0).then_some("pending")
    }
}

fn parse_manifest(text: &str) -> Option<Manifest> {
    let manifest = vdf::parse(text.trim_start_matches('\u{feff}'));
    manifest_fields(manifest.get("AppState")?)
}

fn manifest_fields(state: &Vdf) -> Option<Manifest> {
    let number = |key: &str| state.str(key).and_then(|s| s.parse().ok());
    Some(Manifest {
        flags: state.str("StateFlags")?.parse().ok()?,
        build_id: number("buildid"),
        to_download: number("BytesToDownload").unwrap_or_default(),
        downloaded: number("BytesDownloaded"),
        to_stage: number("BytesToStage").unwrap_or_default(),
        staged: number("BytesStaged").unwrap_or_default(),
    })
}
pub fn read_manifest(path: &Path) -> Option<Manifest> {
    parse_manifest(&fs::read_to_string(path).ok()?)
}

pub fn manifest_path(appid: u32) -> Option<PathBuf> {
    let root = steam_root()?;
    manifest_locations(&root, Some(appid)).remove(&appid)
}

pub(crate) fn app_manifest_locations() -> Vec<(u32, PathBuf)> {
    steam_root().map(|root| manifest_locations(&root, None).into_iter().collect()).unwrap_or_default()
}

fn visit_manifest_locations(root: &Path, only: Option<u32>, include_indexed_paths: bool, mut visit: impl FnMut(u32, bool, PathBuf)) {
    for (library, owned) in library_paths(root) {
        let apps = library.join("steamapps");
        if let Some(id) = only {
            let path = apps.join(format!("appmanifest_{id}.acf"));
            if path.is_file() || include_indexed_paths && owned.contains(&id) { visit(id, owned.contains(&id), path); }
        } else {
            if include_indexed_paths {
                for id in &owned { visit(*id, true, apps.join(format!("appmanifest_{id}.acf"))); }
            }
            let Ok(entries) = fs::read_dir(&apps) else { continue };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(id) = name.to_str().and_then(|s| s.strip_prefix("appmanifest_")).and_then(|s| s.strip_suffix(".acf")).and_then(|s| s.parse().ok()) else { continue };
                let listed = owned.contains(&id);
                if !include_indexed_paths || !listed { visit(id, listed, entry.path()); }
            }
        }
    }
}

/// Moving a game can leave an obsolete manifest on another volume. Steam indexes the
/// owning volume in libraryfolders.vdf; older clients omit this index.
fn manifest_locations(root: &Path, only: Option<u32>) -> BTreeMap<u32, PathBuf> {
    let mut found = BTreeMap::<u32, (bool, PathBuf)>::new();
    visit_manifest_locations(root, only, false, |id, listed, path| {
        let prefer = match found.get(&id) {
            None => true,
            Some((was_listed, previous)) if *was_listed == listed => {
                let rank = |p: &Path| read_manifest(p).map(|m| (m.flags & 4 != 0, m.started() || m.flags & 256 != 0));
                rank(&path) > rank(previous)
            }
            Some(_) => listed,
        };
        if prefer { found.insert(id, (listed, path)); }
    });
    found.into_iter().map(|(id, (_, path))| (id, path)).collect()
}

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SteamAvailableUpdate {
    app_id: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    scheduled_at: Option<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    actionable: bool,
    #[serde(skip)]
    installed_build: Option<u64>,
}

fn available_update(id: u32, text: &str) -> Option<SteamAvailableUpdate> {
    if id == 0 || !text.trim_end().ends_with('}') { return None; }
    let document = vdf::parse(text.trim_start_matches('\u{feff}'));
    let state = document.get("AppState")?;
    let (manifest_id, title) = installed_app(state)?;
    let flags: u32 = state.str("StateFlags")?.parse().ok()?;
    // The local client records 0x2 | 0x4 for an installed app with a pending update.
    // Other flags can describe a transfer, removed data or an unknown state.
    let scheduled_at = state.str("ScheduledAutoUpdate").and_then(|time| time.parse().ok()).filter(|time| *time > 0);
    let installed_build = state.str("buildid").and_then(|id| id.parse().ok()).filter(|id| *id > 0);
    (manifest_id == id && !title.is_empty() && flags == (0x2 | 0x4))
        .then(|| SteamAvailableUpdate { app_id: id.to_string(), title, scheduled_at, actionable: false, installed_build })
}

fn read_update_manifest(path: &Path) -> Option<String> {
    const LIMIT: u64 = 1_048_576;
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > LIMIT || crate::replaced_media::reparse_point(&info) { return None; }
    let mut text = String::new();
    fs::File::open(path).ok()?.take(LIMIT + 1).read_to_string(&mut text).ok()?;
    if text.len() as u64 > LIMIT { return None; }
    text.trim_end().ends_with('}').then_some(text)
}

fn read_available_update(id: u32, path: &Path) -> Option<SteamAvailableUpdate> {
    available_update(id, &read_update_manifest(path)?)
}

#[cfg(windows)]
pub(crate) fn pending_update(id: u32) -> Option<(PathBuf, u64)> {
    let root = steam_root()?;
    let build = available_updates_in(&root, Some(id)).ok()?.pop()?.installed_build?;
    let path = manifest_locations(&root, Some(id)).remove(&id)?;
    if read_available_update(id, &path)?.installed_build? != build {
        return None;
    }
    Some((path, build))
}

pub(crate) fn read_title_manifest(id: u32, path: &Path) -> Option<Manifest> {
    let text = read_update_manifest(path)?;
    let document = vdf::parse(text.trim_start_matches('\u{feff}'));
    let state = document.get("AppState")?;
    let manifest_id = state.str("appid")?.parse::<u32>().ok()?;
    if id != manifest_id { return None; }
    manifest_fields(state)
}

fn read_active_update(id: u32, path: &Path) -> Option<Manifest> {
    let text = read_update_manifest(path)?;
    let document = vdf::parse(text.trim_start_matches('\u{feff}'));
    let state = document.get("AppState")?;
    let (manifest_id, _) = installed_app(state)?;
    if id == 0 || manifest_id != id { return None; }
    let manifest = manifest_fields(state)?;
    manifest.transfer_phase().is_some().then_some(manifest)
}

fn available_updates_in(root: &Path, only: Option<u32>) -> Result<Vec<SteamAvailableUpdate>, String> {
    fs::read_dir(root.join("steamapps")).map_err(|_| "Could not read the Steam library".to_owned())?;
    let mut found = BTreeMap::<u32, (bool, Option<SteamAvailableUpdate>)>::new();
    visit_manifest_locations(root, only, true, |id, listed, path| {
        let result = read_available_update(id, &path);
        match found.get_mut(&id) {
            None => { found.insert(id, (listed, result)); }
            Some(previous) if listed && !previous.0 => { *previous = (listed, result); }
            Some(previous) if previous.0 == listed => {
                match (&mut previous.1, result) {
                    // A missing or contrary manifest with equal authority overrides the update.
                    (_, None) => previous.1 = None,
                    // A schedule can be displayed only if all equally authoritative copies agree.
                    (Some(current), Some(next)) => {
                        if current.scheduled_at != next.scheduled_at {
                            current.scheduled_at = None;
                        }
                        if current.installed_build != next.installed_build {
                            current.installed_build = None;
                        }
                    }
                    (None, Some(_)) => {}
                }
            }
            _ => {}
        }
    });
    Ok(found.into_values().filter_map(|(_, update)| update).collect())
}

/// An installed title Steam has not checked yet: its record says up to date only because Steam has
/// been closed since the update came out (Andrea, 9 Dec: «finché steam non si avvia qui non compare
/// proprio niente»). Titles on a beta branch are left to Steam, which knows that branch's build.
#[derive(Debug, Clone, PartialEq)]
struct UpToDateClaim { appid: u32, title: String, installed_build: u64 }

fn up_to_date_claim(id: u32, text: &str) -> Option<UpToDateClaim> {
    let document = vdf::parse(text.trim_start_matches('\u{feff}'));
    let state = document.get("AppState")?;
    let (manifest_id, title) = installed_app(state)?;
    let flags: u32 = state.str("StateFlags")?.parse().ok()?;
    let beta = ["UserConfig", "MountedConfig"].iter()
        .filter_map(|key| state.get(key)?.str("BetaKey"))
        .any(|branch| !branch.trim().is_empty() && !branch.eq_ignore_ascii_case("public"));
    let installed_build = state.str("buildid")?.parse().ok().filter(|id| *id > 0)?;
    (manifest_id == id && id != 0 && !title.is_empty() && flags == 4 && !beta)
        .then_some(UpToDateClaim { appid: id, title, installed_build })
}

/// The build Steam serves to everyone, from api.steamcmd.net, a public mirror of Steam's app info:
/// Valve offers no public endpoint for it, and the client is the only other source. Andrea chose it
/// over starting Steam (9 Dec). Only the app ID is sent; answers are kept for three hours.
async fn public_build(http: &reqwest::Client, appid: u32) -> Option<u64> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<BTreeMap<u32, (Instant, Option<u64>)>> = Mutex::new(BTreeMap::new());
    const KEEP: Duration = Duration::from_secs(3 * 60 * 60);
    const RETRY: Duration = Duration::from_secs(30 * 60);
    if let Some((at, build)) = CACHE.lock().unwrap().get(&appid).copied() {
        if at.elapsed() < if build.is_some() { KEEP } else { RETRY } { return build; }
    }
    let build = async {
        let response = http.get(format!("https://api.steamcmd.net/v1/info/{appid}")).send().await.ok()?.error_for_status().ok()?;
        if response.content_length().is_some_and(|size| size > 4 * 1024 * 1024) { return None; }
        let body: serde_json::Value = response.json().await.ok()?;
        public_build_in(&body, appid)
    }.await;
    CACHE.lock().unwrap().insert(appid, (Instant::now(), build));
    build
}

fn public_build_in(body: &serde_json::Value, appid: u32) -> Option<u64> {
    if body["status"].as_str() != Some("success") { return None; }
    body["data"][appid.to_string()]["depots"]["branches"]["public"]["buildid"].as_str()?.parse().ok().filter(|id| *id > 0)
}

/// Updates Steam would find once started, for the titles it has not checked.
async fn silent_updates(claims: Vec<UpToDateClaim>) -> Vec<SteamAvailableUpdate> {
    use futures::{stream, StreamExt};
    let Ok(http) = reqwest::Client::builder().user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (Steam update check)"))
        .timeout(std::time::Duration::from_secs(15)).build() else { return Vec::new() };
    stream::iter(claims).map(|claim| {
        let http = http.clone();
        async move {
            let latest = public_build(&http, claim.appid).await?;
            CHECKED.lock().unwrap().insert(claim.appid, latest);
            (latest != claim.installed_build).then(|| SteamAvailableUpdate {
                app_id: claim.appid.to_string(), title: claim.title, scheduled_at: None, actionable: false,
                installed_build: Some(claim.installed_build),
            })
        }
    }).buffer_unordered(4).filter_map(std::future::ready).collect().await
}

/// A title the silent check found outdated, for an update request made while Steam's record still
/// says up to date: its record and installed build, as pending_update gives them for a flagged title.
pub(crate) fn silently_outdated(id: u32) -> Option<(PathBuf, u64)> {
    let path = manifest_locations(&steam_root()?, Some(id)).remove(&id)?;
    let claim = up_to_date_claim(id, &read_update_manifest(&path)?)?;
    let latest = CHECKED.lock().unwrap().get(&id).copied()?;
    (latest != claim.installed_build).then_some((path, claim.installed_build))
}

static CHECKED: std::sync::Mutex<BTreeMap<u32, u64>> = std::sync::Mutex::new(BTreeMap::new());

#[tauri::command]
pub(crate) async fn steam_available_updates(app: tauri::AppHandle, state: tauri::State<'_, crate::store::AppState>) -> Result<Vec<SteamAvailableUpdate>, String> {
    let installed: std::collections::BTreeSet<u32> = state.cache.lock().unwrap().library.iter()
        .filter(|game| game.source == "steam" && game.installed)
        .filter_map(|game| game.source_id.parse().ok()).collect();
    let (mut available, claims) = tauri::async_runtime::spawn_blocking(move || {
        let Some(root) = steam_root() else { return Ok((Vec::new(), Vec::new())); };
        let available = available_updates_in(&root, None)?;
        let mut claims = Vec::new();
        if !installed.is_empty() {
            for (id, path) in manifest_locations(&root, None) {
                if !installed.contains(&id) { continue; }
                if let Some(manifest) = read_active_update(id, &path) {
                    crate::steam_install::follow_passive_update(&app, id, path, manifest);
                } else if let Some(claim) = read_update_manifest(&path).and_then(|text| up_to_date_claim(id, &text)) {
                    claims.push(claim);
                }
            }
        }
        Ok::<_, String>((available, claims))
    }).await.map_err(|_| "Could not read the Steam library".to_owned())??;
    // Steam checks only while it runs: with it closed, ask which builds are current without starting it.
    let steam_closed = !crate::steam_install::steam_running(&mut sysinfo::System::new());
    if steam_closed && !claims.is_empty() {
        available.extend(silent_updates(claims).await);
    }
    #[cfg(windows)]
    // With Steam closed the update stays actionable: A starts Steam in the background first.
    if !available.is_empty() && crate::steam_update_client::reachable() {
        return Ok(available.into_iter().map(|mut update| {
            update.actionable = update.installed_build.is_some();
            update
        }).collect());
    }
    Ok(available)
}

/// Games Steam is installing, whoever asked it to.
pub fn downloading() -> Vec<u32> {
    app_manifest_locations().into_iter().filter_map(|(appid, path)| {
        read_manifest(&path).is_some_and(|manifest| manifest.transfer_phase().is_some()).then_some(appid)
    }).collect()
}

fn is_blocked(appid: u32, name: &str) -> bool {
    let n = name.to_lowercase();
    BLOCKED_IDS.contains(&appid)
        || n.contains("redistributable")
        || n.contains("steamworks")
        || n.contains("steam linux runtime")
        || n.contains("dedicated server")
        || n.starts_with("proton ")
}

/// Art served by Steam's public CDN. Works for most titles; newer ones may only have header art.
pub fn cdn_art(appid: u32) -> Art {
    let base = format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{appid}");
    Art {
        cover: vec![format!("{base}/library_600x900_2x.jpg"), format!("{base}/library_600x900.jpg")],
        hero: vec![format!("{base}/library_hero.jpg"), format!("{base}/header.jpg")],
        logo: vec![format!("{base}/logo.png")],
        icon: vec![format!("{base}/header.jpg")],
        ..Art::default()
    }
}

pub(crate) fn art_cache_root() -> Option<PathBuf> {
    Some(steam_root()?.join("appcache").join("librarycache"))
}

/// Images Steam already downloaded into its library cache: instant and available offline.
fn local_art(root: &Path, appid: u32) -> Art {
    let cache = root.join("appcache").join("librarycache");
    let mut found: Vec<PathBuf> = Vec::new();

    // Current layout: librarycache/<appid>/[<hash>/]<name>
    collect_files(&cache.join(appid.to_string()), 2, &mut found);
    // Legacy layout: librarycache/<appid>_<name>
    for name in ["library_600x900_2x.jpg", "library_600x900.jpg", "library_hero.jpg", "logo.png", "header.jpg"] {
        let p = cache.join(format!("{appid}_{name}"));
        if p.is_file() {
            found.push(p);
        }
    }

    let pick = |names: &[&str]| -> Vec<String> {
        names
            .iter()
            .flat_map(|want| {
                found.iter().filter(move |p| {
                    let f = p.file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
                    f == *want || f.ends_with(&format!("_{want}"))
                })
            })
            .map(|p| p.to_string_lossy().to_string())
            .collect()
    };

    Art {
        cover: pick(&["library_600x900_2x.jpg", "library_600x900.jpg", "library_capsule.jpg"]),
        hero: pick(&["library_hero.jpg"]),
        logo: pick(&["logo_2x.png", "logo.png"]),
        icon: pick(&["header.jpg"]),
        ..Art::default()
    }
}

fn collect_files(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 1 {
                collect_files(&path, depth - 1, out);
            }
        } else {
            out.push(path);
        }
    }
}

fn library_paths(root: &Path) -> Vec<(PathBuf, std::collections::HashSet<u32>)> {
    let mut out = vec![(root.to_path_buf(), std::collections::HashSet::new())];
    let Ok(text) = fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) else { return out };
    let parsed = vdf::parse(&text);
    let Some(folders) = parsed.get("libraryfolders") else { return out };
    for (_, entry) in folders.entries() {
        // Newer files nest `{ "path" … }`; older ones map index → path directly.
        let path = entry.str("path").or_else(|| entry.as_str());
        if let Some(p) = path {
            let p = PathBuf::from(p);
            let key = p.to_string_lossy().to_lowercase();
            let owned = entry.get("apps").into_iter().flat_map(|apps| apps.entries()).filter_map(|(id, _)| id.parse::<u32>().ok());
            if let Some((_, ids)) = out.iter_mut().find(|(o, _)| o.to_string_lossy().to_lowercase() == key) {
                ids.extend(owned);
            } else {
                out.push((p, owned.collect()));
            }
        }
    }
    out
}

/// Steam's own playtime (minutes) and last-played time per app for the active account.
/// Steam can write LastPlayed during library initialization even for untouched games.
pub(crate) fn played_date(minutes: u64, last: i64) -> Option<i64> {
    const STEAM_BEGAN: i64 = 1_063_000_000;
    (minutes > 0 && last > STEAM_BEGAN && last <= crate::model::now()).then_some(last)
}

fn user_playtime(root: &Path) -> HashMap<u32, (u64, i64)> {
    let mut out = HashMap::new();
    let Some(config) = local_config_path(root) else { return out };
    let Ok(text) = fs::read_to_string(config) else { return out };
    let parsed = vdf::parse(&text);
    let Some(apps) = parsed.path(&["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"]) else { return out };
    for (key, app) in apps.entries() {
        let Ok(appid) = key.parse::<u32>() else { continue };
        let minutes = app.str("Playtime").and_then(|s| s.parse().ok()).unwrap_or(0);
        let last = app.str("LastPlayed").and_then(|s| s.parse().ok()).unwrap_or(0);
        if minutes > 0 {
            out.insert(appid, (minutes, last));
        }
    }
    out
}

/// The account Steam last signed in with: SteamID64 and persona name.
pub fn current_user() -> Option<(u64, String)> {
    let root = steam_root()?;
    recent_user(&root)
}

fn recent_user(root: &Path) -> Option<(u64, String)> {
    let text = fs::read_to_string(root.join("config").join("loginusers.vdf")).ok()?;
    let parsed = vdf::parse(&text);
    let (id, user) = parsed.get("users")?.entries().iter().max_by_key(|(_, u)| {
        let most_recent = u.str("MostRecent") == Some("1");
        let ts: u64 = u.str("Timestamp").and_then(|s| s.parse().ok()).unwrap_or(0);
        (most_recent, ts)
    })?;
    Some((id.parse().ok()?, user.str("PersonaName").unwrap_or_default().to_string()))
}

fn local_config_path(root: &Path) -> Option<PathBuf> {
    let userdata = root.join("userdata");

    if let Some((id64, _)) = recent_user(root) {
        let p = userdata.join((id64.saturating_sub(STEAMID64_BASE)).to_string()).join("config").join("localconfig.vdf");
        if p.is_file() {
            return Some(p);
        }
    }

    // Fall back to whichever account touched its config last.
    fs::read_dir(&userdata)
        .ok()?
        .flatten()
        .map(|e| e.path().join("config").join("localconfig.vdf"))
        .filter(|p| p.is_file())
        .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
}

#[cfg(windows)]
pub(crate) fn steam_root() -> Option<PathBuf> {
    use super::reg;
    reg::hkcu_str(r"Software\Valve\Steam", "SteamPath")
        .map(|p| PathBuf::from(p.replace('/', "\\")))
        .filter(|p| p.is_dir())
        .or_else(|| reg::hklm_str(r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath").map(PathBuf::from).filter(|p| p.is_dir()))
        .or_else(|| Some(PathBuf::from(r"C:\Program Files (x86)\Steam")).filter(|p| p.is_dir()))
}

#[cfg(not(windows))]
pub(crate) fn steam_root() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    [home.join("Library/Application Support/Steam"), home.join(".steam/steam"), home.join(".local/share/Steam")]
        .into_iter()
        .find(|p| p.join("steamapps").is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(flags: u32) -> Manifest {
        let text = format!("\"AppState\"\n{{\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"BytesToDownload\"\t\t\"608111824\"\n\t\"BytesToStage\"\t\t\"803964902\"\n\t\"BytesStaged\"\t\t\"13699237\"\n}}\n");
        parse_manifest(&text).unwrap()
    }

    #[test]
    fn reads_a_download_from_the_manifest() {
        let m = manifest(1026);
        assert_eq!((m.to_download, m.to_stage, m.staged), (608111824, 803964902, 13699237));
        assert!(m.started() && m.downloading() && !m.installed());
    }

    #[test]
    fn tells_the_states_apart() {
        assert!(manifest(2).downloading() && !manifest(2).started());
        assert!(manifest(4).installed() && !manifest(4).downloading());
        // Being uninstalled, and an update of a game that can already play.
        assert!(!manifest(38).installed() && !manifest(38).downloading());
        assert!(!manifest(1030).downloading());
    }

    #[test]
    fn reads_per_title_download_bytes_when_steam_reports_them() {
        let m = parse_manifest(r#""AppState" { "StateFlags" "1026" "BytesDownloaded" "25" "BytesToDownload" "100" }"#).unwrap();
        assert_eq!(m.downloaded, Some(25));
        assert_eq!(m.transfer_phase(), Some("downloading"));
        assert_eq!(manifest(2).downloaded, None);
    }

    #[test]
    fn separates_required_updates_and_actual_transfer_phases() {
        assert_eq!(manifest(4).transfer_phase(), None);
        assert_eq!(manifest(6).transfer_phase(), None);
        assert_eq!(manifest(2).transfer_phase(), Some("pending"));
        assert_eq!(manifest(38).transfer_phase(), None);
        assert_eq!(manifest(6 | 1024).transfer_phase(), Some("pending"));
        assert_eq!(manifest(6 | 512).transfer_phase(), Some("paused"));
        assert_eq!(manifest(6 | 1_048_576 | 2_097_152).transfer_phase(), Some("downloading"));
        assert_eq!(manifest(6 | 2_097_152).transfer_phase(), Some("installing"));
        assert_eq!(manifest(6 | 2048 | 2_097_152).transfer_phase(), None);
    }

    fn app_manifest(id: u32, flags: u32, title: &str) -> String {
        format!(r#""AppState" {{ "appid" "{id}" "name" "{title}" "StateFlags" "{flags}" }}"#)
    }

    #[test]
    fn steam_update_detection_requires_installed_pending_state() {
        let update = available_update(42, &app_manifest(42, 6, "A game")).unwrap();
        assert_eq!((update.app_id.as_str(), update.title.as_str()), ("42", "A game"));
        assert_eq!(serde_json::to_value(&update).unwrap(), serde_json::json!({"appId": "42", "title": "A game"}));
        let checked = |text: &str| up_to_date_claim(42, text).map(|claim| claim.installed_build);
        assert_eq!(checked(r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "4" "buildid" "19" }"#), Some(19));
        // Steam already knows (6), a beta branch, or no build: left to Steam.
        assert_eq!(checked(r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "6" "buildid" "19" }"#), None);
        assert_eq!(checked(r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "4" "buildid" "19" "UserConfig" { "BetaKey" "beta" } }"#), None);
        assert_eq!(checked(r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "4" "buildid" "19" "UserConfig" { "BetaKey" "" } }"#), Some(19));
        assert_eq!(checked(r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "4" }"#), None);
        // api.steamcmd.net's answer for Sonic Racing: CrossWorlds on 9 Dec (trimmed).
        let body = serde_json::json!({ "status": "success", "data": { "2486820": { "depots": { "branches": { "public": { "buildid": "26725454" } } } } } });
        assert_eq!(public_build_in(&body, 2486820), Some(26725454));
        assert_eq!(public_build_in(&body, 42), None);
        assert_eq!(public_build_in(&serde_json::json!({ "status": "failed" }), 2486820), None);
        let scheduled = r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "6" "ScheduledAutoUpdate" "1800000000" }"#;
        assert_eq!(available_update(42, scheduled).unwrap().scheduled_at, Some(1_800_000_000));
        assert_eq!(available_update(42, &scheduled.replace("1800000000", "0")), Some(update));

        let stale_counters = r#""AppState" { "appid" "42" "name" "A game" "StateFlags" "4" "BytesToDownload" "50000" "BytesDownloaded" "10000" "TargetBuildID" "23" "buildid" "19" }"#;
        assert_eq!(available_update(42, stale_counters), None);
        for flags in [2, 6 | 256, 6 | 512, 6 | 1024, 6 | 1_048_576, 6 | 2_097_152, 6 | 2048, 6 | 32, 6 | 128] {
            assert_eq!(available_update(42, &app_manifest(42, flags, "A game")), None, "flags={flags}");
        }
        assert_eq!(available_update(41, scheduled), None);
        assert_eq!(available_update(42, scheduled.trim_end_matches('}')), None);
        assert_eq!(available_update(42, &app_manifest(42, 6, " ")), None);
    }

    #[test]
    fn steam_update_detection_uses_authoritative_manifests_once() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
        }
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let fixture = Fixture(std::env::temp_dir().join(format!("aster-steam-updates-{}-{nonce}", std::process::id())));
        fs::create_dir(&fixture.0).unwrap();
        let root = fixture.0.join("steam");
        let external = fixture.0.join("other");

        assert!(available_updates_in(&root, None).is_err());
        fs::create_dir_all(root.join("steamapps")).unwrap();
        fs::create_dir_all(external.join("steamapps")).unwrap();
        let root_vdf = root.to_string_lossy().replace('\\', "\\\\");
        let external_vdf = external.to_string_lossy().replace('\\', "\\\\");
        fs::write(root.join("steamapps/libraryfolders.vdf"), format!(r#""libraryfolders" {{
            "0" {{ "path" "{root_vdf}" "apps" {{ "20" "100" "21" "100" }} }}
            "1" {{ "path" "{external_vdf}" "apps" {{ "12" "100" "14" "100" "16" "100" "17" "100" "20" "100" "21" "100" }} }}
        }}"#)).unwrap();
        let write = |folder: &Path, id, flags| fs::write(folder.join(format!("steamapps/appmanifest_{id}.acf")), app_manifest(id, flags, "A game")).unwrap();
        for (id, original, second) in [(11, 6, 6), (12, 6, 4), (13, 6, 4), (14, 4, 6), (16, 6, 6)] {
            write(&root, id, original);
            if id != 16 { write(&external, id, second); }
        }
        write(&root, 17, 6);
        fs::create_dir(root.join("steamapps/appmanifest_15.acf")).unwrap();
        fs::create_dir(external.join("steamapps/appmanifest_16.acf")).unwrap();
        for (folder, id, scheduled) in [
            (&root, 20, 1_800_000_000), (&external, 20, 1_800_000_001),
            (&root, 21, 1_800_000_000), (&external, 21, 1_800_000_000),
        ] {
            let manifest = format!(r#""AppState" {{ "appid" "{id}" "name" "A game" "StateFlags" "6" "ScheduledAutoUpdate" "{scheduled}" }}"#);
            fs::write(folder.join(format!("steamapps/appmanifest_{id}.acf")), manifest).unwrap();
        }
        let found = available_updates_in(&root, None).unwrap();
        let results = found.iter().map(|row| (row.app_id.as_str(), row.scheduled_at)).collect::<Vec<_>>();
        assert_eq!(results, [("11", None), ("14", None), ("20", None), ("21", Some(1_800_000_000))]);
    }
}
