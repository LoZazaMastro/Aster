//! Andrea, 23 Dec: «una volta che è stato utilizzato un artwork, quello precedente deve essere rimosso… e
//! dovresti anche pensare a chi sta aggiornando e fare ordine». For a game of the library Aster keeps one
//! picture of each kind (launch window, background, logo, vertical cover, square cover) and nothing else.
//!
//! Measured on his PC: `Data\art\cover-cache` held 11 685 files, 5 050 of them named by nothing any more
//! (pictures a newer one replaced, and the names of an older version); `Cache\remote-art` 1 482 web
//! pictures, 756 no longer chosen by any game; `Cache\art-thumbs` 9 172 scaled copies, never removed until
//! the folder reached 1.5 GB.
//!
//! A pass, a few minutes after the start and then a few times a day, removes:
//! - downloaded covers that neither the library nor the player's choices name;
//! - web pictures no game names and nothing has shown for three days;
//! - scaled copies nothing has asked for in two weeks.
//! A picture the player replaces loses its web copy and its scaled copies at once (replaced_media.rs).
//! Nothing outside Aster's own folders is touched, and nothing while the library is not loaded.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::store::{AppState, UserData};

const FIRST: Duration = Duration::from_secs(10 * 60);
const EVERY: Duration = Duration::from_secs(6 * 3600);
/// A cover just downloaded is written before the library names it.
const COVER_SETTLED: Duration = Duration::from_secs(24 * 3600);
const WEB_UNUSED: Duration = Duration::from_secs(3 * 24 * 3600);
const COPY_UNUSED: Duration = Duration::from_secs(14 * 24 * 3600);

fn texts(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::String(text) => found.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| texts(item, found)),
        Value::Object(fields) => fields.values().for_each(|item| texts(item, found)),
        _ => {}
    }
}

fn web_address(text: &str) -> bool {
    let start = text.get(..8).unwrap_or(text).to_ascii_lowercase();
    start.starts_with("https://") || start.starts_with("http://")
}

/// What the saved data still names: downloaded covers by file name, web pictures by their name in the cache.
#[derive(Default)]
struct InUse {
    covers: HashSet<String>,
    web: HashSet<String>,
}

impl InUse {
    fn from(found: &[String]) -> Self {
        let mut used = Self::default();
        for text in found {
            if web_address(text) {
                used.web.insert(crate::art_thumbs::remote_stem(text));
            } else if let Some(name) = text.rsplit(['\\', '/']).next().filter(|name| crate::cover_cache::is_cache_name(&name.to_ascii_lowercase())) {
                used.covers.insert(name.to_ascii_lowercase());
            }
        }
        used
    }
}

/// None while there is no library to go by: an unread or empty one must never empty the folders.
fn in_use(state: &AppState) -> Option<InUse> {
    let mut found = Vec::new();
    {
        let user = state.user.lock().unwrap();
        texts(&serde_json::to_value(&*user).ok()?, &mut found);
    }
    {
        let cache = state.cache.lock().unwrap();
        if cache.library.is_empty() { return None; }
        for part in [serde_json::to_value(&cache.library), serde_json::to_value(&cache.art),
            serde_json::to_value(&cache.covers), serde_json::to_value(&cache.owned_external)] {
            texts(&part.ok()?, &mut found);
        }
    }
    Some(InUse::from(&found))
}

fn older(time: SystemTime, age: Duration, now: SystemTime) -> bool {
    now.duration_since(time).is_ok_and(|passed| passed >= age)
}

#[derive(Default)]
struct Removed {
    covers: usize,
    web: usize,
    copies: usize,
    bytes: u64,
}

fn clean(used: &InUse, covers: &Path, web: &Path, copies: &Path, now: SystemTime) -> Removed {
    let mut removed = Removed::default();
    for entry in fs::read_dir(covers).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !meta.is_file() || !crate::cover_cache::is_cache_name(&name) || used.covers.contains(&name)
            || !meta.modified().is_ok_and(|time| older(time, COVER_SETTLED, now)) { continue; }
        let path = entry.path();
        removed.copies += crate::art_thumbs::forget(&path, copies);
        if fs::remove_file(&path).is_ok() {
            removed.covers += 1;
            removed.bytes += meta.len();
        }
    }
    // When each scaled copy was last asked for (art_thumbs marks it), to tell a web picture still shown.
    let shown: HashMap<String, SystemTime> = fs::read_dir(copies).into_iter().flatten().flatten().filter_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        Some((name.split('.').next()?.to_owned(), entry.metadata().ok()?.modified().ok()?))
    }).collect();
    for entry in fs::read_dir(web).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        let path = entry.path();
        let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default().to_owned();
        if !meta.is_file() || path.extension().is_some_and(|kind| kind == "tmp") || used.web.contains(&stem) { continue; }
        let last = crate::art_thumbs::copy_names(&path).iter().filter_map(|name| shown.get(name).copied())
            .chain(meta.modified().ok()).max();
        if !last.is_some_and(|time| older(time, WEB_UNUSED, now)) { continue; }
        removed.copies += crate::art_thumbs::forget(&path, copies);
        if fs::remove_file(&path).is_ok() {
            removed.web += 1;
            removed.bytes += meta.len();
        }
    }
    let (files, bytes) = crate::art_thumbs::prune_unused(copies, COPY_UNUSED, now);
    removed.copies += files;
    removed.bytes += bytes;
    removed
}

