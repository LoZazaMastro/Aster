//! Azahar 2127.1 Gateway files for verified Program IDs in Aster-managed profiles.
use super::{newline, ppsspp, read_optional, Compatibility, Improvement, Target, READ, UNAVAILABLE, WRITE};
use crate::emulator_bios::store_firmware_config;
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

const ENABLED: &str = "*citra_enabled";

struct Cheat<'a> {
    name: &'a str,
    key: String,
    body: Range<usize>,
    enabled: bool,
}

fn filename(serial: &str) -> Option<String> {
    (serial.len() == 16 && serial.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| format!("{}.txt", serial.to_ascii_uppercase()))
}

fn path(target: &Target) -> Result<PathBuf, String> {
    let name = filename(&target.serial).ok_or(UNAVAILABLE)?;
    let path = target.root.join("cheats").join(name);
    if !ppsspp::safe_path(&path) || (path.exists() && !path.is_file()) {
        return Err(READ.into());
    }
    Ok(path)
}

fn code_line(line: &str) -> bool {
    let Some((first, second)) = line.split_once(' ') else { return false; };
    [first, second].into_iter().all(|word| {
        word.len() == 8 && word.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn parse(source: &str) -> Vec<Cheat<'_>> {
    if source.contains('\0') { return Vec::new(); }
    let mut sections = Vec::new();
    let mut header = None;
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim_start_matches('\u{feff}').trim();
        if trimmed.starts_with('[') && trimmed.len() >= 2 {
            if let Some((name, start)) = header.take() {
                sections.push((name, start..offset));
            }
            // Upstream treats any leading '[' as a boundary. Only expose well-formed names.
            let name = trimmed.strip_suffix(']').map(|header| &header[1..]).filter(|name| {
                !name.is_empty() && name.len() <= 240
                    && !name.contains(['[', ']']) && !name.chars().any(char::is_control)
            });
            header = Some((name, offset + line.len()));
        } else if header.is_none() && trimmed == ENABLED {
            return Vec::new();
        }
        offset += line.len();
    }
    if let Some((name, start)) = header { sections.push((name, start..offset)); }

    let mut result = Vec::new();
    for (name, body) in sections {
        let lines = source[body.clone()].lines().map(str::trim).filter(|line| !line.is_empty());
        let mut enabled = false;
        let mut hash = Sha1::new();
        hash.update(name.unwrap_or_default().as_bytes());
        let mut valid = true;
        let mut count = 0;
        for line in lines {
            if line == ENABLED {
                enabled = true;
            } else if !line.starts_with('*') {
                count += 1;
                valid &= code_line(line);
                hash.update([0]);
                hash.update(line.to_ascii_uppercase().as_bytes());
            }
        }
        // Azahar applies an enabled marker in an empty block to the next block with codes.
        if count == 0 && enabled { return Vec::new(); }
        if let Some(name) = name.filter(|_| valid && count > 0) {
            result.push(Cheat { name, key: format!("azahar:{:x}", hash.finalize()), body, enabled });
        }
    }

    let mut counts = HashMap::new();
    for cheat in &result { *counts.entry(cheat.key.clone()).or_insert(0_u32) += 1; }
    result.retain(|cheat| counts.get(&cheat.key) == Some(&1));
    result
}

fn set_enabled(source: &str, key: &str, enabled: bool) -> Option<String> {
    let row = parse(source).into_iter().find(|row| row.key == key)?;
    if row.enabled == enabled { return Some(source.to_owned()); }
    let mut result = source.to_owned();
    let mut body = String::new();
    if enabled { body.push_str(ENABLED); body.push_str(newline(source)); }
    for line in source[row.body.clone()].split_inclusive('\n') {
        if line.trim() != ENABLED { body.push_str(line); }
    }
    result.replace_range(row.body, &body);
    Some(result)
}

pub(super) fn rows(target: &Target) -> Result<Vec<Improvement>, String> {
    let path = path(target)?;
    let Some(source) = read_optional(&path)? else { return Ok(Vec::new()); };
    Ok(parse(&source).into_iter().map(|cheat| Improvement {
        id: cheat.key,
        name: cheat.name.to_owned(),
        enabled: cheat.enabled,
        retro_achievements: Compatibility::Unknown,
    }).collect())
}

pub(super) fn toggle(target: &Target, key: &str, enabled: bool) -> Result<(), String> {
    let path = path(target)?;
    let source = read_optional(&path)?.ok_or(UNAVAILABLE)?;
    let result = set_enabled(&source, key, enabled).ok_or(UNAVAILABLE)?;
    let backup = path.with_extension("txt.aster-original");
    if !ppsspp::safe_path(&backup) || (backup.exists() && !backup.is_file()) {
        return Err(WRITE.into());
    }
    store_firmware_config(&path, Some(&source), &result, WRITE)
        .map(|_| ()).map_err(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_toggles_the_requested_block_and_preserves_bytes_and_identity() {
        let text = "\u{feff}[First]\r\n*notes\r\n00000000 00000001\r\n\r\n[Second]\r\n*citra_enabled\r\n00000000 00000002";
        let entries = parse(text);
        assert_eq!(entries.len(), 2);
        assert!(!entries[0].enabled);
        assert!(entries[1].enabled);
        let enabled = set_enabled(text, &entries[0].key, true).unwrap();
        assert_eq!(enabled, text.replace("[First]\r\n", "[First]\r\n*citra_enabled\r\n"));
        assert_eq!(parse(&enabled)[0].key, entries[0].key);
        assert_eq!(set_enabled(&enabled, &entries[0].key, false).as_deref(), Some(text));
        let changed_code = enabled.replace("00000001", "00000003");
        assert!(set_enabled(&changed_code, &entries[0].key, false).is_none());
    }

    #[test]
    fn ignores_ambiguous_or_malformed_local_entries_and_rejects_paths_as_ids() {
        assert!(parse("[Same]\n00000000 00000001\n[Same]\n00000000 00000001").is_empty());
        assert!(parse("[Empty]\n*citra_enabled\n[Other]\n00000000 00000001").is_empty());
        assert!(parse("[Malformed]\n00000000 NO000001").is_empty());
        assert!(parse("[Nul]\n\0").is_empty());
        assert!(parse("*citra_enabled\n[Other]\n00000000 00000001").is_empty());
        assert_eq!(filename("000400000f700100").as_deref(), Some("000400000F700100.txt"));
        assert_eq!(filename("../../config.ini"), None);
    }
}
