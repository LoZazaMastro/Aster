//! Aster as this user's Windows shell (Gaming Mode as a console).
//!
//! Windows starts one program after sign-in, the shell: normally Explorer, with the desktop and
//! the taskbar. Registered here, it starts Aster's launcher instead (`aster.exe --shell`), only
//! for the current user. The launcher is small and never shows a window. It:
//! - opens the Windows desktop instead when Esc (or Shift) is held after sign-in;
//! - checks whether Aster's window and input become ready, and opens the desktop if startup stalls;
//! - retries a crash within the sign-in budget, and brings back the desktop on exit;
//! - accepts Ctrl+Alt+Shift+D held to bring back the desktop when Aster is unresponsive.
//!
//! Explorer becomes the desktop only while it is the registered shell, so the registration is
//! lifted for the moment Explorer starts and put back right after: the next sign-in is Aster again.

/// The launcher, started by Windows after sign-in.
pub const LAUNCHER: &str = "--shell";
/// Aster started by the launcher: it is the shell of this session.
pub const FROM_LAUNCHER: &str = "--from-shell";
/// A recovery request for the child that already owns this Aster session.
pub const REQUEST_DESKTOP: &str = "--request-existing-desktop";

fn command_for(exe: &str) -> String { format!("\"{exe}\" {LAUNCHER}") }

/// Whether the registered shell is this copy of Aster (another folder's copy is not ours to touch).
fn is_ours(value: &str, exe: &str) -> bool { value.trim().eq_ignore_ascii_case(&command_for(exe)) }

#[cfg(windows)]
mod guard;
#[cfg(windows)]
mod supervisor;

