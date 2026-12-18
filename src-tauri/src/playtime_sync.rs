//! Upload completed sessions for store games managed by Aster.
use std::io::{self, Write};
use std::path::Path;

use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::external_stores::{self, EpicSession};
use crate::model::Game;
use crate::store::AppState;

const FILE: &str = "play_sessions.json";
const SENT_RETENTION_SECONDS: i64 = 30 * 24 * 60 * 60;

#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Store {
    Gog,
    Epic,
}

impl Store {
    fn name(self) -> &'static str {
        match self {
            Self::Gog => "gog",
            Self::Epic => "epic",
        }
    }

    fn from_game(game: &Game) -> Option<Self> {
        if !game.installed || !game.managed_install {
            return None;
        }
        let id = game.source_id.as_bytes();
        match game.source.as_str() {
            "gog" if !id.is_empty() && id.len() <= 24 && id.iter().all(u8::is_ascii_digit) => Some(Self::Gog),
            "epic" if !id.is_empty() && id.len() <= 160
                && id.iter().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_')) => Some(Self::Epic),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Target {
    game: String,
    store: Store,
    source_id: String,
    link: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct Session {
    id: String,
    game: String,
    store: Store,
    source_id: String,
    start: i64,
    seconds: u64,
    sent: bool,
    /// Set on disk before sending. A crash or lost response might mean the store accepted it.
    uncertain: bool,
    link: String,
}

impl Target {
    fn completed(self, start: i64, seconds: u64) -> Option<Session> {
        if start <= 0 || rounded_minutes(seconds).is_none() {
            return None;
        }
        Some(Session { id: random_id()?, game: self.game, store: self.store, source_id: self.source_id,
            start, seconds, sent: false, uncertain: false, link: self.link })
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Queue {
    machine_id: Option<String>,
    epic_denied_link: Option<String>,
    sessions: Vec<Session>,
}

#[derive(Default)]
struct Sync(std::sync::Mutex<Work>);

#[derive(Default)]
struct Work {
    active: bool,
    wake: bool,
}

fn rounded_minutes(seconds: u64) -> Option<u64> {
    (seconds >= 60).then(|| (seconds.saturating_add(30)) / 60)
}

fn utc(seconds: i64) -> Option<String> {
    let date = time::OffsetDateTime::from_unix_timestamp(seconds).ok()?;
    Some(format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        date.year(), u8::from(date.month()), date.day(), date.hour(), date.minute(), date.second()))
}

pub(crate) fn random_id() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl Queue {
    fn read(path: &Path) -> io::Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        let temp = path.with_extension("json.tmp");
        let mut file = std::fs::File::create(&temp)?;
        serde_json::to_writer(&mut file, self)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(temp, path)
    }

    fn prune_sent(&mut self, now: i64) -> bool {
        let before = self.sessions.len();
        let cutoff = now.saturating_sub(SENT_RETENTION_SECONDS);
        self.sessions.retain(|session| !session.sent || session.start >= cutoff);
        self.sessions.len() != before
    }

    fn pending(&self, index: usize) -> bool {
        let item = &self.sessions[index];
        !item.sent && !item.uncertain
            && !(item.store == Store::Epic && self.epic_denied_link.as_ref() == Some(&item.link))
    }

    fn begin(&mut self, path: &Path, index: usize) -> io::Result<()> {
        self.sessions[index].uncertain = true;
        self.save(path)
    }

    fn finish(&mut self, path: &Path, index: usize, outcome: Outcome) -> io::Result<()> {
        let item = &mut self.sessions[index];
        match outcome {
            Outcome::Sent => {
                item.sent = true;
                item.uncertain = false;
            }
            Outcome::Retry => item.uncertain = false,
            Outcome::Unknown => return Ok(()),
            Outcome::EpicDenied => {
                item.uncertain = false;
                self.epic_denied_link = Some(item.link.clone());
            }
        }
        self.save(path)
    }
}

pub(crate) fn start(app: &AppHandle) {
    // Migrate old connected profiles once. Refresh-token rotation keeps the link's local identity.
    let state = app.state::<AppState>();
    let mut user = state.user.lock().unwrap_or_else(|e| e.into_inner());
    let mut created = Vec::new();
    for store in [Store::Gog, Store::Epic] {
        let name = store.name();
        if user.accounts.external_store_sessions.contains_key(name)
            && !user.accounts.external_store_links.contains_key(name)
        {
            if let Some(id) = random_id() {
                user.accounts.external_store_links.insert(name.into(), id);
                created.push(name);
            }
        }
    }
    if !created.is_empty() && state.save_user_checked(&user).is_err() {
        for name in created { user.accounts.external_store_links.remove(name); }
        crate::log::warn("Playtime sync could not save the local store link");
    }
    drop(user);
    app.manage(Sync::default());
    submit(app, None);
}

pub(crate) fn target(app: &AppHandle, id: &str) -> Option<Target> {
    app.try_state::<Sync>()?;
    let state = app.state::<AppState>();
    let cache = state.cache.lock().unwrap_or_else(|e| e.into_inner());
    let game = cache.library.iter().find(|game| game.id == id)?;
    let store = Store::from_game(game)?;
    let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
    let link = user.accounts.external_store_links.get(store.name())?.clone();
    Some(Target { game: game.id.clone(), store, source_id: game.source_id.clone(), link })
}

pub(crate) fn record(app: &AppHandle, target: Option<&Target>, start: i64, seconds: u64) {
    if let Some(item) = target.cloned().and_then(|target| target.completed(start, seconds)) {
        submit(app, Some(item));
    }
}

fn submit(app: &AppHandle, item: Option<Session>) {
    let worker = app.state::<Sync>();
    let state = app.state::<AppState>();
    let path = state.dir().join(FILE);
    let mut work = worker.0.lock().unwrap_or_else(|e| e.into_inner());
    let saved = Queue::read(&path).and_then(|mut queue| {
        // The worker holds a snapshot of the indices while uploading.
        let mut changed = !work.active && queue.prune_sent(crate::model::now());
        if let Some(item) = item {
            queue.sessions.push(item);
            changed = true;
        }
        if changed { queue.save(&path)?; }
        Ok(())
    });
    if saved.is_err() {
        crate::log::warn("Playtime sync could not update the local session queue");
        return;
    }
    work.wake = true;
    if work.active { return; }
    work.active = true;
    drop(work);

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let worker = app.state::<Sync>();
        loop {
            worker.0.lock().unwrap_or_else(|e| e.into_inner()).wake = false;
            if run(&app, &path).await.is_err() {
                crate::log::warn("Playtime sync could not update the local session queue");
            }
            let mut work = worker.0.lock().unwrap_or_else(|e| e.into_inner());
            if !work.wake {
                work.active = false;
                break;
            }
        }
    });
}

