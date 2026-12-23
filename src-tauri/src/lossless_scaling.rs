//! Lossless Scaling integration for Aster.
//!
//! Detects Lossless Scaling (Steam AppID 993090 or local config), reads and
//! updates `%LOCALAPPDATA%\Lossless Scaling\Settings.xml` without disturbing
//! unknown tags or sibling profiles, tracks process/scaling state, and triggers
//! the configured scaling hotkey via Win32 `SendInput`.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const STEAM_APP_ID: u32 = 993090;
const UNAVAILABLE: &str = "Lossless Scaling is not installed";
const ELEVATED_BLOCK: &str = "Lossless Scaling is running as administrator";
const WRITE_FAILED: &str = "Could not save Lossless Scaling settings";
const LAUNCH_FAILED: &str = "Could not start Lossless Scaling";
const TOGGLE_FAILED: &str = "Could not toggle Lossless Scaling";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum SettingValue {
    Bool(bool),
    Number(i32),
    Text(String),
}

impl SettingValue {
    fn as_xml(&self) -> String {
        match self {
            Self::Bool(v) => if *v { "true" } else { "false" }.to_owned(),
            Self::Number(v) => v.to_string(),
            Self::Text(v) => v.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProfileSummary {
    pub title: String,
    pub path: Option<String>,
    pub frame_generation: String,
    pub lsfg_mode: String,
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
            frame_generation: "Off".to_owned(),
            lsfg_mode: "X2".to_owned(),
            lsfg_multiplier: 2,
            lsfg_target: 120,
            lsfg_flow_scale: 100,
            lsfg_performance: false,
            scaling_type: "Off".to_owned(),
            scale_factor: "1".to_owned(),
            sharpness: 0,
            draw_fps: false,
            auto_scale: false,
            auto_scale_delay: 5,
            sync_mode: "Default".to_owned(),
            capture_api: "DXGI".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    pub installed: bool,
    pub running: bool,
    pub scaling_active: bool,
    pub elevated_mismatch: bool,
    pub hotkey: String,
    pub executable_path: Option<String>,
    pub config_path: Option<String>,
    pub active_profile: String,
    pub profiles: Vec<ProfileSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedSettings {
    hotkey: String,
    profiles: Vec<ProfileSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParsedHotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u16,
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

fn parse_hotkey_from_doc(root: roxmltree::Node<'_, '_>) -> String {
    if let Some(direct) = child_text(root, "Hotkey")
        .or_else(|| child_text(root, "ScaleHotkey"))
        .filter(|value| !value.is_empty())
    {
        return direct;
    }
    let key = child_text(root, "HotkeyKey").unwrap_or_default();
    if !key.is_empty() {
        let mods = child_text(root, "HotkeyModifierKeys").unwrap_or_default();
        let mut parts: Vec<String> = mods
            .split(|c: char| c.is_whitespace() || c == ',' || c == '+')
            .filter(|part| !part.is_empty())
            .map(|part| match part.to_ascii_lowercase().as_str() {
                "control" | "ctrl" => "Ctrl".to_owned(),
                "alt" | "menu" => "Alt".to_owned(),
                "shift" => "Shift".to_owned(),
                "win" | "windows" | "super" => "Win".to_owned(),
                other => other.to_owned(),
            })
            .collect();
        parts.push(key);
        return parts.join("+");
    }
    "Ctrl+Alt+S".to_owned()
}

fn parse_profile(node: roxmltree::Node<'_, '_>) -> ProfileSummary {
    let mut profile = ProfileSummary::default();
    if let Some(title) = child_text(node, "Title").filter(|v| !v.is_empty()) {
        profile.title = title;
    }
    profile.path = child_text(node, "Path").filter(|v| !v.is_empty());
    if let Some(v) = child_text(node, "FrameGeneration").filter(|v| !v.is_empty()) {
        profile.frame_generation = v;
    }
    if let Some(v) = child_text(node, "LSFGMode").filter(|v| !v.is_empty()) {
        profile.lsfg_mode = v;
    }
    profile.lsfg_multiplier = parse_i32(child_text(node, "LSFGMultiplier"), profile.lsfg_multiplier).clamp(2, 20);
    profile.lsfg_target = parse_i32(child_text(node, "LSFGTarget"), profile.lsfg_target).clamp(30, 360);
    profile.lsfg_flow_scale = parse_i32(child_text(node, "LSFGFlowScale"), profile.lsfg_flow_scale).clamp(25, 100);
    profile.lsfg_performance = parse_bool(
        child_text(node, "LSFGPerformance").or_else(|| child_text(node, "Performance")),
        profile.lsfg_performance,
    );
    if let Some(v) = child_text(node, "ScalingType").filter(|v| !v.is_empty()) {
        profile.scaling_type = v;
    }
    if let Some(v) = child_text(node, "ScaleFactor").filter(|v| !v.is_empty()) {
        profile.scale_factor = v;
    }
    profile.sharpness = parse_i32(child_text(node, "Sharpness"), profile.sharpness).clamp(0, 10);
    profile.draw_fps = parse_bool(child_text(node, "DrawFps"), profile.draw_fps);
    profile.auto_scale = parse_bool(child_text(node, "AutoScale"), profile.auto_scale);
    profile.auto_scale_delay = parse_i32(child_text(node, "AutoScaleDelay"), profile.auto_scale_delay).clamp(1, 30);
    if let Some(v) = child_text(node, "SyncMode").filter(|v| !v.is_empty()) {
        profile.sync_mode = v;
    }
    if let Some(v) = child_text(node, "CaptureApi").filter(|v| !v.is_empty()) {
        profile.capture_api = v;
    }
    profile
}

fn parse_settings_xml(source: &str) -> Result<ParsedSettings, String> {
    let doc = roxmltree::Document::parse(source).map_err(|_| WRITE_FAILED.to_owned())?;
    let root = doc.root_element();
    let hotkey = parse_hotkey_from_doc(root);
    let mut profiles: Vec<ProfileSummary> = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("GameProfiles"))
        .into_iter()
        .flat_map(|gp| gp.children())
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("Profile"))
        .map(parse_profile)
        .collect();
    if profiles.is_empty() {
        profiles.push(ProfileSummary::default());
    }
    Ok(ParsedSettings { hotkey, profiles })
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn newline_of(source: &str) -> &'static str {
    if source.contains("\r\n") { "\r\n" } else { "\n" }
}

fn canonical_tag_and_value(field: &str, value: &SettingValue) -> Result<(&'static str, String), &'static str> {
    match field {
        "frameGeneration" => {
            let SettingValue::Text(v) = value else { return Err(WRITE_FAILED); };
            let trimmed = v.trim();
            if trimmed.is_empty() || trimmed.len() > 32 || !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ' ') {
                return Err(WRITE_FAILED);
            }
            Ok(("FrameGeneration", trimmed.to_owned()))
        }
        "lsfgMode" => {
            let SettingValue::Text(v) = value else { return Err(WRITE_FAILED); };
            let trimmed = v.trim();
            if trimmed.is_empty() || trimmed.len() > 24 || !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(WRITE_FAILED);
            }
            Ok(("LSFGMode", trimmed.to_owned()))
        }
        "lsfgMultiplier" => {
            let SettingValue::Number(v) = value else { return Err(WRITE_FAILED); };
            if !(2..=20).contains(v) { return Err(WRITE_FAILED); }
            Ok(("LSFGMultiplier", v.to_string()))
        }
        "lsfgTarget" => {
            let SettingValue::Number(v) = value else { return Err(WRITE_FAILED); };
            if !(30..=360).contains(v) { return Err(WRITE_FAILED); }
            Ok(("LSFGTarget", v.to_string()))
        }
        "lsfgFlowScale" => {
            let SettingValue::Number(v) = value else { return Err(WRITE_FAILED); };
            if !(25..=100).contains(v) { return Err(WRITE_FAILED); }
            Ok(("LSFGFlowScale", v.to_string()))
        }
        "lsfgPerformance" => {
            let SettingValue::Bool(v) = value else { return Err(WRITE_FAILED); };
            Ok(("LSFGPerformance", SettingValue::Bool(*v).as_xml()))
        }
        "scalingType" => {
            let SettingValue::Text(v) = value else { return Err(WRITE_FAILED); };
            let trimmed = v.trim();
            if trimmed.is_empty() || trimmed.len() > 32 || !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ') {
                return Err(WRITE_FAILED);
            }
            Ok(("ScalingType", trimmed.to_owned()))
        }
        "sharpness" => {
            let SettingValue::Number(v) = value else { return Err(WRITE_FAILED); };
            if !(0..=10).contains(v) { return Err(WRITE_FAILED); }
            Ok(("Sharpness", v.to_string()))
        }
        "drawFps" => {
            let SettingValue::Bool(v) = value else { return Err(WRITE_FAILED); };
            Ok(("DrawFps", SettingValue::Bool(*v).as_xml()))
        }
        "autoScale" => {
            let SettingValue::Bool(v) = value else { return Err(WRITE_FAILED); };
            Ok(("AutoScale", SettingValue::Bool(*v).as_xml()))
        }
        "autoScaleDelay" => {
            let SettingValue::Number(v) = value else { return Err(WRITE_FAILED); };
            if !(1..=30).contains(v) { return Err(WRITE_FAILED); }
            Ok(("AutoScaleDelay", v.to_string()))
        }
        "syncMode" => {
            let SettingValue::Text(v) = value else { return Err(WRITE_FAILED); };
            let trimmed = v.trim();
            if trimmed.is_empty() || trimmed.len() > 32 || !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(WRITE_FAILED);
            }
            Ok(("SyncMode", trimmed.to_owned()))
        }
        "captureApi" => {
            let SettingValue::Text(v) = value else { return Err(WRITE_FAILED); };
            let trimmed = v.trim();
            if !matches!(trimmed, "DXGI" | "WGC" | "GDI") { return Err(WRITE_FAILED); }
            Ok(("CaptureApi", trimmed.to_owned()))
        }
        _ => Err(WRITE_FAILED),
    }
}

