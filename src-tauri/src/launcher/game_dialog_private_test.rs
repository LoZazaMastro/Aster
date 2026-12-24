//! Windows-only integration test, run alone on an explicit private desktop.

use super::GAME_AUDIO_PROCESSES;
use crate::{
    audio_devices::GameProcess, game_dialog::interactive, launch_curtain::live_process_creation,
};
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    ptr::{null, null_mut},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::{
        StationsAndDesktops::{
            CloseDesktop, GetThreadDesktop, GetUserObjectInformationW, OpenInputDesktop,
            DESKTOP_READOBJECTS, HDESK, UOI_NAME,
        },
        Threading::{GetCurrentThreadId, CREATE_NO_WINDOW},
    },
    UI::{
        Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled},
        WindowsAndMessaging::*,
    },
};

const TEST: &str =
    "launcher::game_dialog_private_test::folder_picker_and_nested_question_follow_the_game_claim";
const CHILD: &str = "ASTER_QA_PRIVATE_PICKER_CHILD";
const GAME: &str = "custom:private-picker-fixture";
const OTHER: &str = "custom:private-picker-ambiguous";
const MARK: &str = "ASTER_PRIVATE_PICKER ";
const WAIT: Duration = Duration::from_secs(8);

fn desktop_name(desk: HDESK) -> String {
    let mut name = [0u16; 128];
    let mut used = 0;
    assert!(!desk.is_null());
    assert_ne!(
        unsafe {
            GetUserObjectInformationW(
                desk,
                UOI_NAME,
                name.as_mut_ptr().cast(),
                std::mem::size_of_val(&name) as u32,
                &mut used,
            )
        },
        0
    );
    String::from_utf16(&name[..name.iter().position(|&n| n == 0).unwrap()]).unwrap()
}

fn private_desktop() -> String {
    let own = desktop_name(unsafe { GetThreadDesktop(GetCurrentThreadId()) });
    assert!(own.starts_with("AsterDashboardTest-"));
    let input = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
    let active = desktop_name(input);
    assert_ne!(unsafe { CloseDesktop(input) }, 0);
    assert_ne!(own, active);
    own
}

// A real dialog-manager window with no menu, default class and an empty caption.
// The additional controls simulate a picker without ever opening the shell or a file.
#[repr(C, align(4))]
struct Template {
    header: DLGTEMPLATE,
    menu_class_title: [u16; 3],
}

fn dialog(owner: HWND, picker: bool) -> HWND {
    let template = Template {
        header: DLGTEMPLATE {
            style: WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME as u32,
            x: 20,
            y: 20,
            cx: 210,
            cy: 140,
            ..Default::default()
        },
        menu_class_title: [0; 3],
    };
    unsafe {
        let hwnd = CreateDialogIndirectParamW(null_mut(), &template.header, owner, None, 0);
        assert!(!hwnd.is_null());
        let mut class = [0; 16];
        let count = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        assert_eq!(String::from_utf16_lossy(&class[..count as usize]), "#32770");
        assert_eq!(GetWindow(hwnd, GW_OWNER), owner);
        let add = |class, text, id: i32, y, height| {
            assert!(!CreateWindowExW(
                0,
                class,
                text,
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                10,
                y,
                170,
                height,
                hwnd,
                id as usize as HMENU,
                null_mut(),
                null()
            )
            .is_null());
        };
        if picker {
            add(windows_sys::w!("ListBox"), windows_sys::w!(""), 101, 5, 58);
            add(
                windows_sys::w!("Edit"),
                windows_sys::w!("Test folder"),
                102,
                65,
                20,
            );
        }
        add(
            windows_sys::w!("Button"),
            windows_sys::w!("OK"),
            IDOK,
            90,
            22,
        );
        add(
            windows_sys::w!("Button"),
            windows_sys::w!("Cancel"),
            IDCANCEL,
            115,
            22,
        );
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        hwnd
    }
}

fn checkpoint(owner: HWND, picker: HWND, nested: HWND) {
    println!(
        "{MARK}{} {} {}",
        owner as usize, picker as usize, nested as usize
    );
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "next");
}