#[cfg(windows)]
mod native {
    use super::*;
    use super::guard::{Child, Do, Guard, Ledger, Seen, Signals, Why, LIMITS};
    use super::supervisor::{OnlyLauncher, RecoveryChord, Started, process_creation_time, watchable};
    use std::{fs::{self, OpenOptions}, io::Write, path::{Path, PathBuf}, sync::Mutex, time::{Duration, Instant, UNIX_EPOCH}};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetSystemMetrics, SM_SHUTTINGDOWN};
    use winreg::{enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE}, RegKey};

    const KEY: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
    const VALUE: &str = "Shell";
    const DESKTOP_OPEN_FAILED: &str = "The Windows desktop did not open";
    static REGISTRATION: Mutex<Option<ExplorerStart<std::process::Child>>> = Mutex::new(None);

    enum ExplorerStart<P> {
        Running { child: P, started: Instant },
        WaitingForDelegate(Instant),
    }

    impl<P> ExplorerStart<P> {
        fn still_opening(entry: &mut Option<Self>, now: Instant, exited: impl FnOnce(&mut P) -> bool) -> bool {
            match entry {
                Some(Self::Running { child, started }) => {
                    if exited(child) {
                        // An Explorer bootstrap process can hand off the desktop to another process.
                        let until = (*started + Duration::from_secs(30)).max(now + Duration::from_secs(3));
                        *entry = Some(Self::WaitingForDelegate(until));
                    }
                    true
                }
                Some(Self::WaitingForDelegate(until)) if now < *until => true,
                _ => { *entry = None; false }
            }
        }
    }

    pub(super) fn clear_desktop_request() {
        *REGISTRATION.lock().unwrap_or_else(|error| error.into_inner()) = None;
        discard_candidate();
    }

    fn explorer_still_opening(request: &mut Option<ExplorerStart<std::process::Child>>) -> bool {
        ExplorerStart::still_opening(request, Instant::now(), |child| {
            child.try_wait().is_ok_and(|status| status.is_some())
        })
    }

    fn wait_for_desktop(
        request: &mut Option<ExplorerStart<std::process::Child>>,
        should_stop: &impl Fn() -> bool,
        deadline: Instant,
    ) -> Result<bool, String> {
        loop {
            if should_stop() { return Ok(false); }
            if desktop_open() { return Ok(true); }
            if !explorer_still_opening(request) || Instant::now() >= deadline {
                return Err(DESKTOP_OPEN_FAILED.into());
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    fn finish_open_desktop(
        request: &mut Option<ExplorerStart<std::process::Child>>,
        should_stop: &impl Fn() -> bool,
        for_package: bool,
    ) -> Result<bool, String> {
        let ready = super::live::wait_for_taskbar(should_stop);
        if should_stop() { return Ok(false); }
        if !desktop_open() { return Err(DESKTOP_OPEN_FAILED.into()); }
        *request = None;
        if for_package && !ready { return Err("The Windows shell for the game did not respond".into()); }
        Ok(true)
    }

    fn confirm_late_desktop(should_stop: impl Fn() -> bool) -> bool {
        let mut request = REGISTRATION.lock().unwrap_or_else(|error| error.into_inner());
        if request.is_some() && desktop_open() && !should_stop() {
            let _ = finish_open_desktop(&mut request, &should_stop, false);
        }
        desktop_open()
    }

    fn persist_desktop_marker(path: PathBuf) -> Option<PathBuf> {
        let file = OpenOptions::new().create_new(true).write(true).open(&path).ok()?;
        if file.sync_all().is_ok() { return Some(path); }
        drop(file);
        let _ = fs::remove_file(path);
        None
    }

    fn exe() -> Option<String> { Some(std::env::current_exe().ok()?.to_str()?.to_owned()) }

    fn registered_value() -> std::io::Result<Option<String>> {
        let value = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(KEY, KEY_READ)
            .and_then(|key| key.get_value::<String, _>(VALUE));
        match value {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn write(value: Option<&str>) -> Result<(), String> {
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey_with_flags(KEY, KEY_READ | KEY_SET_VALUE).map_err(|error| error.to_string())?;
        match value {
            Some(value) => key.set_value(VALUE, &value).map_err(|error| error.to_string()),
            None => match key.delete_value(VALUE) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
                _ => Ok(()),
            },
        }
    }

    pub fn registered() -> Result<bool, String> {
        let unavailable = || "Could not read the mode configured for Windows sign-in".to_owned();
        let exe = exe().ok_or_else(unavailable)?;
        let current = registered_value().map_err(|_| unavailable())?;
        Ok(current.as_deref().is_some_and(|value| is_ours(value, &exe)))
    }

    /// Registers this copy of Aster as the shell, or gives the PC back to Windows' own. A shell
    /// set by another program is left alone.
    pub fn register(enabled: bool) -> Result<(), String> {
        let _registration = REGISTRATION.lock().unwrap_or_else(|error| error.into_inner());
        let exe = exe().ok_or("Aster's program path is unavailable")?;
        let current = registered_value().map_err(|error| error.to_string())?;
        if enabled {
            if current.as_deref().is_some_and(|value| !is_ours(value, &exe)) && current.as_deref() != Some("explorer.exe") {
                return Err("Another program is set as this account's Windows shell".into());
            }
            write(Some(&command_for(&exe)))?;
            startup_ledger().healthy();
            Ok(())
        } else if current.as_deref().is_some_and(|value| is_ours(value, &exe)) {
            write(None)
        } else { Ok(()) }
    }

    pub fn desktop_open() -> bool { !unsafe { GetShellWindow() }.is_null() }

    /// Opens the Windows desktop for this session; the next sign-in still starts Aster.
    pub fn open_desktop() -> Result<(), String> {
        open_desktop_in_session(shutting_down, None).and_then(|opened| {
            if opened { Ok(()) } else { Err("Windows is ending this session".into()) }
        })
    }

    // Only the exact Explorer started for a package can coexist with Gaming Mode.
    // Once its clients are gone it can be asked to retire. Never adopt a replacement.
    type Identity = (u32, u64);

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum GameDesktop {
        AwaitingShell(Identity),
        Verified(Identity),
    }

    static GAME_DESKTOP: Mutex<Option<GameDesktop>> = Mutex::new(None);

    // The failed game launch drops its ticket immediately after the timeout. Check it
    // while still holding the opening request. A delegate never inherits the child's proof.
    fn late_candidate<P>(request: &Option<ExplorerStart<P>>, child: Option<Identity>, current: bool,
        now: Instant, deadline: Instant) -> Option<GameDesktop> {
        if now < deadline || !current || !matches!(request, Some(ExplorerStart::Running { .. })) { return None; }
        child.filter(|&(pid, born)| pid != 0 && born != 0).map(GameDesktop::AwaitingShell)
    }

    fn discard_candidate() {
        let mut entry = GAME_DESKTOP.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*entry, Some(GameDesktop::AwaitingShell(_))) { *entry = None; }
    }

    fn confirm_candidate(entry: &mut Option<GameDesktop>, actual: Option<Identity>) -> bool {
        let Some(GameDesktop::AwaitingShell(expected)) = *entry else { return false };
        *entry = (actual == Some(expected)).then_some(GameDesktop::Verified(expected));
        entry.is_some()
    }

    pub(crate) fn forget_game_desktop() {
        *GAME_DESKTOP.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub(super) fn verified_desktop() -> Option<Identity> {
        match *GAME_DESKTOP.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(GameDesktop::Verified(identity)) => Some(identity),
            _ => None,
        }
    }

    pub(crate) fn game_desktop(check_birth: bool) -> bool {
        let mut entry = GAME_DESKTOP.lock().unwrap_or_else(|e| e.into_inner());
        let Some(owner) = *entry else { return false; };
        let GameDesktop::Verified((pid, born)) = owner else {
            // The first check can run before a timed-out child has created its shell.
            // Once a shell exists, missing or different identity still revokes the proof.
            if !desktop_open() { return false; }
            // Even the fast path must check the shell HWND, session, image, PID and
            // creation time before accepting a late Explorer for the first time.
            if !confirm_candidate(&mut entry, super::live::desktop_identity()) { return false; }
            drop(entry);
            crate::log::info("shell: verified late Explorer for a packaged game");
            return true;
        };
        drop(entry);
        let mut current = 0;
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(GetShellWindow(), &mut current); }
        current == pid && (!check_birth || crate::launch_curtain::live_process_creation(current) == Some(born))
    }

    pub(crate) fn open_game_desktop(ticket: crate::launcher::PackageRequest) -> Result<(), String> {
        if open_desktop_in_session(shutting_down, Some(ticket))? { Ok(()) } else { Err(DESKTOP_OPEN_FAILED.into()) }
    }

    fn shutting_down() -> bool { unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 } }

    /// False means the sign-in launcher stopped recovery because Windows is ending its session.
    fn open_desktop_in_session(should_stop: impl Fn() -> bool, package: Option<crate::launcher::PackageRequest>) -> Result<bool, String> {
        if should_stop() { return Ok(false); }
        let mut request = REGISTRATION.lock().unwrap_or_else(|error| error.into_inner());
        let superseded = || package.is_some_and(|ticket| !ticket.current());
        if should_stop() || superseded() { return Ok(false); }
        if package.is_none() { discard_candidate(); }
        if desktop_open() {
            return if request.is_some() { finish_open_desktop(&mut request, &should_stop, package.is_some()) } else { Ok(true) };
        }
        let mut joined_until = None;
        if explorer_still_opening(&mut request) {
            let deadline = Instant::now() + Duration::from_secs(25);
            let opened = wait_for_desktop(&mut request, &should_stop, deadline);
            if matches!(opened, Ok(true)) { return finish_open_desktop(&mut request, &should_stop, package.is_some()); }
            if opened.is_ok() || request.is_some() || Instant::now() >= deadline { return opened; }
            joined_until = Some(deadline);
        }
        let explorer = super::live::explorer_path()?;
        super::live::settle_lingering_explorer(|| should_stop() || superseded());
        let ours = registered_value().ok().flatten().filter(|value| exe().is_some_and(|exe| is_ours(value, &exe)));
        if should_stop() || superseded() { return Ok(false); }
        let pending = if ours.is_some() && launched_as_shell() {
            // The supervisor can complete this handoff if Aster exits after removing the value.
            let marker = process_creation_time(unsafe { GetCurrentProcess() })
                .and_then(|created| handoff_marker((std::process::id(), created)))
                .and_then(persist_desktop_marker);
            let Some(marker) = marker else {
                crate::log::warn("mode: desktop recovery marker unavailable");
                return Err(DESKTOP_OPEN_FAILED.into());
            };
            Some(marker)
        } else { None };
        if ours.is_some() {
            if let Err(error) = write(None) {
                if let Some(path) = pending { let _ = fs::remove_file(path); }
                return Err(error);
            }
        }
        let opened = if should_stop() {
            // Fall through to restore the registration if shutdown began just after lifting it.
            Ok(false)
        } else if desktop_open() {
            // The desktop could have appeared while the old Explorer was settling.
            Ok(true)
        } else if superseded() {
            // Still restore the shell registration below if another launch replaced this one.
            Ok(false)
        } else {
            std::process::Command::new(explorer).spawn().map_err(|error| error.to_string()).and_then(|child| {
                use std::os::windows::io::AsRawHandle;
                discard_candidate();
                let origin = package.and_then(|_| process_creation_time(child.as_raw_handle()).map(|born| (child.id(), born)));
                *request = Some(ExplorerStart::Running { child, started: Instant::now() });
                let deadline = joined_until.unwrap_or_else(|| Instant::now() + Duration::from_secs(25));
                let result = wait_for_desktop(&mut request, &should_stop, deadline);
                if matches!(result, Ok(true)) {
                    if let Some(expected) = origin {
                        if super::live::desktop_identity() == Some(expected) {
                            *GAME_DESKTOP.lock().unwrap_or_else(|e| e.into_inner()) = Some(GameDesktop::Verified(expected));
                            crate::log::info("shell: keeping Gaming Mode for the Explorer instance started for a package");
                        }
                    }
                } else if result.is_err() && !should_stop() {
                    let current = package.is_some_and(crate::launcher::PackageRequest::current);
                    if let Some(candidate) = late_candidate(&request, origin, current, Instant::now(), deadline) {
                        *GAME_DESKTOP.lock().unwrap_or_else(|e| e.into_inner()) = Some(candidate);
                    }
                }
                result
            })
        };
        // Explorer has read who the shell is by now (or never started): register Aster again.
        // A change from another process takes precedence over the registration we lifted.
        if let Some(value) = ours {
            match registered_value().map_err(|error| error.to_string())? {
                None => write(Some(&value))?,
                Some(_) => {}
            }
        }
        if let Some(path) = pending { let _ = fs::remove_file(path); }
        // Aster leaves the screen once the desktop can be used (E78).
        if matches!(opened, Ok(true)) { return finish_open_desktop(&mut request, &should_stop, package.is_some()); }
        opened
    }

    #[cfg(test)]
    mod late_game_tests {
        use super::*;

        #[test]
        fn only_the_current_child_can_survive_a_timeout_as_a_candidate() {
            let started = Instant::now();
            let deadline = started + Duration::from_secs(25);
            let request = Some(ExplorerStart::Running { child: (), started });
            let child = Some((21, 4321));
            assert_eq!(late_candidate(&request, child, true, deadline, deadline), Some(GameDesktop::AwaitingShell((21, 4321))));
            assert_eq!(late_candidate(&request, child, false, deadline, deadline), None);
            assert_eq!(late_candidate(&request, child, true, deadline - Duration::from_millis(1), deadline), None);
            for missing in [None, Some((0, 4321)), Some((21, 0))] {
                assert_eq!(late_candidate(&request, missing, true, deadline, deadline), None);
            }
            let delegated = Some(ExplorerStart::<()>::WaitingForDelegate(deadline + Duration::from_secs(5)));
            assert_eq!(late_candidate(&delegated, child, true, deadline, deadline), None);
        }

        #[test]
        fn late_shell_requires_both_pid_and_birth_and_cannot_reclaim_a_replaced_desktop() {
            let child = (21, 4321);
            let expected = Some(GameDesktop::AwaitingShell(child));
            for external in [None, Some((21, 5678)), Some((33, 4321))] {
                let mut entry = expected;
                assert!(!confirm_candidate(&mut entry, external));
                assert_eq!(entry, None);
                assert!(!confirm_candidate(&mut entry, Some(child)));
            }
            let mut entry = expected;
            assert!(confirm_candidate(&mut entry, Some(child)));
            assert_eq!(entry, Some(GameDesktop::Verified(child)));
        }
    }

    fn held(key: i32) -> bool {
        let state = unsafe { GetAsyncKeyState(key) };
        state < 0
    }

    /// Esc (or Shift) held after signing in: Windows starts as usual. The keys are read for a
    /// moment, as the launcher starts while the sign-in screen is still leaving.
    fn emergency() -> bool {
        let until = Instant::now() + Duration::from_millis(900);
        loop {
            if held(0x1B) || held(0x10) { return true; }
            if Instant::now() >= until { return false; }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn rest() -> ! {
        // Windows may start the shell again when its process ends: stay, doing nothing.
        loop { std::thread::sleep(Duration::from_secs(3600)); }
    }

    fn local_data() -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|root| root.is_absolute())
            .map(|root| root.join(crate::paths::ROOT_NAME))
    }

    fn startup_ledger() -> Ledger {
        local_data().map(|root| root.join("Data")).filter(|dir| fs::create_dir_all(dir).is_ok())
            .map_or_else(Ledger::unavailable, |dir| Ledger::at(dir.join("shell-startup-state")))
    }

    fn handoff_marker((pid, created): (u32, u64)) -> Option<PathBuf> {
        Some(local_data()?.join("Data").join(format!("shell-desktop-{pid}-{created}.pending")))
    }

    fn build_identity(exe: &str) -> String {
        fs::metadata(exe).ok().map_or_else(|| "unknown".into(), |entry| {
            let installed_at = entry.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |time| time.as_nanos());
            format!("{}-{installed_at}", entry.len())
        })
    }

    struct LauncherTrace {
        started: Instant,
        path: Option<PathBuf>,
    }

    impl LauncherTrace {
        fn new() -> Self {
            let started = Instant::now();
            // The headless launcher runs before either the app paths or the normal logger are initialized.
            let path = local_data().and_then(|root| {
                    let logs = root.join("Logs");
                    fs::create_dir_all(&logs).ok()?;
                    Some(logs.join("aster.log"))
                });
            Self { started, path }
        }

        fn mark(&self, phase: &'static str) {
            let Some(path) = &self.path else { return };
            if let Ok(mut log) = OpenOptions::new().create(true).append(true).open(path) {
                let timestamp = crate::model::now();
                let elapsed = self.started.elapsed().as_millis();
                let line = format!("{timestamp} INFO  startup shell-launcher {phase} elapsed_ms={elapsed}\n");
                let _ = log.write_all(line.as_bytes());
            }
        }
    }

    fn recover_desktop(trace: &LauncherTrace) {
        match open_desktop_in_session(shutting_down, None) {
            Ok(true) => {
                trace.mark("desktop-window-seen");
                if crate::console_logon::lock_if_marker_present() {
                    trace.mark("workstation-locked");
                }
            }
            Ok(false) => trace.mark("shutdown-recovery-skipped"),
            Err(_) => trace.mark("desktop-recovery-failed"),
        }
    }

    fn finish_interrupted_handoff(marker: Option<&Path>, exe: &str, trace: &LauncherTrace) {
        let Some(marker) = marker.filter(|path| path.is_file()) else { return };
        let _registration = REGISTRATION.lock().unwrap_or_else(|error| error.into_inner());
        match registered_value() {
            Ok(None) if write(Some(&command_for(exe))).is_ok() => trace.mark("desktop-registration-restored"),
            Ok(Some(_)) => {}
            _ => { trace.mark("desktop-registration-restore-failed"); return; }
        }
        let _ = fs::remove_file(marker);
    }

    fn supervise(exe: &str, trace: &LauncherTrace) {
        let mut guard = Guard::new(LIMITS, startup_ledger(), &build_identity(exe), emergency(), true);
        let mut hotkey = None;
        let mut keyboard_desktop = None;
        let mut child: Option<Started> = None;
        let mut last_exit = None;
        let mut observed = Signals::default();
        let mut deferred = None;
        let mut handoff = None;
        let mut handoff_since: Option<Instant> = None;
        let mut await_existing_explorer = None;
        loop {
            let mut state = match child.as_ref() {
                Some(child) => child.state(),
                None => last_exit.map_or(Child::None, |clean| Child::Exited { clean }),
            };
            let signals = child.as_ref().map(Started::signals).unwrap_or_default();
            if signals.window && !observed.window { trace.mark("aster-window-seen"); }
            if signals.ui && !observed.ui { trace.mark("aster-ui-usable"); }
            observed = signals;
            if let Child::Exited { clean } = state {
                if child.take().is_some() {
                    crate::native_cursor::restore_system_pointer();
                    trace.mark(if clean { "aster-exit-clean" } else { "aster-exit-error" });
                    if handoff.as_deref().is_some_and(Path::is_file) && matches!(registered_value(), Ok(None)) {
                        // Explorer is already starting, or must be started by this launcher.
                        // Finish the handoff instead of restarting Aster over the pending desktop.
                        state = Child::Exited { clean: true };
                        await_existing_explorer = Some(Instant::now() + Duration::from_secs(30));
                    }
                    last_exit = Some(matches!(state, Child::Exited { clean: true }));
                }
            }
            let mut desktop = desktop_open();
            let ending = shutting_down();
            if desktop && child.is_none() {
                finish_interrupted_handoff(handoff.as_deref(), exe, trace);
                desktop = confirm_late_desktop(shutting_down);
            }
            if keyboard_desktop != Some(desktop) {
                keyboard_desktop = Some(desktop);
                hotkey = if desktop { None } else { RecoveryChord::register() };
                if !desktop && hotkey.is_none() { trace.mark("recovery-key-registration-failed"); }
            }
            if !desktop && !ending && await_existing_explorer.is_some_and(|deadline| Instant::now() < deadline) {
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
            let handoff_marker_live = (guard.starting() || guard.asking_for_desktop() || deferred == Some(Do::EndAster))
                && handoff.as_deref().is_some_and(Path::is_file);
            if handoff_marker_live { handoff_since.get_or_insert_with(Instant::now); }
            else { handoff_since = None; }
            let desktop_handoff = handoff_since.is_some_and(|since| since.elapsed() < LIMITS.handoff);
            let (chord, chord_confirmed) = hotkey.as_mut().map(|hotkey| hotkey.sample(!ending)).unwrap_or_default();
            let seen = Seen {
                now: trace.started.elapsed(),
                child: state,
                signals,
                desktop_open: desktop,
                desktop_handoff,
                chord,
                chord_confirmed,
                watchable: !ending && guard.starting() && watchable(child.as_ref().and_then(Started::pid)),
                ending,
            };
            let next = if ending { guard.step(&seen) } else {
                deferred.take().filter(|action| match action {
                    Do::AskDesktop | Do::EndAster => child.is_some() && !desktop,
                    _ => true,
                }).unwrap_or_else(|| guard.step(&seen))
            };
            if !ending && shutting_down() {
                if next != Do::Wait { deferred = Some(next); }
                guard.step(&Seen { ending: true, ..seen });
            } else if !ending {
                match next {
                    Do::Wait => {}
                    Do::Rest => return,
                    Do::Exit => return,
                    Do::Start if !desktop && child.is_none() => {
                        guard.dispatched(next, trace.started.elapsed());
                        trace.mark("aster-start-requested");
                        finish_interrupted_handoff(handoff.as_deref(), exe, trace);
                        match Started::start(Path::new(exe), &["--gaming-mode", FROM_LAUNCHER]) {
                            Ok(started) => {
                                handoff = started.identity().and_then(handoff_marker);
                                child = Some(started);
                                last_exit = None;
                                await_existing_explorer = None;
                                trace.mark("aster-started");
                            }
                            Err(_) => { last_exit = Some(false); trace.mark("aster-start-failed"); }
                        }
                    }
                    Do::AskDesktop if !desktop && child.is_some() => {
                        guard.dispatched(next, trace.started.elapsed());
                        trace.mark("desktop-requested-from-aster");
                        if let Some(pid) = child.as_ref().and_then(Started::pid) {
                            if std::process::Command::new(exe).args([REQUEST_DESKTOP, &pid.to_string()]).spawn().is_err() {
                                trace.mark("aster-desktop-request-failed");
                            }
                        }
                    }
                    Do::EndAster if !desktop => {
                        if handoff.as_deref().is_some_and(Path::is_file)
                            && handoff_since.get_or_insert_with(Instant::now).elapsed() < LIMITS.handoff {
                            deferred = Some(next);
                        } else {
                            guard.dispatched(next, trace.started.elapsed());
                            trace.mark("aster-recovery-close-requested");
                            if !child.as_ref().is_some_and(Started::end) { trace.mark("aster-recovery-close-failed"); }
                        }
                    }
                    Do::OpenDesktop(why) => {
                        guard.dispatched(next, trace.started.elapsed());
                        trace.mark(match why {
                            Why::Emergency => "emergency-desktop-requested",
                            Why::RepeatedFailures => "desktop-after-repeated-failures",
                            Why::Closed => "desktop-after-exit",
                            Why::Crashed => "desktop-after-crash",
                            Why::Stalled => "desktop-after-startup-stall",
                            Why::Black => "desktop-after-ui-timeout",
                            Why::Chord => "desktop-after-recovery-key",
                        });
                        recover_desktop(trace);
                        if child.is_none() { finish_interrupted_handoff(handoff.as_deref(), exe, trace); }
                    }
                    Do::Start | Do::AskDesktop | Do::EndAster => {}
                }
            } else if child.is_none() {
                finish_interrupted_handoff(handoff.as_deref(), exe, trace);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    pub fn launcher() -> ! {
        let trace = LauncherTrace::new();
        trace.mark("entered");
        let _claim = match OnlyLauncher::claim() {
            Ok(Some(claim)) => claim,
            Ok(None) => { trace.mark("launcher-already-running"); std::process::exit(0); }
            Err(_) => { trace.mark("launcher-claim-failed"); recover_desktop(&trace); rest(); }
        };
        let Some(exe) = exe() else {
            trace.mark("aster-path-unavailable");
            recover_desktop(&trace);
            rest();
        };
        if std::panic::catch_unwind(|| supervise(&exe, &trace)).is_err() {
            trace.mark("launcher-panicked");
            recover_desktop(&trace);
        }
        rest()
    }
}

#[cfg(windows)]
pub use native::{desktop_open, launcher, open_desktop};
#[cfg(windows)]
pub(crate) use native::{game_desktop, forget_game_desktop, open_game_desktop};
#[cfg(windows)]
pub(crate) use live::retire_game_desktop;

#[cfg(windows)]
mod live;
#[cfg(windows)]
pub use live::{hand_over_desktop, recover_desktop_on_exit, release_desktop_recovery, take_over_desktop, uses_live_shell};

/// Whether Windows started this Aster through the sign-in launcher.
pub fn launched_as_shell() -> bool {
    static SHELL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SHELL.get_or_init(|| std::env::args().any(|arg| arg == FROM_LAUNCHER))
}

/// Whether Aster owns the desktop, through Windows sign-in or a live handoff.
pub fn is_shell() -> bool {
    #[cfg(windows)]
    if uses_live_shell() { return true; }
    launched_as_shell()
}

/// Whether the PC starts as a console: Aster instead of the Windows desktop.
#[tauri::command]
pub fn shell_mode_status() -> Result<bool, String> {
    #[cfg(windows)] { native::registered() }
    #[cfg(not(windows))] { Ok(false) }
}

#[tauri::command]
pub fn shell_mode_set(enabled: bool) -> Result<bool, String> {
    #[cfg(windows)]
    {
        native::register(enabled)?;
        crate::log::info(if enabled { "shell: Aster registered as this account's shell" } else { "shell: Windows shell restored for this account" });
        native::registered()
    }
    #[cfg(not(windows))]
    { let _ = enabled; Ok(false) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_copy_of_aster_is_recognised_as_registered() {
        let exe = r"C:\Program Files\Aster\aster.exe";
        assert_eq!(command_for(exe), r#""C:\Program Files\Aster\aster.exe" --shell"#);
        assert!(is_ours(r#""c:\program files\aster\ASTER.exe" --shell"#, exe));
        assert!(!is_ours("explorer.exe", exe));
        assert!(!is_ours(r#""D:\Other\aster.exe" --shell"#, exe));
    }
}
