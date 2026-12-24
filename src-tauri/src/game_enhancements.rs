//! Game improvements backed by the emulator's own game configuration.
//! Match local settings and catalog entries by game identity. Raw codes stay in Rust.

use super::{
    emulator_ini, managed_binary_running, ppsspp, read_improvement_subject, Emulator, Subject, Target,
};
use crate::emulator_bios::{read_firmware_config, store_firmware_config};
use serde::Serialize;
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::AppHandle;
use super::{eden_improvement_target, rpc_patch_target, xenia_patch_target};
use crate::emulators::eden_game_improvements;

#[path = "duckstation_game_improvements.rs"]
mod duckstation_game;

#[path = "pinned_patch_catalog.rs"]
mod pinned;
#[path = "sony_patch_catalog.rs"]
mod sony_catalog;
#[path = "vita3k_game_improvements.rs"]
mod vita_game;
#[path = "ppsspp_game_improvements.rs"]
mod ppsspp_game;
#[path = "azahar_game_improvements.rs"]
mod azahar_game;
#[path = "nintendo_codes.rs"]
mod nintendo_codes;
#[path = "retro_cheats.rs"]
pub(crate) mod retro_cheats;
#[path = "cemu_graphics.rs"]
pub(super) mod cemu_graphics;

#[path = "flycast_game_improvements.rs"]
pub(crate) mod flycast_game;
#[path = "xbased_game_improvements.rs"]
pub(crate) mod xbased_game;

const READ: &str = "The game's improvements could not be read";
const WRITE: &str = "The game's improvements could not be saved";
const UNAVAILABLE: &str = "This improvement is unavailable for this version of the game";
const RUNNING: &str = "Close the emulator before changing this improvement";
const BAD_GECKO: &str = "Enter a name and a valid Gecko code";
const MAX_TEXT: u64 = 1_048_576;
const MAX_MANUAL_GECKO: usize = 8_192;
static EDIT: Mutex<()> = Mutex::new(());

// File from Dolphin 2609b, the version pinned in emulator_portable.rs. The raw digest matches
// what Dolphin verifies for this compact JSON. An updated or modified package may have another
// allowlist, in which case we report unknown compatibility and leave enforcement to the emulator.
const APPROVED_INIS_SHA1: &str = "12d8507e4ee3525f0fcd90049ed1b31c88eb7243";
const GECKO: &str = "Gecko";
const ENABLED: &str = "Gecko_Enabled";
const DISABLED: &str = "Gecko_Disabled";

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
enum Compatibility {
    Compatible,
    Incompatible,
    Unknown,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Improvement {
    id: String,
    name: String,
    enabled: bool,
    retro_achievements: Compatibility,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Improvements {
    gecko: Vec<Improvement>,
    add_gecko: bool,
    patches: Vec<Improvement>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    patch_preview: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    eden_status: Option<eden_game_improvements::EdenImprovementStatus>,
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    if !ppsspp::safe_path(path) {
        return Err(READ.into());
    }
    read_firmware_config(path, READ).map_err(str::to_owned)
}

fn section_header(line: &str) -> Option<&str> {
    line.trim_start_matches('\u{feff}')
        .trim()
        .strip_prefix('[')?
        .split_once(']')
        .map(|(name, _)| name.trim())
}

fn section_ranges(source: &str, wanted: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut start = None;
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        if let Some(header) = section_header(line) {
            if let Some(from) = start.take() {
                found.push(from..offset);
            }
            if header.eq_ignore_ascii_case(wanted) {
                start = Some(offset + line.len());
            }
        }
        offset += line.len();
    }
    if let Some(from) = start {
        found.push(from..offset);
    }
    found
}

fn section_lines<'a>(source: &'a str, wanted: &str) -> impl Iterator<Item = &'a str> {
    section_ranges(source, wanted)
        .into_iter()
        .flat_map(move |range| source[range].lines().map(str::trim))
}

fn newline(source: &str) -> &'static str {
    if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// Only change the requested records in the section. The remaining records and other sections
/// retain their exact bytes, including BOM, comments and settings written by the emulator.
fn set_section_lines(
    source: &mut String,
    section: &str,
    remove: impl Fn(&str) -> bool,
    add: &[String],
) {
    let eol = newline(source);
    let ranges = section_ranges(source, section);
    if ranges.is_empty() {
        if add.is_empty() {
            return;
        }
        if !source.is_empty() && !source.ends_with('\n') {
            source.push_str(eol);
        }
        source.push_str(&format!("[{section}]{eol}"));
        for line in add {
            source.push_str(&format!("{line}{eol}"));
        }
        return;
    }
    for (index, range) in ranges.into_iter().enumerate().rev() {
        let mut next = String::new();
        if index == 0 {
            for line in add {
                next.push_str(&format!("{line}{eol}"));
            }
        }
        for line in source[range.clone()].split_inclusive('\n') {
            if !remove(line.trim()) {
                next.push_str(line);
            }
        }
        source.replace_range(range, &next);
    }
}

fn patch_name(line: &str) -> Option<&str> {
    let line = line.strip_prefix("+$").or_else(|| line.strip_prefix('$'))?;
    let name = line.split('[').next()?.trim();
    (!name.is_empty() && name.len() <= 240 && !name.chars().any(char::is_control)).then_some(name)
}

fn gecko_pair(line: &str) -> Option<(u32, u32)> {
    let mut words = line.split_ascii_whitespace();
    fn word(value: &str) -> Option<u32> {
        (value.len() == 8 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(value, 16).ok())
            .flatten()
    }
    let pair = (word(words.next()?)?, word(words.next()?)?);
    words.next().is_none().then_some(pair)
}