/// Non-destructively updates a single XML tag inside the requested `<Profile>`,
/// preserving all unrelated profiles, comments, attributes, and formatting.
fn update_profile_xml(source: &str, profile_title: &str, tag: &str, value: &str) -> Result<String, String> {
    let doc = roxmltree::Document::parse(source).map_err(|_| WRITE_FAILED.to_owned())?;
    let root = doc.root_element();
    let profiles_node = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("GameProfiles"))
        .ok_or_else(|| WRITE_FAILED.to_owned())?;

    let target_profile = profiles_node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("Profile"))
        .find(|n| {
            child_text(*n, "Title")
                .map(|title| title.eq_ignore_ascii_case(profile_title))
                .unwrap_or_else(|| profile_title.eq_ignore_ascii_case("Default"))
        })
        .ok_or_else(|| WRITE_FAILED.to_owned())?;

    let escaped = xml_escape(value);
    if let Some(existing) = target_profile
        .children()
        .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case(tag))
    {
        let range = existing.range();
        let actual_tag = existing.tag_name().name();
        let mut updated = String::with_capacity(source.len() + escaped.len() + 16);
        updated.push_str(&source[..range.start]);
        updated.push('<');
        updated.push_str(actual_tag);
        updated.push('>');
        updated.push_str(&escaped);
        updated.push_str("</");
        updated.push_str(actual_tag);
        updated.push('>');
        updated.push_str(&source[range.end..]);
        return Ok(updated);
    }

    // Insert before </Profile> preserving line endings and approximate indentation.
    let profile_range = target_profile.range();
    let slice = &source[profile_range.clone()];
    let close_rel = slice.rfind("</").ok_or_else(|| WRITE_FAILED.to_owned())?;
    let insert_at = profile_range.start + close_rel;
    let nl = newline_of(source);
    let mut updated = String::with_capacity(source.len() + tag.len() * 2 + escaped.len() + 24);
    updated.push_str(&source[..insert_at]);
    updated.push_str("  <");
    updated.push_str(tag);
    updated.push('>');
    updated.push_str(&escaped);
    updated.push_str("</");
    updated.push_str(tag);
    updated.push('>');
    updated.push_str(nl);
    updated.push_str("    ");
    updated.push_str(&source[insert_at..]);
    Ok(updated)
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
        .find(|p| p.title.eq_ignore_ascii_case("Default"))
        .or_else(|| profiles.first())
        .map(|p| p.title.clone())
        .unwrap_or_else(|| "Default".to_owned())
}

