use super::{
    consolidate_discs, descriptor_refs, display_path, extension, file_title, import_titles, plain_child, ps3_games, ps3_not_a_game,
    ps3_text, read_text, selected_rom_parts_available, Rom, MAX_ENTRIES, MAX_FILES,
};
use crate::emulation_catalog::{console_by_alias, console_by_id, Console, CONSOLES};
use crate::emulation_metadata::ReviewMetadata;
use crate::rom_signatures::{detect_platform, game_code, ps3_iso_sfo, zip_cartridge};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RomPlatform {
    pub(super) platform: &'static str,
    pub(super) preset: &'static str,
    pub(super) folder: String,
    count: usize,
    paths: Vec<String>,
    extensions: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    retroarch_extensions: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retroarch_core: Option<&'static str>,
}

pub(crate) fn plain_path(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !meta.file_type().is_symlink()
}

#[derive(Default)]
pub(crate) struct ScanCounts {
    pub(crate) visited: usize,
    pub(crate) found: usize,
    pub(crate) reused: usize,
}

#[derive(Default)]
struct WalkReport {
    counts: ScanCounts,
    truncated: bool,
    unreadable: bool,
    unwatched: usize,
    skipped_folders: usize,
    add_on_folders: usize,
    skipped_entries: usize,
}

type NamedFolder = (&'static Console, PathBuf);

pub(super) fn profile_preset(console: &Console) -> Option<&'static str> {
    console.legacy_preset.or_else(|| (!crate::emulator_portable::retroarch_extensions(console.id).is_empty()).then_some("retroarch"))
}

enum Visit<'a> {
    Directory(&'a Path),
    File(&'a Path, &'a fs::Metadata),
    Progress,
}

pub(super) fn skipped_folder(path: &Path, console: Option<&Console>) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    // An extracted Switch game contains files for that game inside RomFS.
    // These can have extensions shared with ROMs for other systems.
    let extracted_switch = name == "romfs" && console.is_some_and(|console| console.id == "switch")
        && path.parent().is_some_and(|parent| {
            let exefs = parent.join("exefs");
            let main = exefs.join("main");
            plain_path(&exefs) && plain_path(&main) && main.is_file()
        });
    extracted_switch || name.starts_with('.') || add_on_folder(path)
        || (name == "storage" && path.parent().is_some_and(|parent| emudeck_root(parent) == Some(parent)))
        || matches!(name.as_str(), "bios" | "firmware" | "tools" | "emulators" | "saves" | "savestates" | "switch2"
            | "screenshots" | "images" | "artwork" | "cache" | "textures" | "node_modules"
            | "system volume information" | "$recycle.bin")
}

/// A folder kept beside a game for its updates and extra content. Those packages have the game's own
/// extension and title, so each one was listed as one more copy of the game.
pub(super) fn add_on_folder(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    matches!(name.as_str(), "update" | "updates" | "dlc" | "dlcs" | "patch" | "patches")
}

pub(super) fn switch2_path(path: &Path) -> bool {
    path.ancestors().any(|part| part.file_name().is_some_and(|name| name.eq_ignore_ascii_case("switch2")))
}

fn switch_romfs_file(path: &Path, named: Option<&NamedFolder>) -> bool {
    named.is_some_and(|(console, folder)| {
        console.id == "switch" && path.parent().and_then(|parent| parent.strip_prefix(folder).ok())
            .is_some_and(|relative| relative.components().any(|part| part.as_os_str().eq_ignore_ascii_case("romfs")))
    })
}

pub(crate) fn emudeck_root(path: &Path) -> Option<&Path> {
    path.ancestors().take(12).find(|root| {
        root.join("roms").is_dir() && root.join("bios").is_dir()
            && (root.join("saves").is_dir() || root.join("storage").is_dir() || root.join("tools").is_dir())
    })
}

pub(crate) fn rom_search_root(path: &Path) -> Option<PathBuf> {
    let Some(library) = emudeck_root(path) else { return Some(path.to_owned()) };
    let roms = library.join("roms");
    if path == library { return plain_path(&roms).then_some(roms); }
    (inside_rom_folder(path, &roms) || installed_folders(library).iter().any(|folder| inside_rom_folder(path, folder)))
        .then(|| path.to_owned())
}

pub(super) fn inside_rom_folder(path: &Path, folder: &Path) -> bool {
    if !cfg!(windows) { return path.starts_with(folder); }
    let path = crate::emulators::emulation_path_key(&display_path(path));
    let folder = crate::emulators::emulation_path_key(&display_path(folder));
    path == folder || path.strip_prefix(&folder).is_some_and(|suffix| suffix.starts_with('\\'))
}

fn installed_folders(library: &Path) -> [PathBuf; 2] {
    ["storage/rpcs3/dev_hdd0/game", "storage/Vita3K/ux0/app"].map(|folder| library.join(folder))
}

pub(crate) fn emudeck_installed_games(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    let library = emudeck_root(path).filter(|root| *root == path || root.join("roms") == path);
    library.into_iter().flat_map(installed_folders).filter(|folder| {
        folder.is_dir() && folder.ancestors().filter(|part| !part.as_os_str().is_empty()).all(plain_path)
    })
}

pub(crate) fn rom_search_roots(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    rom_search_root(path).into_iter().chain(emudeck_installed_games(path))
}

fn walk(
    root: &Path,
    legacy: bool,
    match_limit: Option<usize>,
    cancelled: &AtomicBool,
    mut visit: impl FnMut(Visit<'_>, Option<&NamedFolder>, &mut ScanCounts) -> bool,
) -> WalkReport {
    let mut report = WalkReport::default();
    if switch2_path(root) || crate::vita3k_launch::in_patch_tree(root) { return report; }
    let Some(root) = rom_search_root(root) else { return report };
    if !legacy {
        crate::log::emulation("INFO", "import", "scan", format_args!("scanning root={root:?}"));
    }
    let mut pending = VecDeque::from([(root, None, 0)]);
    'scan: while let Some((dir, inherited, depth)) = pending.pop_front() {
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        let named = dir.file_name().and_then(|name| console_by_alias(&name.to_string_lossy()))
            .filter(|console| !legacy || profile_preset(console).is_some())
            .map(|console| (console, dir.clone()))
            .or(inherited);
        // Installed games are atomic. Never classify their data files (including
        // those of incomplete applications) as independent ROMs.
        if crate::vita3k_launch::patch_root(&dir) { continue; }
        if visit(Visit::Directory(&dir), named.as_ref(), &mut report.counts)
            || crate::vita3k_launch::installed_layout(&dir) {
            if match_limit.is_some_and(|limit| report.counts.found >= limit) {
                report.truncated = true;
                break;
            }
            continue;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => {
                report.unreadable = true;
                continue;
            }
        };
        for entry in entries {
            if cancelled.load(Ordering::Acquire) {
                break 'scan;
            }
            if match_limit.is_some_and(|limit| report.counts.visited >= MAX_ENTRIES || report.counts.found >= limit) {
                report.truncated = true;
                break 'scan;
            }
            report.counts.visited += 1;
            if report.counts.visited % 128 == 0 {
                visit(Visit::Progress, None, &mut report.counts);
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    report.unreadable = true;
                    continue;
                }
            };
            if !plain_child(&entry) {
                report.skipped_entries += 1;
                continue;
            }
            let path = entry.path();
            let Ok(metadata) = entry.metadata() else {
                report.unreadable = true;
                continue;
            };
            if metadata.is_dir() {
                if !skipped_folder(&path, named.as_ref().map(|(console, _)| *console)) {
                    if match_limit.is_none() || depth < 16 {
                        pending.push_back((path, named.clone(), depth + 1));
                    } else {
                        report.truncated = true;
                    }
                } else {
                    report.skipped_folders += 1;
                    if add_on_folder(&path) { report.add_on_folders += 1; }
                }
            } else if metadata.len() > 0
                // A card or folder that passed through a Mac carries a "._name" twin of every file:
                // it has the game's extension and none of its data.
                && !path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("._"))
            {
                visit(Visit::File(&path, &metadata), named.as_ref(), &mut report.counts);
            } else {
                report.unwatched += 1;
            }
        }
    }
    report
}

fn ps3_game(path: &Path, root: &Path) -> Option<Rom> {
    if !path.join("PARAM.SFO").is_file() || !["PARAM.SFO", "USRDIR", "USRDIR/EBOOT.BIN"]
        .iter().all(|part| plain_path(&path.join(part)))
    {
        return None;
    }
    ps3_games(path, root)
}

fn signed_ps3_iso(path: &Path) -> bool {
    extension(path) == "iso" && detect_platform(path, "iso") == Some("ps3")
}

pub(super) fn is_ps3_iso(path: &Path) -> bool {
    signed_ps3_iso(path)
        && !ps3_iso_sfo(path).is_some_and(|sfo| ps3_not_a_game(&sfo))
}

/// A folder whose PARAM.SFO is an update, DLC, data or a save: nothing inside it is a game of its
/// own, so the scan neither lists it nor looks into it.
fn ps3_data_folder(path: &Path) -> bool {
    plain_path(&path.join("PARAM.SFO"))
        && read_text(&path.join("PARAM.SFO"), 65_536).is_some_and(|sfo| ps3_not_a_game(&sfo))
}

pub(super) fn ps3_iso(path: &Path) -> Option<Rom> {
    if !signed_ps3_iso(path) { return None; }
    let sfo = ps3_iso_sfo(path);
    if sfo.as_deref().is_some_and(ps3_not_a_game) { return None; }
    let title = sfo.as_deref().and_then(sfo_title).unwrap_or_else(|| file_title(path));
    Some(Rom { path: display_path(path), name: clean_title(&title).0 })
}

fn sfo_title(bytes: &[u8]) -> Option<String> {
    let title = ps3_text(bytes, b"TITLE")?;
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    (!title.is_empty() && !title.chars().any(char::is_control)).then_some(title)
}

fn grouping_folder<'a>(path: &'a Path, named: Option<&'a NamedFolder>, platform: &str) -> &'a Path {
    named.filter(|(console, _)| console.id == platform).map(|(_, folder)| folder.as_path()).unwrap_or(path)
}

fn legacy_supports_shared(console: &Console, extension: &str) -> bool {
    // The old setup imports with a saved profile. Expand its formats only when that profile supports them.
    !matches!((console.id, extension), ("wii", "wad") | ("dreamcast", "m3u" | "m3u8"))
        && console.shared_extensions.contains(&extension)
}

