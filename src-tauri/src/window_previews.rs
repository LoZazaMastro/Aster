//! Live previews of other programs' windows inside Aster's window, for the window manager.
//!
//! Windows draws them itself (DWM thumbnails): nothing is captured and nothing is injected into
//! the games. A preview is always painted above the interface, so the interface keeps the area
//! of each preview free and draws focus, titles and menus around it.
//!
//! The interface sends where each preview goes and how long the move lasts; the move itself is
//! computed here, one step per screen refresh, on the curve the interface uses for its own moves.

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// `--ui-ease-standard`, the interface's curve for a move between two places.
const EASE: (f64, f64, f64, f64) = (0.2, 0.8, 0.2, 1.0);

/// CSS `cubic-bezier(x1, y1, x2, y2)` at `progress` (0..=1).
fn cubic_bezier((x1, y1, x2, y2): (f64, f64, f64, f64), progress: f64) -> f64 {
    if progress <= 0.0 { return 0.0; }
    if progress >= 1.0 { return 1.0; }
    let axis = |a: f64, b: f64, t: f64| {
        let inverse = 1.0 - t;
        3.0 * inverse * inverse * t * a + 3.0 * inverse * t * t * b + t * t * t
    };
    // x(t) is monotonic for valid control points: bisect for the parameter.
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..40 {
        let middle = (low + high) / 2.0;
        if axis(x1, x2, middle) < progress { low = middle } else { high = middle }
    }
    axis(y1, y2, (low + high) / 2.0)
}

fn ease(progress: f64) -> f64 { cubic_bezier(EASE, progress) }

/// The largest rectangle of the source's shape that fits inside `bounds`, centred.
fn fit(source: (f64, f64), bounds: Rect) -> Rect {
    if source.0 <= 0.0 || source.1 <= 0.0 || bounds.w <= 0.0 || bounds.h <= 0.0 { return bounds; }
    let scale = (bounds.w / source.0).min(bounds.h / source.1);
    let (w, h) = (source.0 * scale, source.1 * scale);
    Rect { x: bounds.x + (bounds.w - w) / 2.0, y: bounds.y + (bounds.h - h) / 2.0, w, h }
}

fn mix(from: f64, to: f64, amount: f64) -> f64 { from + (to - from) * amount }

fn between(from: Rect, to: Rect, amount: f64) -> Rect {
    Rect { x: mix(from.x, to.x, amount), y: mix(from.y, to.y, amount), w: mix(from.w, to.w, amount), h: mix(from.h, to.h, amount) }
}

/// One preview's move. Position follows the curve; opacity is linear, as a fade.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Motion {
    from: Rect,
    to: Rect,
    opacity_from: f64,
    opacity_to: f64,
}

impl Motion {
    fn still(at: Rect, opacity: f64) -> Self { Self { from: at, to: at, opacity_from: opacity, opacity_to: opacity } }
    fn at(&self, progress: f64) -> (Rect, f64) {
        let progress = progress.clamp(0.0, 1.0);
        (between(self.from, self.to, ease(progress)), mix(self.opacity_from, self.opacity_to, progress))
    }
    /// A new destination, starting from wherever the preview is now.
    fn retarget(&self, progress: f64, to: Rect, opacity: f64) -> Self {
        let (now, shown) = self.at(progress);
        Self { from: now, to, opacity_from: shown, opacity_to: opacity }
    }
}

#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub struct Target {
    pub handle: isize,
    #[serde(default)]
    pub from: Option<Rect>,
    #[serde(default, rename = "startedMs")]
    pub started_ms: Option<f64>,
    /// Where the preview's opacity ends, 1 when left out. A linked window folding back into its
    /// main card fades on its way there instead of vanishing at the end.
    #[serde(default)]
    pub opacity: Option<f64>,
    #[serde(flatten)]
    pub area: Rect,
}

impl Target {
    fn shown(&self) -> f64 { self.opacity.filter(|o| o.is_finite()).unwrap_or(1.0).clamp(0.0, 1.0) }
}

// Only account for the short trip through IPC and window validation. A wall
// clock adjustment must never keep a move alive or jump into another visit.
fn frame_age_ms(start: Option<f64>, now: f64) -> f64 {
    let elapsed = now - start.unwrap_or(now);
    if (0.0..=1000.0).contains(&elapsed) { elapsed } else { 0.0 }
}

#[cfg(windows)]
mod native {
    pub(crate) mod hosted_cover { include!("window_previews/hosted_cover.rs"); }
    use super::{fit, Motion, Rect, Target};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tokio::sync::oneshot;
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::Graphics::Dwm::{DwmFlush, DwmRegisterThumbnail, DwmUnregisterThumbnail,
        DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE,
        DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowLongPtrW, GetWindowRect, IsIconic, IsWindow,
        GWL_STYLE, WS_CAPTION, WS_THICKFRAME};

    struct Preview {
        thumbnail: isize,
        source: isize,
        explicit_source: bool,
        configuration_origin: Option<(i32, i32)>,
        hosted: Option<Rect>,
        bounds: Rect,
        client_size: Option<(f64, f64)>,
        motion: Motion,
        /// Unregistered once its fade-out ends.
        leaving: bool,
    }

