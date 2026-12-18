//! Read Vita3K's already installed trophy files for the selected game and user.
use crate::model::{Achievement, Game, Launch};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

const PROFILE_NOT_FOUND: &str = "Vita3K profile not found";
const CHOOSE_USER: &str = "Choose an active user in Vita3K";
const NO_DATA: &str = "Vita3K trophy data is not available for this game";
const BAD_DATA: &str = "Vita3K saved trophy data is invalid";

const MAX_CONFIG: usize = 256 * 1024;
const MAX_XML: usize = 2 * 1024 * 1024;
const MAX_SFO: usize = 64 * 1024;
const MAX_ENTRIES: usize = 256;
const TROPHIES: usize = 128;
const MAX_GROUPS: usize = 16;
const GROUP_COUNTS: usize = 48;
const TIMESTAMPS: usize = GROUP_COUNTS + MAX_GROUPS * 4;
const GRADES: usize = TIMESTAMPS + TROPHIES * 8;
const PROGRESS_SIZE: usize = GRADES + TROPHIES * 4;
const PROGRESS_MAGIC: u32 = 0x12d5819a;

pub(crate) fn is_vita3k(game: &Game) -> bool {
    game.source == "custom"
        && !game.is_app()
        && matches!(&game.launch, Launch::Exe { path, .. }
            if Path::new(path).file_name().is_some_and(|name| name.eq_ignore_ascii_case("Vita3K.exe")))
}

pub(crate) fn get(game: &Game) -> Result<Vec<Achievement>, String> {
    read_game(game).map_err(str::to_owned)
}

fn read_game(game: &Game) -> Result<Vec<Achievement>, &'static str> {
    let Launch::Exe { path, args, cwd } = &game.launch else {
        return Err(NO_DATA);
    };
    if !is_vita3k(game) {
        return Err(NO_DATA);
    }
    let executable = Path::new(path);
    let exe_dir = executable
        .parent()
        .filter(|dir| dir.is_absolute())
        .and_then(|dir| dir.canonicalize().ok())
        .ok_or(PROFILE_NOT_FOUND)?;
    let working = cwd
        .as_deref()
        .map(Path::new)
        .filter(|path| path.is_absolute())
        .unwrap_or(&exe_dir);
    let roaming = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|path| path.join("Vita3K/Vita3K"));
    let (profile, config) = resolve_profile(&exe_dir, working, roaming.as_deref(), args)?;
    let app_root = scoped(&profile, Path::new("ux0/app")).ok_or(NO_DATA)?;
    let title = title_id(
        game.emulated_title_path.as_deref(),
        working,
        &app_root,
        args,
    )?;
    let user = active_user(&profile, config.user.as_deref())?;
    trophy_sets(&app_root, &title, &user, config.language)
}

#[derive(Default)]
struct VitaConfig {
    user: Option<String>,
    storage: Option<String>,
    language: Option<u8>,
}

fn resolve_profile(
    exe_dir: &Path,
    working: &Path,
    roaming: Option<&Path>,
    args: &[String],
) -> Result<(PathBuf, VitaConfig), &'static str> {
    let (storage, config) = profile_storage(exe_dir, working, roaming, args)?;
    let profile = storage.canonicalize().ok().filter(|path| path.is_dir()).ok_or(PROFILE_NOT_FOUND)?;
    Ok((profile, config))
}

pub(crate) fn launch_storage(executable: &Path) -> Result<PathBuf, &'static str> {
    let parent = executable.parent().filter(|dir| dir.is_absolute())
        .and_then(|dir| dir.canonicalize().ok()).ok_or(PROFILE_NOT_FOUND)?;
    let roaming = std::env::var_os("APPDATA").map(PathBuf::from).map(|path| path.join("Vita3K/Vita3K"));
    // The pinned SDL frontend resolves -r against the default config before processing -c.
    let (storage, _) = profile_storage(&parent, &parent, roaming.as_deref(), &[])?;
    if crate::emulators::rom_discovery::network_rom_path(&storage) { return Err(PROFILE_NOT_FOUND); }
    if !parent.join("portable").is_dir() && !storage.is_dir() && roaming.as_deref() != Some(&storage) {
        return Err(PROFILE_NOT_FOUND);
    }
    Ok(storage)
}

