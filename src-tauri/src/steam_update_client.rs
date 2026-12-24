//! Queue updates and follow progress through Steam's existing UI connection.
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use reqwest::Url;
use serde::Deserialize;
use serde_json::{json, Value};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::{protocol::WebSocketConfig, Message};
use tokio_tungstenite::WebSocketStream;
use windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, MIB_TCP_STATE_ESTAB,
    MIB_TCP_STATE_LISTEN, TCP_TABLE_OWNER_PID_ALL,
};
use windows_sys::Win32::Networking::WinSock::AF_INET;

const ENDPOINT: &str = "127.0.0.1:8080";
const PAGE: &str = "https://steamloopback.host/index.html";
const LOOPBACK: u32 = u32::from_ne_bytes([127, 0, 0, 1]);
const LIMIT: usize = 256 * 1024;
const UNAVAILABLE: &str = crate::steam_install::message(crate::failure::Code::SteamControlUnavailable);

/// The table header (a row count) and every row hold only u32 fields, six per row.
const TCP_ROW_WORDS: usize = std::mem::size_of::<MIB_TCPROW_OWNER_PID>() / 4;
const TCP_TABLE_LIMIT: u32 = 4 * 1024 * 1024;

/// Read a Windows table whose size can change between asking for it and reading it. `read` gets
/// the buffer and its size in bytes, and answers like GetExtendedTcpTable: 0 when the table fit,
/// ERROR_INSUFFICIENT_BUFFER with the size it needs now. A connection opened in between only
/// means one more round with a larger buffer, as Microsoft's own example for this call does.
fn read_growing_table(mut read: impl FnMut(*mut std::ffi::c_void, &mut u32) -> u32) -> Option<Vec<u32>> {
    let mut size = 0u32;
    let mut buffer: Vec<u32> = Vec::new();
    for _ in 0..8 {
        let data = if buffer.is_empty() { std::ptr::null_mut() } else { buffer.as_mut_ptr().cast() };
        match read(data, &mut size) {
            0 if !buffer.is_empty() => return Some(buffer),
            0 | ERROR_INSUFFICIENT_BUFFER => {
                if size < 4 || size > TCP_TABLE_LIMIT { return None; }
                // Room for a few more rows than asked, so a busy PC settles in one more round.
                buffer = vec![0u32; (size as usize).div_ceil(4) + 16 * TCP_ROW_WORDS];
                size = (buffer.len() * 4) as u32;
            }
            _ => return None,
        }
    }
    None
}

fn tcp_table() -> Option<Vec<u32>> {
    read_growing_table(|data, size| unsafe {
        GetExtendedTcpTable(data, size, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_ALL, 0)
    })
}

/// The process behind the loopback socket on Steam's UI port, in a table read by `tcp_table`.
/// Err when the table itself doesn't add up; Ok(None) when it simply has no such socket.
fn owner_in(table: &[u32], state: u32, peer_port: Option<u16>) -> Result<Option<Pid>, ()> {
    let (&count, rows) = table.split_first().ok_or(())?;
    if count as usize > rows.len() / TCP_ROW_WORDS { return Err(()); }
    // dwState, dwLocalAddr, dwLocalPort, dwRemoteAddr, dwRemotePort, dwOwningPid.
    Ok(rows.chunks_exact(TCP_ROW_WORDS).take(count as usize).find(|row| row[0] == state && row[1] == LOOPBACK
        && u16::from_be(row[2] as u16) == 8080
        && peer_port.is_none_or(|port| row[3] == LOOPBACK && u16::from_be(row[4] as u16) == port))
        .map(|row| Pid::from_u32(row[5])))
}

fn tcp_owner(state: u32, peer_port: Option<u16>) -> Option<Pid> {
    owner_in(&tcp_table()?, state, peer_port).ok().flatten()
}

/// One look at who owns Steam's UI port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnerLook {
    /// Steam's own web helper listens there.
    Steam(Pid),
    /// Nothing listens there, or a program that isn't this Steam.
    Absent,
    /// Windows didn't answer this time: the table or the process couldn't be read.
    Unreadable,
}

fn look_for_owner() -> OwnerLook {
    let Some(table) = tcp_table() else { return OwnerLook::Unreadable };
    let owner = match owner_in(&table, MIB_TCP_STATE_LISTEN as u32, None) {
        Ok(Some(owner)) => owner,
        Ok(None) => return OwnerLook::Absent,
        Err(()) => return OwnerLook::Unreadable,
    };
    let Some(client) = crate::library::steam::steam_client() else { return OwnerLook::Absent };
    let details = || {
        let client = client.canonicalize().ok()?;
        let root = client.parent()?;
        let refresh = ProcessRefreshKind::nothing().with_exe(UpdateKind::Always);
        let mut sys = System::new();
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[owner]), true, refresh);
        let helper = sys.process(owner)?;
        let executable = helper.exe()?.canonicalize().ok()?;
        let expected = root.join("bin/cef/cef.win64/steamwebhelper.exe").canonicalize().ok()?;
        if executable != expected { return Some(false); }
        let parent = helper.parent()?;
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[parent]), true, refresh);
        let parent_exe = sys.process(parent)?.exe()?.canonicalize().ok()?;
        Some(parent_exe == client)
    };
    match details() {
        Some(true) => OwnerLook::Steam(owner),
        Some(false) => OwnerLook::Absent,
        None => OwnerLook::Unreadable,
    }
}

/// How long an owner seen before still stands in for one look that couldn't be read.
const OWNER_MEMORY: Duration = Duration::from_secs(10);

/// Steam counts as gone only when Windows says so, or after two looks in a row that couldn't be
/// read. One unreadable look used to be enough to drop an install, a pause or a licence being read.
#[derive(Default)]
struct OwnerMemory {
    seen: Option<(Pid, std::time::Instant)>,
    missed: bool,
}

impl OwnerMemory {
    fn settle(&mut self, look: OwnerLook, now: std::time::Instant) -> Option<Pid> {
        match look {
            OwnerLook::Steam(owner) => {
                *self = Self { seen: Some((owner, now)), missed: false };
                Some(owner)
            }
            OwnerLook::Absent => {
                *self = Self::default();
                None
            }
            OwnerLook::Unreadable => {
                let recent = self.seen.filter(|(_, at)| !self.missed && now.saturating_duration_since(*at) < OWNER_MEMORY);
                match recent {
                    Some((owner, _)) => {
                        self.missed = true;
                        Some(owner)
                    }
                    None => {
                        *self = Self::default();
                        None
                    }
                }
            }
        }
    }
}

static OWNER: std::sync::Mutex<OwnerMemory> = std::sync::Mutex::new(OwnerMemory { seen: None, missed: false });

fn steam_owner() -> Option<Pid> {
    let look = look_for_owner();
    OWNER.lock().unwrap_or_else(|e| e.into_inner()).settle(look, std::time::Instant::now())
}

pub(crate) fn available() -> bool {
    steam_owner().is_some()
}

/// The file Steam itself reads at start to open its UI connection. Aster only looks for it: it
/// never creates it and never starts Steam with a debugging switch.
fn connection_enabled_at_start() -> bool {
    let Some(client) = crate::library::steam::steam_client() else { return false };
    client.parent().is_some_and(|root| root.join(".cef-enable-remote-debugging").is_file())
}

/// Steam is closed and will open its UI connection when started, so Aster can start it and then ask.
fn can_start() -> bool {
    connection_enabled_at_start() && !crate::steam_install::steam_running(&mut System::new())
}

/// Steam's UI connection is open now, or this Steam opens one whenever it starts. Without it
/// Aster can't drive Steam's install wizard and hands the install to Steam instead.
pub(crate) fn connection_expected() -> bool {
    available() || connection_enabled_at_start()
}

