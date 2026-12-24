//! HD texture packs for emulated games. The packs are the ones kept on archive.org, one archive
//! a game with the game's serial in its name; Aster finds the one for the game's own serial,
//! downloads it at the player's request and puts it where the emulator looks for replacements.
//! PlayStation 2 on PCSX2 is the system served: its packs are the ones whose layout is known.

use super::{emulated_title, emulator_ini, game_profile, imported_emulation_title, managed_binary_running, pcsx2_video, saved_profiles};
use super::rom_discovery::plain_path;
use crate::failure::{Code, Failure};
use crate::store::AppState;
use serde::{Deserialize, Serialize};
use sha1::Digest;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
#[cfg(test)]
use std::time::SystemTime;
use tauri::{AppHandle, Emitter, Manager};

#[path = "ppsspp_textures.rs"]
mod ppsspp;
#[path = "dolphin_textures.rs"]
mod dolphin;
#[path = "duckstation_textures.rs"]
mod duckstation;
#[path = "azahar_textures.rs"]
mod azahar;
#[cfg(windows)]
#[path = "texture_rar.rs"]
mod texture_rar;
#[cfg(windows)]
#[path = "dolphin_zip.rs"]
mod dolphin_zip;
#[path = "game_enhancements.rs"]
pub(crate) mod game_enhancements;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Emulator {
    Pcsx2,
    Ppsspp,
    /// GameCube and Wii: its packs come from Aster's own catalogue (dolphin_textures.rs).
    Dolphin,
    /// PlayStation: its packs come from Aster's own catalogue too (duckstation_textures.rs).
    DuckStation,
    Azahar,
}

impl Emulator {
    /// Packs Aster keeps in a catalogue of its own instead of reading an archive.org item's list.
    fn catalogue(self) -> Option<Index> {
        match self {
            Self::Dolphin => Some(dolphin::index()),
            Self::DuckStation => Some(duckstation::index()),
            Self::Azahar => Some(azahar::index()),
            Self::Pcsx2 | Self::Ppsspp => None,
        }
    }

    /// The game's folder is the pack itself, placed whole, with Aster's marker beside it.
    fn whole_folder(self) -> bool { matches!(self, Self::Dolphin | Self::DuckStation | Self::Azahar) }

    /// The archive.org item of the packs; for Dolphin, the name its installed packs are remembered under.
    fn archive(self) -> &'static str {
        match self {
            Self::Pcsx2 => "pcsx2-hd-texture-packs",
            Self::Ppsspp => "ppsspp-hd-texture-packs",
            Self::Dolphin => "dolphin-texture-catalog",
            Self::DuckStation => "duckstation-texture-catalog",
            Self::Azahar => "azahar-texture-catalog",
        }
    }

    fn serial(self, tag: &str) -> Option<String> {
        let value = tag.trim();
        let code = match self {
            Self::Dolphin | Self::DuckStation | Self::Azahar => return None,
            Self::Pcsx2 => {
                if value.as_bytes().get(4) != Some(&b'-') { return None; }
                value.replacen('-', "", 1)
            }
            Self::Ppsspp => value.replacen('-', "", 1),
        };
        let bytes = code.as_bytes();
        if bytes.len() != 9 || !bytes[..4].iter().all(u8::is_ascii_uppercase)
            || !bytes[4..].iter().all(u8::is_ascii_digit) { return None; }
        Some(match self {
            Self::Pcsx2 => value.to_owned(),
            Self::Ppsspp | Self::Dolphin | Self::DuckStation | Self::Azahar => code,
        })
    }
}
const INDEX_AGE: Duration = Duration::from_secs(24 * 3600);
const MAX_INDEX: usize = 8 * 1024 * 1024;
const MARKER: &str = ".aster-texture-pack.json";
const WORK: &str = ".aster-download";
const UNAVAILABLE: &str = "The Texture Pack list is unavailable";
const UNREACHABLE: &str = "Cannot reach the Texture Pack server. If you use a VPN, try turning it off.";
const FILE_UNAVAILABLE: &str = "This Texture Pack is unavailable on the server";
const THROTTLED: &str = "The Texture Pack server is busy. Try again later.";
const INTERRUPTED: &str = "The Texture Pack download was interrupted. Try again.";
const CANCELLED: &str = "The Texture Pack download was cancelled";
const DAMAGED: &str = "The downloaded Texture Pack is damaged";
const UNREADABLE: &str = "Could not open the Texture Pack";
const BUSY: &str = "Another Texture Pack is being installed";
const RUNNING: &str = "Close the emulator before changing its textures";

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
struct Pack {
    name: String,
    size: u64,
    sha1: String,
    /// The archive.org item the file is in, where it is not the emulator's own (Dolphin's catalogue),
    /// or the folder on the 4K packs' own server (`https://download.henrikomagnifico.dev/TP_4K`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Pcsx2Marker {
    #[serde(flatten)]
    pack: Pack,
    #[serde(default)]
    fingerprint: Option<String>,
}

/// `SLUS-20751` from `007 Everything or Nothing (USA) [SLUS-20751] HD Remaster.rar`.
fn pack_serial(name: &str, emulator: Emulator) -> Option<String> {
    name.split('[').skip(1).filter_map(|rest| rest.split_once(']'))
        .find_map(|(tag, _)| emulator.serial(tag))
}

/// Every pack kept for each serial, the larger (the fuller one) first: the player may choose another.
type Index = HashMap<String, Vec<Pack>>;

/// The packs of the item, by serial.
fn parse_index(item: &serde_json::Value, emulator: Emulator) -> Index {
    let mut packs = Index::new();
    for file in item.get("files").and_then(serde_json::Value::as_array).into_iter().flatten() {
        let text = |key: &str| file.get(key).and_then(serde_json::Value::as_str);
        let (Some(name), Some(size), Some(sha1)) = (text("name"), text("size").and_then(|size| size.parse::<u64>().ok()), text("sha1")) else { continue; };
        if !name.to_ascii_lowercase().ends_with(".rar") || name.len() > 240 || name.contains(['\\', ':']) || name.split('/').any(|part| part == ".." || part.is_empty())
            || size == 0 || sha1.len() != 40 || !sha1.bytes().all(|byte| byte.is_ascii_hexdigit()) { continue; }
        let Some(serial) = pack_serial(name, emulator) else { continue; };
        let list = packs.entry(serial).or_default();
        if list.iter().any(|kept| kept.name == name) { continue; }
        list.push(Pack { name: name.to_owned(), size, sha1: sha1.to_ascii_lowercase(), item: None });
    }
    for list in packs.values_mut() { list.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name))); }
    packs
}

/// What the player reads for a pack: its file name without the archive's extension.
fn display_name(name: &str) -> String {
    if let Some(label) = dolphin::label(name).or_else(|| duckstation::label(name)).or_else(|| azahar::label(name)) { return label.to_owned(); }
    let file = name.rsplit('/').next().unwrap_or(name);
    file.strip_suffix(".rar").or_else(|| file.strip_suffix(".RAR")).unwrap_or(file).trim().to_owned()
}

/// The names of the packs Aster installed, kept beside its lists, so the emulator's folders hold only the pack.
fn names_file() -> PathBuf {
    crate::paths::get().cache().join("emulation").join("enhancements").join("installed-names.json")
}

fn name_key(target: &Target) -> String { format!("{}/{}", target.emulator.archive(), target.serial) }

fn installed_name(target: &Target) -> Option<String> {
    if target.emulator == Emulator::Ppsspp {
        if let Some(name) = ppsspp::installed_name(&target.textures.join(&target.serial)) { return Some(name); }
    } else if let Some(name) = pcsx2_marker_name(target) {
        // The on-disk marker belongs to this exact emulator profile and is committed
        // before the optional display-name cache, which can still name an older pack.
        return Some(name);
    }
    let names: HashMap<String, String> = serde_json::from_slice(&fs::read(names_file()).ok()?).ok()?;
    names.get(&name_key(target)).cloned()
}

fn remember_name(target: &Target, name: Option<&str>) {
    let path = names_file();
    let mut names: HashMap<String, String> = fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    match name {
        Some(name) => { names.insert(name_key(target), name.to_owned()); }
        None => { names.remove(&name_key(target)); }
    }
    if let (Some(dir), Ok(text)) = (path.parent(), serde_json::to_vec(&names)) {
        let _ = fs::create_dir_all(dir).and_then(|_| fs::write(&path, text));
    }
}

fn client(gamebanana: bool) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("Aster/", env!("CARGO_PKG_VERSION"), " (texture packs)"))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            let allowed = attempt.previous().len() < 6 && attempt.url().scheme() == "https"
                && attempt.url().port_or_known_default() == Some(443)
                && attempt.url().host_str().is_some_and(|host| {
                    if gamebanana { azahar::download_host(host) }
                    else { host == "archive.org" || host.ends_with(".archive.org") || host == dolphin::DIRECT_HOST }
                });
            if allowed { attempt.follow() } else { attempt.stop() }
        }))
        .connect_timeout(Duration::from_secs(10)).build().map_err(|_| UNREACHABLE.to_owned())
}

fn index_file(emulator: Emulator) -> PathBuf {
    crate::paths::get().cache().join("emulation").join("enhancements").join(format!("{}-all.json", emulator.archive()))
}

fn saved_index(emulator: Emulator, fresh_only: bool) -> Option<Index> {
    let path = index_file(emulator);
    if fresh_only && fs::metadata(&path).ok()?.modified().ok()?.elapsed().ok()? > INDEX_AGE { return None; }
    let packs: Index = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (!packs.is_empty()).then_some(packs)
}

async fn index(emulator: Emulator) -> Result<Index, String> {
    if let Some(packs) = emulator.catalogue() { return Ok(packs); }
    if let Some(packs) = saved_index(emulator, true) { return Ok(packs); }
    // Both the game details and the library can ask for the same index on wake.
    // Serialize the refresh and atomic file replacement per catalogue.
    static PS2: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    static PSP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _refresh = if emulator == Emulator::Pcsx2 { PS2.lock().await } else { PSP.lock().await };
    if let Some(packs) = saved_index(emulator, true) { return Ok(packs); }
    let fetched = async {
        let mut response = client(false).ok()?.get(format!("https://archive.org/metadata/{}", emulator.archive()))
            .timeout(Duration::from_secs(25)).send().await.ok().filter(|response| response.status().is_success())?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if bytes.len() + chunk.len() > MAX_INDEX { return None; }
            bytes.extend_from_slice(&chunk);
        }
        let packs = parse_index(&serde_json::from_slice(&bytes).ok()?, emulator);
        (!packs.is_empty()).then_some(packs)
    }.await;
    match fetched {
        Some(packs) => {
            let path = index_file(emulator);
            if let Some(dir) = path.parent() {
                if fs::create_dir_all(dir).is_ok() { crate::store::write_json(&path, &packs); }
            }
            Ok(packs)
        }
        // A list read earlier is better than none when archive.org cannot be reached.
        None => {
            let cached = saved_index(emulator, false);
            crate::log::warn(&format!("textures: catalogue {} unreachable, cached={}", emulator.archive(), cached.is_some()));
            cached.ok_or_else(|| UNAVAILABLE.to_owned())
        }
    }
}

