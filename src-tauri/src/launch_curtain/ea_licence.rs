//! An EA game that asks for the account although the player owns it or has it through a subscription.
//!
//! The EA app keeps one licence file per game and starts the game when that file is there. The game can
//! still refuse it (an old one): it then drops the file and opens EA's own activation window, and
//! the EA app writes a fresh licence some seconds later, when the game is already stuck on that window. A second
//! start works. The Saboteur, 23 Dec: started 16:21:58, licence missing at 16:22:06, new one at 16:22:08.
//!
//! Here the page of such a game waits behind the launch screen for a moment. A licence written after the
//! game's process began means the EA app has renewed it: the game is started again, once. Without
//! one the page is shown, as before. No licence is read, written or removed by Aster.
//!
//! The old licence can still be there when the page is shown: the watch goes on, and a licence that disappears
//! then takes the page back behind the launch screen until the new one is written.
use super::live_process_creation;
use crate::model::{Game, Launch};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long a page waits while the licence is still the one the game was started with.
const LOOK: Duration = Duration::from_secs(3);
/// How long it waits once the licence is gone: the EA app is asking for another.
const RENEWAL: Duration = Duration::from_secs(30);
/// The EA app and Steam close the first session before they accept another start.
const SETTLE: Duration = Duration::from_millis(2500);
/// Between 1601, where Windows counts a process's birth from, and 1970.
const EPOCH: u64 = 11_644_473_600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Licence { Missing, Old, Renewed }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step { Show, Hold, Restart }

fn step(licence: Licence, waited: Duration) -> Step {
    match licence {
        Licence::Renewed => Step::Restart,
        Licence::Missing if waited < RENEWAL => Step::Hold,
        Licence::Old if waited < LOOK => Step::Hold,
        _ => Step::Show,
    }
}

/// The same once a page was shown with the old licence in place. Only a licence seen to disappear counts: one
/// merely written again says nothing of a page the player may be using.
fn step_after_show(licence: Licence, dropped: bool, waited: Duration) -> Step {
    match licence {
        Licence::Renewed if dropped => Step::Restart,
        Licence::Missing if waited < RENEWAL => Step::Hold,
        _ => Step::Show,
    }
}

fn windows_time(at: SystemTime) -> Option<u64> {
    let since = at.duration_since(UNIX_EPOCH).ok()?;
    Some((since.as_secs() + EPOCH) * 10_000_000 + u64::from(since.subsec_nanos() / 100))
}

/// The newest licence of the game against the birth of the process that shows the page.
fn licence_of(written: impl Iterator<Item = u64>, birth: u64) -> Licence {
    match written.max() {
        None => Licence::Missing,
        Some(at) if at > birth => Licence::Renewed,
        Some(_) => Licence::Old,
    }
}

struct Page { pid: u32, birth: u64, since: Instant }

pub(super) struct Watch {
    dir: String,
    files: Vec<PathBuf>,
    page: Option<Page>,
    /// The first process was ended at this time and the game is to be started again.
    ended: Option<Instant>,
    /// A page was shown while the old licence was still there.
    shown: bool,
    /// The licence was seen missing while this page was up.
    dropped: bool,
    done: bool,
}

pub(super) enum Look { Show, Hold, StartAgain }

impl Watch {
    /// None for a game without EA's installer data, or one the EA app doesn't start.
    pub(super) fn new(game: &Game) -> Option<Self> {
        let root = game.install_dir.as_deref()?;
        if !matches!(game.launch, Launch::Uri { .. }) { return None; }
        let folder = PathBuf::from(std::env::var_os("ProgramData")?).join("Electronic Arts").join("EA Services").join("License");
        let files: Vec<_> = crate::ea_offers::content_ids(root.as_ref()).into_iter().map(|id| folder.join(format!("{id}.dlf"))).collect();
        (!files.is_empty()).then(|| Self { dir: crate::launcher::normalize_dir(root), files, page: None, ended: None, shown: false, dropped: false, done: false })
    }

