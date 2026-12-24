use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Output,
    Input,
}

#[derive(Serialize)]
pub struct Endpoint {
    id: String,
    name: String,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoints {
    outputs: Vec<Endpoint>,
    inputs: Vec<Endpoint>,
    current_output: Option<String>,
    current_input: Option<String>,
    microphone: Option<u8>,
    output_channels: Option<u16>,
    output_channel_mask: Option<u32>,
    spatial: Option<crate::spatial_audio::SpatialAudio>,
}

impl Endpoints {
    /// Channels and speaker mask of the output in use.
    pub(crate) fn output_layout(&self) -> (Option<u16>, Option<u32>) { (self.output_channels, self.output_channel_mask) }
}

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct GameProcess {
    pub pid: u32,
    pub created: u64,
}

#[derive(Serialize)]
pub struct GameLevel {
    level: u8,
    token: String,
}

pub const SESSION_MOVED: &str = "The game audio session has changed";

const CHANGE_FAILED: &str = "Could not change the audio device";
const ROLLBACK_FAILED: &str = "Check your default audio devices in Windows Settings";
const NO_DEVICE: &str = "The audio device is no longer available";
const LEVEL_FAILED: &str = "Could not adjust the audio level";
const CHANNELS_UNAVAILABLE: &str = "This output does not expose individual speaker levels";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeakerLevels {
    endpoint_id: String,
    name: String,
    mask: Option<u32>,
    levels: Vec<u8>,
    software: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeakerAdjustment {
    endpoint_id: String,
    channels: usize,
    mask: Option<u32>,
    channel: u32,
    level: u8,
}

#[tauri::command]
pub async fn speaker_levels(adjustment: Option<SpeakerAdjustment>) -> Result<SpeakerLevels, String> {
    #[cfg(windows)]
    { tauri::async_runtime::spawn_blocking(move || windows_audio::speaker_levels(adjustment)).await.map_err(|error| error.to_string())? }
    #[cfg(not(windows))]
    { let _ = adjustment; Err(CHANNELS_UNAVAILABLE.into()) }
}

#[tauri::command]
pub async fn sync_provider_speaker_levels(app: tauri::AppHandle, endpoint_id: String, mask: Option<u32>, levels: Vec<u8>) -> Result<u32, String> {
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn_blocking(move || {
            let youtube = crate::provider_visuals::Provider::YoutubeMusic.target(&app);
            windows_audio::apply_provider_levels(&endpoint_id, mask, &levels, youtube)
        }).await.map_err(|error| error.to_string())?
    }
    #[cfg(not(windows))]
    { let _ = (app, endpoint_id, mask, levels); Err(CHANNELS_UNAVAILABLE.into()) }
}

#[tauri::command]
pub async fn recover_aster_webview_audio(app: tauri::AppHandle) -> Result<bool, String> {
    #[cfg(windows)]
    {
        use tauri::Manager;
        let Some(main) = app.get_webview("main") else { return Ok(false) };
        let (send, receive) = tokio::sync::oneshot::channel();
        main.with_webview(move |webview| unsafe {
            let pid = webview.controller().CoreWebView2().ok().and_then(|core| {
                let mut pid = 0;
                core.BrowserProcessId(&mut pid).ok().filter(|_| pid != 0).map(|_| pid)
            });
            let _ = send.send(pid);
        }).map_err(|error| error.to_string())?;
        let Ok(Ok(Some(pid))) = tokio::time::timeout(std::time::Duration::from_secs(2), receive).await else { return Ok(false) };
        tauri::async_runtime::spawn_blocking(move || windows_audio::recover_webview_audio(pid)).await.map_err(|error| error.to_string())?
    }
    #[cfg(not(windows))]
    { let _ = app; Ok(false) }
}

fn apply_roles(
    id: &str,
    read: impl Fn(usize) -> Result<String, String>,
    write: impl Fn(usize, &str) -> Result<(), String>,
) -> Result<(), String> {
    let previous = [read(0)?, read(1)?, read(2)?];
    let matches = |role, value: &str| read(role).is_ok_and(|actual| actual.eq_ignore_ascii_case(value));
    if !(0..3).all(|role| matches(role, &previous[role])) {
        return Err(CHANGE_FAILED.into());
    }
    let mut attempted = false;
    let mut apply = || -> Result<(), String> {
        for role in 0..3 {
            if matches(role, id) { continue; }
            if !matches(role, &previous[role]) { return Err(CHANGE_FAILED.into()); }
            attempted = true;
            write(role, id)?;
            if !matches(role, id) { return Err(CHANGE_FAILED.into()); }
        }
        (0..3).all(|role| matches(role, id)).then_some(()).ok_or_else(|| CHANGE_FAILED.into())
    };
    let result = apply();
    if result.is_ok() || !attempted { return result; }

    // Windows may switch several roles in one call, even when another role fails.
    // Restore only roles still pointing at this transaction's target.
    for role in (0..3).rev() {
        if (0..3).any(|index| !matches(index, id) && !matches(index, &previous[index])) {
            return Err(ROLLBACK_FAILED.into());
        }
        if !previous[role].eq_ignore_ascii_case(id) && matches(role, id) {
            let _ = write(role, &previous[role]);
        }
    }
    if !(0..3).all(|role| matches(role, &previous[role])) { return Err(ROLLBACK_FAILED.into()); }
    result
}

fn apply_level<E>(
    level: u8, previous_level: f32, previous_mute: bool,
    volume: impl Fn(f32) -> Result<(), E>, mute: impl Fn(bool) -> Result<(), E>,
) -> Result<(), E> {
    let preparation = if level == 0 && !previous_mute { mute(true) } else { Ok(()) };
    let result = preparation.and_then(|()| volume(f32::from(level.min(100)) / 100.0))
        .and_then(|()| if level > 0 && previous_mute { mute(false) } else { Ok(()) });
    if result.is_err() {
        let _ = volume(previous_level);
        let _ = mute(previous_mute);
    }
    result
}

/// The output or microphone the player picked in Aster, followed while devices come and go.
/// A USB headset that is unplugged leaves Windows on its own fallback; when the same headset
/// comes back and the fallback is still the default, Aster puts the headset back. A default
/// changed by somebody else while the chosen device was present is their choice, and Aster
/// lets it be.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, Default, PartialEq)]
enum Choice {
    #[default]
    Free,
    Held(String),
    Lost { id: String, fallback: Option<String> },
}

#[cfg_attr(not(windows), allow(dead_code))]
fn same_device(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, None) => true,
        _ => false,
    }
}

/// One look at Windows: the current default and whether the chosen device is connected.
/// Returns the device to put back as default, if there is one.
#[cfg_attr(not(windows), allow(dead_code))]
fn follow_choice(choice: &mut Choice, current: Option<&str>, present: bool) -> Option<String> {
    match std::mem::take(choice) {
        Choice::Free => None,
        Choice::Held(id) => {
            if !present {
                *choice = Choice::Lost { id, fallback: current.map(str::to_owned) };
            } else if same_device(current, Some(&id)) {
                *choice = Choice::Held(id);
            }
            None
        }
        Choice::Lost { id, fallback } => {
            if !present {
                // Windows may move on to a second fallback, or the player may pick one in
                // Windows while the headset is away: the headset still wins when it returns.
                *choice = Choice::Lost { id, fallback: current.map(str::to_owned) };
                None
            } else if same_device(current, Some(&id)) {
                // Windows put it back by itself.
                *choice = Choice::Held(id);
                None
            } else if same_device(current, fallback.as_deref()) {
                *choice = Choice::Lost { id: id.clone(), fallback };
                Some(id)
            } else {
                None
            }
        }
    }
}

