//! A game's official title from the code on its disc. PCSX2, DuckStation and Dolphin each ship a
//! table of every game they know, keyed by that code; Aster reads the ones of the emulators that
//! are installed, where they are. A file named `SLUS-20312.iso` or `disc 1.bin` is then the game
//! its disc says it is, and that title is what the catalog is searched with.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

const MAX_TABLE: u64 = 32 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Titles {
    ps1: HashMap<String, String>,
    ps2: HashMap<String, String>,
    /// GameCube and Wii share one table.
    nintendo: HashMap<String, String>,
}

impl Titles {
    /// Reads the tables found under the folders of the installed emulators. The first table of
    /// each kind wins: they are copies of the same public lists.
    pub(crate) fn load(folders: &[PathBuf]) -> Self {
        let mut titles = Self::default();
        for folder in folders {
            if titles.ps2.is_empty() {
                if let Some(text) = table(&folder.join("resources").join("GameIndex.yaml")) { titles.ps2 = yaml_titles(&text); }
            }
            if titles.ps1.is_empty() {
                if let Some(text) = table(&folder.join("resources").join("gamedb.yaml")) { titles.ps1 = yaml_titles(&text); }
            }
            if titles.nintendo.is_empty() {
                if let Some(text) = table(&folder.join("Sys").join("wiitdb-en.txt")) { titles.nintendo = tdb_titles(&text); }
            }
        }
        titles
    }

    #[cfg(test)]
    pub(crate) fn of_tables(ps1: &str, ps2: &str, nintendo: &str) -> Self {
        Self { ps1: yaml_titles(ps1), ps2: yaml_titles(ps2), nintendo: tdb_titles(nintendo) }
    }

    pub(crate) fn title(&self, platform: &str, code: &str) -> Option<&str> {
        let table = match platform {
            "ps1" => &self.ps1,
            "ps2" => &self.ps2,
            "gc" | "wii" => &self.nintendo,
            _ => return None,
        };
        table.get(code).map(String::as_str)
    }
}

/// The market a code was issued for, in the words dumps use for it: the third letter of a
/// PlayStation serial (`SLUS`, `SLES`, `SLPS`), the fourth of a Nintendo code (`GALE`, `AMCP`).
pub(crate) fn region(platform: &str, code: &str) -> Option<&'static str> {
    let letter = *code.as_bytes().get(match platform {
        "ps1" | "ps2" | "psp" => 2,
        "gc" | "wii" | "nds" | "gba" | "n64" => 3,
        _ => return None,
    })?;
    match (platform, letter) {
        ("ps1" | "ps2" | "psp", b'U') | ("gc" | "wii" | "nds" | "gba" | "n64", b'E') => Some("USA"),
        ("ps1" | "ps2" | "psp", b'E') | ("gc" | "wii" | "nds" | "gba" | "n64", b'P' | b'D' | b'F' | b'I' | b'S') => Some("Europe"),
        ("ps1" | "ps2" | "psp", b'P' | b'J') | ("gc" | "wii" | "nds" | "gba" | "n64", b'J') => Some("Japan"),
        _ => None,
    }
}

fn table(path: &Path) -> Option<String> {
    let data = std::fs::metadata(path).ok()?;
    if !data.is_file() || data.len() > MAX_TABLE { return None; }
    Some(String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned())
}

fn serial_key(line: &str) -> Option<&str> {
    let key = line.strip_suffix(':')?;
    let bytes = key.as_bytes();
    (bytes.len() == 10 && bytes[4] == b'-' && bytes[..4].iter().all(u8::is_ascii_uppercase)
        && bytes[5..].iter().all(u8::is_ascii_digit)).then_some(key)
}

/// The text of a quoted or plain YAML value on one line.
fn yaml_text(value: &str) -> Option<String> {
    let value = value.trim();
    let text = if let Some(quoted) = value.strip_prefix('"') {
        let mut text = String::new();
        let mut characters = quoted.chars();
        loop {
            match characters.next()? {
                '"' => break,
                '\\' => text.push(match characters.next()? { 'n' | 't' => ' ', other => other }),
                other => text.push(other),
            }
        }
        text
    } else if let Some(quoted) = value.strip_prefix('\'') {
        quoted.strip_suffix('\'')?.replace("''", "'")
    } else {
        value.split(" #").next()?.trim().to_owned()
    };
    let text = text.trim();
    (!text.is_empty() && text.chars().count() <= 180 && !text.chars().any(char::is_control)).then(|| text.to_owned())
}

