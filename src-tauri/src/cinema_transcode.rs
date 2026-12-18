use tauri::{ipc::Response, AppHandle, Manager, State};

use crate::cinema_torrent::CinemaDownloads;

#[derive(serde::Serialize)]
pub struct Started {
    id: u32,
    mime: String,
}

#[cfg(windows)]
use std::{
    path::PathBuf,
    process::Stdio,
    sync::{atomic::{AtomicU32, Ordering}, Arc},
    time::Duration,
};
#[cfg(windows)]
use tokio::{
    io::AsyncReadExt,
    net::TcpListener,
    process::{ChildStdout, Command},
    sync::{watch, Mutex},
    task::JoinSet,
};

const UNAVAILABLE: &str = "cinema-transcode-unavailable";
#[cfg(windows)]
const START_FAILED: &str = "cinema-transcode-start";
#[cfg(windows)]
const START_TIMEOUT: &str = "cinema-transcode-timeout";
#[cfg(windows)]
const TORRENT_START: Duration = Duration::from_secs(170);
#[cfg(windows)]
const READ_FAILED: &str = "cinema-transcode-read";
#[cfg(windows)]
const SUPERSEDED: &str = "cinema-transcode-superseded";
#[cfg(windows)]
const OUTPUT_CHUNK: usize = 128 * 1024;

#[derive(Default)]
pub struct CinemaTranscodes {
    #[cfg(windows)]
    next: AtomicU32,
    #[cfg(windows)]
    slot: Mutex<ConversionSlot>,
}

#[cfg(windows)]
#[derive(Default)]
struct ConversionSlot {
    requested: Option<u32>,
    current: Option<Arc<Conversion>>,
}

#[cfg(windows)]
impl CinemaTranscodes {
    async fn reserve(&self) -> u32 {
        let mut slot = self.slot.lock().await;
        let id = self.next.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        slot.requested = Some(id);
        if let Some(previous) = slot.current.take() { previous.stop(); }
        id
    }

    async fn stop(&self, id: u32) {
        let mut slot = self.slot.lock().await;
        if slot.requested == Some(id) {
            slot.requested = None;
            if let Some(current) = slot.current.take() { current.stop(); }
        }
    }
}

#[cfg(windows)]
struct Conversion {
    id: u32,
    body: Mutex<Output>,
    cancel: watch::Sender<bool>,
    result: watch::Receiver<Option<bool>>,
}

#[cfg(windows)]
struct Output {
    pipe: ChildStdout,
    init: Vec<u8>,
}

#[cfg(windows)]
impl Conversion {
    fn stop(&self) {
        self.cancel.send_replace(true);
    }

    async fn mime(&self, deadline: Duration) -> Result<String, &'static str> {
        let mut cancelled = self.cancel.subscribe();
        if *cancelled.borrow() { return Err(SUPERSEDED); }
        let mut body = self.body.lock().await;
        let init = tokio::select! {
            _ = cancelled.changed() => return Err(SUPERSEDED),
            init = tokio::time::timeout(deadline, read_init(&mut body.pipe)) => {
                init.map_err(|_| START_TIMEOUT)?.map_err(|_| START_FAILED)?
            }
        };
        let mime = initial_mime(&init).ok_or(START_FAILED)?;
        body.init = init;
        Ok(mime)
    }

    async fn read(&self) -> Result<Response, &'static str> {
        let mut cancelled = self.cancel.subscribe();
        if *cancelled.borrow() { return Err(SUPERSEDED); }
        let mut body = tokio::select! {
            _ = cancelled.changed() => return Err(SUPERSEDED),
            body = self.body.lock() => body,
        };
        if !body.init.is_empty() {
            return Ok(Response::new(std::mem::take(&mut body.init)));
        }
        let mut bytes = vec![0; OUTPUT_CHUNK];
        let count = tokio::select! {
            _ = cancelled.changed() => return Err(SUPERSEDED),
            input = tokio::time::timeout(Duration::from_secs(75), body.pipe.read(&mut bytes)) => {
                input.map_err(|_| READ_FAILED)?.map_err(|_| READ_FAILED)?
            }
        };
        if count == 0 {
            let mut result = self.result.clone();
            let success = tokio::select! {
                _ = cancelled.changed() => return Err(SUPERSEDED),
                outcome = result.wait_for(|state| state.is_some()) => {
                    outcome.ok().and_then(|state| *state).unwrap_or(false)
                }
            };
            if !success { return Err(READ_FAILED); }
        }
        bytes.truncate(count);
        Ok(Response::new(bytes))
    }
}

#[cfg(windows)]
async fn read_init(pipe: &mut ChildStdout) -> std::io::Result<Vec<u8>> {
    use std::io::ErrorKind;
    let mut init = Vec::new();
    loop {
        let mut header = [0u8; 8];
        pipe.read_exact(&mut header).await?;
        let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let kind = &header[4..];
        if size < header.len() || size > OUTPUT_CHUNK - init.len()
            || !matches!(kind, b"ftyp" | b"moov") {
            return Err(ErrorKind::InvalidData.into());
        }
        init.extend_from_slice(&header);
        let start = init.len();
        init.resize(start + size - header.len(), 0);
        pipe.read_exact(&mut init[start..]).await?;
        if kind == b"moov" { return Ok(init); }
    }
}

#[cfg(windows)]
fn mp4_boxes(mut bytes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
        if size < 8 || size > bytes.len() { return None; }
        let (item, tail) = bytes.split_at(size);
        bytes = tail;
        Some((&item[4..8], &item[8..]))
    })
}

#[cfg(windows)]
fn mp4_box<'a>(body: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    mp4_boxes(body).find(|(kind, _)| *kind == name).map(|(_, body)| body)
}

#[cfg(windows)]
fn mp4_handler(body: &[u8]) -> Option<&[u8]> {
    mp4_box(body, b"hdlr")?.get(8..12)
}

#[cfg(windows)]
fn mp4_sample(media: &[u8]) -> Option<(&[u8], &[u8])> {
    let table = mp4_box(mp4_box(mp4_box(media, b"minf")?, b"stbl")?, b"stsd")?;
    mp4_boxes(table.get(8..)?).next()
}

#[cfg(windows)]
fn es_descriptor(bytes: &[u8], kind: u8) -> Option<&[u8]> {
    if *bytes.first()? != kind { return None; }
    let mut size = 0;
    for index in 1..=4 {
        let byte = *bytes.get(index)?;
        size = (size << 7) | usize::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return bytes.get(index + 1..index + 1 + size);
        }
    }
    None
}