struct Target {
    emulator: Emulator,
    rom: PathBuf,
    serial: String,
    binary: PathBuf,
    root: PathBuf,
    textures: PathBuf,
}

enum Subject {
    /// The game's emulator has no packs Aster can install.
    Unsupported,
    /// PCSX2, but the image gave no serial (a compressed image, a homebrew disc).
    Unidentified,
    Game(Target),
}

struct RpcPatchTarget { rom: PathBuf, binary: PathBuf, root: PathBuf }

/// The title Cemu files a game's profile under.
pub(crate) fn cemu_title(rom: &Path) -> Option<String> { game_enhancements::cemu_graphics::title(rom) }

fn cemu_improvement_target(app: &AppHandle, id: &str) -> Option<game_enhancements::cemu_graphics::Game> {
    let state = app.state::<AppState>();
    let user = state.user.lock().ok()?;
    let game = emulated_title(&user, id)?;
    let profiles = saved_profiles(&user.settings);
    let profile = game_profile(game, &profiles)?;
    if profile.preset != "cemu" { return None; }
    let rom = PathBuf::from(game.rom_path.as_ref()?);
    let binary = PathBuf::from(&profile.executable);
    let root = super::managed_emulator_root(&binary, "cemu", "Cemu.exe")?.join("portable");
    if !root.is_dir() || !ppsspp::safe_path(&root) { return None; }
    let mut args = profile.launch_arguments(&rom);
    let extra = crate::launch_arguments::parse(crate::launch_arguments::configured_text(&user.settings, id)).ok()?;
    args.extend(extra.into_iter().map(|arg| arg.into_string().ok()).collect::<Option<Vec<_>>>()?);
    let mut games = args.iter().enumerate().filter(|(_, arg)| matches!(arg.as_str(), "-g" | "--game"));
    let (index, _) = games.next()?;
    if games.next().is_some() || Path::new(args.get(index + 1)?) != rom
        || args.iter().any(|arg| matches!(arg.split('=').next(), Some("--title-id" | "--mlc" | "--config")) || arg.starts_with("--game=")) {
        return None;
    }
    Some(game_enhancements::cemu_graphics::Game { binary, root, rom })
}

fn eden_improvement_target(app: &AppHandle, id: &str) -> Option<(PathBuf, PathBuf)> {
    let state = app.state::<AppState>();
    let user = state.user.lock().ok()?;
    let game = emulated_title(&user, id)?;
    let profiles = saved_profiles(&user.settings);
    let profile = game_profile(game, &profiles)?;
    if profile.preset != "eden" { return None; }
    let rom = PathBuf::from(game.rom_path.as_ref()?);
    let binary = PathBuf::from(&profile.executable);
    if !super::managed_emulator(&binary, "eden", "eden.exe", ".aster-package") { return None; }
    let mut launch = profile.launch_arguments(&rom);
    let extra = crate::launch_arguments::parse(crate::launch_arguments::configured_text(&user.settings, id)).ok()?;
    launch.extend(extra.into_iter().map(|arg| arg.into_string().ok()).collect::<Option<Vec<_>>>()?);
    super::eden_game_improvements::direct_launch(&launch, &rom).then_some((binary, rom))
}

fn xenia_patch_target(app: &AppHandle, id: &str) -> Option<RpcPatchTarget> {
    let state = app.state::<AppState>();
    let user = state.user.lock().ok()?;
    let game = emulated_title(&user, id)?;
    let profiles = saved_profiles(&user.settings);
    let profile = game_profile(game, &profiles)?;
    if profile.preset != "xenia" { return None; }
    let rom = PathBuf::from(game.rom_path.as_ref()?);
    let binary = PathBuf::from(&profile.executable);
    if !super::managed_emulator(&binary, "xenia", "xenia_canary.exe", ".aster-package") { return None; }
    let launch = profile.launch_arguments(&rom);
    let extra = crate::launch_arguments::parse(crate::launch_arguments::configured_text(&user.settings, id)).ok()?;
    let arguments = launch.iter().map(String::as_str).chain(extra.iter().filter_map(|arg| arg.to_str()));
    if super::xenia_config_from_cli(arguments.clone()) || arguments.take_while(|arg| *arg != "--")
        .any(|arg| matches!(arg.split('=').next(), Some("--launch_module" | "--content_root" | "--apply_patches"))) {
        return None;
    }
    let root = binary.parent()?.to_owned();
    Some(RpcPatchTarget { rom, binary, root })
}

fn rpc_patch_target(app: &AppHandle, id: &str) -> Option<RpcPatchTarget> {
    let state = app.state::<AppState>();
    let user = state.user.lock().ok()?;
    let game = emulated_title(&user, id)?;
    let profiles = saved_profiles(&user.settings);
    let profile = game_profile(game, &profiles)?;
    if profile.preset != "rpcs3" { return None; }
    let rom = PathBuf::from(game.rom_path.as_ref()?);
    let binary = PathBuf::from(&profile.executable);
    if !super::managed_emulator(&binary, "rpcs3", "rpcs3.exe", ".aster-package") {
        return None;
    }
    let launch = profile.launch_arguments(&rom);
    let extra = crate::launch_arguments::parse(crate::launch_arguments::configured_text(&user.settings, id)).ok()?;
    if launch.iter().map(String::as_str).chain(extra.iter().filter_map(|arg| arg.to_str()))
        .any(|arg| matches!(arg.split('=').next(), Some("--config" | "--vfs"))) {
        return None;
    }
    let root = super::portable_rpcs3_root(&binary)?;
    Some(RpcPatchTarget { rom, binary, root })
}

fn pcsx2_root(binary: &Path, documents: Option<&Path>) -> Option<PathBuf> {
    if let Some(root) = pcsx2_video::managed(binary) { return Some(root); }
    let beside = binary.parent()?;
    if beside.join("portable.ini").is_file() || beside.join("portable.txt").is_file() { return Some(beside.to_owned()); }
    documents.map(|documents| documents.join("PCSX2")).filter(|root| root.is_dir())
}

fn textures_folder(root: &Path) -> PathBuf {
    let chosen = fs::read_to_string(root.join("inis").join("PCSX2.ini")).ok()
        .and_then(|text| emulator_ini::value(&text, "Folders", "Textures").map(str::trim).filter(|value| !value.is_empty()).map(PathBuf::from));
    match chosen {
        Some(path) if path.is_absolute() => path,
        Some(path) => root.join(path),
        None => root.join("textures"),
    }
}

fn subject(app: &AppHandle, id: &str) -> Result<Subject, String> {
    subject_for(app, id, false)
}

fn subject_for(app: &AppHandle, id: &str, needs_native_configuration: bool) -> Result<Subject, String> {
    let (rom, binary, emulator, portable) = {
        let state = app.state::<AppState>();
        let user = state.user.lock().unwrap();
        let game = emulated_title(&user, id).ok_or("Game not found")?;
        let profiles = saved_profiles(&user.settings);
        let Some(profile) = game_profile(game, &profiles) else { return Ok(Subject::Unsupported); };
        let rom = PathBuf::from(game.rom_path.clone().unwrap_or_default());
        let binary = PathBuf::from(&profile.executable);
        let (emulator, portable) = match profile.preset.as_str() {
            "pcsx2" => {
                if needs_native_configuration {
                    let configured = crate::launch_arguments::configured_text(&user.settings, id);
                    let Ok(extra) = crate::launch_arguments::parse(configured) else { return Ok(Subject::Unsupported); };
                    let launch = profile.launch_arguments(&rom);
                    let mut arguments = launch.iter().map(String::as_str).take_while(|arg| *arg != "--")
                        .chain(extra.iter().filter_map(|arg| arg.to_str())).take_while(|arg| *arg != "--");
                    // These options change or skip the executable identity used for the patch CRC.
                    if arguments.any(|arg| matches!(arg.split('=').next(), Some("-testconfig" | "-bios" | "-elf" | "-disc"))) {
                        return Ok(Subject::Unsupported);
                    }
                }
                (Emulator::Pcsx2, None)
            },
            "ppsspp" => {
                let configured = crate::launch_arguments::configured_text(&user.settings, id);
                let Ok(extra) = crate::launch_arguments::parse(configured) else { return Ok(Subject::Unsupported); };
                let launch = profile.launch_arguments(&rom);
                let arguments = launch.iter().map(String::as_str).chain(extra.iter().filter_map(|arg| arg.to_str()));
                let root = super::ppsspp_video::managed(&binary, arguments);
                (Emulator::Ppsspp, root)
            }
            // Only the portable Dolphin Aster manages, and only when no launch argument sends it to another user folder.
            "dolphin" => {
                let configured = crate::launch_arguments::configured_text(&user.settings, id);
                let Ok(extra) = crate::launch_arguments::parse(configured) else { return Ok(Subject::Unsupported); };
                let launch = profile.launch_arguments(&rom);
                let arguments = launch.iter().map(String::as_str).take_while(|arg| *arg != "--")
                    .chain(extra.iter().filter_map(|arg| arg.to_str())).take_while(|arg| *arg != "--");
                if !super::managed_emulator(&binary, "dolphin", "Dolphin.exe", "portable.txt") || super::dolphin_uses_explicit_profile(arguments) {
                    return Ok(Subject::Unsupported);
                }
                (Emulator::Dolphin, None)
            }
            // Only the portable DuckStation Aster manages: its folder holds the settings and the textures.
            "duckstation" => {
                let Some(root) = super::duckstation_video::managed(&binary) else { return Ok(Subject::Unsupported); };
                (Emulator::DuckStation, Some(root))
            }
            "azahar" => {
                let Some(user) = super::azahar_video::managed(&binary) else { return Ok(Subject::Unsupported); };
                (Emulator::Azahar, Some(user))
            }
            _ => return Ok(Subject::Unsupported),
        };
        (rom, binary, emulator, portable)
    };
    let (root, textures, serial) = match emulator {
        Emulator::Pcsx2 => {
            let documents = app.path().document_dir().ok();
            let Some(root) = pcsx2_root(&binary, documents.as_deref()).filter(|root| root.is_dir() && plain_path(root)) else {
                return Ok(Subject::Unsupported);
            };
            let extension = rom.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
            let serial = crate::rom_signatures::game_code(&rom, &extension, "ps2");
            let textures = textures_folder(&root);
            (root, textures, serial)
        }
        Emulator::Ppsspp => {
            let Some(root) = portable else { return Ok(Subject::Unsupported); };
            let textures = root.join("memstick/PSP/TEXTURES");
            if !ppsspp::safe_path(&textures) { return Ok(Subject::Unsupported); }
            let serial = crate::rom_signatures::verified_psp_disc_id(&rom);
            (root, textures, serial)
        }
        Emulator::Dolphin => {
            let Some(root) = dolphin::user_root(&binary) else { return Ok(Subject::Unsupported); };
            let textures = dolphin::textures(&root);
            if !ppsspp::safe_path(&textures) { return Ok(Subject::Unsupported); }
            let extension = rom.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
            // GameCube and Wii discs carry the same header: the platform name only picks the reader.
            let serial = crate::rom_signatures::game_code(&rom, &extension, "gc").map(|id| dolphin::key(&id));
            (root, textures, serial)
        }
        Emulator::DuckStation => {
            let Some(root) = portable.filter(|root| plain_path(root)) else { return Ok(Subject::Unsupported); };
            let textures = duckstation::textures(&root);
            if !ppsspp::safe_path(&textures) { return Ok(Subject::Unsupported); }
            let extension = rom.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
            let serial = crate::rom_signatures::verified_ps1_disc_id(&rom)
                .or_else(|| crate::rom_signatures::game_code(&rom, &extension, "ps1"));
            (root, textures, serial)
        }
        Emulator::Azahar => {
            let Some(user) = portable else { return Ok(Subject::Unsupported); };
            let textures = azahar::textures(&user);
            if !ppsspp::safe_path(&textures) { return Ok(Subject::Unsupported); }
            (user, textures, crate::rom_signatures::verified_azahar_program_id(&rom))
        }
    };
    let Some(serial) = serial else { return Ok(Subject::Unidentified); };
    Ok(Subject::Game(Target { emulator, rom, serial, binary, root, textures }))
}

