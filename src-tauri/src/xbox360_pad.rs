//! One wired Xbox 360 controller for the game, on the USB/IP host controller of usbip-win2.
//!
//! Aster is the USB/IP server: it listens on this PC alone, describes the pad and answers its transfers.
//! The host controller is asked to connect through its own device interface, the request libusbip's
//! vhci::attach sends (usbip-win2 include/usbip/vhci.h); no outside program takes part. Windows then
//! drives the pad with its own xusb22, so a game finds a real Xbox 360 controller.
//!
//! The wire format is the kernel's (Documentation/usb/usbip_protocol.rst); the descriptors and the report
//! are those of the Microsoft pad 045E:028E.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::Win32::System::IO::DeviceIoControl;

/// The name the host controller asks for. Aster's own: on the next start, a pad still attached under it
/// was left by an Aster that did not end properly.
const BUS_ID: &str = "360-1";
const HOST: &str = "127.0.0.1";

// usbip-win2 include/usbip/vhci.h: FILE_DEVICE_UNKNOWN, buffered, read and write access.
const fn control_code(function: u32) -> u32 { (0x22 << 16) | (3 << 14) | (function << 2) }
const PLUGOUT_HARDWARE: u32 = control_code(0x801);
const GET_IMPORTED_DEVICES: u32 = control_code(0x802);
/// One attempt: the host controller does not keep trying on its own after the connection ends.
const PLUGIN_HARDWARE_ONCE: u32 = control_code(0x806);
// ioctl::plugin_hardware: size, then the location (port, hash, busid[32], service[32], host[1025]),
// then serial[16] and the receive mode.
const PLUGIN_SIZE: usize = 1124;
const PLUGIN_BUS_ID: usize = 12;
const PLUGIN_SERVICE: usize = 44;
const PLUGIN_HOST: usize = 76;
const PLUGIN_EVENTS: usize = 1120;
// One entry of ioctl::get_imported_devices, after the leading size.
const IMPORTED_SIZE: usize = 1132;
const IMPORTED_BUS_ID: usize = 8;
const IMPORTED_HOST: usize = 72;

const DEVICE: [u8; 18] = [0x12, 0x01, 0x00, 0x02, 0xff, 0xff, 0xff, 0x08, 0x5e, 0x04, 0x8e, 0x02, 0x14, 0x01, 0x01, 0x02, 0x03, 0x01];
const CONFIGURATION: [u8; 153] = [
    0x09, 0x02, 0x99, 0x00, 0x04, 0x01, 0x00, 0xa0, 0xfa,
    // The controller: reports in on 0x81, vibration and the ring of light out on 0x01.
    0x09, 0x04, 0x00, 0x00, 0x02, 0xff, 0x5d, 0x01, 0x00,
    0x11, 0x21, 0x00, 0x01, 0x01, 0x25, 0x81, 0x14, 0x00, 0x00, 0x00, 0x00, 0x13, 0x01, 0x08, 0x00, 0x00,
    0x07, 0x05, 0x81, 0x03, 0x20, 0x00, 0x04,
    0x07, 0x05, 0x01, 0x03, 0x20, 0x00, 0x08,
    // The headset.
    0x09, 0x04, 0x01, 0x00, 0x04, 0xff, 0x5d, 0x03, 0x00,
    0x1b, 0x21, 0x00, 0x01, 0x01, 0x01, 0x82, 0x40, 0x01, 0x02, 0x20, 0x16, 0x83, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x16, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x07, 0x05, 0x82, 0x03, 0x20, 0x00, 0x02,
    0x07, 0x05, 0x02, 0x03, 0x20, 0x00, 0x04,
    0x07, 0x05, 0x83, 0x03, 0x20, 0x00, 0x40,
    0x07, 0x05, 0x03, 0x03, 0x20, 0x00, 0x10,
    0x09, 0x04, 0x02, 0x00, 0x01, 0xff, 0x5d, 0x02, 0x00,
    0x09, 0x21, 0x00, 0x01, 0x01, 0x22, 0x84, 0x07, 0x00,
    0x07, 0x05, 0x84, 0x03, 0x20, 0x00, 0x10,
    // The console's security handshake; Windows never asks for it.
    0x09, 0x04, 0x03, 0x00, 0x00, 0xff, 0xfd, 0x13, 0x04,
    0x06, 0x41, 0x00, 0x01, 0x01, 0x03,
];
const STRINGS: [&str; 4] = [
    "\u{a9}Microsoft Corporation",
    "Controller",
    "0000000",
    "Xbox Security Method 3, Version 1.00, \u{a9} 2005 Microsoft Corporation. All rights reserved.",
];
/// What the pad answers when xusb22 asks what it can report: every button and both sticks at full range.
const CAPABILITIES: [u8; 20] = [0x00, 0x14, 0xff, 0xf7, 0xff, 0xff, 0xff, 0x7f, 0xff, 0x7f, 0xff, 0x7f, 0xff, 0x7f, 0, 0, 0, 0, 0, 0];

