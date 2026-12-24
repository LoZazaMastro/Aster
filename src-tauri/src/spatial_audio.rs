use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct Format {
    id: String,
    label: &'static str,
}

#[derive(Serialize)]
pub(crate) struct SpatialAudio {
    selected: String,
    options: Vec<Format>,
    #[cfg(windows)]
    #[serde(skip)]
    active: String,
}

#[tauri::command]
pub(crate) async fn set_spatial_audio(endpoint_id: String, expected: String, format: String) -> Result<SpatialAudio, String> {
    #[cfg(windows)]
    return windows_audio::set(endpoint_id, expected, format).await;

    #[cfg(not(windows))]
    {
        let _ = (endpoint_id, expected, format);
        Err("Spatial audio is unavailable on this output".into())
    }
}

#[cfg(windows)]
pub(crate) use windows_audio::read;

#[cfg(windows)]
mod windows_audio {
    use super::{Format, SpatialAudio};
    use std::{sync::{Arc, LazyLock}, time::Duration};
    use windows::{
        core::HSTRING,
        Media::{
            Audio::{SetDefaultSpatialAudioFormatStatus, SpatialAudioDeviceConfiguration},
            Devices::{AudioDeviceRole, MediaDevice},
        },
    };

    const OFF: &str = "{00000000-0000-0000-0000-000000000000}";
    const UNAVAILABLE: &str = "Spatial audio is unavailable on this output";
    const CHANGED: &str = "The audio output or spatial format changed";
    const SET_FAILED: &str = "Windows could not apply the spatial audio format";
    const NOT_ACTIVE: &str = "Windows selected the format but has not activated it";
    const REFUSED: &str = "Windows did not let Aster change the spatial audio format. Change it in the Windows sound settings";
    const NO_LICENCE: &str = "This spatial audio format has no valid licence on this PC";

    // One change at a time: a second one would read the state the first is still changing.
    static SET: LazyLock<Arc<tokio::sync::Mutex<()>>> = LazyLock::new(Default::default);

    // The Windows API probes capabilities by subtype. These are the Windows subtypes
    // used by Playhub, including the additional Dolby and DTS renderers.
    const FORMATS: &[(&str, &str)] = &[
        ("{B53D940C-B846-4831-9F76-D102B9B725A0}", "Windows Sonic for Headphones"),
        ("{1459AC38-3875-49BF-BB59-0FE80F4D395D}", "Dolby Atmos for Headphones"),
        ("{A289735D-FA3E-4E35-9D7D-B6F896ACB2E7}", "Dolby Atmos for Home Theater"),
        ("{4C81E564-C8EF-4AD9-9F2C-9EF995533790}", "Dolby Atmos for Speakers"),
        ("{4444ACB0-8DC0-4C2C-A0D8-2C76DB470F86}", "DTS Headphone:X"),
        ("{ADAFD3C6-AC4C-404A-836A-9615E9060564}", "DTS:X Ultra"),
        ("{10201B4A-3322-4967-BF40-2CAA9BAFCA44}", "DTS:X for Home Theater"),
    ];

