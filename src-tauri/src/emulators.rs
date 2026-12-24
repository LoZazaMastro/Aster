//! Explicit emulator profiles and bounded imports into the existing custom game library.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "rom_discovery.rs"]
pub(crate) mod rom_discovery;
#[cfg(windows)]
#[path = "cemu_ready.rs"]
pub(crate) mod cemu_ready;
#[path = "ppsspp_video.rs"]
mod ppsspp_video;
#[path = "pcsx2_video.rs"]
pub(crate) mod pcsx2_video;
#[path = "emulator_ini.rs"]
pub(crate) mod emulator_ini;
#[path = "eden_game_improvements.rs"]
pub(crate) mod eden_game_improvements;
#[path = "eden_exit.rs"]
mod eden_exit;
#[path = "duckstation_video.rs"]
pub(crate) mod duckstation_video;
#[path = "azahar_video.rs"]
pub(crate) mod azahar_video;
#[path = "xbased_setup.rs"]
pub(crate) mod xbased_setup;
#[path = "emulation_textures.rs"]
pub(crate) mod emulation_textures;
#[path = "emulator_audio.rs"]
pub(crate) mod emulator_audio;
#[path = "emulator_motion.rs"]
pub(crate) mod emulator_motion;
#[path = "emulator_language.rs"]
pub(crate) mod emulator_language;
#[path = "emulator_native_settings.rs"]
pub(crate) mod native_settings;
#[path = "emulator_retro_login.rs"]
pub(crate) mod retro_login;
use native_settings::Overrides;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::model::{now, Game};
use crate::store::{AppState, CustomGame, Settings};

const MAX_FILES: usize = 1500;
const MAX_ENTRIES: usize = 30_000;
pub(crate) static IMPORTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static LIBRARY_REMOVALS: AtomicU64 = AtomicU64::new(0);

struct Preset {
    id: &'static str,
    executables: &'static [&'static str],
    systems: &'static [&'static str],
}

const DETECTABLE: &[Preset] = &[
    Preset { id: "retroarch", executables: &["retroarch.exe"], systems: &[] },
    Preset { id: "dolphin", executables: &["dolphin.exe"], systems: &["gamecube", "gc", "wii"] },
    Preset { id: "cemu", executables: &["cemu.exe"], systems: &["wiiu"] },
    Preset { id: "azahar", executables: &["azahar.exe"], systems: &["3ds"] },
    Preset { id: "eden", executables: &["eden.exe"], systems: &["switch"] },
    Preset { id: "vita3k", executables: &["vita3k.exe"], systems: &["vita", "psvita"] },
    Preset { id: "pcsx2", executables: &["pcsx2.exe", "pcsx2-qt.exe", "pcsx2-qtx64.exe", "pcsx2-qtx64-avx2.exe", "pcsx2-qtx64-sse4.exe"], systems: &["ps2"] },
    Preset { id: "rpcs3", executables: &["rpcs3.exe"], systems: &["ps3"] },
    Preset { id: "ppsspp", executables: &["ppssppwindows64.exe", "ppssppwindows.exe", "ppssppwindowsarm64.exe", "ppsspp.exe"], systems: &["psp"] },
    Preset { id: "mgba", executables: &["mgba.exe"], systems: &["gba", "gb", "gbc"] },
    Preset { id: "mesen", executables: &["mesen.exe", "mesen2.exe"], systems: &["nes", "fds", "snes"] },
    Preset { id: "snes9x", executables: &["snes9x.exe", "snes9x-x64.exe"], systems: &["snes"] },
    Preset { id: "mupen64plus", executables: &["mupen64plus-ui-console.exe", "mupen64plus.exe"], systems: &["n64"] },
    Preset { id: "melonds", executables: &["melonds.exe"], systems: &["nds"] },
    Preset { id: "duckstation", executables: &["duckstation-qt-x64-releaseltcg.exe", "duckstation-qt-arm64-releaseltcg.exe", "duckstation-qt-x64.exe", "duckstation-qt.exe", "duckstation.exe", "duckstationarm64.exe"], systems: &["psx", "ps1"] },
    Preset { id: "flycast", executables: &["flycast.exe"], systems: &["dreamcast"] },
    // xemu is no longer looked for (Andrea, 21 Dec): xbased plays the original Xbox. An xemu that is
    // already installed stays on disk exactly as it is.
    Preset { id: "xbased", executables: &["xbased.exe"], systems: &["xbox"] },
    Preset { id: "xenia", executables: &["xenia.exe", "xenia_canary.exe"], systems: &["xbox360"] },
    Preset { id: "mame", executables: &["mame.exe", "mame64.exe"], systems: &["mame", "arcade"] },
    Preset { id: "mednafen", executables: &["mednafen.exe"], systems: &["saturn"] },
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DiscoveredEmulator {
    preset: &'static str,
    executable: String,
    rom_folders: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    cores: BTreeMap<&'static str, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vita_apps: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    emulators: Vec<DiscoveredEmulator>,
    rpcs3_folders: Vec<String>,
    bios_folders: Vec<String>,
    emulation_roots: Vec<String>,
    rom_folders_by_preset: HashMap<String, Vec<String>>,
    rom_platforms: Vec<rom_discovery::RomPlatform>,
    rom_scan_truncated: bool,
}

impl Discovery {
    /// RPCS3 trophy folders found on this PC (E92 links one by itself).
    pub(crate) fn rpcs3_trophy_folders(&self) -> &[String] { &self.rpcs3_folders }
}

fn display_path(path: &Path) -> String {
    crate::library::real_path(&path.to_string_lossy())
}

fn list_child_dirs(root: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(root).into_iter().flatten().take(256).flatten()
        .filter(|entry| plain_child(entry))
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
}

fn existing_folders(paths: impl IntoIterator<Item = PathBuf>) -> Vec<String> {
    let mut seen = HashSet::new();
    paths.into_iter().filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.is_dir())
        .map(|path| display_path(&path))
        .filter(|path| seen.insert(path.to_ascii_lowercase()))
        .collect()
}

fn discover(
    shortcut_targets: impl IntoIterator<Item = PathBuf>,
    install_roots: &[PathBuf],
    executable_dirs: &[PathBuf],
    rom_roots: &[PathBuf],
    rpcs3_roots: &[PathBuf],
) -> Discovery {
    let mut candidates: Vec<_> = shortcut_targets.into_iter().collect();
    for root in install_roots {
        candidates.extend(DETECTABLE.iter().flat_map(|preset| {
            preset.executables.iter().map(move |file| root.join(file))
        }));
        for folder in list_child_dirs(root) {
            let name = folder.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            for preset in DETECTABLE.iter().filter(|preset| name.starts_with(preset.id) ||
                crate::emulator_maintenance::winget_install_package(preset.id).is_some_and(|package|
                    name.starts_with(&format!("{}_microsoft.winget.source_", package.to_ascii_lowercase())))) {
                candidates.extend(preset.executables.iter().map(|file| folder.join(file)));
            }
        }
    }
    for directory in executable_dirs {
        candidates.extend(DETECTABLE.iter().flat_map(|preset| {
            preset.executables.iter().map(move |file| directory.join(file))
        }));
    }

    let mut seen = HashSet::new();
    let mut emulators = Vec::new();
    let mut rpcs3_homes: Vec<_> = rpcs3_roots.iter().map(|path| path.join("dev_hdd0/home")).collect();
    for candidate in candidates {
        if !candidate.is_absolute() { continue; }
        let Some(name) = candidate.file_name().and_then(|name| name.to_str()) else { continue };
        let Some(preset) = DETECTABLE.iter().find(|preset| preset.executables.iter().any(|file| name.eq_ignore_ascii_case(file))) else { continue };
        let Ok(executable) = fs::canonicalize(candidate) else { continue };
        if !executable.is_file() || extension(&executable) != "exe" { continue; }
        let path = display_path(&executable);
        if !seen.insert(path.to_ascii_lowercase()) { continue; }
        let folder = executable.parent().unwrap_or(&executable);
        let mut roms = Vec::new();
        if preset.id == "rpcs3" {
            rpcs3_homes.push(folder.join("dev_hdd0/home"));
            roms.push(folder.join("dev_hdd0/game"));
            roms.extend(rpcs3_roots.iter().map(|path| path.join("dev_hdd0/game")));
        }
        roms.push(folder.join("roms"));
        for root in rom_roots {
            roms.extend(preset.systems.iter().map(|name| root.join(name)));
        }
        emulators.push(DiscoveredEmulator {
            preset: preset.id,
            executable: path,
            rom_folders: existing_folders(roms),
            cores: if preset.id == "retroarch" { crate::emulator_portable::retroarch_cores(folder) } else { BTreeMap::new() },
            vita_apps: (preset.id == "vita3k").then(|| crate::vita3k_trophies::app_directory(&executable))
                .flatten().map(|path| display_path(&path)),
        });
    }
    emulators.sort_by(|a, b| (a.preset, &a.executable).cmp(&(b.preset, &b.executable)));
    let trophies = rpcs3_homes.iter().flat_map(|home| {
        list_child_dirs(home).filter_map(|folder| crate::rpcs3_trophies::profile(&folder))
    });
    let mut rpcs3_folders = existing_folders(trophies);
    rpcs3_folders.sort();
    Discovery { emulators, rpcs3_folders, bios_folders: Vec::new(), emulation_roots: Vec::new(), rom_folders_by_preset: HashMap::new(), rom_platforms: Vec::new(), rom_scan_truncated: false }
}

fn environment_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute())
}

#[tauri::command]
pub async fn emulator_discover(app: AppHandle, root: Option<String>) -> Result<Discovery, String> {
    let documents = app.path().document_dir().ok();
    let configured = saved_profiles(&app.state::<AppState>().user.lock().unwrap().settings);
    tauri::async_runtime::spawn_blocking(move || {
        let user = environment_dir("USERPROFILE");
        let chosen = if let Some(root) = &root {
            let path = Path::new(root);
            if !path.is_absolute() || (cfg!(windows) && root.starts_with(r"\\")) { return Err("Choose a local emulation folder".to_owned()); }
            if path.ancestors().filter(|p| !p.as_os_str().is_empty()).any(|p| !rom_discovery::plain_path(p)) { return Err("Choose a local emulation folder".to_owned()); }
            Some(path.canonicalize().ok().filter(|path| path.is_dir()).ok_or("Choose a local emulation folder")?)
        } else { None };
        let mut emulation_roots = Vec::new();
        emulation_roots.extend(chosen.iter().cloned());
        emulation_roots.extend(chosen.as_deref().and_then(rom_discovery::emudeck_root).map(PathBuf::from));
        emulation_roots.extend(user.iter().map(|path| path.join("Emulation")));
        emulation_roots.extend(documents.iter().map(|path| path.join("Emulation")));
        #[cfg(windows)]
        for letter in b'C'..=b'Z' {
            use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
            let drive = format!("{}:\\", char::from(letter));
            let wide: Vec<u16> = drive.encode_utf16().chain([0]).collect();
            // Fixed disks and removable ones: games often live on a microSD or a USB drive.
            if matches!(unsafe { GetDriveTypeW(wide.as_ptr()) }, 2 | 3) {
                emulation_roots.push(PathBuf::from(drive).join("Emulation"));
            }
        }
        let emulation_roots = existing_folders(emulation_roots.into_iter().filter(|folder| folder.join("roms").is_dir()));
        let emulation: Vec<PathBuf> = emulation_roots.iter().map(PathBuf::from).collect();
        let local = environment_dir("LOCALAPPDATA");
        let roaming = environment_dir("APPDATA");
        let mut installs: Vec<_> = ["ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(|name| environment_dir(name)).collect();
        let winget_machine: Vec<_> = installs.iter().map(|path| path.join("WinGet/Packages")).collect();
        installs.extend(winget_machine);
        installs.extend(local.iter().map(|path| path.join("Programs")));
        installs.extend(local.iter().map(|path| path.join("Microsoft/WinGet/Packages")));
        installs.push(crate::emulator_portable::directory());
        installs.extend(roaming.iter().map(|path| path.join("EmuDeck/Emulators")));
        installs.extend(documents.iter().map(|path| path.join("Emulators")));
        installs.extend(emulation.iter().flat_map(|path| ["tools", "emulators"].map(|kind| path.join(kind))));
        installs.extend(user.iter().map(|path| path.join("EmuDeck/EmulationStation-DE/emulators")));
        installs.extend(user.iter().flat_map(|path| ["Emulators", "Emulation/tools", "RetroBat/emulators"].map(|folder| path.join(folder))));
        let mut roms: Vec<_> = documents.iter().map(|path| path.join("ROMs")).collect();
        roms.extend(user.iter().flat_map(|path| ["ROMs", "Emulation/roms", "RetroBat/roms"].map(|folder| path.join(folder))));
        roms.extend(emulation.iter().map(|path| path.join("roms")));
        let mut rpcs3: Vec<_> = local.iter().chain(roaming.iter()).map(|path| path.join("rpcs3")).collect();
        rpcs3.extend(emulation.iter().map(|path| path.join("storage/rpcs3")));
        let mut paths: Vec<_> = std::env::var_os("PATH").iter().flat_map(std::env::split_paths)
            .filter(|path| path.is_absolute()).take(120).collect();
        paths.extend(local.iter().map(|path| path.join("Microsoft/WinGet/Links")));
        let shortcuts = crate::apps::start_apps().into_iter().filter_map(|app| app.target.map(PathBuf::from));
        let mut result = discover(shortcuts, &installs, &paths, &roms, &rpcs3);
        for profile in configured {
            let Some(preset) = DETECTABLE.iter().find(|item| item.id == profile.preset) else { continue };
            let file = Path::new(&profile.executable);
            if !file.is_absolute() || !file.is_file() || extension(file) != "exe" { continue; }
            let executable = display_path(file);
            let cores = if preset.id == "retroarch" {
                crate::emulation_catalog::CONSOLES.iter().filter_map(|console| {
                    let path = configured_retroarch_core(&profile, console.id)?;
                    Some((console.id, display_path(&path)))
                }).collect()
            } else { BTreeMap::new() };
            if let Some(emulator) = result.emulators.iter_mut().find(|candidate| candidate.preset == preset.id
                && candidate.executable.eq_ignore_ascii_case(&executable)) {
                emulator.cores.extend(cores);
            } else {
                let vita_apps = (preset.id == "vita3k").then(|| crate::vita3k_trophies::app_directory(file))
                    .flatten().map(|path| display_path(&path));
                result.emulators.push(DiscoveredEmulator { preset: preset.id, executable, rom_folders: Vec::new(), cores, vita_apps });
            }
        }
        result.bios_folders = existing_folders(emulation.iter().map(|path| path.join("bios")));
        result.emulation_roots = emulation_roots;
        result.rom_folders_by_preset = DETECTABLE.iter().filter_map(|preset| {
            let paths = existing_folders(roms.iter().flat_map(|root| preset.systems.iter().map(move |name| root.join(name))));
            (!paths.is_empty()).then(|| (preset.id.to_owned(), paths))
        }).collect();
        if let Some(chosen) = chosen {
            let selected = display_path(&chosen);
            if !result.emulation_roots.iter().any(|path| path.eq_ignore_ascii_case(&selected)) { result.emulation_roots.insert(0, selected); }
            let has = |id| result.emulators.iter().any(|emulator| emulator.preset == id);
            let mesen_only = has("mesen") && !has("snes9x");
            for root in rom_discovery::rom_search_roots(&chosen) {
                let (platforms, truncated) = rom_discovery::scan(&root, mesen_only);
                result.rom_platforms.extend(platforms);
                result.rom_scan_truncated |= truncated;
            }
            result.rom_folders_by_preset.clear();
            for row in &result.rom_platforms {
                let folders = result.rom_folders_by_preset.entry(row.preset.to_owned()).or_default();
                if !folders.contains(&row.folder) { folders.push(row.folder.clone()); }
            }
            for emulator in &mut result.emulators {
                emulator.rom_folders = result.rom_folders_by_preset.get(emulator.preset).cloned().unwrap_or_default();
            }
        }
        Ok(result)
    }).await.map_err(|error| error.to_string())?
}

#[derive(Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    id: String,
    name: String,
    executable: String,
    extensions: Vec<String>,
    arguments: Vec<String>,
    kind: String,
    #[serde(default)]
    preset: String,
    #[serde(default)]
    bios_folder: Option<String>,
    #[serde(default)]
    auto_system_files: bool,
    #[serde(default)]
    psp_render_scale: Option<serde_json::Value>,
    psp_texture: Option<serde_json::Value>,
    dolphin_anisotropy: Option<serde_json::Value>,
    pcsx2_texture_filter: Option<serde_json::Value>,
    duckstation_texture_filter: Option<serde_json::Value>,
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum GraphicsPreset {
    Original,
    Sharp,
    Max,
}

impl GraphicsPreset {
    fn render_target(self) -> Option<(u32, u32)> {
        match self {
            Self::Original => None,
            Self::Sharp => Some((1920, 1080)),
            Self::Max => Some((3840, 2160)),
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(crate) struct GraphicsPreference {
    graphics: GraphicsPreset,
    #[serde(default)]
    widescreen: bool,
    #[serde(default)]
    crt: bool,
}

fn profile_graphics_override(settings: &crate::store::Settings, profile_id: &str) -> Option<GraphicsPreference> {
    let aster = settings.aster.as_ref()?;
    let profile = aster.get("emulatorProfiles").and_then(serde_json::Value::as_array)
        .and_then(|profiles| profiles.iter().find(|profile| profile.get("id").and_then(serde_json::Value::as_str) == Some(profile_id)));
    profile.and_then(|profile| profile.get("graphicsOverride"))
        .and_then(|value| GraphicsPreference::deserialize(value).ok())
}

fn default_emulator_graphics(settings: &crate::store::Settings) -> Option<GraphicsPreference> {
    settings.aster.as_ref()?.get("emulation").and_then(|value| GraphicsPreference::deserialize(value).ok())
}

fn graphics_preference(settings: &crate::store::Settings, profile_id: &str) -> Option<GraphicsPreference> {
    profile_graphics_override(settings, profile_id).or_else(|| default_emulator_graphics(settings))
}

fn native_general_value(
    profile: &Profile, preference: Option<GraphicsPreference>, key: &str,
) -> Option<String> {
    let preference = preference?;
    let size = preference.graphics.render_target();
    let scale = |base_x: u32, base_y: u32, max: u32| size.map_or(1, |(w, h)| (w / base_x).min(h / base_y).clamp(1, max));
    let wide = preference.widescreen;
    let value = match (profile.preset.as_str(), key) {
        ("pcsx2", "upscale_multiplier") => scale(640, 512, 12).to_string(),
        ("pcsx2", "AspectRatio") => "Auto 4:3/3:2".into(),
        ("pcsx2", "MaxAnisotropy") => (if preference.graphics == GraphicsPreset::Max { 8 } else { 0 }).to_string(),
        ("pcsx2", "EnableWideScreenPatches") => wide.to_string(),
        ("duckstation", "ResolutionScale") => scale(640, 512, 16).to_string(),
        ("duckstation", "AspectRatio") => (if wide { "16:9" } else { "Auto (Game Native)" }).into(),
        ("duckstation", "WidescreenHack") => wide.to_string(),
        ("ppsspp", "InternalResolution") => profile.psp_render_scale.as_ref().and_then(serde_json::Value::as_u64)
            .filter(|value| *value <= 10).map_or_else(|| scale(480, 272, 10).to_string(), |value| value.to_string()),
        ("azahar", "resolution_factor") => size.map_or(1, |(_, height)| height.div_ceil(480).clamp(1, 18)).to_string(),
        ("xbased", "scale") => xbased_setup::scale(size).to_string(),
        ("xbased", "video#10000") => u8::from(wide).to_string(),
        ("xbased", "video#20000") => "1".into(),
        ("xbased", "video#40000") => "0".into(),
        ("xbased", "aspect") => "auto".into(),
        ("xbased", "crt") => (if preference.crt { "2" } else { "0" }).into(),
        ("xbased", "upscale") => xbased_setup::sharpness(preference.graphics).0.into(),
        ("xbased", "aniso") => xbased_setup::sharpness(preference.graphics).1.into(),
        ("dolphin", "InternalResolution") => scale(640, 528, 12).to_string(),
        ("dolphin", "AspectRatio") => u8::from(wide).to_string(),
        ("dolphin", "MaxAnisotropy") => profile.dolphin_anisotropy.as_ref().and_then(serde_json::Value::as_i64)
            .filter(|value| (-1..=4).contains(value)).unwrap_or(match preference.graphics {
                GraphicsPreset::Original => 0, GraphicsPreset::Sharp => -1, GraphicsPreset::Max => 3,
            }).to_string(),
        ("xenia", "draw_resolution_scale_x" | "draw_resolution_scale_y") => scale(1280, 720, 7).to_string(),
        ("xenia", "present_letterbox") => (!wide).to_string(),
        ("flycast", "rend.Resolution") => flycast_render_height(preference, size).to_string(),
        ("flycast", "rend.WideScreen") => (if wide { "yes" } else { "no" }).into(),
        ("retroarch", "video_smooth") => "false".into(),
        ("retroarch", "video_force_aspect") => "true".into(),
        ("retroarch", "aspect_ratio_index") => (if wide { 1 } else { 22 }).to_string(),
        ("retroarch", "video_scale_integer") => (!wide && preference.graphics != GraphicsPreset::Max).to_string(),
        _ => return None,
    };
    Some(value)
}

fn game_graphics_override(user: &crate::store::UserData, id: &str) -> Option<GraphicsPreference> {
    user.meta.get(id)?.emulation_graphics.as_ref().and_then(|value| GraphicsPreference::deserialize(value).ok())
}

fn ensure_emulator_flag(args: &mut Vec<String>, aliases: &[&str], option: &str) {
    let already_set = args.iter().take_while(|arg| arg.as_str() != "--").any(|arg|
        aliases.contains(&arg.split('=').next().unwrap_or_default()));
    if !already_set { args.insert(0, option.to_owned()); }
}

fn apply_single_window_options(preset: &str, args: &mut Vec<String>) {
    match preset {
        "duckstation" | "pcsx2" => {
            ensure_emulator_flag(args, &["-batch"], "-batch");
            ensure_emulator_flag(args, &["-fullscreen"], "-fullscreen");
        }
        "ppsspp" | "melonds" => {
            ensure_emulator_flag(args, &["--fullscreen"], "--fullscreen");
        }
        "mupen64plus" => {
            if !args.iter().any(|arg| arg.to_ascii_lowercase().starts_with("video-general[fullscreen]")) {
                ensure_emulator_flag(args, &["--fullscreen", "--windowed"], "--fullscreen");
            }
        }
        "mgba" => ensure_emulator_flag(args, &["-f", "--fullscreen"], "-f"),
        "snes9x" => ensure_emulator_flag(args, &["-fullscreen"], "-fullscreen"),
        "mesen" => {
            ensure_emulator_flag(args, &["--fullscreen"], "--fullscreen");
            args.retain(|arg| !arg.starts_with("--Preferences.ConfirmExitResetPower="));
            args.insert(0, "--Preferences.ConfirmExitResetPower=false".into());
        }
        // xbased reads `name=value` options on its command line; the last one wins.
        // It is only ever shown full screen, whatever an older profile says.
        "xbased" => {
            args.retain(|arg| !arg.starts_with("fullscreen=") && arg != "fullscreen");
            args.insert(0, "fullscreen=1".into());
        }
        _ => {}
    }
}

// Rice defaults to a 640x480 output even in fullscreen. Leave non-default
// sizes and unreadable/ambiguous native settings under the player's control.
fn mupen_default_output(config: &str) -> bool {
    let value = |key| emulator_ini::optional_windows_value(config, "Video-General", key);
    matches!((value("ScreenWidth"), value("ScreenHeight")),
        (Some(None), Some(None)) | (Some(Some("640")), Some(Some("480"))))
}

fn mupen_output_size(app: &AppHandle, args: &[String]) -> Option<(u32, u32)> {
    let dir = match args.iter().rposition(|arg| arg == "--configdir") {
        Some(index) => PathBuf::from(args.get(index + 1)?),
        None => app.path().config_dir().ok()?.join("Mupen64Plus"),
    };
    if !dir.is_absolute() { return None; }
    let file = dir.join("mupen64plus.cfg");
    if file.try_exists().ok()? {
        if !rom_discovery::plain_path(&file) || !file.is_file() { return None; }
        let config = crate::emulator_bios::read_firmware_config(&file, "Mupen64Plus").ok()??;
        if !mupen_default_output(&config) { return None; }
    }
    crate::display_modes::launch_resolution(app)
}

fn configure_mupen_launch(args: &mut Vec<String>, extra: Vec<String>, output: impl FnOnce(&[String]) -> Option<(u32, u32)>) {
    // The console UI only recognizes a ROM in the last argument.
    let end = args.len() - 1;
    args.splice(end..end, extra);
    let options = &args[..args.len() - 1];
    if options.iter().any(|arg| {
        let name = arg.split('=').next().unwrap_or_default();
        matches!(name, "--windowed" | "--resolution") ||
            ["Video-General[ScreenWidth]", "Video-General[ScreenHeight]", "Video-General[Fullscreen]"]
                .iter().any(|key| name.trim().eq_ignore_ascii_case(key))
    }) { return; }
    let Some((width, height)) = output(options) else { return };
    if width == 0 || height == 0 { return; }
    ensure_emulator_flag(args, &["--nosaveoptions"], "--nosaveoptions");
    args.splice(0..0, ["--resolution".into(), format!("{width}x{height}")]);
}

fn apply_dolphin_graphics(
    args: &mut Vec<String>, preference: Option<GraphicsPreference>, width: u32, height: u32, custom_anisotropy: Option<i64>, native: &Overrides,
) {
    let custom_anisotropy = custom_anisotropy.filter(|value| (-1..=4).contains(value));
    let mut values = Vec::new();
    if let Some(preference) = preference {
        // Dolphin's EFB is at most 640×528 at 1×. Keep integer scaling within the render target.
        let scale = if preference.graphics == GraphicsPreset::Original { 1 } else {
            (width / 640).min(height / 528).clamp(1, 12)
        };
        values.extend([
            ("Graphics.Settings.InternalResolution", scale.to_string()),
            ("Graphics.Settings.AspectRatio", u8::from(preference.widescreen).to_string()),
            ("Dolphin.Display.Fullscreen", "True".to_owned()),
            ("Dolphin.Display.FullscreenDisplayRes", "Auto".to_owned()),
            ("Graphics.Settings.BorderlessFullscreen", "True".to_owned()),
        ]);
    }
    let anisotropy = custom_anisotropy.or_else(|| preference.map(|value| match value.graphics {
        GraphicsPreset::Original => 0,
        GraphicsPreset::Sharp => -1,
        GraphicsPreset::Max => 3,
    }));
    if let Some(anisotropy) = anisotropy {
        values.push(("Graphics.Enhancements.MaxAnisotropy", anisotropy.to_string()));
    }
    let insert_at = args.iter().position(|arg| arg == "--").unwrap_or(args.len());
    let supplied = &args[..insert_at];
    let explicit = supplied.iter().enumerate().filter_map(|(index, arg)| {
        if matches!(arg.as_str(), "-C" | "--config") {
            supplied.get(index + 1).map(String::as_str)
        } else {
            arg.strip_prefix("--config=").or_else(|| arg.strip_prefix("-C").filter(|arg| !arg.is_empty()))
        }
    }).filter_map(|value| value.split_once('=')?.0.split_once('.')).collect::<Vec<_>>();
    let additions: Vec<_> = values.into_iter().filter(|(key, _)| {
        let (system, field) = key.split_once('.').expect("Dolphin configuration key");
        let (section, name) = field.split_once('.').unwrap_or(("", field));
        !native.has(section, name)
            && !explicit.iter().any(|(custom_system, custom_field)| system == *custom_system && field.eq_ignore_ascii_case(custom_field))
    })
        .flat_map(|(key, value)| ["--config".to_owned(), format!("{key}={value}")]).collect();
    args.splice(insert_at..insert_at, additions);
}

fn managed_emulator_root(executable: &Path, preset: &str, name: &str) -> Option<PathBuf> {
    if !executable.file_name().is_some_and(|found| found.eq_ignore_ascii_case(name)) {
        return None;
    }
    let root = crate::emulator_portable::directory().join(preset).canonicalize().ok()?;
    let binary = executable.canonicalize().ok()?;
    (binary.parent() == Some(root.as_path())).then_some(root)
}

// Only a real portable directory beside the selected executable establishes ownership.
fn portable_rpcs3_root(binary: &Path) -> Option<PathBuf> {
    let binary = binary.canonicalize().ok()?;
    let root = binary.parent()?;
    let portable = root.join("portable");
    (portable.is_dir() && rom_discovery::plain_path(&portable)).then(|| root.to_owned())
}

const RPCS3_CONFIG_ERROR: &str = "Could not apply the PlayStation 3 settings";
const RPCS3_WINDOW_KEYS: [(&str, &str); 3] = [
    ("main_window", "confirmationBoxExitGame"),
    ("main_window", "infoBoxEnabledWelcome"),
    ("Localization", "language"),
];
const RPCS3_WINDOW_JOURNAL: &str = ".aster-window-session.json";

#[derive(serde::Serialize, serde::Deserialize)]
struct Rpcs3WindowSession {
    before: [Option<String>; RPCS3_WINDOW_KEYS.len()],
    applied: [Option<String>; RPCS3_WINDOW_KEYS.len()],
}

fn restore_rpcs3_window(directory: &Path) -> Result<(), &'static str> {
    let error = RPCS3_CONFIG_ERROR;
    if !directory.ancestors().all(rom_discovery::plain_path) { return Err(error); }
    let journal = directory.join(RPCS3_WINDOW_JOURNAL);
    let file = directory.join("CurrentSettings.ini");
    for path in [&journal, &file] {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() && rom_discovery::plain_path(path) => {},
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            _ => return Err(error),
        }
    }
    let Some(saved) = crate::emulator_bios::read_firmware_config(&journal, error)? else { return Ok(()); };
    let session: Rpcs3WindowSession = serde_json::from_str(&saved).map_err(|_| error)?;
    if session.before.iter().chain(&session.applied).flatten().any(|value|
        value.len() > 120 || value.contains(['\n', '\r', '\0'])) {
        return Err(error);
    }
    if let Some(current) = crate::emulator_bios::read_firmware_config(&file, error)? {
        let mut restored = current.clone();
        for ((group, key), (before, applied)) in RPCS3_WINDOW_KEYS.into_iter().zip(session.before.into_iter().zip(session.applied)) {
            let Some(applied) = applied else { continue };
            if emulator_ini::optional_windows_value(&current, group, key) != Some(Some(applied.as_str())) { continue; }
            match before {
                Some(value) => emulator_ini::set_or_add_windows(&mut restored, group, key, &value),
                None => emulator_ini::clear_windows(&mut restored, group, key),
            }.ok_or(error)?;
        }
        crate::emulator_bios::write_emulator_config(&file, Some(&current), &restored, error)?;
    }
    fs::remove_file(journal).map_err(|_| error)
}

fn configure_rpcs3_window(root: &Path, external: Option<&Path>) -> Result<Option<VideoCleanup>, &'static str> {
    let error = RPCS3_CONFIG_ERROR;
    let portable = root.join("portable");
    if !portable.is_dir() || !rom_discovery::plain_path(&portable) { return Ok(None); }
    let directory = portable.join("GuiConfigs");
    if !directory.exists() { fs::create_dir(&directory).map_err(|_| error)?; }
    if !directory.is_dir() || !rom_discovery::plain_path(&directory) { return Err(error); }
    if external.is_some() {
        restore_rpcs3_window(&directory)?;
    }
    let file = directory.join("CurrentSettings.ini");
    let original = crate::emulator_bios::read_firmware_config(&file, error)?;
    let mut next = original.clone().unwrap_or_default();
    let mut session = Rpcs3WindowSession { before: [None, None, None], applied: [None, None, None] };
    let defaults = [Some("false"), Some("false"), emulator_language::rpcs3_interface(root)];
    for (index, ((group, key), value)) in RPCS3_WINDOW_KEYS.into_iter().zip(defaults).enumerate() {
        let Some(value) = value else { continue };
        let before = emulator_ini::optional_windows_value(&next, group, key).ok_or(error)?;
        if before == Some(value) { continue; }
        session.before[index] = before.map(str::to_owned);
        session.applied[index] = Some(value.to_owned());
        emulator_ini::set_or_add_windows(&mut next, group, key, value).ok_or(error)?;
    }
    let cleanup = external.filter(|_| session.applied.iter().any(Option::is_some));
    if cleanup.is_some() {
        let saved = serde_json::to_string(&session).map_err(|_| error)?;
        crate::emulator_bios::write_emulator_config(&directory.join(RPCS3_WINDOW_JOURNAL), None, &saved, error)?;
    }
    crate::emulator_bios::store_firmware_config(&file, original.as_deref(), &next, error)?;
    Ok(cleanup.map(|binary| {
        let binary = binary.to_owned();
        Box::new(move || {
            if let Ok(_guard) = crate::emulator_bios::BIOS_IMPORT.lock() {
                if managed_binary_running(&binary).is_ok_and(|running| !running) {
                    if let Err(error) = restore_rpcs3_window(&directory) { crate::log::warn(error); }
                }
            }
        }) as VideoCleanup
    }))
}

pub(crate) fn managed_emulator(executable: &Path, preset: &str, name: &str, marker: &str) -> bool {
    managed_emulator_root(executable, preset, name).is_some_and(|root| root.join(marker).is_file())
}

fn xenia_config_from_cli<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    args.take_while(|arg| *arg != "--").any(|arg| {
        let (name, value) = arg.split_once('=').unwrap_or((arg, ""));
        matches!(name, "--config" | "--storage_root")
            || name == "--portable" && (value.eq_ignore_ascii_case("false") || value == "0")
    })
}

