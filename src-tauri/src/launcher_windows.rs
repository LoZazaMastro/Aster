//! Windows belonging to a launcher that showed up during a launch from Aster.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, IsWindowEnabled, LASTINPUTINFO};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetLastActivePopup, GetWindow, GetWindowThreadProcessId,
    IsHungAppWindow, IsIconic, IsWindowVisible,
    PostMessageW, ShowWindowAsync, GW_OWNER, SW_HIDE, SW_SHOWMINNOACTIVE, WM_CLOSE,
};

use super::{browser_window, exe_of, explorer_path_key, file_name, normalize_path, window_title, Running};
use crate::{
    launch_curtain::{filetime_now, interactive_window, live_process_creation, passive_steam_title, passive_steam_window},
    model::{Game, Launch},
};

enum Client {
    Steam,
    GamingServices,
    BattleNet(String),
    Dispatched(String),
    /// A client found through the program Windows opens for its links: its folder and its programs.
    Folder(String, &'static [&'static str]),
    EaApp { registered: String, resolved: Option<String> },
}

const UBISOFT: &[&str] = &["UbisoftConnect.exe", "upc.exe", "uplay.exe"];
// Andrea, 11 Dec: the EA app window opened by a launch stayed on screen after the game closed.
const EA: &[&str] = &["EADesktop.exe", "EALauncher.exe"];
const EPIC: &[&str] = &["EpicGamesLauncher.exe"];
const GOG: &[&str] = &["GalaxyClient.exe"];

fn client_folder(scheme: &str, names: &'static [&'static str]) -> Option<Client> {
    let path = browser_window::default_executable(scheme)?;
    let path = Path::new(&path);
    let name = path.file_name().and_then(|name| name.to_str())?;
    if !names.iter().any(|known| name.eq_ignore_ascii_case(known)) { return None; }
    Some(Client::Folder(super::normalize_dir(path.parent()?.to_str()?), names))
}

fn ea_client(scheme: &str) -> Option<Client> {
    let path = browser_window::default_executable(scheme)?;
    let path = Path::new(&path);
    let name = path.file_name()?.to_str()?;
    if !EA.iter().any(|known| name.eq_ignore_ascii_case(known)) { return None; }
    let folder = path.parent()?;
    // EA registers a stable directory link while Windows reports the process's
    // resolved, versioned image path. Resolve the specific registered link once.
    let resolved = folder.canonicalize().ok().map(|folder| explorer_path_key(&folder));
    Some(Client::EaApp { registered: explorer_path_key(folder), resolved })
}

pub(super) fn amazon_play_uri(game: &Game, uri: &str) -> bool {
    is_amazon_play_uri(&game.source, game.managed_install, &game.source_id, uri)
}

fn is_amazon_play_uri(source: &str, managed: bool, product: &str, uri: &str) -> bool {
    source == "amazon" && !managed && !product.is_empty() && product.len() <= 160 &&
        product.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_')) &&
        uri.strip_prefix("amazon-games://play/") == Some(product)
}

fn ea_play_route(source: &str, installed: bool, offer: &str, uri: &str) -> bool {
    if source != "ea" || !installed || !crate::ea_library::valid_offer(offer) { return false; }
    let encoded = offer.replace(':', "%3A");
    uri.strip_prefix("origin2://game/launch/?offerIds=").or_else(|| uri.strip_prefix("origin://game/launch/?offerIds=")) == Some(encoded.as_str())
}

fn galaxy_launch_arguments(product: &str, install_dir: &str, args: &[String]) -> bool {
    let [command, game_id, location] = args else { return false; };
    !product.is_empty() && Path::new(install_dir).is_absolute() && command.eq_ignore_ascii_case("/command=runGame") &&
        game_id.strip_prefix("/gameId=") == Some(product) &&
        location.strip_prefix("/path=").is_some_and(|path| {
            Path::new(path).is_absolute() && explorer_path_key(Path::new(path)) == explorer_path_key(Path::new(install_dir))
        })
}