#[derive(Default)]
struct GeckoCode {
    name: String,
    pairs: Vec<(u32, u32)>,
    valid: bool,
    enabled: bool,
}

impl GeckoCode {
    fn fingerprint(&self) -> String {
        let mut hash = Sha1::new();
        hash.update((self.pairs.len() as u64).to_le_bytes());
        for &(address, value) in &self.pairs {
            hash.update(address.to_le_bytes());
            hash.update(value.to_le_bytes());
        }
        format!("{:x}", hash.finalize())
    }

    fn key(&self) -> String {
        format!(
            "gecko:{:x}",
            Sha1::digest(format!("{}\0{}", self.name, self.fingerprint()).as_bytes())
        )
    }
}

fn gecko_codes(files: &[String]) -> Vec<GeckoCode> {
    let mut result = Vec::new();
    for file in files {
        let mut current: Option<GeckoCode> = None;
        for line in section_lines(file, GECKO) {
            if let Some(name) = patch_name(line) {
                if let Some(previous) = current.take() {
                    result.push(previous);
                }
                current = Some(GeckoCode {
                    name: name.into(),
                    valid: true,
                    enabled: line.starts_with('+'),
                    ..Default::default()
                });
            } else if let Some(code) = current.as_mut() {
                if line.is_empty() || line.starts_with(['#', '*']) {
                    continue;
                }
                if let Some(pair) = gecko_pair(line) {
                    code.pairs.push(pair);
                } else {
                    code.valid = false;
                }
            }
        }
        if let Some(last) = current {
            result.push(last);
        }
    }
    result
}

fn apply_gecko_states(codes: &mut [GeckoCode], files: &[String]) {
    // Dolphin reads the combined enabled list first and the disabled list second within a layer.
    for (section, enabled) in [(ENABLED, true), (DISABLED, false)] {
        for name in files
            .iter()
            .flat_map(|file| section_lines(file, section))
            .filter_map(|line| line.strip_prefix('$'))
        {
            for code in codes.iter_mut().filter(|code| code.name == name) {
                code.enabled = enabled;
            }
        }
    }
}

fn any_action_replay_enabled(files: &[String]) -> bool {
    let disabled = files
        .iter()
        .flat_map(|file| section_lines(file, "ActionReplay_Disabled"))
        .collect::<std::collections::BTreeSet<_>>();
    files
        .iter()
        .flat_map(|file| section_lines(file, "ActionReplay_Enabled"))
        .any(|line| line.starts_with('$') && !disabled.contains(line))
}

struct Dolphin {
    id: String,
    revision: u8,
    system: PathBuf,
    user: PathBuf,
}

impl Dolphin {
    fn target(target: &Target) -> Result<Self, String> {
        let (id, revision) =
            crate::rom_signatures::verified_dolphin_disc(&target.rom).ok_or(UNAVAILABLE)?;
        let system = target.binary.parent().ok_or(UNAVAILABLE)?.join("Sys");
        let user = target.root.join("GameSettings");
        if !ppsspp::safe_path(&system) || !ppsspp::safe_path(&user) || !system.is_dir() {
            return Err(UNAVAILABLE.into());
        }
        Ok(Self {
            id,
            revision,
            system,
            user,
        })
    }

    fn config_ids(&self) -> [String; 4] {
        [
            self.id[..1].into(),
            self.id[..3].into(),
            self.id.clone(),
            format!("{}r{}", self.id, self.revision),
        ]
    }

    fn path(&self) -> PathBuf {
        self.user.join(format!("{}r{}.ini", self.id, self.revision))
    }

    fn loaded(
        &self,
        replace_last_user: Option<&str>,
    ) -> Result<(Vec<GeckoCode>, Vec<String>), String> {
        let mut system = Vec::new();
        let mut user = Vec::new();
        for (i, id) in self.config_ids().iter().enumerate() {
            system.push(
                read_optional(&self.system.join("GameSettings").join(format!("{id}.ini")))?
                    .unwrap_or_default(),
            );
            let text = if let Some(text) = replace_last_user.filter(|_| i == 3) {
                text.to_owned()
            } else {
                read_optional(&self.user.join(format!("{id}.ini")))?.unwrap_or_default()
            };
            user.push(text);
        }
        let mut codes = gecko_codes(&system);
        apply_gecko_states(&mut codes, &system);
        codes.extend(gecko_codes(&user));
        apply_gecko_states(&mut codes, &user);
        Ok((codes, user))
    }

    fn catalogue(&self, local: &[GeckoCode]) -> Vec<GeckoCode> {
        nintendo_codes::cached(nintendo_codes::dolphin_url(&self.id))
            .map(|body| nintendo_codes::wiird(&self.id, &body, local))
            .unwrap_or_default()
    }

    fn master_enabled(&self, user: &[String]) -> bool {
        user.iter()
            .rev()
            .find_map(|file| emulator_ini::value(file, "Core", "EnableCheats"))
            .map(|value| value.eq_ignore_ascii_case("true") || value == "1")
            .unwrap_or_else(|| {
                self.user
                    .parent()
                    .and_then(|root| {
                        read_optional(&root.join("Config/Dolphin.ini"))
                            .ok()
                            .flatten()
                    })
                    .is_some_and(|file| {
                        emulator_ini::value(&file, "Core", "EnableCheats")
                            .is_some_and(|value| value.eq_ignore_ascii_case("true") || value == "1")
                    })
            })
    }

    fn approval(&self) -> Option<HashMap<String, HashMap<String, String>>> {
        let list = read_optional(&self.system.join("ApprovedInis.json"))
            .ok()
            .flatten()?;
        (format!("{:x}", Sha1::digest(list.as_bytes())) == APPROVED_INIS_SHA1)
            .then(|| serde_json::from_str(&list).ok())
            .flatten()
    }

