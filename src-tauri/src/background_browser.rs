//! Windows browser policy for the independent session helper. No command lines, titles,
//! suspend calls or persistent changes. The caller must restore on uncertain audio state.
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    os::windows::{ffi::OsStringExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_NO_MORE_FILES, FILETIME, HWND, INVALID_HANDLE_VALUE, LPARAM, WAIT_TIMEOUT},
    System::{
        Com::CoTaskMemFree,
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{GetPriorityClass, GetProcessTimes, IsProcessCritical, OpenProcess, QueryFullProcessImageNameW,
            SetPriorityClass, WaitForSingleObject, BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SYNCHRONIZE},
    },
    UI::{
        Shell::{FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath},
        WindowsAndMessaging::{EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
            IsIconic, IsWindowVisible},
    },
};

const STABLE: Duration = Duration::from_secs(30);
const BROWSERS: [(&str, &str, &str); 4] = [
    ("msedge.exe", r"Microsoft\Edge\Application\msedge.exe", "Chrome_WidgetWin_1"),
    ("chrome.exe", r"Google\Chrome\Application\chrome.exe", "Chrome_WidgetWin_1"),
    ("firefox.exe", r"Mozilla Firefox\firefox.exe", "MozillaWindowClass"),
    ("brave.exe", r"BraveSoftware\Brave-Browser\Application\brave.exe", "Chrome_WidgetWin_1"),
];

// Resolve trusted machine locations once. Never trust PATH, environment variables,
// URL handlers or an executable basename as the authority for a priority change.
fn allowed(image: &OsStr, browser: usize) -> bool {
    static ROOTS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    let roots = ROOTS.get_or_init(|| [FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86].iter().filter_map(|id| {
        let mut raw = std::ptr::null_mut();
        let ok = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY as u32, std::ptr::null_mut(), &mut raw) } == 0;
        let folder = (ok && !raw.is_null()).then(|| {
            let len = (0..).take_while(|&i| unsafe { *raw.add(i) } != 0).count();
            PathBuf::from(OsString::from_wide(unsafe { std::slice::from_raw_parts(raw, len) }))
        });
        unsafe { CoTaskMemFree(raw as _) };
        folder.filter(|root| root.is_absolute() && root.parent().is_some() && !root.as_os_str().to_string_lossy().starts_with(r"\\"))
    }).collect());
    roots.iter().any(|root| image.eq_ignore_ascii_case(root.join(BROWSERS[browser].1).as_os_str()))
}

fn session(pid: u32) -> Option<u32> {
    let mut id = 0;
    (unsafe { ProcessIdToSessionId(pid, &mut id) } != 0 && id != 0).then_some(id)
}

struct Process {
    handle: OwnedHandle,
    image: OsString,
    born: u64,
}

impl Process {
    fn open(pid: u32, local: u32, adjust: bool) -> Option<Self> {
        if pid <= 4 || pid == std::process::id() { return None; }
        let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | if adjust { PROCESS_SET_INFORMATION } else { 0 };
        let raw = unsafe { OpenProcess(rights, 0, pid) };
        if raw.is_null() { return None; }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut critical = 0;
        if session(pid) != Some(local) || unsafe { IsProcessCritical(raw, &mut critical) } == 0 || critical != 0 { return None; }
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        if unsafe { QueryFullProcessImageNameW(raw, 0, path.as_mut_ptr(), &mut len) } == 0 { return None; }
        let image = OsString::from_wide(&path[..len as usize]);
        let (mut birth, mut end, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        if unsafe { GetProcessTimes(raw, &mut birth, &mut end, &mut kernel, &mut user) } == 0 { return None; }
        let born = (u64::from(birth.dwHighDateTime) << 32) | u64::from(birth.dwLowDateTime);
        (born != 0).then_some(Self { handle, image, born })
    }
}

trait Priority {
    fn alive(&self) -> bool;
    fn class(&self) -> u32;
    fn set(&self, class: u32) -> bool;
}

impl Priority for Process {
    fn alive(&self) -> bool { unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) == WAIT_TIMEOUT } }
    fn class(&self) -> u32 { unsafe { GetPriorityClass(self.handle.as_raw_handle()) } }
    fn set(&self, class: u32) -> bool { unsafe { SetPriorityClass(self.handle.as_raw_handle(), class) != 0 } }
}

struct Lease<T: Priority> {
    process: T,
    owned: bool,
}