/// Andrea, 10 Dec (E27): a pack Aster installed stays listed, and can be uninstalled, after its game or the whole
/// emulation library is gone. Its row is named by its folder; the id is checked again against this list on removal.
const ORPHAN: &str = "orphan:";

/// The texture folders of the emulators the player has set up, found without a game.
fn profile_texture_roots(app: &AppHandle) -> Vec<(Emulator, PathBuf, PathBuf, PathBuf)> {
    let profiles = {
        let state = app.state::<AppState>();
        let user = state.user.lock().unwrap();
        saved_profiles(&user.settings)
    };
    let documents = app.path().document_dir().ok();
    let mut roots: Vec<(Emulator, PathBuf, PathBuf, PathBuf)> = Vec::new();
    for profile in profiles {
        let binary = PathBuf::from(&profile.executable);
        let found = match profile.preset.as_str() {
            "pcsx2" => pcsx2_root(&binary, documents.as_deref()).filter(|root| root.is_dir() && plain_path(root))
                .map(|root| { let textures = textures_folder(&root); (Emulator::Pcsx2, root, textures) }),
            "ppsspp" => super::ppsspp_video::managed(&binary, std::iter::empty())
                .map(|root| { let textures = root.join("memstick/PSP/TEXTURES"); (Emulator::Ppsspp, root, textures) }),
            "dolphin" if super::managed_emulator(&binary, "dolphin", "Dolphin.exe", "portable.txt") => dolphin::user_root(&binary)
                .map(|root| { let textures = dolphin::textures(&root); (Emulator::Dolphin, root, textures) }),
            "duckstation" => super::duckstation_video::managed(&binary).filter(|root| plain_path(root))
                .map(|root| { let textures = duckstation::textures(&root); (Emulator::DuckStation, root, textures) }),
            "azahar" => super::azahar_video::managed(&binary)
                .map(|root| { let textures = azahar::textures(&root); (Emulator::Azahar, root, textures) }),
            _ => None,
        };
        let Some((emulator, root, textures)) = found else { continue };
        if emulator != Emulator::Pcsx2 && !ppsspp::safe_path(&textures) { continue; }
        if roots.iter().any(|(_, _, _, known)| *known == textures) { continue; }
        roots.push((emulator, binary, root, textures));
    }
    roots
}

/// Every pack Aster installed in those folders, whether or not its game is in the library.
fn installed_on_disk(app: &AppHandle) -> Vec<Target> {
    let mut found = Vec::new();
    for (emulator, binary, root, textures) in profile_texture_roots(app) {
        let Ok(entries) = fs::read_dir(&textures) else { continue };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) { continue; }
            let Some(serial) = entry.file_name().to_str().map(str::to_owned) else { continue };
            if serial.starts_with('.') || serial.as_str() == WORK { continue; }
            let target = Target { emulator, rom: PathBuf::new(), serial, binary: binary.clone(), root: root.clone(), textures: textures.clone() };
            if installed_state(&target) == Some(State::Installed) { found.push(target); }
        }
    }
    found
}

fn orphan_key(target: &Target) -> String { format!("{}|{}", target.textures.display(), target.serial) }

async fn orphan_subject(app: &AppHandle, key: &str) -> Result<Subject, String> {
    let (app, key) = (app.clone(), key.to_owned());
    tauri::async_runtime::spawn_blocking(move || installed_on_disk(&app).into_iter().find(|target| orphan_key(target) == key)
        .map(Subject::Game).ok_or_else(|| "This game has no Texture Pack".to_owned()))
        .await.map_err(|_| UNREADABLE.to_owned())?
}
#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
enum State {
    Unsupported,
    Unidentified,
    /// The list has no pack for this game.
    None,
    Available,
    Installed,
    /// Textures the player put there: Aster leaves them alone.
    Own,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TextureInfo {
    state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    serial: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    /// Whether the emulator is set to load an installed pack.
    #[serde(skip_serializing_if = "Option::is_none")]
    active: Option<bool>,
    /// The installed pack's name, where Aster installed it.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// How many packs the list keeps for this game.
    #[serde(skip_serializing_if = "Option::is_none")]
    choices: Option<usize>,
}

/// Where Aster notes the pack it installed for the game (its name, size, SHA-1 and an inventory of its files).
fn marker_path(target: &Target) -> PathBuf {
    match target.emulator {
        Emulator::Dolphin => dolphin::marker(&target.textures, &target.serial),
        Emulator::DuckStation => duckstation::marker(&target.textures, &target.serial),
        Emulator::Azahar => azahar::marker(&target.textures, &target.serial),
        _ => target.textures.join(&target.serial).join(MARKER),
    }
}

fn installed_state(target: &Target) -> Option<State> {
    let folder = target.textures.join(&target.serial);
    if target.emulator == Emulator::Ppsspp { return ppsspp::state(&folder); }
    if target.emulator.whole_folder() {
        if !dolphin::filled(&folder) { return None; }
        return Some(if marker_path(target).is_file() { State::Installed } else { State::Own });
    }
    let filled = fs::read_dir(folder.join("replacements")).is_ok_and(|mut entries| entries.next().is_some());
    filled.then(|| if folder.join(MARKER).is_file() { State::Installed } else { State::Own })
}

fn info(subject: &Subject, packs: Option<&Index>) -> TextureInfo {
    let target = match subject {
        Subject::Unsupported => return TextureInfo { state: State::Unsupported, serial: None, size: None, active: None, name: None, choices: None },
        Subject::Unidentified => return TextureInfo { state: State::Unidentified, serial: None, size: None, active: None, name: None, choices: None },
        Subject::Game(target) => target,
    };
    let list = packs.and_then(|packs| packs.get(&target.serial)).filter(|list| !list.is_empty());
    let pack = list.and_then(|list| list.first());
    let state = installed_state(target).unwrap_or(if pack.is_some() { State::Available } else { State::None });
    let active = (state == State::Installed).then(|| replacements_on(target));
    let name = (state == State::Installed).then(|| installed_name(target)).flatten()
        .map(|name| display_name(&name));
    TextureInfo { state, serial: Some(target.serial.clone()), size: pack.map(|pack| pack.size), active, name, choices: list.map(Vec::len) }
}

/// PCSX2 packs installed before Aster kept their names: the marker beside the pack has it.
fn pcsx2_marker_name(target: &Target) -> Option<String> {
    if target.emulator == Emulator::Ppsspp { return None; }
    serde_json::from_slice::<Pcsx2Marker>(&fs::read(marker_path(target)).ok()?).ok().map(|marker| marker.pack.name)
}

async fn read_subject(app: &AppHandle, id: &str) -> Result<Subject, String> {
    let (app, id) = (app.clone(), id.to_owned());
    tauri::async_runtime::spawn_blocking(move || subject(&app, &id)).await.map_err(|_| "Game not found".to_owned())?
}

async fn read_improvement_subject(app: &AppHandle, id: &str) -> Result<Subject, String> {
    let (app, id) = (app.clone(), id.to_owned());
    tauri::async_runtime::spawn_blocking(move || subject_for(&app, &id, true)).await.map_err(|_| "Game not found".to_owned())?
}

#[tauri::command]
pub(crate) async fn emulation_texture_pack(app: AppHandle, id: String) -> Result<TextureInfo, String> {
    let subject = read_subject(&app, &id).await?;
    let local = info(&subject, None);
    if local.state != State::None { return Ok(local); }
    let Subject::Game(target) = &subject else { return Ok(local); };
    let packs = index(target.emulator).await?;
    Ok(info(&subject, Some(&packs)))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryPack {
    id: String,
    /// The game's name.
    name: String,
    /// The installed pack's own name. TextureInfo keeps it as `name` too, which flattened beside the game's
    /// name gave the JSON two `name` keys, and the pack's won.
    #[serde(skip_serializing_if = "Option::is_none")]
    pack_name: Option<String>,
    #[serde(flatten)]
    textures: TextureInfo,
}

/// The packs available for the emulators the library uses.
#[tauri::command]
pub(crate) async fn emulation_texture_library(app: AppHandle) -> Result<Vec<LibraryPack>, String> {
    let disk = app.clone();
    let entries: Vec<_> = tauri::async_runtime::spawn_blocking(move || {
        let games: Vec<(String, String)> = {
            let state = app.state::<AppState>();
            let user = state.user.lock().unwrap();
            user.custom.iter().filter(|game| imported_emulation_title(game))
                .map(|game| (format!("custom:{}", game.id), game.name.clone())).collect()
        };
        games.into_iter().filter_map(|(id, name)| match subject(&app, &id).ok()? {
            Subject::Game(target) => {
                let existing = installed_state(&target).is_some();
                Some((id, name, target, existing))
            }
            _ => None,
        }).collect()
    }).await.map_err(|_| UNAVAILABLE.to_owned())?;
    let needs_index = |emulator| entries.iter().any(|(_, _, target, existing)| target.emulator == emulator && !existing);
    let load = |emulator, needed| async move { if needed { index(emulator).await.map(Some) } else { Ok(None) } };
    let (pcsx2, ppsspp) = tokio::join!(load(Emulator::Pcsx2, needs_index(Emulator::Pcsx2)), load(Emulator::Ppsspp, needs_index(Emulator::Ppsspp)));
    let dolphin: Result<Option<Index>, String> = Ok(Emulator::Dolphin.catalogue());
    let duckstation: Result<Option<Index>, String> = Ok(Emulator::DuckStation.catalogue());
    let azahar: Result<Option<Index>, String> = Ok(Emulator::Azahar.catalogue());
    let known: std::collections::HashSet<String> = entries.iter().map(|(_, _, target, _)| orphan_key(target)).collect();
    let mut rows: Vec<_> = entries.into_iter().filter_map(|(id, name, target, _)| {
        let packs = match target.emulator { Emulator::Pcsx2 => &pcsx2, Emulator::Ppsspp => &ppsspp, Emulator::Dolphin => &dolphin, Emulator::DuckStation => &duckstation, Emulator::Azahar => &azahar };
        let mut textures = info(&Subject::Game(target), packs.as_ref().ok().and_then(Option::as_ref));
        let pack_name = textures.name.take();
        matches!(textures.state, State::Available | State::Installed | State::Own).then_some(LibraryPack { id, name, pack_name, textures })
    }).collect();
    // E27: packs whose game left the library, named by the pack (or its folder) instead of the game.
    let orphans = tauri::async_runtime::spawn_blocking(move || installed_on_disk(&disk)).await.unwrap_or_default();
    for target in orphans.into_iter().filter(|target| !known.contains(&orphan_key(target))) {
        let id = format!("{ORPHAN}{}", orphan_key(&target));
        let name = installed_name(&target).map(|name| display_name(&name))
            .unwrap_or_else(|| target.serial.clone());
        let mut textures = info(&Subject::Game(target), None);
        textures.name = None;
        rows.push(LibraryPack { id, name, pack_name: None, textures });
    }
    if rows.is_empty() && (pcsx2.is_err() || ppsspp.is_err()) { return Err(UNAVAILABLE.into()); }
    Ok(rows)
}

struct Job {
    id: String,
    cancelled: Arc<AtomicBool>,
    committing: bool,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);

struct Lease;
impl Drop for Lease {
    fn drop(&mut self) { *JOB.lock().unwrap_or_else(|error| error.into_inner()) = None; }
}

fn reserve(id: &str, committing: bool) -> Result<(Lease, Arc<AtomicBool>), String> {
    let mut slot = JOB.lock().unwrap_or_else(|error| error.into_inner());
    if slot.is_some() { return Err(BUSY.into()); }
    let cancelled = Arc::new(AtomicBool::new(false));
    *slot = Some(Job { id: id.into(), cancelled: cancelled.clone(), committing });
    Ok((Lease, cancelled))
}

fn begin_commit() -> Result<(), String> {
    let mut slot = JOB.lock().unwrap_or_else(|error| error.into_inner());
    let job = slot.as_mut().ok_or(CANCELLED)?;
    if job.cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
    job.committing = true;
    Ok(())
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Progress<'a> {
    id: &'a str,
    phase: &'a str,
    received: u64,
    total: u64,
}

#[cfg(windows)]
fn free_space(folder: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = folder.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (ok != 0).then_some(free)
}
#[cfg(not(windows))]
fn free_space(_: &Path) -> Option<u64> { None }

async fn cancellation(cancelled: &AtomicBool) {
    while !cancelled.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(150)).await; }
}

