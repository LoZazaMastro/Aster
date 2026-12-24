//! Steam can promote a new wizard submission ahead of an active install.
//! Only submit the oldest request. Steam's own updates stay in its queue.
use super::*;
use crate::diagnostics::transfers::{self, Step};
use std::collections::VecDeque;
use std::num::NonZeroU32;
use std::sync::{Condvar, LazyLock};
use tokio::sync::oneshot;

static QUEUE: LazyLock<Mutex<Queue>> = LazyLock::new(Default::default);
pub(super) static CHANGED: Condvar = Condvar::new();
type Reply = oneshot::Sender<Result<(), String>>;

enum Stage {
    Waiting,
    Active,
    Paused(AppHandle),
    Resume(Reply, Option<Instant>),
    Resuming(Instant),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Request {
    player: NonZeroU32,
    serial: u64,
}

#[derive(Default)]
struct Queue {
    order: VecDeque<u32>,
    // A blocked head is itself waiting in line. An admitted head is not.
    numbered_head: bool,
    stages: BTreeMap<u32, Stage>,
    // Local to this process. A repeated request for the same game gets a new identity.
    serial: u64,
    tickets: BTreeMap<u32, Request>,
}

impl Queue {
    fn issue(&mut self, appid: u32, player: NonZeroU32) {
        self.serial = self.serial.wrapping_add(1);
        self.tickets.insert(appid, Request { player, serial: self.serial });
    }

    fn append(&mut self, appid: u32, stage: Stage) -> usize {
        self.stages.insert(appid, stage);
        self.order.push_back(appid);
        self.order.len() - 1
    }

    fn position(&self, index: usize) -> usize {
        index + usize::from(self.numbered_head)
    }

    fn remove(&mut self, appid: u32) {
        let head = self.head(appid);
        self.order.retain(|id| *id != appid);
        self.stages.remove(&appid);
        if head {
            // The successor stays withdrawable while Steam checks its slot.
            self.numbered_head = self.order.front().is_some_and(|id|
                matches!(self.stages.get(id), Some(Stage::Waiting | Stage::Resume(..))));
        }
    }

    fn refresh_positions(&self, app: &AppHandle) {
        for (index, id) in self.order.iter().enumerate() {
            if matches!(self.stages.get(id), Some(Stage::Waiting | Stage::Resume(..))) {
                install::set_position(app, &format!("{ID_PREFIX}{id}"), self.position(index));
            }
        }
    }

    fn set_head_waiting(&mut self, app: &AppHandle, waiting: bool) {
        if self.numbered_head == waiting { return; }
        self.numbered_head = waiting;
        if !waiting {
            if let Some(id) = self.order.front() {
                install::set_position(app, &format!("{ID_PREFIX}{id}"), 0);
            }
        }
        self.refresh_positions(app);
    }

    fn release(&mut self, app: &AppHandle, appid: u32) {
        self.remove(appid);
        self.refresh_positions(app);
        CHANGED.notify_all();
    }

    fn head(&self, appid: u32) -> bool {
        self.order.front() == Some(&appid)
    }

    fn waiting(&self, appid: u32) -> bool {
        matches!(self.stages.get(&appid), Some(Stage::Waiting))
    }

    fn take_resume(&mut self, appid: u32) -> Option<Reply> {
        if !matches!(self.stages.get(&appid), Some(Stage::Resume(..))) { return None; }
        let Stage::Resume(reply, _) = self.stages.remove(&appid)? else { return None; };
        Some(reply)
    }

    fn pause_resume(&mut self, app: &AppHandle, appid: u32, result: Result<(), String>) -> bool {
        let Some(reply) = self.take_resume(appid) else { return false; };
        self.release(app, appid);
        self.stages.insert(appid, Stage::Paused(app.clone()));
        let _ = reply.send(result);
        true
    }

    fn defer_wizard(&mut self, appid: u32) -> bool {
        if !self.head(appid) || !matches!(self.stages.get(&appid), Some(Stage::Active)) {
            return false;
        }
        self.stages.insert(appid, Stage::Waiting);
        true
    }
}

pub(super) fn waiting(appid: u32) -> bool {
    matches!(QUEUE.lock().unwrap().stages.get(&appid), Some(Stage::Waiting | Stage::Resume(..)))
}

pub(super) struct Withdrawal {
    appid: u32,
    request: Request,
    unsent: bool,
}

impl Queue {
    fn withdrawal(&self, appid: u32) -> Option<Withdrawal> {
        let unsent = match self.stages.get(&appid)? {
            Stage::Waiting => true,
            Stage::Resume(..) => false,
            _ => return None,
        };
        Some(Withdrawal { appid, request: *self.tickets.get(&appid)?, unsent })
    }

