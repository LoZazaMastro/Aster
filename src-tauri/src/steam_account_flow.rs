use super::{
    parse_steam_owned, parse_token, steam_achievement, steam_account_web, steam_progress,
    OwnedSteam, STEAM_EXPIRED, STEAM_NOT_SIGNED_IN, STEAM_NO_ANSWER,
};
use crate::model::{Achievement, Achievements};
use crate::store::{Accounts, AppState, Cache, UserData};
use serde_json::{json, Value};
use steam_account_web::{fields, Call, Site};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tauri::{AppHandle, Emitter, Manager, Url, WebviewUrl, WebviewWindowBuilder};

#[path = "steam_family.rs"]
mod family;
#[path = "steam_achievement_cache.rs"]
mod saved;
pub use family::{steam_family_activity, steam_friend_activity, steam_friends, SteamFriend};
pub(crate) use family::{friend_key as steam_friend_key, steam_friend_id};

type Identity = (bool, Option<u64>);
type Replies = Vec<Result<Vec<u8>, String>>;

pub(crate) fn identity(accounts: &Accounts) -> Identity {
    let id = accounts.steam_account_id.or_else(|| parse_token(&accounts.steam_token).map(|(id, _)| id));
    (accounts.steam_signed_in, id)
}

fn current(app: &AppHandle) -> Identity {
    identity(&app.state::<AppState>().user.lock().unwrap().accounts)
}

// A sign-in must not share the browser profile with a sign-out still clearing its cookies.
static SESSION_EDIT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

type Link = (Identity, u32);

fn link(accounts: &Accounts) -> Link {
    (identity(accounts), accounts.steam_revision)
}

fn current_link(app: &AppHandle) -> Link {
    link(&app.state::<AppState>().user.lock().unwrap().accounts)
}

fn persist_link(user: &mut UserData, id: Option<u64>, persist: impl FnOnce(&UserData) -> Result<(), String>) -> Result<bool, String> {
    let (before, revision) = link(&user.accounts);
    let changed = before.1 != id || (before.0 && id.is_none());
    let previous_tag = user.accounts.steam_catalog_tag;
    if changed {
        let mut tag = [0; 16];
        getrandom::getrandom(&mut tag).map_err(|_| "Could not save changes")?;
        user.accounts.steam_revision = revision.wrapping_add(1).max(1);
        user.accounts.steam_catalog_tag = Some(tag);
    }
    let old_token = std::mem::take(&mut user.accounts.steam_token);
    let old_id = std::mem::replace(&mut user.accounts.steam_account_id, id);
    user.accounts.steam_signed_in = id.is_some();
    if let Err(error) = persist(user) {
        user.accounts.steam_revision = revision;
        user.accounts.steam_catalog_tag = previous_tag;
        user.accounts.steam_signed_in = before.0;
        user.accounts.steam_account_id = old_id;
        user.accounts.steam_token = old_token;
        return Err(error);
    }
    Ok(changed)
}

fn save_link(app: &AppHandle, id: Option<u64>, expected: Option<Link>) -> Result<Option<u32>, String> {
    let state = app.state::<AppState>();
    let mut cache = state.cache.lock().unwrap();
    let mut user = state.user.lock().unwrap();
    if expected.is_some_and(|expected| expected != link(&user.accounts)) { return Ok(None); }
    if user.accounts.steam_signed_in == id.is_some() && user.accounts.steam_account_id == id && user.accounts.steam_token.is_empty() {
        return Ok(Some(user.accounts.steam_revision));
    }
    if persist_link(&mut user, id, |data| state.save_user_checked(data))? {
        family::clear_friends();
        reconcile_steam_catalog(&mut cache, &user.accounts);
        state.save_cache(&cache);
    }
    Ok(Some(user.accounts.steam_revision))
}

// user.json and cache.json are replaced independently. Never present an earlier
// player's catalog, even if a restored profile happens to have the same revision.
pub(crate) fn reconcile_steam_catalog(cache: &mut Cache, accounts: &Accounts) {
    let matches = cache.steam_revision == accounts.steam_revision
        && cache.steam_catalog_tag == accounts.steam_catalog_tag
        && (accounts.steam_revision == 0 || accounts.steam_catalog_tag.is_some());
    // Older versions could leave orphaned progress in a disconnected profile.
    let orphaned = !accounts.steam_signed_in && identity(accounts).1.is_none()
        && (!cache.owned_steam.is_empty() || cache.library.iter().any(|g| g.source == "steam" &&
            (!g.installed || g.achievements.is_some() || g.steam_family_copies != 0
                || g.steam_family_pool_size != 0 || g.steam_license_revoked)));
    if matches && !orphaned { return; }
    cache.owned_steam.clear();
    forget_steam_player(&mut cache.library);
    cache.steam_revision = accounts.steam_revision;
    cache.steam_catalog_tag = accounts.steam_catalog_tag;
}

fn forget_steam_player(games: &mut Vec<crate::model::Game>) {
    super::merge_steam(games, &[]);
    // Installed games remain on disk, but the outgoing player's progress
    // must not appear on the next account while its catalog loads.
    for game in games.iter_mut().filter(|game| game.source == "steam") {
        game.achievements = None;
        game.playtime_minutes = 0;
        game.last_played = None;
    }
}

fn explicitly_disconnected(link: Link) -> bool {
    matches!(link, ((false, None), 1..))
}

async fn read_linked(app: &AppHandle, site: Site, recover: bool, calls: Vec<Call>) -> Result<(u64, Replies), String> {
    static RECOVERY_TRIED: AtomicBool = AtomicBool::new(false);
    let start @ (before, _) = current_link(app);
    // An explicit disconnect is not a request to recover a legacy web session.
    if !before.0 && (!recover || explicitly_disconnected(start) || RECOVERY_TRIED.swap(true, Ordering::Relaxed)) {
        return Err(STEAM_NOT_SIGNED_IN.into());
    }
    let account = before.1.filter(|_| before.0);
    let (result, lost) = read_renewing(app, site, account, calls).await;
    match result {
        Ok((id, answers)) if save_link(app, Some(id), Some(start))?.is_some() => Ok((id, answers)),
        Ok(_) => Err(STEAM_NOT_SIGNED_IN.into()),
        Err(_) if !before.0 => Err(STEAM_NOT_SIGNED_IN.into()),
        Err(error) => {
            if error == STEAM_EXPIRED && (lost || matches!(site, Site::Store)) {
                let state = app.state::<AppState>();
                let mut user = state.user.lock().unwrap();
                if link(&user.accounts) == start {
                    // Retain the previous owner's ID until a new explicit sign-in.
                    user.accounts.steam_signed_in = false;
                    family::clear_friends();
                    state.save_user(&user);
                    // Told once, and only when Steam itself refused the saved sign-in.
                    if lost { let _ = app.emit("steam-sign-in-lost", ()); }
                }
            }
            Err(error)
        }
    }
}

