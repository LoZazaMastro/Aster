mod accounts;
mod migrate;
pub(crate) mod paths;
mod launch_feedback;
mod native_cursor;
mod login_window;
mod artwork_account;
mod spotify_web;
mod ign_metadata;
mod playstation_metadata;
mod metadata_sources;
mod local_metadata;
mod youtube_check;
mod windows_update;
mod aster_update;
mod site_viewer;
mod news_article;
mod guide;
mod home_timing;
mod motion;
#[cfg(windows)]
mod dualsense_xbox;
mod dualsense_support;
#[cfg(windows)]
mod xbox360_pad;
mod controller_drivers;
mod devices;
mod network;
mod device_sounds;
mod pad_battery;
mod pad_haptics;
mod music_exclusive;
#[cfg(windows)]
mod game_dialog;
#[cfg(windows)]
mod pad_front;
#[cfg(windows)]
mod panel_hold;
#[cfg(windows)]
mod gog_dialog;
#[cfg(windows)]
mod install_trust;
#[cfg(windows)]
mod setup_pad;
#[cfg(windows)]
pub use setup_pad::{register_setup_pad_task, run_setup_pad, run_setup_pad_task};
#[cfg(windows)]
pub use lossless_scaling::run_lossless_host;
#[cfg(windows)]
mod gog_move;
/// The elevated task's other requests: GOG's keys for a game that moved (gog_move.rs), and Ubisoft
/// Connect's records of a game Aster installed (ubisoft_installs.rs).
#[cfg(windows)]
pub fn run_gog_move_request() -> bool {
    // Where ordinary programs can change aster.exe, the task's rights are used for nothing
    // (install_trust.rs): the controller entry that follows refuses as well and removes the task.
    if setup_pad::task_entry_refused() { return false; }
    gog_move::run_task_request() || ubisoft_installs::run_task_request()
}
#[cfg(windows)]
mod ubisoft_installs;
#[cfg(windows)]
mod ui_access;
#[cfg(windows)]
pub use ui_access::run_helper as run_ui_access_helper;
#[cfg(windows)]
mod window_maximizer;
#[cfg(windows)]
mod window_log;

/// Whether this process is the signed controller helper the setup makes (ui_access.rs).
#[cfg(windows)]
pub fn is_ui_access_helper() -> bool { ui_access::is_helper() }
mod window_dashboard;
mod window_previews;
mod shell_mode;
mod shell_ready;
#[cfg(windows)]
mod window_swipe;
#[cfg(windows)]
mod app_controller;
#[cfg(windows)]
mod external_keyboard;
mod aster_services;
mod music_portraits;
mod apps;
mod art;
mod art_match;
mod art_thumbs;
mod hero_art;
mod cover_cache;
mod artwork_providers;
mod curtain_sound;
mod soundbite_mix;
mod curtain_background;
mod replaced_media;
mod aster_backup;
mod diagnostics;
mod playtime;
mod startup_trace;
mod discord_account;
mod webview_memory;
mod crash_watch;
mod gaming_mode;
#[cfg(windows)]
mod game_resources;
#[cfg(windows)]
mod background_browser;
#[cfg(windows)]
pub use game_resources::watch_background_budget;
mod gamepass;
mod icons;
mod install;
mod launcher_updates;
mod steam_access;
mod steam_install;
#[cfg(windows)]
mod aurelia_steam;
#[cfg(windows)]
mod aurelia_library;
#[cfg(windows)]
mod steam_new_library;
#[cfg(windows)]
mod steam_update_client;
#[cfg(windows)]
mod steam_awake;
mod steam_store;
#[cfg(windows)]
mod steam_dlc;
mod stremio_account;
#[cfg(windows)]
mod spotify_connect;
mod music_volume;
mod volume_watch;
#[cfg(windows)]
mod spotify_equalizer;
#[cfg(windows)]
mod spotify_pcm;
#[cfg(windows)]
mod provider_visuals;
#[cfg(windows)]
mod spotify_connect_service;
#[cfg(windows)]
mod spotify_network;
#[cfg(windows)]
mod spotify_profile;
mod cinema_torrent;
mod cinema_media;
mod cinema_extras;
mod kodi_bitstream;
mod cinema_transcode;
mod runtime_icon;
mod folder_import;
mod linked_folders;
mod external_stores;
mod playtime_sync;
mod amazon_client;
mod battlenet_agent;
mod client_lifecycle;
mod connected_catalogs;
mod playnite_catalog;
mod ea_library;
mod ea_offers;
mod ubisoft_direct;
mod ubisoft_library;
mod amazon_download;
mod amazon_games;
mod amazon_manifest;
mod epic_dlc;
mod epic_download;
mod epic_install;
mod epic_manifest;
mod epic_signin;
mod gog_download;
mod gog_install;
mod game_language;
mod gog_manifest;
mod itch_library;
mod store_web_catalog;
mod external_installs;
mod xbox_dlc;
mod xbox_store;
mod xbox_rta;
mod cloud_saves_local;
mod cloud_saves;
mod save_conflict;
mod youtube_audio;
mod youtube_tool;
mod youtube_music;
mod launcher;
mod game_process;
mod launch_arguments;
mod emulators;
mod emulation_catalog;
mod emulation_scan;
mod emulation_metadata;
mod emulation_review_artwork;
mod art_shrink;
mod art_cleanup;
mod game_series;
mod emulation_cover_aspect;
mod rom_signatures;
mod game_titles;
mod emulator_bios;
mod emulator_guest_language;
mod bios_folder;
mod widescreen_patches;
mod retrobios;
mod emulator_achievements;
mod emulator_maintenance;
mod emulator_portable;
mod xenia_game_improvements;
mod achievement_events;
mod steam_local_stats;
mod app_hints;
mod notice_overlay;
mod achievement_links;
mod retro_identify;
mod custom_game_location;
mod dolphin_pads;
mod eden_setup;
mod rpcs3_database;
mod rpcs3_patches;
mod rpcs3_pads;
mod pad_names;
mod rpcs3_trophies;
mod shadps4_trophies;
mod vita3k_launch;
mod vita3k_trophies;
mod xenia_achievements;
mod xenia_spa;
mod xenia_profile;
#[cfg(windows)]
mod launch_audio;
#[cfg(windows)]
pub use launch_audio::watch_launch_audio;
#[cfg(windows)]
mod launch_curtain;
#[cfg(windows)]
mod steam_dialog_frame;
#[cfg(windows)]
mod steam_dialog_uia;
#[cfg(windows)]
mod xenia_prompt;
mod library;
mod log;
mod failure;
mod model;
mod pick;
mod store;
mod store_game_operations;
mod audio_devices;
mod spatial_audio;
mod system;
mod system_monitor;
mod power_settings;
mod amd_controls;
mod nvidia_controls;
mod lossless_scaling;
mod display_modes;
mod display_lock;
#[cfg(windows)]
mod game_presenter;
#[cfg(windows)]
mod exit_cover;
#[cfg(windows)]
mod fullscreen_layout;
#[cfg(windows)]
mod gaming_compatibility;
mod uninstall;
#[cfg(all(windows, feature = "qa-virtual-pad"))]
mod qa_virtual_pad;
mod update;
mod video_posters;
mod vdf;

pub use gaming_mode::restore_shell_on_parent_exit;
#[cfg(windows)]
pub use shell_mode::recover_desktop_on_exit;

/// Started by Aster itself: gives Windows its pointers back once that Aster has ended.
pub fn restore_pointer_on_parent_exit() {
    #[cfg(windows)]
    native_cursor::restore_pointer_on_parent_exit();
}

/// The guard started at launch: puts Windows' own device sounds back once the Aster that started it ends.
pub fn restore_device_sounds_on_exit() {
    #[cfg(windows)]
    device_sounds::restore_on_parent_exit();
}

/// Started elevated by Aster itself: downloads and installs the waiting Windows updates.
pub fn install_windows_updates() {
    windows_update::install_from_command_line();
}

/// Started elevated by Aster itself: installs one controller driver from the folder it is given.
pub fn install_controller_driver() {
    controller_drivers::install_from_command_line();
}

/// Started by the setup, already elevated: installs the controller drivers that are missing.
pub fn install_controller_drivers() {
    controller_drivers::install_all_from_command_line();
}

/// Started elevated by Aster itself: one change to a network, then it ends.
pub fn change_network() {
    network::change_from_command_line();
}

/// Waits for the Aster that installed an update to end, then starts the new one in the same mode.
pub fn relaunch_after_update() {
    aster_update::relaunch_from_command_line();
}

/// The launcher Windows starts after sign-in when Aster is this account's shell.
pub fn shell_launcher() {
    #[cfg(windows)]
    shell_mode::launcher();
    #[cfg(not(windows))]
    run()
}
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};

use model::{now, Art, Game};
use store::{AppState, CustomGame, MeasuredSize, Settings};

/// Unresolved art is retried after a week; the game may have reached Steam since.
const ART_RETRY_SECS: i64 = 7 * 24 * 3600;
/// Measured folder sizes are taken again after a week: games update.
const SIZE_RETRY_SECS: i64 = 7 * 24 * 3600;

fn snapshot(state: &AppState) -> Vec<Game> {
    snapshot_inner(state, true)
}

fn snapshot_inner(state: &AppState, include_covers: bool) -> Vec<Game> {
    let cache = state.cache.lock().unwrap();
    let user = state.user.lock().unwrap();
    let mut games = cache.library.clone();
    let apps: std::collections::HashSet<_> = user.apps.iter().map(apps::AppEntry::id).collect();
    let custom: std::collections::HashSet<_> = linked_folders::visible_custom(&user).map(|entry| entry.id.as_str()).collect();
    games.retain(|game| {
        if game.source == "xbox" && matches!(&game.launch, model::Launch::Uri { uri } if uri.rsplit_once('!').is_some_and(|(_, id)| gamepass::stub_app(id))) { return false; }
        if game.id.starts_with("app:") { return apps.contains(&game.source_id); }
        if game.id.starts_with("custom:") { return custom.contains(game.source_id.as_str()); }
        true
    });
    emulators::remove_stale_emulation_rows(&mut games, &user);
    external_stores::merge(&mut games, &cache.owned_external, &user.accounts, &user.settings.sources);
    library::apply_meta(&mut games, &user, &cache.art);
    if games.iter().any(|game| user.meta.get(&game.id).is_some_and(|meta| meta.display_name.is_some() || meta.sort_as.is_some())) {
        games.sort_by_cached_key(|game| library::title_sort_key(game.sort_as.as_deref().unwrap_or(&game.name)));
    }
    let art_dir = state.art_dir();
    apply_xbox_artwork(&cache, &user, &mut games, &art_dir);
    for g in games.iter_mut() {
        relocate_picked_art(&mut g.art, &art_dir);
    }
    let covers_dir = state.art_dir().join("cover-cache");
    let gog_session = user.accounts.external_store_sessions.contains_key("gog");
    let ubisoft_session = !user.accounts.ubisoft_session.is_empty();
    let interrupted = if (!gog_session || !ubisoft_session) && games.iter().any(|g| !g.installed && matches!(g.source.as_str(), "gog" | "ubisoft")) {
        store_game_operations::pending_signed_in(state.dir())
    } else { Default::default() };
    for g in games.iter_mut() {
        g.emulator_achievements = emulator_achievements::Provider::for_game(g);
        // Epic and Amazon games install inside Aster: their page shows Aster's own progress.
        // GOG and Ubisoft games too, once that account is signed in to Aster.
        let signed_in = if g.source == "ubisoft" { ubisoft_session } else { gog_session };
        if !g.installed && store_game_operations::handles_install(g, signed_in, &interrupted) {
            g.managed_install = true;
        }
        if g.catalog_identity.is_some() || g.id.strip_prefix("custom:").is_some_and(linked_folders::managed_game) {
            let association = user.meta.get(&g.id).and_then(|meta| meta.association.as_ref());
            let mut catalog = Art::default();
            if let Some(covers) = cache.linked_cover_sources.get(&g.id)
                .filter(|_| cache.linked_cover_associations.get(&g.id) == g.catalog_identity.as_ref()) {
                catalog.cover.clone_from(covers);
            }
            if let Some(entry) = cache.local_meta.get(&g.id).filter(|entry| entry.matches_association(association)) {
                catalog.cover.extend(catalog_art_urls(entry.page.get("cover")));
                catalog.logo = catalog_art_urls(entry.page.get("logo"));
                catalog.hero = catalog_art_urls(entry.page.get("background"));
                if association.is_some() {
                    g.release_date = entry.page.get("releaseDate").and_then(Value::as_str).and_then(metadata_sources::english_date);
                    if let Some(genres) = entry.page.get("genres").and_then(Value::as_array) {
                        g.genres = genres.iter().filter_map(Value::as_str).map(str::to_owned).collect();
                    }
                    if let Some(appid) = entry.page.get("steamAppId").and_then(Value::as_u64).and_then(|id| u32::try_from(id).ok()).filter(|id| *id != 0) {
                        g.steam_app_id = Some(appid);
                        catalog.extend(&library::steam_cdn_art(appid));
                    }
                }
            }
            g.art.extend(&catalog);
        }
        let edition = g.catalog_edition_id;
        cache.steam_facts.apply(g, edition);
        if let Some(saved) = include_covers.then(|| cache.covers.get(&g.id)).flatten() {
            let keys = artwork_keys(&cache, &g.id, Some(g));
            let manual = |kind| saved_artwork(&user, &keys, kind).is_some();
            saved.apply(g, &covers_dir, manual("square_cover"), manual("cover"), manual("logo"), manual("hero"));
        }
    }
    for g in games.iter_mut().filter(|g| g.size_bytes.is_none()) {
        g.size_bytes = g.install_dir.as_ref().and_then(|d| cache.sizes.get(d)).and_then(|s| s.bytes);
    }
    for g in games.iter_mut().filter(|g| g.release_date.is_none()) {
        let meta = user.meta.get(&g.id);
        g.release_date = kept_release_date(&cache, meta.and_then(|meta| meta.association.as_ref()), g)
            // Andrea, 10 Dec (E78): an emulated game's year from its catalog entry, so its saga sorts by release.
            .or_else(|| meta.and_then(|meta| meta.emulation_catalog.as_ref()).and_then(|entry| entry.year)
                .filter(|year| *year >= 1950).map(|year| year.to_string()));
    }
    games
}

fn catalog_art_urls(field: Option<&Value>) -> Vec<String> {
    let Some(field) = field else { return Vec::new(); };
    let values = field.as_array().map_or_else(|| std::slice::from_ref(field), Vec::as_slice);
    values.iter().filter_map(Value::as_str).filter(|url| cover_cache::trusted_portrait(url).is_some())
        .take(8).map(str::to_owned).collect()
}

/// A game's release date from what's already on file, nothing fetched: the Steam page its
/// association or app id points to, its Store catalog entry, else the year its association carries.
fn kept_release_date(cache: &store::Cache, association: Option<&store::GameAssociation>, game: &Game) -> Option<String> {
    let date = |details: &Value| details.get("releaseDate").and_then(Value::as_str).and_then(metadata_sources::english_date);
    let steam = association.filter(|a| a.source == store::AssociationSource::Steam && a.id != 0).map(|a| a.id).or(game.steam_app_id);
    let store_entry = || game.id.strip_prefix("xbox:").and_then(|pfn| gamepass::entry_for_package(&cache.gamepass, pfn))
        .and_then(|entry| cache.gamepass.details.get(&entry.id)).and_then(date);
    steam.and_then(|id| cache.details.get(&id)).and_then(date)
        .or_else(store_entry)
        .or_else(|| association.and_then(|a| a.year).filter(|y| *y >= 1950).map(|y| y.to_string()))
}

/// Catalog games carry the release date their Store entry already gives (cache.json).
fn with_release_dates(mut games: Vec<Game>, catalog: &gamepass::Catalog) -> Vec<Game> {
    for game in games.iter_mut().filter(|g| g.release_date.is_none()) {
        game.release_date = catalog.details.get(&game.id).and_then(|d| d.get("releaseDate")).and_then(Value::as_str)
            .and_then(metadata_sources::english_date);
    }
    games
}

/// Art the player picked is copied into `art_dir` (`set_art`), but a path saved before the data
/// folder moved (migrate.rs) can still name the old place: `%APPDATA%\com.lozazamastro.aster\art`,
/// or the folder a junction there pointed to, which the migration's rewrite doesn't know about.
/// The asset scope covers only today's folder, so such a cover was refused (403) and a tile fell
/// back to the store's art or to nothing. When the same file is in today's art folder, that one is used.
fn relocate_picked_art(art: &mut Art, art_dir: &std::path::Path) {
    for slot in [&mut art.cover, &mut art.square_cover, &mut art.hero, &mut art.logo, &mut art.icon] {
        for entry in slot.iter_mut() {
            if let Some(moved) = relocated_art_path(entry, art_dir) {
                *entry = moved;
            }
        }
    }
}

fn relocated_art_path(entry: &str, art_dir: &std::path::Path) -> Option<String> {
    use std::path::Path;
    let path = Path::new(entry);
    if !path.is_absolute() || path.starts_with(art_dir) {
        return None;
    }
    let parent = path.parent()?;
    if !parent.file_name()?.to_str()?.eq_ignore_ascii_case("art") {
        return None;
    }
    // Same folder, spelled differently (letter case, `\\?\` prefix): nothing to do.
    let lower = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_lowercase();
    if lower(parent) == lower(art_dir) {
        return None;
    }
    let here = art_dir.join(path.file_name()?);
    here.is_file().then(|| here.to_string_lossy().into_owned())
}

fn allow_assets(app: &AppHandle, dirs: &[std::path::PathBuf]) {
    let scope = app.asset_protocol_scope();
    for dir in dirs {
        let _ = scope.allow_directory(dir, true);
    }
}

fn install_default_apps(state: &AppState) {
    let mut cache = state.cache.lock().unwrap();
    let mut user = state.user.lock().unwrap();
    let mut changed = false;
    if let Some(youtube) = apps::default_youtube(&user) {
        let game = apps::game_of(&youtube, apps::edge().as_deref());
        cache.library.retain(|entry| entry.id != game.id);
        cache.library.push(game);
        user.apps.push(youtube);
        changed = true;
    }
    changed |= apps::youtube_default_art(&mut user);
    if !changed { return; }
    state.save_user(&user);
    state.save_cache(&cache);
}

fn rescan(app: &AppHandle, local_only: bool) {
    // Store refreshes from the library watcher wait for this scan to finish.
    let _full_scan = library::watch::FullScan::start();
    let state = app.state::<AppState>();
    let (settings, custom, (steam_signed_in, steam_profile), steam_revision, mut exclude) = {
        let user = state.user.lock().unwrap();
        let mut exclude = apps::Exclude { taken: user.apps.iter().map(|a| a.target.clone()).collect(), ..Default::default() };
        exclude.taken.extend(user.dismissed_apps.iter().cloned());
        (user.settings.clone(), linked_folders::visible_custom(&user).cloned().collect::<Vec<_>>(),
            accounts::steam_identity(&user.accounts), user.accounts.steam_revision, exclude)
    };
    // The Start menu is read while the stores scan: known apps join the Apps tab by themselves,
    // and Store apps on it follow their folder across updates.
    let icons = state.icons_dir();
    exclude.game_names.push("Aster".into());
    let discovery = std::thread::spawn({
        let icons = icons.clone();
        move || {
            let list = apps::start_apps();
            let found = apps::discover_from(&list, &icons, &exclude, |a| apps::is_known(&a.name));
            (list, found)
        }
    });
    let mut scan = library::scan_all(&settings, &custom, steam_profile);
    store_game_operations::scan_installed(app, &mut scan.games, &settings.sources);
    // A store that could not be read keeps the games it had: no game vanishes, none comes back as "new".
    if !scan.unreadable.is_empty() || !scan.partial.is_empty() {
        let kept = library::keep_last_known(&state.cache.lock().unwrap().library, &mut scan.games, &scan.unreadable, &scan.partial);
        log::info(&format!("library: {kept} last known games kept (unreadable: {:?}, partly read: {:?})", scan.unreadable, scan.partial));
    }
    let (list, found) = discovery.join().unwrap_or_default();
    let entries = {
        let mut user = state.user.lock().unwrap();
        let mut changed = apps::refresh(&list, &mut user.apps);
        changed |= apps::refresh_installed_icons(&list, &mut user.apps, &icons);
        // A known app that's also a game here (a launcher added by hand, say) stays a game.
        let games: Vec<String> = scan.games.iter().map(|g| g.name.to_lowercase()).collect();
        let youtube_added = user.apps.iter().any(apps::is_youtube) || user.dismissed_apps.iter().any(|target| target == apps::YOUTUBE);
        let found: Vec<apps::AppEntry> = found.into_iter().filter(|a|
            !games.contains(&a.name.to_lowercase()) && !(youtube_added && apps::is_youtube(a)) &&
            !user.dismissed_apps.iter().any(|target| target.eq_ignore_ascii_case(&a.target))).collect();
        if !found.is_empty() {
            log::info(&format!("apps: {} found", found.len()));
            user.apps.extend(found);
            changed = true;
        }
        if changed {
            state.save_user(&user);
        }
        user.apps.clone()
    };
    let shown = apps::installed(&list, &entries);
    if shown.len() < entries.len() {
        log::info(&format!("apps: {} not installed any more", entries.len() - shown.len()));
    }
    let edge = apps::edge();
    scan.games.extend(shown.iter().map(|a| apps::game_of(a, edge.as_deref())));
    scan.asset_dirs.extend(shown.iter().filter_map(|a| a.location.as_ref().map(std::path::PathBuf::from)));
    scan.asset_dirs.push(icons);
    allow_assets(app, &scan.asset_dirs);

    let refreshed_steam = if settings.sources.steam && steam_signed_in && !local_only {
        match tauri::async_runtime::block_on(accounts::steam_owned(app, &scan.games)) {
            Ok((account, list)) => {
                log::info(&format!("steam account: {} owned games", list.len()));
                Some((account, list))
            }
            Err(e) => {
                log::warn(&format!("steam account: {e}; using last known list"));
                None
            }
        }
    } else { None };

    let xbox_signed_in = !state.user.lock().unwrap().accounts.xbox_refresh.is_empty();
    let refreshed_xbox = if settings.sources.xbox && xbox_signed_in && !local_only {
        let installed: Vec<String> = scan.games.iter().filter(|g| g.source == "xbox" && g.installed).map(|g| g.source_id.clone()).collect();
        match tauri::async_runtime::block_on(accounts::xbox_titles(app, &installed)) {
            Ok(mut list) => {
                log::info(&format!("xbox account: {} PC games in history", list.len()));
                let known = state.cache.lock().unwrap().owned_xbox.clone();
                tauri::async_runtime::block_on(accounts::xbox_counts(app, &mut list, &known, &installed));
                Some(list)
            }
            Err(e) => {
                log::warn(&format!("xbox account: {e}; using last known list"));
                // Said once in a run, only when Xbox refused the saved sign-in: a slow or offline Xbox Live
                // never gets here.
                static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if e == accounts::XBOX_RECONNECT && !TOLD.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    let _ = app.emit("xbox-sign-in-lost", ());
                }
                None
            }
        }
    } else { None };

    let (xbox_to_check, steam_achievements_for) = {
        let mut cache = state.cache.lock().unwrap();
        let mut user = state.user.lock().unwrap();
        let mut xbox_to_check = None;
        let mut steam_achievements_for = None;
        if user.settings.sources.xbox && !user.accounts.xbox_refresh.is_empty() {
            if let Some(mut list) = refreshed_xbox {
                // A concurrent scan can have received Store answers while this scan fetched the history.
                accounts::carry_xbox_store_answers(&mut list, &cache.owned_xbox);
                xbox_to_check = Some(list.clone());
                cache.owned_xbox = list;
            }
            accounts::merge_xbox(&mut scan.games, &cache.owned_xbox);
        }
        if user.accounts.steam_revision != steam_revision {
            // The local scan may have read the outgoing player's time before the relink.
            for game in scan.games.iter_mut().filter(|g| g.source == "steam") {
                game.playtime_minutes = 0;
                game.last_played = None;
            }
        }
        if user.settings.sources.steam && (user.accounts.steam_signed_in || user.accounts.steam_account_id.is_some()) {
            if let Some((id, mut list)) = refreshed_steam {
                if user.accounts.steam_signed_in && user.accounts.steam_account_id == Some(id)
                    && user.accounts.steam_revision == steam_revision {
                    // Achievement counts are read after this save; until then the confirmed ones stay.
                    accounts::carry_steam_achievements(&mut list, &cache.owned_steam);
                    cache.owned_steam = list;
                    steam_achievements_for = Some(id);
                }
            }
            accounts::merge_steam(&mut scan.games, &cache.owned_steam);
        }
        let custom: std::collections::HashMap<_, _> = linked_folders::visible_custom(&user).map(|entry| (entry.id.as_str(), entry)).collect();
        let mut included = std::collections::HashSet::new();
        let current_apps: std::collections::HashSet<_> = user.apps.iter().map(apps::AppEntry::id).collect();
        scan.games.retain_mut(|game| {
            if game.id.starts_with("app:") { return current_apps.contains(&game.source_id); }
            if game.source != "custom" || game.is_app() { return true; }
            let Some(entry) = custom.get(game.source_id.as_str()) else { return false };
            if entry.rom_path.is_some() || !custom_game_location::same_launch_path(game, entry) {
                *game = library::custom_game(entry);
            } else {
                game.name = entry.name.clone();
            }
            included.insert(game.source_id.clone());
            true
        });
        for entry in linked_folders::visible_custom(&user) {
            if !included.contains(&entry.id) { scan.games.push(library::custom_game(entry)); }
        }
        // A game moving to another folder keeps the entry it had until its move is over.
        library::moving::hold(&cache.library, &mut scan.games, None);
        scan.games.sort_by_key(|game| library::sort_key(&game.name));
        let t = now();
        for g in scan.games.iter().filter(|g| g.installed) {
            // A game the scan hides by default stays hidden until the player says otherwise.
            user.meta.entry(g.id.clone()).or_insert_with(|| store::GameMeta { hidden: g.hidden, ..Default::default() }).added_at.get_or_insert(t);
        }
        state.save_user(&user);
        cache.library = scan.games;
        cache.asset_dirs = scan.asset_dirs;
        state.save_cache(&cache);
        (xbox_to_check, steam_achievements_for)
    };
    if let Some(account) = steam_achievements_for {
        tauri::async_runtime::spawn(accounts::refresh_steam_achievements(app.clone(), account));
    }
    if let Some(titles) = xbox_to_check {
        // An early Store answer must not be overwritten by the scan that opened the request.
        accounts::check_xbox_ownership(app, &titles);
    }
}

