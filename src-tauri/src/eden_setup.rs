//! Eden's own settings that Aster sets (Andrea, 11 Dec).
//!
//! `defaults` is written once, when Aster installs Eden, and once for copies installed before this
//! existed (a marker file says it was done). It turns fullscreen on, so the launch window finds the
//! game's full-screen window, keeps the single window, drops the exit confirmation and the update
//! check, whose dialog would open over the game. Existing profiles also get the exit policy on launch.
//!
//! `pads` gives player 1 (and the next players, one per pad) the connected controller as a Pro
//! Controller, with Eden's usual mapping. It reconciles Aster's own assignments before each launch
//! and preserves mappings that the player configured in Eden.
use std::fs;
use std::path::Path;

const MARKER: &str = ".aster-defaults";
const DEFAULTS: [(&str, &str, &str); 4] = [
    ("UI", "fullscreen", "true"),
    ("UI", "singleWindowMode", "true"),
    ("UI", "confirmStop", "2"),
    ("UI", "check_for_updates", "false"),
];

/// Sets `key` and its `key\default=false` companion inside `[section]`, adding either when missing.
fn set(text: &mut String, section: &str, key: &str, value: &str) {
    for (name, value) in [(format!("{key}\\default"), "false"), (key.to_owned(), value)] {
        let line = format!("{name}={value}");
        let header = format!("[{section}]");
        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let start = lines.iter().position(|current| current.trim() == header);
        let Some(start) = start else {
            if !lines.is_empty() && lines.last().is_some_and(|last| !last.is_empty()) { lines.push(String::new()); }
            lines.push(header);
            lines.push(line);
            *text = lines.join("\n") + "\n";
            continue;
        };
        let end = lines[start + 1..].iter().position(|current| current.starts_with('[')).map_or(lines.len(), |at| start + 1 + at);
        match lines[start + 1..end].iter().position(|current| current.split_once('=').is_some_and(|(k, _)| k == name)) {
            Some(at) => lines[start + 1 + at] = line,
            None => {
                let mut at = end;
                while at > start + 1 && lines[at - 1].trim().is_empty() { at -= 1; }
                lines.insert(at, line);
            }
        }
        *text = lines.join("\n") + "\n";
    }
}

fn value<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let header = format!("[{section}]");
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with('[') { inside = line.trim() == header; continue; }
        if inside {
            if let Some((name, value)) = line.split_once('=') { if name == key { return Some(value); } }
        }
    }
    None
}