    impl Drop for Preview {
        fn drop(&mut self) {
            if self.thumbnail != 0 && unsafe { DwmUnregisterThumbnail(self.thumbnail) } < 0 {
                crate::log::warn("DWM could not release a window preview");
            }
        }
    }

    type Lost = tauri::ipc::Channel<Vec<isize>>;

    struct State {
        destination: isize,
        screen: Rect,
        previews: Vec<Preview>,
        started: Instant,
        duration: Duration,
        worker: Option<Arc<()>>,
        neighbour_fade: Option<(Instant, Duration)>,
        lost: Option<Lost>,
        // Dropping the sender cancels the caller's wait if the requested preview disappears.
        expanding: Option<(isize, oneshot::Sender<()>)>,
    }

    static STATE: Mutex<Option<State>> = Mutex::new(None);

    fn client(window: HWND) -> Option<(f64, f64)> {
        let mut bounds = RECT::default();
        (unsafe { GetClientRect(window, &mut bounds) } != 0 && bounds.right > 0 && bounds.bottom > 0)
            .then_some((bounds.right as f64, bounds.bottom as f64))
    }

    fn whole(destination: isize) -> Option<Rect> {
        let (w, h) = client(destination as HWND)?;
        Some(Rect { x: 0.0, y: 0.0, w, h })
    }

    fn placed(source: isize, area: Rect, hosted: Option<Rect>) -> Rect {
        hosted.map(|r| (r.w, r.h)).or_else(|| client(source as HWND)).map_or(area, |size| fit(size, area))
    }

