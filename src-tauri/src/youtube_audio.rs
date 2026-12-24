use crate::failure::{Code, Failure};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::process::Stdio;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::process::Command;

#[path = "youtube_cancel.rs"]
mod cancellation;
#[cfg(windows)]
#[path = "youtube_job.rs"]
mod extractor_job;
#[path = "youtube_account.rs"]
mod account;
#[path = "youtube_embedded.rs"]
mod embedded;
#[path = "youtube_proof.rs"]
mod proof;

const UNAVAILABLE: &str = "YouTube audio is unavailable for this video.";
const VERIFICATION: &str = "YouTube requires verification before providing this audio.";
const SEARCH_FAILED: &str = "Could not search YouTube. Try again.";
const RATE_LIMIT: &str = "YouTube is limiting requests. Try again in a minute.";
const NO_AUDIO: Failure = Failure::fixed(Code::YoutubeUnavailable, UNAVAILABLE);
const NEEDS_VERIFICATION: Failure = Failure::fixed(Code::YoutubeVerification, VERIFICATION);
const NO_SEARCH: Failure = Failure::fixed(Code::YoutubeSearchFailed, SEARCH_FAILED);
const LIMITED: Failure = Failure::fixed(Code::YoutubeRateLimited, RATE_LIMIT);
static RETRY_AFTER: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

fn extractor_error(stderr: &str, fallback: &Failure) -> Failure {
    if stderr.contains("429") && stderr.to_ascii_lowercase().contains("too many requests") {
        *RETRY_AFTER.lock().unwrap() = Some(std::time::Instant::now() + Duration::from_secs(60));
        return LIMITED;
    }
    if stderr.contains("Sign in to confirm") {
        NEEDS_VERIFICATION
    } else {
        fallback.clone()
    }
}

static REQUESTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Deserialize, Serialize)]
pub(crate) struct YouTubeResult {
    id: String,
    title: String,
    uploader: Option<String>,
    duration: Option<f64>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct YouTubeAudio {
    id: String,
    pub(crate) title: String,
    pub(crate) url: String,
    #[serde(default)]
    pub(crate) duration: Option<f64>,
    #[serde(default, skip_serializing)]
    pub(crate) http_headers: std::collections::HashMap<String, String>,
    /// Set when only a file with a picture could be had (the embedded player's): the audio is taken out of it.
    #[serde(default, skip_serializing)]
    vcodec: Option<String>,
}

impl YouTubeAudio {
    pub(crate) fn has_video(&self) -> bool {
        self.vcodec.as_deref().is_some_and(|codec| !codec.is_empty() && codec != "none")
    }
}

fn video_id(value: &str) -> bool {
    value.len() == 11
        && value
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-'))
}

pub(crate) fn youtube_media_url(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && host.ends_with(".googlevideo.com"))
    .then_some(url)
}

