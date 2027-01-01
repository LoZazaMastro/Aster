//! Lossless Scaling over the game, without its window: frame generation and upscaling from the copy the person
//! owns on Steam. Aster ships nothing of it. Its own library runs in a small separate process (`host`), so that
//! whatever happens in there never reaches Aster or the game.
//!
//! The person asks for a game to be scaled; `follow` keeps it so while that game runs. The Control Center takes
//! the front away from the game and Lossless Scaling lets go of it: once the game is in front again it goes on.

#[cfg(windows)]
mod host;

use crate::{model::Game, store::AppState};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{atomic::{AtomicU64, Ordering}, Mutex}, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter, Manager};

const STEAM_APP: u32 = 993090;
/// The way its library is called changes between versions, and a wrong call would only crash it.
const KNOWN: &str = "3.3.";
const NOT_SAVED: &str = "Could not change the Lossless Scaling settings";
const NOT_STARTED: &str = "Could not start Lossless Scaling";
const NOT_CAPTURED: &str = "Lossless Scaling could not take over the game. Choose borderless window in the game's video settings.";
const NO_GAME: &str = "Start a game to scale it.";
const NOT_SUPPORTED: &str = "This version of Lossless Scaling is not supported yet.";
const NO_MEMORY: &str = "Lossless Scaling stopped: the graphics card was running out of memory. Lower the game's resolution to use both.";
const PROGRAM_OPEN: &str = "Lossless Scaling itself is open. Close it, then try again.";
const CHANGED: &str = "aster-lossless-scaling";

