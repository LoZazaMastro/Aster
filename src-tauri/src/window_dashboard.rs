use serde::Serialize;
#[cfg(windows)]
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;

/// One visible window, as Windows lists it (front to back).
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    handle: isize,
    pid: u32,
    created: u64,
    explorer: bool,
    /// The window this one belongs to (a dialog's parent), or 0.
    owner: isize,
    title: String,
    game_id: Option<String>,
    minimized: bool,
    enabled: bool,
    no_activate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Member {
    handle: isize,
    pid: u32,
    created: u64,
    explorer: bool,
}

impl Seen {
    fn member(&self) -> Member {
        Member { handle: self.handle, pid: self.pid, created: self.created, explorer: self.explorer }
    }
}

fn process_token<S: serde::Serializer>(created: &u64, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(created)
}

/// One card of the window manager: a game or an app, with every window it has open.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowEntry {
    handle: isize,
    /// Stable card identity while a modal window supplies both the picture and the actual focus target.
    #[serde(skip_serializing_if = "Option::is_none")]
    owner_handle: Option<isize>,
    pid: u32,
    #[serde(serialize_with = "process_token")]
    created: u64,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    game_id: Option<String>,
    /// Minimized windows have no live picture: the card shows the cover or the icon.
    minimized: bool,
    /// The window that was in front when the window manager opened.
    current: bool,
    /// How many windows the card stands for: launchers and sign-in windows stay with their game.
    windows: usize,
    /// The card's other windows that can be brought forward on their own, front to back. Down on
    /// the card unfolds them under it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    linked: Vec<LinkedWindow>,
    #[serde(skip)]
    members: Vec<Member>,
}

/// A further window of a card's program or game: a second view, a launcher, a dialog.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedWindow {
    handle: isize,
    pid: u32,
    #[serde(serialize_with = "process_token")]
    created: u64,
    title: String,
    minimized: bool,
}

impl Seen {
    /// Only a window that accepts input can be shown on its own: a disabled owner waits for its
    /// dialog, and a no-activate window never takes the front.
    fn linked(&self) -> Option<LinkedWindow> {
        (self.enabled && !self.no_activate).then(|| LinkedWindow {
            handle: self.handle, pid: self.pid, created: self.created, title: self.title.clone(), minimized: self.minimized,
        })
    }
}

// A modal property sheet disables its owner. Follow only visible, actionable windows of
// the same process, through a chain of disabled owners. A sibling with the same PID,
// a drop-down list or an unrelated foreground window is not a substitute.
fn modal_popup<'a>(root: &Seen, seen: &'a [Seen], current: Option<isize>) -> Option<&'a Seen> {
    if root.enabled || root.explorer { return None; }
    let belongs = |item: &Seen| item.pid == root.pid && item.created == root.created;
    let mut first = None;
    for popup in seen {
        if !belongs(popup) || !popup.enabled || popup.no_activate || popup.minimized || popup.owner == 0 { continue; }
        let mut owner = popup.owner;
        // Protect against stale/circular owner information during an enumeration.
        for _ in 0..16 {
            if owner == root.handle {
                if current == Some(popup.handle) { return Some(popup); }
                first.get_or_insert(popup);
                break;
            }
            let Some(parent) = seen.iter().find(|item| item.handle == owner) else { break; };
            if !belongs(parent) || parent.enabled || parent.owner == 0 { break; }
            owner = parent.owner;
        }
    }
    first
}

/// Groups windows into cards. A game's windows share a card, whichever process shows them; an
/// app has one card per process; a dialog stays with the window it belongs to.
fn group(seen: Vec<Seen>, current: Option<isize>) -> Vec<WindowEntry> {
    let mut cards: Vec<WindowEntry> = Vec::new();
    for window in seen.iter().filter(|w| w.owner == 0).chain(seen.iter().filter(|w| w.owner != 0)) {
        let member = window.member();
        let home = cards.iter_mut().find(|card| {
            (window.owner != 0 && card.members.iter().any(|member| member.handle == window.owner))
                || (window.game_id.is_some() && card.game_id == window.game_id)
                || (window.game_id.is_none() && card.game_id.is_none() && card.pid == window.pid)
        });
        match home {
            Some(card) => {
                card.members.push(member);
                card.windows += 1;
                card.linked.extend(window.linked());
            }
            // A stray dialog without a title is not worth a card of its own.
            None if window.title.is_empty() => {}
            None => {
                let target = modal_popup(window, &seen, current).unwrap_or(window);
                cards.push(WindowEntry {
                    handle: target.handle, owner_handle: (target.handle != window.handle).then_some(window.handle),
                    pid: window.pid, created: window.created, title: window.title.clone(), game_id: window.game_id.clone(),
                    minimized: target.minimized, current: false, windows: 1, linked: Vec::new(), members: vec![member],
                });
            }
        }
    }
    // The open dialog already stands for the card: it is not linked to itself.
    for card in &mut cards {
        let (main, owner) = (card.handle, card.owner_handle);
        card.linked.retain(|window| window.handle != main && Some(window.handle) != owner);
    }
    if let Some(current) = current {
        if let Some(card) = cards.iter_mut().find(|card| card.members.iter().any(|member| member.handle == current)) {
            card.current = true;
        }
    }
    cards
}

#[cfg(any(test, windows))]
fn actionable_program(pid: u32, name: &str) -> bool {
    !name.eq_ignore_ascii_case("ApplicationFrameHost.exe") && !crate::system_monitor::protected_process(pid, "") &&
        (name.eq_ignore_ascii_case("explorer.exe") || !crate::system_monitor::protected_process(pid, name))
}

/// What Windows says about a window in front. YASB #699: hidden NVIDIA service windows took the
/// foreground and looked like a fullscreen app. Having the foreground proves nothing by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FrontFacts {
    pub visible: bool,
    pub minimized: bool,
    pub cloaked: bool,
    /// Layered at zero opacity: present, but nothing of it is drawn.
    pub invisible_layer: bool,
    pub width: i32,
    pub height: i32,
    /// The window touches a monitor (MonitorFromWindow with no default found one).
    pub on_monitor: bool,
    pub tool: bool,
    pub owned: bool,
    pub no_activate: bool,
    /// Its process is a driver overlay or a background service (see `service_overlay_process`).
    pub service: bool,
}

/// Smaller than this on either side, a window is a message sink or a placeholder, not a picture.
const SEEN_MIN_SIDE: i32 = 32;