const SUBMIT: u32 = 1;
const UNLINK: u32 = 2;
const RET_SUBMIT: u32 = 3;
const RET_UNLINK: u32 = 4;
// Linux error numbers, as the protocol carries them.
const STALL: i32 = -32;
const UNLINKED: i32 = -104;

static CLASSIC: AtomicBool = AtomicBool::new(false);

/// Reads which pad the player chose for this game (Properties, «Controller type»), for the pad about to be made.
pub(crate) fn choose(app: &tauri::AppHandle, id: &str) {
    let classic = classic(app, id);
    let usable = classic && crate::controller_drivers::usable(crate::controller_drivers::Kind::Xbox360);
    // A choice kept from another PC, or a driver removed since: the game still gets a pad.
    if classic && !usable {
        crate::log::warn("virtual Xbox 360 pad: chosen for this game, but its driver is not installed; using the Xbox One pad");
    }
    CLASSIC.store(usable, Ordering::Release);
}

fn classic(app: &tauri::AppHandle, id: &str) -> bool {
    use tauri::Manager;
    let state = app.state::<crate::store::AppState>();
    let user = state.user.lock().unwrap_or_else(|error| error.into_inner());
    user.settings.aster.as_ref()
        .and_then(|prefs| prefs.get("gameXboxPadType")).and_then(|games| games.get(id))
        .and_then(serde_json::Value::as_str) == Some("xbox360")
}

/// The player chose the 360 pad for this game, and it can be made.
pub(crate) fn chosen(app: &tauri::AppHandle, id: &str) -> bool {
    classic(app, id) && crate::controller_drivers::usable(crate::controller_drivers::Kind::Xbox360)
}

pub(crate) fn wanted() -> bool { CLASSIC.load(Ordering::Acquire) }

fn be32(bytes: &[u8]) -> u32 { u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) }

fn report(buttons: u16, sticks: [i16; 4], triggers: [u8; 2]) -> [u8; 20] {
    let mut bytes = [0u8; 20];
    bytes[1] = 0x14;
    bytes[2..4].copy_from_slice(&buttons.to_le_bytes());
    bytes[4..6].copy_from_slice(&triggers);
    for (target, axis) in bytes[6..14].chunks_exact_mut(2).zip(sticks) { target.copy_from_slice(&axis.to_le_bytes()); }
    bytes
}

fn string_descriptor(index: u8) -> Option<Vec<u8>> {
    if index == 0 { return Some(vec![4, 3, 0x09, 0x04]); }
    let text: Vec<u8> = STRINGS.get(usize::from(index) - 1)?.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut bytes = vec![(text.len() + 2) as u8, 3];
    bytes.extend(text);
    Some(bytes)
}