/// Aster can request the update now, or after starting a closed Steam in the background.
pub(crate) fn reachable() -> bool {
    available() || can_start()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    #[serde(rename = "type")]
    kind: String,
    title: String,
    url: String,
    web_socket_debugger_url: Option<String>,
}

fn shared_context(targets: &[Target]) -> Option<String> {
    let mut matches = targets.iter().filter(|target| {
        target.kind == "page" && target.title == "SharedJSContext"
            && Url::parse(&target.url).is_ok_and(|url| url.scheme() == "https"
                && url.host_str() == Some("steamloopback.host") && url.port().is_none()
                && url.username().is_empty() && url.password().is_none() && url.path() == "/index.html")
    });
    let page = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let url = page.web_socket_debugger_url.as_deref()?;
    let id = url.strip_prefix("ws://127.0.0.1:8080/devtools/page/")?;
    (!id.is_empty() && id.len() <= 64 && id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')).then(|| url.to_owned())
}

async fn connect(owner: Pid) -> Option<WebSocketStream<TcpStream>> {
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().ok()?;
    let mut response = client.get("http://127.0.0.1:8080/json/list").send().await.ok()?.error_for_status().ok()?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > LIMIT {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    let url = shared_context(&serde_json::from_slice::<Vec<Target>>(&body).ok()?)?;
    let address: SocketAddr = ENDPOINT.parse().ok()?;
    let stream = TcpStream::connect(address).await.ok()?;
    // Verify the established server socket, not just the earlier listener.
    let port = stream.local_addr().ok()?.port();
    if tcp_owner(MIB_TCP_STATE_ESTAB as u32, Some(port))? != owner || steam_owner()? != owner {
        return None;
    }
    let config = WebSocketConfig::default().max_message_size(Some(LIMIT)).max_frame_size(Some(LIMIT));
    let (socket, _) = tokio_tungstenite::client_async_with_config(url, stream, Some(config)).await.ok()?;
    Some(socket)
}

/// Steam's live transfer state. Display progress follows the current step's
/// byte counters. Cancellation also requires Steam's overall progress check.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LiveTransfer {
    pub step: &'static str,
    pub counter: &'static str,
    pub phase: &'static str,
    pub stopping: bool,
    pub controllable: bool,
    pub partial_progress: bool,
    pub paused_head: bool,
    pub position: usize,
    pub percent: f32,
    pub downloaded: u64,
    pub total: u64,
}

fn live_expression() -> String {
    format!(
        "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && (async () => {{
            const downloads = globalThis.SteamClient?.Downloads;
            if (typeof downloads?.RegisterForDownloadItems !== 'function' || typeof downloads?.RegisterForDownloadOverview !== 'function') return null;
            let lists, overview, summary;
            const items = downloads.RegisterForDownloadItems((_, value) => {{ lists = value; }});
            try {{
                summary = downloads.RegisterForDownloadOverview((value) => {{ overview = value; }});
                const end = Date.now() + 2000;
                while ((!lists || !overview) && Date.now() < end) await new Promise((done) => setTimeout(done, 100));
                if (!lists || !overview) return null;
                const local = (Array.isArray(lists) ? lists : []).filter(list => String(list?.remote_client_id) === '0');
                if (local.length !== 1 || !Array.isArray(local[0].item_data)) return null;
                const all = local[0].item_data;
                if (all.some(item => !Number.isInteger(item?.appid) || item.appid < 0)) return null;
                const entries = all.filter(item => item.appid > 0 && !item.completed);
                // The overview and local list arrive independently at startup.
                // A missing active row is not evidence that the queue is empty.
                if (overview.update_appid > 0 && ['Starting', 'Updating', 'Stopping', 'Downloading',
                    'Staging', 'Patching', 'Committing', 'Installing', 'Verifying'].includes(overview.update_state)
                    && !entries.some(item => item.appid === overview.update_appid)) return null;
                const partial = value => Number.isFinite(value) && value >= 0 && value < 100;
                const paused = item => item.paused === true || (overview.paused === true && overview.update_appid === item.appid);
                const waiting = entries.filter(item => !item.active && !paused(item) && Number.isInteger(item.queue_index) && item.queue_index >= 0);
                const first = entries.filter(item => item.queue_index === 0);
                const positions = new Map(waiting.sort((a,b) => a.queue_index - b.queue_index).map((item, index) => [item.appid, index + 1]));
                const snapshot = {{}};
                const unique = new Set(), duplicate = new Set();
                // History can briefly overlap the live entry. Neither a
                // duplicate nor a completed row proves absence or a pause.
                for (const item of all) {{
                    if (unique.has(item.appid)) duplicate.add(item.appid);
                    unique.add(item.appid);
                    if (item.completed) snapshot[item.appid] = {{ completed: true }};
                }}
                for (const item of entries) {{
                    const updates = (Array.isArray(item.update_type_info) ? item.update_type_info : []).filter((info) => info?.has_update);
                    const update = updates[0];
                    const mine = overview.update_appid === item.appid;
                    const itemPercent = item.overall_percent_complete;
                    const percent = mine ? overview.overall_percent_complete : itemPercent;
                    const current = mine ? String(overview.update_state || '') : '';
                    const steps = mine && Array.isArray(overview.progress) ? overview.progress : (Array.isArray(update?.progress) ? update.progress : []);
                    // The overview may lose its network step on pause. Use
                    // only this item's single, unambiguous active update.
                    const waiting = paused(item) || !item.active && Number.isInteger(item.queue_index) && item.queue_index >= 0;
                    const overviewStep = mine && Array.isArray(overview.progress) ? overview.progress[2] : undefined;
                    const itemStep = updates.length === 1 && Array.isArray(update.progress) ? update.progress[2] : undefined;
                    const download = waiting ? overviewStep ?? itemStep : steps[2];
                    // After the download Steam applies the update (Staging, Patching, Committing): the step under way
                    // is the first one after the download that has bytes and isn't finished.
                    const applying = steps.slice(3).filter((step) => Number(step?.bytes_total) > 0 && Number(step?.bytes_in_progress) < Number(step?.bytes_total));
                    const apply = applying.find((step) => Number(step?.bytes_in_progress) > 0) ?? applying[0];
                    snapshot[item.appid] = {{
                        paused: paused(item),
                        // Send only the scope or state observed, never Steam's error message.
                        pauseSource: !paused(item) ? '' : overview.paused === true && mine ? 'all'
                            : item.update_result === 12 && item.paused === true && item.active === false &&
                                overview.paused === false && !duplicate.has(item.appid) &&
                                ['','None','Paused'].includes(current) ? 'disk-full'
                            : !duplicate.has(item.appid) && item.active === false && item.paused === true
                                && typeof item.update_error === 'string' && item.update_error.trim() !== ''
                                && (item.update_result === undefined || Number.isInteger(item.update_result) && item.update_result > 0)
                                && ['', 'None', 'Paused'].includes(current) ? 'error'
                            : Number(item.deferred_time) > 0 ? 'deferred' : 'item',
                        pausedHead: item.paused === true && first.length === 1 && first[0] === item
                            && !duplicate.has(item.appid) && overview.paused === false
                            && (!overview.update_appid || mine || ['None', 'Completed'].includes(overview.update_state)),
                        unique: !duplicate.has(item.appid),
                        percentKnown: Number.isFinite(percent),
                        // The two callbacks arrive separately. A stale overview
                        // must never hide a completed or invalid item on cancel.
                        partialProgress: partial(percent) && (itemPercent === undefined || partial(itemPercent)),
                        controllable: !duplicate.has(item.appid) && (paused(item) ? typeof downloads.ResumeAppUpdate === 'function'
                            : mine && item.active === true && typeof downloads.PauseAppUpdate === 'function'),
                        active: item.active === true,
                        queued: Number.isInteger(item.queue_index) && item.queue_index >= 0,
                        position: positions.get(item.appid) || 0,
                        state: current,
                        counter: download == null ? 'missing' : download === overviewStep ? 'overview' : 'item',
                        percent: Number(percent) || 0,
                        downloaded: Number(download?.bytes_in_progress) || 0,
                        total: Number(download?.bytes_total) || 0,
                        applied: Number(apply?.bytes_in_progress) || 0,
                        applyTotal: Number(apply?.bytes_total) || 0,
                    }};
                }}
                return snapshot;
            }} finally {{
                try {{ items?.unregister?.(); }} catch {{}}
                try {{ summary?.unregister?.(); }} catch {{}}
            }}
        }})()"
    )
}

