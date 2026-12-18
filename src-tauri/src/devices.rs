//! Request 104: Settings › System › Devices.
//! The game controllers connected to the PC, of any kind and over any link (pads, wheels, flight
//! sticks, arcade sticks, guitars; Bluetooth, 2.4 GHz receivers, cable), and Bluetooth itself:
//! a scan that reports devices as they are found, pairing (a keyboard's passkey included) and
//! unpairing. Windows does the work; Aster only asks and shows what happens.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Controller {
    pub id: String,
    pub name: String,
    pub vendor_id: u16,
    pub product_id: u16,
    /// gamepad · wheel · flightStick · arcadeStick · guitar · other
    pub kind: &'static str,
    /// bluetooth · wireless (a receiver, such as 2.4 GHz) · wired
    pub connection: &'static str,
    /// The paired Bluetooth device behind this controller, when there is one: what unpairing needs.
    pub bluetooth_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NearbyDevice {
    pub id: String,
    pub name: String,
    /// gamepad · keyboard · mouse · headphones · headset · speaker · microphone · phone · computer
    /// · watch · tv · printer · other
    pub kind: &'static str,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PinPrompt {
    /// display: type it on the device · confirm: check it matches · enter: the device shows it
    pub mode: &'static str,
    pub pin: Option<String>,
    pub name: String,
}

/// Bluetooth class of device: the major class, and the minor class as Windows reports it (6 bits).
fn classic_kind(major: u32, minor: u32) -> &'static str {
    match major {
        1 => "computer",
        2 => "phone",
        4 => match minor {
            1 | 2 => "headset",
            4 => "microphone",
            6 => "headphones",
            5 | 7 | 8 | 10 => "speaker",
            14 | 15 => "tv",
            18 => "gamepad",
            _ => "speaker",
        },
        5 => match (minor >> 4 & 3, minor & 0xf) {
            (_, 1 | 2) => "gamepad",
            (1 | 3, _) => "keyboard",
            (2, _) => "mouse",
            _ => "other",
        },
        6 => "printer",
        7 => "watch",
        8 => "gamepad",
        _ => "other",
    }
}

/// Bluetooth LE appearance: the category (appearance >> 6) and its subcategory (appearance & 0x3f).
fn le_kind(category: u32, subcategory: u32) -> &'static str {
    match category {
        1 => "phone",
        2 => "computer",
        3 => "watch",
        5 | 0x1f => "tv",
        0x0f => match subcategory {
            1 => "keyboard",
            2 => "mouse",
            3 | 4 => "gamepad",
            _ => "other",
        },
        0x21 => "speaker",
        0x22 => "microphone",
        0x25 => match subcategory {
            2 => "headset",
            _ => "headphones",
        },
        _ => "other",
    }
}

/// A HID interface path names the bus it came over: Bluetooth classic HID ({00001124…}) or
/// HID over GATT ({00001812…}).
fn hid_over_bluetooth(interface: &str) -> bool {
    let path = interface.to_ascii_lowercase();
    path.contains("{00001124-0000-1000-8000-00805f9b34fb}")
        || path.contains("{00001812-0000-1000-8000-00805f9b34fb}")
}

fn controller_kind(name: &str, wheel: bool, flight: bool, arcade: bool, gamepad: bool) -> &'static str {
    let lower = name.to_lowercase();
    if lower.contains("guitar") || lower.contains("chitarra") {
        "guitar"
    } else if wheel {
        "wheel"
    } else if flight {
        "flightStick"
    } else if arcade {
        "arcadeStick"
    } else if gamepad {
        "gamepad"
    } else {
        "other"
    }
}

/// What a failed pairing tells the player, as English source for the UI's `errorText`.
/// A paired Bluetooth device's own node, `BTHENUM\Dev_<address>\…` or `BTHLE\Dev_<address>\…`:
/// its address, and whether it is Low Energy.
fn bluetooth_node_address(id: &str) -> Option<(u64, bool)> {
    let upper = id.to_ascii_uppercase();
    let (low_energy, rest) = if let Some(rest) = upper.strip_prefix("BTHLE\\DEV_") {
        (true, rest)
    } else {
        (false, upper.strip_prefix("BTHENUM\\DEV_")?)
    };
    let hex = rest.get(..12)?;
    if rest.as_bytes().get(12) != Some(&b'\\') || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((u64::from_str_radix(hex, 16).ok()?, low_energy))
}

/// A controller on its own 2.4 GHz receiver looks like a cable to Windows: its product name says otherwise.
fn says_wireless(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["wireless", "receiver", "dongle", "2.4g", "2,4g", "2.4 g", "2,4 g"].iter().any(|word| name.contains(word))
}

/// XInput's own interface of a pad (`…&IG_01…`): the pad's name in Windows Gaming Input is then
/// Windows' generic «Xbox 360 controller», not the pad's.
fn xinput_interface(id: &str) -> bool {
    id.to_ascii_uppercase().contains("&IG_")
}

