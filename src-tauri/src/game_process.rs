//! Which running program is the game itself once a launcher has handed over, for the length of
//! a play session. The rules follow Arc by its contributors (MIT): a game is a program whose
//! image sits inside the game's own install folder, compared by real path (8.3 short names and
//! casing resolved), and which is not a store client, a bootstrap wrapper, a crash handler, a
//! setup program or an anti-cheat helper. Arc's code is not included; the lists are its own.

use std::path::{Component, Path, PathBuf};

/// Store clients and launchers that run beside many games, matched by their whole file name.
const CLIENTS: &[&str] = &[
    "steam.exe", "epicgameslauncher.exe", "riotclientservices.exe", "battle.net.exe", "galaxyclient.exe",
    "ubisoftconnect.exe", "upc.exe", "eadesktop.exe", "ealauncher.exe", "origin.exe", "socialclubhelper.exe",
    "rockstarservice.exe", "playgtav.exe", "valorant.exe", "start_protected_game.exe",
];

/// Parts of a file name that mark a helper rather than the game: setup and removal, runtimes,
/// crash reporters, anti-cheat, updaters and launchers.
const HELPER_PARTS: &[&str] = &[
    "unins", "uninstall", "vc_redist", "vcredist", "dxsetup", "unitycrashhandler",
    "crashreport", "crashhandler", "crashpad", "easyanticheat", "eac_launcher", "beservice", "belauncher",
    "ue4prereq", "redistributable", "dotnet", "msiexec", "cefsubprocess", "gamesessionmonitor",
    "blizzardbrowser", "crs-handler", "crs-uploader", "crs-video", "x360ce", "vconsole", "leagueclientux",
    "riotclient", "battle.net", "winmtr", "ucsvc", "iigw_server", "tslgame_be", "tslgame_zk", "csgo_legacy_app",
];

/// Common words that mark a helper only when a word of the name ends with them: «GameLauncher» and
/// «app-config» are helpers, «ServiceStation» and «UpdateWars» are games.
const HELPER_WORDS: &[&str] = &[
    "setup", "install", "installer", "update", "updater", "helper", "launcher", "reporter", "service", "services",
    "benchmark", "config", "diagnostic", "diagnostics", "bootstrap", "bootstrapper",
];

/// Whole file names of tools that ship inside game folders.
const TOOLS: &[&str] = &["editor.exe", "unrealeditor.exe", "fmeditor.exe", "option.exe", "kscviewer.exe"];

/// Folders inside an install that hold runtimes, redistributables or third-party parts.
const SKIPPED_FOLDERS: &[&str] = &[
    "_commonredist", "redist", "redistributables", "thirdparty", "battleye", "riot client", "steamworks shared",
    "jre", "jre32", "jre64", "backup", "backups", "__backup",
];

/// A program's file name that is never the game: a store client, a tool or a helper.
pub(crate) fn helper_image(file_name: &str) -> bool {
    let name = file_name.to_ascii_lowercase();
    let stem = name.strip_suffix(".exe").unwrap_or(&name);
    CLIENTS.contains(&name.as_str()) || TOOLS.contains(&name.as_str()) || HELPER_PARTS.iter().any(|part| name.contains(part))
        || stem.split(|c: char| !c.is_alphabetic()).any(|word| HELPER_WORDS.iter().any(|helper| word.ends_with(helper)))
}

/// The path as Windows resolves it: short names expanded and the real casing, when the path
/// can be resolved at all.
fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn same_component(a: Component<'_>, b: Component<'_>) -> bool {
    a.as_os_str().to_string_lossy().eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
}

/// The folders between `install` and `image`, when `image` is inside `install`.
fn inside<'a>(image: &'a Path, install: &Path) -> Option<Vec<Component<'a>>> {
    let mut parts = image.components();
    for root in install.components() {
        if !same_component(parts.next()?, root) { return None; }
    }
    let rest: Vec<_> = parts.collect();
    (!rest.is_empty()).then_some(rest)
}

/// Whether `image` (a running program's full path) is the game installed in `install`: an
/// `.exe` inside that folder, outside its runtime folders, and not a helper.
pub(crate) fn game_image(image: &Path, install: &Path) -> bool {
    if !image.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) { return false; }
    let (image, install) = (real(image), real(install));
    let Some(rest) = inside(&image, &install) else { return false };
    let (file, folders) = rest.split_last().expect("inside() never returns an empty path");
    if folders.iter().any(|folder| {
        let name = folder.as_os_str().to_string_lossy().to_ascii_lowercase();
        name.starts_with("battle.net.") || SKIPPED_FOLDERS.contains(&name.as_str())
    }) {
        return false;
    }
    !helper_image(&file.as_os_str().to_string_lossy())
}

