use std::fs;
use std::io::ErrorKind;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use super::{display_path, emulator_ini::{optional_windows_value, set_or_add_windows}, managed_binary_running,
    managed_emulator, rom_discovery::plain_path, GraphicsPreset, VideoCleanup};
use crate::emulator_bios::{read_firmware_config, store_firmware_config, write_emulator_config};

const EXE: &str = "PPSSPPWindows64.exe";
const CONFIG_ERROR: &str = "Could not apply the PSP graphics settings";
const INI_SPACE: [char; 4] = [' ', '\t', '\r', '\n'];
const SESSION_DIRECTORY: &str = ".aster-game-graphics";
const SESSION_OWNER: &str = "Aster PPSSPP graphics v1\n";
const EXIT_CONFIRMATION: &str = "AskForExitConfirmationAfterSeconds";
const ACTIVITY_SECTIONS: [&str; 2] = ["Recent", "PlayTime"];
static LAUNCH: Mutex<()> = Mutex::new(());
static CLEANUP: Mutex<()> = Mutex::new(());
static SESSION_ID: AtomicU64 = AtomicU64::new(0);

fn resolution(preset: GraphicsPreset, display: Option<(u32, u32)>) -> u32 {
    if preset == GraphicsPreset::Original {
        return 1;
    }
    display.map_or(1, |(width, height)| (width / 480).min(height / 272).clamp(1, 10))
}

fn configured_scale(
    preset: Option<GraphicsPreset>, display: Option<(u32, u32)>, per_game: bool, profile_scale: Option<u32>,
) -> Option<u32> {
    profile_scale.filter(|scale| !per_game && *scale <= 10).or_else(|| preset.map(|preset| resolution(preset, display)))
}

fn set_graphics_integer(original: &str, setting: &str, value: u32) -> String {
    let mut updated = String::new();
    let mut body = original;
    if let Some(rest) = body.strip_prefix('\u{feff}') {
        updated.push('\u{feff}');
        body = rest;
    }
    let newline = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let value = value.to_string();
    let mut graphics = false;
    let mut insertion = None;
    let mut found = false;
    for line in body.split_inclusive('\n') {
        let parsed = line.strip_prefix('\u{feff}').unwrap_or(line);
        // PPSSPP reads the first matching section and key, case-insensitively.
        if let Some((section, _)) = parsed.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
            graphics = insertion.is_none() && section.eq_ignore_ascii_case("Graphics");
            if graphics {
                insertion = Some(updated.len() + line.len());
            }
        }
        if graphics && !found {
            let content = parsed.trim_end_matches(['\r', '\n']);
            if let Some((key, raw)) = content.split_once('=') {
                if key.trim_matches(INI_SPACE).eq_ignore_ascii_case(setting) {
                    let numeric = raw.trim_start_matches(INI_SPACE);
                    let trimmed = numeric.trim_end_matches(INI_SPACE);
                    let whole_quoted = trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"');
                    let end = if whole_quoted { numeric.len() } else {
                        numeric.bytes().enumerate().find(|&(offset, byte)| byte == b'#' &&
                            (offset == 0 || numeric.as_bytes()[offset - 1] != b'\\')).map_or(numeric.len(), |(offset, _)| offset)
                    };
                    let current = numeric[..end].trim_end_matches(INI_SPACE);
                    let quoted = usize::from(current.len() >= 2 && current.starts_with('"') && current.ends_with('"'));
                    let prefix = content.len() - numeric.len() + (line.len() - parsed.len());
                    updated.push_str(&line[..prefix + quoted]);
                    updated.push_str(&value);
                    updated.push_str(&line[prefix + current.len() - quoted..]);
                    found = true;
                    continue;
                }
            }
        }
        updated.push_str(line);
    }
    if !found {
        if let Some(offset) = insertion.filter(|offset| *offset < updated.len()) {
            updated.insert_str(offset, &format!("{setting} = {value}{newline}"));
        } else {
            if !body.is_empty() && !updated.ends_with('\n') { updated.push_str(newline); }
            if insertion.is_none() { updated.push_str(&format!("[Graphics]{newline}")); }
            updated.push_str(&format!("{setting} = {value}{newline}"));
        }
    }
    updated
}

