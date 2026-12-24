//! Decoded receiver audio levels for Aster's fullscreen visualizer.
use std::sync::{LazyLock, atomic::{AtomicU8, Ordering}};
use std::time::{Duration, Instant};

use serde::Serialize;
use symphonia_core::dsp::{complex::Complex, fft::Fft};

#[derive(Clone, Copy, Default, Serialize)]
pub struct PlaybackLevels {
    energy: f32,
    bass: f32,
    mid: f32,
    treble: f32,
}

impl PlaybackLevels {
    /// Levels measured elsewhere with the same bands (the page of Spotify's web player).
    pub fn measured(energy: f32, bass: f32, mid: f32, treble: f32) -> Self {
        let level = |value: f32| if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
        Self { energy: level(energy), bass: level(bass), mid: level(mid), treble: level(treble) }
    }
}

#[derive(Default)]
pub struct PlaybackMeter {
    requested: Option<Instant>,
    sampled: Option<(Instant, PlaybackLevels)>,
}

impl PlaybackMeter {
    pub fn read(&mut self) -> PlaybackLevels {
        self.requested = Some(Instant::now());
        self.sampled.filter(|(time, _)| time.elapsed() < Duration::from_millis(360))
            .map(|(_, levels)| levels).unwrap_or_default()
    }

    pub fn wanted(&self) -> bool {
        self.requested.is_some_and(|time| time.elapsed() < Duration::from_millis(450))
    }

    pub fn publish(&mut self, levels: PlaybackLevels) {
        self.sampled = Some((Instant::now(), levels));
    }

    pub fn clear(&mut self) {
        self.sampled = None;
    }
}

const FFT_SIZE: usize = 1024;
const SAMPLE_RATE: usize = 44_100;
static FFT: LazyLock<Fft> = LazyLock::new(|| Fft::new(FFT_SIZE));
static WINDOW: LazyLock<[f32; FFT_SIZE]> = LazyLock::new(|| std::array::from_fn(|i| {
    let theta = std::f32::consts::TAU * i as f32 / FFT_SIZE as f32;
    0.42 - 0.5 * theta.cos() + 0.08 * (2.0 * theta).cos()
}));

pub struct StereoBands {
    stereo: Box<[Complex; FFT_SIZE]>,
    smoothed: Box<[f32; FFT_SIZE / 2]>,
    ready: usize,
}

impl Default for StereoBands {
    fn default() -> Self {
        Self { stereo: Box::new([Complex::new(0.0, 0.0); FFT_SIZE]), smoothed: Box::new([0.0; FFT_SIZE / 2]), ready: 0 }
    }
}

impl StereoBands {
    pub fn clear(&mut self) {
        self.ready = 0;
        self.smoothed.fill(0.0);
    }

    pub fn add(&mut self, samples: &[f64]) -> Option<PlaybackLevels> {
        let mut measured = None;
        for frame in samples.chunks_exact(2) {
            let weight = WINDOW[self.ready];
            self.stereo[self.ready] = Complex::new(frame[0] as f32 * weight, frame[1] as f32 * weight);
            self.ready += 1;
            if self.ready == FFT_SIZE {
                self.ready = 0;
                measured = Some(self.measure());
            }
        }
        measured
    }

    fn measure(&mut self) -> PlaybackLevels {
        FFT.fft_inplace(self.stereo.as_mut_slice());
        for (i, smooth) in self.smoothed.iter_mut().enumerate().skip(1) {
            // One complex FFT carries both real channels. The two mirrored bins' combined
            // power retains the same level for centered and opposite-phase stereo signals.
            let forward = self.stereo[i];
            let backward = self.stereo[FFT_SIZE - i];
            let power = forward.re * forward.re + forward.im * forward.im + backward.re * backward.re + backward.im * backward.im;
            let amplitude = power.sqrt() * (0.5 / FFT_SIZE as f32);
            *smooth = 0.45 * *smooth + 0.55 * amplitude;
        }
        let band = |low: usize, high: usize| {
            let first = (low * FFT_SIZE).div_ceil(SAMPLE_RATE).max(1);
            let last = (high * FFT_SIZE).div_ceil(SAMPLE_RATE);
            let mut peak: f32 = 0.0;
            let mut squares = 0.0;
            for &amplitude in &self.smoothed[first..last] {
                // Match readMusicLevels: the analyser's default -100/-30 dB byte range.
                let level = ((20.0 * amplitude.log10() + 100.0) / 70.0).clamp(0.0, 1.0);
                peak = peak.max(level);
                squares += level * level;
            }
            0.56 * peak + 0.44 * (squares / (last - first) as f32).sqrt()
        };
        let (bass, mid, treble) = (band(30, 250), band(250, 2800), band(2800, 10000));
        let energy = (0.64 * bass.max(mid).max(treble)).max(0.42 * bass + 0.4 * mid + 0.18 * treble);
        PlaybackLevels { energy, bass, mid, treble }
    }
}

/// Surround upmix requested in Settings → Music: 0 = stereo, 6 = 5.1, 8 = 7.1.
/// It mirrors the local player's Web Audio mix (`stereoSurround` in themeMix.ts).
static UPMIX_CHANNELS: AtomicU8 = AtomicU8::new(8);

