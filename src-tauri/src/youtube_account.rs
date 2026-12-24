//! The audio of a track asked with the listener's own account, as Aeri does (grapedjuice/ytm-rs, GPL-3.0,
//! `webmusic.rs` and `tv.rs`, whose requests and rules these are).
//!
//! Two of the service's players take an account:
//! - YouTube Music's own web player, asked from inside the signed-in page. It gives the audio alone, up to
//!   256 kbps, but the file is served whole only to a Premium account: for the others it stops after the
//!   first piece, which its last byte tells.
//! - YouTube's TV app, for the other accounts. Its files open only once the advertisements the TV would show
//!   first are over. That wait is kept: a track prepared ahead of time takes it while another one plays, and
//!   a track wanted now goes to the embedded player instead, which has none.
//!
//! The account's cookies come from Aster's own YouTube Music page, for each request; they go to youtube.com
//! only and are never written anywhere, the log included.

use super::{embedded, YouTubeAudio};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::AppHandle;

const ORIGIN: &str = "https://www.youtube.com";
const WEB_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
const TV_VERSION: &str = "5.20260707";

struct Tv {
    name: &'static str,
    agent: &'static str,
    device: &'static [(&'static str, &'static str)],
}

/// Asked in turn: the second when the first has nothing to play.
const TVS: [Tv; 2] = [
    Tv { name: "Cobalt", agent: "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/Version", device: &[] },
    Tv {
        name: "Samsung",
        agent: "Mozilla/5.0 (SMART-TV; Linux; Tizen 2.4.0) AppleWebKit/538.1 (KHTML, like Gecko) Version/2.4.0 TV Safari/538.1",
        device: &[("deviceMake", "Samsung"), ("deviceModel", "UKS9800"), ("osName", "Tizen"), ("osVersion", "2.4.0")],
    },
];

/// Until when a way is left out.
struct Rest(Mutex<(u32, Option<Instant>)>);

impl Rest {
    const fn new() -> Self { Self(Mutex::new((0, None))) }
    fn on(&self) -> bool { self.0.lock().unwrap().1.is_some_and(|until| Instant::now() < until) }
    fn take(&self, minutes: u64) { *self.0.lock().unwrap() = (0, Some(Instant::now() + Duration::from_secs(minutes * 60))); }
    fn worked(&self) { *self.0.lock().unwrap() = (0, None); }
    /// Three failures in a row and it is left out for ten minutes: every track would wait for it.
    fn failed(&self) {
        let mut state = self.0.lock().unwrap();
        state.0 += 1;
        if state.0 >= 3 { *state = (0, Some(Instant::now() + Duration::from_secs(600))); }
    }
}

/// The web player's files stop after the first piece: the account has no Premium.
static WEB: Rest = Rest::new();
static TV: Rest = Rest::new();
/// The TV's files come with advertisements first: only tracks prepared ahead ask for them.
static ADS: Rest = Rest::new();
/// The visitor and the account's place, as the signed-in page has them.
static PAGE: Mutex<Option<(String, String)>> = Mutex::new(None);
/// Whether the web player serves this account whole files has been found out.
static KNOWN: AtomicBool = AtomicBool::new(false);

enum Failed {
    /// The file is not served to its end.
    Cut,
    /// This one track can't be had this way: it says nothing of the others.
    Track(String),
    Said(String),
}

impl From<&str> for Failed {
    fn from(reason: &str) -> Self { Self::Said(reason.to_owned()) }
}

/// The best audio with an address and no protection: 256 kbps first (Premium), then Opus, then AAC.
fn pick(answer: &Value) -> Option<&Value> {
    let formats = answer.pointer("/streamingData/adaptiveFormats")?.as_array()?;
    [774, 141, 251, 140, 139].iter().find_map(|itag| formats.iter().find(|format| {
        format["itag"].as_u64() == Some(*itag)
            && (format["url"].is_string() || format["signatureCipher"].is_string())
            && format["drmFamilies"].is_null()
            // A dubbed track is another language's voice over the song's video: the original is wanted.
            && format.pointer("/audioTrack/audioIsDefault").and_then(Value::as_bool) != Some(false)
    }))
}

/// What a player that does not play the track says: a sign-in asked for counts against the player itself.
fn refusal(status: &str) -> Failed {
    let reason = format!("status {status}");
    if matches!(status, "UNPLAYABLE" | "ERROR" | "AGE_CHECK_REQUIRED" | "AGE_VERIFICATION_REQUIRED" | "LIVE_STREAM_OFFLINE") { Failed::Track(reason) } else { Failed::Said(reason) }
}

