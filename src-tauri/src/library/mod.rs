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
pub(crate) mod watch;
pub(crate) mod moving;
pub(crate) use epic::{installed_versions as epic_installed_versions, launcher_busy as epic_launcher_busy,
    launcher_installed_list as epic_installed_list, launcher_record as epic_launcher_record};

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
    /// Stores whose whole read failed (their data could not be opened at all, or the reader
    /// panicked). Their games stay as last known until a good read (GameFinder's rule).
    pub(crate) unreadable: Vec<&'static str>,
    /// Stores where some records could not be read. The games read are used; an installed game
    /// missing from them keeps its last known entry while its folder is still there.
    pub(crate) partial: Vec<&'static str>,
}

impl Scan {
    /// One record of `store` could not be read: skipped, logged with a code, the rest goes on.
    pub(crate) fn skip_record(&mut self, store: &'static str, what: &str) {
        if !self.partial.contains(&store) { self.partial.push(store); }
        crate::failure::warn(crate::failure::Code::LibraryRecordSkipped, &format!("{store}: record skipped, {what}"));
    }

    /// `store` could not be read at all: its games stay as they were.
    pub(crate) fn store_unreadable(&mut self, store: &'static str, what: &str) {
        if !self.unreadable.contains(&store) { self.unreadable.push(store); }
        crate::failure::warn(crate::failure::Code::LibraryStoreUnreadable, &format!("{store}: not read, last known games kept: {what}"));
    }
}

/// Whether an I/O error means the data is there but could not be read, as opposed to a store
/// that is simply not installed.
pub(crate) fn read_failed(error: &std::io::Error) -> bool {
    error.kind() != std::io::ErrorKind::NotFound
}

/// Puts back the last known games of stores that a scan could not read, in full (`unreadable`)
/// or in part (`partial`, only installed games missing from the fresh read). A game whose folder
/// is gone is not put back: it was really removed. Apps and hand-added games are never touched.
pub(crate) fn keep_last_known(last: &[Game], fresh: &mut Vec<Game>, unreadable: &[&str], partial: &[&str]) -> usize {
    let store_game = |game: &Game| !game.is_app() && !game.id.starts_with("app:") && !game.id.starts_with("custom:");
    fresh.retain(|game| !(unreadable.contains(&game.source.as_str()) && store_game(game)));
    let present: std::collections::HashSet<String> = fresh.iter().map(|game| game.id.clone()).collect();
    let folder_there = |game: &Game| game.install_dir.as_deref().is_none_or(|dir| Path::new(dir).is_dir());
    let kept: Vec<Game> = last.iter().filter(|game| store_game(game) && !present.contains(&game.id) && (
        unreadable.contains(&game.source.as_str())
        || (partial.contains(&game.source.as_str()) && game.installed && folder_there(game))
    )).cloned().collect();
    let count = kept.len();
    fresh.extend(kept);
    count
}

#[cfg(windows)]
pub(crate) use windows_stores::{galaxy_client, gog_install_path, gog_removal, installed_uwp_game};
#[cfg(windows)]
pub(crate) use ea_battlenet::{battle_client, battle_removal, ea_uninstaller, scan_ea};
#[cfg(windows)]
pub(crate) struct Removal {
    pub exe: PathBuf, pub arguments: String, pub marker: PathBuf,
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
        self.unreadable.extend(other.unreadable);
        self.partial.extend(other.partial);
    }
}

/// Scans every enabled store in parallel.
pub fn scan_all(settings: &Settings, custom: &[CustomGame], steam_profile: Option<u64>) -> Scan {
    let mut out = scan_stores(settings, steam_profile, &|_| true);
    // A shortcut whose program couldn't be read when it was added, like one named with a ’, is
    // read again, so its game can be followed while it runs.
    out.games.extend(custom.iter().map(|c| match &c.target {
        None if c.path.to_lowercase().ends_with(".lnk") => custom_game(&CustomGame { target: crate::pick::shortcut_target(&c.path), ..c.clone() }),
        _ => custom_game(c),
    }));
    finish(&mut out);
    out
}

/// Only the named stores (still only if enabled), for a refresh after one store's files changed.
pub(crate) fn scan_only(settings: &Settings, stores: &[&str], steam_profile: Option<u64>) -> Scan {
    let mut out = scan_stores(settings, steam_profile, &|name| stores.contains(&name));
    finish(&mut out);
    out
}

fn finish(out: &mut Scan) {
    for g in &mut out.games {
        resolve_paths(g);
    }
    out.asset_dirs = out.asset_dirs.iter().map(|d| PathBuf::from(real_path(&d.to_string_lossy()))).collect();

    out.games.sort_by_cached_key(|g| sort_key(&g.name));
    let mut seen = std::collections::HashSet::new();
    out.games.retain(|g| seen.insert(g.id.clone()));
}

