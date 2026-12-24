//! Whether a PC game understands a DualSense by itself. Andrea, 23 Dec: a game that does not gets the virtual
//! Xbox pad without the player asking; what the player chose in Properties always wins (launcher.rs).
//!
//! Two public sources, both without a key: Steam's store, where the publisher declares DualSense support over
//! the cable (57) and over Bluetooth (58), and PCGamingWiki, whose pages also say «no» and name the models and
//! the connections. Steam's silence proves nothing; a game neither source describes is left as it is.
//! Answers are read at run time and kept on this PC only.
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::art::{client, get_json};
use crate::model::{now, Game};
use crate::store::AppState;

const WIKI: &str = "https://www.pcgamingwiki.com/w/api.php";
const FRESH_SECS: i64 = 60 * 24 * 3600;
/// Nothing known: the page may be written, or the game's Steam match found, in the meantime.
const UNKNOWN_SECS: i64 = 7 * 24 * 3600;
/// The wiki allows 60 requests a minute.
const WIKI_PER_MINUTE: usize = 45;

/// `Some(true)`: the game reads the DualSense connected that way. `Some(false)`: it doesn't, and it does take an
/// Xbox pad. `None`: nobody says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Answer {
    at: i64,
    usb: Option<bool>,
    bluetooth: Option<bool>,
}

impl Answer {
    fn fresh(&self) -> bool {
        let age = now() - self.at;
        age < if self.usb.is_none() && self.bluetooth.is_none() { UNKNOWN_SECS } else { FRESH_SECS }
    }

    fn needs_xbox_pad(&self, wireless: bool) -> bool {
        (if wireless { self.bluetooth } else { self.usb }) == Some(false)
    }
}

static ANSWERS: Mutex<Option<HashMap<String, Answer>>> = Mutex::new(None);

fn file(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().dir().join("dualsense-support.json")
}

fn with_answers<T>(app: &AppHandle, act: impl FnOnce(&mut HashMap<String, Answer>) -> T) -> T {
    let mut answers = ANSWERS.lock().unwrap_or_else(|error| error.into_inner());
    act(answers.get_or_insert_with(|| std::fs::read(file(app)).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()))
}

fn known(app: &AppHandle, id: &str) -> Option<Answer> {
    with_answers(app, |answers| answers.get(id).copied())
}

/// A PC game: no emulated game, app or website.
fn eligible(game: &Game) -> bool {
    !game.is_app() && game.site.is_none() && game.emulation_platform.is_none() && !game.source_id.starts_with("emu-")
}

/// The game's Steam number: its own, the one the player associated, or the one its artwork was matched with.
fn steam_number(app: &AppHandle, game: &Game) -> Option<u32> {
    let state = app.state::<AppState>();
    if game.source == "steam" { return game.steam_app_id.or_else(|| game.source_id.parse().ok()); }
    let associated = state.user.lock().unwrap_or_else(|error| error.into_inner())
        .meta.get(&game.id).and_then(|meta| meta.association.as_ref()?.steam_id());
    associated.or(game.steam_app_id).or_else(|| state.cache.lock().unwrap_or_else(|error| error.into_inner())
        .art.get(&game.id)?.steam_app_id)
}

// ---- PCGamingWiki ---------------------------------------------------------

/// The parameters of a page's `{{Input}}` table, lower case, without notes' references and comments.
fn input_table(page: &str) -> HashMap<String, String> {
    let mut table = HashMap::new();
    let Some(start) = page.match_indices("{{Input").map(|(at, name)| at + name.len())
        .find(|&at| page[at..].trim_start_matches(' ').starts_with(['\r', '\n', '|'])) else { return table };
    for line in page[start..].lines().skip(1) {
        let line = line.trim();
        if line == "}}" { break; }
        let Some((key, value)) = line.strip_prefix('|').and_then(|line| line.split_once('=')) else { continue };
        table.insert(key.trim().to_ascii_lowercase(), plain(value));
    }
    table
}

fn plain(value: &str) -> String {
    let mut text = value.to_ascii_lowercase();
    for (open, close) in [("<!--", "-->"), ("<ref", "</ref>")] {
        while let Some(start) = text.find(open) {
            let rest = &text[start..];
            let tag = rest.find('>').map_or(rest.len(), |at| at + 1);
            let end = if open == "<ref" && rest[..tag].ends_with("/>") { tag }
                else { rest.find(close).map_or(rest.len(), |at| at + close.len()) };
            text.replace_range(start..start + end, "");
        }
    }
    text.trim().to_owned()
}

