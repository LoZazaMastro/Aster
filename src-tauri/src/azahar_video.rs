use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use super::emulator_ini::{clear_windows, optional_windows_value, set_or_add_windows};
use super::{managed_binary_running, managed_emulator_root, rom_discovery::plain_path, GraphicsPreference, GraphicsPreset, VideoCleanup};
use crate::emulator_bios::{read_firmware_config, store_firmware_config, write_emulator_config};

const CONFIG_ERROR: &str = "Could not apply the Nintendo 3DS graphics settings";
const RENDERER: &str = "Renderer";
const KEYS: [&str; 2] = ["resolution_factor", "resolution_factor\\default"];
const SESSION: &str = ".aster-game-graphics.json";
static LAUNCH: Mutex<()> = Mutex::new(());

#[derive(Deserialize, Serialize)]
struct SessionGraphics {
    before: [Option<String>; 2],
}

pub(super) fn managed(binary: &Path) -> Option<PathBuf> {
    managed_emulator_root(binary, "azahar", "azahar.exe")?;
    let root = crate::emulator_portable::directory().join("azahar");
    let user = root.join("user");
    (root.ancestors().all(plain_path) && plain_path(binary) && plain_path(&user) && user.is_dir()).then_some(user)
}

pub(super) fn prepare(
    binary: &Path, args: &mut Vec<String>, rom: &str, preference: Option<GraphicsPreference>, per_game: bool, display: Option<(u32, u32)>,
) -> Result<(Option<MutexGuard<'static, ()>>, Option<VideoCleanup>), &'static str> {
    let Some(user) = managed(binary) else { return Ok((None, None)); };
    let Some(index) = args.iter().rposition(|arg| arg == rom) else { return Ok((None, None)); };
    // The Qt launcher recognizes a game path only in the final argument.
    let game = args.remove(index);
    if args.last().is_some_and(|arg| matches!(arg.as_str(), "--dump-video" | "-d" | "--gdbport" | "-g"
        | "--install" | "-i" | "--movie-play" | "-p" | "--movie-record" | "-r" | "--movie-record-author" | "-a" | "--multiplayer" | "-m")) {
        return Err("Invalid launch options");
    }
    if !args.iter().any(|arg| matches!(arg.as_str(), "-f" | "--fullscreen" | "-w" | "--windowed")) {
        args.insert(0, "--fullscreen".into());
    }
    args.push(game);
    let guard = lock(binary, &user)?;
    let file = config_file(&user)?;
    let original = read_firmware_config(&file, CONFIG_ERROR)?;
    let mut launch_config = original.clone().unwrap_or_default();
    for key in ["confirmClose", "confirmClose\\default"] {
        set_or_add_windows(&mut launch_config, "UI", key, "false").ok_or(CONFIG_ERROR)?;
    }
    // Which SDL this Azahar is built with, read from the program: never assumed (emulator_motion::uses_sdl3).
    let sdl3 = binary.parent().zip(binary.file_name().and_then(|name| name.to_str()))
        .is_some_and(|(folder, program)| super::emulator_motion::uses_sdl3(folder, program));
    if sdl3 { crate::log::info("azahar: built with SDL 3, pads named its way"); }
    let sony = super::emulator_motion::sony_guid(false, sdl3);
    if let Some(next) = motion_config(&launch_config, sony.as_deref()) {
        launch_config = next;
    }
    // Andrea, 17 Dec: «Azahar assegna i pad solo ai controller Sony» → «sistema».
    let pad = super::emulator_motion::azahar_pad_guid(sdl3);
    if let Some(next) = buttons_config_for(&launch_config, pad.as_deref(), sdl3) {
        launch_config = next;
    }
    store_firmware_config(&file, original.as_deref(), &launch_config, CONFIG_ERROR)?;
    let Some(preference) = preference else { return Ok((Some(guard), None)); };
    let temporary = match update_profile(&user, preference.graphics, per_game, display) {
        Ok(written) => written,
        Err(error) => {
            crate::log::warn(&format!("azahar: {error}"));
            // A failed write may have published the file before verification failed.
            restore_profile(&user)?;
            false
        }
    };
    let cleanup = temporary.then(|| {
        let binary = binary.to_owned();
        Box::new(move || {
            if let Err(error) = prepare_setup(&binary) {
                crate::log::warn(&format!("azahar: {error}"));
            }
        }) as VideoCleanup
    });
    Ok((Some(guard), cleanup))
}

fn motion_config(text: &str, guid: Option<&str>) -> Option<String> {
    const CONTROLS: &str = "Controls";
    const STOCK: &str = "\"engine:motion_emu,update_period:100,sensitivity:0.01,tilt_clamp:90.0\"";
    let number = |key| optional_windows_value(text, CONTROLS, key).map(|value| {
        value.and_then(|number| number.parse::<i32>().ok()).unwrap_or_default()
    });
    let count = number("profiles\\size")?;
    let default_profile = optional_windows_value(text, CONTROLS, "profile\\default")?;
    let index = if default_profile == Some("true") { 0 } else { number("profile")? };
    let slot = index.clamp(0, count.max(1) - 1) + 1;
    // With no Qt array the first launch reads the flat Controls group, then migrates it itself.
    let key = if count > 0 { format!("profiles\\{slot}\\motion_device") } else { "motion_device".into() };
    let default = format!("{key}\\default");
    let ownership = format!("motionProfile{slot}");
    let current = optional_windows_value(text, CONTROLS, &key)?;
    let owned = current.is_some() && optional_windows_value(text, "Aster", &ownership)? == current;
    if !owned && current.is_some_and(|value| value.trim_matches('"') != STOCK.trim_matches('"')) {
        return None;
    }
    if guid.is_none() && !owned { return None; }
    let target = guid.map(|guid| format!("\"engine:sdl,guid:{guid},port:0\""));
    let value = target.as_deref().unwrap_or(STOCK);
    let default_value = if target.is_some() { "false" } else { "true" };
    if current == Some(value) && optional_windows_value(text, CONTROLS, &default)? == Some(default_value) {
        return None;
    }
    let mut next = text.to_owned();
    set_or_add_windows(&mut next, CONTROLS, &key, value)?;
    set_or_add_windows(&mut next, CONTROLS, &default, default_value)?;
    match target {
        Some(value) => set_or_add_windows(&mut next, "Aster", &ownership, &value)?,
        None => clear_windows(&mut next, "Aster", &ownership)?,
    }
    Some(next)
}

/// Andrea, 17 Dec: «È sempre quello il problema con il DualSense. Per tutti gli emulatori». Aster gave Azahar
/// the DualSense's motion but left every button on the keyboard, so the pad moved nothing. The buttons go to
/// the same SDL pad, in SDL's controller order (south 0, east 1, west 2, north 3, back 4, guide 5, start 6,
/// shoulders 9/10, D-pad 11-14; axes: left 0/1, right 2/3, triggers 4/5), placed by position like a 3DS.
/// Only stock keyboard bindings, or ones Aster wrote, are replaced; a mapping made in Azahar stays.
const PAD_BUTTONS: [(&str, &str); 15] = [
    ("button_a", "button:1"), ("button_b", "button:0"), ("button_x", "button:3"), ("button_y", "button:2"),
    ("button_up", "button:11"), ("button_down", "button:12"), ("button_left", "button:13"), ("button_right", "button:14"),
    ("button_l", "button:9"), ("button_r", "button:10"), ("button_start", "button:6"), ("button_select", "button:4"),
    ("button_home", "button:5"), ("button_zl", "axis:4,direction:+,threshold:0.5"), ("button_zr", "axis:5,direction:+,threshold:0.5"),
];

/// The D-pad of a pad read through HIDAPI (driver «h» in its identifier): a hat in SDL 3, four buttons in SDL 2.
const PAD_HAT: [(&str, &str); 4] = [("button_up", "hat:0,direction:up"), ("button_down", "hat:0,direction:down"),
    ("button_left", "hat:0,direction:left"), ("button_right", "hat:0,direction:right")];

fn pad_bindings(guid: &str, sdl3: bool) -> Vec<(String, String)> {
    let hat = sdl3 && guid.len() == 32 && guid.get(28..30) == Some("68");
    let mut bindings: Vec<(String, String)> = PAD_BUTTONS.iter().map(|(key, input)| {
        let input = PAD_HAT.iter().find(|(name, _)| hat && name == key).map_or(*input, |(_, hat)| *hat);
        (key.to_string(), format!("\"{input},engine:sdl,guid:{guid},port:0\""))
    }).collect();
    for (key, x, y) in [("circle_pad", 0, 1), ("c_stick", 2, 3)] {
        bindings.push((key.into(), format!("\"axis_x:{x},axis_y:{y},deadzone:0.100000,engine:sdl,guid:{guid},port:0\"")));
    }
    bindings
}

/// Stands for «this key was not in the file» among the saved keyboard settings.
const ABSENT: &str = "<absent>";

/// Andrea, 17 Dec: «sovrascrive la tastiera solo nel momento in cui vede che c'è un controller collegato. Se non
/// c'è un controller collegato, il controllo rimane alla tastiera.» Aster saves the keyboard bindings it replaces
/// and puts them back when no pad is connected; a mapping made in Azahar is never touched.
#[cfg(test)]
fn buttons_config(text: &str, guid: Option<&str>) -> Option<String> { buttons_config_for(text, guid, false) }

fn buttons_config_for(text: &str, guid: Option<&str>, sdl3: bool) -> Option<String> {
    const CONTROLS: &str = "Controls";
    let number = |key| optional_windows_value(text, CONTROLS, key).map(|value| {
        value.and_then(|number| number.parse::<i32>().ok()).unwrap_or_default()
    });
    let count = number("profiles\\size")?;
    if count < 1 { return None; }
    let default_profile = optional_windows_value(text, CONTROLS, "profile\\default")?;
    let index = if default_profile == Some("true") { 0 } else { number("profile")? };
    let slot = index.clamp(0, count - 1) + 1;
    let ownership = format!("buttonsProfile{slot}");
    // What Aster wrote for the pad it noted, as either SDL names it: after Azahar changes SDL the old
    // lines are still Aster's, and are rewritten the new way instead of being taken for the player's.
    let owners: Vec<Vec<(String, String)>> = optional_windows_value(text, "Aster", &ownership)?.into_iter()
        .flat_map(|value| [false, true].map(|way| pad_bindings(value.trim_matches('"'), way))).collect();
    let keys: Vec<String> = pad_bindings("", false).into_iter().map(|(key, _)| key).collect();
    let mut stock = true;
    let mut same = vec![true; owners.len()];
    for (index, key) in keys.iter().enumerate() {
        let current = optional_windows_value(text, CONTROLS, &format!("profiles\\{slot}\\{key}"))?;
        for (owner, same) in owners.iter().zip(same.iter_mut()) { *same &= current == Some(owner[index].1.as_str()); }
        stock &= current.is_none_or(|current| current.contains("engine:keyboard") || current.contains("engine$0keyboard"));
    }
    let owned = same.iter().any(|same| *same);
    let saved_key = |key: &str, suffix: &str| format!("keyboard{slot}_{key}{suffix}");
    let mut next = text.to_owned();
    match guid {
        Some(guid) => {
            let bindings = pad_bindings(guid, sdl3);
            if owners.iter().zip(&same).any(|(owner, same)| *same && *owner == bindings) { return None; }
            if !(stock || owned) { return None; }
            for (key, value) in &bindings {
                let field = format!("profiles\\{slot}\\{key}");
                if !owned {
                    for suffix in ["", "\\default"] {
                        let saved = optional_windows_value(text, CONTROLS, &format!("{field}{suffix}"))?.unwrap_or(ABSENT);
                        let name = saved_key(key, if suffix.is_empty() { "" } else { "_default" });
                        set_or_add_windows(&mut next, "Aster", &name, saved)?;
                    }
                }
                set_or_add_windows(&mut next, CONTROLS, &field, value)?;
                set_or_add_windows(&mut next, CONTROLS, &format!("{field}\\default"), "false")?;
            }
            set_or_add_windows(&mut next, "Aster", &ownership, &format!("\"{guid}\""))?;
        }
        None => {
            if !owned { return None; }
            for key in &keys {
                let field = format!("profiles\\{slot}\\{key}");
                for (suffix, saved_suffix) in [("", ""), ("\\default", "_default")] {
                    let name = saved_key(key, saved_suffix);
                    match optional_windows_value(text, "Aster", &name)? {
                        Some(saved) if saved != ABSENT => set_or_add_windows(&mut next, CONTROLS, &format!("{field}{suffix}"), saved)?,
                        _ => clear_windows(&mut next, CONTROLS, &format!("{field}{suffix}"))?,
                    }
                    clear_windows(&mut next, "Aster", &name)?;
                }
            }
            clear_windows(&mut next, "Aster", &ownership)?;
        }
    }
    (next != text).then_some(next)
}
fn lock(binary: &Path, user: &Path) -> Result<MutexGuard<'static, ()>, &'static str> {
    let guard = LAUNCH.lock().map_err(|_| CONFIG_ERROR)?;
    if managed_binary_running(binary).map_err(|_| CONFIG_ERROR)? {
        return Err("Close the running Nintendo 3DS game before starting another one");
    }
    restore_profile(user)?;
    Ok(guard)
}

pub(crate) fn prepare_setup(binary: &Path) -> Result<Option<MutexGuard<'static, ()>>, &'static str> {
    managed(binary).map(|user| lock(binary, &user)).transpose()
}

fn missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

fn read_graphics(text: &str) -> Result<[Option<&str>; 2], &'static str> {
    Ok([
        optional_windows_value(text, RENDERER, KEYS[0]).ok_or(CONFIG_ERROR)?,
        optional_windows_value(text, RENDERER, KEYS[1]).ok_or(CONFIG_ERROR)?,
    ])
}

