//! Editable, allowlisted native preferences. Aster never opens a path supplied by this command.
use std::{collections::BTreeMap, fs, ops::Range, path::{Path, PathBuf}, sync::{Mutex, OnceLock}};
use serde::{Deserialize, Serialize};
use toml_edit::{DocumentMut, Item, TableLike, Value};
use super::{emulator_ini, rom_discovery, saved_profiles, Profile};
use crate::{emulator_bios::{read_firmware_config, store_firmware_config, write_emulator_config}, store::{AppState, Settings}};

const READ_ERROR: &str = "Could not read the emulator settings";
const WRITE_ERROR: &str = "Could not save the emulator settings";
const UNAVAILABLE: &str = "The emulator configuration could not be located";
static CONFIGURATION: Mutex<()> = Mutex::new(());

#[path = "emulator_game_settings.rs"]
pub(super) mod game_settings;

pub(super) fn lock_launch() -> Result<std::sync::MutexGuard<'static, ()>, &'static str> {
    CONFIGURATION.lock().map_err(|_| READ_ERROR)
}

#[derive(Default)]
pub(crate) struct Overrides(BTreeMap<String, String>);

impl Overrides {
    pub(super) fn has(&self, section: &str, key: &str) -> bool {
        self.0.contains_key(&format!("{section}|{key}"))
    }

    /// The value the player fixed for a setting, for the whole emulator or for the game being started.
    pub(super) fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.0.get(&format!("{section}|{key}")).map(String::as_str)
    }
}

#[derive(Deserialize)]
struct Definition {
    preset: String,
    file: String,
    section: String,
    key: String,
    label: String,
    group: String,
    options: Vec<(String, String)>,
    fallback: String,
    #[serde(default)]
    folder: bool,
    /// A RetroArch core's own option (its `.opt` file), shown only when that core is in RetroArch's cores folder.
    #[serde(default)]
    core: Option<String>,
    /// Andrea, 14 Dec: the value Aster wants where the emulator's own default differs (its notifications off,
    /// because Aster shows its own; shaders compiled in the background). Written once, see `apply_aster_defaults`.
    #[serde(default)]
    aster: Option<String>,
    /// The emulator has this setting only for a single game (Cemu's game profiles): it is not on its global page.
    #[serde(default)]
    game: bool,
}

fn definitions() -> &'static [Definition] {
    static DEFINITIONS: OnceLock<Vec<Definition>> = OnceLock::new();
    DEFINITIONS.get_or_init(|| serde_json::from_str(include_str!("emulator-native-settings.json"))
        .expect("checked emulator settings catalog"))
}

impl Definition {
    fn id(&self) -> String { format!("{}|{}|{}", self.file, self.section, self.key) }
    fn format(&self) -> Format {
        match (self.preset.as_str(), self.file.rsplit_once('.').map(|(_, ext)| ext)) {
            ("retroarch", _) => Format::Flat,
            // xbased.ini: `name=value` lines, unquoted, `#` comments.
            ("xbased", _) => Format::Plain,
            ("mame" | "mednafen", _) => Format::Space,
            ("mgba" | "snes9x" | "mupen64plus", _) => Format::ExactIni,
            ("mesen", _) => Format::Json,
            ("azahar" | "eden", _) => Format::Qt,
            (_, Some("toml")) => Format::Toml,
            (_, Some("xml")) => Format::Xml,
            (_, Some("yml")) => Format::Yaml,
            _ => Format::Ini,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format { Ini, ExactIni, Qt, Flat, Plain, Space, Toml, Xml, Yaml, Json }

#[derive(Deserialize, Serialize)]
struct Edit {
    previous: Option<String>,
    previous_default: Option<String>,
    applied: String,
}
type Edits = BTreeMap<String, Edit>;

#[derive(Deserialize, Serialize, Default)]
struct Journal {
    edits: Edits,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending: Option<Pending>,
}

#[derive(Deserialize, Serialize)]
struct Pending {
    id: String,
    edit: Option<Edit>,
    value: Option<String>,
    qt_default: Option<String>,
}

fn read_qt_default(text: &str, row: &Definition) -> Result<Option<String>, &'static str> {
    if row.format() != Format::Qt { return Ok(None); }
    Ok(emulator_ini::optional_windows_value(text, &row.section, &format!("{}\\default", row.key))
        .ok_or(READ_ERROR)?.map(str::to_owned))
}

fn safe_file(path: &Path) -> bool {
    path.parent().is_some_and(|parent| parent.ancestors().all(rom_discovery::plain_path)) &&
        match fs::symlink_metadata(path) {
            Ok(meta) => meta.is_file() && rom_discovery::plain_path(path),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
}

#[cfg(windows)]
fn user_folder(name: &str) -> Option<PathBuf> {
    use windows_sys::Win32::UI::Shell::{FOLDERID_Documents, FOLDERID_LocalAppData, FOLDERID_RoamingAppData};
    crate::emulator_bios::windows_known_directory(match name {
        "documents" => &FOLDERID_Documents,
        "local" => &FOLDERID_LocalAppData,
        "roaming" => &FOLDERID_RoamingAppData,
        _ => return None,
    })
}

#[cfg(not(windows))]
fn user_folder(_: &str) -> Option<PathBuf> { None }

// Standalone emulators can share settings across multiple installations. Only
// use an existing, recognizable location, or Aster's own new portable profile.
fn standalone_root(preset: &str, binary: &Path, managed: bool) -> Option<PathBuf> {
    let exe = binary.file_name()?;
    if !super::DETECTABLE.iter().any(|entry| entry.id == preset
        && entry.executables.iter().any(|name| exe.eq_ignore_ascii_case(*name))) { return None; }
    let root = binary.parent()?;
    let local = |file: &str| root.join(file).is_file();
    let existing = |dir: PathBuf, file: &str| dir.join(file).is_file().then_some(dir);
    match preset {
        "mame" => {
            if local("ini/mame.ini") { return None; }
            (managed || local("mame.ini")).then(|| root.to_path_buf())
        }
        "mednafen" => {
            if ["MEDNAFEN_HOME", "HOME"].iter().any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty())) {
                return None;
            }
            (managed || local("mednafen.cfg")).then(|| root.to_path_buf())
        }
        "mgba" => {
            if local("portable.ini") {
                let file = root.join("portable.ini");
                if !safe_file(&file) { return None; }
                let ini = read_firmware_config(&file, READ_ERROR).ok()??;
                if emulator_ini::optional_windows_value(&ini, "portable", "path")?.is_some_and(|p| !p.is_empty()) {
                    return None;
                }
                return Some(root.to_path_buf());
            }
            existing(user_folder("roaming")?.join("mGBA"), "config.ini")
        }
        "mesen" if local("settings.json") => Some(root.to_path_buf()),
        "mesen" => {
            let documents = user_folder("documents")?;
            existing(documents.join("MesenCE"), "settings.json").or_else(|| existing(documents.join("Mesen2"), "settings.json"))
        }
        "mupen64plus" => existing(user_folder("roaming")?.join("Mupen64Plus"), "mupen64plus.cfg"),
        "snes9x" => existing(root.to_path_buf(), "snes9x.conf"),
        "melonds" => {
            let portable = root.join("portable");
            if portable.is_dir() { return existing(portable, "melonDS.toml"); }
            let beside = existing(root.to_path_buf(), "melonDS.toml");
            let installed = user_folder("local").map(|dir| dir.join("melonDS/melonDS"))
                .and_then(|dir| existing(dir, "melonDS.toml"));
            match (beside, installed) {
                (Some(dir), None) | (None, Some(dir)) => Some(dir),
                _ => None,
            }
        }
        _ => None,
    }
}

fn root(profile: &Profile, binary: &Path) -> Option<PathBuf> {
    let binary = binary.canonicalize().ok()?;
    let root = binary.parent()?;
    let args = || profile.arguments.iter().map(String::as_str);
    let managed = super::managed_emulator_root(&binary, &profile.preset, binary.file_name()?.to_str()?).is_some();
    let redirected = match profile.preset.as_str() {
        "pcsx2" => super::pcsx2_video::native_configuration(args()),
        "duckstation" => super::duckstation_video::native_configuration(args()),
        "ppsspp" => profile.arguments.iter().any(|arg| arg.starts_with("--config") || arg.starts_with("--controlconfig")),
        "retroarch" => super::retroarch_uses_explicit_profile(args()),
        "dolphin" => super::dolphin_uses_explicit_profile(args()),
        "xbased" => super::xbased_setup::own_configuration(args()),
        "xenia" => super::xenia_config_from_cli(args()),
        "rpcs3" => profile.arguments.iter().any(|arg| arg.split('=').next() == Some("--config")),
        "mame" => args().any(|arg| matches!(arg, "-inipath" | "-noreadconfig" | "-norc")),
        "mednafen" => args().any(|arg| arg == "-ovconfig"),
        "mupen64plus" => args().any(|arg| matches!(arg, "--configdir" | "--corelib")),
        "snes9x" => args().any(|arg| matches!(arg.to_ascii_lowercase().as_str(), "-conf" | "-nostdconf")),
        _ => false,
    };
    if redirected { return None; }
    if matches!(profile.preset.as_str(), "mame" | "mednafen" | "mgba" | "mesen" | "mupen64plus" | "snes9x" | "melonds") {
        return standalone_root(&profile.preset, &binary, managed);
    }
    let portable = match profile.preset.as_str() {
        "dolphin" | "pcsx2" | "duckstation" => root.join("portable.txt").is_file(),
        "xbased" | "xenia" => root.join("portable.txt").is_file(),
        "rpcs3" | "vita3k" | "cemu" => root.join("portable").is_dir(),
        "eden" | "azahar" => root.join("user").is_dir(),
        "ppsspp" => !root.join("installed.txt").exists(),
        "flycast" => root.join("emu.cfg").is_file(),
        _ => false,
    };
    (managed || portable).then(|| root.to_path_buf())
}

/// The folder an emulator reads its own settings from, when Aster can safely write there.
pub(crate) fn configuration_root(profile: &Profile, binary: &Path) -> Option<PathBuf> { root(profile, binary) }

fn journal(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".aster-preferences.json");
    path.with_file_name(name)
}

