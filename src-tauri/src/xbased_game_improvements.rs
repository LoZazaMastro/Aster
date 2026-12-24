//! The patches xbased ships for each original Xbox game (its `mods` folder: .ips and .jmp patches,
//! mod folders and the widescreen database) as rows of the game's Improvements, and the ones Aster
//! turns on by itself for the screen the game is played on.
//!
//! xbased turns a patch on for a game when that game's settings (settings/<title id>.<version>.ini)
//! hold `mod=<its name>`, and checks that the patch fits the game's executable before using it: a
//! patch made for another release stays off. Aster writes only those `mod=` lines. A game whose
//! patches the player changed in Improvements keeps that choice; Aster no longer picks for it.

use super::{Compatibility, Improvement, READ, UNAVAILABLE, WRITE};
use crate::emulators::emulation_textures::{emulated_title, game_profile, saved_profiles};
use crate::store::AppState;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

const WIDESCREEN_DATABASE: &str = "widescreen-db";
const SECTOR: u64 = 2048;

pub(super) struct Target {
    pub(super) binary: PathBuf,
    root: PathBuf,
    rom: PathBuf,
}

/// A game of the library that starts in the xbased Aster installed.
pub(super) fn target(app: &AppHandle, id: &str) -> Option<Target> {
    let state = app.state::<AppState>();
    let user = state.user.lock().ok()?;
    let game = emulated_title(&user, id)?;
    let profiles = saved_profiles(&user.settings);
    let profile = game_profile(game, &profiles)?;
    if profile.preset != "xbased" { return None; }
    let binary = PathBuf::from(crate::library::real_path(&profile.executable));
    let root = crate::emulators::xbased_setup::managed(&binary)?;
    if crate::emulators::xbased_setup::own_configuration(profile.arguments.iter().map(String::as_str)) { return None; }
    Some(Target { binary, root, rom: PathBuf::from(game.rom_path.as_ref()?) })
}

// ---------------------------------------------------------------- the game's identity

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Title {
    pub(crate) id: u32,
    pub(crate) version: u32,
    /// The certificate's regions: 1 North America, 2 Japan, 4 the rest of the world.
    regions: u32,
}

impl Title {
    /// The name xbased gives the game's settings and mods: "4D530004.1".
    pub(crate) fn key(&self) -> String { format!("{:08X}.{}", self.id, self.version) }
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

/// The title id, version and regions in an XBE's certificate, as xbased reads them (its first 4 KiB).
fn xbe_title(header: &[u8]) -> Option<Title> {
    if !header.starts_with(b"XBEH") { return None; }
    let certificate = le32(header, 0x118)?.checked_sub(le32(header, 0x104)?)? as usize;
    if certificate + 0xB0 > header.len().min(0x1000) { return None; }
    let id = le32(header, certificate + 8)?;
    (id != 0).then_some(Title { id, version: le32(header, certificate + 0xAC)?, regions: le32(header, certificate + 0xA0)? })
}

/// A disc image as the bytes the console would read: a plain ISO / XISO, a CHD or a CCI.
enum Disc {
    Plain(File, u64),
    Chd(crate::rom_signatures::XboxChd),
    Cci(Cci),
}

impl Disc {
    fn open(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "iso" | "xiso" => {
                let file = File::open(path).ok()?;
                let end = file.metadata().ok()?.len();
                Some(Self::Plain(file, end))
            }
            "chd" => crate::rom_signatures::XboxChd::open(path).map(Self::Chd),
            "cci" => Cci::open(path).map(Self::Cci),
            _ => None,
        }
    }

    fn read_at(&mut self, offset: u64, size: usize) -> Option<Vec<u8>> {
        let end = match self { Self::Plain(_, end) => *end, Self::Chd(chd) => chd.len(), Self::Cci(cci) => cci.len() };
        if offset.checked_add(size as u64)? > end { return None; }
        let mut bytes = vec![0; size];
        match self {
            Self::Plain(file, _) => {
                file.seek(SeekFrom::Start(offset)).ok()?;
                file.read_exact(&mut bytes).ok()?;
            }
            Self::Chd(chd) => chd.read(offset, &mut bytes)?,
            Self::Cci(cci) => cci.read(offset, &mut bytes)?,
        }
        Some(bytes)
    }
}

/// A CCI image (Team Resurgent's compressed XISO, which xbased reads too): a 32-byte header ("CCIM",
/// size at 8, index at 16, sector size 2048 at 24, version 1 at 28, index shift at 29), then sectors
/// stored raw or as LZ4 blocks, found through an index of u32 entries (offset >> shift; the top bit
/// marks LZ4, whose first byte counts the padding after the block). A big one is split into
/// name.1.cci, name.2.cci, …, each a CCI of its own.
struct Cci {
    parts: Vec<CciPart>,
    cached: Option<(u64, Vec<u8>)>,
}