fn new_process_is_dispatched(dispatched: Option<(u32, u64)>, process: u32, birth: u64, before: u64) -> bool {
    birth >= before && dispatched == Some((process, birth))
}

impl Client {
    fn for_game(game: &Game) -> Option<Self> {
        match (game.source.as_str(), &game.launch) {
            ("steam", Launch::Uri { uri }) if crate::launch_arguments::steam_id(game, uri).is_some() => Some(Self::Steam),
            ("xbox", Launch::Uri { uri }) if uri.split_once('\\').is_some_and(|(prefix, _)| prefix.eq_ignore_ascii_case("shell:AppsFolder")) =>
                Some(Self::GamingServices),
            ("battlenet", Launch::Exe { path, .. }) if Path::new(path).is_absolute()
                && file_name(path).eq_ignore_ascii_case("Battle.net.exe") => Some(Self::BattleNet(normalize_path(path))),
            ("ubisoft", Launch::Uri { uri }) if uri.starts_with("uplay://launch/") => client_folder("uplay", UBISOFT),
            ("ea", Launch::Uri { uri }) if uri.starts_with("origin2://") || uri.starts_with("origin://") =>
                ea_client(if uri.starts_with("origin2://") { "origin2" } else { "origin" }),
            ("epic", Launch::Uri { uri }) if uri.starts_with("com.epicgames.launcher://") =>
                client_folder("com.epicgames.launcher", EPIC),
            ("gog", Launch::Uri { uri }) if uri.starts_with("goggalaxy://") => client_folder("goggalaxy", GOG),
            ("gog", Launch::Exe { path, args, .. }) if !game.managed_install && Path::new(path).is_absolute() &&
                file_name(path).eq_ignore_ascii_case("GalaxyClient.exe") => {
                if !galaxy_launch_arguments(&game.source_id, game.install_dir.as_deref()?, args) { return None; }
                let registered = crate::library::galaxy_client()?.canonicalize().ok()?;
                let executable = Path::new(path).canonicalize().ok()?;
                let executable = explorer_path_key(&executable);
                (executable == explorer_path_key(&registered)).then_some(Self::Dispatched(executable))
            }
            ("amazon", Launch::Uri { uri }) if amazon_play_uri(game, uri) => {
                let executable = browser_window::default_executable("amazon-games")?;
                let executable = crate::amazon_client::client_path(Path::new(&executable))?;
                Some(Self::Dispatched(explorer_path_key(Path::new(&executable))))
            }
            _ => None,
        }
    }

    fn matches(&self, executable: &str) -> bool {
        match self {
            Self::Steam => crate::steam_dialog_frame::installed_steam_executable(executable),
            Self::GamingServices => {
                let path = normalize_path(executable);
                matches!(file_name(&path), "gamelaunchhelper.exe" | "gamingservicesui.exe")
                    && path.contains(r"\windowsapps\microsoft.gamingservices_")
            }
            Self::BattleNet(path) => normalize_path(executable) == *path,
            Self::Dispatched(path) => explorer_path_key(Path::new(executable)) == *path,
            Self::EaApp { registered, resolved } => {
                EA.iter().any(|known| file_name(executable).eq_ignore_ascii_case(known))
                    && Path::new(executable).parent().is_some_and(|parent| {
                        let parent = explorer_path_key(parent);
                        &parent == registered || resolved.as_ref() == Some(&parent)
                    })
            }
            Self::Folder(dir, names) => names.iter().any(|known| file_name(executable).eq_ignore_ascii_case(known))
                && normalize_path(executable).starts_with(dir),
        }
    }

