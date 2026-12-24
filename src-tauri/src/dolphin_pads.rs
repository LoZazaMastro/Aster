//! Default GameCube bindings for physically connected SDL pads.
use std::fs;
use std::path::Path;
use crate::emulator_bios::{read_firmware_config, store_firmware_config};
use crate::emulators::emulator_ini::{optional_windows_value, set_or_add_windows};

pub(crate) const PROFILE_NAME: &str = "Aster Controller Profile";
/// The mapping lines of the profile, without the device.
const MAPPING: &str = "Buttons/A = `Button S`
Buttons/B = `Button E`
Buttons/X = `Button W`
Buttons/Y = `Button N`
Buttons/Z = `Shoulder R`
Buttons/Start = Start
Main Stick/Dead Zone = 5.
Main Stick/Up = `Left Y+`
Main Stick/Down = `Left Y-`
Main Stick/Left = `Left X-`
Main Stick/Right = `Left X+`
Main Stick/Modifier = `Shift`
Main Stick/Calibration = 100.00 141.42 100.00 141.42 100.00 141.42 100.00 141.42
C-Stick/Dead Zone = 5.
C-Stick/Up = `Right Y+`
C-Stick/Down = `Right Y-`
C-Stick/Left = `Right X-`
C-Stick/Right = `Right X+`
C-Stick/Modifier = `Ctrl`
C-Stick/Calibration = 100.00 141.42 100.00 141.42 100.00 141.42 100.00 141.42
Triggers/L = `Trigger L`
Triggers/R = `Trigger R`
Triggers/L-Analog = `Thumb L`
Triggers/R-Analog = `Thumb R`
D-Pad/Up = `Pad N`
D-Pad/Down = `Pad S`
D-Pad/Left = `Pad W`
D-Pad/Right = `Pad E`
Triforce/Test = `1`
Triforce/Service = `2`
Triforce/Coin = `3`
Rumble/Motor = Motor";

fn fallback_device(port: usize) -> String { format!("SDL/0/XInput Controller #{port}") }

fn section(name: &str, device: &str) -> String {
    format!("[{name}]\nDevice = {device}\n{MAPPING}\n")
}

fn device(body: &[&str]) -> Option<String> {
    body.iter().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "Device").then(|| value.trim().to_owned())
    })
}

fn eligible(body: &[&str], device: Option<&str>) -> bool {
    device.is_none_or(|value| value.is_empty() || value.contains("Keyboard"))
        || (device.is_some_and(|value| value.starts_with("SDL/"))
            && {
                // Dolphin serializes settings in its own order after saving a profile.
                // All pairs must still match Aster's mapping, including duplicate count.
                let mut actual: Vec<_> = body.iter().copied().map(str::trim).filter(|line| {
                    !line.is_empty() && !line.split_once('=').is_some_and(|(key, _)| key.trim() == "Device")
                }).collect();
                let mut expected: Vec<_> = MAPPING.lines().collect();
                actual.sort_unstable();
                expected.sort_unstable();
                actual == expected
            })
}

/// Dolphin finds a pad by its name: the one Dolphin itself reads, learnt from its own log (pad_names).
/// Dolphin writes the devices it finds only with its log to file and the controller log on; nothing else
/// is turned on, so the file holds those few lines.
fn seen_names(config: &Path, names: &[String]) -> Vec<String> {
    const ERROR: &str = "Could not turn on Dolphin's device log";
    let file = config.join("Logger.ini");
    if let Ok(current) = read_firmware_config(&file, ERROR) {
        if let Some(next) = device_log(current.as_deref().unwrap_or_default()) {
            if store_firmware_config(&file, current.as_deref(), &next, ERROR).is_err() { crate::log::warn(ERROR); }
        }
    }
    let log = config.parent().map(|user| user.join("Logs/dolphin.log")).unwrap_or_default();
    crate::pad_names::as_seen(config, "dolphin", crate::pad_names::Log::Added(&log), names, crate::pad_names::dolphin_seen)
}

