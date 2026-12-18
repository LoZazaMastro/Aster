//! Start installed, on-demand controller and streaming services when explicitly requested.
//! The service configuration and the user's handheld management software remain OS-owned.
use std::sync::atomic::{AtomicU8, Ordering};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, StartServiceW,
    SC_HANDLE, SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_START, SERVICE_STATUS, SERVICE_STOPPED,
};

const INPUT: &[&str] = &["hidserv", "PlugPlay", "DeviceAssociationService", "DeviceInstall", "DsmSvc",
    "GameInputSvc", "XboxGipSvc", "bthserv", "BthAvctpSvc", "BTAGService"];
const STREAMING: &[&str] = &["SunshineService", "ApolloService", "VibepolloService", "VibeshineService",
    "AudioEndpointBuilder", "Audiosrv", "MMCSS", "QWAVE", "ApxSvc", "DisplayEnhancementService", "GraphicsPerfSvc",
    "DolbyDAXAPI", "DolbyDAXAPIService", "DolbyDAX2API", "DolbyDAX2APIService", "DolbyDAX3API", "DolbyDAX3APIService",
    "DolbyDAX4API", "DolbyDAX4APIService", "RtkAudioUniversalService", "NahimicService", "A-Volute.Nahimic", "BthAvctpSvc", "BTAGService"];

/// Hosts share the same ports, controllers and capture: only one may run at a time.
const HOSTS: &[&str] = &["SunshineService", "ApolloService", "VibepolloService", "VibeshineService"];

static REQUESTED: AtomicU8 = AtomicU8::new(0);

pub fn sync(input: bool, streaming: bool) {
    let next = u8::from(input) | (u8::from(streaming) << 1);
    let added = next & !REQUESTED.swap(next, Ordering::AcqRel);
    if added == 0 { return; }
    std::thread::spawn(move || unsafe {
        let manager = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if manager.is_null() { return; }
        for (bit, names) in [(1, INPUT), (2, STREAMING)] {
            if added & bit == 0 { continue; }
            // A second host started beside the one in use (or a choice between several installed
            // hosts) fights it for its ports and display and drops the stream. Leave hosts alone then.
            let host = if bit == 2 { host_to_start(manager) } else { None };
            for name in names {
                if REQUESTED.load(Ordering::Acquire) & bit == 0 { break; }
                if HOSTS.contains(name) && host != Some(*name) { continue; }
                start_if_stopped(manager, name);
            }
        }
        CloseServiceHandle(manager);
    });
}

/// The only installed host, when it and every other host is stopped and no host process runs.
unsafe fn host_to_start(manager: SC_HANDLE) -> Option<&'static str> {
    if crate::gaming_mode::stream_host_running() { return None; }
    let mut installed = None;
    for name in HOSTS {
        let Some(state) = service_state(manager, name) else { continue };
        if state != SERVICE_STOPPED || installed.is_some() {
            crate::log::info("Gaming Mode left streaming hosts as they are");
            return None;
        }
        installed = Some(*name);
    }
    installed
}

unsafe fn service_state(manager: SC_HANDLE, name: &str) -> Option<u32> {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let service = OpenServiceW(manager, wide.as_ptr(), SERVICE_QUERY_STATUS);
    if service.is_null() { return None; }
    let mut status = SERVICE_STATUS::default();
    let state = (QueryServiceStatus(service, &mut status) != 0).then_some(status.dwCurrentState);
    CloseServiceHandle(service);
    state
}

unsafe fn start_if_stopped(manager: SC_HANDLE, name: &str) {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let service = OpenServiceW(manager, wide.as_ptr(), SERVICE_QUERY_STATUS | SERVICE_START);
    if service.is_null() { return; }
    let mut status = SERVICE_STATUS::default();
    if QueryServiceStatus(service, &mut status) != 0 && status.dwCurrentState == SERVICE_STOPPED {
        // SCM itself enforces disabled services and the caller's access rights.
        if StartServiceW(service, 0, std::ptr::null()) != 0 {
            crate::log::info(&format!("Gaming Mode started {name}"));
        }
    }
    CloseServiceHandle(service);
}
