//! Present one immutable Steam agreement at a time in the main Aster webview.
//! The renderer never receives an account, URL, Steam action or client handle.
use super::{connect, evaluate_value, steam_owner, Pid, Value, PAGE};
use crate::failure::{Code, Failure};
use crate::steam_install::{fail, typed};
use crate::{launch_curtain::PendingLicense, store::AppState};
use serde_json::json;
use std::sync::{Mutex, atomic::{AtomicU32, Ordering}};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

const ERROR: Failure = fail(Code::SteamLicenseUnverified);
const LIMIT: usize = 2 * 1024 * 1024;
static NEXT: AtomicU32 = AtomicU32::new(1);
static REPLY: Mutex<Option<(u32, oneshot::Sender<Answer>)>> = Mutex::new(None);
static FLOW: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer { Declined, Accepted, Always }

pub(super) fn presenting() -> bool {
    FLOW.available_permits() == 0
}

#[tauri::command]
pub(crate) fn steam_license_reply(window: tauri::WebviewWindow, ticket: u32, accepted: bool, always: Option<bool>) -> Result<(), String> {
    if window.label() != "main" { return Err(ERROR.into()); }
    let (_, tx) = REPLY.lock().unwrap_or_else(|e| e.into_inner())
        .take_if(|(current, _)| *current == ticket).ok_or(ERROR)?;
    let answer = match (accepted, always) {
        (true, Some(true)) => Answer::Always,
        (true, _) => Answer::Accepted,
        (false, _) => Answer::Declined,
    };
    tx.send(answer).map_err(|_| ERROR.into())
}

struct Dialog<'a>(&'a AppHandle, u32);
impl Drop for Dialog<'_> {
    fn drop(&mut self) {
        REPLY.lock().unwrap_or_else(|e| e.into_inner()).take_if(|(id, _)| *id == self.1);
        let _ = self.0.emit_to("main", "steam-license", json!({"ticket":self.1,"closed":true}));
    }
}

fn endpoint(raw: &str, appid: u32, language: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(raw).ok()?;
    if url.host_str()? != "store.steampowered.com" || !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty() || url.password().is_some() || url.port().is_some() { return None; }
    let path = url.path().trim_start_matches('/');
    let suffix = path.strip_prefix(&format!("eula/{appid}_eula_"))?;
    if suffix.is_empty() || !suffix.bytes().all(|c| c.is_ascii_digit()) { return None; }
    let mut trusted = reqwest::Url::parse("https://store.steampowered.com/").ok()?;
    trusted.set_path(path);
    trusted.query_pairs_mut().append_pair("eulaLang", language).append_pair("json", "1");
    Some(trusted)
}

async fn document(url: reqwest::Url) -> Option<String> {
    // The client Aster's other store requests use: it says it is Aster, takes only https and
    // follows no redirect.
    let mut reply = crate::external_stores::client().ok()?.get(url)
        .timeout(Duration::from_secs(12)).send().await.ok()?;
    if !reply.status().is_success() { return None; }
    let mut bytes = vec![];
    while let Some(chunk) = reply.chunk().await.ok()? {
        if chunk.len() > LIMIT - bytes.len() { return None; }
        bytes.extend_from_slice(&chunk);
    }
    let content = serde_json::from_slice::<Value>(&bytes).ok()?;
    let text = content["content"].as_str()?.replace("\r\n", "\n");
    // Preserve all legal text and URLs. This is passed to React as text, never HTML.
    (!text.trim().is_empty()).then_some(text)
}

async fn client(owner: Pid, code: String) -> Result<Value, Failure> {
    let expression = format!("(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && (async()=>{{ {code} }})()");
    tokio::time::timeout(Duration::from_secs(10), async {
        let socket = connect(owner).await?;
        evaluate_value(socket, &expression).await
    }).await.ok().flatten().ok_or(ERROR)
}