fn read_edits(path: &Path, config: &str) -> Result<(Option<String>, Edits), &'static str> {
    let file = journal(path);
    if !safe_file(&file) { return Err(READ_ERROR); }
    let text = read_firmware_config(&file, READ_ERROR)?;
    let Journal { mut edits, pending } = text.as_deref().map(serde_json::from_str).transpose()
        .map_err(|_| READ_ERROR)?.unwrap_or_default();
    if let Some(pending) = pending {
        let row = definitions().iter().find(|row| row.id() == pending.id && path.ends_with(&row.file)).ok_or(READ_ERROR)?;
        if read_raw(config, row)? == pending.value && read_qt_default(config, row)? == pending.qt_default {
            if let Some(edit) = pending.edit { edits.insert(pending.id, edit); }
            else { edits.remove(&pending.id); }
        }
    }
    Ok((text, edits))
}

struct Loaded {
    original: Option<String>,
    edit_file: Option<String>,
    edits: Edits,
}

fn load_config(path: &Path) -> Result<Loaded, &'static str> {
    if !safe_file(path) { return Err(READ_ERROR); }
    let original = read_firmware_config(path, READ_ERROR)?;
    let (edit_file, edits) = read_edits(path, original.as_deref().unwrap_or_default())?;
    Ok(Loaded { original, edit_file, edits })
}

fn xml_find<'a, 'input>(mut node: roxmltree::Node<'a, 'input>, section: &str, key: &str) -> Option<roxmltree::Node<'a, 'input>> {
    for name in section.split('/').filter(|part| !part.is_empty()).chain(std::iter::once(key)) {
        let mut children = node.children().filter(|child| child.has_tag_name(name));
        node = children.next()?;
        if children.next().is_some() { return None; }
    }
    Some(node)
}

fn xml_change(text: &mut String, row: &Definition, value: Option<&str>) -> Option<()> {
    let doc = roxmltree::Document::parse(text).ok()?;
    let root = doc.root_element();
    if !root.has_tag_name("content") { return None; }
    if let Some(node) = xml_find(root, &row.section, &row.key) {
        let range = value.map_or_else(|| Some(node.range()), |_| scalar_range(text, Format::Xml, &row.section, &row.key))?;
        text.replace_range(range, value.unwrap_or_default());
        return Some(());
    }

    let value = value?;
    let parts: Vec<_> = row.section.split('/').filter(|part| !part.is_empty()).chain(std::iter::once(row.key.as_str())).collect();
    let mut parent = root;
    for (index, name) in parts.iter().enumerate() {
        let mut matches = parent.children().filter(|child| child.has_tag_name(*name));
        if let Some(existing) = matches.next() {
            if matches.next().is_some() { return None; }
            parent = existing;
            continue;
        }
        let mut insertion = value.to_owned();
        for part in parts[index..].iter().rev() {
            insertion = format!("<{part}>{insertion}</{part}>");
        }
        let span = parent.range();
        let name = parent.tag_name().name().to_owned();
        if text[span.clone()].ends_with("/>") {
            text.replace_range(span.end - 2..span.end, &format!(">{insertion}</{name}>"));
        } else {
            let end = text[span.clone()].rfind("</")? + span.start;
            text.insert_str(end, &insertion);
        }
        return Some(());
    }
    None
}

fn scalar_range(text: &str, format: Format, section: &str, key: &str) -> Option<Range<usize>> {
    if format == Format::Xml {
        let doc = roxmltree::Document::parse(text).ok()?;
        let node = xml_find(doc.root_element(), section, key)?;
        let mut children = node.children();
        let scalar = children.next().filter(|child| child.is_text())?;
        let range = scalar.range();
        let value = text.get(range.clone())?;
        let start = range.start + value.len() - value.trim_start().len();
        return children.next().is_none().then_some(start..start + value.trim().len());
    }
    let mut parents: Vec<(usize, &str)> = Vec::new();
    let mut offset = 0;
    let mut result = None;
    for line in text.split_inclusive('\n') {
        let base = offset;
        offset += line.len();
        let trimmed = line.trim_start_matches([' ', '\u{feff}']);
        if format == Format::Flat && trimmed.starts_with("#include") { return None; }
        if trimmed.starts_with(['#', '\r', '\n']) || trimmed.is_empty() { continue; }
        let indent = line.len() - trimmed.len();
        if format == Format::Yaml {
            while parents.last().is_some_and(|(level, _)| *level >= indent) { parents.pop(); }
        }
        let Some((name, raw)) = trimmed.split_once(if format == Format::Yaml { ':' } else { '=' }) else { continue; };
        let name = name.trim();
        let value = raw.split_once(" #").map_or(raw, |(value, _)| value);
        let token = value.trim();
        if format == Format::Yaml && token.is_empty() {
            parents.push((indent, name));
            continue;
        }
        if name != key || (format == Format::Yaml && parents.iter().map(|(_, name)| *name).ne(section.split('/').filter(|item| !item.is_empty()))) { continue; }
        if token.starts_with(['[', '{', '>', '|', '*', '&', '!']) || token.is_empty() || result.is_some() { return None; }
        let at = base + line.len() - raw.len() + (value.len() - value.trim_start().len());
        result = Some(at..at + token.len());
    }
    result
}

