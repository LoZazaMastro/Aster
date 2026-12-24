use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::emulator_audio::AudioLayout;
use super::emulator_ini::{clear_windows, optional_windows_value, set, set_or_add_windows, value};
use super::{managed_binary_running, managed_emulator, rom_discovery::plain_path, GraphicsPreference, GraphicsPreset, VideoCleanup};
use crate::emulator_bios::{read_firmware_config, store_firmware_config, write_emulator_config};

const EXE: &str = "pcsx2-qt.exe";
const SETTINGS: &str = "inis/PCSX2.ini";
const INITIALIZE_ERROR: &str = "Could not initialize the portable PCSX2 profile";
const CONFIG_ERROR: &str = "Could not apply the PlayStation 2 graphics settings";
const SESSION: &str = ".aster-game-graphics.json";
const AUDIO_SESSION: &str = ".aster-game-audio.json";
const FILTER_SESSION: &str = ".aster-game-texture-filter.json";
const FILTER_SECTION: &str = "EmuCore/GS";
const FILTER_KEY: &str = "filter";
const AUDIO_SECTION: &str = "SPU2/Output";
const AUDIO_KEY: &str = "ExpansionMode";
const VIDEO_KEYS: [(&str, &str); 7] = [
    ("EmuCore/GS", "upscale_multiplier"),
    ("EmuCore/GS", "AspectRatio"),
    ("EmuCore/GS", "TVShader"),
    ("EmuCore/GS", "MaxAnisotropy"),
    ("EmuCore/GS", "FullscreenMode"),
    ("EmuCore/GS", "ExclusiveFullscreenControl"),
    ("EmuCore", "EnableWideScreenPatches"),
];
static LAUNCH: Mutex<()> = Mutex::new(());

fn missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

fn version_is_supported(text: &str) -> bool {
    // A PCSX2 update may number its settings anew: that is no reason to refuse the game (see prepare).
    value(text, "UI", "SettingsVersion").is_some_and(|version| version.parse::<u32>().is_ok())
}

fn graphics(original: &str, preference: GraphicsPreference, display: Option<(u32, u32)>, native: &super::Overrides) -> Option<String> {
    if !version_is_supported(original) { return None; }
    // Keep the integer scale inside the display even for 512-line PAL output.
    let scale = match (preference.graphics, display) {
        (GraphicsPreset::Original, _) | (_, None) => 1,
        (_, Some((width, height))) => (width / 640).min(height / 512).clamp(1, 12),
    };
    let scale = scale.to_string();
    let mut updated = original.to_owned();
    for ((section, key), value) in VIDEO_KEYS.into_iter().zip([
        scale.as_str(),
        "Auto 4:3/3:2",
        if preference.crt { "5" } else { "0" },
        if preference.graphics == GraphicsPreset::Max { "8" } else { "0" },
        "",
        "0",
        if preference.widescreen { "true" } else { "false" },
    ]) {
        if !native.has(section, key) { set(&mut updated, section, key, value)?; }
    }
    Some(updated)
}

pub(crate) fn initialize_portable(root: &Path) -> Result<(), &'static str> {
    let config = root.join(SETTINGS);
    if !missing(&config) { return Ok(()); }
    if !root.join("portable.ini").is_file() || !missing(&root.join("portable.txt"))
        || !root.join("QtPlugins/platforms/qwindows.dll").is_file() || !root.join("resources").is_dir() {
        return Err(INITIALIZE_ERROR);
    }
    let mut command = Command::new(root.join(EXE));
    command.current_dir(root).args(["-portable", "-testconfig"]);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().map_err(|_| INITIALIZE_ERROR)?;
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let valid = plain_path(&config) && read_firmware_config(&config, INITIALIZE_ERROR)?
                    .as_deref().is_some_and(version_is_supported);
                return if status.success() && valid { Ok(()) } else { Err(INITIALIZE_ERROR) };
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(INITIALIZE_ERROR);
            }
        }
    }
}

