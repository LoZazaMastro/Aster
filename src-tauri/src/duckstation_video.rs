use std::fmt::Write;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use super::emulator_ini::{clear_exact, exact_section_entries, exact_value as value, optional_exact_value, set_or_add};
use super::{managed_binary_running, managed_emulator, rom_discovery::plain_path, GraphicsPreference, GraphicsPreset, VideoCleanup};
use crate::emulator_bios::{read_firmware_config, store_firmware_config, write_emulator_config};

const EXE: &str = "duckstation-qt-x64-ReleaseLTCG.exe";
const CONFIG_ERROR: &str = "Could not prepare the DuckStation configuration";
const SHADER: &str = "crt-lottes";
const CONFIG: &str = "settings.ini";
const SESSION: &str = ".aster-game-graphics.json";
const SHADER_STAGE: &str = "PostProcessing/Stage1";
const FILTER_KEY: (&str, &str) = ("GPU", "TextureFilter");
static LAUNCH: Mutex<()> = Mutex::new(());

const VIDEO_KEYS: [(&str, &str); 6] = [
    ("GPU", "ResolutionScale"),
    ("GPU", "WidescreenHack"),
    ("GPU", "FullscreenMode"),
    ("Display", "AspectRatio"),
    ("Display", "Force4_3For24Bit"),
    ("Display", "ExclusiveFullscreenControl"),
];

const CRT_KEYS: [(&str, &str); 5] = [
    ("PostProcessing", "Enabled"),
    ("PostProcessing", "StageCount"),
    (SHADER_STAGE, "ShaderName"),
    (SHADER_STAGE, "StageEnabled"),
    ("Aster", "CRTShader"),
];

#[derive(Deserialize, Serialize)]
struct SessionGraphics {
    video: Option<SessionVideo>,
    shader: Option<SessionShader>,
    texture: Option<SessionTexture>,
}

#[derive(Deserialize, Serialize)]
struct SessionTexture {
    before: Option<String>,
    applied: String,
}

#[derive(Deserialize, Serialize)]
struct SessionVideo {
    before: [Option<String>; VIDEO_KEYS.len()],
    applied: [Option<String>; VIDEO_KEYS.len()],
}

#[derive(Deserialize, Serialize)]
struct SessionShader {
    before: [Option<String>; CRT_KEYS.len()],
    applied: [Option<String>; CRT_KEYS.len()],
    stage: Vec<(String, String)>,
}

enum CrtSource {
    BuiltIn,
    Unavailable,
    User,
}

fn missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

fn initial_config() -> String {
    // DuckStation creates its keyboard defaults only when the file is absent.
    // Provide the first SDL gamepad alongside the keyboard in a new Aster profile.
    let mut text = "[Main]\nSetupWizardIncomplete = true\n\n[InputSources]\nSDL = true\n\n[Pad1]\nType = AnalogController\n".to_owned();
    for (action, keyboard, controller) in [
        ("Cross", "K", "A"), ("Circle", "L", "B"), ("Square", "J", "X"), ("Triangle", "I", "Y"),
        ("Up", "UpArrow", "DPadUp"), ("Down", "DownArrow", "DPadDown"),
        ("Left", "LeftArrow", "DPadLeft"), ("Right", "RightArrow", "DPadRight"),
        ("Start", "Enter", "Start"), ("Select", "Backspace", "Back"),
        ("L1", "Q", "LeftShoulder"), ("R1", "E", "RightShoulder"),
        ("L2", "1", "+LeftTrigger"), ("R2", "3", "+RightTrigger"),
        ("L3", "2", "LeftStick"), ("R3", "4", "RightStick"),
        ("LUp", "W", "-LeftY"), ("LDown", "S", "+LeftY"), ("LLeft", "A", "-LeftX"), ("LRight", "D", "+LeftX"),
        ("RUp", "T", "-RightY"), ("RDown", "G", "+RightY"), ("RLeft", "F", "-RightX"), ("RRight", "H", "+RightX"),
    ] {
        let _ = writeln!(text, "{action} = Keyboard/{keyboard}\n{action} = SDL-0/{controller}");
    }
    text.push_str("\n[Hotkeys]\nFastForward = Keyboard/Tab\nLoadSelectedSaveState = Keyboard/F1\nOpenPauseMenu = Keyboard/Escape\nSaveSelectedSaveState = Keyboard/F2\nScreenshot = Keyboard/F10\nSelectNextSaveStateSlot = Keyboard/F4\nSelectPreviousSaveStateSlot = Keyboard/F3\nToggleFullscreen = Keyboard/F11\nTogglePause = Keyboard/Space\n");
    text
}