fn restore_profile(user: &Path) -> Result<(), &'static str> {
    let folder = user.join("config");
    if missing(&folder) { return Ok(()); }
    if !plain_path(&folder) || !folder.is_dir() { return Err(CONFIG_ERROR); }
    let journal = folder.join(SESSION);
    if missing(&journal) { return Ok(()); }
    let file = folder.join("qt-config.ini");
    if !plain_path(&journal) || !journal.is_file() || (!missing(&file) && (!plain_path(&file) || !file.is_file())) {
        return Err(CONFIG_ERROR);
    }
    let saved = read_firmware_config(&journal, CONFIG_ERROR)?.ok_or(CONFIG_ERROR)?;
    let session: SessionGraphics = serde_json::from_str(&saved).map_err(|_| CONFIG_ERROR)?;
    if session.before.iter().flatten().any(|value| value.contains(['\r', '\n', '\0'])) {
        return Err(CONFIG_ERROR);
    }
    if let Some(original) = read_firmware_config(&file, CONFIG_ERROR)? {
        // Azahar can serialize the native title's effective scale into the global INI.
        // Keep these two keys scoped to the session, while retaining every other setting.
        if read_graphics(&original)? != session.before.each_ref().map(|value| value.as_deref()) {
            let mut next = original.clone();
            for (key, previous) in KEYS.into_iter().zip(session.before) {
                match previous {
                    Some(value) => set_or_add_windows(&mut next, RENDERER, key, &value),
                    None => clear_windows(&mut next, RENDERER, key),
                }.ok_or(CONFIG_ERROR)?;
            }
            write_emulator_config(&file, Some(&original), &next, CONFIG_ERROR)?;
        }
    }
    fs::remove_file(journal).map_err(|_| CONFIG_ERROR)
}

