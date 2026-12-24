//! Local title GPDs written by Xenia Canary, keyed by the Xbox 360 execution ID.
use crate::failure::{Code, Failure};
use crate::model::{Achievement, Game, Launch};
use std::{
    collections::HashSet,
    fs::{self, File, Metadata},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const TITLE_UNIDENTIFIED: Failure = Failure::fixed(Code::XeniaTitleUnidentified, "Could not identify this Xbox 360 title");
const NO_PROFILE: Failure = Failure::fixed(Code::XeniaNoProfile, "No local Xenia profile found");
const MULTIPLE_PROFILES: Failure = Failure::fixed(Code::XeniaMultipleProfiles, "Multiple local Xenia profiles found");
const NOT_SAVED: Failure = Failure::fixed(Code::XeniaNotSaved, "Xenia has not saved achievements for this game");
const INVALID_DATA: Failure = Failure::fixed(Code::XeniaInvalidData, "Invalid Xenia achievement data");
const MAX_GPD_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

pub(crate) fn is_xenia(game: &Game) -> bool {
    let Launch::Exe { path, .. } = &game.launch else {
        return false;
    };
    xenia_is_canary(Path::new(path)).is_some()
}

pub(crate) fn get(game: &Game) -> Result<Vec<Achievement>, String> {
    read_game(game).map_err(String::from)
}

fn read_game(game: &Game) -> Result<Vec<Achievement>, Failure> {
    let Launch::Exe { path, args, cwd } = &game.launch else {
        return Err(TITLE_UNIDENTIFIED);
    };
    let executable = Path::new(path);
    let canary = xenia_is_canary(executable).ok_or(TITLE_UNIDENTIFIED)?;
    let executable_folder = executable
        .parent()
        .filter(|p| p.is_absolute())
        .ok_or(NO_PROFILE)?;
    let cwd = cwd.as_deref().map(Path::new).unwrap_or(executable_folder);
    let title_id =
        game_title_id(game.emulated_title_path.as_deref(), args, cwd).ok_or(TITLE_UNIDENTIFIED)?;
    // Andrea, 14 Dec: a game never started has no record of Xenia's yet: its list comes from the game's
    // own file, everything locked, as RPCS3's trophies do.
    let saved = content_root(executable_folder, cwd, canary, args)
        .and_then(|root| read_title_achievements(&root, title_id));
    match saved {
        Err(reason) if reason.is(Code::XeniaNotSaved) || reason.is(Code::XeniaNoProfile) =>
            game_files(game.emulated_title_path.as_deref(), args, cwd).iter()
                .find_map(|path| achievements_in_game(path, title_id)).ok_or(reason),
        saved => saved,
    }
}

/// The files this launch may start, in the order `game_title_id` looks at them.
fn game_files(registered_path: Option<&str>, args: &[String], cwd: &Path) -> Vec<PathBuf> {
    if let Some(path) = registered_path { return vec![cwd.join(path)]; }
    if let Some(target) = command_value(args, "target") { return vec![cwd.join(target)]; }
    args.iter().take(128).filter(|arg| !arg.starts_with('-')).map(|arg| cwd.join(arg)).collect()
}

fn achievements_in_game(path: &Path, title_id: u32) -> Option<Vec<Achievement>> {
    let mut file = open_file(path).ok()?;
    let end = file.metadata().ok()?.len();
    let (base, end) = if read_at(&mut file, 0, 4, end)?.as_slice() == b"XEX2" { (0, end) }
        else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("iso")) { disc_xex(&mut file, end)? }
        else { return None; };
    crate::xenia_spa::achievements(&mut file, base, end, title_id, crate::xenia_spa::console_language())
}

fn read_title_achievements(root: &Path, title_id: u32) -> Result<Vec<Achievement>, Failure> {
    let profile = one_local_profile(root)?;
    let path = profile.join(format!("{title_id:08X}.gpd"));
    let bytes = read_small(&path, MAX_GPD_BYTES).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            NOT_SAVED
        } else {
            INVALID_DATA
        }
    })?;
    let records = parse_gpd(&bytes).ok_or(INVALID_DATA)?;
    if records.is_empty() {
        return Err(NOT_SAVED);
    }
    Ok(records)
}

