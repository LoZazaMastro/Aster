//! Windows belonging to a launcher that showed up during a launch from Aster.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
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
            Self::Steam => {
                let name = file_name(executable);
                (name.eq_ignore_ascii_case("steam.exe") || name.eq_ignore_ascii_case("steamwebhelper.exe"))
                    && crate::steam_dialog_frame::installed_steam_executable(executable)
            }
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

/// Andrea, 21 Dec: Steam can simply go to the tray, it does not have to stay on the taskbar. Its own close button
/// does exactly that for the library and shuts Friends and offers, with Steam still running. The launch status
/// and Big Picture are only minimized: closing them would mean something else to Steam.
fn steam_put_away(title: &str) -> Action {
    if title.trim() == "Steam" || crate::launch_curtain::steam_startup_title(title) { Action::Close } else { Action::Minimize }
}

#[test]
fn steam_goes_to_the_tray_but_its_launch_status_is_never_closed() {
    assert_eq!(steam_put_away("Steam"), Action::Close);
    assert_eq!(steam_put_away("Lista amici"), Action::Close);
    assert_eq!(steam_put_away("Offerte speciali"), Action::Close);
    assert_eq!(steam_put_away("Avvio in corso..."), Action::Minimize);
    assert_eq!(steam_put_away("Steam Big Picture Mode"), Action::Minimize);
}

type Identity = (isize, u32, u64);
type Actions = HashSet<(Window, Action)>;
const BATTLE_NET_REOPEN: Duration = Duration::from_secs(3);

fn input_tick() -> Option<u32> { super::player_input_tick() }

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

/// Steam may open Friends, Offers or its compact Library alongside a silent
/// request. Only put away new foreground windows before the next user input.
pub(crate) struct SteamStartup {
    tick: u32,
    seen: HashSet<Identity>,
}

impl SteamStartup {
    pub(crate) fn capture() -> Option<Self> {
        let tick = input_tick()?;
        let seen = windows(&Client::Steam, true).iter().map(Window::identity).collect();
        Some(Self { tick, seen })
    }

    pub(crate) fn observe(&mut self) -> bool {
        if input_tick() != Some(self.tick) || crate::guide::presented() { return false; }
        let handle = unsafe { GetForegroundWindow() };
        if handle.is_null() { return true; }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(handle, &mut pid) };
        if pid == std::process::id() { return true; }
        if !exe_of(pid).is_some_and(|path| Client::Steam.matches(&path)) { return false; }
        let Some(window) = Window::read(handle, true) else { return true; };
        if window.class == "BootstrapUpdateUIClass" { return true; }
        if self.seen.contains(&window.identity()) { return true; }
        // Never minimize the full Library here. Steam can host a pending
        // installation prompt in its main window even when signed in.
        if !crate::launch_curtain::steam_startup_title(&window.title) {
            return passive_steam_window(handle);
        }
        if window.process != pid || !passive_steam_window(handle) || input_tick() != Some(self.tick)
            || unsafe { GetForegroundWindow() } != handle { return false; }
        self.seen.insert(window.identity());
        request(&window, steam_put_away(&window.title), "steam", "startup");
        true
    }
}

// A partner can close its first page before its main window is ready.
// Windows may then reactivate Steam's previous launch progress window.
pub(crate) struct SteamStatus(Window);

fn new_steam_status(window: &Window, before: &HashMap<Identity, Option<Action>>) -> bool {
    window.owner == 0 && window.class != "#32770" && !before.contains_key(&window.identity())
        && passive_steam_title(&window.title, true, false)
}