/// The answer to a request on the control endpoint: the data to return, or None for a request the pad refuses.
fn control(setup: [u8; 8], configuration: &mut u8) -> Option<Vec<u8>> {
    let (kind, request, value, length) = (setup[0], setup[1], u16::from_le_bytes([setup[2], setup[3]]),
        usize::from(u16::from_le_bytes([setup[6], setup[7]])));
    let mut data = match (kind, request) {
        (0x80, 0x06) => match (value >> 8, value as u8) {
            (1, _) => DEVICE.to_vec(),
            (2, _) => CONFIGURATION.to_vec(),
            (3, index) => string_descriptor(index)?,
            // No high-speed variant, no Microsoft OS descriptor: a full-speed pad refuses both.
            _ => return None,
        },
        (0x80..=0x82, 0x00) => vec![0, 0],
        (0x80, 0x08) => vec![*configuration],
        (0x81, 0x0a) => vec![0],
        (0x00, 0x09) => { *configuration = value as u8; Vec::new() }
        // Set interface, clear or set a feature: nothing to change on this pad.
        (0x00..=0x02, 0x01 | 0x03) | (0x01, 0x0b) => Vec::new(),
        (0xc1, 0x01) if value == 0x0100 => CAPABILITIES.to_vec(),
        _ => return None,
    };
    data.truncate(length);
    Some(data)
}

struct Wire {
    stream: Option<TcpStream>,
    /// Reads of the report endpoint the host is waiting on: a real pad answers only when something changed.
    waiting: VecDeque<u32>,
    /// Reads of the endpoints this pad never has data for; kept so each can be cancelled by the host.
    parked: Vec<u32>,
    report: [u8; 20],
    sent: Option<[u8; 20]>,
    rumble: Option<[u8; 2]>,
    closed: bool,
}

type Shared = Arc<Mutex<Wire>>;

fn reply(stream: &mut TcpStream, command: u32, sequence: u32, status: i32, data: &[u8], length: usize) -> io::Result<()> {
    let mut bytes = [0u8; 48];
    bytes[..4].copy_from_slice(&command.to_be_bytes());
    bytes[4..8].copy_from_slice(&sequence.to_be_bytes());
    bytes[20..24].copy_from_slice(&status.to_be_bytes());
    if command == RET_SUBMIT { bytes[24..28].copy_from_slice(&(length as u32).to_be_bytes()); }
    let mut packet = bytes.to_vec();
    packet.extend_from_slice(data);
    stream.write_all(&packet)
}

/// OP_REQ_IMPORT for our bus id, answered with the pad as a Linux server would describe it.
fn import(stream: &mut TcpStream) -> io::Result<()> {
    let mut request = [0u8; 40];
    stream.read_exact(&mut request)?;
    let bus = request[8..].split(|byte| *byte == 0).next().unwrap_or_default();
    let refused = || io::Error::new(io::ErrorKind::InvalidData, "not an import request for this pad");
    if u16::from_be_bytes([request[2], request[3]]) != 0x8003 || bus != BUS_ID.as_bytes() { return Err(refused()); }
    let mut answer = vec![0u8; 320];
    answer[..2].copy_from_slice(&request[..2]);
    answer[2..4].copy_from_slice(&0x0003u16.to_be_bytes());
    let path = b"/sys/devices/platform/aster/usb1/1-1";
    answer[8..8 + path.len()].copy_from_slice(path);
    answer[264..264 + BUS_ID.len()].copy_from_slice(BUS_ID.as_bytes());
    answer[296..300].copy_from_slice(&1u32.to_be_bytes());
    answer[300..304].copy_from_slice(&2u32.to_be_bytes());
    // Full speed, like the wired pad.
    answer[304..308].copy_from_slice(&2u32.to_be_bytes());
    answer[308..310].copy_from_slice(&0x045eu16.to_be_bytes());
    answer[310..312].copy_from_slice(&0x028eu16.to_be_bytes());
    answer[312..314].copy_from_slice(&0x0114u16.to_be_bytes());
    // Class, subclass, protocol, current configuration, configurations, interfaces.
    answer[314..320].copy_from_slice(&[0xff, 0xff, 0xff, 0, 1, 4]);
    stream.write_all(&answer)
}