fn apply_xenia_graphics(args: &mut Vec<String>, preference: Option<GraphicsPreference>, size: Option<(u32, u32)>, native: &Overrides) {
    if xenia_config_from_cli(args.iter().map(String::as_str)) { return; }
    let flags: Vec<_> = args.iter().take_while(|arg| *arg != "--")
        .map(|arg| arg.split('=').next().unwrap_or_default()).collect();
    let mut defaults = Vec::new();
    if !flags.contains(&"--fullscreen") { defaults.push("--fullscreen=true".to_owned()); }
    if let Some(preference) = preference {
        if !flags.contains(&"--draw_resolution_scale_x") && !flags.contains(&"--draw_resolution_scale_y") {
            let (width, height) = size.unwrap_or_default();
            let scale = if preference.graphics == GraphicsPreset::Original { 1 } else { (width / 1280).min(height / 720).clamp(1, 7) };
            for key in ["draw_resolution_scale_x", "draw_resolution_scale_y"] {
                if !native.has("GPU", key) { defaults.push(format!("--{key}={scale}")); }
            }
        }
        if !native.has("Display", "present_letterbox") && !["--present_letterbox", "--present_safe_area_x", "--present_safe_area_y"].iter().any(|flag| flags.contains(flag)) {
            defaults.push(format!("--present_letterbox={}", !preference.widescreen));
        }
    }
    args.splice(0..0, defaults);
}

fn apply_cemu_fullscreen(args: &mut Vec<String>) {
    let supplied = args.iter().take_while(|arg| arg.as_str() != "--").any(|argument| {
        let lower = argument.to_ascii_lowercase();
        let name = lower.split('=').next().unwrap_or_default();
        matches!(name, "-f" | "--fullscreen" | "-fullscreen")
            || name.strip_prefix("-f").is_some_and(|value| {
                matches!(value, "0" | "1" | "yes" | "no" | "true" | "false" | "on" | "off")
            })
    });
    if !supplied {
        args.insert(0, "--fullscreen=true".to_owned());
    }
}

fn rpcs3_boot_argument(args: &[String]) -> Option<&str> {
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        if matches!(arg, "--config" | "--input-config" | "--game-screen" | "--user-id") {
            args.next();
        } else if !arg.starts_with('-') {
            return Some(arg);
        }
    }
    None
}

fn configure_rpcs3_launch(
    args: &mut Vec<String>, mut extra: Vec<String>, rom: &str, canonical_rom: &Path,
    root: &Path, data: Option<&Path>,
) -> &'static str {
    let separator = |items: &[String]| items.iter().position(|arg| arg == "--").unwrap_or(items.len());
    let mut profile_guest = args.split_off(separator(args));
    let game_guest = extra.split_off(separator(&extra));
    if !profile_guest.is_empty() && game_guest.is_empty() {
        profile_guest.append(&mut extra);
    } else {
        args.extend(extra);
    }
    let is_selected_rom = |arg: &str| {
        arg == rom || (!arg.starts_with(r"\\")
            && extension(Path::new(arg)) == extension(canonical_rom)
            && root.join(arg).canonicalize().is_ok_and(|path| path == canonical_rom))
    };
    if rpcs3_boot_argument(args).is_none() {
        if let Some(position) = profile_guest.iter().position(|arg| is_selected_rom(arg)) {
            args.push(profile_guest.remove(position));
        }
    }

    let native_mode = args.iter().any(|arg| {
        let option = arg.split('=').next().unwrap_or_default();
        matches!(option, "--headless" | "--big-picture" | "--decrypt" | "--installfw" | "--installpkg"
            | "--updating" | "--error" | "--help" | "--help-all" | "-h" | "--version" | "-v"
            | "--savestate" | "--last-savestate" | "--rsx-capture" | "--codecs")
    });
    let reason = match data {
        _ if native_mode => "native mode requested",
        _ if !rpcs3_boot_argument(args).is_some_and(is_selected_rom) => "boot argument not recognized",
        None => "firmware location could not be verified",
        Some(data) if !crate::emulator_bios::rpcs3_standard_vfs(data) => "custom or unreadable VFS",
        Some(data) if crate::emulator_bios::rpcs3_firmware_at(data).is_none() => "firmware missing",
        Some(_) => "firmware found, fullscreen and no GUI",
    };
    if reason == "firmware found, fullscreen and no GUI" {
        let defaults: Vec<_> = ["--no-gui", "--fullscreen"].into_iter()
            .filter(|option| !args.iter().any(|arg| arg == option))
            .map(str::to_owned).collect();
        args.splice(0..0, defaults);
    }
    if !profile_guest.is_empty() || !game_guest.is_empty() {
        args.push("--".into());
        args.extend(profile_guest.into_iter().skip(1));
        args.extend(game_guest.into_iter().skip(1));
    }
    reason
}

// Keep Mednafen's native fullscreen while the guide or dashboard is active.
// SDL otherwise minimizes the game and changes the display mode on focus loss.
// Only opt in for the stock Saturn command, never an arbitrary custom program.
#[cfg(windows)]
pub(crate) fn saturn_fullscreen(path: &Path, args: &[String], platform: Option<&str>, rom: Option<&str>) -> bool {
    platform == Some("saturn") && path.file_name().is_some_and(|s| s.eq_ignore_ascii_case("mednafen.exe"))
        && matches!(args, [flag, value, disc] if flag == "-video.fs" && value == "1"
            && !disc.is_empty() && Some(disc.as_str()) == rom)
}

pub(crate) const MAME_BGFX_FULLSCREEN_ARGS: [&str; 7] = [
    "-nowindow", "-noswitchres", "-video", "bgfx", "-bgfx_backend", "d3d11", "-nowriteconfig",
];

fn mame_default_game(template: &[String], rom: &Path, platform: Option<&str>) -> bool {
    platform == Some("arcade") && template == ["{romName}", "-rompath", "{romDir};roms"]
        && rom.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip") || ext.eq_ignore_ascii_case("7z"))
        && rom.file_stem().and_then(|stem| stem.to_str()).is_some_and(|name| {
            name.starts_with(|ch: char| ch.is_ascii_alphanumeric())
                && name.bytes().all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
        })
}

fn apply_mame_fullscreen(args: &mut Vec<String>, root: Option<&Path>, ini_dir: Option<&Path>, present: bool) {
    let bgfx = root.is_some_and(|root| mame_bgfx_allowed(args, root));
    // Point 316: an option set in the user's INIs stays theirs, because MAME lets the command line win.
    // Unknown when the launch names its own INI path, or when an INI can't be read.
    let custom = args.iter().any(|arg| matches!(arg.as_str(), "-inipath" | "-readconfig" | "-rc" | "-noreadconfig" | "-norc"));
    let user = ini_dir.filter(|_| !custom).and_then(|dir| mame_ini_options(dir, false));
    let bgfx = bgfx && !user.as_ref().is_some_and(mame_layout_conflict);
    if bgfx && present {
        // Keep the machine first for launch_curtain::mame_shortname. Aster sizes the
        // verified renderer without MAME minimizing its native fullscreen on blur.
        // Skip the machine description only. Keep MAME warnings and the selected aspect preference.
        // Point 320: each flag stays off when the user's INIs set its option, so their value is used.
        let options = user.unwrap_or_default();
        let flags: [&[&str]; 7] = [&["-window"], &["-maximize"], &["-noswitchres"], &["-skip_gameinfo"], &["-video", "bgfx"],
            &["-bgfx_backend", "d3d11"], &["-nowriteconfig"]];
        for flag in flags {
            if mame_keep_flag(flag[0], &options) { args.extend(flag.iter().map(|arg| arg.to_string())); }
        }
    } else {
        // launch_curtain::mame_shortname accepts only this exact prefix, and its -nowindow
        // would override a user's window setting. It goes in whole or not at all.
        let owned = user.as_ref().is_some_and(|options| ["window", "switchres", "video", "bgfx_backend", "writeconfig"]
            .iter().any(|option| options.contains_key(option)));
        if bgfx && !owned { args.splice(0..0, MAME_BGFX_FULLSCREEN_ARGS.map(str::to_owned)); }
        if !user.as_ref().is_some_and(|options| options.contains_key("window")) { args.push("-nowindow".into()); }
        if present && user.is_some_and(|options| !options.contains_key("skip_gameinfo")) { args.push("-skip_gameinfo".into()); }
    }
    args.push("-noconfirm_quit".into());
}

fn mame_bgfx_allowed(args: &[String], root: &Path) -> bool {
    let custom_layout = args.iter().any(|arg| matches!(arg.as_str(),
        "-inipath" | "-attach_window" | "-readconfig" | "-rc" | "-noreadconfig" | "-norc"));
    if custom_layout || !root.join("bgfx/chains/default.json").is_file() {
        return false;
    }

    mame_stock_layout(root, true)
}

fn mame_stock_layout(root: &Path, managed: bool) -> bool {
    // The distributed presets are under ini/presets. A user's root, parent,
    // driver and source INIs can set video options and retain native priority.
    // Point 316: only display options do. An INI with `keyboardprovider win32` alone keeps Aster's layout.
    // Point 320: and only display values Aster's window can't follow; `window 1` or `keepaspect 0` keep it.
    mame_ini_options(root, managed).is_some_and(|options| !mame_layout_conflict(&options))
}

// Values the INIs give each option Aster reads, under its first MAME name. Any file may set them,
// because Aster doesn't know the machine's source file, parent or screen type.
type MameIni = std::collections::BTreeMap<&'static str, std::collections::BTreeSet<String>>;

// Names and aliases from emuopts.cpp, osdobj_common.cpp and winopts.cpp in MAME 0.289. MAME matches
// them case-sensitively. A boolean also answers to "no" + name, but an INI line keeps its value either way.
const MAME_OPTIONS: [(&str, &str, bool); 33] = [
    ("window", "window", true), ("w", "window", true), ("maximize", "maximize", true), ("max", "maximize", true),
    ("switchres", "switchres", true), ("skip_gameinfo", "skip_gameinfo", true),
    ("keepaspect", "keepaspect", true), ("ka", "keepaspect", true), ("writeconfig", "writeconfig", true),
    ("wc", "writeconfig", true), ("readconfig", "readconfig", true), ("rc", "readconfig", true),
    ("video", "video", false), ("bgfx_backend", "bgfx_backend", false), ("bgfx_path", "bgfx_path", false),
    ("numscreens", "numscreens", false), ("attach_window", "attach_window", false), ("inipath", "inipath", false),
    ("screen", "screen", false), ("screen0", "screen0", false), ("screen1", "screen1", false),
    ("screen2", "screen2", false), ("screen3", "screen3", false),
    ("resolution", "resolution", false), ("r", "resolution", false), ("resolution0", "resolution0", false),
    ("r0", "resolution0", false), ("resolution1", "resolution1", false), ("r1", "resolution1", false),
    ("resolution2", "resolution2", false), ("r2", "resolution2", false), ("resolution3", "resolution3", false),
    ("r3", "resolution3", false),
];

// Defaults from the same MAME 0.289 tables. Andrea, 21 Dec: a full mame.ini from `mame -createconfig`
// writes every option at its default, so a value equal to the default counts as not chosen and
// Aster applies its own flags. A person who typed the default by hand gets the same result as MAME's.
fn mame_default(option: &str) -> Option<&'static str> {
    Some(match option {
        "window" | "switchres" | "skip_gameinfo" | "writeconfig" => "0",
        "maximize" | "keepaspect" | "readconfig" | "numscreens" => "1",
        "video" | "bgfx_backend" => "auto",
        "bgfx_path" => "bgfx",
        "attach_window" => "",
        "inipath" => ".;ini;ini/presets",
        _ if option.starts_with("screen") || option.starts_with("resolution") => "auto",
        _ => return None,
    })
}

fn mame_option(name: &str) -> Option<(&'static str, bool)> {
    let find = |name: &str| MAME_OPTIONS.iter().find(|(alias, ..)| *alias == name).map(|&(_, option, boolean)| (option, boolean));
    find(name).or_else(|| name.strip_prefix("no").and_then(find).filter(|&(_, boolean)| boolean))
}

// entry::validate: `istream >> int` must read 0 or 1, or MAME leaves the option as it was.
fn mame_boolean(value: &str) -> Option<&'static str> {
    let (negative, digits) = match value.strip_prefix(['+', '-']) {
        Some(rest) => (value.starts_with('-'), rest),
        None => (false, value),
    };
    let end = digits.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(digits.len());
    match digits[..end].trim_start_matches('0') {
        _ if end == 0 => None,
        "" => Some("0"),
        "1" if !negative => Some("1"),
        _ => None,
    }
}

// core_text_file::getc reads UTF-8 and UTF-16 byte order marks. UTF-32 counts as unreadable.
fn mame_ini_text(bytes: &[u8]) -> Option<String> {
    let utf16 = |rest: &[u8], big: bool| String::from_utf16_lossy(&rest.chunks_exact(2)
        .map(|pair| if big { u16::from_be_bytes([pair[0], pair[1]]) } else { u16::from_le_bytes([pair[0], pair[1]]) })
        .collect::<Vec<_>>());
    match bytes {
        [0, 0, 0xfe, 0xff, ..] | [0xff, 0xfe, 0, 0, ..] => None,
        [0xfe, 0xff, rest @ ..] => Some(utf16(rest, true)),
        [0xff, 0xfe, rest @ ..] => Some(utf16(rest, false)),
        [0xef, 0xbb, 0xbf, rest @ ..] => Some(String::from_utf8_lossy(rest).into_owned()),
        _ => Some(String::from_utf8_lossy(bytes).into_owned()),
    }
}

// core_options::parse_ini_file: CR or LF ends a line, a name needs a value after it,
// `#` outside quotes starts a comment, and the value loses its spaces and one pair of quotes.
fn mame_ini_lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let space = |ch: char| matches!(ch, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r');
    text.split(['\r', '\n']).filter_map(move |line| {
        let line = line.trim_start_matches(space);
        if line.starts_with('#') { return None; }
        let (name, data) = line.split_once(space)?;
        let mut quoted = false;
        let end = data.char_indices().find(|&(_, ch)| {
            if ch == '"' { quoted = !quoted; }
            ch == '#' && !quoted
        }).map_or(data.len(), |(index, _)| index);
        let value = data[..end].trim_matches(space);
        Some((name, value.strip_prefix('"').and_then(|inner| inner.strip_suffix('"')).unwrap_or(value)))
    })
}

// Point 320: values Aster's borderless window can't follow. MAME then keeps the user's layout, as in 316.
// A value equal to MAME's default behaves as no line at all.
fn mame_layout_conflict(options: &MameIni) -> bool {
    let other = |option: &str, safe: &[&str]| options.get(option)
        .is_some_and(|values| values.iter().any(|value| !safe.contains(&value.as_str())));
    other("window", &["1"]) || other("maximize", &["1"]) || other("video", &["bgfx"])
        || other("bgfx_backend", &["d3d11", "dx11"]) || other("numscreens", &["1"]) || other("readconfig", &["1"])
        || other("inipath", &[".;ini;ini/presets"]) || other("bgfx_path", &["bgfx"]) || other("attach_window", &[""])
        || options.keys().any(|option| (option.starts_with("screen") || option.starts_with("resolution")) && other(option, &["auto"]))
}

// Option values set by the INIs MAME reads from its folder. None when one can't be read.
fn mame_ini_options(root: &Path, managed: bool) -> Option<MameIni> {
    let mut options = MameIni::new();
    for folder in ["", "source", "ini", "ini/source"] {
        let files = match fs::read_dir(root.join(folder)) {
            Ok(files) => files,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        for file in files {
            let file = file.ok()?;
            let path = file.path();
            if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
                || managed && folder.is_empty() && file.file_name().eq_ignore_ascii_case("mame.ini")
                    && native_settings::mame_preferences_only(&path) { continue; }
            for (name, value) in mame_ini_lines(&mame_ini_text(&fs::read(&path).ok()?)?) {
                let Some((option, boolean)) = mame_option(name) else { continue; };
                let Some(value) = (if boolean { mame_boolean(value).map(str::to_owned) } else { Some(value.to_owned()) }) else { continue; };
                if mame_default(option) == Some(value.as_str()) { continue; }
                options.entry(option).or_default().insert(value);
            }
        }
    }
    Some(options)
}

// A flag Aster adds stays off when the user's INIs set that option under any of its names.
// -noconfirm_quit isn't in MAME_OPTIONS, so Aster keeps passing it.
fn mame_keep_flag(flag: &str, options: &MameIni) -> bool {
    flag.strip_prefix('-').and_then(mame_option).map_or(true, |(option, _)| !options.contains_key(option))
}

// Windows MAME minimizes fullscreen windows on WA_INACTIVE, including when
// opening the dashboard. For a stock Arcade launch, leave the external video
// and joystick providers alone and let Aster fit the verified renderer.
fn mame_external_window(binary: &Path, args: &[String], present: bool) -> Option<Vec<&'static str>> {
    let root = binary.parent()?;
    if !present || !binary.is_absolute() || !binary.file_name().is_some_and(|s| s.eq_ignore_ascii_case("mame.exe"))
        || rom_discovery::network_rom_path(binary) || !rom_discovery::plain_path(root)
        || !rom_discovery::plain_path(binary) || !binary.is_file() {
        return None;
    }
    // mame_default_game already checked the exact template, ROM and platform.
    // Only Aster's optional language pair may have been appended since then.
    let [_, flag, paths, tail @ ..] = args else { return None; };
    if flag != "-rompath" || !paths.ends_with(";roms") || paths.matches(';').count() != 1
        || !(tail.is_empty() || matches!(tail, [opt, lang] if opt == "-language" && !lang.is_empty() && !lang.starts_with('-')))
        || !root.join("bgfx/chains/default.json").is_file() || !mame_stock_layout(root, false) {
        return None;
    }
    let options = mame_ini_options(root, false)?;
    Some(["-window", "-maximize", "-noswitchres", "-keepaspect", "-skip_gameinfo", "-nowriteconfig", "-noconfirm_quit"]
        .into_iter().filter(|flag| mame_keep_flag(flag, &options)).collect())
}

fn flycast_render_height(preference: GraphicsPreference, monitor: Option<(u32, u32)>) -> u32 {
    const HEIGHTS: [u32; 13] = [240, 480, 720, 960, 1200, 1440, 1920, 2160, 2400, 2880, 3360, 3840, 4320];
    match (preference.graphics, monitor) {
        (GraphicsPreset::Original, _) | (_, None) => 480,
        (_, Some((width, height))) => {
            let fit_width = if preference.widescreen { width.saturating_mul(9) / 16 } else { width.saturating_mul(3) / 4 };
            HEIGHTS.into_iter().rfind(|value| *value <= height.min(fit_width)).unwrap_or(240)
        }
    }
}

fn configure_flycast_launch(
    args: &mut Vec<String>, rom: &str, canonical_rom: &Path, emulator: &Path,
    preference: Option<GraphicsPreference>, monitor: Option<(u32, u32)>, native: &Overrides,
) -> Result<(), &'static str> {
    let game_index = args.iter().position(|arg| {
        let candidate = Path::new(arg);
        if arg == rom { return true; }
        if arg.starts_with(r"\\") || !candidate.extension().zip(canonical_rom.extension())
            .is_some_and(|(candidate, canonical)| candidate.eq_ignore_ascii_case(canonical)) {
            return false;
        }
        let path = emulator.parent().unwrap_or(emulator).join(candidate);
        path.canonicalize().is_ok_and(|path| path == canonical_rom)
    });
    let Some(game_index) = game_index else { return Ok(()); };
    let mut additional = args.split_off(game_index + 1).into_iter();
    let game = args.pop().ok_or("Invalid launch options")?;
    let is_config = |arg: &str| matches!(arg, "-config" | "--config");
    if args.last().is_some_and(|arg| is_config(arg)) { return Err("Invalid launch options"); }
    // Flycast stops parsing options at the first ROM. Move only complete
    // configuration pairs, so a positional argument cannot replace the game.
    let mut trailing = Vec::new();
    while let Some(argument) = additional.next() {
        if is_config(&argument) {
            let config = additional.next().filter(|value| {
                value.split_once(':').is_some_and(|(section, rest)| {
                    !section.is_empty() && !section.starts_with('-')
                        && rest.split_once('=').is_some_and(|(key, _)| !key.is_empty())
                })
            }).ok_or("Invalid launch options")?;
            args.extend([argument, config]);
        } else {
            trailing.push(argument);
        }
    }
    if let Some(preference) = preference {
        let render = flycast_render_height(preference, monitor);
        let wide = preference.widescreen
            && !emulation_textures::game_enhancements::flycast_game::launch_uses_native_widescreen(emulator, canonical_rom);
        let wide = if wide { "yes" } else { "no" };
        // Keep explicit configuration later in argv so Flycast can honor it.
        let defaults: Vec<_> = [("rend.Resolution", render.to_string()), ("rend.WideScreen", wide.to_owned())]
            .into_iter().filter(|(key, _)| !native.has("config", key))
            .flat_map(|(key, value)| ["-config".to_owned(), format!("config:{key}={value}")]).collect();
        args.splice(0..0, defaults);
    }
    args.extend(["-config".into(), "window:fullscreen=yes".into()]);
    args.extend(flycast_pad_config(crate::guide::connected_pads().len(), native));
    args.push(game);
    args.extend(trailing);
    Ok(())
}

/// Andrea, 17 Dec: every emulator gets the connected pads as players, in connection order. Flycast gives each
/// Dreamcast port an SDL pad by index (SDL counts pads in the order they arrive): port A the first pad, port B
/// the second, and each connected pad's port gets a controller. Only for this launch; a choice made in Flycast
/// for a port stays.
fn flycast_pad_config(pads: usize, native: &Overrides) -> Vec<String> {
    (0..pads.min(4)).flat_map(|port| [
        (format!("maple_sdl_joystick_{port}"), port.to_string()),
        (format!("device{}", port + 1), "0".to_owned()),
    ]).filter(|(key, _)| !native.has("input", key))
        .flat_map(|(key, value)| ["-config".to_owned(), format!("input:{key}={value}")]).collect()
}

