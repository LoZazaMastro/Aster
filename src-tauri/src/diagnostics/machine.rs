//! What the machine looks like: taken whole for a report, and in small samples written to the log
//! when a game starts, a controller comes or goes, or something fails. A sample is taken because
//! something happened, on a thread of its own, never on a timer.

use super::stream::{self, Area};
use serde_json::{json, Value};

/// Software that changes how games, pads and windows behave. Only these, the programs Aster
/// starts and a launched game's own processes are ever named in the log or a report.
const SOFTWARE: &[(&str, &str)] = &[
    ("aster.exe", "aster"), ("msedgewebview2.exe", "aster"), ("explorer.exe", "shell"), ("dwm.exe", "shell"),
    ("steam.exe", "launcher"), ("steamwebhelper.exe", "launcher"), ("steamservice.exe", "launcher"),
    ("epicgameslauncher.exe", "launcher"), ("epicwebhelper.exe", "launcher"), ("galaxyclient.exe", "launcher"),
    ("galaxyclient helper.exe", "launcher"), ("galaxyclientservice.exe", "launcher"), ("eadesktop.exe", "launcher"),
    ("ealauncher.exe", "launcher"), ("eabackgroundservice.exe", "launcher"), ("ubisoftconnect.exe", "launcher"),
    ("upc.exe", "launcher"), ("uplaywebcore.exe", "launcher"), ("battle.net.exe", "launcher"), ("itch.exe", "launcher"),
    ("xboxpcapp.exe", "launcher"), ("xboxpcappce.exe", "launcher"), ("gamingservices.exe", "launcher"),
    ("gamingservicesnet.exe", "launcher"), ("amazon games.exe", "launcher"), ("rockstarservice.exe", "launcher"),
    ("socialclubhelper.exe", "launcher"), ("playnite.desktopapp.exe", "launcher"), ("playnite.fullscreenapp.exe", "launcher"),
    ("heroic.exe", "launcher"), ("gogdl.exe", "launcher"), ("legendary.exe", "launcher"),
    ("gameoverlayui.exe", "overlay"), ("gameoverlayui64.exe", "overlay"), ("gamebar.exe", "overlay"),
    ("gamebarftserver.exe", "overlay"), ("gamebarpresencewriter.exe", "overlay"), ("xboxgamebarwidgets.exe", "overlay"),
    ("nvidia overlay.exe", "overlay"), ("nvidia app.exe", "overlay"), ("nvidia share.exe", "overlay"),
    ("nvcontainer.exe", "overlay"), ("radeonsoftware.exe", "overlay"), ("amdrsserv.exe", "overlay"),
    ("rtss.exe", "overlay"), ("rtsshooksloader64.exe", "overlay"), ("msiafterburner.exe", "overlay"),
    ("discord.exe", "overlay"), ("overwolf.exe", "overlay"), ("medal.exe", "overlay"), ("presentmon.exe", "overlay"),
    ("obs64.exe", "capture"), ("obs32.exe", "capture"), ("sunshine.exe", "capture"), ("apollo.exe", "capture"),
    ("moonlight.exe", "capture"), ("parsecd.exe", "capture"), ("streaming_client.exe", "capture"),
    ("ds4windows.exe", "input"), ("dsx.exe", "input"), ("dualsensex.exe", "input"), ("rewasd.exe", "input"),
    ("rewasdagent.exe", "input"), ("joytokey.exe", "input"), ("antimicrox.exe", "input"), ("x360ce.exe", "input"),
    ("betterjoy.exe", "input"), ("betterjoyforcemu.exe", "input"), ("inputmapper.exe", "input"),
    ("hidhideclient.exe", "input"), ("xoutput.exe", "input"), ("glosc.exe", "input"), ("glossitarget.exe", "input"),
    ("handheldcompanion.exe", "input"), ("armourycrate.exe", "input"), ("armourycrate.service.exe", "input"),
    ("armourysocketserver.exe", "input"), ("legionspace.exe", "input"), ("msi center m.exe", "input"),
    ("losslessscaling.exe", "display"), ("borderlessgaming.exe", "display"), ("magpie.exe", "display"),
    ("skif.exe", "display"), ("specialk.exe", "display"), ("displayfusion.exe", "display"),
    ("easyanticheat.exe", "anti-cheat"), ("easyanticheat_eos.exe", "anti-cheat"), ("beservice.exe", "anti-cheat"),
    ("vgc.exe", "anti-cheat"), ("vgtray.exe", "anti-cheat"), ("faceit.exe", "anti-cheat"),
    ("eaanticheat.gameservice.exe", "anti-cheat"),
];