pub(crate) fn parse_hotkey(spec: &str) -> Option<ParsedHotkey> {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut win = false;
    let mut vk: Option<u16> = None;

    for raw in spec.split('+').map(str::trim).filter(|part| !part.is_empty()) {
        let lower = raw.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" | "menu" => alt = true,
            "shift" => shift = true,
            "win" | "windows" | "super" => win = true,
            _ => {
                vk = parse_vk(&lower);
            }
        }
    }

    Some(ParsedHotkey { ctrl, alt, shift, win, vk: vk? })
}

fn parse_vk(token: &str) -> Option<u16> {
    if token.len() == 1 {
        let ch = token.as_bytes()[0];
        if ch.is_ascii_lowercase() {
            return Some((ch - b'a' + b'A') as u16);
        }
        if ch.is_ascii_digit() {
            return Some(ch as u16);
        }
    }
    if let Some(num) = token.strip_prefix('f').and_then(|rest| rest.parse::<u16>().ok()) {
        if (1..=24).contains(&num) {
            return Some(0x70 + (num - 1)); // VK_F1..VK_F24
        }
    }
    match token {
        "space" => Some(0x20),
        "tab" => Some(0x09),
        "enter" | "return" => Some(0x0D),
        "escape" | "esc" => Some(0x1B),
        "insert" | "ins" => Some(0x2D),
        "delete" | "del" => Some(0x2E),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" | "pgup" => Some(0x21),
        "pagedown" | "pgdn" => Some(0x22),
        "up" => Some(0x26),
        "down" => Some(0x28),
        "left" => Some(0x25),
        "right" => Some(0x27),
        "pause" => Some(0x13),
        "scroll" | "scrolllock" => Some(0x91),
        "numpad0" | "num0" => Some(0x60),
        "numpad1" | "num1" => Some(0x61),
        "numpad2" | "num2" => Some(0x62),
        "numpad3" | "num3" => Some(0x63),
        "numpad4" | "num4" => Some(0x64),
        "numpad5" | "num5" => Some(0x65),
        "numpad6" | "num6" => Some(0x66),
        "numpad7" | "num7" => Some(0x67),
        "numpad8" | "num8" => Some(0x68),
        "numpad9" | "num9" => Some(0x69),
        "multiply" => Some(0x6A),
        "add" => Some(0x6B),
        "subtract" => Some(0x6D),
        "decimal" => Some(0x6E),
        "divide" => Some(0x6F),
        _ => None,
    }
}

fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
    let parent = path.parent().ok_or_else(|| WRITE_FAILED.to_owned())?;
    fs::create_dir_all(parent).map_err(|_| WRITE_FAILED.to_owned())?;
    let temp = parent.join("Settings.xml.aster.tmp");
    fs::write(&temp, contents).map_err(|_| WRITE_FAILED.to_owned())?;
    if fs::rename(&temp, path).is_err() {
        fs::copy(&temp, path).map_err(|_| WRITE_FAILED.to_owned())?;
        let _ = fs::remove_file(&temp);
    }
    Ok(())
}

fn default_settings_xml() -> String {
    [
        r#"<?xml version="1.0" encoding="utf-8"?>"#,
        r#"<Settings>"#,
        r#"  <Hotkey>Ctrl+Alt+S</Hotkey>"#,
        r#"  <StartMinimized>true</StartMinimized>"#,
        r#"  <GameProfiles>"#,
        r#"    <Profile>"#,
        r#"      <Title>Default</Title>"#,
        r#"      <AutoScale>false</AutoScale>"#,
        r#"      <AutoScaleDelay>5</AutoScaleDelay>"#,
        r#"      <FrameGeneration>Off</FrameGeneration>"#,
        r#"      <LSFGMode>X2</LSFGMode>"#,
        r#"      <LSFGMultiplier>2</LSFGMultiplier>"#,
        r#"      <LSFGTarget>120</LSFGTarget>"#,
        r#"      <LSFGFlowScale>100</LSFGFlowScale>"#,
        r#"      <LSFGPerformance>false</LSFGPerformance>"#,
        r#"      <ScalingType>Off</ScalingType>"#,
        r#"      <ScaleFactor>1</ScaleFactor>"#,
        r#"      <Sharpness>0</Sharpness>"#,
        r#"      <DrawFps>false</DrawFps>"#,
        r#"      <SyncMode>Default</SyncMode>"#,
        r#"      <CaptureApi>DXGI</CaptureApi>"#,
        r#"    </Profile>"#,
        r#"  </GameProfiles>"#,
        r#"</Settings>"#,
        "",
    ]
    .join("\r\n")
}