fn matching_range(value: &str, start: u64, size: u64) -> bool {
    let Some((range, total)) = value.strip_prefix("bytes ").and_then(|value| value.split_once('/')) else { return false; };
    let Some((first, last)) = range.split_once('-') else { return false; };
    first.parse::<u64>() == Ok(start)
        && last.parse::<u64>().is_ok_and(|last| (start..size).contains(&last))
        && total.parse::<u64>() == Ok(size)
}

// A piece that was cut off is the one failure a piece retries, so it carries a code.
const INTERRUPTION: Failure = Failure::fixed(Code::TexturesInterrupted, INTERRUPTED);

fn request_failure(error: reqwest::Error) -> Failure {
    // Never log a request URL, signed link or proxy configuration.
    if error.is_connect() || error.is_timeout() { Failure::fixed(Code::TexturesUnreachable, UNREACHABLE) } else { INTERRUPTION }
}

fn file_response_error(status: reqwest::StatusCode) -> Failure {
    let failure = match status.as_u16() {
        429 => Failure::fixed(Code::TexturesThrottled, THROTTLED),
        408 | 500 | 502..=504 => INTERRUPTION,
        _ => Failure::fixed(Code::TexturesFileUnavailable, FILE_UNAVAILABLE),
    };
    crate::failure::warn(failure.code, &format!("textures: file request HTTP {}", status.as_u16()));
    failure
}

async fn download(app: &AppHandle, id: &str, emulator: Emulator, pack: &Pack, archive: &Path, saved: SavedDownload,
    cancelled: &AtomicBool) -> Result<(), String> {
    let mut have = saved.contiguous;
    if have == pack.size { return Ok(()); }
    let item = pack.item.as_deref().unwrap_or(emulator.archive());
    let gamebanana = emulator == Emulator::Azahar;
    let url = if gamebanana {
        reqwest::Url::parse(azahar::download_url(pack).ok_or(FILE_UNAVAILABLE)?).map_err(|_| FILE_UNAVAILABLE)?
    } else if let Some(url) = dolphin::direct_url(item, &pack.name) {
        url
    } else {
        let mut url = reqwest::Url::parse("https://archive.org/download/").map_err(|_| FILE_UNAVAILABLE)?;
        url.path_segments_mut().map_err(|_| FILE_UNAVAILABLE)?.pop_if_empty().push(item);
        url.path_segments_mut().map_err(|_| FILE_UNAVAILABLE)?.pop_if_empty().extend(pack.name.split('/'));
        url
    };
    let client = client(gamebanana)?;
    // archive.org serves each connection slowly: a large pack comes down in several pieces at once. An
    // archive an older Aster had begun in one piece goes on as before.
    if saved.use_pieces() {
        if segmented(app, id, &client, &url, pack, archive, cancelled).await? { return Ok(()); }
    }
    let mut response = loop {
        let mut request = client.get(url.clone());
        if have > 0 { request = request.header(reqwest::header::RANGE, format!("bytes={have}-")); }
        let response = tokio::select! {
            biased;
            _ = cancellation(cancelled) => return Err(CANCELLED.into()),
            response = tokio::time::timeout(Duration::from_secs(60), request.send()) =>
                response.map_err(|_| UNREACHABLE)?.map_err(request_failure)?,
        };
        let status = response.status();
        if status == reqwest::StatusCode::PARTIAL_CONTENT {
            let range = response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|value| value.to_str().ok());
            if range.is_some_and(|range| matching_range(range, have, pack.size)) { break response; }
            if have == 0 { return Err(FILE_UNAVAILABLE.into()); }
        } else if status == reqwest::StatusCode::OK {
            if response.content_length().is_some_and(|n| n != pack.size) {
                return Err(INTERRUPTED.into());
            }
            have = 0;
            break response;
        } else if have == 0 || !matches!(status.as_u16(), 403 | 416) {
            return Err(file_response_error(status).into());
        }
        // Keep the prefix until the server actually answers the fresh request.
        have = 0;
    };
    let mut file = fs::OpenOptions::new().create(true).write(true).open(archive).map_err(|_| UNREADABLE)?;
    // If the server only accepts a complete GET, consume the duplicate prefix
    // without truncating it. A second interruption must never lose saved bytes.
    let prefix = saved.contiguous;
    file.set_len(prefix).and_then(|_| file.seek(std::io::SeekFrom::End(0))).map_err(|_| UNREADABLE)?;
    if saved.received() != prefix {
        let _ = app.emit_to("main", "aster:texture-progress", Progress { id, phase: "download", received: prefix, total: pack.size });
    }
    let mut reported = Instant::now();
    loop {
        if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
        // A connection that stays silent for a minute is taken for lost; what arrived is kept.
        let chunk = tokio::select! {
            biased;
            _ = cancellation(cancelled) => return Err(CANCELLED.into()),
            chunk = tokio::time::timeout(Duration::from_secs(60), response.chunk()) =>
                chunk.map_err(|_| INTERRUPTED)?.map_err(|_| INTERRUPTED)?,
        };
        let Some(chunk) = chunk else { break; };
        let skip = prefix.saturating_sub(have).min(chunk.len() as u64) as usize;
        have += chunk.len() as u64;
        if have > pack.size {
            file.set_len(prefix).map_err(|_| UNREADABLE)?;
            return Err(DAMAGED.into());
        }
        if skip == chunk.len() { continue; }
        file.write_all(&chunk[skip..]).map_err(|_| UNREADABLE)?;
        if reported.elapsed() >= Duration::from_millis(250) {
            reported = Instant::now();
            let _ = app.emit_to("main", "aster:texture-progress", Progress { id, phase: "download", received: have, total: pack.size });
        }
    }
    file.flush().map_err(|_| UNREADABLE)?;
    if have == pack.size { Ok(()) } else { Err(INTERRUPTED.into()) }
}

const SEGMENTS: u64 = 8;
const SEGMENTED_FROM: u64 = 64 * 1024 * 1024;

fn segment_path(archive: &Path, n: u64) -> PathBuf {
    let mut name = archive.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".part{n}"));
    archive.with_file_name(name)
}

fn segments(archive: &Path, size: u64) -> Vec<(PathBuf, u64, u64)> {
    let step = size.div_ceil(SEGMENTS);
    (0..SEGMENTS)
        .map(|n| (segment_path(archive, n), n * step, ((n + 1).saturating_mul(step)).min(size)))
        .filter(|(_, start, end)| start < end).collect()
}

#[derive(Clone, Copy)]
struct SavedDownload {
    contiguous: u64,
    pieces: Option<u64>,
}

impl SavedDownload {
    fn read(archive: &Path, size: u64, allow_ranges: bool) -> Self {
        let valid = |path: &Path, limit| fs::metadata(path).ok()
            .filter(|f| f.is_file() && f.len() <= limit).map_or(0, |f| f.len());
        let contiguous = valid(archive, size);
        let pieces = allow_ranges.then(|| {
            segments(archive, size).iter().map(|(path, start, end)| valid(path, end - start)).sum::<u64>()
        });
        // A crash during concatenation can leave a short .rar beside eight complete
        // pieces. Never add duplicate bytes. Prefer the larger resumable snapshot.
        let pieces = pieces.filter(|&len| contiguous == 0 || len > contiguous);
        Self { contiguous, pieces }
    }

    fn use_pieces(self) -> bool { self.pieces.is_some() }
    fn received(self) -> u64 { self.pieces.unwrap_or(self.contiguous) }
}

fn exact_range(value: &str, first: u64, last: u64, size: u64) -> bool {
    value == format!("bytes {first}-{last}/{size}")
}