/// Andrea, 23 Dec: «Sistemali tutti». The pad was written once, when the profile was born, and never looked at
/// again: a profile DuckStation made itself had only the keyboard, a second pad had no player, and the names
/// were the ones of the DuckStation of that day. Before every launch now: each connected pad gets a player
/// (first pad player 1, second player 2), with the button names the installed DuckStation uses. The keyboard
/// lines stay beside the pad's. A player whose mapping was made in DuckStation is not touched.
const PAD_INPUTS: [(&str, &str); 24] = [
    ("Cross", "A"), ("Circle", "B"), ("Square", "X"), ("Triangle", "Y"),
    ("Up", "DPadUp"), ("Down", "DPadDown"), ("Left", "DPadLeft"), ("Right", "DPadRight"),
    ("Start", "Start"), ("Select", "Back"), ("L1", "LeftShoulder"), ("R1", "RightShoulder"),
    ("L2", "+LeftTrigger"), ("R2", "+RightTrigger"), ("L3", "LeftStick"), ("R3", "RightStick"),
    ("LUp", "-LeftY"), ("LDown", "+LeftY"), ("LLeft", "-LeftX"), ("LRight", "+LeftX"),
    ("RUp", "-RightY"), ("RDown", "+RightY"), ("RLeft", "-RightX"), ("RRight", "+RightX"),
];

fn pad_lines(device: &str, faces: bool) -> Vec<(String, String)> {
    let mut lines: Vec<(String, String)> = PAD_INPUTS.iter().map(|(action, input)| {
        let input = match *input {
            "A" if faces => "FaceSouth", "B" if faces => "FaceEast", "X" if faces => "FaceWest", "Y" if faces => "FaceNorth",
            input => input,
        };
        ((*action).to_owned(), format!("{device}/{input}"))
    }).collect();
    lines.sort();
    lines
}