struct CciPart {
    file: File,
    first: u64,
    sectors: u64,
    index: Vec<u32>,
    shift: u32,
}

impl Cci {
    const SECTOR: usize = 2048;
    const MAX_PARTS: u32 = 16;

    fn open(path: &Path) -> Option<Self> {
        let mut paths = vec![path.to_owned()];
        // name.1.cci: its siblings name.2.cci and on, until one is missing.
        let name = path.file_name()?.to_str()?;
        if let Some(stem) = name.len().checked_sub(6).and_then(|end| name.get(..end)).filter(|_| name.to_ascii_lowercase().ends_with(".1.cci")) {
            for part in 2..=Self::MAX_PARTS {
                let next = path.with_file_name(format!("{stem}.{part}.cci"));
                if !next.is_file() { break; }
                paths.push(next);
            }
        }
        let mut parts = Vec::new();
        let mut first = 0;
        for path in paths {
            // As xbased: a later part that can't be read ends the image there.
            let Some(part) = CciPart::open(&path, first) else { break };
            first += part.sectors;
            parts.push(part);
        }
        if parts.is_empty() { return None; }
        Some(Self { parts, cached: None })
    }

    fn len(&self) -> u64 { self.parts.iter().map(|part| part.sectors).sum::<u64>() * Self::SECTOR as u64 }

    fn read(&mut self, mut offset: u64, mut bytes: &mut [u8]) -> Option<()> {
        while !bytes.is_empty() {
            let sector = offset / Self::SECTOR as u64;
            let within = (offset % Self::SECTOR as u64) as usize;
            if self.cached.as_ref().map(|(at, _)| *at) != Some(sector) {
                let part = self.parts.iter_mut().find(|part| (part.first..part.first + part.sectors).contains(&sector))?;
                let data = part.sector(sector - part.first)?;
                self.cached = Some((sector, data));
            }
            let data = &self.cached.as_ref()?.1;
            let take = bytes.len().min(Self::SECTOR - within);
            let (now, rest) = std::mem::take(&mut bytes).split_at_mut(take);
            now.copy_from_slice(&data[within..within + take]);
            offset += take as u64;
            bytes = rest;
        }
        Some(())
    }
}

impl CciPart {
    fn open(path: &Path, first: u64) -> Option<Self> {
        let mut file = File::open(path).ok()?;
        let length = file.metadata().ok()?.len();
        let mut header = [0u8; 32];
        file.read_exact(&mut header).ok()?;
        if &header[..4] != b"CCIM" || header[28] != 1 || header[29] > 8 || le32(&header, 24)? as usize != Cci::SECTOR { return None; }
        let size = u64::from_le_bytes(header[8..16].try_into().ok()?);
        let index_at = u64::from_le_bytes(header[16..24].try_into().ok()?);
        let sectors = size / Cci::SECTOR as u64;
        // Eight Xbox DVD layers' worth at most, and an index that fits in the file.
        if size % Cci::SECTOR as u64 != 0 || sectors == 0 || sectors > 8 * 1024 * 1024
            || index_at.checked_add((sectors + 1) * 4)? > length { return None; }
        let mut raw = vec![0u8; ((sectors + 1) * 4) as usize];
        file.seek(SeekFrom::Start(index_at)).ok()?;
        file.read_exact(&mut raw).ok()?;
        let index: Vec<u32> = raw.chunks_exact(4).map(|entry| u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]])).collect();
        let shift = u32::from(header[29]);
        if (u64::from(*index.last()? & 0x7FFF_FFFF) << shift) != index_at { return None; }
        Some(Self { file, first, sectors, index, shift })
    }

    fn sector(&mut self, sector: u64) -> Option<Vec<u8>> {
        let entry = *self.index.get(sector as usize)?;
        let start = u64::from(entry & 0x7FFF_FFFF) << self.shift;
        let end = u64::from(*self.index.get(sector as usize + 1)? & 0x7FFF_FFFF) << self.shift;
        let span = usize::try_from(end.checked_sub(start)?).ok()?;
        if span == 0 || span > Cci::SECTOR + 4 { return None; }
        let mut stored = vec![0; span];
        self.file.seek(SeekFrom::Start(start)).ok()?;
        self.file.read_exact(&mut stored).ok()?;
        if entry & 0x8000_0000 == 0 {
            return (span == Cci::SECTOR).then_some(stored);
        }
        let padding = usize::from(stored[0]);
        let block = stored.get(1..span.checked_sub(padding)?)?;
        let sector = lz4_block(block, Cci::SECTOR)?;
        (sector.len() == Cci::SECTOR).then_some(sector)
    }
}

