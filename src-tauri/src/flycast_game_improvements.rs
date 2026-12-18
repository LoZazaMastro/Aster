use super::{emulator_ini, read_optional, Compatibility, Improvement, READ, UNAVAILABLE, WRITE};
use crate::emulator_bios::store_firmware_config;
use crate::emulators::emulation_textures::{emulated_title, game_profile, ppsspp, saved_profiles};
use crate::rom_signatures::{verified_dreamcast_disc_id, DreamcastDiscId};
use crate::store::AppState;
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

const PACKAGE_V27: &str = "7edf489ba6b3053703a18ce8233767eb71a2d89e4bda0421b312c2167a739161";
const WIDESCREEN: &str = "rend.WidescreenGameHacks";
const PER_GAME_WIDESCREEN: &str = "config.rend.WidescreenGameHacks";
const WIDESCREEN_ID: &str = "flycast:widescreen";
const RAM_BYTES: u32 = 16 * 1024 * 1024;
const MAX_CODES: u32 = 4096;

pub(super) struct Target {
    pub(super) binary: PathBuf,
    root: PathBuf,
    rom: PathBuf,
}

pub(super) fn target(app: &AppHandle, id: &str) -> Option<Target> {
    let state = app.state::<AppState>();
    let user = state.user.lock().ok()?;
    let game = emulated_title(&user, id)?;
    let profiles = saved_profiles(&user.settings);
    let profile = game_profile(game, &profiles)?;
    if profile.preset != "flycast" { return None; }
    let binary = PathBuf::from(&profile.executable);
    if !crate::emulators::managed_emulator(&binary, "flycast", "flycast.exe", ".aster-package") {
        return None;
    }
    let rom = PathBuf::from(game.rom_path.as_ref()?);
    let launch = profile.launch_arguments(&rom);
    let extra = crate::launch_arguments::parse(crate::launch_arguments::configured_text(&user.settings, id)).ok()?;
    if launch.iter().map(String::as_str).chain(extra.iter().filter_map(|arg| arg.to_str()))
        .any(|arg| arg.split_once(':').and_then(|(section, entry)|
            entry.split_once('=').map(|(key, _)| (section, key)))
            .is_some_and(|(section, key)| section.eq_ignore_ascii_case("cheats")
                || key.eq_ignore_ascii_case("Dreamcast.CheatPath")
                || key.eq_ignore_ascii_case(WIDESCREEN)
                || key.eq_ignore_ascii_case(PER_GAME_WIDESCREEN))) {
        return None;
    }
    let root = binary.canonicalize().ok()?.parent()?.to_owned();
    Some(Target { binary, root, rom })
}

fn native_widescreen(disc: &DreamcastDiscId) -> bool {
    // Flycast disables the patch for Shenmue II's fourth disc.
    if matches!(disc.product.as_str(), "HDR-0164" | "MK-5118450") && disc.disc_number == *b"4/4  " {
        return false;
    }
    // Product numbers and optional qualifiers from Flycast v2.7's Dreamcast
    // capabilities, without any memory addresses or patch instructions.
    include_str!("flycast-widescreen-v27.tsv").lines().filter_map(|line| line.split_once('\t'))
        .filter(|(product, _)| *product == disc.product)
        .any(|(_, qualifier)| qualifier.is_empty() || [
            disc.area.as_slice(), disc.version.as_slice(), disc.title.as_slice(),
        ].into_iter().any(|field| {
            let qualifier = qualifier.as_bytes();
            if qualifier.len() >= field.len() {
                qualifier.starts_with(field)
            } else {
                field.starts_with(qualifier) && field[qualifier.len()] == 0
            }
        }))
}

fn bool_setting(value: &str) -> bool {
    ["yes", "true", "on", "1"].iter().any(|name| value.eq_ignore_ascii_case(name))
}

fn full_path(root: &Path, path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    if path.as_os_str().is_empty() || path.components().any(|part| {
        use std::path::Component;
        matches!(part, Component::ParentDir) || (!path.is_absolute() && matches!(part, Component::Prefix(_) | Component::RootDir))
    }) {
        return None;
    }
    let path = root.join(path);
    (path.is_absolute() && ppsspp::safe_path(&path)).then_some(path)
}