impl SteamStatus {
    pub(crate) fn minimize_behind(&self, partner: HWND, still_current: impl FnOnce() -> bool) -> bool {
        use windows_sys::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONULL};
        let window = &self.0;
        let hwnd = window.handle as HWND;
        // Never activate Steam or close it. A changed title, owner or active
        // popup can mean Steam now needs an answer in the very same process.
        let monitor = unsafe { MonitorFromWindow(partner, MONITOR_DEFAULTTONULL) };
        if monitor.is_null() || unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) != monitor
            || IsIconic(hwnd) != 0 || IsHungAppWindow(hwnd) != 0 }
            || !window.can_move() || !crate::launch_curtain::steam_panel_may_yield(hwnd, false)
            || Window::read(hwnd, true).as_ref() != Some(window)
            || !still_current() || unsafe { GetForegroundWindow() != partner } { return false; }
        let sent = unsafe { ShowWindowAsync(hwnd, SW_SHOWMINNOACTIVE) } != 0;
        crate::log::info(&format!("Steam launch status hwnd={} pid={} tid={} birth={} partner={} minimize requested={sent}",
            window.handle, window.process, window.thread, window.birth, partner as isize));
        sent
    }

    pub(crate) fn verify(&self) {
        let window = &self.0;
        let hwnd = window.handle as HWND;
        let result = match Window::read(hwnd, false) {
            None => "gone or unreadable",
            Some(current) if current != *window => "window changed",
            Some(_) if unsafe { IsIconic(hwnd) } != 0 => "same window minimized",
            Some(_) if unsafe { IsWindowVisible(hwnd) } == 0 => "same window hidden",
            Some(_) => "same window still visible",
        };
        crate::log::info(&format!("Steam launch status hwnd={} pid={} tid={} birth={} result={result}",
            window.handle, window.process, window.thread, window.birth));
    }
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
        // A new launch can reuse the previous game's sync window for sign-in.
        end_ubisoft_quiet();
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

    pub(crate) fn partner_client(&self, image: &str) -> bool {
        (matches!(self.client, Client::EaApp { .. } | Client::BattleNet(_))
            || matches!(&self.client, Client::Folder(_, names) if *names == UBISOFT))
            && self.client.matches(image)
    }

    pub(crate) fn steam_status(&self, front: HWND) -> Option<SteamStatus> {
        if !matches!(self.client, Client::Steam) { return None; }
        let window = Window::read(front, true)?;
        (new_steam_status(&window, &self.before) && window.can_move()
            && exe_of(window.process).is_some_and(|path| self.client.matches(&path))
            && unsafe { GetForegroundWindow() == front }).then_some(SteamStatus(window))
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
        if matches!(self.client, Client::Steam) { quiet_steam_from(id); }
        // Which of the client's windows were in the tray before the launch: after the game they go back there.
        let tray: HashSet<Identity> = self.before.iter().filter(|(_, restore)| **restore == Some(Action::Hide))
            .map(|(identity, _)| *identity).collect();
        TRAY_BEFORE.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_owned(), tray);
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
                    let (on_exit, mut on_ready) = cleanup_actions(Some(restore), status, false)?;
                    if matches!(self.client, Client::Steam) && !status && on_ready == Some(Action::Minimize) {
                        on_ready = Some(steam_put_away(&window.title));
                    }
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
        // EA may reactivate an existing primary as the renderer opens. Keep
        // it alive for the game, out of the way, and never bury a consent dialog.
        if let Some(window) = ea_exit.filter(|window| game_in_front()
            && Window::read(window.handle as HWND, true).as_ref() == Some(*window)
            && window.ordinary_ea_app() && !ea_app_has_prompt(window)) {
            request(window, Action::Minimize, source, "ready");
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
        if matches!(self.client, Client::Steam) && !passive_steam_window(window.handle as HWND) { return None; }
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
    if source == "ea" && (ea_app_has_prompt(window) || window.owner != 0) { return false; }
    if source == "steam" && (Window::read(window.handle as HWND, true).as_ref() != Some(window)
        || !passive_steam_window(window.handle as HWND)) { return false; }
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

// Connect can reuse the progress window for a cloud-save conflict. Never
// close it or hide it again when the player opens it from the tray.
struct UbisoftQuiet {
    until: Instant,
    folder: String,
    hidden: HashSet<Identity>,
}

static UBISOFT_QUIET: Mutex<Option<UbisoftQuiet>> = Mutex::new(None);
const UBISOFT_QUIET_FOR: Duration = Duration::from_secs(30);

pub(crate) fn end_ubisoft_quiet() { *UBISOFT_QUIET.lock().unwrap_or_else(|e| e.into_inner()) = None; }

fn ubisoft_folder() -> Option<String> {
    if let Some(Client::Folder(dir, _)) = client_folder("uplay", UBISOFT) { return Some(dir); }
    let path = crate::library::reg::hklm_str(r"SOFTWARE\WOW6432Node\Ubisoft\Launcher", "InstallDir")
        .map(std::path::PathBuf::from).filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("ProgramFiles(x86)").map(|base|
            std::path::PathBuf::from(base).join(r"Ubisoft\Ubisoft Game Launcher")))?;
    Some(super::normalize_dir(path.to_str()?))
}