/// One LZ4 block (no frame), bounds-checked: tokens of literals and back-references.
fn lz4_block(input: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(limit);
    let mut at = 0;
    let length = |input: &[u8], at: &mut usize, mut value: usize| -> Option<usize> {
        if value == 15 {
            loop {
                let byte = *input.get(*at)?;
                *at += 1;
                value = value.checked_add(usize::from(byte))?;
                if byte != 255 { break; }
            }
        }
        Some(value)
    };
    while at < input.len() {
        let token = input[at];
        at += 1;
        let literals = length(input, &mut at, usize::from(token >> 4))?;
        let copied = input.get(at..at.checked_add(literals)?)?;
        if output.len() + literals > limit { return None; }
        output.extend_from_slice(copied);
        at += literals;
        if at == input.len() { break; }
        let distance = usize::from(le16(input, at)?);
        at += 2;
        if distance == 0 || distance > output.len() { return None; }
        let matched = length(input, &mut at, usize::from(token & 15))?.checked_add(4)?;
        if output.len() + matched > limit { return None; }
        let from = output.len() - distance;
        for index in 0..matched { output.push(output[from + index]); }
    }
    Some(output)
}

/// default.xbe in a directory of an Xbox disc (XDVDFS): a binary tree of entries, each at a 4-byte
/// offset: left and right (u16, in 4-byte units), sector and size (u32), attributes and name length (u8).
fn find_default_xbe(directory: &[u8]) -> Option<(u32, u32)> {
    let mut pending = vec![0u16];
    let mut seen = std::collections::HashSet::new();
    while let Some(index) = pending.pop() {
        if seen.len() > 4096 || !seen.insert(index) { return None; }
        let at = usize::from(index) * 4;
        let entry = directory.get(at..at + 14)?;
        for side in [0, 2] {
            let child = le16(entry, side)?;
            if child != 0 && child != 0xFFFF { pending.push(child); }
        }
        let name = directory.get(at + 14..at + 14 + usize::from(entry[13]))?;
        if entry[12] & 0x10 == 0 && name.eq_ignore_ascii_case(b"default.xbe") {
            return Some((le32(entry, 4)?, le32(entry, 8)?));
        }
    }
    None
}

/// A disc image (ISO, XISO, CHD or CCI): the game partition sits at the start (XISO) or after the
/// video partition (a full Redump image at 0x18300000; other dumps at 0x2080000 or 0xFD90000).
fn disc_title(path: &Path) -> Option<Title> {
    let mut disc = Disc::open(path)?;
    for base in [0u64, 0x1830_0000, 0x0208_0000, 0x0FD9_0000] {
        let Some(volume) = disc.read_at(base + 32 * SECTOR, 28) else { continue };
        if !volume.starts_with(b"MICROSOFT*XBOX*MEDIA") { continue; }
        let directory = base + u64::from(le32(&volume, 20)?) * SECTOR;
        let size = le32(&volume, 24)? as usize;
        if !(14..=4 * 1024 * 1024).contains(&size) { return None; }
        let (sector, length) = find_default_xbe(&disc.read_at(directory, size)?)?;
        let header = disc.read_at(base + u64::from(sector) * SECTOR, (length as usize).min(0x1000))?;
        return xbe_title(&header);
    }
    None
}

/// The game a ROM of the library is: a disc image, a game folder with default.xbe, or default.xbe
/// itself.
pub(crate) fn title(rom: &Path) -> Option<Title> {
    let xbe = if rom.is_dir() { Some(rom.join("default.xbe")) }
        else if rom.file_name().is_some_and(|name| name.eq_ignore_ascii_case("default.xbe")) { Some(rom.to_owned()) }
        else { None };
    if let Some(xbe) = xbe {
        let mut header = Vec::with_capacity(0x1000);
        File::open(xbe).ok()?.take(0x1000).read_to_end(&mut header).ok()?;
        return xbe_title(&header);
    }
    let extension = rom.extension()?.to_str()?.to_ascii_lowercase();
    matches!(extension.as_str(), "iso" | "xiso" | "chd" | "cci").then(|| disc_title(rom)).flatten()
}

// ---------------------------------------------------------------- the patches xbased ships

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    /// A patch of default.xbe ("60 FPS", "Widescreen 16-9", "480p").
    Ips,
    /// A Jay's Magic Patcher file: "Game {Widescreen} (NTSC) [author]".
    Jmp,
    /// A folder with a mod.txt; `refresh` is the rate it is made for (a 120 Hz mod: 120).
    Folder { refresh: u32 },
    /// The widescreen database's patterns for this title.
    Database,
}

#[derive(Clone, Debug)]
struct Mod {
    id: String,
    name: String,
    kind: Kind,
}

