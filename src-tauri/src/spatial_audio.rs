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
    use serde::Deserialize;
    use sha2::{Digest, Sha256};
    use std::{
        fs::{self, File, OpenOptions},
        io::{Cursor, Read},
        os::windows::{fs::OpenOptionsExt, process::CommandExt},
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        sync::{Arc, LazyLock},
        time::{Duration, Instant},
    };
    use windows::{
        core::HSTRING,
        Media::{Audio::SpatialAudioDeviceConfiguration, Devices::{AudioDeviceRole, MediaDevice}},
    };

    const OFF: &str = "{00000000-0000-0000-0000-000000000000}";
    const UNAVAILABLE: &str = "Spatial audio is unavailable on this output";
    const CHANGED: &str = "The audio output or spatial format changed";
    const SET_FAILED: &str = "Windows could not apply the spatial audio format";
    const NOT_ACTIVE: &str = "Windows selected the format but has not activated it";
    const TOOL_FAILED: &str = "Could not prepare the spatial audio tool";

    struct PendingCommand {
        child: Child,
        _pinned: File,
    }

    static SET: LazyLock<Arc<tokio::sync::Mutex<Option<PendingCommand>>>> = LazyLock::new(Default::default);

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

    #[derive(Deserialize)]
    struct Pin {
        version: String,
        url: String,
        size: usize,
        sha256: String,
        payload: String,
        payload_size: usize,
        payload_sha256: String,
    }

    fn pin() -> Result<Pin, String> {
        #[derive(Deserialize)]
        struct Pins { svcl: Pin }
        let pins: Pins = serde_json::from_str(include_str!("../external-binaries.json")).map_err(|_| TOOL_FAILED)?;
        Ok(pins.svcl)
    }

    fn hash_matches(bytes: &[u8], size: usize, sha: &str) -> bool {
        bytes.len() == size && format!("{:x}", Sha256::digest(bytes)) == sha
    }

    fn verified_executable(path: &Path, pin: &Pin) -> Option<File> {
        if !fs::symlink_metadata(path).ok()?.is_file() { return None; }
        // Share reads only. Keep the handle until our invocation exits.
        let mut file = OpenOptions::new().read(true).share_mode(1).open(path).ok()?;
        let mut bytes = Vec::new();
        (&mut file).take(pin.payload_size as u64 + 1).read_to_end(&mut bytes).ok()?;
        hash_matches(&bytes, pin.payload_size, &pin.payload_sha256).then_some(file)
    }

    fn install(archive: &[u8], dir: &Path, pin: &Pin) -> Result<(), String> {
        if !hash_matches(archive, pin.size, &pin.sha256) { return Err(TOOL_FAILED.into()); }
        let mut zip = zip::ZipArchive::new(Cursor::new(archive)).map_err(|_| TOOL_FAILED)?;
        fs::create_dir_all(dir).map_err(|_| TOOL_FAILED)?;
        // Cache the official package's files unmodified. Publish the executable last.
        for name in ["readme.txt", "svcl.chm", pin.payload.as_str()] {
            let mut entry = zip.by_name(name).map_err(|_| TOOL_FAILED)?;
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).map_err(|_| TOOL_FAILED)?;
            if name == pin.payload && !hash_matches(&bytes, pin.payload_size, &pin.payload_sha256) {
                return Err(TOOL_FAILED.into());
            }
            let tmp = dir.join(format!("{name}.{}.tmp", std::process::id()));
            let destination = dir.join(name);
            let published = fs::write(&tmp, &bytes).and_then(|_| fs::rename(&tmp, &destination));
            if published.is_err() { let _ = fs::remove_file(&tmp); }
            published.map_err(|_| TOOL_FAILED)?;
        }
        Ok(())
    }

    async fn prepare() -> Result<(PathBuf, File), String> {
        let pin = pin()?;
        let dir = crate::paths::get().tools().join("spatial-audio").join(&pin.version);
        let path = dir.join(&pin.payload);
        if let Some(file) = verified_executable(&path, &pin) { return Ok((path, file)); }
        let client = reqwest::Client::builder().user_agent("Aster/0.1 (game launcher)")
            .timeout(Duration::from_secs(15)).build().map_err(|_| TOOL_FAILED)?;
        let mut response = client.get(&pin.url).send().await.and_then(reqwest::Response::error_for_status)
            .map_err(|_| TOOL_FAILED)?;
        let mut archive = Vec::with_capacity(pin.size);
        while let Some(chunk) = response.chunk().await.map_err(|_| TOOL_FAILED)? {
            if archive.len() + chunk.len() > pin.size { return Err(TOOL_FAILED.into()); }
            archive.extend_from_slice(&chunk);
        }
        tauri::async_runtime::spawn_blocking(move || {
            install(&archive, &dir, &pin)?;
            let file = verified_executable(&path, &pin).ok_or(TOOL_FAILED)?;
            Ok((path, file))
        }).await.map_err(|_| TOOL_FAILED)?
    }

    pub(super) async fn set(endpoint: String, expected: String, format: String) -> Result<SpatialAudio, String> {
        if !is_render_id(&endpoint) || !is_guid(&expected) || !is_guid(&format) { return Err(UNAVAILABLE.into()); }
        let mut pending = SET.clone().lock_owned().await;
        if let Some(command) = pending.as_mut() {
            if !matches!(command.child.try_wait(), Ok(Some(_))) { return Err(SET_FAILED.into()); }
            *pending = None;
        }
        let initial = {
            let (endpoint, expected, format) = (endpoint.clone(), expected.clone(), format.clone());
            tauri::async_runtime::spawn_blocking(move || {
                crate::audio_devices::with_spatial_output(&endpoint, |current| validate(current, &expected, &format))
            }).await.map_err(|_| SET_FAILED)??
        };
        if confirmed(&initial, &format) { return Ok(initial); }

        let (tool, pinned) = prepare().await?;
        tauri::async_runtime::spawn_blocking(move || {
            let mut child = crate::audio_devices::with_spatial_output(&endpoint, |current| {
                validate(current, &expected, &format)?;
                Command::new(&tool).current_dir(tool.parent().ok_or(TOOL_FAILED)?)
                    .args(["/SetSpatial", &endpoint, if format == OFF { "" } else { &format }])
                    .creation_flags(0x08000000) // CREATE_NO_WINDOW
                    .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
                    .spawn().map_err(|_| SET_FAILED.into())
            })?;
            let deadline = Instant::now() + Duration::from_secs(4);
            loop {
                match child.try_wait() {
                    Ok(Some(exit)) if exit.success() => break,
                    Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
                    Ok(Some(_)) => return Err(SET_FAILED.into()),
                    _ => {
                        let _ = child.kill();
                        // Keep the process and binary locked if exit could not be established.
                        if !matches!(child.try_wait(), Ok(Some(_))) {
                            *pending = Some(PendingCommand { child, _pinned: pinned });
                        }
                        return Err(SET_FAILED.into());
                    }
                }
            }
            for attempt in 0..15 {
                let current = crate::audio_devices::with_spatial_output(&endpoint, Ok)?;
                if confirmed(&current, &format) {
                    return Ok(current);
                }
                if attempt == 14 && current.selected == format { return Err(NOT_ACTIVE.into()); }
                if attempt < 14 { std::thread::sleep(Duration::from_millis(50)); }
            }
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

        #[test]
        fn tool_is_pinned() {
            let pin = pin().expect("SVCL pin");
            assert!(!pin.version.is_empty());
            assert_eq!(pin.url, "https://www.nirsoft.net/utils/svcl-x64.zip");
            assert_eq!(pin.payload, "svcl.exe");
            assert!(pin.size > 0 && pin.payload_size > 0);
            for hash in [pin.sha256, pin.payload_sha256] {
                assert!(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
            }
        }
    }
}
