//! Lossless Scaling integration for Aster.
//!
//! Runs directly against user-provided or Steam-installed `Lossless.dll` inside
//! an isolated helper subprocess (`aster.exe --lossless-host`) — no WPF window,
//! no `SendInput` keyboard emulation, and full crash isolation from Aster/WebView2.
//!
//! `Lossless.dll` is never bundled with Aster: it is either auto-detected from
//! the user's Steam Lossless Scaling installation (AppID 993090) or imported by
//! the user into Aster's Tools folder via Settings.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

pub(crate) const STEAM_APP_ID: u32 = 993090;
const UNAVAILABLE: &str = "Lossless Scaling is not installed";
const WRITE_FAILED: &str = "Could not save Lossless Scaling settings";
const LAUNCH_FAILED: &str = "Could not start Lossless Scaling";
const TOGGLE_FAILED: &str = "Could not toggle Lossless Scaling";
const NO_GAME_FOREGROUND: &str = "Switch to a game before enabling scaling";
const INVALID_DLL: &str = "Selected file is not a valid Lossless.dll";
const CAPTURE_FAILED_MSG: &str = "Capture failed — switch the game to Borderless Windowed mode";

/// Default `config.ini` expected by `Lossless.dll` in its working directory
/// (controls FPS counter font/scale/color and LSFG capture/pacing parameters).
const DEFAULT_CONFIG_INI: &str = "\
[rendering]
flush = 1

[capture]
frametime_buffer_size = 15
frametime_buffer_reset_multiplier = 6
queue_draining_momentum = 0.01

[lsfg]
ui_detection_rate = 1
ui_detection_threshold = 0.5
real_timestamp_tolerance = 0.05
base_framerate_threshold = 10

[fps_counter]
scale = 1.0
color = 0xD3D3D3
font = Consolas
offset_x = 0
offset_y = 0
show_captured = 1
";

static PANEL_OPEN: AtomicBool = AtomicBool::new(false);
static SCALING_BEFORE_PANEL: AtomicBool = AtomicBool::new(false);
static RESUME_SCALING_ON_CLOSE: AtomicBool = AtomicBool::new(false);
static EXCLUSIVE_BEFORE_PANEL: AtomicBool = AtomicBool::new(false);
static DLL_KNOWN_INSTALLED: AtomicBool = AtomicBool::new(false);
static USER_STOP_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn last_active_profile_cell() -> &'static Mutex<Option<String>> {
    static CELL: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(None))
}

fn remember_active_profile(title: &str) {
    if let Ok(mut guard) = last_active_profile_cell().lock() {
        *guard = Some(title.to_owned());
    }
}

fn remembered_active_profile() -> Option<String> {
    last_active_profile_cell()
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
}

fn last_debug_event_cell() -> &'static Mutex<String> {
    static CELL: OnceLock<Mutex<String>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(String::new()))
}

fn record_debug_event(msg: impl Into<String>) {
    let text = msg.into();
    crate::log::info(&format!("lossless: {text}"));
    if let Ok(mut guard) = last_debug_event_cell().lock() {
        *guard = text;
    }
}

fn read_debug_event() -> String {
    last_debug_event_cell()
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

pub(crate) fn start_debug_hud() {
    let installed = resolve_dll().is_some();
    if !installed {
        return;
    }
    let env_on = std::env::var_os("ASTER_LOSSLESS_DEBUG_HUD").is_some_and(|v| v == "1");
    let saved_on = load_stored_config_for(true).debug_hud;
    if env_on || saved_on {
        platform::set_debug_hud_visible(true);
    }
}

/// Called on Aster exit so the isolated `--lossless-host` subprocess is stopped cleanly.
pub(crate) fn shutdown() {
    USER_STOP_GEN.fetch_add(1, Ordering::AcqRel);
    SCALING_BEFORE_PANEL.store(false, Ordering::Release);
    RESUME_SCALING_ON_CLOSE.store(false, Ordering::Release);
    platform::host_stop();
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum SettingValue {
    Bool(bool),
    Number(i32),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProfileSummary {
    pub title: String,
    pub path: Option<String>,
    pub frame_generation: String,
    pub lsfg_mode: String,
    pub lsfg2_mode: String,
    pub lsfg_multiplier: i32,
    pub lsfg_target: i32,
    pub lsfg_flow_scale: i32,
    pub lsfg_performance: bool,
    pub scaling_type: String,
    pub scale_factor: String,
    pub sharpness: i32,
    pub draw_fps: bool,
    pub auto_scale: bool,
    pub auto_scale_delay: i32,
    pub sync_mode: String,
    pub capture_api: String,
}

impl Default for ProfileSummary {
    fn default() -> Self {
        Self {
            title: "Default".to_owned(),
            path: None,
            frame_generation: "LSFG3".to_owned(),
            lsfg_mode: "FIXED".to_owned(),
            lsfg2_mode: "X2".to_owned(),
            lsfg_multiplier: 2,
            lsfg_target: 120,
            lsfg_flow_scale: 75,
            lsfg_performance: false,
            scaling_type: "Off".to_owned(),
            scale_factor: "1".to_owned(),
            sharpness: 0,
            draw_fps: true,
            auto_scale: false,
            auto_scale_delay: 0,
            sync_mode: "DEFAULT".to_owned(),
            capture_api: platform::default_capture_api().to_owned(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    pub supported: bool,
    pub win11: bool,
    pub installed: bool,
    pub running: bool,
    pub scaling_active: bool,
    pub exclusive_fullscreen: bool,
    pub debug_hud: bool,
    pub capture_size: Option<String>,
    pub orig_fps: u32,
    pub post_fps: u32,
    pub last_event: String,
    pub hotkey: String,
    pub backend: String,
    pub dll_source: String,
    pub dll_version: Option<String>,
    pub dll_path: Option<String>,
    pub executable_path: Option<String>,
    pub config_path: Option<String>,
    pub active_profile: String,
    pub profiles: Vec<ProfileSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredConfig {
    profiles: Vec<ProfileSummary>,
    #[serde(default)]
    debug_hud: bool,
}

fn child_text<'a>(node: roxmltree::Node<'a, 'a>, tag: &str) -> Option<String> {
    node.children()
        .find(|child| child.is_element() && child.tag_name().name().eq_ignore_ascii_case(tag))
        .and_then(|child| child.text())
        .map(|text| text.trim().to_owned())
}

fn parse_bool(raw: Option<String>, default: bool) -> bool {
    match raw.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("true" | "1" | "yes") => true,
        Some("false" | "0" | "no") => false,
        _ => default,
    }
}

fn parse_i32(raw: Option<String>, default: i32) -> i32 {
    raw.and_then(|value| value.parse::<i32>().ok()).unwrap_or(default)
}

fn normalize_lsfg3_mode(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "ADAPTIVE" => "ADAPTIVE".to_owned(),
        "FIXED" => "FIXED".to_owned(),
        other => other.to_owned(),
    }
}

fn normalize_sync_mode(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "DEFAULT" => "DEFAULT".to_owned(),
        "OFF" | "ALLOWTEARING" => "OFF".to_owned(),
        "VSYNC" | "VSYNC1" => "VSYNC1".to_owned(),
        "HALFREFRESHRATE" | "VSYNC2" => "VSYNC2".to_owned(),
        "VSYNC3" => "VSYNC3".to_owned(),
        "VSYNC4" => "VSYNC4".to_owned(),
        other => other.to_owned(),
    }
}

fn parse_profile_xml_with(node: roxmltree::Node<'_, '_>, prefer_wgc: bool) -> ProfileSummary {
    let mut profile = ProfileSummary::default();
    profile.capture_api = if prefer_wgc { "WGC" } else { "DXGI" }.to_owned();
    if let Some(title) = child_text(node, "Title").filter(|v| !v.is_empty()) {
        profile.title = title;
    }
    profile.path = child_text(node, "Path").filter(|v| !v.is_empty());
    if let Some(v) = child_text(node, "FrameGeneration").filter(|v| !v.is_empty()) {
        profile.frame_generation = v;
    }
    if let Some(v) = child_text(node, "LSFG3Mode1")
        .or_else(|| child_text(node, "LSFGMode"))
        .filter(|v| !v.is_empty())
    {
        profile.lsfg_mode = normalize_lsfg3_mode(&v);
    }
    if let Some(v) = child_text(node, "LSFG2Mode").filter(|v| !v.is_empty()) {
        profile.lsfg2_mode = v.to_ascii_uppercase();
    }
    profile.lsfg_multiplier = parse_i32(
        child_text(node, "LSFG3Multiplier").or_else(|| child_text(node, "LSFGMultiplier")),
        profile.lsfg_multiplier,
    )
    .clamp(2, 20);
    profile.lsfg_target = parse_i32(
        child_text(node, "LSFG3Target").or_else(|| child_text(node, "LSFGTarget")),
        profile.lsfg_target,
    )
    .clamp(30, 360);
    profile.lsfg_flow_scale = parse_i32(child_text(node, "LSFGFlowScale"), profile.lsfg_flow_scale).clamp(25, 100);
    profile.lsfg_performance = if let Some(size) = child_text(node, "LSFGSize").filter(|v| !v.is_empty()) {
        size.eq_ignore_ascii_case("PERFORMANCE")
    } else {
        parse_bool(
            child_text(node, "LSFGPerformance").or_else(|| child_text(node, "Performance")),
            profile.lsfg_performance,
        )
    };
    if let Some(v) = child_text(node, "ScalingType").filter(|v| !v.is_empty()) {
        profile.scaling_type = v;
    }
    if let Some(v) = child_text(node, "ScaleFactor").filter(|v| !v.is_empty()) {
        profile.scale_factor = v;
    }
    profile.sharpness = parse_i32(child_text(node, "Sharpness"), profile.sharpness).clamp(0, 10);
    profile.draw_fps = parse_bool(child_text(node, "DrawFps"), profile.draw_fps);
    profile.auto_scale = parse_bool(child_text(node, "AutoScale"), profile.auto_scale);
    profile.auto_scale_delay = parse_i32(child_text(node, "AutoScaleDelay"), profile.auto_scale_delay).clamp(0, 30);
    if let Some(v) = child_text(node, "SyncMode").filter(|v| !v.is_empty()) {
        profile.sync_mode = normalize_sync_mode(&v);
    }
    if let Some(v) = child_text(node, "CaptureApi").filter(|v| !v.is_empty()) {
        // Legacy Lossless Scaling Settings.xml defaults to DXGI, which renders black on
        // Windows 11 24H2+ and multi-GPU / virtual-display setups; upgrade to WGC on
        // Windows 11, while preserving DXGI on Windows 10 (where WGC draws a yellow border).
        profile.capture_api = if prefer_wgc && v.eq_ignore_ascii_case("DXGI") {
            "WGC".to_owned()
        } else {
            v
        };
    }
    profile
}

fn parse_profiles_from_xml_with(source: &str, prefer_wgc: bool) -> Vec<ProfileSummary> {
    let Ok(doc) = roxmltree::Document::parse(source) else {
        return Vec::new();
    };
    let root = doc.root_element();
    root.children()
        .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("GameProfiles"))
        .into_iter()
        .flat_map(|gp| gp.children())
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("Profile"))
        .map(|node| parse_profile_xml_with(node, prefer_wgc))
        .collect()
}

fn parse_profiles_from_xml(source: &str) -> Vec<ProfileSummary> {
    parse_profiles_from_xml_with(source, platform::is_windows_11())
}

fn aster_config_path() -> PathBuf {
    crate::paths::get().data().join("lossless-scaling.json")
}

fn imported_dll_path() -> PathBuf {
    crate::paths::get().tools().join("lossless").join("Lossless.dll")
}

fn load_stored_config_for(allow_legacy_import: bool) -> StoredConfig {
    let json_path = aster_config_path();
    if let Ok(raw) = fs::read_to_string(&json_path) {
        if let Ok(mut stored) = serde_json::from_str::<StoredConfig>(&raw) {
            if !stored.profiles.is_empty() {
                return stored;
            }
            stored.profiles = vec![ProfileSummary::default()];
            return stored;
        }
    }
    // Seed initial profiles from existing Lossless Scaling Settings.xml only when installed,
    // so uninstalled machines never get a stray lossless-scaling.json written on startup.
    if allow_legacy_import {
        if let Some(xml_path) = platform::find_legacy_xml_path() {
            if let Ok(source) = fs::read_to_string(xml_path) {
                let profiles = parse_profiles_from_xml(&source);
                if !profiles.is_empty() {
                    let stored = StoredConfig { profiles, debug_hud: false };
                    let _ = save_stored_config(&stored);
                    return stored;
                }
            }
        }
    }
    StoredConfig {
        profiles: vec![ProfileSummary::default()],
        debug_hud: false,
    }
}

fn load_stored_config() -> StoredConfig {
    load_stored_config_for(true)
}

fn save_stored_config(stored: &StoredConfig) -> Result<(), String> {
    let path = aster_config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| WRITE_FAILED.to_owned())?;
    }
    let json = serde_json::to_string_pretty(stored).map_err(|_| WRITE_FAILED.to_owned())?;
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, &json).map_err(|_| WRITE_FAILED.to_owned())?;
    if fs::rename(&temp, &path).is_err() {
        fs::copy(&temp, &path).map_err(|_| WRITE_FAILED.to_owned())?;
        let _ = fs::remove_file(&temp);
    }
    Ok(())
}