fn live_from(value: &Value) -> Option<LiveTransfer> {
    let flag = |key: &str| value[key].as_bool().unwrap_or(false);
    let bytes = |key: &str| value[key].as_f64().filter(|n| n.is_finite() && *n >= 0.0).unwrap_or(0.0) as u64;
    let overall = value["percent"].as_f64().filter(|n| n.is_finite()).map(|n| n as f32);
    let state = value["state"].as_str().unwrap_or("");
    let paused_download = matches!(state, "" | "None" | "Paused" | "Downloading");
    let stopping = state == "Stopping";
    let phase = if stopping {
        // A pause flag can arrive before Steam finishes stopping the transfer.
        "pending"
    } else if flag("paused") {
        "paused"
    } else if flag("active") {
        // Steam can reserve disk space before downloading. Only the later stages apply files.
        match state {
            "Preallocating" | "Preparing" => "pending",
            "" | "Downloading" | "None" => "downloading",
            "Staging" | "Patching" | "Committing" | "Verifying" | "Installing" => "installing",
            // Unknown states also include metadata and allocation. Do not
            // claim an install has begun without evidence of actual work.
            _ if bytes("total") > bytes("downloaded") && bytes("downloaded") > 0 => "downloading",
            _ if bytes("applied") > 0 || bytes("total") > 0 && bytes("downloaded") >= bytes("total") => "installing",
            _ => "pending",
        }
    } else if flag("queued") {
        "pending"
    } else {
        return None;
    };
    // Applying a patch has its own counters, often larger than the download.
    let (done, total) = if phase == "installing" { (bytes("applied"), bytes("applyTotal")) } else { (bytes("downloaded"), bytes("total")) };
    let controllable = flag("controllable") && matches!(phase, "paused" | "downloading");
    // Keep only an incomplete network step from the current snapshot when
    // paused or requeued. Completed counters can belong to a previous update.
    let waiting = matches!(phase, "paused" | "pending");
    let interrupted = if phase == "paused" { paused_download } else { !flag("active") && flag("queued") };
    let partial = done > 0 && done < total && value["unique"] != false && interrupted;
    let (done, total) = if waiting && !partial { (0, 0) } else { (done, total) };
    // Steam also reports a zero-progress reservation (often 2 GiB) for
    // pending disk work. Keep the overall percentage until that step starts.
    let total = if phase == "installing" && done == 0 { 0 } else { total };
    let done = done.min(total);
    // Pausing should not switch from network progress to installation progress.
    // A partial byte count alone never proves that cancellation is still safe.
    let percent = if total > 0 {
        (100.0 * done as f64 / total as f64) as f32
    } else {
        overall.unwrap_or(0.0).clamp(0.0, 100.0)
    };
    let partial_progress = !stopping && flag("partialProgress") && value["unique"] != false && value["percentKnown"] != false
        && overall.is_some_and(|p| (0.0..100.0).contains(&p))
        && (phase != "paused" || paused_download);
    let position = if phase == "pending" && !stopping { bytes("position") as usize } else { 0 };
    let paused_head = phase == "paused" && controllable && flag("pausedHead");
    // Record only why a row is waiting and which counter was used. Never
    // attribute a wait to gameplay based on coincident process activity.
    let step = match (phase, state) {
        _ if value["unique"] == false => "ambiguous",
        ("installing", "Staging") => "staging",
        ("installing", "Patching") => "patching",
        ("installing", "Committing") => "committing",
        ("installing", "Verifying") => "verifying",
        (_, "Stopping") => "stopping",
        // "all" is Steam's global pause: the person's "Pause all" or, possibly, Steam's own pause
        // while a game runs. Steam reports no field that tells the two apart.
        ("paused", _) => match value["pauseSource"].as_str() {
            Some("all") => "paused-all",
            Some("disk-full") if flag("unique") && value["active"] == false => "paused-disk-full",
            Some("error") => "paused-error",
            Some("deferred") => "paused-deferred",
            Some("item") => "paused-item",
            _ => "paused",
        },
        ("installing", _) => "disk",
        ("pending", _) if !flag("active") && flag("queued") => "queued",
        ("pending", "Preallocating") => "allocating",
        ("pending", "Preparing") => "preparing",
        ("pending", "Starting") => "starting",
        _ => "active",
    };
    let counter = if value["unique"] == false {
        "ambiguous"
    } else if phase == "installing" {
        "disk"
    } else if waiting && !partial && bytes("total") > 0 {
        "hidden"
    } else if total == 0 {
        "missing"
    } else {
        match value["counter"].as_str() {
            Some("item") => "item",
            Some("overview") => "overview",
            _ => "missing",
        }
    };
    Some(LiveTransfer { step, counter, phase, stopping, controllable, partial_progress, paused_head, position, percent, downloaded: done, total })
}