    // The title can live inside ApplicationFrameWindow's client. Use only a
    // unique visible CoreWindow belonging to this game's renderer, never a
    // sibling control. Do this at layout/refresh time, not on every DWM tick.
    fn core_surface(frame: HWND, pid: u32) -> Option<HWND> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible};
        struct Search { pid: u32, child: Option<HWND> }
        unsafe extern "system" fn visit(hwnd: HWND, data: isize) -> i32 {
            let search = unsafe { &mut *(data as *mut Search) };
            let mut owner = 0;
            if unsafe { GetWindowThreadProcessId(hwnd, &mut owner) } == 0 || owner != search.pid
                || unsafe { IsWindowVisible(hwnd) } == 0 { return 1; }
            let mut name = [0u16; 64];
            let n = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
            if n > 0 && name[..n as usize].iter().copied().eq("Windows.UI.Core.CoreWindow".encode_utf16()) {
                if search.child.is_some() { search.child = None; return 0; }
                search.child = Some(hwnd);
            }
            1
        }
        let mut search = Search { pid, child: None };
        unsafe { EnumChildWindows(frame, Some(visit), &mut search as *mut Search as isize); }
        search.child
    }

    fn crop_surface(bounds: Rect, child: Option<Rect>, aspect: f64) -> Rect {
        // Without proof of an inset, trim symmetric padding only.
        let surface = child.filter(|r| r.x >= bounds.x && r.y >= bounds.y
            && r.x + r.w <= bounds.x + bounds.w && r.y + r.h <= bounds.y + bounds.h
            && r.w > 0.0 && r.h > 0.0).unwrap_or(bounds);
        fit((aspect, 1.0), surface)
    }

    fn hosted_crop(source: isize) -> Option<Rect> {
        let (aspect, pid) = crate::guide::hosted_preview(source)?;
        hosted_crop_for_aspect(source, aspect, Some(pid))
    }

    fn hosted_crop_for_aspect(source: isize, aspect: f64, renderer: Option<u32>) -> Option<Rect> {
        use windows_sys::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
        if !aspect.is_finite() || aspect <= 0.0 { return None; }
        let frame = source as HWND;
        let child = renderer.and_then(|pid| core_surface(frame, pid));
        let old = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if old.is_null() { return None; }
        let mut outer = RECT::default();
        let crop = if unsafe { GetWindowRect(frame, &mut outer) } != 0 {
            let relative = |window: HWND| {
                let mut pt = POINT::default();
                if unsafe { ClientToScreen(window, &mut pt) } == 0 { return None; }
                let (w, h) = client(window)?;
                let (x, y) = relative_origin(outer, pt, (w, h))?;
                Some(Rect { x: x as f64, y: y as f64, w, h })
            };
            relative(frame).map(|bounds| crop_surface(bounds, child.and_then(relative), aspect))
        } else { None };
        unsafe { SetThreadDpiAwarenessContext(old); }
        crop
    }

    // Let DWM locate the whole client within a framed window. A source rectangle
    // starting at the outer origin can cut off the bottom/right of a property sheet.
    // Borderless games still need the explicit source when enlarged.
    fn explicit_client(style: u32) -> bool {
        style & (WS_CAPTION | WS_THICKFRAME) == 0
    }

    fn needs_source(source: isize) -> bool {
        explicit_client(unsafe { GetWindowLongPtrW(source as HWND, GWL_STYLE) } as u32)
    }

    // At mixed DPI, even client-only thumbnails can contain the frame in logical
    // pixels. For a known configurator use the client relative to the physical
    // window instead, exactly as on its presentation surface. Never mix the two.
    fn relative_origin(frame: RECT, pt: POINT, size: (f64, f64)) -> Option<(i32, i32)> {
        if pt.x < frame.left || pt.y < frame.top || size.0 <= 0.0 || size.1 <= 0.0
            || pt.x.checked_add(size.0 as i32)? > frame.right || pt.y.checked_add(size.1 as i32)? > frame.bottom {
            return None;
        }
        Some((pt.x.checked_sub(frame.left)?, pt.y.checked_sub(frame.top)?))
    }

    fn configuration_origin(source: isize) -> Option<(i32, i32)> {
        let hwnd = source as HWND;
        if !crate::launch_curtain::configuration_candidate(hwnd) { return None; }
        let mut frame = RECT::default();
        let mut pt = POINT::default();
        if unsafe { GetWindowRect(hwnd, &mut frame) == 0 || ClientToScreen(hwnd, &mut pt) == 0 } { return None; }
        relative_origin(frame, pt, client(hwnd)?)
    }

    fn property_flags(explicit_source: bool) -> u32 {
        let flags = DWM_TNP_RECTDESTINATION | DWM_TNP_OPACITY | DWM_TNP_VISIBLE | DWM_TNP_SOURCECLIENTAREAONLY;
        if explicit_source { flags | DWM_TNP_RECTSOURCE } else { flags }
    }

    fn apply(card: &mut Preview, (at, opacity): (Rect, f64)) -> bool {
        let Some(size) = client(card.source as HWND) else { return false };
        card.client_size = Some(size);
        let (left, top) = (at.x.round() as i32, at.y.round() as i32);
        let (right, bottom) = ((at.x + at.w).round() as i32, (at.y + at.h).round() as i32);
        if right <= left || bottom <= top { return false; }
        let (x, y) = card.configuration_origin.unwrap_or_default();
        let (Some(x2), Some(y2)) = (x.checked_add(size.0 as i32), y.checked_add(size.1 as i32)) else { return false; };
        let window_relative = card.configuration_origin.is_some() || card.hosted.is_some();
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: property_flags(card.explicit_source || window_relative),
            rcDestination: RECT { left, top, right, bottom },
            rcSource: card.hosted.map_or(RECT { left: x, top: y, right: x2, bottom: y2 }, |r| RECT {
                left: r.x.round() as i32, top: r.y.round() as i32,
                right: (r.x + r.w).round() as i32, bottom: (r.y + r.h).round() as i32,
            }),
            opacity: (opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
            fVisible: i32::from(opacity > 0.0),
            fSourceClientAreaOnly: i32::from(!window_relative),
        };
        unsafe { DwmUpdateThumbnailProperties(card.thumbnail, &properties) >= 0 }
    }

    fn register(destination: isize, source: isize) -> Option<isize> {
        if destination == source || unsafe { IsWindow(source as HWND) == 0 || IsIconic(source as HWND) != 0 } { return None; }
        let mut thumbnail = 0isize;
        (unsafe { DwmRegisterThumbnail(destination as HWND, source as HWND, &mut thumbnail) } >= 0 && thumbnail != 0)
            .then_some(thumbnail)
    }

    fn progress(state: &State) -> f64 {
        if state.duration.is_zero() { 1.0 } else { (state.started.elapsed().as_secs_f64() / state.duration.as_secs_f64()).min(1.0) }
    }

    // Keep only successfully applied thumbnails. A failed DWM update invalidates even a
    // previously live card. Removing its Preview releases the DWM relationship exactly once.
    fn step(state: &mut State, progress: f64, mut update: impl FnMut(&mut Preview, (Rect, f64)) -> bool) -> (bool, Vec<isize>) {
        let mut lost = Vec::new();
        let returning = state.expanding.is_some();
        let expanding = &mut state.expanding;
        let fade = state.neighbour_fade.map(|(start, duration)| if duration.is_zero() { 1.0 } else {
            (start.elapsed().as_secs_f64() / duration.as_secs_f64()).min(1.0)
        });
        state.previews.retain_mut(|preview| {
            if preview.leaving && fade.unwrap_or(progress) >= 1.0 { return false; }
            let mut frame = preview.motion.at(progress);
            if preview.leaving { frame.1 *= 1.0 - fade.unwrap_or(0.0); }
            if update(preview, frame) { return true; }
            if expanding.as_ref().is_some_and(|(source, _)| *source == preview.source) {
                *expanding = None;
            }
            if !preview.leaving { lost.push(preview.source); }
            false
        });
        // The game can be released at once. No other card may linger over the panel.
        if returning && state.expanding.is_none() { state.previews.clear(); }
        ((progress >= 1.0 && fade.unwrap_or(1.0) >= 1.0) || state.previews.is_empty(), lost)
    }

    /// Starts the move the previews were just given. A move already running carries on from
    /// where each preview is; otherwise a thread draws it, one step per screen refresh.
    fn run(state: &mut State, duration: Duration) {
        run_from(state, duration, None);
    }

    fn run_from(state: &mut State, duration: Duration, started_ms: Option<f64>) {
        let age = started_ms.map_or(0.0, |start| {
            let now = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs_f64() * 1000.0;
            super::frame_age_ms(Some(start), now)
        });
        let now = Instant::now();
        state.started = now.checked_sub(Duration::from_secs_f64(age / 1000.0)).unwrap_or(now);
        state.duration = duration;
        state.neighbour_fade = None;
        run_worker(state);
    }

    fn run_worker(state: &mut State) {
        // The first step is synchronous, so layout/enter/expand never report a failed card.
        let initial = progress(state);
        if step(state, initial, apply).0 {
            state.worker = None;
            return;
        }
        if state.worker.is_some() { return; }
        let worker = Arc::new(());
        state.worker = Some(worker.clone());
        std::thread::spawn(move || loop {
            let composed = unsafe { DwmFlush() >= 0 };
            let (done, notice) = {
                let mut guard = STATE.lock().unwrap();
                let Some(state) = guard.as_mut() else { return };
                // A new dashboard or destination owns its own timeline, even if the HWND is reused.
                if !state.worker.as_ref().is_some_and(|current| Arc::ptr_eq(current, &worker)) { return; }
                let now = progress(state);
                let (done, lost) = step(state, now, |card, frame| composed && apply(card, frame));
                if done { state.worker = None; }
                let notice = if lost.is_empty() { None } else { state.lost.clone().map(|channel| (channel, lost)) };
                (done, notice)
            };
            if let Some((channel, lost)) = notice { let _ = channel.send(lost); }
            if done { return; }
        });
    }

    fn state_for(guard: &mut Option<State>, destination: isize, screen: Rect) -> &mut State {
        if guard.as_ref().is_some_and(|state| state.destination != destination || state.screen != screen) {
            *guard = None;
        }
        let state = guard.get_or_insert_with(|| State { destination, screen, previews: Vec::new(), started: Instant::now(),
            duration: Duration::ZERO, worker: None, neighbour_fade: None, lost: None, expanding: None });
        state.expanding = None;
        state
    }

    /// Covers Aster's window with the live picture of `source`, so Aster can come to the front
    /// without the game seeming to leave; the previews are then laid out from there.
    pub fn hold(destination: isize, source: isize) -> bool {
        enter(destination, source, Duration::ZERO)
    }

    /// The live picture of `source` enters from the right until it covers Aster's window, as the
    /// next screen does on a tablet. Returns whether there was a picture to show.
    pub fn enter(destination: isize, source: isize, duration: Duration) -> bool {
        let mut guard = STATE.lock().unwrap();
        *guard = None;
        let Some(screen) = whole(destination) else { return false };
        let Some(thumbnail) = register(destination, source) else { return false };
        let state = state_for(&mut guard, destination, screen);
        let hosted = hosted_crop(source);
        let to = placed(source, screen, hosted);
        let mut motion = Motion::still(to, 1.0);
        if !duration.is_zero() { motion.from.x += screen.w; }
        state.previews.push(Preview { thumbnail, source, explicit_source: needs_source(source),
            configuration_origin: configuration_origin(source), hosted,
            bounds: screen, client_size: None, motion, leaving: false });
        run(state, duration);
        !state.previews.is_empty()
    }

    /// Moves every preview to its place; new ones fade in there, the ones no longer listed fade
    /// out. Returns the windows that have a live preview.
    pub fn layout(destination: isize, targets: &[Target], duration: Duration, lost: Option<Lost>, fade_neighbours: bool) -> Vec<isize> {
        let mut guard = STATE.lock().unwrap();
        let Some(screen) = whole(destination) else { *guard = None; return Vec::new() };
        // After a resize the previous live cards have no usable starting pixels. Present
        // their replacements immediately instead of fading up from an empty surface.
        let duration = if guard.as_ref().is_some_and(|s| s.screen != screen || s.destination != destination) {
            Duration::ZERO
        } else { duration };
        let state = state_for(&mut guard, destination, screen);
        state.lost = lost;
        let now = progress(state);
        // A quick A after a direction change must not restart the 320 ms
        // trajectory. Only opacity gets its own, shorter clock. The selected
        // preview keeps moving with its frame, even when focus is delayed.
        if fade_neighbours && targets.iter().all(|t| state.previews.iter().any(|p| p.source == t.handle)) {
            for card in &mut state.previews {
                card.leaving = !targets.iter().any(|t| t.handle == card.source);
            }
            state.neighbour_fade = Some((Instant::now(), duration));
            run_worker(state);
            return state.previews.iter().filter(|p| !p.leaving).map(|p| p.source).collect();
        }
        // Drop previews whose original window changed before this layout.
        if !targets.is_empty() && !fade_neighbours {
            state.previews.retain(|card| targets.iter().any(|target| target.handle == card.source));
        }
        state.previews.retain_mut(|preview| {
            match targets.iter().find(|target| target.handle == preview.source) {
                Some(target) => {
                    let hosted = hosted_crop(preview.source);
                    // A thumbnail retains its last explicit source when the flag is dropped.
                    if preview.hosted.is_some() && hosted.is_none() { return false; }
                    preview.hosted = hosted;
                    preview.bounds = target.area;
                    preview.motion = preview.motion.retarget(now, placed(preview.source, target.area, hosted), target.shown());
                    if let Some(from) = target.from { preview.motion.from = placed(preview.source, from, hosted); }
                    preview.leaving = false;
                }
                None => {
                    let (at, _) = preview.motion.at(now);
                    preview.motion = preview.motion.retarget(now, at, 0.0);
                    preview.leaving = true;
                }
            }
            true
        });
        for target in targets {
            if state.previews.iter().any(|preview| preview.source == target.handle) { continue; }
            let Some(thumbnail) = register(destination, target.handle) else { continue };
            let hosted = hosted_crop(target.handle);
            let at = placed(target.handle, target.area, hosted);
            let from = target.from.map_or(at, |bounds| placed(target.handle, bounds, hosted));
            let motion = Motion { from, to: at, opacity_from: 0.0, opacity_to: target.shown() };
            state.previews.push(Preview { thumbnail, source: target.handle, explicit_source: needs_source(target.handle),
                configuration_origin: configuration_origin(target.handle), hosted,
                bounds: target.area, client_size: None, motion, leaving: false });
        }
        run_from(state, duration, targets.iter().find_map(|target| target.started_ms));
        state.previews.iter().filter(|preview| !preview.leaving).map(|preview| preview.source).collect()
    }

    // Reuse the dashboard window poll. DWM keeps an explicit crop after the client resizes,
    // even when the new client has the same aspect ratio and the card has not moved.
    pub fn refresh_clients() {
        let notice = {
            let mut guard = STATE.lock().unwrap();
            let Some(state) = guard.as_mut() else { return };
            if state.worker.is_some() || state.expanding.is_some() || state.lost.is_none() { return; }
            let mut lost = Vec::new();
            let destination = state.destination;
            state.previews.retain_mut(|card| {
                let size = client(card.source as HWND);
                if let Some(size) = size {
                    let hosted = hosted_crop(card.source);
                    let to = fit(hosted.map_or(size, |r| (r.w, r.h)), card.bounds);
                    let explicit_source = needs_source(card.source);
                    let configuration_origin = configuration_origin(card.source);
                    // The poll runs before the window list is revalidated. Do not
                    // re-register an old hosted HWND as an ordinary window.
                    if card.hosted.is_some() && hosted.is_none() {
                        lost.push(card.source);
                        return false;
                    }
                    if card.explicit_source != explicit_source || card.configuration_origin != configuration_origin {
                        // Dropping a flag does not reset DWM's previously supplied rectangle.
                        // Re-register when the crop mode or frame origin changes.
                        let Some(thumbnail) = register(destination, card.source) else {
                            lost.push(card.source);
                            return false;
                        };
                        *card = Preview { source: card.source, thumbnail, explicit_source, configuration_origin, hosted, bounds: card.bounds,
                            client_size: None, motion: Motion::still(to, 1.0), leaving: false };
                    } else if card.client_size == Some(size) && card.motion.to == to && card.hosted == hosted { return true; }
                    card.hosted = hosted;
                    card.motion = Motion::still(to, 1.0);
                    if apply(card, (to, 1.0)) { return true; }
                }
                lost.push(card.source);
                false
            });
            if lost.is_empty() { return; }
            state.lost.clone().map(|channel| (channel, lost))
        };
        if let Some((channel, lost)) = notice { let _ = channel.send(lost); }
    }

    // DWM composites every live thumbnail above the WebView, independent
    // of DOM order. Drop neighbours before the first frame of expansion.
    fn keep_selected(state: &mut State, source: isize) {
        state.previews.retain(|card| card.source == source && !card.leaving);
    }

    /// Grows one preview until it covers Aster's window. The receiver
    /// closes immediately on failure or replacement.
    pub fn expand(source: isize, duration: Duration) -> Option<oneshot::Receiver<()>> {
        let mut guard = STATE.lock().unwrap();
        let state = guard.as_mut()?;
        if whole(state.destination) != Some(state.screen) {
            *guard = None;
            return None;
        }
        let now = progress(state);
        state.expanding = None;
        keep_selected(state, source);
        let Some(preview) = state.previews.first_mut() else { *guard = None; return None; };
        if let Some(crop) = hosted_crop(source) { preview.hosted = Some(crop); }
        preview.motion = preview.motion.retarget(now, placed(source, state.screen, preview.hosted), 1.0);
        let (cancel, wait) = oneshot::channel();
        state.expanding = Some((source, cancel));
        run(state, duration);
        if state.expanding.is_none() {
            *guard = None;
            return None;
        }
        Some(wait)
    }

    pub fn expansion_complete(source: isize) -> bool {
        STATE.lock().unwrap().as_ref().is_some_and(|s| s.worker.is_none()
            && s.expanding.as_ref().is_some_and(|(handle, _)| *handle == source))
    }

    pub fn flush_expansion(source: isize) -> bool {
        expansion_complete(source) && unsafe { DwmFlush() >= 0 } && expansion_complete(source)
    }

    // DWM renders above the WebView. Keep the existing registrations alive
    // while the dashboard is covered. The next layout validates each source
    // again and restores its picture synchronously without a second entrance.
    pub fn suspend(opacity: u8) {
        let mut guard = STATE.lock().unwrap();
        let Some(state) = guard.as_mut().filter(|s| s.expanding.is_none()) else { return };
        let now = progress(state);
        state.worker = None;
        state.lost = None;
        state.neighbour_fade = None;
        state.duration = Duration::ZERO;
        state.previews.retain_mut(|p| {
            if p.leaving { return false; }
            let at = p.motion.at(now).0;
            // Keep the registered image, including its validated client or
            // hosted crop. The ordinary layout resumes at full opacity.
            p.motion = Motion::still(at, f64::from(opacity) / 255.0);
            let properties = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_OPACITY | DWM_TNP_VISIBLE,
                opacity,
                fVisible: i32::from(opacity != 0),
                ..Default::default()
            };
            unsafe { DwmUpdateThumbnailProperties(p.thumbnail, &properties) >= 0 }
        });
    }

    pub fn clear() {
        *STATE.lock().unwrap() = None;
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const SCREEN: Rect = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };

        // No real window, thumbnail or compositor is touched by these tests.
        fn card(source: isize) -> Preview {
            Preview { source, thumbnail: 0, explicit_source: true, configuration_origin: None, hosted: None, bounds: SCREEN, client_size: None,
                motion: Motion::still(SCREEN, 1.0), leaving: false }
        }

        #[test]
        fn configurator_origin_uses_physical_pixels_even_on_a_secondary_screen() {
            let bounds = Rect { x: 8.0, y: 8.0, w: 2560.0, h: 2001.0 };
            let core = Rect { y: 89.0, h: 1920.0, ..bounds };
            let aspect = 16.0 / 9.0;
            let crop = crop_surface(bounds, Some(core), aspect);
            assert_eq!(crop, Rect { y: 329.0, h: 1440.0, ..bounds });
            let fallback = crop_surface(bounds, None, aspect);
            assert_eq!(fallback, Rect { y: 288.5, h: 1440.0, ..bounds });
            assert_eq!(crop_surface(bounds, Some(Rect { x: 9.0, ..core }), aspect), fallback);
            let tile = fit((crop.w, crop.h), Rect { w: 773.0, h: 435.0, ..Rect::default() });
            assert_eq!((tile.w.round(), tile.h.round()), (773.0, 435.0));
            let size = (1895.0, 1277.0);
            for x in [150, -3150] {
                let frame = RECT { left: x, top: 100, right: x + 1910, bottom: 1393 };
                assert_eq!(relative_origin(frame, POINT { x: x + 8, y: 108 }, size), Some((8, 8)));
                assert_eq!(relative_origin(frame, POINT { x: x - 1, y: 108 }, size), None);
                assert_eq!(relative_origin(frame, POINT { x: x + 16, y: 108 }, size), None);
                assert_eq!(relative_origin(frame, POINT { x, y: 100 }, (1910.0, 1293.0)), Some((0, 0)));
            }
        }

        #[test]
        fn framed_clients_do_not_use_a_crop_from_the_window_origin() {
            use windows_sys::Win32::UI::WindowsAndMessaging::{WS_BORDER, WS_DLGFRAME, WS_POPUP};
            for style in [WS_BORDER, WS_DLGFRAME, WS_CAPTION, WS_POPUP | WS_CAPTION, WS_THICKFRAME] {
                let flags = property_flags(explicit_client(style));
                assert_eq!(flags & DWM_TNP_RECTSOURCE, 0);
                assert_ne!(flags & DWM_TNP_SOURCECLIENTAREAONLY, 0);
                assert_ne!(flags & DWM_TNP_RECTDESTINATION, 0);
            }
            assert_ne!(property_flags(explicit_client(WS_POPUP)) & DWM_TNP_RECTSOURCE, 0);
        }

        #[test]
        fn failed_initial_and_later_updates_only_remove_the_affected_card() {
            let mut slot = None;
            let state = state_for(&mut slot, 1, SCREEN);
            state.previews.extend([card(11), card(12)]);
            let mut first = true;
            let result = step(state, 0.0, |_, _| !std::mem::take(&mut first));
            assert_eq!(result, (false, vec![11]));
            assert_eq!(state.previews.len(), 1);
            assert_eq!(state.previews[0].source, 12);
            assert_eq!(step(state, 0.5, |_, _| false), (true, vec![12]));
            assert!(state.previews.is_empty());
            assert_eq!(step(state, 1.0, |_, _| unreachable!()), (true, vec![]));
        }

        #[test]
        fn reduced_motion_drops_fading_cards_without_reporting_a_failure() {
            let mut slot = None;
            let state = state_for(&mut slot, 1, SCREEN);
            state.previews.push(Preview { leaving: true, ..card(11) });
            assert_eq!(step(state, 1.0, |_, _| unreachable!()), (true, vec![]));
            assert!(state.previews.is_empty());
        }

        #[test]
        fn dashboard_expands_only_the_selected_preview_including_on_reversal() {
            let mut slot = None;
            let state = state_for(&mut slot, 1, SCREEN);
            state.previews.extend([card(11), card(12), card(13)]);
            state.previews[2].leaving = true;
            keep_selected(state, 12);
            assert_eq!(state.previews.len(), 1);
            assert_eq!(state.previews[0].source, 12);
            state.previews[0].leaving = true;
            keep_selected(state, 12);
            assert!(state.previews.is_empty());
        }

        #[test]
        fn dashboard_fade_keeps_the_current_trajectory_until_expansion() {
            let mut slot = None;
            let state = state_for(&mut slot, 1, SCREEN);
            state.previews.extend([card(11), card(12)]);
            state.previews[0].motion.from.x = -700.0;
            state.previews[1].leaving = true;
            state.neighbour_fade = Some((Instant::now(), Duration::from_secs(60)));
            let at = state.previews[0].motion.at(0.31);
            step(state, 0.31, |p, frame| { if p.source == 11 { assert_eq!(frame, at); } true });
            assert!(!step(state, 1.0, |_, _| true).0);
            state.neighbour_fade = Some((Instant::now(), Duration::ZERO));
            assert!(step(state, 1.0, |_, _| true).0);
            assert_eq!(state.previews.len(), 1);
            assert_eq!(state.previews[0].source, 11);
        }

        #[test]
        fn dashboard_times_match_only_this_frame() {
            assert_eq!(super::super::frame_age_ms(Some(50.0), 67.5), 17.5);
            for start in [None, Some(99.0), Some(-5000.0), Some(f64::NAN)] {
                assert_eq!(super::super::frame_age_ms(start, 67.5), 0.0);
            }
        }

        #[test]
        fn failed_expansion_releases_the_wait_and_every_other_preview() {
            let mut slot = None;
            let state = state_for(&mut slot, 1, SCREEN);
            state.previews.extend([card(11), card(12)]);
            state.previews[1].leaving = true;
            let (cancel, mut wait) = oneshot::channel();
            state.expanding = Some((11, cancel));
            assert_eq!(step(state, 0.25, |_, _| false), (true, vec![11]));
            assert!(state.previews.is_empty());
            assert!(matches!(wait.try_recv(), Err(oneshot::error::TryRecvError::Closed)));
        }

        #[test]
        fn destination_or_size_change_invalidates_the_old_worker_and_waiter() {
            for (destination, screen) in [(2, SCREEN), (1, Rect { w: 3840.0, h: 2160.0, ..SCREEN })] {
                let mut slot = None;
                let state = state_for(&mut slot, 1, SCREEN);
                state.previews.push(card(11));
                state.worker = Some(Arc::new(()));
                let (cancel, mut wait) = oneshot::channel();
                state.expanding = Some((11, cancel));
                let next = state_for(&mut slot, destination, screen);
                assert!(next.previews.is_empty() && next.worker.is_none());
                assert!(matches!(wait.try_recv(), Err(oneshot::error::TryRecvError::Closed)));
            }
        }
    }
}

