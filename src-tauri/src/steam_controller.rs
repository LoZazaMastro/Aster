//! Read the Steam Controller's vendor collection into Aster's SDL instance.
//! No changes to the user's Steam Input profile. A receiver may expose
//! several empty slots, so attach a pad only on its first live report.
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::GetProcAddress;

const VALVE: u16 = 0x28de;

#[derive(Debug, PartialEq, Eq)]
struct Report {
    buttons: u32,
    axes: [i16; 6],
}

fn parse(data: &[u8]) -> Option<Report> {
    if data.len() < 18 || !matches!(data[0], 0x42 | 0x45) {
        return None;
    }
    // Wire bit for each SDL button through left paddle 2, in SDL order.
    let bits = u32::from_le_bytes([data[2], data[3], data[4], 0]);
    let map = [
        0, 1, 2, 3, 14, 16, 6, 15, 5, 19, 9, 13, 10, 12, 11, 4, 7, 17, 8, 18,
    ];
    let mut buttons = 0;
    for (index, bit) in map.into_iter().enumerate() {
        if bits & (1u32 << bit) != 0 {
            buttons |= 1 << index;
        }
    }
    let raw = |offset: usize| i16::from_le_bytes([data[offset], data[offset + 1]]);
    // SDL virtual joysticks expect the full signed range even for triggers.
    let trigger = |offset| (i32::from(raw(offset).max(0)) * 65535 / 32767 - 32768) as i16;
    Some(Report {
        buttons,
        axes: [
            raw(10),
            raw(12).saturating_neg(),
            raw(14),
            raw(16).saturating_neg(),
            trigger(6),
            trigger(8),
        ],
    })
}

// SDL 3.2 SDL_hid_device_info and SDL_VirtualJoystickDesc.
#[repr(C)]
struct DeviceInfo {
    path: *const c_char,
    vendor: u16,
    product: u16,
    serial: *const u16,
    release: u16,
    manufacturer: *const u16,
    label: *const u16,
    page: u16,
    usage: u16,
    interface: [c_int; 4],
    bus: c_int,
    next: *const DeviceInfo,
}

#[repr(C)]
struct Description {
    version: u32,
    kind: u16,
    padding: u16,
    vendor: u16,
    product: u16,
    axes: u16,
    buttons: u16,
    reserved: [u16; 6],
    button_mask: u32,
    axis_mask: u32,
    name: *const c_char,
    touchpads: *const c_void,
    sensors: *const c_void,
    userdata: *mut c_void,
    callbacks: [*const c_void; 8],
}

type Handle = *mut c_void;
// Triton's setting 9 temporarily disables the firmware's desktop mappings.
// The hardware watchdog restores them when renewals stop. Never clear the
// user's mapping table, set trackpad modes, or restore factory defaults.
// Andrea, 21 Dec (point 280): always while Aster runs, on the desktop too, not only with Aster in
// front. Never while Steam or SteamlessController runs: Steam Input and its layouts stay theirs.
const MOUSE_LEASE: Duration = Duration::from_secs(2);

#[derive(Default)]
struct DesktopMapping {
    check_after: Option<Instant>,
}

impl DesktopMapping {
    fn refresh(&mut self, now: Instant, available: impl FnOnce() -> bool, send: impl FnOnce(&[u8; 64]) -> c_int) {
        if self.check_after.is_some_and(|at| now < at) {
            return;
        }
        self.check_after = Some(now + MOUSE_LEASE);
        if !available() {
            return;
        }
        let mut feature = [0; 64];
        // Report ID, set settings, payload size, setting number, little-endian OFF.
        feature[..6].copy_from_slice(&[1, 0x87, 3, 9, 0, 0]);
        if send(&feature) != feature.len() as c_int {
            // Shared or read-only handle. Leave input alone and avoid a write
            // on every poll if this transport doesn't support the feature.
            self.check_after = Some(now + Duration::from_secs(30));
        }
    }
}

// Allow another controller manager to own the device. An incomplete process
// snapshot is not evidence that Steam is absent.
fn controller_manager_absent() -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
    };
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut absent = false;
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let name = &entry.szExeFile[..entry.szExeFile.iter().position(|&n| n == 0).unwrap_or(entry.szExeFile.len())];
                if ["steam.exe", "SteamlessController.exe"].iter().any(|exe| {
                    name.len() == exe.len() && name.iter().zip(exe.bytes())
                        .all(|(&wide, byte)| wide <= 127 && (wide as u8).eq_ignore_ascii_case(&byte))
                }) {
                    break;
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    absent = GetLastError() == ERROR_NO_MORE_FILES;
                    break;
                }
            }
        }
        CloseHandle(snapshot);
        absent
    }
}