type Snapshot = std::sync::Arc<std::collections::HashMap<u32, LiveTransfer>>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct TransferSession {
    owner: Pid,
    // The local player, never the lender of a Steam Families licence.
    user: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadFailure { NoChannel, SigningIn, Loading }

impl TransferSession {
    pub(crate) fn for_player(self, player: u32) -> bool { self.user == player }

    fn current() -> Result<Self, ReadFailure> {
        let owner = steam_owner().ok_or(ReadFailure::NoChannel)?;
        let user = crate::steam_local_stats::active_user().filter(|id| *id != 0).ok_or(ReadFailure::SigningIn)?;
        Ok(Self { owner, user })
    }

    fn valid(self) -> bool { Self::current() == Ok(self) }
}

struct TransferRead {
    session: TransferSession,
    started: std::time::Instant,
    finished: std::time::Instant,
    result: Result<Snapshot, ReadFailure>,
}

impl TransferRead {
    fn reusable(&self, session: TransferSession, after: Option<std::time::Instant>, now: std::time::Instant) -> bool {
        self.session == session && after.is_none_or(|limit| self.started >= limit)
            && now.saturating_duration_since(self.finished) < Duration::from_secs(1)
    }
}

static LAST_TRANSFERS: tokio::sync::Mutex<Option<TransferRead>> = tokio::sync::Mutex::const_new(None);

/// A rejected pause can leave the observer holding the pre-pause snapshot.
pub(crate) async fn invalidate_transfers() {
    *LAST_TRANSFERS.lock().await = None;
}

/// Coalesce concurrent observers. A failed read replaces the previous
/// result, never masquerading as a confirmed empty queue.
pub(crate) async fn read_transfers(after: Option<std::time::Instant>) -> Result<(TransferSession, Snapshot), ReadFailure> {
    use std::time::Instant;
    let mut cached = LAST_TRANSFERS.lock().await;
    let session = match TransferSession::current() {
        Ok(session) => session,
        Err(error) => { *cached = None; return Err(error); }
    };
    let started = Instant::now();
    if let Some(entry) = cached.as_ref().filter(|entry| entry.reusable(session, after, started)) {
        return entry.result.clone().map(|values| (session, values));
    }
    *cached = None;
    let read = async {
        let socket = connect(session.owner).await?;
        let data = evaluate_value(socket, &live_expression()).await?;
        let mut values = std::collections::HashMap::new();
        for (id, item) in data.as_object()? {
            let id = id.parse::<u32>().ok()?;
            if item["completed"] == true { continue; }
            if !item["active"].is_boolean() || !item["queued"].is_boolean() || !item["paused"].is_boolean() {
                return None;
            }
            if let Some(value) = live_from(item) { values.insert(id, value); }
        }
        Some(std::sync::Arc::new(values))
    };
    let result = tokio::time::timeout(Duration::from_secs(4), read).await.ok().flatten().ok_or(ReadFailure::Loading);
    if TransferSession::current()? != session { return Err(ReadFailure::SigningIn); }
    *cached = Some(TransferRead { session, started, finished: Instant::now(), result: result.clone() });
    result.map(|values| (session, values))
}

/// Observers can still display manifest progress without enabling controls.
pub(crate) async fn live_transfers() -> Snapshot {
    read_transfers(None).await.map(|(_, values)| values).unwrap_or_default()
}

pub(crate) async fn live_transfer(appid: u32) -> Option<LiveTransfer> {
    live_transfers().await.get(&appid).cloned()
}

#[path = "steam_licenses.rs"]
pub(crate) mod licenses;
#[path = "steam_options.rs"]
pub(crate) mod options;
#[path = "steam_play.rs"]
pub(crate) mod play;
#[path = "steam_chat.rs"]
pub(crate) mod chat;
#[path = "steam_friend_notices.rs"]
pub(crate) mod friend_notices;
#[path = "steam_removal.rs"]
pub(crate) mod removal;
#[path = "steam_menu_guard.rs"]
mod guard;
pub(crate) use guard::{can_present_install, foreground_changed, menu_guard, yield_foreground, SteamFocus};

#[path = "steam_install_client.rs"]
pub(crate) mod installation;

// Install readiness is a boolean, while the queue and progress queries return objects.
// In particular, false means "not ready yet", not a lost reply.
fn evaluation_result(reply: &mut Value) -> Option<Value> {
    let value = reply["result"]["result"]["value"].take();
    (value.is_boolean() || value.is_object()).then_some(value)
}

async fn evaluate_value(mut socket: WebSocketStream<TcpStream>, expression: &str) -> Option<Value> {
    evaluate_on(&mut socket, 1, expression).await
}

async fn evaluate_on(socket: &mut WebSocketStream<TcpStream>, id: u64, expression: &str) -> Option<Value> {
    socket.send(Message::Text(json!({
        "id": id, "method": "Runtime.evaluate",
        "params": { "expression": expression, "returnByValue": true, "awaitPromise": true },
    }).to_string().into())).await.ok()?;
    while let Some(message) = socket.next().await {
        if let Message::Text(text) = message.ok()? {
            let mut reply: Value = serde_json::from_str(&text).ok()?;
            if reply["id"].as_u64() == Some(id) {
                if reply["result"].get("exceptionDetails").is_some() { return None; }
                return evaluation_result(&mut reply);
            }
        }
    }
    None
}

async fn evaluate(mut socket: WebSocketStream<TcpStream>, expression: &str) -> Option<()> {
    socket.send(Message::Text(json!({
        "id": 1, "method": "Runtime.evaluate",
        "params": { "expression": expression, "returnByValue": true, "awaitPromise": true },
    }).to_string().into())).await.ok()?;
    while let Some(message) = socket.next().await {
        let message = message.ok()?;
        if let Message::Text(text) = message {
            let reply: Value = serde_json::from_str(&text).ok()?;
            if reply["id"].as_u64() == Some(1) {
                return (reply["result"]["result"]["value"].as_bool() == Some(true)
                    && reply["result"].get("exceptionDetails").is_none()).then_some(());
            }
        }
    }
    None
}

const START_LIMIT: Duration = Duration::from_secs(90);

/// Steam's own self-update window («Updating Steam…»): `-silent` keeps the client out of sight, but not this.
const SELF_UPDATE_CLASS: &str = "BootstrapUpdateUIClass";

/// Andrea, 17 Dec: updating Crimson Desert from Aster, Steam's «Updating Steam» window came up over Aster
/// and closed again. Start Steam in the background and, while it gets ready, keep its self-update window
/// hidden: it only shows progress and closes by itself, so hiding it changes nothing else.
pub(crate) fn open_silently(client: &Path, uri: &str) -> Result<(), String> {
    let mut command = std::process::Command::new(client);
    if let Some(parent) = client.parent() { command.current_dir(parent); }
    command.arg("-silent");
    if !uri.is_empty() { command.arg(uri); }
    spawn_silently(&mut command).map(drop)
}

pub(crate) fn spawn_silently(command: &mut std::process::Command) -> Result<std::process::Child, String> {
    let cold_start = !crate::steam_install::steam_running(&mut System::new());
    let mut startup = crate::launcher::launch_windows::SteamStartup::capture();
    let child = command.spawn().map_err(|error| format!("Couldn't start Steam: {error}"))?;
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + if cold_start { START_LIMIT } else { Duration::from_secs(3) };
        while std::time::Instant::now() < deadline {
            if cold_start { hide_self_update_windows(); }
            if startup.as_mut().is_some_and(|watch| !watch.observe()) { startup = None; }
            if !cold_start && startup.is_none() { break; }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    Ok(child)
}

fn hide_self_update_windows() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId,
        IsWindowVisible, ShowWindowAsync, SW_HIDE};
    unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> i32 {
        let mut class = [0u16; 64];
        let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
        if length > 0 && unsafe { IsWindowVisible(hwnd) } != 0
            && String::from_utf16_lossy(&class[..length as usize]) == SELF_UPDATE_CLASS {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            unsafe { (*(found as *mut Vec<(HWND, u32)>)).push((hwnd, pid)) };
        }
        1
    }
    let mut found: Vec<(HWND, u32)> = Vec::new();
    unsafe { EnumWindows(Some(visit), &mut found as *mut _ as LPARAM) };
    if found.is_empty() { return; }
    for (hwnd, pid) in found {
        let steam = crate::launcher::exe_of(pid).is_some_and(|path|
            crate::launcher::file_name(&path).eq_ignore_ascii_case("steam.exe")
            && crate::steam_dialog_frame::installed_steam_executable(&path));
        let mut current = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut current) };
        if current != pid { continue; }
        if steam && unsafe { ShowWindowAsync(hwnd, SW_HIDE) } != 0 {
            crate::log::info("steam update: Steam's self-update window kept out of sight");
        }
    }
}

/// Steam's open UI connection, starting a closed Steam in the background first when it can.
async fn owner_or_start() -> Result<Pid, String> {
    if let Some(owner) = steam_owner() { return Ok(owner); }
    if !can_start() { return Err(UNAVAILABLE.to_owned()); }
    let client = crate::library::steam::steam_client().ok_or(UNAVAILABLE)?;
    open_silently(&client, "")?;
    let deadline = tokio::time::Instant::now() + START_LIMIT;
    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(750)).await;
        if let Some(owner) = steam_owner() { return Ok(owner); }
    }
    Err(UNAVAILABLE.to_owned())
}