async fn command_output(
    app: &AppHandle,
    arguments: &[&str],
    target: &str,
    failure: Failure,
) -> Result<String, Failure> {
    if !cfg!(windows) {
        return Err(failure);
    }
    let _slot = tokio::time::timeout(Duration::from_secs(15), REQUESTS.acquire())
        .await
        .map_err(|_| failure.clone())?
        .map_err(|_| failure.clone())?;
    if RETRY_AFTER
        .lock()
        .unwrap()
        .is_some_and(|end| end > std::time::Instant::now())
    {
        return Err(LIMITED);
    }
    let mut last = failure.clone();
    let mut attempted = false;
    for candidate in crate::youtube_tool::candidates(app) {
        let Some(executable) = candidate.verified().await else { continue; };
        match run_extractor(app, &executable, arguments, target, &failure).await {
            Ok(output) => {
                if attempted {
                    crate::log::warn(&format!("yt-dlp: the updated extractor failed; {} worked", file_name(&executable)));
                }
                return Ok(output);
            }
            // A limit or a verification request comes from YouTube: another extractor would get the same.
            Err(error) if error.is(Code::YoutubeRateLimited) || error.is(Code::YoutubeVerification) => return Err(error),
            Err(error) => {
                last = error;
                attempted = true;
            }
        }
    }
    Err(last)
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

async fn run_extractor(
    app: &AppHandle,
    executable: &std::path::Path,
    arguments: &[&str],
    target: &str,
    failure: &Failure,
) -> Result<String, Failure> {
    // The engine is given through Aster's script, which keeps the player the extractor has read (see
    // youtube_embedded.rs). Should the extractor get no answers that way, it runs again with the engine itself.
    let script = embedded::shim(app);
    let through_script = script.is_some();
    let result = extractor_run(app, executable, arguments, target, failure, script).await;
    if through_script && result.is_err() && embedded::shim_off() {
        return extractor_run(app, executable, arguments, target, failure, None).await;
    }
    result
}

async fn extractor_run(
    app: &AppHandle,
    executable: &std::path::Path,
    arguments: &[&str],
    target: &str,
    failure: &Failure,
    script: Option<(std::path::PathBuf, std::path::PathBuf)>,
) -> Result<String, Failure> {
    let mut job = Command::new(executable);
    let runtime = app.path().resource_dir().map_err(|_| failure.clone())?.join("YouTubeRuntime/qjs.exe");
    let through_script = script.is_some();
    match script {
        Some((script, engine)) => {
            job.args(["--js-runtimes", &format!("quickjs:{}", script.display())]).env("ASTER_QJS", engine);
        }
        None if runtime.is_file() => {
            job.args(["--js-runtimes", &format!("quickjs:{}", runtime.display())]);
        }
        None => {}
    }
    // YouTube's player script and the answers worked out from it stay the same for hours. Kept in
    // Aster's own cache, they are fetched and solved once instead of before every preview.
    // Nothing from an account goes there: no cookies are ever given to the extractor.
    let cache = crate::paths::get().cache().join("yt-dlp");
    if std::fs::create_dir_all(&cache).is_ok() {
        job.arg("--cache-dir").arg(&cache);
    } else {
        job.arg("--no-cache-dir");
    }
    job.current_dir(executable.parent().ok_or_else(|| failure.clone())?)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONHOME")
        .kill_on_drop(true)
        .args([
            "--ignore-config",
            "--no-plugin-dirs",
            "--no-update",
            "--socket-timeout",
            "10",
            "--retries",
            "0",
            "--skip-download",
            "--quiet",
        ])
        .args(arguments)
        .args(["--", target]);
    job.stdout(Stdio::piped());
    #[cfg(windows)]
    let (_job_tree, child) = extractor_job::spawn(&mut job).map_err(|error| {
        crate::failure::warn(failure.code, &format!("yt-dlp ({}) could not start: {error}", file_name(executable)));
        failure.clone()
    })?;
    #[cfg(not(windows))]
    let child = job.spawn().map_err(|_| failure.clone())?;
    let output = tokio::time::timeout(Duration::from_secs(90), child.wait_with_output())
        .await
        .map_err(|_| {
            crate::failure::warn(failure.code, &format!("yt-dlp ({}) gave no answer in 90 s", file_name(executable)));
            failure.clone()
        })?
        .map_err(|_| failure.clone())?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        if through_script && (["[jsc", "QuickJS", "JavaScript runtime", "challenge"].iter().any(|mark| error.contains(mark))) { embedded::shim_failed(); }
        let outcome = extractor_error(&error, failure);
        // What yt-dlp said, in the log: without it a failure can't be told apart from another.
        let tail: String = error.trim().chars().rev().take(900).collect::<Vec<_>>().into_iter().rev().collect();
        crate::failure::warn(outcome.code, &format!("yt-dlp ({}) failed, exit {:?}: {}", file_name(executable), output.status.code(), tail.replace(['\r', '\n'], " | ")));
        return Err(outcome);
    }
    if output.stdout.len() > 128 * 1024 {
        return Err(failure.clone());
    }
    String::from_utf8(output.stdout).map_err(|_| failure.clone())
}

#[tauri::command]
pub(crate) async fn search_youtube_audio(
    app: AppHandle,
    query: String,
) -> Result<Vec<YouTubeResult>, String> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 160 || query.chars().any(char::is_control) {
        return Ok(vec![]);
    }
    let output = command_output(
        &app,
        &[
            "--flat-playlist",
            "--print",
            "%(.{id,title,uploader,duration})j",
        ],
        &format!("ytsearch12:{query}"),
        NO_SEARCH,
    )
    .await?;
    Ok(output
        .lines()
        .filter_map(|row| serde_json::from_str::<YouTubeResult>(row).ok())
        .filter(|row| video_id(&row.id) && !row.title.trim().is_empty())
        .take(12)
        .collect())
}

/// `fresh`: the player could not open the address it was given last time, so ask again.
#[tauri::command]
pub(crate) async fn resolve_youtube_audio(
    app: AppHandle,
    id: String,
    fresh: Option<bool>,
) -> Result<YouTubeAudio, String> {
    if !video_id(&id) {
        return Err(UNAVAILABLE.into());
    }
    if fresh == Some(true) {
        forget_stream(&id);
        return Ok(resolved::get(&app, &id).await?);
    }
    // Andrea, 24 Dec: the preview of a theme took twelve seconds to start, the extractor's time. Listening asks
    // the service's own player first, as the Music tab does: half a second. An address the player can't open
    // is asked again with `fresh`, by the extractor.
    Ok(stream(&app, &id, true).await?)
}

/// The address a file is saved from: the extractor's, which the service serves at full speed.
async fn address_to_save(app: &AppHandle, id: &str, fresh: bool) -> Result<YouTubeAudio, String> {
    if !video_id(id) { return Err(UNAVAILABLE.into()); }
    if fresh { resolved::forget(id); }
    Ok(resolved::get(app, id).await?)
}

/// Called when a music panel opens: gets the slow first steps going before anything is pressed,
/// so the first preview does not wait for them.
#[tauri::command]
pub(crate) fn warm_youtube_audio(app: AppHandle) {
    if cfg!(windows) && route::wants_proof() {
        proof::warm(&app);
    }
    warm(&app);
}