struct Slot {
    mapping: DesktopMapping,
    hid: Handle,
    product: u16,
    active: Option<(u32, Handle, Report, Instant)>,
}

pub(super) fn start(module: HMODULE) {
    // The input loop keeps SDL loaded for the life of Aster. Keep HID path
    // enumeration, slow receiver opens and Bluetooth reads off that loop.
    let address = module as usize;
    let _ = std::thread::Builder::new()
        .name("steam-controller".into())
        .spawn(move || unsafe {
            run(address as HMODULE);
        });
}

unsafe fn run(module: HMODULE) -> Option<()> {
    macro_rules! sdl {
        ($name:literal, $ty:ty) => {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(GetProcAddress(
                module,
                concat!($name, "\0").as_ptr(),
            )?)
        };
    }
    let init = sdl!("SDL_hid_init", unsafe extern "C" fn() -> c_int);
    let change = sdl!("SDL_hid_device_change_count", unsafe extern "C" fn() -> u32);
    let enumerate = sdl!(
        "SDL_hid_enumerate",
        unsafe extern "C" fn(u16, u16) -> *const DeviceInfo
    );
    let free = sdl!(
        "SDL_hid_free_enumeration",
        unsafe extern "C" fn(*const DeviceInfo)
    );
    let open = sdl!(
        "SDL_hid_open_path",
        unsafe extern "C" fn(*const c_char) -> Handle
    );
    let read = sdl!(
        "SDL_hid_read_timeout",
        unsafe extern "C" fn(Handle, *mut u8, usize, c_int) -> c_int
    );
    type SendFeature = unsafe extern "C" fn(Handle, *const u8, usize) -> c_int;
    let send = GetProcAddress(module, c"SDL_hid_send_feature_report".as_ptr().cast())
        .map(|symbol| std::mem::transmute::<unsafe extern "system" fn() -> isize, SendFeature>(symbol));
    let close = sdl!("SDL_hid_close", unsafe extern "C" fn(Handle));
    let attach = sdl!(
        "SDL_AttachVirtualJoystick",
        unsafe extern "C" fn(*const Description) -> u32
    );
    let detach = sdl!(
        "SDL_DetachVirtualJoystick",
        unsafe extern "C" fn(u32) -> bool
    );
    let joystick = sdl!("SDL_OpenJoystick", unsafe extern "C" fn(u32) -> Handle);
    let release = sdl!("SDL_CloseJoystick", unsafe extern "C" fn(Handle));
    let button = sdl!(
        "SDL_SetJoystickVirtualButton",
        unsafe extern "C" fn(Handle, c_int, bool) -> bool
    );
    let axis = sdl!(
        "SDL_SetJoystickVirtualAxis",
        unsafe extern "C" fn(Handle, c_int, i16) -> bool
    );
    let lock = sdl!("SDL_LockJoysticks", unsafe extern "C" fn());
    let unlock = sdl!("SDL_UnlockJoysticks", unsafe extern "C" fn());
    if init() != 0 {
        return None;
    }
    let mut slots = HashMap::<Vec<u8>, Slot>::new();
    let mut generation = None;
    let mut scan = Instant::now();
    let mut retry = false;
    loop {
        if Instant::now() >= scan {
            scan = Instant::now() + Duration::from_secs(1);
            let current = change();
            if generation != Some(current) || retry || current == 0 {
                retry = false;
                generation = Some(current);
                let first = enumerate(VALVE, 0);
                let mut ptr = first;
                while let Some(info) = ptr.as_ref() {
                    ptr = info.next;
                    if info.vendor != VALVE
                        || !(0x1302..=0x1305).contains(&info.product)
                        || (info.page, info.usage) != (0xff00, 1)
                        || info.path.is_null()
                    {
                        continue;
                    }
                    let path = CStr::from_ptr(info.path).to_bytes();
                    if slots.contains_key(path) {
                        continue;
                    }
                    let hid = open(info.path);
                    if hid.is_null() {
                        retry = true;
                        continue;
                    }
                    slots.insert(
                        path.to_vec(),
                        Slot {
                            mapping: DesktopMapping::default(),
                            hid,
                            product: info.product,
                            active: None,
                        },
                    );
                }
                if !first.is_null() {
                    free(first);
                }
            }
        }
        let mut manager_absent = None;
        slots.retain(|_, slot| {
            let mut raw = [0; 128];
            let mut state = None;
            let mut connected = true;
            for _ in 0..32 {
                let count = read(slot.hid, raw.as_mut_ptr(), raw.len(), 0);
                if count <= 0 {
                    connected = count == 0;
                    break;
                }
                if let Some(report) = parse(&raw[..count as usize]) {
                    state = Some(report);
                }
            }
            if !connected
                || state.is_none()
                    && slot
                        .active
                        .as_ref()
                        .is_some_and(|entry| entry.3.elapsed() > Duration::from_secs(1))
            {
                slot.mapping = DesktopMapping::default();
                if let Some((id, pad, _, _)) = slot.active.take() {
                    release(pad);
                    detach(id);
                }
                if !connected {
                    close(slot.hid);
                    retry = true;
                    return false;
                }
            }
            let Some(state) = state else {
                return true;
            };
            let (id, pad) = if let Some((id, pad, last, at)) = slot.active.as_mut() {
                *at = Instant::now();
                // Only renew on live input, after the virtual pad has opened.
                // Keep this outside SDL's joystick lock, including idle reports.
                if let Some(send) = send.filter(|_| super::input_available() && super::steam_controller_connected()) {
                    slot.mapping.refresh(*at, || *manager_absent.get_or_insert_with(controller_manager_absent),
                        |report| send(slot.hid, report.as_ptr(), report.len()));
                }
                if *last == state {
                    return true;
                }
                (*id, *pad)
            } else {
                let mut desc: Description = std::mem::zeroed();
                desc.version = std::mem::size_of::<Description>() as u32;
                desc.kind = 1;
                desc.vendor = VALVE;
                desc.product = slot.product;
                desc.axes = 6;
                desc.buttons = 20;
                desc.button_mask = 0xfffff;
                desc.axis_mask = 0x3f;
                desc.name = c"Steam Controller".as_ptr();
                let id = attach(&desc);
                if id == 0 {
                    return true;
                }
                let pad = joystick(id);
                if pad.is_null() {
                    detach(id);
                    return true;
                }
                (id, pad)
            };
            lock();
            for index in 0..20 {
                button(pad, index, state.buttons & (1 << index) != 0);
            }
            for (index, value) in state.axes.iter().enumerate() {
                axis(pad, index as c_int, *value);
            }
            unlock();
            slot.active = Some((id, pad, state, Instant::now()));
            true
        });
        let ms = if slots.is_empty() {
            500
        } else if slots.values().all(|slot| slot.active.is_none()) {
            50
        } else {
            4
        };
        std::thread::sleep(Duration::from_millis(ms));
    }
}

