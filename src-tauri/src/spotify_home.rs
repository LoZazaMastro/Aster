//! Spotify's personalized Home sections use the connected receiver and the matching OAuth profile.
use super::{Client, Duration, Instant, StatusCode, Value, json, valid_id};
use librespot::core::Session;
use std::{collections::HashSet, sync::Mutex};

const SECTIONS: [&str; 2] = [
    "spotify:section:0JQ5DAUnp4wcj0bCb3wh3S",
    "spotify:section:0JQ5DAnM3wGh0gz1MXnu89",
];
const QUERY_HASH: &str = "eb3fba2d388cf4fc4d696b1757a58584e9538a3b515ea742e9cc9465807340be";
static RETRY_AFTER: Mutex<Option<Instant>> = Mutex::new(None);

/// The widest https picture of a home card. Spotify lists each picture in several sizes, and
/// not always the largest first; a source without a width counts as the smallest.
fn largest_source(data: &Value) -> Option<&str> {
    data.pointer("/images/items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|img| img["sources"].as_array())
        .flatten()
        .filter_map(|src| {
            let url = src["url"].as_str().filter(|url| url.starts_with("https://"))?;
            Some((src["width"].as_u64().or_else(|| src["maxWidth"].as_u64()).unwrap_or(0), url))
        })
        .fold(None, |best: Option<(u64, &str)>, (width, url)| match best {
            Some((top, _)) if top >= width => best,
            _ => Some((width, url)),
        })
        .map(|(_, url)| url)
}

fn page(body: &Value) -> Result<(Vec<Value>, usize, Option<usize>), &'static str> {
    let invalid = "spotify-home-format";
    if body
        .get("errors")
        .is_some_and(|e| !e.is_null() && e.as_array().is_none_or(|list| !list.is_empty()))
    {
        return Err(invalid);
    }
    let sections = body
        .pointer("/data/homeSections/sections")
        .and_then(Value::as_array)
        .filter(|s| !s.is_empty())
        .ok_or(invalid)?;
    let mut cards = Vec::new();
    let mut count = 0;
    let mut total = Some(0usize);
    for section in sections {
        let items = section
            .pointer("/sectionItems/items")
            .and_then(Value::as_array)
            .ok_or(invalid)?;
        count += items.len();
        total = total
            .zip(
                section
                    .pointer("/sectionItems/totalCount")
                    .and_then(Value::as_u64),
            )
            .map(|(a, b)| a.saturating_add(b as usize));
        for item in items {
            let Some(data) = item.pointer("/content/data") else {
                continue;
            };
            if data["__typename"] != "Playlist" {
                continue;
            }
            let Some(id) = data["uri"]
                .as_str()
                .and_then(|uri| uri.strip_prefix("spotify:playlist:"))
                .filter(|id| valid_id(id) && *id != "37i9dQZF1EYkqdzj48dyYq")
            else {
                continue;
            };
            let Some(title) = data["name"].as_str() else {
                continue;
            };
            let cover = largest_source(data);
            cards.push(json!({"id":id,"kind":"playlist","title":title,"cover":cover}));
        }
    }
    Ok((cards, count, total))
}

