//! Spotify for the accounts it refuses to Aster's own player (the lasting refusal of the audio
//! key, librespot issue 1649): the track is played by Spotify's web player in a page nobody
//! sees, and Aster keeps the list, the order and what the player shows. The page plays one
//! track at a time, so the next one always comes from Aster's list.
//!
//! It is only the reserve. While it plays Aster asks Spotify for the keys of the next tracks, without a
//! sound, and Aster's own player takes the list back at the next track as soon as they are given.

use super::*;
use tauri::Manager;

const PAGE: &str = include_str!("spotify_web_player.js");
/// Minutes between one silent try of Aster's own player and the next, longer each time it is refused.
const TRIES: [u64; 7] = [1, 2, 5, 10, 20, 40, 60];
/// After this many refused tries the account is taken to be one Spotify always refuses: the next start of
/// Aster begins with the web player (which goes on trying). Before, it begins with Aster's own.
const LASTING: usize = 4;
struct Tries { refused: usize, next: Option<std::time::Instant>, returned: Option<std::time::Instant> }
static STATE: Mutex<Tries> = Mutex::new(Tries { refused: 0, next: None, returned: None });
static TRYING: AtomicBool = AtomicBool::new(false);
/// Spotify gives the keys again: the next track is played by Aster's own player.
static BACK: AtomicBool = AtomicBool::new(false);
/// How long a lasting refusal is remembered.
const REMEMBERED: Duration = Duration::from_secs(3 * 24 * 3600);
const LOOK: Duration = Duration::from_millis(300);
/// Near the end of a track the page is asked more often, so the next one starts at once.
const LOOK_AT_END: Duration = Duration::from_millis(60);
/// How often the levels of the sound are read while the player on screen shows them.
const LEVELS: Duration = Duration::from_millis(50);
/// Only while the page's player could not be reached (see `Seen::hooked`): the page then moves on
/// to tracks of its own choosing when one ends and tells its position in whole seconds, so
/// Aster's next track starts this long before the end.
const BEFORE_END: f64 = 1.5;
/// The speakers of the output in use, read again every few seconds: (when, layout, channels).
static SPEAKERS: Mutex<Option<(std::time::Instant, u8, u16)>> = Mutex::new(None);
static SPEAKERS_READING: AtomicBool = AtomicBool::new(false);

static ON: AtomicBool = AtomicBool::new(false);
static ORDER: Mutex<Order> = Mutex::new(Order { items: Vec::new(), at: 0, serial: 0 });
static DRIVER: Mutex<Option<mpsc::UnboundedSender<Step>>> = Mutex::new(None);
static NAMES: std::sync::LazyLock<TrackCache> = std::sync::LazyLock::new(TrackCache::default);

struct Order { items: Vec<(u64, String)>, at: usize, serial: u64 }

