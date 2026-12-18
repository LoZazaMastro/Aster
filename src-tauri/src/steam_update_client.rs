//! Request Download now for one installed title through the existing Steam UI connection.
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
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCPTABLE_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCP_STATE_ESTAB,
    MIB_TCP_STATE_LISTEN, TCP_TABLE_OWNER_PID_ALL,
};
use windows_sys::Win32::Networking::WinSock::AF_INET;

const ENDPOINT: &str = "127.0.0.1:8080";
const PAGE: &str = "https://steamloopback.host/index.html";
const LOOPBACK: u32 = u32::from_ne_bytes([127, 0, 0, 1]);
const LIMIT: usize = 256 * 1024;
const UNAVAILABLE: &str = "Steam's background update control isn't available";

fn tcp_owner(state: u32, peer_port: Option<u16>) -> Option<Pid> {
    let mut size = 0u32;
    unsafe {
        GetExtendedTcpTable(std::ptr::null_mut(), &mut size, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_ALL, 0);
    }
    if size < 4 || size > 4 * 1024 * 1024 {
        return None;
    }
    // Both the table header and every row contain only aligned u32 fields.
    let mut buffer = vec![0u32; (size as usize).div_ceil(4)];
    let data = buffer.as_mut_ptr().cast();
    if unsafe { GetExtendedTcpTable(data, &mut size, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_ALL, 0) } != 0 {
        return None;
    }
    let count = buffer[0] as usize;
    let row_size = std::mem::size_of::<MIB_TCPROW_OWNER_PID>();
    if count > (buffer.len() * 4 - 4) / row_size {
        return None;
    }
    let table = data.cast::<MIB_TCPTABLE_OWNER_PID>();
    let rows = unsafe { std::slice::from_raw_parts(std::ptr::addr_of!((*table).table).cast::<MIB_TCPROW_OWNER_PID>(), count) };
    rows.iter().find(|row| row.dwState == state && row.dwLocalAddr == LOOPBACK
        && u16::from_be(row.dwLocalPort as u16) == 8080
        && peer_port.is_none_or(|port| row.dwRemoteAddr == LOOPBACK && u16::from_be(row.dwRemotePort as u16) == port))
        .map(|row| Pid::from_u32(row.dwOwningPid))
}

fn steam_owner() -> Option<Pid> {
    let owner = tcp_owner(MIB_TCP_STATE_LISTEN as u32, None)?;
    let client = crate::library::steam::steam_client()?.canonicalize().ok()?;
    let root = client.parent()?;
    let refresh = ProcessRefreshKind::nothing().with_exe(UpdateKind::Always);
    let mut sys = System::new();
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[owner]), true, refresh);
    let helper = sys.process(owner)?;
    let executable = helper.exe()?.canonicalize().ok()?;
    let expected = root.join("bin/cef/cef.win64/steamwebhelper.exe").canonicalize().ok()?;
    if executable != expected {
        return None;
    }
    let parent = helper.parent()?;
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[parent]), true, refresh);
    let parent_exe = sys.process(parent)?.exe()?.canonicalize().ok()?;
    (parent_exe == client).then_some(owner)
}

pub(crate) fn available() -> bool {
    steam_owner().is_some()
}

