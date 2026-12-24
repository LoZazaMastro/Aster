use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use crate::emulator_bios::{read_firmware_config, write_emulator_config};
use crate::emulators::rom_discovery::plain_path;

pub(crate) fn sony_hidapi(guid: [u8; 16]) -> bool {
    guid[14] == b'h' && guid[4..6] == [0x4c, 0x05]
        && matches!(u16::from_le_bytes([guid[8], guid[9]]), 0x0268 | 0x05c4 | 0x09cc | 0x0ba0 | 0x0ce6 | 0x0df2 | 0x0e5f)
}

/// Andrea, 23 Dec: «un modo che ha Aster di comunicare che sia più future proof per gli emulatori». An emulator
/// that names pads by SDL's identifier follows the SDL it is built with: SDL 2 calls a Bluetooth pad by the USB
/// bus and reads a HIDAPI D-pad as four buttons, SDL 3 keeps the Bluetooth name and reads a hat. Eden changed
/// from one to the other in an update and stopped finding the pad. No emulator is assumed to be on either any
/// more: the answer is read from the program installed now, at every launch. SDL 3 is its own library beside
/// the program, or inside it, where this setting's name exists only in SDL 3.
pub(crate) fn uses_sdl3(folder: &Path, program: &str) -> bool {
    if folder.join("SDL3.dll").is_file() { return true; }
    if folder.join("SDL2.dll").is_file() { return false; }
    program_has(&folder.join(program), "SDL_JOYSTICK_ENHANCED_REPORTS").unwrap_or(false)
}

