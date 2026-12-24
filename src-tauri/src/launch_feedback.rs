//! No "app starting" cursor (arrow + spinner) when Aster starts a process.
//!
//! Without `STARTF_FORCEOFFFEEDBACK` Windows puts the cursor in launch-feedback mode for every
//! `CreateProcessW`: hidden helpers (PowerShell, ffmpeg, yt-dlp, store clients…) never open a
//! window, so the spinner stays until its timeout. `std::process::Command` (and tokio's, built
//! on it) offers no stable way to set that STARTUPINFO flag, so every spawn of this executable is
//! routed through one helper: the import slot of `CreateProcessW` in Aster's own module is
//! pointed at [`quiet_create_process`], which adds the flag and calls the real function with the
//! same arguments. Nothing outside Aster's process and nothing global (system cursor) changes.
#![cfg_attr(not(windows), allow(dead_code))]

/// STARTUPINFO flags with launch feedback forced off, unless the caller asked for it explicitly.
pub(crate) fn quiet_flags(flags: u32) -> u32 {
    const STARTF_FORCEONFEEDBACK: u32 = 0x40;
    const STARTF_FORCEOFFFEEDBACK: u32 = 0x80;
    if flags & STARTF_FORCEONFEEDBACK != 0 { flags } else { flags | STARTF_FORCEOFFFEEDBACK }
}

/// The first window of an app Aster opens should come up maximized, not at its saved size and then
/// maximized a moment later. Windows applies `wShowWindow` to a process's first ShowWindow when
/// STARTF_USESHOWWINDOW is set. A caller that chose its own show state keeps it, and a process
/// started without a console window or detached (a hidden helper) is never given one.
pub(crate) fn maximized_start(flags: u32, show: u16, creation: u32) -> (u32, u16) {
    const STARTF_USESHOWWINDOW: u32 = 0x1;
    const SW_SHOWMAXIMIZED: u16 = 3;
    const DETACHED_PROCESS: u32 = 0x8;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if flags & STARTF_USESHOWWINDOW != 0 || creation & (DETACHED_PROCESS | CREATE_NO_WINDOW) != 0 {
        (flags, show)
    } else {
        (flags | STARTF_USESHOWWINDOW, SW_SHOWMAXIMIZED)
    }
}

thread_local! {
    static MAXIMIZE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `spawn` so the processes it starts on this thread open their first window maximized.
/// `Command::spawn` calls CreateProcessW on the calling thread, so the flag can't reach anything else.
pub(crate) fn spawn_maximized<T>(spawn: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) { MAXIMIZE.with(|flag| flag.set(self.0)); }
    }
    let _reset = Reset(MAXIMIZE.with(|flag| flag.replace(true)));
    spawn()
}

#[cfg_attr(not(windows), allow(dead_code))]
fn maximize_requested() -> bool {
    MAXIMIZE.with(|flag| flag.get())
}

/// One imported function in a loaded PE32+ image: its DLL, its name and the RVA of its IAT slot.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Import { pub dll: String, pub name: String, pub slot: usize }