/// Drivers and services behind virtual pads, hidden pads and anti-cheat, by their service name.
const SERVICES: &[&str] = &["ViGEmBus", "HidHide", "ScpVBus", "vjoy", "nefconw", "xusb22", "xinputhid", "dsx",
    "reWASD", "EasyAntiCheat", "EasyAntiCheat_EOS", "BEService", "vgc", "vgk", "FACEIT", "GamingServices",
    "Steam Client Service", "RTSS", "AsusCertService"];

/// The kind of gaming software an image name (lower case, with `.exe`) belongs to.
pub(super) fn relevant(image: &str) -> Option<&'static str> {
    SOFTWARE.iter().find(|(name, _)| *name == image).map(|(_, kind)| *kind)
        .or_else(|| super::crashes::known_process(image).map(|_| "game-software"))
}

struct Process {
    pid: u32,
    parent: Option<u32>,
    name: String,
    exe: Option<std::path::PathBuf>,
    memory: u64,
}

fn processes() -> Vec<Process> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true,
        ProcessRefreshKind::nothing().with_memory().with_exe(UpdateKind::OnlyIfNotSet));
    system.processes().values().map(|process| Process {
        pid: process.pid().as_u32(),
        parent: process.parent().map(|pid| pid.as_u32()),
        name: process.name().to_string_lossy().into_owned(),
        exe: process.exe().map(std::path::Path::to_path_buf),
        memory: process.memory(),
    }).collect()
}

/// A game's process with what started it and what it started. Stops at Aster and at Windows'
/// own processes: what sits above them is not the game's.
fn tree(list: &[Process], pid: u32) -> Vec<u32> {
    const ROOTS: [&str; 8] = ["aster.exe", "explorer.exe", "services.exe", "svchost.exe", "wininit.exe",
        "winlogon.exe", "sihost.exe", "system"];
    let find = |pid: u32| list.iter().find(|process| process.pid == pid);
    let mut above = Vec::new();
    let mut at = find(pid).and_then(|process| process.parent);
    while let Some(process) = at.and_then(find) {
        if above.len() >= 5 || above.contains(&process.pid) || process.pid == pid
            || ROOTS.contains(&process.name.to_ascii_lowercase().as_str()) { break; }
        above.push(process.pid);
        at = process.parent;
    }
    above.reverse();
    let mut pids = above;
    pids.push(pid);
    let mut next = pids.len() - 1;
    while next < pids.len() && pids.len() < 40 {
        let parent = pids[next];
        for process in list.iter().filter(|process| process.parent == Some(parent)) {
            if !pids.contains(&process.pid) && pids.len() < 40 { pids.push(process.pid); }
        }
        next += 1;
    }
    pids
}

fn names(list: &[Process], pids: &[u32]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for pid in pids {
        if let Some(process) = list.iter().find(|process| process.pid == *pid) {
            if !names.iter().any(|name| name.eq_ignore_ascii_case(&process.name)) { names.push(process.name.clone()); }
        }
    }
    names
}

/// The gaming software running now, and every process of `game` when there is one.
fn running(list: &[Process], game: &[u32]) -> Vec<Value> {
    let mut rows: std::collections::BTreeMap<String, (&'static str, u32, u64, Option<String>)> = Default::default();
    for process in list {
        let lower = process.name.to_ascii_lowercase();
        let kind = if game.contains(&process.pid) { Some("game") } else { relevant(&lower) };
        let Some(kind) = kind else { continue };
        let row = rows.entry(lower).or_insert((kind, 0, 0, None));
        if kind == "game" { row.0 = kind; }
        row.1 += 1;
        row.2 += process.memory;
        if row.3.is_none() { row.3 = process.exe.as_deref().and_then(file_version); }
    }
    rows.into_iter().map(|(image, (kind, count, bytes, version))|
        json!({"image": image, "kind": kind, "count": count, "workingSetMiB": bytes >> 20, "version": version})).collect()
}

/// `steam.exe@9.1.2.3 x4, gamebar.exe`: the same list on one line of the log.
fn running_line(rows: &[Value]) -> String {
    let mut line = String::new();
    for row in rows {
        let mut item = row["image"].as_str().unwrap_or_default().to_owned();
        if matches!(item.as_str(), "explorer.exe" | "dwm.exe" | "msedgewebview2.exe" | "aster.exe") { continue; }
        if let Some(version) = row["version"].as_str() { item = format!("{item}@{version}"); }
        if row["count"].as_u64().unwrap_or(1) > 1 { item = format!("{item} x{}", row["count"]); }
        if line.len() + item.len() > 900 { line.push_str(", …"); break; }
        if !line.is_empty() { line.push_str(", "); }
        line.push_str(&item);
    }
    if line.is_empty() { "none".to_owned() } else { line }
}

#[cfg(windows)]
fn file_version(path: &std::path::Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut ignored = 0;
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), &mut ignored);
        if size == 0 || size > 1024 * 1024 { return None; }
        let mut block = vec![0u32; (size as usize).div_ceil(4)];
        if GetFileVersionInfoW(path.as_ptr(), 0, size, block.as_mut_ptr().cast()) == 0 { return None; }
        let mut query = std::ptr::null_mut();
        let mut bytes = 0;
        if VerQueryValueW(block.as_ptr().cast(), [92u16, 0].as_ptr(), &mut query, &mut bytes) == 0
            || query.is_null() || (bytes as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>() { return None; }
        let version = std::ptr::read_unaligned(query.cast::<VS_FIXEDFILEINFO>());
        if version.dwSignature != 0xFE_EF_04_BD { return None; }
        let (ms, ls) = (version.dwFileVersionMS, version.dwFileVersionLS);
        if ms == 0 && ls == 0 { return None; }
        Some(format!("{}.{}.{}.{}", ms >> 16, ms & 0xffff, ls >> 16, ls & 0xffff))
    }
}
#[cfg(not(windows))]
fn file_version(_: &std::path::Path) -> Option<String> { None }

