//! Presentation and native input routing for the provider's own sign-in pages.
use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder, Wry};

pub(crate) fn scrollbar_script(app: &AppHandle) -> String {
    let accent = app.try_state::<crate::store::AppState>().and_then(|state| {
        let user = state.user.lock().ok()?;
        let value = user.settings.aster.as_ref()?.get("accent")?.as_str()?;
        (value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit())).then(|| value.to_owned())
    }).unwrap_or_else(|| "#FFCF12".into());
    r#"(() => { const apply = () => {
        const root = document.documentElement;
        if (!root) return;
        // No standard scrollbar-color/-width: in Chromium they replace ::-webkit-scrollbar with the
        // native bar and its arrows. Only the WebKit rules below, drawn as Aster's own scroller.
        root.style.removeProperty('scrollbar-color');
        root.style.removeProperty('scrollbar-width');
        if (document.getElementById('aster-account-scrollbar')) return;
        const style = document.createElement('style');
        style.id = 'aster-account-scrollbar';
        style.textContent = '*,html,body{scrollbar-color:auto!important;scrollbar-width:auto!important}::-webkit-scrollbar{width:max(4px,.26rem);height:max(4px,.26rem);background:transparent}::-webkit-scrollbar-button{display:none;width:0;height:0}::-webkit-scrollbar-corner{background:transparent}::-webkit-scrollbar-thumb{border-radius:999px;background:ACCENT;box-shadow:0 0 .9rem color-mix(in srgb,ACCENT 62%,transparent)}::-webkit-scrollbar-track{border-radius:999px;background:rgba(128,128,138,.22);margin:6px 0}';
        document.head?.append(style);
    }; if (document.readyState === 'loading') addEventListener('DOMContentLoaded', apply, {once:true}); else apply(); })()"#.replace("ACCENT", &accent)
}

/// WebView2 controllers sharing a user-data directory must agree on browser arguments.
pub(crate) fn browser_args(app: &AppHandle) -> Option<&str> {
    app.config().app.windows.iter().find(|window| window.label == "main")
        .and_then(|window| window.additional_browser_args.as_deref())
}

fn exit_hint_script(app: &AppHandle) -> String {
    let label = app.try_state::<crate::store::AppState>().and_then(|state| {
        let user = state.user.lock().ok()?;
        Some(match user.settings.language.as_str() {
            "it" => "Chiudi", "fr" => "Fermer", "de" => "Schließen", "es" => "Cerrar", "ru" => "Закрыть",
            "cs" => "Zavřít", "bg" => "Затвори", "da" => "Luk",
            _ => "Close",
        })
    }).unwrap_or("Close");
    let label = serde_json::Value::String(label.into());
    format!("({})({label})", include_str!("login_window_hint.js"))
}

pub(crate) fn configure<'a>(app: &AppHandle, builder: WebviewWindowBuilder<'a, Wry, AppHandle>) -> WebviewWindowBuilder<'a, Wry, AppHandle> {
    let builder = match browser_args(app) {
        Some(args) => builder.additional_browser_args(args),
        None => builder,
    };
    #[cfg(windows)]
    let builder = match app.get_webview_window("main").and_then(|main| main.hwnd().ok()) {
        Some(main) => builder.owner_raw(main),
        None => builder,
    };
    builder.fullscreen(true).decorations(false).devtools(false).initialization_script(scrollbar_script(app))
        .initialization_script(exit_hint_script(app))
        .on_page_load(|window, page| {
            if page.event() == tauri::webview::PageLoadEvent::Finished { apply_scrollbar(&window); }
        })
}

pub(crate) fn apply_scrollbar(window: &WebviewWindow) {
    let _ = window.eval(scrollbar_script(window.app_handle()));
}

#[cfg(windows)]
static LOGIN_WINDOWS: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn track(window: &WebviewWindow) {
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        let id = hwnd.0 as usize;
        if let Ok(mut registered) = LOGIN_WINDOWS.lock() { registered.push(id); }
        track_escape(window, id);
        window.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                if let Ok(mut registered) = LOGIN_WINDOWS.lock() { registered.retain(|value| *value != id); }
            }
        });
    }
}