fn load_profiles() -> Vec<ProfileSummary> {
    load_stored_config().profiles
}

fn save_profiles(profiles: &[ProfileSummary]) -> Result<(), String> {
    let mut stored = load_stored_config();
    stored.profiles = profiles.to_vec();
    save_stored_config(&stored)
}

fn ensure_config_ini_beside(dll_path: &Path, source_dll: Option<&Path>) {
    let Some(dir) = dll_path.parent() else { return };
    let target_ini = dir.join("config.ini");
    if let Some(src_ini) = source_dll.and_then(Path::parent).map(|p| p.join("config.ini")) {
        if src_ini.is_file() && src_ini != target_ini {
            if fs::copy(&src_ini, &target_ini).is_ok() {
                return;
            }
        }
    }
    if !target_ini.is_file() {
        let _ = fs::write(&target_ini, DEFAULT_CONFIG_INI);
    }
}

fn apply_field_to_profile(profile: &mut ProfileSummary, field: &str, value: &SettingValue) -> Result<String, &'static str> {
    match field {
        "frameGeneration" => {
            let SettingValue::Text(v) = value else { return Err(WRITE_FAILED); };
            let trimmed = v.trim();
            if !matches!(trimmed, "Off" | "LSFG1" | "LSFG2" | "LSFG3" | "LSFG31" | "LSFG4") {
                return Err(WRITE_FAILED);
            }
            profile.frame_generation = trimmed.to_owned();
            Ok(format!("FrameGeneration={trimmed}"))
        }
        "lsfgMode" => {
            let SettingValue::Text(v) = value else { return Err(WRITE_FAILED); };
            let normalized = normalize_lsfg3_mode(v);
            if !matches!(normalized.as_str(), "FIXED" | "ADAPTIVE") {
                return Err(WRITE_FAILED);
            }
            profile.lsfg_mode = normalized.clone();
            Ok(format!("Mode={normalized}"))
        }
        "lsfg2Mode" => {
            let SettingValue::Text(v) = value else { return Err(WRITE_FAILED); };
            let upper = v.trim().to_ascii_uppercase();
            if !matches!(upper.as_str(), "X2" | "X3" | "X4") {
                return Err(WRITE_FAILED);
            }
            profile.lsfg2_mode = upper.clone();
            Ok(format!("LSFG2={upper}"))
        }
        "lsfgMultiplier" => {
            let SettingValue::Number(v) = value else { return Err(WRITE_FAILED); };
            if !(2..=20).contains(v) { return Err(WRITE_FAILED); }
            profile.lsfg_multiplier = *v;
            Ok(format!("Multiplier={v}x"))
        }
        "lsfgTarget" => {
            let SettingValue::Number(v) = value else { return Err(WRITE_FAILED); };
            if !(30..=360).contains(v) { return Err(WRITE_FAILED); }
            profile.lsfg_target = *v;
            Ok(format!("Target={v} FPS"))
        }
        "lsfgFlowScale" => {
            let SettingValue::Number(v) = value else { return Err(WRITE_FAILED); };
            if !(25..=100).contains(v) { return Err(WRITE_FAILED); }
            profile.lsfg_flow_scale = *v;
            Ok(format!("FlowScale={v}%"))
        }
        "lsfgPerformance" => {
            let SettingValue::Bool(v) = value else { return Err(WRITE_FAILED); };
            profile.lsfg_performance = *v;
            Ok(format!("Performance={v}"))
        }
        "scalingType" => {
            let SettingValue::Text(v) = value else { return Err(WRITE_FAILED); };
            let trimmed = v.trim();
            if trimmed.is_empty() || trimmed.len() > 32 || !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(WRITE_FAILED);
            }
            profile.scaling_type = trimmed.to_owned();
            Ok(format!("Upscaling={trimmed}"))
        }
        "sharpness" => {
            let SettingValue::Number(v) = value else { return Err(WRITE_FAILED); };
            if !(0..=10).contains(v) { return Err(WRITE_FAILED); }
            profile.sharpness = *v;
            Ok(format!("Sharpness={v}"))
        }
        "drawFps" => {
            let SettingValue::Bool(v) = value else { return Err(WRITE_FAILED); };
            profile.draw_fps = *v;
            Ok(format!("DrawFps={v}"))
        }
        "autoScale" => {
            let SettingValue::Bool(v) = value else { return Err(WRITE_FAILED); };
            profile.auto_scale = *v;
            Ok(format!("AutoScale={v}"))
        }
        "autoScaleDelay" => {
            let SettingValue::Number(v) = value else { return Err(WRITE_FAILED); };
            if !(0..=30).contains(v) { return Err(WRITE_FAILED); }
            profile.auto_scale_delay = *v;
            Ok(format!("AutoScaleDelay={v}"))
        }
        "syncMode" => {
            let SettingValue::Text(v) = value else { return Err(WRITE_FAILED); };
            let normalized = normalize_sync_mode(v);
            if !matches!(normalized.as_str(), "DEFAULT" | "OFF" | "VSYNC1" | "VSYNC2" | "VSYNC3" | "VSYNC4") {
                return Err(WRITE_FAILED);
            }
            profile.sync_mode = normalized.clone();
            Ok(format!("SyncMode={normalized}"))
        }
        "captureApi" => {
            let SettingValue::Text(v) = value else { return Err(WRITE_FAILED); };
            let trimmed = v.trim();
            if !matches!(trimmed, "DXGI" | "WGC" | "GDI") { return Err(WRITE_FAILED); }
            profile.capture_api = trimmed.to_owned();
            Ok(format!("CaptureApi={trimmed}"))
        }
        _ => Err(WRITE_FAILED),
    }
}

fn choose_active_profile(
    profiles: &[ProfileSummary],
    game_title: Option<&str>,
    game_dir: Option<&str>,
) -> String {
    if let Some(dir) = game_dir.map(str::trim).filter(|v| !v.is_empty()) {
        let norm_dir = dir.replace('/', "\\").to_ascii_lowercase();
        if let Some(found) = profiles.iter().find(|p| {
            p.path.as_deref().map(|path| {
                let norm_path = path.replace('/', "\\").to_ascii_lowercase();
                norm_path.starts_with(&norm_dir) || norm_dir.starts_with(&norm_path)
            }).unwrap_or(false)
        }) {
            return found.title.clone();
        }
    }
    if let Some(title) = game_title.map(str::trim).filter(|v| !v.is_empty()) {
        if let Some(found) = profiles.iter().find(|p| p.title.eq_ignore_ascii_case(title)) {
            return found.title.clone();
        }
    }
    profiles
        .iter()
        .find(|p| p.title.eq_ignore_ascii_case("Default") || p.title.eq_ignore_ascii_case("Predefinito"))
        .or_else(|| profiles.first())
        .map(|p| p.title.clone())
        .unwrap_or_else(|| "Default".to_owned())
}

/// Pure-Rust PE64 export checker: validates that a file is a 64-bit Windows DLL
/// exporting `Init`, `UnInit`, `ApplySettings`, and `Activate` without executing it.
fn validate_lossless_dll(path: &Path) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|_| INVALID_DLL.to_owned())?;
    if !meta.is_file() || meta.len() < 65_536 || meta.len() > 64 * 1024 * 1024 {
        return Err(INVALID_DLL.to_owned());
    }
    let bytes = fs::read(path).map_err(|_| INVALID_DLL.to_owned())?;
    if bytes.len() < 0x100 || &bytes[0..2] != b"MZ" {
        return Err(INVALID_DLL.to_owned());
    }
    let pe_off = u32::from_le_bytes(bytes[0x3C..0x40].try_into().unwrap()) as usize;
    if pe_off + 24 > bytes.len() || &bytes[pe_off..pe_off + 4] != b"PE\0\0" {
        return Err(INVALID_DLL.to_owned());
    }
    let machine = u16::from_le_bytes(bytes[pe_off + 4..pe_off + 6].try_into().unwrap());
    if machine != 0x8664 {
        return Err(INVALID_DLL.to_owned());
    }
    let num_sections = u16::from_le_bytes(bytes[pe_off + 6..pe_off + 8].try_into().unwrap()) as usize;
    let opt_size = u16::from_le_bytes(bytes[pe_off + 20..pe_off + 22].try_into().unwrap()) as usize;
    let opt_off = pe_off + 24;
    if opt_off + opt_size > bytes.len() || opt_size < 120 {
        return Err(INVALID_DLL.to_owned());
    }
    let magic = u16::from_le_bytes(bytes[opt_off..opt_off + 2].try_into().unwrap());
    if magic != 0x20B {
        return Err(INVALID_DLL.to_owned());
    }
    let export_rva = u32::from_le_bytes(bytes[opt_off + 112..opt_off + 116].try_into().unwrap()) as usize;
    if export_rva == 0 {
        return Err(INVALID_DLL.to_owned());
    }

    let sec_table = opt_off + opt_size;
    let mut sections = Vec::with_capacity(num_sections);
    for i in 0..num_sections {
        let o = sec_table + i * 40;
        if o + 40 > bytes.len() {
            return Err(INVALID_DLL.to_owned());
        }
        let vsize = u32::from_le_bytes(bytes[o + 8..o + 12].try_into().unwrap()) as usize;
        let vrva = u32::from_le_bytes(bytes[o + 12..o + 16].try_into().unwrap()) as usize;
        let rsize = u32::from_le_bytes(bytes[o + 16..o + 20].try_into().unwrap()) as usize;
        let rptr = u32::from_le_bytes(bytes[o + 20..o + 24].try_into().unwrap()) as usize;
        sections.push((vrva, vsize.max(rsize), rptr));
    }

    let rva_to_off = |rva: usize| -> Option<usize> {
        for &(vrva, sz, rptr) in &sections {
            if rva >= vrva && rva < vrva + sz {
                let off = rptr + (rva - vrva);
                if off < bytes.len() {
                    return Some(off);
                }
            }
        }
        None
    };

    let exp_off = rva_to_off(export_rva).ok_or_else(|| INVALID_DLL.to_owned())?;
    if exp_off + 40 > bytes.len() {
        return Err(INVALID_DLL.to_owned());
    }
    let num_names = u32::from_le_bytes(bytes[exp_off + 24..exp_off + 28].try_into().unwrap()) as usize;
    let names_rva = u32::from_le_bytes(bytes[exp_off + 32..exp_off + 36].try_into().unwrap()) as usize;
    let names_off = rva_to_off(names_rva).ok_or_else(|| INVALID_DLL.to_owned())?;

    let mut found_init = false;
    let mut found_uninit = false;
    let mut found_apply = false;
    let mut found_activate = false;

    for i in 0..num_names.min(65_536) {
        let ptr_off = names_off + i * 4;
        if ptr_off + 4 > bytes.len() {
            break;
        }
        let name_rva = u32::from_le_bytes(bytes[ptr_off..ptr_off + 4].try_into().unwrap()) as usize;
        let Some(name_off) = rva_to_off(name_rva) else { continue };
        let end = bytes[name_off..].iter().position(|&b| b == 0).unwrap_or(0);
        let Ok(name) = std::str::from_utf8(&bytes[name_off..name_off + end]) else { continue };
        match name {
            "Init" => found_init = true,
            "UnInit" => found_uninit = true,
            "ApplySettings" => found_apply = true,
            "Activate" => found_activate = true,
            _ => {}
        }
        if found_init && found_uninit && found_apply && found_activate {
            return Ok(());
        }
    }

    Err(INVALID_DLL.to_owned())
}

