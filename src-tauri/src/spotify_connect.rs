use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering}},
    time::Duration,
};

use futures::StreamExt;
use rodio::Source;
use librespot::{
    connect::{ConnectConfig, LoadContextOptions, LoadRequest, LoadRequestOptions, Options as LoadOptions, PlayingTrack, QueueTrack, Spirc},
    core::{Session, SessionConfig, SpotifyUri, authentication::Credentials, error::ErrorKind},
    discovery::Discovery,
    metadata::{artist::ArtistsWithRole, audio::{AudioFileFormat, AudioItem, UniqueFields}},
    playback::{
        SAMPLE_RATE,
        audio_backend::{Sink, SinkError, SinkResult},
        config::{Bitrate, PlayerConfig},
        convert::Converter,
        decoder::AudioPacket,
        mixer::{self, MixerConfig},
        player::{Player, PlayerEvent},
    },
    protocol::authentication::AuthenticationType,
};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use tokio::sync::{mpsc, oneshot, watch};
use crate::spotify_equalizer::SpotifyEqualizer;
use crate::spotify_pcm::{PlaybackLevels, PlaybackMeter, StereoBands, Upmix, upmix_layout};

#[path = "spotify_web_player.rs"]
mod web_player;

const DEVICE_NAME: &str = "Aster";
const DISCOVERY_TIME: Duration = Duration::from_secs(120);
const PLAY_START_TIME: Duration = Duration::from_secs(20);
const CONNECT_TIME: Duration = Duration::from_secs(25);

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
enum Connection {
    #[default]
    Idle,
    Discovering,
    Connecting,
    Connected,
    Error,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SpotifyQuality {
    Medium,
    High,
    #[default]
    VeryHigh,
}

impl SpotifyQuality {
    fn bitrate(self) -> Bitrate {
        match self {
            Self::Medium => Bitrate::Bitrate96,
            Self::High => Bitrate::Bitrate160,
            Self::VeryHigh => Bitrate::Bitrate320,
        }
    }