#[cfg(windows)]
pub(crate) use native::{clear, enter, hold, hosted_cover, refresh_clients};

#[cfg(windows)]
fn main_window(app: &tauri::AppHandle) -> Option<isize> {
    use tauri::Manager;
    Some(app.get_window("main")?.hwnd().ok()?.0 as isize)
}

/// Where the previews go, in physical pixels of Aster's window. Only windows the window manager
/// lists are accepted. Returns the ones that have a live preview.
#[tauri::command]
pub fn dashboard_previews(app: tauri::AppHandle, webview: tauri::Webview, targets: Vec<Target>, duration_ms: u32,
    trace_id: Option<u64>, on_lost: Option<tauri::ipc::JavaScriptChannelId>, fade_neighbours: Option<bool>) -> Vec<isize> {
    #[cfg(windows)]
    {
        let lost = on_lost.map(|id| id.channel_on(webview));
        let Some(destination) = main_window(&app) else { native::clear(); return Vec::new() };
        let started = std::time::Instant::now();
        let listed = if targets.is_empty() { Vec::new() } else { crate::window_dashboard::listed_windows() };
        let targets: Vec<Target> = targets.into_iter().filter(|target| listed.contains(&target.handle)).collect();
        let layout = std::time::Instant::now();
        let handles = native::layout(destination, &targets, std::time::Duration::from_millis(duration_ms.min(2000) as u64), lost, fade_neighbours.unwrap_or(false));
        if let Some(id) = trace_id {
            crate::log::info(&format!("dashboard trace id={id} native-previews validation_ms={} registration_ms={} count={}",
                layout.duration_since(started).as_millis(), layout.elapsed().as_millis(), handles.len()));
        }
        handles
    }
    #[cfg(not(windows))]
    { let _ = (app, webview, targets, duration_ms, trace_id, on_lost, fade_neighbours); Vec::new() }
}

