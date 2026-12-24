#[cfg(windows)]
#[path = "discord_calls.rs"]
mod calls;

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::webview::{NewWindowResponse, Webview, WebviewBuilder};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, State, Url, WebviewUrl, WebviewWindowBuilder};

use crate::{accounts_snapshot, store::AppState, AccountsStatus};

#[cfg(test)]
const LOGIN_URL: &str = "https://discord.com/login";
const WORKSPACE_URL: &str = "https://discord.com/channels/@me";
const WINDOW_LABEL: &str = "discord-login";
const PANEL: &str = "discord-workspace";
static PANEL_NEEDS_LOGIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WORKSPACE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static WORKSPACE_SEEN: Mutex<[Option<Instant>; 2]> = Mutex::new([None; 2]);
/// Each request to the page's data script is a job with its own number, polled until it is done.
static API_JOB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn discord_page(url: &Url) -> bool {
    url.scheme() == "https"
        && matches!(url.host_str(), Some("discord.com" | "www.discord.com"))
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
}

fn discord_workspace(url: &Url) -> bool {
    if !discord_page(url) {
        return false;
    }
    let Some(parts) = url.path_segments() else { return false };
    let mut path: Vec<_> = parts.collect();
    if path.last() == Some(&"") { path.pop(); }
    let snowflake = |value: &str| (16..=20).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit());
    match path.as_slice() {
        ["channels", "@me"] => true,
        ["channels", guild] => snowflake(guild),
        ["channels", "@me", channel] => snowflake(channel),
        ["channels", guild, channel] => snowflake(guild) && snowflake(channel),
        ["channels", guild, channel, message] => (guild == &"@me" || snowflake(guild)) && snowflake(channel) && snowflake(message),
        _ => false,
    }
}

fn discord_profile(app: &AppHandle) -> Result<PathBuf, String> {
    let _ = app;
    Ok(crate::paths::get().webview("discord-web"))
}

fn browser_args(app: &AppHandle) -> Option<&str> {
    app.config().app.windows.iter().find(|window| window.label == "main")
        .and_then(|window| window.additional_browser_args.as_deref())
}

#[cfg(windows)]
fn route_workspace_notifications(window: &Webview, app: AppHandle) {
    use tauri::Emitter;
    use webview2_com::{take_pwstr, NotificationReceivedEventHandler};
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_24;
    use windows::core::{Interface, PWSTR};

    #[derive(Clone, serde::Serialize)]
    struct DiscordNotification {
        title: String,
        body: String,
    }

    let _ = window.with_webview(move |webview| unsafe {
        let Ok(core) = webview.controller().CoreWebView2() else { return };
        let Ok(notifications) = core.cast::<ICoreWebView2_24>() else { return };
        let handler = NotificationReceivedEventHandler::create(Box::new(move |sender, event| {
            let (Some(sender), Some(event)) = (sender, event) else { return Ok(()) };
            let mut page = PWSTR::null();
            sender.Source(&mut page)?;
            if !Url::parse(&take_pwstr(page)).is_ok_and(|url| discord_workspace(&url)) {
                return Ok(());
            }
            let mut origin = PWSTR::null();
            event.SenderOrigin(&mut origin)?;
            let origin = take_pwstr(origin);
            if !Url::parse(&origin).is_ok_and(|url| discord_page(&url) && url.path() == "/") {
                return Ok(());
            }
            let notification = event.Notification()?;
            let mut title = PWSTR::null();
            notification.Title(&mut title)?;
            let title: String = take_pwstr(title).trim().chars().take(180).collect();
            if title.is_empty() { return Ok(()) }
            let mut body = PWSTR::null();
            notification.Body(&mut body)?;
            let body: String = take_pwstr(body).trim().chars().take(300).collect();
            let Some(main) = app.get_webview_window("main") else { return Ok(()) };
            if app.emit_to("main", "discord-notification", DiscordNotification { title, body }).is_ok()
                && main.is_focused().unwrap_or(false)
            {
                // The shared Aster banner is informational and has no browser click action.
                event.SetHandled(true)?;
                notification.ReportShown()?;
                notification.ReportClosed()?;
            }
            Ok(())
        }));
        // WebView2 owns this handler until this private workspace view is destroyed.
        let mut registration = 0;
        let _ = notifications.add_NotificationReceived(&handler, &mut registration);
    });
}

/// The Discord page lives in a hidden WebView: a permission prompt drawn by WebView2 would never be
/// seen, so the microphone stayed off and «Unmute» did nothing. Discord's own pages get the microphone
/// (voice), notifications (routed to Aster's banners above) and sound without a prompt; nothing else,
/// and nothing for any other origin (the camera stays off: Aster has no video surface for it).
#[cfg(windows)]
fn grant_workspace_permissions(window: &Webview) {
    use webview2_com::{take_pwstr, PermissionRequestedEventHandler};
    use webview2_com::Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY,
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS, COREWEBVIEW2_PERMISSION_STATE_ALLOW};
    use windows::core::PWSTR;

    let _ = window.with_webview(move |webview| unsafe {
        let Ok(core) = webview.controller().CoreWebView2() else { return };
        let handler = PermissionRequestedEventHandler::create(Box::new(move |_sender, args| {
            let Some(args) = args else { return Ok(()) };
            let mut uri = PWSTR::null();
            args.Uri(&mut uri)?;
            if !Url::parse(&take_pwstr(uri)).is_ok_and(|url| discord_page(&url)) { return Ok(()); }
            let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
            args.PermissionKind(&mut kind)?;
            if kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE || kind == COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS
                || kind == COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY {
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)?;
                if kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE { crate::log::info("discord call: workspace microphone permission granted"); }
            }
            Ok(())
        }));
        let mut registration = 0;
        if core.add_PermissionRequested(&handler, &mut registration).is_err() {
            crate::log::warn("discord call: workspace permission handler unavailable");
        }
    });
}