fn pads(original: &str, connected: usize, faces: bool) -> Option<String> {
    if connected == 0 { return None; }
    let newline = if original.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = original.lines().map(str::to_owned).collect();
    let ports = ["Pad1", "Pad2"];
    let entry = |line: &str| line.split_once('=').map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()));
    let action = |key: &str| PAD_INPUTS.iter().any(|(action, _)| *action == key);
    let span = |lines: &[String], port: &str| {
        let start = lines.iter().position(|line| line.trim() == format!("[{port}]"))?;
        let end = lines[start + 1..].iter().position(|line| line.trim_start().starts_with('['))
            .map_or(lines.len(), |at| start + 1 + at);
        Some((start + 1, end))
    };
    let mut owned = [false; 2];
    let mut free: Vec<usize> = (0..connected).collect();
    for (slot, port) in ports.iter().enumerate() {
        let bound: Vec<(String, String)> = span(&lines, port).map(|(start, end)| {
            lines[start..end].iter().filter_map(|line| entry(line)).filter(|(key, _)| action(key)).collect()
        }).unwrap_or_default();
        let mut sdl: Vec<(String, String)> = bound.iter().filter(|(_, value)| value.starts_with("SDL-") && !value.contains('&')).cloned().collect();
        sdl.sort();
        let other = bound.iter().any(|(_, value)| {
            !value.is_empty() && (value.contains('&') || !(value.starts_with("SDL-") || value.starts_with("Keyboard/")))
        });
        let device = sdl.first().and_then(|(_, value)| value.split_once('/')).map(|(device, _)| device.to_owned());
        owned[slot] = !other && device.as_deref().is_none_or(|device| [false, true].iter().any(|faces| sdl == pad_lines(device, *faces)));
        if owned[slot] { continue; }
        for (_, value) in &bound {
            for input in value.split('&').map(str::trim) {
                let index = input.strip_prefix("SDL-").and_then(|rest| rest.split_once('/')).and_then(|(index, _)| index.parse::<usize>().ok());
                if let Some(index) = index { free.retain(|candidate| *candidate != index); }
            }
        }
    }
    let mut changed = false;
    let mut free = free.into_iter();
    for (slot, port) in ports.iter().enumerate() {
        if !owned[slot] { continue; }
        let Some(index) = free.next() else { continue };
        let wanted = pad_lines(&format!("SDL-{index}"), faces);
        let (start, end) = match span(&lines, port) {
            Some(span) => span,
            None => {
                if lines.last().is_some_and(|line| !line.trim().is_empty()) { lines.push(String::new()); }
                lines.push(format!("[{port}]"));
                (lines.len(), lines.len())
            }
        };
        let mut current: Vec<(String, String)> = lines[start..end].iter().filter_map(|line| entry(line))
            .filter(|(key, value)| action(key) && value.starts_with("SDL-")).collect();
        current.sort();
        let same = current == wanted;
        let typed = lines[start..end].iter().filter_map(|line| entry(line))
            .any(|(key, value)| key == "Type" && !value.is_empty() && value != "None");
        if same && typed { continue; }
        let mut next: Vec<String> = lines[start..end].iter().filter(|line| entry(line).is_none_or(|(key, value)| {
            !(!same && action(&key) && value.starts_with("SDL-")) && !(!typed && key == "Type")
        })).cloned().collect();
        while next.last().is_some_and(|line| line.trim().is_empty()) { next.pop(); }
        if !typed { next.push("Type = AnalogController".into()); }
        if !same { next.extend(wanted.iter().map(|(action, value)| format!("{action} = {value}"))); }
        if end < lines.len() { next.push(String::new()); }
        lines.splice(start..end, next);
        changed = true;
    }
    if !changed { return None; }
    let mut text = lines.join(newline);
    text.push_str(newline);
    let source = optional_exact_value(&text, "InputSources", "SDL")?.is_none();
    if source { set_or_add(&mut text, "InputSources", "SDL", "true")?; }
    Some(text)
}

pub(crate) fn initialize_portable(root: &Path) -> Result<(), &'static str> {
    let config = root.join(CONFIG);
    if missing(&config) {
        store_firmware_config(&config, None, &initial_config(), CONFIG_ERROR)?;
    }
    Ok(())
}