/// Steam is closed and will open its UI connection when started, so Aster can start it and then ask.
fn can_start() -> bool {
    let Some(client) = crate::library::steam::steam_client() else { return false };
    let flag = client.parent().map(|root| root.join(".cef-enable-remote-debugging"));
    flag.is_some_and(|flag| flag.is_file()) && !crate::steam_install::steam_running(&mut System::new())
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

async fn request_update(appid: u32, previous_path: &Path, previous_build: u64, owner: Pid) -> Option<()> {
    let socket = connect(owner).await?;
    let (path, current_build) = crate::library::steam::pending_update(appid)?;
    if path != previous_path || current_build != previous_build {
        return None;
    }
    evaluate(socket, &resume_expression(appid)).await
}

/// Steam's Download now control (the same call its own "Scheduled" and "Up next" buttons make) resumes
/// the AppID on device "0", This Device. Steam answers that call even when it ignores it, as while it is
/// still signing in, and the update then stays scheduled (Andrea, 9 Dec): so the request waits for
/// Steam to list the update, and counts only once the update is running or queued.
fn resume_expression(appid: u32) -> String {
    format!(
        "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && (async () => {{
            const downloads = globalThis.SteamClient?.Downloads;
            if (typeof downloads?.ResumeAppUpdate !== 'function' || typeof downloads?.RegisterForDownloadItems !== 'function') return false;
            let item;
            const handle = downloads.RegisterForDownloadItems((_, lists) => {{
                const device = (Array.isArray(lists) ? lists : []).find((list) => String(list?.remote_client_id) === '0');
                item = (Array.isArray(device?.item_data) ? device.item_data : []).find((entry) => entry?.appid === {appid});
            }});
            const until = async (test, ms) => {{
                const end = Date.now() + ms;
                while (Date.now() < end) {{ if (test()) return true; await new Promise((done) => setTimeout(done, 150)); }}
                return test();
            }};
            const started = () => !!item && (item.active === true || item.queue_index >= 0);
            try {{
                if (!await until(() => !!item, 3000)) return false;
                if (started()) return true;
                await downloads.ResumeAppUpdate({appid}, '0');
                return await until(started, 6000);
            }} finally {{
                try {{ handle?.unregister?.(); }} catch {{}}
            }}
        }})()"
    )
}

/// What Steam's Downloads page shows for one title right now. Steam writes the title's record on disk only
/// when the transfer changes state (queued, started, paused, done), so while it downloads the record still
/// says what it said when it started, and on pause its counters are the download's alone (Andrea, 9 Dec:
/// Â«in codaÂ» while downloading, Â«Download in corso 47 %Â» while paused at 1 %).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LiveTransfer {
    pub phase: &'static str,
    pub percent: f32,
    pub downloaded: u64,
    pub total: u64,
}

fn live_expression(appid: u32) -> String {
    format!(
        "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && (async () => {{
            const downloads = globalThis.SteamClient?.Downloads;
            if (typeof downloads?.RegisterForDownloadItems !== 'function' || typeof downloads?.RegisterForDownloadOverview !== 'function') return null;
            let lists, overview;
            const items = downloads.RegisterForDownloadItems((_, value) => {{ lists = value; }});
            const summary = downloads.RegisterForDownloadOverview((value) => {{ overview = value; }});
            try {{
                const end = Date.now() + 2000;
                while ((!lists || !overview) && Date.now() < end) await new Promise((done) => setTimeout(done, 100));
                if (!lists || !overview) return null;
                const device = (Array.isArray(lists) ? lists : []).find((list) => String(list?.remote_client_id) === '0');
                const item = (Array.isArray(device?.item_data) ? device.item_data : []).find((entry) => entry?.appid === {appid});
                if (!item) return null;
                const update = (Array.isArray(item.update_type_info) ? item.update_type_info : []).find((info) => info?.has_update);
                const mine = overview.update_appid === {appid};
                const current = mine ? String(overview.update_state || '') : '';
                const steps = mine && Array.isArray(overview.progress) ? overview.progress : (Array.isArray(update?.progress) ? update.progress : []);
                const download = steps[2];
                // After the download Steam applies the update (Staging, Patching, Committing): the step under way
                // is the first one after the download that has bytes and isn't finished.
                const applying = steps.slice(3).filter((step) => Number(step?.bytes_total) > 0 && Number(step?.bytes_in_progress) < Number(step?.bytes_total));
                const apply = applying.find((step) => Number(step?.bytes_in_progress) > 0) ?? applying[0];
                return {{
                    paused: overview.paused === true && mine || item.paused === true,
                    active: item.active === true,
                    queued: Number(item.queue_index) >= 0,
                    state: current,
                    percent: Number(mine ? overview.overall_percent_complete : item.overall_percent_complete) || 0,
                    downloaded: Number(download?.bytes_in_progress) || 0,
                    total: Number(download?.bytes_total) || 0,
                    applied: Number(apply?.bytes_in_progress) || 0,
                    applyTotal: Number(apply?.bytes_total) || 0,
                }};
            }} finally {{
                try {{ items?.unregister?.(); summary?.unregister?.(); }} catch {{}}
            }}
        }})()"
    )
}