    fn rows(&self) -> Result<Vec<Improvement>, String> {
        let (codes, user) = self.loaded(None)?;
        let remote = self.catalogue(&codes);
        let master_enabled = self.master_enabled(&user);
        let matches = name_counts(&codes);
        let approved = self.approval();
        let config_ids = self.config_ids();
        Ok(codes
            .iter()
            .filter(|code| usable(code) && matches.get(&code.name) == Some(&1))
            .chain(remote.iter())
            .map(|code| {
                let hash = code.fingerprint();
                let compatibility = match &approved {
                    None => Compatibility::Unknown,
                    Some(approved)
                        if config_ids.iter().any(|id| {
                            approved
                                .get(id)
                                .and_then(|file| file.get(&code.name))
                                .is_some_and(|digest| digest.eq_ignore_ascii_case(&hash))
                        }) =>
                    {
                        Compatibility::Compatible
                    }
                    Some(_) => Compatibility::Incompatible,
                };
                Improvement {
                    id: code.key(),
                    name: code.name.clone(),
                    enabled: master_enabled && code.enabled,
                    retro_achievements: compatibility,
                }
            })
            .collect())
    }

    fn toggle(&self, key: &str, enabled: bool) -> Result<(), String> {
        let path = self.path();
        let original = read_optional(&path)?;
        let mut next = original.clone().unwrap_or_default();
        let (mut codes, user) = self.loaded(Some(&next))?;
        if enabled && !codes.iter().any(|code| code.key() == key) {
            let code = self.catalogue(&codes).into_iter().find(|code| code.key() == key).ok_or(UNAVAILABLE)?;
            let mut block = vec![format!("${}", code.name)];
            block.extend(code.pairs.iter().map(|(a, b)| format!("{a:08X} {b:08X}")));
            set_section_lines(&mut next, GECKO, |_| false, &block);
            codes.push(code);
        }
        let matches = name_counts(&codes);
        let code = codes
            .iter()
            .find(|code| usable(code) && code.key() == key && matches.get(&code.name) == Some(&1))
            .ok_or(UNAVAILABLE)?;
        let master_was_enabled = self.master_enabled(&user);
        let has_action_replay = self
            .config_ids()
            .iter()
            .map(|id| read_optional(&self.system.join("GameSettings").join(format!("{id}.ini"))))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        let has_action_replay =
            any_action_replay_enabled(&has_action_replay) || any_action_replay_enabled(&user);
        // Turning on the native master switch must not enable an unrelated Action Replay code.
        if enabled && !master_was_enabled && has_action_replay {
            return Err(UNAVAILABLE.into());
        }
        // When the master switch was off, other default-on entries must stay off on the first opt-in.
        // Leave manually enabled codes alone while the native master switch is already on.
        let suppress = if enabled && !master_was_enabled {
            codes
                .iter()
                .filter(|other| other.enabled && other.name != code.name)
                .map(|other| format!("${}", other.name))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let row = format!("${}", code.name);
        set_section_lines(
            &mut next,
            ENABLED,
            |line| line == row || suppress.iter().any(|name| name == line),
            if enabled {
                std::slice::from_ref(&row)
            } else {
                &[]
            },
        );
        let mut disabled = suppress;
        if !enabled {
            disabled.push(row.clone());
        }
        set_section_lines(
            &mut next,
            DISABLED,
            |line| line == row || disabled.iter().any(|name| name == line),
            &disabled,
        );
        let (next_codes, _) = self.loaded(Some(&next))?;
        if !next_codes
            .iter()
            .any(|next| next.name == code.name && next.enabled == enabled)
        {
            return Err(UNAVAILABLE.into());
        }
        let any_gecko = next_codes.iter().any(|code| code.enabled);
        if enabled || (!has_action_replay && master_was_enabled) {
            emulator_ini::set_or_add_windows(
                &mut next,
                "Core",
                "EnableCheats",
                if any_gecko { "True" } else { "False" },
            )
            .ok_or(WRITE)?;
        }
        write_game_config(&path, original.as_deref(), &next)
    }

    fn add(&self, name: &str, text: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty()
            || name.len() > 120
            || name.starts_with('$')
            || name
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '[' | ']' | '='))
        {
            return Err(BAD_GECKO.into());
        }
        let pairs = manual_pairs(text)?;
        let path = self.path();
        let original = read_optional(&path)?;
        let mut next = original.clone().unwrap_or_default();
        if self
            .loaded(Some(&next))?
            .0
            .iter()
            .any(|row| row.name == name)
        {
            return Err(BAD_GECKO.into());
        }
        let mut block = vec![format!("${name}")];
        block.extend(pairs.into_iter().map(|(a, b)| format!("{a:08X} {b:08X}")));
        set_section_lines(&mut next, GECKO, |_| false, &block);
        // Import by itself must leave the new code disabled even if the global switch is already on.
        let disabled = format!("${name}");
        set_section_lines(&mut next, ENABLED, |line| line == disabled, &[]);
        set_section_lines(
            &mut next,
            DISABLED,
            |line| line == disabled,
            std::slice::from_ref(&disabled),
        );
        write_game_config(&path, original.as_deref(), &next)
    }
}

fn usable(code: &GeckoCode) -> bool {
    code.valid && !code.pairs.is_empty()
}

fn name_counts(codes: &[GeckoCode]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for code in codes {
        *counts.entry(code.name.clone()).or_default() += 1;
    }
    counts
}

fn manual_pairs(text: &str) -> Result<Vec<(u32, u32)>, String> {
    if text.len() > MAX_MANUAL_GECKO {
        return Err(BAD_GECKO.into());
    }
    let pairs = text
        .split(['\n', ','])
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| gecko_pair(line).ok_or(BAD_GECKO.to_owned()))
        .collect::<Result<Vec<_>, _>>()?;
    if pairs.is_empty() {
        return Err(BAD_GECKO.into());
    }
    Ok(pairs)
}

