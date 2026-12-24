use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const ISO_SECTOR: usize = 2048;
const MAX_ISO_ROOT: u32 = 64 * 1024;
const MAX_SYSTEM_CNF: u32 = 4096;
const MAX_SFO: u64 = 64 * 1024;

/// Checks candidate files with an extension supplied by the scanner (lowercase, no dot).
/// A match identifies a format, not its integrity, ownership or ability to boot.
pub(crate) fn detect_platform(path: &Path, extension: &str) -> Option<&'static str> {
    if extension.is_empty() {
        return is_vita_directory(path).then_some("vita");
    }
    if !matches!(
        extension,
        "iso"
            | "bin"
            | "img"
            | "gcm"
            | "rom"
            | "nes"
            | "gb"
            | "gbc"
            | "gba"
            | "n64"
            | "v64"
            | "z64"
            | "nds"
            | "srl"
            | "3ds"
            | "cci"
            | "cxi"
            | "wud"
            | "wux"
            | "rpx"
            | "nro"
    ) {
        return None;
    }
    let mut rom = RomFile::open(path)?;
    match extension {
        "iso" | "img" => detect_raw_disc(&mut rom),
        "bin" | "rom" => {
            let header = rom.read::<32>(0)?;
            if is_nes(&header, rom.len) {
                Some("nes")
            } else if is_n64(&header, rom.len) {
                Some("n64")
            } else {
                disc_magic(&header).or_else(|| detect_playstation_iso(&mut rom))
            }
        }
        "gcm" => disc_magic(&rom.read::<32>(0)?),
        "nes" => is_nes(&rom.read::<16>(0)?, rom.len).then_some("nes"),
        "gb" | "gbc" => detect_game_boy(&mut rom, extension),
        "gba" => is_gba(&mut rom).then_some("gba"),
        "n64" | "v64" | "z64" => is_n64(&rom.read::<4>(0)?, rom.len).then_some("n64"),
        "nds" | "srl" => is_ds(&mut rom).then_some("nds"),
        "3ds" | "cci" | "cxi" => is_3ds(&mut rom).then_some("3ds"),
        "wud" | "wux" | "rpx" => detect_wii_u(&mut rom, extension),
        "nro" => is_switch_homebrew(&mut rom).then_some("switch"),
        _ => None,
    }
}

struct RomFile {
    file: File,
    len: u64,
}

impl RomFile {
    fn open(path: &Path) -> Option<Self> {
        let file = File::open(path).ok()?;
        let metadata = file.metadata().ok()?;
        metadata.is_file().then_some(Self {
            file,
            len: metadata.len(),
        })
    }

    fn read<const N: usize>(&mut self, offset: u64) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        self.read_into(offset, &mut bytes)?;
        Some(bytes)
    }

    fn read_into(&mut self, offset: u64, bytes: &mut [u8]) -> Option<()> {
        if offset.checked_add(bytes.len() as u64)? > self.len {
            return None;
        }
        self.file.seek(SeekFrom::Start(offset)).ok()?;
        self.file.read_exact(bytes).ok()
    }
}

fn is_nes(header: &[u8], len: u64) -> bool {
    if !header.starts_with(b"NES\x1a") {
        return false;
    }
    let size = |low: u8, high: u8, unit: u64| {
        if high == 0x0f {
            (1u64.checked_shl(u32::from(low >> 2))?).checked_mul(u64::from((low & 3) * 2 + 1))
        } else {
            Some((u64::from(high) << 8 | u64::from(low)) * unit)
        }
    };
    let sizes = if header[7] & 0x0c == 0x08 {
        header[9]
    } else {
        0
    };
    let Some(prg) = size(header[4], sizes & 0x0f, 16 * 1024).filter(|&bytes| bytes > 0) else {
        return false;
    };
    let Some(chr) = size(header[5], sizes >> 4, 8 * 1024) else {
        return false;
    };
    let start: u64 = if header[6] & 4 != 0 { 16 + 512 } else { 16 };
    prg.checked_add(chr)
        .and_then(|bytes| start.checked_add(bytes))
        .is_some_and(|end| end <= len)
}

fn detect_game_boy(rom: &mut RomFile, extension: &str) -> Option<&'static str> {
    // Only the cartridge's header checksum and flags are needed. GB/GBC share the layout.
    if rom.len < 32 * 1024 {
        return None;
    }
    let header = rom.read::<26>(0x134)?;
    let checksum = header[..25]
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_sub(*byte).wrapping_sub(1));
    if header[25] != checksum {
        return None;
    }
    match (header[0x143 - 0x134], extension) {
        (0xc0, _) | (0x80, "gbc") => Some("gbc"),
        (_, "gb") => Some("gb"),
        _ => None,
    }
}

fn is_gba(rom: &mut RomFile) -> bool {
    if rom.len < 0xc0 {
        return false;
    }
    rom.read::<0x1e>(0xa0).is_some_and(|header| is_gba_header(&header))
}

fn is_gba_header(header: &[u8; 0x1e]) -> bool {
    let checksum = header[..0x1d]
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_sub(*byte))
        .wrapping_sub(0x19);
    header[0xb2 - 0xa0] == 0x96 && header[0xbd - 0xa0] == checksum
}

pub(crate) struct ZipCartridge {
    pub(crate) platform: &'static str,
    pub(crate) name: String,
    pub(crate) serial: Option<String>,
}

/// Read a cartridge header without unpacking the archive. One loadable member
/// keeps the platform and title in Aster aligned with the file the emulator sees.
pub(crate) fn zip_cartridge(path: &Path) -> Option<ZipCartridge> {
    const MAX_ARCHIVE: u64 = 34 * 1024 * 1024;
    const MAX_CARTRIDGE: u64 = 32 * 1024 * 1024;
    let file = File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_ARCHIVE { return None; }
    let mut archive = zip::ZipArchive::new(BufReader::new(file)).ok()?;
    if archive.len() > 32 || archive.has_duplicate_names() || archive.offset() != 0 { return None; }
    let mut cartridge = None;
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).ok()?;
        let name = entry.enclosed_name()?;
        if entry.name().ok()?.contains(['\\', ':'])
            || name.components().any(|part| matches!(part, std::path::Component::ParentDir)) { return None; }
        if entry.is_dir() { continue; }
        if !entry.is_file() || entry.encrypted() { return None; }
        let ext = name.extension()?.to_str()?.to_ascii_lowercase();
        if matches!(ext.as_str(), "txt" | "nfo" | "diz") { continue; }
        if cartridge.is_some() || !matches!(ext.as_str(), "gba" | "sfc" | "smc")
            || !matches!(entry.compression(), zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated)
            || entry.size() > MAX_CARTRIDGE || entry.compressed_size() == 0
        {
            return None;
        }
        cartridge = Some((index, cartridge_stem(&name)?, ext, entry.size()));
    }
    let (index, name, ext, size) = cartridge?;
    let entry = archive.by_index(index).ok()?;
    let mut bytes = Vec::new();
    entry.take(size.min(cartridge_prefix(&ext))).read_to_end(&mut bytes).ok()?;
    cartridge_header(&ext, name, size, &bytes)
}

fn cartridge_stem(name: &Path) -> Option<String> {
    let stem: String = name.file_stem()?.to_str()?.trim().chars().take(180).collect();
    (!stem.is_empty() && !stem.chars().any(char::is_control)).then_some(stem)
}

/// How much of the cartridge the header check needs: the GBA header, or both places a SNES header can be.
fn cartridge_prefix(ext: &str) -> u64 {
    if ext == "gba" { 0xc0 } else { 0x10200 }
}

fn cartridge_header(ext: &str, name: String, size: u64, bytes: &[u8]) -> Option<ZipCartridge> {
    if ext == "gba" {
        let bytes = bytes.get(..0xc0)?;
        let header: &[u8; 0x1e] = bytes[0xa0..0xbe].try_into().ok()?;
        return is_gba_header(header).then(|| ZipCartridge {
            platform: "gba", name, serial: code_text(&bytes[0xac..0xb0]),
        });
    }
    let copier_header = if size % 1024 == 512 { 512 } else { 0 };
    let verified = [0x7fc0, 0xffc0].into_iter().any(|offset| {
        let start = offset + copier_header;
        let Some(header) = bytes.get(start..start + 64) else { return false; };
        let complement = u16::from_le_bytes([header[28], header[29]]);
        let checksum = u16::from_le_bytes([header[30], header[31]]);
        let reset = u16::from_le_bytes([header[60], header[61]]);
        !matches!(checksum, 0 | 0xffff) && checksum ^ complement == 0xffff
            && matches!(header[21], 0x20..=0x25 | 0x30..=0x35) && reset >= 0x8000
    });
    verified.then_some(ZipCartridge { platform: "snes", name, serial: None })
}

/// The same check for a 7z archive, with the same rules for what may sit next to the
/// cartridge. Only the headers and the start of the cartridge are decoded, in memory. In a
/// solid archive the notes packed ahead of the cartridge are decoded too, so the unpacked total
/// is capped as well as the file, and a clock ends the walk if decoding drags on.
pub(crate) fn sevenz_cartridge(path: &Path) -> Option<ZipCartridge> {
    use sevenz_rust2::{ArchiveReader, EntryDecision, Password};
    const MAX_ARCHIVE: u64 = 34 * 1024 * 1024;
    const MAX_CARTRIDGE: u64 = 32 * 1024 * 1024;
    // Enough for the dictionary of a 7z made at the highest setting from a 32 MB cartridge.
    const MEMORY_KIB: usize = 64 * 1024;
    const TIME_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);
    let file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 || len > MAX_ARCHIVE { return None; }
    let mut reader = ArchiveReader::new_with_memory_limit(BufReader::new(file), Password::empty(), MEMORY_KIB).ok()?;
    let (wanted, in_block, name, ext, size) = {
        let archive = reader.archive();
        if archive.files.len() > 32 { return None; }
        let mut seen = std::collections::HashSet::new();
        let mut unpacked = 0u64;
        let mut cartridge = None;
        for (index, entry) in archive.files.iter().enumerate() {
            let inner = entry.name().replace('\\', "/");
            let name = Path::new(&inner);
            if entry.is_anti_item() || inner.contains(':') || !seen.insert(inner.to_lowercase())
                || !name.components().all(|part| matches!(part, std::path::Component::Normal(_))) { return None; }
            if entry.is_directory() { continue; }
            unpacked = unpacked.checked_add(entry.size())?;
            let ext = name.extension()?.to_str()?.to_ascii_lowercase();
            if matches!(ext.as_str(), "txt" | "nfo" | "diz") { continue; }
            if cartridge.is_some() || !matches!(ext.as_str(), "gba" | "sfc" | "smc")
                || !entry.has_stream() || entry.size() == 0 || entry.size() > MAX_CARTRIDGE { return None; }
            cartridge = Some((index, cartridge_stem(name)?, ext, entry.size()));
        }
        let (index, stem, ext, size) = cartridge?;
        if unpacked > MAX_ARCHIVE { return None; }
        let block = archive.stream_map.file_block_index.get(index).copied().flatten()?;
        let in_block: std::collections::HashSet<String> = archive.files.iter().enumerate()
            .filter(|(other, _)| archive.stream_map.file_block_index.get(*other).copied().flatten() == Some(block))
            .map(|(_, entry)| entry.name().to_owned()).collect();
        (archive.files[index].name().to_owned(), in_block, stem, ext, size)
    };
    let started = std::time::Instant::now();
    let mut bytes = None;
    reader.for_each_entries_with_decision(|entry, input| {
        if started.elapsed() > TIME_LIMIT { return Ok(EntryDecision::Stop); }
        if entry.name() == wanted {
            let mut head = Vec::new();
            input.take(size.min(cartridge_prefix(&ext))).read_to_end(&mut head)?;
            bytes = Some(head);
            return Ok(EntryDecision::Stop);
        }
        // Blocks that do not hold the cartridge are never decoded.
        Ok(if in_block.contains(entry.name()) { EntryDecision::Continue } else { EntryDecision::SkipBlock })
    }).ok()?;
    cartridge_header(&ext, name, size, &bytes?)
}

