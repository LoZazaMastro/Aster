mod epic;
pub mod steam;
#[cfg(windows)]
mod windows_stores;
#[cfg(windows)]
mod amazon_itch;
#[cfg(windows)]
pub(crate) use amazon_itch::sqlite;
#[cfg(windows)]
pub(crate) use amazon_itch::{cave_state, CaveState};
#[cfg(windows)]
mod ea_battlenet;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::model::{Art, Game, Launch};
use crate::store::{CustomGame, ResolvedArt, Settings, UserData};

pub use steam::cdn_art as steam_cdn_art;
pub use steam::current_user as steam_user;

#[derive(Default)]
pub struct Scan {
    pub games: Vec<Game>,
    /// Folders holding local art, to be opened to the asset protocol.
    pub asset_dirs: Vec<PathBuf>,
}

#[cfg(windows)]
pub(crate) use windows_stores::{galaxy_client, gog_removal, installed_uwp_game};
#[cfg(windows)]
pub(crate) use ea_battlenet::{battle_client, battle_removal, scan_ea};
#[cfg(windows)]
pub(crate) struct Removal {
    pub command: std::process::Command, pub marker: PathBuf,
    pub registry: winreg::RegKey, pub key: String,
}

pub(crate) enum ExternalInstall { Unknown, Incomplete, Complete }

pub(crate) fn external_install_state(source: &str, id: &str) -> ExternalInstall {
    match source {
        #[cfg(windows)]
        "itch" if cave_state(id) == Some(CaveState::Playable) => ExternalInstall::Complete,
        #[cfg(windows)]
        "battlenet" if ea_battlenet::scan_battlenet().games.iter().any(|g|g.source_id == id) => ExternalInstall::Complete,
        #[cfg(windows)]
        "amazon" if amazon_itch::scan_amazon().games.iter().any(|g| g.source_id == id) => ExternalInstall::Complete,
        #[cfg(windows)]
        "ea" => ea_battlenet::ea_install_state(id),
        #[cfg(windows)]
        "ubisoft" => windows_stores::ubisoft_install_state(id),
        "epic" => epic::install_state(id),
        #[cfg(windows)]
        "gog" if windows_stores::gog_installed(id) => ExternalInstall::Complete,
        _ => ExternalInstall::Unknown,
    }
}

impl Scan {
    fn absorb(&mut self, other: Scan) {
        self.games.extend(other.games);
        self.asset_dirs.extend(other.asset_dirs);
    }
}

/// Scans every enabled store in parallel. Xbox goes through PowerShell and takes the longest.
pub fn scan_all(settings: &Settings, custom: &[CustomGame]) -> Scan {
    let s = &settings.sources;
    let mut out = Scan::default();
    std::thread::scope(|scope| {
        let mut jobs: Vec<(&str, std::thread::ScopedJoinHandle<Scan>)> = Vec::new();
        let timed = |name: &'static str, f: fn() -> Scan| {
            move || {
                let t = std::time::Instant::now();
                let scan = f();
                crate::log::info(&format!("scan {name}: {} games in {} ms", scan.games.len(), t.elapsed().as_millis()));
                scan
            }
        };
        if s.steam {
            jobs.push(("steam", scope.spawn(timed("steam", steam::scan))));
        }
        if s.epic {
            jobs.push(("epic", scope.spawn(timed("epic", epic::scan))));
        }
        #[cfg(windows)]
        {
            if s.gog {
                jobs.push(("gog", scope.spawn(timed("gog", windows_stores::scan_gog))));
            }
            if s.xbox {
                jobs.push(("xbox", scope.spawn(timed("xbox", windows_stores::scan_xbox))));
            }
            if s.ubisoft {
                jobs.push(("ubisoft", scope.spawn(timed("ubisoft", windows_stores::scan_ubisoft))));
            }
            for (enabled, name, scan) in [
                (s.amazon, "amazon", amazon_itch::scan_amazon as fn() -> Scan),
                (s.ea, "ea", ea_battlenet::scan_ea),
                (s.battlenet, "battlenet", ea_battlenet::scan_battlenet),
                (s.itch, "itch", amazon_itch::scan_itch),
            ] {
                if enabled { jobs.push((name, scope.spawn(timed(name, scan)))); }
            }
        }
        for (name, job) in jobs {
            match job.join() {
                Ok(scan) => out.absorb(scan),
                Err(_) => crate::log::warn(&format!("scan {name} panicked")),
            }
        }
    });
    // A shortcut whose program couldn't be read when it was added, like one named with a ’, is
    // read again, so its game can be followed while it runs.
    out.games.extend(custom.iter().map(|c| match &c.target {
        None if c.path.to_lowercase().ends_with(".lnk") => custom_game(&CustomGame { target: crate::pick::shortcut_target(&c.path), ..c.clone() }),
        _ => custom_game(c),
    }));
    for g in &mut out.games {
        resolve_paths(g);
    }
    out.asset_dirs = out.asset_dirs.iter().map(|d| PathBuf::from(real_path(&d.to_string_lossy()))).collect();

    out.games.sort_by_cached_key(|g| sort_key(&g.name));
    let mut seen = std::collections::HashSet::new();
    out.games.retain(|g| seen.insert(g.id.clone()));
    out
}