pub(crate) fn managed_binary_running(binary: &Path) -> std::io::Result<bool> {
    let target = binary.canonicalize()?;
    #[cfg(windows)]
    let sidecar = cemu_ready::managed_sidecar(&target)?;
    #[cfg(not(windows))]
    let sidecar: Option<PathBuf> = None;
    let binaries = std::iter::once(&target).chain(sidecar.iter());
    let mut processes = sysinfo::System::new();
    processes.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    Ok(processes.processes().values().any(|process| binaries.clone().any(|binary| {
        binary.file_name().is_some_and(|name| process.name().eq_ignore_ascii_case(name))
            && process.exe().map_or(true, |path| path.canonicalize().is_ok_and(|path| path.as_path() == binary.as_path()))
    })))
}

fn retroarch_driver(config: &str) -> Option<&str> {
    let config = config.trim_start_matches('\u{feff}');
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with("#include") {
            return None;
        }
        let Some((key, value)) = line.split_once('=') else { continue; };
        if key.trim() == "video_driver" {
            let value = value.trim();
            return match value.strip_prefix('"') {
                Some(quoted) => quoted.split_once('"').map(|(value, _)| value),
                None => value.split('#').next().map(str::trim),
            };
        }
    }
    Some("d3d11")
}

fn retroarch_shader(root: &Path) -> Option<String> {
    let mut config = String::new();
    File::open(root.join("retroarch.cfg")).ok()?.take(1024 * 1024).read_to_string(&mut config).ok()?;
    let preset = match retroarch_driver(&config)? {
        "gl" => "shaders_glsl/crt/crt-easymode.glslp",
        "glcore" | "d3d11" | "vulkan" => "shaders_slang/crt/crt-easymode.slangp",
        _ => return None,
    };
    let file = root.join("shaders").join(preset);
    file.is_file().then(|| display_path(&file))
}

fn retroarch_video(preference: GraphicsPreference, root: &Path, arguments: &[String], native: &Overrides) -> (String, Option<String>) {
    let explicit_shader = native.has("", "video_shader_enable") ||
        arguments.iter().any(|arg| arg == "--set-shader" || arg.starts_with("--set-shader="));
    let shader = (preference.crt && !explicit_shader).then(|| retroarch_shader(root)).flatten();
    let aspect = if preference.widescreen { 1 } else { 22 };
    let integer = !preference.widescreen && preference.graphics != GraphicsPreset::Max;
    let mut config = format!(
        "video_fullscreen = \"true\"\nvideo_windowed_fullscreen = \"true\"\n\
         video_fullscreen_x = \"0\"\nvideo_fullscreen_y = \"0\"\nvideo_smooth = \"false\"\n\
         video_force_aspect = \"true\"\naspect_ratio_index = \"{aspect}\"\nvideo_scale_integer = \"{integer}\"\n"
    );
    if !explicit_shader && (!preference.crt || shader.is_some()) {
        config.push_str(&format!("video_shader_enable = \"{}\"\n", shader.is_some()));
    }
    config = config.lines().filter(|line| line.split_once('=').is_none_or(|(key, _)| !native.has("", key.trim())))
        .map(|line| format!("{line}\n")).collect();
    (config, shader)
}

fn retroarch_append_config(args: &mut Vec<String>, overlay: &str) -> Result<(), String> {
    let mut selections = Vec::new();
    let mut config = None;
    let end = args.iter().position(|arg| arg == "--").unwrap_or(args.len());
    let mut index = 0;
    while index < end {
        let arg = &args[index];
        let start = index;
        index += 1;
        if arg == "--appendconfig" {
            config = args.get(index).map(String::as_str).filter(|path| !path.is_empty() && !path.starts_with("--"));
            if config.is_none() { return Err("Invalid launch options".into()); }
            index += 1;
            selections.push(start..index);
        } else if let Some(value) = arg.strip_prefix("--appendconfig=") {
            config = Some(value);
            selections.push(start..index);
        }
    }
    // The overlay only supplies Aster's chosen BIOS path and disables config saves
    // when an explicit user configuration takes care of the other preferences.
    let merged = config.filter(|path| !path.is_empty()).map_or_else(|| overlay.to_owned(), |path| format!("{path}|{overlay}"));
    // The pinned frontend stores this entire pipe-separated option in a 2048-byte buffer.
    if merged.len() >= 2048 { return Err("Invalid launch options".into()); }
    for selection in selections.into_iter().rev() {
        args.drain(selection);
    }
    args.splice(0..0, ["--appendconfig".to_owned(), merged]);
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rom {
    path: String,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scan {
    roms: Vec<Rom>,
    truncated: bool,
    #[serde(skip_serializing_if = "HashSet::is_empty")]
    missing_parts: HashSet<String>,
}

fn contained(path: &Path, root: &Path) -> Option<PathBuf> {
    let resolved = fs::canonicalize(path).ok()?;
    resolved.starts_with(root).then_some(resolved)
}

fn plain_child(entry: &fs::DirEntry) -> bool {
    let Ok(kind) = entry.file_type() else { return false };
    if !kind.is_dir() && !kind.is_file() { return false; }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // A reparse point can carry a junction or a mount to a different data root.
        if entry.metadata().map_or(true, |meta| meta.file_attributes() & 0x400 != 0) { return false; }
    }
    true
}

fn extension(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase()
}

impl Profile {
    /// Formats the emulator Aster manages reads today, from the console catalog. A managed profile keeps
    /// the list it was saved with (often only the formats found at setup), so a format added later, such
    /// as DuckStation's playlists, would otherwise leave those games out of the library on every console.
    fn managed_formats(&self) -> impl Iterator<Item = &'static str> + '_ {
        let managed = self.auto_system_files && self.kind == "files" && !matches!(self.preset.as_str(), "" | "retroarch" | "custom");
        crate::emulation_catalog::CONSOLES.iter()
            .filter(move |console| managed && console.id != "switch" && (console.default_emulator == self.preset
                || console.alternatives.contains(&self.preset.as_str()) || console.legacy_preset == Some(self.preset.as_str())))
            .flat_map(|console| console.unique_extensions.iter().chain(console.shared_extensions).copied())
    }

    fn reads_format(&self, extension: &str) -> bool {
        let extension = extension.trim_start_matches('.');
        self.extensions.iter().any(|supported| supported.trim().trim_start_matches('.').eq_ignore_ascii_case(extension))
            || self.managed_formats().any(|format| format.eq_ignore_ascii_case(extension))
    }

    fn validate(&self, require_executable: bool) -> Result<HashSet<String>, String> {
        if self.id.is_empty() || self.id.len() > 120 || self.name.trim().is_empty() || self.name.len() > 160 ||
            !matches!(self.kind.as_str(), "files" | "rpcs3") || self.extensions.len() > 48 ||
            self.arguments.len() > 24 || self.arguments.iter().any(|arg| arg.len() > 1024 || arg.chars().any(char::is_control)) ||
            !self.arguments.iter().any(|arg| ["{rom}", "{romName}", "{romDir}"].iter().any(|slot| arg.contains(slot))) {
            return Err("Invalid emulator profile".into());
        }
        if require_executable || !self.executable.is_empty() {
            let executable = Path::new(&self.executable);
            if !executable.is_absolute() || !executable.is_file() || extension(executable) != "exe" {
                return Err("Choose the emulator executable".into());
            }
        }
        let extensions = disc_formats(self);
        if self.kind == "files" && extensions.is_empty() || extensions.iter().any(|ext|
            ext.is_empty() || ext.len() > 12 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) ||
            matches!(ext.as_str(), "exe" | "dll" | "bat" | "cmd" | "ps1" | "lnk" | "url" | "msi" | "sys" | "scr")) {
            return Err("Invalid game file extensions".into());
        }
        Ok(extensions)
    }

    fn game_arguments(&self, rom: &Path) -> Result<Vec<String>, String> {
        if self.preset != "vita3k" { return Ok(self.launch_arguments(rom)); }
        let title = crate::vita3k_launch::title(rom).ok_or("The selected file is not a supported ROM")?;
        if extension(rom) == "bin" && rom.parent().and_then(crate::vita3k_launch::installed).is_some() {
            crate::vita3k_launch::launch(Path::new(&self.executable), rom, Some(&title.id))?;
        }
        Ok(crate::vita3k_launch::installed_arguments(&title.id))
    }

    fn launch_arguments(&self, rom: &Path) -> Vec<String> {
        let dir = rom.parent().unwrap_or(rom).to_string_lossy();
        let path = rom.to_string_lossy();
        let name = rom.file_stem().unwrap_or_default().to_string_lossy();
        self.arguments.iter().map(|arg| {
            let mut rest = arg.as_str();
            let mut filled = String::new();
            while let Some(pos) = rest.find('{') {
                filled.push_str(&rest[..pos]);
                rest = &rest[pos..];
                if let Some(next) = rest.strip_prefix("{rom}") { filled.push_str(&path); rest = next; }
                else if let Some(next) = rest.strip_prefix("{romDir}") { filled.push_str(&dir); rest = next; }
                else if let Some(next) = rest.strip_prefix("{romName}") { filled.push_str(&name); rest = next; }
                else { filled.push('{'); rest = &rest[1..]; }
            }
            filled.push_str(rest);
            filled
        }).collect()
    }
}

fn file_title(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().trim().chars().take(180).collect()
}

pub(crate) fn ps3_text(bytes: &[u8], wanted: &[u8]) -> Option<String> {
    fn field(bytes: &[u8], offset: usize) -> Option<usize> {
        Some(u32::from_le_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?) as usize)
    }
    if bytes.get(..4)? != b"\0PSF" { return None; }
    let (keys, values, count) = (field(bytes, 8)?, field(bytes, 12)?, field(bytes, 16)?);
    if count > 1000 || keys < 20 + 16 * count || values < keys || values > bytes.len() { return None; }
    for i in 0..count {
        let at = 20 + 16 * i;
        let off = u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as usize;
        let start = keys.checked_add(off)?;
        if start >= values { continue; }
        if bytes.get(start..values)?.split(|b| *b == 0).next()? != wanted { continue; }
        let format = u16::from_le_bytes(bytes.get(at + 2..at + 4)?.try_into().ok()?);
        let len = field(bytes, at + 4)?;
        if !matches!(format, 0x0004 | 0x0204) || len == 0 || len > field(bytes, at + 8)? { return None; }
        let start = values.checked_add(field(bytes, at + 12)?)?;
        let data = bytes.get(start..start.checked_add(len)?)?;
        let text = match data.iter().position(|&byte| byte == 0) {
            Some(end) => &data[..end],
            None if format == 0x0004 => data,
            None => return None,
        };
        return Some(String::from_utf8_lossy(text).trim().chars().take(180).collect());
    }
    None
}

fn read_text(path: &Path, max: usize) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    File::open(path).ok()?.take((max + 1) as u64).read_to_end(&mut data).ok()?;
    (data.len() <= max).then_some(data)
}

/// PARAM.SFO categories that are not games of their own: "GD" game data (updates, DLC and data
/// installed next to a disc game, often with a patched EBOOT.BIN), "2D" data of a PS2 classic,
/// and "SD" / "MS" save data.
pub(super) fn ps3_playable(category: &str) -> bool {
    !matches!(category.trim().to_ascii_uppercase().as_str(), "GD" | "2D" | "SD" | "MS")
}

/// A PARAM.SFO that says it is an update, data or a save, not a game.
pub(super) fn ps3_not_a_game(sfo: &[u8]) -> bool {
    ps3_text(sfo, b"CATEGORY").is_some_and(|category| !ps3_playable(&category))
}

fn ps3_games(path: &Path, root: &Path) -> Option<Rom> {
    let boot = contained(&path.join("USRDIR").join("EBOOT.BIN"), root)?;
    if !boot.is_file() { return None; }
    let metadata = contained(&path.join("PARAM.SFO"), root)?;
    let bytes = read_text(&metadata, 65_536)?;
    if ps3_not_a_game(&bytes) { return None; }
    let fallback = if path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("PS3_GAME")) {
        path.parent().map(file_title).unwrap_or_default()
    } else { file_title(path) };
    let title = ps3_text(&bytes, b"TITLE").filter(|name| !name.is_empty()).unwrap_or(fallback);
    Some(Rom { path: crate::library::real_path(&boot.to_string_lossy()), name: title })
}

fn descriptor_refs(path: &Path, root: &Path) -> Option<Vec<String>> {
    descriptor_refs_checked(path, root, false)
}

fn disc_descriptor(format: &str) -> bool {
    matches!(format, "cue" | "m3u" | "m3u8" | "gdi" | "ccd")
}

fn disc_text(bytes: &[u8]) -> Option<std::borrow::Cow<'_, str>> {
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return encoding_rs::UTF_16LE.decode_without_bom_handling_and_without_replacement(rest);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return encoding_rs::UTF_16BE.decode_without_bom_handling_and_without_replacement(rest);
    }
    Some(match std::str::from_utf8(bytes) {
        Ok(text) => std::borrow::Cow::Borrowed(text.trim_start_matches('\u{feff}')),
        Err(_) => encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes).0,
    })
}

fn gdi_track(line: &str) -> Option<&str> {
    let mut fields = line;
    for _ in 0..4 {
        let (number, rest) = fields.split_once(char::is_whitespace)?;
        number.parse::<u64>().ok()?;
        fields = rest.trim_start();
    }
    let (name, offset) = if let Some(quoted) = fields.strip_prefix('"') {
        quoted.split_once('"')?
    } else {
        fields.split_once(char::is_whitespace)?
    };
    offset.trim().parse::<u64>().ok()?;
    Some(name)
}

fn descriptor_refs_checked(path: &Path, root: &Path, strict_local: bool) -> Option<Vec<String>> {
    let kind = extension(path);
    let parent = path.parent()?;
    let bytes = read_text(path, 64 * 1024)?;
    let text = disc_text(&bytes)?;
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'));
    let expected_gdi = if kind == "gdi" {
        Some(lines.next()?.parse::<usize>().ok().filter(|n| (1..=256).contains(n))?)
    } else { None };
    let ccd_siblings = ["img", "sub"].map(|ext| path.with_extension(ext));
    let ccd_names = ccd_siblings.iter().filter(|entry| extension(entry) != "sub" || entry.exists())
        .filter_map(|entry| entry.file_name().and_then(|name| name.to_str()));
    let input: Box<dyn Iterator<Item = &str>> = if kind == "ccd" { Box::new(ccd_names) } else { Box::new(lines) };
    let mut refs = Vec::new();
    for line in input {
        let name = if kind == "cue" {
            let Some((directive, name)) = line.split_once(char::is_whitespace) else { continue };
            if !directive.eq_ignore_ascii_case("file") { continue; }
            let name = name.trim_start();
            if let Some(quoted) = name.strip_prefix('"') { quoted.split_once('"')?.0 }
            else { name.split_ascii_whitespace().next()? }
        } else if kind == "gdi" {
            gdi_track(line)?
        } else {
            line
        };
        if name.is_empty() || name.contains("://") || name.chars().any(char::is_control) || refs.len() == 256 { return None; }
        let relative = Path::new(name);
        if relative.has_root() || matches!(relative.components().next(), Some(std::path::Component::Prefix(_))) {
            return None;
        }
        let target = parent.join(relative);
        if strict_local && target.ancestors().filter(|part| !part.as_os_str().is_empty())
            .any(|part| !rom_discovery::plain_path(part)) { return None; }
        let path = contained(&target, root)?;
        if !path.is_file() || matches!(extension(&path).as_str(), "exe" | "lnk" | "url" | "m3u" | "m3u8" | "bat" | "cmd" | "ps1") {
            return None;
        }
        refs.push(crate::library::real_path(&path.to_string_lossy()));
    }
    (!refs.is_empty() && expected_gdi.is_none_or(|count| count == refs.len())).then_some(refs)
}

fn selected_rom_parts_available(path: &Path, root: &Path) -> bool {
    if !disc_descriptor(&extension(path)) { return true; }
    descriptor_refs_checked(path, root, true).is_some_and(|refs| refs.iter().all(|reference| {
        let reference = Path::new(reference);
        !matches!(extension(reference).as_str(), "cue" | "gdi" | "ccd")
            || descriptor_refs_checked(reference, root, true).is_some()
    }))
}

fn consolidate_discs(roms: &mut Vec<Rom>, root: &Path) -> HashSet<String> {
    let mut omitted = HashSet::new();
    let mut incomplete = HashSet::new();
    for rom in roms.iter() {
        let path = Path::new(&rom.path);
        if !disc_descriptor(&extension(path)) { continue; }
        let grouped = descriptor_refs(path, root).and_then(|refs| {
            let tracks = refs.iter().map(Path::new).filter(|path| matches!(extension(path).as_str(), "cue" | "gdi" | "ccd"))
                .map(|path| descriptor_refs(path, root)).collect::<Option<Vec<_>>>()?;
            Some(refs.into_iter().chain(tracks.into_iter().flatten()))
        });
        if let Some(parts) = grouped { omitted.extend(parts); }
        else { incomplete.insert(rom.path.clone()); }
    }
    roms.retain(|rom| !omitted.contains(&rom.path));
    incomplete
}

fn import_titles(dir: &Path, root: &Path, titles: &mut HashMap<PathBuf, String>) {
    let Some(file) = contained(&dir.join("gamelist.xml"), root) else { return; };
    let Some(bytes) = read_text(&file, 2 * 1024 * 1024) else { return; };
    let Ok(text) = std::str::from_utf8(&bytes) else { return; };
    let Ok(xml) = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')) else { return; };
    let head = xml.root_element();
    if !head.has_tag_name("gameList") { return; }
    for game in head.children().filter(|node| node.has_tag_name("game")).take(MAX_ENTRIES) {
        let value = |tag| game.children().find(|node| node.has_tag_name(tag))
            .and_then(|node| node.text()).unwrap_or_default().trim();
        let path = value("path");
        let name = value("name");
        if path.is_empty() || name.is_empty() || path.len() > 4096 || path.contains("://") ||
            path.chars().any(char::is_control) || name.chars().any(char::is_control) {
            continue;
        }
        let relative = Path::new(path);
        if relative.has_root() || matches!(relative.components().next(), Some(std::path::Component::Prefix(_))) {
            continue;
        }
        if let Some(file) = contained(&dir.join(relative), root).filter(|file| file.is_file()) {
            titles.insert(file, name.chars().take(180).collect());
        }
        if titles.len() == MAX_ENTRIES { return; }
    }
}

fn scan(root: &str, profile: &Profile, require_executable: bool) -> Result<Scan, String> {
    let extensions = profile.validate(require_executable)?;
    let gba_archives = gba_archive_profile(profile);
    let switch = (profile.preset == "eden").then(|| crate::emulation_catalog::console_by_id("switch")).flatten();
    let location = Path::new(root);
    if rom_discovery::network_rom_path(location) { return Err(rom_discovery::NETWORK_ROM_FOLDER.into()); }
    if !location.is_absolute() || (cfg!(windows) && root.starts_with(r"\\")) {
        return Err("Choose a local game folder".into());
    }
    let root = location.canonicalize().map_err(|_| "Couldn’t open game folder")?;
    if rom_discovery::network_rom_path(&root) { return Err(rom_discovery::NETWORK_ROM_FOLDER.into()); }
    if !root.is_dir() { return Err("Choose a local game folder".into()); }
    let mut todo: Vec<_> = rom_discovery::rom_search_roots(&root).collect();
    if todo.is_empty() { return Err("Choose a local game folder".into()); }
    let mut seen = 0;
    let mut roms = Vec::new();
    let mut titles = HashMap::new();
    let mut truncated = false;
    let mut add_on_folders = 0;
    'walk: while let Some(dir) = todo.pop() {
        if profile.kind == "files" && titles.len() < MAX_ENTRIES {
            import_titles(&dir, &root, &mut titles);
        }
        if profile.kind == "rpcs3" {
            if let Some(entry) = ps3_games(&dir, &root) {
                if roms.len() == MAX_FILES { truncated = true; break; }
                roms.push(entry);
                continue;
            }
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_ENTRIES || roms.len() == MAX_FILES { truncated = true; break 'walk; }
            if !plain_child(&entry) { continue; }
            let path = entry.path();
            if path.is_dir() {
                if rom_discovery::add_on_folder(&path) { add_on_folders += 1; }
                else if switch.is_none() || !rom_discovery::skipped_folder(&path, switch) { todo.push(path); }
            } else if profile.kind == "rpcs3" && extension(&path) == "iso" {
                if let Some(rom) = contained(&path, &root).and_then(|path| rom_discovery::ps3_iso(&path)) {
                    roms.push(rom);
                }
            } else if profile.kind == "files" && (extensions.contains(&extension(&path))
                || (gba_archives && matches!(extension(&path).as_str(), "zip" | "7z")))
            {
                let Some(resolved) = contained(&path, &root) else { continue };
                if profile_system_archive(profile, &resolved) { continue; }
                let Some(name) = profile_rom_title(profile, &extensions, &resolved) else { continue; };
                roms.push(Rom { path: crate::library::real_path(&resolved.to_string_lossy()), name });
            }
        }
    }
    for rom in &mut roms {
        if !titles.is_empty() {
            if let Some(title) = contained(Path::new(&rom.path), &root).and_then(|path| titles.get(&path)) {
                rom.name = title.clone();
            }
        }
    }
    if add_on_folders > 0 {
        crate::log::emulation("INFO", "import", "scan",
            format_args!("profile={} update_dlc_folders={add_on_folders} left out", profile.preset));
    }
    let missing_parts = consolidate_discs(&mut roms, &root);
    // The disc numbers are read from the full names above; what is shown is the game's name.
    // A numbered disc listed by itself keeps its number, so that two discs are not one name twice.
    for rom in &mut roms {
        let (name, _, disc) = rom_discovery::clean_title(&rom.name);
        rom.name = disc.map_or(name.clone(), |number| format!("{name} (Disc {number})"));
    }
    roms.sort_by_cached_key(|rom| (crate::library::sort_key(&rom.name), rom.path.to_ascii_lowercase()));
    Ok(Scan { roms, truncated, missing_parts })
}

fn import_key(path: &str, profile: &str) -> String {
    // FNV-1a gives a stable, non-secret identity across app versions and library rescans.
    let hash = profile.bytes().chain([0]).chain(path.bytes()).map(|b| b.to_ascii_lowercase())
        .fold(0xcbf29ce484222325u64, |hash, b| (hash ^ u64::from(b)).wrapping_mul(0x100000001b3));
    format!("emu-{hash:016x}")
}

#[tauri::command]
pub async fn emulator_install(app: AppHandle, preset: String, portable_only: Option<bool>) -> Result<(), String> {
    if let Some(package) = crate::emulator_portable::package(&preset) {
        let installed = crate::emulator_portable::install(app.clone(), package).await;
        // A new PCSX2 gets the newest Widescreen Patches right away.
        if installed.is_ok() && preset == "pcsx2" {
            crate::widescreen_patches::refresh_in_background_after(app, std::time::Duration::ZERO);
        }
        return installed;
    }
    if portable_only == Some(true) { return Err("Use the official emulator download".into()); }
    #[cfg(windows)]
    {
        static INSTALLER: std::sync::Mutex<()> = std::sync::Mutex::new(());
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;
        let package = crate::emulator_maintenance::winget_install_package(&preset).ok_or("Use the official emulator download")?;
        let home = std::env::var_os("LOCALAPPDATA").ok_or("Windows Package Manager unavailable")?;
        let executable = PathBuf::from(home).join("Microsoft").join("WindowsApps").join("winget.exe");
        if !executable.is_file() { return Err("Windows Package Manager unavailable".into()); }
        tauri::async_runtime::spawn_blocking(move || {
            let _installing = INSTALLER.try_lock().map_err(|_| "An emulator installation is already in progress")?;
            let status = std::process::Command::new(executable)
                .args(["install", "--id", package, "--exact", "--source", "winget", "--interactive", "--no-upgrade"])
                .creation_flags(CREATE_NEW_CONSOLE)
                .status().map_err(|_| "Windows Package Manager unavailable")?;
            // WinGet reports an existing installation separately when --no-upgrade is set.
            match status.code().map(|code| code as u32) {
                Some(0 | 0x8A15_0061 | 0x8A15_010D) => Ok(()),
                Some(0x8A15_0109 | 0x8A15_010A) => Err("Restart required".into()),
                Some(0x8A15_010C) => Err("Installation cancelled".into()),
                _ => Err("The emulator installation did not finish successfully".into()),
            }
        }).await.map_err(|error| error.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = preset;
        Err("Windows Package Manager unavailable".into())
    }
}

#[tauri::command]
pub async fn emulator_scan(root: String, profile: Profile) -> Result<Scan, String> {
    tauri::async_runtime::spawn_blocking(move || scan(&root, &profile, false)).await.map_err(|error| error.to_string())?
}

fn reviewed_rom_value<'a>(settings: &'a crate::store::Settings, path: &str, field: &str) -> Option<&'a serde_json::Value> {
    let path = path.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    settings.aster.as_ref()?.get("emulation")?.get(field)?.get(path)
}

pub(crate) fn reviewed_catalog_preferences(
    settings: &Settings,
) -> (crate::emulation_metadata::RomAssignments, crate::emulation_metadata::RomAssociations) {
    let preferences = settings.aster.as_ref().and_then(|aster| aster.get("emulation"));
    let fields = |key| preferences.and_then(|prefs| prefs.get(key)).and_then(serde_json::Value::as_object).into_iter().flatten();
    let assignments = fields("assignments").filter_map(|(path, value)| {
        let platform = value.as_str()?;
        crate::emulation_catalog::console_by_id(platform)?;
        Some((emulation_path_key(path), platform.to_owned()))
    }).collect();
    let associations = fields("associations").filter_map(|(path, value)| {
        Some((emulation_path_key(path), catalog_association(value)?))
    }).collect();
    (assignments, associations)
}

fn catalog_association(value: &serde_json::Value) -> Option<crate::emulation_metadata::CatalogId> {
    let platform = crate::emulation_catalog::console_by_id(value.get("platform")?.as_str()?)?.id;
    let id = value.get("databaseId")?.as_u64().filter(|id| (1..=9_007_199_254_740_991).contains(id))?;
    Some((platform, id))
}

fn stored_profile_console(settings: &Settings, profile_id: &str, preset: &str) -> Option<&'static str> {
    let console = |id| crate::emulation_catalog::console_by_id(id).map(|entry| entry.id);
    let active = settings.aster.as_ref().and_then(|aster| aster.get("emulatorProfiles"))
        .and_then(serde_json::Value::as_array).into_iter().flatten()
        .find(|entry| entry.get("id").and_then(serde_json::Value::as_str) == Some(profile_id));
    if let Some(id) = active.and_then(|entry| entry.get("platform")).and_then(serde_json::Value::as_str).and_then(console) {
        return Some(id);
    }
    let preset = active.and_then(|entry| entry.get("preset")).and_then(serde_json::Value::as_str).unwrap_or(preset);
    let mut consoles = crate::emulation_catalog::CONSOLES.iter()
        .filter(|entry| !preset.is_empty() && (entry.legacy_preset == Some(preset) || entry.default_emulator == preset || entry.alternatives.contains(&preset)));
    let first = consoles.next()?;
    consoles.next().is_none().then_some(first.id)
}

pub(crate) fn game_emulation_platform(game: &CustomGame, settings: &Settings) -> Option<&'static str> {
    let path = game.rom_path.as_deref()?;
    let assignment = reviewed_rom_value(settings, path, "assignments").and_then(serde_json::Value::as_str)
        .and_then(crate::emulation_catalog::console_by_id).map(|entry| entry.id);
    let profile = game.emulator_profile.as_deref()
        .and_then(|profile| stored_profile_console(settings, profile, ""));
    assignment.or(profile).or_else(|| {
        Path::new(path).parent()?.ancestors().take(16).find_map(|folder| {
            crate::emulation_catalog::console_by_alias(folder.file_name()?.to_str()?).map(|entry| entry.id)
        })
    })
}