    fn load(path: &Path) -> Self {
        std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    fn save(self, path: &Path) -> std::io::Result<()> {
        let temporary = path.with_extension("tmp");
        std::fs::write(&temporary, serde_json::to_vec(&self)?)?;
        std::fs::rename(temporary, path)
    }
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyStatus {
    state: Connection,
    registering: bool,
    saved: bool,
    error: Option<&'static str>,
}

/// When the position of the track was last told by the player, to know where it is between two tellings.
static POSITION_AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
fn position_told() { *POSITION_AT.lock().unwrap() = Some(std::time::Instant::now()); }
/// The beats of the last track asked about: Spotify's own analysis of it, the same its apps are given.
static BEATS: Mutex<Option<(String, Arc<Vec<f32>>)>> = Mutex::new(None);

/// Where the playing track is, and (when not already known to the asker) the seconds at which its beats fall.
#[derive(Clone, Serialize)]
pub struct TrackBeats {
    uri: String,
    position: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    beats: Option<Vec<f32>>,
}

#[derive(Clone, Default, Serialize)]
pub struct SpotifyMedia {
    #[serde(skip_serializing_if = "Option::is_none")]
    uri: Option<String>,
    pub app: &'static str,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub cover: Option<String>,
    pub playing: bool,
    /// Between two tracks, or the first is loading: nothing is heard yet, but nobody paused it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub starting: bool,
    pub elapsed: f64,
    pub duration: f64,
    #[serde(flatten)]
    metadata: SpotifyTrackMetadata,
}

#[derive(Clone, Serialize)]
struct SpotifyArtist {
    id: String,
    name: String,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct SpotifyTrackMetadata {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    artists: Vec<SpotifyArtist>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disc_number: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    track_number: Option<u32>,
}

impl SpotifyTrackMetadata {
    fn from_track(artists: &ArtistsWithRole, track_number: u32, disc_number: u32) -> Self {
        let mut seen = HashSet::new();
        let artists = artists.iter().filter_map(|artist| {
            if !matches!(&artist.id, SpotifyUri::Artist { .. }) || artist.name.trim().is_empty() { return None; }
            let id = artist.id.to_id().ok()?;
            seen.insert(id.clone()).then(|| SpotifyArtist { id, name: artist.name.clone() })
        }).collect();
        Self {
            artists,
            disc_number: (disc_number > 0).then_some(disc_number),
            track_number: (track_number > 0).then_some(track_number),
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyRecentTrack {
    uri: String,
    title: String,
    artist: String,
    album: Option<String>,
    cover: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration: Option<f64>,
    #[serde(flatten)]
    metadata: SpotifyTrackMetadata,
}

impl SpotifyRecentTrack {
    fn from_media(uri: String, media: &SpotifyMedia) -> Self {
        Self {
            uri, title: media.title.clone(), artist: media.artist.clone(),
            album: media.album.clone(), cover: media.cover.clone(),
            duration: (media.duration > 0.0).then_some(media.duration),
            metadata: media.metadata.clone(),
        }
    }
}

fn is_track_uri(uri: &str) -> bool {
    uri.strip_prefix("spotify:track:").is_some_and(|id| id.len() == 22 && id.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}


#[derive(Deserialize, Serialize)]
struct SavedSession {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_id: Option<String>,
    device_id: String,
    credentials: Credentials,
}


#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RepeatMode { #[default] Off, All, One }

#[derive(Clone, Copy, Serialize)]
pub struct PlayerControls { volume: f32, shuffle: bool, repeat: RepeatMode }

impl Default for PlayerControls {
    fn default() -> Self { Self { volume: 1.0, shuffle: false, repeat: RepeatMode::Off } }
}

#[derive(Clone, Copy, Deserialize)]
pub struct PlayerChange { volume: Option<f32>, shuffle: Option<bool>, repeat: Option<RepeatMode> }

fn apply_change(spirc: &Spirc, change: PlayerChange) -> Result<(), &'static str> {
    if let Some(volume) = change.volume.filter(|value| value.is_finite()) {
        spirc.set_volume((volume.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16).map_err(|_| "playback")?;
    }
    if let Some(shuffle) = change.shuffle { spirc.shuffle(shuffle).map_err(|_| "playback")?; }
    if let Some(repeat) = change.repeat {
        spirc.repeat(matches!(repeat, RepeatMode::All)).map_err(|_| "playback")?;
        spirc.repeat_track(matches!(repeat, RepeatMode::One)).map_err(|_| "playback")?;
    }
    Ok(())
}

#[derive(Default)]
struct Receiver {
    quality: SpotifyQuality,
    player: Option<Arc<Player>>,
    flow: Arc<SinkFlow>,
    pending_play: bool,
    selection: u64,
    /// The selection whose first track is still awaited: a refused key is then its own to answer.
    selecting: Option<u64>,
    /// The tracks last chosen, in the order of their list.
    chosen: Vec<String>,
    yielding: bool,
    home_session: Option<Session>,
    generation: u64,
    stop: Option<watch::Sender<bool>>,
    user_requested: bool,
    transport: Option<mpsc::UnboundedSender<Action>>,
    status: SpotifyStatus,
    media: SpotifyMedia,
    recent: Vec<SpotifyRecentTrack>,
    controls: PlayerControls,
}

impl Receiver {
    // The access point can close while the Connect driver is still waiting for its
    // next event. Registration alone does not mean this receiver can play a song.
    fn playback_error(&self) -> Option<&'static str> {
        if self.home_session.as_ref().is_some_and(Session::premium_required) {
            Some("premium-required")
        } else if self.home_session.as_ref().is_some_and(Session::is_invalid)
            || self.player.as_ref().is_some_and(|player| player.is_invalid())
            || self.transport.as_ref().is_some_and(|transport| transport.is_closed()) {
            Some("disconnected")
        } else {
            None
        }
    }
}

/// A track Spotify would not unlock for this account (its key refused for good) is not a missing track.
fn unavailable_reason() -> &'static str {
    if librespot::playback::player::KEY_REFUSED.swap(false, std::sync::atomic::Ordering::AcqRel) { "audio-key-refused" } else { "track-unavailable" }
}

// A Connect command acknowledges queue installation. Only the player's event
// for this request confirms playback. Ignore position changes and failed preloads.
async fn confirm_selection(
    mut events: mpsc::UnboundedReceiver<PlayerEvent>, selected: &SpotifyUri,
) -> Result<(), &'static str> {
    let mut request = None;
    while let Some(event) = events.recv().await {
        match event {
            PlayerEvent::PlayRequestIdChanged { play_request_id } => request = Some(play_request_id),
            PlayerEvent::Playing { track_id, play_request_id, .. } if request == Some(play_request_id) => {
                return if track_id == *selected { Ok(()) } else { Err("superseded") };
            }
            PlayerEvent::Unavailable { track_id, play_request_id }
                if request == Some(play_request_id) && track_id == *selected => return Err(unavailable_reason()),
            PlayerEvent::Paused { track_id, play_request_id, .. } | PlayerEvent::Stopped { track_id, play_request_id }
                if request == Some(play_request_id) && track_id == *selected => return Err("superseded"),
            // A transfer to another device also emits this event. Retry only if
            // the enclosing receiver independently confirms a broken connection.
            PlayerEvent::SessionDisconnected { .. } => return Err("superseded"),
            _ => {}
        }
    }
    Err("disconnected")
}

enum Action {
    Toggle,
    Pause,
    Play,
    Previous,
    Next,
    /// The web player plays for this account: Aster's own player stops being the device that plays.
    Yield,
    Replay { uris: Vec<String>, start_index: usize, send: oneshot::Sender<Result<(), &'static str>> },
    Change { change: PlayerChange, send: oneshot::Sender<Result<(), &'static str>> },
    Queue { change: Option<QueueChange>, send: oneshot::Sender<Result<Option<MusicQueue>, &'static str>> },
}

#[derive(Clone)]
pub struct SpotifyConnect {
    app: Option<tauri::AppHandle>,
    path: PathBuf,
    receiver: Arc<Mutex<Receiver>>,
    meter: Arc<Mutex<PlaybackMeter>>,
    preview_gain: Arc<AtomicU32>,
    quality_change: Arc<tokio::sync::Mutex<()>>,
}

impl SpotifyConnect {
    pub fn new(path: PathBuf) -> Self {
        let path = path.join("spotify-connect.bin");
        web_player::recall(&path);
        Self {
            app: None,
            receiver: Arc::new(Mutex::new(Receiver {
                status: SpotifyStatus { saved: path.is_file(), ..SpotifyStatus::default() },
                quality: SpotifyQuality::load(&path.with_file_name("spotify-quality")),
                ..Receiver::default()
            })),
            meter: Arc::new(Mutex::new(PlaybackMeter::default())),
            preview_gain: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            quality_change: Arc::new(tokio::sync::Mutex::new(())),
            path,
        }
    }

    pub fn with_app(mut self, app: tauri::AppHandle) -> Self { self.app = Some(app); self }

    pub(crate) fn set_preview_gain(&self, gain: f32) {
        self.preview_gain.store(gain.to_bits(), Ordering::Relaxed);
        if web_player::active() { web_player::volume(self.receiver.lock().unwrap().controls.volume * gain); }
    }

    pub(crate) fn yield_output(&self) {
        let mut receiver = self.receiver.lock().unwrap();
        if receiver.media.playing || receiver.pending_play {
            receiver.yielding = true;
            if web_player::active() { web_player::pause(); }
            else if let Some(transport) = &receiver.transport { let _ = transport.send(Action::Pause); }
        }
    }

    pub(crate) fn home_session(&self) -> Option<Session> {
        let receiver = self.receiver.lock().unwrap();
        if matches!(receiver.status.state, Connection::Connected) { receiver.home_session.clone() } else { None }
    }

    pub fn status(&self) -> SpotifyStatus {
        self.receiver.lock().unwrap().status.clone()
    }

    pub async fn quality(&self, quality: Option<SpotifyQuality>) -> Result<SpotifyQuality, &'static str> {
        let Some(quality) = quality else { return Ok(self.receiver.lock().unwrap().quality); };
        self.set_quality(quality).await.map(|_| quality)
    }

    async fn set_quality(&self, quality: SpotifyQuality) -> Result<Option<usize>, &'static str> {
        let _change = self.quality_change.lock().await;
        let (previous, player) = {
            let receiver = self.receiver.lock().unwrap();
            (receiver.quality, receiver.player.clone())
        };
        if quality == previous { return Ok(None); }
        let mut rate = None;
        if let Some(player) = &player {
            rate = tokio::time::timeout(Duration::from_secs(8), player.set_bitrate(quality.bitrate()))
                .await.map_err(|_| "Spotify took too long to apply the playback quality")??;
        }
        if quality.save(&self.path.with_file_name("spotify-quality")).is_err() {
            if let Some(player) = player {
                let _ = tokio::time::timeout(Duration::from_secs(8), player.set_bitrate(previous.bitrate())).await;
            }
            return Err("The Spotify playback quality could not be saved");
        }
        self.receiver.lock().unwrap().quality = quality;
        if let Some(rate) = rate {
            crate::log::info(&format!("Spotify playback quality {quality:?}, received {rate} kbit/s"));
        }
        Ok(rate)
    }

    /// Andrea, 22 Dec: the mascot keeps time as the cat of spicetify-cat-jam-synced does, from the beats
    /// Spotify itself has for the track. An empty list means Spotify gave none: the beat is then listened for.
    pub async fn beats(&self, known: Option<String>) -> Option<TrackBeats> {
        let (uri, position) = {
            let receiver = self.receiver.lock().unwrap();
            if !matches!(receiver.status.state, Connection::Connected) || !receiver.media.playing { return None; }
            let since = POSITION_AT.lock().unwrap().map_or(0.0, |at| at.elapsed().as_secs_f64());
            (receiver.media.uri.clone()?, receiver.media.elapsed + since.min(3.0))
        };
        if known.as_deref() == Some(uri.as_str()) { return Some(TrackBeats { uri, position, beats: None }); }
        let cached = BEATS.lock().unwrap().as_ref().filter(|(of, _)| *of == uri).map(|(_, beats)| beats.clone());
        let beats = match cached {
            Some(beats) => beats,
            None => {
                let id = uri.strip_prefix("spotify:track:")?.to_owned();
                if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_alphanumeric()) { return None; }
                let session = self.home_session()?;
                let address = format!("/audio-attributes/v1/audio-analysis/{id}?format=json");
                let read = tokio::time::timeout(Duration::from_secs(6),
                    session.spclient().request_as_json(&reqwest::Method::GET, &address, None, None)).await;
                let beats: Vec<f32> = match read {
                    Ok(Ok(body)) => serde_json::from_slice::<serde_json::Value>(&body).ok().and_then(|analysis| Some(
                        analysis.get("beats")?.as_array()?.iter()
                            .filter_map(|beat| beat.get("start")?.as_f64().map(|start| start as f32)).collect())).unwrap_or_default(),
                    Ok(Err(error)) => { crate::log::warn(&format!("Spotify beats: not given ({error})")); Vec::new() }
                    Err(_) => { crate::log::warn("Spotify beats: no answer in time"); Vec::new() }
                };
                crate::log::info(&format!("Spotify beats: {} read for the track", beats.len()));
                let beats = Arc::new(beats);
                *BEATS.lock().unwrap() = Some((uri.clone(), beats.clone()));
                beats
            }
        };
        Some(TrackBeats { uri, position, beats: Some(beats.to_vec()) })
    }

    pub fn playback_levels(&self) -> PlaybackLevels {
        if !self.receiver.lock().unwrap().media.playing { return PlaybackLevels::default(); }
        self.meter.lock().unwrap().read()
    }

    fn load(&self) -> Option<SavedSession> {
        if std::fs::metadata(&self.path).ok()?.len() > 32768 {
            return None;
        }
        let sealed = std::fs::read_to_string(&self.path).ok()?;
        let plain = crate::store::secret::open_sealed(&sealed)?;
        serde_json::from_str(&plain).ok()
    }

    fn save(&self, saved: &SavedSession) -> bool {
        let Some(sealed) = serde_json::to_string(saved).ok().and_then(|text| crate::store::secret::seal(&text)) else {
            return false;
        };
        let Some(parent) = self.path.parent() else { return false; };
        let temporary = self.path.with_extension("new");
        if std::fs::create_dir_all(parent).and_then(|_| std::fs::write(&temporary, sealed)).is_err() {
            return false;
        }
        if std::fs::rename(&temporary, &self.path).is_ok() {
            true
        } else {
            let _ = std::fs::remove_file(temporary);
            false
        }
    }

    pub fn restore(&self) {
        self.prepare_playback();
    }

    pub(crate) fn prepare_playback(&self) -> SpotifyStatus {
        self.start(false, None)
    }

    pub fn pair(&self) -> SpotifyStatus {
        self.start(true, None)
    }

    pub async fn authorize_playback(&self, client_id: String, token: String) -> Result<(), &'static str> {
        let random = SessionConfig::default().device_id;
        let session = SavedSession {
            client_id: Some(client_id),
            device_id: format!("{:x}", Sha1::digest(random.as_bytes())),
            credentials: Credentials::with_access_token(token),
        };
        self.start(false, Some(session));
        let until = tokio::time::Instant::now() + CONNECT_TIME * 2 + Duration::from_secs(3);
        loop {
            let status = self.status();
            match status.state {
                Connection::Connected => return Ok(()),
                Connection::Connecting if tokio::time::Instant::now() < until => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                _ => return Err(status.error.unwrap_or("spotify-profile-authorization")),
            }
        }
    }

    fn start(&self, user_requested: bool, authorized: Option<SavedSession>) -> SpotifyStatus {
        let mut receiver = self.receiver.lock().unwrap();
        let fresh = authorized.is_some();
        let stale = if matches!(receiver.status.state, Connection::Connected) { receiver.playback_error() } else { None };
        if fresh || stale.is_some() {
            if let Some(error) = stale {
                crate::log::warn(&format!("Spotify Connect: retiring stale receiver ({error})"));
                receiver.status.state = Connection::Error;
                receiver.status.error = Some(error);
            }
            // Invalidate callbacks even when there is no usable saved session.
            receiver.generation += 1;
            receiver.pending_play = false;
            receiver.yielding = false;
            if let Some(stop) = receiver.stop.take() { let _ = stop.send(true); }
            receiver.home_session = None;
            receiver.transport = None;
            receiver.player = None;
            if fresh { receiver.recent.clear(); }
            receiver.media = SpotifyMedia::default();
        } else if receiver.stop.is_some() || matches!(receiver.status.state, Connection::Connected) {
            return receiver.status.clone();
        }
        let saved = authorized.or_else(|| self.load());
        let try_saved = fresh || (saved.is_some() && !matches!(receiver.status.error, Some("authentication" | "premium-required")));
        // A silent resume never starts discovery and preserves an explicit rejection.
        if !try_saved && !user_requested {
            return receiver.status.clone();
        }
        let (stop, stopped) = watch::channel(false);
        receiver.generation += 1;
        let generation = receiver.generation;
        receiver.stop = Some(stop);
        receiver.user_requested = user_requested;
        receiver.status.state = if try_saved { Connection::Connecting } else { Connection::Discovering };
        receiver.status.registering = false;
        receiver.status.error = None;
        let service = self.clone();
        tauri::async_runtime::spawn(async move {
            let restored = if try_saved {
                Some(service.run(generation, saved.as_ref(), false, stopped.clone()).await)
            } else {
                None
            };
            let result = if should_discover(user_requested, restored) && !*stopped.borrow() {
                service.discover(generation, saved.as_ref(), stopped.clone()).await
            } else {
                restored.unwrap_or(Ok(()))
            };
            service.update(generation, |receiver| {
                let result = if *stopped.borrow() { Ok(()) } else { result };
                receiver.stop = None;
                receiver.user_requested = false;
                receiver.home_session = None;
                receiver.transport = None;
                receiver.player = None;
                receiver.media = SpotifyMedia::default();
                receiver.status.state = if result.is_err() { Connection::Error } else { Connection::Idle };
                receiver.status.registering = false;
                receiver.status.error = result.err();
            });
        });
        receiver.status.clone()
    }

    pub fn stop(&self) {
        web_player::shut(self.app.as_ref());
        if let Some(stop) = self.receiver.lock().unwrap().stop.as_ref() {
            let _ = stop.send(true);
        }
    }

    pub fn cancel(&self) {
        let receiver = self.receiver.lock().unwrap();
        if receiver.user_requested && matches!(receiver.status.state, Connection::Discovering | Connection::Connecting) {
            if let Some(stop) = &receiver.stop { let _ = stop.send(true); }
        }
    }

    pub fn disconnect(&self) -> Result<SpotifyStatus, &'static str> {
        let mut receiver = self.receiver.lock().unwrap();
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("credential-storage"),
        }
        web_player::forget(&self.path, self.app.as_ref());
        if let Some(stop) = receiver.stop.take() { let _ = stop.send(true); }
        receiver.generation += 1;
        receiver.user_requested = false;
        receiver.recent.clear();
        receiver.status = SpotifyStatus::default();
        receiver.media = SpotifyMedia::default();
        receiver.home_session = None;
        receiver.transport = None;
        receiver.player = None;
        Ok(receiver.status.clone())
    }

    pub fn media(&self, action: Option<&str>, cover: bool) -> Result<Option<SpotifyMedia>, &'static str> {
        let mut receiver = self.receiver.lock().unwrap();
        let Some(transport) = receiver.transport.clone() else { return Ok(None); };
        if !matches!(receiver.status.state, Connection::Connected) || receiver.media.title.is_empty() {
            return Ok(None);
        }
        let command = match action {
            Some("toggle") => Some(Action::Toggle),
            Some("pause") => receiver.media.playing.then_some(Action::Pause),
            Some("play") => (!receiver.media.playing).then_some(Action::Play),
            Some("previous") => Some(Action::Previous),
            Some("next") => Some(Action::Next),
            None => None,
            _ => return Err("playback"),
        };
        if let Some(command) = command {
            if web_player::active() {
                // The page plays for this account: its buttons are pressed instead of the receiver's.
                receiver.yielding = false;
                if let Some(action) = action { web_player::press(action); }
            } else {
                if matches!(&command, Action::Play | Action::Next | Action::Previous) || matches!(&command, Action::Toggle) && !receiver.media.playing { receiver.pending_play = true; receiver.yielding = false; }
                transport.send(command).map_err(|_| "playback")?;
            }
        }
        let mut media = receiver.media.clone();
        media.starting = !media.playing && receiver.pending_play && !receiver.yielding;
        if !cover { media.cover = None; }
        Ok(Some(media))
    }