/// Andrea, 11 Dec: PCSX2 started but saw no controller. Its new profile has no bindings for the pads, and its XInput
/// source is off; he turned XInput on and used automatic mapping by hand, for the first pad only. A pad with no binding
/// of its own now gets the one automatic mapping writes for the matching XInput pad (pad 1 → XInput-0, pad 2 →
/// XInput-1), as PCSX2 2.8 wrote it on his PC, except Analog: the Xbox button belongs to Aster's guide.
const PAD_BINDINGS: [(&str, &str); 26] = [
    ("Up", "DPadUp"), ("Right", "DPadRight"), ("Down", "DPadDown"), ("Left", "DPadLeft"),
    ("Triangle", "Y"), ("Circle", "B"), ("Cross", "A"), ("Square", "X"), ("Select", "Back"), ("Start", "Start"),
    ("L1", "LeftShoulder"), ("L2", "+LeftTrigger"), ("R1", "RightShoulder"), ("R2", "+RightTrigger"),
    ("L3", "LeftStick"), ("R3", "RightStick"),
    ("LUp", "-LeftY"), ("LRight", "+LeftX"), ("LDown", "+LeftY"), ("LLeft", "-LeftX"),
    ("RUp", "-RightY"), ("RRight", "+RightX"), ("RDown", "+RightY"), ("RLeft", "-RightX"),
    ("LargeMotor", "LargeMotor"), ("SmallMotor", "SmallMotor"),
];

fn sdl_binding(input: &str) -> &str {
    match input {
        "A" => "FaceSouth",
        "B" => "FaceEast",
        "X" => "FaceWest",
        "Y" => "FaceNorth",
        _ => input,
    }
}

fn uses_pad_mapping(text: &str, pad: &str, device: &str, sdl: bool, faces: bool) -> bool {
    value(text, pad, "Type") == Some("DualShock2")
        // PCSX2's own first-run mapping also binds the Analog button to Guide: it is still nobody's choice.
        && value(text, pad, "Analog").is_none_or(|analog| analog.is_empty() || (!sdl && analog == format!("{device}/Guide")))
        && PAD_BINDINGS.iter().all(|(action, input)| {
            let input = if sdl && faces { sdl_binding(input) } else { input };
            value(text, pad, action) == Some(format!("{device}/{input}").as_str())
        })
}

#[cfg(test)]
fn pad_defaults(text: &mut String, sdl_players: &[u32]) -> Option<bool> { pad_defaults_for(text, sdl_players, true) }