/// Append requested updates in order. Never resume a different title or override a manual pause.
fn queue_expression(appids: &[u32], ready_ms: u32) -> String {
    let list = appids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    format!(
        "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && (async () => {{
            const downloads = globalThis.SteamClient?.Downloads;
            if (['QueueAppUpdate', 'SetQueueIndex', 'ResumeAppUpdate', 'RegisterForDownloadItems', 'RegisterForDownloadOverview'].some((name) => typeof downloads?.[name] !== 'function')) return null;
            const requested = [...new Set([{list}])];
            let items, overview;
            const byId = new Map();
            const find = id => byId.get(id);
            const submitted = new Set();
            const queued = item => Number.isInteger(item?.queue_index) && item.queue_index >= 0;
            const paused = item => item?.paused === true || (overview?.paused === true && overview.update_appid === item?.appid);
            const eligible = item => !!item && !item.completed && !paused(item);
            const inLine = item => item?.active === true || queued(item);
            const handle = downloads.RegisterForDownloadItems((_, lists) => {{
                const local = (Array.isArray(lists) ? lists : []).filter(list => String(list?.remote_client_id) === '0');
                items = local.length === 1 && Array.isArray(local[0].item_data) ? local[0].item_data : undefined;
                byId.clear();
                for (const item of items || []) {{
                    if (!Number.isInteger(item?.appid) || item.appid < 0) {{
                        byId.clear();
                        items = undefined;
                        break;
                    }}
                    byId.set(item.appid, byId.has(item.appid) ? null : item);
                }}
            }});
            let summary;
            const until = async (test, ms) => {{
                const end = Date.now() + ms;
                while (Date.now() < end) {{ if (test()) return true; await new Promise((done) => setTimeout(done, 150)); }}
                return test();
            }};
            try {{
                summary = downloads.RegisterForDownloadOverview(value => {{ overview = value; }});
                // At sign-in Steam can send an empty or partial list before the library is ready.
                await until(() => overview && requested.every(find), {ready_ms});
                if (!items || !overview) return null;
                const wanted = requested.filter(id => eligible(find(id)));
                let next = Math.max(-1, ...items.filter(queued).map(item => item.queue_index)) + 1;
                for (const id of wanted) {{
                    if (!eligible(find(id)) || inLine(find(id))) continue;
                    submitted.add(id);
                    try {{
                        await downloads.QueueAppUpdate(id, '0');
                        const item = find(id);
                        if (eligible(item) && !item.active) {{
                            // A new game can enter the queue while Steam processes our request.
                            const tail = Math.max(-1, ...items.filter(other => other.appid !== id && queued(other))
                                .map(other => other.queue_index)) + 1;
                            next = Math.max(next, tail);
                            await downloads.SetQueueIndex(id, next++, '0');
                        }}
                    }} catch {{ /* Only a later item event or the manifest can confirm acceptance. */ }}
                }}
                if (submitted.size) {{
                    await until(() => items?.some(item => item.active || item.queue_index === 0), 2000);
                    const head = items?.filter(item => item.queue_index === 0);
                    // The items callback can clear active before the overview
                    // finishes committing the previous game. Keep Steam's order.
                    const busy = overview?.update_appid > 0 &&
                        !['', 'None', 'Paused', 'Queued', 'Scheduled', 'Completed'].includes(String(overview.update_state || ''));
                    if (head?.length === 1 && submitted.has(head[0].appid) && eligible(find(head[0].appid))
                        && overview?.paused === false && !busy && !items.some(item => item.active)) {{
                        try {{ await downloads.ResumeAppUpdate(head[0].appid, '0'); }} catch {{ /* Keep observing the queue. */ }}
                    }}
                }}
                // A missing or ambiguous item cannot confirm a transfer. Rust
                // can still verify a very short update from the exact manifest.
                const confirmed = id => (eligible(find(id)) && inLine(find(id)))
                    || (submitted.has(id) && find(id)?.completed === true);
                await until(() => wanted.every(confirmed), 6000);
                return {{ started: wanted.filter(confirmed) }};
            }} finally {{
                try {{ handle?.unregister?.(); }} catch {{}}
                try {{ summary?.unregister?.(); }} catch {{}}
            }}
        }})()"
    )
}

/// The titles Steam now has running or in its queue.
pub(crate) async fn queue_updates(appids: &[u32], user: u32, pending: impl Fn(u32) -> bool) -> Result<Vec<u32>, String> {
    if appids.is_empty() { return Ok(Vec::new()); }
    let initial = steam_owner();
    let owner = match initial { Some(pid) => pid, None => owner_or_start().await? };
    // The local queue can still be empty while Steam signs in. Wait for the
    // initial list rather than submitting the same operation a second time.
    let ready_ms = if initial.is_none() { 60_000 } else { 5_000 };
    let ask = async {
        // Steam's local listener may be ready before its shared page exists.
        // Retry only the connection, never a command with an uncertain result.
        let mut current = owner;
        let socket = loop {
            if let Some(active) = crate::steam_local_stats::active_user().filter(|id| *id != 0) {
                if active != user { return None; }
                if let Some(socket) = connect(current).await { break socket; }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            current = steam_owner()?;
        };
        let ids: Vec<_> = appids.iter().copied().filter(|&id| pending(id)).collect();
        if ids.is_empty() { return Some(json!({ "started": [] })); }
        let session = TransferSession { owner: current, user };
        if !session.valid() { return None; }
        let reply = evaluate_value(socket, &queue_expression(&ids, ready_ms)).await?;
        session.valid().then_some(reply)
    };
    let timeout = Duration::from_millis(u64::from(ready_ms) + 15_000);
    let value = tokio::time::timeout(timeout, ask).await.ok().flatten();
    invalidate_transfers().await;
    let value = value.ok_or(UNAVAILABLE)?;
    let ids = value["started"].as_array().ok_or(UNAVAILABLE)?;
    Ok(ids.iter().filter_map(|id| id.as_u64()).filter_map(|id| u32::try_from(id).ok())
        .filter(|id| appids.contains(id)).collect())
}

/// Steam's own «Verify integrity of game files», asked through the same page Steam's library uses. The
/// call is not awaited: Steam answers when the check ends, which can take many minutes. The caller
/// follows the game's record to see it start and finish.
fn verify_expression(appid: u32) -> String {
    format!(
        "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && (() => {{
            const apps = globalThis.SteamClient?.Apps;
            if (typeof apps?.VerifyApp !== 'function') return false;
            try {{
                const answer = apps.VerifyApp({appid});
                if (answer && typeof answer.catch === 'function') answer.catch(() => {{}});
            }} catch {{ return false; }}
            return true;
        }})()"
    )
}

