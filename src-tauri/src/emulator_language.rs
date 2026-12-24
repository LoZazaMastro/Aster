use std::path::Path;

use super::emulator_ini::set_or_add_windows;
use crate::emulator_bios::{read_firmware_config, write_emulator_config};

const CONFIG_ERROR: &str = "Could not set the emulator language";

fn language_id(id: u16) -> Option<&'static str> {
    Some(match id & 0x03ff {
        0x04 => if matches!(id, 0x0004 | 0x0804 | 0x1004) { "zh-hans" } else { "zh-hant" },
        0x06 => "da",
        0x07 => "de",
        0x09 => if id == 0x0809 { "en-gb" } else { "en" },
        0x0a => if id == 0x580a { "es-419" } else { "es" },
        0x0b => "fi",
        0x0c => if id == 0x0c0c { "fr-ca" } else { "fr" },
        0x10 => "it",
        0x11 => "ja",
        0x12 => "ko",
        0x13 => "nl",
        0x14 => "nb",
        0x15 => "pl",
        0x16 => if id == 0x0416 { "pt-br" } else { "pt" },
        0x19 => "ru",
        0x1d => "sv",
        0x1e => "th",
        0x1f => "tr",
        _ => return None,
    })
}

pub(super) fn windows() -> Option<&'static str> {
    #[cfg(windows)]
    { language_id(unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() }) }
    #[cfg(not(windows))]
    { None }
}

fn position(language: &str, values: &[&str]) -> Option<usize> {
    values.iter().position(|code| *code == language).or_else(|| {
        let (base, _) = language.split_once('-')?;
        values.iter().position(|code| *code == base)
    })
}

const NINTENDO_LANGUAGE: &[&str] = &["ja", "en", "fr", "de", "it", "es", "zh-hans", "ko", "nl", "pt", "ru", "zh-hant"];
const SONY_LANGUAGE: &[&str] = &["ja", "en", "fr", "es", "de", "it", "nl", "pt", "ru", "ko", "zh-hant", "zh-hans",
    "fi", "sv", "da", "nb", "pl", "pt-br", "en-gb", "tr"];

pub(super) fn configure_arguments(preset: &str, root: &Path, platform: Option<&str>, args: &mut Vec<String>, language: &str) {
    let end = args.iter().position(|arg| arg == "--").unwrap_or(args.len());
    let supplied = &args[..end];
    let explicit = |keys: &[&str]| supplied.iter().any(|arg| {
        let arg = arg.trim_start_matches('-');
        let values = arg.strip_prefix("config=").or_else(|| arg.strip_prefix('C').map(|value| value.trim_start_matches('=')))
            .unwrap_or(arg);
        values.split(',').any(|value| {
            let key = value.split('=').next().unwrap_or(value).trim();
            keys.iter().any(|name| key.eq_ignore_ascii_case(name))
        })
    });
    let additional = match preset {
        "dolphin" if !super::dolphin_uses_explicit_profile(supplied.iter().map(String::as_str)) => {
            let (key, supported): (&str, &[&str]) = match platform {
                Some("wii") => ("SYSCONF.IPL.LNG", &["ja", "en", "de", "fr", "es", "it", "nl", "zh-hans", "zh-hant", "ko"]),
                Some("gc") => ("Dolphin.Core.SelectedLanguage", &["en", "de", "fr", "es", "it", "nl"]),
                _ => return,
            };
            if explicit(&[key]) { return; }
            let Some(value) = position(language, supported) else { return };
            vec!["--config".into(), format!("{key}={value}")]
        }
        "flycast" if platform == Some("dreamcast") && !explicit(&["config:Dreamcast.Language"]) => {
            let Some(value) = position(language, &["ja", "en", "de", "fr", "es", "it"]) else { return };
            vec!["-config".into(), format!("config:Dreamcast.Language={value}")]
        }
        // The console language the games read, with the Xbox's own numbers (no Russian on the Xbox).
        "xbased" if !explicit(&["lang"]) => {
            let Some(value) = position(language, &["en", "ja", "de", "fr", "es", "it", "ko", "zh", "pt"]) else { return };
            vec![format!("lang={}", value + 1)]
        }
        "mame" if !explicit(&["language", "lang", "languagepath", "langpath"]) => {
            let names = ["English", "German", "French", "Italian", "Spanish", "Russian", "Japanese", "Korean", "Dutch", "Portuguese"];
            names.get(position(language, &["en", "de", "fr", "it", "es", "ru", "ja", "ko", "nl", "pt"]).unwrap_or(usize::MAX))
                .filter(|name| root.join("language").join(name).join("strings.mo").is_file())
                .map(|name| vec!["-language".into(), (*name).into()]).unwrap_or_default()
        }
        _ => return,
    };
    args.splice(end..end, additional);
}