/// A YouTube Music account was just signed in.
pub(crate) fn account_changed() {
    account::forget();
}

/// Gets the embedded player ready to be asked directly: the first track then starts like the others.
pub(crate) fn warm(app: &AppHandle) {
    const VIDEO: &str = "jNQXAC9IVRw";
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !cfg!(windows) || RUNNING.swap(true, std::sync::atomic::Ordering::Relaxed) { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        embedded::warm(&app, VIDEO).await;
        account::warm(&app).await;
        RUNNING.store(false, std::sync::atomic::Ordering::Relaxed);
    });
}

/// The ways of asking for a video's audio, tried in turn. Each costs one run of the extractor,
/// a few seconds, so the one that worked last goes first (see `route`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Route {
    /// The mobile web client with Aster's own proof-of-origin token.
    Proof,
    /// The extractor's own choice of clients.
    Plain,
    /// Andrea, 19 Dec: themes refused with «Sign in to confirm you're not a bot». YouTube's own embedded
    /// player, the one any website may show, still plays those videos without an account; it offers only
    /// files with a picture, so the smallest one with sound is taken and its audio kept (see has_video).
    Embedded,
}

/// Which route to try first. YouTube refuses a route for days, not for one video, so the one that
/// worked last is kept in Aster's cache folder and the first preview after a restart starts there
/// too. Only the route's name and the time are written: never a token, cookie or visitor data.
/// It only orders the attempts; when it fails, the other routes still run.
mod route {
    use super::Route;
    use std::sync::Mutex;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    /// With nothing remembered: the embedded player is the route that gives audio without an account
    /// most often, then the proof, then the extractor's own clients.
    const ORDER: [Route; 3] = [Route::Embedded, Route::Proof, Route::Plain];
    const MEMORY: Duration = Duration::from_secs(7 * 24 * 3600);
    /// The file is rewritten when the route changes, or at most once an hour to renew its time.
    const RENEW: Duration = Duration::from_secs(3600);
    /// None until read from the file; then the route and when it last worked, in Unix seconds.
    static LAST: Mutex<Option<Option<(Route, u64)>>> = Mutex::new(None);

    fn file() -> std::path::PathBuf {
        crate::paths::get().cache().join("youtube-route.json")
    }

    fn now() -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_secs()).unwrap_or(0)
    }

    fn name(route: Route) -> &'static str {
        match route { Route::Proof => "proof", Route::Plain => "plain", Route::Embedded => "embedded" }
    }

    pub(super) fn parse(text: &str) -> Option<(Route, u64)> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let route = ORDER.into_iter().find(|route| value["route"].as_str() == Some(name(*route)))?;
        Some((route, value["at"].as_u64()?))
    }

    pub(super) fn order_from(last: Option<(Route, u64)>, now: u64) -> Vec<Route> {
        let first = last.filter(|(_, at)| *at <= now && now - at < MEMORY.as_secs()).map(|(route, _)| route);
        first.into_iter().chain(ORDER.into_iter().filter(|route| Some(*route) != first)).collect()
    }

    fn remembered() -> Option<(Route, u64)> {
        *LAST.lock().unwrap().get_or_insert_with(|| std::fs::read_to_string(file()).ok().and_then(|text| parse(&text)))
    }

    pub(super) fn order() -> Vec<Route> {
        order_from(remembered(), now())
    }

    pub(super) fn worked(route: Route) {
        let at = now();
        let previous = remembered();
        *LAST.lock().unwrap() = Some(Some((route, at)));
        if previous.is_some_and(|(known, when)| known == route && at.saturating_sub(when) < RENEW.as_secs()) {
            return;
        }
        let text = serde_json::json!({ "route": name(route), "at": at }).to_string();
        let path = file();
        if let Some(folder) = path.parent() { let _ = std::fs::create_dir_all(folder); }
        if std::fs::write(&path, text).is_err() {
            crate::log::warn("YouTube audio: could not save the route that worked");
        }
    }

    /// A proof page is worth starting only when the proof is the route that has been working.
    pub(super) fn wants_proof() -> bool {
        order().first() == Some(&Route::Proof)
    }
}

async fn by_route(app: &AppHandle, route: Route, id: &str, target: &str, wait_for_proof: bool) -> Result<Option<YouTubeAudio>, Failure> {
    let (client, format, fields) = match route {
        Route::Proof => return with_proof(app, id, target, wait_for_proof).await,
        Route::Plain => (None, "ba[ext=m4a][protocol=https]/ba[ext=webm][protocol=https]", "%(.{id,title,duration,url,http_headers})j"),
        Route::Embedded => (Some("youtube:player_client=web_embedded"),
            "ba[protocol=https]/wa*[protocol=https][acodec!=none][ext=mp4]", "%(.{id,title,duration,url,http_headers,vcodec})j"),
    };
    let mut arguments = vec!["--no-playlist"];
    if let Some(client) = client {
        arguments.extend(["--extractor-args", client]);
    }
    arguments.extend(["-f", format, "--print", fields]);
    let output = command_output(app, &arguments, target, NO_AUDIO).await?;
    Ok(audio_from(&output, id))
}