fn ubisoft_sync_title(title: &str) -> bool {
    let title = title.trim().to_lowercase();
    let status = ["ubisoft connect", "ubisoft connect pc", "uplay"].iter()
        .find_map(|client| title.strip_prefix(*client).and_then(|s| s.strip_prefix(" - ")))
        .unwrap_or(&title);
    matches!(status.trim_end_matches(['.', '…']), "ubisoft connect" | "ubisoft connect pc" | "uplay"
        | "synchronizing" | "synchronizing cloud saves" | "synchronizing your saved games with the cloud"
        | "synchronizing your save games with the cloud" | "synchronizing achievements with the cloud"
        | "sincronizzazione" | "sincronizzazione in corso" | "sincronizzazione dei salvataggi con il cloud"
        | "sincronizzazione dei salvataggi in corso") || crate::launch_curtain::waiting_caption(status)
}

impl UbisoftQuiet {
    fn hide_once(&mut self, now: Instant, window: &Window, hide: impl FnOnce() -> bool) {
        if now >= self.until || window.owner != 0 || !ubisoft_sync_title(&window.title)
            || self.hidden.contains(&window.identity()) { return; }
        if hide() { self.hidden.insert(window.identity()); }
    }
}

fn hide_ubisoft_sync(running: &[Running]) {
    let mut quiet = UBISOFT_QUIET.lock().unwrap_or_else(|e| e.into_inner());
    let Some(session) = quiet.as_ref() else { return; };
    if Instant::now() >= session.until { *quiet = None; return; }
    if !running.is_empty() { return; }
    let until = session.until;
    let client = Client::Folder(session.folder.clone(), UBISOFT);
    drop(quiet);
    for window in windows(&client, true) {
        let hwnd = window.handle as HWND;
        if unsafe { IsIconic(hwnd) != 0 || IsHungAppWindow(hwnd) != 0 } { continue; }
        let mut quiet = UBISOFT_QUIET.lock().unwrap_or_else(|e| e.into_inner());
        let Some(current) = quiet.as_mut().filter(|s| s.until == until) else { return; };
        current.hide_once(Instant::now(), &window, || {
            Window::read(hwnd, true).as_ref() == Some(&window)
                && request(&window, Action::Hide, "ubisoft", "after-game")
        });
    }
}

/// Andrea, 21 Dec: after an EA game closed, the EA app brought its Home page back to the front and it stayed
/// over Aster. For a short time after a game Aster started ends, and until the player touches the keyboard or
/// the mouse, an ordinary window of a partner launcher (EA app, Ubisoft Connect, Battle.net, Rockstar Games
/// Launcher) that comes to the front by itself goes back where it was, as Steam's windows already do: into
/// the tray if it was there before the launch, otherwise minimized. Aster then takes the screen back. The
/// launcher keeps running; dialogs, sign-in pages and anything waiting for an answer are never touched.
const AFTER_GAME_FOR: Duration = Duration::from_secs(15);

struct AfterGame {
    until: Instant,
    input: Option<u32>,
    tray: HashSet<Identity>,
    handled: HashSet<Identity>,
}

static AFTER_GAME: Mutex<Option<AfterGame>> = Mutex::new(None);
static TRAY_BEFORE: LazyLock<Mutex<HashMap<String, HashSet<Identity>>>> = LazyLock::new(Default::default);

#[derive(Clone, Copy, Debug, PartialEq)]
enum AfterGameStep { Look, Wait, End }

/// A launch from Aster or a window picked in Window Management: from here on a launcher in front is what the
/// player asked for, also with the pad, which Windows' input clock does not see.
pub(crate) fn end_after_game() { *AFTER_GAME.lock().unwrap_or_else(|e| e.into_inner()) = None; }

