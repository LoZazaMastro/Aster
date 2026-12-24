//! xbased, the original Xbox emulator Aster installs (github.com/crazyriddler/xbased): its first
//! settings, the options Aster sets at each launch, and the move of the Xbox games from xemu.
//!
//! xbased emulates the Xbox kernel itself, so it needs no BIOS, MCPX boot ROM, flash or hard disk
//! image. It reads `name=value` options from xbased.ini beside its executable (portable.txt keeps every
//! file there) and from its command line, where the last one wins: what Aster sets for a launch goes on
//! the command line and is never written into the player's xbased.ini.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Emitter, Manager};

use super::emulator_audio::AudioLayout;
use super::native_settings::Overrides;
use super::{saved_profiles, game_profile, GraphicsPreference, GraphicsPreset, Profile};
use crate::failure::Code;
use crate::store::AppState;

pub(crate) const EXECUTABLE: &str = "xbased.exe";
/// What an Xbox game's profile launches: the disc named with -i, so a path holding "=" is never read as an option.
pub(crate) const ARGUMENTS: [&str; 2] = ["-i", "{rom}"];
pub(crate) const EXTENSIONS: [&str; 4] = ["iso", "xiso", "chd", "cci"];

/// The settings a new installation starts with. Aster brings xbased up to date itself, the game's
/// Quit goes straight back to Aster (not to xbased's own dashboard), and no "are you sure" stands
/// between the player and the console's home screen.
const FIRST_SETTINGS: &str = "# Written by Aster when it installed xbased. Change anything here, Aster keeps it.\n\
    update.check=0\nui.quit=exit\nui.quitask=0\nfullscreen=1\npad.bgignore=1\n";

pub(crate) fn initialize_portable(contents: &Path) -> io::Result<()> {
    let portable = contents.join("portable.txt");
    if !portable.exists() { fs::write(&portable, "")?; }
    let settings = contents.join("xbased.ini");
    if !settings.exists() { fs::write(&settings, FIRST_SETTINGS)?; }
    Ok(())
}

/// The folder of the xbased Aster installed, when `binary` is its executable.
pub(crate) fn managed(binary: &Path) -> Option<PathBuf> {
    let root = super::managed_emulator_root(binary, "xbased", EXECUTABLE)?;
    root.join(".aster-package").is_file().then_some(root)
}

/// -c / --config point xbased at another settings file: that setup is the player's own.
pub(crate) fn own_configuration<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    args.any(|arg| arg == "-c" || arg == "--config" || arg.starts_with("--config="))
}

fn supplied(args: &[String], key: &str) -> bool {
    args.iter().any(|arg| arg.split_once('=').is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case(key)))
}

/// The console's video flags (EEPROM), as xbased reads them on its command line: `video=0x…` sets all four.
/// `widescreen=`, `p480=` and `p720=` exist too, but only in a game's own file.
const WIDESCREEN: u32 = 0x1_0000;
const HD_720: u32 = 0x2_0000;
const HD_1080I: u32 = 0x4_0000;

/// What the console tells the game about the TV: each flag the player set (Emulator settings, or the game's
/// Emulation tab) stays theirs, the others follow Aster's preference and this screen.
/// Andrea, 22 Dec: 720p is where every profile starts, and the 480p mode is no longer a choice.
fn video_flags(widescreen: bool, chosen: impl Fn(&str) -> Option<bool>) -> u32 {
    [(WIDESCREEN, "video#10000", widescreen), (HD_720, "video#20000", true), (HD_1080I, "video#40000", false)]
        .into_iter().filter(|&(_, key, aster)| chosen(key).unwrap_or(aster)).map(|(flag, _, _)| flag).sum()
}

/// Internal resolution for a profile: 1 is the console's 640 x 480, 8 is 5120 x 3840. Never under 2, the first
/// that holds a 720p picture.
pub(super) fn scale(size: Option<(u32, u32)>) -> u32 {
    size.map_or(2, |(width, height)| (width / 640).min(height / 480).clamp(2, 8))
}