/// Whether the player can actually see the window: visible, not cloaked or minimized, drawn,
/// and of a real size on a monitor.
pub(crate) fn seen_by_player(f: FrontFacts) -> bool {
    f.visible && !f.minimized && !f.cloaked && !f.invisible_layer && f.on_monitor
        && f.width >= SEEN_MIN_SIDE && f.height >= SEEN_MIN_SIDE
}

/// Whether the window may be taken for a game or an app the player is in. A driver overlay or a
/// service never is; its tool, owned or no-activate windows least of all.
pub(crate) fn could_be_played(f: FrontFacts) -> bool {
    seen_by_player(f) && !f.service && !(f.no_activate && f.tool)
}

/// Programs that put windows over games without being one: GPU driver overlays and services,
/// Game Bar, Steam's and Epic's overlay helpers, RivaTuner.
pub(crate) fn service_overlay_process(name: &str) -> bool {
    const NAMES: &[&str] = &[
        "nvidia share.exe", "nvidia overlay.exe", "nvcontainer.exe", "nvsphelper64.exe", "nvdisplay.container.exe",
        "nvidia web helper.exe", "nvoawrappercache.exe", "amdrssrcext.exe", "amdow.exe", "amdrsserv.exe",
        "gamebar.exe", "gamebarftserver.exe", "gameoverlayui.exe", "gameoverlayui64.exe",
        "epiconlineservicesuihelper.exe", "rtss.exe", "rtsshooksloader64.exe",
    ];
    NAMES.iter().any(|known| name.eq_ignore_ascii_case(known))
}

/// Reads the facts of one window. `with_process` also looks up its program, which costs a
/// process query; the focus keeper, which asks four times a second, leaves it out.
#[cfg(windows)]
pub(crate) fn front_facts(hwnd: windows_sys::Win32::Foundation::HWND, with_process: bool) -> Option<FrontFacts> {
    use windows_sys::Win32::{Foundation::RECT, Graphics::{Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
        Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONULL}}, UI::WindowsAndMessaging::*};
    if hwnd.is_null() { return None; }
    unsafe {
        if IsWindow(hwnd) == 0 { return None; }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let mut cloaked = 0u32;
        let cloaked = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as _, (&mut cloaked as *mut u32).cast(), 4) >= 0 && cloaked != 0;
        let invisible_layer = ex & WS_EX_LAYERED != 0 && {
            let (mut alpha, mut flags) = (255u8, 0u32);
            GetLayeredWindowAttributes(hwnd, std::ptr::null_mut(), &mut alpha, &mut flags) != 0 && flags & LWA_ALPHA != 0 && alpha == 0
        };
        let mut rect = RECT::default();
        let (width, height) = if GetWindowRect(hwnd, &mut rect) != 0 { (rect.right - rect.left, rect.bottom - rect.top) } else { (0, 0) };
        let service = with_process && {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            crate::launcher::exe_of(pid).is_some_and(|path| service_overlay_process(crate::launcher::file_name(&path)))
        };
        Some(FrontFacts {
            visible: IsWindowVisible(hwnd) != 0, minimized: IsIconic(hwnd) != 0, cloaked, invisible_layer, width, height,
            on_monitor: !MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL).is_null(),
            tool: ex & WS_EX_TOOLWINDOW != 0, owned: !GetWindow(hwnd, GW_OWNER).is_null(),
            no_activate: ex & WS_EX_NOACTIVATE != 0, service,
        })
    }
}

#[test]
fn hidden_service_windows_are_not_a_fullscreen_app() {
    let screen = FrontFacts { visible: true, on_monitor: true, width: 3840, height: 2160, ..Default::default() };
    assert!(seen_by_player(screen) && could_be_played(screen));
    // YASB #699: NVIDIA's hidden windows, full size but not shown, or cloaked, or drawn at zero opacity.
    assert!(!seen_by_player(FrontFacts { visible: false, ..screen }));
    assert!(!seen_by_player(FrontFacts { cloaked: true, ..screen }));
    assert!(!seen_by_player(FrontFacts { invisible_layer: true, ..screen }));
    assert!(!seen_by_player(FrontFacts { minimized: true, ..screen }));
    // A message sink with no size, or a window parked off every monitor.
    assert!(!seen_by_player(FrontFacts { width: 1, height: 1, ..screen }));
    assert!(!seen_by_player(FrontFacts { on_monitor: false, ..screen }));
    // A service overlay is seen but never played; its owned or tool windows neither.
    let overlay = FrontFacts { service: true, tool: true, ..screen };
    assert!(seen_by_player(overlay) && !could_be_played(overlay));
    assert!(!could_be_played(FrontFacts { service: true, owned: true, ..screen }));
    // A game's own borderless tool window (gamescope's Arkham City case) and its dialogs stay.
    assert!(could_be_played(FrontFacts { tool: true, ..screen }));
    assert!(could_be_played(FrontFacts { owned: true, width: 640, height: 360, ..screen }));
    assert!(!could_be_played(FrontFacts { tool: true, no_activate: true, ..screen }));
    assert!(service_overlay_process("NVIDIA Share.exe") && service_overlay_process("nvcontainer.exe"));
    assert!(!service_overlay_process("Deathloop.exe") && !service_overlay_process("NVIDIA app.exe"));
}

