use std::{collections::VecDeque, sync::Mutex, time::Duration};
use tauri::{webview::{NewWindowResponse, WebviewBuilder}, AppHandle, LogicalPosition, LogicalSize, Manager, Url, Webview, WebviewUrl};

const PANEL: &str = "artwork-provider-account";
const UNAVAILABLE: &str = "Could not open the account page";

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Provider { SteamGridDB, Iidb }

impl Provider {
    fn start(self) -> &'static str {
        match self {
            Self::SteamGridDB => "https://www.steamgriddb.com/profile/preferences/api",
            Self::Iidb => "https://accounts.iisu.network/",
        }
    }

    fn allows(self, url: &Url) -> bool {
        if url.scheme() != "https" || url.port().is_some() || !url.username().is_empty() || url.password().is_some() { return false; }
        let host = url.host_str().unwrap_or_default();
        match self {
            Self::SteamGridDB => matches!(host, "steamgriddb.com" | "www.steamgriddb.com" | "steamcommunity.com" | "www.steamcommunity.com" | "login.steampowered.com" | "store.steampowered.com"),
            Self::Iidb => matches!(host, "accounts.iisu.network" | "accounts.google.com" | "discord.com"),
        }
    }
}

struct Session { request: String, owner: usize, closed: bool }

#[derive(Default)]
struct PanelState {
    active: Option<Session>,
    early_closes: VecDeque<String>,
}

impl PanelState {
    fn open(&mut self, session: Session) -> Result<bool, String> {
        if let Some(index) = self.early_closes.iter().position(|request| request == &session.request) {
            self.early_closes.remove(index);
            return Ok(false);
        }
        if self.active.is_some() { return Err(UNAVAILABLE.into()); }
        self.active = Some(session);
        Ok(true)
    }

    fn close(&mut self, request: String) {
        if let Some(active) = self.active.as_mut().filter(|active| active.request == request) {
            active.closed = true;
        } else if !self.early_closes.contains(&request) {
            // Escape can arrive while the command to open the native child is still starting.
            if self.early_closes.len() >= 8 { self.early_closes.pop_front(); }
            self.early_closes.push_back(request);
        }
    }
}

static PANEL_STATE: Mutex<PanelState> = Mutex::new(PanelState { active: None, early_closes: VecDeque::new() });

#[cfg(windows)]
pub(crate) fn owns(window: windows_sys::Win32::Foundation::HWND) -> bool {
    !window.is_null() && PANEL_STATE.lock().unwrap().active.as_ref().is_some_and(|s| s.owner == window as usize)
}

#[cfg(windows)]
pub(crate) fn cancel_for_window(window: windows_sys::Win32::Foundation::HWND) {
    if let Some(s) = PANEL_STATE.lock().unwrap().active.as_mut().filter(|s| s.owner != 0 && s.owner == window as usize) { s.closed = true; }
}

#[tauri::command]
pub(crate) fn close_artwork_account(caller: Webview, request: String) -> Result<(), String> {
    if caller.label() != "main" || request.is_empty() || request.len() > 64 { return Err(UNAVAILABLE.into()); }
    PANEL_STATE.lock().unwrap().close(request);
    Ok(())
}

#[tauri::command]
pub(crate) async fn open_artwork_account(app: AppHandle, caller: Webview, request: String, provider: Provider) -> Result<(), String> {
    if caller.label() != "main" || request.is_empty() || request.len() > 64 { return Err(UNAVAILABLE.into()); }
    let main = app.get_window("main").ok_or(UNAVAILABLE)?;
    let size = main.inner_size().map_err(|_| UNAVAILABLE)?;
    let scale = main.scale_factor().map_err(|_| UNAVAILABLE)?;
    let (width, height) = (size.width as f64 / scale, size.height as f64 / scale);
    #[cfg(windows)]
    let owner = main.hwnd().map_err(|_| UNAVAILABLE)?.0 as usize;
    #[cfg(not(windows))]
    let owner = 0;
    if !PANEL_STATE.lock().unwrap().open(Session { request: request.clone(), owner, closed: false })? {
        return Ok(());
    }
    struct Cleanup;
    impl Drop for Cleanup { fn drop(&mut self) { PANEL_STATE.lock().unwrap().active = None; } }
    let _cleanup = Cleanup;
    let popup = app.clone();
    let mut builder = WebviewBuilder::new(PANEL, WebviewUrl::External(Url::parse(provider.start()).unwrap()))
        .auto_resize().disable_drag_drop_handler().devtools(false).incognito(true)
        .data_directory(crate::paths::get().main_webview().to_path_buf())
        .initialization_script(crate::login_window::scrollbar_script(&app))
        .initialization_script("window.addEventListener('keydown',e=>{if(e.key==='Escape'&&!e.isComposing){e.preventDefault();location.assign('https://aster.invalid/close-artwork-account')}},true)")
        .on_navigation(move |url| {
            if url.as_str() == "https://aster.invalid/close-artwork-account" {
                if let Some(session) = PANEL_STATE.lock().unwrap().active.as_mut().filter(|session| session.request == request) {
                    session.closed = true;
                }
                return false;
            }
            provider.allows(url)
        })
        .on_new_window(move |url, _| {
            if provider.allows(&url) {
                if let Some(child) = popup.get_webview(PANEL) {
                    tauri::async_runtime::spawn(async move { let _ = child.navigate(url); });
                }
            }
            NewWindowResponse::Deny
        });
    if let Some(args) = crate::login_window::browser_args(&app) { builder = builder.additional_browser_args(args); }
    if !PANEL_STATE.lock().unwrap().active.as_ref().is_some_and(|session| !session.closed) {
        return Ok(());
    }
    // Same frame as the panel's loader (amazon-signin.css): no header above it, the hint bar under it.
    let place = LogicalPosition::new(width * 0.04, height * 0.05);
    let child = main.add_child(builder, place,
        LogicalSize::new(width * 0.92, height * 0.82)).map_err(|_| UNAVAILABLE)?;
    let _ = child.set_focus();
    while PANEL_STATE.lock().unwrap().active.as_ref().is_some_and(|s| !s.closed) && app.get_webview(PANEL).is_some() {
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    let _ = child.close();
    let _ = caller.set_focus();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_closes_racing_with_open_are_bounded_and_correlated() {
        let new_session = |request: &str| Session { request: request.into(), owner: 1, closed: false };
        let mut panel = PanelState::default();
        for index in 0..10 { panel.close(format!("previous-{index}")); }
        assert_eq!(panel.early_closes.len(), 8);
        assert!(panel.open(new_session("current")).unwrap());
        assert!(!panel.open(new_session("previous-9")).unwrap());
        assert!(panel.open(new_session("other")).is_err());
        assert!(!panel.active.as_ref().unwrap().closed);
        panel.close("current".into());
        assert!(panel.active.as_ref().unwrap().closed);
        panel.active = None;
        assert!(panel.open(new_session("next")).unwrap());
        assert!(!panel.active.unwrap().closed);
    }
}
