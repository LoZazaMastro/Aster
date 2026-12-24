//! Recent Application Error events. Keep only canonical identifiers and numbers.
//! The XML is local to the reader. Never format or export event messages.
use serde_json::{json, Value};

#[cfg(not(windows))]
pub(super) fn recent() -> Value {
    json!({"status":"unsupported", "windowHours":48, "events":[]})
}

#[cfg(windows)]
pub(super) fn recent() -> Value {
    use std::sync::{atomic::{AtomicBool, Ordering}, mpsc};
    use std::time::Duration;
    // Export itself runs off the UI thread. EvtQuery has no timeout, so bound
    // the export's wait and never accumulate workers if the log service stalls.
    static READING: AtomicBool = AtomicBool::new(false);
    if READING.swap(true, Ordering::AcqRel) {
        return report("busy", &[]);
    }
    let (send, receive) = mpsc::sync_channel(1);
    let worker = std::thread::Builder::new().name("aster-crashes".into()).spawn(move || {
        let result = std::panic::catch_unwind(native::read);
        READING.store(false, Ordering::Release);
        if let Ok(value) = result { let _ = send.send(value); }
    });
    if worker.is_err() {
        READING.store(false, Ordering::Release);
        return report("unavailable", &[]);
    }
    match receive.recv_timeout(Duration::from_millis(650)) {
        Ok(value) => value,
        Err(mpsc::RecvTimeoutError::Timeout) => report("timeout", &[]),
        Err(_) => report("unavailable", &[]),
    }
}

#[cfg(any(windows, test))]
fn report(status: &str, events: &[Value]) -> Value {
    json!({"status":status, "windowHours":48, "events":events})
}

pub(super) fn known_process(image: &str) -> Option<&'static str> {
    // Shared runtimes (including WebView2) have no reliable owner in event 1000.
    const PROCESSES: &[&str] = &[
        "aster.exe", "aster-ffmpeg.exe", "aster-yt-dlp.exe", "cemu-aster-frameready-2.6.exe",
        "steam.exe", "steamwebhelper.exe", "gameoverlayui.exe", "epicgameslauncher.exe",
        "epicwebhelper.exe", "galaxyclient.exe", "eadesktop.exe", "ealauncher.exe", "easteamlauncher.exe",
        "ubisoftconnect.exe", "upc.exe", "battle.net.exe", "itch.exe", "xboxpcapp.exe",
        "retroarch.exe", "flycast.exe", "xemu.exe", "xbased.exe", "ppssppwindows64.exe", "xenia_canary.exe",
        "pcsx2-qt.exe", "rpcs3.exe", "dolphin.exe", "cemu.exe", "azahar.exe", "eden.exe",
        "vita3k.exe", "duckstation-qt-x64-releaseltcg.exe", "mednafen.exe", "mame.exe",
        "mgba.exe", "mesen.exe", "snes9x-x64.exe", "mupen64plus.exe", "melonds.exe",
    ];
    PROCESSES.iter().copied().find(|name| name.eq_ignore_ascii_case(image))
}

#[cfg(test)]
fn event(xml: &str) -> Option<Value> { inspect(xml, &mut []) }

