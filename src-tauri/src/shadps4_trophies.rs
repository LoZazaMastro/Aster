//! Read a game's extracted trophy catalogue and local progress from shadPS4.
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::model::{Achievement, Game, Launch};

const BOOT_FILE: &str = "Import this game with its shadPS4 boot file first";
const IDENTITY: &str = "shadPS4 trophy identity unavailable";
const CHOOSE_PROFILE: &str = "Choose a default profile in shadPS4";
const NO_CATALOGUE: &str = "Open this game in shadPS4 to prepare its trophy data";
const NO_PROGRESS: &str = "shadPS4 has not saved trophy progress for this profile";
const BAD_DATA: &str = "Invalid shadPS4 trophy data";

const MAX_FILE: u64 = 2 * 1024 * 1024;
const MAX_SETS: usize = 32;
const MAX_TROPHIES: usize = 128;

pub(crate) fn is_shadps4(game: &Game) -> bool {
    game.source == "custom"
        && !game.is_app()
        && matches!(&game.launch, Launch::Exe { path, .. }
            if Path::new(path).file_name().is_some_and(|name|
                name.eq_ignore_ascii_case("shadps4.exe") || name.eq_ignore_ascii_case("shadps4")))
}

pub(crate) fn get(game: &Game) -> Result<Vec<Achievement>, String> {
    let Launch::Exe { path, args, cwd } = &game.launch else {
        return Err(BOOT_FILE.into());
    };
    if !is_shadps4(game) {
        return Err(BOOT_FILE.into());
    }
    let cwd = cwd
        .as_deref()
        .map(Path::new)
        .or_else(|| Path::new(path).parent())
        .ok_or(BOOT_FILE)?;
    let boot_dir = boot_directory(cwd, args, game.emulated_title_path.as_deref())?;
    let portable = cwd.join("user");
    let data_dir = if portable.is_dir() {
        portable
    } else {
        let base = std::env::var_os("APPDATA").ok_or(NO_CATALOGUE)?;
        Path::new(&base).join("shadPS4")
    };
    read_game(&boot_dir, &data_dir, cwd).map_err(str::to_owned)
}

fn boot_directory(
    cwd: &Path,
    args: &[String],
    selected: Option<&str>,
) -> Result<PathBuf, &'static str> {
    // Do not consider command arguments passed through to the guest after "--".
    let inputs = args.iter().take_while(|arg| arg.as_str() != "--");
    let resolve = |arg: &str| cwd.join(arg);
    let boot_file = |value: PathBuf| {
        let boot = if value.is_dir() {
            value.join("eboot.bin")
        } else {
            value
        };
        (boot
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("eboot.bin"))
            && boot.is_file())
        .then(|| boot.canonicalize().ok())
        .flatten()
    };
    let mut boots = Vec::new();
    let mut override_root = None;
    let mut expecting_root = false;
    for arg in inputs {
        if expecting_root {
            override_root = Some(resolve(arg));
            expecting_root = false;
            continue;
        }
        if arg == "--override-root" {
            expecting_root = true;
            continue;
        }
        if let Some(root) = arg.strip_prefix("--override-root=") {
            override_root = Some(resolve(root));
            continue;
        }
        if selected.is_none() {
            let value = resolve(
                arg.strip_prefix("--game=")
                    .or_else(|| arg.strip_prefix("-g="))
                    .unwrap_or(arg),
            );
            if let Some(boot) = boot_file(value).filter(|boot| !boots.contains(boot)) {
                boots.push(boot);
            }
        }
    }
    let boot = match (selected, boots.as_slice()) {
        (Some(path), _) => boot_file(resolve(path)).ok_or(BOOT_FILE)?,
        (None, [boot]) => boot.clone(),
        _ => return Err(BOOT_FILE),
    };
    let folder = override_root
        .as_deref()
        .or_else(|| boot.parent())
        .ok_or(BOOT_FILE)?;
    folder
        .canonicalize()
        .ok()
        .filter(|folder| folder.is_dir())
        .ok_or(BOOT_FILE)
}

