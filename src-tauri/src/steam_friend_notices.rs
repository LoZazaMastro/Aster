//! What Aster's Steam friends notifications are made of: friends coming online, unread messages,
//! game invites, and invites to a group chat or a call. Read from the friends list of the running
//! Steam client, never from the web and never by opening a chat, which would mark it as read.
use super::{connect, evaluate_value, steam_owner};
use crate::store::AppState;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::time::Duration;
use tauri::{Manager, Webview};
use tokio::sync::Semaphore;

const ERROR: &str = "Steam friends are unavailable";
const BASE: u64 = 76561197960265728;
const SCRIPT: &str = include_str!("steam_friend_notices.js");
static READING: Semaphore = Semaphore::const_new(1);

/// One read of Steam's friends list. Friends are named by the same per-account key as the
/// friends widget: the interface never sees a SteamID.
#[derive(Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FriendEvents {
    people: Vec<Person>,
    messages: Vec<Unread>,
    games: Vec<GameInvite>,
    rooms: Vec<RoomInvite>,
    calls: Vec<String>,
}

#[derive(Serialize, Debug)]
struct Person {
    key: String,
    name: String,
    avatar: Option<String>,
    online: bool,
}

#[derive(Serialize, Debug)]
struct Unread {
    key: String,
    count: u32,
    at: u32,
    text: Option<String>,
}

#[derive(Serialize, Debug)]
struct GameInvite {
    key: String,
    appid: u32,
    at: u32,
}

#[derive(Serialize, Debug)]
struct RoomInvite {
    key: String,
    at: u32,
    group: Option<String>,
}

#[derive(Deserialize)]
struct Raw {
    people: HashMap<String, (String, Option<String>, bool)>,
    messages: Vec<(u32, u32, u32, Option<String>)>,
    games: Vec<(u32, u32, u32)>,
    rooms: Vec<(u32, u32, Option<String>)>,
    calls: Vec<u32>,
    /// For the log only: how many friends Steam's list holds.
    #[serde(default)]
    friends: u32,
}

fn plain(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= limit && !text.chars().any(char::is_control)
}

/// Checks a read and swaps account numbers for the widget's keys. Anything out of shape
/// makes the whole read worthless: a half-trusted list could raise wrong notices.
fn events(raw: Raw, owner: u64) -> Option<FriendEvents> {
    let account = u32::try_from(owner.checked_sub(BASE)?).ok()?;
    if raw.people.len() > 700 || raw.messages.len() > 50 || raw.games.len() > 20
        || raw.rooms.len() > 20 || raw.calls.len() > 10 {
        return None;
    }
    let mut keys = HashMap::new();
    let mut people = Vec::with_capacity(raw.people.len());
    for (id, (name, hash, online)) in raw.people {
        let id: u32 = id.parse().ok().filter(|id| *id != 0 && *id != account)?;
        let avatar = match hash {
            Some(hash) if hash.len() == 40 && hash.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) =>
                Some(format!("https://avatars.steamstatic.com/{hash}_medium.jpg")),
            Some(_) => return None,
            None => None,
        };
        if !plain(&name, 64) {
            return None;
        }
        let key = crate::accounts::steam_friend_key(owner, BASE + u64::from(id));
        keys.insert(id, key.clone());
        people.push(Person { key, name, avatar, online });
    }
    let key = |id: u32| keys.get(&id).cloned();
    let mut result = FriendEvents { people, ..Default::default() };
    for (id, count, at, text) in raw.messages {
        if count == 0 || count > 999 || text.as_deref().is_some_and(|text| !plain(text, 300)) {
            return None;
        }
        result.messages.push(Unread { key: key(id)?, count, at, text });
    }
    for (id, appid, at) in raw.games {
        if !(1..(1 << 24)).contains(&appid) {
            return None;
        }
        result.games.push(GameInvite { key: key(id)?, appid, at });
    }
    for (id, at, group) in raw.rooms {
        if group.as_deref().is_some_and(|group| !plain(group, 80)) {
            return None;
        }
        result.rooms.push(RoomInvite { key: key(id)?, at, group });
    }
    for id in raw.calls {
        result.calls.push(key(id)?);
    }
    Some(result)
}

fn signed_in(caller: &Webview) -> Option<u64> {
    let state = caller.state::<AppState>();
    let user = state.user.lock().ok()?;
    match crate::accounts::steam_identity(&user.accounts) {
        (true, Some(owner)) => Some(owner),
        _ => None,
    }
}

/// The Steam account in Aster and the one signed in to the running client must be the same.
fn current(caller: &Webview, owner: u64) -> bool {
    signed_in(caller) == Some(owner)
        && crate::steam_local_stats::active_user().map(|id| BASE + u64::from(id)) == Some(owner)
}