/// Downloads the pack in `SEGMENTS` pieces at once, each kept in its own file so that every piece resumes
/// on its own, then joins them into `archive`. `Ok(false)`: the server does not serve pieces, and the
/// caller downloads the pack in one piece.
async fn segmented(app: &AppHandle, id: &str, client: &reqwest::Client, url: &reqwest::Url, pack: &Pack,
    archive: &Path, cancelled: &AtomicBool) -> Result<bool, String> {
    let parts = segments(archive, pack.size);
    let mut start_total = 0;
    for (path, start, end) in &parts {
        let len = fs::metadata(path).map(|file| file.len()).unwrap_or(0);
        if len > end - start { fs::remove_file(path).map_err(|_| UNREADABLE)?; } else { start_total += len; }
    }
    let received = std::sync::atomic::AtomicU64::new(start_total);
    let refused = AtomicBool::new(false);
    // Drop outstanding requests on the first terminal failure. A failed DNS
    // lookup or a server limit is shared by all parts of this download.
    let work = futures::future::try_join_all(parts.iter().map(|(path, start, end)|
        segment(client, url, path, *start, *end, pack.size, cancelled, &received, &refused)));
    tokio::pin!(work);
    let results = loop {
        tokio::select! {
            results = &mut work => break results,
            _ = tokio::time::sleep(Duration::from_millis(250)) => {
                let _ = app.emit_to("main", "aster:texture-progress",
                    Progress { id, phase: "download", received: received.load(Ordering::Relaxed), total: pack.size });
            }
        }
    };
    if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
    if refused.load(Ordering::Acquire) {
        // A single mirror may refuse ranges. Keep all usable pieces until a
        // one-stream fallback has actually produced the complete file.
        return Ok(false);
    }
    results?;
    let (joined, pieces, total, stop) = (archive.to_owned(), parts.iter().map(|(path, ..)| path.clone()).collect::<Vec<_>>(),
        pack.size, cancelled.load(Ordering::Acquire));
    if stop { return Err(CANCELLED.into()); }
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let mut out = fs::File::create(&joined).map_err(|_| UNREADABLE)?;
        for piece in &pieces {
            let mut input = fs::File::open(piece).map_err(|_| UNREADABLE)?;
            std::io::copy(&mut input, &mut out).map_err(|_| UNREADABLE)?;
        }
        out.flush().map_err(|_| UNREADABLE)?;
        drop(out);
        if fs::metadata(&joined).map(|file| file.len()).unwrap_or(0) != total {
            let _ = fs::remove_file(&joined);
            return Err(DAMAGED.into());
        }
        Ok(())
    }).await.map_err(|_| UNREADABLE.to_owned())??;
    Ok(true)
}

/// One piece, `start..end` of the pack. Only a transient interruption warrants a retry.
#[allow(clippy::too_many_arguments)]
async fn segment(client: &reqwest::Client, url: &reqwest::Url, path: &Path, start: u64, end: u64, size: u64,
    cancelled: &AtomicBool, received: &std::sync::atomic::AtomicU64, refused: &AtomicBool) -> Result<(), Failure> {
    let length = end - start;
    let mut failures = 0u64;
    loop {
        let have = fs::metadata(path).map(|file| file.len()).unwrap_or(0);
        if have == length { return Ok(()); }
        match segment_once(client, url, path, start, have, length, size, cancelled, received, refused).await {
            Ok(()) => {}
            Err(error) if !error.is(Code::TexturesInterrupted) || refused.load(Ordering::Acquire) => return Err(error),
            Err(error) => {
                failures += 1;
                if failures > 2 { return Err(error); }
                tokio::select! {
                    biased;
                    _ = cancellation(cancelled) => return Err(CANCELLED.into()),
                    _ = tokio::time::sleep(Duration::from_secs(2 * failures)) => {}
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn segment_once(client: &reqwest::Client, url: &reqwest::Url, path: &Path, start: u64, have: u64, length: u64,
    size: u64, cancelled: &AtomicBool, received: &std::sync::atomic::AtomicU64, refused: &AtomicBool) -> Result<(), Failure> {
    let (first, last) = (start + have, start + length - 1);
    let request = client.get(url.clone()).header(reqwest::header::RANGE, format!("bytes={first}-{last}"));
    let mut response = tokio::select! {
        biased;
        _ = cancellation(cancelled) => return Err(CANCELLED.into()),
        response = tokio::time::timeout(Duration::from_secs(60), request.send()) =>
            response.map_err(|_| UNREACHABLE)?.map_err(request_failure)?,
    };
    let status = response.status();
    if status.is_success() {
        let range = response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|value| value.to_str().ok());
        if status != reqwest::StatusCode::PARTIAL_CONTENT || !range.is_some_and(|range| exact_range(range, first, last, size)) {
            refused.store(true, Ordering::Release);
            return Err(FILE_UNAVAILABLE.into());
        }
    } else {
        // Some mirrors serve complete files but reject Range requests.
        // Try one plain request, never retry a denial for every segment.
        if matches!(status.as_u16(), 403 | 416) { refused.store(true, Ordering::Release); }
        return Err(file_response_error(status));
    }
    let mut file = fs::OpenOptions::new().create(true).write(true).open(path).map_err(|_| UNREADABLE)?;
    file.set_len(have).and_then(|_| file.seek(std::io::SeekFrom::End(0))).map_err(|_| UNREADABLE)?;
    let mut written = have;
    loop {
        let chunk = tokio::select! {
            biased;
            _ = cancellation(cancelled) => return Err(CANCELLED.into()),
            chunk = tokio::time::timeout(Duration::from_secs(60), response.chunk()) =>
                chunk.map_err(|_| INTERRUPTION)?.map_err(|_| INTERRUPTION)?,
        };
        let Some(chunk) = chunk else { break; };
        written += chunk.len() as u64;
        if written > length {
            let _ = file.set_len(0);
            received.fetch_sub(written - chunk.len() as u64, Ordering::Relaxed);
            return Err(DAMAGED.into());
        }
        file.write_all(&chunk).map_err(|_| UNREADABLE)?;
        received.fetch_add(chunk.len() as u64, Ordering::Relaxed);
    }
    file.flush().map_err(|_| UNREADABLE)?;
    if written == length { Ok(()) } else { Err(INTERRUPTION) }
}

fn verified(archive: &Path, pack: &Pack, cancelled: &AtomicBool) -> Result<bool, String> {
    let mut file = fs::File::open(archive).map_err(|_| UNREADABLE)?;
    let mut hash = sha1::Sha1::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
        let read = file.read(&mut buffer).map_err(|_| UNREADABLE)?;
        if read == 0 { break; }
        hash.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hash.finalize()) == pack.sha1)
}

/// The console form of Windows tar cannot represent every RAR5 filename.
fn extract(archive: &Path, staging: &Path, cancelled: &AtomicBool, target: &Target, pack: &Pack) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
    if !plain_path(archive) || !archive.is_file() { return Err(UNREADABLE.into()); }
    // Refuse to mix a failed cleanup with a new extraction.
    fs::create_dir(staging).map_err(|_| UNREADABLE)?;
    #[cfg(windows)]
    if target.emulator == Emulator::Dolphin && pack.name.to_ascii_lowercase().ends_with(".zip") {
        return dolphin_zip::extract(archive, staging, &target.serial, cancelled).map_err(str::to_owned);
    }
    #[cfg(windows)]
    if let Some(result) = texture_rar::extract(archive, staging, cancelled) {
        return match result {
            Ok(()) => Ok(()),
            Err(texture_rar::Failure::Refused(reason)) => Err(reason.to_owned()),
            // The archive's checksum was verified: only the decoder is in doubt.
            Err(texture_rar::Failure::Decoder) => texture_rar::extract_with_seven_zip(archive, staging, cancelled).map_err(str::to_owned),
        };
    }
    #[cfg(windows)]
    let tar = texture_rar::system_file("tar.exe").ok_or(UNREADABLE)?;
    #[cfg(not(windows))]
    let tar = PathBuf::from(std::env::var_os("SystemRoot").ok_or(UNREADABLE)?).join("System32").join("tar.exe");
    if !tar.is_file() { return Err(UNREADABLE.into()); }
    let mut command = std::process::Command::new(tar);
    command.arg("-xf").arg(archive).arg("-C").arg(staging)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().map_err(|_| UNREADABLE)?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return if status.success() { Ok(()) } else {
                crate::log::warn(&format!("textures: extractor exit code {:?}", status.code()));
                Err(UNREADABLE.into())
            },
            Ok(None) if !cancelled.load(Ordering::Acquire) => std::thread::sleep(Duration::from_millis(200)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(if other.is_ok() { CANCELLED } else { UNREADABLE }.into());
            }
        }
    }
}

/// The folder named by the serial that holds `replacements`, however deep the archive wraps it.
fn replacements_in(folder: &Path, serial: &str, depth: usize) -> Option<PathBuf> {
    let entries: Vec<_> = fs::read_dir(folder).ok()?.flatten().map(|entry| entry.path()).filter(|path| path.is_dir() && plain_path(path)).collect();
    for path in &entries {
        if path.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(serial)) {
            let found = path.join("replacements");
            if found.is_dir() && plain_path(&found) { return Some(found); }
        }
    }
    if depth == 0 { return None; }
    entries.iter().find_map(|path| replacements_in(path, serial, depth - 1))
}

fn replacements_on(target: &Target) -> bool {
    if target.emulator == Emulator::Ppsspp { return ppsspp::active(&target.root, &target.serial); }
    if target.emulator == Emulator::Dolphin { return dolphin::loading_on(&target.root); }
    if target.emulator == Emulator::DuckStation { return duckstation::loading_on(&target.root); }
    if target.emulator == Emulator::Azahar { return azahar::loading_on(&target.root, &target.serial); }
    fs::read_to_string(target.root.join("inis").join("PCSX2.ini")).is_ok_and(|text| emulator_ini::value(&text, "EmuCore/GS", "LoadTextureReplacements")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("true")))
}

/// Without this setting the emulator ignores the pack; info tells the player when it could not be written.
fn enable_replacements(target: &Target) {
    if replacements_on(target) { return; }
    if target.emulator == Emulator::Dolphin {
        if !dolphin::turn_on(&target.root) { crate::log::warn("textures: could not turn on custom textures in Dolphin's GFX.ini"); }
        return;
    }
    if target.emulator == Emulator::DuckStation {
        if !duckstation::turn_on(&target.root) { crate::log::warn("textures: could not turn on texture replacements in DuckStation's settings.ini"); }
        return;
    }
    if target.emulator == Emulator::Azahar {
        if !azahar::turn_on(&target.root, &target.serial) { crate::log::warn("textures: could not turn on Azahar custom textures"); }
        return;
    }
    let path = target.root.join("inis").join("PCSX2.ini");
    let Ok(mut text) = fs::read_to_string(&path) else { return; };
    if emulator_ini::set_or_add_windows(&mut text, "EmuCore/GS", "LoadTextureReplacements", "true").is_none() { return; }
    let temporary = path.with_extension("ini.aster-part");
    if fs::write(&temporary, text).and_then(|_| fs::rename(&temporary, &path)).is_err() {
        let _ = fs::remove_file(temporary);
        crate::log::warn("textures: could not turn on texture replacements in PCSX2.ini");
    }
}

