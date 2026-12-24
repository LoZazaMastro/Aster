//! Detect conflicts with the physical Guide button without changing Steam's
//! controller mappings, overlay, or account preferences.
use crate::audio_devices::GameProcess;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use winreg::{enums::HKEY_CURRENT_USER, RegKey};

struct Notices {
    sent: Vec<u32>,
    last_check: Option<(u32, Instant)>,
}

impl Notices {
    fn should_check(&mut self, player: u32, stole_focus: bool, now: Instant) -> bool {
        if self.sent.contains(&player) { return false; }
        if !stole_focus {
            if self.last_check.is_some_and(|(id, at)| id == player && now.duration_since(at) < Duration::from_secs(30)) {
                return false;
            }
            self.last_check = Some((player, now));
        }
        true
    }

    fn claim(&mut self, expected: u32, current: u32) -> bool {
        if expected != current || self.sent.contains(&expected) { return false; }
        self.sent.push(expected);
        true
    }
}

static NOTICES: Mutex<Notices> = Mutex::new(Notices { sent: Vec::new(), last_check: None });

fn guide_setting(text: &str) -> Option<bool> {
    let store = crate::vdf::parse(text.trim_start_matches('\u{feff}'));
    match store.get("UserLocalConfigStore")?.str("Controller_CheckGuideButton")? {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

fn current_setting(account: u32) -> Option<bool> {
    use std::io::Read;
    let active = RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Valve\Steam\ActiveProcess").ok()?;
    if account == 0 || active.get_value::<u32, _>("ActiveUser").ok()? != account { return None; }
    let file = crate::library::steam::steam_root()?.join("userdata").join(account.to_string()).join("config/localconfig.vdf");
    let mut text = String::new();
    const LIMIT: u64 = 8 * 1024 * 1024;
    std::fs::File::open(file).ok()?.take(LIMIT + 1).read_to_string(&mut text).ok()?;
    if text.len() as u64 > LIMIT || !text.trim_end().ends_with('}') { return None; }
    let setting = guide_setting(&text)?;
    (active.get_value::<u32, _>("ActiveUser").ok()? == account).then_some(setting)
}

fn overlay_running(appid: u32) -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let current = RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Valve\Steam").ok()
        .and_then(|steam| steam.get_value::<u32, _>("RunningAppID").ok());
    if current != Some(appid) { return false; }
    let mut sys = System::new();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    sys.processes().values().any(|process| process.name().eq_ignore_ascii_case("gameoverlayui.exe"))
}

fn guidance(stole_focus: bool, enabled: Option<bool>, overlay: bool) -> Option<bool> {
    // The presence of the overlay process alone does not mean the panel is open.
    // Only recommend changing the Steam setting when it is explicitly enabled.
    if enabled == Some(true) && (overlay || stole_focus) { Some(true) }
    else if stole_focus { Some(false) }
    else { None }
}

pub(super) fn check(app: &AppHandle, game: Option<GameProcess>, stole_focus: bool) {
    if !stole_focus && game.is_none() { return; }
    let player = crate::steam_local_stats::active_user().unwrap_or(0);
    if !NOTICES.lock().unwrap().should_check(player, stole_focus, Instant::now()) { return; }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let appid = game.and_then(|process| {
            let id = crate::launcher::window_game_id(process.pid)?;
            if !crate::launcher::current_game_audio_process(&id, process) { return None; }
            id.strip_prefix("steam:")?.parse::<u32>().ok().filter(|id| *id != 0)
        });
        if !stole_focus && appid.is_none() { return; }
        let enabled = current_setting(player);
        let overlay = !stole_focus && enabled == Some(true) && appid.is_some_and(overlay_running);
        let Some(setting) = guidance(stole_focus, enabled, overlay) else { return };
        if super::HOME_SHORTCUT.load(Ordering::Acquire) != 0 { return; }
        let current = crate::steam_local_stats::active_user().unwrap_or(0);
        if !NOTICES.lock().unwrap().claim(player, current) { return; }
        crate::log::info(&format!("Home Steam guidance: foreground_changed={stole_focus} guide_enabled={enabled:?} overlay_running={overlay}"));
        if app.emit_to("main", "aster:steam-guide-conflict", setting).is_err() {
            NOTICES.lock().unwrap().sent.retain(|id| *id != player);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_notices_keep_both_players_and_discard_a_late_result() {
        let mut notices = Notices { sent: Vec::new(), last_check: None };
        let now = Instant::now();
        assert!(notices.should_check(7, false, now));
        assert!(!notices.should_check(7, false, now));
        assert!(notices.should_check(8, false, now));
        assert!(!notices.claim(7, 8));
        assert!(notices.claim(8, 8));
        assert!(!notices.claim(8, 8));
        assert!(notices.claim(7, 7));
        assert!(notices.claim(0, 0));
        for id in [8, 7, 0] {
            assert!(!notices.should_check(id, true, now));
            assert!(!notices.claim(id, id));
        }
    }

    #[test]
    fn only_a_root_steam_preference_is_actionable() {
        let nested = r#""UserLocalConfigStore" { "apps" { "Controller_CheckGuideButton" "1" } }"#;
        assert_eq!(guide_setting(nested), None);
        for (value, expected) in [("1", Some(true)), ("0", Some(false)), ("?", None)] {
            let text = format!(r#""UserLocalConfigStore" {{ "Controller_CheckGuideButton" "{value}" }}"#);
            assert_eq!(guide_setting(&text), expected);
        }
    }

    #[test]
    fn an_idle_overlay_or_an_unknown_setting_never_triggers_a_notice() {
        assert_eq!(guidance(false, None, true), None);
        assert_eq!(guidance(false, Some(false), true), None);
        assert_eq!(guidance(false, Some(true), false), None);
        assert_eq!(guidance(false, Some(true), true), Some(true));
        assert_eq!(guidance(true, Some(false), false), Some(false));
        assert_eq!(guidance(true, Some(true), false), Some(true));
    }
}