    fn matches_withdrawal(&self, expected: &Withdrawal) -> bool {
        self.withdrawal(expected.appid).is_some_and(|now| {
            now.unsent == expected.unsent && now.request == expected.request
        })
    }
}

pub(super) fn withdrawal(appid: u32) -> Option<Withdrawal> {
    QUEUE.lock().unwrap().withdrawal(appid)
}

impl Withdrawal {
    // Strings preserve the full serial in JavaScript and never expose the account.
    pub(super) fn reference(&self) -> String {
        self.request.serial.to_string()
    }

    pub(super) fn verify(&self, state: &AppState) -> Result<(), String> {
        crate::steam_access::verify_withdrawal(state, self.request.player, self.unsent)
    }

    pub(super) fn take(self, app: &AppHandle) -> bool {
        // The player check may have spanned a promotion or a new request
        // for the very same game. Only release the observed ticket.
        let mut q = QUEUE.lock().unwrap();
        if !q.matches_withdrawal(&self) { return false; }
        if !self.unsent { return q.pause_resume(app, self.appid, Ok(())); }
        q.release(app, self.appid);
        drop(q);
        let appid = self.appid;
        crate::log::info(&format!("Steam queue steam:{appid}: queue-withdrawn"));
        true
    }
}

pub(super) fn withdraw_resume(app: &AppHandle, appid: u32) -> bool {
    QUEUE.lock().unwrap().pause_resume(app, appid, Ok(()))
}

pub(super) fn withdraw(app: &AppHandle, appid: u32) -> bool {
    let mut q = QUEUE.lock().unwrap();
    if q.pause_resume(app, appid, Ok(())) { return true; }
    if !q.waiting(appid) { return false; }
    q.release(app, appid);
    true
}

pub(super) struct Ticket {
    app: AppHandle,
    appid: u32,
    // The local player verified at the time of the request, even on a cold start.
    player: NonZeroU32,
    queued_behind: bool,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut q = QUEUE.lock().unwrap();
        q.tickets.remove(&self.appid);
        if q.stages.contains_key(&self.appid) { q.release(&self.app, self.appid); }
    }
}

fn still_loading(since: &mut Option<Instant>, now: Instant) -> bool {
    now.saturating_duration_since(*since.get_or_insert(now)) < STEAM_START
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClientWait { Closed, SignIn, Unavailable, DifferentPlayer }

impl ClientWait {
    fn reason(self) -> Code {
        match self {
            Self::Closed => Code::SteamClientUnavailable,
            Self::SignIn => Code::SteamConfirmationRequired,
            Self::DifferentPlayer => Code::SteamAccountChanged,
            Self::Unavailable => Code::SteamControlUnavailable,
        }
    }

    fn expiry(self) -> &'static str {
        match self {
            Self::Closed => "queue-expired-closed",
            Self::SignIn => "queue-expired-login",
            Self::DifferentPlayer => "queue-player-changed",
            Self::Unavailable => "queue-expired-control",
        }
    }

    fn keep_queued(self, established: bool, since: &mut Option<Instant>, now: Instant) -> bool {
        if self == Self::DifferentPlayer { return false; }
        // Requests behind another install may become head only after Steam
        // has exited. Preserve their order until the same player reconnects.
        if established && self == Self::Closed {
            *since = None;
            return true;
        }
        still_loading(since, now)
    }
}