/// Record the installed library copy after the client has completed and Aster has rescanned.
#[tauri::command]
fn record_game_install(state: State<'_, AppState>, id: String, installed_at: i64) -> Result<(), String> {
    if installed_at <= 0 || installed_at > now() + 5 {
        return Err("Invalid installation time".into());
    }
    if !snapshot_inner(&state, false).iter().any(|game| game.id == id && game.installed && !game.is_app()) {
        return Err("Installed game missing from library".into());
    }
    let mut user = state.user.lock().unwrap();
    let previous = user.meta.entry(id.clone()).or_default().installed_at;
    if previous.is_some_and(|time| time >= installed_at) { return Ok(()); }
    user.meta.get_mut(&id).unwrap().installed_at = Some(installed_at);
    if let Err(error) = state.save_user_checked(&user) {
        user.meta.get_mut(&id).unwrap().installed_at = previous;
        return Err(error);
    }
    Ok(())
}

/// Cached library instantly, a local inventory reconciliation, or a full account refresh.
#[tauri::command]
async fn get_library(app: AppHandle, rescan: bool, local_only: Option<bool>) -> Result<Vec<Game>, String> {
    let local_only = local_only.unwrap_or(false);
    let scan_app = app.clone();
    let games = tauri::async_runtime::spawn_blocking(move || {
        let state = scan_app.state::<AppState>();
        if rescan {
            self::rescan(&scan_app, local_only);
        } else {
            startup_trace::cached_library(!state.cache.lock().unwrap().library.is_empty());
        }
        snapshot(&state)
    })
    .await
    .map_err(|e| e.to_string())?;
    if rescan && !local_only {
        cover_cache::schedule(app.clone());
        tauri::async_runtime::spawn(async move {
            if external_stores::refresh_linked(&app, &app.state::<AppState>()).await {
                let _ = app.emit("linked-library-refreshed", ());
                cover_cache::schedule(app);
            }
        });
    }
    Ok(games)
}

/// Scales the given local pictures ahead of time for the `aster-thumb` protocol (see art_thumbs.rs),
/// one at a time in the background. Only files the asset scope allows. Returns how many are ready.
#[tauri::command]
async fn prepare_art_thumbs(app: AppHandle, items: Vec<(String, u32)>) -> Result<usize, String> {
    let scope = app.asset_protocol_scope();
    let items: Vec<(std::path::PathBuf, u32)> = items
        .into_iter()
        .map(|(path, max)| (std::path::PathBuf::from(path), max))
        .filter(|(path, _)| path.is_absolute() && art_thumbs::mime_for(path).is_some() && scope.is_allowed(path))
        .collect();
    let dir = paths::get().cache().join("art-thumbs");
    Ok(art_thumbs::prepare(items, dir).await)
}

/// Looks up art for games their store gave us none for. Returns whether anything changed.
#[tauri::command]
async fn resolve_art(app: AppHandle, state: State<'_, AppState>) -> Result<bool, String> {
    let (todo, key) = {
        let cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        let t = now();
        let todo: Vec<(art::Lookup, Option<local_metadata::Identity>)> = cache
            .library
            .iter()
            .filter(|g| g.source != "steam" && !g.is_app())
            .filter(|g| !local_metadata::is_local(&g.id) || user.meta.get(&g.id).and_then(|meta| meta.association.as_ref()).is_none())
            .filter(|g| match cache.art.get(&g.id) {
                // A game added from the PC is looked up once more by its other names (local_metadata.rs).
                Some(r) => (r.art.is_empty() && t - r.at > ART_RETRY_SECS)
                    // Not an emulated game whose art came with its import: all 614 of Andrea's were looked up again
                    // at every start (205 s), and their pages stayed empty meanwhile.
                    || (local_metadata::is_local(&g.id) && !r.aliases && r.steam_app_id.is_none() && !(r.emulation_checked && !r.art.is_empty())),
                None => true,
            })
            .map(|g| {
                let identity = local_metadata::is_local(&g.id).then(|| local_identity(&user, g));
                (art::Lookup { id: g.id.clone(), source: g.source.clone(), source_id: g.source_id.clone(), name: g.name.clone(), aliases: Vec::new() }, identity)
            })
            .collect();
        (todo, user.settings.steamgriddb_key.trim().to_string())
    };
    if todo.is_empty() {
        return Ok(false);
    }
    // Reading the exes' product names touches the disk: off the async workers.
    let todo = tauri::async_runtime::spawn_blocking(move || todo.into_iter().map(|(mut lookup, identity)| {
        if let Some(mut identity) = identity {
            identity.product_name = identity.exe.as_deref().and_then(pick::product_name);
            lookup.aliases = local_metadata::title_candidates(&identity).into_iter().filter(|name| *name != lookup.name).collect();
            // Marks the entry as looked up by every name, even when there was no other.
            if lookup.aliases.is_empty() { lookup.aliases.push(lookup.name.clone()); }
        }
        lookup
    }).collect::<Vec<_>>()).await.map_err(|e| e.to_string())?;
    let mut found = art::resolve(todo, key).await;
    {
        let mut cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        found.retain(|id, _| !local_metadata::is_local(id) || user.meta.get(id).and_then(|meta| meta.association.as_ref()).is_none());
        if found.is_empty() { return Ok(false); }
        let prepared_directory = emulation_review_artwork::prepared_directory();
        for (id, mut resolved) in found {
            if let Some(previous) = cache.art.get(&id).filter(|_| id.starts_with("custom:emu-")) {
                let mut prepared = previous.art.clone();
                if emulation_review_artwork::retain_prepared_art(&mut prepared, &prepared_directory) {
                    prepared.extend(&resolved.art);
                    prepared.launch_background = resolved.art.launch_background;
                    resolved.art = prepared;
                    // Still the art chosen at import: without the mark the library dropped it whole, and
                    // Andrea's emulated games lost their approved box, background and logo.
                    resolved.emulation_checked = true;
                }
            }
            cache.art.insert(id, resolved);
        }
        state.save_cache(&cache);
    }
    cover_cache::schedule(app);
    Ok(true)
}

/// Asks Steam about the library's Steam games, and the other games that matched a Steam page:
/// genres, and art for those the plain addresses miss. Returns whether anything changed.
#[tauri::command]
async fn resolve_steam_facts(state: State<'_, AppState>, language: String) -> Result<bool, String> {
    let (todo, names_stale) = {
        let cache = state.cache.lock().unwrap();
        let steam = cache.library.iter().filter(|g| g.source == "steam").filter_map(|g| g.steam_app_id);
        let matched = cache.library.iter().filter_map(|g| cache.art.get(&g.id)?.steam_app_id);
        let user = state.user.lock().unwrap();
        let associated = cache.library.iter().filter_map(|g| user.meta.get(&g.id)?.association.as_ref()?.steam_id());
        (cache.steam_facts.missing(steam.chain(matched).chain(associated)), cache.steam_facts.language != language)
    };
    if todo.is_empty() && !names_stale {
        return Ok(false);
    }
    let names = if names_stale { steam_store::genre_names(&language).await } else { None };
    let found = if todo.is_empty() { None } else { steam_store::facts(&todo, &language).await };
    let changed = names.is_some() || found.is_some();
    let mut cache = state.cache.lock().unwrap();
    if let Some(names) = names {
        cache.steam_facts.names = names;
        cache.steam_facts.language = language;
    }
    if let Some(found) = found {
        cache.steam_facts.apps.extend(found);
    }
    if changed {
        state.save_cache(&cache);
    }
    Ok(changed)
}

#[tauri::command]
async fn steam_store_home(language: String) -> Result<steam_store::Home, String> {
    steam_store::home(&language).await
}

#[tauri::command]
async fn steam_trending(language: String) -> Result<Vec<steam_store::Trending>, String> {
    steam_store::trending(&language).await
}

#[tauri::command]
async fn steam_store_page(list: String, tag: Option<u32>, start: u32, language: String) -> Result<steam_store::Page, String> {
    steam_store::page(&list, tag, start, &language).await
}

#[tauri::command]
async fn official_steam_artwork(app_id: u32, language: String) -> Result<Art, String> {
    steam_store::official_artwork(app_id, &language).await
}

#[tauri::command]
async fn xbox_store_home(state: State<'_, AppState>, language: String) -> Result<Vec<xbox_store::Shelf>, String> {
    let mut shelves = xbox_store::home(&language).await?;
    for shelf in &mut shelves { apply_catalog_artwork(&state, &mut shelf.games); }
    Ok(shelves)
}

#[tauri::command]
async fn xbox_store_page(state: State<'_, AppState>, list: String, genre: Option<String>, page: u32, language: String) -> Result<xbox_store::Page, String> {
    let mut page = xbox_store::page(&list, genre.as_deref(), page, &language).await?;
    apply_catalog_artwork(&state, &mut page.games);
    Ok(page)
}

/// A game's page in the Xbox app, or the Microsoft Store without it.
#[tauri::command]
async fn open_xbox_store(app: AppHandle, product: String) -> Result<(), String> {
    launcher::open_external_window(app, format!("{}{}", gamepass::install_uri(), xbox_store::checked(&product)?)).await
}

/// Measures the install folders of games whose store reports no size: Xbox, GOG, Ubisoft and
/// games added by hand. Returns whether anything changed.
#[tauri::command]
async fn measure_sizes(state: State<'_, AppState>) -> Result<bool, String> {
    let todo: Vec<(String, std::path::PathBuf)> = {
        let cache = state.cache.lock().unwrap();
        let t = now();
        cache
            .library
            .iter()
            .filter(|g| g.installed && g.size_bytes.is_none() && !g.is_app())
            .filter_map(|g| {
                let dir = g.install_dir.clone()?;
                if cache.sizes.get(&dir).is_some_and(|s| t - s.at < SIZE_RETRY_SECS) {
                    return None;
                }
                let root = if g.source == "custom" { library::game_root(&dir)? } else { dir.clone().into() };
                Some((dir, root))
            })
            .collect()
    };
    if todo.is_empty() {
        return Ok(false);
    }
    let measured = tauri::async_runtime::spawn_blocking(move || {
        let mut roots = std::collections::HashMap::new();
        todo.into_iter().map(|(dir, root)| {
            let bytes = *roots.entry(root).or_insert_with_key(|path| library::dir_size(path));
            (dir, MeasuredSize { bytes, at: now() })
        }).collect::<Vec<_>>()
    })
    .await
    .map_err(|e| e.to_string())?;
    let mut cache = state.cache.lock().unwrap();
    cache.sizes.extend(measured);
    state.save_cache(&cache);
    Ok(true)
}

/// The PC Game Pass catalog in `language` (like "en-us"), looked up again once a day.
#[tauri::command]
async fn gamepass_catalog(state: State<'_, AppState>, language: String) -> Result<Vec<Game>, String> {
    let cached = {
        let cache = state.cache.lock().unwrap();
        let c = &cache.gamepass;
        (c.format == gamepass::FORMAT && c.language == language && now() - c.at < gamepass::FRESH_SECS).then(|| with_release_dates(c.games.clone(), c))
    };
    let mut games = if let Some(games) = cached { games } else {
        match gamepass::fetch(&language).await {
            Ok(catalog) => {
                let games = with_release_dates(catalog.games.clone(), &catalog);
                let mut cache = state.cache.lock().unwrap();
                cache.gamepass = catalog;
                state.save_cache(&cache);
                games
            }
            Err(error) => {
                log::warn(&error);
                // Yesterday's catalog beats none.
                let cache = state.cache.lock().unwrap();
                let stale = with_release_dates(cache.gamepass.games.clone(), &cache.gamepass);
                if stale.is_empty() { return Err(error); }
                stale
            }
        }
    };
    apply_catalog_artwork(&state, &mut games);
    Ok(games)
}

/// Installs a Game Pass game through Windows' Store installer; progress arrives as
/// "install-progress" events.
#[tauri::command]
fn install_game(app: AppHandle, state: State<'_, AppState>, id: String, chosen: Option<Vec<String>>, options: Option<store_game_operations::InstallChoice>) -> Result<(), String> {
    if id.starts_with(steam_install::ID_PREFIX) {
        let player = steam_access::verified_player(&state)?;
        let game = find_game(&state, &id).filter(|game| game.source == "steam").ok_or("Steam game unavailable")?;
        if game.steam_license_revoked { return Err(steam_access::REVOKED.into()); }
        let already_installed = game.installed;
        return steam_install::start(&app, &id, already_installed, options.and_then(|o| o.location), player);
    }
    if let Some(game) = find_game(&state, &id) {
        let way_out = external_installs::client_fallback(&game.source);
        let through_client = options.as_ref().is_some_and(|choice| choice.client) && (external_installs::supports(&game.source) || way_out);
        if !game.installed && !through_client && store_game_operations::installable(&state, &game) { return store_game_operations::start(&app, &game, options.unwrap_or_default()); }
        // Andrea, 23 Dec: a Ubisoft game is installed by Aster. Ubisoft Connect is the way out when Aster
        // can't (this game has no download Aster knows how to take, or its own install failed) or when the
        // player picks it; never silently in place of a sign-in.
        if game.source == "ubisoft" && !game.installed && !through_client && !ubisoft_direct::signed_in(&state) {
            return Err(store_game_operations::sign_in_needed(&game).into());
        }
        if external_installs::supports(&game.source) || (through_client && way_out && !game.installed) {
            if game.source == "ubisoft" {
                crate::log::info(&format!("install {}: Ubisoft Connect opens ({})", game.id,
                    if through_client { "asked for" } else { "Aster can't install this one itself" }));
            }
            return external_installs::start(&app, game, true);
        }
    }
    let product = store_product(&state, &id).ok_or("Only Store games install from Aster")?;
    {
        let cache = state.cache.lock().unwrap_or_else(|e| e.into_inner());
        if std::iter::once(&product).chain(chosen.iter().flatten()).any(|p| gamepass::external_entry(&cache.gamepass, p).is_some()) {
            return Err("This game installs through its publisher's launcher. The Xbox app can start the install.".into());
        }
    }
    let explicit_packages = chosen.is_some();
    let targets = chosen.unwrap_or_else(|| vec![product.clone()]);
    // A catalog bundle's own packages; anywhere else, what was asked for.
    let packages = if id.starts_with(gamepass::ID_PREFIX) && !explicit_packages {
        gamepass::packages(&state.cache.lock().unwrap().gamepass, &product).into_iter().chain(targets.iter().cloned()).collect()
    } else { targets.clone() };
    install::start(&app, &id, &targets, &packages, options.as_ref().and_then(|choice| choice.xbox_volume_id.as_deref()))
}

#[tauri::command]
async fn xbox_install_volumes(state: State<'_, AppState>, id: String) -> Result<Vec<install::InstallVolume>, String> {
    store_product(&state, &id).ok_or("Only Store games install from Aster")?;
    if partner_listing(&state, &id).is_some() { return Ok(Vec::new()); }
    tauri::async_runtime::spawn_blocking(install::volumes).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn xbox_available_updates(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let games: Vec<_> = state.cache.lock().unwrap().library.iter()
        .filter(|game| game.source == "xbox" && game.installed)
        .map(|game| (game.id.clone(), game.source_id.to_ascii_lowercase()))
        .collect();
    if games.is_empty() { return Ok(Vec::new()); }
    let families = tauri::async_runtime::spawn_blocking(install::update_families).await.map_err(|e| e.to_string())??;
    let available: std::collections::HashSet<_> = families.iter().map(|family| family.to_ascii_lowercase()).collect();
    Ok(games.into_iter().filter_map(|(id, family)| available.contains(&family).then_some(id)).collect())
}

#[tauri::command]
fn start_xbox_update(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    let game = find_game(&state, &id).filter(|game| game.installed && game.source == "xbox")
        .ok_or("Windows can't update this Xbox game")?;
    if state.running.lock().unwrap().iter().any(|running| running.id == id) { return Err("Close the game before updating it".into()); }
    install::start_update(&app, &id, &game.source_id)
}

#[tauri::command]
async fn start_steam_update(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    steam_access::verify(&state)?;
    let game = find_game(&state, &id).filter(|game| game.installed && game.source == "steam")
        .ok_or("Game not found — refresh the library")?;
    if state.running.lock().unwrap().iter().any(|running| running.id == game.id) {
        return Err("Close the game before updating it".into());
    }
    if game.steam_license_revoked { return Err(steam_access::REVOKED.into()); }
    // With Aurelia's Steam session the update downloads without Steam's window.
    #[cfg(windows)]
    if aurelia_library::take_update(&app, &game.id) { return Ok(()); }
    steam_install::start_update(&app, &game.id).await
}

/// Update all: Steam takes every listed update into its own queue at once, scheduled ones included, and
/// answers which it now has running or queued. Aster then follows each as Steam gets to it.
#[tauri::command]
async fn queue_steam_updates(app: AppHandle, state: State<'_, AppState>, ids: Vec<String>) -> Result<Vec<String>, String> {
    steam_access::verify(&state)?;
    let appids: Vec<u32> = ids.iter()
        .filter(|id| find_game(&state, id).is_some_and(|game| game.installed && game.source == "steam" && !game.steam_license_revoked))
        .filter(|id| !state.running.lock().unwrap().iter().any(|running| &running.id == *id))
        .filter_map(|id| id.strip_prefix("steam:")?.parse().ok()).collect();
    #[cfg(windows)]
    {
        // Aurelia takes what it can; Steam's queue gets the rest.
        let (taken, appids): (Vec<u32>, Vec<u32>) = appids.into_iter()
            .partition(|appid| aurelia_library::take_update(&app, &format!("steam:{appid}")));
        let mut started = if appids.is_empty() { Vec::new() } else { steam_install::queue_updates(&app, &appids).await? };
        started.extend(taken);
        Ok(started.into_iter().map(|appid| format!("steam:{appid}")).collect())
    }
    #[cfg(not(windows))]
    {
        let _ = appids;
        Err("Steam's background update control isn't available".into())
    }
}

fn revoked_steam_transfer(owned: &[accounts::OwnedSteam], id: &str) -> bool {
    id.strip_prefix("steam:").and_then(|n| n.parse::<u32>().ok())
        .is_some_and(|id| owned.iter().any(|g| g.appid == id && g.license_revoked))
}

/// A on a download Steam has paused: Steam resumes it, as with its own Resume button.
#[tauri::command]
async fn resume_steam_transfer(state: State<'_, AppState>, id: String) -> Result<(), String> {
    steam_access::verify(&state)?;
    if revoked_steam_transfer(&state.cache.lock().unwrap().owned_steam, &id) {
        return Err(steam_access::REVOKED.into());
    }
    steam_install::continue_transfer(&id).await
}

#[tauri::command]
async fn managed_available_updates(app: AppHandle, sources: Vec<String>) -> Vec<store_game_operations::AvailableUpdate> {
    store_game_operations::available_updates(&app, &sources).await
}

#[tauri::command]
fn start_managed_update(app: AppHandle, state: State<'_, AppState>, game_id: String, expected_version: String) -> Result<(), String> {
    let game = find_game(&state, &game_id).ok_or("Game not found — refresh the library")?;
    store_game_operations::start_update(&app, &game, expected_version)
}

/// The install dialog's choices for a game Aster installs itself: folder, language, size.
#[tauri::command]
async fn store_install_options(app: AppHandle, state: State<'_, AppState>, id: String, language: Option<String>) -> Result<store_game_operations::InstallOptions, String> {
    let game = find_game(&state, &id).filter(|g| !g.installed && (g.source == "steam" || store_game_operations::installable(&state, g)))
        .ok_or("Game not found — refresh the library")?;
    store_game_operations::options(&app, &game, language.as_deref().unwrap_or("en")).await
}

/// The folder of a download that finished without its program, for the picker on the game's page.
#[tauri::command]
fn install_program_folder(app: AppHandle, id: String) -> Option<String> {
    store_game_operations::pending_folder(&app, &id)
}

/// Free space for a folder picked in the install dialog.
#[tauri::command]
async fn install_location_space(path: String) -> Option<u64> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = std::path::PathBuf::from(path);
        if !path.is_absolute() || !path.is_dir() { return None; }
        store_game_operations::disk_space::available(&path, None)
    }).await.ok().flatten()
}

#[tauri::command]
async fn steam_install_cancelable(app: AppHandle, id: String) -> bool {
    tauri::async_runtime::spawn_blocking(move || {
        steam_install::can_request_cancellation(&app, &id)
    }).await.unwrap_or(false)
}

#[tauri::command]
async fn steam_install_withdrawal(app: AppHandle, id: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        steam_install::withdrawal_id(&app, &id)
    }).await.ok().flatten()
}

#[tauri::command]
async fn cancel_steam_install(app: AppHandle, id: String, queued_only: bool, withdrawal: Option<String>) -> Result<(), String> {
    let result = steam_install::cancel_fresh(&app, &id, queued_only, withdrawal.as_deref()).await;
    diagnostics::record_steam_cancel_error(&id, if queued_only { "queued" } else { "fresh" }, &result);
    result
}

#[tauri::command]
async fn cancel_install(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    if id.starts_with(steam_install::ID_PREFIX) {
        steam_access::verify(&state)?;
        let result = steam_install::cancel(&app, &id).await;
        diagnostics::record_steam_cancel_error(&id, "pause", &result);
        return result;
    }
    if store_game_operations::cancel(&app, &id) { return Ok(()); }
    if id.split_once(':').is_some_and(|(source, _)| external_installs::supports(source) || external_installs::client_fallback(source)) {
        external_installs::stop(&app, &id);
        return Ok(());
    }
    let started = install::started(&id);
    let family = started.as_ref().filter(|packages| packages.is_empty()).and_then(|_| id.strip_prefix("xbox:")).map(str::to_owned);
    let packages = match started {
        Some(packages) => packages,
        None => {
            let product = store_product(&state, &id).ok_or("Not an install from Aster")?;
            gamepass::packages(&state.cache.lock().unwrap().gamepass, &product)
        }
    };
    tauri::async_runtime::spawn_blocking(move || install::cancel(&packages, family.as_deref())).await.map_err(|e| e.to_string())?
}

