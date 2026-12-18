//! How a downloaded soundbite is normalized and upmixed before it is saved.
//!
//! Soundbites play through a plain `<audio>` element during the Launch Curtain,
//! outside the WebAudio mixer used by game themes, so the "Volume
//! normalization" and "Surround audio (upmix)" choices are applied once, while
//! the soundbite is downloaded. The numbers below mirror `src/themeMix.ts`, so
//! a processed soundbite sounds like a theme played with the same options.
use serde::Deserialize;

/// The game theme options in effect when the download started.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SoundbiteMix {
    #[serde(default)]
    pub normalize: bool,
    /// Output speakers found by the theme mixer: 0 (no upmix), 6 (5.1) or 8 (7.1).
    #[serde(default)]
    pub channels: u8,
}

impl SoundbiteMix {
    pub fn surround(self) -> Option<u8> {
        matches!(self.channels, 6 | 8).then_some(self.channels)
    }

    pub fn active(self) -> bool {
        self.normalize || self.surround().is_some()
    }
}

/// What the first FFmpeg pass learned about the source.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Probe {
    pub channels: Option<u32>,
    pub mean_db: Option<f64>,
    pub max_db: Option<f64>,
}

fn decibels(line: &str, label: &str) -> Option<f64> {
    let value = line.split_once(label)?.1.trim();
    value.strip_suffix("dB")?.trim().parse::<f64>().ok().filter(|db| db.is_finite())
}

fn layout_channels(token: &str) -> Option<u32> {
    let token = token.trim();
    if let Some(count) = token.strip_suffix(" channels") {
        return count.trim().parse().ok();
    }
    match token.split('(').next().unwrap_or(token) {
        "mono" => Some(1),
        "stereo" | "downmix" => Some(2),
        "2.1" | "3.0" => Some(3),
        "quad" | "4.0" | "3.1" => Some(4),
        "4.1" | "5.0" => Some(5),
        "5.1" | "6.0" | "hexagonal" => Some(6),
        "6.1" | "7.0" => Some(7),
        "7.1" | "octagonal" => Some(8),
        _ => None,
    }
}

/// Reads FFmpeg's `-af volumedetect` output (log level `info`).
pub(crate) fn parse_probe(log: &str) -> Probe {
    let mut probe = Probe::default();
    for line in log.lines() {
        if probe.channels.is_none() {
            if let Some((_, stream)) = line.split_once("Audio:") {
                probe.channels = stream.split(", ").skip(1).find_map(layout_channels);
            }
        }
        if let Some(value) = decibels(line, "mean_volume:") { probe.mean_db = Some(value); }
        if let Some(value) = decibels(line, "max_volume:") { probe.max_db = Some(value); }
    }
    probe
}

/// The same gain the theme mixer computes from RMS and peak (`analyse` in themeMix.ts).
pub(crate) fn normalization_gain(mean_db: Option<f64>, max_db: Option<f64>) -> f64 {
    let Some(mean_db) = mean_db else { return 1.0 };
    let rms = 10f64.powf(mean_db / 20.0);
    if rms <= 0.001 { return 1.0; }
    let peak = max_db.map_or(1.0, |db| 10f64.powf(db / 20.0)).max(0.001);
    (0.12 / rms).min(3.2).min(0.83 / peak).max(0.15)
}

/// `stereoSurround` from themeMix.ts as an FFmpeg `pan` + LFE low-pass.
fn upmix(channels: u8, mono: bool) -> String {
    // WebAudio feeds a mono source to both sides of the stereo input; do the same.
    let mut pan = String::from(if mono { "pan=stereo|FL=c0|FR=c0," } else { "" });
    pan.push_str(if channels == 8 { "pan=7.1" } else { "pan=5.1" });
    pan.push_str("|FL=c0|FR=c1|FC=0.5*c0+0.5*c1|LFE=0.35*c0+0.35*c1");
    pan.push_str(if channels == 8 { "|BL=0.75*c0|BR=0.75*c1|SL=0.9*c0|SR=0.9*c1" } else { "|BL=0.9*c0|BR=0.9*c1" });
    pan + ",lowpass=f=112:c=LFE"
}

/// The FFmpeg filter that applies `mix` to this source, or `None` when the file
/// can be kept exactly as downloaded.
pub(crate) fn filter_chain(mix: SoundbiteMix, probe: &Probe) -> Option<String> {
    let mut filters = Vec::new();
    if mix.normalize {
        let gain = normalization_gain(probe.mean_db, probe.max_db);
        if (gain - 1.0).abs() >= 0.01 { filters.push(format!("volume={gain:.4}")); }
    }
    // Like the theme mixer, only mono and stereo sources are expanded.
    if let (Some(channels), Some(source @ (1 | 2))) = (mix.surround(), probe.channels) {
        filters.push(upmix(channels, source == 1));
    }
    (!filters.is_empty()).then(|| filters.join(","))
}

/// Demuxers accepted for iiDB audio (same family as `curtain_sound::AUDIO_EXTENSIONS`).
pub(crate) const FORMATS: &str = "wav,ogg,mp3,flac,aac,mov,mp4,m4a,3gp,3g2,mj2,matroska,webm";

pub(crate) fn probe_args(input: &str) -> Vec<String> {
    ["-nostdin", "-hide_banner", "-loglevel", "info", "-format_whitelist", FORMATS, "-i", input,
        "-map", "0:a:0", "-af", "volumedetect", "-f", "null", "-"]
        .into_iter().map(str::to_owned).collect()
}