/// (cable, Bluetooth), as the page describes them.
fn wiki_support(page: &str) -> (Option<bool>, Option<bool>) {
    let table = input_table(page);
    // Pages written before the DualSense came out keep the parameters' older names.
    let read = |names: &[&str]| names.iter().filter_map(|name| table.get(*name)).find(|value| !value.is_empty())
        .map_or("", String::as_str);
    let yes = |value: &str| matches!(value, "true" | "limited" | "always on");
    let takes_xbox = ["xinput controllers", "full controller", "controller support"].iter().any(|name| yes(read(&[name])))
        && read(&["controller support"]) != "false";
    let controllers = read(&["playstation controllers", "dualshock 4"]);
    let models = read(&["playstation controller models"]);
    let notes = read(&["playstation controllers notes", "dualshock 4 notes"]);
    let named = models.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| matches!(word, "ds" | "dse" | "ds5" | "dualsense" | "all"));
    let extras = yes(read(&["dualsense adaptive trigger support"])) || yes(read(&["dualsense haptics support"]));
    let refused = notes.contains("dualsense is not supported") || notes.contains("dualsense not supported");
    let missing = takes_xbox.then_some(false);
    if refused { return (missing, missing); }
    if yes(controllers) && named || extras {
        let modes = read(&["playstation connection modes", "dualshock 4 modes"]);
        let radio = modes.contains("bluetooth") || modes.split(',').any(|mode| mode.contains("wireless") && !mode.contains("adapt") && !mode.contains("dongle"));
        let cable = modes.contains("wired") || modes.contains("usb");
        return (Some(true), if radio || !cable { Some(true) } else { missing });
    }
    // «true» without a model on an older page speaks of the DualShock 4 and leaves the DualSense open.
    if yes(controllers) && (models.is_empty() || models == "unknown") { return (None, None); }
    (missing, missing)
}

static ASKED: tokio::sync::Mutex<VecDeque<Instant>> = tokio::sync::Mutex::const_new(VecDeque::new());

async fn wiki(query: &[(&str, &str)]) -> Option<Value> {
    {
        let mut asked = ASKED.lock().await;
        while asked.front().is_some_and(|at| at.elapsed() >= Duration::from_secs(60)) { asked.pop_front(); }
        if asked.len() >= WIKI_PER_MINUTE {
            if let Some(oldest) = asked.pop_front() { tokio::time::sleep(Duration::from_secs(60).saturating_sub(oldest.elapsed())).await; }
        }
        asked.push_back(Instant::now());
    }
    get_json(client().get(WIKI).query(query).query(&[("format", "json"), ("formatversion", "2")])).await
}

fn same_name(one: &str, other: &str) -> bool {
    let key = |name: &str| name.to_lowercase().replace('&', "and").chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    !key(one).is_empty() && key(one) == key(other)
}

/// The title of the game's page. `None`: the wiki did not answer. `Some(None)`: it has no such page.
async fn wiki_page(game: &Game, appid: Option<u32>) -> Option<Option<String>> {
    let numbers = appid.map(|id| ("steamappid", id.to_string())).into_iter()
        .chain((game.source == "gog").then(|| ("gogid", game.source_id.clone())));
    for (field, value) in numbers {
        let answer = wiki(&[("action", "idlookup"), ("field", field), ("value", &value)]).await?;
        if let Some(page) = answer.pointer("/idlookup/0/title/Page").and_then(Value::as_str) { return Some(Some(page.to_owned())); }
    }
    let answer = wiki(&[("action", "opensearch"), ("search", &game.name), ("redirects", "resolve"), ("limit", "3")]).await?;
    Some(answer.get(1).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str)
        .find(|title| same_name(title, &game.name)).map(str::to_owned))
}

fn wiki_url(title: &str) -> Option<String> {
    let mut url = reqwest::Url::parse("https://www.pcgamingwiki.com/wiki/").ok()?;
    url.path_segments_mut().ok()?.pop_if_empty().extend(title.replace(' ', "_").split('/'));
    Some(url.into())
}