/// Grows a window's preview to the whole screen and waits for the move to end.
#[tauri::command]
pub async fn dashboard_preview_expand(handle: isize, duration_ms: u32) -> bool {
    #[cfg(windows)]
    {
        let duration = std::time::Duration::from_millis(duration_ms.min(2000) as u64);
        let Some(mut cancelled) = native::expand(handle, duration) else { return false };
        // The last worker update may land after the nominal duration.
        // Keep the preview until DWM has composed that exact final update.
        let finish = async move {
            if tokio::time::timeout(duration, &mut cancelled).await.is_ok() { return false; }
            while !native::expansion_complete(handle) {
                if !matches!(cancelled.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty)) { return false; }
                tokio::time::sleep(std::time::Duration::from_millis(3)).await;
            }
            tauri::async_runtime::spawn_blocking(move || native::flush_expansion(handle)).await.unwrap_or(false)
                && matches!(cancelled.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty))
        };
        let limit = duration + std::time::Duration::from_millis(300);
        tokio::time::timeout(limit, finish).await.unwrap_or(false)
    }
    #[cfg(not(windows))]
    { let _ = (handle, duration_ms); false }
}

#[tauri::command]
pub fn dashboard_previews_clear(suspend: Option<bool>, opacity: Option<u8>) {
    #[cfg(windows)]
    if suspend == Some(true) { native::suspend(opacity.unwrap_or(0)); } else { native::clear(); }
    #[cfg(not(windows))]
    let _ = (suspend, opacity);
}