fn is_n64(header: &[u8], len: u64) -> bool {
    len >= 64
        && matches!(
            &header[..4],
            [0x80, 0x37, 0x12, 0x40] | [0x37, 0x80, 0x40, 0x12] | [0x40, 0x12, 0x37, 0x80]
        )
}

fn is_ds(rom: &mut RomFile) -> bool {
    let Some(header) = rom.read::<0x160>(0) else {
        return false;
    };
    let checksum = header[..0x15e].iter().fold(0xffffu16, |sum, byte| {
        (0..8).fold(sum ^ u16::from(*byte), |crc, _| {
            (crc >> 1) ^ (if crc & 1 != 0 { 0xa001 } else { 0 })
        })
    });
    let executable = |offset: usize| {
        let start = u64::from(u32::from_le_bytes(
            header[offset..offset + 4].try_into().unwrap(),
        ));
        let size = u64::from(u32::from_le_bytes(
            header[offset + 12..offset + 16].try_into().unwrap(),
        ));
        start >= 0x200 && start % 4 == 0 && size > 0 && start + size <= rom.len
    };
    checksum == u16::from_le_bytes([header[0x15e], header[0x15f]])
        && executable(0x20)
        && executable(0x30)
}

fn is_3ds(rom: &mut RomFile) -> bool {
    if rom.len < 0x200 {
        return false;
    }
    let Some(header) = rom.read::<8>(0x100) else {
        return false;
    };
    matches!(&header[..4], b"NCSD" | b"NCCH") && header[4..].iter().any(|&byte| byte != 0)
}

fn detect_wii_u(rom: &mut RomFile, extension: &str) -> Option<&'static str> {
    let header = rom.read::<32>(0)?;
    let matched = match extension {
        "wud" => header.starts_with(b"WUP-") && rom.read::<4>(0x10000)? == [0xcc, 0x54, 0x9e, 0xb9],
        "wux" => header.starts_with(&[0x57, 0x55, 0x58, 0x30, 0x2e, 0xd0, 0x99, 0x10]),
        "rpx" => {
            rom.len >= 0x34
                && header.starts_with(b"\x7fELF\x01\x02\x01\xca\xfe")
                && header[18..20] == [0, 20]
        }
        _ => false,
    };
    matched.then_some("wiiu")
}

fn is_switch_homebrew(rom: &mut RomFile) -> bool {
    let Some(header) = rom.read::<0x20>(0) else {
        return false;
    };
    let size = u64::from(u32::from_le_bytes(header[0x18..0x1c].try_into().unwrap()));
    &header[0x10..0x14] == b"NRO0" && (0x80..=rom.len).contains(&size)
}

fn detect_raw_disc(rom: &mut RomFile) -> Option<&'static str> {
    if let Some(console) = disc_magic(&rom.read::<32>(0)?) {
        return Some(console);
    }
    // PS3 stores a system identifier in sector 1. Require the volume
    // descriptor as well so a short or unrelated image stays unclassified.
    if has_ps3_system_header(rom)
        && rom.read::<7>(16 * ISO_SECTOR as u64).is_some_and(|header| &header == b"\x01CD001\x01") {
        return Some("ps3");
    }
    detect_playstation_iso(rom)
}

fn has_ps3_system_header(rom: &mut RomFile) -> bool {
    rom.read::<12>(ISO_SECTOR as u64).is_some_and(|header| header.eq_ignore_ascii_case(b"PlayStation3"))
}

fn disc_magic(header: &[u8; 32]) -> Option<&'static str> {
    match (&header[0x18..0x1c], &header[0x1c..0x20]) {
        ([0x5d, 0x1c, 0x9e, 0xa3], _) => Some("wii"),
        (_, [0xc2, 0x33, 0x9f, 0x3d]) => Some("gc"),
        _ => None,
    }
}

fn iso_u32(field: &[u8]) -> Option<u32> {
    let little = u32::from_le_bytes(field.get(..4)?.try_into().ok()?);
    let big = u32::from_be_bytes(field.get(4..8)?.try_into().ok()?);
    (little == big).then_some(little)
}

struct IsoEntry<'a> {
    name: &'a [u8],
    offset: u64,
    size: u32,
    directory: bool,
    multi_extent: bool,
}

fn iso_entry(record: &[u8], volume_size: u64) -> Option<IsoEntry<'_>> {
    let record = record.get(..usize::from(*record.first()?))?;
    if record.len() < 34 || record[1] != 0 || record[26] != 0 || record[27] != 0 {
        return None;
    }
    let size = iso_u32(&record[10..18])?;
    let offset = u64::from(iso_u32(&record[2..10])?) * ISO_SECTOR as u64;
    if offset + u64::from(size) > volume_size {
        return None;
    }
    let name_len = usize::from(record[32]);
    let name = record
        .get(33..33 + name_len)
        .filter(|name| !name.is_empty())?;
    Some(IsoEntry {
        name,
        offset,
        size,
        directory: record[25] & 2 != 0,
        multi_extent: record[25] & 0x80 != 0,
    })
}

fn detect_playstation_iso(rom: &mut RomFile) -> Option<&'static str> {
    // Only the table at logical sector 16 and a small descriptor sequence are probed.
    // Wrapped images and mixed-mode CD tracks require a dedicated reader.
    for sector in 16..24 {
        let descriptor = rom.read::<ISO_SECTOR>(sector * ISO_SECTOR as u64)?;
        if &descriptor[1..7] != b"CD001\x01" {
            return None;
        }
        match descriptor[0] {
            1 => return playstation_from_pvd(rom, &descriptor),
            0 | 2 | 3 => continue,
            _ => return None,
        }
    }
    None
}

fn playstation_from_pvd(rom: &mut RomFile, pvd: &[u8; ISO_SECTOR]) -> Option<&'static str> {
    let (volume_size, root) = iso_root(pvd, rom.len)?;
    let (offset, size) = iso_lookup(rom, volume_size, root, b"SYSTEM.CNF", false, MAX_SYSTEM_CNF)?;
    let mut bytes = vec![0; size as usize];
    rom.read_into(offset, &mut bytes)?;
    playstation_from_cnf(&bytes)
}

fn iso_root(pvd: &[u8; ISO_SECTOR], disk_size: u64) -> Option<(u64, (u64, u32))> {
    // The logical block size is 2048 in both little- and big-endian representations.
    if pvd[128..132] != [0, 8, 8, 0] {
        return None;
    }
    let volume_size = u64::from(iso_u32(&pvd[80..88])?) * ISO_SECTOR as u64;
    if volume_size > disk_size {
        return None;
    }
    let root = iso_entry(&pvd[156..], volume_size)?;
    if !root.directory
        || root.multi_extent
        || root.name != [0]
        || !(34..=MAX_ISO_ROOT).contains(&root.size)
    {
        return None;
    }
    Some((volume_size, (root.offset, root.size)))
}

fn iso_lookup(rom: &mut RomFile, volume_size: u64, directory: (u64, u32),
    wanted: &[u8], want_directory: bool, max_size: u32) -> Option<(u64, u32)> {
    let (offset, size) = directory;
    let mut directory = vec![0; size as usize];
    rom.read_into(offset, &mut directory)?;
    let mut found = None;
    for block in directory.chunks(ISO_SECTOR) {
        let mut rest = block;
        while let Some(&size) = rest.first().filter(|&&size| size != 0) {
            let record = rest.get(..usize::from(size))?;
            rest = &rest[usize::from(size)..];
            // Unrelated records may use features this small probe doesn't support.
            let name = record.get(33..33 + usize::from(*record.get(32)?))?;
            let name = name.split(|&byte| byte == b';').next()?;
            if !name.eq_ignore_ascii_case(wanted) {
                continue;
            }
            let entry = iso_entry(record, volume_size)?;
            if entry.directory != want_directory
                || entry.multi_extent
                || !(1..=max_size).contains(&entry.size)
                || found.is_some()
            {
                return None;
            }
            found = Some((entry.offset, entry.size));
        }
    }
    found
}

fn ps3_iso_game(path: &Path) -> Option<(RomFile, u64, (u64, u32))> {
    let mut rom = RomFile::open(path)?;
    if !has_ps3_system_header(&mut rom) { return None; }
    let pvd = rom.read::<ISO_SECTOR>(16 * ISO_SECTOR as u64)?;
    if &pvd[..7] != b"\x01CD001\x01" { return None; }
    let (volume_size, root) = iso_root(&pvd, rom.len)?;
    let game = iso_lookup(&mut rom, volume_size, root, b"PS3_GAME", true, MAX_ISO_ROOT)?;
    Some((rom, volume_size, game))
}

pub(crate) fn ps3_iso_sfo(path: &Path) -> Option<Vec<u8>> {
    let (mut rom, volume_size, game) = ps3_iso_game(path)?;
    let (offset, size) = iso_lookup(&mut rom, volume_size, game, b"PARAM.SFO", false, MAX_SFO as u32)?;
    let mut bytes = vec![0; size as usize];
    rom.read_into(offset, &mut bytes)?;
    bytes.starts_with(b"\0PSF").then_some(bytes)
}

pub(crate) fn ps3_iso_trophy_ids(path: &Path, valid_id: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    let (mut rom, volume_size, game) = ps3_iso_game(path)?;
    let (offset, size) = iso_lookup(&mut rom, volume_size, game, b"TROPDIR", true, MAX_ISO_ROOT)?;
    let mut directory = vec![0; size as usize];
    rom.read_into(offset, &mut directory)?;
    let mut ids = Vec::new();
    for block in directory.chunks(ISO_SECTOR) {
        let mut records = block;
        while let Some(&size) = records.first().filter(|&&size| size != 0) {
            let (record, rest) = records.split_at_checked(usize::from(size))?;
            records = rest;
            let entry = iso_entry(record, volume_size)?;
            let Ok(name) = std::str::from_utf8(entry.name) else { continue };
            if entry.directory && !entry.multi_extent && valid_id(name)
                && (1..=MAX_ISO_ROOT).contains(&entry.size)
                && iso_lookup(&mut rom, volume_size, (entry.offset, entry.size), b"TROPHY.TRP", false, u32::MAX).is_some()
            {
                ids.push(name.to_owned());
            }
        }
    }
    Some(ids)
}

/// One trophy set's TROPHY.TRP from a PS3 disc image, for the trophy pictures it packs.
pub(crate) fn ps3_iso_trophy_archive(path: &Path, id: &str, max_size: u32) -> Option<Vec<u8>> {
    let (mut rom, volume_size, game) = ps3_iso_game(path)?;
    let sets = iso_lookup(&mut rom, volume_size, game, b"TROPDIR", true, MAX_ISO_ROOT)?;
    let set = iso_lookup(&mut rom, volume_size, sets, id.as_bytes(), true, MAX_ISO_ROOT)?;
    let (offset, size) = iso_lookup(&mut rom, volume_size, set, b"TROPHY.TRP", false, max_size)?;
    let mut bytes = vec![0; size as usize];
    rom.read_into(offset, &mut bytes)?;
    Some(bytes)
}

fn playstation_from_cnf(bytes: &[u8]) -> Option<&'static str> {
    let text = String::from_utf8_lossy(bytes);
    let mut platform = None;
    for (key, executable) in text.lines().filter_map(|line| line.split_once('=')) {
        let system = match key.trim() {
            key if key.eq_ignore_ascii_case("BOOT2") => "ps2",
            key if key.eq_ignore_ascii_case("BOOT") => "ps1",
            _ => continue,
        };
        let executable = executable.trim();
        let Some((device, executable)) = executable.split_once(':') else {
            return None;
        };
        if !(device.eq_ignore_ascii_case("cdrom") || device.eq_ignore_ascii_case("cdrom0"))
            || executable.trim_matches(['\\', '/']).is_empty()
            || executable.bytes().any(|byte| !byte.is_ascii_graphic())
            || platform.is_some_and(|existing| existing != system)
        {
            return None;
        }
        platform = Some(system);
    }
    platform
}