    pub async fn player(&self, change: Option<PlayerChange>) -> Result<Option<PlayerControls>, &'static str> {
        let reply = {
            let receiver = self.receiver.lock().unwrap();
            let Some(transport) = receiver.transport.as_ref() else { return Ok(None); };
            let Some(change) = change else { return Ok(Some(receiver.controls)); };
            if web_player::active() {
                drop(receiver);
                return Ok(Some(self.web_change(change)));
            }
            let (send, reply) = oneshot::channel();
            transport.send(Action::Change { change, send }).map_err(|_| "playback")?;
            reply
        };
        tokio::time::timeout(Duration::from_secs(3), reply).await.map_err(|_| "playback")?.map_err(|_| "playback")??;
        Ok(Some(self.receiver.lock().unwrap().controls))
    }


    pub async fn queue(&self, change: Option<QueueChange>) -> Result<Option<MusicQueue>, &'static str> {
        if web_player::active() { return self.web_queue(change).await; }
        let reply = {
            let mut receiver = self.receiver.lock().unwrap();
            let Some(transport) = receiver.transport.clone() else { return Ok(None); };
            let (send, reply) = oneshot::channel();
            if change.as_ref().is_some_and(|c| c.action == "jump") { receiver.pending_play = true; receiver.yielding = false; }
            transport.send(Action::Queue { change, send }).map_err(|_| "playback")?;
            reply
        };
        tokio::time::timeout(Duration::from_secs(11), reply).await.map_err(|_| "playback")?.map_err(|_| "playback")?
    }

    pub fn recent(&self) -> Vec<SpotifyRecentTrack> {
        let receiver = self.receiver.lock().unwrap();
        receiver.recent.clone()
    }

    pub async fn replay(&self, uri: String) -> Result<(), &'static str> {
        self.start_selection(vec![uri], 0, true).await
    }

    pub async fn play_catalog(&self, uris: Vec<String>, start_index: usize, shuffle: Option<bool>) -> Result<(), &'static str> {
        // «Play all» and «Shuffle play» say which order they want; a track picked from a list keeps the one in force.
        if let Some(shuffle) = shuffle { self.receiver.lock().unwrap().controls.shuffle = shuffle; }
        self.start_selection(uris, start_index, false).await
    }

    async fn start_selection(&self, uris: Vec<String>, start_index: usize, recent: bool) -> Result<(), &'static str> {
        if start_index >= uris.len() || uris.len() > 10_000 || !uris.iter().all(|uri| is_track_uri(uri)) {
            return Err("playback");
        }
        let selected = SpotifyUri::from_uri(&uris[start_index]).map_err(|_| "playback")?;
        if recent && !self.receiver.lock().unwrap().recent.iter().any(|track| track.uri == uris[start_index]) {
            return Err("playback");
        }
        let from_web = web_player::active() && web_player::leave(&self.path);
        if web_player::active() { return self.start_on_web(uris, start_index).await; }
        let again = uris.clone();
        let (generation, request, events, reply) = {
            let mut receiver = self.receiver.lock().unwrap();
            if let Some(error) = receiver.playback_error() { return Err(error); }
            let transport = receiver.transport.as_ref().ok_or("disconnected")?;
            // Subscribe before dispatch. A previously buffered track can start without Loading.
            let events = receiver.player.as_ref().ok_or("disconnected")?.get_player_event_channel();
            if from_web {
                // The volume may have been changed while the page played.
                let change = PlayerChange { volume: Some(receiver.controls.volume), shuffle: None, repeat: None };
                let _ = transport.send(Action::Change { change, send: oneshot::channel().0 });
            }
            let (send, reply) = oneshot::channel();
            transport.send(Action::Replay { uris, start_index, send }).map_err(|_| "disconnected")?;
            receiver.pending_play = true;
            receiver.yielding = false;
            receiver.selection = receiver.selection.wrapping_add(1);
            receiver.selecting = Some(receiver.selection);
            receiver.chosen = again.clone();
            (receiver.generation, receiver.selection, events, reply)
        };
        let started = std::time::Instant::now();
        let result = tokio::time::timeout(PLAY_START_TIME, async {
            reply.await.map_err(|_| "disconnected")??;
            confirm_selection(events, &selected).await
        }).await.unwrap_or(Err("playback-timeout"));
        let outcome = {
            let mut receiver = self.receiver.lock().unwrap();
            if receiver.selecting == Some(request) { receiver.selecting = None; }
            if receiver.generation != generation || receiver.selection != request {
                return Err("superseded");
            }
            result.map_err(|error| {
                let error = receiver.playback_error().unwrap_or(error);
                if error != "superseded" {
                    crate::log::warn(&format!("Spotify Connect: selection {error} after {} ms", started.elapsed().as_millis()));
                    receiver.pending_play = false;
                }
                error
            })
        };
        if outcome == Err("audio-key-refused") {
            // Spotify refuses this account to Aster's own player: its web player plays the same
            // selection, in a page that is never shown.
            web_player::turn_on(&self.path);
            self.yield_to_web();
            return self.start_on_web(again, start_index).await;
        }
        // Aster's own player plays: the page of the reserve is not needed.
        if let (Ok(()), false, Some(app)) = (&outcome, web_player::active(), &self.app) { crate::spotify_web::close_player(app); }
        outcome
    }

    /// Aster's own player was given the whole selection and, refused track after track, would go on
    /// skipping through it as the account's playing device, taking playback away from the page each time
    /// (UK report, 23 Dec: «it just infinitely keeps skipping»). It is stopped and steps back.
    fn yield_to_web(&self) {
        let mut receiver = self.receiver.lock().unwrap();
        receiver.pending_play = false;
        receiver.yielding = false;
        if let Some(player) = &receiver.player { player.stop(); }
        if let Some(transport) = &receiver.transport { let _ = transport.send(Action::Yield); }
        crate::log::info("Spotify Connect: own player stopped, the web player is the one that plays");
    }

    /// The key of a track was refused while the list went on by itself, or after «Next»: the web player
    /// takes the list up from that very track. Without this the player ran through the whole list, a track
    /// every second and a half (Andrea, 24 Dec).
    async fn hand_to_web(self, spirc: Arc<Spirc>, refused: String, request: u64) {
        let queue = tokio::time::timeout(Duration::from_secs(1), spirc.queue_snapshot()).await.ok().and_then(Result::ok).unwrap_or_default();
        let (list, at) = {
            let receiver = self.receiver.lock().unwrap();
            // Something else was chosen meanwhile: that selection finds its own way.
            if receiver.selection != request || web_player::active() { return; }
            let recent: HashSet<&str> = receiver.recent.iter().map(|track| track.uri.as_str()).collect();
            let upcoming: Vec<(String, bool)> = queue.current.into_iter().chain(queue.next).map(|track| (track.uri, track.user_queued)).collect();
            web_player::taken_up(&receiver.chosen, &refused, upcoming, receiver.controls.shuffle, &recent)
        };
        crate::log::warn("Spotify Connect: key refused while the list was playing, the web player goes on from the same track");
        web_player::turn_on(&self.path);
        self.yield_to_web();
        if let Err(error) = self.play_order(list, at).await {
            if error == "superseded" { return; }
            crate::log::warn(&format!("Spotify Connect: the web player did not take the list up ({error})"));
            self.receiver.lock().unwrap().media.playing = false;
            if let Some(app) = &self.app { let _ = tauri::Emitter::emit(app, "spotify-media-changed", ()); }
        }
    }

    fn update(&self, generation: u64, update: impl FnOnce(&mut Receiver)) {
        let mut receiver = self.receiver.lock().unwrap();
        if receiver.generation == generation {
            update(&mut receiver);
        }
    }

    async fn discover(&self, generation: u64, saved: Option<&SavedSession>, mut stopped: watch::Receiver<bool>) -> Result<(), &'static str> {
        if *stopped.borrow() { return Ok(()); }
        self.update(generation, |receiver| {
            receiver.status.state = Connection::Discovering;
            receiver.status.registering = false;
        });
        let blocked = tokio::select! {
            biased;
            _ = stopped.changed() => return Ok(()),
            result = tauri::async_runtime::spawn_blocking(crate::spotify_network::needs_manual_permission) => result.unwrap_or(false),
        };
        if blocked {
            crate::log::warn("Spotify Connect: discovery blocked by network permissions");
            return Err("network-permission");
        }
        self.update(generation, |receiver| receiver.recent.clear());
        self.run(generation, saved, true, stopped).await
    }

    async fn run(&self, generation: u64, saved: Option<&SavedSession>, discover: bool, mut stopped: watch::Receiver<bool>) -> Result<(), &'static str> {
        if *stopped.borrow() { return Ok(()); }
        let mut config = SessionConfig::default();
        let authorized_client = saved.and_then(|s| s.client_id.clone()).filter(|_| !discover);
        if let Some(id) = &authorized_client { config.client_id = id.clone(); }
        config.device_id = match saved {
            Some(saved) => saved.device_id.clone(),
            None => format!("{:x}", Sha1::digest(config.device_id.as_bytes())),
        };
        let credentials = if discover {
            crate::log::info("Spotify Connect: starting local discovery");
            let mut discovery = Discovery::builder(config.device_id.clone(), config.client_id.clone())
                .name(DEVICE_NAME).launch().map_err(|_| {
                    crate::log::warn("Spotify Connect: discovery could not start");
                    "discovery"
                })?;
            let found = tokio::select! {
                biased;
                _ = stopped.changed() => None,
                result = tokio::time::timeout(DISCOVERY_TIME, discovery.next()) => Some(result),
            };
            discovery.shutdown().await;
            let Some(found) = found else { return Ok(()); };
            let credentials = found.map_err(|_| {
                crate::log::warn("Spotify Connect: pairing did not complete before discovery timeout");
                "pairing-timeout"
            })?.ok_or_else(|| {
                crate::log::warn("Spotify Connect: discovery stopped before pairing");
                "discovery"
            })?;
            crate::log::info("Spotify Connect: received pairing request");
            credentials
        } else {
            saved.ok_or("authentication")?.credentials.clone()
        };
        self.update(generation, |receiver| receiver.status.state = Connection::Connecting);
        let device_id = config.device_id.clone();
        // Songs already played keep their key, so they play even while Spotify refuses new keys.
        librespot::core::audio_key::use_key_file(self.path.with_file_name("spotify-keys"));
        let session = Session::new(config, None);
        let mixer = mixer::find(None).ok_or("audio-output")?(MixerConfig::default()).map_err(|_| "audio-output")?;
        let meter = self.meter.clone();
        let preview_gain = self.preview_gain.clone();
        let player = {
            let mut receiver = self.receiver.lock().unwrap();
            if receiver.generation != generation { return Ok(()); }
            // A previous output can still be draining when the next receiver starts.
            receiver.flow = Arc::default();
            let flow = receiver.flow.clone();
            let player = Player::new(
                PlayerConfig { bitrate: receiver.quality.bitrate(), position_update_interval: Some(Duration::from_secs(1)), ..PlayerConfig::default() },
                session.clone(),
                mixer.get_soft_volume(),
                move || Box::new(AudioSink { meter, flow, preview_gain: Some(preview_gain), ..AudioSink::default() }),
            );
            receiver.player = Some(player.clone());
            player
        };
        let mut events = player.get_player_event_channel();
        let mut config = ConnectConfig { name: DEVICE_NAME.into(), ..ConnectConfig::default() };
        if let Some(volume) = crate::music_volume::load(&self.path.with_file_name("spotify-volume")) {
            config.initial_volume = (volume * f64::from(u16::MAX)).round() as u16;
        }
        self.update(generation, |receiver| receiver.controls.volume = f32::from(config.initial_volume) / f32::from(u16::MAX));
        let mode = if discover { "pair" } else { "restore" };
        crate::log::info(&format!("Spotify Connect {mode}: opening session"));
        let connection = tokio::select! {
            biased;
            _ = stopped.changed() => { session.shutdown(); return Ok(()); },
            _ = session.wait_until_premium_required() => return Err("premium-required"),
            result = tokio::time::timeout(CONNECT_TIME, Spirc::new(config, session.clone(), credentials, player, mixer)) => result,
        };
        let connection = connection
            .map_err(|_| "connection-timeout")
            .and_then(|result| result.map_err(|error| connection_failure(error.kind)));
        let (spirc, driver) = match connection {
            Ok(ready) => ready,
            Err(error) => {
                let error = if session.premium_required() { "premium-required" } else { error };
                crate::log::warn(&format!("Spotify Connect {mode}: session {error}"));
                session.shutdown();
                return Err(error);
            }
        };
        let spirc = Arc::new(spirc);
        let queue_metadata = TrackCache::default();
        let (transport, mut commands) = mpsc::unbounded_channel();
        tokio::pin!(driver);
        let registration = spirc.wait_for_registration();
        tokio::pin!(registration);
        self.update(generation, |receiver| receiver.status.registering = true);
        let deadline = tokio::time::sleep(CONNECT_TIME);
        tokio::pin!(deadline);
        let mut connected = false;
        let mut loading: Option<(u64, std::time::Instant)> = None;
        let mut silence = silence::Watch::default();
        let mut silence_tick = tokio::time::interval(Duration::from_secs(4));
        silence_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let outcome = loop {
            tokio::select! {
                biased;
                _ = stopped.changed() => {
                    let _ = spirc.shutdown();
                    let _ = tokio::time::timeout(Duration::from_secs(2), &mut driver).await;
                    break Ok(());
                },
                _ = session.wait_until_premium_required() => break Err("premium-required"),
                _ = &mut deadline, if !connected => break Err("connection-timeout"),
                _ = &mut driver => break Err("disconnected"),
                _ = silence_tick.tick(), if connected => {
                    let category = {
                        let receiver = self.receiver.lock().unwrap_or_else(|e| e.into_inner());
                        let playing = receiver.generation == generation && receiver.media.playing &&
                            !receiver.pending_play && !receiver.yielding && !web_player::active();
                        silence.observe(std::time::Instant::now(), playing, receiver.flow.snapshot(), receiver.controls.volume)
                    };
                    if let Some(category) = category {
                        crate::log::warn(&format!("Spotify Connect: playback observation {category}"));
                    }
                },
                registered = &mut registration, if !connected => {
                    if session.premium_required() { break Err("premium-required"); }
                    if !registered { break Err("disconnected"); }
                    let credentials = Credentials {
                        username: Some(session.username()),
                        auth_type: AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS,
                        auth_data: session.auth_data(),
                    };
                    self.update(generation, |receiver| {
                        if *stopped.borrow() { return; }
                        receiver.status.saved = self.save(&SavedSession { client_id: authorized_client.clone(), device_id: device_id.clone(), credentials });
                        receiver.status.state = Connection::Connected;
                        receiver.status.registering = false;
                        receiver.status.error = if receiver.status.saved { None } else { Some("credential-storage") };
                        receiver.home_session = Some(session.clone());
                        receiver.pending_play = false; receiver.yielding = false;
                        receiver.transport = Some(transport.clone());
                    });
                    crate::log::info(&format!("Spotify Connect {mode}: registration acknowledged"));
                    connected = true;
                    // The web player's page takes seconds to open: made ready before the first track.
                    if let (true, Some(app)) = (web_player::active(), self.app.clone()) {
                        tauri::async_runtime::spawn(async move { let _ = crate::spotify_web::player_window(&app); });
                    }
                },
                event = events.recv() => match event {
                    None => break Err("disconnected"),

                    Some(PlayerEvent::VolumeChanged { volume }) =>
                        self.update(generation, |receiver| receiver.controls.volume = f32::from(volume) / f32::from(u16::MAX)),
                    Some(PlayerEvent::ShuffleChanged { shuffle }) =>
                        self.update(generation, |receiver| receiver.controls.shuffle = shuffle),
                    Some(PlayerEvent::RepeatChanged { context, track }) => self.update(generation, |receiver| {
                        receiver.controls.repeat = if track { RepeatMode::One } else if context { RepeatMode::All } else { RepeatMode::Off };
                    }),
                    // The web player plays for this account: what Aster's own player says no longer
                    // describes what is heard (it is told it stopped when the page takes over).
                    // Asked to load a track all the same (chosen as the device from a phone): it steps back again.
                    Some(PlayerEvent::Loading { .. }) if web_player::active() => {
                        crate::log::info("Spotify Connect: own player asked to play while the web player plays, it steps back");
                        let _ = spirc.disconnect(true);
                    }
                    Some(_) if web_player::active() => {}
                    Some(event) => {
                      // A pause, seek or track switch can begin and end between two samples.
                      if matches!(&event, PlayerEvent::Loading { .. } | PlayerEvent::TrackChanged { .. } |
                          PlayerEvent::Playing { .. } | PlayerEvent::Paused { .. } | PlayerEvent::Seeked { .. } |
                          PlayerEvent::Stopped { .. } | PlayerEvent::EndOfTrack { .. } | PlayerEvent::SessionDisconnected { .. }) {
                          silence = silence::Watch::default();
                      }
                      // Only the active load can fail this request. A failed preload may
                      // arrive while the current song is playing.
                      let mut unavailable = false;
                      match &event {
                          PlayerEvent::Loading { play_request_id, .. } => {
                              loading = Some((*play_request_id, std::time::Instant::now()));
                              crate::log::info("Spotify Connect: track loading");
                          }
                          PlayerEvent::Playing { play_request_id, .. } |
                          PlayerEvent::Unavailable { play_request_id, .. } |
                          PlayerEvent::Paused { play_request_id, .. } |
                          PlayerEvent::Stopped { play_request_id, .. } => {
                              if let Some((_, start)) = loading.filter(|(id, _)| id == play_request_id) {
                                  loading = None;
                                  let ms = start.elapsed().as_millis();
                                  match &event {
                                      PlayerEvent::Playing { .. } => crate::log::info(&format!("Spotify Connect: playing after {ms} ms")),
                                      PlayerEvent::Unavailable { .. } => {
                                          unavailable = true;
                                          crate::log::warn(&format!("Spotify Connect: track unavailable after {ms} ms"));
                                      }
                                      _ => crate::log::info(&format!("Spotify Connect: load interrupted after {ms} ms")),
                                  }
                              }
                          }
                          PlayerEvent::SessionDisconnected { .. } => loading = None,
                          _ => {}
                      }
                      if let (true, PlayerEvent::Unavailable { track_id, .. }) = (unavailable, &event) {
                          let (selecting, yielding, request) = {
                              let receiver = self.receiver.lock().unwrap();
                              (receiver.selecting.is_some(), receiver.yielding, receiver.selection)
                          };
                          if !selecting && unavailable_reason() == "audio-key-refused" {
                              if let Some(uri) = track_id.to_uri().ok().filter(|uri| is_track_uri(uri)) {
                                  if yielding {
                                      // Another player has the sound: nothing is to start, nor to be skipped.
                                      web_player::turn_on(&self.path);
                                      self.yield_to_web();
                                  } else {
                                      tauri::async_runtime::spawn(self.clone().hand_to_web(spirc.clone(), uri, request));
                                  }
                              }
                          }
                      }
                      let _switch = crate::music_exclusive::SWITCH.lock().unwrap();
                      let mut claim = false;
                      // What the player shows changed: the page is told now, without waiting for its next poll.
                      let shown = unavailable || matches!(&event, PlayerEvent::TrackChanged { .. } | PlayerEvent::Playing { .. } |
                          PlayerEvent::Paused { .. } | PlayerEvent::Stopped { .. } | PlayerEvent::Seeked { .. });
                      self.update(generation, |receiver| {
                        if matches!(&event, PlayerEvent::Loading { .. }) { receiver.pending_play = true; }
                        if unavailable || matches!(&event, PlayerEvent::Paused { .. } | PlayerEvent::Stopped { .. } | PlayerEvent::SessionDisconnected { .. }) { receiver.pending_play = false; receiver.yielding = false; }
                        if matches!(&event, PlayerEvent::Playing { .. }) {
                            receiver.pending_play = false;
                            if receiver.yielding { if let Some(tx) = &receiver.transport { let _ = tx.send(Action::Pause); } return; }
                        }
                        let started = matches!(&event, PlayerEvent::Playing { .. }) && !receiver.media.playing;
                        update_media(&mut receiver.media, event);
                        if started {
                            claim = true;
                            let media = &receiver.media;
                            if let Some(uri) = media.uri.as_ref().filter(|uri| is_track_uri(uri)) {
                                let track = SpotifyRecentTrack::from_media(uri.clone(), media);
                                receiver.recent.retain(|previous| previous.uri != track.uri);
                                receiver.recent.insert(0, track);
                                receiver.recent.truncate(24);
                            }
                        }
                      });
                      if claim { if let Some(app) = &self.app { crate::music_exclusive::spotify_started(app); } }
                      if shown { if let Some(app) = &self.app { let _ = tauri::Emitter::emit(app, "spotify-media-changed", ()); } }
                    },
                },
                Some(action) = commands.recv() => {
                    let _ = match action {
                        Action::Toggle => spirc.play_pause(),
                        Action::Pause => spirc.pause(),
                        Action::Play => spirc.play(),
                        Action::Previous => spirc.prev(),
                        Action::Next => spirc.next(),
                        Action::Yield => spirc.disconnect(true),
                        Action::Queue { change, send } => {
                            let (spirc, session, cache) = (spirc.clone(), session.clone(), queue_metadata.clone());
                            // The Connect driver must keep polling while this request awaits its reply.
                            tauri::async_runtime::spawn(async move {
                                let _ = send.send(read_queue(spirc, session, cache, change).await);
                            });
                            Ok(())
                        }
                        Action::Change { change, send } => {
                            let result = apply_change(&spirc, change);
                            if result.is_ok() {
                                // Kept at once: the answer to this very request must not read the old value back.
                                self.update(generation, |receiver| {
                                    if let Some(shuffle) = change.shuffle { receiver.controls.shuffle = shuffle; }
                                    if let Some(repeat) = change.repeat { receiver.controls.repeat = repeat; }
                                });
                                if let Some(level) = change.volume.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0)) {
                                    self.update(generation, |receiver| receiver.controls.volume = level);
                                    crate::music_volume::save(&self.path.with_file_name("spotify-volume"), f64::from(level));
                                }
                            }
                            let _ = send.send(result);
                            Ok(())
                        },
                        Action::Replay { uris, start_index, send } => {
                            if send.is_closed() { continue; }
                            // A new selection keeps the shuffle and repeat the player shows, as local music does.
                            let controls = self.receiver.lock().unwrap().controls;
                            let result = spirc.load_selected(LoadRequest::from_tracks(uris, LoadRequestOptions {
                                start_playing: true, playing_track: Some(PlayingTrack::Index(start_index as u32)),
                                context_options: Some(LoadContextOptions::Options(LoadOptions {
                                    shuffle: controls.shuffle,
                                    repeat: matches!(controls.repeat, RepeatMode::All),
                                    repeat_track: matches!(controls.repeat, RepeatMode::One),
                                })),
                                ..LoadRequestOptions::default()
                            }));
                            match result {
                                Ok(loaded) => {
                                    // Wait for the driver's actual load without blocking its polling.
                                    tauri::async_runtime::spawn(async move {
                                        let result = match tokio::time::timeout(Duration::from_secs(8), loaded).await {
                                            Ok(Ok(Ok(()))) => Ok(()),
                                            Ok(Ok(Err(_))) => Err("selection-rejected"),
                                            Ok(Err(_)) => Err("disconnected"),
                                            Err(_) => Err("selection-timeout"),
                                        };
                                        let _ = send.send(result);
                                    });
                                }
                                Err(_) => { let _ = send.send(Err("playback")); }
                            }
                            Ok(())
                        }
                    };
                },
            }
        };
        let outcome = if session.premium_required() && outcome.is_err() { Err("premium-required") } else { outcome };
        if let Err(error) = outcome {
            let phase = if connected { "receiver" } else { "registration" };
            crate::log::warn(&format!("Spotify Connect {mode}: {phase} {error}"));
        }
        session.shutdown();
        // A terminal status can stop polling the driver before its normal Dealer cleanup.
        let _ = tokio::time::timeout(Duration::from_secs(2), session.dealer().close()).await;
        outcome
    }
}

