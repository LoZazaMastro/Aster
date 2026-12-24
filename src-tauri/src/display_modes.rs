use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct DisplayMode { width: u32, height: u32, hz: u32 }

#[derive(Serialize)]
struct DisplayTarget { id: String, name: String, hdr: Option<bool> }

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayModes {
    current: DisplayMode,
    modes: Vec<DisplayMode>,
    preview: bool,
    displays: Vec<DisplayTarget>,
    selected_display: String,
}

const UNAVAILABLE: &str = "Display modes are unavailable";
const UNSUPPORTED: &str = "Windows rejected this display mode";
const DISPLAY_CHANGED: &str = "The selected display changed. Open display settings again.";
const ACTIVE_PREVIEW: &str = "Confirm or cancel the current display preview first";
const HDR_UNAVAILABLE: &str = "HDR is unavailable on the selected display";
const HDR_FAILED: &str = "Windows could not apply the HDR setting";
const STREAMING: &str = "Display changes are paused while this PC is streaming";

#[cfg(windows)]
mod native {
    use super::*;
    use std::{mem::size_of, ptr::{null, null_mut}, sync::Mutex, time::{Duration, Instant}};
    use windows_sys::Win32::{
        Devices::Display::{
            DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
            DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
            DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_PATH_TARGET_INFO, DISPLAYCONFIG_MODE_INFO,
            DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
        },
        Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LUID},
        Graphics::Gdi::{
            ChangeDisplaySettingsExW, EnumDisplayDevicesW, EnumDisplaySettingsW, DEVMODEW, DISPLAY_DEVICEW,
            CDS_FULLSCREEN, CDS_TEST, CDS_UPDATEREGISTRY, DISP_CHANGE_SUCCESSFUL,
            DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_MIRRORING_DRIVER, DISPLAY_DEVICE_PRIMARY_DEVICE,
            DM_BITSPERPEL, DM_DISPLAYFLAGS, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS,
        },
    };

    const PREVIEW_TIME: Duration = Duration::from_secs(10);
    const GET_ADVANCED_COLOR_INFO_2: i32 = 15;
    const SET_HDR_STATE: i32 = 16;

    #[repr(C)]
    #[derive(Default)]
    struct AdvancedColorInfo2 {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        flags: u32,
        color_encoding: u32,
        bits_per_channel: u32,
        active_mode: u32,
    }

    #[repr(C)]
    struct SetColorState {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        flags: u32,
    }

    struct Screen {
        id: String,
        name: String,
        gdi_name: [u16; 32],
        primary: bool,
        hdr_target: Option<DISPLAYCONFIG_PATH_TARGET_INFO>,
    }

    enum DisplayChange {
        Mode { original: DEVMODEW, applied: DEVMODEW },
        Hdr { original: bool, applied: bool },
    }

    struct Preview {
        display: String,
        change: DisplayChange,
        expires_at: Instant,
    }

    static PREVIEW: Mutex<Option<Preview>> = Mutex::new(None);

    fn contents(text: &[u16]) -> String {
        let end = text.iter().position(|unit| *unit == 0).unwrap_or(text.len());
        String::from_utf16_lossy(&text[..end])
    }

    fn device_info_header<T>(kind: i32, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
        DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: kind, size: size_of::<T>() as u32, adapterId: adapter, id }
    }

    fn active_paths() -> Vec<DISPLAYCONFIG_PATH_INFO> {
        for _ in 0..3 {
            let (mut paths, mut modes) = (0, 0);
            let result = unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) };
            if result != ERROR_SUCCESS || paths == 0 || paths > 128 || modes > 512 { return Vec::new(); }
            let mut path_data = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
            let mut mode_data = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
            let result = unsafe {
                QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path_data.as_mut_ptr(), &mut modes, mode_data.as_mut_ptr(), null_mut())
            };
            if result == ERROR_INSUFFICIENT_BUFFER { continue; }
            if result != ERROR_SUCCESS { return Vec::new(); }
            path_data.truncate(paths as usize);
            return path_data;
        }
        Vec::new()
    }

    fn read_device(parent: *const u16, index: u32) -> Option<DISPLAY_DEVICEW> {
        let mut device = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..DISPLAY_DEVICEW::default() };
        (unsafe { EnumDisplayDevicesW(parent, index, &mut device, 0) } != 0).then_some(device)
    }

    fn screens() -> Vec<Screen> {
        let target_names = active_paths().into_iter().filter_map(|info| {
            let source = info.sourceInfo;
            let target = info.targetInfo;
            let mut source_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: device_info_header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, source.adapterId, source.id),
                ..Default::default()
            };
            let mut target_name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: device_info_header::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, target.adapterId, target.id),
                ..Default::default()
            };
            if unsafe { DisplayConfigGetDeviceInfo(&mut source_name.header) } != 0
                || unsafe { DisplayConfigGetDeviceInfo(&mut target_name.header) } != 0 {
                return None;
            }
            Some((contents(&source_name.viewGdiDeviceName), target, contents(&target_name.monitorDevicePath), contents(&target_name.monitorFriendlyDeviceName)))
        }).collect::<Vec<_>>();

        let mut result = (0..64).map_while(|index| read_device(null(), index)).filter_map(|device| {
            if device.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP == 0 || device.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER != 0 {
                return None;
            }
            read(&device.DeviceName, ENUM_CURRENT_SETTINGS)?;
            let screen_name = contents(&device.DeviceName);
            let mut paths = target_names.iter().filter(|(name, _, _, _)| *name == screen_name).collect::<Vec<_>>();
            paths.sort_by(|first, second| first.2.cmp(&second.2));
            let monitors = (0..16).map_while(|index| read_device(device.DeviceName.as_ptr(), index)).collect::<Vec<_>>();
            let identity = if paths.is_empty() {
                monitors.iter().map(|monitor| contents(&monitor.DeviceID)).collect::<Vec<_>>().join("|")
            } else {
                paths.iter().map(|(_, _, path, _)| path.as_str()).collect::<Vec<_>>().join("|")
            };
            let name = paths.iter().map(|(_, _, _, name)| name.as_str()).filter(|name| !name.is_empty()).collect::<Vec<_>>().join(" / ");
            let name = if name.is_empty() {
                monitors.first().map(|monitor| contents(&monitor.DeviceString)).filter(|name| !name.is_empty()).unwrap_or_else(|| screen_name.clone())
            } else { name };
            Some(Screen {
                id: format!("{screen_name}|{identity}"),
                name,
                gdi_name: device.DeviceName,
                primary: device.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0,
                // Mirrored displays share a mode but each has an independent HDR target.
                hdr_target: match paths.as_slice() { [target] if !target.2.is_empty() => Some(target.1), _ => None },
            })
        }).collect::<Vec<_>>();
        result.sort_by_key(|screen| !screen.primary);
        result
    }

    fn active_screen<'a>(list: &'a [Screen], id: Option<&str>) -> Result<&'a Screen, &'static str> {
        match id {
            Some(id) => list.iter().find(|screen| screen.id == id).ok_or(DISPLAY_CHANGED),
            None => list.first().ok_or(UNAVAILABLE),
        }
    }

    fn hdr_state(target: &DISPLAYCONFIG_PATH_TARGET_INFO) -> Option<(bool, i32)> {
        let mut modern = AdvancedColorInfo2 {
            header: device_info_header::<AdvancedColorInfo2>(GET_ADVANCED_COLOR_INFO_2, target.adapterId, target.id),
            ..Default::default()
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut modern.header) } == 0 {
            // The newer capability differentiates HDR from wide colour gamut.
            return (modern.flags & 0x18 == 0x10).then_some((modern.flags & 0x20 != 0, SET_HDR_STATE));
        }
        let mut legacy = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
            header: device_info_header::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, target.adapterId, target.id),
            ..Default::default()
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut legacy.header) } != 0 { return None; }
        let bits = unsafe { legacy.Anonymous.Anonymous._bitfield };
        (bits & 0xD == 1).then_some((bits & 0x2 != 0, DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE))
    }

    fn set_color_state(target: &DISPLAYCONFIG_PATH_TARGET_INFO, kind: i32, enabled: bool) -> bool {
        let packet = SetColorState {
            header: device_info_header::<SetColorState>(kind, target.adapterId, target.id),
            flags: enabled.into(),
        };
        unsafe { DisplayConfigSetDeviceInfo(&packet.header) == 0 }
    }

    pub fn primary_hdr_enabled() -> bool {
        let list = screens();
        list.first()
            .and_then(|screen| screen.hdr_target)
            .and_then(|target| hdr_state(&target))
            .is_some_and(|(enabled, _)| enabled)
    }

    /// Virtual displays that Apollo-style streaming hosts attach for the length of a session.
    pub fn virtual_display_attached() -> bool {
        const DRIVERS: [&str; 4] = ["sudomaker", "sudovda", "virtual display", "iddsampledriver"];
        (0..64).map_while(|index| read_device(null(), index)).any(|device| {
            let driver = contents(&device.DeviceString).to_ascii_lowercase();
            device.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP != 0 && DRIVERS.iter().any(|name| driver.contains(name))
        })
    }

    pub fn set_hdr(display: &str, expected: bool, enabled: bool) -> Result<DisplayModes, &'static str> {
        let mut state = PREVIEW.lock().map_err(|_| UNAVAILABLE)?;
        if state.is_some() { return Err(ACTIVE_PREVIEW); }
        if crate::gaming_mode::streaming_session() { return Err(STREAMING); }
        let list = screens();
        let target = active_screen(&list, Some(display))?.hdr_target.ok_or(HDR_UNAVAILABLE)?;
        let (before, kind) = hdr_state(&target).ok_or(HDR_UNAVAILABLE)?;
        if before != expected { return Err(DISPLAY_CHANGED); }
        if before != enabled {
            if !set_color_state(&target, kind, enabled) { return Err(HDR_FAILED); }
            for _ in 0..8 {
                let list = screens();
                let current = active_screen(&list, Some(display)).ok().and_then(|screen| screen.hdr_target);
                if current.and_then(|target| hdr_state(&target)).is_some_and(|(value, _)| value == enabled) {
                    let trial = Preview { display: display.to_owned(), change: DisplayChange::Hdr { original: before, applied: enabled }, expires_at: Instant::now() + PREVIEW_TIME };
                    let shown = snapshot(Some(display), true);
                    if shown.is_ok() { arm_preview(&mut state, trial); } else { restore(&trial); }
                    return shown;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if let Some(target) = active_screen(&screens(), Some(display)).ok().and_then(|screen| screen.hdr_target) {
                let _ = set_color_state(&target, kind, before);
            }
            return Err(HDR_FAILED);
        }
        snapshot(Some(display), false)
    }

    fn mode(data: &DEVMODEW) -> DisplayMode {
        DisplayMode { width: data.dmPelsWidth, height: data.dmPelsHeight, hz: data.dmDisplayFrequency }
    }

    fn read(name: &[u16; 32], index: u32) -> Option<DEVMODEW> {
        let mut data = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..DEVMODEW::default() };
        (unsafe { EnumDisplaySettingsW(name.as_ptr(), index, &mut data) } != 0).then_some(data)
    }

    fn candidates(name: [u16; 32], current: DEVMODEW) -> impl Iterator<Item = DEVMODEW> {
        (0..4096).map_while(move |index| read(&name, index)).filter(move |data| {
            data.dmBitsPerPel == current.dmBitsPerPel && data.dmPelsWidth >= 640 && data.dmPelsHeight >= 480
                && data.dmDisplayFrequency > 1
                && unsafe { data.Anonymous2.dmDisplayFlags == current.Anonymous2.dmDisplayFlags }
                && unsafe { data.Anonymous1.Anonymous2.dmDisplayOrientation == current.Anonymous1.Anonymous2.dmDisplayOrientation }
        })
    }

    fn apply(screen: &Screen, mut mode: DEVMODEW, flags: u32) -> bool {
        mode.dmFields &= DM_BITSPERPEL | DM_DISPLAYFLAGS | DM_DISPLAYFREQUENCY | DM_PELSHEIGHT | DM_PELSWIDTH;
        mode.dmDriverExtra = 0;
        unsafe { ChangeDisplaySettingsExW(screen.gdi_name.as_ptr(), &mode, null_mut(), flags, null()) == DISP_CHANGE_SUCCESSFUL }
    }

    fn snapshot(display: Option<&str>, active: bool) -> Result<DisplayModes, &'static str> {
        let list = screens();
        let screen = active_screen(&list, display)?;
        let current = read(&screen.gdi_name, ENUM_CURRENT_SETTINGS).ok_or(UNAVAILABLE)?;
        let mut modes: Vec<_> = candidates(screen.gdi_name, current).map(|candidate| mode(&candidate)).collect();
        modes.push(mode(&current));
        modes.sort_unstable();
        modes.dedup();
        Ok(DisplayModes {
            current: mode(&current),
            modes,
            preview: active,
            selected_display: screen.id.clone(),
            displays: list.into_iter().map(|screen| DisplayTarget {
                id: screen.id,
                name: screen.name,
                hdr: screen.hdr_target.and_then(|target| hdr_state(&target)).map(|(state, _)| state),
            }).collect(),
        })
    }

    pub fn settings(display: Option<&str>) -> Result<DisplayModes, &'static str> {
        let state = PREVIEW.lock().map_err(|_| UNAVAILABLE)?;
        let preview = state.as_ref();
        snapshot(preview.map(|trial| trial.display.as_str()).or(display), preview.is_some())
    }

    pub fn preview(request: DisplayMode, display: Option<&str>, expected: Option<DisplayMode>) -> Result<DisplayModes, &'static str> {
        let mut state = PREVIEW.lock().map_err(|_| UNAVAILABLE)?;
        if state.is_some() { return Err(ACTIVE_PREVIEW); }
        if crate::gaming_mode::streaming_session() { return Err(STREAMING); }
        let list = screens();
        let screen = active_screen(&list, display)?;
        let original = read(&screen.gdi_name, ENUM_CURRENT_SETTINGS).ok_or(UNAVAILABLE)?;
        if expected.is_some_and(|expected| expected != mode(&original)) { return Err(DISPLAY_CHANGED); }
        if mode(&original) == request { return snapshot(Some(&screen.id), false); }
        let applied = candidates(screen.gdi_name, original).find(|candidate| mode(candidate) == request).ok_or(UNSUPPORTED)?;
        if !apply(screen, applied, CDS_TEST) || !apply(screen, applied, CDS_FULLSCREEN) { return Err(UNSUPPORTED); }
        let expires_at = Instant::now() + PREVIEW_TIME;
        let trial = Preview { display: screen.id.clone(), change: DisplayChange::Mode { original, applied }, expires_at };
        let shown = snapshot(Some(&screen.id), true);
        if !shown.as_ref().is_ok_and(|shown| shown.current == request) {
            restore(&trial);
            return Err(UNSUPPORTED);
        }
        arm_preview(&mut state, trial);
        shown
    }

    fn arm_preview(state: &mut Option<Preview>, trial: Preview) {
        let expires_at = trial.expires_at;
        *state = Some(trial);
        std::thread::spawn(move || {
            std::thread::sleep(expires_at.saturating_duration_since(Instant::now()));
            if let Ok(mut state) = PREVIEW.lock() {
                if state.as_ref().is_some_and(|trial| trial.expires_at == expires_at) {
                    if let Some(trial) = state.take() { restore(&trial); }
                }
            }
        });
    }

    fn take_preview(state: &mut Option<Preview>, display: Option<&str>) -> Result<Option<Preview>, &'static str> {
        if let (Some(trial), Some(display)) = (state.as_ref(), display) {
            if trial.display != display { return Err(DISPLAY_CHANGED); }
        }
        Ok(state.take())
    }

    pub fn finish(keep: bool, display: Option<&str>) -> Result<DisplayModes, &'static str> {
        let mut state = PREVIEW.lock().map_err(|_| UNAVAILABLE)?;
        let trial = take_preview(&mut state, display)?;
        if let Some(ref trial) = trial {
            if keep && Instant::now() < trial.expires_at {
                let list = screens();
                let screen = active_screen(&list, Some(&trial.display))?;
                let kept = match trial.change {
                    DisplayChange::Mode { applied, .. } => read(&screen.gdi_name, ENUM_CURRENT_SETTINGS)
                        .is_some_and(|current| mode(&current) == mode(&applied)) && apply(screen, applied, CDS_UPDATEREGISTRY),
                    DisplayChange::Hdr { applied, .. } => screen.hdr_target.as_ref().and_then(hdr_state).is_some_and(|(enabled, _)| enabled == applied),
                };
                if !kept {
                    restore(trial);
                    return Err(UNSUPPORTED);
                }
            } else { restore(trial); }
        }
        snapshot(trial.as_ref().map(|trial| trial.display.as_str()).or(display), false)
    }

    fn restore(trial: &Preview) {
        let list = screens();
        let Ok(screen) = active_screen(&list, Some(&trial.display)) else { return; };
        match trial.change {
            DisplayChange::Mode { original, .. } => {
                if !apply(screen, original, 0) {
                    unsafe { ChangeDisplaySettingsExW(screen.gdi_name.as_ptr(), null(), null_mut(), 0, null()); }
                }
            }
            DisplayChange::Hdr { original, .. } => {
                if let Some(target) = screen.hdr_target.as_ref() {
                    if let Some((enabled, kind)) = hdr_state(target) {
                        if enabled != original { set_color_state(target, kind, original); }
                    }
                }
            }
        }
    }

    pub fn revert() {
        if let Ok(mut state) = PREVIEW.lock() {
            if let Some(trial) = state.take() { restore(&trial); }
        }
    }

    #[test]
    fn delayed_finish_for_another_display_keeps_the_current_preview() {
        let mut state = Some(Preview {
            display: "display-b".into(),
            change: DisplayChange::Mode { original: DEVMODEW::default(), applied: DEVMODEW::default() },
            expires_at: Instant::now() + PREVIEW_TIME,
        });
        assert!(matches!(take_preview(&mut state, Some("display-a")), Err(DISPLAY_CHANGED)));
        assert_eq!(state.as_ref().unwrap().display, "display-b");
        assert_eq!(take_preview(&mut state, Some("display-b")).unwrap().unwrap().display, "display-b");
        assert!(state.is_none());
    }

    #[test]
    fn active_modes_reject_invalid_modes_and_removed_targets() {
        let snapshot = settings(None).expect("the test needs an active Windows display");
        assert!(!snapshot.preview);
        assert!(snapshot.displays.iter().any(|display| display.id == snapshot.selected_display));
        assert!(snapshot.modes.contains(&snapshot.current));
        assert!(snapshot.modes.windows(2).all(|pair| pair[0] < pair[1]));
        let invalid = DisplayMode { width: 2, height: 2, hz: 999 };
        assert!(matches!(preview(invalid, Some(&snapshot.selected_display), Some(snapshot.current)), Err(UNSUPPORTED)));
        assert!(matches!(preview(snapshot.current, Some("disconnected-display"), None), Err(DISPLAY_CHANGED)));
        assert!(matches!(set_hdr("disconnected-display", false, true), Err(DISPLAY_CHANGED)));
        assert_eq!(settings(Some(&snapshot.selected_display)).unwrap().current, snapshot.current);
    }
}

