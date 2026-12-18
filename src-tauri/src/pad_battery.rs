use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum PadBattery {
    #[default]
    Unknown,
    Wired,
    NoBattery,
    Charging {
        source: BatterySource,
    },
    Level {
        level: BatteryLevel,
        source: XInput,
    },
    Percent {
        percent: f64,
        charging: bool,
        source: BatterySource,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum BatterySource {
    WindowsGamingInput,
    WindowsBluetooth,
    Sdl,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(crate) enum XInput {
    #[serde(rename = "xinput")]
    XInput,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum BatteryLevel {
    Empty,
    Low,
    Medium,
    Full,
}

#[cfg(windows)]
pub(crate) use probe::{live_power, sdl_power, xinput_slot, BatteryReader, Target};

#[cfg(windows)]
mod probe {
    use super::{BatteryLevel, BatterySource, PadBattery, XInput};
    use std::collections::{HashMap, HashSet};
    use std::sync::mpsc::{self, Receiver, TryRecvError};
    use std::time::{Duration, Instant};
    use tauri::{AppHandle, Manager};
    use windows::{
        core::{GUID, PCWSTR},
        Gaming::Input::RawGameController,
        System::Power::BatteryStatus,
        Win32::{
            Devices::{
                DeviceAndDriverInstallation::{
                    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
                    SetupDiGetDevicePropertyW, DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO,
                    SP_DEVINFO_DATA,
                },
                Properties::{
                    DEVPKEY_Device_ContainerId, DEVPKEY_Device_HardwareIds, DEVPKEY_Device_Parent,
                    DEVPROPTYPE, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING,
                    DEVPROP_TYPE_STRING_LIST,
                },
            },
            Foundation::{DEVPROPKEY, ERROR_INSUFFICIENT_BUFFER, ERROR_NOT_FOUND, ERROR_NO_MORE_ITEMS},
            System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
            UI::Input::XboxController::{
                XInputGetBatteryInformation, BATTERY_DEVTYPE_GAMEPAD, BATTERY_LEVEL_EMPTY,
                BATTERY_LEVEL_FULL, BATTERY_LEVEL_LOW, BATTERY_LEVEL_MEDIUM, BATTERY_TYPE_ALKALINE,
                BATTERY_TYPE_NIMH, BATTERY_TYPE_WIRED, XINPUT_BATTERY_INFORMATION,
            },
        },
    };

    const SAMPLE_INTERVAL: Duration = Duration::from_secs(60);
    // One missed poll can be transient. Never carry its value past this age or into a new topology.
    const MISSED_SAMPLE_MAX_AGE: Duration = Duration::from_secs(90);
    type Hardware = (u16, u16);
    type Container = [u8; 16];
    type PowerSample = Vec<(u32, PadBattery)>;

    // This is the one Xbox profile verified to report a false 10% through WGI.
    const VHF_XBOX_ONE_S: Hardware = (0x045e, 0x02ea);
    const ULTIMATE_2C_XINPUT: Hardware = (0x2dc8, 0x310a);
    // libvirtualgamepad replaces the last byte of this little-endian GUID with its slot (0–15).
    const VIBESHINE_CONTAINER_PREFIX: [u8; 15] =
        [0x74, 0x1c, 0x2f, 0x9a, 0x83, 0x6b, 0x51, 0x4d, 0xa7, 0x0e, 0x35, 0x1d, 0xc6, 0x84, 0x00];

    // Windows stores the reported Bluetooth battery percentage as a byte on a node in
    // the device container. Reading the property does not start a Bluetooth scan.
    const BLUETOOTH_BATTERY: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
        pid: 2,
    };

    pub(crate) struct Target {
        pub id: u32,
        pub hardware: Option<Hardware>,
        pub xinput_slot: Option<u32>,
        pub wired: bool,
        pub reported_power: Option<PadBattery>,
    }

    struct PendingSample {
        response: Receiver<Option<(Instant, PowerSample)>>,
        generation: u64,
        discard: bool,
    }

    struct RecentCharge {
        read_at: Instant,
        power: PadBattery,
        missed: bool,
    }

    #[derive(Default)]
    struct RecentChargeReadings(HashMap<u32, RecentCharge>);

    impl RecentChargeReadings {
        fn observe(&mut self, now: Instant, samples: &mut PowerSample) {
            for (id, reading) in samples {
                match *reading {
                    PadBattery::Percent { source: BatterySource::Sdl | BatterySource::WindowsGamingInput, charging: false, .. }
                    | PadBattery::Level { .. } => {
                        self.0.insert(*id, RecentCharge { read_at: now, power: *reading, missed: false });
                    }
                    PadBattery::Unknown => {
                        if let Some(previous) = self.0.get_mut(id)
                            .filter(|value| now.saturating_duration_since(value.read_at) < MISSED_SAMPLE_MAX_AGE) {
                            *reading = previous.power;
                            previous.missed = true;
                        } else {
                            self.0.remove(id);
                        }
                    }
                    _ => { self.0.remove(id); }
                }
            }
        }

        fn expire_misses(&mut self, now: Instant) -> PowerSample {
            let mut updates = Vec::new();
            self.0.retain(|id, previous| {
                let expired = now.saturating_duration_since(previous.read_at) >= MISSED_SAMPLE_MAX_AGE;
                if previous.missed && expired { updates.push((*id, PadBattery::Unknown)); }
                !expired
            });
            updates
        }
    }

    #[derive(Default)]
    pub(crate) struct BatteryReader {
        generation: u64,
        last_read: Option<Instant>,
        pending: Option<PendingSample>,
        recent_charge: RecentChargeReadings,
    }

    impl BatteryReader {
        /// The next pass reads the charge again without waiting for the minute, and keeps what is shown meanwhile.
        pub(crate) fn read_soon(&mut self) {
            self.last_read = None;
            if let Some(pending) = &mut self.pending { pending.discard = true; }
        }

        pub(crate) fn refresh(
            &mut self,
            app: &AppHandle,
            now: Instant,
            topology_changed: bool,
            has_pads: bool,
            targets: impl FnOnce() -> Vec<Target>,
        ) -> PowerSample {
            if topology_changed {
                self.generation += 1;
                self.last_read = None;
                self.recent_charge.0.clear();
            }
            let mut values = self.recent_charge.expire_misses(now);
            if self.pending.is_none() && (!has_pads || !self.due(now)) {
                return values;
            }
            // This runs only on the existing inventory pass. Never enqueue power queries in-game.
            if paused(app) {
                if let Some(pending) = &mut self.pending {
                    pending.discard = true;
                }
                return values;
            }

            if let Some(pending) = &self.pending {
                match pending.response.try_recv() {
                    Err(TryRecvError::Empty) => return values,
                    Err(TryRecvError::Disconnected) => {
                        if pending.generation == self.generation && !pending.discard {
                            self.last_read = Some(now);
                        }
                    }
                    Ok(Some((read_at, mut sample)))
                        if pending.generation == self.generation && !pending.discard =>
                    {
                        self.last_read = Some(read_at);
                        self.recent_charge.observe(read_at, &mut sample);
                        values.extend(sample);
                    }
                    Ok(_) => {}
                }
                self.pending = None;
            }
            if !has_pads || !self.due(now) {
                return values;
            }
            let targets = targets();
            if targets.is_empty() {
                self.last_read = Some(now);
                return values;
            }

            let (sender, response) = mpsc::sync_channel(1);
            let worker = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let sample = read_pads(&worker, &targets).map(|sample| (Instant::now(), sample));
                let _ = sender.send(sample);
            });
            self.pending = Some(PendingSample {
                response,
                generation: self.generation,
                discard: false,
            });
            values
        }

        fn due(&self, now: Instant) -> bool {
            self.last_read
                .is_none_or(|last| now.saturating_duration_since(last) >= SAMPLE_INTERVAL)
        }
    }

    fn paused(app: &AppHandle) -> bool {
        let has_game = app
            .state::<crate::store::AppState>()
            .running
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .any(|item| !item.id.starts_with("app:"));
        has_game
            || crate::launch_curtain::covering_main()
            || crate::launcher::foreground_is_tracked_game(unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow()
            })
    }

    pub(crate) fn xinput_slot(driver: u8, path: &[u8]) -> Option<u32> {
        // SDL 3.2.26 assigns both at enumeration. Its public player index can be remapped.
        match (driver, path.strip_prefix(b"XInput#")?) {
            (b'x', [slot @ b'0'..=b'3']) => Some(u32::from(slot - b'0')),
            _ => None,
        }
    }

    pub(crate) fn sdl_power(state: i32, percent: i32) -> Option<PadBattery> {
        // SDL_PowerState. SDL reports -1 percent when the charge level is unavailable.
        let source = BatterySource::Sdl;
        match (state, percent) {
            (1 | 3, 0..=100) => Some(PadBattery::Percent { percent: f64::from(percent), charging: state == 3, source }),
            (2, _) => Some(PadBattery::NoBattery),
            (3, -1) => Some(PadBattery::Charging { source }),
            (4, -1 | 100) => Some(PadBattery::Percent { percent: 100.0, charging: false, source }),
            _ => None,
        }
    }

    // The Ultimate 2C receiver advertises a wired XInput connection even on battery.
    // SDL 3.2.26 maps WIRED to charging and the XInput tier to a synthetic percentage.
    // Discard both before merging, including the first notice before Windows replies.
    fn reliable_sdl(hardware: Option<Hardware>, report: Option<PadBattery>) -> Option<PadBattery> {
        if hardware == Some(ULTIMATE_2C_XINPUT)
            && matches!(report, Some(PadBattery::Charging { .. } | PadBattery::Percent { charging: true, .. })) {
            return None;
        }
        report
    }

    // Apply the same SDL state to a live sample and to a Windows reply that arrives later.
    // Keep the raw state: ON_BATTERY without a level is not the same as UNKNOWN.
    pub(crate) fn live_power(hardware: Option<Hardware>, dualsense: bool, previous: PadBattery,
        sample: Option<(i32, i32)>, refresh: Option<PadBattery>) -> PadBattery {
        let current = refresh.unwrap_or(previous);
        if hardware == Some(VHF_XBOX_ONE_S) { return current; } // requires a device-container check
        let Some((state, level)) = sample else { return current };
        if (state, level) == (1, -1) {
            return match (current, previous) {
                (PadBattery::Percent { percent, source, .. }, _)
                | (PadBattery::Charging { .. }, PadBattery::Percent { percent, source, .. }) =>
                    PadBattery::Percent { percent, charging: false, source },
                (PadBattery::Charging { .. }, _) => PadBattery::Unknown,
                _ => current,
            };
        }
        let report = reliable_sdl(hardware, sdl_power(state, level));
        match report {
            // CHARGED gives a level too. A stale WGI percentage must not replace 100%.
            Some(power @ PadBattery::Percent { .. }) if dualsense || state == 4 => power,
            Some(PadBattery::Percent { .. } | PadBattery::Charging { .. }) => {
                let windows = matches!(current, PadBattery::Percent { source: BatterySource::WindowsGamingInput, .. });
                preferred_power(windows.then_some(current), None, report).unwrap_or(current)
            }
            _ => current,
        }
    }

    fn preferred_power(winrt: Option<PadBattery>, bluetooth: Option<u8>, sdl: Option<PadBattery>) -> Option<PadBattery> {
        if let Some(PadBattery::Percent { percent, charging, source }) = winrt {
            let charging = match sdl {
                Some(PadBattery::Percent { charging, .. }) => charging,
                Some(PadBattery::Charging { .. }) => true,
                _ => charging,
            };
            return Some(PadBattery::Percent { percent, charging, source });
        }
        if matches!(sdl, Some(PadBattery::Percent { .. })) { return sdl; }
        if let Some(percent) = bluetooth {
            let charging = matches!(winrt, Some(PadBattery::Charging { .. }))
                || matches!(sdl, Some(PadBattery::Charging { .. }));
            return Some(PadBattery::Percent { percent: f64::from(percent), charging, source: BatterySource::WindowsBluetooth });
        }
        if matches!(winrt, Some(PadBattery::Charging { .. })) { return winrt; }
        sdl.or(winrt)
    }

    fn with_connection_power(power: Option<PadBattery>, wired: bool, xinput: impl FnOnce() -> Option<PadBattery>) -> PadBattery {
        if let Some(reading) = power.filter(|reading| *reading != PadBattery::NoBattery) { return reading; }
        if let Some(reading) = xinput().filter(|reading| *reading != PadBattery::Unknown) { return reading; }
        if wired { PadBattery::Wired } else { power.unwrap_or_default() }
    }

    fn sampled_power(target: &Target, winrt: Option<PadBattery>, bluetooth: Option<u8>,
        xinput: impl FnOnce() -> Option<PadBattery>) -> PadBattery {
        let reported = preferred_power(winrt, bluetooth, reliable_sdl(target.hardware, target.reported_power));
        match with_connection_power(reported, target.wired, xinput) {
            // The cable belongs to the USB endpoint. It says nothing about the handheld.
            PadBattery::Wired | PadBattery::NoBattery if target.hardware == Some(ULTIMATE_2C_XINPUT) =>
                PadBattery::Unknown,
            power => power,
        }
    }

    fn read_pads(app: &AppHandle, targets: &[Target]) -> Option<PowerSample> {
        if paused(app) {
            return None;
        }
        let eligible = unique_hardware(targets);
        let check_vhf_xbox = targets.iter().any(|target| target.hardware == Some(VHF_XBOX_ONE_S));
        let devices = if eligible.is_empty() && !check_vhf_xbox {
            PresentDevices::default()
        } else {
            present_devices(&eligible, check_vhf_xbox, || paused(app)).unwrap_or_default()
        };
        let winrt = read_winrt(app, targets, &devices);
        let mut samples = Vec::with_capacity(targets.len());
        for target in targets {
            if paused(app) {
                return None;
            }
            if let Some(power) = devices.synthetic_battery(target.hardware) {
                samples.push((target.id, power));
                continue;
            }
            let bluetooth = target.hardware.filter(|_| !target.wired)
                .and_then(|hardware| devices.bluetooth_percent(hardware));
            let power = sampled_power(target, winrt.get(&target.id).copied(), bluetooth, || target.xinput_slot.map(read_xinput));
            samples.push((target.id, power));
        }
        (!paused(app)).then_some(samples)
    }

    fn read_xinput(slot: u32) -> PadBattery {
        let mut report = XINPUT_BATTERY_INFORMATION::default();
        let code =
            unsafe { XInputGetBatteryInformation(slot, BATTERY_DEVTYPE_GAMEPAD, &mut report) };
        xinput_report(code, report)
    }

    fn xinput_report(code: u32, report: XINPUT_BATTERY_INFORMATION) -> PadBattery {
        if code != 0 {
            return PadBattery::Unknown;
        }
        match report.BatteryType {
            BATTERY_TYPE_WIRED => PadBattery::Wired,
            BATTERY_TYPE_ALKALINE | BATTERY_TYPE_NIMH => {
                let level = match report.BatteryLevel {
                    BATTERY_LEVEL_EMPTY => BatteryLevel::Empty,
                    BATTERY_LEVEL_LOW => BatteryLevel::Low,
                    BATTERY_LEVEL_MEDIUM => BatteryLevel::Medium,
                    BATTERY_LEVEL_FULL => BatteryLevel::Full,
                    _ => return PadBattery::Unknown,
                };
                PadBattery::Level {
                    level,
                    source: XInput::XInput,
                }
            }
            _ => PadBattery::Unknown,
        }
    }

    struct WinRtApartment;

    impl Drop for WinRtApartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() };
        }
    }

    fn unique_hardware(targets: &[Target]) -> HashSet<Hardware> {
        let mut target_counts = HashMap::<Hardware, usize>::new();
        for hardware in targets.iter().filter_map(|target| target.hardware) {
            *target_counts.entry(hardware).or_default() += 1;
        }
        target_counts
            .into_iter()
            .filter_map(|(hardware, count)| (count == 1).then_some(hardware))
            .collect()
    }

    fn read_winrt(app: &AppHandle, targets: &[Target], devices: &PresentDevices) -> HashMap<u32, PadBattery> {
        if devices.containers.is_empty() || paused(app) || unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
            return HashMap::new();
        }
        let _apartment = WinRtApartment;
        let controllers = crate::devices::raw_controllers();
        let mut raw = HashMap::<Hardware, Option<RawGameController>>::new();
        for pad in controllers {
            let (Ok(vendor), Ok(product)) = (pad.HardwareVendorId(), pad.HardwareProductId())
            else {
                continue;
            };
            let hardware = (vendor, product);
            if devices.unique_container(hardware).is_some() && devices.synthetic_battery(Some(hardware)).is_none() {
                raw.entry(hardware)
                    .and_modify(|existing| *existing = None)
                    .or_insert(Some(pad));
            }
        }
        targets
            .iter()
            .filter_map(|target| {
                let hardware = target.hardware?;
                if paused(app) {
                    return None;
                }
                let report = raw.get(&hardware)?.as_ref()?.TryGetBatteryReport().ok()?;
                let status = report.Status().ok()?;
                let remaining = report
                    .RemainingCapacityInMilliwattHours()
                    .and_then(|value| value.Value())
                    .ok();
                let full = report
                    .FullChargeCapacityInMilliwattHours()
                    .and_then(|value| value.Value())
                    .ok();
                winrt_report(status, remaining, full).map(|power| (target.id, power))
            })
            .collect()
    }

    fn winrt_report(
        status: BatteryStatus,
        remaining: Option<i32>,
        full: Option<i32>,
    ) -> Option<PadBattery> {
        let charging = match status {
            BatteryStatus::NotPresent => return Some(PadBattery::NoBattery),
            BatteryStatus::Charging => true,
            BatteryStatus::Idle | BatteryStatus::Discharging => false,
            _ => return None,
        };
        let source = BatterySource::WindowsGamingInput;
        match remaining.zip(full) {
            Some((remaining, full)) if full > 0 && (0..=full).contains(&remaining) => {
                let percent = 100.0 * f64::from(remaining) / f64::from(full);
                Some(PadBattery::Percent {
                    percent,
                    charging,
                    source,
                })
            }
            _ => charging.then_some(PadBattery::Charging { source }),
        }
    }

    struct Devices(HDEVINFO);

    impl Drop for Devices {
        fn drop(&mut self) {
            let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
        }
    }

    #[derive(Default)]
    struct PresentDevices {
        containers: HashMap<Hardware, HashSet<Container>>,
        bluetooth: HashMap<Container, Option<u8>>,
        xbox_containers: HashMap<Container, bool>,
        xbox_unresolved: bool,
    }

    impl PresentDevices {
        fn record_xbox_container(&mut self, container: Container, proven_vhf: bool) {
            self.xbox_containers.entry(container)
                .and_modify(|previous| *previous |= proven_vhf)
                .or_insert(proven_vhf);
        }

        fn synthetic_battery(&self, hardware: Option<Hardware>) -> Option<PadBattery> {
            // Pathless SDL aliases cannot distinguish a real Xbox from a virtual one with the same
            // VID/PID. With a mixed or incomplete inventory, keep the existing power-reading rules.
            (hardware == Some(VHF_XBOX_ONE_S) && !self.xbox_unresolved && !self.xbox_containers.is_empty()
                && self.xbox_containers.values().all(|proven| *proven)).then_some(PadBattery::NoBattery)
        }

        // An opaque Windows Gaming Input ID or a VID/PID on its own does not identify a pad.
        fn unique_container(&self, hardware: Hardware) -> Option<&Container> {
            let containers = self.containers.get(&hardware)?;
            if containers.len() != 1 { return None; }
            containers.iter().next()
        }

        fn bluetooth_percent(&self, hardware: Hardware) -> Option<u8> {
            self.bluetooth.get(self.unique_container(hardware)?).copied().flatten()
        }

        fn record_bluetooth(&mut self, container: Container, percent: u8) {
            self.bluetooth.entry(container).and_modify(|previous| {
                if *previous != Some(percent) { *previous = None; }
            }).or_insert(Some(percent));
        }
    }

    fn present_devices(
        candidates: &HashSet<Hardware>,
        check_vhf_xbox: bool,
        stop: impl Fn() -> bool,
    ) -> Option<PresentDevices> {
        let devices = Devices(
            unsafe {
                SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_ALLCLASSES)
            }
            .ok()?,
        );
        let mut present = PresentDevices::default();
        let mut unresolved = HashSet::new();
        let mut hardware_ids = vec![0u8; 1024];
        for index in 0.. {
            if index % 32 == 0 && stop() {
                return None;
            }
            let mut data = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if let Err(error) = unsafe { SetupDiEnumDeviceInfo(devices.0, index, &mut data) } {
                if error.code() != ERROR_NO_MORE_ITEMS.to_hresult() {
                    return None;
                }
                break;
            }
            let bluetooth = bluetooth_property(devices.0, &data);
            let ids: Vec<u16> = match read_hardware_ids(devices.0, &data, &mut hardware_ids).ok()? {
                Some(length) => hardware_ids.get(..length)?.chunks_exact(2)
                    .map(|unit| u16::from_le_bytes([unit[0], unit[1]])).collect(),
                None => Vec::new(),
            };
            let mut matches = HashSet::new();
            let mut xbox = false;
            for hardware in ids.split(|&unit| unit == 0)
                .filter_map(|id| hardware_id(&String::from_utf16_lossy(id))) {
                xbox |= check_vhf_xbox && hardware == VHF_XBOX_ONE_S;
                if candidates.contains(&hardware) {
                    matches.insert(hardware);
                }
            }
            if matches.is_empty() && bluetooth.is_none() && !xbox {
                continue;
            }

            let mut container = [0; 16];
            let mut kind = DEVPROPTYPE::default();
            let mut bytes = 0;
            let result = unsafe {
                SetupDiGetDevicePropertyW(
                    devices.0,
                    &data,
                    &DEVPKEY_Device_ContainerId,
                    &mut kind,
                    Some(&mut container),
                    Some(&mut bytes),
                    0,
                )
            };
            if result.is_err() || kind != DEVPROP_TYPE_GUID || bytes != 16 || container == [0; 16] {
                unresolved.extend(matches);
                present.xbox_unresolved |= xbox;
                continue;
            }
            if xbox {
                let proven_vhf = vibeshine_container(&container) && vibeshine_parent(devices.0, &data);
                present.record_xbox_container(container, proven_vhf);
            }
            for hardware in matches {
                present.containers.entry(hardware).or_default().insert(container);
            }
            if let Some(percent) = bluetooth { present.record_bluetooth(container, percent); }
        }
        present.containers.retain(|hardware, _| !unresolved.contains(hardware));
        Some(present)
    }

    fn vibeshine_container(container: &Container) -> bool {
        container.starts_with(&VIBESHINE_CONTAINER_PREFIX) && container[15] < 16
    }

    fn vibeshine_parent(devices: HDEVINFO, data: &SP_DEVINFO_DATA) -> bool {
        let mut bytes = [0; 256];
        let mut kind = DEVPROPTYPE::default();
        let mut length = 0;
        let result = unsafe {
            SetupDiGetDevicePropertyW(devices, data, &DEVPKEY_Device_Parent, &mut kind,
                Some(&mut bytes), Some(&mut length), 0)
        };
        result.is_ok() && kind == DEVPROP_TYPE_STRING
            && bytes.get(..length as usize).is_some_and(vibeshine_parent_value)
    }

    fn vibeshine_parent_value(bytes: &[u8]) -> bool {
        let mut units = bytes.chunks_exact(2);
        if !units.remainder().is_empty() { return false; }
        let mut value: Vec<_> = units.by_ref().map(|two| u16::from_le_bytes([two[0], two[1]])).collect();
        if value.pop() != Some(0) { return false; }
        let Ok(value) = String::from_utf16(&value) else { return false; };
        let mut components = value.split('\\');
        let (Some(root), Some(hardware), Some(instance), None) =
            (components.next(), components.next(), components.next(), components.next())
        else { return false; };
        root.eq_ignore_ascii_case("ROOT") && hardware.eq_ignore_ascii_case("VIBESHINEVIRTUALGAMEPAD")
            && instance.len() == 4 && instance.bytes().all(|byte| byte.is_ascii_hexdigit())
    }

    fn bluetooth_property(devices: HDEVINFO, data: &SP_DEVINFO_DATA) -> Option<u8> {
        let mut value = [0];
        let mut kind = DEVPROPTYPE::default();
        let mut length = 0;
        unsafe { SetupDiGetDevicePropertyW(devices, data, &BLUETOOTH_BATTERY, &mut kind, Some(&mut value), Some(&mut length), 0) }.ok()?;
        (kind == DEVPROP_TYPE_BYTE && length == 1 && value[0] <= 100).then_some(value[0])
    }

    fn read_hardware_ids(
        devices: HDEVINFO,
        data: &SP_DEVINFO_DATA,
        buffer: &mut Vec<u8>,
    ) -> windows::core::Result<Option<usize>> {
        let mut kind = DEVPROPTYPE::default();
        let mut bytes = 0;
        let read = |buffer: &mut [u8], kind: &mut DEVPROPTYPE, bytes: &mut u32| unsafe {
            SetupDiGetDevicePropertyW(
                devices,
                data,
                &DEVPKEY_Device_HardwareIds,
                kind,
                Some(buffer),
                Some(bytes),
                0,
            )
        };
        match read(buffer, &mut kind, &mut bytes) {
            Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => return Ok(None),
            Err(error) if error.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => {
                buffer.resize(bytes as usize, 0);
                read(buffer, &mut kind, &mut bytes)?;
            }
            result => result?,
        }
        Ok((kind == DEVPROP_TYPE_STRING_LIST && bytes % 2 == 0).then_some(bytes as usize))
    }

    fn hardware_id(id: &str) -> Option<Hardware> {
        // Bluetooth HID prefixes the VID with its namespace, in short (02) or long (0002) form.
        fn hex_after(id: &str, prefix: &str, length: usize) -> Option<u32> {
            let rest = id.split_once(prefix)?.1;
            if rest
                .as_bytes()
                .get(length)
                .is_some_and(u8::is_ascii_hexdigit)
            {
                return None;
            }
            u32::from_str_radix(rest.get(..length)?, 16).ok()
        }

        let id = id.to_ascii_uppercase();
        let usb = || {
            Some((
                hex_after(&id, "VID_", 4)? as u16,
                hex_after(&id, "PID_", 4)? as u16,
            ))
        };
        let bluetooth = || {
            let vendor = hex_after(&id, "VID&", 8).or_else(|| hex_after(&id, "VID&", 6))?;
            // SDL and Windows hardware vendor IDs in this match use the USB-IF namespace.
            if vendor >> 16 != 2 {
                return None;
            }
            Some((vendor as u16, hex_after(&id, "PID&", 4)? as u16))
        };
        usb().or_else(bluetooth)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn ultimate_2c_receiver_never_flashes_charging_or_overrides_windows() {
            let hardware = Some(ULTIMATE_2C_XINPUT);
            for percent in [-1, 10, 40, 70, 100] {
                let target = Target { id: 1, hardware, wired: true, xinput_slot: Some(0), reported_power: sdl_power(3, percent) };
                let sample = Some((3, percent));
                let initial = live_power(hardware, false, PadBattery::Unknown, sample, None);
                assert_eq!(initial, PadBattery::Unknown);
                assert_eq!(sampled_power(&target, None, None, || Some(PadBattery::Wired)), PadBattery::Unknown);
                for remaining in [1000, 170] {
                    let win = winrt_report(BatteryStatus::Discharging, Some(remaining), Some(1000));
                    let refresh = sampled_power(&target, win, None, || panic!("real battery available"));
                    assert_eq!(Some(refresh), win);
                    assert_eq!(live_power(hardware, false, initial, sample, Some(refresh)), refresh);
                    assert_eq!(live_power(hardware, false, refresh, sample, None), refresh);
                }
            }
        }

        #[test]
        fn ultimate_2c_preserves_independent_charge_and_other_pad_reports() {
            let hardware = Some(ULTIMATE_2C_XINPUT);
            let target = Target { id: 2, hardware, wired: true, xinput_slot: None, reported_power: sdl_power(3, 100) };
            let charging = winrt_report(BatteryStatus::Charging, Some(47), Some(100)).unwrap();
            let reply = sampled_power(&target, Some(charging), None, || None);
            assert_eq!(live_power(hardware, false, PadBattery::Unknown, Some((3, 100)), Some(reply)), charging);
            assert_eq!(live_power(hardware, false, charging, Some((1, -1)), None),
                winrt_report(BatteryStatus::Discharging, Some(47), Some(100)).unwrap());
            assert_eq!(live_power(hardware, false, PadBattery::Unknown, Some((1, 30)), None), sdl_power(1, 30).unwrap());
            for other in [Some((0x2dc8, 0x301b)), Some((0x054c, 0x0ce6)), None] {
                assert_eq!(live_power(other, false, PadBattery::Unknown, Some((3, 70)), None), sdl_power(3, 70).unwrap());
            }
        }

        #[test]
        fn source_provenance_keeps_percent_levels_and_wired_distinct() {
            assert_eq!(xinput_slot(b'x', b"XInput#3"), Some(3));
            assert_eq!(xinput_slot(b'r', b"XInput#3"), None);
            assert_eq!(xinput_slot(b'x', b"XInput#4"), None);
            assert_eq!(xinput_slot(b'x', b"XInput#00"), None);

            let report = XINPUT_BATTERY_INFORMATION {
                BatteryType: BATTERY_TYPE_WIRED,
                BatteryLevel: BATTERY_LEVEL_FULL,
            };
            assert_eq!(xinput_report(0, report), PadBattery::Wired);
            assert_eq!(xinput_report(1, report), PadBattery::Unknown);
            let report = XINPUT_BATTERY_INFORMATION {
                BatteryType: BATTERY_TYPE_NIMH,
                BatteryLevel: BATTERY_LEVEL_EMPTY,
            };
            assert_eq!(
                serde_json::to_value(xinput_report(0, report)).unwrap(),
                serde_json::json!({ "kind": "level", "level": "empty", "source": "xinput" })
            );
            assert_eq!(
                winrt_report(BatteryStatus::NotPresent, Some(50), Some(100)),
                Some(PadBattery::NoBattery)
            );
            assert_eq!(winrt_report(BatteryStatus::Idle, None, Some(100)), None);
            assert_eq!(
                winrt_report(BatteryStatus::Idle, Some(101), Some(100)),
                None
            );
            assert_eq!(
                winrt_report(BatteryStatus::Charging, None, Some(100)),
                Some(PadBattery::Charging {
                    source: BatterySource::WindowsGamingInput
                })
            );
            let power = winrt_report(BatteryStatus::Idle, Some(199), Some(1000)).unwrap();
            assert_eq!(
                serde_json::to_value(power).unwrap(),
                serde_json::json!({ "kind": "percent", "percent": 19.9, "charging": false, "source": "windowsGamingInput" })
            );
        }

        #[test]
        fn hardware_identity_matches_full_fields() {
            assert_eq!(
                hardware_id(r"HID\VID_054C&PID_0CE6&REV_0001"),
                Some((0x054c, 0x0ce6))
            );
            assert_eq!(
                hardware_id(r"HID\VID&0002054C_PID&0CE6"),
                Some((0x054c, 0x0ce6))
            );
            assert_eq!(hardware_id(r"HID\VID&0001054C_PID&0CE6"), None);
            assert_eq!(hardware_id(r"HID\VID&02045e_PID&0b13"), Some((0x045e, 0x0b13)));
            assert_eq!(hardware_id(r"HID\VID&01045E_PID&0B13"), None);
            assert_eq!(hardware_id(r"HID\VID_054C0&PID_0CE6"), None);
            assert_eq!(hardware_id(r"HID\VID_054C&PID_0CE60"), None);
        }

        fn vhf_container(slot: u8) -> Container {
            let mut container = [0; 16];
            container[..15].copy_from_slice(&VIBESHINE_CONTAINER_PREFIX);
            container[15] = slot;
            container
        }

        fn windows_property(value: &str) -> Vec<u8> {
            value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
        }

        #[test]
        fn xbox_provenance_matches_the_exact_parent_and_vhf_container() {
            assert!(vibeshine_container(&vhf_container(15)));
            assert!(!vibeshine_container(&vhf_container(16)));
            let mut foreign = vhf_container(15);
            foreign[0] ^= 1;
            assert!(!vibeshine_container(&foreign));
            for parent in [r"ROOT\VIBESHINEVIRTUALGAMEPAD\0000", r"root\vibeshinevirtualgamepad\000f"] {
                assert!(vibeshine_parent_value(&windows_property(parent)));
            }
            for parent in [r"HID\VIBESHINEVIRTUALGAMEPAD\0000", r"ROOT\VIBESHINEVIRTUALGAMEPAD_TEST\0000",
                r"ROOT\VIBESHINEVIRTUALGAMEPAD\0000\OTHER", r"ROOT\VIBESHINEVIRTUALGAMEPAD\000z",
                r"USB\VID_045E&PID_02EA\0000"] {
                assert!(!vibeshine_parent_value(&windows_property(parent)));
            }
            let mut unbounded = windows_property(r"ROOT\VIBESHINEVIRTUALGAMEPAD\0000");
            unbounded.pop();
            assert!(!vibeshine_parent_value(&unbounded));
            unbounded.pop();
            assert!(!vibeshine_parent_value(&unbounded));
        }

        #[test]
        fn virtual_only_inventory_hides_xbox_power_even_with_duplicate_sdl_aliases() {
            let mut devices = PresentDevices::default();
            assert_eq!(devices.synthetic_battery(Some(VHF_XBOX_ONE_S)), None);
            let one = vhf_container(15);
            devices.record_xbox_container(one, false);
            devices.record_xbox_container(one, true);
            devices.record_xbox_container(one, false);
            assert_eq!(devices.xbox_containers.len(), 1);
            let targets = [1, 2].map(|id| Target {
                id, hardware: Some(VHF_XBOX_ONE_S), xinput_slot: None, wired: false, reported_power: None,
            });
            assert!(unique_hardware(&targets).is_empty());
            for target in &targets {
                assert_eq!(devices.synthetic_battery(target.hardware), Some(PadBattery::NoBattery));
            }
            devices.record_xbox_container(vhf_container(14), true);
            assert_eq!(devices.synthetic_battery(Some(VHF_XBOX_ONE_S)), Some(PadBattery::NoBattery));
            assert_eq!(devices.synthetic_battery(Some((0x045e, 0x0b12))), None);
            assert_eq!(devices.synthetic_battery(Some((0x054c, 0x09cc))), None);
            assert_eq!(devices.synthetic_battery(None), None);
        }

        #[test]
        fn physical_ten_percent_survives_mixed_unknown_and_detached_inventory() {
            let hardware = Some(VHF_XBOX_ONE_S);
            let physical_power = winrt_report(BatteryStatus::Discharging, Some(10), Some(100));
            let expected = PadBattery::Percent {
                percent: 10.0, charging: false, source: BatterySource::WindowsGamingInput,
            };
            let mut devices = PresentDevices::default();
            let physical = [2; 16];
            let virtual_slot = vhf_container(15);
            devices.record_xbox_container(physical, false);
            assert_eq!(devices.synthetic_battery(hardware), None);
            devices.record_xbox_container(virtual_slot, true);
            assert_eq!(devices.synthetic_battery(hardware).unwrap_or_else(||
                with_connection_power(preferred_power(physical_power, None, None), false, || None)), expected);
            devices.xbox_containers.remove(&physical);
            devices.xbox_unresolved = true;
            assert_eq!(devices.synthetic_battery(hardware), None);
            devices.xbox_unresolved = false;
            assert_eq!(devices.synthetic_battery(hardware), Some(PadBattery::NoBattery));
            devices.xbox_containers.remove(&virtual_slot);
            assert_eq!(devices.synthetic_battery(hardware), None);
            assert_eq!(with_connection_power(preferred_power(physical_power, None, None), false, || None), expected);
        }

        #[test]
        fn bluetooth_level_is_bound_to_one_physical_pad() {
            let hardware = (0x045e, 0x0b13);
            let other = (0x054c, 0x0ce6);
            let container = [1; 16];
            let mut devices = PresentDevices::default();
            devices.containers.insert(hardware, HashSet::from([container]));
            devices.containers.insert(other, HashSet::from([[2; 16]]));
            devices.record_bluetooth(container, 0);
            assert_eq!(devices.bluetooth_percent(hardware), Some(0));
            assert_eq!(devices.bluetooth_percent(other), None);
            devices.record_bluetooth(container, 0);
            assert_eq!(devices.bluetooth_percent(hardware), Some(0));
            devices.containers.get_mut(&hardware).unwrap().insert([3; 16]);
            assert_eq!(devices.bluetooth_percent(hardware), None);
            devices.containers.get_mut(&hardware).unwrap().remove(&[3; 16]);
            devices.record_bluetooth(container, 50);
            assert_eq!(devices.bluetooth_percent(hardware), None);
        }

        #[test]
        fn passive_source_preserves_known_charge_and_ignores_unknown_sdl_levels() {
            assert_eq!(sdl_power(-1, 0), None);
            assert_eq!(sdl_power(0, 0), None);
            assert_eq!(sdl_power(1, -1), None);
            assert_eq!(sdl_power(1, 101), None);
            assert_eq!(sdl_power(2, 0), Some(PadBattery::NoBattery));
            assert_eq!(sdl_power(1, 0), Some(PadBattery::Percent { percent: 0.0, charging: false, source: BatterySource::Sdl }));
            assert_eq!(sdl_power(4, -1), Some(PadBattery::Percent { percent: 100.0, charging: false, source: BatterySource::Sdl }));
            let cached = preferred_power(Some(PadBattery::NoBattery), Some(93), sdl_power(3, -1));
            assert_eq!(serde_json::to_value(cached).unwrap(), serde_json::json!({"kind":"percent","percent":93.0,"charging":true,"source":"windowsBluetooth"}));
            let winrt = winrt_report(BatteryStatus::Charging, Some(77), Some(100));
            assert_eq!(preferred_power(winrt, Some(93), sdl_power(1, 20)),
                winrt_report(BatteryStatus::Discharging, Some(77), Some(100)));
            assert_eq!(preferred_power(None, Some(93), sdl_power(1, 20)), sdl_power(1, 20));
            assert_eq!(preferred_power(None, None, None), None);
        assert_eq!(preferred_power(winrt, None, sdl_power(3, 15)),
            winrt.map(|power| match power { PadBattery::Percent { percent, source, .. } => PadBattery::Percent { percent, charging: true, source }, other => other }));
            let charging = Some(PadBattery::Charging { source: BatterySource::WindowsGamingInput });
            assert_eq!(preferred_power(charging, None, sdl_power(2, -1)), charging);
            assert_eq!(with_connection_power(None, true, || None), PadBattery::Wired);
            assert_eq!(with_connection_power(sdl_power(2, -1), false, || None), PadBattery::NoBattery);
            let low = PadBattery::Level { level: BatteryLevel::Low, source: XInput::XInput };
            assert_eq!(with_connection_power(sdl_power(2, -1), false, || Some(low)), low);
            assert_eq!(with_connection_power(winrt, true, || unreachable!()), winrt.unwrap());
        }

        #[test]
        fn live_power_follows_charging_without_a_level_change() {
            let usb = Some((0x054c, 0x0ce6));
            let stale = winrt_report(BatteryStatus::Charging, Some(10), Some(100)).unwrap();
            let charging = live_power(usb, true, stale, Some((3, 5)), None);
            assert_eq!(charging, sdl_power(3, 5).unwrap());
            assert_eq!(live_power(usb, true, charging, Some((1, 5)), None), sdl_power(1, 5).unwrap());
            assert_eq!(live_power(usb, true, charging, Some((4, -1)), None), sdl_power(4, -1).unwrap());
            assert_eq!(live_power(usb, true, charging, None, None), charging);
            assert_eq!(live_power(Some(VHF_XBOX_ONE_S), false, PadBattery::Unknown, Some((1, 10)), None), PadBattery::Unknown);
            assert_eq!(live_power(None, false, stale, Some((1, 15)), None),
                winrt_report(BatteryStatus::Discharging, Some(10), Some(100)).unwrap());
        }

        #[test]
        fn on_battery_without_level_clears_only_the_charging_flag() {
            let disconnected = Some((1, -1));
            let charging = sdl_power(3, 5).unwrap();
            let unplugged = sdl_power(1, 5).unwrap();
            let no_level = PadBattery::Charging { source: BatterySource::WindowsGamingInput };
            let stale = winrt_report(BatteryStatus::Charging, Some(77), Some(100));
            let measured = winrt_report(BatteryStatus::Discharging, Some(77), Some(100)).unwrap();
            for sony in [false, true] {
                assert_eq!(live_power(None, sony, charging, disconnected, None), unplugged);
                assert_eq!(live_power(None, sony, unplugged, disconnected, Some(no_level)), unplugged);
                assert_eq!(live_power(None, sony, unplugged, disconnected, stale), measured);
                assert_eq!(live_power(None, sony, no_level, disconnected, None), PadBattery::Unknown);
                assert_eq!(live_power(None, sony, PadBattery::Unknown, disconnected, None), PadBattery::Unknown);
            }
        }

        #[test]
        fn charged_beats_a_stale_windows_percentage_without_guessing_on_invalid_reports() {
            let stale = winrt_report(BatteryStatus::Charging, Some(10), Some(100)).unwrap();
            let full = PadBattery::Percent { percent: 100.0, charging: false, source: BatterySource::Sdl };
            for sample in [(4, -1), (4, 100)] {
                assert_eq!(live_power(None, false, stale, Some(sample), None), full);
                assert_eq!(live_power(None, false, full, Some(sample), Some(stale)), full);
                assert_eq!(live_power(Some(VHF_XBOX_ONE_S), false, stale, Some(sample), None), stale);
            }
            for sample in [(-1, -1), (0, 0), (0, -1), (1, -2), (1, 101), (4, 5), (4, 101)] {
                assert_eq!(live_power(None, false, stale, Some(sample), None), stale);
                assert_eq!(live_power(None, true, stale, Some(sample), None), stale);
            }
        }

        #[test]
        fn recent_power_survives_one_unknown_without_refreshing_its_age() {
            let now = Instant::now();
            let mut history = RecentChargeReadings::default();
            let zero = PadBattery::Percent { percent: 0.0, charging: false, source: BatterySource::Sdl };
            let empty = PadBattery::Level { level: BatteryLevel::Empty, source: XInput::XInput };
            history.observe(now, &mut vec![(1, zero), (2, empty)]);
            let mut miss = vec![(1, PadBattery::Unknown), (2, PadBattery::Unknown), (3, PadBattery::Unknown)];
            history.observe(now + SAMPLE_INTERVAL, &mut miss);
            assert_eq!(miss, vec![(1, zero), (2, empty), (3, PadBattery::Unknown)]);
            history.observe(now + Duration::from_secs(75), &mut vec![(1, PadBattery::Unknown)]);
            assert!(history.expire_misses(now + Duration::from_secs(89)).is_empty());
            let mut updates = history.expire_misses(now + MISSED_SAMPLE_MAX_AGE);
            updates.sort_by_key(|(id, _)| *id);
            assert_eq!(updates, vec![(1, PadBattery::Unknown), (2, PadBattery::Unknown)]);
            assert!(history.expire_misses(now + MISSED_SAMPLE_MAX_AGE).is_empty());
        }

        #[test]
        fn recent_power_never_overrides_an_explicit_or_untrusted_reading() {
            let now = Instant::now();
            let mut history = RecentChargeReadings::default();
            let measured = PadBattery::Percent { percent: 55.0, charging: false, source: BatterySource::WindowsGamingInput };
            for (id, replacement) in [PadBattery::Wired, PadBattery::NoBattery,
                PadBattery::Charging { source: BatterySource::Sdl },
                PadBattery::Percent { percent: 60.0, charging: true, source: BatterySource::Sdl },
                PadBattery::Percent { percent: 90.0, charging: false, source: BatterySource::WindowsBluetooth },
            ].into_iter().enumerate() {
                let id = id as u32;
                history.observe(now, &mut vec![(id, measured)]);
                let mut sample = vec![(id, replacement)];
                history.observe(now + Duration::from_secs(5), &mut sample);
                assert_eq!(sample, vec![(id, replacement)]);
                let mut unknown = vec![(id, PadBattery::Unknown)];
                history.observe(now + SAMPLE_INTERVAL, &mut unknown);
                assert_eq!(unknown, vec![(id, PadBattery::Unknown)]);
            }
        }

        #[test]
        fn elapsed_interval_requires_sixty_seconds() {
            let now = Instant::now();
            let reader = BatteryReader {
                last_read: Some(now),
                ..Default::default()
            };
            assert!(!reader.due(now + Duration::from_secs(59)));
            assert!(reader.due(now + Duration::from_secs(60)));
            assert!(BatteryReader::default().due(now));
        }
    }
}
