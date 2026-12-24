//! YouTube's television interface hosted as a child of Aster's main window.

use serde::Deserialize;
use tauri::{
    webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder},
    Emitter, Manager, PhysicalPosition, PhysicalSize, Rect, Url, Webview, WebviewUrl, Window,
};

const LABEL: &str = "youtube-site";
const MAIN: &str = "main";
const HOME: &str = "https://www.youtube.com/tv";
// The TV interface is selected by this child only. Aster remains the client brand.
const TV_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Cobalt/27.lts.3.1040976-gold (unlike Gecko) v8/13.8.258.54-jit gles Starboard/18, Aster_TV_x8664_2026/1.0 (Aster, Windows) Aster/1.0";
const PROFILE: &str = "youtube-site-webview";
const UNAVAILABLE: &str = "Could not open YouTube";
static VIEWER: tokio::sync::Mutex<Layout> = tokio::sync::Mutex::const_new(Layout::Hidden);

#[cfg(windows)]
pub(crate) fn identify_youtube_embeds(view: &Webview) {
    use webview2_com::{take_pwstr, WebResourceRequestedEventHandler};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_22, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT,
        COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_DOCUMENT,
    };
    use windows::core::{w, HSTRING, Interface, PWSTR};
    let referrer = HSTRING::from(format!("https://{}/", view.app_handle().config().identifier));
    let _ = view.with_webview(move |webview| unsafe {
        let Ok(core) = webview.controller().CoreWebView2() else { return; };
        let Ok(filters) = core.cast::<ICoreWebView2_22>() else { return; };
        if filters.AddWebResourceRequestedFilterWithRequestSourceKinds(w!("https://www.youtube-nocookie.com/embed/*"),
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_DOCUMENT).is_err() { return; }
        let mut token = 0;
        let _ = core.add_WebResourceRequested(&WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()); };
            let request = args.Request()?;
            let mut raw = PWSTR::null();
            request.Uri(&mut raw)?;
            let Ok(url) = Url::parse(&take_pwstr(raw)) else { return Ok(()); };
            if url.scheme() == "https" && url.host_str() == Some("www.youtube-nocookie.com")
                && url.path().strip_prefix("/embed/").is_some_and(youtube_id) {
                request.Headers()?.SetHeader(w!("Referer"), &referrer)?;
            }
            Ok(())
        })), &mut token);
    });
}

fn site_page(url: &Url) -> bool {
    url.scheme() == "https" && url.port().is_none() && url.username().is_empty() && url.password().is_none()
        // accounts.youtube.com: Google's sign-in returns to YouTube through its SetSID page there.
        && matches!(url.host_str(), Some("www.youtube.com" | "youtube.com" | "m.youtube.com" | "consent.youtube.com"
            | "consent.google.com" | "accounts.youtube.com" | "accounts.google.com"))
}

fn tv_page(url: &Url) -> bool {
    site_page(url) && matches!(url.host_str(), Some("www.youtube.com" | "youtube.com"))
        && matches!(url.path(), "/tv" | "/tv/")
}

fn youtube_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn tv_url(video_id: Option<&str>) -> Result<Url, String> {
    let mut url = Url::parse(HOME).map_err(|error| error.to_string())?;
    if let Some(id) = video_id {
        if !youtube_id(id) {
            return Err(UNAVAILABLE.into());
        }
        url.set_fragment(Some(&format!("/watch?v={id}")));
    }
    Ok(url)
}

fn main(caller: &Webview) -> Result<Window, String> {
    if caller.label() != MAIN { return Err(UNAVAILABLE.into()); }
    caller.app_handle().get_window(MAIN).ok_or_else(|| UNAVAILABLE.into())
}

/// Only dashboard cards have a custom rectangle, in fractions of the Aster viewport.
#[derive(Clone, Copy, Deserialize)]
pub(crate) struct SiteBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Clone, Copy)]
enum Layout {
    Hidden,
    Tv,
    Preview(SiteBounds),
}

