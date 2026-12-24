//! Try the same Play action as Steam's desktop Library. The check is read-only
//! and the launch is sent once, on that same verified connection.
use super::{connect, evaluate_on, TransferSession, PAGE};
use crate::{model::Game, store::AppState};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SUPERSEDED: &str = "The Steam launch is no longer current";
const BUSY: &str = "Steam requires your confirmation";

fn expression(appid: u32, user: u32, budget: Duration, submit: bool) -> String {
    let expires = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() + budget.as_millis();
    format!(
        "(location.origin + location.pathname) === '{PAGE}' && document.title === 'SharedJSContext' && ({})({{appid:{appid}, user:{user}, expires:{expires}, submit:{submit}}})",
        include_str!("steam_play.js"),
    )
}

// The probe never starts a game. Once the second request leaves Aster a lost
// socket cannot establish whether the game started, so never send a second start.
fn outcome(submit: bool, status: Option<&str>) -> Result<bool, String> {
    match status {
        Some("busy") => Err(BUSY.into()),
        Some("late") => Ok(false),
        Some("changed") => Err(SUPERSEDED.into()),
        Some("unsupported" | "options" | "state" | "ineligible") if submit => Err(SUPERSEDED.into()),
        Some("ready") if !submit => Ok(true),
        Some("submitted") if submit => Ok(true),
        _ => Ok(submit),
    }
}

/// Called only on the blocking launch worker. Steam handles every user prompt.
pub(crate) fn from_library(state: &AppState, game: &Game, uri: &str, ticket: u64) -> Result<bool, String> {
    use crate::{launch_curtain, steam_access};
    let Some(appid) = crate::launch_arguments::steam_id(game, uri).filter(|id| *id != 0) else { return Ok(false); };
    let report = |event: &'static str| crate::log::info(&format!("Steam play steam:{appid}: {event}"));
    let fallback = |reason| {
        if !launch_curtain::launch_current(ticket) { return Err(SUPERSEDED.into()); }
        report(reason);
        Ok(false)
    };
    let standard = |reason| {
        match steam_access::verify(state) {
            // A Steam that is still starting, or that waits at its sign-in window, is given the game as before
            // 1.1.0 did: it starts it once ready, or shows its sign-in. A refusal here left the player with an
            // error in the seconds after Steam opened and with no Steam window to answer.
            Err(error) if error == steam_access::NOT_SIGNED_IN => report("steam-not-signed-in-yet"),
            other => other?,
        }
        fallback(reason)
    };
    if game.steam_license_revoked { return Err(steam_access::REVOKED.into()); }
    if !game.installed || game.is_app() || game.steam_family_copies > 0
        || game.id != format!("steam:{appid}") || game.source_id != appid.to_string()
        || game.steam_app_id != Some(appid) || !launch_curtain::accepts_steam_prompt(ticket) {
        return standard("standard");
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else { return standard("runtime-unavailable"); };
    let Ok(session) = TransferSession::current() else { return standard("client-unavailable"); };
    let current = || -> Result<(), String> {
        if !launch_curtain::launch_current(ticket) || !session.valid()
            || steam_access::verified_player(state)? != Some(session.user) {
            return Err(SUPERSEDED.into());
        }
        Ok(())
    };
    runtime.block_on(async {
        let probe = Duration::from_millis(450);
        let prepare = async {
            let mut socket = connect(session.owner).await?;
            let query = expression(appid, session.user, probe, false);
            let reply = evaluate_on(&mut socket, 1, &query).await?;
            Some((socket, reply))
        };
        let prepared = tokio::time::timeout(probe, prepare).await.ok().flatten();
        current().inspect_err(|_| report("session-changed"))?;
        let Some((mut socket, reply)) = prepared else {
            return fallback("preflight-unavailable");
        };
        let status = if reply.as_bool() == Some(false) { Some("changed") } else { reply["status"].as_str() };
        // Steam is already waiting on a question (an agreement left open in its window): the ordinary
        // route lets Steam show it, instead of refusing every start until someone closes that window.
        if status == Some("busy") { return fallback("busy"); }
        let declined = |why: Option<&str>| report(match why {
            Some("busy") => "busy",
            Some("changed") => "session-changed",
            _ => "no-longer-ready",
        });
        if !outcome(false, status).inspect_err(|_| declined(status))? || !launch_curtain::accepts_steam_prompt(ticket) {
            return fallback(match status {
                Some("options") => "options",
                Some("ineligible") => "ineligible",
                Some("state") => "not-ready",
                Some("ready") => "cover-ended",
                Some("late") => "preflight-expired",
                _ => "unsupported",
            });
        }
        // Separate permission to start from time allowed for a reply. Only a
        // positive "late" reply proves RunGame was never reached.
        let query = expression(appid, session.user, Duration::from_millis(300), true);
        let reply = tokio::time::timeout(Duration::from_millis(1200), evaluate_on(&mut socket, 2, &query)).await.ok().flatten();
        let status = reply.as_ref().and_then(|v| {
            if v.as_bool() == Some(false) { Some("changed") } else { v["status"].as_str() }
        });
        let sent = outcome(true, status).inspect_err(|_| declined(status))?;
        if !sent {
            current().inspect_err(|_| report("session-changed"))?;
            return fallback("expired-before-play");
        }
        if status == Some("submitted") {
            report("submitted");
        } else {
            report("unconfirmed");
            crate::log::info("Steam: no Library reply, not resubmitting");
        }
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_second_launch_after_an_uncertain_reply() {
        for reply in [None, Some("unknown"), Some("submitted")] {
            assert_eq!(outcome(true, reply), Ok(true));
        }
        assert_eq!(outcome(false, None), Ok(false));
        assert_eq!(outcome(true, Some("late")), Ok(false));
        assert_eq!(outcome(false, Some("ready")), Ok(true));
        for reply in ["unsupported", "state", "ineligible", "options"] {
            assert_eq!(outcome(false, Some(reply)), Ok(false));
            assert!(outcome(true, Some(reply)).is_err());
        }
        for submit in [true, false] {
            assert!(outcome(submit, Some("changed")).is_err());
            assert!(outcome(submit, Some("busy")).is_err());
        }
    }
}