fn pad_model(vendor: u32, product: u32) -> Option<&'static str> {
    Some(match (vendor, product) {
        (0x054C, 0x0CE6) => "DualSense",
        (0x054C, 0x0DF2) => "DualSense Edge",
        (0x054C, 0x05C4 | 0x09CC | 0x0BA0) => "DualShock 4",
        (0x054C, 0x0268) => "DualShock 3",
        (0x045E, 0x028E) => "Xbox 360 pad (also what virtual pads show)",
        (0x045E, 0x028F | 0x0291 | 0x0719) => "Xbox 360 wireless receiver",
        (0x045E, 0x02FE | 0x02FF) => "Xbox wireless adapter or XInput pad",
        (0x045E, _) => "Xbox pad",
        (0x057E, 0x2009) => "Switch Pro",
        (0x057E, 0x2069) => "Switch 2 Pro",
        (0x057E, 0x2006 | 0x2007) => "Joy-Con",
        (0x28DE, 0x11FF) => "Steam Input virtual pad",
        (0x28DE, 0x1205) => "Steam Deck controls",
        (0x28DE, _) => "Steam Controller",
        (0x2DC8, _) => "8BitDo",
        (0x0B05, _) => "ASUS handheld controls",
        (0x17EF, _) => "Lenovo handheld controls",
        _ => return None,
    })
}

/// Where a pad hangs from, read off the devices above it. Their ids hold serial numbers and
/// Bluetooth addresses, so only the first word of each is ever looked at.
fn bus_of(chain: &[(String, String)], path: &str) -> &'static str {
    let starts = |word: &str| chain.iter().any(|(instance, _)| instance.to_ascii_uppercase().starts_with(word));
    let path = path.to_ascii_lowercase();
    if starts("BTHLEDEVICE\\") || starts("BTHLE\\") || path.contains("{00001812-0000-1000-8000-00805f9b34fb}") { "bluetooth-le" }
    else if starts("BTHENUM\\") || path.contains("{00001124-0000-1000-8000-00805f9b34fb}") { "bluetooth" }
    else if starts("USB\\") { "usb" }
    else if starts("ROOT\\") || starts("SWD\\") { "software" }
    else { "unknown" }
}