fn connection_failure(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::Unauthenticated | ErrorKind::PermissionDenied => "authentication",
        ErrorKind::DeadlineExceeded => "connection-timeout",
        _ => "disconnected",
    }
}

fn should_discover(user_requested: bool, restored: Option<Result<(), &'static str>>) -> bool {
    user_requested && matches!(restored, None | Some(Err("authentication")))
}


#[derive(Deserialize)]
pub struct QueueChange { action: String, id: String, uri: String }

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicQueueEntry {
    id: String,
    uri: String,
    title: String,
    artist: Option<String>,
    art: Option<String>,
    can_remove: bool,
}

#[derive(Serialize)]
pub struct MusicQueue { current: Option<MusicQueueEntry>, next: Vec<MusicQueueEntry> }

type TrackCache = Arc<Mutex<HashMap<String, SpotifyRecentTrack>>>;

async fn queue_entry(session: Session, cache: TrackCache, item: QueueTrack) -> Option<MusicQueueEntry> {
    let known = cache.lock().ok()?.get(&item.uri).cloned();
    let track = match known {
        Some(track) => track,
        None => {
            let uri = SpotifyUri::from_uri(&item.uri).ok()?;
            let Some(metadata) = tokio::time::timeout(Duration::from_millis(1700), AudioItem::get_file(&session, uri)).await.ok().and_then(Result::ok) else {
                // Its name did not arrive in time. It still plays next, so it keeps its place in the list.
                return Some(MusicQueueEntry { id: item.uid, uri: item.uri, title: "…".into(), artist: None, art: None, can_remove: item.can_remove });
            };
            let mut media = SpotifyMedia::default();
            update_media(&mut media, PlayerEvent::TrackChanged { audio_item: Box::new(metadata) });
            let track = SpotifyRecentTrack::from_media(item.uri.clone(), &media);
            if let Ok(mut cache) = cache.lock() {
                if cache.len() >= 128 { cache.clear(); }
                cache.insert(item.uri.clone(), track.clone());
            }
            track
        }
    };
    Some(MusicQueueEntry {
        id: item.uid, uri: item.uri, title: track.title, artist: Some(track.artist),
        art: track.cover, can_remove: item.can_remove,
    })
}