enum Step {
    Start(oneshot::Sender<Result<(), &'static str>>),
    Toggle,
    Play,
    Pause,
    Next,
    Previous,
    Volume(f32),
    Stop,
}

fn marker(connect: &Path) -> PathBuf { connect.with_file_name("spotify-web-playback") }

pub(super) fn active() -> bool { ON.load(Ordering::Acquire) }

/// At start-up: an account refused in the last days goes straight to the web player.
pub(super) fn recall(connect: &Path) {
    let file = marker(connect);
    let Ok(written) = std::fs::metadata(&file).and_then(|data| data.modified()) else { return };
    let refused = std::fs::read_to_string(&file).ok().and_then(|text| text.trim().parse::<usize>().ok()).unwrap_or(0);
    if refused >= LASTING && written.elapsed().is_ok_and(|age| age < REMEMBERED) {
        STATE.lock().unwrap().refused = refused;
        ON.store(true, Ordering::Release);
    }
    else { let _ = std::fs::remove_file(file); }
}

pub(super) fn turn_on(connect: &Path) {
    if ON.swap(true, Ordering::AcqRel) { return; }
    BACK.store(false, Ordering::Release);
    let mut state = STATE.lock().unwrap();
    // Refused again soon after it had come back: the next try waits longer.
    state.refused = if state.returned.is_some_and(|at| at.elapsed() < Duration::from_secs(1800)) { state.refused + 1 } else { 0 };
    put_off(&mut state, connect);
    crate::log::info("Spotify web player: Spotify refuses its keys to Aster's player, the web player plays until it gives them again");
}

fn put_off(state: &mut Tries, connect: &Path) {
    let minutes = TRIES[state.refused.min(TRIES.len() - 1)];
    state.next = Some(std::time::Instant::now() + Duration::from_secs(minutes * 60));
    let _ = std::fs::write(marker(connect), state.refused.to_string());
}

/// Whether Aster's own player is to be tried now. The one who is told so does it, and says how it went.
fn try_due() -> bool {
    !BACK.load(Ordering::Acquire) && STATE.lock().unwrap().next.is_none_or(|at| std::time::Instant::now() >= at)
        && !TRYING.swap(true, Ordering::AcqRel)
}

/// Aster's own player takes over again, when Spotify gives the keys. `true` when it does.
pub(super) fn leave(connect: &Path) -> bool {
    if !BACK.swap(false, Ordering::AcqRel) || !ON.swap(false, Ordering::AcqRel) { return false; }
    let _ = std::fs::remove_file(marker(connect));
    STATE.lock().unwrap().returned = Some(std::time::Instant::now());
    if let Some(driver) = DRIVER.lock().unwrap().take() { let _ = driver.send(Step::Pause); let _ = driver.send(Step::Stop); }
    crate::spotify_web::player_sounds(false);
    crate::log::info("Spotify Connect: Spotify gives its keys again, Aster's own player plays");
    true
}

/// The account is unlinked: the next one starts with Aster's own player.
pub(super) fn forget(connect: &Path, app: Option<&tauri::AppHandle>) {
    ON.store(false, Ordering::Release);
    BACK.store(false, Ordering::Release);
    *STATE.lock().unwrap() = Tries { refused: 0, next: None, returned: None };
    let _ = std::fs::remove_file(marker(connect));
    shut(app);
}

/// Playback ends and the page is closed.
pub(super) fn shut(app: Option<&tauri::AppHandle>) {
    if let Some(driver) = DRIVER.lock().unwrap().take() { let _ = driver.send(Step::Stop); }
    ORDER.lock().unwrap().items.clear();
    if let Some(app) = app { crate::spotify_web::close_player(app); }
}

fn send(step: Step) -> bool {
    DRIVER.lock().unwrap().as_ref().is_some_and(|driver| driver.send(step).is_ok())
}

pub(super) fn pause() { send(Step::Pause); }
pub(super) fn volume(level: f32) { send(Step::Volume(level)); }

/// The buttons of the player. `false` when nothing is playing from the page.
pub(super) fn press(action: &str) -> bool {
    send(match action {
        "toggle" => Step::Toggle,
        "play" => Step::Play,
        "pause" => Step::Pause,
        "next" => Step::Next,
        "previous" => Step::Previous,
        _ => return false,
    })
}

fn shuffled(list: &mut [(u64, String)]) {
    for last in (1..list.len()).rev() {
        let mut bytes = [0u8; 8];
        if getrandom::getrandom(&mut bytes).is_err() { return; }
        list.swap(last, (u64::from_le_bytes(bytes) % (last as u64 + 1)) as usize);
    }
}

/// «Shuffle» changed while a list plays: what comes after the current track is mixed again.
pub(super) fn reshuffle() {
    let mut order = ORDER.lock().unwrap();
    let from = (order.at + 1).min(order.items.len());
    shuffled(&mut order.items[from..]);
}

/// The list the web player goes on with, and the place in it of the track Aster's own player was refused.
/// `upcoming` is what the player had ahead (the refused track may still be its first), with what was added
/// to the queue by hand. The list that was chosen is kept whole, so that «Previous» works too.
pub(super) fn taken_up(chosen: &[String], refused: &str, upcoming: Vec<(String, bool)>, shuffle: bool, recent: &HashSet<&str>) -> (Vec<String>, usize) {
    let mut upcoming: Vec<(String, bool)> = upcoming.into_iter().filter(|(uri, _)| is_track_uri(uri)).collect();
    if upcoming.first().is_some_and(|(uri, _)| uri == refused) { upcoming.remove(0); }
    let known: HashSet<&str> = chosen.iter().map(String::as_str).collect();
    let from_chosen = known.contains(refused) && upcoming.iter().all(|(uri, queued)| *queued || known.contains(uri.as_str()));
    if from_chosen && !shuffle {
        let follows = upcoming.iter().find(|(_, queued)| !queued).map(|(uri, _)| uri);
        let places = || chosen.iter().enumerate().filter(|(_, uri)| *uri == refused).map(|(place, _)| place);
        // A track can be in the list twice: its place is the one the next track follows.
        if let Some(at) = places().find(|place| chosen.get(place + 1) == follows).or_else(|| places().next()) {
            let mut list = chosen.to_vec();
            let queued: Vec<String> = upcoming.iter().filter(|(_, queued)| *queued).map(|(uri, _)| uri.clone()).collect();
            list.splice(at + 1..at + 1, queued);
            return (list, at);
        }
    }
    let truncated = upcoming.len() >= 70;
    let mut seen = HashSet::from([refused.to_owned()]);
    let mut list = vec![refused.to_owned()];
    list.extend(upcoming.into_iter().map(|(uri, _)| uri).filter(|uri| seen.insert(uri.clone())));
    // The player knows only some eighty tracks ahead: the rest of a longer mixed list comes after them.
    if from_chosen && truncated {
        let mut rest: Vec<(u64, String)> = chosen.iter().filter(|uri| !recent.contains(uri.as_str()) && !seen.contains(*uri)).map(|uri| (0, uri.clone())).collect();
        shuffled(&mut rest);
        list.extend(rest.into_iter().map(|(_, uri)| uri));
    }
    (list, 0)
}

fn id_of(uri: &str) -> Option<&str> { uri.strip_prefix("spotify:track:").filter(|_| is_track_uri(uri)) }

async fn ask(window: &tauri::WebviewWindow, command: serde_json::Value) -> Option<serde_json::Value> {
    crate::spotify_web::player_value(window, &format!("({PAGE})({command})")).await
}

/// The surround layout for the output in use, as the local player chooses it (`surroundChannels`
/// in themeMix.ts): 7.1 and 5.1 only with the speaker masks Windows orders that way.
fn surround(wanted: u8, channels: Option<u16>, mask: Option<u32>) -> (u8, u16) {
    let device = match (channels, mask) {
        (Some(8), Some(0x63f)) => 8,
        (Some(6), Some(0x3f | 0x60f)) => 6,
        _ => 0,
    };
    match (wanted, device) {
        (0, _) | (_, 0) => (0, 2),
        (6, _) | (_, 6) => (6, device),
        _ => (8, device),
    }
}

fn speakers() -> (u8, u16) {
    let known = *SPEAKERS.lock().unwrap();
    if known.map_or(true, |(read, ..)| read.elapsed() > Duration::from_secs(5)) && !SPEAKERS_READING.swap(true, Ordering::AcqRel) {
        std::thread::spawn(|| {
            let (channels, mask) = crate::audio_devices::endpoints().map(|endpoints| endpoints.output_layout()).unwrap_or_default();
            let (layout, width) = surround(8, channels, mask);
            *SPEAKERS.lock().unwrap() = Some((std::time::Instant::now(), layout, width));
            SPEAKERS_READING.store(false, Ordering::Release);
        });
    }
    // Kept for 7.1: what Settings asks for narrows it each time.
    let (device, width) = known.map_or((0, 2), |(_, layout, width)| (layout, width));
    match (crate::spotify_pcm::upmix_wanted(), device) {
        (0, _) | (_, 0) => (0, 2),
        (6, _) | (_, 6) => (6, width),
        _ => (8, width),
    }
}

/// What the page is to do with the sound: Aster's equalizer and surround mix, and whether the
/// track goes on by itself at its end («repeat one»).
fn wish(repeat_one: bool) -> serde_json::Value {
    let gains = crate::spotify_equalizer::gains();
    let (layout, width) = speakers();
    serde_json::json!({"wish": {
        "loop": repeat_one,
        "eq": if gains.iter().any(|gain| *gain != 0) { serde_json::json!(gains) } else { serde_json::Value::Null },
        "layout": layout, "width": width,
    }})
}

#[derive(Default, Clone)]
struct Seen {
    playing: bool, title: String, artist: String, album: String, art: Option<String>, position: Option<f64>, duration: Option<f64>, page: Option<String>, shown: bool,
    /// Aster reached the page's player: the end of a track is told exactly and nothing the page
    /// plays by itself after it is heard.
    hooked: bool,
    /// The sound goes through Aster's equalizer and surround mix.
    routed: bool,
    /// How many tracks have ended, and how many the player has loaded.
    ends: u64, loads: Option<u64>,
    sound: Option<String>, error: Option<String>,
}

async fn look(window: &tauri::WebviewWindow, repeat_one: bool) -> Result<Option<Seen>, &'static str> {
    let Some(value) = ask(window, wish(repeat_one)).await else { return Ok(None) };
    if value["signedOut"].as_bool() == Some(true) { return Err("spotify-web-signed-out"); }
    if value["ready"].as_bool() != Some(true) { return Ok(None); }
    let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
    Ok(Some(Seen {
        playing: value["playing"].as_bool() == Some(true),
        title: text("title"), artist: text("artist"), album: text("album"),
        art: value["art"].as_str().map(str::to_owned),
        position: value["position"].as_f64(), duration: value["duration"].as_f64().filter(|seconds| *seconds > 0.0),
        page: value["page"].as_str().map(str::to_owned), shown: value["shown"].as_bool() == Some(true),
        hooked: value["hooked"].as_bool() == Some(true), routed: value["routed"].as_bool() == Some(true),
        ends: value["ends"].as_u64().unwrap_or_default(), loads: value["loads"].as_u64(),
        sound: value["sound"].as_str().map(str::to_owned), error: value["error"].as_str().map(str::to_owned),
    }))
}

