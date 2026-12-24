//! Aster's game compositor, the way gamescope works: the game never shows itself on the TV. Windows
//! hands Aster every frame the game draws (Windows.Graphics.Capture, the API of the Game Bar and OBS),
//! and Aster puts it on its own full-screen surface, in HDR (scRGB), scaled to the TV with the game's proportions and
//! black around it. The game keeps the foreground, so the pad and keyboard still reach it; the surface
//! lets the mouse through. Nothing is loaded into the game, so anti-cheat games are fine.
//!
//! Andrea, 17 Dec: «Io voglio che tu faccia esattamente quello che stiamo promettendo di fare.»
//! Before this, the «compositor» was a black matte behind a resized window, and most games drew straight
//! to the screen (mode=direct in the log).
//!
//! The surface shows only while the game's own window is in front and Aster shows nothing over it; a
//! dialog of the game, another program or Aster's Home take the screen back at once. If Windows gives no
//! picture within a few seconds (protected content, a game that refuses capture) the surface never appears.

use std::{
    collections::HashMap,
    sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use windows::{
    core::Interface,
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::{HMODULE, HWND as WinHwnd},
        Graphics::{
            Direct2D::{Common::*, *},
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            DirectComposition::{DCompositionCreateDevice, IDCompositionDevice},
            Dxgi::{Common::*, *},
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
            RoInitialize, RO_INIT_MULTITHREADED,
        },
    },
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, RECT},
    Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
    System::{LibraryLoader::GetModuleHandleW, Threading::{CreateEventW, SetEvent}},
    UI::WindowsAndMessaging::*,
};

/// How long Windows may take to deliver the first picture before Aster gives up on this window.
const FIRST_FRAME: Duration = Duration::from_secs(4);

static ACTIVE: LazyLock<Mutex<HashMap<isize, Arc<AtomicBool>>>> = LazyLock::new(Default::default);

/// Present the game window `source` of process `pid`. Returns once capture has started, or failed.
pub(crate) fn start(source: HWND, pid: u32, game_id: &str) -> bool {
    let key = source as isize;
    let stop = {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if active.contains_key(&key) { return true; }
        let stop = Arc::new(AtomicBool::new(false));
        active.insert(key, stop.clone());
        stop
    };
    let id = game_id.to_owned();
    let (ready, started) = mpsc::sync_channel(1);
    let spawned = std::thread::Builder::new().name("game-presenter".into()).spawn(move || {
        let outcome = unsafe { run(key as HWND, stop, &ready) };
        ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
        match outcome {
            Ok(reason) => crate::log::info(&format!("game compositor {id}: pid={pid} ended ({reason})")),
            Err(error) => {
                crate::log::warn(&format!("game compositor {id}: pid={pid} unavailable: {error}"));
                let _ = ready.try_send(false);
            }
        }
    });
    if spawned.is_err() {
        ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
        return false;
    }
    started.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

fn monitor_of(source: HWND) -> Option<RECT> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..unsafe { std::mem::zeroed() } };
    let monitor = unsafe { MonitorFromWindow(source, MONITOR_DEFAULTTONEAREST) };
    (!monitor.is_null() && unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info.rcMonitor)
}

/// The game's picture fitted into the screen, with its proportions, centred.
fn fit(screen: (f32, f32), content: (f32, f32)) -> D2D_RECT_F {
    let (sw, sh) = screen;
    let (cw, ch) = (content.0.max(1.0), content.1.max(1.0));
    let scale = (sw / cw).min(sh / ch);
    let (w, h) = (cw * scale, ch * scale);
    let (left, top) = ((sw - w) / 2.0, (sh - h) / 2.0);
    D2D_RECT_F { left, top, right: left + w, bottom: top + h }
}

/// The surface shows only while the game's own window is in front and Aster shows nothing over it.
fn should_show(source: HWND) -> bool {
    unsafe {
        GetForegroundWindow() == source && IsIconic(source) == 0 && IsWindowVisible(source) != 0
            && !crate::guide::presented()
            // Not cloaked, drawn and of a real size on a monitor: the foreground alone proves nothing.
            && crate::window_dashboard::front_facts(source, false).is_some_and(crate::window_dashboard::seen_by_player)
    }
}

/// Item 52: Aster's Home is open over this game and one of Aster's windows (or none, mid-switch) is in front.
fn under_home(source: HWND) -> bool {
    // Not while the window manager is handing the screen to the window chosen in it.
    if !crate::guide::covers_screen() || crate::guide::presented_window().is_some_and(|window| window != source as isize) {
        return false;
    }
    let front = unsafe { GetForegroundWindow() };
    let mut pid = 0;
    if !front.is_null() { unsafe { GetWindowThreadProcessId(front, &mut pid); } }
    front.is_null() || pid == std::process::id()
}