fn serve(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    import(&mut stream)?;
    stream.set_read_timeout(None)?;
    shared.lock().unwrap_or_else(|error| error.into_inner()).stream = Some(stream.try_clone()?);
    let mut configuration = 0;
    loop {
        let mut header = [0u8; 48];
        stream.read_exact(&mut header)?;
        let (command, sequence, incoming, endpoint) = (be32(&header), be32(&header[4..]), be32(&header[12..]) == 1, be32(&header[16..]));
        let mut wire;
        match command {
            SUBMIT => {
                let length = be32(&header[24..]) as usize;
                if length > 4096 { return Err(io::Error::new(io::ErrorKind::InvalidData, "transfer too large")); }
                let mut data = vec![0u8; if incoming { 0 } else { length }];
                stream.read_exact(&mut data)?;
                wire = shared.lock().unwrap_or_else(|error| error.into_inner());
                let Some(out) = wire.stream.as_mut() else { return Ok(()); };
                match (endpoint, incoming) {
                    (0, _) => {
                        let setup: [u8; 8] = header[40..48].try_into().unwrap_or_default();
                        match control(setup, &mut configuration) {
                            Some(answer) if incoming => reply(out, RET_SUBMIT, sequence, 0, &answer, answer.len())?,
                            Some(_) => reply(out, RET_SUBMIT, sequence, 0, &[], length)?,
                            None => reply(out, RET_SUBMIT, sequence, STALL, &[], 0)?,
                        }
                    }
                    (1, true) => {
                        let current = wire.report;
                        if wire.sent == Some(current) { wire.waiting.push_back(sequence); } else {
                            wire.sent = Some(current);
                            let out = wire.stream.as_mut().ok_or(io::ErrorKind::NotConnected)?;
                            reply(out, RET_SUBMIT, sequence, 0, &current, current.len())?;
                        }
                    }
                    (_, true) => wire.parked.push(sequence),
                    (target, false) => {
                        // Vibration: 00 08 00 <large motor> <small motor>.
                        if target == 1 && data.len() >= 5 && data[..2] == [0x00, 0x08] { wire.rumble = Some([data[3], data[4]]); }
                        let out = wire.stream.as_mut().ok_or(io::ErrorKind::NotConnected)?;
                        reply(out, RET_SUBMIT, sequence, 0, &[], length)?;
                    }
                }
            }
            UNLINK => {
                let target = be32(&header[20..]);
                wire = shared.lock().unwrap_or_else(|error| error.into_inner());
                let before = wire.waiting.len() + wire.parked.len();
                wire.waiting.retain(|pending| *pending != target);
                wire.parked.retain(|pending| *pending != target);
                // Still waiting here: it is cancelled. Otherwise its answer is already on the way.
                let status = if wire.waiting.len() + wire.parked.len() < before { UNLINKED } else { 0 };
                let out = wire.stream.as_mut().ok_or(io::ErrorKind::NotConnected)?;
                reply(out, RET_UNLINK, sequence, status, &[], 0)?;
            }
            _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "unknown USB/IP command")),
        }
        drop(wire);
    }
}

fn open_host_controller() -> io::Result<OwnedHandle> {
    let path = crate::controller_drivers::interface_path(crate::controller_drivers::Kind::Xbox360)
        .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "Xbox 360 controller driver not found"))?;
    let handle = unsafe { CreateFileW(path.as_ptr(), GENERIC_READ | GENERIC_WRITE,
        FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut()) };
    if handle == INVALID_HANDLE_VALUE { return Err(io::Error::last_os_error()); }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn request(handle: &OwnedHandle, code: u32, buffer: &mut [u8], input: usize, output: usize) -> io::Result<usize> {
    let mut written = 0;
    let pointer = buffer.as_mut_ptr();
    let ok = unsafe { DeviceIoControl(handle.as_raw_handle(), code, pointer.cast(), input as u32,
        if output == 0 { null_mut() } else { pointer.cast() }, output as u32, &mut written, null_mut()) };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(written as usize) }
}

