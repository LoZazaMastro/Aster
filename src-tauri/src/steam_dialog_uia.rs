use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::Interface,
    Win32::{
        Foundation::{CloseHandle, E_POINTER, FILETIME, HWND},
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
                COINIT_MULTITHREADED,
            },
            Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
            Variant::VARIANT,
        },
        UI::{
            Accessibility::*,
            WindowsAndMessaging::{
                GetAncestor, GetClassNameW, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
                GA_ROOT,
            },
        },
    },
};

/// Why the last window could not be read, for the log: what kind of thing was in it, never what it said.
static WHY: std::sync::Mutex<&'static str> = std::sync::Mutex::new("");
fn unsupported(why: &'static str) -> Failure {
    *WHY.lock().unwrap_or_else(|error| error.into_inner()) = why;
    Failure::Unsupported
}
pub(crate) fn why_unsupported() -> &'static str { *WHY.lock().unwrap_or_else(|error| error.into_inner()) }

const EMPTY: [&str; 3] = ["it has no title", "it has no text", "it has no button"];
/// The window may only need another moment: it is there, without what it is about to say.
pub(crate) fn still_drawing(failure: Failure) -> bool {
    match failure {
        Failure::NoDialog | Failure::Busy | Failure::TimedOut | Failure::ProviderUnavailable => true,
        Failure::Unsupported => EMPTY.contains(&why_unsupported()),
        _ => false,
    }
}

const MAX_ELEMENTS: usize = 120;
const MAX_DEPTH: usize = 12;
const MAX_CONTROLS: usize = 16;
const MAX_TEXT: usize = 6000;
const REQUEST_BUDGET: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    // These values come from Aster's native launch gate, never the renderer.
    pub hwnd: isize,
    pub pid: u32,
    pub launch: u64,
}

