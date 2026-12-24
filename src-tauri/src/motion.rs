//! Item 52: Aster's own animations run whatever Windows says. Windows 10 IoT and LTSC images ship with
//! "Show animations in Windows" (client-area animations) off, and WebView2 reports that to every page as
//! prefers-reduced-motion: reduce, so every transition in Aster's CSS and scripts went still. Andrea,
//! 21 Dec: there is no setting for it, Aster's screens always animate in full. Each WebView is told so
//! the way DevTools emulates a media feature, so the CSS media queries and matchMedia in scripts both
//! follow it without touching the hundreds of places that ask.

use crate::failure::{self, Code};

/// The DevTools call that makes the page see no reduced-motion preference.
fn emulation() -> String {
    serde_json::json!({ "features": [{ "name": "prefers-reduced-motion", "value": "no-preference" }] }).to_string()
}

#[cfg(windows)]
fn apply(view: &tauri::Webview) {
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use windows::core::{w, HSTRING};
    let label = view.label().to_owned();
    let payload = emulation();
    let scheduled = view.with_webview(move |webview| unsafe {
        let Ok(core) = webview.controller().CoreWebView2() else {
            return failure::warn(Code::MotionNotApplied, &format!("interface animations: no WebView in {label}"));
        };
        let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, _| {
            if result.is_err() { failure::warn(Code::MotionNotApplied, &format!("interface animations not applied to {label}")); }
            Ok(())
        }));
        let _ = core.CallDevToolsProtocolMethod(w!("Emulation.setEmulatedMedia"), &HSTRING::from(payload), &handler);
    });
    if scheduled.is_err() { failure::warn(Code::MotionNotApplied, "interface animations: WebView unavailable"); }
}

#[cfg(not(windows))]
fn apply(_view: &tauri::Webview) {}

/// A WebView Aster opens for its own interface (the Control Center window) animates in full too.
pub(crate) fn follow(view: &tauri::Webview) { apply(view); }

/// The page asks for it once it starts; the Control Center window is told at the same time.
#[tauri::command]
pub(crate) fn set_interface_motion(webview: tauri::Webview) {
    use tauri::Manager;
    apply(&webview);
    if webview.label() == "main" {
        if let Some(panel) = webview.app_handle().get_webview("control-center") { apply(&panel); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aster_always_animates() {
        assert!(emulation().contains("\"no-preference\""));
    }
}