pub(crate) fn app_directory(executable: &Path) -> Option<PathBuf> {
    launch_storage(executable).ok()?.join("ux0/app").canonicalize().ok().filter(|path| path.is_dir())
}

fn profile_storage(
    exe_dir: &Path,
    working: &Path,
    roaming: Option<&Path>,
    args: &[String],
) -> Result<(PathBuf, VitaConfig), &'static str> {
    let portable = exe_dir.join("portable");
    let (config_dir, default_storage, force_portable) = if portable.is_dir() {
        let portable = scoped(exe_dir, Path::new("portable")).ok_or(PROFILE_NOT_FOUND)?;
        (portable.clone(), portable.join("fs"), true)
    } else {
        (
            exe_dir.to_owned(),
            roaming
                .filter(|path| path.is_absolute())
                .ok_or(PROFILE_NOT_FOUND)?
                .to_owned(),
            false,
        )
    };
    // Windows keeps config.yml next to the executable; portable mode keeps it inside portable/.
    let mut config = read_config(&config_dir.join("config.yml"), false)?;
    if let Some(value) = option(args, "-c", "--config-location")? {
        let explicit = working.join(value);
        let explicit = if explicit
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("yml"))
        {
            explicit
        } else {
            explicit.join("config.yml")
        };
        let extra = read_config(&explicit, true)?;
        config.user = extra.user.or(config.user);
        config.storage = extra.storage.or(config.storage);
        config.language = extra.language.or(config.language);
    }
    let storage = if force_portable {
        default_storage
    } else if let Some(path) = config.storage.as_deref() {
        working.join(path)
    } else {
        default_storage
    };
    Ok((storage, config))
}

fn option<'a>(
    args: &'a [String],
    short: &str,
    long: &str,
) -> Result<Option<&'a str>, &'static str> {
    let mut args = args
        .iter()
        .map(String::as_str)
        .take_while(|arg| *arg != "--");
    let mut result = None;
    while let Some(arg) = args.next() {
        let value = if arg == long || arg == short {
            Some(args.next().ok_or(BAD_DATA)?)
        } else {
            arg.split_once('=')
                .filter(|(flag, _)| *flag == long || *flag == short)
                .map(|(_, value)| value)
        };
        if let Some(value) = value {
            if value.is_empty() || result.replace(value).is_some() {
                return Err(BAD_DATA);
            }
        }
    }
    Ok(result)
}

fn read_config(path: &Path, required: bool) -> Result<VitaConfig, &'static str> {
    let Some(bytes) = read_file(path, MAX_CONFIG)? else {
        return if required {
            Err(PROFILE_NOT_FOUND)
        } else {
            Ok(VitaConfig::default())
        };
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| BAD_DATA)?
        .trim_start_matches('\u{feff}');
    let mut settings = BTreeMap::new();
    for line in text
        .lines()
        .filter(|line| !line.starts_with(char::is_whitespace))
    {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if matches!(key, "pref-path" | "user-id" | "sys-lang")
            && settings.insert(key, config_scalar(value)?).is_some()
        {
            return Err(BAD_DATA);
        }
    }
    Ok(VitaConfig {
        user: settings.remove("user-id").flatten(),
        storage: settings.remove("pref-path").flatten(),
        language: settings
            .remove("sys-lang")
            .flatten()
            .and_then(|value| value.parse::<u8>().ok())
            .filter(|&value| value < 100),
    })
}