fn xenia_is_canary(executable: &Path) -> Option<bool> {
    let name = executable.file_name()?.to_str()?;
    if name.eq_ignore_ascii_case("xenia.exe") {
        return Some(false);
    }
    ["xenia_canary.exe", "xenia-canary.exe"]
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
        .then_some(true)
}

fn game_title_id(registered_path: Option<&str>, args: &[String], cwd: &Path) -> Option<u32> {
    if let Some(path) = registered_path {
        return title_from_path(&cwd.join(path));
    }
    if let Some(target) = command_value(args, "target") {
        return title_from_path(&cwd.join(target));
    }
    // Legacy library records launch Xenia with a positional file argument.
    // Ignore option values and refuse to choose between different title IDs.
    let mut ids = HashSet::new();
    let mut previous_was_option = false;
    for arg in args.iter().take(128) {
        if arg.starts_with('-') {
            previous_was_option =
                !arg.contains('=') && !matches!(arg.as_str(), "--portable" | "--noportable");
            continue;
        }
        if std::mem::take(&mut previous_was_option) {
            continue;
        }
        if let Some(id) = title_from_path(&cwd.join(arg)) {
            ids.insert(id);
        }
    }
    if ids.len() == 1 {
        ids.into_iter().next()
    } else {
        None
    }
}

fn command_value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let flag = format!("--{name}");
    args.iter().enumerate().rev().find_map(|(index, arg)| {
        let suffix = arg.strip_prefix(&flag)?;
        if suffix.is_empty() {
            return args
                .get(index + 1)
                .filter(|next| !next.starts_with('-'))
                .map(String::as_str);
        }
        suffix.strip_prefix('=')
    })
}

fn content_root(
    executable_folder: &Path,
    cwd: &Path,
    canary: bool,
    args: &[String],
) -> Result<PathBuf, Failure> {
    let portable = args
        .iter()
        .rev()
        .find_map(|arg| match arg.as_str() {
            "--portable" | "--portable=true" | "--portable=1" => Some(true),
            "--noportable" | "--portable=false" | "--portable=0" => Some(false),
            _ => None,
        })
        .unwrap_or(canary && cfg!(windows));
    let initial_storage =
        if let Some(value) = command_value(args, "storage_root").filter(|s| !s.is_empty()) {
            cwd.join(value)
        } else if portable || executable_folder.join("portable.txt").exists() {
            executable_folder.to_path_buf()
        } else {
            documents_directory().ok_or(NO_PROFILE)?.join("Xenia")
        };
    let filename = if canary {
        "xenia-canary.config.toml"
    } else {
        "xenia.config.toml"
    };
    let config_path = command_value(args, "config")
        .filter(|s| !s.is_empty())
        .map(|value| cwd.join(value))
        .filter(|path| path.exists())
        .unwrap_or_else(|| initial_storage.join(filename));
    let config = match read_small(&config_path, MAX_CONFIG_BYTES) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| INVALID_DATA)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(_) => return Err(INVALID_DATA),
    };
    let (configured_storage, configured_content) = storage_settings(&config).ok_or(INVALID_DATA)?;
    let storage = command_value(args, "storage_root")
        .or(configured_storage.as_deref())
        .filter(|s| !s.is_empty())
        .map(|value| cwd.join(value))
        .unwrap_or(initial_storage);
    let content = command_value(args, "content_root")
        .or(configured_content.as_deref())
        .filter(|s| !s.is_empty())
        .unwrap_or("content");
    Ok(storage.join(content))
}

// Canary writes these two path values as TOML strings in [Storage].
fn storage_settings(text: &str) -> Option<(Option<String>, Option<String>)> {
    let mut storage = None;
    let mut content = None;
    let mut in_storage = false;
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with('[') {
            in_storage = line.split('#').next()?.trim_end() == "[Storage]";
        }
        if !in_storage {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let destination = match key.trim() {
            "storage_root" => &mut storage,
            "content_root" => &mut content,
            _ => continue,
        };
        if destination.is_some() {
            return None;
        }
        *destination = Some(config_string(value.trim())?);
    }
    Some((storage, content))
}