#[derive(serde::Deserialize)]
pub struct WorkspaceBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl WorkspaceBounds {
    pub(crate) fn position(&self) -> LogicalPosition<f64> {
        LogicalPosition::new(self.x, self.y)
    }

    pub(crate) fn size(&self) -> LogicalSize<f64> {
        LogicalSize::new(self.width, self.height)
    }

    pub(crate) fn check(&self) -> Result<(), String> {
        if !(0.0..=32768.0).contains(&self.x) || !(0.0..=32768.0).contains(&self.y)
            || !(100.0..=32768.0).contains(&self.width) || !(100.0..=32768.0).contains(&self.height) {
            return Err("Invalid panel geometry".to_owned());
        }
        Ok(())
    }
}

fn conversation_id(value: &str) -> bool {
    (16..=20).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// A server voice channel as `guild/channel`, both snowflakes.
fn voice_channel_target(value: &str) -> bool {
    value.split_once('/').is_some_and(|(guild, channel)| conversation_id(guild) && conversation_id(channel))
}

// ---- What Aster may ask of the hidden Discord page ----------------------------------------------
// Every action is a fixed word or a fixed word with checked arguments: nothing from the interface
// reaches the page as code.

/// Settings controls are named by kind and position on the open settings page, e.g. `switch-3`.
fn settings_control(value: &str) -> bool {
    value.split_once('-').is_some_and(|(kind, index)| matches!(kind, "switch" | "slider" | "select" | "radio" | "text")
        && (1..=3).contains(&index.len()) && index.bytes().all(|byte| byte.is_ascii_digit()))
}

fn small_number(value: &str, max: u32) -> bool {
    (1..=3).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit()) && value.parse::<u32>().is_ok_and(|n| n <= max)
}

/// `settings:open:<section>`, `settings:read`, `settings:close`, `settings:set:<control>:<0|1|option>`,
/// `settings:slide:<control>:<0-100>`, `settings:options:<control>`, `settings:pick:<control>:<option>`.
fn settings_action(action: &str) -> bool {
    let Some(rest) = action.strip_prefix("settings:") else { return false };
    if matches!(rest, "read" | "close" | "logout") { return true; }
    if let Some(section) = rest.strip_prefix("open:") {
        return matches!(section, "account" | "profiles" | "privacy" | "voice" | "notifications" | "appearance" | "text" | "accessibility"
            | "language" | "activity" | "keybinds" | "advanced");
    }
    if let Some(control) = rest.strip_prefix("options:") { return settings_control(control); }
    let Some((verb, rest)) = rest.split_once(':') else { return false };
    let Some((control, value)) = rest.split_once(':') else { return false };
    // Text for a field of Discord's settings (a display name, pronouns, about me): one line or a few, short.
    if verb == "write" {
        return control.starts_with("text-") && settings_control(control) && value.chars().count() <= 190
            && !value.chars().any(|ch| ch.is_control() && ch != '\n');
    }
    settings_control(control) && match verb {
        "set" | "pick" => small_number(value, 200),
        "slide" => small_number(value, 100),
        _ => false,
    }
}

/// A custom status: at most 128 characters, no control characters.
fn custom_status(text: &str) -> bool {
    text.chars().count() <= 128 && !text.chars().any(char::is_control)
}

fn widget_action(action: &str) -> bool {
    matches!(action, "keep-alive" | "status" | "directory" | "mic" | "sound" | "leave" | "members:toggle" | "events")
        || action.strip_prefix("inbox:").is_some_and(|ids| {
            ids.len() <= 21 * 41 && (2..=41).contains(&ids.split(',').count()) && ids.split(',').all(conversation_id)
        })
        || action.strip_prefix("person:").is_some_and(conversation_id)
        || action.strip_prefix("voice:").or_else(|| action.strip_prefix("voice-confirm:")).is_some_and(voice_channel_target)
        || matches!(action.strip_prefix("friends:"), Some("online" | "all" | "pending" | "blocked"))
        || action.strip_prefix("friend-accept:").is_some_and(conversation_id)
        || action.strip_prefix("friend-ignore:").is_some_and(conversation_id)
        || matches!(action.strip_prefix("presence:"), Some("online" | "idle" | "dnd" | "invisible"))
        || action.strip_prefix("custom-status:").is_some_and(custom_status)
        || settings_action(action)
}

/// An emoji to react with: the character and, after `|`, Discord's name for the picker search.
fn reaction(value: &str) -> bool {
    let (emoji, name) = value.split_once('|').unwrap_or((value, ""));
    let word = |text: &str, max: usize| text.len() <= max && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'~');
    // A character emoji, or a server emoji as Discord writes it: `:name:`.
    let custom = emoji.len() > 2 && emoji.starts_with(':') && emoji.ends_with(':') && word(&emoji[1..emoji.len() - 1], 32);
    !emoji.is_empty() && (custom || (emoji.chars().count() <= 16 && !emoji.chars().any(|ch| ch.is_control() || ch.is_ascii_alphanumeric() || ch == ':')))
        && word(name, 40)
}

fn conversation_action(action: &str, guild: bool, message: Option<&str>, emoji: Option<&str>) -> bool {
    match action {
        "read" | "send" | "pins" | "reply-cancel" | "threads" | "notify" => true,
        "notify-set" => emoji.is_some_and(|value| small_number(value, 9)),
        "call" => !guild,
        "reply" | "wave" | "pin-message" | "delete" | "mark-unread" | "edit" => message.is_some_and(conversation_id),
        "react" => message.is_some_and(conversation_id) && emoji.is_some_and(reaction),
        // Forward a message to a conversation found by name; search the channel; read a DM's profile;
        // pick a GIF of the trending list; add a friend to a direct message. The text is checked below.
        "forward" | "jump" => message.is_some_and(conversation_id),
        "search" | "search-close" | "gifs" | "close-panels" => true,
        "gif-send" => emoji.is_some_and(|value| small_number(value, 30)),
        "profile" | "add-to-dm" => !guild,
        _ => false,
    }
}