pub(crate) fn write_game_config(path: &Path, original: Option<&str>, next: &str) -> Result<(), String> {
    if !ppsspp::safe_path(path) || next.len() > MAX_TEXT as usize {
        return Err(WRITE.into());
    }
    let parent = path.parent().ok_or(WRITE)?;
    fs::create_dir_all(parent).map_err(|_| WRITE)?;
    let mut backup_name = path.file_name().ok_or(WRITE)?.to_os_string();
    backup_name.push(".aster-original");
    if !ppsspp::safe_path(&parent.join(backup_name))
        || read_firmware_config(path, WRITE)?.as_deref() != original
    {
        return Err(WRITE.into());
    }
    store_firmware_config(path, original, next, WRITE)
        .map(|_| ())
        .map_err(str::to_owned)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PnachKind {
    Bundled,
    Patch,
    Cheat,
}

struct Pnach {
    import: Option<sony_catalog::Import>,
    name: String,
    kind: PnachKind,
}

const WS_PNACH: &str = "Widescreen 16:9";

fn pnach_names(text: &str) -> Vec<String> {
    let mut groups = BTreeMap::<String, bool>::new();
    let mut current = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = section_header(line) {
            current = (!name.is_empty()
                && name.len() <= 240
                && !name
                    .chars()
                    .any(|ch| ch.is_control() || matches!(ch, '=' | '[' | ']')))
            .then(|| name.to_owned());
        } else if line
            .split_once('=')
            .is_some_and(|(key, value)| key.trim() == "patch" && !value.trim().is_empty())
        {
            if let Some(name) = &current {
                groups.insert(name.clone(), true);
            }
        }
    }
    groups.into_keys().collect()
}

fn has_unnamed_pnach(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .take_while(|line| section_header(line).is_none())
        .any(|line| {
            line.split_once('=')
                .is_some_and(|(key, value)| key.trim() == "patch" && !value.trim().is_empty())
        })
}

fn pnach_list(text: &str, section: &str, key: &str, name: &str) -> bool {
    section_lines(text, section).any(|line| {
        line.split_once('=').is_some_and(|(found, value)| {
            found.trim().eq_ignore_ascii_case(key) && value.trim() == name
        })
    })
}

fn change_pnach_list(text: &mut String, section: &str, key: &str, name: &str, include: bool) {
    let row = format!("{key} = {name}");
    set_section_lines(
        text,
        section,
        |line| {
            line.split_once('=').is_some_and(|(found, value)| {
                found.trim().eq_ignore_ascii_case(key) && value.trim() == name
            })
        },
        if include {
            std::slice::from_ref(&row)
        } else {
            &[]
        },
    );
}

fn selected_names<'a>(text: &'a str, section: &str, key: &str) -> Vec<&'a str> {
    section_lines(text, section).filter_map(|line| {
        let (found, name) = line.split_once('=')?;
        let name = name.trim();
        (found.trim().eq_ignore_ascii_case(key) && !name.is_empty()).then_some(name)
    }).collect()
}

/// A native master switch can be off while its list still contains previous selections.
/// Park those selections while Aster enables one choice and restore them with the switch off.
fn select_cheat(text: &mut String, group: &str, name: &str, enabled: bool, master_was_on: bool) -> bool {
    const PARKED: &str = "AsterSuspendedCheats";
    if enabled && !master_was_on {
        let parked = selected_names(text, PARKED, group).into_iter()
            .chain(selected_names(text, group, "Enable"))
            .filter(|&value| value != name)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter().map(|value| format!("{group} = {value}")).collect::<Vec<_>>();
        set_section_lines(text, PARKED, |line| line.split_once('=')
            .is_some_and(|(key, _)| key.trim() == group), &parked);
        set_section_lines(text, group, |line| line.split_once('=')
            .is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case("Enable")), &[format!("Enable = {name}")]);
        return true;
    }
    change_pnach_list(text, group, "Enable", name, enabled);
    change_pnach_list(text, PARKED, group, name, false);
    let master = enabled || (master_was_on && !selected_names(text, group, "Enable").is_empty());
    if !master {
        let active = selected_names(text, group, "Enable");
        let restore = selected_names(text, PARKED, group).into_iter().filter(|value| !active.contains(value))
            .map(|value| format!("Enable = {value}")).collect::<Vec<_>>();
        if !restore.is_empty() {
            set_section_lines(text, group, |_| false, &restore);
            set_section_lines(text, PARKED, |line| line.split_once('=')
                .is_some_and(|(key, _)| key.trim() == group), &[]);
        }
    }
    master
}

struct Pcsx2 {
    serial: String,
    crc: u32,
    root: PathBuf,
    config: String,
}

impl Pcsx2 {
    fn target(target: &Target) -> Result<Self, String> {
        let root = super::pcsx2_video::managed(&target.binary).ok_or(UNAVAILABLE)?;
        let config = read_optional(&root.join("inis/PCSX2.ini"))?.unwrap_or_default();
        let (serial, crc) =
            crate::rom_signatures::verified_pcsx2_identity(&target.rom).ok_or(UNAVAILABLE)?;
        Ok(Self {
            serial,
            crc,
            root,
            config,
        })
    }

