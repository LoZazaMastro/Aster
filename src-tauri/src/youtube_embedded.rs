//! YouTube's embedded player, asked directly.
//!
//! Andrea, 24 Dec: every song took twelve seconds to start. The songs of a label answer only the embedded
//! player without an account, and the extractor took 0.8 s to start, 1.2 s to read two pages and nine to
//! have the bundled engine read YouTube's whole player again, for every single track. Here the same
//! request is made once per track (0.2 s) and the two answers it needs are worked out by the same engine
//! from the player already read, kept on disk (0.3 s). The script that works them out is the extractor's
//! own: `solve.js` keeps a copy of it the first time the extractor runs, and makes the extractor itself
//! reuse the player it has read (twelve seconds become five on the routes that still go through it).
//! Whenever anything here fails, the usual routes run as before.

use super::{youtube_media_url, YouTubeAudio};
use reqwest::header::{COOKIE, ORIGIN, REFERER, SET_COOKIE, USER_AGENT};
use reqwest::Url;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Manager};

const AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/15.5 Safari/605.1.15,gzip(gfe)";
/// The page the player says it is shown in: any address outside YouTube, as the extractor does.
const EMBEDDER: &str = "https://www.reddit.com/";
/// A session's flags and visitor are asked again after this long.
const SESSION: Duration = Duration::from_secs(20 * 60);
const SOLVER: &str = "solver.js";
/// The extractor's solver as published (yt-dlp/ejs, Unlicense; astring MIT, meriyah ISC). Aster starts from
/// this copy, so nothing here waits for the extractor; a newer one the extractor brings takes its place.
const SOLVER_TEXT: &str = include_str!("youtube_solver.js");

const SHIM: &str = "@echo off\r\nif \"%~1\"==\"--script\" goto solve\r\n\"%ASTER_QJS%\" %*\r\nexit /b\r\n:solve\r\ncd /d \"%~dp0\"\r\n\"%ASTER_QJS%\" --std solve.js < \"%~2\"\r\n";

/// Given to the engine in place of the extractor's script, which arrives on the input. It runs that
/// script's own solver; the player it has read is kept, and so is the solver, for `fast.js`.
const SOLVE: &str = r#"(function () {
  const source = std.in.readAsString();
  const plain = () => std.evalScript(source);
  const mark = "console.log(JSON.stringify(jsc.default(";
  const at = source.lastIndexOf(mark);
  const end = source.lastIndexOf(")));");
  if (at < 0 || end < at) return plain();
  let data;
  try { data = JSON.parse(source.slice(at + mark.length, end)); } catch (_) { return plain(); }
  if (!data || data.type !== "player" || typeof data.player !== "string") return plain();
  const save = (name, text) => {
    const part = name + "." + Date.now() + ".part";
    const out = std.open(part, "w");
    if (!out) return;
    out.puts(text); out.close();
    os.remove(name);
    if (os.rename(part, name) !== 0) os.remove(part);
  };
  const solverText = source.slice(0, at);
  let solver = null;
  try {
    std.evalScript(solverText + "\n;globalThis.__solver = jsc;");
    solver = globalThis.__solver;
  } catch (_) { return plain(); }
  if (!solver || typeof solver.default !== "function") return plain();
  if (std.loadFile("solver.js") !== solverText) save("solver.js", solverText);
  let hash = 2166136261;
  const player = data.player;
  for (let i = 0; i < player.length; i += 5) hash = Math.imul(hash ^ player.charCodeAt(i), 16777619) >>> 0;
  const kept = "player-" + player.length + "-" + hash.toString(16) + ".js";
  const good = (answer) => answer && answer.type !== "error" && Array.isArray(answer.responses) && answer.responses.every((one) => one && one.type !== "error");
  let answer = null;
  const known = std.loadFile(kept);
  if (known) {
    try { answer = solver.default({ type: "preprocessed", preprocessed_player: known, requests: data.requests }); } catch (_) { answer = null; }
    if (!good(answer)) answer = null;
  }
  if (!answer) {
    answer = solver.default(data);
    if (good(answer) && typeof answer.preprocessed_player === "string") save(kept, answer.preprocessed_player);
  }
  if (answer && typeof answer === "object") delete answer.preprocessed_player;
  console.log(JSON.stringify(answer));
})();
"#;