/// xbased keeps the TV's widescreen, 480p, 720p and 1080i as flags of one hexadecimal value, `video=0xa0000`.
/// The catalog has a row for each, named `video#<flag>`.
const XBASED_VIDEO: u32 = 0x80000;

fn xbased_flag(row: &Definition) -> Option<u32> {
    if row.preset != "xbased" { return None; }
    u32::from_str_radix(row.key.strip_prefix("video#")?, 16).ok()
}

fn xbased_video(text: &str) -> Option<u32> {
    let value = text[scalar_range(text, Format::Plain, "", "video")?].to_ascii_lowercase();
    u32::from_str_radix(value.trim_start_matches("0x"), 16).ok()
}

/// At its next start xbased drops the shader and stick choices of a file without this mark, taking them for an
/// older version's.
fn xbased_mark(text: &mut String, key: &str) -> Option<()> {
    const CURRENT: u32 = 6;
    let marked = matches!(key, "shaders" | "prebuild" | "stick.lshape" | "stick.rshape" | "stick.ldeadzone" | "stick.rdeadzone");
    let version = scalar_range(text, Format::Plain, "", "shaders.reset").and_then(|range| text[range].parse::<u32>().ok()).unwrap_or(0);
    if !marked || version >= CURRENT { return Some(()); }
    set_line(text, Format::Plain, "shaders.reset", Some(&CURRENT.to_string()))
}

/// One `name = value` line of a file without sections.
fn set_line(text: &mut String, format: Format, key: &str, value: Option<&str>) -> Option<()> {
    match (scalar_range(text, format, "", key), value) {
        (Some(range), Some(value)) => text.replace_range(range, value),
        (Some(range), None) => {
            let start = text[..range.start].rfind('\n').map_or(0, |index| index + 1);
            let end = text[range.end..].find('\n').map_or(text.len(), |index| range.end + index + 1);
            text.replace_range(start..end, "");
        }
        (None, Some(value)) => {
            if text.lines().any(|line| line.split_once('=').is_some_and(|(name, _)| name.trim() == key)) { return None; }
            if !text.is_empty() && !text.ends_with('\n') { text.push('\n'); }
            let separator = if format == Format::Plain { "=" } else { " = " };
            text.push_str(&format!("{key}{separator}{value}\n"));
        }
        (None, None) => {}
    }
    Some(())
}

fn table<'a>(mut table: &'a dyn TableLike, section: &str) -> Option<&'a dyn TableLike> {
    for name in section.split('.').filter(|name| !name.is_empty()) {
        table = table.get(name)?.as_table_like()?;
    }
    Some(table)
}

const MAME_HEADER: &str = "# Aster preferences";

// MAME and Mednafen separate names and values with spaces. Keep the emulator's
// alignment and comments, and refuse duplicate declarations instead of guessing.
fn space_range(text: &str, key: &str) -> Result<Option<Range<usize>>, &'static str> {
    let mut offset = 0;
    let mut found = None;
    for line in text.split_inclusive('\n') {
        offset += line.len();
        let line = line.trim_start_matches('\u{feff}').trim_start();
        if line.split_whitespace().next() != Some(key) { continue; }
        let raw = line[key.len()..].trim_start();
        let value = raw.split(['#', ';']).next().ok_or(READ_ERROR)?.trim_end();
        if found.is_some() || value.split_whitespace().count() != 1 { return Err(READ_ERROR); }
        let start = offset - raw.len();
        found = Some(start..start + value.len());
    }
    Ok(found)
}

// An Aster-created preferences file must not turn off the managed BGFX setup.
// Any extra user setting restores the usual precedence of a native INI.
pub(super) fn mame_preferences_only(path: &Path) -> bool {
    if !safe_file(path) { return false; }
    let Ok(Some(text)) = read_firmware_config(path, READ_ERROR) else { return false; };
    let mut lines = text.lines();
    if lines.next() != Some(MAME_HEADER) { return false; }
    let mut names = std::collections::BTreeSet::new();
    lines.all(|line| {
        let mut words = line.split_whitespace();
        let Some(key) = words.next() else { return true; };
        let Some(value) = words.next() else { return false; };
        words.next().is_none() && names.insert(key) && definitions().iter().any(|row|
            row.preset == "mame" && row.key == key && row.options.iter().any(|(id, _)| id == value))
    })
}

// Mesen writes a JSON document containing controller maps and game history.
// Edit only an unambiguous existing scalar in the expected section, preserving
// the original encoding, property order, whitespace and unrelated numbers.
fn json_range(text: &str, row: &Definition) -> Option<Range<usize>> {
    let doc: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let scalar = doc.get(&row.section)?.get(&row.key)?;
    if !scalar.is_boolean() && !scalar.is_u64() { return None; }
    let quoted = format!("\"{}\"", row.key);
    let mut keys = text.match_indices(quoted.as_str());
    let (at, _) = keys.next()?;
    if keys.next().is_some() { return None; }
    let rest = text[at + quoted.len()..].trim_start().strip_prefix(':')?.trim_start();
    let token = scalar.to_string();
    if !rest.starts_with(&token) { return None; }
    let start = text.len() - rest.len();
    Some(start..start + token.len())
}

fn read_raw(text: &str, row: &Definition) -> Result<Option<String>, &'static str> {
    if let Some(flag) = xbased_flag(row) {
        return Ok(xbased_video(text).map(|video| u8::from(video & flag != 0).to_string()));
    }
    Ok(match row.format() {
        Format::Qt | Format::Ini => emulator_ini::optional_windows_value(text, &row.section, &row.key)
            .ok_or(READ_ERROR)?.map(str::to_owned),
        Format::ExactIni => emulator_ini::optional_exact_value(text, &row.section, &row.key)
            .ok_or(READ_ERROR)?.map(str::to_owned),
        Format::Space => space_range(text, &row.key)?.map(|range| text[range].to_owned()),
        Format::Json => Some(text[json_range(text, row).ok_or(READ_ERROR)?].to_owned()),
        Format::Xml | Format::Yaml | Format::Flat | Format::Plain => scalar_range(text, row.format(), &row.section, &row.key)
            .map(|range| text[range].to_owned()),
        Format::Toml => {
            let doc: DocumentMut = text.trim_start_matches('\u{feff}').parse().map_err(|_| READ_ERROR)?;
            table(doc.as_table(), &row.section).and_then(|table| table.get(&row.key)).and_then(Item::as_value)
                .map(|value| {
                    let mut scalar = value.clone();
                    *scalar.decor_mut() = Default::default();
                    scalar.to_string()
                })
        }
    })
}

fn display(raw: &str) -> String {
    if let Ok(value) = serde_json::from_str::<String>(raw) { return value; }
    raw.strip_prefix('\'').and_then(|raw| raw.strip_suffix('\'')).unwrap_or(raw).to_owned()
}

fn typed_value(row: &Definition, raw: &str, previous: Option<&str>) -> String {
    match row.format() {
        Format::Flat => serde_json::to_string(raw).unwrap_or_default(),
        Format::Toml => {
            if previous.is_some_and(|value| value.starts_with(['"', '\''])) {
                return Value::from(raw).to_string();
            }
            if matches!(raw, "true" | "false") || raw.parse::<i64>().is_ok() || raw.parse::<f64>().is_ok() {
                raw.to_owned()
            } else {
                Value::from(raw).to_string()
            }
        }
        _ => raw.to_owned(),
    }
}