fn live_from(value: &Value) -> Option<LiveTransfer> {
    let flag = |key: &str| value[key].as_bool().unwrap_or(false);
    let bytes = |key: &str| value[key].as_f64().filter(|n| n.is_finite() && *n >= 0.0).unwrap_or(0.0) as u64;
    let percent = value["percent"].as_f64().filter(|n| n.is_finite()).unwrap_or(0.0).clamp(0.0, 100.0) as f32;
    let phase = if flag("paused") && !flag("active") {
        "paused"
    } else if flag("active") {
        // Steam's two steps: it downloads, then applies the update to the game's files (Andrea, 9 Dec:
        // "Download in corso" while Steam showed Patching). Anything but downloading is the second step.
        match value["state"].as_str().unwrap_or("") {
            "" | "Downloading" | "None" => "downloading",
            _ => "installing",
        }
    } else if flag("queued") {
        "pending"
    } else {
        return None;
    };
    // Each step shows its own bytes and percentage, as Steam's page does.
    let (done, total) = if phase == "installing" { (bytes("applied"), bytes("applyTotal")) } else { (bytes("downloaded"), bytes("total")) };
    // Paused, Steam's page gives only the overall percentage (1 % with half the download done): no bytes then.
    if phase == "paused" { return Some(LiveTransfer { phase, percent, downloaded: 0, total: 0 }); }
    let done = done.min(total);
    let percent = if total > 0 { (100.0 * done as f64 / total as f64) as f32 } else { percent };
    Some(LiveTransfer { phase, percent, downloaded: done, total })
}

/// Steam's live state for one title, when its UI connection is open; otherwise None and the caller
/// keeps reading the record on disk. Reads only: it registers, reads and unregisters.
pub(crate) async fn live_transfer(appid: u32) -> Option<LiveTransfer> {
    let owner = steam_owner()?;
    let read = async {
        let socket = connect(owner).await?;
        live_from(&evaluate_value(socket, &live_expression(appid)).await?)
    };
    tokio::time::timeout(Duration::from_secs(4), read).await.ok().flatten()
}

