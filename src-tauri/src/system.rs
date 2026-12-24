use serde::Serialize;
use tauri::AppHandle;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Power {
    pub has_battery: bool,
    pub percent: Option<u8>,
    pub charging: bool,
}

#[cfg(windows)]
pub fn power() -> Power {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { GetSystemPowerStatus(&mut s) } == 0 {
        return Power::default();
    }
    const CHARGING: u8 = 0x08;
    const NO_BATTERY: u8 = 0x80;
    if s.BatteryFlag & NO_BATTERY != 0 {
        return Power::default();
    }
    Power {
        has_battery: true,
        percent: (s.BatteryLifePercent <= 100).then_some(s.BatteryLifePercent),
        charging: s.BatteryFlag & CHARGING != 0,
    }
}

#[cfg(not(windows))]
pub fn power() -> Power {
    Power::default()
}

/// What the control center can show and change. Anything the device lacks stays empty.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quick {
    /// 0–100; empty without an output device.
    pub volume: Option<u8>,
    pub muted: bool,
    /// 0–100; empty when the screen can't be dimmed from here, like an external monitor.
    pub brightness: Option<u8>,
    /// Empty without a Wi-Fi adapter.
    pub wifi: Option<Wifi>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Wifi {
    pub connected: bool,
    pub name: Option<String>,
    /// Signal quality, 0–100.
    pub signal: Option<u8>,
}

#[cfg(windows)]
pub fn quick() -> Quick {
    let (volume, muted) = controls::volume().map_or((None, false), |(v, m)| (Some(v), m));
    Quick { volume, muted, brightness: controls::brightness(), wifi: controls::wifi() }
}

#[cfg(not(windows))]
pub fn quick() -> Quick {
    Quick::default()
}

#[cfg(windows)]
pub use controls::set_brightness;

#[cfg(not(windows))]
pub fn set_brightness(_: u8) -> Result<u8, String> {
    Err("The active screen does not support Windows brightness control".into())
}

