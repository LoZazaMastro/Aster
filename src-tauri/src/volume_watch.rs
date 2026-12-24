//! The volume in Gaming Mode (Andrea, 14 Dec).
//!
//! Without Explorer nobody answers the keyboard's volume keys and nobody shows the level. While
//! Aster owns the session this thread takes the three keys, changes the level itself and tells the
//! interface about every change of the default output, whoever made it, so it can show a notice.
//! A change made by Aster's own sliders is never reported.

use std::sync::Mutex;
use std::time::{Duration, Instant};

static OWN: Mutex<Option<Instant>> = Mutex::new(None);
/// How long after one of Aster's own writes a new level still counts as Aster's.
const OWN_WINDOW: Duration = Duration::from_millis(700);

/// Aster's own sliders are writing the output level: what follows is not to be shown.
pub fn own_change() {
    *OWN.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(Instant::now());
}

/// Set when Windows reports a new default output, so the next key press goes to the new one
/// instead of the device that was just unplugged.
static OUTPUT_CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The default output changed (a headset unplugged, a TV turned on): look it up again at once.
pub fn output_changed() {
    OUTPUT_CHANGED.store(true, std::sync::atomic::Ordering::Release);
}

fn own_recent(now: Instant, own: Option<Instant>) -> bool {
    own.is_some_and(|at| now.saturating_duration_since(at) < OWN_WINDOW)
}

/// The level after one press of a volume key: two points, as Windows does.
fn stepped(level: u8, up: bool) -> u8 {
    if up { level.saturating_add(2).min(100) } else { level.saturating_sub(2) }
}

/// Home + LT / RT on the pad (Andrea, 15 Dec): `points` up or down, one for each press or repeat.
/// It works in both modes; the notice is shown only while Explorer is away.
#[cfg(windows)]
pub fn nudge(points: i32) { live::nudge(points); }

#[cfg(not(windows))]
pub fn nudge(_: i32) {}

#[cfg(not(windows))]
pub fn start(_: tauri::AppHandle) {}

#[cfg(windows)]
pub fn start(app: tauri::AppHandle) {
    let _ = std::thread::Builder::new().name("aster-volume".into()).spawn(move || live::watch(app));
}

#[cfg(windows)]
mod live {
    use std::ptr::{null, null_mut};
    use std::time::{Duration, Instant};