#[cfg(any(windows, test))]
fn inspect(xml: &str, games: &mut [game::Exit]) -> Option<Value> {
    const MODULES: &[&str] = &[
        "ntdll.dll", "kernelbase.dll", "kernel32.dll", "ucrtbase.dll", "vcruntime140.dll",
        "vcruntime140_1.dll", "msvcp140.dll", "user32.dll", "win32u.dll", "combase.dll",
        "d3d11.dll", "d3d12.dll", "dxgi.dll", "dcomp.dll", "dwmapi.dll", "opengl32.dll",
        "vulkan-1.dll", "nvwgf2umx.dll", "nvoglv64.dll", "atidxx64.dll", "atio6axx.dll",
        "amdxx64.dll", "igd10iumd64.dll", "igd12umd64.dll", "libmpv-2.dll", "sdl3.dll",
        "webview2loader.dll", "msedge.dll", "gameoverlayrenderer64.dll", "steamclient64.dll",
        "scummvm_libretro.dll", "fbneo_libretro.dll", "dosbox_pure_libretro.dll",
        "melondsds_libretro.dll", "mgba_libretro.dll", "mupen64plus_next_libretro.dll",
        "fceumm_libretro.dll", "snes9x_libretro.dll", "genesis_plus_gx_libretro.dll",
    ];
    fn hex(input: &str, width: usize) -> Option<String> {
        let digits = input.strip_prefix("0x").or_else(|| input.strip_prefix("0X")).unwrap_or(input);
        if !(1..=width).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let number = u64::from_str_radix(digits, 16).ok()?;
        Some(format!("0x{number:0width$x}"))
    }
    let doc = roxmltree::Document::parse(xml).ok()?;
    let root = doc.root_element();
    let system = root.children().find(|n| n.has_tag_name("System"))?;
    let field = |key: &str| system.children().find(|n| n.has_tag_name(key));
    if !root.has_tag_name("Event") || field("EventID")?.text()? != "1000"
        || field("Provider")?.attribute("Name")? != "Application Error" {
        return None;
    }
    let time = field("TimeCreated")?.attribute("SystemTime")?.strip_suffix('Z')?;
    let (stamp, fraction) = time.split_once('.').unwrap_or((time, ""));
    if stamp.len() != 19 || !stamp.bytes().zip(b"0000-00-00T00:00:00").all(|(byte, format)| {
        if *format == b'0' { byte.is_ascii_digit() } else { byte == *format }
    }) || fraction.len() > 9 || !fraction.bytes().all(|b| b.is_ascii_digit()) { return None; }

    let data = root.children().find(|n| n.has_tag_name("EventData"))?;
    let fields = data.children().filter(|n| n.has_tag_name("Data"));
    // Classic Windows 10 provider records use the same insertion order without names.
    let classic = fields.clone().all(|n| !n.has_attribute("Name"));
    let get = |key: &str, index: usize| {
        if classic { return fields.clone().nth(index)?.text(); }
        let mut matches = fields.clone().filter(|n| n.attribute("Name") == Some(key));
        let value = matches.next()?.text()?;
        matches.next().is_none().then_some(value)
    };
    let app = get("AppName", 0).filter(|name| !name.trim().is_empty());
    if !classic && !games.is_empty() {
        // An incomplete name cannot confirm a crash, but a second record
        // with the same process identity still rules out a unique match.
        let code = app.and_then(|_| get("ExceptionCode", 6));
        game::observe(games, get("ProcessId", 8), get("ProcessCreationTime", 9), code, stamp);
    }
    let process = known_process(app?)?;
    let module = get("ModuleName", 3).and_then(|raw| {
        MODULES.iter().copied().chain([process]).find(|name| name.eq_ignore_ascii_case(raw))
    });
    let code = hex(get("ExceptionCode", 6)?, 8)?;
    let offset = hex(get("FaultingOffset", 7)?, 16)?;
    Some(json!({"timeUtc":format!("{stamp}Z"), "process":process, "module":module, "code":code, "offset":offset}))
}

// Match only a finalized renderer in this Aster process. Keep process
// identity in memory. An exit status alone is not evidence of a crash.
#[cfg(any(windows, test))]
pub(super) mod game {
    use serde_json::{json, Value};
    use std::sync::Mutex;

    #[derive(Clone)]
    pub(super) struct Exit {
        pid: u32,
        created: u64,
        code: u32,
        store: &'static str,
        catalog: u64,
        seen: bool,
        time: Option<String>,
    }

    pub(super) static EXITS: Mutex<Vec<Exit>> = Mutex::new(Vec::new());

    pub(crate) fn record(id: &str, pid: u32, created: u64, code: u32) {
        remember(&mut EXITS.lock().unwrap_or_else(|e| e.into_inner()), id, pid, created, code);
    }

    pub(super) fn remember(exits: &mut Vec<Exit>, id: &str, pid: u32, created: u64, code: u32) {
        if pid == 0 || created == 0 || code == 0 { return; }
        let Some((store, Some(catalog))) = super::super::store_game(id) else { return; };
        if let Some(other) = exits.iter_mut().find(|e| (e.pid, e.created) == (pid, created)) {
            // Never attribute the same process to two sessions.
            other.seen = true;
            return;
        }
        if exits.len() == 24 { exits.remove(0); }
        exits.push(Exit { pid, created, code, store, catalog, seen: false, time: None });
    }