/// One hidden read as `account`. A QR sign-in's web session has no refresh cookie of Steam's,
/// so when it has expired it is renewed once from that sign-in and the read is tried again.
/// Library, achievement, family and friends reads all come through here, so the session is
/// renewed in this one place only.
/// The flag is true when Steam itself refused the saved sign-in; deciding what that means for
/// the link is left to the caller.
async fn read_renewing(app: &AppHandle, site: Site, account: Option<u64>, calls: Vec<Call>)
    -> (Result<(u64, Replies), String>, bool)
{
    #[cfg(windows)]
    if let Some(id) = account {
        use crate::aurelia_steam::Renewal;
        let retry = calls.clone();
        let result = steam_account_web::read(app, site, false, account, calls).await;
        if !matches!(&result, Err(error) if error == STEAM_EXPIRED) { return (result, false); }
        return match crate::aurelia_steam::renew_web_session(app, id).await {
            Renewal::Renewed => (steam_account_web::read(app, site, false, account, retry).await, false),
            // Steam didn't answer: keep the sign-in and the last library, and say nothing.
            Renewal::Unavailable => (Err(STEAM_NO_ANSWER.into()), false),
            Renewal::Lost => (result, true),
            Renewal::NotLinked => (result, false),
        };
    }
    (steam_account_web::read(app, site, false, account, calls).await, false)
}

fn one_answer(mut replies: Replies) -> Result<Vec<u8>, String> {
    replies.pop().ok_or_else(|| STEAM_NO_ANSWER.to_string())?
}

fn library_calls() -> Result<Vec<Call>, String> {
    Ok(vec![Call::owned()?, Call::family()?])
}

// A family reply can arrive before Steam sets FullyInstalled. A local
// transfer keeps the same entitlement record without granting a new install.
fn pending_loans(previous: &[OwnedSteam], owned: &[OwnedSteam], local: &std::collections::HashSet<u32>)
    -> std::collections::HashSet<u32>
{
    let mut pending = previous.iter()
        .filter(|game| game.appid != 0 && (game.family_copies > 0 || game.license_revoked) && !local.contains(&game.appid))
        .map(|game| game.appid).collect::<std::collections::HashSet<_>>();
    for game in owned { pending.remove(&game.appid); }
    pending
}

fn steam_activity() -> impl Iterator<Item = u32> {
    crate::install::active().into_iter()
        .filter_map(|row| row.id.strip_prefix("steam:")?.parse::<u32>().ok())
}

fn loan_copies_on_disk(pending: std::collections::HashSet<u32>) -> Vec<u32> {
    use crate::library::steam;
    steam::app_manifest_locations().into_iter()
        .filter(|(id, _)| pending.contains(id))
        .filter_map(|(id, path)| {
            let record = steam::read_title_manifest(id, &path)?;
            (record.flags & 4 != 0 || record.transfer_phase().is_some()).then_some(id)
        }).collect()
}

async fn catalog(app: &AppHandle, id: u64, replies: Replies, scanned: &[crate::model::Game]) -> Result<Vec<OwnedSteam>, String> {
    let [games, membership]: [_; 2] = replies.try_into().map_err(|_| STEAM_NO_ANSWER)?;
    let mut owned = decode_owned(&games?)?;
    let (previous, mut installed) = {
        let state = app.state::<AppState>();
        let cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        if identity(&user.accounts) != (true, Some(id)) { return Err(STEAM_NOT_SIGNED_IN.into()); }
        let previous = cache.owned_steam.iter().filter(|g| g.family_copies > 0 || g.family_pool_size > 0
            || g.license_revoked).cloned().collect::<Vec<_>>();
        // A newly installed loan can be in this scan before it reaches the cache.
        let installed = cache.library.iter().chain(scanned).filter(|game| game.source == "steam" && game.installed)
            .filter_map(|game| game.source_id.parse::<u32>().ok()).collect::<std::collections::HashSet<_>>();
        (previous, installed)
    };
    installed.extend(steam_activity());
    let confirmed = family::extend(app, id, membership, &mut owned, &previous).await;
    if current(app) != (true, Some(id)) { return Err(STEAM_NOT_SIGNED_IN.into()); }
    installed.extend(steam_activity());
    let pending = pending_loans(&previous, &owned, &installed);
    if !pending.is_empty() {
        // After a restart a paused download can precede its Aster observer.
        let local = tauri::async_runtime::spawn_blocking(move || loan_copies_on_disk(pending))
            .await.map_err(|_| STEAM_NO_ANSWER)?;
        if current(app) != (true, Some(id)) { return Err(STEAM_NOT_SIGNED_IN.into()); }
        installed.extend(local);
        installed.extend(steam_activity());
    }
    family::track_revocations(&mut owned, &previous, &installed, confirmed);
    Ok(owned)
}

pub async fn steam_sign_in(app: &AppHandle) -> Result<(), String> {
    sign_in(app, None).await
}

/// Which way the current Steam sign-in was made (see Accounts::steam_qr).
fn remember_method(app: &AppHandle, by_qr: bool) {
    let state = app.state::<AppState>();
    let mut user = state.user.lock().unwrap();
    if user.accounts.steam_qr != by_qr {
        user.accounts.steam_qr = by_qr;
        state.save_user(&user);
    }
}

/// The QR sign-in carries this account's web session, so its download session can't be ended alone.
#[cfg(windows)]
pub(crate) fn signed_in_by_qr(accounts: &Accounts, account: Option<u64>) -> bool {
    accounts.steam_qr && account.is_some() && identity(accounts).1 == account
}

/// After the QR sign-in its cookie is already in the profile: read without a window, as that account.
#[cfg(windows)]
pub async fn steam_sign_in_as(app: &AppHandle, account: u64) -> Result<(), String> {
    sign_in(app, Some(account)).await.map_err(|error| {
        if error == STEAM_EXPIRED { crate::aurelia_steam::WEB_FAILED.to_owned() } else { error }
    })
}

async fn sign_in(app: &AppHandle, account: Option<u64>) -> Result<(), String> {
    let edit = SESSION_EDIT.try_lock().map_err(|_| STEAM_NO_ANSWER)?;
    let start = current_link(app);
    let (id, replies) = steam_account_web::read(app, Site::Store, account.is_none(), account, library_calls()?).await?;
    let revision = save_link(app, Some(id), Some(start))?.ok_or(STEAM_NOT_SIGNED_IN)?;
    remember_method(app, account.is_some());
    drop(edit);
    crate::log::info(if account.is_some() { "steam: signed in by QR" } else { "steam: signed in via the web session" });
    match catalog(app, id, replies, &[]).await {
        Ok(mut owned) => {
            let saved = {
                let state = app.state::<AppState>();
                let mut cache = state.cache.lock().unwrap();
                let user = state.user.lock().unwrap();
                let same = link(&user.accounts) == ((true, Some(id)), revision);
                if same {
                    carry_steam_achievements(&mut owned, &cache.owned_steam);
                    if user.settings.sources.steam { super::merge_steam(&mut cache.library, &owned); }
                    cache.owned_steam = owned;
                    state.save_cache(&cache);
                }
                same
            };
            if saved { tauri::async_runtime::spawn(refresh_steam_achievements(app.clone(), id)); }
        }
        Err(error) => crate::log::warn(&format!("steam: signed in, library sync will retry ({error})")),
    }
    Ok(())
}