// Only simple scalar values written by Vita3K's config serializer are relevant.
fn config_scalar(value: &str) -> Result<Option<String>, &'static str> {
    let value = value.trim();
    let scalar = if value.starts_with('"') {
        let mut parser = serde_json::Deserializer::from_str(value).into_iter::<String>();
        let result = parser.next().ok_or(BAD_DATA)?.map_err(|_| BAD_DATA)?;
        let tail = value[parser.byte_offset()..].trim();
        if !tail.is_empty() && !tail.starts_with('#') {
            return Err(BAD_DATA);
        }
        result
    } else if let Some(body) = value.strip_prefix('\'') {
        let (text, tail) = body.rsplit_once('\'').ok_or(BAD_DATA)?;
        let tail = tail.trim();
        if !tail.is_empty() && !tail.starts_with('#') {
            return Err(BAD_DATA);
        }
        text.replace("''", "'")
    } else {
        let value = if value.starts_with('#') {
            ""
        } else {
            value.split(" #").next().unwrap_or("")
        };
        if matches!(
            value.as_bytes().first(),
            Some(b'|' | b'>' | b'&' | b'*' | b'!' | b'[' | b'{')
        ) {
            return Err(BAD_DATA);
        }
        if matches!(value, "null" | "Null" | "NULL" | "~") {
            String::new()
        } else {
            value.to_owned()
        }
    };
    if scalar.chars().any(char::is_control) {
        return Err(BAD_DATA);
    }
    Ok((!scalar.is_empty()).then_some(scalar))
}

pub(crate) fn valid_title(title: &str) -> bool {
    title.len() == 9
        && title
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

fn title_id(
    selected: Option<&str>,
    working: &Path,
    installed: &Path,
    args: &[String],
) -> Result<String, &'static str> {
    let cli = option(args, "-r", "--installed-path")?;
    if let Some(title) = selected.and_then(|path| title_from_sfo(&working.join(path))) {
        // A launch explicitly targeting a different installed application is ambiguous.
        if cli.is_some_and(|value| cli_title(value, installed).as_deref() != Some(title.as_str())) {
            return Err(NO_DATA);
        }
        return Ok(title);
    }
    cli.and_then(|value| cli_title(value, installed))
        .ok_or(NO_DATA)
}

fn title_from_sfo(path: &Path) -> Option<String> {
    let path = if path.file_name()?.eq_ignore_ascii_case("eboot.bin") {
        path.parent()?
    } else {
        path
    };
    let directory = path.canonicalize().ok().filter(|path| path.is_dir())?;
    let sfo = scoped(&directory, Path::new("sce_sys/param.sfo"))?;
    let bytes = read_file(&sfo, MAX_SFO).ok()??;
    crate::emulators::ps3_text(&bytes, b"TITLE_ID").filter(|title| valid_title(title))
}

fn cli_title(value: &str, installed: &Path) -> Option<String> {
    if valid_title(value) {
        return Some(value.to_owned());
    }
    let directory = Path::new(value);
    if !directory.is_absolute() {
        return None;
    }
    let canonical = directory.canonicalize().ok()?;
    if canonical.parent()? != installed {
        return None;
    }
    let name = canonical.file_name()?.to_str()?;
    valid_title(name).then(|| name.to_owned())
}

fn valid_user(user: &str) -> bool {
    (2..=8).contains(&user.len()) && user.bytes().all(|byte| byte.is_ascii_digit())
}

fn active_user(profile: &Path, user: Option<&str>) -> Result<PathBuf, &'static str> {
    let root = scoped(profile, Path::new("ux0/user")).ok_or(CHOOSE_USER)?;
    let registered = |id: &str| {
        if !valid_user(id) {
            return None;
        }
        let folder = scoped(&root, Path::new(id)).filter(|path| path.is_dir())?;
        let xml = scoped(&folder, Path::new("user.xml"))?;
        let bytes = read_file(&xml, MAX_CONFIG).ok()??;
        let xml = xml_document(&bytes).ok()?;
        let user = xml.root_element();
        (user.has_tag_name("user") && user.attribute("id").is_none_or(|seen| seen == id))
            .then_some(folder)
    };
    if let Some(user) = user {
        return registered(user).ok_or(CHOOSE_USER);
    }
    let mut found = None;
    let entries = fs::read_dir(&root).map_err(|_| CHOOSE_USER)?;
    for (index, entry) in entries.enumerate() {
        if index >= MAX_ENTRIES {
            return Err(CHOOSE_USER);
        }
        let entry = entry.map_err(|_| CHOOSE_USER)?;
        if let Some(folder) = entry.file_name().to_str().and_then(registered) {
            if found.replace(folder).is_some() {
                return Err(CHOOSE_USER);
            }
        }
    }
    found.ok_or(CHOOSE_USER)
}