/// Ask the open Steam (or a closed one, started in the background) to check a game's files, without
/// any Steam window. Err when Steam's page isn't reachable or doesn't offer the check.
pub(crate) async fn verify_app(appid: u32, user: u32) -> Result<(), String> {
    let owner = match steam_owner() { Some(pid) => pid, None => owner_or_start().await? };
    let ask = async {
        let mut current = owner;
        let socket = loop {
            if let Some(active) = crate::steam_local_stats::active_user().filter(|id| *id != 0) {
                if active != user { return None; }
                if let Some(socket) = connect(current).await { break socket; }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            current = steam_owner()?;
        };
        let session = TransferSession { owner: current, user };
        if !session.valid() { return None; }
        evaluate(socket, &verify_expression(appid)).await?;
        session.valid().then_some(())
    };
    tokio::time::timeout(Duration::from_secs(75), ask).await.ok().flatten().ok_or_else(|| UNAVAILABLE.to_owned())
}

// Check the selected title again on Steam's local device before sending a
// single command. A global pause is never changed on behalf of another game.
fn transfer_expression(appid: u32, pause: bool, managed: bool) -> String {
    format!(
        "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && (async () => {{
            const downloads = globalThis.SteamClient?.Downloads;
            const pause = {pause};
            const command = pause ? 'PauseAppUpdate' : 'ResumeAppUpdate';
            if ([command, 'RegisterForDownloadItems', 'RegisterForDownloadOverview']
                .some(name => typeof downloads?.[name] !== 'function')) return false;
            let item, overview, summary, all;
            let watchingPause = false, sawStopping = false, lostItem = false;
            const stopping = () => overview?.update_appid === {appid} && overview.update_state === 'Stopping';
            const handle = downloads.RegisterForDownloadItems((_, lists) => {{
                const local = (Array.isArray(lists) ? lists : []).filter(list => String(list?.remote_client_id) === '0');
                all = local.length === 1 && Array.isArray(local[0].item_data) ? local[0].item_data : [];
                const matches = all.filter(entry => entry?.appid === {appid});
                item = matches.length === 1 ? matches[0] : undefined;
                if (watchingPause && (!item || item.completed === true)) lostItem = true;
            }});
            const until = async (test, ms) => {{
                const end = Date.now() + ms;
                while (Date.now() < end) {{ if (test()) return true; await new Promise((done) => setTimeout(done, 150)); }}
                return test();
            }};
            const paused = () => item?.paused === true || (overview?.paused === true && overview.update_appid === {appid});
            const running = () => !!item && !paused() && (item.active === true
                || Number.isInteger(item.queue_index) && item.queue_index >= 0);
            const completed = () => item?.completed === true;
            try {{
                summary = downloads.RegisterForDownloadOverview(value => {{
                    overview = value;
                    if (watchingPause && stopping()) sawStopping = true;
                }});
                if (!await until(() => !!item && !!overview, 3000)) return false;
                const accepted = () => !!item && !!overview && !stopping() && (completed() ? !pause : pause ? paused() : running());
                if (accepted()) return true;
                if (!item || !overview || completed() || stopping()) return false;
                if (pause ? item.active !== true || overview.update_appid !== {appid}
                    || !['', 'None', 'Downloading'].includes(String(overview.update_state || '')) : !paused()) return false;
                if ({managed}) {{
                    // A queued install can wait through a Steam reconnect. Never take
                    // the slot back from a transfer that has started in the meantime.
                    if (overview.update_appid > 0 && overview.update_appid !== {appid}
                        && !['None', 'Paused', 'Queued', 'Scheduled', 'Completed'].includes(overview.update_state)) return false;
                    if (all.some(entry => !Number.isInteger(entry?.appid) || entry.appid < 0)) return false;
                    const others = all.filter(entry => !entry.completed && entry.appid !== {appid});
                    if (others.some(entry => entry.active === true && entry.paused !== true)) return false;
                    if (others.some(entry => entry.paused !== true && Number.isInteger(entry.queue_index) && entry.queue_index >= 0)
                        && (item.queue_index !== 0 || others.some(entry => entry.queue_index === 0)
                            || item.paused !== true || overview.paused !== false)) return false;
                }}
                watchingPause = pause;
                const reply = await downloads[command]({appid}, '0');
                if (!pause) return await until(accepted, 6000);
                if (reply === false) return false;
                const deadline = Date.now() + 18000;
                const settled = () => lostItem || (item?.paused === true && accepted());
                // Steam may publish a direct pause or a delayed Stopping state.
                // Only an observed stop for this app justifies a longer wait.
                if (!await until(settled, 9000) && sawStopping) {{
                    await until(settled, deadline - Date.now());
                }}
                return !lostItem && item?.paused === true && accepted();
            }} finally {{
                try {{ summary?.unregister?.(); }} catch {{}}
                try {{ handle?.unregister?.(); }} catch {{}}
            }}
        }})()"
    )
}

pub(crate) async fn continue_transfer(appid: u32) -> Result<(), String> {
    transfer_control(appid, false, false, TransferSession::current().map_err(|_| UNAVAILABLE)?).await
}

pub(crate) async fn continue_queued(appid: u32, session: TransferSession, paused_head: bool) -> Result<(), String> {
    transfer_control(appid, false, paused_head, session).await
}

pub(crate) async fn pause_transfer(appid: u32) -> Result<(), String> {
    transfer_control(appid, true, false, TransferSession::current().map_err(|_| UNAVAILABLE)?).await
}