#[cfg(windows)]
fn audio_sample_codec(media: &[u8]) -> Option<String> {
    let (sample, content) = mp4_sample(media)?;
    let codec = match sample {
        b"mp4a" => {
            let esds = mp4_box(content.get(28..)?, b"esds")?;
            let es = es_descriptor(esds.get(4..)?, 3)?;
            let flags = *es.get(2)?;
            let mut offset = 3 + if flags & 0x80 != 0 { 2 } else { 0 };
            if flags & 0x40 != 0 { offset += 1 + usize::from(*es.get(offset)?); }
            if flags & 0x20 != 0 { offset += 2; }
            let config = es_descriptor(es.get(offset..)?, 4)?;
            if config.first() != Some(&0x40) { return None; }
            let decoder = es_descriptor(config.get(13..)?, 5)?;
            let mut object = *decoder.first()? >> 3;
            if object == 31 {
                object = 32 + ((decoder[0] & 7) << 3) + (*decoder.get(1)? >> 5);
            }
            return Some(format!("mp4a.40.{object}"));
        }
        b"ac-3" => "ac-3",
        b"ec-3" => "ec-3",
        b"Opus" => "opus",
        b"fLaC" => "flac",
        _ => return None,
    };
    Some(codec.into())
}

#[cfg(windows)]
fn initial_mime(init: &[u8]) -> Option<String> {
    let media: Vec<_> = mp4_boxes(init).filter(|(kind, _)| *kind == b"moov")
        .flat_map(|(_, body)| mp4_boxes(body)).filter(|(kind, _)| *kind == b"trak")
        .flat_map(|(_, body)| mp4_boxes(body)).filter(|(kind, _)| *kind == b"mdia")
        .map(|(_, body)| body).collect();
    let audio = media.iter().find(|body| mp4_handler(body) == Some(b"soun".as_slice()));
    let video = media.iter().copied().find(|body| mp4_handler(body) == Some(b"vide".as_slice()))?;
    let (sample, entry) = mp4_sample(video)?;
    // ISO/IEC 14496-12 VisualSampleEntry has 78 bytes before its child boxes.
    let config = entry.get(78..)?;
    let codec = match sample {
        b"avc1" | b"avc3" => {
            let p = mp4_box(config, b"avcC")?.get(1..4)?;
            format!("{}.{:02x}{:02x}{:02x}", std::str::from_utf8(sample).ok()?, p[0], p[1], p[2])
        }
        b"hvc1" | b"hev1" => {
            let codec = crate::kodi_bitstream::hevc_codec(mp4_box(config, b"hvcC")?)?;
            let suffix = codec.strip_prefix("hvc1")?;
            format!("{}{suffix}", std::str::from_utf8(sample).ok()?)
        }
        b"av01" => {
            let config = mp4_box(config, b"av1C")?;
            if config.first() != Some(&0x81) { return None; }
            let profile = *config.get(1)?;
            let flags = *config.get(2)?;
            let tier = if flags & 0x80 == 0 { 'M' } else { 'H' };
            let depth = match flags & 0x60 {
                0x60 => 12,
                0x40 => 10,
                _ => 8,
            };
            format!("av01.{}.{:02}{tier}.{depth:02}", profile >> 5, profile & 31)
        }
        _ => return None,
    };
    let suffix = match audio { Some(body) => format!(", {}", audio_sample_codec(body)?), None => String::new() };
    Some(format!("video/mp4; codecs=\"{codec}{suffix}\""))
}

#[cfg(windows)]
pub(crate) fn ffmpeg(app: &AppHandle) -> Option<PathBuf> {
    let bundled = app.path().resolve("aster-ffmpeg.exe", tauri::path::BaseDirectory::Resource).ok();
    let adjacent = std::env::current_exe().ok()
        .and_then(|path| path.parent().map(|dir| dir.join("aster-ffmpeg.exe")));
    bundled.into_iter().chain(adjacent).find(|path| path.is_file())
}

#[cfg(windows)]
fn asset_source(app: &AppHandle, value: &str) -> Option<PathBuf> {
    if value.len() > 8192 { return None; }
    let url = reqwest::Url::parse(value).ok()?;
    let asset = matches!((url.scheme(), url.host_str()), ("asset", Some("localhost")) | ("http", Some("asset.localhost")));
    if !asset || url.port().is_some() || url.query().is_some() || url.fragment().is_some()
        || !url.username().is_empty() || url.password().is_some() { return None; }
    let decoded = percent_encoding::percent_decode_str(url.path().strip_prefix('/')?).decode_utf8().ok()?;
    let path = PathBuf::from(decoded.as_ref());
    if !path.is_absolute() || !app.asset_protocol_scope().is_allowed(&path) { return None; }
    let path = path.canonicalize().ok()?;
    (path.is_file() && app.asset_protocol_scope().is_allowed(&path)).then_some(path)
}

#[cfg(windows)]
fn valid_job(id: &str) -> bool {
    !id.is_empty() && id.len() <= 96 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(windows)]
fn ffmpeg_command(player: PathBuf, start: f64) -> Command {
    let mut command = Command::new(player);
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .kill_on_drop(true)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .args(["-nostdin", "-hide_banner", "-loglevel", "error",
            "-format_whitelist", "matroska,webm,mov,mp4,m4a,3gp,3g2,mj2,avi,mpeg,mpegts,ogg",
            "-probesize", "4194304", "-analyzeduration", "3000000"]);
    if start > 0.0 {
        command.arg("-ss").arg(format!("{start:.3}"));
    }
    command
}

#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VideoEncoder {
    HardwareAv1,
    HardwareAvc,
    SoftwareAvc,
    #[default]
    Compatibility,
}

/// Whose encoder the two hardware steps use. Each maker has its own: asking a GeForce or an Intel
/// chip for AMD's fails, and the film then starts late, on the processor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gpu {
    Amd,
    Nvidia,
    Intel,
    /// Not recognised: the AMD encoder is tried, as it always was.
    Other,
}

/// The maker in a display adapter's hardware id, `PCI\VEN_10DE&DEV_…`.
pub(crate) fn gpu_of(device_id: &str) -> Gpu {
    let id = device_id.to_ascii_uppercase();
    match id.split("VEN_").nth(1).map(|rest| rest.chars().take(4).collect::<String>()).as_deref() {
        Some("10DE") => Gpu::Nvidia,
        Some("8086") => Gpu::Intel,
        Some("1002") | Some("1022") => Gpu::Amd,
        _ => Gpu::Other,
    }
}

