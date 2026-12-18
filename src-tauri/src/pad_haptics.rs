//! Andrea, 14 Dec: «i feedback aptici … non sembrano aptici, sembrano vibrazioni normalissime», and «gli effetti
//! aptici ci vogliono solo ed esclusivamente sui controller DualSense collegati».
//!
//! A DualSense has no motors: it has two voice coils, and over USB Windows sees them as the third and fourth
//! channel of the pad's own audio output. A real haptic tap is a few milliseconds of a wave written there;
//! the «rumble» command is the pad imitating a motor with the same coils, which is why it felt like a plain
//! vibration. Over Bluetooth the same tap is sent as wave reports if the USB endpoint is unavailable.

#[cfg(windows)]
mod imp {
    use std::sync::Mutex;
    use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};
    use windows::core::GUID;
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{eRender, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, DEVICE_STATE_ACTIVE};
    use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};

    const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };
    static SENDER: OnceLock<Sender<u8>> = OnceLock::new();
    // Only failed opens permit SDL fallback, and only until either transport is due for a retry.
    // Unknown, busy and opening all mean "queue the tap". Never wait for device I/O on the input thread.
    const RETRY: Duration = Duration::from_secs(3);
    static MISSING: Mutex<Option<Instant>> = Mutex::new(None);

    fn missing(cache: &Mutex<Option<Instant>>) -> bool {
        cache.try_lock().is_ok_and(|at| at.is_some_and(|t| t.elapsed() < RETRY))
    }

    fn probe<T>(cache: &Mutex<Option<Instant>>, open: impl FnOnce() -> Option<T>) -> Option<T> {
        if missing(cache) { return None; }
        let device = open();
        if let Ok(mut at) = cache.lock() {
            *at = device.is_none().then(Instant::now);
        }
        device
    }

    struct Stream { client: IAudioClient, render: IAudioRenderClient, size: u32, channels: usize, rate: f32, float: bool }

    fn name(device: &IMMDevice) -> Option<String> {
        unsafe {
            let store = device.OpenPropertyStore(STGM_READ).ok()?;
            let mut property = store.GetValue(&FRIENDLY_NAME).ok()?;
            let text = PropVariantToStringAlloc(&property).ok().and_then(|value| {
                let text = value.to_string().ok();
                CoTaskMemFree(Some(value.0.cast()));
                text
            });
            let _ = PropVariantClear(&mut property);
            text
        }
    }

    /// The pad's output: named after the controller, with four channels (speaker left and right, then the coils).
    fn open() -> Option<Stream> {
        unsafe {
            let list: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let outputs = list.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).ok()?;
            for index in 0..outputs.GetCount().unwrap_or(0) {
                let Ok(device) = outputs.Item(index) else { continue };
                let label = name(&device).unwrap_or_default().to_lowercase();
                if !label.contains("wireless controller") && !label.contains("dualsense") { continue; }
                let Ok(client) = device.Activate::<IAudioClient>(CLSCTX_ALL, None) else { continue };
                let Ok(format) = client.GetMixFormat() else { continue };
                if format.is_null() { continue; }
                let (channels, rate, bits) = ((*format).nChannels as usize, (*format).nSamplesPerSec as f32, (*format).wBitsPerSample);
                let started = channels >= 4 && (bits == 32 || bits == 16)
                    && client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 400_000, 0, format, None).is_ok();
                CoTaskMemFree(Some(format.cast()));
                if !started { continue; }
                let (Ok(size), Ok(render)) = (client.GetBufferSize(), client.GetService::<IAudioRenderClient>()) else { continue };
                crate::log::info(&format!("pad haptics: DualSense audio output open ({channels} channels, {rate} Hz, {bits} bit)"));
                return Some(Stream { client, render, size, channels, rate, float: bits == 32 });
            }
            None
        }
    }

    /// One tap: (left coil, right coil, pitch in Hz, length in ms). A click is two or three waves that die at once.
    pub(super) fn shape(cue: u8) -> (f32, f32, f32, f32) {
        match cue {
            1 => (1.0, 0.0, 190.0, 14.0), 2 => (0.0, 1.0, 190.0, 14.0),
            3 => (0.55, 0.55, 210.0, 12.0), 4 => (0.8, 0.8, 170.0, 14.0),
            5 => (1.0, 0.15, 120.0, 24.0), 6 => (0.15, 1.0, 120.0, 24.0),
            // Andrea, 14 Dec: «prende solo i pulsanti di movimento, tutto il resto aptici zero». Select, back,
            // the edge of a list and every other button: both sides.
            7 => (1.0, 1.0, 150.0, 28.0), 8 => (0.9, 0.9, 110.0, 24.0), 9 => (1.0, 1.0, 80.0, 18.0),
            // What opens, closes, switches, succeeds or launches (11 to 17): both sides, full.
            11..=17 => (1.0, 1.0, 140.0, 32.0), _ => (0.7, 0.7, 190.0, 14.0),
        }
    }

    /// The tap's wave at this moment, from -1 to 1: full at the start, gone at the end.
    pub(super) fn sample(index: usize, frames: usize, rate: f32, pitch: f32) -> f32 {
        let fade = 1.0 - index as f32 / frames.max(1) as f32;
        (std::f32::consts::TAU * pitch * index as f32 / rate).sin() * fade * fade
    }

    impl Stream {
        fn play(&self, cue: u8, running: &mut bool) -> bool {
            let (left, right, pitch, length) = shape(cue);
            unsafe {
                let Ok(queued) = self.client.GetCurrentPadding() else { return false };
                let frames = ((self.rate * length / 1000.0) as u32).min(self.size.saturating_sub(queued));
                if frames == 0 { return true; }
                let Ok(buffer) = self.render.GetBuffer(frames) else { return false };
                for index in 0..frames as usize {
                    let wave = sample(index, frames as usize, self.rate, pitch);
                    for channel in 0..self.channels {
                        let value = match channel { 2 => wave * left, 3 => wave * right, _ => 0.0 };
                        let at = index * self.channels + channel;
                        if self.float { buffer.cast::<f32>().add(at).write_unaligned(value); }
                        else { buffer.cast::<i16>().add(at).write_unaligned((value * 32767.0) as i16); }
                    }
                }
                if self.render.ReleaseBuffer(frames, 0).is_err() { return false; }
                if !*running {
                    if self.client.Start().is_err() { return false; }
                    *running = true;
                }
                true
            }
        }
    }

    fn run(cues: Receiver<u8>) {
        unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
        let (mut stream, mut running) = (None::<Stream>, false);
        loop {
            match cues.recv_timeout(Duration::from_secs(3)) {
                Ok(cue) => {
                    if stream.is_none() {
                        stream = probe(&MISSING, open);
                    }
                    let Some(open_stream) = &stream else {
                        bluetooth::tap(cue);
                        continue;
                    };
                    if !open_stream.play(cue, &mut running) {
                        // The pad was unplugged, or its output changed.
                        crate::log::info("pad haptics: DualSense audio output lost");
                        (stream, running) = (None, false);
                    }
                }
                // Nothing for a while: the output is stopped, so Windows does not see Aster playing sound.
                Err(RecvTimeoutError::Timeout) => if running {
                    if let Some(open_stream) = &stream { unsafe { let _ = open_stream.client.Stop(); } }
                    running = false;
                },
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Andrea, 14 Dec, with the pad in his hand: «questo è l'effetto aptico che ci vuole». Over Bluetooth the
    /// pad has no audio output, but its coils take a wave all the same: output report 0x32 carries 32 stereo
    /// samples (signed 8 bit, 3000 Hz) every 10.67 ms, as the open-source SAxense does. The wave is the sound
    /// Aster's interface makes for that move, pushed far past full scale (he asked for more at every trial)
    /// and sent to the side the move names.
    pub(super) mod bluetooth {
        use super::*;
        use std::io::Write;
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::core::GUID;
        use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW};

        const HID: GUID = GUID { data1: 0x4d1e55b2, data2: 0xf16f, data3: 0x11cf, data4: [0x88, 0xcb, 0x00, 0x11, 0x11, 0x00, 0x00, 0x30] };
        /// How far past full scale the wave is pushed before it is cut at the pad's limit.
        pub(crate) const DRIVE: f32 = 9.0;
        const RATE: f32 = 3000.0;
        const FRAMES: usize = 32;
        /// What Windows asks for as the length of an output report of this pad over Bluetooth.
        const WRITE: usize = 547;
        static SENDER: OnceLock<Sender<u8>> = OnceLock::new();
        pub(super) static MISSING: Mutex<Option<Instant>> = Mutex::new(None);
        pub(crate) static MODE_GENERATION: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

        pub(crate) fn crc(bytes: &[u8]) -> u32 {
            let mut crc = !0u32;
            for byte in std::iter::once(&0xa2u8).chain(bytes) {
                crc ^= u32::from(*byte);
                for _ in 0..8 { crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 }; }
            }
            !crc
        }

        /// The Bluetooth HID path of a connected DualSense or DualSense Edge.
        fn path() -> Option<Vec<u16>> {
            let mut size = 0;
            if unsafe { CM_Get_Device_Interface_List_SizeW(&mut size, &HID, std::ptr::null(), 0) } != 0 || !(2..=1 << 20).contains(&size) { return None; }
            let mut paths = vec![0u16; size as usize];
            if unsafe { CM_Get_Device_Interface_ListW(&HID, std::ptr::null(), paths.as_mut_ptr(), size, 0) } != 0 { return None; }
            paths.split(|unit| *unit == 0).filter(|path| !path.is_empty()).find(|path| {
                let text = String::from_utf16_lossy(path).to_lowercase();
                text.contains("00001124-0000-1000-8000-00805f9b34fb") && text.contains("054c") && (text.contains("pid&0ce6") || text.contains("pid&0df2"))
            }).map(|path| path.iter().copied().collect())
        }

        fn open() -> Option<std::fs::File> {
            let path = String::from_utf16_lossy(&path()?);
            let mut pad = std::fs::OpenOptions::new().read(true).write(true).share_mode(3).open(path).ok()?;
            wave_mode(&mut pad).ok()?;
            crate::log::info("pad haptics: DualSense open over Bluetooth, taps go to its coils as a wave");
            Some(pad)
        }

        /// No rumble bits (they take the coils out of this mode); the motors' power is not reduced.
        fn wave_mode(pad: &mut impl Write) -> std::io::Result<()> {
            let mut state = [0u8; WRITE];
            (state[0], state[2], state[4]) = (0x31, 0x10, 0x40);
            let sum = crc(&state[..74]);
            state[74..78].copy_from_slice(&sum.to_le_bytes());
            pad.write_all(&state)
        }

        /// Reassert wave mode once before a new tap, never during idle packets.
        fn refresh_mode(pad: &mut impl Write, set_at: &mut u32) -> std::io::Result<()> {
            let generation = MODE_GENERATION.load(std::sync::atomic::Ordering::Acquire);
            if generation == *set_at { return Ok(()); }
            wave_mode(pad)?;
            *set_at = generation;
            Ok(())
        }

        #[test]
        fn returning_from_a_game_restores_wave_mode_once_on_the_next_tap() {
            let mut reports = Vec::<u8>::new();
            let mut current = MODE_GENERATION.load(std::sync::atomic::Ordering::Acquire);
            refresh_mode(&mut reports, &mut current).unwrap();
            assert!(reports.is_empty());
            crate::pad_haptics::invalidate_wave_mode();
            crate::pad_haptics::invalidate_wave_mode();
            refresh_mode(&mut reports, &mut current).unwrap();
            refresh_mode(&mut reports, &mut current).unwrap();
            assert_eq!(reports.len(), WRITE);
            assert_eq!(reports[0], 0x31);
        }

        fn tone(wave: &mut [f32], at: f32, pitch: f32, length: f32, gain: f32) {
            if pitch > 1400.0 { return; }
            let start = (at * RATE) as usize;
            for index in 0..(length * RATE) as usize {
                let Some(slot) = wave.get_mut(start + index) else { return };
                let time = index as f32 / RATE;
                let level = if time < 0.003 { time / 0.003 } else if time < 0.005 { 1.0 }
                    else { 0.0001f32.powf((time - 0.005) / (length - 0.005).max(0.001)) };
                *slot += (std::f32::consts::TAU * pitch * time).sin() * level * gain;
            }
        }

        fn pluck(wave: &mut [f32], at: f32, pitch: f32, length: f32, gain: f32) {
            tone(wave, at, pitch, length, gain);
            tone(wave, at, pitch * 2.0, length.min(0.035), gain * 0.16);
        }

        /// The tap as the pad takes it: left and right samples in turn, whole reports, cut at the pad's limit.
        /// A move sounds like the interface's «move», a tab change like its «tab» (sound.ts).
        pub(crate) fn wave(cue: u8) -> Vec<i8> {
            let (left, right, ..) = super::shape(cue);
            let mut mono = vec![0f32; (0.5 * RATE) as usize];
            const D: f32 = 293.665;
            match cue {
                5 | 6 => { pluck(&mut mono, 0.0, 329.628, 0.06, 0.054); pluck(&mut mono, 0.023, 440.0, 0.073, 0.027); }
                7 => { pluck(&mut mono, 0.0, D * 2.0, 0.099, 0.069); pluck(&mut mono, 0.031, 880.0, 0.114, 0.035); }
                8 => { pluck(&mut mono, 0.0, 440.0, 0.079, 0.062); pluck(&mut mono, 0.026, D, 0.092, 0.039); }
                9 => pluck(&mut mono, 0.0, D / 2.0, 0.064, 0.071),
                // The same notes as sound.ts: open, dropdownClose, navigationOpen, navigationClose, toggleOn, success, launch.
                11 => { pluck(&mut mono, 0.0, D, 0.115, 0.054); pluck(&mut mono, 0.032, 659.255, 0.15, 0.034); }
                12 => { pluck(&mut mono, 0.0, 659.255, 0.053, 0.041); pluck(&mut mono, 0.018, 440.0, 0.069, 0.045); }
                13 => { pluck(&mut mono, 0.0, D, 0.115, 0.056); pluck(&mut mono, 0.032, 440.0, 0.158, 0.04); pluck(&mut mono, 0.09, 659.255, 0.175, 0.025); }
                14 => { pluck(&mut mono, 0.0, 659.255, 0.079, 0.042); pluck(&mut mono, 0.035, D, 0.156, 0.056); }
                15 => { pluck(&mut mono, 0.0, 369.994, 0.057, 0.055); pluck(&mut mono, 0.018, 440.0, 0.074, 0.04); }
                16 => { pluck(&mut mono, 0.0, D * 2.0, 0.147, 0.065); pluck(&mut mono, 0.058, 739.989, 0.165, 0.048); pluck(&mut mono, 0.109, 880.0, 0.225, 0.047); }
                17 => { pluck(&mut mono, 0.0, D / 2.0, 0.22, 0.059); pluck(&mut mono, 0.078, 440.0, 0.23, 0.046); pluck(&mut mono, 0.153, 659.255, 0.30, 0.036); }
                _ => pluck(&mut mono, 0.0, 440.0, 0.039, 0.062),
            }
            let peak = mono.iter().fold(0f32, |peak, value| peak.max(value.abs())).max(f32::EPSILON);
            let used = mono.iter().rposition(|value| value.abs() > peak * 0.002).map_or(0, |last| last + 1).div_ceil(FRAMES) * FRAMES;
            mono[..used.min(mono.len())].iter().flat_map(|value| {
                let cut = (value / peak * DRIVE).clamp(-1.0, 1.0) * 127.0;
                [(cut * left).round() as i8, (cut * right).round() as i8]
            }).collect()
        }

        /// Andrea, 14 Dec, in Aster: «1 va, il secondo no, il terzo no, il quarto sì». Each tap was its own
        /// short burst of reports, and the pad drops a burst that starts just after another has ended. In the
        /// trial he approved the reports never stopped. So the stream stays open, silent, between the taps and
        /// for this long after the last one; a tap goes into the very next report.
        const KEEP: Duration = Duration::from_secs(20);

        fn run(cues: Receiver<u8>) {
            let (mut pad, mut sequence, mut count) = (None::<std::fs::File>, 0u8, 0u8);
            let mut mode_set_at = 0u32;
            loop {
                // Idle: nothing is sent until a tap is asked for.
                let Ok(mut cue) = cues.recv() else { return };
                while let Ok(newer) = cues.try_recv() { cue = newer; }
                if pad.is_none() {
                    let generation = MODE_GENERATION.load(std::sync::atomic::Ordering::Acquire);
                    pad = probe(&MISSING, open);
                    mode_set_at = generation;
                }
                let Some(device) = pad.as_mut() else { continue };
                if refresh_mode(device, &mut mode_set_at).is_err() {
                    crate::log::info("pad haptics: DualSense over Bluetooth lost");
                    pad = None;
                    continue;
                }
                let (mut samples, mut at) = (wave(cue), 0);
                let (started, mut sent, mut last) = (Instant::now(), 0u64, Instant::now());
                let lost = loop {
                    let mut report = [0u8; WRITE];
                    sequence = sequence.wrapping_add(1);
                    count = count.wrapping_add(1);
                    report[..13].copy_from_slice(&[0x32, (sequence & 15) << 4, 0x91, 0x07, 0xfe, 0, 0, 0, 0, 0xff, count, 0x92, 0x40]);
                    let block = &samples[at.min(samples.len())..(at + FRAMES * 2).min(samples.len())];
                    for (slot, value) in report[13..77].iter_mut().zip(block) { *slot = *value as u8; }
                    at += block.len();
                    let sum = crc(&report[..138]);
                    report[138..142].copy_from_slice(&sum.to_le_bytes());
                    if device.write_all(&report).is_err() { break true; }
                    sent += 1;
                    // The pad plays 32 samples in 10.67 ms: the next report leaves when that time has passed.
                    // A stall (the radio, the PC asleep) is not made up for with a run of late reports.
                    let mut due = started + Duration::from_micros(10_667 * sent);
                    if Instant::now() > due + Duration::from_millis(60) {
                        sent = (started.elapsed().as_micros() / 10_667) as u64;
                        due = Instant::now();
                    }
                    while Instant::now() < due {
                        if due - Instant::now() > Duration::from_millis(3) { std::thread::sleep(Duration::from_millis(1)); } else { std::thread::yield_now(); }
                    }
                    // A newer move replaces the tap being played, as the sound does.
                    let mut newer = None;
                    loop {
                        match cues.try_recv() {
                            Ok(cue) => newer = Some(cue),
                            Err(std::sync::mpsc::TryRecvError::Empty) => break,
                            Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                        }
                    }
                    if let Some(cue) = newer {
                        if refresh_mode(device, &mut mode_set_at).is_err() { break true; }
                        (samples, at, last) = (wave(cue), 0, Instant::now());
                    }
                    if at >= samples.len() && last.elapsed() >= KEEP { break false; }
                };
                if lost {
                    crate::log::info("pad haptics: DualSense over Bluetooth lost");
                    pad = None;
                }
            }
        }
        pub(super) fn tap(cue: u8) {
            let sender = SENDER.get_or_init(|| {
                let (sender, cues) = channel();
                std::thread::spawn(move || run(cues));
                sender
            });
            let _ = sender.send(cue);
        }
    }

    /// Return false only for a confirmed outage or a disconnected queue. Never send the same cue twice.
    pub(crate) fn tap(cue: u8) -> bool {
        if missing(&MISSING) && missing(&bluetooth::MISSING) { return false; }
        let sender = SENDER.get_or_init(|| {
            let (sender, cues) = channel();
            std::thread::spawn(move || run(cues));
            sender
        });
        sender.send(cue).is_ok()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_tap_starts_full_and_ends_silent_on_the_side_it_names() {
            let (left, right, pitch, length) = shape(1);
            assert!(left > 0.9 && right == 0.0 && length <= 20.0);
            let frames = (48_000.0 * length / 1000.0) as usize;
            let peak = (0..frames).map(|index| sample(index, frames, 48_000.0, pitch).abs()).fold(0.0, f32::max);
            assert!(peak > 0.7 && peak <= 1.0);
            assert!(sample(frames - 1, frames, 48_000.0, pitch).abs() < 0.01);
            assert!(shape(2).1 > 0.9 && shape(2).0 == 0.0);
        }

        #[test]
        fn a_bluetooth_tap_is_whole_reports_on_the_side_it_names_at_the_pad_s_limit() {
            let left = bluetooth::wave(1);
            assert!(!left.is_empty() && left.len() % 64 == 0);
            assert!(left.chunks(2).all(|pair| pair[1] == 0) && left.iter().any(|value| value.unsigned_abs() == 127));
            let right = bluetooth::wave(2);
            assert!(right.chunks(2).all(|pair| pair[0] == 0) && right.iter().any(|value| value.unsigned_abs() == 127));
            assert!(bluetooth::wave(5).len() > left.len());
            // The check value of the standard CRC-32 over «123456789» is 0xCBF43926; with the pad's 0xA2 in front it differs.
            assert_ne!(bluetooth::crc(b"123456789"), 0xcbf4_3926);
            assert_eq!(bluetooth::crc(&[]), 0xeada_2d49);
        }
    }
}

#[cfg(windows)]
pub(crate) use imp::tap;

/// A game or SDL output report may have changed the Bluetooth actuator mode.
#[cfg(windows)]
pub(crate) fn invalidate_wave_mode() { imp::bluetooth::MODE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel); }