/// Whether a saved record is the game's: one of its own console, or the record of another console the
/// player picked for it (a port of an older game on a newer console's emulator). That choice names the
/// console the game had then, so it stops counting once the game is moved to another one.
pub(crate) fn catalog_record_applies(
    settings: &Settings, game: &CustomGame, platform: Option<&str>, entry: &crate::store::EmulationCatalogMatch,
) -> bool {
    let Some(platform) = platform else { return false; };
    if platform == entry.console { return true; }
    let text = |value: &serde_json::Value, field| value.get(field).and_then(serde_json::Value::as_str).map(str::to_owned);
    game.rom_path.as_deref().and_then(|path| reviewed_rom_value(settings, path, "associations")).is_some_and(|saved| {
        text(saved, "chosenFor").as_deref() == Some(platform) && text(saved, "platform").as_deref() == Some(entry.console.as_str())
            && saved.get("databaseId").and_then(serde_json::Value::as_u64) == Some(entry.id)
    })
}

async fn exact_reviewed_catalog(
    ids: HashSet<crate::emulation_metadata::CatalogId>, offline: bool,
) -> Option<HashMap<crate::emulation_metadata::CatalogId, crate::emulation_metadata::ReviewMetadata>> {
    if ids.is_empty() { return Some(HashMap::new()); }
    let dir = crate::paths::get().cache().join("emulation");
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let archive = crate::emulation_metadata::catalog_archive(&dir, &cancelled, offline).await?;
    tauri::async_runtime::spawn_blocking(move || crate::emulation_metadata::exact_ids(&archive, &ids, &cancelled)).await.ok()?
}

fn catalog_match(console: &str, info: &crate::emulation_metadata::ReviewMetadata) -> crate::store::EmulationCatalogMatch {
    crate::store::EmulationCatalogMatch { id: info.database_id, console: console.to_owned(), title: info.lookup_title().to_owned(), year: info.year }
}

#[tauri::command]
pub(crate) async fn emulation_set_game_association(
    app: AppHandle, id: String, database_id: Option<u64>, platform: Option<String>,
) -> Result<Vec<Game>, String> {
    // The console to look the record up in, when the player picked another one than the game's own.
    let chosen = platform.as_deref().filter(|id| !id.is_empty())
        .map(|id| crate::emulation_catalog::console_by_id(id).map(|entry| entry.id).ok_or("Unknown emulation console"))
        .transpose()?;
    let source_id = id.strip_prefix("custom:").ok_or("Game not found")?;
    let state = app.state::<AppState>();
    let (path, configured) = {
        let user = state.user.lock().unwrap();
        let game = user.custom.iter().find(|entry| entry.id == source_id).ok_or("Game not found")?;
        (game.rom_path.clone().ok_or("Game not found")?, game_emulation_platform(game, &user.settings))
    };
    let inspect_path = path.clone();
    let (console, region) = tauri::async_runtime::spawn_blocking(move || {
        let read = rom_discovery::inspect_file(&inspect_path, None).ok();
        let region = |item: &rom_discovery::RomFileInspection| item.region().map(str::to_owned);
        read.as_ref().and_then(|item| item.metadata_identity().map(|(console, _)| (console, region(item))))
            .or_else(|| {
                let configured = configured?;
                rom_discovery::inspect_file(&inspect_path, Some(configured)).ok()
                    .and_then(|item| item.validated_console().map(|console| (console, region(&item))))
            })
    }).await.map_err(|_| "Could not read the selected ROM")?.ok_or("Choose a supported console")?;
    // Only the search moves to the other console: the game keeps its own, and with it its emulator.
    let own = configured.unwrap_or(console);
    let console = chosen.unwrap_or(console);
    let (catalog, prepared) = if let Some(database_id) = database_id {
        let key = (console, database_id);
        let mut found = exact_reviewed_catalog(HashSet::from([key]), crate::isolated_data_dir().is_some()).await;
        let record = found.as_mut().and_then(|found| found.remove(&key)).ok_or("Game not found on this console")?;
        let catalog = catalog_match(console, &record);
        // Point 199: the new record's original box, prepared as the scan prepares it. Clearing the old art
        // alone left the cover to SteamGridDB's portrait grid, and nothing fetched the box afterwards.
        let info = crate::emulation_review_artwork::prepared_record(&app, record, console, region.as_deref()).await;
        let art = crate::emulation_review_artwork::prepared_art(&info.covers, &info.square_covers, &info.backgrounds, &info.logos);
        (Some(catalog), Some(art))
    } else { (None, None) };
    {
        let mut cache = state.cache.lock().unwrap();
        let mut user = state.user.lock().unwrap();
        let unchanged = user.custom.iter().find(|entry| entry.id == source_id)
            .is_some_and(|game| game.rom_path.as_deref() == Some(path.as_str()) && game_emulation_platform(game, &user.settings) == configured);
        if !unchanged { return Err("The selected game has changed".into()); }
        let previous_settings = user.settings.clone();
        let previous_meta = user.meta.get(&id).cloned();
        let preferences = user.settings.aster.get_or_insert_with(|| serde_json::json!({}));
        if !preferences.is_object() { return Err("Could not save the selected game".into()); }
        let preferences = preferences.as_object_mut().unwrap().entry("emulation").or_insert_with(|| serde_json::json!({}));
        if !preferences.is_object() { return Err("Could not save the selected game".into()); }
        let preferences = preferences.as_object_mut().unwrap();
        let path_key = emulation_path_key(&path);
        let previous = preferences.entry("associations").or_insert_with(|| serde_json::json!({}));
        if !previous.is_object() { *previous = serde_json::json!({}); }
        let associations = previous.as_object_mut().unwrap();
        if let Some(entry) = &catalog {
            let mut saved = serde_json::json!({"platform":entry.console,"databaseId":entry.id});
            if entry.console != own { saved["chosenFor"] = own.into(); }
            associations.insert(path_key.clone(), saved);
        } else if associations.remove(&path_key).is_some() {
            for field in ["reviewCatalog", "verifiedTitles"] {
                if let Some(review) = preferences.get_mut(field).and_then(serde_json::Value::as_object_mut) {
                    review.remove(&path_key);
                }
            }
        }
        let meta = user.meta.entry(id.clone()).or_default();
        meta.emulation_catalog = catalog;
        meta.association = None;
        if let Err(error) = state.save_user_checked(&user) {
            user.settings = previous_settings;
            if let Some(meta) = previous_meta { user.meta.insert(id.clone(), meta); } else { user.meta.remove(&id); }
            return Err(error);
        }
        clear_rom_cache(&mut cache, &id);
        if let Some(art) = prepared.filter(|art| !art.is_empty()) {
            let mut resolved = crate::store::ResolvedArt::default();
            resolved.art = art;
            resolved.at = now();
            resolved.emulation_checked = true;
            resolved.aliases = true;
            cache.art.insert(id.clone(), resolved);
        }
        state.save_cache(&cache);
    }
    match database_id {
        Some(record) => crate::log::info(&format!("emulation: {id} ({own}) associated with record {record} of {console}")),
        None => crate::log::info(&format!("emulation: {id} ({own}) back to its automatic match")),
    }
    crate::cover_cache::schedule_import_art(app.clone(), vec![id]);
    Ok(crate::snapshot(&state))
}

fn clear_rom_cache(cache: &mut crate::store::Cache, id: &str) {
    cache.art.remove(id);
    cache.covers.remove(id);
    cache.local_meta.remove(id);
    cache.linked_cover_sources.remove(id);
    cache.linked_cover_associations.remove(id);
}

pub(crate) fn reviewed_emulation_name<'a>(settings: &'a Settings, rom: &str) -> Option<&'a str> {
    let title = reviewed_rom_value(settings, rom, "titles")?.as_str()?.trim();
    (!title.is_empty() && title.chars().count() <= 180 && !title.chars().any(char::is_control)).then_some(title)
}

fn reviewed_rom_title(settings: &crate::store::Settings, path: &str, field: &str) -> Option<String> {
    let name = reviewed_rom_value(settings, path, field)?.as_str()?.trim();
    (!name.is_empty() && name.chars().count() <= 180 && !name.chars().any(char::is_control))
        .then(|| name.to_owned())
}

fn reviewed_rom_entry(settings: &crate::store::Settings, path: &str) -> Option<crate::store::EmulationCatalogMatch> {
    let value = reviewed_rom_value(settings, path, "reviewCatalog")?;
    let entry: crate::store::EmulationCatalogMatch = serde_json::from_value(value.clone()).ok()?;
    (entry.id <= 9_999_999_999_999_999 && crate::emulation_catalog::console_by_id(&entry.console).is_some()
        && !entry.title.is_empty() && entry.title.chars().count() <= 180 && !entry.title.chars().any(char::is_control))
        .then_some(entry)
}

pub(crate) fn reviewed_rom_catalog(settings: &crate::store::Settings, path: &str) -> Option<crate::store::EmulationCatalogMatch> {
    reviewed_rom_entry(settings, path).filter(|entry| entry.id != 0)
}

fn apply_review_artwork(settings: &crate::store::Settings, path: &str, root: &Path, art: &mut crate::model::Art) -> bool {
    let Some(review) = reviewed_rom_value(settings, path, "reviewArtwork") else { return false; };
    let mut changed = false;
    for (field, slot) in [("square_cover", &mut art.square_cover), ("cover", &mut art.cover),
        ("hero", &mut art.hero), ("logo", &mut art.logo)] {
        if !slot.is_empty() { continue; }
        let Some(src) = review.get(field).and_then(serde_json::Value::as_str).filter(|src| src.len() <= 4096) else { continue; };
        let https = reqwest::Url::parse(src).is_ok_and(|url| url.scheme() == "https" && url.host_str().is_some()
            && url.username().is_empty() && url.password().is_none());
        if https || crate::replaced_media::review_artwork_file(root, Path::new(src)) {
            slot.push(src.to_owned());
            changed = true;
        }
    }
    changed
}

#[derive(serde::Deserialize)]
struct PreparedArtwork {
    covers: Vec<String>,
    #[serde(default)]
    square_covers: Vec<String>,
    backgrounds: Vec<String>,
    logos: Vec<String>,
}

struct RefreshImport<'a> {
    binding: &'a RefreshBinding,
    platform: &'a str,
    settings: &'a crate::store::Settings,
    prepared: &'a HashMap<String, &'a crate::emulation_metadata::ReviewMetadata>,
    removal_count: u64,
}

pub(crate) fn emulation_library_removed(settings: &Settings) -> bool {
    settings.aster.as_ref().and_then(|aster| aster.pointer("/emulation/libraryRemoved"))
        .and_then(serde_json::Value::as_bool) == Some(true)
}

pub(crate) fn set_emulation_library_removed(settings: &mut Settings, removed: bool) -> Result<(), String> {
    if removed {
        let aster = settings.aster.get_or_insert_with(|| serde_json::json!({})).as_object_mut().ok_or("Could not save changes")?;
        let emulation = aster.entry("emulation").or_insert_with(|| serde_json::json!({
            "graphics": "sharp", "widescreen": false, "crt": false, "roots": [],
        })).as_object_mut().ok_or("Could not save changes")?;
        emulation.insert("libraryRemoved".into(), serde_json::Value::Bool(true));
    } else if let Some(emulation) = settings.aster.as_mut().and_then(|aster| aster.get_mut("emulation"))
        .and_then(serde_json::Value::as_object_mut) {
        emulation.remove("libraryRemoved");
    }
    Ok(())
}

fn refresh_may_import(settings: &Settings, removal_count: u64) -> bool {
    !emulation_library_removed(settings) && LIBRARY_REMOVALS.load(Ordering::Acquire) == removal_count
}

fn imported_emulation_title(game: &CustomGame) -> bool {
    game.id.starts_with("emu-") && game.rom_path.is_some()
}

fn cached_emulation_title(game: &Game) -> bool {
    game.source == "custom" && game.source_id.starts_with("emu-") && game.emulated_title_path.is_some()
}

pub(crate) fn remove_stale_emulation_rows(games: &mut Vec<Game>, user: &crate::store::UserData) {
    let active: HashSet<_> = user.custom.iter().filter(|game| imported_emulation_title(game))
        .map(|game| game.id.as_str()).collect();
    games.retain(|game| !cached_emulation_title(game) || active.contains(game.source_id.as_str()));
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemovedEmulationLibrary {
    removed: usize,
    removed_ids: Vec<String>,
    settings: Settings,
}

#[tauri::command]
pub(crate) async fn remove_emulation_library(app: AppHandle) -> Result<RemovedEmulationLibrary, String> {
    let _themes = crate::replaced_media::THEME_DOWNLOADS.try_write()
        .map_err(|_| "Wait for the current theme download to finish")?;
    let _soundbites = crate::replaced_media::SOUNDBITE_DOWNLOADS.try_write()
        .map_err(|_| crate::replaced_media::SOUNDBITE_BUSY)?;
    let _importing = IMPORTS.lock().await;
    tauri::async_runtime::spawn_blocking(move || remove_emulated_catalog(&app.state::<AppState>()))
        .await.map_err(|_| "Could not save changes")?
}

fn remove_emulated_catalog(state: &AppState) -> Result<RemovedEmulationLibrary, String> {
    let mut cache = state.cache.lock().unwrap();
    let mut user = state.user.lock().unwrap();
    let mut removed_ids: Vec<_> = user.custom.iter().filter(|game| imported_emulation_title(game))
        .map(|game| format!("custom:{}", game.id)).chain(cache.library.iter()
            .filter(|game| cached_emulation_title(game)).map(|game| game.id.clone())).collect();
    removed_ids.sort_unstable();
    removed_ids.dedup();
    let roms = user.custom.iter().filter(|game| imported_emulation_title(game))
        .filter_map(|game| game.rom_path.as_deref()).chain(cache.library.iter().filter(|game| cached_emulation_title(game))
            .filter_map(|game| game.emulated_title_path.as_deref())).map(emulation_path_key).collect::<HashSet<_>>();
    let mut media = Vec::new();

    if !emulation_library_removed(&user.settings) || !removed_ids.is_empty() {
        let mut settings = user.settings.clone();
        set_emulation_library_removed(&mut settings, true)?;
        let retained = user.custom.iter().filter(|game| !imported_emulation_title(game)).cloned().collect();
        let previous_custom = std::mem::replace(&mut user.custom, retained);
        let previous_settings = std::mem::replace(&mut user.settings, settings);
        let previous_meta: Vec<_> = removed_ids.iter().filter_map(|id| user.meta.get(id).cloned().map(|meta| (id.clone(), meta))).collect();
        media = crate::replaced_media::remove_library_media(&mut user, &removed_ids, &roms, state.dir());
        if let Err(error) = state.save_user_checked(&user) {
            user.custom = previous_custom;
            user.settings = previous_settings;
            user.meta.extend(previous_meta);
            return Err(error);
        }
        LIBRARY_REMOVALS.fetch_add(1, Ordering::AcqRel);
    }

    let previous_len = cache.library.len();
    remove_stale_emulation_rows(&mut cache.library, &user);
    for id in &removed_ids {
        cache.art.remove(id);
        cache.covers.remove(id);
    }
    if cache.library.len() != previous_len || !removed_ids.is_empty() {
        state.save_cache(&cache);
    }
    drop(cache);
    crate::replaced_media::retire_library_media(state, &user, media);
    Ok(RemovedEmulationLibrary { removed: removed_ids.len(), removed_ids, settings: user.settings.clone() })
}

#[tauri::command]
pub async fn emulator_import(app: AppHandle, root: String, profile: Profile, paths: Vec<String>, single_file: Option<bool>) -> Result<Vec<Game>, String> {
    import_roms(&app, root, profile, paths, single_file == Some(true), None).await?;
    Ok(crate::snapshot(&app.state::<AppState>()))
}

async fn import_roms(app: &AppHandle, root: String, profile: Profile, paths: Vec<String>, direct: bool,
    refresh: Option<RefreshImport<'_>>,
) -> Result<(usize, bool), String> {
    if paths.is_empty() || paths.len() > MAX_FILES { return Err("Choose games to import".into()); }
    if direct && paths.len() != 1 { return Err("Choose a local ROM file".into()); }
    let profile_id = profile.id.clone();
    let profile_preset = profile.preset.clone();
    let new_only = refresh.is_some();
    let (proposed, mut incomplete) = tauri::async_runtime::spawn_blocking(move || {
        let roms = if new_only {
            paths.iter().flat_map(|path| selected_rom(&root, path, &profile).unwrap_or_default()).collect()
        } else if direct || matches!(profile.preset.as_str(), "eden" | "vita3k") {
            paths.iter().map(|path| selected_rom(&root, path, &profile))
                .collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect()
        } else {
            let result = scan(&root, &profile, true)?;
            if paths.iter().any(|path| result.missing_parts.contains(path)) {
                return Err("This game is missing one or more files".to_owned());
            }
            result.roms
        };
        let by_path: HashMap<_, _> = roms.into_iter().map(|rom| (rom.path, rom.name)).collect();
        let mut games = Vec::new();
        let mut keys = HashSet::new();
        let mut incomplete = false;
        let executable = crate::library::real_path(&profile.executable);
        let vita_storage = if profile.preset == "vita3k" {
            let storage = crate::vita3k_trophies::launch_storage(Path::new(&executable))?;
            Some(format!("vita|{}", display_path(&storage.canonicalize().unwrap_or(storage))))
        } else { None };
        for path in paths {
            let Some(name) = by_path.get(&path) else {
                if new_only { incomplete = true; continue; }
                return Err("A game was moved. Scan the folder again".to_owned());
            };
            let arguments = match profile.game_arguments(Path::new(&path)) {
                Ok(arguments) => arguments,
                Err(_) if new_only => { incomplete = true; continue; }
                Err(error) => return Err(error),
            };
            let identity = crate::vita3k_launch::stored_title(&arguments).filter(|_| profile.preset == "vita3k");
            let id = import_key(identity.unwrap_or(&path), vita_storage.as_deref().unwrap_or(&profile.id));
            if keys.insert(id.clone()) {
                games.push(CustomGame {
                    id, name: name.clone(), path: executable.clone(),
                    args: arguments, rom_path: Some(path), emulator_profile: Some(profile.id.clone()), target: None,
                });
            }
        }
        Ok::<_, String>((games, incomplete))
    }).await.map_err(|error| error.to_string())??;
    let state = app.state::<AppState>();
    let (review, proposed_console, associations) = {
        let user = state.user.lock().unwrap();
        let console = stored_profile_console(&user.settings, &profile_id, &profile_preset);
        let associations = proposed.iter().filter_map(|game| {
            let path = game.rom_path.as_deref()?;
            let saved = catalog_association(reviewed_rom_value(&user.settings, path, "associations")?)?;
            let platform = game_emulation_platform(game, &user.settings).or(console);
            (platform == Some(saved.0)).then(|| (emulation_path_key(path), saved))
        }).collect::<crate::emulation_metadata::RomAssociations>();
        (user.settings.clone(), console, associations)
    };
    let ids = associations.values().copied().collect();
    let confirmed = if refresh.is_none() { exact_reviewed_catalog(ids, true).await.unwrap_or_default() }
        else { HashMap::new() };
    let files = {
        let user = state.user.lock().unwrap();
        proposed.iter().filter_map(|game| {
            let key = emulation_path_key(game.rom_path.as_deref()?);
            let (catalog, artwork) = if let Some(refresh) = &refresh {
                let info = refresh.prepared.get(&key)?;
                let catalog = crate::store::EmulationCatalogMatch { id: info.database_id, console: refresh.platform.to_owned(), title: info.lookup_title().to_owned(), year: info.year };
                (catalog, PreparedArtwork { covers: info.covers.clone(), square_covers: info.square_covers.clone(), backgrounds: info.backgrounds.clone(), logos: info.logos.clone() })
            } else {
                let catalog = reviewed_rom_entry(&user.settings, &key)?;
                let info = reviewed_rom_value(&user.settings, &key, "reviewCatalog")?.get("artwork")?;
                (catalog, serde_json::from_value(info.clone()).ok()?)
            };
            Some((key, (catalog, artwork)))
        }).collect::<Vec<_>>()
    };
    let mut prepared_art = tauri::async_runtime::spawn_blocking(move || files.into_iter().filter_map(|(key, (catalog, info))| {
        let art = crate::emulation_review_artwork::prepared_art(&info.covers, &info.square_covers, &info.backgrounds, &info.logos);
        (!art.is_empty()).then_some((key, (catalog, art)))
    }).collect::<HashMap<_, _>>()).await.unwrap_or_default();
    let mut imported_art = Vec::new();
    let _importing = IMPORTS.lock().await;
    let added = {
        let mut user = state.user.lock().unwrap();
        if refresh.as_ref().is_some_and(|refresh| !refresh_may_import(&user.settings, refresh.removal_count)) { return Ok((0, false)); }
        let current_bindings = if new_only { emulation_refresh_bindings(&user.settings) } else { Vec::new() };
        let mut existing_paths: HashSet<_> = if new_only { known_emulation_paths(&user) } else { HashSet::new() };
        let original_len = user.custom.len();
        let known: HashMap<String, usize> = user.custom.iter().enumerate().map(|(i, game)| (game.id.clone(), i)).collect();

        let mut changed = Vec::new();
        let mut original = Vec::new();
        let mut original_meta = Vec::new();
        let known_roms = user.custom.iter().enumerate().filter_map(|(index, entry)| {
            let rom = entry.rom_path.as_deref()?;
            (entry.emulator_profile.as_deref() == Some(profile_id.as_str()) || entry.id == import_key(rom, &profile_id))
                .then_some((emulation_path_key(rom), index))
        }).collect::<HashMap<_, _>>();
        for mut custom in proposed {
            let Some(rom) = custom.rom_path.clone() else { continue; };
            let key = emulation_path_key(&rom);
            let mut scanned_metadata = None;
            if let Some(refresh) = &refresh {
                let assignment_changed = reviewed_rom_value(&user.settings, &key, "assignments")
                    != reviewed_rom_value(refresh.settings, &key, "assignments");
                let binding = preferred_refresh_binding(&current_bindings, &key, refresh.platform).map(|index| &current_bindings[index]);
                if assignment_changed || binding != Some(refresh.binding) || !refresh_path_allowed(&user.settings, &key, refresh.platform) {
                    incomplete = true;
                    continue;
                }
                if !existing_paths.insert(key.clone()) { continue; }
                scanned_metadata = refresh.prepared.get(&key).copied();
            }
            let reviewed_title = reviewed_rom_title(&user.settings, &rom, "titles");
            let platform = refresh.as_ref().map(|refresh| refresh.platform)
                .or_else(|| game_emulation_platform(&custom, &user.settings)).or(proposed_console);
            let current = reviewed_rom_value(&user.settings, &key, "associations");
            let selected = associations.get(&key)
                .filter(|(console, _)| Some(*console) == platform && current == reviewed_rom_value(&review, &key, "associations"))
                .and_then(|entry| confirmed.get(entry));
            let catalog = selected.zip(platform).map(|(info, console)| catalog_match(console, info))
                .or_else(|| {
                    let info = scanned_metadata.filter(|info| info.database_id != 0)?;
                    Some(catalog_match(platform?, info))
                })
                .or_else(|| {
                    let entry = reviewed_rom_catalog(&user.settings, &key).filter(|entry| platform == Some(entry.console.as_str()))?;
                    // A saved association naming this same record still counts: the renamed Final Fantasy
                    // VI and IV kept it, lost their record at reimport and with it every prepared picture.
                    match current {
                        None => Some(entry),
                        Some(saved) => (saved.get("databaseId").and_then(serde_json::Value::as_u64) == Some(entry.id)
                            && saved.get("platform").and_then(serde_json::Value::as_str) == Some(entry.console.as_str()))
                            .then_some(entry),
                    }
                });
            let official_title = catalog.as_ref().map(|entry| entry.title.as_str());
            if let Some(title) = reviewed_title.as_deref().or(official_title) { custom.name = title.to_owned(); }
            let existing = known.get(&custom.id).or_else(|| known_roms.get(&key)).copied();
            if new_only && existing.is_some() { continue; }
            if let Some(index) = existing {
                let previous = &user.custom[index];
                if !previous.rom_path.as_deref().is_some_and(|path| emulation_path_key(path) == key)
                    || previous.emulator_profile.as_deref().is_some_and(|id| id != profile_id) {
                    continue;
                }
                custom.id = previous.id.clone();
                if reviewed_title.is_none() && official_title.is_none() {
                    let has_catalog = user.meta.get(&format!("custom:{}", custom.id))
                        .is_some_and(|meta| meta.emulation_catalog.is_some() || meta.association.is_some());
                    let verified = (current.is_none() && !has_catalog).then(|| {
                        let title = reviewed_rom_title(&user.settings, &key, "verifiedTitles")?;
                        let record = reviewed_rom_entry(&user.settings, &key);
                        record.is_none_or(|entry| Some(entry.console.as_str()) == platform && entry.title == title)
                            .then_some(title)
                    }).flatten();
                    custom.name = reimport_title(&file_title(Path::new(&rom)), &previous.name, verified);
                    if custom.name != previous.name {
                        crate::log::info(&format!("emulation: «{}» is now named «{}»", previous.name, custom.name));
                    }
                }
                let game = crate::library::custom_game(&custom);
                let previous_meta = user.meta.get(&game.id);
                let mut meta = previous_meta.cloned().unwrap_or_default();
                let catalog_changed = catalog.is_some() && meta.emulation_catalog != catalog;
                let reset = catalog_changed && meta.emulation_catalog.as_ref().map(|old| (&old.console, old.id))
                    != catalog.as_ref().map(|new| (&new.console, new.id));
                if catalog_changed { meta.emulation_catalog = catalog; meta.association = None; }
                // A game already in the library gets the pictures prepared for it too: a reimport used to keep
                // only the names' generic search, and games it could not find stayed with no picture at all.
                let prepared = prepared_art.remove(&key).and_then(|(source, artwork)| {
                    (meta.association.is_none() && prepared_art_current(&source, platform,
                        scanned_metadata, &user.settings, &key, meta.emulation_catalog.as_ref())).then_some(artwork)
                });
                if reset || prepared.is_some() {
                    imported_art.push((game.id.clone(), meta.emulation_catalog.clone(), reset, prepared));
                }
                let artwork_changed = apply_review_artwork(&user.settings, &rom, state.dir(), &mut meta.art);
                let game_changed = previous.path != custom.path || previous.args != custom.args || previous.rom_path != custom.rom_path ||
                    previous.emulator_profile != custom.emulator_profile || previous.name != custom.name;
                if artwork_changed || catalog_changed { original_meta.push((game.id.clone(), user.meta.insert(game.id.clone(), meta))); }
                if game_changed { original.push((index, std::mem::replace(&mut user.custom[index], custom))); }
                if artwork_changed || catalog_changed || game_changed { changed.push(game); }
            } else {
                if reviewed_title.is_none() && official_title.is_none() && current.is_none() {
                    if let Some(title) = custom.rom_path.as_deref()
                        .and_then(|path| reviewed_rom_title(&user.settings, path, "verifiedTitles"))
                        .or_else(|| scanned_metadata.map(|entry| entry.title.clone())) {
                        custom.name = title;
                    }
                }
                let game = crate::library::custom_game(&custom);
                let previous_meta = user.meta.get(&game.id);
                let mut meta = previous_meta.cloned().unwrap_or_default();
                let catalog_changed = catalog.is_some() && meta.emulation_catalog != catalog;
                if catalog_changed { meta.emulation_catalog = catalog; meta.association = None; }
                // Judged after the association is settled: a changed one has just cleared the old manual choice.
                if let Some((source, artwork)) = prepared_art.remove(&key) {
                    if meta.association.is_none() && prepared_art_current(&source, platform,
                        scanned_metadata, &user.settings, &key, meta.emulation_catalog.as_ref()) {
                        imported_art.push((game.id.clone(), meta.emulation_catalog.clone(), true, Some(artwork)));
                    }
                }
                let artwork_changed = apply_review_artwork(&user.settings, &rom, state.dir(), &mut meta.art);
                if previous_meta.is_none() { meta.added_at = Some(now()); }
                if artwork_changed || catalog_changed || previous_meta.is_none() {
                    original_meta.push((game.id.clone(), user.meta.insert(game.id.clone(), meta)));
                }
                user.custom.push(custom);
                changed.push(game);
            }
        }
        if !changed.is_empty() {
            let removed_flag = if new_only { None } else {
                user.settings.aster.as_mut().and_then(|aster| aster.get_mut("emulation"))
                    .and_then(serde_json::Value::as_object_mut).and_then(|emulation| emulation.remove("libraryRemoved"))
            };
            if let Err(error) = state.save_user_checked(&user) {
                user.custom.truncate(original_len);
                for (index, game) in original { user.custom[index] = game; }
                for (id, meta) in original_meta.into_iter().rev() {
                    if let Some(meta) = meta { user.meta.insert(id, meta); }
                    else { user.meta.remove(&id); }
                }
                if let Some(flag) = removed_flag {
                    if let Some(emulation) = user.settings.aster.as_mut().and_then(|aster| aster.get_mut("emulation"))
                        .and_then(serde_json::Value::as_object_mut) {
                        emulation.insert("libraryRemoved".into(), flag);
                    }
                }
                return Err(error);
            }
        }
        changed
    };
    let count = added.len();
    let curtain_ids = added.iter().map(|game| game.id.clone()).collect();
    if count > 0 || !imported_art.is_empty() {
        let mut cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        for (id, expected, reset, prepared) in imported_art {
            let current = user.meta.get(&id);
            if current.and_then(|meta| meta.emulation_catalog.as_ref()) != expected.as_ref()
                || current.is_some_and(|meta| meta.association.is_some()) {
                continue;
            }
            if reset { clear_rom_cache(&mut cache, &id); }
            let Some(mut art) = prepared else { continue; };
            let mut resolved = cache.art.remove(&id).unwrap_or_default();
            art.extend(&resolved.art);
            art.launch_background = resolved.art.launch_background;
            resolved.art = art;
            resolved.at = now();
            resolved.emulation_checked = true;
            resolved.aliases = true;
            cache.art.insert(id, resolved);
        }
        drop(user);
        cache.library.retain(|existing| !added.iter().any(|game| game.id == existing.id));
        cache.library.extend(added);
        cache.library.sort_by_key(|game| crate::library::sort_key(&game.name));
        state.save_cache(&cache);
    }
    crate::cover_cache::schedule_emulated_curtains(app.clone(), curtain_ids);
    // Andrea, 21 Dec: the patches of the games just added, in the background, without a button.
    if count > 0 {
        match profile_preset.as_str() {
            "xbased" => emulation_textures::game_enhancements::xbased_game::apply_all_in_background(app.clone()),
            "pcsx2" => crate::widescreen_patches::refresh_in_background_after(app.clone(), std::time::Duration::ZERO),
            _ => {}
        }
    }
    Ok((count, incomplete))
}

fn reimport_title(raw: &str, saved: &str, verified: Option<String>) -> String {
    let corrected = rom_discovery::corrected_import_title(raw, saved);
    if let Some(title) = verified {
        if corrected.is_some() || saved.eq_ignore_ascii_case(raw) || saved == rom_discovery::clean_title(raw).0 {
            return title;
        }
    }
    corrected.unwrap_or_else(|| saved.to_owned())
}

/// Whether the pictures prepared at review still belong to the record the game has now.
fn prepared_art_current(
    source: &crate::store::EmulationCatalogMatch, platform: Option<&str>,
    scanned: Option<&crate::emulation_metadata::ReviewMetadata>, settings: &crate::store::Settings, key: &str,
    catalog: Option<&crate::store::EmulationCatalogMatch>,
) -> bool {
    if source.id != 0 { return catalog == Some(source); }
    if catalog.is_some() || platform != Some(source.console.as_str()) || reviewed_rom_value(settings, key, "associations").is_some() {
        return false;
    }
    match scanned {
        Some(info) => info.database_id == 0 && info.title == source.title,
        None => reviewed_rom_entry(settings, key).as_ref() == Some(source),
    }
}

fn selected_rom(root: &str, file: &str, profile: &Profile) -> Result<Vec<Rom>, String> {
    let root = Path::new(root);
    if rom_discovery::network_rom_path(root) { return Err(rom_discovery::NETWORK_ROM_FOLDER.into()); }
    let path = rom_discovery::selected_rom_path(file)?;
    root.canonicalize().ok().filter(|root| rom_discovery::rom_search_roots(root).any(|folder| rom_discovery::inside_rom_folder(&path, &folder)))
        .ok_or("Choose a local ROM file")?;
    let (path, title) = validate_rom_with_title(file, profile)?;
    if profile_system_archive(profile, &path) {
        return Err("The selected ROM does not match this emulator profile".into());
    }
    let parent = path.parent().ok_or("Choose a local ROM file")?;
    let mut rom = if profile.kind == "rpcs3" {
        rom_discovery::selected_ps3(&path).ok_or("Choose a PS3 disc image or its EBOOT.BIN file")?
    } else {
        Rom { path: display_path(&path), name: title.unwrap_or_else(|| file_title(&path)) }
    };
    if !selected_rom_parts_available(&path, parent) { return Err("This game is missing one or more files".into()); }
    rom.name = rom_discovery::clean_title(&rom.name).0;
    Ok(vec![rom])
}

fn saved_profiles(settings: &crate::store::Settings) -> Vec<Profile> {
    settings.aster.as_ref().and_then(|aster| aster.get("emulatorProfiles")).and_then(serde_json::Value::as_array)
        .into_iter().flatten().filter_map(|value| serde_json::from_value(value.clone()).ok()).collect()
}

pub(crate) fn has_bundled_melonds(settings: &crate::store::Settings, executable: &Path) -> bool {
    saved_profiles(settings).iter().any(|profile| {
        profile.preset == "retroarch" && profile.kind == "files"
            && Path::new(&profile.executable) == executable
            && crate::emulator_portable::melonds_core::stock_arguments(executable, &profile.arguments)
    })
}

/// An emulator the player set up, as the BIOS folder (request 128) needs it.
pub(crate) struct BiosTarget {
    pub id: String,
    pub platform: Option<String>,
    pub core: Option<String>,
    pub preset: String,
    pub name: String,
    pub executable: String,
    pub bios_folder: Option<String>,
    pub arguments: Vec<String>,
}

pub(crate) fn bios_targets(settings: &crate::store::Settings) -> Vec<BiosTarget> {
    bios_targets_for(settings, None, false)
}

pub(crate) fn bios_targets_for(settings: &crate::store::Settings, ids: Option<&[String]>, automatic_only: bool) -> Vec<BiosTarget> {
    let mut seen = HashSet::new();
    let bindings = settings.aster.as_ref().and_then(|aster| aster.get("emulatorProfiles"))
        .and_then(serde_json::Value::as_array);
    saved_profiles(settings).into_iter()
        .filter(|profile| !profile.preset.is_empty() && Path::new(&profile.executable).is_file())
        .filter(|profile| !automatic_only || profile.auto_system_files)
        .filter(|profile| ids.is_none_or(|ids| ids.contains(&profile.id)))
        .filter_map(|profile| {
            // Genesis Plus GX also runs cartridge systems with different BIOS requirements.
            let platform = bindings?.iter().find(|value| value.get("id").and_then(serde_json::Value::as_str) == Some(profile.id.as_str()))
                .and_then(|value| value.get("platform")?.as_str()).filter(|_| profile.preset == "retroarch").map(str::to_owned);
            let core = platform.as_deref().and_then(|id| configured_retroarch_core(&profile, id))
                .and_then(|path| path.to_str().map(str::to_owned));
            if !seen.insert((profile.preset.clone(), profile.executable.to_lowercase(), profile.arguments.clone(),
                profile.bios_folder.clone(), platform.clone())) { return None; }
            Some(BiosTarget { id: profile.id, preset: profile.preset, name: profile.name, executable: profile.executable,
                bios_folder: profile.bios_folder, arguments: profile.arguments, platform, core })
        })
        .collect()
}

/// Where the emulators are: the ones Aster installed and the ones the player pointed it at.
pub(crate) fn emulator_folders(settings: &crate::store::Settings) -> Vec<PathBuf> {
    let mut folders: Vec<_> = list_child_dirs(&crate::emulator_portable::directory()).collect();
    folders.extend(saved_profiles(settings).into_iter()
        .filter_map(|profile| Path::new(&profile.executable).parent().map(Path::to_owned))
        .filter(|folder| folder.is_absolute()));
    folders
}

pub(crate) async fn emulators_needed_for_review(app: &AppHandle, games: &[rom_discovery::RomCandidate],
    selected_platform: Option<&str>,
) -> Result<Vec<&'static str>, String> {
    let settings = app.state::<AppState>().user.lock().unwrap().settings.clone();
    let preferences = settings.aster.as_ref().and_then(|aster| aster.get("emulation"));
    let excluded: HashSet<_> = preferences.and_then(|prefs| prefs.get("excluded")).and_then(serde_json::Value::as_array)
        .into_iter().flatten().filter_map(serde_json::Value::as_str).map(emulation_path_key).collect();
    let reviewed_roots: Vec<_> = preferences.and_then(|prefs| prefs.get("reviewedRoots")).and_then(serde_json::Value::as_array)
        .into_iter().flatten().filter_map(serde_json::Value::as_str).map(|path| emulation_path_key(path) + "\\").collect();
    let bindings = emulation_refresh_bindings(&settings);
    let mut consoles = BTreeMap::<_, HashSet<_>>::new();
    for game in games {
        let path = emulation_path_key(game.path());
        let assignment = reviewed_rom_value(&settings, &path, "assignments").and_then(serde_json::Value::as_str);
        let Some(platform) = game.reviewed_platform(assignment) else { continue };
        if selected_platform.is_some_and(|id| id != platform) || excluded.contains(&path) { continue; }
        let disabled = preferences.and_then(|prefs| prefs.get("enabled")).and_then(|enabled| enabled.get(platform))
            .and_then(serde_json::Value::as_bool) == Some(false);
        if disabled && reviewed_roots.iter().any(|root| path.starts_with(root)) { continue; }
        if preferred_refresh_binding(&bindings, &path, platform).is_some() { continue; }
        let extension = Path::new(game.path()).extension().and_then(|ext| ext.to_str()).unwrap_or_default();
        consoles.entry(platform).or_default().insert(extension.to_ascii_lowercase());
    }
    if consoles.is_empty() { return Ok(Vec::new()); }
    let discovered = emulator_discover(app.clone(), None).await?;
    let mut needed = std::collections::BTreeSet::new();
    for (id, extensions) in consoles {
        let Some(console) = crate::emulation_catalog::CONSOLES.iter().find(|console| console.id == id) else { continue };
        let native_n64 = id == "n64" && discovered.emulators.iter().any(|item| Some(item.preset) == console.legacy_preset);
        let preset = review_download_preset(console, &extensions, native_n64);
        let ready = discovered.emulators.iter().any(|item| {
            if item.preset == "retroarch" {
                let formats = crate::emulator_portable::retroarch_extensions(id);
                return item.cores.contains_key(id) && extensions.iter().all(|ext| formats.contains(&ext.as_str()));
            }
            if id == "gba" && (extensions.contains("zip") || extensions.contains("7z")) { return false; }
            if id == "snes" && extensions.contains("zip") { return item.preset == "snes9x"; }
            item.preset == preset || rom_discovery::profile_preset(console) == Some(item.preset) ||
                id == "snes" && matches!(item.preset, "snes9x" | "mesen")
        });
        if !ready && crate::emulator_portable::package(preset).is_some() {
            needed.insert(preset);
        }
    }
    Ok(needed.into_iter().collect())
}