/// Opens the game's PCGamingWiki page in the browser; the wiki's own search when it has no page under that name
/// or doesn't answer in time.
#[tauri::command]
pub(crate) async fn open_pcgamingwiki(app: AppHandle, id: String) -> Result<(), String> {
    let game = crate::find_game(&app.state::<AppState>(), &id).filter(eligible).ok_or("Game not found — refresh the library")?;
    let appid = steam_number(&app, &game);
    let page = tokio::time::timeout(Duration::from_secs(5), wiki_page(&game, appid)).await.ok().flatten().flatten();
    let url = match page.as_deref().and_then(wiki_url) {
        Some(url) => url,
        None => reqwest::Url::parse_with_params("https://www.pcgamingwiki.com/w/index.php", [("search", game.name.as_str())])
            .map_err(|error| error.to_string())?.into(),
    };
    crate::launcher::open_external_window(app, url).await
}

/// Some(answer), or None when a source needed for it could not be reached: asked again later, never guessed.
async fn look_up(game: &Game, appid: Option<u32>) -> Option<Answer> {
    let declared = match appid {
        Some(id) => crate::steam_store::controller_categories(id).await,
        None => Some(Vec::new()),
    };
    let ids = declared.as_deref().unwrap_or_default();
    let (cable, radio) = (ids.contains(&57), ids.contains(&58));
    // Both declared by the publisher: nothing to ask the wiki.
    let page = if cable && radio { String::new() } else {
        match wiki_page(game, appid).await? {
            None => String::new(),
            Some(title) => wiki(&[("action", "query"), ("titles", &title), ("redirects", "1"), ("prop", "revisions"),
                ("rvprop", "content"), ("rvslots", "main")]).await?
                .pointer("/query/pages/0/revisions/0/slots/main/content").and_then(Value::as_str).unwrap_or_default().to_owned(),
        }
    };
    let answer = combined((cable, radio), wiki_support(&page));
    if declared.is_none() && answer.usb != Some(true) { return None; }
    Some(Answer { at: now(), ..answer })
}

fn combined((cable, radio): (bool, bool), (usb, bluetooth): (Option<bool>, Option<bool>)) -> Answer {
    if !cable && !radio { return Answer { at: 0, usb, bluetooth }; }
    // The publisher declares the cable and leaves Bluetooth out, unless the wiki has seen it work.
    Answer { at: 0, usb: Some(true), bluetooth: Some(radio || bluetooth == Some(true)) }
}

async fn remember(app: &AppHandle, game: &Game) -> bool {
    let appid = steam_number(app, game);
    let Some(answer) = look_up(game, appid).await else {
        crate::log::info(&format!("input/dualsense-support game={} answer=unreachable", game.id));
        return false;
    };
    let word = |value: Option<bool>| match value { Some(true) => "yes", Some(false) => "no", None => "unknown" };
    crate::log::info(&format!("input/dualsense-support game={} cable={} bluetooth={}", game.id, word(answer.usb), word(answer.bluetooth)));
    let saved = with_answers(app, |answers| { answers.insert(game.id.clone(), answer); answers.clone() });
    crate::store::write_json(&file(app), &saved);
    true
}

/// For a game never looked up: asks now, but never keeps its launch or its Properties waiting longer than this.
pub(crate) fn ensure(app: &AppHandle, game: &Game, patience: Duration) {
    if !eligible(game) || known(app, &game.id).is_some() { return; }
    let (done, wait) = std::sync::mpsc::channel();
    let (app, game) = (app.clone(), game.clone());
    tauri::async_runtime::spawn(async move {
        remember(&app, &game).await;
        let _ = done.send(());
    });
    let _ = wait.recv_timeout(patience);
}

// ---- Steam's own controller handling --------------------------------------

/// Steam can turn a DualSense into an Xbox pad itself, and two pads for one press are worse than none. Its
/// controller log says which layout it loaded for each game: the empty one when it leaves the pad alone.
fn steam_leaves_pad(log: &str, appid: u32) -> bool {
    // Steam's desktop and Guide-button layouts, not games.
    let shell = |id: u32| matches!(id, 0 | 769 | 443510) || (413080..=413095).contains(&id);
    // The last layout of each game: true for the empty one.
    let mut games: HashMap<u32, bool> = HashMap::new();
    for line in log.lines() {
        let Some((_, rest)) = line.split_once("Loaded Config for ") else { continue };
        let Some((id, layout)) = rest.split_once("App ID ").and_then(|(_, rest)| rest.split_once(", Controller ")) else { continue };
        let Ok(id) = id.trim().parse::<u32>() else { continue };
        let layout = layout.rsplit(['/', '\\']).next().unwrap_or_default().trim().to_ascii_lowercase();
        // The layout of an Xbox pad, the virtual one included, says nothing of the DualSense.
        if shell(id) || layout.starts_with("controller_xbox") { continue; }
        games.insert(id, layout == "empty.vdf");
    }
    // A game Steam has not started yet goes by how it treats most of the others.
    games.get(&appid).copied().unwrap_or_else(|| games.values().filter(|&&empty| empty).count() * 2 > games.len())
}