async fn read_terms(owner: Pid, appid: u32) -> Result<Value, Failure> {
    let code = format!("return {{terms:(await SteamClient.Apps.LoadEula({appid})).map(e=>[e.id,e.version,e.url])}};");
    let mut result = client(owner, code).await?;
    result.get_mut("terms").map(Value::take).ok_or(ERROR)
}

pub(crate) enum Request {
    Launch {
        action: PendingLicense,
        /// Aster withdrew Steam's own licence window to show the text in its reader.
        withdrawn: bool,
        /// The player never answered the reader.
        expired: bool,
    },
    Install { folder: u64, location: String, page: u64, session: Option<super::TransferSession>, revision: u32 },
}

fn keep_session<T>(session: &mut Option<T>, revision: u32, current: u32, valid: impl FnOnce(&T) -> bool) -> bool {
    if revision != current || !session.as_ref().is_some_and(valid) {
        *session = None;
    }
    session.is_some()
}

impl Request {
    pub(super) fn current(&mut self, state: &AppState) -> bool {
        match self {
            Self::Launch { action, .. } => action.current(),
            Self::Install { session, revision, .. } => {
                // Once the owner has changed, switching back cannot restore consent.
                let current = state.user.lock().unwrap().accounts.steam_revision;
                keep_session(session, *revision, current, |s| s.valid())
            }
        }
    }

    async fn pending(&mut self, state: &AppState, owner: Pid, player: u32, appid: u32) -> Result<(), Failure> {
        if self.current(state) && steam_owner() == Some(owner) &&
            crate::steam_local_stats::active_user() == Some(player) &&
            client(owner, format!("return {};", self.check(appid, true)?)).await? == true {
            return Ok(());
        }
        if let Self::Install { session, .. } = self { *session = None; }
        Err(ERROR)
    }

    fn check(&self, appid: u32, held: bool) -> Result<String, Failure> {
        let expires = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| ERROR)?.as_millis() + 8_000;
        let context = match self {
            Self::Launch { action, .. } => json!({"appid":appid,"action":action.id(),"held":held,"expires":expires}),
            Self::Install {folder,location,..} => json!({"appid":appid,"action":null,"folder":folder,"location":location,"expires":expires}),
        };
        let check = format!("await ({})({context})", include_str!("steam_license_check.js"));
        match self {
            Self::Launch { .. } => Ok(check),
            Self::Install {session: Some(session), page, ..} => Ok(format!(
                "await (async () => {{
                    const owner = ({})({}, {page});
                    return await owner.verify() && ({check}) && await owner.verify() && Date.now() < {expires};
                }})()", include_str!("steam_install_player.js"), session.user
            )),
            Self::Install {session: None, ..} => Err(ERROR),
        }
    }
}

