//! Default RPCS3 pad bindings for physically connected SDL pads.
use std::fs;
use std::path::Path;

/// RPCS3's defaults for an XInput pad (xinput_pad_handler init_config), so the file is complete: a missing
/// binding would be read as unbound. The one exception is the PS button, left unbound on purpose: RPCS3
/// would otherwise open its own home menu on Guide/PS while Aster opens Home on the same press.
const PLAYER_ONE: &str = "Player 1 Input:
  Handler: XInput
  Device: XInput Pad #0
  Config:
    Left Stick Left: LS X-
    Left Stick Down: LS Y-
    Left Stick Right: LS X+
    Left Stick Up: LS Y+
    Right Stick Left: RS X-
    Right Stick Down: RS Y-
    Right Stick Right: RS X+
    Right Stick Up: RS Y+
    Start: Start
    Select: Back
    PS Button: \"\"
    Square: X
    Cross: A
    Circle: B
    Triangle: Y
    Left: Left
    Down: Down
    Right: Right
    Up: Up
    R1: RB
    R2: RT
    R3: RS
    L1: LB
    L2: LT
    L3: LS
    IR Nose: \"\"
    IR Tail: \"\"
    IR Left: \"\"
    IR Right: \"\"
    Tilt Left: \"\"
    Tilt Right: \"\"
    Motion Sensor X:
      Axis: \"\"
      Mirrored: false
      Shift: 0
    Motion Sensor Y:
      Axis: \"\"
      Mirrored: false
      Shift: 0
    Motion Sensor Z:
      Axis: \"\"
      Mirrored: false
      Shift: 0
    Motion Sensor G:
      Axis: \"\"
      Mirrored: false
      Shift: 0
    Orientation Reset Button: \"\"
    Orientation Enabled: false
    Pressure Intensity Button: \"\"
    Pressure Intensity Percent: 50
    Pressure Intensity Toggle Mode: false
    Pressure Intensity Deadzone: 0
    Analog Limiter Button: \"\"
    Analog Limiter Toggle Mode: false
    Left Stick Multiplier: 100
    Right Stick Multiplier: 100
    Left Stick Deadzone: 7849
    Right Stick Deadzone: 8689
    Left Stick Anti-Deadzone: 4259
    Right Stick Anti-Deadzone: 4259
    Left Trigger Threshold: 30
    Right Trigger Threshold: 30
    Left Pad Squircling Factor: 8000
    Right Pad Squircling Factor: 8000
    Color Value R: 0
    Color Value G: 0
    Color Value B: 20
    Blink LED when battery is below 20%: true
    Use LED as a battery indicator: false
    LED battery indicator brightness: 50
    Player LED enabled: true
    Large Vibration Motor Multiplier: 100
    Small Vibration Motor Multiplier: 100
    Switch Vibration Motors: false
    Mouse Movement Mode: Relative
    Mouse Deadzone X Axis: 60
    Mouse Deadzone Y Axis: 60
    Mouse Acceleration X Axis: 200
    Mouse Acceleration Y Axis: 250
    Left Stick Lerp Factor: 100
    Right Stick Lerp Factor: 100
    Analog Button Lerp Factor: 100
    Trigger Lerp Factor: 100
    Device Class Type: 0
    Vendor ID: 1356
    Product ID: 616
  Buddy Device: \"\"
";

fn other_player(n: usize) -> String {
    format!("Player {n} Input:\n  Handler: \"Null\"\n  Device: \"Null\"\n  Buddy Device: \"\"\n")
}

fn sdl_player(slot: usize, device: &str) -> String {
    let device = device.replace('\\', "\\\\").replace('"', "\\\"");
    PLAYER_ONE.replacen("Player 1 Input:", &format!("Player {slot} Input:"), 1)
        .replace("Handler: XInput", "Handler: SDL")
        .replace("Device: XInput Pad #0", &format!("Device: \"{device}\""))
        .replace("Square: X", "Square: West")
        .replace("Cross: A", "Cross: South")
        .replace("Circle: B", "Circle: East")
        .replace("Triangle: Y", "Triangle: North")
        .replace("Left Stick Deadzone: 7849", "Left Stick Deadzone: 8000")
        .replace("Right Stick Deadzone: 8689", "Right Stick Deadzone: 8000")
        .replace("Trigger Threshold: 30", "Trigger Threshold: 0")
        .replace("LED battery indicator brightness: 50", "LED battery indicator brightness: 10")
}

fn device_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut ordinals = std::collections::HashMap::<&str, usize>::new();
    names.into_iter().filter(|name| !name.chars().any(char::is_control)).map(|name| {
        let ordinal = ordinals.entry(name).or_default();
        *ordinal += 1;
        format!("{name} {ordinal}")
    }).collect()
}