/// How a profile brings the picture to the screen: (upscaling filter, anisotropic filtering).
pub(super) fn sharpness(graphics: GraphicsPreset) -> (&'static str, &'static str) {
    match graphics {
        GraphicsPreset::Original => ("bilinear", "0"),
        GraphicsPreset::Sharp => ("fsr", "8"),
        GraphicsPreset::Max => ("fsr", "16"),
    }
}

/// Aster's Emulation settings as xbased options for this launch. A value the player chose in
/// xbased's own settings (Emulator settings in Aster) or in the game's launch options stays theirs.
pub(super) fn launch_options(args: &mut Vec<String>, graphics: Option<GraphicsPreference>, render_target: Option<(u32, u32)>,
    audio: Option<AudioLayout>, native: &Overrides,
) {
    let mut options: Vec<(&str, String)> = Vec::new();
    if let Some(preference) = graphics {
        options.push(("scale", scale(render_target).to_string()));
        let (upscale, aniso) = sharpness(preference.graphics);
        options.push(("upscale", upscale.into()));
        options.push(("aniso", aniso.into()));
        // The console tells the game the TV is 16:9 and which HD modes it takes; "auto" then shows the picture
        // the way the game draws it.
        let flags = video_flags(preference.widescreen, |key| native.get("", key).map(|value| value == "1"));
        options.push(("video", format!("0x{flags:x}")));
        options.push(("aspect", "auto".into()));
        options.push(("crt", (if preference.crt { "2" } else { "0" }).into()));
    }
    if let Some(layout) = audio {
        options.push(("audio", (if layout == AudioLayout::Stereo { "stereo" } else { "5.1" }).into()));
    }
    for (key, value) in options {
        if !native.has("", key) && !supplied(args, key) { args.push(format!("{key}={value}")); }
    }
    // Andrea, 21 Dec: xbased only and always in full screen, whatever its own files say.
    args.retain(|arg| arg != "fullscreen" && !arg.trim_start().to_ascii_lowercase().starts_with("fullscreen="));
    args.push("fullscreen=1".into());
    // A console's behaviour, at every launch: no update prompt (Aster updates xbased), Quit returns to
    // Aster without a question, and buttons pressed in Aster's Control Center never reach the game.
    for option in ["update.check=0", "ui.quit=exit", "ui.quitask=0", "pad.bgignore=1"] {
        let key = option.split('=').next().unwrap_or_default();
        if !supplied(args, key) { args.push(option.into()); }
    }
}

// ---------------------------------------------------------------- from xemu to xbased

/// Andrea, 21 Dec: xbased plays the original Xbox, also for whoever played it with xemu until now.
/// At the first start of this version (and at every start until it has succeeded) Aster installs xbased
/// in the background, puts the files it already found for xemu where xbased reads them, and moves the
/// Xbox games to xbased. xemu itself is never changed, moved or deleted: it simply is no longer used.
pub(crate) fn migrate_in_background(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        // After the library, the window and the store have come up.
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        if xemu_profiles(&app).is_empty() {
            // Every start: the patches of the Xbox games already in the library, for this screen.
            super::emulation_textures::game_enhancements::xbased_game::apply_all_in_background(app);
            return;
        }
        // Without a connection (or with GitHub out of reach) the download is tried again while Aster runs, a
        // little later each time, and again at the next start.
        for wait in [60u64, 300, 900, 1800, 3600, 7200] {
            let Err(error) = migrate(&app).await else { return };
            crate::failure::warn(Code::XbasedMigrationWaiting, &format!("xbox: the move from xemu to xbased waits, next try in {wait} s ({error})"));
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        }
    });
}

fn xemu_profiles(app: &AppHandle) -> Vec<Profile> {
    let state = app.state::<AppState>();
    let user = state.user.lock().unwrap();
    saved_profiles(&user.settings).into_iter().filter(|profile| profile.preset == "xemu").collect()
}