async fn resolve(app: &AppHandle, id: &str) -> Result<YouTubeAudio, Failure> {
    let target = format!("https://www.youtube.com/watch?v={id}");
    let started = std::time::Instant::now();
    let mut verification = false;
    let mut proof_skipped = false;
    let mut last = NO_AUDIO;
    let mut tried = Vec::new();
    for route in route::order() {
        tried.push(route);
        match by_route(app, route, id, &target, false).await {
            Ok(Some(media)) if served_whole(&media).await == Some(false) => {
                crate::log::warn(&format!("YouTube audio: the {route:?} route's file is not served whole, the next route is asked"));
            }
            Ok(Some(media)) => {
                route::worked(route);
                crate::log::info(&format!("YouTube audio: {route:?} route in {} ms (tried {tried:?})", started.elapsed().as_millis()));
                return Ok(media);
            }
            Ok(None) => proof_skipped |= route == Route::Proof && !proof::ready(app),
            Err(error) if error.is(Code::YoutubeRateLimited) => return Err(error),
            Err(error) if error.is(Code::YoutubeVerification) => verification = true,
            // The video itself is missing or private: no other client will find it.
            Err(error) if route == Route::Plain => return Err(error),
            Err(error) => last = error,
        }
    }
    // Every route that needs no proof asked for verification while the proof page was still
    // starting: wait for it this once rather than give up.
    if verification && proof_skipped {
        if let Some(media) = by_route(app, Route::Proof, id, &target, true).await? {
            route::worked(Route::Proof);
            crate::log::info(&format!("YouTube audio: Proof route after waiting, in {} ms", started.elapsed().as_millis()));
            return Ok(media);
        }
    }
    Err(if verification { NEEDS_VERIFICATION } else { last })
}

/// Addresses already found, shared by previews, the row the user stopped on and downloads, so
/// pressing Download after listening starts the transfer at once. Two requests for the same video
/// wait for one extractor run instead of starting two.
mod resolved {
    use super::{resolve, Failure, YouTubeAudio};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tauri::AppHandle;

    /// Media addresses stay valid for hours; this is well inside that.
    const KEEP: Duration = Duration::from_secs(20 * 60);
    const MOST: usize = 48;
    type Cell = Arc<tokio::sync::OnceCell<Result<YouTubeAudio, Failure>>>;
    static FOUND: Mutex<Vec<(String, Instant, Cell)>> = Mutex::new(Vec::new());

    pub(super) fn forget(id: &str) {
        FOUND.lock().unwrap().retain(|(key, ..)| key != id);
    }

    /// An address for this video was already found and is still kept.
    pub(super) fn known(id: &str) -> bool {
        FOUND.lock().unwrap().iter().any(|(key, at, cell)| key == id && at.elapsed() < KEEP && cell.get().is_some_and(Result::is_ok))
    }

    pub(super) async fn get(app: &AppHandle, id: &str) -> Result<YouTubeAudio, Failure> {
        let cell = {
            let mut found = FOUND.lock().unwrap();
            found.retain(|(_, at, cell)| at.elapsed() < KEEP && !cell.get().is_some_and(Result::is_err));
            match found.iter().find(|(key, ..)| key == id) {
                Some((_, _, cell)) => cell.clone(),
                None => {
                    if found.len() >= MOST { found.remove(0); }
                    let cell = Cell::default();
                    found.push((id.to_owned(), Instant::now(), cell.clone()));
                    cell
                }
            }
        };
        let result = cell.get_or_init(|| resolve(app, id)).await.clone();
        if result.is_err() {
            FOUND.lock().unwrap().retain(|(_, _, other)| !Arc::ptr_eq(other, &cell));
        }
        result
    }
}

/// Audio to listen to right away, for the Music tab. The extractor takes eleven seconds and more to give an
/// address (23 Dec, every track); the players built for the service (Metrolist, InnerTune, SimpMusic) ask
/// its own player service as one of its apps does and have the address in half a second, with the audio
/// alone, not taken out of a file with a picture. That address is served at about twice the speed of
/// listening: right for playing, slow for saving a file, so downloads keep the extractor's route.
/// Whenever the service does not answer this way, the usual routes run, as before.
pub(crate) async fn stream(app: &AppHandle, id: &str, quick: bool) -> Result<YouTubeAudio, Failure> {
    if !video_id(id) { return Err(NO_AUDIO); }
    if !quick { return resolved::get(app, id).await; }
    let started = std::time::Instant::now();
    if let Some(media) = direct::kept(id) { return Ok(media); }
    // Asked for ahead of time (the next track of the list): it is there already.
    if resolved::known(id) { return resolved::get(app, id).await; }
    // With the listener's own account first, as Aeri does: Premium has the best audio there is.
    if let Some(media) = account::web(app, id).await {
        direct::keep(id, &media);
        return Ok(media);
    }
    // One of the service's own apps is given the audio alone in a tenth of a second, where it answers.
    if let Some(media) = direct::audio(id).await {
        crate::log::info(&format!("YouTube audio: Direct route in {} ms", started.elapsed().as_millis()));
        return Ok(media);
    }
    // 24 Dec: asked that way, every song of a label answered «sign in to confirm you're not a bot» and each
    // track took the extractor's twelve seconds. The embedded player gives them: asked directly, half a second.
    if let Some(media) = account::tv(app, id, false).await {
        direct::keep(id, &media);
        return Ok(media);
    }
    if let Some(media) = embedded::audio(app, id).await {
        direct::keep(id, &media);
        return Ok(media);
    }
    resolved::get(app, id).await
}

