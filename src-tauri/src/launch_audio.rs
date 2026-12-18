//! Temporary attenuation belongs to an independent helper, never to the curtain thread.
//! Session channel gains can persist in Windows. The helper owns every write, holds the
//! original COM session and restores on EOF (including parent death) or a lapsed heartbeat.
//! Neither endpoint volume nor the user's session volume/mute is ever written.
use std::{
    io::{BufRead, Write},
    os::windows::{io::{FromRawHandle, OwnedHandle}, process::CommandExt},
    process::{Command, Stdio},
    ptr::null,
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{HRESULT, Interface},
    Win32::{
        Media::Audio::{eRender, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2,
            IChannelAudioVolume, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE},
        System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED},
    },
};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ALREADY_EXISTS},
    System::Threading::{CreateMutexW, CREATE_NO_WINDOW},
};

const PULSE: Duration = Duration::from_millis(300);
const EXPIRE: Duration = Duration::from_secs(2);
const FADE: Duration = Duration::from_millis(390);
const HELD: f32 = 0.001; // -60 dB, never a mute.

fn seek_delay(age: Duration, scan: Duration) -> Duration {
    // The first scan is immediate. Limit the cost of looking for a late session on
    // machines with many render devices, then stop enumerating entirely once held.
    let interval = if age < Duration::from_secs(2) { 12 } else { 28 };
    Duration::from_millis(interval).max((scan * 3).min(Duration::from_millis(80)))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Target { pid: u32, birth: u64 }

impl Target {
    fn valid(self) -> bool { self.pid > 4 && self.pid != std::process::id() && self.birth != 0 }
    fn live(self) -> bool {
        self.valid() && crate::launch_curtain::live_process_creation(self.pid) == Some(self.birth)
    }
}

/// The curtain supplies only a confirmed game created by this launch, never a resume or a client.
#[derive(Default)]
pub(crate) struct Duck {
    sender: Option<SyncSender<Target>>,
    last: Option<(Target, Instant)>,
    released: bool,
}

impl Duck {
    pub(crate) fn track(&mut self, pid: u32, birth: u64) {
        let target = Target { pid, birth };
        if self.released || !target.valid()
            || self.last.is_some_and(|(previous, at)| previous == target && at.elapsed() < PULSE) {
            return;
        }
        if self.sender.is_none() {
            let (tx, rx) = mpsc::sync_channel(1);
            if thread::Builder::new().name("launch-audio".into()).spawn(move || supervise(rx)).is_err() {
                self.release();
                return;
            }
            self.sender = Some(tx);
        }
        if let Some(tx) = &self.sender {
            match tx.try_send(target) {
                Ok(()) => self.last = Some((target, Instant::now())),
                Err(mpsc::TrySendError::Full(_)) => (),
                Err(mpsc::TrySendError::Disconnected(_)) => self.release(),
            }
        }
    }

    pub(crate) fn release(&mut self) {
        self.released = true;
        self.sender.take();
    }
}

impl Drop for Duck {
    fn drop(&mut self) { self.release(); }
}

fn supervise(rx: Receiver<Target>) {
    let Ok(mut target) = rx.recv() else { return };
    let Ok(exe) = std::env::current_exe() else { return };
    let Ok(mut child) = Command::new(exe).arg("--launch-audio").creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return };
    if let Some(mut pipe) = child.stdin.take() {
        loop {
            // Do not attenuate after a fast handoff that finished while the child started.
            match rx.try_recv() {
                Ok(latest) => target = latest,
                Err(mpsc::TryRecvError::Disconnected) => break,
                Err(mpsc::TryRecvError::Empty) => (),
            }
            if writeln!(pipe, "{} {}", target.pid, target.birth).is_err() { break; }
            let Ok(latest) = rx.recv_timeout(EXPIRE) else { break };
            target = latest;
        }
    }
    let _ = child.wait();
}

fn parse(line: &str) -> Option<Target> {
    let (pid, birth) = line.split_once(' ')?;
    let target = Target { pid: pid.parse().ok()?, birth: birth.parse().ok()? };
    target.valid().then_some(target)
}

fn claim(target: Target) -> Option<OwnedHandle> {
    // A second curtain must never take an already attenuated level as its baseline.
    let key: Vec<u16> = format!(r"Local\Aster.LaunchAudio.{}.{}", target.pid, target.birth)
        .encode_utf16().chain([0]).collect();
    unsafe {
        let handle = CreateMutexW(null(), 0, key.as_ptr());
        if handle.is_null() { return None; }
        let busy = GetLastError() == ERROR_ALREADY_EXISTS;
        let guard = OwnedHandle::from_raw_handle(handle);
        (!busy).then_some(guard)
    }
}

fn instance(control: &IAudioSessionControl2) -> Option<String> {
    unsafe {
        let id = control.GetSessionInstanceIdentifier().ok()?;
        if id.is_null() { return None; }
        let text = id.to_string().ok();
        CoTaskMemFree(Some(id.0.cast()));
        text.filter(|s| !s.is_empty())
    }
}