pub fn custom_game(c: &CustomGame) -> Game {
    let path = Path::new(&c.path);
    let parent = path.parent().map(|p| p.to_string_lossy().to_string());
    let is_exe = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    let launch = if is_exe {
        Launch::Exe { path: c.path.clone(), args: c.args.clone(), cwd: parent.clone() }
    } else {
        // Shortcuts, .url files, batch files: let the shell decide.
        Launch::Uri { uri: c.path.clone() }
    };
    let mut game = Game::new("custom", c.id.clone(), c.name.clone(), launch);
    let exe = if is_exe { Some(c.path.as_str()) } else { c.target.as_deref() };
    if let Some(exe) = exe.filter(|_| c.rom_path.is_none()) {
        game.install_dir = Path::new(exe).parent().map(|p| p.to_string_lossy().to_string());
        game.exe_names.extend(crate::model::exe_name(exe));
    }
    if let Some(path) = &c.rom_path {
        game.emulated_title_path = Some(path.clone());
        let rom = std::fs::metadata(path).ok().filter(|entry| entry.is_file());
        let executable = Path::new(&c.path);
        game.installed = if rom.is_some() { executable.is_file() }
            else { crate::vita3k_launch::stored_game_installed(executable, &c.args) };
        game.size_bytes = rom.map(|entry| entry.len());
        if crate::rpcs3_trophies::is_rpcs3(&game) { game.tags.push("rpcs3".into()); }
    }
    game.emulator_achievements = crate::emulator_achievements::Provider::for_game(&game);
    game
}

/// Resolves junctions and symlinks to the path Windows reports for running processes.
/// Xbox installs live in `C:\XboxGames\…` behind a junction under `WindowsApps`.
pub fn real_path(p: &str) -> String {
    let Ok(c) = std::fs::canonicalize(p) else { return p.to_string() };
    let s = c.to_string_lossy().to_string();
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        s.strip_prefix(r"\\?\").map(String::from).unwrap_or(s)
    }
}

fn resolve_paths(g: &mut Game) {
    g.install_dir = g.install_dir.as_deref().map(real_path);
    for list in [&mut g.art.cover, &mut g.art.hero, &mut g.art.logo, &mut g.art.icon] {
        for src in list.iter_mut().filter(|s| !s.starts_with("http")) {
            *src = real_path(src);
        }
    }
}