const FRAMES: [&str; 5] = ["Off", "LSFG4", "LSFG3", "LSFG2", "LSFG1"];
/// Andrea, 27 Dec: the standard, wherever nobody chose another one.
const NEWEST: &str = "LSFG4";
const SCALERS: [&str; 11] = ["Off", "LS1", "FSR", "NIS", "SGSR", "BicubicCAS", "Anime4K", "XBR", "SharpBilinear", "Integer", "Nearest"];
const SYNC: [&str; 6] = ["OFF", "DEFAULT", "VSYNC1", "VSYNC2", "VSYNC3", "VSYNC4"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Profile {
    title: String,
    /// The program this profile was made for in Lossless Scaling itself.
    path: Option<String>,
    frame_generation: String,
    /// FIXED multiplies the frames, ADAPTIVE reaches a target.
    mode: String,
    /// LSFG 2 only knows these three.
    older_mode: String,
    multiplier: i32,
    target: i32,
    flow_scale: i32,
    performance: bool,
    scaling: String,
    sharpness: i32,
    draw_fps: bool,
    auto_scale: bool,
    auto_scale_delay: i32,
    sync: String,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            title: "Default".into(), path: None, frame_generation: NEWEST.into(), mode: "FIXED".into(), older_mode: "X2".into(),
            multiplier: 2, target: 120, flow_scale: 75, performance: false, scaling: "Off".into(), sharpness: 0,
            draw_fps: false, auto_scale: false, auto_scale_delay: 0, sync: "DEFAULT".into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    profiles: Vec<Profile>,
    /// The profile chosen for a game, by game.
    games: HashMap<String, String>,
    /// These choices were made with LSFG 4 as the standard: before it LSFG 3 was there without anybody asking.
    newest: bool,
}

impl Config {
    fn bring_to_newest(&mut self) {
        if self.newest { return; }
        for profile in &mut self.profiles { if profile.frame_generation == "LSFG3" { profile.frame_generation = NEWEST.into(); } }
        self.newest = true;
    }
}

fn one_of(value: &str, allowed: &[&str]) -> Option<String> {
    allowed.iter().find(|known| known.eq_ignore_ascii_case(value.trim())).map(|known| (*known).to_owned())
}

/// The profiles made in Lossless Scaling itself. Read, never written.
fn read_profiles(source: &str) -> Vec<Profile> {
    let Ok(document) = roxmltree::Document::parse(source) else { return Vec::new() };
    let Some(list) = document.root_element().children().find(|node| node.has_tag_name("GameProfiles")) else { return Vec::new() };
    list.children().filter(|node| node.has_tag_name("Profile")).map(|node| {
        let text = |tag: &str| node.children().find(|child| child.has_tag_name(tag)).and_then(|child| child.text())
            .map(str::trim).filter(|text| !text.is_empty());
        let number = |tag: &str, low: i32, high: i32| text(tag).and_then(|text| text.parse::<f32>().ok()).map(|value| (value as i32).clamp(low, high));
        let switch = |tag: &str| text(tag).map(|text| text.eq_ignore_ascii_case("true"));
        let base = Profile::default();
        Profile {
            title: text("Title").map_or(base.title, str::to_owned),
            path: text("Path").map(str::to_owned),
            frame_generation: text("FrameGeneration").and_then(|text| one_of(if text == "LSFG31" { "LSFG3" } else { text }, &FRAMES)).unwrap_or(base.frame_generation),
            mode: text("LSFG3Mode1").or_else(|| text("LSFGMode")).and_then(|text| one_of(text, &["FIXED", "ADAPTIVE"])).unwrap_or(base.mode),
            older_mode: text("LSFG2Mode").and_then(|text| one_of(text, &["X2", "X3", "X4"])).unwrap_or(base.older_mode),
            multiplier: number("LSFG3Multiplier", 2, 20).or_else(|| number("LSFGMultiplier", 2, 20)).unwrap_or(base.multiplier),
            target: number("LSFG3Target", 30, 360).or_else(|| number("LSFGTarget", 30, 360)).unwrap_or(base.target),
            flow_scale: number("LSFGFlowScale", 25, 100).unwrap_or(base.flow_scale),
            performance: text("LSFGSize").map_or(base.performance, |text| text.eq_ignore_ascii_case("PERFORMANCE")),
            scaling: text("ScalingType").and_then(|text| one_of(if text == "BCAS" { "BicubicCAS" } else { text }, &SCALERS)).unwrap_or(base.scaling),
            sharpness: number("Sharpness", 0, 10).unwrap_or(base.sharpness),
            draw_fps: switch("DrawFps").unwrap_or(base.draw_fps),
            // There it only works with that program open; here somebody has to ask for it.
            auto_scale: false,
            auto_scale_delay: number("AutoScaleDelay", 0, 30).unwrap_or(0),
            sync: text("SyncMode").and_then(|text| one_of(match text.to_ascii_uppercase().as_str() {
                "ALLOWTEARING" => "OFF", "VSYNC" => "VSYNC1", "HALFREFRESHRATE" => "VSYNC2", _ => text,
            }, &SYNC)).unwrap_or(base.sync),
        }
    }).collect()
}

fn change(profile: &mut Profile, field: &str, value: &Value) -> Option<()> {
    let text = |allowed: &[&str]| value.as_str().and_then(|text| one_of(text, allowed));
    let number = |low: i32, high: i32| value.as_i64().and_then(|value| i32::try_from(value).ok()).filter(|value| (low..=high).contains(value));
    match field {
        "frameGeneration" => profile.frame_generation = text(&FRAMES)?,
        "mode" => profile.mode = text(&["FIXED", "ADAPTIVE"])?,
        "olderMode" => profile.older_mode = text(&["X2", "X3", "X4"])?,
        "multiplier" => profile.multiplier = number(2, 20)?,
        "target" => profile.target = number(30, 360)?,
        "flowScale" => profile.flow_scale = number(25, 100)?,
        "performance" => profile.performance = value.as_bool()?,
        "scaling" => profile.scaling = text(&SCALERS)?,
        "sharpness" => profile.sharpness = number(0, 10)?,
        "drawFps" => profile.draw_fps = value.as_bool()?,
        "autoScale" => profile.auto_scale = value.as_bool()?,
        "sync" => profile.sync = text(&SYNC)?,
        _ => return None,
    }
    Some(())
}

/// The profile of a game: the one chosen here, the one made for its program or its name, the default one.
fn profile_for(config: &Config, id: &str, name: &str, folder: Option<&str>) -> usize {
    let titled = |title: &str| config.profiles.iter().position(|profile| profile.title == title)
        .or_else(|| config.profiles.iter().position(|profile| profile.title.eq_ignore_ascii_case(title)));
    let plain = |path: &str| path.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    // The same game on another store, or on a console, has settings of its own: those of one never reach the other.
    let free = |at: &usize| !config.games.values().any(|title| title.eq_ignore_ascii_case(&config.profiles[*at].title));
    config.games.get(id).and_then(|title| titled(title))
        .or_else(|| {
            let folder = format!("{}\\", folder.map(plain).filter(|folder| folder.len() > 3)?);
            config.profiles.iter().position(|profile| profile.path.as_deref().is_some_and(|path| plain(path).starts_with(&folder)))
                .filter(free)
        })
        .or_else(|| titled(name).filter(free)).or_else(|| titled("Default")).unwrap_or(0)
}

/// The profile only this game uses, made from the one it has now when it has none.
fn own_profile(config: &mut Config, id: &str, name: &str, folder: Option<&str>) -> usize {
    let at = profile_for(config, id, name, folder);
    let title = config.profiles[at].title.clone();
    let users = |config: &Config, title: &str| config.games.values().filter(|used| used.eq_ignore_ascii_case(title)).count();
    if config.games.contains_key(id) && !title.eq_ignore_ascii_case("Default") && users(config, &title) == 1 { return at; }
    config.games.remove(id);
    let name = match name.trim() { "" => id, name => name };
    let mut own = name.to_owned();
    let mut number = 2;
    while own.eq_ignore_ascii_case("Default") || users(config, &own) > 0 {
        own = format!("{name} ({number})");
        number += 1;
    }
    let copy = Profile { title: own.clone(), path: None, ..config.profiles[at].clone() };
    config.games.insert(id.to_owned(), own.clone());
    if let Some(known) = config.profiles.iter().position(|profile| profile.title.eq_ignore_ascii_case(&own)) {
        config.profiles[known] = copy;
        return known;
    }
    config.profiles.push(copy);
    config.profiles.len() - 1
}

/// Held while the choices are read, changed and written again.
static CHOICES: Mutex<()> = Mutex::new(());

fn file(app: &AppHandle) -> PathBuf { app.state::<AppState>().dir().join("lossless-scaling.json") }

/// The choices, and whether they may be written over: a file that is there but cannot be read still holds them all.
fn load(app: &AppHandle) -> (Config, bool) {
    let (mut config, safe): (Config, bool) = crate::store::read_json(&file(app), Duration::from_millis(500));
    let theirs = std::env::var_os("LOCALAPPDATA").map(|folder| Path::new(&folder).join("Lossless Scaling").join("Settings.xml"))
        .and_then(|path| std::fs::read_to_string(path).ok()).map(|source| read_profiles(source.trim_start_matches('\u{feff}'))).unwrap_or_default();
    config.bring_to_newest();
    for mut profile in theirs {
        // Its own default one was never made for a game: a new game starts with the standard here.
        if profile.title.eq_ignore_ascii_case("Default") && profile.frame_generation == "LSFG3" { profile.frame_generation = NEWEST.into(); }
        if !config.profiles.iter().any(|known| known.title.eq_ignore_ascii_case(&profile.title)) { config.profiles.push(profile); }
    }
    if config.profiles.is_empty() { config.profiles.push(Profile::default()); }
    (config, safe)
}

fn save(app: &AppHandle, config: &Config) -> Result<(), String> {
    let path = file(app);
    crate::store::write_json(&path, config);
    let written = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice::<Config>(&bytes).ok());
    if written.as_ref() == Some(config) { Ok(()) } else { Err(NOT_SAVED.into()) }
}

/// The choices as they travel to another PC: without the place of a program on this one.
pub(crate) fn for_backup(folder: &Path) -> Option<Value> {
    let _choices = CHOICES.lock().unwrap_or_else(|error| error.into_inner());
    let path = folder.join("lossless-scaling.json");
    if !path.is_file() { return None; }
    let (mut config, safe): (Config, bool) = crate::store::read_json(&path, Duration::from_millis(500));
    if !safe { return None; }
    config.profiles.retain(|profile| crate::aster_backup::plain_text(&profile.title));
    for profile in &mut config.profiles { profile.path = None; }
    config.games.retain(|id, title| crate::aster_backup::plain_text(id) && crate::aster_backup::plain_text(title));
    serde_json::to_value(config).ok()
}