pub(super) fn ppsspp() -> Option<&'static str> {
    let codes = &["en", "ja", "fr", "es", "de", "it", "nl", "pt", "pt-br", "ru", "ko", "zh-hant", "zh-hans", "pl", "tr", "sv", "fi", "da", "nb", "es-419", "th"];
    let names = &["en_US", "ja_JP", "fr_FR", "es_ES", "de_DE", "it_IT", "nl_NL", "pt_PT", "pt_BR", "ru_RU", "ko_KR", "zh_TW", "zh_CN", "pl_PL", "tr_TR", "sv_SE", "fi_FI", "da_DK", "no_NO", "es_LA", "th_TH"];
    position(windows()?, codes).map(|index| names[index])
}

pub(super) fn rpcs3_interface(root: &Path) -> Option<&'static str> {
    let codes = &["de", "es", "fi", "fr", "it", "ja", "nl", "pl", "pt", "pt-br", "ru", "sv", "tr", "zh-hans"];
    let names = &["de_DE", "es_ES", "fi_FI", "fr_FR", "it_IT", "ja_JP", "nl_NL", "pl_PL", "pt_PT", "pt_BR", "ru_RU", "sv_SE", "tr_TR", "zh_CN"];
    let language = windows()?;
    if matches!(language, "en" | "en-gb") { return Some("en") }
    let name = names[position(language, codes)?];
    root.join("qt6/translations").join(format!("rpcs3_{name}.qm")).is_file().then_some(name)
}

fn update_text(path: &Path, update: impl FnOnce(&str) -> Option<String>) -> Result<(), &'static str> {
    if !path.ancestors().skip(1).all(super::rom_discovery::plain_path) { return Ok(()) }
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && super::rom_discovery::plain_path(path) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        _ => return Err(CONFIG_ERROR),
    }
    let Some(original) = read_firmware_config(path, CONFIG_ERROR)? else { return Ok(()) };
    let Some(next) = update(&original) else { return Ok(()) };
    if next != original { write_emulator_config(path, Some(&original), &next, CONFIG_ERROR)?; }
    Ok(())
}

fn cemu_xml(text: &str, code: usize) -> Option<String> {
    let xml = roxmltree::Document::parse(text).ok()?;
    let root = xml.root_element();
    if !root.has_tag_name("content") { return None; }
    let mut matching = root.children().filter(|node| node.has_tag_name("console_language"));
    let mut next = text.to_owned();
    if let Some(node) = matching.next() {
        if matching.next().is_some() || !node.text().is_some_and(|value| value.trim().parse::<usize>().is_ok()) {
            return None;
        }
        next.replace_range(node.range(), &format!("<console_language>{code}</console_language>"));
    } else {
        let end = text.get(root.range())?.rfind("</content>")? + root.range().start;
        next.insert_str(end, &format!("<console_language>{code}</console_language>"));
    }
    Some(next)
}

fn yaml_value(text: &str, key: &str, value: &str, section: Option<&str>) -> Option<String> {
    let line_prefix = if section.is_some() { "  " } else { "" };
    let start = section.map_or(Some(0), |section| {
        text.match_indices(section).find(|&(start, _)| start == 0 || text.as_bytes()[start - 1] == b'\n')
            .and_then(|(start, _)| text[start..].find('\n').map(|end| start + end + 1))
    })?;
    let field = format!("{line_prefix}{key}:");
    let mut offset = start;
    let mut found = None;
    for line in text[start..].split_inclusive('\n') {
        let content = line.trim_end_matches(['\r', '\n']);
        if section.is_some() && !content.is_empty() && !content.starts_with([' ', '#']) { break; }
        if let Some(old) = content.strip_prefix(&field) {
            let old = old.split_once(" #").map_or(old, |(value, _)| value).trim();
            let position = offset + field.len() + content[field.len()..].len() - content[field.len()..].trim_start().len();
            if found.replace(position..position + old.len()).is_some() || old.is_empty() { return None; }
        }
        offset += line.len();
    }
    let mut next = text.to_owned();
    next.replace_range(found?, value);
    Some(next)
}