/// After the Home closes, the game may need a moment to come back (restored from a minimize, first
/// frame redrawn). Meanwhile the last picture stays on the TV instead of the desktop.
const RETURN_HOLD: Duration = Duration::from_millis(1500);

/// What the surface does on this turn of the loop.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View { Live, Hold, Hidden }

fn view(live: bool, under: bool, returning: bool) -> View {
    if live { View::Live } else if under || returning { View::Hold } else { View::Hidden }
}

unsafe extern "system" fn surface_proc(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_NCHITTEST => HTTRANSPARENT as isize,
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

unsafe fn create_surface(screen: RECT) -> Result<HWND, String> {
    static CLASS_READY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let class = windows_sys::core::w!("Aster.GameCompositor");
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    if !*CLASS_READY.get_or_init(|| unsafe { RegisterClassW(&WNDCLASSW {
        hInstance: instance, lpszClassName: class, lpfnWndProc: Some(surface_proc), ..std::mem::zeroed()
    }) } != 0) {
        return Err("window class".into());
    }
    let window = unsafe { CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP,
        class, windows_sys::core::w!("Aster"), WS_POPUP,
        screen.left, screen.top, screen.right - screen.left, screen.bottom - screen.top,
        std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null()) };
    if window.is_null() { return Err("window".into()); }
    unsafe { SetLayeredWindowAttributes(window, 0, 255, LWA_ALPHA); }
    Ok(window)
}

fn bitmap_properties(target: bool) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_R16G16B16A16_FLOAT, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: if target { D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW } else { D2D1_BITMAP_OPTIONS_NONE },
        ..Default::default()
    }
}

unsafe fn target_bitmap(context: &ID2D1DeviceContext, chain: &IDXGISwapChain1) -> windows::core::Result<ID2D1Bitmap1> {
    let buffer: IDXGISurface = unsafe { chain.GetBuffer(0)? };
    let properties = bitmap_properties(true);
    unsafe { context.CreateBitmapFromDxgiSurface(&buffer, Some(&properties)) }
}

/// Linear scRGB (Rec. 709 primaries, gamma 1.0): the colour space of Windows HDR.
fn scrgb(chain: &IDXGISwapChain1) -> Result<(), String> {
    let chain: IDXGISwapChain3 = chain.cast().map_err(|e| format!("HDR swap chain: {e}"))?;
    unsafe { chain.SetColorSpace1(DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709) }.map_err(|e| format!("HDR colour space: {e}"))
}

struct Surface(HWND);
impl Drop for Surface {
    fn drop(&mut self) { unsafe { DestroyWindow(self.0); } }
}

struct Event(windows_sys::Win32::Foundation::HANDLE);
impl Drop for Event {
    fn drop(&mut self) { unsafe { CloseHandle(self.0); } }
}

