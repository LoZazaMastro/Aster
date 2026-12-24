use crate::emulators::emulation_textures::game_enhancements::retro_cheats;
use crate::emulation_catalog::{Console, CONSOLES};
use crate::emulators::rom_discovery::{self, ProbeCache, RomCandidate};
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

const MAX_ROOTS: usize = 48;
const LIBRARY_LIMIT: usize = 6_000;

struct ActiveScan {
    id: String,
    cancelled: Arc<AtomicBool>,
}

static ACTIVE_SCAN: Mutex<Option<ActiveScan>> = Mutex::new(None);
static PROBES: Mutex<Option<HashMap<PathBuf, ProbeCache>>> = Mutex::new(None);

struct ScanLease(Arc<AtomicBool>);

impl Drop for ScanLease {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
        *ACTIVE_SCAN.lock().unwrap_or_else(|error| error.into_inner()) = None;
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogScan {
    roots: Vec<String>,
    pub(crate) games: Vec<RomCandidate>,
    issues: Vec<ScanIssue>,
    visited: usize,
    reused: usize,
    truncated: bool,
    pub(crate) cancelled: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    emulator_issues: Vec<String>,
}

impl CatalogScan {
    pub(crate) fn partial(&self) -> bool { self.truncated || !self.issues.is_empty() }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanIssue {
    path: String,
    kind: &'static str,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress<'a> {
    scan_id: &'a str,
    sequence: usize,
    phase: &'static str,
    root: &'a str,
    visited: usize,
    found: usize,
    reused: usize,
    batch: &'a [RomCandidate],
    #[serde(skip_serializing_if = "Option::is_none")]
    artwork: Option<ArtworkProgress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    emulator: Option<EmulatorProgress>,
}

#[derive(Clone, Serialize)]
struct ArtworkProgress {
    done: usize,
    total: usize,
}

#[derive(Clone, Serialize)]
struct EmulatorProgress {
    preset: &'static str,
    received: u64,
    total: u64,
    /// How many emulators this search downloads, so Aster can say "an emulator" or "the emulators".
    count: usize,
}

#[tauri::command]
pub(crate) fn emulation_catalog() -> &'static [Console] {
    CONSOLES
}

const CREATE_LIBRARY_FAILED: &str = "Could not create the emulation folder";
const LIBRARY_FOLDERS: &[&str] = &["roms", "bios", "saves", "storage", "tools"];

#[tauri::command]
pub(crate) async fn create_emulation_library(parent: String) -> Result<String, &'static str> {
    if parent.len() > 32768 || parent.chars().any(char::is_control) {
        return Err(CREATE_LIBRARY_FAILED);
    }
    tauri::async_runtime::spawn_blocking(move || {
        create_library(Path::new(&parent)).map(|root| crate::library::real_path(&root.to_string_lossy()))
    }).await.map_err(|_| CREATE_LIBRARY_FAILED)?
}

fn rom_folder_name(console: &Console) -> &'static str {
    if console.id == "ps1" { "psx" } else { console.id }
}

fn library_directory_exists(path: &Path) -> Result<bool, &'static str> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !crate::replaced_media::reparse_point(&metadata) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        _ => Err(CREATE_LIBRARY_FAILED),
    }
}

fn create_library(parent: &Path) -> Result<PathBuf, &'static str> {
    if parent.components().any(|part| matches!(part, Component::ParentDir)) {
        return Err(CREATE_LIBRARY_FAILED);
    }
    let parent = accepted_root(parent).ok_or(CREATE_LIBRARY_FAILED)?;
    let root = parent.join("Emulation");
    let roms = root.join("roms");
    let directories: Vec<PathBuf> = std::iter::once(root.clone())
        .chain(LIBRARY_FOLDERS.iter().map(|name| root.join(name)))
        .chain(CONSOLES.iter().map(|console| roms.join(rom_folder_name(console))))
        .collect();
    // Check existing entries in parent-first order before changing the tree.
    for path in &directories {
        library_directory_exists(path)?;
    }
    for path in &directories {
        if accepted_root(path.parent().ok_or(CREATE_LIBRARY_FAILED)?).is_none() {
            return Err(CREATE_LIBRARY_FAILED);
        }
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists && library_directory_exists(path)? => {}
            Err(_) => return Err(CREATE_LIBRARY_FAILED),
        }
    }
    accepted_root(&root).ok_or(CREATE_LIBRARY_FAILED)
}