fn device_log(text: &str) -> Option<String> {
    let mut next = text.to_owned();
    for (group, key) in [("Options", "WriteToFile"), ("Logs", "CI")] {
        if optional_windows_value(&next, group, key)?.is_some_and(|value| value.eq_ignore_ascii_case("true")) { continue; }
        set_or_add_windows(&mut next, group, key, "True")?;
    }
    (next != text).then_some(next)
}

fn names_to_devices<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut ordinals = std::collections::HashMap::<&str, usize>::new();
    names.into_iter().map(|name| {
        let index = ordinals.entry(name).or_default();
        let device = format!("SDL/{index}/{name}");
        *index += 1;
        device
    }).collect()
}

// The returned ports need an emulated GameCube controller for this launch.
fn pads(text: &str, devices: &[String], automatic_ports: [bool; 4]) -> (Option<String>, Vec<usize>) {
    let text = text.replace("\r\n", "\n");
    let mut sections: Vec<(&str, Vec<&str>)> = Vec::new();
    let mut head = String::new();
    for line in text.lines() {
        if let Some(name) = line.trim().strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            sections.push((name, Vec::new()));
        } else if let Some((_, body)) = sections.last_mut() {
            body.push(line);
        } else {
            head.push_str(line);
            head.push('\n');
        }
    }

    let names = ["GCPad1", "GCPad2", "GCPad3", "GCPad4"];
    let mut available = devices.to_vec();
    let mut managed = [false; 4];
    let mut current = [None, None, None, None];
    for (port, name) in names.iter().enumerate() {
        let mut sections = sections.iter().filter(|(candidate, _)| candidate == name);
        let body = sections.next().map(|(_, body)| body.as_slice()).unwrap_or_default();
        current[port] = device(body);
        managed[port] = automatic_ports[port] && sections.next().is_none()
            && eligible(body, current[port].as_deref());
        if !managed[port] {
            available.retain(|candidate| Some(candidate) != current[port].as_ref());
        }
    }

    let mut assigned = [None, None, None, None];
    let mut enabled = Vec::new();
    let mut available = available.into_iter();
    for port in 0..names.len() {
        if !managed[port] { continue; }
        assigned[port] = if devices.is_empty() {
            current[port].as_ref().filter(|value| value.starts_with("SDL/")).cloned()
                .or_else(|| (port < 2).then(|| fallback_device(port + 1)))
        } else {
            let device = available.next();
            if device.is_some() { enabled.push(port); }
            device
        };
    }

    let mut out = head;
    for (name, body) in &sections {
        let port = names.iter().position(|candidate| candidate == name);
        if let Some(port) = port.filter(|port| managed[*port]) {
            if let Some(device) = &assigned[port] {
                out.push_str(&section(name, device));
                continue;
            }
            // Remove only an Aster-generated profile for an unused slot.
            if current[port].as_ref().is_some_and(|value| value.starts_with("SDL/")) { continue; }
        }
        out.push_str(&format!("[{name}]\n"));
        for line in body { out.push_str(line); out.push('\n'); }
    }
    for (port, name) in names.iter().enumerate() {
        if let Some(device) = &assigned[port] {
            if !sections.iter().any(|(section, _)| section == name) { out.push_str(&section(name, device)); }
        }
    }
    let changed = out.trim_end_matches('\n') != text.trim_end_matches('\n');
    (changed.then_some(out), enabled)
}

