//! Settings > System > Internet connection: the Wi-Fi switch, the networks Windows remembers, the cables, and
//! the settings of each one.
//!
//! Everything goes through the interfaces Windows' own Settings uses: the WLAN service for Wi-Fi networks, the
//! radio switch for turning Wi-Fi off, the Network List Manager for private and public. None of these needs
//! administrator rights except what belongs to the whole PC (addresses, DNS, the network type, a cable's
//! adapter): for those Aster starts itself once, elevated, and Windows asks the person first.
//!
//! Passwords are handed to Windows and never kept or logged. Network names are never logged either.

use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

const DECLINED: &str = "Windows needs your permission for this change. Nothing was changed.";
const FAILED: &str = "Windows could not apply this change.";
const WRONG_PASSWORD: &str = "The password is not right. Check it and try again.";
const NOT_CONNECTED: &str = "Could not connect to this network. Check the password and that the router is close enough.";
const RADIO: &str = "Windows could not switch Wi-Fi. If this PC has a Wi-Fi switch or key, use that.";

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// None: this PC has no Wi-Fi adapter.
    pub wifi: Option<WifiSwitch>,
    pub networks: Vec<Network>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WifiSwitch {
    pub on: bool,
    /// False when Windows has no switch for it here, or a key on the PC keeps it off.
    pub switchable: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Network {
    pub id: String,
    pub kind: &'static str,
    pub name: String,
    /// "internet", "local" (connected, no internet), "disconnected" or "off" (a cable's adapter turned off).
    pub state: &'static str,
    pub signal: Option<u8>,
    /// Set by an organization: Windows does not let anyone change or forget it.
    pub managed: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    pub auto_connect: Option<bool>,
    pub metered: Option<bool>,
    /// "private", "public" or "domain"; only while connected.
    pub category: Option<&'static str>,
    /// "off", "on" or "daily".
    pub random_address: Option<&'static str>,
    pub security: Option<String>,
    pub has_password: bool,
    pub address: Option<Address>,
    pub adapter: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Address {
    #[serde(skip)]
    guid: String,
    #[serde(skip)]
    index: u32,
    #[serde(skip)]
    kind: u32,
    #[serde(skip)]
    up: bool,
    #[serde(skip)]
    alias: String,
    #[serde(skip)]
    description: String,
    pub automatic: bool,
    pub ip: Option<String>,
    pub mask: Option<String>,
    pub gateway: Option<String>,
    pub dns_automatic: bool,
    pub dns: Vec<String>,
    pub ipv6: Option<String>,
    pub mac: Option<String>,
    /// Bits per second.
    pub speed: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Nearby {
    /// Windows hides the networks around from apps without its location permission.
    pub blocked: bool,
    pub networks: Vec<NearbyNetwork>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NearbyNetwork {
    pub id: String,
    pub name: String,
    pub signal: u8,
    /// "open", "owe", "wpa", "wpa2", "wpa3", or "unsupported" (company sign-in, WEP).
    pub security: &'static str,
    /// The saved network it belongs to.
    pub saved: Option<String>,
    pub connected: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Join {
    pub name: String,
    /// The network's own bytes, in hexadecimal; missing for a hidden one, typed by name.
    pub id: Option<String>,
    pub security: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressChange {
    pub automatic: bool,
    #[serde(default)]
    pub ip: String,
    #[serde(default)]
    pub mask: String,
    #[serde(default)]
    pub gateway: String,
    pub dns_automatic: bool,
    #[serde(default)]
    pub dns: Vec<String>,
}

// ---------------------------------------------------------------- profiles

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// The start and end of the text inside the first `<tag …>…</tag>`.
fn inside(xml: &str, tag: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    loop {
        let open = from + xml[from..].find(&format!("<{tag}"))?;
        let after = open + tag.len() + 1;
        match xml[after..].chars().next()? {
            '>' | ' ' | '\t' | '\r' | '\n' => {
                let start = after + xml[after..].find('>')? + 1;
                if xml[..start].ends_with("/>") { return None; }
                return Some((start, start + xml[start..].find(&format!("</{tag}>"))?));
            }
            _ => from = after,
        }
    }
}

fn value<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    inside(xml, tag).map(|(start, end)| xml[start..end].trim())
}

fn replaced(xml: &str, tag: &str, text: &str) -> Option<String> {
    inside(xml, tag).map(|(start, end)| format!("{}{text}{}", &xml[..start], &xml[end..]))
}

fn with_auto_connect(xml: &str, on: bool) -> Option<String> {
    let mode = if on { "auto" } else { "manual" };
    let xml = match replaced(xml, "connectionMode", mode) {
        Some(xml) => xml,
        None => {
            let after = xml.find("</connectionType>")? + "</connectionType>".len();
            format!("{}<connectionMode>{mode}</connectionMode>{}", &xml[..after], &xml[after..])
        }
    };
    // Only a network joined by itself can give way to a better one.
    Some(if on { xml } else { replaced(&xml, "autoSwitch", "false").unwrap_or(xml) })
}

fn random_address(xml: &str) -> &'static str {
    let Some((start, end)) = inside(xml, "MacRandomization") else { return "off" };
    let block = &xml[start..end];
    if value(block, "enableRandomization") != Some("true") { "off" }
    else if value(block, "randomizeEveryday") == Some("true") { "daily" }
    else { "on" }
}

fn with_random_address(xml: &str, mode: &str) -> Option<String> {
    let mut block = format!("<enableRandomization>{}</enableRandomization>", mode != "off");
    if mode == "daily" { block += "<randomizeEveryday>true</randomizeEveryday>"; }
    if let Some((start, end)) = inside(xml, "MacRandomization") {
        // The seed keeps the made-up address of this network the same from one connection to the next.
        if let Some(seed) = value(&xml[start..end], "randomizationSeed") {
            block += &format!("<randomizationSeed>{seed}</randomizationSeed>");
        }
        return replaced(xml, "MacRandomization", &block);
    }
    let end = xml.rfind("</WLANProfile>")?;
    Some(format!("{}<MacRandomization xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v3\">{block}</MacRandomization>{}", &xml[..end], &xml[end..]))
}

fn with_password(xml: &str, password: &str) -> Option<String> {
    let xml = replaced(xml, "keyType", key_type(password, value(xml, "authentication") == Some("WPA3SAE")))?;
    let xml = replaced(&xml, "protected", "false")?;
    replaced(&xml, "keyMaterial", &escape(password))
}

fn key_type(password: &str, sae: bool) -> &'static str {
    if !sae && password.len() == 64 && password.bytes().all(|byte| byte.is_ascii_hexdigit()) { "networkKey" } else { "passPhrase" }
}

fn password_fits(security: &str, password: &str) -> bool {
    let length = password.len();
    match security {
        "wpa3" => (1..=63).contains(&length),
        _ => (8..=63).contains(&length) || key_type(password, false) == "networkKey",
    }
}

/// `transition` also lets a WPA3 network that still accepts WPA2 devices be joined; Windows 10 does not know it.
fn profile(name: &str, ssid: &[u8], security: &str, password: Option<&str>, hidden: bool, transition: bool) -> String {
    let (authentication, encryption) = match security {
        "wpa3" => ("WPA3SAE", "AES"),
        "wpa2" => ("WPA2PSK", "AES"),
        "wpa" => ("WPAPSK", "TKIP"),
        "owe" => ("OWE", "AES"),
        _ => ("open", "none"),
    };
    let hex: String = ssid.iter().map(|byte| format!("{byte:02X}")).collect();
    let transition = if transition && security == "wpa3" {
        "<transitionMode xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v4\">true</transitionMode>"
    } else { "" };
    let key = password.map(|password| format!(
        "<sharedKey><keyType>{}</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>",
        key_type(password, security == "wpa3"), escape(password))).unwrap_or_default();
    format!(
        "<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\"><name>{}</name>\
<SSIDConfig><SSID><hex>{hex}</hex></SSID><nonBroadcast>{hidden}</nonBroadcast></SSIDConfig>\
<connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security><authEncryption>\
<authentication>{authentication}</authentication><encryption>{encryption}</encryption><useOneX>false</useOneX>{transition}\
</authEncryption>{key}</security></MSM></WLANProfile>", escape(name))
}

fn bytes(hex: &str) -> Option<Vec<u8>> {
    if !hex.is_ascii() || hex.len() % 2 != 0 || hex.is_empty() || hex.len() > 64 { return None; }
    (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok()).collect()
}

/// The name of the security, as people know it.
fn security_name(xml: &str) -> Option<String> {
    Some(match value(xml, "authentication")? {
        "open" if value(xml, "encryption") == Some("WEP") => "WEP",
        "open" => return None,
        "WPAPSK" => "WPA-Personal",
        "WPA2PSK" => "WPA2-Personal",
        "WPA3SAE" => "WPA3-Personal",
        "WPA" => "WPA-Enterprise",
        "WPA2" => "WPA2-Enterprise",
        "WPA3" | "WPA3ENT" | "WPA3ENT192" => "WPA3-Enterprise",
        "OWE" => "Enhanced Open",
        other => other,
    }.to_owned())
}

// ---------------------------------------------------------------- what the elevated Aster may be asked

#[derive(Debug, Clone, PartialEq)]
enum Change {
    Private(String, bool),
    MeteredCable(String, bool),
    Cable(String, bool),
    /// Outer None: leave as it is. Inner None: automatic.
    Address { index: u32, ip: Option<Option<(Ipv4Addr, Ipv4Addr, Option<Ipv4Addr>)>>, dns: Option<Vec<Ipv4Addr>> },
}

fn guid_text(text: &str) -> Option<String> {
    let inner = text.strip_prefix('{')?.strip_suffix('}')?;
    let parts: Vec<_> = inner.split('-').collect();
    let right = parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12])
        && parts.iter().all(|part| part.bytes().all(|byte| byte.is_ascii_hexdigit()));
    right.then(|| text.to_ascii_uppercase())
}

fn is_mask(mask: Ipv4Addr) -> bool {
    let bits = u32::from(mask);
    bits != 0 && bits.leading_ones() + bits.trailing_zeros() == 32
}

fn usable(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast() && !ip.is_broadcast()
}

impl Change {
    fn arguments(&self) -> Vec<String> {
        let on = |on: &bool| if *on { "on" } else { "off" }.to_owned();
        match self {
            Change::Private(network, private) => vec!["private".into(), network.clone(), on(private)],
            Change::MeteredCable(adapter, metered) => vec!["metered".into(), adapter.clone(), on(metered)],
            Change::Cable(adapter, enabled) => vec!["cable".into(), adapter.clone(), on(enabled)],
            Change::Address { index, ip, dns } => vec!["address".into(), index.to_string(),
                match ip {
                    None => "keep".into(),
                    Some(None) => "auto".into(),
                    Some(Some((ip, mask, gateway))) => format!("{ip}/{mask}/{}", gateway.map(|ip| ip.to_string()).unwrap_or_else(|| "none".into())),
                },
                match dns {
                    None => "keep".into(),
                    Some(dns) if dns.is_empty() => "auto".into(),
                    Some(dns) => dns.iter().map(|ip| ip.to_string()).collect::<Vec<_>>().join(","),
                }],
        }
    }

    /// The elevated Aster trusts nothing it is given: identifiers and addresses only, never free text.
    fn parse(arguments: &[String]) -> Option<Change> {
        let on = |text: &str| match text { "on" => Some(true), "off" => Some(false), _ => None };
        let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
        match words[..] {
            ["private", network, private] => Some(Change::Private(guid_text(network)?, on(private)?)),
            ["metered", adapter, metered] => Some(Change::MeteredCable(guid_text(adapter)?, on(metered)?)),
            ["cable", adapter, enabled] => Some(Change::Cable(guid_text(adapter)?, on(enabled)?)),
            ["address", index, ip, dns] => {
                let index = index.parse().ok().filter(|index| *index > 0)?;
                let ip = match ip {
                    "keep" => None,
                    "auto" => Some(None),
                    given => {
                        let [ip, mask, gateway] = given.split('/').collect::<Vec<_>>()[..] else { return None };
                        let gateway = if gateway == "none" { None } else { Some(gateway.parse().ok().filter(|ip| usable(*ip))?) };
                        Some(Some((ip.parse().ok().filter(|ip| usable(*ip))?, mask.parse().ok().filter(|mask| is_mask(*mask))?, gateway)))
                    }
                };
                let dns = match dns {
                    "keep" => None,
                    "auto" => Some(Vec::new()),
                    given => Some(given.split(',').map(|ip| ip.parse().ok().filter(|ip| usable(*ip))).collect::<Option<Vec<_>>>()
                        .filter(|dns| dns.len() <= 2)?),
                };
                Some(Change::Address { index, ip, dns })
            }
            _ => None,
        }
    }
}

/// What to ask for, from what was typed; only what is different from now is changed.
fn address_change(now: &Address, wanted: &AddressChange) -> Result<Option<Change>, String> {
    let ip = |text: &str| text.trim().parse::<Ipv4Addr>().ok().filter(|ip| usable(*ip));
    let address = if wanted.automatic {
        (!now.automatic).then_some(None)
    } else {
        let host = ip(&wanted.ip).ok_or("Enter a valid IP address, such as 192.168.1.50.")?;
        let mask = wanted.mask.trim().parse::<Ipv4Addr>().ok().filter(|mask| is_mask(*mask)).ok_or("Enter a valid subnet mask, such as 255.255.255.0.")?;
        let gateway = if wanted.gateway.trim().is_empty() { None }
            else { Some(ip(&wanted.gateway).ok_or("Enter a valid gateway, usually the address of the router.")?) };
        let same = !now.automatic && now.ip.as_deref() == Some(&host.to_string()) && now.mask.as_deref() == Some(&mask.to_string())
            && now.gateway == gateway.map(|ip| ip.to_string());
        (!same).then_some(Some((host, mask, gateway)))
    };
    if wanted.dns_automatic && !wanted.automatic {
        return Err("With a manual IP address, the DNS servers have to be entered too.".into());
    }
    let dns = if wanted.dns_automatic {
        (!now.dns_automatic).then(Vec::new)
    } else {
        let servers = wanted.dns.iter().filter(|text| !text.trim().is_empty()).map(|text| ip(text)).collect::<Option<Vec<_>>>()
            .filter(|servers| !servers.is_empty() && servers.len() <= 2)
            .ok_or("Enter a valid DNS server, such as the address of the router.")?;
        let same = !now.dns_automatic && now.dns == servers.iter().map(|ip| ip.to_string()).collect::<Vec<_>>();
        (!same).then_some(servers)
    };
    Ok((address.is_some() || dns.is_some()).then_some(Change::Address { index: now.index, ip: address, dns }))
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::{mpsc, Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
    use windows::Networking::Connectivity::NetworkInformation;
    use windows::Win32::Networking::NetworkListManager::{
        INetworkListManager, NetworkListManager, NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED, NLM_NETWORK_CATEGORY_PRIVATE, NLM_NETWORK_CATEGORY_PUBLIC,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoIncrementMTAUsage, CLSCTX_ALL};
    use windows_sys::core::GUID;
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, HANDLE};
    use windows_sys::Win32::NetworkManagement::WiFi::*;

    /// One multithreaded apartment for the life of Aster, as in devices.rs.
    fn apartment() {
        static MTA: OnceLock<bool> = OnceLock::new();
        MTA.get_or_init(|| unsafe { CoIncrementMTAUsage() }.is_ok());
    }

    fn wide(text: &str) -> Vec<u16> { text.encode_utf16().chain([0]).collect() }

    fn text(units: &[u16]) -> String {
        String::from_utf16_lossy(&units[..units.iter().position(|unit| *unit == 0).unwrap_or(units.len())])
    }

    unsafe fn pointer_text(pointer: *const u16) -> String {
        if pointer.is_null() { return String::new(); }
        let mut length = 0;
        while *pointer.add(length) != 0 { length += 1; }
        String::from_utf16_lossy(std::slice::from_raw_parts(pointer, length))
    }

    fn guid_from(text: &str) -> Option<GUID> {
        let hex: String = guid_text(text)?.chars().filter(char::is_ascii_hexdigit).collect();
        u128::from_str_radix(&hex, 16).ok().map(GUID::from_u128)
    }

    fn guid_name(guid: &GUID) -> String {
        let d = guid.data4;
        format!("{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
            guid.data1, guid.data2, guid.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7])
    }

    fn com_guid(guid: &windows::core::GUID) -> String {
        guid_name(&GUID { data1: guid.data1, data2: guid.data2, data3: guid.data3, data4: guid.data4 })
    }

    // ------------------------------------------------------------ Wi-Fi

    struct Wlan(HANDLE);
    impl Wlan {
        /// None on a PC without the wireless service.
        fn open() -> Option<Self> {
            let (mut version, mut handle) = (0, null_mut());
            (unsafe { WlanOpenHandle(2, null(), &mut version, &mut handle) } == 0).then_some(Self(handle))
        }

        fn adapters(&self) -> Vec<(GUID, bool)> {
            let mut list: *mut WLAN_INTERFACE_INFO_LIST = null_mut();
            unsafe {
                if WlanEnumInterfaces(self.0, null(), &mut list) != 0 || list.is_null() { return Vec::new(); }
                let found = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), (*list).dwNumberOfItems as usize).iter()
                    .map(|item| (item.InterfaceGuid, item.isState == wlan_interface_state_connected)).collect();
                WlanFreeMemory(list as _);
                found
            }
        }

        /// The profile in use and its signal. Windows 11 answers only apps with its location permission.
        fn current(&self, adapter: &GUID) -> Option<(String, u8)> {
            let (mut size, mut data) = (0, null_mut());
            unsafe {
                if WlanQueryInterface(self.0, adapter, wlan_intf_opcode_current_connection, null(), &mut size, &mut data, null_mut()) != 0
                    || data.is_null() { return None; }
                let link = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
                let found = (text(&link.strProfileName), link.wlanAssociationAttributes.wlanSignalQuality.min(100) as u8);
                WlanFreeMemory(data);
                Some(found).filter(|(name, _)| !name.is_empty())
            }
        }

        fn profiles(&self, adapter: &GUID) -> Vec<(String, u32)> {
            let mut list: *mut WLAN_PROFILE_INFO_LIST = null_mut();
            unsafe {
                if WlanGetProfileList(self.0, adapter, null(), &mut list) != 0 || list.is_null() { return Vec::new(); }
                let found = std::slice::from_raw_parts((*list).ProfileInfo.as_ptr(), (*list).dwNumberOfItems as usize).iter()
                    .map(|item| (text(&item.strProfileName), item.dwFlags)).collect();
                WlanFreeMemory(list as _);
                found
            }
        }

        fn read(&self, adapter: &GUID, name: &str) -> Option<(String, u32)> {
            let (mut xml, mut flags, mut access) = (null_mut(), 0, 0);
            unsafe {
                if WlanGetProfile(self.0, adapter, wide(name).as_ptr(), null(), &mut xml, &mut flags, &mut access) != 0 || xml.is_null() { return None; }
                let found = pointer_text(xml);
                WlanFreeMemory(xml as _);
                Some((found, flags))
            }
        }

        fn write(&self, adapter: &GUID, xml: &str, flags: u32) -> Result<(), u32> {
            let mut reason = 0;
            // Who can use it stays as it was: whole PC, or this account only.
            let code = unsafe { WlanSetProfile(self.0, adapter, flags & WLAN_PROFILE_USER, wide(xml).as_ptr(), null(), 1, null(), &mut reason) };
            if code == 0 { return Ok(()); }
            crate::log::warn(&format!("network: Wi-Fi profile not saved, code {code}, reason {reason}"));
            Err(code)
        }

        fn delete(&self, adapter: &GUID, name: &str) -> u32 {
            unsafe { WlanDeleteProfile(self.0, adapter, wide(name).as_ptr(), null()) }
        }

        /// Connects and waits for the answer. Err: the reason Windows gave, 0 when it gave none in time.
        fn connect(&self, adapter: &GUID, name: &str) -> Result<(), u32> {
            type Answer = (bool, String, u32);
            unsafe extern "system" fn told(data: *mut L2_NOTIFICATION_DATA, context: *mut c_void) {
                if data.is_null() || context.is_null() { return; }
                let data = &*data;
                let code = data.NotificationCode as i32;
                let complete = code == wlan_notification_acm_connection_complete;
                if (!complete && code != wlan_notification_acm_connection_attempt_fail) || data.pData.is_null()
                    || (data.dwDataSize as usize) < std::mem::offset_of!(WLAN_CONNECTION_NOTIFICATION_DATA, strProfileXml) { return; }
                let link = data.pData as *const WLAN_CONNECTION_NOTIFICATION_DATA;
                let name = std::ptr::addr_of!((*link).strProfileName).read_unaligned();
                let reason = std::ptr::addr_of!((*link).wlanReasonCode).read_unaligned();
                if let Ok(sender) = (*(context as *const Mutex<mpsc::Sender<Answer>>)).lock() { let _ = sender.send((complete, text(&name), reason)); }
            }
            let (sender, answers) = mpsc::channel::<Answer>();
            let context = Box::new(Mutex::new(sender));
            let listen = |source| unsafe {
                WlanRegisterNotification(self.0, source, 0, if source == 0 { None } else { Some(told) },
                    &*context as *const Mutex<mpsc::Sender<Answer>> as *const c_void, null(), null_mut())
            };
            let listening = listen(WLAN_NOTIFICATION_SOURCE_ACM) == 0;
            let profile = wide(name);
            let request = WLAN_CONNECTION_PARAMETERS {
                wlanConnectionMode: wlan_connection_mode_profile, strProfile: profile.as_ptr(), pDot11Ssid: null_mut(),
                pDesiredBssidList: null_mut(), dot11BssType: dot11_BSS_type_infrastructure, dwFlags: 0,
            };
            let code = unsafe { WlanConnect(self.0, adapter, &request, null()) };
            let mut result = Err(0);
            if code == 0 && listening {
                let until = Instant::now() + Duration::from_secs(30);
                while let Ok((complete, whose, reason)) = answers.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    if whose != name { continue; }
                    result = if complete && reason == 0 { Ok(()) } else { Err(reason) };
                    if complete { break; }
                }
            }
            // Waits for a call under way: after this Windows no longer uses `context`.
            listen(WLAN_NOTIFICATION_SOURCE_NONE);
            drop(context);
            if let Err(reason) = result { crate::log::warn(&format!("network: Wi-Fi connection failed, code {code}, reason {reason}")); }
            result
        }
    }
    impl Drop for Wlan {
        fn drop(&mut self) { unsafe { WlanCloseHandle(self.0, null()); } }
    }

    fn why(reason: u32) -> String {
        // 0x48000–0x4FFFF: the keys did not match while the two sides were agreeing on them.
        if reason == WLAN_REASON_CODE_KEY_MISMATCH || (0x48000..0x50000).contains(&reason) { WRONG_PASSWORD } else { NOT_CONNECTED }.into()
    }

    /// The switch Windows itself uses, in Settings and in its quick panel.
    fn radio() -> Option<Radio> {
        apartment();
        Radio::GetRadiosAsync().and_then(|operation| operation.join()).ok()?.into_iter().find(|radio| radio.Kind() == Ok(RadioKind::WiFi))
    }

    pub fn wifi(on: bool) -> Result<(), String> {
        let radio = radio().ok_or(RADIO)?;
        let allowed = Radio::RequestAccessAsync().and_then(|operation| operation.join());
        let answer = radio.SetStateAsync(if on { RadioState::On } else { RadioState::Off }).and_then(|operation| operation.join());
        crate::log::info(&format!("network: Wi-Fi switched on={on}, allowed={}, answer={}",
            allowed.is_ok_and(|status| status == RadioAccessStatus::Allowed), answer.as_ref().map(|status| status.0).unwrap_or(-1)));
        match answer { Ok(RadioAccessStatus::Allowed) => Ok(()), _ => Err(RADIO.into()) }
    }

    // ------------------------------------------------------------ connections and adapters

    struct Connection { network: String, name: String, category: &'static str, internet: bool }

    /// What Windows knows of the connections in use, by adapter.
    fn connections() -> HashMap<String, Connection> {
        apartment();
        let mut found = HashMap::new();
        let mut read = || -> windows::core::Result<()> {
            unsafe {
                let manager: INetworkListManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)?;
                let list = manager.GetNetworkConnections()?;
                loop {
                    let (mut one, mut count) = ([None], 0);
                    list.Next(&mut one, Some(&mut count))?;
                    let [Some(connection)] = one else { break };
                    if count == 0 { break; }
                    let network = connection.GetNetwork()?;
                    let category = network.GetCategory()?;
                    found.insert(com_guid(&connection.GetAdapterId()?), Connection {
                        network: com_guid(&network.GetNetworkId()?),
                        name: network.GetName()?.to_string(),
                        category: if category == NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED { "domain" }
                            else if category == NLM_NETWORK_CATEGORY_PRIVATE { "private" } else { "public" },
                        internet: connection.IsConnectedToInternet()?.as_bool(),
                    });
                }
            }
            Ok(())
        };
        if let Err(error) = read() { crate::log::warn(&format!("network: connections not read, {:#x}", error.code().0)); }
        found
    }

    /// The Wi-Fi profile in use and its bars, for a Windows that keeps the WLAN answer to itself.
    fn profile_in_use(adapter: &str) -> Option<(String, Option<u8>)> {
        apartment();
        NetworkInformation::GetConnectionProfiles().ok()?.into_iter().find_map(|profile| {
            let id = profile.NetworkAdapter().and_then(|adapter| adapter.NetworkAdapterId()).ok()?;
            if com_guid(&id) != adapter { return None; }
            let bars = profile.GetSignalBars().and_then(|bars| bars.Value()).ok().map(|bars| bars.min(5) * 20);
            Some((profile.ProfileName().ok()?.to_string(), bars))
        })
    }

    fn addresses() -> Vec<Address> {
        use windows_sys::Win32::NetworkManagement::IpHelper::*;
        use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
        use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKET_ADDRESS};
        unsafe fn ip(address: &SOCKET_ADDRESS) -> Option<std::net::IpAddr> {
            if address.lpSockaddr.is_null() { return None; }
            let bytes = address.lpSockaddr as *const u8;
            match (*address.lpSockaddr).sa_family {
                AF_INET if address.iSockaddrLength >= 8 => Some(Ipv4Addr::from((bytes.add(4) as *const [u8; 4]).read_unaligned()).into()),
                AF_INET6 if address.iSockaddrLength >= 24 => Some(std::net::Ipv6Addr::from((bytes.add(8) as *const [u8; 16]).read_unaligned()).into()),
                _ => None,
            }
        }
        let mut size = 32 * 1024_u32;
        let mut buffer: Vec<u64> = Vec::new();
        let mut code = 111; // ERROR_BUFFER_OVERFLOW
        for _ in 0..4 {
            buffer = vec![0; (size as usize).div_ceil(8)];
            code = unsafe {
                GetAdaptersAddresses(AF_UNSPEC as u32, GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST,
                    null(), buffer.as_mut_ptr().cast(), &mut size)
            };
            if code != 111 { break; }
        }
        let mut found = Vec::new();
        if code != 0 { return found; }
        let mut next = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        unsafe {
            while let Some(adapter) = next.as_ref() {
                let guid = std::ffi::CStr::from_ptr(adapter.AdapterName.cast()).to_string_lossy().to_ascii_uppercase();
                let mut entry = Address {
                    index: adapter.Anonymous1.Anonymous.IfIndex, kind: adapter.IfType, up: adapter.OperStatus == IfOperStatusUp,
                    alias: pointer_text(adapter.FriendlyName), description: pointer_text(adapter.Description),
                    automatic: adapter.Anonymous2.Flags & IP_ADAPTER_DHCP_ENABLED != 0,
                    dns_automatic: !manual_dns(&guid), speed: Some(adapter.TransmitLinkSpeed).filter(|speed| *speed != u64::MAX).unwrap_or(0),
                    mac: (adapter.PhysicalAddressLength > 0).then(|| adapter.PhysicalAddress[..(adapter.PhysicalAddressLength as usize).min(8)].iter()
                        .map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join("-")),
                    guid, ..Default::default()
                };
                let mut unicast = adapter.FirstUnicastAddress;
                while let Some(one) = unicast.as_ref() {
                    match ip(&one.Address) {
                        Some(std::net::IpAddr::V4(ip)) if entry.ip.is_none() => {
                            entry.ip = Some(ip.to_string());
                            let prefix = u32::from(one.OnLinkPrefixLength).min(32);
                            entry.mask = Some(Ipv4Addr::from(u32::MAX.checked_shl(32 - prefix).unwrap_or(0)).to_string());
                        }
                        // fe80: addresses only mean something on this cable.
                        Some(std::net::IpAddr::V6(ip)) if entry.ipv6.is_none() && ip.segments()[0] & 0xffc0 != 0xfe80 => entry.ipv6 = Some(ip.to_string()),
                        _ => {}
                    }
                    unicast = one.Next;
                }
                let mut gateway = adapter.FirstGatewayAddress;
                while let Some(one) = gateway.as_ref() {
                    if let (None, Some(std::net::IpAddr::V4(ip))) = (&entry.gateway, ip(&one.Address)) { entry.gateway = Some(ip.to_string()); }
                    gateway = one.Next;
                }
                let mut dns = adapter.FirstDnsServerAddress;
                while let Some(one) = dns.as_ref() {
                    if let Some(std::net::IpAddr::V4(ip)) = ip(&one.Address) { entry.dns.push(ip.to_string()); }
                    dns = one.Next;
                }
                found.push(entry);
                next = adapter.Next;
            }
        }
        found
    }

    fn manual_dns(adapter: &str) -> bool {
        winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
            .open_subkey(format!(r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\{adapter}"))
            .is_ok_and(|key| ["NameServer", "ProfileNameServer"].iter()
                .any(|name| key.get_value::<String, _>(name).is_ok_and(|servers| !servers.trim().is_empty())))
    }

    const ADAPTERS: &str = "{4D36E972-E325-11CE-BFC1-08002BE10318}";

    struct Card { guid: String, description: String, disabled: bool }

    /// The network cards with a socket for the cable, turned-off ones included: Windows leaves those out of
    /// every list of connections, and someone who turned one off from here has to find it again.
    fn cards() -> Vec<Card> {
        use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{CM_Get_DevNode_Status, CM_Locate_DevNodeW, CM_PROB_DISABLED};
        let Ok(class) = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
            .open_subkey(format!(r"SYSTEM\CurrentControlSet\Control\Class\{ADAPTERS}")) else { return Vec::new() };
        class.enum_keys().flatten().filter(|name| name.len() == 4 && name.bytes().all(|byte| byte.is_ascii_digit())).filter_map(|name| {
            let key = class.open_subkey(name).ok()?;
            // Ethernet (6) over a real cable (14), on a card of the PC or on a USB one.
            if key.get_value::<u32, _>("*IfType").ok()? != 6 || key.get_value::<u32, _>("*PhysicalMediaType").ok()? != 14 { return None; }
            let device: String = key.get_value("DeviceInstanceID").ok()?;
            let bus = device.to_ascii_uppercase();
            if !bus.starts_with(r"PCI\") && !bus.starts_with(r"USB\") { return None; }
            let (mut node, mut status, mut problem) = (0, 0, 0);
            unsafe {
                // A card no longer in the PC has no node.
                if CM_Locate_DevNodeW(&mut node, wide(&device).as_ptr(), 0) != 0 || CM_Get_DevNode_Status(&mut status, &mut problem, node, 0) != 0 { return None; }
            }
            Some(Card {
                guid: guid_text(&key.get_value::<String, _>("NetCfgInstanceId").ok()?)?,
                description: key.get_value("DriverDesc").unwrap_or_default(), disabled: problem == CM_PROB_DISABLED,
            })
        }).collect()
    }

    fn alias(adapter: &str) -> Option<String> {
        winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
            .open_subkey(format!(r"SYSTEM\CurrentControlSet\Control\Network\{ADAPTERS}\{adapter}\Connection")).ok()?
            .get_value::<String, _>("Name").ok().filter(|name| !name.is_empty())
    }

    // ------------------------------------------------------------ what Settings asks

    fn wifi_id(adapter: &str, profile: &str) -> String { format!("wifi|{adapter}|{profile}") }

    enum Which { Wifi(GUID, String, String), Cable(String) }
    fn which(id: &str) -> Result<Which, String> {
        let mut parts = id.splitn(3, '|');
        let found = match (parts.next(), parts.next().and_then(guid_text), parts.next()) {
            (Some("wifi"), Some(adapter), Some(profile)) => guid_from(&adapter).map(|guid| Which::Wifi(guid, adapter, profile.to_owned())),
            (Some("ethernet"), Some(adapter), None) => Some(Which::Cable(adapter)),
            _ => None,
        };
        found.ok_or_else(|| FAILED.into())
    }

    /// The profile an adapter is using now, and its signal.
    fn in_use(wlan: &Wlan, guid: &GUID, connected: bool) -> Option<(String, Option<u8>)> {
        if !connected { return None; }
        wlan.current(guid).map(|(name, signal)| (name, Some(signal))).or_else(|| profile_in_use(&guid_name(guid)))
    }

    pub fn status() -> Status {
        let connections = connections();
        let mut networks: Vec<Network> = Vec::new();
        let mut switch = None;
        if let Some(wlan) = Wlan::open() {
            let adapters = wlan.adapters();
            if !adapters.is_empty() {
                let state = radio().and_then(|radio| radio.State().ok());
                switch = Some(WifiSwitch { on: state.is_none_or(|state| state == RadioState::On),
                    switchable: state.is_some_and(|state| state == RadioState::On || state == RadioState::Off) });
            }
            for (guid, connected) in adapters {
                let adapter = guid_name(&guid);
                let current = in_use(&wlan, &guid, connected);
                for (name, flags) in wlan.profiles(&guid) {
                    let here = current.as_ref().filter(|(in_use, _)| *in_use == name);
                    let entry = Network {
                        id: wifi_id(&adapter, &name), kind: "wifi",
                        state: if here.is_none() { "disconnected" } else if connections.get(&adapter).is_some_and(|link| link.internet) { "internet" } else { "local" },
                        signal: here.and_then(|(_, signal)| *signal), managed: flags & WLAN_PROFILE_GROUP_POLICY != 0, name,
                    };
                    // Two adapters remember the same networks: one row, the connected one.
                    match networks.iter().position(|known| known.name == entry.name) {
                        Some(at) if here.is_some() => networks[at] = entry,
                        Some(_) => {}
                        None => networks.push(entry),
                    }
                }
            }
        }
        let cards = cards();
        for address in addresses() {
            let card = cards.iter().any(|card| card.guid == address.guid);
            // A card behind a virtual switch has no address of its own: the switch is the connection then.
            if address.kind != 6 || !address.up || !(card && (address.ip.is_some() || address.ipv6.is_some()) || address.gateway.is_some()) { continue; }
            let link = connections.get(&address.guid);
            networks.push(Network {
                id: format!("ethernet|{}", address.guid), kind: "ethernet",
                name: link.map(|link| link.name.clone()).filter(|name| !name.is_empty()).unwrap_or(address.alias),
                state: if link.is_some_and(|link| link.internet) { "internet" } else { "local" }, signal: None, managed: false,
            });
        }
        for card in cards.into_iter().filter(|card| card.disabled) {
            networks.push(Network { id: format!("ethernet|{}", card.guid), kind: "ethernet",
                name: alias(&card.guid).unwrap_or(card.description), state: "off", signal: None, managed: false });
        }
        // In use first; the others stay in the order in which Windows prefers them.
        networks.sort_by_key(|network| matches!(network.state, "disconnected" | "off"));
        Status { wifi: switch, networks }
    }

    fn metered_wifi(adapter: &GUID, profile: &str) -> Option<bool> {
        use windows_sys::Win32::NetworkManagement::WindowsConnectionManager::*;
        let (mut size, mut data) = (0, null_mut());
        unsafe {
            if WcmQueryProperty(adapter, wide(profile).as_ptr(), wcm_intf_property_connection_cost, null(), &mut size, &mut data) != 0 || data.is_null() { return None; }
            let cost = (size as usize >= std::mem::size_of::<WCM_CONNECTION_COST_DATA>())
                .then(|| (data as *const WCM_CONNECTION_COST_DATA).read_unaligned().ConnectionCost);
            WcmFreeMemory(data as _);
            cost.map(|cost| cost as i32 & (WCM_CONNECTION_COST_FIXED | WCM_CONNECTION_COST_VARIABLE) != 0)
        }
    }

    const USAGE: &str = r"SOFTWARE\Microsoft\DusmSvc\Profiles";
    fn metered_cable(adapter: &str) -> bool {
        winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey(format!(r"{USAGE}\{adapter}\*"))
            .is_ok_and(|key| key.get_value::<u32, _>("UserCost").is_ok_and(|cost| cost == 2))
    }

    pub fn details(id: &str) -> Result<Details, String> {
        let connections = connections();
        let address = |adapter: &str| addresses().into_iter().find(|address| address.guid == adapter && address.up);
        match which(id)? {
            Which::Wifi(guid, adapter, profile) => {
                let wlan = Wlan::open().ok_or(FAILED)?;
                let (xml, _) = wlan.read(&guid, &profile).ok_or(FAILED)?;
                let connected = wlan.adapters().iter().any(|(one, connected)| guid_name(one) == adapter
                    && in_use(&wlan, one, *connected).is_some_and(|(name, _)| name == profile));
                let address = if connected { address(&adapter) } else { None };
                Ok(Details {
                    auto_connect: Some(value(&xml, "connectionMode") != Some("manual")), metered: metered_wifi(&guid, &profile),
                    category: connections.get(&adapter).filter(|_| connected).map(|link| link.category),
                    random_address: Some(random_address(&xml)), security: security_name(&xml),
                    has_password: inside(&xml, "keyMaterial").is_some(),
                    adapter: address.as_ref().map(|address| address.description.clone()), address,
                })
            }
            Which::Cable(adapter) => {
                let address = address(&adapter);
                Ok(Details {
                    metered: address.as_ref().map(|_| metered_cable(&adapter)), category: connections.get(&adapter).map(|link| link.category),
                    adapter: address.as_ref().map(|address| address.description.clone())
                        .or_else(|| cards().into_iter().find(|card| card.guid == adapter).map(|card| card.description)),
                    address, ..Default::default()
                })
            }
        }
    }

    pub fn nearby(scan: bool) -> Nearby {
        let mut found = Nearby { blocked: false, networks: Vec::new() };
        let Some(wlan) = Wlan::open() else { return found };
        for (guid, connected) in wlan.adapters() {
            let adapter = guid_name(&guid);
            if scan { found.blocked |= unsafe { WlanScan(wlan.0, &guid, null(), null(), null()) } == ERROR_ACCESS_DENIED; }
            let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = null_mut();
            let code = unsafe { WlanGetAvailableNetworkList(wlan.0, &guid, 0, null(), &mut list) };
            if code != 0 || list.is_null() { found.blocked |= code == ERROR_ACCESS_DENIED; continue; }
            let networks = unsafe { std::slice::from_raw_parts((*list).Network.as_ptr(), (*list).dwNumberOfItems as usize) };
            for network in networks {
                let ssid = &network.dot11Ssid.ucSSID[..(network.dot11Ssid.uSSIDLength as usize).min(32)];
                // A hidden network answers without a name; it is joined by typing it.
                if ssid.iter().all(|byte| *byte == 0) || network.dot11BssType != dot11_BSS_type_infrastructure { continue; }
                let wep = matches!(network.dot11DefaultCipherAlgorithm, DOT11_CIPHER_ALGO_WEP | DOT11_CIPHER_ALGO_WEP40 | DOT11_CIPHER_ALGO_WEP104);
                let saved = text(&network.strProfileName);
                let entry = NearbyNetwork {
                    id: ssid.iter().map(|byte| format!("{byte:02X}")).collect(), name: String::from_utf8_lossy(ssid).into_owned(),
                    signal: network.wlanSignalQuality.min(100) as u8,
                    security: match network.dot11DefaultAuthAlgorithm {
                        _ if wep => "unsupported",
                        DOT11_AUTH_ALGO_80211_OPEN => "open",
                        DOT11_AUTH_ALGO_OWE => "owe",
                        DOT11_AUTH_ALGO_WPA_PSK => "wpa",
                        DOT11_AUTH_ALGO_RSNA_PSK => "wpa2",
                        DOT11_AUTH_ALGO_WPA3_SAE => "wpa3",
                        _ => "unsupported",
                    },
                    saved: (!saved.is_empty()).then(|| wifi_id(&adapter, &saved)),
                    connected: connected && network.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                };
                // The same network is listed once for each profile and security: the saved one stands for all.
                match found.networks.iter().position(|known| known.id == entry.id) {
                    Some(at) => {
                        let known = &mut found.networks[at];
                        let signal = known.signal.max(entry.signal);
                        if (entry.connected, entry.saved.is_some()) > (known.connected, known.saved.is_some()) { *known = entry; }
                        known.signal = signal;
                    }
                    None => found.networks.push(entry),
                }
            }
            unsafe { WlanFreeMemory(list as _); }
        }
        found.networks.sort_by_key(|network| (!network.connected, std::cmp::Reverse(network.signal)));
        found
    }

    pub fn join(request: &Join) -> Result<(), String> {
        let wlan = Wlan::open().ok_or(NOT_CONNECTED)?;
        let guid = wlan.adapters().first().ok_or(NOT_CONNECTED)?.0;
        let name = request.name.trim_matches('\0');
        let hidden = request.id.is_none();
        let ssid = match &request.id { Some(id) => bytes(id), None => Some(name.as_bytes().to_vec()) }
            .filter(|ssid| (1..=32).contains(&ssid.len())).ok_or(NOT_CONNECTED)?;
        let password = request.password.as_deref().filter(|password| !password.is_empty());
        // A hidden network does not say how it is protected: WPA2 first, which most routers accept, then WPA3.
        let kinds: Vec<&str> = match (request.security.as_deref(), password) {
            (Some(kind @ ("open" | "owe")), _) => vec![kind],
            (Some(kind @ ("wpa" | "wpa2" | "wpa3")), Some(_)) => vec![kind],
            (None, None) => vec!["open"],
            (None, Some(_)) => vec!["wpa2", "wpa3"],
            _ => return Err(NOT_CONNECTED.into()),
        };
        // Back as it was if this does not work out: a network already known keeps its settings.
        let before = wlan.read(&guid, name);
        let mut answer = NOT_CONNECTED.to_owned();
        for kind in kinds {
            let key = password.filter(|_| !matches!(kind, "open" | "owe"));
            if key.is_some_and(|key| !password_fits(kind, key)) { answer = WRONG_PASSWORD.into(); continue; }
            let saved = wlan.write(&guid, &profile(name, &ssid, kind, key, hidden, true), 0)
                .or_else(|code| if kind == "wpa3" { wlan.write(&guid, &profile(name, &ssid, kind, key, hidden, false), 0) } else { Err(code) });
            if saved.is_err() { continue; }
            match wlan.connect(&guid, name) {
                Ok(()) => { crate::log::info("network: joined a Wi-Fi network"); return Ok(()); }
                Err(reason) => answer = why(reason),
            }
        }
        match before {
            Some((xml, flags)) => { let _ = wlan.write(&guid, &xml, flags); }
            None => { wlan.delete(&guid, name); }
        }
        Err(answer)
    }

    pub fn password(id: &str, password: &str) -> Result<(), String> {
        let Which::Wifi(guid, _, name) = which(id)? else { return Err(FAILED.into()) };
        let wlan = Wlan::open().ok_or(FAILED)?;
        let (before, flags) = wlan.read(&guid, &name).ok_or(FAILED)?;
        let kind = if value(&before, "authentication") == Some("WPA3SAE") { "wpa3" } else { "wpa2" };
        if !password_fits(kind, password) { return Err(WRONG_PASSWORD.into()); }
        wlan.write(&guid, &with_password(&before, password).ok_or(FAILED)?, flags).map_err(|_| FAILED)?;
        wlan.connect(&guid, &name).map_err(|reason| {
            let _ = wlan.write(&guid, &before, flags);
            why(reason)
        })
    }

    pub fn connect(id: &str) -> Result<(), String> {
        match which(id)? {
            Which::Wifi(guid, _, name) => Wlan::open().ok_or(NOT_CONNECTED)?.connect(&guid, &name).map_err(why),
            Which::Cable(adapter) => elevate(&Change::Cable(adapter, true)),
        }
    }

    pub fn disconnect(id: &str) -> Result<(), String> {
        match which(id)? {
            Which::Wifi(guid, ..) => {
                let wlan = Wlan::open().ok_or(FAILED)?;
                if unsafe { WlanDisconnect(wlan.0, &guid, null()) } == 0 { Ok(()) } else { Err(FAILED.into()) }
            }
            Which::Cable(adapter) => elevate(&Change::Cable(adapter, false)),
        }
    }

    pub fn forget(id: &str) -> Result<(), String> {
        let Which::Wifi(_, _, name) = which(id)? else { return Err(FAILED.into()) };
        let wlan = Wlan::open().ok_or(FAILED)?;
        // Every adapter keeps its own copy, and the list shows one row for all of them.
        let codes: Vec<_> = wlan.adapters().iter().filter(|(guid, _)| wlan.profiles(guid).iter().any(|(one, _)| *one == name))
            .map(|(guid, _)| wlan.delete(guid, &name)).collect();
        if codes.iter().any(|code| *code != 0) { crate::log::warn(&format!("network: Wi-Fi network not forgotten, codes {codes:?}")); }
        if !codes.is_empty() && codes.iter().all(|code| *code == 0) { Ok(()) } else { Err(FAILED.into()) }
    }

    fn edit(id: &str, change: impl FnOnce(&str) -> Option<String>) -> Result<(), String> {
        let Which::Wifi(guid, _, name) = which(id)? else { return Err(FAILED.into()) };
        let wlan = Wlan::open().ok_or(FAILED)?;
        let (xml, flags) = wlan.read(&guid, &name).ok_or(FAILED)?;
        wlan.write(&guid, &change(&xml).ok_or(FAILED)?, flags).map_err(|_| FAILED.into())
    }

    pub fn auto_connect(id: &str, on: bool) -> Result<(), String> { edit(id, |xml| with_auto_connect(xml, on)) }

    pub fn random(id: &str, mode: &str) -> Result<(), String> {
        if !["off", "on", "daily"].contains(&mode) { return Err(FAILED.into()); }
        edit(id, |xml| with_random_address(xml, mode))
    }

    pub fn metered(id: &str, on: bool) -> Result<(), String> {
        use windows_sys::Win32::NetworkManagement::WindowsConnectionManager::*;
        match which(id)? {
            Which::Wifi(guid, _, name) => {
                let cost = WCM_CONNECTION_COST_DATA {
                    ConnectionCost: (if on { WCM_CONNECTION_COST_FIXED } else { WCM_CONNECTION_COST_UNRESTRICTED }) as _,
                    CostSource: WCM_CONNECTION_COST_SOURCE_USER,
                };
                let code = unsafe {
                    WcmSetProperty(&guid, wide(&name).as_ptr(), wcm_intf_property_connection_cost, null(),
                        std::mem::size_of_val(&cost) as u32, std::ptr::from_ref(&cost).cast())
                };
                if code == 0 { return Ok(()); }
                crate::log::warn(&format!("network: metered not set, code {code}"));
                Err(FAILED.into())
            }
            Which::Cable(adapter) => elevate(&Change::MeteredCable(adapter, on)),
        }
    }

    pub fn private(id: &str, private: bool) -> Result<(), String> {
        let (Which::Wifi(_, adapter, _) | Which::Cable(adapter)) = which(id)?;
        let network = connections().remove(&adapter).ok_or(FAILED)?.network;
        elevate(&Change::Private(network, private))
    }

    pub fn address(id: &str, wanted: &AddressChange) -> Result<(), String> {
        let (Which::Wifi(_, adapter, _) | Which::Cable(adapter)) = which(id)?;
        let now = addresses().into_iter().find(|address| address.guid == adapter).ok_or(FAILED)?;
        match address_change(&now, wanted)? { Some(change) => elevate(&change), None => Ok(()) }
    }

    // ------------------------------------------------------------ the changes that need an administrator

    fn elevate(change: &Change) -> Result<(), String> {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
        use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
        let exe = std::env::current_exe().map_err(|_| FAILED)?;
        let arguments = change.arguments();
        let (file, verb, line) = (wide(&exe.to_string_lossy()), wide("runas"), wide(&format!("--change-network {}", arguments.join(" "))));
        unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            info.lpParameters = line.as_ptr();
            if ShellExecuteExW(&mut info) == 0 {
                return Err(if GetLastError() == ERROR_CANCELLED { DECLINED } else { FAILED }.into());
            }
            if info.hProcess.is_null() { return Err(FAILED.into()); }
            WaitForSingleObject(info.hProcess, INFINITE);
            let mut code = 1;
            let read = GetExitCodeProcess(info.hProcess, &mut code);
            CloseHandle(info.hProcess);
            crate::log::info(&format!("network: {} changed as administrator, code {code}", arguments[0]));
            if read != 0 && code == 0 { Ok(()) } else { Err(FAILED.into()) }
        }
    }

    /// Windows' own netsh, without a console window.
    fn netsh(arguments: &[&str]) -> bool {
        use std::os::windows::process::CommandExt;
        let windows = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
        // CREATE_NO_WINDOW
        std::process::Command::new(windows.join(r"System32\netsh.exe")).args(arguments).creation_flags(0x0800_0000)
            .output().is_ok_and(|output| output.status.success())
    }

    pub(super) fn apply(change: &Change) -> bool {
        match change {
            Change::Private(network, private) => {
                apartment();
                let Some(id) = guid_from(network) else { return false };
                let id = windows::core::GUID { data1: id.data1, data2: id.data2, data3: id.data3, data4: id.data4 };
                unsafe {
                    CoCreateInstance::<_, INetworkListManager>(&NetworkListManager, None, CLSCTX_ALL)
                        .and_then(|manager| manager.GetNetwork(id))
                        .and_then(|network| network.SetCategory(if *private { NLM_NETWORK_CATEGORY_PRIVATE } else { NLM_NETWORK_CATEGORY_PUBLIC }))
                }.is_ok()
            }
            Change::Cable(adapter, on) => alias(adapter).is_some_and(|name| netsh(&["interface", "set", "interface",
                &format!("name={name}"), if *on { "admin=enabled" } else { "admin=disabled" }])),
            Change::MeteredCable(adapter, metered) => {
                let saved = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).create_subkey(format!(r"{USAGE}\{adapter}\*"))
                    .and_then(|(key, _)| key.set_value("UserCost", &(if *metered { 2_u32 } else { 0 })));
                saved.is_ok() && restart_usage_service()
            }
            Change::Address { index, ip, dns } => {
                let name = format!("name={index}");
                let ip = match ip {
                    None => true,
                    Some(None) => netsh(&["interface", "ipv4", "set", "address", &name, "source=dhcp"]),
                    Some(Some((ip, mask, gateway))) => netsh(&["interface", "ipv4", "set", "address", &name, "source=static",
                        &format!("address={ip}"), &format!("mask={mask}"),
                        &format!("gateway={}", gateway.map(|ip| ip.to_string()).unwrap_or_else(|| "none".into()))]),
                };
                let dns = match dns.as_deref() {
                    None => true,
                    Some([]) => netsh(&["interface", "ipv4", "set", "dnsservers", &name, "source=dhcp"]),
                    Some([first, others @ ..]) => netsh(&["interface", "ipv4", "set", "dnsservers", &name, "source=static",
                            &format!("address={first}"), "register=primary", "validate=no"])
                        && others.iter().enumerate().all(|(at, server)| netsh(&["interface", "ipv4", "add", "dnsservers", &name,
                            &format!("address={server}"), &format!("index={}", at + 2), "validate=no"])),
                };
                ip && dns
            }
        }
    }

    /// The service that counts data reads a cable's setting only as it starts.
    fn restart_usage_service() -> bool {
        use windows_sys::Win32::System::Services::*;
        unsafe {
            let manager = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
            if manager.is_null() { return false; }
            let service = OpenServiceW(manager, wide("DusmSvc").as_ptr(), SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS);
            let mut started = false;
            if !service.is_null() {
                let mut status: SERVICE_STATUS = std::mem::zeroed();
                ControlService(service, SERVICE_CONTROL_STOP, &mut status);
                for _ in 0..50 {
                    if QueryServiceStatus(service, &mut status) == 0 || status.dwCurrentState == SERVICE_STOPPED { break; }
                    std::thread::sleep(Duration::from_millis(100));
                }
                started = StartServiceW(service, 0, null()) != 0;
                CloseServiceHandle(service);
            }
            CloseServiceHandle(manager);
            started
        }
    }
}