/// Names and search words typed into Discord's own fields: short, one line.
fn lookup_text(action: &str, text: Option<&str>) -> bool {
    !matches!(action, "forward" | "search" | "add-to-dm")
        || text.is_some_and(|value| !value.is_empty() && value.chars().count() <= 100 && !value.chars().any(char::is_control))
}

fn requires_login(child: &Webview) -> bool {
    PANEL_NEEDS_LOGIN.load(std::sync::atomic::Ordering::Acquire)
        || child.url().is_ok_and(|url| discord_page(&url) && url.path().trim_end_matches('/') == "/login")
}

// A browser session retains its account, media and voice connection while the user navigates Aster.
fn hidden_workspace(app: &AppHandle, destination: Url) -> Result<Webview, String> {
    if let Some(child) = app.get_webview(PANEL) { return Ok(child); }
    let main = app.get_window("main").ok_or("Missing Aster window")?;
    PANEL_NEEDS_LOGIN.store(false, std::sync::atomic::Ordering::Release);
    let mut builder = WebviewBuilder::new(PANEL, WebviewUrl::External(destination))
        .initialization_script(include_str!("discord_calls.js"))
        .initialization_script(crate::login_window::scrollbar_script(app))
        .data_directory(discord_profile(app)?).disable_drag_drop_handler().devtools(false)
        .focused(false)
        .on_navigation(|url| {
            if discord_page(url) && url.path().trim_end_matches('/') == "/login" {
                PANEL_NEEDS_LOGIN.store(true, std::sync::atomic::Ordering::Release);
                return false;
            }
            discord_workspace(url)
        }).on_new_window(|_, _| NewWindowResponse::Deny);
    if let Some(args) = browser_args(app) { builder = builder.additional_browser_args(args); }
    let child = main.add_child(builder, LogicalPosition::new(-4096.0, -4096.0), LogicalSize::new(1200.0, 760.0))
        .map_err(|error| error.to_string())?;
    child.hide().map_err(|error| error.to_string())?;
    #[cfg(windows)]
    {
        grant_workspace_permissions(&child);
        route_workspace_notifications(&child, app.clone());
        calls::watch(app);
    }
    Ok(child)
}

#[tauri::command]
pub async fn discord_workspace_panel(app: AppHandle, caller: Webview, bounds: Option<WorkspaceBounds>, refresh: Option<bool>, channel: Option<String>, guild: Option<String>) -> Result<(), String> {
    if caller.label() != "main" { return Err("Invalid Discord caller".into()); }
    // Geometry was accepted by older callers. The Discord WebView is always hidden.
    let _ = bounds;
    if guild.as_deref().is_some_and(|id| !conversation_id(id)) || channel.as_deref().is_some_and(|id| !conversation_id(id)) {
        return Err("Invalid Discord conversation".into());
    }
    let scope = guild.as_deref().unwrap_or("@me");
    let tail = channel.as_ref().map(|id| format!("/{id}")).unwrap_or_default();
    let route = format!("https://discord.com/channels/{scope}{tail}");
    let destination = Url::parse(&route).map_err(|error| error.to_string())?;
    let _lock = WORKSPACE_LOCK.lock().await;
    let existing = app.get_webview(PANEL);
    let Some(child) = existing else {
        hidden_workspace(&app, destination)?;
        return Ok(());
    };
    if !requires_login(&child) && refresh != Some(true) && channel.is_none() && guild.is_none() { return Ok(()); }
    #[cfg(windows)]
    if child.url().is_ok_and(|url| discord_workspace(&url)) && !requires_login(&child) {
        let action = format!("route:{scope}{tail}");
        match widget_script(&child, &action).await? {
            serde_json::Value::Bool(true) => return Ok(()),
            serde_json::Value::String(reason) if reason == "busy" => return Err("Discord controls unavailable".into()),
            state if state.get("inCall").and_then(serde_json::Value::as_bool) == Some(true) => return Ok(()),
            _ => {}
        }
    }
    PANEL_NEEDS_LOGIN.store(false, std::sync::atomic::Ordering::Release);
    child.navigate(destination).map_err(|error| error.to_string())
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum DiscordPage { Pending, Workspace }

#[cfg(windows)]
async fn observe_discord_page(child: &Webview) -> DiscordPage {
    use webview2_com::{CoTaskMemPWSTR, ExecuteScriptCompletedHandler};
    let (ready, result) = tokio::sync::oneshot::channel();
    if child.with_webview(move |view| unsafe {
        let Ok(core) = view.controller().CoreWebView2() else { return };
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |status, answer| {
            let page = match (status.is_ok(), answer.as_str()) {
                (true, "\"workspace\"") => DiscordPage::Workspace,
                _ => DiscordPage::Pending,
            };
            let _ = ready.send(page);
            Ok(())
        }));
        let script = CoTaskMemPWSTR::from("location.pathname.startsWith('/channels/') && document.querySelector('[data-list-id=guildsnav], [data-list-item-id^=guildsnav___]') ? 'workspace' : 'pending'");
        let _ = core.ExecuteScript(*script.as_ref().as_pcwstr(), &handler);
    }).is_err() {
        return DiscordPage::Pending;
    }
    tokio::time::timeout(Duration::from_secs(2), result).await.ok().and_then(Result::ok).unwrap_or(DiscordPage::Pending)
}

#[cfg(not(windows))]
async fn observe_discord_page(_child: &Webview) -> DiscordPage {
    DiscordPage::Pending
}

#[tauri::command]
pub(crate) async fn discord_web_account(app: AppHandle, caller: Webview, state: State<'_, AppState>, panel: bool) -> Result<Option<AccountsStatus>, String> {
    if caller.label() != "main" { return Err("Invalid Discord caller".into()); }
    read_account(&app, &state, panel).await
}