pub fn configure_upmix(app_mix: Option<bool>, mix_channels: Option<u64>) {
    let channels = if app_mix == Some(false) { 0 } else if mix_channels == Some(6) { 6 } else { 8 };
    UPMIX_CHANNELS.store(channels, Ordering::Release);
}

/// The surround mix asked for in Settings: 0 = stereo, 6 = 5.1, 8 = 7.1.
pub fn upmix_wanted() -> u8 { UPMIX_CHANNELS.load(Ordering::Acquire) }

/// Speaker layout that a stereo Spotify packet is written in for an output with
/// `device` channels. Windows orders 5.1/7.1 as FL FR FC LFE (B/S)L (B/S)R [SL SR].
pub fn upmix_layout(device: u16) -> u16 {
    let wanted = UPMIX_CHANNELS.load(Ordering::Acquire);
    match (wanted, device) {
        (0, _) | (_, 0..=5) => 2,
        (6, _) | (_, 6..=7) => 6,
        _ => 8,
    }
}

/// Stereo → surround, same weights as the local player: centre .5L+.5R,
/// LFE low-passed at 112 Hz from .35L+.35R, rear/side copies of L and R.
/// Andrea, 10 Dec: the centre, rear and side copies are high-passed at the same 112 Hz, so the bass
/// goes to the subwoofer and the front pair only, not onto every speaker.
#[derive(Default)]
pub struct Upmix {
    lfe: f32,
    low_left: f32,
    low_right: f32,
}

impl Upmix {
    pub fn render(&mut self, stereo: &[f64], layout: u16, device: u16) -> Vec<f32> {
        if layout < 6 { return stereo.iter().map(|sample| *sample as f32).collect(); }
        // One-pole low-pass at 112 Hz for 44.1 kHz audio.
        const LFE_STEP: f32 = 0.015833;
        let width = usize::from(device.max(layout));
        let mut output = Vec::with_capacity(stereo.len() / 2 * width);
        for frame in stereo.chunks_exact(2) {
            let (left, right) = (frame[0] as f32, frame[1] as f32);
            self.lfe += ((left + right) * 0.35 - self.lfe) * LFE_STEP;
            self.low_left += (left - self.low_left) * LFE_STEP;
            self.low_right += (right - self.low_right) * LFE_STEP;
            let (high_left, high_right) = (left - self.low_left, right - self.low_right);
            let surround = if layout == 6 { 0.9 } else { 0.75 };
            let start = output.len();
            output.extend_from_slice(&[left, right, (high_left + high_right) * 0.5, self.lfe, high_left * surround, high_right * surround]);
            if layout == 8 { output.extend_from_slice(&[high_left * 0.9, high_right * 0.9]); }
            output.resize(start + width, 0.0);
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upmix_follows_the_local_player_layout() {
        configure_upmix(None, Some(8));
        assert_eq!(upmix_layout(2), 2);
        assert_eq!(upmix_layout(6), 6);
        assert_eq!(upmix_layout(8), 8);
        let out = Upmix::default().render(&[0.5, -0.5, 0.5, -0.5], 8, 8);
        assert_eq!(out.len(), 16);
        assert_eq!(&out[..3], &[0.5, -0.5, 0.0]);
        let high = 0.5 - 0.5 * 0.015833;
        assert!((out[4] - high * 0.75).abs() < 1e-6 && (out[6] - high * 0.9).abs() < 1e-6);
        // Bass stays on the front pair and the subwoofer: the centre, rear and side copies are high-passed.
        let mut bass = Upmix::default();
        let steady = bass.render(&[0.4; 2 * 2000], 8, 8);
        let last = &steady[steady.len() - 8..];
        assert_eq!(&last[..2], &[0.4, 0.4]);
        assert!(last[2].abs() < 1e-3 && last[4..].iter().all(|sample| sample.abs() < 1e-3));
        assert!((last[3] - 0.28).abs() < 1e-3);
        configure_upmix(None, Some(6));
        assert_eq!(upmix_layout(8), 6);
        let wide = Upmix::default().render(&[0.2, 0.2], 6, 8);
        assert_eq!(wide.len(), 8);
        assert_eq!(&wide[6..], &[0.0, 0.0]);
        configure_upmix(Some(false), Some(8));
        assert_eq!(upmix_layout(8), 2);
        assert_eq!(Upmix::default().render(&[0.1, 0.2], 2, 8), vec![0.1, 0.2]);
        configure_upmix(None, None);
    }

    #[test]
    fn differentiates_real_bands_and_preserves_antiphase_stereo() {
        let measure = |hz: f64| {
            let samples: Vec<_> = (0..4096).flat_map(|frame| {
                let value = (std::f64::consts::TAU * hz * frame as f64 / 44_100.0).sin() * 0.3;
                [value, -value]
            }).collect();
            StereoBands::default().add(&samples).unwrap()
        };
        let bass = measure(85.0);
        let mids = measure(1050.0);
        let highs = measure(8800.0);
        assert!(bass.energy > 0.4 && bass.bass > bass.mid * 2.0 && bass.bass > bass.treble * 6.0);
        assert!(mids.mid > mids.bass * 2.0 && mids.mid > mids.treble * 2.0);
        assert!(highs.treble > highs.mid * 2.0 && highs.treble > highs.bass * 6.0);
        let quiet = StereoBands::default().add(&[0.0; 4096]).unwrap();
        assert_eq!(quiet.energy, 0.0);
    }
}