fn u16_at(image: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(image.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn u32_at(image: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(image.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn u64_at(image: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(image.get(at..at.checked_add(8)?)?.try_into().ok()?))
}
fn c_str(image: &[u8], at: usize) -> Option<String> {
    let bytes = image.get(at..)?;
    let end = bytes.iter().take(512).position(|&b| b == 0)?;
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

/// Named imports of a PE32+ image laid out as loaded (offsets are RVAs). `None` if malformed.
pub(crate) fn imports(image: &[u8]) -> Option<Vec<Import>> {
    if image.get(..2)? != b"MZ" { return None; }
    let nt = u32_at(image, 0x3C)? as usize;
    if image.get(nt..nt + 4)? != b"PE\0\0" { return None; }
    let optional = nt + 24;
    if u16_at(image, optional)? != 0x20B { return None; } // PE32+ only: Aster ships x64.
    let directory = u32_at(image, optional + 120)? as usize; // DataDirectory[IMPORT]
    if directory == 0 { return Some(Vec::new()); }
    let mut found = Vec::new();
    for descriptor in (directory..).step_by(20).take(4096) {
        let lookup = u32_at(image, descriptor)? as usize;
        let name = u32_at(image, descriptor + 12)? as usize;
        let slots = u32_at(image, descriptor + 16)? as usize;
        if lookup == 0 && name == 0 && slots == 0 { return Some(found); }
        let dll = c_str(image, name)?;
        // Without the lookup table the IAT itself still holds the names until it is bound.
        let names = if lookup != 0 { lookup } else { slots };
        for index in 0..65536usize {
            let thunk = u64_at(image, names + index * 8)?;
            if thunk == 0 { break; }
            if thunk & (1 << 63) != 0 { continue; } // by ordinal
            let Some(function) = c_str(image, thunk as usize + 2) else { continue };
            found.push(Import { dll: dll.clone(), name: function, slot: slots + index * 8 });
        }
    }
    None
}

/// The DLL names under which `CreateProcessW` can be imported.
pub(crate) fn is_process_dll(dll: &str) -> bool {
    let dll = dll.to_ascii_lowercase();
    dll == "kernel32.dll" || dll == "kernelbase.dll" || dll.starts_with("api-ms-win-core-processthreads-")
}

#[cfg(windows)]
mod hook {
    use std::{ffi::c_void, sync::{atomic::{AtomicUsize, Ordering}, Once}};
    use windows_sys::core::{BOOL, PCWSTR, PWSTR};
    use windows_sys::Win32::{
        Security::SECURITY_ATTRIBUTES,
        System::{
            LibraryLoader::{GetModuleHandleW, GetProcAddress},
            Memory::{VirtualProtect, PAGE_PROTECTION_FLAGS, PAGE_READWRITE},
            Threading::{PROCESS_INFORMATION, STARTUPINFOEXW, STARTUPINFOW},
        },
    };

    type CreateProcess = unsafe extern "system" fn(PCWSTR, PWSTR, *const SECURITY_ATTRIBUTES,
        *const SECURITY_ATTRIBUTES, BOOL, u32, *const c_void, PCWSTR, *const STARTUPINFOW,
        *mut PROCESS_INFORMATION) -> BOOL;

    /// The real kernel32 `CreateProcessW`, read from its export (never through the patched slot).
    static REAL: AtomicUsize = AtomicUsize::new(0);
    static INSTALL: Once = Once::new();
    /// Import slots routed by [`install`] (it runs before the log file exists).
    static ROUTED: AtomicUsize = AtomicUsize::new(0);

    /// Writes the outcome of [`install`] to aster.log once logging is ready.
    pub fn log_status() {
        match ROUTED.load(Ordering::Acquire) {
            0 => crate::log::warn("Launch feedback: no CreateProcessW import routed; Windows may show the app-starting cursor"),
            routed => crate::log::info(&format!("Launch feedback: {routed} CreateProcessW import slot(s) routed with STARTF_FORCEOFFFEEDBACK")),
        }
    }

    unsafe extern "system" fn quiet_create_process(
        application: PCWSTR, command_line: PWSTR, process: *const SECURITY_ATTRIBUTES,
        thread: *const SECURITY_ATTRIBUTES, inherit: BOOL, creation: u32, environment: *const c_void,
        directory: PCWSTR, startup: *const STARTUPINFOW, information: *mut PROCESS_INFORMATION,
    ) -> BOOL {
        let real: CreateProcess = std::mem::transmute(REAL.load(Ordering::Acquire));
        let size = if startup.is_null() { 0 } else { (*startup).cb as usize };
        if size < std::mem::size_of::<STARTUPINFOW>() {
            return real(application, command_line, process, thread, inherit, creation, environment, directory, startup, information);
        }
        // The caller's structure stays untouched: a copy (STARTUPINFOEXW-sized, so an attribute
        // list pointer behind EXTENDED_STARTUPINFO_PRESENT is carried over) gets the flag.
        let mut copy: STARTUPINFOEXW = std::mem::zeroed();
        let size = size.min(std::mem::size_of::<STARTUPINFOEXW>());
        std::ptr::copy_nonoverlapping(startup.cast::<u8>(), (&mut copy as *mut STARTUPINFOEXW).cast::<u8>(), size);
        copy.StartupInfo.dwFlags = super::quiet_flags(copy.StartupInfo.dwFlags);
        if super::maximize_requested() {
            (copy.StartupInfo.dwFlags, copy.StartupInfo.wShowWindow) =
                super::maximized_start(copy.StartupInfo.dwFlags, copy.StartupInfo.wShowWindow, creation);
        }
        real(application, command_line, process, thread, inherit, creation, environment, directory,
            &copy.StartupInfo, information)
    }

    /// Points every `CreateProcessW` import slot of Aster's executable at the quiet wrapper.
    pub fn install() {
        INSTALL.call_once(|| unsafe {
            let kernel32: Vec<u16> = "kernel32.dll".encode_utf16().chain([0]).collect();
            let module = GetModuleHandleW(kernel32.as_ptr());
            let Some(real) = (!module.is_null()).then(|| GetProcAddress(module, c"CreateProcessW".as_ptr().cast())).flatten() else { return };
            REAL.store(real as usize, Ordering::Release);
            let base = GetModuleHandleW(std::ptr::null()) as *const u8;
            if base.is_null() { return; }
            // SizeOfImage: OptionalHeader + 56.
            let nt = std::ptr::read_unaligned(base.add(0x3C) as *const u32) as usize;
            let size = std::ptr::read_unaligned(base.add(nt + 24 + 56) as *const u32) as usize;
            let slots: Vec<usize> = {
                let image = std::slice::from_raw_parts(base, size);
                super::imports(image).unwrap_or_default().into_iter()
                    .filter(|import| import.name == "CreateProcessW" && super::is_process_dll(&import.dll))
                    .map(|import| import.slot).collect()
            };
            let hook = quiet_create_process as CreateProcess as usize;
            let mut patched = 0;
            for slot in slots {
                let address = base.add(slot) as *mut usize;
                let mut previous: PAGE_PROTECTION_FLAGS = 0;
                if VirtualProtect(address.cast(), 8, PAGE_READWRITE, &mut previous) == 0 { continue; }
                // An aligned pointer-sized store: concurrent callers see the old or the new target.
                (*(address as *const AtomicUsize)).store(hook, Ordering::Release);
                VirtualProtect(address.cast(), 8, previous, &mut previous);
                patched += 1;
            }
            ROUTED.store(patched, Ordering::Release);
        });
    }

    #[cfg(test)]
    mod tests {
        use std::os::windows::process::CommandExt;

        /// The routed spawn still runs the child with its arguments, pipes and exit code.
        #[test]
        fn routed_spawn_keeps_command_behaviour() {
            super::install();
            let output = std::process::Command::new("cmd.exe").raw_arg("/d /c echo aster \"quoted arg\" & exit 7")
                .creation_flags(0x0800_0000).output().unwrap();
            assert_eq!(output.status.code(), Some(7));
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "aster \"quoted arg\"");
            assert_ne!(super::REAL.load(std::sync::atomic::Ordering::Acquire), 0);
            assert!(super::ROUTED.load(std::sync::atomic::Ordering::Acquire) > 0, "std's CreateProcessW import was routed");
        }
    }
}

#[cfg(windows)]
pub(crate) use hook::{install, log_status};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_is_forced_off_unless_requested() {
        assert_eq!(quiet_flags(0), 0x80);
        assert_eq!(quiet_flags(0x100 | 0x1), 0x181); // STARTF_USESTDHANDLES | USESHOWWINDOW kept
        assert_eq!(quiet_flags(0x80), 0x80);
        assert_eq!(quiet_flags(0x40), 0x40);
    }

    #[test]
    fn apps_start_maximized_but_helpers_and_explicit_choices_do_not() {
        assert_eq!(maximized_start(0x80, 0, 0), (0x81, 3));
        // A show state chosen by the caller (a minimized pipe host, say) stays.
        assert_eq!(maximized_start(0x81, 7, 0), (0x81, 7));
        assert_eq!(maximized_start(0x80, 0, 0x0800_0000), (0x80, 0));
        assert_eq!(maximized_start(0x80, 0, 0x8), (0x80, 0));
    }

    #[test]
    fn the_maximize_scope_ends_with_the_spawn_and_nests() {
        assert!(!maximize_requested());
        let inside = spawn_maximized(|| {
            let nested = spawn_maximized(maximize_requested);
            (nested, maximize_requested())
        });
        assert_eq!(inside, (true, true));
        assert!(!maximize_requested());
        let _ = std::panic::catch_unwind(|| spawn_maximized(|| panic!("spawn failed")));
        assert!(!maximize_requested());
        assert!(!std::thread::spawn(|| spawn_maximized(|| std::thread::spawn(maximize_requested).join().unwrap())).join().unwrap());
    }

    /// A minimal loaded PE32+ image: two DLLs, a named, an ordinal and a by-IAT import.
    fn image() -> Vec<u8> {
        let mut image = vec![0u8; 0x1000];
        let put32 = |image: &mut Vec<u8>, at: usize, value: u32| image[at..at + 4].copy_from_slice(&value.to_le_bytes());
        let put64 = |image: &mut Vec<u8>, at: usize, value: u64| image[at..at + 8].copy_from_slice(&value.to_le_bytes());
        image[..2].copy_from_slice(b"MZ");
        put32(&mut image, 0x3C, 0x80);
        image[0x80..0x84].copy_from_slice(b"PE\0\0");
        image[0x98..0x9A].copy_from_slice(&0x20Bu16.to_le_bytes());
        put32(&mut image, 0x98 + 120, 0x200);
        // Descriptor 1: KERNEL32.dll with lookup table at 0x300, IAT at 0x400.
        put32(&mut image, 0x200, 0x300);
        put32(&mut image, 0x20C, 0x500);
        put32(&mut image, 0x210, 0x400);
        // Descriptor 2: user32.dll without lookup table, IAT at 0x480.
        put32(&mut image, 0x214 + 12, 0x520);
        put32(&mut image, 0x214 + 16, 0x480);
        image[0x500..0x50D].copy_from_slice(b"KERNEL32.dll\0");
        image[0x520..0x52B].copy_from_slice(b"user32.dll\0");
        image[0x602..0x611].copy_from_slice(b"CreateProcessW\0");
        image[0x622..0x62C].copy_from_slice(b"SetCursor\0");
        put64(&mut image, 0x300, 0x8000_0000_0000_0010);
        put64(&mut image, 0x308, 0x600);
        put64(&mut image, 0x480, 0x620);
        image
    }

    #[test]
    fn import_slots_are_found_by_name() {
        let found = imports(&image()).unwrap();
        assert_eq!(found, vec![
            Import { dll: "KERNEL32.dll".into(), name: "CreateProcessW".into(), slot: 0x408 },
            Import { dll: "user32.dll".into(), name: "SetCursor".into(), slot: 0x480 },
        ]);
        assert!(is_process_dll("KERNEL32.dll"));
        assert!(is_process_dll("api-ms-win-core-processthreads-l1-1-0.dll"));
        assert!(!is_process_dll("user32.dll"));
    }

    #[test]
    fn malformed_images_are_rejected() {
        let mut broken = image();
        broken[0x80] = b'X';
        assert!(imports(&broken).is_none());
        let mut truncated = image();
        truncated.truncate(0x210);
        assert!(imports(&truncated).is_none());
        assert!(imports(b"MZ").is_none());
    }
}
