//! Additional Eden catalogs. Read only plain text for the requested title.
//! Never unpack archive paths, load an executable, or run a mod installer.
use super::{alternative_codes, hex_id, merge_catalog, title_id, Identity, CATALOG_TTL, MAX_CATALOG};
use serde_json::Value;
use std::{io::{Cursor, Read}, sync::Arc, time::{Duration, Instant}};

const TITLES: &str = "https://github.com/tomvita/NXCheatCode/releases/latest/download/titles.zip";
const REPOS: [&str; 3] = [
    "Arch9SK7/MyNXCheats",
    "masagrator/NXGraphicsPatches",
    "ADEMOLA200/Switch-Emulator-Mod-Database",
];

async fn bytes(url: &str, limit: usize) -> Option<Vec<u8>> {
    let mut response = crate::art::client().get(url).timeout(Duration::from_secs(5))
        .send().await.ok()?.error_for_status().ok()?;
    if response.content_length().is_some_and(|size| size > limit as u64) { return None; }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if data.len() + chunk.len() > limit { return None; }
        data.extend_from_slice(&chunk);
    }
    Some(data)
}

// Share the small set of provider indexes across all game pages. Briefly
// remember failures so an offline machine never retries for every game.
type Snapshot = (Instant, Option<Arc<Vec<u8>>>);
async fn snapshot(slot: usize, url: &str, limit: usize) -> Option<Arc<Vec<u8>>> {
    static SOURCES: [tokio::sync::Mutex<Option<Snapshot>>; 4] = [const { tokio::sync::Mutex::const_new(None) }; 4];
    let mut state = SOURCES[slot].lock().await;
    if let Some((at, content)) = &*state {
        let ttl = if content.is_some() { CATALOG_TTL } else { Duration::from_secs(90) };
        if at.elapsed() < ttl { return content.clone(); }
    }
    let content = bytes(url, limit).await.map(Arc::new);
    *state = Some((Instant::now(), content.clone()));
    content
}

fn build_from_path(path: &str, id: &Identity) -> Option<String> {
    if path.len() > 512 || path.contains(['\\', ':']) || path.chars().any(char::is_control)
        || path.split('/').any(|part| matches!(part, "" | "." | "..")) { return None; }
    let mut parts = path.rsplit('/');
    let build = hex_id(parts.next()?.strip_suffix(".txt")?)?;
    if parts.next()? != "cheats" || title_id(parts.next()?)? != id.title { return None; }
    (id.build.is_empty() || id.build == build).then_some(build)
}

fn add(data: &mut Value, id: &Identity, build: String, text: &str) {
    let edition = Identity { title: id.title.clone(), build: build.clone() };
    let codes = alternative_codes(text.trim_start_matches('\u{feff}'), &edition);
    if codes.as_object().is_some_and(|map| !map.is_empty()) {
        merge_catalog(data, serde_json::json!({(build): codes}), id);
    }
}

fn archive_entries(bytes: &[u8], id: &Identity) -> Option<Value> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    if archive.len() > 32_768 { return None; }
    let files: Vec<_> = archive.file_names().filter_map(|path| {
        let path = path.ok()?;
        if path.split('/').count() != 4 || !path.starts_with("titles/") { return None; }
        let build = build_from_path(&path, id)?;
        Some((path.into_owned(), build))
    }).take(64).collect();
    let mut budget = MAX_CATALOG;
    let mut data = serde_json::json!({});
    for (name, build) in files {
        let Ok(file) = archive.by_name(&name) else { continue };
        if !file.is_file() || file.is_symlink() || file.encrypted() || file.size() > budget as u64 { continue; }
        let mut text = String::new();
        if file.take(budget as u64 + 1).read_to_string(&mut text).is_err() { continue; }
        budget = budget.checked_sub(text.len())?;
        add(&mut data, id, build, &text);
    }
    Some(data)
}

async fn archive(id: &Identity) -> Option<Value> {
    let bytes = snapshot(0, TITLES, 8 * MAX_CATALOG).await?;
    let id = id.clone();
    tauri::async_runtime::spawn_blocking(move || archive_entries(&bytes, &id)).await.ok()?
}

async fn repository(index: usize, id: &Identity) -> Option<Value> {
    use futures::{stream, StreamExt};
    let repo = REPOS[index];
    let url = format!("https://api.github.com/repos/{repo}/git/trees/HEAD?recursive=1");
    let tree = snapshot(index + 1, &url, 4 * MAX_CATALOG).await?;
    let tree: Value = serde_json::from_slice(&tree).ok()?;
    let commit = tree["sha"].as_str()?;
    if commit.len() != 40 || !commit.bytes().all(|c| c.is_ascii_hexdigit()) { return None; }
    let files = tree["tree"].as_array()?.iter().filter_map(|item| {
        if item["type"] != "blob" || item["mode"] != "100644" || item["size"].as_u64()? > 262_144 { return None; }
        let path = item["path"].as_str()?;
        let build = build_from_path(path, id)?;
        let mut url = reqwest::Url::parse(&format!("https://raw.githubusercontent.com/{repo}/{commit}")).ok()?;
        url.path_segments_mut().ok()?.extend(path.split('/'));
        Some((url, build))
    }).take(6).collect::<Vec<_>>();
    let mut responses = stream::iter(files).map(|(url, build)| async move {
        let text = String::from_utf8(bytes(url.as_str(), 262_144).await?).ok()?;
        Some((build, text))
    }).buffered(2);
    let mut data = serde_json::json!({});
    while let Some(result) = responses.next().await {
        if let Some((build, text)) = result { add(&mut data, id, build, &text); }
    }
    Some(data)
}

pub(super) async fn fallback(id: &Identity) -> Option<Value> {
    let (release, personal, graphics, collection) = tokio::join!(archive(id), repository(0, id), repository(1, id), repository(2, id));
    let mut data = serde_json::json!({});
    for doc in [release, personal, graphics, collection].into_iter().flatten() {
        merge_catalog(&mut data, doc, id);
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_matching_text_file_can_supply_an_eden_build() {
        let id = Identity { title: "0100000000010000".into(), build: "3CA12DFAAF9C82DA".into() };
        let name = "titles/0100000000010000/cheats/3ca12dfaaf9c82da.txt";
        assert_eq!(build_from_path(name, &id), Some(id.build.clone()));
        for invalid in [format!("../{name}"), name.replace("0100000", "0100200"), name.replace("3ca", "3cc"), name.replace(".txt", ".exe")] {
            assert_eq!(build_from_path(&invalid, &id), None);
        }
    }
}