async fn read_queue(
    spirc: Arc<Spirc>, session: Session, cache: TrackCache, change: Option<QueueChange>,
) -> Result<Option<MusicQueue>, &'static str> {
    if let Some(change) = change {
        match change.action.as_str() {
            "jump" => spirc.jump_to_queued_track(change.id, change.uri).await,
            "remove" => spirc.remove_queued_track(change.id, change.uri).await,
            _ => return Err("playback"),
        }.map_err(|_| "playback")?;
    }
    let snapshot = spirc.queue_snapshot().await.map_err(|_| "playback")?;
    if snapshot.current.is_none() && snapshot.next.is_empty() { return Ok(None); }
    let next = futures::stream::iter(snapshot.next.into_iter().take(80))
        .map(|item| queue_entry(session.clone(), cache.clone(), item)).buffered(7)
        .filter_map(|entry| async move { entry }).collect();
    let current = async {
        match snapshot.current {
            Some(item) => queue_entry(session.clone(), cache.clone(), item).await,
            None => None,
        }
    };
    let (current, next) = futures::join!(current, next);
    Ok(Some(MusicQueue { current, next }))
}

fn update_media(media: &mut SpotifyMedia, event: PlayerEvent) {
    match event {
        PlayerEvent::TrackChanged { audio_item } => {
            let (artist, album, metadata) = match audio_item.unique_fields {
                UniqueFields::Track { artists, album, number, disc_number, .. } => {
                    let names = artists.iter().map(|artist| artist.name.as_str()).collect::<Vec<_>>().join(", ");
                    (names, Some(album), SpotifyTrackMetadata::from_track(&artists, number, disc_number))
                }
                UniqueFields::Local { artists, album, number, disc_number, .. } => (
                    artists.unwrap_or_default(), album, SpotifyTrackMetadata {
                        disc_number: disc_number.filter(|number| *number > 0),
                        track_number: number.filter(|number| *number > 0),
                        ..SpotifyTrackMetadata::default()
                    },
                ),
                UniqueFields::Episode { show_name, .. } => (show_name, None, SpotifyTrackMetadata::default()),
            };
            let cover = audio_item.covers.into_iter()
                .filter(|image| image.url.starts_with("https://i.scdn.co/image/"))
                .max_by_key(|image| image.width);
            *media = SpotifyMedia {
                uri: Some(audio_item.uri),
                app: "Spotify Connect",
                title: audio_item.name,
                artist,
                album,
                cover: cover.map(|image| image.url),
                duration: f64::from(audio_item.duration_ms) / 1000.0,
                metadata,
                ..SpotifyMedia::default()
            };
        }
        PlayerEvent::Playing { position_ms, .. } => {
            position_told();
            media.playing = true;
            media.elapsed = f64::from(position_ms) / 1000.0;
        }
        PlayerEvent::Paused { position_ms, .. } => {
            media.playing = false;
            media.elapsed = f64::from(position_ms) / 1000.0;
        }
        PlayerEvent::PositionChanged { position_ms, .. } | PlayerEvent::Seeked { position_ms, .. } |
        PlayerEvent::PositionCorrection { position_ms, .. } => {
            position_told();
            media.elapsed = f64::from(position_ms) / 1000.0;
        }
        PlayerEvent::Stopped { .. } | PlayerEvent::SessionDisconnected { .. } => *media = SpotifyMedia::default(),
        PlayerEvent::EndOfTrack { .. } => media.playing = false,
        _ => {}
    }
}