/// Which of a game's audio sessions its volume slider drives, given the output each one plays on.
/// One session: that one. Several (a voice chat on the headset next to the game on the TV, or
/// the old stream of a game that just followed a new default output): the one on the default
/// output, when it is the only one there. Otherwise none, as before: the slider never guesses.
#[cfg_attr(not(windows), allow(dead_code))]
fn pick_game_session(endpoints: &[&str], default: Option<&str>) -> Option<usize> {
    if endpoints.len() == 1 { return Some(0); }
    let mut on_default = endpoints.iter().enumerate().filter(|(_, endpoint)| same_device(Some(**endpoint), default));
    let (first, _) = on_default.next()?;
    on_default.next().is_none().then_some(first)
}

/// E94 «Controllo dell'audio di Aster». On: no output lets a game or an emulator take it for itself, so Aster's
/// sounds, music and Spotify are heard over any game. The values Windows had are kept in Data and put back when
/// the option is turned off. Applied again at every start, so outputs connected later are covered too.
fn audio_control_file() -> std::path::PathBuf {
    crate::paths::get().data().join("audio-control.json")
}

type ExclusiveOutputs = std::collections::BTreeMap<String, [Option<u32>; 2]>;

#[derive(Default, serde::Deserialize, serde::Serialize)]
struct AudioControl {
    opted_out: bool,
    originals: ExclusiveOutputs,
}

fn read_audio_control(file: &std::path::Path) -> Result<AudioControl, String> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Current(AudioControl),
        Previous(ExclusiveOutputs),
    }
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(AudioControl::default()),
        Err(error) => return Err(error.to_string()),
    };
    match serde_json::from_slice(&bytes).map_err(|error| error.to_string())? {
        Saved::Current(settings) => Ok(settings),
        Saved::Previous(originals) => Ok(AudioControl { originals, ..AudioControl::default() }),
    }
}

#[cfg(windows)]
fn audio_control_apply(preference: Option<bool>) -> Result<bool, String> {
    static UPDATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _update = UPDATE.lock().unwrap_or_else(|error| error.into_inner());
    let file = audio_control_file();
    let mut saved = read_audio_control(&file)?;
    let on = preference.unwrap_or(!saved.opted_out);
    if !on && preference.is_none() && saved.originals.is_empty() { return Ok(false); }

    let save = |saved: &AudioControl| -> Result<(), String> {
        let bytes = serde_json::to_vec(saved).map_err(|error| error.to_string())?;
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        }
        let temp = file.with_extension(format!("{}.new", std::process::id()));
        std::fs::write(&temp, bytes).map_err(|error| error.to_string())?;
        crate::emulator_bios::publish_file(&temp, &file, true).map_err(|error| error.to_string())
    };
    let state = windows_audio::exclusive_state();
    let mut failed = false;
    saved.opted_out = !on;
    if on {
        for (id, values) in &state {
            saved.originals.entry(id.clone()).or_insert(*values);
        }
        save(&saved)?;
        for (id, values) in &state {
            if values.iter().all(|value| *value == Some(0)) { continue; }
            if windows_audio::exclusive_set(id, [Some(0), Some(0)]).is_err() { failed = true; }
        }
    } else {
        // Keep disconnected outputs in the journal until Windows can restore them.
        save(&saved)?;
        for (id, values) in &state {
            let Some(original) = saved.originals.get(id) else { continue };
            let back = [original[0].or(Some(1)), original[1].or(Some(1))];
            if *values == back || windows_audio::exclusive_set(id, back).is_ok() {
                saved.originals.remove(id);
            } else {
                failed = true;
            }
        }
        save(&saved)?;
    }
    crate::log::info(&format!("audio control: {} on {} output(s){}", if on { "on" } else { "off" }, state.len(),
        if failed { ", Windows refused some" } else { "" }));
    if failed { Err("Windows did not accept the change on every audio output".into()) } else { Ok(on) }
}

#[tauri::command]
pub fn audio_control_enabled() -> bool {
    read_audio_control(&audio_control_file()).map_or(true, |settings| !settings.opted_out)
}

#[tauri::command]
pub async fn set_audio_control(on: bool) -> Result<bool, String> {
    #[cfg(windows)]
    { tauri::async_runtime::spawn_blocking(move || audio_control_apply(Some(on))).await.map_err(|error| error.to_string())? }
    #[cfg(not(windows))]
    { let _ = on; Err(NO_DEVICE.into()) }
}

/// At start: with the control on, outputs plugged in since last time get it too.
pub fn audio_control_refresh() {
    #[cfg(windows)]
    if let Err(error) = audio_control_apply(None) {
        crate::log::warn(&format!("audio control: {}", crate::log::emulation_line(&error)));
    }
}

#[cfg(windows)]
pub use windows_audio::{endpoints, select, set_level};
#[cfg(windows)]
pub(crate) use windows_audio::{with_spatial_output, active_audio_owners, foreign_webview_audio, watch_devices};
#[cfg(not(windows))]
pub fn watch_devices(_: tauri::AppHandle) {}
#[cfg(windows)]
pub use windows_audio::game_level;

#[cfg(not(windows))]
pub fn endpoints() -> Result<Endpoints, String> { Ok(Endpoints::default()) }
#[cfg(not(windows))]
pub fn select(_: Kind, _: &str) -> Result<Endpoints, String> { Err(NO_DEVICE.into()) }
#[cfg(not(windows))]
pub fn set_level(_: Kind, _: u8, _: Option<&str>) -> Result<(), String> { Err(NO_DEVICE.into()) }