fn graphics(original: &str, preference: GraphicsPreference, display: Option<(u32, u32)>, source: CrtSource, native: &super::Overrides) -> Option<String> {
    let scale = match (preference.graphics, display) {
        (GraphicsPreset::Original, _) | (_, None) => 1,
        // PAL titles can render 640×512. Keep the integer scale inside the monitor.
        (_, Some((width, height))) => (width / 640).min(height / 512).clamp(1, 16),
    };
    let widescreen = preference.widescreen;
    let mut updated = original.to_owned();
    let scale = scale.to_string();
    let wide = if widescreen { "true" } else { "false" };
    for ((group, key), value) in VIDEO_KEYS.into_iter().zip([
        scale.as_str(), wide, "", if widescreen { "16:9" } else { "Auto (Game Native)" }, wide, "Disallowed",
    ]) {
        if !native.has(group, key) { set_or_add(&mut updated, group, key, value)?; }
    }

    let has_shader = match source {
        CrtSource::User => return Some(updated),
        CrtSource::BuiltIn => true,
        CrtSource::Unavailable => false,
    };
    let stage = SHADER_STAGE;
    let count = value(original, "PostProcessing", "StageCount");
    let shader = value(original, stage, "ShaderName");
    let owned = value(original, "Aster", "CRTShader") == Some(SHADER);
    if preference.crt && has_shader && matches!(count, None | Some("0")) && shader.is_none() {
        set_or_add(&mut updated, "PostProcessing", "StageCount", "1")?;
        set_or_add(&mut updated, stage, "ShaderName", SHADER)?;
        set_or_add(&mut updated, stage, "StageEnabled", "true")?;
        set_or_add(&mut updated, "PostProcessing", "Enabled", "true")?;
        set_or_add(&mut updated, "Aster", "CRTShader", SHADER)?;
    } else if owned && count == Some("1") && shader == Some(SHADER) {
        let enabled = preference.crt && has_shader;
        set_or_add(&mut updated, "PostProcessing", "Enabled", &enabled.to_string())?;
        if enabled { set_or_add(&mut updated, stage, "StageEnabled", "true")?; }
    }
    Some(updated)
}

pub(super) fn native_configuration<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    args.any(|arg| matches!(arg, "-setupwizard" | "-bigpicture"))
}

pub(super) fn managed(binary: &Path) -> Option<PathBuf> {
    let root = crate::emulator_portable::directory().join("duckstation");
    (managed_emulator(binary, "duckstation", EXE, "portable.txt") && root.ancestors().all(plain_path)
        && plain_path(binary) && plain_path(&root.join("portable.txt"))).then_some(root)
}

pub(super) fn prepare(
    binary: &Path, args: &[String], preference: Option<GraphicsPreference>, per_game: bool, display: Option<(u32, u32)>,
    texture: Option<&str>, native: &super::Overrides,
) -> Result<(Option<MutexGuard<'static, ()>>, Option<VideoCleanup>), &'static str> {
    let Some(root) = managed(binary) else { return Ok((None, None)); };
    let guard = lock(binary, &root)?;
    if native_configuration(args.iter().map(String::as_str)) { return Ok((Some(guard), None)); }
    crate::emulator_bios::require_managed_playstation_bios("duckstation", binary)?;
    let config = root.join(CONFIG);
    let original = read_firmware_config(&config, CONFIG_ERROR)?;
    let mut launch_config = original.clone().unwrap_or_else(initial_config);
    for (key, value) in [("SetupWizardIncomplete", "false"), ("StartFullscreen", "true"), ("ConfirmPowerOff", "false"),
        // Andrea, 14 Dec: «attenzione ai pulsanti che vengono mandati ai giochi dal pannello di controllo». The
        // emulator reads the pad even when it is not in front; paused while Aster is over it, it takes nothing.
        ("PauseOnFocusLoss", "true")] {
        set_or_add(&mut launch_config, "Main", key, value).ok_or(CONFIG_ERROR)?;
    }
    // The button names are read from the installed program (emulator_motion::program_has).
    let faces = super::emulator_motion::program_has(binary, "FaceSouth").unwrap_or(false);
    if let Some(next) = pads(&launch_config, crate::guide::connected_pads().len(), faces) {
        launch_config = next;
        crate::log::info("duckstation: controller mapping updated");
    }
    store_firmware_config(&config, original.as_deref(), &launch_config, CONFIG_ERROR)?;
    let texture = texture.filter(|value| !per_game && supported_filter(value));
    if preference.is_none() && texture.is_none() {
        return Ok((Some(guard), None));
    }
    let temporary = match update_profile(&root, preference, per_game, display, texture, native) {
        Ok(written) => written,
        Err(error) => {
            crate::log::warn(&format!("duckstation: {error}"));
            restore_profile(&root)?;
            false
        }
    };
    let cleanup = temporary.then(|| {
        let binary = binary.to_owned();
        Box::new(move || {
            if let Err(error) = prepare_setup(&binary) {
                crate::log::warn(&format!("duckstation: {error}"));
            }
        }) as VideoCleanup
    });
    Ok((Some(guard), cleanup))
}

fn lock(binary: &Path, root: &Path) -> Result<MutexGuard<'static, ()>, &'static str> {
    let guard = LAUNCH.lock().map_err(|_| CONFIG_ERROR)?;
    if managed_binary_running(binary).map_err(|_| CONFIG_ERROR)? {
        return Err("Close the running PlayStation game before starting another one");
    }
    restore_profile(root)?;
    Ok(guard)
}

pub(crate) fn prepare_setup(binary: &Path) -> Result<Option<MutexGuard<'static, ()>>, &'static str> {
    managed(binary).map(|root| lock(binary, &root)).transpose()
}

fn supported_filter(value: &str) -> bool {
    matches!(value, "Nearest" | "BilinearBinAlpha")
}

fn read_values<const N: usize>(text: &str, keys: [(&str, &str); N]) -> Result<[Option<String>; N], &'static str> {
    let values = keys.into_iter().map(|(section, key)| {
        optional_exact_value(text, section, key).map(|value| value.map(str::to_owned))
    }).collect::<Option<Vec<_>>>().ok_or(CONFIG_ERROR)?;
    values.try_into().map_err(|_| CONFIG_ERROR)
}