/// The code the console's own software knows a game by: a PlayStation serial (`SLUS-00594`), a
/// Nintendo disc or cartridge code (`GALE01`, `AMCE`), a title id in sixteen hexadecimal digits.
/// Patches, texture packs and mods are filed under it, and it tells two games with one name
/// apart. It is read from the image where the format allows, else from a `[code]` in the file
/// name. `None` when neither gives one: compressed images (chd, cso) are not opened.
pub(crate) fn game_code(path: &Path, extension: &str, platform: &str) -> Option<String> {
    if extension == "zip" && platform == "gba" {
        return zip_cartridge(path).filter(|archive| archive.platform == "gba")?.serial;
    }
    if extension == "7z" && platform == "gba" {
        return sevenz_cartridge(path).filter(|archive| archive.platform == "gba")?.serial;
    }
    let read = match platform {
        "gc" | "wii" => dolphin_code(path, extension),
        "ps1" | "ps2" => Disc::open(path)
            .and_then(|mut disc| disc.root_file(b"SYSTEM.CNF", MAX_SYSTEM_CNF))
            .and_then(|cnf| serial_from_cnf(&cnf)),
        "psp" => Disc::open(path).and_then(|mut disc| psp_umd_id(&mut disc)),
        "nds" => cartridge_code(path, 0x0c),
        "gba" => cartridge_code(path, 0xac),
        "n64" => n64_code(path),
        "3ds" => ctr_title(path),
        "wiiu" => wii_u_title(path),
        _ => None,
    };
    read.or_else(|| named_code(path.file_stem()?.to_str()?, platform))
}

fn psp_umd_id(disc: &mut Disc) -> Option<String> {
    let data = disc.root_file(b"UMD_DATA.BIN", 256)?;
    playstation_serial(&String::from_utf8_lossy(data.split(|&byte| byte == b'|').next()?))
}

/// PPSSPP selects replacement packs by DISC_ID. A filename can help identify a
/// library entry but cannot authorize automatic installation into another game's folder.
pub(crate) fn verified_psp_disc_id(path: &Path) -> Option<String> {
    let mut disc = Disc::open_psp(path)?;
    let sfo = disc.iso_file(&[b"PSP_GAME", b"PARAM.SFO"], MAX_SFO as u32)?;
    let id = sfo_identifier(&sfo, b"DISC_ID\0")?;
    let serial = playstation_serial(id)?;
    if psp_umd_id(&mut disc).is_some_and(|umd| umd != serial) { return None; }
    Some(serial.replace('-', ""))
}

/// Read the boot serial of the first image DuckStation opens, without trusting the
/// filename. A playlist is resolved only to a file alongside it or in a subfolder.
pub(crate) fn verified_ps1_disc_id(path: &Path) -> Option<String> {
    let mut image = path.to_owned();
    if path.extension()?.eq_ignore_ascii_case("m3u") {
        let list = small_plain_text(path)?;
        let first = list.trim_start_matches('\u{feff}').lines().map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with('#'))?;
        image = local_disc_member(path, first.trim_matches('"'))?;
    }
    let mut disc = match image.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "chd" => Disc::open_ps1_chd(&image)?,
        "cue" => {
            let cue = small_plain_text(&image)?;
            let mut lines = cue.trim_start_matches('\u{feff}').lines().map(str::trim);
            let file = lines.find_map(|line| line.strip_prefix("FILE "))?.strip_prefix('"')?;
            let (file, format) = file.split_once('"')?;
            if format.trim() != "BINARY" { return None; }
            let track = lines.find_map(|line| line.strip_prefix("TRACK 01 "))?;
            if !matches!(track, "MODE1/2048" | "MODE1/2352" | "MODE2/2352") { return None; }
            if lines.find_map(|line| line.strip_prefix("INDEX 01 "))? != "00:00:00" { return None; }
            Disc::open(&local_disc_member(&image, file)?)?
        },
        "iso" | "bin" | "img" => Disc::open(&image)?,
        _ => return None,
    };
    let cnf = disc.root_file(b"SYSTEM.CNF", MAX_SYSTEM_CNF)?;
    if playstation_from_cnf(&cnf) != Some("ps1") { return None; }
    serial_from_cnf(&cnf)
}

/// Flycast's Dreamcast game settings and patch table use the boot sector's
/// IP.BIN product number. Keep the other fields intact for revision checks.
pub(crate) struct DreamcastDiscId {
    pub(crate) product: String,
    pub(crate) disc_number: [u8; 5],
    pub(crate) area: [u8; 8],
    pub(crate) version: [u8; 6],
    pub(crate) title: [u8; 128],
}

pub(crate) fn verified_dreamcast_disc_id(path: &Path) -> Option<DreamcastDiscId> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let header = match extension.as_str() {
        "chd" => dreamcast_chd_header(RomFile::open(path)?)?,
        "gdi" => dreamcast_gdi_header(path)?,
        _ => return None,
    };
    dreamcast_boot_identity(&header)
}

fn dreamcast_boot_identity(header: &[u8; 256]) -> Option<DreamcastDiscId> {
    if &header[..16] != b"SEGA SEGAKATANA " || &header[16..32] != b"SEGA ENTERPRISES" {
        return None;
    }
    let product = std::str::from_utf8(&header[64..74]).ok()?
        .split('\0').next()?.trim_end_matches(|c: char| c.is_ascii_whitespace());
    if product.is_empty() || !product.bytes().all(|byte|
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b' ' | b'.' | b'_')) {
        return None;
    }
    Some(DreamcastDiscId {
        product: product.to_owned(),
        disc_number: header[43..48].try_into().ok()?,
        area: header[48..56].try_into().ok()?,
        version: header[74..80].try_into().ok()?,
        title: header[128..256].try_into().ok()?,
    })
}

fn dreamcast_gdi_header(path: &Path) -> Option<[u8; 256]> {
    let cue = small_plain_text(path)?;
    let mut tracks = cue.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|line| !line.is_empty());
    let count: u8 = tracks.next()?.parse().ok()?;
    if !(3..=99).contains(&count) || tracks.clone().count() != usize::from(count) { return None; }
    let track = tracks.nth(2)?;
    let mut words = track.split_ascii_whitespace();
    if words.next()? != "3" || words.next()? != "45000" || words.next()? != "4" { return None; }
    let size = words.next()?;
    let descriptor = &track[track.find(size)? + size.len()..];
    let (filename, offset) = descriptor.trim().rsplit_once(char::is_whitespace)?;
    let offset: u64 = offset.parse().ok()?;
    let filename = filename.trim();
    let filename = filename.strip_prefix('"').and_then(|name| name.strip_suffix('"')).unwrap_or(filename);
    if filename.contains('"') { return None; }
    let mut file = RomFile::open(&local_disc_member(path, filename)?)?;
    let data_offset = match size {
        "2048" => 0,
        "2352" | "2448" => match file.read::<16>(offset)?[15] {
            1 => 16,
            2 => 24,
            _ => return None,
        },
        _ => return None,
    };
    file.read(offset.checked_add(data_offset)?)
}

fn dreamcast_chd_header(mut rom: RomFile) -> Option<[u8; 256]> {
    let header = rom.read::<124>(0)?;
    if !header.starts_with(b"MComprHD") { return None; }
    let mut metadata = u64::from_be_bytes(header[48..56].try_into().ok()?);
    let mut track = 0u8;
    let mut logical_frame = 0u64;
    // CHD tracks occupy whole groups of four stored sectors. On GD-ROM,
    // Flycast's boot sector is the beginning of the third track (high-density).
    for _ in 0..110 {
        let entry = rom.read::<16>(metadata)?;
        let size = u32::from_be_bytes([0, entry[5], entry[6], entry[7]]);
        if matches!(&entry[..4], b"CHGD" | b"CHGT") {
            if !(32..=256).contains(&size) { return None; }
            let mut data = [0; 256];
            rom.read_into(metadata.checked_add(16)?, &mut data[..size as usize])?;
            let text = std::str::from_utf8(&data[..size as usize]).ok()?.trim_end_matches('\0');
            let field = |key| text.split_ascii_whitespace().find_map(|value| value.strip_prefix(key));
            track += 1;
            if field("TRACK:")?.parse::<u8>().ok()? != track
                || field("PREGAP:")? != "0" || field("POSTGAP:")? != "0"
                || field("SUBTYPE:")? != "NONE" {
                return None;
            }
            let frames: u64 = field("FRAMES:")?.parse().ok()?;
            if frames == 0 { return None; }
            if track == 3 {
                let offset = match field("TYPE:")? {
                    "MODE1" | "MODE1/2048" => 0,
                    "MODE1_RAW" | "MODE1/2352" => 16,
                    "MODE2" | "MODE2/2336" => 8,
                    "MODE2_RAW" | "MODE2/2352" | "CDI/2352" => 24,
                    _ => return None,
                };
                let frame = logical_frame.checked_mul(Disc::CHD_CD_SECTOR)?.checked_add(offset)?;
                let mut disc = ChdDisc::open_layout(rom, Disc::CHD_CD_SECTOR as usize)?;
                let mut bytes = [0; 256];
                disc.read(frame, &mut bytes)?;
                return Some(bytes);
            }
            logical_frame = logical_frame.checked_add(frames.div_ceil(4).checked_mul(4)?)?;
        }
        let next = u64::from_be_bytes(entry[8..16].try_into().ok()?);
        if next == 0 || next == metadata { return None; }
        metadata = next;
    }
    None
}

fn small_plain_text(path: &Path) -> Option<String> {
    let meta = plain_metadata(path)?;
    if !meta.is_file() || meta.len() > 65_536 { return None; }
    let mut text = String::new();
    File::open(path).ok()?.take(65_537).read_to_string(&mut text).ok()?;
    (text.len() <= 65_536).then_some(text)
}

fn local_disc_member(path: &Path, relative: &str) -> Option<std::path::PathBuf> {
    let relative = Path::new(relative);
    if relative.as_os_str().is_empty() || relative.components().any(|part| {
        !matches!(part, std::path::Component::Normal(_) | std::path::Component::CurDir)
    }) { return None; }
    let path = path.parent()?.join(relative);
    if !path.ancestors().all(|component| component.as_os_str().is_empty() || plain_metadata(component).is_some()) {
        return None;
    }
    plain_metadata(&path)?.is_file().then_some(path)
}

fn code_text(bytes: &[u8]) -> Option<String> {
    bytes.iter().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        .then(|| String::from_utf8_lossy(bytes).into_owned())
}

/// `SLUS-00594` from `SLUS_005.94`, `slus00594`, `SLUS-00594`.
fn playstation_serial(text: &str) -> Option<String> {
    let compact: String = text.trim().chars().filter(|c| !matches!(c, '_' | '-' | '.' | ' ')).collect();
    let compact = compact.to_ascii_uppercase();
    (compact.len() == 9 && compact.is_char_boundary(4)
        && compact[..4].bytes().all(|byte| byte.is_ascii_uppercase())
        && compact[4..].bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| format!("{}-{}", &compact[..4], &compact[4..]))
}

fn serial_from_cnf(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    text.lines().filter_map(|line| line.split_once('=')).find_map(|(key, executable)| {
        let key = key.trim();
        if !key.eq_ignore_ascii_case("BOOT2") && !key.eq_ignore_ascii_case("BOOT") { return None; }
        let file = executable.trim().rsplit(['\\', '/', ':']).next()?;
        playstation_serial(file.split(';').next()?)
    })
}