pub(crate) fn console_config(preset: &str, file: &Path) -> Result<(), &'static str> {
    let Some(language) = windows() else { return Ok(()) };
    match preset {
        "cemu" => {
            if let Some(code) = position(language, NINTENDO_LANGUAGE) { update_text(file, |text| cemu_xml(text, code))?; }
        }
        "rpcs3" => {
            let names = ["Japanese", "English (US)", "French", "Spanish", "German", "Italian", "Dutch", "Portuguese (Portugal)",
                "Russian", "Korean", "Chinese (Traditional)", "Chinese (Simplified)", "Finnish", "Swedish", "Danish", "Norwegian",
                "Polish", "Portuguese (Brazil)", "English (UK)", "Turkish"];
            if let Some(code) = position(language, SONY_LANGUAGE) {
                update_text(file, |text| yaml_value(text, "Language", names[code], Some("System:")))?;
            }
        }
        "vita3k" => {
            if let Some(code) = position(language, SONY_LANGUAGE) {
                update_text(file, |text| yaml_value(text, "sys-lang", &code.to_string(), None))?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn eden(user: &Path) -> Result<(), &'static str> {
    let Some(language) = windows() else { return Ok(()) };
    let languages = ["ja", "en", "fr", "de", "it", "es", "zh-hans-legacy", "ko", "nl", "pt", "ru", "zh-hant-legacy",
        "en-gb", "fr-ca", "es-419", "zh-hans", "zh-hant", "pt-br", "pl", "th"];
    let Some(code) = position(language, &languages) else { return Ok(()) };
    let file = user.join("config/qt-config.ini");
    let directory = user.join("config");
    if !user.ancestors().all(super::rom_discovery::plain_path) { return Ok(()) }
    if let Err(error) = std::fs::create_dir(&directory) {
        if error.kind() != std::io::ErrorKind::AlreadyExists { return Err(CONFIG_ERROR); }
    }
    if !directory.is_dir() || !super::rom_discovery::plain_path(&directory) { return Err(CONFIG_ERROR); }
    if std::fs::symlink_metadata(&file).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) {
        return write_emulator_config(&file, None, &format!("[System]\nlanguage_index={code}\nlanguage_index\\default=false\n"), CONFIG_ERROR)
            .map(drop);
    }
    update_text(&file, |text| {
        let mut next = text.to_owned();
        set_or_add_windows(&mut next, "System", "language_index", &code.to_string())?;
        set_or_add_windows(&mut next, "System", "language_index\\default", "false")?;
        Some(next)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_windows_display_language_to_native_console_codes() {
        assert_eq!(language_id(0x0410), Some("it"));
        assert_eq!(language_id(0x0416), Some("pt-br"));
        assert_eq!(language_id(0x0804), Some("zh-hans"));
        assert_eq!(language_id(0x0404), Some("zh-hant"));
        assert_eq!(position("it", SONY_LANGUAGE), Some(5));
        assert_eq!(position("it", NINTENDO_LANGUAGE), Some(4));
    }

    #[test]
    fn language_changes_preserve_other_configuration() {
        let config = "Audio:\r\n  Language: Keep audio\r\nSystem:\r\n  Language: English (US) # keep\r\n  Other: Keep\r\n";
        assert_eq!(yaml_value(config, "Language", "Italian", Some("System:")).unwrap(),
            config.replace("Language: English (US)", "Language: Italian"));
        assert_eq!(cemu_xml("<content><Graphic/></content>", 4).unwrap(),
            "<content><Graphic/><console_language>4</console_language></content>");
    }

    #[test]
    fn explicit_emulator_language_values_keep_precedence() {
        let root = Path::new(".");
        for choice in ["--config=Dolphin.Core.SelectedLanguage=1", "-CDolphin.Core.SelectedLanguage=1"] {
            let mut dolphin = vec![choice.to_owned()];
            configure_arguments("dolphin", root, Some("gc"), &mut dolphin, "it");
            assert_eq!(dolphin.len(), 1);
        }
        let mut flycast = vec!["-config".to_owned(), "config:rend.WideScreen=yes,config:Dreamcast.Language =2".to_owned()];
        configure_arguments("flycast", root, Some("dreamcast"), &mut flycast, "it");
        assert_eq!(flycast.len(), 2);
        let mut xenia = vec!["--storage_root=user".to_owned()];
        configure_arguments("xenia", root, Some("xbox360"), &mut xenia, "it");
        assert_eq!(xenia.len(), 1);
        let mut wii = Vec::new();
        configure_arguments("dolphin", root, Some("wii"), &mut wii, "it");
        assert_eq!(wii, ["--config", "SYSCONF.IPL.LNG=5"]);
    }
}