async fn migrate(app: &AppHandle) -> Result<(), String> {
    let root = crate::emulator_portable::directory().join("xbased");
    let binary = root.join(EXECUTABLE);
    if !binary.is_file() {
        let package = crate::emulator_portable::package("xbased").ok_or("no xbased package")?;
        crate::emulator_portable::install_in_background(app, package).await?;
    }
    if !binary.is_file() { return Err("xbased is not installed".into()); }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || move_profiles(&app, &root)).await
        .map_err(|_| "the move did not finish")?
}

/// Copies one file to where xbased reads it, only when xbased has none there yet, and checks the copy.
fn place(from: &Path, to: &Path) -> Result<bool, String> {
    if to.exists() || !from.is_file() || !super::rom_discovery::plain_path(from) { return Ok(false); }
    let bytes = fs::read(from).map_err(|error| error.to_string())?;
    if let Some(folder) = to.parent() { fs::create_dir_all(folder).map_err(|error| error.to_string())?; }
    let temporary = to.with_extension("aster-copy");
    let placed = fs::write(&temporary, &bytes).and_then(|()| fs::read(&temporary)).map_err(|error| error.to_string())
        .and_then(|copy| if copy == bytes { Ok(()) } else { Err(format!("the copy of {} does not match", from.display())) })
        .and_then(|()| fs::rename(&temporary, to).map_err(|error| error.to_string()));
    // Whatever went wrong, no half copy stays behind.
    if placed.is_err() { let _ = fs::remove_file(&temporary); }
    placed.map(|()| true)
}

/// xemu's settings file: the one its launch options name (-config_path), beside a portable xemu, otherwise in
/// the user's roaming folder.
fn xemu_settings(executable: &Path, arguments: &[String]) -> Option<PathBuf> {
    let named = arguments.iter().position(|arg| arg.trim_start_matches('-').eq_ignore_ascii_case("config_path"))
        .and_then(|at| arguments.get(at + 1)).map(PathBuf::from);
    if let Some(path) = named {
        let path = if path.is_absolute() { path } else { executable.parent()?.join(path) };
        return path.is_file().then_some(path);
    }
    let beside = executable.parent()?.join("xemu.toml");
    if beside.is_file() { return Some(beside); }
    let roaming = std::env::var_os("APPDATA").map(PathBuf::from)?.join("xemu").join("xemu").join("xemu.toml");
    roaming.is_file().then_some(roaming)
}

/// A file xemu.toml names. xemu opens a relative path from the folder it runs in, its own when Aster or a
/// shortcut started it; older settings were written beside the file itself.
fn xemu_file(settings: &Path, executable: &Path, named: PathBuf) -> Option<PathBuf> {
    if named.is_absolute() { return named.is_file().then_some(named); }
    [executable.parent(), settings.parent()].into_iter().flatten().map(|folder| folder.join(&named)).find(|file| file.is_file())
}

/// The EEPROM xemu used: [sys.files] eeprom_path, or eeprom.bin beside its settings.
fn xemu_eeprom(settings: &Path, executable: &Path) -> Option<PathBuf> {
    let folder = settings.parent()?;
    let text = fs::read_to_string(settings).ok()?;
    let configured = text.parse::<toml_edit::DocumentMut>().ok().and_then(|document| document.get("sys")
        .and_then(|sys| sys.get("files")).and_then(|files| files.get("eeprom_path"))
        .and_then(|value| value.as_str()).filter(|value| !value.is_empty()).map(PathBuf::from));
    let file = match configured {
        Some(path) => xemu_file(settings, executable, path)?,
        None => folder.join("eeprom.bin"),
    };
    // Only a whole Xbox EEPROM (256 bytes) is taken.
    fs::metadata(&file).ok().filter(|meta| meta.is_file() && meta.len() == 256).map(|_| file)
}

/// xemu's hard disk image ([sys.files] hdd_path), where its saves are.
fn xemu_hard_disk(settings: &Path, executable: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(settings).ok()?;
    let configured = text.parse::<toml_edit::DocumentMut>().ok()?.get("sys")?.get("files")?.get("hdd_path")?
        .as_str().filter(|value| !value.is_empty()).map(PathBuf::from)?;
    xemu_file(settings, executable, configured)
}