/// Whether to look at the window in front now, wait (a panel of Aster is open), or stop: the time is over,
/// the player used the keyboard or the mouse, or another game is running or starting.
fn after_game_step(now: Instant, until: Instant, armed_input: Option<u32>, input: Option<u32>, game_running: bool, panel: bool) -> AfterGameStep {
    if now >= until || armed_input.is_none() || input != armed_input || game_running { AfterGameStep::End }
    else if panel { AfterGameStep::Wait }
    else { AfterGameStep::Look }
}

/// The partner launcher a program belongs to, by its file name (Rockstar's by its installed path).
fn partner_launcher(executable: &str) -> Option<&'static str> {
    match file_name(executable).to_ascii_lowercase().as_str() {
        "eadesktop.exe" | "ealauncher.exe" => Some("ea"),
        "ubisoftconnect.exe" | "upc.exe" | "uplay.exe" => Some("ubisoft"),
        "battle.net.exe" => Some("battlenet"),
        "launcher.exe" if crate::launch_curtain::launcher_image(executable)
            && normalize_path(executable).contains(r"\rockstar games\") => Some("rockstar"),
        _ => None,
    }
}

/// A launcher window that may be put away after the game: its own main window, with a caption, not a
/// dialog, nothing waiting for an answer, and not one already put away once (shown again by the player).
fn after_game_window(owner: isize, class: &str, title: &str, movable: bool, prompt: bool, handled: bool) -> bool {
    owner == 0 && class != "#32770" && !title.trim().is_empty() && movable && !prompt && !handled
}

/// After a game has ended: puts away a partner launcher window that has come to the front by itself.
/// True when one was, so the caller brings Aster back.
fn put_away_partner_front(running: &[Running]) -> bool {
    let mut slot = AFTER_GAME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(after) = slot.as_mut() else { return false; };
    // A game can end while the next one is already starting. Never block here (see `request`).
    let starting = super::PENDING.try_lock().is_ok_and(|pending| pending.is_some());
    match after_game_step(Instant::now(), after.until, after.input, input_tick(), starting || !running.is_empty(), crate::guide::presented()) {
        AfterGameStep::End => { *slot = None; return false; }
        AfterGameStep::Wait => return false,
        AfterGameStep::Look => {}
    }
    let front = unsafe { GetForegroundWindow() };
    if front.is_null() { return false; }
    let Some(window) = Window::read(front, true) else { return false; };
    let Some(source) = exe_of(window.process).and_then(|exe| partner_launcher(&exe)) else { return false; };
    // Connect's sync window has its own rule (hide_ubisoft_sync); a second request would show it again.
    // Andrea, 22 Dec: after Assassin's Creed Unity closed, Connect's page that sends the achievements stayed in
    // front for four seconds and nothing in the log shows a request to hide it. If that rule did not take it
    // away and it is the window in front, it is hidden here and Aster takes the screen back at once, also when
    // Windows refuses the request (a window that is not answering). Never a dialog or a page that asks something.
    if source == "ubisoft" && ubisoft_sync_title(&window.title) {
        if after.handled.contains(&window.identity()) { return false; }
        after.handled.insert(window.identity());
        let asks = window.class == "#32770" || unsafe { IsWindowEnabled(front) } == 0 || interactive_window(front);
        crate::log::info(&format!("ubisoft: sync page in front after the game, class={} owned={} hung={} asks={asks}",
            window.class, window.owner != 0, unsafe { IsHungAppWindow(front) } != 0));
        if asks { return false; }
        request(&window, Action::Hide, source, "after-game-front");
        return true;
    }
    let prompt = unsafe { IsHungAppWindow(front) != 0 || IsIconic(front) != 0 }
        || (source == "ea" && ea_app_has_prompt(&window));
    if !after_game_window(window.owner, &window.class, &window.title, window.can_move(), prompt,
        after.handled.contains(&window.identity())) { return false; }
    let action = if after.tray.contains(&window.identity()) { Action::Hide } else { Action::Minimize };
    after.handled.insert(window.identity());
    request(&window, action, source, "after-game")
}