/// Every HID game controller Windows lists: the ids, how it is attached, whether XInput carries
/// it, whether a program made it, and the drivers under it. A receiver shows as `usb`.
#[cfg(windows)]
fn hid_pads() -> Vec<Value> {
    use windows_sys::Win32::UI::Input::{GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST,
        RIDI_DEVICEINFO, RIDI_DEVICENAME, RID_DEVICE_INFO, RIM_TYPEHID};
    let size = std::mem::size_of::<RAWINPUTDEVICELIST>() as u32;
    let mut count = 0;
    let mut pads: Vec<Value> = Vec::new();
    unsafe {
        if GetRawInputDeviceList(std::ptr::null_mut(), &mut count, size) == u32::MAX || count == 0 { return pads; }
        let mut devices = vec![RAWINPUTDEVICELIST::default(); count as usize];
        let found = GetRawInputDeviceList(devices.as_mut_ptr(), &mut count, size);
        if found == u32::MAX { return pads; }
        for device in devices.iter().take(found as usize).filter(|device| device.dwType == RIM_TYPEHID) {
            let mut bytes = std::mem::size_of::<RID_DEVICE_INFO>() as u32;
            let mut info = RID_DEVICE_INFO { cbSize: bytes, ..Default::default() };
            if GetRawInputDeviceInfoW(device.hDevice, RIDI_DEVICEINFO, (&mut info as *mut RID_DEVICE_INFO).cast(), &mut bytes) == u32::MAX { continue; }
            let hid = info.Anonymous.hid;
            // Joysticks and gamepads only: a pad also lists its touchpad, audio and keyboard parts.
            if hid.usUsagePage != 1 || !matches!(hid.usUsage, 4 | 5) { continue; }
            let mut name = [0u16; 512];
            let mut units = name.len() as u32;
            let copied = GetRawInputDeviceInfoW(device.hDevice, RIDI_DEVICENAME, name.as_mut_ptr().cast(), &mut units);
            let path = if copied == u32::MAX { String::new() } else {
                String::from_utf16_lossy(name.split(|unit| *unit == 0).next().unwrap_or_default())
            };
            let chain = crate::setup_pad::device_chain(&path);
            let steam = (hid.dwVendorId, hid.dwProductId) == (0x28DE, 0x11FF);
            let mut drivers: Vec<&str> = Vec::new();
            for (_, service) in &chain {
                if !service.is_empty() && !drivers.contains(&service.as_str()) && drivers.len() < 5
                    && service.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')) {
                    drivers.push(service);
                }
            }
            let pad = json!({
                "vendor": format!("{:04X}", hid.dwVendorId), "product": format!("{:04X}", hid.dwProductId),
                "model": pad_model(hid.dwVendorId, hid.dwProductId),
                "usage": if hid.usUsage == 5 { "gamepad" } else { "joystick" },
                "bus": bus_of(&chain, &path),
                "xinput": path.to_ascii_uppercase().contains("&IG_"),
                "virtual": steam || crate::setup_pad::virtual_device(&chain),
                "drivers": drivers,
            });
            if !pads.contains(&pad) && pads.len() < 16 { pads.push(pad); }
        }
    }
    pads
}
#[cfg(not(windows))]
fn hid_pads() -> Vec<Value> { Vec::new() }

/// The four XInput slots, as a game that only speaks XInput sees them.
#[cfg(windows)]
fn xinput_slots() -> Vec<Value> {
    use windows::Win32::UI::Input::XboxController::{XInputGetCapabilities, XINPUT_CAPABILITIES, XINPUT_FLAG};
    (0..4u32).map(|slot| {
        let mut capabilities = XINPUT_CAPABILITIES::default();
        let status = unsafe { XInputGetCapabilities(slot, XINPUT_FLAG(0), &mut capabilities) };
        if status == 0 {
            // Flags bit 2 is «wireless»; sub type 1 is a gamepad.
            json!({"slot": slot, "connected": true, "subType": format!("{:?}", capabilities.SubType),
                "flags": format!("{:?}", capabilities.Flags)})
        } else if status == windows_sys::Win32::Foundation::ERROR_DEVICE_NOT_CONNECTED {
            json!({"slot": slot, "connected": false})
        } else {
            json!({"slot": slot, "connected": null, "status": status})
        }
    }).collect()
}
#[cfg(not(windows))]
fn xinput_slots() -> Vec<Value> { Vec::new() }

/// The controllers of Settings > Devices: the name Windows shows and how each is connected.
fn named_pads() -> Value {
    match crate::devices::controllers() {
        Ok(list) => list.into_iter().take(16).map(|pad| json!({
            "name": pad.name, "vendor": format!("{:04X}", pad.vendor_id), "product": format!("{:04X}", pad.product_id),
            "kind": pad.kind, "connection": pad.connection,
        })).collect(),
        Err(_) => Value::Null,
    }
}

pub(super) fn controllers() -> Value {
    json!({"devices": named_pads(), "hid": hid_pads(), "xinput": xinput_slots()})
}