/// What a controller row keeps to unpair its device later: `le:<address>` or `classic:<address>`.
fn bluetooth_token(address: u64, low_energy: bool) -> String {
    format!("{}:{address:012x}", if low_energy { "le" } else { "classic" })
}

fn bluetooth_token_address(token: &str) -> Option<(u64, bool)> {
    let (low_energy, hex) = if let Some(hex) = token.strip_prefix("le:") {
        (true, hex)
    } else {
        (false, token.strip_prefix("classic:")?)
    };
    (hex.len() == 12).then(|| u64::from_str_radix(hex, 16).ok()).flatten().map(|address| (address, low_energy))
}

fn pairing_error(status: i32) -> &'static str {
    match status {
        1 => "The device is not ready to pair. Put it in pairing mode and try again.",
        4 | 8 | 9 | 13 | 17 => "The device refused the pairing. Put it in pairing mode and try again.",
        7 => "The device did not answer in time. Put it in pairing mode and try again.",
        14 => "Pairing was cancelled.",
        15 => "Windows is already pairing a device. Wait a moment and try again.",
        _ => "Windows could not pair this device. Put it in pairing mode and try again.",
    }
}

#[cfg(windows)]
pub use native::{bluetooth_pair, bluetooth_pin, bluetooth_scan, bluetooth_scan_stop, bluetooth_unpair, controllers};
#[cfg(windows)]
pub(crate) use native::raw_controllers;

#[cfg(not(windows))]
pub fn controllers() -> Result<Vec<Controller>, String> {
    Ok(Vec::new())
}
#[cfg(not(windows))]
pub fn bluetooth_scan(_app: tauri::AppHandle) -> Result<(), String> {
    Err("Bluetooth is only available on Windows.".into())
}
#[cfg(not(windows))]
pub fn bluetooth_scan_stop() {}
#[cfg(not(windows))]
pub fn bluetooth_pair(_app: tauri::AppHandle, _id: String) -> Result<(), String> {
    Err("Bluetooth is only available on Windows.".into())
}
#[cfg(not(windows))]
pub fn bluetooth_unpair(_id: String) -> Result<(), String> {
    Err("Bluetooth is only available on Windows.".into())
}
#[cfg(not(windows))]
pub fn bluetooth_pin(_pin: Option<String>) {}

#[cfg(windows)]
mod native {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;
    use tauri::{AppHandle, Emitter};
    use windows::core::{Interface, GUID, HSTRING, IInspectable};
    use windows::Devices::Bluetooth::{BluetoothDevice, BluetoothLEDevice};
    use windows::Devices::Enumeration::{
        DeviceInformation, DeviceInformationCustomPairing, DeviceInformationKind,
        DeviceInformationUpdate, DevicePairingKinds, DevicePairingRequestedEventArgs,
        DevicePairingResultStatus, DeviceUnpairingResultStatus, DeviceWatcher,
    };
    use windows_collections::IIterable;
    use windows::Foundation::{EventHandler, IReference, TypedEventHandler};
    use windows::Gaming::Input::{
        ArcadeStick, FlightStick, Gamepad, IGameController, RacingWheel, RawGameController,
    };
    use windows::Win32::System::Com::CoIncrementMTAUsage;

    const CLASSIC: &str = "{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}";
    const LOW_ENERGY: &str = "{bb7bb05e-5972-42b5-94fc-76eaa7084d49}";
    const HID_CLASS: &str = "{4d1e55b2-f16f-11cf-88cb-001111000030}";

    /// One multithreaded apartment for the life of Aster: the scan's watcher and the pairing
    /// handler outlive the call that started them, so no call may tear the apartment down.
    struct Apartment;
    impl Apartment {
        fn enter() -> Self {
            static MTA: OnceLock<bool> = OnceLock::new();
            MTA.get_or_init(|| unsafe { CoIncrementMTAUsage() }.is_ok());
            Apartment
        }
    }

    fn text(error: windows::core::Error) -> String {
        error.message().to_string()
    }

    fn properties(names: &[&str]) -> IIterable<HSTRING> {
        IIterable::from(names.iter().map(|name| HSTRING::from(*name)).collect::<Vec<_>>())
    }

    fn property(info: &DeviceInformation, name: &str) -> Option<IInspectable> {
        info.Properties().ok()?.Lookup(&HSTRING::from(name)).ok()
    }

    fn number(value: Option<IInspectable>) -> Option<u32> {
        let value = value?;
        value.cast::<IReference<u32>>().and_then(|v| v.Value())
            .or_else(|_| value.cast::<IReference<u16>>().and_then(|v| v.Value()).map(u32::from))
            .or_else(|_| value.cast::<IReference<u8>>().and_then(|v| v.Value()).map(u32::from))
            .or_else(|_| value.cast::<IReference<i32>>().and_then(|v| v.Value()).map(|v| v as u32))
            .ok()
    }