fn read_file(root: &Path, name: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let file = root.join(name).canonicalize()?;
    if !file.starts_with(root) || !file.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = Vec::new();
    File::open(file)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > MAX_FILE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(data)
}

// Format reference: shadPS4's src/core/file_format/npbind.{h,cpp}. This reads
// the identity table only. The encrypted TRP contents are never opened.
fn npbind_ids(data: &[u8]) -> Result<Vec<&str>, &'static str> {
    const HEADER: usize = 0x80;
    const PADDING: usize = 0x98;

    if data.len() < HEADER || data.get(..4) != Some(&[0xD2, 0x94, 0xA0, 0x18]) {
        return Err(IDENTITY);
    }
    let count = u64::from_be_bytes(data[24..32].try_into().map_err(|_| IDENTITY)?);
    if count > MAX_SETS as u64 {
        return Err(IDENTITY);
    }
    let mut entries = Vec::with_capacity(count as usize);
    let mut rest = &data[HEADER..];
    for index in 0..count {
        for expected_type in 0x10..=0x13 {
            let [hi, lo, length_hi, length_lo, ..] = rest else {
                return Err(IDENTITY);
            };
            let kind = u16::from_be_bytes([*hi, *lo]);
            let length = u16::from_be_bytes([*length_hi, *length_lo]) as usize;
            if kind != expected_type {
                return Err(IDENTITY);
            }
            let value = rest.get(4..4 + length).ok_or(IDENTITY)?;
            if kind == 0x10 {
                let id = std::str::from_utf8(value)
                    .map_err(|_| IDENTITY)?
                    .trim_end_matches('\0');
                let digits = id
                    .strip_prefix("NPWR")
                    .and_then(|id| id.split_once('_'))
                    .ok_or(IDENTITY)?;
                if digits.0.len() != 5
                    || digits.1.len() != 2
                    || !digits
                        .0
                        .bytes()
                        .chain(digits.1.bytes())
                        .all(|byte| byte.is_ascii_digit())
                {
                    return Err(IDENTITY);
                }
                entries.push(id);
            }
            rest = &rest[4 + length..];
        }
        if index + 1 < count {
            rest = rest.get(PADDING..).ok_or(IDENTITY)?;
        }
    }
    Ok(entries)
}

fn bound_sets(boot_dir: &Path) -> Result<Vec<String>, &'static str> {
    let metadata = read_file(boot_dir, "sce_sys/npbind.dat").map_err(|_| IDENTITY)?;
    let ids = npbind_ids(&metadata)?;
    let mut seen = BTreeSet::new();
    let mut sets = Vec::new();
    for (index, &id) in ids.iter().enumerate() {
        let pack = boot_dir
            .join("sce_sys/trophy")
            .join(format!("trophy{index:02}.trp"));
        if pack.is_file() && seen.insert(id) {
            sets.push(id.to_owned());
        }
    }
    Ok(sets)
}

#[derive(Default, Deserialize)]
struct Config {
    #[serde(default, rename = "General")]
    general: General,
}

#[derive(Default, Deserialize)]
struct General {
    home_dir: Option<PathBuf>,
    console_language: Option<u8>,
}

#[derive(Deserialize)]
struct UsersFile {
    #[serde(rename = "Users")]
    users: UserGroup,
}

#[derive(Deserialize)]
struct UserGroup {
    user: Vec<User>,
}

#[derive(Deserialize)]
struct User {
    user_id: u32,
    player_index: Option<i32>,
}

fn profile_id(users: &[User]) -> Result<u32, &'static str> {
    let mut primary = users.iter().filter(|user| user.player_index == Some(1));
    if let Some(default) = primary.next() {
        if default.user_id == 0 || primary.next().is_some() {
            return Err(CHOOSE_PROFILE);
        }
        return Ok(default.user_id);
    }
    match users {
        [only] if only.user_id != 0 => Ok(only.user_id),
        _ => Err(CHOOSE_PROFILE),
    }
}