/// Move complete payloads only. Leave the old copy recoverable at `backup` if Windows refuses a rollback.
fn install_prepared(ready: &Path, destination: &Path, backup: Option<&Path>, finalize: impl FnOnce() -> std::io::Result<()>) -> Result<(), String> {
    if let Some(backup) = backup {
        if fs::symlink_metadata(backup).is_ok() { return Err(UNREADABLE.into()); }
        fs::rename(destination, backup).map_err(|_| UNREADABLE)?;
    } else {
        // Emulators can create an empty destination before a pack is installed.
        let _ = fs::remove_dir(destination);
        if fs::symlink_metadata(destination).is_ok() { return Err("This game already has its own textures".into()); }
    }
    let recover = || {
        if let Some(backup) = backup {
            if fs::rename(backup, destination).is_err() {
                crate::log::warn(&format!("textures: previous pack preserved at {}", backup.display()));
            }
        }
    };
    if fs::rename(ready, destination).is_err() {
        recover();
        return Err(UNREADABLE.into());
    }
    if finalize().is_err() {
        if fs::rename(destination, ready).is_ok() {
            recover();
        } else if let Some(backup) = backup {
            crate::log::warn(&format!("textures: previous pack preserved at {}", backup.display()));
        }
        return Err(UNREADABLE.into());
    }
    Ok(())
}

fn pcsx2_fingerprint(root: &Path, cancelled: &AtomicBool) -> Result<String, String> {
    fn hash_tree(path: &Path, hash: &mut sha1::Sha1, buffer: &mut [u8], cancelled: &AtomicBool, depth: u8) -> Result<usize, String> {
        if depth == 0 { return Err(UNREADABLE.into()); }
        let mut files = 0;
        let mut entries = fs::read_dir(path).map_err(|_| UNREADABLE)?.collect::<Result<Vec<_>, _>>().map_err(|_| UNREADABLE)?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
            let path = entry.path();
            if !plain_path(&path) { return Err(UNREADABLE.into()); }
            let name = entry.file_name();
            let name = name.to_str().ok_or(UNREADABLE)?;
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            let metadata = entry.metadata().map_err(|_| UNREADABLE)?;
            if metadata.is_dir() {
                hash.update([0]);
                files += hash_tree(&path, hash, buffer, cancelled, depth - 1)?;
                hash.update([2]);
                continue;
            }
            if !metadata.is_file() { return Err(UNREADABLE.into()); }
            hash.update([1]);
            hash.update(metadata.len().to_le_bytes());
            let mut file = fs::File::open(&path).map_err(|_| UNREADABLE)?;
            let mut size = 0;
            loop {
                if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
                let count = file.read(buffer).map_err(|_| UNREADABLE)?;
                if count == 0 { break; }
                size += count as u64;
                hash.update(&buffer[..count]);
            }
            if size != metadata.len() { return Err(UNREADABLE.into()); }
            files += 1;
        }
        Ok(files)
    }
    if !plain_path(root) { return Err(UNREADABLE.into()); }
    let mut hash = sha1::Sha1::new();
    if hash_tree(root, &mut hash, &mut vec![0; 1024 * 1024], cancelled, 32)? == 0 {
        return Err(UNREADABLE.into());
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn place(target: &Target, pack: &Pack, staging: &Path, cancelled: &AtomicBool, replacing: bool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
    if managed_binary_running(&target.binary).unwrap_or(false) { return Err(RUNNING.into()); }
    let folder = target.textures.join(&target.serial);
    let rollback = target.textures.join(WORK).join(format!("{}.previous", target.serial));
    if target.emulator == Emulator::Ppsspp {
        let ready = ppsspp::prepare(staging, &target.serial, &pack.name, cancelled)?;
        if replacing && !ppsspp::replacement_owned(&folder, cancelled)? {
            return Err("This game already has its own textures".into());
        }
        if managed_binary_running(&target.binary).unwrap_or(false) { return Err(RUNNING.into()); }
        if crate::rom_signatures::verified_psp_disc_id(&target.rom).as_deref() != Some(target.serial.as_str()) {
            return Err("This game has no Texture Pack".into());
        }
        if !ppsspp::safe_path(&folder) { return Err(UNREADABLE.into()); }
        begin_commit()?;
        install_prepared(&ready, &folder, replacing.then_some(rollback.as_path()), || Ok(()))?;
        if replacing { let _ = ppsspp::remove(&rollback); }
        return Ok(());
    }
    if target.emulator.whole_folder() {
        // The game's folder itself is the pack; the marker sits beside it with an inventory of its files,
        // so a replacement or a removal touches only a folder still exactly as Aster put it.
        let found = if target.emulator == Emulator::Azahar {
            azahar::folder_in(staging, &target.serial, pack)
        } else {
            dolphin::folder_in(staging, &target.serial, 6)
        }.ok_or(UNREADABLE)?;
        let marker = marker_path(target);
        let fingerprint = pcsx2_fingerprint(&found, cancelled)?;
        let staged_marker = staging.join(".aster-prepared-texture-marker.json");
        let encoded = serde_json::to_vec(&Pcsx2Marker { pack: pack.clone(), fingerprint: Some(fingerprint) }).map_err(|_| UNREADABLE)?;
        fs::write(&staged_marker, encoded).map_err(|_| UNREADABLE)?;
        let previous = if replacing {
            if !plain_path(&folder) || !plain_path(&marker) { return Err(UNREADABLE.into()); }
            let installed: Pcsx2Marker = fs::read(&marker).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).ok_or(UNREADABLE)?;
            let expected = installed.fingerprint.ok_or(UNREADABLE)?;
            if pcsx2_fingerprint(&folder, cancelled)? != expected { return Err("This game already has its own textures".into()); }
            Some(expected)
        } else { None };
        if managed_binary_running(&target.binary).unwrap_or(false) { return Err(RUNNING.into()); }
        if target.emulator == Emulator::Azahar
            && crate::rom_signatures::verified_azahar_program_id(&target.rom).as_deref() != Some(target.serial.as_str())
        { return Err("This game has no Texture Pack".into()); }
        begin_commit()?;
        if !ppsspp::safe_path(&target.textures) { return Err(UNREADABLE.into()); }
        fs::create_dir_all(&target.textures).map_err(|_| UNREADABLE)?;
        install_prepared(&found, &folder, previous.is_some().then_some(rollback.as_path()), || fs::rename(&staged_marker, &marker))?;
        if let Some(expected) = previous {
            if pcsx2_fingerprint(&rollback, cancelled).is_ok_and(|hash| hash == expected) {
                let _ = fs::remove_dir_all(&rollback);
            } else {
                crate::log::warn(&format!("textures: previous pack preserved at {}", rollback.display()));
            }
        }
        enable_replacements(target);
        return Ok(());
    }
    let found = replacements_in(staging, &target.serial, 4).ok_or_else(|| {
        crate::log::warn(&format!("textures: no replacements folder for {}", target.serial));
        UNREADABLE
    })?;
    let marker = folder.join(MARKER);
    let destination = folder.join("replacements");
    let legacy_backup = folder.join(".aster-previous-pack");
    let fingerprint = Some(pcsx2_fingerprint(&found, cancelled)?);
    let staged_marker = staging.join(".aster-prepared-texture-marker.json");
    let encoded = serde_json::to_vec(&Pcsx2Marker { pack: pack.clone(), fingerprint }).map_err(|_| UNREADABLE)?;
    fs::write(&staged_marker, encoded).map_err(|_| UNREADABLE)?;
    let mut previous_fingerprint = None;
    let backup = if replacing {
        if !plain_path(&folder) || !plain_path(&marker) { return Err(UNREADABLE.into()); }
        let installed: Pcsx2Marker = fs::read(&marker).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).ok_or(UNREADABLE)?;
        if let Some(fingerprint) = installed.fingerprint {
            if pcsx2_fingerprint(&destination, cancelled)? != fingerprint {
                return Err("This game already has its own textures".into());
            }
            previous_fingerprint = Some(fingerprint);
            Some(rollback.as_path())
        } else {
            // A legacy marker has no inventory of the original files. Keep this copy beside the new one.
            if !plain_path(&destination) { return Err(UNREADABLE.into()); }
            Some(legacy_backup.as_path())
        }
    } else { None };
    if managed_binary_running(&target.binary).unwrap_or(false) { return Err(RUNNING.into()); }
    begin_commit()?;
    fs::create_dir_all(&folder).map_err(|_| UNREADABLE)?;
    if !plain_path(&folder) { return Err(UNREADABLE.into()); }
    install_prepared(&found, &destination, backup, || fs::rename(&staged_marker, &marker))?;
    if let Some(fingerprint) = previous_fingerprint {
        if pcsx2_fingerprint(&rollback, cancelled).is_ok_and(|hash| hash == fingerprint) {
            let _ = fs::remove_dir_all(&rollback);
        } else {
            crate::log::warn(&format!("textures: previous pack preserved at {}", rollback.display()));
        }
    }
    enable_replacements(target);
    Ok(())
}

// An extraction or placement failure says nothing about bytes already verified.
// Only an invalid checksum or a successful commit makes the archive disposable.
fn finish_archive(archive: &Path, valid: bool, installed: bool) {
    if !valid || installed { let _ = fs::remove_file(archive); }
}

fn archive_path(work: &Path, emulator: Emulator, pack: &Pack) -> Option<PathBuf> {
    // This metadata can also come from a saved catalogue. It must not choose a path.
    if pack.size == 0 || pack.sha1.len() != 40 || !pack.sha1.bytes().all(|c| c.is_ascii_hexdigit()) { return None; }
    let extension = if emulator == Emulator::Azahar { "zip" } else { "rar" };
    Some(work.join(format!("{}.{extension}", pack.sha1)))
}

fn selected_pack<'a>(packs: &'a Index, serial: &str, choice: Option<&str>) -> Option<&'a Pack> {
    let list = packs.get(serial)?;
    match choice {
        Some(name) => list.iter().find(|pack| pack.name == name),
        None => list.first(),
    }
}

// An interrupted job owns the bytes already saved under its content hash. A stale
// catalogue alone does not qualify. Browsing and fresh requests still refresh as usual.
fn resumable(packs: &Index, target: &Target, choice: Option<&str>) -> bool {
    let Some(pack) = selected_pack(packs, &target.serial, choice) else { return false };
    let work = target.textures.join(WORK);
    if !plain_path(&work) { return false; }
    let Some(archive) = archive_path(&work, target.emulator, pack) else { return false };
    let ranges = target.emulator != Emulator::Azahar && pack.size >= SEGMENTED_FROM;
    SavedDownload::read(&archive, pack.size, ranges).received() > 0
}