    fn guid(value: Option<IInspectable>) -> Option<GUID> {
        value?.cast::<IReference<GUID>>().and_then(|v| v.Value()).ok()
    }

    fn find(aqs: &str, names: &[&str]) -> Vec<DeviceInformation> {
        DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(&HSTRING::from(aqs), &properties(names))
            .and_then(|operation| operation.join())
            .map(|found| found.into_iter().collect())
            .unwrap_or_default()
    }

    fn find_kind(aqs: &str, names: &[&str], kind: DeviceInformationKind) -> Vec<DeviceInformation> {
        DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(&HSTRING::from(aqs), &properties(names), kind)
        .and_then(|operation| operation.join())
        .map(|found| found.into_iter().collect())
        .unwrap_or_default()
    }

    /// Windows fills its list of game controllers only once something listens for them.
    pub(crate) fn raw_controllers() -> Vec<RawGameController> {
        static LISTENING: OnceLock<bool> = OnceLock::new();
        let read = || RawGameController::RawGameControllers().map(|list| list.into_iter().collect::<Vec<_>>()).unwrap_or_default();
        // The first subscribed controller can arrive after the initial query. Wake on its
        // event so callers get the live report without delaying an already populated list.
        let mut initial = None;
        LISTENING.get_or_init(|| {
            let (sender, receiver) = mpsc::sync_channel(1);
            let listening = RawGameController::RawGameControllerAdded(&EventHandler::new(move |_, _| {
                let _ = sender.try_send(());
                Ok(())
            })).is_ok();
            if listening { initial = Some(receiver); }
            listening
        });
        let mut list = read();
        if list.is_empty() {
            if let Some(initial) = initial {
                let _ = initial.recv_timeout(Duration::from_millis(1200));
                list = read();
            }
        }
        list
    }

    struct HidInterface {
        vendor: u16,
        product: u16,
        bluetooth: bool,
        /// A joystick, gamepad or multi-axis controller (HID usage page 1, usage 4, 5 or 8).
        game: bool,
        container: Option<GUID>,
        name: String,
        id: String,
    }

    struct BluetoothNode {
        name: String,
        address: u64,
        low_energy: bool,
    }

    /// The paired Bluetooth devices, by container, with their own name and address. Device nodes answer
    /// at once; asking the association endpoints instead waits for a radio inquiry, about 30 s.
    fn bluetooth_nodes() -> HashMap<GUID, BluetoothNode> {
        find_kind(&format!("System.Devices.ClassGuid:=\"{CLASSIC}\""), &["System.Devices.ContainerId"], DeviceInformationKind::Device)
            .into_iter()
            .filter_map(|info| {
                let (address, low_energy) = bluetooth_node_address(&info.Id().ok()?.to_string())?;
                let container = guid(property(&info, "System.Devices.ContainerId"))?;
                Some((container, BluetoothNode { name: info.Name().map(|n| n.to_string()).unwrap_or_default(), address, low_energy }))
            })
            .collect()
    }

