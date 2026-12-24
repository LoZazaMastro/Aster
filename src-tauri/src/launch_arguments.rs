use std::ffi::OsString;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

use crate::{model::{Game, Launch}, store::AppState};

fn local_script(game: &Game, uri: &str) -> bool {
    game.source == "custom" && Path::new(uri).is_absolute() && Path::new(uri).extension()
        .and_then(|value| value.to_str()).is_some_and(|value| ["bat", "cmd"].iter().any(|ext| value.eq_ignore_ascii_case(ext)))
}

fn local_shortcut(game: &Game, uri: &str) -> bool {
    game.source == "custom" && Path::new(uri).is_absolute() &&
        Path::new(uri).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
}

pub(crate) fn steam_id(game: &Game, uri: &str) -> Option<u32> {
    if game.source != "steam" { return None; }
    uri.strip_prefix("steam://rungameid/")?.parse().ok()
}

pub(crate) fn app_shortcut_path(state: &AppState, game: &Game, uri: &str) -> Option<String> {
    if !game.is_app() || game.site.is_some() { return None; }
    if local_shortcut(game, uri) { return Some(uri.to_owned()); }
    let target = uri.strip_prefix(r"shell:AppsFolder\")?;
    let user = state.user.lock().unwrap();
    let path = user.apps.iter().find(|entry| entry.kind == "desktop" && entry.target == target && entry.id() == game.source_id)?
        .shortcut_path.as_deref()?;
    local_shortcut(game, path).then(|| path.to_owned())
}

fn supported(state: &AppState, game: &Game) -> bool {
    if game.site.is_some() { return false; }
    match &game.launch {
        Launch::Exe { path, .. } => !game.is_app() || Path::new(path).is_absolute(),
        Launch::Uri { uri } if game.is_app() => local_script(game, uri)
            || app_shortcut_path(state, game, uri).is_some_and(|path| crate::launcher::shortcut_command(&path, false).is_some()),
        Launch::Uri { uri } => local_script(game, uri) || local_shortcut(game, uri) || steam_id(game, uri).is_some(),
    }
}

#[tauri::command]
pub(crate) async fn game_dualsense_default(app: AppHandle, id: String) -> bool {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        crate::find_game(&state, &id).is_some_and(|game| {
            // The row waits for this answer: a game already looked up has it at once.
            if crate::guide::physical_dualsense_connected() {
                crate::dualsense_support::ensure(&app, &game, std::time::Duration::from_millis(1200));
            }
            crate::launcher::game_dualsense_default(&app, &game)
        })
    }).await.unwrap_or(false)
}

/// Andrea, 22 Dec: «attivare e disattivare live il controller Xbox per DualSense», without starting the game again.
#[tauri::command]
pub(crate) async fn game_dualsense_live(app: AppHandle, id: String, on: bool) {
    #[cfg(windows)]
    let _ = tauri::async_runtime::spawn_blocking(move || {
        if !on { crate::dualsense_xbox::stop_live(&id); return; }
        // Not running: the choice is read at its next launch.
        if let Some((launched_at, renderer)) = crate::launcher::live_game(&id) {
            crate::xbox360_pad::choose(&app, &id);
            crate::dualsense_xbox::start_live(&id, launched_at, renderer);
        }
    }).await;
    #[cfg(not(windows))]
    let _ = (app, id, on);
}

#[tauri::command]
pub(crate) async fn game_launch_options_available(app: AppHandle, id: String) -> bool {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        crate::find_game(&state, &id).is_some_and(|game| supported(&state, &game))
    }).await.unwrap_or(false)
}

/// Issue #17: the arguments a local game already starts with, written in the shortcut it was added from. The
/// Launch options field shows them while the player has typed none; what they type is added after these.
#[tauri::command]
pub(crate) async fn game_shortcut_arguments(app: AppHandle, id: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let game = crate::find_game(&app.state::<AppState>(), &id)?;
        let Launch::Uri { uri } = &game.launch else { return None; };
        if !local_shortcut(&game, uri) { return None; }
        let arguments = crate::pick::shortcut(uri)?.arguments.trim().to_owned();
        (!arguments.is_empty()).then_some(arguments)
    }).await.ok().flatten()
}

pub(crate) fn configured(app: &AppHandle, game: &Game) -> Result<Vec<OsString>, String> {
    let state = app.state::<AppState>();
    let value = configured_text(&state.user.lock().unwrap().settings, &game.id).to_owned();
    if value.trim().is_empty() || !supported(&state, game) { return Ok(Vec::new()); }
    parse(&value)
}

pub(crate) fn configured_text<'a>(settings: &'a crate::store::Settings, id: &str) -> &'a str {
    settings.aster.as_ref().and_then(|aster| aster.get("gameLaunchOptions")?.get(id)?.as_str()).unwrap_or_default()
}

pub(crate) fn uri_command(game: &Game, uri: &str) -> Result<Option<(std::process::Command, bool)>, String> {
    if let Some(id) = steam_id(game, uri) {
        let file = crate::library::steam::steam_client().ok_or("Steam was not found")?;
        let mut command = std::process::Command::new(&file);
        if let Some(folder) = file.parent() { command.current_dir(folder); }
        command.args(["-silent", "-applaunch", &id.to_string()]);
        return Ok(Some((command, false)));
    }
    if local_script(game, uri) {
        let file = PathBuf::from(uri);
        let mut command = std::process::Command::new(&file);
        if let Some(folder) = file.parent() { command.current_dir(folder); }
        return Ok(Some((command, true)));
    }
    Ok(None)
}

pub(crate) fn parse(value: &str) -> Result<Vec<OsString>, String> {
    let value = value.trim();
    if value.is_empty() { return Ok(Vec::new()); }
    if value.encode_utf16().count() > 2048 || value.chars().any(char::is_control) {
        return Err("Invalid launch options".into());
    }
    parse_arguments(value)
}

#[cfg(windows)]
fn parse_arguments(value: &str) -> Result<Vec<OsString>, String> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::{Foundation::LocalFree, UI::Shell::CommandLineToArgvW};
    let command: Vec<u16> = format!("aster-game {value}").encode_utf16().chain(Some(0)).collect();
    let mut count = 0;
    let argv = unsafe { CommandLineToArgvW(command.as_ptr(), &mut count) };
    if argv.is_null() { return Err("Invalid launch options".into()); }
    let result = unsafe {
        let pointers = std::slice::from_raw_parts(argv, count.max(0) as usize);
        let values = pointers.iter().skip(1).map(|&argument| {
            let length = (0..).find(|offset| *argument.add(*offset) == 0).unwrap();
            OsString::from_wide(std::slice::from_raw_parts(argument, length))
        }).collect();
        let _ = LocalFree(argv.cast());
        values
    };
    Ok(result)
}

#[cfg(not(windows))]
fn parse_arguments(value: &str) -> Result<Vec<OsString>, String> {
    Ok(value.split_ascii_whitespace().map(OsString::from).collect())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn native_arguments_preserve_quoted_values_and_separate_flags() {
        let args = parse(r#"--mode safe "-profile=D:\My Games\Demo" "" "#).unwrap();
        assert_eq!(args, ["--mode", "safe", r"-profile=D:\My Games\Demo", ""].map(OsString::from));
        assert!(parse("a\nb").is_err());
        assert!(parse(&"x".repeat(2049)).is_err());
    }
}