/// The answers for one track, from a player already read: `fast.js <kept player>`, requests on the input.
const FAST: &str = r#"(function () {
  const requests = JSON.parse(std.in.readAsString());
  std.evalScript(std.loadFile("solver.js") + "\n;globalThis.__solver = jsc;");
  const answer = globalThis.__solver.default({ type: "preprocessed", preprocessed_player: std.loadFile(scriptArgs[1]), requests });
  console.log(JSON.stringify(answer));
})();
"#;

/// Reads a player once: `prep.js <player script> <kept player>`.
const PREPARE: &str = r#"(function () {
  std.evalScript(std.loadFile("solver.js") + "\n;globalThis.__solver = jsc;");
  const answer = globalThis.__solver.default({ type: "player", player: std.loadFile(scriptArgs[1]), requests: [{ type: "n", challenges: ["8GGsBCZH_OOKvph-"] }], output_preprocessed: true });
  if (!answer || typeof answer.preprocessed_player !== "string" || !Array.isArray(answer.responses) || answer.responses.some((one) => !one || one.type === "error")) std.exit(1);
  const part = scriptArgs[2] + "." + Date.now() + ".part";
  const out = std.open(part, "w");
  if (!out) std.exit(1);
  out.puts(answer.preprocessed_player); out.close();
  os.remove(scriptArgs[2]);
  if (os.rename(part, scriptArgs[2]) !== 0) { os.remove(part); std.exit(1); }
  console.log("ok");
})();
"#;

pub(super) struct Session {
    made: Instant,
    context: Value,
    version: String,
    visitor: Option<String>,
    flags: Option<String>,
    cookies: String,
    /// The number of the player script its answers are worked out with.
    pub(super) timestamp: u64,
    kept: String,
}

static OPEN: tokio::sync::Mutex<Option<Arc<Session>>> = tokio::sync::Mutex::const_new(None);
/// After a session could not be opened, the usual routes are used for a while without trying here.
static PAUSED: Mutex<Option<Instant>> = Mutex::new(None);
/// Tracks whose address from here did not open in the player.
static DISTRUSTED: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
static SHIM_OFF: AtomicBool = AtomicBool::new(false);

fn engine(app: &AppHandle) -> Option<PathBuf> {
    let engine = app.path().resource_dir().ok()?.join("YouTubeRuntime").join("qjs.exe");
    engine.is_file().then(|| ordinary(engine))
}

/// 24 Dec: the installed app is given its folder as `\\?\C:\…`, which a command script can't open: the
/// extractor found no engine and no track played. The same path is written the ordinary way.
fn ordinary(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

/// Aster's own folder for these files, with the scripts written in it.
fn folder() -> Option<PathBuf> {
    static READY: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    READY.get_or_init(|| {
        let folder = crate::paths::get().cache().join("youtube-solver");
        std::fs::create_dir_all(&folder).ok()?;
        for (name, text) in [("qjs.cmd", SHIM), ("solve.js", SOLVE), ("fast.js", FAST), ("prep.js", PREPARE)] {
            let path = folder.join(name);
            if std::fs::read_to_string(&path).ok().as_deref() != Some(text) { std::fs::write(&path, text).ok()?; }
        }
        if !folder.join(SOLVER).is_file() { std::fs::write(folder.join(SOLVER), SOLVER_TEXT).ok()?; }
        // A player lasts a few days: the ones no longer used are removed.
        let old = SystemTime::now() - Duration::from_secs(7 * 24 * 3600);
        for entry in std::fs::read_dir(&folder).ok()?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let ours = ["player-", "native-", "base-"].iter().any(|start| name.starts_with(start)) || name.ends_with(".part");
            if ours && entry.metadata().and_then(|data| data.modified()).is_ok_and(|at| at < old) { let _ = std::fs::remove_file(entry.path()); }
        }
        Some(folder)
    }).clone()
}

/// What the extractor is given as its engine: the script that keeps the player it has read.
/// The second value is the engine itself, which that script starts.
pub(super) fn shim(app: &AppHandle) -> Option<(PathBuf, PathBuf)> {
    if SHIM_OFF.load(Ordering::Relaxed) { return None; }
    Some((folder()?.join("qjs.cmd"), engine(app)?))
}

/// The extractor could not get its answers through the script: it is given the engine itself again.
pub(super) fn shim_off() -> bool {
    SHIM_OFF.load(Ordering::Relaxed)
}

pub(super) fn shim_failed() {
    if !SHIM_OFF.swap(true, Ordering::Relaxed) {
        crate::log::warn("YouTube audio: the extractor got no answers through Aster's script, it uses the engine directly from now on");
    }
}