#[cfg(windows)]
fn track_escape(window: &WebviewWindow, id: usize) {
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN;
    use webview2_com::AcceleratorKeyPressedEventHandler;
    use windows_sys::Win32::{Foundation::HWND, UI::Input::KeyboardAndMouse::VK_ESCAPE};

    // The WebView controller sees keys aimed at its forms and child frames. A key listener
    // in the provider page would have no reliable way to return to the owning Aster window.
    let registered = window.with_webview(move |webview| unsafe {
        let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()); };
            let mut key = 0;
            let mut kind = Default::default();
            args.VirtualKey(&mut key)?;
            args.KeyEventKind(&mut kind)?;
            let hwnd = id as HWND;
            if key == u32::from(VK_ESCAPE) && kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && owns(hwnd) {
                args.SetHandled(true)?;
                let mut flags = 0;
                args.KeyEventLParam(&mut flags)?;
                if flags & (1 << 30) == 0 { dismiss(hwnd, "Escape"); }
            }
            Ok(())
        }));
        let mut token = 0;
        if webview.controller().add_AcceleratorKeyPressed(&handler, &mut token).is_err() {
            crate::log::warn("Could not register Escape for provider sign-in");
        }
    });
    if registered.is_err() { crate::log::warn("Could not reach the provider sign-in WebView"); }
}

// A destroyed sign-in window's handle may have been reused by another process.
#[cfg(windows)]
fn registered_own(registered: &[usize], hwnd: usize, window_pid: u32, own_pid: u32) -> bool {
    hwnd != 0 && window_pid != 0 && window_pid == own_pid && registered.contains(&hwnd)
}

#[cfg(windows)]
fn window_pid(hwnd: windows_sys::Win32::Foundation::HWND) -> u32 {
    let mut pid = 0;
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

#[cfg(windows)]
pub(crate) fn owns(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    !hwnd.is_null() && LOGIN_WINDOWS.lock().is_ok_and(|registered|
        registered_own(&registered, hwnd as usize, window_pid(hwnd), std::process::id()))
}

#[cfg(windows)]
pub(crate) fn cancel(hwnd: windows_sys::Win32::Foundation::HWND) {
    dismiss(hwnd, "Controller");
}

#[cfg(windows)]
fn dismiss(hwnd: windows_sys::Win32::Foundation::HWND, source: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    if let Ok(registered) = LOGIN_WINDOWS.lock() {
        if registered_own(&registered, hwnd as usize, window_pid(hwnd), std::process::id()) {
            if unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } != 0 {
                crate::log::info(&format!("{source} dismissed the provider sign-in window"));
            } else {
                crate::log::warn("Failed to dismiss the provider sign-in window");
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    #[test]
    fn a_reused_login_handle_in_another_process_is_not_aster_sign_in() {
        let registered = [0x2A0B44usize];
        assert!(registered_own(&registered, 0x2A0B44, 77, 77));
        assert!(!registered_own(&registered, 0x2A0B44, 9120, 77));
        assert!(!registered_own(&registered, 0x2A0B44, 0, 77));
        assert!(!registered_own(&registered, 0x2A0B45, 77, 77));
        assert!(!registered_own(&registered, 0, 77, 77));
    }

    #[test]
    fn repeated_cancel_closes_only_registered_owned_login() {
        let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
        unsafe {
            let window = |owner| CreateWindowExW(0, class.as_ptr(), null(), WS_POPUP,
                0, 0, 1, 1, owner, null_mut(), null_mut(), null());
            let main = window(null_mut());
            assert!(!main.is_null());
            let login = window(main);
            assert!(!login.is_null());
            assert_eq!(GetWindow(login, GW_OWNER), main);
            LOGIN_WINDOWS.lock().unwrap().push(login as usize);
            cancel(login);
            cancel(login);
            cancel(main);
            let mut message = std::mem::zeroed();
            assert_ne!(PeekMessageW(&mut message, login, WM_CLOSE, WM_CLOSE, PM_REMOVE), 0);
            DispatchMessageW(&message);
            assert_eq!(IsWindow(login), 0);
            LOGIN_WINDOWS.lock().unwrap().retain(|id| *id != login as usize);
            cancel(login);
            assert_ne!(IsWindow(main), 0);
            assert_eq!(PeekMessageW(&mut message, main, WM_CLOSE, WM_CLOSE, PM_REMOVE), 0);
            DestroyWindow(main);
        }
    }
}
