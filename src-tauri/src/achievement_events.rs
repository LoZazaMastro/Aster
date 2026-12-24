//! Progress confirmed by the connected store during a detected game session.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};

use crate::model::{now, Achievement, Game};
use crate::store::AppState;

const POLL: Duration = Duration::from_secs(30);
const LOCAL_POLL: Duration = Duration::from_secs(1);
const EMULATOR_POLL: Duration = Duration::from_secs(3);
/// Andrea, 14 Dec: «in modo diretto e in tempo reale». RetroAchievements has no live feed for other programs:
/// its site is asked for the account's latest unlocks every few seconds while the game runs.
const RETRO_POLL: Duration = Duration::from_secs(3);
const SYNC_GRACE: Duration = Duration::from_secs(90);
const FEED_SETTLE: Duration = Duration::from_secs(2);
static WATCHING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Unlocked<'a> {
    game_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    event_id: Option<&'a str>,
    game_title: &'a str,
    provider: &'a str,
    achievement_name: &'a str,
    description: &'a str,
    icon: Option<&'a str>,
    unlocked_at: Option<i64>,
}

#[derive(Default)]
struct EaProgress {
    lane: Option<(String, String, u64)>,
    since: i64,
    states: HashMap<(String, String), Option<bool>>,
    announced: HashSet<(String, String)>,
    partial: HashMap<String, PartialEaProgress>,
    fallback: Progress,
}

#[derive(Default)]
struct PartialEaProgress {
    unlocked: Option<bool>,
    announced: bool,
}

impl EaProgress {
    fn started(&mut self, started_at: i64) {
        self.since = started_at;
        for state in self.states.values_mut() {
            *state = None;
        }
        for state in self.partial.values_mut() {
            state.unlocked = None;
        }
        self.fallback.locked.clear();
    }

    fn observe(&mut self, offer: String, snapshot: crate::ea_library::AchievementSnapshot,
        started_at: i64, checked_at: i64, connection: u64) -> Vec<(Achievement, Option<String>)> {
        let lane = (offer, snapshot.player, connection);
        if self.lane.as_ref() != Some(&lane) {
            let first = self.lane.is_none();
            self.started(if first { started_at } else { checked_at.max(started_at) });
            self.states.clear();
            self.announced.clear();
            self.partial.clear();
            self.fallback = Progress::default();
            self.lane = Some(lane);
        }
        let lane = self.lane.as_ref().unwrap();
        let mut unlocked = Vec::new();
        let mut unidentified = Vec::new();
        let complete: HashSet<_> = snapshot.rows.iter().filter_map(|row| row.key.clone()).collect();
        let mut sets = HashMap::new();
        for (set, id) in self.states.keys().chain(self.announced.iter()).chain(complete.iter()) {
            let known = sets.entry(id.clone()).or_insert_with(|| Some(set.clone()));
            if known.as_ref() != Some(set) { *known = None; }
        }
        let since = self.since;
        let newly_unlocked = |item: &Achievement, previous| item.unlocked && (previous == Some(false)
            || item.unlocked_at.is_some_and(|time| (since..=checked_at).contains(&time)));
        for row in snapshot.rows {
            let item = row.item;
            let Some(id) = row.row_id else { unidentified.push(item); continue; };
            let identified = sets.get(&id);
            let key = match row.key {
                Some(key) => key,
                None if identified.is_some_and(Option::is_none) => { unidentified.push(item); continue; }
                None if identified.is_none() => {
                    let state = self.partial.entry(id.clone()).or_default();
                    if state.unlocked == Some(true) && !item.unlocked { continue; }
                    let previous = state.unlocked.replace(item.unlocked);
                    if newly_unlocked(&item, previous) && !state.announced {
                        state.announced = true;
                        unlocked.push((item, Some(ea_event_id(&lane.0, &lane.1, "", &id))));
                    }
                    continue;
                }
                None => {
                    let key = (identified.and_then(|set| set.clone()).unwrap(), id);
                    if complete.contains(&key) { continue; }
                    key
                }
            };
            if !item.unlocked && self.states.get(&key) == Some(&Some(true)) { continue; }
            let partial = self.partial.remove(&key.1).filter(|_| identified.is_some_and(Option::is_some));
            let previous = self.states.insert(key.clone(), Some(item.unlocked)).flatten().or_else(|| partial.as_ref()?.unlocked);
            if partial.is_some_and(|state| state.announced) {
                self.announced.insert(key);
            } else if newly_unlocked(&item, previous) && self.announced.insert(key.clone()) {
                unlocked.push((item, Some(ea_event_id(&lane.0, &lane.1, &key.0, &key.1))));
            }
        }
        unlocked.extend(self.fallback.dated(unidentified, self.since, checked_at).into_iter().map(|item| (item, None)));
        unlocked
    }
}

