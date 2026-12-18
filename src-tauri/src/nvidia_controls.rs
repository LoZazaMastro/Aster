//! NVIDIA global 3D profile controls, read and written through the driver's public NVAPI DRS API.
//! ABI definitions follow NVIDIA/nvapi nvapi.h, nvapi_interface.h and NvApiDriverSettings.h
//! at 51e5aae4bc40c3ccd3fb7d4dfd94256e7bfc496e. Only curated DWORD settings are writable.
use serde::Serialize;

#[derive(Serialize)]
pub struct Control {
    id: &'static str,
    value: u32,
    options: Vec<u32>,
}

struct Setting {
    id: &'static str,
    driver_id: u32,
    values: &'static [u32],
}

const SETTINGS: &[Setting] = &[
    Setting { id: "vsync", driver_id: 0x00a879cf, values: &[0x60925292, 0x08416747, 0x47814940, 0x32610244, 0x71271021, 0x13245256, 0x18888888] },
    Setting { id: "power", driver_id: 0x1057eb71, values: &[0, 1, 2, 3, 4, 5] },
    Setting { id: "fxaa", driver_id: 0x1074c972, values: &[0, 1] },
    Setting { id: "triple", driver_id: 0x20fdd1f9, values: &[0, 1] },
];

fn supported(setting: &Setting, current: u32, available: &[u32]) -> Option<Control> {
    let options: Vec<_> = setting.values.iter().copied().filter(|v| available.contains(v)).collect();
    (options.len() > 1 && options.contains(&current)).then_some(Control { id: setting.id, value: current, options })
}

const UNAVAILABLE: &str = "NVIDIA controls unavailable";
const REJECTED: &str = "NVIDIA did not confirm the requested setting";

#[tauri::command]
pub async fn nvidia_controls_status() -> Vec<Control> {
    tauri::async_runtime::spawn_blocking(|| platform::run(None).unwrap_or_default()).await.unwrap_or_default()
}