/// Andrea, 21 Dec (asked twice): Steam's own window (the library, the store, Friends, offers) stayed on screen
/// behind and around a Steam game. While a Steam game Aster started is running, and for AFTER_GAME_FOR after
/// it ends, a window of the Steam client that only shows its library, a list or a status, and that is not the
/// window in front, goes to the tray (steam_put_away), so the game and Aster are all the player sees. Steam keeps running. The window
/// in front is the player's (they may have picked it in Aster's switcher), and anything that asks something
/// (sign-in, terms, cloud conflicts, the notice before an EA game: passive_steam_window says no, or it is
/// owned by another window) is never touched. A window Steam keeps bringing back is left alone after a few tries.
struct SteamQuiet {
    until: Option<Instant>,
    tries: HashMap<Identity, u32>,
}

const STEAM_QUIET_TRIES: u32 = 4;
static STEAM_QUIET: Mutex<Option<SteamQuiet>> = Mutex::new(None);

/// Whether a Steam window is put away now: on screen, its own top window, only showing something, not in front,
/// not already tried too often.
fn steam_window_put_away(shown: bool, owner: isize, passive: bool, in_front: bool, tries: u32) -> bool {
    shown && owner == 0 && passive && !in_front && tries < STEAM_QUIET_TRIES
}

#[test]
fn steams_own_windows_stay_away_during_a_game_but_never_a_question_or_the_players_choice() {
    assert!(steam_window_put_away(true, 0, true, false, 0));
    // A question, a popup owned by another window, the window in front, one already minimized.
    assert!(!steam_window_put_away(true, 0, false, false, 0));
    assert!(!steam_window_put_away(true, 42, true, false, 0));
    assert!(!steam_window_put_away(true, 0, true, true, 0));
    assert!(!steam_window_put_away(false, 0, true, false, 0));
    // Steam keeps reopening it: left alone after a few tries.
    assert!(!steam_window_put_away(true, 0, true, false, STEAM_QUIET_TRIES));
}

pub(super) fn quiet_steam_from(id: &str) {
    if !id.starts_with("steam:") { return; }
    let mut slot = STEAM_QUIET.lock().unwrap_or_else(|e| e.into_inner());
    match slot.as_mut() {
        Some(quiet) => quiet.until = None,
        None => *slot = Some(SteamQuiet { until: None, tries: HashMap::new() }),
    }
}

fn keep_steam_away(running: &[Running]) {
    let mut slot = STEAM_QUIET.lock().unwrap_or_else(|e| e.into_inner());
    let Some(quiet) = slot.as_mut() else { return; };
    let now = Instant::now();
    if running.iter().any(|game| from_source(game, "steam")) { quiet.until = None; }
    else if quiet.until.get_or_insert(now + AFTER_GAME_FOR).saturating_duration_since(now).is_zero() {
        *slot = None;
        return;
    }
    if crate::guide::presented() { return; }
    let front = unsafe { GetForegroundWindow() } as isize;
    for window in windows(&Client::Steam, true) {
        let handle = window.handle as HWND;
        let shown = unsafe { IsWindowVisible(handle) != 0 && IsIconic(handle) == 0 } && window.can_move()
            && !window.title.trim().is_empty() && window.class != "#32770";
        let tries = quiet.tries.get(&window.identity()).copied().unwrap_or(0);
        if !steam_window_put_away(shown, window.owner, shown && passive_steam_window(handle), window.handle == front, tries) {
            continue;
        }
        quiet.tries.insert(window.identity(), tries + 1);
        request(&window, steam_put_away(&window.title), "steam", "during-game");
    }
}

pub(super) fn game_closed(id: &str, ubisoft: bool, from_aster: bool) {
    if id.starts_with("steam:") {
        if let Some(quiet) = STEAM_QUIET.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            quiet.until = Some(Instant::now() + AFTER_GAME_FOR);
        }
    }
    let tray = TRAY_BEFORE.lock().unwrap_or_else(|e| e.into_inner()).remove(id).unwrap_or_default();
    if from_aster {
        *AFTER_GAME.lock().unwrap_or_else(|e| e.into_inner()) = Some(AfterGame {
            until: Instant::now() + AFTER_GAME_FOR, input: input_tick(), tray, handled: HashSet::new(),
        });
    }
    if ubisoft {
        let session = ubisoft_folder().map(|folder| UbisoftQuiet {
            until: Instant::now() + UBISOFT_QUIET_FOR, folder, hidden: HashSet::new(),
        });
        *UBISOFT_QUIET.lock().unwrap_or_else(|e| e.into_inner()) = session;
    }
    let Some((source, _)) = id.split_once(':') else { return; };
    if let Some(windows) = SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).remove(id) {
        // For direct Connect launches the same HWND can now be syncing.
        // Keep the independent cleanup of Steam windows on partner launches.
        if ubisoft && source == "ubisoft" { return; }
        let mut closed = CLOSED.lock().unwrap_or_else(|e| e.into_inner());
        let cleanup = closed.entry(source.to_owned()).or_default();
        cleanup.windows.extend(windows);
        cleanup.deadline = None;
    }
}