fn ea_event_id(offer: &str, player: &str, set: &str, id: &str) -> String {
    achievement_event_id(b"aster-ea-achievement", [offer, player, set, id])
}

fn steam_event_id(player: u64, appid: &str, internal_name: &str) -> String {
    let account = crate::steam_local_stats::Watch::account_number(player);
    achievement_event_id(b"aster-steam-achievement", [account.to_string().as_str(), appid, internal_name])
}

fn achievement_event_id<'a>(kind: &[u8], parts: impl IntoIterator<Item = &'a str>) -> String {
    let mut identity = Sha256::new();
    identity.update(kind);
    for part in parts {
        identity.update((part.len() as u64).to_le_bytes());
        identity.update(part.as_bytes());
    }
    format!("{:x}", identity.finalize())
}
#[derive(Default)]
struct EpicProgress {
    scope: Option<crate::external_stores::EpicAchievementScope>,
    states: HashMap<String, bool>,
}

impl EpicProgress {
    fn observe(&mut self, snapshot: crate::external_stores::EpicAchievementSnapshot) -> Vec<(Achievement, Option<String>)> {
        if !snapshot.complete { return Vec::new(); }
        let scope = snapshot.scope;
        if self.scope.as_ref() != Some(&scope) {
            self.states = snapshot.rows.into_iter().map(|row| (row.id, row.item.unlocked)).collect();
            self.scope = Some(scope);
            return Vec::new();
        }
        let mut unlocked = Vec::new();
        for row in snapshot.rows {
            let known = self.states.entry(row.id.clone()).or_insert(row.item.unlocked);
            if row.item.unlocked && !*known {
                *known = true;
                let event_id = achievement_event_id(b"aster-epic-achievement",
                    [scope.account.as_str(), scope.namespace.as_str(), scope.game.as_str(), row.id.as_str()]);
                unlocked.push((row.item, Some(event_id)));
            }
        }
        unlocked
    }
}
fn key(item: &Achievement) -> String {
    match item.provider_id.as_deref().filter(|id| !id.is_empty()) {
        Some(id) => format!("id:{id}"),
        None => format!("name:{}", item.name),
    }
}

#[derive(Default)]
struct Progress {
    steam_account: Option<u64>,
    known: HashSet<String>,
    locked: HashSet<String>,
    undated: HashSet<String>,
}

impl Progress {
    fn steam(&mut self, account: u64, list: Vec<Achievement>, started_at: i64, checked_at: i64) -> Vec<Achievement> {
        if self.steam_account != Some(account) {
            *self = Self { steam_account: Some(account), ..Self::default() };
        }
        // Legacy snapshots have no timestamps. Only a locked-to-unlocked transition
        // is evidence there. Never replay a dated historical unlock after a sync.
        let list = list.into_iter().filter(|item| {
            if !item.unlocked { return true; }
            if let Some(time) = item.unlocked_at {
                if time < started_at { self.known.insert(key(item)); }
                return (started_at..=checked_at).contains(&time);
            }
            true
        }).collect();
        self.observe(list, |item| item.unlocked_at.is_some(), false)
    }

    fn dated(&mut self, list: Vec<Achievement>, started_at: i64, checked_at: i64) -> Vec<Achievement> {
        self.observe(list, |item| item.unlocked_at.is_some_and(|time| (started_at..=checked_at).contains(&time)), true)
    }