    fn is_guid(value: &str) -> bool {
        value.len() == 38 && value.bytes().enumerate().all(|(i, b)| match i {
            0 => b == b'{',
            37 => b == b'}',
            9 | 14 | 19 | 24 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
    }

    fn is_render_id(value: &str) -> bool {
        value.strip_prefix("{0.0.0.00000000}.").is_some_and(is_guid)
    }

    fn native_id(value: &str) -> Option<&str> {
        const PREFIX: &str = r"\\?\SWD#MMDEVAPI#";
        if !value.get(..PREFIX.len())?.eq_ignore_ascii_case(PREFIX) { return None; }
        let (endpoint, class) = value.get(PREFIX.len()..)?.split_once('#')?;
        (is_render_id(endpoint) && is_guid(class)).then_some(endpoint)
    }

    pub(crate) fn read(endpoint_id: &str) -> Option<SpatialAudio> {
        let id = MediaDevice::GetDefaultAudioRenderId(AudioDeviceRole::Default).ok()?;
        if !native_id(&id.to_string_lossy())?.eq_ignore_ascii_case(endpoint_id) { return None; }
        let config = SpatialAudioDeviceConfiguration::GetForDeviceId(&id).ok()?;
        if !config.IsSpatialAudioSupported().ok()? { return None; }
        let selected = normalize_format(config.DefaultSpatialAudioFormat().ok()?)?;
        let active = normalize_format(config.ActiveSpatialAudioFormat().ok()?)?;
        let mut options = vec![Format { id: OFF.to_owned(), label: "Spatial audio off" }];
        options.extend(FORMATS.iter().filter_map(|&(id, label)| {
            (id == selected || config.IsSpatialAudioFormatSupported(&HSTRING::from(id)).unwrap_or(false))
                .then(|| Format { id: id.to_owned(), label })
        }));
        if !options.iter().any(|option| option.id == selected) {
            options.push(Format { id: selected.clone(), label: "Other spatial audio format" });
        }
        Some(SpatialAudio { selected, options, active })
    }

    fn normalize_format(value: HSTRING) -> Option<String> {
        let format = value.to_string_lossy().to_ascii_uppercase();
        if format.is_empty() { return Some(OFF.to_owned()); }
        is_guid(&format).then_some(format)
    }

    fn confirmed(current: &SpatialAudio, format: &str) -> bool {
        current.selected == format && current.active == format
    }

    fn validate(current: SpatialAudio, expected: &str, format: &str) -> Result<SpatialAudio, String> {
        if current.selected != expected { return Err(CHANGED.into()); }
        if !current.options.iter().any(|option| option.id == format) { return Err(UNAVAILABLE.into()); }
        Ok(current)
    }

    /// Asks Windows itself for the format (SpatialAudioDeviceConfiguration), on the output that is
    /// the default one now. Nothing is downloaded or started for this.
    fn apply(format: &str) -> Result<(), String> {
        let subtype = if format == OFF { HSTRING::new() } else { HSTRING::from(format) };
        let status = MediaDevice::GetDefaultAudioRenderId(AudioDeviceRole::Default)
            .and_then(|id| SpatialAudioDeviceConfiguration::GetForDeviceId(&id))
            .and_then(|config| config.SetDefaultSpatialAudioFormatAsync(&subtype))
            .and_then(|operation| operation.join())
            .and_then(|result| result.Status())
            .map_err(|error| {
                crate::log::warn(&format!("spatial audio: Windows did not take the request, HRESULT {:08X}", error.code().0 as u32));
                SET_FAILED.to_owned()
            })?;
        let refusal = match status {
            SetDefaultSpatialAudioFormatStatus::Succeeded => return Ok(()),
            SetDefaultSpatialAudioFormatStatus::AccessDenied => REFUSED,
            SetDefaultSpatialAudioFormatStatus::LicenseExpired
                | SetDefaultSpatialAudioFormatStatus::LicenseNotValidForAudioEndpoint => NO_LICENCE,
            SetDefaultSpatialAudioFormatStatus::NotSupportedOnAudioEndpoint => UNAVAILABLE,
            _ => SET_FAILED,
        };
        crate::log::warn(&format!("spatial audio: Windows answered {} to the format change", status.0));
        Err(refusal.into())
    }

    /// The tool earlier versions downloaded for this is of no use any more.
    fn drop_old_tool() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let folder = crate::paths::get().tools().join("spatial-audio");
            if folder.is_dir() && std::fs::remove_dir_all(&folder).is_ok() {
                crate::log::info("spatial audio: removed the tool downloaded by an earlier version");
            }
        });
    }

    pub(super) async fn set(endpoint: String, expected: String, format: String) -> Result<SpatialAudio, String> {
        if !is_render_id(&endpoint) || !is_guid(&expected) || !is_guid(&format) { return Err(UNAVAILABLE.into()); }
        let _turn = SET.clone().lock_owned().await;
        tauri::async_runtime::spawn_blocking(move || {
            drop_old_tool();
            let already = crate::audio_devices::with_spatial_output(&endpoint, |current| {
                let current = validate(current, &expected, &format)?;
                if confirmed(&current, &format) { return Ok(Some(current)); }
                apply(&format).map(|_| None)
            })?;
            if let Some(current) = already { return Ok(current); }
            for attempt in 0..15 {
                let current = crate::audio_devices::with_spatial_output(&endpoint, Ok)?;
                if confirmed(&current, &format) {
                    crate::log::info("spatial audio: format changed");
                    return Ok(current);
                }
                if attempt == 14 && current.selected == format { return Err(NOT_ACTIVE.into()); }
                if attempt < 14 { std::thread::sleep(Duration::from_millis(50)); }
            }
            crate::log::warn("spatial audio: Windows accepted the change but still reports the old format");
            Err(SET_FAILED.into())
        }).await.map_err(|_| SET_FAILED)?
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn accepts_only_exact_render_interfaces() {
            let render = "{0.0.0.00000000}.{72641313-a5ef-4515-bf4d-6d3de43ab99b}";
            let full = format!(r"\\?\SWD#MMDEVAPI#{render}#{{e6327cad-dcec-4949-ae8a-991e976a79d2}}");
            assert_eq!(native_id(&full), Some(render));
            assert!(native_id(&full.replace("{0.0.0.", "{0.0.1.")).is_none());
            assert!(native_id(&format!("{full}#extra")).is_none());
        }

        #[test]
        fn refuses_stale_or_unsupported_choices() {
            let snapshot = || SpatialAudio {
                selected: OFF.into(),
                options: vec![Format { id: OFF.into(), label: "Off" }],
                active: OFF.into(),
            };
            assert!(validate(snapshot(), OFF, OFF).is_ok());
            assert_eq!(validate(snapshot(), FORMATS[0].0, OFF).err().as_deref(), Some(CHANGED));
            assert_eq!(validate(snapshot(), OFF, FORMATS[0].0).err().as_deref(), Some(UNAVAILABLE));
        }

        #[test]
        fn selected_format_alone_does_not_confirm_a_change() {
            let sonic = FORMATS[0].0;
            let mut observed = SpatialAudio { selected: sonic.into(), options: Vec::new(), active: OFF.into() };
            assert!(!confirmed(&observed, sonic));
            observed.active = sonic.into();
            assert!(confirmed(&observed, sonic));
        }
    }
}