#[cfg(windows)]
fn seen_windows() -> Vec<Seen> {
    use std::collections::HashMap;
    use windows_sys::Win32::{Foundation::{HWND, LPARAM}, Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED}, UI::WindowsAndMessaging::*};
    struct WindowProcess {
        created: u64,
        explorer: bool,
        name: String,
        game_id: Option<String>,
    }
    #[derive(Default)]
    struct Snapshot {
        windows: Vec<Seen>,
        processes: HashMap<u32, Option<WindowProcess>>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, arg: LPARAM) -> i32 {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || pid == std::process::id() || hwnd == GetShellWindow() { return 1; }
        let exstyle = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if exstyle & WS_EX_TOOLWINDOW as isize != 0 { return 1; }
        let visible = IsWindowVisible(hwnd) != 0;
        // Windows may hide the game's real window while DWM displays a temporary ghost.
        // Keep the real window available to end a tracked game, even during that replacement.
        if !visible && IsHungAppWindow(hwnd) == 0 { return 1; }
        let mut class = [0u16; 24];
        let class_len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        if class[..class_len].iter().copied().eq("Ghost".encode_utf16()) { return 1; }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as _, (&mut cloaked as *mut u32).cast(), 4);
        if cloaked != 0 { return 1; }
        // A shown window with no real size is a placeholder, not something to switch to.
        if visible && IsIconic(hwnd) == 0 {
            let mut rect = windows_sys::Win32::Foundation::RECT::default();
            if GetWindowRect(hwnd, &mut rect) != 0
                && (rect.right - rect.left < SEEN_MIN_SIDE || rect.bottom - rect.top < SEEN_MIN_SIDE) { return 1; }
        }
        let owner = GetWindow(hwnd, GW_OWNER) as isize;
        let mut title = [0u16; 512];
        let n = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
        let snapshot = &mut *(arg as *mut Snapshot);
        let Some(process) = snapshot.processes.entry(pid).or_insert_with(|| {
            let path = crate::launcher::exe_of(pid)?;
            let name = crate::launcher::file_name(&path);
            if !actionable_program(pid, name) || service_overlay_process(name) { return None; }
            let created = crate::launch_curtain::live_process_creation(pid)?;
            Some(WindowProcess { created, explorer: name.eq_ignore_ascii_case("explorer.exe"), name: name.to_owned(),
                game_id: crate::launcher::window_game_id(pid) })
        }) else { return 1; };
        if process.explorer && !crate::launcher::is_explorer_folder(hwnd) { return 1; }
        if !visible && process.game_id.is_none() { return 1; }
        let title = if n > 0 { String::from_utf16_lossy(&title[..n]) }
            else if owner == 0 && !visible { process.name.clone() }
            else if owner != 0 { String::new() }
            else { return 1; };
        snapshot.windows.push(Seen { handle: hwnd as isize, pid, created: process.created, explorer: process.explorer, owner,
            enabled: IsWindowEnabled(hwnd) != 0, no_activate: exstyle & WS_EX_NOACTIVATE as isize != 0,
            game_id: process.game_id.clone(), title, minimized: !visible || IsIconic(hwnd) != 0 });
        1
    }
    let mut snapshot = Snapshot::default();
    unsafe { EnumWindows(Some(visit), &mut snapshot as *mut _ as LPARAM); }
    snapshot.windows
}

// An immersive frame may be absent from EnumWindows. Only the exact frame
// confirmed for the current launch or presentation can supply a card. Keep its HWND for DWM,
// but the renderer identity for artwork, focus validation and closing.
#[cfg(any(test, windows))]
fn hosted_identity(pid: u32, created: u64, verified: Option<(u32, u64)>) -> bool {
    pid > 4 && pid != std::process::id() && created != 0 && verified == Some((pid, created))
}

#[cfg(any(test, windows))]
fn include_hosted(seen: &mut Vec<Seen>, current: isize, frame: Seen, verified: Option<(u32, u64)>) {
    if current == 0 || current != frame.handle || frame.owner != 0 || frame.explorer
        || !frame.enabled || frame.no_activate || frame.title.is_empty()
        || !hosted_identity(frame.pid, frame.created, verified)
        || !frame.game_id.as_deref().is_some_and(|id| !id.is_empty() && !id.starts_with("app:")) {
        return;
    }
    // A launcher belonging to this game must not become the main target.
    seen.retain(|w| w.handle != current);
    seen.insert(0, frame);
}

#[cfg(windows)]
fn dashboard_frame_game(handle: isize) -> Option<crate::audio_devices::GameProcess> {
    if crate::guide::presented() { return crate::guide::hosted_window_game(handle); }
    background_frame_game(handle)
}

#[cfg(windows)]
pub(crate) fn background_frame_game(handle: isize) -> Option<crate::audio_devices::GameProcess> {
    let game = crate::launcher::hosted_frame_game(handle)?;
    // Do not surface a hidden frame from another desktop.
    use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    let mut cloaked = 0u32;
    if unsafe { DwmGetWindowAttribute(handle as _, DWMWA_CLOAKED as _, (&mut cloaked as *mut u32).cast(), 4) } < 0
        || cloaked != 0 { return None; }
    (!crate::guide::presented()).then_some(game)
}

#[cfg(windows)]
fn add_presented_frame(seen: &mut Vec<Seen>, handle: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let Some(game) = dashboard_frame_game(handle) else { return };
    let Some(path) = crate::launcher::exe_of(game.pid) else { return };
    let name = crate::launcher::file_name(&path);
    if !actionable_program(game.pid, name) || name.eq_ignore_ascii_case("explorer.exe") { return; }
    let Some(id) = crate::launcher::window_game_id(game.pid) else { return };
    let hwnd = handle as _;
    let mut title = [0u16; 512];
    let (n, minimized) = unsafe {
        let flags = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if IsWindow(hwnd) == 0 || IsWindowEnabled(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null()
            || flags & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize != 0 { return; }
        (GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32), IsIconic(hwnd) != 0 || IsWindowVisible(hwnd) == 0)
    };
    let title = if n > 0 { String::from_utf16_lossy(&title[..n as usize]) } else { name.to_owned() };
    if !crate::launcher::current_game_audio_process(&id, game) { return; }
    let verified = dashboard_frame_game(handle).map(|p| (p.pid, p.created));
    include_hosted(seen, handle, Seen { handle, pid: game.pid, created: game.created, explorer: false,
        owner: 0, title, game_id: Some(id), minimized, enabled: true, no_activate: false }, verified);
}

fn snapshot_windows() -> Vec<WindowEntry> {
    #[cfg(windows)]
    {
        let mut seen = seen_windows();
        let current = crate::guide::presented_window();
        if let Some(handle) = current { add_presented_frame(&mut seen, handle); }
        else if !crate::guide::presented() {
            for handle in crate::launcher::hosted_frames() {
                add_presented_frame(&mut seen, handle);
            }
        }
        group(seen, current)
    }
    #[cfg(not(windows))]
    { Vec::new() }
}

#[tauri::command]
pub async fn dashboard_windows(trace_id: Option<u64>) -> Vec<WindowEntry> {
    let started = std::time::Instant::now();
    let windows = tauri::async_runtime::spawn_blocking(|| {
        #[cfg(windows)]
        crate::window_previews::refresh_clients();
        snapshot_windows()
    }).await.unwrap_or_default();
    if let Some(id) = trace_id {
        crate::log::info(&format!("dashboard trace id={id} native-enumeration duration_ms={} count={}",
            started.elapsed().as_millis(), windows.len()));
    }
    windows
}

