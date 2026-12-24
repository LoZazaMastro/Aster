use super::*;

/// What Steam answered to an uninstall Aster already confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UninstallRequest {
    /// Steam took the request without asking anything.
    Accepted,
    /// No reply in time: Steam may still have started. Never send it twice.
    Lost,
    /// The UI connection or the call is missing in this Steam.
    Unsupported,
    /// Steam wanted its own confirmation window anyway.
    Prompted,
    /// Steam reported a failure for this AppID (EAppUpdateError).
    Failed(i64),
}

/// Sent only after the user confirms the specific game in Aster.
fn uninstall_expression(appid: u32) -> String {
    format!(
        "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && (async () => {{
            const installs = globalThis.SteamClient?.Installs;
            if (['OpenUninstallWizard', 'RegisterForShowConfirmUninstall', 'RegisterForShowFailedUninstall']
                .some((name) => typeof installs?.[name] !== 'function')) return {{ outcome: 'unsupported' }};
            let dispatched = false, prompted = false, failed = null, confirm, failure;
            try {{
                confirm = installs.RegisterForShowConfirmUninstall((apps) => {{
                    if (Array.isArray(apps) && apps.includes({appid})) prompted = true;
                }});
                failure = installs.RegisterForShowFailedUninstall((app, reason) => {{
                    if (app === {appid}) failed = Number(reason) || 0;
                }});
                dispatched = true;
                await installs.OpenUninstallWizard([{appid}], '0', true);
                const end = Date.now() + 1500;
                while (Date.now() < end && !prompted && failed === null) await new Promise((done) => setTimeout(done, 100));
                return prompted ? {{ outcome: 'prompted' }} : failed !== null ? {{ outcome: 'failed', reason: failed }} : {{ outcome: 'accepted' }};
            }} catch {{
                return {{ outcome: dispatched ? 'lost' : 'unsupported' }};
            }} finally {{
                try {{ confirm?.unregister?.(); }} catch {{}}
                try {{ failure?.unregister?.(); }} catch {{}}
            }}
        }})()"
    )
}

fn uninstall_outcome(value: &Value) -> UninstallRequest {
    match value["outcome"].as_str() {
        Some("accepted") => UninstallRequest::Accepted,
        Some("lost") => UninstallRequest::Lost,
        Some("prompted") => UninstallRequest::Prompted,
        Some("failed") => UninstallRequest::Failed(value["reason"].as_i64().unwrap_or(0)),
        _ => UninstallRequest::Unsupported,
    }
}

pub(crate) fn client_pid() -> Option<Pid> {
    steam_owner()
}

// Evaluate the current local queue in the same context as the request.
// Never trust the observer's one-second cache for a destructive action.
fn paused_expression(appid: u32) -> String {
    let live = live_expression();
    let remove = uninstall_expression(appid);
    format!("(async () => {{
        const snapshot = await ({live});
        const item = snapshot?.[{appid}];
        if (item?.paused !== true || !item.unique || item.partialProgress !== true
            || !['', 'None', 'Paused', 'Downloading'].includes(item.state)) return {{ outcome: 'unsupported' }};
        return ({remove});
    }})()")
}

// Only an explicit pre-dispatch refusal permits another attempt. The ordinary
// uninstall command has no retry path and keeps its original error reporting.
fn cancellation_outcome(value: &Value) -> UninstallRequest {
    match uninstall_outcome(value) {
        UninstallRequest::Unsupported if value["outcome"] != "unsupported" => UninstallRequest::Lost,
        other => other,
    }
}

pub(crate) async fn cancel_paused(appid: u32, owner: Pid, eligible: impl FnOnce() -> bool) -> UninstallRequest {
    if appid == 0 || steam_owner() != Some(owner) { return UninstallRequest::Unsupported; }
    use tokio::time::{timeout_at, Instant};
    let deadline = Instant::now() + Duration::from_secs(8);
    let socket = match timeout_at(deadline, connect(owner)).await {
        Ok(Some(socket)) => socket,
        Ok(None) => return UninstallRequest::Unsupported,
        Err(_) => return cancellation_timeout(appid, false),
    };
    let expression = paused_expression(appid);
    if !eligible() { return UninstallRequest::Unsupported; }
    // The local disk checks can take the rest of the original budget.
    if Instant::now() >= deadline { return cancellation_timeout(appid, false); }
    match timeout_at(deadline, evaluate_value(socket, &expression)).await {
        Ok(value) => value.as_ref().map(cancellation_outcome).unwrap_or(UninstallRequest::Lost),
        Err(_) => cancellation_timeout(appid, true),
    }
}