    fn folder(&self, key: &str, default: &str) -> Result<PathBuf, String> {
        let path = emulator_ini::value(&self.config, "Folders", key)
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(default));
        let full = self.root.join(path);
        if !ppsspp::safe_path(&full) {
            return Err(UNAVAILABLE.into());
        }
        Ok(full)
    }

    fn stem(&self) -> String {
        format!("{}_{:08X}", self.serial, self.crc)
    }

    fn path(&self) -> Result<PathBuf, String> {
        let folder = self.folder("GameSettings", "gamesettings")?;
        let path = folder.join(format!("{}.ini", self.stem()));
        let older = folder.join(format!("{:08X}.ini", self.crc));
        if !ppsspp::safe_path(&path) || !ppsspp::safe_path(&older) {
            return Err(UNAVAILABLE.into());
        }
        Ok(if !path.exists() && older.is_file() {
            older
        } else {
            path
        })
    }

    fn local(&self, directory: &Path) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(directory) else {
            return Vec::new();
        };
        let matching = [
            self.stem().to_ascii_lowercase(),
            format!("{:08x}", self.crc),
        ];
        let mut files = entries
            .take(4096)
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                let name = path.file_name()?.to_str()?.to_ascii_lowercase();
                if !name.ends_with(".pnach") || !matching.iter().any(|key| name.starts_with(key)) {
                    return None;
                }
                if !entry.file_type().ok()?.is_file() || !ppsspp::safe_path(&path) {
                    return None;
                }
                Some(path)
            })
            .collect::<Vec<_>>();
        files.sort();
        files
    }

    fn bundled(&self) -> Option<String> {
        let archive = self.root.join("resources/patches.zip");
        if !ppsspp::safe_path(&archive) {
            return None;
        }
        let mut zip = zip::ZipArchive::new(fs::File::open(archive).ok()?).ok()?;
        let candidates = [
            format!("{}.pnach", self.stem()),
            format!("{:08X}.pnach", self.crc),
        ];
        for name in candidates {
            let Ok(file) = zip.by_name(&name) else {
                continue;
            };
            if file.size() > MAX_TEXT {
                return None;
            }
            let mut text = String::new();
            file.take(MAX_TEXT + 1).read_to_string(&mut text).ok()?;
            return (text.len() <= MAX_TEXT as usize).then_some(text);
        }
        None
    }

    fn entries(&self) -> Vec<Pnach> {
        let mut rows = Vec::new();
        let mut patches = BTreeMap::<String, PnachKind>::new();
        let mut cheats = BTreeMap::<String, PnachKind>::new();
        let mut unnamed_patch = false;
        for (kind, key, folder) in [
            (PnachKind::Patch, "Patches", "patches"),
            (PnachKind::Cheat, "Cheats", "cheats"),
        ] {
            let Ok(path) = self.folder(key, folder) else {
                continue;
            };
            for file in self.local(&path) {
                let Ok(Some(text)) = read_optional(&file) else {
                    continue;
                };
                unnamed_patch |= kind == PnachKind::Patch && has_unnamed_pnach(&text);
                let names = pnach_names(&text);
                let items = if kind == PnachKind::Cheat {
                    &mut cheats
                } else {
                    &mut patches
                };
                for name in names {
                    items.entry(name).or_insert(kind);
                }
            }
        }
        if let Some(text) = (!unnamed_patch).then(|| self.bundled()).flatten() {
            for name in pnach_names(&text) {
                patches.entry(name).or_insert(PnachKind::Bundled);
            }
        }
        if !unnamed_patch {
            if let Ok(folder) = self.folder("Patches", "patches") {
                if folder.starts_with(&self.root) {
                    for (name, text) in sony_catalog::sections(&self.stem(), false) {
                        if patches.contains_key(&name) || cheats.contains_key(&name)
                            || pnach_names(&text) != [name.as_str()] || has_unnamed_pnach(&text) {
                            continue;
                        }
                        rows.push(Pnach {
                            name, kind: PnachKind::Patch,
                            import: Some(sony_catalog::Import { folder: folder.clone(), stem: self.stem(), text }),
                        });
                    }
                }
            }
        }
        for (name, kind) in patches.into_iter().chain(cheats) {
            rows.push(Pnach { name, kind, import: None });
        }
        rows
    }

    fn effective_flag(&self, game: &str, name: &str, default: bool) -> bool {
        emulator_ini::value(game, "EmuCore", name)
            .or_else(|| emulator_ini::value(&self.config, "EmuCore", name))
            .map_or(default, |value| {
                value.eq_ignore_ascii_case("true") || value == "1"
            })
    }

    fn rows(&self) -> Result<Vec<Improvement>, String> {
        let config = read_optional(&self.path()?)?.unwrap_or_default();
        let rows = self
            .entries()
            .into_iter()
            .filter(|patch| patch.import.is_none() || !pnach_list(&config, "Patches", "Enable", &patch.name))
            .map(|patch| {
                let section = pnach_section(patch.kind);
                let enabled = pnach_list(&config, section, "Enable", &patch.name);
                let disabled = pnach_list(&config, section, "Disable", &patch.name);
                let on = if patch.kind == PnachKind::Cheat {
                    enabled && self.effective_flag(&config, "EnableCheats", false)
                } else {
                    let auto = (patch.name == WS_PNACH
                        && self.effective_flag(&config, "EnableWideScreenPatches", false))
                        || (patch.name == "No-Interlacing"
                            && self.effective_flag(&config, "EnableNoInterlacingPatches", false));
                    (enabled || auto) && !disabled
                };
                Improvement {
                    id: pnach_key(&patch),
                    name: patch.name,
                    enabled: on,
                    retro_achievements: if patch.kind == PnachKind::Bundled {
                        Compatibility::Unknown
                    } else {
                        Compatibility::Incompatible
                    },
                }
            })
            .collect();
        Ok(rows)
    }

    fn toggle(&self, key: &str, enabled: bool) -> Result<(), String> {
        let entry = self
            .entries()
            .into_iter()
            .find(|row| pnach_key(row) == key)
            .ok_or(UNAVAILABLE)?;
        let path = self.path()?;
        let original = read_optional(&path)?;
        let mut next = original.clone().unwrap_or_default();
        let section = pnach_section(entry.kind);
        if let Some(import) = &entry.import {
            if !enabled || pnach_list(&next, section, "Enable", &entry.name) { return Err(UNAVAILABLE.into()); }
            import.publish(&self.root, "pnach")?;
        }
        if entry.kind == PnachKind::Cheat {
            let master = self.effective_flag(&next, "EnableCheats", false);
            let any_enabled = select_cheat(&mut next, section, &entry.name, enabled, master);
            emulator_ini::set_or_add_windows(
                &mut next,
                "EmuCore",
                "EnableCheats",
                if any_enabled { "true" } else { "false" },
            )
            .ok_or(WRITE)?;
        } else {
            change_pnach_list(&mut next, section, "Enable", &entry.name, enabled);
            change_pnach_list(&mut next, section, "Disable", &entry.name, !enabled);
        }
        write_game_config(&path, original.as_deref(), &next)
    }
}