#[tauri::command]
pub async fn nvidia_controls_set(id: String, value: u32) -> Result<Vec<Control>, String> {
    let setting = SETTINGS.iter().find(|s| s.id == id && s.values.contains(&value)).ok_or(REJECTED)?;
    tauri::async_runtime::spawn_blocking(move || platform::run(Some((setting, value))))
        .await.map_err(|_| UNAVAILABLE.to_owned())?.map_err(str::to_owned)
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
mod platform {
    use super::*;
    pub(super) fn run(_: Option<(&Setting, u32)>) -> Result<Vec<Control>, &'static str> { Err(UNAVAILABLE) }
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

    type Handle = *mut c_void;
    type SessionFn = unsafe extern "C" fn(Handle) -> i32;
    type SettingFn = unsafe extern "C" fn(Handle, Handle, *mut DrsSetting) -> i32;
    type GetFn = unsafe extern "C" fn(Handle, Handle, u32, *mut DrsSetting) -> i32;
    type ValuesFn = unsafe extern "C" fn(u32, *mut u32, *mut DrsValues) -> i32;

    // The DRS structures use 4-byte packing. Each value union can hold a 4096-byte
    // binary value plus its length; its DWORD member occupies the first word.
    #[repr(C)]
    struct Value([u32; 1025]);
    #[repr(C)]
    struct DrsSetting {
        version: u32, name: [u16; 2048], id: u32, kind: u32, location: u32, current_predefined: u32,
        predefined_valid: u32, predefined: Value, current: Value,
    }
    #[repr(C)]
    struct DrsValues { version: u32, count: u32, kind: u32, default: Value, values: [Value; 100] }
    const _: () = assert!(size_of::<DrsSetting>() == 12320 && size_of::<DrsValues>() == 414112);

    struct Module(HMODULE);
    impl Drop for Module { fn drop(&mut self) { unsafe { FreeLibrary(self.0); } } }
    struct Initialized(unsafe extern "C" fn() -> i32);
    impl Drop for Initialized { fn drop(&mut self) { unsafe { (self.0)(); } } }
    struct Session(Handle, SessionFn);
    impl Drop for Session { fn drop(&mut self) { unsafe { (self.1)(self.0); } } }

    // Valid for the integer-only repr(C) definitions above. Allocate large DRS tables on the heap.
    fn values_buffer() -> Box<DrsValues> {
        let mut result = Box::<DrsValues>::new_uninit();
        unsafe {
            result.as_mut_ptr().write_bytes(0, 1);
            let mut result = result.assume_init();
            result.version = size_of::<DrsValues>() as u32 | (1 << 16);
            result
        }
    }
    fn blank_setting(id: u32) -> DrsSetting {
        let mut setting: DrsSetting = unsafe { std::mem::zeroed() };
        setting.version = size_of::<DrsSetting>() as u32 | (1 << 16);
        setting.id = id;
        setting
    }

    pub(super) fn run(write: Option<(&Setting, u32)>) -> Result<Vec<Control>, &'static str> {
        static ACCESS: Mutex<()> = Mutex::new(());
        let _guard = ACCESS.lock().map_err(|_| UNAVAILABLE)?;
        let name: Vec<_> = "nvapi64.dll\0".encode_utf16().collect();
        let library = unsafe { LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if library.is_null() { return Err(UNAVAILABLE); }
        let module = Module(library);
        unsafe {
            let exported = GetProcAddress(module.0, c"nvapi_QueryInterface".as_ptr().cast()).ok_or(UNAVAILABLE)?;
            let query: unsafe extern "C" fn(u32) -> Handle = std::mem::transmute(exported);
            macro_rules! api {
                ($id:expr, $ty:ty) => {{
                    let address = query($id);
                    if address.is_null() { return Err(UNAVAILABLE); }
                    std::mem::transmute::<Handle, $ty>(address)
                }};
            }
            let init = api!(0x0150e828, unsafe extern "C" fn() -> i32);
            let unload = api!(0xd22bdd7e, unsafe extern "C" fn() -> i32);
            let enum_gpus = api!(0xe5ac921f, unsafe extern "C" fn(*mut Handle, *mut u32) -> i32);
            let create = api!(0x0694d52e, unsafe extern "C" fn(*mut Handle) -> i32);
            let destroy = api!(0xdad9cff8, SessionFn);
            let load = api!(0x375dbd6b, SessionFn);
            let save = api!(0xfcbc7e14, SessionFn);
            let global = api!(0x617bff9f, unsafe extern "C" fn(Handle, *mut Handle) -> i32);
            let read = api!(0x73bf8338, GetFn);
            let set = api!(0x577dd202, SettingFn);
            let enumerate = api!(0x2ec39f90, ValuesFn);

            if init() != 0 { return Err(UNAVAILABLE); }
            let _initialized = Initialized(unload);
            let mut gpus = [null_mut(); 64];
            let mut count = 0;
            if enum_gpus(gpus.as_mut_ptr(), &mut count) != 0 || count == 0 { return Err(UNAVAILABLE); }
            let mut session = null_mut();
            if create(&mut session) != 0 || session.is_null() { return Err(UNAVAILABLE); }
            let session = Session(session, destroy);
            let open_profile = || {
                let mut profile = null_mut();
                if load(session.0) != 0 || global(session.0, &mut profile) != 0 || profile.is_null() { Err(UNAVAILABLE) }
                else { Ok(profile) }
            };
            let mut profile = open_profile()?;
            let catalog = |profile| {
                let mut buffer = values_buffer();
                SETTINGS.iter().filter_map(|spec| {
                    let mut value = blank_setting(spec.driver_id);
                    let mut count = 100;
                    if read(session.0, profile, spec.driver_id, &mut value) != 0 || value.kind != 0
                        || enumerate(spec.driver_id, &mut count, &mut *buffer) != 0 || buffer.kind != 0 { return None; }
                    let values = buffer.values.get(..(count.min(buffer.count) as usize))?
                        .iter().map(|v| v.0[0]).collect::<Vec<_>>();
                    supported(spec, value.current.0[0], &values)
                }).collect::<Vec<_>>()
            };
            let before = catalog(profile);
            let Some((spec, requested)) = write else { return Ok(before); };
            if !before.iter().any(|c| c.id == spec.id && c.options.contains(&requested)) { return Err(REJECTED); }
            let mut value = blank_setting(spec.driver_id);
            value.current.0[0] = requested;
            if set(session.0, profile, &mut value) != 0 || save(session.0) != 0 { return Err(REJECTED); }
            profile = open_profile()?;
            let after = catalog(profile);
            if after.iter().any(|c| c.id == spec.id && c.value == requested) { Ok(after) } else { Err(REJECTED) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn probing_without_an_installed_nvidia_driver_returns_unavailable() {
        let Some(windows) = std::env::var_os("SystemRoot") else { return; };
        if !std::path::PathBuf::from(windows).join("System32/nvapi64.dll").is_file() {
            assert!(matches!(platform::run(None), Err(UNAVAILABLE)));
        }
    }
    #[test]
    fn nvidia_controls_require_a_readable_supported_current_value_and_exclude_driver_unknowns() {
        let spec = &SETTINGS[1];
        assert!(supported(spec, 2, &[2, 99]).is_none());
        assert!(supported(spec, 7, &[1, 2, 7]).is_none());
        let allowed = supported(spec, 1, &[2, 1, 99, 1]).unwrap();
        assert_eq!(allowed.options, vec![1, 2]);
    }
}