/// «faces»: whether the installed PCSX2 calls an SDL pad's buttons FaceSouth… (2.8 does) or A, B, X, Y. It is
/// read from the program, so a mapping Aster wrote follows the names PCSX2 uses after an update.
fn pad_defaults_for(text: &mut String, sdl_players: &[u32], faces: bool) -> Option<bool> {
    let ports = ["Pad1", "Pad2"];
    let mut automatic = [false; 2];
    let mut existing = [None, None];
    let mut available = sdl_players.to_vec();
    for (slot, &pad) in ports.iter().enumerate() {
        let bindings = PAD_BINDINGS.iter().map(|(action, _)| *action).chain(["Analog"]);
        let bindings: Vec<_> = bindings.filter_map(|action| value(text, pad, action))
            .filter(|binding| !binding.is_empty()).collect();
        existing[slot] = value(text, pad, "Cross")
            .and_then(|binding| binding.split_once('/')).map(|(device, _)| device.to_owned());
        automatic[slot] = bindings.is_empty() || existing[slot].as_deref().is_some_and(|device| {
            (device.starts_with("SDL-") && (uses_pad_mapping(text, pad, device, true, true) || uses_pad_mapping(text, pad, device, true, false)))
                || (device == format!("XInput-{slot}") && uses_pad_mapping(text, pad, device, false, false))
        });
        if !automatic[slot] {
            for binding in bindings {
                for input in binding.split(" & ").map(str::trim) {
                    if let Some((device, _)) = input.split_once('/') {
                        if let Some(player) = device.strip_prefix("SDL-").and_then(|index| index.parse::<u32>().ok()) {
                            available.retain(|candidate| *candidate != player);
                        }
                    }
                }
            }
        }
    }

    let sdl = !sdl_players.is_empty();
    let mut available = available.into_iter();
    let mut filled = false;
    for (slot, &pad) in ports.iter().enumerate() {
        if !automatic[slot] { continue; }
        let device = if sdl {
            available.next().map(|player| format!("SDL-{player}"))
        } else {
            // Keep the last SDL binding for the next reconnection and use the proven XInput
            // default only if this installation has no controller mapping yet.
            existing[slot].clone().or_else(|| Some(format!("XInput-{slot}")))
        };
        if let Some(device) = device {
            if existing[slot].as_deref() == Some(device.as_str()) && (!sdl || uses_pad_mapping(text, pad, &device, true, faces)) { continue; }
            set_or_add_windows(text, pad, "Type", "DualShock2")?;
            if value(text, pad, "Analog").is_some_and(|analog| !analog.is_empty()) { clear_windows(text, pad, "Analog")?; }
            for (action, input) in PAD_BINDINGS.iter().rev() {
                let input = if sdl && faces { sdl_binding(input) } else { input };
                set_or_add_windows(text, pad, action, &format!("{device}/{input}"))?;
            }
            set_or_add_windows(text, "InputSources", if sdl { "SDL" } else { "XInput" }, "true")?;
            filled = true;
        } else if existing[slot].is_some() {
            for (action, _) in PAD_BINDINGS { clear_windows(text, pad, action)?; }
            filled = true;
        }
    }
    Some(filled)
}

pub(super) fn native_configuration<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    args.any(|arg| matches!(arg.split('=').next(), Some("-datapath" | "-testconfig")))
}

pub(crate) fn managed(binary: &Path) -> Option<PathBuf> {
    let root = crate::emulator_portable::directory().join("pcsx2");
    (managed_emulator(binary, "pcsx2", EXE, "portable.ini") && root.ancestors().all(plain_path)
        && plain_path(binary) && missing(&root.join("portable.txt"))).then_some(root)
}