fn detach(handle: &OwnedHandle, port: i32) -> io::Result<()> {
    let mut buffer = [0u8; 8];
    buffer[..4].copy_from_slice(&8u32.to_le_bytes());
    buffer[4..].copy_from_slice(&port.to_le_bytes());
    request(handle, PLUGOUT_HARDWARE, &mut buffer, 8, 0).map(|_| ())
}

fn field(bytes: &[u8]) -> &[u8] { bytes.split(|byte| *byte == 0).next().unwrap_or_default() }

/// A pad of ours that an earlier Aster left attached (it ended without detaching) is taken away first.
fn remove_leftovers(handle: &OwnedHandle) {
    let mut buffer = vec![0u8; 4 + 32 * IMPORTED_SIZE];
    buffer[..4].copy_from_slice(&((4 + IMPORTED_SIZE) as u32).to_le_bytes());
    let length = buffer.len();
    let Ok(written) = request(handle, GET_IMPORTED_DEVICES, &mut buffer, 4, length) else { return; };
    for device in buffer[4..written.clamp(4, length)].chunks_exact(IMPORTED_SIZE) {
        let port = i32::from_le_bytes([device[0], device[1], device[2], device[3]]);
        if port > 0 && field(&device[IMPORTED_BUS_ID..IMPORTED_BUS_ID + 32]) == BUS_ID.as_bytes()
            && field(&device[IMPORTED_HOST..]) == HOST.as_bytes() {
            let removed = detach(handle, port).is_ok();
            crate::log::info(&format!("virtual Xbox 360 pad: one left attached by an earlier session, removed={removed}"));
        }
    }
}

pub(crate) struct Pad {
    handle: OwnedHandle,
    port: i32,
    shared: Shared,
    last: Option<[u8; 20]>,
}