fn owns(control: &IAudioSessionControl2, pid: u32) -> bool {
    let mut actual = 0;
    unsafe {
        // AUDCLNT_S_NO_SINGLE_PROCESS is success too. Only S_OK proves an exclusive owner.
        (control.vtable().GetProcessId)(control.as_raw(), &mut actual) == HRESULT(0)
            && actual == pid && control.IsSystemSoundsSession() == HRESULT(1)
    }
}

fn valid_levels(values: &[f32]) -> bool {
    (1..=32).contains(&values.len()) && values.iter().all(|v| (0.0..=1.0).contains(v))
}

// A changed channel no longer belongs to us. Restore the others without changing its new value.
fn adjusted(original: &[f32], expected: &[f32], current: &[f32], gain: f32) -> Option<Vec<f32>> {
    if original.len() != expected.len() || original.len() != current.len() || !valid_levels(current)
        || !valid_levels(original) || !valid_levels(expected) || !(HELD..=1.).contains(&gain) {
        return None;
    }
    Some(original.iter().zip(expected).zip(current).map(|((&base, &last), &now)| {
        if now == last { base * gain } else { now }
    }).collect())
}

fn gain_at(elapsed: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / FADE.as_secs_f32()).min(1.);
    if t >= 1. { return 1.; }
    HELD + (1. - HELD) * t * t * (3. - 2. * t)
}

struct Session {
    control: IAudioSessionControl2,
    volume: ISimpleAudioVolume,
    channels: IChannelAudioVolume,
    id: String,
    target: Target,
    original: Vec<f32>,
    expected: Vec<f32>,
    dirty: bool,
}

impl Session {
    fn find(devices: &IMMDeviceEnumerator, target: Target) -> Option<Self> {
        let mut found = None;
        unsafe {
            let outputs = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).ok()?;
            for d in 0..outputs.GetCount().ok()? {
                let device = outputs.Item(d).ok()?;
                let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).ok()?;
                let sessions = manager.GetSessionEnumerator().ok()?;
                for n in 0..sessions.GetCount().ok()? {
                    let item = sessions.GetSession(n).ok()?;
                    if item.GetState().ok()? != AudioSessionStateActive { continue; }
                    let control = item.cast::<IAudioSessionControl2>().ok()?;
                    if !owns(&control, target.pid) { continue; }
                    if found.is_some() { return None; }
                    let volume = item.cast::<ISimpleAudioVolume>().ok()?;
                    if volume.GetMute().ok()?.as_bool() || volume.GetMasterVolume().ok()? <= 0. { return None; }
                    let channels = item.cast::<IChannelAudioVolume>().ok()?;
                    let count = channels.GetChannelCount().ok()?;
                    if !(1..=32).contains(&count) { return None; }
                    let mut original = vec![0.; count as usize];
                    channels.GetAllVolumes(&mut original).ok()?;
                    if !valid_levels(&original) || original.iter().all(|&v| v == 0.) { return None; }
                    found = Some(Self { id: instance(&control)?, control, volume, channels, target,
                        expected: original.clone(), original, dirty: false });
                }
            }
        }
        found
    }

    fn active(&self) -> bool {
        self.target.live() && unsafe {
            self.control.GetState().ok() == Some(AudioSessionStateActive)
                && self.volume.GetMute().is_ok_and(|v| !v.as_bool())
                && self.volume.GetMasterVolume().is_ok_and(|v| v > 0.)
        }
    }

    fn read(&self) -> Option<Vec<f32>> {
        if !owns(&self.control, self.target.pid) || instance(&self.control).as_deref() != Some(self.id.as_str()) {
            return None;
        }
        let mut current = vec![0.; self.original.len()];
        unsafe { self.channels.GetAllVolumes(&mut current) }.ok()?;
        valid_levels(&current).then_some(current)
    }

    fn write(&mut self, gain: f32) -> bool {
        let Some(now) = self.read() else { return false };
        if now != self.expected { return false; }
        let Some(next) = adjusted(&self.original, &self.expected, &now, gain) else { return false };
        if unsafe { self.channels.SetAllVolumes(&next, null()) }.is_err() { return false; }
        self.expected = next;
        self.dirty = gain != 1.;
        true
    }

    fn fade(&mut self) {
        let start = Instant::now();
        while self.dirty && self.active() {
            let gain = gain_at(start.elapsed());
            if !self.write(gain) || !self.dirty { break; }
            thread::sleep(Duration::from_millis(15));
        }
    }

    fn restore(&mut self) -> bool {
        if !self.dirty { return true; }
        // Keep using the exact retained session even if it just stopped rendering.
        // Never rediscover by PID or apply a snapshot to a replacement session.
        let Some(now) = self.read() else { return false };
        let Some(next) = adjusted(&self.original, &self.expected, &now, 1.) else { return false };
        for (i, (&old, &new)) in now.iter().zip(&next).enumerate() {
            if old != new && unsafe { self.channels.SetChannelVolume(i as u32, new, null()) }.is_err() {
                return false;
            }
        }
        self.dirty = false;
        true
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        for _ in 0..3 {
            if self.restore() { return; }
            thread::sleep(Duration::from_millis(18));
        }
    }
}

