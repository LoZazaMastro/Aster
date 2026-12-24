//! RPCS3's local trophy data, read without modifying the emulator profile.
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::model::{Achievement, Game, Launch};

const MAX_SIZE: usize = 2 * 1024 * 1024;
const MAX_TROPHIES: usize = 1000;
const BAD_XML: &str = "Invalid RPCS3 trophy configuration";
const BAD_PROGRESS: &str = "Invalid RPCS3 trophy progress";
const UNIX_EPOCH_TICKS: u64 = 62_135_596_800_000_000;
const PROFILE_REQUIRED: &str = "Choose your RPCS3 trophy folder in Settings";
const NO_PROGRESS: &str = "RPCS3 has not saved trophies for this game";
const NO_IDENTITY: &str = "RPCS3 trophy identity unavailable";

fn valid_npwr(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() == 12 && b.starts_with(b"NPWR") && b[9] == b'_'
        && b[4..9].iter().all(u8::is_ascii_digit) && b[10..].iter().all(u8::is_ascii_digit)
}

fn be32(data: &[u8], pos: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(pos..pos.checked_add(4)?)?.try_into().ok()?))
}

fn be64(data: &[u8], pos: usize) -> Option<u64> {
    Some(u64::from_be_bytes(data.get(pos..pos.checked_add(8)?)?.try_into().ok()?))
}

fn states(data: &[u8]) -> Result<HashMap<u32, (bool, Option<i64>)>, &'static str> {
    if data.len() > MAX_SIZE || be32(data, 0) != Some(0x818f54ad) { return Err(BAD_PROGRESS); }
    let tables = be32(data, 8).ok_or(BAD_PROGRESS)? as usize;
    if !(1..=16).contains(&tables) { return Err(BAD_PROGRESS); }
    let header_end = 48 + tables * 32;
    if header_end > data.len() { return Err(BAD_PROGRESS); }
    let mut found = None;
    for table in (48..header_end).step_by(32) {
        if be32(data, table) != Some(6) { continue; }
        if found.is_some() || be32(data, table + 4) != Some(0x60) { return Err(BAD_PROGRESS); }
        let count = be32(data, table + 12).ok_or(BAD_PROGRESS)? as usize;
        let offset = usize::try_from(be64(data, table + 16).ok_or(BAD_PROGRESS)?).map_err(|_| BAD_PROGRESS)?;
        if count > MAX_TROPHIES || offset < header_end { return Err(BAD_PROGRESS); }
        let end = offset.checked_add(count * 0x70).ok_or(BAD_PROGRESS)?;
        let rows = data.get(offset..end).ok_or(BAD_PROGRESS)?;
        let mut parsed = HashMap::with_capacity(count);
        for row in rows.chunks_exact(0x70) {
            if be32(row, 0) != Some(6) || be32(row, 4) != Some(0x60) { return Err(BAD_PROGRESS); }
            let id = be32(row, 16).ok_or(BAD_PROGRESS)?;
            let unlocked = match be32(row, 20) { Some(0) => false, Some(1) => true, _ => return Err(BAD_PROGRESS) };
            let unlocked_at = if unlocked {
                be64(row, 40).and_then(|ticks| ticks.checked_sub(UNIX_EPOCH_TICKS)).map(|ticks| (ticks / 1_000_000) as i64)
            } else { None };
            if parsed.insert(id, (unlocked, unlocked_at)).is_some() { return Err(BAD_PROGRESS); }
        }
        found = Some(parsed);
    }
    found.ok_or(BAD_PROGRESS)
}