#[derive(Clone, Debug)]
struct ResolvedDll {
    path: PathBuf,
    source: &'static str, // "imported" | "steam" | "local"
    version: Option<String>,
}

fn resolve_dll() -> Option<ResolvedDll> {
    let imported = imported_dll_path();
    let resolved = if imported.is_file() {
        Some(ResolvedDll {
            version: platform::read_file_version(&imported),
            path: imported,
            source: "imported",
        })
    } else {
        platform::find_installed_dll()
    };
    DLL_KNOWN_INSTALLED.store(resolved.is_some(), Ordering::Release);
    resolved
}

/// Snapshots scaling & fullscreen state right BEFORE Aster's Control Center takes focus
/// from the running game (Lossless.dll pauses/stops scaling on focus loss).
pub(crate) fn on_panel_opening() {
    if !platform::is_host_running() && !DLL_KNOWN_INSTALLED.load(Ordering::Acquire) {
        return;
    }
    let runtime = platform::inspect_runtime();
    let fse = platform::is_exclusive_fullscreen();
    PANEL_OPEN.store(true, Ordering::Release);
    SCALING_BEFORE_PANEL.store(runtime.scaling_active, Ordering::Release);
    RESUME_SCALING_ON_CLOSE.store(runtime.scaling_active, Ordering::Release);
    EXCLUSIVE_BEFORE_PANEL.store(fse, Ordering::Release);
    if runtime.scaling_active || fse {
        record_debug_event(format!(
            "panel opened (scaling={}, fse={})",
            runtime.scaling_active, fse
        ));
    }
}

/// Called when the Control Center closes. If scaling was active before opening and
/// the user returned to the game without disabling it, re-activates scaling directly via `Lossless.dll`.
pub(crate) fn on_panel_closed(restored_game: bool) {
    PANEL_OPEN.store(false, Ordering::Release);
    let should_resume = RESUME_SCALING_ON_CLOSE.swap(false, Ordering::AcqRel);
    SCALING_BEFORE_PANEL.store(false, Ordering::Release);
    EXCLUSIVE_BEFORE_PANEL.store(false, Ordering::Release);
    if !restored_game || !should_resume {
        return;
    }
    let stop_gen = USER_STOP_GEN.load(Ordering::Acquire);
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(450));
        if PANEL_OPEN.load(Ordering::Acquire) || USER_STOP_GEN.load(Ordering::Acquire) != stop_gen {
            return;
        }
        let runtime = platform::inspect_runtime();
        if runtime.scaling_active {
            return;
        }
        let Some(hwnd) = platform::foreground_game_hwnd() else {
            return;
        };
        let Some(dll) = resolve_dll() else {
            return;
        };
        let profiles = load_profiles();
        let wanted = remembered_active_profile()
            .unwrap_or_else(|| choose_active_profile(&profiles, None, None));
        let profile = profiles
            .iter()
            .find(|p| p.title.eq_ignore_ascii_case(&wanted))
            .or_else(|| profiles.first())
            .cloned()
            .unwrap_or_default();
        if platform::host_activate(&dll.path, &profile, hwnd).is_ok() {
            record_debug_event("Scaling restored on game");
        }
    });
}

/// Called when the last running game exits so `Lossless.dll` never stays active over the desktop.
pub(crate) fn on_game_exited() {
    USER_STOP_GEN.fetch_add(1, Ordering::AcqRel);
    SCALING_BEFORE_PANEL.store(false, Ordering::Release);
    RESUME_SCALING_ON_CLOSE.store(false, Ordering::Release);
    if platform::inspect_runtime().running {
        platform::host_stop();
        record_debug_event("Game exited: scaling stopped");
    }
}

fn read_status_sync(
    active_game_title: Option<&str>,
    active_game_dir: Option<&str>,
) -> Status {
    let supported = cfg!(windows);
    let win11 = platform::is_windows_11();
    let dll = resolve_dll();
    let stored = load_stored_config_for(dll.is_some());
    let profiles = stored.profiles;
    let debug_hud = dll.is_some() && (platform::is_debug_hud_visible() || stored.debug_hud);
    let active_profile = choose_active_profile(&profiles, active_game_title, active_game_dir);
    let Some(dll) = dll else {
        return Status {
            supported,
            win11,
            installed: false,
            debug_hud: false,
            active_profile,
            profiles,
            last_event: read_debug_event(),
            backend: "none".to_owned(),
            dll_source: "none".to_owned(),
            ..Status::default()
        };
    };

    let runtime = platform::inspect_runtime();
    let panel_open = PANEL_OPEN.load(Ordering::Acquire);
    let effective_scaling = runtime.scaling_active || (panel_open && SCALING_BEFORE_PANEL.load(Ordering::Acquire));
    let exclusive_fullscreen = if panel_open {
        EXCLUSIVE_BEFORE_PANEL.load(Ordering::Acquire)
    } else {
        platform::is_exclusive_fullscreen()
    };

    Status {
        supported,
        win11,
        installed: true,
        running: runtime.running,
        scaling_active: effective_scaling,
        exclusive_fullscreen,
        debug_hud,
        capture_size: runtime.capture_size,
        orig_fps: runtime.orig_fps,
        post_fps: runtime.post_fps,
        last_event: read_debug_event(),
        hotkey: dll
            .version
            .as_deref()
            .map(|v| format!("DLL {v}"))
            .unwrap_or_else(|| "Lossless.dll".to_owned()),
        backend: "native-dll".to_owned(),
        dll_source: dll.source.to_owned(),
        dll_version: dll.version,
        dll_path: Some(dll.path.to_string_lossy().into_owned()),
        executable_path: None,
        config_path: Some(aster_config_path().to_string_lossy().into_owned()),
        active_profile,
        profiles,
    }
}

#[tauri::command]
pub(crate) async fn lossless_scaling_status(
    active_game_title: Option<String>,
    active_game_dir: Option<String>,
) -> Status {
    tauri::async_runtime::spawn_blocking(move || {
        read_status_sync(active_game_title.as_deref(), active_game_dir.as_deref())
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
pub(crate) async fn lossless_scaling_install_dll(source_path: String) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let src = PathBuf::from(source_path.trim());
        validate_lossless_dll(&src)?;
        platform::host_stop();
        let dest = imported_dll_path();
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|_| WRITE_FAILED.to_owned())?;
        }
        let temp = dest.with_extension("dll.tmp");
        fs::copy(&src, &temp).map_err(|_| WRITE_FAILED.to_owned())?;
        if fs::rename(&temp, &dest).is_err() {
            fs::copy(&temp, &dest).map_err(|_| WRITE_FAILED.to_owned())?;
            let _ = fs::remove_file(&temp);
        }
        ensure_config_ini_beside(&dest, Some(&src));
        let ver = platform::read_file_version(&dest).unwrap_or_else(|| "ok".to_owned());
        record_debug_event(format!("Lossless.dll installed ({ver})"));
        Ok(read_status_sync(None, None))
    })
    .await
    .map_err(|_| WRITE_FAILED.to_owned())?
}

#[tauri::command]
pub(crate) async fn lossless_scaling_set_debug_hud(enabled: bool) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut stored = load_stored_config();
        stored.debug_hud = enabled;
        save_stored_config(&stored)?;
        platform::set_debug_hud_visible(enabled);
        record_debug_event(if enabled { "Debug HUD enabled" } else { "Debug HUD disabled" });
        Ok(read_status_sync(None, None))
    })
    .await
    .map_err(|_| WRITE_FAILED.to_owned())?
}

#[tauri::command]
pub(crate) async fn lossless_scaling_remove_dll() -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(|| {
        platform::host_stop();
        let dest = imported_dll_path();
        if dest.is_file() {
            fs::remove_file(&dest).map_err(|_| WRITE_FAILED.to_owned())?;
        }
        if resolve_dll().is_none() {
            platform::set_debug_hud_visible(false);
            if aster_config_path().is_file() {
                let mut stored = load_stored_config_for(false);
                if stored.debug_hud {
                    stored.debug_hud = false;
                    let _ = save_stored_config(&stored);
                }
            }
        }
        record_debug_event("Imported Lossless.dll removed");
        Ok(read_status_sync(None, None))
    })
    .await
    .map_err(|_| WRITE_FAILED.to_owned())?
}

#[tauri::command]
pub(crate) async fn lossless_scaling_set(
    profile: String,
    field: String,
    value: SettingValue,
) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if resolve_dll().is_none() {
            return Err(UNAVAILABLE.to_owned());
        }
        let mut profiles = load_profiles();
        let target_name = if profile.trim().is_empty() {
            profiles.first().map(|p| p.title.clone()).unwrap_or_else(|| "Default".to_owned())
        } else {
            profile.trim().to_owned()
        };
        let idx = profiles
            .iter()
            .position(|p| p.title.eq_ignore_ascii_case(&target_name))
            .unwrap_or(0);
        let target = profiles.get_mut(idx).ok_or_else(|| WRITE_FAILED.to_owned())?;
        let note = apply_field_to_profile(target, &field, &value).map_err(str::to_owned)?;
        let updated_profile = target.clone();
        save_profiles(&profiles)?;
        let should_apply_live = remembered_active_profile()
            .as_deref()
            .is_none_or(|active| active.eq_ignore_ascii_case(&updated_profile.title));
        if should_apply_live {
            platform::host_apply_if_running(&updated_profile);
        }
        record_debug_event(format!("Saved: {note}"));
        Ok(read_status_sync(Some(&updated_profile.title), None))
    })
    .await
    .map_err(|_| WRITE_FAILED.to_owned())?
}