impl Target {
    pub(crate) fn is_live(self) -> bool {
        let hwnd = HWND(self.hwnd as _);
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
        thread != 0 && process == self.pid && unsafe { IsWindowVisible(hwnd) }.as_bool()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Button,
    Radio,
    Checkbox,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Control {
    pub id: u32,
    pub name: String,
    pub kind: Kind,
    pub selected: Option<bool>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    pub launch: u64,
    pub version: u64,
    pub title: String,
    pub text: Vec<String>,
    pub controls: Vec<Control>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Busy,
    WindowChanged,
    NoDialog,
    Unsupported,
    ProviderUnavailable,
    Stale,
    Disabled,
    TimedOut,
    StatusUnknown,
}

#[derive(Clone, Copy)]
enum Request {
    Read(Target),
    Respond { launch: u64, version: u64, id: u32 },
    Clear { launch: u64 },
}

enum Answer {
    Snapshot(Snapshot),
    Forwarded,
}

type Envelope = (Request, Instant, SyncSender<Result<Answer, Failure>>);

pub struct Worker(SyncSender<Envelope>);

impl Worker {
    pub fn new() -> Self {
        let (sender, pending) = mpsc::sync_channel(4);
        thread::spawn(move || {
            if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
                return;
            }
            if let Ok(automation) =
                unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            {
                work(automation, pending);
            }
            unsafe { CoUninitialize() };
        });
        Self(sender)
    }

    pub fn read(&self, target: Target) -> Result<Snapshot, Failure> {
        match self.send(Request::Read(target))? {
            Answer::Snapshot(value) => Ok(value),
            Answer::Forwarded => Err(Failure::ProviderUnavailable),
        }
    }

    pub fn respond(&self, launch: u64, version: u64, id: u32) -> Result<(), Failure> {
        self.send(Request::Respond {
            launch,
            version,
            id,
        })
        .map(|_| ())
    }

    pub fn clear(&self, launch: u64) -> Result<(), Failure> {
        self.send(Request::Clear { launch }).map(|_| ())
    }

    fn send(&self, request: Request) -> Result<Answer, Failure> {
        let (answer, result) = mpsc::sync_channel(1);
        let expires = Instant::now() + REQUEST_BUDGET;
        self.0
            .try_send((request, expires, answer))
            .map_err(|failure| match failure {
                TrySendError::Full(_) => Failure::Busy,
                TrySendError::Disconnected(_) => Failure::ProviderUnavailable,
            })?;
        result
            .recv_timeout(expires.saturating_duration_since(Instant::now()))
            .map_err(|failure| match failure {
                RecvTimeoutError::Disconnected => Failure::ProviderUnavailable,
                RecvTimeoutError::Timeout if matches!(request, Request::Respond { .. }) => {
                    Failure::StatusUnknown
                }
                RecvTimeoutError::Timeout => Failure::TimedOut,
            })?
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NativeIdentity {
    target: Target,
    thread: u32,
    created: u64,
}

impl NativeIdentity {
    fn current(target: Target) -> Result<Self, Failure> {
        let hwnd = HWND(target.hwnd as _);
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
        if thread == 0
            || target.pid != process
            || !unsafe { IsWindow(Some(hwnd)) }.as_bool()
            || !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd
        {
            return Err(Failure::WindowChanged);
        }
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) }
            .map_err(|_| Failure::WindowChanged)?;
        let (mut created, mut exit, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        let times =
            unsafe { GetProcessTimes(process, &mut created, &mut exit, &mut kernel, &mut user) };
        let _ = unsafe { CloseHandle(process) };
        times.map_err(|_| Failure::WindowChanged)?;
        let created = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        Ok(Self {
            target,
            thread,
            created,
        })
    }
}

struct Bound {
    native: NativeIdentity,
    root: IUIAutomationElement,
    snapshot: Snapshot,
    elements: Vec<IUIAutomationElement>,
}

#[track_caller]
fn provider<T>(value: windows::core::Result<T>) -> Result<T, Failure> {
    let location = std::panic::Location::caller();
    value.map_err(|error| {
        trace(location, error.code().0);
        Failure::ProviderUnavailable
    })
}

fn trace(location: &std::panic::Location<'_>, code: i32) {
    if std::env::var_os("ASTER_STEAM_DIALOG_TRACE").is_some() {
        eprintln!(
            "UIA {}:{} HRESULT {code:#010x}",
            location.file(),
            location.line()
        );
    }
}

#[track_caller]
fn adjacent(
    value: windows::core::Result<IUIAutomationElement>,
) -> Result<Option<IUIAutomationElement>, Failure> {
    match value {
        Ok(element) => Ok(Some(element)),
        Err(error) if error.code().is_ok() || error.code() == E_POINTER => Ok(None),
        Err(error) => {
            trace(std::panic::Location::caller(), error.code().0);
            Err(Failure::ProviderUnavailable)
        }
    }
}

fn label(element: &IUIAutomationElement) -> Result<String, Failure> {
    let raw = provider(unsafe { element.CurrentName() })?.to_string();
    let value = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if value.len() > MAX_TEXT {
        return Err(unsupported("a text is too long"));
    }
    Ok(value)
}

fn dialog_root(
    automation: &IUIAutomation,
    hwnd: HWND,
    window: IUIAutomationElement,
) -> Result<IUIAutomationElement, Failure> {
    let mut class = [0u16; 64];
    let size = unsafe { GetClassNameW(hwnd, &mut class) }.max(0) as usize;
    let chromium = String::from_utf16_lossy(&class[..size]).starts_with("Chrome_WidgetWin");
    if !chromium {
        return Ok(window);
    }
    // Only a unique visible dialog inside the Chromium host is eligible. Do not
    // walk the Steam Library, messages, sign-in fields, or other document content.
    unsafe {
        let is_dialog = provider(
            automation.CreatePropertyCondition(UIA_IsDialogPropertyId, &VARIANT::from(true)),
        )?;
        let dialog = provider(
            automation.CreatePropertyCondition(UIA_AriaRolePropertyId, &VARIANT::from("dialog")),
        )?;
        let alert = provider(
            automation
                .CreatePropertyCondition(UIA_AriaRolePropertyId, &VARIANT::from("alertdialog")),
        )?;
        let labelled = provider(automation.CreateOrCondition(&dialog, &alert))?;
        let modal = provider(automation.CreateOrCondition(&is_dialog, &labelled))?;
        let candidates = provider(window.FindAll(TreeScope_Descendants, &modal))?;
        let count = provider(candidates.Length())?;
        if count == 0 {
            return Err(Failure::NoDialog);
        }
        if !(1..=8).contains(&count) {
            return Err(unsupported("too many dialogs in the window"));
        }
        let mut visible = None;
        for index in 0..count {
            let item = provider(candidates.GetElement(index))?;
            if provider(item.CurrentIsOffscreen())?.as_bool() {
                continue;
            }
            if visible.replace(item).is_some() {
                return Err(unsupported("two dialogs are visible"));
            }
        }
        visible.ok_or(Failure::NoDialog)
    }
}

fn walk(
    automation: &IUIAutomation,
    target: Target,
    version: u64,
    expires: Instant,
) -> Result<Bound, Failure> {
    let native = NativeIdentity::current(target)?;
    let hwnd = HWND(target.hwnd as _);
    let window = provider(unsafe { automation.ElementFromHandle(hwnd) })?;
    if provider(unsafe { window.CurrentProcessId() })? as u32 != target.pid {
        return Err(Failure::WindowChanged);
    }
    let window_title = label(&window)?;
    let root = dialog_root(automation, hwnd, window)?;
    let title = match label(&root)? {
        empty if empty.is_empty() => window_title,
        title => title,
    };
    let walker = provider(unsafe { automation.ControlViewWalker() })?;
    let mut queue = VecDeque::from([(root.clone(), 0)]);
    let mut text = Vec::<String>::new();
    let mut controls = Vec::new();
    let mut elements = Vec::new();
    let mut inspected = 0;
    let mut bytes = title.len();
    while let Some((element, depth)) = queue.pop_front() {
        if Instant::now() >= expires {
            return Err(Failure::TimedOut);
        }
        inspected += 1;
        if inspected > MAX_ELEMENTS || depth > MAX_DEPTH {
            return Err(unsupported("too many elements or too deep"));
        }
        let ty = provider(unsafe { element.CurrentControlType() })?;
        if ty == UIA_TitleBarControlTypeId {
            continue;
        }
        if ty == UIA_EditControlTypeId
            || provider(unsafe { element.CurrentIsPassword() })?.as_bool()
        {
            return Err(unsupported("it has a text field"));
        }
        if ty == UIA_DocumentControlTypeId
            || ty == UIA_HyperlinkControlTypeId
            || ty == UIA_ComboBoxControlTypeId
        {
            // This probe supports a complete text-and-choice dialog. Longer or richer UI stays native.
            return Err(unsupported("it has a document, a link or a list"));
        }
        if depth > 0 && provider(unsafe { element.CurrentIsOffscreen() })?.as_bool() {
            continue;
        }
        if ty == UIA_TextControlTypeId {
            let value = label(&element)?;
            if !value.is_empty() && !text.contains(&value) {
                bytes += value.len();
                text.push(value);
            }
        }
        let action = if ty == UIA_ButtonControlTypeId {
            provider(unsafe {
                element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            })?;
            Some((Kind::Button, None))
        } else if ty == UIA_RadioButtonControlTypeId {
            let select = provider(unsafe {
                element.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                    UIA_SelectionItemPatternId,
                )
            })?;
            let selected = provider(unsafe { select.CurrentIsSelected() })?.as_bool();
            Some((Kind::Radio, Some(selected)))
        } else if ty == UIA_CheckBoxControlTypeId {
            let toggle = provider(unsafe {
                element.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
            })?;
            let state = provider(unsafe { toggle.CurrentToggleState() })?;
            if state == ToggleState_Indeterminate {
                return Err(unsupported("a box is neither ticked nor empty"));
            }
            Some((Kind::Checkbox, Some(state == ToggleState_On)))
        } else {
            None
        };
        if let Some((kind, selected)) = action {
            if controls.len() == MAX_CONTROLS {
                return Err(unsupported("too many controls"));
            }
            let name = label(&element)?;
            // A button with no name is the window's own «X»: there is nothing to offer for it.
            if name.is_empty() && kind == Kind::Button { continue; }
            if name.is_empty() || controls.iter().any(|row: &Control| row.name == name) {
                return Err(unsupported("two controls have the same name"));
            }
            bytes += name.len();
            controls.push(Control {
                id: controls.len() as u32 + 1,
                name,
                kind,
                selected,
                enabled: provider(unsafe { element.CurrentIsEnabled() })?.as_bool(),
            });
            elements.push(element.clone());
        }
        if bytes > MAX_TEXT {
            return Err(unsupported("too much text"));
        }
        let mut child = adjacent(unsafe { walker.GetFirstChildElement(&element) })?;
        while let Some(next) = child.take() {
            if queue.len() + inspected >= MAX_ELEMENTS {
                return Err(unsupported("too many elements"));
            }
            child = adjacent(unsafe { walker.GetNextSiblingElement(&next) })?;
            queue.push_back((next, depth + 1));
        }
    }
    // Some providers repeat each actionable label in its own text child.
    text.retain(|line| !controls.iter().any(|control| control.name == *line));
    if title.is_empty() { return Err(unsupported(EMPTY[0])); }
    if text.is_empty() { return Err(unsupported(EMPTY[1])); }
    if !controls.iter().any(|control| control.kind == Kind::Button && control.enabled) {
        return Err(unsupported(EMPTY[2]));
    }
    Ok(Bound {
        native,
        root,
        elements,
        snapshot: Snapshot {
            launch: target.launch,
            version,
            title,
            text,
            controls,
        },
    })
}

fn same_buttons(automation: &IUIAutomation, old: &Bound, new: &Bound) -> bool {
    let same =
        |a, b| unsafe { automation.CompareElements(a, b) }.is_ok_and(|value| value.as_bool());
    old.native == new.native
        && old.snapshot == new.snapshot
        && same(&old.root, &new.root)
        && old
            .elements
            .iter()
            .zip(&new.elements)
            .all(|(a, b)| same(a, b))
}

fn activate(
    automation: &IUIAutomation,
    bound: Bound,
    control_id: u32,
    expires: Instant,
) -> Result<Answer, Failure> {
    let current = walk(
        automation,
        bound.native.target,
        bound.snapshot.version,
        expires,
    )?;
    if !same_buttons(automation, &bound, &current) {
        return Err(Failure::Stale);
    }
    let index = current
        .snapshot
        .controls
        .iter()
        .position(|control| control.id == control_id)
        .ok_or(Failure::Stale)?;
    let control = &current.snapshot.controls[index];
    let element = &current.elements[index];
    if !control.enabled || !provider(unsafe { element.CurrentIsEnabled() })?.as_bool() {
        return Err(Failure::Disabled);
    }
    let confirm_target = || {
        if !crate::steam_dialog_frame::allows_action(current.native.target) {
            return Err(Failure::Stale);
        }
        if NativeIdentity::current(current.native.target)? != current.native {
            return Err(Failure::WindowChanged);
        }
        if Instant::now() >= expires {
            return Err(Failure::TimedOut);
        }
        Ok(())
    };
    unsafe {
        match control.kind {
            Kind::Button => {
                let pattern = provider(
                    element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId),
                )?;
                confirm_target()?;
                provider(pattern.Invoke())?;
            }
            Kind::Radio => {
                let pattern = provider(
                    element.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                        UIA_SelectionItemPatternId,
                    ),
                )?;
                confirm_target()?;
                provider(pattern.Select())?;
            }
            Kind::Checkbox => {
                let pattern = provider(
                    element.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId),
                )?;
                confirm_target()?;
                provider(pattern.Toggle())?;
            }
        }
    }
    Ok(Answer::Forwarded)
}