fn replace_scalar(text: &mut String, row: &Definition, value: Option<&str>) -> Option<()> {
    if let Some(flag) = xbased_flag(row) {
        let on = value.map_or(XBASED_VIDEO & flag != 0, |value| value == "1");
        let video = xbased_video(text).unwrap_or(XBASED_VIDEO);
        let video = if on { video | flag } else { video & !flag };
        let written = format!("0x{video:x}");
        return set_line(text, Format::Plain, "video", (value.is_some() || video != XBASED_VIDEO).then_some(written.as_str()));
    }
    if row.preset == "xbased" && value.is_some() { xbased_mark(text, &row.key)?; }
    match row.format() {
        Format::ExactIni => match value {
            Some(value) => emulator_ini::set_or_add(text, &row.section, &row.key, value),
            None => emulator_ini::clear_exact(text, &row.section, &row.key),
        },
        Format::Json => {
            let range = json_range(text, row)?;
            let new = value?;
            if matches!(&text[range.clone()], "true" | "false") != matches!(new, "true" | "false") { return None; }
            text.replace_range(range, new);
            (read_raw(text, row).ok()?.as_deref() == Some(new)).then_some(())
        }
        Format::Space => {
            match (space_range(text, &row.key).ok()?, value) {
                (Some(range), Some(value)) => text.replace_range(range, value),
                (Some(range), None) => {
                    let start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
                    let end = text[range.end..].find('\n').map_or(text.len(), |i| range.end + i + 1);
                    text.replace_range(start..end, "");
                }
                (None, Some(value)) => {
                    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
                    if !text.is_empty() && !text.ends_with('\n') { text.push_str(newline); }
                    text.push_str(&format!("{} {value}{newline}", row.key));
                }
                (None, None) => {}
            }
            Some(())
        }
        Format::Ini | Format::Qt => match value {
            Some(value) => emulator_ini::set_or_add_windows(text, &row.section, &row.key, value),
            None => emulator_ini::clear_windows(text, &row.section, &row.key),
        },
        Format::Xml => xml_change(text, row, value),
        Format::Flat | Format::Plain => {
            if row.format() == Format::Flat && text.lines().any(|line| line.trim_start().starts_with("#include")) { return None; }
            set_line(text, row.format(), &row.key, value)
        }
        Format::Yaml => {
            match (scalar_range(text, Format::Yaml, &row.section, &row.key), value) {
                (Some(range), Some(value)) => text.replace_range(range, value),
                (None, None) => {}
                _ => return None,
            }
            Some(())
        }
        Format::Toml => {
            let bom = text.starts_with('\u{feff}');
            let mut doc: DocumentMut = text.trim_start_matches('\u{feff}').parse().ok()?;
            let mut table: &mut dyn TableLike = doc.as_table_mut();
            for part in row.section.split('.').filter(|part| !part.is_empty()) {
                table = crate::emulator_bios::table_at(table, part)?;
            }
            if let Some(value) = value {
                let mut new: Value = value.parse().ok()?;
                if let Some(old) = table.get(&row.key).and_then(Item::as_value) {
                    *new.decor_mut() = old.decor().clone();
                } else if table.get(&row.key).is_some() { return None; }
                table.insert(&row.key, Item::Value(new));
            } else {
                table.remove(&row.key);
            }
            *text = if bom { format!("\u{feff}{doc}") } else { doc.to_string() };
            Some(())
        }
    }
}

fn config_for_row(path: &Path, loaded: &Loaded, row: &Definition) -> Result<(Option<String>, Option<String>), &'static str> {
    let text = loaded.original.as_deref().unwrap_or_default();
    if row.format() == Format::Flat && text.lines().any(|line| line.trim_start().starts_with("#include")) { return Err(READ_ERROR); }
    let value = read_raw(text, row)?;
    if value.is_none() && row.format() == Format::Yaml { return Err(READ_ERROR); }
    if value.is_none() && row.format() == Format::Xml {
        xml_change(&mut text.to_owned(), row, Some(&row.fallback)).ok_or(READ_ERROR)?;
    }
    if !path.parent().is_some_and(Path::is_dir) { return Err(READ_ERROR); }
    let default = read_qt_default(text, row)?;
    Ok((value, default))
}

fn active<'a>(edits: &'a Edits, row: &Definition, stored: Option<&str>) -> Option<&'a Edit> {
    edits.get(&row.id()).filter(|edit| stored.is_some_and(|value| display(&edit.applied) == display(value)))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NativeRow {
    id: String,
    label: &'static str,
    group: &'static str,
    options: &'static [(String, String)],
    selected: Option<String>,
    effective: String,
    /// Whether removing a native override uses an Aster preference.
    general: bool,
    folder: bool,
    core: Option<&'static str>,
}

impl NativeRow {
    /// A setting with no value stored anywhere: the emulator's own default.
    fn unset(row: &'static Definition) -> Self {
        Self { id: row.id(), label: &row.label, group: &row.group, options: &row.options, selected: None,
            effective: row.fallback.clone(), general: false, folder: row.folder, core: row.core.as_deref() }
    }
}

/// Andrea, 10 Dec: «Impostazioni dei core». A core's options are listed when its library is installed; its
/// folder under `config` is made, the way RetroArch makes it, only when an option is saved: a core not started
/// yet shows its defaults until then.
fn core_available(root: &Path, row: &Definition) -> bool {
    row.core.as_deref().map_or(true, |core| root.join("cores").join(format!("{core}.dll")).is_file())
}

fn core_folder_missing(root: &Path, row: &Definition) -> bool {
    row.core.is_some() && root.join(&row.file).parent().is_some_and(|folder| !folder.exists())
}

fn profile_and_settings(state: &AppState, id: &str) -> Result<(Profile, Settings), &'static str> {
    let user = state.user.lock().unwrap();
    let profile = saved_profiles(&user.settings).into_iter().find(|profile| profile.id == id)
        .ok_or("This emulator profile is no longer available.")?;
    Ok((profile, user.settings.clone()))
}

fn rows(profile: &Profile, settings: &Settings) -> Result<Vec<NativeRow>, &'static str> {
    let binary = crate::library::real_path(&profile.executable);
    let binary = Path::new(&binary);
    let root = root(profile, binary).ok_or(UNAVAILABLE)?;
    follow_profile(profile, binary, settings);
    let mut files = BTreeMap::new();
    let result: Vec<_> = definitions().iter().filter(|row| row.preset == profile.preset && !row.game && core_available(&root, row)).filter_map(|row| {
        let path = root.join(&row.file);
        if core_folder_missing(&root, row) {
            return Some(NativeRow::unset(row));
        }
        let loaded = files.entry(path.clone()).or_insert_with(|| load_config(&path)).as_ref().ok()?;
        let (stored, qt_default) = config_for_row(&path, loaded, row).ok()?;
        let selected = active(&loaded.edits, row, stored.as_deref()).map(|edit| display(&edit.applied));
        let inherited = general_value(settings, profile, row);
        let general = inherited.is_some();
        let effective = selected.clone().or(inherited)
            .or_else(|| stored.filter(|_| !qt_default.is_some_and(|value| value.eq_ignore_ascii_case("true"))).map(|value| display(&value)))
            .unwrap_or_else(|| row.fallback.clone());
        Some(NativeRow { id: row.id(), label: &row.label, group: &row.group, options: &row.options, selected, effective, general, folder: row.folder,
            core: row.core.as_deref() })
    }).collect();
    if result.is_empty() { return Err(UNAVAILABLE); }
    Ok(result)
}