async fn read(caller: &Webview) -> Result<(FriendEvents, u32), String> {
    let owner = signed_in(caller).ok_or("Aster is not signed in to Steam")?;
    if !current(caller, owner) {
        return Err("the Steam client is closed, or signed in with another account than Aster".into());
    }
    let account = owner.checked_sub(BASE).and_then(|id| u32::try_from(id).ok()).ok_or("Aster's Steam account has no valid number")?;
    let helper = tokio::task::spawn_blocking(steam_owner).await.ok().flatten()
        .ok_or("Steam is not running, or its interface process was not found")?;
    let socket = tokio::time::timeout(Duration::from_secs(3), connect(helper))
        .await.ok().flatten()
        .ok_or("Steam's interface accepted no connection within 3 seconds (Steam started without its remote interface?)")?;
    let expression = format!("({SCRIPT})({})", json!({ "self": account }));
    let reply = tokio::time::timeout(Duration::from_secs(5), evaluate_value(socket, &expression))
        .await.ok().flatten().ok_or("Steam gave no reply within 5 seconds")?;
    if let Some(why) = super::chat::refusal(&reply) { return Err(format!("Steam said no ({why})")); }
    if !reply.is_object() { return Err("Steam's reply has an unexpected shape".into()); }
    if !current(caller, owner) { return Err("the Steam account changed while reading".into()); }
    let raw: Raw = serde_json::from_value::<Raw>(reply).map_err(|_| "Steam's reply has an unexpected shape")?;
    let friends = raw.friends;
    let events = events(raw, owner).ok_or("the read fails Aster's checks (too many entries, a name, an avatar or an invite out of shape)")?;
    Ok((events, friends))
}

#[tauri::command]
pub(crate) async fn steam_friend_events(caller: Webview) -> Result<FriendEvents, String> {
    if caller.label() != "main" {
        return Err(ERROR.into());
    }
    let _reading = READING.try_acquire().map_err(|_| ERROR)?;
    match read(&caller).await {
        Ok((events, friends)) => {
            let online = events.people.iter().filter(|person| person.online).count();
            let unread: u32 = events.messages.iter().map(|chat| chat.count).sum();
            let previews = events.messages.iter().filter(|chat| chat.text.is_some()).count();
            super::chat::note("friend events", format!("Steam friend events: read, {friends} friends, {online} online, \
                {} chats with {unread} unread messages ({previews} with a preview), {} game invites, {} group invites, {} calls waiting",
                events.messages.len(), events.games.len(), events.rooms.len(), events.calls.len()));
            Ok(events)
        }
        Err(why) => {
            super::chat::note("friend events", format!("Steam friend events: not read: {why}"));
            Err(ERROR.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn raw(value: Value) -> Raw {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn friends_get_the_widget_key_and_a_steam_avatar() {
        let owner = BASE + 7;
        let hash = "ab".repeat(20);
        let read = events(raw(json!({
            "people": { "42": ["Giulia", hash, true], "43": ["Marco", null, false] },
            "messages": [[43, 2, 1700000000, "Ciao!"]], "games": [[42, 730, 1700000001]],
            "rooms": [[43, 1700000002, "Venerdì"]], "calls": [42]
        })), owner).unwrap();
        let giulia = read.people.iter().find(|person| person.name == "Giulia").unwrap();
        assert_eq!(giulia.key, crate::accounts::steam_friend_key(owner, BASE + 42));
        assert_eq!(giulia.avatar.as_deref(), Some(&*format!("https://avatars.steamstatic.com/{hash}_medium.jpg")));
        assert!(giulia.online);
        assert_eq!(read.messages[0].text.as_deref(), Some("Ciao!"));
        assert_eq!(read.games[0].appid, 730);
        assert_eq!(read.calls, [giulia.key.clone()]);
    }

    #[test]
    fn a_read_out_of_shape_is_dropped_whole() {
        let owner = BASE + 7;
        let base = || json!({ "people": { "42": ["Giulia", null, true] }, "messages": [], "games": [], "rooms": [], "calls": [] });
        assert!(events(raw(base()), owner).is_some());
        let mut unknown = base();
        unknown["calls"] = json!([99]);
        assert!(events(raw(unknown), owner).is_none());
        let mut myself = base();
        myself["people"] = json!({ "7": ["Me", null, true] });
        assert!(events(raw(myself), owner).is_none());
        let mut avatar = base();
        avatar["people"] = json!({ "42": ["Giulia", "../evil", true] });
        assert!(events(raw(avatar), owner).is_none());
        let mut game = base();
        game["games"] = json!([[42, 0, 1]]);
        assert!(events(raw(game), owner).is_none());
        let mut text = base();
        text["messages"] = json!([[42, 1, 1, "a\nb"]]);
        assert!(events(raw(text), owner).is_none());
    }
}