/// `054C:0CE6 DualSense bluetooth hid [HidBth]; 045E:028E … usb xinput virtual [xusb22,ViGEmBus]`
fn pads_line(pads: &[Value]) -> String {
    let mut line = String::new();
    for pad in pads {
        if !line.is_empty() { line.push_str("; "); }
        let text = |key: &str| pad[key].as_str().unwrap_or("?").to_owned();
        line.push_str(&format!("{}:{} ", text("vendor"), text("product")));
        if let Some(model) = pad["model"].as_str() { line.push_str(model); line.push(' '); }
        line.push_str(&text("bus"));
        line.push_str(if pad["xinput"] == true { " xinput" } else { " hid" });
        if pad["virtual"] == true { line.push_str(" virtual"); }
        let drivers: Vec<&str> = pad["drivers"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !drivers.is_empty() { line.push_str(&format!(" [{}]", drivers.join(","))); }
    }
    if line.is_empty() { "none".to_owned() } else { line }
}

fn slots_line(slots: &[Value]) -> String {
    slots.iter().map(|slot| match slot["connected"].as_bool() {
        Some(true) => "pad", Some(false) => "-", None => "?",
    }).collect::<Vec<_>>().join(",")
}

#[cfg(windows)]
fn machine_key(path: &str) -> Option<winreg::RegKey> {
    winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey(path).ok()
}
#[cfg(windows)]
fn user_key(path: &str) -> Option<winreg::RegKey> {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(path).ok()
}

/// Which of the known drivers and services are installed, with Windows' start type
/// (0 boot, 1 system, 2 automatic, 3 on demand, 4 disabled).
#[cfg(windows)]
pub(super) fn services() -> Value {
    SERVICES.iter().filter_map(|name| {
        let key = machine_key(&format!(r"SYSTEM\CurrentControlSet\Services\{name}"))?;
        Some(json!({"service": name, "start": key.get_value::<u32, _>("Start").ok()}))
    }).collect()
}
#[cfg(not(windows))]
pub(super) fn services() -> Value { Value::Null }

/// Windows' own switches for games, read where Settings writes them. Null: never set, so default.
#[cfg(windows)]
pub(super) fn windows_gaming() -> Value {
    let user = |path: &str, name: &str| user_key(path).and_then(|key| key.get_value::<u32, _>(name).ok());
    let scheme = machine_key(r"SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes")
        .and_then(|key| key.get_value::<String, _>("ActivePowerScheme").ok())
        .map(|id| match id.to_ascii_lowercase().as_str() {
            "381b4222-f694-41f0-9685-ff5bb260df2e" => "balanced",
            "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c" => "high-performance",
            "a1841308-3541-4fab-bc81-f71556f20b4a" => "power-saver",
            "e9a42b02-d5df-448d-aa00-03f14749eb61" => "ultimate-performance",
            _ => "custom",
        });
    let graphics = user_key(r"Software\Microsoft\DirectX\UserGpuPreferences")
        .and_then(|key| key.get_value::<String, _>("DirectXUserGlobalSettings").ok())
        .filter(|text| text.len() <= 200 && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'=' | b';')));
    json!({
        "gameMode": user(r"Software\Microsoft\GameBar", "AutoGameModeEnabled"),
        "gameBarOpensWithPad": user(r"Software\Microsoft\GameBar", "UseNexusForGameBarEnabled"),
        "gameDvr": user(r"System\GameConfigStore", "GameDVR_Enabled"),
        "appCapture": user(r"Software\Microsoft\Windows\CurrentVersion\GameDVR", "AppCaptureEnabled"),
        // 2: hardware-accelerated GPU scheduling on. 1: off.
        "gpuScheduling": machine_key(r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers")
            .and_then(|key| key.get_value::<u32, _>("HwSchMode").ok()),
        // «VRROptimizeEnable=1;SwapEffectUpgradeEnable=1;»: variable refresh and windowed optimisations.
        "graphicsDefaults": graphics,
        "powerPlan": scheme,
        "visualCppRuntime": machine_key(r"SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64")
            .and_then(|key| key.get_value::<String, _>("Version").ok()).filter(|text| text.len() <= 32),
        "steamRunning": user(r"Software\Valve\Steam\ActiveProcess", "pid").map(|pid| pid != 0),
        "steamRunningApp": user(r"Software\Valve\Steam", "RunningAppID"),
    })
}
#[cfg(not(windows))]
pub(super) fn windows_gaming() -> Value { Value::Null }

/// Each display adapter with its driver, from the registry class the drivers register in.
#[cfg(windows)]
pub(super) fn gpu_drivers() -> Value {
    let Some(class) = machine_key(r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}")
        else { return Value::Null };
    let short = |text: String| (text.len() <= 48 && text.bytes().all(|byte| byte.is_ascii_graphic() || byte == b' ')).then_some(text);
    (0..16).filter_map(|index| {
        let key = class.open_subkey(format!("{index:04}")).ok()?;
        let name: String = key.get_value("DriverDesc").ok()?;
        Some(json!({
            "name": crate::log::hardware_model(&name),
            "driverVersion": key.get_value::<String, _>("DriverVersion").ok().and_then(short),
            "driverDate": key.get_value::<String, _>("DriverDate").ok().and_then(short),
            "provider": key.get_value::<String, _>("ProviderName").ok().map(|text| crate::log::hardware_model(&text)),
        }))
    }).collect()
}
#[cfg(not(windows))]
pub(super) fn gpu_drivers() -> Value { Value::Null }