    /// The name Windows gives the whole device, as in Settings › Bluetooth & devices: for a pad on its own
    /// 2.4 GHz receiver this is the product («8BitDo Ultimate 2C Wireless Controller»), while its XInput
    /// interface is only «HID-compliant game controller» and Windows Gaming Input says «Xbox 360 controller».
    fn container_name(container: GUID) -> Option<String> {
        let d = container.data4;
        let id = format!("{{{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}}}",
            container.data1, container.data2, container.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]);
        DeviceInformation::CreateFromIdAsyncWithKindAndAdditionalProperties(&HSTRING::from(id), &properties(&[]), DeviceInformationKind::DeviceContainer)
            .and_then(|operation| operation.join())
            .and_then(|info| info.Name())
            .map(|name| name.to_string())
            .ok()
            .filter(|name| !name.trim().is_empty())
    }

    pub fn controllers() -> Result<Vec<Controller>, String> {
        let _apartment = Apartment::enter();
        let hid = find(
            &format!("System.Devices.InterfaceClassGuid:=\"{HID_CLASS}\" AND System.Devices.InterfaceEnabled:=System.StructuredQueryType.Boolean#True"),
            &["System.DeviceInterface.Hid.VendorId", "System.DeviceInterface.Hid.ProductId", "System.DeviceInterface.Hid.UsagePage", "System.DeviceInterface.Hid.UsageId", "System.Devices.ContainerId"],
        )
        .into_iter()
        .filter_map(|info| {
            let id = info.Id().ok()?.to_string();
            let page = number(property(&info, "System.DeviceInterface.Hid.UsagePage"));
            let usage = number(property(&info, "System.DeviceInterface.Hid.UsageId"));
            Some(HidInterface {
                vendor: number(property(&info, "System.DeviceInterface.Hid.VendorId"))? as u16,
                product: number(property(&info, "System.DeviceInterface.Hid.ProductId"))? as u16,
                bluetooth: hid_over_bluetooth(&id),
                game: page == Some(1) && matches!(usage, Some(4 | 5 | 8)),
                container: guid(property(&info, "System.Devices.ContainerId")),
                name: info.Name().map(|n| n.to_string()).unwrap_or_default(),
                id,
            })
        })
        .collect::<Vec<_>>();
        let nodes = bluetooth_nodes();
        let node_of = |interface: &HidInterface| interface.bluetooth.then(|| interface.container.and_then(|c| nodes.get(&c))).flatten();
        let token = |node: &BluetoothNode| bluetooth_token(node.address, node.low_energy);

        let mut used = vec![false; hid.len()];
        let mut found = Vec::new();
        for raw in raw_controllers() {
            let (Ok(vendor), Ok(product)) = (raw.HardwareVendorId(), raw.HardwareProductId()) else { continue };
            // Steam Input's virtual pad stands in for a real one already listed.
            if vendor == 0x28de && product == 0x11ff {
                continue;
            }
            let wireless = raw.IsWireless().unwrap_or(false);
            let name = raw.DisplayName().map(|n| n.to_string()).unwrap_or_default();
            let controller = raw.cast::<IGameController>().ok();
            let is = |test: fn(&IGameController) -> bool| controller.as_ref().is_some_and(test);
            let kind = controller_kind(
                &name,
                is(|c| RacingWheel::FromGameController(c).is_ok()),
                is(|c| FlightStick::FromGameController(c).is_ok()),
                is(|c| ArcadeStick::FromGameController(c).is_ok()),
                is(|c| Gamepad::FromGameController(c).is_ok()),
            );
            let exact = hid.iter().enumerate()
                .filter(|(n, h)| !used[*n] && h.game && h.vendor == vendor && h.product == product)
                .max_by_key(|(_, h)| h.bluetooth == wireless)
                .map(|(n, _)| n);
            // An Xbox pad reaches Windows Gaming Input through XInput, under Microsoft's generic
            // product and name: its own HID interface on a paired Bluetooth link says which pad it is.
            let matched = exact.or_else(|| {
                (vendor == 0x045e && exact.is_none())
                    .then(|| hid.iter().enumerate().find(|(n, h)| !used[*n] && h.vendor == 0x045e && node_of(h).is_some()).map(|(n, _)| n))
                    .flatten()
            });
            let interface = matched.map(|n| { used[n] = true; &hid[n] });
            let node = interface.and_then(node_of);
            let (vendor_id, product_id) = interface.filter(|_| exact.is_none()).map_or((vendor, product), |h| (h.vendor, h.product));
            let xinput = interface.is_some_and(|h| xinput_interface(&h.id));
            let device = interface.filter(|_| xinput && node.is_none()).and_then(|h| h.container).and_then(container_name);
            let name = [node.map(|b| b.name.clone()), device, (!xinput).then(|| name.clone()), interface.map(|h| h.name.clone()), Some(name)]
                .into_iter().flatten().find(|n| !n.trim().is_empty()).unwrap_or_default();
            let connection = if interface.is_some_and(|h| h.bluetooth) { "bluetooth" } else if wireless || says_wireless(&name) { "wireless" } else { "wired" };
            found.push(Controller {
                id: raw.NonRoamableId().map(|id| id.to_string()).unwrap_or_else(|_| format!("{vendor:04x}:{product:04x}:{}", found.len())),
                name,
                vendor_id,
                product_id,
                kind,
                connection,
                bluetooth_id: node.map(token),
            });
        }
        // Game controllers Windows Gaming Input does not report still show, from their HID interface.
        for (n, interface) in hid.iter().enumerate() {
            if !interface.game || used[n] || found.iter().any(|c: &Controller| c.vendor_id == interface.vendor && c.product_id == interface.product) {
                continue;
            }
            let node = node_of(interface);
            found.push(Controller {
                id: interface.id.clone(),
                name: node.map(|b| b.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| interface.name.clone()),
                vendor_id: interface.vendor,
                product_id: interface.product,
                kind: controller_kind(&interface.name, false, false, false, false),
                connection: if interface.bluetooth { "bluetooth" } else if says_wireless(&interface.name) { "wireless" } else { "wired" },
                bluetooth_id: node.map(token),
            });
        }
        Ok(found)
    }
    static SCAN: Mutex<Option<DeviceWatcher>> = Mutex::new(None);
    static GENERATION: AtomicU64 = AtomicU64::new(0);

    fn nearby(info: &DeviceInformation) -> Option<NearbyDevice> {
        let name = info.Name().ok()?.to_string();
        if name.trim().is_empty() {
            return None;
        }
        let major = number(property(info, "System.Devices.Aep.Bluetooth.Cod.Major"));
        let kind = match major {
            Some(major) if major != 0 => classic_kind(major, number(property(info, "System.Devices.Aep.Bluetooth.Cod.Minor")).unwrap_or(0)),
            _ => le_kind(
                number(property(info, "System.Devices.Aep.Bluetooth.Le.Appearance.Category")).unwrap_or(0),
                number(property(info, "System.Devices.Aep.Bluetooth.Le.Appearance.Subcategory")).unwrap_or(0),
            ),
        };
        Some(NearbyDevice { id: info.Id().ok()?.to_string(), name, kind })
    }

    fn container_of(info: &DeviceInformation) -> Option<GUID> {
        guid(property(info, "System.Devices.Aep.ContainerId"))
    }

    /// What the search has seen. A device that answers both as classic Bluetooth and as Low Energy has
    /// two endpoints in one container: only one of them is shown.
    #[derive(Default)]
    struct ScanState {
        seen: HashMap<String, DeviceInformation>,
        shown: HashMap<GUID, String>,
    }

    impl ScanState {
        /// Whether this endpoint is the one shown for its device.
        fn show(&mut self, id: &str, info: &DeviceInformation) -> bool {
            match container_of(info) {
                Some(container) => self.shown.entry(container).or_insert_with(|| id.to_string()) == id,
                None => true,
            }
        }
    }

    fn stop_scan(scan: &mut Option<DeviceWatcher>) -> u64 {
        // Invalidate callbacks before asking WinRT to stop the old watcher.
        let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(watcher) = scan.take() {
            let _ = watcher.Stop();
        }
        generation
    }

    pub fn bluetooth_scan_stop() {
        let mut scan = SCAN.lock().unwrap_or_else(|e| e.into_inner());
        stop_scan(&mut scan);
    }

    /// Keeps discovering while the panel is open. EnumerationCompleted is only the end of the
    /// first batch, so the watcher continues delivering additions, changes and removals.
    pub fn bluetooth_scan(app: AppHandle) -> Result<(), String> {
        let _apartment = Apartment::enter();
        let mut scan = SCAN.lock().unwrap_or_else(|e| e.into_inner());
        let generation = stop_scan(&mut scan);
        let watcher = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
            &HSTRING::from(format!("(System.Devices.Aep.ProtocolId:=\"{CLASSIC}\" OR System.Devices.Aep.ProtocolId:=\"{LOW_ENERGY}\") AND System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#False")),
            &properties(&[
                "System.Devices.Aep.Bluetooth.Cod.Major", "System.Devices.Aep.Bluetooth.Cod.Minor",
                "System.Devices.Aep.Bluetooth.Le.Appearance.Category", "System.Devices.Aep.Bluetooth.Le.Appearance.Subcategory",
                "System.Devices.Aep.IsPaired", "System.Devices.Aep.ContainerId",
            ]),
            DeviceInformationKind::AssociationEndpoint,
        ).map_err(text)?;
        let state: std::sync::Arc<Mutex<ScanState>> = Default::default();
        let (added_app, added_state) = (app.clone(), state.clone());
        watcher.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(move |_, info| {
            if GENERATION.load(Ordering::SeqCst) != generation { return Ok(()); }
            if let (Some(info), Some(id)) = (info.as_ref(), info.as_ref().and_then(|info| info.Id().ok())) {
                let id = id.to_string();
                let mut state = added_state.lock().unwrap_or_else(|e| e.into_inner());
                let shown = state.show(&id, info);
                state.seen.insert(id, info.clone());
                drop(state);
                if let Some(device) = shown.then(|| nearby(info)).flatten() {
                    let _ = added_app.emit("aster-bluetooth-found", &device);
                }
            }
            Ok(())
        })).map_err(text)?;
        let (updated_app, updated_state) = (app.clone(), state.clone());
        watcher.Updated(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, update| {
            if GENERATION.load(Ordering::SeqCst) != generation { return Ok(()); }
            if let Some(update) = update.as_ref() {
                let id = update.Id().map(|id| id.to_string()).unwrap_or_default();
                let mut state = updated_state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(info) = state.seen.get_mut(&id).map(|info| { let _ = info.Update(update); info.clone() }) else { return Ok(()) };
                let shown = state.show(&id, &info);
                drop(state);
                if let Some(device) = shown.then(|| nearby(&info)).flatten() {
                    let _ = updated_app.emit("aster-bluetooth-found", &device);
                }
            }
            Ok(())
        })).map_err(text)?;
        let removed_app = app.clone();
        watcher.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, update| {
            if GENERATION.load(Ordering::SeqCst) != generation { return Ok(()); }
            if let Some(id) = update.as_ref().and_then(|update| update.Id().ok()) {
                let id = id.to_string();
                let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
                let container = state.seen.remove(&id).as_ref().and_then(container_of);
                match container {
                    // A hidden twin went away: nothing on screen changes.
                    Some(container) if state.shown.get(&container) != Some(&id) => {}
                    Some(container) => {
                        state.shown.remove(&container);
                        let _ = removed_app.emit("aster-bluetooth-lost", id);
                        // The device's other endpoint, if it still answers, takes its place.
                        let twin = state.seen.iter().find(|(_, info)| container_of(info) == Some(container)).map(|(id, info)| (id.clone(), info.clone()));
                        if let Some((twin, info)) = twin {
                            state.shown.insert(container, twin);
                            if let Some(device) = nearby(&info) {
                                let _ = removed_app.emit("aster-bluetooth-found", &device);
                            }
                        }
                    }
                    None => { let _ = removed_app.emit("aster-bluetooth-lost", id); }
                }
            }
            Ok(())
        })).map_err(text)?;        let stopped_app = app.clone();
        watcher.Stopped(&TypedEventHandler::<DeviceWatcher, IInspectable>::new(move |_, _| {
            if GENERATION.load(Ordering::SeqCst) == generation {
                let _ = stopped_app.emit("aster-bluetooth-scan", false);
            }
            Ok(())
        })).map_err(text)?;
        let _ = app.emit("aster-bluetooth-scan", true);
        watcher.Start().map_err(text)?;
        *scan = Some(watcher);
        Ok(())
    }

    static PIN_ANSWER: Mutex<Option<mpsc::Sender<Option<String>>>> = Mutex::new(None);

    /// The passkey the player typed for a device that asked for one, or `None` to cancel.
    pub fn bluetooth_pin(pin: Option<String>) {
        if let Some(answer) = PIN_ANSWER.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = answer.send(pin);
        }
    }

    fn requested(app: &AppHandle, name: &str, args: &DevicePairingRequestedEventArgs) -> windows::core::Result<()> {
        let kind = args.PairingKind()?;
        let pin = args.Pin().ok().map(|p| p.to_string()).filter(|p| !p.is_empty());
        if kind == DevicePairingKinds::ConfirmOnly {
            return args.Accept();
        }
        if kind == DevicePairingKinds::DisplayPin || kind == DevicePairingKinds::ConfirmPinMatch {
            let mode = if kind == DevicePairingKinds::DisplayPin { "display" } else { "confirm" };
            let _ = app.emit("aster-bluetooth-pin", PinPrompt { mode, pin, name: name.to_owned() });
            return args.Accept();
        }
        if kind == DevicePairingKinds::ProvidePin {
            let deferral = args.GetDeferral()?;
            let (sender, answer) = mpsc::channel();
            *PIN_ANSWER.lock().unwrap_or_else(|e| e.into_inner()) = Some(sender);
            let _ = app.emit("aster-bluetooth-pin", PinPrompt { mode: "enter", pin: None, name: name.to_owned() });
            let args = args.clone();
            std::thread::spawn(move || {
                if let Ok(Some(pin)) = answer.recv_timeout(Duration::from_secs(120)) {
                    let _ = args.AcceptWithPin(&HSTRING::from(pin.trim()));
                }
                let _ = deferral.Complete();
            });
            return Ok(());
        }
        Ok(())
    }

    /// Pairs a device found by the scan. Keyboards show or ask for a passkey through
    /// `aster-bluetooth-pin`; the call returns when Windows has finished.
    pub fn bluetooth_pair(app: AppHandle, id: String) -> Result<(), String> {
        bluetooth_scan_stop();
        let _apartment = Apartment::enter();
        // A pad's first pairing often ends in Windows' generic «Failed» (19) and the same request a moment
        // later pairs at once (Andrea, 9 Dec; log 11:49: 19, then 0 eight seconds later): Aster asks again
        // by itself before saying anything went wrong.
        let mut attempt = 0;
        loop {
            attempt += 1;
            let result = pair_once(&app, &id);
            match result {
                Err(PairFailure::Status(status)) if status == DevicePairingResultStatus::Failed.0 && attempt < PAIR_ATTEMPTS => {
                    std::thread::sleep(Duration::from_millis(1500));
                }
                Err(PairFailure::Status(status)) => return Err(pairing_error(status).into()),
                Err(PairFailure::Text(text)) => return Err(text),
                Ok(()) => return Ok(()),
            }
        }
    }

    const PAIR_ATTEMPTS: u32 = 3;

    enum PairFailure {
        Status(i32),
        Text(String),
    }

    fn pair_once(app: &AppHandle, id: &str) -> Result<(), PairFailure> {
        let app = app.clone();
        let info = pairing_device("pair", id).map_err(PairFailure::Text)?;
        let name = info.Name().map(|n| n.to_string()).unwrap_or_default();
        let status = (|| {
            let custom = info.Pairing()?.Custom()?;
            let prompt_name = name.clone();
            let token = custom.PairingRequested(&TypedEventHandler::<DeviceInformationCustomPairing, DevicePairingRequestedEventArgs>::new(
                move |_, args| match args.as_ref() {
                    Some(args) => requested(&app, &prompt_name, args),
                    None => Ok(()),
                },
            ))?;
            let kinds = DevicePairingKinds(
                DevicePairingKinds::ConfirmOnly.0 | DevicePairingKinds::DisplayPin.0 | DevicePairingKinds::ProvidePin.0 | DevicePairingKinds::ConfirmPinMatch.0,
            );
            let result = custom.PairAsync(kinds).and_then(|op| op.join());
            let _ = custom.RemovePairingRequested(token);
            PIN_ANSWER.lock().unwrap_or_else(|e| e.into_inner()).take();
            result.and_then(|result| result.Status()).map(|status| status.0)
        })();
        let status = record_pairing_status("pair", &name, status).map_err(PairFailure::Text)?;
        if status == DevicePairingResultStatus::Paired.0 || status == DevicePairingResultStatus::AlreadyPaired.0 {
            Ok(())
        } else {
            Err(PairFailure::Status(status))
        }
    }

    pub fn bluetooth_unpair(id: String) -> Result<(), String> {
        let _apartment = Apartment::enter();
        let info = match bluetooth_token_address(&id) {
            Some((address, low_energy)) => paired_by_address(address, low_energy)?,
            None => pairing_device("unpair", &id)?,
        };
        let name = info.Name().map(|n| n.to_string()).unwrap_or_default();
        let status = info.Pairing().and_then(|pairing| pairing.UnpairAsync()).and_then(|op| op.join())
            .and_then(|result| result.Status()).map(|status| status.0);
        let status = record_pairing_status("unpair", &name, status)?;
        if status == DeviceUnpairingResultStatus::Unpaired.0 || status == DeviceUnpairingResultStatus::AlreadyUnpaired.0 {
            Ok(())
        } else {
            Err("Windows could not unpair this device.".into())
        }
    }

    /// The paired device behind a controller row, found by its address: fast, unlike a search of the
    /// association endpoints, which waits for a radio inquiry.
    fn paired_by_address(address: u64, low_energy: bool) -> Result<DeviceInformation, String> {
        let info = if low_energy {
            BluetoothLEDevice::FromBluetoothAddressAsync(address).and_then(|op| op.join()).and_then(|device| device.DeviceInformation())
        } else {
            BluetoothDevice::FromBluetoothAddressAsync(address).and_then(|op| op.join()).and_then(|device| device.DeviceInformation())
        };
        info.map_err(|error| {
            crate::log::info(&format!("Bluetooth unpair: paired device not found ({:#010x})", error.code().0));
            "Windows could not unpair this device.".to_string()
        })
    }

    fn pairing_device(action: &str, id: &str) -> Result<DeviceInformation, String> {
        DeviceInformation::CreateFromIdAsync(&HSTRING::from(id)).and_then(|op| op.join()).map_err(|error| {
            crate::log::info(&format!("Bluetooth {action}: device unavailable ({:#010x})", error.code().0));
            text(error)
        })
    }

    fn record_pairing_status(action: &str, name: &str, status: windows::core::Result<i32>) -> Result<i32, String> {
        match status {
            Ok(code) => {
                crate::log::info(&format!("Bluetooth {action} {name:?}: Windows status {code}"));
                Ok(code)
            }
            Err(error) => {
                crate::log::info(&format!("Bluetooth {action} {name:?}: Windows error {:#010x}", error.code().0));
                Err(text(error))
            }
        }
    }
}