pub(crate) fn encode_args(input: &str, output: &str, filter: &str) -> Vec<String> {
    ["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-format_whitelist", FORMATS, "-i", input,
        "-map", "0:a:0", "-vn", "-map_metadata", "-1", "-af", filter,
        "-c:a", "flac", "-sample_fmt", "s16", output]
        .into_iter().map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEREO: &str = "Input #0, wav, from 'source.wav':\n  Duration: 00:00:04.00, bitrate: 1411 kb/s\n  Stream #0:0: Audio: pcm_s16le ([1][0][0][0] / 0x0001), 44100 Hz, stereo, s16, 1411 kb/s\nStream mapping:\nOutput #0, null, to 'pipe:':\n  Stream #0:0: Audio: pcm_s16le, 44100 Hz, mono, s16\n[Parsed_volumedetect_0 @ 0x1] n_samples: 352800\n[Parsed_volumedetect_0 @ 0x1] mean_volume: -30.0 dB\n[Parsed_volumedetect_0 @ 0x1] max_volume: -12.5 dB\n";

    #[test]
    fn reads_the_source_layout_and_levels() {
        assert_eq!(parse_probe(STEREO), Probe { channels: Some(2), mean_db: Some(-30.0), max_db: Some(-12.5) });
        let aac = "  Stream #0:0[0x1](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, 5.1(side), fltp, 384 kb/s (default)";
        assert_eq!(parse_probe(aac).channels, Some(6));
        assert_eq!(parse_probe("Stream #0:0: Audio: opus, 48000 Hz, mono, fltp").channels, Some(1));
        assert_eq!(parse_probe("Stream #0:0: Audio: flac, 48000 Hz, 3 channels, s16").channels, Some(3));
        assert_eq!(parse_probe("mean_volume: -inf dB").mean_db, None);
    }

    #[test]
    fn gain_matches_the_theme_mixer() {
        // RMS 0.0316 (-30 dB) wants x3.79, capped at 3.2; peak -12.5 dB allows x3.5.
        assert!((normalization_gain(Some(-30.0), Some(-12.5)) - 3.2).abs() < 1e-9);
        // A loud clip is lowered towards RMS 0.12 but never under x0.15.
        let loud = normalization_gain(Some(-6.0), Some(0.0));
        assert!((loud - 0.12 / 10f64.powf(-6.0 / 20.0)).abs() < 1e-9);
        assert_eq!(normalization_gain(Some(0.0), Some(0.0)), 0.15);
        // The peak limit wins over the RMS target.
        assert!((normalization_gain(Some(-24.0), Some(-1.0)) - 0.83 / 10f64.powf(-1.0 / 20.0)).abs() < 1e-9);
        // Silence and missing analysis keep the original level.
        assert_eq!(normalization_gain(Some(-80.0), Some(-60.0)), 1.0);
        assert_eq!(normalization_gain(None, None), 1.0);
    }

    #[test]
    fn builds_only_the_processing_that_is_enabled() {
        let probe = parse_probe(STEREO);
        let none = SoundbiteMix { normalize: false, channels: 0 };
        assert!(!none.active());
        assert_eq!(filter_chain(none, &probe), None);
        assert_eq!(filter_chain(SoundbiteMix { normalize: true, channels: 0 }, &probe).as_deref(), Some("volume=3.2000"));
        let five = filter_chain(SoundbiteMix { normalize: false, channels: 6 }, &probe).unwrap();
        assert_eq!(five, "pan=5.1|FL=c0|FR=c1|FC=0.5*c0+0.5*c1|LFE=0.35*c0+0.35*c1|BL=0.9*c0|BR=0.9*c1,lowpass=f=112:c=LFE");
        let seven = filter_chain(SoundbiteMix { normalize: true, channels: 8 }, &probe).unwrap();
        assert!(seven.starts_with("volume=3.2000,pan=7.1|"));
        assert!(seven.contains("|BL=0.75*c0|BR=0.75*c1|SL=0.9*c0|SR=0.9*c1,"));
        // Unknown speaker counts never upmix.
        assert_eq!(filter_chain(SoundbiteMix { normalize: false, channels: 4 }, &probe), None);
    }

    #[test]
    fn expands_mono_and_leaves_multichannel_sources_alone() {
        let mono = Probe { channels: Some(1), ..Probe::default() };
        assert!(filter_chain(SoundbiteMix { normalize: false, channels: 6 }, &mono).unwrap().starts_with("pan=stereo|FL=c0|FR=c0,pan=5.1|"));
        let surround = Probe { channels: Some(6), ..Probe::default() };
        assert_eq!(filter_chain(SoundbiteMix { normalize: false, channels: 8 }, &surround), None);
        let unknown = Probe::default();
        assert_eq!(filter_chain(SoundbiteMix { normalize: false, channels: 8 }, &unknown), None);
    }

    #[test]
    fn reads_the_frontend_options() {
        let mix: SoundbiteMix = serde_json::from_str(r#"{"normalize":true,"channels":8}"#).unwrap();
        assert_eq!(mix, SoundbiteMix { normalize: true, channels: 8 });
        assert_eq!(serde_json::from_str::<SoundbiteMix>("{}").unwrap(), SoundbiteMix::default());
    }
}