/// Every window the window manager shows, grouped or not.
#[cfg(windows)]
pub(crate) fn listed_windows() -> Vec<isize> {
    snapshot_windows().into_iter().flat_map(|card| card.members).map(|member| member.handle).collect()
}

/// Only accept a currently selectable window. Load its executable image off the UI thread.
#[tauri::command]
pub async fn dashboard_window_icon(handle: isize, pid: u32) -> Option<String> {
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn_blocking(move || {
            use base64::Engine;
            if !snapshot_windows().iter().any(|window| window.handle == handle && window.pid == pid) { return None; }
            let path = crate::launcher::exe_of(pid)?;
            let png = crate::icons::program_icon_png(&path)?;
            Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)))
        }).await.ok().flatten()
    }
    #[cfg(not(windows))]
    { let _ = (handle, pid); None }
}

#[cfg(windows)]
fn window_pid(handle: isize) -> u32 {
    let mut pid = 0;
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(handle as _, &mut pid); }
    pid
}

#[cfg(windows)]
fn same_window(handle: isize, pid: u32, created: u64) -> bool {
    match window_pid(handle) {
        0 => false,
        owner if owner == pid => crate::launch_curtain::live_process_creation(pid) == Some(created),
        _ => hosted_identity(pid, created, dashboard_frame_game(handle).map(|p| (p.pid, p.created))),
    }
}

#[cfg(windows)]
fn focus_target(handle: isize, pid: u32, created: u64) -> bool {
    if !same_window(handle, pid, created) { return false; }
    if window_pid(handle) != pid { crate::launcher::focus_window(handle as _) }
    else { crate::launcher::focus_window_firmly(handle as _) }
}

#[cfg(windows)]
fn back_needs_preview(hold: Option<bool>, only_if_minimized: Option<bool>) -> bool {
    hold == Some(true) && only_if_minimized == Some(false)
}

// Back may need a fresh DWM thumbnail before the final handoff. Restoring
// without activation lets the guide drop the fullscreen panel's topmost
// flag before it transfers focus, even if the game had minimized itself.
#[cfg(windows)]
fn prepare_return_preview(handle: isize, pid: u32, created: u64, ticket: (u32, isize)) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if !snapshot_windows().iter().any(|w| w.current && w.owner_handle.is_none()
        && w.handle == handle && w.pid == pid && w.created == created) { return false; }
    unsafe {
        let hwnd = handle as _;
        let thread = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
        let current = || {
            thread != 0 && GetForegroundWindow() as isize == ticket.1
                && crate::guide::desktop_return_preview(handle, pid, created) == Some(ticket)
                && crate::app_controller::input_desktop_matches()
                && GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) == thread
                && window_pid(handle) == pid && same_window(handle, pid, created)
                && IsWindowVisible(hwnd) != 0 && IsWindowEnabled(hwnd) != 0 && IsHungAppWindow(hwnd) == 0
                && GetWindow(hwnd, GW_OWNER).is_null() && GetLastActivePopup(hwnd) == hwnd
                && GetForegroundWindow() as isize == ticket.1
        };
        if !current() { return false; }
        if IsIconic(hwnd) == 0 { return true; }
        if ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE) == 0 { return false; }
        for _ in 0..15 {
            std::thread::sleep(std::time::Duration::from_millis(12));
            if !current() { return false; }
            if IsIconic(hwnd) == 0 { return true; }
        }
        false
    }
}

/// What an action names: a card, by its main window, or one of a card's linked windows.
enum Listed {
    Card(WindowEntry),
    Linked,
}

fn find_listed(cards: Vec<WindowEntry>, handle: isize, pid: u32, created: u64) -> Option<Listed> {
    let same = |w_handle: isize, w_pid: u32, w_created: u64| w_handle == handle && w_pid == pid && w_created == created;
    if let Some(card) = cards.iter().find(|w| same(w.handle, w.pid, w.created)) { return Some(Listed::Card(card.clone())); }
    cards.iter().any(|card| card.linked.iter().any(|w| same(w.handle, w.pid, w.created))).then_some(Listed::Linked)
}

/// Acts on a card or a linked window, named by its window and that window's process. Also tells
/// whether the window was a linked one.
fn act(handle: isize, pid: u32, created: u64, action: &str) -> (bool, bool) {
    let Some(listed) = find_listed(snapshot_windows(), handle, pid, created) else {
        crate::log::info(&format!("dashboard {action}: pid={pid} refused, its window is no longer among the open windows"));
        return (false, false);
    };
    (act_on(&listed, handle, pid, created, action), matches!(listed, Listed::Linked))
}