#[tauri::command]
pub(crate) async fn lossless_scaling_toggle(
    delay_ms: Option<u64>,
    desired: Option<bool>,
    profile_name: Option<String>,
    active_game_title: Option<String>,
    active_game_dir: Option<String>,
) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dll = resolve_dll().ok_or_else(|| UNAVAILABLE.to_owned())?;

        let was_scaling_before_panel = SCALING_BEFORE_PANEL.swap(false, Ordering::AcqRel);
        RESUME_SCALING_ON_CLOSE.store(false, Ordering::Release);

        let live_before = platform::inspect_runtime().scaling_active;
        let should_stop = match desired {
            Some(false) => true,
            Some(true) => false,
            None => live_before || was_scaling_before_panel,
        };
        if should_stop {
            USER_STOP_GEN.fetch_add(1, Ordering::AcqRel);
            platform::host_stop();
            record_debug_event("Scaling disabled");
            return Ok(read_status_sync(
                active_game_title.as_deref(),
                active_game_dir.as_deref(),
            ));
        }

        let wait_ms = delay_ms.unwrap_or(300).min(2000);
        if wait_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(wait_ms));
        }

        let Some(hwnd) = platform::foreground_game_hwnd() else {
            let fg_name = platform::foreground_exe_name();
            record_debug_event(format!("blocked: fg={fg_name} (switch to game)"));
            return Err(NO_GAME_FOREGROUND.to_owned());
        };

        let fg_name = platform::foreground_exe_name();
        let exclusive_fs = platform::is_exclusive_fullscreen();
        let profiles = load_profiles();
        let chosen_name = profile_name
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .and_then(|wanted| {
                profiles
                    .iter()
                    .find(|p| p.title.eq_ignore_ascii_case(wanted))
                    .map(|p| p.title.clone())
            })
            .unwrap_or_else(|| {
                choose_active_profile(
                    &profiles,
                    active_game_title.as_deref(),
                    active_game_dir.as_deref(),
                )
            });
        let profile = profiles
            .iter()
            .find(|p| p.title.eq_ignore_ascii_case(&chosen_name))
            .or_else(|| profiles.first())
            .cloned()
            .unwrap_or_default();
        remember_active_profile(&profile.title);

        record_debug_event(format!(
            "activating Lossless.dll ({}) on {fg_name} [{}]...",
            dll.version.as_deref().unwrap_or("unknown"),
            if exclusive_fs {
                format!("{}, FSE!", profile.title)
            } else {
                profile.title.clone()
            }
        ));

        match platform::host_activate(&dll.path, &profile, hwnd) {
            Ok(outcome) => {
                if outcome.error_code == 3 {
                    record_debug_event(format!(
                        "capture failed on {fg_name}: switch to Borderless"
                    ));
                    return Err(CAPTURE_FAILED_MSG.to_owned());
                }
                if outcome.active {
                    record_debug_event(format!("Active on {fg_name} (Lossless.dll)"));
                } else {
                    record_debug_event(format!(
                        "not activated on {fg_name} (use Borderless Windowed)"
                    ));
                }
            }
            Err(err) => {
                record_debug_event(format!("error: {err}"));
                return Err(err);
            }
        }
        Ok(read_status_sync(
            active_game_title.as_deref(),
            active_game_dir.as_deref(),
        ))
    })
    .await
    .map_err(|_| TOGGLE_FAILED.to_owned())?
}

#[cfg(windows)]
pub fn run_lossless_host() {
    platform::run_host_entrypoint();
}

#[derive(Default)]
struct RuntimeState {
    running: bool,
    scaling_active: bool,
    capture_size: Option<String>,
    orig_fps: u32,
    post_fps: u32,
}

#[derive(Default)]
struct ActivateOutcome {
    active: bool,
    error_code: i32,
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub(super) fn is_windows_11() -> bool { false }
    pub(super) fn default_capture_api() -> &'static str { "DXGI" }
    pub(super) fn is_host_running() -> bool { false }

    pub(super) fn find_installed_dll() -> Option<ResolvedDll> {
        std::env::var_os("ASTER_LOSSLESS_SCALING_DLL")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .map(|path| ResolvedDll { path, source: "local", version: None })
    }

    pub(super) fn find_legacy_xml_path() -> Option<PathBuf> {
        std::env::var_os("ASTER_LOSSLESS_SCALING_CONFIG").map(PathBuf::from)
    }