fn status(answer: &Value) -> &str {
    answer.pointer("/playabilityStatus/status").and_then(Value::as_str).unwrap_or("none")
}

/// How long the advertisements before the track last, in seconds: until they can be skipped, where they can.
fn ads(answer: &Value) -> f64 {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let mut shown = Vec::new();
    for placement in list(&answer["adPlacements"]) {
        let placement = &placement["adPlacementRenderer"];
        if placement["config"]["adPlacementConfig"]["kind"] == "AD_PLACEMENT_KIND_START" {
            shown.push(placement["renderer"]["instreamVideoAdRenderer"].clone());
        }
    }
    for slot in list(&answer["adSlots"]) {
        let slot = &slot["adSlotRenderer"];
        if slot["adSlotMetadata"]["triggerEvent"] == "SLOT_TRIGGER_EVENT_BEFORE_CONTENT" {
            let content = &slot["fulfillmentContent"]["fulfilledLayout"]["playerBytesAdLayoutRenderer"]["renderingContent"];
            shown.push(content["instreamVideoAdRenderer"].clone());
            for layout in list(&content["playerBytesSequentialLayoutRenderer"]["sequentialLayouts"]) {
                shown.push(layout["playerBytesAdLayoutRenderer"]["renderingContent"]["instreamVideoAdRenderer"].clone());
            }
        }
    }
    shown.iter().filter_map(|ad| {
        if let Some(milliseconds) = ad["skipOffsetMilliseconds"].as_f64() { return Some(milliseconds / 1000.); }
        let settings = reqwest::Url::parse(&format!("https://ad.invalid/?{}", ad["playerVars"].as_str()?)).ok()?;
        let length = settings.query_pairs().find(|(key, _)| key == "length_seconds")?.1.parse::<f64>().ok();
        length
    }).filter(|seconds| seconds.is_finite() && *seconds > 0.).sum()
}

/// The address of a format with its two answers worked out.
async fn media(app: &AppHandle, session: &embedded::Session, answer: &Value, format: &Value, id: &str, agent: &str) -> Result<YouTubeAudio, Failed> {
    let url = embedded::solved(app, session, format).await.ok_or("solver")?;
    Ok(YouTubeAudio {
        id: id.to_owned(),
        title: answer.pointer("/videoDetails/title").and_then(Value::as_str).unwrap_or_default().to_owned(),
        url: url.into(),
        duration: answer.pointer("/videoDetails/lengthSeconds").and_then(Value::as_str).and_then(|length| length.parse().ok()),
        http_headers: std::collections::HashMap::from([("User-Agent".to_owned(), agent.to_owned())]),
        vcodec: None,
    })
}

/// Whether the file is served to its end. Here it has to be seen: these are the players that cut files.
async fn whole(media: &YouTubeAudio) -> Result<(), Failed> {
    match super::served_whole(media).await {
        Some(true) => Ok(()),
        Some(false) => Err(Failed::Cut),
        None => Err("the file did not answer".into()),
    }
}

async fn ask_web(app: &AppHandle, session: &embedded::Session, id: &str) -> Result<YouTubeAudio, Failed> {
    let value = crate::youtube_music::page_player(app, id, session.timestamp).await.ok_or("the page did not answer")?;
    if let (Some(visitor), Some(place)) = (value["visitor"].as_str(), value["index"].as_str()) {
        *PAGE.lock().unwrap() = Some((visitor.to_owned(), place.to_owned()));
    }
    let answer = &value["answer"];
    if let Some(reason) = value["failed"].as_str() { return Err(reason.into()); }
    if status(answer) != "OK" { return Err(refusal(status(answer))); }
    if answer.pointer("/videoDetails/videoId").and_then(Value::as_str) != Some(id) { return Err("another video".into()); }
    let format = pick(answer).ok_or_else(|| Failed::Track("no audio with an address".into()))?;
    let found = media(app, session, answer, format, id, WEB_AGENT).await?;
    whole(&found).await?;
    Ok(found)
}

