//! Summarize only finalized sessions. A launcher process can exit several
//! times during one game, and a pending relaunch can supersede an exit.
use super::{DiagnosticEvent, Stage};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Summary {
    store: &'static str,
    catalog_id: u64,
    sessions: u32,
    surface_confirmed: u32,
    closed_by_aster: u32,
    nonzero_exits: u32,
    unknown_exits: u32,
    longest_seconds: u64,
    last_unix_seconds: u64,
    last_elapsed_seconds: u64,
    last_exit_code: Option<u32>,
}

pub(super) fn summarize(events: impl IntoIterator<Item = DiagnosticEvent>) -> Vec<Summary> {
    let mut groups = BTreeMap::new();
    for event in events {
        let Stage::SessionEnd {
            store: Some(store), catalog_id: Some(catalog_id), elapsed_seconds: Some(seconds),
            closed_by_aster, surface_confirmed, exit_code, ..
        } = event.stage else { continue };
        let row = groups.entry((store, catalog_id)).or_insert_with(|| Summary {
            store, catalog_id, ..Default::default()
        });
        row.sessions += 1;
        row.closed_by_aster += u32::from(closed_by_aster);
        row.surface_confirmed += u32::from(surface_confirmed == Some(true));
        // A nonzero exit is evidence, not proof of a crash.
        row.nonzero_exits += u32::from(exit_code.is_some_and(|code| code != 0));
        row.unknown_exits += u32::from(exit_code.is_none());
        row.longest_seconds = row.longest_seconds.max(seconds);
        row.last_unix_seconds = event.unix_seconds;
        row.last_elapsed_seconds = seconds;
        row.last_exit_code = exit_code;
    }
    let mut rows: Vec<_> = groups.into_values().collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.last_unix_seconds));
    rows.truncate(40);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::recognize_line;

    #[test]
    fn only_confirmed_ends_count_even_if_the_launcher_was_replaced() {
        let lines = [
            "1 INFO  game process exited steam:356190 pid=123 surface_confirmed=true exit_code=3221225477",
            "2 INFO  session ending steam:356190: process_exit=true missed_polls=0 closed_by_aster=false",
            "3 INFO  session ended steam:356190: process_exit=true missed_polls=0 closed_by_aster=false elapsed_s=211 surface_confirmed=true exit_code=3221225477",
            "4 INFO  session ended steam:356190: process_exit=false missed_polls=1 closed_by_aster=true elapsed_s=10 surface_confirmed=unknown exit_code=unknown",
            "5 INFO  session ended gog:356190: process_exit=true missed_polls=0 closed_by_aster=false elapsed_s=5 surface_confirmed=false exit_code=0",
            "6 INFO  session ended app:private: process_exit=true missed_polls=0 closed_by_aster=false elapsed_s=10 surface_confirmed=true exit_code=0",
        ];
        let rows = summarize(lines.into_iter().map(|line| recognize_line(line).unwrap()));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].store, "gog");
        let s = &rows[1];
        assert_eq!((s.sessions, s.surface_confirmed, s.closed_by_aster), (2, 1, 1));
        assert_eq!((s.nonzero_exits, s.unknown_exits), (1, 1));
        assert_eq!((s.last_exit_code, s.longest_seconds, s.last_elapsed_seconds), (None, 211, 10));
        for suffix in [" stray", "123", " nope=1"] {
            assert!(recognize_line(&format!("{}{suffix}", lines[2])).is_none());
        }
    }
}