pub async fn steam_owned(app: &AppHandle, scanned: &[crate::model::Game]) -> Result<(u64, Vec<OwnedSteam>), String> {
    let (id, replies) = read_linked(app, Site::Store, false, library_calls()?).await?;
    Ok((id, catalog(app, id, replies, scanned).await?))
}

fn decode_owned(bytes: &[u8]) -> Result<Vec<OwnedSteam>, String> {
    let mut games = Vec::new();
    let mut count = None;
    fields(bytes, |tag, wire| {
        match tag {
            8 => count = Some(wire.read_uint32()?),
            18 => games.push(wire.read_bytes()?),
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    let games = games.iter().map(|bytes| {
        let (mut appid, mut name, mut minutes, mut last_played) = (0, None, 0, 0);
        fields(bytes, |tag, wire| {
            match tag {
                8 => appid = wire.read_int32()?,
                18 => name = Some(wire.read_string()?),
                32 => minutes = wire.read_int32()?.max(0),
                88 => last_played = wire.read_uint32()?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok::<_, String>(json!({ "appid": appid, "name": name, "playtime_forever": minutes, "rtime_last_played": last_played }))
    }).collect::<Result<Vec<_>, _>>()?;
    parse_steam_owned(&json!({ "response": { "game_count": count, "games": games } }))
}

fn rows(bytes: &[u8], row_tag: u32) -> Result<Vec<Vec<u8>>, String> {
    let mut rows = Vec::new();
    fields(bytes, |tag, wire| {
        if tag != row_tag { return Ok(false); }
        rows.push(wire.read_bytes()?);
        Ok(true)
    })?;
    Ok(rows)
}

/// Fills in the player's achievement counts. A batch Steam doesn't answer, or answers with nothing,
/// leaves the counts the games already had: a timeout is not news that the progress is gone.
async fn steam_achievements(app: &AppHandle, account: u64, owned: &mut [OwnedSteam]) -> Result<(), String> {
    let ids: Vec<_> = owned.iter().filter(|game| game.minutes > 0 && game.family_copies == 0).map(|game| game.appid).collect();
    let mut unanswered = 0;
    for group in ids.chunks(400) {
        let batches: Vec<_> = group.chunks(100).collect();
        let calls = batches.iter().map(|ids| Call::progress(ids)).collect::<Result<_, _>>()?;
        let (id, replies) = read_linked(app, Site::Store, false, calls).await?;
        if id != account { return Err(STEAM_NOT_SIGNED_IN.into()); }
        let answered = replies.len();
        for (requested, reply) in batches.iter().zip(replies) {
            if !apply_progress(owned, requested, reply) { unanswered += requested.len(); }
        }
        unanswered += batches.iter().skip(answered).map(|batch| batch.len()).sum::<usize>();
    }
    if unanswered > 0 {
        return Err(format!("Steam did not return achievements for {unanswered} games; their last counts stay"));
    }
    Ok(())
}

/// Applies one batch reply. False when the reply can't be trusted, and nothing was changed.
fn apply_progress(owned: &mut [OwnedSteam], requested: &[u32], reply: Result<Vec<u8>, String>) -> bool {
    let Ok(progress) = reply.and_then(|bytes| decode_progress(&bytes)) else { return false };
    // Steam answers every app it was asked about, with a zero total when it has none.
    if progress.is_empty() && !requested.is_empty() { return false; }
    for game in owned.iter_mut().filter(|game| requested.contains(&game.appid)) {
        if let Some(found) = progress.get(&game.appid) { game.achievements = found.clone(); }
    }
    true
}

fn decode_progress(bytes: &[u8]) -> Result<HashMap<u32, Option<Achievements>>, String> {
    let mut progress = HashMap::new();
    for row in rows(bytes, 10)? {
        let (mut appid, mut unlocked, mut total) = (0, 0, 0);
        fields(&row, |tag, wire| {
            match tag {
                8 => appid = wire.read_uint32()?,
                16 => unlocked = wire.read_uint32()?,
                24 => total = wire.read_uint32()?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        if appid == 0 { continue; }
        progress.insert(appid, steam_progress(&json!({ "unlocked": unlocked, "total": total })));
    }
    Ok(progress)
}

/// A fresh owned list has no achievement counts yet. The player's own games keep the ones the cache
/// confirmed until Steam answers again. A loan never takes counts, and neither does a game that
/// was a loan before: the lender's progress is not the player's.
pub(crate) fn carry_steam_achievements(owned: &mut [OwnedSteam], previous: &[OwnedSteam]) {
    let known: HashMap<u32, &Achievements> = previous.iter()
        .filter(|game| game.family_copies == 0 && !game.license_revoked)
        .filter_map(|game| Some((game.appid, game.achievements.as_ref()?))).collect();
    for game in owned.iter_mut().filter(|game| game.family_copies == 0 && game.achievements.is_none()) {
        if let Some(found) = known.get(&game.appid) { game.achievements = Some((*found).clone()); }
    }
}

/// Writes what the achievement read found into the cached owned list and the library.
/// True when anything changed.
fn apply_steam_achievements(owned: &mut [OwnedSteam], library: &mut [crate::model::Game], fresh: &[OwnedSteam]) -> bool {
    let fresh: HashMap<u32, &Option<Achievements>> = fresh.iter().filter(|game| game.family_copies == 0)
        .map(|game| (game.appid, &game.achievements)).collect();
    let mut changed = false;
    for game in owned.iter_mut().filter(|game| game.family_copies == 0 && !game.license_revoked) {
        if let Some(found) = fresh.get(&game.appid).filter(|found| game.achievements != ***found) {
            game.achievements = (*found).clone();
            changed = true;
        }
    }
    for game in library.iter_mut().filter(|game| game.source == "steam" && game.steam_family_copies == 0 && !game.steam_license_revoked) {
        let Some(Some(found)) = game.source_id.parse::<u32>().ok().and_then(|id| fresh.get(&id)) else { continue };
        if game.achievements.as_ref() != Some(found) {
            game.achievements = Some(found.clone());
            changed = true;
        }
    }
    changed
}

/// Reads achievement counts after the library has been saved, so a slow or failed read never
/// holds the library back. Whatever Steam answered is written to the cache, then the library
/// is read again by the interface.
/// The counts of every game come in one hidden window (up to 400 games, 100 to a call, the calls
/// in parallel), so one read at a time is enough. A request made while one runs is not dropped:
/// the read runs once more after it, for the latest account, so a game just played never keeps
/// its old count.
pub async fn refresh_steam_achievements(app: AppHandle, account: u64) {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    static AGAIN: AtomicBool = AtomicBool::new(false);
    static ACCOUNT: AtomicU64 = AtomicU64::new(0);
    ACCOUNT.store(account, Ordering::Release);
    AGAIN.store(true, Ordering::Release);
    if RUNNING.swap(true, Ordering::AcqRel) { return; }
    // Frees the turn if the read is dropped halfway; a finished loop frees it itself.
    struct Turn(bool);
    impl Drop for Turn {
        fn drop(&mut self) { if self.0 { RUNNING.store(false, Ordering::Release); } }
    }
    let mut turn = Turn(true);
    loop {
        while AGAIN.swap(false, Ordering::AcqRel) {
            refresh_counts(&app, ACCOUNT.load(Ordering::Acquire)).await;
        }
        RUNNING.store(false, Ordering::Release);
        turn.0 = false;
        // A request that came just as the loop ended is not lost.
        if !AGAIN.load(Ordering::Acquire) || RUNNING.swap(true, Ordering::AcqRel) { break; }
        turn.0 = true;
    }
}

async fn refresh_counts(app: &AppHandle, account: u64) {
    let (revision, mut list) = {
        let state = app.state::<AppState>();
        let cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        if identity(&user.accounts) != (true, Some(account)) { return; }
        (user.accounts.steam_revision, cache.owned_steam.clone())
    };
    if let Err(error) = steam_achievements(app, account, &mut list).await {
        crate::log::warn(&format!("steam achievements: {error}"));
    }
    let changed = {
        let state = app.state::<AppState>();
        let mut cache = state.cache.lock().unwrap();
        let user = state.user.lock().unwrap();
        if link(&user.accounts) != ((true, Some(account)), revision) { return; }
        let cache = &mut *cache;
        let changed = apply_steam_achievements(&mut cache.owned_steam, &mut cache.library, &list);
        if changed { state.save_cache(cache); }
        changed
    };
    if changed { let _ = app.emit("linked-library-refreshed", ()); }
}

pub async fn steam_achievement_list(app: &AppHandle, appid: u32) -> Result<Vec<Achievement>, String> {
    match steam_account_web::in_front(achievement_snapshot(app, appid, true)).await {
        Ok((id, list, confirmed)) if current(app) == (true, Some(id)) => {
            let list = player_achievements(list, confirmed)?;
            if confirmed { saved::save_list(id, appid, &list); }
            Ok(list)
        }
        Ok(_) => Err(STEAM_NOT_SIGNED_IN.into()),
        Err(error) => {
            if (error == STEAM_NO_ANSWER || error == super::STEAM_TOO_LONG
                || error == STEAM_NOT_SIGNED_IN || error == STEAM_EXPIRED)
                && store_confirms_no_achievements(appid).await
            {
                return Ok(Vec::new());
            }
            Err(error)
        }
    }
}

// The list API has no catalog-only state. A schema without the player's
// result must not replace the last known progress with zero unlocks.
fn player_achievements(list: Vec<Achievement>, confirmed: bool) -> Result<Vec<Achievement>, String> {
    if confirmed || list.is_empty() { Ok(list) } else { Err(STEAM_NO_ANSWER.into()) }
}

async fn store_confirms_no_achievements(appid: u32) -> bool {
    let request = crate::art::client()
        .get("https://store.steampowered.com/api/appdetails")
        .query(&[("appids", appid.to_string())])
        .timeout(std::time::Duration::from_secs(3));
    crate::art::get_json(request).await.is_some_and(|page| no_achievements(appid, &page))
}

fn no_achievements(appid: u32, page: &Value) -> bool {
    let entry = &page[appid.to_string()];
    let data = &entry["data"];
    if entry["success"] != true || data["steam_appid"] != appid || data["type"] != "game" {
        return false;
    }
    // Steam omits the achievement section for games without category 22.
    let Some(categories) = data["categories"].as_array() else { return false };
    !categories.is_empty()
        && categories.iter().all(|category| category["id"].as_u64().is_some_and(|id| id != 22))
        && (data.get("achievements").is_none() || data["achievements"]["total"] == 0)
}

pub(crate) async fn steam_achievement_snapshot(app: &AppHandle, appid: u32) -> Result<(u64, Vec<Achievement>, bool), String> {
    achievement_snapshot(app, appid, false).await
}

/// The player's last confirmed list for a game, shown while Steam is asked again. Without one,
/// Steam's own files on this PC stand in, but only when they agree with the counts Steam last
/// confirmed: they may be behind a game played on another device.
pub(crate) fn cached_steam_achievements(app: &AppHandle, appid: u32, confirmed: Option<&Achievements>) -> Option<Vec<Achievement>> {
    let (true, Some(account)) = current(app) else { return None };
    saved::list(account, appid).or_else(|| {
        let confirmed = confirmed?;
        let list = crate::steam_local_stats::local_list(appid, account)?;
        let unlocked = list.iter().filter(|item| item.unlocked).count() as u32;
        (confirmed.unlocked == unlocked && confirmed.total == list.len() as u32).then_some(list)
    })
}

async fn achievement_snapshot(app: &AppHandle, appid: u32, recover: bool) -> Result<(u64, Vec<Achievement>, bool), String> {
    match snapshot_from(app, appid, recover, true).await? {
        Some(found) => Ok(found),
        // The saved definitions are older than the player's record: read them from Steam.
        None => snapshot_from(app, appid, recover, false).await?.ok_or_else(|| STEAM_NO_ANSWER.into()),
    }
}

/// Definitions saved in the last hours are used without the store read, so a page waits for one
/// hidden window instead of two. Older ones stand in only when Steam doesn't answer.
async fn saved_or_read_definitions(app: &AppHandle, appid: u32, recover: bool, use_saved: bool) -> Result<(Option<u64>, Vec<u8>), String> {
    let kept = if use_saved { saved::schema(appid) } else { None };
    if let Some((bytes, _)) = kept.as_ref().filter(|(_, age)| *age < saved::SCHEMA_FRESH) {
        return Ok((None, bytes.clone()));
    }
    let read = read_linked(app, Site::Store, recover, vec![Call::schema(appid)?]).await
        .and_then(|(id, reply)| Ok((id, one_answer(reply)?)));
    match read {
        Ok((id, bytes)) => {
            if !rows(&bytes, 10)?.is_empty() { saved::save_schema(appid, &bytes); }
            Ok((Some(id), bytes))
        }
        Err(error) if error == STEAM_NO_ANSWER || error == super::STEAM_TOO_LONG => match kept {
            Some((bytes, _)) => Ok((None, bytes)),
            None => Err(error),
        },
        Err(error) => Err(error),
    }
}

/// None when saved definitions turned out older than the player's record.
async fn snapshot_from(app: &AppHandle, appid: u32, recover: bool, use_saved: bool)
    -> Result<Option<(u64, Vec<Achievement>, bool)>, String>
{
    let (id, schema) = saved_or_read_definitions(app, appid, recover, use_saved).await?;
    // Without the store read, the sign-in recovery belongs to the first community read.
    let mut recover = recover && id.is_none();
    let definitions = match rows(&schema, 10) {
        Ok(definitions) => definitions,
        // A saved copy that no longer reads is dropped and asked for again.
        Err(_) if id.is_none() => {
            saved::forget_schema(appid);
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if definitions.is_empty() {
        // Saved definitions are never empty: only Steam's own answer says a game has none.
        return id.map(|id| Some((id, Vec::new(), false))).ok_or_else(|| STEAM_NO_ANSWER.into());
    }
    let mut records = Vec::with_capacity(definitions.len());
    for row in definitions {
        let mut achievement = serde_json::Map::new();
        fields(&row, |tag, wire| {
            let (key, value) = match tag {
                10 => ("name", wire.read_string()?.into()),
                18 => ("localized_name", wire.read_string()?.into()),
                26 => ("localized_desc", wire.read_string()?.into()),
                34 => ("icon", wire.read_string()?.into()),
                42 => ("icon_gray", wire.read_string()?.into()),
                48 => ("hidden", wire.read_bool()?.into()),
                58 => ("player_percent_unlocked", wire.read_string()?.into()),
                64 => ("internal_key", wire.read_uint32()?.into()),
                _ => return Ok(false),
            };
            achievement.insert(key.into(), value);
            Ok(true)
        })?;
        records.push(Value::Object(achievement));
    }

    // Both calls must refer to the player, never the lender of a family copy.
    // The full response is keyed by achievement, even for games reusing one icon.
    if records.iter().all(|row| row["internal_key"].is_u64()) {
        let (player, result) = read_linked(app, Site::Community, recover, vec![Call::user_achievements(appid)?]).await?;
        recover = false;
        if id.is_some_and(|id| id != player) { return Err(STEAM_EXPIRED.into()); }
        if let Ok(bytes) = one_answer(result) {
            if id.is_none() && schema_hash(&schema, 32)?.zip(schema_hash(&bytes, 24)?).is_some_and(|(a, b)| a != b) {
                saved::forget_schema(appid);
                return Ok(None);
            }
            if let Some(list) = keyed_achievements(appid, &records, &schema, &bytes)? {
                return Ok(Some((player, list, true)));
            }
        }
    }
    let (community_id, earned) = read_linked(app, Site::Community, recover, vec![Call::earned(appid)?]).await?;
    if id.is_some_and(|id| id != community_id) { return Err(STEAM_EXPIRED.into()); }
    let (list, confirmed) = legacy_snapshot(appid, &records, &one_answer(earned)?)?;
    Ok(Some((community_id, list, confirmed)))
}

fn legacy_snapshot(appid: u32, records: &[Value], bytes: &[u8]) -> Result<(Vec<Achievement>, bool), String> {
    let (confirmed, icons) = decode_earned(appid, bytes)?;
    let list = legacy_achievements(appid, records, &icons);
    // Shared or missing artwork may leave earned rows unresolved. Only
    // display a personal count if each reported unlock matched one row.
    let complete = confirmed && list.iter().filter(|item| item.unlocked).count() == icons.len();
    Ok((list, complete))
}

fn legacy_achievements(appid: u32, records: &[Value], earned: &[(String, String)]) -> Vec<Achievement> {
    // Older responses have no internal key. Disambiguate repeated artwork by
    // title and leave a match unresolved if the response still fits two rows.
    let mut candidates = HashMap::<&str, Vec<usize>>::new();
    for (index, row) in records.iter().enumerate() {
        if let Some(icon) = row["icon"].as_str().filter(|s| !s.is_empty()) {
            candidates.entry(icon).or_default().push(index);
        }
    }
    let mut unlocked = vec![false; records.len()];
    for (icon, name) in earned {
        let Some(indices) = candidates.get(icon.as_str()) else { continue };
        let mut matches = indices.iter().copied().filter(|&i| indices.len() == 1
            || !name.is_empty() && records[i]["localized_name"].as_str() == Some(name.as_str()));
        if let (Some(index), None) = (matches.next(), matches.next()) { unlocked[index] = true; }
    }
    let mut list = Vec::new();
    for (row, got) in records.iter().zip(unlocked) {
        let icon = row["icon"].as_str().unwrap_or_default();
        if let Some(item) = steam_achievement(appid, row, &[if got { icon } else { "" }]) {
            list.push(item);
        }
    }
    list.sort_by_key(|item| !item.unlocked);
    list
}

fn schema_hash(bytes: &[u8], field: u32) -> Result<Option<u32>, String> {
    let mut value = None;
    fields(bytes, |tag, wire| {
        if tag != field { return Ok(false); }
        value = Some(wire.read_uint32()?);
        Ok(true)
    })?;
    Ok(value)
}

fn keyed_achievements(appid: u32, definitions: &[Value], schema: &[u8], bytes: &[u8]) -> Result<Option<Vec<Achievement>>, String> {
    if schema_hash(schema, 32)?.zip(schema_hash(bytes, 24)?).is_some_and(|(a, b)| a != b) {
        return Ok(None);
    }
    let mut state = HashMap::new();
    for row in rows(bytes, 10)? {
        let (mut key, mut unlocked, mut time) = (None, false, None);
        fields(&row, |tag, wire| {
            match tag {
                8 => key = Some(u64::from(wire.read_uint32()?)),
                16 => unlocked = wire.read_bool()?,
                29 => time = Some(i64::from(wire.read_fixed32()?)).filter(|&t| t > 0),
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        let Some(key) = key else { return Ok(None) };
        if state.insert(key, (unlocked, time)).is_some() { return Ok(None); }
    }
    if state.is_empty() { return Ok(None); }
    let mut list = Vec::with_capacity(definitions.len());
    for row in definitions {
        let Some(key) = row["internal_key"].as_u64() else { return Ok(None) };
        let (unlocked, time) = state.remove(&key).unwrap_or_default();
        let icon = row["icon"].as_str().unwrap_or_default();
        if let Some(mut item) = steam_achievement(appid, row, &[if unlocked { icon } else { "" }]) {
            if row["name"].as_str().is_none_or(str::is_empty) { item.provider_id = Some(format!("steam:{key}")); }
            if unlocked {
                item.unlocked = true;
                item.secret = false;
                item.unlocked_at = time;
            }
            list.push(item);
        }
    }
    if !state.is_empty() || list.is_empty() { return Ok(None); }
    list.sort_by_key(|item| !item.unlocked);
    Ok(Some(list))
}

fn decode_earned(appid: u32, bytes: &[u8]) -> Result<(bool, Vec<(String, String)>), String> {
    let mut result = None;
    for row in rows(bytes, 10)? {
        let mut id = 0;
        let mut achievements = Vec::new();
        fields(&row, |tag, wire| {
            match tag {
                8 => id = wire.read_uint32()?,
                26 => achievements.push(wire.read_bytes()?),
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        if id != appid { continue; }
        if result.is_some() { return Ok((false, Vec::new())); }
        let mut icons = Vec::new();
        for achievement in achievements {
            let (mut icon, mut name) = (String::new(), String::new());
            fields(&achievement, |tag, wire| {
                match tag {
                    26 => name = wire.read_string()?,
                    42 => icon = wire.read_string()?,
                    _ => return Ok(false),
                }
                Ok(true)
            })?;
            if icon.is_empty() { return Ok((false, Vec::new())); }
            icons.push((icon, name));
        }
        result = Some(icons);
    }
    Ok((result.is_some(), result.unwrap_or_default()))
}

pub async fn steam_sign_out(app: &AppHandle) -> Result<(), String> {
    let _edit = SESSION_EDIT.try_lock().map_err(|_| STEAM_NO_ANSWER)?;
    save_link(app, None, None)?;
    remember_method(app, false);
    // The second sign-in, for installs without the Steam window, ends with this one.
    #[cfg(windows)]
    crate::aurelia_steam::forget();
    for label in [steam_account_web::LOGIN, steam_account_web::STORE_READ, steam_account_web::COMMUNITY_READ] {
        if let Some(window) = app.get_webview_window(label) { let _ = window.destroy(); }
    }
    let mut builder = WebviewWindowBuilder::new(app, "steam-signout", WebviewUrl::External(Url::parse("about:blank").unwrap()))
        .data_directory(crate::paths::get().main_webview().to_path_buf()).visible(false);
    if let Some(args) = crate::login_window::browser_args(app) {
        builder = builder.additional_browser_args(args);
    }
    if let Ok(window) = builder.build() {
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _ = window.clear_all_browsing_data();
            let _ = window.close();
        }).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoked_during_transfer_stays_hidden_until_the_files_arrive() {
        let loan = OwnedSteam { appid: 42, family_copies: 1, family_scope: Some("family".into()), ..Default::default() };
        let empty = std::collections::HashSet::new();
        let pending = std::collections::HashSet::from([42]);
        let old = std::slice::from_ref(&loan);
        assert_eq!(pending_loans(old, &[], &empty), pending);
        assert!(pending_loans(old, old, &empty).is_empty());
        assert!(pending_loans(old, &[], &pending).is_empty());
        let mut removed = Vec::new();
        family::track_revocations(&mut removed, old, &pending, true);
        let mut games = Vec::new();
        crate::accounts::merge_steam(&mut games, &removed);
        assert!(games.is_empty());
        let mut local = crate::model::Game::new("steam", "42", "Fixture", crate::model::Launch::Uri {
            uri: "steam://rungameid/42".to_owned(),
        });
        local.installed = true;
        games.push(local);
        crate::accounts::merge_steam(&mut games, &removed);
        assert!(games[0].steam_license_revoked);
        crate::accounts::merge_steam(&mut games, old);
        assert!(!games[0].steam_license_revoked);
        assert_eq!(games[0].steam_family_copies, 1);
    }

    fn borrowed_catalog() -> Cache {
        let mut cache = Cache::default();
        for appid in [42, 43] {
            cache.owned_steam.push(OwnedSteam {
                appid, name: "Loan".into(), minutes: 99, family_scope: Some("example".into()),
                family_copies: 1, family_pool_size: 1,
                achievements: Some(Achievements { unlocked: 2, total: 3, ..Default::default() }),
                ..Default::default()
            });
        }
        crate::accounts::merge_steam(&mut cache.library, &cache.owned_steam);
        cache.library[0].installed = true;
        cache
    }

    #[test]
    fn a_profile_signed_in_with_1_0_0_keeps_its_sign_in_and_catalog() {
        // user.json as 1.0.0 wrote it: no revision, no catalog tag, no sign-in method.
        let user: UserData = serde_json::from_str(
            r#"{"accounts":{"steamSignedIn":true,"steamAccountId":76561197960287930,"steamToken":""}}"#).unwrap();
        assert_eq!(identity(&user.accounts), (true, Some(76561197960287930)));
        assert_eq!(user.accounts.steam_revision, 0);
        assert!(!user.accounts.steam_qr);
        let mut cache = borrowed_catalog();
        reconcile_steam_catalog(&mut cache, &user.accounts);
        assert_eq!(cache.owned_steam.len(), 2);
        assert!(cache.library.iter().any(|game| game.achievements.is_some()));
        #[cfg(windows)]
        assert!(!signed_in_by_qr(&user.accounts, Some(76561197960287930)));
        let saved = serde_json::to_value(&user.accounts).unwrap();
        assert!(saved.get("steamQr").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn only_the_qr_sign_in_of_the_same_account_holds_the_download_session() {
        let mut accounts = Accounts { steam_signed_in: true, steam_account_id: Some(7), steam_qr: true, ..Default::default() };
        assert!(signed_in_by_qr(&accounts, Some(7)));
        assert!(!signed_in_by_qr(&accounts, Some(8)));
        assert!(!signed_in_by_qr(&accounts, None));
        accounts.steam_qr = false;
        assert!(!signed_in_by_qr(&accounts, Some(7)));
    }

    #[test]
    fn interrupted_steam_relink_drops_the_old_family_catalog_on_restart() {
        let mut user = UserData::default();
        user.accounts.steam_signed_in = true;
        user.accounts.steam_account_id = Some(7);
        let mut old = borrowed_catalog();
        reconcile_steam_catalog(&mut old, &user.accounts);
        assert_eq!(old.owned_steam.len(), 2);
        let mut other = old.library[0].clone();
        other.source = "xbox".into();
        old.library.push(other);
        assert!(persist_link(&mut user, Some(8), |_| Ok(())).unwrap());
        reconcile_steam_catalog(&mut old, &user.accounts);
        assert!(old.owned_steam.is_empty());
        assert_eq!(old.library.len(), 2);
        let installed = &old.library[0];
        assert!(installed.installed && installed.achievements.is_none());
        assert_eq!((installed.playtime_minutes, installed.last_played), (0, None));
        assert_eq!((installed.steam_family_copies, installed.steam_family_pool_size), (0, 0));
        assert!(old.library[1].achievements.is_some());
        assert_eq!(old.steam_revision, 1);
        assert_eq!(old.steam_catalog_tag, user.accounts.steam_catalog_tag);
    }

    #[test]
    fn equal_revisions_from_different_steam_profiles_do_not_match() {
        let mut a = UserData::default();
        let mut b = UserData::default();
        persist_link(&mut a, Some(7), |_| Ok(())).unwrap();
        persist_link(&mut b, Some(8), |_| Ok(())).unwrap();
        let mut old = borrowed_catalog();
        old.steam_revision = a.accounts.steam_revision;
        old.steam_catalog_tag = a.accounts.steam_catalog_tag;
        assert_eq!(old.steam_revision, b.accounts.steam_revision);
        reconcile_steam_catalog(&mut old, &b.accounts);
        assert!(old.owned_steam.is_empty());
        assert!(old.library[0].achievements.is_none());
    }

    #[test]
    fn steam_link_rollback_expiration_and_reconnection_keep_the_correct_revision() {
        let mut user = UserData::default();
        assert!(!explicitly_disconnected(link(&user.accounts)));
        persist_link(&mut user, Some(7), |_| Ok(())).unwrap();
        let first = link(&user.accounts);
        let tag = user.accounts.steam_catalog_tag;
        assert!(persist_link(&mut user, Some(8), |_| Err("disk".into())).is_err());
        assert_eq!(link(&user.accounts), first);
        assert_eq!(user.accounts.steam_catalog_tag, tag);
        user.accounts.steam_signed_in = false;
        let mut cache = borrowed_catalog();
        cache.steam_revision = first.1;
        cache.steam_catalog_tag = tag;
        reconcile_steam_catalog(&mut cache, &user.accounts);
        assert_eq!(cache.owned_steam.len(), 2);
        assert!(!persist_link(&mut user, Some(7), |_| Ok(())).unwrap());
        assert_eq!(link(&user.accounts), first);
        assert!(persist_link(&mut user, None, |_| Ok(())).unwrap());
        assert!(explicitly_disconnected(link(&user.accounts)));
        assert!(persist_link(&mut user, Some(7), |_| Ok(())).unwrap());
        assert_eq!(link(&user.accounts), (first.0, first.1 + 2));
        assert_ne!(link(&user.accounts), first);
        user.accounts.steam_revision = u32::MAX;
        assert!(persist_link(&mut user, Some(8), |_| Ok(())).unwrap());
        assert_eq!(user.accounts.steam_revision, 1);
        reconcile_steam_catalog(&mut cache, &user.accounts);
        assert!(cache.owned_steam.is_empty());
    }

    #[test]
    fn a_different_player_never_inherits_cached_progress_on_an_installed_loan() {
        use crate::model::{Game, Launch};
        let mut game = Game::new("steam", "42", "Shared", Launch::Uri { uri: "steam://rungameid/42".into() });
        game.installed = true;
        game.steam_family_copies = 1;
        game.achievements = Some(Achievements { unlocked: 5, total: 10, percent: 50, ..Default::default() });
        let mut games = vec![game];
        forget_steam_player(&mut games);
        assert_eq!(games.len(), 1);
        assert!(games[0].installed);
        assert_eq!(games[0].steam_family_copies, 0);
        assert!(games[0].achievements.is_none());
    }

    #[test]
    fn first_sign_in_and_later_catalog_reads_request_ownership_and_membership_together() {
        let calls = serde_json::to_value(library_calls().unwrap()).unwrap();
        assert_eq!(calls[0]["method"], "GetOwnedGames");
        assert_eq!(calls[1]["method"], "GetFamilyGroupForUser");
        assert_eq!(calls[1]["accountScoped"], true);
        assert_eq!(calls[1]["input"], "EAE=");
    }

    #[test]
    fn only_a_complete_matching_store_entry_can_confirm_missing_achievements() {
        let mut page = json!({"42":{"success":true,"data":{"type":"game","steam_appid":42,"categories":[{"id":2}]}}});
        assert!(no_achievements(42, &page));
        assert!(!no_achievements(43, &page));
        page["42"]["data"]["achievements"] = json!({"total":51});
        assert!(!no_achievements(42, &page));
        page["42"]["data"]["achievements"] = json!({"total":0});
        for categories in [json!([{"id":22}]), json!([]), json!([{}]), Value::Null] {
            page["42"]["data"]["categories"] = categories;
            assert!(!no_achievements(42, &page));
        }
    }

    #[test]
    fn reads_steam_browser_owned_games_and_rejects_truncation() {
        let body = [8, 1, 18, 12, 8, 42, 18, 4, b'T', b'e', b's', b't', 32, 9, 88, 6];
        let games = decode_owned(&body).unwrap();
        assert_eq!((games[0].appid, games[0].name.as_str(), games[0].minutes, games[0].last_played), (42, "Test", 9, 6));
        assert!(decode_owned(&body[..body.len() - 1]).is_err());
        assert!(decode_owned(&[8, 1]).is_err());
        assert!(decode_owned(&[8, 0]).unwrap().is_empty());
    }

    #[test]
    fn steam_user_achievements_use_player_scope_and_the_game_id() {
        let call = serde_json::to_value(Call::user_achievements(42).unwrap()).unwrap();
        assert_eq!(call["method"], "GetUserAchievements");
        assert_eq!(call["accountScoped"], true);
        assert_eq!(call["input"], "ECo=");
    }

    #[test]
    fn steam_shared_artwork_is_not_an_achievement_id() {
        let records = [
            json!({"internal_key":1, "name":"api_a", "localized_name":"First", "icon":"x"}),
            json!({"internal_key":2, "name":"api_b", "localized_name":"Second", "icon":"x"}),
        ];
        let reply = [24, 5, 10, 9, 8, 2, 16, 1, 29, 1, 2, 3, 4];
        let list = keyed_achievements(42, &records, &[32, 5], &reply).unwrap().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].provider_id.as_deref(), Some("api_b"));
        assert!(list[0].unlocked && !list[1].unlocked);
        assert_eq!(list[0].unlocked_at, Some(0x04030201));
        assert!(keyed_achievements(42, &records, &[32, 6], &reply).unwrap().is_none());
        assert!(keyed_achievements(42, &records, &[], &reply[..9]).is_err());
        assert!(keyed_achievements(42, &records, &[], &[10, 2, 8, 3]).unwrap().is_none());
        let legacy = legacy_achievements(42, &records, &[("x".into(), "Second".into())]);
        assert_eq!(legacy[0].provider_id.as_deref(), Some("api_b"));
        assert!(legacy[0].unlocked && !legacy[1].unlocked);
        assert!(!legacy_achievements(42, &records, &[("x".into(), String::new())]).iter().any(|a| a.unlocked));
    }

    #[test]
    fn steam_legacy_counts_require_a_unique_player_record_and_matched_unlocks() {
        let records = [
            json!({"localized_name":"First", "icon":"x"}),
            json!({"localized_name":"Second", "icon":"x"}),
            json!({"localized_name":"Third", "icon":"y"}),
        ];
        let read = |bytes: &[u8]| {
            let (list, confirmed) = legacy_snapshot(42, &records, bytes)?;
            player_achievements(list, confirmed)
        };
        let empty = read(&[10, 2, 8, 42]).unwrap();
        assert_eq!(empty.len(), 3);
        assert!(empty.iter().all(|item| !item.unlocked));
        let one = read(&[10, 7, 8, 42, 26, 3, 42, 1, b'y']).unwrap();
        assert_eq!(one.iter().filter(|item| item.unlocked).count(), 1);
        assert_eq!(one[0].name, "Third");
        assert_eq!(one[0].unlocked_at, None);
        for bytes in [
            &[][..], &[10, 2, 8, 43], &[10, 2, 8, 42, 10, 2, 8, 42],
            &[10, 4, 8, 42, 26, 0],
            &[10, 7, 8, 42, 26, 3, 42, 1, b'x'],
            &[10, 7, 8, 42, 26, 3, 42, 1, b'z'],
            &[10, 12, 8, 42, 26, 3, 42, 1, b'y', 26, 3, 42, 1, b'y'],
        ] {
            assert_eq!(read(bytes).unwrap_err(), STEAM_NO_ANSWER);
        }
        assert!(player_achievements(Vec::new(), false).unwrap().is_empty());
    }

    #[test]
    fn steam_browser_distinguishes_zero_unlocks_from_missing_progress() {
        assert_eq!(decode_earned(42, &[10, 2, 8, 42]).unwrap(), (true, Vec::new()));
        assert_eq!(decode_earned(42, &[10, 2, 8, 43]).unwrap(), (false, Vec::new()));
        assert_eq!(decode_earned(42, &[10, 7, 8, 42, 26, 3, 42, 1, b'a']).unwrap(), (true, vec![("a".into(), String::new())]));
        assert_eq!(decode_progress(&[10, 6, 8, 42, 16, 1, 24, 3]).unwrap()[&42].as_ref().unwrap().percent, 33);
        assert_eq!(decode_progress(&[10, 6, 8, 42, 16, 0, 24, 0]).unwrap()[&42], None);
    }

    fn counts(unlocked: u32, total: u32) -> Option<Achievements> {
        steam_progress(&json!({ "unlocked": unlocked, "total": total }))
    }

    #[test]
    fn a_timeout_keeps_the_confirmed_achievement_counts() {
        let previous = [
            OwnedSteam { appid: 42, minutes: 10, achievements: counts(2, 4), ..Default::default() },
            OwnedSteam { appid: 43, minutes: 10, achievements: counts(1, 9), ..Default::default() },
        ];
        let mut owned = vec![OwnedSteam { appid: 42, minutes: 12, ..Default::default() }, OwnedSteam { appid: 43, minutes: 11, ..Default::default() }];
        carry_steam_achievements(&mut owned, &previous);
        assert_eq!((owned[0].achievements.clone(), owned[1].achievements.clone()), (counts(2, 4), counts(1, 9)));

        // No answer, a reply that doesn't decode, and an empty reply change nothing.
        assert!(!apply_progress(&mut owned, &[42, 43], Err(STEAM_NO_ANSWER.into())));
        assert!(!apply_progress(&mut owned, &[42, 43], Ok(vec![10, 6, 8])));
        assert!(!apply_progress(&mut owned, &[42, 43], Ok(Vec::new())));
        assert_eq!(owned[0].achievements, counts(2, 4));

        // A real answer wins, a zero total included; an app missing from it keeps its count.
        assert!(apply_progress(&mut owned, &[42, 43], Ok(vec![10, 6, 8, 42, 16, 3, 24, 4])));
        assert_eq!((owned[0].achievements.clone(), owned[1].achievements.clone()), (counts(3, 4), counts(1, 9)));
        assert!(apply_progress(&mut owned, &[42], Ok(vec![10, 6, 8, 42, 16, 0, 24, 0])));
        assert_eq!(owned[0].achievements, None);
    }

    #[test]
    fn a_loan_never_takes_the_players_or_the_lenders_counts() {
        let previous = [
            OwnedSteam { appid: 42, achievements: counts(5, 10), ..Default::default() },
            OwnedSteam { appid: 43, family_copies: 1, family_scope: Some("family".into()), achievements: counts(7, 7), ..Default::default() },
        ];
        // 42 was the player's own and is now borrowed; 43 was borrowed and is now bought.
        let mut owned = vec![
            OwnedSteam { appid: 42, family_copies: 1, family_scope: Some("family".into()), ..Default::default() },
            OwnedSteam { appid: 43, minutes: 30, ..Default::default() },
        ];
        carry_steam_achievements(&mut owned, &previous);
        assert!(owned.iter().all(|game| game.achievements.is_none()));
    }

    #[test]
    fn achievements_read_after_the_library_update_only_the_players_own_games() {
        use crate::model::{Game, Launch};
        let game = |id: &str, copies: u8| {
            let mut game = Game::new("steam", id, id, Launch::Uri { uri: format!("steam://rungameid/{id}") });
            game.steam_family_copies = copies;
            game
        };
        let mut library = vec![game("42", 0), game("43", 1), game("44", 0)];
        let mut owned = vec![
            OwnedSteam { appid: 42, minutes: 5, ..Default::default() },
            OwnedSteam { appid: 43, family_copies: 1, ..Default::default() },
            OwnedSteam { appid: 44, minutes: 5, achievements: counts(1, 2), ..Default::default() },
        ];
        let mut fresh = owned.clone();
        fresh[0].achievements = counts(4, 8);
        fresh[1].achievements = counts(8, 8);
        assert!(apply_steam_achievements(&mut owned, &mut library, &fresh));
        assert_eq!((owned[0].achievements.clone(), owned[1].achievements.clone()), (counts(4, 8), None));
        assert_eq!(library[0].achievements, counts(4, 8));
        assert_eq!(library[1].achievements, None);
        assert_eq!(library[2].achievements, counts(1, 2));
        // The same answer again is not a change, so the interface isn't told to reload.
        assert!(!apply_steam_achievements(&mut owned, &mut library, &fresh));
    }

    #[test]
    fn dlc_achievements_keep_their_own_ids_next_to_the_base_game() {
        // A DLC row reusing the base game's title and artwork.
        let records = [
            json!({"internal_key":1, "name":"WIN", "localized_name":"Victory", "icon":"same"}),
            json!({"internal_key":2, "name":"DLC1_WIN", "localized_name":"Victory", "icon":"same"}),
        ];
        let reply = [10, 4, 8, 1, 16, 1, 10, 4, 8, 2, 16, 0];
        let list = keyed_achievements(42, &records, &[], &reply).unwrap().unwrap();
        let ids: Vec<_> = list.iter().map(|item| (item.provider_id.as_deref(), item.unlocked)).collect();
        assert_eq!(ids, [(Some("WIN"), true), (Some("DLC1_WIN"), false)]);

        // Without API names, distinct titles still keep distinct ids even with one icon.
        let unnamed = [
            json!({"localized_name":"Victory", "icon":"same"}),
            json!({"localized_name":"Victory in the expansion", "icon":"same"}),
        ];
        let legacy = legacy_achievements(42, &unnamed, &[]);
        assert_ne!(legacy[0].provider_id, legacy[1].provider_id);
    }
}