async fn read_account(app: &AppHandle, state: &AppState, panel: bool) -> Result<Option<AccountsStatus>, String> {
    let label = if panel { PANEL } else { WINDOW_LABEL };
    let Some(child) = app.get_webview(label) else { return Ok(None); };
    let needs_login = panel && PANEL_NEEDS_LOGIN.load(std::sync::atomic::Ordering::Acquire);
    let in_workspace = !needs_login && child.url().as_ref().is_ok_and(discord_workspace);
    let page = if in_workspace { observe_discord_page(&child).await } else { DiscordPage::Pending };
    let ready = {
        let mut observed = WORKSPACE_SEEN.lock().unwrap();
        let since = &mut observed[panel as usize];
        if !in_workspace || page != DiscordPage::Workspace {
            *since = None;
            false
        } else {
            since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(900)
        }
    };
    let login = needs_login || child.url().is_ok_and(|url| discord_page(&url) && url.path().trim_end_matches('/') == "/login");
    if !ready && (!login || !panel) { return Ok(None); }
    {
        let mut user = state.user.lock().unwrap();
        if user.accounts.discord_linked != ready {
            user.accounts.discord_linked = ready;
            if let Err(error) = state.save_user_checked(&user) {
                user.accounts.discord_linked = !ready;
                return Err(error);
            }
        }
    }
    if ready && !panel {
        if let Some(window) = app.get_webview_window(WINDOW_LABEL) { let _ = window.close(); }
        let _lock = WORKSPACE_LOCK.lock().await;
        if let Some(child) = app.get_webview(PANEL).filter(requires_login) {
            PANEL_NEEDS_LOGIN.store(false, std::sync::atomic::Ordering::Release);
            if let Ok(destination) = Url::parse(WORKSPACE_URL) { let _ = child.navigate(destination); }
        }
    }
    Ok(Some(accounts_snapshot(state)))
}

#[cfg(windows)]
async fn widget_script(child: &Webview, action: &str) -> Result<serde_json::Value, String> {
    // User settings have their own script: it opens Discord's settings and works their controls.
    let source = if action.starts_with("settings:") { include_str!("discord_settings.js") } else { include_str!("discord_widget.js") };
    let script = format!("{}({})", source, serde_json::json!(action));
    // The full roster, guilds and DMs can exceed the normal status response budget.
    if action == "directory" { return execute_script_capped(child, script, 1_500_000).await; }
    let answer = execute_workspace_script(child, script).await?;
    if answer.as_bool() == Some(false) && !action.starts_with("read-") && !action.starts_with("voice-confirm:") { missing_control(action); }
    Ok(answer)
}

/// One line for an action whose control the Discord page did not have. Only the action is written, without the
/// ids or the text after it, and once a minute at most for each.
#[cfg(windows)]
fn missing_control(action: &str) {
    static SAID: std::sync::Mutex<Vec<(String, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());
    let mut parts = action.split(':');
    let first = parts.next().unwrap_or_default();
    // Settings and friend tabs name themselves with a second fixed word; everything else has an id there.
    let name = match (first, parts.next()) {
        ("settings" | "friends", Some(verb)) if verb.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-') => format!("{first}:{verb}"),
        _ => first.to_owned(),
    };
    let mut said = SAID.lock().unwrap_or_else(|error| error.into_inner());
    said.retain(|(_, at)| at.elapsed() < Duration::from_secs(60));
    if said.iter().any(|(seen, _)| *seen == name) { return; }
    crate::log::warn(&format!("discord page: no control for {name}"));
    said.push((name, std::time::Instant::now()));
}

#[cfg(windows)]
async fn execute_workspace_script(child: &Webview, script: String) -> Result<serde_json::Value, String> {
    execute_script_capped(child, script, 150_000).await
}

/// Runs a script in the hidden Discord page and parses its JSON answer, at most `cap` characters long.
#[cfg(windows)]
async fn execute_script_capped(child: &Webview, script: String, cap: usize) -> Result<serde_json::Value, String> {
    use webview2_com::{CoTaskMemPWSTR, ExecuteScriptCompletedHandler};
    let (send, receive) = tokio::sync::oneshot::channel();
    child.with_webview(move |view| unsafe {
        let Ok(core) = view.controller().CoreWebView2() else { return };
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |status, answer| {
            let answer = answer.as_str();
            let value = if status.is_ok() && answer.len() <= cap { serde_json::from_str(answer).ok() } else { None };
            let _ = send.send(value);
            Ok(())
        }));
        let source = CoTaskMemPWSTR::from(script.as_str());
        let _ = core.ExecuteScript(*source.as_ref().as_pcwstr(), &handler);
    }).map_err(|e| e.to_string())?;
    tokio::time::timeout(Duration::from_secs(3), receive).await.ok().and_then(Result::ok).flatten().ok_or_else(|| "Discord workspace unavailable".into())
}