/// Every screen on the desktop: size, refresh rate, scale, which is the main one.
#[cfg(windows)]
pub(super) fn displays() -> Vec<Value> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayDevicesW, EnumDisplaySettingsW, MonitorFromPoint, DEVMODEW,
        DISPLAY_DEVICEW, DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_PRIMARY_DEVICE, ENUM_CURRENT_SETTINGS,
        MONITOR_DEFAULTTONULL};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let text = |units: &[u16]| String::from_utf16_lossy(units.split(|unit| *unit == 0).next().unwrap_or_default());
    let mut list = Vec::new();
    for index in 0..16 {
        let mut device: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        device.cb = size_of::<DISPLAY_DEVICEW>() as u32;
        if unsafe { EnumDisplayDevicesW(std::ptr::null(), index, &mut device, 0) } == 0 { break; }
        if device.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP == 0 { continue; }
        let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
        mode.dmSize = size_of::<DEVMODEW>() as u16;
        if unsafe { EnumDisplaySettingsW(device.DeviceName.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) } == 0 { continue; }
        let origin = unsafe { mode.Anonymous1.Anonymous2.dmPosition };
        let (mut dpi, mut dpi_y) = (0u32, 0u32);
        let scale = unsafe {
            // A point inside the screen, so a screen at the very edge is still the one found.
            let monitor = MonitorFromPoint(POINT { x: origin.x + 1, y: origin.y + 1 }, MONITOR_DEFAULTTONULL);
            (!monitor.is_null() && GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) >= 0 && dpi != 0)
                .then(|| dpi * 100 / 96)
        };
        list.push(json!({
            "output": text(&device.DeviceName).trim_start_matches(r"\\.\"),
            "adapter": crate::log::hardware_model(&text(&device.DeviceString)),
            "width": mode.dmPelsWidth, "height": mode.dmPelsHeight, "hz": mode.dmDisplayFrequency,
            "origin": [origin.x, origin.y], "scalePercent": scale,
            "primary": device.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0,
        }));
    }
    list
}
#[cfg(not(windows))]
pub(super) fn displays() -> Vec<Value> { Vec::new() }

/// `DISPLAY1 3840x2160@120 250% primary; DISPLAY2 1920x1080@60 100%`
fn displays_line(list: &[Value]) -> String {
    let line = list.iter().map(|screen| format!("{} {}x{}@{} {}%{}",
        screen["output"].as_str().unwrap_or("?"), screen["width"], screen["height"], screen["hz"],
        screen["scalePercent"], if screen["primary"] == true { " primary" } else { "" })).collect::<Vec<_>>().join("; ");
    if line.is_empty() { "none".to_owned() } else { line }
}

/// The names of the sound outputs and inputs, and which is the default. No device ids.
pub(super) fn audio() -> Value {
    let Ok(endpoints) = crate::audio_devices::endpoints() else { return Value::Null };
    let Ok(data) = serde_json::to_value(endpoints) else { return Value::Null };
    let list = |key: &str, current: &str| -> Vec<Value> {
        data[key].as_array().into_iter().flatten().take(24).map(|endpoint| json!({
            "name": endpoint["name"], "default": endpoint["id"].as_str().is_some_and(|id| Some(id) == data[current].as_str()),
        })).collect()
    };
    json!({
        "outputs": list("outputs", "currentOutput"), "inputs": list("inputs", "currentInput"),
        "outputChannels": data["outputChannels"], "outputChannelMask": data["outputChannelMask"],
        "spatial": data["spatial"],
    })
}

/// Everything about the machine a report carries. Blocking: workers only.
pub(super) fn snapshot() -> Value {
    let list = processes();
    json!({
        "system": super::snapshot::system(),
        "gpuDrivers": gpu_drivers(),
        "displays": displays(),
        "audio": audio(),
        "controllers": controllers(),
        "software": running(&list, &[]),
        "services": services(),
        "windowsGaming": windows_gaming(),
    })
}

enum Job {
    Started,
    Launch(String),
    Game(String, u32),
    Pads(&'static str),
    Failure,
}

fn queue() -> &'static std::sync::Mutex<std::sync::mpsc::Sender<Job>> {
    static QUEUE: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<Job>>> = std::sync::OnceLock::new();
    QUEUE.get_or_init(|| {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new().name("Aster diagnostics".into()).spawn(move || work(receiver));
        std::sync::Mutex::new(sender)
    })
}

/// Decides from a line just written to the log whether the moment deserves a sample. Runs on the
/// thread that logged: a few prefix checks, then the work goes to the diagnostics thread.
pub(super) fn note(level: &str, line: &str) {
    let mut words = line.splitn(3, ' ');
    let (Some(_), Some(_)) = (words.next(), words.next()) else { return };
    let message = words.next().unwrap_or_default().trim();
    let Some(job) = job_for(level, message) else { return };
    let _ = queue().lock().unwrap_or_else(|error| error.into_inner()).send(job);
}

