//! Games whose install folder is moving to another drive or library. While a move runs the
//! store's own records can say anything for a moment: the old folder already gone, both folders
//! present, or no record at all between two writes. Every library scan keeps the entry it had for
//! these games instead, so the library never shows a second copy, a game "not installed" halfway
//! through, or a "new game" once it lands. The move refreshes the library once when it's over.
use std::collections::BTreeSet;
use std::sync::Mutex;

use crate::model::Game;

static MOVING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn moving() -> std::sync::MutexGuard<'static, BTreeSet<String>> {
    MOVING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Held for the whole move; the game goes back to ordinary scans when it's dropped.
pub(crate) struct Moving(String);

impl Moving {
    /// None when this game is already moving.
    pub(crate) fn start(id: &str) -> Option<Self> {
        moving().insert(id.to_owned()).then(|| Self(id.to_owned()))
    }
}

impl Drop for Moving {
    fn drop(&mut self) {
        moving().remove(&self.0);
    }
}

pub(crate) fn is_moving(id: &str) -> bool {
    moving().contains(id)
}

/// In a fresh scan, puts back what `previous` had for each moving game: one entry, as it was.
/// `stores`: the stores the scan covers, None for all of them.
pub(crate) fn hold(previous: &[Game], fresh: &mut Vec<Game>, stores: Option<&[&str]>) {
    let ids = moving().clone();
    hold_ids(&ids, previous, fresh, stores);
}

fn hold_ids(ids: &BTreeSet<String>, previous: &[Game], fresh: &mut Vec<Game>, stores: Option<&[&str]>) {
    if ids.is_empty() { return; }
    fresh.retain(|game| !ids.contains(&game.id));
    for game in previous.iter().filter(|game| ids.contains(&game.id)) {
        if stores.is_some_and(|stores| !stores.contains(&game.source.as_str())) { continue; }
        if !fresh.iter().any(|other| other.id == game.id) { fresh.push(game.clone()); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Launch;

    fn game(source: &str, id: &str, dir: Option<&str>) -> Game {
        let mut game = Game::new(source, id, id,Launch::Uri { uri: String::new() });
        game.installed = dir.is_some();
        game.install_dir = dir.map(String::from);
        game
    }

    #[test]
    fn a_moving_game_keeps_one_entry_as_it_was() {
        let ids = BTreeSet::from(["steam:10".to_owned()]);
        let previous = vec![game("steam", "10", Some(r"C:\Games\A")), game("steam", "20", Some(r"C:\Games\B"))];
        // Mid-move the store lists the game twice (old and new folder), then not at all.
        let mut both = vec![game("steam", "10", Some(r"C:\Games\A")), game("steam", "10", Some(r"D:\Games\A")), game("steam", "20", Some(r"C:\Games\B"))];
        hold_ids(&ids, &previous, &mut both, None);
        let tens: Vec<_> = both.iter().filter(|g| g.id == "steam:10").collect();
        assert_eq!(tens.len(), 1);
        assert_eq!(tens[0].install_dir.as_deref(), Some(r"C:\Games\A"));
        let mut gone = vec![game("steam", "20", Some(r"C:\Games\B"))];
        hold_ids(&ids, &previous, &mut gone, None);
        assert!(gone.iter().any(|g| g.id == "steam:10" && g.installed), "never shown as uninstalled mid-move");
        let mut uninstalled = vec![game("steam", "10", None)];
        hold_ids(&ids, &previous, &mut uninstalled, None);
        assert!(uninstalled[0].installed);
    }

    #[test]
    fn other_games_and_other_stores_are_left_alone() {
        let ids = BTreeSet::from(["epic:x".to_owned()]);
        let previous = vec![game("epic", "x", Some(r"C:\E\x")), game("steam", "1", Some(r"C:\S\1"))];
        let mut steam_only = vec![game("steam", "1", Some(r"D:\S\1"))];
        hold_ids(&ids, &previous, &mut steam_only, Some(&["steam"]));
        assert_eq!(steam_only.len(), 1, "a Steam rescan never brings back an Epic entry");
        assert_eq!(steam_only[0].install_dir.as_deref(), Some(r"D:\S\1"));
        let mut nothing_moving = vec![game("epic", "x", None)];
        hold_ids(&BTreeSet::new(), &previous, &mut nothing_moving, None);
        assert!(!nothing_moving[0].installed);
    }

    #[test]
    fn a_game_moves_once_at_a_time() {
        let first = Moving::start("gog:test-moving").unwrap();
        assert!(is_moving("gog:test-moving"));
        assert!(Moving::start("gog:test-moving").is_none());
        drop(first);
        assert!(!is_moving("gog:test-moving"));
    }
}