/// Counts only the current receiver. No samples, device or track identifiers are retained.
#[derive(Default)]
struct SinkFlow {
    queued: AtomicU64,
    consumed: AtomicU64,
    open: AtomicU64,
    signal: AtomicU64,
}

impl SinkFlow {
    fn snapshot(&self) -> silence::Flow {
        silence::Flow {
            queued: self.queued.load(Ordering::Relaxed),
            consumed: self.consumed.load(Ordering::Relaxed),
            open: self.open.load(Ordering::Relaxed),
            signal: self.signal.load(Ordering::Relaxed),
        }
    }
}

/// Measure the samples rodio actually pulls after equalization, upmix and preview gain.
/// A request to play or to start a buffer does not establish progress. Even a complete
/// buffer cannot establish which device was heard or whether Windows muted this app.
struct ObservedPacket<S> {
    inner: S,
    flow: Arc<SinkFlow>,
    samples: u64,
    gain_open: bool,
    had_gain: bool,
    signal: bool,
}

impl<S: Source> ObservedPacket<S> {
    fn new(inner: S, flow: Arc<SinkFlow>) -> Self {
        flow.queued.fetch_add(1, Ordering::Relaxed);
        Self { inner, flow, samples: 0, gain_open: true, had_gain: false, signal: false }
    }
}

impl<S: Source> Iterator for ObservedPacket<S> {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        if let Some(value) = self.inner.next() {
            self.samples += 1;
            self.had_gain |= self.gain_open;
            if !self.signal && value.is_finite() && value != 0.0 { self.signal = true; }
            return Some(value);
        }
        // Publish once per exhausted packet. A dropped or only partially read buffer
        // does not count. The audio thread does not acquire a lock or write a log.
        let frames = std::mem::take(&mut self.samples) / u64::from(self.inner.channels());
        if frames > 0 {
            self.flow.consumed.fetch_add(frames, Ordering::Relaxed);
            if self.had_gain { self.flow.open.fetch_add(1, Ordering::Relaxed); }
            if self.signal { self.flow.signal.fetch_add(1, Ordering::Relaxed); }
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) { self.inner.size_hint() }
}

impl<S: Source> Source for ObservedPacket<S> {
    fn current_span_len(&self) -> Option<usize> { self.inner.current_span_len() }
    fn channels(&self) -> u16 { self.inner.channels() }
    fn sample_rate(&self) -> u32 { self.inner.sample_rate() }
    fn total_duration(&self) -> Option<Duration> { self.inner.total_duration() }
    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> { self.inner.try_seek(pos) }
}

mod silence {
    use std::time::{Duration, Instant};

    const WINDOW: Duration = Duration::from_secs(12);

    #[derive(Clone, Copy, Default, PartialEq, Debug)]
    pub(super) struct Flow { pub queued: u64, pub consumed: u64, pub open: u64, pub signal: u64 }

    impl Flow {
        fn observation(self, before: Self, muted: bool) -> Option<&'static str> {
            let frames = self.consumed.saturating_sub(before.consumed);
            if frames == 0 && self.queued == before.queued { Some("no-packets") }
            else if frames == 0 { Some("output-stalled") }
            else if frames < u64::from(super::SAMPLE_RATE) / 2 { Some("limited-progress") }
            else if self.signal != before.signal { None }
            else if muted { Some("volume-zero") }
            else if self.open == before.open { Some("gain-held") }
            else { Some("silent-samples") }
        }
    }

    #[derive(Default)]
    pub(super) struct Watch {
        start: Option<(Instant, Flow, bool)>,
        last: Option<&'static str>,
    }

    impl Watch {
        pub(super) fn observe(&mut self, at: Instant, playing: bool, now: Flow, volume: f32) -> Option<&'static str> {
            if !playing { *self = Self::default(); return None; }
            let muted = volume == 0.0;
            let (start, before, initially_muted) = *self.start.get_or_insert((at, now, muted));
            if initially_muted != muted {
                self.start = Some((at, now, muted));
                self.last = None;
                return None;
            }
            if at.saturating_duration_since(start) < WINDOW { return None; }
            self.start = Some((at, now, muted));
            let category = now.observation(before, muted);
            if category == self.last { return None; }
            self.last = category;
            category
        }
    }
}

#[derive(Default)]
struct AudioSink {
    output: Option<(rodio::OutputStream, rodio::Sink)>,
    failed: Arc<AtomicBool>,
    reopened: Option<std::time::Instant>,
    /// When the output first stopped, while reopening it has not worked yet.
    stalled: Option<std::time::Instant>,
    meter: Arc<Mutex<PlaybackMeter>>,
    preview_gain: Option<Arc<AtomicU32>>,
    equalizer: SpotifyEqualizer,
    bands: StereoBands,
    upmix: Upmix,
    /// Channels of the opened Windows output; Spotify is written in a layout that fits it.
    device_channels: u16,
    flow: Arc<SinkFlow>,
}

/// A TV that changes resolution takes the HDMI sound away for some seconds. The log of 21 and 22 Dec shows the
/// music ending there each time a game changed it: one new attempt, half a second later, was too early.
const OUTPUT_PATIENCE: Duration = Duration::from_secs(8);

impl AudioSink {
    /// Opens the default output again, until it answers or the patience ends.
    fn recover(&mut self) -> SinkResult<()> {
        let pause = Duration::from_millis(400);
        if self.reopened.is_some_and(|at| at.elapsed() < Duration::from_secs(2)) {
            std::thread::sleep(pause);
        } else {
            crate::log::warn("Spotify Connect: audio stalled, reopening the default output");
            self.stalled = None;
        }
        let since = *self.stalled.get_or_insert_with(std::time::Instant::now);
        loop {
            self.stop()?;
            let opened = self.start();
            self.reopened = Some(std::time::Instant::now());
            if opened.is_ok() || since.elapsed() >= OUTPUT_PATIENCE { return opened; }
            std::thread::sleep(pause);
        }
    }
}

impl Sink for AudioSink {
    fn start(&mut self) -> SinkResult<()> {
        if self.failed.swap(false, Ordering::AcqRel) { self.output = None; }
        if self.output.is_none() {
            self.failed = Arc::default();
            let failed = self.failed.clone();
            let mut stream = rodio::OutputStreamBuilder::from_default_device()
                .map_err(|_| SinkError::ConnectionRefused("Windows audio output is unavailable".into()))?
                .with_error_callback(move |_| failed.store(true, Ordering::Release))
                .open_stream_or_fallback()
                .map_err(|_| {
                    crate::log::warn("Spotify Connect: failed to open the Windows audio stream");
                    SinkError::ConnectionRefused("Windows audio output is unavailable".into())
                })?;
            stream.log_on_drop(false);
            self.device_channels = stream.config().channel_count();
            crate::log::info(&format!("Spotify Connect: audio output ready, {} channels", self.device_channels));
            let sink = rodio::Sink::connect_new(stream.mixer());
            self.output = Some((stream, sink));
        }
        Ok(())
    }

    fn stop(&mut self) -> SinkResult<()> {
        self.output = None;
        self.equalizer.reset();
        self.bands = StereoBands::default();
        self.upmix = Upmix::default();
        self.meter.lock().unwrap().clear();
        Ok(())
    }

