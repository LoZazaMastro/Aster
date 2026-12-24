//! The whole track list of a playlist, an album or an artist's popular tracks, asked from
//! Spotify itself with the signed-in Connect session (the same requests librespot makes for
//! its own playlist and metadata reading), instead of the rows the web player happens to keep
//! drawn. A long list in the web player is virtualized: only a screenful of rows exists at a
//! time, so reading the page could give the last rows of a playlist and nothing else.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use librespot::core::{Session, SpotifyId};
use librespot::protocol::{
    extended_metadata::{BatchedEntityRequest, EntityRequest, ExtensionQuery},
    extension_kind::ExtensionKind,
    metadata::{Album, Artist, Image, Track},
    playlist4_external::SelectedListContent,
};
use protobuf::{EnumOrUnknown, Message};
use serde_json::{json, Value};

use crate::failure::Code;

/// Tracks asked for in one metadata request.
const BATCH: usize = 100;
/// Metadata requests in flight at once.
const PARALLEL: usize = 4;
/// Tracks kept in memory between readings: a track's title, artists and album do not change.
const KEEP: usize = 20_000;

static TRACKS: LazyLock<Mutex<HashMap<String, Value>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// How the entries of a list are counted. One rule for both readings of a list: Spotify's own
/// answer (this file) and the rows of the web page (spotify_web.rs).
///
/// Spotify counts every entry of a playlist: a song added twice counts twice, and podcast
/// episodes count too. The Music pages show each track once and no episodes, so the number of
/// rows is often smaller than Spotify's number without anything being missing. A reading is
/// whole when every entry Spotify lists is accounted for: shown as a row, a repeat of a row
/// already shown, or an entry the Music pages leave out on purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Count {
    /// The number of entries Spotify gives the list (what its own app shows as "N songs").
    pub listed: usize,
    /// The entries read and accounted for.
    pub accounted: usize,
}

impl Count {
    /// Entries Spotify lists that the reading did not reach.
    pub(crate) fn unread(self) -> usize { self.listed.saturating_sub(self.accounted) }
    pub(crate) fn complete(self) -> bool { self.unread() == 0 }
}

pub(crate) struct Tracklist {
    /// In Spotify's order, each track once.
    pub tracks: Vec<Value>,
    pub count: Count,
}