/// `SERIAL:` at the start of a line, then its fields indented by two spaces. The English name is
/// kept where the table has both (Japanese games in PCSX2's), and what DuckStation adds after
/// the title, `(aka …)`, is left out.
fn yaml_titles(text: &str) -> HashMap<String, String> {
    let mut titles = HashMap::new();
    let mut current: Option<&str> = None;
    let mut english = false;
    for line in text.lines() {
        if !line.starts_with([' ', '#']) && !line.is_empty() {
            current = serial_key(line.trim_end());
            english = false;
            continue;
        }
        let Some(serial) = current else { continue; };
        let Some(field) = line.strip_prefix("  ").filter(|field| !field.starts_with(' ')) else { continue; };
        let (value, is_english) = if let Some(value) = field.strip_prefix("name-en:") { (value, true) }
            else if let Some(value) = field.strip_prefix("name:") { (value, false) }
            else { continue; };
        if english && !is_english { continue; }
        let Some(mut title) = yaml_text(value) else { continue; };
        if let Some(at) = title.find(" (aka ") { title.truncate(at); }
        english |= is_english;
        titles.insert(serial.to_owned(), title);
    }
    titles
}

/// `GALE01 = Super Smash Bros. Melee`, one game a line.
fn tdb_titles(text: &str) -> HashMap<String, String> {
    text.lines().filter_map(|line| {
        let (code, title) = line.split_once(" = ")?;
        let title = title.trim();
        // The first line is the table's own heading, `TITLES = …`.
        (code.len() == 6 && code != "TITLES" && code.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
            && !title.is_empty() && title.chars().count() <= 180).then(|| (code.to_owned(), title.to_owned()))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_tables_give_the_english_title() {
        let titles = yaml_titles(concat!(
            "# a comment\n",
            "ALCH-00001:\n  name: \"片神名\"\n  name-sort: \"かたかむな\"\n  name-en: \"Katakamuna [Deluxe Pack]\"\n  region: \"NTSC-J\"\n",
            "SLUS-20312:\n  name: \"Final Fantasy X\"\n  region: \"NTSC-U\"\n  gameFixes:\n    - name: \"not a title\"\n",
            "SLPS-03086:\n  name: \"'98 Koshien [Magical 1500 Series] (aka '98 Koushien)\"\n  metadata:\n    publisher: \"Magical Company\"\n",
            "SLES-50326:\n  name-en: \"Spider-Man\"\n  name: \"スパイダーマン\"\n",
            "SLUS-20776:\n  name: 'Marvel''s \"Quoted\"'\n",
            "notaserial:\n  name: \"Ignored\"\n",
            "SLUS-99999:\n  name: \"Say \\\"Hi\\\"\" # trailing\n",
        ));
        assert_eq!(titles["ALCH-00001"], "Katakamuna [Deluxe Pack]");
        assert_eq!(titles["SLUS-20312"], "Final Fantasy X");
        assert_eq!(titles["SLPS-03086"], "'98 Koshien [Magical 1500 Series]");
        assert_eq!(titles["SLES-50326"], "Spider-Man");
        assert_eq!(titles["SLUS-20776"], "Marvel's \"Quoted\"");
        assert_eq!(titles["SLUS-99999"], "Say \"Hi\"");
        assert_eq!(titles.len(), 6);
    }

    #[test]
    fn disc_code_tables_skip_the_header_and_malformed_lines() {
        let titles = tdb_titles("TITLES = https://www.gametdb.com (type: Wii language: EN)\nGALE01 = Super Smash Bros. Melee\nSB4E01 = Super Mario Galaxy 2\nshort = No\nGZLE01 =\n");
        assert_eq!(titles.len(), 2);
        assert_eq!(titles["GALE01"], "Super Smash Bros. Melee");
        let mut all = Titles::default();
        all.nintendo = titles;
        assert_eq!(all.title("wii", "SB4E01"), Some("Super Mario Galaxy 2"));
        assert_eq!(all.title("gc", "GALE01"), Some("Super Smash Bros. Melee"));
        assert_eq!(all.title("ps2", "GALE01"), None);
    }

    #[test]
    fn a_code_names_its_market() {
        assert_eq!(region("ps2", "SLUS-20776"), Some("USA"));
        assert_eq!(region("ps1", "SCES-00344"), Some("Europe"));
        assert_eq!(region("ps2", "SLPM-65001"), Some("Japan"));
        assert_eq!(region("psp", "ULJM-05001"), Some("Japan"));
        assert_eq!(region("gc", "GALE01"), Some("USA"));
        assert_eq!(region("nds", "AMCP"), Some("Europe"));
        assert_eq!(region("n64", "NSMJ"), Some("Japan"));
        assert_eq!(region("gba", "BPEK"), None);
        assert_eq!(region("switch", "0100000000010000"), None);
    }
}