/// Installs under way, for a UI that just (re)loaded, and Aster's own downloads a crash or a
/// closed Aster interrupted (paused: they go on or are canceled from the game's page).
#[tauri::command]
async fn installs(app: AppHandle) -> Result<Vec<install::ProgressEvent>, String> {
    // Recovering interrupted installs walks the partial download directories.
    // Read the active list last so paused entries cannot mask a new transfer.
    tauri::async_runtime::spawn_blocking(move || {
        let interrupted = store_game_operations::interrupted(&app);
        let mut list = install::active_events();
        for p in interrupted {
            if !list.iter().any(|event| event.progress.id == p.id) { list.push(p.into()); }
        }
        list
    }).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn uninstall_game(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<bool, String> {
    if state.running.lock().unwrap().iter().any(|r| r.id == id) {
        return Err("Close the game first".into());
    }
    if library::moving::is_moving(&id) { return Err(MOVING.into()); }
    let game = find_game(&state, &id).filter(|g| g.installed).ok_or("Game not found — refresh the library")?;
    if game.source == "steam" { steam_access::verify(&state)?; }
    if store_game_operations::managed(&app, &game) { return store_game_operations::uninstall(&app, &game).await.map(|()| false); }
    tauri::async_runtime::spawn_blocking(move || uninstall::start(&app, &game)).await.map_err(|e| e.to_string())?
}

const MOVING: &str = "This game is moving. Wait for the move to finish, or cancel it";

/// Moves a game Aster installed into another folder, usually on another drive. Progress comes as
/// "aster:game-move-progress"; `cancel_game_move` stops the copy and leaves the game where it was.
#[tauri::command]
async fn move_installed_game(app: AppHandle, state: State<'_, AppState>, id: String, destination: String) -> Result<(), String> {
    if state.running.lock().unwrap().iter().any(|r| r.id == id) {
        return Err("Close the game first".into());
    }
    let game = find_game(&state, &id).filter(|g| g.installed).ok_or("Game not found — refresh the library")?;
    // While the files move, library scans keep the game as it was: one entry, installed, with
    // the same id and everything the player set for it.
    let moving = library::moving::Moving::start(&id).ok_or(MOVING)?;
    let result = move_by_store(&app, &state, &game, &destination).await;
    drop(moving);
    // One refresh once it's over: the new folder after a move, the same game after a cancel.
    let source: &'static str = match game.source.as_str() { "steam" => "steam", "epic" => "epic", "gog" => "gog", "amazon" => "amazon", "ubisoft" => "ubisoft", _ => "" };
    if !source.is_empty() {
        let app = app.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || library::watch::refresh_now(&app, &[source])).await;
    }
    result
}

async fn move_by_store(app: &AppHandle, state: &State<'_, AppState>, game: &model::Game, destination: &str) -> Result<(), String> {
    if store_game_operations::managed(app, game) { return store_game_operations::move_install(app, game, destination).await; }
    #[cfg(windows)]
    match game.source.as_str() {
        // To another Steam library with Aurelia, when its session is linked.
        "steam" => {
            steam_access::verify(state)?;
            return aurelia_library::move_game(app, game, destination).await;
        }
        "epic" => return store_game_operations::move_epic_launcher(app, game, destination).await,
        "gog" => return store_game_operations::move_gog_galaxy(app, game, destination).await,
        _ => {}
    }
    let _ = state;
    Err("This game can't be moved".into())
}

/// Whether Aster can check this Ubisoft game's files itself (signed in, files where Aster or
/// Ubisoft Connect put them).
#[tauri::command]
fn ubisoft_can_verify(app: AppHandle, state: State<'_, AppState>, id: String) -> bool {
    find_game(&state, &id).is_some_and(|game| match game.source.as_str() {
        // Epic and GOG games Aster installed are checked against the inventory of that install.
        "epic" | "gog" => store_game_operations::can_check_files(&app, &game),
        _ => store_game_operations::ubisoft_can_verify(&app, &game),
    })
}

/// Checks a Ubisoft game's files, or those of an Epic or GOG game Aster installed, and downloads
/// again only what differs, through the store queue.
#[tauri::command]
fn ubisoft_verify_game(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    let game = find_game(&state, &id).filter(|g| g.installed).ok_or("Game not found — refresh the library")?;
    if matches!(game.source.as_str(), "epic" | "gog") {
        if library::moving::is_moving(&id) { return Err(MOVING.into()); }
        return store_game_operations::start_file_check(&app, &game);
    }
    store_game_operations::ubisoft_verify(&app, &game)
}

/// Where an installed game can move to. An error means it can't move: the option stays hidden.
#[tauri::command]
async fn move_destinations(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<Vec<store_game_operations::MoveDestination>, String> {
    let game = find_game(&state, &id).filter(|g| g.installed && !g.is_app()).ok_or("Game not found — refresh the library")?;
    if store_game_operations::managed(&app, &game) {
        return tauri::async_runtime::spawn_blocking(move || store_game_operations::move_destinations(&app, &game))
            .await.map_err(|e| e.to_string())?;
    }
    match game.source.as_str() {
        #[cfg(windows)]
        "steam" => aurelia_library::move_destinations(&game).await,
        "epic" => tauri::async_runtime::spawn_blocking(move || store_game_operations::epic_destinations(&game))
            .await.map_err(|e| e.to_string())?,
        // GOG's keys need administrator rights: only with Aster's elevated task (gog_move.rs).
        #[cfg(windows)]
        "gog" => tauri::async_runtime::spawn_blocking(move || store_game_operations::gog_destinations(&game))
            .await.map_err(|e| e.to_string())?,
        // Xbox games move only through the Xbox app.
        _ => Err("This game can't be moved".into()),
    }
}

#[tauri::command]
fn cancel_game_move(app: AppHandle, id: String) -> bool {
    #[cfg(windows)]
    if aurelia_library::cancel_move(&id) { return true; }
    store_game_operations::cancel(&app, &id)
}

/// The PC's drives with their free and total space.
#[tauri::command]
async fn installed_drives() -> Result<Vec<store_game_operations::Drive>, String> {
    tauri::async_runtime::spawn_blocking(store_game_operations::drives).await.map_err(|e| e.to_string())
}

/// Whether a Store game is on the player's Microsoft account; nothing when the Store can't say.
/// A game in the PC Game Pass catalog is, for a player who said they subscribe: the Store isn't
/// asked, so the page always reads the same.
#[tauri::command]
async fn install_access(state: State<'_, AppState>, id: String) -> Result<Option<bool>, String> {
    let Some(product) = store_product(&state, &id) else { return Ok(None) };
    if covered_by_pass(&state, &product) { return Ok(Some(true)); }
    tauri::async_runtime::spawn_blocking(move || install::on_account(&product)).await.map_err(|e| e.to_string())
}

/// Whether the player said they have Game Pass and the product is in the PC catalog (as a game,
/// or as a package inside one of its bundles).
fn covered_by_pass(state: &AppState, product: &str) -> bool {
    if !state.user.lock().unwrap().settings.game_pass { return false; }
    let cache = state.cache.lock().unwrap();
    let id = format!("{}{product}", gamepass::ID_PREFIX);
    cache.gamepass.games.iter().any(|g| g.id.eq_ignore_ascii_case(&id))
        || cache.gamepass.games.iter().filter_map(|g| g.id.strip_prefix(gamepass::ID_PREFIX))
            .any(|listed| gamepass::packages(&cache.gamepass, listed).iter().any(|p| p.eq_ignore_ascii_case(product)))
}

/// A game's editions on sale, from any card of it. `id` is a store entry's, or a played game's.
#[tauri::command]
async fn xbox_editions(state: State<'_, AppState>, id: String, language: String) -> Result<Option<xbox_store::Editions>, String> {
    let Some(product) = store_product(&state, &id) else { return Ok(None) };
    Ok(xbox_store::editions(xbox_store::checked(&product)?, &language).await)
}

/// Whether an edition is on the account: its own licence, or every product inside it, or the
/// player's Game Pass.
#[tauri::command]
async fn edition_on_account(state: State<'_, AppState>, id: String, parts: Vec<String>) -> Result<Option<bool>, String> {
    if covered_by_pass(&state, &id) || (!parts.is_empty() && parts.iter().all(|part| covered_by_pass(&state, part))) {
        return Ok(Some(true));
    }
    tauri::async_runtime::spawn_blocking(move || match install::on_account(&id) {
        Some(false) if !parts.is_empty() => parts.iter().try_fold(true, |all, part| Some(all && install::on_account(part)?)),
        answer => answer,
    })
    .await
    .map_err(|e| e.to_string())
}

/// Which Xbox library games are in the PC Game Pass catalog without being bought, by game id:
/// "owned", "pass" or "none" (games the Store didn't answer for are left out). Only games the catalog lists are asked about, one
/// by one: anything else on the account was bought.
#[tauri::command]
async fn xbox_ownership(state: State<'_, AppState>) -> Result<std::collections::HashMap<String, install::Ownership>, String> {
    let asked: Vec<(String, String)> = {
        let games = snapshot(&state);
        let cache = state.cache.lock().unwrap();
        games.iter().filter(|g| g.source == "xbox" && !g.is_app()).filter_map(|g| {
            let listed = gamepass::entry_for_package(&cache.gamepass, &g.source_id)
                .or_else(|| cache.gamepass.games.iter().find(|c| !c.source_id.is_empty() && c.source_id.eq_ignore_ascii_case(&g.source_id)))?;
            let played = cache.owned_xbox.iter().find(|t| t.pfn.eq_ignore_ascii_case(&g.source_id)).and_then(|t| t.product_id.clone());
            let product = played.unwrap_or_else(|| listed.id[gamepass::ID_PREFIX.len()..].to_string());
            Some((g.id.clone(), product))
        }).collect()
    };
    let products: Vec<String> = asked.iter().map(|(_, product)| product.clone()).collect();
    let found = tauri::async_runtime::spawn_blocking(move || install::ownership(&products)).await.map_err(|e| e.to_string())?;
    Ok(asked.into_iter().filter_map(|(id, product)| Some((id, *found.get(&product)?))).collect())
}

/// Whether the Microsoft account has PC Game Pass or Game Pass Ultimate; nothing when the Store
/// can't say. The Store's answer is kept for a few minutes, like every ownership answer.
#[tauri::command]
async fn game_pass_subscription() -> Result<Option<bool>, String> {
    tauri::async_runtime::spawn_blocking(install::game_pass_subscription).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn xbox_store_search(state: State<'_, AppState>, query: String, language: String) -> Result<Vec<xbox_store::SearchHit>, String> {
    let mut hits = xbox_store::search(&query, &language).await?;
    let art_dir = state.art_dir();
    let cache = state.cache.lock().unwrap();
    let user = state.user.lock().unwrap();
    for hit in &mut hits {
        apply_xbox_artwork(&cache, &user, std::slice::from_mut(&mut hit.game), &art_dir);
    }
    Ok(hits)
}

#[tauri::command]
async fn ign_metadata_search(query: String) -> Result<Vec<ign_metadata::IgnHit>, String> {
    ign_metadata::search(&query).await
}

#[tauri::command]
async fn ign_metadata_details(slug: String) -> Result<Value, String> {
    ign_metadata::details(&slug).await
}

#[tauri::command]
async fn metadata_source_search(source: String, query: String, language: Option<String>) -> Result<Vec<metadata_sources::SourceHit>, String> {
    metadata_sources::search(&source, &query, language.as_deref().unwrap_or("en-US")).await
}

#[tauri::command]
async fn playstation_metadata_search(query: String, language: Option<String>) -> Result<Vec<artwork_providers::PlayStationHit>, String> {
    artwork_providers::playstation_search(&query, language.as_deref().unwrap_or("en-US")).await
}

#[tauri::command]
async fn steam_store_search(query: String, language: String) -> Result<Vec<Game>, String> {
    steam_store::search(&query, &language).await
}

#[tauri::command]
async fn installs_under_way(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    // Reading every Steam manifest may wake sleeping drives. Keep the library
    // available to Home and game details until both scans have finished.
    let steam = tauri::async_runtime::spawn_blocking(steam_install::under_way);
    let mut busy = tauri::async_runtime::spawn_blocking(install::under_way).await.unwrap_or_default();
    let steam = steam.await.map_err(|e| e.to_string())?;
    let cache = state.cache.lock().unwrap();
    busy.retain(|p| gamepass::external_entry(&cache.gamepass, p).is_none());
    let played = cache.owned_xbox.iter().filter(|t| t.product_id.as_ref().is_some_and(|p| busy.contains(p))).map(|t| format!("xbox:{}", t.pfn));
    let listed = busy.iter().map(|product| format!("{}{product}", xbox_store::ID_PREFIX));
    Ok(cache
        .gamepass
        .games
        .iter()
        .filter_map(|g| g.id.strip_prefix(gamepass::ID_PREFIX))
        .filter(|product| gamepass::is_under_way(&cache.gamepass, product, &busy))
        .map(String::from)
        .chain(played)
        .chain(listed)
        .chain(steam)
        .collect())
}

/// The Store product behind a game: in the id of a catalog or store entry, and in the play history
/// for a played game. Other games don't install through Windows.
fn store_product(state: &AppState, id: &str) -> Option<String> {
    if let Some(product) = id.strip_prefix(gamepass::ID_PREFIX).or_else(|| id.strip_prefix(xbox_store::ID_PREFIX)) {
        return Some(product.to_string());
    }
    let pfn = id.strip_prefix("xbox:")?;
    state.cache.lock().unwrap().owned_xbox.iter().find(|t| t.pfn.eq_ignore_ascii_case(pfn))?.product_id.clone()
}

fn partner_listing(state: &AppState, id: &str) -> Option<Game> {
    let product = store_product(state, id)?;
    let cache = state.cache.lock().unwrap_or_else(|e| e.into_inner());
    gamepass::external_entry(&cache.gamepass, &product).cloned()
}

/// A library game, or one from the Game Pass catalog.
fn find_game(state: &AppState, id: &str) -> Option<Game> {
    let cache = state.cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(game) = cache.library.iter().chain(&cache.gamepass.games).find(|g| g.id == id) {
        return Some(game.clone());
    }
    let (source, _) = id.split_once(':')?;
    let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
    let enabled = match source { "epic" => user.settings.sources.epic, "gog" => user.settings.sources.gog, "amazon" => user.settings.sources.amazon, "ea" => user.settings.sources.ea, "ubisoft" => user.settings.sources.ubisoft, "itch" => user.settings.sources.itch, "battlenet" => user.settings.sources.battlenet, _ => false };
    let linked = user.accounts.has_external_library(source);
    if !enabled || !linked { return None; }
    cache.owned_external.get(source)?.iter().find(|g| g.id == id).cloned()
}

#[tauri::command]
async fn search_game_associations(query: String) -> Result<Vec<store::GameAssociation>, String> {
    art::search_associations(&query).await
}

fn game_association(state: &AppState, id: &str) -> Option<store::GameAssociation> {
    let user = state.user.lock().unwrap();
    if id.strip_prefix("custom:").is_some_and(|source| user.custom.iter().any(|entry| entry.id == source && entry.rom_path.is_some())) {
        return None;
    }
    user.meta.get(id)?.association.clone()
}

#[tauri::command]
fn get_game_association(state: State<'_, AppState>, id: String) -> Option<store::GameAssociation> {
    game_association(&state, &id)
}

#[tauri::command]
fn set_game_association(app: AppHandle, state: State<'_, AppState>, id: String, association: Option<store::GameAssociation>, defer_artwork: Option<bool>) -> Result<Vec<Game>, String> {
    let game = find_game(&state, &id).filter(|game| !game.is_app()).ok_or("Game not found")?;
    if game.emulated_title_path.is_some() || id.starts_with("custom:emu-") {
        return Err("Choose an association for this console".into());
    }
    let association = association.map(store::GameAssociation::checked).transpose()?;
    let local = local_metadata::is_local(&id);
    {
        // Publish identity and remove its automatic artwork under the same lock order as snapshots.
        let mut cache = state.cache.lock().unwrap();
        let mut user = state.user.lock().unwrap();
        let old = user.meta.get(&id).cloned();
        if old.as_ref().and_then(|meta| meta.association.as_ref()) != association.as_ref() {
            user.meta.entry(id.clone()).or_default().association = association.clone();
            if let Err(error) = state.save_user_checked(&user) {
                if let Some(old) = old { user.meta.insert(id, old); } else { user.meta.remove(&id); }
                return Err(error);
            }
            if local {
                cache.local_meta.remove(&id);
                cache.linked_cover_sources.remove(&id);
                cache.linked_cover_associations.remove(&id);
                cache.art.remove(&id);
                cache.covers.remove(&id);
                state.save_cache(&cache);
            }
        }
    }
    if local && !defer_artwork.unwrap_or(false) {
        tauri::async_runtime::spawn(async move {
            let state = app.state::<AppState>();
            if association.is_some() {
                let language = state.cache.lock().unwrap().steam_facts.language.clone();
                let language = if language.is_empty() { "english" } else { &language };
                local_details(&app, &state, game, language, None).await;
                cover_cache::schedule_import_art(app.clone(), vec![id]);
            } else if resolve_art(app.clone(), state).await.unwrap_or(false) {
                let _ = app.emit("cover-cache-updated", ());
            }
        });
    }
    Ok(snapshot(&state))
}

/// Completes the artwork for the selected folder games without holding up the importer.
#[tauri::command]
fn prepare_linked_game_art(app: AppHandle, entries: Vec<(String, Vec<String>)>,
    associations: Option<std::collections::HashMap<String, Option<store::GameAssociation>>>, language: String) {
    use futures::{stream, StreamExt};

    let entries: std::collections::HashMap<_, _> = entries.into_iter().take(20_000).collect();
    if entries.is_empty() { return; }
    let associations = associations.unwrap_or_default();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let games: Vec<_> = snapshot_inner(&state, false).into_iter().filter(|game| {
            !game.is_app() && game.id.strip_prefix("custom:").is_some_and(linked_folders::managed_game)
                && entries.contains_key(&game.id)
        }).collect();
        let received_covers = {
            let mut cache = state.cache.lock().unwrap();
            let user = state.user.lock().unwrap();
            let mut changed = false;
            for game in &games {
                let selected = user.meta.get(&game.id).and_then(|meta| meta.association.as_ref()).map(local_metadata::association_key);
                let submitted = associations.get(&game.id).and_then(Option::as_ref).map(local_metadata::association_key);
                if selected != submitted { continue; }
                let covers: Vec<_> = entries[&game.id].iter().take(8)
                    .filter(|url| cover_cache::trusted_portrait(url).is_some()).cloned().collect();
                if !covers.is_empty() {
                    changed = true;
                    cache.linked_cover_sources.insert(game.id.clone(), covers);
                    if let Some(key) = selected {
                        cache.linked_cover_associations.insert(game.id.clone(), key);
                    } else {
                        cache.linked_cover_associations.remove(&game.id);
                    }
                }
            }
            if changed { state.save_cache(&cache); }
            changed
        };
        if received_covers { let _ = app.emit("cover-cache-updated", ()); }
        let app_ref = &app;
        let state_ref = &*state;
        let language = language.as_str();
        let mut jobs = stream::iter(games).map(|game| async move {
            let id = game.id.clone();
            local_details(app_ref, state_ref, game, language, None).await;
            id
        }).buffer_unordered(3);
        let mut ready = Vec::new();
        while let Some(id) = jobs.next().await {
            ready.push(id);
            if ready.len() >= 4 {
                let _ = app.emit("cover-cache-updated", ());
                cover_cache::schedule_import_art(app.clone(), std::mem::take(&mut ready));
            }
        }
        if !ready.is_empty() {
            let _ = app.emit("cover-cache-updated", ());
            cover_cache::schedule_import_art(app.clone(), ready);
        }
    });
}

/// The page the association points to, as its source has it.
async fn association_page(state: &AppState, association: &store::GameAssociation, language: &str) -> Option<Value> {
    let key = association.key.clone().unwrap_or_default();
    match association.source {
        store::AssociationSource::Steam => load_steam_details(state, association.id, language, None).await,
        store::AssociationSource::Xbox => {
            let catalog_language = state.cache.lock().unwrap().gamepass.language.clone();
            let sgdb_key = state.user.lock().unwrap().settings.steamgriddb_key.trim().to_string();
            match xbox_store::checked(&key) {
                Ok(product) => xbox_store::details(product, if catalog_language.is_empty() { "en-us" } else { &catalog_language }, &sgdb_key).await,
                Err(_) => None,
            }
        }
        store::AssociationSource::Ign => ign_metadata::details_with_media(&key).await.ok(),
        store::AssociationSource::Igdb => metadata_sources::igdb_association_details(state, &key, &association.title, language).await.ok(),
        store::AssociationSource::Playstation => {
            let catalog_language = state.cache.lock().unwrap().gamepass.language.clone();
            let language = if catalog_language.is_empty() { "en-US".to_string() } else { catalog_language };
            let (page, listed) = futures::join!(playstation_metadata::details(&key, &language),
                artwork_providers::playstation_search(&association.title, &language));
            let listed = listed.ok().and_then(|hits| serde_json::to_value(hits).ok())
                .and_then(|hits| hits.as_array()?.iter().find(|hit| hit.get("id").and_then(Value::as_str) == Some(key.as_str()))?.get("details").cloned());
            match (page.ok(), listed) {
                (Some(mut page), Some(listed)) => {
                    for (field, value) in listed.as_object().into_iter().flatten() {
                        if page.get(field).is_none() { page[field] = value.clone(); }
                    }
                    Some(page)
                }
                (page, listed) => page.or(listed),
            }
        }
        source => metadata_sources::details(source.name(), &key, &association.title, language).await.ok(),
    }
}

/// The game page's store details; `language` is Steam's name for it, like "french".
#[tauri::command]
async fn get_details(app: AppHandle, state: State<'_, AppState>, id: String, language: Option<String>, request_id: Option<u64>) -> Result<Option<Value>, String> {
    let poster_language = language.as_deref().unwrap_or("english").to_owned();
    let poster_key = video_posters::PageKey::new(&state, &id, &poster_language);
    // Andrea, 11 Dec: «se hai pronta la descrizione, metti subito la descrizione…». While the page is put
    // together, what is already known goes to the page ("game-details-partial"); the full page follows.
    let progress: local_metadata::Progress = {
        let (app, id) = (app.clone(), id.clone());
        std::sync::Arc::new(move |page: &Value| {
            if page.as_object().is_none_or(|fields| fields.is_empty()) { return; }
            if page.get("videos").and_then(Value::as_array).is_some_and(|videos| !videos.is_empty()) {
                // Both a hydrated rail and the live reply must belong to this request's association.
                if video_posters::PageKey::new(&app.state::<AppState>(), &id, &poster_language) != poster_key { return; }
                video_posters::remember_page(&poster_key, page);
            }
            let Some(request_id) = request_id else { return };
            let cached_video = page.get("_asterCachedIgnVideoRequest").and_then(Value::as_bool) == Some(true);
            let mut page = youtube_check::known_only(page);
            page["_asterDetailsRequest"] = request_id.into();
            if page.get("videos").and_then(Value::as_array).is_some_and(|videos| !videos.is_empty()) {
                page["_asterCachedIgnVideoRequest"] = if cached_video { request_id } else { 0 }.into();
            }
            if local_metadata::is_local(&id) {
                let from_steam = local_metadata::features_from_steam(&page);
                local_metadata::hide_steam_services(&mut page, from_steam);
            }
            let _ = app.emit_to("main", "game-details-partial", serde_json::json!({ "id": id, "requestId": request_id, "page": page }));
        })
    };
    let mut page = details_page(app, state, id, language, progress.clone()).await?;
    // Andrea, 11 Dec: no trailer whose YouTube video was taken down (grey thumbnail, «Video non disponibile»).
    if let Some(page) = page.as_mut() {
        progress(page);
        youtube_check::drop_unavailable(page).await;
    }
    Ok(page)
}

async fn details_page(app: AppHandle, state: State<'_, AppState>, id: String, language: Option<String>, progress: local_metadata::Progress) -> Result<Option<Value>, String> {
    let language = language.unwrap_or_else(|| "english".into());
    // Steam's own services (Steam Cloud, its achievements…) are shown for Steam's games only.
    let game = find_game(&state, &id);
    let steam_game = id.starts_with("steam") || game.as_ref().is_some_and(|game| game.source == "steam");
    if local_metadata::is_local(&id) {
        let Some(game) = game.filter(|game| !game.is_app()) else { return Ok(None); };
        let mut page = local_details(&app, &state, game, &language, Some(progress)).await;
        let from_steam = local_metadata::features_from_steam(&page);
        local_metadata::hide_steam_services(&mut page, from_steam);
        return Ok((!local_metadata::is_blank(&page)).then_some(page));
    }
    if let Some(association) = game_association(&state, &id) {
        let mut page = match association.source {
            store::AssociationSource::Steam | store::AssociationSource::Xbox =>
                association_page(&state, &association, &language).await.unwrap_or_else(|| serde_json::json!({})),
            _ => {
                // The other sources' fields replace the game's own page's. So do their screenshots
                // and trailers where they have any: the page then shows the game the player chose,
                // not the one found by name. What the source lacks stays the game's own.
                let found = association_page(&state, &association, &language).await;
                if let Some(found) = &found { progress(found); }
                let mut page = native_details(&state, id.clone(), &language, true, None).await?.unwrap_or_else(|| serde_json::json!({ "screenshots": [] }));
                let found = found.unwrap_or_else(|| serde_json::json!({}));
                for field in ["description", "developers", "publishers", "releaseDate", "genres", "metacritic", "userScore", "features"] {
                    let empty = if field == "features" { serde_json::json!([]) } else { Value::Null };
                    page[field] = found.get(field).cloned().unwrap_or(empty);
                }
                local_metadata::take_media(&mut page, &found);
                page
            }
        };
        if !steam_game && association.source != store::AssociationSource::Steam {
            if let Some((_, steam)) = metadata_sources::matching_steam_page(&association.title, &page,
                |appid| load_steam_details(&state, appid, &language, None)).await {
                metadata_sources::add_steam_videos(&mut page, &steam);
            }
        }
        if !steam_game { local_metadata::hide_steam_services(&mut page, association.source == store::AssociationSource::Steam); }
        if let Some(fields) = page.as_object_mut() { fields.remove("familySafe"); }
        page["association"] = serde_json::json!(association);
        return Ok(Some(page));
    }
    let mut allow_ign = false;
    let editorial = game.as_ref().filter(|game| game.installed && !game.is_app()).filter(|game| {
        if game.source != "steam" { return true; }
        let cache = state.cache.lock().unwrap();
        let native = game.steam_app_id.and_then(|id| cache.details.get(&id));
        allow_ign = !native.is_some_and(metadata_sources::has_video_group);
        !metadata_sources::steam_local_details(native, &language)
    }).and_then(|game| metadata_sources::editorial_path(game, &language));
    let saved = editorial.as_ref().and_then(|path| metadata_sources::saved_editorial(path, &id, &language, allow_ign));
    if let Some(saved) = &saved {
        if allow_ign && saved.get("videos").is_some() {
            let mut initial = saved.clone();
            initial["_asterCachedIgnVideoRequest"] = true.into();
            progress(&initial);
        } else {
            progress(saved);
        }
    }
    let base = native_details(&state, id.clone(), &language, steam_game, Some(&progress)).await?;
    let Some(game) = game.filter(|game| !game.is_app()) else { return Ok(base); };
    let steam = game.source == "steam";
    let cache_steam = steam && !metadata_sources::steam_local_details(base.as_ref(), &language);
    // Keep the existing other-language fallback for offline Steam. A disk result in the
    // requested language takes priority and an offline result never changes its stored language.
    let other_language = steam && base.as_ref().is_some_and(|page|
        page.get("language").and_then(Value::as_str).unwrap_or("english") != language);
    if let Some(base) = base.as_ref().filter(|_| !other_language || saved.is_none()) { progress(base); }
    let mut page = metadata_sources::store_page(&game, base, &language, |appid| load_steam_details(&state, appid, &language, None)).await;
    if game_association(&state, &id).is_some() { return Ok(None); }
    let observed_ign = page.as_mut().and_then(|page|
        metadata_sources::take_ign_editorial(page, &id, &language, editorial.is_some() && steam && !other_language));
    if let Some(saved) = saved.filter(|_| steam) {
        page = Some(metadata_sources::restore_steam_details(page, saved, other_language));
    }
    if !steam || cache_steam && !other_language {
        if let (Some(path), Some(page)) = (editorial, &page) { metadata_sources::keep_editorial(path, page, steam, observed_ign); }
    }
    Ok(page)
}

/// What a game added from the PC is known by: its names and the files it was added with.
fn local_identity(user: &store::UserData, game: &Game) -> local_metadata::Identity {
    let custom = game.id.strip_prefix("custom:").and_then(|id| user.custom.iter().find(|c| c.id == id));
    let meta = user.meta.get(&game.id);
    let association = meta.and_then(|meta| meta.association.as_ref()).map(|a| a.title.clone());
    let exe = custom.filter(|c| c.rom_path.is_none()).and_then(|c| {
        if c.path.to_lowercase().ends_with(".exe") { Some(c.path.clone()) } else { c.target.clone() }
    });
    let folder = exe.as_deref().and_then(|exe| std::path::Path::new(exe).parent())
        .and_then(|dir| library::game_root(&dir.to_string_lossy()))
        .map(|root| root.to_string_lossy().into_owned());
    local_metadata::Identity {
        association,
        name: meta.and_then(store::GameMeta::displayed_title).unwrap_or(&game.name).to_owned(),
        product_name: None,
        exe,
        folder,
        rom: custom.and_then(|c| c.rom_path.clone()),
    }
}

/// The page of a game added from the PC, put together from every catalog (local_metadata.rs), kept
/// in cache.json. A Steam app found for it by name also gives the library its Steam art and genres,
/// as a store game's would, behind any art the player picked.
async fn local_details(app: &AppHandle, state: &AppState, game: Game, language: &str, progress: Option<local_metadata::Progress>) -> Value {
    let (association, mut identity, emulation_catalog) = {
        let user = state.user.lock().unwrap();
        let identity = local_identity(&user, &game);
        let meta = user.meta.get(&game.id);
        let catalog = meta.and_then(|meta| meta.emulation_catalog.clone()).or_else(|| {
            emulators::reviewed_rom_catalog(&user.settings, identity.rom.as_deref()?)
        });
        let association = meta.filter(|_| identity.rom.is_none() && !game.id.starts_with("custom:emu-"))
            .and_then(|meta| meta.association.clone());
        (association, identity, catalog)
    };
    let candidates = match &association {
        Some(entry) => vec![entry.title.clone()],
        None => {
            let exe = identity.exe.clone();
            identity.product_name = tauri::async_runtime::spawn_blocking(move || exe.as_deref().and_then(pick::product_name))
                .await.unwrap_or_default();
            local_metadata::title_candidates(&identity)
        }
    };
    let emulated = game.id.starts_with("custom:emu-") || identity.rom.is_some();
    let version = local_metadata::fingerprint(&candidates, association.as_ref(), language);
    let print = format!("{version}|media-v4|{}|{}", identity.rom.as_deref().unwrap_or_default(),
        emulation_catalog.as_ref().map(|entry| format!("{}:{}", entry.console, entry.id)).unwrap_or_default());
    let known = state.cache.lock().unwrap().local_meta.get(&game.id).cloned();
    let mut page = match known.as_ref().filter(|known| known.fresh(&print, now())) {
        Some(known) => known.page.clone(),
        None => {
            // A page kept from before, for the same game, stands in while it is put together again.
            if let (Some(progress), Some(known)) = (&progress, known.as_ref().filter(|known| known.fingerprint == print)) { progress(&known.page); }
            let association_page = match &association {
                Some(association) => association_page(state, association, language).await,
                None => None,
            };
            let (catalog_language, sgdb_key) = {
                let cache = state.cache.lock().unwrap();
                let user = state.user.lock().unwrap();
                (cache.gamepass.language.clone(), user.settings.steamgriddb_key.trim().to_string())
            };
            let inspected = if emulated && emulation_catalog.is_none() {
                let path = identity.rom.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let inspection = emulators::rom_discovery::inspect_file(&path?, None).ok()?;
                    let (console, name) = inspection.metadata_identity()?;
                    Some((console.to_owned(), name.to_owned()))
                }).await.ok().flatten()
            } else { None };
            let (rom_console, candidates) = match inspected {
                Some((console, title)) => (Some(console), vec![title]),
                None => (None, candidates),
            };
            let request = local_metadata::Request {
                candidates,
                association: association.clone(),
                association_page,
                catalog_language: if catalog_language.is_empty() { "en-us".into() } else { catalog_language },
                sgdb_key,
                emulated,
                emulation_catalog,
                rom_console,
                progress: progress.clone(),
            };
            let built = local_metadata::build(request, |appid| load_steam_details(state, appid, language, None)).await;
            let page = built.page;
            let learned = {
                let mut cache = state.cache.lock().unwrap();
                if game_association(state, &game.id) != association { return Value::Null; }
                cache.local_meta.insert(game.id.clone(), local_metadata::LocalPage { fingerprint: print, page: page.clone(), at: now() });
                if let Some(progress) = &progress { progress(&page); }
                // The library's art and genres follow a Steam match the art lookup didn't make.
                let learned = built.matched_steam.filter(|_| association.is_none()).filter(|appid| {
                    let entry = cache.art.entry(game.id.clone()).or_default();
                    if entry.steam_app_id.is_some() { return false; }
                    entry.steam_app_id = Some(*appid);
                    entry.art.extend(&library::steam_cdn_art(*appid));
                    entry.at = now();
                    entry.aliases = true;
                    true
                });
                state.save_cache(&cache);
                learned
            };
            if let Some(appid) = learned {
                let facts_language = state.cache.lock().unwrap().steam_facts.language.clone();
                if let Some(found) = steam_store::facts(&[appid], if facts_language.is_empty() { "english" } else { &facts_language }).await {
                    let mut cache = state.cache.lock().unwrap();
                    cache.steam_facts.apps.extend(found);
                    state.save_cache(&cache);
                }
            }
            if association.is_some() || learned.is_some() {
                cover_cache::schedule(app.clone());
                let _ = app.emit("cover-cache-updated", ());
            }
            page
        }
    };
    if game_association(state, &game.id) != association { return Value::Null; }
    if let Some(association) = association {
        page["association"] = serde_json::json!(association);
    }
    page
}

