//! Equalization of the decoded stereo signal, before the meter and surround mix.
use std::sync::Mutex;

const FREQUENCIES: [f64; 9] = [63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 12000.0];
const BANDS: usize = FREQUENCIES.len();
const Q: f64 = 1.4;
const SAMPLE_RATE: u32 = librespot::playback::SAMPLE_RATE;
const FADE_FRAMES: usize = (SAMPLE_RATE * 30 / 1000) as usize;
const FLAT: [i8; BANDS] = [0; BANDS];
static GAINS: Mutex<[i8; BANDS]> = Mutex::new(FLAT);

fn normalized(gains: &[i64]) -> [i8; BANDS] {
    let bounded = |gain: i64| gain.clamp(-12, 12) as i8;
    match gains.len() {
        BANDS => std::array::from_fn(|band| bounded(gains[band])),
        8 => {
            // R157 stored the 12 kHz band immediately after 4 kHz.
            let mut curve = FLAT;
            for (output, &input) in curve[..7].iter_mut().zip(gains) {
                *output = bounded(input);
            }
            curve[8] = bounded(gains[7]);
            curve
        }
        _ => FLAT,
    }
}

pub(crate) fn configure(enabled: bool, gains: &[i64]) {
    let gains = if enabled { normalized(gains) } else { FLAT };
    *GAINS.lock().unwrap() = gains;
}

/// The curve in use, in dB for each band: all zero when the equalizer is off.
pub(crate) fn gains() -> [i8; BANDS] { *GAINS.lock().unwrap() }

#[derive(Clone, Copy)]
struct PeakingFilter {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    delay: [[f64; 2]; 2],
}

impl PeakingFilter {
    fn new(frequency: f64, gain: i8) -> Self {
        // W3C Audio EQ Cookbook peaking filter, normalized by a0.
        let amplitude = 10_f64.powf(f64::from(gain) / 40.0);
        let (sin, cos) = (std::f64::consts::TAU * frequency / f64::from(SAMPLE_RATE)).sin_cos();
        let alpha = sin / (2.0 * Q);
        let a0 = 1.0 + alpha / amplitude;
        Self {
            b0: (1.0 + alpha * amplitude) / a0,
            b1: -2.0 * cos / a0,
            b2: (1.0 - alpha * amplitude) / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha / amplitude) / a0,
            delay: [[0.0; 2]; 2],
        }
    }

    fn process(&mut self, frame: &mut [f64; 2]) {
        for (sample, delay) in frame.iter_mut().zip(&mut self.delay) {
            let input = *sample;
            let output = self.b0 * input + delay[0];
            delay[0] = self.b1 * input - self.a1 * output + delay[1];
            delay[1] = self.b2 * input - self.a2 * output;
            *sample = output;
        }
    }
}

struct FilterChain {
    gains: [i8; BANDS],
    filters: [Option<PeakingFilter>; BANDS],
    headroom: f64,
}

impl FilterChain {
    fn new(gains: [i8; BANDS], previous: Option<&Self>) -> Self {
        let maximum_boost = gains.iter().copied().max().unwrap_or(0).max(0);
        Self {
            gains,
            filters: std::array::from_fn(|band| {
                if let Some(old) = previous.filter(|old| old.gains[band] == gains[band]) {
                    return old.filters[band];
                }
                (gains[band] != 0).then(|| PeakingFilter::new(FREQUENCIES[band], gains[band]))
            }),
            headroom: 10_f64.powf(-f64::from(maximum_boost) / 20.0),
        }
    }

    fn process(&mut self, mut frame: [f64; 2]) -> [f64; 2] {
        for filter in self.filters.iter_mut().flatten() {
            filter.process(&mut frame);
        }
        frame.map(|sample| sample * self.headroom)
    }
}

struct Transition {
    next: FilterChain,
    frames: usize,
}

#[derive(Default)]
pub(crate) struct SpotifyEqualizer {
    active: Option<FilterChain>,
    transition: Option<Transition>,
    output: Vec<f64>,
}

impl SpotifyEqualizer {
    pub(crate) fn reset(&mut self) {
        self.active = None;
        self.transition = None;
    }

    pub(crate) fn render<'a>(&'a mut self, samples: &'a [f64]) -> &'a [f64] {
        // Read settings at the packet boundary. Playback never waits for a settings write.
        let gains = match GAINS.try_lock() {
            Ok(gains) => *gains,
            Err(_) => self.transition.as_ref().map(|fade| fade.next.gains)
                .or_else(|| self.active.as_ref().map(|chain| chain.gains)).unwrap_or(FLAT),
        };
        self.render_gains(samples, gains)
    }