fn read_status_sync(
    active_game_title: Option<&str>,
    active_game_dir: Option<&str>,
) -> Status {
    let exe = platform::find_executable();
    let config = platform::find_config_path();
    let installed = exe.is_some() || config.as_ref().is_some_and(|p| p.is_file());
    if !installed {
        return Status::default();
    }

    let parsed = config
        .as_ref()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|source| parse_settings_xml(&source).ok())
        .unwrap_or_else(|| ParsedSettings {
            hotkey: "Ctrl+Alt+S".to_owned(),
            profiles: vec![ProfileSummary::default()],
        });

    let runtime = platform::inspect_runtime();
    let active_profile = choose_active_profile(&parsed.profiles, active_game_title, active_game_dir);

    Status {
        installed: true,
        running: runtime.running,
        scaling_active: runtime.scaling_active,
        elevated_mismatch: runtime.elevated_mismatch,
        hotkey: parsed.hotkey,
        executable_path: exe.map(|p| p.to_string_lossy().into_owned()),
        config_path: config.map(|p| p.to_string_lossy().into_owned()),
        active_profile,
        profiles: parsed.profiles,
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
pub(crate) async fn lossless_scaling_set(
    profile: String,
    field: String,
    value: SettingValue,
) -> Result<Status, String> {
    let (tag, xml_value) = canonical_tag_and_value(&field, &value).map_err(str::to_owned)?;
    tauri::async_runtime::spawn_blocking(move || {
        let exe = platform::find_executable();
        let config = platform::find_config_path().ok_or_else(|| UNAVAILABLE.to_owned())?;
        if exe.is_none() && !config.is_file() {
            return Err(UNAVAILABLE.to_owned());
        }

        let runtime_before = platform::inspect_runtime();
        if runtime_before.running && runtime_before.elevated_mismatch {
            return Err(ELEVATED_BLOCK.to_owned());
        }

        // Lossless Scaling keeps settings in memory and overwrites Settings.xml on exit.
        // Stop it cleanly before editing, then relaunch minimized if it was running.
        let should_relaunch = runtime_before.running && exe.is_some();
        if runtime_before.running {
            platform::close_gracefully()?;
        }

        let source = if config.is_file() {
            fs::read_to_string(&config).map_err(|_| WRITE_FAILED.to_owned())?
        } else {
            default_settings_xml()
        };
        let target = if profile.trim().is_empty() { "Default" } else { profile.trim() };
        let updated = update_profile_xml(&source, target, tag, &xml_value)?;
        write_atomic(&config, &updated)?;

        if should_relaunch {
            if let Some(path) = exe.as_deref() {
                let _ = platform::launch_minimized(path);
            }
        }

        Ok(read_status_sync(Some(target), None))
    })
    .await
    .map_err(|_| WRITE_FAILED.to_owned())?
}

#[tauri::command]
pub(crate) async fn lossless_scaling_launch() -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let exe = platform::find_executable().ok_or_else(|| UNAVAILABLE.to_owned())?;
        let runtime = platform::inspect_runtime();
        if !runtime.running {
            platform::launch_minimized(&exe)?;
            std::thread::sleep(std::time::Duration::from_millis(450));
        }
        Ok(read_status_sync(None, None))
    })
    .await
    .map_err(|_| LAUNCH_FAILED.to_owned())?
}

#[tauri::command]
pub(crate) async fn lossless_scaling_close() -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let runtime = platform::inspect_runtime();
        if runtime.running {
            if runtime.elevated_mismatch {
                return Err(ELEVATED_BLOCK.to_owned());
            }
            platform::close_gracefully()?;
        }
        Ok(read_status_sync(None, None))
    })
    .await
    .map_err(|_| UNAVAILABLE.to_owned())?
}