/// Every value goes through the same check as one chosen in the interface.
fn checked(value: &Value) -> Config {
    let list = value["profiles"].as_array().into_iter().flatten().take(4096);
    let profiles = list.filter_map(|given| {
        let title = given["title"].as_str().filter(|title| !title.trim().is_empty() && title.len() <= 300 && crate::aster_backup::plain_text(title))?;
        let mut profile = Profile { title: title.to_owned(), ..Profile::default() };
        for (field, value) in given.as_object()? { let _ = change(&mut profile, field, value); }
        Some(profile)
    }).collect();
    let games = value["games"].as_object().into_iter().flatten().take(4096)
        .filter_map(|(id, title)| Some((id.clone(), title.as_str()?.to_owned())))
        .filter(|(id, title)| !id.is_empty() && crate::aster_backup::plain_text(id) && crate::aster_backup::plain_text(title)).collect();
    let mut config = Config { profiles, games, newest: value["newest"] == true };
    config.bring_to_newest();
    config
}

/// The choices of a backup, in place of those with the same name. What else there is here stays.
pub(crate) fn from_backup(folder: &Path, value: &Value) {
    let theirs = checked(value);
    if theirs.profiles.is_empty() { return; }
    let _choices = CHOICES.lock().unwrap_or_else(|error| error.into_inner());
    let path = folder.join("lossless-scaling.json");
    let (mut config, safe): (Config, bool) = crate::store::read_json(&path, Duration::from_millis(500));
    if !safe { return; }
    config.bring_to_newest();
    for profile in theirs.profiles {
        match config.profiles.iter_mut().find(|known| known.title.eq_ignore_ascii_case(&profile.title)) {
            Some(known) => *known = Profile { path: known.path.take(), ..profile },
            None => config.profiles.push(profile),
        }
    }
    config.games.extend(theirs.games);
    crate::store::write_json(&path, &config);
}

struct Library { path: PathBuf, supported: bool }

#[cfg(windows)]
fn library() -> Option<Library> {
    let path = crate::library::steam::app_install_dir(STEAM_APP)?.join("Lossless.dll");
    if !path.is_file() { return None; }
    let supported = crate::emulator_maintenance::version_of(&path).is_some_and(|version| version.starts_with(KNOWN));
    Some(Library { path, supported })
}
#[cfg(not(windows))]
fn library() -> Option<Library> { let _ = (STEAM_APP, KNOWN); None }

fn program_open() -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    system.processes().values().any(|process| process.name().eq_ignore_ascii_case("LosslessScaling.exe"))
}

/// The game somebody is playing: the one started last.
fn current_game(app: &AppHandle) -> Option<Game> {
    let state = app.state::<AppState>();
    let mut running: Vec<(i64, String)> = state.running.lock().unwrap_or_else(|error| error.into_inner()).iter()
        .filter(|game| game.detected && !game.id.starts_with("app:")).map(|game| (game.started_at, game.id.clone())).collect();
    running.sort_by_key(|(started, _)| std::cmp::Reverse(*started));
    running.into_iter().find_map(|(_, id)| crate::find_game(&state, &id).filter(|game| !game.is_app()))
}

fn game_profile(config: &Config, game: &Game) -> usize { profile_for(config, &game.id, &game.name, game.install_dir.as_deref()) }

/// The game to keep scaled, counted so that an older request never acts on a newer one.
static WANTED: Mutex<Option<String>> = Mutex::new(None);
static TURN: AtomicU64 = AtomicU64::new(0);
static PROBLEM: Mutex<Option<&'static str>> = Mutex::new(None);
/// The sizes it worked with, once it has really been on the game asked for.
static WORKED: Mutex<Option<String>> = Mutex::new(None);
/// Held while the library starts or ends, which takes seconds. Never taken with WANTED held: the interface reads that one.
#[cfg(windows)]
static LIBRARY: Mutex<()> = Mutex::new(());

/// Whether its picture is over the game now.
#[cfg(windows)]
pub(crate) fn shows() -> bool { host::state() == Some(2) && host::picture().is_some() }

/// Whether it is scaling this game, or about to.
pub(crate) fn scales(id: &str) -> bool { wanted().as_deref() == Some(id) }

fn wanted() -> Option<String> { WANTED.lock().unwrap_or_else(|error| error.into_inner()).clone() }

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    installed: bool,
    supported: bool,
    /// The game these settings are for: the one asked about, or the one being played.
    id: Option<String>,
    game: Option<String>,
    on: bool,
    /// The sizes it said it works with since it was asked for. It says so before it has captured anything.
    worked: Option<String>,
    problem: Option<&'static str>,
    profile: Profile,
}

fn read(app: &AppHandle, id: Option<&str>) -> Status {
    let library = library();
    let config = {
        let _choices = CHOICES.lock().unwrap_or_else(|error| error.into_inner());
        if library.is_some() { load(app).0 } else { Config { profiles: vec![Profile::default()], ..Config::default() } }
    };
    let game = match id {
        Some(id) => crate::find_game(&app.state::<AppState>(), id).filter(|game| !game.is_app()),
        None => current_game(app),
    };
    let profile = game.as_ref().map_or_else(|| profile_for(&config, "", "", None), |game| game_profile(&config, game));
    let on = game.as_ref().is_some_and(|game| wanted().as_deref() == Some(game.id.as_str()));
    let problem = (*PROBLEM.lock().unwrap_or_else(|error| error.into_inner())).filter(|_| id.is_none() && game.is_some());
    Status {
        installed: library.is_some(), supported: library.is_some_and(|library| library.supported),
        id: game.as_ref().map(|game| game.id.clone()), game: game.map(|game| game.name), on, problem,
        worked: WORKED.lock().unwrap_or_else(|error| error.into_inner()).clone().filter(|_| on),
        profile: config.profiles[profile].clone(),
    }
}