/// Whether the installed program carries this word: the names an emulator gives its settings and its pad
/// buttons are inside it, so what Aster writes follows the copy that is installed now. None when the
/// program cannot be read; whoever asks keeps what is known to work.
pub(crate) fn program_has(program: &Path, word: &'static str) -> Option<bool> {
    use std::sync::Mutex;
    type Known = std::collections::HashMap<(std::path::PathBuf, &'static str), (u64, std::time::SystemTime, bool)>;
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    let (size, written) = fs::metadata(program).ok().and_then(|data| Some((data.len(), data.modified().ok()?)))?;
    let mut known = KNOWN.lock().unwrap_or_else(|error| error.into_inner());
    let known = known.get_or_insert_with(Default::default);
    let key = (program.to_owned(), word);
    if let Some((_, _, answer)) = known.get(&key).filter(|(bytes, at, _)| *bytes == size && *at == written) { return Some(*answer); }
    let bytes = fs::read(program).ok()?;
    let answer = bytes.windows(word.len()).any(|part| part == word.as_bytes());
    known.insert(key, (size, written, answer));
    Some(answer)
}

/// The pad's identifier as an emulator built with that SDL writes it.
fn sdl_guid(guid: [u8; 16], sdl3: bool) -> String {
    if sdl3 { guid.iter().map(|byte| format!("{byte:02x}")).collect() } else { sdl2_guid(guid) }
}

pub(crate) fn sony_guid(needs_gyro: bool, sdl3: bool) -> Option<String> {
    sony_guids(needs_gyro, sdl3).next()
}

/// The pad Azahar's buttons go to: the first one connected. A Sony pad is named by its SDL 2 GUID (the one its
/// motion uses too); any other pad as «0», which Azahar's SDL engine reads as «every pad it sees», with port 0
/// the first of them, so an Xbox or 8BitDo pad works whatever driver Azahar's SDL 2 opens it with.
pub(crate) fn azahar_pad_guid(sdl3: bool) -> Option<String> {
    crate::guide::connected_pad_guids().into_iter().next()
        .map(|guid| if sony_hidapi(guid) { sdl_guid(guid, sdl3) } else { "0".into() })
}

fn sony_guids(needs_gyro: bool, sdl3: bool) -> impl Iterator<Item = String> {
    crate::guide::connected_pad_guids().into_iter()
        .filter(move |guid| sony_hidapi(*guid) && (!needs_gyro || guid[8..10] != [0x68, 0x02]))
        .map(move |guid| sdl_guid(guid, sdl3))
}

fn sdl2_guid(mut guid: [u8; 16]) -> String {
    // SDL2 uses the USB bus in HIDAPI GUIDs, also for a Bluetooth controller.
    guid[..2].copy_from_slice(&[0x03, 0x00]);
    guid.iter().map(|byte| format!("{byte:02x}")).collect()
}

const CEMU_ERROR: &str = "Could not apply the Wii U controller settings";
// Cemu 2.6 Wii U GamePad defaults, in guest mapping order.
const WII_U_BUTTONS: [u8; 24] = [1, 0, 3, 2, 9, 10, 42, 43, 6, 4, 11, 12, 13, 14, 7, 8, 45, 39, 44, 38, 47, 41, 46, 40];

/// How a pad reaches Cemu: a Sony pad with a gyroscope through SDL (buttons and motion), an Xbox-family pad
/// through XInput by its slot, the way Cemu itself sets them up.
#[derive(Clone, Debug, PartialEq)]
enum CemuPad { Sdl(String), XInput(u32) }

/// Cemu's own XInput defaults (VPADController/ProController::set_default_mapping), as GamePad mapping id →
/// XInput button id: A B X Y L R ZL ZR + - Up Down Left Right StickL StickR, left stick, right stick.
const XINPUT_BUTTONS: [u8; 24] = [13, 12, 15, 14, 8, 9, 42, 43, 4, 5, 0, 1, 2, 3, 6, 7, 39, 45, 44, 38, 41, 47, 46, 40];

/// Player 1 is the Wii U GamePad; players 2-4 hold a Wii U Pro Controller, whose ids skip Home (11).
fn cemu_profile_for(player: usize, pad: &CemuPad) -> String {
    let (kind, shift) = if player == 0 { ("Wii U GamePad", false) } else { ("Wii U Pro Controller", true) };
    let mapping = |index: usize| { let id = index + 1; if shift && id >= 11 { id + 1 } else { id } };
    let mut profile = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<emulated_controller>\n<type>{kind}</type>\n");
    let buttons: &[u8] = match pad {
        CemuPad::Sdl(uuid) => {
            let _ = write!(profile, "<controller><api>SDLController</api><uuid>{uuid}</uuid>\n<motion>true</motion><mappings>\n");
            &WII_U_BUTTONS
        }
        CemuPad::XInput(slot) => {
            let _ = write!(profile, "<controller><api>XInput</api><uuid>{slot}</uuid><display_name>Controller {}</display_name>\n\
                <axis><deadzone>0.15</deadzone><range>1</range></axis><rotation><deadzone>0.15</deadzone><range>1</range></rotation>\
                <trigger><deadzone>0.15</deadzone><range>1</range></trigger><mappings>\n", slot + 1);
            &XINPUT_BUTTONS
        }
    };
    for (index, button) in buttons.iter().enumerate() {
        let _ = writeln!(profile, "<entry><mapping>{}</mapping><button>{button}</button></entry>", mapping(index));
    }
    profile.push_str("</mappings></controller>\n</emulated_controller>\n");
    profile
}

#[cfg(test)]
fn cemu_profile(guid: &str) -> String { cemu_profile_for(0, &CemuPad::Sdl(format!("0_{guid}"))) }

/// The pad of a profile Aster wrote and nobody changed since; None for anything else.
fn cemu_managed_pad(player: usize, profile: &str) -> Option<CemuPad> {
    let field = |tag: &str| profile.split_once(&format!("<{tag}>"))
        .and_then(|(_, rest)| rest.split_once(&format!("</{tag}>"))).map(|(value, _)| value);
    let pad = match field("api")? {
        "SDLController" => field("uuid").filter(|uuid| uuid.split_once('_').is_some_and(|(index, guid)| {
            matches!(index.len(), 1 | 2) && index.bytes().all(|byte| byte.is_ascii_digit())
                && guid.len() == 32 && guid.bytes().all(|byte| byte.is_ascii_hexdigit())
        })).map(|uuid| CemuPad::Sdl(uuid.to_owned()))?,
        "XInput" => CemuPad::XInput(field("uuid")?.parse().ok().filter(|slot| *slot < 4)?),
        _ => return None,
    };
    profile.lines().eq(cemu_profile_for(player, &pad).lines()).then_some(pad)
}

#[cfg(test)]
fn cemu_managed_guid(profile: &str) -> Option<String> {
    match cemu_managed_pad(0, profile)? {
        CemuPad::Sdl(uuid) => uuid.split_once('_').map(|(_, guid)| guid.to_owned()),
        CemuPad::XInput(_) => None,
    }
}

/// The connected pads Cemu can be told about, in connection order (Andrea, 17 Dec: the first pad connected is
/// player 1, the next player 2, and the others move up when one goes). Each pad by the way that suits it.
fn cemu_pads(sdl3: bool) -> Vec<CemuPad> {
    cemu_pads_for(crate::guide::connected_pads().into_iter().map(|pad| (pad.guid, pad.xinput_slot)), sdl3)
}

/// Andrea, 23 Dec: «Sistemali tutti». A pad that is neither Sony's nor on XInput (a Switch Pro Controller)
/// had no way in and was left out. Read through HIDAPI like a Sony pad, Cemu's SDL names it by the same
/// rule, so it goes the same way. Cemu tells two pads of one model apart by a count before the name, from 0:
/// both were written as the first, and the second player moved the first player's pad.
fn cemu_pads_for(pads: impl Iterator<Item = (Option<[u8; 16]>, Option<u32>)>, sdl3: bool) -> Vec<CemuPad> {
    let mut same = std::collections::HashMap::<String, usize>::new();
    pads.filter_map(|(guid, slot)| {
        let sony = guid.filter(|guid| sony_hidapi(*guid) && guid[8..10] != [0x68, 0x02]);
        if sony.is_none() {
            if let Some(slot) = slot.filter(|slot| *slot < 4) { return Some(CemuPad::XInput(slot)); }
        }
        let guid = sony.or_else(|| guid.filter(|guid| guid[14] == b'h' && guid[4..6] != [0x4c, 0x05]))?;
        let guid = sdl_guid(guid, sdl3);
        let count = same.entry(guid.clone()).or_default();
        *count += 1;
        Some(CemuPad::Sdl(format!("{}_{guid}", *count - 1)))
    }).take(4).collect()
}

pub(super) fn prepare_cemu(portable: &Path, sdl3: bool) -> Result<bool, &'static str> {
    let pads = cemu_pads(sdl3);
    let folder = portable.join("controllerProfiles");
    if pads.is_empty() && fs::symlink_metadata(&folder).is_err() { return Ok(false); }
    if fs::symlink_metadata(&folder).is_err_and(|error| error.kind() == ErrorKind::NotFound) {
        fs::create_dir(&folder).map_err(|_| CEMU_ERROR)?;
    }
    if !plain_path(&folder) || !folder.is_dir() { return Err(CEMU_ERROR); }
    let mut changed = false;
    for player in 0..4 {
        let path = folder.join(format!("controller{player}.xml"));
        let original = read_firmware_config(&path, CEMU_ERROR)?;
        // A profile made in Cemu stays; only an absent one or exactly Aster's layout is replaced.
        let owned = match original.as_deref() {
            None => true,
            Some(profile) => cemu_managed_pad(player, profile).is_some(),
        };
        if !owned { continue; }
        match pads.get(player) {
            Some(pad) => {
                let profile = cemu_profile_for(player, pad);
                if original.as_deref().is_some_and(|current| current.lines().eq(profile.lines())) { continue; }
                // Cemu itself applies a named per-title profile, when present, before the default.
                changed |= write_emulator_config(&path, original.as_deref(), &profile, CEMU_ERROR)?;
            }
            // Aster's own profile for a pad that is gone: the player leaves with it. Player 1 keeps its
            // last pad, since Cemu without a profile has no controller at all.
            None if player > 0 && original.is_some() => {
                fs::remove_file(&path).map_err(|_| CEMU_ERROR)?;
                changed = true;
            }
            None => {}
        }
    }
    Ok(changed)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cemu_default_profile_preserves_the_full_uuid_and_maps_all_buttons() {
        let guid = "0300e19e4c050000e60c000000006800";
        let xml = cemu_profile(guid);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let root = doc.root_element();
        assert_eq!(root.tag_name().name(), "emulated_controller");
        let controller = root.children().find(|node| node.has_tag_name("controller")).unwrap();
        let field = |key| controller.children().find(|node| node.has_tag_name(key)).and_then(|node| node.text());
        assert_eq!(field("uuid"), Some("0_0300e19e4c050000e60c000000006800"));
        assert_eq!(field("motion"), Some("true"));
        assert_eq!(controller.descendants().filter(|node| node.has_tag_name("entry")).count(), 24);
    }

    #[test]
    fn cemu_accepts_only_the_layout_aster_can_replace() {
        let guid = "0300e19e4c050000e60c000000006800";
        let generated = cemu_profile(guid);
        assert_eq!(cemu_managed_guid(&generated).as_deref(), Some(guid));
        assert_eq!(cemu_managed_guid(&generated.replace('\n', "\r\n")).as_deref(), Some(guid));
        assert_eq!(cemu_managed_guid(&generated.replace("<motion>true", "<motion>false")), None);
        assert_eq!(cemu_managed_guid(&generated.replace("<button>42", "<button>12")), None);
    }

    #[test]
    fn an_xbox_pad_reaches_cemu_by_xinput_and_a_second_player_holds_a_pro_controller() {
        let pad = CemuPad::XInput(1);
        let first = cemu_profile_for(0, &pad);
        assert!(first.contains("<type>Wii U GamePad</type>"));
        assert!(first.contains("<api>XInput</api><uuid>1</uuid>"));
        assert!(first.contains("<entry><mapping>1</mapping><button>13</button></entry>"));
        assert!(first.contains("<entry><mapping>11</mapping><button>0</button></entry>"));
        let second = cemu_profile_for(1, &pad);
        assert!(second.contains("<type>Wii U Pro Controller</type>"));
        assert!(second.contains("<entry><mapping>12</mapping><button>0</button></entry>"));
        assert!(!second.contains("<mapping>11</mapping>"));
        assert_eq!(cemu_managed_pad(1, &second), Some(pad.clone()));
        assert_eq!(cemu_managed_pad(0, &second), None);
        assert_eq!(cemu_managed_pad(1, &second.replace("<button>13", "<button>12")), None);
    }

    #[test]
    fn sdl2_uses_usb_bus_for_sony_bluetooth_hidapi_but_preserves_the_checksum() {
        let guid = [5, 0, 0xe1, 0x9e, 0x4c, 5, 0, 0, 0xe6, 0x0c, 0, 0, 0, 0, b'h', 0];
        assert!(sony_hidapi(guid));
        assert_eq!(sdl2_guid(guid), "0300e19e4c050000e60c000000006800");
        assert_eq!(sdl_guid(guid, false), sdl2_guid(guid));
        // An emulator built with SDL 3 keeps the pad's Bluetooth name.
        assert_eq!(sdl_guid(guid, true), "0500e19e4c050000e60c000000006800");
    }

    #[test]
    fn every_pad_cemu_can_read_gets_a_place_and_twins_are_told_apart() {
        let sense = [5, 0, 0xe1, 0x9e, 0x4c, 5, 0, 0, 0xe6, 0x0c, 0, 0, 0, 0, b'h', 0];
        let switch = [3, 0, 0x11, 0x22, 0x7e, 5, 0, 0, 0x09, 0x20, 0, 0, 0, 0, b'h', 0];
        let other = [3, 0, 0, 0, 0x5e, 4, 0, 0, 0x12, 0x0b, 0, 0, 0, 0, b'r', 0];
        let pads = cemu_pads_for([(Some(sense), None), (Some(other), Some(1)), (Some(sense), None), (Some(switch), None), (Some(other), None)].into_iter(), false);
        assert_eq!(pads, vec![
            CemuPad::Sdl("0_0300e19e4c050000e60c000000006800".into()), CemuPad::XInput(1),
            CemuPad::Sdl("1_0300e19e4c050000e60c000000006800".into()), CemuPad::Sdl("0_030011227e0500000920000000006800".into()),
        ]);
        // The second twin's profile is still one Aster wrote, and can be replaced.
        let CemuPad::Sdl(twin) = &pads[2] else { panic!() };
        assert_eq!(cemu_managed_pad(1, &cemu_profile_for(1, &pads[2])), Some(CemuPad::Sdl(twin.clone())));
    }

    #[test]
    fn the_sdl_an_emulator_carries_is_read_from_its_folder_and_program() {
        let dir = std::env::temp_dir().join(format!("aster-sdl-probe-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert!(!uses_sdl3(&dir, "emu.exe"));
        fs::write(dir.join("emu.exe"), b"..SDL_JOYSTICK_HIDAPI_PS5_RUMBLE..").unwrap();
        assert!(!uses_sdl3(&dir, "emu.exe"));
        fs::write(dir.join("new.exe"), b"..SDL_JOYSTICK_ENHANCED_REPORTS..").unwrap();
        assert!(uses_sdl3(&dir, "new.exe"));
        // Its own library beside the program settles it without reading the program.
        fs::write(dir.join("SDL2.dll"), b"x").unwrap();
        assert!(!uses_sdl3(&dir, "new.exe"));
        fs::write(dir.join("SDL3.dll"), b"x").unwrap();
        assert!(uses_sdl3(&dir, "emu.exe"));
        let _ = fs::remove_dir_all(&dir);
    }
}
