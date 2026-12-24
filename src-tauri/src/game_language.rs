//! An installed game's language, chosen again from its Properties: one list and one command for
//! every store, each store changing it its own way.
//!
//! - GOG: the newest build's language depots, as GOG Galaxy offers them. The change is a staged
//!   update with the other language (store_managed_updates.rs) that downloads only the files
//!   that differ, in the same queue as updates.
//! - Steam: Steam › Properties › General › Language. Aurelia swaps the language depots and
//!   records the choice in the appmanifest's UserConfig, staged and put in like an update
//!   (aurelia_library.rs).
//! - Epic: the games whose publisher tags language files for selective download (the tags
//!   Legendary and Epic's launcher read). Their files are all on the disk, so the choice is the
//!   `-epiclocale` the game starts with. Games installed before Aster kept the tags get them once
//!   from the installed build's manifest.
//!
//! The install dialog still picks the first language; the offer here appears only for a game
//! with more than one.
//!
//! Part of Aster, GPL-3.0-or-later.
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, State};

use crate::failure::{Code, Failure};
use crate::model::Game;
use crate::store::AppState;

const UNAVAILABLE: Failure = Failure::fixed(Code::StoreLanguageUnavailable, "The game's language couldn't be changed");
const NOT_FOUND: &str = "Game not found — refresh the library";

/// Steam's language names and the tags the interface names them by.
const STEAM_LANGUAGES: [(&str, &str); 29] = [
    ("arabic", "ar"), ("bulgarian", "bg"), ("schinese", "zh-Hans"), ("tchinese", "zh-Hant"), ("czech", "cs"),
    ("danish", "da"), ("dutch", "nl"), ("english", "en"), ("finnish", "fi"), ("french", "fr"), ("german", "de"),
    ("greek", "el"), ("hungarian", "hu"), ("indonesian", "id"), ("italian", "it"), ("japanese", "ja"),
    ("koreana", "ko"), ("norwegian", "no"), ("polish", "pl"), ("portuguese", "pt-PT"), ("brazilian", "pt-BR"),
    ("romanian", "ro"), ("russian", "ru"), ("spanish", "es-ES"), ("latam", "es-419"), ("swedish", "sv"),
    ("thai", "th"), ("turkish", "tr"), ("ukrainian", "uk"),
];

/// One choice: `id` is the store's own value, `code` the language tag it is named by.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub(crate) struct LanguageOption {
    id: String,
    code: String,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GameLanguages {
    current: String,
    options: Vec<LanguageOption>,
}

fn steam_option(name: &str) -> LanguageOption {
    let code = STEAM_LANGUAGES.iter().find(|(steam, _)| *steam == name).map_or(name, |(_, code)| code);
    LanguageOption { id: name.to_owned(), code: code.to_owned() }
}

/// The Epic launch language a selective-download tag stands for, if it is one: "de", "fr-FR",
/// "zh-Hans". Tags such as "chunk0" or "highres" are not languages.
fn epic_tag_language(tag: &str) -> Option<&'static str> {
    let languages = crate::store_game_operations::EPIC_LANGUAGES;
    if let Some(exact) = languages.iter().find(|l| l.eq_ignore_ascii_case(tag)) { return Some(exact); }
    let (primary, region) = tag.split_once(['-', '_'])?;
    if primary.len() != 2 || !(2..=4).contains(&region.len()) || !tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return None;
    }
    languages.iter().find(|l| l.eq_ignore_ascii_case(primary)).copied()
}

fn epic_choices(row: &Value) -> Option<GameLanguages> {
    let mut options: Vec<LanguageOption> = Vec::new();
    for tag in row.get("install_tags")?.as_array()?.iter().filter_map(Value::as_str) {
        if let Some(code) = epic_tag_language(tag) {
            if !options.iter().any(|o| o.id == code) { options.push(LanguageOption { id: code.into(), code: code.into() }); }
        }
    }
    if options.len() < 2 { return None; }
    let recorded = row.get("language").and_then(Value::as_str).unwrap_or("en");
    let current = crate::store_game_operations::epic_language(recorded);
    if !options.iter().any(|o| o.id == current) { options.push(LanguageOption { id: current.clone(), code: current.clone() }); }
    Some(GameLanguages { current, options })
}

fn choices(options: Vec<LanguageOption>, current: String) -> Option<GameLanguages> {
    (options.len() > 1 && options.iter().any(|o| o.id == current)).then_some(GameLanguages { current, options })
}

fn installed_game(state: &AppState, id: &str) -> Result<Game, String> {
    crate::find_game(state, id).filter(|game| game.installed).ok_or_else(|| NOT_FOUND.into())
}

