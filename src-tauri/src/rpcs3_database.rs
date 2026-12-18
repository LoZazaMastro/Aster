//! RPCS3's own database of recommended settings per game (GuiConfigs/config_database.dat, shipped
//! and updated with the emulator), applied automatically before each launch. RPCS3 itself uses it
//! only through «Boot with Database + Global Configuration»; with `--no-gui` it never does, so Aster
//! writes the recommendations as the game's custom configuration, which RPCS3 lays over the global
//! one. Language and license area are left to the player's global settings, and so is every option
//! the player chose in Aster. A custom configuration the player made in RPCS3 is never touched.
use std::fs;
use std::io::Read;
use std::path::Path;

pub(crate) const MARK: &str = "# Aster: RPCS3 database settings for this game. Saving a custom configuration in RPCS3 makes it yours.";
const IGNORED: [(&str, &str); 2] = [("System", "Language"), ("System", "License Area")];
const MAX_DATABASE: u64 = 16 << 20;

fn read_limited(path: &Path, max: u64) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    fs::File::open(path).ok()?.take(max + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= max).then_some(data)
}

fn valid_serial(serial: &str) -> bool {
    let bytes = serial.as_bytes();
    bytes.len() == 9 && bytes[..4].iter().all(u8::is_ascii_uppercase) && bytes[4..].iter().all(u8::is_ascii_digit)
}

/// The game code (BLES00759) of a PS3 disc image or of the EBOOT.BIN of an extracted or installed game.
pub(crate) fn serial(rom: &Path) -> Option<String> {
    let sfo = game_sfo(rom)?;
    sfo_serial(&sfo)
}

fn game_sfo(rom: &Path) -> Option<Vec<u8>> {
    let sfo = if rom.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("iso")) {
        crate::rom_signatures::ps3_iso_sfo(rom)?
    } else {
        read_limited(&rom.parent()?.parent()?.join("PARAM.SFO"), 65_536)?
    };
    Some(sfo)
}

fn sfo_serial(sfo: &[u8]) -> Option<String> {
    crate::emulators::ps3_text(&sfo, b"TITLE_ID").map(|id| id.trim_end_matches('\0').trim().to_owned()).filter(|id| valid_serial(id))
}

pub(crate) fn patch_identity(root: &Path, rom: &Path) -> Option<(String, Option<String>)> {
    let sfo = game_sfo(rom)?;
    let serial = sfo_serial(&sfo)?;
    let installed = root.join("portable/dev_hdd0/game").join(&serial).join("PARAM.SFO");
    let updated = installed.ancestors().all(crate::emulators::rom_discovery::plain_path)
        .then(|| read_limited(&installed, 65_536)).flatten()
        .filter(|sfo| sfo_serial(sfo).as_deref() == Some(serial.as_str()));
    let version = crate::emulators::ps3_text(updated.as_deref().unwrap_or(&sfo), b"APP_VER")
        .map(|text| text.trim_matches('\0').trim().to_owned())
        .filter(|text| text.len() == 5 && text.bytes().enumerate().all(|(index, ch)| if index == 2 { ch == b'.' } else { ch.is_ascii_digit() }));
    Some((serial, version))
}

fn recommended(database: &[u8], serial: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(database).ok()?;
    value.get("games")?.get(serial)?.get("config")?.as_str().map(str::to_owned)
}

fn indent(line: &str) -> usize { line.len() - line.trim_start_matches(' ').len() }

/// The database snippet without the ignored keys and the keys `user_set` claims, and without any
/// section left empty. Sections nest by two spaces, as RPCS3 writes them ("Video/Vulkan").
pub(crate) fn filtered(config: &str, user_set: impl Fn(&str, &str) -> bool) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut parents: Vec<(usize, &str)> = Vec::new();
    for line in config.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') { continue; }
        let depth = indent(line);
        let body = line.trim_start();
        if body.starts_with("- ") { kept.push(line); continue; }
        while parents.last().is_some_and(|(at, _)| *at >= depth) { parents.pop(); }
        let Some((key, value)) = body.split_once(':') else { kept.push(line); continue };
        if value.trim().is_empty() {
            parents.push((depth, key.trim()));
            kept.push(line);
            continue;
        }
        let section = parents.iter().map(|(_, name)| *name).collect::<Vec<_>>().join("/");
        let key = key.trim();
        if IGNORED.contains(&(section.as_str(), key)) || user_set(&section, key) { continue; }
        kept.push(line);
    }
    // A section header stays only when something deeper follows it.
    let mut result: Vec<&str> = Vec::new();
    for line in kept.into_iter().rev() {
        let header = !line.trim_start().starts_with("- ")
            && line.trim_end().ends_with(':');
        if header && !result.last().is_some_and(|next| indent(next) > indent(line)) { continue; }
        result.push(line);
    }
    result.reverse();
    result.join("\n")
}