/// The address given for this track did not open: the usual routes are asked for it.
pub(super) fn distrust(id: &str) {
    let mut list = DISTRUSTED.lock().unwrap();
    list.retain(|(key, at)| key != id && at.elapsed() < SESSION);
    list.push((id.to_owned(), Instant::now()));
}

fn distrusted(id: &str) -> bool {
    DISTRUSTED.lock().unwrap().iter().any(|(key, at)| key == id && at.elapsed() < SESSION)
}

fn client() -> Option<reqwest::Client> {
    reqwest::Client::builder().https_only(true).connect_timeout(Duration::from_secs(4)).timeout(Duration::from_secs(8)).build().ok()
}

async fn run(engine: &Path, folder: &Path, arguments: &[&str], input: &str, limit: Duration) -> Option<String> {
    use tokio::io::AsyncWriteExt;
    let mut job = tokio::process::Command::new(engine);
    job.current_dir(folder).arg("--std").args(arguments)
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    job.creation_flags(0x0800_0000);
    let mut child = job.spawn().ok()?;
    let mut entry = child.stdin.take()?;
    entry.write_all(input.as_bytes()).await.ok()?;
    drop(entry);
    let output = tokio::time::timeout(limit, child.wait_with_output()).await.ok()?.ok()?;
    if !output.status.success() { return None; }
    String::from_utf8(output.stdout).ok()
}

/// The number a player script names itself with; the service wants it back with every request.
fn timestamp(script: &str) -> Option<u64> {
    ["signatureTimestamp:", "sts:"].iter().find_map(|mark| {
        script.match_indices(mark).find_map(|(at, mark)| {
            let digits: String = script[at + mark.len()..].chars().take_while(char::is_ascii_digit).collect();
            if digits.len() < 5 { return None; }
            digits.parse().ok()
        })
    })
}

/// The settings the embedded player's page carries, and the name of the player script it uses.
fn page_settings(page: &str) -> Option<(Value, String)> {
    let settings = page.match_indices("ytcfg.set(").find_map(|(at, mark)| {
        let value = serde_json::Deserializer::from_str(&page[at + mark.len()..]).into_iter::<Value>().next()?.ok()?;
        value.pointer("/INNERTUBE_CONTEXT/client/clientName").is_some_and(Value::is_string).then_some(value)
    })?;
    let player = page.split("/s/player/").skip(1).find_map(|rest| {
        let name = rest.get(..8)?;
        (name.bytes().all(|byte| byte.is_ascii_hexdigit()) && rest[8..].starts_with('/')).then(|| name.to_owned())
    })?;
    Some((settings, player))
}

async fn open(folder: &Path, engine: &Path, id: &str) -> Result<Session, String> {
    let client = client().ok_or("no client")?;
    let response = client.get(format!("https://www.youtube.com/embed/{id}"))
        .header(USER_AGENT, AGENT).header(REFERER, EMBEDDER)
        .send().await.map_err(|_| "the player's page did not answer")?
        .error_for_status().map_err(|_| "the player's page was refused")?;
    let cookies = response.headers().get_all(SET_COOKIE).iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(|cookie| cookie.split(';').next())
        .map(str::trim).filter(|cookie| cookie.contains('='))
        .collect::<Vec<_>>().join("; ");
    let page = response.text().await.map_err(|_| "the player's page did not arrive")?;
    let (settings, player) = page_settings(&page).ok_or("the player's page has no settings")?;
    let script = folder.join(format!("base-{player}.js"));
    if !script.is_file() {
        let text = client.get(format!("https://www.youtube.com/s/player/{player}/player_ias_tcl.vflset/en_US/base.js"))
            .header(USER_AGENT, AGENT)
            .timeout(Duration::from_secs(20))
            .send().await.map_err(|_| "the player script did not answer")?
            .error_for_status().map_err(|_| "the player script was refused")?
            .bytes().await.map_err(|_| "the player script did not arrive")?;
        if text.len() < 200_000 { return Err("the player script is not a player".into()); }
        std::fs::write(&script, &text).map_err(|_| "the player script could not be kept")?;
    }
    let timestamp = std::fs::read_to_string(&script).ok().as_deref().and_then(timestamp).ok_or("the player script has no number")?;
    let kept = format!("native-{player}.js");
    if !folder.join(&kept).is_file() {
        let started = Instant::now();
        let made = run(engine, folder, &["prep.js", &format!("base-{player}.js"), &kept], "", Duration::from_secs(45)).await;
        if made.as_deref().map(str::trim) != Some("ok") || !folder.join(&kept).is_file() {
            return Err(format!("player {player} could not be read"));
        }
        crate::log::info(&format!("YouTube audio: player {player} read in {} ms", started.elapsed().as_millis()));
    }
    let mut context = settings["INNERTUBE_CONTEXT"].clone();
    // Asked in the page's own language, one address in five was refused (403); the extractor asks this way.
    for (key, value) in [("hl", json!("en")), ("timeZone", json!("UTC")), ("utcOffsetMinutes", json!(0))] {
        context["client"][key] = value;
    }
    context["thirdParty"]["embedUrl"] = json!(EMBEDDER);
    let text = |value: &Value| value.as_str().filter(|text| !text.is_empty()).map(str::to_owned);
    Ok(Session {
        made: Instant::now(),
        version: text(&settings["INNERTUBE_CLIENT_VERSION"]).or_else(|| text(&context["client"]["clientVersion"])).ok_or("the player's page has no version")?,
        visitor: text(&settings["VISITOR_DATA"]).or_else(|| text(&context["client"]["visitorData"])),
        flags: settings.pointer("/WEB_PLAYER_CONTEXT_CONFIGS/WEB_PLAYER_CONTEXT_CONFIG_ID_EMBEDDED_PLAYER/encryptedHostFlags").and_then(text),
        context,
        cookies,
        timestamp,
        kept,
    })
}