// Once evaluation starts the client may have received the request, even
// if socket delivery was never acknowledged. Never offer an automatic retry.
fn cancellation_timeout(appid: u32, evaluating: bool) -> UninstallRequest {
    let stage = if evaluating { "dispatch-uncertain" } else { "before-dispatch" };
    crate::log::info(&format!("Steam cancel timeout steam:{appid}: {stage}"));
    if evaluating { UninstallRequest::Lost } else { UninstallRequest::Unsupported }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AbsenceCheck { Absent, Listed, Completed, NoChannel, Unreadable, Timeout }

fn check_snapshot(appid: u32, snapshot: Option<&Value>) -> AbsenceCheck {
    let Some(entries) = snapshot.and_then(Value::as_object) else { return AbsenceCheck::Unreadable; };
    match entries.get(&appid.to_string()) {
        Some(item) if item.get("completed").and_then(Value::as_bool) == Some(true) => AbsenceCheck::Completed,
        Some(_) => AbsenceCheck::Listed,
        None => AbsenceCheck::Absent,
    }
}

pub(crate) async fn check_absence(appid: u32, owner: Pid) -> AbsenceCheck {
    let read = async {
        let Some(socket) = connect(owner).await else { return AbsenceCheck::NoChannel; };
        let snapshot = evaluate_value(socket, &live_expression()).await;
        check_snapshot(appid, snapshot.as_ref())
    };
    tokio::time::timeout(Duration::from_secs(4), read).await.unwrap_or(AbsenceCheck::Timeout)
}

/// Only an already running Steam with its UI connection: Aster never starts or configures it for this.
pub(crate) async fn request_uninstall(appid: u32) -> UninstallRequest {
    if appid == 0 { return UninstallRequest::Unsupported; }
    let Some(owner) = steam_owner() else { return UninstallRequest::Unsupported };
    let ask = async {
        let socket = connect(owner).await?;
        evaluate_value(socket, &uninstall_expression(appid)).await
    };
    match tokio::time::timeout(Duration::from_secs(6), ask).await {
        Ok(Some(value)) => uninstall_outcome(&value),
        Ok(None) => UninstallRequest::Lost,
        Err(_) => UninstallRequest::Lost,
    }
}

#[cfg(test)]
mod tests {
use super::*;
#[test]
fn fresh_cancel_checks_the_live_pause_before_the_single_targeted_request() {
    let expression = paused_expression(570);
    let guard = expression.find("item?.paused !== true").unwrap();
    assert!(expression.contains("snapshot?.[570]"));
    assert!(expression.contains("!item.unique || item.partialProgress !== true"));
    assert!(expression.contains("const percent = mine ? overview.overall_percent_complete : itemPercent"));
    assert!(expression.contains("Number.isFinite(value) && value >= 0 && value < 100"));
    assert!(expression.contains("partialProgress: partial(percent) && (itemPercent === undefined || partial(itemPercent))"));
    assert!(expression.contains("String(list?.remote_client_id) === '0'"));
    assert!(expression.find("OpenUninstallWizard([570], '0', true)").unwrap() > guard);
    assert_eq!(expression.matches("installs.OpenUninstallWizard(").count(), 1);
    assert!(!expression.contains("steam://"));
}
#[test]
fn uninstall_targets_only_the_confirmed_appid_without_steam_prompt() {
    let expression = uninstall_expression(570);
    assert!(expression.contains("OpenUninstallWizard([570], '0', true)"));
    // Only the AppID in the call and in the two event filters.
    assert_eq!(expression.matches("570").count(), 3);
    assert!(!expression.contains("steam://"));
    assert!(!expression.contains(", false)"));
}

#[test]
fn only_a_readable_queue_without_the_target_confirms_absence() {
    assert_eq!(check_snapshot(42, None), AbsenceCheck::Unreadable);
    for value in [json!(false), json!(null), json!([]), json!("failed")] {
        assert_eq!(check_snapshot(42, Some(&value)), AbsenceCheck::Unreadable);
    }
    assert_eq!(check_snapshot(42, Some(&json!({"42":null}))), AbsenceCheck::Listed);
    assert_eq!(check_snapshot(42, Some(&json!({"42":{"completed":true}}))), AbsenceCheck::Completed);
    assert_eq!(check_snapshot(42, Some(&json!({"99":{}}))), AbsenceCheck::Absent);
    assert_eq!(check_snapshot(42, Some(&json!({}))), AbsenceCheck::Absent);
}
#[test]
fn an_uncertain_cancellation_is_never_an_unsent_request() {
    assert_eq!(cancellation_outcome(&json!({"outcome": "unsupported"})), UninstallRequest::Unsupported);
    for value in [json!({"outcome": "lost"}), json!(false), json!(null), json!({}), json!({"outcome": "unknown"})] {
        assert_eq!(cancellation_outcome(&value), UninstallRequest::Lost);
    }
}

#[test]
fn uninstall_reply_is_read_strictly() {
    assert_eq!(uninstall_outcome(&json!({"outcome": "accepted"})), UninstallRequest::Accepted);
    assert_eq!(uninstall_outcome(&json!({"outcome": "lost"})), UninstallRequest::Lost);
    assert_eq!(uninstall_outcome(&json!({"outcome": "prompted"})), UninstallRequest::Prompted);
    assert_eq!(uninstall_outcome(&json!({"outcome": "failed", "reason": 7})), UninstallRequest::Failed(7));
    assert_eq!(uninstall_outcome(&json!({"outcome": "failed"})), UninstallRequest::Failed(0));
    for other in [json!({}), json!({"outcome": "ACCEPTED"}), json!(true), json!({"outcome": 1})] {
        assert_eq!(uninstall_outcome(&other), UninstallRequest::Unsupported);
    }
}
}