fn missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

pub(super) fn managed<'a>(binary: &Path, mut args: impl Iterator<Item = &'a str>) -> Option<PathBuf> {
    let managed_root = crate::emulator_portable::directory().join("ppsspp");
    // PPSSPP checks config arguments anywhere in argv before loading its profile.
    let custom = args.any(|arg| matches!(arg.split('=').next(), Some("--config" | "--appendconfig")));
    (!custom && managed_emulator(binary, "ppsspp", EXE, "assets/flash0/font/ltn0.pgf")
        && managed_root.ancestors().all(plain_path) && plain_path(binary)
        && missing(&managed_root.join("installed.txt"))).then_some(managed_root)
}

pub(super) fn prepare(
    binary: &Path, args: &mut Vec<String>, preset: Option<GraphicsPreset>, per_game: bool, display: Option<(u32, u32)>,
    profile: &super::Profile, native: &super::Overrides, game: &[(&str, &str, &str)],
) -> Result<(Option<MutexGuard<'static, ()>>, Option<VideoCleanup>), &'static str> {
    let Some(root) = managed(binary, args.iter().map(String::as_str)) else { return Ok((None, None)); };
    let profile_scale = profile.psp_render_scale.as_ref().and_then(serde_json::Value::as_u64)
        .and_then(|scale| u32::try_from(scale).ok());
    let scale = configured_scale(preset, display, per_game, profile_scale);
    let textures = if per_game { None } else { profile.psp_texture.as_ref() };
    let filter = texture_value(textures, "filter", 1..=4);
    let anisotropy = texture_value(textures, "anisotropy", 0..=4);
    let settings = [("InternalResolution", scale), ("TextureFiltering", filter), ("AnisotropyLevel", anisotropy)]
        .map(|(key, value)| (key, value.filter(|_| !native.has("Graphics", key))));
    let scoped = per_game || filter.is_some() || anisotropy.is_some() || !game.is_empty();
    let guard = LAUNCH.lock().map_err(|_| CONFIG_ERROR)?;
    match managed_binary_running(binary) {
        Ok(false) => {}
        Ok(true) => return Err("Close the running PSP game before starting another one"),
        Err(_) => return Err(CONFIG_ERROR),
    }
    let workspace = root.join("memstick/PSP/SYSTEM").join(SESSION_DIRECTORY);
    clean_sessions(&workspace);
    match update_config(&root, &settings, game, scoped) {
        Ok(Some(file)) => {
            args.insert(0, format!("--config={}", display_path(&file)));
            Ok((Some(guard), Some(Box::new(move || finish_session(&file)))))
        }
        Ok(None) => Ok((Some(guard), None)),
        Err(error) => {
            // An older INI or an unwritable directory can still work in PPSSPP itself.
            crate::log::warn(&format!("ppsspp: {error}"));
            Ok((Some(guard), None))
        }
    }
}

fn texture_value(textures: Option<&serde_json::Value>, key: &str, allowed: std::ops::RangeInclusive<u32>) -> Option<u32> {
    let value = u32::try_from(textures?.get(key)?.as_u64()?).ok()?;
    allowed.contains(&value).then_some(value)
}

fn own_workspace(workspace: &Path) -> bool {
    let marker = workspace.join("owner");
    workspace.ancestors().all(plain_path) && workspace.is_dir() && plain_path(&marker) && marker.is_file()
        && read_firmware_config(&marker, CONFIG_ERROR).is_ok_and(|text| text.as_deref() == Some(SESSION_OWNER))
}

fn remove_session(file: &Path) {
    if file.ancestors().all(plain_path) && file.is_file() {
        let _ = fs::remove_file(file);
    }
}

fn activity_range(contents: &str, name: &str) -> Option<Range<usize>> {
    let mut offset = 0;
    let mut range: Option<Range<usize>> = None;
    for line in contents.split_inclusive('\n') {
        let header = line.strip_prefix('\u{feff}').unwrap_or(line);
        if let Some((section, _)) = header.strip_prefix('[').and_then(|line| line.split_once(']')) {
            if range.is_some() { break; }
            if section.eq_ignore_ascii_case(name) {
                range = Some(offset + line.len() - header.len()..offset + line.len());
            }
        } else if let Some(range) = &mut range {
            // Blank separators between sections belong to the common profile's layout.
            if !line.trim_matches(INI_SPACE).is_empty() {
                range.end = offset + line.len();
            }
        }
        offset += line.len();
    }
    range
}

fn activity<'a>(contents: &'a str, name: &str) -> Option<&'a str> {
    activity_range(contents, name).map(|range| &contents[range])
}