/// Flycast stretches its native patch from a 4:3 projection to 16:9.
/// Aster's generic wide projection must stay off while that patch is in use.
pub(crate) fn launch_uses_native_widescreen(binary: &Path, rom: &Path) -> bool {
    let Some(root) = binary.parent() else { return false; };
    let Some(cfg) = read_optional(&root.join("emu.cfg")).ok().flatten().filter(|cfg| cfg.contains(WIDESCREEN)) else { return false; };
    if hardcore_blocks_patches(&cfg) { return false; }
    let Some(disc) = verified_dreamcast_disc_id(rom) else { return false; };
    native_widescreen(&disc)
        && read_optional(&root.join(".aster-package")).ok().flatten().is_some_and(|mark| mark.trim() == PACKAGE_V27)
        && widescreen_enabled(&cfg, &disc).unwrap_or_default()
}

/// The game’s patch and cheat rows as they stand before a launch.
pub(super) fn launch_rows(binary: &Path, rom: &Path) -> Option<Vec<Improvement>> {
    let root = binary.canonicalize().ok()?.parent()?.to_owned();
    Target { binary: binary.to_owned(), root, rom: rom.to_owned() }.rows().ok()
}

fn hardcore_blocks_patches(cfg: &str) -> bool {
    let active = |section, key| emulator_ini::optional_exact_value(cfg, section, key)
        .flatten().map(unquote).is_some_and(bool_setting);
    active("achievements", "Enabled") && active("achievements", "HardcoreMode") && !active("network", "GGPO")
}

fn widescreen_enabled(cfg: &str, disc: &DreamcastDiscId) -> Result<bool, String> {
    Ok(emulator_ini::optional_exact_value(cfg, &disc.product, PER_GAME_WIDESCREEN).ok_or(READ)?
        .or(emulator_ini::optional_exact_value(cfg, "config", WIDESCREEN).ok_or(READ)?)
        .map(unquote).is_some_and(bool_setting))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(area: &[u8; 8]) -> DreamcastDiscId {
        DreamcastDiscId { product: "MK-51035".into(), disc_number: *b"1/1  ", area: *area,
            version: *b"V1.000", title: [0; 128] }
    }

    #[test]
    fn built_in_patch_honors_the_native_discriminator_and_game_override() {
        let us = identity(b" U      ");
        assert!(native_widescreen(&us));
        assert!(!native_widescreen(&identity(b"J       ")));
        assert!(widescreen_enabled("[config]\nrend.WidescreenGameHacks = yes\n", &us).unwrap());
        assert!(!widescreen_enabled(
            "[config]\nrend.WidescreenGameHacks = yes\n[MK-51035]\nconfig.rend.WidescreenGameHacks = no\n", &us
        ).unwrap());
        let hardcore = "[achievements]\nEnabled = yes\nHardcoreMode = true\n";
        assert!(hardcore_blocks_patches(hardcore));
        assert!(!hardcore_blocks_patches(&format!("{hardcore}[network]\nGGPO = yes\n")));
        assert!(!hardcore_blocks_patches("[achievements]\nEnabled = no\nHardcoreMode = true\n"));
    }

    #[test]
    fn flycast_needs_a_native_instruction_and_toggles_only_its_enable_value() {
        let native = "\u{feff}cheats = 2\r\n; local comment\r\ncheat0_desc = \"First\"\r\ncheat0_cheat_type = 1\r\ncheat0_address = 0xff\r\ncheat0_enable = false\r\ncheat1_desc = Code only\r\ncheat1_code = code\r\n";
        let rows = native_codes(native).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].row.enabled);
        let changed = set_code_enabled(native, &rows[0], true).unwrap();
        assert_eq!(changed, native.replace("cheat0_enable = false", "cheat0_enable = true"));
        let read_back = native_codes(&changed).unwrap();
        assert!(read_back[0].row.enabled);
        assert_eq!(read_back[0].row.id, rows[0].row.id);
        assert_ne!(native_codes(&changed.replace("0xff", "0xfe")).unwrap()[0].row.id, rows[0].row.id);
    }

    #[test]
    fn relative_cheat_paths_cannot_escape_the_active_root() {
        let root = Path::new("C:/Aster/Emulators/flycast");
        assert_eq!(full_path(root, "data/test.cht"), Some(root.join("data/test.cht")));
        assert_eq!(full_path(root, "../other.cht"), None);
        assert_eq!(full_path(root, "/other.cht"), None);
        assert_eq!(full_path(root, "C:other.cht"), None);
    }
}