/// The next track is ready to play, from a file with a picture: while there is time, its audio alone is asked
/// of the account's TV player, which may want its advertisements' time waited for first.
pub(crate) async fn improve(app: &AppHandle, id: &str) {
    if !video_id(id) || !direct::kept(id).is_some_and(|media| media.has_video()) { return; }
    if let Some(media) = account::tv(app, id, true).await { direct::keep(id, &media); }
}

mod direct {
    use super::{youtube_media_url, YouTubeAudio};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    const AGENT: &str = "com.google.android.apps.youtube.vr.oculus/1.61.48 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip";
    const VERSION: &str = "1.61.48";
    /// Addresses stay valid for hours; a track played again or sought within this time asks nothing.
    const KEEP: Duration = Duration::from_secs(20 * 60);
    static FOUND: Mutex<Vec<(String, Instant, YouTubeAudio)>> = Mutex::new(Vec::new());
    /// After a refusal the usual routes are used for a while, without losing half a second per track here.
    static REFUSED: Mutex<Option<Instant>> = Mutex::new(None);

    /// The best audio the answer offers with an address of its own: Opus first, then AAC.
    pub(super) fn pick(answer: &serde_json::Value, id: &str) -> Option<YouTubeAudio> {
        if answer.pointer("/playabilityStatus/status").and_then(|status| status.as_str()) != Some("OK") { return None; }
        if answer.pointer("/videoDetails/videoId").and_then(|video| video.as_str()) != Some(id) { return None; }
        let formats = answer.pointer("/streamingData/adaptiveFormats")?.as_array()?;
        let best = formats.iter()
            .filter(|format| format["mimeType"].as_str().is_some_and(|kind| kind.starts_with("audio/")))
            .filter(|format| format["url"].as_str().is_some_and(|url| youtube_media_url(url).is_some()))
            // A dubbed track is another language's voice over the song's video: the original is wanted.
            .filter(|format| format.pointer("/audioTrack/audioIsDefault").and_then(|own| own.as_bool()) != Some(false))
            .max_by_key(|format| (format["mimeType"].as_str().is_some_and(|kind| kind.contains("opus")), format["bitrate"].as_u64().unwrap_or(0)))?;
        Some(YouTubeAudio {
            id: id.to_owned(),
            title: answer.pointer("/videoDetails/title").and_then(|title| title.as_str()).unwrap_or_default().to_owned(),
            url: best["url"].as_str()?.to_owned(),
            duration: answer.pointer("/videoDetails/lengthSeconds").and_then(|length| length.as_str()).and_then(|length| length.parse().ok()),
            http_headers: std::collections::HashMap::from([("User-Agent".to_owned(), AGENT.to_owned())]),
            vcodec: None,
        })
    }

    pub(super) fn kept(id: &str) -> Option<YouTubeAudio> {
        let mut found = FOUND.lock().unwrap();
        found.retain(|(_, at, _)| at.elapsed() < KEEP);
        found.iter().find(|(key, ..)| key == id).map(|(_, _, media)| media.clone())
    }

    pub(super) fn keep(id: &str, media: &YouTubeAudio) {
        let mut found = FOUND.lock().unwrap();
        found.retain(|(key, ..)| key != id);
        if found.len() >= 48 { found.remove(0); }
        found.push((id.to_owned(), Instant::now(), media.clone()));
    }

    /// Written once in ten minutes: the same refusal comes for every track.
    pub(super) fn said(line: &str) {
        static AT: Mutex<Option<Instant>> = Mutex::new(None);
        let mut at = AT.lock().unwrap();
        if at.is_some_and(|at| at.elapsed() < Duration::from_secs(600)) { return; }
        *at = Some(Instant::now());
        crate::log::warn(line);
    }