fn fixture() {
    unsafe {
        let owner = CreateWindowExW(
            0,
            windows_sys::w!("Static"),
            windows_sys::w!("QA renderer"),
            WS_OVERLAPPEDWINDOW,
            10,
            10,
            640,
            480,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!owner.is_null());
        ShowWindow(owner, SW_SHOWNOACTIVATE);
        let picker = dialog(owner, true);
        checkpoint(owner, picker, null_mut()); // Modeless, owner still interactive.
        EnableWindow(owner, 0);
        checkpoint(owner, picker, null_mut());
        EnableWindow(picker, 0);
        let nested = dialog(picker, false);
        checkpoint(owner, picker, nested);
        EnableWindow(picker, 1);
        assert_ne!(DestroyWindow(nested), 0);
        checkpoint(owner, picker, null_mut());
        EnableWindow(owner, 1);
        assert_ne!(DestroyWindow(picker), 0);
        checkpoint(owner, null_mut(), null_mut());
        assert_ne!(DestroyWindow(owner), 0);
    }
}

struct Target {
    child: Child,
    messages: mpsc::Receiver<String>,
}
impl Drop for Target {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
impl Target {
    fn start(desktop: &str) -> Self {
        Self::start_case(desktop, TEST)
    }
    fn start_case(desktop: &str, test: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                test,
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, desktop)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, messages) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some((_, data)) = line.split_once(MARK) {
                    if send.send(data.to_owned()).is_err() {
                        break;
                    }
                }
            }
        });
        Self { child, messages }
    }
    fn handles(&self) -> [HWND; 3] {
        let text = self
            .messages
            .recv_timeout(WAIT)
            .expect("fixture did not reach checkpoint");
        let handles: Vec<_> = text
            .split_ascii_whitespace()
            .map(|s| s.parse::<usize>().unwrap() as HWND)
            .collect();
        for &window in &handles {
            if window.is_null() {
                continue;
            }
            let mut pid = 0;
            assert_ne!(unsafe { GetWindowThreadProcessId(window, &mut pid) }, 0);
            assert_eq!(pid, self.child.id());
        }
        handles.try_into().unwrap()
    }
    fn next(&mut self) {
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(b"next\n")
            .unwrap();
    }
    fn finish(&mut self) {
        self.next();
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(start.elapsed() < WAIT);
            thread::sleep(Duration::from_millis(10));
        }
    }
}

struct Claims;
impl Drop for Claims {
    fn drop(&mut self) {
        let mut games = GAME_AUDIO_PROCESSES
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        games.remove(GAME);
        games.remove(OTHER);
    }
}

#[test]
#[ignore = "private AsterDashboardTest desktop, standalone --exact only"]
fn folder_picker_and_nested_question_follow_the_game_claim() {
    let desktop = private_desktop();
    if let Ok(expected) = std::env::var(CHILD) {
        assert_eq!(expected, desktop);
        fixture();
        return;
    }
    let mut target = Target::start(&desktop);
    let [owner, picker, _] = target.handles();
    let pid = target.child.id();
    let process = GameProcess {
        pid,
        created: live_process_creation(pid).unwrap(),
    };
    assert!(
        GAME_AUDIO_PROCESSES.lock().unwrap().is_empty(),
        "run this test alone"
    );
    let _claims = Claims;
    let claim = |id: &str, proc: GameProcess| {
        GAME_AUDIO_PROCESSES
            .lock()
            .unwrap()
            .insert(id.to_owned(), vec![proc]);
    };
    claim(GAME, process);
    assert_ne!(unsafe { IsWindowEnabled(owner) }, 0);
    assert!(
        interactive(picker).is_none(),
        "enabled owner is not a modal relationship"
    );
    target.next();
    assert_eq!(target.handles(), [owner, picker, null_mut()]);
    assert_eq!(unsafe { IsWindowEnabled(owner) }, 0);
    assert!(interactive(owner).is_none());
    claim(
        GAME,
        GameProcess {
            created: process.created.wrapping_add(1),
            ..process
        },
    );
    assert!(interactive(picker).is_none(), "stale PID claim");
    claim(GAME, process);
    claim(OTHER, process);
    assert!(interactive(picker).is_none(), "ambiguous PID claim");
    GAME_AUDIO_PROCESSES.lock().unwrap().remove(OTHER);
    let first = interactive(picker).expect("owned folder picker");
    assert_eq!(
        (first.owner(), first.handle(), first.pid()),
        (owner, picker, pid)
    );

    // Same image and controls, but outside the launch. This must remain untouched.
    let mut foreign = Target::start(&desktop);
    foreign.handles();
    foreign.next();
    let [unclaimed, other_picker, _] = foreign.handles();
    assert_eq!(unsafe { IsWindowEnabled(unclaimed) }, 0);
    assert!(interactive(other_picker).is_none());

    target.next();
    let [same_owner, same_picker, inner] = target.handles();
    assert_eq!((same_owner, same_picker), (owner, picker));
    assert!(!inner.is_null());
    assert!(interactive(picker).is_none() && !first.is_current());
    let nested = interactive(inner).expect("question owned by the disabled picker");
    assert_eq!(
        (nested.owner(), nested.handle(), nested.pid()),
        (owner, inner, pid)
    );
    target.next();
    assert_eq!(target.handles(), [owner, picker, null_mut()]);
    assert!(interactive(inner).is_none() && !nested.is_current());
    let restored = interactive(picker).expect("return from the nested question");
    assert_eq!((restored.owner(), restored.handle()), (owner, picker));
    target.next();
    assert_eq!(target.handles(), [owner, null_mut(), null_mut()]);
    assert_ne!(unsafe { IsWindowEnabled(owner) }, 0);
    assert!(interactive(picker).is_none() && !restored.is_current());
    assert!(interactive(owner).is_none());
    target.finish();

    for _ in 0..3 {
        foreign.next();
        let [_, outer, inner] = foreign.handles();
        assert!(interactive(outer).is_none() && interactive(inner).is_none());
    }
    foreign.finish();
}