    /// `page` is the window about to be shown to the player.
    pub(super) fn look(&mut self, id: &str, page: Option<(u32, u64)>, now: Instant) -> Look {
        if let Some(ended) = self.ended {
            let gone = self.page.as_ref().is_none_or(|page| live_process_creation(page.pid) != Some(page.birth));
            if !gone || now.saturating_duration_since(ended) < SETTLE { return Look::Hold; }
            self.ended = None;
            return Look::StartAgain;
        }
        if self.done { return Look::Show; }
        if let Some((pid, birth)) = page.filter(|&(pid, birth)| self.page.as_ref().is_none_or(|held| (held.pid, held.birth) != (pid, birth))) {
            // Only the game's own process: never the EA app or its setup steps.
            let own = crate::launcher::exe_of(pid).is_some_and(|image| {
                let image = crate::launcher::normalize_path(&image);
                image.starts_with(self.dir.as_str()) && !image.contains("__installer")
            });
            if !own { return Look::Show; }
            self.page = Some(Page { pid, birth, since: now });
            self.dropped = false;
        }
        let Some(held) = self.page.as_ref() else { return Look::Show };
        if live_process_creation(held.pid) != Some(held.birth) { self.page = None; return Look::Show; }
        let written = self.files.iter().filter_map(|file| std::fs::metadata(file).ok())
            .filter(|data| data.len() > 0).filter_map(|data| data.modified().ok()).filter_map(windows_time);
        let licence = licence_of(written, held.birth);
        let waited = now.saturating_duration_since(held.since);
        self.dropped |= licence == Licence::Missing;
        let next = if self.shown { step_after_show(licence, self.dropped, waited) } else { step(licence, waited) };
        match next {
            Step::Hold => Look::Hold,
            Step::Show if self.shown && licence != Licence::Missing => {
                self.done = waited >= RENEWAL;
                Look::Show
            }
            Step::Show => {
                self.shown = true;
                self.done = licence == Licence::Missing;
                crate::log::info(&format!("launch {id}: EA window shown, licence {}", if licence == Licence::Old { "unchanged" } else { "not renewed in time" }));
                Look::Show
            }
            Step::Restart => {
                self.done = true;
                if let Err(reason) = crate::launcher::terminate(&sysinfo::System::new(), held.pid) {
                    crate::log::warn(&format!("launch {id}: EA licence renewed, but the first start could not be ended ({reason})"));
                    return Look::Show;
                }
                crate::log::info(&format!("launch {id}: EA licence renewed after the start, starting the game again"));
                self.ended = Some(now);
                Look::Hold
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_licence_newer_than_the_game_starts_it_again() {
        assert_eq!(licence_of([].into_iter(), 100), Licence::Missing);
        assert_eq!(licence_of([40, 90].into_iter(), 100), Licence::Old);
        assert_eq!(licence_of([40, 101].into_iter(), 100), Licence::Renewed);
        let s = Duration::from_secs;
        assert_eq!(step(Licence::Renewed, s(0)), Step::Restart);
        assert_eq!(step(Licence::Missing, s(10)), Step::Hold);
        assert_eq!(step(Licence::Missing, s(30)), Step::Show);
        assert_eq!(step(Licence::Old, s(1)), Step::Hold);
        assert_eq!(step(Licence::Old, s(3)), Step::Show);
    }

    #[test]
    fn a_shown_page_goes_back_only_when_its_licence_disappears() {
        let s = Duration::from_secs;
        assert_eq!(step_after_show(Licence::Old, false, s(5)), Step::Show);
        assert_eq!(step_after_show(Licence::Renewed, false, s(5)), Step::Show);
        assert_eq!(step_after_show(Licence::Missing, true, s(8)), Step::Hold);
        assert_eq!(step_after_show(Licence::Renewed, true, s(10)), Step::Restart);
        assert_eq!(step_after_show(Licence::Missing, true, s(30)), Step::Show);
    }

    #[test]
    fn file_times_and_process_births_share_one_clock() {
        assert_eq!(windows_time(UNIX_EPOCH), Some(116_444_736_000_000_000));
        assert_eq!(windows_time(UNIX_EPOCH + Duration::from_millis(1)), Some(116_444_736_000_010_000));
    }
}