fn valid_trophy_set(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 12
        && bytes.starts_with(b"NPWR")
        && bytes[9] == b'_'
        && bytes[4..9].iter().all(u8::is_ascii_digit)
        && bytes[10..].iter().all(u8::is_ascii_digit)
}

fn trophy_sets(
    installed: &Path,
    title: &str,
    user: &Path,
    language: Option<u8>,
) -> Result<Vec<Achievement>, &'static str> {
    let id_root = scoped(installed, &Path::new(title).join("sce_sys/trophy")).ok_or(NO_DATA)?;
    let mut sets = Vec::new();
    let entries = fs::read_dir(&id_root).map_err(|_| NO_DATA)?;
    for (index, entry) in entries.enumerate() {
        if index >= MAX_ENTRIES {
            return Err(BAD_DATA);
        }
        let id = entry.map_err(|_| BAD_DATA)?.file_name();
        if let Some(id) = id.to_str().filter(|id| valid_trophy_set(id)) {
            if scoped(&id_root, &Path::new(id).join("TROPHY.TRP"))
                .is_some_and(|path| path.is_file())
            {
                sets.push(id.to_owned());
            }
        }
    }
    if sets.len() > 32 {
        return Err(BAD_DATA);
    }
    sets.sort_unstable();

    let mut trophies = Vec::new();
    for id in sets {
        let progress_path = Path::new("trophy/data").join(&id).join("TROPUSR.DAT");
        let conf_path = Path::new("trophy/conf").join(&id);
        let conf = scoped(user, &conf_path);
        let progress = scoped(user, &progress_path);
        match (conf, progress) {
            (None, None) => continue, // This game has not activated this particular set for this user.
            (Some(conf), Some(progress)) => {
                let catalogue = scoped(&conf, Path::new("TROPCONF.SFM")).ok_or(NO_DATA)?;
                let catalogue = read_file(&catalogue, MAX_XML)?.ok_or(NO_DATA)?;
                let descriptions = read_descriptions(&conf, language)?;
                let progress = read_file(&progress, PROGRESS_SIZE)?.ok_or(NO_DATA)?;
                trophies.extend(parse_set(&catalogue, descriptions.as_deref(), &progress)?);
            }
            _ => return Err(NO_DATA),
        }
    }
    if trophies.is_empty() {
        return Err(NO_DATA);
    }
    Ok(trophies)
}

fn read_descriptions(conf: &Path, language: Option<u8>) -> Result<Option<Vec<u8>>, &'static str> {
    let preferred = format!("TROP_{:02}.SFM", language.unwrap_or(1));
    for name in [preferred.as_str(), "TROP.SFM", "TROP_01.SFM"] {
        if let Some(path) = scoped(conf, Path::new(name)) {
            if let Some(data) = read_file(&path, MAX_XML)? {
                return Ok(Some(data));
            }
        }
    }
    Ok(None)
}

fn xml_document(data: &[u8]) -> Result<roxmltree::Document<'_>, &'static str> {
    let text = std::str::from_utf8(data)
        .map_err(|_| BAD_DATA)?
        .trim_start_matches('\u{feff}');
    roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            nodes_limit: 8192,
            ..Default::default()
        },
    )
    .map_err(|_| BAD_DATA)
}