fn guard(devices: &IMMDeviceEnumerator, rx: Receiver<Target>) {
    let Ok(mut target) = rx.recv_timeout(EXPIRE) else { return };
    let Some(mut _lock) = claim(target) else { return };
    let mut last = Instant::now();
    let mut seeking = last;
    let mut held: Option<Session> = None;
    let mut relinquished = false;
    loop {
        if last.elapsed() >= EXPIRE { break; }
        let scan = Instant::now();
        if !relinquished {
            if !target.live() {
                held.take();
                relinquished = true;
            } else if let Some(session) = &held {
                if !session.active() || session.read().as_ref() != Some(&session.expected) {
                    held.take();
                    relinquished = true;
                }
            } else if let Some(mut session) = Session::find(devices, target) {
                // Enumeration can outlast the curtain. Discard a superseded candidate.
                match rx.try_recv() {
                    Ok(next) => {
                        last = Instant::now();
                        if next != target {
                            let Some(lock) = claim(next) else { break; };
                            _lock = lock;
                            target = next;
                            seeking = last;
                            continue;
                        }
                    }
                    Err(mpsc::TryRecvError::Disconnected) => break,
                    Err(mpsc::TryRecvError::Empty) => (),
                }
                if !session.active() || !session.write(HELD) { break; }
                held = Some(session);
            }
        }
        let delay = if held.is_some() || relinquished { PULSE } else { seek_delay(seeking.elapsed(), scan.elapsed()) };
        match rx.recv_timeout(delay) {
            Ok(next) => {
                last = Instant::now();
                if next != target {
                    held.take();
                    let Some(lock) = claim(next) else { break; };
                    _lock = lock;
                    target = next;
                    seeking = last;
                    relinquished = false;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => (),
        }
    }
    if let Some(mut session) = held { session.fade(); }
}

pub fn watch_launch_audio() {
    if !crate::shell_ready::same_executable_parent() { return; }
    let (tx, rx) = mpsc::sync_channel(1);
    if thread::Builder::new().name("launch-watch".into()).spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break; };
            let Some(target) = parse(&line) else { break; };
            if tx.send(target).is_err() { break; }
        }
    }).is_err() { return; }
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() { return; }
        if let Ok(devices) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) {
            guard(&devices, rx);
        }
        CoUninitialize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeking_starts_fast_and_backs_off_on_slow_devices() {
        let ms = Duration::from_millis;
        assert_eq!(seek_delay(ms(0), ms(1)), ms(12));
        assert_eq!(seek_delay(ms(2000), ms(1)), ms(28));
        assert_eq!(seek_delay(ms(0), ms(13)), ms(39));
        assert_eq!(seek_delay(ms(0), ms(200)), ms(80));
    }

    #[test]
    fn only_a_valid_pid_and_exact_birth_are_accepted() {
        for line in ["", "4 99", "123", "123 0", "0 55", "-1 2", "7 1 4", "1 tmp"] {
            assert_eq!(parse(line), None);
        }
        assert_eq!(parse(&format!("{} 202", std::process::id())), None);
        let pid = if std::process::id() == 4211 { 4212 } else { 4211 };
        assert_eq!(parse(&format!("{pid} 6789")), Some(Target { pid, birth: 6789 }));
    }

    #[test]
    fn release_is_terminal_idempotent_and_nonblocking() {
        let (sender, rx) = mpsc::sync_channel(1);
        let mut d = Duck { sender: Some(sender), ..Duck::default() };
        d.release();
        d.release();
        d.track(1000, 1000);
        assert!(d.sender.is_none());
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn drop_also_closes_the_heartbeat_channel() {
        let (sender, rx) = mpsc::sync_channel(1);
        drop(Duck { sender: Some(sender), ..Duck::default() });
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn fade_matches_the_curtain_and_preserves_surround_balance_and_silent_channels() {
        let original = [0., 0.1, 0.25, 0.75, 0.4, 1., 0.83, 0.5];
        let mut levels = adjusted(&original, &original, &original, HELD).unwrap();
        assert_eq!(levels[5], HELD);
        for ms in 0..=390 {
            let gain = gain_at(Duration::from_millis(ms));
            let next = adjusted(&original, &levels, &levels, gain).unwrap();
            assert!(next[5] >= levels[5] && next[5] <= 1.);
            assert_eq!(next[0], 0.);
            assert_eq!(next[2], next[5] * 0.25);
            levels = next;
        }
        assert_eq!(levels, original);
        assert_eq!(gain_at(Duration::from_secs(3)), 1.);
    }

    #[test]
    fn manual_channel_changes_win_even_during_release() {
        let original = [0.8, 0.6, 0.4];
        let last = adjusted(&original, &original, &original, HELD).unwrap();
        let now = [0., last[1], 0.75];
        assert_eq!(adjusted(&original, &last, &now, 1.).unwrap(), [0., 0.6, 0.75]);
        assert_eq!(adjusted(&original, &last, &now[..2], 1.), None);
        assert_eq!(adjusted(&original, &last, &[0., f32::NAN, 1.], 1.), None);
        assert_eq!(adjusted(&original, &last, &now, 0.), None);
    }
}