fn restore_key(text: &mut String, (section, key): (&str, &str), value: Option<&str>) -> Result<(), &'static str> {
    if value.is_some_and(|value| value.contains(['\n', '\r', '\0'])) { return Err(CONFIG_ERROR); }
    if optional_exact_value(text, section, key).ok_or(CONFIG_ERROR)? == value { return Ok(()); }
    match value {
        Some(value) => set_or_add(text, section, key, value),
        None => clear_exact(text, section, key),
    }.ok_or(CONFIG_ERROR)
}

fn restore_shader(text: &mut String, session: SessionShader) -> Result<(), &'static str> {
    let current = read_values(text, CRT_KEYS)?;
    if current == session.before { return Ok(()); }
    let stage = exact_section_entries(text, SHADER_STAGE).ok_or(CONFIG_ERROR)?;
    let same_stage = stage.into_iter().eq(session.stage.iter().map(|(key, value)| (key.as_str(), value.as_str())));
    if current == session.applied && same_stage {
        for (key, previous) in CRT_KEYS.into_iter().zip(session.before) {
            restore_key(text, key, previous.as_deref())?;
        }
    } else if session.before[2].is_none() {
        // A newly created chain can be edited in DuckStation while the game is open.
        // Keep the edited chain and release Aster's ownership.
        if current[4] == session.applied[4] && current[4] != session.before[4] {
            restore_key(text, CRT_KEYS[4], session.before[4].as_deref())?;
        }
    } else if (1..=2).chain([4]).all(|index| current[index] == session.applied[index]) {
        for index in [0, 3] {
            if current[index] == session.applied[index] {
                restore_key(text, CRT_KEYS[index], session.before[index].as_deref())?;
            }
        }
    }
    Ok(())
}