fn legacy_file_format(platform: &str, ext: &str) -> bool {
    match platform {
        // Disc images need Cemu's keys.txt; with it Cemu starts them like any other game.
        "wiiu" => matches!(ext, "wua" | "rpx" | "wud" | "wux"),
        "3ds" => matches!(ext, "cci" | "3ds" | "cxi" | "3dsx" | "zcci" | "zcxi" | "z3dsx"),
        "wii" if ext == "wad" => false,
        // Loose .nca files are the pieces of an installed title, not games: only packaged games are listed.
        "switch" if ext == "nca" => false,
        // PS1 .m3u playlists are games (DuckStation opens them): excluding them left Andrea with 1 of 100 PS1 games.
        "dreamcast" if matches!(ext, "m3u" | "m3u8") => false,
        _ => true,
    }
}

fn guided_platform(platform: &'static str, preset: &'static str, folder: &Path,
    paths: Vec<String>, extensions: Vec<String>) -> RomPlatform {
    RomPlatform { platform, preset, folder: display_path(folder), count: paths.len(), paths, extensions,
        retroarch_extensions: crate::emulator_portable::retroarch_extensions(platform).to_vec(),
        retroarch_core: crate::emulator_portable::retroarch_core_name(platform) }
}

pub(super) fn scan(root: &Path, mesen_only: bool) -> (Vec<RomPlatform>, bool) {
    type GroupKey = (&'static str, &'static str, PathBuf);
    let mut groups = BTreeMap::<GroupKey, Vec<Rom>>::new();
    let report = walk(root, true, Some(MAX_FILES), &AtomicBool::new(false), |entry, named, counts| {
        let (path, platform, preset, rom) = match entry {
            Visit::Progress => return false,
            Visit::Directory(path) => {
                if ps3_data_folder(path) { return true; }
                if let Some(rom) = ps3_game(path, root) { (path, "ps3", "rpcs3", rom) }
                else if crate::vita3k_launch::has_metadata(path) {
                    let Some(game) = crate::vita3k_launch::extracted(path) else { return true; };
                    (path.parent().unwrap_or(root), "vita", "vita3k",
                        Rom { path: display_path(&path.join("eboot.bin")), name: game.name })
                } else { return false; }
            }
            Visit::File(path, _) => {
                let folder = path.parent().unwrap_or(root);
                if let Some(rom) = ps3_iso(path) {
                    (folder, "ps3", "rpcs3", rom)
                } else if signed_ps3_iso(path) {
                    // A positively identified PS3 disc rejected by its metadata must not
                    // return as a game for another console because of its folder name.
                    return false;
                } else {
                    let ext = extension(path);
                    if ext == "vpk" && crate::vita3k_launch::title(path).is_none() { return false; }
                    let archive = cartridge_archive(path, &ext, named.map(|(console, _)| *console));
                    let console = archive.as_ref().and_then(|archive| console_by_id(archive.platform))
                        .or_else(|| CONSOLES.iter().filter(|console| profile_preset(console).is_some())
                        .find(|console| console.unique_extensions.contains(&ext.as_str()))
                        .or_else(|| named.map(|(console, _)| *console).filter(|console| legacy_supports_shared(console, &ext))));
                    let Some(console) = console else { return false };
                    if !legacy_file_format(console.id, &ext) || arcade_system_set(path, &ext, console.id) {
                        return false;
                    }
                    let Some(preset) = profile_preset(console) else { return false };
                    let preset = if console.id == "snes" && mesen_only && matches!(ext.as_str(), "sfc" | "smc") {
                        "mesen"
                    } else { preset };
                    (folder, console.id, preset, Rom { path: display_path(path), name: String::new() })
                }
            }
        };
        let folder = grouping_folder(path, named, platform);
        groups.entry((platform, preset, folder.to_owned())).or_default().push(rom);
        counts.found += 1;
        true
    });
    let rows = groups.into_iter().filter_map(|((platform, preset, folder), mut roms)| {
        consolidate_discs(&mut roms, root);
        let paths: Vec<_> = roms.into_iter().map(|rom| rom.path).collect::<BTreeSet<_>>().into_iter().collect();
        if paths.is_empty() { return None; }
        let extensions = paths.iter().map(|path| extension(Path::new(path))).collect::<BTreeSet<_>>().into_iter().collect();
        Some(guided_platform(platform, preset, &folder, paths, extensions))
    }).collect();
    (rows, report.truncated || report.counts.found >= MAX_FILES)
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Evidence {
    Signature,
    Folder,
    Extension,
    Ambiguous,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RomCandidate {
    path: String,
    name: String,
    platform: Option<&'static str>,
    emulator: Option<&'static str>,
    evidence: Evidence,
    candidates: Vec<&'static str>,
    discs: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    missing_parts: bool,
    region: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    serial: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<ReviewMetadata>,
    #[serde(skip)]
    native_name: Option<String>,
    /// The title the file's own name gives, kept when the code read from the game renames it (request 154).
    #[serde(skip)]
    file_title: String,
    #[serde(rename = "discNumber", skip_serializing_if = "Option::is_none")]
    standalone_disc: Option<u16>,
    #[serde(skip)]
    disc_number: Option<u16>,
}

impl RomCandidate {
    fn new(path: String, raw_name: String, platform: Option<&'static Console>, evidence: Evidence, candidates: Vec<&'static str>) -> Self {
        let (name, region, disc_number) = clean_title(&raw_name);
        Self { path, file_title: name.clone(), name, region, disc_number, platform: platform.map(|console| console.id),
            emulator: platform.map(|console| console.default_emulator), evidence, candidates, discs: Vec::new(), missing_parts: false,
            serial: None, metadata: None, native_name: None, standalone_disc: None }
    }

    /// The file's own title, when it differs from the one the game's code gave.
    pub(crate) fn file_title(&self) -> Option<&str> {
        Some(self.file_title.as_str()).filter(|title| !title.is_empty() && *title != self.catalog_title())
    }

    /// Names the game by the code read from it: the title the emulator's own table has for that
    /// code, and the market the code was issued for where the file name says none.
    pub(crate) fn identify(&mut self, titles: &crate::game_titles::Titles) {
        let (Some(platform), Some(code)) = (self.platform, self.serial.as_deref()) else { return; };
        if self.region.is_none() {
            self.region = crate::game_titles::region(platform, code).map(str::to_owned);
        }
        if self.native_name.is_some() { return; }
        let Some(title) = titles.title(platform, code) else { return; };
        let (name, _, disc) = clean_title(title);
        if name.is_empty() { return; }
        self.name = name.clone();
        self.native_name = Some(name);
        self.disc_number = self.disc_number.or(disc);
    }

    pub(crate) fn catalog_key(&self) -> Option<(&'static str, &str)> {
        Some((self.platform?, self.catalog_title()))
    }

    pub(crate) fn catalog_title(&self) -> &str { self.native_name.as_deref().unwrap_or(&self.name) }

    pub(crate) fn path(&self) -> &str { &self.path }

    pub(crate) fn region(&self) -> Option<&str> { self.region.as_deref() }

    pub(crate) fn discs(&self) -> &[String] { &self.discs }
    pub(crate) fn missing_parts(&self) -> bool { self.missing_parts }

    pub(crate) fn reviewed_platform(&self, assignment: Option<&str>) -> Option<&'static str> {
        self.platform.or_else(|| self.candidates.iter().copied().find(|candidate| Some(*candidate) == assignment))
    }

    // The single-console picker explicitly assigns this folder, not its subfolders.
    // File signatures and existing per-game choices remain authoritative.
    pub(crate) fn select_for_folder(&mut self, console: &'static Console, root: &Path) {
        if self.evidence == Evidence::Signature || self.platform == Some(console.id) { return; }
        let path = Path::new(&self.path);
        let Some(parent) = path.parent() else { return };
        let ext = extension(path);
        if !console.shared_extensions.contains(&ext.as_str()) || arcade_system_set(path, &ext, console.id)
            || !inside_rom_folder(parent, root) || !inside_rom_folder(root, parent) {
            return;
        }
        self.platform = Some(console.id);
        self.emulator = Some(console.default_emulator);
        self.evidence = Evidence::Folder;
        self.candidates.clear();
        self.serial = game_code(path, &ext, console.id);
    }

    /// Whether the code read from the game has already named it.
    pub(crate) fn named_by_code(&self) -> bool { self.native_name.is_some() }

    /// Names the game by the dump it was recognized as, from its fingerprint. The file's own title stays the
    /// second name looked for in the catalog.
    pub(crate) fn recognize(&mut self, dump: &str) {
        let (title, region, _) = clean_title(dump);
        if title.is_empty() { return; }
        let title = crate::emulation_metadata::title_article_first(&title).into_owned();
        if self.region.is_none() { self.region = region; }
        self.name = title.clone();
        self.native_name = Some(title);
    }

    pub(crate) fn set_metadata(&mut self, metadata: ReviewMetadata) {
        self.name = metadata.title.clone();
        self.metadata = Some(metadata);
    }

    pub(crate) fn review_metadata(&self) -> Option<&ReviewMetadata> {
        self.metadata.as_ref()
    }

    fn with_sfo(mut self, bytes: &[u8]) -> Self {
        if let Some(title) = sfo_title(bytes) {
            self.name = clean_title(&title).0;
            self.native_name = Some(self.name.clone());
        }
        self.serial = ps3_text(bytes, b"TITLE_ID").filter(|serial| {
            let bytes = serial.as_bytes();
            bytes.len() == 9 && bytes[..4].iter().all(u8::is_ascii_uppercase)
                && bytes[4..].iter().all(u8::is_ascii_digit)
        });
        self
    }
}

#[derive(Clone, Copy)]
pub(crate) struct FileStamp {
    len: u64,
    modified: SystemTime,
    signature: Option<&'static str>,
}

pub(crate) type ProbeCache = HashMap<PathBuf, FileStamp>;

pub(crate) struct CatalogRoot {
    pub(crate) games: Vec<RomCandidate>,
    pub(crate) cache: ProbeCache,
    pub(crate) visited: usize,
    pub(crate) reused: usize,
    pub(crate) truncated: bool,
    pub(crate) unreadable: bool,
}

fn file_signature(path: &Path, ext: &str, metadata: &fs::Metadata, previous: Option<&ProbeCache>,
    cache: &mut ProbeCache, counts: &mut ScanCounts) -> Option<&'static str>
{
    let Ok(modified) = metadata.modified() else { return detect_platform(path, ext) };
    let len = metadata.len();
    let signature = if let Some(stamp) = previous.and_then(|probes| probes.get(path))
        .filter(|stamp| stamp.len == len && stamp.modified == modified) {
        counts.reused += 1;
        stamp.signature
    } else {
        detect_platform(path, ext)
    };
    if cache.len() < MAX_ENTRIES {
        cache.insert(path.to_owned(), FileStamp { len, modified, signature });
    }
    signature
}

fn supports(console: &Console, ext: &str) -> bool {
    console.unique_extensions.contains(&ext) || console.shared_extensions.contains(&ext)
}

fn cartridge_archive(path: &Path, ext: &str, named: Option<&Console>) -> Option<crate::rom_signatures::ZipCartridge> {
    // Arcade software lists and Vita installation packages have their own ZIP conventions.
    if named.is_some_and(|console| matches!(console.id, "arcade" | "fbneo" | "dos" | "vita")) { return None; }
    match ext {
        "zip" => zip_cartridge(path),
        // Only GBA from 7z: the RetroArch core that plays zipped GBA games opens 7z the same
        // way, while zipped SNES games go to a standalone Snes9x that is not known to read 7z.
        "7z" => crate::rom_signatures::sevenz_cartridge(path).filter(|archive| archive.platform == "gba"),
        _ => None,
    }
}

/// A cartridge identified inside an archive, which only the GBA path launches as an archive.
fn gba_cartridge_archive(ext: &str, game: &RomCandidate) -> bool {
    matches!(ext, "zip" | "7z") && game.platform == Some("gba") && game.evidence == Evidence::Signature
}

/// The name to start from. A file named for what it is and not for the game (`disc.gdi`,
/// `game.iso`, `disc 2.bin`, the executable in a Wii U game's `code` folder) takes the name of
/// the folder the game is kept in.
fn shelf_title(path: &Path, ext: &str) -> String {
    let stem = file_title(path);
    let lower = stem.to_ascii_lowercase();
    let word = lower.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, ' ' | '_' | '-' | '.'));
    let mut folders = path.ancestors().skip(1).filter_map(|folder| folder.file_name()?.to_str());
    let mut folder = folders.next();
    let unpacked = ext == "rpx" && folder.is_some_and(|name| name.eq_ignore_ascii_case("code"));
    if unpacked { folder = folders.next(); }
    if !unpacked && !matches!(word, "disc" | "disk" | "cd" | "dvd" | "game" | "rom" | "image" | "default" | "boot" | "eboot" | "main" | "iso") {
        return stem;
    }
    let Some(folder) = folder.map(str::trim).filter(|name| !name.is_empty() && console_by_alias(name).is_none()) else { return stem; };
    let number = lower[word.len()..].trim_matches([' ', '_', '-', '.']).parse::<u16>().ok()
        .filter(|number| (1..=99).contains(number) && matches!(word, "disc" | "disk" | "cd" | "dvd"));
    let folder: String = folder.chars().take(160).collect();
    match number {
        Some(number) => format!("{folder} (Disc {number})"),
        None => folder,
    }
}