fn with_queue<T>(worker: &Sync, path: &Path, update: impl FnOnce(Queue) -> io::Result<T>) -> io::Result<T> {
    let _guard = worker.0.lock().unwrap_or_else(|e| e.into_inner());
    update(Queue::read(path)?)
}

fn same_link(state: &AppState, session: &Session) -> bool {
    let user = state.user.lock().unwrap_or_else(|e| e.into_inner());
    let name = session.store.name();
    user.accounts.external_store_sessions.contains_key(name)
        && user.accounts.external_store_links.get(name) == Some(&session.link)
}

async fn run(app: &AppHandle, path: &Path) -> io::Result<()> {
    let worker = app.state::<Sync>();
    let state = app.state::<AppState>();
    let mut queue = with_queue(&worker, path, Ok)?;
    let Ok(http) = external_stores::client() else { return Ok(()) };
    let mut unavailable = std::collections::HashSet::new();
    for index in 0..queue.sessions.len() {
        if !queue.pending(index) { continue; }
        let session = queue.sessions[index].clone();
        if unavailable.contains(&session.store) || !same_link(&state, &session) { continue; }
        let Some(account) = Account::load(&state, session.store).await else {
            unavailable.insert(session.store);
            continue;
        };
        if !same_link(&state, &session) { continue; }
        if session.store == Store::Epic && queue.machine_id.is_none() {
            queue.machine_id = random_id();
        }
        let Some(request) = account.request(http, &session, queue.machine_id.as_deref()) else { continue; };
        with_queue(&worker, path, |mut stored| {
            stored.machine_id.clone_from(&queue.machine_id);
            stored.begin(path, index)
        })?;
        let result = request.send().await;
        let outcome = if matches!(&result, Ok(reply) if reply.status() == StatusCode::UNAUTHORIZED) {
            if let Account::Epic(previous) = &account {
                retry_epic(http, &state, previous, &session, queue.machine_id.as_deref()).await
            } else {
                Outcome::Retry
            }
        } else {
            classify(session.store, result)
        };
        // GET exposes the total for GOG. Only a matching session entry can settle an ambiguous POST;
        // the total alone may have changed because of another device.
        let outcome = if outcome == Outcome::Unknown && same_link(&state, &session)
            && account.gog_confirmed(http, &session).await
        { Outcome::Sent } else { outcome };
        with_queue(&worker, path, |mut stored| stored.finish(path, index, outcome))?;
        match outcome {
            Outcome::Retry => { unavailable.insert(session.store); }
            Outcome::EpicDenied => {
                unavailable.insert(Store::Epic);
                crate::log::warn("Epic refused playtime uploads for Aster's application; queued sessions retained");
            }
            Outcome::Unknown => crate::log::warn("Store playtime upload could not be confirmed; session retained without resending"),
            Outcome::Sent => {}
        }
    }
    Ok(())
}

