//! PPSSPP's native per-game CWCheat files and General/EnableCheats in the game INI.
use super::{
    emulator_ini, newline, ppsspp, read_optional, write_game_config, Compatibility, Improvement,
    Target, MAX_TEXT, READ, UNAVAILABLE, WRITE,
};
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::ops::Range;
use std::path::{Path, PathBuf};

const MAX_DATABASE: u64 = 32 * 1024 * 1024;
const SECTION: &str = "General";
const FLAG: &str = "EnableCheats";

struct Code {
    name: String,
    key: String,
    marker: usize,
    enabled: bool,
}

fn clean_id(id: &str) -> Option<String> {
    let id = id.trim().replace('-', "").to_ascii_uppercase();
    let bytes = id.as_bytes();
    (bytes.len() == 9
        && bytes[..4].iter().all(u8::is_ascii_uppercase)
        && bytes[4..].iter().all(u8::is_ascii_digit))
    .then_some(id)
}

fn belongs_to(text: &str, id: &str) -> bool {
    let mut ids = text.lines().filter_map(|line| {
        line.trim_start_matches('\u{feff}')
            .trim()
            .strip_prefix("_S ")
    });
    ids.next()
        .is_none_or(|found| clean_id(found).as_deref() == Some(id))
        && ids.next().is_none()
}

fn codes(text: &str) -> Vec<Code> {
    let mut entries = Vec::new();
    let mut body = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start_matches('\u{feff}').trim();
        if trimmed.as_bytes().get(..2) == Some(b"_C") {
            if let Some((code, start)) = body.take() {
                push_code(&mut entries, code, &text[start..offset]);
            }
            if let Some((enabled, name)) = code_header(trimmed) {
                let marker = offset + line.find(trimmed).unwrap_or_default() + 2;
                let code = Code {
                    name: name.into(),
                    key: String::new(),
                    marker,
                    enabled,
                };
                body = Some((code, offset + line.len()));
            }
        }
        offset += line.len();
    }
    if let Some((code, start)) = body {
        push_code(&mut entries, code, &text[start..]);
    }
    entries
}

fn code_header(line: &str) -> Option<(bool, &str)> {
    let [b'_', b'C', marker @ b'0'..=b'9', b' ', ..] = line.as_bytes() else {
        return None;
    };
    let name = line[4..].trim();
    (!name.is_empty() && name.len() <= 240 && !name.chars().any(char::is_control))
        .then_some((*marker != b'0', name))
}