fn trophy_nodes<'doc, 'text>(
    xml: &'doc roxmltree::Document<'text>,
) -> Result<BTreeMap<usize, roxmltree::Node<'doc, 'text>>, &'static str> {
    let root = xml.root_element();
    if !root.has_tag_name("trophyconf") {
        return Err(BAD_DATA);
    }
    let mut trophies = BTreeMap::new();
    for trophy in root.children().filter(|node| node.has_tag_name("trophy")) {
        let id = trophy
            .attribute("id")
            .and_then(|id| id.parse::<usize>().ok())
            .filter(|&id| id < TROPHIES)
            .ok_or(BAD_DATA)?;
        if trophies.insert(id, trophy).is_some() {
            return Err(BAD_DATA);
        }
    }
    Ok(trophies)
}

fn parse_set(
    catalogue: &[u8],
    descriptions: Option<&[u8]>,
    progress: &[u8],
) -> Result<Vec<Achievement>, &'static str> {
    let u32_at = |offset: usize| -> u32 {
        u32::from_le_bytes(progress[offset..offset + 4].try_into().unwrap())
    };
    if progress.len() != PROGRESS_SIZE
        || u32_at(0) != PROGRESS_MAGIC
        || u32_at(36) as usize > MAX_GROUPS
    {
        return Err(BAD_DATA);
    }
    let catalogue = xml_document(catalogue)?;
    let descriptions = descriptions.map(xml_document).transpose()?;
    let entries = trophy_nodes(&catalogue)?;
    let names = descriptions
        .as_ref()
        .map(trophy_nodes)
        .transpose()?
        .unwrap_or_default();
    if entries.is_empty()
        || entries.len() != u32_at(40) as usize
        || names.keys().any(|id| !entries.contains_key(id))
    {
        return Err(BAD_DATA);
    }
    let child_text = |node: roxmltree::Node<'_, '_>, tag| {
        node.children()
            .find(|child| child.has_tag_name(tag))
            .and_then(|child| child.text())
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let bit = |base, id: usize| (u32_at(base + id / 32 * 4) & (1u32 << (id % 32))) != 0;
    entries
        .into_iter()
        .map(|(id, entry)| {
            if !(1..=4).contains(&u32_at(GRADES + id * 4)) {
                return Err(BAD_DATA);
            }
            let text = |tag| {
                names
                    .get(&id)
                    .and_then(|node| child_text(*node, tag))
                    .or_else(|| child_text(entry, tag))
            };
            let unlocked = bit(4, id);
            let timestamp_offset = TIMESTAMPS + id * 8;
            let timestamp = u64::from_le_bytes(
                progress[timestamp_offset..timestamp_offset + 8]
                    .try_into()
                    .unwrap(),
            );
            let unlocked_at = (unlocked && (1..=253_402_300_799).contains(&timestamp))
                .then_some(timestamp as i64);
            let hidden = bit(20, id)
                || entry
                    .attribute("hidden")
                    .is_some_and(|value| matches!(value, "yes" | "y"));
            Ok(Achievement {
                provider_id: Some(id.to_string()),
                name: text("name").ok_or(NO_DATA)?,
                description: text("detail").unwrap_or_default(),
                icon: None,
                unlocked,
                unlocked_at,
                rarity: None,
                gamerscore: None,
                progress: None,
                secret: !unlocked && hidden,
            })
        })
        .collect()
}

fn scoped(root: &Path, relative: &Path) -> Option<PathBuf> {
    let mut path = root.to_owned();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return None;
        };
        path.push(part);
        let metadata = fs::symlink_metadata(&path).ok()?;
        if is_link(&metadata) {
            return None;
        }
    }
    let resolved = path.canonicalize().ok()?;
    resolved.starts_with(root).then_some(resolved)
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // A Windows junction is a reparse point even when Rust does not report a symlink.
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.is_symlink()
}