#[cfg(windows)]
fn client_slot(appid: u32, player: NonZeroU32, after: Option<Instant>, resuming: bool) -> Result<Option<(TransferSession, bool)>, ClientWait> {
    use crate::steam_update_client::{read_transfers, ReadFailure};
    let (session, transfers) = tauri::async_runtime::block_on(read_transfers(after)).map_err(|why| match why {
        ReadFailure::SigningIn => ClientWait::SignIn,
        ReadFailure::NoChannel if !steam_running(&mut System::new()) => ClientWait::Closed,
        ReadFailure::NoChannel | ReadFailure::Loading => ClientWait::Unavailable,
    })?;
    if !session.for_player(player.get()) { return Err(ClientWait::DifferentPlayer); }
    // Steam also lists future, inactive downloads. They need no slot.
    // Keep an explicit Update all batch in the order already sent to Steam.
    // A paused installation may still own Steam's first position. Updates
    // queued behind that exact title cannot start before the user resumes it.
    let paused_head = resuming && transfers.get(&appid).is_some_and(|item| item.paused_head);
    let busy = transfers.iter().any(|(&other, item)| other != appid && item.phase != "paused"
        && (item.position == 0 || !paused_head && install::updating(&format!("{ID_PREFIX}{other}"))));
    Ok((!busy).then_some((session, paused_head)))
}

#[cfg(not(windows))]
fn client_slot(_: u32, _: NonZeroU32, _: Option<Instant>, _: bool) -> Result<Option<(TransferSession, bool)>, ClientWait> { Ok(Some(((), false))) }

impl Ticket {
    #[cfg(windows)]
    pub(super) fn accepts(&self, session: TransferSession) -> bool {
        session.for_player(self.player.get())
    }

    pub(super) fn player_changed(&self) -> bool {
        crate::steam_local_stats::active_user().is_some_and(|id| id != 0 && id != self.player.get())
    }

    pub(super) fn enqueue(app: &AppHandle, appid: u32, id: &str, player: NonZeroU32) -> Self {
        let mut q = QUEUE.lock().unwrap();
        q.issue(appid, player);
        let ahead = q.append(appid, Stage::Waiting);
        install::queued(app, id, None, q.position(ahead));
        if ahead > 0 { transfers::step(id, Step::SteamQueue); }
        Self { app: app.clone(), appid, player, queued_behind: ahead > 0 }
    }

    fn verify(&self, id: &str) -> Result<(), Failure> {
        let state = self.app.state::<AppState>();
        crate::steam_access::verify(&state).map_err(typed)?;
        if Some(self.player.get()) != crate::steam_local_stats::active_user() {
            return Err(fail(Code::SteamAccountChanged));
        }
        let game = crate::find_game(&state, id).ok_or(fail(Code::SteamGameUnavailable))?;
        if game.steam_license_revoked { return Err(fail(Code::SteamLicenseRevoked)); }
        if game.installed || game.source != "steam" { return Err(fail(Code::SteamGameUnavailable)); }
        Ok(())
    }

    pub(super) fn submit(&self, job: &Transfer, id: &str, location: String) -> Result<Submission, Failure> {
        let mut unavailable = None;
        let mut established = self.queued_behind;
        let mut reported_closed = false;
        loop {
            let mut q = QUEUE.lock().unwrap();
            while q.waiting(self.appid) && !q.head(self.appid) && !job.detach_pending() {
                q = CHANGED.wait_timeout(q, TICK).unwrap().0;
            }
            if !q.waiting(self.appid) || job.detach_pending() { return Ok(Submission::Canceled); }
            drop(q);
            // No second update queue: let Steam finish previously accepted
            // transfers, including disk staging, before opening a new wizard.
            let _submit = SUBMIT.blocking_lock();
            // If the previous game finished while the player was elsewhere,
            // keep the next request cancellable until Aster can host its UI.
            let present = || {
                #[cfg(windows)]
                { crate::steam_update_client::can_present_install(&self.app) }
                #[cfg(not(windows))]
                { true }
            };
            // Never open a wizard on the strength of an earlier idle snapshot.
            let ready = present();
            let slot = if ready { client_slot(self.appid, self.player, Some(Instant::now()), false) } else { Ok(None) };
            let surface = ready && present();
            let slot = if surface { slot } else { Ok(None) };
            let mut q = QUEUE.lock().unwrap();
            if !q.waiting(self.appid) || job.detach_pending() { return Ok(Submission::Canceled); }
            let mut waiting = if !surface { Step::SteamSurface } else if slot.is_err() { Step::SteamClient } else { Step::SteamBusy };
            let slot = match slot {
                Ok(slot) => { established |= surface; unavailable = None; slot }
                Err(why) if why.keep_queued(established, &mut unavailable, Instant::now()) => {
                    if established && why == ClientWait::Closed && !reported_closed {
                        reported_closed = true;
                        crate::log::info(&format!("Steam queue {ID_PREFIX}{}: queue-waiting-closed", self.appid));
                    }
                    None
                }
                Err(why) => {
                    // Claim the decision before a concurrent withdrawal. Keep the slot
                    // until the caller has checked for a transfer started by Steam.
                    q.stages.insert(self.appid, Stage::Active);
                    q.set_head_waiting(&self.app, false);
                    drop(q);
                    drop(_submit);
                    crate::log::info(&format!("Steam queue {ID_PREFIX}{}: {}", self.appid, why.expiry()));
                    return Err(fail(why.reason()));
                }
            };
            if let Some((session, _)) = slot {
                q.stages.insert(self.appid, Stage::Active);
                q.set_head_waiting(&self.app, false);
                transfers::step(id, Step::SteamInstall);
                drop(q);
                self.verify(id)?;
                if steam::manifest_path(self.appid).is_some() { return Err(fail(Code::SteamBusy)); }
                match super::submit(&self.app, job, Some(location.clone()), session) {
                    Ok(Submission::Deferred) => {
                        waiting = Step::SteamDeferred;
                        q = QUEUE.lock().unwrap();
                        if !q.defer_wizard(self.appid) || job.detach_pending() { return Ok(Submission::Canceled); }
                    }
                    // This includes uncertain replies after a possible submission.
                    result => return result,
                }
            }
            drop(_submit);
            q.set_head_waiting(&self.app, true);
            for appid in &q.order {
                let queued_id = format!("{ID_PREFIX}{appid}");
                transfers::step(&queued_id, if *appid == self.appid { waiting } else { Step::SteamQueue });
            }
            drop(CHANGED.wait_timeout(q, TICK).unwrap());
        }
    }