/// Volume through Core Audio, the built-in panel's brightness through WMI, Wi-Fi through
/// the WLAN API. Commands call these on worker threads, each joining COM for the call.
#[cfg(windows)]
mod controls {
    use windows::core::{w, BSTR, PCWSTR};
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, EOAC_NONE,
        RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
    };
    use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
    use windows::Win32::System::Variant::{VariantClear, VARENUM, VARIANT, VARIANT_0_0, VT_BSTR, VT_I4, VT_UI1, VT_UI4};
    use windows::Win32::System::Wmi::{
        IWbemClassObject, IWbemContext, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE,
    };

    use super::Wifi;

    const BRIGHTNESS_UNSUPPORTED: &str = "The active screen does not support Windows brightness control";
    const BRIGHTNESS_UNCONFIRMED: &str = "Windows did not confirm the brightness change";
    const BRIGHTNESS_QUERY: &str = "SELECT InstanceName, CurrentBrightness FROM WmiMonitorBrightness WHERE Active = TRUE";
    const BRIGHTNESS_METHODS: &str = "SELECT * FROM WmiMonitorBrightnessMethods WHERE Active = TRUE";

    struct Com(bool);

    impl Com {
        fn join() -> Self {
            Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn speakers() -> windows::core::Result<IAudioEndpointVolume> {
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)
        }
    }

    pub fn volume() -> Option<(u8, bool)> {
        let _com = Com::join();
        let out = speakers().ok()?;
        unsafe {
            let volume = (out.GetMasterVolumeLevelScalar().ok()? * 100.0).round() as u8;
            let muted = out.GetMute().ok()?.as_bool() || volume == 0;
            Some((if muted { 0 } else { volume }, muted))
        }
    }

    fn wmi() -> windows::core::Result<IWbemServices> {
        unsafe {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let none = BSTR::new();
            let services = locator.ConnectServer(&BSTR::from(r"ROOT\WMI"), &none, &none, &none, 0, &none, None::<&IWbemContext>)?;
            CoSetProxyBlanket(&services, RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE, PCWSTR::null(), RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)?;
            Ok(services)
        }
    }

    fn matching_row<T>(services: &IWbemServices, query: &str, mut read: impl FnMut(&IWbemClassObject) -> Option<T>) -> Option<T> {
        unsafe {
            let rows = services
                .ExecQuery(&BSTR::from("WQL"), &BSTR::from(query), WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None::<&IWbemContext>)
                .ok()?;
            loop {
                let mut row = [None];
                let mut found = 0;
                // A stalled WMI service answers «nothing found» after two seconds instead of
                // holding the volume and Wi‑Fi readings that travel with this one.
                rows.Next(2000, &mut row, &mut found).ok().ok()?;
                if found == 0 { return None; }
                if let Some(value) = row[0].as_ref().and_then(&mut read) { return Some(value); }
            }
        }
    }

    fn property<T>(row: &IWbemClassObject, name: PCWSTR, read: impl FnOnce(&VARIANT_0_0) -> Option<T>) -> Option<T> {
        let mut value = VARIANT::default();
        unsafe {
            let parsed = row.Get(name, 0, &mut value, None, None).ok()
                .and_then(|()| read(&value.Anonymous.Anonymous));
            let _ = VariantClear(&mut value);
            parsed
        }
    }

    fn string_property(row: &IWbemClassObject, name: PCWSTR) -> Option<BSTR> {
        property(row, name, |value| (value.vt == VT_BSTR).then(|| unsafe { (*value.Anonymous.bstrVal).clone() }))
            .filter(|text| !text.is_empty())
    }

    fn current_brightness(row: &IWbemClassObject) -> Option<u8> {
        property(row, w!("CurrentBrightness"), |value| (value.vt == VT_UI1).then(|| unsafe { value.Anonymous.bVal }))
            .filter(|level| *level <= 100)
    }

    fn brightness_panel(services: &IWbemServices) -> Option<(BSTR, BSTR, u8)> {
        matching_row(services, BRIGHTNESS_QUERY, |row| {
            let name = string_property(row, w!("InstanceName"))?;
            let current = current_brightness(row)?;
            let method = matching_row(services, BRIGHTNESS_METHODS, |candidate| {
                if string_property(candidate, w!("InstanceName"))? != name { return None; }
                string_property(candidate, w!("__PATH"))
            })?;
            Some((name, method, current))
        })
    }

    /// `WmiSetBrightness` is declared `void`: a driver that follows the declaration answers with no
    /// return code at all, and that is not a refusal. Only a code other than zero is one; the level
    /// read back afterwards is what confirms the change.
    fn brightness_method_refused(value: &VARIANT_0_0) -> bool {
        unsafe {
            (value.vt == VT_I4 && value.Anonymous.lVal != 0) || (value.vt == VT_UI4 && value.Anonymous.ulVal != 0)
        }
    }

    fn variant(vt: VARENUM, set: impl FnOnce(&mut windows::Win32::System::Variant::VARIANT_0_0_0)) -> VARIANT {
        let mut v = VARIANT::default();
        unsafe {
            let inner = &mut *v.Anonymous.Anonymous;
            inner.vt = vt;
            set(&mut inner.Anonymous);
        }
        v
    }

    pub fn brightness() -> Option<u8> {
        let _com = Com::join();
        let services = wmi().ok()?;
        brightness_panel(&services).map(|(_, _, current)| current)
    }

    pub fn set_brightness(level: u8) -> Result<u8, String> {
        let _com = Com::join();
        let services = wmi().map_err(|_| BRIGHTNESS_UNSUPPORTED)?;
        let (name, path, current) = brightness_panel(&services).ok_or(BRIGHTNESS_UNSUPPORTED)?;
        let level = level.min(100);
        if current == level { return Ok(current); }

        let mut changed = None;
        unsafe {
            let mut class = None;
            services
                .GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), WBEM_GENERIC_FLAG_TYPE(0), None::<&IWbemContext>, Some(&mut class), None)
                .map_err(|_| BRIGHTNESS_UNSUPPORTED)?;
            let mut input = None;
            class.ok_or(BRIGHTNESS_UNSUPPORTED)?.GetMethod(w!("WmiSetBrightness"), 0, &mut input, std::ptr::null_mut())
                .map_err(|_| BRIGHTNESS_UNSUPPORTED)?;
            let params = input.ok_or(BRIGHTNESS_UNSUPPORTED)?.SpawnInstance(0).map_err(|_| BRIGHTNESS_UNSUPPORTED)?;
            // uint32 travels as VT_I4 in WMI.
            params.Put(w!("Timeout"), 0, &variant(VT_I4, |x| x.lVal = 0), 0).map_err(|_| BRIGHTNESS_UNCONFIRMED)?;
            params.Put(w!("Brightness"), 0, &variant(VT_UI1, |x| x.bVal = level), 0).map_err(|_| BRIGHTNESS_UNCONFIRMED)?;
            services
                .ExecMethod(&path, &BSTR::from("WmiSetBrightness"), WBEM_GENERIC_FLAG_TYPE(0), None::<&IWbemContext>, &params, Some(&mut changed), None)
                .map_err(|_| BRIGHTNESS_UNCONFIRMED)?;
        }
        let refused = changed.as_ref().and_then(|result| {
            property(result, w!("ReturnValue"), |value| Some(brightness_method_refused(value)))
        });
        if refused == Some(true) {
            return Err(BRIGHTNESS_UNCONFIRMED.into());
        }
        matching_row(&services, BRIGHTNESS_QUERY, |row| {
            if string_property(row, w!("InstanceName"))? != name { return None; }
            current_brightness(row)
        }).ok_or_else(|| BRIGHTNESS_UNCONFIRMED.into())
    }

    #[test]
    fn wmi_brightness_is_refused_only_by_a_return_code_other_than_zero() {
        for value in [variant(VT_I4, |field| field.lVal = 1), variant(VT_UI4, |field| field.ulVal = 5)] {
            assert!(unsafe { brightness_method_refused(&value.Anonymous.Anonymous) });
        }
        // No code (the method is void), or zero: the level read back decides.
        for value in [VARIANT::default(), variant(VT_I4, |field| field.lVal = 0), variant(VT_UI4, |field| field.ulVal = 0)] {
            assert!(!unsafe { brightness_method_refused(&value.Anonymous.Anonymous) });
        }
    }

    /// The connected network's name and signal. Windows 11 hides the name from apps without
    /// location access; the rest still comes through.
    pub fn wifi() -> Option<Wifi> {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::NetworkManagement::WiFi::{
            wlan_interface_state_connected, wlan_intf_opcode_current_connection, WlanCloseHandle, WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle,
            WlanQueryInterface, WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST,
        };
        unsafe {
            let (mut version, mut handle) = (0, null_mut());
            if WlanOpenHandle(2, null(), &mut version, &mut handle) != 0 {
                return None;
            }
            let mut list: *mut WLAN_INTERFACE_INFO_LIST = null_mut();
            let mut found = None;
            if WlanEnumInterfaces(handle, null(), &mut list) == 0 && !list.is_null() {
                let items = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), (*list).dwNumberOfItems as usize);
                if !items.is_empty() {
                    let mut wifi = Wifi { connected: false, name: None, signal: None };
                    if let Some(item) = items.iter().find(|i| i.isState == wlan_interface_state_connected) {
                        wifi.connected = true;
                        let (mut size, mut data) = (0, null_mut());
                        if WlanQueryInterface(handle, &item.InterfaceGuid, wlan_intf_opcode_current_connection, null(), &mut size, &mut data, null_mut()) == 0
                            && !data.is_null()
                        {
                            let link = &(*(data as *const WLAN_CONNECTION_ATTRIBUTES)).wlanAssociationAttributes;
                            let ssid = &link.dot11Ssid.ucSSID[..(link.dot11Ssid.uSSIDLength as usize).min(32)];
                            wifi.name = Some(String::from_utf8_lossy(ssid).to_string()).filter(|n| !n.is_empty());
                            wifi.signal = Some(link.wlanSignalQuality.min(100) as u8);
                            WlanFreeMemory(data);
                        }
                    }
                    found = Some(wifi);
                }
                WlanFreeMemory(list as _);
            }
            WlanCloseHandle(handle, null());
            found
        }
    }
}