pub(crate) fn reading() -> bool {
    REPLY.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

pub(super) async fn ask(app: &AppHandle, appid: u32, request: &mut Request) -> Result<bool, Failure> {
    let _flow = FLOW.try_acquire().map_err(|_| fail(Code::SteamBusy))?;
    let state = app.state::<AppState>();
    crate::steam_access::verify(&state).map_err(typed)?;
    let owner = steam_owner().ok_or(ERROR)?;
    let player = crate::steam_local_stats::active_user().filter(|id| *id != 0).ok_or(ERROR)?;
    let game = crate::find_game(&state, &format!("steam:{appid}")).ok_or(ERROR)?;
    let language = crate::steam_local_stats::steam_language(&state.user.lock().unwrap().settings.language);
    // Steam can tear down ShowEula as soon as its window loses focus. Take
    // ownership of this exact, still-waiting action before fetching the text.
    // No answer is recorded in Steam until the user accepts every document.
    if let Request::Launch { action, .. } = &*request {
        let task = action.id();
        let check = request.check(appid, false)?;
        let claim = format!("if (!({check})) return false;
            await SteamClient.Apps.CancelGameAction({task}); return true;");
        // Steam's page can publish the action a moment after its log names it.
        let tried = Instant::now();
        loop {
            let taken = client(owner, claim.clone()).await;
            if matches!(&taken, Ok(value) if *value == true) { break; }
            if tried.elapsed() >= Duration::from_millis(2500) || !request.current(&state) {
                let seen = client(owner, format!("let raw; try {{ raw = await SteamClient.Apps.GetActiveGameActions(); }}
                    catch (error) {{ return {{threw: String(error?.message ?? error).slice(0, 120)}}; }}
                    let rows = []; try {{ rows = Array.from(raw ?? []); }} catch {{}}
                    return {{shape: Object.prototype.toString.call(raw), actions: rows.map(x=>
                    [x?.nGameActionID==={task}, String(x?.gameid)==='{appid}', String(x?.strActionName), String(x?.strTaskName), String(x?.bWaitingForUI)])}};")).await;
                crate::log::warn(&format!("Steam license {appid}: not taken over, reached={} actions={}", taken.is_ok(),
                    seen.map_or_else(|_| "unreadable".into(), |value| value.to_string().chars().take(400).collect::<String>())));
                return Err(ERROR.into());
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        crate::log::info(&format!("Steam license {appid}: transferred to Aster"));
        // Steam's own window is gone now. If the text can't be shown or recorded below, the
        // launch goes back to Steam and its window (see `on_launch`).
        if let Request::Launch { withdrawn, .. } = &mut *request { *withdrawn = true; }
    }
    let terms = read_terms(owner, appid).await?;
    let list = terms.as_array().filter(|list| (1..=16).contains(&list.len())).ok_or(ERROR)?;
    let mut displayed = Vec::new();
    // Andrea, 24 Dec: no agreement is ever accepted for the player.
    let mut always = false;
    for (index, item) in list.iter().enumerate() {
        let id = item[0].as_str().filter(|v| !v.is_empty()).ok_or(ERROR)?;
        if item[1].as_u64().is_none() || list[..index].iter().any(|other| other[0] == id) { return Err(ERROR.into()); }
        if always { continue; }
        let url = endpoint(item[2].as_str().ok_or(ERROR)?, appid, language).ok_or(ERROR)?;
        let text = document(url.clone()).await.ok_or(ERROR)?;
        request.pending(&state, owner, player, appid).await?;
        let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = oneshot::channel();
        *REPLY.lock().unwrap_or_else(|e| e.into_inner()) = Some((ticket, tx));
        let _dialog = Dialog(app, ticket);
        app.emit_to("main", "steam-license", json!({
            "ticket":ticket, "name":game.name, "text":text, "index":index+1, "count":list.len()
        })).map_err(|_| ERROR)?;
        let start = std::time::Instant::now();
        let answer = loop {
            if let Ok(result) = tokio::time::timeout(Duration::from_secs(3), &mut rx).await {
                break result.map_err(|_| ERROR)?;
            }
            if start.elapsed() >= Duration::from_secs(1800) {
                if let Request::Launch { expired, .. } = &mut *request { *expired = true; }
                return Err(ERROR.into());
            }
            request.pending(&state, owner, player, appid).await?;
        };
        if answer == Answer::Declined { return Ok(false); }
        always = answer == Answer::Always;
        displayed.push((url, text));
    }
    for (url, shown) in displayed {
        if document(url).await.as_ref() != Some(&shown) { return Err(ERROR.into()); }
    }
    crate::steam_access::verify(&state).map_err(typed)?;
    if !request.current(&state) || steam_owner() != Some(owner) || crate::steam_local_stats::active_user() != Some(player) {
        return Err(ERROR.into());
    }
    let check = request.check(appid, true)?;
    let commit = format!("const appid={appid}, expected={terms};
        const deadline=Date.now()+8000;
        const apps=globalThis.SteamClient?.Apps;
        const identity=({})({player}, Math.trunc(performance.timeOrigin));
        const samePlayer=()=>identity.current() && apps===globalThis.SteamClient?.Apps;
        if(!await identity.verify() || !samePlayer()) return false;
        const current=(await apps.LoadEula(appid)).map(e=>[e.id,e.version,e.url]);
        if(JSON.stringify(current)!==JSON.stringify(expected)) return false;
        for(const [id,version] of current) {{
            if(!await identity.verify() || !({check}) || !await identity.verify() || !samePlayer() || Date.now()>=deadline) return false;
            await apps.MarkEulaAccepted(appid,id,version);
        }}
        return samePlayer();", include_str!("steam_install_player.js"));
    if client(owner, commit).await? != true {
        if let Request::Install { session, .. } = request { *session = None; }
        return Err(ERROR.into());
    }
    Ok(true)
}

/// What a launch does once the reader is done.
#[derive(Debug, PartialEq, Eq)]
enum AfterReading {
    Accepted,
    Declined,
    /// Aster had withdrawn Steam's licence window and then couldn't show or record the text:
    /// the launch starts again and Steam's own window is left to the player.
    LeaveToSteam,
    Stop,
}

/// Nothing is accepted without the player's own yes, given here or once for all: a text Aster can't show
/// goes back to Steam's window.
fn after_reading(agreed: Option<bool>, withdrawn: bool, expired: bool) -> AfterReading {
    match agreed {
        Some(true) => AfterReading::Accepted,
        Some(false) => AfterReading::Declined,
        None if withdrawn && !expired => AfterReading::LeaveToSteam,
        None => AfterReading::Stop,
    }
}

/// How long a game's licence stays with Steam's own window after Aster couldn't show it.
const LEFT_FOR: Duration = Duration::from_secs(10 * 60);
static LEFT_TO_STEAM: Mutex<Option<(u32, Instant)>> = Mutex::new(None);

fn still_left(entry: Option<(u32, Instant)>, appid: u32, now: Instant) -> bool {
    entry.is_some_and(|(game, since)| game == appid && now.saturating_duration_since(since) < LEFT_FOR)
}

/// The licence of this game is Steam's to show now: Aster's reader stays out of the way.
#[allow(dead_code)]
pub(crate) fn left_to_steam(appid: u32) -> bool {
    still_left(*LEFT_TO_STEAM.lock().unwrap_or_else(|e| e.into_inner()), appid, Instant::now())
}

/// What the launch does with the outcome.
#[derive(Debug)]
pub(crate) enum Next {
    /// The licence is settled, or handed back to Steam: the game starts again.
    Start,
    Declined,
    /// Steam went on by itself, or the launch is over.
    Continues,
    Failed(String),
}

/// «eulas complete 289650_eula_0…» in the log of Steam's interface, written after this moment.
struct SteamLog { path: std::path::PathBuf, from: u64 }

impl SteamLog {
    fn new() -> Option<Self> {
        let path = crate::library::steam::steam_root()?.join("logs").join("webhelper_js.txt");
        let from = path.metadata().map_or(0, |meta| meta.len());
        Some(Self { path, from })
    }

    fn readable(&self) -> bool { self.path.metadata().is_ok() }

    fn accepted(&self, appid: u32) -> bool {
        use std::io::{Read, Seek, SeekFrom};
        let read = || -> std::io::Result<String> {
            let mut file = std::fs::File::open(&self.path)?;
            let end = file.metadata()?.len();
            let from = if end < self.from { 0 } else { self.from.max(end.saturating_sub(256 * 1024)) };
            file.seek(SeekFrom::Start(from))?;
            let mut bytes = Vec::new();
            file.take(end - from).read_to_end(&mut bytes)?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        };
        read().is_ok_and(|text| completes(&text, appid))
    }
}

fn completes(log: &str, appid: u32) -> bool {
    let ours = format!(" {appid}_eula_");
    log.lines().any(|line| line.contains("eulas complete") && line.contains(&ours))
}

/// Steam's own window has the question. Its answer there is recorded, but the launch that asked is dead: Steam
/// never goes on with it (Assassin's Creed Unity, 22 Dec). Wait for the answer, then start the game again.
pub(crate) async fn follow_steam(_app: AppHandle, appid: u32, mut action: PendingLicense) -> Next {
    *LEFT_TO_STEAM.lock().unwrap_or_else(|e| e.into_inner()) = Some((appid, Instant::now()));
    let log = SteamLog::new();
    let since = Instant::now();
    let task = action.id();
    let mut gone = 0;
    let mut seen_open = false;
    let forget = || *LEFT_TO_STEAM.lock().unwrap_or_else(|e| e.into_inner()) = None;
    while since.elapsed() < LEFT_FOR {
        tokio::time::sleep(Duration::from_millis(700)).await;
        if !action.launching() { return Next::Continues; }
        if !action.current() {
            // Steam no longer asks. Its log says when the agreement was accepted: it went on by itself. With
            // nothing there the player refused it or closed the window, and the launch ends (Andrea, 24 Dec).
            tokio::time::sleep(Duration::from_secs(3)).await;
            let refused = log.as_ref().is_some_and(|log| log.readable() && !log.accepted(appid));
            if !refused || !action.launching() || action.current() { if action.current() { continue; } return Next::Continues; }
            forget();
            crate::log::info(&format!("Steam license {appid}: not accepted in Steam's window, the launch ends"));
            return Next::Declined;
        }
        // Null: Steam's page did not say. No agreement left: every one is accepted.
        let page = match steam_owner() {
            Some(owner) => client(owner, format!("let rows=null;
                try {{ rows=Array.from(await SteamClient.Apps.GetActiveGameActions()); }} catch {{}}
                let left=null;
                try {{ left=(await SteamClient.Apps.LoadEula({appid})).length; }}
                catch (error) {{ if (/no eula/i.test(String(error?.message ?? error))) left=0; }}
                return {{left, open:rows ? rows.some(x=>x?.nGameActionID==={task}) : null}};")).await.ok(),
            None => None,
        };
        let left = page.as_ref().and_then(|page| page["left"].as_u64());
        let open = page.as_ref().and_then(|page| page["open"].as_bool());
        // Steam's own log counts too when its page still lists agreements already accepted.
        if left == Some(0) || log.as_ref().is_some_and(|log| log.accepted(appid)) {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if !action.launching() || !action.current() { return Next::Continues; }
            if let Some(owner) = steam_owner().filter(|_| open == Some(true)) {
                let _ = client(owner, format!("await SteamClient.Apps.CancelGameAction({task}); return true;")).await;
            }
            *LEFT_TO_STEAM.lock().unwrap_or_else(|e| e.into_inner()) = None;
            crate::log::info(&format!("Steam license {appid}: answered in Steam's window, the game starts again"));
            return Next::Start;
        }
        // Closed without an answer. Twice in a row: the list is empty for a moment between two tasks.
        // Only a window that was seen open can have been closed: an action Steam never listed proves nothing.
        if open == Some(true) { seen_open = true; }
        gone = if seen_open && left.is_some_and(|left| left > 0) && open == Some(false) { gone + 1 } else { 0 };
        if gone >= 3 { forget(); return Next::Declined; }
    }
    // Given up: the next launch may show the agreement in Aster again.
    forget();
    Next::Continues
}

/// The agreement of a launch read in Aster's own reader. Not used since 24 Dec: at a launch the agreement is
/// Steam's own window (`follow_steam`).
#[allow(dead_code)]
pub(crate) async fn on_launch(app: AppHandle, appid: u32, mut action: PendingLicense) -> Next {
    if !action.current() { return Next::Failed(ERROR.into()); }
    let steam = action.clone();
    let mut request = Request::Launch { action, withdrawn: false, expired: false };
    let result = ask(&app, appid, &mut request).await;
    let (withdrawn, expired) = match request {
        Request::Launch { withdrawn, expired, .. } => (withdrawn, expired),
        Request::Install { .. } => (false, false),
    };
    match after_reading(result.as_ref().ok().copied(), withdrawn, expired) {
        AfterReading::Accepted => { crate::log::info(&format!("Steam license {appid}: accepted")); Next::Start }
        AfterReading::Declined => { crate::log::info(&format!("Steam license {appid}: declined")); Next::Declined }
        AfterReading::LeaveToSteam => {
            *LEFT_TO_STEAM.lock().unwrap_or_else(|e| e.into_inner()) = Some((appid, Instant::now()));
            crate::failure::log("INFO", Code::SteamLicenseLeftToSteam,
                &format!("Steam license {appid}: not shown in Aster, left to Steam's own window"));
            Next::Start
        }
        // Steam's window was never taken away: the player answers there and the launch goes on after it.
        AfterReading::Stop if !withdrawn => follow_steam(app, appid, steam).await,
        AfterReading::Stop => Next::Failed(result.err().map_or_else(|| ERROR.into_message(), Failure::into_message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_licence_aster_cannot_show_goes_back_to_steams_window_and_is_never_accepted() {
        assert_eq!(after_reading(Some(true), true, false), AfterReading::Accepted);
        assert_eq!(after_reading(Some(false), true, false), AfterReading::Declined);
        // The text didn't download, or the agreement couldn't be recorded: Steam shows it.
        assert_eq!(after_reading(None, true, false), AfterReading::LeaveToSteam);
        // Steam's window was never withdrawn, or the player never answered: nothing to restart.
        assert_eq!(after_reading(None, false, false), AfterReading::Stop);
        assert_eq!(after_reading(None, true, true), AfterReading::Stop);
        let now = Instant::now();
        assert!(still_left(Some((584400, now)), 584400, now + Duration::from_secs(60)));
        assert!(!still_left(Some((584400, now)), 620, now));
        assert!(!still_left(Some((584400, now)), 584400, now + LEFT_FOR));
        assert!(!still_left(None, 584400, now));
    }
    #[test]
    fn steams_own_log_says_when_its_window_was_answered() {
        let line = "[2026-12-22 08:01:02] eulas complete 289650_eula_0\r\n";
        assert!(completes(&format!("noise\n{line}"), 289650));
        assert!(!completes(line, 89650));
        assert!(!completes("[2026-12-22 08:01:02] prompt for eula 289650_eula_0", 289650));
    }
    #[test]
    fn a_changed_install_session_cannot_resume_a_previous_license() {
        let mut session = Some(7);
        assert!(keep_session(&mut session, 1, 1, |player| *player == 7));
        assert!(!keep_session(&mut session, 1, 1, |player| *player == 8));
        assert!(!keep_session(&mut session, 1, 1, |player| *player == 7));
        let mut session = Some(7);
        assert!(!keep_session(&mut session, 1, 3, |player| *player == 7));
        assert!(!keep_session(&mut session, 1, 1, |_| true));
    }
    #[test]
    #[ignore = "requires the local Steam client, a pending license and an internet connection"]
    fn reads_pending_license_without_answering_it() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let owner = steam_owner().unwrap();
            let shape = client(owner, "const rows=await SteamClient.Apps.GetActiveGameActions();
                return {waiting:rows.some(x=>Number(x.gameid)===584400 && x.strTaskName==='ShowEula')};".into()).await;
            eprintln!("Pending license metadata: {shape:?}");
            let terms = read_terms(owner, 584400).await.unwrap();
            let url = endpoint(terms[0][2].as_str().unwrap(),584400,"italian").unwrap();
            let text = document(url).await.unwrap();
            assert!(text.contains("LICENZA"));
            eprintln!("Verified {} characters without accepting", text.chars().count());
        });
    }

    #[test]
    fn only_a_first_party_license_for_the_correct_game_is_loaded() {
        assert_eq!(endpoint("http://store.steampowered.com//eula/584400_eula_1",584400,"italian").unwrap().as_str(),
            "https://store.steampowered.com/eula/584400_eula_1?eulaLang=italian&json=1");
        for bad in ["https://store.steampowered.com/eula/42_eula_1", "https://example.org/eula/584400_eula_1",
            "https://store.steampowered.com@localhost/eula/584400_eula_1", "https://store.steampowered.com/eula/584400_eula_1/app"] {
            assert!(endpoint(bad,584400,"english").is_none());
        }
    }
}