/// A code written in square brackets in the file name, in the shape this console uses.
fn named_code(stem: &str, platform: &str) -> Option<String> {
    // A PlayStation image named by its serial alone: `SLUS-20312.iso`.
    if matches!(platform, "ps1" | "ps2" | "psp") {
        if let Some(serial) = playstation_serial(stem) { return Some(serial); }
    }
    stem.split('[').skip(1).filter_map(|rest| rest.split_once(']')).map(|(tag, _)| tag.trim()).find_map(|tag| {
        match platform {
            "switch" | "3ds" | "wiiu" => {
                if tag.len() != 16 || !tag.bytes().all(|byte| byte.is_ascii_hexdigit()) { return None; }
                let mut id = tag.to_ascii_uppercase();
                // An update carries the game's own id with 800 at the end.
                if platform == "switch" && id.ends_with("800") { id.replace_range(13.., "000"); }
                Some(id)
            }
            "gc" | "wii" => (tag.len() == 6 && tag.as_bytes()[0].is_ascii_uppercase()).then(|| code_text(tag.as_bytes())).flatten(),
            "ps1" | "ps2" | "psp" | "ps3" | "vita" => playstation_serial(tag),
            _ => None,
        }
    })
}

fn dolphin_code(path: &Path, extension: &str) -> Option<String> {
    dolphin_disc_header(path, extension).map(|(id, _)| id)
}

/// Gecko code compatibility depends on the revision in the disc header. A filename hint
/// is good enough for a library label and must never select an emulator configuration to edit.
pub(crate) fn verified_dolphin_disc(path: &Path) -> Option<(String, u8)> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    dolphin_disc_header(path, &extension)
}

fn dolphin_disc_header(path: &Path, extension: &str) -> Option<(String, u8)> {
    let mut rom = RomFile::open(path)?;
    // The disc's own header sits at the start of a plain image, one sector into a WBFS file
    // and inside the second header of a WIA or RVZ file.
    let offset = match extension {
        "wbfs" => {
            let head = rom.read::<12>(0)?;
            if &head[..4] != b"WBFS" || !(9..=15).contains(&head[8]) { return None; }
            1u64 << head[8]
        }
        "rvz" | "wia" => {
            if !matches!(&rom.read::<4>(0)?, b"RVZ\x01" | b"WIA\x01") { return None; }
            0x58
        }
        _ => 0,
    };
    let header = rom.read::<32>(offset)?;
    disc_magic(&header)?;
    Some((code_text(&header[..6])?, header[7]))
}

/// PCSX2 2.8 identifies a boot ELF by XORing its little-endian 32-bit words. Its
/// "CRC" is neither the checksum of the image nor CRC32 of the executable.
pub(crate) fn verified_pcsx2_identity(path: &Path) -> Option<(String, u32)> {
    const MAX_BOOT_ELF: u32 = 32 * 1024 * 1024;
    let mut disc = Disc::open_image(path, true)?;
    let cnf = disc.root_file(b"SYSTEM.CNF", MAX_SYSTEM_CNF)?;
    let text = std::str::from_utf8(&cnf).ok()?;
    let mut boot = text.lines().filter_map(|line| line.split_once('='))
        .filter(|(key, _)| key.trim().eq_ignore_ascii_case("BOOT2"));
    let (_, executable) = boot.next()?;
    if boot.next().is_some() { return None; }
    let (device, executable) = executable.trim().split_once(':')?;
    if !device.eq_ignore_ascii_case("cdrom0") && !device.eq_ignore_ascii_case("cdrom") { return None; }
    let executable = executable.trim_start_matches(['\\', '/']).split(';').next()?;
    let parts = executable.split(['\\', '/']).collect::<Vec<_>>();
    if !(1..=16).contains(&parts.len()) || parts.iter().any(|part| part.is_empty() || matches!(*part, "." | "..")
        || !part.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))) {
        return None;
    }
    let serial = playstation_serial(parts.last()?)?;
    let refs = parts.iter().map(|part| part.as_bytes()).collect::<Vec<_>>();
    let elf = disc.iso_file(&refs, MAX_BOOT_ELF)?;
    let crc = pcsx2_elf_crc(&elf)?;
    Some((serial, crc))
}

fn pcsx2_elf_crc(elf: &[u8]) -> Option<u32> {
    if elf.len() < 52 || !elf.starts_with(b"\x7fELF\x01\x01\x01") { return None; }
    let crc = elf.chunks_exact(4).fold(0, |crc, word| crc ^ u32::from_le_bytes(word.try_into().unwrap()));
    (crc != 0).then_some(crc)
}

fn cartridge_code(path: &Path, offset: u64) -> Option<String> {
    code_text(&RomFile::open(path)?.read::<4>(offset)?)
}

fn n64_code(path: &Path) -> Option<String> {
    let mut header = RomFile::open(path)?.read::<0x40>(0)?;
    match header[..4] {
        [0x80, 0x37, 0x12, 0x40] => {}
        [0x37, 0x80, 0x40, 0x12] => header.chunks_exact_mut(2).for_each(|pair| pair.swap(0, 1)),
        [0x40, 0x12, 0x37, 0x80] => header.chunks_exact_mut(4).for_each(|word| word.reverse()),
        _ => return None,
    }
    code_text(&header[0x3b..0x3f])
}

fn ctr_title(path: &Path) -> Option<String> {
    let mut rom = RomFile::open(path)?;
    let id = match &rom.read::<4>(0x100)? {
        b"NCSD" => rom.read::<8>(0x108)?,
        b"NCCH" => rom.read::<8>(0x118)?,
        _ => return None,
    };
    let id = u64::from_le_bytes(id);
    (id != 0).then(|| format!("{id:016X}"))
}

/// Gets the Program ID of the executable NCCH Azahar opens. A cartridge's Media ID
/// is a separate field and cannot be used to select a replacement texture folder.
pub(crate) fn verified_azahar_program_id(path: &Path) -> Option<String> {
    const MEDIA_UNIT: u64 = 0x200;
    if !plain_metadata(path)?.is_file() { return None; }
    let mut rom = RomFile::open(path)?;
    let (offset, available) = match &rom.read::<4>(0x100)? {
        b"NCCH" => (0, rom.len),
        b"NCSD" => {
            let first = rom.read::<8>(0x120)?;
            let offset = u64::from(u32::from_le_bytes(first[..4].try_into().ok()?)) * MEDIA_UNIT;
            let size = u64::from(u32::from_le_bytes(first[4..].try_into().ok()?)) * MEDIA_UNIT;
            if offset < MEDIA_UNIT || size < MEDIA_UNIT || offset.checked_add(size)? > rom.len {
                return None;
            }
            (offset, size)
        }
        _ => return None,
    };
    let ncch = rom.read::<0x200>(offset)?;
    if &ncch[0x100..0x104] != b"NCCH" || ncch[0x18d] & 2 == 0 {
        return None;
    }
    let unit = MEDIA_UNIT.checked_mul(1u64.checked_shl(u32::from(ncch[0x18e]))?)?;
    let size = u64::from(u32::from_le_bytes(ncch[0x104..0x108].try_into().ok()?)).checked_mul(unit)?;
    if !(MEDIA_UNIT..=available).contains(&size) {
        return None;
    }
    let id = u64::from_le_bytes(ncch[0x118..0x120].try_into().ok()?);
    (id >> 32 == 0x0004_0000 && (id as u32) != 0).then(|| format!("{id:016X}"))
}

/// An unpacked Wii U game keeps its title id in `meta/meta.xml`, next to the `code` folder.
fn wii_u_title(path: &Path) -> Option<String> {
    let meta = path.parent()?.parent()?.join("meta").join("meta.xml");
    if !plain_metadata(&meta).is_some_and(|data| data.is_file() && data.len() <= 512 * 1024) { return None; }
    let text = fs::read_to_string(meta).ok()?;
    let value = text.split_once("<title_id")?.1.split_once('>')?.1.split('<').next()?.trim();
    (value.len() == 16 && value.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| value.to_ascii_uppercase())
}

/// A CD or DVD image read by logical 2048-byte sectors.
enum Disc {
    Native {
        rom: RomFile,
        /// Bytes before the data in each raw sector.
        raw: Option<u64>,
    },
    Cso(CsoDisc),
    Chd(ChdDisc),
    ChdCd { disc: ChdDisc, sector_offset: u64, frames: u64 },
}

impl Disc {
    const RAW_SECTOR: u64 = 2352;
    const CHD_CD_SECTOR: u64 = 2448;

    fn open_ps1_chd(path: &Path) -> Option<Self> {
        let mut rom = RomFile::open(path)?;
        let header = rom.read::<124>(0)?;
        if !header.starts_with(b"MComprHD") { return None; }
        let metadata = u64::from_be_bytes(header[48..56].try_into().ok()?);
        let entry = rom.read::<16>(metadata)?;
        if &entry[..4] != b"CHT2" { return None; }
        let size = u32::from_be_bytes([0, entry[5], entry[6], entry[7]]);
        if !(32..=256).contains(&size) { return None; }
        let mut values = vec![0; size as usize];
        rom.read_into(metadata.checked_add(16)?, &mut values)?;
        let values = std::str::from_utf8(&values).ok()?.trim_end_matches('\0');
        let mut fields = values.split_ascii_whitespace();
        if fields.next()? != "TRACK:1" { return None; }
        let sector_offset = match fields.next()? {
            "TYPE:MODE1_RAW" => 16,
            "TYPE:MODE2_RAW" => 24,
            _ => return None,
        };
        let frames: u64 = values.split_ascii_whitespace().find_map(|field| field.strip_prefix("FRAMES:"))?.parse().ok()?;
        if frames < 17 || !values.split_ascii_whitespace().any(|field| field == "PREGAP:0") {
            return None;
        }
        let disc = ChdDisc::open_layout(rom, Self::CHD_CD_SECTOR as usize)?;
        if frames.checked_mul(Self::CHD_CD_SECTOR)? > disc.logical_size { return None; }
        Some(Self::ChdCd { disc, sector_offset, frames })
    }

    fn open(path: &Path) -> Option<Self> {
        Self::open_image(path, false)
    }

    fn open_psp(path: &Path) -> Option<Self> {
        Self::open_image(path, true)
    }

    fn open_image(path: &Path, allow_psp_compression: bool) -> Option<Self> {
        let mut rom = RomFile::open(path)?;
        let head = rom.read::<16>(0)?;
        if allow_psp_compression {
            if head.starts_with(b"CISO") {
                return CsoDisc::open(rom).map(Self::Cso);
            }
            if head.starts_with(b"MComprHD") {
                return ChdDisc::open(rom).map(Self::Chd);
            }
            if head.starts_with(b"ZISO") || head.starts_with(b"\0PBP") {
                return None;
            }
        }
        let sync = head[0] == 0 && head[11] == 0 && head[1..11].iter().all(|&byte| byte == 0xff);
        let raw = sync.then(|| if head[15] == 2 { 24 } else { 16 });
        Some(Self::Native { rom, raw })
    }

    fn read(&mut self, mut offset: u64, mut bytes: &mut [u8]) -> Option<()> {
        let (rom, data) = match self {
            Self::Cso(image) => return image.read(offset, bytes),
            Self::Chd(image) => return image.read(offset, bytes),
            Self::ChdCd { disc, sector_offset, frames } => {
                let sector_size = ISO_SECTOR as u64;
                if offset.checked_add(bytes.len() as u64)? > frames.checked_mul(sector_size)? { return None; }
                while !bytes.is_empty() {
                    let within = offset % sector_size;
                    let chunk = bytes.len().min((sector_size - within) as usize);
                    let (now, rest) = std::mem::take(&mut bytes).split_at_mut(chunk);
                    let file_offset = offset / sector_size * Self::CHD_CD_SECTOR + *sector_offset + within;
                    disc.read(file_offset, now)?;
                    offset += chunk as u64;
                    bytes = rest;
                }
                return Some(());
            }
            Self::Native { rom, raw: None } => return rom.read_into(offset, bytes),
            Self::Native { rom, raw: Some(data) } => (rom, *data),
        };
        while !bytes.is_empty() {
            let within = offset % ISO_SECTOR as u64;
            let take = bytes.len().min((ISO_SECTOR as u64 - within) as usize);
            let (now, rest) = std::mem::take(&mut bytes).split_at_mut(take);
            rom.read_into(offset / ISO_SECTOR as u64 * Self::RAW_SECTOR + data + within, now)?;
            offset += take as u64;
            bytes = rest;
        }
        Some(())
    }