const SERIES: &str =
    "launcher::game_dialog_private_test::replacement_picker_and_successive_confirmations_rearm";
const HELPER: &str =
    "launcher::game_dialog_private_test::hidden_anchor_does_not_replace_the_visible_modal_owner";

fn series_fixture(hidden: bool) {
    unsafe {
        let create = |owner: HWND| {
            let hwnd = CreateWindowExW(
                0,
                windows_sys::w!("Static"),
                windows_sys::w!("Private QA"),
                WS_OVERLAPPEDWINDOW,
                10, 10, 640, 480, owner, null_mut(), null_mut(), null(),
            );
            assert!(!hwnd.is_null());
            hwnd
        };
        let anchor = if hidden { create(null_mut()) } else { null_mut() };
        let root = create(anchor);
        ShowWindow(root, SW_SHOWNOACTIVATE);
        assert_eq!(GetWindow(root, GW_OWNER), anchor);
        assert_ne!(IsWindowVisible(root), 0);
        if hidden {
            assert_eq!(IsWindowVisible(anchor), 0);
            EnableWindow(anchor, 0);
            let orphan = dialog(anchor, true);
            checkpoint(root, orphan, null_mut());
            assert_ne!(DestroyWindow(orphan), 0);
            EnableWindow(anchor, 1);
        }
        EnableWindow(root, 0);
        let first = dialog(root, true);
        if hidden {
            EnableWindow(anchor, 0);
            checkpoint(root, first, null_mut());
            EnableWindow(anchor, 1);
        }
        checkpoint(root, first, null_mut());
        EnableWindow(first, 0);
        let question = dialog(first, false);
        checkpoint(root, first, question);
        // Allocate the replacement while the first HWND is still reserved.
        let confirm = dialog(first, false);
        assert_ne!(confirm, question);
        assert_ne!(DestroyWindow(question), 0);
        checkpoint(root, first, confirm);
        EnableWindow(first, 1);
        assert_ne!(DestroyWindow(confirm), 0);
        checkpoint(root, first, null_mut());
        let next = dialog(root, true);
        assert_ne!(next, first);
        assert_ne!(DestroyWindow(first), 0);
        checkpoint(root, next, null_mut());
        EnableWindow(next, 0);
        let final_question = dialog(next, false);
        checkpoint(root, next, final_question);
        EnableWindow(next, 1);
        assert_ne!(DestroyWindow(final_question), 0);
        checkpoint(root, next, null_mut());
        EnableWindow(root, 1);
        assert_ne!(DestroyWindow(next), 0);
        checkpoint(root, null_mut(), null_mut());
        assert_ne!(DestroyWindow(root), 0);
        if hidden { assert_ne!(DestroyWindow(anchor), 0); }
    }
}