/// Sleep, never hibernation, with the power plan and the wake timers as they are. Windows answers only
/// once the PC is awake again, so this returns after the sleep.
#[cfg(windows)]
fn sleep() -> Result<(), String> {
    crate::log::info("power: sleep asked from Aster");
    if unsafe { windows_sys::Win32::System::Power::SetSuspendState(false, false, false) } {
        return Ok(());
    }
    crate::log::warn(&format!("power: Windows refused to sleep ({})", std::io::Error::last_os_error()));
    Err("Windows could not put the PC to sleep".into())
}

#[cfg(not(windows))]
fn sleep() -> Result<(), String> {
    Err("Windows could not put the PC to sleep".into())
}

/// Whether one of Aster's own windows is the one in front. Empty while no window is, as on the lock screen.
#[cfg(windows)]
fn aster_in_front() -> Option<bool> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let front = GetForegroundWindow();
        if front.is_null() { return None; }
        let mut pid = 0;
        GetWindowThreadProcessId(front, &mut pid);
        Some(pid == std::process::id())
    }
}

#[cfg(windows)]
static WAKING: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();
#[cfg(windows)]
static IN_FRONT_AT_SLEEP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Follows the PC going to sleep and waking, whoever asked for the sleep (Aster's menu, the power button, a
/// laptop's lid). Aster in front when the PC went to sleep is in front again when it wakes; a game or another
/// program in front is left where it was.
#[cfg(windows)]
pub fn watch_sleep(app: &AppHandle) {
    use windows_sys::Win32::System::Power::{PowerRegisterSuspendResumeNotification, DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS};
    use windows_sys::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_CALLBACK;
    if WAKING.set(app.clone()).is_err() { return; }
    // Windows reads these for as long as it reports to Aster: until Aster closes.
    let report = Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback: Some(sleep_changed), Context: std::ptr::null_mut() }));
    let mut registration = std::ptr::null_mut();
    let error = unsafe { PowerRegisterSuspendResumeNotification(DEVICE_NOTIFY_CALLBACK, (report as *mut DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS).cast(), &mut registration) };
    if error != 0 { crate::log::warn(&format!("power: sleep and wake are not followed (error {error})")); }
}