impl Layout {
    // main can have page zoom in addition to Windows DPI scaling. A 1920 CSS px viewport
    // can therefore fill either 1920 or 3840 physical pixels without any DOM resize.
    // A child is always positioned relative to the client, even on a monitor left of primary.
    fn rect(self, size: PhysicalSize<u32>) -> Option<Rect> {
        if size.width == 0 || size.height == 0 { return None; }
        match self {
            Self::Hidden => None,
            Self::Tv => Some(Rect { position: PhysicalPosition::new(0, 0).into(), size: size.into() }),
            Self::Preview(SiteBounds { x, y, width, height }) => {
                if ![x, y, width, height].iter().all(|n| n.is_finite())
                    || width <= 0.0 || height <= 0.0 || width > 1.0 || height > 1.0
                    || x + width <= 0.0 || y + height <= 0.0 || x >= 1.0 || y >= 1.0 {
                    return None;
                }
                // Round edges together to keep partially offscreen cards aligned.
                let px = |value: f64| (value * f64::from(size.width)).round() as i32;
                let py = |value: f64| (value * f64::from(size.height)).round() as i32;
                let (left, top) = (px(x), py(y));
                let (w, h) = (px(x + width).checked_sub(left)?, py(y + height).checked_sub(top)?);
                if w <= 0 || h <= 0 { return None; }
                Some(Rect {
                    position: PhysicalPosition::new(left, top).into(),
                    size: PhysicalSize::new(w as u32, h as u32).into(),
                })
            }
        }
    }
}

const ENTER: &str = "(()=>{const d=document,r=d.documentElement;if(!r||!d.body)return;let s=d.getElementById('aster-enter');\
if(!s){s=d.createElement('style');s.id='aster-enter';s.textContent='@keyframes aster-enter{from{opacity:0}to{opacity:1}}\
html.aster-enter{background:#000!important}html.aster-enter body{animation:aster-enter .22s ease-out both}';r.appendChild(s)}\
r.classList.remove('aster-enter');void r.offsetWidth;r.classList.add('aster-enter');setTimeout(()=>r.classList.remove('aster-enter'),450)})()";

#[tauri::command]
pub(crate) async fn open_youtube_site(caller: Webview, video_id: Option<String>) -> Result<(), String> {
    let parent = main(&caller)?;
    let mut layout = VIEWER.lock().await;
    let bounds = Layout::Tv.rect(parent.inner_size().map_err(|error| error.to_string())?).ok_or(UNAVAILABLE)?;
    let app = caller.app_handle();
    let url = tv_url(video_id.as_deref())?;
    if let Some(view) = app.get_webview(LABEL) {
        #[cfg(windows)]
        keys::stop();
        view.hide().map_err(|error| error.to_string())?;
        *layout = Layout::Hidden;
        view.set_bounds(bounds).map_err(|error| error.to_string())?;
        return view.navigate(url).map_err(|error| error.to_string());
    }
    let mut builder = WebviewBuilder::new(LABEL, WebviewUrl::External(url))
        .auto_resize()
        .focused(false)
        .user_agent(TV_AGENT)
        .data_directory(crate::paths::get().webview(PROFILE))
        .disable_drag_drop_handler()
        .devtools(false)
        .initialization_script_for_all_frames(include_str!("youtube_site_navigation.js"))
        .on_navigation(site_page)
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_page_load(|view, page| {
            if page.event() == PageLoadEvent::Finished && site_page(page.url()) {
                let _ = view.app_handle().emit_to(MAIN, "youtube-viewer-ready", ());
            }
        });
    if let Some(args) = crate::login_window::browser_args(app) {
        builder = builder.additional_browser_args(args);
    }
    let child = parent.add_child(builder, bounds.position, bounds.size)
        .map_err(|error| error.to_string())?;
    *layout = Layout::Hidden;
    if let Err(error) = child.hide() {
        let _ = child.close();
        return Err(error.to_string());
    }
    #[cfg(windows)]
    if let Err(error) = bridge_exit(&child) {
        let _ = child.close();
        return Err(error);
    }
    Ok(())
}