fn config_string(value: &str) -> Option<String> {
    let quote = value.chars().next()?;
    if !matches!(quote, '\'' | '"') {
        return None;
    }
    let mut escaped = false;
    for (index, ch) in value.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if ch == quote {
            let trailing = value.get(index + 1..)?.trim_start();
            if !trailing.is_empty() && !trailing.starts_with('#') {
                return None;
            }
            return if quote == '\'' {
                Some(value.get(1..index)?.to_owned())
            } else {
                serde_json::from_str(value.get(..=index)?).ok()
            };
        } else if quote == '"' && ch == '\\' {
            escaped = true;
        }
    }
    None
}

#[cfg(windows)]
fn documents_directory() -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr};
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath},
    };
    let mut path = ptr::null_mut();
    let status =
        unsafe { SHGetKnownFolderPath(&FOLDERID_Documents, 0, ptr::null_mut(), &mut path) };
    if path.is_null() {
        return None;
    }
    let result = if status >= 0 {
        let length = (0..32768).find(|&index| unsafe { *path.add(index) == 0 });
        length.map(|length| {
            PathBuf::from(OsString::from_wide(unsafe {
                std::slice::from_raw_parts(path, length)
            }))
        })
    } else {
        None
    };
    unsafe { CoTaskMemFree(path.cast()) };
    result
}

#[cfg(not(windows))]
fn documents_directory() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|path| PathBuf::from(path).join("Documents"))
}

fn is_reparse(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !is_reparse(&meta))
}

fn open_file(path: &Path) -> io::Result<File> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || is_reparse(&metadata) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, INVALID_DATA));
    }
    File::open(path)
}

fn read_small(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = open_file(path)?;
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, INVALID_DATA));
    }
    Ok(data)
}

fn one_local_profile(root: &Path) -> Result<PathBuf, Failure> {
    if !directory(root) {
        return Err(NO_PROFILE);
    }
    let mut profiles = Vec::new();
    for path in list_directories(root)? {
        let Some(xuid) = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| is_xuid(name))
        else {
            continue;
        };
        let dashboard = path.join("FFFE07D1");
        let container = dashboard.join("00010000");
        let profile = container.join(xuid);
        if directory(&dashboard) && directory(&container) && directory(&profile) {
            profiles.push(profile);
        }
    }
    let legacy_dashboard = root.join("FFFE07D1");
    let legacy = legacy_dashboard.join("00000001");
    if directory(&legacy_dashboard) && directory(&legacy) {
        for path in list_directories(&legacy)? {
            let matches = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dir"))
                && path
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .is_some_and(is_xuid);
            if matches {
                profiles.push(path);
            }
        }
    }
    match profiles.len() {
        0 => Err(NO_PROFILE),
        1 => Ok(profiles.remove(0)),
        _ => Err(MULTIPLE_PROFILES),
    }
}

fn list_directories(path: &Path) -> Result<Vec<PathBuf>, Failure> {
    let mut directories = Vec::new();
    for (index, entry) in fs::read_dir(path).map_err(|_| INVALID_DATA)?.enumerate() {
        if index == 1024 {
            return Err(INVALID_DATA);
        }
        let path = entry.map_err(|_| INVALID_DATA)?.path();
        if directory(&path) {
            directories.push(path);
        }
    }
    Ok(directories)
}

fn is_xuid(value: &str) -> bool {
    value.len() == 16
        && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        && value != "0000000000000000"
}

pub(crate) fn title_from_path(path: &Path) -> Option<u32> {
    let mut file = open_file(path).ok()?;
    let end = file.metadata().ok()?.len();
    let magic = read_at(&mut file, 0, 4, end)?;
    match magic.as_slice() {
        b"XEX2" => xex_title(&mut file, 0, end),
        b"CON " | b"LIVE" | b"PIRS" => package_title(&mut file, end),
        _ if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("iso")) =>
        {
            disc_title(&mut file, end)
        }
        _ => None,
    }
}

