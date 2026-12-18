//! Windows power-plan and processor-boost policy. Every write is scoped to the current plan.

use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    active_plan: String,
    plans: Vec<Plan>,
    boost: Option<Boost>,
    profile: Option<PowerProfile>,
}

#[derive(Serialize)]
struct Plan {
    id: String,
    name: String,
}

#[derive(Serialize)]
struct Boost {
    source: &'static str,
    mode: u32,
    modes: Vec<u32>,
}

#[derive(Serialize)]
struct PowerProfile {
    source: &'static str,
    mode: &'static str,
}

#[tauri::command]
pub(crate) async fn power_settings_status() -> Result<Status, String> {
    run(windows_power::status).await
}

#[tauri::command]
pub(crate) async fn power_settings_set_plan(expected_plan: String, plan: String) -> Result<Status, String> {
    run(move || windows_power::set_plan(&expected_plan, &plan)).await
}

#[tauri::command]
pub(crate) async fn power_settings_set_boost(expected_plan: String, source: String, mode: u32) -> Result<Status, String> {
    run(move || windows_power::set_boost(&expected_plan, &source, mode)).await
}

#[tauri::command]
pub(crate) async fn power_settings_set_profile(expected_plan: String, source: String, mode: String) -> Result<Status, String> {
    run(move || windows_power::set_profile(&expected_plan, &source, &mode)).await
}

async fn run(action: impl FnOnce() -> Result<Status, String> + Send + 'static) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(action).await.map_err(|_| "Power settings unavailable")?
}

#[cfg(not(windows))]
mod windows_power {
    use super::Status;
    pub(super) fn status() -> Result<Status, String> { Err("Power settings unavailable".into()) }
    pub(super) fn set_plan(_: &str, _: &str) -> Result<Status, String> { status() }
    pub(super) fn set_boost(_: &str, _: &str, _: u32) -> Result<Status, String> { status() }
    pub(super) fn set_profile(_: &str, _: &str, _: &str) -> Result<Status, String> { status() }
}