#[cfg(windows)]
fn bridge_exit(view: &Webview) -> Result<(), String> {
    use webview2_com::{take_pwstr, NavigationCompletedEventHandler, WebMessageReceivedEventHandler};
    use windows::core::PWSTR;
    let app = view.app_handle().clone();
    view.with_webview(move |webview| unsafe {
        let Ok(core) = webview.controller().CoreWebView2() else { return; };
        let exit_app = app.clone();
        let mut token = 0;
        let _ = core.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()); };
            let mut raw = PWSTR::null();
            args.TryGetWebMessageAsString(&mut raw)?;
            if take_pwstr(raw) != "aster-youtube-exit" { return Ok(()); }
            let mut source = PWSTR::null();
            args.Source(&mut source)?;
            if Url::parse(&take_pwstr(source)).is_ok_and(|url| tv_page(&url)) {
                let _ = exit_app.emit_to(MAIN, "youtube-viewer-exit", ());
            }
            Ok(())
        })), &mut token);
        let mut token = 0;
        let _ = core.add_NavigationCompleted(&NavigationCompletedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()); };
            let mut success = windows::core::BOOL(0);
            args.IsSuccess(&mut success)?;
            if !success.as_bool() {
                use webview2_com::Microsoft::Web::WebView2::Win32::{
                    COREWEBVIEW2_WEB_ERROR_STATUS, COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED,
                };
                let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                args.WebErrorStatus(&mut status)?;
                if status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED {
                    let _ = app.emit_to(MAIN, "youtube-viewer-error", ());
                }
            }
            Ok(())
        })), &mut token);
    }).map_err(|error| error.to_string())
}