    pub(super) fn observe(exits: &mut [Exit], pid: Option<&str>, created: Option<&str>,
        code: Option<&str>, stamp: &str) {
        // Only named event data, with explicit radix for both identifiers.
        fn digits(raw: &str) -> Option<&str> {
            raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X"))
        }
        let (Some(pid), Some(birth)) = (pid.and_then(digits), created.and_then(digits)) else { return; };
        if pid.len() > 8 || birth.len() > 16 || !pid.bytes().chain(birth.bytes()).all(|b| b.is_ascii_hexdigit()) { return; }
        let (Ok(pid), Ok(birth)) = (u32::from_str_radix(pid, 16), u64::from_str_radix(birth, 16)) else { return; };
        let Some(exit) = exits.iter_mut().find(|e| (e.pid, e.created) == (pid, birth)) else { return; };
        let first = !exit.seen;
        exit.seen = true;
        exit.time = None;
        let Some(raw) = code else { return; };
        let raw = digits(raw).unwrap_or(raw);
        if first && raw.len() == 8 && raw.bytes().all(|b| b.is_ascii_hexdigit())
            && u32::from_str_radix(raw, 16) == Ok(exit.code) {
            exit.time = Some(format!("{stamp}Z"));
        }
    }

    pub(super) fn finish(status: &str, events: &[Value], exits: &[Exit]) -> Value {
        let mut report = super::report(status, events);
        // An incomplete scan cannot exclude a second conflicting event.
        if status == "ok" {
            let rows = exits.iter().rev().filter_map(|exit| Some(json!({
                "timeUtc": exit.time.as_ref()?, "store": exit.store,
                "catalogId": exit.catalog, "code": format!("0x{:08x}", exit.code),
            }))).collect::<Vec<_>>();
            if !rows.is_empty() { report["gameEvents"] = Value::Array(rows); }
        }
        report
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::time::{Duration, Instant};

    // The existing windows-sys feature set does not include Win32_System_EventLog.
    #[link(name = "wevtapi")]
    extern "system" {
        fn EvtQuery(session: isize, path: *const u16, query: *const u16, flags: u32) -> isize;
        fn EvtNext(query: isize, size: u32, events: *mut isize, timeout: u32, flags: u32, count: *mut u32) -> i32;
        fn EvtRender(context: isize, event: isize, flags: u32, size: u32, buffer: *mut u16,
            used: *mut u32, properties: *mut u32) -> i32;
        fn EvtClose(handle: isize) -> i32;
    }

    struct Handle(isize);
    impl Drop for Handle {
        fn drop(&mut self) { unsafe { EvtClose(self.0); } }
    }

    pub(super) fn read() -> Value {
        const FILTER: &str = "*[System[Provider[@Name='Application Error'] and EventID=1000 and TimeCreated[timediff(@SystemTime) >= 0 and timediff(@SystemTime) <= 172800000]]]";
        const CHANNEL_REVERSE: u32 = 1 | 512;
        const EVENT_XML: u32 = 1;
        let start = Instant::now();
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
        let channel = wide("Application");
        let filter = wide(FILTER);
        // All operations, including closing the query, must stay on this thread.
        let raw = unsafe { EvtQuery(0, channel.as_ptr(), filter.as_ptr(), CHANNEL_REVERSE) };
        if raw == 0 { return report("unavailable", &[]); }
        let query = Handle(raw);
        let mut games = game::EXITS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut events = Vec::new();
        let mut buffer = vec![0u16; 32 * 1024];
        let mut status = "ok";
        for _ in 0..128 {
            if start.elapsed() >= Duration::from_millis(550) { return report("timeout", &events); }
            let (mut raw, mut count) = (0, 0);
            if unsafe { EvtNext(query.0, 1, &mut raw, 50, 0, &mut count) } == 0 {
                let reason = match std::io::Error::last_os_error().raw_os_error() {
                    Some(259) => status, // ERROR_NO_MORE_ITEMS
                    Some(1460) => "timeout",
                    _ => "unavailable",
                };
                return game::finish(reason, &events, &games);
            }
            if raw == 0 { return report("unavailable", &events); }
            let row = Handle(raw);
            let (mut used, mut properties) = (0, 0);
            let capacity = std::mem::size_of_val(buffer.as_slice()) as u32;
            if unsafe { EvtRender(0, row.0, EVENT_XML, capacity, buffer.as_mut_ptr(), &mut used, &mut properties) } == 0
                || used > capacity || used < 2 || used % 2 != 0 {
                status = "partial";
                continue;
            }
            let Ok(xml) = String::from_utf16(&buffer[..used as usize / 2]) else {
                status = "partial";
                continue;
            };
            if let Some(value) = inspect(xml.trim_end_matches('\0'), &mut games) {
                events.push(value);
                if events.len() == 24 { break; }
            }
        }
        report("limited", &events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<Event xmlns="http://schemas.microsoft.com/win/2004/08/events/event">
        <System><Provider Name="Application Error"/><EventID>1000</EventID>
        <TimeCreated SystemTime="2026-12-01T10:20:30.1234567Z"/></System>
        <EventData><Data Name="AppName">Aster.exe</Data><Data Name="AppPath">C:\private\aster.exe</Data>
        <Data Name="ExceptionCode">C0000005</Data><Data Name="ModuleName">KERNELBASE.dll</Data>
        <Data Name="FaultingOffset">0000000000ABC123</Data><Data Name="User">private</Data></EventData>
        <RenderingInfo><Message>private</Message></RenderingInfo></Event>"#;

    #[test]
    fn crash_exports_only_allowlisted_fields() {
        assert_eq!(event(XML).unwrap(), json!({"timeUtc":"2026-12-01T10:20:30Z","process":"aster.exe",
            "module":"kernelbase.dll","code":"0xc0000005","offset":"0x0000000000abc123"}));
        for process in ["private.exe", "msedgewebview2.exe", r"C:\private\aster.exe", "notaster.exe"] {
            assert!(event(&XML.replace("Aster.exe", process)).is_none());
        }
        let unknown = event(&XML.replace("KERNELBASE.dll", r"C:\private\custom.dll")).unwrap();
        assert_eq!(unknown["module"], Value::Null);
        assert!(!unknown.to_string().contains("private"));
    }

    #[test]
    fn retroarch_crash_reports_only_known_core_names() {
        let xml = XML.replace("Aster.exe", "RetroArch.exe")
            .replace("0000000000ABC123", "000000000001cad0");
        let row = event(&xml.replace("KERNELBASE.dll", "melonDSDS_libretro.DLL")).unwrap();
        assert_eq!(row["module"], "melondsds_libretro.dll");
        assert_eq!(row["offset"], "0x000000000001cad0");
        for raw in [r"C:\private\melondsds_libretro.dll", "private_libretro.dll"] {
            let row = event(&xml.replace("KERNELBASE.dll", raw)).unwrap();
            assert!(row["module"].is_null());
            assert!(!row.to_string().contains("private"));
        }
    }

    #[test]
    fn crash_classic_layout_and_bad_fields() {
        let (prefix, _) = XML.split_once("<EventData>").unwrap();
        let classic = format!("{prefix}<EventData><Data>RetroArch.exe</Data><Data>1</Data><Data>2</Data>\
            <Data>RetroArch.exe</Data><Data>3</Data><Data>4</Data><Data>0x80000003</Data><Data>FF</Data>\
            <Data>private</Data></EventData></Event>");
        let row = event(&classic).unwrap();
        assert_eq!(row["module"], "retroarch.exe");
        assert_eq!(row["offset"], "0x00000000000000ff");
        for bad in [XML.replace("1000", "1001"), XML.replace("Application Error", "Other"),
            XML.replace("10:20", "user!"), XML.replace("C0000005", "private"),
            XML.replace("0000000000ABC123", "fffffffffffffffff"),
            XML.replace("<EventData>", "<EventData><Data Name=\"AppName\">steam.exe</Data>")] {
            assert!(event(&bad).is_none());
        }
    }

    fn game_xml() -> String {
        XML.replace("Aster.exe", "private-game.exe")
            .replace("<EventData>", r#"<EventData><Data Name="ProcessId">0x2a</Data><Data Name="ProcessCreationTime">0x1dd7699d0fbc93f</Data>"#)
    }

    #[test]
    fn steam_ea_bridge_is_identified_without_attributing_its_crash_to_the_game() {
        assert_eq!(known_process("EASteamLauncher.EXE"), Some("easteamlauncher.exe"));
        for name in [r"C:\private\EASteamLauncher.exe", "EASteamLauncher.exe.bak", "OtherEASteamLauncher.exe"] {
            assert!(known_process(name).is_none());
        }
        let mut exits = Vec::new();
        game::remember(&mut exits, "steam:42", 42, 0x1dd7699d0fbc93f, 0xc0000005);
        let partner = game_xml().replace("private-game.exe", "EASteamLauncher.exe").replace("0x2a", "0x2b");
        let row = inspect(&partner, &mut exits).unwrap();
        assert_eq!(row["process"], "easteamlauncher.exe");
        assert!(game::finish("ok", &[], &exits).get("gameEvents").is_none());
        assert!(inspect(&game_xml(), &mut exits).is_none());
        let data = game::finish("ok", &[row], &exits);
        assert_eq!(data["events"].as_array().unwrap().len(), 1);
        assert_eq!(data["gameEvents"].as_array().unwrap().len(), 1);
        assert_eq!(data["gameEvents"][0]["catalogId"], 42);
        assert!(!data.to_string().contains("private"));
    }

    #[test]
    fn only_a_unique_matching_game_event_keeps_public_fields() {
        let xml = game_xml();
        let mut exits = Vec::new();
        for id in ["steam:42", "gog:52", "itch:62"] {
            exits.clear();
            game::remember(&mut exits, id, 42, 0x1dd7699d0fbc93f, 0xc0000005);
            assert!(inspect(&xml, &mut exits).is_none());
            let data = game::finish("ok", &[], &exits);
            let (store, Some(catalog)) = super::super::store_game(id).unwrap() else { panic!() };
            assert_eq!(data["gameEvents"], json!([{
                "timeUtc":"2026-12-01T10:20:30Z", "store":store, "catalogId":catalog, "code":"0xc0000005"
            }]));
            assert_eq!(data["events"], json!([]));
            for status in ["limited", "partial", "timeout", "unavailable"] {
                assert!(game::finish(status, &[], &exits).get("gameEvents").is_none());
            }
            inspect(&xml, &mut exits);
            assert!(game::finish("ok", &[], &exits).get("gameEvents").is_none());
        }
    }

    #[test]
    fn conflicting_game_event_still_counts_when_the_app_name_is_unusable() {
        let xml = game_xml();
        let name = r#"<Data Name="AppName">private-game.exe</Data>"#;
        for replacement in ["", r#"<Data Name="AppName"/>"#, r#"<Data Name="AppName"> </Data>"#,
            r#"<Data Name="AppName">a</Data><Data Name="AppName">b</Data>"#] {
            let bad = xml.replace(name, replacement);
            let conflict = bad.replace("C0000005", "C0000409");
            let mut exits = Vec::new();
            game::remember(&mut exits, "steam:42", 42, 0x1dd7699d0fbc93f, 0xc0000005);
            for events in [vec![&bad], vec![&xml, &conflict], vec![&conflict, &xml]] {
                let mut rows = exits.clone();
                for event in events { inspect(event, &mut rows); }
                assert!(game::finish("ok", &[], &rows).get("gameEvents").is_none());
            }
            inspect(&xml, &mut exits);
            inspect(&conflict.replace("0x2a", "0x2b"), &mut exits);
            assert!(game::finish("ok", &[], &exits).get("gameEvents").is_some());
        }
    }

    #[test]
    fn game_errors_reject_ambiguous_exits_and_reused_identifiers() {
        let xml = game_xml();
        let mut exits = Vec::new();
        for id in ["app:private", "steam:76561198000000000", "local:42", "epic:55", "gog:0"] {
            game::remember(&mut exits, id, 42, 0x1dd7699d0fbc93f, 0xc0000005);
        }
        game::remember(&mut exits, "steam:42", 42, 0x1dd7699d0fbc93f, 0);
        assert!(exits.is_empty());
        game::remember(&mut exits, "steam:42", 42, 0x1dd7699d0fbc93f, 0xc0000005);
        for bad in [
            xml.replace("0x2a", "0x2b"), xml.replace("0x2a", "42"),
            xml.replace("0x1dd7699d0fbc93f", "0x1dd7699d0fbc93e"),
            xml.replace("ProcessCreationTime", "Other"), xml.replace("ProcessId", "Execution"),
            xml.replace("C0000005", "C0000409"), xml.replace("1000", "1001"),
            xml.replace("Application Error", "Other"),
            xml.replace("<EventData>", r#"<EventData><Data Name="ProcessId">0x2a</Data>"#)
        ] {
            let mut rows = exits.clone();
            inspect(&bad, &mut rows);
            assert!(game::finish("ok", &[], &rows).get("gameEvents").is_none());
        }
        let mut conflict = exits.clone();
        inspect(&xml, &mut conflict);
        inspect(&xml.replace("C0000005", "C0000409"), &mut conflict);
        assert!(game::finish("ok", &[], &conflict).get("gameEvents").is_none());
        game::remember(&mut exits, "steam:43", 42, 0x1dd7699d0fbc93f, 0xc0000005);
        inspect(&xml, &mut exits);
        assert!(game::finish("ok", &[], &exits).get("gameEvents").is_none());
        for pid in 1..=100 { game::remember(&mut exits, "steam:42", pid, 1, 1); }
        assert_eq!(exits.len(), 24);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "read-only check of the local Application event log"]
    fn recent_application_errors_read_only() {
        let result = recent();
        let rows = result["events"].as_array().unwrap();
        println!("Application Error status={} rows={}", result["status"], rows.len());
        assert!(matches!(result["status"].as_str(), Some("ok" | "limited" | "partial")));
        assert!(rows.len() <= 24);
        assert!(rows.iter().all(|row| row.as_object().unwrap().len() == 5));
    }
}