/// The languages an installed game can change to, or None when it has one or the store can't
/// change it.
#[tauri::command]
pub(crate) async fn game_languages(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<Option<GameLanguages>, String> {
    let game = installed_game(&state, &id)?;
    match game.source.as_str() {
        "steam" => {
            let Some(appid) = game.source_id.parse::<u32>().ok().filter(|appid| *appid > 0) else { return Ok(None) };
            let Some((names, current)) = crate::aurelia_library::languages(appid).await else { return Ok(None) };
            Ok(choices(names.iter().map(|name| steam_option(name)).collect(), current))
        }
        "gog" => {
            let Some((_, row)) = crate::store_game_operations::managed_row(&app, &game) else { return Ok(None) };
            let Some(current) = row.get("language").and_then(Value::as_str).map(str::to_owned) else { return Ok(None) };
            let languages = crate::gog_install::installed_languages(&state, &game).await.map_err(String::from)?;
            let current = languages.iter().find(|l| l.eq_ignore_ascii_case(&current)).cloned().unwrap_or(current);
            Ok(choices(languages.into_iter().map(|l| LanguageOption { code: l.clone(), id: l }).collect(), current))
        }
        "epic" => {
            let Some((dir, mut row)) = crate::store_game_operations::managed_row(&app, &game) else { return Ok(None) };
            if row.get("install_tags").is_none() { row["install_tags"] = epic_tags_once(&app, &game, &dir, &row).await.into(); }
            Ok(epic_choices(&row))
        }
        _ => Ok(None),
    }
}

/// Games Aster installed before it kept the manifest's tags: read them once (epic_install.rs) and
/// keep them in the install registry. A failure is not kept, so the next opening tries again; while
/// one request for a game is out, a second opening gets nothing rather than asking twice.
async fn epic_tags_once(app: &AppHandle, game: &Game, dir: &std::path::Path, row: &Value) -> Vec<String> {
    static ASKING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    {
        let mut asking = ASKING.lock().unwrap_or_else(|e| e.into_inner());
        if asking.contains(&game.id) { return Vec::new(); }
        asking.push(game.id.clone());
    }
    let tags = match crate::epic_install::installed_tags(app, game, dir, row).await {
        Ok(tags) => {
            if let Err(error) = crate::store_game_operations::set_epic_install_tags(app, game, &tags) {
                crate::log::warn(&format!("[game.language] {}: tags not kept: {error}", game.id));
            }
            tags
        }
        Err(failure) => {
            crate::failure::log("INFO", failure.code, &format!("[game.language] {}: manifest tags unavailable: {failure}", game.id));
            Vec::new()
        }
    };
    ASKING.lock().unwrap_or_else(|e| e.into_inner()).retain(|id| id != &game.id);
    tags
}

/// Changes an installed game's language. GOG and Steam download what the language needs, with
/// progress and cancel in the RS menu like an update; Epic takes it at the next start.
#[tauri::command]
pub(crate) async fn set_game_language(app: AppHandle, state: State<'_, AppState>, id: String, language: String) -> Result<(), String> {
    let game = installed_game(&state, &id)?;
    if state.running.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|running| running.id == game.id) {
        return Err("Close the game first".into());
    }
    let offered = game_languages(app.clone(), state.clone(), id).await?.ok_or(UNAVAILABLE)?;
    if !offered.options.iter().any(|option| option.id == language) { return Err(UNAVAILABLE.into()); }
    if offered.current == language { return Ok(()); }
    crate::log::info(&format!("[game.language] {} → {language}", game.id));
    match game.source.as_str() {
        "steam" => crate::aurelia_library::change_language(&app, &game.id, &language).map_err(String::from),
        "gog" => crate::store_game_operations::start_change(&app, &game,
            crate::store_game_operations::Change { language: Some(language), dlcs: Vec::new() }).await,
        "epic" => crate::store_game_operations::set_epic_language(&app, &game, &language),
        _ => Err(UNAVAILABLE.into()),
    }
}

/// The DLC of an installed GOG game, for the DLC list in its details.
#[tauri::command]
pub(crate) async fn gog_dlcs(app: AppHandle, state: State<'_, AppState>, id: String, locale: String) -> Result<Vec<crate::gog_install::Dlc>, String> {
    let game = installed_game(&state, &id)?;
    if game.source != "gog" { return Ok(Vec::new()); }
    let Some((dir, row)) = crate::store_game_operations::managed_row(&app, &game) else { return Ok(Vec::new()) };
    crate::gog_install::dlcs(&state, &game, &dir, &row, &locale).await.map_err(String::from)
}

/// Installs the DLC the account owns and the installed copy lacks: the game's newest build again
/// with them, downloading only their files, in the same queue as updates.
#[tauri::command]
pub(crate) async fn gog_install_dlc(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    let game = installed_game(&state, &id)?;
    if game.source != "gog" || crate::store_game_operations::managed_row(&app, &game).is_none() { return Err(NOT_FOUND.into()); }
    if state.running.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|running| running.id == game.id) {
        return Err("Close the game first".into());
    }
    crate::store_game_operations::start_change(&app, &game, Default::default()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn steam_names_become_language_tags() {
        assert_eq!(steam_option("schinese").code, "zh-Hans");
        assert_eq!(steam_option("latam").code, "es-419");
        assert_eq!(steam_option("klingon").code, "klingon");
    }

    #[test]
    fn epic_offers_only_tagged_languages() {
        assert_eq!(epic_tag_language("de"), Some("de"));
        assert_eq!(epic_tag_language("fr-FR"), Some("fr"));
        assert_eq!(epic_tag_language("es-MX"), Some("es-MX"));
        assert_eq!(epic_tag_language("chunk0"), None);
        assert_eq!(epic_tag_language("highres"), None);
        let row = json!({"language": "it", "install_tags": ["chunk0", "de", "fr-FR", "it"]});
        let offered = epic_choices(&row).unwrap();
        assert_eq!(offered.current, "it");
        assert_eq!(offered.options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["de", "fr", "it"]);
        assert!(epic_choices(&json!({"language": "it", "install_tags": ["chunk0", "de"]})).is_none());
        assert!(epic_choices(&json!({"language": "it"})).is_none());
    }

    #[test]
    fn one_language_offers_nothing() {
        let one = vec![LanguageOption { id: "en-US".into(), code: "en-US".into() }];
        assert!(choices(one, "en-US".into()).is_none());
    }
}
