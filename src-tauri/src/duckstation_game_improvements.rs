//! DuckStation 0.1-12777 keeps descriptions in the native .cht files and
//! selections in the actual per-game INI, under [Patches] and [Cheats].
use super::{
    change_pnach_list, emulator_ini, pnach_list, ppsspp, read_optional, section_header,
    select_cheat, write_game_config, Compatibility, Improvement, Target, MAX_TEXT, READ,
    UNAVAILABLE, WRITE,
};
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const CHEATS: &str = "Cheats";
const PATCHES: &str = "Patches";

#[derive(Default)]
struct Code {
    import: Option<super::sony_catalog::Import>,
    name: String,
    aspect: Option<String>,
    activation: Option<bool>,
    blocked: bool,
    option: bool,
    body: bool,
}

fn catalog(text: &str) -> Vec<Code> {
    let mut codes = Vec::new();
    let mut current = Code::default();
    for line in text.lines().map(str::trim) {
        if let Some(name) = section_header(line) {
            codes.push(std::mem::take(&mut current));
            if name.len() <= 240
                && !name
                    .chars()
                    .any(|ch| ch.is_control() || matches!(ch, '=' | '[' | ']' | '\0'))
            {
                current.name = name.to_owned();
            }
        } else if let Some((key, value)) = line.split_once('=') {
            let value = value.trim();
            match key.trim() {
                "Activation" => {
                    current.activation = Some(matches!(value, "EndFrame" | "StartFrame"))
                }
                "DisallowForAchievements" => current.blocked = flag(value),
                "OverrideAspectRatio" => current.aspect = Some(value.to_owned()),
                key if key.starts_with("Option") => current.option = true,
                _ => {}
            }
        } else if !line.is_empty() && !line.starts_with(['#', ';']) {
            current.body = true;
        }
    }
    codes.push(current);
    codes
        .into_iter()
        .filter(|code| {
            !code.name.is_empty() && !code.option && code.activation != Some(false) && code.body
        })
        .collect()
}

fn flag(value: &str) -> bool {
    value.eq_ignore_ascii_case("true") || value == "1"
}

fn named_section(code: &Code, section: &str) -> String {
    format!(
        "duckstation:{:x}",
        Sha1::digest(format!("{}\0{}", section, code.name).as_bytes())
    )
}

fn first_disc<'a>(discsets: &'a str, serial: &'a str) -> &'a str {
    let mut first = None;
    let mut serials = false;
    for line in discsets.lines() {
        if line.starts_with("- ") {
            first = None;
        }
        if line == "  serials:" {
            serials = true;
            continue;
        }
        if serials {
            if let Some(value) = line.strip_prefix("    - ") {
                let value = value.trim().trim_matches('"');
                let first = first.get_or_insert(value);
                if value == serial {
                    return first;
                }
            } else if !line.trim().is_empty() {
                serials = false;
            }
        }
    }
    serial
}

fn hashed_entry(file: &str, serial: &str) -> bool {
    file.strip_prefix(serial)
        .and_then(|part| part.strip_prefix('_'))
        .and_then(|part| part.get(..16))
        .is_some_and(|part| part.bytes().all(|ch| ch.is_ascii_hexdigit()))
        && file.ends_with(".cht")
}

fn load_archive(path: &Path, serial: &str) -> Result<Option<String>, String> {
    if !ppsspp::safe_path(path) {
        return Err(READ.into());
    }
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Some(String::new()))
        }
        Err(_) => return Err(READ.into()),
    };
    if file.metadata().map_err(|_| READ)?.len() > 8 * MAX_TEXT {
        return Err(READ.into());
    }
    let mut archive = zip::ZipArchive::new(file).map_err(|_| READ)?;
    if archive.len() > 6_000 {
        return Err(READ.into());
    }
    // Do not guess which revision a hash-specific catalog file takes precedence for.
    for name in archive.file_names() {
        if hashed_entry(&name.map_err(|_| READ)?, serial) {
            return Ok(None);
        }
    }
    let item = match archive.by_name(&format!("{serial}.cht")) {
        Ok(item) => item,
        Err(zip::result::ZipError::FileNotFound) => return Ok(Some(String::new())),
        Err(_) => return Err(READ.into()),
    };
    if !item.is_file() || item.size() > MAX_TEXT {
        return Err(READ.into());
    }
    let mut text = String::new();
    item.take(MAX_TEXT + 1)
        .read_to_string(&mut text)
        .map_err(|_| READ)?;
    (text.len() as u64 <= MAX_TEXT)
        .then_some(Some(text))
        .ok_or_else(|| READ.into())
}

struct DiscConfig {
    serial: String,
    root: PathBuf,
    game: PathBuf,
    original: Option<String>,
    global: String,
}