#[path = "arcade_system_sets.rs"]
mod arcade_sets;

// Arcade archives are addressed by their full set ID. Do not normalize
// regional suffixes or punctuation, or infer a system from an archive name.
pub(super) fn arcade_system_set(path: &Path, ext: &str, platform: &str) -> bool {
    if !matches!(ext, "zip" | "7z") { return false; }
    let sets = match platform {
        "arcade" => arcade_sets::MAME,
        "fbneo" => arcade_sets::FBNEO,
        _ => return false,
    };
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { return false; };
    let id = stem.to_ascii_lowercase();
    sets.binary_search(&id.as_str()).is_ok()
}

fn classify_file(path: &Path, ext: &str, named: Option<&Console>, signature: Option<&str>) -> Option<RomCandidate> {
    if let Some(archive) = cartridge_archive(path, ext, named) {
        let mut game = RomCandidate::new(display_path(path), archive.name, console_by_id(archive.platform), Evidence::Signature, Vec::new());
        game.serial = archive.serial;
        return Some(game);
    }
    let mut possible = CONSOLES.iter().filter(|console| supports(console, ext)).peekable();
    possible.peek()?;
    let (platform, evidence) = if let Some(console) = signature.and_then(console_by_id) {
        (Some(console), Evidence::Signature)
    } else if let Some(console) = named.filter(|console| supports(console, ext)) {
        (console_by_id(console.id), Evidence::Folder)
    } else {
        let mut unique = CONSOLES.iter().filter(|console| console.unique_extensions.contains(&ext));
        match (unique.next(), unique.next()) {
            (Some(console), None) if possible.clone().count() == 1 => (Some(console), Evidence::Extension),
            // Request 152, the last resort: a game nothing else recognises belongs to the console its
            // folder is named for (roms\ps3, roms\ps2). It stays reassignable, as any folder match.
            _ => match named {
                Some(console) => (console_by_id(console.id), Evidence::Folder),
                None => (None, Evidence::Ambiguous),
            },
        }
    };
    if evidence != Evidence::Signature && platform.is_some_and(|c| arcade_system_set(path, ext, c.id)) {
        return None;
    }
    let candidates = if platform.is_none() {
        possible.filter(|c| !arcade_system_set(path, ext, c.id)).map(|c| c.id).collect()
    } else { Vec::new() };
    if platform.is_none() && candidates.is_empty() { return None; }
    let mut game = RomCandidate::new(display_path(path), shelf_title(path, ext), platform, evidence, candidates);
    if ext == "iso" && signature == Some("ps3") {
        if let Some(bytes) = ps3_iso_sfo(path) {
            if ps3_not_a_game(&bytes) { return None; }
            game = game.with_sfo(&bytes);
        }
    }
    if game.serial.is_none() {
        game.serial = platform.and_then(|console| game_code(path, ext, console.id));
    }
    Some(game)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RomFileInspection {
    game: RomCandidate,
    missing_parts: bool,
    console: Option<&'static str>,
    platform: Option<RomPlatform>,
}

impl RomFileInspection {
    pub(crate) fn identify(&mut self, titles: &crate::game_titles::Titles) { self.game.identify(titles); }

    pub(crate) fn metadata_identity(&self) -> Option<(&'static str, &str)> {
        self.game.catalog_key()
    }

    pub(crate) fn validated_console(&self) -> Option<&'static str> {
        self.platform.as_ref()?;
        self.console
    }

    /// The market the dump names, for the box of its own region.
    pub(crate) fn region(&self) -> Option<&str> { self.game.region() }
}

pub(super) fn selected_rom_path(raw: &str) -> Result<PathBuf, String> {
    let path = Path::new(raw);
    if network_rom_path(path) { return Err(NETWORK_ROM_FOLDER.into()); }
    if !path.is_absolute() || raw.len() > 32768 || raw.chars().any(char::is_control) ||
        (cfg!(windows) && raw.starts_with(r"\\")) ||
        path.ancestors().filter(|part| !part.as_os_str().is_empty()).any(|part| !plain_path(part)) {
        return Err("Choose a local ROM file".into());
    }
    let canonical = path.canonicalize().map_err(|_| "Choose a local ROM file")?;
    if network_rom_path(&canonical) { return Err(NETWORK_ROM_FOLDER.into()); }
    if !fs::metadata(&canonical).ok().is_some_and(|meta| meta.is_file() && meta.len() > 0) {
        return Err("Choose a local ROM file".into());
    }
    Ok(canonical)
}

pub(super) const NETWORK_ROM_FOLDER: &str = "Aster can import games from local drives only. Copy the games from the network drive to a local folder.";

pub(crate) fn network_rom_path(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        let Some(Component::Prefix(prefix)) = path.components().next() else { return false; };
        match prefix.kind() {
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
                unsafe { GetDriveTypeW(root.as_ptr()) == 4 }
            }
            _ => false,
        }
    }
    #[cfg(not(windows))]
    { let _ = path; false }
}

fn ps3_extracted_root(path: &Path) -> Option<&Path> {
    let parent = path.parent()?;
    if !path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("EBOOT.BIN")) ||
        !parent.file_name().is_some_and(|name| name.eq_ignore_ascii_case("USRDIR")) {
        return None;
    }
    parent.parent()
}

pub(super) fn selected_ps3(path: &Path) -> Option<Rom> {
    if extension(path) == "iso" {
        return ps3_iso(path);
    }
    let root = ps3_extracted_root(path)?;
    ps3_game(root, root).filter(|game| game.path == display_path(path))
}

pub(crate) fn inspect_file(raw: &str, chosen: Option<&str>) -> Result<RomFileInspection, String> {
    let path = selected_rom_path(raw)?;
    if switch2_path(&path) || crate::vita3k_launch::in_patch_tree(&path) || rom_search_root(&path).is_none() {
        return Err("The selected file is not a supported ROM".into());
    }
    let parent = path.parent().ok_or("Choose a local ROM file")?;
    let ext = extension(&path);
    if ps3_extracted_root(&path).is_some_and(ps3_data_folder) {
        return Err("The selected file is not a supported ROM".into());
    }
    let named = parent.ancestors().take(16).find_map(|folder|
        console_by_alias(folder.file_name()?.to_str()?).map(|console| (console, folder)));
    let ps3 = (ext == "bin").then(|| selected_ps3(&path)).flatten();
    let extracted_ps3 = ps3.is_some();
    let vita = (ext == "vpk" || ext == "bin").then(|| crate::vita3k_launch::title(&path)).flatten();
    let game = if let Some(title) = vita {
        vita_candidate(&path, title)
    } else if ext == "vpk" {
        return Err("The selected file is not a supported ROM".into());
    } else if let Some(game) = ps3 {
        RomCandidate::new(game.path, game.name, console_by_id("ps3"), Evidence::Signature, Vec::new())
    } else if ext == "bin" && (crate::vita3k_launch::installed_layout(parent) || crate::vita3k_launch::has_metadata(parent)) {
        return Err("The selected file is not a supported ROM".into());
    } else {
        classify_file(&path, &ext, named.map(|(console, _)| console), detect_platform(&path, &ext))
            .ok_or("The selected file is not a supported ROM")?
    };
    let valid_ps3 = extracted_ps3 || (ext == "iso" && game.platform == Some("ps3") && game.evidence == Evidence::Signature);
    let selected = match chosen {
        Some(id) => {
            let console = console_by_id(id).ok_or("Choose a supported console")?;
            if (game.evidence == Evidence::Signature && game.platform != Some(console.id))
                || (game.evidence != Evidence::Signature && arcade_system_set(&path, &ext, console.id)) {
                return Err("Choose a supported console".into());
            }
            Some(console)
        }
        None => game.platform.and_then(console_by_id),
    };
    let missing_parts = !selected_rom_parts_available(&path, parent);
    let gba_archive = gba_cartridge_archive(&ext, &game);
    let platform = selected.filter(|console| !missing_parts && legacy_file_format(console.id, &ext) &&
            if console.id == "ps3" { valid_ps3 }
            else if console.id == "vita" { game.platform == Some("vita") && game.evidence == Evidence::Signature }
            else { supports(console, &ext) || (console.id == "gba" && gba_archive) })
        .and_then(|console| profile_preset(console).map(|preset| {
            let fallback = if matches!(console.id, "ps3" | "vita") && ext == "bin" { parent.parent().unwrap_or(parent) } else { parent };
            let folder = named.filter(|(named, _)| named.id == console.id).map_or(fallback, |(_, folder)| folder);
            guided_platform(console.id, preset, folder, vec![game.path.clone()], vec![ext])
        }));
    Ok(RomFileInspection { game, missing_parts, console: selected.map(|console| console.id), platform })
}

