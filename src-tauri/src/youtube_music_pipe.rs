use std::{
    ffi::OsStr,
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    os::windows::{ffi::OsStrExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
    path::Path,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use windows_sys::Win32::{
    Foundation::{SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT},
    Security::SECURITY_ATTRIBUTES,
    System::{
        Pipes::CreatePipe,
        Threading::{
            CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList,
            UpdateProcThreadAttribute, WaitForSingleObject, EXTENDED_STARTUPINFO_PRESENT,
            PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESHOWWINDOW, STARTUPINFOEXW,
        },
    },
    UI::WindowsAndMessaging::SW_SHOWMINNOACTIVE,
};

const MAX_MESSAGE: u64 = 1024 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);

struct Attributes(Vec<usize>);

impl Attributes {
    fn new(handles: &mut [HANDLE]) -> io::Result<Self> {
        let mut size = 0;
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        let mut allocation = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        let pointer = allocation.as_mut_ptr().cast();
        if unsafe { InitializeProcThreadAttributeList(pointer, 1, 0, &mut size) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut attributes = Self(allocation);
        if unsafe {
            UpdateProcThreadAttribute(
                attributes.0.as_mut_ptr().cast(), 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_mut_ptr().cast(), std::mem::size_of_val(handles), null_mut(), null(),
            )
        } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(attributes)
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write) = (null_mut(), null_mut());
    let security = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    if unsafe { CreatePipe(&mut read, &mut write, &security, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // On success CreatePipe supplied two independently owned handles.
    Ok(unsafe { (OwnedHandle::from_raw_handle(read), OwnedHandle::from_raw_handle(write)) })
}

fn keep_in_parent(handle: &OwnedHandle) -> io::Result<()> {
    if unsafe { SetHandleInformation(handle.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

pub struct BrowserPipe {
    process: OwnedHandle,
    input: File,
    replies: Receiver<Value>,
    sequence: u32,
}

impl BrowserPipe {
    pub fn open(browser: &Path, profile: &Path, url: &str) -> io::Result<Self> {
        let (browser_read, aster_write) = pipe()?;
        let (aster_read, browser_write) = pipe()?;
        keep_in_parent(&aster_write)?;
        keep_in_parent(&aster_read)?;
        let mut handles = [browser_read.as_raw_handle(), browser_write.as_raw_handle()];
        let mut attributes = Attributes::new(&mut handles)?;
        let arguments = format!(
            "\"{}\" --user-data-dir=\"{}\" --remote-debugging-pipe --remote-debugging-io-pipes={},{} \
             --no-first-run --no-default-browser-check --disable-background-mode \"{url}\"",
            browser.display(), profile.display(), handles[0] as usize, handles[1] as usize,
        );
        let mut arguments = wide(OsStr::new(&arguments));
        let application = wide(browser.as_os_str());
        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        // YouTube Music serves an unsupported-browser page in headless Chromium.
        // The normal browser can verify playback without taking focus from Aster.
        startup.StartupInfo.dwFlags = STARTF_USESHOWWINDOW;
        startup.StartupInfo.wShowWindow = SW_SHOWMINNOACTIVE as u16;
        startup.lpAttributeList = attributes.0.as_mut_ptr().cast();
        let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // Only the two child ends are inherited; no debugging socket is opened.
        if unsafe {
            CreateProcessW(application.as_ptr(), arguments.as_mut_ptr(), null(), null(), 1,
                EXTENDED_STARTUPINFO_PRESENT, null(), null(), &startup.StartupInfo, &mut process)
        } == 0 {
            return Err(io::Error::last_os_error());
        }
        let process_handle = unsafe { OwnedHandle::from_raw_handle(process.hProcess) };
        drop(unsafe { OwnedHandle::from_raw_handle(process.hThread) });
        drop(browser_read);
        drop(browser_write);

        let (send, replies) = mpsc::sync_channel(16);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(File::from(aster_read));
            loop {
                let mut message = Vec::new();
                if !matches!(reader.by_ref().take(MAX_MESSAGE).read_until(0, &mut message), Ok(n) if n > 0)
                    || message.pop() != Some(0)
                {
                    break;
                }
                if let Ok(value) = serde_json::from_slice::<Value>(&message) {
                    if value.get("id").is_some() && send.send(value).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(Self { process: process_handle, input: File::from(aster_write), replies, sequence: 0 })
    }

    pub fn running(&self) -> bool {
        // WAIT_TIMEOUT means the process is still running.
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) == 258 }
    }

    pub fn command(&mut self, method: &str, params: Value, session: Option<&str>) -> Option<Value> {
        self.sequence += 1;
        let id = self.sequence;
        let mut request = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            request["sessionId"] = json!(session);
        }
        let mut bytes = serde_json::to_vec(&request).ok()?;
        bytes.push(0);
        self.input.write_all(&bytes).ok()?;
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        loop {
            let response = self.replies.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok()?;
            if response["id"].as_u64() == Some(u64::from(id)) {
                return response.get("result").cloned();
            }
        }
    }

    pub fn close(&mut self) {
        if self.running() {
            let _ = self.command("Browser.close", json!({}), None);
            unsafe { WaitForSingleObject(self.process.as_raw_handle(), 1500) };
        }
    }
}