/// Eden's text for an SDL GUID. Eden leaves out the name checksum (bytes 2 and 3) and reads Xbox-style
/// pads through XInput, so a pad Aster's SDL sees through raw input or Windows.Gaming.Input is named
/// as Eden's XInput driver names it. Eden's SDL 2 names a Bluetooth pad with the USB bus: a DualSense
/// on Bluetooth that Aster's SDL 3 calls 05000000… is 03000000… in Eden (Andrea's own mapping, 16 Dec).
/// Eden moved to SDL 3 in 2026: from there on the pad keeps its Bluetooth name.
fn eden_guid_for(guid: [u8; 16], sdl3: bool) -> String {
    let mut guid = guid;
    if !sdl3 && guid[0] == 0x05 && guid[1] == 0 { guid[0] = 0x03; }
    guid[2] = 0;
    guid[3] = 0;
    if matches!(guid[14], b'r' | b'w') { guid[14] = b'x'; guid[15] = 1; }
    guid.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
fn eden_guid(guid: [u8; 16]) -> String { eden_guid_for(guid, false) }

/// Whether this copy of Eden is built with SDL 3, which names pads and reads their D-pad in its own way.
/// The answer is in the program itself: this setting's name exists only in SDL 3.
fn uses_sdl3(folder: &Path) -> bool {
    crate::emulators::emulator_motion::uses_sdl3(folder, "eden.exe")
}

/// The D-pad of a pad read through HIDAPI: four buttons in SDL 2, a hat in SDL 3.
const DPAD: [(&str, &str, &str); 4] = [
    ("_button_dup", "button:11", "direction:up"), ("_button_ddown", "button:12", "direction:down"),
    ("_button_dleft", "button:13", "direction:left"), ("_button_dright", "button:14", "direction:right"),
];

/// Bindings written for the other SDL: same pad, other name, other D-pad. Whoever made them, they would
/// find no pad any more, so they follow the Eden that is installed now.
fn follow_sdl(text: &str, connected: &[String], sdl3: bool) -> String {
    let mut inside = false;
    let lines = text.lines().map(|line| {
        if line.starts_with('[') { inside = line.trim() == "[Controls]"; }
        if !inside || !line.starts_with("player_") { return line.to_owned(); }
        let Some((key, binding)) = line.split_once('=') else { return line.to_owned() };
        let mut fields: Vec<String> = binding.trim_matches('"').split(',').map(str::to_owned).collect();
        if fields[0] != "engine:sdl" && !fields.iter().any(|field| field == "engine:sdl") { return line.to_owned(); }
        let Some(at) = fields.iter().position(|field| field.strip_prefix("guid:")
            .is_some_and(|guid| guid.len() == 32 && guid.bytes().all(|byte| byte.is_ascii_hexdigit()))) else { return line.to_owned() };
        let guid = fields[at]["guid:".len()..].to_ascii_lowercase();
        if !connected.contains(&guid) {
            if let Some(same) = connected.iter().find(|other| other[4..] == guid[4..]) { fields[at] = format!("guid:{same}"); }
        }
        if guid[28..30] == *"68" {
            if let Some((_, button, direction)) = DPAD.iter().find(|(name, _, _)| key.ends_with(name)) {
                if sdl3 {
                    if let Some(at) = fields.iter().position(|field| field == button) {
                        fields.splice(at..=at, ["hat:0".to_owned(), (*direction).to_owned()]);
                    }
                } else if let Some(at) = fields.iter().position(|field| field == direction) {
                    fields[at] = (*button).to_owned();
                    fields.retain(|field| !field.starts_with("hat:"));
                }
            }
        }
        let next = fields.join(",");
        if next == binding.trim_matches('"') { line.to_owned() } else { format!("{key}=\"{next}\"") }
    }).collect::<Vec<_>>();
    lines.join("\n") + if text.ends_with('\n') { "\n" } else { "" }
}

fn sdl_device(binding: &str) -> Option<(&str, usize)> {
    let mut parts = binding.trim_matches('"').split(',');
    if parts.next()? != "engine:sdl" { return None; }
    let mut guid = None;
    let mut port = None;
    for part in parts {
        if let Some(value) = part.strip_prefix("guid:") {
            if value.len() != 32 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) { return None; }
            guid = Some(value);
        } else if let Some(value) = part.strip_prefix("port:") {
            port = value.parse::<usize>().ok();
        }
    }
    Some((guid?, port?))
}

fn sony_motion(guid: &str) -> bool {
    guid.get(28..30) == Some("68") && guid.get(8..12) == Some("4c05")
        && matches!(guid.get(16..20), Some("6802" | "c405" | "cc09" | "a00b" | "e60c" | "f20d" | "5f0e"))
}

fn empty_binding(binding: &str) -> bool {
    matches!(binding.trim(), "" | "\"\"" | "[empty]")
}

fn stock_motion(binding: &str, key: &str) -> bool {
    let fields = binding.trim_matches('"').split(',').collect::<Vec<_>>();
    fields.len() == 3 && fields.contains(&"engine:keyboard") && fields.contains(&key) && fields.contains(&"toggle:0")
}