fn parse(conf: &[u8], progress: &[u8], expected: &str) -> Result<Vec<Achievement>, &'static str> {
    if conf.len() > MAX_SIZE { return Err(BAD_XML); }
    let input = std::str::from_utf8(conf).map_err(|_| BAD_XML)?.trim_start_matches('\u{feff}');
    let xml = roxmltree::Document::parse(input).map_err(|_| BAD_XML)?;
    let root = xml.root_element();
    if !root.has_tag_name("trophyconf") { return Err(BAD_XML); }
    if root.children().find(|node| node.has_tag_name("npcommid")).and_then(|node| node.text())
        .is_some_and(|value| !value.trim().eq_ignore_ascii_case(expected)) {
        return Err(BAD_XML);
    }
    let mut progress = states(progress)?;
    let mut trophies = Vec::new();
    for node in root.children().filter(|node| node.has_tag_name("trophy")) {
        if trophies.len() >= MAX_TROPHIES { return Err(BAD_XML); }
        let id: u32 = node.attribute("id").and_then(|id| id.parse().ok()).ok_or(BAD_XML)?;
        let (unlocked, unlocked_at) = progress.remove(&id).ok_or(BAD_PROGRESS)?;
        let child_text = |tag: &str| node.children().find(|child| child.has_tag_name(tag))
            .and_then(|child| child.text()).unwrap_or_default().trim().to_owned();
        let name = child_text("name");
        if name.is_empty() { return Err(BAD_XML); }
        let secret = !unlocked && node.attribute("hidden")
            .is_some_and(|value| value.starts_with(['y', 'Y']));
        trophies.push(Achievement { provider_id: Some(id.to_string()), name, description: child_text("detail"), icon: None, unlocked, unlocked_at,
            rarity: None, gamerscore: None, progress: None, secret });
    }
    if !progress.is_empty() { return Err(BAD_PROGRESS); }
    Ok(trophies)
}

pub fn is_rpcs3(game: &Game) -> bool {
    matches!(&game.launch, Launch::Exe { path, .. }
        if Path::new(path).file_name().is_some_and(|name| name.eq_ignore_ascii_case("rpcs3.exe")))
}

fn boot_source(game: &Game) -> Option<PathBuf> {
    let Launch::Exe { args, .. } = &game.launch else { return None };
    let title_directory = |path: &Path| -> Option<PathBuf> {
        if !path.is_absolute() { return None; }
        if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("iso")) && path.is_file() {
            return path.canonicalize().ok();
        }
        if path.file_name()?.eq_ignore_ascii_case("EBOOT.BIN") && path.is_file() {
            let parent = path.parent()?;
            if !parent.file_name()?.eq_ignore_ascii_case("USRDIR") { return None; }
            return parent.parent()?.canonicalize().ok();
        }
        [path.to_path_buf(), path.join("PS3_GAME")].into_iter().find(|directory|
            directory.join("USRDIR/EBOOT.BIN").is_file())?.canonicalize().ok()
    };
    if let Some(directory) = game.emulated_title_path.as_deref().and_then(|path| title_directory(Path::new(path))) {
        return Some(directory);
    }
    let mut matches = args.iter().take_while(|arg| arg.as_str() != "--")
        .filter_map(|arg| title_directory(Path::new(arg)));
    let directory = matches.next()?;
    matches.all(|other| other == directory).then_some(directory)
}

fn valid_user(id: &str) -> bool {
    id.len() == 8 && id.bytes().all(|byte| byte.is_ascii_digit()) && id != "00000000"
}

fn emudeck_trophies(home: &Path) -> Option<PathBuf> {
    let root = home.parent()?.parent()?.parent()?.parent()?;
    if !root.join("roms").is_dir() || !root.join("bios").is_dir() ||
        !root.join("storage/rpcs3/dev_hdd0/home").canonicalize().ok()?.eq(home) {
        return None;
    }
    root.join("saves/rpcs3/trophy").canonicalize().ok()
}

pub fn profile(folder: &Path) -> Option<PathBuf> {
    if !folder.is_absolute() { return None; }
    let trophies = if folder.file_name()?.eq_ignore_ascii_case("trophy") { folder.to_owned() } else { folder.join("trophy") };
    let user = trophies.parent()?;
    let home = user.parent()?;
    if !valid_user(user.file_name()?.to_str()?) || !home.file_name()?.eq_ignore_ascii_case("home") {
        let root = trophies.parent()?.parent()?.parent()?;
        let home = root.join("storage/rpcs3/dev_hdd0/home").canonicalize().ok()?;
        let selected = trophies.canonicalize().ok()?;
        return emudeck_trophies(&home).filter(|actual| *actual == selected && actual.is_dir());
    }
    let home = home.canonicalize().ok()?;
    let user = user.canonicalize().ok()?;
    if user.parent()? != home { return None; }
    let resolved = trophies.canonicalize().ok()?;
    let expected = user.join("trophy");
    (resolved.is_dir() && (resolved == expected || emudeck_trophies(&home).is_some_and(|path| path == resolved)))
        .then_some(resolved)
}

