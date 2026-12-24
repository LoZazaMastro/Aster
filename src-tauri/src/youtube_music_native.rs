//! YouTube's extractor supplies a short-lived media URL. Only decoded stereo PCM
//! reaches the same rodio output backend used by Aster's Spotify receiver.
use crate::spotify_pcm::{PlaybackLevels, PlaybackMeter, StereoBands};
use rodio::{buffer::SamplesBuffer, OutputStream, OutputStreamBuilder, Sink};
use std::io::{self, Read};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, LazyLock, Mutex,
};
use std::time::Duration;

const RATE: u32 = 44_100;
const FRAMES: usize = 2048;
const FAIL: &str = "youtube-music-content";
static METER: LazyLock<Mutex<PlaybackMeter>> = LazyLock::new(Default::default);

pub(super) fn levels() -> PlaybackLevels {
    METER.lock().unwrap().read()
}

struct Decoder(Arc<Mutex<Child>>);
impl Drop for Decoder {
    fn drop(&mut self) {
        if let Ok(mut child) = self.0.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(super) struct Audio {
    sink: Arc<Sink>,
    _output: OutputStream,
    decoder: Decoder,
    cancelled: Arc<AtomicBool>,
    read_complete: Arc<AtomicBool>,
    frames: Arc<AtomicU64>,
    offset: f64,
    pub(super) title: String,
    pub(super) duration: f64,
}

fn pcm_block(reader: &mut impl Read) -> io::Result<Vec<f32>> {
    let mut block = [0u8; FRAMES * 2 * 4];
    let mut used = 0;
    while used < block.len() {
        match reader.read(&mut block[used..]) {
            Ok(0) => break,
            Ok(n) => used += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    if used % 8 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "partial stereo frame",
        ));
    }
    Ok(block[..used]
        .chunks_exact(4)
        .map(|s| f32::from_le_bytes(s.try_into().unwrap()))
        .collect())
}

impl Audio {
    pub(super) fn open(
        app: &tauri::AppHandle,
        media: crate::youtube_audio::YouTubeAudio,
        volume: f64,
        offset: f64,
        cancel: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Result<Self, &'static str> {
        Self::decode(
            crate::cinema_transcode::ffmpeg(app).ok_or(FAIL)?,
            media,
            volume,
            offset,
            cancel,
        )
    }