impl Pad {
    pub(crate) fn open() -> io::Result<Self> {
        let handle = open_host_controller()?;
        remove_leftovers(&handle);
        let listener = TcpListener::bind((HOST, 0))?;
        let service = listener.local_addr()?.port().to_string();
        listener.set_nonblocking(true)?;
        let shared: Shared = Arc::new(Mutex::new(Wire { stream: None, waiting: VecDeque::new(), parked: Vec::new(),
            report: report(0, [0; 4], [0; 2]), sent: None, rumble: None, closed: false }));
        let server = shared.clone();
        std::thread::Builder::new().name("xbox360-usbip".into()).spawn(move || {
            // Only the host controller is expected, right after it is asked; nobody else is waited for.
            let started = Instant::now();
            let stream = loop {
                match listener.accept() {
                    Ok((stream, peer)) if peer.ip().is_loopback() => break Some(stream),
                    Ok(_) => {}
                    Err(error) if error.kind() != io::ErrorKind::WouldBlock => break None,
                    Err(_) => {}
                }
                if started.elapsed() > Duration::from_secs(15) || server.lock().unwrap_or_else(|error| error.into_inner()).closed { break None; }
                std::thread::sleep(Duration::from_millis(10));
            };
            drop(listener);
            let ended = stream.ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "the host controller did not connect"))
                .and_then(|stream| { stream.set_nonblocking(false)?; serve(stream, &server) });
            let mut wire = server.lock().unwrap_or_else(|error| error.into_inner());
            if let (Err(error), false) = (&ended, wire.closed) {
                crate::log::warn(&format!("virtual Xbox 360 pad: connection ended: {}", error.kind()));
            }
            wire.closed = true;
            wire.stream = None;
        })?;
        let mut plug = vec![0u8; PLUGIN_SIZE];
        plug[..4].copy_from_slice(&(PLUGIN_SIZE as u32).to_le_bytes());
        plug[PLUGIN_BUS_ID..PLUGIN_BUS_ID + BUS_ID.len()].copy_from_slice(BUS_ID.as_bytes());
        plug[PLUGIN_SERVICE..PLUGIN_SERVICE + service.len()].copy_from_slice(service.as_bytes());
        plug[PLUGIN_HOST..PLUGIN_HOST + HOST.len()].copy_from_slice(HOST.as_bytes());
        // Small, frequent transfers: the driver's low-latency receive mode.
        plug[PLUGIN_EVENTS] = 1;
        // Answered once the host controller has connected, imported the pad and plugged it in.
        let attached = request(&handle, PLUGIN_HARDWARE_ONCE, &mut plug, PLUGIN_SIZE, 8).and_then(|written| {
            let port = i32::from_le_bytes([plug[4], plug[5], plug[6], plug[7]]);
            if written == 8 && port > 0 { Ok(port) } else { Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected answer from the host controller")) }
        });
        match attached {
            Ok(port) => {
                crate::log::info(&format!("virtual Xbox 360 pad: attached to the USB/IP host controller, port {port}"));
                Ok(Self { handle, port, shared, last: None })
            }
            Err(error) => {
                shared.lock().unwrap_or_else(|error| error.into_inner()).closed = true;
                Err(error)
            }
        }
    }

    /// The game's newest vibration request, large and small motor, if one arrived since the last call.
    pub(crate) fn rumble(&self) -> Option<[u8; 2]> {
        self.shared.lock().unwrap_or_else(|error| error.into_inner()).rumble.take()
    }

    /// True when the pad's state changed. `buttons` are XInput's own bits, the sticks point up and right.
    pub(crate) fn submit(&mut self, buttons: u16, sticks: [i16; 4], triggers: [u8; 2]) -> io::Result<bool> {
        let next = report(buttons, sticks, triggers);
        let mut wire = self.shared.lock().unwrap_or_else(|error| error.into_inner());
        if wire.closed { return Err(io::ErrorKind::ConnectionAborted.into()); }
        if self.last == Some(next) { return Ok(false); }
        self.last = Some(next);
        wire.report = next;
        if let Some(sequence) = wire.waiting.pop_front() {
            wire.sent = Some(next);
            let out = wire.stream.as_mut().ok_or(io::ErrorKind::NotConnected)?;
            reply(out, RET_SUBMIT, sequence, 0, &next, next.len())?;
        }
        Ok(true)
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        let mut wire = self.shared.lock().unwrap_or_else(|error| error.into_inner());
        wire.closed = true;
        let stream = wire.stream.take();
        drop(wire);
        let detached = detach(&self.handle, self.port);
        // Closing the connection ends the server thread, and the pad too should the request have failed.
        if let Some(stream) = stream { let _ = stream.shutdown(Shutdown::Both); }
        crate::log::info(&format!("virtual Xbox 360 pad: detached from port {}, ok={}", self.port, detached.is_ok()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors_are_consistent_and_the_report_is_xusb() {
        assert_eq!(usize::from(u16::from_le_bytes([CONFIGURATION[2], CONFIGURATION[3]])), CONFIGURATION.len());
        let mut at = 0;
        let (mut interfaces, mut endpoints) = (0, 0);
        while at < CONFIGURATION.len() {
            match CONFIGURATION[at + 1] { 4 => interfaces += 1, 5 => endpoints += 1, _ => {} }
            at += usize::from(CONFIGURATION[at]);
        }
        assert_eq!((at, interfaces, endpoints), (CONFIGURATION.len(), 4, 7));
        assert_eq!(report(0x1001, [1, -2, 3, -4], [5, 6]),
            [0, 0x14, 0x01, 0x10, 5, 6, 1, 0, 0xfe, 0xff, 3, 0, 0xfc, 0xff, 0, 0, 0, 0, 0, 0]);
        let mut configuration = 0;
        assert_eq!(control([0x80, 6, 0, 1, 0, 0, 8, 0], &mut configuration).unwrap(), DEVICE[..8]);
        assert_eq!(control([0x80, 6, 0, 3, 0, 0, 255, 0], &mut configuration).unwrap(), [4, 3, 9, 4]);
        assert!(control([0x80, 6, 0xee, 3, 0, 0, 18, 0], &mut configuration).is_none());
        assert!(control([0, 9, 1, 0, 0, 0, 0, 0], &mut configuration).unwrap().is_empty());
        assert_eq!(configuration, 1);
        assert_eq!(control_code(0x806), 0x0022_e018);
    }
}