/// The running game installed in `install`, by process id and image path: the first program
/// that passes `game_image`. Nothing while only launchers and helpers run.
#[cfg(windows)]
pub(crate) fn find_game_process(install: &Path) -> Option<(u32, PathBuf)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};

    let install = real(install);
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE { return None; }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut found = None;
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while more {
        let length = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
        // The name alone rules most programs out without opening them.
        if entry.th32ProcessID != 0 && !helper_image(&name) {
            let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID) };
            if !process.is_null() {
                let mut path = vec![0u16; 32768];
                let mut size = path.len() as u32;
                let named = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut size) } != 0;
                unsafe { CloseHandle(process) };
                if named {
                    let image = PathBuf::from(String::from_utf16_lossy(&path[..size as usize]));
                    if game_image(&image, &install) {
                        found = Some((entry.th32ProcessID, image));
                        break;
                    }
                }
            }
        }
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    unsafe { CloseHandle(snapshot) };
    found
}

#[cfg(not(windows))]
pub(crate) fn find_game_process(_install: &Path) -> Option<(u32, PathBuf)> { None }

// A local game started through its own launcher.
//
// Issue #16: a game added by hand whose executable is a launcher (AmericasLauncher starts its game
// as `cmd /c runner.exe`, from a folder that is not the launcher's) had Aster follow the launcher:
// its window was shown as the game, made borderless, and the session lasted as long as the launcher
// stayed open. The answer is the one Playnite («original process or any of its child processes»),
// Lutris and Steam give: what the started program starts belongs to the launch. Here the family is
// kept by process id and creation time, so a wrapper that has already exited still links its
// children, and the parts are told apart:
//   · the launcher: the started executable, or a copy of it that restarted itself;
//   · carriers: Windows' own programs (cmd, conhost, PowerShell), helpers and browsers;
//   · the game: any other program of the family, from the moment it shows a window. A build tool or
//     a download that never has a window does not take the launch away from the launcher.
// Once a game has been seen the launcher no longer counts for the session, the window or the focus.

/// Browsers a launcher opens for news, a link or a sign-in.
const BROWSERS: &[&str] = &["msedge.exe", "msedgewebview2.exe", "chrome.exe", "firefox.exe", "brave.exe", "opera.exe",
    "vivaldi.exe", "iexplore.exe"];

/// A file name that says launcher. Only a hint: what the program starts is what settles it.
pub(crate) fn launcher_name(file_name: &str) -> bool {
    file_name.to_ascii_lowercase().contains("launcher")
}

fn path_key(path: &str) -> String {
    path.replace('/', "\\").to_ascii_lowercase()
}

fn key_name(key: &str) -> &str {
    key.rsplit('\\').next().unwrap_or(key)
}

/// A program of the family that only carries the launch along. `image` and `windows` are path keys;
/// `windows` ends with a separator.
fn carrier(image: &str, windows: &str) -> bool {
    let name = key_name(image);
    image.starts_with(windows) || helper_image(name) || BROWSERS.contains(&name)
}

/// Where a running program stands in a local launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    /// The launcher, while nothing it started has shown a window.
    Launcher,
    /// The launcher after its game appeared: no longer the game, its window or its session.
    LauncherLeft,
    Game,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part { Launcher, Carrier, Candidate, Game }

#[derive(Clone, Debug)]
struct Member {
    pid: u32,
    created: u64,
    name: String,
    part: Part,
    alive: bool,
    /// Another program runs under this id now: nothing born later descends from this member.
    replaced: bool,
}

/// A running program as a look finds it: its parent's id, when it was created and its full path.
pub(crate) struct Seen<'a> {
    pub(crate) pid: u32,
    pub(crate) parent: u32,
    pub(crate) created: u64,
    pub(crate) image: &'a str,
}

/// Everything one local launch has started so far.
#[derive(Clone, Debug)]
pub(crate) struct Family {
    launcher: String,
    members: Vec<Member>,
    handed_over: bool,
}