    fn decode(
        ffmpeg: std::path::PathBuf,
        media: crate::youtube_audio::YouTubeAudio,
        volume: f64,
        offset: f64,
        cancel: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Result<Self, &'static str> {
        let url = crate::youtube_audio::youtube_media_url(&media.url).ok_or(FAIL)?;
        let mut command = Command::new(ffmpeg);
        command
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-protocol_whitelist",
                "https,tls,tcp",
                "-rw_timeout",
                "12000000",
                // The server closes a connection left idle by a pause: the track goes on from where it was
                // instead of ending there.
                "-reconnect",
                "1",
                "-reconnect_streamed",
                "1",
                "-reconnect_on_network_error",
                "1",
                "-reconnect_delay_max",
                "4",
                "-format_whitelist",
                "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm",
            ]);
        if let Some((_, agent)) = media
            .http_headers
            .iter()
            .find(|(k, v)| k.eq_ignore_ascii_case("User-Agent") && !v.contains(['\r', '\n']))
        {
            command.arg("-user_agent").arg(agent);
        }
        if offset > 0. {
            command.arg("-ss").arg(format!("{offset:.3}"));
        }
        command.arg("-i").arg(url.as_str()).args([
            "-map", "0:a:0", "-vn", "-sn", "-dn", "-ar", "44100", "-ac", "2", "-f", "f32le",
            "pipe:1",
        ]);
        let decoder = Decoder(Arc::new(Mutex::new(command.spawn().map_err(|_| FAIL)?)));
        let mut reader = decoder
            .0
            .lock()
            .map_err(|_| FAIL)?
            .stdout
            .take()
            .ok_or(FAIL)?;
        let _prepared = cancel.map(|mut cancel| {
            let (ready, done) = tokio::sync::oneshot::channel::<()>();
            let child = decoder.0.clone();
            tauri::async_runtime::spawn(async move {
                tokio::select! {
                    biased;
                    _ = done => {}
                    _ = cancel.wait_for(|value| *value) => {
                        if let Ok(mut child) = child.lock() { let _ = child.kill(); }
                    }
                }
            });
            ready
        });
        let first = pcm_block(&mut reader).map_err(|_| FAIL)?;
        if first.is_empty() {
            return Err(FAIL);
        }
        let mut output = OutputStreamBuilder::from_default_device()
            .map_err(|_| FAIL)?
            .open_stream_or_fallback()
            .map_err(|_| FAIL)?;
        output.log_on_drop(false);
        let sink = Arc::new(Sink::connect_new(output.mixer()));
        sink.pause();
        sink.set_volume(volume as f32);
        let frames = Arc::new(AtomicU64::new((first.len() / 2) as u64));
        sink.append(SamplesBuffer::new(2, RATE, first));
        let cancelled = Arc::new(AtomicBool::new(false));
        let read_complete = Arc::new(AtomicBool::new(false));
        let (out, stop, finished, counter) = (
            sink.clone(),
            cancelled.clone(),
            read_complete.clone(),
            frames.clone(),
        );
        std::thread::Builder::new()
            .name("youtube-pcm".into())
            .spawn(move || {
                let mut bands = StereoBands::default();
                while !stop.load(Ordering::Acquire) {
                    if out.len() >= 4 {
                        std::thread::sleep(Duration::from_millis(12));
                        continue;
                    }
                    let Ok(samples) = pcm_block(&mut reader) else {
                        break;
                    };
                    if samples.is_empty() {
                        break;
                    }
                    if !out.is_paused() {
                        if let Ok(mut meter) = METER.try_lock() {
                            if meter.wanted() {
                                let doubles =
                                    samples.iter().map(|s| f64::from(*s)).collect::<Vec<_>>();
                                if let Some(levels) = bands.add(&doubles) {
                                    meter.publish(levels);
                                }
                            }
                        }
                    }
                    counter.fetch_add((samples.len() / 2) as u64, Ordering::Release);
                    out.append(SamplesBuffer::new(2, RATE, samples));
                }
                finished.store(true, Ordering::Release);
            })
            .map_err(|_| FAIL)?;
        Ok(Self {
            sink,
            _output: output,
            decoder,
            cancelled,
            read_complete,
            frames,
            offset,
            title: media.title,
            duration: media
                .duration
                .filter(|d| d.is_finite() && *d > 0.)
                .unwrap_or(0.),
        })
    }
    pub(super) fn pause(&self) {
        self.sink.pause();
    }
    pub(super) fn play(&self) {
        self.sink.play();
    }
    pub(super) fn volume(&self, value: f64) {
        self.sink.set_volume(value as f32);
    }
    pub(super) fn ended(&self) -> bool {
        self.read_complete.load(Ordering::Acquire) && self.sink.empty()
    }
    pub(super) fn failed(&mut self) -> bool {
        self.ended()
            && self
                .decoder
                .0
                .lock()
                .ok()
                .and_then(|mut child| child.try_wait().ok())
                .flatten()
                .is_some_and(|s| !s.success())
    }
    pub(super) fn playing(&self) -> bool {
        !self.sink.is_paused() && !self.ended()
    }
    pub(super) fn elapsed(&self) -> f64 {
        let buffered = self.sink.len() as u64 * FRAMES as u64;
        let frames = self.frames.load(Ordering::Acquire).saturating_sub(buffered);
        self.offset + frames as f64 / f64::from(RATE)
    }
}
impl Drop for Audio {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.sink.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pcm_blocks_keep_stereo_frames_across_short_pipe_reads() {
        struct Short(io::Cursor<Vec<u8>>);
        impl Read for Short {
            fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
                let n = b.len().min(3);
                self.0.read(&mut b[..n])
            }
        }
        let data = [0.5f32, -0.25, 0.75, -1.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let mut pipe = Short(io::Cursor::new(data));
        assert_eq!(pcm_block(&mut pipe).unwrap(), [0.5, -0.25, 0.75, -1.]);
        assert!(pcm_block(&mut pipe).unwrap().is_empty());
        assert!(pcm_block(&mut &b"123"[..]).is_err());
    }

    #[test]
    #[ignore = "requires a public YouTube test track, packaged yt-dlp and FFmpeg, and a Windows output"]
    fn native_online_track_plays_pauses_and_exposes_pcm_at_seek() {
        let tools = std::path::PathBuf::from(std::env::var_os("ASTER_YTM_TEST_TOOLS").unwrap());
        let extract = Command::new(tools.join("aster-yt-dlp.exe"))
            .args([
                "--ignore-config",
                "--no-plugin-dirs",
                "--no-cache-dir",
                "--no-update",
                "--socket-timeout",
                "10",
                "--retries",
                "0",
                "--js-runtimes",
                &format!("quickjs:{}", tools.join("YouTubeRuntime/qjs.exe").display()),
                "--no-playlist",
                "--skip-download",
                "--quiet",
                "-f",
                "ba[ext=m4a][protocol=https]/ba[ext=webm][protocol=https]",
                "--print",
                "%(.{id,title,duration,url,http_headers})j",
                "--",
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            ])
            .output()
            .unwrap();
        assert!(extract.status.success(), "public track did not resolve");
        let media = serde_json::from_slice(&extract.stdout).unwrap();
        let mut audio =
            Audio::decode(tools.join("aster-ffmpeg.exe"), media, 0., 30., None).unwrap();
        assert!(audio.duration > 100. && !audio.title.is_empty());
        assert!(!audio.playing());
        audio.play();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        let mut positive = false;
        while std::time::Instant::now() < until {
            let value = serde_json::to_value(levels()).unwrap();
            positive |= value["energy"].as_f64().unwrap() > 0.001;
            if positive && audio.elapsed() > 30.4 {
                break;
            }
            std::thread::sleep(Duration::from_millis(35));
        }
        assert!(audio.playing() && audio.elapsed() > 30.4 && positive && !audio.failed());
        audio.pause();
        std::thread::sleep(Duration::from_millis(220));
        let paused = audio.elapsed();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(audio.elapsed(), paused);
        assert!(!audio.playing());
        assert_eq!(serde_json::to_value(levels()).unwrap()["energy"], 0.);
        audio.volume(0.);
        audio.play();
        std::thread::sleep(Duration::from_millis(400));
        assert!(audio.elapsed() > paused);
    }
}