    pub(super) async fn audio(id: &str) -> Option<YouTubeAudio> {
        if let Some(media) = kept(id) { return Some(media); }
        if REFUSED.lock().unwrap().is_some_and(|at| at.elapsed() < Duration::from_secs(600)) { return None; }
        let client = reqwest::Client::builder().https_only(true).connect_timeout(Duration::from_secs(4)).timeout(Duration::from_secs(6)).build().ok()?;
        let answer: Option<serde_json::Value> = async {
            client.post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
                .header(reqwest::header::USER_AGENT, AGENT)
                .header("X-YouTube-Client-Name", "28")
                .header("X-YouTube-Client-Version", VERSION)
                .json(&serde_json::json!({
                    "videoId": id, "contentCheckOk": true, "racyCheckOk": true,
                    "context": { "client": {
                        "clientName": "ANDROID_VR", "clientVersion": VERSION, "deviceMake": "Oculus", "deviceModel": "Quest 3",
                        "androidSdkVersion": 32, "osName": "Android", "osVersion": "12L", "hl": "en", "gl": "US",
                    } },
                }))
                .send().await.ok()?.error_for_status().ok()?.json().await.ok()
        }.await;
        let media = answer.as_ref().and_then(|answer| pick(answer, id));
        if let Some(media) = &media {
            if super::served_whole(media).await == Some(false) {
                said("YouTube audio: the direct route's file is not served whole, the next routes are used");
                return None;
            }
        }
        match &media {
            Some(media) => {
                let mut found = FOUND.lock().unwrap();
                if found.len() >= 48 { found.remove(0); }
                found.push((id.to_owned(), Instant::now(), media.clone()));
            }
            None => {
                let status = answer.as_ref().and_then(|answer| answer.pointer("/playabilityStatus/status")).and_then(|status| status.as_str());
                said(&format!("YouTube audio: the direct route gave no audio (status {}), the next routes are used", status.unwrap_or("no answer")));
                // One track the service refuses says nothing of the others (24 Dec: songs of a label asked for a
                // sign-in while other videos answered); no answer at all does.
                if status.is_none() { *REFUSED.lock().unwrap() = Some(Instant::now()); }
            }
        }
        media
    }