async fn apart(app: AppHandle, id: Option<String>, task: impl FnOnce(&AppHandle) -> Result<(), String> + Send + 'static) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || task(&app).map(|()| read(&app, id.as_deref()))).await.map_err(|error| error.to_string())?
}

/// Of one game of the library, or of the one being played.
#[tauri::command]
pub(crate) async fn lossless_scaling_status(app: AppHandle, id: Option<String>) -> Result<Status, String> { apart(app, id, |_| Ok(())).await }

#[tauri::command]
pub(crate) async fn lossless_scaling_scale(app: AppHandle, on: bool) -> Result<Status, String> {
    apart(app, None, move |app| {
        if !on { stop(app, "turned off"); return Ok(()); }
        let game = current_game(app).ok_or(NO_GAME)?;
        if !library().ok_or(NOT_STARTED)?.supported { return Err(NOT_SUPPORTED.into()); }
        // Two of them over the same game would each draw what the other one draws.
        if program_open() { return Err(PROGRAM_OPEN.into()); }
        scale(app, game.id, Duration::ZERO);
        Ok(())
    }).await
}

/// One setting of one game, which from then on has a profile of its own (Andrea, 27 Dec: every game its own).
#[tauri::command]
pub(crate) async fn lossless_scaling_set(app: AppHandle, id: String, field: String, value: Value) -> Result<Status, String> {
    // Without a game: the settings of every game that has none of its own.
    if id.is_empty() {
        return apart(app, None, move |app| {
            let _choices = CHOICES.lock().unwrap_or_else(|error| error.into_inner());
            let (mut config, safe) = load(app);
            // Starting with a game is chosen game by game.
            if !safe || field == "autoScale" { return Err(NOT_SAVED.into()); }
            let at = profile_for(&config, "", "", None);
            change(&mut config.profiles[at], &field, &value).ok_or(NOT_SAVED)?;
            save(app, &config)
        }).await;
    }
    apart(app, Some(id.clone()), move |app| {
        let game = crate::find_game(&app.state::<AppState>(), &id).filter(|game| !game.is_app()).ok_or(NOT_SAVED)?;
        {
            let _choices = CHOICES.lock().unwrap_or_else(|error| error.into_inner());
            let (mut config, safe) = load(app);
            if !safe { return Err(NOT_SAVED.into()); }
            let own = own_profile(&mut config, &game.id, &game.name, game.install_dir.as_deref());
            change(&mut config.profiles[own], &field, &value).ok_or(NOT_SAVED)?;
            save(app, &config)?;
        }
        if field != "autoScale" && wanted().as_deref() == Some(game.id.as_str()) {
            *CHANGED_AT.lock().unwrap_or_else(|error| error.into_inner()) = Some(Instant::now());
        }
        Ok(())
    }).await
}

/// When a choice of the game being scaled last changed. Andrea, 27 Dec: a change must be there as soon as the game
/// goes on. The library reads them all when it comes back to the game, so under the panel `follow` only hands them over.
/// While it is on the game it takes none, and has to start anew.
static CHANGED_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// Aster has started a game: scaled from the beginning when its profile says so.
pub(crate) fn game_started(app: &AppHandle, id: &str) {
    // What went wrong with the game before says nothing about this one.
    *PROBLEM.lock().unwrap_or_else(|error| error.into_inner()) = None;
    // Nobody ever chose anything here: there is nothing to look for.
    if !file(app).is_file() { return; }
    let (app, id) = (app.clone(), id.to_owned());
    std::thread::spawn(move || {
        let Some(game) = crate::find_game(&app.state::<AppState>(), &id).filter(|game| !game.is_app()) else { return };
        let profile = {
            let _choices = CHOICES.lock().unwrap_or_else(|error| error.into_inner());
            let config = load(&app).0;
            config.profiles[game_profile(&config, &game)].clone()
        };
        if !profile.auto_scale || !library().is_some_and(|library| library.supported) { return; }
        if program_open() { return crate::log::info(&format!("Lossless Scaling: not started for {id}, its own program is open")); }
        scale(&app, id, Duration::from_secs(profile.auto_scale_delay.max(5) as u64));
    });
}

/// Tells the interface that something changed by itself, with the reason when it did not work.
fn changed(app: &AppHandle, problem: Option<&str>) { let _ = app.emit(CHANGED, problem); }

fn scale(app: &AppHandle, id: String, delay: Duration) {
    let turn = {
        let mut wanted = WANTED.lock().unwrap_or_else(|error| error.into_inner());
        if wanted.as_deref() == Some(id.as_str()) { return; }
        *wanted = Some(id.clone());
        *PROBLEM.lock().unwrap_or_else(|error| error.into_inner()) = None;
        *WORKED.lock().unwrap_or_else(|error| error.into_inner()) = None;
        TURN.fetch_add(1, Ordering::AcqRel) + 1
    };
    crate::log::info(&format!("Lossless Scaling: asked for {id}, waiting for its window"));
    changed(app, None);
    #[cfg(windows)]
    {
        let app = app.clone();
        std::thread::spawn(move || follow(app, id, delay, turn));
    }
    #[cfg(not(windows))]
    let _ = (delay, turn);
}

fn end(app: &AppHandle, turn: Option<u64>, why: &str, problem: Option<&'static str>) {
    {
        let mut wanted = WANTED.lock().unwrap_or_else(|error| error.into_inner());
        if turn.is_some_and(|turn| TURN.load(Ordering::Acquire) != turn) { return; }
        TURN.fetch_add(1, Ordering::AcqRel);
        *PROBLEM.lock().unwrap_or_else(|error| error.into_inner()) = problem;
        if wanted.take().is_none() && problem.is_none() { return; }
    }
    crate::log::info(&format!("Lossless Scaling: stopped, {why}"));
    changed(app, problem);
    #[cfg(windows)]
    {
        let _library = LIBRARY.lock().unwrap_or_else(|error| error.into_inner());
        // Asked for again meanwhile: the library belongs to that request, whose `follow` looks at what it finds.
        if wanted().is_none() { host::stop(); }
    }
}