fn general_value(settings: &Settings, profile: &Profile, row: &Definition) -> Option<String> {
    use super::emulator_audio::AudioLayout::{Stereo, Surround51, Surround71};
    if row.group == "Audio" {
        let layout = super::emulator_audio::closest(profile, super::emulator_audio::selected(settings, profile)?)?;
        return Some(match (row.preset.as_str(), row.key.as_str(), layout) {
            ("pcsx2", "ExpansionMode", Stereo) => "Disabled",
            ("pcsx2", "ExpansionMode", Surround51) => "Surround51",
            ("pcsx2", "ExpansionMode", Surround71) => "Surround71",
            ("rpcs3", "Audio Format", Stereo) => "Stereo",
            ("rpcs3", "Audio Format", Surround51) => "Surround 5.1",
            ("rpcs3", "Audio Format", Surround71) => "Surround 7.1",
            ("cemu", "TVChannels", Stereo) => "1",
            ("cemu", "TVChannels", Surround51) => "2",
            ("xbased", "audio", Stereo) => "stereo",
            ("xbased", "audio", Surround51) => "5.1",
            _ => return None,
        }.to_owned());
    }
    if !super::profile_has_managed_graphics(profile, settings, None) { return None; }
    super::native_general_value(profile, super::graphics_preference(settings, &profile.id), &row.key)
}

#[tauri::command]
pub(crate) async fn emulator_native_settings(state: tauri::State<'_, AppState>, id: String) -> Result<Vec<NativeRow>, String> {
    let (profile, settings) = profile_and_settings(&state, &id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = CONFIGURATION.lock().map_err(|_| READ_ERROR)?;
        rows(&profile, &settings)
    }).await.map_err(|_| READ_ERROR)?.map_err(str::to_owned)
}

#[tauri::command]
pub(crate) async fn save_emulator_native_setting(
    state: tauri::State<'_, AppState>, id: String, key: String, value: Option<String>,
) -> Result<Vec<NativeRow>, String> {
    let (profile, settings) = profile_and_settings(&state, &id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = CONFIGURATION.lock().map_err(|_| WRITE_ERROR)?;
        let _bios = crate::emulator_bios::BIOS_IMPORT.lock().map_err(|_| WRITE_ERROR)?;
        let binary = crate::library::real_path(&profile.executable);
        let binary = Path::new(&binary);
        let root = root(&profile, binary).ok_or(UNAVAILABLE)?;
        if super::managed_binary_running(binary).map_err(|_| WRITE_ERROR)? {
            return Err("Close the emulator before changing its settings");
        }
        let row = definitions().iter().find(|row| row.preset == profile.preset && !row.game && row.id() == key).ok_or(WRITE_ERROR)?;
        if !core_available(&root, row) { return Err(WRITE_ERROR); }
        if let Some(value) = &value {
            let valid = if row.folder {
                let folder = Path::new(value);
                folder.is_absolute() && folder.is_dir() && !value.starts_with(r"\\")
                    && !value.contains(['\n', '\r', '\0', '"', ';', '#']) && value.len() <= 1024
            } else {
                row.options.iter().any(|(id, _)| id == value)
            };
            if !valid { return Err(WRITE_ERROR); }
        }
        if core_folder_missing(&root, row) {
            let path = root.join(&row.file);
            let folder = path.parent().ok_or(WRITE_ERROR)?;
            if !folder.ancestors().filter(|dir| dir.exists()).all(rom_discovery::plain_path) {
                return Err(WRITE_ERROR);
            }
            fs::create_dir_all(folder).map_err(|_| WRITE_ERROR)?;
        }
        // The profile's own values land first, so the choice made now is the last one and stays.
        follow_profile(&profile, binary, &settings);
        change(&root.join(&row.file), row, value.as_deref())?;
        rows(&profile, &settings)
    }).await.map_err(|_| WRITE_ERROR)?.map_err(str::to_owned)
}

/// Andrea, 14 Dec: «in fondo ad ogni pagina di impostazioni di un emulatore metti un ultimo pulsante… per
/// ripristinare le impostazioni di Aster dell'emulatore». Every choice made on the page is taken back, then
/// Aster's own values are written again as before a first launch. A chosen folder is kept.
#[tauri::command]
pub(crate) async fn reset_emulator_native_settings(state: tauri::State<'_, AppState>, id: String) -> Result<Vec<NativeRow>, String> {
    let (profile, settings) = profile_and_settings(&state, &id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = CONFIGURATION.lock().map_err(|_| WRITE_ERROR)?;
        let _bios = crate::emulator_bios::BIOS_IMPORT.lock().map_err(|_| WRITE_ERROR)?;
        let binary = crate::library::real_path(&profile.executable);
        let binary = Path::new(&binary);
        let root = root(&profile, binary).ok_or(UNAVAILABLE)?;
        if super::managed_binary_running(binary).map_err(|_| WRITE_ERROR)? {
            return Err("Close the emulator before changing its settings");
        }
        let mut files = std::collections::BTreeSet::new();
        for row in definitions().iter().filter(|row| row.preset == profile.preset && !row.folder && !row.game
            && core_available(&root, row) && !core_folder_missing(&root, row)) {
            let path = root.join(&row.file);
            let Ok(loaded) = load_config(&path) else { continue; };
            if loaded.edits.contains_key(&row.id()) { change(&path, row, None)?; }
            files.insert(path);
        }
        for path in files {
            let mark = defaults_mark(&path);
            if !safe_file(&mark) { continue; }
            if let Ok(Some(old)) = read_firmware_config(&mark, READ_ERROR) {
                let _ = write_emulator_config(&mark, Some(&old), "{}", WRITE_ERROR);
            }
        }
        apply_aster_defaults(&profile, binary);
        crate::log::info(&format!("emulator settings: Aster's settings restored for {}", profile.preset));
        rows(&profile, &settings)
    }).await.map_err(|_| WRITE_ERROR)?.map_err(str::to_owned)
}

fn change(path: &Path, row: &Definition, value: Option<&str>) -> Result<(), &'static str> {
    let mut loaded = load_config(path)?;
    let (before, before_default) = config_for_row(path, &loaded, row)?;
    let mut updated = loaded.original.clone().unwrap_or_default();
    if row.preset == "mame" && loaded.original.is_none() && value.is_some() {
        updated.push_str(&format!("{MAME_HEADER}\r\n"));
    }
    let qt_default = format!("{}\\default", row.key);
    let id = row.id();
    let mut previous = loaded.edits.remove(&id);
    let owned = previous.as_ref().is_some_and(|edit| before.as_deref().is_some_and(|value| display(&edit.applied) == display(value)));
    let mut edit = None;
    match value {
        Some(value) => {
            let raw = typed_value(row, value, before.as_deref());
            replace_scalar(&mut updated, row, Some(&raw)).ok_or(WRITE_ERROR)?;
            if row.format() == Format::Qt {
                emulator_ini::set_or_add_windows(&mut updated, &row.section, &qt_default, "false").ok_or(WRITE_ERROR)?;
            }
            let mut next = previous.as_ref().filter(|_| owned).map(|previous| Edit {
                previous: previous.previous.clone(), previous_default: previous.previous_default.clone(), applied: String::new(),
            }).unwrap_or(Edit { previous: before, previous_default: before_default, applied: String::new() });
            next.applied = read_raw(&updated, row)?.ok_or(WRITE_ERROR)?;
            edit = Some(next);
        }
        None => {
            if let Some(edit) = previous.as_ref().filter(|_| owned) {
                replace_scalar(&mut updated, row, edit.previous.as_deref()).ok_or(WRITE_ERROR)?;
                if row.format() == Format::Qt {
                    match edit.previous_default.as_deref() {
                        Some(value) => emulator_ini::set_or_add_windows(&mut updated, &row.section, &qt_default, value),
                        None => emulator_ini::clear_windows(&mut updated, &row.section, &qt_default),
                    }.ok_or(WRITE_ERROR)?;
                }
            }
        }
    }
    if let Some(previous) = previous.take() { loaded.edits.insert(id.clone(), previous); }
    let pending = Pending { id, edit, value: read_raw(&updated, row)?, qt_default: read_qt_default(&updated, row)? };
    // Persist both outcomes before changing the native file. After a crash the actual
    // native scalar decides whether the pending edit committed.
    let journal_entry = Journal { edits: loaded.edits, pending: Some(pending) };
    let edits = serde_json::to_string_pretty(&journal_entry).map_err(|_| WRITE_ERROR)?;
    let file = journal(path);
    let saved = write_emulator_config(&file, loaded.edit_file.as_deref(), &edits, WRITE_ERROR)?;
    let backup = path.with_file_name(format!("{}.aster-original", path.file_name().ok_or(WRITE_ERROR)?.to_string_lossy()));
    let result = if safe_file(&backup) {
        store_firmware_config(path, loaded.original.as_deref(), &updated, WRITE_ERROR)
    } else { Err(WRITE_ERROR) };
    if result.is_err() && saved {
        if let Some(old) = &loaded.edit_file {
            let _ = write_emulator_config(&file, Some(&edits), old, WRITE_ERROR);
        } else if read_firmware_config(&file, WRITE_ERROR)?.as_deref() == Some(&edits) {
            let _ = fs::remove_file(&file);
        }
    }
    if result.is_ok() {
        let Journal { edits: mut committed, pending } = journal_entry;
        if let Some(pending) = pending {
            if let Some(edit) = pending.edit { committed.insert(pending.id, edit); }
            else { committed.remove(&pending.id); }
        }
        let finalized = serde_json::to_string_pretty(&Journal { edits: committed, pending: None }).map_err(|_| WRITE_ERROR)?;
        // A pending entry still describes the committed file if this last atomic write fails.
        let _ = write_emulator_config(&file, Some(&edits), &finalized, WRITE_ERROR);
    }
    result.map(|_| ())
}