#[cfg(not(windows))]
pub fn watch_sleep(_: &AppHandle) {}

#[cfg(windows)]
unsafe extern "system" fn sleep_changed(_context: *const core::ffi::c_void, kind: u32, _setting: *const core::ffi::c_void) -> u32 {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND};
    if kind == PBT_APMSUSPEND {
        let front = aster_in_front() == Some(true);
        IN_FRONT_AT_SLEEP.store(front, Ordering::Release);
        crate::log::info(&format!("power: the PC is going to sleep, Aster in front={front}"));
    } else if kind == PBT_APMRESUMEAUTOMATIC {
        let front = IN_FRONT_AT_SLEEP.swap(false, Ordering::AcqRel);
        crate::log::info(&format!("power: the PC is awake, Aster was in front={front}"));
        // Windows waits for this report to return: the window is looked after from a thread of its own.
        if front { let _ = std::thread::Builder::new().name("Aster wake".into()).spawn(return_after_wake); }
    }
    0
}

/// After a wake Windows can leave no window in front, or show its lock screen first. Aster waits for a window
/// to be in front again and comes forward only when that window is not its own. It starts nothing.
#[cfg(windows)]
fn return_after_wake() {
    use std::time::{Duration, Instant};
    let Some(app) = WAKING.get() else { return };
    let woke = Instant::now();
    std::thread::sleep(Duration::from_millis(1500));
    let front = loop {
        if let Some(front) = aster_in_front() { break Some(front); }
        // Nobody signed in again: Windows puts the window back itself at the next sign-in.
        if woke.elapsed() > Duration::from_secs(600) { break None; }
        std::thread::sleep(Duration::from_secs(1));
    };
    let game = unsafe { crate::launcher::foreground_is_tracked_game(windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow()) };
    match front {
        Some(true) => crate::log::info("power: Aster is in front after the wake"),
        Some(false) if game => crate::log::info("power: a game is in front after the wake, left there"),
        Some(false) => {
            crate::launcher::to_front(app);
            crate::log::info("power: Aster brought back in front after the wake");
        }
        None => crate::log::info("power: no window in front ten minutes after the wake, nothing done"),
    }
}

pub fn action(app: &AppHandle, action: &str) -> Result<(), String> {
    use crate::gaming_mode::{self, ModeRequest};
    let shutdown = |args: &[&str]| {
        let mut command = std::process::Command::new("shutdown");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // shutdown.exe is a console program. Avoid creating a console even for one frame.
            command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        command.args(args).spawn().map(|_| ()).map_err(|e| e.to_string())
    };
    match action {
        "sleep" => sleep(),
        "shutdown" => shutdown(&["/s", "/t", "0"]),
        "restart" => shutdown(&["/r", "/t", "0"]),
        "desktop" => gaming_mode::switch(app, ModeRequest::Desktop),
        "fullscreen" => gaming_mode::switch(app, ModeRequest::Gaming),
        "quit_to_desktop" => {
            static EXIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _exit = EXIT.try_lock().map_err(|_| "Aster is already closing")?;
            if crate::gaming_mode::active() {
                crate::launcher::close_recognized_games_for_exit(app)?;
                gaming_mode::switch(app, ModeRequest::ReleaseDesktop)?;
            }
            app.exit(0);
            Ok(())
        }
        "quit" => {
            app.exit(0);
            Ok(())
        }
        other => Err(format!("unknown action {other}")),
    }
}