    /// A small file in the root directory, by name without its `;1` version.
    fn root_file(&mut self, wanted: &[u8], max_size: u32) -> Option<Vec<u8>> {
        self.iso_file(&[wanted], max_size)
    }

    fn iso_file(&mut self, path: &[&[u8]], max_size: u32) -> Option<Vec<u8>> {
        let (&name, parents) = path.split_last()?;
        let mut pvd = [0; ISO_SECTOR];
        self.read(16 * ISO_SECTOR as u64, &mut pvd)?;
        if &pvd[..7] != b"\x01CD001\x01" || pvd[128..132] != [0, 8, 8, 0] { return None; }
        // The size the volume declares is not held against the file: the data track of a CD
        // with music is shorter than the disc.
        let root = iso_entry(&pvd[156..], u64::MAX)?;
        if root.multi_extent { return None; }
        let root = (root.offset, root.size, root.directory);
        let folder = parents.iter().try_fold(root, |folder, part| self.iso_child(folder, part))?;
        let (offset, size, is_directory) = self.iso_child(folder, name)?;
        if is_directory || !(1..=max_size).contains(&size) { return None; }
        let mut file = vec![0; size as usize];
        self.read(offset, &mut file)?;
        Some(file)
    }

    fn iso_child(&mut self, folder: (u64, u32, bool), wanted: &[u8]) -> Option<(u64, u32, bool)> {
        let (offset, size, is_directory) = folder;
        if !is_directory || !(34..=MAX_ISO_ROOT).contains(&size) { return None; }
        let mut directory = vec![0; size as usize];
        self.read(offset, &mut directory)?;
        for block in directory.chunks(ISO_SECTOR) {
            let mut rest = block;
            while let Some(&size) = rest.first().filter(|&&size| size != 0) {
                let record = rest.get(..usize::from(size))?;
                rest = &rest[usize::from(size)..];
                let name = record.get(33..33 + usize::from(*record.get(32)?))?;
                if !name.split(|&byte| byte == b';').next()?.eq_ignore_ascii_case(wanted) { continue; }
                let entry = iso_entry(record, u64::MAX)?;
                return (!entry.multi_extent).then_some((entry.offset, entry.size, entry.directory));
            }
        }
        None
    }
}

/// A parentless CHD v5 DVD image with 2048-byte PSP logical sectors.
struct ChdDisc {
    image: chd::Chd<BufReader<File>>,
    file_size: u64,
    logical_size: u64,
    unit_size: usize,
    decoded: Vec<u8>,
    encoded: Vec<u8>,
    cached_hunk: Option<usize>,
}

impl ChdDisc {
    const HEADER_SIZE: usize = 124;
    const MAP_HEADER_SIZE: usize = 16;
    const MAX_LOGICAL_SIZE: u64 = 2 * 1024 * 1024 * 1024;
    const MAX_HUNK_SIZE: usize = 256 * 1024;
    const MAX_REFERENCES: usize = 64;

    fn open(rom: RomFile) -> Option<Self> {
        Self::open_layout(rom, ISO_SECTOR)
    }

    fn open_layout(rom: RomFile, sector_size: usize) -> Option<Self> {
        Self::open_layout_up_to(rom, sector_size, Self::MAX_LOGICAL_SIZE)
    }

    fn open_layout_up_to(mut rom: RomFile, sector_size: usize, max_logical_size: u64) -> Option<Self> {
        let header = rom.read::<{ Self::HEADER_SIZE }>(0)?;
        if header[8..16] != [0, 0, 0, Self::HEADER_SIZE as u8, 0, 0, 0, 5]
            || header[104..].iter().any(|&byte| byte != 0)
        {
            return None;
        }
        let logical_size = u64::from_be_bytes(header[32..40].try_into().ok()?);
        let map_offset = u64::from_be_bytes(header[40..48].try_into().ok()?);
        let hunk_size = u32::from_be_bytes(header[56..60].try_into().ok()?) as usize;
        let unit_size = u32::from_be_bytes(header[60..64].try_into().ok()?) as usize;
        if unit_size != sector_size || !(sector_size..=Self::MAX_HUNK_SIZE).contains(&hunk_size)
            || hunk_size % sector_size != 0 || logical_size % sector_size as u64 != 0
            || !(17 * sector_size as u64..=max_logical_size).contains(&logical_size)
            || map_offset < Self::HEADER_SIZE as u64
        {
            return None;
        }
        // CHD V5 metadata does not make a CD/HD sector layout into a PSP DVD.
        // Keep only the raw-sector codecs that MAME's createdvd supplies.
        if header[16..32].chunks_exact(4).any(|codec| {
            !matches!(codec, [0, 0, 0, 0] | b"zlib" | b"lzma" | b"huff" | b"flac" | b"zstd")
                && !(sector_size == Disc::CHD_CD_SECTOR as usize
                    && matches!(codec, b"cdzl" | b"cdlz" | b"cdfl" | b"cdzs"))
        }) {
            return None;
        }
        let hunk_count = logical_size.div_ceil(hunk_size as u64);
        let map_size = if header[16..20] == [0; 4] {
            hunk_count * 4
        } else {
            let map = rom.read::<{ Self::MAP_HEADER_SIZE }>(map_offset)?;
            let bytes = u64::from(u32::from_be_bytes(map[..4].try_into().ok()?));
            // An entry uses at most eight Huffman bits, 24 length bits and a
            // 16-bit CRC, or a reference up to 32 bits. Leave room for the tree.
            if bytes == 0 || bytes > hunk_count * 8 + 1024
                || map[12] > 24 || map[13] > 32 || map[14] > 32
            {
                return None;
            }
            Self::MAP_HEADER_SIZE as u64 + bytes
        };
        if map_offset.checked_add(map_size)? > rom.len {
            return None;
        }
        rom.file.seek(SeekFrom::Start(0)).ok()?;
        let image = chd::Chd::open(BufReader::new(rom.file), None).ok()?;
        Some(Self {
            image, file_size: rom.len, logical_size, unit_size, decoded: vec![0; hunk_size],
            encoded: Vec::new(), cached_hunk: None,
        })
    }

    fn read(&mut self, mut offset: u64, mut bytes: &mut [u8]) -> Option<()> {
        if offset.checked_add(bytes.len() as u64)? > self.logical_size {
            return None;
        }
        let hunk_size = self.decoded.len() as u64;
        while !bytes.is_empty() {
            let hunk = (offset / hunk_size) as usize;
            let within = (offset % hunk_size) as usize;
            let take = bytes.len().min(self.decoded.len() - within);
            let (now, rest) = std::mem::take(&mut bytes).split_at_mut(take);
            self.load_hunk(hunk)?;
            now.copy_from_slice(&self.decoded[within..within + take]);
            offset += take as u64;
            bytes = rest;
        }
        Some(())
    }

    fn load_hunk(&mut self, logical: usize) -> Option<()> {
        use chd::map::{CompressionTypeV5, MapEntry};

        if self.cached_hunk == Some(logical) {
            return Some(());
        }
        self.cached_hunk = None;
        let mut hunk = logical;
        // The library follows self-references recursively. Resolve them here
        // before decoding, so a cycle or a long chain has a fixed cost.
        for _ in 0..=Self::MAX_REFERENCES {
            let (offset, size) = match self.image.map().get_entry(hunk)? {
                MapEntry::V5Uncompressed(entry) if entry.block_offset() == 0 => {
                    self.decoded.fill(0);
                    self.cached_hunk = Some(logical);
                    return Some(());
                }
                MapEntry::V5Uncompressed(entry) => (entry.block_offset(), entry.block_size()),
                MapEntry::V5Compressed(entry) => match entry.hunk_type().ok()? {
                    CompressionTypeV5::CompressionSelf => {
                        hunk = usize::try_from(entry.block_offset()).ok()?;
                        continue;
                    }
                    CompressionTypeV5::CompressionNone
                    | CompressionTypeV5::CompressionType0
                    | CompressionTypeV5::CompressionType1
                    | CompressionTypeV5::CompressionType2
                    | CompressionTypeV5::CompressionType3 => (entry.block_offset(), entry.block_size()),
                    _ => return None,
                },
                MapEntry::LegacyEntry(_) => return None,
            };
            if offset < Self::HEADER_SIZE as u64 || !(1..=self.decoded.len() as u32).contains(&size)
                || offset.checked_add(u64::from(size))? > self.file_size
            {
                return None;
            }
            let size = self.image.hunk(hunk as u32).ok()?.read_hunk_in(&mut self.encoded, &mut self.decoded).ok()?;
            // chd reports the number of decoded data bytes when subcode is disabled,
            // while writing them at their original 2448-byte frame offsets.
            let cd_data_len = self.decoded.len() / Disc::CHD_CD_SECTOR as usize * Disc::RAW_SECTOR as usize;
            if size != self.decoded.len() && !(self.unit_size == Disc::CHD_CD_SECTOR as usize && size == cd_data_len) {
                return None;
            }
            self.cached_hunk = Some(logical);
            return Some(());
        }
        None
    }
}

/// An original Xbox DVD kept as a CHD (MAME's createdvd: 2048-byte sectors, as stored), read for the
/// game's title in its default.xbe. A dual-layer disc is up to 8.5 GB.
pub(crate) struct XboxChd(ChdDisc);

impl XboxChd {
    const MAX_LOGICAL_SIZE: u64 = 8_547_991_552;

    pub(crate) fn open(path: &Path) -> Option<Self> {
        ChdDisc::open_layout_up_to(RomFile::open(path)?, ISO_SECTOR, Self::MAX_LOGICAL_SIZE).map(Self)
    }

    pub(crate) fn len(&self) -> u64 { self.0.logical_size }

    pub(crate) fn read(&mut self, offset: u64, bytes: &mut [u8]) -> Option<()> { self.0.read(offset, bytes) }
}

/// Reads CISO v0/v1 frames for PSP texture identity. Allocation is independent of disc size.
struct CsoDisc {
    rom: RomFile,
    logical_size: u64,
    frame_size: usize,
    index_end: u64,
    data_end: u64,
    alignment: u64,
    cached_frame: Option<u64>,
    decoded: Vec<u8>,
    encoded: Vec<u8>,
    inflater: flate2::Decompress,
}

impl CsoDisc {
    const HEADER_SIZE: u64 = 24;
    const PLAIN: u32 = 1 << 31;
    // This is the upper frame size supported by maxcso.
    const MAX_FRAME_SIZE: usize = 256 * 1024;
    const MAX_ALIGNMENT_SHIFT: u8 = 16;
    const MAX_LOGICAL_SIZE: u64 = 4 * 1024 * 1024 * 1024;

    fn open(mut rom: RomFile) -> Option<Self> {
        let header = rom.read::<24>(0)?;
        let logical_size = u64::from_le_bytes(header[8..16].try_into().ok()?);
        let frame_size = u32::from_le_bytes(header[16..20].try_into().ok()?) as usize;
        let shift = header[21];
        if header[20] > 1 || shift > Self::MAX_ALIGNMENT_SHIFT
            || !(ISO_SECTOR..=Self::MAX_FRAME_SIZE).contains(&frame_size) || !frame_size.is_power_of_two()
            || !(ISO_SECTOR as u64..=Self::MAX_LOGICAL_SIZE).contains(&logical_size)
            || logical_size % ISO_SECTOR as u64 != 0
        {
            return None;
        }

        // v0/v1 implementations put the table after the fixed header, even when
        // the advisory header_size field was left zero by the encoder.
        let frame_count = logical_size.div_ceil(frame_size as u64);
        let last_index = Self::HEADER_SIZE + frame_count * 4;
        let index_end = last_index + 4;
        let alignment = 1u64 << shift;
        let final_word = u32::from_le_bytes(rom.read::<4>(last_index)?);
        let data_end = u64::from(final_word & !Self::PLAIN) * alignment;
        if !(index_end..=rom.len).contains(&data_end) {
            return None;
        }
        Some(Self {
            rom, logical_size, frame_size, index_end, data_end, alignment, cached_frame: None,
            decoded: vec![0; frame_size + 1], encoded: Vec::new(),
            inflater: flate2::Decompress::new(false),
        })
    }