/// Where Aster keeps the settings chosen for one game alone, beside the game's configuration file.
pub(crate) fn game_choices_file(config: &Path) -> std::path::PathBuf {
    let mut name = config.file_name().unwrap_or_default().to_os_string();
    name.push(".aster-game.json");
    config.with_file_name(name)
}

/// The game's own choices as (section, key, value), sections written "Video/Vulkan".
fn game_choices(config: &Path) -> Vec<(String, String, String)> {
    let Some(data) = read_limited(&game_choices_file(config), 1 << 20) else { return Vec::new() };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&data) else { return Vec::new() };
    value.get("values").and_then(|values| values.as_object()).map(|values| values.values().filter_map(|choice| {
        let text = |name: &str| choice.get(name)?.as_str().map(str::to_owned);
        let (section, key, raw) = (text("section")?, text("key")?, text("raw")?);
        // One plain scalar per line: nothing that could open another key or a comment.
        let plain = |text: &str| !text.is_empty() && !text.contains(['\n', '\r', '#', '"', '\'']) && !text.contains(": ");
        (plain(&section) && plain(&key) && plain(&raw) && !key.contains(':')).then_some((section, key, raw))
    }).collect()).unwrap_or_default()
}

/// `base` with each choice written under its section, which is made when the database had nothing there.
pub(crate) fn with_choices(base: &str, choices: &[(String, String, String)]) -> String {
    let mut lines: Vec<String> = base.lines().map(str::to_owned).collect();
    for (section, key, value) in choices {
        let (mut start, mut end, mut depth) = (0, lines.len(), 0);
        for name in section.split('/') {
            let header = format!("{}{name}:", " ".repeat(depth));
            match (start..end).find(|&at| lines[at].trim_end() == header) {
                Some(at) => {
                    start = at + 1;
                    end = (start..end).find(|&at| indent(&lines[at]) <= depth).unwrap_or(end);
                }
                None => {
                    lines.insert(end, header);
                    start = end + 1;
                    end = start;
                }
            }
            depth += 2;
        }
        lines.insert(start, format!("{}{key}: {value}", " ".repeat(depth)));
    }
    lines.join("\n")
}