#[tauri::command]
pub(crate) async fn lossless_scaling_toggle(delay_ms: Option<u64>) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let exe = platform::find_executable();
        let status = read_status_sync(None, None);
        if !status.installed {
            return Err(UNAVAILABLE.to_owned());
        }
        if status.running && status.elevated_mismatch {
            return Err(ELEVATED_BLOCK.to_owned());
        }

        let mut wait_ms = delay_ms.unwrap_or(240).min(2000);
        if !status.running {
            let path = exe.as_deref().ok_or_else(|| LAUNCH_FAILED.to_owned())?;
            platform::launch_minimized(path)?;
            wait_ms = wait_ms.max(950);
        }

        if wait_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(wait_ms));
        }

        let hotkey = parse_hotkey(&status.hotkey)
            .or_else(|| parse_hotkey("Ctrl+Alt+S"))
            .ok_or_else(|| TOGGLE_FAILED.to_owned())?;
        platform::send_hotkey(&hotkey)?;

        std::thread::sleep(std::time::Duration::from_millis(220));
        Ok(read_status_sync(None, None))
    })
    .await
    .map_err(|_| TOGGLE_FAILED.to_owned())?
}

#[derive(Default)]
struct RuntimeState {
    running: bool,
    scaling_active: bool,
    elevated_mismatch: bool,
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub(super) fn find_executable() -> Option<PathBuf> {
        std::env::var_os("ASTER_LOSSLESS_SCALING_EXE")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
    }

    pub(super) fn find_config_path() -> Option<PathBuf> {
        std::env::var_os("ASTER_LOSSLESS_SCALING_CONFIG").map(PathBuf::from)
    }

    pub(super) fn inspect_runtime() -> RuntimeState {
        RuntimeState::default()
    }

    pub(super) fn launch_minimized(_: &Path) -> Result<(), String> {
        Err(LAUNCH_FAILED.to_owned())
    }

    pub(super) fn close_gracefully() -> Result<(), String> {
        Ok(())
    }

