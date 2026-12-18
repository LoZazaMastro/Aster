//! Xbox Live's Real-Time Activity service. While an Xbox game runs, Aster follows the feed of
//! its achievements, and an event on it makes the achievement check run at once instead of at
//! the next 30-second turn. The feed only wakes that check: names, icons and the list of what's
//! new still come from it, and when the service refuses the feed the 30-second check remains.
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::Value;
use tauri::AppHandle;
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::HeaderValue, protocol::WebSocketConfig, Message};

const CONNECT: &str = "wss://rta.xboxlive.com/connect";
const NONCE: &str = "https://rta.xboxlive.com/nonce";
const PROTOCOL: &str = "rta.xboxlive.com.V2";
const LIMIT: usize = 1 << 20;
/// Xbox Live closes a connection after two hours: Aster opens a new one before.
const LIFETIME: Duration = Duration::from_secs(85 * 60);

/// A followed feed; dropping it closes the connection.
pub(crate) struct Feed {
    pub wake: Arc<Notify>,
    stop: Arc<Notify>,
}

impl Drop for Feed {
    fn drop(&mut self) { self.stop.notify_one(); }
}

/// How a connection ended.
#[derive(Debug, PartialEq)]
enum Ended {
    Stopped,
    /// The service said no to this feed: nothing to retry.
    Refused(i64),
    Lost,
}

/// The subscription address of a title's achievements for a player.
fn subscription(xuid: &str, scid: &str) -> Option<String> {
    (!xuid.is_empty() && xuid.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("https://achievements.xboxlive.com/users/xuid({xuid})/achievements/{}", scid.to_ascii_lowercase()))
}

/// What a message from the service means for the feed.
#[derive(Debug, PartialEq)]
enum Frame {
    Subscribed(i64),
    Refused(i64),
    Retry,
    Event,
    Other,
}

fn frame(text: &str, sequence: i64) -> Frame {
    let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(text) else { return Frame::Other };
    match (parts.first().and_then(Value::as_i64), parts.get(1).and_then(Value::as_i64)) {
        (Some(1), Some(seq)) if seq == sequence => match parts.get(2).and_then(Value::as_i64) {
            Some(0) => parts.get(3).and_then(Value::as_i64).map_or(Frame::Other, Frame::Subscribed),
            // Throttled, or the service is busy: worth another try later.
            Some(1001 | 1002) => Frame::Retry,
            Some(code) => Frame::Refused(code),
            None => Frame::Other,
        },
        (Some(3), Some(_)) => Frame::Event,
        _ => Frame::Other,
    }
}

/// Starts following a game's achievements. The feed knows nothing until the game's list was read
/// once (that is where the title's service config id comes from), so it is started after that.
pub(crate) fn follow(app: &AppHandle, game_id: &str) -> Feed {
    let feed = Feed { wake: Arc::new(Notify::new()), stop: Arc::new(Notify::new()) };
    let (app, id, wake, stop) = (app.clone(), game_id.to_owned(), feed.wake.clone(), feed.stop.clone());
    tauri::async_runtime::spawn(async move {
        let mut failures = 0u64;
        loop {
            let ended = tokio::select! {
                biased;
                _ = stop.notified() => Ended::Stopped,
                ended = session(&app, &id, &wake, failures > 0) => ended,
            };
            match ended {
                Ended::Stopped => return,
                Ended::Refused(code) => {
                    crate::log::info(&format!("xbox achievements: real-time feed not available for {id} (code {code}), checking every 30 s"));
                    return;
                }
                Ended::Lost => {
                    failures += 1;
                    if failures > 6 {
                        crate::log::info(&format!("xbox achievements: real-time feed for {id} keeps dropping, checking every 30 s"));
                        return;
                    }
                    let wait = Duration::from_secs((failures * failures).min(60));
                    tokio::select! {
                        _ = stop.notified() => return,
                        _ = tokio::time::sleep(wait) => {}
                    }
                }
            }
        }
    });
    feed
}