#[cfg(windows)]
mod windows_audio {
    use super::*;
    use std::ffi::c_void;
    use std::ptr::null;
    use std::sync::Mutex;
    use sha2::{Digest, Sha256};
    use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, PWSTR};
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{eCapture, eCommunications, eConsole, eMultimedia, eRender,
        AudioSessionStateActive, EDataFlow, ERole, IAudioClient, IAudioSessionControl2, IAudioSessionManager2,
        IMMDevice, IMMDeviceEnumerator, IMMEndpoint, IMMNotificationClient, ISimpleAudioVolume, MMDeviceEnumerator,
        DEVICE_STATE_ACTIVE, WAVEFORMATEXTENSIBLE};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
        CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
    use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};

    static CHANGE: Mutex<()> = Mutex::new(());
    const ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];
    const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14,
    };
    const POLICY_CLASS: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

    // PlayHub uses this Windows PolicyConfig ABI for default devices. MMDevice's public
    // methods enumerate and read defaults. If the policy interface is unavailable,
    // enumeration and volume adjustments still work.
    #[repr(C)]
    struct PolicyVtable {
        base: IUnknown_Vtbl,
        unused: [usize; 8],
        get_property_value: unsafe extern "system" fn(*mut c_void, PCWSTR, windows::core::BOOL, *const PROPERTYKEY,
            *mut windows::Win32::System::Com::StructuredStorage::PROPVARIANT) -> HRESULT,
        set_property_value: unsafe extern "system" fn(*mut c_void, PCWSTR, windows::core::BOOL, *const PROPERTYKEY,
            *const windows::Win32::System::Com::StructuredStorage::PROPVARIANT) -> HRESULT,
        set_default_endpoint: unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT,
    }

    /// E94 «Controllo dell'audio di Aster»: each output's «Allow applications to take exclusive control» (pid 3)
    /// and «Give exclusive mode applications priority» (pid 4), the two boxes of the Sound panel's Advanced tab.
    /// Off, a game or emulator that asks for the output for itself is refused and plays shared: Aster stays heard.
    const EXCLUSIVE_KEYS: [PROPERTYKEY; 2] = [
        PROPERTYKEY { fmtid: GUID::from_u128(0xb3f8fa53_0004_438e_9003_51a46e139bfc), pid: 3 },
        PROPERTYKEY { fmtid: GUID::from_u128(0xb3f8fa53_0004_438e_9003_51a46e139bfc), pid: 4 },
    ];

    fn exclusive_read(policy: &PolicyConfig, id: &str, key: &PROPERTYKEY) -> Option<u32> {
        use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
        use windows::Win32::System::Variant::VT_UI4;
        let wide: Vec<_> = id.encode_utf16().chain([0]).collect();
        let mut value = PROPVARIANT::default();
        unsafe {
            (policy.vtable().get_property_value)(policy.as_raw(), PCWSTR(wide.as_ptr()), false.into(), key, &mut value).ok().ok()?;
            let read = (value.vt() == VT_UI4).then(|| value.Anonymous.Anonymous.Anonymous.ulVal);
            let _ = PropVariantClear(&mut value);
            read
        }
    }

    fn exclusive_write(policy: &PolicyConfig, id: &str, key: &PROPERTYKEY, on: u32) -> Result<(), HRESULT> {
        use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
        let wide: Vec<_> = id.encode_utf16().chain([0]).collect();
        let value = PROPVARIANT::from(on);
        unsafe { (policy.vtable().set_property_value)(policy.as_raw(), PCWSTR(wide.as_ptr()), false.into(), key, &value).ok() }
            .map_err(|error| error.code())
    }

    /// Every active output and its two exclusive-mode values (None when Windows does not say).
    pub fn exclusive_state() -> Vec<(String, [Option<u32>; 2])> {
        let _com = Com::join();
        let Ok(list) = enumerator() else { return Vec::new() };
        let Ok(policy) = (unsafe { CoCreateInstance::<_, PolicyConfig>(&POLICY_CLASS, None, CLSCTX_ALL) }) else { return Vec::new() };
        devices(&list, eRender).into_iter().map(|endpoint| {
            let values = [exclusive_read(&policy, &endpoint.id, &EXCLUSIVE_KEYS[0]), exclusive_read(&policy, &endpoint.id, &EXCLUSIVE_KEYS[1])];
            (endpoint.id, values)
        }).collect()
    }

    /// Writes the two values on one output; `values[i] = None` leaves that one as it is.
    pub fn exclusive_set(id: &str, values: [Option<u32>; 2]) -> Result<(), String> {
        let _com = Com::join();
        let _change = CHANGE.lock().unwrap_or_else(|poison| poison.into_inner());
        let policy: PolicyConfig = unsafe { CoCreateInstance(&POLICY_CLASS, None, CLSCTX_ALL) }.map_err(|_| CHANGE_FAILED)?;
        for (key, value) in EXCLUSIVE_KEYS.iter().zip(values) {
            let Some(value) = value else { continue };
            exclusive_write(&policy, id, key, value).map_err(|code| {
                crate::log::warn(&format!("audio control: Windows refused the exclusive-mode setting ({:#010x})", code.0 as u32));
                CHANGE_FAILED.to_owned()
            })?;
            if exclusive_read(&policy, id, key) != Some(value) { return Err(CHANGE_FAILED.into()); }
        }
        Ok(())
    }

    #[repr(transparent)]
    #[derive(Clone)]
    struct PolicyConfig(IUnknown);

    unsafe impl Interface for PolicyConfig {
        type Vtable = PolicyVtable;
        const IID: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    }

    struct Com(bool);
    impl Com {
        fn join() -> Self { Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok()) }
    }
    impl Drop for Com {
        fn drop(&mut self) { if self.0 { unsafe { CoUninitialize() }; } }
    }

    fn flow(kind: Kind) -> EDataFlow {
        match kind { Kind::Output => eRender, Kind::Input => eCapture }
    }

    fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
    }

    fn take_string(value: PWSTR) -> Option<String> {
        if value.is_null() { return None; }
        unsafe {
            let string = value.to_string().ok();
            CoTaskMemFree(Some(value.0.cast()));
            string.filter(|text| !text.trim().is_empty())
        }
    }

    fn device_id(device: &IMMDevice) -> Option<String> {
        take_string(unsafe { device.GetId().ok()? })
    }

    fn name(device: &IMMDevice) -> Option<String> {
        unsafe {
            let store = device.OpenPropertyStore(STGM_READ).ok()?;
            let mut property = store.GetValue(&FRIENDLY_NAME).ok()?;
            let value = PropVariantToStringAlloc(&property).ok().and_then(take_string);
            let _ = PropVariantClear(&mut property);
            value
        }
    }

    fn devices(list: &IMMDeviceEnumerator, flow: EDataFlow) -> Vec<Endpoint> {
        unsafe {
            let Ok(collection) = list.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else { return Vec::new() };
            let mut entries: Vec<_> = (0..collection.GetCount().unwrap_or(0)).filter_map(|index| {
                let device = collection.Item(index).ok()?;
                Some(Endpoint { id: device_id(&device)?, name: name(&device)? })
            }).collect();
            entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
            entries
        }
    }

    fn effective_level(device: &IMMDevice) -> Option<u8> {
        unsafe {
            let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
            if endpoint.GetMute().ok()?.as_bool() { return Some(0); }
            Some((endpoint.GetMasterVolumeLevelScalar().ok()? * 100.0).round() as u8)
        }
    }

    fn output_format(device: &IMMDevice) -> Option<(u16, Option<u32>)> {
        unsafe {
            let audio: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
            let format = audio.GetMixFormat().ok()?;
            if format.is_null() { return None; }
            let channels = (*format).nChannels;
            const WAVE_FORMAT_EXTENSIBLE: u16 = 0xfffe;
            let mask = ((*format).wFormatTag == WAVE_FORMAT_EXTENSIBLE && (*format).cbSize >= 22)
                .then(|| (*format.cast::<WAVEFORMATEXTENSIBLE>()).dwChannelMask);
            CoTaskMemFree(Some(format.cast()));
            Some((channels, mask))
        }
    }

    fn snapshot(list: &IMMDeviceEnumerator) -> Endpoints {
        let output = unsafe { list.GetDefaultAudioEndpoint(eRender, eConsole) }.ok();
        let input = unsafe { list.GetDefaultAudioEndpoint(eCapture, eConsole) }.ok();
        let (channels, mask) = output.as_ref().and_then(output_format).unzip();
        let current_output = output.as_ref().and_then(device_id);
        Endpoints {
            outputs: devices(list, eRender), inputs: devices(list, eCapture),
            spatial: current_output.as_deref().and_then(crate::spatial_audio::read),
            current_output, current_input: input.as_ref().and_then(device_id),
            microphone: input.as_ref().and_then(effective_level), output_channels: channels, output_channel_mask: mask.flatten(),
        }
    }

    pub(crate) fn with_spatial_output<T>(expected: &str,
        apply: impl FnOnce(crate::spatial_audio::SpatialAudio) -> Result<T, String>) -> Result<T, String> {
        let _com = Com::join();
        let _change = CHANGE.lock().unwrap_or_else(|poison| poison.into_inner());
        let current = enumerator().and_then(|list| unsafe { list.GetDefaultAudioEndpoint(eRender, eConsole) })
            .ok().and_then(|device| device_id(&device));
        if !current.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(expected)) {
            return Err("The audio output or spatial format changed".into());
        }
        let spatial = crate::spatial_audio::read(expected).ok_or("Spatial audio is unavailable on this output")?;
        apply(spatial)
    }

    pub fn endpoints() -> Result<Endpoints, String> {
        let _com = Com::join();
        Ok(snapshot(&enumerator().map_err(|_| NO_DEVICE)?))
    }

    pub fn select(kind: Kind, id: &str) -> Result<Endpoints, String> {
        let _com = Com::join();
        let _change = CHANGE.lock().unwrap_or_else(|poison| poison.into_inner());
        let list = enumerator().map_err(|_| NO_DEVICE)?;
        let direction = flow(kind);
        if id.is_empty() || id.len() > 1024 || id.contains('\0') { return Err(NO_DEVICE.into()); }
        let id_wide: Vec<_> = id.encode_utf16().chain([0]).collect();
        let target = unsafe { list.GetDevice(PCWSTR(id_wide.as_ptr())) }.map_err(|_| NO_DEVICE)?;
        let endpoint = target.cast::<IMMEndpoint>().map_err(|_| NO_DEVICE)?;
        if unsafe { endpoint.GetDataFlow() }.ok() != Some(direction)
            || unsafe { target.GetState() }.ok() != Some(DEVICE_STATE_ACTIVE) { return Err(NO_DEVICE.into()); }
        let read = |role: usize| unsafe { list.GetDefaultAudioEndpoint(direction, ROLES[role]) }.ok()
            .and_then(|device| device_id(&device)).ok_or_else(|| CHANGE_FAILED.to_owned());
        let policy: PolicyConfig = unsafe { CoCreateInstance(&POLICY_CLASS, None, CLSCTX_ALL) }.map_err(|_| CHANGE_FAILED)?;
        let write = |role: usize, value: &str| {
            let wide: Vec<_> = value.encode_utf16().chain([0]).collect();
            unsafe { (policy.vtable().set_default_endpoint)(policy.as_raw(), PCWSTR(wide.as_ptr()), ROLES[role]).ok() }
                .map_err(|_| CHANGE_FAILED.into())
        };
        apply_roles(id, read, write)?;
        remember(kind, id);
        Ok(snapshot(&list))
    }

    /// What the player picked in Aster's device list, output and microphone. The generation
    /// tells the device watcher that a pick happened while it was looking at Windows.
    struct Choices { output: Choice, input: Choice, generation: u64 }
    static CHOICES: Mutex<Choices> = Mutex::new(Choices { output: Choice::Free, input: Choice::Free, generation: 0 });

    fn choices() -> std::sync::MutexGuard<'static, Choices> {
        CHOICES.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    fn remember(kind: Kind, id: &str) {
        let mut choices = choices();
        choices.generation += 1;
        *choices.slot(kind) = Choice::Held(id.to_owned());
    }

    impl Choices {
        fn slot(&mut self, kind: Kind) -> &mut Choice {
            match kind { Kind::Output => &mut self.output, Kind::Input => &mut self.input }
        }
    }

    fn label(kind: Kind) -> &'static str {
        match kind { Kind::Output => "output", Kind::Input => "microphone" }
    }

    fn default_id(list: &IMMDeviceEnumerator, direction: EDataFlow) -> Option<String> {
        unsafe { list.GetDefaultAudioEndpoint(direction, eConsole) }.ok().and_then(|device| device_id(&device))
    }

    fn connected(list: &IMMDeviceEnumerator, id: &str) -> bool {
        let wide: Vec<_> = id.encode_utf16().chain([0]).collect();
        unsafe { list.GetDevice(PCWSTR(wide.as_ptr())) }.ok()
            .and_then(|device| unsafe { device.GetState() }.ok()) == Some(DEVICE_STATE_ACTIVE)
    }

    /// Follows the player's pick through an unplug and a replug, and puts it back when it returns.
    fn follow_pick(list: &IMMDeviceEnumerator, kind: Kind) {
        let (generation, id) = {
            let mut choices = choices();
            let generation = choices.generation;
            match choices.slot(kind) {
                Choice::Free => return,
                Choice::Held(id) | Choice::Lost { id, .. } => (generation, id.clone()),
            }
        };
        let current = default_id(list, flow(kind));
        let present = connected(list, &id);
        let restore = {
            let mut choices = choices();
            if choices.generation != generation { return; }
            let slot = choices.slot(kind);
            let before = std::mem::discriminant(&*slot);
            let restore = follow_choice(slot, current.as_deref(), present);
            if std::mem::discriminant(&*slot) != before {
                let what = label(kind);
                crate::log::info(&match slot {
                    Choice::Lost { .. } => format!("audio: the chosen {what} was disconnected, Windows uses its fallback"),
                    Choice::Held(_) => format!("audio: the chosen {what} is back and is the default again"),
                    Choice::Free => format!("audio: the default {what} was changed outside Aster, Aster keeps it"),
                });
            }
            restore
        };
        let Some(id) = restore else { return };
        match select(kind, &id) {
            Ok(_) => crate::log::info(&format!("audio: the chosen {} is back, Aster made it the default again", label(kind))),
            Err(error) => {
                // Windows may have switched back by itself while Aster was trying.
                let back = same_device(default_id(list, flow(kind)).as_deref(), Some(&id));
                let mut choices = choices();
                if choices.generation == generation {
                    *choices.slot(kind) = if back { Choice::Held(id) } else { Choice::Free };
                }
                if !back {
                    crate::failure::warn(crate::failure::Code::AudioRestoreFailed,
                        &format!("audio: the chosen {} is back but could not be made the default: {error}", label(kind)));
                }
            }
        }
    }

    /// Set by Windows' device notifications, read by the watcher thread.
    static DEVICES_CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static WATCHER: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();

    fn devices_changed() {
        DEVICES_CHANGED.store(true, std::sync::atomic::Ordering::Release);
        if let Some(thread) = WATCHER.get() { thread.unpark(); }
    }

    // IMMNotificationClient, the documented Core Audio callback for devices that are added,
    // removed, enabled or made default. Windows calls it on its own threads, so each method only
    // raises a flag and wakes the watcher; the watcher does the work.
    #[repr(C)]
    struct NotifyVtable {
        query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        state_changed: unsafe extern "system" fn(*mut c_void, PCWSTR, u32) -> HRESULT,
        added: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
        removed: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
        default_changed: unsafe extern "system" fn(*mut c_void, EDataFlow, ERole, PCWSTR) -> HRESULT,
        property_changed: unsafe extern "system" fn(*mut c_void, PCWSTR, PROPERTYKEY) -> HRESULT,
    }

    #[repr(C)]
    struct Notifier { vtable: &'static NotifyVtable }

    unsafe extern "system" fn notify_query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() { return windows::Win32::Foundation::E_POINTER; }
        unsafe {
            let known = !iid.is_null() && (*iid == IUnknown::IID || *iid == IMMNotificationClient::IID);
            *out = if known { this } else { std::ptr::null_mut() };
            if known { HRESULT(0) } else { windows::Win32::Foundation::E_NOINTERFACE }
        }
    }
    // The notifier is a static that lives as long as Aster: counting references is not needed.
    unsafe extern "system" fn notify_count(_: *mut c_void) -> u32 { 1 }
    unsafe extern "system" fn notify_state(_: *mut c_void, _: PCWSTR, _: u32) -> HRESULT { devices_changed(); HRESULT(0) }
    unsafe extern "system" fn notify_device(_: *mut c_void, _: PCWSTR) -> HRESULT { devices_changed(); HRESULT(0) }
    unsafe extern "system" fn notify_default(_: *mut c_void, _: EDataFlow, _: ERole, _: PCWSTR) -> HRESULT { devices_changed(); HRESULT(0) }
    unsafe extern "system" fn notify_property(_: *mut c_void, _: PCWSTR, _: PROPERTYKEY) -> HRESULT { HRESULT(0) }

    static NOTIFY_VTABLE: NotifyVtable = NotifyVtable {
        query_interface: notify_query, add_ref: notify_count, release: notify_count,
        state_changed: notify_state, added: notify_device, removed: notify_device,
        default_changed: notify_default, property_changed: notify_property,
    };
    static NOTIFIER: Notifier = Notifier { vtable: &NOTIFY_VTABLE };

    /// One unplug sends several notifications in a row: wait for them to settle into one look.
    const SETTLE: std::time::Duration = std::time::Duration::from_millis(600);

    /// Watches the audio devices for the whole run: a headset unplugged or plugged in mid-game,
    /// a default changed in Windows. Tells the interface when the default output moved, so the
    /// music mix and the speaker layout follow it, and puts the player's pick back when it returns.
    pub fn watch_devices(app: tauri::AppHandle) {
        use tauri::Emitter;
        let spawned = std::thread::Builder::new().name("aster-audio-devices".into()).spawn(move || {
            let _com = Com::join();
            let _ = WATCHER.set(std::thread::current());
            let Ok(list) = enumerator() else {
                crate::failure::warn(crate::failure::Code::AudioWatchUnavailable, "audio: the audio devices are unavailable, no device watch");
                return;
            };
            let client = unsafe { IMMNotificationClient::from_raw(&NOTIFIER as *const Notifier as *mut c_void) };
            let registered = unsafe { list.RegisterEndpointNotificationCallback(&client) }.is_ok();
            if !registered {
                crate::failure::warn(crate::failure::Code::AudioWatchUnavailable,
                    "audio: Windows does not report device changes, Aster looks every two seconds");
            }
            let pause = std::time::Duration::from_secs(if registered { 5 } else { 2 });
            let mut output = default_id(&list, eRender);
            loop {
                std::thread::park_timeout(pause);
                if DEVICES_CHANGED.swap(false, std::sync::atomic::Ordering::AcqRel) {
                    std::thread::sleep(SETTLE);
                    DEVICES_CHANGED.store(false, std::sync::atomic::Ordering::Release);
                }
                follow_pick(&list, Kind::Output);
                follow_pick(&list, Kind::Input);
                let now = default_id(&list, eRender);
                if !same_device(now.as_deref(), output.as_deref()) {
                    output = now;
                    crate::volume_watch::output_changed();
                    let _ = app.emit_to("main", "aster-audio-endpoint", ());
                }
            }
        });
        if let Err(error) = spawned {
            crate::failure::warn(crate::failure::Code::AudioWatchUnavailable, &format!("audio: device watch not started: {error}"));
        }
    }

    pub fn set_level(kind: Kind, level: u8, expected_id: Option<&str>) -> Result<(), String> {
        let _com = Com::join();
        let _change = CHANGE.lock().unwrap_or_else(|poison| poison.into_inner());
        // Aster's own slider: Gaming Mode's volume notice stays out of it, before and after the write.
        struct Own(bool);
        impl Drop for Own { fn drop(&mut self) { if self.0 { crate::volume_watch::own_change(); } } }
        let _own = Own(matches!(kind, Kind::Output));
        if _own.0 { crate::volume_watch::own_change(); }
        unsafe {
            let list = enumerator().map_err(|_| NO_DEVICE)?;
            let device = list.GetDefaultAudioEndpoint(flow(kind), eConsole).map_err(|_| NO_DEVICE)?;
            if let Some(expected) = expected_id {
                if !device_id(&device).is_some_and(|current| current.eq_ignore_ascii_case(expected)) { return Err(NO_DEVICE.into()); }
            }
            let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).map_err(|_| LEVEL_FAILED)?;
            let previous_level = endpoint.GetMasterVolumeLevelScalar().map_err(|_| LEVEL_FAILED)?;
            let previous_mute = endpoint.GetMute().map_err(|_| LEVEL_FAILED)?.as_bool();
            apply_level(level, previous_level, previous_mute,
                |value| endpoint.SetMasterVolumeLevelScalar(value, null()), |muted| endpoint.SetMute(muted, null()))
                .map_err(|_| LEVEL_FAILED.into())
        }
    }

    pub fn speaker_levels(adjustment: Option<SpeakerAdjustment>) -> Result<SpeakerLevels, String> {
        let _com = Com::join();
        let _change = CHANGE.lock().unwrap_or_else(|poison| poison.into_inner());
        unsafe {
            let device = enumerator().and_then(|list| list.GetDefaultAudioEndpoint(eRender, eConsole)).map_err(|_| NO_DEVICE)?;
            let endpoint_id = device_id(&device).ok_or(NO_DEVICE)?;
            let endpoint: Option<IAudioEndpointVolume> = device.Activate(CLSCTX_ALL, None).ok();
            let count = endpoint.as_ref().and_then(|control| control.GetChannelCount().ok())
                .filter(|count| (1..=32).contains(count));
            let (channels, channel_mask) = output_format(&device).filter(|(channels, _)| (1..=32).contains(channels))
                .or_else(|| count.map(|count| (count as u16, None))).ok_or(CHANNELS_UNAVAILABLE)?;
            let mask = channel_mask.filter(|mask| mask.count_ones() == u32::from(channels));
            let control = endpoint.filter(|_| count == Some(u32::from(channels)));
            let software = control.is_none();
            let levels = if let Some(control) = control {
                if let Some(change) = adjustment {
                    if !endpoint_id.eq_ignore_ascii_case(&change.endpoint_id) || change.channels != usize::from(channels) || change.mask != mask {
                        return Err(NO_DEVICE.into());
                    }
                    if change.channel >= u32::from(channels) || change.level > 100 { return Err(LEVEL_FAILED.into()); }
                    control.SetChannelVolumeLevelScalar(change.channel, f32::from(change.level) / 100.0, null()).map_err(|_| LEVEL_FAILED)?;
                }
                (0..u32::from(channels)).map(|i| control.GetChannelVolumeLevelScalar(i)
                    .map(|v| (v.clamp(0., 1.) * 100.).round() as u8).map_err(|_| CHANNELS_UNAVAILABLE))
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                if adjustment.is_some() { return Err(NO_DEVICE.into()); }
                vec![100; usize::from(channels)]
            };
            Ok(SpeakerLevels { endpoint_id, name: name(&device).unwrap_or_default(), mask, levels, software })
        }
    }

    fn calibrate_channels(channels: &windows::Win32::Media::Audio::IChannelAudioVolume, mask: Option<u32>, levels: &[u8]) -> Result<(), String> {
        unsafe {
            let count = channels.GetChannelCount().map_err(|_| CHANNELS_UNAVAILABLE)? as usize;
            // Standard stereo sessions feed front left/right. Other partial layouts have no certified channel mapping.
            if count != levels.len() && !(count == 2 && mask.is_some_and(|m| m & 3 == 3)) { return Err(CHANNELS_UNAVAILABLE.into()); }
            for (index, level) in levels.iter().take(count).enumerate() {
                let gain = f32::from(*level) / 100.;
                let previous = channels.GetChannelVolume(index as u32).map_err(|_| LEVEL_FAILED)?;
                if (previous - gain).abs() > 0.0001 {
                    channels.SetChannelVolume(index as u32, gain, null()).map_err(|_| LEVEL_FAILED)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn apply_provider_levels(endpoint_id: &str, mask: Option<u32>, levels: &[u8], youtube: Option<u32>) -> Result<u32, String> {
        use windows::Win32::Media::Audio::IChannelAudioVolume;
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
        let current = speaker_levels(None)?;
        if !current.software || !current.endpoint_id.eq_ignore_ascii_case(endpoint_id) || current.mask != mask ||
            current.levels.len() != levels.len() || levels.iter().any(|value| *value > 100) { return Err(NO_DEVICE.into()); }
        let _com = Com::join();
        let mut processes = System::new();
        if youtube.is_some() { processes.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing()); }
        let owned = |pid: u32| {
            if pid == std::process::id() { return true; }
            let Some(root) = youtube.map(Pid::from_u32) else { return false };
            let mut node = Pid::from_u32(pid);
            for _ in 0..12 {
                let Some(process) = processes.process(node) else { return false };
                if !process.name().eq_ignore_ascii_case("msedgewebview2.exe") { return false; }
                if node == root { return true; }
                let Some(parent) = process.parent() else { return false };
                node = parent;
            }
            false
        };
        unsafe {
            let device = enumerator().and_then(|list| list.GetDefaultAudioEndpoint(eRender, eConsole)).map_err(|_| NO_DEVICE)?;
            if device_id(&device).as_deref() != Some(endpoint_id) { return Err(NO_DEVICE.into()); }
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).map_err(|_| CHANNELS_UNAVAILABLE)?;
            let sessions = manager.GetSessionEnumerator().map_err(|_| CHANNELS_UNAVAILABLE)?;
            let mut applied = 0;
            for i in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(item) = sessions.GetSession(i) else { continue };
                let Ok(control) = item.cast::<IAudioSessionControl2>() else { continue };
                let Some(pid) = owner(&control) else { continue };
                if !owned(pid) { continue; }
                let channels = item.cast::<IChannelAudioVolume>().map_err(|_| CHANNELS_UNAVAILABLE)?;
                calibrate_channels(&channels, mask, levels)?;
                applied += 1;
            }
            Ok(applied)
        }
    }

    /// A partial endpoint snapshot must not be interpreted as silence. This includes
    /// capture sessions (a muted call or recording may still be using the microphone).
    pub(crate) fn active_audio_owners() -> Option<Vec<u32>> {
        let _com = Com::join();
        let list = enumerator().ok()?;
        let mut pids = Vec::new();
        unsafe {
            for flow in [eRender, eCapture] {
                let devices = list.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE).ok()?;
                for index in 0..devices.GetCount().ok()? {
                    let device = devices.Item(index).ok()?;
                    let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).ok()?;
                    let sessions = manager.GetSessionEnumerator().ok()?;
                    for entry in 0..sessions.GetCount().ok()? {
                        let item = sessions.GetSession(entry).ok()?;
                        if item.GetState().ok()? != AudioSessionStateActive { continue; }
                        let control = item.cast::<IAudioSessionControl2>().ok()?;
                        if control.IsSystemSoundsSession() == HRESULT(0) { continue; }
                        let pid = owner(&control)?;
                        if pid == 0 { return None; }
                        pids.push(pid);
                    }
                }
            }
        }
        pids.sort_unstable();
        pids.dedup();
        Some(pids)
    }

    /// The program a WebView2 process works for. WebView2 plays sound from msedgewebview2.exe
    /// children of the browser process its host started, so Windows lists Aster's music and
    /// interface sounds under msedgewebview2.exe, never under aster.exe, next to the WebView2
    /// processes of Teams, widgets and store apps. Walk up past the WebView2 processes to the
    /// first one that is not. A parent started after its child holds a recycled PID: the walk
    /// stops there rather than credit the sound to a stranger.
    fn webview_host(processes: &sysinfo::System, pid: u32) -> Option<u32> {
        let mut node = processes.process(sysinfo::Pid::from_u32(pid))?;
        if !node.name().eq_ignore_ascii_case("msedgewebview2.exe") { return None; }
        for _ in 0..16 {
            let parent = processes.process(node.parent()?)?;
            if parent.start_time() > node.start_time() { return None; }
            if !parent.name().eq_ignore_ascii_case("msedgewebview2.exe") { return Some(parent.pid().as_u32()); }
            node = parent;
        }
        None
    }

    /// Some(true) when another program's WebView2 is playing sound and none of Aster's own is.
    /// None when Windows could not list the sessions.
    pub(crate) fn foreign_webview_audio() -> Option<bool> {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
        let _com = Com::join();
        let list = enumerator().ok()?;
        let mut owners = Vec::new();
        unsafe {
            let devices = list.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).ok()?;
            for index in 0..devices.GetCount().ok()? {
                let device = devices.Item(index).ok()?;
                let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).ok()?;
                let sessions = manager.GetSessionEnumerator().ok()?;
                for entry in 0..sessions.GetCount().ok()? {
                    let Ok(item) = sessions.GetSession(entry) else { continue };
                    let Ok(control) = item.cast::<IAudioSessionControl2>() else { continue };
                    if let Some(pid) = owner(&control) { owners.push(pid); }
                }
            }
        }
        // A process playing on two outputs has a session on each: count it once.
        owners.sort_unstable();
        owners.dedup();
        if owners.is_empty() { return Some(false); }
        let mut processes = System::new();
        processes.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
        let aster = std::process::id();
        let hosts: Vec<u32> = owners.iter().filter_map(|pid| webview_host(&processes, *pid)).collect();
        Some(!hosts.contains(&aster) && hosts.iter().any(|host| *host != aster))
    }

    fn owner(session: &IAudioSessionControl2) -> Option<u32> {
        let mut pid = 0;
        // S_OK means exactly one owning process. AUDCLNT_S_NO_SINGLE_PROCESS is a
        // successful HRESULT too, so the generated Result wrapper is too broad here.
        unsafe {
            let status = (session.vtable().GetProcessId)(session.as_raw(), &mut pid);
            (status == HRESULT(0) && session.IsSystemSoundsSession() == HRESULT(1)
                && session.GetState().ok() == Some(AudioSessionStateActive)).then_some(pid)
        }
    }

    /// Chromium can restore its hidden, per-channel multipliers from a previous Windows
    /// session. Match the measured -36 dB signature before touching this WebView's output.
    fn stale_webview_levels(levels: &[f32]) -> bool {
        levels.len() == 8 && levels.iter().all(|gain| (0.015_667_51..=0.016_032_45).contains(gain))
    }

    pub(super) fn recover_webview_audio(browser: u32) -> Result<bool, String> {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
        use windows::Win32::Media::Audio::IChannelAudioVolume;
        let _com = Com::join();
        let _change = CHANGE.lock().unwrap_or_else(|poison| poison.into_inner());
        static RESTORED: std::sync::LazyLock<Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);
        let mut restored = RESTORED.lock().unwrap_or_else(|poison| poison.into_inner());
        let browser = Pid::from_u32(browser);
        let mut processes = System::new();
        processes.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
        let Some(root) = processes.process(browser) else { return Ok(false) };
        let self_pid = Pid::from_u32(std::process::id());
        if root.parent() != Some(self_pid) || !root.name().eq_ignore_ascii_case("msedgewebview2.exe") { return Ok(false); }
        let root_start = root.start_time();
        let webview_birth = |processes: &System, pid: u32| {
            let mut node = Pid::from_u32(pid);
            let birth = processes.process(node)?.start_time();
            for _ in 0..12 {
                let process = processes.process(node)?;
                if !process.name().eq_ignore_ascii_case("msedgewebview2.exe") || process.start_time() < root_start { return None; }
                if node == browser { return (process.start_time() == root_start && process.parent() == Some(self_pid)).then_some(birth); }
                node = process.parent()?;
            }
            None
        };
        unsafe {
            let list = enumerator().map_err(|_| NO_DEVICE)?;
            let device = list.GetDefaultAudioEndpoint(eRender, eConsole).map_err(|_| NO_DEVICE)?;
            let endpoint = device_id(&device).ok_or(NO_DEVICE)?;
            if restored.contains(&endpoint) { return Ok(true); }
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).map_err(|_| CHANNELS_UNAVAILABLE)?;
            let sessions = manager.GetSessionEnumerator().map_err(|_| CHANNELS_UNAVAILABLE)?;
            let mut candidate = None;
            for index in 0..sessions.GetCount().map_err(|_| CHANNELS_UNAVAILABLE)? {
                let Ok(session) = sessions.GetSession(index) else { continue };
                let Ok(control) = session.cast::<IAudioSessionControl2>() else { continue };
                let Some(pid) = owner(&control) else { continue };
                let Some(birth) = webview_birth(&processes, pid) else { continue };
                let Ok(channels) = session.cast::<IChannelAudioVolume>() else { continue };
                if channels.GetChannelCount().ok() != Some(8) { continue; }
                let mut values = [0.; 8];
                if channels.GetAllVolumes(&mut values).is_err() || !stale_webview_levels(&values) { continue; }
                let Some(instance) = control.GetSessionInstanceIdentifier().ok().and_then(take_string) else { continue };
                if candidate.is_some() { return Ok(false); }
                candidate = Some((control, channels, pid, birth, instance));
            }
            let Some((control, channels, pid, birth, instance)) = candidate else { return Ok(false) };
            processes.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
            if webview_birth(&processes, pid) != Some(birth) || owner(&control) != Some(pid)
                || control.GetSessionInstanceIdentifier().ok().and_then(take_string).as_deref() != Some(&instance)
                || list.GetDefaultAudioEndpoint(eRender, eConsole).ok().and_then(|device| device_id(&device)).as_deref() != Some(&endpoint) {
                return Ok(false);
            }
            let mut values = [0.; 8];
            channels.GetAllVolumes(&mut values).map_err(|_| LEVEL_FAILED)?;
            if !stale_webview_levels(&values) { return Ok(false); }
            channels.SetAllVolumes(&[1.; 8], null()).map_err(|_| LEVEL_FAILED)?;
            channels.GetAllVolumes(&mut values).map_err(|_| LEVEL_FAILED)?;
            if values.iter().any(|gain| (*gain - 1.).abs() > 0.0001) { return Err(LEVEL_FAILED.into()); }
            restored.insert(endpoint);
            crate::log::info("restored WebView audio channel levels");
            Ok(true)
        }
    }

    #[cfg(test)]
    #[test]
    fn recognizes_only_the_observed_webview_attenuation() {
        assert!(stale_webview_levels(&[0.015_848_93; 8]));
        assert!(!stale_webview_levels(&[0.015_848_93; 2]));
        assert!(!stale_webview_levels(&[1.; 8]));
        assert!(!stale_webview_levels(&[0.; 8]));
        let mut balanced_by_user = [0.015_848_93; 8];
        balanced_by_user[2] = 0.7;
        assert!(!stale_webview_levels(&balanced_by_user));
    }

    struct GameSession {
        control: IAudioSessionControl2,
        volume: ISimpleAudioVolume,
        process: GameProcess,
        endpoint: String,
        instance: String,
    }

    fn game_session(processes: &[GameProcess], current: &impl Fn(GameProcess) -> bool) -> Option<GameSession> {
        if processes.is_empty() { return None; }
        let list = enumerator().ok()?;
        let mut found: Vec<GameSession> = Vec::new();
        unsafe {
            let devices = list.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).ok()?;
            for index in 0..devices.GetCount().ok()? {
                let device = devices.Item(index).ok()?;
                let endpoint = device_id(&device)?;
                let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).ok()?;
                let sessions = manager.GetSessionEnumerator().ok()?;
                for entry in 0..sessions.GetCount().ok()? {
                    let item = sessions.GetSession(entry).ok()?;
                    let Ok(control) = item.cast::<IAudioSessionControl2>() else { continue };
                    let Some(pid) = owner(&control) else { continue };
                    let Some(&process) = processes.iter().find(|entry| entry.pid == pid && current(**entry)) else { continue };
                    let instance = take_string(control.GetSessionInstanceIdentifier().ok()?)?;
                    // The same session reported twice is still one session.
                    if found.iter().any(|seen| seen.instance == instance) { continue; }
                    let volume = item.cast::<ISimpleAudioVolume>().ok()?;
                    found.push(GameSession { control, volume, process, endpoint: endpoint.clone(), instance });
                }
            }
        }
        let default = default_id(&list, eRender);
        let index = pick_game_session(&found.iter().map(|session| session.endpoint.as_str()).collect::<Vec<_>>(), default.as_deref())?;
        Some(found.swap_remove(index))
    }

    pub fn game_level(processes: &[GameProcess], current: impl Fn(GameProcess) -> bool,
        adjustment: Option<(&str, u8)>) -> Result<Option<GameLevel>, String> {
        let _com = Com::join();
        let _change = CHANGE.lock().unwrap_or_else(|poison| poison.into_inner());
        let Some(session) = game_session(processes, &current) else {
            return if adjustment.is_some() { Err(SESSION_MOVED.into()) } else { Ok(None) };
        };
        let token = format!("{:x}", Sha256::digest(format!("{}:{}\n{}\n{}", session.process.pid, session.process.created,
            session.endpoint, session.instance)));
        let still_exact = || current(session.process) && owner(&session.control) == Some(session.process.pid)
            && unsafe { session.control.GetSessionInstanceIdentifier().ok().and_then(take_string) }.as_deref() == Some(session.instance.as_str());
        unsafe {
            if !still_exact() { return Err(SESSION_MOVED.into()); }
            let volume = &session.volume;
            let previous = volume.GetMasterVolume().map_err(|_| LEVEL_FAILED)?;
            let muted = volume.GetMute().map_err(|_| LEVEL_FAILED)?.as_bool();
            let level = if let Some((expected, level)) = adjustment {
                if expected != token || !still_exact() { return Err(SESSION_MOVED.into()); }
                apply_level(level, previous, muted, |value| volume.SetMasterVolume(value, null()),
                    |muted| volume.SetMute(muted, null())).map_err(|_| LEVEL_FAILED)?;
                if !still_exact() { return Err(SESSION_MOVED.into()); }
                let new_volume = volume.GetMasterVolume().map_err(|_| LEVEL_FAILED)?;
                if volume.GetMute().map_err(|_| LEVEL_FAILED)?.as_bool() { 0 } else { (new_volume * 100.0).round() as u8 }
            } else if muted { 0 } else { (previous * 100.0).round() as u8 };
            Ok(Some(GameLevel { level, token }))
        }
    }

    #[cfg(test)]
    #[test]
    #[ignore = "requires an active physical Windows output"]
    fn speaker_levels_read_detects_mismatched_endpoint_before_writing() {
        let actual = speaker_levels(None).expect("read current Windows output levels");
        assert!(actual.levels.iter().all(|level| *level <= 100));
        assert!(!actual.levels.is_empty());
        if let Some(mask) = actual.mask {
            assert_eq!(mask.count_ones() as usize, actual.levels.len());
        }
        let stale = SpeakerAdjustment {
            endpoint_id: "missing Aster test endpoint".into(),
            channels: actual.levels.len(),
            mask: actual.mask,
            channel: 0,
            level: actual.levels[0],
        };
        assert_eq!(speaker_levels(Some(stale)).err().as_deref(), Some(NO_DEVICE));
        assert_eq!(speaker_levels(None).unwrap().levels, actual.levels);
        eprintln!("Read-only Windows speaker levels: {} channels, mask {:?}, software trim {}", actual.levels.len(), actual.mask, actual.software);
    }

    #[cfg(test)]
    #[test]
    fn own_silent_session_rejects_stale_token_and_keeps_device_volume() {
        use windows::Win32::Media::Audio::{IAudioRenderClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_NOPERSIST};
        let _com = Com::join();
        unsafe {
            let list = enumerator().unwrap();
            let Ok(device) = list.GetDefaultAudioEndpoint(eRender, eConsole) else { return };
            let device_level = effective_level(&device);
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).unwrap();
            let format = client.GetMixFormat().unwrap();
            let test_id = GUID::from_u128(0x64bd97c4_f9cc_4d1c_a117_b6821819f6cc);
            let initialized = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_NOPERSIST, 1_000_000, 0, format, Some(&test_id));
            CoTaskMemFree(Some(format.cast()));
            initialized.unwrap();
            let render: IAudioRenderClient = client.GetService().unwrap();
            let size = client.GetBufferSize().unwrap();
            let _ = render.GetBuffer(size).unwrap();
            render.ReleaseBuffer(size, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32).unwrap();
            client.Start().unwrap();
            let channels: windows::Win32::Media::Audio::IChannelAudioVolume = client.GetService().unwrap();
            let n = channels.GetChannelCount().unwrap() as usize;
            let mut gains = vec![100; n];
            gains[0] = 37;
            calibrate_channels(&channels,None,&gains).unwrap();
            assert!((channels.GetChannelVolume(0).unwrap() - 0.37).abs() < 0.001);
            if n > 1 { assert!((channels.GetChannelVolume(1).unwrap() - 1.).abs() < 0.001); }
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL,None).unwrap();
            let sessions = manager.GetSessionEnumerator().unwrap();
            assert!((0..sessions.GetCount().unwrap()).any(|i| {
                let Ok(item) = sessions.GetSession(i) else { return false };
                let Ok(control) = item.cast::<IAudioSessionControl2>() else { return false };
                owner(&control) == Some(std::process::id()) && item.cast::<windows::Win32::Media::Audio::IChannelAudioVolume>().is_ok()
            }));
            let endpoint = speaker_levels(None).unwrap();
            if endpoint.software {
                let mut target = vec![100; endpoint.levels.len()];
                target[0] = 31;
                assert!(apply_provider_levels(&endpoint.endpoint_id, endpoint.mask, &target, None).unwrap() >= 1);
                assert!((channels.GetChannelVolume(0).unwrap() - 0.31).abs() < 0.001);
                if n > 1 { assert!((channels.GetChannelVolume(1).unwrap() - 1.).abs() < 0.001); }
                eprintln!("Per-speaker software calibration verified for {} channels on the isolated session", target.len());
            }
            let process = GameProcess { pid: std::process::id(), created: 42 };
            let lookup = || game_level(&[process], |target| target == process, None).unwrap();
            let session = (0..20).find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(25));
                lookup()
            }).expect("own silent app session");
            assert_eq!(game_level(&[process], |target| target == process, Some(("stale", 0))).err().as_deref(), Some(SESSION_MOVED));
            assert_eq!(lookup().unwrap().level, session.level);
            assert_eq!(game_level(&[process], |target| target == process, Some((&session.token, 0))).unwrap().unwrap().level, 0);
            assert_eq!(game_level(&[process], |target| target == process, Some((&session.token, 37))).unwrap().unwrap().level, 37);
            client.Stop().unwrap();
            assert_eq!(effective_level(&device), device_level);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn one_windows_write_can_change_multiple_roles() {
        let roles = RefCell::new(["old".to_owned(), "old".to_owned(), "other".to_owned()]);
        let read = |role: usize| Ok(roles.borrow()[role].clone());
        let write = |role: usize, value: &str| {
            roles.borrow_mut()[role] = value.into();
            if role == 0 { roles.borrow_mut()[1] = value.into(); }
            Ok(())
        };
        assert_eq!(apply_roles("new", read, write), Ok(()));
        assert!(roles.borrow().iter().all(|role| role == "new"));
    }

    #[test]
    fn failing_write_restores_roles_it_changed_implicitly() {
        let roles = RefCell::new(["old".to_owned(), "old".to_owned(), "other".to_owned()]);
        let read = |role: usize| Ok(roles.borrow()[role].clone());
        let write = |role: usize, value: &str| {
            roles.borrow_mut()[role] = value.into();
            if role == 0 { roles.borrow_mut()[1] = value.into(); }
            if role == 2 && value == "new" { return Err(CHANGE_FAILED.into()); }
            Ok(())
        };
        assert_eq!(apply_roles("new", read, write), Err(CHANGE_FAILED.into()));
        assert_eq!(*roles.borrow(), ["old", "old", "other"]);
    }

    #[test]
    fn an_unplugged_pick_comes_back_only_over_the_windows_fallback() {
        let mut choice = Choice::Held("{Headset}".into());
        assert_eq!(follow_choice(&mut choice, Some("{headset}"), true), None);
        assert_eq!(choice, Choice::Held("{Headset}".into()));
        // Unplugged: Windows falls back to the speakers, then to the TV.
        assert_eq!(follow_choice(&mut choice, Some("{Speakers}"), false), None);
        assert_eq!(follow_choice(&mut choice, Some("{TV}"), false), None);
        assert_eq!(choice, Choice::Lost { id: "{Headset}".into(), fallback: Some("{TV}".into()) });
        // Plugged back in while the fallback is still the default: put the headset back.
        assert_eq!(follow_choice(&mut choice, Some("{tv}"), true).as_deref(), Some("{Headset}"));
        // Windows did it by itself.
        assert_eq!(follow_choice(&mut choice, Some("{Headset}"), true), None);
        assert_eq!(choice, Choice::Held("{Headset}".into()));
    }

    #[test]
    fn a_default_changed_elsewhere_is_never_undone() {
        let mut choice = Choice::Held("{Headset}".into());
        assert_eq!(follow_choice(&mut choice, Some("{Speakers}"), true), None);
        assert_eq!(choice, Choice::Free);
        assert_eq!(follow_choice(&mut choice, Some("{TV}"), false), None);
        let mut lost = Choice::Lost { id: "{Headset}".into(), fallback: Some("{Speakers}".into()) };
        assert_eq!(follow_choice(&mut lost, Some("{TV}"), true), None);
        assert_eq!(lost, Choice::Free);
        // With nothing left to play on, the first output that returns is the fallback.
        let mut none = Choice::Lost { id: "{Headset}".into(), fallback: None };
        assert_eq!(follow_choice(&mut none, None, true).as_deref(), Some("{Headset}"));
    }

    #[test]
    fn a_game_with_several_sessions_follows_the_default_output() {
        assert_eq!(pick_game_session(&["{TV}"], Some("{Headset}")), Some(0));
        assert_eq!(pick_game_session(&["{TV}", "{Headset}"], Some("{headset}")), Some(1));
        assert_eq!(pick_game_session(&["{TV}", "{Headset}"], None), None);
        assert_eq!(pick_game_session(&["{TV}", "{TV}"], Some("{TV}")), None);
        assert_eq!(pick_game_session(&[], Some("{TV}")), None);
    }

    #[test]
    fn volume_zero_controls_mute_in_both_directions() {
        let writes = RefCell::new(Vec::new());
        let volume = |value: f32| { writes.borrow_mut().push((Some(value), None)); Ok::<_, ()>(()) };
        let mute = |muted: bool| { writes.borrow_mut().push((None, Some(muted))); Ok::<_, ()>(()) };
        apply_level(0, 0.7, false, volume, mute).unwrap();
        apply_level(20, 0.0, true, volume, mute).unwrap();
        assert_eq!(*writes.borrow(), [(None, Some(true)), (Some(0.0), None), (Some(0.2), None), (None, Some(false))]);
    }

    #[cfg(windows)]
    #[test]
    fn read_only_live_audio_inventory() {
        let devices = endpoints().unwrap();
        eprintln!("Windows audio: {} outputs, {} inputs, active channels {:?}, layout mask {:?}", devices.outputs.len(),
            devices.inputs.len(), devices.output_channels, devices.output_channel_mask);
        assert!(devices.microphone.is_none_or(|level| level <= 100));
        if let Some(input) = devices.current_input {
            assert_eq!(select(Kind::Output, &input).err().as_deref(), Some(NO_DEVICE));
        }
    }

    #[cfg(windows)]
    #[test]
    fn game_level_refuses_an_untracked_process() {
        assert!(game_level(&[], |_| false, None).unwrap().is_none());
        assert_eq!(game_level(&[], |_| false, Some(("stale", 30))).err().as_deref(), Some(SESSION_MOVED));
    }
}