unsafe fn run(source: HWND, stop: Arc<AtomicBool>, ready: &mpsc::SyncSender<bool>) -> Result<&'static str, String> {
    let error = |step: &'static str| move |e: windows::core::Error| format!("{step}: {e}");
    unsafe { let _ = RoInitialize(RO_INIT_MULTITHREADED); }

    // Direct3D and the capture of the game's window.
    let (mut device, mut context3d) = (None, None);
    unsafe { D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context3d)) }.map_err(error("Direct3D"))?;
    let device = device.ok_or("Direct3D device")?;
    let dxgi: IDXGIDevice = device.cast().map_err(error("DXGI device"))?;
    let direct3d: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
        .and_then(|device| device.cast()).map_err(error("WinRT device"))?;
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(error("capture"))?;
    let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(WinHwnd(source as _)) }.map_err(error("capture item"))?;
    let mut size = item.Size().map_err(error("capture size"))?;
    // HDR end to end: Windows hands the frames in scRGB half floats (an SDR game stays within 0..1, an HDR
    // game goes above), and the surface keeps them in scRGB, so the TV receives the game's own HDR.
    let format = DirectXPixelFormat::R16G16B16A16Float;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&direct3d, format, 2, size).map_err(error("frame pool"))?;
    let session = pool.CreateCaptureSession(&item).map_err(error("capture session"))?;
    // Windows 11 draws no yellow border and no cursor; older builds keep theirs.
    let _ = session.SetIsBorderRequired(false);
    let _ = session.SetIsCursorCaptureEnabled(false);
    let event = Event(unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) });
    if event.0.is_null() { return Err("event".into()); }
    let signal = event.0 as isize;
    pool.FrameArrived(&TypedEventHandler::new(move |_, _| { unsafe { SetEvent(signal as _); } Ok(()) }))
        .map_err(error("frame event"))?;

    // Aster's surface over the TV, drawn through DirectComposition.
    let mut screen = monitor_of(source).ok_or("no screen")?;
    let surface = Surface(unsafe { create_surface(screen)? });
    let (mut width, mut height) = ((screen.right - screen.left) as u32, (screen.bottom - screen.top) as u32);
    let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.map_err(error("DXGI factory"))?;
    let description = DXGI_SWAP_CHAIN_DESC1 {
        Width: width, Height: height, Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT, BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH, SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_IGNORE, ..Default::default()
    };
    let chain = unsafe { factory.CreateSwapChainForComposition(&device, &description, None) }.map_err(error("swap chain"))?;
    scrgb(&chain)?;
    let composition: IDCompositionDevice = unsafe { DCompositionCreateDevice(&dxgi) }.map_err(error("composition"))?;
    let composition_target = unsafe { composition.CreateTargetForHwnd(WinHwnd(surface.0 as _), true) }.map_err(error("composition target"))?;
    let visual = unsafe { composition.CreateVisual() }.map_err(error("visual"))?;
    unsafe {
        visual.SetContent(&chain).map_err(error("visual content"))?;
        composition_target.SetRoot(&visual).map_err(error("visual root"))?;
        composition.Commit().map_err(error("commit"))?;
    }
    let factory2d: ID2D1Factory1 = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }.map_err(error("Direct2D"))?;
    let device2d = unsafe { factory2d.CreateDevice(&dxgi) }.map_err(error("Direct2D device"))?;
    let context = unsafe { device2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }.map_err(error("Direct2D context"))?;
    let mut target = Some(unsafe { target_bitmap(&context, &chain) }.map_err(error("target"))?);
    session.StartCapture().map_err(error("start capture"))?;
    let _ = ready.try_send(true);

    let started = Instant::now();
    let mut first_frame: Option<Instant> = None;
    let mut shown = false;
    // Item 52. The Home used to hide this surface the moment it was asked for, before its own window had
    // painted: for a frame or more the TV showed the raw game window (at its own size, the desktop around
    // it), and a game that minimizes or blanks itself when it loses the foreground left the screen black.
    // Now the last picture of the game stays under the Home, frozen, and the surface keeps its place in
    // the stack (the Home's windows are raised above it), until the game is live in front again.
    let mut hold_until: Option<Instant> = None;
    let mut held = false;
    let black = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    let source_properties = bitmap_properties(false);
    let reason = loop {
        if stop.load(Ordering::Acquire) { break "stopped by Aster"; }
        if unsafe { IsWindow(source) } == 0 { break "game window closed"; }
        unsafe {
            MsgWaitForMultipleObjects(1, &event.0, 0, 16, QS_ALLINPUT);
            let mut msg = std::mem::zeroed::<MSG>();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 { DispatchMessageW(&msg); }
        }
        // Only the newest picture matters.
        let mut latest = None;
        while let Ok(frame) = pool.TryGetNextFrame() { latest = Some(frame); }
        // While Aster or another window is in front, frames are taken and dropped: nothing is drawn.
        if let Some(frame) = latest.filter(|_| first_frame.is_none() || should_show(source)) {
            let content = frame.ContentSize().unwrap_or(size);
            if content.Width > 0 && content.Height > 0 && (content.Width != size.Width || content.Height != size.Height) {
                size = SizeInt32 { Width: content.Width, Height: content.Height };
                let _ = pool.Recreate(&direct3d, format, 2, size);
            }
            // The TV may change (streaming, a new mode): follow it.
            if let Some(now) = monitor_of(source).filter(|now| [now.left, now.top, now.right, now.bottom]
                != [screen.left, screen.top, screen.right, screen.bottom]) {
                screen = now;
                (width, height) = ((screen.right - screen.left) as u32, (screen.bottom - screen.top) as u32);
                unsafe {
                    SetWindowPos(surface.0, HWND_TOPMOST, screen.left, screen.top, width as i32, height as i32,
                        SWP_NOACTIVATE | if shown { SWP_SHOWWINDOW } else { 0 });
                    context.SetTarget(None);
                    // The swap chain resizes only once nothing holds its buffers.
                    drop(target.take());
                    chain.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)).map_err(error("resize"))?;
                    scrgb(&chain)?;
                    target = Some(target_bitmap(&context, &chain).map_err(error("target"))?);
                }
            }
            let picture: Option<ID2D1Bitmap1> = frame.Surface().ok()
                .and_then(|surface| surface.cast::<IDirect3DDxgiInterfaceAccess>().ok())
                .and_then(|access| unsafe { access.GetInterface::<IDXGISurface>() }.ok())
                .and_then(|texture| unsafe { context.CreateBitmapFromDxgiSurface(&texture, Some(&source_properties)) }.ok());
            if let (Some(picture), Some(target)) = (picture, target.as_ref()) {
                let (cw, ch) = (content.Width.max(1) as f32, content.Height.max(1) as f32);
                let area = fit((width as f32, height as f32), (cw, ch));
                let from = D2D_RECT_F { left: 0.0, top: 0.0, right: cw, bottom: ch };
                unsafe {
                    context.SetTarget(target);
                    context.BeginDraw();
                    context.Clear(Some(&black));
                    context.DrawBitmap(&picture, Some(&area), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, Some(&from), None);
                    if context.EndDraw(None, None).is_ok() && chain.Present(1, DXGI_PRESENT(0)).is_ok() && first_frame.is_none() {
                        first_frame = Some(Instant::now());
                        crate::log::info(&format!("game compositor: first picture after {} ms, game {}x{} on {}x{}",
                            started.elapsed().as_millis(), content.Width, content.Height, width, height));
                    }
                }
            }
        }
        if first_frame.is_none() && started.elapsed() > FIRST_FRAME { break "no picture from Windows"; }
        let now = Instant::now();
        let under = shown && under_home(source);
        if under { hold_until = Some(now + RETURN_HOLD); }
        let returning = shown && hold_until.is_some_and(|until| now < until) && {
            let front = unsafe { GetForegroundWindow() };
            front.is_null() || front == source
        };
        let state = if first_frame.is_some() { view(should_show(source), under, returning) } else { View::Hidden };
        unsafe {
            match state {
                View::Live if !shown => {
                    SetWindowPos(surface.0, HWND_TOPMOST, screen.left, screen.top, width as i32, height as i32,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW);
                }
                // Back from the Home: the game may have been raised while it was active, so the surface
                // goes back on top once, without taking the foreground.
                View::Live if held => {
                    SetWindowPos(surface.0, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
                }
                // Never shown anew, never moved in the stack while the Home is over it.
                View::Hold => {}
                View::Hidden if shown => { ShowWindow(surface.0, SW_HIDE); }
                _ => {}
            }
        }
        if state == View::Hold && !held {
            crate::log::info("game compositor: last picture kept under the Home");
            crate::home_timing::mark("compositor-picture-held");
        }
        if held && state != View::Hold {
            crate::home_timing::mark(if state == View::Live { "compositor-game-live" } else { "compositor-hidden" });
        }
        held = state == View::Hold;
        if state == View::Live { hold_until = None; }
        shown = state != View::Hidden;
    };
    let _ = session.Close();
    let _ = pool.Close();
    Ok(reason)
}