/// The adapter that drives the main screen: on a laptop with two chips that is the one Windows
/// draws the desktop with, and its encoder is the one that is always awake.
#[cfg(windows)]
fn primary_gpu() -> Gpu {
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayDevicesW, DISPLAY_DEVICEW, DISPLAY_DEVICE_PRIMARY_DEVICE};
    for index in 0..16 {
        let mut device: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        device.cb = size_of::<DISPLAY_DEVICEW>() as u32;
        if unsafe { EnumDisplayDevicesW(std::ptr::null(), index, &mut device, 0) } == 0 { break; }
        if device.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE == 0 { continue; }
        let id = device.DeviceID;
        let len = id.iter().position(|unit| *unit == 0).unwrap_or(id.len());
        return gpu_of(&String::from_utf16_lossy(&id[..len]));
    }
    Gpu::Other
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
pub enum HdrTransfer {
    #[serde(rename = "smpte2084")]
    Pq,
    #[serde(rename = "arib-std-b67")]
    Hlg,
}

#[cfg(windows)]
impl HdrTransfer {
    fn ffmpeg(self) -> &'static str {
        match self {
            Self::Pq => "smpte2084",
            Self::Hlg => "arib-std-b67",
        }
    }
}

#[cfg(windows)]
fn output_args(command: &mut Command, audio_track: Option<u16>, copy_video: bool, copy_audio: bool,
    encoder: VideoEncoder, hdr: Option<HdrTransfer>, gpu: Gpu) {
    command.args(["-map", "0:V:0", "-map"]);
    command.arg(audio_track.map_or_else(|| "0:a:0?".into(), |index| format!("0:a:{index}")));
    command.args(["-sn", "-dn", "-map_chapters", "-1"]);
    if copy_video {
        command.args(["-c:v", "copy"]);
    } else if matches!(encoder, VideoEncoder::HardwareAv1) {
        // The same constant quality on each maker's scale of 0–255.
        match gpu {
            Gpu::Nvidia => command.args(["-c:v", "av1_nvenc", "-preset", "p4", "-tune", "ll", "-rc", "constqp", "-qp", "76"]),
            Gpu::Intel => command.args(["-c:v", "av1_qsv", "-preset", "veryfast", "-q:v", "76"]),
            Gpu::Amd | Gpu::Other => command.args(["-c:v", "av1_amf", "-quality", "balanced", "-rc", "cqp", "-qp_i", "72", "-qp_p", "80"]),
        };
        if let Some(hdr) = hdr {
            command.args(["-color_primaries", "bt2020", "-color_trc", hdr.ffmpeg(), "-colorspace", "bt2020nc"]);
        }
    } else {
        let compatibility = matches!(encoder, VideoEncoder::Compatibility);
        let mut filters = Vec::new();
        if compatibility {
            filters.push("scale=w='min(1920,iw)':h='min(1080,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2");
        } else {
            // AVC 4:2:0 requires even dimensions, so retain the source size when already even.
            filters.push("pad=ceil(iw/2)*2:ceil(ih/2)*2");
        }
        if hdr.is_some() {
            filters.push("zscale=transfer=linear:npl=100,format=gbrpf32le,zscale=primaries=bt709,tonemap=tonemap=mobius:param=0.30:desat=2,zscale=transfer=bt709:matrix=bt709:range=limited");
            command.args(["-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709", "-color_range", "tv"]);
        }
        if matches!(encoder, VideoEncoder::HardwareAvc) {
            filters.push("format=nv12");
            match gpu {
                Gpu::Nvidia => command.args(["-c:v", "h264_nvenc", "-profile:v", "high", "-preset", "p4", "-tune", "ll",
                    "-rc", "constqp", "-qp", "19", "-bf", "0"]),
                Gpu::Intel => command.args(["-c:v", "h264_qsv", "-profile:v", "high", "-preset", "veryfast",
                    "-q:v", "19", "-bf", "0"]),
                Gpu::Amd | Gpu::Other => command.args(["-c:v", "h264_amf", "-profile:v", "high", "-quality", "balanced",
                    "-rc", "cqp", "-qp_i", "17", "-qp_p", "19", "-bf", "0"]),
            };
        } else {
            filters.push("format=yuv420p");
            command.args(["-c:v", "libx264", "-preset", if compatibility { "veryfast" } else { "ultrafast" },
                "-tune", "zerolatency", "-profile:v", "high", "-crf", if compatibility { "23" } else { "19" }]);
            if compatibility {
                command.args(["-fpsmax", "30", "-level:v", "4.0", "-maxrate", "10000k", "-bufsize", "12000k"]);
            }
        }
        command.arg("-vf").arg(filters.join(","));
    }
    if !copy_video {
        command.args(["-force_key_frames", "expr:gte(t,n_forced*1)"]);
    }
    if copy_audio {
        command.args(["-c:a", "copy"]);
    } else {
        command.args(["-c:a", "aac", "-profile:a", "aac_low", "-ac", "2", "-ar", "48000", "-b:a", if copy_video { "384k" } else { "256k" }]);
    }
    command.args([
        "-movflags", if copy_audio { "+frag_keyframe+delay_moov+default_base_moof" } else { "+frag_keyframe+empty_moov+default_base_moof" }, "-frag_duration", "1000000",
        "-f", "mp4", "pipe:1",
    ]);
}

#[cfg(windows)]
type SourceBridge = (TcpListener, String, BridgeInput);

#[cfg(windows)]
#[derive(Clone)]
enum BridgeInput {
    Torrent(String),
    Https(String),
}

#[cfg(windows)]
async fn configure_input(app: &AppHandle, downloads: &CinemaDownloads, command: &mut Command,
    job: Option<String>, url: Option<String>) -> Result<Option<SourceBridge>, &'static str> {
    match (job, url) {
        (Some(id), None) if valid_job(&id) => {
            if let Some((path, _)) = downloads.completed_media(&id) {
                command.args(["-protocol_whitelist", "file", "-i"]).arg(path);
                return Ok(None);
            }
            if downloads.active_media(&id).is_none() { return Err(UNAVAILABLE); }
            let (listener, url, target) = open_bridge().await?;
            command.args(["-protocol_whitelist", "http,tcp", "-rw_timeout", "175000000", "-i", &url]);
            Ok(Some((listener, target, BridgeInput::Torrent(id))))
        }
        (None, Some(address)) if address.starts_with("https://") && address.len() <= 8192 => {
            let (listener, url, target) = open_bridge().await?;
            command.args(["-protocol_whitelist", "http,tcp", "-rw_timeout", "30000000", "-i", &url]);
            Ok(Some((listener, target, BridgeInput::Https(address))))
        }
        (None, Some(url)) => {
            let path = asset_source(app, &url).ok_or(UNAVAILABLE)?;
            command.args(["-protocol_whitelist", "file", "-i"]).arg(path);
            Ok(None)
        }
        _ => Err(UNAVAILABLE),
    }
}

#[derive(serde::Serialize)]
pub struct CinemaAudioTrack {
    language: String,
    title: String,
    codec: String,
    layout: String,
    default: bool,
}