impl DiscConfig {
    fn read(target: &Target) -> Result<Option<Self>, String> {
        let Some(serial) = crate::rom_signatures::verified_ps1_disc_id(&target.rom) else {
            return Ok(None);
        };
        let root = target.root.clone();
        let global = read_optional(&root.join("settings.ini"))?.unwrap_or_default();
        let interface_flag = |key| emulator_ini::value(&global, "Main", key);
        if interface_flag("ApplyGameSettings").is_some_and(|value| !flag(value))
            || interface_flag("DisableAllEnhancements").is_some_and(flag)
        {
            return Ok(None);
        }
        let resources = root.join("resources");
        let Some(discsets) = read_optional(&resources.join("discsets.yaml"))? else {
            return Ok(None);
        };
        let folder = config_folder(&root, &global, "GameSettings", "gamesettings");
        let first = first_disc(&discsets, &serial);
        if first != serial {
            let shared = read_optional(&folder.join(format!("{first}.ini")))?;
            let separate = shared
                .as_deref()
                .and_then(|ini| emulator_ini::value(ini, "Main", "UseSeparateConfigForDiscSet"))
                .is_some_and(flag);
            if !separate {
                return Ok(None);
            }
        }
        let game = folder.join(format!("{serial}.ini"));
        let original = read_optional(&game)?;
        Ok(Some(Self {
            serial,
            root,
            game,
            original,
            global,
        }))
    }