fn unquote(value: &str) -> &str {
    let value = value.trim();
    value.strip_prefix('"').and_then(|value| value.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|value| value.strip_suffix('\'')))
        .unwrap_or(value)
}

fn field<'a>(section: &'a str, field: &str) -> Option<&'a str> {
    section.lines().find_map(|line| line.strip_prefix(field)).map(unquote)
}

/// The PS button is cleared separately, so its value never decides whether a section is Aster's own.
fn is_ps_button(line: &str) -> bool {
    line.trim_start().starts_with("PS Button:")
}

fn same_section(left: &str, right: &str) -> bool {
    left.lines().filter(|line| !is_ps_button(line)).map(str::trim_end)
        .eq(right.lines().filter(|line| !is_ps_button(line)).map(str::trim_end))
}

fn active_sdl_config(section: &str) -> Option<Vec<&str>> {
    let mut lines = Vec::new();
    let mut section = section.lines();
    section.find(|line| *line == "  Config:")?;
    for line in section.take_while(|line| !line.starts_with("  Saved Configurations:") && !line.starts_with("  Buddy Device:")) {
        let value = line.trim_end();
        if value.is_empty() || value == "    Vibration Threshold: 63" || is_ps_button(value) { continue; }
        // RPCS3's stock SDL profile defaults for these keys, besides Aster's original defaults.
        lines.push(match value {
            "    Left Pad Squircling Factor: 4000" => "    Left Pad Squircling Factor: 8000",
            "    Right Pad Squircling Factor: 4000" => "    Right Pad Squircling Factor: 8000",
            other => other,
        });
    }
    lines.sort_unstable();
    Some(lines)
}

fn matches_automatic_sdl(section: &str, slot: usize, device: &str) -> bool {
    active_sdl_config(section).is_some_and(|configured| {
        active_sdl_config(&sdl_player(slot, device)).is_some_and(|expected| configured == expected)
    })
}

/// The surrounding profile stays byte-identical, including preset values of other handlers.
fn set_sdl_device(section: &str, device: &str) -> Option<String> {
    let mut offset = 0;
    for line in section.split_inclusive('\n') {
        if line.starts_with("  Device:") {
            let config = sdl_player(1, device);
            let name = config.lines().find(|line| line.starts_with("  Device:"))?;
            let mut next = section.to_owned();
            let end = offset + line.trim_end_matches(['\n', '\r']).len();
            next.replace_range(offset..end, name);
            return Some(next);
        }
        offset += line.len();
    }
    None
}

fn configure(original: &str, devices: &[String]) -> Option<String> {
    let mut positions = [const { None }; 7];
    let mut header = None;
    let mut offset = 0;
    for line in original.split_inclusive('\n') {
        let name = line.trim_end();
        if !line.starts_with([' ', '\t', '#']) && !name.is_empty() {
            if let Some((slot, start)) = header.take() {
                positions[slot] = Some(start..offset);
            }
            if let Some(slot) = name.strip_prefix("Player ").and_then(|name| name.strip_suffix(" Input:"))
                .and_then(|number| number.parse::<usize>().ok()).and_then(|slot| slot.checked_sub(1)).filter(|&slot| slot < 7)
            {
                if positions[slot].is_some() { return None; }
                header = Some((slot, offset));
            }
        }
        offset += line.len();
    }
    if let Some((slot, start)) = header { positions[slot] = Some(start..offset); }
    // Preserve files with an unrelated or noncanonical shape.
    if !original.trim().is_empty() && positions.iter().all(Option::is_none) { return None; }

    let mut available = devices.to_vec();
    let mut changeable = [false; 7];
    for (index, span) in positions.iter().enumerate() {
        let section = span.as_ref().map(|span: &std::ops::Range<usize>| &original[span.clone()]).unwrap_or("");
        let device = field(section, "  Device:");
        let handler = field(section, "  Handler:");
        changeable[index] = match handler {
            None if section.is_empty() => true,
            Some("" | "Null" | "Keyboard") => true,
            Some("XInput") if index == 0 => same_section(section, PLAYER_ONE),
            Some("SDL") => device.is_some_and(|device| {
                let name = device.replace("\\\"", "\"").replace("\\\\", "\\");
                matches_automatic_sdl(section, index + 1, &name)
            }),
            _ => false,
        };
        if !changeable[index] && handler == Some("SDL") {
            if let Some(device) = device {
                let name = device.replace("\\\"", "\"").replace("\\\\", "\\");
                available.retain(|candidate| candidate != &name);
            }
        }
    }

    let mut replacements = Vec::new();
    let mut appended = String::new();
    let mut available = available.into_iter();
    for (index, range) in positions.into_iter().enumerate() {
        if !changeable[index] { continue; }
        let section = range.as_ref().map(|span| &original[span.clone()]).unwrap_or("");
        let slot = index + 1;
        let handler = field(section, "  Handler:");
        if handler == Some("SDL") {
            if devices.is_empty() { continue; }
            let device = available.next().unwrap_or_default();
            if let Some(range) = range {
                if let Some(next) = set_sdl_device(section, &device).filter(|next| next != section) {
                    replacements.push((range, next));
                }
            }
            continue;
        }
        let next = if devices.is_empty() {
            if index != 0 || handler == Some("XInput") { continue; }
            PLAYER_ONE.to_owned()
        } else if let Some(device) = available.next() {
            sdl_player(slot, &device)
        } else if index == 0 && handler == Some("XInput") {
            other_player(slot)
        } else {
            continue;
        };
        if same_section(section, &next) { continue; }
        if let Some(range) = range {
            // Preserve any comments and whitespace following the current player section.
            let trailing = section.lines().rev().take_while(|line| line.trim().is_empty() || line.starts_with('#')).count();
            let end = section.split_inclusive('\n').rev().take(trailing).map(str::len).sum::<usize>();
            replacements.push((range.start..range.end - end, next));
        } else {
            appended.push_str(&next);
        }
    }
    if replacements.is_empty() && appended.is_empty() { return None; }
    let mut result = original.to_owned();
    replacements.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
    for (span, next) in replacements { result.replace_range(span, &next); }
    if !appended.is_empty() {
        if !result.is_empty() && !result.ends_with('\n') { result.push('\n'); }
        result.push_str(&appended);
    }
    Some(result)
}