pub(crate) fn stop(app: &AppHandle, why: &str) { end(app, None, why, None); }

/// The process its library runs in, which has a window of its own over the game.
#[cfg(windows)]
pub(crate) fn owns(pid: u32) -> bool { pid != 0 && host::pid() == pid }

#[cfg(windows)]
pub fn run_host() { host::run(); }

/// What to do about the library now that the game has been in front for a while.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq)]
enum Step { Fine, Wait, Start, Again }

/// How long a game stays in front before it is scaled, how much longer after each try that did not work, and how long the
/// library may take to come back to it.
#[cfg(any(windows, test))]
const SETTLED: Duration = Duration::from_millis(100);
#[cfg(windows)]
const AFTER_A_TRY: Duration = Duration::from_millis(600);
#[cfg(any(windows, test))]
const RETURN: Duration = Duration::from_millis(2500);

/// `state` is what the library last said about itself: 0 off, 1 set aside, 2 on, 3 about to start.
/// Asking it for a window it already has would turn it off, so that is done only when it is off.
#[cfg(any(windows, test))]
fn next_step(state: Option<i32>, same_window: bool, in_front: Duration) -> Step {
    match state {
        None | Some(0) => Step::Start,
        Some(2) if same_window => Step::Fine,
        Some(2) => Step::Again,
        _ if in_front < RETURN => Step::Wait,
        _ => Step::Again,
    }
}

/// What to do for the memory of the graphics card, while an emulated game is scaled.
///
/// Andrea, 27 Dec: Eden ended three times out of three with Lossless Scaling on, never without. Its crash reports all
/// say «out of device memory»: it creates every picture within the budget Windows gives it, that budget shrinks when
/// another program takes memory, and a refusal ends it. The frames in between are worth less than the game.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq)]
enum Room { Enough, Lighter, Stop }

#[cfg(any(windows, test))]
fn room(used: u64, total: u64, lighter: bool) -> Room {
    const MB: u64 = 1024 * 1024;
    // A chip without memory of its own keeps its pictures in the PC's: this number says nothing there.
    if total < 1536 * MB { return Room::Enough; }
    let free = total.saturating_sub(used);
    // A sixteenth of the card, but never less than what one more large picture takes.
    let little = (total / 16).max(384 * MB);
    if free >= little * 2 { Room::Enough } else if !lighter { Room::Lighter } else if free < little { Room::Stop } else { Room::Enough }
}

/// Whether a window takes most of its screen, as a game does and a settings window does not.
#[cfg(windows)]
fn fills_most(window: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
        UI::WindowsAndMessaging::GetWindowRect};
    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut screen: MONITORINFO = unsafe { std::mem::zeroed() };
    screen.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let known = unsafe { GetWindowRect(window, &mut rect) != 0
        && GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut screen) != 0 };
    let area = |rect: &RECT| i64::from((rect.right - rect.left).max(0)) * i64::from((rect.bottom - rect.top).max(0));
    known && area(&rect) * 2 >= area(&screen.rcMonitor)
}

/// Whether the library is still occupying the screen while the game is behind another window.
/// A wedged `state=1` after a rapid focus bounce can leave its topmost window visible over a
/// non-topmost foreground window (such as Aster's Settings); while a topmost Control Center popup
/// is in front, `under_notices` keeps any paused picture underneath it.
#[cfg(any(windows, test))]
fn still_covering(state: Option<i32>, picture_visible: bool, panel: bool, front_topmost: bool) -> bool {
    state == Some(2) || (picture_visible && (!panel || !front_topmost))
}

/// Whether something of Aster's is over the game, or the game rests around a sleep.
#[cfg(windows)]
fn set_aside() -> bool { crate::panel_hold::active() && !crate::panel_hold::for_voice() || crate::sleep_rest::active() || crate::guide::presented() || crate::launch_curtain::covering_main() }

/// What `follow` acts on, cheap to look at.
#[cfg(windows)]
fn signs() -> (isize, bool, Option<i32>, isize, bool) {
    (unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } as isize, set_aside(), host::state(), host::window(),
        CHANGED_AT.lock().unwrap_or_else(|error| error.into_inner()).is_some())
}