pub(super) fn prepare(
    binary: &Path, args: &[String], preference: Option<GraphicsPreference>, per_game: bool,
    display: Option<(u32, u32)>, audio: Option<AudioLayout>, filter: Option<u64>, native: &super::Overrides,
) -> Result<(Option<MutexGuard<'static, ()>>, Option<VideoCleanup>), &'static str> {
    let Some(root) = managed(binary) else { return Ok((None, None)); };
    // PCSX2's portable mode takes precedence over -datapath. Lock the owned
    // profile even for native options that opt out of Aster's graphics changes.
    let guard = lock(binary, &root)?;
    if native_configuration(args.iter().map(String::as_str)) { return Ok((Some(guard), None)); }
    crate::emulator_bios::require_managed_playstation_bios("pcsx2", binary)?;
    let config = checked_profile(&root)?;
    let original = read_firmware_config(&config, CONFIG_ERROR)?.ok_or(CONFIG_ERROR)?;
    // Andrea, 23 Dec: what works now must keep working after an emulator update. Any number other than 1
    // stopped the launch for good; now the game starts, Aster's settings are written as before, and the log
    // says the numbering changed.
    match optional_windows_value(&original, "UI", "SettingsVersion") {
        Some(Some("1")) => {}
        Some(Some(version)) if version.parse::<u32>().is_ok() => {
            crate::log::warn(&format!("pcsx2: settings version {version}, not the one Aster knows (1): its settings are written as before"));
        }
        _ => return Err(CONFIG_ERROR),
    }
    let mut launch_config = original.clone();
    for (key, value) in [("SetupWizardIncomplete", "false"), ("StartFullscreen", "true"), ("ConfirmShutdown", "false")] {
        set(&mut launch_config, "UI", key, value).ok_or(CONFIG_ERROR)?;
    }
    // Andrea, 14 Dec: «attenzione ai pulsanti che vengono mandati ai giochi dal pannello di controllo». PCSX2 reads
    // the pad even when it is not in front; paused while Aster is over it, it takes nothing.
    set_or_add_windows(&mut launch_config, "UI", "PauseOnFocusLoss", "true").ok_or(CONFIG_ERROR)?;
    // Andrea, 11 Dec: «nella configurazione di base di PCSX2 metti sempre l'avvio veloce» — no BIOS screen before the game.
    // «Fast boot» in the emulator's options, when the player changed it, is their choice and stays.
    if !native.has("EmuCore", "EnableFastBoot") {
        set_or_add_windows(&mut launch_config, "EmuCore", "EnableFastBoot", "true").ok_or(CONFIG_ERROR)?;
    }
    let mut mapped = launch_config.clone();
    // Andrea, 14 Dec: «il DualSense non è stato rilevato da PCSX2». PCSX2 numbers the pads itself, from 0 in
    // the order it opens them (its log: «Opened gamepad 1 … player id 0»). The player number Aster's own SDL
    // gives a pad is another count, and had put the DualSense on «SDL-1», a pad PCSX2 never saw.
    let sdl_players: Vec<u32> = (0..crate::guide::connected_pads().len() as u32).collect();
    let faces = super::emulator_motion::program_has(binary, "FaceSouth").unwrap_or(true);
    match pad_defaults_for(&mut mapped, &sdl_players, faces) {
        Some(true) => {
            launch_config = mapped;
            crate::log::info("pcsx2: automatic controller mapping updated");
        }
        Some(false) => {}
        None => crate::log::warn("pcsx2: could not map the controllers in PCSX2.ini"),
    }
    store_firmware_config(&config, Some(&original), &launch_config, CONFIG_ERROR)?;
    let temporary_video = match preference.map(|value| update_profile(&root, value, per_game, display, native)).transpose() {
        Ok(written) => written.unwrap_or(false),
        Err(error) => {
            crate::log::warn(&format!("pcsx2: {error}"));
            restore_profile(&root)?;
            false
        }
    };
    let temporary_audio = match audio.map(|layout| apply_session_setting(&root, AUDIO_SESSION, AUDIO_SECTION, AUDIO_KEY, audio_value(layout))).transpose() {
        Ok(written) => written.unwrap_or(false),
        Err(error) => {
            crate::log::warn(&format!("pcsx2: {error}"));
            restore_audio(&root)?;
            false
        }
    };
    let temporary_filter = if let Some(value) = filter.filter(|value| !per_game && *value <= 3) {
        match apply_session_setting(&root, FILTER_SESSION, FILTER_SECTION, FILTER_KEY, &value.to_string()) {
            Ok(written) => written,
            Err(error) => {
                crate::log::warn(&format!("pcsx2: {error}"));
                restore_filter(&root)?;
                false
            }
        }
    } else { false };
    let cleanup = (temporary_video || temporary_audio || temporary_filter).then(|| {
        let binary = binary.to_owned();
        Box::new(move || {
            if let Err(error) = prepare_setup(&binary) {
                crate::log::warn(&format!("pcsx2: {error}"));
            }
        }) as VideoCleanup
    });
    Ok((Some(guard), cleanup))
}

fn lock(binary: &Path, root: &Path) -> Result<MutexGuard<'static, ()>, &'static str> {
    let guard = LAUNCH.lock().map_err(|_| CONFIG_ERROR)?;
    if managed_binary_running(binary).map_err(|_| CONFIG_ERROR)? {
        return Err("Close the running PS2 game before starting another one");
    }
    restore_profile(root)?;
    restore_audio(root)?;
    restore_filter(root)?;
    Ok(guard)
}

pub(crate) fn prepare_setup(binary: &Path) -> Result<Option<MutexGuard<'static, ()>>, &'static str> {
    managed(binary).map(|root| lock(binary, &root)).transpose()
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SettingJournal {
    before: Option<String>,
    applied: String,
}

fn audio_value(layout: AudioLayout) -> &'static str {
    match layout {
        AudioLayout::Stereo => "Disabled",
        AudioLayout::Surround51 => "Surround51",
        AudioLayout::Surround71 => "Surround71",
    }
}

fn apply_session_setting(root: &Path, session: &str, section: &str, key: &str, applied: &str) -> Result<bool, &'static str> {
    let parent = root.join("inis");
    let config = root.join(SETTINGS);
    if missing(&config) { return Ok(false); }
    if !plain_path(&parent) || !plain_path(&config) || !config.is_file() { return Err(CONFIG_ERROR); }
    let original = read_firmware_config(&config, CONFIG_ERROR)?.ok_or(CONFIG_ERROR)?;
    if !version_is_supported(&original) { return Ok(false); }
    let before = optional_windows_value(&original, section, key).ok_or(CONFIG_ERROR)?;
    if before == Some(applied) { return Ok(false); }
    let mut next = original.clone();
    set(&mut next, section, key, applied).ok_or(CONFIG_ERROR)?;
    let journal = SettingJournal { before: before.map(str::to_owned), applied: applied.to_owned() };
    let entry = serde_json::to_string(&journal).map_err(|_| CONFIG_ERROR)?;
    write_emulator_config(&parent.join(session), None, &entry, CONFIG_ERROR)?;
    write_emulator_config(&config, Some(&original), &next, CONFIG_ERROR)?;
    Ok(true)
}