/// Bindings RPCS3 or Aster put on the PS button by default (XInput and SDL "Guide", SDL's newer
/// "Back&Start,Guide", "PS" on the Sony handlers). Anything else was picked by the player.
const STOCK_PS_BUTTON: [&str; 3] = ["Guide", "Back&Start,Guide", "PS"];

/// Clear the PS button in every player and in every saved handler configuration of a profile, so the
/// Guide/PS press (or a combo RPCS3 maps to it) only ever reaches Aster's Home. The keyboard handler is
/// left alone: its PS key is a keyboard key, not a controller button. Every other byte stays as it was.
/// Returns the new text and the bindings the player had chosen themselves.
fn clear_ps_button(original: &str) -> Option<(String, Vec<String>)> {
    let mut result = String::with_capacity(original.len());
    let mut chosen = Vec::<String>::new();
    let mut changed = false;
    let (mut handler, mut saved_handler, mut in_saved) = (None::<&str>, None::<&str>, false);
    for line in original.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let ending = &line[body.len()..];
        let key = body.trim_start_matches(' ');
        let indent = body.len() - key.len();
        match indent {
            0 if !key.is_empty() && !key.starts_with('#') => (handler, saved_handler, in_saved) = (None, None, false),
            2 => {
                in_saved = key.starts_with("Saved Configurations:");
                if let Some(value) = key.strip_prefix("Handler:") { handler = Some(unquote(value)); }
            }
            // Saved configurations are keyed by handler name: "    XInput:".
            4 if in_saved && key.ends_with(':') => saved_handler = Some(unquote(key.trim_end_matches(':'))),
            _ => {}
        }
        if let Some(value) = key.strip_prefix("PS Button:") {
            let value = unquote(value);
            let owner = if in_saved { saved_handler } else { handler };
            if !value.is_empty() && owner != Some("Keyboard") {
                if !STOCK_PS_BUTTON.contains(&value) && !chosen.iter().any(|known| known == value) {
                    chosen.push(value.to_owned());
                }
                result.push_str(&body[..indent]);
                result.push_str("PS Button: \"\"");
                result.push_str(ending);
                changed = true;
                continue;
            }
        }
        result.push_str(line);
    }
    changed.then_some((result, chosen))
}