/// Makes the page play one track, and returns once it is heard playing it.
async fn play_on_page(app: &tauri::AppHandle, id: &str, level: f32, repeat_one: bool) -> Result<Seen, &'static str> {
    let (window, new) = crate::spotify_web::player_window(app).map_err(|_| "playback")?;
    let limit = tokio::time::Instant::now() + Duration::from_secs(if new { 20 } else { 12 });
    let wait = |ms| tokio::time::sleep(Duration::from_millis(ms));
    // The player of the page is there (a page made now still has to load and sign in).
    loop {
        if look(&window, repeat_one).await?.is_some() { break; }
        if tokio::time::Instant::now() >= limit { return Err("playback-timeout"); }
        wait(80).await;
    }
    if new {
        let _ = ask(&window, serde_json::json!({"do": "volume", "level": level})).await;
        crate::log::info("Spotify web player: page ready");
    }
    let went = ask(&window, serde_json::json!({"do": "go", "id": id})).await.ok_or("playback")?;
    let same = went["same"].as_bool() == Some(true);
    // What the player had loaded when it was asked: the track asked for is the next it loads.
    let loaded_before = went["loads"].as_u64();
    if same {
        // The same track again: from its beginning, without leaving its page.
        if went["sought"].as_bool() != Some(true) { let _ = ask(&window, serde_json::json!({"do": "seek", "ms": 0})).await; }
        let _ = ask(&window, serde_json::json!({"do": "toggle", "want": true})).await;
    }
    // Until the player loads it, what plays is still the track before (silent after its end).
    let ours = |seen: &Seen| same || match (loaded_before, seen.loads) { (Some(before), Some(now)) => now > before, _ => true };
    // The track's own page is shown: its start button is a new one.
    let shown = loop {
        if let Some(seen) = look(&window, repeat_one).await? {
            if seen.page.as_deref() == Some(id) && seen.shown { break tokio::time::Instant::now(); }
        }
        if tokio::time::Instant::now() >= limit { return Err("playback-timeout"); }
        wait(50).await;
    };
    // Spotify's page often starts a track it is opened on by itself: pressing then would stop it.
    // So the button is pressed only when nothing plays after a moment, and once more if needed.
    let mut pressed_at: Option<tokio::time::Instant> = None;
    let mut presses = 0;
    loop {
        // The button starts the track when the player still holds the one before, and resumes
        // it when it is loaded but stands still; pressed on a track that plays it would stop it.
        let mut press = true;
        let mut loading = false;
        if let Some(seen) = look(&window, repeat_one).await? {
            if seen.playing && seen.page.as_deref() == Some(id) && ours(&seen) {
                let _ = ask(&window, serde_json::json!({"do": "open"})).await;
                return Ok(seen);
            }
            press = !(seen.playing && ours(&seen));
            loading = !same && loaded_before.zip(seen.loads).is_some_and(|(before, now)| now > before);
        }
        let now = tokio::time::Instant::now();
        if now >= limit { return Err("playback-timeout"); }
        // A track the page has begun to load by itself is given the time to start.
        let due = match pressed_at { None => now >= shown + Duration::from_millis(if loading { 2000 } else { 700 }), Some(at) => now >= at + Duration::from_millis(3500) };
        if due && press && presses < 3 {
            let pressed = ask(&window, serde_json::json!({"do": "press", "id": id})).await;
            if pressed.is_some_and(|answer| answer["pressed"].as_bool() == Some(true)) { presses += 1; pressed_at = Some(now); }
        }
        wait(60).await;
    }
}