/// - `focus` brings the window to the front;
/// - `close` ends a card's programs at once, as a console closes a game. The desktop's own process
///   is never ended: its folder windows are asked to close instead;
/// - `close-window` asks that one window to close, as its own close button would. The program
///   keeps running with its other windows.
fn act_on(listed: &Listed, handle: isize, pid: u32, created: u64, action: &str) -> bool {
    #[cfg(windows)] unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        match action {
            "focus" => {
                if !same_window(handle, pid, created) {
                    crate::log::info(&format!("dashboard focus: pid={pid} refused, the window now belongs to another process"));
                    return false;
                }
                // The listed handle already points at the modal window when one is open.
                // Never activate a disabled owner, or switch targets between focus and release.
                let hwnd = handle as _;
                if IsWindowEnabled(hwnd) == 0 { return false; }
                let modal = match listed { Listed::Card(card) => card.owner_handle.is_some(), Listed::Linked => false };
                let dialog = if modal { crate::game_dialog::interactive(hwnd) } else { None };
                let thread = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
                let restoring = IsIconic(hwnd) != 0;
                let requested = focus_target(handle, pid, created);
                // An accepted foreground request can precede the restored window by several frames.
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1200);
                loop {
                    if thread == 0 || GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) != thread {
                        return false;
                    }
                    if GetForegroundWindow() == hwnd && IsIconic(hwnd) == 0 && IsWindowVisible(hwnd) != 0 {
                        if !same_window(handle, pid, created) || GetForegroundWindow() != hwnd || IsWindowEnabled(hwnd) == 0
                            || dialog.is_some_and(|question| !question.is_current()) { return false; }
                        SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
                        return true;
                    }
                    if (!requested && !restoring) || std::time::Instant::now() >= deadline {
                        let front = GetForegroundWindow();
                        let mut front_pid = 0;
                        GetWindowThreadProcessId(front, &mut front_pid);
                        crate::log::info(&format!("dashboard focus: pid={pid} refused, Windows kept process {front_pid} in front (requested={requested} minimized={restoring} aster={})", std::process::id()));
                        return false;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(12));
                }
            }
            "close" => {
                // Only a card ends programs; a linked window is closed on its own.
                let Listed::Card(card) = listed else { return false };
                let mut visited = std::collections::HashSet::new();
                let mut done = false;
                for member in &card.members {
                    if !same_window(member.handle, member.pid, member.created) ||
                        !visited.insert((member.pid, member.created)) { continue; }
                    // A store client is never ended: it may be downloading a game (Ubisoft Connect, 23 Dec: ending
                    // it stopped Splinter Cell's download and signed the player out). Its window is closed and the
                    // client stays where it keeps itself, as with its own close button.
                    // One that no longer answers would ignore the request: it is ended like any other program.
                    let client = !member.explorer && store_client(member.pid)
                        && windows_sys::Win32::UI::WindowsAndMessaging::IsHungAppWindow(member.handle as _) == 0;
                    if client { crate::log::info(&format!("window manager: process {} is a store client, only its window is closed", member.pid)); }
                    if !member.explorer && !client {
                        match crate::system_monitor::end_window_process(member.pid, member.created) {
                            Ok(()) => { done = true; continue; }
                            Err(error) => crate::log::warn(&format!("window manager: couldn't end process {}: {error}", member.pid)),
                        }
                    }
                    // Shell folders and inaccessible programs receive a close request only if they
                    // still belong to the same process the user saw.
                    if !crate::system_monitor::can_request_window_close(member.pid, member.created) { continue; }
                    for target in card.members.iter().rev().filter(|target| target.pid == member.pid && target.created == member.created) {
                        if window_pid(target.handle) == target.pid && same_window(target.handle, target.pid, target.created) &&
                            (!member.explorer || crate::launcher::is_explorer_folder(target.handle as _)) {
                            done |= PostMessageW(target.handle as _, WM_CLOSE, 0, 0) != 0;
                        }
                    }
                }
                done
            }
            // Never ends the process: the window gets the same request as its own close button.
            "close-window" => window_pid(handle) == pid && same_window(handle, pid, created)
                && crate::system_monitor::can_request_window_close(pid, created)
                && PostMessageW(handle as _, WM_CLOSE, 0, 0) != 0,
            _ => false,
        }
    }
    #[cfg(not(windows))] { let _ = (listed, handle, pid, created, action); false }
}

/// The programs of the stores, which keep working for the player after their window is closed.
fn store_client_name(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "steam.exe" | "steamwebhelper.exe" | "epicgameslauncher.exe"
        | "galaxyclient.exe" | "eadesktop.exe" | "ealauncher.exe" | "upc.exe" | "uplay.exe" | "ubisoftconnect.exe"
        | "uplaywebcore.exe" | "battle.net.exe" | "riotclientservices.exe" | "riotclientux.exe" | "amazon games.exe"
        | "amazon games ui.exe" | "itch.exe" | "rockstarservice.exe" | "socialclubhelper.exe")
}

#[cfg(windows)]
fn store_client(pid: u32) -> bool {
    crate::launcher::exe_of(pid).is_some_and(|path| {
        let name = path.rsplit(['\\', '/']).next().unwrap_or(&path);
        // Rockstar's launcher is called just «Launcher.exe»: told by its folder.
        store_client_name(name) || path.to_ascii_lowercase().contains("\\rockstar games\\launcher\\")
    })
}

#[cfg(test)]
mod store_client_tests {
    #[test]
    fn a_store_client_is_told_by_its_program_and_nothing_else_is() {
        for name in ["upc.exe", "UbisoftConnect.exe", "Steam.exe", "EADesktop.exe", "GalaxyClient.exe", "Battle.net.exe"] {
            assert!(super::store_client_name(name), "{name}");
        }
        for name in ["notepad.exe", "Outlaws.exe", "aster.exe", "upc.exe.bak", ""] {
            assert!(!super::store_client_name(name), "{name}");
        }
    }
}