    pub(super) fn send_hotkey(_: &ParsedHotkey) -> Result<(), String> {
        Err(TOGGLE_FAILED.to_owned())
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::OsString;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use std::ptr::null_mut;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, BOOL, ERROR_ACCESS_DENIED, HANDLE, HWND, INVALID_HANDLE_VALUE,
        LPARAM, RECT,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL,
        VK_LWIN, VK_MENU, VK_SHIFT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
        IsWindowVisible, PostMessageW, GWL_STYLE, WM_CLOSE, WS_CAPTION,
    };

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    pub(super) fn find_executable() -> Option<PathBuf> {
        if let Some(dir) = crate::library::steam::app_install_dir(STEAM_APP_ID) {
            let candidate = dir.join("LosslessScaling.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(base) = std::env::var_os(env_key) {
                let base = PathBuf::from(base);
                for rel in [
                    "Steam\\steamapps\\common\\Lossless Scaling\\LosslessScaling.exe",
                    "Lossless Scaling\\LosslessScaling.exe",
                ] {
                    let candidate = base.join(rel);
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
        None
    }

    pub(super) fn find_config_path() -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|dir| dir.join("Lossless Scaling").join("Settings.xml"))
    }

    fn process_ids() -> Vec<u32> {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return Vec::new();
        }
        let _guard = OwnedHandle(snapshot);
        let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut out = Vec::new();
        let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) };
        while ok != 0 {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let name = OsString::from_wide(&entry.szExeFile[..len]).to_string_lossy().to_ascii_lowercase();
            if name == "losslessscaling.exe" {
                out.push(entry.th32ProcessID);
            }
            ok = unsafe { Process32NextW(snapshot, &mut entry) };
        }
        out
    }

    fn token_is_elevated(process: HANDLE) -> Option<bool> {
        let mut token: HANDLE = null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        let _guard = OwnedHandle(token);
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned = 0u32;
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                (&mut elevation as *mut TOKEN_ELEVATION).cast(),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned,
            )
        };
        (ok != 0).then_some(elevation.TokenIsElevated != 0)
    }

    fn has_elevation_mismatch(pids: &[u32]) -> bool {
        let self_elevated = token_is_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false);
        if self_elevated {
            return false;
        }
        for &pid in pids {
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if handle.is_null() {
                if unsafe { GetLastError() } == ERROR_ACCESS_DENIED {
                    return true;
                }
                continue;
            }
            let _guard = OwnedHandle(handle);
            if token_is_elevated(handle) == Some(true) {
                return true;
            }
        }
        false
    }

    struct EnumScan<'a> {
        pids: &'a [u32],
        scaling_active: bool,
        windows: Vec<HWND>,
    }

    unsafe extern "system" fn inspect_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam as *mut EnumScan<'_>);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if !state.pids.contains(&pid) {
            return 1;
        }
        state.windows.push(hwnd);
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let mut rect: RECT = zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return 1;
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if width < 320 || height < 200 {
            return 1;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let has_caption = (style & WS_CAPTION) == WS_CAPTION;
        let mut title_buf = [0u16; 128];
        let title_len = GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32);
        let title = if title_len > 0 {
            String::from_utf16_lossy(&title_buf[..title_len as usize]).to_ascii_lowercase()
        } else {
            String::new()
        };
        // The scaling viewport is a borderless visible window without the main app caption.
        if !has_caption && !title.contains("lossless scaling") {
            state.scaling_active = true;
        }
        1
    }

    pub(super) fn inspect_runtime() -> RuntimeState {
        let pids = process_ids();
        if pids.is_empty() {
            return RuntimeState::default();
        }
        let elevated_mismatch = has_elevation_mismatch(&pids);
        let mut scan = EnumScan {
            pids: &pids,
            scaling_active: false,
            windows: Vec::new(),
        };
        unsafe { EnumWindows(Some(inspect_window), (&mut scan as *mut EnumScan<'_>) as LPARAM) };
        RuntimeState {
            running: true,
            scaling_active: scan.scaling_active,
            elevated_mismatch,
        }
    }

    pub(super) fn launch_minimized(exe: &Path) -> Result<(), String> {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        let mut cmd = Command::new(exe);
        if let Some(parent) = exe.parent() {
            cmd.current_dir(parent);
        }
        cmd.creation_flags(DETACHED_PROCESS)
            .spawn()
            .map(|_| ())
            .map_err(|_| LAUNCH_FAILED.to_owned())
    }

    pub(super) fn close_gracefully() -> Result<(), String> {
        let pids = process_ids();
        if pids.is_empty() {
            return Ok(());
        }
        let mut scan = EnumScan {
            pids: &pids,
            scaling_active: false,
            windows: Vec::new(),
        };
        unsafe { EnumWindows(Some(inspect_window), (&mut scan as *mut EnumScan<'_>) as LPARAM) };
        for hwnd in scan.windows {
            unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        }
        let deadline = Instant::now() + Duration::from_millis(2500);
        while Instant::now() < deadline {
            if process_ids().is_empty() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        if process_ids().is_empty() {
            Ok(())
        } else {
            Err(WRITE_FAILED.to_owned())
        }
    }

    fn key_input(vk: u16, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    pub(super) fn send_hotkey(hotkey: &ParsedHotkey) -> Result<(), String> {
        let mut mods = Vec::with_capacity(4);
        if hotkey.ctrl { mods.push(VK_CONTROL); }
        if hotkey.alt { mods.push(VK_MENU); }
        if hotkey.shift { mods.push(VK_SHIFT); }
        if hotkey.win { mods.push(VK_LWIN); }

        let mut inputs = Vec::with_capacity(mods.len() * 2 + 2);
        for &m in &mods {
            inputs.push(key_input(m, false));
        }
        inputs.push(key_input(hotkey.vk, false));
        inputs.push(key_input(hotkey.vk, true));
        for &m in mods.iter().rev() {
            inputs.push(key_input(m, true));
        }

        let sent = unsafe {
            SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32)
        };
        if sent as usize == inputs.len() {
            Ok(())
        } else {
            Err(TOGGLE_FAILED.to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Settings xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <!-- Keep user comments intact -->
  <Hotkey>Ctrl+Alt+S</Hotkey>
  <StartMinimized>true</StartMinimized>
  <GameProfiles>
    <Profile>
      <Title>Default</Title>
      <Path />
      <AutoScale>false</AutoScale>
      <AutoScaleDelay>5</AutoScaleDelay>
      <FrameGeneration>LSFG3</FrameGeneration>
      <LSFGMode>Fixed</LSFGMode>
      <LSFGMultiplier>2</LSFGMultiplier>
      <LSFGTarget>120</LSFGTarget>
      <LSFGFlowScale>80</LSFGFlowScale>
      <LSFGPerformance>true</LSFGPerformance>
      <ScalingType>LS1</ScalingType>
      <Sharpness>3</Sharpness>
      <DrawFps>true</DrawFps>
      <SyncMode>AllowTearing</SyncMode>
      <CaptureApi>DXGI</CaptureApi>
      <CustomUnknownFlag>keep-me</CustomUnknownFlag>
    </Profile>
    <Profile>
      <Title>Elden Ring</Title>
      <Path>C:\Games\EldenRing\eldenring.exe</Path>
      <FrameGeneration>LSFG3</FrameGeneration>
      <LSFGMode>X3</LSFGMode>
      <ScalingType>Off</ScalingType>
      <DrawFps>false</DrawFps>
    </Profile>
  </GameProfiles>
</Settings>
"#;

    #[test]
    fn parses_profiles_and_hotkey() {
        let parsed = parse_settings_xml(SAMPLE_XML).expect("parse sample xml");
        assert_eq!(parsed.hotkey, "Ctrl+Alt+S");
        assert_eq!(parsed.profiles.len(), 2);
        let def = &parsed.profiles[0];
        assert_eq!(def.title, "Default");
        assert_eq!(def.frame_generation, "LSFG3");
        assert_eq!(def.lsfg_mode, "Fixed");
        assert_eq!(def.lsfg_multiplier, 2);
        assert_eq!(def.lsfg_flow_scale, 80);
        assert!(def.lsfg_performance);
        assert_eq!(def.scaling_type, "LS1");
        assert!(def.draw_fps);
        assert_eq!(def.sync_mode, "AllowTearing");
        assert_eq!(def.capture_api, "DXGI");
    }

    #[test]
    fn updates_single_profile_without_disturbing_siblings_or_unknown_tags() {
        let updated = update_profile_xml(SAMPLE_XML, "Default", "LSFGMode", "Adaptive").unwrap();
        assert!(updated.contains("<!-- Keep user comments intact -->"));
        assert!(updated.contains("<CustomUnknownFlag>keep-me</CustomUnknownFlag>"));
        let parsed = parse_settings_xml(&updated).unwrap();
        assert_eq!(parsed.profiles[0].lsfg_mode, "Adaptive");
        assert_eq!(parsed.profiles[1].lsfg_mode, "X3");
    }

    #[test]
    fn inserts_missing_tag_into_existing_profile() {
        let updated = update_profile_xml(SAMPLE_XML, "Elden Ring", "AutoScale", "true").unwrap();
        let parsed = parse_settings_xml(&updated).unwrap();
        assert!(!parsed.profiles[0].auto_scale);
        assert!(parsed.profiles[1].auto_scale);
    }

    #[test]
    fn parses_hotkeys() {
        assert_eq!(
            parse_hotkey("Ctrl+Alt+S"),
            Some(ParsedHotkey { ctrl: true, alt: true, shift: false, win: false, vk: b'S' as u16 })
        );
        assert_eq!(
            parse_hotkey("Ctrl+Shift+F10"),
            Some(ParsedHotkey { ctrl: true, alt: false, shift: true, win: false, vk: 0x79 })
        );
    }

    #[test]
    fn selects_matching_game_profile_by_path_or_title() {
        let parsed = parse_settings_xml(SAMPLE_XML).unwrap();
        assert_eq!(
            choose_active_profile(&parsed.profiles, Some("Elden Ring"), None),
            "Elden Ring"
        );
        assert_eq!(
            choose_active_profile(&parsed.profiles, None, Some(r"C:\Games\EldenRing")),
            "Elden Ring"
        );
        assert_eq!(
            choose_active_profile(&parsed.profiles, Some("Unknown Game"), None),
            "Default"
        );
    }
}