    fn render_gains<'a>(&'a mut self, samples: &'a [f64], gains: [i8; BANDS]) -> &'a [f64] {
        let active = self.active.get_or_insert_with(|| FilterChain::new(gains, None));
        if self.transition.is_none() {
            if active.gains != gains {
                self.transition = Some(Transition { next: FilterChain::new(gains, Some(active)), frames: 0 });
            } else if gains == FLAT {
                return samples;
            }
        }

        self.output.clear();
        self.output.reserve(samples.len());
        let stereo = samples.chunks_exact(2);
        for frame in stereo.clone() {
            let input = [frame[0], frame[1]];
            let mut output = active.process(input);
            if let Some(fade) = &mut self.transition {
                let next = fade.next.process(input);
                // Include both endpoints so a packet boundary never jumps between filters.
                let mix = fade.frames as f64 / (FADE_FRAMES - 1) as f64;
                for (sample, next) in output.iter_mut().zip(next) {
                    *sample += mix * (next - *sample);
                }
                fade.frames += 1;
                if fade.frames == FADE_FRAMES {
                    *active = self.transition.take().unwrap().next;
                    // Coalesce changes that arrived during the ramp to the newest setting.
                    if active.gains != gains {
                        self.transition = Some(Transition { next: FilterChain::new(gains, Some(active)), frames: 0 });
                    }
                }
            }
            self.output.extend_from_slice(&output);
        }
        self.output.extend_from_slice(stereo.remainder());
        &self.output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frequency: f64) -> Vec<f64> {
        (0..SAMPLE_RATE).flat_map(|frame| {
            let phase = std::f64::consts::TAU * frequency * f64::from(frame) / f64::from(SAMPLE_RATE);
            [0.12 * phase.sin(), 0.0]
        }).collect()
    }

    fn level_db(output: &[f64], input: &[f64]) -> f64 {
        let start = output.len() / 2;
        let energy = |data: &[f64]| data[start..].iter().step_by(2).map(|x| x * x).sum::<f64>();
        10.0 * (energy(output) / energy(input)).log10()
    }

    #[test]
    fn all_bands_reach_their_gains_and_keep_channels_separate() {
        for (band, frequency) in FREQUENCIES.into_iter().enumerate() {
            let input = tone(frequency);
            for gain in [-9, 9] {
                let mut gains = FLAT;
                gains[band] = gain;
                let mut eq = SpotifyEqualizer::default();
                let output = eq.render_gains(&input, gains);
                let expected = f64::from(gain.min(0)); // positive gain is offset by headroom here
                assert!((level_db(output, &input) - expected).abs() < 0.08, "{frequency} Hz at {gain} dB");
                assert!(output.iter().skip(1).step_by(2).all(|&sample| sample == 0.0));
            }
        }

        let input = tone(100.0);
        let mut gains = FLAT;
        gains[4] = 9;
        let mut eq = SpotifyEqualizer::default();
        let output = eq.render_gains(&input, gains);
        assert!((level_db(output, &input) + 9.0).abs() < 0.08); // away from the boost, keep the headroom
    }

    #[test]
    fn disabled_and_flat_reuse_original_samples() {
        let samples = [-0.0, 0.1, 0.2, -0.3];
        let mut eq = SpotifyEqualizer::default();
        configure(false, &[12; BANDS]);
        assert_eq!(eq.render(&samples).as_ptr(), samples.as_ptr());
        configure(true, &[0; BANDS]);
        assert_eq!(eq.render(&samples).as_ptr(), samples.as_ptr());
        configure(true, &[i64::MAX, i64::MIN, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(*GAINS.lock().unwrap(), [12, -12, 0, 0, 0, 0, 0, 0, 0]);
        configure(false, &[0; BANDS]);
    }

    #[test]
    fn legacy_curve_keeps_twelve_khz_and_adds_eight_khz_at_zero() {
        assert_eq!(normalized(&[1, 2, 3, 4, 5, 6, 7, -9]), [1, 2, 3, 4, 5, 6, 7, 0, -9]);
        assert_eq!(normalized(&[1, 2, 3, 4, 5, 6, 7, 8, -9]), [1, 2, 3, 4, 5, 6, 7, 8, -9]);
        assert_eq!(normalized(&[12; 7]), FLAT);
    }

    #[test]
    fn live_changes_crossfade_and_return_to_bypass_after_thirty_ms() {
        let mut eq = SpotifyEqualizer::default();
        let steady = vec![0.2; 3000 * 2];
        let gains = [12, 0, 0, 0, 0, 0, 0, 0, 0];
        eq.render_gains(&steady, gains);
        let next_without_change = FilterChain::new(gains, eq.active.as_ref()).process([0.2; 2]);
        let first = eq.render_gains(&steady[..2], FLAT);
        assert_eq!(first, &next_without_change);
        let remaining = eq.render_gains(&steady[..(FADE_FRAMES - 1) * 2], FLAT);
        assert!((remaining[remaining.len() - 2] - 0.2).abs() < 1e-12);
        for frames in remaining.windows(4).step_by(2) {
            assert!((frames[2] - frames[0]).abs() < 0.001);
        }
        assert_eq!(eq.render_gains(&steady, FLAT).as_ptr(), steady.as_ptr());

        eq.render_gains(&steady[..2], gains);
        let latest = [-12, 12, 0, 0, 0, 0, 0, 0, 0];
        let output = eq.render_gains(&steady, latest);
        assert!(output.iter().all(|sample| sample.is_finite() && sample.abs() < 0.3));
        assert!(eq.transition.is_none());
        assert_eq!(eq.active.as_ref().unwrap().gains, latest);
        eq.reset();
        assert_eq!(eq.render_gains(&steady, FLAT).as_ptr(), steady.as_ptr());
    }
}