fn scan_stores(settings: &Settings, steam_profile: Option<u64>, wanted: &(dyn Fn(&str) -> bool + Sync)) -> Scan {
    let s = &settings.sources;
    let mut out = Scan::default();
    std::thread::scope(|scope| {
        let mut jobs: Vec<(&'static str, std::thread::ScopedJoinHandle<Scan>)> = Vec::new();
        fn timed(name: &'static str, f: impl FnOnce() -> Scan) -> impl FnOnce() -> Scan {
            move || {
                let t = std::time::Instant::now();
                let scan = f();
                crate::log::info(&format!("scan {name}: {} games in {} ms", scan.games.len(), t.elapsed().as_millis()));
                scan
            }
        }
        if s.steam && wanted("steam") {
            jobs.push(("steam", scope.spawn(timed("steam", move || steam::scan(steam_profile)))));
        }
        if s.epic && wanted("epic") {
            jobs.push(("epic", scope.spawn(timed("epic", epic::scan))));
        }
        #[cfg(windows)]
        {
            if s.gog && wanted("gog") {
                jobs.push(("gog", scope.spawn(timed("gog", windows_stores::scan_gog))));
            }
            if s.xbox && wanted("xbox") {
                jobs.push(("xbox", scope.spawn(timed("xbox", windows_stores::scan_xbox))));
            }
            if s.ubisoft && wanted("ubisoft") {
                jobs.push(("ubisoft", scope.spawn(timed("ubisoft", windows_stores::scan_ubisoft))));
            }
            for (enabled, name, scan) in [
                (s.amazon, "amazon", amazon_itch::scan_amazon as fn() -> Scan),
                (s.ea, "ea", ea_battlenet::scan_ea),
                (s.battlenet, "battlenet", ea_battlenet::scan_battlenet),
                (s.itch, "itch", amazon_itch::scan_itch),
            ] {
                if enabled && wanted(name) { jobs.push((name, scope.spawn(timed(name, scan)))); }
            }
        }
        for (name, job) in jobs {
            match job.join() {
                Ok(scan) => out.absorb(scan),
                Err(_) => {
                    let mut failed = Scan::default();
                    failed.store_unreadable(name, "the reader panicked");
                    out.absorb(failed);
                }
            }
        }
    });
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

/// The order the Library shows by name, once a «Sort as» or a new name is set: ™ ® © don't count and
/// numbers go in natural order («… 2» right after «…», «Game 10» after «Game 9»), as gameOrder.ts does.
pub fn title_sort_key(name: &str) -> String {
    let plain = name.chars()
        .map(|c| if c == '_' { ' ' } else { c })
        .filter(|c| !matches!(c, '™' | '®' | '©' | '\u{24C7}' | '\u{24E1}' | '\u{2117}'))
        .collect::<String>();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let mut key = String::with_capacity(plain.len() + 8);
    let mut digits = String::new();
    let flush = |digits: &mut String, key: &mut String| {
        if digits.is_empty() { return; }
        let trimmed = digits.trim_start_matches('0');
        let number = if trimmed.is_empty() { "0" } else { trimmed };
        // Zero-padded so a longer number always sorts after a shorter one.
        key.push_str(&format!("{:0>20}", number));
        digits.clear();
    };
    for c in plain.chars() {
        if c.is_ascii_digit() { digits.push(c); continue; }
        flush(&mut digits, &mut key);
        key.push(c);
    }
    flush(&mut digits, &mut key);
    key
}

#[cfg(test)]
mod title_sort_tests {
    use super::title_sort_key;

    #[test]
    fn sort_names_ignore_symbols_and_follow_numbers() {
        let lotr = title_sort_key("LEGO® The Lord of the Rings™");
        let lotr2 = title_sort_key("LEGO® The Lord of the Rings™ 2");
        assert!(lotr < lotr2);
        assert_eq!(title_sort_key("LEGO The Lord of the Rings 2"), lotr2);
        assert!(title_sort_key("Game 9") < title_sort_key("Game 10"));
        assert!(lotr2 < title_sort_key("LEGO® The Lord of the Rings™: Extended"));
    }
}

/// Layers the user's own data and online art over a raw scan.
pub fn apply_meta(games: &mut [Game], user: &UserData, art: &HashMap<String, ResolvedArt>) {
    let roms = user.custom.iter().filter(|entry| entry.rom_path.is_some())
        .map(|entry| (entry.id.as_str(), entry)).collect::<HashMap<_, _>>();
    for g in games.iter_mut() {
        let rom = (g.source == "custom").then(|| roms.get(g.source_id.as_str())).flatten().copied();
        let meta = user.meta.get(&g.id);
        g.emulation_profile_id = rom.and_then(|entry| entry.emulator_profile.clone());
        if let Some(rom) = rom {
            g.emulated_title_path = rom.rom_path.clone();
            g.emulation_platform = crate::emulators::game_emulation_platform(rom, &user.settings).map(str::to_owned);
            let catalog = meta.and_then(|meta| meta.emulation_catalog.as_ref())
                .filter(|entry| crate::emulators::catalog_record_applies(&user.settings, rom, g.emulation_platform.as_deref(), entry));
            if let Some(catalog) = catalog {
                g.catalog_title = Some(catalog.title.clone());
                g.emulation_association_id = Some(catalog.id);
                g.emulation_association_platform = (g.emulation_platform.as_deref() != Some(catalog.console.as_str()))
                    .then(|| catalog.console.clone());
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
            g.sort_as = m.sort_as.clone();
            g.user_tag = m.user_tag.clone();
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
    fn emulator_caption_uses_only_an_explicit_profile_of_the_current_rom() {
        let mut game = Game::new("custom", "emu-1", "Game", Launch::Uri { uri: String::new() });
        let mut user = UserData::default();
        user.custom.push(CustomGame {
            id: "emu-1".into(), name: "Game".into(), path: "retroarch.exe".into(),
            rom_path: Some("example.n64".into()), emulator_profile: Some("n64".into()),
            args: Vec::new(), target: None,
        });
        for (profile, expected) in [(Some("n64"), Some("n64")), (Some("other"), Some("other")), (None, None)] {
            user.custom[0].emulator_profile = profile.map(str::to_owned);
            apply_meta(std::slice::from_mut(&mut game), &user, &HashMap::new());
            assert_eq!(game.emulation_profile_id.as_deref(), expected);
        }
        user.custom[0].rom_path = None;
        user.custom[0].emulator_profile = Some("n64".into());
        apply_meta(std::slice::from_mut(&mut game), &user, &HashMap::new());
        assert_eq!(game.emulation_profile_id, None);
    }

    #[test]
    fn a_600x900_grid_stays_ahead_of_the_gog_portrait() {
        let grid = "https://cdn2.steamgriddb.com/grid/fixture.png";
        let original = format!("https://images.gog-statics.com/{}.jpg", "b".repeat(32));
        let vertical = original.replace(".jpg", "_glx_vertical_cover.jpg");
        for (source, picked) in [("gog", false), ("gog", true), ("steam", false)] {
            let mut game = Game::new(source, "12345", "Fixture", Launch::Uri { uri: String::new() });
            let mut user = UserData::default();
            let art = &mut user.meta.entry(game.id.clone()).or_default().art;
            art.hero.push("chosen-background.png".into());
            if picked { art.cover.push(grid.to_string()); }
            let mut resolved = ResolvedArt::default();
            resolved.art.cover = vec![grid.to_string(), vertical.clone(), original.clone()];
            let automatic = HashMap::from([(game.id.clone(), resolved)]);
            apply_meta(std::slice::from_mut(&mut game), &user, &automatic);
            // A 600×900 grid stays ahead of GOG's smaller portrait (Andrea, 21 Dec).
            assert_eq!(game.art.cover[0], grid);
            assert_eq!(game.art.hero[0], "chosen-background.png");
            assert_eq!(game.custom_cover, picked);
        }
    }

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
    fn a_store_that_could_not_be_read_keeps_its_last_known_games() {
        let dir = std::env::temp_dir().join(format!("aster-last-known-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let game = |source: &str, id: &str, folder: Option<&Path>| {
            let mut game = Game::new(source, id, id, Launch::Uri { uri: String::new() });
            game.installed = true;
            game.install_dir = folder.map(|f| f.to_string_lossy().into_owned());
            game
        };
        let gone = dir.join("removed-for-real");
        let last = vec![game("epic", "a", Some(&dir)), game("epic", "b", Some(&dir)), game("epic", "c", Some(&gone)),
            game("gog", "g", Some(&dir)), game("steam", "s", Some(&dir))];
        // GOG could not be read at all; Epic lost one record; Steam was read fine without "s".
        let mut fresh = vec![game("epic", "a", Some(&dir)), game("steam", "t", Some(&dir))];
        let kept = keep_last_known(&last, &mut fresh, &["gog"], &["epic"]);
        let mut ids: Vec<_> = fresh.iter().map(|g| g.id.as_str()).collect();
        ids.sort();
        // "b" stays (its folder is there), "c" is gone with its folder, "g" stays, "s" was really removed.
        assert_eq!(ids, ["epic:a", "epic:b", "gog:g", "steam:t"]);
        assert_eq!(kept, 2);
        // An unreadable store replaces whatever it returned with what it had.
        let mut fresh = vec![game("gog", "half", Some(&dir))];
        keep_last_known(&last, &mut fresh, &["gog"], &[]);
        assert_eq!(fresh.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(), ["gog:g"]);
        std::fs::remove_dir_all(&dir).ok();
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