async fn session(app: &AppHandle, id: &str, wake: &Notify, fresh: bool) -> Ended {
    let Some((auth, xuid, scid)) = crate::accounts::xbox_live_feed(app, id, fresh).await else { return Ended::Refused(-1) };
    let Some(uri) = subscription(&xuid, &scid) else { return Ended::Refused(-2) };
    let http = reqwest::Client::builder().timeout(Duration::from_secs(15)).user_agent("Aster/0.1 (game launcher)").build().unwrap_or_default();
    let nonce = match http.get(NONCE).header("Authorization", &auth).send().await.and_then(reqwest::Response::error_for_status) {
        Ok(response) => response.json::<Value>().await.ok().and_then(|body| body.get("nonce")?.as_str().map(str::to_owned)),
        Err(error) if matches!(error.status().map(|s| s.as_u16()), Some(401 | 403)) => return Ended::Refused(error.status().map_or(0, |s| s.as_u16() as i64)),
        Err(_) => return Ended::Lost,
    };
    let Some(nonce) = nonce.filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_graphic())) else { return Ended::Lost };
    let Ok(address) = reqwest::Url::parse_with_params(CONNECT, &[("nonce", nonce.as_str())]) else { return Ended::Lost };
    let Ok(mut request) = address.as_str().into_client_request() else { return Ended::Lost };
    request.headers_mut().insert("Sec-WebSocket-Protocol", HeaderValue::from_static(PROTOCOL));
    request.headers_mut().insert("User-Agent", HeaderValue::from_static("Aster/0.1 (game launcher)"));
    let config = WebSocketConfig::default().max_message_size(Some(LIMIT)).max_frame_size(Some(LIMIT));
    let connected = tokio::time::timeout(Duration::from_secs(20),
        tokio_tungstenite::connect_async_with_config(request, Some(config), false)).await;
    let Ok(Ok((mut socket, _))) = connected else { return Ended::Lost };
    const SEQUENCE: i64 = 1;
    if socket.send(Message::text(serde_json::json!([1, SEQUENCE, uri]).to_string())).await.is_err() { return Ended::Lost }
    let renew = tokio::time::sleep(LIFETIME);
    tokio::pin!(renew);
    let mut subscribed = false;
    loop {
        tokio::select! {
            _ = &mut renew => { let _ = socket.close(None).await; return Ended::Lost; }
            message = socket.next() => match message {
                Some(Ok(Message::Text(text))) => match frame(&text, SEQUENCE) {
                    Frame::Subscribed(_) => {
                        if !subscribed { crate::log::info(&format!("xbox achievements: following {id} in real time")); }
                        subscribed = true;
                    }
                    Frame::Refused(code) => { let _ = socket.close(None).await; return Ended::Refused(code); }
                    Frame::Retry => { let _ = socket.close(None).await; return Ended::Lost; }
                    Frame::Event if subscribed => wake.notify_one(),
                    _ => {}
                },
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return Ended::Lost,
                Some(Ok(_)) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_services_frames() {
        assert_eq!(frame(r#"[1,1,0,42,{"progression":[]}]"#, 1), Frame::Subscribed(42));
        assert_eq!(frame(r#"[1,1,3,0,null]"#, 1), Frame::Refused(3));
        assert_eq!(frame(r#"[1,1,1001]"#, 1), Frame::Retry);
        assert_eq!(frame(r#"[1,2,0,42,{}]"#, 1), Frame::Other);
        assert_eq!(frame(r#"[3,42,{"progression":[{"id":"7","progressState":"Achieved"}]}]"#, 1), Frame::Event);
        assert_eq!(frame("not json", 1), Frame::Other);
    }

    #[test]
    fn subscribes_to_the_titles_achievements_for_the_player() {
        assert_eq!(subscription("2533274812345678", "ABCDEF01-0000-4000-8000-00000000AAAA").as_deref(),
            Some("https://achievements.xboxlive.com/users/xuid(2533274812345678)/achievements/abcdef01-0000-4000-8000-00000000aaaa"));
        assert_eq!(subscription("", "x"), None);
        assert_eq!(subscription("12a", "x"), None);
    }
}