fn restore_audio(root: &Path) -> Result<(), &'static str> {
    restore_session_setting(root, AUDIO_SESSION, AUDIO_SECTION, AUDIO_KEY, |value| {
        matches!(value, "Disabled" | "Surround51" | "Surround71")
    })
}

fn restore_filter(root: &Path) -> Result<(), &'static str> {
    restore_session_setting(root, FILTER_SESSION, FILTER_SECTION, FILTER_KEY, |value| {
        matches!(value, "0" | "1" | "2" | "3")
    })
}

fn restore_session_setting(
    root: &Path, session: &str, section: &str, key: &str, valid: impl FnOnce(&str) -> bool,
) -> Result<(), &'static str> {
    let parent = root.join("inis");
    let journal = parent.join(session);
    if missing(&journal) { return Ok(()); }
    let config = root.join(SETTINGS);
    if !plain_path(&parent) || !plain_path(&journal) || !journal.is_file()
        || (!missing(&config) && (!plain_path(&config) || !config.is_file())) {
        return Err(CONFIG_ERROR);
    }
    let saved = read_firmware_config(&journal, CONFIG_ERROR)?.ok_or(CONFIG_ERROR)?;
    let entry: SettingJournal = serde_json::from_str(&saved).map_err(|_| CONFIG_ERROR)?;
    if !valid(&entry.applied)
        || entry.before.as_ref().is_some_and(|value| value.contains(['\n', '\r', '\0'])) {
        return Err(CONFIG_ERROR);
    }
    if let Some(original) = read_firmware_config(&config, CONFIG_ERROR)? {
        if !version_is_supported(&original) { return Err(CONFIG_ERROR); }
        let current = optional_windows_value(&original, section, key).ok_or(CONFIG_ERROR)?;
        if current == Some(entry.applied.as_str()) {
            let mut next = original.clone();
            match entry.before {
                Some(value) => set(&mut next, section, key, &value),
                None => clear_windows(&mut next, section, key),
            }.ok_or(CONFIG_ERROR)?;
            write_emulator_config(&config, Some(&original), &next, CONFIG_ERROR)?;
        }
    }
    fs::remove_file(journal).map_err(|_| CONFIG_ERROR)
}

