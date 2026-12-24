//! Fetch data only. Browsing a game must never write an emulator file.
//! Use the verified regional identifier, not the library title or textures key.
use super::{gecko_pair, GeckoCode, MAX_MANUAL_GECKO};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LIMIT: usize = 512 * 1024;
struct Entry {
    url: String,
    text: Arc<str>,
    expires: Instant,
}
static RECENT: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());

pub(super) fn dolphin_url(id: &str) -> Option<String> {
    (id.len() == 6 && id.bytes().all(|c| c.is_ascii_alphanumeric()))
        .then(|| format!("https://codes.rc24.xyz/txt.php?txt={id}"))
}

pub(super) fn azahar_url(id: &str) -> Option<String> {
    (id.len() == 16 && id.starts_with("00040000") && id.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("https://raw.githubusercontent.com/FlagBrew/Sharkive/master/3ds/{id}.txt"))
}

pub(super) fn cached(url: Option<String>) -> Option<Arc<str>> {
    let url = url?;
    RECENT
        .lock()
        .ok()?
        .iter()
        .find(|row| row.url == url)
        .map(|row| row.text.clone())
}

async fn download(url: &str) -> Option<String> {
    let mut response = crate::art::client()
        .get(url)
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Some(String::new());
    }
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|size| size > LIMIT as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > LIMIT {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    // WiiRD includes older files with non-UTF-8 author notes.
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (!text.contains('\0')).then_some(text)
}

pub(super) async fn refresh(url: Option<String>) {
    let Some(url) = url else {
        return;
    };
    if RECENT.lock().is_ok_and(|cache| {
        cache
            .iter()
            .any(|entry| entry.url == url && entry.expires > Instant::now())
    }) {
        return;
    }
    let Some(text) = download(&url).await else {
        return;
    };
    if let Ok(mut cache) = RECENT.lock() {
        cache.retain(|entry| entry.url != url);
        if cache.len() >= 32 {
            cache.pop_front();
        }
        cache.push_back(Entry {
            url,
            text: text.into(),
            expires: Instant::now() + Duration::from_secs(6 * 3600),
        });
    }
}

pub(super) fn wiird(id: &str, body: &str, existing: &[GeckoCode]) -> Vec<GeckoCode> {
    let text = body.replace("\r\n", "\n");
    let mut lines = text.trim_start_matches('\u{feff}').splitn(3, '\n');
    if lines.next().map(str::trim) != Some(id) || lines.next().is_none() {
        return vec![];
    }
    let mut names: HashSet<_> = existing.iter().map(|row| row.name.to_lowercase()).collect();
    let mut hashes: HashSet<_> = existing.iter().map(GeckoCode::fingerprint).collect();
    let mut result = Vec::new();
    for block in lines.next().unwrap_or_default().split("\n\n") {
        let mut lines = block.trim().lines().map(str::trim);
        let Some(label) = lines.next() else {
            continue;
        };
        let name = label.split('[').next().unwrap_or_default().trim();
        if name.is_empty()
            || name.len() > 120
            || name.starts_with(['$', '+', '#', '*'])
            || name
                .chars()
                .any(|c| c.is_control() || matches!(c, '=' | ']' | '\u{fffd}'))
            || names.contains(&name.to_lowercase())
        {
            continue;
        }
        let mut pairs = Vec::new();
        let mut notes = false;
        let mut valid = true;
        for line in lines {
            if let Some(pair) = gecko_pair(line) {
                if notes || pairs.len() >= MAX_MANUAL_GECKO / 18 {
                    valid = false;
                    break;
                }
                pairs.push(pair);
            } else {
                // A partially specified cheat (e.g. user-selectable XX) must not
                // become a shorter, different sequence of writes.
                if line.split_ascii_whitespace().next().is_some_and(|word| {
                    word.len() == 8 && word.as_bytes()[..4].iter().all(u8::is_ascii_hexdigit)
                }) || line.starts_with(['$', '+', '[', '*'])
                {
                    valid = false;
                    break;
                }
                notes = true;
            }
        }
        if !valid || pairs.is_empty() {
            continue;
        }
        let code = GeckoCode {
            name: name.into(),
            pairs,
            valid: true,
            enabled: false,
        };
        if !hashes.insert(code.fingerprint()) {
            continue;
        }
        names.insert(name.to_lowercase());
        result.push(code);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_region_complete_codes_and_local_precedence() {
        let file = "GMSE01\r\nGame\r\n\r\nWide [Name]\r\n01234567 12345678\r\nA note\r\n\r\nSame\r\n01234567 12345678\r\n\r\nPartial\r\n11234567 12345678\r\n1234XXXX 00000000";
        assert!(wiird("GMSP01", file, &[]).is_empty());
        let rows = wiird("GMSE01", file, &[]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Wide");
        assert!(wiird("GMSE01", file, &rows).is_empty());
        assert!(dolphin_url("GMS").is_none());
        assert!(azahar_url("0004000E00055D00").is_none());
    }
}