#[tauri::command]
pub(crate) async fn emulation_inspect_rom(
    app: AppHandle, path: String, platform: Option<String>,
) -> Result<rom_discovery::RomFileInspection, String> {
    let folders = emulator_folders(&app);
    tauri::async_runtime::spawn_blocking(move || {
        let mut inspection = rom_discovery::inspect_file(&path, platform.as_deref())?;
        inspection.identify(&crate::game_titles::Titles::load(&folders));
        Ok(inspection)
    }).await.map_err(|_| "Could not read the selected ROM".to_owned())?
}

fn emulator_folders(app: &AppHandle) -> Vec<PathBuf> {
    let state = app.state::<crate::store::AppState>();
    let user = state.user.lock().unwrap();
    crate::emulators::emulator_folders(&user.settings)
}

fn valid_scan_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

#[tauri::command]
pub(crate) fn emulation_cancel_scan(scan_id: String) -> bool {
    if !valid_scan_id(&scan_id) {
        return false;
    }
    let active = ACTIVE_SCAN.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(active) = active.as_ref().filter(|active| active.id == scan_id) {
        active.cancelled.store(true, Ordering::Release);
        true
    } else {
        false
    }
}

#[tauri::command]
pub(crate) async fn emulation_scan_catalog(
    app: AppHandle,
    roots: Vec<String>,
    include_default_roots: bool,
    scan_id: String,
    prepare_emulators: Option<bool>,
    platform: Option<String>,
    new_only: Option<bool>,
) -> Result<CatalogScan, String> {
    if !valid_scan_id(&scan_id) || roots.len() > MAX_ROOTS || roots.iter().any(|path| path.len() > 32768 || path.chars().any(char::is_control))
        || platform.as_deref().is_some_and(|id| !CONSOLES.iter().any(|console| console.id == id)) {
        return Err("Invalid emulation scan request".to_owned());
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    {
        let mut active = ACTIVE_SCAN.lock().unwrap_or_else(|error| error.into_inner());
        if active.is_some() {
            return Err("An emulation scan is already running".to_owned());
        }
        *active = Some(ActiveScan { id: scan_id.clone(), cancelled: cancelled.clone() });
    }
    let _lease = ScanLease(cancelled.clone());
    let documents = app.path().document_dir().ok();
    let isolated = crate::isolated_data_dir().is_some();
    let enrich_review = !include_default_roots;
    let include_default_roots = include_default_roots && !isolated;
    let scan_app = app.clone();
    let native_id = scan_id.clone();
    let scan_cancel = cancelled.clone();
    let sequence = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let scan_sequence = sequence.clone();
    let mut scan = tauri::async_runtime::spawn_blocking(move || {
        let mut requested = roots.into_iter().map(|path| (PathBuf::from(path), true)).collect::<Vec<_>>();
        if include_default_roots {
            requested.extend(default_roots(documents.as_deref()).into_iter().map(|path| (path, false)));
        }
        scan_directories(requested, &scan_cancel, |phase, root, visited, found, reused, batch| {
            let _ = scan_app.emit_to("main", "aster:rom-scan-progress", Progress {
                scan_id: &native_id, sequence: scan_sequence.fetch_add(1, Ordering::Relaxed) + 1,
                phase, root, visited, found, reused, batch, artwork: None, emulator: None,
            });
        })
    }).await.map_err(|_| "Could not finish the emulation scan".to_owned())?;
    let (assignments, associations) = {
        let state = app.state::<crate::store::AppState>();
        let user = state.user.lock().unwrap();
        crate::emulators::reviewed_catalog_preferences(&user.settings)
    };
    if let Some(console) = platform.as_deref().and_then(crate::emulation_catalog::console_by_id) {
        let explicit_root = match scan.roots.as_slice() {
            [root] if !include_default_roots => Some(Path::new(root)),
            _ => None,
        };
        scan.games.retain_mut(|game| {
            let key = crate::emulators::emulation_path_key(game.path());
            let assignment = assignments.get(&key).map(String::as_str);
            if let (Some(root), None) = (explicit_root, assignment) {
                game.select_for_folder(console, root);
            }
            game.reviewed_platform(assignment) == Some(console.id)
        });
    }
    if new_only == Some(true) {
        crate::emulators::retain_new_roms(&app, &mut scan.games);
    }
    if !scan.games.is_empty() {
        let folders = emulator_folders(&app);
        scan.games = tauri::async_runtime::spawn_blocking(move || {
            let mut games = scan.games;
            let titles = crate::game_titles::Titles::load(&folders);
            for game in &mut games { game.identify(&titles); }
            games
        }).await.map_err(|_| "Could not finish the emulation scan".to_owned())?;
    }
    if prepare_emulators == Some(true) && enrich_review && !isolated && !cancelled.load(Ordering::Acquire) {
        match crate::emulators::emulators_needed_for_review(&app, &scan.games, platform.as_deref()).await {
            Ok(needed) => {
                let count = needed.iter().filter(|preset| crate::emulator_portable::package(preset).is_some()).count();
                for preset in needed {
                    if cancelled.load(Ordering::Acquire) { break; }
                    let Some(package) = crate::emulator_portable::package(preset) else { continue };
                    let emit = |received, total| {
                        let _ = app.emit_to("main", "aster:rom-scan-progress", Progress {
                            scan_id: &scan_id, sequence: sequence.fetch_add(1, Ordering::Relaxed) + 1,
                            phase: "emulators", root: "", visited: scan.visited, found: scan.games.len(), reused: scan.reused,
                            batch: &[], artwork: None, emulator: Some(EmulatorProgress { preset, received, total, count }),
                        });
                    };
                    emit(0, 0);
                    if let Err(error) = crate::emulator_portable::prepare_download(package, &cancelled, emit).await {
                        crate::log::warn(&format!("emulator {preset}: could not prepare archive: {error}"));
                        scan.emulator_issues.push(preset.to_owned());
                    }
                }
            }
            Err(error) => {
                crate::log::warn(&format!("emulation: could not check the installed emulators: {error}"));
                scan.emulator_issues.push(String::new());
            }
        }
    }
    if enrich_review && !scan.cancelled && !cancelled.load(Ordering::Acquire) && scan.games.iter().any(|game| {
        let key = crate::emulators::emulation_path_key(game.path());
        game.reviewed_platform(assignments.get(&key).map(String::as_str)).is_some()
    }) {
        let _ = app.emit_to("main", "aster:rom-scan-progress", Progress {
            scan_id: &scan_id, sequence: sequence.fetch_add(1, Ordering::Relaxed) + 1,
            phase: "metadata", root: "", visited: scan.visited, found: scan.games.len(), reused: scan.reused, batch: &[], artwork: None, emulator: None,
        });
        let dir = crate::paths::get().cache().join("emulation");
        if let Some(path) = crate::emulation_metadata::catalog_archive(&dir, &cancelled, isolated).await {
            let scan_cancel = cancelled.clone();
            let review_assignments = assignments.clone();
            // What is inside a cartridge says which game it is better than its file's name. One that no list has (a
            // translation, a hack) goes by its name, as does everything else. A Nintendo DS game is large and its
            // code already names it: read whole only when it doesn't.
            let cartridges: Vec<(String, &'static str)> = if isolated { Vec::new() } else {
                scan.games.iter().filter_map(|game| {
                    let key = crate::emulators::emulation_path_key(game.path());
                    let console = game.reviewed_platform(assignments.get(&key).map(String::as_str))?;
                    (retro_cheats::listed(console) && !associations.contains_key(&key) && (console != "nds" || !game.named_by_code()))
                        .then(|| (game.path().to_owned(), console))
                }).collect()
            };
            if !cartridges.is_empty() {
                let asked = cartridges.len();
                let names = retro_cheats::dump_names(cartridges, dir.join("rom-fingerprints.json"), cancelled.clone()).await;
                crate::log::info(&format!("rom fingerprints: {} of {asked} cartridges recognized, the others go by their name", names.len()));
                for game in &mut scan.games {
                    if let Some(name) = names.get(game.path()) { game.recognize(name); }
                }
            }
            scan.games = tauri::async_runtime::spawn_blocking(move || {
                let mut games = scan.games;
                let _ = crate::emulation_metadata::enrich(&path, &mut games, &review_assignments, &associations, &scan_cancel, isolated);
                games
            }).await.map_err(|_| "Could not finish the emulation scan".to_owned())?;
        }
        let artwork_dir = dir.join("artwork");
        if !isolated && !cancelled.load(Ordering::Acquire) && tokio::fs::create_dir_all(&artwork_dir).await.is_ok()
            && app.asset_protocol_scope().allow_directory(&artwork_dir, true).is_ok() {
            let found = scan.games.len();
            let state = app.state::<crate::store::AppState>();
            crate::emulation_review_artwork::download(&artwork_dir, &state, &mut scan.games, &assignments, &cancelled, |done, total| {
                let _ = app.emit_to("main", "aster:rom-scan-progress", Progress {
                    scan_id: &scan_id, sequence: sequence.fetch_add(1, Ordering::Relaxed) + 1,
                    phase: "artwork", root: "", visited: scan.visited, found, reused: scan.reused, batch: &[],
                    artwork: Some(ArtworkProgress { done, total }), emulator: None,
                });
            }).await;
        }
    }
    scan.cancelled |= cancelled.load(Ordering::Acquire);
    let _ = app.emit_to("main", "aster:rom-scan-progress", Progress {
        scan_id: &scan_id, sequence: sequence.fetch_add(1, Ordering::Relaxed) + 1,
        phase: if scan.cancelled { "cancelled" } else { "finished" }, root: "",
        visited: scan.visited, found: scan.games.len(), reused: scan.reused, batch: &[], artwork: None, emulator: None,
    });
    Ok(scan)
}

fn accepted_root(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path.ancestors().filter(|part| !part.as_os_str().is_empty()).any(|part| !rom_discovery::plain_path(part)) {
        return None;
    }
    path.canonicalize().ok().filter(|path| path.is_dir())
}

fn default_roots(documents: Option<&Path>) -> Vec<PathBuf> {
    let mut bases: Vec<_> = documents.into_iter().map(Path::to_owned).collect();
    bases.extend(std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|path| path.is_absolute()));
    #[cfg(windows)]
    for letter in b'A'..=b'Z' {
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        let drive = format!("{}:\\", char::from(letter));
        let wide: Vec<_> = drive.encode_utf16().chain([0]).collect();
        // Fixed disks, and removable ones (a microSD, a USB drive) from C: on: A: and B: are floppy letters.
        let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
        if kind == 3 || (kind == 2 && letter >= b'C') {
            bases.push(PathBuf::from(drive));
        }
    }
    let paths = ["ROMs", "Emulation/ROMs", "Games/ROMs", "RetroBat/ROMs", "EmuDeck/Emulation/ROMs", "RetroDECK/ROMs",
        "ES-DE/ROMs", "Batocera/roms", "batocera/share/roms"];
    bases.iter().flat_map(|base| paths.iter().map(|name| base.join(name))).collect()
}