#[test]
fn receiver_reports_do_not_create_pads_and_both_transports_map_to_sdl() {
    assert!(parse(&[0x42; 17]).is_none());
    assert!(parse(&[0; 64]).is_none());
    for id in [0x42, 0x45] {
        let mut bytes = [0; 64];
        bytes[..5].copy_from_slice(&[id, 0xff, 0x41, 0x40, 0x01]);
        bytes[8..10].copy_from_slice(&i16::MAX.to_le_bytes());
        bytes[12..14].copy_from_slice(&i16::MIN.to_le_bytes());
        let report = parse(&bytes).unwrap();
        assert_eq!(report.buttons, 0x71);
        assert_eq!(report.axes, [0, i16::MAX, 0, 0, i16::MIN, i16::MAX]);
    }
}

#[test]
fn desktop_mapping_only_renews_a_temporary_triton_setting() {
    let now = Instant::now();
    let mut mapping = DesktopMapping::default();
    let mut writes = Vec::new();
    for ms in [0, 4, 1999, 2000, 2001, 3999, 4000, 6000] {
        mapping.refresh(now + Duration::from_millis(ms), || ms != 4000, |report| {
            assert_eq!(report[..6], [1, 0x87, 3, 9, 0, 0]);
            assert!(report[6..].iter().all(|&b| b == 0));
            writes.push(ms);
            64
        });
    }
    assert_eq!(writes, [0, 2000, 6000]);
}

#[test]
fn desktop_mapping_backs_off_on_unsupported_handles() {
    for size in [-1, 0, 63] {
        let now = Instant::now();
        let mut mapping = DesktopMapping::default();
        mapping.refresh(now, || true, |_| size);
        mapping.refresh(now + MOUSE_LEASE, || true, |_| panic!("retried without backoff"));
        let mut wrote = false;
        mapping.refresh(now + Duration::from_secs(30), || true, |_| { wrote = true; 64 });
        assert!(wrote);
    }
}