fn bound_cheat_file(target: &Target, cfg: &str, disc: &DreamcastDiscId) -> Result<Option<PathBuf>, String> {
    let declared = emulator_ini::optional_exact_value(cfg, "cheats", &disc.product).ok_or(READ)?;
    if let Some(path) = declared.map(unquote).filter(|path| !path.is_empty()) {
        return Ok(full_path(&target.root, path).filter(|file| file.is_file()
            && file.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("cht") || ext.eq_ignore_ascii_case("txt"))));
    }
    let configured = emulator_ini::optional_exact_value(cfg, "config", "Dreamcast.CheatPath").ok_or(READ)?;
    let Some(paths) = configured else { return Ok(None); };
    let Some(name) = target.rom.file_name().and_then(|name| name.to_str()) else { return Ok(None); };
    // Flycast serializes a list as paths separated by semicolons. A single
    // unambiguous directory is used here, leaving quoted/multi-directory lists
    // to Flycast's own association until it has written [cheats].
    if paths.contains([';', '"']) { return Ok(None); }
    let Some(root) = full_path(&target.root, paths) else { return Ok(None); };
    Ok(["cht", "txt"].iter().map(|ext| root.join(format!("{name}.{ext}")))
        .find(|file| ppsspp::safe_path(file) && file.is_file()))
}

fn unquote(value: &str) -> &str {
    value.strip_prefix('"').and_then(|value| value.strip_suffix('"')).unwrap_or(value)
}

struct NativeField<'a> {
    value: &'a str,
    span: std::ops::Range<usize>,
}

/// Flycast's native .cht fields are in the unnamed INI section.
fn native_fields(source: &str) -> Option<BTreeMap<&str, NativeField<'_>>> {
    let mut fields = BTreeMap::new();
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let entry = line.trim_start_matches('\u{feff}').trim_start();
        if entry.starts_with('[') { break; }
        if !entry.starts_with([';', '#']) {
            if let Some((key, raw)) = entry.split_once('=') {
                let trimmed = raw.trim();
                let start = offset + line.len() - raw.len() + (raw.len() - raw.trim_start().len());
                if fields.insert(key.trim_end(), NativeField {
                    value: unquote(trimmed),
                    span: start..start + trimmed.len(),
                }).is_some() {
                    return None;
                }
            }
        }
        offset += line.len();
    }
    Some(fields)
}

fn parse_int(value: &str) -> Option<u32> {
    if let Some(hex) = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        value.parse().ok()
    }
}

struct NativeCode {
    index: u32,
    row: Improvement,
}

fn native_codes(source: &str) -> Option<Vec<NativeCode>> {
    let fields = native_fields(source)?;
    let count = fields.get("cheats").map(|field| parse_int(field.value)).unwrap_or(Some(0))?;
    if count > MAX_CODES { return None; }
    let mut rows = Vec::new();
    for index in 0..if count == 0 { MAX_CODES } else { count } {
        let prefix = format!("cheat{index}_");
        let entry = |key| fields.get(format!("{prefix}{key}").as_str()).map(|field| field.value);
        let address = entry("address").and_then(parse_int);
        if count == 0 && address.is_none() { break; }
        if address.is_none_or(|address| address >= RAM_BYTES)
            || !entry("cheat_type").and_then(parse_int).is_some_and(|kind| (1..=8).contains(&kind))
            || !entry("memory_search_size").map(parse_int).unwrap_or(Some(0)).is_some_and(|size| size <= 5)
            || !entry("dest_address").map(parse_int).unwrap_or(Some(0)).is_some_and(|address| address < RAM_BYTES) {
            continue;
        }
        let fallback = format!("Cheat {}", index + 1);
        let name = entry("desc").filter(|name| !name.is_empty() && name.len() <= 240
            && !name.chars().any(char::is_control)).unwrap_or(&fallback);
        let mut identity = Sha1::new();
        for (&key, field) in fields.range(prefix.as_str()..) {
            let Some(name) = key.strip_prefix(&prefix) else { break; };
            if name == "enable" { continue; }
            identity.update(key.as_bytes());
            identity.update([0]);
            identity.update(field.value.as_bytes());
            identity.update([0]);
        }
        rows.push(NativeCode { index, row: Improvement {
            id: format!("flycast:cht:{:x}", identity.finalize()), name: name.into(),
            enabled: entry("enable").is_some_and(bool_setting), retro_achievements: Compatibility::Incompatible,
        }});
    }
    Some(rows)
}