#[tauri::command]
pub async fn dashboard_action(app: tauri::AppHandle, handle: isize, pid: u32, created: String, action: String, hold: Option<bool>, only_if_minimized: Option<bool>) -> bool {
    let started = std::time::Instant::now();
    let Ok(created) = created.parse::<u64>() else { return false; };
    // The game at rest under the window manager has to answer what is asked of it.
    #[cfg(windows)]
    if action == "focus" || crate::panel_hold::holds(pid) { crate::panel_hold::release("chosen in the window manager"); }
    // Aster stays above every window while it is presented over a game: let go of that first, or
    // the chosen window would come to the front underneath Aster and never be seen.
    #[cfg(windows)]
    if action == "focus" {
        use tauri::Manager;
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, IsWindowVisible};
        if only_if_minimized == Some(true) {
            if !same_window(handle, pid, created) { return false; }
            // Focus was already granted before the fade. A lost thumbnail does
            // not warrant taking focus a second time from a visible window.
            if unsafe { IsIconic(handle as _) == 0 && IsWindowVisible(handle as _) != 0 } { return true; }
        }
        // Only Back passes false here. Explicit selection must still confirm
        // activation before it can expand the selected card.
        let preview = if back_needs_preview(hold, only_if_minimized) {
            crate::guide::desktop_return_preview(handle, pid, created)
        } else { None };
        let front = unsafe { GetForegroundWindow() } as isize;
        crate::guide::wait_for_release().await;
        if front == 0 || unsafe { GetForegroundWindow() } as isize != front { return false; }
        if let Some(ticket) = preview {
            if front != ticket.1 { return false; }
            let ready = tauri::async_runtime::spawn_blocking(move || prepare_return_preview(handle, pid, created, ticket))
                .await.unwrap_or(false);
            crate::log::info(&format!("dashboard return preview ready={ready} elapsed_ms={}", started.elapsed().as_millis()));
            return ready;
        }
        // Andrea, 14 Dec: the card grows to fill the screen only once Windows has accepted the window («hold»):
        // Aster then stays above it for that moment, and `dashboard_release` lets go when the picture is full.
        if let Some(window) = app.get_window("main") { let _ = window.set_always_on_top(hold == Some(true)); }
    }
    let held = hold == Some(true) && action == "focus";
    let release = app.clone();
    let action_name = match action.as_str() {
        "focus" => "focus",
        "close" => "close",
        "close-window" => "close-window",
        _ => return false,
    };
    // Foreign windows can stall while a launcher or game switches display modes.
    let done = tauri::async_runtime::spawn_blocking(move || {
        #[cfg(windows)]
        if action_name == "focus" { crate::launcher::launch_windows::end_after_game(); }
        let (done, linked) = act(handle, pid, created, action_name);
        #[cfg(windows)]
        if done && action_name == "focus" && window_pid(handle) == pid && same_window(handle, pid, created)
            && !crate::launcher::foreground_is_tracked_game(handle as _) {
            // The game tracker owns renderer geometry. In particular, do not apply
            // an app resize while an exclusive game restores its display mode.
            // A linked window (a palette, a dialog) keeps its own size and place.
            if !linked {
                crate::launcher::follow_dashboard_app(&app, handle as _, pid, created);
                crate::gaming_mode::borderless(&app, handle, pid);
            }
            // During a launch this choice goes above the launch screen.
            crate::launch_curtain::player_chose(handle as _);
            // A game left behind may still hold the cursor inside its old rectangle.
            crate::launcher::free_cursor_after_game(handle as _);
        }
        #[cfg(not(windows))]
        let _ = linked;
        // A program ended from here can leave its cursor restriction, or a frozen pointer picture,
        // behind: nothing else follows a window that was never a session of Aster's.
        #[cfg(windows)]
        if done && action_name == "close" { crate::launcher::free_cursor_after_close(); }
        #[cfg(not(windows))]
        let _ = app;
        done
    }).await.unwrap_or(false);
    #[cfg(windows)]
    if held && !done {
        use tauri::Manager;
        if let Some(window) = release.get_window("main") { let _ = window.set_always_on_top(false); }
    }
    #[cfg(not(windows))]
    let _ = (held, release, only_if_minimized);
    let completed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
    crate::log::info(&format!("dashboard action={action_name} pid={pid} accepted={done} elapsed_ms={} epoch_ms={completed}", started.elapsed().as_millis()));
    done
}

#[cfg(windows)]
fn release_window(handle: isize, pid: u32, created: u64, own: Option<isize>) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    // The preview may outlive its source. Verify identity on the worker, after
    // both the animation and the queue, before touching the destination.
    unsafe {
        let hwnd = handle as _;
        if !same_window(handle, pid, created) || IsWindowVisible(hwnd) == 0 || IsWindowEnabled(hwnd) == 0 { return false; }
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, flags | SWP_ASYNCWINDOWPOS);
        // Inserting Aster behind a topmost renderer can put Aster back into
        // the topmost band just after dashboard_release has removed it.
        if let Some(own) = own.filter(|_| GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST as isize == 0) {
            SetWindowPos(own as _, hwnd, 0, 0, 0, 0, flags | SWP_NOOWNERZORDER);
        }
        if GetForegroundWindow() != hwnd {
            if !focus_target(handle, pid, created) { return false; }
            // A successful request can precede foreground activation by a few frames.
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(240);
            while GetForegroundWindow() != hwnd && std::time::Instant::now() < deadline {
                if IsWindow(hwnd) == 0 { return false; }
                std::thread::sleep(std::time::Duration::from_millis(12));
            }
        }
        same_window(handle, pid, created) && IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 && IsWindowEnabled(hwnd) != 0
            && GetForegroundWindow() == hwnd
    }
}

/// The chosen window, already accepted by Windows while Aster stayed above it, takes the screen: Aster stops
/// staying above, the window goes to the top and Aster right under it.
#[tauri::command]
pub async fn dashboard_release(app: tauri::AppHandle, handle: isize, pid: u32, created: String) -> bool {
    #[cfg(windows)]
    {
        use tauri::Manager;
        let Ok(created) = created.parse::<u64>() else { return false; };
        let main = app.get_window("main");
        let releasing = crate::guide::begin_dashboard_release();
        // Selection already transferred focus before expanding. A parked
        // configurator needs no second focus request, just its full-size host.
        if let Some(id) = releasing.filter(|_| crate::launch_curtain::has_projection(handle as _)) {
            let valid = tauri::async_runtime::spawn_blocking(move ||
                crate::guide::resume_dashboard_projection(id, handle, pid, created)).await.unwrap_or(false);
            if !valid {
                crate::guide::cancel_dashboard_release(id);
                crate::guide::refresh_panel(&app);
                return false;
            }
            if let Some(window) = &main { let _ = window.set_always_on_top(false); }
            return true;
        }
        // The configuration window was projected before, but its projection had ended when the
        // screen opened. Hand it the focus under the expanded card and wait for a new projection.
        if let Some(id) = releasing.filter(|_| crate::launch_curtain::projected_before(handle as _, pid, created)) {
            let rebuilt = tauri::async_runtime::spawn_blocking(move || focus_target(handle, pid, created)
                && crate::launch_curtain::wait_new_projection(handle as _, pid, created, std::time::Duration::from_millis(700)))
                .await.unwrap_or(false);
            crate::log::info(&format!("dashboard projection: id={id} pid={pid} ready={rebuilt} parked=false"));
            if rebuilt {
                if let Some(window) = &main { let _ = window.set_always_on_top(false); }
                return true;
            }
        }
        if let Some(window) = &main { let _ = window.set_always_on_top(false); }
        let own = main.and_then(|window| window.hwnd().ok()).map(|hwnd| hwnd.0 as isize);
        let ticket = crate::guide::hosted_dashboard_ticket(handle, pid, created);
        let done = tauri::async_runtime::spawn_blocking(move || {
            let front = release_window(handle, pid, created, own);
            if let Some(id) = ticket.filter(|_| front) {
                crate::guide::hosted_dashboard_selected(id, handle, pid, created);
            }
            if !front { crate::log::info(&format!("dashboard release: pid={pid} did not keep the front")); }
            front
        }).await.unwrap_or(false);
        if !done {
            if let Some(id) = releasing {
                crate::guide::cancel_dashboard_release(id);
                crate::guide::refresh_panel(&app);
            }
        }
        return done;
    }
    #[cfg(not(windows))]
    { let _ = (app, handle, pid, created); false }
}