impl Family {
    pub(crate) fn new(pid: u32, created: u64, image: &str) -> Self {
        let launcher = path_key(image);
        let name = key_name(&launcher).to_owned();
        Self { launcher, members: vec![Member { pid, created, name, part: Part::Launcher, alive: true, replaced: false }],
            handed_over: false }
    }

    /// Whether a program with this parent could belong here and is worth a closer look.
    fn links(&self, pid: u32, parent: u32) -> bool {
        parent != 0 && self.members.iter().any(|member| member.pid == parent && !member.replaced)
            && !self.members.iter().any(|member| member.pid == pid && member.alive)
    }

    /// Takes the program in when a member started it. The parent must be older than the child:
    /// Windows keeps a parent's id after the parent is gone, and gives the id to someone else.
    pub(crate) fn join(&mut self, seen: &Seen<'_>, windows: &str) -> bool {
        if self.members.iter().any(|member| member.pid == seen.pid && member.created == seen.created) { return false; }
        if seen.parent == 0 || !self.members.iter().any(|member|
            member.pid == seen.parent && !member.replaced && member.created <= seen.created) { return false; }
        let image = path_key(seen.image);
        let part = if image == self.launcher { Part::Launcher }
            else if carrier(&image, windows) { Part::Carrier }
            else { Part::Candidate };
        self.members.push(Member { pid: seen.pid, created: seen.created, name: key_name(&image).to_owned(), part,
            alive: true, replaced: false });
        true
    }

    /// Brings the family up to date. `live` gives the creation time of whatever runs under an id now,
    /// `windowed` whether a program shows a window of its own, `plays` whether a program shows a
    /// game's own window rather than a page of buttons. Returns the games first seen this time.
    ///
    /// A started program that is itself playing is the game, not a launcher: a tool it opens beside
    /// it (a mod manager, a map editor) does not take the launch away from it.
    pub(crate) fn settle(&mut self, live: impl Fn(u32) -> Option<u64>, windowed: impl Fn(u32) -> bool,
        plays: impl Fn(u32) -> bool) -> Vec<(u32, String)> {
        let mut appeared = Vec::new();
        for member in &mut self.members {
            let now = live(member.pid);
            member.alive = now == Some(member.created);
            if !member.alive && now.is_some() { member.replaced = true; }
        }
        let launcher_plays = !self.handed_over
            && self.members.iter().any(|member| member.alive && member.part == Part::Launcher && plays(member.pid));
        for member in &mut self.members {
            if !launcher_plays && member.alive && member.part == Part::Candidate && windowed(member.pid) {
                member.part = Part::Game;
                appeared.push((member.pid, member.name.clone()));
            }
        }
        if !appeared.is_empty() { self.handed_over = true; }
        appeared
    }

    fn standing_of(&self, member: &Member) -> Option<Standing> {
        match member.part {
            Part::Game => Some(Standing::Game),
            Part::Launcher => Some(if self.handed_over { Standing::LauncherLeft } else { Standing::Launcher }),
            Part::Carrier | Part::Candidate => None,
        }
    }

    /// Where the program stands, by id alone or by id and creation time.
    pub(crate) fn standing(&self, pid: u32, created: Option<u64>) -> Option<Standing> {
        let member = self.members.iter().find(|member| member.pid == pid && member.alive
            && created.is_none_or(|created| created == member.created))?;
        self.standing_of(member)
    }

    fn running(&self) -> bool {
        self.members.iter().any(|member| member.alive)
    }

    /// The programs whose windows matter at the next look: the launcher and what could be its game.
    fn watched(&self) -> impl Iterator<Item = u32> + '_ {
        self.members.iter().filter(|member| member.alive && matches!(member.part, Part::Launcher | Part::Candidate))
            .map(|member| member.pid)
    }

    /// The launcher left open after its game ended, when nothing else of the family still runs:
    /// a launcher that is still downloading or building something is not left behind, it is busy.
    pub(crate) fn left_behind(&self) -> Vec<(u32, u64)> {
        let alive = || self.members.iter().filter(|member| member.alive);
        if !self.handed_over || alive().any(|member| member.part != Part::Launcher) { return Vec::new(); }
        alive().map(|member| (member.pid, member.created)).collect()
    }
}

#[cfg(windows)]
mod families {
    use super::{Family, Seen, Standing};
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// How often the families are looked at again when someone asks where a program stands.
    const LOOK_EVERY: Duration = Duration::from_millis(400);

    struct Followed {
        families: Vec<(String, Family)>,
        looked: Option<Instant>,
    }