fn merge_activity(file: &Path, baseline: &[Option<String>; ACTIVITY_SECTIONS.len()]) -> Result<(), &'static str> {
    let session = read_firmware_config(file, CONFIG_ERROR)?.ok_or(CONFIG_ERROR)?;
    let parent = file.parent().and_then(Path::parent).ok_or(CONFIG_ERROR)?;
    let base = parent.join("ppsspp.ini");
    if !missing(&base) && (!plain_path(&base) || !base.is_file()) { return Err(CONFIG_ERROR); }
    let previous = read_firmware_config(&base, CONFIG_ERROR)?;
    let mut updated = previous.clone().unwrap_or_default();
    for (name, before) in ACTIVITY_SECTIONS.into_iter().zip(baseline) {
        let Some(changed) = activity(&session, name) else { continue; };
        let current = activity(&updated, name);
        // Older session records can include the blank separators after a section.
        let before = before.as_deref().map(|section| activity(section, name).unwrap_or(section));
        // Keep a newer change made by another tool or through PPSSPP outside this session.
        if current != before || current == Some(changed) { continue; }
        let newline = if updated.contains("\r\n") { "\r\n" } else { "\n" };
        if let Some(range) = activity_range(&updated, name) {
            let suffix = if range.end < updated.len() && !changed.ends_with('\n') { newline } else { "" };
            updated.replace_range(range, &format!("{changed}{suffix}"));
        } else {
            if !updated.is_empty() && !updated.ends_with('\n') { updated.push_str(newline); }
            updated.push_str(changed);
        }
    }
    if updated != previous.as_deref().unwrap_or_default() {
        write_emulator_config(&base, previous.as_deref(), &updated, CONFIG_ERROR)?;
    }
    Ok(())
}

fn finish_session(file: &Path) {
    let Ok(_guard) = CLEANUP.lock() else { return; };
    if missing(file) || !file.ancestors().all(plain_path) || !file.is_file() { return; }
    let record = file.with_extension("activity.json");
    if !missing(&record) {
        let result = (|| {
            if !file.parent().is_some_and(own_workspace) || !plain_path(&record) || !record.is_file() {
                return Err(CONFIG_ERROR);
            }
            let original = read_firmware_config(&record, CONFIG_ERROR)?.ok_or(CONFIG_ERROR)?;
            let baseline = serde_json::from_str(&original).map_err(|_| CONFIG_ERROR)?;
            merge_activity(file, &baseline)
        })();
        if result.is_err() {
            crate::log::warn("ppsspp: could not recover session play history");
            return;
        }
        remove_session(&record);
    }
    remove_session(file);
}

fn clean_sessions(workspace: &Path) {
    if !own_workspace(workspace) { return; }
    let Ok(files) = fs::read_dir(workspace) else { return; };
    for file in files.flatten() {
        let name = file.file_name();
        let session = name.to_str().and_then(|name| name.strip_prefix("session-")?.strip_suffix(".ini"));
        let owned_name = session.and_then(|id| id.split_once('-')).is_some_and(|(pid, id)| {
            pid.parse::<u32>().is_ok() && id.parse::<u64>().is_ok()
        });
        if owned_name { finish_session(&file.path()); }
    }
}