    /// The address did not open: it is asked for again.
    pub(super) fn forget(id: &str) {
        FOUND.lock().unwrap().retain(|(key, ..)| key != id);
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn the_original_opus_track_is_taken_and_a_refusal_gives_nothing() {
            let answer = serde_json::json!({
                "playabilityStatus": { "status": "OK" },
                "videoDetails": { "videoId": "dQw4w9WgXcQ", "title": "Song", "lengthSeconds": "213" },
                "streamingData": { "adaptiveFormats": [
                    { "itag": 137, "mimeType": "video/mp4; codecs=\"avc1\"", "bitrate": 4000000, "url": "https://rr1---sn-a.googlevideo.com/videoplayback?v=1" },
                    { "itag": 140, "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 130677, "url": "https://rr1---sn-a.googlevideo.com/videoplayback?a=140" },
                    { "itag": 251, "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 126000, "url": "https://rr1---sn-a.googlevideo.com/videoplayback?a=251" },
                    { "itag": 251, "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 160000, "url": "https://rr1---sn-a.googlevideo.com/videoplayback?a=dub", "audioTrack": { "audioIsDefault": false } },
                    { "itag": 250, "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 70000, "url": "https://evil.example/videoplayback" },
                ] },
            });
            let media = super::pick(&answer, "dQw4w9WgXcQ").unwrap();
            assert!(media.url.ends_with("a=251") && media.duration == Some(213.) && !media.has_video());
            assert!(super::pick(&answer, "aaaaaaaaaaa").is_none());
            let refused = serde_json::json!({ "playabilityStatus": { "status": "LOGIN_REQUIRED" }, "videoDetails": { "videoId": "dQw4w9WgXcQ" } });
            assert!(super::pick(&refused, "dQw4w9WgXcQ").is_none());
        }
    }
}

/// The address `stream` gave did not open in the player.
pub(crate) fn forget_stream(id: &str) {
    direct::forget(id);
    embedded::distrust(id);
    resolved::forget(id);
}

fn audio_from(output: &str, id: &str) -> Option<YouTubeAudio> {
    output
        .lines()
        .find_map(|row| serde_json::from_str::<YouTubeAudio>(row).ok())
        .filter(|row| row.id == id && youtube_media_url(&row.url).is_some())
}

fn proof_arguments(proof: &proof::Proof) -> String {
    // yt-dlp reads visitor_data only with its own page and config requests skipped.
    format!(
        "youtube:player_client=mweb;player_skip=webpage,configs;visitor_data={};po_token=mweb.gvs+{},mweb.player+{}",
        proof.visitor, proof.session, proof.video
    )
}

/// The same media address with another proof-of-origin token in it.
fn with_pot(url: &str, token: &str) -> Option<String> {
    let mut url = youtube_media_url(url)?;
    let pairs: Vec<(String, String)> = url.query_pairs().filter(|(key, _)| key != "pot").map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    url.query_pairs_mut().clear().extend_pairs(pairs).append_pair("pot", token);
    Some(url.into())
}

/// Asks the media server for one byte: a refused token shows up here as 403 instead of in the
/// middle of a download. None when the answer says nothing either way (no network, a timeout).
async fn media_accepted(media: &YouTubeAudio) -> Option<bool> {
    Some(byte(&media_client()?, media, 0).await?.0)
}

/// Andrea, 24 Dec: a song is heard whole or not started from that address, with or without Premium. Some
/// addresses open and then stop after the first piece: the file's last byte is asked for too.
async fn served_whole(media: &YouTubeAudio) -> Option<bool> {
    let client = media_client()?;
    let (accepted, size) = byte(&client, media, 0).await?;
    if !accepted { return Some(false); }
    let last = size.filter(|size| *size > 1)? - 1;
    Some(byte(&client, media, last).await?.0)
}

fn media_client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 3 && youtube_media_url(attempt.url().as_str()).is_some() {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .ok()
}

/// Whether one byte of the file is served, and how long the file is.
async fn byte(client: &reqwest::Client, media: &YouTubeAudio, at: u64) -> Option<(bool, Option<u64>)> {
    let mut request = client.get(youtube_media_url(&media.url)?).header(reqwest::header::RANGE, format!("bytes={at}-{at}"));
    if let Some(agent) = media.http_headers.iter().find(|(key, _)| key.eq_ignore_ascii_case("user-agent")) {
        request = request.header(reqwest::header::USER_AGENT, agent.1.as_str());
    }
    let answer = request.send().await.ok()?;
    if answer.status() == reqwest::StatusCode::FORBIDDEN { return Some((false, None)); }
    let size = answer.headers().get(reqwest::header::CONTENT_RANGE).and_then(|range| range.to_str().ok())
        .and_then(|range| range.rsplit('/').next()).and_then(|size| size.parse().ok());
    answer.status().is_success().then_some((true, size))
}

/// YouTube asks many players to prove they come from a real web page before it serves audio.
/// Aster makes that proof in its own hidden page (youtube_proof.rs) and hands it to yt-dlp's
/// mobile web client. Ok(None) means this route did not work and the usual one runs, as before;
/// only a rate limit stops here, since the usual route would meet the same limit.
/// Without `wait`, a page that is not ready yet is started in the background and this route is
/// passed over for now: the routes that need no proof answer meanwhile.
async fn with_proof(app: &AppHandle, id: &str, target: &str, wait: bool) -> Result<Option<YouTubeAudio>, Failure> {
    if !cfg!(windows) {
        return Ok(None);
    }
    if !wait && !proof::ready(app) {
        proof::warm(app);
        return Ok(None);
    }
    for attempt in 0..2 {
        let Some(proof) = proof::tokens(app, id).await else { return Ok(None); };
        let arguments = proof_arguments(&proof);
        let output = match command_output(
            app,
            &[
                "--no-playlist",
                "--extractor-args",
                &arguments,
                "-f",
                "ba[ext=m4a][protocol=https]/ba[ext=webm][protocol=https]",
                "--print",
                "%(.{id,title,duration,url,http_headers})j",
            ],
            target,
            NO_AUDIO,
        )
        .await
        {
            Ok(output) => output,
            Err(error) if error.is(Code::YoutubeRateLimited) => return Err(error),
            // A token from an older page may have gone stale: make a new page and try once more.
            Err(error) if error.is(Code::YoutubeVerification) && !proof.fresh && attempt == 0 => {
                proof::forget(app).await;
                continue;
            }
            Err(_) => return Ok(None),
        };
        let Some(mut media) = audio_from(&output, id) else { return Ok(None); };
        if media_accepted(&media).await != Some(false) {
            return Ok(Some(media));
        }
        // Some sessions want the media token bound to the video rather than to the visitor.
        if let Some(url) = with_pot(&media.url, &proof.video) {
            media.url = url;
            if media_accepted(&media).await != Some(false) {
                return Ok(Some(media));
            }
        }
        crate::log::warn("YouTube refused the proof-of-origin token; using the usual route");
        return Ok(None);
    }
    Ok(None)
}

#[tauri::command]
pub(crate) async fn download_youtube_audio(
    app: AppHandle,
    id: String,
    game_id: String,
    request_id: Option<String>,
) -> Result<crate::aster_services::DownloadedTheme, String> {
    let operation = download(&app, id, game_id, request_id.as_deref());
    let Some(key) = request_id.as_deref() else { return operation.await; };
    let (ticket, mut cancelled) = cancellation::Ticket::register(key)?;
    let result = tokio::select! {
        biased;
        _ = &mut cancelled => Err(cancellation::CANCELLED.to_owned()),
        result = operation => result,
    };
    if ticket.finish() { return result; }
    // Cancellation and final rename can complete on separate runtime threads.
    if let Ok(theme) = result { theme.discard(); }
    Err(cancellation::CANCELLED.to_owned())
}

#[tauri::command]
pub(crate) fn cancel_youtube_audio(request_id: String) -> bool {
    cancellation::cancel(&request_id)
}

async fn download(app: &AppHandle, id: String, game_id: String, request_id: Option<&str>)
    -> Result<crate::aster_services::DownloadedTheme, String>
{
    let _download = if game_id == crate::replaced_media::SETUP_MUSIC_ID {
        None
    } else {
        Some(crate::replaced_media::THEME_DOWNLOADS.try_read()
            .map_err(|_| "Wait for theme removal to finish")?)
    };
    // The address found for a preview or for the focused row is used as it is, so the transfer
    // starts at once. If the media server turns that one down, it is asked for again once.
    let reused = resolved::known(&id);
    let media = address_to_save(&app, &id, false).await?;
    match save(app, media, game_id.clone(), request_id).await {
        Err(error) if reused => {
            crate::log::warn("YouTube audio: the kept address did not download; asking again");
            let media = address_to_save(&app, &id, true).await.map_err(|_| error)?;
            save(app, media, game_id, request_id).await
        }
        Err(error) => {
            resolved::forget(&id);
            Err(error)
        }
        done => done,
    }
}

async fn save(app: &AppHandle, media: YouTubeAudio, game_id: String, request_id: Option<&str>)
    -> Result<crate::aster_services::DownloadedTheme, String>
{
    let url = youtube_media_url(&media.url).ok_or(UNAVAILABLE)?;
    let with_video = media.has_video();
    let agent = media
        .http_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
        .map(|(_, value)| value.as_str());
    crate::aster_services::save_downloaded_theme(
        app.clone(),
        url,
        game_id,
        media.title,
        request_id,
        agent,
        with_video,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proof_tokens_reach_yt_dlp_and_the_media_address() {
        let proof = proof::Proof {
            visitor: "CgtJb2VhZ3ZPdm5ZQSiK%3D%3D".into(),
            session: "c2Vzc2lvbi10b2tlbi1mb3ItdGVzdHM=".into(),
            video: "dmlkZW8tdG9rZW4tZm9yLXRlc3Rz".into(),
            fresh: true,
        };
        assert_eq!(
            proof_arguments(&proof),
            "youtube:player_client=mweb;player_skip=webpage,configs;visitor_data=CgtJb2VhZ3ZPdm5ZQSiK%3D%3D;po_token=mweb.gvs+c2Vzc2lvbi10b2tlbi1mb3ItdGVzdHM=,mweb.player+dmlkZW8tdG9rZW4tZm9yLXRlc3Rz"
        );
        let swapped = with_pot("https://rr1---sn-abc.googlevideo.com/videoplayback?itag=140&pot=old&sig=x", "new_token").unwrap();
        let url = Url::parse(&swapped).unwrap();
        let pots: Vec<_> = url.query_pairs().filter(|(key, _)| key == "pot").map(|(_, value)| value.into_owned()).collect();
        assert_eq!(pots, ["new_token"]);
        assert!(url.query_pairs().any(|(key, value)| key == "sig" && value == "x"));
        assert!(with_pot("https://example.com/videoplayback?pot=old", "new").is_none());
        let row = r#"{"id":"12345678901","title":"Track","url":"https://rr1---sn-abc.googlevideo.com/videoplayback"}"#;
        assert!(audio_from(row, "12345678901").is_some());
        assert!(audio_from(row, "10987654321").is_none());
    }

    #[test]
    fn the_route_that_worked_last_goes_first() {
        let now = 1_800_000_000;
        assert_eq!(route::order_from(None, now), [Route::Embedded, Route::Proof, Route::Plain]);
        assert_eq!(route::order_from(Some((Route::Plain, now - 3600)), now), [Route::Plain, Route::Embedded, Route::Proof]);
        // Older than a week, or from a clock that went backwards: back to the usual order.
        assert_eq!(route::order_from(Some((Route::Plain, now - 8 * 24 * 3600)), now)[0], Route::Embedded);
        assert_eq!(route::order_from(Some((Route::Plain, now + 60)), now)[0], Route::Embedded);
        assert_eq!(route::parse(r#"{"route":"proof","at":1800000000}"#), Some((Route::Proof, now)));
        assert_eq!(route::parse(r#"{"route":"other","at":1}"#), None);
        assert_eq!(route::parse("not json"), None);
    }

    #[test]
    fn reports_extractor_failures_and_keeps_audio_headers_private() {
        assert_eq!(
            extractor_error("Sign in to confirm your age", &NO_AUDIO),
            NEEDS_VERIFICATION
        );
        assert_eq!(
            extractor_error("Video unavailable", &NO_AUDIO),
            NO_AUDIO
        );
        assert_eq!(
            extractor_error("HTTP Error 429: Too Many Requests", &NO_AUDIO),
            LIMITED
        );
        assert_eq!(LIMITED.message(), RATE_LIMIT);
        assert!(RETRY_AFTER.lock().unwrap().is_some());
        let audio: YouTubeAudio = serde_json::from_str(r#"{"id":"12345678901","title":"Track","url":"https://example.com","http_headers":{"User-Agent":"test agent"}}"#).unwrap();
        assert_eq!(audio.http_headers["User-Agent"], "test agent");
        assert!(serde_json::to_value(audio)
            .unwrap()
            .get("http_headers")
            .is_none());
    }
}