/// DWM cannot draw a thumbnail of the window that hosts it. Capture only
/// Aster's own WebView, before the dashboard mounts, into a transient stream.
#[tauri::command]
pub async fn dashboard_capture_aster(view: tauri::Webview, trace_id: Option<u64>) -> tauri::ipc::Response {
    let started = std::time::Instant::now();
    #[cfg(windows)]
    if view.label() == "main" {
        use webview2_com::{CapturePreviewCompletedHandler, Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG};
        use windows::Win32::System::Com::{
            StructuredStorage::CreateStreamOnHGlobal, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
        };
        let (send, receive) = tokio::sync::oneshot::channel();
        let requested = view.with_webview(move |webview| unsafe {
            let Ok(core) = webview.controller().CoreWebView2() else { return };
            let Ok(stream) = CreateStreamOnHGlobal(Default::default(), true) else { return };
            let read = stream.clone();
            let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
                if result.is_ok() {
                    let mut info = STATSTG::default();
                    if read.Stat(&mut info, STATFLAG_NONAME).is_ok()
                        && (1..=24 * 1024 * 1024).contains(&info.cbSize)
                        && read.Seek(0, STREAM_SEEK_SET, None).is_ok()
                    {
                        let mut bytes = vec![0; info.cbSize as usize];
                        let mut count = 0;
                        if read.Read(bytes.as_mut_ptr().cast(), bytes.len() as u32, Some(&mut count)).is_ok()
                            && count as usize == bytes.len()
                        {
                            let _ = send.send(bytes);
                        }
                    }
                }
                Ok(())
            }));
            let _ = core.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler);
        });
        if requested.is_ok() {
            if let Ok(Ok(bytes)) = tokio::time::timeout(std::time::Duration::from_millis(220), receive).await {
                if let Some(id) = trace_id {
                    crate::log::info(&format!("dashboard trace id={id} native-capture duration_ms={} bytes={}", started.elapsed().as_millis(), bytes.len()));
                }
                return tauri::ipc::Response::new(bytes);
            }
        }
    }
    if let Some(id) = trace_id {
        crate::log::info(&format!("dashboard trace id={id} native-capture duration_ms={} bytes=0", started.elapsed().as_millis()));
    }
    tauri::ipc::Response::new(Vec::<u8>::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_matches_the_interface_curve() {
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(1.0), 1.0);
        // cubic-bezier(.2, .8, .2, 1), computed apart with Newton's method.
        for (progress, expected) in [(0.1, 0.3967), (0.25, 0.7673), (0.5, 0.9461), (0.75, 0.9911)] {
            assert!((ease(progress) - expected).abs() < 0.002, "{progress}: {}", ease(progress));
        }
        let mut last = 0.0;
        for n in 1..=100 {
            let value = ease(n as f64 / 100.0);
            assert!(value >= last);
            last = value;
        }
    }

    #[test]
    fn a_preview_keeps_the_shape_of_its_window() {
        let card = Rect { x: 100.0, y: 50.0, w: 800.0, h: 450.0 };
        assert_eq!(fit((1920.0, 1080.0), card), card);
        assert_eq!(fit((1000.0, 1000.0), card), Rect { x: 275.0, y: 50.0, w: 450.0, h: 450.0 });
        assert_eq!(fit((3440.0, 1440.0), card).w, 800.0);
        assert_eq!(fit((0.0, 0.0), card), card);
    }

    #[test]
    fn property_sheet_fits_in_a_card_and_expands_to_the_screen_without_distortion() {
        let client = (490.0, 303.0);
        for area in [Rect { x: 700.0, y: 120.0, w: 580.0, h: 326.0 },
            Rect { x: 0.0, y: 0.0, w: 3840.0, h: 2160.0 }, Rect { x: 0.0, y: 0.0, w: 1080.0, h: 1920.0 }] {
            let result = fit(client, area);
            assert!((result.w / result.h - client.0 / client.1).abs() < 1e-8);
            assert!((result.x + result.w / 2.0 - area.x - area.w / 2.0).abs() < 1e-8);
            assert!((result.y + result.h / 2.0 - area.y - area.h / 2.0).abs() < 1e-8);
            assert!(result.w <= area.w + 1e-8 && result.h <= area.h + 1e-8);
            assert!((result.w - area.w).abs() < 1e-8 || (result.h - area.h).abs() < 1e-8);
        }
    }

    #[test]
    fn a_move_restarted_midway_continues_from_where_it_is() {
        let start = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let card = Rect { x: 560.0, y: 315.0, w: 800.0, h: 450.0 };
        let shrink = Motion { from: start, to: card, opacity_from: 1.0, opacity_to: 1.0 };
        assert_eq!(shrink.at(0.0).0, start);
        assert_eq!(shrink.at(1.0).0, card);
        let (midway, _) = shrink.at(0.4);
        let back = shrink.retarget(0.4, start, 0.0);
        assert_eq!(back.at(0.0), (midway, 1.0));
        assert_eq!(back.at(1.0), (start, 0.0));
        assert_eq!(back.at(0.5).1, 0.5);
    }
}