fn job_for(level: &str, message: &str) -> Option<Job> {
    if message.starts_with("diag/") { return None; }
    match level {
        "INFO" => {
            if message.starts_with("--- Aster ") { return Some(Job::Started); }
            if let Some(ready) = message.strip_prefix("launch window ready ") {
                let (id, rest) = ready.split_once(" pid=")?;
                let pid = rest.split(' ').next()?.parse().ok()?;
                return Some(Job::Game(id.to_owned(), pid));
            }
            if let Some(launch) = message.strip_prefix("launch ") {
                let (id, via) = launch.split_once(" via ")?;
                return matches!(via, "Uri" | "Exe").then(|| Job::Launch(id.to_owned()));
            }
            if message.starts_with("controller: {\"event\":\"added\"") { return Some(Job::Pads("added")); }
            if message.starts_with("controller: {\"event\":\"removed\"") { return Some(Job::Pads("removed")); }
            None
        }
        "WARN" => (message.starts_with("launch ") || message.starts_with("emulation/launch ")).then_some(Job::Failure),
        "ERROR" | "PANIC" => Some(Job::Failure),
        _ => None,
    }
}

fn work(jobs: std::sync::mpsc::Receiver<Job>) {
    use std::time::{Duration, Instant};
    let mut last_failure: Option<Instant> = None;
    let mut last_pads: Option<Instant> = None;
    while let Ok(job) = jobs.recv() {
        match job {
            Job::Started => {
                // Leave the start of Aster alone: the sample is as good a little later.
                std::thread::sleep(Duration::from_secs(20));
                sample_machine("start");
                sample_pads("start");
                last_pads = Some(Instant::now());
            }
            Job::Launch(id) => {
                let list = processes();
                stream::event(Area::Diag, "running", false, &[("at", "launch".into()), ("game", id),
                    ("list", running_line(&running(&list, &[])))]);
                sample_machine("launch");
                sample_pads("launch");
                last_pads = Some(Instant::now());
            }
            Job::Game(id, pid) => {
                let list = processes();
                let pids = tree(&list, pid);
                stream::event(Area::Diag, "game", false, &[("game", id), ("pid", pid.to_string()),
                    ("tree", names(&list, &pids).join(",")), ("foreground", foreground_line()),
                    ("list", running_line(&running(&list, &pids)))]);
            }
            Job::Pads(change) => {
                if last_pads.is_some_and(|at| at.elapsed() < Duration::from_secs(2)) { continue; }
                // Windows takes a moment to list, or to drop, the device behind the change.
                std::thread::sleep(Duration::from_millis(1500));
                sample_pads(change);
                last_pads = Some(Instant::now());
            }
            Job::Failure => {
                // One failure often logs several lines: one sample speaks for all of them.
                if last_failure.is_some_and(|at| at.elapsed() < Duration::from_secs(60)) { continue; }
                last_failure = Some(Instant::now());
                let list = processes();
                stream::event(Area::Diag, "running", false, &[("at", "failure".into()),
                    ("foreground", foreground_line()), ("list", running_line(&running(&list, &[])))]);
            }
        }
    }
}

fn sample_machine(at: &str) {
    stream::event(Area::Diag, "displays", false, &[("at", at.into()), ("list", displays_line(&displays()))]);
}

fn sample_pads(at: &str) {
    let hid = hid_pads();
    let named = named_pads();
    let names: Vec<String> = named.as_array().into_iter().flatten().map(|pad| format!("{} ({})",
        pad["name"].as_str().unwrap_or("?"), pad["connection"].as_str().unwrap_or("?"))).collect();
    stream::event(Area::Diag, "pads", false, &[("at", at.into()), ("hid", pads_line(&hid)),
        ("names", if names.is_empty() { "none".into() } else { names.join("; ") }),
        ("xinput", slots_line(&xinput_slots()))]);
}