fn check_series(hidden: bool) {
    use crate::app_controller::{AppController, Scope};
    let desktop = private_desktop();
    if let Ok(expected) = std::env::var(CHILD) {
        assert_eq!(expected, desktop);
        series_fixture(hidden);
        return;
    }
    let mut target = Target::start_case(&desktop, if hidden { HELPER } else { SERIES });
    let pid = target.child.id();
    let process = GameProcess { pid, created: live_process_creation(pid).unwrap() };
    assert!(GAME_AUDIO_PROCESSES.lock().unwrap().is_empty(), "run alone");
    let _claims = Claims;
    GAME_AUDIO_PROCESSES.lock().unwrap().insert(GAME.to_owned(), vec![process]);
    if hidden {
        let [root, orphan, _] = target.handles();
        assert!(interactive(orphan).is_none(), "immediate invisible owners are insufficient");
        assert!(!super::app_return::test_modal_binding(root, orphan, process));
        target.next();
        let [_, first, _] = target.handles();
        assert!(interactive(first).is_none(), "an invisible disabled chain is ambiguous");
        target.next();
    }
    let mut app_pad = AppController::default();
    let mut game_pad = AppController::default();
    let mut last = null_mut();
    let mut renderer = null_mut();
    let mut previous_picker = null_mut();
    for (index, nested) in [false, true, true, false, false, true, false].into_iter().enumerate() {
        let [root, picker, question] = target.handles();
        if index == 0 { renderer = root; }
        assert_eq!(renderer, root);
        assert_eq!(unsafe { IsWindowEnabled(root) }, 0);
        assert_eq!(!question.is_null(), nested);
        assert_eq!(unsafe { IsWindowEnabled(picker) } == 0, nested);
        if index == 4 {
            assert_ne!(picker, previous_picker);
            assert!(interactive(previous_picker).is_none());
        } else if index > 0 {
            assert_eq!(picker, previous_picker);
        }
        previous_picker = picker;
        let window = if nested { question } else { picker };
        assert_ne!(last, window);
        if index != 0 { assert!(interactive(last).is_none()); }
        if nested { assert!(interactive(picker).is_none()); }
        last = window;
        let modal = interactive(window).expect("enabled modal above the disabled visible root");
        assert_eq!((modal.owner(), modal.handle(), modal.pid()), (root, window, pid));
        assert!(crate::game_dialog::tracked(window).is_none(), "not a direct message box");
        assert!(super::app_return::test_modal_binding(root, window, process));
        assert!(Scope::app_dialog(window));
        app_pad.check_private_modal_sample(window, Scope::AppDialog);
        game_pad.check_private_modal_sample(window, Scope::GameDialog(modal));
        target.next();
    }
    assert_eq!(target.handles(), [renderer, null_mut(), null_mut()]);
    assert_ne!(unsafe { IsWindowEnabled(renderer) }, 0);
    assert!(!Scope::app_dialog(renderer));
    assert!(interactive(last).is_none() && interactive(renderer).is_none());
    target.finish();
}

#[test]
#[ignore = "private AsterDashboardTest desktop, standalone --exact only"]
fn replacement_picker_and_successive_confirmations_rearm() {
    check_series(false);
}

#[test]
#[ignore = "private AsterDashboardTest desktop, standalone --exact only"]
fn hidden_anchor_does_not_replace_the_visible_modal_owner() {
    check_series(true);
}