    use serde::Serialize;
    use tauri::{AppHandle, Emitter};
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, SendInput, UnregisterHotKey, INPUT, INPUT_KEYBOARD, KEYEVENTF_KEYUP};
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MsgWaitForMultipleObjects, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT, WM_APP, WM_HOTKEY};

    /// The pad's points travel to the thread that owns the audio endpoint as a message.
    const NUDGE: u32 = WM_APP + 0x51;
    static THREAD: AtomicU32 = AtomicU32::new(0);

    pub fn nudge(points: i32) {
        let thread = THREAD.load(Ordering::Relaxed);
        if thread != 0 && points != 0 { unsafe { PostThreadMessageW(thread, NUDGE, points as isize as usize, 0) }; }
    }

    fn moved(volume: &IAudioEndpointVolume, points: i32) {
        let Some(now) = read(volume) else { return };
        let level = (i32::from(now.level) + points).clamp(0, 100) as u8;
        unsafe {
            let _ = volume.SetMasterVolumeLevelScalar(f32::from(level) / 100.0, null());
            if now.muted && points > 0 { let _ = volume.SetMute(false, null()); }
        }
    }

    /// Andrea, 22 Dec: with Explorer open the pad's volume shows nothing, the keyboard's shows Windows' own
    /// level. So the pad presses the keyboard's volume keys there: Windows changes the level and shows it,
    /// exactly as for the keyboard. False when Windows did not take the keys (a window run as administrator
    /// is in front): the level is then changed directly, as before.
    fn windows_keys(points: i32) -> bool {
        let code: u16 = if points > 0 { 0xAF } else { 0xAE };
        // One press of the key is two points, as Windows steps.
        let presses = ((points.unsigned_abs() + 1) / 2).clamp(1, 10) as usize;
        let key = |up: bool| {
            let mut input: INPUT = unsafe { std::mem::zeroed() };
            input.r#type = INPUT_KEYBOARD;
            input.Anonymous.ki.wVk = code;
            input.Anonymous.ki.dwFlags = if up { KEYEVENTF_KEYUP } else { 0 };
            input
        };
        let inputs: Vec<INPUT> = (0..presses).flat_map(|_| [key(false), key(true)]).collect();
        let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
        sent as usize == inputs.len()
    }

    use super::{own_recent, stepped, OWN};

    const MUTE: i32 = 0x5A01;
    const DOWN: i32 = 0x5A02;
    const UP: i32 = 0x5A03;
    /// VK_VOLUME_MUTE, VK_VOLUME_DOWN, VK_VOLUME_UP.
    const KEYS: [(i32, u32); 3] = [(MUTE, 0xAD), (DOWN, 0xAE), (UP, 0xAF)];

    #[derive(Clone, Copy, PartialEq, Serialize)]
    struct Level { level: u8, muted: bool }

    struct Output { id: String, volume: IAudioEndpointVolume }

    fn output(devices: &IMMDeviceEnumerator) -> Option<Output> {
        unsafe {
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let raw = device.GetId().ok()?;
            let id = raw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(raw.0 as _));
            Some(Output { id, volume: device.Activate(CLSCTX_ALL, None).ok()? })
        }
    }

    fn read(volume: &IAudioEndpointVolume) -> Option<Level> {
        unsafe {
            let level = (volume.GetMasterVolumeLevelScalar().ok()? * 100.0).round() as u8;
            Some(Level { level, muted: volume.GetMute().ok()?.as_bool() })
        }
    }

    fn press(volume: &IAudioEndpointVolume, key: i32) {
        let Some(now) = read(volume) else { return };
        unsafe {
            if key == MUTE {
                let _ = volume.SetMute(!now.muted, null());
                return;
            }
            let _ = volume.SetMasterVolumeLevelScalar(f32::from(stepped(now.level, key == UP)) / 100.0, null());
            if now.muted { let _ = volume.SetMute(false, null()); }
        }
    }

    fn keys(take: bool) {
        for (id, key) in KEYS {
            unsafe {
                if !take { UnregisterHotKey(null_mut(), id); }
                else if RegisterHotKey(null_mut(), id, 0, key) == 0 {
                    crate::log::warn(&format!("volume: key {key:#x} is held by another program; its changes are still shown"));
                }
            }
        }
    }

    pub fn watch(app: AppHandle) {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let Ok(devices) = (unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) }) else {
            crate::log::warn("volume: the audio devices are unavailable; no volume notice in Gaming Mode");
            return;
        };
        // The queue exists before anybody posts to it.
        let mut message: MSG = unsafe { std::mem::zeroed() };
        unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE) };
        THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
        let mut alone = false;
        let mut current: Option<Output> = None;
        let mut resolved = Instant::now();
        let mut last: Option<Level> = None;
        let mut pad_by_keys: Option<bool> = None;
        loop {
            // Andrea, 15 Dec: with Explorer's desktop open Windows answers the keys and shows the level itself,
            // whichever mode Aster is in. Aster's keys and notice exist only while Explorer is away.
            let away = crate::shell_mode::is_shell() && !crate::shell_mode::desktop_open();
            if away != alone {
                alone = away;
                (current, last) = (None, None);
                keys(alone);
                crate::log::info(if alone { "volume: Explorer is away, Aster answers the keys and shows the level" }
                    else { "volume: Explorer is open, the keys and the notice are its own" });
            }
            // With Explorer open the thread only waits for the pad's points; otherwise it also reads the level.
            unsafe { MsgWaitForMultipleObjects(0, null(), 0, if alone { 250 } else { 1000 }, QS_ALLINPUT) };
            let mut pressed = Vec::new();
            let mut points = 0i32;
            while unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) } != 0 {
                if message.message == WM_HOTKEY { pressed.push(message.wParam as i32); }
                if message.message == NUDGE { points = points.saturating_add(message.wParam as isize as i32); }
            }
            if !alone && points == 0 { continue; }
            if !alone {
                let by_keys = windows_keys(points);
                if pad_by_keys != Some(by_keys) {
                    pad_by_keys = Some(by_keys);
                    crate::log::info(if by_keys { "volume: the pad presses Windows' volume keys, Windows shows the level" }
                        else { "volume: Windows did not take the pad's volume keys, the level is changed directly" });
                }
                if by_keys { continue; }
            }
            // The default output can change at any moment: followed every two seconds, and at once after an error.
            let moved_output = super::OUTPUT_CHANGED.swap(false, Ordering::AcqRel);
            if current.is_none() || moved_output || resolved.elapsed() >= Duration::from_secs(2) {
                resolved = Instant::now();
                let found = output(&devices);
                if found.as_ref().map(|output| &output.id) != current.as_ref().map(|output| &output.id) { last = None; }
                current = found;
            }
            let Some(out) = current.as_ref() else { continue };
            for key in &pressed { press(&out.volume, *key); }
            if points != 0 { moved(&out.volume, points); }
            let Some(now) = read(&out.volume) else { current = None; continue };
            let own = *OWN.lock().unwrap_or_else(|poison| poison.into_inner());
            let changed = last.is_some_and(|before| before != now) && !own_recent(Instant::now(), own);
            last = Some(now);
            // A key at the end of the scale changes nothing and still shows where the level is.
            if alone && !crate::shell_mode::desktop_open() && (changed || !pressed.is_empty() || points != 0) { let _ = app.emit_to("main", "aster-volume", now); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_moves_two_points_and_stays_in_the_scale() {
        assert_eq!(stepped(50, true), 52);
        assert_eq!(stepped(99, true), 100);
        assert_eq!(stepped(100, true), 100);
        assert_eq!(stepped(1, false), 0);
        assert_eq!(stepped(0, false), 0);
    }

    #[test]
    fn only_a_fresh_write_of_aster_hides_the_change() {
        let now = Instant::now();
        assert!(!own_recent(now, None));
        assert!(own_recent(now, Some(now)));
        assert!(!own_recent(now + Duration::from_millis(701), Some(now)));
    }
}