pub(super) async fn load(
    client: &Client,
    session: &Session,
    context: &str,
    timezone: &str,
) -> Result<Value, &'static str> {
    if RETRY_AFTER
        .lock()
        .unwrap()
        .is_some_and(|until| until > Instant::now())
    {
        return Err("spotify-profile-rate");
    }
    let auth = session
        .login5()
        .auth_token()
        .await
        .map_err(|_| "spotify-home-session")?;
    let client_token = session
        .spclient()
        .client_token()
        .await
        .map_err(|_| "spotify-home-session")?;
    let country = session.country();
    let read = |uri: &'static str| {
        let auth = &auth.access_token;
        let client_token = &client_token;
        let country = &country;
        async move {
            let mut seen = HashSet::new();
            let mut playlists = Vec::new();
            for offset in (0..200).step_by(20) {
                let payload = json!({"operationName":"homeSection","variables":{"uri":uri,"country":country,"timeZone":timezone,"sp_t":context,"sectionItemsLimit":20,"sectionItemsOffset":offset},"extensions":{"persistedQuery":{"version":1,"sha256Hash":QUERY_HASH}}});
                let response = client
                    .post("https://api-partner.spotify.com/pathfinder/v2/query")
                    .bearer_auth(auth)
                    .header("client-token", client_token.as_str())
                    .json(&payload)
                    .send()
                    .await
                    .map_err(|_| "spotify-home-network")?;
                if response.status() == StatusCode::TOO_MANY_REQUESTS {
                    let wait = librespot::core::http_client::HttpClient::get_retry_after(
                        response.headers(),
                    )
                    .unwrap_or(Duration::from_secs(30));
                    let mut until = RETRY_AFTER.lock().unwrap();
                    if let Some(next) = Instant::now().checked_add(wait) {
                        *until = Some(until.map_or(next, |old| old.max(next)));
                    }
                    return Err("spotify-profile-rate");
                }
                let body = response
                    .error_for_status()
                    .map_err(|_| "spotify-home-refused")?
                    .json()
                    .await
                    .map_err(|_| "spotify-home-format")?;
                let (cards, count, total) = page(&body)?;
                let previous = playlists.len();
                let had_cards = !cards.is_empty();
                playlists.extend(
                    cards
                        .into_iter()
                        // A card without an id is skipped: a remote answer must never close Aster.
                        .filter(|card| card["id"].as_str().is_some_and(|id| seen.insert(id.to_owned()))),
                );
                if count == 0 || total.map_or(count < 20, |total| offset + count >= total) {
                    return Ok(playlists);
                }
                if had_cards && playlists.len() == previous {
                    break;
                }
            }
            Err("spotify-home-format")
        }
    };
    let (made, mixes) = tokio::join!(read(SECTIONS[0]), read(SECTIONS[1]));
    if made.is_err() && mixes.is_err() {
        return Err(made.unwrap_err());
    }
    Ok(
        json!({"partial":made.is_err() || mixes.is_err(),"made":made.unwrap_or_default(),"mixes":mixes.unwrap_or_default()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn home_uses_playlist_identity_and_counts_skipped_cards_for_paging() {
        let item = json!({"content":{"data":{"__typename":"Playlist","name":"Mix","uri":"spotify:playlist:1234567890123456789012","images":{"items":[{"sources":[{"url":"https://i.scdn.co/cover"}]}]}}}});
        let body = json!({"data":{"homeSections":{"sections":[{"sectionItems":{"totalCount":21,"items":[item,{"content":{"data":{"__typename":"Show"}}}]}}]}}});
        let (cards, count, total) = page(&body).unwrap();
        assert_eq!((cards.len(), count, total), (1, 2, Some(21)));
        assert_eq!(cards[0]["cover"], "https://i.scdn.co/cover");
        assert!(page(&json!({"errors":[{"message":"unavailable"}]})).is_err());
    }
    #[test]
    fn home_cards_take_the_widest_picture() {
        let data = json!({"images":{"items":[{"sources":[
            {"url":"https://i.scdn.co/small","width":64,"height":64},
            {"url":"https://i.scdn.co/large","width":640,"height":640},
            {"url":"http://i.scdn.co/insecure","width":3000},
            {"url":"https://i.scdn.co/unsized"},
            {"url":"https://i.scdn.co/medium","width":300,"height":300}]}]}});
        assert_eq!(largest_source(&data), Some("https://i.scdn.co/large"));
        let without_width = json!({"images":{"items":[{"sources":[{"url":"https://i.scdn.co/only"}]}]}});
        assert_eq!(largest_source(&without_width), Some("https://i.scdn.co/only"));
        assert_eq!(largest_source(&json!({})), None);
    }
}