fn vita_candidate(path: &Path, title: crate::vita3k_launch::Title) -> RomCandidate {
    let mut candidate = RomCandidate::new(display_path(path), title.name, console_by_id("vita"), Evidence::Signature, Vec::new());
    candidate.serial = Some(title.id);
    candidate
}

fn trailing_title_tag(title: &str) -> Option<(&str, &str, &str)> {
    let close = title.chars().last()?;
    let open = match close { ')' => '(', ']' => '[', _ => return None };
    let (prefix, suffix) = title[..title.len() - 1].rsplit_once(open)?;
    let prefix = prefix.trim_end();
    if prefix.is_empty() { return None; }
    Some((prefix, suffix, &title[prefix.len()..]))
}

fn title_disc_number(marker: &str) -> Option<u16> {
    ["disc ", "disk ", "cd "].iter().find_map(|prefix| {
        let suffix = marker.strip_prefix(prefix)?;
        let digits = suffix.bytes().take_while(u8::is_ascii_digit).count();
        suffix[..digits].parse::<u16>().ok()
    })
}

/// What dumping tools add around a name without brackets: underscores for spaces, `.nkit` before
/// the extension, `Decrypted` after the last tag of a 3DS dump.
fn plain_stem(raw: &str) -> String {
    let mut text = raw.trim().to_owned();
    if !text.contains(' ') && text.contains('_') { text = text.replace('_', " "); }
    loop {
        let lower = text.to_ascii_lowercase();
        let bracketed = |rest: &str| rest.trim_end().ends_with([')', ']']);
        // «Game (Europe).xiso.iso», «Game (USA).nkit.rvz», «Game.bin.ecm», «Game.iso.zip»: whatever console
        // it is for, an image's second extension is never part of the name a person reads.
        const IMAGE_EXTENSIONS: [&str; 44] = ["nkit", "xiso", "iso", "bin", "cue", "chd", "cci", "gdi", "cdi", "cso", "zso", "rvz",
            "wbfs", "wia", "gcz", "nsp", "xci", "nsz", "xcz", "3ds", "cia", "nds", "gba", "gbc", "sfc", "smc", "nes", "n64",
            "z64", "v64", "img", "mdf", "mds", "pbp", "wua", "wux", "pkg", "vpk", "xex", "ecm", "zip", "7z", "rar", "dsk"];
        let second = lower.rsplit_once('.').filter(|(name, ext)| !name.trim().is_empty() && IMAGE_EXTENSIONS.contains(ext))
            .map(|(_, ext)| ext.len() + 1);
        let cut = if let Some(cut) = second { cut }
            else if lower.ends_with(" decrypted") && bracketed(&text[..text.len() - 10]) { 10 }
            else { break };
        text.truncate(text.len() - cut);
        text.truncate(text.trim_end().len());
    }
    text
}

