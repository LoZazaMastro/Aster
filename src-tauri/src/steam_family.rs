//! Steam Families. Only membership and shared license counts affect the library.
//! Presence is a separate, transient read and never gates a launch.
use super::{current, fields, one_answer, rows, AppHandle, Call, HashMap, OwnedSteam, Site, STEAM_NO_ANSWER};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::time::{Duration, Instant};

fn membership(bytes: &[u8], account: u64) -> Result<Option<(u64, Vec<u64>)>, String> {
    let (mut group, mut absent, mut details) = (0, false, Vec::new());
    fields(bytes, |tag, wire| {
        match tag {
            8 => group = wire.read_uint64()?,
            16 => absent = wire.read_bool()?,
            66 => details = wire.read_bytes()?,
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    // Missing membership fields are not evidence that the player left.
    if absent && group == 0 && details.is_empty() { return Ok(None); }
    if absent || group == 0 { return Err(STEAM_NO_ANSWER.into()); }
    let mut members = Vec::new();
    for row in rows(&details, 18)? {
        let mut member = 0;
        fields(&row, |tag, wire| {
            if tag != 9 { return Ok(false); }
            member = wire.read_fixed64()?;
            Ok(true)
        })?;
        if member == 0 || members.contains(&member) { return Err(STEAM_NO_ANSWER.into()); }
        members.push(member);
    }
    if !members.contains(&account) || members.len() > 6 { return Err(STEAM_NO_ANSWER.into()); }
    members.retain(|id| *id != account);
    members.sort_unstable();
    Ok(Some((group, members)))
}

fn shared(bytes: &[u8], account: u64, members: &[u64]) -> Result<Vec<OwnedSteam>, String> {
    let mut titles = std::collections::BTreeMap::<u32, (String, HashSet<u64>)>::new();
    // A missing catalog is not proof that all previous loans have ended.
    let apps = rows(bytes, 10)?;
    if apps.is_empty() { return Err(STEAM_NO_ANSWER.into()); }
    for app in apps {
        let (mut appid, mut name, mut excluded, mut kind) = (0, String::new(), 0, 1);
        let mut owners = HashSet::new();
        fields(&app, |tag, wire| {
            match tag {
                8 => appid = wire.read_uint32()?,
                17 => { owners.insert(wire.read_fixed64()?); }
                18 => {
                    let packed = wire.read_bytes()?;
                    if packed.len() % 8 != 0 {
                        return Err(std::io::Error::other("Incomplete Steam family owner list").into());
                    }
                    for part in packed.chunks_exact(8) {
                        owners.insert(u64::from_le_bytes(part.try_into().unwrap()));
                    }
                }
                50 => name = wire.read_string()?,
                80 => excluded = wire.read_int32()?,
                112 => kind = wire.read_int32()?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        if appid == 0 { return Err(STEAM_NO_ANSWER.into()); }
        if kind != 1 || excluded != 0 { continue; }
        owners.retain(|id| *id == account || members.contains(id));
        // Membership and the catalog are fetched separately. A title whose
        // owners all fall outside this roster indicates inconsistent replies.
        if owners.is_empty() { return Err(STEAM_NO_ANSWER.into()); }
        let entry = titles.entry(appid).or_default();
        if entry.0.is_empty() && !name.trim().is_empty() { entry.0 = name; }
        entry.1.extend(owners);
    }
    // A lender's playtime and achievements do not belong to the borrower.
    Ok(titles.into_iter().map(|(appid, (name, owners))| OwnedSteam {
        appid, name: if name.is_empty() { format!("Steam App {appid}") } else { name },
        family_copies: if owners.contains(&account) { 0 } else { owners.len() as u8 },
        family_pool_size: owners.len() as u8,
        ..Default::default()
    }).collect())
}

// Scope the fallback to the same Steam account and current group roster.
// Neither the group number nor other members' Steam IDs go into the catalog.
fn scope(account: u64, group: u64, members: &[u64]) -> String {
    let mut hash = Sha256::new();
    for id in [account, group].iter().chain(members) { hash.update(id.to_le_bytes()); }
    format!("{:x}", hash.finalize())
}

fn restore(own: &mut Vec<OwnedSteam>, previous: &[OwnedSteam], scope: Option<&str>) {
    let purchased: HashSet<_> = own.iter().map(|game| game.appid).collect();
    let active = previous.iter().filter(|game| !game.license_revoked && game.family_scope.is_some()
        && (game.family_copies > 0 || purchased.contains(&game.appid))
        && scope.is_none_or(|key| game.family_scope.as_deref() == Some(key))).cloned();
    merge_pool(own, active);
}

fn merge_pool(own: &mut Vec<OwnedSteam>, pool: impl IntoIterator<Item = OwnedSteam>) {
    let indexes: HashMap<_,_> = own.iter().enumerate().map(|(i, game)| (game.appid, i)).collect();
    for shared in pool {
        if let Some(&i) = indexes.get(&shared.appid) {
            // Buying a previous loan always wins. Copy only pool metadata, never
            // another player's progress or an obsolete loan indicator.
            if shared.family_copies == 0 {
                own[i].family_pool_size = shared.family_pool_size;
                own[i].family_scope = shared.family_scope;
            }
        } else {
            own.push(shared);
        }
    }
}

pub(super) fn track_revocations(own: &mut Vec<OwnedSteam>, previous: &[OwnedSteam],
    installed: &HashSet<u32>, confirmed: bool) {
    let mut known: HashSet<_> = own.iter().map(|game| game.appid).collect();
    for game in previous {
        if game.appid == 0 || !installed.contains(&game.appid) || !known.insert(game.appid) { continue; }
        if game.license_revoked || confirmed && game.family_copies > 0 {
            if !game.license_revoked && game.appid != 0 {
                crate::log::info(&format!("Steam family steam:{}: revoked", game.appid));
            }
            own.push(OwnedSteam { appid: game.appid, license_revoked: true, ..Default::default() });
        } else if game.family_copies > 0 {
            // Keep the installed loan identifiable until Steam answers. A
            // different roster must not offer it again after uninstallation.
            own.push(OwnedSteam { family_scope: None, ..game.clone() });
        }
    }
}

pub(super) async fn extend(app: &AppHandle, account: u64, answer: Result<Vec<u8>, String>,
    own: &mut Vec<OwnedSteam>, previous: &[OwnedSteam]) -> bool {
    let (group, members) = match answer.and_then(|bytes| membership(&bytes, account)) {
        Ok(Some(group)) => group,
        Ok(None) => return true,
        Err(_) => {
            crate::log::warn("Steam Families: membership unavailable, keeping the last shared catalog");
            restore(own, previous, None);
            return false;
        }
    };
    if members.is_empty() { return true; }
    let key = scope(account, group, &members);
    // Failure of the optional family service cannot invalidate the Steam login.
    let result = async {
        let bytes = presence(app, account, Call::shared(group, account)?).await?;
        shared(&bytes, account, &members)
    }.await;
    match result {
        Ok(mut extra) => {
            crate::log::info(&format!("Steam Families: {} games in the family pool", extra.len()));
            for game in &mut extra { game.family_scope = Some(key.clone()); }
            merge_pool(own, extra);
            true
        }
        Err(_) => {
            crate::log::warn("Steam Families: shared catalog unavailable, checking cached membership");
            restore(own, previous, Some(&key));
            false
        }
    }
}

// Ask only for friends Steam lists as playing or owning this title. Ignore
// wishlist entries, strangers, usage history, server addresses and account names.
fn game_friends(bytes: &[u8], account: u64) -> Result<Vec<u64>, String> {
    let mut ids = Vec::new();
    for tag in [18, 42] {
        for row in rows(bytes, tag)? {
            let mut id = 0;
            fields(&row, |tag, wire| {
                if tag != 9 { return Ok(false); }
                id = wire.read_fixed64()?;
                Ok(true)
            })?;
            if id != 0 && id != account && !ids.contains(&id) { ids.push(id); }
            // Only a few names fit under Play. Prioritize those currently in game.
            if ids.len() == 100 { return Ok(ids); }
        }
    }
    Ok(ids)
}

struct Player {
    name: String,
    game: u64,
    online: bool,
}

fn players(bytes: &[u8], members: &[u64]) -> Result<Vec<Player>, String> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for player in rows(bytes, 10)? {
        let (mut id, mut name, mut game, mut private, mut state) = (0, String::new(), 0, false, 0);
        for public in rows(&player, 10)? {
            fields(&public, |tag, wire| {
                match tag {
                    9 => id = wire.read_fixed64()?,
                    82 => name = wire.read_string()?,
                    _ => return Ok(false),
                }
                Ok(true)
            })?;
        }
        for details in rows(&player, 18)? {
            fields(&details, |tag, wire| {
                match tag {
                    8 => state = wire.read_int32()?,
                    33 => game = wire.read_fixed64()?,
                    176 => private = wire.read_bool()?,
                    _ => return Ok(false),
                }
                Ok(true)
            })?;
        }
        if private || name.trim().is_empty() || !members.contains(&id) || !seen.insert(id) { continue; }
        result.push(Player { name, game, online: matches!(state, 1..=6) });
    }
    Ok(result)
}

fn activity(bytes: &[u8], members: &[u64]) -> Result<HashMap<u32, Vec<String>>, String> {
    let mut playing: HashMap<u32, Vec<String>> = HashMap::new();
    for player in players(bytes, members)? {
        if player.online && player.game != 0 && player.game <= u32::MAX as u64 {
            playing.entry(player.game as u32).or_default().push(player.name);
        }
    }
    Ok(playing)
}

async fn presence(app: &AppHandle, account: u64, call: Call) -> Result<Vec<u8>, String> {
    // A background presence refresh cannot change the active account or sign anyone out.
    if current(app) != (true, Some(account)) { return Err(STEAM_NO_ANSWER.into()); }
    let (id, replies) = super::read_renewing(app, Site::Store, Some(account), vec![call]).await.0?;
    if id != account || current(app) != (true, Some(account)) { return Err(STEAM_NO_ANSWER.into()); }
    one_answer(replies)
}

pub async fn steam_friend_activity(app: &AppHandle, appid: u32) -> Result<(Vec<String>, Vec<String>), String> {
    let (true, Some(account)) = current(app) else { return Ok(Default::default()) };
    if appid == 0 { return Ok(Default::default()); }
    let bytes = presence(app, account, Call::game_friends(appid)?).await?;
    let ids = game_friends(&bytes, account)?;
    if ids.is_empty() { return Ok(Default::default()); }
    let bytes = presence(app, account, Call::players(&ids)?).await?;
    let (mut playing, mut online) = (Vec::new(), Vec::new());
    for friend in players(&bytes, &ids)?.into_iter().filter(|p| p.online) {
        let list = if friend.game == u64::from(appid) { &mut playing } else { &mut online };
        if list.len() < 3 { list.push(friend.name); }
    }
    Ok((playing, online))
}

pub async fn steam_family_activity(app: &AppHandle) -> Result<HashMap<u32, Vec<String>>, String> {
    let (true, Some(account)) = current(app) else { return Ok(HashMap::new()) };
    let bytes = presence(app, account, Call::family()?).await?;
    let Some((_, members)) = membership(&bytes, account)? else { return Ok(HashMap::new()) };
    if members.is_empty() { return Ok(HashMap::new()); }
    activity(&presence(app, account, Call::players(&members)?).await?, &members)
}

// The general friend list. Friends only (relationship 3): no requests, blocked or ignored people.
fn friend_ids(bytes: &[u8], account: u64) -> Result<Vec<u64>, String> {
    let reply: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| STEAM_NO_ANSWER)?;
    if reply.get("success").and_then(|value| value.as_i64()) != Some(1) { return Err(STEAM_NO_ANSWER.into()); }
    let rows = reply.pointer("/friendslist/friends").and_then(|rows| rows.as_array()).ok_or(STEAM_NO_ANSWER)?;
    let mut ids = Vec::new();
    let mut accepted = HashSet::new();
    let mut excluded = HashSet::new();
    for row in rows {
        let id = match row.get("ulfriendid") {
            Some(serde_json::Value::String(text)) => text.parse::<u64>().ok(),
            Some(value) => value.as_u64(),
            None => None,
        };
        let Some(id) = id.filter(|id| (76_561_197_960_265_729..=76_561_202_255_233_023).contains(id)) else { continue };
        if id == account { continue; }
        if row.get("efriendrelationship").and_then(|value| value.as_u64()) != Some(3) {
            excluded.insert(id);
        } else if accepted.insert(id) {
            ids.push(id);
        }
    }
    // A conflicting blocked/ignored row must win, regardless of record order.
    ids.retain(|id| !excluded.contains(id));
    if ids.len() > 2000 { return Err(STEAM_NO_ANSWER.into()); }
    Ok(ids)
}

#[derive(serde::Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SteamFriend {
    /// Stable within one account, not the SteamID: the interface never needs it.
    key: String,
    name: String,
    avatar: Option<String>,
    status: &'static str,
    /// Set only for a Steam game the friend does not keep private.
    appid: Option<u32>,
    /// A non-Steam game's own name, as Steam reports it.
    game: Option<String>,
}

pub(crate) fn friend_key(account: u64, id: u64) -> String {
    let digest = Sha256::digest(format!("aster-steam-friend:{account}:{id}"));
    digest[..9].iter().map(|byte| format!("{byte:02x}")).collect()
}

// CPlayer_GetPlayerLinkDetails_Response: accounts = 1 { public_data = 1, private_data = 2 }.
// Public: steamid 1 (fixed64), sha_digest_avatar 9, persona_name 10. Private: persona_state 1,
// game_id 4 (fixed64), game_extra_info 8, game_is_private 22 (SteamDatabase/Protobufs).
fn friend_rows(bytes: &[u8], account: u64, friends: &[u64]) -> Result<Vec<SteamFriend>, String> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for player in rows(bytes, 10)? {
        let (mut id, mut name, mut avatar) = (0, String::new(), Vec::new());
        let (mut state, mut game, mut extra, mut private) = (0, 0u64, String::new(), false);
        for public in rows(&player, 10)? {
            fields(&public, |tag, wire| {
                match tag {
                    9 => id = wire.read_fixed64()?,
                    74 => avatar = wire.read_bytes()?,
                    82 => name = wire.read_string()?,
                    _ => return Ok(false),
                }
                Ok(true)
            })?;
        }
        for details in rows(&player, 18)? {
            fields(&details, |tag, wire| {
                match tag {
                    8 => state = wire.read_int32()?,
                    33 => game = wire.read_fixed64()?,
                    66 => extra = wire.read_string()?,
                    176 => private |= wire.read_bool()?,
                    _ => return Ok(false),
                }
                Ok(true)
            })?;
        }
        let name = name.trim().to_string();
        if name.is_empty() || !friends.contains(&id) || !seen.insert(id) { continue; }
        // Persona states: 0 offline, 1 online, 2 busy, 3 away, 4 snooze, 5 trade, 6 play.
        let status = match state { 1 | 5 | 6 => "online", 2 => "dnd", 3 | 4 => "idle", _ => "offline" };
        let online = status != "offline";
        // A game ID is the app ID for a Steam game; mods and shortcuts set the high bits.
        let appid = (online && !private && game != 0 && game < 1 << 24).then_some(game as u32);
        let extra = extra.trim();
        // Steam can supply a title even when there is no corresponding local game.
        let game = (online && !private && game != 0 && !extra.is_empty()
            && !extra.chars().any(char::is_control) && !extra.contains("://"))
            .then(|| extra.chars().take(80).collect());
        let avatar = (avatar.len() == 20 && avatar.iter().any(|byte| *byte != 0)).then(|| format!(
            "https://avatars.steamstatic.com/{}_medium.jpg", avatar.iter().map(|byte| format!("{byte:02x}")).collect::<String>()));
        result.push(SteamFriend { key: friend_key(account, id), name, avatar, status, appid, game });
    }
    result.sort_by_key(rank);
    Ok(result)
}

// In game, then online, away, busy, offline; Steam's order within each.
fn rank(friend: &SteamFriend) -> u8 {
    match friend.status {
        "offline" => 4,
        _ if friend.appid.is_some() || friend.game.is_some() => 0,
        "online" => 1,
        "idle" => 2,
        _ => 3,
    }
}

// Ephemeral lookup for actions on the selected contact. The UI never supplies
// a SteamID. Cache only the relationship, never names, presence or messages.
struct FriendIndex {
    account: u64,
    checked: Instant,
    ids: HashMap<String, u64>,
}

impl FriendIndex {
    fn resolve(&self, account: u64, key: &str, now: Instant) -> Option<u64> {
        if self.account != account || now.duration_since(self.checked) >= Duration::from_secs(90) {
            return None;
        }
        self.ids.get(key).copied()
    }
}

static FRIENDS: std::sync::Mutex<Option<FriendIndex>> = std::sync::Mutex::new(None);

pub(super) fn clear_friends() {
    *FRIENDS.lock().unwrap() = None;
}

async fn read_friends(app: &AppHandle, account: u64) -> Result<Vec<u64>, String> {
    static READING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _reading = READING.lock().await;
    if current(app) != (true, Some(account)) { return Err(STEAM_NO_ANSWER.into()); }
    clear_friends();
    let (id, replies) = super::read_renewing(app, Site::Community, Some(account), vec![Call::friends_list()]).await.0?;
    let ids = friend_ids(&one_answer(replies)?, account)?;
    let index = ids.iter().map(|&id| (friend_key(account, id), id)).collect::<HashMap<_, _>>();
    if index.len() != ids.len() || id != account || current(app) != (true, Some(account)) {
        return Err(STEAM_NO_ANSWER.into());
    }
    *FRIENDS.lock().unwrap() = Some(FriendIndex { account, checked: Instant::now(), ids: index });
    Ok(ids)
}

pub(crate) async fn steam_friend_id(app: &AppHandle, key: &str) -> Result<(u64, u64), String> {
    let (true, Some(account)) = current(app) else { return Err(STEAM_NO_ANSWER.into()) };
    if key.len() != 18 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(STEAM_NO_ANSWER.into());
    }
    let resolve = || FRIENDS.lock().unwrap().as_ref()
        .and_then(|index| index.resolve(account, key, Instant::now()));
    let id = match resolve() {
        Some(id) => id,
        None => {
            read_friends(app, account).await?;
            resolve().ok_or(STEAM_NO_ANSWER)?
        }
    };
    if current(app) != (true, Some(account)) { return Err(STEAM_NO_ANSWER.into()); }
    Ok((account, id))
}

/// Andrea, 22 Dec: «deve mostrare il nome del gioco invece di in gioco». Steam's answer names only the games
/// outside Steam; for its own it gives the number. The title of a game that is not in this library is asked
/// of the Steam store, once: only the game's number is sent.
async fn name_games(friends: &mut [SteamFriend]) {
    static TITLES: std::sync::Mutex<Option<HashMap<u32, String>>> = std::sync::Mutex::new(None);
    let known = |id: u32| TITLES.lock().unwrap().as_ref().and_then(|titles| titles.get(&id).cloned());
    let mut missing = friends.iter().filter(|friend| friend.game.is_none()).filter_map(|friend| friend.appid)
        .filter(|&id| known(id).is_none()).collect::<Vec<_>>();
    missing.sort_unstable();
    missing.dedup();
    missing.truncate(12);
    let answers = futures::future::join_all(missing.iter().map(|&id| async move {
        let request = crate::art::client().get("https://store.steampowered.com/api/appdetails")
            .query(&[("appids", id.to_string()), ("filters", "basic".into())]).timeout(Duration::from_secs(4));
        let page = crate::art::get_json(request).await?;
        let entry = &page[id.to_string()];
        let name = entry["data"]["name"].as_str().filter(|_| entry["success"] == true)?.trim();
        (!name.is_empty() && !name.chars().any(char::is_control) && !name.contains("://"))
            .then(|| (id, name.chars().take(80).collect::<String>()))
    })).await;
    let found = answers.iter().flatten().count();
    if !missing.is_empty() {
        crate::steam_update_client::chat::note("friends list", format!("Steam friends list: {found} of {} game titles read from the store", missing.len()));
    }
    TITLES.lock().unwrap().get_or_insert_with(HashMap::new).extend(answers.into_iter().flatten());
    for friend in friends.iter_mut().filter(|friend| friend.game.is_none()) {
        friend.game = friend.appid.and_then(known);
    }
}

/// Read only while the Control Center shows the widget. Never part of a library refresh.
pub async fn steam_friends(app: &AppHandle) -> Result<Vec<SteamFriend>, String> {
    let note = |line: String| crate::steam_update_client::chat::note("friends list", line);
    let (true, Some(account)) = current(app) else {
        note("Steam friends list: not read: Aster is not signed in to Steam".into());
        return Ok(Vec::new());
    };
    let started = Instant::now();
    let ids = read_friends(app, account).await?;
    if ids.is_empty() {
        note("Steam friends list: read, Steam says this account has no friends".into());
        return Ok(Vec::new());
    }
    let calls = ids.chunks(100).map(Call::players).collect::<Result<Vec<_>, _>>()?;
    let (id, replies) = super::read_renewing(app, Site::Store, Some(account), calls).await.0?;
    if id != account || current(app) != (true, Some(account)) { return Err(STEAM_NO_ANSWER.into()); }
    let mut friends = Vec::new();
    // One unanswered batch leaves the others; all of them unanswered is an error.
    let mut answered = false;
    for (reply, batch) in replies.into_iter().zip(ids.chunks(100)) {
        let Ok(reply) = reply else { continue };
        answered = true;
        friends.extend(friend_rows(&reply, account, batch)?);
    }
    if !answered || current(app) != (true, Some(account)) { return Err(STEAM_NO_ANSWER.into()); }
    friends.sort_by_key(rank);
    name_games(&mut friends).await;
    let on = friends.iter().filter(|friend| friend.status != "offline").count();
    let playing = friends.iter().filter(|friend| friend.appid.is_some() || friend.game.is_some()).count();
    let outside = friends.iter().filter(|friend| friend.appid.is_none() && friend.game.is_some()).count();
    let faces = friends.iter().filter(|friend| friend.avatar.is_some()).count();
    note(format!("Steam friends list: read, {} of {} friends described, {on} not offline, {playing} playing \
        ({outside} a game outside Steam), {faces} with a picture, first read took about {} s",
        friends.len(), ids.len(), started.elapsed().as_secs()));
    Ok(friends)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conflicting_relationship_never_grants_friend_access() {
        let reply = br#"{"success":1,"friendslist":{"friends":[
            {"ulfriendid":"76561197960287930","efriendrelationship":3},
            {"ulfriendid":"76561197960287931","efriendrelationship":6},
            {"ulfriendid":"76561197960287930","efriendrelationship":1},
            {"ulfriendid":"76561197960287931","efriendrelationship":3},
            {"ulfriendid":"76561197960287932","efriendrelationship":4},
            {"ulfriendid":"76561197960287933","efriendrelationship":5}]}}"#;
        assert!(friend_ids(reply, 76561197960287934).unwrap().is_empty());
    }

    #[test]
    fn contact_selection_expires_and_cannot_follow_an_account_switch() {
        let checked = Instant::now();
        let key = friend_key(1, 14);
        let index = FriendIndex { checked, account: 1, ids: HashMap::from([(key.clone(), 14)]) };
        assert_eq!(index.resolve(1, &key, checked), Some(14));
        assert_eq!(index.resolve(1, &key, checked + Duration::from_secs(90)), None);
        assert_eq!(index.resolve(2, &key, checked), None);
        assert_eq!(index.resolve(1, &friend_key(1, 15), checked), None);
    }

    #[test]
    fn friend_list_keeps_only_friends_and_valid_ids() {
        let reply = br#"{"success":1,"friendslist":{"friends":[
            {"ulfriendid":"76561197960287930","efriendrelationship":3},
            {"ulfriendid":"76561197960287931","efriendrelationship":2},
            {"ulfriendid":"76561197960287932","efriendrelationship":1},
            {"ulfriendid":"12","efriendrelationship":3},
            {"ulfriendid":"76561197960287930","efriendrelationship":3},
            {"ulfriendid":"76561197960287933","efriendrelationship":3}]}}"#;
        assert_eq!(friend_ids(reply, 76561197960287933).unwrap(), [76561197960287930]);
        assert!(friend_ids(br#"{"success":2}"#, 1).is_err());
        assert!(friend_ids(br#"{"success":1}"#, 1).is_err());
        assert!(friend_ids(b"<html>", 1).is_err());
    }

    fn player(id: u64, name: &str, avatar: &[u8], private: &[u8]) -> Vec<u8> {
        let mut public = vec![9];
        public.extend(id.to_le_bytes());
        if !avatar.is_empty() { public.extend([74, avatar.len() as u8]); public.extend(avatar); }
        public.extend([82, name.len() as u8]);
        public.extend(name.as_bytes());
        let mut row = vec![10, public.len() as u8];
        row.extend(public);
        row.extend([18, private.len() as u8]);
        row.extend(private);
        let mut out = vec![10, row.len() as u8];
        out.extend(row);
        out
    }

    fn private(state: u8, game: u64, extra: &str, hidden: bool) -> Vec<u8> {
        let mut out = vec![8, state];
        if game != 0 { out.push(33); out.extend(game.to_le_bytes()); }
        if !extra.is_empty() { out.extend([66, extra.len() as u8]); out.extend(extra.as_bytes()); }
        if hidden { out.extend([176, 1, 1]); }
        out
    }

    #[test]
    fn presence_orders_friends_and_keeps_private_games_private() {
        let avatar = [0xab; 20];
        let mut bytes = player(11, "Offline", &[], &private(0, 570, "", false));
        bytes.extend(player(12, "Away", &avatar, &private(3, 0, "", false)));
        bytes.extend(player(13, "Hidden game", &[], &private(1, 570, "", true)));
        bytes.extend(player(14, "Playing", &[], &private(1, 570, "", false)));
        bytes.extend(player(15, "Shortcut", &[], &private(6, 0x0200_0000_8000_0001, "Indie Game", false)));
        bytes.extend(player(99, "Stranger", &[], &private(1, 570, "", false)));
        bytes.extend(player(14, "Twice", &[], &private(1, 0, "", false)));
        let friends = friend_rows(&bytes, 1, &[11, 12, 13, 14, 15]).unwrap();
        let names: Vec<_> = friends.iter().map(|friend| friend.name.as_str()).collect();
        assert_eq!(names, ["Playing", "Shortcut", "Hidden game", "Away", "Offline"]);
        assert_eq!(friends[0].appid, Some(570));
        assert_eq!((friends[1].appid, friends[1].game.as_deref()), (None, Some("Indie Game")));
        assert_eq!((friends[2].appid, friends[2].status), (None, "online"));
        assert_eq!(friends[3].avatar.as_deref(), Some(&*format!("https://avatars.steamstatic.com/{}_medium.jpg", "ab".repeat(20))));
        assert_eq!((friends[4].status, friends[4].appid), ("offline", None));
        assert_ne!(friends[0].key, friend_key(2, 14));
        assert_eq!(friends[0].key, friend_key(1, 14));
        assert_eq!(friends[0].key, "9dbf11861ebc9d3665");
    }

    #[test]
    fn a_steam_title_without_local_metadata_respects_private_and_invisible_states() {
        for (status, hidden, title, expected) in [
            (1, false, "Counter-Strike 2", Some("Counter-Strike 2")),
            (1, true, "Private title", None),
            (0, false, "Offline", None),
            (7, false, "Invisible", None),
            (1, false, "Title\nDetails", None),
            (1, false, "steam://joinlobby/730/0000", None),
        ] {
            let bytes = player(16, "Friend", &[], &private(status, 730, title, hidden));
            let friends = friend_rows(&bytes, 1, &[16]).unwrap();
            assert_eq!(friends[0].game.as_deref(), expected);
            assert_eq!(friends[0].appid, (status == 1 && !hidden).then_some(730));
        }
    }

    #[test]
    fn invisible_or_private_activity_and_unrequested_profiles_stay_out_of_the_widget() {
        let mut bytes = player(11, "Invisible", &[0; 20], &private(7, 570, "Secret", false));
        bytes.extend(player(12, "Away", &[0; 19], &private(3, 0x0200_0000_8000_0001, "Secret", true)));
        bytes.extend(player(13, "Other batch", &[], &private(1, 570, "", false)));
        let friends = friend_rows(&bytes, 1, &[11, 12]).unwrap();
        assert_eq!(friends.len(), 2);
        assert!(friends.iter().all(|f| f.avatar.is_none() && f.game.is_none() && f.appid.is_none()));
        assert_eq!(friends[1].status, "offline");
        let public = serde_json::to_string(&friends).unwrap();
        assert!(!public.contains("Secret") && !public.contains("Other batch"));
    }

    #[test]
    fn membership_distinguishes_revocation_from_an_incomplete_reply() {
        assert!(membership(&[], 3).is_err());
        assert!(membership(&[8, 8], 3).is_err());
        assert_eq!(membership(&[16, 1], 3).unwrap(), None);
        assert!(membership(&[16, 1, 66, 2, 18, 0], 3).is_err());
        let mut bytes = vec![8, 8, 66, 33];
        for id in [5, 3, 4] { bytes.extend([18, 9, 9, id, 0, 0, 0, 0, 0, 0, 0]); }
        assert_eq!(membership(&bytes, 3).unwrap(), Some((8, vec![4, 5])));
        assert!(membership(&bytes, 7).is_err());
        bytes[29] = 5;
        assert!(membership(&bytes, 3).is_err());
    }

    #[test]
    fn only_distinct_current_lenders_count_even_across_packed_rows() {
        let mut bytes = vec![10, 20, 8, 42, 18, 16];
        for id in [7u64, 8] { bytes.extend(id.to_le_bytes()); }
        for id in [7, 9] { bytes.extend([10, 14, 8, 42, 17, id, 0, 0, 0, 0, 0, 0, 0, 50, 1, b'G']); }
        let games = shared(&bytes, 3, &[7, 9]).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].family_copies, 2);
        assert_eq!(games[0].name, "G");
        assert!(shared(&[10, 5, 8, 42, 18, 1, 7], 3, &[7]).is_err());
    }

    #[test]
    fn own_copy_counts_towards_the_pool_without_becoming_a_loan() {
        let mut bytes = vec![10, 20, 8, 42, 18, 16];
        for id in [3u64, 7] { bytes.extend(id.to_le_bytes()); }
        let mut own = vec![OwnedSteam { appid: 42, name: "Original".into(), minutes: 58, ..Default::default() }];
        merge_pool(&mut own, shared(&bytes, 3, &[7]).unwrap());
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].family_pool_size, 2);
        assert_eq!(own[0].family_copies, 0);
        assert_eq!(own[0].minutes, 58);
        assert_eq!(own[0].name, "Original");
    }

    #[test]
    fn revoke_only_a_confirmed_missing_installed_loan_and_clear_on_reacquisition() {
        let loan = OwnedSteam { appid: 42, family_copies: 1, ..Default::default() };
        let previous = [loan, OwnedSteam { appid: 43, family_pool_size: 1, ..Default::default() }];
        let installed = HashSet::from([42, 43, 44]);
        let mut result = Vec::new();
        track_revocations(&mut result, &previous, &installed, false);
        assert_eq!(result.len(), 1);
        assert_eq!((result[0].appid, result[0].family_copies, result[0].license_revoked), (42, 1, false));
        result.clear();
        track_revocations(&mut result, &previous, &HashSet::new(), true);
        assert!(result.is_empty());
        track_revocations(&mut result, &previous, &installed, true);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].appid, 42);
        assert!(result[0].license_revoked);
        let mut bought = vec![OwnedSteam { appid: 42, ..Default::default() }];
        track_revocations(&mut bought, &result, &installed, true);
        assert_eq!(bought.len(), 1);
        assert!(!bought[0].license_revoked);
    }

    #[test]
    fn excluded_private_and_non_game_apps_do_not_enter_the_catalog() {
        for (tag, value) in [(80, 1), (80, 3), (80, 4), (112, 32)] {
            let bytes = [10, 13, 8, 42, 17, 7, 0, 0, 0, 0, 0, 0, 0, tag, value];
            assert!(shared(&bytes, 3, &[7]).unwrap().is_empty());
        }
    }

    #[test]
    fn a_failed_refresh_keeps_only_matching_loans_and_never_replaces_a_purchase() {
        let key = scope(3, 8, &[4, 5]);
        let cached = OwnedSteam { appid: 42, name: "Game".into(), family_scope: Some(key.clone()),
            family_copies: 2, ..Default::default() };
        let previous = std::slice::from_ref(&cached);
        for other in [scope(7, 8, &[4, 5]), scope(3, 9, &[4, 5]), scope(3, 8, &[5])] {
            let mut list = Vec::new();
            restore(&mut list, previous, Some(&other));
            assert!(list.is_empty());
        }
        for scope in [None, Some(key.as_str())] {
            let mut list = vec![];
            restore(&mut list, previous, scope);
            assert_eq!(list[0].family_copies, 2);
            let mut bought = vec![OwnedSteam { family_copies: 0, family_scope: None, ..cached.clone() }];
            restore(&mut bought, previous, scope);
            assert_eq!(bought.len(), 1);
            assert_eq!(bought[0].family_copies, 0);
        }
    }

    #[test]
    fn installed_loan_survives_a_roster_change_until_a_confirmed_reply() {
        let old = OwnedSteam { appid: 42, family_scope: Some("old".into()), family_copies: 2,
            family_pool_size: 2, minutes: 12, ..Default::default() };
        let installed = HashSet::from([42, 43, 44]);
        let previous = [old, OwnedSteam { appid: 43, family_pool_size: 3, ..Default::default() },
            OwnedSteam { appid: 44, ..Default::default() }];
        let mut waiting = Vec::new();
        restore(&mut waiting, &previous, Some("new"));
        track_revocations(&mut waiting, &previous, &installed, false);
        assert_eq!(waiting.len(), 1);
        let loan = &waiting[0];
        assert_eq!((loan.appid, loan.family_copies, loan.minutes, loan.license_revoked), (42, 2, 12, false));
        let mut uninstalled = Vec::new();
        restore(&mut uninstalled, &waiting, None);
        track_revocations(&mut uninstalled, &waiting, &HashSet::new(), false);
        assert!(uninstalled.is_empty());
        let mut next = Vec::new();
        track_revocations(&mut next, &waiting, &installed, false);
        assert_eq!(next[0].family_copies, 2);
        let mut missing = Vec::new();
        track_revocations(&mut missing, &next, &installed, true);
        assert!(missing[0].license_revoked);
        let mut purchased = vec![OwnedSteam { appid: 42, minutes: 54, ..Default::default() }];
        track_revocations(&mut purchased, &next, &installed, true);
        assert_eq!(purchased.len(), 1);
        assert_eq!((purchased[0].family_copies, purchased[0].minutes, purchased[0].license_revoked), (0, 54, false));
    }

    // One family catalog row: app 42 named "G", lent by the given owners.
    fn lent(owners: &[u8]) -> Vec<u8> {
        let mut app = vec![8, 42];
        for owner in owners { app.extend([17, *owner, 0, 0, 0, 0, 0, 0, 0]); }
        app.extend([50, 1, b'G']);
        let mut bytes = vec![10, app.len() as u8];
        bytes.extend(app);
        bytes
    }

    #[test]
    fn a_borrowed_game_the_player_buys_becomes_one_owned_game() {
        use crate::model::{Game, Launch};
        let key = scope(3, 8, &[7]);
        let loan = OwnedSteam { appid: 42, name: "G".into(), family_copies: 1, family_pool_size: 1,
            family_scope: Some(key.clone()), ..Default::default() };
        let mut installed = Game::new("steam", "42", "G", Launch::Uri { uri: "steam://rungameid/42".into() });
        installed.installed = true;
        installed.playtime_minutes = 25;
        installed.steam_family_copies = 1;
        let mut library = vec![installed];

        // Steam's family catalog can still name only the lender right after the purchase.
        for catalog in [lent(&[7]), lent(&[3, 7])] {
            let mut own = vec![OwnedSteam { appid: 42, name: "G".into(), minutes: 40, last_played: 1_700_000_000, ..Default::default() }];
            let mut pool = shared(&catalog, 3, &[7]).unwrap();
            for game in &mut pool { game.family_scope = Some(key.clone()); }
            merge_pool(&mut own, pool);
            track_revocations(&mut own, std::slice::from_ref(&loan), &HashSet::from([42]), true);
            assert_eq!(own.len(), 1);
            assert_eq!((own[0].family_copies, own[0].minutes, own[0].license_revoked), (0, 40, false));

            let mut games = library.clone();
            crate::accounts::merge_steam(&mut games, &own);
            assert_eq!(games.len(), 1);
            let game = &games[0];
            assert_eq!((game.steam_family_copies, game.steam_license_revoked, game.playtime_minutes), (0, false, 40));
            assert_eq!(game.last_played, Some(1_700_000_000));
            assert!(matches!(&game.launch, Launch::Uri { uri } if uri == "steam://rungameid/42"));
        }

        // Bought while the family service is down: the purchase stays, the old loan doesn't come back.
        let mut own = vec![OwnedSteam { appid: 42, minutes: 40, ..Default::default() }];
        restore(&mut own, std::slice::from_ref(&loan), None);
        track_revocations(&mut own, std::slice::from_ref(&loan), &HashSet::from([42]), false);
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].family_copies, 0);
        library[0].steam_family_copies = 0;
        crate::accounts::merge_steam(&mut library, &own);
        assert_eq!((library.len(), library[0].steam_family_copies, library[0].playtime_minutes), (1, 0, 40));
    }

    #[test]
    fn a_package_removed_from_the_family_leaves_only_what_is_installed() {
        use crate::model::{Game, Launch};
        let key = scope(3, 8, &[7]);
        let loan = |appid| OwnedSteam { appid, name: "G".into(), family_copies: 1, family_pool_size: 1,
            family_scope: Some(key.clone()), ..Default::default() };
        let previous = [loan(42), loan(43)];
        let mut installed = Game::new("steam", "43", "G", Launch::Uri { uri: "steam://rungameid/43".into() });
        installed.installed = true;
        let mut library = vec![installed];
        crate::accounts::merge_steam(&mut library, &previous);
        assert_eq!(library.len(), 2);

        // The catalog answered, and neither title is in it any more.
        let other = [10, 14, 8, 44, 17, 7, 0, 0, 0, 0, 0, 0, 0, 50, 1, b'H'];
        let mut own = Vec::new();
        merge_pool(&mut own, shared(&other, 3, &[7]).unwrap().into_iter().map(|game| OwnedSteam { family_scope: Some(key.clone()), ..game }));
        track_revocations(&mut own, &previous, &HashSet::from([43]), true);
        crate::accounts::merge_steam(&mut library, &own);
        let ids: Vec<_> = library.iter().map(|game| (game.source_id.as_str(), game.installed, game.steam_license_revoked)).collect();
        assert!(ids.contains(&("43", true, true)));
        assert!(ids.contains(&("44", false, false)));
        assert!(!ids.iter().any(|(id, ..)| *id == "42"));

        // Without a confirmed answer nothing is revoked.
        let mut waiting = Vec::new();
        track_revocations(&mut waiting, &previous, &HashSet::from([43]), false);
        assert!(waiting.iter().all(|game| !game.license_revoked));
    }

    #[test]
    fn friends_in_game_come_first_and_wishlists_are_excluded() {
        let mut bytes = vec![];
        for (tag, id) in [(42, 3), (42, 5), (18, 5), (18, 1), (50, 2), (10, 4)] {
            bytes.extend([tag, 9, 9, id, 0, 0, 0, 0, 0, 0, 0]);
        }
        assert_eq!(game_friends(&bytes, 1).unwrap(), [5, 3]);
    }

    #[test]
    fn only_a_current_member_can_lend_a_game() {
        let bytes = [10, 14, 8, 42, 17, 7, 0, 0, 0, 0, 0, 0, 0, 50, 1, b'G'];
        let games = shared(&bytes, 3, &[7]).unwrap();
        assert_eq!((games[0].appid, games[0].family_copies), (42, 1));
        assert!(shared(&bytes, 3, &[8]).is_err());
        assert!(shared(&[], 3, &[7]).is_err());
        assert!(shared(&[10, 2, 8, 42], 3, &[7]).is_err());
    }
    #[test]
    fn private_games_and_non_members_do_not_contribute_to_presence() {
        let mut bytes = vec![10, 25, 10, 12, 9, 7, 0, 0, 0, 0, 0, 0, 0, 82, 1, b'P', 18, 9, 33, 42, 0, 0, 0, 0, 0, 0, 0];
        assert!(activity(&bytes, &[7]).unwrap().is_empty());
        assert!(!players(&bytes, &[7]).unwrap()[0].online);
        bytes[1] += 2;
        bytes[17] += 2;
        bytes.extend([8, 1]);
        assert!(players(&bytes, &[7]).unwrap()[0].online);
        assert_eq!(activity(&bytes, &[7]).unwrap()[&42], ["P"]);
        *bytes.last_mut().unwrap() = 7;
        assert!(!players(&bytes, &[7]).unwrap()[0].online);
        assert!(activity(&bytes, &[7]).unwrap().is_empty());
        *bytes.last_mut().unwrap() = 1;
        assert!(activity(&bytes, &[9]).unwrap().is_empty());
        bytes[1] += 3;
        bytes[17] += 3;
        bytes.extend([176, 1, 1]);
        assert!(activity(&bytes, &[7]).unwrap().is_empty());
    }
}
