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

pub(super) fn lock_launch() -> Result<std::sync::MutexGuard<'static, ()>, &'static str> {
    CONFIGURATION.lock().map_err(|_| READ_ERROR)
}

#[derive(Default)]
pub(crate) struct Overrides(BTreeMap<String, String>);

impl Overrides {
    pub(super) fn has(&self, section: &str, key: &str) -> bool {
        self.0.contains_key(&format!("{section}|{key}"))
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
            ("azahar" | "eden", _) => Format::Qt,
            (_, Some("toml")) => Format::Toml,
            (_, Some("xml")) => Format::Xml,
            (_, Some("yml")) => Format::Yaml,
            _ => Format::Ini,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format { Ini, Qt, Flat, Toml, Xml, Yaml }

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
        "xemu" => super::xemu_video::native_configuration(args()),
        "xenia" => super::xenia_config_from_cli(args()),
        "rpcs3" => profile.arguments.iter().any(|arg| arg.split('=').next() == Some("--config")),
        _ => false,
    };
    if redirected { return None; }
    let portable = match profile.preset.as_str() {
        "dolphin" | "pcsx2" | "duckstation" => root.join("portable.txt").is_file(),
        "xemu" | "xenia" => root.join("portable.txt").is_file(),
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

fn table<'a>(mut table: &'a dyn TableLike, section: &str) -> Option<&'a dyn TableLike> {
    for name in section.split('.').filter(|name| !name.is_empty()) {
        table = table.get(name)?.as_table_like()?;
    }
    Some(table)
}