/// Eden reads motion separately from buttons. A manual binding can coexist with the button mapping Aster made.
fn configure_motion(text: &mut String, player: usize, guid: &str, port: usize) -> bool {
    let profile = format!("player_{player}_profile_name");
    if value(text, "Controls", &profile).is_some_and(|name| !name.trim_matches('"').is_empty()) { return false; }
    // The same text Eden writes when the DualSense is chosen as input device in its own settings.
    let binding = sony_motion(guid).then(|| format!("\"engine:sdl,guid:{guid},port:{port},pad:0,motion:0\""));
    let mut changed = false;
    for (side, stock_key) in [("left", "code:55"), ("right", "code:56")] {
        let key = format!("player_{player}_motion{side}");
        let previous = value(text, "Controls", &key);
        let managed = value(text, "Aster", &key).is_some_and(|owned| Some(owned) == previous);
        let default = value(text, "Controls", &format!("{key}\\default"));
        // Eden saves an empty binding as [empty] and drops Aster's own section when it saves its settings.
        if !managed && previous.is_some_and(|value| !stock_motion(value, stock_key) && !empty_binding(value))
            && default != Some("true") { continue; }
        if binding.is_none() && !managed { continue; }
        let next = binding.as_deref().unwrap_or("\"\"");
        if previous == Some(next) && default == Some("false") { continue; }
        set(text, "Controls", &key, next);
        set(text, "Aster", &key, next);
        changed = true;
    }
    changed
}

/// Eden stores the stick calibration it measures (offset_x, offset_y) in the binding. That is not a
/// change by the player: compare the bindings without it.
fn same_binding(actual: &str, expected: &str) -> bool {
    let fields = |binding: &str| binding.trim_matches('"').split(',')
        .filter(|field| !field.starts_with("offset_x:") && !field.starts_with("offset_y:"))
        .map(str::to_owned).collect::<Vec<_>>();
    actual == expected || fields(actual) == fields(expected)
}

/// The mapping Eden makes when a pad is chosen in its settings, for player `player`.
fn player_lines(player: usize, guid: &str, port: usize, sdl3: bool) -> Vec<(String, String)> {
    let base = format!("engine:sdl,port:{port},guid:{guid}");
    let hidapi = guid.get(28..30) == Some("68");
    // XInput: A B X Y LB RB Back Start LS RS Guide, D-pad on hat 0, triggers on axes 2 and 5.
    // HIDAPI (PlayStation, Switch): SDL's gamepad order, D-pad on buttons 11-14 (hat 0 in SDL 3), triggers on axes 4 and 5.
    let (a, b, x, y, l, r, minus, plus, ls, rs, home) =
        if hidapi { (1, 0, 3, 2, 9, 10, 4, 6, 7, 8, 5) } else { (1, 0, 3, 2, 4, 5, 6, 7, 8, 9, 10) };
    let button = |index: u32| format!("\"{base},button:{index}\"");
    let pad = |direction: &str, index: u32| if hidapi && !sdl3 { button(index) } else { format!("\"{base},hat:0,direction:{direction}\"") };
    let (zl, zr, rx, ry) = if hidapi { (4, 5, 2, 3) } else { (2, 5, 3, 4) };
    let trigger = |axis: u32| format!("\"{base},axis:{axis},threshold:0.500000,invert:+\"");
    let stick = |x: u32, y: u32| format!("\"{base},axis_x:{x},axis_y:{y},offset_x:0.000000,offset_y:0.000000,invert_x:+,invert_y:+,deadzone:0.150000\"");
    let p = |key: &str| format!("player_{player}_{key}");
    vec![
        (p("type"), "0".into()), (p("connected"), "true".into()),
        (p("button_a"), button(a)), (p("button_b"), button(b)), (p("button_x"), button(x)), (p("button_y"), button(y)),
        (p("button_lstick"), button(ls)), (p("button_rstick"), button(rs)),
        (p("button_l"), button(l)), (p("button_r"), button(r)),
        (p("button_zl"), trigger(zl)), (p("button_zr"), trigger(zr)),
        (p("button_plus"), button(plus)), (p("button_minus"), button(minus)),
        (p("button_dleft"), pad("left", 13)), (p("button_dup"), pad("up", 11)),
        (p("button_dright"), pad("right", 14)), (p("button_ddown"), pad("down", 12)),
        (p("button_slleft"), button(l)), (p("button_srleft"), button(r)),
        (p("button_slright"), button(l)), (p("button_srright"), button(r)),
        (p("button_home"), button(home)),
        (p("lstick"), stick(0, 1)), (p("rstick"), stick(rx, ry)),
    ]
}