// Native auto_resize follows each resize. Reconcile once Windows has settled on the
// final DPI, or when returning to the app. A pending resize must never expand a card,
// reveal a hidden viewer or restart the video.
pub(crate) async fn refit_youtube_site(app: &tauri::AppHandle) -> Result<(), String> {
    let layout = VIEWER.lock().await;
    if matches!(*layout, Layout::Hidden) { return Ok(()); }
    let (Some(parent), Some(view)) = (app.get_window(MAIN), app.get_webview(LABEL)) else { return Ok(()); };
    if parent.is_minimized().unwrap_or(false) { return Ok(()); }
    if let Some(bounds) = layout.rect(parent.inner_size().map_err(|error| error.to_string())?) {
        view.set_bounds(bounds).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn resize_youtube_site(caller: Webview) -> Result<(), String> {
    main(&caller)?;
    refit_youtube_site(caller.app_handle()).await
}

#[tauri::command]
pub(crate) async fn close_youtube_site(caller: Webview) -> Result<(), String> {
    main(&caller)?;
    let mut layout = VIEWER.lock().await;
    #[cfg(windows)]
    keys::stop();
    if let Some(view) = caller.app_handle().get_webview(LABEL) {
        view.close().map_err(|error| error.to_string())?;
        let _ = caller.set_focus();
    }
    *layout = Layout::Hidden;
    Ok(())
}

#[tauri::command]
pub(crate) async fn set_youtube_site_visible(caller: Webview, visible: bool, preview: Option<SiteBounds>) -> Result<(), String> {
    let parent = main(&caller)?;
    let mut layout = VIEWER.lock().await;
    if let Some(view) = caller.app_handle().get_webview(LABEL) {
        if let Some(preview) = preview {
            #[cfg(windows)]
            {
                keys::stop();
                viewer_input(&view, &parent, false)?;
            }
            let card = Layout::Preview(preview);
            let Some(rect) = card.rect(parent.inner_size().map_err(|error| error.to_string())?) else {
                // The old card may have left the viewport during a display change.
                view.hide().map_err(|error| error.to_string())?;
                *layout = Layout::Hidden;
                let _ = caller.set_focus();
                return Ok(());
            };
            view.set_bounds(rect).map_err(|error| error.to_string())?;
            view.set_zoom(preview.width.clamp(0.25, 1.0)).map_err(|error| error.to_string())?;
            view.show().map_err(|error| error.to_string())?;
            *layout = card;
            let _ = caller.set_focus();
        } else if visible {
            // Andrea, 16 Dec: back from the window dashboard the page stayed black for a while. Which way it came back is logged.
            let from = match *layout { Layout::Preview(_) => "card", Layout::Tv => "full", _ => "hidden" };
            crate::log::info(&format!("YouTube viewer: full screen from {from}"));
            if let Some(bounds) = Layout::Tv.rect(parent.inner_size().map_err(|error| error.to_string())?) {
                view.set_bounds(bounds).map_err(|error| error.to_string())?;
            }
            view.set_zoom(1.0).map_err(|error| error.to_string())?;
            #[cfg(windows)]
            viewer_input(&view, &parent, true)?;
            // The page comes up out of Aster's black instead of all at once. The animation ends on a
            // fully visible page whatever else happens, and a page that refuses the style simply appears.
            let _ = view.eval("window.dispatchEvent(new Event('aster-viewer-show'))");
            let _ = view.eval(ENTER);
            view.show().map_err(|error| error.to_string())?;
            *layout = Layout::Tv;
            #[cfg(windows)]
            {
                keys::start(parent.hwnd().map_err(|error| error.to_string())?.0 as isize);
                if crate::guide::sdl_pad_connected() { let _ = view.set_focus(); }
            }
        } else {
            #[cfg(windows)]
            keys::stop();
            view.hide().map_err(|error| error.to_string())?;
            *layout = Layout::Hidden;
            let _ = caller.set_focus();
        }
    }
    Ok(())
}

#[cfg(windows)]
fn viewer_input(view: &Webview, parent: &Window, enabled: bool) -> Result<(), String> {
    use windows::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::{Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::{GetClassNameW, GetParent}};
    let owner = parent.hwnd().map_err(|error| error.to_string())?.0 as isize;
    view.with_webview(move |platform| unsafe {
        let mut hwnd = HWND::default();
        if platform.controller().ParentWindow(&mut hwnd).is_err() || hwnd.0.is_null()
            || GetParent(hwnd.0) as isize != owner { return; }
        let mut class = [0u16; 32];
        let length = GetClassNameW(hwnd.0, class.as_mut_ptr(), class.len() as i32);
        if length == 11 && class[..11].iter().copied().eq("WRY_WEBVIEW".encode_utf16()) {
            EnableWindow(hwnd.0, i32::from(enabled));
        }
    }).map_err(|error| error.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SiteAction { Up, Down, Left, Right, Select, Back, PlayPause }

#[tauri::command]
pub(crate) async fn youtube_site_action(caller: Webview, action: SiteAction, browser_pad: Option<bool>) -> Result<(), String> {
    main(&caller)?;
    #[cfg(windows)]
    if !browser_pad.unwrap_or(false) || !crate::guide::sdl_pad_connected() {
        keys::press(caller.app_handle(), action, browser_pad.unwrap_or(false).then_some(caller.clone()));
    }
    #[cfg(not(windows))]
    let _ = (action, browser_pad);
    Ok(())
}

#[cfg(windows)]
pub(crate) use keys::TvPad;

#[cfg(windows)]
mod keys {
    use super::{SiteAction, Webview, LABEL};
    use crate::app_controller::{AxisReader, ButtonReader};
    use std::{ffi::c_void, sync::atomic::{AtomicIsize, AtomicU32, Ordering}, time::{Duration, Instant}};
    use tauri::{AppHandle, Manager};
    use tokio::sync::{Mutex, oneshot};
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use windows::core::{w, HSTRING};
    use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::GetForegroundWindow};

    static OWNER: AtomicIsize = AtomicIsize::new(0);
    static GENERATION: AtomicU32 = AtomicU32::new(0);
    static INPUT: Mutex<()> = Mutex::const_new(());
    const BACK_BUTTON: i32 = 1;
    const LEFT_SHOULDER: i32 = 9;
    const BACK_BUTTONS: u32 = (1 << BACK_BUTTON) | (1 << LEFT_SHOULDER);

    pub(super) fn start(owner: isize) {
        OWNER.store(owner, Ordering::Release);
    }

    pub(super) fn stop() {
        OWNER.store(0, Ordering::Release);
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }

    fn foreground(owner: isize) -> bool {
        owner != 0 && OWNER.load(Ordering::Acquire) == owner && unsafe { GetForegroundWindow() } as isize == owner
    }

    // CDP input belongs to this WebView and is routed to its focused frame,
    // including the consent iframe. Pair the key phases on the UI thread
    // asynchronously so the native message pump never waits for Chromium.
    async fn dispatch(view: &Webview, owner: isize, generation: u32, kind: &str, key: &str, code: u16) -> bool {
        let payload = serde_json::json!({ "type": kind, "key": key, "code": key, "windowsVirtualKeyCode": code }).to_string();
        let (send, receive) = oneshot::channel();
        let scheduled = view.with_webview(move |webview| unsafe {
            if !foreground(owner) || GENERATION.load(Ordering::Acquire) != generation { return; }
            let Ok(core) = webview.controller().CoreWebView2() else { return; };
            let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, _| {
                let _ = send.send(result.is_ok());
                Ok(())
            }));
            let _ = core.CallDevToolsProtocolMethod(w!("Input.dispatchKeyEvent"), &HSTRING::from(payload), &handler);
        });
        scheduled.is_ok() && matches!(tokio::time::timeout(Duration::from_millis(650), receive).await, Ok(Ok(true)))
    }

    pub(super) fn press(app: &AppHandle, action: SiteAction, browser_pad: Option<Webview>) {
        let owner = OWNER.load(Ordering::Acquire);
        let generation = GENERATION.load(Ordering::Acquire);
        let queued_at = Instant::now();
        if !foreground(owner) { return; }
        let Some(view) = app.get_webview(LABEL) else { return; };
        // The page only hides its CSS pointer; Windows' own shapes over it must go too, without waiting for
        // the mouse to rest. Otherwise a mouse touched once kept its arrow while the pad was in use.
        let _ = app.run_on_main_thread(move || crate::native_cursor::hide_for_site_pad(owner));
        let (key, code) = match action {
            SiteAction::Up => ("ArrowUp", 38), SiteAction::Down => ("ArrowDown", 40),
            SiteAction::Left => ("ArrowLeft", 37), SiteAction::Right => ("ArrowRight", 39),
            SiteAction::Select => ("Enter", 13), SiteAction::Back => ("Escape", 27),
            SiteAction::PlayPause => ("MediaPlayPause", 179),
        };
        tauri::async_runtime::spawn(async move {
            let _serial = INPUT.lock().await;
            if queued_at.elapsed() > Duration::from_millis(350) { return; }
            if dispatch(&view, owner, generation, "rawKeyDown", key, code).await {
                dispatch(&view, owner, generation, "keyUp", key, code).await;
            }
            if let Some(main) = browser_pad.filter(|_| foreground(owner) && GENERATION.load(Ordering::Acquire) == generation) {
                let _ = main.set_focus();
            }
        });
    }

    #[derive(Default)]
    pub(crate) struct TvPad {
        device: Option<(u32, u32)>,
        armed: bool,
        held: Option<(SiteAction, Instant)>,
    }

    impl TvPad {
        pub(crate) fn owns_navigation(window: HWND) -> bool {
            foreground(window as isize)
        }

        pub(crate) fn main_navigation_buttons(held_back: &mut u32, buttons: u32, owner: bool) -> u32 {
            // Keep each claimed button with the site until that physical button is up.
            *held_back &= buttons;
            if owner { *held_back |= buttons & BACK_BUTTONS; }
            buttons & !*held_back
        }

        pub(crate) fn tick(&mut self, app: &AppHandle, window: HWND, pad: Option<(u32, *mut c_void)>, axis: AxisReader, button: ButtonReader) {
            let Some((id, pad)) = pad.filter(|_| foreground(window as isize)) else {
                if self.device.is_some() { *self = Self::default(); }
                return;
            };
            let device = Some((id, GENERATION.load(Ordering::Acquire)));
            if self.device != device {
                let armed = self.armed && self.device.is_some_and(|(_, generation)| Some(generation) == device.map(|(_, generation)| generation));
                *self = Self { device, armed, ..Self::default() };
            }
            let action = unsafe {
                let x = axis(pad, 0);
                let y = axis(pad, 1);
                if button(pad, BACK_BUTTON) || button(pad, LEFT_SHOULDER) { Some(SiteAction::Back) }
                else if button(pad, 0) { Some(SiteAction::Select) }
                else if button(pad, 2) { Some(SiteAction::PlayPause) }
                else if button(pad, 11) || (y < -16000 && y.unsigned_abs() >= x.unsigned_abs()) { Some(SiteAction::Up) }
                else if button(pad, 12) || (y > 16000 && y.unsigned_abs() >= x.unsigned_abs()) { Some(SiteAction::Down) }
                else if button(pad, 13) || x < -16000 { Some(SiteAction::Left) }
                else if button(pad, 14) || x > 16000 { Some(SiteAction::Right) }
                else { None }
            };
            let Some(action) = action else {
                self.armed = true;
                self.held = None;
                return;
            };
            if !self.armed { return; }
            let repeatable = matches!(action, SiteAction::Up | SiteAction::Down | SiteAction::Left | SiteAction::Right);
            let now = Instant::now();
            let repeat = self.held.is_some_and(|(previous, _)| previous == action);
            if repeat && !self.held.is_some_and(|(_, next)| repeatable && now >= next) { return; }
            self.held = Some((action, now + Duration::from_millis(if repeat { 85 } else { 360 })));
            press(app, action, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tv_covers_the_current_client_even_when_the_css_viewport_does_not_change() {
        for (width, height, dpi) in [
            (1920, 1080, 1.0), (3840, 2160, 1.0), (3840, 2160, 1.5),
            (2560, 1440, 1.25), (3440, 1440, 1.0), (3840, 2160, 2.5), (1920, 1080, 1.0),
        ] {
            let client = PhysicalSize::new(width, height);
            let rect = Layout::Tv.rect(client).unwrap();
            assert_eq!(rect.position.to_physical::<i32>(dpi), PhysicalPosition::new(0, 0));
            assert_eq!(rect.size.to_physical::<u32>(dpi), client);
        }
    }

    #[test]
    fn dashboard_refit_preserves_card_and_return_restores_tv() {
        let frame = Layout::Preview(SiteBounds { x: -0.125, y: 0.25, width: 0.25, height: 0.25 });
        for multiplier in [1, 2, 1] {
            let client = PhysicalSize::new(1920 * multiplier, 1080 * multiplier);
            let card = frame.rect(client).unwrap();
            let pos = card.position.to_physical::<i32>(1.5);
            assert_eq!((pos.x, pos.y), (-240 * multiplier as i32, 270 * multiplier as i32));
            assert_eq!(card.size.to_physical::<u32>(1.5), PhysicalSize::new(480 * multiplier, 270 * multiplier));
            assert!(Layout::Hidden.rect(client).is_none());
            assert_eq!(Layout::Tv.rect(client).unwrap().size.to_physical::<u32>(1.5), client);
        }
    }

    #[test]
    fn empty_client_or_stale_card_is_not_a_visible_surface() {
        assert!(Layout::Tv.rect(PhysicalSize::new(0, 1080)).is_none());
        assert!(Layout::Tv.rect(PhysicalSize::new(1920, 0)).is_none());
        for (x, width) in [(0.0, f64::NAN), (1.0, 0.1), (-0.5, 0.5), (0.0, 1.1), (0.0, 0.0)] {
            let invalid = Layout::Preview(SiteBounds { x, y: 0.1, width, height: 0.3 });
            assert!(invalid.rect(PhysicalSize::new(1920, 1080)).is_none());
        }
    }

    #[test]
    fn youtube_navigation_is_confined_to_its_website_and_sign_in() {
        for raw in [HOME, "https://consent.youtube.com/m", "https://consent.google.com/m", "https://accounts.google.com/ServiceLogin",
            "https://accounts.youtube.com/accounts/SetSID"] {
            assert!(site_page(&Url::parse(raw).unwrap()));
        }
        for raw in ["https://www.youtube.com.attacker.invalid/", "https://user@www.youtube.com/", "http://www.youtube.com/", "https://www.youtube.com:8443/", "file:///C:/test.html"] {
            assert!(!site_page(&Url::parse(raw).unwrap()));
        }
    }

    #[test]
    fn youtube_video_opens_inside_the_tv_route() {
        assert_eq!(tv_url(None).unwrap().as_str(), HOME);
        let url = tv_url(Some("aqz-KE-bpKQ")).unwrap();
        assert!(tv_page(&url));
        assert_eq!(url.fragment(), Some("/watch?v=aqz-KE-bpKQ"));
        assert!(tv_url(Some("not/an/id")).is_err());
        assert!(!tv_page(&Url::parse("https://www.youtube.com/watch?v=aqz-KE-bpKQ").unwrap()));
    }
}