fn is_playstation_serial(marker: &str) -> bool {
    ["bles", "blus", "bces", "bcus", "bljm", "bljs", "bcjs", "bcas", "blas",
        "npea", "npeb", "npua", "npub", "npja", "npjb", "npha", "nphb",
        "slus", "sles", "scus", "sces", "slps", "slpm", "scps", "sced", "slka", "scka",
        "ulus", "ules", "uljm", "uljs", "ucus", "uces", "ucjs", "ulks", "ucks", "ucas", "ulas",
        "pcsa", "pcsb", "pcse", "pcsf", "pcsg", "pcsh"]
        .iter().find_map(|prefix| marker.strip_prefix(prefix))
        .is_some_and(|digits| {
            let digits = digits.trim_start_matches(['-', ' ']);
            digits.len() == 5 && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn system_prefix(text: &str) -> Option<&str> {
    let (label, rest) = text.split_once(char::is_whitespace)?;
    let label = label.to_ascii_lowercase();
    let rest = rest.trim_start();
    if is_playstation_serial(&label) { return Some(rest); }
    let platform = matches!(label.as_str(),
        "nes" | "fds" | "snes" | "sfc" | "n64" | "gc" | "ngc" | "gamecube" | "wii" | "wiiu"
        | "gb" | "gbc" | "gba" | "nds" | "3ds" | "switch" | "psx" | "ps1" | "ps2" | "ps3"
        | "psp" | "psvita" | "sms" | "genesis" | "md" | "saturn" | "dreamcast" | "dc"
        | "xbox" | "xbox360" | "mame" | "arcade");
    (platform && rest.starts_with(['-', '–', '—', ':'])).then_some(rest)
}

/// Collection tags and list numbers must not affect catalog matches or disc grouping.
fn without_collection_prefix(mut text: &str) -> &str {
    let separator = |c: char| c.is_whitespace() || matches!(c, '.' | '-' | '–' | '—' | '_' | ':' | ')');
    loop {
        let tail = if let Some(tag) = text.strip_prefix('[') {
            tag.split_once(']').map(|(_, rest)| rest)
        } else if let Some(tag) = text.strip_prefix('(') {
            tag.split_once(')').and_then(|(label, rest)| {
                let label = label.trim().trim_start_matches('#');
                (label.parse::<u32>().is_ok() || matches!(label.to_ascii_lowercase().as_str(),
                    "usa" | "japan" | "europe" | "world" | "pal" | "ntsc" | "u" | "e" | "j")).then_some(rest)
            })
        } else if let Some(rest) = system_prefix(text) {
            Some(rest)
        } else {
            let numbered = text.strip_prefix('#').map(str::trim_start).unwrap_or(text);
            let digits = numbered.bytes().take_while(u8::is_ascii_digit).count();
            let (rank, rest) = numbered.split_at(digits);
            // A bare number can be part of a title, as in "1080 Snowboarding".
            let explicit = text.starts_with('#') || rest.starts_with(['.', ')'])
                || (rest.starts_with('_') && (2..=3).contains(&digits) && rank != "007")
                || (rank.starts_with('0') && digits > 1 && rank != "007");
            let dash = rest.trim_start().starts_with(['-', '–', '—']) && (2..=3).contains(&digits) && rank != "007";
            if digits == 0 || !(explicit || dash) || !rest.starts_with(separator)
                || rest.strip_prefix('.').is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit())) {
                break;
            }
            Some(rest)
        };
        let Some(next) = tail.map(|s| s.trim_start_matches(separator)) else { break; };
        if next.is_empty() { break; }
        text = next;
    }
    text
}

// Bilingual sets append the Japanese title, sometimes after the region or disc.
// Only split a complete Latin name from a separate Japanese script run.
fn latin_title(raw: &str) -> &str {
    let japanese = |c: char| matches!(c, '\u{3041}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' |
        '\u{f900}'..='\u{faff}' | '\u{ff66}'..='\u{ff9f}');
    let Some(start) = raw.find(japanese) else { return raw };
    let before = &raw[..start];
    let separated = |c: char| c.is_whitespace() || "-–—~～|／/·:：_（(【[「『".contains(c);
    if !before.ends_with(separated) || raw[start..].chars().filter(|c| japanese(*c)).take(2).count() < 2 {
        return raw;
    }
    let latin = before.trim_end_matches(separated);
    if latin.chars().filter(char::is_ascii_alphabetic).take(3).count() < 3 { return raw; }
    // A bracketed subtitle in the middle of a name is not a second title.
    if let Some((_, rest)) = raw[start..].split_once([')', '）', '】', ']', '」', '』']) {
        let rest = rest.trim();
        if !rest.is_empty() && !rest.starts_with(['(', '[', '（', '【']) { return raw; }
    }
    latin
}

fn ranked_title(raw: &str) -> (String, Option<String>, Option<u16>) {
    let stem = without_collection_prefix(raw.trim());
    let (mut name, region, disc_number) = title_with_collection_prefix(stem);
    let title = without_collection_prefix(&name);
    if title.len() != name.len() { name = title.to_owned(); }
    (name, region, disc_number)
}

pub(super) fn corrected_import_title(raw: &str, saved: &str) -> Option<String> {
    // Saved as the bare file name: nobody chose that name, so the cleaned one replaces it.
    if saved == raw.trim() {
        let title = clean_title(raw).0;
        return (title != saved).then_some(title);
    }
    if title_with_collection_prefix(raw).0 != saved && ranked_title(raw).0 != saved { return None; }
    let title = clean_title(raw).0;
    (title != saved).then_some(title)
}

pub(super) fn clean_title(raw: &str) -> (String, Option<String>, Option<u16>) {
    let (name, region, disc) = ranked_title(raw);
    let primary = latin_title(&name);
    if primary == name { return (name, region, disc); }
    let (mut title, earlier_region, earlier_disc) = title_with_collection_prefix(primary);
    let market = region.as_deref().or(earlier_region.as_deref());
    // Han characters alone do not identify a Japanese translation.
    let japanese_market = market.is_some_and(|tag| tag.split(',').any(|code|
        matches!(code.trim().to_ascii_lowercase().as_str(), "japan" | "jp" | "jpn" | "jap" | "j" | "ntsc-j")));
    let translation = &name[primary.len()..];
    if !japanese_market && !translation.chars().any(|c| matches!(c,
        '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fa}' | '\u{ff66}'..='\u{ff9d}')) {
        return (name, region, disc);
    }
    // The title parser already set aside real subtitle and edition tags.
    // Reattach any after the alternate title, stopping at the translation itself.
    let mut end = name.as_str();
    while let Some((prefix, _, _)) = trailing_title_tag(end) {
        if prefix.len() <= primary.len() || latin_title(prefix) != primary { break; }
        end = prefix;
    }
    title.push_str(&name[end.len()..]);
    (title, region.or(earlier_region), disc.or(earlier_disc))
}

fn title_with_collection_prefix(raw: &str) -> (String, Option<String>, Option<u16>) {
    let stem = plain_stem(raw);
    let mut title = stem.as_str();
    let mut region = None;
    let mut disc_number = None;
    let mut preserved = Vec::new();
    while let Some((prefix, suffix, original)) = trailing_title_tag(title) {
        let marker = suffix.trim().to_ascii_lowercase();
        // Square brackets never belong to a name: they hold dump flags ([!], [b1], [T+Ita]),
        // game and title ids ([SB4E01], [0100000000010000]) and versions ([v0]).
        let square = original.trim_start().starts_with('[');
        let region_tag = marker.split(',').map(str::trim).all(|part| matches!(part,
            "usa" | "europe" | "japan" | "world" | "asia" | "korea" | "australia" | "italy" | "germany"
            | "france" | "spain" | "russia" | "china" | "uk" | "brazil" | "canada" | "taiwan" | "sweden"
            | "greece" | "poland" | "netherlands" | "denmark" | "norway" | "finland" | "hong kong"
            | "united kingdom" | "latin america" | "scandinavia" | "belgium" | "portugal" | "austria"
            | "switzerland" | "ireland" | "mexico" | "india" | "argentina" | "new zealand" | "south africa"
            | "turkey" | "israel" | "unknown"
            // The short codes of older sets: (U), (E), (J), (UE), (EUR), (PAL), (NTSC-U).
            | "u" | "e" | "j" | "w" | "k" | "g" | "f" | "s" | "i" | "a" | "ue" | "eu" | "ju" | "uj" | "je"
            | "us" | "jp" | "eur" | "jpn" | "jap" | "pal" | "ntsc" | "ntsc-u" | "ntsc-j" | "ntsc-uc"));
        // One language alone is a dump tag too: `(Japan) (En)`.
        let language_tag = marker.split(',').map(str::trim).all(|part| matches!(part,
            "en" | "fr" | "de" | "es" | "it" | "pt" | "ja" | "ko" | "zh" | "ru" | "nl" | "sv" | "no"
            | "da" | "fi" | "pl" | "el" | "cs" | "hu" | "tr" | "ar" | "he" | "ca" | "ro" | "bg" | "hr"
            | "sk" | "sl" | "uk" | "th" | "vi" | "id" | "hi" | "zh-hans" | "zh-hant" | "pt-br" | "en-us"
            | "en-gb" | "es-mx" | "es-xl" | "fr-ca"));
        // Where a dump was taken from or how it circulated says nothing about which game it is.
        let provenance = matches!(marker.as_str(), "unl" | "pirate" | "aftermarket" | "alt" | "virtual console"
            | "wii virtual console" | "wii u virtual console" | "3ds virtual console" | "switch online"
            | "nintendo switch online" | "nkit" | "decrypted"
            // No-Intro's notes on what the cartridge supports: the same game either way.
            | "sgb enhanced" | "gb compatible" | "rumble version" | "np")
            || marker.strip_prefix("alt ").is_some_and(|n| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit()));
        let disc_tag = title_disc_number(&marker);
        let version = ["rev ", "revision ", "version ", "update data ", "update ", "v"]
            .iter().find_map(|prefix| marker.strip_prefix(prefix));
        let revision = matches!(marker.as_str(), "update" | "update data")
            || marker.strip_prefix("rev ").or_else(|| marker.strip_prefix("revision "))
                .is_some_and(|revision| revision.len() == 1 && revision.bytes().all(|byte| byte.is_ascii_alphabetic()))
            || version.is_some_and(|version| {
                let version = version.trim().trim_start_matches('v');
                version.starts_with(|c: char| c.is_ascii_digit())
                    && version.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'.' | b' '))
            });
        let serial = is_playstation_serial(&marker);
        // TOSEC names chain their tags without spaces: `Legend of Zelda, The (1986)(Nintendo)(US)`.
        // From the year on, what follows (publisher, country, flags) is about the dump, not the name.
        // Only where the chain starts at the year: `Game (1999) (Special Edition)(USA)` keeps both.
        let chained = stem.get(title.len()..).is_some_and(|after| after.starts_with(['(', '[']));
        let tosec_year = chained && marker.len() == 4
            && (marker.starts_with("19") || marker.starts_with("20"))
            && marker[2..].bytes().all(|byte| byte.is_ascii_digit() || byte == b'x');
        if tosec_year { preserved.clear(); }
        if !tosec_year && !square && !region_tag && !language_tag && !provenance && disc_tag.is_none() && !revision && !serial {
            // Some disc dumps append a character or disc name immediately after the numbered disc.
            let edition = marker.split(|c: char| !c.is_alphabetic()).any(|word| matches!(word,
                "edition" | "cut" | "version" | "classic" | "remaster" | "deluxe" | "demo" | "trial" | "beta" | "prototype" | "bonus"));
            let disc_label = !edition && trailing_title_tag(prefix)
                .is_some_and(|(_, tag, _)| title_disc_number(&tag.trim().to_ascii_lowercase()).is_some());
            if !disc_label { preserved.push(original); }
        }
        if region_tag && region.is_none() {
            region = Some(suffix.to_owned());
        }
        disc_number = disc_number.or(disc_tag);
        title = prefix;
    }
    let mut name = title.to_owned();
    for tag in preserved.into_iter().rev() { name.push_str(tag); }
    (name, region, disc_number)
}