fn restore_profile(root: &Path) -> Result<(), &'static str> {
    let parent = root.join("inis");
    if missing(&parent) { return Ok(()); }
    if !plain_path(&parent) || !parent.is_dir() { return Err(CONFIG_ERROR); }
    let journal = parent.join(SESSION);
    if missing(&journal) { return Ok(()); }
    let config = root.join(SETTINGS);
    if !plain_path(&journal) || !journal.is_file() || (!missing(&config) && (!plain_path(&config) || !config.is_file())) {
        return Err(CONFIG_ERROR);
    }
    let saved = read_firmware_config(&journal, CONFIG_ERROR)?.ok_or(CONFIG_ERROR)?;
    // The journal also holds what Aster applied. A value the player changed during the game
    // (no longer the applied one) is theirs and stays; journals written before keep restoring as they did.
    let (before, applied): ([Option<String>; VIDEO_KEYS.len()], Option<[Option<String>; VIDEO_KEYS.len()]>) =
        match serde_json::from_str::<([Option<String>; VIDEO_KEYS.len()], [Option<String>; VIDEO_KEYS.len()])>(&saved) {
            Ok((before, applied)) => (before, Some(applied)),
            Err(_) => (serde_json::from_str(&saved).map_err(|_| CONFIG_ERROR)?, None),
        };
    if before.iter().flatten().any(|value| value.contains(['\n', '\r', '\0'])) { return Err(CONFIG_ERROR); }
    if let Some(original) = read_firmware_config(&config, CONFIG_ERROR)? {
        if !version_is_supported(&original) { return Err(CONFIG_ERROR); }
        let mut next = original.clone();
        for (index, ((section, key), previous)) in VIDEO_KEYS.into_iter().zip(before).enumerate() {
            let current = optional_windows_value(&next, section, key).ok_or(CONFIG_ERROR)?;
            if current == previous.as_deref() { continue; }
            if applied.as_ref().is_some_and(|applied| current != applied[index].as_deref()) { continue; }
            match previous {
                Some(value) => set(&mut next, section, key, &value),
                None => clear_windows(&mut next, section, key),
            }.ok_or(CONFIG_ERROR)?;
        }
        write_emulator_config(&config, Some(&original), &next, CONFIG_ERROR)?;
    }
    fs::remove_file(journal).map_err(|_| CONFIG_ERROR)
}

fn checked_profile(root: &Path) -> Result<PathBuf, &'static str> {
    let parent = root.join("inis");
    let config = root.join(SETTINGS);
    let backup = parent.join("PCSX2.ini.aster-original");
    if !plain_path(&parent) || !parent.is_dir() || !plain_path(&config) || !config.is_file()
        || !missing(&backup) && (!plain_path(&backup) || !backup.is_file()) {
        return Err(CONFIG_ERROR);
    }
    Ok(config)
}