    fn write(&mut self, packet: AudioPacket, _converter: &mut Converter) -> SinkResult<()> {
        if self.start().is_err() { self.recover()?; }
        let (_, sink) = self.output.as_ref().ok_or(SinkError::NotConnected("Windows audio output is unavailable".into()))?;
        let samples = packet.samples().map_err(|_| SinkError::InvalidParams("Expected decoded Spotify samples".into()))?;
        for _ in 0..50 {
            if sink.len() < 8 || self.failed.load(Ordering::Acquire) { break; }
            std::thread::sleep(Duration::from_millis(5));
        }
        if sink.len() >= 8 || self.failed.load(Ordering::Acquire) {
            if self.reopened.is_some_and(|at| at.elapsed() < Duration::from_secs(2))
                && self.stalled.is_some_and(|since| since.elapsed() >= OUTPUT_PATIENCE) {
                crate::log::warn("Spotify Connect: audio stalled again after reopening");
                return Err(SinkError::OnWrite("Windows audio output stopped".into()));
            }
            self.recover()?;
        }
        let (_, sink) = self.output.as_ref().ok_or(SinkError::NotConnected("Windows audio output is unavailable".into()))?;
        let samples = self.equalizer.render(samples);
        let mut measured = if self.meter.try_lock().is_ok_and(|meter| meter.wanted()) {
            self.bands.add(samples).map(|levels| (self.meter.clone(), levels))
        } else {
            self.bands.clear();
            None
        };
        // Settings → Music → Surround audio applies to Spotify as it does to local music.
        let layout = upmix_layout(self.device_channels);
        let channels = if layout < 6 { 2 } else { self.device_channels.max(layout) };
        let source = rodio::buffer::SamplesBuffer::new(channels, SAMPLE_RATE, self.upmix.render(samples, layout, channels));
        let gain = self.preview_gain.clone();
        if gain.is_some() || measured.is_some() {
            let source = ObservedPacket::new(source.amplify(1.0), self.flow.clone());
            sink.append(source.periodic_access(Duration::from_millis(12), move |source| {
                if let Some(gain) = &gain {
                    let factor = f32::from_bits(gain.load(Ordering::Relaxed));
                    source.inner.set_factor(factor);
                    source.gain_open = factor > 0.0;
                }
                // Publish when the audio thread starts consuming this packet, after the queue.
                if let Some((meter, levels)) = measured.take() {
                    if let Ok(mut meter) = meter.try_lock() {
                        if meter.wanted() { meter.publish(levels); }
                    }
                }
            }));
        } else {
            sink.append(source);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lasting_key_refusal_is_reported_once_and_apart_from_a_missing_track() {
        librespot::playback::player::KEY_REFUSED.store(true, std::sync::atomic::Ordering::Release);
        assert_eq!(unavailable_reason(), "audio-key-refused");
        assert_eq!(unavailable_reason(), "track-unavailable");
    }

    #[test]
    fn only_exhausted_packets_count_as_progress_after_preview_gain() {
        let flow = Arc::<SinkFlow>::default();
        for channels in [2_u16, 6, 8] {
            let buffer = rodio::buffer::SamplesBuffer::new(channels, SAMPLE_RATE, vec![0.25; usize::from(channels) * 32]);
            let mut dropped = ObservedPacket::new(buffer.clone(), flow.clone());
            assert_eq!(dropped.next(), Some(0.25));
            drop(dropped);
            let before = flow.snapshot();
            let mut source = ObservedPacket::new(buffer.amplify(1.0), flow.clone());
            source.inner.set_factor(0.);
            source.gain_open = false;
            assert!(source.by_ref().all(|v| v == 0.));
            assert_eq!(source.next(), None);
            let observed = flow.snapshot();
            assert_eq!(observed.consumed, before.consumed + 32);
            assert_eq!((observed.open, observed.signal), (0, 0));
        }
        assert_eq!(flow.snapshot().consumed, 96);
        let source = rodio::buffer::SamplesBuffer::new(2, SAMPLE_RATE, vec![0.3, -0.5]);
        assert_eq!(ObservedPacket::new(source, flow.clone()).collect::<Vec<_>>(), [0.3, -0.5]);
        assert_eq!(flow.snapshot(), silence::Flow { queued: 7, consumed: 97, open: 1, signal: 1 });
        assert_eq!(SinkFlow::default().snapshot(), silence::Flow::default());
    }

    #[test]
    fn spotify_mixer_pulls_samples_without_a_device_and_observes_gain_after_queueing() {
        for gain in [0.0, 0.5] {
            let flow = Arc::<SinkFlow>::default();
            let (mixer, mut output) = rodio::mixer::mixer(2, SAMPLE_RATE);
            let sink = rodio::Sink::connect_new(&mixer);
            let buffer = rodio::buffer::SamplesBuffer::new(2, SAMPLE_RATE, vec![0.5; 2048]);
            let packet = ObservedPacket::new(buffer.amplify(1.0), flow.clone());
            sink.append(packet.periodic_access(Duration::from_millis(12), move |packet| {
                packet.inner.set_factor(gain);
                packet.gain_open = gain > 0.0;
            }));
            assert_eq!(flow.snapshot().consumed, 0);
            let samples: Vec<_> = output.by_ref().take(4096).collect();
            let current = flow.snapshot();
            assert_eq!(current.consumed, 1024);
            assert_eq!(current.signal, if gain > 0.0 { 1 } else { 0 });
            assert_eq!(samples.iter().any(|v| *v > 0.), gain > 0.0);
        }
    }

    #[test]
    fn playback_watch_classifies_only_continuous_windows_and_rearms_after_pause() {
        use silence::{Flow, Watch};
        let now = std::time::Instant::now();
        let at = |s| now + Duration::from_secs(s);
        let quiet = Flow { queued: 100, consumed: 100_000, open: 100, signal: 0 };
        let playing = Flow { signal: 100, ..quiet };
        for (flow, volume, reason) in [
            (Flow::default(), 1., Some("no-packets")),
            (Flow { queued: 12, ..Flow::default() }, 1., Some("output-stalled")),
            (Flow { consumed: 128, ..playing }, 1., Some("limited-progress")),
            (quiet, 0., Some("volume-zero")),
            (Flow { open: 0, ..quiet }, 1., Some("gain-held")),
            (quiet, 1., Some("silent-samples")),
            (playing, 0.0001, None),
        ] {
            let mut watch = Watch::default();
            assert_eq!(watch.observe(now, true, Flow::default(), volume), None);
            for s in [1, 4, 8, 11] {
                assert_eq!(watch.observe(at(s), true, flow, volume), None);
            }
            assert_eq!(watch.observe(at(12), true, flow, volume), reason);
        }

        let mut watch = Watch::default();
        assert_eq!(watch.observe(now, true, Flow::default(), 1.), None);
        assert_eq!(watch.observe(at(12), true, playing, 0.), None);
        assert_eq!(watch.observe(at(23), true, playing, 0.), None);
        assert_eq!(watch.observe(at(24), true, playing, 0.), Some("no-packets"));
        assert_eq!(watch.observe(at(36), true, playing, 0.), None);
        assert_eq!(watch.observe(at(37), false, playing, 0.), None);
        assert_eq!(watch.observe(at(38), true, playing, 0.), None);
        assert_eq!(watch.observe(at(50), true, playing, 0.), Some("no-packets"));
    }

    use librespot::metadata::artist::{ArtistRole, ArtistWithRole};

    #[tokio::test]
    async fn stale_connection_is_retired_before_playback_even_if_the_driver_has_not_exited() {
        let spotify = SpotifyConnect::new(std::env::temp_dir().join(format!("aster-spotify-stale-{}", std::process::id())));
        let session = Session::new(SessionConfig::default(), None);
        let (stop, stopped) = watch::channel(false);
        let previous = {
            let mut receiver = spotify.receiver.lock().unwrap();
            receiver.status.state = Connection::Connected;
            receiver.stop = Some(stop);
            receiver.home_session = Some(session.clone());
            receiver.generation
        };
        assert!(matches!(spotify.prepare_playback().state, Connection::Connected));
        session.shutdown();
        let status = spotify.prepare_playback();
        assert_eq!(status.error, Some("disconnected"));
        assert!(*stopped.borrow());
        spotify.update(previous, |receiver| receiver.status.state = Connection::Connected);
        assert!(matches!(spotify.status().state, Connection::Error));
    }

    #[tokio::test]
    async fn selected_playback_requires_the_selected_song_and_request_not_the_queue_ack() {
        let selected = SpotifyUri::from_uri("spotify:track:0000000000000000000001").unwrap();
        let next = SpotifyUri::from_uri("spotify:track:0000000000000000000002").unwrap();
        let (tx, events) = mpsc::unbounded_channel();
        let playing = |id| PlayerEvent::Playing { track_id: selected.clone(), play_request_id: id, position_ms: 0 };
        tx.send(playing(1)).unwrap();
        tx.send(PlayerEvent::PlayRequestIdChanged { play_request_id: 2 }).unwrap();
        tx.send(playing(1)).unwrap();
        tx.send(PlayerEvent::Unavailable { track_id: next, play_request_id: 2 }).unwrap();
        tx.send(PlayerEvent::Unavailable { track_id: selected.clone(), play_request_id: 2 }).unwrap();
        drop(tx);
        assert_eq!(confirm_selection(events, &selected).await, Err("track-unavailable"));

        // A preloaded track has no intermediate Loading event.
        let (tx, events) = mpsc::unbounded_channel();
        tx.send(PlayerEvent::PlayRequestIdChanged { play_request_id: 3 }).unwrap();
        tx.send(playing(3)).unwrap();
        drop(tx);
        assert_eq!(confirm_selection(events, &selected).await, Ok(()));
    }

    #[tokio::test]
    async fn playback_pause_and_disconnection_are_distinct() {
        let track = SpotifyUri::from_uri("spotify:track:0000000000000000000001").unwrap();
        let (tx, events) = mpsc::unbounded_channel();
        tx.send(PlayerEvent::PlayRequestIdChanged { play_request_id: 9 }).unwrap();
        tx.send(PlayerEvent::Paused { track_id: track.clone(), play_request_id: 9, position_ms: 0 }).unwrap();
        drop(tx);
        assert_eq!(confirm_selection(events, &track).await, Err("superseded"));
        let (tx, events) = mpsc::unbounded_channel();
        tx.send(PlayerEvent::SessionDisconnected { connection_id: String::new(), user_name: String::new() }).unwrap();
        drop(tx);
        assert_eq!(confirm_selection(events, &track).await, Err("superseded"));
        let (tx, events) = mpsc::unbounded_channel();
        drop(tx);
        assert_eq!(confirm_selection(events, &track).await, Err("disconnected"));
    }

    #[tokio::test]
    async fn spotify_free_rejection_preserves_the_app_and_other_sessions() {
        let premium = Session::new(SessionConfig::default(), None);
        premium.set_user_attribute("type", "premium");
        premium.set_user_attribute("autoplay", "1");
        assert!(!premium.premium_required());
        assert!(!premium.is_invalid());

        let free = Session::new(SessionConfig::default(), None);
        let wait = tokio::time::timeout(Duration::from_secs(1), free.wait_until_premium_required());
        let (reported, ()) = tokio::join!(wait, async {
            tokio::task::yield_now().await;
            free.set_user_attributes([("type".to_owned(), "free".to_owned())].into());
        });
        assert!(reported.is_ok());
        assert!(free.premium_required());
        assert!(free.is_invalid());
        assert!(!premium.is_invalid());
        assert_eq!(premium.get_user_attribute("autoplay").as_deref(), Some("1"));

        let changed = Session::new(SessionConfig::default(), None);
        changed.set_user_attribute("type", "premium");
        changed.set_user_attribute("type", "free");
        assert!(changed.is_invalid());
        assert!(tokio::time::timeout(Duration::from_secs(1), changed.wait_until_premium_required()).await.is_ok());
    }

    #[test]
    #[ignore = "plays music briefly with an explicitly authorized Premium profile"]
    fn authorized_live_quality_switch() {
        let profile = PathBuf::from(std::env::var_os("ASTER_SPOTIFY_TEST_PROFILE").expect("authorized profile"));
        let test_dir = PathBuf::from(std::env::var_os("ASTER_SPOTIFY_TEST_DIR").expect("isolated test directory"));
        assert_ne!(profile.canonicalize().unwrap(), test_dir.canonicalize().unwrap());
        tauri::async_runtime::block_on(async {
            let mut session = SpotifyConnect::new(profile).load().expect("saved Spotify Connect session");
            let device = SessionConfig::default().device_id;
            session.device_id = format!("{:x}", Sha1::digest(device.as_bytes()));
            let spotify = SpotifyConnect::new(test_dir.clone());
            assert_eq!(spotify.quality(None).await, Ok(SpotifyQuality::VeryHigh));
            spotify.start(false, Some(session));
            let outcome = async {
                tokio::time::timeout(CONNECT_TIME + Duration::from_secs(3), async {
                    loop {
                        match spotify.status() {
                            SpotifyStatus { state: Connection::Connected, .. } => return Ok(()),
                            SpotifyStatus { state: Connection::Error, error, .. } => return Err(error.unwrap_or("connect")),
                            _ => tokio::time::sleep(Duration::from_millis(100)).await,
                        }
                    }
                }).await.map_err(|_| "connect timeout")??;
                spotify.player(Some(PlayerChange { volume: Some(0.12), shuffle: None, repeat: None })).await?;
                let uri = "spotify:track:4cOdK2wGLETKBW3PvgPWqT";
                spotify.play_catalog(vec![uri.into()], 0, None).await?;
                tokio::time::timeout(Duration::from_secs(15), async {
                    loop {
                        let levels = serde_json::to_value(spotify.playback_levels()).unwrap_or_default();
                        if spotify.media(None, false).unwrap_or(None).is_some_and(|media| media.playing && media.elapsed > 1.)
                            && levels["energy"].as_f64().unwrap_or_default() > 0. {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }).await.map_err(|_| "no decoded audio")?;
                for quality in [SpotifyQuality::Medium, SpotifyQuality::High, SpotifyQuality::VeryHigh] {
                    let before = spotify.media(None, false)?.ok_or("missing current track")?;
                    let start = std::time::Instant::now();
                    let rate = spotify.set_quality(quality).await?.ok_or("no current stream replacement")?;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let after = spotify.media(None, false)?.ok_or("track lost after apply")?;
                    if rate != quality.bitrate().kbps() || after.uri != before.uri || !after.playing
                        || after.elapsed + 0.5 < before.elapsed || SpotifyQuality::load(&test_dir.join("spotify-quality")) != quality {
                        return Err("quality, track position, playback or preference disagrees");
                    }
                    eprintln!("PASS {quality:?}: {rate} kbit/s on same track at {:.2}s ({:.0} ms)", after.elapsed, start.elapsed().as_secs_f64() * 1000.);
                }
                Ok::<(), &'static str>(())
            }.await;
            let _ = spotify.media(Some("pause"), false);
            spotify.stop();
            let _ = tokio::time::timeout(Duration::from_secs(4), async {
                while matches!(spotify.status().state, Connection::Connected | Connection::Connecting) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }).await;
            outcome.expect("authorized Spotify quality probe");
        });
    }

    #[test]
    fn manual_restore_uses_discovery_only_without_a_usable_session() {
        let rejected = connection_failure(ErrorKind::Unauthenticated);
        assert!(should_discover(true, None));
        assert!(should_discover(true, Some(Err(rejected))));
        assert!(!should_discover(false, None));
        assert!(!should_discover(false, Some(Err(rejected))));
        assert!(!should_discover(true, Some(Ok(()))));

        for transient in [ErrorKind::Unavailable, ErrorKind::DeadlineExceeded, ErrorKind::FailedPrecondition] {
            assert!(!should_discover(true, Some(Err(connection_failure(transient)))));
        }
    }

    #[test]
    fn disconnect_invalidates_late_receiver_events() {
        let spotify = SpotifyConnect::new(std::env::temp_dir().join("aster-test-unused-spotify-disconnect"));
        let (stop, stopped) = watch::channel(false);
        let previous = {
            let mut receiver = spotify.receiver.lock().unwrap();
            receiver.status.state = Connection::Connected;
            receiver.stop = Some(stop);
            receiver.generation
        };
        spotify.disconnect().unwrap();
        spotify.update(previous, |receiver| receiver.status.state = Connection::Connected);
        assert!(*stopped.borrow());
        assert!(matches!(spotify.status().state, Connection::Idle));
    }

    #[test]
    fn registration_progress_only_belongs_to_the_current_restore() {
        let spotify = SpotifyConnect::new(std::env::temp_dir().join("aster-test-unused-spotify"));
        let (stop, _stopped) = watch::channel(false);
        let generation = {
            let mut receiver = spotify.receiver.lock().unwrap();
            receiver.status.state = Connection::Connecting;
            receiver.stop = Some(stop);
            receiver.generation += 1;
            receiver.generation
        };
        spotify.update(generation - 1, |r| r.status.registering = true);
        assert!(!spotify.status().registering);
        spotify.update(generation, |r| r.status.registering = true);
        let status = spotify.prepare_playback();
        assert!(status.registering);
        assert_eq!(serde_json::to_value(status).unwrap()["registering"], true);
    }

    #[test]
    fn closing_pairing_does_not_cancel_a_startup_restore() {
        let spotify = SpotifyConnect::new(std::env::temp_dir().join("aster-test-unused-spotify"));
        let (stop, stopped) = watch::channel(false);
        {
            let mut receiver = spotify.receiver.lock().unwrap();
            receiver.status.state = Connection::Connecting;
            receiver.stop = Some(stop);
        }
        assert!(matches!(spotify.prepare_playback().state, Connection::Connecting));
        assert!(matches!(spotify.pair().state, Connection::Connecting));
        spotify.cancel();
        assert!(!*stopped.borrow());

        spotify.receiver.lock().unwrap().user_requested = true;
        spotify.cancel();
        assert!(*stopped.borrow());
    }

    #[test]
    fn silent_preparation_preserves_an_expired_account_without_starting_discovery() {
        let spotify = SpotifyConnect::new(std::env::temp_dir().join(format!("aster-test-expired-spotify-{}", std::process::id())));
        {
            let mut receiver = spotify.receiver.lock().unwrap();
            receiver.status = SpotifyStatus { state: Connection::Error, saved: true, error: Some("authentication"), ..Default::default() };
        }
        let status = spotify.prepare_playback();
        assert!(matches!(status.state, Connection::Error));
        assert_eq!(status.error, Some("authentication"));
        assert!(status.saved);
        let receiver = spotify.receiver.lock().unwrap();
        assert!(receiver.stop.is_none());
        assert!(!receiver.user_requested);
    }

    #[test]
    fn accepted_track_retains_artist_ids_and_track_order_in_recent_playback() {
        let track_uri = "spotify:track:0000000000000000000001";
        let contributor = |uri, name: &str| ArtistWithRole {
            id: SpotifyUri::from_uri(uri).unwrap(),
            name: name.into(),
            role: ArtistRole::ARTIST_ROLE_MAIN_ARTIST,
        };
        let artists = ArtistsWithRole(vec![
            contributor("spotify:artist:0000000000000000000010", "First artist"),
            contributor("spotify:artist:0000000000000000000020", "Second artist"),
            contributor("spotify:artist:0000000000000000000010", "First artist"),
            contributor(track_uri, "Invalid artist identifier"),
        ]);
        let item = AudioItem {
            track_id: SpotifyUri::from_uri(track_uri).unwrap(),
            uri: track_uri.into(),
            files: Default::default(),
            name: "A real track".into(),
            covers: Vec::new(),
            language: Vec::new(),
            duration_ms: 181_250,
            is_explicit: false,
            availability: Ok(()),
            alternatives: None,
            unique_fields: UniqueFields::Track {
                artists, album: "Album name".into(), album_artists: Vec::new(), popularity: 0,
                number: 3, disc_number: 2,
            },
        };
        let mut media = SpotifyMedia::default();
        update_media(&mut media, PlayerEvent::TrackChanged { audio_item: Box::new(item) });
        let current = serde_json::to_value(&media).unwrap();
        let recent = serde_json::to_value(SpotifyRecentTrack::from_media(track_uri.into(), &media)).unwrap();
        let contributors = serde_json::json!([
            { "id": "0000000000000000000010", "name": "First artist" },
            { "id": "0000000000000000000020", "name": "Second artist" },
        ]);
        for result in [current, recent] {
            assert_eq!(result["uri"], track_uri);
            assert_eq!(result["title"], "A real track");
            assert_eq!(result["album"], "Album name");
            assert_eq!(result["duration"], 181.25);
            assert_eq!(result["discNumber"], 2);
            assert_eq!(result["trackNumber"], 3);
            assert_eq!(result["artists"], contributors);
            assert!(result.get("albumId").is_none());
        }
    }

    #[test]
    fn unavailable_spotify_fields_keep_the_previous_wire_shape() {
        assert!(serde_json::to_value(SpotifyMedia::default()).unwrap().get("uri").is_none());
        let metadata = SpotifyTrackMetadata::from_track(&ArtistsWithRole::default(), 0, 0);
        let value = serde_json::to_value(metadata).unwrap();
        assert_eq!(value, serde_json::json!({}));
        let value = serde_json::to_value(SpotifyRecentTrack::from_media(String::new(), &SpotifyMedia::default())).unwrap();
        assert!(value.get("duration").is_none());
        assert!(value.get("artists").is_none());
    }
}