#[cfg(windows)]
fn source_audio_tracks(bytes: &[u8]) -> Vec<CinemaAudioTrack> {
    // FFmpeg prints stream headers in input order. Their per-type ordinal is the 0:a:n selector.
    let mut tracks = std::collections::BTreeMap::new();
    let mut current = None;
    for line in String::from_utf8_lossy(bytes).lines() {
        if let Some(header) = line.strip_prefix("  Stream #0:") {
            current = None;
            let Some((selector, info)) = header.split_once(": Audio:") else { continue };
            let digits = selector.split(['[', '(']).next().unwrap_or("");
            let Ok(index) = digits.parse::<u16>() else { continue };
            if tracks.len() >= 256 && !tracks.contains_key(&index) { continue; }
            let language = selector.split_once('(').and_then(|(_, tag)| tag.strip_suffix(')'))
                .filter(|value| value.len() <= 35 && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
                .unwrap_or("");
            tracks.entry(index).or_insert_with(|| {
                let fields: Vec<_> = info.split(',').map(str::trim).collect();
                let codec = fields[0].split_whitespace().next().unwrap_or("").to_ascii_uppercase();
                let profile = fields[0].split_once(" (").and_then(|(_, tail)| tail.split_once(')'))
                    .map(|(label, _)| label).filter(|label| !label.eq_ignore_ascii_case("default") && !label.contains('/'));
                let codec = match profile {
                    Some(profile) => format!("{codec} ({profile})"),
                    None => codec,
                };
                let layout = fields.windows(2).find(|pair| pair[0].ends_with(" Hz"))
                    .map(|pair| pair[1].trim_end_matches(" (default)")).unwrap_or("");
                CinemaAudioTrack {
                    language: language.into(), title: String::new(), codec, layout: layout.into(), default: info.contains("(default)"),
                }
            });
            current = Some(index);
        } else if let (Some(index), Some((key, text))) = (current, line.strip_prefix("      ").and_then(|line| line.split_once(':'))) {
            if key.trim().eq_ignore_ascii_case("title") {
                if let Some(track) = tracks.get_mut(&index) {
                    track.title = text.trim().chars().filter(|c| !c.is_control()).take(128).collect();
                }
            }
        }
    }
    tracks.into_values().collect()
}

#[cfg(windows)]
#[path = "cinema_bitmap.rs"]
mod bitmap;
#[cfg(not(windows))]
mod bitmap { pub type Frame = serde_json::Value; }

#[derive(serde::Serialize)]
pub struct CinemaSubtitleTrack {
    ordinal: u16,
    bitmap: bool,
    format: Option<&'static str>,
    language: String,
    title: String,
}

#[derive(serde::Serialize)]
pub struct CinemaSourceTracks {
    audio: Vec<CinemaAudioTrack>,
    subtitles: Vec<CinemaSubtitleTrack>,
    duration: Option<f64>,
    hdr: Option<HdrTransfer>,
}

#[cfg(windows)]
fn source_duration(bytes: &[u8]) -> Option<f64> {
    // Read the first input summary before stream metadata, which may itself contain a Duration label.
    let text = String::from_utf8_lossy(bytes);
    let duration = text.lines().take_while(|line| !line.starts_with("  Stream #0:"))
        .find_map(|line| line.strip_prefix("  Duration: "))?.split(',').next()?;
    let mut parts = duration.split(':');
    let hours = parts.next()?.parse::<u32>().ok()?;
    let minutes = parts.next()?.parse::<u32>().ok()?;
    let seconds = parts.next()?.parse::<f64>().ok()?;
    if parts.next().is_some() || minutes >= 60 || !(0.0..60.0).contains(&seconds) { return None; }
    let value = f64::from(hours) * 3600.0 + f64::from(minutes) * 60.0 + seconds;
    (value > 0.0).then_some(value)
}

#[cfg(windows)]
fn source_hdr(bytes: &[u8]) -> Option<HdrTransfer> {
    let text = String::from_utf8_lossy(bytes);
    let video = text.lines().filter(|line| line.starts_with("  Stream #0:"))
        .find(|line| line.contains(": Video:") && !line.contains("(attached pic)"))?;
    if video.contains("smpte2084") { Some(HdrTransfer::Pq) }
    else if video.contains("arib-std-b67") { Some(HdrTransfer::Hlg) }
    else { None }
}

#[cfg(windows)]
fn source_subtitle_tracks(bytes: &[u8]) -> Vec<CinemaSubtitleTrack> {
    let mut tracks: Vec<CinemaSubtitleTrack> = Vec::new();
    let mut ordinal = 0u16;
    let mut selected = false;
    for line in String::from_utf8_lossy(bytes).lines() {
        if let Some(header) = line.strip_prefix("  Stream #0:") {
            selected = false;
            let Some((selector, format)) = header.split_once(": Subtitle:") else { continue };
            let Some(next) = ordinal.checked_add(1) else { break };
            let index = ordinal;
            ordinal = next;
            let codec = format.trim().split(|c: char| c.is_ascii_whitespace() || c == ',').next();
            let format = match codec {
                Some("hdmv_pgs_subtitle") => Some("PGS"),
                Some("dvd_subtitle") => Some("VobSub"),
                _ => None,
            };
            let bitmap = format.is_some();
            if !bitmap && !matches!(codec, Some("subrip" | "srt" | "ass" | "ssa" | "webvtt" | "mov_text" | "text" | "microdvd")) {
                continue;
            }
            if tracks.len() >= 256 { break; }
            let language = selector.split_once('(').and_then(|(_, tail)| tail.strip_suffix(')'))
                .filter(|value| value.len() <= 35 && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
                .unwrap_or("");
            tracks.push(CinemaSubtitleTrack { ordinal: index, bitmap, format, language: language.into(), title: String::new() });
            selected = true;
        } else if selected {
            if let Some((key, text)) = line.strip_prefix("      ").and_then(|line| line.split_once(':')) {
                if key.trim().eq_ignore_ascii_case("title") {
                    if let Some(track) = tracks.last_mut() {
                        track.title = text.trim().chars().filter(|c| !c.is_control()).take(128).collect();
                    }
                }
            }
        }
    }
    tracks
}

#[cfg(windows)]
fn completed_source(app: &AppHandle, downloads: &CinemaDownloads, job: Option<&str>, url: Option<&str>) -> Option<PathBuf> {
    match (job, url) {
        (Some(id), None) if valid_job(id) => downloads.completed_media(id).map(|(path, _)| path),
        (None, Some(url)) => asset_source(app, url),
        _ => None,
    }
}

#[tauri::command]
pub async fn cinema_probe_audio(app: AppHandle, downloads: State<'_, CinemaDownloads>,
    job_id: Option<String>, url: Option<String>) -> Result<CinemaSourceTracks, &'static str> {
    #[cfg(windows)]
    {
        let mut command = ffmpeg_command(ffmpeg(&app).ok_or(UNAVAILABLE)?, 0.0);
        command.args(["-loglevel", "info"]).stdout(Stdio::null()).stderr(Stdio::piped());
        let deadline = if job_id.is_some() { TORRENT_START } else { Duration::from_secs(20) };
        let can_extract_subtitles = completed_source(&app, &downloads, job_id.as_deref(), url.as_deref()).is_some();
        let bridge = configure_input(&app, &downloads, &mut command, job_id, url).await?;
        let (_stop, stop) = watch::channel(false);
        let (_finish, finish) = watch::channel(None);
        if let Some((listener, target, id)) = bridge {
            tokio::spawn(serve_bridge(listener, target, downloads.inner().clone(), id, stop, finish));
        }
        let mut child = command.spawn().map_err(|_| START_FAILED)?;
        let mut bytes = Vec::new();
        let mut stderr = child.stderr.take().ok_or(START_FAILED)?.take(256 * 1024);
        tokio::time::timeout(deadline, stderr.read_to_end(&mut bytes)).await.map_err(|_| START_TIMEOUT)?.map_err(|_| READ_FAILED)?;
        let subtitles = source_subtitle_tracks(&bytes).into_iter().filter(|track| can_extract_subtitles || track.bitmap).collect();
        Ok(CinemaSourceTracks { audio: source_audio_tracks(&bytes), subtitles, duration: source_duration(&bytes), hdr: source_hdr(&bytes) })
    }
    #[cfg(not(windows))]
    { let _ = (app, downloads, job_id, url); Err(UNAVAILABLE) }
}

#[tauri::command]
pub async fn cinema_bitmap_subtitles(app: AppHandle, downloads: State<'_, CinemaDownloads>, job_id: Option<String>,
    url: Option<String>, ordinal: u16, start: u32) -> Result<Vec<bitmap::Frame>, &'static str> {
    #[cfg(windows)]
    {
        if start > 604800 { return Err(UNAVAILABLE); }
        // Include the preceding display set when the user seeks into an active caption.
        let seek = start.saturating_sub(30);
        let duration = f64::from(start - seek + 45);
        let mut command = ffmpeg_command(ffmpeg(&app).ok_or(UNAVAILABLE)?, f64::from(seek));
        command.arg("-t").arg(duration.to_string());
        let bridge = configure_input(&app, &downloads, &mut command, job_id, url).await?;
        let (_stop, stop) = watch::channel(false);
        let (_finish, finish) = watch::channel(None);
        if let Some((listener, target, id)) = bridge {
            tokio::spawn(serve_bridge(listener, target, downloads.inner().clone(), id, stop, finish));
        }
        bitmap::render(command, ordinal, f64::from(seek), duration).await
    }
    #[cfg(not(windows))]
    { let _ = (app, downloads, job_id, url, ordinal, start); Err(UNAVAILABLE) }
}