/// Andrea, 23 Dec: «dei flash al rientro da AC Revelations». When a game that runs through Ubisoft Connect
/// ends, Connect puts the page that syncs the saves in front. Aster hid it within the second, but it was seen.
/// For a few seconds after such a game Aster stays above the other windows from the moment it is in front
/// (or that page is), so the page comes up behind Aster and is hidden there. Aster stops staying above at
/// once when anything else takes the front (a question of Connect's, another program, a new launch), and
/// never touches its place while the launch window owns it.
const ABOVE_CONNECT_FOR: Duration = Duration::from_secs(8);

pub(super) fn stay_above_connect_sync(app: &tauri::AppHandle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tauri::Manager;
    static WATCHING: AtomicBool = AtomicBool::new(false);
    let Some(window) = app.get_window("main") else { return; };
    let Ok(main) = window.hwnd().map(|handle| handle.0 as isize) else { return; };
    if WATCHING.swap(true, Ordering::AcqRel) { return; }
    std::thread::spawn(move || {
        let until = Instant::now() + ABOVE_CONNECT_FOR;
        let mut held = false;
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(40));
            if crate::launch_curtain::covering_main() || super::PENDING.try_lock().is_ok_and(|pending| pending.is_some()) { break; }
            let front = unsafe { GetForegroundWindow() };
            if front.is_null() { continue; }
            let sync_page = front as isize != main && Window::read(front, true).is_some_and(|page|
                page.owner == 0 && page.class != "#32770" && ubisoft_sync_title(&page.title)
                    && exe_of(page.process).and_then(|exe| partner_launcher(&exe)) == Some("ubisoft"));
            if front as isize == main || sync_page {
                if !held && crate::app_controller::input_desktop_matches() && window.set_always_on_top(true).is_ok() {
                    held = true;
                    crate::log::info("ubisoft: Aster stays above while Connect syncs after the game");
                }
            } else if held { break; }
        }
        if held && !crate::launch_curtain::covering_main() {
            let _ = window.set_always_on_top(false);
            crate::log::info("ubisoft: Aster no longer stays above");
        }
        WATCHING.store(false, Ordering::Release);
    });
}