enum Account {
    Gog { access: String, user: String },
    Epic(EpicSession),
}

impl Account {
    async fn load(state: &AppState, store: Store) -> Option<Self> {
        match store {
            Store::Gog => external_stores::gog_playtime_account(state).await.ok()
                .map(|(access, user)| Self::Gog { access, user }),
            Store::Epic => external_stores::epic_playtime_account(state, None).await.ok().map(Self::Epic),
        }
    }

    fn request(&self, http: &Client, session: &Session, machine_id: Option<&str>) -> Option<reqwest::RequestBuilder> {
        match self {
            Self::Gog { access, user } => Some(http.post(gog_url(&session.source_id, user))
                .bearer_auth(access).json(&serde_json::json!({
                    "session_date": session.start, "time": rounded_minutes(session.seconds)?,
                }))),
            Self::Epic(account) => Some(http.put(format!(
                "https://library-service.live.use1a.on.epicgames.com/library/api/public/playtime/account/{}", account.account_id))
                .bearer_auth(&account.access).json(&serde_json::json!({
                    "machineId": machine_id?,
                    "artifactId": session.source_id,
                    "startTime": utc(session.start)?,
                    "endTime": utc(session.start.checked_add(i64::try_from(session.seconds).ok()?)?)?,
                }))),
        }
    }

    async fn gog_confirmed(&self, http: &Client, session: &Session) -> bool {
        let Self::Gog { access, user } = self else { return false; };
        let request = http.get(gog_url(&session.source_id, user)).bearer_auth(access);
        let Ok(total) = external_stores::json(request).await else { return false; };
        gog_contains_session(&total, session)
    }
}

fn gog_url(product: &str, user: &str) -> String {
    format!("https://gameplay.gog.com/games/{product}/users/{user}/sessions")
}