#[tauri::command]
pub async fn discord_widget(app: AppHandle, caller: Webview, action: String) -> Result<serde_json::Value, String> {
    if caller.label() != "main" || !widget_action(&action) { return Err("Invalid Discord action".into()); }
    let _lock = WORKSPACE_LOCK.lock().await;
    let child = if let Some(child) = app.get_webview(PANEL) {
        child
    } else if matches!(action.as_str(), "keep-alive" | "status" | "directory") && app.state::<AppState>().user.lock().unwrap().accounts.discord_linked {
        hidden_workspace(&app, Url::parse(WORKSPACE_URL).map_err(|error| error.to_string())?)?
    } else {
        return Ok(serde_json::Value::Null);
    };
    if action == "keep-alive" { return Ok(serde_json::Value::Bool(true)); }
    if requires_login(&child) {
        return Ok(if matches!(action.as_str(), "status" | "directory") {
            serde_json::json!({ "requiresLogin": true, "inCall": false, "controls": [], "participants": [], "friends": [] })
        } else { serde_json::Value::Bool(false) });
    }
    if !child.url().is_ok_and(|url| discord_workspace(&url)) { return Ok(serde_json::Value::Null); }
    #[cfg(windows)]
    {
        if let Some(target) = action.strip_prefix("voice:") {
            // The hidden workspace can still be on a DM or another server.
            // Only retry a missing row. Never issue a second click on an uncertain reply.
            let (guild, _) = target.split_once('/').ok_or("Invalid Discord action")?;
            let mut routed = false;
            for attempt in 0..=10 {
                if attempt > 0 { tokio::time::sleep(Duration::from_millis(120)).await; }
                if requires_login(&child) || !child.url().is_ok_and(|url| discord_workspace(&url)) { break; }
                let result = widget_script(&child, &action).await?;
                if result.as_bool() == Some(true) {
                    crate::log::info("discord voice: sidebar requested");
                    return Ok(result);
                }
                match result.as_str() {
                    Some("server") if !routed => {
                        routed = true;
                        if widget_script(&child, &format!("route:{guild}")).await?.as_bool() != Some(true) { break; }
                    }
                    Some("server" | "loading") => {}
                    _ => break,
                }
            }
            crate::log::warn("discord voice: sidebar unavailable");
            return Ok(serde_json::Value::Bool(false));
        }
        if action.starts_with("voice-confirm:") {
            let confirmed = widget_script(&child, &action).await?.as_bool() == Some(true);
            if confirmed { crate::log::info("discord voice: sidebar connected"); }
            return Ok(serde_json::Value::Bool(confirmed));
        }
        // The fallback page may redraw the button long after the click. A click
        // alone is no confirmation, and a second one could undo the first.
        if matches!(action.as_str(), "mic" | "sound") {
            let read = format!("read-{action}");
            let Some(before) = widget_script(&child, &read).await?.as_bool() else {
                return Ok(serde_json::Value::Bool(false));
            };
            if widget_script(&child, &action).await?.as_bool() == Some(true) {
                for _ in 0..10 {
                    tokio::time::sleep(Duration::from_millis(75)).await;
                    if widget_script(&child, &read).await?.as_bool() == Some(!before) {
                        return Ok(serde_json::Value::Bool(true));
                    }
                }
            }
            return Ok(serde_json::Value::Bool(false));
        }
        widget_script(&child, &action).await
    }
    #[cfg(not(windows))]
    { Ok(serde_json::Value::Null) }
}

#[tauri::command]
pub async fn discord_conversation(app: AppHandle, caller: Webview, action: String, channel: String, text: Option<String>, guild: Option<String>,
    message: Option<String>, emoji: Option<String>) -> Result<serde_json::Value, String> {
    let scope = guild.as_deref().unwrap_or("@me");
    if caller.label() != "main" || !conversation_id(&channel) || guild.as_deref().is_some_and(|id| !conversation_id(id))
        || !conversation_action(&action, guild.is_some(), message.as_deref(), emoji.as_deref()) {
        return Err("Invalid Discord action".into());
    }
    let text = text.as_deref().map(str::trim);
    if !lookup_text(&action, text) { return Err("Invalid Discord text".into()); }
    if (action == "send" || action == "edit") && !text.is_some_and(|value| !value.is_empty() && value.encode_utf16().count() <= 2_000 &&
        !value.chars().any(|ch| ch.is_control() && ch != '\n' && ch != '\t')) {
        return Err("Invalid Discord message".into());
    }
    let _lock = WORKSPACE_LOCK.lock().await;
    let Some(child) = app.get_webview(PANEL).filter(|child| !requires_login(child)) else {
        return Ok(serde_json::Value::Null);
    };
    if !child.url().is_ok_and(|url| discord_workspace(&url) &&
        url.path_segments().is_some_and(|mut parts| parts.nth(1) == Some(scope) && parts.next() == Some(channel.as_str()))) {
        return Ok(serde_json::Value::Null);
    }
    #[cfg(windows)]
    {
        let args = serde_json::json!({ "action": action, "channel": channel, "guild": guild, "text": text, "message": message, "emoji": emoji });
        let answer = execute_workspace_script(&child, format!("{}({args})", include_str!("discord_conversation.js"))).await?;
        if answer.as_bool() == Some(false) { missing_control(&action); }
        Ok(answer)
    }
    #[cfg(not(windows))]
    { Ok(serde_json::Value::Null) }
}

// ---- Discord's data, read by id ------------------------------------------------------------------
// discord_api.js reads the client's own stores and REST API inside the signed-in page, keyed by the
// server, channel and message ids Aster asks for: never by what the hidden page happens to show.
// Every request is a word from a fixed list with checked ids and text; the page answers
// `{ ok: true, data }` or `{ ok: false, error }`, and a request that takes too long answers "timeout".

/// One line or a few, with no control characters but new lines and tabs, at most `max` UTF-16 units.
fn message_text(value: Option<&str>, max: usize) -> bool {
    value.is_some_and(|text| !text.trim().is_empty() && text.encode_utf16().count() <= max
        && !text.chars().any(|ch| ch.is_control() && ch != '\n' && ch != '\t'))
}

/// A reaction as Discord's API names it: a character emoji, or a server emoji as `name:id`.
fn reaction_key(value: &str) -> bool {
    if let Some((name, id)) = value.split_once(':') {
        return !name.is_empty() && name.len() <= 32 && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'~')
            && conversation_id(id);
    }
    !value.is_empty() && value.chars().count() <= 16 && !value.chars().any(|ch| ch.is_control() || ch.is_ascii_alphanumeric() || ch == ':' || ch == '/' || ch == '%')
}