fn xex_title(file: &mut (impl Read + Seek), base: u64, end: u64) -> Option<u32> {
    let first = read_at(file, base, 24, end)?;
    if !first.starts_with(b"XEX2") {
        return None;
    }
    let header_end = base.checked_add(be32(&first, 8)? as u64)?;
    if header_end > end {
        return None;
    }
    let count = be32(&first, 20)? as usize;
    if count > 512 {
        return None;
    }
    let options = read_at(file, base + 24, count * 8, header_end)?;
    let mut execution = options
        .chunks_exact(8)
        .filter(|chunk| be32(chunk, 0) == Some(0x0004_0006));
    let offset = be32(execution.next()?, 4)? as u64;
    if execution.next().is_some() || offset < (24 + options.len()) as u64 {
        return None;
    }
    let info = read_at(file, base.checked_add(offset)?, 24, header_end)?;
    checked_title(be32(&info, 12)?)
}

fn package_title(file: &mut (impl Read + Seek), end: u64) -> Option<u32> {
    let header = read_at(file, 0, 0x3AD, end)?;
    let header_size = be32(&header, 0x340)? as u64;
    if !matches!(&header[..4], b"CON " | b"LIVE" | b"PIRS")
        || !(0x3AD..=end).contains(&header_size)
        || !matches!(be32(&header, 0x348)?, 1 | 2)
        || !matches!(be32(&header, 0x3A9)?, 0 | 1)
        || !matches!(
            be32(&header, 0x344)?,
            0x4000 | 0x7000 | 0x8_0000 | 0xA_0000 | 0xD_0000
        )
    {
        return None;
    }
    checked_title(be32(&header, 0x360)?)
}

const SECTOR_SIZE: u64 = 2048;
const DISC_MAGIC: &[u8] = b"MICROSOFT*XBOX*MEDIA";

fn disc_title(file: &mut (impl Read + Seek), end: u64) -> Option<u32> {
    let (offset, end) = disc_xex(file, end)?;
    xex_title(file, offset, end)
}

/// Where the disc's default.xex starts and ends in the image.
fn disc_xex(file: &mut (impl Read + Seek), end: u64) -> Option<(u64, u64)> {
    // Offsets tried by Xenia's XDVDFS device for different disc dumps.
    for base in [0, 0xFB20, 0x20600, 0x0208_0000, 0x0FD9_0000] {
        let Some(volume) = read_at(file, base + 32 * SECTOR_SIZE, 28, end) else {
            continue;
        };
        if !volume.starts_with(DISC_MAGIC) {
            continue;
        }
        let offset = base + u64::from(le32(&volume, 20)?) * SECTOR_SIZE;
        let size = le32(&volume, 24)? as usize;
        if !(14..=32 * 1024 * 1024).contains(&size) || offset.checked_add(size as u64)? > end {
            return None;
        }
        // A node's 16-bit offset is measured in 4-byte units, with a byte-sized name length.
        let root = read_at(
            file,
            offset,
            size.min(usize::from(u16::MAX) * 4 + 14 + 255),
            end,
        )?;
        let (xex_sector, xex_size) = default_xex(&root)?;
        let xex_offset = base + u64::from(xex_sector) * SECTOR_SIZE;
        let xex_end = xex_offset.checked_add(u64::from(xex_size))?;
        if xex_end > end {
            return None;
        }
        return Some((xex_offset, xex_end));
    }
    None
}

fn default_xex(root: &[u8]) -> Option<(u32, u32)> {
    let mut pending = vec![0];
    let mut visited = HashSet::new();
    let mut found = None;
    while let Some(index) = pending.pop() {
        if visited.len() == 4096 || !visited.insert(index) {
            return None;
        }
        let offset = usize::from(index) * 4;
        let entry = root.get(offset..offset + 14)?;
        for field in [0, 2] {
            let child = u16::from_le_bytes(entry[field..field + 2].try_into().ok()?);
            if child != 0 {
                pending.push(child);
            }
        }
        let name = root.get(offset + 14..offset + 14 + usize::from(entry[13]))?;
        if entry[12] & 0x10 == 0 && name.eq_ignore_ascii_case(b"default.xex") {
            if found.is_some() {
                return None;
            }
            found = Some((le32(entry, 4)?, le32(entry, 8)?));
        }
    }
    found
}