    // Only a live pause releases the head. An unavailable client can also
    // produce a paused display state, which must not let another game start.
    pub(super) fn observe(&self, phase: Option<&str>) -> bool {
        let mut q = QUEUE.lock().unwrap();
        let id = self.appid;
        let head = q.head(id);
        match q.stages.get_mut(&id) {
            Some(Stage::Resume(_, missing)) => {
                if phase.is_none() {
                    if still_loading(missing, Instant::now()) { return false; }
                    q.pause_resume(&self.app, id, Err(text(Code::SteamControlUnavailable)));
                    return true;
                }
                if phase.is_some_and(|p| p != "paused") {
                    if let Some(Stage::Resume(reply, _)) = q.stages.insert(id, Stage::Active) {
                        if head { q.set_head_waiting(&self.app, false); }
                        let _ = reply.send(Ok(()));
                    }
                    return true;
                }
                if head {
                    drop(q);
                    self.resume_head();
                } else {
                    *missing = None;
                }
                false
            }
            Some(Stage::Resuming(at)) if matches!(phase, None | Some("paused")) && at.elapsed() < Duration::from_secs(4) => false,
            Some(Stage::Active | Stage::Resuming(_)) if phase == Some("paused") => {
                q.release(&self.app, id);
                q.stages.insert(id, Stage::Paused(self.app.clone()));
                true
            }
            Some(Stage::Resuming(_)) => {
                q.stages.insert(id, Stage::Active);
                true
            }
            _ => true,
        }
    }

    #[cfg(windows)]
    fn resume_head(&self) {
        let _submit = SUBMIT.blocking_lock();
        // The observer just read the paused row. Share that same observation
        // across the queue check. Steam rechecks the row at dispatch.
        let slot = client_slot(self.appid, self.player, None, true);
        let mut q = QUEUE.lock().unwrap();
        if !q.head(self.appid) { return; }
        let Some(Stage::Resume(_, missing)) = q.stages.get_mut(&self.appid) else { return };
        let (session, paused_head) = match slot {
            Ok(Some(session)) => session,
            Ok(None) => {
                *missing = None;
                q.set_head_waiting(&self.app, true);
                return;
            }
            Err(why) if why.keep_queued(false, missing, Instant::now()) => {
                q.set_head_waiting(&self.app, true);
                return;
            }
            Err(error) => {
                q.pause_resume(&self.app, self.appid, Err(text(error.reason())));
                return;
            }
        };
        let Some(reply) = q.take_resume(self.appid) else { return; };
        q.stages.insert(self.appid, Stage::Active);
        q.set_head_waiting(&self.app, false);
        drop(q);
        let result = (|| {
            let _control = fresh::control(self.appid)?;
            self.verify(&format!("{ID_PREFIX}{}", self.appid))?;
            tauri::async_runtime::block_on(crate::steam_update_client::continue_queued(self.appid, session, paused_head))
        })();
        if result.is_ok() {
            QUEUE.lock().unwrap().stages.insert(self.appid, Stage::Resuming(Instant::now()));
        }
        let _ = reply.send(result);
    }