    fn read(&mut self, mut offset: u64, mut bytes: &mut [u8]) -> Option<()> {
        if offset.checked_add(bytes.len() as u64)? > self.logical_size {
            return None;
        }
        while !bytes.is_empty() {
            let frame = offset / self.frame_size as u64;
            let within = (offset % self.frame_size as u64) as usize;
            let take = bytes.len().min(self.frame_size - within);
            let (now, rest) = std::mem::take(&mut bytes).split_at_mut(take);
            self.load_frame(frame)?;
            now.copy_from_slice(&self.decoded[within..within + take]);
            offset += take as u64;
            bytes = rest;
        }
        Some(())
    }

    fn load_frame(&mut self, frame: u64) -> Option<()> {
        if self.cached_frame == Some(frame) {
            return Some(());
        }
        let words = self.rom.read::<8>(Self::HEADER_SIZE + frame * 4)?;
        let word = u32::from_le_bytes(words[..4].try_into().ok()?);
        let next = u32::from_le_bytes(words[4..].try_into().ok()?);
        let start = u64::from(word & !Self::PLAIN) * self.alignment;
        let end = u64::from(next & !Self::PLAIN) * self.alignment;
        let span = end.checked_sub(start)?;
        if start < self.index_end || end > self.data_end || span == 0 {
            return None;
        }

        self.cached_frame = None;
        let size = self.frame_size;
        if word & Self::PLAIN != 0 {
            // The final plain frame may only contain the remaining sectors.
            let needed = (self.logical_size - frame * size as u64).min(size as u64);
            if span < needed || span > size as u64 + self.alignment - 1 {
                return None;
            }
            self.rom.read_into(start, &mut self.decoded[..needed as usize])?;
        } else {
            // Extra bytes allow for DEFLATE overhead and the indexed alignment gap.
            if span > 2 * size as u64 + self.alignment - 1 {
                return None;
            }
            self.encoded.resize(span as usize, 0);
            self.rom.read_into(start, &mut self.encoded)?;
            self.inflater.reset(false);
            let status = self.inflater.decompress(
                &self.encoded, &mut self.decoded, flate2::FlushDecompress::Finish,
            ).ok()?;
            if status != flate2::Status::StreamEnd || self.inflater.total_out() != size as u64 {
                return None;
            }
        }
        self.cached_frame = Some(frame);
        Some(())
    }
}

fn plain_metadata(path: &Path) -> Option<fs::Metadata> {
    let metadata = fs::symlink_metadata(path).ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    (!metadata.is_symlink()).then_some(metadata)
}

fn is_vita_directory(path: &Path) -> bool {
    let sys = path.join("sce_sys");
    let sfo = sys.join("param.sfo");
    if !plain_metadata(path).is_some_and(|meta| meta.is_dir())
        || !plain_metadata(&sys).is_some_and(|meta| meta.is_dir())
        || !plain_metadata(&path.join("eboot.bin"))
            .is_some_and(|meta| meta.is_file() && meta.len() > 0)
        || !plain_metadata(&sfo).is_some_and(|meta| meta.is_file() && meta.len() <= MAX_SFO)
    {
        return false;
    }
    let Some(mut file) = RomFile::open(&sfo).filter(|file| (20..=MAX_SFO).contains(&file.len))
    else {
        return false;
    };
    let mut bytes = vec![0; file.len as usize];
    file.read_into(0, &mut bytes).is_some() && valid_vita_sfo(&bytes).is_some()
}

fn valid_vita_sfo(bytes: &[u8]) -> Option<()> {
    sfo_identifier(bytes, b"TITLE_ID\0").map(|_| ())
}