    // Remember history silently, including an old unlock whose title is also used by a locked row.
    // Missing rows and late changes to artwork, language or timestamp cannot replay an unlock.
    fn observe(&mut self, list: Vec<Achievement>, in_session: impl Fn(&Achievement) -> bool, dated: bool) -> Vec<Achievement> {
        // Establish changes only across distinct snapshots. A locked and an old unlocked
        // row with the same fallback title in a single response is ambiguous.
        let mut locked = HashSet::new();
        let mut found = Vec::new();
        for item in list {
            let id = key(&item);
            if id == "name:" || self.known.contains(&id) { continue; }
            if !item.unlocked {
                if !self.undated.contains(&id) { locked.insert(id); }
            } else if self.locked.remove(&id) || in_session(&item) {
                self.undated.remove(&id);
                self.known.insert(id);
                found.push(item);
            } else if dated {
                // A timestamp can arrive late or lead the PC clock by a few seconds.
                self.undated.insert(id);
            } else {
                self.known.insert(id);
            }
        }
        self.locked.extend(locked.into_iter().filter(|id| !self.known.contains(id) && !self.undated.contains(id)));
        found
    }
}

fn running_since(state: &AppState, id: &str) -> Option<i64> {
    state.running.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|game| game.id == id && game.detected).map(|game| game.started_at)
}

fn provider(game: &Game) -> Option<&str> {
    match game.source.as_str() {
        "steam" | "epic" | "gog" | "xbox" | "ea" => Some(&game.source),
        "battlenet" if game.source_id.eq_ignore_ascii_case("wow") => Some(&game.source),
        "custom" => crate::achievement_links::notification_provider(game),
        _ => None,
    }
}

pub fn watch(app: &AppHandle, id: &str, started_at: i64) {
    let state = app.state::<AppState>();
    let Some(mut game) = crate::find_game(&state, id) else { return };
    // Andrea, 14 Dec: an achievement unlocked in Flycast gave no notification, and the log shows that no watch
    // started for that session. The remembered library can hold an emulated game without its console, and then
    // RetroAchievements was not recognised as the game's source: the console is read from the game itself.
    if game.source == "custom" && game.emulation_platform.is_none() {
        let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = user.custom.iter().find(|entry| entry.id == game.source_id) {
            game.emulation_platform = crate::emulators::game_emulation_platform(entry, &user.settings).map(str::to_owned);
            if game.emulated_title_path.is_none() { game.emulated_title_path = entry.rom_path.clone(); }
        }
    }
    // Andrea, 14 Dec: «su Flycast continuo a vedere la notifica dell'emulatore che si sovrappone a quella di
    // Aster, quindi o una o l'altra». Flycast has no setting that hides its own achievement notice, so for its
    // games Aster shows none.
    if provider(&game) == Some("retroachievements") {
        let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
        if crate::emulators::emulated_game_preset(&user, &game.source_id).as_deref() == Some("flycast") {
            crate::log::info(&format!("achievements: {id} runs in Flycast, which shows its own notices; Aster stays quiet"));
            return;
        }
    }
    if provider(&game).is_none() {
        if game.source == "custom" {
            crate::log::info(&format!("achievements: no notifications for {id} (console {:?})", game.emulation_platform));
        }
        return;
    }
    if !WATCHING.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_owned()) { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        observe(&app, game, started_at).await;
    });
}

fn steam_client_account(login: &mut crate::steam_local_stats::LoginCache, started_at: i64) -> Option<u64> {
    crate::steam_local_stats::active_user().map(u64::from).or_else(||
        login.account(started_at, || crate::library::steam::current_user().map(|(id, _)| id)))
}

fn steam_identity(accounts: &crate::store::Accounts, client: Option<u64>) -> crate::steam_local_stats::Identity {
    crate::steam_local_stats::Identity {
        client: client.filter(|id| *id != 0), linked: accounts.steam_account_id,
        linked_signed_in: accounts.steam_signed_in && client != Some(0),
    }
}