/// Bytes in the files under `dir`, or None when it's unreadable or far too big a tree to be
/// one game. Links and junctions aren't followed.
pub fn dir_size(dir: &Path) -> Option<u64> {
    const MAX_ENTRIES: usize = 400_000;
    let mut total = 0;
    let mut entries = 0;
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(list) = std::fs::read_dir(&d) else {
            if d == dir {
                return None;
            }
            continue;
        };
        for entry in list.flatten() {
            entries += 1;
            if entries > MAX_ENTRIES {
                return None;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                todo.push(entry.path());
            } else if meta.is_file() {
                total += meta.len();
            }
        }
    }
    Some(total)
}

/// The folder a custom game's files live in. Its exe often sits a few levels down, as in
/// Unreal's `<Game>\<Project>\Binaries\Win64`. None for drive roots and system folders.
pub fn game_root(exe_dir: &str) -> Option<PathBuf> {
    const BIN: &[&str] = &["win64", "win32", "x64", "x86", "bin", "binaries"];
    const SYSTEM: &[&str] = &["windows", "program files", "program files (x86)", "programdata", "users"];
    let mut dir = PathBuf::from(exe_dir);
    while dir.file_name().is_some_and(|n| BIN.contains(&n.to_string_lossy().to_lowercase().as_str())) {
        dir.pop();
    }
    if dir.parent().is_some_and(|up| up.join("Engine").is_dir()) {
        dir.pop();
    }
    let top_level = dir.components().count() <= 3;
    let system = dir.file_name().is_some_and(|n| SYSTEM.contains(&n.to_string_lossy().to_lowercase().as_str()));
    (!(top_level && system) && dir.components().count() >= 3).then_some(dir)
}

pub fn sort_key(name: &str) -> String {
    let lower = name.to_lowercase();
    lower.strip_prefix("the ").map(String::from).unwrap_or(lower)
}

