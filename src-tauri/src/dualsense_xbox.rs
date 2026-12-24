//! Uses an installed libvirtualgamepad driver to expose one Xbox One controller for Aster launches.
//! The driver owns the child device for the lifetime of the client handle.

use crate::audio_devices::GameProcess;
use std::collections::HashMap;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW,
};
use windows_sys::Win32::Foundation::{ERROR_BUSY, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::Win32::System::IO::DeviceIoControl;

// Version 2 of the public interface in libvirtualgamepad/protocol.h.
const INTERFACE: GUID = GUID {
    data1: 0x27debbf5,
    data2: 0x1d1e,
    data3: 0x4e9c,
    data4: [0x90, 0x6d, 0xd1, 0x04, 0xb1, 0x41, 0x8b, 0x2b],
};
const PROTOCOL: u16 = 2;
const XBOX_ONE: u16 = 3;
const QUERY_DRIVER: u32 = 0x800;
const CREATE_CONTROLLER: u32 = 0x801;
const DESTROY_CONTROLLER: u32 = 0x802;
const SUBMIT_INPUT: u32 = 0x803;
const POLL_FEEDBACK: u32 = 0x804;
const XBOX_RUMBLE: u16 = 4;

/// What the game asked the Xbox pad to do: low and high motor, left and right trigger, each 0..=65535.
pub(crate) type Rumble = [u16; 4];

static REQUESTED: AtomicBool = AtomicBool::new(false);
static BRIDGE: LazyLock<Mutex<Bridge>> = LazyLock::new(Default::default);

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct XboxInput {
    buttons: u32,
    sticks: [i16; 4],
    triggers: [u8; 2],
}

impl XboxInput {
    pub(crate) fn from_sdl(button: impl Fn(i32) -> bool, axis: impl Fn(i32) -> i16) -> Self {
        // SDL button order through D-pad Right. Home belongs to Aster.
        let bits = [12, 13, 14, 15, 5, 0, 4, 6, 7, 8, 9, 0, 1, 2, 3];
        let mut buttons = 0;
        for (index, bit) in bits.into_iter().enumerate() {
            if index != 5 && button(index as i32) { buttons |= 1 << bit; }
        }
        let trigger = |index| ((u32::from(axis(index).max(0) as u16) * 255 + 16383) / 32767) as u8;
        Self {
            buttons,
            sticks: [axis(0), axis(1).saturating_neg(), axis(2), axis(3).saturating_neg()],
            triggers: [trigger(4), trigger(5)],
        }
    }

    fn request(self, id: u32) -> [u8; 28] {
        let mut bytes = header(Some(id));
        bytes[12..16].copy_from_slice(&self.buttons.to_le_bytes());
        for (bytes, axis) in bytes[16..24].chunks_exact_mut(2).zip(self.sticks) {
            bytes.copy_from_slice(&axis.to_le_bytes());
        }
        bytes[24..26].copy_from_slice(&self.triggers);
        bytes
    }

    fn at_rest(self) -> bool {
        self.buttons == 0 && self.triggers.iter().all(|trigger| *trigger <= 6)
            && self.sticks.iter().all(|axis| axis.unsigned_abs() <= 4096)
    }
}

fn header<const N: usize>(id: Option<u32>) -> [u8; N] {
    let mut bytes = [0; N];
    bytes[..4].copy_from_slice(&(N as u32).to_le_bytes());
    bytes[4..6].copy_from_slice(&PROTOCOL.to_le_bytes());
    if let Some(id) = id { bytes[8..12].copy_from_slice(&id.to_le_bytes()); }
    bytes
}

fn unavailable(detail: &'static str) -> io::Error { io::Error::new(io::ErrorKind::Unsupported, detail) }

fn send(handle: &OwnedHandle, function: u32, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
    let code = (0x22u32 << 16) | (3 << 14) | (function << 2);
    let mut written = 0;
    let ok = unsafe { DeviceIoControl(handle.as_raw_handle(), code, input.as_ptr().cast(), input.len() as u32,
        if output.is_empty() { null_mut() } else { output.as_mut_ptr().cast() }, output.len() as u32, &mut written, null_mut()) };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(written as usize) }
}

struct XboxDevice {
    handle: OwnedHandle,
    id: u32,
    last: XboxInput,
}

trait Controller: Sized {
    fn open() -> io::Result<Self>;
    fn feedback(&self) -> Option<Rumble>;
    /// True only when a new, non-neutral report was sent.
    fn update(&mut self, input: XboxInput) -> io::Result<bool>;
}

impl Controller for XboxDevice {
    fn open() -> io::Result<Self> {
        let mut size = 0;
        let status = unsafe { CM_Get_Device_Interface_List_SizeW(&mut size, &INTERFACE, null(), 0) };
        if status != 0 || !(2..=32768).contains(&size) { return Err(unavailable("virtual gamepad driver not found")); }
        let mut paths = vec![0u16; size as usize];
        if unsafe { CM_Get_Device_Interface_ListW(&INTERFACE, null(), paths.as_mut_ptr(), size, 0) } != 0 || paths[0] == 0 {
            return Err(unavailable("virtual gamepad device interface unavailable"));
        }
        let handle = unsafe { CreateFileW(paths.as_ptr(), GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut()) };
        if handle == INVALID_HANDLE_VALUE { return Err(io::Error::last_os_error()); }
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut capability = [0u8; 28];
        let size = send(&handle, QUERY_DRIVER, &header::<8>(None), &mut capability)?;
        if size != capability.len() || u32::from_le_bytes(capability[..4].try_into().unwrap()) != size as u32
            || u16::from_le_bytes([capability[4], capability[5]]) != PROTOCOL
            || u16::from_le_bytes([capability[8], capability[9]]) > PROTOCOL
            || u16::from_le_bytes([capability[10], capability[11]]) < PROTOCOL
            || u32::from_le_bytes(capability[12..16].try_into().unwrap()) & (1 << (XBOX_ONE - 1)) == 0
            || u32::from_le_bytes(capability[16..20].try_into().unwrap()) & 1 == 0 {
            return Err(unavailable("virtual gamepad driver does not support Xbox One"));
        }
        let slots = u32::from_le_bytes(capability[20..24].try_into().unwrap());
        if !(1..=64).contains(&slots) { return Err(unavailable("invalid virtual gamepad slot count")); }
        let mut seed = [0u8; 4];
        getrandom::getrandom(&mut seed).map_err(|error| io::Error::other(error.to_string()))?;
        let start = u32::from_le_bytes(seed) % slots;
        for offset in 0..slots {
            let id = (start + offset) % slots;
            let mut create = header::<16>(Some(id));
            create[12..14].copy_from_slice(&XBOX_ONE.to_le_bytes());
            match send(&handle, CREATE_CONTROLLER, &create, &mut []) {
                Ok(_) => return Ok(Self { handle, id, last: XboxInput::default() }),
                Err(error) if error.raw_os_error() == Some(ERROR_BUSY as i32) => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::from_raw_os_error(ERROR_BUSY as i32))
    }

    /// The game's newest vibration request, if one arrived since the last call. The driver answers at once:
    /// «no more items» when nothing is new.
    fn feedback(&self) -> Option<Rumble> {
        let mut event = [0u8; 48];
        let size = send(&self.handle, POLL_FEEDBACK, &header::<12>(Some(self.id)), &mut event).ok()?;
        (size == event.len() && u16::from_le_bytes([event[12], event[13]]) == XBOX_RUMBLE
            && u16::from_le_bytes([event[14], event[15]]) == 8)
            .then(|| std::array::from_fn(|index| u16::from_le_bytes([event[16 + index * 2], event[17 + index * 2]])))
    }

    fn update(&mut self, input: XboxInput) -> io::Result<bool> {
        if input == self.last { return Ok(false); }
        // Before the report: Windows stamps its own last-input time when the driver delivers it.
        crate::guide::note_virtual_pad_report();
        send(&self.handle, SUBMIT_INPUT, &input.request(self.id), &mut [])?;
        crate::guide::note_virtual_pad_report();
        self.last = input;
        Ok(!input.at_rest())
    }
}

impl Drop for XboxDevice {
    fn drop(&mut self) {
        let _ = self.update(XboxInput::default());
        let _ = send(&self.handle, DESTROY_CONTROLLER, &header::<12>(Some(self.id)), &mut []);
    }
}

struct Session {
    // A setup may outlast the abandoned-launch timeout. Only its own watcher
    // can keep the idle slot alive until the game confirms its renderer.
    launch: std::sync::Weak<()>,
    requested_at: Instant,
    renderer: Option<GameProcess>,
    /// The game runs although its window was never confirmed: the session lasts as long as the game.
    kept: bool,
    /// Turned on by the player over a game in progress: it ends with that game, whenever the game was launched.
    live: bool,
    submitted: bool,
}

/// The pad the game sees: the Xbox One one, or the Xbox 360 one the player chose for this game.
enum Pad {
    One(XboxDevice),
    Classic(crate::xbox360_pad::Pad),
}

impl Controller for Pad {
    fn open() -> io::Result<Self> {
        if crate::xbox360_pad::wanted() { crate::xbox360_pad::Pad::open().map(Self::Classic) } else { XboxDevice::open().map(Self::One) }
    }

    fn feedback(&self) -> Option<Rumble> {
        match self {
            Self::One(pad) => pad.feedback(),
            // The 360 pad has two motors of eight bits and none in the triggers.
            Self::Classic(pad) => pad.rumble().map(|[large, small]| [u16::from(large) * 257, u16::from(small) * 257, 0, 0]),
        }
    }

    fn update(&mut self, input: XboxInput) -> io::Result<bool> {
        match self {
            Self::One(pad) => pad.update(input),
            Self::Classic(pad) => {
                crate::guide::note_virtual_pad_report();
                // The low sixteen bits are XInput's own, the same on both pads.
                let changed = pad.submit(input.buttons as u16, input.sticks, input.triggers)?;
                crate::guide::note_virtual_pad_report();
                Ok(changed && !input.at_rest())
            }
        }
    }
}

struct Bridge<D = Pad> {
    sessions: HashMap<String, Session>,
    device: Option<D>,
    retry_after: Option<Instant>,
    control: InputGate,
    told: Option<&'static str>,
    rumble: Rumble,
}

impl<D> Default for Bridge<D> {
    fn default() -> Self {
        Self { sessions: HashMap::new(), device: None, retry_after: None,
            control: InputGate::default(), told: None, rumble: Rumble::default() }
    }
}

#[derive(Default)]
struct InputGate {
    owner: Option<(GameProcess, u32)>,
    held_buttons: u32,
    held_triggers: [bool; 2],
    held_sticks: [bool; 2],
}

impl InputGate {
    fn released(&self) -> bool {
        self.held_buttons == 0 && !self.held_sticks.contains(&true) && !self.held_triggers.contains(&true)
    }

    // Keep only controls that were held across the handoff muted until they return to rest.
    // A held accelerator must not also block steering or a fresh press of another button.
    fn input(&mut self, owner: (GameProcess, u32), mut input: XboxInput) -> XboxInput {
        let entering = self.owner != Some(owner);
        if entering {
            self.owner = Some(owner);
            self.held_buttons = input.buttons;
            self.held_sticks = [true; 2];
            self.held_triggers = [true; 2];
        }
        self.held_buttons &= input.buttons;
        input.buttons &= !self.held_buttons;
        for index in 0..2 {
            if self.held_triggers[index] {
                self.held_triggers[index] = input.triggers[index] > 6;
                input.triggers[index] = 0;
            }
            if self.held_sticks[index] {
                let pair = &mut input.sticks[index * 2..index * 2 + 2];
                self.held_sticks[index] = pair.iter().any(|axis| axis.unsigned_abs() > 4096);
                pair.fill(0);
            }
        }
        input
    }
}

impl<D: Controller> Bridge<D> {
    fn ensure_device(&mut self, now: Instant) {
        if self.device.is_some() || self.retry_after.is_some_and(|retry| retry > now) { return; }
        match D::open() {
            Ok(device) => {
                crate::log::info("virtual Xbox pad: created");
                self.device = Some(device);
                self.retry_after = None;
                self.told = None;
            }
            Err(error) => {
                if self.retry_after.is_none() { crate::log::warn(&format!("DualSense Xbox One compatibility unavailable: {error}")); }
                self.retry_after = Some(now + Duration::from_secs(10));
            }
        }
    }

    fn settle(&mut self) {
        if self.sessions.is_empty() {
            self.device = None;
            self.retry_after = None;
            self.control = InputGate::default();
            self.rumble = Rumble::default();
            self.told = None;
        }
    }

    fn finish(&mut self, id: &str, requested_at: Instant, waiting_only: bool) {
        let Some(session) = self.sessions.get(id) else { return; };
        let other_launch = session.requested_at != requested_at && !(session.live && !waiting_only);
        if other_launch || waiting_only && (session.renderer.is_some() || session.kept) { return; }
        self.sessions.remove(id);
        self.settle();
    }
}

pub(crate) fn requested() -> bool { REQUESTED.load(Ordering::Acquire) }

// A game may enumerate XInput only at startup. Never claim an idle slot ahead
// of an existing controller. Unknown driver errors are not evidence of absence.
fn reserve_before_launch(connected: bool, other_pad: bool, mut vacant: impl FnMut(u32) -> bool) -> bool {
    connected || (!other_pad && (0..4).all(&mut vacant))
}

pub(crate) fn prepare(id: &str, requested_at: Instant, connected: bool, launch: std::sync::Weak<()>) {
    use windows::Win32::UI::Input::XboxController::{XInputGetCapabilities, XINPUT_CAPABILITIES, XINPUT_FLAG};
    // Raw Input can see a DualSense before SDL can open it. Only discount that
    // specific fallback. Another SDL pad or an uncertain XInput slot still wins.
    let other_pad = crate::guide::sdl_pad_connected()
        || (crate::guide::gamepad_connected() && !crate::guide::xbox_bridge_pad_connected());
    let reserve = reserve_before_launch(connected, other_pad, |slot| {
        let status = unsafe { XInputGetCapabilities(slot, XINPUT_FLAG(0), &mut XINPUT_CAPABILITIES::default()) };
        status == windows_sys::Win32::Foundation::ERROR_DEVICE_NOT_CONNECTED
    });
    let mut bridge = BRIDGE.lock().unwrap_or_else(|error| error.into_inner());
    if bridge.sessions.get(id).is_some_and(|old| old.requested_at >= requested_at) { return; }
    bridge.sessions.insert(id.to_owned(), Session { launch, requested_at, renderer: None, kept: false, live: false, submitted: false });
    REQUESTED.store(true, Ordering::Release);
    // Older games enumerate XInput when they start; create the idle pad before spawning them.
    if reserve { bridge.ensure_device(Instant::now()); }
    else if bridge.device.is_none() {
        crate::log::info(if other_pad { "virtual Xbox pad: reservation skipped, another controller present" }
            else { "virtual Xbox pad: reservation skipped, XInput bus not confirmed vacant" });
    }
}

pub(crate) fn confirm(id: &str, requested_at: Instant, renderer: GameProcess) {
    if !requested() { return; }
    let mut bridge = BRIDGE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(session) = bridge.sessions.get_mut(id).filter(|session| session.requested_at == requested_at) {
        session.renderer = Some(renderer);
    }
}

/// The launch window gave up on a game that is running: the pad stays until the game's session ends.
pub(crate) fn keep(id: &str, requested_at: Instant) {
    if !requested() { return; }
    let mut bridge = BRIDGE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(session) = bridge.sessions.get_mut(id).filter(|session| session.requested_at == requested_at) {
        session.kept = true;
    }
}

/// The player turned the Xbox pad on over the game in progress. It lasts as long as the game, or until turned off.
pub(crate) fn start_live(id: &str, launched_at: Instant, renderer: Option<GameProcess>) {
    let mut bridge = BRIDGE.lock().unwrap_or_else(|error| error.into_inner());
    if bridge.sessions.contains_key(id) { return; }
    bridge.sessions.insert(id.to_owned(), Session {
        launch: std::sync::Weak::new(), requested_at: launched_at, renderer, kept: true, live: true, submitted: false,
    });
    REQUESTED.store(true, Ordering::Release);
    bridge.retry_after = None;
    bridge.ensure_device(Instant::now());
    crate::log::info(&format!("virtual Xbox pad: turned on during {id}"));
}

pub(crate) fn stop_live(id: &str) {
    if !requested() { return; }
    let mut bridge = BRIDGE.lock().unwrap_or_else(|error| error.into_inner());
    if bridge.sessions.remove(id).is_none() { return; }
    bridge.settle();
    if bridge.sessions.is_empty() { REQUESTED.store(false, Ordering::Release); }
    crate::log::info(&format!("virtual Xbox pad: turned off during {id}"));
}

pub(crate) fn end(id: &str, requested_at: Instant) {
    finish(id, requested_at, false);
}

pub(crate) fn cancel_waiting(id: &str, requested_at: Instant) {
    finish(id, requested_at, true);
}

fn finish(id: &str, requested_at: Instant, waiting_only: bool) {
    if !requested() { return; }
    let mut bridge = BRIDGE.lock().unwrap_or_else(|error| error.into_inner());
    bridge.finish(id, requested_at, waiting_only);
    if bridge.sessions.is_empty() { REQUESTED.store(false, Ordering::Release); }
}

// Diagnostic states never include buttons, axis positions or device identifiers.
fn pad_state(confirmed: bool, foreground: bool, active: bool, released: bool) -> &'static str {
    if !confirmed { "waiting for a confirmed renderer" }
    else if !foreground { "no eligible game in front" }
    else if !active { "another renderer is in front" }
    else if !released { "input active except controls held on return" }
    else { "input gate open" }
}

/// Andrea, 14 Dec: «vibrazioni perse» with the DualSense shown as an Xbox pad. Returns what the game wants the
/// pad to do now, for the caller to play on the real DualSense; all zero while the game is not in front.
pub(crate) fn update(now: Instant, foreground: Option<GameProcess>, source: Option<(u32, impl FnOnce() -> XboxInput)>) -> Rumble {
    if !requested() { return Rumble::default(); }
    let mut bridge = BRIDGE.lock().unwrap_or_else(|error| error.into_inner());
    // A game whose window was never confirmed: it is the one in front that belongs to it.
    if let Some(front) = foreground {
        for (id, session) in bridge.sessions.iter_mut().filter(|(_, session)| session.kept && session.renderer.is_none()) {
            if crate::launcher::current_game_audio_process(id, front) { session.renderer = Some(front); }
        }
    }
    let rumble = bridge.tick(now, foreground, source);
    if bridge.sessions.is_empty() { REQUESTED.store(false, Ordering::Release); }
    rumble
}

impl<D: Controller> Bridge<D> {
    fn tick(&mut self, now: Instant, foreground: Option<GameProcess>, source: Option<(u32, impl FnOnce() -> XboxInput)>) -> Rumble {
        self.sessions.retain(|_, session| session.renderer.is_some() || session.kept
            || now.saturating_duration_since(session.requested_at) < Duration::from_secs(180) || session.launch.strong_count() != 0);
        self.settle();
        if self.sessions.is_empty() { return self.rumble; }

        // The game owns the virtual slot. An SDL rescan, temporary disconnect or Alt+Tab
        // only parks it at neutral, even when the game cannot enumerate a replacement.
        let connected = source.is_some();
        if connected { self.ensure_device(now); }
        let Some(device) = self.device.as_mut() else { return Rumble::default(); };
        let active = foreground.filter(|front| self.sessions.values().any(|session| session.renderer == Some(*front)));
        let previous = self.control.owner;
        let input = if let (Some(renderer), Some((id, read))) = (active, source) {
            self.control.input((renderer, id), read())
        } else {
            self.control = InputGate::default();
            XboxInput::default()
        };
        let state = if !connected { "physical pad unavailable, virtual slot idle" } else {
            pad_state(active.is_some() || self.sessions.values().any(|session| session.renderer.is_some()),
                foreground.is_some(), active.is_some(), self.control.released())
        };
        if self.told != Some(state) {
            self.told = Some(state);
            crate::log::info(&format!("virtual Xbox pad: {state}"));
        }
        match device.update(input) {
            Err(error) => {
                crate::log::warn(&format!("DualSense Xbox One input interrupted: {error}"));
                self.device = None;
                self.control = InputGate::default();
                self.retry_after = Some(now + Duration::from_secs(1));
                self.rumble = Rumble::default();
                return self.rumble;
            }
            Ok(true) if active.is_some() => {
                if let Some(session) = self.sessions.values_mut().find(|session| session.renderer == active && !session.submitted) {
                    session.submitted = true;
                    crate::log::info(&format!("virtual Xbox pad: first non-neutral report accepted by driver elapsed_ms={}",
                        now.saturating_duration_since(session.requested_at).as_millis()));
                }
            }
            Ok(_) => {}
        }
        // Poll while parked, too. Never renew a previous game's vibration after the handoff.
        let feedback = device.feedback();
        if self.control.owner.is_none() || previous != self.control.owner {
            self.rumble = Rumble::default();
        } else if let Some(rumble) = feedback { self.rumble = rumble; }
        self.rumble
    }
}

/// The DualSense output that makes a trigger vibrate with this strength (0 = at rest): its «vibration» trigger
/// effect on all ten zones. `right` picks the trigger. 47 bytes, the pad's effect state as SDL takes it.
pub(crate) fn trigger_effect(left: u16, right: u16) -> [u8; 47] {
    fn effect(strength: u16) -> [u8; 11] {
        if strength == 0 { return [0x05, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]; }
        let level = (u32::from(strength) * 7 / 65535).min(7);
        let force = (0..10).fold(0u32, |all, zone| all | level << (3 * zone));
        let force = force.to_le_bytes();
        [0x26, 0xff, 0x03, force[0], force[1], force[2], force[3], 0, 0, 40, 0]
    }
    let mut state = [0u8; 47];
    state[0] = 0x04 | 0x08;
    state[10..21].copy_from_slice(&effect(right));
    state[21..32].copy_from_slice(&effect(left));
    state
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const FIRST: GameProcess = GameProcess { pid: 1, created: 10 };
    const SECOND: GameProcess = GameProcess { pid: 2, created: 20 };
    const VIBRATION: Rumble = [400, 200, 300, 100];

    #[derive(Default)]
    struct TestPad {
        slot: u32,
        last: XboxInput,
        feedback: Cell<Option<Rumble>>,
        failed: bool,
    }

    impl Controller for TestPad {
        fn open() -> io::Result<Self> { Ok(Self::default()) }
        fn feedback(&self) -> Option<Rumble> { self.feedback.take() }
        fn update(&mut self, input: XboxInput) -> io::Result<bool> {
            if self.failed { return Err(io::Error::other("test disconnect")); }
            let sent = self.last != input;
            self.last = input;
            Ok(sent && !input.at_rest())
        }
    }

    fn game(now: Instant, renderer: GameProcess) -> Session {
        Session { launch: std::sync::Weak::new(), requested_at: now, renderer: Some(renderer), kept: false, live: false, submitted: false }
    }

    fn playing(now: Instant) -> Bridge<TestPad> {
        let mut bridge = Bridge::<TestPad>::default();
        bridge.sessions.insert("first".into(), game(now, FIRST));
        bridge.tick(now, Some(FIRST), Some((1, XboxInput::default)));
        // A reopened device would have a different slot, even if its first report is neutral.
        bridge.device.as_mut().unwrap().slot = 3;
        bridge
    }

    fn pressed() -> XboxInput { XboxInput { buttons: 1 << 12, ..Default::default() } }

    #[test]
    fn late_dualsense_reserves_only_an_empty_bus_and_releases_at_exit() {
        assert!(reserve_before_launch(true, true, |_| panic!()));
        assert!(!reserve_before_launch(false, true, |_| panic!()));
        for busy in 0..4 {
            assert!(!reserve_before_launch(false, false, |slot| slot != busy));
        }
        let start = Instant::now();
        let mut bridge = Bridge::<TestPad>::default();
        bridge.sessions.insert("late".into(), game(start, FIRST));
        if reserve_before_launch(false, false, |_| true) { bridge.ensure_device(start); }
        bridge.device.as_mut().unwrap().slot = 7;
        let mut now = start;
        for id in [42, 77] {
            now += Duration::from_secs(3600);
            let off = None::<(u32, fn() -> XboxInput)>;
            assert_eq!(bridge.tick(now, Some(FIRST), off), [0; 4]);
            assert_eq!(bridge.device.as_ref().unwrap().last, XboxInput::default());
            bridge.tick(now, Some(FIRST), Some((id, pressed)));
            assert_eq!(bridge.device.as_ref().unwrap().last, XboxInput::default());
            bridge.tick(now, Some(FIRST), Some((id, XboxInput::default)));
            bridge.tick(now, Some(FIRST), Some((id, pressed)));
            assert_eq!(bridge.device.as_ref().unwrap().last, pressed());
            assert_eq!(bridge.device.as_ref().unwrap().slot, 7);
        }
        bridge.finish("late", start, false);
        bridge.tick(now, Some(FIRST), Some((77, pressed)));
        assert!(bridge.device.is_none() && bridge.control.owner.is_none());
    }

    #[test]
    fn long_setup_keeps_the_same_slot_until_renderer_exit() {
        let start = Instant::now();
        let lease = std::sync::Arc::new(());
        let mut bridge = playing(start);
        bridge.sessions.insert("first".into(), Session {
            launch: std::sync::Arc::downgrade(&lease), renderer: None, ..game(start, FIRST)
        });
        let now = start + Duration::from_secs(265);
        bridge.tick(now, None, Some((1, pressed)));
        assert_eq!(bridge.device.as_ref().unwrap().slot, 3);
        bridge.sessions.get_mut("first").unwrap().renderer = Some(FIRST);
        drop(lease);
        for away in [None, Some(SECOND), None].into_iter().cycle().take(12) {
            bridge.tick(now, away, Some((1, pressed)));
            assert_eq!(bridge.device.as_ref().unwrap().last, XboxInput::default());
            bridge.tick(now, Some(FIRST), Some((1, XboxInput::default)));
            bridge.tick(now, Some(FIRST), Some((1, pressed)));
            assert_eq!(bridge.device.as_ref().unwrap().last, pressed());
            assert_eq!(bridge.device.as_ref().unwrap().slot, 3);
        }
        bridge.finish("first", start, false);
        assert!(bridge.device.is_none());
    }

    #[test]
    fn focus_returns_after_an_app_or_an_unconverted_game_without_reenumeration() {
        let now = Instant::now();
        let mut bridge = playing(now);
        for away in [None, Some(SECOND), Some(GameProcess { pid: FIRST.pid, created: 999 })] {
            bridge.device.as_ref().unwrap().feedback.set(Some(VIBRATION));
            assert_eq!(bridge.tick(now, Some(FIRST), Some((1, pressed))), VIBRATION);
            assert_eq!(bridge.device.as_ref().unwrap().last, pressed());
            assert_eq!(bridge.tick(now, away, Some((1, || -> XboxInput { panic!("read while parked") }))), [0; 4]);
            assert_eq!(bridge.device.as_ref().unwrap().last, XboxInput::default());
            bridge.tick(now, Some(FIRST), Some((1, pressed)));
            assert_eq!(bridge.device.as_ref().unwrap().last, XboxInput::default());
            bridge.tick(now, Some(FIRST), Some((1, XboxInput::default)));
            assert_eq!(bridge.tick(now, Some(FIRST), Some((1, pressed))), [0; 4]);
            assert_eq!(bridge.device.as_ref().unwrap().last, pressed());
            assert_eq!(bridge.device.as_ref().unwrap().slot, 3);
        }
    }

    #[test]
    fn unplug_and_reconnect_with_a_new_sdl_id_keep_the_virtual_slot() {
        let now = Instant::now();
        let mut bridge = playing(now);
        bridge.tick(now, Some(FIRST), Some((1, pressed)));
        let later = now + Duration::from_secs(3600);
        for time in [now, later] {
            bridge.device.as_ref().unwrap().feedback.set(Some(VIBRATION));
            assert_eq!(bridge.tick(time, Some(FIRST), None::<(u32, fn() -> XboxInput)>), [0; 4]);
            assert_eq!(bridge.device.as_ref().unwrap().last, XboxInput::default());
        }
        bridge.tick(later, Some(FIRST), Some((12, pressed)));
        assert_eq!(bridge.device.as_ref().unwrap().last, XboxInput::default());
        bridge.tick(later, Some(FIRST), Some((12, XboxInput::default)));
        bridge.tick(later, Some(FIRST), Some((12, pressed)));
        assert_eq!(bridge.device.as_ref().unwrap().slot, 3);
        assert_eq!(bridge.device.as_ref().unwrap().last, pressed());
        bridge.finish("first", now, false);
        assert!(bridge.device.is_none() && bridge.control.owner.is_none());
    }

    #[test]
    fn a_held_trigger_or_stick_does_not_lock_unrelated_controls() {
        let mut gate = InputGate::default();
        let owner = (FIRST, 1);
        let held = XboxInput { buttons: 4, sticks: [0, -18000, 0, 0], triggers: [200, 0] };
        assert_eq!(gate.input(owner, held), XboxInput::default());
        let next = XboxInput { buttons: 5, sticks: [8000, -18000, 19000, 0], triggers: [200, 130] };
        assert_eq!(gate.input(owner, next), XboxInput { buttons: 1, sticks: [0, 0, 19000, 0], triggers: [0, 130] });
        assert!(!gate.released());
        gate.input(owner, XboxInput { sticks: [4096, -4096, 0, 0], triggers: [6, 0], ..Default::default() });
        assert!(gate.released());
        assert_eq!(gate.input(owner, held), held);
        assert_eq!(gate.input((FIRST, 8), held), XboxInput::default());
    }

    #[test]
    fn switching_between_converted_games_cannot_carry_controls_or_rumble() {
        let now = Instant::now();
        let mut bridge = playing(now);
        bridge.sessions.insert("second".into(), game(now, SECOND));
        bridge.device.as_ref().unwrap().feedback.set(Some(VIBRATION));
        assert_eq!(bridge.tick(now, Some(FIRST), Some((1, pressed))), VIBRATION);
        bridge.device.as_ref().unwrap().feedback.set(Some(VIBRATION));
        assert_eq!(bridge.tick(now, Some(SECOND), Some((1, pressed))), [0; 4]);
        assert_eq!(bridge.device.as_ref().unwrap().last, XboxInput::default());
        bridge.finish("first", now, false);
        bridge.tick(now, Some(SECOND), Some((1, XboxInput::default)));
        bridge.device.as_ref().unwrap().feedback.set(Some(VIBRATION));
        assert_eq!(bridge.tick(now, Some(SECOND), Some((1, pressed))), VIBRATION);
        assert_eq!(bridge.device.as_ref().unwrap().slot, 3);
        assert_eq!(bridge.device.as_ref().unwrap().last, pressed());
        bridge.finish("second", now, false);
        assert!(bridge.device.is_none());
        assert_eq!(bridge.rumble, [0; 4]);
    }

    #[test]
    fn a_background_session_survives_cancel_and_stale_end_but_an_abandoned_launch_expires() {
        let now = Instant::now();
        let mut bridge = Bridge::<TestPad>::default();
        bridge.sessions.insert("slow".into(), Session { renderer: None, kept: true, ..game(now, FIRST) });
        bridge.sessions.insert("pending".into(), Session { renderer: None, ..game(now, SECOND) });
        bridge.finish("slow", now, true);
        bridge.finish("slow", now - Duration::from_secs(1), false);
        bridge.tick(now + Duration::from_secs(181), None, Some((1, pressed)));
        assert!(bridge.sessions.contains_key("slow") && !bridge.sessions.contains_key("pending"));
        assert_eq!(bridge.device.as_ref().unwrap().last, XboxInput::default());
        bridge.finish("slow", now, false);
        assert!(bridge.device.is_none());
    }

    #[test]
    fn only_a_driver_failure_reopens_the_device_and_neutralizes_held_input() {
        let now = Instant::now();
        let mut bridge = playing(now);
        bridge.device.as_mut().unwrap().failed = true;
        assert_eq!(bridge.tick(now, Some(FIRST), Some((1, pressed))), [0; 4]);
        bridge.tick(now + Duration::from_millis(999), Some(FIRST), Some((1, pressed)));
        assert!(bridge.device.is_none());
        bridge.tick(now + Duration::from_secs(1), Some(FIRST), Some((1, pressed)));
        assert_eq!(bridge.device.as_ref().unwrap().last, XboxInput::default());
    }

    #[test]
    fn distinguishes_input_ownership_from_delivery() {
        assert_eq!(pad_state(false, false, false, false), "waiting for a confirmed renderer");
        assert_eq!(pad_state(true, false, false, false), "no eligible game in front");
        assert_eq!(pad_state(true, true, false, true), "another renderer is in front");
        assert_eq!(pad_state(true, true, true, false), "input active except controls held on return");
        assert_eq!(pad_state(true, true, true, true), "input gate open");
    }

    #[test]
    fn maps_face_dpad_and_axes_and_leaves_home_with_aster() {
        let axes = [1000, i16::MIN, -600, i16::MAX, -15, 32767];
        let input = XboxInput::from_sdl(|button| matches!(button, 0 | 5 | 12 | 14), |axis| axes[axis as usize]);
        assert_eq!(input.buttons, (1 << 12) | (1 << 1) | (1 << 3));
        assert_eq!(input.sticks, [1000, i16::MAX, -600, -32767]);
        assert_eq!(input.triggers, [0, 255]);
        let request = input.request(0x1234);
        assert_eq!(&request[..12], &[28, 0, 0, 0, 2, 0, 0, 0, 0x34, 0x12, 0, 0]);
        assert_eq!(&request[24..], &[0, 255, 0, 0]);
    }
}