/// Who owns the window in front, in a few words: `external steam.exe borderless-fullscreen`.
fn foreground_line() -> String {
    let front = super::snapshot::foreground();
    [front["owner"].as_str(), front["process"].as_str(), front["geometry"].as_str()]
        .into_iter().flatten().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, parent: u32, name: &str) -> Process {
        Process { pid, parent: (parent != 0).then_some(parent), name: name.into(), exe: None, memory: 1 << 20 }
    }

    #[test]
    fn a_sample_names_gaming_software_and_the_game_never_the_rest() {
        let list = [process(1, 0, "explorer.exe"), process(2, 1, "Aster.exe"), process(3, 2, "steam.exe"),
            process(4, 3, "Launcher.exe"), process(5, 4, "RDR2.exe"), process(6, 5, "crashpad_handler.exe"),
            process(7, 1, "chrome.exe"), process(8, 1, "WINWORD.EXE"), process(9, 1, "GameBar.exe"),
            process(10, 1, "DS4Windows.exe"), process(11, 3, "steamwebhelper.exe"), process(12, 3, "steamwebhelper.exe")];
        let pids = tree(&list, 5);
        assert_eq!(pids, [3, 4, 5, 6]);
        assert_eq!(names(&list, &pids), ["steam.exe", "Launcher.exe", "RDR2.exe", "crashpad_handler.exe"]);
        let rows = running(&list, &pids);
        let line = running_line(&rows);
        assert_eq!(line, "crashpad_handler.exe, ds4windows.exe, gamebar.exe, launcher.exe, rdr2.exe, steam.exe, steamwebhelper.exe x2");
        let all = serde_json::to_string(&rows).unwrap();
        assert!(!all.contains("chrome") && !all.contains("winword"));
        assert!(rows.iter().any(|row| row["image"] == "rdr2.exe" && row["kind"] == "game"));
        assert!(rows.iter().any(|row| row["image"] == "ds4windows.exe" && row["kind"] == "input"));
        // A process id used again by Windows cannot send the walk in circles.
        let looped = [process(1, 2, "a.exe"), process(2, 1, "b.exe")];
        assert_eq!(tree(&looped, 1), [2, 1]);
        assert_eq!(tree(&list, 99), [99]);
    }

    #[test]
    fn a_long_list_of_programs_stays_one_bounded_line() {
        let rows: Vec<Value> = (0..400).map(|at| json!({"image": format!("program-number-{at}.exe"), "count": 1})).collect();
        let line = running_line(&rows);
        assert!(line.len() < 960 && line.ends_with(", …"));
        assert_eq!(running_line(&[]), "none");
    }

    #[test]
    fn only_moments_that_matter_ask_for_a_sample() {
        assert!(matches!(job_for("INFO", "launch steam:10 via Uri"), Some(Job::Launch(id)) if id == "steam:10"));
        assert!(matches!(job_for("INFO", "launch window ready steam:10 pid=77 identified=true fullscreen=true faded=false"),
            Some(Job::Game(id, 77)) if id == "steam:10"));
        assert!(matches!(job_for("INFO", r#"controller: {"event":"removed","pads":1}"#), Some(Job::Pads("removed"))));
        assert!(matches!(job_for("WARN", "launch gog:1: no process seen within 8s"), Some(Job::Failure)));
        assert!(matches!(job_for("ERROR", "anything"), Some(Job::Failure)));
        for (level, message) in [("INFO", "diag/running at=launch"), ("ERROR", "diag/x"), ("INFO", "launch soundbite: ended"),
            ("INFO", r#"controller: {"event":"navigation","pads":1}"#), ("WARN", "game catalog: HTTP 404"),
            ("INFO", "launch window ready steam:10 pid=x"), ("LOCAL", "hardware cpu=[x]")] {
            assert!(job_for(level, message).is_none(), "{message}");
        }
    }

    #[test]
    fn a_pad_line_tells_identity_bus_api_and_what_made_it() {
        let pads = [
            json!({"vendor": "054C", "product": "0CE6", "model": pad_model(0x054C, 0x0CE6), "bus": "bluetooth", "xinput": false, "virtual": false, "drivers": ["HidBth"]}),
            json!({"vendor": "045E", "product": "028E", "model": null, "bus": "usb", "xinput": true, "virtual": true, "drivers": ["xusb22", "ViGEmBus"]}),
        ];
        assert_eq!(pads_line(&pads), "054C:0CE6 DualSense bluetooth hid [HidBth]; 045E:028E usb xinput virtual [xusb22,ViGEmBus]");
        assert_eq!(pads_line(&[]), "none");
        assert_eq!(slots_line(&[json!({"connected": true}), json!({"connected": false}), json!({"connected": null})]), "pad,-,?");
        let chain = |ids: &[&str]| ids.iter().map(|id| (id.to_string(), String::new())).collect::<Vec<_>>();
        assert_eq!(bus_of(&chain(&[r"HID\VID_054C&PID_0CE6\7&1", r"BTHENUM\{00001124}\8&2"]), ""), "bluetooth");
        assert_eq!(bus_of(&chain(&[r"HID\VID_045E&PID_0B13&IG_00\9&1", r"BTHLEDEVICE\{00001812}\8&2"]), ""), "bluetooth-le");
        assert_eq!(bus_of(&chain(&[r"HID\VID_054C&PID_0CE6&MI_03\7&1", r"USB\VID_054C&PID_0CE6\5&3"]), ""), "usb");
        assert_eq!(bus_of(&[], r"\\?\HID#{00001124-0000-1000-8000-00805f9b34fb}_VID&0002054c_PID&0ce6#9&1&0&0000#{guid}"), "bluetooth");
        assert_eq!(bus_of(&[], "XInput#0"), "unknown");
    }
}