#[tauri::command]
pub async fn cinema_extract_subtitle(app: AppHandle, downloads: State<'_, CinemaDownloads>,
    job_id: Option<String>, url: Option<String>, ordinal: u16) -> Result<String, &'static str> {
    #[cfg(windows)]
    {
        const MAX_TRACK: u64 = 8 * 1024 * 1024;
        let path = completed_source(&app, &downloads, job_id.as_deref(), url.as_deref()).ok_or(UNAVAILABLE)?;
        let mut command = ffmpeg_command(ffmpeg(&app).ok_or(UNAVAILABLE)?, 0.0);
        command.args(["-protocol_whitelist", "file", "-i"]).arg(path)
            .args(["-map", &format!("0:s:{ordinal}"), "-c:s", "webvtt", "-f", "webvtt", "pipe:1"]);
        let mut child = command.spawn().map_err(|_| START_FAILED)?;
        let mut output = child.stdout.take().ok_or(START_FAILED)?.take(MAX_TRACK + 1);
        let mut bytes = Vec::new();
        tokio::time::timeout(Duration::from_secs(20), async {
            output.read_to_end(&mut bytes).await.map_err(|_| READ_FAILED)?;
            if bytes.len() as u64 > MAX_TRACK { return Err(READ_FAILED); }
            let status = child.wait().await.map_err(|_| READ_FAILED)?;
            if !status.success() || !bytes.starts_with(b"WEBVTT") { return Err(READ_FAILED); }
            String::from_utf8(bytes).map_err(|_| READ_FAILED)
        }).await.map_err(|_| START_TIMEOUT)?
    }
    #[cfg(not(windows))]
    { let _ = (app, downloads, job_id, url, ordinal); Err(UNAVAILABLE) }
}

#[cfg(windows)]
async fn open_bridge() -> Result<(TcpListener, String, String), &'static str> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.map_err(|_| START_FAILED)?;
    let port = listener.local_addr().map_err(|_| START_FAILED)?.port();
    let mut token = [0u8; 24];
    if unsafe { BCryptGenRandom(std::ptr::null_mut(), token.as_mut_ptr(), token.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) } != 0 {
        return Err(START_FAILED);
    }
    let target = format!("/{}", URL_SAFE_NO_PAD.encode(token));
    Ok((listener, format!("http://127.0.0.1:{port}{target}"), target))
}

#[cfg(windows)]
async fn serve_bridge(
    listener: TcpListener, target: String, downloads: CinemaDownloads, job_id: BridgeInput,
    mut stop: watch::Receiver<bool>, mut finished: watch::Receiver<Option<bool>>,
) {
    let mut requests = JoinSet::new();
    while !*stop.borrow() && finished.borrow().is_none() {
        tokio::select! {
            _ = stop.changed() => break,
            _ = finished.changed() => break,
            result = listener.accept(), if requests.len() < 4 => {
                let Ok((socket, _)) = result else { break; };
                requests.spawn(bridge_media_request(socket, downloads.clone(), job_id.clone(), target.clone()));
            }
            _ = requests.join_next(), if !requests.is_empty() => {}
        }
    }
}