type DiscSet = (&'static str, Option<PathBuf>, String, Option<String>);

fn numbered_set(game: &RomCandidate) -> Option<(DiscSet, u16)> {
    if game.missing_parts { return None; }
    let number = game.disc_number?;
    let platform = game.platform?;
    let folder = Path::new(&game.path).parent().map(Path::to_owned);
    Some(((platform, folder, game.name.to_ascii_lowercase(), game.region.clone()), number))
}

fn finish_candidates(games: &mut Vec<RomCandidate>, root: &Path, titles: &HashMap<PathBuf, String>, cancelled: &AtomicBool) {
    let mut paths: Vec<_> = games.iter().map(|game| Rom { path: game.path.clone(), name: String::new() }).collect();
    let incomplete = consolidate_discs(&mut paths, root);
    let surviving: BTreeSet<_> = paths.into_iter().map(|rom| rom.path).collect();
    games.retain(|game| surviving.contains(&game.path));
    games.sort_by_cached_key(|game| (
        crate::library::sort_key(&game.name), game.disc_number, game.path.to_ascii_lowercase(),
    ));
    let mut disc_numbers = HashMap::<DiscSet, BTreeSet<u16>>::new();
    let mut ambiguous_sets = BTreeSet::new();
    for game in games.iter_mut() {
        game.missing_parts = incomplete.contains(&game.path);
        if let Some((set, number)) = numbered_set(game) {
            if !disc_numbers.entry(set.clone()).or_default().insert(number) { ambiguous_sets.insert(set); }
        }
    }
    let mut sets = HashMap::new();
    let mut consolidated: Vec<RomCandidate> = Vec::with_capacity(games.len());
    for mut game in games.drain(..) {
        if cancelled.load(Ordering::Acquire) { break; }
        let path = Path::new(&game.path);
        if matches!(extension(path).as_str(), "m3u" | "m3u8") {
            game.discs = descriptor_refs(path, root).unwrap_or_default();
        }
        if let Some((set, number)) = numbered_set(&game) {
            if ambiguous_sets.contains(&set) {
                game.standalone_disc = Some(number);
            } else {
                if let Some(&index) = sets.get(&set) {
                    let entry: &mut RomCandidate = &mut consolidated[index];
                    if entry.discs.is_empty() { entry.discs.push(entry.path.clone()); }
                    entry.discs.push(game.path);
                    continue;
                }
                sets.insert(set, consolidated.len());
            }
        }
        if !titles.is_empty() {
            if let Some(name) = fs::canonicalize(&game.path).ok().and_then(|path| titles.get(&path)) {
                game.name = name.clone();
            }
        }
        consolidated.push(game);
    }
    *games = consolidated;
}

pub(crate) fn scan_catalog_root(
    root: &Path,
    previous: Option<&ProbeCache>,
    capacity: Option<usize>,
    cancelled: &AtomicBool,
    report_progress: &mut impl FnMut(&ScanCounts, &[RomCandidate]),
) -> CatalogRoot {
    let mut games = Vec::new();
    let mut cache = HashMap::new();
    let mut titles = HashMap::new();
    let mut batch = Vec::new();
    let mut rejected = std::collections::BTreeMap::<(&str, &str), usize>::new();
    let report = walk(root, false, capacity.map(|limit| limit.min(MAX_FILES)), cancelled, |entry, named, counts| {
        let console = named.map_or("unknown", |(console, _)| console.id);
        let mut reject = |reason| {
            *rejected.entry((console, reason)).or_default() += 1;
            false
        };
        let game = match entry {
            Visit::Progress => {
                report_progress(counts, &batch);
                batch.clear();
                return false;
            }
            Visit::Directory(dir) => {
                if titles.len() < MAX_ENTRIES {
                    import_titles(dir, root, &mut titles);
                }
                if ps3_data_folder(dir) { return true; }
                if let Some(game) = ps3_game(dir, root) {
                    let found = RomCandidate::new(game.path, game.name, console_by_id("ps3"), Evidence::Signature, Vec::new());
                    // The game code from PARAM.SFO, as an ISO gets it (with_sfo): the folder's own name is not it.
                    match read_text(&dir.join("PARAM.SFO"), 65_536) { Some(sfo) => found.with_sfo(&sfo), None => found }
                } else if crate::vita3k_launch::has_metadata(dir) {
                    // A rejected update or DLC still owns its data files. Never feed them back
                    // into the generic BIN classifier as games under the enclosing platform.
                    let Some(title) = crate::vita3k_launch::extracted(dir) else { return true; };
                    vita_candidate(&dir.join("eboot.bin"), title)
                } else { return false; }
            }
            Visit::File(path, _) if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("vpk")) => {
                let Some(title) = crate::vita3k_launch::title(path) else { return reject("invalid Vita package"); };
                vita_candidate(path, title)
            }
            Visit::File(path, metadata) => {
                let ext = extension(path);
                if !CONSOLES.iter().any(|console| supports(console, &ext)) { return reject("unsupported extension"); }
                let signature = file_signature(path, &ext, metadata, previous, &mut cache, counts);
                if ext == "bin" && signature.is_none() && switch_romfs_file(path, named) {
                    return reject("Switch RomFS");
                }
                let Some(game) = classify_file(path, &ext, named.map(|(console, _)| *console), signature) else {
                    return reject("not a supported ROM or incomplete disc image");
                };
                game
            }
        };
        counts.found += 1;
        if capacity.is_some() { batch.push(game.clone()); }
        games.push(game);
        if batch.len() >= 24 {
            report_progress(counts, &batch);
            batch.clear();
        }
        true
    });
    if !batch.is_empty() {
        report_progress(&report.counts, &batch);
    }
    if !cancelled.load(Ordering::Acquire) {
        finish_candidates(&mut games, root, &titles, cancelled);
    }
    let mut found = std::collections::BTreeMap::<_, usize>::new();
    for game in &games { *found.entry(game.reviewed_platform(None).unwrap_or("unknown")).or_default() += 1; }
    crate::log::emulation(if report.unreadable || report.truncated { "WARN" } else { "INFO" }, "import", "scan",
        format_args!("root={root:?} visited={} matched={found:?} rejected={rejected:?} excluded_folders={} update_dlc_folders={} reparse_entries={} empty_or_metadata={} truncated={} unreadable={} cancelled={}",
            report.counts.visited, report.skipped_folders, report.add_on_folders, report.skipped_entries, report.unwatched, report.truncated,
            report.unreadable, cancelled.load(Ordering::Acquire)));
    CatalogRoot { games, cache, visited: report.counts.visited, reused: report.counts.reused,
        truncated: report.truncated, unreadable: report.unreadable }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arcade_system_sets_are_exact_and_scoped_to_the_emulator() {
        for sets in [arcade_sets::MAME, arcade_sets::FBNEO] {
            assert!(sets.windows(2).all(|pair| pair[0] < pair[1]));
        }
        let is_set = |name: &str, id| {
            let path = Path::new(name);
            arcade_system_set(path, &extension(path), id)
        };
        for file in ["NEOGEO.ZIP", "skns.zip", "pgm.7z", "decocass.zip", "ym2608.zip"] {
            assert!(is_set(file, "arcade") && is_set(file, "fbneo"));
            assert!(!is_set(file, "dos"));
        }
        for file in ["cpzn1.zip", "taitofx1.zip", "qsound.zip", "qsound_hle.zip"] {
            assert!(is_set(file, "arcade"), "{file}");
        }
        for file in ["neocdz.zip", "psx.7z", "system22.zip"] {
            assert!(!is_set(file, "arcade") && is_set(file, "fbneo"));
        }
        for file in ["mslug3h.zip", "sf2.zip", "sf2ce.zip", "sf2j.zip", "kof98a.zip", "gridlee.zip",
            "neogeocup.zip", "neogeo (Japan).zip", "pgm_2.zip", "pgm.zip.bak", "Neo-Geo.zip", "qsound.3.zip"] {
            assert!(!is_set(file, "arcade") && !is_set(file, "fbneo"), "{file}");
        }
    }

    #[test]
    fn arcade_system_set_exclusion_keeps_signatures_and_other_platforms() {
        let path = Path::new("roms/pgm.zip");
        let arcade = console_by_id("arcade");
        let fbneo = console_by_id("fbneo");
        for named in [arcade, fbneo] {
            assert!(classify_file(path, "zip", named, None).is_none());
            let signed = classify_file(path, "zip", named, Some("gba")).unwrap();
            assert_eq!(signed.platform, Some("gba"));
        }
        let dos = console_by_id("dos").unwrap();
        assert_eq!(classify_file(path, "zip", Some(dos), None).unwrap().platform, Some("dos"));
        assert!(classify_file(Path::new("roms/pgm.7z"), "7z", None, None).is_none());
        let mut loose = classify_file(path, "zip", None, None).unwrap();
        assert_eq!(loose.platform, None);
        assert!(loose.candidates.contains(&"dos"));
        assert!(!loose.candidates.contains(&"arcade") && !loose.candidates.contains(&"fbneo"));
        loose.select_for_folder(fbneo.unwrap(), Path::new("roms"));
        assert_eq!(loose.platform, None);
        loose.select_for_folder(dos, Path::new("roms"));
        assert_eq!(loose.platform, Some("dos"));
    }

    #[test]
    fn emudeck_arcade_folders_keep_distinct_presets() {
        for (folder, id, preset) in [("arcade", "arcade", "mame"), ("mame", "arcade", "mame"),
            ("fbneo", "fbneo", "retroarch"), ("FinalBurn Neo", "fbneo", "retroarch")] {
            let console = console_by_alias(folder).unwrap();
            assert_eq!(console.id, id);
            assert_eq!(profile_preset(console), Some(preset));
        }
        for folder in ["neogeo", "neogeocd", "Neo Geo Pocket", "cps1", "cps2", "cps3", "fba"] {
            assert_ne!(console_by_alias(folder).map(|c| c.id), Some("fbneo"));
        }
    }

    #[test]
    fn chosen_folder_only_assigns_compatible_direct_children_without_signatures() {
        let root = std::env::temp_dir().join("aster-folder-choice");
        let target = console_by_id("fbneo").unwrap();
        for (file, signature, expected) in [
            ("1942.zip", None, Some("fbneo")),
            ("nested/1942.zip", None, None),
            ("Sonic.chd", None, None),
            ("signed.zip", Some("gba"), Some("gba")),
        ] {
            let path = root.join(file);
            let mut item = classify_file(&path, &extension(&path), None, signature).unwrap();
            item.select_for_folder(target, &root);
            assert_eq!(item.platform, expected, "{file}");
        }
    }

    #[test]
    fn shared_formats_use_the_folder_and_the_matching_core() {
        let root = std::env::temp_dir().join(format!("aster-folder-cores-{}", std::process::id()));
        for (folder, file, system, preset) in [
            ("fbneo", "1942.zip", "fbneo", "retroarch"),
            ("mame", "1942.zip", "arcade", "mame"),
            ("pc", "Red Baron.zip", "dos", "retroarch"),
            ("dos", "Dune.dosz", "dos", "retroarch"),
            ("scummvm", "Monkey Island.scummvm", "scummvm", "retroarch"),
            ("segacd", "Sonic.chd", "sega-cd", "retroarch"),
            ("megacd", "Sonic.chd", "sega-cd", "retroarch"),
        ] {
            let dir = root.join(folder);
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join(file);
            fs::write(&path, b"monkey\n").unwrap();
            let (guided, truncated) = scan(&dir, false);
            assert!(!truncated);
            let direct = inspect_file(path.to_str().unwrap(), None).unwrap().platform.unwrap();
            assert_eq!((direct.platform, direct.preset), (system, preset), "{folder}");
            assert_eq!(guided.len(), 1, "{folder}");
            assert_eq!(guided[0].paths, direct.paths);
            if preset == "retroarch" {
                assert!(direct.retroarch_core.is_some());
            }
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn signed_ps3_iso_uses_the_same_profile_in_both_pick_paths() {
        let root = std::env::temp_dir().join(format!("aster-guided-ps3-iso-{}", std::process::id()));
        let root = root.join("xbox");
        fs::create_dir_all(&root).unwrap();
        let signed_path = root.join("Demo (Europe).ISO");
        let incomplete = root.join("Incomplete.iso");
        let mut bytes = vec![0; 24 * 2048];
        bytes[16 * 2048..16 * 2048 + 7].copy_from_slice(b"\x01CD001\x01");
        fs::write(&incomplete, &bytes).unwrap();
        bytes[2048..2060].copy_from_slice(b"PlayStation3");
        fs::write(&signed_path, &bytes).unwrap();

        assert!(ps3_iso(&incomplete).is_none());
        let result = inspect_file(signed_path.to_str().unwrap(), None).unwrap();
        let direct = result.platform.unwrap();
        let (guided, truncated) = scan(&root, false);
        assert!(!truncated);
        assert_eq!(direct.platform, "ps3");
        assert_eq!(result.game.name, "Demo");
        let ps3 = guided.iter().find(|row| row.platform == "ps3").unwrap();
        assert_eq!(ps3.preset, "rpcs3");
        assert_eq!(ps3.paths, direct.paths);

        fs::remove_file(signed_path).unwrap();
        fs::remove_file(incomplete).unwrap();
        fs::remove_dir(&root).unwrap();
        fs::remove_dir(root.parent().unwrap()).unwrap();
    }

    #[test]
    fn update_and_dlc_folders_are_not_more_copies_of_the_game() {
        let root = std::env::temp_dir().join(format!("aster-switch-add-ons-{}", std::process::id()));
        let game = root.join("switch").join("Astral Chain");
        let add_ons = ["DLC", "Updates", "update", "dlcs", "Patch", "PATCHES"];
        for folder in add_ons {
            fs::create_dir_all(game.join(folder)).unwrap();
            fs::write(game.join(folder).join("Astral Chain [0100000000000800][v65536].nsp"), b"fixture").unwrap();
        }
        // Only the exact names are left out: a game may well be called «Patch Quest».
        let named = root.join("switch").join("Patch Quest");
        fs::create_dir_all(&named).unwrap();
        fs::write(named.join("Patch Quest.nsp"), b"fixture").unwrap();
        fs::write(game.join("Astral Chain [0100000000000000][v0].nsp"), b"fixture").unwrap();
        let (guided, _) = scan(&root, false);
        let catalog = scan_catalog_root(&root, None, None, &AtomicBool::new(false), &mut |_, _| {});
        fs::remove_dir_all(&root).unwrap();

        for folder in add_ons { assert!(add_on_folder(&game.join(folder)), "{folder}"); }
        assert!(!add_on_folder(&named) && !add_on_folder(&game));
        let switch = guided.iter().find(|row| row.platform == "switch").unwrap();
        assert_eq!(switch.count, 2);
        assert_eq!(catalog.games.len(), 2);
        assert!(catalog.games.iter().all(|game| !game.path().contains("[v65536]")));
    }

    #[test]
    fn switch_games_are_imported_for_eden_and_loose_nca_pieces_are_not() {
        // Andrea: 43 Switch games were found, selected and then left out because no emulator took them.
        let root = std::env::temp_dir().join(format!("aster-switch-eden-{}", std::process::id()));
        let console = root.join("switch");
        fs::create_dir_all(&console).unwrap();
        let switch2 = root.join("switch2");
        fs::create_dir(&switch2).unwrap();
        let unsupported = switch2.join("Test package.nsp");
        fs::write(&unsupported, b"fixture").unwrap();
        for name in ["Astral Chain.nsp", "Donkey Kong Country Returns HD.xci", "piece.nca"] {
            fs::write(console.join(name), b"fixture").unwrap();
        }
        let direct = inspect_file(console.join("Astral Chain.nsp").to_str().unwrap(), Some("switch")).unwrap();
        let (guided, _) = scan(&root, false);
        let catalog = scan_catalog_root(&root, None, None, &AtomicBool::new(false), &mut |_, _| {});
        assert!(inspect_file(unsupported.to_str().unwrap(), Some("switch")).is_err());
        fs::remove_file(unsupported).unwrap();
        fs::remove_dir(switch2).unwrap();
        for name in ["Astral Chain.nsp", "Donkey Kong Country Returns HD.xci", "piece.nca"] {
            fs::remove_file(console.join(name)).unwrap();
        }
        fs::remove_dir(&console).unwrap();
        fs::remove_dir(&root).unwrap();

        let platform = direct.platform.expect("a Switch game has an emulator to import it");
        assert_eq!((platform.platform, platform.preset), ("switch", "eden"));
        let switch = guided.iter().find(|row| row.platform == "switch").unwrap();
        assert_eq!(switch.preset, "eden");
        assert_eq!(switch.count, 2);
        assert!(switch.paths.iter().all(|path| !path.ends_with(".nca")));
        assert_eq!(catalog.games.len(), 2);
        assert!(catalog.games.iter().all(|game| !game.path().ends_with(".nca")));
    }

    #[test]
    fn switch_scan_skips_verified_romfs_and_keeps_standalone_bins() {
        let root = std::env::temp_dir().join(format!("aster-switch-romfs-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let console = root.join("switch");
        let game = console.join("Extracted game");
        let exefs = game.join("exefs");
        let romfs = game.join("romfs");
        fs::create_dir_all(&exefs).unwrap();
        fs::create_dir_all(&romfs).unwrap();
        fs::write(exefs.join("main"), b"fixture").unwrap();
        fs::write(romfs.join("data.bin"), b"fixture").unwrap();
        fs::write(console.join("Standalone.bin"), b"fixture").unwrap();
        let mut found = Vec::new();
        let report = walk(&root, false, Some(2), &AtomicBool::new(false), |entry, _, counts| {
            if let Visit::File(path, _) = entry {
                if extension(path) == "bin" {
                    found.push(path.file_name().unwrap().to_owned());
                    counts.found += 1;
                }
            }
            false
        });
        fs::remove_file(console.join("Standalone.bin")).unwrap();
        fs::remove_file(romfs.join("data.bin")).unwrap();
        fs::remove_file(exefs.join("main")).unwrap();
        for directory in [romfs, exefs, game, console, root] {
            fs::remove_dir(directory).unwrap();
        }
        assert_eq!(found, [std::ffi::OsString::from("Standalone.bin")]);
        assert!(!report.truncated);
    }

    #[test]
    fn unrecognised_games_take_the_console_of_their_folder() {
        let ps2 = console_by_alias("ps2").unwrap();
        let ps3 = console_by_alias("ps3").unwrap();
        // A PS2 CD game dumped as .cue + .bin (Rez, Marvel vs. Capcom 2).
        let rez = classify_file(Path::new("roms/ps2/Rez (USA).cue"), "cue", Some(ps2), None).unwrap();
        assert_eq!((rez.platform, rez.evidence), (Some("ps2"), Evidence::Folder));
        // An ISO with no readable PS3 header, in the PS3 folder: the folder decides, and it stays reassignable.
        let iso = classify_file(Path::new("roms/ps3/Afro Samurai (Europe).iso"), "iso", Some(ps3), None).unwrap();
        assert_eq!((iso.platform, iso.evidence), (Some("ps3"), Evidence::Folder));
        // A signature still wins over the folder, and with no named folder the game stays to assign.
        let signed = classify_file(Path::new("roms/ps3/Game.iso"), "iso", Some(ps3), Some("ps2")).unwrap();
        assert_eq!(signed.platform, Some("ps2"));
        let loose = classify_file(Path::new("games/Rez (USA).cue"), "cue", None, None).unwrap();
        assert_eq!((loose.platform, loose.evidence), (None, Evidence::Ambiguous));
    }

    #[test]
    fn switch_romfs_context_excludes_only_files_in_the_exact_folder() {
        let named = (console_by_alias("switch").unwrap(), PathBuf::from("switch"));
        assert!(switch_romfs_file(Path::new("switch/extracted/RomFS/assets/data.bin"), Some(&named)));
        assert!(!switch_romfs_file(Path::new("switch/extracted/romfs_backup/data.bin"), Some(&named)));
        assert!(!switch_romfs_file(Path::new("switch/standalone.bin"), Some(&named)));
        assert!(!switch_romfs_file(Path::new("ps3/romfs/data.bin"), Some(&named)));
        assert!(!switch_romfs_file(Path::new("switch/romfs/data.bin"), None));
    }

    #[test]
    fn chosen_folder_continues_past_automatic_limits_and_remains_cancellable() {
        let root = std::env::temp_dir().join(format!("aster-explicit-rom-scan-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut directories = Vec::new();
        let mut path = root.clone();
        for _ in 0..18 {
            path.push("more");
            fs::create_dir(&path).unwrap();
            directories.push(path.clone());
        }
        let shallow = root.join("first.iso");
        let deep = path.join("last.iso");
        fs::write(&shallow, b"fixture").unwrap();
        fs::write(&deep, b"fixture").unwrap();

        let cancelled = AtomicBool::new(false);
        let mut record = |entry: Visit<'_>, _: Option<&NamedFolder>, counts: &mut ScanCounts| {
            if let Visit::File(..) = entry { counts.found += 1; }
            false
        };
        let automatic = walk(&root, false, Some(1), &cancelled, &mut record);
        let chosen = walk(&root, false, None, &cancelled, &mut record);
        let stopped = walk(&root, false, None, &cancelled, |entry, _, counts| {
            if let Visit::File(..) = entry {
                counts.found += 1;
                cancelled.store(true, Ordering::Release);
            }
            false
        });
        fs::remove_file(deep).unwrap();
        fs::remove_file(shallow).unwrap();
        for directory in directories.into_iter().rev() { fs::remove_dir(directory).unwrap(); }
        fs::remove_dir(root).unwrap();

        assert!(automatic.truncated);
        assert_eq!(automatic.counts.found, 1);
        assert!(!chosen.truncated && !chosen.unreadable);
        assert_eq!(chosen.counts.found, 2);
        assert_eq!(stopped.counts.found, 1);
    }

    #[test]
    fn the_code_of_a_game_names_it_and_its_market() {
        let titles = crate::game_titles::Titles::of_tables(
            "SLUS-00594:\n  name: \"Metal Gear Solid (Disc 1)\"\n",
            "SLUS-20336:\n  name: \"Spider-Man\"\nSLUS-20776:\n  name: \"Spider-Man 2\"\n",
            "GALE01 = Super Smash Bros. Melee\n",
        );
        let game = |name: &str, console: &str, code: &str| {
            let mut game = RomCandidate::new(String::new(), name.to_owned(), console_by_id(console), Evidence::Folder, Vec::new());
            game.serial = Some(code.to_owned());
            game.identify(&titles);
            game
        };
        let second = game("disc", "ps2", "SLUS-20776");
        assert_eq!((second.name.as_str(), second.region()), ("Spider-Man 2", Some("USA")));
        assert_eq!(second.catalog_title(), "Spider-Man 2");
        // The file's own words do not make the first game the second: the catalog is asked
        // for the game the code names, never for the one the file is named after.
        let first = game("Spider-Man 2 (Europe)", "ps2", "SLUS-20336");
        assert_eq!((first.name.as_str(), first.region()), ("Spider-Man", Some("Europe")));
        assert_eq!(first.catalog_title(), "Spider-Man");
        let disc = game("gioco", "ps1", "SLUS-00594");
        assert_eq!((disc.name.as_str(), disc.disc_number), ("Metal Gear Solid", Some(1)));
        assert_eq!(game("Super Smash Bros. Melee", "gc", "GALE01").name, "Super Smash Bros. Melee");
        // A code no table knows leaves the file's name and still gives the market.
        let unknown = game("Homebrew", "ps2", "SLES-99999");
        assert_eq!((unknown.name.as_str(), unknown.region()), ("Homebrew", Some("Europe")));
    }

    #[test]
    fn a_file_named_for_what_it_is_takes_its_folder_s_name() {
        let title = |path: &str| shelf_title(Path::new(path), &extension(Path::new(path)));
        assert_eq!(title(r"D:\Giochi\dreamcast\Shenmue\disc.gdi"), "Shenmue");
        assert_eq!(title(r"D:\Giochi\Final Fantasy VII\Disc 2.bin"), "Final Fantasy VII (Disc 2)");
        assert_eq!(title(r"D:\Giochi\wiiu\Mario Kart 8\code\Turbo.rpx"), "Mario Kart 8");
        assert_eq!(title(r"D:\Giochi\ps2\game.iso"), "game");
        assert_eq!(title(r"D:\Giochi\ps2\Disco Elysium.iso"), "Disco Elysium");
        assert_eq!(title(r"D:\Giochi\ps2\Gameboy Wars.iso"), "Gameboy Wars");
    }

    #[test]
    fn title_drops_what_dumping_tools_add_to_a_name() {
        let name = |raw: &str| clean_title(raw).0;
        // Older sets: short region codes and dump flags.
        assert_eq!(clean_title("Super Mario 64 (U) [!]"), ("Super Mario 64".to_owned(), Some("U".to_owned()), None));
        assert_eq!(name("Super_Mario_64_(U)_[!]"), "Super Mario 64");
        assert_eq!(name("Splatoon (EUR)"), "Splatoon");
        assert_eq!(name("Chrono Trigger (USA) [T+Ita1.0 Clomax]"), "Chrono Trigger");
        // Game and title ids, versions, serials.
        assert_eq!(name("Super Mario Galaxy 2 [SB4E01]"), "Super Mario Galaxy 2");
        assert_eq!(name("Super Mario Odyssey [0100000000010000][v0]"), "Super Mario Odyssey");
        assert_eq!(name("Crash Bandicoot [SCUS-94900]"), "Crash Bandicoot");
        assert_eq!(name("Ridge Racer (ULUS-10001)"), "Ridge Racer");
        // Language lists with script and country codes.
        assert_eq!(name("Animal Crossing - New Horizons (World) (En,Ja,Fr,De,Es,It,Nl,Ru,Ko,Zh-Hans,Zh-Hant)"),
            "Animal Crossing - New Horizons");
        // Where the dump came from, and what tools append without brackets.
        assert_eq!(name("New Super Mario Bros. (USA, Europe) (Rev 1) (Wii U Virtual Console)"), "New Super Mario Bros.");
        assert_eq!(name("Super Smash Bros. Melee (USA) (En,Ja) (Rev 2).nkit"), "Super Smash Bros. Melee");
        assert_eq!(name("Pokemon Ultra Sun (Europe) (En,Fr,De,Es,It) (Rev 2) Decrypted"), "Pokemon Ultra Sun");
        // A name is left alone when the word is part of it.
        assert_eq!(name("Code Decrypted"), "Code Decrypted");
        assert_eq!(name("Under_Score Game"), "Under_Score Game");
        assert_eq!(name("Game (Special Edition) [!]"), "Game (Special Edition)");
        // No-Intro notes on the cartridge, one language alone, TOSEC year and publisher.
        assert_eq!(name("Pokemon - Red Version (USA, Europe) (SGB Enhanced)"), "Pokemon - Red Version");
        assert_eq!(name("Pokemon Pinball (USA) (Rumble Version) (SGB Enhanced) (GB Compatible)"), "Pokemon Pinball");
        assert_eq!(clean_title("Tales of Phantasia (Japan) (En)"), ("Tales of Phantasia".to_owned(), Some("Japan".to_owned()), None));
        assert_eq!(name("Legend of Zelda, The (1986)(Nintendo)(US)"), "Legend of Zelda, The");
        assert_eq!(name("Sonic the Hedgehog (1991)(Sega)(PAL)[!]"), "Sonic the Hedgehog");
        // A year inside an ordinary name stays: only TOSEC chains its tags.
        assert_eq!(name("Game (1999)"), "Game (1999)");
        assert_eq!(name("Game (1999) (Special Edition)(USA)"), "Game (1999) (Special Edition)");
    }

    #[test]
    fn collection_labels_are_not_part_of_the_game_title() {
        for (raw, expected) in [
            ("01. The Legend of Zelda - A Link to the Past (USA)", "The Legend of Zelda - A Link to the Past"),
            ("100. Final Fight", "Final Fight"),
            ("[SNES] (01) - Chrono Trigger (USA)", "Chrono Trigger"),
            ("#4 – [Collection] Final Fantasy II", "Final Fantasy II"),
            ("0005 - Super Mario World", "Super Mario World"),
            ("06_Street_Fighter_II_Turbo", "Street Fighter II Turbo"),
            ("(USA) 07. 007 - GoldenEye", "007 - GoldenEye"),
            ("100_Final_Fight", "Final Fight"),
            ("12_Super_Metroid", "Super Metroid"),
            ("007_GoldenEye", "007 GoldenEye"),
            ("1080_Snowboarding", "1080 Snowboarding"),
            ("3_Ninjas_Kick_Back", "3 Ninjas Kick Back"),
            ("SNES - Chrono Trigger", "Chrono Trigger"),
            ("SLUS-12345 - Title", "Title"),
            ("PS2 - [USA] SCES-12345 Title", "Title"),
            ("03. 1942 (Japan)", "1942"),
        ] {
            let name = clean_title(raw).0;
            assert_eq!(name, expected);
            assert_eq!(clean_title(&name).0, name);
        }
        for literal in ["1942", "1080 Snowboarding", "007 GoldenEye", "3 Ninjas Kick Back", "64 in 1",
                        "2.5 Remix", "007 - Agent Under Fire", "[Prototype]", "01."] {
            assert_eq!(clean_title(literal).0, literal);
        }
        assert_eq!(clean_title("09. Game (USA) (Disc 2)"), ("Game".into(), Some("USA".into()), Some(2)));
        assert_eq!(corrected_import_title("100_Final_Fight", "100 Final Fight").as_deref(), Some("Final Fight"));
        assert_eq!(corrected_import_title("01. Game (USA)", "01. Game").as_deref(), Some("Game"));
        assert_eq!(corrected_import_title("01. Game (USA)", "01. Personal name"), None);
    }

    #[test]
    fn bilingual_titles_keep_the_region_and_do_not_rename_user_edits() {
        for raw in ["02. Chrono Trigger - クロノ・トリガー (Japan)", "Chrono Trigger (クロノ・トリガー) (Japan)",
                    "Chrono Trigger (Japan) ～ クロノ・トリガー", "Chrono Trigger（クロノ・トリガー） (Japan)",
                    "Chrono Trigger クロノトリガー (Japan)", "Chrono_Trigger_クロノトリガー_(Japan)"] {
            assert_eq!(clean_title(raw), ("Chrono Trigger".into(), Some("Japan".into()), None));
        }
        assert_eq!(clean_title("Final Fantasy VII - ファイナルファンタジーVII (Disc 2)").2, Some(2));
        for raw in ["ドラゴンクエスト", "007 黄金銃を持つ男", "Jリーグ", "Chrono (クロノ) Remastered", "Gears 5", "Ōkami"] {
            assert_eq!(clean_title(raw).0, raw);
        }
        let raw = "01. EarthBound (マザー2)";
        assert_eq!(corrected_import_title(raw, "EarthBound (マザー2)").as_deref(), Some("EarthBound"));
        assert!(corrected_import_title(raw, "My EarthBound").is_none());
    }

    #[test]
    fn bilingual_edition_follows_the_alternate_title() {
        for (raw, expected) in [
            ("Chrono Trigger - クロノ・トリガー (Special Edition) (Japan)", "Chrono Trigger (Special Edition)"),
            ("EarthBound (マザー2) (Director’s Cut) (Japan)", "EarthBound (Director’s Cut)"),
            ("Devil May Cry 3 (デビル メイ クライ3) (Japan) (Special Edition)", "Devil May Cry 3 (Special Edition)"),
            ("Game - ゲーム (Édition spéciale) (Bonus) (Japan)", "Game (Édition spéciale) (Bonus)"),
            ("Game (Special Edition) - ゲーム (Japan)", "Game (Special Edition)"),
            ("Game - 物語 (Japan)", "Game"),
        ] {
            assert_eq!(clean_title(raw), (expected.into(), Some("Japan".into()), None), "{raw}");
        }
        let raw = "Game - ゲーム (Disc 2) (Deluxe Edition)";
        assert_eq!(clean_title(raw), ("Game (Deluxe Edition)".into(), None, Some(2)));
        assert_eq!(corrected_import_title(raw, "My Game"), None);
    }

    #[test]
    fn unrelated_scripts_and_literal_subtitles_keep_their_names() {
        for raw in ["Game - 中文標題", "Game - 한국어", "Game - Версия", "Game - العربية",
                    "Game (物語)", "Game (ゲーム) Remastered", "Game (Édition spéciale)"] {
            assert_eq!(clean_title(raw).0, raw);
        }
        assert_eq!(clean_title("Game - 中文標題 (China)").0, "Game - 中文標題");
    }

    #[test]
    fn title_keeps_literal_parentheses_and_tracks_region_and_disc_order() {
        assert_eq!(clean_title("Musica (Live) (Italy) (Disc 12) (Rev 2)"),
            ("Musica (Live)".to_owned(), Some("Italy".to_owned()), Some(12)));
        assert_eq!(clean_title("Sen (Édition spéciale)"),
            ("Sen (Édition spéciale)".to_owned(), None, None));
        assert_eq!(clean_title("Aster (USA, Europe) (Rev 3)"),
            ("Aster".to_owned(), Some("USA, Europe".to_owned()), None));
        assert_eq!(clean_title("The Quest 2 (Director’s Cut) (BLES-01234) [Update Data v1.2]"),
            ("The Quest 2 (Director’s Cut)".to_owned(), None, None));
        assert_eq!(clean_title("Episode 3 (Version Zero) (Update Day)"),
            ("Episode 3 (Version Zero) (Update Day)".to_owned(), None, None));
        assert_eq!(clean_title("Afro Samurai (Europe) (En,Fr,Es,It)"),
            ("Afro Samurai".to_owned(), Some("Europe".to_owned()), None));
        assert_eq!(clean_title("Game (Go, Stop)"), ("Game (Go, Stop)".to_owned(), None, None));
        assert_eq!(clean_title("Devil May Cry 2 (USA) (Disc 1) (Dante)"),
            ("Devil May Cry 2".to_owned(), Some("USA".to_owned()), Some(1)));
        assert_eq!(clean_title("Devil May Cry 2 (USA) (Disc 2) (Lucia)"),
            ("Devil May Cry 2".to_owned(), Some("USA".to_owned()), Some(2)));
        assert_eq!(clean_title("Devil May Cry 3 - Dante's Awakening (USA) (En,Ja) (Special Edition)"),
            ("Devil May Cry 3 - Dante's Awakening (Special Edition)".to_owned(), Some("USA".to_owned()), None));
        assert_eq!(clean_title("Game (USA) (Disc 1) (Director’s Cut)"),
            ("Game (Director’s Cut)".to_owned(), Some("USA".to_owned()), Some(1)));
        assert_eq!(clean_title("Game (Dante)"), ("Game (Dante)".to_owned(), None, None));
    }
}