async fn transfer_control(appid: u32, pause: bool, managed: bool, session: TransferSession) -> Result<(), String> {
    if appid == 0 { return Err(UNAVAILABLE.to_owned()); }
    // Controls are offered only for a live local transfer. A stale button
    // must not start Steam again after the user has closed it.
    let ask = async {
        let socket = connect(session.owner).await?;
        if !session.valid() { return None; }
        evaluate(socket, &transfer_expression(appid, pause, managed)).await
    };
    let limit = Duration::from_secs(if pause { 24 } else { 12 });
    let result = tokio::time::timeout(limit, ask).await.ok().flatten();
    invalidate_transfers().await;
    result.filter(|_| session.valid()).ok_or_else(|| UNAVAILABLE.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(web_socket_debugger_url: &str) -> Target {
        Target {
            kind: "page".into(), title: "SharedJSContext".into(), url: PAGE.into(),
            web_socket_debugger_url: Some(web_socket_debugger_url.into()),
        }
    }

    #[test]
    fn only_connects_to_one_local_steam_page() {
        let valid = "ws://127.0.0.1:8080/devtools/page/12aB";
        assert_eq!(shared_context(&[target(valid)]).as_deref(), Some(valid));
        assert_eq!(shared_context(&[target(valid), target(valid)]), None);
        assert_eq!(shared_context(&[target("ws://localhost:8080/devtools/page/12aB")]), None);
        assert_eq!(shared_context(&[target("ws://127.0.0.1:8080/devtools/page/12aB?args")]), None);
        let mut wrong_page = target(valid);
        wrong_page.url = "https://store.steampowered.com/".into();
        assert_eq!(shared_context(&[wrong_page]), None);
        let mut stamped = target(valid);
        stamped.url = format!("{PAGE}?CLSTAMP=123");
        assert_eq!(shared_context(&[stamped]).as_deref(), Some(valid));
    }

    #[test]
    fn a_table_that_grows_between_the_two_calls_is_read_again() {
        // Windows first names a size, then a connection opens and the table no longer fits twice.
        let mut needs = vec![40u32, 4000, 8000];
        let mut calls = 0;
        let table = read_growing_table(|data, size| {
            calls += 1;
            let need = needs.first().copied().unwrap_or(8000);
            if !needs.is_empty() { needs.remove(0); }
            if data.is_null() || *size < need {
                *size = need;
                return ERROR_INSUFFICIENT_BUFFER;
            }
            unsafe { *data.cast::<u32>() = 7 };
            0
        }).unwrap();
        assert_eq!((calls, table[0]), (4, 7));
        assert!(table.len() * 4 >= 8000);
        // Any other error, an absurd size or a table that never settles is not a table.
        assert!(read_growing_table(|_, _| 5).is_none());
        assert!(read_growing_table(|_, size| { *size = TCP_TABLE_LIMIT + 1; ERROR_INSUFFICIENT_BUFFER }).is_none());
        assert!(read_growing_table(|_, size| { *size += 4096; ERROR_INSUFFICIENT_BUFFER }).is_none());
    }

    #[test]
    fn the_port_owner_is_the_loopback_socket_in_the_asked_state() {
        let port = |n: u16| u32::from(n.to_be());
        let listen = MIB_TCP_STATE_LISTEN as u32;
        let established = MIB_TCP_STATE_ESTAB as u32;
        let mut table = vec![3u32];
        table.extend([listen, 0, port(8080), 0, 0, 11]);
        table.extend([listen, LOOPBACK, port(8080), 0, 0, 22]);
        table.extend([established, LOOPBACK, port(8080), LOOPBACK, port(50123), 33]);
        // Space the read left unused after the rows is not part of the table.
        table.extend([listen, LOOPBACK, port(8080), 0, 0, 44]);
        assert_eq!(owner_in(&table, listen, None), Ok(Some(Pid::from_u32(22))));
        assert_eq!(owner_in(&table, established, Some(50123)), Ok(Some(Pid::from_u32(33))));
        assert_eq!(owner_in(&table, established, Some(50124)), Ok(None));
        assert_eq!(owner_in(&[0], listen, None), Ok(None));
        assert_eq!(owner_in(&[5, 1, 2, 3], listen, None), Err(()));
        assert_eq!(owner_in(&[], listen, None), Err(()));
    }

    #[test]
    fn steam_is_gone_only_when_windows_says_so_or_after_two_unreadable_looks() {
        use std::time::Instant;
        let (steam, other) = (Pid::from_u32(91), Pid::from_u32(92));
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut memory = OwnerMemory::default();
        assert_eq!(memory.settle(OwnerLook::Unreadable, at(0)), None);
        assert_eq!(memory.settle(OwnerLook::Steam(steam), at(1)), Some(steam));
        // One unreadable look keeps the session, the second in a row ends it.
        assert_eq!(memory.settle(OwnerLook::Unreadable, at(2)), Some(steam));
        assert_eq!(memory.settle(OwnerLook::Unreadable, at(3)), None);
        assert_eq!(memory.settle(OwnerLook::Unreadable, at(4)), None);
        // A good look in between starts the count again.
        assert_eq!(memory.settle(OwnerLook::Steam(steam), at(5)), Some(steam));
        assert_eq!(memory.settle(OwnerLook::Unreadable, at(6)), Some(steam));
        assert_eq!(memory.settle(OwnerLook::Steam(steam), at(7)), Some(steam));
        assert_eq!(memory.settle(OwnerLook::Unreadable, at(8)), Some(steam));
        // A port Windows reports as free, or taken by another Steam process, is believed at once.
        assert_eq!(memory.settle(OwnerLook::Steam(steam), at(9)), Some(steam));
        assert_eq!(memory.settle(OwnerLook::Absent, at(10)), None);
        assert_eq!(memory.settle(OwnerLook::Unreadable, at(11)), None);
        assert_eq!(memory.settle(OwnerLook::Steam(other), at(12)), Some(other));
        // An owner seen long ago doesn't stand in for a look that failed now.
        assert_eq!(memory.settle(OwnerLook::Unreadable, at(12) + OWNER_MEMORY), None);
    }

    #[test]
    fn preserves_an_explicit_not_ready_response_from_the_installer() {
        for value in [json!(false), json!(true), json!({"started": [5]})] {
            let mut reply = json!({"result":{"result":{"value":value}}});
            assert_eq!(evaluation_result(&mut reply), Some(value));
        }
        assert_eq!(evaluation_result(&mut json!({"result":{"result":{"value":null}}})), None);
    }

    #[test]
    fn download_space_requires_a_unique_inactive_paused_item() {
        let row = json!({"paused": true, "unique": true, "active": false, "pauseSource": "disk-full"});
        assert_eq!(live_from(&row).unwrap().step, "paused-disk-full");
        for (field, value) in [("unique", json!(false)), ("active", json!(true)), ("state", json!("Stopping")),
                               ("unique", Value::Null), ("active", Value::Null), ("pauseSource", json!("disk"))] {
            let mut item = row.clone();
            item[field] = value;
            assert_ne!(live_from(&item).unwrap().step, "paused-disk-full");
        }
        let running = json!({"active": true, "unique": true, "pauseSource": "disk-full"});
        assert_eq!(live_from(&running).unwrap().step, "active");
    }

    #[test]
    fn pause_cause_is_a_fixed_code_never_steam_text() {
        for (source, step) in [("item", "paused-item"), ("all", "paused-all"), ("deferred", "paused-deferred"),
            ("error", "paused-error"), ("", "paused"), ("C:\\Games", "paused")] {
            assert_eq!(live_from(&json!({"paused": true, "pauseSource": source})).unwrap().step, step);
        }
        let running = json!({"active": true, "state": "Downloading", "pauseSource": "all"});
        assert_eq!(live_from(&running).unwrap().step, "active");
    }

    #[test]
    fn only_a_live_controllable_pause_can_unblock_the_head() {
        let mut row = json!({"paused": true, "pausedHead": true, "controllable": true});
        assert!(live_from(&row).unwrap().paused_head);
        row["controllable"] = json!(false);
        assert!(!live_from(&row).unwrap().paused_head);
        row["controllable"] = json!(true);
        row["pausedHead"] = Value::Null;
        assert!(!live_from(&row).unwrap().paused_head);
    }

    #[test]
    fn cancellation_requires_consistent_progress_even_when_resume_is_available() {
        for partial in [true, false] {
            let item = json!({"paused": true, "unique": true, "controllable": true,
                "partialProgress": partial, "percent": 33});
            let live = live_from(&item).unwrap();
            assert!(live.controllable);
            assert_eq!(live.partial_progress, partial);
        }
    }

    #[test]
    fn client_disk_steps_only_describe_the_unique_active_item() {
        for (state, step) in [("Staging", "staging"), ("Patching", "patching"), ("Committing", "committing"),
            ("Verifying", "verifying"), ("Installing", "disk")] {
            let mut item = json!({"active":true,"unique":true,"state":state,"applied":5,"applyTotal":10});
            let live = live_from(&item).unwrap();
            assert_eq!((live.step, live.counter), (step, "disk"));
            assert_eq!((live.phase, live.downloaded, live.total, live.percent), ("installing", 5, 10, 50.0));
            item["unique"] = json!(false);
            assert_eq!(live_from(&item).unwrap().step, "ambiguous");
            item["unique"] = json!(true);
            item["active"] = json!(false);
            item["queued"] = json!(true);
            assert_eq!(live_from(&item).unwrap().step, "queued");
        }
    }

    #[test]
    fn interrupted_download_keeps_current_bytes_without_reusing_stale_steps() {
        for paused in [true, false] {
            let item = json!({ "queued": true, "paused": paused, "unique": true, "position": 2, "percentKnown": false,
                "downloaded": 937_192_112u64, "total": 11_036_197_232u64 });
            let p = live_from(&item).unwrap();
            assert_eq!((p.downloaded, p.total), (937_192_112, 11_036_197_232));
            assert_eq!(p.percent.round(), 8.0);
            assert_eq!(p.position, if paused { 0 } else { 2 });
            for (field, invalid) in [("unique", json!(false)), ("total", json!(1)), ("downloaded", json!(0))] {
                let mut next = item.clone();
                next[field] = invalid;
                let p = live_from(&next).unwrap();
                assert_eq!((p.downloaded, p.total), (0, 0));
            }
        }
        let p = live_from(&json!({"paused": true, "downloaded": 100, "total": 100, "applied": 12,
            "applyTotal": 450, "percent": 64})).unwrap();
        assert_eq!((p.downloaded, p.total, p.percent), (0, 0, 64.0));
    }

    #[test]
    fn pause_preserves_network_progress_for_metro_and_sonic() {
        for (overall, done, total, expected) in [
            (7, 1_537_936_096u64, 14_853_019_168u64, 10.354),
            (28, 4_919_510_704, 14_812_981_088, 33.211),
            (1, 187_498_352, 395_076_400, 47.459),
        ] {
            let mut item = json!({"active": true, "queued": true, "state": "Downloading",
                "percent": overall, "percentKnown": true, "downloaded": done, "total": total,
                "partialProgress": true, "controllable": true, "unique": true});
            let running = live_from(&item).unwrap();
            item["active"] = json!(false);
            item["paused"] = json!(true);
            item["state"] = json!("");
            let paused = live_from(&item).unwrap();
            assert_eq!((paused.phase, paused.downloaded, paused.total), ("paused", done, total));
            assert_eq!(paused.percent, running.percent);
            assert!((paused.percent - expected).abs() < 0.001);
            assert!(paused.partial_progress);
        }
    }

    #[test]
    fn displayed_bytes_cannot_authorize_removal_or_replace_disk_progress() {
        let item = json!({"paused": true, "state": "Paused", "percent": 28, "unique": true,
            "partialProgress": true, "controllable": true, "downloaded": 33, "total": 100});
        for (field, invalid) in [
            ("percent", json!(100)), ("percent", json!(null)), ("percent", json!(-1)),
            ("percentKnown", json!(false)), ("partialProgress", json!(false)),
        ] {
            let mut next = item.clone();
            next[field] = invalid;
            let paused = live_from(&next).unwrap();
            assert_eq!(paused.percent, 33.0);
            assert!(paused.controllable && !paused.partial_progress);
        }
        for state in ["Staging", "Patching", "Verifying", "Committing", "Installing"] {
            let mut next = item.clone();
            next["state"] = json!(state);
            next["applied"] = json!(60);
            next["applyTotal"] = json!(120);
            let paused = live_from(&next).unwrap();
            assert_eq!((paused.downloaded, paused.total, paused.percent), (0, 0, 28.0));
            assert!(!paused.partial_progress);
            next["paused"] = json!(false);
            next["active"] = json!(true);
            let applying = live_from(&next).unwrap();
            assert_eq!((applying.phase, applying.downloaded, applying.total, applying.percent), ("installing", 60, 120, 50.0));
            assert!(!applying.controllable);
        }
    }

    #[test]
    fn transfer_cache_is_scoped_to_the_active_player_and_helper() {
        use std::time::Instant;
        let session = TransferSession { owner: Pid::from_u32(91), user: 7 };
        let started = Instant::now();
        let finished = started + Duration::from_millis(220);
        let entry = TransferRead { session, started, finished, result: Ok(Default::default()) };
        assert!(entry.reusable(session, None, finished));
        assert!(!entry.reusable(session, Some(finished), finished));
        assert!(!entry.reusable(session, None, finished + Duration::from_secs(1)));
        assert!(!entry.reusable(TransferSession { user: 8, ..session }, None, finished));
        assert!(!entry.reusable(TransferSession { owner: Pid::from_u32(92), ..session }, None, finished));
    }

    #[test]
    fn stopping_blocks_the_next_install_and_exposes_no_controls() {
        for paused in [true, false] {
            let item = live_from(&json!({"state": "Stopping", "paused": paused, "active": true,
                "downloaded": 99, "total": 100, "controllable": true, "partialProgress": true,
                "percent": 99, "unique": true, "percentKnown": true})).unwrap();
            assert_eq!(item.phase, "pending");
            assert!(item.stopping && !item.controllable && !item.partial_progress);
        }
    }

    #[test]
    fn live_state_follows_steam_downloads_page() {
        let live = |value: Value| live_from(&value);
        assert_eq!(live(json!({ "paused": false, "active": true, "queued": true, "state": "Downloading", "percent": 27 }))
            .map(|t| (t.phase, t.percent)), Some(("downloading", 27.0)));
        assert_eq!(live(json!({ "active": true, "queued": true, "state": "Staging", "percent": 60 })).map(|t| t.phase), Some("installing"));
        // As read on 9 Dec, Sonic Racing after its 395 MB download: Patching 9.0 of 18.1 GB, overall 49 %.
        assert_eq!(live(json!({ "paused": false, "active": true, "queued": true, "state": "Patching", "percent": 49,
            "downloaded": 395_076_400u64, "total": 395_076_400u64, "applied": 9_045_276_820u64, "applyTotal": 18_100_896_889u64 }))
            .map(|t| (t.phase, t.percent.round(), t.downloaded, t.total)), Some(("installing", 50.0, 9_045_276_820, 18_100_896_889)));
        assert_eq!(live(json!({ "active": true, "queued": true, "state": "Downloading", "percent": 3,
            "downloaded": 100, "total": 400, "applied": 0, "applyTotal": 800 })).map(|t| (t.phase, t.percent, t.downloaded)),
            Some(("downloading", 25.0, 100)));
        assert_eq!(live(json!({ "active": false, "queued": true })).map(|t| t.phase), Some("pending"));
        assert_eq!(live(json!({ "active": false, "queued": false })), None);
        assert_eq!(live(json!({ "active": true, "paused": true, "state": "Downloading" })).map(|t| t.phase), Some("paused"));
        assert_eq!(live(json!({"active": true, "state": "Starting"})).unwrap().phase, "pending");
        let commit = live(json!({"active":true,"state":"Committing","percent":97,"applyTotal":2147483648u64})).unwrap();
        assert_eq!((commit.phase, commit.total, commit.percent), ("installing", 0, 97.0));
        // Bytes never exceed their total, whatever Steam sends.
        assert_eq!(live(json!({ "active": true, "queued": true, "downloaded": 9, "total": 4 })).map(|t| t.downloaded), Some(4));
    }

    #[test]
    #[ignore = "requires a running local Steam with its UI connection already available"]
    fn reads_live_steam_install_capabilities_without_modifying_any_game() {
        let owner = steam_owner().expect("Steam owns the local UI listener");
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let data = runtime.block_on(async { tokio::time::timeout(Duration::from_secs(8), async {
            let socket = connect(owner).await?;
            evaluate_value(socket, r#"(location.origin + location.pathname) === 'https://steamloopback.host/index.html' && document.title === 'SharedJSContext' && (async()=>{
                const {Apps,Installs,InstallFolder}=SteamClient;
                const current=await Installs.GetInstallManagerInfo();
                const folders=await InstallFolder.GetInstallFolders();
                const terms=await Apps.LoadEula(584400);
                const describes = list => Array.isArray(list) ? [list.length, list[0]?.nAppID === 729460] : null;
                return {state:current?.eInstallState,qaGame:current?.currentAppID === 729460,
                    unset:!current?.currentAppID,apps:describes(current?.rgApps),ids:describes(current?.rgAppIDs),
                    folder:current?.iInstallFolder, error:current?.eAppError, libraries:folders.filter(f=>f.bIsMounted).length,
                    removal:['OpenUninstallWizard','RegisterForShowConfirmUninstall','RegisterForShowFailedUninstall'].every(k=>typeof Installs[k]==='function'),
                    terms:terms.map(t=>[typeof t.id,typeof t.version,new URL(t.url).host,new URL(t.url).pathname]),actions:typeof Apps.ContinueGameAction};
            })()"#).await
        }).await }).unwrap().unwrap();
        eprintln!("Steam read-only capabilities: {data}");
        assert_eq!(data["removal"], true);
        assert!(data["libraries"].as_u64().unwrap() > 0);
    }

    #[test]
    #[ignore = "requires a running local Steam with its UI connection already available"]
    fn finds_live_steam_update_command_without_calling_it() {
        let owner = steam_owner().expect("Steam owns the local UI listener");
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let verified = runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(3), async {
                let socket = connect(owner).await?;
                evaluate(socket, "(location.origin + location.pathname) === 'https://steamloopback.host/index.html' && document.title === 'SharedJSContext' && typeof globalThis.SteamClient?.Downloads?.ResumeAppUpdate === 'function'").await
            }).await
        });
        assert_eq!(verified, Ok(Some(())));
    }
}