async fn evaluate_value(mut socket: WebSocketStream<TcpStream>, expression: &str) -> Option<Value> {
    socket.send(Message::Text(json!({
        "id": 1, "method": "Runtime.evaluate",
        "params": { "expression": expression, "returnByValue": true, "awaitPromise": true },
    }).to_string().into())).await.ok()?;
    while let Some(message) = socket.next().await {
        if let Message::Text(text) = message.ok()? {
            let mut reply: Value = serde_json::from_str(&text).ok()?;
            if reply["id"].as_u64() == Some(1) {
                if reply["result"].get("exceptionDetails").is_some() { return None; }
                return Some(reply["result"]["result"]["value"].take()).filter(Value::is_object);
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
fn start_steam_silently(client: &Path) -> Result<(), String> {
    std::process::Command::new(client).arg("-silent").spawn().map_err(|error| format!("Couldn't start Steam: {error}"))?;
    std::thread::spawn(|| {
        let deadline = std::time::Instant::now() + START_LIMIT;
        while std::time::Instant::now() < deadline {
            hide_self_update_windows();
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    Ok(())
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
    let mut sys = System::new();
    for (hwnd, pid) in found {
        let pid = Pid::from_u32(pid);
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
        let steam = sys.process(pid).is_some_and(|process| process.name().eq_ignore_ascii_case("steam.exe"));
        if steam && unsafe { ShowWindowAsync(hwnd, SW_HIDE) } != 0 {
            crate::log::info("steam update: Steam's self-update window kept out of sight");
        }
    }
}

pub(crate) async fn resume(appid: u32, previous_path: &Path, previous_build: u64) -> Result<(), String> {
    // Up to 3 s for Steam to list the update and 6 s for it to start or queue (resume_expression).
    let request = |owner| tokio::time::timeout(Duration::from_secs(12), request_update(appid, previous_path, previous_build, owner));
    if let Some(owner) = steam_owner() {
        return request(owner).await.ok().flatten().ok_or_else(|| UNAVAILABLE.to_owned());
    }
    // Steam is closed: start it in the background, as Aster does to launch a game, then ask once its
    // UI connection and the signed-in client are ready.
    if !can_start() {
        return Err(UNAVAILABLE.to_owned());
    }
    let client = crate::library::steam::steam_client().ok_or(UNAVAILABLE)?;
    start_steam_silently(&client)?;
    let deadline = tokio::time::Instant::now() + START_LIMIT;
    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(750)).await;
        // Steam may begin the update by itself as it starts; the transfer is then followed as usual.
        if crate::library::steam::downloading().contains(&appid) {
            return Ok(());
        }
        if let Some(owner) = steam_owner() {
            if let Ok(Some(())) = request(owner).await {
                return Ok(());
            }
        }
    }
    Err(UNAVAILABLE.to_owned())
}

/// Steam's open UI connection, starting a closed Steam in the background first when it can.
async fn owner_or_start() -> Result<Pid, String> {
    if let Some(owner) = steam_owner() { return Ok(owner); }
    if !can_start() { return Err(UNAVAILABLE.to_owned()); }
    let client = crate::library::steam::steam_client().ok_or(UNAVAILABLE)?;
    start_steam_silently(&client)?;
    let deadline = tokio::time::Instant::now() + START_LIMIT;
    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(750)).await;
        if let Some(owner) = steam_owner() { return Ok(owner); }
    }
    Err(UNAVAILABLE.to_owned())
}

/// Update all (Andrea, 9 Dec: Steam schedules the updates of games played less, and he wants them now). As
/// Steam's own queue does: every listed update not yet in line joins the end of the queue, smallest first,
/// and the queue starts if nothing is running. What is already running or queued stays as it is.
fn queue_expression(appids: &[u32]) -> String {
    let list = appids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    format!(
        "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && (async () => {{
            const downloads = globalThis.SteamClient?.Downloads;
            if (['QueueAppUpdate', 'SetQueueIndex', 'ResumeAppUpdate', 'RegisterForDownloadItems'].some((name) => typeof downloads?.[name] !== 'function')) return null;
            let items;
            const handle = downloads.RegisterForDownloadItems((_, lists) => {{
                const device = (Array.isArray(lists) ? lists : []).find((list) => String(list?.remote_client_id) === '0');
                if (Array.isArray(device?.item_data)) items = device.item_data;
            }});
            const until = async (test, ms) => {{
                const end = Date.now() + ms;
                while (Date.now() < end) {{ if (test()) return true; await new Promise((done) => setTimeout(done, 150)); }}
                return test();
            }};
            const find = (id) => (items || []).find((entry) => entry?.appid === id);
            const inLine = (id) => {{ const item = find(id); return !!item && (item.active === true || Number(item.queue_index) >= 0); }};
            const size = (item) => (Array.isArray(item?.update_type_info) ? item.update_type_info : [])
                .reduce((sum, info) => sum + (Array.isArray(info?.progress) ? info.progress.reduce((s, step) => s + (Number(step?.bytes_total) || 0), 0) : 0), 0);
            try {{
                if (!await until(() => !!items, 3000)) return null;
                const wanted = [{list}].filter((id) => find(id) && !find(id).completed);
                const waiting = wanted.filter((id) => !inLine(id)).sort((a, b) => size(find(a)) - size(find(b)));
                let next = Math.max(-1, ...items.map((item) => Number(item?.queue_index)).filter(Number.isFinite)) + 1;
                for (const id of waiting) {{
                    await downloads.QueueAppUpdate(id, '0');
                    await downloads.SetQueueIndex(id, next++, '0');
                }}
                if (waiting.length && !items.some((item) => item?.active === true)) {{
                    const first = items.find((item) => Number(item?.queue_index) === 0)?.appid ?? waiting[0];
                    await downloads.ResumeAppUpdate(first, '0');
                }}
                await until(() => wanted.every(inLine), 6000);
                return {{ started: wanted.filter(inLine) }};
            }} finally {{
                try {{ handle?.unregister?.(); }} catch {{}}
            }}
        }})()"
    )
}