/// The game's own page, as if no association had been set.
async fn native_details(state: &AppState, id: String, language: &str, use_matched_steam: bool,
    progress: Option<&local_metadata::Progress>) -> Result<Option<Value>, String> {
    let language = language.to_string();
    // An Xbox game keeps its Store page once installed, so its trailers and text don't change.
    // The automatic fallback below the native page uses the stricter metadata title matcher.
    let id = match id.strip_prefix("xbox:") {
        Some(pfn) => gamepass::entry_for_package(&state.cache.lock().unwrap().gamepass, pfn).map_or_else(|| id.clone(), |g| g.id.clone()),
        None => id,
    };
    if id.starts_with("xbox:") {
        if let Some(product) = store_product(&state, &id).filter(|p| xbox_store::checked(p).is_ok()) {
            let catalog_language = state.cache.lock().unwrap().gamepass.language.clone();
            let key = state.user.lock().unwrap().settings.steamgriddb_key.trim().to_string();
            if let Some(page) = xbox_store::details(&product, if catalog_language.is_empty() { "en-us" } else { &catalog_language }, &key).await {
                return Ok(Some(page));
            }
        }
    }
    if let Some(product) = id.strip_prefix(xbox_store::ID_PREFIX) {
        let catalog_language = state.cache.lock().unwrap().gamepass.language.clone();
        let key = state.user.lock().unwrap().settings.steamgriddb_key.trim().to_string();
        return Ok(xbox_store::details(xbox_store::checked(product)?, if catalog_language.is_empty() { "en-us" } else { &catalog_language }, &key).await);
    }
    if id.starts_with(gamepass::ID_PREFIX) {
        let (details, name, hero) = {
            let cache = state.cache.lock().unwrap();
            let game = cache.gamepass.games.iter().find(|g| g.id == id);
            (cache.gamepass.details.get(&id).cloned(), game.map(|g| g.name.clone()).unwrap_or_default(), game.and_then(|g| g.art.hero.first().cloned()))
        };
        let Some(mut d) = details else { return Ok(None) };
        if let Some(progress) = progress { progress(&d); }
        if d.get("descriptionVersion").and_then(Value::as_u64) != Some(2) {
            let language = state.cache.lock().unwrap().gamepass.language.clone();
            if let Some((_, _, product)) = gamepass::product_details(&id[gamepass::ID_PREFIX.len()..],
                if language.is_empty() { "en-us" } else { &language }).await {
                if product.get("description").is_some_and(Value::is_string) {
                    d["description"] = product["description"].clone();
                }
                d["descriptionVersion"] = 2.into();
                let mut cache = state.cache.lock().unwrap();
                if let Some(current) = cache.gamepass.details.get_mut(&id) {
                    current["description"] = d["description"].clone();
                    current["descriptionVersion"] = 2.into();
                    state.save_cache(&cache);
                }
            }
        }
        // The trailer and logo are looked up on first view, then kept with the catalog.
        if d.get("trailer").is_none() || d.get("logo").is_none() {
            let key = state.user.lock().unwrap().settings.steamgriddb_key.trim().to_string();
            let (trailer, logo) = futures::join!(gamepass::pick_trailer(&d, &name), art::find_logo(&name, &key));
            d["videos"] = gamepass::playable_videos(&d, trailer.as_deref(), hero.as_deref()).await.into();
            d["trailer"] = trailer.into();
            d["logo"] = logo.clone().into();
            let mut cache = state.cache.lock().unwrap();
            if let Some(game) = cache.gamepass.games.iter_mut().find(|g| g.id == id) {
                game.art.logo = logo;
            }
            cache.gamepass.details.insert(id, d.clone());
            state.save_cache(&cache);
        }
        return Ok(Some(d));
    }
    if !use_matched_steam { return Ok(None); }
    let appid = snapshot(&state).into_iter().find(|g| g.id == id).and_then(|g| g.steam_app_id);
    // A game off the store's lists isn't kept: browsing shouldn't grow the cache.
    let Some(appid) = appid else {
        let Some(appid) = id.strip_prefix(steam_install::ID_PREFIX).and_then(|n| n.parse().ok()) else { return Ok(None) };
        return Ok(art::steam_details_progressive(appid, &language, progress).await);
    };
    if let Some(progress) = progress {
        let cached = state.cache.lock().unwrap().details.get(&appid).cloned();
        if let Some(cached) = cached.filter(|value| value.get("language").and_then(Value::as_str).unwrap_or("english") == language) {
            progress(&cached);
        }
    }
    Ok(load_steam_details(&state, appid, &language, progress).await)
}

async fn load_steam_details(state: &AppState, appid: u32, language: &str, progress: Option<&local_metadata::Progress>) -> Option<Value> {
    let cached = state.cache.lock().unwrap().details.get(&appid).cloned();
    // Details cached before trailers existed lack the key and are fetched again. Steam now and
    // then answers without the trailers, so a missing one is checked again once per run.
    static RECHECKED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    let fresh = |d: &&Value| d.get("descriptionVersion").and_then(Value::as_u64) == Some(2) && d.get("steamVideoVersion").and_then(Value::as_u64) == Some(2) && d.get("language").and_then(Value::as_str).unwrap_or("english") == language && d.get("videos").is_some() && d.get("userScore").is_some() && d.get("familySafe").is_some() && match d.get("trailer") {
        None => false,
        Some(Value::Null) => {
            let mut rechecked = RECHECKED.lock().unwrap();
            let seen = rechecked.contains(&appid);
            if !seen {
                rechecked.push(appid);
            }
            seen
        }
        Some(_) => true,
    };
    if let Some(hit) = cached.as_ref().filter(fresh) {
        return Some(hit.clone());
    }
    let details = art::steam_details_progressive(appid, language, progress).await;
    if let Some(d) = &details {
        let mut cache = state.cache.lock().unwrap();
        cache.details.insert(appid, d.clone());
        state.save_cache(&cache);
    }
    details.or(cached)
}

/// The game's achievements with the player's progress, from the store account it came from.
#[tauri::command]
async fn get_epic_achievement_catalog(state: State<'_, AppState>, id: String) -> Result<Vec<model::Achievement>, String> {
    let game = snapshot(&state).into_iter().find(|game| game.id == id && game.source == "epic").ok_or("Game not found")?;
    external_stores::epic_achievement_catalog(&state, &game).await
}