fn checked_title(title: u32) -> Option<u32> {
    (title != 0 && title != u32::MAX).then_some(title)
}

fn read_at(file: &mut (impl Read + Seek), offset: u64, size: usize, end: u64) -> Option<Vec<u8>> {
    if offset.checked_add(size as u64)? > end {
        return None;
    }
    let mut bytes = vec![0; size];
    file.seek(SeekFrom::Start(offset)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

fn be32(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn le32(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn parse_gpd(data: &[u8]) -> Option<Vec<Achievement>> {
    const HEADER: usize = 24;
    const ENTRY: usize = 18;
    if !data.starts_with(b"XDBF") || be32(data, 4)? != 0x0001_0000 {
        return None;
    }
    let capacity = be32(data, 8)? as usize;
    let used = be32(data, 12)? as usize;
    let free_capacity = be32(data, 16)? as usize;
    if capacity > 32_768
        || free_capacity > 32_768
        || used > capacity
        || be32(data, 20)? as usize > free_capacity
    {
        return None;
    }
    let payload = data.get(HEADER + capacity * ENTRY + free_capacity * 8..)?;
    let mut achievements = Vec::new();
    let mut seen = HashSet::new();
    for entry in data.get(HEADER..HEADER + used * ENTRY)?.chunks_exact(ENTRY) {
        if entry[..2] != [0, 1] {
            continue;
        }
        let id = u64::from_be_bytes(entry[2..10].try_into().ok()?);
        let offset = be32(entry, 10)? as usize;
        let size = be32(entry, 14)? as usize;
        let record = payload.get(offset..offset.checked_add(size)?)?;
        if !seen.insert(id) || achievements.len() == 1024 || id != u64::from(be32(record, 4)?) {
            return None;
        }
        achievements.push(parse_achievement(record)?);
    }
    Some(achievements)
}

fn parse_achievement(record: &[u8]) -> Option<Achievement> {
    if be32(record, 0)? != 0x1C {
        return None;
    }
    let flags = be32(record, 16)?;
    let unlocked = flags & 0x0002_0000 != 0;
    let filetime = u64::from_be_bytes(record.get(20..28)?.try_into().ok()?);
    let mut strings = record.get(28..)?;
    let name = gpd_string(&mut strings)?;
    let earned = gpd_string(&mut strings)?;
    let unearned = gpd_string(&mut strings)?;
    Some(Achievement {
        provider_id: Some(be32(record, 4)?.to_string()),
        name,
        description: if unlocked { earned } else { unearned },
        icon: None,
        unlocked,
        unlocked_at: unlocked
            .then(|| {
                filetime
                    .checked_sub(116_444_736_000_000_000)
                    .map(|ticks| (ticks / 10_000_000) as i64)
            })
            .flatten(),
        rarity: None,
        gamerscore: Some(be32(record, 12)?),
        progress: None,
        secret: !unlocked && flags & 0x8 == 0,
    })
}

fn gpd_string(data: &mut &[u8]) -> Option<String> {
    let mut utf16 = Vec::new();
    for (index, pair) in data.chunks_exact(2).take(4096).enumerate() {
        let character = u16::from_be_bytes(pair.try_into().ok()?);
        if character == 0 {
            *data = data.get((index + 1) * 2..)?;
            return String::from_utf16(&utf16).ok();
        }
        utf16.push(character);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const TITLE: u32 = 0x4D53_0123;

    fn put_be(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }

    fn put_le(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn xex() -> Vec<u8> {
        let mut bytes = vec![0; 56];
        bytes[..4].copy_from_slice(b"XEX2");
        put_be(&mut bytes, 8, 56);
        put_be(&mut bytes, 20, 1);
        put_be(&mut bytes, 24, 0x0004_0006);
        put_be(&mut bytes, 28, 32);
        put_be(&mut bytes, 44, TITLE);
        bytes
    }

    fn record(id: u32, flags: u32, time: u64, name: &str) -> Vec<u8> {
        let mut bytes = vec![0; 28];
        put_be(&mut bytes, 0, 0x1C);
        put_be(&mut bytes, 4, id);
        put_be(&mut bytes, 12, 25);
        put_be(&mut bytes, 16, flags);
        bytes[20..28].copy_from_slice(&time.to_be_bytes());
        for text in [name, "Finished the level", "Finish the level"] {
            bytes.extend(text.encode_utf16().chain([0]).flat_map(u16::to_be_bytes));
        }
        bytes
    }

    fn gpd() -> Vec<u8> {
        let records = [
            record(1, 0x8, 0, "Départ"),
            record(2, 0x2_0000, 116_444_736_180_000_000, "Finish"),
            record(3, 0x1_0000, 0, "Secret"),
        ];
        let mut bytes = vec![0; 24 + 4 * 18 + 2 * 8];
        bytes[..4].copy_from_slice(b"XDBF");
        put_be(&mut bytes, 4, 0x0001_0000);
        put_be(&mut bytes, 8, 4);
        put_be(&mut bytes, 12, records.len() as u32);
        put_be(&mut bytes, 16, 2);
        let mut offset = 0usize;
        for (index, record) in records.into_iter().enumerate() {
            let entry = 24 + index * 18;
            bytes[entry..entry + 2].copy_from_slice(&[0, 1]);
            bytes[entry + 2..entry + 10].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            put_be(&mut bytes, entry + 10, offset as u32);
            put_be(&mut bytes, entry + 14, record.len() as u32);
            offset += record.len();
            bytes.extend(record);
        }
        bytes
    }

    #[test]
    fn xex_reads_execution_title_not_media_or_savegame_id() {
        let mut bytes = xex();
        put_be(&mut bytes, 32, 0x9999);
        put_be(&mut bytes, 52, 0x8888);
        assert_eq!(xex_title(&mut Cursor::new(&bytes), 0, 56), Some(TITLE));
        assert_eq!(xex_title(&mut Cursor::new(&bytes), 0, 55), None);
        put_be(&mut bytes, 28, 24);
        assert_eq!(xex_title(&mut Cursor::new(&bytes), 0, 56), None);
    }

    #[test]
    fn iso_reads_only_the_default_xex_within_the_extent() {
        let base = 0x20600;
        let volume = base + 32 * 2048;
        let root = base + 33 * 2048;
        let executable = base + 34 * 2048;
        let mut bytes = vec![0; executable + 56];
        bytes[volume..volume + 20].copy_from_slice(DISC_MAGIC);
        put_le(&mut bytes, volume + 20, 33);
        put_le(&mut bytes, volume + 24, 26);
        put_le(&mut bytes, root + 4, 34);
        put_le(&mut bytes, root + 8, 56);
        bytes[root + 13] = 11;
        bytes[root + 14..root + 25].copy_from_slice(b"DEFAULT.XEX");
        bytes[executable..].copy_from_slice(&xex());
        let end = bytes.len() as u64;
        assert_eq!(disc_title(&mut Cursor::new(&bytes), end), Some(TITLE));
        put_le(&mut bytes, root + 8, 55);
        assert_eq!(disc_title(&mut Cursor::new(&bytes), end), None);
        bytes[root..root + 2].copy_from_slice(&[1, 0]);
        assert_eq!(disc_title(&mut Cursor::new(&bytes), end), None);
    }

    #[test]
    fn package_accepts_game_types_and_rejects_saves_and_profiles() {
        let mut bytes = vec![0; 0xA000];
        bytes[..4].copy_from_slice(b"LIVE");
        put_be(&mut bytes, 0x340, 0xA000);
        put_be(&mut bytes, 0x348, 2);
        put_be(&mut bytes, 0x344, 0xD_0000);
        put_be(&mut bytes, 0x360, TITLE);
        let end = bytes.len() as u64;
        assert_eq!(package_title(&mut Cursor::new(&bytes), end), Some(TITLE));
        put_be(&mut bytes, 0x344, 0x7000);
        put_be(&mut bytes, 0x3A9, 1);
        assert_eq!(package_title(&mut Cursor::new(&bytes), end), Some(TITLE));
        for kind in [1, 2, 0x1_0000] {
            put_be(&mut bytes, 0x344, kind);
            assert_eq!(package_title(&mut Cursor::new(&bytes), end), None);
        }
    }

    #[test]
    fn gpd_preserves_locked_secret_and_unlocked_achievements() {
        let bytes = gpd();
        let rows = parse_gpd(&bytes).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "Départ");
        assert_eq!(rows[0].description, "Finish the level");
        assert!(!rows[0].unlocked && !rows[0].secret && rows[0].unlocked_at.is_none());
        assert_eq!(rows[1].description, "Finished the level");
        assert!(rows[1].unlocked && !rows[1].secret);
        assert_eq!(rows[1].gamerscore, Some(25));
        assert_eq!(rows[1].unlocked_at, Some(18));
        assert!(!rows[2].unlocked && rows[2].secret);
        assert!(parse_gpd(&bytes[..bytes.len() - 1]).is_none());
        let mut invalid = bytes;
        put_be(&mut invalid, 24 + 10, u32::MAX);
        assert!(parse_gpd(&invalid).is_none());
    }

    #[test]
    fn portable_profile_matches_exact_title_and_refuses_two_profiles() {
        let temp = std::env::temp_dir().join(format!("aster-xenia-fixture-{}", std::process::id()));
        assert!(!temp.exists());
        let content = temp.join("content");
        let modern = content.join("B13EBABEBABEBABE/FFFE07D1/00010000/B13EBABEBABEBABE");
        let legacy = content.join("FFFE07D1/00000001/E000000000000001.dir");
        fs::create_dir_all(&modern).unwrap();
        let path = modern.join(format!("{TITLE:08X}.gpd"));
        fs::write(&path, gpd()).unwrap();
        let rom = temp.join("different filename.xex");
        fs::write(&rom, xex()).unwrap();
        let args = vec!["--portable".into(), rom.to_string_lossy().into_owned()];
        let discovered_root = content_root(&temp, &temp, true, &args).unwrap();
        let registered_title = game_title_id(rom.to_str(), &args, &temp);
        let legacy_title = game_title_id(None, &args, &temp);
        let rows = read_title_achievements(&discovered_root, TITLE).unwrap();
        let other_title = read_title_achievements(&content, TITLE + 1).err();
        fs::create_dir_all(&legacy).unwrap();
        let multiple = one_local_profile(&content).err();
        fs::remove_file(&path).unwrap();
        fs::remove_file(&rom).unwrap();
        for path in modern.ancestors().chain(legacy.ancestors()) {
            if path == content {
                continue;
            }
            if !path.starts_with(&content) {
                continue;
            }
            fs::remove_dir(path).unwrap();
        }
        fs::remove_dir(&content).unwrap();
        fs::remove_dir(&temp).unwrap();
        assert_eq!(registered_title, Some(TITLE));
        assert_eq!(legacy_title, Some(TITLE));
        assert_eq!(rows.len(), 3);
        assert_eq!(other_title, Some(NOT_SAVED));
        assert_eq!(multiple, Some(MULTIPLE_PROFILES));
    }

    #[test]
    fn storage_settings_read_generated_toml_path_strings() {
        let config = r#"
[GPU]
content_root = 'ignored'
[Storage]
storage_root = 'F:\Emulation#Portable' # comment
content_root = "saves\\xenia"
"#;
        let (storage, content) = storage_settings(config).unwrap();
        assert_eq!(storage.as_deref(), Some(r"F:\Emulation#Portable"));
        assert_eq!(content.as_deref(), Some(r"saves\xenia"));
        assert!(storage_settings("[Storage]\ncontent_root = 1").is_none());
    }
}
