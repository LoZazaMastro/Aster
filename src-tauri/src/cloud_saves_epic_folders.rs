//! Local folders and saved-file filters for Epic cloud saves.

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use super::super::{known, Known};
use crate::{cloud_saves_local, replaced_media::reparse_point};

pub(super) fn resolve(template: &str, install: &Path, account: &str) -> Option<PathBuf> {
    let path = resolve_with(template, install, account, known)?;
    if !path.starts_with(install) && !known(Known::Profile).is_some_and(|profile| path.starts_with(profile)) {
        return None;
    }
    safe_target(&path).ok()?;
    // A selected empty save folder need not exist yet, but an existing file cannot be its root.
    if fs::symlink_metadata(&path).is_ok_and(|entry| !entry.is_dir()) {
        return None;
    }
    Some(path)
}

fn resolve_with(
    template: &str, install: &Path, account: &str, locate: impl Fn(Known) -> Option<PathBuf>,
) -> Option<PathBuf> {
    if template.len() > 4096 || template.chars().any(char::is_control) { return None; }
    let template = template.trim().replace('\\', "/");
    let (anchor, rest) = template.split_once('/').unwrap_or((&template, ""));
    let anchor = anchor.to_ascii_lowercase();
    let mut parts = rest.trim_end_matches('/').split('/').filter(|part| !part.is_empty()).peekable();
    // Epic has two intentional siblings of LocalAppData. Resolve them by known-folder ID, so a
    // redirected Windows profile stays redirected. Any other parent component is rejected below.
    let folder = match anchor.as_str() {
        "{installdir}" => None,
        "{userdir}" => Some(Known::Documents),
        "{usersavedgames}" => Some(Known::SavedGames),
        "{userprofile}" => Some(Known::Profile),
        "{appdata}" if parts.peek() == Some(&"..") => {
            parts.next();
            match parts.next()?.to_ascii_lowercase().as_str() {
                "locallow" => Some(Known::LocalLow),
                "roaming" => Some(Known::Roaming),
                _ => return None,
            }
        }
        "{appdata}" => Some(Known::Local),
        _ => return None,
    };
    let mut result = match folder {
        Some(folder) => {
            // A whole Windows known folder is broader than a single game's save directory.
            parts.peek()?;
            locate(folder)?
        }
        None => install.to_owned(),
    };
    for part in parts {
        let expanded = expand_epic_id(part, account)?;
        result.push(relative(&expanded)?);
    }
    result.is_absolute().then_some(result)
}

fn expand_epic_id(part: &str, account: &str) -> Option<String> {
    let mut expanded = String::new();
    let mut remaining = part;
    while let Some((before, token)) = remaining.split_once('{') {
        let (token, after) = token.split_once('}')?;
        if !token.eq_ignore_ascii_case("EpicID") || account.is_empty() || account.len() >= 128
            || !account.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return None;
        }
        expanded.push_str(before);
        expanded.push_str(account);
        remaining = after;
    }
    expanded.push_str(remaining);
    (!expanded.contains(['{', '}'])).then_some(expanded)
}

pub(super) fn relative(raw: &str) -> Option<PathBuf> {
    if raw.len() > 4096 || raw.starts_with(['/', '\\']) || raw.ends_with(['/', '\\'])
        || raw.chars().any(|character| character.is_control() || "<>\"|?*".contains(character))
    {
        return None;
    }
    if raw.split(['/', '\\']).any(|part| {
        let device = part.split('.').next().unwrap_or_default().trim_end_matches(' ').to_ascii_uppercase();
        part.is_empty() || part == "."
            || matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || device.strip_prefix("COM").or_else(|| device.strip_prefix("LPT"))
                .is_some_and(|suffix| matches!(suffix, "¹" | "²" | "³") || suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit())
    }) {
        return None;
    }
    cloud_saves_local::safe_relative(raw)
}