/// The game's mods, the way xbased lists them: its release's folder, then its title's folder; the
/// first of two with the same name wins. The widescreen database comes last.
fn mods(root: &Path, title: &Title) -> Vec<Mod> {
    let key = title.key();
    let mut found: Vec<Mod> = Vec::new();
    for folder in [root.join("mods").join(&key), root.join("mods").join(format!("{:08X}", title.id))] {
        let Ok(entries) = fs::read_dir(&folder) else { continue };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name().to_string_lossy().to_ascii_lowercase());
        for entry in entries {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let lower = file_name.to_ascii_lowercase();
            let item = if path.is_dir() && !file_name.starts_with('.') {
                let Ok(text) = fs::read_to_string(path.join("mod.txt")) else { continue };
                let header = |wanted: &str| text.lines().map(str::trim).take_while(|line| !line.starts_with('['))
                    .find_map(|line| line.split_once(':').filter(|(name, _)| name.trim().eq_ignore_ascii_case(wanted)).map(|(_, value)| value.trim().to_owned()));
                let name = header("name").filter(|name| !name.is_empty()).unwrap_or_else(|| file_name.clone());
                let refresh = header("refresh").and_then(|value| value.parse().ok()).unwrap_or(0);
                Mod { id: file_name.clone(), name, kind: Kind::Folder { refresh } }
            } else if path.is_file() && lower.ends_with(".ips") {
                let id = file_name[..file_name.len() - 4].to_owned();
                Mod { name: id.clone(), id, kind: Kind::Ips }
            } else if path.is_file() && lower.ends_with(".jmp") {
                let id = file_name[..file_name.len() - 4].to_owned();
                Mod { name: id.clone(), id, kind: Kind::Jmp }
            } else { continue };
            if !found.iter().any(|known| known.id.eq_ignore_ascii_case(&item.id)) { found.push(item); }
        }
    }
    found.sort_by_key(|item| item.id.to_ascii_lowercase());
    if widescreen_database_has(root, title.id) {
        found.push(Mod { id: WIDESCREEN_DATABASE.into(), name: "Widescreen Patch".into(), kind: Kind::Database });
    }
    found
}

/// Whether mods/widescreen.dat has patterns for the title (a ":<title id>" line followed by pairs).
fn widescreen_database_has(root: &Path, title: u32) -> bool {
    let Ok(text) = fs::read_to_string(root.join("mods").join("widescreen.dat")) else { return false };
    let wanted = format!(":{title:08x}");
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('\''));
    while let Some(line) = lines.next() {
        if line.eq_ignore_ascii_case(&wanted) {
            return lines.next().is_some_and(|next| !next.starts_with(':'));
        }
    }
    false
}

// ---------------------------------------------------------------- the game's settings file

fn settings_path(root: &Path, title: &Title) -> PathBuf { root.join("settings").join(format!("{}.ini", title.key())) }

/// Aster's note beside the game's settings: "chosen" once the player changed a patch in Improvements,
/// otherwise the screen Aster last picked the patches for.
fn note_path(root: &Path, title: &Title) -> PathBuf { root.join("settings").join(format!("{}.aster", title.key())) }

fn enabled_mods(text: &str) -> Vec<String> {
    text.lines().filter_map(|line| line.trim().split_once('='))
        .filter(|(key, _)| key.trim().eq_ignore_ascii_case("mod"))
        .map(|(_, value)| value.trim().to_owned()).collect()
}

fn is_on(enabled: &[String], id: &str) -> bool {
    enabled.iter().any(|value| value == "*" || value.eq_ignore_ascii_case(id))
}

/// The game's settings with exactly `wanted` on among `known`; every other line stays as it is.
fn with_mods(text: &str, known: &[Mod], wanted: &[&str]) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let ours = line.trim().split_once('=').is_some_and(|(key, value)| key.trim().eq_ignore_ascii_case("mod")
            && known.iter().any(|item| item.id.eq_ignore_ascii_case(value.trim())));
        if !ours { out.push_str(line); out.push('\n'); }
    }
    for id in wanted { out.push_str(&format!("mod={id}\n")); }
    out
}

fn write_settings(path: &Path, text: &str) -> Result<(), String> {
    if let Some(folder) = path.parent() { fs::create_dir_all(folder).map_err(|_| WRITE.to_owned())?; }
    let temporary = path.with_extension("ini.aster-new");
    fs::write(&temporary, text).and_then(|()| fs::rename(&temporary, path)).map_err(|_| WRITE.to_owned())
}

impl Target {
    pub(super) fn rows(&self) -> Result<Vec<Improvement>, String> {
        let Some(title) = title(&self.rom) else { return Ok(Vec::new()) };
        let text = fs::read_to_string(settings_path(&self.root, &title)).unwrap_or_default();
        let enabled = enabled_mods(&text);
        Ok(mods(&self.root, &title).into_iter().map(|item| Improvement {
            enabled: is_on(&enabled, &item.id),
            id: format!("xbased:{}", item.id), name: item.name,
            // RetroAchievements has no original Xbox games.
            retro_achievements: Compatibility::Unknown,
        }).collect())
    }