/// Puts away what the launchers left behind after a game. True when a launcher window that had taken the
/// front by itself after the game was put away: the caller then brings Aster back.
pub(super) fn close_finished(running: &[Running]) -> bool {
    if !crate::app_controller::input_desktop_matches() { return false; }
    hide_ubisoft_sync(running);
    keep_steam_away(running);
    let returned = put_away_partner_front(running);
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
    returned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_new_unowned_steam_launch_progress_window_can_yield_to_a_partner() {
        let window = Window { handle: 28835996, owner: 0, process: 9716, birth: 1, thread: 2,
            class: "SDL_app".into(), title: "Avvio in corso...".into() };
        let empty = HashMap::new();
        assert!(new_steam_status(&window, &empty));
        for action in [None, Some(Action::Hide), Some(Action::Minimize)] {
            assert!(!new_steam_status(&window, &HashMap::from([(window.identity(), action)])));
        }
        for title in ["Steam", "Steam Big Picture Mode", "Steam Guard", "Accedi", "Launch Options", "EULA", "ACOdyssey"] {
            assert!(!new_steam_status(&Window { title: title.into(), ..window.clone() }, &empty));
        }
        assert!(!new_steam_status(&Window { owner: 7, ..window.clone() }, &empty));
        assert!(!new_steam_status(&Window { class: "#32770".into(), ..window }, &empty));
    }

    #[test]
    fn ubisoft_sync_hides_only_known_progress_titles() {
        for title in ["Ubisoft Connect", "UPLAY", "Ubisoft Connect PC",
            "Ubisoft Connect - Synchronizing cloud saves...", "Sincronizzazione in corso…"] {
            assert!(ubisoft_sync_title(title), "{title}");
        }
        for title in ["", "Ubisoft Connect - Accedi", "Conflitto di sincronizzazione", "Cloud Save Conflict",
            "Ubisoft Connect - Synchronizing cloud saves failed", "Ubisoft Connect - Update", "Account linking",
            "Ubisoft Connect - Save sync error", "Uplay - Synchronization required"] {
            assert!(!ubisoft_sync_title(title), "{title}");
        }
    }

    #[test]
    fn ubisoft_sync_does_not_hide_a_reopened_window() {
        let now = Instant::now();
        let mut session = UbisoftQuiet { until: now + UBISOFT_QUIET_FOR, folder: String::new(), hidden: HashSet::new() };
        let mut window = Window { handle: 7, owner: 0, thread: 2, process: 510, birth: 123,
            class: "QtWindow".into(), title: "Ubisoft Connect".into() };
        session.hide_once(now, &window, || false);
        assert!(session.hidden.is_empty());
        session.hide_once(now, &window, || true);
        assert!(session.hidden.contains(&window.identity()));
        window.title = "Ubisoft Connect PC".into();
        session.hide_once(now, &window, || panic!("tray reopen must stay visible"));
        window.birth += 1;
        window.owner = 3;
        session.hide_once(now, &window, || panic!("owned popup"));
        window.owner = 0;
        session.hide_once(now, &window, || true);
        assert_eq!(session.hidden.len(), 2);
        window.handle += 1;
        session.hide_once(now + UBISOFT_QUIET_FOR, &window, || panic!("expired quiet period"));
    }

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
    fn a_launcher_window_is_put_away_after_the_game_only_until_the_player_acts() {
        let now = Instant::now();
        let until = now + AFTER_GAME_FOR;
        assert_eq!(after_game_step(now, until, Some(5), Some(5), false, false), AfterGameStep::Look);
        assert_eq!(after_game_step(now, until, Some(5), Some(5), false, true), AfterGameStep::Wait);
        // Keyboard or mouse since the game ended, the time is over, another game runs, no input clock.
        assert_eq!(after_game_step(now, until, Some(5), Some(6), false, false), AfterGameStep::End);
        assert_eq!(after_game_step(until, until, Some(5), Some(5), false, false), AfterGameStep::End);
        assert_eq!(after_game_step(now, until, Some(5), Some(5), true, false), AfterGameStep::End);
        assert_eq!(after_game_step(now, until, None, None, false, false), AfterGameStep::End);
    }

    #[test]
    fn only_a_launchers_own_quiet_main_window_is_put_away_after_the_game() {
        assert!(after_game_window(0, "Qt5152QWindowOwnDCIcon", "EA", true, false, false));
        assert!(after_game_window(0, "Chrome_WidgetWin_0", "Battle.net", true, false, false));
        assert!(!after_game_window(7, "Qt5152QWindowOwnDCIcon", "EA", true, false, false));
        assert!(!after_game_window(0, "#32770", "EA", true, false, false));
        assert!(!after_game_window(0, "Qt5152QWindowOwnDCIcon", " ", true, false, false));
        // A sign-in page or a popup (can_move), a prompt, or a window the player brought back.
        assert!(!after_game_window(0, "Qt5152QWindowOwnDCIcon", "EA", false, false, false));
        assert!(!after_game_window(0, "Qt5152QWindowOwnDCIcon", "EA", true, true, false));
        assert!(!after_game_window(0, "Qt5152QWindowOwnDCIcon", "EA", true, false, true));
        assert_eq!(partner_launcher(r"C:\Program Files\Electronic Arts\EA Desktop\EA Desktop\EADesktop.exe"), Some("ea"));
        assert_eq!(partner_launcher(r"C:\Program Files (x86)\Ubisoft\Ubisoft Game Launcher\upc.exe"), Some("ubisoft"));
        assert_eq!(partner_launcher(r"C:\Program Files (x86)\Battle.net\Battle.net.exe"), Some("battlenet"));
        assert_eq!(partner_launcher(r"C:\Games\Other\launcher.exe"), None);
        assert_eq!(partner_launcher(r"C:\Program Files\Steam\steam.exe"), None);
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