async fn session(folder: &Path, engine: &Path, id: &str) -> Option<Arc<Session>> {
    let mut open_one = OPEN.lock().await;
    if let Some(session) = open_one.as_ref().filter(|session| session.made.elapsed() < SESSION && folder.join(&session.kept).is_file()) {
        return Some(session.clone());
    }
    if PAUSED.lock().unwrap().is_some_and(|at| at.elapsed() < Duration::from_secs(300)) { return None; }
    match open(folder, engine, id).await {
        Ok(session) => {
            let session = Arc::new(session);
            *open_one = Some(session.clone());
            Some(session)
        }
        Err(reason) => {
            *open_one = None;
            *PAUSED.lock().unwrap() = Some(Instant::now());
            crate::log::warn(&format!("YouTube audio: the embedded player could not be asked directly ({reason}), the usual routes are used"));
            None
        }
    }
}

/// The player that is read, for the other ways that need it (see youtube_account.rs).
pub(super) async fn ready_session(app: &AppHandle, id: &str) -> Option<Arc<Session>> {
    session(&folder()?, &engine(app)?, id).await
}

/// The address of a format given to that player, with what it asks worked out.
pub(super) async fn solved(app: &AppHandle, session: &Session, format: &Value) -> Option<Url> {
    solve(session, &folder()?, &engine(app)?, format).await.ok()
}

/// The format to listen to: audio alone when the answer offers it, else the smallest file with sound.
fn choose(answer: &Value) -> Option<&Value> {
    ["formats", "adaptiveFormats"].iter()
        .filter_map(|list| answer["streamingData"][*list].as_array())
        .flatten()
        .filter(|format| format["url"].is_string() || format["signatureCipher"].is_string())
        .filter(|format| format["mimeType"].as_str().is_some_and(|kind| kind.contains("mp4a") || kind.contains("opus")))
        .filter(|format| format.pointer("/audioTrack/audioIsDefault").and_then(Value::as_bool) != Some(false))
        .max_by_key(|format| {
            let kind = format["mimeType"].as_str().unwrap_or_default();
            let (audio, rate) = (kind.starts_with("audio/"), format["bitrate"].as_u64().unwrap_or(0));
            (audio, audio && kind.contains("opus"), if audio { rate } else { u64::MAX - rate })
        })
}

/// The address in a format and, when it is signed, the name and the text of the signature to work out.
fn address(format: &Value) -> Option<(Url, Option<(String, String)>)> {
    if let Some(url) = format["url"].as_str() { return Some((Url::parse(url).ok()?, None)); }
    let cipher = Url::parse(&format!("https://cipher.invalid/?{}", format["signatureCipher"].as_str()?)).ok()?;
    let part = |name: &str| cipher.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned());
    Some((Url::parse(&part("url")?).ok()?, Some((part("sp").unwrap_or_else(|| "signature".into()), part("s")?))))
}