fn defaults_mark(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".aster-defaults.json");
    path.with_file_name(name)
}

/// The rows of one file that still need Aster's value: not chosen by the player in Aster, and not already
/// given this same value before. A value changed later inside the emulator is therefore kept.
/// Aster’s value for a row: the catalog’s, or one that depends on the player. Andrea, 14 Dec: Flycast’s console
/// language stayed English in its settings («andava sistemato il meccanismo di Aster che doveva cambiare la lingua
/// automaticamente sulla base della mia»): the language went only on the command line, never into the setting.
fn asters_value(row: &Definition) -> Option<String> {
    if let Some(value) = &row.aster { return Some(value.clone()); }
    if row.preset == "flycast" && row.key == "Dreamcast.Language" {
        let language = super::emulator_language::windows()?;
        let base = language.split('-').next().unwrap_or(language);
        let value = ["ja", "en", "de", "fr", "es", "it"].iter().position(|code| *code == base)?.to_string();
        return row.options.iter().any(|(id, _)| *id == value).then_some(value);
    }
    None
}

fn pending_defaults<'a>(rows: &[&'a Definition], text: &str, edits: &Edits, applied: &BTreeMap<String, String>)
    -> Vec<(&'a Definition, String)> {
    rows.iter().filter_map(|row| {
        let row: &'a Definition = *row;
        let wanted = asters_value(row)?;
        if applied.get(&row.id()) == Some(&wanted) { return None; }
        let stored = read_raw(text, row).ok()?;
        if active(edits, row, stored.as_deref()).is_some() { return None; }
        Some((row, wanted))
    }).collect()
}

/// Andrea, 14 Dec: «le notifiche all'interno degli emulatori devono essere disabilitate, perché noi abbiamo il
/// nostro sistema di notifiche» and «ovunque ci sia la compilazione asincrona degli shader… attivata di default».
/// Before a launch, each such row gets Aster's value once; the row stays «not chosen» in Aster's settings, where
/// the player can change it. An emulator that has not written its settings file yet gets them at the next launch.
pub(super) fn apply_aster_defaults(profile: &Profile, binary: &Path) {
    let Some(root) = root(profile, binary) else { return; };
    let mut files: BTreeMap<PathBuf, Vec<&Definition>> = BTreeMap::new();
    for row in definitions().iter().filter(|row| row.preset == profile.preset && asters_value(row).is_some() && row.core.is_none()) {
        files.entry(root.join(&row.file)).or_default().push(row);
    }
    for (path, rows) in files {
        let Ok(loaded) = load_config(&path) else { continue; };
        let Some(original) = loaded.original.as_deref() else { continue; };
        let mark = defaults_mark(&path);
        if !safe_file(&mark) { continue; }
        let Ok(mark_text) = read_firmware_config(&mark, READ_ERROR) else { continue; };
        let mut applied: BTreeMap<String, String> = mark_text.as_deref().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
        let pending = pending_defaults(&rows, original, &loaded.edits, &applied);
        if pending.is_empty() { continue; }
        let mut updated = original.to_owned();
        let mut written = Vec::new();
        for (row, wanted) in pending {
            let before = read_raw(&updated, row).ok().flatten();
            if before.as_deref().is_some_and(|value| display(value) == wanted.as_str()) {
                written.push((row.id(), wanted));
                continue;
            }
            // A value the file's format cannot take leaves that one row as the emulator has it.
            let mut next = updated.clone();
            let raw = typed_value(row, &wanted, before.as_deref());
            if replace_scalar(&mut next, row, Some(&raw)).is_none() { continue; }
            if row.format() == Format::Qt
                && emulator_ini::set_or_add_windows(&mut next, &row.section, &format!("{}\\default", row.key), "false").is_none() { continue; }
            updated = next;
            written.push((row.id(), wanted));
        }
        if written.is_empty() { continue; }
        let backup = path.with_file_name(format!("{}.aster-original", path.file_name().unwrap_or_default().to_string_lossy()));
        if !safe_file(&backup) || store_firmware_config(&path, Some(original), &updated, WRITE_ERROR).is_err() {
            crate::log::warn(&format!("emulator defaults: could not write Aster's defaults for {}", profile.preset));
            continue;
        }
        for (id, wanted) in written { applied.insert(id, wanted); }
        if let Ok(text) = serde_json::to_string_pretty(&applied) {
            let _ = write_emulator_config(&mark, mark_text.as_deref(), &text, WRITE_ERROR);
        }
        crate::log::info(&format!("emulator defaults: Aster's defaults written for {}", profile.preset));
    }
}

/// The rows of xbased each part of the Aster profile decides.
const XBASED_PROFILE: [(&str, &[&str]); 4] = [
    ("graphics", &["scale", "upscale", "aniso", "video#20000"]),
    ("widescreen", &["video#10000", "aspect"]),
    ("crt", &["crt"]),
    ("audio", &["audio"]),
];

/// The keys whose part of the profile differs from the one last seen; all of them the first time.
fn changed_by_profile(seen: &BTreeMap<String, String>, now: &BTreeMap<String, String>) -> Vec<&'static str> {
    XBASED_PROFILE.iter().filter(|(part, _)| seen.get(*part) != now.get(*part)).flat_map(|(_, keys)| keys.iter().copied()).collect()
}