/// Xbox titles that report no count get it from the list.
#[tauri::command]
async fn get_achievements(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<Vec<model::Achievement>, String> {
    let game = snapshot(&state).into_iter().find(|game| game.id == id).or_else(|| {
        state.cache.lock().unwrap().gamepass.games.iter().find(|game| game.id == id).cloned()
    });
    let product = id.strip_prefix(gamepass::ID_PREFIX).or_else(|| id.strip_prefix(xbox_store::ID_PREFIX));
    if game.as_ref().is_some_and(|game| game.source == "xbox") || product.is_some() {
        let (known, primary) = {
            let cache = state.cache.lock().unwrap();
            let catalog_id = product.map(|product| format!("{}{product}", gamepass::ID_PREFIX));
            let primary = catalog_id.as_ref().and_then(|id| cache.gamepass.details.get(id))
                .and_then(|details| details.get("primary"))
                .and_then(Value::as_str).map(String::from);
            (cache.owned_xbox.clone(), primary)
        };
        let (title, list) = accounts::xbox_game_achievements(&app, game.as_ref(), product, primary.as_deref(), &known).await?;
        if list.is_empty() {
            return Ok(list);
        }
        let mut cache = state.cache.lock().unwrap();
        let unlocked = list.iter().filter(|achievement| achievement.unlocked).count() as u32;
        let total = list.len() as u32;
        let score = |active_only: bool| list.iter()
            .filter(|item| !active_only || item.unlocked)
            .filter_map(|item| item.gamerscore)
            .fold(0u32, u32::saturating_add);
        let fill = |progress: &mut Option<model::Achievements>| {
            let mut resolved = progress.clone().unwrap_or_default();
            resolved.count(unlocked, total);
            let max_score = score(false);
            if max_score > 0 {
                resolved.gamerscore = Some(score(true));
                resolved.gamerscore_total = Some(max_score);
            }
            if progress.as_ref() == Some(&resolved) { return false; }
            *progress = Some(resolved);
            true
        };
        let mut changed = false;
        if let Some(item) = cache.owned_xbox.iter_mut().find(|item| item.title_id.parse::<u32>().ok() == Some(title)) {
            changed |= fill(&mut item.achievements);
        }
        if let Some(game) = cache.library.iter_mut().find(|game| game.id == id) {
            changed |= fill(&mut game.achievements);
        }
        if changed { state.save_cache(&cache); }
        return Ok(list);
    }

    let game = game.ok_or("Game not found")?;
    store_achievement_list(&app, &state, &game).await
}

/// What a Steam game's page can show at once while its achievements are read again: the player's
/// last confirmed list, or Steam's files on this PC. Nothing for a borrowed copy.
#[tauri::command]
async fn get_cached_achievements(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<Option<Vec<model::Achievement>>, String> {
    let found = state.cache.lock().unwrap().library.iter().find(|game| game.id == id)
        .filter(|game| game.source == "steam" && game.steam_family_copies == 0 && !game.steam_license_revoked)
        .and_then(|game| Some((game.source_id.parse::<u32>().ok()?, game.achievements.clone())));
    let Some((appid, confirmed)) = found else { return Ok(None) };
    // Nothing to show at once is not a failure: the page waits for Steam's answer as before.
    Ok(tauri::async_runtime::spawn_blocking(move || accounts::cached_steam_achievements(&app, appid, confirmed.as_ref()))
        .await.unwrap_or(None))
}

async fn store_achievement_list(app: &AppHandle, state: &AppState, game: &Game) -> Result<Vec<model::Achievement>, String> {
    match game.source.as_str() {
        "steam" => accounts::steam_achievement_list(app, game.source_id.parse().map_err(|_| "Unknown Steam app")?).await,
        "epic" | "gog" => external_stores::achievement_list(state, game).await,
        "ea" => ea_library::achievements(app, &ea_achievement_offer(state, game)).await,
        "battlenet" => playnite_catalog::achievements(app, game, false).await,
        "custom" if !game.is_app() => achievement_links::custom_achievements(state, game.clone()).await,
        _ => Err("Achievements unavailable for this game".into()),
    }
}

fn ea_achievement_offer(state: &AppState, game: &Game) -> String {
    // Installed EA records may carry a content ID while the achievement service expects an offer ID.
    state.cache.lock().unwrap().owned_external.get("ea").and_then(|owned| {
        if owned.iter().any(|item| item.source_id == game.source_id) { None }
        else { external_stores::ea_owned_offer(game, owned).map(str::to_owned) }
    }).unwrap_or_else(|| game.source_id.clone())
}

#[tauri::command]
fn set_flag(state: State<'_, AppState>, id: String, flag: String, value: bool) -> Result<(), String> {
    let mut user = state.user.lock().unwrap();
    let original = user.meta.get(&id).cloned();
    let mut changed = original.clone().unwrap_or_default();
    match flag.as_str() {
        "favorite" => changed.favorite = value,
        "hidden" => changed.hidden = value,
        other => return Err(format!("unknown flag {other}")),
    }
    user.meta.insert(id.clone(), changed);
    if let Err(error) = state.save_user_checked(&user) {
        if let Some(original) = original {
            user.meta.insert(id, original);
        } else {
            user.meta.remove(&id);
        }
        return Err(error);
    }
    Ok(())
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Settings {
    state.user.lock().unwrap().settings.clone()
}

#[tauri::command]
fn set_download_activity(webview: tauri::Webview, active: bool) {
    #[cfg(windows)]
    if webview.label() == "main" {
        steam_awake::activity(webview.app_handle(), active);
    }
    #[cfg(not(windows))]
    let _ = (webview, active);
}

// Off the window's own thread, where the keys arrive. The page sends one save at a time, so they stay in order.
#[tauri::command(async)]
fn save_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> Result<(), String> {
    #[cfg(windows)]
    let old_output = display_modes::destination(&app);
    let new_key = replaced_media::save_settings(&state, settings)?;
    #[cfg(windows)]
    steam_awake::sync(&app);
    #[cfg(windows)]
    if old_output != display_modes::destination(&app) { display_modes::apply_destination(&app, false); }
    #[cfg(windows)]
    display_modes::sync_main(&app, false);
    {
        let user = state.user.lock().unwrap();
        let profile = user.settings.aster.as_ref().and_then(|settings| settings.get("cinemaTorrentProfile")).and_then(Value::as_str);
        app.state::<cinema_torrent::CinemaDownloads>().set_speed_profile(profile);
    }
    if new_key {
        // Art found without SteamGridDB, or with another key, is looked up again.
        let mut cache = state.cache.lock().unwrap();
        let prepared_directory = emulation_review_artwork::prepared_directory();
        cache.art.retain(|id, resolved| {
            if !id.starts_with("custom:emu-") || !emulation_review_artwork::retain_prepared_art(&mut resolved.art, &prepared_directory) {
                return false;
            }
            resolved.aliases = false;
            resolved.steam_app_id = None;
            true
        });
        for details in cache.gamepass.details.values_mut() {
            if let Some(details) = details.as_object_mut() {
                details.remove("logo");
            }
        }
        state.save_cache(&cache);
    }
    #[cfg(windows)]
    configure_spotify_audio(&state);
    gaming_mode::sync(&app);
    Ok(())
}


/// Spotify's native output shares the local music equalizer and surround choices.
#[cfg(windows)]
fn configure_spotify_audio(state: &AppState) {
    let user = state.user.lock().unwrap();
    let aster = user.settings.aster.as_ref();
    spotify_pcm::configure_upmix(
        aster.and_then(|settings| settings.get("musicAppMix")).and_then(Value::as_bool),
        aster.and_then(|settings| settings.get("musicMixChannels")).and_then(Value::as_u64),
    );
    let equalizer = aster.and_then(|settings| settings.get("musicEqualizer"));
    let enabled = equalizer.and_then(|setting| setting.get("enabled")).and_then(Value::as_bool) == Some(true);
    let gains = equalizer.and_then(|setting| setting.get("gains")).and_then(Value::as_array)
        .map(|gains| gains.iter().map(|gain| gain.as_f64()
            .map_or(0, |gain| (gain + 0.5).floor() as i64)).collect::<Vec<_>>())
        .unwrap_or_default();
    spotify_equalizer::configure(enabled, &gains);
}

fn installed_executable_keys(user: &store::UserData, cache: &store::Cache, include_linked: bool) -> std::collections::HashSet<String> {
    let mut known = std::collections::HashSet::new();
    for custom in linked_folders::visible_custom(user) {
        if !include_linked && linked_folders::managed_game(&custom.id) { continue; }
        known.insert(folder_import::path_key(&custom.path));
        if let Some(target) = &custom.target { known.insert(folder_import::path_key(target)); }
    }
    for game in &cache.library {
        if !include_linked && game.source == "custom" && linked_folders::managed_game(&game.source_id) { continue; }
        if let model::Launch::Exe { path, .. } = &game.launch {
            known.insert(folder_import::path_key(path));
        }
        if let Some(dir) = &game.install_dir {
            for exe in &game.exe_names {
                let path = std::path::Path::new(dir).join(exe);
                known.insert(folder_import::path_key(&path.to_string_lossy()));
            }
        }
    }
    known
}

#[tauri::command]
async fn scan_game_folder(app: AppHandle, folder: String) -> Result<folder_import::Scan, String> {
    let known = {
        let state = app.state::<AppState>();
        let cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        installed_executable_keys(&user, &cache, true)
    };
    tauri::async_runtime::spawn_blocking(move || folder_import::scan(&folder, &known))
        .await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn import_game_folder(app: AppHandle, folder: String, games: Vec<folder_import::Selection>) -> Result<Vec<Game>, String> {
    if games.len() > folder_import::LIMIT { return Err("Select at most 80 games".into()); }
    let prepared = tauri::async_runtime::spawn_blocking(move || {
        let root = folder_import::root(&folder)?;
        games.into_iter().map(|game| {
            let actual = folder_import::validate(&root, std::path::Path::new(&game.path))?;
            let name = game.name.trim();
            if name.is_empty() || name.chars().count() > 160 || name.chars().any(char::is_control) {
                return Err("Enter a valid name for each selected game".to_string());
            }
            Ok((library::real_path(&actual.to_string_lossy()), name.to_owned()))
        }).collect::<Result<Vec<_>, String>>()
    }).await.map_err(|error| error.to_string())??;
    let state = app.state::<AppState>();
    let dirs = {
        let mut cache = state.cache.lock().unwrap();
        let mut user = state.user.lock().unwrap();
        let mut known = installed_executable_keys(&user, &cache, true);
        let old_len = user.custom.len();
        let time = now();
        let mut serial = old_len;
        let mut added = Vec::new();
        for (path, name) in prepared {
            if !known.insert(folder_import::path_key(&path)) { continue; }
            let id = loop {
                let candidate = format!("folder-{time:x}-{serial:x}");
                serial += 1;
                if !user.meta.contains_key(&format!("custom:{candidate}")) && !user.custom.iter().any(|game| game.id == candidate) { break candidate; }
            };
            let custom = CustomGame { id, name, path, args: Vec::new(), rom_path: None, emulator_profile: None, target: None };
            let game = library::custom_game(&custom);
            user.meta.entry(game.id.clone()).or_default().added_at = Some(time);
            user.custom.push(custom);
            added.push(game);
        }
        if !added.is_empty() {
            if let Err(error) = state.save_user_checked(&user) {
                user.custom.truncate(old_len);
                for game in &added { user.meta.remove(&game.id); }
                return Err(error);
            }
        }
        let dirs: std::collections::HashSet<std::path::PathBuf> = added.iter()
            .filter_map(|game| game.install_dir.as_ref().map(std::path::PathBuf::from))
            .filter(|dir| dir.parent().is_some()).collect();
        if !added.is_empty() {
            cache.library.extend(added);
            cache.library.sort_by_key(|game| library::sort_key(&game.name));
            state.save_cache(&cache);
        }
        dirs.into_iter().collect::<Vec<_>>()
    };
    allow_assets(&app, &dirs);
    Ok(snapshot(&state))
}

/// Adds an exe, shortcut, .url or batch file. Shortcuts are launched as-is (keeping their
/// arguments) but tracked through the exe they point at; exes get their product name.
#[tauri::command]
async fn add_custom_game(app: AppHandle, path: String, name: Option<String>, target: Option<String>) -> Result<Vec<Game>, String> {
    let state = app.state::<AppState>();
    if state.user.lock().unwrap().custom.iter().any(|c| c.path.eq_ignore_ascii_case(&path)) {
        return Err("That one is already in your library".into());
    }
    let file = std::path::Path::new(&path);
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_string()).ok_or("bad path")?;
    let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let (name, target) = {
        let path = path.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let target = target.or_else(|| (ext == "lnk").then(|| pick::shortcut_target(&path)).flatten());
            let name = name.or_else(|| (ext == "exe").then(|| pick::product_name(&path)).flatten()).unwrap_or(stem);
            (name, target)
        })
        .await
        .map_err(|e| e.to_string())?
    };
    let custom = CustomGame { id: format!("{:x}", now()), name, path: path.clone(), args: Vec::new(), rom_path: None, emulator_profile: None, target };
    let game = library::custom_game(&custom);
    if let Some(dir) = game.install_dir.clone() {
        allow_assets(&app, &[dir.into()]);
    }
    log::info(&format!("custom game added: {} ({})", custom.name, custom.path));
    {
        let mut user = state.user.lock().unwrap();
        user.meta.entry(game.id.clone()).or_default().added_at = Some(now());
        user.custom.push(custom);
        state.save_user(&user);
    }
    {
        let mut cache = state.cache.lock().unwrap();
        cache.library.push(game);
        cache.library.sort_by_cached_key(|g| library::sort_key(&g.name));
        state.save_cache(&cache);
    }
    Ok(snapshot(&state))
}

fn rename_library_item(state: &AppState, id: String, name: &str) -> Result<Vec<Game>, String> {
    let game = find_game(state, &id).filter(|_| !id.starts_with(gamepass::ID_PREFIX))
        .ok_or("Game or app not found")?;
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 180 || name.chars().any(char::is_control) {
        return Err(if game.is_app() { "Enter an app name" } else { "Enter a game title" }.into());
    }
    {
        let mut user = state.user.lock().unwrap();
        let old = user.meta.get(&id).cloned();
        if !old.as_ref().is_some_and(|meta| meta.display_name.as_deref() == Some(name)) {
            user.meta.entry(id.clone()).or_default().display_name = Some(name.to_owned());
            if let Err(error) = state.save_user_checked(&user) {
                if let Some(old) = old { user.meta.insert(id, old); } else { user.meta.remove(&id); }
                return Err(error);
            }
        }
    }
    Ok(snapshot(state))
}

// Off the window's own thread, as the sort name and the tag below: they save while the player is typing, and
// that thread is the one the keys arrive on.
#[tauri::command(async)]
fn rename_game(state: State<'_, AppState>, id: String, name: String) -> Result<Vec<Game>, String> {
    rename_library_item(&state, id, &name)
}

/// «Sort as», as Steam has it in a game's properties. Empty goes back to sorting by the title.
#[tauri::command(async)]
fn set_sort_name(state: State<'_, AppState>, id: String, name: String) -> Result<Vec<Game>, String> {
    find_game(&state, &id).ok_or("Game or app not found")?;
    let name = name.trim();
    if name.chars().count() > 180 || name.chars().any(char::is_control) { return Err("Enter a shorter name".into()); }
    let next = (!name.is_empty()).then(|| name.to_owned());
    {
        let mut user = state.user.lock().unwrap();
        let old = user.meta.get(&id).cloned();
        if old.as_ref().and_then(|meta| meta.sort_as.as_ref()) != next.as_ref() {
            user.meta.entry(id.clone()).or_default().sort_as = next;
            if let Err(error) = state.save_user_checked(&user) {
                if let Some(old) = old { user.meta.insert(id, old); } else { user.meta.remove(&id); }
                return Err(error);
            }
        }
    }
    Ok(snapshot(&state))
}

/// The player's «Tag» for a game: a one-line note shown over its cover. Blank removes it.
#[tauri::command(async)]
fn set_game_tag(state: State<'_, AppState>, id: String, tag: String) -> Result<Vec<Game>, String> {
    find_game(&state, &id).ok_or("Game or app not found")?;
    let tag = tag.trim();
    if tag.chars().count() > 180 || tag.chars().any(char::is_control) { return Err("Enter a shorter tag".into()); }
    let next = (!tag.is_empty()).then(|| tag.to_owned());
    {
        let mut user = state.user.lock().unwrap();
        let old = user.meta.get(&id).cloned();
        if old.as_ref().and_then(|meta| meta.user_tag.as_ref()) != next.as_ref() {
            user.meta.entry(id.clone()).or_default().user_tag = next;
            if let Err(error) = state.save_user_checked(&user) {
                if let Some(old) = old { user.meta.insert(id, old); } else { user.meta.remove(&id); }
                return Err(error);
            }
        }
    }
    Ok(snapshot(&state))
}

#[tauri::command(async)]
fn rename_custom_game(state: State<'_, AppState>, id: String, name: String) -> Result<Vec<Game>, String> {
    rename_library_item(&state, id, &name)
}

#[cfg(test)]
mod game_name_tests {
    use super::*;

    #[test]
    fn renames_library_games_and_apps_without_changing_their_metadata_or_launch() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("aster-game-name-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        struct Temp(std::path::PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let temp = Temp(dir);
        let state = AppState::load(temp.0.clone());
        let local = [("steam", "101"), ("xbox", "fixture"), ("amazon", "fixture"), ("custom", "manual"), ("custom", "emu-fixture")];
        let external = [("epic", "fixture"), ("gog", "9876")];
        let app_entry = apps::AppEntry { name: "Original app".into(), kind: "site".into(), target: "fixture://launch".into(), ..Default::default() };
        let app = apps::game_of(&app_entry, None);
        let app_id = app.id.clone();
        let game = |source: &str, id: &str| Game::new(source, id, "Original title", crate::model::Launch::Uri { uri: "fixture://launch".into() });
        {
            let mut user = state.user.lock().unwrap();
            user.settings.sources.epic = true;
            user.settings.sources.gog = true;
            for (source, _) in external { user.accounts.linked_catalogs.insert(source.to_owned()); }
            user.apps.push(app_entry);
            user.custom.extend(local.iter().filter(|(source, _)| *source == "custom").map(|(_, id)| store::CustomGame {
                id: (*id).into(), name: "Original title".into(), path: "fixture://launch".into(), args: Vec::new(),
                rom_path: (*id == "emu-fixture").then(|| "fixture.rom".into()), emulator_profile: None, target: None,
            }));
            let metadata = user.meta.entry("steam:101".into()).or_default();
            metadata.favorite = true;
            metadata.tracked_minutes = 35;
            metadata.art.cover.push("https://example.test/cover.png".to_owned());
            metadata.association = Some(store::GameAssociation::steam(102, "Catalog association".into(), Some(2017)));
            state.save_user_checked(&user).unwrap();
        }
        {
            let mut cache = state.cache.lock().unwrap();
            cache.library.extend(local.map(|(source, id)| game(source, id)));
            cache.library.push(app);
            for (source, id) in external { cache.owned_external.insert(source.to_owned(), vec![game(source, id)]); }
            state.save_cache(&cache);
        }
        for (source, source_id) in local.into_iter().chain(external) {
            let id = format!("{source}:{source_id}");
            let name = format!("  Titolo modificato {source_id}  ");
            let renamed = rename_library_item(&state, id.clone(), &name).unwrap();
            let item = renamed.iter().find(|game| game.id == id).unwrap_or_else(|| panic!("missing renamed fixture {id}"));
            assert_eq!(item.name, name.trim());
            assert_eq!(item.source_id, source_id);
            assert!(matches!(&item.launch, crate::model::Launch::Uri { uri } if uri == "fixture://launch"));
        }
        assert!(rename_library_item(&state, app_id.clone(), " \n ").is_err());
        let renamed = rename_library_item(&state, app_id.clone(), "  Media player  ").unwrap();
        let app = renamed.iter().find(|item| item.id == app_id).unwrap();
        assert_eq!(app.name, "Media player");
        assert!(matches!(&app.launch, crate::model::Launch::Uri { uri } if uri == "fixture://launch"));
        let restored = AppState::load(temp.0.clone());
        let games = snapshot(&restored);
        let steam = games.iter().find(|game| game.id == "steam:101").unwrap();
        assert_eq!(steam.name, "Titolo modificato 101");
        assert_eq!(steam.catalog_edition_id, Some(102));
        assert_eq!(steam.art.cover.first().map(String::as_str), Some("https://example.test/cover.png"));
        assert!(steam.favorite);
        assert_eq!(steam.playtime_minutes, 35);
        assert_eq!(find_game(&restored, "steam:101").unwrap().name, "Original title");
        assert_eq!(games.iter().find(|item| item.id == app_id).unwrap().name, "Media player");
    }
}

#[tauri::command]
async fn list_dir(path: Option<String>, images: Option<bool>, audio: Option<bool>, all_files: Option<bool>) -> Result<pick::Listing, String> {
    tauri::async_runtime::spawn_blocking(move || pick::list_dir(path.as_deref(), images.unwrap_or(false), audio.unwrap_or(false), all_files.unwrap_or(false))).await.map_err(|e| e.to_string())?
}

/// A small copy of a picture listed by the file browser, so its row shows the image next to the name.
/// Only the image types the browser lists; nothing is written or cached.
#[tauri::command]
async fn image_preview(path: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || image_preview_data(std::path::Path::new(&path))).await.ok().flatten()
}