fn sfo_identifier<'a>(bytes: &'a [u8], key: &[u8]) -> Option<&'a str> {
    if !bytes.starts_with(b"\0PSF") {
        return None;
    }
    let header_field = |offset: usize| {
        Some(u32::from_le_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?) as usize)
    };
    let (keys, values, count) = (header_field(8)?, header_field(12)?, header_field(16)?);
    if !(1..=1000).contains(&count)
        || keys < 20 + 16 * count
        || values < keys
        || values > bytes.len()
    {
        return None;
    }
    for index in 0..count {
        let at = 20 + 16 * index;
        let name_offset =
            keys.checked_add(u16::from_le_bytes(bytes[at..at + 2].try_into().ok()?) as usize)?;
        if name_offset >= values {
            return None;
        }
        if !bytes[name_offset..values].starts_with(key) {
            continue;
        }
        let format = u16::from_le_bytes(bytes[at + 2..at + 4].try_into().ok()?);
        let length = header_field(at + 4)?;
        if format != 0x0204 || length != 10 || length > header_field(at + 8)? {
            return None;
        }
        let value_offset = values.checked_add(header_field(at + 12)?)?;
        let id = bytes.get(value_offset..value_offset.checked_add(length)?)?;
        return (id[9] == 0 && id[..9].iter().all(u8::is_ascii_alphanumeric))
            .then(|| std::str::from_utf8(&id[..9]).ok()).flatten();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let base = std::env::temp_dir();
            loop {
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = base.join(format!("aster-rom-signatures-{}-{id}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(err) => panic!("could not create fixture: {err}"),
                }
            }
        }

        fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, bytes).unwrap();
            path
        }

        fn detect(&self, extension: &str, bytes: &[u8]) -> Option<&'static str> {
            detect_platform(&self.put("fake-image", bytes), extension)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("fake-image"));
            let _ = fs::remove_file(self.0.join("sce_sys/param.sfo"));
            let _ = fs::remove_file(self.0.join("eboot.bin"));
            let _ = fs::remove_dir(self.0.join("sce_sys"));
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn azahar_texture_identity_is_the_executable_program_id() {
        let fixture = Fixture::new();
        const GAME: u64 = 0x0004_0000_0f70_0100;
        const OTHER: u64 = 0x0004_0000_0f70_0200;
        let mut ncch = [0; 0x400];
        ncch[0x100..0x104].copy_from_slice(b"NCCH");
        ncch[0x104..0x108].copy_from_slice(&2u32.to_le_bytes());
        ncch[0x118..0x120].copy_from_slice(&GAME.to_le_bytes());
        ncch[0x18d] = 2;
        assert_eq!(verified_azahar_program_id(&fixture.put("fake-image", &ncch)).as_deref(), Some("000400000F700100"));

        let mut cartridge = [0; 0x800];
        cartridge[0x100..0x104].copy_from_slice(b"NCSD");
        cartridge[0x108..0x110].copy_from_slice(&OTHER.to_le_bytes());
        cartridge[0x120..0x124].copy_from_slice(&2u32.to_le_bytes());
        cartridge[0x124..0x128].copy_from_slice(&2u32.to_le_bytes());
        cartridge[0x400..].copy_from_slice(&ncch);
        assert_eq!(verified_azahar_program_id(&fixture.put("fake-image", &cartridge)).as_deref(), Some("000400000F700100"));
        assert_eq!(verified_azahar_program_id(&fixture.put("fake-image", &cartridge[..0x7ff])), None);

        cartridge[0x120..0x124].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(verified_azahar_program_id(&fixture.put("fake-image", &cartridge)), None);
        ncch[0x18e] = 255;
        assert_eq!(verified_azahar_program_id(&fixture.put("fake-image", &ncch)), None);
        ncch[0x18e] = 0;
        ncch[0x18d] = 1;
        assert_eq!(verified_azahar_program_id(&fixture.put("fake-image", &ncch)), None);
        ncch[0x18d] = 2;
        ncch[0x118..0x120].copy_from_slice(&0x0004_000e_0f70_0100u64.to_le_bytes());
        assert_eq!(verified_azahar_program_id(&fixture.put("fake-image", &ncch)), None);
        assert_eq!(verified_azahar_program_id(&fixture.put("fake-image", &[0; 0x400])), None);
    }

    #[test]
    fn nes_checks_prg_and_trainer_size_in_ines_and_nes2() {
        let fixture = Fixture::new();
        let mut rom = vec![0; 16 + 16 * 1024];
        rom[..4].copy_from_slice(b"NES\x1a");
        rom[4] = 1;
        assert_eq!(fixture.detect("nes", &rom), Some("nes"));
        rom[6] = 4;
        assert_eq!(fixture.detect("nes", &rom), None);
        rom.resize(rom.len() + 512, 0);
        assert_eq!(fixture.detect("bin", &rom), Some("nes"));
        rom[7] = 8;
        rom[9] = 1;
        assert_eq!(fixture.detect("nes", &rom), None);
        rom[4] = 14 << 2;
        rom[9] = 0x0f;
        assert_eq!(fixture.detect("nes", &rom), Some("nes"));
        rom[4] = 0xff;
        assert_eq!(fixture.detect("nes", &rom), None);
    }

    #[test]
    fn game_boy_and_gba_checksums_do_not_need_logo_data() {
        let fixture = Fixture::new();
        let mut gb = vec![0; 32 * 1024];
        gb[0x14d] = 0u8.wrapping_sub(25);
        assert_eq!(fixture.detect("gb", &gb), Some("gb"));
        assert_eq!(fixture.detect("gbc", &gb), None);
        gb[0x143] = 0x80;
        gb[0x14d] = gb[0x14d].wrapping_sub(0x80);
        assert_eq!(fixture.detect("gb", &gb), Some("gb"));
        assert_eq!(fixture.detect("gbc", &gb), Some("gbc"));
        gb[0x143] = 0xc0;
        gb[0x14d] = gb[0x14d].wrapping_sub(0x40);
        assert_eq!(fixture.detect("gb", &gb), Some("gbc"));
        gb[0x136] = 1;
        assert_eq!(fixture.detect("gb", &gb), None);

        let mut gba = [0; 0xc0];
        gba[0xb2] = 0x96;
        assert_eq!(fixture.detect("gba", &gba), None);
        gba[0xbd] = 0u8.wrapping_sub(0x96 + 0x19);
        assert_eq!(fixture.detect("gba", &gba), Some("gba"));
        assert_eq!(fixture.detect("gba", &gba[..0xbe]), None);
    }

    fn gba_cartridge() -> Vec<u8> {
        let mut rom = vec![0; 0x200];
        rom[0xac..0xb0].copy_from_slice(b"AXVE");
        rom[0xb2] = 0x96;
        rom[0xbd] = rom[0xa0..0xbd].iter().fold(0u8, |sum, byte| sum.wrapping_sub(*byte)).wrapping_sub(0x19);
        rom
    }

    fn crc32(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0u32, |crc, byte| (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 }
        }))
    }

    /// The 7z variable-length number, for the small values these fixtures need.
    fn number(out: &mut Vec<u8>, value: usize) {
        if value < 0x80 { out.push(value as u8); } else {
            assert!(value < 0x4000);
            out.extend([0x80 | (value >> 8) as u8, value as u8]);
        }
    }

    /// A stored 7z with every file in one block, laid out the way 7-Zip writes a solid archive.
    fn sevenz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let packed: Vec<u8> = files.iter().flat_map(|(_, data)| data.iter().copied()).collect();
        let mut header = vec![0x01, 0x04, 0x06, 0x00, 0x01, 0x09];
        number(&mut header, packed.len());
        header.extend([0x00, 0x07, 0x0b, 0x01, 0x00, 0x01, 0x01, 0x00, 0x0c]);
        number(&mut header, packed.len());
        header.extend([0x00, 0x08, 0x0d]);
        number(&mut header, files.len());
        if files.len() > 1 {
            header.push(0x09);
            for (_, data) in &files[..files.len() - 1] { number(&mut header, data.len()); }
        }
        header.extend([0x00, 0x00, 0x05]);
        number(&mut header, files.len());
        let mut names = vec![0u8];
        for (name, _) in files {
            for unit in name.encode_utf16() { names.extend(unit.to_le_bytes()); }
            names.extend([0, 0]);
        }
        header.push(0x11);
        number(&mut header, names.len());
        header.extend(names);
        header.extend([0x00, 0x00]);
        let mut start = (packed.len() as u64).to_le_bytes().to_vec();
        start.extend((header.len() as u64).to_le_bytes());
        start.extend(crc32(&header).to_le_bytes());
        let mut out = b"7z\xbc\xaf\x27\x1c\x00\x04".to_vec();
        out.extend(crc32(&start).to_le_bytes());
        out.extend(start);
        out.extend(packed);
        out.extend(header);
        out
    }

    #[test]
    fn sevenz_cartridges_are_read_in_memory_with_the_zip_rules() {
        let fixture = Fixture::new();
        let rom = gba_cartridge();
        let read = |bytes: &[u8]| sevenz_cartridge(&fixture.put("fake-image", bytes));
        let found = read(&sevenz(&[("Advance Wars.gba", &rom)])).unwrap();
        assert_eq!((found.platform, found.name.as_str(), found.serial.as_deref()), ("gba", "Advance Wars", Some("AXVE")));
        // A note packed ahead of the cartridge in the same solid block is decoded and skipped.
        let found = read(&sevenz(&[("readme.txt", b"notes"), ("Advance Wars.gba", &rom)])).unwrap();
        assert_eq!(found.name, "Advance Wars");
        let archive = sevenz(&[("Advance Wars.gba", &rom)]);
        assert!(read(&archive[..archive.len() - 3]).is_none(), "truncated");
        assert!(read(&[]).is_none(), "empty file");
        assert!(read(&sevenz(&[])).is_none(), "no files");
        assert!(read(&sevenz(&[("a.gba", &rom), ("b.gba", &rom)])).is_none(), "two cartridges");
        assert!(read(&sevenz(&[("a.gba", &rom), ("tool.exe", b"MZ")])).is_none(), "something else inside");
        assert!(read(&sevenz(&[("../a.gba", &rom)])).is_none(), "path outside the archive");
        let mut broken = rom.clone();
        broken[0xbd] ^= 1;
        assert!(read(&sevenz(&[("a.gba", &broken)])).is_none(), "bad header checksum");
    }

    #[test]
    fn zip_cartridges_keep_their_checks() {
        use std::io::Write;
        let fixture = Fixture::new();
        let rom = gba_cartridge();
        let zip = |files: &[(&str, &[u8])]| {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            for (name, data) in files {
                writer.start_file(*name, options).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap().into_inner()
        };
        let found = zip_cartridge(&fixture.put("fake-image", &zip(&[("readme.txt", b"notes"), ("Advance Wars.gba", &rom)]))).unwrap();
        assert_eq!((found.platform, found.name.as_str(), found.serial.as_deref()), ("gba", "Advance Wars", Some("AXVE")));
        assert!(zip_cartridge(&fixture.put("fake-image", &zip(&[("a.gba", &rom[..0xbe])]))).is_none());
        assert!(zip_cartridge(&fixture.put("fake-image", &zip(&[("a.gba", &rom), ("b.gba", &rom)]))).is_none());
    }

    #[test]
    fn n64_byte_orders_and_ds_header_bounds() {
        let fixture = Fixture::new();
        for magic in [
            [0x80, 0x37, 0x12, 0x40],
            [0x37, 0x80, 0x40, 0x12],
            [0x40, 0x12, 0x37, 0x80],
        ] {
            let mut rom = [0; 64];
            rom[..4].copy_from_slice(&magic);
            assert_eq!(fixture.detect("n64", &rom), Some("n64"));
            assert_eq!(fixture.detect("n64", &magic), None);
        }
        let mut ds = [0u8; 0x220];
        ds[0x20..0x24].copy_from_slice(&0x200u32.to_le_bytes());
        ds[0x2c] = 16;
        ds[0x30..0x34].copy_from_slice(&0x210u32.to_le_bytes());
        ds[0x3c] = 16;
        // Independently generated CRC-16/ARC polynomial result with NDS initial register 0xffff.
        ds[0x15e..0x160].copy_from_slice(&0x8e9bu16.to_le_bytes());
        assert_eq!(fixture.detect("nds", &ds), Some("nds"));
        assert_eq!(fixture.detect("nds", &ds[..0x21f]), None);
        ds[10] = 1;
        assert_eq!(fixture.detect("nds", &ds), None);
    }

    #[test]
    fn raw_dolphin_disc_magics_and_modern_headers() {
        let fixture = Fixture::new();
        let mut header = [0; 32];
        header[0x1c..].copy_from_slice(&[0xc2, 0x33, 0x9f, 0x3d]);
        assert_eq!(fixture.detect("iso", &header), Some("gc"));
        header[0x18..0x1c].copy_from_slice(&[0x5d, 0x1c, 0x9e, 0xa3]);
        assert_eq!(fixture.detect("iso", &header), Some("wii"));
        assert_eq!(fixture.detect("rvz", &header), None);
        assert_eq!(fixture.detect("chd", &header), None);

        let mut card = [0; 0x200];
        card[0x100..0x104].copy_from_slice(b"NCSD");
        assert_eq!(fixture.detect("3ds", &card), None);
        card[0x104] = 1;
        assert_eq!(fixture.detect("3ds", &card), Some("3ds"));
        card[0x100..0x104].copy_from_slice(b"NCCH");
        assert_eq!(fixture.detect("cxi", &card), Some("3ds"));
        assert_eq!(fixture.detect("cia", &card), None);

        let mut nro = [0; 0x80];
        nro[0x10..0x14].copy_from_slice(b"NRO0");
        nro[0x18] = 0x80;
        assert_eq!(fixture.detect("nro", &nro), Some("switch"));
        nro[0x18] = 0x81;
        assert_eq!(fixture.detect("nro", &nro), None);
        assert_eq!(fixture.detect("nsp", &nro), None);
    }

    #[test]
    fn wii_u_raw_and_wrapped_conditions_are_distinct() {
        let fixture = Fixture::new();
        let mut wud = vec![0; 0x10004];
        wud[..4].copy_from_slice(b"WUP-");
        wud[0x10000..].copy_from_slice(&[0xcc, 0x54, 0x9e, 0xb9]);
        assert_eq!(fixture.detect("wud", &wud), Some("wiiu"));
        assert_eq!(fixture.detect("wud", &wud[..wud.len() - 1]), None);

        let mut wux = [0; 32];
        wux[..8].copy_from_slice(b"WUX0\x2e\xd0\x99\x10");
        assert_eq!(fixture.detect("wux", &wux), Some("wiiu"));
        wux[4] = 0;
        assert_eq!(fixture.detect("wux", &wux), None);

        let mut rpx = [0; 0x34];
        rpx[..9].copy_from_slice(b"\x7fELF\x01\x02\x01\xca\xfe");
        rpx[19] = 20;
        assert_eq!(fixture.detect("rpx", &rpx), Some("wiiu"));
        rpx[7] = 0;
        assert_eq!(fixture.detect("rpx", &rpx), None);
    }

    fn iso_number(number: u32) -> [u8; 8] {
        let mut bytes = [0; 8];
        bytes[..4].copy_from_slice(&number.to_le_bytes());
        bytes[4..].copy_from_slice(&number.to_be_bytes());
        bytes
    }

    fn iso_record(name: &[u8], sector: u32, size: u32, flags: u8) -> Vec<u8> {
        let mut record = vec![0; 33 + name.len() + usize::from(name.len() % 2 == 0)];
        record[0] = record.len() as u8;
        record[2..10].copy_from_slice(&iso_number(sector));
        record[10..18].copy_from_slice(&iso_number(size));
        record[25] = flags;
        record[28..32].copy_from_slice(&[1, 0, 0, 1]);
        record[32] = name.len() as u8;
        record[33..33 + name.len()].copy_from_slice(name);
        record
    }

    fn bootable_iso(name: &[u8], cnf: &[u8]) -> Vec<u8> {
        const PVD: usize = 16 * ISO_SECTOR;
        let mut rom = vec![0; 24 * ISO_SECTOR];
        rom[PVD..PVD + 7].copy_from_slice(b"\x01CD001\x01");
        rom[PVD + 80..PVD + 88].copy_from_slice(&iso_number(24));
        rom[PVD + 128..PVD + 132].copy_from_slice(&[0, 8, 8, 0]);
        let root = iso_record(&[0], 20, (2 * ISO_SECTOR) as u32, 2);
        rom[PVD + 156..PVD + 156 + root.len()].copy_from_slice(&root);
        let parent = iso_record(&[1], 20, (2 * ISO_SECTOR) as u32, 2);
        rom[17 * ISO_SECTOR..17 * ISO_SECTOR + 7].copy_from_slice(b"\xffCD001\x01");
        let entries = [root, parent].concat();
        rom[20 * ISO_SECTOR..20 * ISO_SECTOR + entries.len()].copy_from_slice(&entries);
        // SYSTEM.CNF can live in a later sector after zero-padded root records.
        let entry = iso_record(name, 22, cnf.len() as u32, 0);
        rom[21 * ISO_SECTOR..21 * ISO_SECTOR + entry.len()].copy_from_slice(&entry);
        rom[22 * ISO_SECTOR..22 * ISO_SECTOR + cnf.len()].copy_from_slice(cnf);
        rom
    }

    #[test]
    fn ps1_and_ps2_use_the_root_entry_not_a_random_string() {
        let fixture = Fixture::new();
        let ps1 = bootable_iso(b"SYSTEM.CNF;1", b"BOOT = cdrom:\\SCUS_000.00;1\r\n");
        let ps2 = bootable_iso(
            b"system.cnf;1",
            b"\nBOOT2=cdrom0:\\SLUS_000.00;1\r\nVER=1.10\r\n",
        );
        assert_eq!(fixture.detect("bin", &ps1), Some("ps1"));
        assert_eq!(fixture.detect("iso", &ps2), Some("ps2"));
        let no_entry = bootable_iso(b"README.TXT;1", b"BOOT2=cdrom0:\\SLUS_000.00;1\n");
        assert_eq!(fixture.detect("iso", &no_entry), None);
        let no_boot = bootable_iso(b"SYSTEM.CNF;1", b"NOTBOOT2=cdrom0:\\SLUS_000.00;1\n");
        assert_eq!(fixture.detect("iso", &no_boot), None);
        let conflicting = bootable_iso(
            b"SYSTEM.CNF",
            b"BOOT2=cdrom0:\\SLUS_000.00;1\nBOOT=cdrom:\\SCUS_000.00;1\n",
        );
        assert_eq!(fixture.detect("iso", &conflicting), None);
    }

    /// The same image as the raw sectors of a CD: 2352 bytes each, the data 24 bytes in (mode 2).
    fn raw_cd(plain: &[u8]) -> Vec<u8> {
        let mut raw = Vec::new();
        for sector in plain.chunks(ISO_SECTOR) {
            let mut bytes = vec![0u8; 2352];
            bytes[1..11].fill(0xff);
            bytes[15] = 2;
            bytes[24..24 + sector.len()].copy_from_slice(sector);
            raw.extend(bytes);
        }
        raw
    }

    #[test]
    fn playstation_serials_come_from_the_boot_file_of_plain_and_raw_images() {
        let fixture = Fixture::new();
        let ps2 = bootable_iso(b"SYSTEM.CNF;1", b"BOOT2 = cdrom0:\\SLUS_203.12;1\r\nVER = 1.00\r\n");
        assert_eq!(game_code(&fixture.put("fake-image", &ps2), "iso", "ps2").as_deref(), Some("SLUS-20312"));
        let ps1 = bootable_iso(b"SYSTEM.CNF;1", b"BOOT = cdrom:\\SCES_003.44;1\r\n");
        assert_eq!(game_code(&fixture.put("fake-image", &raw_cd(&ps1)), "bin", "ps1").as_deref(), Some("SCES-00344"));
        let psp = bootable_iso(b"UMD_DATA.BIN;1", b"ULUS-10041|0123456789ABCDEF|0001|G|");
        assert_eq!(game_code(&fixture.put("fake-image", &psp), "iso", "psp").as_deref(), Some("ULUS-10041"));
        // A disc that boots PSX.EXE has no serial in it: the name in brackets is the fallback.
        let nameless = bootable_iso(b"SYSTEM.CNF;1", b"BOOT = cdrom:\\PSX.EXE;1\r\n");
        assert_eq!(game_code(&fixture.put("fake-image", &nameless), "bin", "ps1"), None);
        assert_eq!(serial_from_cnf(b"BOOT=cdrom:\\EXE\\SLPS_012.34;1"), Some("SLPS-01234".to_owned()));
        assert_eq!(playstation_serial("ULES 00151"), Some("ULES-00151".to_owned()));
        assert_eq!(playstation_serial("SB4E01"), None);
    }

    #[test]
    fn nintendo_codes_come_from_each_format_s_own_header() {
        let fixture = Fixture::new();
        let mut disc = vec![0u8; 0x100];
        disc[..6].copy_from_slice(b"GALE01");
        disc[0x1c..0x20].copy_from_slice(&[0xc2, 0x33, 0x9f, 0x3d]);
        assert_eq!(game_code(&fixture.put("fake-image", &disc), "iso", "gc").as_deref(), Some("GALE01"));
        let mut wbfs = vec![0u8; 0x400];
        wbfs[..4].copy_from_slice(b"WBFS");
        wbfs[8] = 9;
        wbfs[0x200..0x206].copy_from_slice(b"SB4E01");
        wbfs[0x218..0x21c].copy_from_slice(&[0x5d, 0x1c, 0x9e, 0xa3]);
        assert_eq!(game_code(&fixture.put("fake-image", &wbfs), "wbfs", "wii").as_deref(), Some("SB4E01"));
        let mut rvz = vec![0u8; 0x100];
        rvz[..4].copy_from_slice(b"RVZ\x01");
        rvz[0x58..0x5e].copy_from_slice(b"GZLE01");
        rvz[0x58 + 0x1c..0x58 + 0x20].copy_from_slice(&[0xc2, 0x33, 0x9f, 0x3d]);
        assert_eq!(game_code(&fixture.put("fake-image", &rvz), "rvz", "gc").as_deref(), Some("GZLE01"));
        // Without the disc's magic number six capital letters are not a code.
        assert_eq!(game_code(&fixture.put("fake-image", &[b'A'; 0x100]), "iso", "gc"), None);

        let mut z64 = vec![0u8; 0x40];
        z64[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        z64[0x3b..0x3f].copy_from_slice(b"NSME");
        let v64: Vec<u8> = z64.chunks(2).flat_map(|pair| [pair[1], pair[0]]).collect();
        let n64: Vec<u8> = z64.chunks(4).flat_map(|word| [word[3], word[2], word[1], word[0]]).collect();
        for image in [&z64, &v64, &n64] {
            assert_eq!(game_code(&fixture.put("fake-image", image), "z64", "n64").as_deref(), Some("NSME"));
        }
        let mut ds = vec![0u8; 0x200];
        ds[0x0c..0x10].copy_from_slice(b"AMCE");
        assert_eq!(game_code(&fixture.put("fake-image", &ds), "nds", "nds").as_deref(), Some("AMCE"));
        let mut gba = vec![0u8; 0xc0];
        gba[0xac..0xb0].copy_from_slice(b"BPEE");
        assert_eq!(game_code(&fixture.put("fake-image", &gba), "gba", "gba").as_deref(), Some("BPEE"));
        let mut ctr = vec![0u8; 0x200];
        ctr[0x100..0x104].copy_from_slice(b"NCSD");
        ctr[0x108..0x110].copy_from_slice(&0x0004_0000_0005_5d00u64.to_le_bytes());
        assert_eq!(game_code(&fixture.put("fake-image", &ctr), "3ds", "3ds").as_deref(), Some("0004000000055D00"));
    }

    #[test]
    fn a_code_in_the_file_name_is_the_fallback() {
        assert_eq!(named_code("Super Mario Odyssey [0100000000010000][v0]", "switch").as_deref(), Some("0100000000010000"));
        assert_eq!(named_code("Zelda TOTK [0100f2c0115b6800][v65536]", "switch").as_deref(), Some("0100F2C0115B6000"));
        assert_eq!(named_code("Super Mario Galaxy 2 [SB4E01]", "wii").as_deref(), Some("SB4E01"));
        assert_eq!(named_code("Crash Bandicoot [SCUS-94900]", "ps1").as_deref(), Some("SCUS-94900"));
        assert_eq!(named_code("Game [!] [T+Ita]", "wii"), None);
        assert_eq!(named_code("Game [SB4E01]", "snes"), None);
        assert_eq!(named_code("No brackets", "switch"), None);
    }

    #[test]
    fn ps3_iso_requires_the_system_header_and_the_volume_descriptor() {
        let fixture = Fixture::new();
        const PVD: usize = 16 * ISO_SECTOR;
        let mut rom = vec![0; 24 * ISO_SECTOR];
        rom[ISO_SECTOR..ISO_SECTOR + 12].copy_from_slice(b"PlayStation3");
        assert_eq!(fixture.detect("iso", &rom), None);
        rom[PVD..PVD + 7].copy_from_slice(b"\x01CD001\x01");
        assert_eq!(fixture.detect("iso", &rom), Some("ps3"));
        assert_eq!(fixture.detect("iso", &rom[..PVD + 6]), None);
        rom[ISO_SECTOR] = b'X';
        assert_eq!(fixture.detect("iso", &rom), None);
    }

    #[test]
    fn ps3_sfo_is_read_only_from_a_bounded_game_directory() {
        let fixture = Fixture::new();
        let mut rom = bootable_iso(b"PS3_GAME", b"");
        rom[ISO_SECTOR..ISO_SECTOR + 12].copy_from_slice(b"PlayStation3");
        let directory = iso_record(b"PS3_GAME", 22, ISO_SECTOR as u32, 2);
        rom[21 * ISO_SECTOR..21 * ISO_SECTOR + directory.len()].copy_from_slice(&directory);
        let sfo = b"\0PSFfixture";
        let file = iso_record(b"PARAM.SFO;1", 23, sfo.len() as u32, 0);
        rom[22 * ISO_SECTOR..22 * ISO_SECTOR + file.len()].copy_from_slice(&file);
        rom[23 * ISO_SECTOR..23 * ISO_SECTOR + sfo.len()].copy_from_slice(sfo);
        assert_eq!(ps3_iso_sfo(&fixture.put("fake-image", &rom)).as_deref(), Some(sfo.as_slice()));

        rom[22 * ISO_SECTOR + 25] = 0x80;
        assert!(ps3_iso_sfo(&fixture.put("fake-image", &rom)).is_none());
        rom[22 * ISO_SECTOR + 25] = 0;
        rom[22 * ISO_SECTOR + 2..22 * ISO_SECTOR + 10].copy_from_slice(&iso_number(24));
        assert!(ps3_iso_sfo(&fixture.put("fake-image", &rom)).is_none());
    }

    #[test]
    fn ps3_trophy_identity_is_read_from_the_disc_directory() {
        let fixture = Fixture::new();
        let mut rom = bootable_iso(b"PS3_GAME", b"");
        rom.resize(27 * ISO_SECTOR, 0);
        rom[16 * ISO_SECTOR + 80..16 * ISO_SECTOR + 88].copy_from_slice(&iso_number(27));
        rom[ISO_SECTOR..ISO_SECTOR + 12].copy_from_slice(b"PlayStation3");
        for (sector, name, child, flags) in [
            (21, b"PS3_GAME".as_slice(), 22, 2),
            (22, b"TROPDIR".as_slice(), 23, 2),
            (23, b"NPWR01117_00".as_slice(), 24, 2),
            (24, b"TROPHY.TRP;1".as_slice(), 25, 0),
        ] {
            let record = iso_record(name, child, ISO_SECTOR as u32, flags);
            rom[sector * ISO_SECTOR..sector * ISO_SECTOR + record.len()].copy_from_slice(&record);
        }
        let valid = |id: &str| id.starts_with("NPWR");
        assert_eq!(ps3_iso_trophy_ids(&fixture.put("ps3.iso", &rom), valid), Some(vec!["NPWR01117_00".into()]));
        rom[24 * ISO_SECTOR + 25] = 2;
        assert_eq!(ps3_iso_trophy_ids(&fixture.put("ps3.iso", &rom), valid), Some(Vec::new()));
    }

    #[test]
    fn iso_extent_bounds_and_descriptor_sizes_are_enforced() {
        let fixture = Fixture::new();
        const PVD: usize = 16 * ISO_SECTOR;
        let iso = bootable_iso(b"SYSTEM.CNF;1", b"BOOT2=cdrom0:\\SLUS_000.00;1\n");
        let mut image = iso.clone();
        image[PVD + 80..PVD + 88].copy_from_slice(&iso_number(512));
        assert_eq!(fixture.detect("iso", &image), None);
        image = iso.clone();
        image[PVD + 80] ^= 1;
        assert_eq!(fixture.detect("iso", &image), None);
        image = iso.clone();
        image[PVD + 156 + 10..PVD + 156 + 18].copy_from_slice(&iso_number(MAX_ISO_ROOT + 1));
        assert_eq!(fixture.detect("iso", &image), None);
        image = iso.clone();
        image[21 * ISO_SECTOR + 2..21 * ISO_SECTOR + 10].copy_from_slice(&iso_number(100_000));
        assert_eq!(fixture.detect("iso", &image), None);
        image = iso.clone();
        image[21 * ISO_SECTOR + 10..21 * ISO_SECTOR + 18]
            .copy_from_slice(&iso_number(MAX_SYSTEM_CNF + 1));
        assert_eq!(fixture.detect("iso", &image), None);
        assert_eq!(fixture.detect("iso", &iso[..iso.len() - 1]), None);
    }

    #[test]
    fn vita_requires_layout_and_valid_title_id_in_the_same_directory() {
        let fixture = Fixture::new();
        let mut sfo = vec![0; 56];
        sfo[..4].copy_from_slice(b"\0PSF");
        sfo[4..8].copy_from_slice(&0x101u32.to_le_bytes());
        sfo[8] = 36;
        sfo[12] = 46;
        sfo[16] = 1;
        sfo[22..24].copy_from_slice(&0x0204u16.to_le_bytes());
        sfo[24] = 10;
        sfo[28] = 10;
        sfo[36..45].copy_from_slice(b"TITLE_ID\0");
        sfo[46..56].copy_from_slice(b"TEST00000\0");

        fs::create_dir(fixture.0.join("sce_sys")).unwrap();
        fixture.put("sce_sys/param.sfo", &sfo);
        assert_eq!(detect_platform(&fixture.0, ""), None);
        fixture.put("eboot.bin", b"synthetic executable");
        assert_eq!(detect_platform(&fixture.0, ""), Some("vita"));
        sfo[54] = b'*';
        fixture.put("sce_sys/param.sfo", &sfo);
        assert_eq!(detect_platform(&fixture.0, ""), None);
        assert_eq!(fixture.detect("vpk", b"PK\x03\x04"), None);
        assert_eq!(fixture.detect("zip", b"PK\x03\x04"), None);
        assert_eq!(detect_platform(Path::new("not-a-rom-file"), "gba"), None);
    }
}