fn config_file(user: &Path) -> Result<PathBuf, &'static str> {
    let folder = user.join("config");
    if missing(&folder) {
        fs::create_dir(&folder).map_err(|_| CONFIG_ERROR)?;
    }
    if !plain_path(&folder) || !folder.is_dir() { return Err(CONFIG_ERROR); }
    Ok(folder.join("qt-config.ini"))
}

fn update_profile(user: &Path, preset: GraphicsPreset, per_game: bool, display: Option<(u32, u32)>) -> Result<bool, &'static str> {
    let file = config_file(user)?;
    let backup = file.with_file_name("qt-config.ini.aster-original");
    if [file.as_path(), backup.as_path()].into_iter()
        .any(|path| !missing(path) && (!plain_path(path) || !path.is_file())) {
        return Err(CONFIG_ERROR);
    }
    let original = read_firmware_config(&file, CONFIG_ERROR)?;
    let baseline = original.as_deref().unwrap_or_default();
    let mut next = baseline.to_owned();
    // The two original 400x240 and 320x240 screens, stacked, are 480 lines. Andrea, 14 Dec: on a 2160-line
    // screen «1600×960 / 1280×960 non corrisponde a qualità»: rounding down gave 4×, fewer lines than the screen
    // shows. The first scale that fills the screen's height is used instead (2160 lines → 5×, 1080 → 3×).
    let scale = match (preset, display) {
        (GraphicsPreset::Original, _) | (_, None) => 1,
        (_, Some((_, height))) => height.div_ceil(480).clamp(1, 18),
    };
    set_or_add_windows(&mut next, RENDERER, KEYS[0], &scale.to_string()).ok_or(CONFIG_ERROR)?;
    set_or_add_windows(&mut next, RENDERER, KEYS[1], "false").ok_or(CONFIG_ERROR)?;
    if per_game {
        let before = read_graphics(baseline)?.map(|value| value.map(str::to_owned));
        let session = SessionGraphics { before };
        let next = serde_json::to_string(&session).map_err(|_| CONFIG_ERROR)?;
        write_emulator_config(&file.with_file_name(SESSION), None, &next, CONFIG_ERROR)?;
    }
    if next != baseline {
        store_firmware_config(&file, original.as_deref(), &next, CONFIG_ERROR)?;
    }
    Ok(per_game)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUID: &str = "030057564c050000e60c000000016800";

    #[test]
    fn the_pad_takes_the_keyboard_buttons_but_never_a_players_own_mapping() {
        let stock = "[Controls]\nprofile\\default=true\nprofile=0\nprofiles\\size=1\n\
            profiles\\1\\button_a=\"code:65,engine:keyboard\"\nprofiles\\1\\button_b=\"code:83,engine:keyboard\"\n";
        let written = buttons_config(stock, Some(GUID)).unwrap();
        assert!(written.contains(&format!("profiles\\1\\button_a=\"button:1,engine:sdl,guid:{GUID},port:0\"")));
        // New INI fields can have spaces around '='. Check the effective profile values.
        for (key, x, y) in [("circle_pad", 0, 1), ("c_stick", 2, 3)] {
            let field = format!("profiles\\1\\{key}");
            let expected = format!("\"axis_x:{x},axis_y:{y},deadzone:0.100000,engine:sdl,guid:{GUID},port:0\"");
            assert_eq!(optional_windows_value(&written, "Controls", &field), Some(Some(expected.as_str())));
            assert_eq!(optional_windows_value(&written, "Controls", &format!("{field}\\default")), Some(Some("false")));
        }
        assert!(buttons_config(&written, Some(GUID)).is_none());
        let other = "050000004c050000e60c000000016800";
        assert!(buttons_config(&written, Some(other)).unwrap().contains(&format!("guid:{other}")));
        let mine = written.replace(&format!("profiles\\1\\button_a=\"button:1,engine:sdl,guid:{GUID},port:0\""),
            &format!("profiles\\1\\button_a=\"button:0,engine:sdl,guid:{GUID},port:0\""));
        assert!(buttons_config(&mine, Some(other)).is_none());
        assert!(buttons_config(stock, None).is_none());
        // No pad: the keyboard comes back as it was.
        let back = buttons_config(&written, None).unwrap();
        assert!(back.contains("profiles\\1\\button_a=\"code:65,engine:keyboard\""));
        assert!(!back.contains("profiles\\1\\circle_pad"));
        assert!(!back.contains("keyboard1_"));
        assert!(buttons_config(&mine, None).is_none());
        // Azahar moves to SDL 3: Aster's own lines follow (new name, D-pad as a hat), a player's mapping does not.
        let renamed = buttons_config_for(&written, Some(other), true).unwrap();
        assert!(renamed.contains(&format!("profiles\\1\\button_up=\"hat:0,direction:up,engine:sdl,guid:{other},port:0\"")));
        assert!(renamed.contains(&format!("profiles\\1\\button_a=\"button:1,engine:sdl,guid:{other},port:0\"")));
        assert!(buttons_config_for(&renamed, Some(other), true).is_none());
        assert!(buttons_config_for(&mine, Some(other), true).is_none());
        // And back, if a build returns to SDL 2.
        assert!(buttons_config_for(&renamed, Some(GUID), false).unwrap().contains(&format!("profiles\\1\\button_up=\"button:11,engine:sdl,guid:{GUID},port:0\"")));
        // A pad that is not Sony's: the first pad Azahar sees, and from it back to a DualSense.
        let xbox = buttons_config(stock, Some("0")).unwrap();
        assert!(xbox.contains("profiles\\1\\button_a=\"button:1,engine:sdl,guid:0,port:0\""));
        assert!(buttons_config(&xbox, Some(GUID)).unwrap().contains(&format!("guid:{GUID}")));
        assert!(buttons_config(&xbox, None).unwrap().contains("profiles\\1\\button_a=\"code:65,engine:keyboard\""));
    }

    #[test]
    fn first_launch_writes_motion_to_flat_controls_without_replacing_legacy_buttons() {
        let legacy = "[Controls]\nbutton_a=\"code:65,engine:keyboard\"\n";
        let next = motion_config(legacy, Some(GUID)).unwrap();
        let motion = format!("\"engine:sdl,guid:{GUID},port:0\"");
        assert_eq!(optional_windows_value(&next, "Controls", "motion_device"), Some(Some(motion.as_str())));
        assert_eq!(optional_windows_value(&next, "Controls", "motion_device\\default"), Some(Some("false")));
        assert_eq!(optional_windows_value(&next, "Controls", "profiles\\size"), Some(None));
        assert_eq!(optional_windows_value(&next, "Controls", "button_a"), Some(Some("\"code:65,engine:keyboard\"")));
    }

    #[test]
    fn initialized_profile_honors_the_selected_index_and_manual_motion() {
        let existing = "[Controls]\nprofiles\\size=2\nprofile=9\nprofiles\\1\\motion_device=engine:udp\n";
        let next = motion_config(existing, Some(GUID)).unwrap();
        assert_eq!(optional_windows_value(&next, "Controls", "profiles\\1\\motion_device"), Some(Some("engine:udp")));
        assert_eq!(optional_windows_value(&next, "Controls", "profiles\\2\\motion_device\\default"), Some(Some("false")));
        let stock = motion_config(&next, None).unwrap();
        assert_eq!(optional_windows_value(&stock, "Controls", "profiles\\2\\motion_device\\default"), Some(Some("true")));
        let use_default = format!("{next}\n").replace("profile=9\n", "profile=9\nprofile\\default=true\n");
        assert!(motion_config(&use_default, Some(GUID)).is_none());
    }
}