/// The titles Steam now has running or in its queue.
pub(crate) async fn queue_updates(appids: &[u32]) -> Result<Vec<u32>, String> {
    if appids.is_empty() { return Ok(Vec::new()); }
    let owner = owner_or_start().await?;
    let ask = async {
        let socket = connect(owner).await?;
        evaluate_value(socket, &queue_expression(appids)).await
    };
    let value = tokio::time::timeout(Duration::from_secs(15), ask).await.ok().flatten().ok_or(UNAVAILABLE)?;
    Ok(value["started"].as_array().map(|ids| ids.iter().filter_map(|id| id.as_u64()).filter_map(|id| u32::try_from(id).ok())
        .filter(|id| appids.contains(id)).collect()).unwrap_or_default())
}

/// A, on a download paused in Steam (Andrea, 9 Dec): the same call as Steam's own Resume button.
fn continue_expression(appid: u32) -> String {
    format!(
        "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && (async () => {{
            const downloads = globalThis.SteamClient?.Downloads;
            if (typeof downloads?.ResumeAppUpdate !== 'function' || typeof downloads?.RegisterForDownloadItems !== 'function') return false;
            let item;
            const handle = downloads.RegisterForDownloadItems((_, lists) => {{
                const device = (Array.isArray(lists) ? lists : []).find((list) => String(list?.remote_client_id) === '0');
                item = (Array.isArray(device?.item_data) ? device.item_data : []).find((entry) => entry?.appid === {appid});
            }});
            const until = async (test, ms) => {{
                const end = Date.now() + ms;
                while (Date.now() < end) {{ if (test()) return true; await new Promise((done) => setTimeout(done, 150)); }}
                return test();
            }};
            const running = () => !!item && item.active === true && item.paused !== true;
            try {{
                if (!await until(() => !!item, 3000)) return false;
                if (running()) return true;
                await downloads.ResumeAppUpdate({appid}, '0');
                return await until(running, 6000);
            }} finally {{
                try {{ handle?.unregister?.(); }} catch {{}}
            }}
        }})()"
    )
}

pub(crate) async fn continue_transfer(appid: u32) -> Result<(), String> {
    let owner = owner_or_start().await?;
    let ask = async {
        let socket = connect(owner).await?;
        evaluate(socket, &continue_expression(appid)).await
    };
    tokio::time::timeout(Duration::from_secs(12), ask).await.ok().flatten().ok_or_else(|| UNAVAILABLE.to_owned())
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
    fn live_state_follows_steam_downloads_page() {
        let live = |value: Value| live_from(&value);
        // As read from Steam on 9 Dec with Sonic Racing paused: not active, first in line, overall 1 %.
        assert_eq!(live(json!({ "paused": true, "active": false, "queued": true, "state": "", "percent": 1,
            "downloaded": 187_498_352u64, "total": 395_076_400u64 })),
            Some(LiveTransfer { phase: "paused", percent: 1.0, downloaded: 0, total: 0 }));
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
        // Bytes never exceed their total, whatever Steam sends.
        assert_eq!(live(json!({ "active": true, "queued": true, "downloaded": 9, "total": 4 })).map(|t| t.downloaded), Some(4));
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