    pub(super) fn toggle(&self, key: &str, enabled: bool) -> Result<(), String> {
        let title = title(&self.rom).ok_or(READ)?;
        let id = key.strip_prefix("xbased:").ok_or(UNAVAILABLE)?;
        let known = mods(&self.root, &title);
        let item = known.iter().find(|item| item.id == id).ok_or(UNAVAILABLE)?;
        let path = settings_path(&self.root, &title);
        let text = fs::read_to_string(&path).unwrap_or_default();
        let current = enabled_mods(&text);
        let mut wanted: Vec<&str> = known.iter().filter(|other| other.id != item.id && is_on(&current, &other.id))
            .map(|other| other.id.as_str()).collect();
        if enabled { wanted.push(&item.id); }
        write_settings(&path, &with_mods(&text, &known, &wanted))?;
        fs::write(note_path(&self.root, &title), "chosen\n").map_err(|_| WRITE.to_owned())
    }
}

// ---------------------------------------------------------------- chosen for the screen

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Screen { width: u32, height: u32, refresh: u32, widescreen: bool }

impl Screen {
    fn signature(&self) -> String { format!("{}x{}@{} wide={}", self.width, self.height, self.refresh, u8::from(self.widescreen)) }
}

/// A .jmp patch's category ("{Widescreen}", "{720p}", "{480i Fix}", "{Misc}") and whether its region
/// tag fits the game's certificate.
fn jmp_category(id: &str) -> Option<String> {
    let start = id.find('{')?;
    let end = id[start..].find('}')? + start;
    Some(id[start + 1..end].trim().to_ascii_lowercase())
}

fn jmp_region_fits(id: &str, title: &Title) -> bool {
    let lower = id.to_ascii_lowercase();
    let tag = |name: &str| lower.contains(&format!("({name})"));
    if tag("ntsc") || tag("usa") { return title.regions & 1 != 0; }
    if tag("pal") || tag("eur") || tag("europe") { return title.regions & 4 != 0; }
    if tag("jpn") || tag("japan") || tag("ntsc-j") { return title.regions & 2 != 0; }
    true
}

/// Andrea, 21 Dec: the patches go on by themselves, by the screen. A widescreen patch when the game is
/// played wide on a wide screen; the HD output patches (480p, the 480i fix, 720p on a screen of 720 lines
/// or more); the 60 frames patch on a 60 Hz screen, the 120 one on a screen that refreshes that fast.
/// "Misc" patches change the game itself and stay off. xbased leaves off any of these that does not fit
/// the game's executable.
fn pick(known: &[Mod], title: &Title, screen: Screen) -> Vec<String> {
    let mut wanted = Vec::new();
    let jmp = |category: &str| known.iter().filter(|item| item.kind == Kind::Jmp
        && jmp_category(&item.id).as_deref() == Some(category)).collect::<Vec<_>>();
    let first_jmp = |category: &str| {
        let candidates = jmp(category);
        candidates.iter().find(|item| jmp_region_fits(&item.id, title)).or(candidates.first()).map(|item| item.id.clone())
    };
    let ips = |name: &str| known.iter().find(|item| item.kind == Kind::Ips && item.id.eq_ignore_ascii_case(name)).map(|item| item.id.clone());
    if screen.widescreen && screen.width * 10 >= screen.height * 15 {
        let widescreen = ips("Widescreen 16-9")
            .or_else(|| known.iter().find(|item| item.kind == Kind::Database).map(|item| item.id.clone()))
            .or_else(|| first_jmp("widescreen"));
        wanted.extend(widescreen);
    }
    wanted.extend(ips("480p"));
    wanted.extend(first_jmp("480i fix"));
    if screen.height >= 720 { wanted.extend(first_jmp("720p")); }
    let folder = |rate: u32| known.iter().find(|item| item.kind == Kind::Folder { refresh: rate }).map(|item| item.id.clone());
    let frames = if screen.refresh >= 119 { folder(120).or_else(|| ips("60 FPS")).or_else(|| folder(60)) }
        else if screen.refresh >= 59 { ips("60 FPS").or_else(|| folder(60)) }
        else { None };
    wanted.extend(frames);
    wanted
}

fn screen(app: &AppHandle, widescreen: bool) -> Option<Screen> {
    let (width, height) = crate::display_modes::launch_resolution(app)?;
    let refresh = crate::display_modes::launch_refresh(app).unwrap_or(60);
    Some(Screen { width, height, refresh, widescreen })
}

fn wide_preference(app: &AppHandle, game_id: &str) -> bool {
    let state = app.state::<AppState>();
    let user = state.user.lock().unwrap();
    let Some(game) = emulated_title(&user, game_id) else { return false };
    let profiles = saved_profiles(&user.settings);
    let Some(profile) = game_profile(game, &profiles) else { return false };
    crate::emulators::game_graphics_override(&user, game_id)
        .or_else(|| crate::emulators::graphics_preference(&user.settings, &profile.id))
        .is_some_and(|preference| preference.widescreen)
}