#[cfg(test)]
mod tests {
    use super::{fit, view, View};

    #[test]
    fn the_home_keeps_the_last_picture_and_another_program_takes_the_screen() {
        assert_eq!(view(true, false, false), View::Live);
        assert_eq!(view(false, true, false), View::Hold, "Home over the game");
        assert_eq!(view(false, false, true), View::Hold, "game coming back after the Home");
        assert_eq!(view(false, false, false), View::Hidden, "another program in front");
        assert_eq!(view(true, true, true), View::Live);
    }

    #[test]
    fn the_picture_keeps_its_proportions_and_is_centred() {
        let r = fit((3840.0, 2160.0), (1920.0, 1080.0));
        assert_eq!([r.left, r.top, r.right, r.bottom], [0.0, 0.0, 3840.0, 2160.0]);
        let r = fit((3840.0, 2160.0), (1280.0, 1024.0));
        assert_eq!([r.top, r.bottom], [0.0, 2160.0]);
        assert!((r.left - (3840.0 - r.right)).abs() < 0.01);
        assert!(((r.right - r.left) / 2160.0 - 1.25).abs() < 0.001);
        let r = fit((1920.0, 1080.0), (4096.0, 2160.0));
        assert_eq!([r.left, r.right], [0.0, 1920.0]);
        assert!((r.top - (1080.0 - r.bottom)).abs() < 0.01);
    }
}
