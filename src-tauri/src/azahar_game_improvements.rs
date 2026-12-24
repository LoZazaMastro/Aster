//! Azahar 2127.1 Gateway files for verified Program IDs in Aster-managed profiles.
use super::{newline, ppsspp, read_optional, Compatibility, Improvement, Target, READ, UNAVAILABLE};
use super::nintendo_codes;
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

// Gateway is a subset of the codes used on hardware. Skip unsupported
// commands and incomplete inline data instead of installing part of a block.
fn gateway_block(body: &str) -> Option<String> {
    let mut result = Vec::new();
    let mut data = 0;
    for line in body.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line.starts_with('*') { continue; }
        let (command,value) = super::gecko_pair(line)?;
        if data != 0 { data -= 1; }
        else {
            match command >> 28 {
                0xc if value > 65535 => return None,
                0xd if command >> 24 > 0xdd => return None,
                0xe => data = value.div_ceil(8),
                0xf => return None,
                _ => {}
            }
        }
        result.push(format!("{command:08X} {value:08X}"));
        if result.len() > 1024 { return None; }
    }
    (data == 0 && !result.is_empty()).then(|| result.join("\n"))
}

fn available<'a>(local: &str, catalogue: &'a str) -> Vec<(Cheat<'a>, String)> {
    let own = parse(local);
    if !local.trim().is_empty() && own.is_empty() { return vec![]; }
    let mut names = own.iter().map(|code| code.name.to_lowercase()).collect::<std::collections::HashSet<_>>();
    parse(catalogue).into_iter().filter_map(|row| {
        let block = gateway_block(&catalogue[row.body.clone()])?;
        names.insert(row.name.to_lowercase()).then_some((row, block))
    }).collect()
}

fn catalogue(target: &Target) -> std::sync::Arc<str> {
    nintendo_codes::cached(nintendo_codes::azahar_url(&target.serial)).unwrap_or_default()
}

pub(super) fn rows(target: &Target) -> Result<Vec<Improvement>, String> {
    let path = path(target)?;
    let source = read_optional(&path)?.unwrap_or_default();
    let catalogue = catalogue(target);
    let additional = available(&source, &catalogue).into_iter().map(|(mut code, _)| {
        code.enabled = false;
        code
    });
    Ok(parse(&source).into_iter().chain(additional).map(|cheat| Improvement {
        id: cheat.key,
        name: cheat.name.to_owned(),
        enabled: cheat.enabled,
        retro_achievements: Compatibility::Unknown,
    }).collect())
}

pub(super) fn toggle(target: &Target, key: &str, enabled: bool) -> Result<(), String> {
    let path = path(target)?;
    let original = read_optional(&path)?;
    let source = original.as_deref().unwrap_or_default();
    let result = if let Some(result) = set_enabled(source, key, enabled) {
        result
    } else {
        if !enabled { return Err(UNAVAILABLE.into()); }
        let catalogue = catalogue(target);
        let (code, block) = available(source, &catalogue).into_iter()
            .find(|(row, _)| row.key == key).ok_or(UNAVAILABLE)?;
        let eol = newline(source);
        let mut next = source.to_owned();
        if !next.is_empty() && !next.ends_with('\n') { next.push_str(eol); }
        next.push_str(&format!("[{}]{eol}{ENABLED}{eol}{}{eol}", code.name, block.replace('\n',eol)));
        if !parse(&next).iter().any(|row| row.key == key && row.enabled) { return Err(UNAVAILABLE.into()); }
        next
    };
    super::write_game_config(&path, original.as_deref(), &result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_complete_gateway_blocks_only() {
        let source = "[Coins]\n*note\n12345678 00000001\n[Hardware]\nF0000000 00000002\n[Incomplete]\nE0000000 00000010\n12345678 ABCDEF01\n";
        let entries = available("", source);
        assert_eq!(entries.len(),1);
        assert_eq!(entries[0].0.name,"Coins");
        assert!(available("[Coins]\n12345678 00000002",source).is_empty());
        assert!(available("[Broken]\n*citra_enabled",source).is_empty());
    }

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