impl SpotifyConnect {
    /// A selection for the web player: Aster keeps the list and its order.
    pub(super) async fn start_on_web(&self, uris: Vec<String>, start_index: usize) -> Result<(), &'static str> {
        let shuffle = self.receiver.lock().unwrap().controls.shuffle;
        if !shuffle { return self.play_order(uris, start_index).await; }
        let mut items: Vec<(u64, String)> = uris.into_iter().map(|uri| (0, uri)).collect();
        items.swap(0, start_index);
        shuffled(&mut items[1..]);
        self.play_order(items.into_iter().map(|(_, uri)| uri).collect(), 0).await
    }

    /// Plays a list on the page in the order it is given.
    pub(super) async fn play_order(&self, uris: Vec<String>, at: usize) -> Result<(), &'static str> {
        let app = self.app.clone().ok_or("playback")?;
        let request = {
            let mut receiver = self.receiver.lock().unwrap();
            if let Some(error) = receiver.playback_error() { return Err(error); }
            receiver.selection = receiver.selection.wrapping_add(1);
            receiver.pending_play = true;
            receiver.selection
        };
        {
            let mut order = ORDER.lock().unwrap();
            let mut serial = order.serial;
            let items: Vec<(u64, String)> = uris.into_iter().map(|uri| { serial += 1; (serial, uri) }).collect();
            *order = Order { items, at, serial };
        }
        let reply = {
            let mut driver = DRIVER.lock().unwrap();
            if driver.as_ref().map_or(true, |sender| sender.is_closed()) {
                let (sender, steps) = mpsc::unbounded_channel();
                *driver = Some(sender);
                tauri::async_runtime::spawn(self.clone().drive(app, steps));
            }
            let (send, reply) = oneshot::channel();
            driver.as_ref().ok_or("playback")?.send(Step::Start(send)).map_err(|_| "playback")?;
            reply
        };
        // The player waits 28 s for this answer, and Aster's own player may have used two of them.
        let result = tokio::time::timeout(Duration::from_secs(24), reply).await
            .map_err(|_| "playback-timeout").and_then(|answer| answer.map_err(|_| "playback")).and_then(|answer| answer);
        if self.receiver.lock().unwrap().selection != request { return Err("superseded"); }
        // Without Spotify's sign-in in Aster's pages there is no web player either: the player
        // then says what Spotify does, as before.
        result.map_err(|error| if error == "spotify-web-signed-out" { "audio-key-refused" } else { error })
    }

    pub(super) async fn web_queue(&self, change: Option<QueueChange>) -> Result<Option<MusicQueue>, &'static str> {
        if let Some(change) = change {
            let jump = {
                let mut order = ORDER.lock().unwrap();
                let place = order.items.iter().position(|(id, uri)| id.to_string() == change.id && *uri == change.uri).ok_or("playback")?;
                match change.action.as_str() {
                    "jump" => { order.at = place; true }
                    "remove" if place > order.at => { order.items.remove(place); false }
                    _ => return Err("playback"),
                }
            };
            if jump {
                let (answer, reply) = oneshot::channel();
                if !send(Step::Start(answer)) { return Err("playback"); }
                tokio::time::timeout(Duration::from_secs(10), reply).await.map_err(|_| "playback")?.map_err(|_| "playback")??;
            }
        }
        let Some(session) = self.home_session() else { return Ok(None) };
        let (current, next) = {
            let order = ORDER.lock().unwrap();
            let item = |(id, uri): &(u64, String)| QueueTrack { uid: id.to_string(), uri: uri.clone(), user_queued: false, can_remove: true };
            (order.items.get(order.at).map(item), order.items.iter().skip(order.at + 1).take(80).map(item).collect::<Vec<_>>())
        };
        let Some(current) = current else { return Ok(None) };
        let next = futures::stream::iter(next).map(|item| queue_entry(session.clone(), NAMES.clone(), item)).buffered(7)
            .filter_map(|entry| async move { entry }).collect();
        let current = queue_entry(session.clone(), NAMES.clone(), QueueTrack { can_remove: false, ..current });
        let (current, next) = futures::join!(current, next);
        Ok(Some(MusicQueue { current, next }))
    }

    /// Volume, shuffle and repeat while the page plays.
    pub(super) fn web_change(&self, change: PlayerChange) -> PlayerControls {
        let mut receiver = self.receiver.lock().unwrap();
        if let Some(level) = change.volume.filter(|level| level.is_finite()).map(|level| level.clamp(0.0, 1.0)) {
            receiver.controls.volume = level;
            volume(level * f32::from_bits(self.preview_gain.load(Ordering::Relaxed)));
            crate::music_volume::save(&self.path.with_file_name("spotify-volume"), f64::from(level));
        }
        if let Some(shuffle) = change.shuffle {
            if shuffle && !receiver.controls.shuffle { reshuffle(); }
            receiver.controls.shuffle = shuffle;
        }
        if let Some(repeat) = change.repeat { receiver.controls.repeat = repeat; }
        receiver.controls
    }

    /// Asks for the keys of this track and the next while the page plays: nothing is heard of it. Two given, or all
    /// of them known already, and Aster's own player can go on with the list.
    async fn try_own(self) {
        let next: Vec<String> = { let order = ORDER.lock().unwrap(); order.items.iter().skip(order.at).take(8).map(|(_, uri)| uri.clone()).collect() };
        let given = async {
            let session = self.home_session()?;
            let (mut given, mut seen) = (0, 0);
            for uri in next {
                let Ok(track) = SpotifyUri::from_uri(&uri) else { continue };
                let Ok(id) = librespot::core::SpotifyId::try_from(&track) else { continue };
                let item = tokio::time::timeout(Duration::from_secs(4), AudioItem::get_file(&session, track)).await.ok()?.ok()?;
                let formats = match self.receiver.lock().unwrap().quality {
                    SpotifyQuality::VeryHigh => [AudioFileFormat::OGG_VORBIS_320, AudioFileFormat::OGG_VORBIS_160, AudioFileFormat::OGG_VORBIS_96],
                    SpotifyQuality::High => [AudioFileFormat::OGG_VORBIS_160, AudioFileFormat::OGG_VORBIS_96, AudioFileFormat::OGG_VORBIS_320],
                    SpotifyQuality::Medium => [AudioFileFormat::OGG_VORBIS_96, AudioFileFormat::OGG_VORBIS_160, AudioFileFormat::OGG_VORBIS_320],
                };
                let Some(file) = formats.iter().find_map(|format| item.files.get(format).copied()) else { continue };
                seen += 1;
                if session.audio_key().knows(&file) { continue; }
                session.audio_key().request(id, file).await.ok()?;
                given += 1;
                if given == 2 { break; }
            }
            (seen > 0).then_some(given)
        }.await;
        {
            let mut state = STATE.lock().unwrap();
            if active() {
                match given {
                    Some(_) => { BACK.store(true, Ordering::Release); crate::log::info("Spotify Connect: keys given again, Aster's own player takes the list back at the next track"); }
                    None => {
                        state.refused += 1;
                        put_off(&mut state, &self.path);
                        crate::log::info(&format!("Spotify Connect: keys still not given, asked again in {} min", TRIES[state.refused.min(TRIES.len() - 1)]));
                    }
                }
            }
        }
        TRYING.store(false, Ordering::Release);
    }

    /// The list goes back to Aster's own player, from its current track.
    fn back_to_own(self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async move {
            let (list, at) = {
                let shuffle = self.receiver.lock().unwrap().controls.shuffle;
                let order = ORDER.lock().unwrap();
                let list: Vec<String> = order.items.iter().map(|(_, uri)| uri.clone()).collect();
                // Mixed: the player mixes what it is given, so only what is still to be heard.
                if shuffle { (list[order.at.min(list.len())..].to_vec(), 0) } else { (list, order.at) }
            };
            if let Err(error) = self.start_selection(list, at, false).await {
                if error == "superseded" { return; }
                crate::log::warn(&format!("Spotify Connect: the list was not taken back ({error})"));
                self.receiver.lock().unwrap().media.playing = false;
                self.told();
            }
        })
    }

    fn told(&self) {
        if let Some(app) = &self.app { let _ = tauri::Emitter::emit(app, "spotify-media-changed", ()); }
    }

    /// The current track of the list starts on the page and becomes what the player shows.
    async fn web_track(&self, app: &tauri::AppHandle) -> Result<Seen, &'static str> {
        let uri = { let order = ORDER.lock().unwrap(); order.items.get(order.at).map(|(_, uri)| uri.clone()) }.ok_or("playback")?;
        let id = id_of(&uri).ok_or("playback")?.to_owned();
        let level = { let mut receiver = self.receiver.lock().unwrap(); receiver.pending_play = true; receiver.controls.volume * f32::from_bits(self.preview_gain.load(Ordering::Relaxed)) };
        // Its name, artists and picture come from Spotify as for Aster's own player.
        let named = async {
            let session = self.home_session()?;
            let track = SpotifyUri::from_uri(&uri).ok()?;
            tokio::time::timeout(Duration::from_secs(4), AudioItem::get_file(&session, track)).await.ok()?.ok()
        };
        let started = std::time::Instant::now();
        let repeat_one = matches!(self.receiver.lock().unwrap().controls.repeat, RepeatMode::One);
        let (seen, named) = futures::join!(play_on_page(app, &id, level, repeat_one), named);
        let seen = match seen {
            Ok(seen) => seen,
            Err(error) => { crate::log::warn(&format!("Spotify web player: track not started ({error}) after {} ms", started.elapsed().as_millis())); return Err(error); }
        };
        crate::log::info(&format!("Spotify web player: playing after {} ms", started.elapsed().as_millis()));
        crate::spotify_web::player_sounds(true);
        {
            let _switch = crate::music_exclusive::SWITCH.lock().unwrap();
            let mut receiver = self.receiver.lock().unwrap();
            match named {
                Some(audio_item) => update_media(&mut receiver.media, PlayerEvent::TrackChanged { audio_item: Box::new(audio_item) }),
                None => receiver.media = SpotifyMedia {
                    uri: Some(uri.clone()), app: "Spotify Connect", title: seen.title.clone(), artist: seen.artist.clone(),
                    album: Some(seen.album.clone()).filter(|album| !album.is_empty()), cover: seen.art.clone(),
                    duration: seen.duration.unwrap_or_default(), ..SpotifyMedia::default()
                },
            }
            receiver.media.uri = Some(uri.clone());
            if receiver.media.duration <= 0.0 { receiver.media.duration = seen.duration.unwrap_or_default(); }
            receiver.media.playing = true;
            receiver.media.elapsed = seen.position.unwrap_or_default();
            receiver.pending_play = false;
            receiver.yielding = false;
            position_told();
            let track = SpotifyRecentTrack::from_media(uri.clone(), &receiver.media);
            receiver.recent.retain(|previous| previous.uri != track.uri);
            receiver.recent.insert(0, track);
            receiver.recent.truncate(24);
        }
        crate::music_exclusive::spotify_started(app);
        self.told();
        Ok(seen)
    }

    /// The list moves on by itself when a track ends. `false` when it has ended.
    fn web_advance(&self) -> bool {
        let repeat = self.receiver.lock().unwrap().controls.repeat;
        let mut order = ORDER.lock().unwrap();
        if order.items.is_empty() { return false; }
        match repeat {
            RepeatMode::One => true,
            _ if order.at + 1 < order.items.len() => { order.at += 1; true }
            RepeatMode::All => { order.at = 0; true }
            RepeatMode::Off => false,
        }
    }

    async fn drive(self, app: tauri::AppHandle, mut steps: mpsc::UnboundedReceiver<Step>) {
        let mut pace = LOOK;
        let mut look_at = tokio::time::Instant::now();
        let mut levels_at = tokio::time::Instant::now();
        // Said once in the log: how the sound of the page is heard.
        let mut sound_told: Option<(bool, bool)> = None;
        // What the page was last seen doing with Aster's track: none while nothing was started.
        let mut last: Option<Seen> = None;
        let mut title = String::new();
        // The page names the new track a moment after it starts it: until then its name is still awaited.
        let mut settled = tokio::time::Instant::now();
        // Times the page stopped a track far from its end, lately.
        let mut interrupted: Vec<tokio::time::Instant> = Vec::new();
        loop {
            // A track to start now: asked by the player, or the next of the list.
            let mut start: Option<Option<oneshot::Sender<Result<(), &'static str>>>> = None;
            tokio::select! {
                biased;
                step = steps.recv() => {
                    let window = app.get_webview_window(crate::spotify_web::WEB_PLAYER);
                    match step {
                        None | Some(Step::Stop) => break,
                        Some(Step::Start(reply)) => start = Some(Some(reply)),
                        Some(Step::Volume(level)) => if let Some(window) = &window { let _ = ask(window, serde_json::json!({"do": "volume", "level": level})).await; },
                        Some(step @ (Step::Toggle | Step::Play | Step::Pause)) => if let (Some(window), true) = (&window, last.is_some()) {
                            let want = match step { Step::Play => Some(true), Step::Pause => Some(false), _ => None };
                            let command = match want { Some(want) => serde_json::json!({"do": "toggle", "want": want}), None => serde_json::json!({"do": "toggle"}) };
                            let _ = ask(window, command).await;
                        },
                        Some(Step::Next) => if last.is_some() {
                            let more = { let mut order = ORDER.lock().unwrap(); if order.at + 1 < order.items.len() { order.at += 1; true } else if !order.items.is_empty() { order.at = 0; true } else { false } };
                            if more { start = Some(None); }
                        },
                        Some(Step::Previous) => if let Some(seen) = &last {
                            // As every player does: back to the beginning first, to the track before from there.
                            if seen.position.unwrap_or_default() <= 3.0 { let mut order = ORDER.lock().unwrap(); order.at = order.at.saturating_sub(1); }
                            start = Some(None);
                        },
                    }
                }
                // The levels of the sound, for the player on screen: read only while it shows them.
                _ = tokio::time::sleep_until(levels_at), if last.as_ref().is_some_and(|seen| seen.routed && seen.playing) && self.meter.lock().unwrap().wanted() => {
                    levels_at = tokio::time::Instant::now() + LEVELS;
                    let Some(window) = app.get_webview_window(crate::spotify_web::WEB_PLAYER) else { break };
                    if let Some(levels) = ask(&window, serde_json::json!({"do": "levels"})).await {
                        let level = |key: &str| levels["levels"][key].as_f64().unwrap_or_default() as f32;
                        self.meter.lock().unwrap().publish(crate::spotify_pcm::PlaybackLevels::measured(level("energy"), level("bass"), level("mid"), level("treble")));
                    }
                }
                _ = tokio::time::sleep_until(look_at), if last.is_some() => {
                    look_at = tokio::time::Instant::now() + pace;
                    let Some(window) = app.get_webview_window(crate::spotify_web::WEB_PLAYER) else { break };
                    if crate::spotify_web::keep_player_unseen(&window) { crate::log::warn("Spotify web player: the page had become visible, hidden again"); }
                    let repeat_one = matches!(self.receiver.lock().unwrap().controls.repeat, RepeatMode::One);
                    let Ok(Some(seen)) = look(&window, repeat_one).await else { continue };
                    if sound_told != Some((seen.hooked, seen.routed)) {
                        sound_told = Some((seen.hooked, seen.routed));
                        crate::log::info(&format!("Spotify web player: sound {} ({}{}), end of track {}",
                            if seen.routed { "through Aster's equalizer and surround mix" } else { "as the page plays it" },
                            seen.sound.as_deref().unwrap_or("no mix"), seen.error.as_deref().map(|error| format!(", {error}")).unwrap_or_default(),
                            if seen.hooked { "told by the player" } else { "by the clock" }));
                    }
                    if tokio::time::Instant::now() < settled && !seen.title.is_empty() { title = seen.title.clone(); }
                    if seen.playing && try_due() { tauri::async_runtime::spawn(self.clone().try_own()); }
                    let before = last.clone().unwrap_or_default();
                    let left = |seen: &Seen| seen.duration.zip(seen.position).map(|(duration, position)| duration - position);
                    let near_end = left(&before).is_some_and(|left| left < 4.0);
                    pace = if seen.hooked && seen.playing && left(&seen).is_some_and(|left| left < 1.5) { LOOK_AT_END } else { LOOK };
                    look_at = tokio::time::Instant::now() + pace;
                    // The track is at its end. The player says so itself, to the last sample; with
                    // «repeat one» it goes on by itself. Without the player it is told by the clock,
                    // or because the page stopped or moved on there.
                    let ended = if seen.hooked && before.hooked { seen.ends != before.ends && !repeat_one }
                        else { (seen.playing && seen.title == title && left(&seen).is_some_and(|left| left <= BEFORE_END))
                            || (near_end && before.playing && (!seen.playing || seen.title != title)) };
                    // A track «ended» far from its end did not end: something took the playback away from
                    // the page (another device of the account, the network). The list is never run through
                    // for that: the track is taken up again, and after a few times in a minute the player
                    // stops and waits, instead of skipping from track to track without a sound.
                    if ended && left(&before).is_some_and(|left| left > 10.0) {
                        interrupted.retain(|at| at.elapsed() < Duration::from_secs(60));
                        interrupted.push(tokio::time::Instant::now());
                        crate::log::warn(&format!("Spotify web player: the track stopped {} s before its end ({} in a minute), {}",
                            left(&before).unwrap_or_default().round(), interrupted.len(),
                            if interrupted.len() <= 3 { "taken up again" } else { "the player waits" }));
                        if interrupted.len() <= 3 {
                            let _ = ask(&window, serde_json::json!({"do": "toggle", "want": true})).await;
                            last = Some(seen);
                        } else {
                            interrupted.clear();
                            let _ = ask(&window, serde_json::json!({"do": "toggle", "want": false})).await;
                            crate::spotify_web::player_sounds(false);
                            self.receiver.lock().unwrap().media.playing = false;
                            self.told();
                            last = Some(seen);
                        }
                        continue;
                    }
                    if ended {
                        pace = LOOK;
                        if self.web_advance() { start = Some(None); }
                        else {
                            let _ = ask(&window, serde_json::json!({"do": "toggle", "want": false})).await;
                            crate::spotify_web::player_sounds(false);
                            self.receiver.lock().unwrap().media.playing = false;
                            self.told();
                            last = None;
                            crate::log::info("Spotify web player: the list has ended");
                        }
                    } else {
                        let changed = {
                            let mut receiver = self.receiver.lock().unwrap();
                            let changed = receiver.media.playing != seen.playing;
                            receiver.media.playing = seen.playing;
                            if receiver.yielding && seen.playing { receiver.yielding = false; }
                            if let Some(position) = seen.position.filter(|_| changed || seen.position != before.position) {
                                receiver.media.elapsed = position;
                                position_told();
                            }
                            // Another device chose a different track on this player: the player shows what is heard.
                            if seen.title != title && !seen.title.is_empty() && seen.title != receiver.media.title {
                                receiver.media.title = seen.title.clone();
                                receiver.media.artist = seen.artist.clone();
                                receiver.media.album = Some(seen.album.clone()).filter(|album| !album.is_empty());
                                receiver.media.cover = seen.art.clone();
                                receiver.media.uri = None;
                                receiver.media.metadata = SpotifyTrackMetadata::default();
                                if let Some(duration) = seen.duration { receiver.media.duration = duration; }
                                true
                            } else { changed }
                        };
                        crate::spotify_web::player_sounds(seen.playing);
                        if changed { self.told(); }
                        last = Some(seen);
                    }
                }
            }
            let Some(reply) = start else { continue };
            if reply.is_none() && BACK.load(Ordering::Acquire) {
                if let Some(window) = app.get_webview_window(crate::spotify_web::WEB_PLAYER) { let _ = ask(&window, serde_json::json!({"do": "toggle", "want": false})).await; }
                self.receiver.lock().unwrap().pending_play = true;
                tauri::async_runtime::spawn(self.clone().back_to_own());
                break;
            }
            // A track that does not start is passed over, twice at most: then the list stops.
            let mut outcome = self.web_track(&app).await;
            let mut passed = 0;
            while reply.is_none() && outcome.is_err() && passed < 2 && self.web_advance() {
                passed += 1;
                outcome = self.web_track(&app).await;
            }
            match &outcome {
                Ok(seen) => { title = seen.title.clone(); settled = tokio::time::Instant::now() + Duration::from_secs(4); last = Some(seen.clone()); }
                Err(_) => {
                    last = None;
                    crate::spotify_web::player_sounds(false);
                    let mut receiver = self.receiver.lock().unwrap();
                    receiver.media.playing = false;
                    receiver.pending_play = false;
                    drop(receiver);
                    self.told();
                }
            }
            if let Some(reply) = reply { let _ = reply.send(outcome.map(|_| ())); }
        }
        crate::spotify_web::player_sounds(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_track_of_spotify_reaches_the_page() {
        assert_eq!(id_of("spotify:track:1RlQcYsgqSGqkK93oCbw8o"), Some("1RlQcYsgqSGqkK93oCbw8o"));
        for uri in ["spotify:track:short", "spotify:album:1RlQcYsgqSGqkK93oCbw8o", "spotify:track:1RlQcYsgqSGqkK93oCbw8/", "https://open.spotify.com/track/1RlQcYsgqSGqkK93oCbw8o"] {
            assert_eq!(id_of(uri), None, "{uri}");
        }
    }

    #[test]
    fn the_web_player_goes_on_from_the_refused_track() {
        let uri = |n: usize| format!("spotify:track:{n:022}");
        let chosen: Vec<String> = [1, 2, 3, 2, 4].map(uri).to_vec();
        let ahead = |list: &[(usize, bool)]| list.iter().map(|(n, queued)| (uri(*n), *queued)).collect::<Vec<_>>();
        let recent = HashSet::new();
        // The whole list stays, at the place the next track follows; the player may have moved on already.
        assert_eq!(taken_up(&chosen, &uri(2), ahead(&[(2, false), (4, false)]), false, &recent), (chosen.clone(), 3));
        assert_eq!(taken_up(&chosen, &uri(2), ahead(&[(3, false), (2, false), (4, false)]), false, &recent), (chosen.clone(), 1));
        assert_eq!(taken_up(&chosen, &uri(4), ahead(&[]), false, &recent), (chosen.clone(), 4));
        // What was queued by hand comes next.
        assert_eq!(taken_up(&chosen, &uri(1), ahead(&[(9, true), (2, false)]), false, &recent), ([1, 9, 2, 3, 2, 4].map(uri).to_vec(), 0));
        // Mixed, or a list chosen elsewhere: the order the player had.
        assert_eq!(taken_up(&chosen, &uri(3), ahead(&[(3, false), (4, false), (1, false)]), true, &recent), ([3, 4, 1].map(uri).to_vec(), 0));
        assert_eq!(taken_up(&chosen, &uri(7), ahead(&[(8, false), (1, false)]), false, &recent), ([7, 8, 1].map(uri).to_vec(), 0));
    }

    #[test]
    fn mixing_keeps_every_track_once() {
        let mut list: Vec<(u64, String)> = (0..50).map(|n| (n, n.to_string())).collect();
        shuffled(&mut list);
        let mut ids: Vec<u64> = list.iter().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        assert_eq!(ids, (0..50).collect::<Vec<_>>());
    }
}