#[cfg(windows)]
fn follow(app: AppHandle, id: String, delay: Duration, turn: u64) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_TOPMOST};
    /// A game Aster has just started is not in the list at once.
    const APPEARS: Duration = Duration::from_secs(20);
    // An emulated game, or one added from a shortcut, has no folder or program of its own to be told by.
    let nameless = id.starts_with("custom:emu-") || crate::find_game(&app.state::<AppState>(), &id).is_some_and(|game|
        game.emulated_title_path.is_some() || (game.install_dir.is_none() && game.exe_names.is_empty()));
    let in_front = |id: &str| -> Option<isize> {
        if set_aside() { return None; }
        let window = unsafe { GetForegroundWindow() };
        // Andrea, 27 Dec: it never started on Eden. The window of a game without a program of its own is never confirmed:
        // the process Aster started and a window as large as a game's are enough. Any other could be its launcher.
        let ours = crate::launcher::game_of_window(window)? == id
            && if nameless { fills_most(window) } else { crate::launcher::confirmed_foreground_game(&app, window).is_some() };
        ours.then_some(window as isize)
    };
    let current = || TURN.load(Ordering::Acquire) == turn;
    let let_go = || {
        let _library = LIBRARY.lock().unwrap_or_else(|error| error.into_inner());
        if current() { host::stop(); }
    };
    let (started, mut settle) = (Instant::now(), SETTLED.max(delay));
    let mut front: Option<(isize, Instant)> = None;
    let mut behind: Option<Instant> = None;
    // Since when something else has been in front without the panel, for the log.
    let mut missed: Option<Instant> = None;
    let mut told = false;
    let mut tries = 0;
    // Only for emulators: a game written for the PC gives back memory by itself when Windows asks.
    let mut memory = if id.starts_with("custom:emu-") { crate::system_monitor::VideoMemory::open() } else { None };
    let mut lighter = false;
    let mut looked = Instant::now();
    // The window of a game Aster Vision keeps has a size of its own: with its scaling off it would be seen that small.
    // Then the library makes it as large as the screen all the same, in the lightest way. None where a way was chosen.
    let choices = |window: isize, lighter: bool| -> Option<(Profile, Option<bool>)> {
        // Before the choices are held: a backup asks for them while it holds the player's data.
        let game = crate::find_game(&app.state::<AppState>(), &id)?;
        let mut profile = {
            let _choices = CHOICES.lock().unwrap_or_else(|error| error.into_inner());
            let config = load(&app).0;
            config.profiles[game_profile(&config, &game)].clone()
        };
        // The same choices with smaller pictures inside: what is saved does not change.
        if lighter { (profile.performance, profile.flow_scale) = (true, profile.flow_scale.min(50)); }
        let enlarged = (profile.scaling == "Off").then(|| crate::in_game_picture::enlarges(window));
        if enlarged == Some(true) { profile.scaling = "SharpBilinear".into(); }
        Some((profile, enlarged))
    };
    let mut enlarged = None;
    // Since when the library says it is on the game without a picture of its own there.
    let mut missing: Option<Instant> = None;
    let mut prepared = false;
    let (mut before, mut rest) = (signs(), Duration::ZERO);
    while current() {
        // At once when something changes, otherwise a look every now and then.
        let paused = Instant::now();
        while current() && paused.elapsed() < rest && signs() == before { std::thread::sleep(Duration::from_millis(20)); }
        before = signs();
        rest = Duration::from_millis(300);
        let running = app.state::<AppState>().running.lock().unwrap_or_else(|error| error.into_inner()).iter().any(|game| game.id == id);
        if !running {
            if started.elapsed() < APPEARS { continue; }
            return end(&app, Some(turn), "the game ended", None);
        }
        let Some(window) = in_front(&id) else {
            front = None;
            let panel = crate::guide::presented();
            // The person opened the panel: that the library let go is no failed try.
            if panel { tries = 0; missed = None; }
            else if crate::launch_curtain::covering_main() { missed = None; }
            else if !told && missed.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(8) {
                told = true;
                let window = unsafe { GetForegroundWindow() };
                crate::log::info(&format!("Lossless Scaling: still waiting for {id}, front={} game={:?} large={}",
                    crate::pad_front::describe(window), crate::launcher::game_of_window(window), fills_most(window)));
            }
            // It leaves by itself when the game loses the front. Should it not, the panel would be under its picture.
            let patience = Duration::from_millis(if panel { 250 } else { 900 });
            let picture = host::picture();
            // It may have come up over the panel that was just opened.
            if let Some(picture) = picture.filter(|_| panel) { crate::in_game_picture::under_notices(picture); }
            // Ready behind the panel: when that closes only the game is left to be asked for.
            if panel && !prepared && host::state().is_none() {
                prepared = true;
                if let Some(library) = library().filter(|library| library.supported) {
                    let _library = LIBRARY.lock().unwrap_or_else(|error| error.into_inner());
                    if !current() { return; }
                    if let Err(reason) = host::prepare(&library.path) { crate::log::warn(&format!("Lossless Scaling: not ready beforehand, {reason}")); }
                }
            }
            // Only once it has let go of the game. A slider changes many times in a row: when it rests.
            let since = CHANGED_AT.lock().unwrap_or_else(|error| error.into_inner()).map(|at| at.elapsed());
            if let Some(since) = since.filter(|_| host::state() == Some(1)) {
                if since > Duration::from_millis(100) {
                    *CHANGED_AT.lock().unwrap_or_else(|error| error.into_inner()) = None;
                    match choices(host::window(), lighter) {
                        Some((profile, larger)) if host::apply(&profile) => enlarged = larger,
                        _ => let_go(),
                    }
                } else { rest = Duration::from_millis(100); }
            }
            let front_window = unsafe { GetForegroundWindow() };
            let front_topmost = !front_window.is_null()
                && unsafe { GetWindowLongPtrW(front_window, GWL_EXSTYLE) } & WS_EX_TOPMOST as isize != 0;
            if !still_covering(host::state(), picture.is_some(), panel, front_topmost) { behind = None; }
            else if behind.get_or_insert_with(Instant::now).elapsed() > patience {
                if host::state() != Some(2) {
                    crate::log::info("Lossless Scaling: its picture stayed visible while paused, letting go");
                }
                let_go();
            }
            continue;
        };
        behind = None;
        missed = None;
        prepared = false;
        let since = match front {
            Some((seen, since)) if seen == window => since.elapsed(),
            _ => { front = Some((window, Instant::now())); missing = None; rest = settle.min(rest); continue; }
        };
        if since < settle { rest = (settle - since).min(rest); continue; }
        // Changed while the game was in front, or just before going back to it. One that only waits gets them with the game.
        if CHANGED_AT.lock().unwrap_or_else(|error| error.into_inner()).is_some() && host::state().is_some_and(|state| state != 0) {
            let_go();
            tries = 0;
        }
        if host::state() == Some(2) && host::window() == window {
            // Its own window is the proof: it says that it is on before it has captured anything.
            if let Some(picture) = host::picture() {
                missing = None;
                crate::in_game_picture::under_notices(picture);
                let size = host::size();
                let other = size.is_some() && *WORKED.lock().unwrap_or_else(|error| error.into_inner()) != size;
                if other && current() {
                    *WORKED.lock().unwrap_or_else(|error| error.into_inner()) = size;
                    changed(&app, None);
                }
            } else if missing.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(1500) {
                crate::log::info("Lossless Scaling: it is on without a picture, once more");
                let_go();
            }
            // The game's window has got the size of the screen, or lost it.
            if enlarged.is_some_and(|larger| larger != crate::in_game_picture::enlarges(window)) { let_go(); }
        }
        if host::state() == Some(2) && looked.elapsed() > Duration::from_millis(1500) {
            looked = Instant::now();
            if let Some((used, total)) = memory.as_mut().and_then(|memory| memory.read()) {
                let step = room(used, total, lighter);
                if step != Room::Enough {
                    crate::log::info(&format!("Lossless Scaling: {} of {} MB of the graphics card in use, {step:?}", used >> 20, total >> 20));
                }
                match step {
                    Room::Enough => {}
                    Room::Lighter => { lighter = true; let_go(); tries = 0; }
                    Room::Stop => return end(&app, Some(turn), "the graphics card has no memory left for the game", Some(NO_MEMORY)),
                }
            }
        }
        match next_step(host::state(), host::window() == window, since) {
            Step::Wait => continue,
            Step::Fine => { if since > Duration::from_secs(8) { tries = 0; } continue; }
            Step::Again => let_go(),
            Step::Start => {}
        }
        // After a sleep the screen and the graphics card come back in steps: refusals then say nothing of the game.
        if tries == 3 && crate::system::woke_lately() { (tries, front, settle) = (0, None, Duration::from_secs(5)); continue; }
        if tries == 3 { return end(&app, Some(turn), "it does not stay on the game", Some(NOT_CAPTURED)); }
        tries += 1;
        settle = SETTLED;
        missing = None;
        let Some(library) = library().filter(|library| library.supported) else {
            return end(&app, Some(turn), "its library is gone", Some(NOT_STARTED));
        };
        // Before they are read: one made from here on starts it again.
        *CHANGED_AT.lock().unwrap_or_else(|error| error.into_inner()) = None;
        let Some((profile, larger)) = choices(window, lighter) else { continue };
        enlarged = larger;
        if let Some((used, total)) = memory.as_mut().and_then(|memory| memory.read()) {
            crate::log::info(&format!("Lossless Scaling: {} of {} MB of the graphics card in use before it starts, lighter={lighter}", used >> 20, total >> 20));
        }
        // Turned off or replaced meanwhile: nothing is started for a request that is over.
        let began = {
            let _library = LIBRARY.lock().unwrap_or_else(|error| error.into_inner());
            if !current() { return; }
            host::start(&library.path, &profile, window)
        };
        if let Err(reason) = began {
            crate::log::warn(&format!("Lossless Scaling: {reason}"));
            return end(&app, Some(turn), "its library did not start", Some(NOT_STARTED));
        }
        let asked = Instant::now();
        let left = || {
            let front = unsafe { GetForegroundWindow() };
            set_aside() || !front.is_null() && front as isize != window
        };
        // Once it is on, a combination of choices never used before may take the graphics card some seconds to get ready.
        // The game is seen as it is until then: ending it halfway would only make it begin again.
        let patience = || Duration::from_secs(if host::state() == Some(2) { 10 } else { 2 });
        while current() && !shows() && !left() && host::state().is_some() && host::error() == 0 && asked.elapsed() < patience() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let shown = shows();
        crate::log::info(&format!("Lossless Scaling: asked for the game, state={:?} error={} size={} picture={shown} ms={}", host::state(), host::error(),
            host::size().unwrap_or_default(), asked.elapsed().as_millis()));
        // The panel was opened meanwhile, or the game has another window now: no failed try.
        if !shown && left() { tries -= 1; front = None; rest = Duration::ZERO; continue; }
        if shown {
            if let Some(picture) = host::picture() { crate::in_game_picture::under_notices(picture); }
            looked = Instant::now();
            if current() { *WORKED.lock().unwrap_or_else(|error| error.into_inner()) = host::size(); }
            changed(&app, None);
        } else {
            // A state left half way would be taken for a pause: the next try starts from nothing.
            let_go();
            settle = AFTER_A_TRY * tries;
        }
        front = in_front(&id).map(|window| (window, Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_profiles_of_the_program_itself() {
        let profiles = read_profiles(r"<Settings><Theme>Dark</Theme><GameProfiles>
            <Profile><Title>Default</Title><ScalingType>Off</ScalingType><FrameGeneration>LSFG31</FrameGeneration><LSFG3Mode1>ADAPTIVE</LSFG3Mode1>
              <LSFG3Target>144</LSFG3Target><LSFGSize>PERFORMANCE</LSFGSize><SyncMode>HALFREFRESHRATE</SyncMode><DrawFps>true</DrawFps></Profile>
            <Profile><Title>Hades</Title><Path>D:\Games\Hades\Hades.exe</Path><ScalingType>BCAS</ScalingType><Sharpness>99</Sharpness>
              <FrameGeneration>LSFG9</FrameGeneration><AutoScale>true</AutoScale></Profile></GameProfiles></Settings>");
        assert_eq!(profiles.len(), 2);
        let first = &profiles[0];
        assert_eq!((first.frame_generation.as_str(), first.mode.as_str(), first.target, first.sync.as_str()), ("LSFG3", "ADAPTIVE", 144, "VSYNC2"));
        assert!(first.performance && first.draw_fps);
        let second = &profiles[1];
        assert_eq!((second.scaling.as_str(), second.sharpness, second.frame_generation.as_str()), ("BicubicCAS", 10, NEWEST));
        assert!(!second.auto_scale);
        assert!(read_profiles("not xml").is_empty());
    }

    #[test]
    fn a_game_gets_the_profile_chosen_for_it_then_its_own_then_the_default_one() {
        let profile = |title: &str, path: Option<&str>| Profile { title: title.into(), path: path.map(str::to_owned), ..Profile::default() };
        let mut config = Config { profiles: vec![profile("Other", None), profile("Default", None), profile("Mine", Some(r"D:\Games\Hades\x64\Hades.exe"))], ..Config::default() };
        assert_eq!(profile_for(&config, "steam:1", "Hades", Some("d:/games/hades/")), 2);
        assert_eq!(profile_for(&config, "steam:1", "Hades", Some(r"D:\Games\Had")), 1);
        assert_eq!(profile_for(&config, "steam:2", "other", None), 0);
        assert_eq!(profile_for(&config, "steam:3", "Celeste", Some(r"D:\")), 1);
        config.games.insert("steam:1".into(), "Other".into());
        assert_eq!(profile_for(&config, "steam:1", "Hades", Some(r"D:\Games\Hades")), 0);
        // «Other» is that game's now: one with that name goes back to the default.
        assert_eq!(profile_for(&config, "steam:2", "other", None), 1);
    }

    #[test]
    fn what_is_changed_for_a_game_changes_nothing_for_the_others() {
        let mut config = Config { profiles: vec![Profile { target: 90, ..Profile::default() }], ..Config::default() };
        let first = own_profile(&mut config, "steam:1", "Hades", None);
        config.profiles[first].target = 60;
        assert_eq!(own_profile(&mut config, "steam:1", "Hades", None), first);
        // The same title on another store starts from the default one.
        let second = own_profile(&mut config, "epic:1", "Hades", None);
        assert_ne!(first, second);
        assert_eq!((config.profiles[0].target, config.profiles[first].target, config.profiles[second].target), (90, 60, 90));
        assert_eq!((profile_for(&config, "steam:1", "Hades", None), profile_for(&config, "epic:1", "Hades", None)), (first, second));
        // A game that had chosen the default one, or shared one with another game, gets its own copy.
        config.games.insert("steam:2".into(), "Default".into());
        assert_ne!(own_profile(&mut config, "steam:2", "Celeste", None), 0);
        config.games.insert("steam:3".into(), "Hades".into());
        let third = own_profile(&mut config, "steam:3", "Hades II", None);
        assert_eq!((config.profiles[third].title.as_str(), config.profiles[third].target), ("Hades II", 60));
        assert_eq!(config.profiles.iter().filter(|profile| profile.title == "Default").count(), 1);
    }

    #[test]
    fn the_newest_frame_generation_is_the_standard_and_a_later_choice_stays() {
        let mut config: Config = serde_json::from_str(r#"{"profiles":[{"title":"Default","frameGeneration":"LSFG3"},{"title":"Hades","frameGeneration":"LSFG2"}]}"#).unwrap();
        config.bring_to_newest();
        assert_eq!((config.profiles[0].frame_generation.as_str(), config.profiles[1].frame_generation.as_str()), (NEWEST, "LSFG2"));
        config.profiles[0].frame_generation = "LSFG3".into();
        config.bring_to_newest();
        assert_eq!(config.profiles[0].frame_generation, "LSFG3");
    }

    #[test]
    fn only_values_the_library_knows_are_taken() {
        let mut profile = Profile::default();
        assert!(change(&mut profile, "multiplier", &Value::from(4)).is_some());
        assert!(change(&mut profile, "multiplier", &Value::from(21)).is_none());
        assert!(change(&mut profile, "target", &Value::from("60")).is_none());
        assert!(change(&mut profile, "scaling", &Value::from("Nope")).is_none());
        assert!(change(&mut profile, "title", &Value::from("x")).is_none());
        assert_eq!((profile.multiplier, profile.target), (4, 120));
    }

    #[test]
    fn a_profile_saved_with_a_way_to_read_the_screen_is_still_read() {
        let config: Config = serde_json::from_str(r#"{"profiles":[{"title":"Default","target":90,"capture":"DXGI"}],"games":{}}"#).unwrap();
        assert_eq!(config.profiles[0], Profile { target: 90, ..Profile::default() });
        assert!(change(&mut Profile::default(), "capture", &Value::from("DXGI")).is_none());
    }

    #[test]
    fn a_backup_brings_only_values_the_library_knows() {
        let given = serde_json::json!({ "newest": true, "games": { "steam:1": "Hades", "steam:2": "C:\\x" }, "profiles": [
            { "title": "Hades", "multiplier": 4, "target": 9999, "scaling": "Nope", "path": "D:\\Hades\\Hades.exe", "autoScale": true }, { "title": "" }, 7] });
        let config = checked(&given);
        assert_eq!(config.profiles, vec![Profile { title: "Hades".into(), multiplier: 4, auto_scale: true, ..Profile::default() }]);
        assert_eq!(config.games, HashMap::from([("steam:1".to_owned(), "Hades".to_owned())]));
        assert!(checked(&Value::Null).profiles.is_empty());
    }

    #[test]
    fn the_game_keeps_the_memory_it_needs() {
        let gb = |value: f64| (value * 1024.0 * 1024.0 * 1024.0) as u64;
        assert_eq!((room(gb(0.1), gb(0.125), false), room(gb(0.5), gb(0.5), true)), (Room::Enough, Room::Enough));
        assert_eq!(room(gb(10.0), gb(16.0), false), Room::Enough);
        assert_eq!(room(gb(14.5), gb(16.0), false), Room::Lighter);
        assert_eq!(room(gb(14.5), gb(16.0), true), Room::Enough);
        assert_eq!(room(gb(15.3), gb(16.0), true), Room::Stop);
        // On a small card a sixteenth would be too little.
        assert_eq!(room(gb(3.4), gb(4.0), false), Room::Lighter);
        assert_eq!(room(gb(5.0), gb(4.0), true), Room::Stop);
    }

    #[test]
    fn a_window_it_already_has_is_never_asked_for_again() {
        assert_eq!(next_step(None, false, SETTLED), Step::Start);
        assert_eq!(next_step(Some(0), true, SETTLED), Step::Start);
        assert_eq!(next_step(Some(2), true, SETTLED), Step::Fine);
        assert_eq!(next_step(Some(2), false, SETTLED), Step::Again);
        assert_eq!(next_step(Some(1), true, SETTLED), Step::Wait);
        assert_eq!(next_step(Some(1), true, RETURN), Step::Again);
    }

    #[test]
    fn a_visible_overlay_left_behind_in_pause_is_released() {
        // Active scaling always yields when the game loses foreground.
        assert!(still_covering(Some(2), false, false, false));
        assert!(still_covering(Some(2), true, true, true));
        // A clean pause hides its window and stays ready for instant resume.
        assert!(!still_covering(Some(1), false, false, false));
        assert!(!still_covering(Some(1), false, true, false));
        // Under a topmost Control Center popup, under_notices keeps any paused picture underneath.
        assert!(!still_covering(Some(1), true, true, true));
        // Over a non-topmost foreground window (Settings or inline Control Center), a visible overlay covers it.
        assert!(still_covering(Some(1), true, false, false));
        assert!(still_covering(Some(1), true, false, true));
        assert!(still_covering(Some(1), true, true, false));
    }
}