/// YouTube Music's own player, for a Premium account.
pub(super) async fn web(app: &AppHandle, id: &str) -> Option<YouTubeAudio> {
    if WEB.on() || !crate::youtube_music::page_open(app) { return None; }
    let started = Instant::now();
    let session = embedded::ready_session(app, id).await?;
    let result = tokio::time::timeout(Duration::from_secs(5), ask_web(app, &session, id)).await.unwrap_or_else(|_| Err("no answer in 5 s".into()));
    match result {
        Ok(found) => {
            WEB.worked();
            KNOWN.store(true, Ordering::Relaxed);
            crate::log::info(&format!("YouTube audio: the account's web player in {} ms", started.elapsed().as_millis()));
            Some(found)
        }
        Err(Failed::Cut) => {
            WEB.take(60);
            KNOWN.store(true, Ordering::Relaxed);
            crate::log::info("YouTube audio: the web player's files are not served whole to this account (no Premium), the other players are used");
            None
        }
        Err(Failed::Track(reason)) => {
            crate::log::info(&format!("YouTube audio: the account's web player does not play {id} ({reason})"));
            None
        }
        Err(Failed::Said(reason)) => {
            WEB.failed();
            crate::log::warn(&format!("YouTube audio: the account's web player gave no audio ({reason}) in {} ms", started.elapsed().as_millis()));
            None
        }
    }
}

/// Another account may have Premium, or not have it: what was found out is forgotten.
pub(super) fn forget() {
    for rest in [&WEB, &TV, &ADS] { rest.worked(); }
    KNOWN.store(false, Ordering::Relaxed);
    *PAGE.lock().unwrap() = None;
}

/// Finds out, before a track is chosen, which of the two players serves this account.
pub(super) async fn warm(app: &AppHandle) {
    /// A song of a label, as most are: those are the ones the players without an account refuse.
    const SONG: &str = "JGwWNGJdvx8";
    if !KNOWN.load(Ordering::Relaxed) { let _ = web(app, SONG).await; }
}

/// The request's proof that it comes from the account whose cookies it carries.
fn authorization(cookies: &[(String, String)], at: u64) -> Option<String> {
    let parts: Vec<String> = [("SAPISIDHASH", "SAPISID"), ("SAPISID1PHASH", "__Secure-1PAPISID"), ("SAPISID3PHASH", "__Secure-3PAPISID")].iter()
        .filter_map(|(scheme, name)| {
            let secret = &cookies.iter().find(|(key, value)| key == name && !value.is_empty())?.1;
            Some(format!("{scheme} {at}_{:x}", Sha1::digest(format!("{at} {secret} {ORIGIN}").as_bytes())))
        }).collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn tv_request(tv: &Tv, visitor: &str, id: &str, timestamp: u64) -> Value {
    let mut client = json!({ "clientName": "TVHTML5", "clientVersion": TV_VERSION, "userAgent": tv.agent, "hl": "en", "gl": "US", "visitorData": visitor });
    for (key, value) in tv.device { client[*key] = json!(value); }
    json!({
        "context": { "client": client }, "videoId": id,
        "playbackContext": { "contentPlaybackContext": { "html5Preference": "HTML5_PREF_WANTS", "signatureTimestamp": timestamp } },
        "contentCheckOk": true, "racyCheckOk": true,
    })
}

/// None: there are advertisements first, and the track is wanted now.
async fn ask_tv(app: &AppHandle, session: &embedded::Session, id: &str, ahead: bool) -> Result<Option<YouTubeAudio>, Failed> {
    let (visitor, place) = PAGE.lock().unwrap().clone().ok_or("the page has not been asked yet")?;
    let cookies = crate::youtube_music::account_cookies(app).await.ok_or("not signed in")?;
    let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let authorization = authorization(&cookies, at).ok_or("not signed in")?;
    let cookies = cookies.iter().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join("; ");
    let client = reqwest::Client::builder().https_only(true).redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(4)).timeout(Duration::from_secs(5)).build().map_err(|_| "no client")?;
    let mut last = Failed::Said("no TV to ask".into());
    for tv in &TVS {
        let answer: Value = client.post(format!("{ORIGIN}/youtubei/v1/player?prettyPrint=false"))
            .header(reqwest::header::USER_AGENT, tv.agent)
            .header("X-YouTube-Client-Name", "7").header("X-YouTube-Client-Version", TV_VERSION)
            .header("X-Goog-Visitor-Id", &visitor).header("X-Goog-AuthUser", &place)
            .header("Origin", ORIGIN).header("X-Origin", ORIGIN)
            .header(reqwest::header::COOKIE, &cookies).header(reqwest::header::AUTHORIZATION, &authorization)
            .json(&tv_request(tv, &visitor, id, session.timestamp))
            .send().await.map_err(|_| "no answer")?
            .error_for_status().map_err(|error| Failed::Said(format!("http {}", error.status().map_or(0, |status| status.as_u16()))))?
            .json().await.map_err(|_| "no answer")?;
        if status(&answer) != "OK" { last = refusal(status(&answer)); continue; }
        if answer.pointer("/videoDetails/videoId").and_then(Value::as_str) != Some(id) { last = "another video".into(); continue; }
        let Some(format) = pick(&answer) else { last = Failed::Track(format!("{}: no audio with an address", tv.name)); continue };
        let wait = ads(&answer);
        if wait > 0. {
            ADS.take(30);
            if !ahead { return Ok(None); }
            if wait > 90. { return Err("advertisements too long".into()); }
        }
        let opens = Instant::now() + Duration::from_secs_f64(wait.ceil());
        let found = media(app, session, &answer, format, id, tv.agent).await?;
        tokio::time::sleep_until(opens.into()).await;
        whole(&found).await?;
        return Ok(Some(found));
    }
    Err(last)
}