fn review_download_preset(console: &crate::emulation_catalog::Console, extensions: &HashSet<String>, native_n64: bool) -> &'static str {
    let core_formats = crate::emulator_portable::retroarch_extensions(console.id);
    if !native_n64 && !extensions.is_empty() && extensions.iter().all(|ext| core_formats.contains(&ext.as_str())) {
        return "retroarch";
    }
    rom_discovery::profile_preset(console).unwrap_or(console.default_emulator)
}

pub(crate) fn emulation_path_key(path: &str) -> String {
    path.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn has_retroarch_core(profile: &Profile, platform: &str) -> bool {
    configured_retroarch_core(profile, platform).is_some()
}

fn gba_archive_formats(profile: &Profile) -> bool {
    profile.preset == "retroarch"
        && profile.extensions.iter().any(|format| format.trim().trim_start_matches('.').eq_ignore_ascii_case("gba"))
        && profile.extensions.iter().all(|format| matches!(format.trim().trim_start_matches('.').to_ascii_lowercase().as_str(), "gba" | "zip" | "7z"))
}

fn gba_archive_profile(profile: &Profile) -> bool {
    gba_archive_formats(profile) && has_retroarch_core(profile, "gba")
}

// Only filter additions. Do not change launch validation for existing entries.
fn profile_system_archive(profile: &Profile, path: &Path) -> bool {
    match profile.preset.as_str() {
        "mame" => rom_discovery::arcade_system_set(path, &extension(path), "arcade"),
        "retroarch" => rom_discovery::arcade_system_set(path, &extension(path), "fbneo")
            && has_retroarch_core(profile, "fbneo"),
        _ => false,
    }
}

fn profile_rom_title(profile: &Profile, formats: &HashSet<String>, path: &Path) -> Option<String> {
    let format = extension(path);
    if profile.preset == "eden" && (format == "nca" || rom_discovery::switch2_path(path)) { return None; }
    if profile.preset == "vita3k" {
        return formats.contains(&format).then(|| crate::vita3k_launch::title(path)).flatten().map(|title| title.name);
    }
    if matches!(format.as_str(), "zip" | "7z") && gba_archive_formats(profile) {
        if !has_retroarch_core(profile, "gba") { return None; }
        let archive = if format == "zip" { crate::rom_signatures::zip_cartridge(path) } else { crate::rom_signatures::sevenz_cartridge(path) };
        return archive.filter(|archive| archive.platform == "gba").map(|archive| archive.name);
    }
    formats.contains(&format).then(|| file_title(path))
}

fn configured_retroarch_core(profile: &Profile, platform: &str) -> Option<PathBuf> {
    let expected = crate::emulator_portable::retroarch_core_name(platform)?;
    let mut args = profile.arguments.iter().map(String::as_str).take_while(|arg| *arg != "--").peekable();
    let mut selected = None;
    while let Some(option) = args.next() {
        let value = match option {
            "-c" | "--config" | "--appendconfig" | "--set-shader" => { args.next(); continue; }
            "-L" | "--libretro" => args.next_if(|value| !value.starts_with('-') && !value.contains("{rom")),
            _ => option.strip_prefix("--libretro=").or_else(|| option.strip_prefix("-L")),
        };
        if let Some(value) = value.filter(|value| !value.is_empty()) { selected = Some(value); }
    }
    let path = Path::new(selected?);
    if !path.file_name().is_some_and(|name| name.eq_ignore_ascii_case(expected)) { return None; }
    let path = if path.is_absolute() { path.to_owned() } else { Path::new(&profile.executable).parent()?.join(path) };
    path.is_file().then_some(path)
}

fn known_emulation_paths(user: &crate::store::UserData) -> HashSet<String> {
    user.custom.iter().filter_map(|game| game.rom_path.as_deref()).map(emulation_path_key).collect()
}

fn refresh_path_allowed(settings: &crate::store::Settings, path: &str, platform: &str) -> bool {
    let Some(review) = settings.aster.as_ref().and_then(|aster| aster.get("emulation")) else { return true };
    let paths = |field: &str| review.get(field).and_then(serde_json::Value::as_array).into_iter().flatten()
        .filter_map(serde_json::Value::as_str).map(emulation_path_key);
    if paths("excluded").any(|excluded| excluded == path) { return false; }
    let disabled = review.get("enabled").and_then(|enabled| enabled.get(platform)).and_then(serde_json::Value::as_bool) == Some(false);
    !disabled || !paths("reviewedRoots").any(|root| path.starts_with(&(root + "\\")))
}

#[derive(PartialEq)]
struct RefreshBinding {
    folder: String,
    key: String,
    platform: Option<String>,
    profile: Profile,
}

fn emulation_refresh_bindings(settings: &crate::store::Settings) -> Vec<RefreshBinding> {
    settings.aster.as_ref().and_then(|aster| aster.get("emulatorProfiles")).and_then(serde_json::Value::as_array)
        .into_iter().flatten().filter_map(|value| {
            let folder = value.get("folder").and_then(serde_json::Value::as_str)?.trim();
            let profile: Profile = serde_json::from_value(value.clone()).ok()?;
            if !Path::new(folder).is_absolute() || profile.id.is_empty() || !Path::new(&profile.executable).is_file() { return None; }
            let path = Path::new(folder);
            if (cfg!(windows) && folder.starts_with(r"\\")) || path.ancestors()
                .filter(|part| !part.as_os_str().is_empty()).any(|part| !rom_discovery::plain_path(part)) { return None; }
            let canon = path.canonicalize().ok().filter(|path| path.is_dir())?;
            Some(RefreshBinding { folder: folder.to_owned(), key: emulation_path_key(&display_path(&canon)),
                platform: value.get("platform").and_then(serde_json::Value::as_str).map(str::to_owned), profile })
        }).collect()
}

fn preferred_refresh_binding(bindings: &[RefreshBinding], path: &str, platform: &str) -> Option<usize> {
    let console = crate::emulation_catalog::CONSOLES.iter().find(|console| console.id == platform)?;
    let mut ranked = bindings.iter().enumerate().filter(|(_, entry)| {
        let preset = entry.profile.preset.as_str();
        let extension = Path::new(path).extension().and_then(|ext| ext.to_str()).unwrap_or_default();
        let gba_archive = platform == "gba" && (extension.eq_ignore_ascii_case("zip") || extension.eq_ignore_ascii_case("7z"));
        let format = if gba_archive { gba_archive_profile(&entry.profile) } else {
            entry.profile.kind == "rpcs3" || entry.profile.reads_format(extension)
        };
        format && (preset != "retroarch" || has_retroarch_core(&entry.profile, platform))
            && path.strip_prefix(&entry.key).is_some_and(|suffix| suffix.starts_with('\\')) && match entry.platform.as_deref() {
            Some(configured) => configured == platform,
            None => console.default_emulator == preset || console.legacy_preset == Some(preset) || console.alternatives.contains(&preset)
                || (preset == "retroarch" && crate::emulator_portable::retroarch_core_name(platform).is_some()),
        }
    }).map(|(index, entry)| ((entry.key.len(), entry.platform.is_some()), index)).collect::<Vec<_>>();
    ranked.sort_unstable_by_key(|&(priority, _)| std::cmp::Reverse(priority));
    let &(priority, index) = ranked.first()?;
    if ranked.get(1).is_some_and(|&(next, _)| next == priority) { return None; }
    Some(index)
}

pub(crate) fn retain_new_roms(app: &AppHandle, games: &mut Vec<rom_discovery::RomCandidate>) {
    let state = app.state::<AppState>();
    let (settings, known) = {
        let user = state.user.lock().unwrap();
        (user.settings.clone(), known_emulation_paths(&user))
    };
    if emulation_library_removed(&settings) {
        games.clear();
        return;
    }
    let bindings = emulation_refresh_bindings(&settings);
    games.retain(|game| {
        let path = emulation_path_key(game.path());
        let assignment = reviewed_rom_value(&settings, &path, "assignments").and_then(serde_json::Value::as_str);
        let Some(platform) = game.reviewed_platform(assignment) else { return false };
        !known.contains(&path) && !game.discs().iter().any(|disc| known.contains(&emulation_path_key(disc)))
            && refresh_path_allowed(&settings, &path, platform) && preferred_refresh_binding(&bindings, &path, platform).is_some()
    });
}

#[derive(Serialize)]
pub struct EmulationRefresh {
    added: usize,
    partial: bool,
    removed: usize,
}

/// Games whose ROM file is gone from a folder that is still there (Andrea, E20). A folder that is not
/// reachable (drive unplugged) prunes nothing: only a missing file under a present folder counts.
fn missing_rom_games(user: &crate::store::UserData, bindings: &[RefreshBinding], allowed: &(dyn Fn(&str) -> bool + Sync)) -> Vec<String> {
    user.custom.iter().filter(|game| game.id.starts_with("emu-")).filter_map(|game| {
        let rom = game.rom_path.as_deref()?;
        let key = emulation_path_key(rom);
        let binding = bindings.iter().find(|binding| key.strip_prefix(&binding.key).is_some_and(|rest| rest.starts_with('\\')))?;
        let platform = game_emulation_platform(game, &user.settings)?;
        let path = Path::new(rom);
        if binding.profile.preset == "vita3k" && !path.exists()
            && crate::vita3k_launch::stored_game_installed(Path::new(&game.path), &game.args) { return None; }
        (allowed(platform) && !path.exists() && path.parent().is_some_and(Path::is_dir)).then(|| game.id.clone())
    }).collect()
}

#[tauri::command]
pub async fn refresh_emulation_library(app: AppHandle, scan_id: String, platforms: Option<Vec<String>>, prune: Option<bool>) -> Result<EmulationRefresh, String> {
    // Andrea (E20): at startup only the consoles switched on under «Automatic ROM folder updates».
    let allowed = |platform: &str| platforms.as_ref().is_none_or(|list| list.iter().any(|entry| entry == platform));
    static REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _refreshing = REFRESH.try_lock().map_err(|_| "An emulation scan is already running")?;
    let (settings, removal_count) = {
        let state = app.state::<AppState>();
        let user = state.user.lock().unwrap();
        (user.settings.clone(), LIBRARY_REMOVALS.load(Ordering::Acquire))
    };
    if emulation_library_removed(&settings) { return Err("Set up an emulator and choose its ROM folder first.".into()); }
    let bindings = emulation_refresh_bindings(&settings);
    let configured_folders: HashSet<_> = settings.aster.as_ref().and_then(|aster| aster.get("emulatorProfiles"))
        .and_then(serde_json::Value::as_array).into_iter().flatten()
        .filter_map(|profile| profile.get("folder").and_then(serde_json::Value::as_str))
        .filter(|folder| Path::new(folder).is_absolute()).map(emulation_path_key).collect();
    if configured_folders.is_empty() { return Err("Set up an emulator and choose its ROM folder first.".into()); }
    let available_folders: HashSet<_> = bindings.iter().map(|binding| emulation_path_key(&binding.folder)).collect();
    if available_folders.is_empty() { return Ok(EmulationRefresh { added: 0, partial: true, removed: 0 }); }
    let roots = bindings.iter().map(|binding| binding.folder.clone()).collect::<std::collections::BTreeSet<_>>()
        .into_iter().collect();
    let scan = crate::emulation_scan::emulation_scan_catalog(app.clone(), roots, false, scan_id, None, None, Some(true)).await?;
    let mut status = EmulationRefresh { added: 0, partial: scan.partial() || scan.cancelled || !configured_folders.is_subset(&available_folders), removed: 0 };
    if scan.cancelled { return Ok(status); }
    let mut batches = BTreeMap::<(usize, &str), Vec<&rom_discovery::RomCandidate>>::new();
    for game in &scan.games {
        if game.missing_parts() { status.partial = true; continue; }
        let path = emulation_path_key(game.path());
        let assignment = reviewed_rom_value(&settings, &path, "assignments").and_then(serde_json::Value::as_str);
        let Some(platform) = game.reviewed_platform(assignment) else { continue };
        if !allowed(platform) { continue; }
        if let Some(index) = preferred_refresh_binding(&bindings, &path, platform) {
            batches.entry((index, platform)).or_default().push(game);
        }
    }
    for ((index, platform), games) in batches {
        let binding = &bindings[index];
        for batch in games.chunks(MAX_FILES) {
            let paths = batch.iter().map(|game| game.path().to_owned()).collect();
            let metadata = batch.iter().filter_map(|game| Some((emulation_path_key(game.path()), game.review_metadata()?))).collect();
            let refresh = RefreshImport { binding, platform, settings: &settings, prepared: &metadata, removal_count };
            match import_roms(&app, binding.folder.clone(), binding.profile.clone(), paths, false, Some(refresh)).await {
                Ok((count, incomplete)) => {
                    status.added += count;
                    status.partial |= incomplete;
                }
                Err(error) => {
                    status.partial = true;
                    crate::log::warn(&format!("emulation: library refresh could not import {platform}: {error}"));
                }
            }
        }
    }
    if prune == Some(true) && !scan.partial() {
        status.removed = prune_missing_roms(&app, &bindings, &allowed).await;
    }
    Ok(status)
}

async fn prune_missing_roms(app: &AppHandle, bindings: &[RefreshBinding], allowed: &(dyn Fn(&str) -> bool + Sync)) -> usize {
    // Same locks as removing a game by hand; a theme download in progress just postpones it to the next start.
    let (Ok(_themes), Ok(_soundbites)) = (crate::replaced_media::THEME_DOWNLOADS.try_write(), crate::replaced_media::SOUNDBITE_DOWNLOADS.try_write())
        else { return 0 };
    let _importing = IMPORTS.lock().await;
    let state = app.state::<AppState>();
    let gone = missing_rom_games(&state.user.lock().unwrap(), bindings, allowed);
    let mut removed = 0;
    for id in gone {
        match crate::remove_library_entry(&state, &format!("custom:{id}"), "custom:", false) {
            Ok(media) => {
                let user = state.user.lock().unwrap();
                crate::replaced_media::retire_library_media(&state, &user, media);
                removed += 1;
            }
            Err(error) => crate::log::warn(&format!("emulation: could not drop a game whose ROM is gone: {error}")),
        }
    }
    if removed > 0 { crate::log::info(&format!("emulation: {removed} games left the library, their ROM files are gone")); }
    removed
}

fn game_profile<'a>(game: &CustomGame, profiles: &'a [Profile]) -> Option<&'a Profile> {
    let rom = game.rom_path.as_deref()?;
    if let Some(profile) = &game.emulator_profile {
        return profiles.iter().find(|entry| &entry.id == profile);
    }
    profiles.iter().find(|profile| import_key(rom, &profile.id) == game.id).or_else(|| {
        let mut executable = profiles.iter().filter(|profile| profile.executable.eq_ignore_ascii_case(&game.path));
        let first = executable.next()?;
        executable.next().is_none().then_some(first)
    })
}

fn dolphin_uses_explicit_profile<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    args.any(|arg| arg == "--user" || arg.starts_with("--user=") || arg.starts_with("-u"))
}

fn retroarch_uses_explicit_profile<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    args.any(|arg| arg.starts_with("-c") || arg == "--config" || arg.starts_with("--config=")
        || arg == "--appendconfig" || arg.starts_with("--appendconfig=") || matches!(arg, "-f" | "--fullscreen"))
}

fn profile_has_managed_graphics(profile: &Profile, settings: &crate::store::Settings, id: Option<&str>) -> bool {
    let executable = crate::library::real_path(&profile.executable);
    let binary = Path::new(&executable);
    let configured = id.map(|id| crate::launch_arguments::configured_text(settings, id)).unwrap_or_default();
    let Ok(extra) = crate::launch_arguments::parse(configured) else { return false; };
    let entire = || profile.arguments.iter().map(String::as_str).chain(extra.iter().filter_map(|arg| arg.to_str()));
    // These launchers receive the extra arguments before the ROM separator.
    let before_separator = || profile.arguments.iter().map(String::as_str)
        .take_while(|arg| *arg != "--").chain(extra.iter().filter_map(|arg| arg.to_str())).take_while(|arg| *arg != "--");
    match profile.preset.as_str() {
        "azahar" => azahar_video::managed(binary).is_some(),
        "flycast" => managed_emulator_root(binary, "flycast", "flycast.exe").is_some(),
        "xenia" => managed_emulator_root(binary, "xenia", "xenia_canary.exe").is_some() && !xenia_config_from_cli(entire()),
        "xbased" => xbased_setup::managed(binary).is_some() && !xbased_setup::own_configuration(entire()),
        "ppsspp" => ppsspp_video::managed(binary, entire()).is_some(),
        "pcsx2" => pcsx2_video::managed(binary).is_some() && !pcsx2_video::native_configuration(before_separator()),
        "duckstation" => duckstation_video::managed(binary).is_some() && !duckstation_video::native_configuration(before_separator()),
        "dolphin" => managed_emulator(binary, "dolphin", "Dolphin.exe", "portable.txt") && !dolphin_uses_explicit_profile(before_separator()),
        "retroarch" => managed_emulator(binary, "retroarch", "retroarch.exe", "retroarch.cfg") && !retroarch_uses_explicit_profile(before_separator()),
        _ => false,
    }
}