fn read_limited(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?.take((MAX_SIZE + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_SIZE {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

fn vfs_value(value: &str) -> Option<String> {
    let value = value.trim();
    if value.starts_with('"') { return serde_json::from_str(value).ok(); }
    if value.starts_with('\'') { return Some(value.strip_prefix('\'')?.strip_suffix('\'')?.replace("''", "'")); }
    if value.starts_with(['|', '>', '&', '*', '[', '{']) { return None; }
    Some(value.split(" #").next()?.trim().to_owned())
}

fn hdd0(root: &Path) -> Option<PathBuf> {
    let mut emulator_dir = String::new();
    let mut target = None;
    match read_limited(&root.join("config/vfs.yml")) {
        Ok(data) => {
            let text = std::str::from_utf8(&data).ok()?;
            for line in text.trim_start_matches('\u{feff}').lines() {
                if let Some(value) = line.strip_prefix("$(EmulatorDir):") {
                    emulator_dir = vfs_value(value)?;
                }
                if let Some(value) = line.strip_prefix("/dev_hdd0/:") {
                    target = Some(vfs_value(value)?);
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    let emulator_dir = if emulator_dir.is_empty() { root } else { Path::new(&emulator_dir) };
    let target = match target.as_deref().filter(|path| !path.is_empty()) {
        Some(path) if path.starts_with("$(EmulatorDir)") =>
            emulator_dir.join(path.trim_start_matches("$(EmulatorDir)").trim_start_matches(['\\', '/'])),
        Some(path) => PathBuf::from(path),
        None => emulator_dir.join("dev_hdd0"),
    };
    target.is_absolute().then_some(target)
}

fn active_user(root: &Path) -> Option<String> {
    let data = match read_limited(&root.join("GuiConfigs/persistent_settings.dat")) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some("00000001".into()),
        Err(_) => return None,
    };
    let text = std::str::from_utf8(&data).ok()?.trim_start_matches('\u{feff}');
    let mut users = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') { users = line == "[Users]"; }
        if let Some((_, value)) = line.split_once('=').filter(|(key, _)| users && key.trim() == "active_user") {
            let value = value.trim().trim_matches('"');
            return if value.is_empty() { Some("00000001".into()) } else { valid_user(value).then(|| value.to_owned()) };
        }
    }
    Some("00000001".into())
}

fn launch_user(args: &[String], directory: &Path) -> Option<String> {
    let mut args = args.iter().map(String::as_str).take_while(|arg| *arg != "--");
    let mut active = None;
    while let Some(arg) = args.next() {
        let value = if arg == "--user-id" { Some(args.next()?) } else { arg.strip_prefix("--user-id=") };
        if let Some(value) = value {
            if !valid_user(value) { return None; }
            active = Some(value);
        }
    }
    active.map(str::to_owned).or_else(|| active_user(directory))
}

fn scoped_read(dir: &Path, name: &str) -> Result<Vec<u8>, String> {
    let file = dir.join(name).canonicalize().map_err(|_| "RPCS3 has not saved trophies for this game")?;
    if file.parent() != Some(dir) || !file.is_file() { return Err("Invalid RPCS3 profile".into()); }
    read_limited(&file).map_err(|_| BAD_PROGRESS.into())
}

fn trophy_ids(game: &Game) -> Result<Vec<String>, String> {
    let directory = boot_source(game).ok_or("Import this game with its RPCS3 boot file first")?;
    if directory.is_file() {
        return crate::rom_signatures::ps3_iso_trophy_ids(&directory, valid_npwr).ok_or(NO_IDENTITY.into());
    }
    let ids = std::fs::read_dir(directory.join("TROPDIR")).map_err(|_| NO_IDENTITY)?;
    let ids: Vec<_> = ids.take(513).collect::<Result<Vec<_>, _>>().map_err(|_| NO_IDENTITY)?;
    if ids.len() > 512 { return Err(NO_IDENTITY.into()); }
    Ok(ids.into_iter().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        (valid_npwr(&name) && entry.path().join("TROPHY.TRP").is_file()).then_some(name)
    }).collect())
}

fn launch_profile(game: &Game) -> Option<PathBuf> {
    let Launch::Exe { path, args, .. } = &game.launch else { return None };
    let emulator = Path::new(path).canonicalize().ok()?;
    let root = crate::emulator_bios::rpcs3_data_root(emulator.parent()?,
        std::env::var_os("RPCS3_CONFIG_DIR").as_deref())?;
    let user = launch_user(args, &root)?;
    profile(&hdd0(&root)?.join("home").join(user))
}

pub fn get(game: &Game, folder: &str) -> Result<Vec<Achievement>, String> {
    let mut ids = trophy_ids(game)?;
    if ids.is_empty() { return Err(NO_IDENTITY.into()); }
    ids.sort_unstable();
    ids.dedup();
    let selected = (!folder.is_empty()).then(|| profile(Path::new(folder))).flatten();
    let launch = launch_profile(game);
    if selected.is_none() && launch.is_none() { return Err(PROFILE_REQUIRED.into()); }
    let mut trophies = Vec::new();
    for id in ids {
        let Some((root, trophy)) = [selected.as_ref(), launch.as_ref()].into_iter().flatten()
            .find_map(|root| root.join(&id).canonicalize().ok().map(|directory| (root, directory)))
        else { continue };
        if trophy.parent() != Some(root.as_path()) || trophy.file_name() != Some(std::ffi::OsStr::new(&id)) {
            return Err("Invalid RPCS3 profile".into());
        }
        let conf = scoped_read(&trophy, "TROPCONF.SFM")?;
        let progress = scoped_read(&trophy, "TROPUSR.DAT")?;
        let mut set = parse(&conf, &progress, &id)?;
        // Pictures never decide whether the list is shown: without them each row keeps the plain trophy.
        attach_icons(&mut set, &trophy, &id, &mut || game_archive(game, &id), &icon_cache());
        trophies.extend(set);
    }
    if trophies.is_empty() { Err(NO_PROGRESS.into()) } else { Ok(trophies) }
}

const MAX_ICON: usize = 4 * 1024 * 1024;
const MAX_ARCHIVE: u32 = 96 * 1024 * 1024;
const TRP_MAGIC: u32 = 0xDCA2_4D00;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Aster's own copies of the trophy pictures, one folder per set. The page may show files from here
/// (lib.rs adds it to the asset scope), never from the emulator's profile itself.
pub(crate) fn icon_cache() -> PathBuf {
    crate::paths::get().cache().join("trophy-icons")
}

/// Whether a notice's picture is one of those copies.
pub(crate) fn is_cached_icon(path: &str) -> bool {
    let path = Path::new(path);
    path.is_absolute() && !path.components().any(|part| matches!(part, std::path::Component::ParentDir))
        && path.starts_with(icon_cache())
}

/// The game's own TROPHY.TRP for this set, from its folder or its disc image.
fn game_archive(game: &Game, id: &str) -> Option<Vec<u8>> {
    let source = boot_source(game)?;
    if source.is_file() {
        return crate::rom_signatures::ps3_iso_trophy_archive(&source, id, MAX_ARCHIVE);
    }
    let file = source.join("TROPDIR").join(id).join("TROPHY.TRP");
    let mut bytes = Vec::new();
    File::open(file).ok()?.take(u64::from(MAX_ARCHIVE) + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= MAX_ARCHIVE as usize).then_some(bytes)
}

/// The files packed in a TROPHY.TRP, by name. The layout is the one RPCS3's TRP loader reads
/// (Loader/TRP.h): a 64-byte header, then one 64-byte entry per file with its name, offset and size.
fn trp_files(data: &[u8]) -> Option<Vec<(String, &[u8])>> {
    if be32(data, 0)? != TRP_MAGIC { return None; }
    let count = be32(data, 16)? as usize;
    let element = be32(data, 20)? as usize;
    if count == 0 || count > 4096 || element < 0x40 { return None; }
    let mut files = Vec::with_capacity(count);
    for index in 0..count {
        let start = index.checked_mul(element)?.checked_add(0x40)?;
        let entry = data.get(start..start.checked_add(0x40)?)?;
        let name = &entry[..32];
        let name = &name[..name.iter().position(|&byte| byte == 0).unwrap_or(32)];
        let name = std::str::from_utf8(name).ok()?.to_owned();
        let offset = usize::try_from(be64(entry, 32)?).ok()?;
        let size = usize::try_from(be64(entry, 40)?).ok()?;
        files.push((name, data.get(offset..offset.checked_add(size)?)?));
    }
    Some(files)
}

fn write_icon(target: &Path, bytes: &[u8]) -> bool {
    if !bytes.starts_with(PNG) || bytes.len() > MAX_ICON { return false; }
    let Some(folder) = target.parent() else { return false };
    if std::fs::create_dir_all(folder).is_err() { return false; }
    static SERIAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = target.with_extension(format!("{}-{serial}.tmp", std::process::id()));
    if std::fs::write(&temp, bytes).is_ok() && std::fs::rename(&temp, target).is_ok() { return true; }
    let _ = std::fs::remove_file(&temp);
    false
}

/// Each trophy's picture, as RPCS3's own trophy manager finds it: TROPnnn.PNG in the set's folder,
/// which RPCS3 fills from the game's TROPHY.TRP the first time the game registers its trophies. A
/// picture missing there is taken from the game's TROPHY.TRP itself. Hidden trophies still locked
/// get none, so the list never shows what they are.
fn attach_icons(trophies: &mut [Achievement], set: &Path, id: &str,
    archive: &mut dyn FnMut() -> Option<Vec<u8>>, cache: &Path) {
    use std::sync::{Mutex, OnceLock};
    // A set whose archive was read once and still lacks a picture is not read again every few seconds.
    static TRIED: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    let tried = TRIED.get_or_init(Default::default);
    let folder = cache.join(id);
    let mut packed: Option<Option<Vec<u8>>> = None;
    for trophy in trophies.iter_mut() {
        if trophy.secret && !trophy.unlocked { continue; }
        let Some(number) = trophy.provider_id.as_deref().and_then(|id| id.parse::<u32>().ok()) else { continue };
        let name = format!("TROP{number:03}.PNG");
        let target = folder.join(&name);
        let copied = std::fs::metadata(&target).ok().filter(|meta| meta.is_file() && meta.len() > 0).map(|meta| meta.len());
        let original = set.join(&name).canonicalize().ok()
            .filter(|file| file.parent() == Some(set) && file.is_file());
        let ready = match original {
            // A patched set can change a picture: the copy follows the original's size.
            Some(file) => match std::fs::metadata(&file) {
                Ok(meta) if copied == Some(meta.len()) => true,
                Ok(_) => read_limited(&file).is_ok_and(|bytes| write_icon(&target, &bytes)) || copied.is_some(),
                Err(_) => copied.is_some(),
            },
            None if copied.is_some() => true,
            None => {
                if packed.is_none() && tried.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_owned()) {
                    packed = Some(archive());
                }
                packed.as_ref().and_then(Option::as_deref).and_then(trp_files)
                    .and_then(|files| files.into_iter().find(|(file, _)| file.eq_ignore_ascii_case(&name)))
                    .is_some_and(|(_, bytes)| write_icon(&target, bytes))
            }
        };
        if ready { trophy.icon = Some(target.to_string_lossy().into_owned()); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn resolves_a_redirected_virtual_disk_and_the_launch_user() {
        let temporary = std::env::temp_dir().canonicalize().unwrap();
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = temporary.join(format!("aster-rpcs3-trophies-{}-{stamp}", std::process::id()));
        let emulator = root.join("RPCS3");
        let hdd_home = root.join("Emulation/storage/rpcs3/dev_hdd0/home");
        fs::create_dir_all(emulator.join("config")).unwrap();
        fs::create_dir_all(emulator.join("GuiConfigs")).unwrap();
        fs::create_dir_all(hdd_home.join("00000004/trophy")).unwrap();
        fs::create_dir_all(hdd_home.join("00000001/trophy")).unwrap();
        fs::write(emulator.join("config/vfs.yml"), "/dev_hdd0/: $(EmulatorDir)../Emulation/storage/rpcs3/dev_hdd0\n").unwrap();
        fs::write(emulator.join("GuiConfigs/persistent_settings.dat"), "[Users]\nactive_user=00000004\n").unwrap();
        assert_eq!(hdd0(&emulator).unwrap().canonicalize().unwrap(), hdd_home.parent().unwrap());
        assert_eq!(launch_user(&[], &emulator).as_deref(), Some("00000004"));
        assert_eq!(launch_user(&["--user-id=00000001".into()], &emulator).as_deref(), Some("00000001"));
        assert!(launch_user(&["--user-id".into(), "00000000".into()], &emulator).is_none());
        assert!(profile(&hdd_home.join("00000004")).is_some());
        assert_eq!(root.canonicalize().unwrap().parent(), Some(temporary.as_path()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn joins_trophies_by_id_and_rejects_truncated_progress() {
        fn put32(bytes: &mut [u8], pos: usize, value: u32) { bytes[pos..pos + 4].copy_from_slice(&value.to_be_bytes()); }
        fn put64(bytes: &mut [u8], pos: usize, value: u64) { bytes[pos..pos + 8].copy_from_slice(&value.to_be_bytes()); }
        let xml = br#"<trophyconf><npcommid>NPWR12345_00</npcommid><trophy id="000" hidden="yes"><name>Secret</name><detail>A</detail></trophy><trophy id="001" hidden="n"><name>First</name><detail>B</detail></trophy></trophyconf>"#;
        let offset = 80;
        let mut data = vec![0; offset + 2 * 0x70];
        put32(&mut data, 0, 0x818f54ad);
        put32(&mut data, 8, 1);
        put32(&mut data, 48, 6);
        put32(&mut data, 52, 0x60);
        put32(&mut data, 60, 2);
        put64(&mut data, 64, offset as u64);
        for (index, id) in [1, 0].into_iter().enumerate() {
            let row = offset + index * 0x70;
            put32(&mut data, row, 6);
            put32(&mut data, row + 4, 0x60);
            put32(&mut data, row + 16, id);
        }
        put32(&mut data, offset + 20, 1);
        put64(&mut data, offset + 40, UNIX_EPOCH_TICKS + 1_700_000_000_000_000);
        let list = parse(xml, &data, "NPWR12345_00").unwrap();
        assert!(!list[0].unlocked && list[0].secret);
        assert_eq!(list[1].unlocked_at, Some(1_700_000_000));
        assert!(parse(xml, &data, "NPWR54321_00").is_err());
        assert!(parse(xml, &data[..data.len() - 1], "NPWR12345_00").is_err());
        put32(&mut data, offset + 0x70 + 16, 1);
        assert!(parse(xml, &data, "NPWR12345_00").is_err());
        assert!(valid_npwr("NPWR12345_00"));
        assert!(!valid_npwr("../NPWR12345_00"));
    }

    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut data = vec![0; 0x40 + files.len() * 0x40];
        data[..4].copy_from_slice(&TRP_MAGIC.to_be_bytes());
        data[16..20].copy_from_slice(&(files.len() as u32).to_be_bytes());
        data[20..24].copy_from_slice(&0x40u32.to_be_bytes());
        for (index, (name, body)) in files.iter().enumerate() {
            let entry = 0x40 + index * 0x40;
            let offset = data.len() as u64;
            data[entry..entry + name.len()].copy_from_slice(name.as_bytes());
            data[entry + 32..entry + 40].copy_from_slice(&offset.to_be_bytes());
            data[entry + 40..entry + 48].copy_from_slice(&(body.len() as u64).to_be_bytes());
            data.extend_from_slice(body);
        }
        data
    }

    #[test]
    fn trophy_pictures_come_from_the_set_folder_then_the_game_archive() {
        let row = |id: &str, unlocked, secret| Achievement { provider_id: Some(id.into()), name: id.into(),
            description: String::new(), icon: None, unlocked, unlocked_at: None, rarity: None, gamerscore: None,
            progress: None, secret };
        let picture = |tag: u8| [PNG, &[tag; 8][..]].concat();
        let root = std::env::temp_dir().canonicalize().unwrap()
            .join(format!("aster-rpcs3-icons-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        let set = root.join("NPWR12345_00");
        fs::create_dir_all(&set).unwrap();
        let set = set.canonicalize().unwrap();
        fs::write(set.join("TROP000.PNG"), picture(1)).unwrap();
        let packed = archive(&[("TROPCONF.SFM", &b"<x/>"[..]), ("TROP001.PNG", &picture(2)[..]), ("TROP002.PNG", &picture(3)[..])]);
        assert_eq!(trp_files(&packed).unwrap().len(), 3);
        assert!(trp_files(&packed[..packed.len() - 1]).is_none());
        let mut list = vec![row("0", true, false), row("1", false, false), row("2", false, true), row("9", true, false)];
        let cache = root.join("cache");
        let mut reads = 0;
        attach_icons(&mut list, &set, "NPWR12345_00", &mut || { reads += 1; Some(packed.clone()) }, &cache);
        assert_eq!(reads, 1);
        let icon = |list: &[Achievement], index: usize| list[index].icon.as_deref().map(|path| fs::read(path).unwrap());
        assert_eq!(icon(&list, 0), Some(picture(1)));
        assert_eq!(icon(&list, 1), Some(picture(2)));
        assert_eq!(list[2].icon, None, "a hidden trophy stays hidden");
        assert_eq!(list[3].icon, None);
        // The copy follows a changed original.
        fs::write(set.join("TROP000.PNG"), [picture(4), vec![0; 4]].concat()).unwrap();
        attach_icons(&mut list, &set, "NPWR12345_00", &mut || panic!("read again"), &cache);
        assert_eq!(icon(&list, 0), Some([picture(4), vec![0; 4]].concat()));
        fs::remove_dir_all(root).unwrap();
    }
}