fn gog_contains_session(history: &serde_json::Value, session: &Session) -> bool {
    if history.get("time_sum").and_then(serde_json::Value::as_u64).is_none() { return false; }
    history.get("sessions").or_else(|| history.get("items")).and_then(serde_json::Value::as_array).is_some_and(|items|
        items.iter().any(|item| item.get("session_date").and_then(serde_json::Value::as_i64) == Some(session.start)
            && item.get("time").and_then(serde_json::Value::as_u64) == rounded_minutes(session.seconds)))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome { Sent, Retry, Unknown, EpicDenied }

fn classify(store: Store, result: Result<reqwest::Response, reqwest::Error>) -> Outcome {
    match result {
        Ok(reply) if reply.status().is_success() => Outcome::Sent,
        Ok(reply) if store == Store::Epic && matches!(reply.status().as_u16(), 401 | 403 | 404 | 405) => Outcome::EpicDenied,
        Ok(reply) if reply.status().is_client_error() && reply.status() != StatusCode::REQUEST_TIMEOUT => Outcome::Retry,
        Err(error) if error.is_connect() => Outcome::Retry,
        _ => Outcome::Unknown,
    }
}

async fn retry_epic(http: &Client, state: &AppState, previous: &EpicSession,
    session: &Session, machine_id: Option<&str>) -> Outcome
{
    let Ok(refreshed) = external_stores::epic_playtime_account(state, Some(previous)).await else { return Outcome::Retry; };
    if refreshed.account_id != previous.account_id || !same_link(state, session) { return Outcome::Retry; }
    let Some(request) = Account::Epic(refreshed).request(http, session, machine_id) else { return Outcome::Retry; };
    classify(Store::Epic, request.send().await)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target_example(store: Store) -> Target {
        Target { game: "example".into(), store, source_id: "123".into(), link: "local-link".into() }
    }

    fn with_queue_path(test: impl FnOnce(&Path)) {
        let dir = std::env::temp_dir().join(format!("aster-playtime-{}", random_id().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        struct Remove(std::path::PathBuf);
        impl Drop for Remove {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let cleanup = Remove(dir);
        test(&cleanup.0.join(FILE));
    }

    #[test]
    fn short_sessions_are_skipped_and_minutes_are_rounded() {
        assert!(target_example(Store::Gog).completed(1, 59).is_none());
        for (seconds, minutes) in [(60, 1), (89, 1), (90, 2), (179, 3)] {
            assert_eq!(rounded_minutes(seconds), Some(minutes));
        }
    }

    #[test]
    fn timestamps_are_iso_utc() {
        assert_eq!(utc(1_700_000_000).as_deref(), Some("2023-11-14T22:13:20Z"));
        assert!(utc(i64::MAX).is_none());
    }

    #[test]
    fn sent_and_ambiguous_sessions_survive_restart_without_resending() {
        with_queue_path(|path| {
            let item = target_example(Store::Gog).completed(1, 60).unwrap();
            let mut queue = Queue { sessions: vec![item.clone(), item], ..Queue::default() };
            queue.begin(path, 0).unwrap();
            queue.finish(path, 0, Outcome::Sent).unwrap();
            queue.begin(path, 1).unwrap();
            let queue = Queue::read(path).unwrap();
            assert!(queue.sessions[0].sent);
            assert!(!queue.pending(0));
            assert!(!queue.pending(1));
        });
    }

    #[test]
    fn a_definite_error_keeps_session_pending_on_disk() {
        with_queue_path(|path| {
            let item = target_example(Store::Gog).completed(1, 60).unwrap();
            let id = item.id.clone();
            let mut queue = Queue { sessions: vec![item], ..Queue::default() };
            queue.begin(path, 0).unwrap();
            queue.finish(path, 0, Outcome::Retry).unwrap();
            let queue = Queue::read(path).unwrap();
            assert!(queue.pending(0));
            assert_eq!(queue.sessions[0].id, id);
        });
    }

    #[test]
    fn acknowledging_one_item_keeps_sessions_added_during_the_send() {
        with_queue_path(|path| {
            let worker = Sync::default();
            let first = target_example(Store::Gog).completed(1, 60).unwrap();
            let second = target_example(Store::Gog).completed(75, 120).unwrap();
            let id = second.id.clone();
            Queue { sessions: vec![first], ..Queue::default() }.save(path).unwrap();
            with_queue(&worker, path, |mut stored| stored.begin(path, 0)).unwrap();
            with_queue(&worker, path, |mut stored| {
                stored.sessions.push(second);
                stored.save(path)
            }).unwrap();
            with_queue(&worker, path, |mut stored| stored.finish(path, 0, Outcome::Sent)).unwrap();
            let stored = Queue::read(path).unwrap();
            assert!(stored.sessions[0].sent);
            assert!(stored.pending(1));
            assert_eq!(stored.sessions[1].id, id);
        });
    }

    #[test]
    fn epic_denial_survives_restart_without_blocking_gog_or_another_link() {
        with_queue_path(|path| {
            let epic = target_example(Store::Epic).completed(1, 60).unwrap();
            let gog = target_example(Store::Gog).completed(1, 60).unwrap();
            let mut other = target_example(Store::Epic);
            other.link = "other-link".into();
            let mut queue = Queue { sessions: vec![epic, gog, other.completed(1, 60).unwrap()], ..Queue::default() };
            queue.begin(path, 0).unwrap();
            queue.finish(path, 0, Outcome::EpicDenied).unwrap();
            let stored = Queue::read(path).unwrap();
            assert!(!stored.pending(0));
            assert!(stored.pending(1));
            assert!(stored.pending(2));
        });
    }

    #[test]
    fn pruning_never_drops_unsent_or_unconfirmed_sessions() {
        let old = target_example(Store::Gog).completed(1, 60).unwrap();
        let confirmed = Session { sent: true, ..old.clone() };
        let uncertain = Session { uncertain: true, ..old.clone() };
        let recent = Session { sent: true, start: 5, ..old.clone() };
        let mut queue = Queue { sessions: vec![old, confirmed, uncertain, recent], ..Queue::default() };
        assert!(queue.prune_sent(3 + SENT_RETENTION_SECONDS));
        assert_eq!(queue.sessions.len(), 3);
        assert!(queue.pending(0));
        assert!(queue.sessions[1].uncertain);
        assert!(queue.sessions[2].sent);
    }

    #[test]
    fn total_playtime_is_not_proof_of_a_specific_session() {
        let item = target_example(Store::Gog).completed(42, 60).unwrap();
        assert!(!gog_contains_session(&serde_json::json!({"time_sum": 1}), &item));
        assert!(gog_contains_session(&serde_json::json!({
            "time_sum": 1, "sessions": [{"session_date": 42, "time": 1}],
        }), &item));
    }
}