pub(super) fn safe_target(path: &Path) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid cloud save path");
    if !path.is_absolute() { return Err(invalid()); }
    let mut at = PathBuf::new();
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        match part {
            #[cfg(windows)]
            Component::Prefix(prefix) if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)) => {
                // A drive prefix on its own is drive-relative, so check the root in the next step.
                at.push(prefix.as_os_str());
                continue;
            }
            Component::RootDir => at.push(part.as_os_str()),
            Component::Normal(name) if name.to_str().and_then(relative).is_some() => at.push(name),
            _ => return Err(invalid()),
        }
        match fs::symlink_metadata(&at) {
            Ok(entry) if reparse_point(&entry) || parts.peek().is_some() && !entry.is_dir() => {
                return Err(invalid());
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound && part != Component::RootDir => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Filters {
    include: Vec<Pattern>,
    exclude: Vec<Pattern>,
}

impl Filters {
    pub(super) fn new(include: &str, exclude: &str) -> Self {
        Self { include: patterns(include), exclude: patterns(exclude) }
    }

    pub(super) fn allows(&self, name: &str) -> bool {
        if relative(name).is_none() { return false; }
        let name = name.replace('\\', "/").to_lowercase();
        let characters: Vec<_> = name.chars().collect();
        (self.include.is_empty() || self.include.iter().any(|pattern| pattern.matches(&name, &characters)))
            && !self.exclude.iter().any(|pattern| pattern.matches(&name, &characters))
    }
}

fn patterns(csv: &str) -> Vec<Pattern> {
    csv.split(',').map(str::trim).filter(|entry| !entry.is_empty())
        .map(|entry| {
            let raw = entry.replace('\\', "/").to_lowercase();
            let wildcard = raw.contains(['*', '?', '[']).then(|| raw.chars().collect());
            Pattern { raw, wildcard }
        }).collect()
}

struct Pattern {
    raw: String,
    wildcard: Option<Vec<char>>,
}

impl Pattern {
    fn matches(&self, name: &str, characters: &[char]) -> bool {
        (self.raw.ends_with('/') && name.starts_with(&self.raw))
            || name.ends_with(&self.raw)
            || self.wildcard.as_deref().is_some_and(|pattern| glob(pattern, characters))
    }
}

fn glob(pattern: &[char], text: &[char]) -> bool {
    let mut pattern_at = 0;
    let mut text_at = 0;
    let mut retry = None;
    while text_at < text.len() {
        if pattern.get(pattern_at) == Some(&'*') {
            pattern_at += 1;
            retry = Some((pattern_at, text_at));
            continue;
        }
        if let Some((consumed, true)) = atom(&pattern[pattern_at..], text[text_at]) {
            pattern_at += consumed;
            text_at += 1;
            continue;
        }
        let Some((after_star, last_start)) = retry else { return false; };
        text_at = last_start + 1;
        pattern_at = after_star;
        retry = Some((after_star, text_at));
    }
    pattern[pattern_at..].iter().all(|&part| part == '*')
}

fn atom(pattern: &[char], character: char) -> Option<(usize, bool)> {
    let first = *pattern.first()?;
    if first != '[' { return Some((1, first == '?' || first == character)); }
    let inner = &pattern[1..];
    let (negated, inner) = match inner.split_first() {
        Some(('!', rest)) => (true, rest),
        _ => (false, inner),
    };
    // A first ']' in a character class is literal, as in fnmatch. An unclosed class is literal.
    let Some(end) = inner.iter().enumerate().skip(1).find_map(|(index, part)| (*part == ']').then_some(index)) else {
        return Some((1, first == character));
    };
    let mut members = &inner[..end];
    let mut matches = false;
    while !members.is_empty() {
        if let [start, '-', finish, rest @ ..] = members {
            matches |= *start <= character && character <= *finish;
            members = rest;
        } else {
            matches |= members[0] == character;
            members = &members[1..];
        }
    }
    Some((end + 2 + usize::from(negated), matches != negated))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        if cfg!(windows) { PathBuf::from(r"C:\EpicFixture") } else { PathBuf::from("/EpicFixture") }
    }

    fn fake_known(folder: Known) -> Option<PathBuf> {
        let name = match folder {
            Known::Documents => "Documents",
            Known::SavedGames => "SavedGames",
            Known::Local => "Local",
            Known::LocalLow => "LocalLow",
            Known::Roaming => "Roaming",
            Known::Profile => "Profile",
        };
        Some(root().join("Redirected").join(name))
    }

    #[test]
    fn resolves_each_known_folder_and_epic_id_inside_a_component() {
        for (placeholder, expected) in [
            ("{AppData}", Known::Local), ("{UserDir}", Known::Documents),
            ("{UserProfile}", Known::Profile), ("{UserSavedGames}", Known::SavedGames),
            ("{appDATA}/../LocalLow", Known::LocalLow), (r"{AppData}\..\Roaming", Known::Roaming),
        ] {
            let path = resolve_with(&format!("{placeholder}/My Game/save-{{EpicId}}"),
                &root(), "fixture-42", fake_known);
            assert_eq!(path, Some(fake_known(expected).unwrap().join("My Game").join("save-fixture-42")));
        }
        assert_eq!(resolve_with("{InstallDir}/Saves", &root(), "", fake_known), Some(root().join("Saves")));
        assert_eq!(resolve_with("{InstallDir}", &root(), "", fake_known), Some(root()));
    }

    #[test]
    fn refuses_unknown_roots_and_unintended_parent_paths() {
        for bad in [
            "{UserProfile}", "{UserDir}", "{UserDir}/../Secrets", "{AppData}/../Other/My Game",
            "{AppData}/../Roaming/../Secrets", "{AppData}/../..", "{AppData}/Game/{Unknown}", "{InstallDir}/C:/other",
            r"\\server\share\Save", "{Unknown}/Data",
        ] {
            assert_eq!(resolve_with(bad, &root(), "test", fake_known), None, "{bad}");
        }
        assert_eq!(resolve_with("{InstallDir}/{EpicID}", &root(), "../other", fake_known), None);
    }

    #[test]
    fn relative_rejects_absolute_ads_traversal_reserved_names_and_controls() {
        for bad in ["/slots/a.sav", r"\slots\a.sav", "C:/slots/a.sav", "slots//a.sav", "slots/./a.sav",
            "../a.sav", "a.sav:stream", "slots/COM1.sav", "slots/LPT¹.sav", "slots/COM1 .sav", "slots/CONOUT$", "slots/bad*.sav",
            "slots/bad\nname", "slots/trailing.", "slots/trailing "]
        {
            assert!(relative(bad).is_none(), "{bad}");
        }
        assert_eq!(relative(r"slots\Partie été 1.sav"), Some(PathBuf::from("slots").join("Partie été 1.sav")));
    }

    #[test]
    fn filters_windows_paths_by_suffix_folder_and_fnmatch() {
        let include = Filters::new(" *.SAV, profiles\\, slot[1-3]?.bin, *.bak ", "*.tmp.sav, profiles/private/");
        for name in ["nested/Slot.SAV", r"profiles\data", "slot2é.bin", "test.bak"] {
            assert!(include.allows(name), "{name}");
        }
        for name in ["arbitrary", "readme.txt", "slot4a.bin", "save.tmp.sav", "profiles/private/key", "profiles/../save.sav"] {
            assert!(!include.allows(name), "{name}");
        }
        assert!(Filters::new("", "*.tmp").allows("save.sav"));
        assert!(!Filters::new("", "*.tmp").allows("save.tmp"));
        assert!(Filters::new("save[!0].dat", "").allows("save1.dat"));
    }

    #[test]
    fn target_walk_rejects_traversal_and_an_existing_file_in_the_middle() {
        let executable = std::env::current_exe().unwrap();
        let directory = executable.parent().unwrap();
        assert!(safe_target(&executable).is_ok());
        assert!(safe_target(&directory.join("unused-test-save").join("first.sav")).is_ok());
        assert!(safe_target(&directory.join("..").join("outside.sav")).is_err());
        assert!(safe_target(&executable.join("first.sav")).is_err());
        assert!(safe_target(Path::new("relative/save.sav")).is_err());
        #[cfg(windows)]
        assert!(safe_target(Path::new(r"\\unc\share\save.sav")).is_err());
    }
}