/// Applies the automatically assigned GameCube pads and writes a reusable profile once.
pub(crate) fn prepare(config: &Path) -> Result<(String, Vec<usize>), String> {
    if !crate::emulators::rom_discovery::plain_path(config) { return Err("Dolphin configuration folder not usable".into()); }
    let profiles = config.join("Profiles/GCPad");
    let profile = profiles.join(format!("{PROFILE_NAME}.ini"));
    let names: Vec<_> = crate::guide::connected_pads().into_iter().filter_map(|pad| pad.sdl_name).collect();
    let names = seen_names(config, &names);
    let devices = names_to_devices(names.iter().map(String::as_str));
    let file = config.join("GCPadNew.ini");
    const CONFIG_ERROR: &str = "Could not update the Dolphin GameCube controller settings";
    let checked = crate::emulator_bios::read_firmware_config(&file, CONFIG_ERROR)?;
    let current = checked.as_deref().unwrap_or_default();
    let main = fs::read_to_string(config.join("Dolphin.ini")).unwrap_or_default();
    let automatic_ports = [0, 1, 2, 3].map(|port| {
        // Leave GameCube adapters and other explicitly selected peripheral types alone.
        matches!(crate::emulators::emulator_ini::optional_windows_value(&main, "Core", &format!("SIDevice{port}")), Some(None | Some("0" | "6")))
    });
    let (updated, enabled) = pads(current, &devices, automatic_ports);
    if !profile.exists() {
        fs::create_dir_all(&profiles).map_err(|error| error.to_string())?;
        let default = fallback_device(1);
        let first = devices.first().unwrap_or(&default);
        fs::write(&profile, section("Profile", first)).map_err(|error| error.to_string())?;
    }
    if let Some(text) = updated {
        if !current.is_empty() {
            let backup = config.join("GCPadNew.ini.aster-original");
            if !backup.exists() { fs::copy(&file, backup).map_err(|error| error.to_string())?; }
        }
        crate::emulator_bios::write_emulator_config(&file, checked.as_deref(), &text, CONFIG_ERROR)?;
        Ok(("automatic GameCube controller mapping updated".into(), enabled))
    } else {
        Ok(("GameCube controller mapping already in sync".into(), enabled))
    }
}

const WII_ERROR: &str = "Could not apply the Wii motion controller settings";
const WII_MOTION: [(&str, &str); 12] = [
    ("IMUAccelerometer/Up", "Accel Up"),
    ("IMUAccelerometer/Down", "Accel Down"),
    ("IMUAccelerometer/Left", "Accel Left"),
    ("IMUAccelerometer/Right", "Accel Right"),
    ("IMUAccelerometer/Forward", "Accel Forward"),
    ("IMUAccelerometer/Backward", "Accel Backward"),
    ("IMUGyroscope/Pitch Up", "Gyro Pitch Up"),
    ("IMUGyroscope/Pitch Down", "Gyro Pitch Down"),
    ("IMUGyroscope/Roll Left", "Gyro Roll Left"),
    ("IMUGyroscope/Roll Right", "Gyro Roll Right"),
    ("IMUGyroscope/Yaw Left", "Gyro Yaw Left"),
    ("IMUGyroscope/Yaw Right", "Gyro Yaw Right"),
];

/// Andrea, 17 Dec: «Dolphin Wii non ancora corretto. E quando pensi di correggerlo?». Aster gave the Wii Remote
/// only the DualSense's motion and left its buttons on keyboard and mouse, so the pad pressed nothing. Now the
/// whole Remote, with a Nunchuk plugged in (most Wii games ask for it), goes to the SDL pad: A on south, B on the
/// right trigger, 1/2 on west/north, -/+ on Create/Options, shake on east, the pointer on the right stick and
/// the sensors; the Nunchuk takes the left stick, C on L1 and Z on L2. Guide stays Aster's.
const WII_PAD: [(&str, &str); 30] = [
    ("Buttons/A", "`Button S`"), ("Buttons/B", "`Trigger R`"), ("Buttons/1", "`Button W`"), ("Buttons/2", "`Button N`"),
    ("Buttons/-", "`Back`"), ("Buttons/+", "`Start`"), ("Buttons/Home", "`Thumb L`"),
    ("D-Pad/Up", "`Pad N`"), ("D-Pad/Down", "`Pad S`"), ("D-Pad/Left", "`Pad W`"), ("D-Pad/Right", "`Pad E`"),
    ("Shake/X", "`Button E`"), ("Shake/Y", "`Button E`"), ("Shake/Z", "`Button E`"),
    ("IR/Up", "`Right Y+`"), ("IR/Down", "`Right Y-`"), ("IR/Left", "`Right X-`"), ("IR/Right", "`Right X+`"),
    ("IR/Recenter", "`Thumb R`"), ("Rumble/Motor", "Motor"),
    ("Extension", "Nunchuk"),
    ("Nunchuk/Buttons/C", "`Shoulder L`"), ("Nunchuk/Buttons/Z", "`Trigger L`"),
    ("Nunchuk/Stick/Up", "`Left Y+`"), ("Nunchuk/Stick/Down", "`Left Y-`"),
    ("Nunchuk/Stick/Left", "`Left X-`"), ("Nunchuk/Stick/Right", "`Left X+`"),
    ("Nunchuk/Stick/Dead Zone", "5."),
    ("Nunchuk/Stick/Calibration", "100.00 141.42 100.00 141.42 100.00 141.42 100.00 141.42"),
    ("Source", "1"),
];