#[cfg(windows)]
mod windows_power {
    use super::{Boost, Plan, PowerProfile, Status};
    use std::ptr::{null, null_mut};
    use std::sync::Mutex;
    use windows_sys::core::GUID;
    use windows_sys::Win32::Foundation::{LocalFree, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Power::{
        GetSystemPowerStatus, PowerEnumerate, PowerGetActiveScheme, PowerReadACValueIndex,
        PowerReadDCValueIndex, PowerReadFriendlyName, PowerReadPossibleValue, PowerSetActiveScheme,
        PowerWriteACValueIndex, PowerWriteDCValueIndex, ACCESS_SCHEME, SYSTEM_POWER_STATUS,
    };
    use windows_sys::Win32::System::Registry::REG_DWORD;

    const PROCESSOR: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
    const BOOST: GUID = GUID::from_u128(0xbe337238_0d82_4146_a960_4f3749d470c7);
    const UNAVAILABLE: &str = "Power settings unavailable";
    const CHANGED: &str = "The active power plan or power source changed";
    const WRITE_FAILED: &str = "Windows could not apply that power setting";
    const RESTORE_FAILED: &str = "Windows could not restore the previous processor boost setting";
    static ACCESS: Mutex<()> = Mutex::new(());
    const MODERN_MODES: [(&str, GUID); 3] = [
        ("efficiency", GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a)),
        ("balanced", GUID::from_u128(0)),
        ("performance", GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238)),
    ];
    type ReadMode = unsafe extern "system" fn(*mut GUID) -> u32;
    type WriteMode = unsafe extern "system" fn(*const GUID) -> u32;

    fn id(guid: &GUID) -> String {
        let tail = u64::from_be_bytes(guid.data4);
        format!("{:08x}-{:04x}-{:04x}-{:04x}-{:012x}", guid.data1, guid.data2, guid.data3, tail >> 48, tail & 0xffff_ffff_ffff)
    }

    fn active() -> Result<GUID, &'static str> {
        let mut allocated = null_mut();
        if unsafe { PowerGetActiveScheme(null_mut(), &mut allocated) } != 0 || allocated.is_null() {
            return Err(UNAVAILABLE);
        }
        let result = unsafe { *allocated };
        unsafe { LocalFree(allocated.cast()); }
        Ok(result)
    }

    fn name(guid: &GUID) -> Option<String> {
        let mut bytes = 0;
        unsafe { PowerReadFriendlyName(null_mut(), guid, null(), null(), null_mut(), &mut bytes); }
        if !(2..=4096).contains(&bytes) || bytes % 2 != 0 {
            return None;
        }
        let mut buffer = vec![0u16; bytes as usize / 2];
        if unsafe { PowerReadFriendlyName(null_mut(), guid, null(), null(), buffer.as_mut_ptr().cast(), &mut bytes) } != 0 {
            return None;
        }
        let name = String::from_utf16_lossy(&buffer).trim_matches('\0').trim().to_owned();
        (!name.is_empty()).then_some(name)
    }

    fn plans() -> impl Iterator<Item = GUID> {
        (0..256).map_while(|index| {
            let mut guid = GUID::from_u128(0);
            let mut size = size_of::<GUID>() as u32;
            let result = unsafe { PowerEnumerate(null_mut(), null(), null(), ACCESS_SCHEME, index, (&mut guid as *mut GUID).cast(), &mut size) };
            (result == 0 && size as usize == size_of::<GUID>()).then_some(guid)
        })
    }

    fn source() -> Option<&'static str> {
        let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        if unsafe { GetSystemPowerStatus(&mut status) } == 0 { return None; }
        match status.ACLineStatus { 0 => Some("battery"), 1 => Some("ac"), _ => None }
    }

    fn profile_api(source: &str) -> Option<(ReadMode, WriteMode)> {
        // The legacy imports load the system Power Profile DLL. The modern entry points
        // are optional because Windows 10 doesn't publish these symbols.
        let dll: Vec<u16> = "powrprof.dll\0".encode_utf16().collect();
        let module = unsafe { GetModuleHandleW(dll.as_ptr()) };
        if module.is_null() { return None; }
        let (read, write) = if source == "ac" {
            (c"PowerGetUserConfiguredACPowerMode", c"PowerSetUserConfiguredACPowerMode")
        } else {
            (c"PowerGetUserConfiguredDCPowerMode", c"PowerSetUserConfiguredDCPowerMode")
        };
        let reader = unsafe { GetProcAddress(module, read.as_ptr().cast()) }?;
        let writer = unsafe { GetProcAddress(module, write.as_ptr().cast()) }?;
        Some(unsafe { (std::mem::transmute(reader), std::mem::transmute(writer)) })
    }

    fn profile_mode(reader: ReadMode) -> Option<&'static str> {
        let mut guid = GUID::from_u128(0);
        if unsafe { reader(&mut guid) } != 0 { return None; }
        let active = id(&guid);
        MODERN_MODES.iter().find(|(_, mode)| id(mode) == active).map(|(mode, _)| *mode)
    }

    fn modes() -> Vec<u32> {
        let mut modes = Vec::new();
        for index in 0..16 {
            let (mut kind, mut size) = (0, 4);
            let mut value: u32 = 0;
            let result = unsafe { PowerReadPossibleValue(null_mut(), &PROCESSOR, &BOOST, &mut kind, index, (&mut value as *mut u32).cast(), &mut size) };
            if matches!(result, ERROR_FILE_NOT_FOUND | ERROR_NO_MORE_ITEMS) { break; }
            if result != 0 || kind != REG_DWORD || size != 4 { return Vec::new(); }
            if value <= 6 { modes.push(value); }
        }
        modes.sort_unstable();
        modes.dedup();
        modes
    }

    fn read(guid: &GUID, source: &str) -> Option<u32> {
        let read = if source == "ac" { PowerReadACValueIndex } else { PowerReadDCValueIndex };
        let mut value = 0;
        (unsafe { read(null_mut(), guid, &PROCESSOR, &BOOST, &mut value) } == 0).then_some(value)
    }

    fn write(guid: &GUID, source: &str, value: u32) -> bool {
        let write = if source == "ac" { PowerWriteACValueIndex } else { PowerWriteDCValueIndex };
        (unsafe { write(null_mut(), guid, &PROCESSOR, &BOOST, value) }) == 0
    }

    fn snapshot() -> Result<Status, String> {
        let current = active()?;
        let active_plan = id(&current);
        let plans = plans().filter_map(|guid| Some(Plan { id: id(&guid), name: name(&guid)? })).collect();
        let boost = source().and_then(|source| {
            let modes = modes();
            let mode = read(&current, source)?;
            (modes.len() >= 2 && modes.contains(&mode)).then_some(Boost { source, mode, modes })
        });
        let profile = source().and_then(|source| {
            let (reader, _) = profile_api(source)?;
            Some(PowerProfile { source, mode: profile_mode(reader)? })
        });
        if id(&active()?) != active_plan { return Err(CHANGED.into()); }
        Ok(Status { active_plan, plans, boost, profile })
    }

    pub(super) fn status() -> Result<Status, String> {
        let _lock = ACCESS.lock().map_err(|_| UNAVAILABLE)?;
        snapshot()
    }

    pub(super) fn set_plan(expected: &str, selected: &str) -> Result<Status, String> {
        let _lock = ACCESS.lock().map_err(|_| UNAVAILABLE)?;
        if id(&active()?) != expected { return Err(CHANGED.into()); }
        let selected = plans().find(|guid| id(guid) == selected).ok_or(WRITE_FAILED)?;
        if id(&active()?) != expected { return Err(CHANGED.into()); }
        if unsafe { PowerSetActiveScheme(null_mut(), &selected) } != 0 { return Err(WRITE_FAILED.into()); }
        let result = snapshot()?;
        if result.active_plan != id(&selected) { return Err(CHANGED.into()); }
        Ok(result)
    }

    pub(super) fn set_boost(expected: &str, expected_source: &str, mode: u32) -> Result<Status, String> {
        let _lock = ACCESS.lock().map_err(|_| UNAVAILABLE)?;
        let guid = active()?;
        let source = source().ok_or(UNAVAILABLE)?;
        if id(&guid) != expected || source != expected_source { return Err(CHANGED.into()); }
        let previous = read(&guid, source).ok_or(UNAVAILABLE)?;
        let modes = modes();
        if modes.len() < 2 || !modes.contains(&previous) || !modes.contains(&mode) { return Err(WRITE_FAILED.into()); }
        if mode == previous { return snapshot(); }
        if id(&active()?) != expected || self::source() != Some(source) { return Err(CHANGED.into()); }
        if !write(&guid, source, mode) { return Err(WRITE_FAILED.into()); }

        let same_plan = || active().is_ok_and(|active| id(&active) == expected);
        if same_plan() && read(&guid, source) == Some(mode) && same_plan()
            && unsafe { PowerSetActiveScheme(null_mut(), &guid) } == 0 && read(&guid, source) == Some(mode)
        {
            return snapshot();
        }
        // Restore only our own value. An external edit or newly activated plan belongs to Windows.
        match read(&guid, source) {
            Some(current) if current == previous => {}
            Some(current) if current == mode => {
                if !write(&guid, source, previous)
                    || (same_plan() && unsafe { PowerSetActiveScheme(null_mut(), &guid) } != 0)
                    || read(&guid, source) != Some(previous)
                {
                    return Err(RESTORE_FAILED.into());
                }
            }
            Some(_) => return Err(CHANGED.into()),
            None => return Err(RESTORE_FAILED.into()),
        }
        Err(if same_plan() { WRITE_FAILED } else { CHANGED }.into())
    }

    pub(super) fn set_profile(expected: &str, expected_source: &str, mode: &str) -> Result<Status, String> {
        let _lock = ACCESS.lock().map_err(|_| UNAVAILABLE)?;
        if id(&active()?) != expected || source() != Some(expected_source) { return Err(CHANGED.into()); }
        let (reader, writer) = profile_api(expected_source).ok_or(UNAVAILABLE)?;
        let current = profile_mode(reader).ok_or(UNAVAILABLE)?;
        let selected = MODERN_MODES.iter().find(|(key, _)| *key == mode).ok_or(WRITE_FAILED)?.1;
        if current == mode { return snapshot(); }
        if id(&active()?) != expected || source() != Some(expected_source) { return Err(CHANGED.into()); }
        if unsafe { writer(&selected) } != 0 || profile_mode(reader) != Some(mode) { return Err(WRITE_FAILED.into()); }
        snapshot()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn guid_is_reported_as_a_normal_windows_plan_id() {
            assert_eq!(id(&BOOST), "be337238-0d82-4146-a960-4f3749d470c7");
        }

        #[test]
        fn reads_the_active_profile_without_changing_any_power_settings() {
            let state = status().expect("Windows active power plan");
            assert_eq!(state.active_plan.len(), 36);
            assert_eq!(state.active_plan, id(&active().unwrap()));
            if let Some(boost) = state.boost { assert!(boost.modes.contains(&boost.mode)); }
        }
    }
}