/// Reconcile the global profile and keep the PS button unbound in every profile, the per-game ones
/// included, since those take precedence over the global one. Runs before every managed launch, so a
/// profile rewritten by an RPCS3 update or by its pad settings is cleared again the next time.
pub(crate) fn prepare(root: &Path) -> Result<String, String> {
    let configs = root.join("portable/config/input_configs");
    let folder = configs.join("global");
    if !crate::emulators::rom_discovery::plain_path(root) { return Err("RPCS3 folder not usable".into()); }
    let file = folder.join("Default.yml");
    const ERROR: &str = "Could not update the RPCS3 controller profile";
    let current = crate::emulator_bios::read_firmware_config(&file, ERROR)?;
    let names: Vec<_> = crate::guide::connected_pads().into_iter().filter_map(|pad| pad.sdl_name).collect();
    // RPCS3 finds a pad by its name: the one RPCS3 itself reads, learnt from its own log (pad_names).
    let names = crate::pad_names::as_seen(&configs, "rpcs3",
        crate::pad_names::Log::Whole(&root.join("portable/log/RPCS3.log")), &names, crate::pad_names::rpcs3_seen);
    let devices = device_names(names.iter().map(String::as_str));
    let configured = configure(current.as_deref().unwrap_or_default(), &devices);
    let mapped = configured.is_some();
    let base = configured.or_else(|| current.clone());
    let mut chosen = Vec::new();
    let mut cleared = 0usize;
    let text = match base.as_deref().and_then(clear_ps_button) {
        Some((text, picked)) => {
            cleared += 1;
            chosen.extend(picked.into_iter().map(|value| format!("global/Default.yml: {value}")));
            Some(text)
        }
        None => base,
    };
    if let Some(text) = text.filter(|text| current.as_deref() != Some(text.as_str())) {
        fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        if current.is_some() {
            let backup = folder.join("Default.yml.aster-original");
            if !backup.exists() { fs::copy(&file, backup).map_err(|error| error.to_string())?; }
        }
        crate::emulator_bios::write_emulator_config(&file, current.as_deref(), &text, ERROR)?;
    }

    // Other global profiles and the per-game ones: input_configs/<global or title id>/<profile>.yml.
    let mut failed = Vec::new();
    for folder in fs::read_dir(&configs).into_iter().flatten().flatten() {
        if !folder.file_type().is_ok_and(|kind| kind.is_dir()) { continue; }
        for entry in fs::read_dir(folder.path()).into_iter().flatten().flatten() {
            let path = entry.path();
            if path == file || !entry.file_type().is_ok_and(|kind| kind.is_file())
                || !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("yml")) { continue; }
            let name = format!("{}/{}", folder.file_name().to_string_lossy(), entry.file_name().to_string_lossy());
            let outcome = crate::emulator_bios::read_firmware_config(&path, ERROR).and_then(|original| {
                let Some(original) = original else { return Ok(()) };
                let Some((text, picked)) = clear_ps_button(&original) else { return Ok(()) };
                // The player's own binding is kept beside the profile, once.
                if !picked.is_empty() {
                    let mut backup = path.clone().into_os_string();
                    backup.push(".aster-original");
                    let backup = std::path::PathBuf::from(backup);
                    if !backup.exists() { fs::copy(&path, backup).map_err(|_| ERROR)?; }
                }
                crate::emulator_bios::write_emulator_config(&path, Some(&original), &text, ERROR)?;
                cleared += 1;
                chosen.extend(picked.into_iter().map(|value| format!("{name}: {value}")));
                Ok(())
            });
            if outcome.is_err() { failed.push(name); }
        }
    }

    // Once per binding: after this the profile holds an empty PS button, so a later launch only
    // reports again if the player binds it again inside RPCS3.
    if !chosen.is_empty() {
        crate::failure::log("INFO", crate::failure::Code::Rpcs3PsButtonCleared, &format!(
            "RPCS3 PS button binding chosen in RPCS3 cleared so Home stays with Aster ({})", chosen.join("; ")));
    }
    let mapping = if mapped { "automatic controller mapping updated" } else { "automatic controller mapping already in sync" };
    let ps = match cleared {
        0 => "PS button already unbound".to_owned(),
        count => format!("PS button unbound in {count} profile(s)"),
    };
    if !failed.is_empty() {
        return Err(format!("{mapping}; {ps}; could not update {}", failed.join(", ")));
    }
    Ok(format!("{mapping}; {ps}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promotes_the_surviving_sdl_pad_and_preserves_a_manual_player() {
        let manual = "Player 3 Input:\n  Handler: DualSense\n  Device: DualSense Pad #1\n  Config:\n    Cross: Other\n";
        let initial = format!("{PLAYER_ONE}{manual}");
        let devices = device_names(["8BitDo", "PS5 Controller"]);
        assert_eq!(devices, ["8BitDo 1", "PS5 Controller 1"]);
        let migrated = configure(&initial, &devices).unwrap();
        assert!(migrated.contains("Player 1 Input:\n  Handler: SDL\n  Device: \"8BitDo 1\"\n"));
        assert!(migrated.contains("Player 2 Input:\n  Handler: SDL\n  Device: \"PS5 Controller 1\"\n"));
        assert!(migrated.contains(manual));
        assert_eq!(configure(&migrated, &devices), None);
        let devices = device_names(["PS5 Controller"]);
        let promoted = configure(&migrated, &devices).unwrap();
        assert!(promoted.contains("Player 1 Input:\n  Handler: SDL\n  Device: \"PS5 Controller 1\"\n"));
        assert!(promoted.contains("Player 2 Input:\n  Handler: SDL\n  Device: \"\"\n"));
        assert!(promoted.contains(manual));
        assert_eq!(configure(&promoted, &devices), None);
    }

    #[test]
    fn distinct_ordinals_and_manual_sdl_bindings_are_respected() {
        let manual = "Player 1 Input:\n  Handler: SDL\n  Device: PS5 Controller 1\n  Config:\n    Cross: West\n";
        let devices = device_names(["PS5 Controller", "PS5 Controller"]);
        let result = configure(manual, &devices).unwrap();
        assert!(result.starts_with(manual));
        assert!(result.contains("Player 2 Input:\n  Handler: SDL\n  Device: \"PS5 Controller 2\"\n"));
        assert!(!result.contains("Player 3 Input:"));
        assert_eq!(configure(&result, &devices), None);

        let fallback = configure("", &[]).unwrap();
        assert!(fallback.contains("Handler: XInput"));
        assert_eq!(configure(&fallback, &[]), None);
    }
    #[test]
    fn retargets_a_reserialized_default_without_changing_other_bytes() {
        let section = sdl_player(1, "XInput Controller #1 1")
            .replace("    PS Button: \"\"\n", "    PS Button: \"Back&Start,Guide\"\n")
            .replace("Pad Squircling Factor: 8000", "Pad Squircling Factor: 4000")
            .replace("  Buddy Device:", "    Vibration Threshold: 63\n  Buddy Device:");
        let config = format!("{section}  Saved Configurations:\n    XInput:\n      Config:\n        Cross: X\n")
            .replace('\n', "\r\n");
        let devices = device_names(["PS5 Controller"]);
        let updated = configure(&config, &devices).unwrap();
        assert_eq!(updated, config.replace("XInput Controller #1 1", "PS5 Controller 1"));
        assert_eq!(configure(&updated, &devices), None);

        let custom = config.replace("Cross: South", "Cross: North");
        let updated = configure(&custom, &devices).unwrap();
        assert!(updated.starts_with(&custom));
        assert!(updated.ends_with(&sdl_player(2, "PS5 Controller 1")));
    }

    #[test]
    fn older_guide_defaults_still_count_as_automatic() {
        let old = PLAYER_ONE.replace("    PS Button: \"\"\n", "    PS Button: Guide\n");
        let devices = device_names(["PS5 Controller"]);
        let migrated = configure(&old, &devices).unwrap();
        assert!(migrated.contains("Player 1 Input:\n  Handler: SDL\n  Device: \"PS5 Controller 1\"\n"));
    }

    #[test]
    fn clears_the_ps_button_everywhere_but_the_keyboard() {
        let profile = "Player 1 Input:\r\n  Handler: SDL\r\n  Device: \"PS5 Controller 1\"\r\n  Config:\r\n    Select: Back\r\n    PS Button: \"Back&Start,Guide\"\r\n    Cross: South\r\n  Saved Configurations:\r\n    XInput:\r\n      Config:\r\n        PS Button: Guide\r\n    Keyboard:\r\n      Config:\r\n        PS Button: Backspace\r\n  Buddy Device: \"\"\r\nPlayer 2 Input:\r\n  Handler: DualSense\r\n  Device: DualSense Pad #1\r\n  Config:\r\n    PS Button: Triangle\r\nPlayer 3 Input:\r\n  Handler: Keyboard\r\n  Device: Keyboard\r\n  Config:\r\n    PS Button: Backspace\r\n";
        let (cleared, chosen) = clear_ps_button(profile).unwrap();
        assert_eq!(chosen, ["Triangle"]);
        let expected = profile
            .replace("    PS Button: \"Back&Start,Guide\"\r\n", "    PS Button: \"\"\r\n")
            .replace("        PS Button: Guide\r\n", "        PS Button: \"\"\r\n")
            .replace("    PS Button: Triangle\r\n", "    PS Button: \"\"\r\n");
        assert_eq!(cleared, expected);
        assert_eq!(cleared.matches("PS Button: Backspace").count(), 2);
        assert_eq!(clear_ps_button(&cleared), None);
        assert_eq!(clear_ps_button(PLAYER_ONE), None);
    }
}