    fn launch_status(&self, window: &Window, game_title: &str) -> bool {
        match self {
            Self::Steam => passive_steam_title(&window.title, true, false),
            Self::GamingServices => game_title.chars().count() >= 4
                && window.title.trim().to_lowercase() == game_title,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Window {
    handle: isize,
    owner: isize,
    thread: u32,
    process: u32,
    birth: u64,
    class: String,
    title: String,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Action { Close, Hide, Minimize, CloseEaAppOnExit }

fn cleanup_actions(restore: Option<Action>, status: bool, ea_exit: bool) -> Option<(Action, Option<Action>)> {
    let Some(restore) = restore else {
        return ea_exit.then_some((Action::CloseEaAppOnExit, None));
    };
    let ready = if restore == Action::Close && !status { Action::Minimize } else { restore };
    Some((restore, Some(ready)))
}

type Identity = (isize, u32, u64);
type Actions = HashSet<(Window, Action)>;
const BATTLE_NET_REOPEN: Duration = Duration::from_secs(3);

fn input_tick() -> Option<u32> {
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    (unsafe { GetLastInputInfo(&mut info) } != 0).then_some(info.dwTime)
}

impl Window {
    fn identity(&self) -> Identity { (self.handle, self.process, self.birth) }

    fn same_window(&self, other: &Self) -> bool {
        self.identity() == other.identity() && self.thread == other.thread
            && self.owner == other.owner && self.class == other.class
    }

    fn can_move(&self) -> bool {
        let handle = self.handle as HWND;
        if self.class == "#32770" || unsafe { IsWindowEnabled(handle) } == 0 { return false; }
        let popup = unsafe { GetLastActivePopup(handle) };
        if !popup.is_null() && popup != handle && unsafe { IsWindowVisible(popup) } != 0 { return false; }
        !interactive_window(handle)
    }

    fn ordinary_ea_app(&self) -> bool {
        let title = self.title.trim();
        let class_is_main = self.class.strip_prefix("Qt").and_then(|class| class.strip_suffix("QWindowOwnDCIcon"))
            .is_some_and(|version| !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit()));
        self.owner == 0 && class_is_main && (title.eq_ignore_ascii_case("EA") || title.eq_ignore_ascii_case("EA App"))
            && unsafe { IsHungAppWindow(self.handle as HWND) } == 0 && self.can_move()
            && exe_of(self.process).is_some_and(|exe| file_name(&exe).eq_ignore_ascii_case("EADesktop.exe"))
    }

    fn read(handle: HWND, visible_only: bool) -> Option<Self> {
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(handle, &mut process) };
        if thread == 0 || process == 0 || visible_only && unsafe { IsWindowVisible(handle) } == 0 { return None; }
        let title = window_title(handle);
        if visible_only && title.trim().is_empty() { return None; }
        let mut class = [0; 128];
        let length = unsafe { GetClassNameW(handle, class.as_mut_ptr(), class.len() as i32) };
        if length <= 0 { return None; }
        Some(Self { handle: handle as isize, owner: unsafe { GetWindow(handle, GW_OWNER) } as isize,
            thread, process, birth: live_process_creation(process)?,
            class: String::from_utf16_lossy(&class[..length as usize]), title })
    }
}

fn ea_app_has_prompt(window: &Window) -> bool {
    struct Scan { hwnd: isize, pid: u32, prompt: bool }
    unsafe extern "system" fn visit(hwnd: HWND, params: LPARAM) -> i32 {
        let scan = &mut *(params as *mut Scan);
        if hwnd as isize == scan.hwnd || IsWindowVisible(hwnd) == 0 { return 1; }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != scan.pid { return 1; }
        let mut class = [0; 8];
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        scan.prompt = !GetWindow(hwnd, GW_OWNER).is_null() || interactive_window(hwnd)
            || (len == 6 && class[..6].iter().copied().eq("#32770".encode_utf16()));
        i32::from(!scan.prompt)
    }
    let mut scan = Scan { hwnd: window.handle, pid: window.process, prompt: false };
    let completed = unsafe { EnumWindows(Some(visit), (&mut scan as *mut Scan) as LPARAM) };
    scan.prompt || completed == 0
}

fn windows(client: &Client, visible_only: bool) -> Vec<Window> {
    struct Scan<'a> { client: &'a Client, visible_only: bool, matches: HashMap<u32, bool>, windows: Vec<Window> }
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> i32 {
        let scan = &mut *(data as *mut Scan<'_>);
        if scan.visible_only && IsWindowVisible(hwnd) == 0 { return 1; }
        let mut process = 0;
        GetWindowThreadProcessId(hwnd, &mut process);
        if *scan.matches.entry(process).or_insert_with(|| exe_of(process).is_some_and(|path| scan.client.matches(&path))) {
            if let Some(window) = Window::read(hwnd, scan.visible_only) { scan.windows.push(window); }
        }
        1
    }
    let mut scan = Scan { client, visible_only, matches: HashMap::new(), windows: Vec::new() };
    unsafe { EnumWindows(Some(visit), (&mut scan as *mut Scan<'_>) as LPARAM) };
    scan.windows
}

pub(crate) struct Snapshot {
    client: Client,
    ea_app_before: Option<Window>,
    before: HashMap<Identity, Option<Action>>,
    observed_at: u64,
    game_title: String,
    last_foreground: Option<isize>,
    shown_during_launch: HashSet<Window>,
    dispatch_input: Option<u32>,
    dispatched_process: Option<(u32, u64)>,
    battlenet_dispatch: Option<(Instant, u32)>,
    battlenet_reopened: Option<Window>,
}

impl Snapshot {
    pub(super) fn take(game: &Game) -> Option<Self> {
        let client = Client::for_game(game)?;
        let initial_windows = windows(&client, false);
        let ea_app_before = matches!(&game.launch, Launch::Uri { uri }
            if ea_play_route(&game.source, game.installed, &game.source_id, uri))
            .then(|| {
                let mut ordinary = initial_windows.iter().filter(|window| {
                    (unsafe { IsWindowVisible(window.handle as HWND) != 0 })
                        && window.ordinary_ea_app() && !ea_app_has_prompt(window)
                });
                let candidate = ordinary.next()?;
                ordinary.next().is_none().then(|| candidate.clone())
            }).flatten();
        let before = initial_windows.into_iter().map(|window| {
            let handle = window.handle as HWND;
            let restore = if unsafe { IsWindowVisible(handle) } == 0 { Some(Action::Hide) }
                else if unsafe { IsIconic(handle) } != 0 { Some(Action::Minimize) } else { None };
            (window.identity(), restore)
        }).collect();
        let battlenet_dispatch = matches!(client, Client::BattleNet(_)).then(input_tick).flatten()
            .map(|tick| (Instant::now(), tick));
        let dispatch_input = matches!(client, Client::Dispatched(_)).then(input_tick).flatten();
        Some(Self { client, ea_app_before, before, observed_at: filetime_now(), game_title: game.catalog_title().to_lowercase(),
            last_foreground: None, shown_during_launch: HashSet::new(), dispatch_input, dispatched_process: None,
            battlenet_dispatch, battlenet_reopened: None })
    }

    pub(super) fn record_dispatched_process(&mut self, process: Option<(u32, u64)>) {
        if matches!(self.client, Client::Dispatched(_)) { self.dispatched_process = process; }
    }

    pub(crate) fn dispatched_client(&self) -> Option<(&str, Option<u32>, Option<(u32, u64)>)> {
        match &self.client {
            Client::Dispatched(path) => Some((path, self.dispatch_input, self.dispatched_process)),
            _ => None,
        }
    }

    pub(crate) fn observe_foreground(&mut self, handle: HWND) {
        if self.last_foreground == Some(handle as isize) { return; }
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(handle, &mut process) };
        if !exe_of(process).is_some_and(|path| self.client.matches(&path)) {
            self.last_foreground = Some(handle as isize);
            return;
        }
        // Battle.net can destroy its UI while keeping the process alive in the tray. Its
        // launch command then makes a new primary HWND in that same process. Attribute it
        // only if it took focus just after dispatch and before any further Windows input.
        let observe_reopen = self.battlenet_reopened.is_none() && self.battlenet_dispatch
            .is_some_and(|(sent, tick)| sent.elapsed() <= BATTLE_NET_REOPEN && input_tick() == Some(tick));
        let window = Window::read(handle, true);
        if observe_reopen {
            // Chromium can activate its new window before it has set a caption. Keep
            // examining the same HWND until we can identify it or the dispatch expires.
            let Some(current) = &window else { return; };
            if !self.before.contains_key(&current.identity()) {
                if current.owner != 0 || current.class != "Chrome_WidgetWin_0" || current.title != "Battle.net" { return; }
                self.battlenet_reopened = Some(current.clone());
                crate::log::info("launcher window attributed battlenet: new window in the existing client");
            }
        }
        self.last_foreground = Some(handle as isize);
        if let Some(window) = window { self.shown_during_launch.insert(window); }
    }

    pub(crate) fn finish_launch(self, id: &str, renderer: HWND, renderer_pids: [u32; 2], running: &[Running]) {
        self.finish(id, renderer, renderer_pids, running,
            || crate::app_controller::input_desktop_matches() && unsafe { GetForegroundWindow() } == renderer);
    }

    fn finish(self, id: &str, renderer: HWND, renderer_pids: [u32; 2], running: &[Running], game_in_front: impl Fn() -> bool) {
        let Some((source, _)) = id.split_once(':') else { return; };
        let renderer = renderer as isize;
        let ea_exit = self.ea_app_before.as_ref().filter(|window| {
            source == "ea" && running.iter().any(|game| game.id == id)
                && window.handle != renderer && !renderer_pids.contains(&window.process)
        });
        let handle_ready = !running.iter().any(|game| game.id != id && from_source(game, source)) && game_in_front();
        if !handle_ready && ea_exit.is_none() { return; }
        let dispatch_uninterrupted = self.dispatch_input.is_some_and(|tick| input_tick() == Some(tick));
        let windows: Vec<_> = if handle_ready {
            windows(&self.client, false).into_iter()
                .filter(|window| window.handle != renderer && window.owner != renderer && !renderer_pids.contains(&window.process))
                .filter_map(|window| {
                    let status = self.client.launch_status(&window, &self.game_title);
                    let restore = self.action_to_restore(&window, status, dispatch_uninterrupted)?;
                    let (on_exit, on_ready) = cleanup_actions(Some(restore), status, false)?;
                    Some((window, on_exit, on_ready))
                })
                .collect()
        } else {
            Vec::new()
        };
        if windows.is_empty() && ea_exit.is_none() { return; }
        {
            let mut sessions = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
            let actions = sessions.entry(id.to_owned()).or_default();
            actions.extend(windows.iter().filter(|(window, _, _)| {
                !ea_exit.is_some_and(|ea| ea.same_window(window))
            }).map(|(window, restore, _)| (window.clone(), *restore)));
            if let Some(window) = ea_exit {
                actions.insert((window.clone(), Action::CloseEaAppOnExit));
                crate::log::info("launcher window attributed ea: prelaunch primary retained for exit");
            }
        }
        for (window, _, action) in windows {
            let Some(action) = action else { continue; };
            if !game_in_front() { break; }
            if let Some(current) = Window::read(window.handle as HWND, true).filter(|current| *current == window) {
                request(&current, action, source, "ready");
            }
        }
    }

    fn action_to_restore(&self, window: &Window, status: bool, dispatch_uninterrupted: bool) -> Option<Action> {
        if window.title.trim().is_empty() || (window.owner != 0 && !status) || !window.can_move() { return None; }
        if matches!(self.client, Client::Steam) && window.title.trim().eq_ignore_ascii_case("Steam")
            && !passive_steam_window(window.handle as HWND) { return None; }
        if let Some(before) = self.before.get(&window.identity()) {
            if matches!(self.client, Client::Dispatched(_)) && !dispatch_uninterrupted { return None; }
            // A client window hidden in the tray before the launch and on screen once the game is: the
            // launch put it there, whether or not it ever took the front (the curtain was covering it).
            let handle = window.handle as HWND;
            let reopened = unsafe { IsWindowVisible(handle) } != 0 && match before {
                Some(Action::Hide) => true,
                Some(Action::Minimize) => unsafe { IsIconic(handle) == 0 },
                _ => false,
            };
            return before.filter(|_| reopened || self.shown_during_launch.contains(window));
        }
        if matches!(self.client, Client::Dispatched(_)) {
            // A fresh HWND in a warm client is not proof that the game launch opened it.
            return new_process_is_dispatched(self.dispatched_process, window.process, window.birth, self.observed_at)
                .then_some(Action::Close);
        }
        // A trusted client can open a fresh status window without restarting its process.
        // A generic window from a client that was already running needs a matching snapshot.
        (status || window.birth >= self.observed_at || self.battlenet_reopened.as_ref() == Some(window)).then_some(Action::Close)
    }
}

static SESSIONS: LazyLock<Mutex<HashMap<String, Actions>>> = LazyLock::new(Default::default);
static CLOSED: LazyLock<Mutex<HashMap<String, Cleanup>>> = LazyLock::new(Default::default);
const EXIT_WINDOW: Duration = Duration::from_secs(7);

#[derive(Default)]
struct Cleanup {
    windows: Actions,
    deadline: Option<Instant>,
}

fn from_source(game: &Running, source: &str) -> bool {
    game.id.split_once(':').is_some_and(|(prefix, _)| prefix == source)
}

fn request(window: &Window, action: Action, source: &str, stage: &str) -> bool {
    if !crate::app_controller::input_desktop_matches() || !window.can_move() { return false; }
    if source == "steam" && window.title.trim().eq_ignore_ascii_case("Steam")
        && !passive_steam_window(window.handle as HWND) { return false; }
    let handle = window.handle as HWND;
    if action == Action::Minimize && unsafe { IsIconic(handle) } != 0 { return true; }
    let _launch_guard = if action == Action::CloseEaAppOnExit {
        if source != "ea" || stage != "exit" || !window.ordinary_ea_app() { return false; }
        // Never block here: another path can be ending a game while holding PENDING.
        let Ok(pending) = super::PENDING.try_lock() else { return false; };
        if pending.as_ref().is_some_and(|game| game.id.starts_with("ea:")) { return false; }
        if Window::read(handle, true).as_ref() != Some(window) || !window.can_move() || ea_app_has_prompt(window) { return false; }
        Some(pending)
    } else { None };
    let accepted = unsafe {
        match action {
            Action::Close | Action::CloseEaAppOnExit => PostMessageW(handle, WM_CLOSE, 0, 0),
            Action::Hide => ShowWindowAsync(handle, SW_HIDE),
            Action::Minimize => ShowWindowAsync(handle, SW_SHOWMINNOACTIVE),
        }
    } != 0;
    crate::log::info(&format!("launcher window cleanup {source}: stage={stage} {action:?} requested={accepted}"));
    accepted
}

pub(super) fn is_session_window(id: &str, hwnd: HWND) -> bool {
    let sessions = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    sessions.get(id).is_some_and(|windows| windows.iter().any(|(window, action)| {
        *action != Action::CloseEaAppOnExit && window.handle == hwnd as isize && Window::read(hwnd, true).as_ref() == Some(window)
    }))
}

/// Andrea, 18 Dec: after every Ubisoft game (Prince of Persia from Ubisoft Connect, Syndicate from Steam) Ubisoft
/// Connect puts up its save-sync window: «di default quel tipo di schermata va nascosta». For a short while after a
/// game ends, a Ubisoft Connect window that shows up is hidden (not closed: closing could stop the sync, and the
/// tray icon still brings it back). Ubisoft draws any sync question inside that same page, so it cannot be told
/// apart from the plain progress; a deliberate Ubisoft Connect action (an uninstall) ends the quiet period.
static UBISOFT_QUIET: Mutex<Option<Instant>> = Mutex::new(None);
const UBISOFT_QUIET_FOR: Duration = Duration::from_secs(30);

pub(crate) fn end_ubisoft_quiet() { *UBISOFT_QUIET.lock().unwrap_or_else(|e| e.into_inner()) = None; }

fn hide_ubisoft_sync(running: &[Running]) {
    let mut quiet = UBISOFT_QUIET.lock().unwrap_or_else(|e| e.into_inner());
    let Some(until) = *quiet else { return; };
    if Instant::now() >= until { *quiet = None; return; }
    // A game started again: its own launch handling takes over.
    if !running.is_empty() { return; }
    drop(quiet);
    struct Scan { names: HashMap<u32, bool>, found: Vec<HWND> }
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> i32 {
        let scan = &mut *(data as *mut Scan);
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 || !GetWindow(hwnd, GW_OWNER).is_null() { return 1; }
        let mut process = 0;
        GetWindowThreadProcessId(hwnd, &mut process);
        let ubisoft = *scan.names.entry(process).or_insert_with(|| exe_of(process)
            .is_some_and(|path| UBISOFT.iter().any(|name| file_name(&path).eq_ignore_ascii_case(name))));
        if ubisoft && !window_title(hwnd).trim().is_empty() { scan.found.push(hwnd); }
        1
    }
    let mut scan = Scan { names: HashMap::new(), found: Vec::new() };
    unsafe { EnumWindows(Some(visit), (&mut scan as *mut Scan) as LPARAM) };
    for hwnd in scan.found {
        let Some(window) = Window::read(hwnd, true) else { continue };
        if !window.can_move() { continue; }
        let hidden = unsafe { ShowWindowAsync(hwnd, SW_HIDE) } != 0;
        crate::log::info(&format!("launcher window cleanup ubisoft: stage=after-game sync window hidden={hidden}"));
    }
}

pub(super) fn game_closed(id: &str) {
    *UBISOFT_QUIET.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + UBISOFT_QUIET_FOR);
    let Some((source, _)) = id.split_once(':') else { return; };
    if let Some(windows) = SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).remove(id) {
        let mut closed = CLOSED.lock().unwrap_or_else(|e| e.into_inner());
        let cleanup = closed.entry(source.to_owned()).or_default();
        cleanup.windows.extend(windows);
        cleanup.deadline = None;
    }
}

pub(super) fn close_finished(running: &[Running]) {
    if !crate::app_controller::input_desktop_matches() { return; }
    hide_ubisoft_sync(running);
    let mut closed = CLOSED.lock().unwrap_or_else(|e| e.into_inner());
    closed.retain(|source, cleanup| {
        if running.iter().any(|game| from_source(game, source)) {
            cleanup.deadline = None;
            return true;
        }
        let deadline = *cleanup.deadline.get_or_insert_with(|| Instant::now() + EXIT_WINDOW);
        cleanup.windows.retain(|(window, action)| {
            let handle = window.handle as HWND;
            let Some(current) = Window::read(handle, false).filter(|current| window.same_window(current)) else { return false; };
            if unsafe { IsWindowVisible(handle) } != 0 && current.title == window.title {
                if request(&current, *action, source, "exit") && matches!(*action, Action::Close | Action::CloseEaAppOnExit) { return false; }
            }
            // Some clients show the same window again just after the game process exits.
            Instant::now() < deadline
        });
        !cleanup.windows.is_empty()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ea_client_accepts_the_registered_link_and_exact_resolved_parent() {
        let registered = r"C:\Program Files\EA\EA Desktop";
        let resolved = r"\\?\C:\Program Files\EA\13.847.1.6361-1796927241\EA Desktop";
        let client = Client::EaApp {
            registered: explorer_path_key(Path::new(registered)),
            resolved: Some(explorer_path_key(Path::new(resolved))),
        };
        assert!(client.matches(&format!(r"{registered}\EADesktop.exe")));
        assert!(client.matches(&format!(r"{resolved}\EADesktop.exe")));
        assert!(client.matches(r"c:\program files\ea\13.847.1.6361-1796927241\ea desktop\eadesktop.exe"));
        assert!(!client.matches(&format!(r"{resolved}\EABackgroundService.exe")));
        assert!(!client.matches(&format!(r"{resolved}\nested\EADesktop.exe")));
        assert!(!client.matches(r"C:\Other\EADesktop.exe"));
        assert!(!client.matches(r"C:\Program Files\EA\unrelated\EA Desktop\EADesktop.exe"));
    }

    #[test]
    fn only_a_matching_ea_play_route_can_close_an_open_ea_app_at_exit() {
        assert!(ea_play_route("ea", true, "1065728", "origin2://game/launch/?offerIds=1065728"));
        let ea = "origin2://game/launch/?offerIds=EA%3A1065728";
        assert!(ea_play_route("ea", true, "EA:1065728", ea));
        assert!(ea_play_route("ea", true, "EA:1065728", "origin://game/launch/?offerIds=EA%3A1065728"));
        assert!(!ea_play_route("ea", false, "EA:1065728", ea));
        assert!(!ea_play_route("xbox", true, "EA:1065728", ea));
        assert!(!ea_play_route("ea", true, "other", ea));
        assert!(!ea_play_route("ea", true, "EA:1065728", "origin2://library/open"));
        assert!(!ea_play_route("ea", true, "EA:1065728", &format!("{ea}&other=1")));
        assert!(!ea_play_route("xbox", true, "EA:1065728", r"shell:AppsFolder\Microsoft.Fairlightbasegame_8wekyb3d8bbwe!App"));
    }

    #[test]
    fn attributed_ea_window_is_minimized_at_ready_and_closed_once_at_exit() {
        // A primary window created by the launched EA process already resolves to Close.
        assert_eq!(cleanup_actions(Some(Action::Close), false, true), Some((Action::Close, Some(Action::Minimize))));
        assert_eq!(cleanup_actions(Some(Action::Close), true, false), Some((Action::Close, Some(Action::Close))));
        assert_eq!(cleanup_actions(Some(Action::Hide), false, true), Some((Action::Hide, Some(Action::Hide))));
        assert_eq!(cleanup_actions(Some(Action::Minimize), false, true), Some((Action::Minimize, Some(Action::Minimize))));
        assert_eq!(cleanup_actions(None, false, true), Some((Action::CloseEaAppOnExit, None)));
        assert_eq!(cleanup_actions(None, false, false), None);
    }

    #[test]
    fn amazon_client_snapshot_requires_the_installed_store_play_route() {
        let product = "amzn1.adg.product.fixture";
        let play = "amazon-games://play/amzn1.adg.product.fixture";
        assert!(is_amazon_play_uri("amazon", false, product, play));
        assert!(!is_amazon_play_uri("amazon", true, product, play));
        assert!(!is_amazon_play_uri("custom", false, product, play));
        assert!(!is_amazon_play_uri("amazon", false, "another.game", play));
        assert!(!is_amazon_play_uri("amazon", false, product, "amazon-games://library"));
        assert!(!is_amazon_play_uri("amazon", false, product, r"C:\Games\Demo\Demo.exe"));
        assert!(!is_amazon_play_uri("amazon", false, "", "amazon-games://play/"));
    }

    #[test]
    fn galaxy_launch_requires_run_game_for_the_same_game_and_install() {
        let dir = r"C:\Games\Example";
        let args = ["/command=runGame", "/gameId=12345", r"/path=C:\Games\Example"].map(str::to_owned);
        assert!(galaxy_launch_arguments("12345", dir, &args));
        assert!(!galaxy_launch_arguments("12345", r"C:\Games\Other", &args));
        assert!(!galaxy_launch_arguments("1234", dir, &args));
        let mut other = args.clone();
        other[0] = "/command=installGame".into();
        assert!(!galaxy_launch_arguments("12345", dir, &other));
        other[0] = "/command=runGame".into();
        other[2] = r"/path=Games\Example".into();
        assert!(!galaxy_launch_arguments("12345", dir, &other));
    }

    #[test]
    fn only_a_new_window_from_the_exact_dispatched_process_can_be_closed() {
        assert!(new_process_is_dispatched(Some((14, 110)), 14, 110, 100));
        assert!(!new_process_is_dispatched(None, 14, 110, 100));
        assert!(!new_process_is_dispatched(Some((14, 110)), 15, 110, 100));
        assert!(!new_process_is_dispatched(Some((14, 110)), 14, 111, 100));
        assert!(!new_process_is_dispatched(Some((14, 90)), 14, 90, 100));
    }
}