/// Steam's own switch for PlayStation pads, written only once the player has touched it.
fn steam_turns_them_on(config: &str) -> bool {
    config.lines().filter_map(|line| line.trim().strip_prefix("\"SteamController_PSSupport\""))
        .any(|value| !matches!(value.trim().trim_matches('"'), "" | "0"))
}

fn steam_leaves_pad_now(appid: u32) -> bool {
    let Some(root) = crate::library::steam::steam_root() else { return false };
    let read = |path: PathBuf| std::fs::read(path)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
    if crate::steam_local_stats::active_user().is_some_and(|account| steam_turns_them_on(
        &read(root.join("userdata").join(account.to_string()).join("config/localconfig.vdf")))) { return false; }
    let logs = root.join("logs");
    steam_leaves_pad(&(read(logs.join("controller_ui.previous.txt")) + "\n" + &read(logs.join("controller_ui.txt"))), appid)
}

/// Whether this game gets the virtual Xbox pad when the player has not chosen.
pub(crate) fn needs_xbox_pad(app: &AppHandle, game: &Game) -> bool {
    #[cfg(windows)]
    {
        if !eligible(game) || !crate::guide::physical_dualsense_connected() { return false; }
        if !known(app, &game.id).is_some_and(|answer| answer.needs_xbox_pad(crate::guide::dualsense_wireless())) { return false; }
        if game.source == "steam" && !steam_number(app, game).is_some_and(steam_leaves_pad_now) { return false; }
        crate::controller_drivers::usable(crate::controller_drivers::Kind::XboxOne) || crate::xbox360_pad::chosen(app, &game.id)
    }
    #[cfg(not(windows))]
    { let _ = (app, game); false }
}

