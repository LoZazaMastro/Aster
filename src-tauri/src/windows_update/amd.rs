//! Read-only inventory of present display adapters. The AMD-only view is filtered locally.
use serde::Serialize;
use time::Date;

pub(super) struct Adapter {
    pub instance: u32,
    pub name: String,
    pub hardware_ids: Vec<String>,
    pub version: Option<String>,
    pub date: Option<Date>,
    pub provider: Option<String>,
    pub basic: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    id: String,
    name: String,
    version: Option<String>,
    date: Option<String>,
    provider: Option<String>,
    basic: bool,
}

pub(super) fn amd_pci_id(value: &str) -> bool {
    let upper = value.to_ascii_uppercase();
    let Some(rest) = upper.strip_prefix("PCI\\VEN_1002&DEV_") else { return false; };
    let device = rest.split('&').next().unwrap_or_default();
    device.len() == 4 && device.bytes().all(|ch| ch.is_ascii_hexdigit())
}

fn adapter_id(index: usize) -> String { format!("amd-{index}") }

pub(super) fn installed(adapters: &[Adapter]) -> Vec<Installed> {
    adapters.iter().enumerate().map(|(index, adapter)| Installed {
        id: adapter_id(index), name: adapter.name.clone(), version: adapter.version.clone(),
        date: adapter.date.map(|date| date.to_string()), provider: adapter.provider.clone(), basic: adapter.basic,
    }).collect()
}

#[cfg(windows)]
pub(super) fn adapters() -> windows::core::Result<Vec<Adapter>> {
    Ok(pci_adapters()?.into_iter().filter(|a| a.hardware_ids.iter().any(|id| amd_pci_id(id))).collect())
}

#[cfg(windows)]
pub(super) fn pci_adapters() -> windows::core::Result<Vec<Adapter>> {
    use windows::core::PCWSTR;
    use windows::Win32::{Devices::{
        DeviceAndDriverInstallation::{SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
            SetupDiGetDevicePropertyW, DIGCF_PRESENT, GUID_DEVCLASS_DISPLAY, HDEVINFO, SP_DEVINFO_DATA},
        Properties::{DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_DriverDate,
            DEVPKEY_Device_DriverProvider, DEVPKEY_Device_DriverVersion, DEVPKEY_Device_FriendlyName,
            DEVPKEY_Device_HardwareIds, DEVPKEY_Device_Service, DEVPROPTYPE, DEVPROP_TYPE_FILETIME,
            DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST},
    }, Foundation::{DEVPROPKEY, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS}};

    struct Devices(HDEVINFO);
    impl Drop for Devices {
        fn drop(&mut self) { let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) }; }
    }

    fn property(devices: HDEVINFO, data: &SP_DEVINFO_DATA, key: &DEVPROPKEY, expected: DEVPROPTYPE) -> Option<Vec<u8>> {
        let mut size = 0;
        let mut kind = DEVPROPTYPE::default();
        let error = unsafe { SetupDiGetDevicePropertyW(devices, data, key, &mut kind, None, Some(&mut size), 0) }.err()?;
        if error.code() != ERROR_INSUFFICIENT_BUFFER.to_hresult() || size == 0 || size > 65536 { return None; }
        let mut bytes = vec![0; size as usize];
        unsafe { SetupDiGetDevicePropertyW(devices, data, key, &mut kind, Some(&mut bytes), Some(&mut size), 0) }.ok()?;
        if kind != expected || size as usize > bytes.len() { return None; }
        bytes.truncate(size as usize);
        Some(bytes)
    }

    fn strings(bytes: &[u8]) -> impl Iterator<Item = String> + '_ {
        let wide: Vec<_> = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        wide.split(|unit| *unit == 0).take_while(|value| !value.is_empty())
            .filter_map(|value| String::from_utf16(value).ok()).collect::<Vec<_>>().into_iter()
    }

    let devices = Devices(unsafe { SetupDiGetClassDevsW(Some(&GUID_DEVCLASS_DISPLAY), PCWSTR::null(), None, DIGCF_PRESENT) }?);
    let mut adapters = Vec::new();
    for index in 0.. {
        let mut data = SP_DEVINFO_DATA { cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        match unsafe { SetupDiEnumDeviceInfo(devices.0, index, &mut data) } {
            Err(error) if error.code() == ERROR_NO_MORE_ITEMS.to_hresult() => break,
            Err(error) => return Err(error),
            Ok(()) => {}
        }
        let Some(ids) = property(devices.0, &data, &DEVPKEY_Device_HardwareIds, DEVPROP_TYPE_STRING_LIST) else { continue };
        let hardware_ids: Vec<_> = strings(&ids)
            .filter(|id| id.get(..8).is_some_and(|s| s.eq_ignore_ascii_case(r"PCI\VEN_")))
            .collect();
        if hardware_ids.is_empty() { continue; }
        let text = |key| strings(&property(devices.0, &data, key, DEVPROP_TYPE_STRING)?).next();
        let date = property(devices.0, &data, &DEVPKEY_Device_DriverDate, DEVPROP_TYPE_FILETIME)
            .and_then(|bytes| Some(u64::from_le_bytes(bytes.try_into().ok()?)))
            .and_then(|ticks| {
                let seconds = i64::try_from(ticks / 10_000_000).ok()?.checked_sub(11_644_473_600)?;
                let date = time::OffsetDateTime::from_unix_timestamp(seconds).ok()?.date();
                (date.year() >= 1980).then_some(date)
            });
        adapters.push(Adapter {
            instance: data.DevInst,
            name: text(&DEVPKEY_Device_FriendlyName).or_else(|| text(&DEVPKEY_Device_DeviceDesc)).unwrap_or_else(|| "unknown".into()),
            hardware_ids, date, version: text(&DEVPKEY_Device_DriverVersion), provider: text(&DEVPKEY_Device_DriverProvider),
            basic: text(&DEVPKEY_Device_Service).is_some_and(|service| service.eq_ignore_ascii_case("BasicDisplay")),
        });
    }
    adapters.sort_by_key(|adapter| adapter.instance);
    Ok(adapters)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_amd_pci_adapters() {
        assert!(amd_pci_id(r"pci\ven_1002&dev_7550&subsys_12345678"));
        assert!(!amd_pci_id(r"PCI\VEN_10DE&DEV_7550"));
        assert!(!amd_pci_id(r"PCI\VEN_1002&DEV_zzz"));
    }

    #[test]
    fn exports_driver_details_without_hardware_identifiers() {
        let adapter = Adapter { instance: 1, hardware_ids: vec!["local-only".into()], name: "Radeon".into(),
            version: Some("32.0".into()), date: None, provider: Some("AMD".into()), basic: false };
        let report = serde_json::to_value(installed(&[adapter])).unwrap();
        assert_eq!(report[0]["version"], "32.0");
        assert!(!report.to_string().contains("local-only"));
    }
}