    static FOLLOWED: Mutex<Followed> = Mutex::new(Followed { families: Vec::new(), looked: None });
    /// Whether any family is followed, so the usual case costs one read.
    static ANY: AtomicBool = AtomicBool::new(false);

    fn windows_folder() -> String {
        let mut folder = super::path_key(&std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()));
        if !folder.ends_with('\\') { folder.push('\\'); }
        folder
    }

    /// Every running program with its parent.
    pub(crate) fn programs() -> Vec<(u32, u32)> {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
        };
        let mut found = Vec::new();
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE { return found; }
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
        while more {
            if entry.th32ProcessID != 0 { found.push((entry.th32ProcessID, entry.th32ParentProcessID)); }
            more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
        }
        unsafe { CloseHandle(snapshot) };
        found
    }

    /// Of these programs, the ones that show a window of their own (visible, not owned by another
    /// window, not a tool window or a console, and large enough to be more than a tray or a
    /// notification), and the ones among them that show a game's window: on screen and not a page
    /// of controls, as a launcher's is.
    fn windows_of(programs: &HashSet<u32>) -> (HashSet<u32>, HashSet<u32>) {
        use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic,
            IsWindowVisible, GWL_EXSTYLE, GW_OWNER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        };
        struct Search<'a> { programs: &'a HashSet<u32>, windowed: HashSet<u32>, playing: HashSet<u32> }
        unsafe extern "system" fn visit(hwnd: HWND, search: LPARAM) -> i32 {
            let search = &mut *(search as *mut Search<'_>);
            let mut pid = 0u32;
            if GetWindowThreadProcessId(hwnd, &mut pid) == 0 || !search.programs.contains(&pid) { return 1; }
            if IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null()
                || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 { return 1; }
            let mut class = [0u16; 48];
            let length = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
            let class = String::from_utf16_lossy(&class[..length]);
            if matches!(class.as_str(), "ConsoleWindowClass" | "PseudoConsoleWindow" | "CASCADIA_HOSTING_WINDOW_CLASS") { return 1; }
            let mut frame = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            let minimized = IsIconic(hwnd) != 0;
            if !minimized && !(GetWindowRect(hwnd, &mut frame) != 0
                && frame.right - frame.left >= 320 && frame.bottom - frame.top >= 180) { return 1; }
            search.windowed.insert(pid);
            if !minimized && !crate::launch_curtain::configuration_controls(hwnd) { search.playing.insert(pid); }
            1
        }
        let mut search = Search { programs, windowed: HashSet::new(), playing: HashSet::new() };
        unsafe { EnumWindows(Some(visit), &mut search as *mut Search<'_> as LPARAM) };
        (search.windowed, search.playing)
    }

    fn look(followed: &mut Followed, now: bool) {
        if followed.families.is_empty() { return; }
        if !now && followed.looked.is_some_and(|at| at.elapsed() < LOOK_EVERY) { return; }
        followed.looked = Some(Instant::now());
        let live = crate::launch_curtain::live_process_creation;
        let programs = programs();
        let windows = windows_folder();
        for (id, family) in &mut followed.families {
            // A wrapper and what it starts can both be new since the last look.
            loop {
                let mut grew = false;
                for &(pid, parent) in &programs {
                    if !family.links(pid, parent) { continue; }
                    let (Some(created), Some(image)) = (live(pid), crate::launcher::exe_of(pid)) else { continue };
                    grew |= family.join(&Seen { pid, parent, created, image: &image }, &windows);
                }
                if !grew { break; }
            }
            let (windowed, playing) = windows_of(&family.watched().collect());
            for (pid, name) in family.settle(live, |pid| windowed.contains(&pid), |pid| playing.contains(&pid)) {
                crate::log::info(&format!("launch {id}: its launcher started {name} (pid {pid}), followed as the game"));
            }
        }
        followed.families.retain(|(_, family)| family.running());
        ANY.store(!followed.families.is_empty(), Ordering::Release);
    }

    /// Starts following what the program Aster just started for a local game goes on to start.
    pub(crate) fn follow(id: &str, pid: u32, created: u64, image: &str) {
        let mut followed = FOLLOWED.lock().unwrap_or_else(|e| e.into_inner());
        followed.families.retain(|(known, _)| known != id);
        followed.families.push((id.to_owned(), Family::new(pid, created, image)));
        ANY.store(true, Ordering::Release);
    }

    /// Looks at the followed launches again. The tracker calls this on every scan.
    pub(crate) fn refresh() {
        if !ANY.load(Ordering::Acquire) { return; }
        look(&mut FOLLOWED.lock().unwrap_or_else(|e| e.into_inner()), false);
    }

    /// Where a running program stands, and in which game's launch.
    pub(crate) fn standing_of(pid: u32) -> Option<(String, Standing)> {
        if !ANY.load(Ordering::Acquire) { return None; }
        let followed = FOLLOWED.lock().unwrap_or_else(|e| e.into_inner());
        followed.families.iter().find_map(|(id, family)| family.standing(pid, None).map(|standing| (id.clone(), standing)))
    }

    /// Where this exact program stands in the launch of `id`.
    pub(crate) fn standing(id: &str, pid: u32, created: u64) -> Option<Standing> {
        if !ANY.load(Ordering::Acquire) { return None; }
        let mut followed = FOLLOWED.lock().unwrap_or_else(|e| e.into_inner());
        look(&mut followed, false);
        followed.families.iter().find(|(known, _)| known == id)?.1.standing(pid, Some(created))
    }

    /// The launcher of `id` left open with nothing else of its launch running, as of now.
    pub(crate) fn left_behind(id: &str) -> Vec<(u32, u64)> {
        if !ANY.load(Ordering::Acquire) { return Vec::new(); }
        let mut followed = FOLLOWED.lock().unwrap_or_else(|e| e.into_inner());
        look(&mut followed, true);
        followed.families.iter().find(|(known, _)| known == id).map(|(_, family)| family.left_behind()).unwrap_or_default()
    }
}

#[cfg(windows)]
pub(crate) use families::{follow, left_behind, programs as parents, refresh, standing, standing_of};

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS: &str = "c:\\windows\\";
    const LAUNCHER: &str = r"D:\Games\Americas\AmericasLauncher.exe";

    fn seen(pid: u32, parent: u32, created: u64, image: &str) -> Seen<'_> {
        Seen { pid, parent, created, image }
    }

    /// The launcher (10), the `cmd /c` it wraps the game in (20) and the game (30), all running.
    fn handed_over() -> Family {
        let mut family = Family::new(10, 100, LAUNCHER);
        assert!(family.join(&seen(20, 10, 110, r"C:\Windows\System32\cmd.exe"), WINDOWS));
        assert!(family.join(&seen(30, 20, 111, r"C:\Users\me\AppData\Local\vodka\victory.exe"), WINDOWS));
        family
    }

    fn all_alive(pid: u32) -> Option<u64> {
        match pid { 10 => Some(100), 20 => Some(110), 30 => Some(111), _ => None }
    }

    #[test]
    fn a_name_that_says_launcher_is_only_a_hint() {
        assert!(launcher_name("AmericasLauncher.exe"));
        assert!(launcher_name("launcher.exe"));
        assert!(!launcher_name("victory.exe"));
    }

    #[test]
    fn what_the_launcher_starts_is_the_game_once_it_has_a_window() {
        let mut family = handed_over();
        // Still loading: the launcher is what the player sees.
        assert!(family.settle(all_alive, |_| false, |_| false).is_empty());
        assert_eq!(family.standing(10, Some(100)), Some(Standing::Launcher));
        assert_eq!(family.standing(30, Some(111)), None);
        // The game's window is up, in a folder that is not the launcher's.
        assert_eq!(family.settle(all_alive, |pid| pid == 30, |_| false), vec![(30, "victory.exe".to_owned())]);
        assert_eq!(family.standing(30, Some(111)), Some(Standing::Game));
        assert_eq!(family.standing(30, None), Some(Standing::Game));
        assert_eq!(family.standing(10, Some(100)), Some(Standing::LauncherLeft));
        // The wrapper is never the game, and a namesake of the game's id is not it either.
        assert_eq!(family.standing(20, Some(110)), None);
        assert_eq!(family.standing(30, Some(999)), None);
        // Seen once, a game is not announced again.
        assert!(family.settle(all_alive, |pid| pid == 30, |_| false).is_empty());
    }

    #[test]
    fn the_launcher_is_left_behind_only_when_nothing_else_of_it_runs() {
        let mut family = handed_over();
        family.settle(all_alive, |pid| pid == 30, |_| false);
        assert!(family.left_behind().is_empty());
        // The game and its wrapper are gone, the launcher stayed open.
        family.settle(|pid| (pid == 10).then_some(100), |_| false, |_| false);
        assert_eq!(family.left_behind(), vec![(10, 100)]);
        assert_eq!(family.standing(10, None), Some(Standing::LauncherLeft));
        assert_eq!(family.standing(30, None), None);
        assert!(family.running());
        // The launcher closed too: nothing is left to follow.
        family.settle(|_| None, |_| false, |_| false);
        assert!(family.left_behind().is_empty());
        assert!(!family.running());
    }

    #[test]
    fn a_launcher_that_never_showed_a_game_keeps_the_launch() {
        // A build or a download: a tool with no window of its own.
        let mut family = Family::new(10, 100, LAUNCHER);
        assert!(family.join(&seen(40, 10, 120, r"C:\Users\me\.cargo\bin\cargo.exe"), WINDOWS));
        let live = |pid| match pid { 10 => Some(100), 40 => Some(120), _ => None };
        assert!(family.settle(live, |pid| pid == 10, |_| false).is_empty());
        assert_eq!(family.standing(10, None), Some(Standing::Launcher));
        assert_eq!(family.standing(40, None), None);
        assert!(family.left_behind().is_empty());
        // After a game, a tool still running means the launcher is busy, not left behind.
        assert!(family.join(&seen(30, 10, 130, r"D:\Runners\darner.exe"), WINDOWS));
        let live = |pid| match pid { 10 => Some(100), 40 => Some(120), 30 => Some(130), _ => None };
        family.settle(live, |pid| pid == 30, |_| false);
        family.settle(|pid| match pid { 10 => Some(100), 40 => Some(120), _ => None }, |_| false, |_| false);
        assert!(family.left_behind().is_empty());
    }

    #[test]
    fn a_game_that_opens_a_tool_of_its_own_stays_the_game() {
        // The started program shows a game's window, not a page of buttons: it is no launcher.
        let mut family = Family::new(10, 100, r"D:\Games\Colony\Colony.exe");
        assert!(family.join(&seen(30, 10, 120, r"D:\Games\Colony\ModManager.exe"), WINDOWS));
        let live = |pid| match pid { 10 => Some(100), 30 => Some(120), _ => None };
        assert!(family.settle(live, |_| true, |pid| pid == 10).is_empty());
        assert_eq!(family.standing(10, None), Some(Standing::Launcher));
        assert_eq!(family.standing(30, None), None);
        assert!(family.left_behind().is_empty());
        // A launcher that minimized or closed its page no longer shows anything of its own.
        assert_eq!(family.settle(live, |_| true, |_| false).len(), 1);
        assert_eq!(family.standing(10, None), Some(Standing::LauncherLeft));
        // After the handover the launcher's own window changes nothing.
        assert!(family.join(&seen(31, 10, 130, r"D:\Games\Colony\Second.exe"), WINDOWS));
        let live = |pid| match pid { 10 => Some(100), 30 => Some(120), 31 => Some(130), _ => None };
        assert_eq!(family.settle(live, |_| true, |pid| pid == 10).len(), 1);
    }

    #[test]
    fn helpers_browsers_and_copies_of_the_launcher_are_never_the_game() {
        let mut family = Family::new(10, 100, LAUNCHER);
        assert!(family.join(&seen(21, 10, 101, r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"), WINDOWS));
        assert!(family.join(&seen(22, 10, 102, r"D:\Games\Americas\Updater.exe"), WINDOWS));
        assert!(family.join(&seen(23, 10, 103, r"c:\WINDOWS\explorer.exe"), WINDOWS));
        // The launcher restarted itself after an update.
        assert!(family.join(&seen(24, 10, 104, &LAUNCHER.to_ascii_uppercase()), WINDOWS));
        let live = |pid| match pid { 21 => Some(101), 22 => Some(102), 23 => Some(103), 24 => Some(104), _ => None };
        assert!(family.settle(live, |_| true, |_| false).is_empty());
        for pid in 21..=23 { assert_eq!(family.standing(pid, None), None, "{pid}"); }
        assert_eq!(family.standing(24, None), Some(Standing::Launcher));
        // What the new copy starts still belongs to the launch.
        assert!(family.join(&seen(30, 24, 105, r"D:\Runners\Foxhound.exe"), WINDOWS));
        let live = |pid| match pid { 24 => Some(104), 30 => Some(105), _ => None };
        assert_eq!(family.settle(live, |pid| pid == 30, |_| false).len(), 1);
        assert_eq!(family.standing(24, None), Some(Standing::LauncherLeft));
    }

    #[test]
    fn only_a_child_born_after_its_parent_joins() {
        let mut family = Family::new(10, 100, LAUNCHER);
        // Older than the launcher: its parent was another program that had the same id before.
        assert!(!family.join(&seen(50, 10, 90, r"D:\Other\game.exe"), WINDOWS));
        assert!(!family.join(&seen(51, 77, 120, r"D:\Other\game.exe"), WINDOWS));
        assert!(!family.join(&seen(52, 0, 120, r"D:\Other\game.exe"), WINDOWS));
        assert!(family.join(&seen(30, 10, 120, r"D:\Runners\victory.exe"), WINDOWS));
        assert!(!family.join(&seen(30, 10, 120, r"D:\Runners\victory.exe"), WINDOWS));
        // The wrapper has exited: what it started is still found through it.
        assert!(family.join(&seen(20, 10, 121, r"C:\Windows\System32\cmd.exe"), WINDOWS));
        family.settle(|pid| match pid { 10 => Some(100), 30 => Some(120), _ => None }, |_| false, |_| false);
        assert!(family.links(31, 20));
        assert!(family.join(&seen(31, 20, 122, r"D:\Runners\victory.exe"), WINDOWS));
        // Once another program runs under the wrapper's id, its children are not the launch's.
        family.settle(|pid| match pid { 10 => Some(100), 20 => Some(500), _ => None }, |_| false, |_| false);
        assert!(!family.links(60, 20));
        assert!(!family.join(&seen(60, 20, 501, r"D:\Other\game.exe"), WINDOWS));
    }

    #[test]
    fn clients_helpers_and_tools_are_never_the_game() {
        for name in ["CrashReportClient.exe", "Launcher.exe", "UnityCrashHandler64.exe", "EasyAntiCheat_EOS_Setup.exe",
            "GameLauncher.exe", "Game_Launcher_x64.exe", "app-config.exe", "Setup64.exe", "GameUpdater.exe",
            "steam.exe", "GalaxyClient.exe", "unins000.exe", "vc_redist.x64.exe", "UnrealEditor.exe", "start_protected_game.exe"] {
            assert!(helper_image(name), "{name}");
        }
        for name in ["ServiceStation.exe", "UpdateWars.exe", "Helpers.exe", "ConfiguratorTycoon.exe", "Cyberpunk2077.exe", "witcher3.exe", "Hades.exe", "FactoryGame-Win64-Shipping.exe"] {
            assert!(!helper_image(name), "{name}");
        }
    }

    #[test]
    fn the_game_is_inside_its_own_folder_outside_runtime_folders() {
        let install = Path::new(r"C:\Games\Hades");
        assert!(game_image(Path::new(r"C:\Games\Hades\x64\Hades.exe"), install));
        assert!(game_image(Path::new(r"c:\games\HADES\x64\Hades.EXE"), install));
        assert!(!game_image(Path::new(r"C:\Games\Hades2\Hades2.exe"), install));
        assert!(!game_image(Path::new(r"C:\Games\Hades"), install));
        assert!(!game_image(Path::new(r"C:\Games\Hades\_CommonRedist\DirectX\dxsetup.exe"), install));
        assert!(!game_image(Path::new(r"C:\Games\Hades\jre\bin\java.exe"), install));
        assert!(!game_image(Path::new(r"C:\Games\Hades\x64\Hades.dll"), install));
        assert!(!game_image(Path::new(r"C:\Games\Hades\CrashReportClient.exe"), install));
    }

    #[cfg(windows)]
    #[test]
    fn a_short_name_is_the_same_folder() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let base = std::env::temp_dir().join(format!("aster game process {}", std::process::id()));
        let folder = base.join("Long Folder Name");
        std::fs::create_dir_all(&folder).unwrap();
        let game = folder.join("Game.exe");
        std::fs::write(&game, b"").unwrap();
        let wide: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
        let mut short = vec![0u16; 1024];
        let length = unsafe { GetShortPathNameW(wide.as_ptr(), short.as_mut_ptr(), short.len() as u32) } as usize;
        if length > 0 && length < short.len() {
            let short = PathBuf::from(std::ffi::OsString::from_wide(&short[..length]));
            assert!(game_image(&game, &short));
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