/// Where the note about xemu's saves waits until the player has read it: a file of Aster's own, so it is
/// still there if the window was closed, reloading or busy when the games were moved.
fn saves_note() -> PathBuf { crate::emulator_portable::directory().join("xbox-saves-from.txt") }

/// The xemu.toml whose saves xbased can bring over, while the player hasn't been told yet.
#[tauri::command]
pub(crate) async fn xbox_saves_note() -> Option<String> {
    let text = tauri::async_runtime::spawn_blocking(|| fs::read_to_string(saves_note()).ok()).await.ok()??;
    let path = text.trim();
    (!path.is_empty() && Path::new(path).is_file()).then(|| path.to_owned())
}

/// The player has read it.
#[tauri::command]
pub(crate) async fn xbox_saves_note_read() {
    let _ = tauri::async_runtime::spawn_blocking(|| fs::remove_file(saves_note())).await;
}

/// Adds a `gamedir=` line for each folder that holds Xbox games, so xbased's own game list knows them too.
fn add_game_folders(settings: &Path, folders: &[String]) -> io::Result<()> {
    let mut text = fs::read_to_string(settings).unwrap_or_default();
    let known: Vec<String> = text.lines().filter_map(|line| line.trim().strip_prefix("gamedir"))
        .filter_map(|rest| rest.trim_start().strip_prefix('=')).map(|path| path.trim().to_ascii_lowercase()).collect();
    let mut changed = false;
    for folder in folders {
        if known.contains(&folder.to_ascii_lowercase()) { continue; }
        if !text.is_empty() && !text.ends_with('\n') { text.push('\n'); }
        text.push_str(&format!("gamedir={folder}\n"));
        changed = true;
    }
    if changed { fs::write(settings, text)?; }
    Ok(())
}