fn api_request(op: &str, guild: Option<&str>, channel: Option<&str>, message: Option<&str>, text: Option<&str>, value: Option<&str>) -> bool {
    let id = |value: Option<&str>| value.is_some_and(conversation_id);
    let optional = |value: Option<&str>| value.is_none_or(conversation_id);
    #[cfg(windows)]
    if matches!(op, "call-start" | "call-accept" | "call-decline") {
        return guild.is_none() && message.is_none() && text.is_none() && value.is_none()
            && channel.is_some_and(|id| if op == "call-start" { conversation_id(id) } else { calls::handle(id) });
    }
    if !optional(guild) || !optional(channel) || !optional(message) { return false; }
    match op {
        "voice-input-volume" | "voice-output-volume" => id(channel) && guild.is_none() && message.is_none() && text.is_none()
            && value.is_some_and(|s| s.len() <= 3 && s.parse::<u8>().is_ok_and(|v| v <= 100 && s == v.to_string())),
        "guilds" | "voice" | "voice-leave" | "voice-mute" | "voice-deaf" => true,
        "channels" | "events" => id(guild),
        "voice-join" | "notify" | "members" | "threads" => id(guild) && id(channel),
        "notify-set" => id(guild) && id(channel) && matches!(value, Some("0" | "1" | "2" | "3" | "mute" | "unmute")),
        "messages" => id(channel) && matches!(value, None | Some("around")) && (value.is_none() || id(message)),
        "pins" => id(channel),
        "profile" => id(channel) && guild.is_none(),
        "friend-activity" => id(channel) && guild.is_none() && message.is_none() && text.is_none() && value.is_none(),
        "author-profile" | "author-friend" | "author-dm" => id(guild) && id(channel) && id(message) && text.is_none() && value.is_none(),
        "send" => id(channel) && message_text(text, 2_000),
        "edit" => id(channel) && id(message) && message_text(text, 2_000),
        "delete" | "pin" | "unpin" | "unread" => id(channel) && id(message),
        "react" | "unreact" => id(channel) && id(message) && value.is_some_and(reaction_key),
        "search" => id(channel) && text.is_some_and(|words| !words.trim().is_empty() && words.chars().count() <= 100 && !words.chars().any(char::is_control)),
        _ => false,
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn discord_api(app: AppHandle, caller: Webview, op: String, guild: Option<String>, channel: Option<String>, message: Option<String>,
    text: Option<String>, value: Option<String>) -> Result<serde_json::Value, String> {
    if caller.label() != "main" || !api_request(&op, guild.as_deref(), channel.as_deref(), message.as_deref(), text.as_deref(), value.as_deref()) {
        return Err("Invalid Discord request".into());
    }
    let child = {
        let _lock = WORKSPACE_LOCK.lock().await;
        match app.get_webview(PANEL) {
            Some(child) => child,
            None if app.state::<AppState>().user.lock().unwrap().accounts.discord_linked =>
                hidden_workspace(&app, Url::parse(WORKSPACE_URL).map_err(|error| error.to_string())?)?,
            None => return Ok(serde_json::json!({ "ok": false, "error": "unavailable" })),
        }
    };
    if requires_login(&child) { return Ok(serde_json::json!({ "ok": false, "error": "login" })); }
    if !child.url().is_ok_and(|url| discord_workspace(&url)) { return Ok(serde_json::json!({ "ok": false, "error": "unavailable" })); }
    #[cfg(windows)]
    {
        if matches!(op.as_str(), "call-start" | "call-accept" | "call-decline") {
            return calls::apply(&child, &op, channel.as_deref().unwrap_or_default()).await;
        }
        // Never log a server, channel, account, raw error or response.
        let log_join = |response: &serde_json::Value| {
            if op != "voice-join" { return; }
            let stage = match response.get("error").and_then(serde_json::Value::as_str) {
                Some("unavailable") => "unavailable",
                Some("forbidden") => "forbidden",
                Some("lost") => "lost",
                Some(_) => "failed",
                None if response.pointer("/data/channelId").and_then(serde_json::Value::as_str) != channel.as_deref() => "not selected",
                None if response.pointer("/data/connecting").and_then(serde_json::Value::as_bool) == Some(false) => "connected",
                None => "connecting",
            };
            crate::log::info(&format!("discord voice: client {stage}"));
        };
        let job = API_JOB.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let args = serde_json::json!({ "op": op, "job": job, "guild": guild, "channel": channel, "message": message, "text": text, "value": value });
        let started = execute_script_capped(&child, format!("{}({args})", include_str!("discord_api.js")), 4_000_000).await?;
        if started.as_str() != Some("pending") { log_join(&started); return Ok(started); }
        // Discord's search may first answer that it is still indexing; members wait for the list to fill.
        let limit = match op.as_str() { "search" => 16, "voice-join" | "members" => 10, _ => 9 };
        let deadline = Instant::now() + Duration::from_secs(limit);
        let poll = format!("(id => {{ const jobs = window.__asterJobs; const job = jobs && jobs[id]; if (!job) return {{ ok: false, error: \"lost\" }}; \
            if (!job.done) return \"pending\"; delete jobs[id]; return job.result; }})({job})");
        loop {
            tokio::time::sleep(Duration::from_millis(90)).await;
            match execute_script_capped(&child, poll.clone(), 4_000_000).await {
                Ok(serde_json::Value::String(state)) if state == "pending" => {}
                Ok(answer) => { log_join(&answer); return Ok(answer); }
                // A page that reloads meanwhile loses its jobs: say so instead of waiting.
                Err(_) if !child.url().is_ok_and(|url| discord_workspace(&url)) => return Ok(serde_json::json!({ "ok": false, "error": "lost" })),
                Err(_) => {}
            }
            if Instant::now() >= deadline {
                if op == "voice-join" { crate::log::warn("discord voice: client timeout"); }
                return Ok(serde_json::json!({ "ok": false, "error": "timeout" }));
            }
        }
    }
    #[cfg(not(windows))]
    { Ok(serde_json::json!({ "ok": false, "error": "unavailable" })) }
}

#[tauri::command]
pub async fn discord_workspace_input(app: AppHandle, caller: Webview, action: String) -> Result<(), String> {
    if caller.label() != "main" || !matches!(action.as_str(), "a" | "left" | "right" | "up" | "down") { return Err("Invalid Discord action".into()); }
    let child = app.get_webview(PANEL).ok_or("Discord workspace is closed")?;
    if !discord_workspace(&child.url().map_err(|e| e.to_string())?) { return Ok(()); }
    child.eval(format!("{}('{}')", include_str!("discord_workspace_input.js"), action)).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn discord_open_login(app: AppHandle, caller: Webview) -> Result<Option<AccountsStatus>, String> {
    if caller.label() != "main" {
        return Err("Invalid Discord workspace caller".to_owned());
    }
    let window_label = WINDOW_LABEL;
    if let Some(window) = app.get_webview_window(window_label) {
        let _ = window.unminimize();
        return window.set_focus().map(|_| None).map_err(|error| error.to_string());
    }

    let page = WORKSPACE_URL;
    let destination = Url::parse(page).map_err(|error| error.to_string())?;
    let mut builder = WebviewWindowBuilder::new(&app, window_label, WebviewUrl::External(destination));
    if let Some(args) = browser_args(&app) {
        builder = builder.additional_browser_args(args);
    }

    // The Discord site owns its session in a separate WebView profile.
    // The remote page has no Aster IPC capability.
    let result = crate::login_window::configure(&app, builder)
        .title("Discord")
        .data_directory(discord_profile(&app)?)
        .inner_size(1120.0, 760.0)
        .min_inner_size(680.0, 540.0)
        .center()
        .devtools(false)
        .on_navigation(discord_page)
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .build();

    match result {
        Ok(window) => {
            crate::login_window::track(&window);
            let handle = app.clone();
            window.on_window_event(move |event| {
                if matches!(event, tauri::WindowEvent::Destroyed) {
                    if let Some(main) = handle.get_webview_window("main") {
                        if main.is_visible().unwrap_or(false) { let _ = main.set_focus(); }
                    }
                }
            });
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if app.get_webview_window(window_label).is_none() { return Ok(None); }
                if let Some(accounts) = read_account(&app, &app.state::<AppState>(), false).await? {
                    if accounts.discord_linked { return Ok(Some(accounts)); }
                }
            }
        }
        Err(error) => match app.get_webview_window(window_label) {
            Some(window) => window.set_focus().map(|_| None).map_err(|error| error.to_string()),
            None => Err(error.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_known_widget_actions() {
        for action in ["status", "directory", "mic", "members:toggle", "friends:all", "friends:pending", "friend-accept:100000000000000000",
            "presence:dnd", "custom-status:In partita 🎮", "custom-status:", "settings:open:voice", "settings:open:advanced", "settings:logout", "events", "settings:read", "settings:close",
            "settings:set:switch-3:1", "settings:slide:slider-0:75", "settings:options:select-1", "settings:pick:select-1:4", "settings:set:radio-0:1",
            "voice:100000000000000000/200000000000000000", "person:100000000000000000", "settings:write:text-0:Andrea", "settings:write:text-2:lui/lui"] {
            assert!(widget_action(action), "{action}");
        }
        for action in ["", "friends:secret", "friend-accept:12", "presence:away", "custom-status:line\nbreak", "settings:open:billing",
            "settings:set:switch-3", "settings:set:button-1:1", "settings:slide:slider-0:101", "settings:pick:select-1:-1",
            "settings:set:switch-1234:1", "settings:eval:1", "route:@me", "open:100000000000000000", "voice:1/2", "settings:write:switch-0:x", "settings:write:text-0:a\u{7}"] {
            assert!(!widget_action(action), "{action}");
        }
        assert!(widget_action("inbox:100000000000000000,200000000000000000"));
        assert!(!widget_action("inbox:100000000000000000"));
        assert!(!widget_action("inbox:100000000000000000,@me"));
        assert!(!widget_action(&format!("inbox:100000000000000000{}", ",200000000000000000".repeat(41))));
        assert!(!widget_action(&format!("custom-status:{}", "a".repeat(129))));
    }

    #[test]
    fn accepts_only_known_conversation_actions() {
        let id = Some("100000000000000000");
        assert!(conversation_action("read", true, None, None));
        assert!(conversation_action("pins", false, None, None));
        assert!(conversation_action("reply-cancel", true, None, None));
        assert!(conversation_action("threads", true, None, None));
        assert!(conversation_action("jump", true, Some("100000000000000000"), None));
        assert!(!conversation_action("jump", true, Some("12"), None));
        assert!(conversation_action("notify-set", true, None, Some("2")));
        assert!(!conversation_action("notify-set", true, None, Some("x")));
        assert!(conversation_action("call", false, None, None));
        assert!(!conversation_action("call", true, None, None));
        assert!(conversation_action("reply", true, id, None));
        assert!(!conversation_action("reply", true, Some("12"), None));
        assert!(conversation_action("react", false, id, Some("👍|thumbsup")));
        assert!(conversation_action("react", false, id, Some("❤️")));
        assert!(conversation_action("react", false, id, Some(":pepe_2:|pepe_2")));
        for emoji in ["", "abc", "👍|Thumbs Up", "👍|<script>", "\u{7}", "::", ":a b:", ":pepe:|x;y"] {
            assert!(!conversation_action("react", false, id, Some(emoji)), "{emoji}");
        }
        assert!(conversation_action("delete", false, id, None));
        assert!(!conversation_action("delete", false, None, None));
        assert!(conversation_action("wave", true, id, None));
        assert!(!conversation_action("video", false, None, None));
        assert!(!conversation_action("video", true, None, None));
        assert!(conversation_action("forward", false, id, None));
        assert!(!conversation_action("forward", false, None, None));
        assert!(conversation_action("search", true, None, None));
        assert!(conversation_action("gif-send", false, None, Some("4")));
        assert!(!conversation_action("gif-send", false, None, Some("99")));
        assert!(conversation_action("profile", false, None, None));
        assert!(!conversation_action("profile", true, None, None));
        assert!(!conversation_action("add-to-dm", true, None, None));
        assert!(!conversation_action("eval", false, None, None));
        assert!(lookup_text("forward", Some("Giulia")));
        assert!(!lookup_text("forward", None));
        assert!(!lookup_text("search", Some("riga\nnuova")));
        assert!(!lookup_text("add-to-dm", Some(&"a".repeat(101))));
        assert!(lookup_text("read", None));
    }

    #[test]
    fn accepts_only_known_api_requests() {
        let g = Some("200000000000000000");
        let c = Some("300000000000000000");
        let m = Some("400000000000000000");
        assert!(api_request("guilds", None, None, None, None, None));
        assert!(api_request("channels", g, None, None, None, None));
        assert!(!api_request("channels", None, None, None, None, None));
        assert!(api_request("events", g, None, None, None, None));
        assert!(api_request("friend-activity", None, c, None, None, None));
        assert!(!api_request("friend-activity", None, Some("12"), None, None, None));
        assert!(!api_request("friend-activity", g, c, None, None, None));
        assert!(!api_request("friend-activity", None, c, m, None, None));
        assert!(!api_request("friend-activity", None, c, None, Some("user"), None));
        assert!(!api_request("friend-activity", None, c, None, None, m));
        for op in ["author-profile", "author-friend", "author-dm"] {
            assert!(api_request(op, g, c, m, None, None));
            assert!(!api_request(op, None, c, m, None, None));
            assert!(!api_request(op, g, None, m, None, None));
            assert!(!api_request(op, g, c, None, None, None));
            assert!(!api_request(op, g, c, Some("12"), None, None));
            assert!(!api_request(op, g, c, m, Some("user"), None));
            assert!(!api_request(op, g, c, m, None, m));
        }
        assert!(api_request("messages", g, c, None, None, None));
        assert!(api_request("messages", None, c, m, None, None));
        assert!(!api_request("messages", g, Some("12"), None, None, None));
        assert!(api_request("messages", g, c, m, None, Some("around")));
        assert!(!api_request("messages", g, c, None, None, Some("around")));
        assert!(!api_request("messages", g, c, m, None, Some("after")));
        assert!(api_request("send", g, c, m, Some("ciao\nriga"), None));
        assert!(!api_request("send", g, c, None, Some("   "), None));
        assert!(!api_request("send", g, c, None, Some(&"a".repeat(2001)), None));
        assert!(!api_request("send", g, c, None, Some("a\u{7}"), None));
        assert!(api_request("react", None, c, m, None, Some("👍")));
        assert!(api_request("react", g, c, m, None, Some("pepe_2:500000000000000000")));
        for emoji in ["", "abc", "pepe:12", "a b:500000000000000000", "../x", "%2F"] {
            assert!(!api_request("react", g, c, m, None, Some(emoji)), "{emoji}");
        }
        assert!(api_request("notify-set", g, c, None, None, Some("mute")));
        assert!(!api_request("notify-set", g, c, None, None, Some("7")));
        assert!(!api_request("notify", None, c, None, None, None));
        assert!(api_request("search", None, c, None, Some("boss finale"), None));
        assert!(!api_request("search", g, c, None, Some(&"a".repeat(101)), None));
        assert!(api_request("voice-join", g, c, None, None, None));
        assert!(!api_request("voice-join", None, c, None, None, None));
        for op in ["voice-input-volume", "voice-output-volume"] {
            for value in ["0", "7", "99", "100"] {
                assert!(api_request(op, None, c, None, None, Some(value)));
            }
            for value in ["", "01", "-1", "101", "+8", "1.5", "1e2", "64\n"] {
                assert!(!api_request(op, None, c, None, None, Some(value)));
            }
            assert!(!api_request(op, None, None, None, None, Some("50")));
            assert!(!api_request(op, g, c, None, None, Some("50")));
            assert!(!api_request(op, None, c, None, Some("other"), Some("50")));
            assert!(!api_request(op, None, c, None, None, None));
        }
        assert!(api_request("profile", None, c, None, None, None));
        assert!(!api_request("profile", g, c, None, None, None));
        assert!(!api_request("eval", g, c, None, None, None));
    }

    #[test]
    fn allows_discord_login_and_signed_in_paths() {
        for page in [
            LOGIN_URL,
            WORKSPACE_URL,
            "https://discord.com/channels/1000/2000",
            "https://www.discord.com/login",
        ] {
            assert!(discord_page(&Url::parse(page).unwrap()), "{page}");
        }
    }

    #[test]
    fn rejects_lookalikes_and_nonstandard_origins() {
        for page in [
            "http://discord.com/login",
            "https://discord.com.example.org/login",
            "https://discord.com:8443/login",
            "https://localhost/login",
            "https://account:password@discord.com/login",
            "https://discord.gg/example",
            "javascript:void(0)",
        ] {
            assert!(!discord_page(&Url::parse(page).unwrap()), "{page}");
        }
    }

    #[test]
    fn recognizes_the_signed_in_workspace_only() {
        for page in [
            WORKSPACE_URL,
            "https://discord.com/channels/@me/",
            "https://discord.com/channels/@me/100000000000000000",
            "https://discord.com/channels/200000000000000000/300000000000000000",
        ] {
            assert!(discord_workspace(&Url::parse(page).unwrap()), "{page}");
        }
        for page in [
            LOGIN_URL,
            "https://discord.com/login?redirect_to=/channels/@me",
            "https://discord.com/channels/@me/login",
            "https://discord.com/channels/@me/0",
            "https://discord.com/channels/@me//",
            "https://discord.com.example.org/channels/@me",
        ] {
            assert!(!discord_workspace(&Url::parse(page).unwrap()), "{page}");
        }
    }

    #[test]
    fn accepts_only_guild_and_channel_ids_for_voice() {
        assert!(voice_channel_target("200000000000000000/300000000000000000"));
        assert!(widget_action("voice-confirm:200000000000000000/300000000000000000"));
        for target in ["", "@me/300000000000000000", "200000000000000000", "200000000000000000/", "2000/3000",
            "200000000000000000/300000000000000000/400000000000000000", "200000000000000000/30000000000000000a"] {
            assert!(!voice_channel_target(target), "{target}");
            assert!(!widget_action(&format!("voice-confirm:{target}")));
        }
    }
}