async fn solve(session: &Session, folder: &Path, engine: &Path, format: &Value) -> Result<Url, Refusal> {
    let (mut url, signature) = address(format).ok_or(Refusal::Session("address"))?;
    let throttle = url.query_pairs().find(|(key, _)| key == "n").map(|(_, value)| value.into_owned());
    let mut requests = Vec::new();
    if let Some(throttle) = &throttle { requests.push(json!({ "type": "n", "challenges": [throttle] })); }
    if let Some((_, text)) = &signature { requests.push(json!({ "type": "sig", "challenges": [text] })); }
    if !requests.is_empty() {
        let output = run(engine, folder, &["fast.js", &session.kept], &Value::Array(requests).to_string(), Duration::from_secs(8)).await
            .ok_or(Refusal::Session("solver"))?;
        let solved: Value = serde_json::from_str(output.trim()).map_err(|_| Refusal::Session("solver"))?;
        let mut answers = solved["responses"].as_array().ok_or(Refusal::Session("solver"))?.iter();
        let mut solved_for = |challenge: &str| -> Result<String, Refusal> {
            answers.next().and_then(|one| one["data"][challenge].as_str()).filter(|text| !text.is_empty()).map(str::to_owned).ok_or(Refusal::Session("solver"))
        };
        let mut pairs: Vec<(String, String)> = url.query_pairs().map(|(key, value)| (key.into_owned(), value.into_owned())).collect();
        if let Some(throttle) = &throttle {
            let value = solved_for(throttle)?;
            for pair in pairs.iter_mut().filter(|pair| pair.0 == "n") { pair.1 = value.clone(); }
        }
        if let Some((name, text)) = &signature {
            let value = solved_for(text)?;
            pairs.retain(|pair| &pair.0 != name);
            pairs.push((name.clone(), value));
        }
        url.query_pairs_mut().clear().extend_pairs(pairs);
    }
    youtube_media_url(url.as_str()).ok_or(Refusal::Session("address"))
}