#[cfg(test)]
mod grouping {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn only_back_can_defer_focus_until_the_guide_closes() {
        // Indietro on a minimized game whose DWM thumbnail was not registered.
        assert!(back_needs_preview(Some(true), Some(false)));
        // Explicit selection and its retry must both activate the chosen card.
        assert!(!back_needs_preview(Some(true), None));
        assert!(!back_needs_preview(Some(true), Some(true)));
        for hold in [None, Some(false)] {
            for minimized in [None, Some(false), Some(true)] {
                assert!(!back_needs_preview(hold, minimized));
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_disappeared_window_cannot_complete_the_switch() {
        assert!(!release_window(0, std::process::id(), 1, None));
    }

    fn window(handle: isize, pid: u32, owner: isize, title: &str, game: Option<&str>) -> Seen {
        Seen { handle, pid, created: u64::from(pid), explorer: false, owner, title: title.into(),
            game_id: game.map(str::to_owned), minimized: false, enabled: true, no_activate: false }
    }

    #[test]
    fn hosted_frame_is_current_and_groups_once_under_the_renderer() {
        let mut frame = window(44, 37, 0, "Cuphead", Some("xbox:cuphead"));
        frame.created = 12345678901234567;
        frame.minimized = true;
        let renderer = Some((frame.pid, frame.created));
        let mut seen = vec![window(11, 38, 0, "Launcher", Some("xbox:cuphead")), window(22, 39, 0, "Notes", None)];
        include_hosted(&mut seen, 44, frame.clone(), renderer);
        include_hosted(&mut seen, 44, frame.clone(), renderer);
        let cards = group(seen, Some(44));
        assert_eq!(cards.len(), 2);
        let card = &cards[0];
        assert!(card.current && card.minimized && !cards[1].current);
        assert_eq!((card.handle, card.pid, card.created, card.windows), (44, 37, frame.created, 2));
        assert_eq!(card.members[0], frame.member());
        assert_eq!(card.game_id.as_deref(), Some("xbox:cuphead"));
    }

    #[test]
    fn hosted_frame_rejects_stale_renderer_and_unrelated_windows() {
        let frame = window(44, 37, 0, "Cuphead", Some("xbox:cuphead"));
        let valid = Some((37, 37));
        let mut seen = Vec::new();
        for proof in [None, Some((37, 36)), Some((35, 37))] {
            include_hosted(&mut seen, 44, frame.clone(), proof);
        }
        include_hosted(&mut seen, 45, frame.clone(), valid);
        for bad in [Seen { game_id: None, ..frame.clone() }, Seen { game_id: Some("app:test".into()), ..frame.clone() },
            Seen { owner: 5, ..frame.clone() }, Seen { enabled: false, ..frame.clone() },
            Seen { no_activate: true, ..frame.clone() }, Seen { explorer: true, ..frame.clone() }] {
            include_hosted(&mut seen, 44, bad, valid);
        }
        assert!(seen.is_empty());
        assert!(!hosted_identity(4, 37, Some((4, 37))));
        assert!(!hosted_identity(37, 0, Some((37, 0))));
        assert!(!actionable_program(37, "ApplicationFrameHost.exe"));
    }

    #[test]
    fn a_game_keeps_its_launcher_and_dialogs_in_one_card() {
        let cards = group(vec![
            window(30, 7, 10, "Sign in", None),
            window(10, 7, 0, "Forza Horizon", Some("xbox:forza")),
            window(11, 8, 0, "Publisher launcher", Some("xbox:forza")),
            window(20, 9, 0, "Notes", None),
            window(21, 9, 0, "Notes - second", None),
            window(40, 12, 0, "Other notes", None),
            window(50, 13, 99, "", None),
        ], Some(30));
        assert_eq!(cards.iter().map(|card| (card.handle, card.windows)).collect::<Vec<_>>(), [(10, 3), (20, 2), (40, 1)]);
        assert_eq!(cards[0].title, "Forza Horizon");
        assert_eq!(cards[0].members.iter().map(|member| (member.handle, member.pid, member.created)).collect::<Vec<_>>(),
            [(10, 7, 7), (11, 8, 8), (30, 7, 7)]);
        // The window that was in front may be a dialog: its card is the current one.
        assert_eq!(cards.iter().map(|card| card.current).collect::<Vec<_>>(), [true, false, false]);
        // The launcher and the dialog unfold under the game, the second notes window under the first.
        let linked = |card: &WindowEntry| card.linked.iter().map(|w| (w.handle, w.title.clone())).collect::<Vec<_>>();
        assert_eq!(linked(&cards[0]), [(11, "Publisher launcher".to_owned()), (30, "Sign in".to_owned())]);
        assert_eq!(linked(&cards[1]), [(21, "Notes - second".to_owned())]);
        assert!(cards[2].linked.is_empty());
    }

    #[test]
    fn linked_windows_are_the_ones_that_can_take_the_front() {
        let mut palette = window(12, 7, 0, "Palette", None);
        palette.no_activate = true;
        let mut busy = window(13, 7, 0, "Waiting", None);
        busy.enabled = false;
        let cards = group(vec![window(10, 7, 0, "Editor", None), palette, busy, window(14, 7, 0, "Preview", None)], None);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].windows, 4);
        assert_eq!(cards[0].linked.iter().map(|w| w.handle).collect::<Vec<_>>(), [14]);
        // Actions find a linked window by its own identity, never a card by it.
        assert!(matches!(find_listed(cards.clone(), 14, 7, 7), Some(Listed::Linked)));
        assert!(matches!(find_listed(cards.clone(), 10, 7, 7), Some(Listed::Card(_))));
        assert!(find_listed(cards.clone(), 14, 7, 8).is_none());
        assert!(find_listed(cards, 12, 7, 7).is_none());
    }

    #[test]
    fn disabled_launcher_shows_and_activates_its_property_sheet_as_one_stable_card() {
        for game in [None, Some("steam:19980")] {
            let mut launcher = window(10, 7, 0, "Program", game);
            launcher.enabled = false;
            let popup = window(20, 7, 10, "", game);
            let cards = group(vec![popup, launcher.clone()], Some(20));
            assert_eq!(cards.len(), 1);
            let card = &cards[0];
            assert_eq!((card.handle, card.owner_handle, card.windows, card.current), (20, Some(10), 2, true));
            assert_eq!(card.title, "Program");
            assert_eq!(card.game_id.as_deref(), game);
            assert_eq!(card.members.iter().map(|m| m.handle).collect::<Vec<_>>(), [10, 20]);
            // The dialog is the card itself, not a window linked to it.
            assert!(card.linked.is_empty());
            launcher.enabled = true;
            let after = group(vec![launcher], None);
            assert_eq!(after[0].handle, card.owner_handle.unwrap());
            assert_eq!(after[0].owner_handle, None);
        }
    }