fn command(line: &str) -> bool {
    let mut words = line.split_ascii_whitespace();
    let mut valid = || {
        words
            .next()
            .and_then(|word| word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")))
            .is_some_and(|word| {
                word.len() == 8 && word.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
    };
    valid() && valid() && words.next().is_none()
}

fn push_code(entries: &mut Vec<Code>, mut code: Code, body: &str) {
    // This is the subset PPSSPP executes as ordinary CWCheat commands.
    let mut lines = body
        .lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix("_L "));
    let Some(first) = lines.next() else {
        return;
    };
    // In CWCheat-Database-Plus, group labels and explanatory notes use a dummy command.
    if (code.name.starts_with('↑') || code.name.contains("[>>>"))
        && first.trim() == "0x00000000 0x00000000"
        && lines.clone().next().is_none()
    {
        return;
    }
    if !command(first) || !lines.all(command) {
        return;
    }
    code.key = format!(
        "cwcheat:{:x}",
        Sha1::digest(format!("{}\0{}", code.name, body).as_bytes())
    );
    entries.push(code);
}

fn database_section(mut file: impl BufRead, id: &str) -> Result<Option<String>, String> {
    let mut line = String::new();
    let mut selected = None::<String>;
    while file.read_line(&mut line).map_err(|_| READ)? != 0 {
        if let Some(serial) = line
            .trim_start_matches('\u{feff}')
            .trim()
            .strip_prefix("_S ")
        {
            if selected.is_some() {
                break;
            }
            if clean_id(serial).as_deref() == Some(id) {
                selected = Some(format!("_S {}-{}\r\n", &id[..4], &id[4..]));
                line.clear();
                continue;
            }
        }
        if let Some(text) = &mut selected {
            if text.len() + line.len() > MAX_TEXT as usize {
                return Err(READ.into());
            }
            text.push_str(&line);
        }
        line.clear();
    }
    Ok(selected)
}

fn import_local_database(path: &Path, id: &str) -> Result<Option<String>, String> {
    if !ppsspp::safe_path(path) {
        return Err(READ.into());
    }
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(READ.into()),
    };
    if file.metadata().map_err(|_| READ)?.len() > MAX_DATABASE {
        return Err(READ.into());
    }
    use std::io::Read;
    let Some(mut text) = database_section(BufReader::new(file.take(MAX_DATABASE)), id)? else {
        return Ok(None);
    };
    // All imported records stay off, including extensions PPSSPP understands that the UI hides.
    for marker in all_cheat_markers(&text).into_iter().rev() {
        text.replace_range(marker, "0");
    }
    Ok(Some(text))
}

fn all_cheat_markers(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start_matches('\u{feff}').trim();
        if let [b'_', b'C', b'0'..=b'9', ..] = trimmed.as_bytes() {
            let marker = offset + line.find(trimmed).unwrap_or_default() + 2;
            found.push(marker..marker + 1);
        }
        offset += line.len();
    }
    found
}

// CWCheat-Database-Plus, used as a fallback only for discs without local records.
// Versioned data lives in Aster's cache. Opening the list never changes PPSSPP.
const URL: &str = "https://raw.githubusercontent.com/Saramagrean/CWCheat-Database-Plus-/c8578fc0097b25f8c0b47e86f3a88176d9a96240/cheat.db";
const SHA256: &str = "8fdba3bf1eedb476ecb4b8b8d444e754d11c98bc4cfd7bc6eb9869d4bd183ad1";
const SIZE: usize = 9_249_700;
static COMMUNITY: super::pinned::Catalog<Catalog> =
    super::pinned::Catalog::new(URL, SHA256, SIZE, |bytes| {
        String::from_utf8(bytes).ok().map(Catalog::index)
    });

struct Catalog {
    source: String,
    offsets: BTreeMap<String, Option<usize>>,
}

impl Catalog {
    fn index(source: String) -> Self {
        let mut offsets = BTreeMap::new();
        let mut start = 0;
        for line in source.split_inclusive('\n') {
            if let Some(serial) = line.trim().strip_prefix("_S ").and_then(clean_id) {
                // Duplicate serials may refer to different revisions.
                offsets
                    .entry(serial)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(start));
            }
            start += line.len();
        }
        Self { source, offsets }
    }

    fn section(&self, id: &str) -> Option<String> {
        let offset = self.offsets.get(id).copied().flatten()?;
        let text = database_section(&self.source.as_bytes()[offset..], id).ok()??;
        // Never import extension commands, partial codes or enabled records.
        let mut section = format!("_S {}-{}\r\n", &id[..4], &id[4..]);
        let mut valid = 0;
        for record in text.split("\n_C0 ").skip(1) {
            let Some((name, body)) = record.split_once('\n') else {
                continue;
            };
            let name = name.trim();
            let commands: Vec<_> = body
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with("//"))
                .collect();
            if name.is_empty()
                || name.len() > 240
                || name.chars().any(char::is_control)
                || commands.is_empty()
                || commands
                    .iter()
                    .any(|line| !line.strip_prefix("_L ").is_some_and(command))
            {
                continue;
            }
            section.push_str(&format!("_C0 {name}\r\n{}\r\n", commands.join("\r\n")));
            valid += 1;
        }
        (valid > 0 && section.len() <= MAX_TEXT as usize).then_some(section)
    }
}