// Blocking snapshot for workers only. The diagnostics export already runs on a worker.
pub(crate) fn read_modes(display: Option<String>) -> Result<DisplayModes, &'static str> {
    #[cfg(windows)] { native::settings(display.as_deref()) }
    #[cfg(not(windows))] { let _ = display; Err(UNAVAILABLE) }
}

#[tauri::command]
pub async fn display_modes(display: Option<String>) -> Result<DisplayModes, &'static str> {
    // Enumerating modes and HDR may wait for a driver or an active preview. Keep the UI responsive.
    let requested = std::time::Instant::now();
    tauri::async_runtime::spawn_blocking(move || {
        let queued_ms = requested.elapsed().as_millis();
        let result = read_modes(display);
        let elapsed_ms = requested.elapsed().as_millis();
        if elapsed_ms >= 50 {
            crate::log::info(&format!("display modes slow elapsed_ms={elapsed_ms} queued_ms={queued_ms} ok={}", result.is_ok()));
        }
        result
    }).await.map_err(|_| UNAVAILABLE)?
}

#[tauri::command]
// Changing the mode can take seconds while the screen resyncs: off the interface thread, like HDR.
pub async fn preview_display_mode(mode: DisplayMode, display: Option<String>, expected: Option<DisplayMode>) -> Result<DisplayModes, &'static str> {
    #[cfg(windows)] {
        tauri::async_runtime::spawn_blocking(move || native::preview(mode, display.as_deref(), expected))
            .await.map_err(|_| UNAVAILABLE)?
    }
    #[cfg(not(windows))] { let _ = (mode, display, expected); Err(UNAVAILABLE) }
}