// Unlike the modeless fixtures above, Windows runs both modal loops and
// disables and restores each owner. No Shell namespace or OS input is involved.
#[test]
#[ignore = "private AsterDashboardTest desktop with an isolated Choice folder"]
fn app_folder_dialog_uses_only_the_current_modal() {
    use crate::app_controller::{AppController, Scope};
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};

    fn choice() -> std::path::PathBuf {
        let cwd = std::env::current_dir().unwrap();
        let folder = cwd.join("Choice").join("Only");
        assert_eq!(std::env::var_os("ASTER_QA_FOLDER").as_deref(), Some(folder.as_os_str()));
        for dir in folder.ancestors() {
            let meta = dir.symlink_metadata().unwrap();
            assert!(meta.is_dir() && meta.file_attributes() & 0x400 == 0);
        }
        assert!(folder.read_dir().unwrap().next().is_none());
        folder
    }

    fn show(owner: HWND, level: isize) -> isize {
        let template = Template {
            header: DLGTEMPLATE {
                style: WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME as u32,
                x: 20, y: 20, cx: 300, cy: 110, ..Default::default()
            },
            menu_class_title: [0; 3],
        };
        unsafe { DialogBoxIndirectParamW(null_mut(), &template.header, owner, Some(proc), level) }
    }

    unsafe extern "system" fn proc(hwnd: HWND, message: u32, _: usize, level: isize) -> isize {
        const READY: u32 = WM_APP + 41;
        if message == WM_INITDIALOG {
            // Defer the checkpoint until Windows has entered its modal loop.
            if unsafe { PostMessageW(hwnd, READY, 0, level) } == 0 { unsafe { EndDialog(hwnd, -2); } }
            return 1;
        }
        if message != READY { return 0; }
        let answer = std::panic::catch_unwind(|| unsafe {
            assert_eq!(std::env::var(CHILD).unwrap(), private_desktop());
            let owner = GetWindow(hwnd, GW_OWNER);
            assert!(!owner.is_null() && IsWindowEnabled(owner) == 0);
            let folder = choice();
            let name: Vec<_> = folder.as_os_str().encode_wide().chain([0]).collect();
            for (id, class, text, y) in [
                (101, windows_sys::w!("Static"), name.as_ptr(), 5),
                (IDOK, windows_sys::w!("Button"), windows_sys::w!("Choose"), 60),
                (IDCANCEL, windows_sys::w!("Button"), windows_sys::w!("Cancel"), 88),
            ] {
                let style = WS_CHILD | WS_VISIBLE | if id == 101 { 0 } else { WS_TABSTOP };
                assert!(!CreateWindowExW(0, class, text, style, 10, y, 270, if id == 101 { 50 } else { 23 },
                    hwnd, id as usize as HMENU, null_mut(), null()).is_null());
            }
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            if level == 2 {
                checkpoint(GetWindow(owner, GW_OWNER), owner, hwnd);
                IDCANCEL as isize
            } else {
                assert_eq!(level, 1);
                checkpoint(owner, hwnd, null_mut());
                assert_eq!(show(hwnd, 2), IDCANCEL as isize);
                assert_eq!(folder, choice());
                checkpoint(owner, hwnd, null_mut());
                IDOK as isize
            }
        }).unwrap_or(-2);
        unsafe { EndDialog(hwnd, answer); }
        1
    }

    let desktop = private_desktop();
    let folder = choice();
    if let Ok(expected) = std::env::var(CHILD) {
        assert_eq!(expected, desktop);
        unsafe {
            let root = CreateWindowExW(0, windows_sys::w!("Static"), windows_sys::w!("Private QA"),
                WS_OVERLAPPEDWINDOW, 10, 10, 640, 480, null_mut(), null_mut(), null_mut(), null());
            assert!(!root.is_null());
            ShowWindow(root, SW_SHOWNOACTIVATE);
            assert_eq!(show(root, 1), IDOK as isize);
            assert_eq!(folder, choice());
            checkpoint(root, null_mut(), null_mut());
            assert_ne!(DestroyWindow(root), 0);
        }
        return;
    }

    assert!(GAME_AUDIO_PROCESSES.lock().unwrap().is_empty(), "app only, run alone");
    let mut child = Target::start_case(&desktop,
        "launcher::game_dialog_private_test::app_folder_dialog_uses_only_the_current_modal");
    let pid = child.child.id();
    let app = GameProcess { pid, created: live_process_creation(pid).unwrap() };
    let mut pad = AppController::default();
    let mut previous = null_mut();
    let mut initial = None;
    for nested in [false, true, false] {
        let [root, picker, question] = child.handles();
        assert_eq!(*initial.get_or_insert((root, picker)), (root, picker));
        assert_eq!(nested, !question.is_null());
        let target = if nested { question } else { picker };
        assert!(!target.is_null() && target != previous);
        assert_eq!(unsafe { IsWindowEnabled(root) }, 0);
        assert_eq!(unsafe { IsWindowEnabled(picker) } == 0, nested);
        if nested { assert!(!Scope::app_dialog(picker)); }
        let mut class = [0; 16];
        let len = unsafe { GetClassNameW(target, class.as_mut_ptr(), class.len() as i32) };
        assert_eq!(String::from_utf16_lossy(&class[..len as usize]), "#32770");
        assert!(Scope::app_dialog(target));
        assert!(super::app_return::test_modal_binding(root, target, app));
        assert!(!super::app_return::test_modal_binding(root, target, GameProcess { pid, created: app.created + 1 }));
        assert!(interactive(target).is_none());
        pad.check_private_modal_sample(target, Scope::AppDialog);
        previous = target;
        child.next();
    }
    let (root, picker) = initial.unwrap();
    assert_eq!(child.handles(), [root, null_mut(), null_mut()]);
    assert_ne!(unsafe { IsWindowEnabled(root) }, 0);
    assert_eq!(unsafe { IsWindow(picker) }, 0);
    assert!(!Scope::app_dialog(root));
    assert!(super::app_return::test_modal_binding(root, root, app));
    child.finish();
    assert_eq!(folder, choice());
}