fn pnach_section(kind: PnachKind) -> &'static str {
    if kind == PnachKind::Cheat {
        "Cheats"
    } else {
        "Patches"
    }
}

fn pnach_key(row: &Pnach) -> String {
    format!(
        "pnach:{:x}",
        Sha1::digest(format!("{}\0{}", pnach_section(row.kind), row.name).as_bytes())
    )
}

/// Whether this game has a cheat or a patch on that RetroAchievements’ hardcore mode forbids (PCSX2, Flycast).
pub(crate) fn launch_blocks_hardcore(preset: &str, binary: &Path, rom: &Path) -> bool {
    let forbidden = |rows: Vec<Improvement>| rows.iter().any(|row| row.enabled && matches!(row.retro_achievements, Compatibility::Incompatible));
    match preset {
        "pcsx2" => (|| {
            let root = super::pcsx2_video::managed(binary)?;
            let config = read_optional(&root.join("inis/PCSX2.ini")).ok()??;
            let (serial, crc) = crate::rom_signatures::verified_pcsx2_identity(rom)?;
            Pcsx2 { serial, crc, root, config }.rows().ok()
        })().is_some_and(forbidden),
        // Andrea, 14 Dec: «Lascialo attivo ma solo con Flycast». Flycast's widescreen patch is a visual one and
        // no longer switches hardcore off; its cheats still do.
        "flycast" => flycast_game::launch_rows(binary, rom)
            .is_some_and(|rows| forbidden(rows.into_iter().filter(|row| row.id != "flycast:widescreen").collect())),
        _ => false,
    }
}

#[tauri::command]
pub(crate) async fn emulation_game_enhancements(
    app: AppHandle,
    id: String,
) -> Result<Improvements, String> {
    if let Some(target) = retro_cheats::target(&app, &id) {
        let patches = retro_cheats::rows(target).await?;
        return Ok(Improvements { patches, ..Default::default() });
    }
    if let Some(game) = super::cemu_improvement_target(&app, &id) {
        return tauri::async_runtime::spawn_blocking(move ||
            game.rows().map(|patches| Improvements { patches, ..Default::default() })
        ).await.map_err(|_| READ.to_owned())?;
    }
    if let Some(target) = flycast_game::target(&app, &id) {
        return tauri::async_runtime::spawn_blocking(move ||
            target.rows().map(|patches| Improvements { patches, ..Default::default() })
        ).await.map_err(|_| READ.to_owned())?;
    }
    if let Some(target) = xbased_game::target(&app, &id) {
        return tauri::async_runtime::spawn_blocking(move ||
            target.rows().map(|patches| Improvements { patches, ..Default::default() })
        ).await.map_err(|_| READ.to_owned())?;
    }
    if let Some((binary, rom)) = eden_improvement_target(&app, &id) {
        return Ok(match eden_game_improvements::rows(&binary, &rom).await {
            Ok(rows) => Improvements {
                patches: rows.into_iter()
                    .map(|(id, name, enabled)| Improvement { id, name, enabled, retro_achievements: Compatibility::Unknown })
                    .collect(),
                ..Default::default()
            },
            Err(status) => Improvements { eden_status: Some(status), ..Default::default() },
        });
    }
    if let Some(target) = vita_game::target(&app, &id) {
        return Ok(Improvements { patches: target.rows(&app).await?, ..Default::default() });
    }
    if let Some(target) = xenia_patch_target(&app, &id) {
        return tauri::async_runtime::spawn_blocking(move || {
            let patches: Vec<_> = crate::emulator_portable::xenia_patches::game_improvements(&target.root, &target.binary, &target.rom)
                .map_err(str::to_owned)?.into_iter().map(|(id, name, enabled)| Improvement {
                    id, name, enabled, retro_achievements: Compatibility::Unknown,
                }).collect();
            let patch_preview = if patches.is_empty() {
                crate::emulator_portable::xenia_patches::preview(&target.root, &target.binary, &target.rom)
                    .map_err(str::to_owned)?
            } else { Vec::new() };
            Ok(Improvements { patches, patch_preview, ..Default::default() })
        }).await.map_err(|_| READ.to_owned())?;
    }
    if let Some(target) = rpc_patch_target(&app, &id) {
        crate::rpcs3_patches::prepare(&target.root, &target.rom).await;
        return tauri::async_runtime::spawn_blocking(move || {
            let patches = crate::rpcs3_patches::game_improvements(&target.root, &target.rom)
                .map_err(str::to_owned)?.into_iter().map(|(id, name, enabled)| Improvement {
                    id, name, enabled, retro_achievements: Compatibility::Unknown,
                }).collect();
            Ok(Improvements { patches, ..Default::default() })
        }).await.map_err(|_| READ.to_owned())?;
    }
    let Subject::Game(target) = read_improvement_subject(&app, &id).await? else {
        return Ok(Improvements::default());
    };
    let catalogue = match target.emulator {
        Emulator::Dolphin => Dolphin::target(&target).ok().and_then(|disc| nintendo_codes::dolphin_url(&disc.id)),
        Emulator::Azahar => nintendo_codes::azahar_url(&target.serial),
        _ => None,
    };
    nintendo_codes::refresh(catalogue).await;
    if target.emulator == Emulator::Ppsspp {
        ppsspp_game::prepare(&app, &target).await;
    } else if matches!(target.emulator, Emulator::DuckStation | Emulator::Pcsx2) {
        sony_catalog::prepare(&app).await;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let mut result = Improvements::default();
        match target.emulator {
            Emulator::Dolphin => {
                if let Ok(dolphin) = Dolphin::target(&target) {
                    result.gecko = dolphin.rows()?;
                    result.add_gecko = true;
                }
            }
            Emulator::DuckStation => result.patches = duckstation_game::rows(&target)?,
            Emulator::Pcsx2 => {
                if let Ok(pcsx2) = Pcsx2::target(&target) {
                    result.patches = pcsx2.rows()?;
                }
            }
            Emulator::Ppsspp => result.patches = ppsspp_game::rows(&target)?,
            Emulator::Azahar => result.patches = azahar_game::rows(&target)?,
        }
        Ok(result)
    })
    .await
    .map_err(|_| READ.to_owned())?
}