fn pass(state: &AppState) {
    let Some(used) = in_use(state) else { return };
    let folders = crate::paths::get();
    let removed = clean(&used, &state.art_dir().join("cover-cache"), &crate::art_thumbs::remote_dir(),
        &folders.cache().join("art-thumbs"), SystemTime::now());
    if removed.covers + removed.web + removed.copies > 0 {
        crate::log::info(&format!("artwork cleanup: removed {} covers no game uses, {} web pictures no game uses, {} scaled copies ({} MB)",
            removed.covers, removed.web, removed.copies, removed.bytes / (1024 * 1024)));
    }
}

/// The passes, on a thread of their own. Never while a game runs: the disk is the game's.
pub(crate) fn start(app: AppHandle) {
    let _ = std::thread::Builder::new().name("art-cleanup".into()).spawn(move || {
        std::thread::sleep(FIRST);
        loop {
            let state = app.state::<AppState>();
            if state.running.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
                pass(&state);
                std::thread::sleep(EVERY);
            } else {
                std::thread::sleep(FIRST);
            }
        }
    });
}

/// Web pictures the player just replaced: gone now, with their scaled copies, unless another choice still names them.
pub(crate) fn replaced_web(user: &UserData, previous: &[String]) {
    let candidates: Vec<&String> = previous.iter().filter(|text| web_address(text)).collect();
    if candidates.is_empty() { return; }
    let mut found = Vec::new();
    if let Ok(value) = serde_json::to_value(user) { texts(&value, &mut found); } else { return; }
    let named: HashSet<&str> = found.iter().map(String::as_str).collect();
    let (web, copies) = (crate::art_thumbs::remote_dir(), crate::paths::get().cache().join("art-thumbs"));
    for address in candidates.into_iter().filter(|address| !named.contains(address.as_str())) {
        if let Some(path) = crate::art_thumbs::remote_cached(&web, address) {
            crate::art_thumbs::forget(&path, &copies);
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("aster-art-cleanup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_pictures_nothing_names_are_removed() {
        let (covers, web, copies) = (folder("covers"), folder("web"), folder("copies"));
        let kept = format!("{}-portrait.jpg", "a".repeat(64));
        let replaced = format!("{}-portrait.jpg", "b".repeat(64));
        let legacy = format!("{}-hero.png", "c".repeat(16));
        for name in [&kept, &replaced, &legacy] { fs::write(covers.join(name), b"picture").unwrap(); }
        fs::write(covers.join("notes.txt"), b"not a cover").unwrap();
        let chosen = "https://images.example/chosen.jpg";
        let dropped = "https://images.example/dropped.jpg";
        for address in [chosen, dropped] {
            fs::write(web.join(crate::art_thumbs::remote_name(address, None)), b"picture").unwrap();
        }
        let used = InUse::from(&[format!(r"C:\Data\art\cover-cache\{}", kept.to_uppercase()), chosen.to_owned()]);
        let later = SystemTime::now() + Duration::from_secs(5 * 24 * 3600);
        // Just written: a download in progress is left alone.
        let early = clean(&used, &covers, &web, &copies, SystemTime::now());
        assert_eq!((early.covers, early.web), (0, 0));
        let removed = clean(&used, &covers, &web, &copies, later);
        assert_eq!((removed.covers, removed.web), (2, 1));
        assert!(covers.join(&kept).is_file() && covers.join("notes.txt").is_file());
        assert!(!covers.join(&replaced).exists() && !covers.join(&legacy).exists());
        assert!(crate::art_thumbs::remote_cached(&web, chosen).is_some());
        assert!(crate::art_thumbs::remote_cached(&web, dropped).is_none());
        for dir in [covers, web, copies] { let _ = fs::remove_dir_all(dir); }
    }

    #[test]
    fn a_web_address_is_told_from_a_file() {
        assert!(web_address("HTTPS://images.example/a.jpg") && web_address("http://x"));
        assert!(!web_address(r"C:\art\https.jpg") && !web_address("") && !web_address("é"));
    }
}