pub(super) async fn prepare(app: &tauri::AppHandle, target: &Target) {
    if COMMUNITY.get().is_some() {
        return;
    }
    let Some(id) = clean_id(&target.serial) else {
        return;
    };
    let folder = target.root.join("memstick/PSP/Cheats");
    let missing = tauri::async_runtime::spawn_blocking(move || {
        let Ok(existing) = read_optional(&folder.join(format!("{id}.ini"))) else {
            return false;
        };
        let text = existing.as_deref().unwrap_or_default();
        belongs_to(text, &id)
            && !text.lines().any(|line| line.trim().starts_with("_C"))
            && matches!(
                import_local_database(&folder.join("cheat.db"), &id),
                Ok(None)
            )
    })
    .await;
    if matches!(missing, Ok(true)) {
        let _ = COMMUNITY.load(app).await;
    }
}

struct Files {
    cheat: PathBuf,
    game: PathBuf,
    cheat_original: Option<String>,
    cheat_text: String,
    game_original: Option<String>,
    master: bool,
}

impl Files {
    fn read(target: &Target) -> Result<Self, String> {
        let id = clean_id(&target.serial).ok_or(UNAVAILABLE)?;
        let psp = target.root.join("memstick/PSP");
        let cheats = psp.join("Cheats");
        let cheat = cheats.join(format!("{id}.ini"));
        let system = psp.join("SYSTEM");
        let game = system.join(format!("{id}_ppsspp.ini"));
        let global = system.join("ppsspp.ini");
        let cheat_original = read_optional(&cheat)?;
        let mut cheat_text = cheat_original.clone().unwrap_or_default();
        if !belongs_to(&cheat_text, &id) {
            return Err(UNAVAILABLE.into());
        }
        // PPSSPP may create an empty per-game file at boot. Preserve its header if present.
        if !cheat_text.lines().any(|line| line.trim().starts_with("_C")) {
            if let Some(imported) = import_local_database(&cheats.join("cheat.db"), &id)?
                .or_else(|| COMMUNITY.get()?.section(&id))
            {
                if cheat_text.trim().is_empty() {
                    cheat_text = imported;
                } else {
                    if !cheat_text.ends_with('\n') {
                        cheat_text.push_str(newline(&cheat_text));
                    }
                    cheat_text.push_str(imported.split_once('\n').map_or("", |(_, body)| body));
                }
            }
        }
        let game_original = read_optional(&game)?;
        let global_config = read_optional(&global)?;
        let master = game_original
            .as_deref()
            .and_then(|ini| emulator_ini::value(ini, SECTION, FLAG))
            .or_else(|| {
                global_config
                    .as_deref()
                    .and_then(|ini| emulator_ini::value(ini, SECTION, FLAG))
            })
            .is_some_and(|flag| flag.eq_ignore_ascii_case("true") || flag == "1");
        Ok(Self {
            cheat,
            game,
            cheat_original,
            cheat_text,
            game_original,
            master,
        })
    }
}

fn key_counts(codes: &[Code]) -> BTreeMap<&str, usize> {
    let mut keys = BTreeMap::new();
    for code in codes {
        *keys.entry(code.key.as_str()).or_default() += 1;
    }
    keys
}

pub(super) fn rows(target: &Target) -> Result<Vec<Improvement>, String> {
    let files = Files::read(target)?;
    let codes = codes(&files.cheat_text);
    let keys = key_counts(&codes);
    Ok(codes
        .iter()
        .filter(|code| keys.get(code.key.as_str()) == Some(&1))
        .map(|code| Improvement {
            id: code.key.clone(),
            name: code.name.clone(),
            enabled: files.master && code.enabled,
            retro_achievements: Compatibility::Incompatible,
        })
        .collect())
}