fn base62(gid: &[u8]) -> Option<String> {
    SpotifyId::from_raw(gid).ok()?.to_base62().ok()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The largest picture of an album. Spotify's image ids already name their size.
fn cover(album: &Album) -> Option<String> {
    let images: Vec<&Image> = album.cover_group.image.iter().chain(album.cover.iter()).filter(|image| !image.file_id().is_empty()).collect();
    let best = images.iter().max_by_key(|image| (image.width(), image.size() as i32))?;
    Some(format!("https://i.scdn.co/image/{}", hex(best.file_id())))
}

/// A track as the Music pages draw it (the same fields the web page reading gives).
fn track_row(uri: &str, track: &Track, numbered: bool) -> Option<Value> {
    let title = track.name().trim();
    if title.is_empty() { return None; }
    let artists: Vec<Value> = track.artist.iter().filter(|artist| !artist.name().is_empty())
        .map(|artist| json!({"id": base62(artist.gid()), "name": artist.name()})).collect();
    let names: Vec<&str> = track.artist.iter().map(Artist::name).filter(|name| !name.is_empty()).collect();
    let album = track.album.as_ref();
    let mut row = json!({
        "uri": uri, "title": title, "artist": names.join(", "),
        "artists": if artists.is_empty() { Value::Null } else { Value::Array(artists) },
        "album": album.map(Album::name).filter(|name| !name.is_empty()),
        "albumId": album.and_then(|album| base62(album.gid())),
        "cover": album.and_then(cover),
        "duration": (track.duration() > 0).then(|| f64::from(track.duration()) / 1000.0),
    });
    // Disc and track numbers only on an album: a playlist keeps the owner's order.
    if numbered {
        row["discNumber"] = json!(track.disc_number());
        row["trackNumber"] = json!(track.number());
    }
    Some(row)
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'+' => out.push(b' '),
            b'%' if at + 2 < bytes.len() => {
                match u8::from_str_radix(std::str::from_utf8(&bytes[at + 1..=at + 2]).unwrap_or("zz"), 16) {
                    Ok(byte) => { out.push(byte); at += 2; }
                    Err(_) => out.push(b'%'),
                }
            }
            byte => out.push(byte),
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A file the owner added from their own computer: `spotify:local:artist:album:title:seconds`.
/// Spotify lists it, so it is listed here too, with what its address says about it.
fn local_row(uri: &str) -> Option<Value> {
    let parts: Vec<&str> = uri.strip_prefix("spotify:local:")?.split(':').collect();
    let [artist, album, title, seconds] = parts.as_slice() else { return None };
    let title = percent_decoded(title);
    if title.trim().is_empty() { return None; }
    let album = percent_decoded(album);
    Some(json!({
        "uri": uri, "title": title.trim(), "artist": percent_decoded(artist).trim(),
        "album": (!album.trim().is_empty()).then(|| album.trim().to_owned()),
        "duration": seconds.parse::<f64>().ok().filter(|seconds| *seconds > 0.0),
        "local": true,
    }))
}

/// The metadata of these tracks, from memory or from Spotify (a hundred per request).
async fn track_metadata(session: &Session, uris: &[String]) -> HashMap<String, Track> {
    use futures::{stream, StreamExt};
    let batches: Vec<Vec<String>> = uris.chunks(BATCH).map(<[String]>::to_vec).collect();
    stream::iter(batches).map(|batch| async move {
        let request = BatchedEntityRequest {
            entity_request: batch.iter().map(|uri| EntityRequest {
                entity_uri: uri.clone(),
                query: vec![ExtensionQuery { extension_kind: EnumOrUnknown::new(ExtensionKind::TRACK_V4), ..Default::default() }],
                ..Default::default()
            }).collect(),
            ..Default::default()
        };
        let mut found = Vec::new();
        let answer = tokio::time::timeout(Duration::from_secs(15), session.spclient().get_extended_metadata(request)).await;
        if let Ok(Ok(answer)) = answer {
            for entity in answer.extended_metadata.iter().flat_map(|array| array.extension_data.iter()) {
                let Some(data) = entity.extension_data.as_ref() else { continue };
                if let Ok(track) = Track::parse_from_bytes(&data.value) { found.push((entity.entity_uri.clone(), track)); }
            }
        }
        found
    }).buffered(PARALLEL).flat_map(stream::iter).collect().await
}

/// The rows of a list from its entries, in Spotify's order, and how many entries they account
/// for (see `Count`). `tracks` holds the row of each track that could be read, by address.
fn compose(entries: &[String], tracks: &mut HashMap<String, Value>) -> (Vec<Value>, usize) {
    // Whether the first time an address appeared it was accounted for: a repeat follows it.
    let mut seen: HashMap<&str, bool> = HashMap::new();
    let mut rows = Vec::new();
    let mut accounted = 0;
    for uri in entries {
        let known = match seen.get(uri.as_str()) {
            // A song added twice: shown once, counted twice by Spotify.
            Some(known) => *known,
            None => {
                // Podcast episodes are not played from the Music pages: left out, not missing.
                let row = if uri.starts_with("spotify:episode:") { None }
                    else if uri.starts_with("spotify:local:") { local_row(uri) }
                    else { tracks.remove(uri.as_str()) };
                let known = row.is_some() || uri.starts_with("spotify:episode:");
                rows.extend(row);
                seen.insert(uri.as_str(), known);
                known
            }
        };
        accounted += usize::from(known);
    }
    (rows, accounted)
}

/// Keeps freshly read rows for the next readings, within `limit`. When they do not fit, the
/// older rows go: they are only a saving, and are asked from Spotify again when needed.
fn remember(kept: &mut HashMap<String, Value>, fresh: impl ExactSizeIterator<Item = (String, Value)>, limit: usize) {
    if kept.len() + fresh.len() > limit { kept.clear(); }
    for (key, row) in fresh.take(limit) { kept.insert(key, row); }
}

/// Rows for these entries, in order, each track once, and how many entries they account for.
/// `numbered`: the tracks of an album.
async fn rows_for(session: &Session, entries: &[String], numbered: bool) -> (Vec<Value>, usize) {
    let key = |uri: &str| format!("{}:{uri}", u8::from(numbered));
    // The rows this list needs are taken out of the shared memory before anything is asked
    // from Spotify, and the list is composed from them: trimming that memory afterwards (here
    // or by another list read at the same time) can no longer take rows away from this list.
    let mut have: HashMap<String, Value> = HashMap::new();
    let mut asked = HashSet::new();
    let mut missing = Vec::new();
    {
        let kept = TRACKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        for uri in entries.iter().filter(|uri| uri.starts_with("spotify:track:")) {
            if !asked.insert(uri.as_str()) { continue; }
            match kept.get(&key(uri)) {
                Some(row) => { have.insert(uri.clone(), row.clone()); }
                None => missing.push(uri.clone()),
            }
        }
    }
    if !missing.is_empty() {
        let fetched = track_metadata(session, &missing).await;
        let fresh: Vec<(String, Value)> = fetched.iter()
            .filter_map(|(uri, track)| track_row(uri, track, numbered).map(|row| (uri.clone(), row))).collect();
        {
            let mut kept = TRACKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            remember(&mut kept, fresh.iter().map(|(uri, row)| (key(uri), row.clone())), KEEP);
        }
        have.extend(fresh);
    }
    compose(entries, &mut have)
}

/// Every entry of a playlist, page after page when Spotify sends it in parts, and the number
/// of entries Spotify gives it (more than the entries read when a part did not arrive).
async fn playlist_entries(session: &Session, id: &SpotifyId) -> Result<(Vec<String>, usize), Code> {
    let base62 = id.to_base62().map_err(|_| Code::SpotifyTracksUnavailable)?;
    let read = |endpoint: String| async move {
        let answer = tokio::time::timeout(Duration::from_secs(15),
            session.spclient().request(&reqwest::Method::GET, &endpoint, None, None)).await;
        let bytes = answer.map_err(|_| Code::SpotifyTracksUnavailable)?.map_err(|_| Code::SpotifyTracksUnavailable)?;
        SelectedListContent::parse_from_bytes(&bytes).map_err(|_| Code::SpotifyTracksUnavailable)
    };
    let first = read(format!("/playlist/v2/playlist/{base62}")).await?;
    let listed = usize::try_from(first.length()).unwrap_or(0);
    let mut entries: Vec<String> = first.contents.items.iter().map(|item| item.uri().to_owned()).collect();
    let mut truncated = first.contents.truncated();
    // A very long playlist comes in parts: the next part is asked from where the last one ended,
    // and the reading stops as soon as a part brings nothing new.
    while (truncated || entries.len() < listed) && entries.len() < listed {
        let Ok(part) = read(format!("/playlist/v2/playlist/{base62}?from={}&length=100", entries.len())).await else { break };
        let items: Vec<String> = part.contents.items.iter().map(|item| item.uri().to_owned()).collect();
        if items.is_empty() || usize::try_from(part.contents.pos()).ok() != Some(entries.len()) { break; }
        entries.extend(items);
        truncated = part.contents.truncated();
    }
    let listed = listed.max(entries.len());
    Ok((entries, listed))
}

async fn metadata<M: Message>(session: &Session, kind: ExtensionKind, uri: &str) -> Result<M, Code> {
    let uri = librespot::core::SpotifyUri::from_uri(uri).map_err(|_| Code::SpotifyTracksUnavailable)?;
    let bytes = tokio::time::timeout(Duration::from_secs(15), session.spclient().get_metadata(kind, &uri)).await
        .map_err(|_| Code::SpotifyTracksUnavailable)?.map_err(|_| Code::SpotifyTracksUnavailable)?;
    M::parse_from_bytes(&bytes).map_err(|_| Code::SpotifyTracksUnavailable)
}

fn track_uris<'a>(tracks: impl Iterator<Item = &'a Track>) -> Vec<String> {
    tracks.filter_map(|track| base62(track.gid())).map(|id| format!("spotify:track:{id}")).collect()
}

/// The longest a list waits for a Connect session that is still signing in.
const SESSION_WAIT: Duration = Duration::from_secs(8);

/// Whether waiting can still bring a session. Only a connection that is being made right now
/// is worth waiting for (at start-up, or just after playback was authorised). Without one
/// (a Free account, playback never authorised, a refused sign-in, pairing left open for the
/// phone) nothing is on its way, and the list is read from the page at once.
fn worth_waiting(state: &str, waited: Duration) -> bool {
    state == "connecting" && waited < SESSION_WAIT
}

/// The Connect session, waited for only while it is being made.
async fn session(app: &tauri::AppHandle) -> Option<Session> {
    use tauri::Manager;
    let connect = app.state::<crate::spotify_connect::SpotifyConnect>();
    let started = tokio::time::Instant::now();
    loop {
        if let Some(session) = connect.home_session() { return Some(session); }
        // The state as the status says it to the interface ("connecting", "connected", ...).
        let status = serde_json::to_value(connect.status()).unwrap_or_default();
        if !worth_waiting(status["state"].as_str().unwrap_or_default(), started.elapsed()) {
            // Connected between the two looks: taken, not missed.
            return connect.home_session();
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The whole list of `kind` (`playlist`, `album` or `artist`) `id`.
pub(crate) async fn read(app: &tauri::AppHandle, kind: &str, id: &str) -> Result<Tracklist, Code> {
    let session = session(app).await.ok_or(Code::SpotifyTracksNoSession)?;
    let spotify_id = SpotifyId::from_base62(id).map_err(|_| Code::SpotifyTracksUnavailable)?;
    let (entries, listed, numbered) = match kind {
        "playlist" => {
            let (entries, listed) = playlist_entries(&session, &spotify_id).await?;
            (entries, listed, false)
        }
        "album" => {
            let album: Album = metadata(&session, ExtensionKind::ALBUM_V4, &format!("spotify:album:{id}")).await?;
            let entries = track_uris(album.disc.iter().flat_map(|disc| disc.track.iter()));
            let listed = entries.len();
            (entries, listed, true)
        }
        "artist" => {
            let artist: Artist = metadata(&session, ExtensionKind::ARTIST_V4, &format!("spotify:artist:{id}")).await?;
            let country = session.country();
            let top = artist.top_track.iter().find(|top| top.country() == country)
                .or_else(|| artist.top_track.iter().find(|top| top.country().is_empty()))
                .or_else(|| artist.top_track.first());
            let entries = top.map(|top| track_uris(top.track.iter())).unwrap_or_default();
            let listed = entries.len();
            (entries, listed, false)
        }
        _ => return Err(Code::SpotifyTracksUnavailable),
    };
    if entries.is_empty() && listed > 0 { return Err(Code::SpotifyTracksIncomplete); }
    let (tracks, accounted) = rows_for(&session, &entries, numbered).await;
    if tracks.is_empty() && listed > 0 { return Err(Code::SpotifyTracksUnavailable); }
    Ok(Tracklist { tracks, count: Count { listed, accounted } })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::Duration;

    use serde_json::{json, Value};

    use super::{compose, local_row, percent_decoded, remember, worth_waiting, Count, SESSION_WAIT};

    fn track(id: &str) -> String { format!("spotify:track:{id}") }
    fn read(ids: &[&str]) -> HashMap<String, Value> {
        ids.iter().map(|id| (track(id), json!({"uri": track(id), "title": id}))).collect()
    }
    fn titles(rows: &[Value]) -> Vec<&str> { rows.iter().filter_map(|row| row["title"].as_str()).collect() }

    #[test]
    fn a_repeat_an_episode_and_a_local_file_do_not_make_a_list_incomplete() {
        let entries = vec![
            track("a"), track("b"), track("a"), "spotify:episode:e".to_owned(),
            "spotify:local:Some+Artist:An+Album:A+Song:215".to_owned(), track("c"),
        ];
        let (rows, accounted) = compose(&entries, &mut read(&["a", "b", "c"]));
        // Each track once, in Spotify's order, the local file in its place, no episode.
        assert_eq!(titles(&rows), ["a", "b", "A Song", "c"]);
        // Spotify counts six entries: all six are accounted for, though four rows are shown.
        assert!(Count { listed: entries.len(), accounted }.complete());
    }

    #[test]
    fn a_track_that_could_not_be_read_leaves_the_list_incomplete() {
        let entries = vec![track("a"), track("b"), track("b"), track("c")];
        let (rows, accounted) = compose(&entries, &mut read(&["a", "c"]));
        assert_eq!(titles(&rows), ["a", "c"]);
        // The unread track and its repeat are both missing.
        let count = Count { listed: entries.len(), accounted };
        assert_eq!(count.unread(), 2);
        assert!(!count.complete());
        // A local file whose address names no title cannot be shown either.
        let (rows, accounted) = compose(&["spotify:local:::%20:0".to_owned()], &mut HashMap::new());
        assert!(rows.is_empty());
        assert_eq!(accounted, 0);
    }

    #[test]
    fn entries_spotify_did_not_send_leave_the_list_incomplete() {
        // 300 listed, 200 sent and all read: the last hundred are still missing.
        assert_eq!(Count { listed: 300, accounted: 200 }.unread(), 100);
        assert!(Count { listed: 0, accounted: 0 }.complete());
        // More read than announced (the list grew while it was read) is not a shortfall.
        assert!(Count { listed: 10, accounted: 11 }.complete());
    }

    #[test]
    fn a_full_memory_never_takes_rows_from_the_list_being_read() {
        let row = |id: &str| (track(id), json!({"title": id}));
        let mut kept: HashMap<String, Value> = [row("old1"), row("old2")].into_iter().collect();
        // The list needs an old row and a new one: the old one is taken before the memory is trimmed.
        let mut have: HashMap<String, Value> = [(track("old1"), kept[&track("old1")].clone()), row("new")].into_iter().collect();
        remember(&mut kept, vec![row("new")].into_iter(), 2);
        assert_eq!(kept.len(), 1);
        assert!(kept.contains_key(&track("new")));
        let (rows, accounted) = compose(&[track("old1"), track("new")], &mut have);
        assert_eq!(titles(&rows), ["old1", "new"]);
        assert_eq!(accounted, 2);
        // More fresh rows than the memory holds: it stays within its limit.
        remember(&mut kept, vec![row("x"), row("y"), row("z")].into_iter(), 2);
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn a_session_is_waited_for_only_while_it_is_being_made() {
        assert!(worth_waiting("connecting", Duration::ZERO));
        assert!(worth_waiting("connecting", SESSION_WAIT - Duration::from_millis(1)));
        assert!(!worth_waiting("connecting", SESSION_WAIT));
        // No session on its way: a Free account, never authorised, refused, or pairing left open.
        for state in ["idle", "error", "discovering", "connected", ""] {
            assert!(!worth_waiting(state, Duration::ZERO), "{state}");
        }
    }

    #[test]
    fn local_files_keep_their_names() {
        assert_eq!(percent_decoded("Caf%C3%A9+del+Mar"), "Café del Mar");
        assert_eq!(percent_decoded("100%"), "100%");
        let row = local_row("spotify:local:Some+Artist:An+Album:A+Song:215").unwrap();
        assert_eq!(row["title"], "A Song");
        assert_eq!(row["artist"], "Some Artist");
        assert_eq!(row["duration"], 215.0);
        assert!(local_row("spotify:local:::%20:0").is_none());
    }
}