    #[cfg(not(windows))]
    fn resume_head(&self) {}
}

#[cfg(windows)]
pub(super) fn resume(appid: u32, id: &str) -> Result<Option<oneshot::Receiver<Result<(), String>>>, String> {
    let mut q = QUEUE.lock().unwrap();
    let app = match q.stages.get(&appid) {
        Some(Stage::Paused(app)) => app.clone(),
        None => return Ok(None),
        _ => return Err(text(Code::SteamBusy)),
    };
    let (send, receive) = oneshot::channel();
    // A withdrawn resume can be requested again on the same paused ticket.
    let player = q.tickets.get(&appid).ok_or_else(|| text(Code::SteamBusy))?.player;
    q.issue(appid, player);
    let ahead = q.append(appid, Stage::Resume(send, None));
    install::queued(&app, id, None, q.position(ahead));
    Ok(Some(receive))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resume_withdrawal_cannot_consume_a_replacement_or_active_install() {
        let mut q = Queue::default();
        let (send, mut received) = oneshot::channel();
        q.append(42, Stage::Resume(send, None));
        let reply = q.take_resume(42).unwrap();
        q.remove(42);
        reply.send(Ok(())).unwrap();
        assert_eq!(received.try_recv().unwrap(), Ok(()));
        assert!(q.take_resume(42).is_none());
        for stage in [Stage::Waiting, Stage::Active, Stage::Resuming(Instant::now())] {
            q.append(42, stage);
            assert!(q.take_resume(42).is_none());
            assert!(q.head(42) && q.stages.contains_key(&42));
            q.remove(42);
        }
    }

    #[test]
    fn a_different_player_never_inherits_a_waiting_install_or_resume() {
        for established in [false, true] {
            let mut since = None;
            assert!(!ClientWait::DifferentPlayer.keep_queued(established, &mut since, Instant::now()));
            assert!(since.is_none());
        }
    }

    #[test]
    fn local_withdrawal_cannot_follow_a_promotion_or_replacement() {
        let mut q = Queue::default();
        let player = NonZeroU32::new(17).unwrap();
        q.append(42, Stage::Waiting);
        assert!(q.withdrawal(42).is_none());
        q.issue(42, player);
        let request = q.withdrawal(42).unwrap();
        assert!(q.matches_withdrawal(&request));
        q.stages.insert(42, Stage::Active);
        assert!(!q.matches_withdrawal(&request));
        let (reply, _rx) = oneshot::channel();
        q.stages.insert(42, Stage::Resume(reply, None));
        assert!(!q.matches_withdrawal(&request));
        q.stages.insert(42, Stage::Waiting);
        q.issue(42, player);
        assert_ne!(q.withdrawal(42).unwrap().reference(), request.reference());
        assert!(!q.matches_withdrawal(&request));
    }

    #[test]
    fn each_queue_confirmation_refers_to_one_request_across_retries() {
        let mut q = Queue::default();
        let player = NonZeroU32::new(17).unwrap();
        q.issue(42, player);
        q.append(42, Stage::Waiting);
        let original = q.withdrawal(42).unwrap();
        assert_eq!(original.reference(), q.withdrawal(42).unwrap().reference());
        q.remove(42);
        q.issue(42, player);
        q.append(42, Stage::Waiting);
        assert_ne!(original.reference(), q.withdrawal(42).unwrap().reference());
        assert!(!q.matches_withdrawal(&original));
    }

    #[test]
    fn closing_steam_preserves_only_an_established_queue() {
        let start = Instant::now();
        for (status, established, retained) in [
            (ClientWait::Closed, false, false), (ClientWait::Closed, true, true),
            (ClientWait::SignIn, true, false), (ClientWait::Unavailable, true, false),
        ] {
            let mut since = None;
            assert!(status.keep_queued(established, &mut since, start));
            let later = start + STEAM_START * 3;
            assert_eq!(status.keep_queued(established, &mut since, later), retained);
            if retained {
                assert!(since.is_none());
                assert!(ClientWait::SignIn.keep_queued(true, &mut since, later));
                assert!(!ClientWait::SignIn.keep_queued(true, &mut since, later + STEAM_START));
            }
        }
    }

    #[test]
    fn unconfirmed_queue_wait_is_bounded_even_across_retries() {
        let start = Instant::now();
        let mut since = None;
        assert!(still_loading(&mut since, start));
        assert!(still_loading(&mut since, start + Duration::from_secs(90)));
        assert!(!still_loading(&mut since, start + STEAM_START));
        since = None;
        assert!(still_loading(&mut since, start + STEAM_START));
    }
    #[test]
    fn client_wait_distinguishes_expiry_and_an_established_queue() {
        let start = Instant::now();
        for (error, event) in [
            (ClientWait::Closed, "queue-expired-closed"),
            (ClientWait::SignIn, "queue-expired-login"),
            (ClientWait::Unavailable, "queue-expired-control"),
            (ClientWait::DifferentPlayer, "queue-player-changed"),
        ] {
            let mut since = None;
            assert_eq!(error.keep_queued(false, &mut since, start), error != ClientWait::DifferentPlayer);
            assert!(!error.keep_queued(false, &mut since, start + STEAM_START));
            assert_eq!(error.expiry(), event);
            assert_eq!(error.keep_queued(true, &mut since, start + STEAM_START), error == ClientWait::Closed);
        }
    }

    #[test]
    fn deferred_wizard_keeps_order_and_never_resurrects_a_withdrawn_request() {
        let mut q = Queue::default();
        q.append(42, Stage::Active);
        q.append(21, Stage::Waiting);
        assert!(!q.defer_wizard(21));
        assert!(q.defer_wizard(42));
        assert!(q.head(42) && q.waiting(42) && q.waiting(21));
        assert_eq!(q.order.iter().copied().collect::<Vec<_>>(), vec![42, 21]);
        q.remove(42);
        assert!(!q.defer_wizard(42));
        assert!(q.head(21) && !q.waiting(42));
        q.stages.insert(21, Stage::Resuming(Instant::now()));
        assert!(!q.defer_wizard(21));
    }

    #[test]
    fn blocked_head_counts_once_until_admission_or_withdrawal() {
        let mut q = Queue::default();
        q.append(42, Stage::Waiting);
        q.numbered_head = true;
        let second = q.append(21, Stage::Waiting);
        assert_eq!((q.position(0), q.position(second)), (1, 2));
        let third = q.append(12, Stage::Resume(oneshot::channel().0, None));
        assert_eq!(q.position(third), 3);
        q.remove(21);
        assert_eq!((q.position(0), q.position(1)), (1, 2));
        q.remove(42);
        assert!(q.head(12));
        assert_eq!(q.position(0), 1);
        q.remove(12);
        assert!(!q.numbered_head);
    }

    #[test]
    fn waiting_successor_keeps_first_place_until_steam_accepts_it() {
        let mut q = Queue::default();
        q.append(42, Stage::Active);
        q.append(21, Stage::Waiting);
        q.append(12, Stage::Waiting);
        assert_eq!((q.position(1), q.position(2)), (1, 2));
        q.remove(42);
        assert_eq!((q.position(0), q.position(1)), (1, 2));
        q.stages.insert(21, Stage::Active);
        q.numbered_head = false;
        assert_eq!((q.position(0), q.position(1)), (0, 1));
    }

    #[test]
    fn install_keeps_first_place_through_the_disk_phase() {
        let mut q = Queue::default();
        assert_eq!(q.append(31, Stage::Waiting), 0);
        assert_eq!(q.append(10, Stage::Waiting), 1);
        q.stages.insert(31, Stage::Active);
        assert!(q.head(31) && !q.waiting(31));
        assert!(q.waiting(10) && !q.head(10));
        q.remove(31);
        assert!(q.head(10));
    }
    #[test]
    fn withdrawal_and_resume_do_not_preempt_or_duplicate() {
        let mut q = Queue::default();
        q.append(42, Stage::Active);
        q.append(21, Stage::Waiting);
        q.append(12, Stage::Waiting);
        q.remove(21);
        assert!(q.head(42) && !q.waiting(21));
        q.remove(42);
        assert_eq!(q.append(42, Stage::Resume(oneshot::channel().0, None)), 1);
        assert_eq!(q.order, VecDeque::from([12,42]));
        assert!(!q.waiting(42));
    }
}