/// Map available devices in connection order at each launch. A mapping made by Aster is identifiable
/// by its complete set of exact bindings. A changed binding makes the slot user-owned.
fn pads_for(original: &str, connected: &[[u8; 16]], sdl3: bool) -> Option<String> {
    if connected.is_empty() { return None; }
    let guids: Vec<String> = connected.iter().map(|guid| eden_guid_for(*guid, sdl3)).collect();
    let original = original.replace("\r\n", "\n");
    let text = &follow_sdl(&original, &guids, sdl3);
    let mut available: Vec<_> = guids.iter().enumerate().map(|(index, guid)| {
        let port = guids[..index].iter().filter(|other| *other == guid).count();
        (guid.as_str(), port)
    }).collect();
    let mut automatic = Vec::new();
    for player in 0..8 {
        let button_key = format!("player_{player}_button_a");
        let binding = value(text, "Controls", &button_key).unwrap_or_default();
        let connected_key = format!("player_{player}_connected");
        let sdl = sdl_device(binding);
        let owned_by_aster = sdl.is_some_and(|(guid, port)| {
            player_lines(player, guid, port, sdl3).iter().all(|(key, expected)| {
                key == &connected_key || value(text, "Controls", key).is_some_and(|actual| same_binding(actual, expected))
            })
        });
        // Eden's own keyboard layout, even after its settings were saved once (\default=false).
        let default_keyboard = binding.contains("engine:keyboard") &&
            (value(text, "Controls", &format!("{button_key}\\default")) != Some("false")
                || binding.trim_matches('"') == "engine:keyboard,code:67,toggle:0");
        if owned_by_aster || binding.trim_matches('"').is_empty() || default_keyboard {
            automatic.push((player, owned_by_aster, connected_key));
        } else if value(text, "Controls", &connected_key) != Some("false") {
            if let Some((guid, port)) = sdl {
                available.retain(|(device, slot)| !device.eq_ignore_ascii_case(guid) || *slot != port);
            }
        }
    }
    let mut next = text.clone();
    let mut devices = available.into_iter();
    let mut changed = *text != original;
    for (player, was_managed, connected_key) in automatic {
        if let Some((guid, port)) = devices.next() {
            for (key, setting) in player_lines(player, guid, port, sdl3) {
                if !value(&next, "Controls", &key).is_some_and(|actual| same_binding(actual, &setting)) {
                    set(&mut next, "Controls", &key, &setting);
                    changed = true;
                }
            }
            changed |= configure_motion(&mut next, player, guid, port);
        } else if was_managed && value(&next, "Controls", &connected_key) != Some("false") {
            set(&mut next, "Controls", &connected_key, "false");
            changed = true;
        }
    }
    changed.then_some(next)
}

#[cfg(test)]
fn pads(text: &str, connected: &[[u8; 16]]) -> Option<String> { pads_for(text, connected, false) }

fn read(file: &Path) -> Result<String, String> {
    match fs::read_to_string(file) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error.to_string()),
    }
}

/// Writes the defaults into `user/config/qt-config.ini` once. `user` is Eden's portable user folder.
pub(crate) fn defaults(user: &Path) -> Result<bool, String> {
    let config = user.join("config");
    if !crate::emulators::rom_discovery::plain_path(user) { return Err("Eden folder not usable".into()); }
    if config.join(MARKER).exists() { return Ok(false); }
    fs::create_dir_all(&config).map_err(|error| error.to_string())?;
    let file = config.join("qt-config.ini");
    let mut text = read(&file)?.replace("\r\n", "\n");
    for (section, key, value) in DEFAULTS { set(&mut text, section, key, value); }
    fs::write(&file, text).map_err(|error| error.to_string())?;
    fs::write(config.join(MARKER), "").map_err(|error| error.to_string())?;
    Ok(true)
}