/// Andrea, 22 Dec: xbased follows the emulation profile (improvement, 16:9, CRT, surround). The last choice wins:
/// a profile chosen after them takes back the values set by hand in xbased's own settings, and one of those
/// chosen after the profile stays. A game's own settings are not touched.
pub(super) fn follow_profile(profile: &Profile, binary: &Path, settings: &Settings) {
    if profile.preset != "xbased" || !super::profile_has_managed_graphics(profile, settings, None) { return; }
    let Some(preference) = super::graphics_preference(settings, &profile.id) else { return; };
    let Some(path) = root(profile, binary).map(|root| root.join("xbased.ini")).filter(|path| path.is_file()) else { return; };
    let mark = path.with_file_name("xbased.ini.aster-profile.json");
    if !safe_file(&mark) { return; }
    let audio = super::emulator_audio::selected(settings, profile).and_then(|layout| super::emulator_audio::closest(profile, layout));
    let now: BTreeMap<String, String> = [
        ("graphics", super::xbased_setup::sharpness(preference.graphics).1.to_owned()),
        ("widescreen", preference.widescreen.to_string()),
        ("crt", preference.crt.to_string()),
        ("audio", format!("{audio:?}")),
    ].into_iter().map(|(part, value)| (part.to_owned(), value)).collect();
    let Ok(old) = read_firmware_config(&mark, READ_ERROR) else { return; };
    let seen: BTreeMap<String, String> = old.as_deref().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
    let keys = changed_by_profile(&seen, &now);
    // Its own file is being used: the profile is followed as soon as xbased is closed.
    if keys.is_empty() || super::managed_binary_running(binary).unwrap_or(true) { return; }
    for row in definitions().iter().filter(|row| row.preset == "xbased" && keys.contains(&row.key.as_str())) {
        let chosen = load_config(&path).is_ok_and(|loaded| loaded.edits.contains_key(&row.id()));
        if chosen && change(&path, row, None).is_err() {
            crate::log::warn("emulator settings: xbased could not follow the emulation profile");
            return;
        }
    }
    if let Ok(text) = serde_json::to_string_pretty(&now) {
        let _ = write_emulator_config(&mark, old.as_deref(), &text, WRITE_ERROR);
    }
    crate::log::info(&format!("emulator settings: xbased follows the emulation profile ({})", keys.join(", ")));
}

/// Only entries still present in the native file can supersede an Aster-generated launch option.
pub(super) fn overrides(profile: &Profile, binary: &Path) -> Overrides {
    let Some(root) = root(profile, binary) else { return Overrides::default(); };
    let mut files = BTreeMap::new();
    Overrides(definitions().iter().filter(|row| row.preset == profile.preset && !row.game).filter_map(|row| {
        let path = root.join(&row.file);
        if !journal(&path).is_file() { return None; }
        let loaded = files.entry(path.clone()).or_insert_with(|| load_config(&path)).as_ref().ok()?;
        let (stored, _) = config_for_row(&path, loaded, row).ok()?;
        let value = display(&active(&loaded.edits, row, stored.as_deref())?.applied);
        Some((format!("{}|{}", row.section, row.key), value))
    }).collect())
}

// ───── Settings of one game ─────
// How each emulator takes them is in `emulator_game_settings.rs`; the page and its controls are the same.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GameSettings { profile: String, rows: Vec<NativeRow> }

struct GameSubject { profile: Profile, settings: Settings, rom: PathBuf, vita_title: Option<String> }

fn game_subject(state: &AppState, game: &str) -> Result<GameSubject, &'static str> {
    const UNKNOWN: &str = "This game cannot have its own emulator settings";
    let user = state.user.lock().unwrap();
    let title = super::emulated_title(&user, game).ok_or(UNKNOWN)?;
    let profiles = saved_profiles(&user.settings);
    let profile = super::game_profile(title, &profiles).ok_or(UNKNOWN)?.clone();
    let vita_title = (profile.preset == "vita3k").then(|| crate::vita3k_launch::stored_title(&title.args)).flatten().map(str::to_owned);
    let rom = PathBuf::from(title.rom_path.as_ref().ok_or(UNKNOWN)?);
    Ok(GameSubject { profile, settings: user.settings.clone(), rom, vita_title })
}

fn game_page(game: GameSubject, change: Option<(Option<String>, Option<String>)>) -> Result<GameSettings, &'static str> {
    let binary = crate::library::real_path(&game.profile.executable);
    let subject = game_settings::Subject { profile: &game.profile, binary: Path::new(&binary), rom: &game.rom, vita_title: game.vita_title.as_deref() };
    let kept = game_settings::kept_folder();
    if let Some((key, value)) = change {
        if super::managed_binary_running(subject.binary).map_err(|_| WRITE_ERROR)? {
            return Err("Close the emulator before changing its settings");
        }
        game_settings::save(&subject, &kept, key.as_deref(), value.as_deref())?;
        if key.is_none() { crate::log::info(&format!("emulator settings: the game's own {} settings removed", game.profile.preset)); }
    }
    let rows = game_settings::rows(&subject, &game.settings, &kept)?;
    Ok(GameSettings { rows, profile: game.profile.id })
}

#[tauri::command]
pub(crate) async fn emulator_game_settings(state: tauri::State<'_, AppState>, game: String) -> Result<GameSettings, String> {
    let game = game_subject(&state, &game)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = CONFIGURATION.lock().map_err(|_| READ_ERROR)?;
        game_page(game, None)
    }).await.map_err(|_| READ_ERROR)?.map_err(str::to_owned)
}