enum Refusal {
    /// The service says this video can't be played this way: asking again changes nothing.
    Video(String),
    /// The session or the kept player is no longer good: a new one is opened.
    Session(&'static str),
    /// The media server refused the address: one more is asked for.
    Address,
}

async fn ask(session: &Session, folder: &Path, engine: &Path, id: &str) -> Result<YouTubeAudio, Refusal> {
    let client = client().ok_or(Refusal::Session("no client"))?;
    let mut playback = json!({ "html5Preference": "HTML5_PREF_WANTS", "signatureTimestamp": session.timestamp });
    if let Some(flags) = &session.flags { playback["encryptedHostFlags"] = json!(flags); }
    let mut request = client.post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
        .header(USER_AGENT, AGENT)
        .header(ORIGIN, "https://www.youtube.com")
        .header("X-YouTube-Client-Name", "56")
        .header("X-YouTube-Client-Version", &session.version);
    if let Some(visitor) = &session.visitor { request = request.header("X-Goog-Visitor-Id", visitor); }
    if !session.cookies.is_empty() { request = request.header(COOKIE, &session.cookies); }
    let answer: Value = request
        .json(&json!({
            "context": session.context, "videoId": id,
            "playbackContext": { "contentPlaybackContext": playback },
            "contentCheckOk": true, "racyCheckOk": true,
        }))
        .send().await.map_err(|_| Refusal::Session("no answer"))?
        .error_for_status().map_err(|_| Refusal::Session("refused"))?
        .json().await.map_err(|_| Refusal::Session("no answer"))?;
    let status = answer.pointer("/playabilityStatus/status").and_then(Value::as_str).unwrap_or("none");
    if status != "OK" { return Err(Refusal::Video(format!("status {status}"))); }
    if answer.pointer("/videoDetails/videoId").and_then(Value::as_str) != Some(id) { return Err(Refusal::Video("another video".into())); }
    let format = choose(&answer).ok_or_else(|| Refusal::Video("no format with an address".into()))?;
    let url = solve(session, folder, engine, format).await?;
    let kind = format["mimeType"].as_str().unwrap_or_default();
    let media = YouTubeAudio {
        id: id.to_owned(),
        title: answer.pointer("/videoDetails/title").and_then(Value::as_str).unwrap_or_default().to_owned(),
        url: url.into(),
        duration: answer.pointer("/videoDetails/lengthSeconds").and_then(Value::as_str).and_then(|length| length.parse().ok()),
        http_headers: std::collections::HashMap::from([("User-Agent".to_owned(), AGENT.to_owned())]),
        vcodec: (!kind.starts_with("audio/")).then(|| "avc1".to_owned()),
    };
    // Its first and last bytes are asked for: a refused address shows here, not as a track that does not
    // start or that stops half way.
    if super::served_whole(&media).await == Some(false) { return Err(Refusal::Address); }
    Ok(media)
}

/// The audio of a video from the embedded player, asked directly. None whenever it can't be had this way.
pub(super) async fn audio(app: &AppHandle, id: &str) -> Option<YouTubeAudio> {
    if !cfg!(windows) || distrusted(id) { return None; }
    let (folder, engine) = (folder()?, engine(app)?);
    let started = Instant::now();
    let mut said = String::new();
    for _ in 0..2 {
        let session = session(&folder, &engine, id).await?;
        match ask(&session, &folder, &engine, id).await {
            Ok(media) => {
                crate::log::info(&format!("YouTube audio: embedded player asked directly, {} ms", started.elapsed().as_millis()));
                return Some(media);
            }
            Err(Refusal::Video(reason)) => { said = reason; break; }
            Err(Refusal::Address) => said = "address refused".into(),
            Err(Refusal::Session(reason)) => {
                said = reason.into();
                *OPEN.lock().await = None;
            }
        }
    }
    crate::log::warn(&format!("YouTube audio: the embedded player asked directly gave no audio for {id} ({said}) in {} ms, the usual routes are used", started.elapsed().as_millis()));
    None
}

/// Opens a session ahead of time, so that the first track does not wait for a player to be read.
pub(super) async fn warm(app: &AppHandle, id: &str) {
    let (Some(folder), Some(engine)) = (folder(), engine(app)) else { return };
    let _ = session(&folder, &engine, id).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_gives_its_settings_and_player() {
        let page = r#"<script>ytcfg.set({"A":1});ytcfg.set({"INNERTUBE_CONTEXT":{"client":{"clientName":"WEB_EMBEDDED_PLAYER"}},"X":"});"});</script>"jsUrl":"/s/player/e03ac44d/player_embed.vflset/it_IT/base.js""#;
        let (settings, player) = page_settings(page).unwrap();
        assert_eq!(settings["X"], "});");
        assert_eq!(player, "e03ac44d");
        assert!(page_settings("ytcfg.set({\"A\":1});").is_none());
    }

    #[test]
    fn the_engine_is_named_the_ordinary_way() {
        assert_eq!(ordinary(PathBuf::from(r"\\?\C:\Program Files\Aster\qjs.exe")), PathBuf::from(r"C:\Program Files\Aster\qjs.exe"));
        assert_eq!(ordinary(PathBuf::from(r"C:\Aster\qjs.exe")), PathBuf::from(r"C:\Aster\qjs.exe"));
        assert_eq!(ordinary(PathBuf::from(r"\\?\UNC\pc\qjs.exe")), PathBuf::from(r"\\?\UNC\pc\qjs.exe"));
    }

    #[test]
    fn the_player_number_is_read() {
        assert_eq!(timestamp("a={consts:1,signatureTimestamp:20802001,b:2}"), Some(20802001));
        assert_eq!(timestamp("x={sts:19999}"), Some(19999));
        assert_eq!(timestamp("x={sts:12}"), None);
    }

    #[test]
    fn audio_alone_is_preferred_and_a_signed_address_is_taken_apart() {
        let answer = json!({ "streamingData": {
            "formats": [{ "itag": 18, "mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"", "bitrate": 500000, "signatureCipher": "s=ab%3Dc&sp=sig&url=https%3A%2F%2Frr1---sn-a.googlevideo.com%2Fvideoplayback%3Fn%3Dxyz%26id%3D1" }],
            "adaptiveFormats": [
                { "itag": 137, "mimeType": "video/mp4; codecs=\"avc1\"", "bitrate": 4000000, "url": "https://rr1---sn-a.googlevideo.com/videoplayback?v=1" },
                { "itag": 251, "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 130000 },
            ],
        } });
        let format = choose(&answer).unwrap();
        assert_eq!(format["itag"], 18);
        let (url, signature) = address(format).unwrap();
        assert_eq!(url.query_pairs().find(|(key, _)| key == "n").unwrap().1, "xyz");
        assert_eq!(signature, Some(("sig".to_owned(), "ab=c".to_owned())));
        let with_audio = json!({ "streamingData": { "formats": answer["streamingData"]["formats"], "adaptiveFormats": [
            { "itag": 140, "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 130000, "url": "https://rr1---sn-a.googlevideo.com/videoplayback?a=140" },
            { "itag": 251, "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 120000, "url": "https://rr1---sn-a.googlevideo.com/videoplayback?a=251" },
        ] } });
        assert_eq!(choose(&with_audio).unwrap()["itag"], 251);
    }
}