fn preferred_roots(mut roots: Vec<(PathBuf, bool)>) -> (Vec<(PathBuf, bool)>, bool) {
    // Limit automatic discovery independently of the folders the user picked.
    roots.sort_by_key(|(root, manual)| (!*manual, root.components().count()));
    let mut unique: Vec<(PathBuf, bool)> = Vec::new();
    let mut automatic = 0;
    let mut limited = false;
    for (root, manual) in roots {
        if unique.iter().any(|(parent, chosen)| root.starts_with(parent) || !manual && *chosen && parent.starts_with(&root)) {
            continue;
        }
        if !manual {
            if automatic == MAX_ROOTS {
                limited = true;
                break;
            }
            automatic += 1;
        }
        unique.push((root, manual));
    }
    (unique, limited)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_root_keeps_priority_over_overlapping_discovery() {
        let auto = PathBuf::from("discovered");
        let explicit = auto.join("mine");
        let sibling = PathBuf::from("elsewhere");
        let (roots, truncated) = preferred_roots(vec![
            (auto, false), (explicit.join("deeper"), true), (explicit.clone(), true),
            (explicit.clone(), false), (sibling.clone(), false),
        ]);
        assert_eq!(roots, [(explicit, true), (sibling, false)]);
        assert!(!truncated);
    }
}

