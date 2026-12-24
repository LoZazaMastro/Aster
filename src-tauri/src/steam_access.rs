//! Keep the linked library separate from the Steam session on this PC.
use crate::store::AppState;

pub(crate) const REVOKED: &str = "This game is no longer shared with your account";
const MISMATCH: &str = "Steam is signed in to a different account";
/// Steam is running with nobody signed in yet: still starting, or waiting at its sign-in window.
pub(crate) const NOT_SIGNED_IN: &str = "Steam requires your confirmation";
const BASE: u64 = 76561197960265728;

fn same_account(linked: Option<u64>, active: Option<u32>) -> bool {
    match (linked, active) {
        (Some(expected), Some(id)) => id > 0 && expected == BASE + u64::from(id),
        (Some(_), None) => false,
        (None, _) => true,
    }
}

pub(crate) fn verify(state: &AppState) -> Result<(), String> {
    verified_player(state).map(|_| ())
}

pub(crate) fn verified_player(state: &AppState) -> Result<Option<u32>, String> {
    let (signed_in, linked) = crate::accounts::steam_identity(&state.user.lock().unwrap().accounts);
    let mut active = crate::steam_local_stats::active_user();
    if active.unwrap_or_default() == 0 {
        if crate::steam_install::steam_running(&mut sysinfo::System::new()) {
            return Err(NOT_SIGNED_IN.into());
        }
        // Cold start: consult the remembered local profile only when no client is running.
        active = crate::library::steam::current_user().and_then(|(id, _)| id.checked_sub(BASE)?.try_into().ok());
    }
    if signed_in && (linked.is_none() || !same_account(linked, active)) { return Err(MISMATCH.into()); }
    Ok(active.filter(|id| *id != 0))
}

// Limited to withdrawing a request that has not been dispatched. An
// existing transfer or a queued resume still requires the live check.
pub(crate) fn verify_withdrawal(state: &AppState, player: std::num::NonZeroU32, unsent: bool) -> Result<(), String> {
    if unsent && crate::steam_local_stats::active_user().unwrap_or_default() == 0 {
        let (signed_in, linked) = crate::accounts::steam_identity(&state.user.lock().unwrap().accounts);
        if signed_in {
            return if same_account(linked, Some(player.get())) && linked.is_some() {
                Ok(())
            } else {
                Err(MISMATCH.into())
            };
        }
    }
    match verified_player(state)? {
        Some(id) if id == player.get() => Ok(()),
        Some(_) => Err(MISMATCH.into()),
        None => Err("Steam requires your confirmation".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compares_local_signed_in_player_instead_of_family_owner() {
        assert!(same_account(Some(BASE + 12), Some(12)));
        assert!(!same_account(Some(BASE + 12), Some(13)));
        assert!(!same_account(Some(BASE + 12), Some(0)));
        assert!(!same_account(Some(BASE + 12), None));
        assert!(same_account(None, Some(12)));
    }
}