#[tauri::command]
pub(crate) async fn emulation_game_enhancement_toggle(
    app: AppHandle,
    id: String,
    key: String,
    enabled: bool,
) -> Result<(), String> {
    if let Some(target) = retro_cheats::target(&app, &id) {
        return retro_cheats::toggle(target, key, enabled).await;
    }
    if let Some(game) = super::cemu_improvement_target(&app, &id) {
        return game.toggle(key, enabled).await;
    }
    if let Some(target) = flycast_game::target(&app, &id) {
        return tauri::async_runtime::spawn_blocking(move || {
            let _guard = EDIT.lock().map_err(|_| WRITE.to_owned())?;
            if managed_binary_running(&target.binary).map_err(|_| UNAVAILABLE.to_owned())? { return Err(RUNNING.into()); }
            target.toggle(&key, enabled)
        }).await.map_err(|_| WRITE.to_owned())?;
    }
    if let Some(target) = xbased_game::target(&app, &id) {
        return tauri::async_runtime::spawn_blocking(move || {
            let _guard = EDIT.lock().map_err(|_| WRITE.to_owned())?;
            if managed_binary_running(&target.binary).map_err(|_| UNAVAILABLE.to_owned())? { return Err(RUNNING.into()); }
            target.toggle(&key, enabled)
        }).await.map_err(|_| WRITE.to_owned())?;
    }
    if let Some((binary, rom)) = eden_improvement_target(&app, &id) {
        return tauri::async_runtime::spawn_blocking(move || {
            let _guard = eden_game_improvements::LAUNCH.lock().map_err(|_| WRITE.to_owned())?;
            if managed_binary_running(&binary).map_err(|_| UNAVAILABLE.to_owned())? { return Err(RUNNING.into()); }
            eden_game_improvements::toggle(&binary, &rom, &key, enabled).map_err(str::to_owned)
        }).await.map_err(|_| WRITE.to_owned())?;
    }
    if let Some(target) = vita_game::target(&app, &id) {
        return tauri::async_runtime::spawn_blocking(move || {
            let _guard = EDIT.lock().map_err(|_| WRITE.to_owned())?;
            if managed_binary_running(&target.binary).map_err(|_| UNAVAILABLE.to_owned())? { return Err(RUNNING.into()); }
            target.toggle(&key, enabled)
        }).await.map_err(|_| WRITE.to_owned())?;
    }
    if let Some(target) = xenia_patch_target(&app, &id) {
        return tauri::async_runtime::spawn_blocking(move || {
            let _guard = EDIT.lock().map_err(|_| WRITE.to_owned())?;
            if managed_binary_running(&target.binary).map_err(|_| UNAVAILABLE.to_owned())? { return Err(RUNNING.into()); }
            crate::emulator_portable::xenia_patches::toggle_game_improvement(&target.root, &target.binary, &target.rom, &key, enabled)
                .map_err(str::to_owned)
        }).await.map_err(|_| WRITE.to_owned())?;
    }
    if let Some(target) = rpc_patch_target(&app, &id) {
        return tauri::async_runtime::spawn_blocking(move || {
            if managed_binary_running(&target.binary).map_err(|_| UNAVAILABLE.to_owned())? { return Err(RUNNING.into()); }
            crate::rpcs3_patches::toggle_game_improvement(&target.root, &target.rom, &key, enabled).map_err(str::to_owned)
        }).await.map_err(|_| WRITE.to_owned())?;
    }
    let Subject::Game(target) = read_improvement_subject(&app, &id).await? else {
        return Err(UNAVAILABLE.into());
    };
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = EDIT.lock().map_err(|_| WRITE.to_owned())?;
        if managed_binary_running(&target.binary).map_err(|_| UNAVAILABLE.to_owned())? {
            return Err(RUNNING.into());
        }
        match target.emulator {
            Emulator::Dolphin => Dolphin::target(&target)?.toggle(&key, enabled),
            Emulator::DuckStation => duckstation_game::toggle(&target, &key, enabled),
            Emulator::Pcsx2 => Pcsx2::target(&target)?.toggle(&key, enabled),
            Emulator::Ppsspp => ppsspp_game::toggle(&target, &key, enabled),
            Emulator::Azahar => azahar_game::toggle(&target, &key, enabled),
        }
    })
    .await
    .map_err(|_| WRITE.to_owned())?
}