fn graphics_options(profile: &Profile) -> Option<&'static [&'static str]> {
    match profile.preset.as_str() {
        "ppsspp" | "azahar" => Some(&[]),
        "dolphin" | "xenia" | "flycast" => Some(&["widescreen"]),
        _ => None,
    }
}

/// The emulator (its preset) an emulated game of the library starts in.
pub(crate) fn emulated_game_preset(user: &crate::store::UserData, source_id: &str) -> Option<String> {
    let game = user.custom.iter().find(|entry| entry.id == source_id && entry.rom_path.is_some())?;
    let profiles = saved_profiles(&user.settings);
    game_profile(game, &profiles).map(|profile| profile.preset.clone())
}

fn emulated_title<'a>(user: &'a crate::store::UserData, id: &str) -> Option<&'a CustomGame> {
    let source_id = id.strip_prefix("custom:")?;
    if !source_id.starts_with("emu-") { return None; }
    user.custom.iter().find(|entry| entry.id == source_id && entry.rom_path.is_some())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EmulatedGameGraphics {
    preference: Option<GraphicsPreference>,
    inherited: Option<GraphicsPreference>,
    available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    options: Option<&'static [&'static str]>,
    audio_options: &'static [emulator_audio::AudioLayout],
}

#[tauri::command]
pub(crate) fn emulated_game_graphics(state: tauri::State<'_, AppState>, id: String) -> Result<EmulatedGameGraphics, String> {
    let user = state.user.lock().unwrap();
    let game = emulated_title(&user, &id).ok_or("Game not found")?;
    let profiles = saved_profiles(&user.settings);
    let profile = game_profile(game, &profiles);
    Ok(EmulatedGameGraphics {
        preference: game_graphics_override(&user, &id),
        inherited: profile.and_then(|profile| graphics_preference(&user.settings, &profile.id)),
        available: profile.is_some_and(|profile| profile_has_managed_graphics(profile, &user.settings, Some(&id))),
        options: profile.and_then(graphics_options),
        audio_options: &[],
    })
}

#[tauri::command]
pub(crate) fn emulator_profile_graphics(state: tauri::State<'_, AppState>, id: String) -> Result<EmulatedGameGraphics, String> {
    let user = state.user.lock().unwrap();
    let profiles = saved_profiles(&user.settings);
    let profile = profiles.iter().find(|profile| profile.id == id).ok_or("This emulator profile is no longer available.")?;
    Ok(EmulatedGameGraphics {
        preference: profile_graphics_override(&user.settings, &id),
        inherited: default_emulator_graphics(&user.settings),
        available: profile_has_managed_graphics(profile, &user.settings, None),
        options: graphics_options(profile),
        audio_options: emulator_audio::supported(profile),
    })
}

#[tauri::command]
pub(crate) fn save_emulated_game_graphics(state: tauri::State<'_, AppState>, id: String, preference: Option<GraphicsPreference>) -> Result<(), String> {
    let value = preference.map(serde_json::to_value).transpose().map_err(|error| error.to_string())?;
    let mut user = state.user.lock().unwrap();
    let game = emulated_title(&user, &id).ok_or("Game not found")?;
    if value.is_some() && !game_profile(game, &saved_profiles(&user.settings))
        .is_some_and(|profile| profile_has_managed_graphics(profile, &user.settings, Some(&id))) {
        return Err("This profile uses the emulator's own graphics settings.".into());
    }
    let meta = user.meta.get(&id);
    if meta.and_then(|meta| meta.emulation_graphics.as_ref()) == value.as_ref() { return Ok(()); }
    let had_meta = meta.is_some();
    let previous = std::mem::replace(&mut user.meta.entry(id.clone()).or_default().emulation_graphics, value);
    if let Err(error) = state.save_user_checked(&user) {
        if had_meta {
            user.meta.entry(id).or_default().emulation_graphics = previous;
        } else {
            user.meta.remove(&id);
        }
        return Err(error);
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmulatedGameSettings {
    title: String,
    rom_path: String,
    profile_id: Option<String>,
    discs: Vec<EmulatedDisc>,
}

#[derive(Serialize)]
struct EmulatedDisc {
    number: u16,
    path: String,
}

fn numbered_discs(rom: &Path, formats: &HashSet<String>) -> Vec<EmulatedDisc> {
    let (title, region, number) = rom_discovery::clean_title(&file_title(rom));
    let format = extension(rom);
    if number.is_none() || matches!(format.as_str(), "m3u" | "m3u8") { return Vec::new(); }
    let Some(parent) = rom.parent().and_then(|path| path.canonicalize().ok()) else { return Vec::new(); };
    let Ok(siblings) = fs::read_dir(&parent) else { return Vec::new(); };
    let mut paths = Vec::new();
    for sibling in siblings.take(MAX_ENTRIES).flatten().filter(plain_child) {
        let path = sibling.path();
        let extension = extension(&path);
        if !path.is_file() || (extension != format && !formats.contains(&extension)) { continue; }
        let (candidate, area, number) = rom_discovery::clean_title(&file_title(&path));
        if !candidate.eq_ignore_ascii_case(&title) || area != region || number.is_none() { continue; }
        paths.push(Rom { path: display_path(&path), name: file_title(&path) });
    }
    let incomplete = consolidate_discs(&mut paths, &parent);
    let mut discs = BTreeMap::new();
    for rom in paths {
        if incomplete.contains(&rom.path) || !selected_rom_parts_available(Path::new(&rom.path), &parent) { continue; }
        let Some(number) = rom_discovery::clean_title(&rom.name).2 else { continue; };
        let disc = EmulatedDisc { number, path: rom.path };
        if discs.insert(number, disc).is_some() { return Vec::new(); }
    }
    if discs.len() > 1 { discs.into_values().collect() } else { Vec::new() }
}

#[tauri::command]
pub async fn emulated_game_settings(app: AppHandle, id: String) -> Result<EmulatedGameSettings, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let source_id = id.strip_prefix("custom:").ok_or("Game not found")?;
        let state = app.state::<AppState>();
        let (title, rom_path, profile) = {
            let user = state.user.lock().unwrap();
            let game = user.custom.iter().find(|entry| entry.id == source_id).ok_or("Game not found")?;
            let rom_path = game.rom_path.clone().ok_or("Game not found")?;
            let profiles = saved_profiles(&user.settings);
            let profile = game_profile(game, &profiles).cloned();
            let title = user.meta.get(&id).and_then(crate::store::GameMeta::displayed_title).unwrap_or(&game.name).to_owned();
            (title, rom_path, profile)
        };
        let formats = profile.as_ref().map(disc_formats).unwrap_or_default();
        let profile_id = profile.map(|profile| profile.id);
        let discs = numbered_discs(Path::new(&rom_path), &formats);
        Ok(EmulatedGameSettings { title, rom_path, profile_id, discs })
    }).await.map_err(|error| error.to_string())?
}

fn disc_formats(profile: &Profile) -> HashSet<String> {
    profile.extensions.iter().map(|format| format.trim().trim_start_matches('.').to_ascii_lowercase())
        .chain(profile.managed_formats().map(str::to_owned)).collect()
}

fn validate_rom(raw: &str, profile: &Profile) -> Result<PathBuf, String> {
    validate_rom_with_title(raw, profile).map(|(path, _)| path)
}

fn validate_rom_with_title(raw: &str, profile: &Profile) -> Result<(PathBuf, Option<String>), String> {
    let extensions = profile.validate(true)?;
    let path = Path::new(raw);
    if rom_discovery::network_rom_path(path) { return Err(rom_discovery::NETWORK_ROM_FOLDER.into()); }
    if !path.is_absolute() || (cfg!(windows) && raw.starts_with(r"\\")) {
        return Err("Choose a local ROM file".into());
    }
    // A file that was there and is gone (deleted, or its drive unplugged) is told as such.
    let path = path.canonicalize().ok().filter(|path| path.is_file())
        .ok_or("This game’s file is no longer where it was. Reconnect its drive or choose the file again.")?;
    if rom_discovery::network_rom_path(&path) { return Err(rom_discovery::NETWORK_ROM_FOLDER.into()); }
    let parent = path.parent().ok_or("Choose a local ROM file")?;
    let title = if profile.kind == "rpcs3" {
        let is_boot = path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("EBOOT.BIN"));
        let is_extracted_game = is_boot && parent.file_name().is_some_and(|name| name.eq_ignore_ascii_case("USRDIR"));
        if !is_extracted_game && !rom_discovery::is_ps3_iso(&path) {
            return Err("Choose a PS3 disc image or its EBOOT.BIN file".into());
        }
        None
    } else {
        let title = profile_rom_title(profile, &extensions, &path)
            .ok_or("The selected ROM does not match this emulator profile")?;
        if !selected_rom_parts_available(&path, parent) {
            return Err("This game is missing one or more files".into());
        }
        Some(title)
    };
    Ok((path, title))
}

#[tauri::command]
pub fn save_emulated_game_settings(
    state: tauri::State<'_, AppState>, id: String, title: String, rom_path: String, profile_id: String,
) -> Result<Vec<Game>, String> {
    let source_id = id.strip_prefix("custom:").ok_or("Game not found")?;
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 180 || title.chars().any(char::is_control) {
        return Err("Enter a game title".into());
    }
    let updated = {
        let mut user = state.user.lock().unwrap();
        let profile = saved_profiles(&user.settings).into_iter().find(|profile| profile.id == profile_id).ok_or("Choose an emulator profile")?;
        let index = user.custom.iter().position(|game| game.id == source_id && game.rom_path.is_some()).ok_or("Game not found")?;
        let path = validate_rom(&rom_path, &profile)?;
        let rom_path = display_path(&path);
        if user.custom.iter().any(|entry| entry.id != source_id && entry.rom_path.as_deref().is_some_and(|candidate|
            candidate.eq_ignore_ascii_case(&rom_path)) && game_profile(entry, std::slice::from_ref(&profile)).is_some()) {
            return Err("This ROM is already assigned to the selected profile".into());
        }
        let changed_rom = user.custom[index].rom_path.as_deref() != Some(&rom_path);
        let same_discs = changed_rom
            && user.custom[index].emulator_profile.as_deref() == Some(&profile.id)
            && user.custom[index].rom_path.as_deref().is_some_and(|previous| {
                numbered_discs(Path::new(previous), &disc_formats(&profile)).iter().any(|disc| disc.path.eq_ignore_ascii_case(&rom_path))
            });
        let next = CustomGame {
            id: source_id.to_owned(), name: user.custom[index].name.clone(), path: crate::library::real_path(&profile.executable),
            args: profile.game_arguments(&path)?, rom_path: Some(rom_path),
            emulator_profile: Some(profile.id), target: None,
        };
        let previous_meta = user.meta.get(&id).cloned();
        let catalog = next.rom_path.as_deref().and_then(|path| reviewed_rom_catalog(&user.settings, path));
        let rename = previous_meta.as_ref().and_then(crate::store::GameMeta::displayed_title).unwrap_or(&next.name) != title;
        if rename { user.meta.entry(id.clone()).or_default().display_name = Some(title.to_owned()); }
        if changed_rom && !same_discs && (catalog.is_some() || previous_meta.as_ref().is_some_and(|meta| meta.emulation_catalog.is_some())) {
            user.meta.entry(id.clone()).or_default().emulation_catalog = catalog;
        }
        let previous = std::mem::replace(&mut user.custom[index], next);
        if let Err(error) = state.save_user_checked(&user) {
            user.custom[index] = previous;
            if rename || changed_rom {
                if let Some(previous) = previous_meta { user.meta.insert(id, previous); } else { user.meta.remove(&id); }
            }
            return Err(error);
        }
        crate::library::custom_game(&user.custom[index])
    };
    let mut cache = state.cache.lock().unwrap();
    cache.library.retain(|game| game.id != updated.id);
    cache.library.push(updated);
    cache.library.sort_by_key(|game| crate::library::sort_key(&game.name));
    state.save_cache(&cache);
    drop(cache);
    Ok(crate::snapshot(&state))
}

pub(crate) type VideoCleanup = Box<dyn FnOnce() + Send>;

pub(crate) struct EmulatorLaunch {
    pub(crate) game: Game,
    pub(crate) video_cleanup: Option<VideoCleanup>,
    #[cfg(windows)]
    pub(crate) check_startup_dialog: bool,
    // Keep a managed INI stable until the launcher has spawned the emulator.
    _video_launch: Option<std::sync::MutexGuard<'static, ()>>,
    _native_launch: std::sync::MutexGuard<'static, ()>,
}