/// Before a launch: the one-time defaults, then the pads. Returns what was done, for the log.
pub(crate) fn prepare(user: &Path) -> Result<String, String> {
    let wrote_defaults = defaults(user)?;
    let file = user.join("config").join("qt-config.ini");
    let current = read(&file)?;
    let connected = crate::guide::connected_pad_guids();
    let mut launch_config = current.clone();
    // Eden's ConfirmStop enum is Always=0, BasedOnGame=1, Never=2.
    if value(&launch_config, "UI", "confirmStop") != Some("2")
        || value(&launch_config, "UI", "confirmStop\\default") != Some("false") {
        set(&mut launch_config, "UI", "confirmStop", "2");
    }
    let sdl3 = user.parent().is_some_and(uses_sdl3);
    let pads = match pads_for(&launch_config, &connected, sdl3) {
        Some(text) => {
            launch_config = text;
            format!("{} connected pad(s) set as Pro Controller (SDL {})", connected.len().min(8), if sdl3 { 3 } else { 2 })
        }
        None if connected.is_empty() => "no controller seen by Aster".into(),
        None => "controller assignments unchanged".into(),
    };
    if launch_config != current {
        let backup = file.with_extension("ini.aster-original");
        if !current.is_empty() && !backup.exists() { fs::copy(&file, backup).map_err(|error| error.to_string())?; }
        crate::emulator_bios::write_emulator_config(&file, file.exists().then_some(current.as_str()), &launch_config, "Eden settings changed during launch")?;
    }
    Ok(format!("{}{pads}", if wrote_defaults { "fullscreen defaults written; " } else { "" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BITDO: [u8; 16] = [3, 0, 0x12, 0x34, 0xc8, 0x2d, 0, 0, 0x0a, 0x31, 0, 0, 0x14, 0x01, b'x', 1];
    const SONY: [u8; 16] = [3, 0, 0x12, 0x34, 0x4c, 0x05, 0, 0, 0xe6, 0x0c, 0, 0, 0, 0, b'h', 0];

    #[test]
    fn adds_sony_motion_without_replacing_manual_motion() {
        let original = "[Controls]\nplayer_0_motionleft=\"code:55,toggle:0,engine:keyboard\"\nplayer_0_motionleft\\default=false\nplayer_0_motionright=\"engine:cemuhookudp,pad_index:1\"\n";
        let motion = pads(original, &[SONY]).unwrap();
        assert!(value(&motion, "Controls", "player_0_motionleft").unwrap().contains(",port:0,pad:0,motion:0"));
        assert_eq!(value(&motion, "Controls", "player_0_motionright"), value(original, "Controls", "player_0_motionright"));
        assert!(pads(&motion, &[SONY]).is_none());
        let switched = pads(&motion, &[BITDO]).unwrap();
        assert_eq!(value(&switched, "Controls", "player_0_motionleft"), Some("\"\""));
        assert_eq!(value(&switched, "Controls", "player_0_motionright"), value(original, "Controls", "player_0_motionright"));
    }

    #[test]
    fn a_pad_eden_calibrated_and_saved_is_still_aster_mapped() {
        const DUALSENSE: [u8; 16] = [5, 0, 7, 7, 0x4c, 5, 0, 0, 0xe6, 0x0c, 0, 0, 0, 0, b'h', 0];
        let mut saved = pads("", &[BITDO]).unwrap();
        let stick = value(&saved, "Controls", "player_0_lstick").unwrap()
            .replace("offset_x:0.000000,offset_y:0.000000", "offset_x:0.033479,offset_y:-0.032197");
        set(&mut saved, "Controls", "player_0_lstick", &stick);
        set(&mut saved, "Controls", "player_0_motionleft", "[empty]");
        set(&mut saved, "Controls", "player_0_motionright", "[empty]");
        let saved = saved.split("\n[Aster]").next().unwrap().to_owned();
        assert_eq!(pads(&saved, &[BITDO]), None);
        let sony = pads(&saved, &[DUALSENSE, BITDO]).unwrap();
        let guid = eden_guid(DUALSENSE);
        assert_eq!(sdl_device(value(&sony, "Controls", "player_0_button_a").unwrap()), Some((guid.as_str(), 0)));
        assert!(value(&sony, "Controls", "player_0_motionleft").unwrap().contains(",port:0,pad:0,motion:0"));
    }

    #[test]
    fn a_bluetooth_dualsense_is_written_as_eden_names_it() {
        // Aster's SDL 3 name for Andrea's DualSense on Bluetooth, and the lines Eden wrote for it (16 Dec).
        const BLUETOOTH: [u8; 16] = [5, 0, 0x9a, 0x21, 0x4c, 5, 0, 0, 0xe6, 0x0c, 0, 0, 0, 0, b'h', 0];
        assert_eq!(eden_guid(BLUETOOTH), "030000004c050000e60c000000006800");
        let mapped = pads("", &[BLUETOOTH]).unwrap();
        assert_eq!(value(&mapped, "Controls", "player_0_button_a"),
            Some("\"engine:sdl,port:0,guid:030000004c050000e60c000000006800,button:1\""));
        assert_eq!(value(&mapped, "Controls", "player_0_motionleft"),
            Some("\"engine:sdl,guid:030000004c050000e60c000000006800,port:0,pad:0,motion:0\""));
    }

    #[test]
    fn an_eden_built_with_sdl_3_gets_the_pad_under_its_new_name() {
        const BLUETOOTH: [u8; 16] = [5, 0, 0x9a, 0x21, 0x4c, 5, 0, 0, 0xe6, 0x0c, 0, 0, 0, 0, b'h', 0];
        const NEW: &str = "050000004c050000e60c000000006800";
        // What Aster wrote for the Eden with SDL 2, one button changed by hand and one motion bound by Eden.
        let mut old = pads("", &[BLUETOOTH]).unwrap();
        set(&mut old, "Controls", "player_0_button_home", "\"engine:keyboard,code:72\"");
        set(&mut old, "Controls", "player_0_motionright", "\"engine:sdl,motion:0,port:0,guid:030000004c050000e60c000000006800\"");
        let next = pads_for(&old, &[BLUETOOTH], true).unwrap();
        let read = |key: &str| value(&next, "Controls", key).unwrap();
        assert_eq!(read("player_0_button_a"), format!("\"engine:sdl,port:0,guid:{NEW},button:1\""));
        assert_eq!(read("player_0_button_dup"), format!("\"engine:sdl,port:0,guid:{NEW},hat:0,direction:up\""));
        assert_eq!(read("player_0_motionright"), format!("\"engine:sdl,motion:0,port:0,guid:{NEW}\""));
        assert_eq!(read("player_0_button_home"), "\"engine:keyboard,code:72\"");
        assert_eq!(pads_for(&next, &[BLUETOOTH], true), None);
        // Written afresh it is the same, and going back to the older Eden brings the old names back.
        let fresh = pads_for("", &[BLUETOOTH], true).unwrap();
        assert_eq!(value(&fresh, "Controls", "player_0_button_dleft").unwrap(), format!("\"engine:sdl,port:0,guid:{NEW},hat:0,direction:left\""));
        let back = pads(&next, &[BLUETOOTH]).unwrap();
        assert_eq!(value(&back, "Controls", "player_0_button_dup"), value(&old, "Controls", "player_0_button_dup"));
        assert_eq!(value(&back, "Controls", "player_0_button_a"), value(&old, "Controls", "player_0_button_a"));
        // On the cable only the D-pad changes; an Xbox pad stays as it is.
        const CABLE: [u8; 16] = [3, 0, 0x9a, 0x21, 0x4c, 5, 0, 0, 0xe6, 0x0c, 0, 0, 0, 0, b'h', 0];
        let cable = pads_for(&pads("", &[CABLE]).unwrap(), &[CABLE], true).unwrap();
        assert_eq!(value(&cable, "Controls", "player_0_button_dup"), Some("\"engine:sdl,port:0,guid:030000004c050000e60c000000006800,hat:0,direction:up\""));
        let xbox = pads("", &[BITDO]).unwrap();
        assert_eq!(pads_for(&xbox, &[BITDO], true), None);
    }

    #[test]
    fn defaults_and_pads_are_written_once() {
        let mut text = "[UI]\nfullscreen\\default=true\nfullscreen=false\n\n[Renderer]\nx=1\n".to_owned();
        for (section, key, value) in DEFAULTS { set(&mut text, section, key, value); }
        assert_eq!(value(&text, "UI", "fullscreen"), Some("true"));
        assert_eq!(value(&text, "UI", "fullscreen\\default"), Some("false"));
        assert_eq!(value(&text, "UI", "confirmStop"), Some("2"));
        assert_eq!(value(&text, "Renderer", "x"), Some("1"));

        let keyboard = "[Controls]\nplayer_0_button_a=\"engine:keyboard,code:67,toggle:0\"\n";
        let mapped = pads(keyboard, &[BITDO, BITDO]).unwrap();
        assert_eq!(value(&mapped, "Controls", "player_0_button_a"),
            Some("\"engine:sdl,port:0,guid:03000000c82d00000a31000014017801,button:1\""));
        assert_eq!(value(&mapped, "Controls", "player_1_button_a"),
            Some("\"engine:sdl,port:1,guid:03000000c82d00000a31000014017801,button:1\""));
        assert_eq!(value(&mapped, "Controls", "player_0_button_dup"),
            Some("\"engine:sdl,port:0,guid:03000000c82d00000a31000014017801,hat:0,direction:up\""));
        assert_eq!(value(&mapped, "Controls", "player_0_type"), Some("0"));
        assert_eq!(pads(&mapped, &[BITDO, BITDO]), None);
        let one = pads(&mapped, &[BITDO]).unwrap();
        assert_eq!(value(&one, "Controls", "player_0_connected"), Some("true"));
        assert_eq!(value(&one, "Controls", "player_1_connected"), Some("false"));
        assert_eq!(pads(&one, &[BITDO]), None);
        assert_eq!(pads(keyboard, &[]), None);
    }

    #[test]
    fn connecting_pads_fills_slots_and_promotes_player_two_without_rewriting_manual_bindings() {
        const DUALSENSE: [u8; 16] =
            [5, 0, 7, 7, 0x4c, 5, 0, 0, 0xe6, 0x0c, 0, 0, 0, 0, b'h', 0];
        let first = pads("", &[BITDO]).unwrap();
        let two = pads(&first, &[BITDO, DUALSENSE]).unwrap();
        let expected = eden_guid(DUALSENSE);
        assert_eq!(sdl_device(value(&two, "Controls", "player_1_button_a").unwrap()), Some((expected.as_str(), 0)));
        let promoted = pads(&two, &[DUALSENSE]).unwrap();
        assert_eq!(sdl_device(value(&promoted, "Controls", "player_0_button_a").unwrap()), Some((expected.as_str(), 0)));
        assert_eq!(value(&promoted, "Controls", "player_1_connected"), Some("false"));

        let mut manual = two;
        set(&mut manual, "Controls", "player_0_button_y", "\"engine:keyboard,code:97\"");
        let kept = pads(&manual, &[DUALSENSE]).unwrap_or(manual);
        assert_eq!(value(&kept, "Controls", "player_0_button_y"), Some("\"engine:keyboard,code:97\""));
        assert_eq!(sdl_device(value(&kept, "Controls", "player_1_button_a").unwrap()), Some((expected.as_str(), 0)));
    }
}