fn update_profile(root: &Path, preference: GraphicsPreference, per_game: bool, display: Option<(u32, u32)>, native: &super::Overrides) -> Result<bool, &'static str> {
    let config = checked_profile(root)?;
    let original = read_firmware_config(&config, CONFIG_ERROR)?.ok_or(CONFIG_ERROR)?;
    let next = graphics(&original, preference, display, native).ok_or(CONFIG_ERROR)?;
    if per_game {
        let before = VIDEO_KEYS.into_iter().map(|(section, key)|
            optional_windows_value(&original, section, key)).collect::<Option<Vec<_>>>().ok_or(CONFIG_ERROR)?;
        let applied = VIDEO_KEYS.into_iter().map(|(section, key)|
            optional_windows_value(&next, section, key)).collect::<Option<Vec<_>>>().ok_or(CONFIG_ERROR)?;
        let journal = serde_json::to_string(&(before, applied)).map_err(|_| CONFIG_ERROR)?;
        write_emulator_config(&config.with_file_name(SESSION), None, &journal, CONFIG_ERROR)?;
    }
    store_firmware_config(&config, Some(&original), &next, CONFIG_ERROR)?;
    Ok(per_game)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmapped_pads_get_the_xinput_pads_and_mapped_ones_stay() {
        let fresh = "[UI]\r\nSettingsVersion = 1\r\n[InputSources]\r\nSDL = true\r\nXInput = false\r\n[Pad1]\r\nType = DualShock2\r\n[Pad2]\r\nType = None\r\n";
        let mut text = fresh.to_owned();
        assert_eq!(pad_defaults(&mut text, &[]), Some(true));
        assert_eq!(value(&text, "Pad1", "Cross"), Some("XInput-0/A"));
        assert_eq!(value(&text, "Pad1", "L2"), Some("XInput-0/+LeftTrigger"));
        assert_eq!(value(&text, "Pad2", "Type"), Some("DualShock2"));
        assert_eq!(value(&text, "Pad2", "RLeft"), Some("XInput-1/-RightX"));
        assert_eq!(value(&text, "Pad1", "Analog"), None);
        assert_eq!(value(&text, "InputSources", "XInput"), Some("true"));
        assert_eq!(value(&text, "InputSources", "SDL"), Some("true"));
        let again = text.clone();
        assert_eq!(pad_defaults(&mut text, &[]), Some(false));
        assert_eq!(text, again);
        let mut own = "[InputSources]\nXInput = false\n[Pad1]\nType = DualShock2\nCross = SDL-0/FaceSouth\n[Pad2]\nType = DualShock2\nCross = XInput-1/A\n".to_owned();
        assert_eq!(pad_defaults(&mut own, &[]), Some(false));
        assert_eq!(value(&own, "Pad1", "Cross"), Some("SDL-0/FaceSouth"));
        assert_eq!(value(&own, "InputSources", "XInput"), Some("false"));
        let mut bare = "[UI]\nSettingsVersion = 1\n".to_owned();
        assert_eq!(pad_defaults(&mut bare, &[]), Some(true));
        assert_eq!(value(&bare, "Pad2", "Start"), Some("XInput-1/Start"));
    }
    #[test]
    fn filter_session_restores_missing_values_and_preserves_native_edits() {
        let root = std::env::temp_dir().join(format!("aster-pcsx2-filter-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let inis = root.join("inis");
        fs::create_dir(&inis).unwrap();
        let config = root.join(SETTINGS);
        let baseline = "[UI]\r\nSettingsVersion = 1\r\n[EmuCore/GS]\r\nRenderer = 12\r\n";
        fs::write(&config, baseline).unwrap();

        assert!(apply_session_setting(&root, FILTER_SESSION, FILTER_SECTION, FILTER_KEY, "0").unwrap());
        let during = fs::read_to_string(&config).unwrap();
        assert_eq!(optional_windows_value(&during, FILTER_SECTION, FILTER_KEY), Some(Some("0")));
        restore_filter(&root).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), baseline);

        fs::write(&config, format!("{baseline}filter = 2\r\n")).unwrap();
        assert!(apply_session_setting(&root, FILTER_SESSION, FILTER_SECTION, FILTER_KEY, "1").unwrap());
        let during = fs::read_to_string(&config).unwrap();
        let edited = during.replace("filter = 1", "filter = 3").replace("Renderer = 12", "Renderer = 13");
        fs::write(&config, &edited).unwrap();
        restore_filter(&root).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), edited);

        fs::remove_file(config).unwrap();
        fs::remove_dir(inis).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn changes_only_graphics_and_leaves_existing_profile_choices() {
        let baseline = "\u{feff}[UI]\r\nSettingsVersion = 1\r\nSetupWizardIncomplete = true\r\n[Folders]\r\nBios = bios\r\n[EmuCore]\r\nEnableWideScreenPatches = false\r\n[EmuCore/GS]\r\nupscale_multiplier = 1\r\nTVShader = 0\r\nRenderer = 12\r\n";
        let preference = GraphicsPreference { graphics: GraphicsPreset::Max, widescreen: true, crt: true };
        let updated = graphics(baseline, preference, Some((3840, 2160)), &Default::default()).unwrap();
        for value in ["upscale_multiplier = 4\r\n", "TVShader = 5\r\n", "EnableWideScreenPatches = true\r\n", "MaxAnisotropy = 8\r\n",
            "Renderer = 12\r\n", "SetupWizardIncomplete = true\r\n", "Bios = bios\r\n", "FullscreenMode = \r\n"] {
            assert!(updated.contains(value), "Missing {value:?}");
        }
        assert_eq!(graphics(&updated, preference, Some((3840, 2160)), &Default::default()), Some(updated));
        // A newer numbering of the settings is no reason to leave the game without Aster's graphics.
        assert!(graphics(&baseline.replace("SettingsVersion = 1", "SettingsVersion = 9"), preference, None, &Default::default()).is_some());
        assert!(graphics(&baseline.replace("SettingsVersion = 1", "SettingsVersion = new"), preference, None, &Default::default()).is_none());
        assert!(graphics(&baseline.replace("TVShader = 0", "TVShader = 0\r\nTVShader = 1"), preference, None, &Default::default()).is_none());
    }
    #[test]
    fn sdl_replaces_the_old_defaults_and_compacts_ports_without_changing_user_bindings() {
        let mut ini = "[Pad1]
Type = DualShock2
[Pad2]
Type = None
".to_owned();
        assert_eq!(pad_defaults(&mut ini, &[]), Some(true));
        assert_eq!(pad_defaults(&mut ini, &[3, 0]), Some(true));
        assert_eq!(value(&ini, "Pad1", "Cross"), Some("SDL-3/FaceSouth"));
        assert_eq!(value(&ini, "Pad2", "Cross"), Some("SDL-0/FaceSouth"));
        assert_eq!(value(&ini, "InputSources", "SDL"), Some("true"));
        assert_eq!(pad_defaults(&mut ini, &[0]), Some(true));
        assert_eq!(value(&ini, "Pad1", "Cross"), Some("SDL-0/FaceSouth"));
        assert_eq!(value(&ini, "Pad2", "Cross"), None);
        assert_eq!(pad_defaults(&mut ini, &[0]), Some(false));

        set_or_add_windows(&mut ini, "Pad1", "Cross", "SDL-0/FaceEast").unwrap();
        assert_eq!(pad_defaults(&mut ini, &[0]), Some(false));
        assert_eq!(value(&ini, "Pad1", "Cross"), Some("SDL-0/FaceEast"));
        assert_eq!(pad_defaults(&mut ini, &[0, 4]), Some(true));
        assert_eq!(value(&ini, "Pad2", "Cross"), Some("SDL-4/FaceSouth"));
        // A PCSX2 that names the buttons the other way: Aster's own mapping follows, the player's stays.
        assert_eq!(pad_defaults_for(&mut ini, &[0, 4], false), Some(true));
        assert_eq!(value(&ini, "Pad1", "Cross"), Some("SDL-0/FaceEast"));
        assert_eq!(value(&ini, "Pad2", "Cross"), Some("SDL-4/A"));
        assert_eq!(pad_defaults_for(&mut ini, &[0, 4], false), Some(false));
        assert_eq!(pad_defaults(&mut ini, &[0, 4]), Some(true));
        assert_eq!(value(&ini, "Pad2", "Cross"), Some("SDL-4/FaceSouth"));
        // New numbering of the settings: still a profile Aster can work with.
        assert!(version_is_supported("[UI]\nSettingsVersion = 2\n"));
        assert!(!version_is_supported("[UI]\nInhibitScreensaver = true\n"));
    }
}