#[tauri::command]
pub async fn cinema_transcode_reserve(sessions: State<'_, CinemaTranscodes>) -> Result<u32, &'static str> {
    #[cfg(windows)]
    { Ok(sessions.reserve().await) }
    #[cfg(not(windows))]
    { let _ = sessions; Err(UNAVAILABLE) }
}

#[tauri::command]
pub async fn cinema_transcode_start(
    app: AppHandle, sessions: State<'_, CinemaTranscodes>, downloads: State<'_, CinemaDownloads>,
    ticket: Option<u32>, job_id: Option<String>, url: Option<String>, start: Option<f64>, audio_track: Option<u16>, copy_video: Option<bool>, copy_audio: Option<bool>, encoder: Option<VideoEncoder>, hdr: Option<HdrTransfer>,
) -> Result<Started, &'static str> {
    #[cfg(windows)]
    {
        let start = start.unwrap_or(0.0);
        if !(0.0..=86400.0).contains(&start) { return Err(START_FAILED); }
        let mut command = ffmpeg_command(ffmpeg(&app).ok_or(UNAVAILABLE)?, start);
        let deadline = if job_id.is_some() { TORRENT_START } else { Duration::from_secs(30) };
        let encoder = encoder.unwrap_or_default();
        let gpu = primary_gpu();
        if !copy_video.unwrap_or(false) && matches!(encoder, VideoEncoder::HardwareAv1) {
            command.args(["-hwaccel", "d3d11va"]);
            // AMD's encoder takes the decoded frames where they are, in video memory. The others
            // get them from ordinary memory, which every one of them accepts.
            if matches!(gpu, Gpu::Amd | Gpu::Other) { command.args(["-hwaccel_output_format", "d3d11"]); }
        }
        let id = match ticket { Some(id) => id, None => sessions.reserve().await };
        if sessions.slot.lock().await.requested != Some(id) { return Err(SUPERSEDED); }
        let bridge = configure_input(&app, &downloads, &mut command, job_id, url).await?;
        output_args(&mut command, audio_track, copy_video.unwrap_or(false), copy_audio.unwrap_or(false), encoder, hdr, gpu);
        let mut slot = sessions.slot.lock().await;
        if slot.requested != Some(id) || slot.current.is_some() { return Err(SUPERSEDED); }
        let mut child = command.spawn().map_err(|_| START_FAILED)?;
        let body = child.stdout.take().ok_or(START_FAILED)?;
        let (cancel, mut cancelled) = watch::channel(false);
        let (status, result) = watch::channel(None);
        if let Some((listener, target, id)) = bridge {
            tokio::spawn(serve_bridge(listener, target, downloads.inner().clone(), id, cancel.subscribe(), result.clone()));
        }
        tokio::spawn(async move {
            let success = tokio::select! {
                code = child.wait() => code.is_ok_and(|code| code.success()),
                _ = cancelled.changed() => {
                    let _ = child.kill().await;
                    false
                }
            };
            status.send_replace(Some(success));
        });
        let session = Arc::new(Conversion {
            id, body: Mutex::new(Output { pipe: body, init: Vec::new() }), cancel, result,
        });
        slot.current = Some(session.clone());
        drop(slot);
        match session.mime(deadline).await {
            Ok(mime) => return Ok(Started { id, mime }),
            Err(error) => { sessions.stop(id).await; return Err(error); }
        }
    }
    #[cfg(not(windows))]
    { let _ = (app, sessions, downloads, ticket, job_id, url, start, audio_track, copy_video, copy_audio, encoder, hdr); Err(UNAVAILABLE) }
}

#[tauri::command]
pub async fn cinema_transcode_read(sessions: State<'_, CinemaTranscodes>, id: u32) -> Result<Response, &'static str> {
    #[cfg(windows)]
    {
        let session = sessions.slot.lock().await.current.as_ref().filter(|session| session.id == id).cloned().ok_or(SUPERSEDED)?;
        return session.read().await;
    }
    #[cfg(not(windows))]
    { let _ = (sessions, id); Err(UNAVAILABLE) }
}

#[tauri::command]
pub async fn cinema_transcode_stop(sessions: State<'_, CinemaTranscodes>, id: u32) -> Result<(), &'static str> {
    #[cfg(windows)]
    {
        sessions.stop(id).await;
    }
    #[cfg(not(windows))]
    let _ = (sessions, id);
    Ok(())
}

#[cfg(windows)]
async fn forward_https_media(mut socket: tokio::net::TcpStream, address: &str, head: bool, range: Option<&str>) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    use reqwest::{header, Method, StatusCode};
    let method = if head { Method::HEAD } else { Method::GET };
    let Some(mut response) = crate::cinema_torrent::public_media_response(address, method, range, None).await else {
        return socket.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
    };
    let status = response.status();
    let mut headers = format!("HTTP/1.1 {} {}\r\nConnection: close\r\n", status.as_u16(), status.canonical_reason().unwrap_or(""));
    for name in [header::CONTENT_LENGTH, header::CONTENT_RANGE, header::ACCEPT_RANGES, header::CONTENT_TYPE] {
        if let Some(value) = response.headers().get(&name).and_then(|v| v.to_str().ok()) {
            headers.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    headers.push_str("\r\n");
    socket.write_all(headers.as_bytes()).await?;
    if !head && matches!(status, StatusCode::OK | StatusCode::PARTIAL_CONTENT) {
        while let Some(chunk) = response.chunk().await.map_err(std::io::Error::other)? {
            socket.write_all(&chunk).await?;
        }
    }
    Ok(())
}

#[cfg(windows)]
enum TorrentVideo {
    Active(crate::cinema_torrent::ActiveTorrentMedia),
    Complete(tokio::fs::File),
}

#[cfg(windows)]
async fn bridge_media_request(
    stream: tokio::net::TcpStream, downloads: CinemaDownloads, input: BridgeInput, target: String,
) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use std::io::{Error, ErrorKind};
    use std::time::Duration;
    let mut stream = stream;
    let mut headers = Vec::new();
    let mut buffer = [0; 1024];
    let read = async {
        while headers.len() < 8192 && !headers.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let count = stream.read(&mut buffer).await?;
            if count == 0 { break; }
            headers.extend_from_slice(&buffer[..count]);
        }
        Ok::<_, Error>(())
    };
    tokio::time::timeout(Duration::from_secs(2), read).await??;
    let header_text = std::str::from_utf8(&headers).map_err(|_| Error::from(ErrorKind::InvalidData))?;
    let mut lines = header_text.lines();
    let mut request = lines.next().unwrap_or_default().split_ascii_whitespace();
    let head = match request.next() { Some("GET") => false, Some("HEAD") => true, _ => return Ok(()) };
    if request.next() != Some(target.as_str()) { return Ok(()); }
    let range = lines.filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("Range")).map(|(_, value)| value.trim());

    let id = match input {
        BridgeInput::Torrent(id) => id,
        BridgeInput::Https(address) => return forward_https_media(stream, &address, head, range).await,
    };
    let (source, length, mime) = if let Some(active) = downloads.active_media(&id) {
        let (length, mime) = (active.length, active.mime);
        (TorrentVideo::Active(active), length, mime)
    } else if let Some((path, mime)) = downloads.completed_media(&id) {
        let file = tokio::fs::File::open(path).await?;
        let length = file.metadata().await?.len();
        (TorrentVideo::Complete(file), length, mime)
    } else {
        return stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
    };
    let Some((first, last)) = bridge_range(range, length) else {
        return stream.write_all(format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{length}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await;
    };
    let size = last - first + 1;
    let (status, content_range) = if range.is_some() {
        ("206 Partial Content", format!("Content-Range: bytes {first}-{last}/{length}\r\n"))
    } else { ("200 OK", String::new()) };
    let response = format!("HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {size}\r\n{content_range}Accept-Ranges: bytes\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n");
    stream.write_all(response.as_bytes()).await?;
    if head { return Ok(()); }
    match source {
        TorrentVideo::Active(active) => {
            let input = active.handle.stream(active.file_index).await.map_err(Error::other)?;
            copy_video(input, stream, first, size).await
        }
        TorrentVideo::Complete(file) => copy_video(file, stream, first, size).await,
    }
}

#[cfg(windows)]
async fn copy_video(
    mut input: impl tokio::io::AsyncRead + tokio::io::AsyncSeek + Unpin,
    mut output: tokio::net::TcpStream,
    offset: u64, mut remaining: u64,
) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
    use std::{io::SeekFrom, time::Duration};
    input.seek(SeekFrom::Start(offset)).await?;
    let mut buffer = vec![0; 128 * 1024];
    while remaining > 0 {
        let count = remaining.min(buffer.len() as u64) as usize;
        tokio::time::timeout(TORRENT_START, input.read_exact(&mut buffer[..count])).await??;
        tokio::time::timeout(Duration::from_secs(12), output.write_all(&buffer[..count])).await??;
        remaining -= count as u64;
    }
    Ok(())
}