fn scan_directories(
    requested: Vec<(PathBuf, bool)>,
    cancelled: &AtomicBool,
    mut report: impl FnMut(&'static str, &str, usize, usize, usize, &[RomCandidate]),
) -> CatalogScan {
    let mut roots = Vec::new();
    let mut issues = Vec::new();
    let mut truncated = false;
    let mut visited = 0;
    let mut reused = 0;
    let mut games = Vec::new();
    for (path, user_selected) in requested {
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        if rom_discovery::network_rom_path(&path) {
            if user_selected { issues.push(ScanIssue { path: path.to_string_lossy().into_owned(), kind: "network" }); }
            continue;
        }
        let Some(root) = accepted_root(&path) else {
            if user_selected {
                issues.push(ScanIssue { path: path.to_string_lossy().into_owned(), kind: "unavailable" });
            }
            continue;
        };
        if rom_discovery::network_rom_path(&root) {
            if user_selected { issues.push(ScanIssue { path: path.to_string_lossy().into_owned(), kind: "network" }); }
            continue;
        }
        for root in rom_discovery::rom_search_roots(&root) {
            roots.push((root, user_selected));
        }
    }
    let (unique, automatic_roots_limited) = preferred_roots(roots);
    truncated |= automatic_roots_limited;

    let last = PROBES.lock().unwrap_or_else(|error| error.into_inner()).take().unwrap_or_default();
    let mut next = HashMap::new();
    let mut roots = Vec::new();
    let mut automatic_results = 0;
    for (root, manual) in unique {
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        let capacity = (!manual).then(|| LIBRARY_LIMIT.saturating_sub(automatic_results));
        if capacity == Some(0) {
            truncated = true;
            break;
        }
        let shown = crate::library::real_path(&root.to_string_lossy());
        let old = last.get(&root);
        report("scanning", &shown, visited, games.len(), reused, &[]);
        let result = rom_discovery::scan_catalog_root(&root, old, capacity, cancelled, &mut |counts, batch| {
            report("scanning", &shown, visited + counts.visited, games.len() + counts.found, reused + counts.reused, batch);
        });
        if !result.truncated && !cancelled.load(Ordering::Acquire) {
            next.insert(root, result.cache);
        }
        roots.push(shown);
        if result.unreadable {
            issues.push(ScanIssue { path: roots.last().cloned().unwrap_or_default(), kind: "partiallyUnreadable" });
        }
        visited += result.visited;
        reused += result.reused;
        truncated |= result.truncated;
        if !manual { automatic_results += result.games.len(); }
        games.extend(result.games);
    }
    let cancelled = cancelled.load(Ordering::Acquire);
    *PROBES.lock().unwrap_or_else(|error| error.into_inner()) = Some(if cancelled { last } else { next });
    CatalogScan { roots, games, issues, visited, reused, truncated, cancelled, emulator_issues: Vec::new() }
}