impl<T: Priority> Lease<T> {
    fn take(process: T) -> Option<Self> {
        if !process.alive() || process.class() != NORMAL_PRIORITY_CLASS || !process.set(BELOW_NORMAL_PRIORITY_CLASS) {
            return None;
        }
        Some(Self { process, owned: true })
    }

    fn check(&mut self) -> bool {
        if !self.owned || !self.process.alive() { return false; }
        match self.process.class() {
            0 => false,
            BELOW_NORMAL_PRIORITY_CLASS => true,
            _ => { self.owned = false; false } // another owner changed policy
        }
    }

    fn release(&mut self) {
        if self.check() && self.process.set(NORMAL_PRIORITY_CLASS) { self.owned = false; }
    }
}

impl<T: Priority> Drop for Lease<T> {
    fn drop(&mut self) { self.release(); }
}

#[derive(Default)]
struct Windows {
    minimized: HashMap<u32, (isize, String)>,
    blocked: HashSet<u32>,
}

fn owner(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

impl Windows {
    fn read() -> Option<Self> {
        unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> i32 {
            if IsWindowVisible(hwnd) == 0 { return 1; }
            let windows = &mut *(data as *mut Windows);
            let pid = owner(hwnd);
            if pid == 0 { return 0; }
            if IsIconic(hwnd) == 0 { windows.blocked.insert(pid); return 1; }
            let mut class = [0u16; 64];
            let length = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
            if length <= 0 { windows.blocked.insert(pid); return 1; }
            let name = String::from_utf16_lossy(&class[..length as usize]);
            if BROWSERS.iter().any(|browser| browser.2 == name) {
                windows.minimized.insert(pid, (hwnd as isize, name));
            }
            1
        }
        let mut windows = Self::default();
        if unsafe { EnumWindows(Some(visit), &mut windows as *mut _ as LPARAM) } == 0 { return None; }
        let front = owner(unsafe { GetForegroundWindow() });
        if front == 0 { return None; }
        windows.blocked.insert(front);
        Some(windows)
    }
}

#[derive(Clone, Copy)]
struct Entry { parent: u32, browser: Option<usize> }

type Tree = HashMap<u32, Entry>;

fn snapshot() -> Option<Tree> {
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE || raw.is_null() { return None; }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    if unsafe { Process32FirstW(handle.as_raw_handle(), &mut entry) } == 0 { return None; }
    let mut tree = Tree::new();
    loop {
        let name = &entry.szExeFile[..entry.szExeFile.iter().position(|&n| n == 0)?];
        let browser = BROWSERS.iter().position(|b| b.0.len() == name.len() && b.0.bytes().zip(name).all(|(byte, &unit)|
            unit < 128 && byte.eq_ignore_ascii_case(&(unit as u8))));
        tree.insert(entry.th32ProcessID, Entry { parent: entry.th32ParentProcessID, browser });
        if unsafe { Process32NextW(handle.as_raw_handle(), &mut entry) } == 0 {
            return (unsafe { GetLastError() } == ERROR_NO_MORE_FILES).then_some(tree);
        }
    }
}

// Vetoes propagate through *all* descendants, including an audio utility with
// another image. A stale parent PID can only cause a conservative exclusion.
fn exclusions(tree: &Tree, blocked: &mut HashSet<u32>, audio: &[u32]) -> bool {
    if audio.iter().any(|pid| *pid == 0 || !tree.contains_key(pid)) { return false; }
    blocked.extend(audio.iter().copied());
    let mut pending = blocked.iter().copied().collect::<Vec<_>>();
    while let Some(pid) = pending.pop() {
        if let Some(entry) = tree.get(&pid) {
            if entry.parent != 0 && blocked.insert(entry.parent) { pending.push(entry.parent); }
        }
    }
    true
}

#[derive(Default)]
struct Stability(HashMap<u32, (u64, Instant)>);

impl Stability {
    fn stable(&mut self, pid: u32, born: u64, now: Instant) -> bool {
        let since = self.0.entry(pid).or_insert((born, now));
        if since.0 != born { *since = (born, now); }
        now.saturating_duration_since(since.1) >= STABLE
    }
}

fn same_child(parent: (&OsStr, u64), child: (&OsStr, u64), captured: u64) -> bool {
    parent.0.eq_ignore_ascii_case(child.0) && parent.1 < child.1 && child.1 <= captured
}

#[derive(Default)]
pub struct BrowserBudget {
    held: HashMap<u32, Lease<Process>>,
    seen: Stability,
}

impl BrowserBudget {
    // Check cheap window facts before touching an audio endpoint or starting a helper.
    pub(crate) fn has_candidate() -> bool {
        Windows::read().is_some_and(|windows|
            windows.minimized.keys().any(|pid| !windows.blocked.contains(pid)))
    }
    pub fn count(&self) -> usize { self.held.values().filter(|lease| lease.owned).count() }

    pub fn restore(&mut self) {
        self.seen.0.clear();
        self.release_except(&HashSet::new());
    }

    fn release_except(&mut self, keep: &HashSet<u32>) {
        self.held.retain(|pid, lease| {
            if keep.contains(pid) { return true; }
            lease.release();
            lease.owned && lease.process.alive() // retry a transient failure at the next refresh
        });
    }

    pub fn refresh(&mut self, exclude_audio: &[u32]) {
        if self.sample(exclude_audio).is_none() { self.restore(); }
    }

    fn sample(&mut self, audio: &[u32]) -> Option<()> {
        let mut windows = Windows::read()?;
        if windows.minimized.is_empty() { return None; }
        let local = session(std::process::id())?;
        let captured = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() / 100) as u64
            + 116_444_736_000_000_000;
        let tree = snapshot()?;
        if !exclusions(&tree, &mut windows.blocked, audio) { return None; }
        let now = Instant::now();
        let mut observed = HashSet::new();
        let mut keep = HashSet::new();

        for (&pid, (window, class)) in &windows.minimized {
            let Some(browser) = tree.get(&pid).and_then(|entry| entry.browser) else { continue; };
            if windows.blocked.contains(&pid) || class != BROWSERS[browser].2 { continue; }

            // Never lower the owner: a program launched from a browser link must
            // not inherit our policy. An existing priority choice vetoes its tree.
            let Some(root) = Process::open(pid, local, false) else { continue; };
            let hwnd = *window as HWND;
            if !root.alive() || root.class() != NORMAL_PRIORITY_CLASS || root.born > captured || !allowed(&root.image, browser)
                || owner(hwnd) != pid || unsafe { IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) == 0 } { continue; }
            observed.insert(pid);
            if !self.seen.stable(pid, root.born, now) { continue; }

            // Chromium/Firefox don't expose a reliable renderer role without reading
            // arguments. Exclude every different executable and all deeper descendants.
            for (&child, entry) in &tree {
                if entry.parent != pid || entry.browser != Some(browser) || child == pid || windows.blocked.contains(&child)
                    || windows.minimized.contains_key(&child) { continue; }
                let fresh = if self.held.contains_key(&child) { None } else { Process::open(child, local, true) };
                let Some(process) = fresh.as_ref().or_else(|| self.held.get(&child).map(|lease| &lease.process)) else { continue; };
                if !same_child((&root.image, root.born), (&process.image, process.born), captured)
                    || !root.alive() || unsafe { IsIconic(hwnd) == 0 } { continue; }
                self.apply(child, fresh, &mut keep);
            }
        }
        self.seen.0.retain(|pid, _| observed.contains(pid));
        self.release_except(&keep);
        Some(())
    }

    fn apply(&mut self, pid: u32, fresh: Option<Process>, keep: &mut HashSet<u32>) -> bool {
        if let Some(lease) = self.held.get_mut(&pid) {
            let active = lease.check();
            // Don't fight another policy that changed priority during this minimized interval.
            if active || !lease.owned { keep.insert(pid); }
            return active;
        }
        let Some(lease) = fresh.and_then(Lease::take) else { return false; };
        self.held.insert(pid, lease);
        keep.insert(pid);
        true
    }

    /// The crash-guard test may target only another instance of this very test binary.
    #[cfg(test)]
    pub(crate) fn limit_fixture(&mut self, pid: u32) -> bool {
        let Some(process) = session(std::process::id()).and_then(|local| Process::open(pid, local, true)) else { return false; };
        if !std::env::current_exe().is_ok_and(|exe| exe.as_os_str().eq_ignore_ascii_case(&process.image)) { return false; }
        self.apply(pid, Some(process), &mut HashSet::new())
    }
}

