//! Process-filtered render audio for providers whose PCM Aster does not decode itself.
//! The WASAPI virtual endpoint follows the process across output devices. No physical capture
//! or desktop mix endpoint is opened and PCM packets are discarded after metering.
use crate::spotify_pcm::{PlaybackLevels, PlaybackMeter, StereoBands};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tauri::AppHandle;
use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat};

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Provider { SpotifyDesktop, YoutubeMusic }

#[derive(Default)]
struct Monitor {
    meter: PlaybackMeter,
    running: bool,
}
static SPOTIFY: LazyLock<Mutex<Monitor>> = LazyLock::new(Default::default);
impl Provider {
    pub(crate) fn target(self, _app: &AppHandle) -> Option<u32> {
        match self {
            Self::SpotifyDesktop => spotify_process(),
            Self::YoutubeMusic => None,
        }
    }
}

fn spotify_process() -> Option<u32> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    let session = |pid| {
        let mut value = 0;
        (unsafe { ProcessIdToSessionId(pid, &mut value) } != 0).then_some(value)
    };
    let desktop_session = session(std::process::id())?;
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let is_spotify = |process: &sysinfo::Process| process.name().eq_ignore_ascii_case("spotify.exe");
    let mut roots = system.processes().values().filter(|p| is_spotify(p)
        && session(p.pid().as_u32()) == Some(desktop_session)
        && !p.parent().and_then(|parent| system.process(parent)).is_some_and(is_spotify));
    let first = roots.next()?.pid().as_u32();
    // If two unrelated clients own the same session, guessing might meter the other instance.
    roots.next().is_none().then_some(first)
}

#[tauri::command]
pub(crate) fn provider_visual_levels(app: AppHandle, provider: Provider) -> PlaybackLevels {
    if matches!(provider, Provider::YoutubeMusic) {
        return crate::youtube_music::playback_levels(&app);
    }
    let mut monitor = SPOTIFY.lock().unwrap();
    let levels = monitor.meter.read();
    if !monitor.running {
        monitor.running = std::thread::Builder::new().name("provider-visual-levels".into())
            .spawn(move || run(app, provider)).is_ok();
    }
    levels
}

fn run(app: AppHandle, provider: Provider) {
    let monitor = &SPOTIFY;
    let initialized = wasapi::initialize_mta().is_ok();
    loop {
        {
            let mut state = monitor.lock().unwrap();
            if !initialized || !state.meter.wanted() {
                state.running = false;
                state.meter.clear();
                break;
            }
        }
        if let Some(pid) = provider.target(&app) {
            let mut next_check = Instant::now() + Duration::from_secs(2);
            let captured = capture(pid, || {
                if !monitor.lock().unwrap().meter.wanted() { return false; }
                if Instant::now() < next_check { return true; }
                next_check = Instant::now() + Duration::from_secs(2);
                provider.target(&app) == Some(pid)
            }, |levels| monitor.lock().unwrap().meter.publish(levels));
            monitor.lock().unwrap().meter.clear();
            if captured.is_ok() { continue; }
        }
        // Unsupported or restarted audio services and not-yet-created player processes are retried
        // only while the visualizer keeps asking for samples.
        std::thread::sleep(Duration::from_millis(650));
    }
    if initialized { wasapi::deinitialize(); }
}

fn packet(bands: &mut StereoBands, bytes: &[u8], samples: &mut Vec<f64>, silent: bool) -> Option<PlaybackLevels> {
    if silent {
        bands.clear();
        return Some(PlaybackLevels::default());
    }
    samples.clear();
    samples.extend(bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap()) as f64));
    bands.add(samples)
}

fn capture(pid: u32, mut wanted: impl FnMut() -> bool, mut publish: impl FnMut(PlaybackLevels)) -> Result<(), wasapi::WasapiError> {
    let format = WaveFormat::new(32, 32, SampleType::Float, 44_100, 2, None);
    let mut client = AudioClient::new_application_loopback_client(pid, true)?;
    client.initialize_client(&format, Direction::Capture, StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 }, None)?;
    let event = client.set_get_eventhandle()?;
    let reader = client.get_audiocaptureclient()?;
    let mut bytes = Vec::new();
    let mut samples = Vec::new();
    let mut bands = StereoBands::default();
    client.start_stream()?;
    while wanted() {
        // Timeouts also wake the worker when the targeted app is silent.
        let _ = event.wait_for_event(65);
        while let Some(frames) = reader.get_next_packet_size()?.filter(|&n| n > 0) {
            bytes.resize(frames as usize * 8, 0);
            let (actual, flags) = reader.read_from_device(&mut bytes)?;
            if actual == 0 { break; }
            if flags.flags.data_discontinuity { bands.clear(); }
            if let Some(levels) = packet(&mut bands, &bytes[..actual as usize * 8], &mut samples, flags.flags.silent) {
                publish(levels);
            }
        }
    }
    client.stop_stream()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_pcm_distinguishes_tones_and_silence() {
        let read = |hz: f32| {
            let pcm: Vec<_> = (0..4096).flat_map(|i| {
                let value = (i as f32 * std::f32::consts::TAU * hz / 44_100.0).sin() * 0.3;
                [value, -value].into_iter().flat_map(f32::to_le_bytes)
            }).collect();
            let mut bands = StereoBands::default();
            let mut samples = Vec::new();
            let tones = serde_json::to_value(packet(&mut bands, &pcm, &mut samples, false).unwrap()).unwrap();
            let silence = serde_json::to_value(packet(&mut bands, &pcm, &mut samples, true).unwrap()).unwrap();
            assert!(silence.as_object().unwrap().values().all(|f| f.as_f64() == Some(0.0)));
            tones
        };
        for (hz, dominant) in [(85.0, "bass"), (1050.0, "mid"), (8800.0, "treble")] {
            let levels = read(hz);
            for band in ["bass", "mid", "treble"].into_iter().filter(|b| *b != dominant) {
                assert!(levels[dominant].as_f64().unwrap() > levels[band].as_f64().unwrap());
            }
        }
    }

    #[test]
    #[ignore = "requires Windows process-loopback support and a silent test process"]
    fn process_loopback_of_silent_process_opens_and_reads_quietly() {
        wasapi::initialize_mta().ok().unwrap();
        let start = Instant::now();
        let result = capture(std::process::id(), || start.elapsed() < Duration::from_millis(550), |sample| {
            assert!(serde_json::to_value(sample).unwrap().as_object().unwrap().values().all(|v| v.as_f64() == Some(0.0)));
        });
        wasapi::deinitialize();
        result.unwrap();
    }
}