fn read_raw(text: &str, row: &Definition) -> Result<Option<String>, &'static str> {
    Ok(match row.format() {
        Format::Qt | Format::Ini => emulator_ini::optional_windows_value(text, &row.section, &row.key)
            .ok_or(READ_ERROR)?.map(str::to_owned),
        Format::Xml | Format::Yaml | Format::Flat => scalar_range(text, row.format(), &row.section, &row.key)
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
    match row.format() {
        Format::Ini | Format::Qt => match value {
            Some(value) => emulator_ini::set_or_add_windows(text, &row.section, &row.key, value),
            None => emulator_ini::clear_windows(text, &row.section, &row.key),
        },
        Format::Xml => xml_change(text, row, value),
        Format::Flat | Format::Yaml => {
            if row.format() == Format::Flat && text.lines().any(|line| line.trim_start().starts_with("#include")) { return None; }
            match (scalar_range(text, row.format(), &row.section, &row.key), value) {
                (Some(range), Some(value)) => text.replace_range(range, value),
                (Some(range), None) if row.format() == Format::Flat => {
                    let start = text[..range.start].rfind('\n').map_or(0, |index| index + 1);
                    let end = text[range.end..].find('\n').map_or(text.len(), |index| range.end + index + 1);
                    text.replace_range(start..end, "");
                }
                (None, Some(value)) if row.format() == Format::Flat => {
                    if text.lines().any(|line| line.split_once('=').is_some_and(|(key, _)| key.trim() == row.key)) { return None; }
                    if !text.is_empty() && !text.ends_with('\n') { text.push('\n'); }
                    text.push_str(&format!("{} = {value}\n", row.key));
                }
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
                table = crate::emulator_bios::table_at(table, part).ok()?;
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
    let mut files = BTreeMap::new();
    let result: Vec<_> = definitions().iter().filter(|row| row.preset == profile.preset && core_available(&root, row)).filter_map(|row| {
        let path = root.join(&row.file);
        if core_folder_missing(&root, row) {
            return Some(NativeRow { id: row.id(), label: &row.label, group: &row.group, options: &row.options, selected: None,
                effective: row.fallback.clone(), general: false, folder: row.folder, core: row.core.as_deref() });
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
        let layout = super::emulator_audio::selected(settings, profile)?;
        if !super::emulator_audio::supported(profile).contains(&layout) { return None; }
        return Some(match (row.preset.as_str(), row.key.as_str(), layout) {
            ("pcsx2", "ExpansionMode", Stereo) => "Disabled",
            ("pcsx2", "ExpansionMode", Surround51) => "Surround51",
            ("pcsx2", "ExpansionMode", Surround71) => "Surround71",
            ("rpcs3", "Audio Format", Stereo) => "Stereo",
            ("rpcs3", "Audio Format", Surround51) => "Surround 5.1",
            ("rpcs3", "Audio Format", Surround71) => "Surround 7.1",
            ("cemu", "TVChannels", Stereo) => "1",
            ("cemu", "TVChannels", Surround51) => "2",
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
        let row = definitions().iter().find(|row| row.preset == profile.preset && row.id() == key).ok_or(WRITE_ERROR)?;
        if !core_available(&root, row) { return Err(WRITE_ERROR); }
        if core_folder_missing(&root, row) {
            let folder = root.join(&row.file);
            let folder = folder.parent().ok_or(WRITE_ERROR)?;
            if !root.ancestors().all(rom_discovery::plain_path) { return Err(WRITE_ERROR); }
            fs::create_dir_all(folder).map_err(|_| WRITE_ERROR)?;
        }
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
        for row in definitions().iter().filter(|row| row.preset == profile.preset && !row.folder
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

/// Only entries still present in the native file can supersede an Aster-generated launch option.
pub(super) fn overrides(profile: &Profile, binary: &Path) -> Overrides {
    let Some(root) = root(profile, binary) else { return Overrides::default(); };
    let mut files = BTreeMap::new();
    Overrides(definitions().iter().filter(|row| row.preset == profile.preset).filter_map(|row| {
        let path = root.join(&row.file);
        if !journal(&path).is_file() { return None; }
        let loaded = files.entry(path.clone()).or_insert_with(|| load_config(&path)).as_ref().ok()?;
        let (stored, _) = config_for_row(&path, loaded, row).ok()?;
        let value = display(&active(&loaded.edits, row, stored.as_deref())?.applied);
        Some((format!("{}|{}", row.section, row.key), value))
    }).collect())
}

// ───── Settings of one game ─────
// Andrea, 14 Dec: «Per ogni gioco emulato… una nuova tab… Emulazione… Ogni impostazione in questa pagina si
// applica solo a questo gioco», where the emulator has a configuration per game. PCSX2, DuckStation and Dolphin
// read a small ini per game on top of the global one, so a choice is one key written there. RPCS3 reads a custom
// configuration per game, which Aster already writes before each launch from RPCS3's database
// (`rpcs3_database::apply`): there the choices are kept beside it and laid over the database's at launch.
// PPSSPP is left out: its per-game file replaces the global values instead of sitting on top of them.
const GAME_UNAVAILABLE: &str = "This game cannot have its own emulator settings";
const GAME_OWN_CONFIG: &str = "This game already has a custom configuration made in RPCS3";

#[derive(Deserialize, Serialize, Default)]
struct GameChoice {
    section: String,
    key: String,
    raw: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous: Option<String>,
}

#[derive(Deserialize, Serialize, Default)]
struct GameChoices { values: BTreeMap<String, GameChoice> }

struct GameConfig { path: PathBuf, yaml: bool }

impl GameConfig {
    fn choices_file(&self) -> PathBuf { crate::rpcs3_database::game_choices_file(&self.path) }
    fn choices(&self) -> Result<(Option<String>, GameChoices), &'static str> {
        let text = read_firmware_config(&self.choices_file(), READ_ERROR)?;
        let choices = text.as_deref().map(serde_json::from_str).transpose().map_err(|_| READ_ERROR)?.unwrap_or_default();
        Ok((text, choices))
    }
}

/// The section a setting has in the game's own file, when the emulator reads it from there.
fn game_section(row: &Definition) -> Option<String> {
    if row.folder || row.core.is_some() { return None; }
    Some(match (row.preset.as_str(), row.file.as_str(), row.section.as_str()) {
        ("pcsx2", _, "EmuCore/GS" | "EmuCore" | "Framerate" | "SPU2/Output") => row.section.clone(),
        ("duckstation", _, "GPU" | "Display" | "Main" | "Audio" | "Console" | "BIOS") => row.section.clone(),
        ("dolphin", "User/Config/Dolphin.ini", "Core" | "DSP") => row.section.clone(),
        ("dolphin", "User/Config/GFX.ini", section) => format!("Video_{section}"),
        ("rpcs3", "portable/config/config.yml", _) => row.section.clone(),
        _ => return None,
    })
}

fn game_config(profile: &Profile, root: &Path, rom: &Path) -> Result<GameConfig, &'static str> {
    let folder = |file: &str| -> Result<PathBuf, &'static str> {
        let text = read_firmware_config(&root.join(file), READ_ERROR)?.unwrap_or_default();
        let name = emulator_ini::value(&text, "Folders", "GameSettings").map(str::trim).filter(|name| !name.is_empty())
            .unwrap_or("gamesettings").to_owned();
        Ok(root.join(name))
    };
    let (path, yaml) = match profile.preset.as_str() {
        "pcsx2" => {
            let (serial, crc) = crate::rom_signatures::verified_pcsx2_identity(rom).ok_or(GAME_UNAVAILABLE)?;
            let folder = folder("inis/PCSX2.ini")?;
            let path = folder.join(format!("{serial}_{crc:08X}.ini"));
            let older = folder.join(format!("{crc:08X}.ini"));
            (if !path.exists() && older.is_file() { older } else { path }, false)
        }
        "duckstation" => {
            let serial = crate::rom_signatures::verified_ps1_disc_id(rom).ok_or(GAME_UNAVAILABLE)?;
            (folder("settings.ini")?.join(format!("{serial}.ini")), false)
        }
        "dolphin" => {
            let (id, revision) = crate::rom_signatures::verified_dolphin_disc(rom).ok_or(GAME_UNAVAILABLE)?;
            (root.join("User/GameSettings").join(format!("{id}r{revision}.ini")), false)
        }
        "rpcs3" => {
            let serial = crate::rpcs3_database::serial(rom).ok_or(GAME_UNAVAILABLE)?;
            (root.join("portable/config/custom_configs").join(format!("config_{serial}.yml")), true)
        }
        _ => return Err(GAME_UNAVAILABLE),
    };
    let plain = path.ancestors().skip(1).filter(|folder| folder.exists()).all(rom_discovery::plain_path);
    let file = match fs::symlink_metadata(&path) {
        Ok(meta) => meta.is_file() && rom_discovery::plain_path(&path),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    };
    if !plain || !file { return Err(GAME_UNAVAILABLE); }
    if yaml && read_firmware_config(&path, READ_ERROR)?.is_some_and(|text| !text.starts_with(crate::rpcs3_database::MARK)) {
        return Err(GAME_OWN_CONFIG);
    }
    Ok(GameConfig { path, yaml })
}

fn game_rows(profile: &Profile, settings: &Settings, rom: &Path) -> Result<Vec<NativeRow>, &'static str> {
    let binary = crate::library::real_path(&profile.executable);
    let root = root(profile, Path::new(&binary)).ok_or(UNAVAILABLE)?;
    let config = game_config(profile, &root, rom)?;
    let (_, choices) = config.choices()?;
    let text = if config.yaml { None } else { read_firmware_config(&config.path, READ_ERROR)? };
    let result: Vec<_> = rows(profile, settings)?.into_iter().filter_map(|mut native| {
        let row = definitions().iter().find(|row| row.preset == profile.preset && row.id() == native.id)?;
        let section = game_section(row)?;
        let stored = text.as_deref().and_then(|text| emulator_ini::optional_windows_value(text, &section, &row.key).flatten())
            .map(display);
        native.selected = choices.values.get(&native.id).map(|choice| display(&choice.raw))
            .filter(|value| config.yaml || stored.as_ref() == Some(value));
        // A value the player wrote in the emulator's own per-game page is shown as what the game uses.
        if let Some(value) = native.selected.clone().or(stored) { native.effective = value; }
        native.general = false;
        Some(native)
    }).collect();
    if result.is_empty() { return Err(GAME_UNAVAILABLE); }
    Ok(result)
}

fn game_change(profile: &Profile, root: &Path, rom: &Path, key: &str, value: Option<&str>) -> Result<(), &'static str> {
    let config = game_config(profile, root, rom)?;
    let row = definitions().iter().find(|row| row.preset == profile.preset && row.id() == key).ok_or(WRITE_ERROR)?;
    let section = game_section(row).ok_or(WRITE_ERROR)?;
    if value.is_some_and(|value| !row.options.iter().any(|(id, _)| id == value)) { return Err(WRITE_ERROR); }
    let (stored, mut choices) = config.choices()?;
    let folder = config.path.parent().ok_or(WRITE_ERROR)?;
    if !folder.exists() { fs::create_dir_all(folder).map_err(|_| WRITE_ERROR)?; }
    if !folder.is_dir() || !rom_discovery::plain_path(folder) { return Err(WRITE_ERROR); }
    let old = choices.values.remove(key);
    if config.yaml {
        if let Some(value) = value {
            choices.values.insert(key.to_owned(), GameChoice { section, key: row.key.clone(), raw: value.to_owned(), previous: None });
        }
    } else {
        let original = read_firmware_config(&config.path, READ_ERROR)?;
        let mut text = original.clone().unwrap_or_default();
        let current = emulator_ini::optional_windows_value(&text, &section, &row.key).ok_or(READ_ERROR)?.map(str::to_owned);
        let owned = old.as_ref().is_some_and(|choice| current.as_deref().is_some_and(|value| display(value) == display(&choice.raw)));
        let before = if owned { old.and_then(|choice| choice.previous) } else { current.clone() };
        match value {
            Some(value) => {
                emulator_ini::set_or_add_windows(&mut text, &section, &row.key, value).ok_or(WRITE_ERROR)?;
                choices.values.insert(key.to_owned(), GameChoice { section, key: row.key.clone(), raw: value.to_owned(), previous: before });
            }
            // A value changed since inside the emulator is the player's: it stays.
            None if owned => match before {
                Some(before) => emulator_ini::set_or_add_windows(&mut text, &section, &row.key, &before),
                None => emulator_ini::clear_windows(&mut text, &section, &row.key),
            }.ok_or(WRITE_ERROR)?,
            None => {}
        }
        write_emulator_config(&config.path, original.as_deref(), &text, WRITE_ERROR)?;
    }
    let next = serde_json::to_string_pretty(&choices).map_err(|_| WRITE_ERROR)?;
    write_emulator_config(&config.choices_file(), stored.as_deref(), &next, WRITE_ERROR)?;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GameSettings { profile: String, rows: Vec<NativeRow> }

fn game_subject(state: &AppState, game: &str) -> Result<(Profile, Settings, PathBuf), &'static str> {
    let user = state.user.lock().unwrap();
    let title = super::emulated_title(&user, game).ok_or(GAME_UNAVAILABLE)?;
    let profiles = saved_profiles(&user.settings);
    let profile = super::game_profile(title, &profiles).ok_or(GAME_UNAVAILABLE)?.clone();
    let rom = PathBuf::from(title.rom_path.as_ref().ok_or(GAME_UNAVAILABLE)?);
    Ok((profile, user.settings.clone(), rom))
}

#[tauri::command]
pub(crate) async fn emulator_game_settings(state: tauri::State<'_, AppState>, game: String) -> Result<GameSettings, String> {
    let (profile, settings, rom) = game_subject(&state, &game)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = CONFIGURATION.lock().map_err(|_| READ_ERROR)?;
        Ok(GameSettings { rows: game_rows(&profile, &settings, &rom)?, profile: profile.id })
    }).await.map_err(|_| READ_ERROR)?.map_err(str::to_owned)
}

/// One setting of one game (`key` set), or with no key every choice made for the game taken back: «Utilizza le
/// impostazioni globali dell'emulatore».
#[tauri::command]
pub(crate) async fn save_emulator_game_setting(
    state: tauri::State<'_, AppState>, game: String, key: Option<String>, value: Option<String>,
) -> Result<GameSettings, String> {
    let (profile, settings, rom) = game_subject(&state, &game)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = CONFIGURATION.lock().map_err(|_| WRITE_ERROR)?;
        let binary = crate::library::real_path(&profile.executable);
        let binary = Path::new(&binary);
        let root = root(&profile, binary).ok_or(UNAVAILABLE)?;
        if super::managed_binary_running(binary).map_err(|_| WRITE_ERROR)? {
            return Err("Close the emulator before changing its settings");
        }
        match key {
            Some(key) => game_change(&profile, &root, &rom, &key, value.as_deref())?,
            None => {
                let (_, choices) = game_config(&profile, &root, &rom)?.choices()?;
                for key in choices.values.keys() { game_change(&profile, &root, &rom, key, None)?; }
                crate::log::info(&format!("emulator settings: the game's own {} settings removed", profile.preset));
            }
        }
        Ok(GameSettings { rows: game_rows(&profile, &settings, &rom)?, profile: profile.id })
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
        assert_eq!(presets.len(), 13);
    }

    #[test]
    fn native_codecs_edit_only_the_requested_setting() {
        for (preset, key, initial, changed, other) in [
            ("pcsx2", "upscale_multiplier", "[EmuCore/GS]\r\nupscale_multiplier=1\r\nRenderer=12\r\n", "3", "Renderer=12"),
            ("eden", "resolution_setup", "[Renderer]\nresolution_setup=2\nOther=6\n", "3", "Other=6"),
            ("retroarch", "video_smooth", "video_smooth = \"false\"\nvideo_driver = \"vulkan\"\n", "true", "video_driver = \"vulkan\""),
            ("xemu", "aspect_ratio", "[display.ui]\naspect_ratio = 'auto' # keep\nother = 3\n", "16x9", "other = 3"),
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
    fn duplicate_or_external_configuration_is_not_modified() {
        let xml = row("cemu", "FPS");
        let mut text = "<content><Graphic><Overlay><FPS>true</FPS><FPS>false</FPS></Overlay></Graphic></content>".to_owned();
        assert!(replace_scalar(&mut text, xml, Some("true")).is_none());
        let flat = row("retroarch", "video_smooth");
        let mut text = "#include \"preset.cfg\"\nvideo_smooth = \"false\"\n".to_owned();
        assert!(replace_scalar(&mut text, flat, Some("\"true\"")).is_none());
    }
}