fn read_file(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, &'static str> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(BAD_DATA),
    };
    if !metadata.is_file() || is_link(&metadata) || metadata.len() > limit as u64 {
        return Err(BAD_DATA);
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| BAD_DATA)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| BAD_DATA)?;
    if bytes.len() > limit {
        return Err(BAD_DATA);
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const BASE: &str = "NPWR00123_00";
    const OTHER: &str = "NPWR00999_00";
    const TITLE: &str = "PCSE00042";
    const CONF: &[u8] =
        br#"<trophyconf><trophy id="0" hidden="yes"/><trophy id="35" hidden="no"/></trophyconf>"#;
    const NAMES: &[u8] = br#"<trophyconf><trophy id="35"><name>Unlocked</name><detail>Second</detail></trophy><trophy id="0"><name>Hidden</name><detail>First</detail></trophy></trophyconf>"#;

    fn progress() -> Vec<u8> {
        let mut value = vec![0; PROGRESS_SIZE];
        value[..4].copy_from_slice(&PROGRESS_MAGIC.to_le_bytes());
        value[8..12].copy_from_slice(&(1u32 << 3).to_le_bytes());
        value[20..24].copy_from_slice(&1u32.to_le_bytes());
        value[36..40].copy_from_slice(&1u32.to_le_bytes());
        value[40..44].copy_from_slice(&2u32.to_le_bytes());
        value[48..52].copy_from_slice(&2u32.to_le_bytes());
        value[GRADES] = 4;
        value[GRADES + 35 * 4] = 3;
        value[TIMESTAMPS + 35 * 8..TIMESTAMPS + 36 * 8]
            .copy_from_slice(&1_701_234_567u64.to_le_bytes());
        value
    }

    #[test]
    fn joins_vita_progress_by_trophy_id_and_preserves_hidden_state() {
        let data = progress();
        let trophies = parse_set(CONF, Some(NAMES), &data).unwrap();
        assert_eq!(trophies.len(), 2);
        assert_eq!(trophies[0].name, "Hidden");
        assert!(!trophies[0].unlocked && trophies[0].secret);
        assert_eq!(trophies[1].name, "Unlocked");
        assert!(trophies[1].unlocked && !trophies[1].secret);
        assert_eq!(trophies[1].unlocked_at, Some(1_701_234_567));
    }

    #[test]
    fn refuses_wrong_magic_format_size_count_or_metadata_id() {
        let data = progress();
        assert_eq!(
            parse_set(CONF, Some(NAMES), &data[..data.len() - 1]),
            Err(BAD_DATA)
        );
        let mut broken = data.clone();
        broken[0] = 0;
        assert_eq!(parse_set(CONF, Some(NAMES), &broken), Err(BAD_DATA));
        broken = data.clone();
        broken[40] = 1;
        assert_eq!(parse_set(CONF, Some(NAMES), &broken), Err(BAD_DATA));
        let bad = br#"<trophyconf><trophy id="35"/><trophy id="35"/></trophyconf>"#;
        assert_eq!(parse_set(bad, Some(NAMES), &data), Err(BAD_DATA));
        let other =
            br#"<trophyconf><trophy id="36"><name>Different game</name></trophy></trophyconf>"#;
        assert_eq!(parse_set(CONF, Some(other), &data), Err(BAD_DATA));
        assert_eq!(parse_set(CONF, None, &data), Err(NO_DATA));
    }

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir();
            loop {
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = root.join(format!("aster-vita-trophies-{}-{id}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path.canonicalize().unwrap()),
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(err) => panic!("cannot create trophy fixture: {err}"),
                }
            }
        }

        fn put(&self, file: &str, bytes: &[u8]) -> PathBuf {
            let file = self.0.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, bytes).unwrap();
            file
        }

        fn installed(&self, id: &str, trophies: &str) {
            self.put(
                &format!("portable/fs/ux0/app/{id}/sce_sys/trophy/{trophies}/TROPHY.TRP"),
                b"synthetic marker",
            );
        }

        fn register(&self, user: &str) {
            let xml = format!(r#"<user id="{user}" name="Fixture"/>"#);
            self.put(
                &format!("portable/fs/ux0/user/{user}/user.xml"),
                xml.as_bytes(),
            );
        }

        fn save(&self, user: &str, set: &str) {
            let trophy = format!("portable/fs/ux0/user/{user}/trophy");
            self.put(&format!("{trophy}/data/{set}/TROPUSR.DAT"), &progress());
            self.put(&format!("{trophy}/conf/{set}/TROPCONF.SFM"), CONF);
            self.put(&format!("{trophy}/conf/{set}/TROP.SFM"), NAMES);
        }

        fn launch(&self, args: Vec<String>) -> Game {
            let exe = self.put("Vita3K.exe", b"synthetic, never executed");
            Game::new(
                "custom",
                "vita-fixture",
                "Fixture",
                Launch::Exe {
                    path: exe.to_string_lossy().into_owned(),
                    args,
                    cwd: None,
                },
            )
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // Only this process-created, uniquely named fixture tree is removed.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_the_selected_games_installed_set_and_only_the_active_user() {
        let fixture = Fixture::new();
        fixture.installed(TITLE, BASE);
        fixture.installed("PCSE99999", OTHER);
        fixture.register("00");
        fixture.register("01");
        fixture.save("00", BASE);
        fixture.save("01", OTHER);
        let game = fixture.launch(vec!["--installed-path".into(), TITLE.into()]);
        assert!(is_vita3k(&game));
        fixture.put(
            "portable/config.yml",
            b"user-id: \"01\"\npref-path: \"Z:\\\\must-not-be-read\"\n",
        );
        assert_eq!(get(&game), Err(NO_DATA.into()));
        fixture.put("portable/config.yml", b"user-id: '00'\n");
        assert_eq!(get(&game).unwrap()[1].name, "Unlocked");
        fixture.put("portable/config.yml", b"user-id: ''\n");
        assert_eq!(get(&game), Err(CHOOSE_USER.into()));
        fixture.put("portable/config.yml", b"user-id: '07'\n");
        assert_eq!(get(&game), Err(CHOOSE_USER.into()));
    }

    #[test]
    fn reads_title_id_from_saved_folder_and_rejects_conflicting_cli_id() {
        let fixture = Fixture::new();
        fixture.installed(TITLE, BASE);
        fixture.register("02");
        fixture.save("02", BASE);
        let mut bytes = vec![0; 56];
        bytes[..4].copy_from_slice(b"\0PSF");
        bytes[4..8].copy_from_slice(&0x101u32.to_le_bytes());
        bytes[8] = 36;
        bytes[12] = 46;
        bytes[16] = 1;
        bytes[22..24].copy_from_slice(&0x0204u16.to_le_bytes());
        bytes[24] = 10;
        bytes[28] = 10;
        bytes[36..45].copy_from_slice(b"TITLE_ID\0");
        bytes[46..55].copy_from_slice(TITLE.as_bytes());
        let sfo = fixture.put("input/game/sce_sys/param.sfo", &bytes);
        let selected = sfo
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let mut game = fixture.launch(Vec::new());
        game.emulated_title_path = Some(selected.clone());
        assert_eq!(get(&game).unwrap().len(), 2);
        let mut game = fixture.launch(vec!["-r".into(), "PCSE99999".into()]);
        game.emulated_title_path = Some(selected);
        assert_eq!(get(&game), Err(NO_DATA.into()));
    }

    #[test]
    fn title_and_user_arguments_cannot_choose_another_installation() {
        let fixture = Fixture::new();
        let game = fixture.launch(vec!["--".into(), "--installed-path".into(), TITLE.into()]);
        assert!(is_vita3k(&game));
        assert_eq!(
            option(
                &["--".into(), "-r".into(), TITLE.into()],
                "-r",
                "--installed-path"
            ),
            Ok(None)
        );
        assert_eq!(
            option(
                &[
                    "-r".into(),
                    TITLE.into(),
                    format!("--installed-path={TITLE}")
                ],
                "-r",
                "--installed-path"
            ),
            Err(BAD_DATA)
        );
        assert!(!valid_trophy_set("../NPWR00123_00"));
        assert_eq!(
            config_scalar(r#""D:\\Vita games\\profile" # fixture"#)
                .unwrap()
                .as_deref(),
            Some(r"D:\Vita games\profile")
        );
        assert_eq!(config_scalar("*other_profile"), Err(BAD_DATA));
    }
}