/// `--change-network …`, started elevated by Aster itself: one change, then the end.
pub fn change_from_command_line() {
    #[cfg(windows)]
    {
        let arguments: Vec<String> = std::env::args().skip(2).collect();
        let done = Change::parse(&arguments).is_some_and(|change| native::apply(&change));
        std::process::exit(if done { 0 } else { 1 });
    }
}

async fn asked<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|error| error.to_string())?
}

macro_rules! on_windows {
    ($work:expr) => {{
        #[cfg(windows)]
        { asked(move || $work).await }
        #[cfg(not(windows))]
        { Err(FAILED.to_owned()) }
    }};
}

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_status() -> Result<Status, String> { on_windows!(Ok(native::status())) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_details(id: String) -> Result<Details, String> { on_windows!(native::details(&id)) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_wifi(on: bool) -> Result<(), String> { on_windows!(native::wifi(on)) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_nearby(scan: bool) -> Result<Nearby, String> { on_windows!(Ok(native::nearby(scan))) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_join(request: Join) -> Result<(), String> { on_windows!(native::join(&request)) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_password(id: String, password: String) -> Result<(), String> { on_windows!(native::password(&id, &password)) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_connect(id: String) -> Result<(), String> { on_windows!(native::connect(&id)) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_disconnect(id: String) -> Result<(), String> { on_windows!(native::disconnect(&id)) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_forget(id: String) -> Result<(), String> { on_windows!(native::forget(&id)) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_auto_connect(id: String, on: bool) -> Result<(), String> { on_windows!(native::auto_connect(&id, on)) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_random_address(id: String, mode: String) -> Result<(), String> { on_windows!(native::random(&id, &mode)) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_metered(id: String, on: bool) -> Result<(), String> { on_windows!(native::metered(&id, on)) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_private(id: String, private: bool) -> Result<(), String> { on_windows!(native::private(&id, private)) }

#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn network_address(id: String, change: AddressChange) -> Result<(), String> { on_windows!(native::address(&id, &change)) }

/// The page of Windows Settings with the location permission, opened only when somebody chooses it.
#[tauri::command]
pub async fn network_location_settings(app: tauri::AppHandle) -> Result<(), String> {
    crate::launcher::open_external_window(app, "ms-settings:privacy-location".into()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADAPTER: &str = "{0A1B2C3D-0000-1111-2222-333344445555}";

    fn words(change: &Change) -> Vec<String> { change.arguments() }

    #[test]
    fn a_profile_carries_the_name_and_the_password_safely() {
        let xml = profile("Casa & <Mare>", "Casa".as_bytes(), "wpa2", Some("pass<word>&1"), false, true);
        assert!(xml.contains("<name>Casa &amp; &lt;Mare&gt;</name>"));
        assert_eq!(value(&xml, "hex"), Some("43617361"));
        assert_eq!(value(&xml, "keyMaterial"), Some("pass&lt;word&gt;&amp;1"));
        assert_eq!(value(&xml, "authentication"), Some("WPA2PSK"));
        assert!(!xml.contains("transitionMode"));
        assert!(profile("a", b"a", "wpa3", Some("x"), false, true).contains("transitionMode"));
        let open = profile("a", b"a", "open", None, true, true);
        assert_eq!((value(&open, "encryption"), value(&open, "nonBroadcast")), (Some("none"), Some("true")));
        assert!(!open.contains("sharedKey"));
        assert!(roxmltree::Document::parse(&xml).is_ok() && roxmltree::Document::parse(&open).is_ok());
    }

    #[test]
    fn a_saved_profile_changes_only_what_is_asked() {
        let xml = profile("a", b"a", "wpa2", Some("12345678"), false, true);
        let manual = with_auto_connect(&xml, false).unwrap();
        assert_eq!(value(&manual, "connectionMode"), Some("manual"));
        assert_eq!(with_auto_connect(&manual, true).unwrap(), xml);
        assert_eq!(value(&with_auto_connect(&xml.replace("<connectionMode>auto</connectionMode>", ""), false).unwrap(), "connectionMode"), Some("manual"));
        assert_eq!(random_address(&xml), "off");
        let daily = with_random_address(&xml, "daily").unwrap();
        assert_eq!(random_address(&daily), "daily");
        let seeded = daily.replace("</MacRandomization>", "<randomizationSeed>7</randomizationSeed></MacRandomization>");
        let on = with_random_address(&seeded, "on").unwrap();
        assert_eq!((random_address(&on), value(&on, "randomizationSeed")), ("on", Some("7")));
        assert_eq!(random_address(&with_random_address(&on, "off").unwrap()), "off");
        assert!(roxmltree::Document::parse(&on).is_ok());
        let protected = xml.replace("<protected>false", "<protected>true");
        let new = with_password(&protected, "abcdefgh").unwrap();
        assert_eq!((value(&new, "protected"), value(&new, "keyMaterial")), (Some("false"), Some("abcdefgh")));
    }

    #[test]
    fn passwords_have_the_length_each_security_wants() {
        assert!(!password_fits("wpa2", "short") && password_fits("wpa2", "longenough"));
        assert!(password_fits("wpa2", &"a".repeat(64)) && !password_fits("wpa2", &"z".repeat(64)));
        assert!(password_fits("wpa3", "short"));
    }

    #[test]
    fn the_elevated_side_takes_only_identifiers_and_addresses() {
        for change in [
            Change::Private(ADAPTER.into(), true), Change::Cable(ADAPTER.into(), false), Change::MeteredCable(ADAPTER.into(), true),
            Change::Address { index: 12, ip: Some(None), dns: Some(Vec::new()) },
            Change::Address { index: 12, ip: None, dns: Some(vec![Ipv4Addr::new(192, 168, 1, 1)]) },
            Change::Address { index: 3, ip: Some(Some((Ipv4Addr::new(192, 168, 1, 50), Ipv4Addr::new(255, 255, 255, 0), None))), dns: None },
        ] {
            assert_eq!(Change::parse(&words(&change)), Some(change.clone()));
            assert!(words(&change).iter().all(|word| !word.contains(char::is_whitespace)));
        }
        let parse = |line: &str| Change::parse(&line.split(' ').map(str::to_owned).collect::<Vec<_>>());
        for bad in ["cable Ethernet on", "address 0 auto auto", "address 5 1.2.3.4/255.0.255.0/none keep", "address 5 keep 8.8.8.8,x", "private {1} on", "other"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_a_different_address_is_changed() {
        let now = Address { index: 9, automatic: true, dns_automatic: true, ..Default::default() };
        let mut wanted = AddressChange { automatic: true, ip: String::new(), mask: String::new(), gateway: String::new(), dns_automatic: true, dns: vec![] };
        assert_eq!(address_change(&now, &wanted), Ok(None));
        wanted.dns_automatic = false;
        wanted.dns = vec!["192.168.1.1".into(), " ".into()];
        assert_eq!(address_change(&now, &wanted), Ok(Some(Change::Address { index: 9, ip: None, dns: Some(vec![Ipv4Addr::new(192, 168, 1, 1)]) })));
        wanted.automatic = false;
        wanted.ip = "192.168.1.50".into();
        wanted.mask = "255.255.0.255".into();
        assert!(address_change(&now, &wanted).is_err());
        wanted.mask = "255.255.255.0".into();
        assert!(matches!(address_change(&now, &wanted), Ok(Some(Change::Address { ip: Some(Some(_)), .. }))));
        wanted.dns_automatic = true;
        assert!(address_change(&now, &wanted).is_err());
    }
}