/// Picks the game's patches for the screen it is played on, unless the player chose them. `Ok(None)`
/// when nothing changed. Blocking: called while a launch is prepared and from background workers.
pub(crate) fn apply_for_screen(app: &AppHandle, root: &Path, game_id: &str, rom: &Path) -> Result<Option<String>, String> {
    let Some(title) = title(rom) else { return Ok(None) };
    let note = note_path(root, &title);
    let previous = fs::read_to_string(&note).unwrap_or_default();
    if previous.trim() == "chosen" { return Ok(None); }
    let known = mods(root, &title);
    if known.is_empty() { return Ok(None); }
    let Some(screen) = screen(app, wide_preference(app, game_id)) else { return Ok(None) };
    if previous.trim() == screen.signature() { return Ok(None); }
    let wanted = pick(&known, &title, screen);
    let path = settings_path(root, &title);
    let text = fs::read_to_string(&path).unwrap_or_default();
    let next = with_mods(&text, &known, &wanted.iter().map(String::as_str).collect::<Vec<_>>());
    if next != text { write_settings(&path, &next)?; }
    fs::write(&note, format!("{}\n", screen.signature())).map_err(|_| WRITE.to_owned())?;
    Ok(Some(format!("{} for {}: {}", title.key(), screen.signature(),
        if wanted.is_empty() { "none".to_owned() } else { wanted.join(", ") })))
}

