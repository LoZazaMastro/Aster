//! How much memory a WebView is asked to keep. WebView2's «low» target makes the browser give back
//! what it can (caches, garbage, its working set) while the page keeps running: scripts, timers,
//! sockets and sound go on, so nothing the page does is lost; touching it again pages back in.
//!   · Aster's own page: low once another window has been in front for a while (a game, usually),
//!     normal again the moment Aster is back in front.
//!   · The hidden Discord page: low while no Discord screen is open and no call is on (discord.ts decides).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Manager, Webview};

/// Another window must stay in front this long before Aster's page is asked to shrink: a glance at
/// another app and back costs nothing.
const AWAY_BEFORE_LOW: Duration = Duration::from_secs(20);
static FOCUS_TURN: AtomicU64 = AtomicU64::new(0);
static MAIN_LOW: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
fn other_app_in_front() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0;
    unsafe {
        let front = GetForegroundWindow();
        if !front.is_null() { GetWindowThreadProcessId(front, &mut pid); }
    }
    pid != 0 && pid != std::process::id()
}

#[cfg(windows)]
fn apply(webview: &Webview, low: bool, main_turn: Option<u64>) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL};
    use windows::core::Interface;
    let label = webview.label().to_owned();
    let _ = webview.with_webview(move |view| unsafe {
        if let Some(turn) = main_turn {
            // A timer can already have queued this callback when the popup or main gains focus.
            if turn != FOCUS_TURN.load(Ordering::Acquire) || MAIN_LOW.load(Ordering::Acquire) == low
                || (low && (!other_app_in_front() || crate::guide::presented())) { return; }
        }
        let Ok(core) = view.controller().CoreWebView2() else { return };
        let Ok(core) = core.cast::<ICoreWebView2_19>() else { return };
        let level = if low { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL };
        match core.SetMemoryUsageTargetLevel(level) {
            Ok(()) => {
                if main_turn.is_some() { MAIN_LOW.store(low, Ordering::Release); }
                crate::log::info(&format!("webview memory: {label} {}", if low { "low" } else { "normal" }));
            }
            Err(error) => crate::log::warn(&format!("webview memory: {label} not set: {error}")),
        }
    });
}

#[cfg(not(windows))]
fn apply(_webview: &Webview, _low: bool, _main_turn: Option<u64>) {}

fn set_low(webview: &Webview, low: bool) { apply(webview, low, None); }

// The popup renders through main. Warm it before IPC even if focus is still on the game.
// Arm the usual fallback too: a rejected or abandoned request may never get a focus event.
#[cfg(windows)]
pub(crate) fn panel_requested(app: &AppHandle) { main_activity(app, true); }

/// Aster's window came to the front or left it.
pub(crate) fn main_focus_changed(app: &AppHandle, focused: bool) { main_activity(app, !focused); }

fn main_activity(app: &AppHandle, arm_timer: bool) {
    let turn = FOCUS_TURN.fetch_add(1, Ordering::AcqRel) + 1;
    if MAIN_LOW.load(Ordering::Acquire) {
        if let Some(main) = app.get_webview("main") { apply(&main, false, Some(turn)); }
    }
    if !arm_timer { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(AWAY_BEFORE_LOW).await;
        if FOCUS_TURN.load(Ordering::Acquire) != turn { return; }
        let Some(main) = app.get_webview("main") else { return };
        apply(&main, true, Some(turn));
    });
}

static DISCORD_IDLE_LOW: AtomicBool = AtomicBool::new(false);
static DISCORD_CALL: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
pub(crate) fn discord_call_active(child: Option<&Webview>, active: bool) {
    DISCORD_CALL.store(active, Ordering::Release);
    if let Some(child) = child {
        set_low(child, !active && DISCORD_IDLE_LOW.load(Ordering::Acquire));
    }
}

/// The hidden Discord page, when there is one.
#[tauri::command]
pub(crate) fn discord_memory(app: AppHandle, caller: Webview, low: bool) -> Result<bool, String> {
    if caller.label() != "main" { return Err("Invalid Discord caller".into()); }
    let Some(child) = app.get_webview("discord-workspace") else { return Ok(false) };
    DISCORD_IDLE_LOW.store(low, Ordering::Release);
    set_low(&child, low && !DISCORD_CALL.load(Ordering::Acquire));
    Ok(true)
}
