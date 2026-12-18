//! Andrea, 11 Dec: in title order the sagas were wrong — BioShock 2, Infinite, then BioShock; Watch Dogs: Legion before
//! Watch_Dogs; the LEGO games starting with «The» apart; Vampire Crawlers before Vampire Survivors; Lightning Returns
//! outside Final Fantasy XIII; Sonic all over the place. The library has no release date for most games, and the stores
//! give the date of a remaster or a PC port, not the first one. «Aster è una macchina da guerra, basta sfruttarla»:
//! IGDB, which Aster already asks through Playnite's public service for game details, knows each game's collections
//! («Sonic the Hedgehog», «Sonic Adventure», «Final Fantasy XIII», «Vampire Survivors») and its first release date.
//!
//! Each title is asked once, in the background, one after the other with a pause, with the same strict title match
//! the details use (an uncertain match is no match), without «Remastered» and similar words so a remaster takes the
//! original's place. Answers are kept in `Data\game-series.json`; a title IGDB doesn't know is asked again after a month.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter};

const GAP: Duration = Duration::from_millis(400);
const ASK_AGAIN_EMPTY: i64 = 30 * 86_400;
const ASK_AGAIN_FOUND: i64 = 180 * 86_400;
/// Network failures in a row after which the pass stops until the next one.
const FAILURES: usize = 5;

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Series {
    /// IGDB's collections the game is in, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collections: Vec<String>,
    /// First release, "YYYY-MM-DD".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released: Option<String>,
    /// When IGDB was asked (unix seconds).
    #[serde(default)]
    pub checked: i64,
}

static KNOWN: Mutex<Option<HashMap<String, Series>>> = Mutex::new(None);
static RUNNING: AtomicBool = AtomicBool::new(false);

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn file() -> std::path::PathBuf {
    crate::paths::get().data().join("game-series.json")
}

/// The words a title is asked and kept by: lower case, no symbols, no store or edition suffix.
pub fn key(title: &str) -> String {
    crate::art_match::detail_search_title(title)
}

fn with_known<T>(work: impl FnOnce(&mut HashMap<String, Series>) -> T) -> T {
    let mut guard = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let known = guard.get_or_insert_with(|| std::fs::read(file()).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default());
    work(known)
}

fn save() {
    let text = with_known(|known| serde_json::to_vec(known).ok());
    if let Some(text) = text {
        let path = file();
        let temp = path.with_extension("json.tmp");
        if std::fs::write(&temp, text).is_ok() {
            let _ = std::fs::rename(&temp, &path);
        }
    }
}

fn stale(series: &Series, at: i64) -> bool {
    let wait = if series.collections.is_empty() && series.released.is_none() { ASK_AGAIN_EMPTY } else { ASK_AGAIN_FOUND };
    at - series.checked > wait
}

/// What IGDB's game page says: its collections and first release.
pub fn parse(row: &Value) -> Series {
    let mut collections = Vec::new();
    for field in ["collections_expanded", "collection_expanded"] {
        let list = match row.get(field) {
            Some(Value::Array(items)) => items.iter().collect::<Vec<_>>(),
            Some(item @ Value::Object(_)) => vec![item],
            _ => Vec::new(),
        };
        for item in list {
            if let Some(name) = item.get("name").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty()) {
                if !collections.iter().any(|known: &String| known.eq_ignore_ascii_case(name)) {
                    collections.push(name.to_owned());
                }
            }
        }
    }
    let released = row.get("first_release_date").and_then(Value::as_i64).filter(|at| *at > 0).map(day);
    Series { collections, released, checked: now() }
}

/// Unix seconds → "YYYY-MM-DD" (UTC).
fn day(at: i64) -> String {
    let days = at.div_euclid(86_400);
    // Civil from days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// None when IGDB could not be asked (asked again next time); an empty answer when it doesn't know the game.
async fn lookup(http: &reqwest::Client, title: &str) -> Option<Series> {
    let wanted = key(title);
    if wanted.is_empty() {
        return Some(Series { checked: now(), ..Series::default() });
    }
    let hits = crate::metadata_sources::search("igdb", &wanted, "en").await.ok()?;
    let Some(hit) = crate::metadata_sources::igdb_match(&hits, &wanted) else {
        return Some(Series { checked: now(), ..Series::default() });
    };
    let rows = crate::artwork_providers::igdb_playnite(http, "", Some(&hit.key)).await.ok()?;
    Some(rows.first().map(parse).unwrap_or(Series { checked: now(), ..Series::default() }))
}

async fn fill(app: AppHandle, titles: Vec<String>) {
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let http = crate::art::client();
    let (mut found, mut failures) = (0usize, 0usize);
    for title in &titles {
        let wanted = key(title);
        if with_known(|known| known.get(&wanted).is_some_and(|series| !stale(series, now()))) {
            continue;
        }
        match lookup(&http, title).await {
            Some(series) => {
                failures = 0;
                found += 1;
                with_known(|known| known.insert(wanted, series));
                if found % 15 == 0 {
                    save();
                    let _ = app.emit("game-series", ());
                }
            }
            None => {
                failures += 1;
                if failures >= FAILURES {
                    crate::log::warn("game series: IGDB is not answering, the rest is asked next time");
                    break;
                }
            }
        }
        tokio::time::sleep(GAP).await;
    }
    if found > 0 {
        save();
        crate::log::info(&format!("game series: {found} games looked up on IGDB"));
        let _ = app.emit("game-series", ());
    }
    RUNNING.store(false, Ordering::Release);
}

/// The collections and first release known for these titles, by title; the ones not known yet are looked up in the
/// background, and a `game-series` event says when there is more.
#[tauri::command]
pub async fn game_series(app: AppHandle, titles: Vec<String>) -> HashMap<String, Series> {
    let at = now();
    let mut answer = HashMap::new();
    let mut missing = Vec::new();
    with_known(|known| {
        for title in titles.iter().take(5000) {
            match known.get(&key(title)) {
                Some(series) => {
                    if stale(series, at) { missing.push(title.clone()); }
                    answer.insert(title.clone(), series.clone());
                }
                None => missing.push(title.clone()),
            }
        }
    });
    if !missing.is_empty() && !RUNNING.load(Ordering::Acquire) {
        tauri::async_runtime::spawn(fill(app, missing));
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_collections_and_the_first_release() {
        let row = serde_json::json!({
            "first_release_date": 1_502_064_000,
            "collections_expanded": [{ "name": "Sonic the Hedgehog" }, { "name": "Sonic Adventure" }, { "name": "sonic adventure" }],
        });
        let series = parse(&row);
        assert_eq!(series.collections, vec!["Sonic the Hedgehog", "Sonic Adventure"]);
        assert_eq!(series.released.as_deref(), Some("2017-08-07"));
        let single = parse(&serde_json::json!({ "collections_expanded": { "name": "Hellblade" } }));
        assert_eq!(single.collections, vec!["Hellblade"]);
        assert_eq!(single.released, None);
    }

    #[test]
    fn a_remaster_is_asked_as_its_original() {
        assert_eq!(key("BioShock Remastered"), "bioshock");
        assert_eq!(key("BioShock 2 Remastered"), "bioshock 2");
        assert_eq!(key("FINAL FANTASY XV WINDOWS EDITION"), "final fantasy xv");
        assert_eq!(day(0), "1970-01-01");
        assert_eq!(day(1_384_992_000), "2013-11-21");
    }
}