impl Drop for BrowserBudget {
    fn drop(&mut self) { self.restore(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io::BufRead, os::windows::process::CommandExt,
        process::{Child, Command, Stdio}, rc::Rc, sync::mpsc, thread};
    use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, GetExitCodeProcess};

    struct Cleanup(Child);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn fixture(name: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--ignored", "--exact", "--nocapture", &format!("background_browser::tests::{name}")])
            .env("ASTER_BROWSER_TEST_CHILD", "1")
            .creation_flags(CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        command
    }

    #[derive(Clone)]
    struct Fake {
        class: Rc<Cell<u32>>,
        alive: Rc<Cell<bool>>,
        writes: Rc<Cell<usize>>,
    }

    impl Fake {
        fn normal() -> Self {
            Self { class: Rc::new(Cell::new(NORMAL_PRIORITY_CLASS)), alive: Rc::new(Cell::new(true)), writes: Rc::new(Cell::new(0)) }
        }
    }

    impl Priority for Fake {
        fn alive(&self) -> bool { self.alive.get() }
        fn class(&self) -> u32 { self.class.get() }
        fn set(&self, class: u32) -> bool {
            self.writes.set(self.writes.get() + 1);
            self.class.set(class);
            true
        }
    }

    #[test]
    fn only_a_normal_live_instance_is_limited_and_restored_once() {
        let fake = Fake::normal();
        let lease = Lease::take(fake.clone()).unwrap();
        assert_eq!(fake.class(), BELOW_NORMAL_PRIORITY_CLASS);
        assert!(Lease::take(fake.clone()).is_none());
        drop(lease);
        assert_eq!(fake.class(), NORMAL_PRIORITY_CLASS);
        assert_eq!(fake.writes.get(), 2);

        let mut lease = Lease::take(fake.clone()).unwrap();
        fake.class.set(NORMAL_PRIORITY_CLASS);
        assert!(!lease.check());
        fake.class.set(BELOW_NORMAL_PRIORITY_CLASS);
        drop(lease);
        assert_eq!(fake.writes.get(), 3);
        fake.class.set(NORMAL_PRIORITY_CLASS);
        let gone = Lease::take(fake.clone()).unwrap();
        fake.alive.set(false);
        drop(gone);
        assert_eq!(fake.writes.get(), 4);
    }

    #[test]
    fn a_visible_descendant_or_audio_excludes_the_whole_tree() {
        let tree = Tree::from([
            (10, Entry { parent: 1, browser: Some(0) }),
            (11, Entry { parent: 10, browser: Some(0) }),
            (12, Entry { parent: 11, browser: None }),
            (20, Entry { parent: 1, browser: Some(0) }),
        ]);
        for (mut blocked, audio) in [(HashSet::from([12]), vec![]), (HashSet::new(), vec![12])] {
            assert!(exclusions(&tree, &mut blocked, &audio));
            assert!(blocked.contains(&10));
            assert!(!blocked.contains(&20));
        }
        assert!(!exclusions(&tree, &mut HashSet::new(), &[99]));
        assert!(!exclusions(&tree, &mut HashSet::new(), &[0]));
    }

    #[test]
    fn thirty_continuous_seconds_reset_on_identity_or_eligibility_change() {
        let mut seen = Stability::default();
        let start = Instant::now();
        assert!(!seen.stable(10, 1, start));
        assert!(!seen.stable(10, 1, start + Duration::from_secs(29)));
        assert!(seen.stable(10, 1, start + STABLE));
        assert!(!seen.stable(10, 2, start + STABLE));
        seen.0.clear();
        assert!(!seen.stable(10, 2, start + STABLE * 3));
    }

    #[test]
    fn reject_lookalikes_webviews_and_stale_parent_ids() {
        for name in [r"C:\Temp\chrome.exe", r"C:\Program Files\Google\Chrome\Application\chrome.exe.bak",
            r"C:\Program Files\Microsoft\EdgeWebView\Application\msedgewebview2.exe"] {
            assert!(!(0..BROWSERS.len()).any(|i| allowed(OsStr::new(name), i)));
        }
        let image = OsStr::new(r"C:\Program Files\Mozilla Firefox\firefox.exe");
        let parent = (image, 10);
        assert!(same_child(parent, (image, 11), 12));
        assert!(!same_child(parent, (image, 9), 12));
        assert!(!same_child(parent, (image, 13), 12));
        assert!(!same_child(parent, (OsStr::new("firefox.exe"), 11), 12));
    }

    #[test]
    #[ignore = "child of owned_process_round_trip"]
    fn fixture_wait() {
        if std::env::var_os("ASTER_BROWSER_TEST_CHILD").is_some() {
            std::thread::sleep(Duration::from_secs(10));
        }
    }

    #[test]
    fn owned_process_round_trip() {
        let child = Cleanup(fixture("fixture_wait").spawn().unwrap());
        let priority = || unsafe { GetPriorityClass(child.0.as_raw_handle()) };
        let mut budget = BrowserBudget::default();
        assert_eq!(priority(), NORMAL_PRIORITY_CLASS);
        assert!(!budget.limit_fixture(std::process::id()));
        assert!(budget.limit_fixture(child.0.id()));
        assert_eq!(priority(), BELOW_NORMAL_PRIORITY_CLASS);
        assert_eq!(budget.count(), 1);
        budget.restore();
        assert_eq!(priority(), NORMAL_PRIORITY_CLASS);
        assert_eq!(budget.count(), 0);
        assert!(budget.limit_fixture(child.0.id()));
        drop(budget);
        assert_eq!(priority(), NORMAL_PRIORITY_CLASS);
    }

    // The test runner owns the target and a disposable parent. Only that parent
    // owns the write end of the pipe into the guard, just as in the actual app.
    #[test]
    #[ignore = "spawned by parent_death_restores_priority"]
    fn fixture_parent() {
        if std::env::var_os("ASTER_BROWSER_TEST_TARGET").is_none() { return; }
        let mut guard = Cleanup(fixture("fixture_guard").stdin(Stdio::piped()).spawn().unwrap());
        println!("\nGUARD={}", guard.0.id());
        // Child::wait closes stdin. Keep the writer alive through the forced exit instead.
        let _writer = guard.0.stdin.take().unwrap();
        let _ = guard.0.wait();
    }

    #[test]
    #[ignore = "spawned by fixture_parent"]
    fn fixture_guard() {
        let Ok(value) = std::env::var("ASTER_BROWSER_TEST_TARGET") else { return; };
        let mut budget = BrowserBudget::default();
        assert!(budget.limit_fixture(value.parse().unwrap()));
        let (writer, lines) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut line = String::new();
            let read = std::io::stdin().read_line(&mut line);
            drop(writer);
            read
        });
        let start = Instant::now();
        crate::game_resources::follow(budget, lines, Duration::from_secs(6));
        assert!(start.elapsed() < Duration::from_secs(5), "expired instead of receiving EOF");
        assert_eq!(reader.join().unwrap().unwrap(), 0);
    }

    #[test]
    fn parent_death_restores_priority() {
        let target = Cleanup(fixture("fixture_wait").spawn().unwrap());
        let class = || unsafe { GetPriorityClass(target.0.as_raw_handle()) };
        assert_eq!(class(), NORMAL_PRIORITY_CLASS);
        let mut parent = Cleanup(fixture("fixture_parent").env("ASTER_BROWSER_TEST_TARGET", target.0.id().to_string())
            .stdout(Stdio::piped()).spawn().unwrap());
        let stdout = parent.0.stdout.take().unwrap();
        let (sender, receiver) = mpsc::channel::<u32>();
        let observer = thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(pid) = line.strip_prefix("GUARD=").and_then(|value| value.parse().ok()) {
                    let _ = sender.send(pid);
                    break;
                }
            }
        });
        let pid = receiver.recv_timeout(Duration::from_secs(3)).unwrap();
        observer.join().unwrap();
        let guard = Process::open(pid, session(std::process::id()).unwrap(), false).unwrap();
        assert!(std::env::current_exe().unwrap().as_os_str().eq_ignore_ascii_case(&guard.image));
        let start = Instant::now();
        while class() == NORMAL_PRIORITY_CLASS && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(class(), BELOW_NORMAL_PRIORITY_CLASS);
        parent.0.kill().unwrap();
        parent.0.wait().unwrap();
        assert_eq!(unsafe { WaitForSingleObject(guard.handle.as_raw_handle(), 3000) }, 0);
        let mut exit = 1;
        assert_ne!(unsafe { GetExitCodeProcess(guard.handle.as_raw_handle(), &mut exit) }, 0);
        assert_eq!(exit, 0);
        assert_eq!(class(), NORMAL_PRIORITY_CLASS);
    }
}