const KEYBOARD_MOUSE: &str = "DInput/0/Keyboard Mouse";
/// Stands for «this key was not in the file» among the saved keyboard settings.
const ABSENT: &str = "<absent>";

fn wii_keys() -> impl Iterator<Item = &'static str> {
    std::iter::once("Device").chain(WII_PAD.iter().map(|(key, _)| *key)).chain(WII_MOTION.iter().map(|(key, _)| *key))
}

fn wii_pad_value(key: &str, device: &str) -> Option<String> {
    if key == "Device" { return Some(device.to_owned()); }
    WII_PAD.iter().find(|(name, _)| *name == key).map(|(_, value)| (*value).to_owned())
        // The sensors follow the Remote's device (a pad without a gyroscope simply reports none).
        .or_else(|| WII_MOTION.iter().find(|(name, _)| *name == key).map(|(_, stock)| format!("`{stock}`")))
}

/// Remote `remote` (Wiimote1..4) on the pad `device`, or back to what it was when no pad is there.
/// Andrea, 17 Dec: «sovrascrive la tastiera solo nel momento in cui vede che c'è un controller collegato. Se non
/// c'è un controller collegato, il controllo rimane alla tastiera.» · «Se il Wiimote l'hai mappato tu, Aster non
/// lo tocca: ovvio.» Aster saves the keyboard settings it replaces and puts them back when the pad is gone.
fn wii_remote_settings(text: &str, remote: &str, device: Option<&str>) -> Option<String> {
    let marker = format!("{remote} device");
    let current = optional_windows_value(text, remote, "Device")?;
    let written = optional_windows_value(text, "Aster", &marker)?;
    // Still exactly what Aster wrote: nobody changed it since.
    let owned = written.is_some_and(|written| current == Some(written) && wii_keys().all(|key| {
        optional_windows_value(text, remote, key).flatten() == wii_pad_value(key, written).as_deref()
    }));
    let source = optional_windows_value(text, remote, "Source")?;
    let mut next = text.to_owned();
    match device {
        Some(device) => {
            if owned && current == Some(device) { return None; }
            let free = current.is_none_or(|value| value == KEYBOARD_MOUSE)
                && matches!(source, None | Some("1")) || (remote != "Wiimote1" && current.is_none() && source == Some("0"));
            if !owned && !free { return None; }
            for key in wii_keys() {
                if !owned {
                    let saved = optional_windows_value(text, remote, key)?.unwrap_or(ABSENT);
                    set_or_add_windows(&mut next, "Aster", &format!("{remote} keyboard {key}"), saved)?;
                }
                set_or_add_windows(&mut next, remote, key, &wii_pad_value(key, device)?)?;
            }
            set_or_add_windows(&mut next, "Aster", &marker, device)?;
        }
        None => {
            if !owned { return None; }
            for key in wii_keys() {
                let saved_key = format!("{remote} keyboard {key}");
                match optional_windows_value(text, "Aster", &saved_key)? {
                    Some(saved) if saved != ABSENT => set_or_add_windows(&mut next, remote, key, saved)?,
                    _ => crate::emulators::emulator_ini::clear_windows(&mut next, remote, key)?,
                }
                crate::emulators::emulator_ini::clear_windows(&mut next, "Aster", &saved_key)?;
            }
            crate::emulators::emulator_ini::clear_windows(&mut next, "Aster", &marker)?;
        }
    }
    (next != text).then_some(next)
}
fn wii_overridden(root: &Path, rom: &Path) -> Result<bool, &'static str> {
    let Some((id, revision)) = crate::rom_signatures::verified_dolphin_disc(rom) else { return Ok(true); };
    let (Some(first), Some(region)) = (id.get(..1), id.get(..3)) else { return Ok(true); };
    let revision = format!("{id}r{revision}");
    for directory in ["Sys/GameSettings", "User/GameSettings"] {
        for prefix in [first, region, &id, &revision] {
            let file = root.join(directory).join(format!("{prefix}.ini"));
            if let Some(text) = read_firmware_config(&file, WII_ERROR)? {
                for key in ["WiimoteProfile1", "WiimoteSource0"] {
                    if !matches!(optional_windows_value(&text, "Controls", key), Some(None)) {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

pub(crate) fn prepare_wii(binary: &Path, rom: &Path) -> Result<bool, &'static str> {
    // Every connected pad, in connection order, one Remote each: player 1 is the first pad, and so on.
    if crate::emulators::managed_binary_running(binary).map_err(|_| WII_ERROR)? { return Ok(false); }
    let root = binary.parent().ok_or(WII_ERROR)?;
    let config = root.join("User/Config");
    let names: Vec<String> = crate::guide::connected_pads().into_iter().filter_map(|pad| pad.sdl_name).collect();
    let names: Vec<String> = seen_names(&config, &names).into_iter()
        .filter(|name| !name.is_empty() && !name.contains([':', '`', '#', ';', '\r', '\n'])).collect();
    let devices = names_to_devices(names.iter().map(String::as_str));
    let main = config.join("Dolphin.ini");
    let path = config.join("WiimoteNew.ini");
    if ![&main, &path].into_iter().all(|file| file.ancestors().all(crate::emulators::rom_discovery::plain_path)) {
        return Ok(false);
    }
    let settings = read_firmware_config(&main, WII_ERROR)?.unwrap_or_default();
    if !matches!(optional_windows_value(&settings, "BluetoothPassthrough", "Enabled"),
        Some(None | Some("False" | "false" | "0"))) {
        return Ok(false);
    }
    if wii_overridden(root, rom)? { return Ok(false); }
    let Some(text) = read_firmware_config(&path, WII_ERROR)? else { return Ok(false); };
    let mut next = text.clone();
    for (index, remote) in ["Wiimote1", "Wiimote2", "Wiimote3", "Wiimote4"].into_iter().enumerate() {
        if let Some(updated) = wii_remote_settings(&next, remote, devices.get(index).map(String::as_str)) { next = updated; }
    }
    if next == text { return Ok(false); }
    store_firmware_config(&path, Some(&text), &next, WII_ERROR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dolphin_is_asked_to_write_the_devices_it_finds_and_nothing_more() {
        let stock = "[Logs]\nAudio = False\nCI = False\n[Options]\nWriteToConsole = True\nWriteToFile = False\n";
        let on = device_log(stock).unwrap();
        assert_eq!(optional_windows_value(&on, "Logs", "CI"), Some(Some("True")));
        assert_eq!(optional_windows_value(&on, "Options", "WriteToFile"), Some(Some("True")));
        assert_eq!(optional_windows_value(&on, "Logs", "Audio"), Some(Some("False")));
        assert!(device_log(&on).is_none());
        let fresh = device_log("").unwrap();
        assert_eq!(optional_windows_value(&fresh, "Logs", "CI"), Some(Some("True")));
        assert_eq!(optional_windows_value(&fresh, "Options", "WriteToFile"), Some(Some("True")));
    }

    #[test]
    fn the_wii_remote_takes_the_pad_and_gives_the_keyboard_back_when_it_is_gone() {
        let stock = "[Wiimote1]\nDevice = DInput/0/Keyboard Mouse\nButtons/A = `Click 0`\nIMUGyroscope/Yaw Left = `Gyro Yaw Left`\n";
        let paired = wii_remote_settings(stock, "Wiimote1", Some("SDL/0/PS5 Controller")).unwrap();
        assert!(paired.contains("Device = SDL/0/PS5 Controller"));
        assert!(paired.contains("Buttons/A = `Button S`"));
        assert!(paired.contains("Extension = Nunchuk"));
        assert!(wii_remote_settings(&paired, "Wiimote1", Some("SDL/0/PS5 Controller")).is_none());
        let xbox = wii_remote_settings(&paired, "Wiimote1", Some("SDL/0/Xbox One Controller")).unwrap();
        assert!(xbox.contains("Device = SDL/0/Xbox One Controller"));
        // No pad: the keyboard comes back as it was.
        let back = wii_remote_settings(&xbox, "Wiimote1", None).unwrap();
        assert!(back.contains("Device = DInput/0/Keyboard Mouse"));
        assert!(back.contains("Buttons/A = `Click 0`"));
        assert!(!back.contains("Extension"));
        assert!(!back.contains("Wiimote1 keyboard"));
        // A mapping made by the player is never touched, with or without a pad.
        let mine = paired.replace("Buttons/A = `Button S`", "Buttons/A = `Button E`");
        assert!(wii_remote_settings(&mine, "Wiimote1", None).is_none());
        assert!(wii_remote_settings(&mine, "Wiimote1", Some("SDL/0/Xbox One Controller")).is_none());
        let real = stock.replace("DInput/0/Keyboard Mouse", "SDL/0/My Pad");
        assert!(wii_remote_settings(&real, "Wiimote1", Some("SDL/0/PS5 Controller")).is_none());
        // A second pad turns on Remote 2; without it Remote 2 is off again.
        let second = wii_remote_settings("[Wiimote2]\nSource = 0\n", "Wiimote2", Some("SDL/0/Xbox One Controller")).unwrap();
        assert!(second.contains("Source = 1"));
        assert!(wii_remote_settings(&second, "Wiimote2", None).unwrap().contains("Source = 0"));
    }
    #[test]
    fn assigns_named_devices_in_connection_order_and_promotes_surviving_pad() {
        let devices = names_to_devices(["8BitDo", "PS5 Controller", "PS5 Controller"]);
        assert_eq!(devices, ["SDL/0/8BitDo", "SDL/0/PS5 Controller", "SDL/1/PS5 Controller"]);
        let (first, active) = pads("", &devices, [true; 4]);
        let first = first.unwrap();
        assert_eq!(active, [0, 1, 2]);
        assert!(first.contains("[GCPad2]\nDevice = SDL/0/PS5 Controller\n"));
        assert!(first.contains("[GCPad3]\nDevice = SDL/1/PS5 Controller\n"));
        let devices = names_to_devices(["PS5 Controller"]);
        let (changed, active) = pads(&first, &devices, [true; 4]);
        let promoted = changed.unwrap();
        assert_eq!(active, [0]);
        assert!(promoted.contains("[GCPad1]\nDevice = SDL/0/PS5 Controller\n"));
        assert!(!promoted.contains("[GCPad2]"));
        assert_eq!(pads(&promoted, &devices, [true; 4]), (None, vec![0]));
    }

    #[test]
    fn retains_custom_mapping_and_leaves_existing_special_peripheral_slot_alone() {
        let text = "[GCPad1]\nDevice = SDL/0/Mine\nButtons/A = CUSTOM\n";
        let devices = names_to_devices(["Mine", "PS5 Controller"]);
        let (updated, active) = pads(text, &devices, [true, false, true, true]);
        let updated = updated.unwrap();
        assert_eq!(active, [2]);
        assert!(updated.starts_with(text));
        assert!(updated.contains("[GCPad3]\nDevice = SDL/0/PS5 Controller\n"));
        assert!(!updated.contains("[GCPad2]"));
    }
    #[test]
    fn migrates_a_reserialized_original_mapping_and_preserves_a_manual_binding() {
        let config = MAPPING.replace("Main Stick/Dead Zone = 5.\n", "")
            .replace("Triforce/Test", "Main Stick/Dead Zone = 5.\nTriforce/Test");
        let text = format!("[GCPad1]\nDevice = SDL/0/XInput Controller #1\n{config}\n");
        let devices = names_to_devices(["PS5 Controller"]);
        let (updated, ports) = pads(&text, &devices, [true; 4]);
        assert_eq!(ports, [0]);
        assert!(updated.unwrap().contains("[GCPad1]\nDevice = SDL/0/PS5 Controller\n"));

        let custom = text.replace("Main Stick/Dead Zone = 5.", "Main Stick/Dead Zone = 7.");
        let (updated, ports) = pads(&custom, &devices, [true; 4]);
        assert_eq!(ports, [1]);
        assert!(updated.unwrap().starts_with(&custom));
    }
}