fn image_preview_data(path: &std::path::Path) -> Option<String> {
    use base64::Engine;
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !pick::IMAGES.contains(&ext.as_str()) { return None; }
    let mime = match ext.as_str() { "png" | "apng" => "image/png", "webp" => "image/webp", "gif" => "image/gif", _ => "image/jpeg" };
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 64 << 20 { return None; }
    let bytes = std::fs::read(path).ok()?;
    let (bytes, mime) = match art_thumbs::make_thumbnail(&bytes, 192) {
        Ok(Some(thumb)) => (thumb.bytes, thumb.mime),
        // Small already, or animated: the file as it is, when it is light enough.
        Ok(None) if bytes.len() <= 2 << 20 => (bytes, mime),
        _ => return None,
    };
    Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ArtChoices {
    /// The image picked before, if any.
    picked: Option<String>,
    options: Vec<art::Choice>,
    /// Whether a SteamGridDB key is set; without one there's nothing to choose from.
    connected: bool,
    next: Option<String>,
    fingerprint: Option<String>,
}


fn artwork_store_product(id: &str) -> Option<&str> {
    id.strip_prefix(gamepass::ID_PREFIX)
        .or_else(|| id.strip_prefix(xbox_store::ID_PREFIX))
        .filter(|value| value.len() == 12 && value.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

fn xbox_artwork_keys(cache: &store::Cache, id: &str, related: Option<&Game>) -> Vec<String> {
    let store_id = |id: &str| artwork_store_product(id).map(str::to_ascii_uppercase);
    let known = |game: &&Game| game.source == "xbox" && !game.source_id.is_empty() && game.source_id.contains('_');
    let products = || cache.gamepass.games.iter().chain(related).filter(known);
    let mapped_product = |family: &str| {
        let ids = cache.owned_xbox.iter().filter(|title| title.pfn.eq_ignore_ascii_case(family))
            .filter_map(|title| title.product_id.as_ref().map(|value| value.to_ascii_uppercase()))
            .collect::<std::collections::BTreeSet<_>>();
        if ids.len() == 1 { return ids.into_iter().next(); }
        if ids.len() > 1 { return None; }
        let ids = products().filter(|game| game.source_id.eq_ignore_ascii_case(family))
            .filter_map(|game| store_id(&game.id)).collect::<std::collections::BTreeSet<_>>();
        (ids.len() == 1).then(|| ids.into_iter().next()).flatten()
    };
    let family = id.strip_prefix("xbox:").filter(|pfn| pfn.contains('_'));
    let product = store_id(id).or_else(|| mapped_product(family?));
    let Some(product) = product else { return vec![id.to_owned()]; };
    let title_families = cache.owned_xbox.iter().filter(|title| !title.pfn.is_empty()
        && title.product_id.as_deref().is_some_and(|value| value.eq_ignore_ascii_case(&product)))
        .map(|title| title.pfn.as_str());
    let packages = products().filter(|game| store_id(&game.id).as_ref() == Some(&product)).map(|game| game.source_id.as_str());
    let families = title_families.chain(packages).chain(family).map(str::to_ascii_lowercase)
        .collect::<std::collections::BTreeSet<_>>();
    let mut keys = vec![id.to_owned(), format!("{}{}", gamepass::ID_PREFIX, product), format!("{}{}", xbox_store::ID_PREFIX, product)];
    if let Some(family) = families.iter().next().filter(|family| families.len() == 1 && mapped_product(family).as_ref() == Some(&product)) {
        keys.extend(cache.library.iter().filter(|game| game.source == "xbox" && game.source_id.eq_ignore_ascii_case(family))
            .map(|game| game.id.clone()));
        keys.extend(cache.owned_xbox.iter().filter(|title| title.pfn.eq_ignore_ascii_case(family))
            .map(|title| format!("xbox:{}", title.pfn)));
        for game in products().filter(|game| game.source_id.eq_ignore_ascii_case(family) && store_id(&game.id).as_ref() == Some(&product)) {
            keys.push(format!("xbox:{}", game.source_id));
        }
    }
    let mut seen = std::collections::HashSet::new();
    keys.retain(|key| seen.insert(key.clone()));
    keys
}

fn artwork_keys(cache: &store::Cache, id: &str, game: Option<&Game>) -> Vec<String> {
    if id.starts_with("xbox:") || id.starts_with(gamepass::ID_PREFIX) || id.starts_with(xbox_store::ID_PREFIX) {
        xbox_artwork_keys(cache, id, game)
    } else {
        vec![id.to_owned()]
    }
}

fn saved_artwork<'a>(user: &'a store::UserData, keys: &[String], kind: &str) -> Option<&'a str> {
    keys.iter().find_map(|key| user.meta.get(key)?.art.slot(kind)?.first().map(String::as_str))
}

#[cfg(test)]
mod xbox_catalog_artwork_tests {
    use super::*;

    #[test]
    fn reads_square_art_across_store_aliases_before_and_after_installation() {
        let product = "9N8FWPQVN77B";
        let gamepass_id = format!("gamepass:{product}");
        let store_id = format!("msstore:{product}");
        assert_eq!(artwork_store_product(&gamepass_id), Some(product));
        assert_eq!(artwork_store_product(&store_id), Some(product));
        for bad_id in ["gamepass:too-short", "gamepass:9N8FWP/VN77B", "xbox:9N8FWPQVN77B"] {
            assert!(artwork_store_product(bad_id).is_none());
        }

        let mut cache = store::Cache::default();
        let mut user = store::UserData::default();
        let picked = "https://example.test/selected.png";
        for alias in artwork_keys(&cache, &gamepass_id, None) {
            user.meta.entry(alias).or_default().art.square_cover = vec![picked.to_owned()];
        }
        let keys = artwork_keys(&cache, &store_id, None);
        assert_eq!(saved_artwork(&user, &keys, "square_cover"), Some(picked));

        let package = "Studio.Game_publisher";
        let mut game = Game::new("xbox", package, "Fixture", model::Launch::Uri { uri: String::new() });
        game.art.square_cover = vec!["https://example.test/original.png".into()];
        let mut listing = game.clone();
        listing.id = gamepass_id;
        listing.installed = false;
        cache.gamepass.games.push(listing);
        apply_xbox_artwork(&cache, &user, std::slice::from_mut(&mut game), std::path::Path::new(""));
        assert_eq!(game.art.square_cover.first().map(String::as_str), Some(picked));
    }
}

fn apply_catalog_artwork(state: &AppState, games: &mut [Game]) {
    let cache = state.cache.lock().unwrap();
    let user = state.user.lock().unwrap();
    apply_xbox_artwork(&cache, &user, games, &state.art_dir());
}

fn apply_xbox_artwork(cache: &store::Cache, user: &store::UserData, games: &mut [Game], art_dir: &std::path::Path) {
    for game in games.iter_mut().filter(|game| game.source == "xbox") {
        let keys = xbox_artwork_keys(cache, &game.id, Some(game));
        let mut picked = Art::default();
        for kind in ["cover", "square_cover", "hero", "logo", "icon"] {
            if let Some(source) = saved_artwork(user, &keys, kind) {
                picked.slot_mut(kind).unwrap().push(source.to_owned());
            }
        }
        relocate_picked_art(&mut picked, art_dir);
        game.art = game.art.behind(&picked);
    }
}

async fn artwork_game(state: &AppState, id: &str) -> Option<Game> {
    if let Some(game) = find_game(state, id) { return Some(game); }
    let product = artwork_store_product(id)?;
    let (catalog, language) = {
        let cache = state.cache.lock().unwrap();
        let catalog = cache.gamepass.games.iter().find(|game| artwork_store_product(&game.id)
            .is_some_and(|known| known.eq_ignore_ascii_case(product))).cloned();
        (catalog, cache.gamepass.language.clone())
    };
    if let Some(mut game) = catalog {
        game.id = id.to_owned();
        return Some(game);
    }
    let language = if language.is_empty() { "en-us" } else { &language };
    let http = art::client();
    let items = gamepass::products(&http, &[product.to_owned()], &gamepass::market(language), language).await;
    let item = items.iter().find(|item| item.get("ProductId").and_then(Value::as_str).is_some_and(|found| found.eq_ignore_ascii_case(product)))?;
    let (mut game, _) = gamepass::parse(item, gamepass::install_uri())?;
    game.id = id.to_owned();
    Some(game)
}

/// SteamGridDB's covers, backgrounds or logos for a game (`kind`), to pick one from.
#[tauri::command]
async fn art_choices(state: State<'_, AppState>, id: String, kind: String, saved_only: Option<bool>, filters: Option<art::ChoiceFilters>, query: Option<String>, product_id: Option<String>, review_title: Option<String>, cursor: Option<String>) -> Result<ArtChoices, String> {
    let review = review_title.as_deref().map(str::trim);
    if review.is_some_and(|title| !id.is_empty() || title.is_empty() || title.chars().count() > 180 || title.chars().any(char::is_control)) {
        return Err("Invalid value".into());
    }
    let local = if id.is_empty() { None } else {
        snapshot(&state).into_iter().find(|game| game.id == id).or_else(|| find_game(&state, &id))
    };
    let (key, picked) = {
        let cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        let keys = artwork_keys(&cache, &id, local.as_ref());
        (user.settings.steamgriddb_key.trim().to_owned(), saved_artwork(&user, &keys, &kind).map(str::to_owned))
    };
    if saved_only.unwrap_or(false) || key.is_empty() {
        if review.is_none() && local.is_none() && picked.is_none() && artwork_store_product(&id).is_none() {
            return Err("Game not found".into());
        }
        return Ok(ArtChoices { picked, options: Vec::new(), connected: !key.is_empty(), next: None, fingerprint: None });
    }
    let game = if review.is_some() { None } else if local.is_some() { local } else {
        Some(artwork_game(&state, &id).await.ok_or("Game not found")?)
    };
    let picked = if picked.is_some() { picked } else {
        let cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        saved_artwork(&user, &artwork_keys(&cache, &id, game.as_ref()), &kind).map(str::to_owned)
    };
    let title = query.as_deref().map(str::trim).filter(|name| !name.is_empty());
    if title.is_some_and(|name| name.chars().count() > 160 || name.chars().any(char::is_control)) { return Err("Invalid value".into()); }
    let title = title.or(review).or_else(|| game.as_ref().map(|game| game.catalog_title())).ok_or("Invalid value")?;
    let exact = game.as_ref().filter(|game| title == game.catalog_title());
    let associated = exact.and_then(|_| game_association(&state, &id)).and_then(|entry| entry.steam_id());
    let store = exact.filter(|_| associated.is_none()).and_then(|game| art::sgdb_store_path(&game.source, &game.source_id));
    let catalog = associated.or_else(|| exact.and_then(|game| game.steam_app_id));
    let selected = product_id.as_deref().map(|id| id.parse::<u64>().ok().filter(|id| *id > 0).ok_or("Unknown artwork game")).transpose()?;
    let page = art::choices(&key, &kind, store, catalog, title, &filters.unwrap_or_default(), selected, cursor.as_deref()).await?;
    Ok(ArtChoices { picked, options: page.options, connected: true, next: page.next, fingerprint: page.fingerprint })
}

/// Prepares a selected ROM artwork. The review still decides whether to import the game.
#[tauri::command]
async fn prepare_review_artwork(app: AppHandle, state: State<'_, AppState>, rom_path: String, kind: String, src: String, import_link: bool,
    forced: Option<bool>) -> Result<String, String> {
    use std::{io::Read, path::Path};
    use sha2::{Digest, Sha256};
    if !matches!(kind.as_str(), "cover" | "square_cover" | "hero" | "logo")
        || rom_path.len() > 4096 || !Path::new(&rom_path).is_absolute() || src.len() > 4096 {
        return Err("Invalid value".into());
    }
    // Only the explicit square action crops. Original covers retain all their pixels.
    if forced == Some(true) && kind == "square_cover" {
        let shape = (1, 1);
        let bytes = if src.starts_with("https://") {
            cinema_torrent::fetch_artwork_bytes(&src).await.ok_or("Choose a public HTTPS image up to 6 MB")?.0
        } else {
            let path = std::path::PathBuf::from(&src);
            let size = path.metadata().map_err(|_| "Unsupported image")?.len();
            if !path.is_absolute() || size > 40 * 1024 * 1024 { return Err("Unsupported image".into()); }
            tauri::async_runtime::spawn_blocking(move || std::fs::read(path)).await.map_err(|error| error.to_string())?
                .map_err(|_| "Unsupported image")?
        };
        let name = format!("review-pick-{:x}", Sha256::digest(rom_path.as_bytes()));
        let file = new_art_path(&state.art_dir(), &name, &kind, "png");
        let saved = tauri::async_runtime::spawn_blocking(move || save_cropped_image(&file, &bytes, shape))
            .await.map_err(|error| error.to_string())??;
        app.asset_protocol_scope().allow_file(&saved).map_err(|_| "Unsupported image".to_owned())?;
        return Ok(saved);
    }
    if !import_link && reqwest::Url::parse(&src).is_ok_and(|url| url.scheme() == "https" && url.host_str().is_some()
        && url.username().is_empty() && url.password().is_none()) { return Ok(src); }
    let dir = state.art_dir();
    let name = format!("review-pick-{:x}", Sha256::digest(rom_path.as_bytes()));
    let linked = if import_link {
        Some(cinema_torrent::fetch_artwork_bytes(&src).await.ok_or("Choose a public HTTPS image up to 6 MB")?)
    } else { None };
    let saved = tauri::async_runtime::spawn_blocking(move || {
        if let Some((bytes, ext)) = linked {
            return save_linked_image(&new_art_path(&dir, &name, &kind, ext), &bytes, false);
        }
        let file = Path::new(&src);
        let ext = file.extension().and_then(|value| value.to_str()).unwrap_or_default().to_ascii_lowercase();
        if !file.is_absolute() || !pick::IMAGES.contains(&ext.as_str()) { return Err("Pick a PNG, JPEG or WebP image".into()); }
        let mut bytes = Vec::new();
        let input = std::fs::File::open(file).map_err(|_| "Choose a local image")?;
        input.take(16 * 1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|_| "Unsupported image")?;
        if bytes.len() > 16 * 1024 * 1024 { return Err("Unsupported image".into()); }
        save_linked_image(&new_art_path(&dir, &name, &kind, &ext), &bytes, false)
    }).await.map_err(|error| error.to_string())??;
    app.asset_protocol_scope().allow_file(&saved).map_err(|_| "Unsupported image".to_owned())?;
    Ok(saved)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedGameArtwork {
    games: Vec<Game>,
    affected_ids: Vec<String>,
    previous: Vec<String>,
    picked: Option<String>,
}

/// Makes `src` the game's cover, background or logo: an https URL, or an image file, which is
/// copied so it survives the original moving. None goes back to the stores' art.
#[tauri::command]
async fn set_art(state: State<'_, AppState>, id: String, kind: String, src: Option<String>, import_link: Option<bool>) -> Result<SavedGameArtwork, String> {
    if !matches!(kind.as_str(), "cover" | "square_cover" | "hero" | "logo" | "icon") {
        return Err("Unknown kind of art".into());
    }
    let game = find_game(&state, &id);
    let game = if game.is_none() && artwork_store_product(&id).is_some() { artwork_game(&state, &id).await } else { game };
    let keys = artwork_keys(&state.cache.lock().unwrap(), &id, game.as_ref());
    let (src, copied) = match src {
        Some(link) if import_link.unwrap_or(false) => {
            if link.len() > 4096 || game.is_none() {
                return Err("Invalid value".into());
            }
            let (bytes, ext) = cinema_torrent::fetch_artwork_bytes(&link).await
                .ok_or("Choose a public HTTPS image up to 6 MB")?;
            let file = new_art_path(&state.art_dir(), &id, &kind, ext);
            let square = kind == "square_cover";
            let saved = tauri::async_runtime::spawn_blocking(move || save_linked_image(&file, &bytes, square))
                .await.map_err(|error| error.to_string())??;
            (Some(saved), true)
        }
        Some(url) if url.starts_with("https://") => (Some(url), false),
        Some(file) => (Some(copy_art(&state.art_dir(), &id, &kind, &file)?), true),
        None => (None, false),
    };
    let previous = replaced_media::save_art_across_aliases(&state, &id, &keys, &kind, src.clone(), copied)?;
    Ok(SavedGameArtwork { games: snapshot(&state), affected_ids: keys, previous, picked: src })
}

/// Uses any artwork as the vertical (2:3) or square (1:1) cover: the largest centred area with that
/// shape is cut out, so the cover is filled edge to edge with no empty bands.
#[tauri::command]
async fn set_art_forced(state: State<'_, AppState>, id: String, kind: String, src: String) -> Result<SavedGameArtwork, String> {
    let shape = match kind.as_str() { "cover" => (2, 3), "square_cover" => (1, 1), _ => return Err("Unknown kind of art".into()) };
    let game = find_game(&state, &id);
    let game = if game.is_none() && artwork_store_product(&id).is_some() { artwork_game(&state, &id).await } else { game };
    if game.is_none() || src.len() > 4096 { return Err("Invalid value".into()); }
    let keys = artwork_keys(&state.cache.lock().unwrap(), &id, game.as_ref());
    let bytes = if src.starts_with("https://") {
        cinema_torrent::fetch_artwork_bytes(&src).await.ok_or("Choose a public HTTPS image up to 6 MB")?.0
    } else {
        let path = std::path::PathBuf::from(&src);
        let size = path.metadata().map_err(|_| "Unsupported image")?.len();
        if !path.is_absolute() || size > 40 * 1024 * 1024 { return Err("Unsupported image".into()); }
        tauri::async_runtime::spawn_blocking(move || std::fs::read(path)).await.map_err(|error| error.to_string())?
            .map_err(|_| "Unsupported image")?
    };
    let file = new_art_path(&state.art_dir(), &id, &kind, "png");
    let saved = tauri::async_runtime::spawn_blocking(move || save_cropped_image(&file, &bytes, shape))
        .await.map_err(|error| error.to_string())??;
    let previous = replaced_media::save_art_across_aliases(&state, &id, &keys, &kind, Some(saved.clone()), true)?;
    Ok(SavedGameArtwork { games: snapshot(&state), affected_ids: keys, previous, picked: Some(saved) })
}

/// The largest centred rectangle of `shape` (width, height) inside a `width` × `height` image.
fn centred_crop(width: u32, height: u32, (across, down): (u32, u32)) -> (u32, u32, u32, u32) {
    let (w, h) = (u64::from(width), u64::from(height));
    let (cw, ch) = if w * u64::from(down) > h * u64::from(across) {
        (h * u64::from(across) / u64::from(down), h)
    } else {
        (w, w * u64::from(down) / u64::from(across))
    };
    let (cw, ch) = (cw.max(1) as u32, ch.max(1) as u32);
    ((width - cw) / 2, (height - ch) / 2, cw, ch)
}

fn save_cropped_image(path: &std::path::Path, bytes: &[u8], shape: (u32, u32)) -> Result<String, String> {
    let (width, height, _) = artwork_providers::image_size(bytes).ok_or("Unsupported image")?;
    if u64::from(width) * u64::from(height) > 40_000_000 {
        return Err("Unsupported image".into());
    }
    let image = image::load_from_memory(bytes).map_err(|_| "Unsupported image")?;
    let (x, y, w, h) = centred_crop(image.width(), image.height(), shape);
    let directory = path.parent().ok_or("Invalid value")?;
    std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    image.crop_imm(x, y, w, h).save_with_format(path, image::ImageFormat::Png).map_err(|e| {
        let _ = std::fs::remove_file(path);
        e.to_string()
    })?;
    Ok(path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod forced_cover_tests {
    use super::centred_crop;

    #[test]
    fn crops_the_centre_to_the_requested_shape_without_bands() {
        // A wide 1920 × 620 background as a vertical cover: full height, centred 2:3 slice.
        assert_eq!(centred_crop(1920, 620, (2, 3)), (753, 0, 413, 620));
        // A tall 600 × 900 cover as a square cover: full width, centred square.
        assert_eq!(centred_crop(600, 900, (1, 1)), (0, 150, 600, 600));
        // Already the right shape: untouched.
        assert_eq!(centred_crop(600, 900, (2, 3)), (0, 0, 600, 900));
        assert_eq!(centred_crop(512, 512, (1, 1)), (0, 0, 512, 512));
    }
}

#[tauri::command]
fn save_gaming_splash_logo(state: State<'_, AppState>, path: String) -> Result<String, String> {
    let file = std::path::Path::new(&path);
    let metadata = file.metadata().map_err(|_| "Choose a local image")?;
    if !file.is_absolute() || !metadata.is_file() || metadata.len() > 5 * 1024 * 1024 {
        return Err("Choose an image up to 5 MB".into());
    }
    copy_art(&state.art_dir(), "gaming_splash", "logo", &path)
}

fn copy_art(dir: &std::path::Path, id: &str, kind: &str, file: &str) -> Result<String, String> {
    let from = std::path::Path::new(file);
    let ext = from.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !pick::IMAGES.contains(&ext.as_str()) {
        return Err("Pick a PNG, JPEG or WebP image".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let to = new_art_path(dir, id, kind, &ext);
    std::fs::copy(from, &to).map_err(|e| format!("Couldn't copy {file}: {e}"))?;
    Ok(to.to_string_lossy().to_string())
}

fn new_art_path(dir: &std::path::Path, id: &str, kind: &str, ext: &str) -> std::path::PathBuf {
    // A new name each time, so the WebView doesn't show a cached earlier pick.
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    static NEXT_ART: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default().as_nanos();
    let serial = NEXT_ART.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    dir.join(format!("{safe}-{kind}-{stamp}-{serial}.{ext}"))
}

fn save_linked_image(path: &std::path::Path, bytes: &[u8], square: bool) -> Result<String, String> {
    use std::io::Write;
    let (width, height, _) = artwork_providers::image_size(bytes).ok_or("Unsupported image")?;
    if u64::from(width) * u64::from(height) > 40_000_000 {
        return Err("Unsupported image".into());
    }
    if square && width != height {
        return Err("Choose a square image for the square cover".into());
    }
    // Decode before replacing the previous artwork. Keep the original bytes, including animation.
    image::load_from_memory(bytes).map_err(|_| "Unsupported image")?;
    let directory = path.parent().ok_or("Invalid value")?;
    std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| e.to_string())?;
    let result = file.write_all(bytes).and_then(|()| file.flush());
    drop(file);
    if let Err(error) = result {
        let _ = std::fs::remove_file(path);
        return Err(error.to_string());
    }
    Ok(path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod relocated_art_tests {
    use super::*;

    #[test]
    fn picked_art_saved_under_the_old_data_folder_is_found_in_the_new_one() {
        let root = std::env::temp_dir().join(format!("aster-relocated-art-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let art_dir = root.join("Aster").join("Data").join("art");
        std::fs::create_dir_all(&art_dir).unwrap();
        std::fs::write(art_dir.join("steam_1-cover-1.png"), b"x").unwrap();
        let old = root.join("com.lozazamastro.aster").join("art");
        let moved = art_dir.join("steam_1-cover-1.png").to_string_lossy().into_owned();
        let mut art = Art {
            cover: vec![old.join("steam_1-cover-1.png").to_string_lossy().into_owned(), "https://cdn/x.jpg".into()],
            square_cover: vec![old.join("missing.png").to_string_lossy().into_owned()],
            hero: vec![moved.clone()],
            ..Default::default()
        };
        relocate_picked_art(&mut art, &art_dir);
        assert_eq!(art.cover, vec![moved.clone(), "https://cdn/x.jpg".to_string()]);
        // Not in the new folder: left as it was, for the page to try and fall back from.
        assert_eq!(art.square_cover, vec![old.join("missing.png").to_string_lossy().into_owned()]);
        assert_eq!(art.hero, vec![moved]);
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod linked_artwork_tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires a public HTTPS image service"]
    async fn imports_a_public_image_and_rejects_a_local_address() {
        assert!(cinema_torrent::fetch_artwork_bytes("https://127.0.0.1/image.png").await.is_none());
        let (bytes, ext) = cinema_torrent::fetch_artwork_bytes("https://raw.githubusercontent.com/github/explore/main/topics/rust/rust.png")
            .await.expect("public Rust artwork");
        let file = new_art_path(&std::env::temp_dir(), "aster_link_test", "cover", ext);
        save_linked_image(&file, &bytes, false).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn accepts_a_decodable_image_and_rejects_wrong_shape_and_truncation_before_writing() {
        let file = new_art_path(&std::env::temp_dir(), "aster_link_test", "cover", "png");
        let mut image = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(3, 2).write_to(&mut image, image::ImageFormat::Png).unwrap();
        let bytes = image.into_inner();
        assert!(save_linked_image(&file, &bytes, true).is_err());
        assert!(save_linked_image(&file, &bytes[..24], false).is_err());
        assert!(!file.exists());
        save_linked_image(&file, &bytes, false).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        std::fs::remove_file(file).unwrap();
    }
}

/// Shortcuts on the desktop and in the Start menu that aren't in the library yet.
#[tauri::command]
async fn app_suggestions(state: State<'_, AppState>) -> Result<Vec<pick::Suggestion>, String> {
    let known: Vec<String> = {
        let cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        cache
            .library
            .iter()
            .filter_map(|g| g.install_dir.clone())
            .chain(user.custom.iter().map(|c| c.path.clone()))
            .collect()
    };
    tauri::async_runtime::spawn_blocking(move || pick::suggestions(&known)).await.map_err(|e| e.to_string())
}

/// Marks an update as under way, right before the installer starts and closes Aster.
#[tauri::command]
fn begin_update(state: State<'_, AppState>, version: String) {
    update::begin(state.dir(), &version);
    log::info(&format!("installing update {version}"));
}

/// The update failed before the installer ran: copies opened from now on start up as usual.
#[tauri::command]
fn end_update(state: State<'_, AppState>) {
    update::end(state.dir());
}

/// The latest GitHub release of Aster, when it is newer than this copy (aster_update.rs).
#[tauri::command]
async fn aster_update_check(app: AppHandle) -> Result<aster_update::UpdateCheck, String> {
    aster_update::check(app.package_info().version.to_string()).await
}

/// Downloads and installs `release`, reporting one bar for both.
#[tauri::command]
async fn aster_update_install(app: AppHandle, release: aster_update::Release,
    events: tauri::ipc::Channel<aster_update::UpdateEvent>) -> Result<(), String> {
    aster_update::install(release, app.package_info().version.to_string(), events).await
}

/// Starts the updated Aster in the mode this one is in.
#[tauri::command]
fn aster_update_restart(app: AppHandle) -> Result<(), String> {
    aster_update::restart(&app)
}

/// The version being installed while an update is under way: Xbox mode opens its home app again
/// as soon as the updater or the installer closes it, and that copy waits instead of starting up.
#[tauri::command]
async fn update_in_progress(app: AppHandle) -> Option<String> {
    let own = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || update::in_progress(app.state::<AppState>().dir(), &own)).await.ok().flatten()
}

/// Apps "Add an app" can offer: the Start menu's, games and apps on the tab left out, then
/// sites. Kept, so adding takes an app from this list and nothing else.
#[tauri::command]
async fn app_choices(app: AppHandle) -> Result<Vec<apps::AppEntry>, String> {
    let handle = app.clone();
    let found = tauri::async_runtime::spawn_blocking(move || {
        let app = handle;
        let state = app.state::<AppState>();
        let (exclude, youtube_added) = {
            let cache = state.cache.lock().unwrap();
            let user = state.user.lock().unwrap();
            let games = cache.library.iter().filter(|g| !g.is_app());
            let exclude = apps::Exclude {
                taken: user.apps.iter().map(|a| a.target.clone()).collect(),
                game_dirs: games.clone().filter_map(|g| g.install_dir.clone()).collect(),
                game_names: games.map(|g| g.name.clone()).collect(),
            };
            (exclude, user.apps.iter().any(apps::is_youtube))
        };
        let icons = state.icons_dir();
        let mut found = apps::discover(&icons, &exclude, |entry| !youtube_added || !apps::is_youtube(entry));
        found.extend(
            apps::SITES
                .iter()
                .filter(|(_, url)| !(youtube_added && *url == apps::YOUTUBE) && !exclude.taken.iter().any(|t| t == url))
                .map(|(name, url)| apps::AppEntry { name: name.to_string(), kind: "site".into(), target: url.to_string(), ..Default::default() }),
        );
        let mut dirs: Vec<std::path::PathBuf> = found.iter().filter_map(|a| a.location.as_ref().map(Into::into)).collect();
        dirs.push(icons);
        allow_assets(&app, &dirs);
        *state.app_choices.lock().unwrap() = found.clone();
        found
    })
    .await
    .map_err(|e| e.to_string())?;
    // Andrea, 16 Dec: the websites in the list show their own icon. Fetched once from the site, then kept.
    let state = app.state::<AppState>();
    let dir = state.icons_dir();
    let mut found: Vec<apps::AppEntry> = found;
    let fetches: Vec<_> = found.iter().enumerate().filter(|(_, entry)| entry.kind == "site" && entry.icon.is_none())
        .map(|(index, entry)| {
            let (url, id, dir) = (entry.target.clone(), entry.id(), dir.clone());
            (index, tauri::async_runtime::spawn(async move {
                if let Some(icon) = apps::cached_site_icon(&dir, &id) { return Some(icon); }
                tokio::time::timeout(std::time::Duration::from_secs(4), apps::fetch_site_icon(&url, &dir, &id)).await.ok().flatten()
            }))
        }).collect();
    let mut fetched = false;
    for (index, task) in fetches {
        if let Ok(Some(icon)) = task.await { found[index].icon = Some(icon); fetched = true; }
    }
    if fetched {
        let mut choices = state.app_choices.lock().unwrap();
        for entry in choices.iter_mut() {
            if let Some(icon) = found.iter().find(|f| f.target == entry.target).and_then(|f| f.icon.clone()) { entry.icon.get_or_insert(icon); }
        }
    }
    Ok(found)
}

/// Puts an app from the last "Add an app" list on the Apps tab. A site gets its icon from the
/// site itself.
#[tauri::command]
async fn add_app(app: AppHandle, target: String) -> Result<Vec<Game>, String> {
    let state = app.state::<AppState>();
    let mut entry = state.app_choices.lock().unwrap().iter().find(|c| c.target == target).cloned().ok_or("That app isn't on the list any more")?;
    if entry.kind == "site" && entry.icon.is_none() {
        entry.icon = apps::fetch_site_icon(&entry.target, &state.icons_dir(), &entry.id()).await;
    }
    let game = apps::game_of(&entry, apps::edge().as_deref());
    if let Some(location) = &entry.location {
        allow_assets(&app, &[location.into()]);
    }
    log::info(&format!("app added: {} ({})", entry.name, entry.kind));
    {
        let mut user = state.user.lock().unwrap();
        user.dismissed_apps.retain(|t| *t != entry.target);
        if apps::is_youtube(&entry) { user.dismissed_apps.retain(|target| target != apps::YOUTUBE); }
        user.meta.entry(game.id.clone()).or_default().added_at = Some(now());
        if !user.apps.iter().any(|a| a.target == entry.target) {
            user.apps.push(entry);
        }
        state.save_user(&user);
    }
    {
        let mut cache = state.cache.lock().unwrap();
        cache.library.retain(|g| g.id != game.id);
        cache.library.push(game);
        state.save_cache(&cache);
    }
    Ok(snapshot(&state))
}

/// Puts a file the player picked on the Apps tab: an exe, a shortcut, a .url or a batch file.
/// Like a game added by hand, an exe gets its product name and a shortcut is followed through
/// the program it points at; the icon comes from that program.
#[tauri::command]
async fn add_app_file(app: AppHandle, path: String) -> Result<Vec<Game>, String> {
    let file = std::path::Path::new(&path);
    let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !file.is_file() || !["exe", "lnk", "url", "bat", "cmd"].contains(&ext.as_str()) {
        return Err("Pick a program, a shortcut or a batch file".into());
    }
    let state = app.state::<AppState>();
    if state.user.lock().unwrap().apps.iter().any(|a| a.target.eq_ignore_ascii_case(&path)) {
        return Err("That one is already in your apps".into());
    }
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_string()).ok_or("bad path")?;
    let icons = state.icons_dir();
    let mut entry = {
        let path = path.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let exe = if ext == "exe" { Some(path.clone()) } else if ext == "lnk" { pick::shortcut_target(&path).filter(|t| t.to_lowercase().ends_with(".exe")) } else { None };
            let name = exe.as_deref().filter(|_| ext == "exe").and_then(pick::product_name).unwrap_or(stem);
            let mut entry = apps::from_file(&path, name, exe);
            let out = icons.join(format!("{}.png", entry.id()));
            let source = entry.exe.clone().unwrap_or_else(|| path.clone());
            if icons::extract(&source, 0, &out) {
                entry.icon = Some(out.to_string_lossy().to_string());
            }
            entry
        })
        .await
        .map_err(|e| e.to_string())?
    };
    entry.name = entry.name.trim().to_string();
    let game = apps::game_of(&entry, None);
    log::info(&format!("app added from a file: {}", entry.name));
    {
        let mut user = state.user.lock().unwrap();
        user.meta.entry(game.id.clone()).or_default().added_at = Some(now());
        user.apps.push(entry);
        state.save_user(&user);
    }
    {
        let mut cache = state.cache.lock().unwrap();
        cache.library.retain(|g| g.id != game.id);
        cache.library.push(game);
        state.save_cache(&cache);
    }
    Ok(snapshot(&state))
}

fn exclude_removed_roms(settings: &mut Settings, roms: &std::collections::HashSet<String>) -> Result<(), String> {
    if roms.is_empty() { return Ok(()); }
    let aster = settings.aster.get_or_insert_with(|| serde_json::json!({})).as_object_mut().ok_or("Could not save changes")?;
    let emulation = aster.entry("emulation").or_insert_with(|| serde_json::json!({
        "graphics": "sharp", "widescreen": false, "crt": false, "roots": [],
    })).as_object_mut().ok_or("Could not save changes")?;
    let excluded = emulation.entry("excluded").or_insert_with(|| serde_json::json!([]))
        .as_array_mut().ok_or("Could not save changes")?;
    for rom in roms {
        if !excluded.iter().filter_map(serde_json::Value::as_str).any(|path| emulators::emulation_path_key(path) == *rom) {
            excluded.push(serde_json::Value::String(rom.clone()));
        }
    }
    Ok(())
}

/// `exclude`: the player removed it, so a later ROM refresh must not bring it back. A ROM whose file is
/// gone (automatic ROM folder update, Andrea E20) is not excluded: it comes back if the file returns.
pub(crate) fn remove_library_entry(state: &AppState, id: &str, prefix: &str, exclude: bool) -> Result<Vec<std::path::PathBuf>, String> {
    let source_id = id.strip_prefix(prefix).filter(|id| !id.is_empty()).ok_or("Game not found")?;
    let mut cache = state.cache.lock().unwrap();
    let mut user = state.user.lock().unwrap();
    let old_settings = user.settings.clone();
    let old_meta = user.meta.get(id).cloned();
    let old_dismissed = user.dismissed_apps.len();
    let mut old_apps = None;
    let mut old_custom = None;
    let mut roms = std::collections::HashSet::new();

    match prefix {
        "app:" => {
            let removed: Vec<_> = user.apps.iter().filter(|entry| entry.id() == source_id).cloned().collect();
            if removed.is_empty() { return Err("Game not found".into()); }
            old_apps = Some(user.apps.clone());
            user.apps.retain(|entry| entry.id() != source_id);
            for entry in removed {
                if apps::is_youtube(&entry) && !user.dismissed_apps.iter().any(|target| target == apps::YOUTUBE) {
                    user.dismissed_apps.push(apps::YOUTUBE.into());
                }
                if !user.dismissed_apps.iter().any(|target| target.eq_ignore_ascii_case(&entry.target)) {
                    user.dismissed_apps.push(entry.target);
                }
            }
        }
        "custom:" => {
            if !user.custom.iter().any(|entry| entry.id == source_id) { return Err("Game not found".into()); }
            let retained: Vec<_> = user.custom.iter().filter(|entry| entry.id != source_id).cloned().collect();
            let retained_roms: std::collections::HashSet<_> = retained.iter()
                .filter_map(|entry| entry.rom_path.as_deref()).map(emulators::emulation_path_key).collect();
            roms.extend(user.custom.iter().filter(|entry| entry.id == source_id)
                .filter_map(|entry| entry.rom_path.as_deref()).map(emulators::emulation_path_key)
                .filter(|rom| !retained_roms.contains(rom)));
            let mut settings = old_settings.clone();
            if exclude { exclude_removed_roms(&mut settings, &roms)?; }
            user.settings = settings;
            old_custom = Some(std::mem::replace(&mut user.custom, retained));
        }
        _ => return Err("Game not found".into()),
    }

    let media = replaced_media::remove_library_media(&mut user, &[id.to_owned()], &roms, state.dir());
    if let Err(error) = state.save_user_checked(&user) {
        user.settings = old_settings;
        user.dismissed_apps.truncate(old_dismissed);
        if let Some(meta) = old_meta { user.meta.insert(id.to_owned(), meta); }
        if let Some(apps) = old_apps { user.apps = apps; }
        if let Some(custom) = old_custom { user.custom = custom; }
        return Err(error);
    }

    if prefix == "custom:" {
        state.removed_custom_media.lock().unwrap().insert(source_id.to_owned());
    }
    cache.library.retain(|game| game.id != id);
    cache.art.remove(id);
    cache.covers.remove(id);
    state.save_cache(&cache);
    drop(cache);
    Ok(media)
}

async fn remove_library_entry_and_snapshot(app: AppHandle, id: String, prefix: &'static str) -> Result<Vec<Game>, String> {
    let _importing = if prefix == "custom:" { Some(emulators::IMPORTS.lock().await) } else { None };
    let download_app = app.clone();
    let (games, retired) = tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let retired = remove_library_entry(&state, &id, prefix, true)?;
        Ok::<_, String>((snapshot(&state), retired))
    }).await.map_err(|_| "Could not save changes")??;
    replaced_media::retire_library_media_after_downloads(download_app, retired);
    Ok(games)
}

/// Takes an app off the Apps tab for good: a known one doesn't come back by itself.
#[tauri::command]
async fn remove_app(app: AppHandle, id: String) -> Result<Vec<Game>, String> {
    remove_library_entry_and_snapshot(app, id, "app:").await
}

#[tauri::command]
async fn remove_custom_game(app: AppHandle, id: String) -> Result<Vec<Game>, String> {
    if let Some(source_id) = id.strip_prefix("custom:").filter(|source_id| linked_folders::managed_game(source_id)) {
        linked_folders::remove_game(app.clone(), source_id.to_owned()).await?;
        return Ok(snapshot(&app.state::<AppState>()));
    }
    remove_library_entry_and_snapshot(app, id, "custom:").await
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SteamStatus {
    /// Account signed in to the Steam client on this machine.
    user: Option<String>,
    connected: bool,
    // Opaque local generation. A displayed name cannot identify the player.
    revision: u32,
    owned: usize,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountsStatus {
    steam: SteamStatus,
    xbox_gamertag: Option<String>,
    /// Signed in before 1.1.1: one more sign-in lists the games bought and never started.
    xbox_sign_in_again: bool,
    discord_linked: bool,
}

pub(crate) fn accounts_snapshot(state: &AppState) -> AccountsStatus {
    let (owned, (connected, steam_id), revision, xbox_gamertag, discord_linked) = {
        let cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        let account = &user.accounts;
        let owned = cache.owned_steam.iter().filter(|g| !g.license_revoked).count();
        (owned, accounts::steam_identity(account), account.steam_revision,
            account.xbox_gamertag.clone(), account.discord_linked)
    };
    AccountsStatus {
        steam: SteamStatus {
            user: library::steam_user().filter(|(id, _)| !connected || steam_id == Some(*id)).map(|(_, name)| name),
            connected,
            revision,
            owned,
        },
        xbox_gamertag: Some(xbox_gamertag).filter(|g| !g.is_empty()),
        xbox_sign_in_again: { let user = state.user.lock().unwrap(); !user.accounts.xbox_refresh.is_empty() && user.accounts.xbox_client == 0 },
        discord_linked,
    }
}

#[tauri::command]
fn accounts_status(state: State<'_, AppState>) -> AccountsStatus {
    accounts_snapshot(&state)
}

/// Steam's own sign-in page; a temporary library error keeps the account connected.
#[tauri::command]
async fn steam_friend_activity(app: AppHandle, appid: u32) -> Result<(Vec<String>, Vec<String>), String> {
    accounts::steam_friend_activity(&app, appid).await
}

#[tauri::command]
async fn steam_friends(app: AppHandle) -> Result<Vec<accounts::SteamFriend>, String> {
    accounts::steam_friends(&app).await.inspect_err(|error|
        steam_update_client::chat::note("friends list", format!("Steam friends list: not read: {error}")))
}

#[tauri::command]
async fn steam_family_activity(app: AppHandle) -> Result<std::collections::HashMap<u32, Vec<String>>, String> {
    accounts::steam_family_activity(&app).await
}

#[tauri::command]
async fn steam_sign_in(app: AppHandle, state: State<'_, AppState>) -> Result<AccountsStatus, String> {
    accounts::steam_sign_in(&app).await?;
    Ok(accounts_snapshot(&state))
}

/// Steam sign-in by QR from the Steam app on the phone: one approval for the library reads
/// and for installs without the Steam window. Codes arrive as "steam-downloads-qr" events.
#[cfg(windows)]
#[tauri::command]
async fn steam_qr_sign_in(app: AppHandle, state: State<'_, AppState>) -> Result<AccountsStatus, String> {
    let account = aurelia_steam::sign_in_everywhere(&app).await?;
    accounts::steam_sign_in_as(&app, account).await?;
    Ok(accounts_snapshot(&state))
}

/// Microsoft's sign-in page in a Aster window; resolves once signed in to Xbox Live.
#[tauri::command]
async fn xbox_sign_in(app: AppHandle, state: State<'_, AppState>) -> Result<AccountsStatus, String> {
    accounts::xbox_sign_in(&app).await?;
    Ok(accounts_snapshot(&state))
}

#[tauri::command]
async fn disconnect_account(app: AppHandle, state: State<'_, AppState>, service: String) -> Result<AccountsStatus, String> {
    match service.as_str() {
        "steam" => accounts::steam_sign_out(&app).await?,
        "xbox" => {
            {
                let mut user = state.user.lock().unwrap();
                user.accounts.xbox_refresh.clear();
                user.accounts.xbox_client = 0;
                user.accounts.xbox_gamertag.clear();
                user.accounts.xbox_session = Default::default();
                state.save_user(&user);
            }
            let mut cache = state.cache.lock().unwrap();
            cache.owned_xbox.clear();
            cache.library.retain(|g| g.installed || g.source != "xbox");
            state.save_cache(&cache);
        }
        _ => {}
    }
    Ok(accounts_snapshot(&state))
}

#[tauri::command]
async fn open_game_bar_settings(app: AppHandle) -> Result<(), String> {
    launcher::open_game_bar_settings(app).await
}

/// Opens a web page in the default browser; only https, so the UI can't run programs.
#[tauri::command]
async fn open_url(app: AppHandle, url: String) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("Only https links can be opened".into());
    }
    launcher::open_external_window(app, url).await
}

#[tauri::command]
async fn launch_game(app: AppHandle, id: String, curtain_hold_ms: Option<u64>, curtain_min_ms: Option<u64>,
    hold: tauri::ipc::Channel<(String, u64)>) -> Result<Option<launcher::SkippedLaunch>, String> {
    if library::moving::is_moving(&id) { return Err(MOVING.into()); }
    // The animation is already running. A long sync spends its time, not the game's.
    let partner = partner_listing(&app.state::<AppState>(), &id);
    if let Some(listing) = partner {
        if let Some(target) = external_installs::game_pass_target(&listing) {
            log::info(&format!("game pass: publisher handoff for {} ({:?})", listing.id, listing.tags));
            launcher::open_external_window(app, target).await?;
            return Ok(None);
        }
    }
    let initial = find_game(&app.state::<AppState>(), &id).ok_or("Game not found — refresh the library")?;
    if initial.source == "steam" {
        steam_access::verify(&app.state::<AppState>())?;
        if initial.steam_license_revoked || initial.steam_family_copies > 0 {
            let copies = initial.steam_family_copies;
            let pool = initial.steam_family_pool_size;
            if let Some(appid) = initial.steam_app_id.filter(|&app| app != 0
                && initial.source_id == app.to_string() && initial.id == format!("steam:{app}")) {
                if initial.steam_license_revoked {
                    log::info(&format!("Steam family steam:{appid}: launch-blocked"));
                } else if initial.installed && (1..=5).contains(&copies) && copies == pool {
                    log::info(&format!("Steam family steam:{appid}: loan-launch copies={copies} pool={pool}"));
                }
            }
        }
        if initial.steam_license_revoked { return Err(steam_access::REVOKED.into()); }
        if !initial.installed { return Err("Install this game first".into()); }
    }
    // While Aster has Steam closed to put an update in, a Steam game waits instead of starting Steam.
    #[cfg(windows)]
    let _steam_launch = if initial.source == "steam" { Some(aurelia_library::launch_permit().await?) } else { None };
    #[cfg(windows)]
    let timing = (initial.installed && !initial.is_app()).then(|| launch_curtain::prepare(&id, curtain_hold_ms, curtain_min_ms));
    #[cfg(not(windows))]
    let _ = (curtain_min_ms, hold);
    #[cfg(windows)]
    if let (Some(ticket), Some(_)) = (timing.as_ref(), curtain_hold_ms) {
        ticket.watch_hold(hold);
    }
    // Saves changed only in the cloud come down first; a slow or failed sync never holds the game back.
    // When both copies changed the player chooses on the finestra d'avvio, and may go back instead.
    let _cloud_operation = if cloud_saves::applies(&initial) {
        let permit = cloud_saves::game_operation(&id).ok_or("Wait for cloud saves to finish")?;
        #[cfg(windows)]
        let current = || timing.as_ref().is_none_or(|ticket| ticket.current(&id));
        #[cfg(not(windows))]
        let current = || true;
        if cloud_saves::before_launch(&app, &initial, current).await == cloud_saves::Start::Cancel {
            return Ok(Some(launcher::SkippedLaunch::Superseded));
        }
        Some(permit)
    } else { None };
    // A Steam game: when Steam would ask which save stays, the player chooses here first and Steam's
    // window gets the same answer (save_conflict_steam.rs).
    #[cfg(windows)]
    if initial.source == "steam" {
        let current = || timing.as_ref().is_none_or(|ticket| ticket.current(&id));
        if save_conflict::before_steam_launch(&app, &initial, current).await == cloud_saves::Start::Cancel {
            return Ok(Some(launcher::SkippedLaunch::Superseded));
        }
    }
    let refresh = _cloud_operation.is_some();
    tauri::async_runtime::spawn_blocking(move || {
        let game = if refresh {
            find_game(&app.state::<AppState>(), &id).ok_or("Game not found — refresh the library")?
        } else { initial };
        #[cfg(windows)]
        let hdr = display_modes::game_hdr(&app, &game);
        #[cfg(windows)]
        let skipped = launcher::launch(&app, &game, curtain_hold_ms, timing)?;
        #[cfg(windows)]
        if skipped.is_none() {
            if let Some(restore) = hdr { restore.track(app.clone(), id.clone()); }
        }
        #[cfg(not(windows))]
        let skipped = launcher::launch(&app, &game, curtain_hold_ms)?;
        if skipped.is_none() && game.installed && game.source == "steam" { steam_install::observe_launch(&app, &id); }
        if game.is_app() { launcher::mark_app_used(&app, &id); }
        Ok(skipped)
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
fn dismiss_launch_curtain(id: String) {
    #[cfg(windows)]
    launch_curtain::dismiss(&id);
    #[cfg(not(windows))]
    let _ = id;
}

/// The launch screen's soundbite plays for this long: the curtain waits for it (Andrea, 11 Dec, E57).
#[tauri::command]
fn launch_curtain_soundbite(id: String, remaining_ms: Option<u64>) {
    #[cfg(windows)]
    // Unknown duration carries no deadline. Zero explicitly releases a stalled soundbite.
    if let Some(ms) = remaining_ms { launch_curtain::soundbite(&id, ms); }
    #[cfg(not(windows))]
    let _ = (id, remaining_ms);
}

#[tauri::command]
async fn switch_to_game(app: AppHandle, id: String) -> bool {
    #[cfg(windows)]
    if !guide::resume_after_release(&app, &id).await { return false; }
    tauri::async_runtime::spawn_blocking(move || {
        let switched = launcher::switch_to(&app, &id);
        if switched { launcher::mark_app_used(&app, &id); }
        switched
    }).await.unwrap_or(false)
}

/// An app Aster shows itself (YouTube's TV page) opens without launch_game: its use is saved here, so it
/// leads the Apps shelf after the next library read and after a restart too.
#[tauri::command]
async fn app_opened_in_aster(app: AppHandle, id: String) {
    let _ = tauri::async_runtime::spawn_blocking(move || launcher::mark_app_used(&app, &id)).await;
}

#[tauri::command]
async fn close_game(app: AppHandle, id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || launcher::close(&app, &id)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn running_games(state: State<'_, AppState>) -> Vec<launcher::Running> {
    state.running.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether an app's window is in front, which keeps the pad away from Aster behind it.
#[tauri::command]
fn app_in_front() -> bool {
    launcher::app_in_front()
}

#[tauri::command]
async fn game_folder_available(app: AppHandle, id: String) -> bool {
    tauri::async_runtime::spawn_blocking(move || {
        find_game(&app.state::<AppState>(), &id).as_ref().and_then(game_folder).is_some()
    }).await.unwrap_or(false)
}

fn game_folder(game: &Game) -> Option<String> {
    if game.is_app() { return apps::local_folder(game); }
    game.install_dir.clone().or_else(|| emulated_rom_folder(game))
}

/// An emulated game has no install folder: «Browse local files» opens the folder of its game file (Andrea:
/// the ROM file belongs in Properties, under «Fix association», like a PC game's files).
fn emulated_rom_folder(game: &Game) -> Option<String> {
    if game.source != "custom" || !game.source_id.starts_with("emu-") { return None; }
    let model::Launch::Exe { args, .. } = &game.launch else { return None };
    args.iter().rev().map(std::path::Path::new).find(|path| path.is_file())
        .and_then(|path| path.parent()).map(|folder| folder.to_string_lossy().into_owned())
}

#[tauri::command]
async fn open_game_folder(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    let game = find_game(&state, &id).ok_or("Install folder unknown")?;
    let dir = tauri::async_runtime::spawn_blocking(move || game_folder(&game)).await
        .map_err(|error| error.to_string())?.ok_or("Install folder unknown")?;
    launcher::open_folder(app, dir).await
}

/// Lets the UI report what only it can see, such as artwork that failed to load.
#[tauri::command]
fn client_log(level: String, message: String) {
    log::client_message(&level, &message);
}

#[tauri::command]
fn power_status() -> system::Power {
    system::power()
}

#[tauri::command]
async fn quick_status() -> system::Quick {
    tauri::async_runtime::spawn_blocking(system::quick).await.unwrap_or_default()
}

#[tauri::command]
async fn set_volume(level: u8, endpoint_id: Option<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || audio_devices::set_level(audio_devices::Kind::Output, level, endpoint_id.as_deref()))
        .await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn audio_endpoints() -> Result<audio_devices::Endpoints, String> {
    tauri::async_runtime::spawn_blocking(audio_devices::endpoints).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_audio_endpoint(kind: audio_devices::Kind, id: String) -> Result<audio_devices::Endpoints, String> {
    tauri::async_runtime::spawn_blocking(move || audio_devices::select(kind, &id)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_microphone_volume(level: u8, endpoint_id: Option<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || audio_devices::set_level(audio_devices::Kind::Input, level, endpoint_id.as_deref()))
        .await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn game_audio_level(id: String) -> Result<Option<audio_devices::GameLevel>, String> {
    #[cfg(windows)]
    return tauri::async_runtime::spawn_blocking(move || {
        audio_devices::game_level(&launcher::game_audio_processes(&id),
            |process| launcher::current_game_audio_process(&id, process), None)
    }).await.map_err(|e| e.to_string())?;
    #[cfg(not(windows))]
    { let _ = id; Ok(None) }
}

#[tauri::command]
async fn set_game_audio_level(id: String, token: String, level: u8) -> Result<audio_devices::GameLevel, String> {
    #[cfg(windows)]
    return tauri::async_runtime::spawn_blocking(move || {
        audio_devices::game_level(&launcher::game_audio_processes(&id),
            |process| launcher::current_game_audio_process(&id, process), Some((&token, level)))?
            .ok_or_else(|| audio_devices::SESSION_MOVED.to_owned())
    }).await.map_err(|e| e.to_string())?;
    #[cfg(not(windows))]
    { let _ = (id, token, level); Err(audio_devices::SESSION_MOVED.into()) }
}

#[tauri::command]
async fn set_brightness(level: u8) -> Result<u8, String> {
    tauri::async_runtime::spawn_blocking(move || system::set_brightness(level)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn full_screen_mode() -> Value {
    serde_json::json!({ "active": gaming_mode::active(), "canSwitch": true })
}

#[tauri::command]
async fn power_action(app: AppHandle, action: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || dispatch_power_action(&app, &action))
        .await.map_err(|error| error.to_string())?
}

fn dispatch_power_action(app: &AppHandle, action: &str) -> Result<(), String> {
    #[cfg(windows)]
    if matches!(action, "quit" | "quit_to_desktop") {
        youtube_music::pause_if_open(app);
        if let Some(spotify) = app.try_state::<spotify_connect::SpotifyConnect>() { let _ = spotify.media(Some("pause"), false); }
    }
    system::action(app, action)
}

fn isolated_data_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("ASTER_DATA_DIR").map(std::path::PathBuf::from).filter(|path| path.is_absolute())
}

/// Aster's folders for this session, after moving earlier versions' folders into the single root
/// when they're still around. Returns what happened, for the log (which lives in those folders).
fn data_folders(app: &AppHandle) -> Result<(paths::Paths, Vec<String>), Box<dyn std::error::Error>> {
    let mut notes = Vec::new();
    // A test session with its own folder: nothing to move, nothing shared with the real one.
    if let Some(dir) = isolated_data_dir() {
        return Ok((paths::Paths::isolated(&dir), notes));
    }
    let root = app.path().local_data_dir()?.join(paths::ROOT_NAME);
    let (roaming, local) = (app.path().app_data_dir()?, app.path().app_local_data_dir()?);
    // The log starts first, so whatever happens while the data moves is written down as it happens.
    if std::fs::create_dir_all(root.join("Logs")).is_ok() {
        log::init(&root.join("Logs"), &app.package_info().version.to_string());
    }
    let mut keep = |note: String| { log::info(&note); notes.push(note); };
    let had_record = root.join("migration.json").exists();
    let outcome = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| migrate::run(&root, &roaming, &local, &mut keep))) {
        Ok(outcome) => outcome,
        Err(_) if had_record || root.join("migration.json").exists() => {
            keep("data folder: the move stopped with an error, starting with what's already in place".into());
            migrate::Outcome::AlreadyDone
        }
        Err(_) => migrate::Outcome::Postponed("the move stopped with an error".into()),
    };
    if let migrate::Outcome::Postponed(reason) = &outcome {
        keep(format!("data folder: still using the old folders this time ({reason})"));
        drop(keep);
        return Ok((paths::Paths::legacy(&roaming, &local), notes));
    }
    if let migrate::Outcome::Moved(count) = outcome {
        keep(format!("data folder: {count} items moved to {}", root.display()));
    }
    migrate::mark_root(&root);
    // Folders of earlier test builds (same identifier plus a suffix): kept, under Legacy.
    let identifier = app.config().identifier.clone();
    let mut leftovers = Vec::new();
    for (base, side) in [(roaming.parent(), "Roaming"), (local.parent(), "Local")] {
        let Some(entries) = base.and_then(|b| std::fs::read_dir(b).ok()) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.len() > identifier.len() + 1 && name.starts_with(&format!("{identifier}.")) {
                leftovers.push((entry.path(), format!("{name} ({side})")));
            }
        }
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| migrate::sweep_leftovers(&root, &leftovers, &mut keep)));
    drop(keep);
    Ok((paths::Paths::unified(&root, Some(&roaming)), notes))
}

/// The main window, made here rather than from tauri.conf.json so its WebView2 profile lives in
/// Aster's folder; the same options as the config otherwise.
fn main_window(app: &AppHandle, folders: &paths::Paths, gaming_boot: bool) -> Result<(), Box<dyn std::error::Error>> {
    let config = app.config().app.windows.iter().find(|window| window.label == "main")
        .cloned().ok_or("main window missing from tauri.conf.json")?;
    let mut builder = tauri::WebviewWindowBuilder::from_config(app, &config)?
        .data_directory(folders.main_webview().to_path_buf());
    #[cfg(windows)]
    {
        let opener = app.clone();
        builder = builder.on_new_window(move |url, features| guide::panel_popup(&opener, url, features));
    }
    // Paths the page kept in localStorage follow the move, once.
    if let Some(script) = folders.root().and_then(migrate::local_storage_script) {
        builder = builder.initialization_script(&script);
    }
    if gaming_boot {
        builder = builder.initialization_script("window.__ASTER_GAMING_BOOT__ = true;");
        #[cfg(windows)]
        if shell_ready::pending() {
            builder = builder.initialization_script("window.__ASTER_SHELL_BOOTSTRAP__ = true;");
        }
    }
    builder.build()?;
    Ok(())
}

/// The commands of the page, each one named to the main thread's watch while it runs.
fn named_commands<R: tauri::Runtime>(
    commands: impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        let _running = crash_watch::Running::start(invoke.message.command());
        commands(invoke)
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(windows)]
    shell_ready::begin();
    let existing_desktop_request = std::env::args_os().nth(1).is_some_and(|arg| arg == shell_mode::REQUEST_DESKTOP);
    startup_trace::begin();
    // As gamescope does: an SDL game or emulator started by Aster keeps its window when it loses focus
    // (to the Control Center, say) instead of minimizing itself. Children inherit it; Aster's own SDL reads pads only.
    std::env::set_var("SDL_VIDEO_MINIMIZE_ON_FOCUS_LOSS", "0");
    // Before the first spawn (WebView2 included): no "app starting" cursor for Aster's processes.
    #[cfg(windows)]
    if !existing_desktop_request { launch_feedback::install(); }
    let context = tauri::generate_context!();
    let isolated_qa = isolated_data_dir().is_some()
        && std::env::args_os().any(|arg| arg == "--isolated-qa");
    let mut builder = tauri::Builder::default();
    // Must come first for the installed profile. A disposable data directory lets a QA session run
    // alongside the installed app without sending arguments to it or opening its WebView profile.
    if !isolated_qa {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if args.iter().any(|arg| arg == shell_mode::FROM_LAUNCHER) { return; }
            if args.get(1).is_some_and(|arg| arg == shell_mode::REQUEST_DESKTOP) {
                if args.len() == 3 && args[2].parse::<u32>().ok() == Some(std::process::id()) {
                    gaming_mode::request_native_desktop(app);
                }
                return;
            }
            // `aster.exe --window-manager` / `--control-center`: what holding or pressing Home does,
            // for a shortcut, a streaming host's menu or a remote.
            let panel = args.iter().find_map(|arg| match arg.as_str() {
                "--window-manager" => Some(true),
                "--control-center" => Some(false),
                _ => None,
            });
            if let Some(dashboard) = panel {
                #[cfg(windows)]
                guide::open_panel(app, dashboard);
                #[cfg(not(windows))]
                let _ = dashboard;
            } else if let Some(enabled) = gaming_mode::requested(args) {
                gaming_mode::second_launch(app, enabled);
            } else { launcher::to_front(app); }
        }));
    }
    if existing_desktop_request {
        // The single-instance plugin delivers the request during build. With no matching instance
        // there is nothing to restore, so skip the normal setup and do not create Aster's window.
        let _ = builder.build(context);
        return;
    }
    builder.plugin(tauri::plugin::Builder::<_, ()>::new("news-video")
            .js_init_script_on_all_frames(include_str!("news_video_frame.js")).build())
        // Publishers' own video players in the news reader: started with a click at their centre.
        .plugin(tauri::plugin::Builder::<_, ()>::new("news-player")
            .js_init_script_on_all_frames(include_str!("news_player_frame.js")).build())
        // Aster's pointer on its native windows and in external pages/frames of its WebViews.
        .plugin(native_cursor::plugin())
        .plugin(tauri_plugin_libmpv::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .plugin(tauri_plugin_process::init())
        .register_asynchronous_uri_scheme_protocol("cinema-media", |context, request, responder| {
            if context.webview_label() != "main" {
                let response = tauri::http::Response::builder().status(403).body(Vec::<u8>::new())
                    .expect("valid media response");
                return responder.respond(response);
            }
            let app = context.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let downloads = app.state::<cinema_torrent::CinemaDownloads>();
                responder.respond(cinema_media::respond(&downloads, request).await);
            });
        })
        // Downscaled local artwork, made off the UI thread and cached on disk (art_thumbs.rs).
        .register_asynchronous_uri_scheme_protocol("aster-thumb", |context, request, responder| {
            art_thumbs::handle(context, request, responder)
        })
        .on_page_load(|webview, payload| {
            if webview.label() != "main" || payload.url().as_str() == "about:blank" { return; }
            match payload.event() {
                tauri::webview::PageLoadEvent::Started => {
                    #[cfg(windows)]
                    steam_awake::activity(webview.app_handle(), false);
                    startup_trace::mark("webview-page-started");
                }
                tauri::webview::PageLoadEvent::Finished => startup_trace::mark("webview-page-finished"),
            }
        })
        .setup(move |app| {
            startup_trace::mark("setup-enter");
            // Everything Aster keeps lives in one folder (paths.rs); earlier versions' folders move
            // there once (migrate.rs), before any window or file is opened.
            std::panic::set_hook(Box::new(|info| log::write("PANIC", &info.to_string())));
            let (folders, notes) = data_folders(app.handle())?;
            for dir in [folders.data(), folders.logs()] { std::fs::create_dir_all(dir)?; }
            paths::init(folders.clone());
            if !log::ready() {
                log::init(folders.logs(), &app.package_info().version.to_string());
                for note in notes { log::info(&note); }
            }
            diagnostics::journal::open(folders.logs());
            startup_trace::mark("data-folders-ready");
            // Request 106: Aster's own sounds for devices coming and going, while it runs.
            #[cfg(windows)]
            { let data = folders.data().to_path_buf(); std::thread::spawn(move || device_sounds::start(&data)); }
            let startup_mode = gaming_mode::startup_mode(folders.data());
            main_window(app.handle(), &folders, startup_mode && shell_mode::launched_as_shell())?;
            crash_watch::install(app.handle());
            ubisoft_direct::init(app.handle());
            #[cfg(windows)]
            if let Some(view) = app.get_webview("main") { site_viewer::identify_youtube_embeds(&view); }
            let dir = folders.data().to_path_buf();
            startup_trace::log_ready();
            startup_trace::mark("log-ready");
            #[cfg(windows)]
            launch_feedback::log_status();
            #[cfg(windows)]
            log::record_hardware();
            #[cfg(windows)]
            window_log::start();
            let state = AppState::load(dir);
            startup_trace::mark("state-loaded");
            install_default_apps(&state);
            custom_game_location::restore_launch_paths(&state);
            {
                let mut cache = state.cache.lock().unwrap();
                let user = state.user.lock().unwrap();
                linked_folders::refresh_cache(&user, &mut cache);
            }
            startup_trace::mark("library-cache-ready");
            let mut dirs = state.cache.lock().unwrap().asset_dirs.clone();
            dirs.push(state.art_dir());
            dirs.push(state.icons_dir());
            dirs.push(state.dir().join("game-themes"));
            dirs.push(folders.cache().join("emulation").join("artwork"));
            // RPCS3 trophy pictures, copied there from the emulator's profile (rpcs3_trophies.rs).
            dirs.push(rpcs3_trophies::icon_cache());
            let customs: Vec<_> = linked_folders::visible_custom(&state.user.lock().unwrap())
                .filter_map(|c| std::path::Path::new(&c.path).parent().map(|p| p.to_path_buf())).collect();
            let cinema_downloads = cinema_torrent::CinemaDownloads::new(state.dir());
            cinema_downloads.attach_notifications(app.handle());
            {
                let user = state.user.lock().unwrap();
                let profile = user.settings.aster.as_ref().and_then(|settings| settings.get("cinemaTorrentProfile")).and_then(Value::as_str);
                cinema_downloads.set_speed_profile(profile);
            }
            app.manage(cinema_downloads.clone());
            app.manage(cinema_transcode::CinemaTranscodes::default());
            cinema_downloads.recover_pending();
            #[cfg(windows)]
            {
                configure_spotify_audio(&state);
                let spotify = spotify_connect::SpotifyConnect::new(state.dir().to_path_buf()).with_app(app.handle().clone());
                spotify.restore();
                app.manage(spotify);
                app.manage(spotify_profile::SpotifyProfile::new(state.dir()));
            }
            app.manage(youtube_music::YouTubeMusic::new(app.handle().clone(), state.dir()));
            app.manage(state);
            store::write_cache_in_background(app.handle());
            #[cfg(windows)]
            display_modes::apply_destination(app.handle(), true);
            // E92, after Aster's data is in place (called before it, R145 stopped at every start).
            achievement_links::auto_link_rpcs3(app.handle().clone());
            std::thread::spawn(emulator_portable::migrate_retroarch_audio);
            std::thread::spawn(audio_devices::audio_control_refresh);
            controller_drivers::log_at_startup();
            if !isolated_qa { volume_watch::start(app.handle().clone()); }
            if !isolated_qa { audio_devices::watch_devices(app.handle().clone()); }
            art_shrink::start();
            if !isolated_qa { art_cleanup::start(app.handle().clone()); }
            if !isolated_qa { playtime_sync::start(app.handle()); }
            startup_trace::mark("services-ready");
            #[cfg(windows)]
            fullscreen_layout::install(app.handle());
            startup_trace::mark("gaming-mode-start");
            gaming_mode::start(app.handle(), startup_mode).map_err(std::io::Error::other)?;
            #[cfg(windows)]
            if shell_ready::pending() {
                if let Some(window) = app.get_window("main") {
                    shell_ready::attach_window(window);
                }
            }
            #[cfg(windows)]
            steam_awake::watch(app.handle());
            // Updates with Aurelia's Steam session; never in an isolated copy, which must not touch Steam.
            #[cfg(windows)]
            if !isolated_qa { aurelia_library::start(app.handle().clone()); }
            app.manage(aster_services::MusicCoverScope::default());
            app.manage(stremio_account::StremioLink::default());
            allow_assets(app.handle(), &dirs);
            allow_assets(app.handle(), &customs);
            launcher::spawn_tracker(app.handle().clone());
            launcher::watch_front(app.handle());
            system::watch_sleep(app.handle());
            linked_folders::watch(app.handle().clone());
            library::watch::start(app.handle().clone());
            emulator_portable::update_in_background(app.handle().clone());
            dualsense_support::watch(app.handle().clone());
            emulators::xbased_setup::migrate_in_background(app.handle().clone());
            widescreen_patches::refresh_in_background(app.handle().clone());
            bios_folder::watch(app.handle().clone());
            #[cfg(windows)]
            if !isolated_qa { panel_hold::start(app.handle()); }
            if !isolated_qa { guide::start(app.handle().clone()); }
            lossless_scaling::start_debug_hud();
            // A task left by an earlier version in a folder ordinary programs can write to goes at
            // the next start, when Windows lets this account remove it; it is never used meanwhile.
            #[cfg(windows)]
            if !isolated_qa {
                let _ = std::thread::Builder::new().name("setup-task-check".into()).spawn(setup_pad::retire_loose_task);
            }
            startup_trace::mark("setup-complete");
            Ok(())
        })
        .invoke_handler(named_commands(tauri::generate_handler![
            music_exclusive::music_local_started,
            music_exclusive::music_preview_gain,
            guide::guide_native_ready,
            guide::guide_pad_family,
            guide::guide_pad_model,
            guide::guide_pad_state,
            guide::pad_light,
            native_cursor::hide_pointer_for_pad,
            guide::pad_haptic,
            guide::pad_power_off,
            guide::pad_can_power_off,
            network::network_status,
            network::network_details,
            network::network_wifi,
            network::network_nearby,
            network::network_join,
            network::network_password,
            network::network_connect,
            network::network_disconnect,
            network::network_forget,
            network::network_auto_connect,
            network::network_random_address,
            network::network_metered,
            network::network_private,
            network::network_address,
            network::network_location_settings,
            devices::devices_controllers,
            devices::devices_bluetooth_scan,
            devices::devices_bluetooth_scan_stop,
            devices::devices_bluetooth_pair,
            devices::devices_bluetooth_unpair,
            devices::devices_bluetooth_pin,
            guide::guide_set_input_available,
            motion::set_interface_motion,
            window_dashboard::dashboard_windows,
            window_dashboard::dashboard_window_icon,
            window_dashboard::dashboard_action,
            window_dashboard::dashboard_release,
            window_previews::dashboard_previews,
            window_previews::dashboard_preview_expand,
            window_previews::dashboard_previews_clear,
            window_previews::dashboard_capture_aster,
            shell_mode::shell_mode_status,
            shell_mode::shell_mode_set,
            guide::guide_present,
            guide::commands::guide_restore,
            guide::guide_detached_requested,
            guide::guide_show_main,
            guide::guide_open_panel,
            runtime_icon::set_aster_window_icon,
            external_stores::external_store_status,
            external_stores::link_gog_galaxy,
            external_stores::link_ubisoft_account,
            external_stores::ubisoft_sign_out,
            ubisoft_verify_game,
            ubisoft_can_verify,
            external_stores::link_amazon_library,
            external_stores::link_store_catalog,
            ea_library::scan_installed_ea_games,
            external_installs::open_ea_library,
            external_stores::link_epic_library,
            amazon_client::amazon_games_client_available,
            artwork_account::open_artwork_account,
            artwork_account::close_artwork_account,
            amazon_games::signin::amazon_login_cancel,
            amazon_client::open_amazon_games_client,
            external_stores::external_store_begin,
            external_stores::external_store_finish,
            external_stores::external_store_disconnect,
            external_stores::external_store_sync,
            stremio_account::stremio_link_begin,
            stremio_account::stremio_link_poll,
            stremio_account::stremio_link_cancel,
            stremio_account::stremio_account_status,
            stremio_account::stremio_account_logout,
            stremio_account::stremio_account_addons,
            stremio_account::stremio_account_resource,
            stremio_account::cinema_account_library,
            cinema_torrent::cinema_library_poster,
            stremio_account::cinema_account_library_set,
            stremio_account::cinema_account_progress,
            cinema_extras::cinema_title_cache,
            cinema_extras::cinema_title_extras,
            cinema_extras::cinema_person_cache,
            cinema_extras::cinema_person_titles,
            cinema_extras::cinema_named_people,
            cinema_torrent::cinema_torrent_enqueue,
            cinema_torrent::cinema_torrent_jobs,
            #[cfg(windows)]
            cinema_torrent::cinema_mpv_target,
            cinema_torrent::cinema_torrent_telemetry,
            cinema_torrent::cinema_torrent_relocate,
            cinema_transcode::cinema_transcode_reserve,
            cinema_transcode::cinema_transcode_start,
            cinema_transcode::cinema_probe_audio,
            cinema_transcode::cinema_extract_subtitle,
            cinema_transcode::cinema_bitmap_subtitles,
            cinema_transcode::cinema_transcode_read,
            cinema_transcode::cinema_transcode_stop,
            #[cfg(windows)]
            external_keyboard::external_keyboard_session,
            #[cfg(windows)]
            external_keyboard::external_keyboard_key,
            #[cfg(windows)]
            external_keyboard::external_keyboard_close,
            notice_overlay::notice_overlay_show,
            notice_overlay::notice_overlay_pending,
            notice_overlay::notice_overlay_extend,
            notice_overlay::notice_overlay_call,
            notice_overlay::notice_overlay_rendered,
            notice_overlay::notice_overlay_choose,
            app_hints::app_hints_state,
            cinema_torrent::cinema_torrent_action,
            aster_services::music_library,
            aster_services::music_library_check,
            aster_services::music_playlists::music_playlists,
            aster_services::cancel_music_scan,
            aster_services::music_file,
            aster_services::music_cover,
            aster_services::music_lyrics,
            music_portraits::music_artist_bio,
            music_portraits::music_album_about,
            music_portraits::artist_artwork::artist_artwork_search,
            music_portraits::artist_artwork::artist_artwork_download,
            youtube_music::youtube_music_start,
            youtube_music::youtube_music_status,
            youtube_music::youtube_music_cancel,
            youtube_music::youtube_music_disconnect,
            youtube_music::youtube_music_consent,
            youtube_music::youtube_music_browse,
            youtube_music::youtube_music_partial,
            youtube_music::youtube_music_open,
            youtube_music::youtube_music_player,
            youtube_music::youtube_music_queue,
            youtube_tool::youtube_tool_status,
            youtube_tool::update_youtube_tool,
            youtube_audio::search_youtube_audio,
            youtube_audio::resolve_youtube_audio,
            youtube_audio::warm_youtube_audio,
            youtube_audio::download_youtube_audio,
            youtube_audio::cancel_youtube_audio,
            replaced_media::remove_game_theme_downloads,
            replaced_media::remove_game_soundbite_downloads,
            artwork_providers::search_curtain_soundbites,
            curtain_sound::download_curtain_soundbite,
            curtain_sound::cancel_curtain_soundbite,
            curtain_sound::import_curtain_soundbite,
            curtain_background::save_curtain_background,
            aster_services::aster_public_data,
            aster_services::aster_public_document,
            news_article::news_article_page,
            aster_services::aster_weather,
            aster_services::aster_media_session,
            aster_services::other_media_playing,
            aster_services::open_aster_connect,
            #[cfg(windows)]
            spotify_connect_service::spotify_connect_status,
            #[cfg(windows)]
            spotify_connect_service::spotify_connect_prepare,
            #[cfg(windows)]
            spotify_web::spotify_web_status,
            spotify_web::spotify_web_disconnect,
            spotify_web::spotify_web_catalog,
            spotify_web::spotify_card_art,
            spotify_connect_service::spotify_connect_pair,
            #[cfg(windows)]
            spotify_connect_service::spotify_connect_network_settings,
            #[cfg(windows)]
            spotify_connect_service::spotify_connect_cancel,
            #[cfg(windows)]
            spotify_connect_service::spotify_connect_disconnect,
            #[cfg(windows)]
            spotify_connect_service::spotify_connect_media,
            #[cfg(windows)]
            spotify_connect_service::spotify_connect_levels,
            spotify_connect_service::spotify_connect_beats,
            #[cfg(windows)]
            provider_visuals::provider_visual_levels,
            #[cfg(windows)]
            spotify_connect_service::spotify_connect_recent,
            #[cfg(windows)]
            spotify_connect_service::spotify_connect_replay,
            #[cfg(windows)]
            spotify_connect_service::spotify_connect_play_catalog,
            #[cfg(windows)]
            spotify_connect_service::spotify_connect_player,
            spotify_connect_service::spotify_connect_quality,
            #[cfg(windows)]
            spotify_connect_service::spotify_connect_queue,
            #[cfg(windows)]
            spotify_profile::spotify_profile_status,
            #[cfg(windows)]
            spotify_profile::spotify_profile_link,
            #[cfg(windows)]
            spotify_profile::spotify_profile_unlink,
            #[cfg(windows)]
            spotify_profile::spotify_profile_browse,
            #[cfg(windows)]
            spotify_profile::spotify_profile_home,
            get_library,
            record_game_install,
            resolve_art,
            measure_sizes,
            get_details,
            video_posters::game_video_poster,
            search_game_associations,
            get_game_association,
            set_game_association,
            prepare_linked_game_art,
            windows_update::windows_update_status,
            windows_update::windows_update_open,
            open_game_bar_settings,
            windows_update::windows_update_install,
            windows_update::windows_update_progress,
            controller_drivers::controller_drivers_status,
            controller_drivers::controller_driver_install,
            windows_update::amd_driver_available,
            windows_update::amd_driver_inventory,
            site_viewer::open_youtube_site,
            site_viewer::resize_youtube_site,
            site_viewer::close_youtube_site,
            site_viewer::set_youtube_site_visible,
            site_viewer::youtube_site_action,
            get_achievements,
            get_cached_achievements,
            get_epic_achievement_catalog,
            playnite_catalog::choose_success_story_profile,
            achievement_links::achievement_link_status,
            achievement_links::set_rpcs3_trophy_folder,
            achievement_links::set_retro_game,
            achievement_links::link_retro_achievements,
            emulators::emulator_install,
            emulators::emulator_discover,
            emulation_scan::emulation_catalog,
            emulation_scan::create_emulation_library,
            emulation_scan::emulation_scan_catalog,
            emulation_metadata::emulation_metadata_search,
            emulation_review_artwork::emulation_association_metadata,
            emulation_review_artwork::emulation_square_example,
            emulation_cover_aspect::emulation_cover_aspects,
            emulators::emulation_set_game_association,
            emulators::refresh_emulation_library,
            emulators::remove_emulation_library,
            emulation_scan::emulation_inspect_rom,
            emulation_scan::emulation_cancel_scan,
            emulators::emulator_scan,
            emulators::emulator_import,
            emulators::emulated_game_settings,
            emulators::save_emulated_game_settings,
            emulators::emulated_game_graphics,
            emulators::emulation_textures::emulation_texture_pack,
            emulators::emulation_textures::game_enhancements::emulation_game_enhancements,
            emulators::emulation_textures::game_enhancements::emulation_game_enhancement_toggle,
            emulators::emulation_textures::game_enhancements::emulation_add_gecko,
            emulators::emulation_textures::emulation_texture_library,
            emulators::emulation_textures::emulation_texture_install,
            emulators::emulation_textures::emulation_texture_cancel,
            emulators::emulation_textures::emulation_texture_choices,
            emulators::emulation_textures::emulation_texture_open,
            emulators::emulation_textures::emulation_texture_remove,
            emulators::emulator_profile_graphics,
            emulators::native_settings::emulator_native_settings,
            emulators::native_settings::save_emulator_native_setting,
            emulators::native_settings::reset_emulator_native_settings,
            emulators::native_settings::emulator_game_settings,
            emulators::native_settings::save_emulator_game_setting,
            emulators::save_emulated_game_graphics,
            emulator_bios::check_emulator_bios,
            emulator_bios::import_emulator_bios,
            bios_folder::bios_folder_location,
            bios_folder::bios_folder_sweep,
            emulators::xbased_setup::xbox_saves_note,
            emulators::xbased_setup::xbox_saves_note_read,
            cloud_saves::qa_epic_cloud_observe,
            cloud_saves::cloud_saves_available,
            cloud_saves::sync_cloud_saves,
            save_conflict::save_conflict_pending,
            save_conflict::save_conflict_answer,
            save_conflict::steam_local_saves,
            save_conflict::keep_steam_local_saves,
            save_conflict::prepare_steam_cloud_saves,
            save_conflict::keep_steam_cloud_saves,
            save_conflict::steam_save_choice,
            save_conflict::steam_save_chosen,
            bios_folder::bios_folder_open,
            widescreen_patches::widescreen_patches_download,
            emulator_portable::emulator_update_cancel,
            emulator_bios::open_emulator_setup,
            emulator_bios::open_emulator_folder,
            emulator_maintenance::emulator_check_update,
            emulator_maintenance::emulator_update,
            set_flag,
            get_settings,
            save_settings,
            aster_backup::create_aster_backup,
            aster_backup::inspect_aster_backup,
            aster_backup::restore_aster_backup,
            aster_backup::find_aster_backup,
            diagnostics::export_aster_diagnostics,
            playtime::game_playtime,
            scan_game_folder,
            import_game_folder,
            linked_folders::list_linked_game_folders,
            linked_folders::link_game_folder,
            linked_folders::preview_linked_game_folder,
            linked_folders::apply_linked_game_folder,
            linked_folders::sync_linked_game_folders,
            linked_folders::unlink_game_folder,
            linked_folders::set_linked_game_folder_exclusion,
            add_custom_game,
            custom_game_location::get_custom_game_location,
            custom_game_location::set_custom_game_location,
            custom_game_location::get_game_executable,
            rename_game,
            set_sort_name,
            set_game_tag,
            rename_custom_game,
            list_dir,
            image_preview,
            setup_pad::setup_pad_permission_needed,
            setup_pad::setup_pad_permission_grant,
            pick::create_folder,
            art_choices,
            prepare_review_artwork,
            prepare_art_thumbs,
            hero_art::hero_crop,
            cover_cache::refresh_cover_batch,
            cover_cache::cancel_cover_batch,
            artwork_providers::artwork_provider_choices,
            discord_account::discord_open_login,
            discord_account::discord_workspace_panel,
            discord_account::discord_widget,
            art::discord_game_art,
            discord_account::discord_conversation,
            discord_account::discord_api,
            discord_account::discord_workspace_input,
            discord_account::discord_web_account,
            webview_memory::discord_memory,
            artwork_providers::artwork_provider_games,
            artwork_providers::artwork_provider_keys,
            artwork_providers::set_artwork_provider_key,
            set_art,
            set_art_forced,
            save_gaming_splash_logo,
            gamepass_catalog,
            install_game,
            managed_available_updates,
            start_managed_update,
            store_install_options,
            install_program_folder,
            game_language::game_languages,
            game_language::set_game_language,
            game_language::gog_dlcs,
            game_language::gog_install_dlc,
            steam_dlc::steam_dlcs,
            steam_dlc::steam_install_dlc,
            epic_dlc::epic_dlcs,
            epic_dlc::epic_install_dlc,
            xbox_dlc::xbox_dlcs,
            xbox_dlc::xbox_install_dlc,
            xbox_install_volumes,
            xbox_available_updates,
            start_xbox_update,
            start_steam_update,
            queue_steam_updates,
            resume_steam_transfer,
            install_location_space,
            steam_install_cancelable,
            steam_install_withdrawal,
            cancel_steam_install,
            cancel_install,
            external_installs::open_install_client,
            external_installs::resume_external_install,
            external_installs::battlenet_update,
            external_installs::ea_update,
            installs,
            installs_under_way,
            install_access,
            uninstall_game,
            move_installed_game,
            move_destinations,
            cancel_game_move,
            installed_drives,
            app_suggestions,
            remove_custom_game,
            launch_game,
            dismiss_launch_curtain,
            launch_curtain_soundbite,
            steam_update_client::licenses::steam_license_reply,
            steam_update_client::chat::steam_chat_history,
            steam_update_client::chat::steam_chat_send,
            steam_update_client::chat::steam_chat_voice,
            steam_update_client::friend_notices::steam_friend_events,
            steam_dialog_frame::steam_launch_prompt,
            steam_dialog_frame::steam_launch_respond,
            steam_dialog_frame::steam_launch_show,
            xenia_prompt::xenia_launch_prompt,
            xenia_prompt::xenia_launch_respond,
            xenia_prompt::xenia_launch_cancel,
            close_game,
            launcher::focus_battlenet_launch_client,
            switch_to_game,
            app_opened_in_aster,
            running_games,
            app_in_front,
            app_choices,
            begin_update,
            aster_update_check,
            aster_update_install,
            aster_update_restart,
            end_update,
            update_in_progress,
            add_app,
            add_app_file,
            remove_app,
            open_game_folder,
            game_folder_available,
            launch_arguments::game_launch_options_available,
        launch_arguments::game_shortcut_arguments,
            launch_arguments::game_dualsense_default,
            dualsense_support::open_pcgamingwiki,
            launch_arguments::game_dualsense_live,
            power_status,
            power_action,
            quick_status,
            display_modes::display_modes,
            display_modes::preview_display_mode,
            display_modes::finish_display_mode,
            display_modes::set_display_hdr,
            system_monitor::system_monitor_sample,
            system_monitor::system_monitor_glance,
            power_settings::power_settings_status,
            set_download_activity,
            power_settings::power_settings_set_plan,
            power_settings::power_settings_set_boost,
            power_settings::power_settings_set_profile,
            amd_controls::amd_controls_status,
            amd_controls::amd_controls_set,
            nvidia_controls::nvidia_controls_status,
            nvidia_controls::nvidia_controls_set,
            lossless_scaling::lossless_scaling_status,
            lossless_scaling::lossless_scaling_set,
            lossless_scaling::lossless_scaling_launch,
            lossless_scaling::lossless_scaling_close,
            lossless_scaling::lossless_scaling_toggle,
            lossless_scaling::lossless_scaling_install_dll,
            lossless_scaling::lossless_scaling_remove_dll,
            lossless_scaling::lossless_scaling_set_debug_hud,
            system_monitor::system_monitor_end_process,
            set_volume,
            audio_endpoints,
            spatial_audio::set_spatial_audio,
            audio_devices::speaker_levels,
            audio_devices::sync_provider_speaker_levels,
            audio_devices::recover_aster_webview_audio,
            set_audio_endpoint,
            audio_devices::audio_control_enabled,
            audio_devices::set_audio_control,
            game_series::game_series,
            set_microphone_volume,
            game_audio_level,
            set_game_audio_level,
            set_brightness,
            full_screen_mode,
            gaming_mode::gaming_mode_ui_ready,
            shell_ready::aster_shell_bootstrap,
            shell_ready::aster_shell_boot_usable,
            shell_ready::aster_shell_boot_progress,
            client_log,
            accounts_status,
            steam_family_activity,
            steam_friend_activity,
            steam_friends,
            steam_sign_in,
            steam_qr_sign_in,
            aurelia_steam::steam_downloads_status,
            aurelia_steam::steam_downloads_sign_in,
            aurelia_steam::steam_downloads_cancel_sign_in,
            aurelia_steam::steam_downloads_sign_out,
            aurelia_library::steam_verify_game,
            xbox_sign_in,
            disconnect_account,
            open_url,
            library::steam::steam_available_updates,
            launcher_updates::launcher_available_updates,
            open_xbox_store,
            xbox_store_home,
            xbox_store_page,
            xbox_store_search,
            ign_metadata_search,
            ign_metadata_details,
            playstation_metadata_search,
            metadata_source_search,
            xbox_editions,
            xbox_ownership,
            game_pass_subscription,
            edition_on_account,
            steam_store_search,
            resolve_steam_facts,
            steam_store_home, steam_trending,
            steam_store_page,
            official_steam_artwork,
            art::gog_portrait,
        ]))
        .on_window_event(|window, event| {
            #[cfg(windows)]
            guide::panel_window_event(window, event);
            if window.label() == "main" {
                if let tauri::WindowEvent::Focused(focused) = event {
                    webview_memory::main_focus_changed(window.app_handle(), *focused);
                }
            }
            #[cfg(windows)]
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Resized(_) | tauri::WindowEvent::ScaleFactorChanged { .. }) {
                fullscreen_layout::fit_zoom(window.app_handle());
            }
            #[cfg(windows)]
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Focused(true)) {
                if let Ok(hwnd) = window.hwnd() {
                    launcher::restore_cursor_for_main_window(hwnd.0);
                }
            }
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
                crate::log::info("Main window destroyed");
                #[cfg(windows)]
                {
                    youtube_music::close_windows(window.app_handle());
                    spotify_web::close_windows(window.app_handle());
                    news_article::close_window(window.app_handle());
                    if let Some(spotify) = window.try_state::<spotify_connect::SpotifyConnect>() { spotify.stop(); }
                }
                runtime_icon::clear();
            }
        })
        .build(context)
        .expect("error while building Aster")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                store::finish_cache(app);
                display_modes::revert();
                #[cfg(windows)]
                display_modes::sync_main(app, true);
                #[cfg(windows)]
                steam_awake::stop(app);
                #[cfg(windows)]
                if let Some(spotify) = app.try_state::<spotify_connect::SpotifyConnect>() { spotify.stop(); }
                gaming_mode::restore();
                #[cfg(windows)]
                device_sounds::stop();
                diagnostics::journal::close();
            }
        });
}