/// With a DualSense connected, the installed games are looked up a little at a time, so that at launch the
/// answer is already here. Nothing is asked for a player without one, or while a game runs.
pub(crate) fn watch(app: AppHandle) {
    #[cfg(windows)]
    tauri::async_runtime::spawn(async move {
        // Games that could not be answered wait for the next round, so that one can't hold back the others.
        let mut put_off: HashSet<String> = HashSet::new();
        loop {
            tokio::time::sleep(Duration::from_secs(90)).await;
            if !crate::guide::physical_dualsense_connected() { continue; }
            let todo: Vec<Game> = {
                let state = app.state::<AppState>();
                if !state.running.lock().unwrap_or_else(|error| error.into_inner()).is_empty() { continue; }
                let installed: Vec<Game> = state.cache.lock().unwrap_or_else(|error| error.into_inner()).library.iter()
                    .filter(|game| game.installed && eligible(game)).cloned().collect();
                installed.into_iter().filter(|game| !put_off.contains(&game.id) && !known(&app, &game.id).is_some_and(|answer| answer.fresh())).take(30).collect()
            };
            if todo.is_empty() && !put_off.is_empty() {
                tokio::time::sleep(Duration::from_secs(60 * 60)).await;
                put_off.clear();
            }
            for game in todo {
                if !remember(&app, &game).await {
                    // No network, or a source that refuses for now.
                    put_off.insert(game.id.clone());
                    tokio::time::sleep(Duration::from_secs(5 * 60)).await;
                    break;
                }
                tokio::time::sleep(Duration::from_secs(4)).await;
            }
        }
    });
    #[cfg(not(windows))]
    let _ = app;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(rows: &str) -> String { format!("{{{{Video}}}}\n{{{{Input\n{rows}\n}}}}\n{{{{Audio\n|playstation controllers = true\n}}}}") }

    #[test]
    fn a_game_that_reads_the_pad_only_on_the_cable_needs_help_over_bluetooth() {
        let ghostrunner = page("|controller support = true\n|xinput controllers = true\n|playstation controllers   = true\n|playstation controller models = DS4, DS\n|playstation connection modes = Wired");
        assert_eq!(wiki_support(&ghostrunner), (Some(true), Some(false)));
        let answer = combined((false, false), wiki_support(&ghostrunner));
        assert!(answer.needs_xbox_pad(true) && !answer.needs_xbox_pad(false));
        assert_eq!(wiki_support(&page("|xinput controllers = true\n|playstation controllers = true\n|playstation controller models = DualShock 4, DualSense\n|playstation connection modes = wired, bluetooth")), (Some(true), Some(true)));
        assert_eq!(wiki_support(&page("|xinput controllers = true\n|playstation controllers = true\n|playstation controller models = DSE, DS")), (Some(true), Some(true)));
    }

    #[test]
    fn a_page_address_keeps_the_title_whole() {
        assert_eq!(wiki_url("Assassin's Creed: Revelations").as_deref(), Some("https://www.pcgamingwiki.com/wiki/Assassin's_Creed:_Revelations"));
        assert_eq!(wiki_url("Who? What").as_deref(), Some("https://www.pcgamingwiki.com/wiki/Who%3F_What"));
    }

    #[test]
    fn older_pages_and_refusals() {
        assert_eq!(wiki_support(&page("|controller support = true\n|full controller = true\n|dualshock 4 = false")), (Some(false), Some(false)));
        assert_eq!(wiki_support(&page("|xinput controllers = true\n|playstation controllers = hackable\n|playstation controller models = unknown")), (Some(false), Some(false)));
        assert_eq!(wiki_support(&page("|xinput controllers = true\n|dualshock 4 = true\n|dualshock 4 notes = DualSense is not supported. <ref>x = y</ref>")), (Some(false), Some(false)));
        assert_eq!(wiki_support(&page("|xinput controllers = true\n|playstation controllers = true\n|playstation controller models = dualshock 4")), (Some(false), Some(false)));
        assert_eq!(wiki_support(&page("|xinput controllers = true\n|dualshock 4 = true")), (None, None));
        // Without any pad support the virtual one is no use.
        assert_eq!(wiki_support(&page("|controller support = false\n|dualshock 4 = false")), (None, None));
        assert_eq!(wiki_support("no table here"), (None, None));
    }

    #[test]
    fn the_publisher_declaration_wins() {
        let none = (Some(false), Some(false));
        assert_eq!(combined((true, true), none), Answer { at: 0, usb: Some(true), bluetooth: Some(true) });
        assert_eq!(combined((true, false), none), Answer { at: 0, usb: Some(true), bluetooth: Some(false) });
        assert_eq!(combined((false, false), none), Answer { at: 0, usb: Some(false), bluetooth: Some(false) });
    }

    #[test]
    fn steam_is_left_alone_when_it_handles_the_pad() {
        let row = |id: u32, file: &str| format!("[2026-12-23 13:27:46] Loaded Config for Local Override Path for App ID {id}, Controller 0: c:\\steam/controller_base/{file}\n");
        assert!(steam_leaves_pad(&row(65930, "empty.vdf"), 65930));
        assert!(!steam_leaves_pad(&row(65930, "templates/controller_ps5_gamepad_fps.vdf"), 65930));
        // Other games' layouts stand for one Steam has not started, the desktop's never does.
        assert!(steam_leaves_pad(&row(10, "empty.vdf"), 65930));
        assert!(!steam_leaves_pad(&row(413080, "empty.vdf"), 65930));
        // Two games the player set up by hand change nothing for the rest.
        let mixed = row(10, "templates/controller_ps5_a.vdf") + &row(20, "templates/controller_ps5_b.vdf") + &row(30, "empty.vdf") + &row(40, "empty.vdf") + &row(65930, "empty.vdf");
        assert!(steam_leaves_pad(&mixed, 65930) && steam_leaves_pad(&mixed, 50) && !steam_leaves_pad(&mixed, 10));
        assert!(steam_leaves_pad(&(row(65930, "empty.vdf") + &row(65930, "templates/controller_xboxone_gamepad_fps.vdf")), 65930));
        assert!(!steam_leaves_pad("", 65930));
        assert!(steam_turns_them_on("\t\"SteamController_PSSupport\"\t\t\"2\"") && !steam_turns_them_on("\"SteamController_PSSupport\"\t\"0\"") && !steam_turns_them_on(""));
    }
}