fn restore_profile(root: &Path) -> Result<(), &'static str> {
    let journal = root.join(SESSION);
    if missing(&journal) { return Ok(()); }
    let config = root.join(CONFIG);
    if !plain_path(&journal) || !journal.is_file() || (!missing(&config) && (!plain_path(&config) || !config.is_file())) {
        return Err(CONFIG_ERROR);
    }
    let text = read_firmware_config(&journal, CONFIG_ERROR)?.ok_or(CONFIG_ERROR)?;
    let session: SessionGraphics = serde_json::from_str(&text).map_err(|_| CONFIG_ERROR)?;
    if let Some(original) = read_firmware_config(&config, CONFIG_ERROR)? {
        let mut next = original.clone();
        if let Some(video) = session.video {
            let current = read_values(&next, VIDEO_KEYS)?;
            for (index, key) in VIDEO_KEYS.into_iter().enumerate() {
                // A different value in the base INI can be a choice made during play.
                if current[index] == video.applied[index] {
                    restore_key(&mut next, key, video.before[index].as_deref())?;
                }
            }
        }
        if let Some(shader) = session.shader { restore_shader(&mut next, shader)?; }
        if let Some(texture) = session.texture {
            if !supported_filter(&texture.applied) { return Err(CONFIG_ERROR); }
            let current = optional_exact_value(&next, FILTER_KEY.0, FILTER_KEY.1).ok_or(CONFIG_ERROR)?;
            if current == Some(texture.applied.as_str()) {
                restore_key(&mut next, FILTER_KEY, texture.before.as_deref())?;
            }
        }
        write_emulator_config(&config, Some(&original), &next, CONFIG_ERROR)?;
    }
    fs::remove_file(journal).map_err(|_| CONFIG_ERROR)
}