#[tauri::command]
pub async fn finish_display_mode(keep: bool, display: Option<String>) -> Result<DisplayModes, &'static str> {
    #[cfg(windows)] {
        tauri::async_runtime::spawn_blocking(move || native::finish(keep, display.as_deref()))
            .await.map_err(|_| UNAVAILABLE)?
    }
    #[cfg(not(windows))] { let _ = (keep, display); Err(UNAVAILABLE) }
}

#[tauri::command]
pub async fn set_display_hdr(display: String, expected: bool, enabled: bool) -> Result<DisplayModes, &'static str> {
    #[cfg(windows)] {
        tauri::async_runtime::spawn_blocking(move || native::set_hdr(&display, expected, enabled))
            .await.map_err(|_| HDR_FAILED)?
    }
    #[cfg(not(windows))] { let _ = (display, expected, enabled); Err(HDR_UNAVAILABLE) }
}

pub fn revert() {
    #[cfg(windows)]
    native::revert();
}

#[cfg(windows)]
pub(crate) fn virtual_display_attached() -> bool {
    native::virtual_display_attached()
}

pub(crate) fn primary_hdr_enabled() -> bool {
    #[cfg(windows)]
    {
        native::primary_hdr_enabled()
    }
    #[cfg(not(windows))]
    {
        false
    }
}