fn bridge_range(range: Option<&str>, length: u64) -> Option<(u64, u64)> {
    let last = length.checked_sub(1)?;
    let Some(range) = range else { return Some((0, last)); };
    let (start, end) = range.strip_prefix("bytes=")?.split_once('-')?;
    if start.is_empty() {
        let suffix: u64 = end.parse().ok()?;
        return (suffix != 0).then_some((length.saturating_sub(suffix), last));
    }
    let start = start.parse().ok()?;
    let end = if end.is_empty() { last } else { end.parse::<u64>().ok()?.min(last) };
    (start <= end).then_some((start, end))
}

#[cfg(all(windows, test))]
mod audio_track_tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn each_maker_gets_its_own_hardware_encoder() {
        assert_eq!(gpu_of(r"PCI\VEN_10DE&DEV_2684&SUBSYS_16F310DE&REV_A1"), Gpu::Nvidia);
        assert_eq!(gpu_of(r"pci\ven_8086&dev_56a0"), Gpu::Intel);
        assert_eq!(gpu_of(r"PCI\VEN_1002&DEV_7550"), Gpu::Amd);
        assert_eq!(gpu_of(r"ROOT\BasicDisplay"), Gpu::Other);
        assert_eq!(gpu_of(""), Gpu::Other);
        let chosen = |encoder, gpu| {
            let mut command = Command::new("ffmpeg");
            output_args(&mut command, None, false, false, encoder, None, gpu);
            let args: Vec<_> = command.as_std().get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
            args[args.iter().position(|arg| arg == "-c:v").unwrap() + 1].clone()
        };
        for (gpu, av1, avc) in [(Gpu::Nvidia, "av1_nvenc", "h264_nvenc"), (Gpu::Intel, "av1_qsv", "h264_qsv"),
            (Gpu::Amd, "av1_amf", "h264_amf"), (Gpu::Other, "av1_amf", "h264_amf")] {
            assert_eq!(chosen(VideoEncoder::HardwareAv1, gpu), av1);
            assert_eq!(chosen(VideoEncoder::HardwareAvc, gpu), avc);
            assert_eq!(chosen(VideoEncoder::SoftwareAvc, gpu), "libx264");
        }
    }

    #[test]
    fn labels_follow_audio_ordinals_and_ignore_titles_of_other_streams() {
        let tracks = source_audio_tracks(b"  Stream #0:1[0x2](eng): Audio: aac (default)\n      handler_name : SoundHandler\n  Stream #0:2(ita): Subtitle: ass\n      title : Sottotitoli\n  Stream #0:4(ita): Audio: ac3, 48000 Hz, 5.1(side), fltp, 640 kb/s\n      title           : Commento italiano\n");
        assert_eq!(tracks.len(), 2);
        assert_eq!((&*tracks[1].codec, &*tracks[1].layout), ("AC3", "5.1(side)"));
        assert_eq!((&*tracks[0].language, &*tracks[0].title, tracks[0].default), ("eng", "", true));
        assert_eq!((&*tracks[1].language, &*tracks[1].title, tracks[1].default), ("ita", "Commento italiano", false));
    }

    #[test]
    fn subtitle_metadata_keeps_real_ordinals_for_bitmap_and_text_tracks() {
        let tracks = source_subtitle_tracks(b"  Stream #0:0: Video: hevc\n  Stream #0:1(eng): Subtitle: hdmv_pgs_subtitle\n  Stream #0:2(ita): Subtitle: subrip (default)\n      title           : Italiano\n  Stream #0:3: Audio: ac3\n  Stream #0:4(ita): Subtitle: ass\n      title           : Commento\n");
        let choices: Vec<_> = tracks.iter().map(|track| (track.ordinal, track.language.as_str(), track.title.as_str())).collect();
        assert_eq!(choices, [(0, "eng", ""), (1, "ita", "Italiano"), (2, "ita", "Commento")]);
        assert!(tracks[0].bitmap && !tracks[1].bitmap);
    }

    #[tokio::test]
    #[ignore = "requires ASTER_TEST_FFMPEG and an English 330 Hz / Italian 880 Hz ASTER_TEST_MULTILINGUAL_VIDEO"]
    async fn converted_audio_matches_selected_source_language_at_resume() {
        let player = PathBuf::from(std::env::var_os("ASTER_TEST_FFMPEG").unwrap());
        let input = PathBuf::from(std::env::var_os("ASTER_TEST_MULTILINGUAL_VIDEO").unwrap());
        let mut probe = ffmpeg_command(player.clone(), 0.0);
        probe.args(["-loglevel", "info", "-protocol_whitelist", "file", "-i"]).arg(&input).stderr(Stdio::piped());
        let tracks = source_audio_tracks(&probe.output().await.unwrap().stderr);
        assert_eq!(tracks.iter().map(|track| track.language.as_str()).collect::<Vec<_>>(), ["eng", "ita"]);
        for (ordinal, expected) in [(0, 330.0), (1, 880.0)] {
            let mut encode = ffmpeg_command(player.clone(), 1.0);
            encode.args(["-protocol_whitelist", "file", "-i"]).arg(&input);
            output_args(&mut encode, Some(ordinal), false, false, VideoEncoder::Compatibility, None, Gpu::Other);
            let output = encode.output().await.unwrap();
            assert!(output.status.success());
            let mut decode = Command::new(&player);
            decode.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
                .args(["-nostdin", "-v", "error", "-i", "pipe:0", "-map", "0:a:0", "-vn", "-ac", "1", "-ar", "8000", "-f", "s16le", "pipe:1"])
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
            let mut child = decode.spawn().unwrap();
            let mut stdin = child.stdin.take().unwrap();
            let writer = tokio::spawn(async move { stdin.write_all(&output.stdout).await.unwrap(); });
            let decoded = child.wait_with_output().await.unwrap();
            writer.await.unwrap();
            assert!(decoded.status.success());
            let samples: Vec<_> = decoded.stdout.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]])).collect();
            let one_second = &samples[1600..9600];
            let measured = one_second.windows(2).filter(|s| s[0] <= 0 && s[1] > 0).count() as f64;
            eprintln!("{} selected at 1s: {measured} Hz", tracks[ordinal as usize].language);
            assert!((measured - expected).abs() < 4.0);
        }
    }

    #[tokio::test]
    #[ignore = "requires ASTER_TEST_FFMPEG and a generated ASTER_TEST_HEVC_VIDEO with two audio tracks"]
    async fn hevc_remux_retains_video_packets_and_selected_audio() {
        let player = PathBuf::from(std::env::var_os("ASTER_TEST_FFMPEG").unwrap());
        let input = PathBuf::from(std::env::var_os("ASTER_TEST_HEVC_VIDEO").unwrap());
        let mut command = ffmpeg_command(player.clone(), 0.0);
        command.args(["-protocol_whitelist", "file", "-i"]).arg(&input);
        output_args(&mut command, Some(1), true, false, VideoEncoder::Compatibility, None, Gpu::Other);
        let remux = command.output().await.unwrap();
        assert!(remux.status.success());
        let mime = initial_mime(&remux.stdout).unwrap();
        assert!(mime.contains(".2.") && mime.ends_with(", mp4a.40.2\""), "{mime}");

        let mut frames = Command::new(&player);
        let original = frames.args(["-v", "error", "-i"]).arg(&input).args([
            "-map", "0:v:0", "-c:v", "copy", "-bsf:v", "hevc_mp4toannexb", "-f", "hevc", "pipe:1",
        ]).output().await.unwrap();
        assert!(original.status.success());
        let demux = |args: &'static [&'static str]| {
            let mut command = Command::new(&player);
            command.args(["-v", "error", "-i", "pipe:0"]).args(args)
                .stdin(Stdio::piped()).stdout(Stdio::piped());
            command.spawn().unwrap()
        };
        let mut exact_audio = ffmpeg_command(player.clone(), 0.0);
        exact_audio.args(["-protocol_whitelist", "file", "-i"]).arg(&input);
        output_args(&mut exact_audio, Some(1), true, true, VideoEncoder::Compatibility, None, Gpu::Other);
        let exact = exact_audio.output().await.unwrap();
        assert!(exact.status.success());
        let exact_mime = initial_mime(&exact.stdout).unwrap();
        assert!(exact_mime.ends_with(", ac-3\""), "{exact_mime}");
        let mut input_audio = Command::new(&player);
        let audio_args = &["-map", "0:a:1", "-c:a", "copy", "-f", "ac3", "pipe:1"];
        let original_audio = input_audio.args(["-v", "error", "-i"]).arg(&input)
            .args(audio_args).output().await.unwrap();
        assert!(original_audio.status.success());
        let mut remux_audio = demux(&["-map", "0:a:0", "-c:a", "copy", "-f", "ac3", "pipe:1"]);
        let mut stream = remux_audio.stdin.take().unwrap();
        let writer = tokio::spawn(async move { stream.write_all(&exact.stdout).await.unwrap(); });
        let remux_audio = remux_audio.wait_with_output().await.unwrap();
        writer.await.unwrap();
        assert!(remux_audio.status.success());
        assert_eq!(original_audio.stdout, remux_audio.stdout, "AC-3 packets changed");

        let mut video = demux(&["-map", "0:v:0", "-c:v", "copy", "-bsf:v", "hevc_mp4toannexb", "-f", "hevc", "pipe:1"]);
        let mut audio = demux(&["-map", "0:a:0", "-ac", "1", "-ar", "8000", "-f", "s16le", "pipe:1"]);
        for child in [&mut video, &mut audio] {
            let mut stdin = child.stdin.take().unwrap();
            let bytes = remux.stdout.clone();
            tokio::spawn(async move { stdin.write_all(&bytes).await.unwrap(); });
        }
        let copied = video.wait_with_output().await.unwrap();
        let decoded = audio.wait_with_output().await.unwrap();
        assert!(copied.status.success() && decoded.status.success());

        fn video_nals(bytes: &[u8]) -> Vec<&[u8]> {
            let offsets: Vec<_> = bytes.windows(3).enumerate().filter(|(_, marker)| *marker == [0, 0, 1])
                .map(|(index, _)| index).chain(std::iter::once(bytes.len())).collect();
            offsets.windows(2).filter_map(|range| {
                let mut nal = bytes.get(range[0] + 3..range[1])?;
                if nal.first()? & 0x7e > 62 { return None; }
                while nal.last() == Some(&0) { nal = &nal[..nal.len() - 1]; }
                Some(nal)
            }).collect()
        }
        let nals = video_nals(&original.stdout);
        assert!(!nals.is_empty());
        assert_eq!(nals, video_nals(&copied.stdout), "HEVC slice bytes changed");
        let samples: Vec<_> = decoded.stdout.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]])).collect();
        let measured = samples[1600..9600].windows(2).filter(|s| s[0] <= 0 && s[1] > 0).count() as f64;
        assert!((measured - 880.0).abs() < 4.0, "{measured} Hz");
        eprintln!("{mime}; {} identical HEVC slice NAL units; second audio track {measured} Hz", nals.len());
    }
}

#[cfg(all(windows,test))]
mod reservation_tests {
    use super::*;
    #[tokio::test]
    async fn closing_during_start_and_late_old_cleanup_leave_new_seek_intact() {
        let sessions = CinemaTranscodes::default();
        let first = sessions.reserve().await;
        sessions.stop(first).await;
        assert_eq!(sessions.slot.lock().await.requested, None);
        let next = sessions.reserve().await;
        sessions.stop(first).await;
        assert_eq!(sessions.slot.lock().await.requested, Some(next));
        let latest = sessions.reserve().await;
        assert_ne!(latest, next);
        sessions.stop(next).await;
        assert_eq!(sessions.slot.lock().await.requested, Some(latest));
    }
}