fn user_profile(data: &Path, home: &Path) -> Result<PathBuf, &'static str> {
    let id = match read_file(data, "users.json") {
        Ok(bytes) => profile_id(
            &serde_json::from_slice::<UsersFile>(&bytes)
                .map_err(|_| BAD_DATA)?
                .users
                .user,
        )?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let list = fs::read_dir(home).map_err(|_| CHOOSE_PROFILE)?;
            let mut eligible = Vec::new();
            for entry in list.take(MAX_SETS + 1).filter_map(Result::ok) {
                if entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && entry.path().join("trophy").is_dir()
                    && entry
                        .file_name()
                        .to_str()
                        .and_then(|name| name.parse::<u32>().ok())
                        .is_some_and(|id| id != 0)
                {
                    eligible.push(entry.path());
                }
            }
            let [only] = eligible.as_slice() else {
                return Err(CHOOSE_PROFILE);
            };
            let folder = only
                .join("trophy")
                .canonicalize()
                .map_err(|_| NO_PROGRESS)?;
            return folder.starts_with(only).then_some(folder).ok_or(BAD_DATA);
        }
        Err(_) => return Err(BAD_DATA),
    };
    let user = home.join(id.to_string());
    let trophy = user
        .join("trophy")
        .canonicalize()
        .map_err(|_| NO_PROGRESS)?;
    trophy.starts_with(user).then_some(trophy).ok_or(BAD_DATA)
}

fn trophy_nodes<'a, 'input: 'a>(
    xml: &'a roxmltree::Document<'input>,
) -> Result<Vec<(u32, roxmltree::Node<'a, 'input>)>, &'static str> {
    let root = xml.root_element();
    if !root.has_tag_name("trophyconf") {
        return Err(BAD_DATA);
    }
    let mut ids = BTreeSet::new();
    let mut trophies = Vec::new();
    for node in root.children().filter(|node| node.has_tag_name("trophy")) {
        let id = node
            .attribute("id")
            .and_then(|id| id.parse::<u32>().ok())
            .ok_or(BAD_DATA)?;
        if trophies.len() >= MAX_TROPHIES || !ids.insert(id) {
            return Err(BAD_DATA);
        }
        trophies.push((id, node));
    }
    Ok(trophies)
}

fn xml(data: &[u8]) -> Result<roxmltree::Document<'_>, &'static str> {
    let text = std::str::from_utf8(data)
        .map_err(|_| BAD_DATA)?
        .trim_start_matches('\u{feff}');
    roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            nodes_limit: 8_192,
            ..Default::default()
        },
    )
    .map_err(|_| BAD_DATA)
}

fn parse(catalogue: &[u8], progress: &[u8]) -> Result<Vec<Achievement>, &'static str> {
    let catalogue = xml(catalogue)?;
    let progress = xml(progress)?;
    let mut states = trophy_nodes(&progress)?
        .into_iter()
        .collect::<HashMap<_, _>>();
    let mut achievements = Vec::new();
    for (id, entry) in trophy_nodes(&catalogue)? {
        // A missing row in the user's save is unknown, even when the catalogue
        // names the trophy. Rows copied from TROPCONF have no unlockstate yet.
        let saved = states.remove(&id).ok_or(BAD_DATA)?;
        let unlocked = match saved.attribute("unlockstate") {
            Some("true" | "1") => true,
            None | Some("false" | "0") => false,
            _ => return Err(BAD_DATA),
        };
        let unlocked_at = unlocked
            .then(|| saved.attribute("timestamp")?.parse::<i64>().ok())
            .flatten()
            .filter(|timestamp| (1..=253_402_300_799).contains(timestamp));
        let child_text = |tag| {
            entry
                .children()
                .find(|child| child.has_tag_name(tag))
                .and_then(|child| child.text())
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let name = child_text("name");
        if name.is_empty() {
            return Err(BAD_DATA);
        }
        let secret = !unlocked
            && saved
                .attribute("hidden")
                .or_else(|| entry.attribute("hidden"))
                .is_some_and(|hide| matches!(hide, "yes" | "y" | "true" | "1"));
        achievements.push(Achievement {
            provider_id: entry.attribute("id").map(str::to_owned),
            name,
            description: child_text("detail"),
            icon: None,
            unlocked,
            unlocked_at,
            rarity: None,
            gamerscore: None,
            progress: None,
            secret,
        });
    }
    if achievements.is_empty() || !states.is_empty() {
        return Err(BAD_DATA);
    }
    Ok(achievements)
}