#[tauri::command]
pub(crate) async fn emulation_texture_install(app: AppHandle, id: String, pack: Option<String>, queued: Option<bool>) -> Result<TextureInfo, String> {
    // Let Cancel reach the job even while the catalogue is loading.
    let (_lease, cancelled) = reserve(&id, false)?;
    let Subject::Game(target) = read_subject(&app, &id).await? else { return Err("This game has no Texture Pack".into()); };
    if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
    let present = installed_state(&target);
    // A pack the player chose from the list takes the place of the one Aster installed; the screen said so first.
    // Textures the player put there are never replaced.
    let replacing = pack.is_some() && present == Some(State::Installed);
    if replacing && installed_name(&target).as_ref() == pack.as_ref() {
        // An interrupted explicit install may already have committed. No network is needed.
        return Ok(info(&Subject::Game(target), None));
    }
    if present == Some(State::Own) && pack.is_some() { return Err("This game already has its own textures".into()); }
    if let Some(state) = present.filter(|_| !replacing) {
        // Asked again for a pack already in place: the one thing left to do is the emulator's own switch,
        // and that needs neither the list nor the network.
        // A replay after a crash must respect a pack that the player switched off.
        if state == State::Installed && !queued.unwrap_or(false) && !replacements_on(&target) {
            begin_commit()?;
            if managed_binary_running(&target.binary).unwrap_or(false) { return Err(RUNNING.into()); }
            match target.emulator {
                Emulator::Pcsx2 | Emulator::Dolphin | Emulator::DuckStation | Emulator::Azahar => enable_replacements(&target),
                Emulator::Ppsspp => ppsspp::enable(&target.root, &target.serial)?,
            }
        }
        return Ok(info(&Subject::Game(target), None));
    }
    let cached = if queued.unwrap_or(false) && matches!(target.emulator, Emulator::Pcsx2 | Emulator::Ppsspp) {
        saved_index(target.emulator, false).filter(|packs| resumable(packs, &target, pack.as_deref()))
    } else { None };
    let packs = match cached { Some(packs) => packs, None => index(target.emulator).await? };
    if cancelled.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
    let pack = selected_pack(&packs, &target.serial, pack.as_deref()).cloned().ok_or("This game has no Texture Pack")?;
    if managed_binary_running(&target.binary).unwrap_or(false) { return Err(RUNNING.into()); }
    let work = target.textures.join(WORK);
    if target.emulator != Emulator::Pcsx2 && !ppsspp::safe_path(&work) {
        return Err(UNREADABLE.into());
    }
    fs::create_dir_all(&work).map_err(|_| UNREADABLE)?;
    let archive = archive_path(&work, target.emulator, &pack).ok_or(UNREADABLE)?;
    if target.emulator == Emulator::Azahar && !ppsspp::safe_path(&archive) { return Err(UNREADABLE.into()); }
    let staging = work.join(format!("{}.out", pack.sha1));
    let allow_ranges = target.emulator != Emulator::Azahar && pack.size >= SEGMENTED_FROM;
    let saved = SavedDownload::read(&archive, pack.size, allow_ranges);
    let have = saved.received();
    // The archive and what comes out of it sit side by side until the pack is in place.
    if free_space(&work).is_some_and(|free| free < (pack.size - have).saturating_add(pack.size.saturating_mul(3))) {
        return Err("Not enough free space for this Texture Pack".into());
    }
    let emit = |phase: &str, received: u64| {
        let _ = app.emit_to("main", "aster:texture-progress", Progress { id: &id, phase, received, total: pack.size });
    };
    crate::log::info(&format!("textures: {} starting with {have}/{} bytes, segmented={}", target.serial, pack.size, saved.use_pieces()));
    if have < pack.size { emit("download", have); }
    if let Err(error) = download(&app, &id, target.emulator, &pack, &archive, saved, &cancelled).await {
        let bytes = SavedDownload::read(&archive, pack.size, allow_ranges).received();
        crate::log::warn(&format!("textures: {} stopped at {bytes}/{} bytes: {error}", target.serial, pack.size));
        return Err(error);
    }
    emit("verify", pack.size);
    let (check_archive, check_pack, check_cancel) = (archive.clone(), pack.clone(), cancelled.clone());
    let for_azahar = target.emulator == Emulator::Azahar;
    let sound = tauri::async_runtime::spawn_blocking(move || {
        if for_azahar { azahar::verify(&check_archive, &check_cancel) }
        else { verified(&check_archive, &check_pack, &check_cancel) }
    })
        .await.map_err(|_| UNREADABLE.to_owned())??;
    if allow_ranges {
        // The assembled file was checked, including after a fallback or crash. A bad
        // checksum invalidates the pieces too, otherwise a retry would rebuild it.
        for n in 0..SEGMENTS { let _ = fs::remove_file(segment_path(&archive, n)); }
    }
    if !sound {
        finish_archive(&archive, false, false);
        return Err(DAMAGED.into());
    }
    emit("extract", pack.size);
    let (work_archive, work_staging, work_cancel, work_pack) = (archive.clone(), staging.clone(), cancelled.clone(), pack.clone());
    let placed = tauri::async_runtime::spawn_blocking(move || {
        let _ = fs::remove_dir_all(&work_staging);
        let result = extract(&work_archive, &work_staging, &work_cancel, &target, &work_pack)
            .and_then(|_| place(&target, &work_pack, &work_staging, &work_cancel, replacing));
        if result.is_ok() { remember_name(&target, Some(&work_pack.name)); }
        let _ = fs::remove_dir_all(&work_staging);
        finish_archive(&work_archive, true, result.is_ok());
        if let Err(error) = &result { crate::log::info(&format!("textures: keeping verified archive for {}: {error}", target.serial)); }
        result.map(|_| target)
    }).await.map_err(|_| UNREADABLE.to_owned())?;
    let _ = fs::remove_dir(&work);
    let target = placed?;
    crate::log::info(&format!("textures: installed the pack for {}", target.serial));
    Ok(info(&Subject::Game(target), Some(&packs)))
}

#[tauri::command]
pub(crate) fn emulation_texture_cancel(id: String) -> bool {
    let slot = JOB.lock().unwrap_or_else(|error| error.into_inner());
    let Some(job) = slot.as_ref().filter(|job| job.id == id && !job.committing) else { return false; };
    job.cancelled.store(true, Ordering::Release);
    true
}

fn detach_texture_pack(folder: &Path, marker: &Path, work: &Path) -> Result<(), String> {
    use std::sync::atomic::AtomicU64;
    const REMOVE_FAILED: &str = "Could not remove the Texture Pack";
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if ![work, folder, marker].into_iter().all(ppsspp::safe_path) {
        return Err(REMOVE_FAILED.into());
    }
    fs::create_dir_all(work).map_err(|_| REMOVE_FAILED)?;
    let staging = work.join(format!(".removed-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir(&staging).map_err(|_| REMOVE_FAILED)?;
    let moved_folder = staging.join("pack");
    if fs::rename(folder, &moved_folder).is_err() {
        let _ = fs::remove_dir(&staging);
        return Err(REMOVE_FAILED.into());
    }
    if fs::rename(marker, staging.join("marker.json")).is_err() {
        if fs::rename(&moved_folder, folder).is_ok() {
            let _ = fs::remove_dir(&staging);
        } else {
            crate::log::warn(&format!("textures: previous pack preserved at {}", moved_folder.display()));
        }
        return Err(REMOVE_FAILED.into());
    }
    if fs::remove_dir_all(&staging).is_err() {
        crate::log::warn(&format!("textures: detached pack cleanup pending at {}", staging.display()));
    }
    Ok(())
}

/// Takes away the pack Aster installed for the target. Textures the player put there are never touched.
fn remove_installed(target: &Target) -> Result<(), String> {
    if installed_state(target) != Some(State::Installed) { return Err("This game has no Texture Pack".to_owned()); }
    if managed_binary_running(&target.binary).unwrap_or(false) { return Err(RUNNING.to_owned()); }
    let folder = target.textures.join(&target.serial);
    if target.emulator == Emulator::Ppsspp {
        ppsspp::remove(&folder)?;
    } else if target.emulator.whole_folder() {
        let marker = marker_path(target);
        if !plain_path(&folder) || !plain_path(&marker) { return Err(UNREADABLE.to_owned()); }
        let installed: Pcsx2Marker = fs::read(&marker).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).ok_or(UNREADABLE)?;
        // Files the player added to Aster's pack make it theirs too: it stays.
        if pcsx2_fingerprint(&folder, &AtomicBool::new(false))? != installed.fingerprint.ok_or(UNREADABLE)? {
            return Err("This game already has its own textures".into());
        }
        detach_texture_pack(&folder, &marker, &target.textures.join(WORK))?;
    } else {
        let destination = folder.join("replacements");
        let marker = folder.join(MARKER);
        if !plain_path(&folder) || !plain_path(&destination) || !plain_path(&marker) { return Err(UNREADABLE.to_owned()); }
        let installed: Pcsx2Marker = fs::read(&marker).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).ok_or(UNREADABLE)?;
        if let Some(fingerprint) = installed.fingerprint {
            if pcsx2_fingerprint(&destination, &AtomicBool::new(false))? != fingerprint {
                return Err("This game already has its own textures".into());
            }
            detach_texture_pack(&destination, &marker, &target.textures.join(WORK))?;
        } else {
            let backup = folder.join(".aster-previous-pack");
            if fs::symlink_metadata(&backup).is_ok() { return Err("Could not remove the Texture Pack".into()); }
            fs::rename(destination, backup).map_err(|_| "Could not remove the Texture Pack".to_owned())?;
        }
        let _ = fs::remove_file(folder.join(MARKER));
        let _ = fs::remove_dir(&folder);
    }
    remember_name(target, None);
    crate::log::info(&format!("textures: removed the pack for {}", target.serial));
    Ok(())
}

/// The packs the list keeps for one game, for the player to choose from.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TextureChoice {
    /// The archive's own name, sent back to install this one.
    id: String,
    name: String,
    size: u64,
    installed: bool,
}

#[tauri::command]
pub(crate) async fn emulation_texture_choices(app: AppHandle, id: String) -> Result<Vec<TextureChoice>, String> {
    let Subject::Game(target) = read_subject(&app, &id).await? else { return Ok(Vec::new()); };
    let packs = index(target.emulator).await?;
    let current = (installed_state(&target) == Some(State::Installed))
        .then(|| installed_name(&target)).flatten();
    Ok(packs.get(&target.serial).into_iter().flatten().map(|pack| TextureChoice {
        id: pack.name.clone(), name: display_name(&pack.name), size: pack.size, installed: current.as_deref() == Some(pack.name.as_str()),
    }).collect())
}

/// Shows the game's texture folder in File Explorer.
#[tauri::command]
pub(crate) async fn emulation_texture_open(app: AppHandle, id: String) -> Result<(), String> {
    let Subject::Game(target) = read_subject(&app, &id).await? else { return Err("This game has no Texture Pack".into()); };
    let folder = target.textures.join(&target.serial);
    if !folder.is_dir() || !plain_path(&folder) { return Err("This game has no Texture Pack".into()); }
    crate::launcher::open_folder(app, folder.to_string_lossy().into_owned()).await
}