fn joined<T>(result: Result<Result<T, String>, tauri::Error>) -> Result<T, String> {
    result.map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn devices_controllers() -> Result<Vec<Controller>, String> {
    joined(tauri::async_runtime::spawn_blocking(controllers).await)
}

#[tauri::command]
pub async fn devices_bluetooth_scan(app: tauri::AppHandle) -> Result<(), String> {
    joined(tauri::async_runtime::spawn_blocking(move || bluetooth_scan(app)).await)
}

#[tauri::command]
pub fn devices_bluetooth_scan_stop() {
    bluetooth_scan_stop();
}

#[tauri::command]
pub async fn devices_bluetooth_pair(app: tauri::AppHandle, id: String) -> Result<(), String> {
    joined(tauri::async_runtime::spawn_blocking(move || bluetooth_pair(app, id)).await)
}

#[tauri::command]
pub async fn devices_bluetooth_unpair(id: String) -> Result<(), String> {
    joined(tauri::async_runtime::spawn_blocking(move || bluetooth_unpair(id)).await)
}

#[tauri::command]
pub fn devices_bluetooth_pin(pin: Option<String>) {
    bluetooth_pin(pin);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_classes_name_the_device() {
        assert_eq!(classic_kind(5, 0x10), "keyboard");
        assert_eq!(classic_kind(5, 0x20), "mouse");
        assert_eq!(classic_kind(5, 0x02), "gamepad");
        assert_eq!(classic_kind(5, 0x01), "gamepad");
        assert_eq!(classic_kind(5, 0x30), "keyboard");
        assert_eq!(classic_kind(4, 6), "headphones");
        assert_eq!(classic_kind(4, 1), "headset");
        assert_eq!(classic_kind(2, 3), "phone");
        assert_eq!(classic_kind(31, 0), "other");
    }

    #[test]
    fn low_energy_appearance_names_the_device() {
        assert_eq!(le_kind(0x0f, 1), "keyboard");
        assert_eq!(le_kind(0x0f, 2), "mouse");
        assert_eq!(le_kind(0x0f, 4), "gamepad");
        assert_eq!(le_kind(0x25, 2), "headset");
        assert_eq!(le_kind(0x25, 1), "headphones");
        assert_eq!(le_kind(3, 0), "watch");
        assert_eq!(le_kind(0, 0), "other");
    }

    #[test]
    fn hid_paths_tell_bluetooth_from_cables() {
        assert!(hid_over_bluetooth(r"\\?\HID#{00001124-0000-1000-8000-00805F9B34FB}_VID&0002045e_PID&0b13#9&1&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"));
        assert!(hid_over_bluetooth(r"\\?\HID#{00001812-0000-1000-8000-00805f9b34fb}_Dev_VID&02045e_PID&0b13#a&1#{4d1e55b2-f16f-11cf-88cb-001111000030}"));
        assert!(!hid_over_bluetooth(r"\\?\HID#VID_054C&PID_0CE6&MI_03#8&2&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"));
    }

    #[test]
    fn controllers_keep_their_kind() {
        assert_eq!(controller_kind("Guitar Hero Xplorer", false, false, false, true), "guitar");
        assert_eq!(controller_kind("G29 Driving Force", true, false, false, false), "wheel");
        assert_eq!(controller_kind("T.16000M", false, true, false, false), "flightStick");
        assert_eq!(controller_kind("Fight Stick", false, false, true, false), "arcadeStick");
        assert_eq!(controller_kind("Xbox Wireless Controller", false, false, false, true), "gamepad");
        assert_eq!(controller_kind("Drum kit", false, false, false, false), "other");
    }

    #[test]
    fn bluetooth_nodes_give_their_address() {
        assert_eq!(bluetooth_node_address(r"BTHENUM\Dev_AC361B5FE64C\8&3215b4ec&0&BluetoothDevice_AC361B5FE64C"), Some((0xAC361B5FE64C, false)));
        assert_eq!(bluetooth_node_address(r"BTHLE\Dev_d8c1a5d00d57\8&d3034&0&d8c1a5d00d57"), Some((0xD8C1A5D00D57, true)));
        // A device's services and profiles are not the device.
        assert_eq!(bluetooth_node_address(r"BTHENUM\{00001124-0000-1000-8000-00805f9b34fb}_VID&0002054c_PID&0ce6\8&3215b4ec&0&AC361B5FE64C_C00000000"), None);
        assert_eq!(bluetooth_node_address(r"BTHLE\Dev_d8c1a5d00d5\x"), None);
        assert_eq!(bluetooth_node_address(r"USB\VID_2DC8&PID_301C\B48986A2E4"), None);
    }

    #[test]
    fn receivers_and_xinput_are_told_apart() {
        assert!(says_wireless("8BitDo Ultimate 2C Wireless Controller"));
        assert!(says_wireless("Logitech USB Receiver"));
        assert!(says_wireless("Controller 2.4G"));
        assert!(!says_wireless("Logitech G29 Driving Force Racing Wheel"));
        assert!(xinput_interface(r"\\?\HID#VID_2DC8&PID_310A&IG_01#9&1ffe0542&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"));
        assert!(!xinput_interface(r"\\?\HID#VID_2DC8&PID_310A&MI_01&Col01#8&4491df0&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"));
    }

    #[test]
    fn unpair_tokens_round_trip() {
        assert_eq!(bluetooth_token(0xAC361B5FE64C, false), "classic:ac361b5fe64c");
        assert_eq!(bluetooth_token_address("classic:ac361b5fe64c"), Some((0xAC361B5FE64C, false)));
        assert_eq!(bluetooth_token_address(&bluetooth_token(0x0000D00D57, true)), Some((0x0000D00D57, true)));
        assert_eq!(bluetooth_token_address("BluetoothLE#BluetoothLE00:11"), None);
        assert_eq!(bluetooth_token_address("le:12"), None);
    }

    #[test]
    fn failed_pairings_say_what_to_do() {
        assert!(pairing_error(1).contains("pairing mode"));
        assert_eq!(pairing_error(14), "Pairing was cancelled.");
        assert!(pairing_error(99).starts_with("Windows could not pair"));
    }
}