/// One setting of one game (`key` set), or with no key every choice made for the game taken back: «Utilizza le
/// impostazioni globali dell'emulatore».
#[tauri::command]
pub(crate) async fn save_emulator_game_setting(
    state: tauri::State<'_, AppState>, game: String, key: Option<String>, value: Option<String>,
) -> Result<GameSettings, String> {
    let game = game_subject(&state, &game)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = CONFIGURATION.lock().map_err(|_| WRITE_ERROR)?;
        game_page(game, Some((key, value)))
    }).await.map_err(|_| WRITE_ERROR)?.map_err(str::to_owned)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn row(preset: &str, key: &str) -> &'static Definition {
        definitions().iter().find(|row| row.preset == preset && row.key == key).unwrap()
    }

    #[test]
    fn native_catalog_has_distinct_rows_and_valid_defaults() {
        let mut ids = BTreeSet::new();
        let mut presets = BTreeSet::new();
        for row in definitions() {
            assert!(ids.insert((&row.preset, row.id())));
            presets.insert(&row.preset);
            assert!(row.folder || row.options.iter().any(|(id, _)| id == &row.fallback), "{}", row.id());
            assert!(row.aster.as_ref().is_none_or(|wanted| row.options.iter().any(|(id, _)| id == wanted)), "{}", row.id());
            assert!(Path::new(&row.file).components().all(|part| matches!(part, std::path::Component::Normal(_))));
        }
        for emulator in super::super::DETECTABLE {
            assert!(presets.iter().any(|name| name.as_str() == emulator.id), "{}", emulator.id);
        }
    }

    #[test]
    fn standalone_preferences_round_trip_in_native_files() {
        let root = std::env::temp_dir().join(format!("aster-native-files-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for (preset, key, initial, changed) in [
            ("mame", "waitvsync", "waitvsync   0\r\nvideo bgfx\r\n", "1"),
            ("mednafen", "sound.volume", "sound.volume 77\n; preserve\n", "65"),
            ("mgba", "audioSync", "[ports.qt]\naudioSync=1\n", "0"),
            ("mesen", "MasterVolume", r#"{"Audio":{"MasterVolume":77},"Video":{}}"#, "20"),
            ("mupen64plus", "OnScreenDisplay", "[Core]\nOnScreenDisplay = True\n", "False"),
            ("melonds", "Filter", "[Screen]\nFilter = true # keep\n", "false"),
            ("snes9x", "FrameRate", "[Display]\nFrameRate = OFF # test\n", "ON"),
        ] {
            let definition = row(preset, key);
            let path = root.join(&definition.file);
            fs::write(&path, initial).unwrap();
            change(&path, definition, Some(changed)).unwrap();
            let saved = load_config(&path).unwrap();
            let (current, _) = config_for_row(&path, &saved, definition).unwrap();
            assert_eq!(current.as_deref(), Some(changed), "{preset}");
            assert!(active(&saved.edits, definition, current.as_deref()).is_some());
            change(&path, definition, None).unwrap();
            assert_eq!(fs::read_to_string(path).unwrap(), initial, "{preset}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_preferences_do_not_guess_duplicate_keys_or_override_mame_video() {
        assert!(space_range("sound 1\nsound 0\n", "sound").is_err());
        assert!(json_range(r#"{"Audio":{"MasterVolume":0,"MasterVolume":40}}"#, row("mesen", "MasterVolume")).is_none());
        let dir = std::env::temp_dir().join(format!("aster-native-mame-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("mame.ini");
        change(&path, row("mame", "keepaspect"), Some("0")).unwrap();
        assert!(mame_preferences_only(&path));
        fs::write(&path, format!("{MAME_HEADER}\nkeepaspect 0\nvideo gdi\n")).unwrap();
        assert!(!mame_preferences_only(&path));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn native_codecs_edit_only_the_requested_setting() {
        for (preset, key, initial, changed, other) in [
            ("pcsx2", "upscale_multiplier", "[EmuCore/GS]\r\nupscale_multiplier=1\r\nRenderer=12\r\n", "3", "Renderer=12"),
            ("eden", "resolution_setup", "[Renderer]\nresolution_setup=2\nOther=6\n", "3", "Other=6"),
            ("retroarch", "video_smooth", "video_smooth = \"false\"\nvideo_driver = \"vulkan\"\n", "true", "video_driver = \"vulkan\""),
            ("mame", "keepaspect", "keepaspect   1    # keep\nvideo auto\n", "0", "    # keep\nvideo auto"),
            ("mednafen", "sound.volume", "sound.volume 100\r\nsound 1\r\n", "65", "sound 1"),
            ("mgba", "audioSync", "[ports.qt]\naudioSync=1\n[ports.sdl]\naudioSync=1\n", "0", "[ports.sdl]\naudioSync=1"),
            ("mesen", "MasterVolume", r#"{"Audio":{"MasterVolume":95},"Video":{"Brightness":2}}"#, "20", r#""Brightness":2"#),
            ("mupen64plus", "OnScreenDisplay", "[Core]\nOnScreenDisplay = True\nVersion = 1.01\n", "False", "Version = 1.01"),
            ("melonds", "Filter", "[Screen]\nFilter = true # keep\n", "false", "# keep"),
            ("snes9x", "Stretch:IntegerScaling", "[Display\\Win]\nStretch:IntegerScaling = FALSE # keep\n", "TRUE", "# keep"),
            ("retroarch", "dosbox_pure_mouse_speed_factor", "dosbox_pure_mouse_speed_factor = \"1.0\"\n# keep\n", "1.5", "# keep"),
            ("retroarch", "scummvm_analog_deadzone", "scummvm_analog_deadzone = \"15\"\n# keep\n", "20", "# keep"),
            ("retroarch", "fbneo-hiscores", "fbneo-hiscores = \"enabled\"\n# keep\n", "disabled", "# keep"),
            ("retroarch", "genesis_plus_gx_cd_latency", "genesis_plus_gx_cd_latency = \"enabled\"\n# keep\n", "disabled", "# keep"),
            ("xbased", "aspect", "# keep\naspect=auto\nscale=2\n", "16:9", "scale=2"),
            ("rpcs3", "Resolution Scale", "Video:\n  Resolution Scale: 100 # keep\nAudio:\n  Other: 5\n", "200", "Other: 5"),
            ("cemu", "FPS", "<content><Graphic/><Audio><TVVolume>20</TVVolume></Audio></content>", "true", "<TVVolume>20</TVVolume>"),
        ] {
            let row = row(preset, key);
            let mut text = initial.to_owned();
            let before = read_raw(initial, row).unwrap();
            let raw = typed_value(row, changed, before.as_deref());
            replace_scalar(&mut text, row, Some(&raw)).unwrap();
            assert_eq!(display(&read_raw(&text, row).unwrap().unwrap()), changed, "{preset}");
            assert!(text.contains(other), "{preset}: {text}");
            replace_scalar(&mut text, row, before.as_deref()).unwrap();
            assert_eq!(read_raw(&text, row).unwrap(), before, "{preset}");
        }
    }

    #[test]
    fn asters_defaults_skip_what_the_player_chose_or_already_received() {
        let row = row("cemu", "ShaderCompiling");
        assert_eq!(row.aster.as_deref(), Some("false"));
        let text = "<content><Graphic><Notification><ShaderCompiling>true</ShaderCompiling></Notification></Graphic></content>";
        let none = BTreeMap::new();
        assert_eq!(pending_defaults(&[row], text, &Edits::new(), &none).len(), 1);
        let chosen: Edits = [(row.id(), Edit { previous: None, previous_default: None, applied: "true".into() })].into();
        assert!(pending_defaults(&[row], text, &chosen, &none).is_empty());
        let given: BTreeMap<_, _> = [(row.id(), "false".to_owned())].into();
        assert!(pending_defaults(&[row], text, &Edits::new(), &given).is_empty());
    }

    #[test]
    fn xbased_video_flags_are_separate_settings_of_one_value() {
        let (wide, hd, interlaced) = (row("xbased", "video#10000"), row("xbased", "video#20000"), row("xbased", "video#40000"));
        let before = "# mine\ngamedir=D:\\Xbox\nscale=2\n";
        let mut text = before.to_owned();
        assert_eq!(read_raw(&text, wide).unwrap(), None);
        replace_scalar(&mut text, wide, Some("1")).unwrap();
        replace_scalar(&mut text, hd, Some("1")).unwrap();
        assert_eq!(text, format!("{before}video=0xb0000\n"));
        replace_scalar(&mut text, interlaced, Some("1")).unwrap();
        assert_eq!(read_raw(&text, interlaced).unwrap().as_deref(), Some("1"));
        assert_eq!(read_raw(&text, wide).unwrap().as_deref(), Some("1"));
        for row in [wide, hd, interlaced] { replace_scalar(&mut text, row, None).unwrap(); }
        assert_eq!(text, before);
        // Without the mark xbased would drop the choice at its next start.
        replace_scalar(&mut text, row("xbased", "shaders"), Some("async")).unwrap();
        assert_eq!(text, format!("{before}shaders.reset=6\nshaders=async\n"));
    }

    #[test]
    fn a_new_profile_takes_back_only_what_it_decides() {
        let part = |crt: &str, audio: &str| -> BTreeMap<String, String> {
            [("graphics", "8"), ("widescreen", "true"), ("crt", crt), ("audio", audio)]
                .into_iter().map(|(name, value)| (name.to_owned(), value.to_owned())).collect()
        };
        assert_eq!(changed_by_profile(&BTreeMap::new(), &part("false", "a")).len(), 8);
        assert_eq!(changed_by_profile(&part("false", "a"), &part("true", "a")), ["crt"]);
        assert_eq!(changed_by_profile(&part("false", "a"), &part("false", "b")), ["audio"]);
        assert!(changed_by_profile(&part("false", "a"), &part("false", "a")).is_empty());
        for (_, keys) in XBASED_PROFILE { for key in keys { row("xbased", key); } }
    }

    #[test]
    fn duplicate_or_external_configuration_is_not_modified() {
        let xml = row("cemu", "FPS");
        let mut text = "<content><Graphic><Overlay><FPS>true</FPS><FPS>false</FPS></Overlay></Graphic></content>".to_owned();
        assert!(replace_scalar(&mut text, xml, Some("true")).is_none());
        let flat = row("retroarch", "video_smooth");
        let mut text = "#include \"preset.cfg\"\nvideo_smooth = \"false\"\n".to_owned();
        assert!(replace_scalar(&mut text, flat, Some("\"true\"")).is_none());
    }
}