/// Writes, refreshes or removes Aster's custom configuration for the game. Returns what happened, for the log.
pub(crate) fn apply(root: &Path, rom: &Path, user_set: impl Fn(&str, &str) -> bool) -> Result<String, &'static str> {
    const ERROR: &str = "Could not apply the PlayStation 3 settings";
    let Some(serial) = serial(rom) else { return Ok("game code not found; database settings skipped".into()) };
    let database = [root.join("GuiConfigs/config_database.dat"), root.join("portable/GuiConfigs/config_database.dat")]
        .into_iter().find_map(|path| read_limited(&path, MAX_DATABASE));
    let directory = root.join("portable/config/custom_configs");
    let file = directory.join(format!("config_{serial}.yml"));
    // Andrea, 14 Dec: the settings chosen in Aster for this game alone go on top of the database's.
    let game = game_choices(&file);
    let base = database.as_deref()
        .and_then(|data| recommended(data, &serial))
        .map(|config| filtered(&config, |section, key| user_set(section, key) || game.iter().any(|(s, k, _)| s == section && k == key)))
        .unwrap_or_default();
    let wanted = Some(with_choices(&base, &game)).filter(|config| !config.trim().is_empty());
    if !crate::emulators::rom_discovery::plain_path(&root.join("portable/config")) { return Err(ERROR); }
    let existing = match fs::symlink_metadata(&file) {
        Ok(meta) if meta.is_file() => Some(read_limited(&file, 1 << 20).and_then(|data| String::from_utf8(data).ok()).unwrap_or_default()),
        Ok(_) => return Err(ERROR),
        Err(_) => None,
    };
    if existing.as_deref().is_some_and(|text| !text.starts_with(MARK)) {
        return Ok(format!("{serial}: the player's own custom configuration kept"));
    }
    let Some(wanted) = wanted else {
        if existing.is_some() { fs::remove_file(&file).map_err(|_| ERROR)?; }
        return Ok(format!("{serial}: no database settings{}", if database.is_none() { " (database not found)" } else { "" }));
    };
    let content = format!("{MARK}\n{wanted}\n");
    if existing.as_deref() != Some(content.as_str()) {
        if !directory.exists() { fs::create_dir_all(&directory).map_err(|_| ERROR)?; }
        if !directory.is_dir() || !crate::emulators::rom_discovery::plain_path(&directory) { return Err(ERROR); }
        fs::write(&file, content).map_err(|_| ERROR)?;
    }
    let count = wanted.lines().filter(|line| line.trim_end().split_once(':').is_some_and(|(_, value)| !value.trim().is_empty())).count();
    Ok(format!("{serial}: {count} database settings applied"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLUR: &str = "Video:\n  Vulkan:\n    Asynchronous Texture Streaming: true\n  Multithreaded RSX: true\n  Read Color Buffers: false\nCore:\n  SPU XFloat Accuracy: Accurate\n  Libraries Control:\n    - libvdec.sprx: lle\nSystem:\n  Language: English (US)\n  License Area: SCEA";

    #[test]
    fn a_games_own_choices_go_under_their_sections() {
        let choice = |section: &str, key: &str, value: &str| (section.to_owned(), key.to_owned(), value.to_owned());
        assert_eq!(with_choices("Video:\n  Multithreaded RSX: true\nCore:\n  SPU XFloat Accuracy: Accurate",
            &[choice("Video", "Resolution Scale", "150"), choice("Video/Vulkan", "Asynchronous Texture Streaming", "true")]),
            "Video:\n  Resolution Scale: 150\n  Multithreaded RSX: true\n  Vulkan:\n    Asynchronous Texture Streaming: true\nCore:\n  SPU XFloat Accuracy: Accurate");
        assert_eq!(with_choices("", &[choice("Audio", "Master Volume", "80")]), "Audio:\n  Master Volume: 80");
    }

    #[test]
    fn language_license_and_player_choices_are_left_out() {
        let kept = filtered(BLUR, |section, key| section == "Video/Vulkan" && key == "Asynchronous Texture Streaming");
        assert_eq!(kept, "Video:\n  Multithreaded RSX: true\n  Read Color Buffers: false\nCore:\n  SPU XFloat Accuracy: Accurate\n  Libraries Control:\n    - libvdec.sprx: lle");
        assert_eq!(filtered("System:\n  Language: Italian\n", |_, _| false), "");
    }

    #[test]
    fn writes_refreshes_and_keeps_the_players_own_file() {
        let root = std::env::temp_dir().join(format!("aster-rpcs3-db-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let game = root.join("game/PS3_GAME");
        fs::create_dir_all(game.join("USRDIR")).unwrap();
        fs::create_dir_all(root.join("GuiConfigs")).unwrap();
        fs::create_dir_all(root.join("portable/config")).unwrap();
        // Minimal PARAM.SFO with TITLE_ID.
        let mut sfo = b"\0PSF\x01\x01\0\0".to_vec();
        let (keys, values) = (20 + 16u32, 20 + 16 + 12u32);
        sfo.extend(keys.to_le_bytes()); sfo.extend(values.to_le_bytes()); sfo.extend(1u32.to_le_bytes());
        sfo.extend(0u16.to_le_bytes()); sfo.extend(0x0204u16.to_le_bytes());
        sfo.extend(10u32.to_le_bytes()); sfo.extend(16u32.to_le_bytes()); sfo.extend(0u32.to_le_bytes());
        sfo.extend(b"TITLE_ID\0\0\0\0"); sfo.extend(b"BLES00759\0\0\0\0\0\0\0");
        fs::write(game.join("PARAM.SFO"), &sfo).unwrap();
        let rom = game.join("USRDIR/EBOOT.BIN");
        fs::write(&rom, b"x").unwrap();
        assert_eq!(serial(&rom).as_deref(), Some("BLES00759"));
        let database = serde_json::json!({ "games": { "BLES00759": { "config": BLUR } } });
        fs::write(root.join("GuiConfigs/config_database.dat"), database.to_string()).unwrap();
        let file = root.join("portable/config/custom_configs/config_BLES00759.yml");
        apply(&root, &rom, |_, _| false).unwrap();
        let written = fs::read_to_string(&file).unwrap();
        assert!(written.starts_with(MARK) && written.contains("SPU XFloat Accuracy: Accurate") && !written.contains("Language"));
        fs::write(&file, "Video:\n  Multithreaded RSX: false\n").unwrap();
        apply(&root, &rom, |_, _| false).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "Video:\n  Multithreaded RSX: false\n");
        let _ = fs::remove_dir_all(&root);
    }
}
