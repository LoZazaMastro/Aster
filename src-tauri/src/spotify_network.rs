use std::path::Path;
use windows::core::{w, Interface};
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, NetFwPolicy2, NET_FW_ACTION_ALLOW, NET_FW_ACTION_BLOCK,
    NET_FW_IP_PROTOCOL_ANY, NET_FW_IP_PROTOCOL_TCP, NET_FW_IP_PROTOCOL_UDP, NET_FW_PROFILE2_DOMAIN,
    NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC, NET_FW_RULE_DIR_IN,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::ShellExecuteW;

const TCP: u8 = 1;
const UDP: u8 = 2;
const DISCOVERY: u8 = TCP | UDP;

#[derive(Clone, Copy, Default)]
struct Permission {
    allowed: u8,
    blocked: u8,
    configured: bool,
    can_prompt: bool,
}

impl Permission {
    fn can_start_discovery(self) -> bool {
        let granted = self.allowed & !self.blocked == DISCOVERY;
        granted || (self.can_prompt && !self.configured)
    }
}

struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn discovery_can_start(executable: &Path) -> windows::core::Result<bool> {
    let executable = executable.to_string_lossy().to_lowercase();
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _com = Com;
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
        let current = policy.CurrentProfileTypes()?;
        let mut profiles = Vec::new();
        for profile in [NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC] {
            if current & profile.0 == 0 {
                continue;
            }
            if policy.get_FirewallEnabled(profile)?.0 == 0 {
                return Ok(true);
            }
            if policy.get_BlockAllInboundTraffic(profile)?.0 == 0 {
                let allowed = if policy.get_DefaultInboundAction(profile)? == NET_FW_ACTION_ALLOW { DISCOVERY } else { 0 };
                let can_prompt = policy.get_NotificationsDisabled(profile)?.0 == 0;
                profiles.push((profile.0, Permission { allowed, can_prompt, ..Permission::default() }));
            }
        }
        if current == 0 {
            return Ok(true);
        }
        let rules: IEnumVARIANT = policy.Rules()?._NewEnum()?.cast()?;
        loop {
            let mut row = [VARIANT::default()];
            let mut fetched = 0;
            rules.Next(&mut row, &mut fetched).ok()?;
            if fetched == 0 {
                break;
            }
            let Ok(rule) = IDispatch::try_from(&row[0]).and_then(|item| item.cast::<INetFwRule>()) else { continue };
            if rule.Direction()? != NET_FW_RULE_DIR_IN || rule.Enabled()?.0 == 0 {
                continue;
            }
            let Some(program) = rule.ApplicationName().ok().filter(|name| !name.is_empty()) else { continue };
            if program.to_string().to_lowercase() != executable {
                continue;
            }
            let protocols = match rule.Protocol()? {
                value if value == NET_FW_IP_PROTOCOL_TCP.0 => TCP,
                value if value == NET_FW_IP_PROTOCOL_UDP.0 => UDP,
                value if value == NET_FW_IP_PROTOCOL_ANY.0 => DISCOVERY,
                _ => continue,
            };
            let applies = rule.Profiles()?;
            let action = rule.Action()?;
            for (profile, permission) in &mut profiles {
                if applies & *profile == 0 {
                    continue;
                }
                if action == NET_FW_ACTION_BLOCK {
                    permission.configured = true;
                    permission.blocked |= protocols;
                } else if action == NET_FW_ACTION_ALLOW {
                    permission.configured = true;
                    permission.allowed |= protocols;
                }
            }
        }
        // Windows shows its first-use notification in response to a listener. An
        // unconfigured executable must be allowed to reach that point.
        Ok(profiles.iter().any(|(_, permission)| permission.can_start_discovery()))
    }
}

pub fn needs_manual_permission() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|executable| discovery_can_start(&executable).ok())
        == Some(false)
}

pub fn open_allowed_apps() -> Result<(), &'static str> {
    let launched = unsafe {
        ShellExecuteW(
            None, w!("open"), w!("control.exe"),
            w!("/name Microsoft.WindowsFirewall /page pageConfigureApps"),
            None, windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    if launched.0 as isize > 32 { Ok(()) } else { Err("network-permission") }
}

#[cfg(test)]
mod tests {
    use super::{Permission, DISCOVERY, TCP, UDP};

    #[test]
    fn first_use_needs_a_listener_before_windows_can_prompt() {
        assert!(!Permission::default().can_start_discovery());
        assert!(Permission { can_prompt: true, ..Permission::default() }.can_start_discovery());
    }

    #[test]
    fn recorded_rules_require_both_protocols_and_a_block_wins() {
        let recorded = Permission { configured: true, can_prompt: true, ..Permission::default() };
        assert!(!Permission { allowed: UDP, ..recorded }.can_start_discovery());
        assert!(!Permission { allowed: DISCOVERY, blocked: TCP, ..recorded }.can_start_discovery());
        assert!(Permission { allowed: DISCOVERY, ..recorded }.can_start_discovery());
    }
}