pub(super) fn toggle(target: &Target, key: &str, enabled: bool) -> Result<(), String> {
    let files = Files::read(target)?;
    let codes = codes(&files.cheat_text);
    let mut matching = codes.iter().filter(|code| code.key == key);
    let code = matching.next().ok_or(UNAVAILABLE)?;
    if matching.next().is_some() {
        return Err(UNAVAILABLE.into());
    }
    let mut cheat = files.cheat_text;
    if enabled && !files.master {
        for marker in all_cheat_markers(&cheat).into_iter().rev() {
            cheat.replace_range(marker, "0");
        }
    }
    cheat.replace_range(
        code.marker..code.marker + 1,
        if enabled { "1" } else { "0" },
    );
    let any_enabled = all_cheat_markers(&cheat)
        .iter()
        .any(|marker| cheat.as_bytes()[marker.start] != b'0');
    let mut game = files.game_original.clone().unwrap_or_default();
    emulator_ini::set_or_add_windows(
        &mut game,
        SECTION,
        FLAG,
        if (files.master || enabled) && any_enabled {
            "True"
        } else {
            "False"
        },
    )
    .ok_or(WRITE)?;
    write_game_config(&files.cheat, files.cheat_original.as_deref(), &cheat)?;
    if let Err(error) = write_game_config(&files.game, files.game_original.as_deref(), &game) {
        // The atomic writer only restores if this is still the exact text we published.
        write_game_config(
            &files.cheat,
            Some(&cheat),
            files.cheat_original.as_deref().unwrap_or_default(),
        )?;
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn community_import_requires_a_unique_disc_and_complete_disabled_records() {
        let source = "_S ULUS-00001\n_C0 Other\n_L 0x00000000 0x00000001\n\
                      _S ULUS-00001\n_C0 Same disc\n_L 0x00000000 0x00000001\n\
                      _S ULES-00001\n_G Right\n_C0 60 FPS\n_L 0x20000000 0x00000001\n\
                      _C0 Bad\n_L 0x20000000 0x00000001\n_L broken\n\
                      _C0 ↑[#Note]\n_L 0x00000000 0x00000000\n\
                      _C0 Extension\n_L 0x20000000 0x00000001\n_M unknown\n\
                      _S ULES-00002\n_C0 Next\n_L 0x20000000 0x00000001\n";
        let catalog = Catalog::index(source.into());
        assert!(catalog.section("ULUS00001").is_none());
        assert!(catalog.section("ULES00000").is_none());
        let selected = catalog.section("ULES00001").unwrap();
        assert!(belongs_to(&selected, "ULES00001"));
        let rows = codes(&selected);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "60 FPS");
        assert!(!rows[0].enabled);
        assert!(COMMUNITY.verified(source.as_bytes().to_vec()).is_none());
    }

    #[test]
    fn db_import_limits_the_file_to_the_exact_disc() {
        let catalog = b"_S ULUS-00001\n_G Wrong\n_C1 Wrong\n_S ULES-00001\n_G Right\n_C1 Right\n_L 0x00000000 0x00000000\n_S ULES-00002\n_G Other\n";
        let selection = database_section(catalog.as_slice(), "ULES00001")
            .unwrap()
            .unwrap();
        assert!(belongs_to(&selection, "ULES00001"));
        assert_eq!(codes(&selection).len(), 1);
        assert_eq!(codes(&selection)[0].name, "Right");
        assert!(!selection.contains("Wrong") && !selection.contains("Other"));
    }

    #[test]
    fn marker_edit_survives_windows_lines_and_keeps_stable_identity() {
        let text = "\u{feff}_S ULES-00001\r\n_C0 Éclairage\r\n_L 0x00000000 0x00000000\r\n_C1 Native\r\n_L 0x00000000 0x00000001\r\n";
        let record = codes(text).remove(0);
        let mut next = text.to_owned();
        next.replace_range(record.marker..record.marker + 1, "1");
        assert_eq!(codes(&next)[0].key, record.key);
        assert!(codes(&next)[0].enabled);
        assert_eq!(next, text.replace("_C0", "_C1"));
    }
}