/// `game`: this game's own choices as section, key and value, only ever written to its session copy.
fn update_config(root: &Path, settings: &[(&str, Option<u32>)], game: &[(&str, &str, &str)], scoped: bool) -> Result<Option<PathBuf>, &'static str> {
    let mut directory = root.to_path_buf();
    for part in ["memstick", "PSP", "SYSTEM"] {
        directory.push(part);
        if missing(&directory) {
            fs::create_dir(&directory).map_err(|_| CONFIG_ERROR)?;
        }
        if !plain_path(&directory) || !directory.is_dir() { return Err(CONFIG_ERROR); }
    }
    let config = directory.join("ppsspp.ini");
    if !missing(&config) && (!plain_path(&config) || !config.is_file()) {
        return Err(CONFIG_ERROR);
    }
    let original = read_firmware_config(&config, CONFIG_ERROR)?;
    let mut updated = original.clone().unwrap_or_default();
    set_or_add_windows(&mut updated, "General", EXIT_CONFIRMATION, "0").ok_or(CONFIG_ERROR)?;
    if let Some(language) = super::emulator_language::ppsspp().filter(|language| {
        root.join("assets/lang").join(format!("{language}.ini")).is_file()
    }) {
        let _ = set_or_add_windows(&mut updated, "General", "Language", language);
    }
    for entry in fs::read_dir(&directory).map_err(|_| CONFIG_ERROR)?.flatten() {
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|name| name.strip_suffix("_ppsspp.ini")) else { continue; };
        let file = entry.path();
        if !(4..=16).contains(&id.len()) || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            || !plain_path(&file) || !file.is_file() { continue; }
        let Some(previous) = read_firmware_config(&file, CONFIG_ERROR)? else { continue; };
        if !matches!(optional_windows_value(&previous, "General", EXIT_CONFIRMATION), Some(Some(value)) if value != "0") {
            continue;
        }
        let mut next = previous.clone();
        set_or_add_windows(&mut next, "General", EXIT_CONFIRMATION, "0").ok_or(CONFIG_ERROR)?;
        store_firmware_config(&file, Some(&previous), &next, CONFIG_ERROR)?;
    }
    for &(setting, value) in settings {
        if let Some(value) = value {
            updated = set_graphics_integer(&updated, setting, value);
        }
    }
    if scoped {
        for (section, key, value) in game { set_or_add_windows(&mut updated, section, key, value).ok_or(CONFIG_ERROR)?; }
    }
    if !scoped {
        let backup = directory.join("ppsspp.ini.aster-original");
        if !missing(&backup) && (!plain_path(&backup) || !backup.is_file()) { return Err(CONFIG_ERROR); }
        store_firmware_config(&config, original.as_deref(), &updated, CONFIG_ERROR)?;
        return Ok(None);
    }
    let workspace = directory.join(SESSION_DIRECTORY);
    if missing(&workspace) {
        fs::create_dir(&workspace).map_err(|_| CONFIG_ERROR)?;
    }
    if !workspace.ancestors().all(plain_path) || !workspace.is_dir() { return Err(CONFIG_ERROR); }
    // The marker allows stale file cleanup. An interrupted creation can still use a new session.
    let owner = workspace.join("owner");
    if missing(&owner) && fs::read_dir(&workspace).is_ok_and(|mut contents| contents.next().is_none()) {
        let _ = write_emulator_config(&owner, None, SESSION_OWNER, CONFIG_ERROR);
    }
    let id = SESSION_ID.fetch_add(1, Ordering::Relaxed);
    let file = workspace.join(format!("session-{}-{id}.ini", std::process::id()));
    let record = file.with_extension("activity.json");
    if own_workspace(&workspace) {
        let baseline = ACTIVITY_SECTIONS.map(|name| activity(original.as_deref().unwrap_or_default(), name));
        let baseline = serde_json::to_string(&baseline).map_err(|_| CONFIG_ERROR)?;
        write_emulator_config(&record, None, &baseline, CONFIG_ERROR)?;
    }
    if let Err(error) = write_emulator_config(&file, None, &updated, CONFIG_ERROR) {
        remove_session(&record);
        return Err(error);
    }
    Ok(Some(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_resolution(original: &str, scale: u32) -> String {
        set_graphics_integer(original, "InternalResolution", scale)
    }

    #[test]
    fn texture_filters_are_optional_and_bounded() {
        let config = serde_json::json!({"filter": 5, "anisotropy": 0});
        assert_eq!(texture_value(Some(&config), "filter", 1..=4), None);
        assert_eq!(texture_value(Some(&config), "anisotropy", 0..=4), Some(0));
        assert_eq!(texture_value(None, "anisotropy", 0..=4), None);
        let config = serde_json::json!({"filter": "3", "anisotropy": -1});
        assert_eq!(texture_value(Some(&config), "filter", 1..=4), None);
        assert_eq!(texture_value(Some(&config), "anisotropy", 0..=4), None);
    }

    #[test]
    fn texture_filters_update_only_the_first_graphics_keys() {
        let ini = "[Graphics]\r\ntexturefiltering = \"1\" # keep\r\nTextureFiltering = 2\r\n[Sound]\r\nAnisotropyLevel = 4\r\n";
        let updated = set_graphics_integer(ini, "TextureFiltering", 3);
        let updated = set_graphics_integer(&updated, "AnisotropyLevel", 0);
        assert_eq!(updated, ini.replace("[Graphics]\r\n", "[Graphics]\r\nAnisotropyLevel = 0\r\n").replace("\"1\"", "\"3\""));
    }

    #[test]
    fn texture_session_leaves_the_shared_profile_unchanged() {
        let id = SESSION_ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("aster-ppsspp-test-{}-{id}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let sys = root.join("memstick/PSP/SYSTEM");
        fs::create_dir_all(&sys).unwrap();
        let common = sys.join("ppsspp.ini");
        let original = "[Graphics]\r\nInternalResolution = 2\r\nTextureFiltering = 1\r\nAnisotropyLevel = 4\r\n[PlayTime]\r\nOLD = 5,0\r\n";
        fs::write(&common, original).unwrap();

        let choices = [("InternalResolution", None), ("TextureFiltering", Some(3)), ("AnisotropyLevel", Some(0))];
        let session = update_config(&root, &choices, &[("Sound", "GameVolume", "50")], true).unwrap().unwrap();
        let during = fs::read_to_string(&session).unwrap();
        finish_session(&session);
        let gone = !session.exists();
        let afterwards = fs::read_to_string(&common).unwrap();
        let workspace = sys.join(SESSION_DIRECTORY);
        fs::remove_file(workspace.join("owner")).unwrap();
        fs::remove_dir(&workspace).unwrap();
        fs::remove_file(&common).unwrap();
        fs::remove_dir(&sys).unwrap();
        fs::remove_dir(root.join("memstick/PSP")).unwrap();
        fs::remove_dir(root.join("memstick")).unwrap();
        fs::remove_dir(root).unwrap();

        assert!(gone);
        assert_eq!(afterwards, original);
        assert_eq!(during, original.replace("TextureFiltering = 1", "TextureFiltering = 3")
            .replace("AnisotropyLevel = 4", "AnisotropyLevel = 0")
            + "\r\n[General]\r\nAskForExitConfirmationAfterSeconds = 0\r\n\r\n[Sound]\r\nGameVolume = 50\r\n");
    }

    #[test]
    fn stale_session_restores_playtime_and_keeps_newer_common_history() {
        let id = SESSION_ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("aster-ppsspp-activity-test-{}-{id}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let sys = root.join("memstick/PSP/SYSTEM");
        fs::create_dir_all(&sys).unwrap();
        let common = sys.join("ppsspp.ini");
        let original = "\u{feff}[Recent]\r\nFileName0 = old.iso\r\n[Graphics]\r\nInternalResolution = 2\r\n[PlayTime]\r\nOLD = 5,0\r\n\r\n \t\r\n";
        fs::write(&common, original).unwrap();

        let session = update_config(&root, &[("InternalResolution", Some(4))], &[], true).unwrap().unwrap();
        let record = session.with_extension("activity.json");
        // Simulate recovery of a sidecar written before section separators were excluded.
        let legacy_baseline = [activity(original, "Recent"), Some(&original[original.find("[PlayTime]").unwrap()..])];
        fs::write(&record, serde_json::to_string(&legacy_baseline).unwrap()).unwrap();
        let updated_session = fs::read_to_string(&session).unwrap().replace("old.iso", "new.iso")
            .replace("OLD = 5,0\r\n", "OLD = 5,0\r\nNEW = 8,0\r\n");
        fs::write(&session, updated_session).unwrap();
        let newer = original.replace("old.iso","newer.iso").replace("InternalResolution = 2","InternalResolution = 3");
        fs::write(&common, &newer).unwrap();
        let workspace = sys.join(SESSION_DIRECTORY);
        clean_sessions(&workspace);
        assert!(!session.exists() && !record.exists());
        assert_eq!(fs::read_to_string(&common).unwrap(), newer.replace("OLD = 5,0\r\n", "OLD = 5,0\r\nNEW = 8,0\r\n"));

        fs::remove_file(workspace.join("owner")).unwrap();
        fs::remove_dir(&workspace).unwrap();
        fs::remove_file(&common).unwrap();
        fs::remove_dir(&sys).unwrap();
        fs::remove_dir(root.join("memstick/PSP")).unwrap();
        fs::remove_dir(root.join("memstick")).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn changes_the_graphics_setting_without_rewriting_the_profile() {
        let original = "\u{feff}[General]\r\nWindowX = 120\r\nInternalResolution = 5\r\n[graphics] # header\r\nInternalResolution = \"2\" # keep\r\nInternalResolution = 8\r\nGraphicsBackend = 3\r\n[Graphics]\r\nInternalResolution = 9\r\n";
        let updated = set_resolution(original, 7);
        assert_eq!(updated, original.replace("\"2\" # keep", "\"7\" # keep"));
        assert_eq!(set_resolution(&updated, 7), updated);
        assert_eq!(set_resolution("[Graphics]", 1), "[Graphics]\nInternalResolution = 1\n");
        assert_eq!(set_resolution("[Graphics]\n[Sound]\n", 1), "[Graphics]\nInternalResolution = 1\n[Sound]\n");
        assert_eq!(set_resolution("\u{feff}", 1), "\u{feff}[Graphics]\nInternalResolution = 1\n");
        assert_eq!(set_resolution("[ Graphics ]\r\n[Graphics]\r\n  InternalResolution = \r\n", 3),
            "[ Graphics ]\r\n[Graphics]\r\n  InternalResolution = 3\r\n");
        assert_eq!(set_resolution("[Graphics]\n\u{a0}InternalResolution = 2\n\u{feff}InternalResolution = 8\n\u{feff}[Sound]\nInternalResolution = 9\n", 3),
            "[Graphics]\n\u{a0}InternalResolution = 2\n\u{feff}InternalResolution = 3\n\u{feff}[Sound]\nInternalResolution = 9\n");
    }

    #[test]
    fn psp_profile_scale_respects_explicit_game_overrides_and_bounds() {
        let hd = Some((1920, 1080));
        assert_eq!(configured_scale(Some(GraphicsPreset::Sharp), hd, false, Some(4)), Some(4));
        assert_eq!(configured_scale(Some(GraphicsPreset::Sharp), hd, true, Some(4)), Some(3));
        assert_eq!(configured_scale(Some(GraphicsPreset::Sharp), hd, false, Some(11)), Some(3));
        assert_eq!(configured_scale(None, None, false, Some(0)), Some(0));
        assert_eq!(configured_scale(None, None, false, None), None);
    }

    #[test]
    fn uses_native_resolution_or_fits_the_display() {
        assert_eq!(resolution(GraphicsPreset::Original, Some((3840, 2160))), 1);
        assert_eq!(resolution(GraphicsPreset::Sharp, Some((1536, 864))), 3);
        assert_eq!(resolution(GraphicsPreset::Sharp, Some((1920, 1080))), 3);
        assert_eq!(resolution(GraphicsPreset::Sharp, Some((2560, 1440))), 5);
        assert_eq!(resolution(GraphicsPreset::Max, Some((3840, 2160))), 7);
        assert_eq!(resolution(GraphicsPreset::Max, Some((7680, 4320))), 10);
        assert_eq!(resolution(GraphicsPreset::Sharp, None), 1);
    }
}