/// Every Xbox game of the library, in the background: at each start (the games a 1.0.0 library already
/// had get theirs at the first start of this version), after the move from xemu and after an import.
pub(crate) fn apply_all_in_background(app: AppHandle) {
    tauri::async_runtime::spawn_blocking(move || {
        let games: Vec<(String, PathBuf, PathBuf)> = {
            let state = app.state::<AppState>();
            let user = state.user.lock().unwrap();
            let profiles = saved_profiles(&user.settings);
            user.custom.iter().filter_map(|game| {
                let profile = game_profile(game, &profiles).filter(|profile| profile.preset == "xbased")?;
                let binary = PathBuf::from(crate::library::real_path(&profile.executable));
                let root = crate::emulators::xbased_setup::managed(&binary)?;
                Some((format!("custom:{}", game.id), root, PathBuf::from(game.rom_path.as_ref()?)))
            }).collect()
        };
        let Some((_, root, _)) = games.first() else { return };
        if crate::emulators::managed_binary_running(&root.join(crate::emulators::xbased_setup::EXECUTABLE)).unwrap_or(true) { return; }
        let _guard = super::EDIT.lock();
        let mut changed = 0;
        for (id, root, rom) in &games {
            match apply_for_screen(&app, root, id, rom) {
                Ok(Some(_)) => changed += 1,
                Ok(None) => {}
                Err(error) => crate::failure::warn(crate::failure::Code::XbasedPatchesFailed, &format!("xbased patches for {id}: {error}")),
            }
        }
        if changed > 0 { crate::log::info(&format!("xbased patches: chosen for this screen in {changed} of {} games", games.len())); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xbe(title: u32, version: u32, regions: u32) -> Vec<u8> {
        let mut header = vec![0; 0x1000];
        header[..4].copy_from_slice(b"XBEH");
        header[0x104..0x108].copy_from_slice(&0x10000u32.to_le_bytes());
        header[0x118..0x11C].copy_from_slice(&0x10200u32.to_le_bytes());
        header[0x208..0x20C].copy_from_slice(&title.to_le_bytes());
        header[0x2A0..0x2A4].copy_from_slice(&regions.to_le_bytes());
        header[0x2AC..0x2B0].copy_from_slice(&version.to_le_bytes());
        header
    }

    #[test]
    fn titles_come_from_the_certificate_of_default_xbe_on_the_disc() {
        let title = xbe_title(&xbe(0x4D53_0004, 1, 1)).unwrap();
        assert_eq!(title.key(), "4D530004.1");
        assert!(xbe_title(b"MZ").is_none());
        // A one-entry root directory naming default.xbe at sector 40.
        let mut directory = vec![0xFFu8; 64];
        directory[..4].copy_from_slice(&[0, 0, 0, 0]);
        directory[4..8].copy_from_slice(&40u32.to_le_bytes());
        directory[8..12].copy_from_slice(&0x1000u32.to_le_bytes());
        directory[12] = 0x20;
        directory[13] = 11;
        directory[14..25].copy_from_slice(b"DEFAULT.XBE");
        assert_eq!(find_default_xbe(&directory), Some((40, 0x1000)));
    }

    /// An LZ4 block of literals only.
    fn literal_block(data: &[u8]) -> Vec<u8> {
        let mut block = vec![0xF0];
        let mut rest = data.len() - 15;
        while rest >= 255 { block.push(255); rest -= 255; }
        block.push(rest as u8);
        block.extend_from_slice(data);
        block
    }

    #[test]
    fn titles_are_read_from_a_cci_image() {
        // A tiny XISO: the volume at sector 32, the root directory at 33, default.xbe at 40.
        let mut image = vec![0u8; 48 * 2048];
        image[32 * 2048..32 * 2048 + 20].copy_from_slice(b"MICROSOFT*XBOX*MEDIA");
        image[32 * 2048 + 20..32 * 2048 + 24].copy_from_slice(&33u32.to_le_bytes());
        image[32 * 2048 + 24..32 * 2048 + 28].copy_from_slice(&2048u32.to_le_bytes());
        let directory = 33 * 2048;
        image[directory..directory + 4].fill(0);
        image[directory + 4..directory + 8].copy_from_slice(&40u32.to_le_bytes());
        image[directory + 8..directory + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        image[directory + 12] = 0x20;
        image[directory + 13] = 11;
        image[directory + 14..directory + 25].copy_from_slice(b"default.xbe");
        image[directory + 25..directory + 2048].fill(0xFF);
        image[40 * 2048..42 * 2048].copy_from_slice(&xbe(0x4D53_0004, 1, 1));

        // Empty sectors as one literal and a long back-reference, sector 32 as literals, the rest raw.
        let zero = [vec![0x1F, 0x00, 0x01, 0x00], vec![255; 7], vec![238, 0x50, 0, 0, 0, 0, 0]].concat();
        assert_eq!(lz4_block(&zero, 2048), Some(vec![0; 2048]));
        let mut file = vec![0u8; 32];
        let mut index = Vec::new();
        for sector in image.chunks(2048) {
            let at = file.len() as u32;
            let block = if sector.iter().all(|&byte| byte == 0) { Some(zero.clone()) }
                else if sector.starts_with(b"MICROSOFT") { Some(literal_block(sector)) } else { None };
            match block {
                Some(block) => {
                    let padding = (4 - (block.len() + 1) % 4) % 4;
                    file.push(padding as u8);
                    file.extend_from_slice(&block);
                    file.extend(std::iter::repeat(0).take(padding));
                    index.push(at >> 2 | 0x8000_0000);
                }
                None => { file.extend_from_slice(sector); index.push(at >> 2); }
            }
        }
        let index_at = file.len() as u64;
        index.push((index_at >> 2) as u32);
        for entry in &index { file.extend_from_slice(&entry.to_le_bytes()); }
        file[..4].copy_from_slice(b"CCIM");
        file[4..8].copy_from_slice(&32u32.to_le_bytes());
        file[8..16].copy_from_slice(&(image.len() as u64).to_le_bytes());
        file[16..24].copy_from_slice(&index_at.to_le_bytes());
        file[24..28].copy_from_slice(&2048u32.to_le_bytes());
        file[28] = 1;
        file[29] = 2;
        let folder = std::env::temp_dir().join(format!("aster-cci-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("Game.cci");
        fs::write(&path, &file).unwrap();
        let read = title(&path).map(|title| title.key());
        let _ = fs::remove_dir_all(&folder);
        assert_eq!(read.as_deref(), Some("4D530004.1"));
    }

    /// A CCI of `sectors` raw sectors, each filled with its number from `first`.
    fn raw_cci(first: u8, sectors: u8) -> Vec<u8> {
        let mut file = vec![0u8; 32];
        let mut index = Vec::new();
        for sector in 0..sectors {
            index.push(file.len() as u32);
            file.extend(std::iter::repeat(first + sector).take(2048));
        }
        let index_at = file.len() as u64;
        index.push(index_at as u32);
        for entry in index { file.extend_from_slice(&entry.to_le_bytes()); }
        file[..4].copy_from_slice(b"CCIM");
        file[4..8].copy_from_slice(&32u32.to_le_bytes());
        file[8..16].copy_from_slice(&(u64::from(sectors) * 2048).to_le_bytes());
        file[16..24].copy_from_slice(&index_at.to_le_bytes());
        file[24..28].copy_from_slice(&2048u32.to_le_bytes());
        file[28] = 1;
        file
    }

    #[test]
    fn a_split_cci_reads_across_its_parts() {
        let folder = std::env::temp_dir().join(format!("aster-cci-split-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("Game.1.cci"), raw_cci(1, 2)).unwrap();
        fs::write(folder.join("Game.2.cci"), raw_cci(3, 2)).unwrap();
        let mut image = Cci::open(&folder.join("Game.1.cci")).unwrap();
        assert_eq!(image.len(), 4 * 2048);
        let mut bytes = vec![0; 4];
        image.read(2 * 2048 - 2, &mut bytes).unwrap();
        assert_eq!(bytes, [2, 2, 3, 3]);
        assert!(image.read(4 * 2048 - 1, &mut bytes).is_none());
        // A second part that isn't a CCI ends the image at the first.
        fs::write(folder.join("Game.2.cci"), b"not a disc").unwrap();
        assert_eq!(Cci::open(&folder.join("Game.1.cci")).unwrap().len(), 2 * 2048);
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_damaged_image_is_refused_without_a_panic() {
        let folder = std::env::temp_dir().join(format!("aster-cci-bad-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("Game.cci");
        let good = raw_cci(1, 2);
        let mut cases: Vec<Vec<u8>> = vec![Vec::new(), b"CCIM".to_vec(), good[..good.len() - 1].to_vec()];
        for (at, value) in [(28, 2u8), (29, 9), (25, 0), (8, 1), (15, 0xFF), (23, 0xFF)] {
            let mut file = good.clone();
            file[at] = value;
            cases.push(file);
        }
        for (number, file) in cases.iter().enumerate() {
            fs::write(&path, file).unwrap();
            assert!(Cci::open(&path).is_none(), "case {number}");
            assert!(title(&path).is_none(), "case {number}");
        }
        // An index that goes backwards, or a raw sector of the wrong size, opens but can't be read.
        let index_at = 32 + 2 * 2048;
        for entry in [0xFFFF_0000u32, 8, 40] {
            let mut file = good.clone();
            file[index_at + 4..index_at + 8].copy_from_slice(&entry.to_le_bytes());
            fs::write(&path, &file).unwrap();
            assert!(Cci::open(&path).unwrap().read(0, &mut [0; 16]).is_none(), "entry {entry:x}");
        }
        for name in ["Game.chd", "Game.iso"] {
            let other = folder.join(name);
            fs::write(&other, b"MComprHD garbage that is not a disc").unwrap();
            assert!(title(&other).is_none());
        }
        let _ = fs::remove_dir_all(&folder);
        // LZ4: no input, a literal run past the end, a back-reference before the start, more than a sector.
        assert_eq!(lz4_block(&[0xF0, 255], 2048), None);
        assert_eq!(lz4_block(&[0x40, 1], 2048), None);
        assert_eq!(lz4_block(&[0x10, 7, 9, 0], 2048), None);
        assert_eq!(lz4_block(&[0x10, 7, 0, 0], 2048), None);
        assert_eq!(lz4_block(&[0x1F, 0, 1, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0], 2048), None);
        // A directory whose entries point at each other ends.
        let mut directory = vec![0u8; 64];
        for (at, child) in [(0usize, 5u16), (20, 5)] {
            directory[at..at + 2].copy_from_slice(&child.to_le_bytes());
            directory[at + 13] = 1;
        }
        assert_eq!(find_default_xbe(&directory), None);
        assert_eq!(find_default_xbe(&[]), None);
    }

    #[test]
    fn patches_follow_the_screen_and_keep_the_players_lines() {
        let title = Title { id: 0x4541_005B, version: 1, regions: 1 };
        let known = vec![
            Mod { id: "120fps".into(), name: "120 FPS".into(), kind: Kind::Folder { refresh: 120 } },
            Mod { id: "60 FPS".into(), name: "60 FPS".into(), kind: Kind::Ips },
            Mod { id: "Game {Widescreen} (PAL) [A]".into(), name: String::new(), kind: Kind::Jmp },
            Mod { id: "Game {Widescreen} (NTSC) [B]".into(), name: String::new(), kind: Kind::Jmp },
            Mod { id: "Game {720p} (NTSC) [C]".into(), name: String::new(), kind: Kind::Jmp },
            Mod { id: "Game {Misc} (NTSC) [D]".into(), name: String::new(), kind: Kind::Jmp },
        ];
        let tv = Screen { width: 1920, height: 1080, refresh: 60, widescreen: true };
        assert_eq!(pick(&known, &title, tv), ["Game {Widescreen} (NTSC) [B]", "Game {720p} (NTSC) [C]", "60 FPS"]);
        let fast = Screen { refresh: 144, widescreen: false, ..tv };
        assert_eq!(pick(&known, &title, fast), ["Game {720p} (NTSC) [C]", "120fps"]);
        // A 4:3 screen at 50 Hz: no widescreen, no HD output, no frame rate patch.
        let old = Screen { width: 640, height: 480, refresh: 50, widescreen: true };
        assert!(pick(&known, &title, old).is_empty());

        let text = "# the player's\nshowfps=1\nmod=60 FPS\nmod=my own\n";
        let next = with_mods(text, &known, &["120fps"]);
        assert_eq!(next, "# the player's\nshowfps=1\nmod=my own\nmod=120fps\n");
        assert!(is_on(&enabled_mods(&next), "120FPS"));
    }
}