/// YouTube's TV app, for an account without Premium. `ahead`: the track is not wanted yet, so the
/// advertisements' time can be waited for.
pub(super) async fn tv(app: &AppHandle, id: &str, ahead: bool) -> Option<YouTubeAudio> {
    if TV.on() || (!ahead && ADS.on()) || PAGE.lock().unwrap().is_none() || !crate::youtube_music::page_open(app) { return None; }
    let started = Instant::now();
    let session = embedded::ready_session(app, id).await?;
    let limit = Duration::from_secs(if ahead { 120 } else { 4 });
    match tokio::time::timeout(limit, ask_tv(app, &session, id, ahead)).await.unwrap_or_else(|_| Err("no answer in time".into())) {
        Ok(found) => {
            TV.worked();
            match &found {
                Some(_) => crate::log::info(&format!("YouTube audio: the account's TV player in {} ms (ahead={ahead})", started.elapsed().as_millis())),
                None => crate::log::info("YouTube audio: the TV player has advertisements first, the embedded player is used for the tracks wanted now"),
            }
            found
        }
        Err(reason) => {
            if !matches!(reason, Failed::Track(_)) { TV.failed(); }
            let reason = match reason { Failed::Cut => "the file is not served whole".to_owned(), Failed::Track(reason) | Failed::Said(reason) => reason };
            crate::log::warn(&format!("YouTube audio: the account's TV player gave no audio ({reason}) in {} ms", started.elapsed().as_millis()));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_open_audio_is_taken() {
        let answer = |formats: Value| json!({ "streamingData": { "adaptiveFormats": formats } });
        let itag = |formats: Value| pick(&answer(formats)).map(|format| format["itag"].as_u64().unwrap());
        assert_eq!(itag(json!([{ "itag": 140, "url": "u" }, { "itag": 251, "signatureCipher": "s" }])), Some(251));
        assert_eq!(itag(json!([{ "itag": 251, "url": "u" }, { "itag": 141, "url": "u" }])), Some(141));
        assert_eq!(itag(json!([{ "itag": 140, "url": "u" }, { "itag": 251, "url": "u", "drmFamilies": ["WIDEVINE"] }])), Some(140));
        assert_eq!(itag(json!([{ "itag": 251 }])), None);
        assert_eq!(itag(json!([{ "itag": 251, "url": "u", "audioTrack": { "audioIsDefault": false } }])), None);
    }

    #[test]
    fn the_advertisements_before_the_track_are_counted() {
        assert_eq!(ads(&json!({})), 0.);
        let placed = |kind: &str, ad: Value| json!({ "adPlacementRenderer": { "config": { "adPlacementConfig": { "kind": kind } }, "renderer": { "instreamVideoAdRenderer": ad } } });
        assert_eq!(ads(&json!({ "adPlacements": [
            placed("AD_PLACEMENT_KIND_START", json!({ "skipOffsetMilliseconds": 5000 })),
            placed("AD_PLACEMENT_KIND_START", json!({ "playerVars": "a=b&length_seconds=6" })),
            placed("AD_PLACEMENT_KIND_MILLISECONDS", json!({ "skipOffsetMilliseconds": 9000 })),
        ] })), 11.);
    }

    #[test]
    fn a_request_is_signed_only_with_an_account() {
        let cookie = |name: &str| (name.to_owned(), "secret".to_owned());
        assert!(authorization(&[cookie("PREF")], 1).is_none());
        let signed = authorization(&[cookie("SAPISID"), cookie("__Secure-3PAPISID")], 1).unwrap();
        assert!(signed.starts_with("SAPISIDHASH 1_") && signed.contains(" SAPISID3PHASH 1_") && !signed.contains("secret"));
    }
}