pub(crate) fn game_for_launch(app: &AppHandle, game: &Game) -> Result<Option<EmulatorLaunch>, String> {
    if !game.source_id.starts_with("emu-") || game.source != "custom" { return Ok(None); }
    let native_launch = native_settings::lock_launch()?;
    let state = app.state::<AppState>();
    let _diagnostics = crate::log::emulator_config_scope(&game.id, "prepare");
    let (profile, rom, platform, graphics, per_game, audio, vita_title) = {
        let user = state.user.lock().unwrap();
        // An emulated game that lost its record, ROM or emulator stops here with a message;
        // Ok(None) let the launcher fall back to an old cached command, past every check below.
        let Some(custom) = user.custom.iter().find(|entry| entry.id == game.source_id) else { return Err("This game is missing one or more files".into()); };
        let Some(rom) = custom.rom_path.as_ref() else { return Err("Choose a local ROM file".into()); };
        let profiles = saved_profiles(&user.settings);
        let Some(profile) = game_profile(custom, &profiles) else { return Err("Set up an emulator and choose its ROM folder first.".into()); };
        let platform = game_emulation_platform(custom, &user.settings).map(str::to_owned);
        let game_graphics = game_graphics_override(&user, &game.id);
        let graphics = game_graphics.or_else(|| graphics_preference(&user.settings, &profile.id));
        let audio = emulator_audio::selected(&user.settings, profile)
            .and_then(|layout| emulator_audio::closest(profile, layout));
        let vita_title = (profile.preset == "vita3k").then(|| crate::vita3k_launch::stored_title(&custom.args)).flatten().map(str::to_owned);
        (profile.clone(), rom.clone(), platform, graphics, game_graphics.is_some(), audio, vita_title)
    };
    // Andrea, 11 Dec (E59): the RetroAchievements sign-in reaches an emulator set up after it, at its first game.
    if let Some((user, token)) = { let user = state.user.lock().unwrap(); (!user.accounts.retro_token.is_empty())
        .then(|| (user.accounts.retro_user.clone(), user.accounts.retro_token.clone())) } {
        let real = crate::library::real_path(&profile.executable);
        let hardcore = !emulation_textures::game_enhancements::launch_blocks_hardcore(&profile.preset, Path::new(&real), Path::new(&rom));
        if !hardcore { crate::log::info(&format!("retroachievements: hardcore off for this {} game, a cheat or patch it forbids is on", profile.preset)); }
        if let Err(error) = retro_login::apply_for_game(&profile, Some(&retro_login::Login { user: &user, token: &token }), hardcore) {
            crate::log::warn(&format!("retroachievements: sign-in not applied to {}: {error}", profile.preset));
        }
    }
    let executable = crate::library::real_path(&profile.executable);
    let binary = Path::new(&executable);
    native_settings::apply_aster_defaults(&profile, binary);
    let settings = state.user.lock().unwrap().settings.clone();
    native_settings::follow_profile(&profile, binary, &settings);
    let mut native = native_settings::overrides(&profile, binary);
    // Andrea, 21 Dec: «il gioco selezionato parta con quelle impostazioni particolari… invece che rispettare le
    // impostazioni generali».
    let own_settings = native_settings::game_settings::for_launch(
        &native_settings::game_settings::Subject { profile: &profile, binary, rom: Path::new(&rom), vita_title: vita_title.as_deref() },
        &native_settings::game_settings::kept_folder(), &mut native);
    let audio = match profile.preset.as_str() {
        "pcsx2" if native.has("SPU2/Output", "ExpansionMode") => None,
        "rpcs3" if native.has("Audio", "Audio Format") => None,
        "cemu" if native.has("Audio", "TVChannels") => None,
        "dolphin" if native.has("Core", "DPL2Decoder") || native.has("Core", "DSPHLE") => None,
        _ => audio,
    };
    let vita = profile.preset == "vita3k";
    static VITA_LAUNCH: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let mut video_launch = vita.then(|| VITA_LAUNCH.lock().unwrap_or_else(|error| error.into_inner()));
    let (path, mut args) = if vita {
        profile.validate(true)?;
        let path = PathBuf::from(&rom);
        let mut args = crate::vita3k_launch::launch(binary, &path, vita_title.as_deref())?;
        if !args.iter().any(|arg| arg == "-r") && crate::bios_folder::running("Vita3K.exe") {
            return Err("Close the emulator before starting another game".into());
        }
        crate::vita3k_launch::use_default_config(binary, &mut args)?;
        (path, args)
    } else {
        (validate_rom(&rom, &profile)?, profile.launch_arguments(Path::new(&rom)))
    };
    let extra = if vita { Vec::new() } else {
        crate::launch_arguments::configured(app, game)?.into_iter().map(|arg|
            arg.into_string().map_err(|_| "Invalid launch options")).collect::<Result<Vec<_>, _>>()?
    };
    // Check before Aster appends its own language option.
    let mame_default = profile.preset == "mame" && profile.kind == "files" && extra.is_empty()
        && !game.is_app() && mame_default_game(&profile.arguments, Path::new(&rom), platform.as_deref());
    let binary_is = |names: &[&str]| binary.file_name().is_some_and(|file|
        names.iter().any(|name| file.eq_ignore_ascii_case(name)));
    let name = binary.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let managed = managed_emulator_root(binary, &profile.preset, name).is_some();
    crate::log::emulation("INFO", "launch", &game.id, format_args!(
        "preset={} kind={} executable={binary:?} installation={}",
        profile.preset, profile.kind, if managed { "managed" } else { "external" }));
    if !managed {
        crate::log::emulation("INFO", "launch", &game.id, format_args!(
            "emulator options through CLI; shared configuration and managed-only graphics left to emulator"));
    }
    if profile.preset == "rpcs3" && profile.kind == "rpcs3" && binary_is(&["rpcs3.exe"]) {
        let config_directory = std::env::var_os("RPCS3_CONFIG_DIR");
        let data = binary.parent().and_then(|root| crate::emulator_bios::rpcs3_data_root(root, config_directory.as_deref()));
        let decision = configure_rpcs3_launch(
            &mut args, extra, &rom, &path, binary.parent().unwrap_or(binary), data.as_deref());
        crate::log::emulation(if decision.starts_with("firmware found") { "INFO" } else { "WARN" },
            "launch", &game.id, format_args!("RPCS3: {decision}"));
    } else if profile.preset == "mupen64plus" && binary_is(&["mupen64plus-ui-console.exe", "mupen64plus.exe"])
        && args.last() == Some(&rom) {
        configure_mupen_launch(&mut args, extra, |options| mupen_output_size(app, options));
    } else {
        let end = if matches!(profile.preset.as_str(), "dolphin" | "retroarch" | "pcsx2" | "duckstation") {
            args.iter().position(|arg| arg == "--").unwrap_or(args.len())
        } else { args.len() };
        args.splice(end..end, extra);
    }
    apply_single_window_options(&profile.preset, &mut args);
    if let (Some(name), Some(root), Some(language)) = (
        binary.file_name().and_then(|name| name.to_str()), binary.parent(), emulator_language::windows(),
    ) {
        let language_cli = match profile.preset.as_str() {
            "dolphin" => binary_is(&["Dolphin.exe"]),
            "xenia" => binary_is(&["xenia_canary.exe", "xenia.exe"]),
            "flycast" => binary_is(&["flycast.exe"]),
            "mame" => binary_is(&["mame.exe", "mame64.exe"]),
            _ => false,
        };
        let managed_package = managed_emulator(binary, &profile.preset, name, ".aster-package");
        if managed_package || language_cli {
            let explicit_language = match profile.preset.as_str() {
                "dolphin" if platform.as_deref() == Some("gc") => native.has("Core", "SelectedLanguage"),
                "flycast" => native.has("config", "Dreamcast.Language"),
                _ => false,
            };
            if !explicit_language {
                emulator_language::configure_arguments(&profile.preset, root, platform.as_deref(), &mut args, language);
            }
        }
        if managed_package {
            if let Err(error) = crate::emulator_guest_language::apply(&profile.preset, binary, &args, language) {
                crate::log::emulation("WARN", "launch", &game.id, format_args!("guest language: {error}"));
            }
        }
    }
    let end = args.iter().position(|arg| arg == "--").unwrap_or(args.len());
    let supplied = &args[..end];
    let render_target = graphics.and_then(|preference| preference.graphics.render_target());
    let mut video_cleanup = None;
    if profile.preset == "eden" && binary_is(&["eden.exe"]) && managed {
        if let Some(root) = binary.parent() {
            match crate::eden_setup::prepare(&root.join("user")) {
                Ok(done) => crate::log::emulation("INFO", "config", &game.id, format_args!("Eden: {done}")),
                Err(error) => crate::log::emulation("WARN", "config", &game.id, format_args!("Eden settings: {error}")),
            }
        }
        if let Ok(guard) = eden_game_improvements::LAUNCH.lock() {
            video_cleanup = eden_game_improvements::prepare(binary, Path::new(&rom), &args);
            video_launch = Some(guard);
        }
    } else if profile.preset == "eden" && profile.kind == "files" && binary_is(&["eden.exe"])
        && !managed && eden_game_improvements::direct_launch(&args, Path::new(&rom)) {
        if let Ok(guard) = eden_game_improvements::LAUNCH.lock() {
            match eden_exit::prepare(binary) {
                Ok(Some(cleanup)) => {
                    crate::log::emulation("INFO", "config", &game.id, format_args!("Eden: temporary exit setting"));
                    video_cleanup = Some(cleanup);
                    video_launch = Some(guard);
                }
                Ok(None) => {}
                Err(error) => crate::log::emulation("WARN", "config", &game.id, format_args!("{error}")),
            }
        }
    }
    if profile.preset == "dolphin" && binary_is(&["Dolphin.exe"]) {
        let redirected = dolphin_uses_explicit_profile(supplied.iter().map(String::as_str));
        if !redirected && managed_emulator(binary, "dolphin", "Dolphin.exe", "portable.txt") {
            let anisotropy = if per_game { None } else {
                profile.dolphin_anisotropy.as_ref().and_then(serde_json::Value::as_i64)
            };
            let (width, height) = render_target.unwrap_or_default();
            if graphics.is_some() || anisotropy.is_some() {
                apply_dolphin_graphics(&mut args, graphics, width, height, anisotropy, &native);
            }
            if let Some(layout) = audio {
                emulator_audio::dolphin_args(&mut args, layout);
            }
            if platform.as_deref() == Some("wii") && !native.has("Wiimote1", "Source") {
                match crate::dolphin_pads::prepare_wii(binary, &path) {
                    Ok(true) => crate::log::emulation("INFO", "config", &game.id, format_args!("Dolphin Wii: Sony motion paired to the emulated remote")),
                    Ok(false) => {}
                    Err(error) => crate::log::emulation("WARN", "config", &game.id, format_args!("Dolphin Wii: {error}")),
                }
            }
            if let Some(config) = binary.parent().map(|root| root.join("User/Config")) {
                match crate::dolphin_pads::prepare(&config) {
                    Ok((outcome, ports)) => {
                        crate::log::emulation("INFO", "config", &game.id, format_args!("Dolphin pads: {outcome}"));
                        for port in ports {
                            let key = format!("Dolphin.Core.SIDevice{port}");
                            let end = args.iter().position(|argument| argument == "--").unwrap_or(args.len());
                            let supplied = args[..end].iter().any(|argument| {
                                argument.split_once('=').is_some_and(|(name, _)| name.eq_ignore_ascii_case(&key))
                            });
                            if !supplied {
                                args.splice(end..end, ["--config".to_owned(), format!("{key}=6")]);
                            }
                        }
                    }
                    Err(error) => crate::log::emulation("WARN", "config", &game.id, format_args!("Dolphin pads: {error}")),
                }
            }
        }
        if !redirected {
            ensure_emulator_flag(&mut args, &["-b", "--batch"], "--batch");
            args.retain(|arg| !matches!(arg.as_str(), "-c" | "--confirm"));
            let end = args.iter().position(|arg| arg == "--").unwrap_or(args.len());
            args.splice(end..end, [
                "--config", "Dolphin.Display.Fullscreen=True",
                "--config", "Graphics.Settings.BorderlessFullscreen=True",
                "--config", "Dolphin.Interface.ConfirmStop=False",
                // Andrea, 14 Dec: buttons pressed in the Control Center must not reach the game.
                "--config", "Dolphin.Input.BackgroundInput=False",
                // Andrea, 11 Dec: no error pop-ups over the game and the mouse pointer never shown
                // (Dolphin's ShowCursor: 0 Never, 1 Constantly, 2 On movement).
                "--config", "Dolphin.Interface.UsePanicHandlers=False",
                "--config", "Dolphin.Interface.CursorVisibility=0",
                "--config", "Dolphin.Analytics.Enabled=False",
                "--config", "Dolphin.Analytics.PermissionAsked=True",
            ].map(str::to_owned));
        }
    } else if profile.preset == "ppsspp" {
        (video_launch, video_cleanup) = ppsspp_video::prepare(
            binary, &mut args, graphics.map(|preference| preference.graphics), per_game, render_target,
            &profile, &native, &own_settings.as_ref().map(|own| own.values()).unwrap_or_default(),
        )?;
    } else if profile.preset == "pcsx2" {
        let filter = profile.pcsx2_texture_filter.as_ref().and_then(serde_json::Value::as_u64);
        (video_launch, video_cleanup) = pcsx2_video::prepare(binary, supplied, graphics, per_game, render_target, audio, filter.filter(|_| !native.has("EmuCore/GS", "filter")), &native)?;
    } else if profile.preset == "duckstation" {
        let filter = profile.duckstation_texture_filter.as_ref().and_then(serde_json::Value::as_str);
        (video_launch, video_cleanup) = duckstation_video::prepare(binary, supplied, graphics, per_game, render_target, filter.filter(|_| !native.has("GPU", "TextureFilter")), &native)?;
    } else if profile.preset == "xbased" {
        if managed && !xbased_setup::own_configuration(args.iter().map(String::as_str)) {
            xbased_setup::launch_options(&mut args, graphics, render_target, audio, &native);
            // The patches xbased ships, matched to this screen before the game starts (a game the player
            // set by hand in Improvements keeps its choice).
            if let Some(root) = binary.parent() {
                match emulation_textures::game_enhancements::xbased_game::apply_for_screen(app, root, &game.id, Path::new(&rom)) {
                    Ok(Some(done)) => crate::log::emulation("INFO", "config", &game.id, format_args!("xbased patches: {done}")),
                    Ok(None) => {}
                    Err(error) => crate::log::emulation("WARN", "config", &game.id, format_args!("[{}] xbased patches: {error}", crate::failure::Code::XbasedPatchesFailed)),
                }
            }
        }
    } else if profile.preset == "xenia" {
        if managed {
            apply_xenia_graphics(&mut args, graphics, render_target, &native);
            if !xenia_config_from_cli(args.iter().map(String::as_str))
                && managed_emulator(binary, "xenia", "xenia_canary.exe", ".aster-package") {
                // Andrea, 14 Dec: Xenia had no profile, so nothing to keep achievements in. Aster's own Xenia
                // gets one, signed in at each launch unless the launch options name a profile themselves.
                let chosen = args.iter().take_while(|arg| *arg != "--").any(|arg| arg.starts_with("--logged_profile_slot_0_xuid"));
                if let Some(xuid) = binary.parent().filter(|_| !chosen).and_then(crate::xenia_profile::ensure) {
                    args.insert(0, format!("--logged_profile_slot_0_xuid={xuid}"));
                }
                video_cleanup = binary.parent().and_then(|root| crate::xenia_game_improvements::prepare(root, binary, &path, &mut args));
            }
        } else if binary_is(&["xenia_canary.exe", "xenia.exe"]) {
            ensure_emulator_flag(&mut args, &["--fullscreen"], "--fullscreen=true");
        }
    } else if profile.preset == "cemu" {
        if binary_is(&["Cemu.exe"]) {
            apply_cemu_fullscreen(&mut args);
            if managed {
                (video_launch, video_cleanup) = emulator_audio::prepare_file(binary, "cemu", &args, audio, native.has("", "console_language"))?;
            }
        }
    } else if profile.preset == "rpcs3" {
        (video_launch, video_cleanup) = emulator_audio::prepare_file(binary, "rpcs3", &args, audio, native.has("System", "Language"))?;
    } else if profile.preset == "mame" {
        if binary_is(&["mame.exe", "mame64.exe"]) {
            let root = managed_emulator_root(binary, "mame", "mame.exe");
            let present = cfg!(windows) && mame_default
                && app.get_window("main").is_some_and(|window| window.is_focused().unwrap_or(false));
            let external = root.is_none() && present
                && !state.user.lock().unwrap_or_else(|error| error.into_inner()).settings.aster.as_ref()
                    .and_then(|prefs| prefs.get("gameCompositorOff")).and_then(|games| games.get(&game.id))
                    .and_then(serde_json::Value::as_bool).unwrap_or(false);
            if let Some(flags) = mame_external_window(binary, &args, external) {
                args.extend(flags.into_iter().map(str::to_owned));
            } else {
                apply_mame_fullscreen(&mut args, root.as_deref(), binary.parent().filter(|_| binary.is_absolute()), present);
            }
            // Andrea, 17 Dec, the DualSense in every emulator: MAME's default joystick provider on Windows is
            // XInput plus DirectInput, which get nothing from a Bluetooth DualSense in SDL's full reports. This
            // build carries SDL's joystick provider; a provider chosen in mame.ini or the options stays as chosen.
            let chosen_ini = root.as_deref().and_then(|root| fs::read_to_string(root.join("mame.ini")).ok())
                .is_some_and(|ini| ini.lines().any(|line| line.trim_start().starts_with("joystickprovider")));
            if root.is_some() && !chosen_ini && !args.iter().any(|arg| arg == "-joystickprovider" || arg == "-joystick_provider") {
                let end = args.iter().position(|arg| arg == "--").unwrap_or(args.len());
                args.splice(end..end, ["-joystickprovider".to_owned(), "sdljoy".to_owned()]);
            }
        }
    } else if profile.preset == "flycast" {
        if binary_is(&["flycast.exe"]) {
            let preference = if managed { graphics } else { None };
            configure_flycast_launch(&mut args, &rom, &path, binary, preference, render_target, &native)?;
        }
    } else if profile.preset == "azahar" {
        (video_launch, video_cleanup) = azahar_video::prepare(binary, &mut args, &rom, graphics.filter(|_| !native.has("Renderer", "resolution_factor")), per_game, render_target)?;
    } else if profile.preset == "retroarch" {
        let custom_config = retroarch_uses_explicit_profile(supplied.iter().map(String::as_str));
        let managed = !custom_config && managed_emulator(binary, "retroarch", "retroarch.exe", "retroarch.cfg");
        let (mut video, shader) = match graphics.filter(|_| managed).zip(binary.parent()) {
            Some((preference, root)) => retroarch_video(preference, root, supplied, &native),
            None => (String::new(), None),
        };
        video.push_str("\nvideo_fullscreen = \"true\"\nvideo_windowed_fullscreen = \"true\"\nquit_press_twice = \"false\"\n");
        // Andrea, 14 Dec: buttons pressed in the Control Center must not reach the game: RetroArch pauses
        // while it is not in front.
        video.push_str("pause_nonactive = \"true\"\n");
        // Andrea, 17 Dec: «È il modo in cui si interfaccia Aster con RetroArch che non riesce a passare quel tipo
        // di comando, esattamente come succedeva per Eden». Aster's RetroArch ran the "xinput" joypad driver,
        // which reads Xbox pads and, for the rest, DirectInput: a DualSense on Bluetooth that SDL (Aster) has
        // switched to its full reports gives DirectInput nothing. RetroArch's SDL2 driver reads it natively and
        // ships the "PS5 Controller (DualSense)" profile, as it does Xbox, 8BitDo and the others. Player 1 is the
        // first pad, autodetected. A driver chosen in the emulator's settings stays as chosen.
        if managed && !native.has("", "input_joypad_driver") {
            video.push_str("input_joypad_driver = \"sdl2\"\ninput_autodetect_enable = \"true\"\n");
            if !native.has("", "input_player1_joypad_index") {
                video.push_str("input_player1_joypad_index = \"0\"\n");
            }
        }
        if managed && supplied.len() == 3 && supplied[0] == "-L" && supplied[2] == rom {
            video.push_str(&emulation_textures::game_enhancements::retro_cheats::launch(
                &profile, platform.as_deref(), &path, &state,
            )?);
            // Only a stock Nintendo DS command may use the optional verified core.
            // Keep the profile and cached command unchanged for rollback.
            if args.len() == 3 && platform.as_deref() == Some("nds") && profile.kind == "files"
                && Path::new(&profile.executable) == binary
                && crate::emulator_portable::melonds_core::stock_arguments(binary, &profile.arguments)
                && args[1] == profile.arguments[1] {
                if let Some(core) = crate::emulator_portable::melonds_core::selected(binary) {
                    args[1] = core;
                }
            }
        }
        if let Some(own) = own_settings.as_ref().filter(|_| managed) { own.retroarch(&mut video)?; }
        if let Some(config) = crate::emulator_bios::retroarch_launch_config(&state, profile.bios_folder.as_deref(), &video)? {
            retroarch_append_config(&mut args, &config)?;
        }
        if let Some(shader) = shader {
            args.insert(0, format!("--set-shader={shader}"));
        }
    }
    if profile.preset == "rpcs3" && binary_is(&["rpcs3.exe"]) {
        if let Some(root) = portable_rpcs3_root(binary) {
            if managed {
                configure_rpcs3_window(&root, None)?;
                match crate::rpcs3_pads::prepare(&root) {
                    Ok(outcome) => crate::log::emulation("INFO", "config", &game.id, format_args!("RPCS3 pads: {outcome}")),
                    Err(error) => crate::log::emulation("WARN", "config", &game.id, format_args!("RPCS3 pads: {error}")),
                }
                match crate::rpcs3_database::apply(&root, &path, |section, key| native.has(section, key)) {
                    Ok(outcome) => crate::log::emulation("INFO", "config", &game.id, format_args!("RPCS3 database: {outcome}")),
                    Err(error) => crate::log::emulation("WARN", "config", &game.id, format_args!("RPCS3 database: {error}; launching with the global settings")),
                }
                match crate::rpcs3_patches::enable(&root) {
                    Ok(outcome) => crate::log::emulation("INFO", "config", &game.id, format_args!("RPCS3 patches: {outcome}")),
                    Err(error) => crate::log::emulation("WARN", "config", &game.id, format_args!("RPCS3 patches: {error}")),
                }
                // The list is refreshed in the background for the next launch; this one uses what is on disk.
                let (patch_root, game_id) = (root.clone(), game.id.clone());
                tauri::async_runtime::spawn(async move {
                    match crate::rpcs3_patches::refresh(patch_root.clone()).await {
                        Ok(true) => {
                            let outcome = crate::rpcs3_patches::enable(&patch_root).unwrap_or_else(|error| error.to_owned());
                            crate::log::emulation("INFO", "config", &game_id, format_args!("RPCS3 patch list updated; {outcome}"));
                        }
                        Ok(false) => {}
                        Err(error) => crate::log::emulation("WARN", "config", &game_id, format_args!("RPCS3 patch list not updated: {error}")),
                    }
                });
            } else {
                let ini = root.join("portable/GuiConfigs/CurrentSettings.ini");
                if ini.is_file() && rom_discovery::plain_path(&ini) {
                    let guard = crate::emulator_bios::BIOS_IMPORT.lock()
                        .map_err(|_| "Could not apply the PlayStation 3 settings")?;
                    if managed_binary_running(binary).is_ok_and(|running| !running) {
                        match configure_rpcs3_window(&root, Some(binary)) {
                            Ok(cleanup) => {
                                video_cleanup = cleanup;
                                video_launch = Some(guard);
                            }
                            Err(error) => crate::log::emulation("WARN", "config", &game.id, format_args!(
                                "external RPCS3 settings: {error}; continuing with game command line")),
                        }
                    } else {
                        crate::log::emulation("WARN", "config", &game.id, format_args!(
                            "external RPCS3 settings left alone because the emulator is running or could not be checked"));
                    }
                }
            }
        } else {
            crate::log::emulation("INFO", "launch", &game.id, format_args!(
                "RPCS3 shared GUI preferences left to the emulator; using game command line"));
        }
    }
    if let Some(own) = &own_settings {
        own.arguments(&mut args)?;
        if own.count() > 0 {
            crate::log::emulation("INFO", "config", &game.id, format_args!("{} settings of this game alone applied", own.count()));
        }
    }
    crate::emulator_bios::log_launch_firmware(&game.id, &profile.preset, &executable, &args, platform.as_deref(), managed);
    #[cfg(windows)]
    let executable = if profile.preset == "cemu" && platform.as_deref() == Some("wiiu") && managed {
        if let Some(sidecar) = cemu_ready::select(app, binary, &path, &args)? {
            crate::log::emulation("INFO", "launch", &game.id, format_args!("using the verified Cemu 2.6 TV-frame runtime"));
            sidecar.to_str().map_or(executable, crate::library::real_path)
        } else { executable }
    } else { executable };
    crate::log::emulation("INFO", "launch", &game.id, format_args!(
        "command executable={executable:?} rom={rom:?} args={:?}", crate::log::emulator_arguments(&args, &rom)));
    let cwd = Path::new(&executable).parent().and_then(Path::to_str).map(str::to_owned);
    let mut updated = game.clone();
    updated.launch = crate::model::Launch::Exe { path: executable, args, cwd };
    // A cold library cache does not reconstruct the selected ROM for the launcher.
    updated.emulated_title_path = Some(rom);
    updated.emulation_platform = platform;
    updated.installed = true;
    updated.size_bytes = fs::metadata(path).ok().map(|meta| meta.len());
    Ok(Some(EmulatorLaunch { game: updated, video_cleanup, _video_launch: video_launch, _native_launch: native_launch,
        #[cfg(windows)]
        check_startup_dialog: matches!(profile.preset.as_str(), "azahar" | "dolphin" | "pcsx2" | "duckstation" | "ppsspp" | "rpcs3"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reimport_updates_archive_stems_but_keeps_distinct_titles_and_ids() {
        let title = || Some("Metal Slug".to_owned());
        assert_eq!(reimport_title("mslug", "mslug", title()), "Metal Slug");
        assert_eq!(reimport_title("MSLUG", "mslug", title()), "Metal Slug");
        assert_eq!(reimport_title("mslug", "My edition", title()), "My edition");
        assert_eq!(reimport_title("mslug", "mslug", None), "mslug");
        let rom = "D:/Arcade/mslug.zip";
        assert_eq!(emulation_path_key(rom), emulation_path_key(r"d:\arcade\MSLUG.ZIP"));
        assert_eq!(import_key(rom, "arcade"), import_key("d:/arcade/MSLUG.ZIP", "arcade"));
        assert_ne!(import_key(rom, "arcade"), import_key(rom, "another-profile"));
    }

    #[test]
    fn unnumbered_rom_art_cannot_override_a_picked_record_or_another_console() {
        let source = crate::store::EmulationCatalogMatch {
            id: 0, console: "arcade".into(), title: "Metal Slug".into(), year: None,
        };
        let picked = crate::store::EmulationCatalogMatch { id: 42, ..source.clone() };
        let key = "mslug.zip";
        let mut settings = Settings::default();
        settings.aster = Some(serde_json::json!({"emulation":{"reviewCatalog":{(key):source}}}));
        assert!(prepared_art_current(&source, Some("arcade"), None, &settings, key, None));
        assert!(!prepared_art_current(&source, Some("nes"), None, &settings, key, None));
        assert!(!prepared_art_current(&source, Some("arcade"), None, &settings, key, Some(&picked)));
        settings.aster.as_mut().unwrap()["emulation"]["associations"] =
            serde_json::json!({(key):{"platform":"arcade","databaseId":42}});
        assert!(!prepared_art_current(&source, Some("arcade"), None, &settings, key, None));
        assert!(prepared_art_current(&picked, Some("arcade"), None, &settings, key, Some(&picked)));
    }

    #[test]
    fn changing_a_rom_match_invalidates_only_its_automatic_art() {
        let mut cache = crate::store::Cache::default();
        let mut picked = crate::model::Art::default();
        picked.cover.push("my-cover.png".into());
        cache.art.insert("custom:one".into(), Default::default());
        cache.art.insert("custom:two".into(), Default::default());
        cache.linked_cover_sources.insert("custom:one".into(), vec!["old".into()]);
        cache.linked_cover_associations.insert("custom:one".into(), "old".into());
        clear_rom_cache(&mut cache, "custom:one");
        assert!(!cache.art.contains_key("custom:one"));
        assert!(cache.art.contains_key("custom:two"));
        assert!(!cache.linked_cover_sources.contains_key("custom:one"));
        assert!(!cache.linked_cover_associations.contains_key("custom:one"));
        let mut settings = Settings::default();
        settings.aster = Some(serde_json::json!({"emulation":{"reviewArtwork":{
            "mslug.zip":{"cover":"https://example.test/other.png", "logo":"https://example.test/logo.png"}
        }}}));
        assert!(apply_review_artwork(&settings, "mslug.zip", Path::new("."), &mut picked));
        assert_eq!(picked.cover, ["my-cover.png"]);
        assert_eq!(picked.logo, ["https://example.test/logo.png"]);
    }

    #[test]
    fn mupen_fullscreen_uses_the_physical_output_without_saving_or_moving_the_rom() {
        let mut args = ["--configdir", "Profile A", "--fullscreen", "Game 1.v64"].map(str::to_owned).to_vec();
        configure_mupen_launch(&mut args, vec!["--set".into(), "Core[OnScreenDisplay]=False".into()], |_| Some((3440, 1440)));
        apply_single_window_options("mupen64plus", &mut args);
        assert_eq!(args, ["--resolution", "3440x1440", "--nosaveoptions", "--configdir", "Profile A",
            "--fullscreen", "--set", "Core[OnScreenDisplay]=False", "Game 1.v64"]);
        let mut args = vec!["--nosaveoptions".into(), "Game.z64".into()];
        configure_mupen_launch(&mut args, Vec::new(), |_| Some((3840, 2160)));
        assert_eq!(args, ["--resolution", "3840x2160", "--nosaveoptions", "Game.z64"]);
    }

    #[test]
    fn mupen_manual_video_options_take_priority_over_the_desktop() {
        for manual in [vec!["--windowed"], vec!["--resolution", "1280x720"], vec!["--resolution=800x600"],
            vec!["--set", "Video-General[ScreenWidth]=960"], vec!["--set", "Video-General[ScreenHeight]=720"],
            vec!["--set", "Video-General[Fullscreen]=False"]] {
            let mut args = vec!["Game.v64".into()];
            configure_mupen_launch(&mut args, manual.iter().map(|s| s.to_string()).collect(), |_| panic!("explicit output"));
            assert_eq!(args.last().unwrap(), "Game.v64");
            assert_eq!(&args[..args.len() - 1], manual.as_slice());
            apply_single_window_options("mupen64plus", &mut args);
            if manual[0] == "--windowed" || manual.last().unwrap().contains("[Fullscreen]") {
                assert!(!args.iter().any(|s| s == "--fullscreen"));
            }
        }
        for size in [None, Some((0, 1080)), Some((1920, 0))] {
            let mut args = vec!["--fullscreen".into(), "Game.z64".into()];
            configure_mupen_launch(&mut args, Vec::new(), |_| size);
            assert_eq!(args, ["--fullscreen", "Game.z64"]);
        }
    }

    #[test]
    fn mupen_native_sizes_other_than_the_rice_default_are_preserved() {
        assert!(mupen_default_output(""));
        assert!(mupen_default_output("[Video-General]\r\nFullscreen = True\r\nScreenWidth = 640\r\nScreenHeight = 480\r\n"));
        assert!(!mupen_default_output("[Video-General]\nScreenWidth=640\nScreenHeight=512"));
        assert!(!mupen_default_output("[Video-General]\nScreenHeight=480"));
        assert!(!mupen_default_output("[Video-General]\nScreenWidth=640\nScreenWidth=1280\nScreenHeight=480"));
    }

    #[cfg(windows)]
    #[test]
    fn saturn_preserves_fullscreen_only_for_the_resolved_mednafen_disc() {
        let eligible = |name: &str, args: &[&str], platform: &str| {
            let args = args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
            saturn_fullscreen(Path::new(name), &args, Some(platform), Some("game.cue"))
        };
        let default_args = ["-video.fs", "1", "game.cue"];
        assert!(eligible("MEDNAFEN.EXE", &default_args, "saturn"));
        assert!(!eligible("other.exe", &default_args, "saturn"));
        assert!(!eligible("mednafen.exe", &default_args, "ps1"));
        assert!(!eligible("mednafen.exe", &["-video.fs", "0", "game.cue"], "saturn"));
        assert!(!eligible("mednafen.exe", &["-video.fs", "1", "other.cue"], "saturn"));
        assert!(!eligible("mednafen.exe", &["-video.fs", "1", "-debugger", "game.cue"], "saturn"));
    }

    #[test]
    fn mame_default_only_for_recognizable_arcade_games() {
        let mut template = ["{romName}", "-rompath", "{romDir};roms"].map(str::to_owned).to_vec();
        let eligible = |args: &[String], rom: &str, platform| mame_default_game(args, Path::new(rom), platform);
        for rom in ["gridlee.zip", "pac_man.7Z"] { assert!(eligible(&template, rom, Some("arcade"))); }
        for rom in ["-cfg.zip", "_foo.zip", "game 1.zip", "game.chd"] { assert!(!eligible(&template, rom, Some("arcade"))); }
        assert!(!eligible(&template, "game.zip", Some("mame")));
        template.push("-video".into());
        assert!(!eligible(&template, "game.zip", Some("arcade")));
    }

    #[test]
    fn mame_external_window_requires_stock_arcade_launch_without_native_profiles() {
        let root = std::env::temp_dir().join(format!("aster-mame-external-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let binary = root.join("mame.exe");
        fs::write(&binary, []).unwrap();
        let args = ["gridlee", "-rompath", "games;roms"].map(str::to_owned);
        assert_eq!(mame_external_window(&binary, &args, true), None);
        fs::create_dir_all(root.join("bgfx/chains")).unwrap();
        fs::write(root.join("bgfx/chains/default.json"), "{}").unwrap();
        assert_eq!(mame_external_window(&binary, &args, true),
            Some(vec!["-window", "-maximize", "-noswitchres", "-keepaspect", "-skip_gameinfo", "-nowriteconfig", "-noconfirm_quit"]));
        assert_eq!(mame_external_window(&binary, &args, false), None);
        for option in ["-noskip_gameinfo", "-nokeepaspect"] {
            let mut custom = args.to_vec();
            custom.push(option.into());
            assert_eq!(mame_external_window(&binary, &custom, true), None);
        }
        let legacy = root.join("mame64.exe");
        fs::write(&legacy, []).unwrap();
        assert_eq!(mame_external_window(&legacy, &args, true), None);
        for (pair, allowed) in [(["-language", "Italian"], true), (["-language", "-window"], false),
            (["-video", "gdi"], false), (["-inipath", "custom"], false)] {
            let mut configured = args.to_vec();
            configured.extend(pair.map(str::to_owned));
            assert_eq!(mame_external_window(&binary, &configured, true).is_some(), allowed);
        }
        for dir in ["", "source", "ini", "ini/source"] {
            fs::create_dir_all(root.join(dir)).unwrap();
            let config = root.join(dir).join("mame.INI");
            fs::write(&config, "video gdi").unwrap();
            assert_eq!(mame_external_window(&binary, &args, true), None);
            assert_eq!(fs::read_to_string(&config).unwrap(), "video gdi");
            fs::remove_file(config).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mame_borderless_keeps_legacy_options_outside_default_launch() {
        let root = std::env::temp_dir().join(format!("aster-mame-window-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let run = |managed: bool, present, flags: &[&str]| {
            let mut args = ["gridlee", "-rompath", "games;roms"].map(str::to_owned).to_vec();
            args.extend(flags.iter().map(|s| s.to_string()));
            apply_mame_fullscreen(&mut args, managed.then_some(root.as_path()), Some(root.as_path()), present);
            args
        };
        let native = ["gridlee", "-rompath", "games;roms", "-nowindow", "-skip_gameinfo", "-noconfirm_quit"];
        assert_eq!(run(true, true, &[]), native);
        fs::create_dir_all(root.join("bgfx/chains")).unwrap();
        fs::write(root.join("bgfx/chains/default.json"), "{}").unwrap();
        assert_eq!(run(false, true, &[]), native);
        assert_eq!(run(true, true, &["-language", "Italian"]), ["gridlee", "-rompath", "games;roms",
            "-language", "Italian", "-window", "-maximize", "-noswitchres", "-skip_gameinfo", "-video", "bgfx",
            "-bgfx_backend", "d3d11", "-nowriteconfig", "-noconfirm_quit"]);
        assert_eq!(run(true, false, &["-video", "gdi"]), ["-nowindow", "-noswitchres", "-video", "bgfx",
            "-bgfx_backend", "d3d11", "-nowriteconfig", "gridlee", "-rompath", "games;roms",
            "-video", "gdi", "-nowindow", "-noconfirm_quit"]);
        assert_eq!(run(true, false, &["-inipath", "custom"]), ["gridlee", "-rompath", "games;roms",
            "-inipath", "custom", "-nowindow", "-noconfirm_quit"]);
        for dir in ["", "source", "ini", "ini/source"] {
            fs::create_dir_all(root.join(dir)).unwrap();
            let config = root.join(dir).join("user.INI");
            fs::write(&config, "video gdi").unwrap();
            assert_eq!(run(true, true, &[]), native);
            fs::remove_file(config).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mame_user_ini_keeps_its_own_keys_and_aster_defaults() {
        let root = std::env::temp_dir().join(format!("aster-mame-user-ini-{}", std::process::id()));
        fs::create_dir_all(root.join("bgfx/chains")).unwrap();
        fs::write(root.join("bgfx/chains/default.json"), "{}").unwrap();
        let run = |ini: &str| {
            fs::write(root.join("mame.ini"), ini).unwrap();
            let mut args = ["gridlee", "-rompath", "games;roms"].map(str::to_owned).to_vec();
            apply_mame_fullscreen(&mut args, Some(&root), Some(&root), true);
            args[3..].join(" ")
        };
        let aster = "-window -maximize -noswitchres -skip_gameinfo -video bgfx -bgfx_backend d3d11 -nowriteconfig -noconfirm_quit";
        assert_eq!(run("keyboardprovider win32\r\n"), aster);
        assert_eq!(run("\u{feff}# mine\r\nKeyboardProvider   win32\r\n"), aster);
        // A value equal to MAME's default counts as not chosen (Andrea, 21 Dec).
        assert_eq!(run("skip_gameinfo 0\r\n"), aster);
        assert_eq!(run("skip_gameinfo 1\r\n"), "-window -maximize -noswitchres -video bgfx -bgfx_backend d3d11 -nowriteconfig -noconfirm_quit");
        assert_eq!(run("window 1\r\nkeyboardprovider win32\r\n"), "-maximize -noswitchres -skip_gameinfo -video bgfx -bgfx_backend d3d11 -nowriteconfig -noconfirm_quit");
        assert_eq!(run("window 0\r\nskip_gameinfo 0\r\n"), aster);
        assert_eq!(run("video gdi\r\n"), "-nowindow -skip_gameinfo -noconfirm_quit");
        let binary = root.join("mame.exe");
        fs::write(&binary, []).unwrap();
        let args = ["gridlee", "-rompath", "games;roms"].map(str::to_owned);
        let external = || mame_external_window(&binary, &args, true).map(|flags| flags.join(" "));
        fs::write(root.join("mame.ini"), "keyboardprovider win32\r\n").unwrap();
        assert_eq!(external().as_deref(), Some("-window -maximize -noswitchres -keepaspect -skip_gameinfo -nowriteconfig -noconfirm_quit"));
        fs::write(root.join("mame.ini"), "skip_gameinfo 1\r\nkeepaspect 0\r\n").unwrap();
        assert_eq!(external().as_deref(), Some("-window -maximize -noswitchres -nowriteconfig -noconfirm_quit"));
        fs::write(root.join("mame.ini"), "window 1\r\n").unwrap();
        assert_eq!(external().as_deref(), Some("-maximize -noswitchres -keepaspect -skip_gameinfo -nowriteconfig -noconfirm_quit"));
        fs::write(root.join("mame.ini"), "window 0\r\n").unwrap();
        assert_eq!(external().as_deref(), Some("-window -maximize -noswitchres -keepaspect -skip_gameinfo -nowriteconfig -noconfirm_quit"));
        fs::write(root.join("mame.ini"), "maximize 0\r\n").unwrap();
        assert_eq!(external(), None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mame_user_ini_options_merge_one_by_one_as_mame_reads_them() {
        let root = std::env::temp_dir().join(format!("aster-mame-per-option-{}", std::process::id()));
        fs::create_dir_all(root.join("bgfx/chains")).unwrap();
        fs::write(root.join("bgfx/chains/default.json"), "{}").unwrap();
        let run = |ini: &[u8], present| {
            fs::write(root.join("mame.ini"), ini).unwrap();
            let mut args = ["gridlee", "-rompath", "games;roms"].map(str::to_owned).to_vec();
            apply_mame_fullscreen(&mut args, Some(&root), Some(&root), present);
            args.join(" ")
        };
        let game = "gridlee -rompath games;roms";
        let aster = format!("{game} -window -maximize -noswitchres -skip_gameinfo -video bgfx -bgfx_backend d3d11 -nowriteconfig -noconfirm_quit");
        let without = |flag: &str| aster.replacen(&format!(" {flag}"), "", 1);
        let native = format!("{game} -nowindow -skip_gameinfo -noconfirm_quit");
        for (ini, expected) in [
            // Aliases and "no" names; an INI line keeps its literal value.
            ("nowindow 1\r\n", without("-window")), ("w 1\n", without("-window")), ("ka 0\r\n", aster.clone()),
            ("wc 1\r\n", without("-nowriteconfig")), ("noswitchres 0\r\n", aster.clone()), ("noswitchres 1\r\n", without("-noswitchres")),
            ("video \"bgfx\" # mine\r\n", without("-video bgfx")), ("bgfx_backend dx11\r\n", without("-bgfx_backend d3d11")),
            // MAME ignores these lines: wrong case, invalid boolean, name without value.
            ("Window 0\r\n", aster.clone()), ("window yes\r\n", aster.clone()), ("window\r\n", aster.clone()),
            // Look-only options and default values keep Aster's window.
            ("bgfx_screen_chains crt-geom\r\nnumscreens 1\r\nscreen auto\r\nr0 auto\r\n", aster.clone()),
            // A full `mame -createconfig` file: every option at its default counts as not chosen.
            ("window 0\r\nmaximize 1\r\nvideo auto\r\nbgfx_backend auto\r\nkeepaspect 1\r\nskip_gameinfo 0\r\nswitchres 0\r\nwriteconfig 0\r\nreadconfig 1\r\nnumscreens 1\r\ninipath .;ini;ini/presets\r\nbgfx_path bgfx\r\nattach_window \"\"\r\nresolution auto\r\n", aster.clone()),
            // Values the borderless window can't follow keep MAME's own layout.
            ("video gdi\r\n", native.clone()), ("video auto\r\n", aster.clone()), ("video BGFX\r\n", native.clone()),
            ("bgfx_backend vulkan\r\n", native.clone()), ("maximize 0\r\n", native.clone()), ("numscreens 2\r\n", native.clone()),
            ("r 1920x1080\r\n", native.clone()), ("bgfx_path D:\\bgfx\r\n", native.clone()),
            ("keepaspect 0\rvideo gdi\r", native.clone()),
            ("now 0\r\n", aster.clone()), ("now 1\r\n", without("-window")),
        ] {
            assert_eq!(run(ini.as_bytes(), true), expected, "{ini:?}");
        }
        let mut utf16 = vec![0xff, 0xfe];
        utf16.extend("maximize 0\r\n".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(run(&utf16, true), native.clone());
        assert_eq!(run(&[0xff, 0xfe, 0, 0, b'w', 0, 0, 0], true), format!("{game} -nowindow -noconfirm_quit"));
        fs::write(root.join("gridlee.ini"), "maximize 0\r\n").unwrap();
        assert_eq!(run(b"window 1\r\n", true), format!("{game} -skip_gameinfo -noconfirm_quit"));
        fs::remove_file(root.join("gridlee.ini")).unwrap();
        // Outside the dashboard the exact prefix goes in whole, or not at all when it would override the user.
        let prefix = MAME_BGFX_FULLSCREEN_ARGS.join(" ");
        assert_eq!(run(b"keepaspect 0\r\n", false), format!("{prefix} {game} -nowindow -noconfirm_quit"));
        assert_eq!(run(b"window 1\r\n", false), format!("{game} -noconfirm_quit"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rpcs3_iso_uses_game_only_fullscreen_when_firmware_is_present() {
        let root = std::env::temp_dir().join(format!("aster-rpcs3-iso-launch-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let data = root.join("portable");
        let rom = root.join("game.iso");
        fs::write(&rom, []).unwrap();
        let canonical = rom.canonicalize().unwrap();
        let argument = rom.to_string_lossy().into_owned();
        let mut args = vec![argument.clone()];
        assert_eq!(configure_rpcs3_launch(&mut args, Vec::new(), &argument, &canonical, &root, Some(&data)),
            "firmware missing");
        assert_eq!(args, [argument.clone()]);
        for path in ["dev_flash/vsh/etc/version.txt", "dev_flash/sys/external/liblv2.sprx"] {
            let path = data.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"test").unwrap();
        }
        let mut args = vec!["--fullscreen".into(), "--".into(), argument.clone(), "guest".into()];
        assert_eq!(configure_rpcs3_launch(&mut args, Vec::new(), &argument, &canonical, &root, Some(&data)),
            "firmware found, fullscreen and no GUI");
        assert_eq!(args, ["--no-gui".to_owned(), "--fullscreen".into(), argument.clone(), "--".into(), "guest".into()]);
        fs::create_dir(data.join("config")).unwrap();
        fs::write(data.join("config/vfs.yml"), b"custom").unwrap();
        let mut args = vec![argument.clone()];
        assert_eq!(configure_rpcs3_launch(&mut args, Vec::new(), &argument, &canonical, &root, Some(&data)),
            "custom or unreadable VFS");
        assert_eq!(args, [argument]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn external_rpcs3_window_journal_restores_only_owned_settings() {
        let root = std::env::temp_dir().join(format!("aster-rpcs3-window-{}", std::process::id()));
        let ini = root.join("CurrentSettings.ini");
        fs::create_dir(&root).unwrap();
        fs::write(&ini, "[main_window]\nconfirmationBoxExitGame=false\ninfoBoxEnabledWelcome=true\nUnrelated=9\n").unwrap();
        let journal = root.join(RPCS3_WINDOW_JOURNAL);
        let saved = Rpcs3WindowSession {
            before: [Some("true".into()), None, None], applied: [Some("false".into()), Some("false".into()), None],
        };
        fs::write(&journal, serde_json::to_string(&saved).unwrap()).unwrap();
        restore_rpcs3_window(&root).unwrap();
        let config = fs::read_to_string(&ini).unwrap();
        assert_eq!(emulator_ini::optional_windows_value(&config, "main_window", "confirmationBoxExitGame"), Some(Some("true")));
        assert_eq!(emulator_ini::optional_windows_value(&config, "main_window", "infoBoxEnabledWelcome"), Some(Some("true")));
        assert!(config.contains("Unrelated=9"));
        assert!(!journal.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn managed_profiles_read_formats_added_after_they_were_saved() {
        // Each managed emulator saved with only the formats found at setup, then a game in another
        // format the emulator reads: the DuckStation playlists were the case Andrea met.
        for (preset, platform, folder, saved, later) in [
            ("duckstation", "ps1", "psx", "chd", ["m3u", "m3u8"]),
            ("flycast", "dreamcast", "dreamcast", "chd", ["gdi", "cdi"]),
            ("pcsx2", "ps2", "ps2", "iso", ["chd", "cso"]),
            ("dolphin", "wii", "wii", "rvz", ["wbfs", "wad"]),
            ("azahar", "3ds", "n3ds", "3ds", ["cia", "cci"]),
        ] {
            let profile: Profile = serde_json::from_value(serde_json::json!({
                "id": platform, "name": preset, "executable": "", "kind": "files",
                "preset": preset, "arguments": ["{rom}"], "extensions": [saved],
                "autoSystemFiles": true
            })).unwrap();
            let key = format!(r"f:\roms\{folder}");
            let mut bindings = [RefreshBinding { folder: key.clone(), key: key.clone(), platform: Some(platform.into()), profile }];
            for extension in later {
                let path = format!(r"{key}\game.{extension}");
                assert!(bindings[0].profile.validate(false).unwrap().contains(extension), "{preset} {extension}");
                assert_eq!(preferred_refresh_binding(&bindings, &path, platform), Some(0), "{preset} {extension}");
            }
            // A profile the player set up by hand keeps exactly the formats they chose.
            bindings[0].profile.auto_system_files = false;
            assert!(!bindings[0].profile.validate(false).unwrap().contains(later[0]), "{preset}");
            assert_eq!(preferred_refresh_binding(&bindings, &format!(r"{key}\game.{}", later[0]), platform), None, "{preset}");
        }
    }

    #[test]
    fn retroarch_custom_and_eden_profiles_gain_no_formats() {
        for (preset, saved) in [("retroarch", "z64"), ("custom", "z64"), ("", "z64"), ("eden", "nsp")] {
            let profile: Profile = serde_json::from_value(serde_json::json!({
                "id": "x", "name": "x", "executable": "", "kind": "files", "preset": preset,
                "arguments": ["{rom}"], "extensions": [saved], "autoSystemFiles": true
            })).unwrap();
            assert_eq!(profile.validate(false).unwrap(), HashSet::from([saved.to_owned()]), "{preset}");
        }
    }

    #[test]
    fn missing_roms_are_pruned_only_while_the_folder_is_available() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("aster-missing-roms-{}-{stamp}", std::process::id()));
        let folder = root.join("ps1");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&folder).unwrap();
        let folder_path = display_path(&folder);
        let user = crate::store::UserData {
            custom: vec![CustomGame {
                id: "emu-e20".into(), name: "E20".into(), path: String::new(), args: Vec::new(),
                rom_path: Some(display_path(&folder.join("missing.chd"))), emulator_profile: None, target: None,
            }],
            ..Default::default()
        };
        let bindings = [RefreshBinding {
            key: emulation_path_key(&folder_path), folder: folder_path, platform: Some("ps1".into()),
            profile: serde_json::from_value(serde_json::json!({
                "id": "probe", "name": "Probe", "executable": "", "extensions": [], "arguments": [], "kind": "emulator"
            })).unwrap(),
        }];
        let allowed = |platform: &str| platform == "ps1";
        let removed = missing_rom_games(&user, &bindings, &allowed);
        std::fs::remove_dir(&folder).unwrap();
        let absent_folder = missing_rom_games(&user, &bindings, &allowed);
        std::fs::remove_dir(&root).unwrap();
        assert_eq!(removed, vec!["emu-e20".to_owned()]);
        assert!(absent_folder.is_empty());
    }

    fn psf(entries: &[(&str, &str)]) -> Vec<u8> {
        let keys_start = 20 + 16 * entries.len();
        let (mut table, mut keys, mut values) = (Vec::new(), Vec::new(), Vec::new());
        for (key, value) in entries {
            let key_offset = keys.len() as u16;
            keys.extend_from_slice(key.as_bytes());
            keys.push(0);
            let value_offset = values.len() as u32;
            values.extend_from_slice(value.as_bytes());
            values.push(0);
            let len = value.len() as u32 + 1;
            table.extend_from_slice(&key_offset.to_le_bytes());
            table.extend_from_slice(&0x0204u16.to_le_bytes());
            table.extend_from_slice(&len.to_le_bytes());
            table.extend_from_slice(&len.to_le_bytes());
            table.extend_from_slice(&value_offset.to_le_bytes());
        }
        while keys.len() % 4 != 0 { keys.push(0); }
        let mut out = b"\0PSF".to_vec();
        out.extend_from_slice(&0x0101u32.to_le_bytes());
        out.extend_from_slice(&(keys_start as u32).to_le_bytes());
        out.extend_from_slice(&((keys_start + keys.len()) as u32).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        out.extend(table);
        out.extend(keys);
        out.extend(values);
        out
    }

    #[test]
    fn ps3_updates_and_game_data_are_not_listed_as_games() {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!("aster-ps3-category-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = |name: &str, category: &str| {
            let path = root.join(name);
            std::fs::create_dir_all(path.join("USRDIR")).unwrap();
            std::fs::write(path.join("USRDIR").join("EBOOT.BIN"), b"eboot").unwrap();
            std::fs::write(path.join("PARAM.SFO"), psf(&[("CATEGORY", category), ("TITLE", name)])).unwrap();
            path
        };
        let game = folder("BLUS30001", "DG");
        let update = folder("BLUS30001-UPDATE", "GD");
        let psn = folder("NPUB30001", "HG");
        assert_eq!(ps3_games(&game, &root).map(|rom| rom.name).as_deref(), Some("BLUS30001"));
        assert!(ps3_games(&update, &root).is_none());
        assert!(ps3_games(&psn, &root).is_some());
        assert!(!ps3_playable("2D") && !ps3_playable(" ms ") && ps3_playable("2P"));
        let update_boot = display_path(&update.join("USRDIR").join("EBOOT.BIN"));
        assert!(rom_discovery::inspect_file(&update_boot, None).is_err());
        let game_boot = display_path(&game.join("USRDIR").join("EBOOT.BIN"));
        assert_eq!(rom_discovery::inspect_file(&game_boot, None).unwrap().validated_console(), Some("ps3"));
        // The update folder is not looked into: its EBOOT.BIN is never a second copy of the game.
        std::fs::write(update.join("USRDIR").join("DATA.BIN"), b"data").unwrap();
        let (found, truncated) = rom_discovery::scan(&root, false);
        assert!(!truncated);
        let rows = serde_json::to_value(&found).unwrap();
        let paths = rows.as_array().unwrap().iter()
            .filter(|row| row["platform"] == "ps3")
            .flat_map(|row| row["paths"].as_array().unwrap())
            .map(|path| path.as_str().unwrap().to_owned())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(paths, std::collections::BTreeSet::from([
            game_boot,
            display_path(&psn.join("USRDIR").join("EBOOT.BIN")),
        ]));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn disc_descriptors_keep_incomplete_games_and_group_valid_tracks() {
        let directory = std::env::temp_dir().join(format!("aster-disc-descriptors-{}-{}", std::process::id(), now()));
        fs::create_dir(&directory).unwrap();
        let root = directory.canonicalize().unwrap();
        let playlist: Vec<u8> = std::iter::once(0xfeff).chain("Playlist.chd\r\n".encode_utf16())
            .flat_map(u16::to_le_bytes).collect();
        let files: [(&str, &[u8]); 12] = [
            ("Accent.cue", b"FILE \"track-\xe9.bin\" BINARY\nTRACK 01 MODE1/2352\n"),
            ("track-é.bin", b"track"),
            ("Incomplete.cue", b"FILE \"missing.bin\" BINARY\nTRACK 01 MODE1/2352\n"),
            ("Dream.gdi", b"1\n1 0 4 2352 \"dream track.bin\" 0\n"),
            ("dream track.bin", b"track"),
            ("Filed.ccd", b"[CloneCD]\nVersion=3\n"),
            ("Filed.img", b"disc"),
            ("Filed.sub", b"subchannel"),
            ("Independent.img", b"another disc"),
            ("Playlist.m3u", &playlist),
            ("Playlist.chd", b"playlist disc"),
            ("Broken.m3u", b"missing.chd\r\n"),
        ];
        let mut roms = Vec::new();
        for (name, data) in files {
            let path = root.join(name);
            fs::write(&path, data).unwrap();
            roms.push(Rom { path: display_path(&path), name: name.to_owned() });
        }
        let incomplete = consolidate_discs(&mut roms, &root);
        assert_eq!(incomplete, HashSet::from([display_path(&root.join("Incomplete.cue")), display_path(&root.join("Broken.m3u"))]));
        assert_eq!(roms.into_iter().map(|rom| rom.name).collect::<Vec<_>>(),
            ["Accent.cue", "Incomplete.cue", "Dream.gdi", "Filed.ccd", "Independent.img", "Playlist.m3u", "Broken.m3u"]);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn numbered_discs_keep_region_and_reject_ambiguous_numbers() {
        let directory = std::env::temp_dir().join(format!("aster-numbered-discs-{}-{}", std::process::id(), now()));
        fs::create_dir(&directory).unwrap();
        for name in ["Game (USA) (Disc 1).chd", "Game (USA) (Disc 2).bin", "Game (Europe) (Disc 2).chd"] {
            fs::write(directory.join(name), b"disc").unwrap();
        }
        fs::write(directory.join("Game (USA) (Disc 2).cue"), b"FILE \"Game (USA) (Disc 2).bin\" BINARY\n").unwrap();
        let first = directory.join("Game (USA) (Disc 1).chd");
        let formats = HashSet::from(["chd".to_owned(), "cue".to_owned(), "bin".to_owned()]);
        let discs = numbered_discs(&first, &formats);
        assert_eq!(discs.iter().map(|disc| disc.number).collect::<Vec<_>>(), [1, 2]);
        assert!(discs[1].path.ends_with("Game (USA) (Disc 2).cue"));
        fs::write(directory.join("Game (USA) (Disc 2) (Rev 1).chd"), b"disc").unwrap();
        assert!(numbered_discs(&first, &formats).is_empty());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn managed_graphics_presets_have_distinct_render_targets() {
        for (graphics, target, dolphin_scale, xenia_scale) in [
            (GraphicsPreset::Original, None, "1", "1"),
            (GraphicsPreset::Sharp, Some((1920, 1080)), "2", "1"),
            (GraphicsPreset::Max, Some((3840, 2160)), "4", "3"),
        ] {
            assert_eq!(graphics.render_target(), target);
            let preference = GraphicsPreference { graphics, widescreen: false, crt: false };
            let (width, height) = graphics.render_target().unwrap_or_default();
            let mut dolphin = Vec::new();
            apply_dolphin_graphics(&mut dolphin, Some(preference), width, height, None, &Default::default());
            assert!(dolphin.contains(&format!("Graphics.Settings.InternalResolution={dolphin_scale}")));
            assert!(dolphin.contains(&"Dolphin.Display.Fullscreen=True".to_owned()));

            let mut xenia = Vec::new();
            apply_xenia_graphics(&mut xenia, Some(preference), graphics.render_target(), &Default::default());
            assert!(xenia.contains(&format!("--draw_resolution_scale_x={xenia_scale}")));
            assert!(xenia.contains(&"--fullscreen=true".to_owned()));
        }
    }

    #[test]
    fn dolphin_graphics_preserves_explicit_options_and_respects_the_monitor() {
        let preference = GraphicsPreference { graphics: GraphicsPreset::Max, widescreen: true, crt: false };
        let mut args = vec!["--batch", "-C", "Audio.Settings.Unrelated=1", "--config=Graphics.settings.aspectratio=2",
            "--", r#"F:\Mario & Luigi\Cartella giochi\Game.rvz"#].into_iter().map(str::to_owned).collect();
        apply_dolphin_graphics(&mut args, Some(preference), 1920, 1080, None, &Default::default());
        assert_eq!(&args[..4], ["--batch", "-C", "Audio.Settings.Unrelated=1", "--config=Graphics.settings.aspectratio=2"]);
        assert_eq!(&args[args.len() - 2..], ["--", r#"F:\Mario & Luigi\Cartella giochi\Game.rvz"#]);
        assert!(args.contains(&"Graphics.Settings.InternalResolution=2".to_owned()));
        assert!(args.contains(&"Graphics.Enhancements.MaxAnisotropy=3".to_owned()));
        assert!(args.contains(&"Graphics.Settings.BorderlessFullscreen=True".to_owned()));
        assert!(args.contains(&"Dolphin.Display.FullscreenDisplayRes=Auto".to_owned()));
        assert!(args.iter().all(|arg| arg != "Graphics.Settings.AspectRatio=1"));

        for (graphics, width, height, scale) in [
            (GraphicsPreset::Original, 3840, 2160, 1),
            (GraphicsPreset::Sharp, 3840, 2160, 4),
            (GraphicsPreset::Sharp, 1280, 720, 1),
            (GraphicsPreset::Sharp, 0, 0, 1),
        ] {
            let mut args = Vec::new();
            apply_dolphin_graphics(&mut args, Some(GraphicsPreference { graphics, widescreen: false, crt: false }), width, height, None, &Default::default());
            assert!(args.contains(&format!("Graphics.Settings.InternalResolution={scale}")));
            assert!(args.contains(&"Graphics.Settings.AspectRatio=0".to_owned()));
        }
    }

    #[test]
    fn dolphin_anisotropy_sits_between_the_preset_and_explicit_arguments() {
        let preference = GraphicsPreference { graphics: GraphicsPreset::Max, widescreen: false, crt: false };
        let mut args = vec!["--".to_owned(), "game.rvz".to_owned()];
        apply_dolphin_graphics(&mut args, None, 0, 0, Some(4), &Default::default());
        assert_eq!(args, ["--config", "Graphics.Enhancements.MaxAnisotropy=4", "--", "game.rvz"]);

        let mut args = Vec::new();
        apply_dolphin_graphics(&mut args, Some(preference), 3840, 2160, Some(-1), &Default::default());
        assert_eq!(args.iter().filter(|arg| arg.starts_with("Graphics.Enhancements.MaxAnisotropy=")).collect::<Vec<_>>(),
            [&"Graphics.Enhancements.MaxAnisotropy=-1".to_owned()]);

        let mut explicit = vec!["-C".to_owned(), "Graphics.enhancements.maxanisotropy=1".to_owned()];
        apply_dolphin_graphics(&mut explicit, Some(preference), 3840, 2160, Some(4), &Default::default());
        assert!(explicit.iter().all(|arg| !arg.starts_with("Graphics.Enhancements.MaxAnisotropy=")));
        let mut invalid = Vec::new();
        apply_dolphin_graphics(&mut invalid, Some(preference), 3840, 2160, Some(99), &Default::default());
        assert!(invalid.iter().any(|arg| arg == "Graphics.Enhancements.MaxAnisotropy=3"));
    }

    #[test]
    fn a_bad_graphics_preference_does_not_discard_a_profile_or_its_global_fallback() {
        let settings = crate::store::Settings {
            aster: Some(serde_json::json!({
                "emulation": {"graphics": "sharp", "widescreen": true},
                "emulatorProfiles": [
                    {"id": "custom", "graphicsOverride": {"graphics": "original"}},
                    {"id": "legacy", "graphicsOverride": {"graphics": "future", "crt": true}}
                ]
            })),
            ..Default::default()
        };
        let local = graphics_preference(&settings, "custom").unwrap();
        assert!(local.graphics == GraphicsPreset::Original && !local.widescreen);
        let inherited = graphics_preference(&settings, "legacy").unwrap();
        assert!(inherited.graphics == GraphicsPreset::Sharp && inherited.widescreen);
        assert!(graphics_preference(&crate::store::Settings::default(), "legacy").is_none());
    }

    #[test]
    fn retroarch_keeps_the_last_explicit_append_and_inserts_only_one_option() {
        let mut args = ["-c", "Base cfg", "--appendconfig", "Early cfg", "--appendconfig=User config",
            "-L", "Aster core.dll", "--", "A & B.rom"].map(str::to_owned).to_vec();
        retroarch_append_config(&mut args, "Overlay cfg").unwrap();
        assert_eq!(args, ["--appendconfig", "User config|Overlay cfg", "-c", "Base cfg",
            "-L", "Aster core.dll", "--", "A & B.rom"]);
        let mut long = vec!["--appendconfig".to_owned(), "è".repeat(1024)];
        assert!(retroarch_append_config(&mut long, "overlay").is_err());
        let mut missing = vec!["--appendconfig".to_owned(), "--".to_owned()];
        assert!(retroarch_append_config(&mut missing, "overlay").is_err());
    }

    #[test]
    fn retroarch_shader_driver_ignores_comments_and_respects_the_first_value() {
        assert_eq!(retroarch_driver("\u{feff}video_driver = \"gl\" # Windows backend\nvideo_driver = \"vulkan\""), Some("gl"));
        assert_eq!(retroarch_driver("video_driver = vulkan # backend"), Some("vulkan"));
        assert_eq!(retroarch_driver("config_save_on_exit = \"true\""), Some("d3d11"));
        assert_eq!(retroarch_driver("#include \"user.cfg\"\nvideo_driver = \"gl\""), None);
    }

    #[test]
    fn discovery_resolves_known_executables_and_valid_trophy_profiles_without_importing() {
        let fixture = std::env::temp_dir().join(format!("aster-emulator-discovery-{}", std::process::id()));
        let installs = fixture.join("emulators");
        let dove = installs.join("Dolphin 5");
        let rpcs3 = installs.join("rpcs3");
        let roms = fixture.join("roms");
        let handheld = fixture.join("path");
        for folder in [
            dove.clone(), rpcs3.join("dev_hdd0/game"), rpcs3.join("dev_hdd0/home/00000001/trophy"),
            rpcs3.join("dev_hdd0/home/invalid/trophy"), roms.join("gc"), roms.join("wii"),
            handheld.join("mgba.exe"),
        ] {
            fs::create_dir_all(folder).unwrap();
        }
        let executable = dove.join("dolphin.exe");
        for file in [&executable, &rpcs3.join("rpcs3.exe"), &handheld.join("PPSSPPWindows64.exe"), &dove.join("unrelated.exe")] {
            fs::write(file, b"fixture").unwrap();
        }
        let result = discover(
            [executable, dove.join("unrelated.exe"), handheld.join("PPSSPPWindows64.exe")],
            &[installs], &[handheld], &[roms], &[],
        );
        fs::remove_dir_all(fixture).unwrap();
        assert_eq!(result.emulators.iter().map(|item| item.preset).collect::<Vec<_>>(), ["dolphin", "ppsspp", "rpcs3"]);
        assert_eq!(result.emulators[0].rom_folders.len(), 2);
        assert_eq!(result.emulators[2].rom_folders.len(), 1);
        assert_eq!(result.rpcs3_folders.len(), 1);
        assert!(result.rpcs3_folders[0].contains("00000001"));
    }

    #[test]
    fn profile_arguments_keep_argument_boundaries_and_dont_expand_a_rom_name() {
        let profile = Profile {
            id: "profile".into(), name: "Fixture".into(), executable: String::new(),
            extensions: vec!["chd".into()], arguments: vec!["-batch".into(), "--rom={rom}".into(), "{romName}".into()],
            kind: "files".into(), preset: "custom".into(), bios_folder: None, auto_system_files: false, psp_render_scale: None, psp_texture: None, dolphin_anisotropy: None, pcsx2_texture_filter: None, duckstation_texture_filter: None,
        };
        let path = Path::new("Folder B/A {romName} & B.chd");
        assert_eq!(profile.launch_arguments(path), ["-batch", "--rom=Folder B/A {romName} & B.chd", "A {romName} & B"]);
        assert_eq!(profile.validate(false).unwrap(), HashSet::from(["chd".to_string()]));
        assert_ne!(import_key("A.chd", "a"), import_key("B.chd", "a"));
    }

    #[test]
    fn automatic_system_files_only_target_requested_guided_profiles() {
        let directory = std::env::temp_dir().join(format!("aster-bios-targets-{}-{}", std::process::id(), now()));
        fs::create_dir(&directory).unwrap();
        let binary = directory.join("flycast.exe");
        fs::write(&binary, []).unwrap();
        let make_profile = |id, automatic| serde_json::json!({
            "id": id, "name": id, "executable": binary, "extensions": ["chd"],
            "kind": "files", "preset": "flycast", "arguments": [], "autoSystemFiles": automatic,
        });
        let settings = crate::store::Settings {
            aster: Some(serde_json::json!({ "emulatorProfiles": [
                make_profile("manual", false), make_profile("first-guided", true), make_profile("requested", true),
            ] })),
            ..Default::default()
        };
        let requested = bios_targets_for(&settings, Some(&["requested".to_owned()]), true);
        assert_eq!(requested.iter().map(|target| target.id.as_str()).collect::<Vec<_>>(), ["requested"]);
        assert!(bios_targets_for(&settings, Some(&["manual".to_owned()]), true).is_empty());
        fs::remove_file(binary).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn gba_zip_uses_the_same_profile_for_scanning_and_launching() {
        use std::io::Write;
        let directory = std::env::temp_dir().join(format!("aster-gba-zip-{}-{}", std::process::id(), now()));
        fs::create_dir(&directory).unwrap();
        let executable = directory.join("retroarch.exe");
        let core = directory.join("mgba_libretro.dll");
        fs::write(&executable, []).unwrap();
        fs::write(&core, []).unwrap();
        let archive = directory.join("Library archive.zip");
        let mut header = [0; 0xc0usize];
        header[0xac..0xb0].copy_from_slice(b"ASTP");
        header[0xb2] = 0x96;
        header[0xbd] = header[0xa0..0xbd].iter().fold(0xe7u8, |sum, byte| sum.wrapping_sub(*byte));
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        zip.start_file("Named cartridge.gba", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&header).unwrap();
        drop(zip.finish().unwrap());
        let profile: Profile = serde_json::from_value(serde_json::json!({
            "id": "gba-fixture", "name": "RetroArch", "executable": executable,
            "extensions": ["gba"], "kind": "files", "preset": "retroarch", "arguments": ["-L", core, "{rom}"],
        })).unwrap();
        let root = directory.to_str().unwrap();
        let path = archive.to_str().unwrap();
        let scanned = scan(root, &profile, true).unwrap();
        assert_eq!(scanned.roms.len(), 1);
        assert_eq!(scanned.roms[0].name, "Named cartridge");
        assert_eq!(selected_rom(root, path, &profile).unwrap()[0].name, "Named cartridge");
        assert_eq!(profile.launch_arguments(&archive), ["-L", core.to_str().unwrap(), path]);
        let mut wrong_core = profile;
        wrong_core.extensions.push("zip".into());
        wrong_core.arguments[1] = "snes9x_libretro.dll".into();
        assert!(validate_rom(path, &wrong_core).is_err());
        fs::remove_file(archive).unwrap();
        fs::remove_file(executable).unwrap();
        fs::remove_file(core).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}