fn update_profile(
    root: &Path, preference: Option<GraphicsPreference>, per_game: bool, display: Option<(u32, u32)>,
    texture: Option<&str>, native: &super::Overrides,
) -> Result<bool, &'static str> {
    let config = root.join(CONFIG);
    let backup = root.join("settings.ini.aster-original");
    if [config.as_path(), backup.as_path()].into_iter()
        .any(|path| !missing(path) && (!plain_path(path) || !path.is_file())) {
        return Err(CONFIG_ERROR);
    }
    let original = read_firmware_config(&config, CONFIG_ERROR)?;
    let base = original.as_deref().map_or_else(initial_config, str::to_owned);
    let user_shaders = root.join(value(&base, "Folders", "Shaders").filter(|dir| !dir.is_empty()).unwrap_or("shaders"));
    let shader_source = if user_shaders.join("crt-lottes.glsl").is_file()
        || user_shaders.join("slang/crt-lottes.slangp").is_file()
        || user_shaders.join("reshade/Shaders/crt-lottes.fx").is_file() {
        CrtSource::User
    } else if root.join("resources/shaders/crt-lottes.glsl").is_file() {
        CrtSource::BuiltIn
    } else {
        CrtSource::Unavailable
    };
    let mut updated = match preference {
        Some(preference) => graphics(&base, preference, display, shader_source, native).ok_or(CONFIG_ERROR)?,
        None => base.clone(),
    };
    let mut session = SessionGraphics { video: None, shader: None, texture: None };
    if per_game && preference.is_some() {
        let before = read_values(&base, CRT_KEYS)?;
        let applied = read_values(&updated, CRT_KEYS)?;
        let shader = if before == applied {
            None
        } else {
            let stage = exact_section_entries(&updated, SHADER_STAGE).ok_or(CONFIG_ERROR)?
                .into_iter().map(|(key, value)| (key.to_owned(), value.to_owned())).collect();
            Some(SessionShader { before, applied, stage })
        };
        let video = SessionVideo {
            before: read_values(&base, VIDEO_KEYS)?,
            applied: read_values(&updated, VIDEO_KEYS)?,
        };
        session.video = Some(video);
        session.shader = shader;
    }
    if let Some(texture) = texture {
        let before = optional_exact_value(&updated, FILTER_KEY.0, FILTER_KEY.1).ok_or(CONFIG_ERROR)?;
        if before != Some(texture) {
            session.texture = Some(SessionTexture { before: before.map(str::to_owned), applied: texture.to_owned() });
            set_or_add(&mut updated, FILTER_KEY.0, FILTER_KEY.1, texture).ok_or(CONFIG_ERROR)?;
        }
    }
    let scoped = session.video.is_some() || session.texture.is_some();
    if scoped {
        let text = serde_json::to_string(&session).map_err(|_| CONFIG_ERROR)?;
        write_emulator_config(&root.join(SESSION), None, &text, CONFIG_ERROR)?;
    }
    if preference.is_some() {
        store_firmware_config(&config, original.as_deref(), &updated, CONFIG_ERROR)?;
    } else if scoped {
        write_emulator_config(&config, original.as_deref(), &updated, CONFIG_ERROR)?;
    }
    Ok(scoped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_session_keeps_sprite_settings_and_can_read_old_journals() {
        let root = std::env::temp_dir().join(format!("aster-duckstation-filter-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let config = root.join(CONFIG);
        let baseline = "[GPU]\r\nTextureFilter = Nearest\r\nSpriteTextureFilter = Nearest\r\n";
        fs::write(&config, baseline).unwrap();
        assert!(update_profile(&root, None, false, None, Some("BilinearBinAlpha"), &Default::default()).unwrap());
        let during = fs::read_to_string(&config).unwrap();
        assert_eq!(during, baseline.replacen("TextureFilter = Nearest", "TextureFilter = BilinearBinAlpha", 1));
        restore_profile(&root).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), baseline);

        let old = serde_json::json!({"video":{"before":[null,null,null,null,null,null],
            "applied":[null,null,null,null,null,null]},"shader":null});
        fs::write(root.join(SESSION), old.to_string()).unwrap();
        restore_profile(&root).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), baseline);
        assert!(!root.join("settings.ini.aster-original").exists());
        fs::remove_file(config).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn new_profile_remains_configurable_and_includes_keyboard_and_gamepad() {
        let initial = initial_config();
        assert_eq!(value(&initial, "Main", "SetupWizardIncomplete"), Some("true"));
        assert!(initial.contains("Cross = Keyboard/K\nCross = SDL-0/A\n"));
        assert!(initial.contains("L2 = Keyboard/1\nL2 = SDL-0/+LeftTrigger\n"));
        assert_eq!(value(&initial, "Hotkeys", "OpenPauseMenu"), Some("Keyboard/Escape"));
    }

    #[test]
    fn every_connected_pad_gets_a_player_and_a_mapping_made_in_duckstation_stays() {
        let initial = initial_config();
        // Aster's first profile already holds the first pad: nothing to write for one pad.
        assert!(pads(&initial, 1, false).is_none());
        assert!(pads(&initial, 0, false).is_none());
        // A second pad: player 2 is born, player 1 is as it was.
        let two = pads(&initial, 2, false).unwrap();
        assert!(two.contains("[Pad2]\nType = AnalogController\n"));
        assert!(two.contains("Cross = SDL-1/A\n"));
        assert!(two.contains("Cross = Keyboard/K\nCross = SDL-0/A\n"));
        assert!(pads(&two, 2, false).is_none());
        assert!(pads(&two, 1, false).is_none());
        // A profile DuckStation made itself: keyboard only, a controller port with nothing on it.
        let theirs = "[Main]\r\nStartFullscreen = true\r\n\r\n[Pad1]\r\nType = AnalogController\r\nCross = Keyboard/K\r\n\r\n[Pad2]\r\nType = None\r\n\r\n[Hotkeys]\r\nTogglePause = Keyboard/Space\r\n";
        let filled = pads(theirs, 2, false).unwrap();
        assert!(filled.contains("[Pad1]\r\nType = AnalogController\r\nCross = Keyboard/K\r\nCircle = SDL-0/B\r\n"));
        assert!(filled.contains("Cross = SDL-0/A\r\n"));
        assert!(filled.contains("[Pad2]\r\nType = AnalogController\r\nCircle = SDL-1/B\r\n"));
        assert!(!filled.contains("Type = None"));
        assert!(filled.contains("\r\n\r\n[Hotkeys]\r\nTogglePause = Keyboard/Space\r\n"));
        assert_eq!(value(&filled, "InputSources", "SDL"), Some("true"));
        assert!(pads(&filled, 2, false).is_none());
        // A DuckStation that names the buttons the other way: Aster's lines follow.
        let renamed = pads(&filled, 2, true).unwrap();
        assert!(renamed.contains("Cross = SDL-0/FaceSouth\r\n") && renamed.contains("Cross = SDL-1/FaceSouth\r\n"));
        assert!(!renamed.contains("SDL-0/A\r\n"));
        assert!(pads(&renamed, 2, true).is_none());
        // A mapping made in DuckStation: that player is left alone and its pad is not given to another.
        let mine = filled.replace("Cross = SDL-0/A\r\n", "Cross = SDL-0/B\r\n");
        assert!(pads(&mine, 2, false).is_none());
        let other = theirs.replace("Cross = Keyboard/K\r\n", "Cross = XInput-0/A\r\n");
        let second = pads(&other, 2, false).unwrap();
        assert!(second.contains("[Pad1]\r\nType = AnalogController\r\nCross = XInput-0/A\r\n\r\n[Pad2]"));
        assert!(second.contains("[Pad2]\r\nType = AnalogController\r\nCircle = SDL-0/B\r\n"));
    }

    #[test]
    fn applies_resolution_and_crt_without_replacing_custom_shader_chains() {
        let original = "[Main]\r\nSetupWizardIncomplete = false\r\n[GPU]\r\nResolutionScale = 1\r\n";
        let preference = GraphicsPreference { graphics: GraphicsPreset::Sharp, widescreen: true, crt: true };
        let next = graphics(original, preference, Some((3840, 2160)), CrtSource::BuiltIn, &Default::default()).unwrap();
        assert_eq!(value(&next, "GPU", "ResolutionScale"), Some("4"));
        assert_eq!(value(&next, "PostProcessing/Stage1", "ShaderName"), Some("crt-lottes"));
        assert_eq!(value(&next, "Display", "AspectRatio"), Some("16:9"));
        assert_eq!(value(&next, "Main", "SetupWizardIncomplete"), Some("false"));
        let off = GraphicsPreference { crt: false, ..preference };
        let next = graphics(&next, off, Some((3840, 2160)), CrtSource::BuiltIn, &Default::default()).unwrap();
        assert_eq!(value(&next, "PostProcessing", "Enabled"), Some("false"));
        let custom = "[PostProcessing]\nEnabled = true\nStageCount = 1\n[PostProcessing/Stage1]\nShaderName = UserShader\nParam = 17\n";
        let kept = graphics(custom, off, Some((3840, 2160)), CrtSource::BuiltIn, &Default::default()).unwrap();
        assert!(kept.starts_with(custom));
        let manual_lottes = custom.replace("UserShader", "crt-lottes") + "StageEnabled = false\n";
        assert!(graphics(&manual_lottes, preference, None, CrtSource::BuiltIn, &Default::default()).unwrap().starts_with(&manual_lottes));
        let mixed_case = "[gpu]\nResolutionScale = 1\n[GPU]\nresolutionscale = 3\nResolutionScale = 2 ; keep\n[PostProcessing]\nStageCount = 0 ; start with no stages\n";
        let updated = graphics(mixed_case, preference, Some((3840, 2160)), CrtSource::BuiltIn, &Default::default()).unwrap();
        assert!(updated.contains("[gpu]\nResolutionScale = 1\n"));
        assert!(updated.contains("resolutionscale = 3\nResolutionScale = 4 ; keep\n"));
        assert!(updated.contains("StageCount = 1 ; start with no stages\n"));
        let unavailable = graphics(original, preference, Some((3840, 2160)), CrtSource::Unavailable, &Default::default()).unwrap();
        assert_eq!(value(&unavailable, "PostProcessing", "Enabled"), None);
    }
}