async fn observe(app: &AppHandle, game: Game, mut started_at: i64) {
    let Some(provider) = provider(&game) else { return };
    let mut progress = Progress::default();
    let mut ea_progress = EaProgress::default();
    let mut epic_progress = EpicProgress::default();
    let mut retro_seen = HashSet::new();
    let mut retro_issue: Option<String> = None;
    // Xbox Live's real-time feed of the game's achievements, followed for as long as this watch.
    let mut feed: Option<crate::xbox_rta::Feed> = None;
    let mut galaxy_feed: Option<(String, crate::external_stores::GogAchievementFeed)> = None;
    let mut stopped_at = None;
    let state = app.state::<AppState>();
    // Steam keeps every unlock in a file on this PC and writes it when it happens: that file is
    // read once a second. Without it (or for the other stores) the store's site is asked instead.
    let mut local = (game.source == "steam").then(|| {
        let root = crate::library::steam::steam_root()?;
        let dir = root.join("appcache").join("stats");
        let watch = crate::steam_local_stats::Watch::start(dir, game.source_id.parse().ok()?, None);
        let login = crate::steam_local_stats::LoginCache::new(root.join("config").join("loginusers.vdf"));
        Some((watch, login))
    }).flatten();
    let mut steam_seen = HashSet::new();
    let mut steam_fallback_at = Instant::now() + LOCAL_POLL * 3;
    let mut progress_owner = None;
    crate::log::info(&format!("achievements: watching {} ({}, {})", game.id, provider,
        if local.as_ref().is_some_and(|(watch, _)| watch.is_some()) { "this PC's Steam records when signed in" } else { "the store's site" }));

    loop {
        if let Some(current) = running_since(&state, &game.id) {
            if started_at != current {
                progress = Progress::default();
                steam_seen.clear();
                steam_fallback_at = Instant::now() + LOCAL_POLL * 3;
                retro_seen.clear();
                ea_progress.started(current);
                epic_progress = EpicProgress::default();
            }
            started_at = current;
            stopped_at = None;
        } else if stopped_at.get_or_insert_with(Instant::now).elapsed() >= SYNC_GRACE {
            let mut watching = WATCHING.lock().unwrap_or_else(|e| e.into_inner());
            if running_since(&state, &game.id).is_none() {
                watching.remove(&game.id);
                return;
            }
            continue;
        }

        if provider == "gog" {
            let account = state.user.lock().unwrap_or_else(|e| e.into_inner()).accounts.gog_galaxy_account.clone();
            if galaxy_feed.as_ref().map(|(linked, _)| linked) != account.as_ref() {
                galaxy_feed = match account {
                    Some(account) => crate::external_stores::watch_gog_achievements(&account, &game.source_id).await
                        .map(|watch| (account, watch)),
                    None => None,
                };
            }
        }

        let mut local_before_web = None;
        let steam = (provider == "steam").then(|| {
            let client = local.as_mut().and_then(|(_, login)| steam_client_account(login, started_at));
            let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
            let identity = steam_identity(&user.accounts, client);
            (crate::steam_local_stats::steam_language(&user.settings.language), identity)
        });
        if let (Some((language, identity)), Some((Some(watch), _))) = (steam, local.as_mut()) {
            let account = identity.local_account();
            watch.set_account(account);
            // Steam often downloads its first local schema after the web baseline.
            if let Some(account) = account {
                let found = watch.changed(language, started_at);
                if !found.is_empty() { crate::log::info(&format!("achievements: {} unlocked in {}", found.len(), game.id)); }
                for (item, time) in found {
                    let name = item.internal_name.unwrap_or_else(|| format!("slot:{}:{}", item.slot.0, item.slot.1));
                    let event = steam_event_id(account, &game.source_id, &name);
                    if !steam_seen.insert(event.clone()) { continue; }
                    let _ = app.emit("game-achievement-unlocked", Unlocked {
                        game_id: &game.id,
                        event_id: Some(&event),
                        game_title: &game.name,
                        provider: &game.source,
                        achievement_name: &item.name,
                        description: &item.description,
                        icon: item.icon.as_deref(),
                        unlocked_at: Some(time),
                    });
                }
                if !identity.can_read_web() || Instant::now() < steam_fallback_at || watch.readable() {
                    tokio::time::sleep(LOCAL_POLL).await;
                    continue;
                }
                local_before_web = Some(watch.stamps());
                steam_fallback_at = Instant::now() + POLL;
            }
        }

        let unlocked = if let Some((_, identity)) = steam {
            if !identity.can_read_web() {
                Vec::new()
            } else {
                match game.source_id.parse() {
                    Ok(appid) => match crate::accounts::steam_achievement_snapshot(app, appid).await {
                        Ok((account, list, true)) if !list.is_empty() => {
                            if running_since(&state, &game.id).is_some_and(|current| current != started_at) {
                                continue;
                            }
                            let client = local.as_mut().and_then(|(_, login)| steam_client_account(login, started_at));
                            let current = {
                                let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
                                steam_identity(&user.accounts, client)
                            };
                            if identity.accepts_web_reply(current, account) {
                                if local_before_web.as_deref().zip(local.as_ref().and_then(|(watch, _)| watch.as_ref()))
                                    .is_some_and(|(before, watch)| watch.changed_during_request(before)) {
                                    continue;
                                }
                                progress.steam(account, list, started_at, now()).into_iter().filter_map(|item| {
                                    let name = item.provider_id.as_deref().unwrap_or(&item.name);
                                    let event = steam_event_id(account, &game.source_id, name);
                                    steam_seen.insert(event.clone()).then_some((item, Some(event)))
                                }).collect()
                            } else {
                                Vec::new()
                            }
                        }
                        _ => Vec::new(),
                    },
                    Err(_) => Vec::new(),
                }
            }
        } else if provider == "retroachievements" {
            let answer = crate::achievement_links::retro_recent_unlocks(&state, &game, started_at, now()).await;
            if let Err(error) = &answer {
                if retro_issue.as_deref() != Some(error.as_str()) {
                    crate::log::info(&format!("achievements: RetroAchievements not read for {} ({error})", game.id));
                    retro_issue = Some(error.clone());
                }
            } else { retro_issue = None; }
            let account = state.user.lock().unwrap_or_else(|e| e.into_inner()).accounts.retro_user.to_lowercase();
            answer.unwrap_or_default().into_iter().filter_map(|(id, item)| {
                let event = achievement_event_id(b"aster-retro",
                    [account.as_str(), game.id.as_str(), id.to_string().as_str()]);
                retro_seen.insert(event.clone()).then_some((item, Some(event)))
            }).collect()
        } else if provider == "ea" {
            let offer = crate::ea_achievement_offer(&state, &game);
            let connection = crate::ea_library::connection_revision();
            match crate::ea_library::achievement_snapshot(app, &offer).await {
                Ok(snapshot) if running_since(&state, &game.id).is_none_or(|current| current == started_at)
                    && crate::ea_achievement_offer(&state, &game) == offer
                    && crate::ea_library::connection_revision() == connection
                    && state.user.lock().unwrap_or_else(|e| e.into_inner()).accounts.linked_catalogs.contains(crate::ea_library::LINKED)
                        => ea_progress.observe(offer, snapshot, started_at, now(), connection),
                _ => Vec::new(),
            }
        } else if provider == "epic" {
            match crate::external_stores::epic_achievement_snapshot(&state, &game).await {
                Ok(snapshot) if running_since(&state, &game.id).is_none_or(|current| current == started_at) => {
                    epic_progress.observe(snapshot)
                }
                _ => Vec::new(),
            }
        } else {
            let owner = || {
                let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
                match provider {
                    "gog" => user.accounts.gog_galaxy_account.clone().unwrap_or_default(),
                    "xbox" => user.accounts.xbox_gamertag.clone(),
                    _ => String::new(),
                }
            };
            let account = owner();
            let list = if provider == "xbox" {
                crate::get_achievements(app.clone(), app.state(), game.id.clone()).await
            } else {
                crate::store_achievement_list(app, &state, &game).await
            };
            match list {
                Ok(list) => {
                    // The first answer taught Aster the title's feed address.
                    if game.source == "xbox" && feed.is_none() { feed = Some(crate::xbox_rta::follow(app, &game.id)); }
                    if account != owner() || running_since(&state, &game.id).is_some_and(|start| start != started_at) {
                        continue;
                    }
                    if progress_owner.as_ref() != Some(&account) {
                        progress = Progress::default();
                        progress_owner = Some(account.clone());
                    }
                    progress.dated(list, started_at, now()).into_iter().map(|item| {
                        // Local console profiles may share a title. Include the earned time where
                        // no player account accompanies the trophy data.
                        let stamp = if account.is_empty() { item.unlocked_at.unwrap_or(started_at).to_string() } else { String::new() };
                        let event = achievement_event_id(b"aster-unlock",
                            [provider, game.id.as_str(), account.as_str(), key(&item).as_str(), stamp.as_str()]);
                        (item, Some(event))
                    }).collect()
                }
                Err(_) => Vec::new(),
            }
        };

        if !unlocked.is_empty() { crate::log::info(&format!("achievements: {} unlocked in {}", unlocked.len(), game.id)); }
        for (item, event_id) in unlocked {
            let _ = app.emit("game-achievement-unlocked", Unlocked {
                game_id: &game.id,
                event_id: event_id.as_deref(),
                game_title: &game.name,
                provider,
                achievement_name: &item.name,
                description: &item.description,
                // Web pictures, or the trophy pictures Aster keeps for emulated games (rpcs3_trophies.rs).
                icon: item.icon.as_deref().filter(|url| url.starts_with("https://") || crate::rpcs3_trophies::is_cached_icon(url)),
                unlocked_at: item.unlocked_at,
            });
        }
        let interval = if local_before_web.is_some() || steam.is_some_and(|(_, user)| !user.can_read_web()) { LOCAL_POLL } else if provider == "retroachievements" { RETRO_POLL } else if game.source == "custom" { EMULATOR_POLL } else { POLL };
        match (feed.as_ref(), galaxy_feed.as_mut()) {
            // An event on the feed means a change now: the list is read again once Xbox Live has it.
            (Some(feed), _) => tokio::select! {
                _ = tokio::time::sleep(interval) => {}
                _ = feed.wake.notified() => tokio::time::sleep(FEED_SETTLE).await,
            },
            (None, Some((_, galaxy))) => galaxy.wait(interval).await,
            (None, None) => tokio::time::sleep(interval).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn achievement(name: &str, unlocked: bool, unlocked_at: Option<i64>) -> Achievement {
        Achievement {
            provider_id: None,
            name: name.into(), description: String::new(), icon: None, unlocked, unlocked_at,
            rarity: None, gamerscore: None, progress: None, secret: false,
        }
    }

    #[test]
    fn steam_never_uses_a_lenders_progress_or_replays_the_same_web_and_local_notice() {
        let accounts = crate::store::Accounts { steam_signed_in: true, steam_account_id: Some(7), ..Default::default() };
        assert!(!steam_identity(&accounts, Some(8)).can_read_web());
        let signed_out = steam_identity(&accounts, Some(0));
        assert_eq!(signed_out.local_account(), None);
        assert!(!signed_out.can_read_web());
        let local = steam_event_id(8, "42", "Ach_22");
        assert_eq!(local, steam_event_id(76_561_197_960_265_736, "42", "Ach_22"));
        assert_ne!(local, steam_event_id(7, "42", "Ach_22"));
        assert_ne!(local, steam_event_id(8, "42", "Ach_23"));
    }

    #[test]
    fn steam_late_first_reply_recovers_current_unlocks_only() {
        let mut progress = Progress::default();
        let rows = vec![achievement("History", true, Some(9)), achievement("Now", true, Some(10)),
            achievement("Ahead", true, Some(13))];
        assert_eq!(progress.steam(7, rows.clone(), 10, 12), [rows[1].clone()]);
        assert_eq!(progress.steam(7, rows.clone(), 10, 13), [rows[2].clone()]);
        assert!(progress.steam(7, rows, 10, 14).is_empty());
    }

    #[test]
    fn steam_baselines_new_accounts_and_preserves_seen_unlocks_after_an_incomplete_response() {
        let mut progress = Progress::default();
        assert!(progress.steam(1, vec![achievement("Old", true, None), achievement("Next", false, None)], 10, 12).is_empty());
        assert!(progress.steam(1, vec![achievement("Old", false, None)], 10, 12).is_empty());
        let current = vec![achievement("Old", true, None), achievement("Next", true, None)];
        assert_eq!(progress.steam(1, current.clone(), 10, 12)[0].name, "Next");
        assert!(progress.steam(1, current.clone(), 10, 12).is_empty());
        assert!(progress.steam(2, current, 10, 12).is_empty());
    }

    #[test]
    fn late_time_recovers_and_ambiguous_names_do_not_unlock_history() {
        let mut progress = Progress::default();
        assert!(progress.dated(vec![achievement("Same", false, None), achievement("Same", true, Some(1)),
            achievement("Delayed", true, None), achievement("Future", true, Some(11))], 10, 10).is_empty());
        let next = vec![achievement("Same", true, Some(1)), achievement("Delayed", true, Some(10)),
            achievement("Future", true, Some(11))];
        assert_eq!(progress.dated(next.clone(), 10, 11).len(), 2);
        assert!(progress.dated(next, 10, 12).is_empty());
    }

    #[test]
    fn distinct_ids_survive_duplicate_titles_and_metadata_changes() {
        let mut progress = Progress::default();
        let mut old = achievement("Same", true, Some(1));
        old.provider_id = Some("1".into());
        let mut next = achievement("Same", false, None);
        next.provider_id = Some("2".into());
        let baseline = vec![old.clone(), next.clone()];
        assert!(progress.dated(baseline.clone(), 10, 12).is_empty());
        assert!(progress.dated(baseline, 10, 13).is_empty());
        next.unlocked = true;
        next.name = "Localized".into();
        assert_eq!(progress.dated(vec![next.clone()], 10, 14), vec![next.clone()]);
        next.icon = Some("changed".into());
        next.unlocked_at = Some(14);
        assert!(progress.dated(vec![old, next], 10, 15).is_empty());
    }

    #[test]
    fn a_dlc_unlock_with_the_base_games_title_is_announced_once() {
        let row = |id: &str, unlocked| Achievement { provider_id: Some(id.into()), ..achievement("Victory", unlocked, None) };
        let mut progress = Progress::default();
        assert!(progress.steam(7, vec![row("WIN", true), row("DLC1_WIN", false)], 10, 12).is_empty());
        let found = progress.steam(7, vec![row("WIN", true), row("DLC1_WIN", true)], 10, 13);
        assert_eq!(found.iter().map(|item| item.provider_id.as_deref()).collect::<Vec<_>>(), [Some("DLC1_WIN")]);
        assert!(progress.steam(7, vec![row("WIN", true), row("DLC1_WIN", true)], 10, 14).is_empty());
        // Each one gets its own notice id, so the local and web readers can't merge them.
        assert_ne!(steam_event_id(7, "42", "WIN"), steam_event_id(7, "42", "DLC1_WIN"));
    }

    #[test]
    fn dated_unlocks_omit_history_undated_results_and_repeated_observations() {
        let mut progress = Progress::default();
        let list = vec![
            achievement("Before", true, Some(9)),
            achievement("Unknown", true, None),
            achievement("New", true, Some(11)),
            achievement("Locked", false, Some(12)),
            achievement("Future", true, Some(20)),
        ];
        let found = progress.dated(list.clone(), 10, 15);
        assert_eq!(found.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["New"]);
        assert!(progress.dated(list, 10, 15).is_empty());
    }

    #[test]
    fn unlocks_after_the_first_answer_count_even_with_a_wrong_clock() {
        let mut progress = Progress::default();
        assert!(progress.dated(vec![achievement("Old", true, Some(1)), achievement("Next", false, None)], 1000, 1500).is_empty());
        // The store dates it well outside the session window (the PC clock is off).
        let found = progress.dated(vec![achievement("Old", true, Some(1)), achievement("Next", true, Some(50))], 1000, 1530);
        assert_eq!(found.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["Next"]);
        assert!(progress.dated(vec![achievement("Old", true, Some(1)), achievement("Next", true, Some(50))], 1000, 1560).is_empty());
    }
}