fn move_profiles(app: &AppHandle, root: &Path) -> Result<(), String> {
    let binary = root.join(EXECUTABLE);
    let executable = crate::library::real_path(&binary.to_string_lossy());
    let state = app.state::<AppState>();
    let mut user = state.user.lock().unwrap();
    let profiles = saved_profiles(&user.settings);
    let xemu: Vec<&Profile> = profiles.iter().filter(|profile| profile.preset == "xemu").collect();
    if xemu.is_empty() { return Ok(()); }

    // The files Aster already found for xemu. The BIOS, MCPX boot ROM, flash and hard disk image stay
    // where xemu.toml names them: xbased runs without them, and its own xemu import (Memory, Y) reads
    // them from there when it re-signs the saves it brings over. The EEPROM (the console's identity
    // and settings) is copied once into xbased's hard disk folder.
    // xbased re-signs the saves it brings over with keys from the game discs and xemu's own files, and
    // only its Memory menu starts that (no option or setting does). Aster tells the player once which
    // xemu.toml to pick there.
    let mut saves_from: Option<String> = None;
    for profile in &xemu {
        let program = PathBuf::from(crate::library::real_path(&profile.executable));
        let Some(settings) = xemu_settings(&program, &profile.arguments) else { continue };
        if saves_from.is_none() && xemu_hard_disk(&settings, &program).is_some() { saves_from = Some(settings.to_string_lossy().into_owned()); }
        if let Some(eeprom) = xemu_eeprom(&settings, &program) {
            match place(&eeprom, &root.join("hdd").join("eeprom.bin")) {
                Ok(true) => crate::log::info(&format!("xbox: xemu's EEPROM copied for xbased ({})", eeprom.display())),
                Ok(false) => {}
                Err(error) => crate::failure::warn(Code::XbasedFileNotCopied, &format!("xbox: xemu's EEPROM not copied ({error})")),
            }
        }
        crate::log::info(&format!("xbox: xemu's saves stay in its hard disk image; xbased brings them over from Memory, Import xemu, with {}", settings.display()));
    }

    // The Xbox games: the same profile (so the same game ids, playtime, covers and collections) now
    // starts xbased.
    let ids: Vec<String> = xemu.iter().map(|profile| profile.id.clone()).collect();
    let previous_settings = user.settings.clone();
    let previous_custom = user.custom.clone();
    if let Some(list) = user.settings.aster.as_mut().and_then(|aster| aster.get_mut("emulatorProfiles"))
        .and_then(serde_json::Value::as_array_mut) {
        for value in list.iter_mut() {
            if value.get("preset").and_then(serde_json::Value::as_str) != Some("xemu") { continue; }
            let Some(object) = value.as_object_mut() else { continue };
            object.insert("preset".into(), "xbased".into());
            object.insert("name".into(), "xbased".into());
            object.insert("executable".into(), executable.clone().into());
            object.insert("arguments".into(), serde_json::json!(ARGUMENTS));
            object.insert("extensions".into(), serde_json::json!(EXTENSIONS));
            object.insert("kind".into(), "files".into());
            // xemu's BIOS, flash and hard disk image: nothing xbased needs.
            object.remove("autoSystemFiles");
            object.remove("biosFolder");
        }
    }
    let moved = saved_profiles(&user.settings);
    let mut folders = Vec::new();
    for game in user.custom.iter_mut() {
        let Some(old) = game_profile(game, &profiles) else { continue };
        if !ids.contains(&old.id) { continue; }
        let Some(profile) = moved.iter().find(|profile| profile.id == old.id) else { continue };
        let Some(rom) = game.rom_path.clone() else { continue };
        game.path = executable.clone();
        if let Ok(args) = profile.game_arguments(Path::new(&rom)) { game.args = args; }
        if let Some(folder) = Path::new(&rom).parent().map(|folder| folder.to_string_lossy().into_owned()) {
            if !folders.contains(&folder) { folders.push(folder); }
        }
    }
    if let Err(error) = state.save_user_checked(&user) {
        user.settings = previous_settings;
        user.custom = previous_custom;
        return Err(error);
    }
    drop(user);
    if let Err(error) = add_game_folders(&root.join("xbased.ini"), &folders) {
        crate::failure::warn(Code::XbasedFileNotCopied, &format!("xbox: game folders not added to xbased.ini ({error})"));
    }
    crate::log::info(&format!("xbox: {} xemu profile(s) and their games moved to xbased; xemu stays on disk untouched", ids.len()));
    if let Some(from) = &saves_from {
        if let Err(error) = fs::write(saves_note(), from) {
            crate::failure::warn(Code::XbasedFileNotCopied, &format!("xbox: the note about xemu's saves was not kept ({error})"));
        }
    }
    let _ = app.emit_to("main", "aster:xbox-moved-to-xbased", serde_json::json!({ "profiles": ids }));
    // The patches for each game, now that they start in xbased.
    super::emulation_textures::game_enhancements::xbased_game::apply_all_in_background(app.clone());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_options_leave_the_players_own_choices() {
        let mut args = vec!["-i".to_owned(), "game.iso".to_owned(), "scale=3".to_owned()];
        let preference = GraphicsPreference { graphics: GraphicsPreset::Max, widescreen: true, crt: false };
        launch_options(&mut args, Some(preference), Some((3840, 2160)), Some(AudioLayout::Surround51), &Overrides::default());
        assert!(args.contains(&"scale=3".to_owned()) && !args.contains(&"scale=4".to_owned()));
        for option in ["video=0x30000", "aspect=auto", "audio=5.1", "upscale=fsr", "aniso=16", "crt=0", "ui.quit=exit", "update.check=0", "fullscreen=1"] {
            assert!(args.contains(&option.to_owned()), "{option}");
        }
        assert!(own_configuration(["-c", "other.ini"].into_iter()));
        assert!(!own_configuration(["-i", "game.iso"].into_iter()));
    }

    #[test]
    fn xbased_never_opens_in_a_window() {
        let mut args = vec!["-i".to_owned(), "game.iso".to_owned(), "fullscreen=0".to_owned()];
        launch_options(&mut args, None, None, None, &Overrides::default());
        assert_eq!(args.iter().filter(|arg| arg.starts_with("fullscreen")).collect::<Vec<_>>(), ["fullscreen=1"]);
    }

    #[test]
    fn the_players_video_modes_win_over_asters() {
        assert_eq!(video_flags(true, |_| None), 0x3_0000);
        assert_eq!(video_flags(false, |_| None), 0x2_0000);
        assert_eq!(video_flags(true, |key| (key == "video#10000").then_some(false)), 0x2_0000);
        assert_eq!(video_flags(false, |key| (key == "video#40000").then_some(true)), 0x6_0000);
        assert_eq!(video_flags(true, |key| (key == "video#20000").then_some(false)), 0x1_0000);
    }

    #[test]
    fn every_profile_starts_from_720p() {
        assert_eq!(scale(None), 2);
        assert_eq!(scale(Some((1920, 1080))), 2);
        assert_eq!(scale(Some((3840, 2160))), 4);
        let mut args = Vec::new();
        let original = GraphicsPreference { graphics: GraphicsPreset::Original, widescreen: false, crt: true };
        launch_options(&mut args, Some(original), None, Some(AudioLayout::Stereo), &Overrides::default());
        for option in ["scale=2", "video=0x20000", "crt=2", "audio=stereo", "upscale=bilinear", "aniso=0"] {
            assert!(args.contains(&option.to_owned()), "{option}");
        }
    }

    #[test]
    fn xemu_files_are_found_where_xemu_reads_them() {
        let dir = std::env::temp_dir().join(format!("aster-xemu-{}", std::process::id()));
        let (program, config) = (dir.join("app"), dir.join("config"));
        fs::create_dir_all(&program).unwrap();
        fs::create_dir_all(&config).unwrap();
        let (exe, settings) = (program.join("xemu.exe"), config.join("mine.toml"));
        fs::write(&settings, "[sys.files]\neeprom_path = 'eeprom.bin'\nhdd_path = 'disk.qcow2'\n").unwrap();
        // Named by the profile's own options, relative or not.
        assert_eq!(xemu_settings(&exe, &["-config_path".into(), settings.to_string_lossy().into_owned()]), Some(settings.clone()));
        assert_eq!(xemu_settings(&exe, &["-config_path".into(), "none.toml".into()]), None);
        assert_eq!(xemu_eeprom(&settings, &exe), None);
        fs::write(config.join("eeprom.bin"), [1u8; 256]).unwrap();
        fs::write(program.join("disk.qcow2"), b"disk").unwrap();
        assert_eq!(xemu_eeprom(&settings, &exe), Some(config.join("eeprom.bin")));
        // The folder xemu runs in comes first.
        fs::write(program.join("eeprom.bin"), [2u8; 256]).unwrap();
        assert_eq!(xemu_eeprom(&settings, &exe), Some(program.join("eeprom.bin")));
        assert_eq!(xemu_hard_disk(&settings, &exe), Some(program.join("disk.qcow2")));
        // The copy is placed once, never over a file that is there, and leaves nothing else behind.
        let to = dir.join("hdd").join("eeprom.bin");
        assert_eq!(place(&program.join("eeprom.bin"), &to), Ok(true));
        assert_eq!(place(&config.join("eeprom.bin"), &to), Ok(false));
        assert_eq!(fs::read(&to).unwrap(), [2u8; 256]);
        assert_eq!(fs::read_dir(dir.join("hdd")).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn game_folders_are_added_once() {
        let dir = std::env::temp_dir().join(format!("aster-xbased-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("xbased.ini");
        fs::write(&settings, "update.check=0\ngamedir = D:\\Xbox\n").unwrap();
        add_game_folders(&settings, &["d:\\xbox".into(), "E:\\Games".into()]).unwrap();
        add_game_folders(&settings, &["E:\\Games".into()]).unwrap();
        let text = fs::read_to_string(&settings).unwrap();
        assert_eq!(text.matches("gamedir").count(), 2);
        assert!(text.ends_with("gamedir=E:\\Games\n"));
        fs::remove_dir_all(dir).unwrap();
    }
}