#[tauri::command]
pub(crate) async fn emulation_add_gecko(
    app: AppHandle,
    id: String,
    name: String,
    code: String,
) -> Result<(), String> {
    let Subject::Game(target) = read_improvement_subject(&app, &id).await? else {
        return Err(UNAVAILABLE.into());
    };
    if target.emulator != Emulator::Dolphin {
        return Err(UNAVAILABLE.into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = EDIT.lock().map_err(|_| WRITE.to_owned())?;
        if managed_binary_running(&target.binary).map_err(|_| UNAVAILABLE.to_owned())? {
            return Err(RUNNING.into());
        }
        Dolphin::target(&target)?.add(&name, &code)
    })
    .await
    .map_err(|_| WRITE.to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_cheat_does_not_activate_parked_native_selections() {
        let mut ini = "[Cheats]\r\n; keep\r\nEnable = Older\r\n[General]\r\nOther = true\r\n".to_owned();
        assert!(select_cheat(&mut ini, "Cheats", "New", true, false));
        assert_eq!(selected_names(&ini, "Cheats", "Enable"), ["New"]);
        assert_eq!(selected_names(&ini, "AsterSuspendedCheats", "Cheats"), ["Older"]);
        assert!(!select_cheat(&mut ini, "Cheats", "New", false, true));
        assert_eq!(selected_names(&ini, "Cheats", "Enable"), ["Older"]);
        assert!(selected_names(&ini, "AsterSuspendedCheats", "Cheats").is_empty());
        assert!(ini.contains("; keep\r\n") && ini.contains("Other = true\r\n"));
        assert!(!select_cheat(&mut ini, "Cheats", "New", false, false));
        assert_eq!(selected_names(&ini, "Cheats", "Enable"), ["Older"]);
    }

    #[test]
    fn game_config_keeps_a_single_original_and_rejects_stale_edits() {
        let directory = std::env::temp_dir().join(format!("aster-enhancement-backup-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("example.ini");
        let backup = directory.join("example.ini.aster-original");
        let original = "[Other]\r\nSetting = unchanged\r\n";
        let first = format!("{original}[Enabled]\r\nPatch = True\r\n");
        fs::write(&path, original).unwrap();
        write_game_config(&path, Some(original), &first).unwrap();
        assert!(write_game_config(&path, Some(original), "stale").is_err());
        write_game_config(&path, Some(&first), original).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);
        fs::remove_file(backup).unwrap();
        fs::remove_file(path).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn lists_preserve_comments_other_entries_and_windows_line_endings() {
        let mut text = "\u{feff}[Gecko_Enabled]\r\n; keep\r\n$First\r\n$Second\r\n[Core]\r\nCPUThread = True\r\n".to_owned();
        set_section_lines(&mut text, ENABLED, |line| line == "$First", &[]);
        set_section_lines(&mut text, DISABLED, |_| false, &["$First".into()]);
        assert_eq!(text, "\u{feff}[Gecko_Enabled]\r\n; keep\r\n$Second\r\n[Core]\r\nCPUThread = True\r\n[Gecko_Disabled]\r\n$First\r\n");
    }

    #[test]
    fn manual_gecko_accepts_plain_pairs_and_refuses_config_injection() {
        assert_eq!(
            manual_pairs("00000000 00000001,\r\n00000002 00000003").unwrap(),
            [(0, 1), (2, 3)]
        );
        for source in [
            "",
            "00000000 00000001 [Core]",
            "00000000 0000000G",
            "[Gecko_Enabled]\n$Another",
        ] {
            assert!(manual_pairs(source).is_err());
        }
    }

    #[test]
    fn disabled_list_wins_and_name_collision_is_hidden() {
        let system =
            vec!["[Gecko]\n+$One [Author]\n00000000 00000001\n$Two\n00000002 00000003".into()];
        let user = vec!["[Gecko]\n$One\n00000000 00000005\n[Gecko_Enabled]\n$One\n$Two\n[Gecko_Disabled]\n$Two\n".into()];
        let mut codes = gecko_codes(&system);
        apply_gecko_states(&mut codes, &system);
        codes.extend(gecko_codes(&user));
        apply_gecko_states(&mut codes, &user);
        assert!(codes[0].enabled);
        assert!(!codes[1].enabled);
        assert_eq!(name_counts(&codes).get("One"), Some(&2));
    }

    #[test]
    fn pnach_enables_only_the_named_group_in_native_settings() {
        let catalog = "gametitle=Example\npatch=0,EE,00000000,word,00000000\n[Widescreen 16:9]\nauthor=one\npatch=0,EE,00000000,word,00000000\n[Empty]\n// no patches\n[60 FPS]\npatch=1,EE,00000000,word,00000000\n";
        assert_eq!(pnach_names(catalog), ["60 FPS", WS_PNACH]);
        let mut config = "[Patches]\nEnable = No-Interlacing\nEnable = Widescreen 16:9\n[EmuCore]\nEnablePatches = true\n".to_owned();
        change_pnach_list(&mut config, "Patches", "Enable", WS_PNACH, false);
        change_pnach_list(&mut config, "Patches", "Disable", WS_PNACH, true);
        assert!(pnach_list(&config, "Patches", "Enable", "No-Interlacing"));
        assert!(!pnach_list(&config, "Patches", "Enable", WS_PNACH));
        assert!(pnach_list(&config, "Patches", "Disable", WS_PNACH));
        assert!(config.ends_with("[EmuCore]\nEnablePatches = true\n"));
    }
}