fn read_game(
    boot_dir: &Path,
    data_dir: &Path,
    cwd: &Path,
) -> Result<Vec<Achievement>, &'static str> {
    let sets = bound_sets(boot_dir)?;
    if sets.is_empty() {
        return Ok(Vec::new());
    }
    let data = data_dir.canonicalize().map_err(|_| NO_CATALOGUE)?;
    let config: Config = match read_file(&data, "config.json") {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| BAD_DATA)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Config::default(),
        Err(_) => return Err(BAD_DATA),
    };
    let mut scans = Vec::new();
    for id in sets {
        let folder = Path::new("trophy").join(&id).join("Xml");
        let lang = config.general.console_language.unwrap_or(1);
        let localized = folder.join(format!("TROP_{lang:02}.XML"));
        let catalogue = match read_file(&data, localized) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                read_file(&data, folder.join("TROP.XML")).map_err(|_| NO_CATALOGUE)?
            }
            Err(_) => return Err(BAD_DATA),
        };
        scans.push((id, catalogue));
    }
    let home = config
        .general
        .home_dir
        .filter(|dir| !dir.as_os_str().is_empty())
        .map_or_else(|| data.join("home"), |dir| cwd.join(dir))
        .canonicalize()
        .map_err(|_| NO_PROGRESS)?;
    let profile = user_profile(&data, &home)?;
    let mut trophies = Vec::new();
    for (id, catalogue) in scans {
        let progress = read_file(&profile, format!("{id}.xml")).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                NO_PROGRESS
            } else {
                BAD_DATA
            }
        })?;
        trophies.extend(parse(&catalogue, &progress)?);
    }
    Ok(trophies)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CATALOGUE: &[u8] = br#"<trophyconf>
        <trophy id="001"><name>First &amp; foremost</name><detail>Won</detail></trophy>
        <trophy id="004"><name>Riddle</name><detail>Hidden</detail></trophy>
        </trophyconf>"#;
    const PROGRESS: &[u8] = br#"<trophyconf>
        <trophy id="4" hidden="yes"/>
        <trophy id="1" unlockstate="true" timestamp="1700000000"/>
        </trophyconf>"#;

    fn binding(ids: &[&str]) -> Vec<u8> {
        let mut bytes = vec![0u8; 0x80];
        bytes[..4].copy_from_slice(&0xD294A018u32.to_be_bytes());
        bytes[24..32].copy_from_slice(&(ids.len() as u64).to_be_bytes());
        for id in ids {
            for (kind, value) in [
                (0x10u16, id.as_bytes()),
                (0x11, &[0u8; 12][..]),
                (0x12, &[0u8; 176][..]),
                (0x13, &[0u8; 16][..]),
            ] {
                bytes.extend(kind.to_be_bytes());
                bytes.extend((value.len() as u16).to_be_bytes());
                bytes.extend(value);
            }
            bytes.resize(bytes.len() + 0x98, 0);
        }
        bytes
    }

    #[test]
    fn npbind_uses_indexed_communication_ids() {
        let ids = ["NPWR12345_00", "NPWR98765_03"];
        let bytes = binding(&ids);
        assert_eq!(npbind_ids(&bytes), Ok(ids.to_vec()));
        assert_eq!(npbind_ids(&bytes[..bytes.len() - 0x98 - 1]), Err(IDENTITY));
        assert_eq!(npbind_ids(&binding(&["NPWR12345/00"])), Err(IDENTITY));
        let mut wrong = bytes;
        wrong[24..32].copy_from_slice(&u64::MAX.to_be_bytes());
        assert_eq!(npbind_ids(&wrong), Err(IDENTITY));
    }

    #[test]
    fn matches_states_and_secrets_by_real_id() {
        let list = parse(CATALOGUE, PROGRESS).unwrap();
        assert_eq!(list[0].name, "First & foremost");
        assert_eq!(list[0].unlocked_at, Some(1_700_000_000));
        assert!(list[0].unlocked && !list[0].secret);
        assert!(!list[1].unlocked && list[1].secret);
        assert_eq!(list[1].unlocked_at, None);
        assert_eq!(
            parse(CATALOGUE, br#"<trophyconf><trophy id="001"/></trophyconf>"#),
            Err(BAD_DATA)
        );
        assert_eq!(
            parse(
                CATALOGUE,
                br#"<trophyconf><trophy id="004"/><trophy id="004"/></trophyconf>"#
            ),
            Err(BAD_DATA)
        );
    }

    #[test]
    fn only_default_or_unambiguous_profile_is_valid() {
        let profile = |user_id, player_index| User {
            user_id,
            player_index,
        };
        assert_eq!(
            profile_id(&[profile(1000, Some(2)), profile(1001, Some(1))]),
            Ok(1001)
        );
        assert_eq!(profile_id(&[profile(1000, None)]), Ok(1000));
        assert_eq!(
            profile_id(&[profile(1000, None), profile(1001, Some(2))]),
            Err(CHOOSE_PROFILE)
        );
        assert_eq!(
            profile_id(&[profile(1000, Some(1)), profile(1001, Some(1))]),
            Err(CHOOSE_PROFILE)
        );
    }

    #[test]
    fn reads_localized_catalogue_and_the_configured_users_save() {
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = temp.join(format!(
            "aster-shadps4-trophy-test-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _temp = Temp(root.clone());
        let data = root.join("user");
        let content = root.join("game");
        let id = "NPWR12345_00";
        let write = |relative: &str, bytes: &[u8]| {
            let file = root.join(relative);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, bytes).unwrap();
        };
        write("game/eboot.bin", b"synthetic boot fixture");
        write("game/sce_sys/npbind.dat", &binding(&[id, "NPWR98765_00"]));
        write(
            "game/sce_sys/trophy/trophy00.trp",
            b"only pack presence is used",
        );
        write(
            "user/config.json",
            br#"{"General":{"home_dir":"profiles","console_language":5}}"#,
        );
        write("user/users.json", br#"{"Users":{"user":[{"user_id":1000,"player_index":2},{"user_id":1001,"player_index":1}]}}"#);
        write("user/trophy/NPWR12345_00/Xml/TROP_05.XML", CATALOGUE);
        write(
            "profiles/1000/trophy/NPWR12345_00.xml",
            br#"<trophyconf><trophy id="1"/><trophy id="4"/></trophyconf>"#,
        );
        write("profiles/1001/trophy/NPWR12345_00.xml", PROGRESS);
        let game_args = vec!["--game=game/eboot.bin".to_owned()];
        assert_eq!(boot_directory(&root, &game_args, None).unwrap(), content);
        assert_eq!(
            boot_directory(&root, &["--".to_owned(), game_args[0].clone()], None),
            Err(BOOT_FILE)
        );
        assert_eq!(
            boot_directory(&root, &[], Some("game/eboot.bin")).unwrap(),
            content
        );
        assert_eq!(bound_sets(&content), Ok(vec![id.to_owned()]));
        let list = read_game(&content, &data, &root).unwrap();
        assert!(list[0].unlocked && !list[1].unlocked);

        let progress = root.join("profiles/1001/trophy/NPWR12345_00.xml");
        fs::remove_file(&progress).unwrap();
        assert_eq!(read_game(&content, &data, &root), Err(NO_PROGRESS));
        write("user/users.json", br#"{"Users":{"user":[{"user_id":1000,"player_index":2},{"user_id":1001,"player_index":3}]}}"#);
        assert_eq!(read_game(&content, &data, &root), Err(CHOOSE_PROFILE));
    }
}