fn work(automation: IUIAutomation, pending: Receiver<Envelope>) {
    if let Ok(timeouts) = automation.cast::<IUIAutomation2>() {
        let _ = unsafe { timeouts.SetConnectionTimeout(500) };
        let _ = unsafe { timeouts.SetTransactionTimeout(500) };
    }
    let mut current: Option<Bound> = None;
    let mut version = 0;
    for (request, expires, reply) in pending {
        if Instant::now() >= expires && !matches!(request, Request::Clear { .. }) {
            let _ = reply.send(Err(Failure::TimedOut));
            continue;
        }
        let result = match request {
            Request::Read(target) => {
                let result = walk(&automation, target, version, expires).map(|mut bound| {
                    if current
                        .as_ref()
                        .is_none_or(|old| !same_buttons(&automation, old, &bound))
                    {
                        version += 1;
                        bound.snapshot.version = version;
                    }
                    bound
                });
                match result {
                    Ok(bound) => {
                        let snapshot = bound.snapshot.clone();
                        current = Some(bound);
                        Ok(Answer::Snapshot(snapshot))
                    }
                    Err(error) => {
                        current = None;
                        Err(error)
                    }
                }
            }
            Request::Respond {
                launch,
                version,
                id,
            } => {
                let matches = current.as_ref().is_some_and(|bound| {
                    bound.snapshot.launch == launch && bound.snapshot.version == version
                });
                if matches {
                    activate(
                        &automation,
                        current.take().expect("checked snapshot"),
                        id,
                        expires,
                    )
                } else {
                    Err(Failure::Stale)
                }
            }
            Request::Clear { launch } => {
                if current
                    .as_ref()
                    .is_some_and(|bound| bound.snapshot.launch == launch)
                {
                    current = None;
                }
                Ok(Answer::Forwarded)
            }
        };
        let _ = reply.send(result);
    }
}