fn set_code_enabled(source: &str, spec: &NativeCode, enabled: bool) -> Option<String> {
    let token = if enabled { "true" } else { "false" };
    let key = format!("cheat{}_enable", spec.index);
    let mut next = source.to_owned();
    if let Some(field) = native_fields(source)?.get(key.as_str()) {
        next.replace_range(field.span.clone(), token);
    } else {
        let newline = super::newline(source);
        let prefix = if source.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 };
        next.insert_str(prefix, &format!("{key} = {token}{newline}"));
    }
    Some(next)
}

fn save_existing(path: &Path, original: Option<&str>, next: &str) -> Result<(), String> {
    let mut backup_name = path.file_name().ok_or(WRITE)?.to_os_string();
    backup_name.push(".aster-original");
    if !ppsspp::safe_path(path) || !ppsspp::safe_path(&path.with_file_name(backup_name)) {
        return Err(WRITE.into());
    }
    store_firmware_config(path, original, next, WRITE).map(|_| ()).map_err(str::to_owned)
}

impl Target {
    fn widescreen_available(&self, disc: &DreamcastDiscId) -> bool {
        read_optional(&self.root.join(".aster-package")).ok().flatten().is_some_and(|mark| mark.trim() == PACKAGE_V27)
            && native_widescreen(disc)
    }

    pub(super) fn rows(&self) -> Result<Vec<Improvement>, String> {
        let Some(disc) = verified_dreamcast_disc_id(&self.rom) else { return Ok(Vec::new()); };
        let cfg = read_optional(&self.root.join("emu.cfg"))?.unwrap_or_default();
        let mut rows = Vec::new();
        if self.widescreen_available(&disc) {
            let enabled = widescreen_enabled(&cfg, &disc)?;
            rows.push(Improvement { id: WIDESCREEN_ID.into(), name: "Widescreen Patch".into(),
                enabled, retro_achievements: Compatibility::Incompatible });
        }
        if let Some(path) = bound_cheat_file(self, &cfg, &disc)? {
            let original = read_optional(&path)?.unwrap_or_default();
            if let Some(codes) = native_codes(&original) {
                rows.extend(codes.into_iter().map(|code| code.row));
            }
        }
        Ok(rows)
    }

    pub(super) fn toggle(&self, key: &str, enabled: bool) -> Result<(), String> {
        let disc = verified_dreamcast_disc_id(&self.rom).ok_or(UNAVAILABLE)?;
        let config_path = self.root.join("emu.cfg");
        let original = read_optional(&config_path)?;
        let cfg = original.as_deref().unwrap_or_default();
        if key == WIDESCREEN_ID && self.widescreen_available(&disc) {
            let mut next = cfg.to_owned();
            emulator_ini::set_or_add(&mut next, &disc.product, PER_GAME_WIDESCREEN, if enabled { "yes" } else { "no" })
                .ok_or(WRITE)?;
            return save_existing(&config_path, original.as_deref(), &next);
        }
        let path = bound_cheat_file(self, cfg, &disc)?.ok_or(UNAVAILABLE)?;
        let original = read_optional(&path)?.ok_or(READ)?;
        let codes = native_codes(&original).ok_or(READ)?;
        let code = codes.iter().find(|code| code.row.id == key).ok_or(UNAVAILABLE)?;
        if code.row.enabled == enabled { return Ok(()); }
        let changed = set_code_enabled(&original, code, enabled).ok_or(WRITE)?;
        save_existing(&path, Some(&original), &changed)
    }
}