/// Takes away a pack Aster installed. Textures the player put there are never touched.
#[tauri::command]
pub(crate) async fn emulation_texture_remove(app: AppHandle, id: String) -> Result<TextureInfo, String> {
    let subject = match id.strip_prefix(ORPHAN) { Some(key) => orphan_subject(&app, key).await?, None => read_subject(&app, &id).await? };
    let Subject::Game(target) = subject else { return Err("This game has no Texture Pack".into()); };
    let (_lease, _) = reserve(&id, true)?;
    let target = tauri::async_runtime::spawn_blocking(move || remove_installed(&target).map(|_| target))
        .await.map_err(|_| UNREADABLE.to_owned())??;
    let packs = index(target.emulator).await.ok();
    Ok(info(&Subject::Game(target), packs.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive_for_test(label: &str) -> PathBuf {
        let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("aster-texture-{label}-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        root.join("pack.rar")
    }

    #[test]
    fn cache_parts_survive_a_refused_range_and_never_double_count_a_prefix() {
        let archive = archive_for_test("segments");
        let size = 83;
        fs::write(segment_path(&archive, 0), [1; 11]).unwrap();
        fs::write(segment_path(&archive, 1), [2; 4]).unwrap();
        fs::write(segment_path(&archive, 7), [3; 7]).unwrap(); // Last segment can hold only six.
        let saved = SavedDownload::read(&archive, size, true);
        assert_eq!(saved.received(), 15);
        assert!(saved.use_pieces());
        fs::write(&archive, [4; 10]).unwrap();
        assert_eq!(SavedDownload::read(&archive, size, true).received(), 15);
        fs::write(&archive, [4; 21]).unwrap();
        let fallback = SavedDownload::read(&archive, size, true);
        assert_eq!(fallback.received(), 21);
        assert!(!fallback.use_pieces());
        assert_eq!(fs::read(segment_path(&archive, 1)).unwrap(), vec![2; 4]);
        fs::remove_dir_all(archive.parent().unwrap()).unwrap();
    }

    #[test]
    fn cache_complete_pieces_survive_an_interrupted_join() {
        let archive = archive_for_test("join");
        for (path, start, end) in segments(&archive, 83) {
            fs::write(path, vec![1; (end - start) as usize]).unwrap();
        }
        fs::write(&archive, [1; 52]).unwrap();
        let saved = SavedDownload::read(&archive, 83, true);
        assert!(saved.use_pieces());
        assert_eq!(saved.received(), 83);
        assert_eq!(SavedDownload::read(&archive, 83, false).received(), 52);
        fs::write(&archive, [1; 83]).unwrap();
        assert!(!SavedDownload::read(&archive, 83, true).use_pieces());
        fs::remove_dir_all(archive.parent().unwrap()).unwrap();
    }

    #[test]
    fn cache_verified_archive_survives_ten_placement_failures_but_not_corruption_or_success() {
        let archive = archive_for_test("verified");
        fs::write(&archive, [4; 83]).unwrap();
        for _ in 0..10 {
            finish_archive(&archive, true, false);
            assert_eq!(SavedDownload::read(&archive, 83, true).contiguous, 83);
        }
        finish_archive(&archive, true, true);
        assert!(!archive.exists());
        fs::write(&archive, [1; 83]).unwrap();
        finish_archive(&archive, false, false);
        assert!(!archive.exists());
        fs::remove_dir(archive.parent().unwrap()).unwrap();
    }

    #[test]
    fn resume_requires_real_bytes_for_the_selected_variant_and_valid_catalogue_path() {
        let archive = archive_for_test("index");
        let target = Target { emulator: Emulator::Pcsx2, serial: "SLUS-20743".into(),
            textures: archive.parent().unwrap().to_owned(), binary: PathBuf::new(), root: PathBuf::new(), rom: PathBuf::new() };
        let work = target.textures.join(WORK);
        fs::create_dir(&work).unwrap();
        let main = Pack { name: "main.rar".into(), size: 4_670_187_925, sha1: "a".repeat(40), item: None };
        let other = Pack { name: "alt.rar".into(), size: 83, sha1: "b".repeat(40), item: None };
        let packs = Index::from([(target.serial.clone(), vec![main.clone(), other.clone()])]);
        let path = archive_path(&work, target.emulator, &main).unwrap();
        let parts = segments(&path, main.size);
        assert_eq!(parts.last().map(|(_, start, end)| (*end, end-start)), Some((main.size, 583_773_488)));
        assert!(!resumable(&packs, &target, None));
        fs::write(&parts[7].0, b"partial").unwrap();
        assert!(resumable(&packs, &target, None));
        assert!(!resumable(&packs, &target, Some("alt.rar")));
        assert!(!resumable(&packs, &target, Some("missing.rar")));
        let full = archive_path(&work, target.emulator, &other).unwrap();
        fs::write(full, [1; 83]).unwrap();
        assert!(resumable(&packs, &target, Some("alt.rar")));
        assert!(archive_path(&work, target.emulator, &Pack { sha1: "../".repeat(13) + "0", ..other }).is_none());
        fs::remove_dir_all(&target.textures).unwrap();
    }

    #[test]
    fn the_installed_variant_comes_from_the_local_marker_even_before_the_name_cache_is_committed() {
        let archive = archive_for_test("variant");
        let target = Target { emulator: Emulator::Pcsx2, serial: "SLUS-20743".into(),
            textures: archive.parent().unwrap().to_owned(), binary: PathBuf::new(), root: PathBuf::new(), rom: PathBuf::new() };
        let replacements = target.textures.join(&target.serial).join("replacements");
        fs::create_dir_all(&replacements).unwrap();
        assert_eq!(installed_state(&target), None);
        fs::write(replacements.join("sample.png"), b"sample").unwrap();
        assert_eq!(installed_state(&target), Some(State::Own));
        fs::write(marker_path(&target), br#"{"name":"chosen.rar","size":1,"sha1":"a"}"#).unwrap();
        assert_eq!(installed_state(&target), Some(State::Installed));
        assert_eq!(installed_name(&target).as_deref(), Some("chosen.rar"));
        fs::remove_dir_all(&target.textures).unwrap();
    }

    #[test]
    fn cancelled_lookup_cannot_commit_or_block_the_next_texture_pack() {
        let (lease, flag) = reserve("first", false).unwrap();
        assert!(!emulation_texture_cancel("next".into()));
        assert!(emulation_texture_cancel("first".into()));
        assert!(flag.load(Ordering::Acquire));
        assert!(begin_commit().is_err());
        drop(lease);
        let (_lease, next) = reserve("next", false).unwrap();
        assert!(!next.load(Ordering::Acquire));
        begin_commit().unwrap();
        assert!(!emulation_texture_cancel("next".into()));
    }

    #[test]
    fn a_library_row_keeps_the_game_name_apart_from_the_pack_name() {
        let row = LibraryPack { id: "custom:1".into(), name: "Beyond Good & Evil".into(), pack_name: Some("BGE HD Remaster".into()),
            textures: TextureInfo { state: State::Installed, serial: Some("SLUS-20763".into()), size: None, active: Some(true), name: None, choices: None } };
        let json = serde_json::to_value(&row).unwrap();
        assert_eq!(json["name"], "Beyond Good & Evil");
        assert_eq!(json["packName"], "BGE HD Remaster");
        assert_eq!(serde_json::to_string(&row).unwrap().matches("\"name\"").count(), 1);
    }

    #[test]
    fn the_list_is_read_by_serial_and_keeps_only_whole_entries() {
        let item = serde_json::json!({ "files": [
            { "name": "007 Everything or Nothing (USA) [SLUS-20751] HD Remaster.rar", "size": "1912856330", "sha1": "8616d480f10a86962008930020fb2f27e97229f2", "format": "RAR" },
            { "name": "Beyond Good & Evil (USA) [SLUS-20763] HD Remaster.rar", "size": "100", "sha1": "8616D480F10A86962008930020FB2F27E97229F2" },
            { "name": "Beyond Good & Evil (USA) [SLUS-20763] HD Remaster v2.rar", "size": "200", "sha1": "1116d480f10a86962008930020fb2f27e97229f2" },
            { "name": "No serial HD Remaster.rar", "size": "5", "sha1": "8616d480f10a86962008930020fb2f27e97229f2" },
            { "name": "../Climb [SLUS-20001].rar", "size": "5", "sha1": "8616d480f10a86962008930020fb2f27e97229f2" },
            { "name": "Short hash [SLUS-20002].rar", "size": "5", "sha1": "8616" },
            { "name": "pcsx2-hd-texture-packs_meta.xml", "size": "900", "sha1": "8616d480f10a86962008930020fb2f27e97229f2" },
        ] });
        let packs = parse_index(&item, Emulator::Pcsx2);
        assert_eq!(packs.len(), 2);
        assert_eq!(packs["SLUS-20751"][0].size, 1_912_856_330);
        // Both packs of one game are kept, the larger first.
        assert_eq!(packs["SLUS-20763"].len(), 2);
        assert_eq!(packs["SLUS-20763"][1].size, 100);
        assert_eq!(display_name(&packs["SLUS-20763"][0].name), "Beyond Good & Evil (USA) [SLUS-20763] HD Remaster v2");
        assert_eq!(packs["SLUS-20763"][0], Pack { name: "Beyond Good & Evil (USA) [SLUS-20763] HD Remaster v2.rar".into(), size: 200,
            sha1: "1116d480f10a86962008930020fb2f27e97229f2".into(), item: None });
        assert_eq!(pack_serial("Ape Escape 3 (USA) [SCUS-97501] HD Remaster.rar", Emulator::Pcsx2).as_deref(), Some("SCUS-97501"));
        assert_eq!(pack_serial("Black (USA) [HD Texture Pack by CCKrizalid v20221022].7z", Emulator::Pcsx2), None);
        assert_eq!(pack_serial("Chains of Olympus [UCUS98653] HD Remaster.rar", Emulator::Ppsspp).as_deref(), Some("UCUS98653"));
        assert_eq!(pack_serial("Chains of Olympus [UCUS98653] HD Remaster.rar", Emulator::Pcsx2), None);
    }

    #[test]
    fn the_replacements_folder_is_found_under_any_wrapper() {
        let root = std::env::temp_dir().join(format!("aster-texture-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let deep = root.join("Game (USA) [SLUS-20763] HD Remaster").join("slus-20763").join("replacements");
        fs::create_dir_all(&deep).unwrap();
        fs::create_dir_all(root.join("SLUS-20763")).unwrap();
        assert_eq!(replacements_in(&root, "SLUS-20763", 4), Some(deep));
        assert_eq!(replacements_in(&root, "SLUS-99999", 4), None);
        let _ = fs::remove_dir_all(&root);
    }
}