    fn entries(&self, section: &str) -> Result<Vec<(Code, bool)>, String> {
        let ini = self.original.as_deref().unwrap_or_default();
        let cheat = section == CHEATS;
        let folder_name = if cheat { "cheats" } else { "patches" };
        let folder = config_folder(&self.root, &self.global, section, folder_name);
        if !ppsspp::safe_path(&folder) {
            return Err(READ.into());
        }
        let local = match fs::read_dir(&folder) {
            Ok(entries) => {
                let mut local = Vec::new();
                for entry in entries.take(4096) {
                    let entry = entry.map_err(|_| READ)?;
                    let name = entry.file_name();
                    let Some(name) = name.to_str() else {
                        continue;
                    };
                    if hashed_entry(name, &self.serial) {
                        return Ok(Vec::new());
                    }
                    if name.starts_with(&self.serial) && name.ends_with(".cht") {
                        local.push(entry.path());
                    }
                }
                local
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(_) => return Err(READ.into()),
        };
        let load_db =
            !cheat || emulator_ini::value(ini, CHEATS, "LoadCheatsFromDatabase").is_none_or(flag);
        let mut codes = BTreeMap::new();
        if load_db {
            let archive = self
                .root
                .join("resources")
                .join(format!("{folder_name}.zip"));
            let Some(text) = load_archive(&archive, &self.serial)? else {
                return Ok(Vec::new());
            };
            add_codes(&mut codes, text, !cheat);
        }
        // A matching user file takes priority. A duplicated local name is ambiguous.
        let mut local_codes = BTreeMap::new();
        for path in local {
            if let Some(text) = read_optional(&path)? {
                add_codes(&mut local_codes, text, false);
            }
        }
        codes.extend(local_codes);
        if !cheat && folder.starts_with(&self.root) {
            for (name, text) in super::sony_catalog::sections(&self.serial, true) {
                if codes.contains_key(&name) || pnach_list(ini, PATCHES, "Enable", &name) {
                    continue;
                }
                let mut parsed = catalog(&text);
                if parsed.len() != 1 {
                    continue;
                }
                let mut code = parsed.remove(0);
                if code.name != name || code.aspect.is_some() {
                    continue;
                }
                code.import = Some(super::sony_catalog::Import {
                    folder: folder.clone(),
                    stem: self.serial.clone(),
                    text,
                });
                codes.insert(name, Some((code, false)));
            }
        }
        Ok(codes.into_values().flatten().collect())
    }

    fn auto_aspect<'a>(&'a self, ini: &'a str) -> Option<&'a str> {
        let wide = emulator_ini::value(ini, "GPU", "WidescreenHack")
            .or_else(|| emulator_ini::value(&self.global, "GPU", "WidescreenHack"));
        if !wide.is_some_and(flag) {
            return None;
        }
        // Native auto-enabling uses the aspect override embedded in the code.
        emulator_ini::value(ini, "Display", "AspectRatio")
            .or_else(|| emulator_ini::value(&self.global, "Display", "AspectRatio"))
            .filter(|ratio| *ratio != "4:3")
    }

    fn rows(&self) -> Result<Vec<Improvement>, String> {
        let ini = self.original.as_deref().unwrap_or_default();
        let master = emulator_ini::value(ini, CHEATS, "EnableCheats").is_some_and(flag);
        let auto_aspect = self.auto_aspect(ini);
        let mut rows = Vec::new();
        for section in [PATCHES, CHEATS] {
            for (code, trusted) in self.entries(section)? {
                let enabled =
                    pnach_list(ini, section, "Enable", &code.name) && (section != CHEATS || master);
                let enabled = enabled
                    || (section == PATCHES
                        && auto_aspect.is_some()
                        && code.aspect.as_deref() == auto_aspect);
                let retro_achievements = if section == CHEATS || code.blocked {
                    Compatibility::Incompatible
                } else if trusted {
                    Compatibility::Compatible
                } else {
                    Compatibility::Unknown
                };
                rows.push(Improvement {
                    id: named_section(&code, section),
                    name: code.name,
                    enabled,
                    retro_achievements,
                });
            }
        }
        Ok(rows)
    }

    fn toggle(&self, id: &str, enabled: bool) -> Result<(), String> {
        let mut ini = self.original.clone().unwrap_or_default();
        for section in [PATCHES, CHEATS] {
            let codes = self.entries(section)?;
            let Some((code, _)) = codes
                .iter()
                .find(|(code, _)| named_section(code, section) == id)
            else {
                continue;
            };
            if let Some(import) = &code.import {
                if !enabled {
                    return Err(UNAVAILABLE.into());
                }
                import.publish(&self.root, "cht")?;
            }
            if section == PATCHES && code.aspect.is_some() {
                // A fixed aspect patch replaces DuckStation's automatic choice for this game.
                // Only one aspect patch can safely be applied at a time.
                for (other, _) in codes
                    .iter()
                    .filter(|(other, _)| other.aspect.is_some() && other.name != code.name)
                {
                    if enabled {
                        change_pnach_list(&mut ini, PATCHES, "Enable", &other.name, false);
                    }
                }
                emulator_ini::set_or_add_windows(&mut ini, "GPU", "WidescreenHack", "false")
                    .ok_or(WRITE)?;
            }
            if section == CHEATS {
                let master = emulator_ini::value(&ini, CHEATS, "EnableCheats").is_some_and(flag);
                let on = select_cheat(&mut ini, CHEATS, &code.name, enabled, master);
                emulator_ini::set_or_add_windows(
                    &mut ini,
                    CHEATS,
                    "EnableCheats",
                    if on { "true" } else { "false" },
                )
                .ok_or(WRITE)?;
            } else {
                change_pnach_list(&mut ini, section, "Enable", &code.name, enabled);
            }
            return write_game_config(&self.game, self.original.as_deref(), &ini);
        }
        Err(UNAVAILABLE.into())
    }
}

fn add_codes(codes: &mut BTreeMap<String, Option<(Code, bool)>>, text: String, trusted: bool) {
    for code in catalog(&text) {
        codes
            .entry(code.name.clone())
            .and_modify(|item| *item = None)
            .or_insert(Some((code, trusted)));
    }
}

fn config_folder(root: &Path, config: &str, key: &str, default: &str) -> PathBuf {
    let value = emulator_ini::value(config, "Folders", key)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(default);
    root.join(value)
}

pub(super) fn rows(target: &Target) -> Result<Vec<Improvement>, String> {
    DiscConfig::read(target)?.map_or_else(|| Ok(Vec::new()), |disc| disc.rows())
}

pub(super) fn toggle(target: &Target, id: &str, enabled: bool) -> Result<(), String> {
    DiscConfig::read(target)?
        .ok_or(UNAVAILABLE)?
        .toggle(id, enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_catalog_identifies_native_aspect_and_excludes_manual_codes() {
        let ini = "[Widescreen]\nActivation = EndFrame\nOverrideAspectRatio = 16:9\n00000000 0000\n[Manual]\nActivation = Manual\n00000000 0000\n[Option]\nOptionRange = 1:15\n00000000 0000\n";
        assert_eq!(catalog(ini).len(), 1);
        assert_eq!(catalog(ini)[0].aspect.as_deref(), Some("16:9"));
    }

    #[test]
    fn revisioned_codes_are_not_guessed_and_discs_share_native_config() {
        assert!(hashed_entry(
            "SLUS-00001_0123456789ABCDEF.cht",
            "SLUS-00001"
        ));
        assert!(!hashed_entry("SLUS-00001_Widescreen.cht", "SLUS-00001"));
        let sets = "- name: One\n  serials:\n    - SLUS-00001\n    - SLUS-00002\n- name: Two\n  serials:\n    - SLUS-00003\n";
        assert_eq!(first_disc(sets, "SLUS-00002"), "SLUS-00001");
        assert_eq!(first_disc(sets, "SLUS-00003"), "SLUS-00003");
        assert_eq!(first_disc(sets, "SLUS-00004"), "SLUS-00004");
    }
}