    pub(super) fn read_file_version(_: &Path) -> Option<String> { None }
    pub(super) fn inspect_runtime() -> RuntimeState { RuntimeState::default() }
    pub(super) fn is_exclusive_fullscreen() -> bool { false }
    pub(super) fn foreground_game_hwnd() -> Option<isize> { None }
    pub(super) fn foreground_exe_name() -> String { "n/a".to_owned() }
    pub(super) fn host_apply_if_running(_: &ProfileSummary) {}
    pub(super) fn host_activate(_: &Path, _: &ProfileSummary, _: isize) -> Result<ActivateOutcome, String> { Err(TOGGLE_FAILED.to_owned()) }
    pub(super) fn host_stop() {}
    pub(super) fn set_debug_hud_visible(_: bool) {}
    pub(super) fn is_debug_hud_visible() -> bool { false }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::mem::{size_of, size_of_val, zeroed};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle as StdOwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicI32, AtomicIsize, AtomicU32, AtomicU64};
    use std::sync::Arc;
    use std::time::{Duration, Instant, SystemTime};
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleW, GetProcAddress, LoadLibraryW, SetDllDirectoryW,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, CREATE_NO_WINDOW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    pub(super) fn is_windows_11() -> bool {
        static IS_WIN11: OnceLock<bool> = OnceLock::new();
        *IS_WIN11.get_or_init(|| {
            #[repr(C)]
            struct OsVersionInfoW {
                dw_os_version_info_size: u32,
                dw_major_version: u32,
                dw_minor_version: u32,
                dw_build_number: u32,
                dw_platform_id: u32,
                sz_csd_version: [u16; 128],
            }
            type RtlGetVersionFn = unsafe extern "system" fn(*mut OsVersionInfoW) -> i32;
            unsafe {
                let ntdll = GetModuleHandleW(windows_sys::w!("ntdll.dll"));
                if ntdll.is_null() {
                    return false;
                }
                let Some(proc) = GetProcAddress(ntdll, b"RtlGetVersion\0".as_ptr()) else {
                    return false;
                };
                let rtl_get_version: RtlGetVersionFn = std::mem::transmute(proc);
                let mut info: OsVersionInfoW = zeroed();
                info.dw_os_version_info_size = size_of::<OsVersionInfoW>() as u32;
                if rtl_get_version(&mut info) != 0 {
                    return false;
                }
                info.dw_major_version > 10
                    || (info.dw_major_version == 10 && info.dw_build_number >= 22000)
            }
        })
    }

    pub(super) fn default_capture_api() -> &'static str {
        if is_windows_11() { "WGC" } else { "DXGI" }
    }

    pub(super) fn is_host_running() -> bool {
        HOST_RUNNING.load(Ordering::Acquire)
    }

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn create_kill_on_close_job(child: &Child) -> Option<StdOwnedHandle> {
        unsafe {
            let raw = CreateJobObjectW(null(), null());
            if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                return None;
            }
            let job = StdOwnedHandle::from_raw_handle(raw);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&limits) as u32,
            ) == 0
            {
                return None;
            }
            if AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) == 0 {
                return None;
            }
            Some(job)
        }
    }

    #[derive(Serialize, Deserialize)]
    #[serde(tag = "cmd", rename_all = "camelCase")]
    enum HostCommand {
        Apply {
            profile: ProfileSummary,
            #[serde(default)]
            hdr_support: bool,
        },
        Activate { hwnd: isize },
        Stop,
    }

    #[derive(Serialize, Deserialize)]
    #[serde(tag = "event", rename_all = "camelCase")]
    enum HostEvent {
        Ready {
            ok: bool,
            #[serde(default)]
            win11: bool,
            #[serde(default)]
            error: Option<String>,
        },
        Status {
            status: i32,
            hwnd: isize,
            #[serde(default)]
            in_w: i32,
            #[serde(default)]
            in_h: i32,
            #[serde(default)]
            out_w: i32,
            #[serde(default)]
            out_h: i32,
            #[serde(default)]
            scale_factor: f32,
            error_code: i32,
        },
        Activated { ok: bool },
    }

    struct HostHandle {
        child: Child,
        stdin: ChildStdin,
        dll_path: PathBuf,
        _job: Option<StdOwnedHandle>,
    }

    static HOST: OnceLock<Mutex<Option<HostHandle>>> = OnceLock::new();
    static HOST_GEN: AtomicU64 = AtomicU64::new(0);
    static HOST_STATUS: AtomicI32 = AtomicI32::new(0); // 0=Disabled, 1=TempDisabled, 2=Enabled, 3=Countdown
    static HOST_ERROR: AtomicI32 = AtomicI32::new(0);
    static HOST_IN_W: AtomicI32 = AtomicI32::new(0);
    static HOST_IN_H: AtomicI32 = AtomicI32::new(0);
    static HOST_OUT_W: AtomicI32 = AtomicI32::new(0);
    static HOST_OUT_H: AtomicI32 = AtomicI32::new(0);
    static HOST_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
    static HOST_PID: AtomicU32 = AtomicU32::new(0);
    static ORIG_FPS: AtomicU32 = AtomicU32::new(0);
    static POST_FPS: AtomicU32 = AtomicU32::new(0);
    static HOST_READY: AtomicBool = AtomicBool::new(false);
    static HOST_RUNNING: AtomicBool = AtomicBool::new(false);

    fn host_slot() -> &'static Mutex<Option<HostHandle>> {
        HOST.get_or_init(|| Mutex::new(None))
    }

    pub(super) fn find_installed_dll() -> Option<ResolvedDll> {
        if let Some(dir) = crate::library::steam::app_install_dir(STEAM_APP_ID) {
            let candidate = dir.join("Lossless.dll");
            if candidate.is_file() {
                return Some(ResolvedDll {
                    version: read_file_version(&candidate),
                    path: candidate,
                    source: "steam",
                });
            }
        }
        for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(base) = std::env::var_os(env_key) {
                let base = PathBuf::from(base);
                for rel in [
                    "Steam\\steamapps\\common\\Lossless Scaling\\Lossless.dll",
                    "Lossless Scaling\\Lossless.dll",
                ] {
                    let candidate = base.join(rel);
                    if candidate.is_file() {
                        return Some(ResolvedDll {
                            version: read_file_version(&candidate),
                            path: candidate,
                            source: "steam",
                        });
                    }
                }
            }
        }
        None
    }

    pub(super) fn find_legacy_xml_path() -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|dir| dir.join("Lossless Scaling").join("Settings.xml"))
    }

    /// Reads the UTF-16LE `FileVersion` string embedded in a PE resource section without Win32 version.dll.
    /// Cached by `(path, modified, len)` so periodic polls and HUD repaints never re-read the whole DLL.
    pub(super) fn read_file_version(path: &Path) -> Option<String> {
        type VersionCache = HashMap<PathBuf, (Option<SystemTime>, u64, Option<String>)>;
        static CACHE: OnceLock<Mutex<VersionCache>> = OnceLock::new();
        let meta = fs::metadata(path).ok()?;
        let mtime = meta.modified().ok();
        let len = meta.len();
        let key = path.to_path_buf();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock() {
            if let Some((cached_mtime, cached_len, cached_ver)) = guard.get(&key) {
                if *cached_mtime == mtime && *cached_len == len {
                    return cached_ver.clone();
                }
            }
        }
        let parsed = (|| -> Option<String> {
            let bytes = fs::read(path).ok()?;
            let needle: Vec<u8> = "FileVersion\0"
                .encode_utf16()
                .flat_map(|u| u.to_le_bytes())
                .collect();
            let pos = bytes.windows(needle.len()).position(|w| w == needle.as_slice())?;
            let mut cursor = pos + needle.len();
            // Skip optional 2-byte alignment padding
            while cursor + 2 <= bytes.len() && bytes[cursor] == 0 && bytes[cursor + 1] == 0 {
                cursor += 2;
            }
            let mut units = Vec::new();
            while cursor + 2 <= bytes.len() && units.len() < 32 {
                let u = u16::from_le_bytes([bytes[cursor], bytes[cursor + 1]]);
                if u == 0 {
                    break;
                }
                units.push(u);
                cursor += 2;
            }
            let ver = String::from_utf16_lossy(&units).trim().to_owned();
            (!ver.is_empty()).then_some(ver)
        })();
        if let Ok(mut guard) = cache.lock() {
            guard.insert(key, (mtime, len, parsed.clone()));
        }
        parsed
    }

    pub(super) fn inspect_runtime() -> RuntimeState {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
        let running = HOST_RUNNING.load(Ordering::Acquire);
        let status = HOST_STATUS.load(Ordering::Acquire);
        if running && status == 2 {
            let target = HOST_TARGET_HWND.load(Ordering::Acquire);
            if target != 0 && unsafe { IsWindow(target as HWND) } == 0 {
                host_stop();
                record_debug_event("Game window closed: scaling stopped");
                return RuntimeState::default();
            }
        }
        let in_w = HOST_IN_W.load(Ordering::Acquire);
        let in_h = HOST_IN_H.load(Ordering::Acquire);
        let out_w = HOST_OUT_W.load(Ordering::Acquire);
        let out_h = HOST_OUT_H.load(Ordering::Acquire);
        let capture_size = if running && status == 2 && in_w > 0 && in_h > 0 {
            if out_w > 0 && out_h > 0 && (out_w != in_w || out_h != in_h) {
                Some(format!("{in_w}×{in_h} → {out_w}×{out_h}"))
            } else {
                Some(format!("{in_w}×{in_h}"))
            }
        } else {
            None
        };
        RuntimeState {
            running,
            scaling_active: running && status == 2,
            capture_size,
            orig_fps: ORIG_FPS.load(Ordering::Acquire),
            post_fps: if running && status == 2 { POST_FPS.load(Ordering::Acquire) } else { 0 },
        }
    }

    pub(super) fn is_exclusive_fullscreen() -> bool {
        use windows_sys::Win32::UI::Shell::{
            SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN,
        };
        let mut state = 0i32;
        unsafe { SHQueryUserNotificationState(&mut state) == 0 && state == QUNS_RUNNING_D3D_FULL_SCREEN }
    }

    pub(super) fn foreground_game_hwnd() -> Option<isize> {
        let fg: HWND = unsafe { GetForegroundWindow() };
        if fg.is_null() {
            return None;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(fg, &mut pid) };
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        // Also never target our own --lossless-host child process.
        if let Ok(guard) = host_slot().lock() {
            if let Some(h) = guard.as_ref() {
                if h.child.id() == pid {
                    return None;
                }
            }
        }
        let name = exe_name_for_pid(pid).to_ascii_lowercase();
        if matches!(name.as_str(), "aster.exe" | "losslessscaling.exe" | "explorer.exe") {
            return None;
        }
        Some(fg as isize)
    }

    fn exe_name_for_pid(pid: u32) -> String {
        if pid == 0 {
            return "unknown".to_owned();
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return format!("pid:{pid}");
        }
        let _guard = OwnedHandle(handle);
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        if unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) } != 0 && len > 0 {
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            return full.rsplit(['\\', '/']).next().unwrap_or(&full).to_owned();
        }
        format!("pid:{pid}")
    }

    pub(super) fn foreground_exe_name() -> String {
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_null() {
            return "none".to_owned();
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(fg, &mut pid) };
        exe_name_for_pid(pid)
    }

    fn send_command_locked(handle: &mut HostHandle, cmd: &HostCommand) -> Result<(), String> {
        let line = serde_json::to_string(cmd).map_err(|_| TOGGLE_FAILED.to_owned())?;
        handle.stdin.write_all(line.as_bytes()).map_err(|_| TOGGLE_FAILED.to_owned())?;
        handle.stdin.write_all(b"\n").map_err(|_| TOGGLE_FAILED.to_owned())?;
        handle.stdin.flush().map_err(|_| TOGGLE_FAILED.to_owned())?;
        Ok(())
    }

    fn host_ensure_started(
        dll_path: &Path,
        profile: &ProfileSummary,
        target_hwnd: Option<isize>,
    ) -> Result<(), String> {
        let mut guard = host_slot().lock().map_err(|_| LAUNCH_FAILED.to_owned())?;
        let need_spawn = match guard.as_mut() {
            Some(existing) => {
                existing.dll_path != dll_path || existing.child.try_wait().ok().flatten().is_some()
            }
            None => true,
        };
        let hdr_support = crate::display_modes::hdr_enabled_for_hwnd(target_hwnd);
        if !need_spawn {
            if let Some(existing) = guard.as_mut() {
                let _ = send_command_locked(
                    existing,
                    &HostCommand::Apply {
                        profile: profile.clone(),
                        hdr_support,
                    },
                );
            }
            return Ok(());
        }
        let gen = HOST_GEN.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(mut old) = guard.take() {
            let _ = send_command_locked(&mut old, &HostCommand::Stop);
            let _ = old.child.kill();
            let _ = old.child.wait();
        }

        if dll_path == imported_dll_path() {
            ensure_config_ini_beside(dll_path, None);
        }

        HOST_READY.store(false, Ordering::Release);
        HOST_STATUS.store(0, Ordering::Release);
        HOST_ERROR.store(0, Ordering::Release);
        HOST_IN_W.store(0, Ordering::Release);
        HOST_IN_H.store(0, Ordering::Release);
        HOST_OUT_W.store(0, Ordering::Release);
        HOST_OUT_H.store(0, Ordering::Release);
        HOST_RUNNING.store(false, Ordering::Release);

        let exe = std::env::current_exe().map_err(|_| LAUNCH_FAILED.to_owned())?;
        let mut cmd = Command::new(exe);
        cmd.arg("--lossless-host")
            .arg(dll_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        if let Some(parent) = dll_path.parent() {
            cmd.current_dir(parent);
        }
        let mut child = cmd.spawn().map_err(|_| LAUNCH_FAILED.to_owned())?;
        let job = create_kill_on_close_job(&child);
        HOST_PID.store(child.id(), Ordering::Release);

        let stdin = child.stdin.take().ok_or_else(|| LAUNCH_FAILED.to_owned())?;
        let stdout = child.stdout.take().ok_or_else(|| LAUNCH_FAILED.to_owned())?;

        HOST_RUNNING.store(true, Ordering::Release);
        std::thread::Builder::new()
            .name("lossless-host-reader".to_owned())
            .spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines().map_while(Result::ok) {
                    if HOST_GEN.load(Ordering::Acquire) != gen {
                        return;
                    }
                    if let Ok(ev) = serde_json::from_str::<HostEvent>(&line) {
                        match ev {
                            HostEvent::Ready { ok, win11, error } => {
                                HOST_READY.store(ok, Ordering::Release);
                                if let Some(err) = error {
                                    record_debug_event(format!("host init failed: {err}"));
                                } else {
                                    crate::log::info(&format!("lossless: host ready ok={ok} win11={win11}"));
                                }
                            }
                            HostEvent::Status {
                                status,
                                hwnd,
                                in_w,
                                in_h,
                                out_w,
                                out_h,
                                scale_factor,
                                error_code,
                            } => {
                                HOST_STATUS.store(status, Ordering::Release);
                                HOST_ERROR.store(error_code, Ordering::Release);
                                HOST_IN_W.store(in_w, Ordering::Release);
                                HOST_IN_H.store(in_h, Ordering::Release);
                                HOST_OUT_W.store(out_w, Ordering::Release);
                                HOST_OUT_H.store(out_h, Ordering::Release);
                                HOST_TARGET_HWND.store(if status == 2 { hwnd } else { 0 }, Ordering::Release);
                                let status_name = match status {
                                    0 => "Disabled",
                                    1 => "TempDisabled",
                                    2 => "Enabled",
                                    3 => "Countdown",
                                    _ => "Unknown",
                                };
                                crate::log::info(&format!(
                                    "lossless: host status={status_name}({status}) {in_w}x{in_h}->{out_w}x{out_h} sf={scale_factor:.2} err={error_code}"
                                ));
                                if error_code == 3 {
                                    record_debug_event("CAPTURE_FAILED: switch game to Borderless");
                                } else if status == 2 && in_w > 0 && in_h > 0 {
                                    record_debug_event(format!("Active {in_w}x{in_h} -> {out_w}x{out_h}"));
                                }
                            }
                            HostEvent::Activated { ok: _ } => {}
                        }
                    }
                }
                if HOST_GEN.load(Ordering::Acquire) == gen {
                    HOST_RUNNING.store(false, Ordering::Release);
                    HOST_STATUS.store(0, Ordering::Release);
                    HOST_IN_W.store(0, Ordering::Release);
                    HOST_IN_H.store(0, Ordering::Release);
                    HOST_OUT_W.store(0, Ordering::Release);
                    HOST_OUT_H.store(0, Ordering::Release);
                    HOST_TARGET_HWND.store(0, Ordering::Release);
                    HOST_PID.store(0, Ordering::Release);
                    POST_FPS.store(0, Ordering::Release);
                    HOST_READY.store(false, Ordering::Release);
                }
            })
            .ok();

        let mut handle = HostHandle {
            child,
            stdin,
            dll_path: dll_path.to_path_buf(),
            _job: job,
        };

        let deadline = Instant::now() + Duration::from_millis(2500);
        while Instant::now() < deadline {
            if HOST_READY.load(Ordering::Acquire) {
                break;
            }
            if !HOST_RUNNING.load(Ordering::Acquire) {
                return Err(LAUNCH_FAILED.to_owned());
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        if !HOST_READY.load(Ordering::Acquire) {
            let _ = handle.child.kill();
            let _ = handle.child.wait();
            HOST_RUNNING.store(false, Ordering::Release);
            return Err(LAUNCH_FAILED.to_owned());
        }

        let _ = send_command_locked(
            &mut handle,
            &HostCommand::Apply {
                profile: profile.clone(),
                hdr_support,
            },
        );
        *guard = Some(handle);
        Ok(())
    }

    pub(super) fn host_apply_if_running(profile: &ProfileSummary) {
        let target = HOST_TARGET_HWND.load(Ordering::Acquire);
        let hdr_support = crate::display_modes::hdr_enabled_for_hwnd((target != 0).then_some(target));
        if let Ok(mut guard) = host_slot().lock() {
            if let Some(handle) = guard.as_mut() {
                if handle.child.try_wait().ok().flatten().is_none() {
                    let _ = send_command_locked(
                        handle,
                        &HostCommand::Apply {
                            profile: profile.clone(),
                            hdr_support,
                        },
                    );
                }
            }
        }
    }

    pub(super) fn host_activate(
        dll_path: &Path,
        profile: &ProfileSummary,
        hwnd: isize,
    ) -> Result<ActivateOutcome, String> {
        host_ensure_started(dll_path, profile, Some(hwnd))?;
        HOST_ERROR.store(0, Ordering::Release);
        let hdr_support = crate::display_modes::hdr_enabled_for_hwnd(Some(hwnd));
        {
            let mut guard = host_slot().lock().map_err(|_| TOGGLE_FAILED.to_owned())?;
            let handle = guard.as_mut().ok_or_else(|| TOGGLE_FAILED.to_owned())?;
            send_command_locked(
                handle,
                &HostCommand::Apply {
                    profile: profile.clone(),
                    hdr_support,
                },
            )?;
            send_command_locked(handle, &HostCommand::Activate { hwnd })?;
        }
        let deadline = Instant::now() + Duration::from_millis(1600);
        while Instant::now() < deadline {
            let st = HOST_STATUS.load(Ordering::Acquire);
            let err = HOST_ERROR.load(Ordering::Acquire);
            if st == 2 || err != 0 || !HOST_RUNNING.load(Ordering::Acquire) {
                return Ok(ActivateOutcome {
                    active: st == 2,
                    error_code: err,
                });
            }
            std::thread::sleep(Duration::from_millis(60));
        }
        Ok(ActivateOutcome {
            active: HOST_STATUS.load(Ordering::Acquire) == 2,
            error_code: HOST_ERROR.load(Ordering::Acquire),
        })
    }

    pub(super) fn host_stop() {
        HOST_GEN.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut guard) = host_slot().lock() {
            if let Some(mut handle) = guard.take() {
                let _ = send_command_locked(&mut handle, &HostCommand::Stop);
                let deadline = Instant::now() + Duration::from_millis(800);
                while Instant::now() < deadline {
                    if handle.child.try_wait().ok().flatten().is_some() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
                let _ = handle.child.kill();
                let _ = handle.child.wait();
            }
        }
        HOST_RUNNING.store(false, Ordering::Release);
        HOST_STATUS.store(0, Ordering::Release);
        HOST_IN_W.store(0, Ordering::Release);
        HOST_IN_H.store(0, Ordering::Release);
        HOST_OUT_W.store(0, Ordering::Release);
        HOST_OUT_H.store(0, Ordering::Release);
        HOST_TARGET_HWND.store(0, Ordering::Release);
        HOST_PID.store(0, Ordering::Release);
        POST_FPS.store(0, Ordering::Release);
        HOST_READY.store(false, Ordering::Release);
    }

    // ---- Isolated child process: `aster.exe --lossless-host <path-to-Lossless.dll>` ----

    type StatusListenerFn = unsafe extern "C" fn(i32, isize, i32, i32, i32, i32, u8, f32, i32);
    type InitFn = unsafe extern "C" fn(StatusListenerFn) -> bool;
    type UnInitFn = unsafe extern "C" fn();
    type ActivateFn = unsafe extern "C" fn(isize) -> bool;
    type IsWinBuildFn = unsafe extern "C" fn(u32) -> bool;
    type ApplySettingsFn = unsafe extern "C" fn(
        i32, i32, i32, i32, f32, bool, i32, bool,
        i32, i32, i32, f32, f32, i32,
        bool, bool, bool, bool,
        i32, i32, bool, bool,
        i32, i32, bool,
        i32, i32, i32, i32, i32, i32, bool, i32,
    );

    fn emit_host_event(ev: &HostEvent) {
        if let Ok(line) = serde_json::to_string(ev) {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(line.as_bytes());
            let _ = out.write_all(b"\n");
            let _ = out.flush();
        }
    }

    unsafe extern "C" fn host_status_callback(
        status: i32,
        hwnd: isize,
        in_w: i32,
        in_h: i32,
        out_w: i32,
        out_h: i32,
        _resized: u8,
        scale_factor: f32,
        error_code: i32,
    ) {
        emit_host_event(&HostEvent::Status {
            status,
            hwnd,
            in_w,
            in_h,
            out_w,
            out_h,
            scale_factor,
            error_code,
        });
    }

    fn apply_profile_to_dll(apply: ApplySettingsFn, p: &ProfileSummary, hdr_support: bool) {
        let scaling_type = match p.scaling_type.as_str() {
            "LS1" => 1,
            "FSR" => 2,
            "NIS" => 3,
            "SGSR" => 4,
            "BicubicCAS" | "BCAS" => 5,
            "Anime4K" => 6,
            "XBR" => 7,
            "SharpBilinear" => 8,
            "Integer" => 9,
            "Nearest" => 10,
            _ => 0,
        };
        let fg_type = match p.frame_generation.as_str() {
            "LSFG4" => 1,
            "LSFG3" | "LSFG31" => 2,
            "LSFG2" => 3,
            "LSFG1" => 4,
            _ => 0,
        };
        let fg_size = if p.lsfg_performance { 1 } else { 0 };
        let fg_mode = if p.frame_generation == "LSFG2" {
            match p.lsfg2_mode.to_ascii_uppercase().as_str() {
                "X3" => 1,
                "X4" => 2,
                _ => 0,
            }
        } else if p.lsfg_mode.eq_ignore_ascii_case("ADAPTIVE") {
            1
        } else {
            0
        };
        let sync_mode = match p.sync_mode.to_ascii_uppercase().as_str() {
            "OFF" => 0,
            "VSYNC1" => 2,
            "VSYNC2" => 3,
            "VSYNC3" => 4,
            "VSYNC4" => 5,
            _ => 1,
        };
        let capture_api = match p.capture_api.to_ascii_uppercase().as_str() {
            "WGC" => 0,
            "GDI" => 2,
            _ => 1, // DXGI
        };
        let scale_factor = p.scale_factor.parse::<f32>().unwrap_or(1.0).clamp(1.0, 4.0);
        let mult = (p.lsfg_multiplier as f32).clamp(2.0, 20.0);
        let target = (p.lsfg_target as f32).clamp(30.0, 360.0);
        let flow = p.lsfg_flow_scale.clamp(25, 100);
        let sharp = p.sharpness.clamp(0, 10);

        unsafe {
            apply(
                0,            // scalingMode: Auto
                0,            // scalingFitMode: AspectRatio
                scaling_type, // scalingType
                0,            // scalingSubtype: BALANCED / ORIGINAL / S
                scale_factor, // scaleFactor
                false,        // resizeBeforeScale
                sharp,        // sharpness
                false,        // VRS
                fg_type,      // frameGenerationType
                fg_size,      // frameGenerationSize
                fg_mode,      // frameGenerationMode
                mult,         // frameGenerationMultiplier
                target,       // frameGenerationTarget
                flow,         // frameGenerationFlowScale
                true,         // clipCursor
                false,        // cursorSensitivity
                false,        // hideCursor
                false,        // scaleCursor
                sync_mode,    // syncMode
                3,            // maxFrameLatency
                true,         // gsyncSupport
                hdr_support,  // hdrSupport (auto-detected from Windows HDR state)
                capture_api,  // captureApi
                0,            // queueTarget
                p.draw_fps,   // drawFps
                0,            // gpuId (Auto)
                0,            // displayId (Auto)
                0, 0, 0, 0,   // captureOffset L/T/R/B
                false,        // multiDisplayMode
                0,            // setupPhase
            );
        }
    }

    pub(super) fn run_host_entrypoint() {
        use std::collections::VecDeque;
        use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
            PostMessageW, PostQuitMessage, RegisterClassW, TranslateMessage, HWND_MESSAGE, MSG,
            WM_APP, WNDCLASSW,
        };

        let Some(dll_arg) = std::env::args_os().nth(2) else {
            emit_host_event(&HostEvent::Ready {
                ok: false,
                win11: false,
                error: Some("Missing Lossless.dll path argument".to_owned()),
            });
            return;
        };
        let dll_path = PathBuf::from(dll_arg);

        if let Some(parent) = dll_path.parent() {
            let _ = std::env::set_current_dir(parent);
            let mut dir_w: Vec<u16> = parent.as_os_str().to_string_lossy().encode_utf16().collect();
            dir_w.push(0);
            unsafe {
                SetDllDirectoryW(dir_w.as_ptr());
            }
        }

        let mut path_w: Vec<u16> = dll_path.as_os_str().to_string_lossy().encode_utf16().collect();
        path_w.push(0);
        let module = unsafe { LoadLibraryW(path_w.as_ptr()) };
        if module.is_null() {
            let err = unsafe { GetLastError() };
            emit_host_event(&HostEvent::Ready {
                ok: false,
                win11: false,
                error: Some(format!("LoadLibraryW failed (Win32 error {err})")),
            });
            return;
        }

        let init_ptr = unsafe { GetProcAddress(module, b"Init\0".as_ptr()) };
        let uninit_ptr = unsafe { GetProcAddress(module, b"UnInit\0".as_ptr()) };
        let activate_ptr = unsafe { GetProcAddress(module, b"Activate\0".as_ptr()) };
        let apply_ptr = unsafe { GetProcAddress(module, b"ApplySettings\0".as_ptr()) };
        let winbuild_ptr = unsafe { GetProcAddress(module, b"IsWindowsBuildAtLeast\0".as_ptr()) };

        let (Some(init_f), Some(uninit_f), Some(activate_f), Some(apply_f)) = (init_ptr, uninit_ptr, activate_ptr, apply_ptr) else {
            emit_host_event(&HostEvent::Ready {
                ok: false,
                win11: false,
                error: Some("Missing required Lossless.dll exports".to_owned()),
            });
            return;
        };

        let init: InitFn = unsafe { std::mem::transmute(init_f) };
        let uninit: UnInitFn = unsafe { std::mem::transmute(uninit_f) };
        let activate: ActivateFn = unsafe { std::mem::transmute(activate_f) };
        let apply: ApplySettingsFn = unsafe { std::mem::transmute(apply_f) };
        let win11 = winbuild_ptr.is_some_and(|p| {
            let check: IsWinBuildFn = unsafe { std::mem::transmute(p) };
            unsafe { check(22000) }
        });

        // Do NOT call CoInitializeEx before Init(): Lossless.dll initializes its own WinRT/COM
        // apartment. Pumping Win32 messages on this thread keeps Lossless.dll's foreground/exit
        // hooks alive, while posting commands to a message-only HWND prevents lost messages.
        let ok = unsafe { init(host_status_callback) };
        emit_host_event(&HostEvent::Ready {
            ok,
            win11,
            error: (!ok).then(|| "Lossless.dll Init() returned false".to_owned()),
        });
        if !ok {
            return;
        }

        const WM_HOST_CMD: u32 = WM_APP + 1;
        const WM_HOST_EOF: u32 = WM_APP + 2;

        struct HostCtx {
            queue: Mutex<VecDeque<HostCommand>>,
            apply: ApplySettingsFn,
            activate: ActivateFn,
        }
        static HOST_CTX: OnceLock<HostCtx> = OnceLock::new();
        let ctx = HOST_CTX.get_or_init(|| HostCtx {
            queue: Mutex::new(VecDeque::new()),
            apply,
            activate,
        });

        unsafe extern "system" fn msg_wndproc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            match msg {
                WM_HOST_CMD => {
                    if let Some(ctx) = HOST_CTX.get() {
                        loop {
                            let next = ctx.queue.lock().ok().and_then(|mut q| q.pop_front());
                            let Some(cmd) = next else { break };
                            match cmd {
                                HostCommand::Apply { profile, hdr_support } => {
                                    apply_profile_to_dll(ctx.apply, &profile, hdr_support);
                                }
                                HostCommand::Activate { hwnd } => {
                                    let res = (ctx.activate)(hwnd);
                                    emit_host_event(&HostEvent::Activated { ok: res });
                                }
                                HostCommand::Stop => {
                                    PostQuitMessage(0);
                                    return 0;
                                }
                            }
                        }
                    }
                    0
                }
                WM_HOST_EOF => {
                    PostQuitMessage(0);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }

        let class_name: Vec<u16> = "AsterLosslessHostMsg\0".encode_utf16().collect();
        let hinst = unsafe { GetModuleHandleW(null()) };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(msg_wndproc),
            hInstance: hinst,
            lpszClassName: class_name.as_ptr(),
            ..unsafe { zeroed() }
        };
        unsafe { RegisterClassW(&wc) };
        let msg_hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                hinst,
                null_mut(),
            )
        };
        if msg_hwnd.is_null() {
            unsafe { uninit() };
            std::process::exit(1);
        }

        let msg_hwnd_raw = msg_hwnd as isize;
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            for line in BufReader::new(stdin.lock()).lines().map_while(Result::ok) {
                if let Ok(cmd) = serde_json::from_str::<HostCommand>(&line) {
                    if let Ok(mut q) = ctx.queue.lock() {
                        q.push_back(cmd);
                    }
                    unsafe { PostMessageW(msg_hwnd_raw as HWND, WM_HOST_CMD, 0, 0) };
                }
            }
            unsafe { PostMessageW(msg_hwnd_raw as HWND, WM_HOST_EOF, 0, 0) };
        });

        let mut msg: MSG = unsafe { zeroed() };
        while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        unsafe {
            DestroyWindow(msg_hwnd);
            uninit();
        }
        std::process::exit(0);
    }

    static DEBUG_HUD_VISIBLE: AtomicBool = AtomicBool::new(false);
    static DEBUG_HUD_HWND: AtomicIsize = AtomicIsize::new(0);

    fn find_lossless_overlay_hwnd(host_pid: u32) -> isize {
        use windows_sys::core::BOOL;
        use windows_sys::Win32::Foundation::LPARAM;
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, IsWindowVisible};

        if host_pid == 0 {
            return 0;
        }
        struct Search {
            pid: u32,
            found: isize,
        }
        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let s = &mut *(lparam as *mut Search);
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != s.pid {
                return 1;
            }
            let mut cls = [0u16; 64];
            let len = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
            if len > 0 {
                let name = String::from_utf16_lossy(&cls[..len as usize]);
                if name == "LosslessScaling" {
                    s.found = hwnd as isize;
                    return 0;
                }
            }
            1
        }
        let mut search = Search { pid: host_pid, found: 0 };
        unsafe {
            EnumWindows(Some(enum_proc), &mut search as *mut Search as LPARAM);
        }
        search.found
    }

    fn start_fps_meter_thread() {
        use windows::{
            core::Interface,
            Foundation::TypedEventHandler,
            Graphics::{
                Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
                DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
                SizeInt32,
            },
            Win32::{
                Foundation::{HMODULE, HWND as WinHwnd},
                Graphics::{
                    Direct3D::D3D_DRIVER_TYPE_HARDWARE,
                    Direct3D11::{D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION},
                    Dxgi::IDXGIDevice,
                },
                System::WinRT::{
                    Direct3D11::CreateDirect3D11DeviceFromDXGIDevice,
                    Graphics::Capture::IGraphicsCaptureItemInterop,
                    RoInitialize, RO_INIT_MULTITHREADED,
                },
            },
        };

        static METER_STARTED: AtomicBool = AtomicBool::new(false);
        if METER_STARTED.swap(true, Ordering::AcqRel) {
            return;
        }

        struct WgcCounter {
            hwnd: isize,
            frames: Arc<AtomicU32>,
            pool: Direct3D11CaptureFramePool,
            session: GraphicsCaptureSession,
            prev_half: u32,
        }
        impl Drop for WgcCounter {
            fn drop(&mut self) {
                let _ = self.session.Close();
                let _ = self.pool.Close();
            }
        }
        impl WgcCounter {
            fn start(direct3d: &IDirect3DDevice, hwnd: isize) -> Option<Self> {
                if hwnd == 0 {
                    return None;
                }
                let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ok()?;
                let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(WinHwnd(hwnd as _)) }.ok()?;
                let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                    direct3d,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    1,
                    SizeInt32 { Width: 32, Height: 32 },
                ).ok()?;
                let session = pool.CreateCaptureSession(&item).ok()?;
                let _ = session.SetIsBorderRequired(false);
                let _ = session.SetIsCursorCaptureEnabled(false);
                let frames = Arc::new(AtomicU32::new(0));
                let frames_cb = Arc::clone(&frames);
                let pool_cb = pool.clone();
                pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
                    while let Ok(frame) = pool_cb.TryGetNextFrame() {
                        let _ = frame.Close();
                        frames_cb.fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(())
                })).ok()?;
                session.StartCapture().ok()?;
                Some(Self {
                    hwnd,
                    frames,
                    pool,
                    session,
                    prev_half: 0,
                })
            }

            fn sample_fps(&mut self, elapsed_ms: f32) -> u32 {
                let cur = self.frames.swap(0, Ordering::Relaxed);
                let total = cur + self.prev_half;
                self.prev_half = cur;
                if elapsed_ms <= 0.0 {
                    return 0;
                }
                // Two 500ms windows ~= 1000ms; scale cleanly by actual elapsed_ms * 2.
                ((total as f32) * (1000.0 / (elapsed_ms * 2.0))).round() as u32
            }
        }

        std::thread::Builder::new()
            .name("ls-fps-meter".to_owned())
            .spawn(move || {
                unsafe { let _ = RoInitialize(RO_INIT_MULTITHREADED); }
                let mut device = None;
                let mut context = None;
                if unsafe {
                    D3D11CreateDevice(
                        None,
                        D3D_DRIVER_TYPE_HARDWARE,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )
                }.is_err() {
                    return;
                }
                let Some(device) = device else { return };
                let Ok(dxgi) = device.cast::<IDXGIDevice>() else { return };
                let Ok(direct3d) = (unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) })
                    .and_then(|d| d.cast::<IDirect3DDevice>()) else { return };

                let mut orig_counter: Option<WgcCounter> = None;
                let mut post_counter: Option<WgcCounter> = None;
                let mut failed_orig_hwnd: isize = 0;
                let mut failed_post_hwnd: isize = 0;
                let mut last_tick = Instant::now();

                loop {
                    std::thread::sleep(Duration::from_millis(500));
                    let elapsed_ms = last_tick.elapsed().as_secs_f32() * 1000.0;
                    last_tick = Instant::now();

                    if !DEBUG_HUD_VISIBLE.load(Ordering::Acquire) {
                        orig_counter = None;
                        post_counter = None;
                        failed_orig_hwnd = 0;
                        failed_post_hwnd = 0;
                        ORIG_FPS.store(0, Ordering::Release);
                        POST_FPS.store(0, Ordering::Release);
                        continue;
                    }

                    let scaling_on = HOST_RUNNING.load(Ordering::Acquire) && HOST_STATUS.load(Ordering::Acquire) == 2;
                    // Never attach a competing WGC session to the game HWND while Lossless.dll
                    // is already capturing it via WGC (at 4K, double WGC capture starves VRAM/DWM).
                    // Keep the last baseline orig_fps snapshot while scaling is active.
                    let orig_hwnd = if scaling_on {
                        0
                    } else {
                        foreground_game_hwnd().unwrap_or(0)
                    };
                    let post_hwnd = if scaling_on {
                        find_lossless_overlay_hwnd(HOST_PID.load(Ordering::Acquire))
                    } else {
                        0
                    };

                    if orig_hwnd != failed_orig_hwnd {
                        failed_orig_hwnd = 0;
                    }
                    if orig_hwnd != failed_orig_hwnd && orig_counter.as_ref().map(|c| c.hwnd).unwrap_or(0) != orig_hwnd {
                        orig_counter = WgcCounter::start(&direct3d, orig_hwnd);
                        if orig_hwnd != 0 {
                            if orig_counter.is_none() {
                                failed_orig_hwnd = orig_hwnd;
                            }
                            crate::log::info(&format!(
                                "lossless: fps meter orig hwnd=0x{orig_hwnd:x} attached={}",
                                orig_counter.is_some()
                            ));
                        }
                    }
                    if post_hwnd != failed_post_hwnd {
                        failed_post_hwnd = 0;
                    }
                    if post_hwnd != failed_post_hwnd && post_counter.as_ref().map(|c| c.hwnd).unwrap_or(0) != post_hwnd {
                        post_counter = WgcCounter::start(&direct3d, post_hwnd);
                        if post_hwnd != 0 {
                            if post_counter.is_none() {
                                failed_post_hwnd = post_hwnd;
                            }
                            crate::log::info(&format!(
                                "lossless: fps meter post hwnd=0x{post_hwnd:x} attached={}",
                                post_counter.is_some()
                            ));
                        }
                    }

                    if !scaling_on {
                        let orig_fps = orig_counter.as_mut().map(|c| c.sample_fps(elapsed_ms)).unwrap_or(0);
                        ORIG_FPS.store(orig_fps, Ordering::Release);
                    }
                    let post_fps = post_counter.as_mut().map(|c| c.sample_fps(elapsed_ms)).unwrap_or(0);
                    POST_FPS.store(post_fps, Ordering::Release);
                }
            })
            .ok();
    }

    pub(super) fn is_debug_hud_visible() -> bool {
        DEBUG_HUD_VISIBLE.load(Ordering::Acquire)
    }

    pub(super) fn set_debug_hud_visible(visible: bool) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE};
        DEBUG_HUD_VISIBLE.store(visible, Ordering::Release);
        if visible {
            start_debug_hud();
            start_fps_meter_thread();
        }
        let raw = DEBUG_HUD_HWND.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                ShowWindow(raw as HWND, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }

    fn start_debug_hud() {
        use windows_sys::core::BOOL;
        use windows_sys::Win32::Foundation::{LPARAM, LRESULT, RECT, WPARAM};
        use windows_sys::Win32::Graphics::Gdi::{
            BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
            GetDC, GetDeviceCaps, InvalidateRect, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
            DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_TOP, LOGPIXELSX, PAINTSTRUCT, TRANSPARENT,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics,
            RegisterClassW, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity,
            SetWindowPos, ShowWindow, TranslateMessage, HTTRANSPARENT, HWND_TOPMOST, LWA_ALPHA,
            MSG, SM_CXSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE,
            WDA_EXCLUDEFROMCAPTURE, WM_ERASEBKGND, WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSW,
            WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
            WS_POPUP, WS_VISIBLE,
        };

        let _ = std::mem::size_of::<BOOL>();
        static STARTED: AtomicBool = AtomicBool::new(false);
        if STARTED.swap(true, Ordering::AcqRel) {
            return;
        }

        const BASE_MARGIN: i32 = 14;
        const BASE_W: i32 = 560;
        const BASE_H: i32 = 114;
        const TIMER_ID: usize = 1;

        fn dpi_scale() -> f32 {
            unsafe {
                let hdc = GetDC(null_mut());
                if hdc.is_null() {
                    return 1.0;
                }
                let dpi = GetDeviceCaps(hdc, LOGPIXELSX as i32);
                ReleaseDC(null_mut(), hdc);
                if dpi > 0 {
                    (dpi as f32 / 96.0).clamp(1.0, 3.0)
                } else {
                    1.0
                }
            }
        }

        fn sc(px: i32, scale: f32) -> i32 {
            ((px as f32) * scale).round() as i32
        }

        fn hud_metrics() -> (i32, i32, i32, i32, f32) {
            let scale = dpi_scale();
            let w = sc(BASE_W, scale);
            let h = sc(BASE_H, scale);
            let margin = sc(BASE_MARGIN, scale);
            let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
            let x = (screen_w - w - margin).max(margin);
            (x, margin, w, h, scale)
        }

        fn wide(text: &str) -> Vec<u16> {
            text.encode_utf16().chain(std::iter::once(0)).collect()
        }

        fn rgb(r: u8, g: u8, b: u8) -> u32 {
            (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
        }

        unsafe extern "system" fn hud_wndproc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            match msg {
                WM_NCHITTEST => HTTRANSPARENT as LRESULT,
                WM_ERASEBKGND => 1,
                WM_TIMER => {
                    if !DEBUG_HUD_VISIBLE.load(Ordering::Acquire) {
                        ShowWindow(hwnd, SW_HIDE);
                        return 0;
                    }
                    let (x, margin, w, h, _) = hud_metrics();
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        x,
                        margin,
                        w,
                        h,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                    InvalidateRect(hwnd, null(), 0);
                    0
                }
                WM_PAINT => {
                    let mut ps: PAINTSTRUCT = zeroed();
                    let hdc = BeginPaint(hwnd, &mut ps);
                    if !hdc.is_null() {
                        let (_, _, hud_w, hud_h, scale) = hud_metrics();
                        let status = read_status_sync(None, None);
                        let fg_exe = foreground_exe_name();
                        let last = read_debug_event();

                        let accent = if !status.installed {
                            rgb(242, 92, 84)
                        } else if status.scaling_active {
                            rgb(61, 220, 132)
                        } else {
                            rgb(243, 179, 82)
                        };

                        let bg = CreateSolidBrush(rgb(14, 18, 26));
                        let border = CreateSolidBrush(rgb(45, 56, 74));
                        let strip = CreateSolidBrush(accent);

                        let full = RECT { left: 0, top: 0, right: hud_w, bottom: hud_h };
                        FillRect(hdc, &full, border);
                        let inner = RECT { left: 1, top: 1, right: hud_w - 1, bottom: hud_h - 1 };
                        FillRect(hdc, &inner, bg);
                        let bar = RECT { left: 1, top: 1, right: sc(7, scale), bottom: hud_h - 1 };
                        FillRect(hdc, &bar, strip);

                        let font_name = wide("Segoe UI");
                        let font_bold = CreateFontW(-sc(16, scale), 0, 0, 0, 700, 0, 0, 0, 0, 0, 0, 5, 0, font_name.as_ptr());
                        let font_reg = CreateFontW(-sc(13, scale), 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 5, 0, font_name.as_ptr());
                        SetBkMode(hdc, TRANSPARENT as i32);

                        let state_text = if !status.installed {
                            "LS: Lossless.dll NOT INSTALLED".to_owned()
                        } else if status.scaling_active {
                            match status.capture_size.as_deref() {
                                Some(sz) => format!("LS: ACTIVE (DLL) · {sz}"),
                                None => "LS: ACTIVE (DLL)".to_owned(),
                            }
                        } else {
                            "LS: READY (OFF)".to_owned()
                        };

                        let line1 = format!("{state_text}   [{}]", status.hotkey);
                        let fps_line = if status.scaling_active {
                            let orig_str = if status.orig_fps > 0 { format!("{} FPS", status.orig_fps) } else { "--".to_owned() };
                            let post_str = if status.post_fps > 0 { format!("{} FPS", status.post_fps) } else { "--".to_owned() };
                            let ratio = if status.orig_fps > 0 && status.post_fps > 0 {
                                format!("  ({:.2}x)", (status.post_fps as f32) / (status.orig_fps as f32))
                            } else {
                                String::new()
                            };
                            format!("FPS Orig: {orig_str}  ->  Post LS: {post_str}{ratio}")
                        } else if status.orig_fps > 0 {
                            format!("FPS Orig: {} FPS  |  Post LS: OFF", status.orig_fps)
                        } else {
                            "FPS Orig: --  |  Post LS: OFF".to_owned()
                        };
                        let fse_tag = if is_exclusive_fullscreen() { " [FSE!]" } else { "" };
                        let active_name = remembered_active_profile().unwrap_or_else(|| status.active_profile.clone());
                        let prof_tag = status
                            .profiles
                            .iter()
                            .find(|p| p.title.eq_ignore_ascii_case(&active_name))
                            .or_else(|| status.profiles.first())
                            .map(|p| {
                                format!(
                                    "{} {} | {} | FPS:{}",
                                    p.frame_generation,
                                    if p.lsfg_mode.eq_ignore_ascii_case("ADAPTIVE") {
                                        format!("{}fps", p.lsfg_target)
                                    } else {
                                        format!("{}x", p.lsfg_multiplier)
                                    },
                                    p.capture_api,
                                    if p.draw_fps { "ON" } else { "OFF" }
                                )
                            })
                            .unwrap_or_default();
                        let line3 = format!("{prof_tag} | FG: {fg_exe}{fse_tag}");
                        let line4 = format!("Debug: {last}");

                        let left = sc(16, scale);
                        let right = hud_w - sc(10, scale);
                        let old_font = SelectObject(hdc, font_bold);
                        SetTextColor(hdc, accent);
                        let mut r1 = RECT { left, top: sc(8, scale), right, bottom: sc(30, scale) };
                        let mut w1 = wide(&line1);
                        DrawTextW(hdc, w1.as_mut_ptr(), -1, &mut r1, DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX);

                        SetTextColor(hdc, rgb(255, 255, 255));
                        let mut r2 = RECT { left, top: sc(34, scale), right, bottom: sc(56, scale) };
                        let mut w2 = wide(&fps_line);
                        DrawTextW(hdc, w2.as_mut_ptr(), -1, &mut r2, DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX);

                        SelectObject(hdc, font_reg);
                        SetTextColor(hdc, rgb(210, 222, 238));
                        let mut r3 = RECT { left, top: sc(60, scale), right, bottom: sc(80, scale) };
                        let mut w3 = wide(&line3);
                        DrawTextW(hdc, w3.as_mut_ptr(), -1, &mut r3, DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX);

                        SetTextColor(hdc, rgb(155, 172, 198));
                        let mut r4 = RECT { left, top: sc(84, scale), right, bottom: sc(106, scale) };
                        let mut w4 = wide(&line4);
                        DrawTextW(hdc, w4.as_mut_ptr(), -1, &mut r4, DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX);

                        SelectObject(hdc, old_font);
                        DeleteObject(font_bold);
                        DeleteObject(font_reg);
                        DeleteObject(bg);
                        DeleteObject(border);
                        DeleteObject(strip);
                    }
                    EndPaint(hwnd, &ps);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }

        std::thread::Builder::new()
            .name("ls-debug-hud".to_owned())
            .spawn(move || unsafe {
                let hinstance = GetModuleHandleW(null());
                let class_name = wide("AsterLosslessDebugHud");
                let title = wide("Aster LS Debug");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(hud_wndproc),
                    hInstance: hinstance,
                    lpszClassName: class_name.as_ptr(),
                    ..zeroed()
                };
                RegisterClassW(&wc);
                let ex_style = WS_EX_TOPMOST
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW;
                let (x, margin, w, h, _) = hud_metrics();
                let hwnd = CreateWindowExW(
                    ex_style,
                    class_name.as_ptr(),
                    title.as_ptr(),
                    WS_POPUP | WS_VISIBLE,
                    x,
                    margin,
                    w,
                    h,
                    null_mut(),
                    null_mut(),
                    hinstance,
                    null_mut(),
                );
                if hwnd.is_null() {
                    return;
                }
                DEBUG_HUD_HWND.store(hwnd as isize, Ordering::Release);
                SetLayeredWindowAttributes(hwnd, 0, 224, LWA_ALPHA);
                if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
                    crate::log::warn("lossless: WDA_EXCLUDEFROMCAPTURE is not supported on this Windows build");
                }
                if DEBUG_HUD_VISIBLE.load(Ordering::Acquire) {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    SetWindowPos(hwnd, HWND_TOPMOST, x, margin, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                } else {
                    ShowWindow(hwnd, SW_HIDE);
                }
                SetTimer(hwnd, TIMER_ID, 500, None);

                let mut msg: MSG = zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            })
            .ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Settings xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <Hotkey>S</Hotkey>
  <HotkeyModifierKeys>Alt Control</HotkeyModifierKeys>
  <GameProfiles>
    <Profile>
      <Title>Predefinito</Title>
      <Path />
      <AutoScale>false</AutoScale>
      <AutoScaleDelay>0</AutoScaleDelay>
      <FrameGeneration>LSFG4</FrameGeneration>
      <LSFG2Mode>X2</LSFG2Mode>
      <LSFG3Mode1>ADAPTIVE</LSFG3Mode1>
      <LSFG3Multiplier>2</LSFG3Multiplier>
      <LSFG3Target>60</LSFG3Target>
      <LSFGFlowScale>80</LSFGFlowScale>
      <LSFGSize>PERFORMANCE</LSFGSize>
      <ScalingType>LS1</ScalingType>
      <Sharpness>3</Sharpness>
      <DrawFps>true</DrawFps>
      <SyncMode>DEFAULT</SyncMode>
      <CaptureApi>DXGI</CaptureApi>
    </Profile>
    <Profile>
      <Title>Elden Ring</Title>
      <Path>C:\Games\EldenRing\eldenring.exe</Path>
      <FrameGeneration>LSFG3</FrameGeneration>
      <LSFG3Mode1>FIXED</LSFG3Mode1>
      <LSFG3Multiplier>3</LSFG3Multiplier>
      <ScalingType>Off</ScalingType>
      <DrawFps>false</DrawFps>
    </Profile>
  </GameProfiles>
</Settings>
"#;

    #[test]
    fn parses_legacy_xml_profiles_for_win11_and_win10() {
        let win11_profiles = parse_profiles_from_xml_with(SAMPLE_XML, true);
        assert_eq!(win11_profiles.len(), 2);
        let def = &win11_profiles[0];
        assert_eq!(def.title, "Predefinito");
        assert_eq!(def.frame_generation, "LSFG4");
        assert_eq!(def.lsfg_mode, "ADAPTIVE");
        assert_eq!(def.lsfg2_mode, "X2");
        assert_eq!(def.lsfg_multiplier, 2);
        assert_eq!(def.lsfg_target, 60);
        assert_eq!(def.lsfg_flow_scale, 80);
        assert!(def.lsfg_performance);
        assert_eq!(def.scaling_type, "LS1");
        assert!(def.draw_fps);
        assert_eq!(def.sync_mode, "DEFAULT");
        assert_eq!(def.capture_api, "WGC");
        assert_eq!(win11_profiles[1].capture_api, "WGC");

        let win10_profiles = parse_profiles_from_xml_with(SAMPLE_XML, false);
        assert_eq!(win10_profiles[0].capture_api, "DXGI");
        assert_eq!(win10_profiles[1].capture_api, "DXGI");
    }

    #[test]
    fn applies_profile_field_updates() {
        let mut p = ProfileSummary::default();
        assert!(apply_field_to_profile(&mut p, "frameGeneration", &SettingValue::Text("LSFG4".into())).is_ok());
        assert_eq!(p.frame_generation, "LSFG4");
        assert!(apply_field_to_profile(&mut p, "lsfgMode", &SettingValue::Text("adaptive".into())).is_ok());
        assert_eq!(p.lsfg_mode, "ADAPTIVE");
        assert!(apply_field_to_profile(&mut p, "lsfgTarget", &SettingValue::Number(144)).is_ok());
        assert_eq!(p.lsfg_target, 144);
    }

    #[test]
    fn selects_matching_game_profile_by_path_or_title() {
        let profiles = parse_profiles_from_xml(SAMPLE_XML);
        assert_eq!(choose_active_profile(&profiles, Some("Elden Ring"), None), "Elden Ring");
        assert_eq!(choose_active_profile(&profiles, None, Some(r"C:\Games\EldenRing")), "Elden Ring");
        assert_eq!(choose_active_profile(&profiles, Some("Unknown Game"), None), "Predefinito");
    }
}