/// Layers the user's own data and online art over a raw scan.
pub fn apply_meta(games: &mut [Game], user: &UserData, art: &HashMap<String, ResolvedArt>) {
    let roms = user.custom.iter().filter(|entry| entry.rom_path.is_some())
        .map(|entry| (entry.id.as_str(), entry)).collect::<HashMap<_, _>>();
    for g in games.iter_mut() {
        let rom = (g.source == "custom").then(|| roms.get(g.source_id.as_str())).flatten().copied();
        let meta = user.meta.get(&g.id);
        if let Some(rom) = rom {
            g.emulated_title_path = rom.rom_path.clone();
            g.emulation_platform = crate::emulators::game_emulation_platform(rom, &user.settings).map(str::to_owned);
            let catalog = meta.and_then(|meta| meta.emulation_catalog.as_ref())
                .filter(|entry| g.emulation_platform.as_deref() == Some(entry.console.as_str()));
            if let Some(catalog) = catalog {
                g.catalog_title = Some(catalog.title.clone());
                g.emulation_association_id = Some(catalog.id);
                g.name = catalog.title.clone();
                g.release_date = catalog.year.map(|year| year.to_string());
            }
        }
        if g.source == "steam" {
            // Older cache entries can contain LastPlayed values with no Steam session evidence.
            g.last_played = g.last_played.and_then(|last| steam::played_date(g.playtime_minutes, last));
        }
        if let Some(m) = user.meta.get(&g.id) {
            g.favorite = m.favorite;
            g.hidden = m.hidden;
            g.added_at = m.added_at;
            g.installed_at = m.installed_at;
            // Steam counts its own sessions, ours included; elsewhere only Aster keeps time.
            g.playtime_minutes = g.playtime_minutes.max(m.tracked_minutes);
            g.last_played = g.last_played.max(m.last_played);
        }
        let association = meta.filter(|_| rom.is_none()).and_then(|m| m.association.as_ref());
        if let Some(entry) = association.filter(|_| crate::local_metadata::is_local(&g.id)) {
            g.catalog_identity = Some(crate::local_metadata::association_key(entry));
            g.catalog_title = Some(entry.title.clone());
            g.catalog_edition_id = None;
            g.steam_app_id = None;
            g.art = Art::default();
            g.genres.clear();
            g.release_date = None;
        }
        if let Some(appid) = association.and_then(crate::store::GameAssociation::steam_id) {
            g.catalog_edition_id = Some(appid);
            g.art = steam_cdn_art(appid);
            g.genres.clear();
        } else if let Some(resolved) = art.get(&g.id).filter(|entry| g.catalog_identity.is_none() && (rom.is_none() || entry.emulation_checked
            // Art prepared at import whose mark a later lookup wiped (all 614 of Andrea's games): still his choice.
            || crate::emulation_review_artwork::has_prepared_background(&entry.art)
            || crate::emulation_review_artwork::has_original_cover(&entry.art))) {
            g.art = g.art.behind(&resolved.art);
            g.steam_app_id = g.steam_app_id.or(resolved.steam_app_id);
        }
        if let Some(console) = g.emulation_platform.as_deref().filter(|_| rom.is_some()) {
            let title = g.catalog_title.as_deref().unwrap_or(&g.name);
            crate::emulation_review_artwork::restrict_automatic_covers(&mut g.art,
                &crate::emulation_review_artwork::prepared_directory(), console, title, &g.name);
        }
        let picked = user.meta.get(&g.id).map(|m| &m.art).filter(|a| !a.is_empty());
        g.custom_cover = picked.is_some_and(|art| !art.cover.is_empty());
        if let Some(picked) = picked {
            g.art = g.art.behind(picked);
        }
        let title = meta.and_then(|meta| if rom.is_some() { meta.display_name.as_deref() } else { meta.displayed_title() });
        let title = title.or_else(|| rom.and_then(|rom| crate::emulators::reviewed_emulation_name(&user.settings, rom.rom_path.as_deref()?)));
        if let Some(name) = title {
            g.name = name.to_owned();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_local_association_discards_automatic_art_and_keeps_user_picks() {
        let mut game = Game::new("custom", "fixture", "Previous match", Launch::Uri { uri: String::new() });
        game.steam_app_id = Some(42);
        game.art.hero.push("old.png".into());
        let mut user = UserData::default();
        let meta = user.meta.entry(game.id.clone()).or_default();
        meta.association = Some(crate::store::GameAssociation {
            source: crate::store::AssociationSource::Igdb, id: 0, key: Some("100".into()), title: "Corrected title".into(), year: None,
        });
        meta.art.cover.push("explicit-cover.png".into());
        let mut automatic = ResolvedArt::default();
        automatic.steam_app_id = Some(42);
        automatic.art.hero.push("lookup-result.png".into());
        let automatic = HashMap::from([(game.id.clone(), automatic)]);
        apply_meta(std::slice::from_mut(&mut game), &user, &automatic);
        assert_eq!(game.catalog_title(), "Corrected title");
        assert_eq!(game.steam_app_id, None);
        assert!(game.art.hero.is_empty());
        assert_eq!(game.art.cover, ["explicit-cover.png"]);
    }

    #[test]
    fn finds_game_roots() {
        let dir = std::env::temp_dir().join("aster-root-test");
        std::fs::create_dir_all(dir.join("Engine")).unwrap();
        std::fs::create_dir_all(dir.join("Proj/Binaries/Win64")).unwrap();
        let exe_dir = dir.join("Proj/Binaries/Win64");
        assert_eq!(game_root(&exe_dir.to_string_lossy()), Some(dir.clone()));
        assert_eq!(dir_size(&dir), Some(0));
        std::fs::write(dir.join("Proj/data.pak"), [0u8; 10]).unwrap();
        assert_eq!(dir_size(&dir), Some(10));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(game_root("/"), None);
    }
}

#[cfg(windows)]
pub mod reg {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    pub fn hklm(path: &str) -> Option<RegKey> {
        RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(path).ok()
    }

    pub fn hklm_str(path: &str, name: &str) -> Option<String> {
        hklm(path)?.get_value(name).ok()
    }

    pub fn hkcu_str(path: &str, name: &str) -> Option<String> {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(path).ok()?.get_value(name).ok()
    }
}