    #[test]
    fn nested_modal_prefers_the_actual_foreground_then_front_to_back() {
        let mut root = window(1, 7, 0, "Program", None);
        root.enabled = false;
        let mut middle = window(2, 7, 1, "Properties", None);
        middle.enabled = false;
        let first = window(3, 7, 2, "One", None);
        let front = window(4, 7, 2, "Two", None);
        let windows = vec![first, front, middle, root];
        assert_eq!(group(windows.clone(), Some(4))[0].handle, 4);
        assert_eq!(group(windows.clone(), None)[0].handle, 3);
        assert_eq!(group(windows, Some(8))[0].handle, 3);
    }

    #[test]
    fn no_popup_substitution_for_other_processes_or_noninteractive_windows() {
        let mut root = window(1, 7, 0, "Program", None);
        let popup = window(2, 7, 1, "Properties", None);
        assert!(modal_popup(&root, std::slice::from_ref(&popup), Some(2)).is_none());
        root.enabled = false;
        for other in [
            Seen { pid: 8, ..popup.clone() }, Seen { created: 8, ..popup.clone() },
            Seen { enabled: false, ..popup.clone() }, Seen { minimized: true, ..popup.clone() },
            Seen { no_activate: true, ..popup.clone() }, Seen { owner: 0, ..popup.clone() },
            Seen { owner: 42, ..popup.clone() },
        ] {
            assert!(modal_popup(&root, &[other], Some(2)).is_none());
        }
        let looped = Seen { handle: 42, owner: 42, enabled: false, ..popup.clone() };
        assert!(modal_popup(&root, &[Seen { owner: 42, ..popup.clone() }, looped], Some(2)).is_none());
        root.explorer = true;
        assert!(modal_popup(&root, &[popup], Some(2)).is_none());
    }

    #[test]
    fn two_games_of_one_program_stay_apart() {
        let cards = group(vec![
            window(1, 5, 0, "Emulator - A", Some("emu:a")),
            window(2, 6, 0, "Emulator - B", Some("emu:b")),
            window(3, 6, 0, "Emulator tools", None),
        ], None);
        assert_eq!(cards.iter().map(|card| card.handle).collect::<Vec<_>>(), [1, 2, 3]);
        assert!(cards.iter().all(|card| !card.current));
    }

    #[test]
    fn system_placeholders_are_never_actionable_and_explorer_is_only_a_window_target() {
        assert!(!actionable_program(100, "DWM.EXE"));
        assert!(!actionable_program(101, "winlogon.exe"));
        assert!(!actionable_program(std::process::id(), "explorer.exe"));
        assert!(actionable_program(100, "explorer.exe"));
        assert!(actionable_program(100, "Cemu.exe"));
        assert!(crate::system_monitor::protected_process(100, "explorer.exe"));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{os::windows::process::CommandExt, process::{Child, Command}, time::{Duration, Instant}};
    use windows_sys::Win32::{
        System::{StationsAndDesktops::{GetThreadDesktop, GetUserObjectInformationW, UOI_NAME}, Threading::{GetCurrentThreadId, CREATE_NO_WINDOW}},
        UI::WindowsAndMessaging::{IsIconic, ShowWindow, SW_MINIMIZE},
    };

    struct Fixture(Child);
    impl Drop for Fixture {
        fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
    }

    #[test]
    #[ignore = "run on a private AsterDashboardTest desktop"]
    fn private_desktop_actions_and_icon_require_matching_window_and_process() {
        let mut name = [0u16; 128];
        let mut needed = 0;
        unsafe {
            let desktop = GetThreadDesktop(GetCurrentThreadId());
            assert_ne!(GetUserObjectInformationW(desktop, UOI_NAME, name.as_mut_ptr().cast(),
                std::mem::size_of_val(&name) as u32, &mut needed), 0);
        }
        assert!(String::from_utf16_lossy(&name).starts_with("AsterDashboardTest"));
        let program = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let mut fixture = Fixture(Command::new(program).creation_flags(CREATE_NO_WINDOW).args(["-NoProfile", "-STA", "-Command",
            "Add-Type -AssemblyName System.Windows.Forms; $f=New-Object Windows.Forms.Form; $f.Text='Aster dashboard fixture'; [Windows.Forms.Application]::Run($f)"]).spawn().unwrap());
        let pid = fixture.0.id();
        let deadline = Instant::now() + Duration::from_secs(20);
        let window = loop {
            if let Some(window) = snapshot_windows().into_iter().find(|w| w.pid == pid && w.title == "Aster dashboard fixture") { break window; }
            assert!(Instant::now() < deadline, "fixture never appeared");
            std::thread::sleep(Duration::from_millis(60));
        };
        assert!(!act(window.handle, std::process::id(), window.created, "close").0);
        assert!(!act(window.handle, pid, window.created - 1, "close").0);
        assert!(!release_window(window.handle, pid, window.created - 1, None));
        assert!(tauri::async_runtime::block_on(dashboard_window_icon(window.handle, std::process::id())).is_none());
        let icon = tauri::async_runtime::block_on(dashboard_window_icon(window.handle, pid)).unwrap();
        assert!(icon.starts_with("data:image/png;base64,iVBORw0KGgo"));
        let hwnd = window.handle as _;
        unsafe { ShowWindow(hwnd, SW_MINIMIZE); }
        assert_ne!(unsafe { IsIconic(hwnd) }, 0);
        // Windows may deny foreground activation on an inactive desktop. Restore still has to occur.
        let _ = act(window.handle, pid, window.created, "focus").0;
        assert_eq!(unsafe { IsIconic(hwnd) }, 0);
        assert!(act(window.handle, pid, window.created, "close").0);
        let deadline = Instant::now() + Duration::from_secs(8);
        while fixture.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "the addressed fixture did not close");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!act(window.handle, pid, window.created, "focus").0);
    }
}
