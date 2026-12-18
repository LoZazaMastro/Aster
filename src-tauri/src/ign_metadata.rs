//! IGN as a source for the metadata editor's search: its game objects carry the description,
//! developers, publishers, genres and release date that Steam and the Xbox Store may lack.
//! The search uses the same public GraphQL query as the IGN artwork source; the details come
//! from the game's page, whose embedded Next.js data holds the full object.

use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

const GRAPHQL: &str = "https://mollusk.apis.ign.com/graphql";
const SEARCH_HASH: &str = "e1c2e012a21b4a98aaa618ef1b43eb0cafe9136303274a34f5d9ea4f2446e884";
const UNAVAILABLE: &str = "IGN is unavailable";
// Requests say they are Aster (AGENTS.md, «Outside services»). IGN's search, game pages, trailer
// listings and video pages all answered this agent on 2 December 2026.
pub(crate) const AGENT: &str = "Aster/0.1 (game launcher)";

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct IgnHit {
    /// The page slug (games/<slug>), used to read the details.
    pub slug: String,
    pub title: String,
    pub year: Option<i32>,
    /// The game's key art, when the result has one.
    pub cover: Option<String>,
    /// What the search result itself already says, so a page that can't be read still fills fields.
    pub details: Value,
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder().user_agent(AGENT).timeout(std::time::Duration::from_secs(12))
        .build().map_err(|_| UNAVAILABLE.to_string())
}

pub async fn search(query: &str) -> Result<Vec<IgnHit>, String> {
    let query = query.trim();
    if query.chars().count() < 2 || query.len() > 200 { return Ok(vec![]); }
    let variables = json!({"term": query, "count": 12, "objectType": "Game"}).to_string();
    let extensions = json!({"persistedQuery": {"version": 1, "sha256Hash": SEARCH_HASH}}).to_string();
    let response = client()?.get(GRAPHQL)
        .query(&[("operationName", "SearchObjectsByName"), ("variables", variables.as_str()), ("extensions", extensions.as_str())])
        .header("Content-Type", "application/json")
        .send().await.map_err(|_| UNAVAILABLE.to_string())?;
    if !response.status().is_success() { return Err(UNAVAILABLE.into()); }
    let body: Value = serde_json::from_str(&response.text().await.map_err(|_| UNAVAILABLE.to_string())?)
        .map_err(|_| UNAVAILABLE.to_string())?;
    let objects = body.pointer("/data/searchObjectsByName/objects").and_then(Value::as_array).ok_or(UNAVAILABLE)?;
    Ok(hits(objects))
}

pub fn hits(objects: &[Value]) -> Vec<IgnHit> {
    let mut seen = std::collections::HashSet::new();
    objects.iter().filter_map(|object| {
        let title = object.pointer("/metadata/names/name").and_then(Value::as_str)
            .or_else(|| object.get("name").and_then(Value::as_str))?.trim().to_string();
        let slug = slug_of(object)?;
        if title.is_empty() || !seen.insert(slug.clone()) { return None; }
        let details = extract(object, &HashMap::new());
        let year = details.get("releaseDate").and_then(Value::as_str).and_then(|d| d.get(..4)?.parse().ok());
        let cover = object.pointer("/primaryImage/url").and_then(Value::as_str)
            .filter(|url| url.starts_with("https://") && url.len() < 2048).map(String::from);
        Some(IgnHit { slug, title, year, cover, details })
    }).collect()
}

fn slug_of(object: &Value) -> Option<String> {
    let from_url = object.get("url").and_then(Value::as_str)
        .and_then(|url| url.split("/games/").nth(1)).map(|rest| rest.split(['/', '?', '#']).next().unwrap_or("").to_string());
    let slug = from_url.filter(|s| !s.is_empty()).or_else(|| object.get("slug").and_then(Value::as_str).map(String::from))?;
    valid_slug(&slug).then_some(slug)
}

fn valid_slug(slug: &str) -> bool {
    !slug.is_empty() && slug.len() <= 160 && slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The full object from the game's page. Fields the page doesn't carry stay out, so the editor
/// keeps what the search result gave.
pub async fn details(slug: &str) -> Result<Value, String> {
    if !valid_slug(slug) { return Err(UNAVAILABLE.into()); }
    let html = page_html(&client()?, &format!("/games/{slug}")).await?;
    page_details(&html, slug).ok_or_else(|| UNAVAILABLE.into())
}

async fn page_html(http: &reqwest::Client, path: &str) -> Result<String, String> {
    let response = http.get(format!("https://www.ign.com{path}"))
        .header("Accept", "text/html").header("Accept-Language", "en-US,en;q=0.8")
        .send().await.map_err(|_| UNAVAILABLE.to_string())?;
    if !response.status().is_success() { return Err(UNAVAILABLE.into()); }
    response.text().await.map_err(|_| UNAVAILABLE.to_string())
}

fn next_data(html: &str) -> Option<Value> {
    let start = html.find("id=\"__NEXT_DATA__\"")?;
    let open = start + html[start..].find('>')? + 1;
    let close = open + html[open..].find("</script>")?;
    serde_json::from_str(&html[open..close]).ok()
}

pub fn page_details(html: &str, slug: &str) -> Option<Value> {
    let data = next_data(html)?;
    let mut refs = HashMap::new();
    collect_apollo(&data, &mut refs);
    let object = find_object(&data, &refs, slug)?;
    let found = extract(&object, &refs);
    (found.as_object().is_some_and(|m| !m.is_empty())).then_some(found)
}

/// A trailer listing can also contain videos for sequels. Use only a trailer whose own
/// primary game is the selected slug, as declared by IGN on the video's detail page.
pub async fn details_with_media(slug: &str) -> Result<Value, String> {
    if !valid_slug(slug) { return Err(UNAVAILABLE.into()); }
    let http = client()?;
    let (page, videos) = futures::join!(details(slug), trailers(&http, slug));
    if videos.is_empty() { return page; }
    let mut page = page.unwrap_or_else(|_| json!({}));
    page["trailer"] = videos[0]["url"].clone();
    page["videos"] = Value::Array(videos);
    Ok(page)
}

/// The video pages a game's trailer listing links to, launch and official trailers first. The
/// listing of a first game also carries its sequels' ("forza-horizon-6-…" under "forza-horizon"):
/// the name can't tell them apart, so each page is checked by [`video_details`].
fn trailer_links(listing: &str, slug: &str) -> Vec<String> {
    let mut links: Vec<String> = Vec::new();
    for candidate in listing.split("href=\"/videos/").skip(1).filter_map(|text| text.split('"').next()) {
        if valid_slug(candidate) && candidate.starts_with(slug) && !links.iter().any(|link| link == candidate) {
            links.push(candidate.to_owned());
        }
    }
    links.sort_by_key(|link| (!link.contains("launch"), !link.contains("official"), !link.ends_with("trailer")));
    links
}

async fn trailers(http: &reqwest::Client, slug: &str) -> Vec<Value> {
    use futures::{stream, StreamExt};
    let Ok(listing) = page_html(http, &format!("/games/{slug}/trailers")).await else { return Vec::new(); };
    // A few more pages than trailers kept: a sequel's page among the first ones takes no place.
    stream::iter(trailer_links(&listing, slug).into_iter().take(8)).map(|link| {
        let http = http.clone();
        let slug = slug.to_owned();
        async move {
            let html = page_html(&http, &format!("/videos/{link}")).await.ok()?;
            video_details(&html, &slug)
        }
    }).buffered(3).filter_map(futures::future::ready).take(4).collect().await
}

fn ign_asset(raw: &str, domain: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(raw).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https" && url.port().is_none() && url.username().is_empty() && url.password().is_none()
        && (host == domain || host.strip_suffix(domain).is_some_and(|prefix| prefix.ends_with('.')))).then_some(url)
}

pub(crate) fn video_asset(raw: &str) -> Option<reqwest::Url> {
    let url = ign_asset(raw, "ign.com")?;
    (url.path().starts_with("/videos/") && url.path().ends_with(".mp4") && url.fragment().is_none()).then_some(url)
}

fn public_editorial_asset(raw: &str, url: reqwest::Url) -> Option<&str> {
    (raw.len() <= 2048 && url.as_str() == raw && url.query().is_none() && url.fragment().is_none()).then_some(raw)
}

/// The catalog has already checked the primary game. Keep only the public parts of that clip
/// that can be replayed after its original request and that can safely be validated again on read.
pub(crate) fn editorial_video(value: &Value) -> Option<Value> {
    let playback = value.get("url")?.as_str().filter(|url| url.len() <= 2048)?;
    let playback = public_editorial_asset(playback, video_asset(playback)?)?;
    let poster = match value.get("posterVideo") {
        None | Some(Value::Null) => None,
        Some(poster) => {
            let raw = poster.as_str().filter(|url| url.len() <= 2048)?;
            Some(public_editorial_asset(raw, video_asset(raw)?)?)
        }
    };
    let thumb = match value.get("thumb") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) if raw.trim().is_empty() => None,
        Some(thumb) => {
            // Keep the live row together when its thumbnail cannot be cached safely.
            let raw = thumb.as_str().filter(|url| url.len() <= 2048)?;
            Some(public_editorial_asset(raw, ign_asset(raw, "ignimgs.com")?)?)
        }
    };
    let title = value.get("title").and_then(Value::as_str).map(|name| name.trim().chars().take(160).collect::<String>());
    Some(json!({ "url": playback, "posterVideo": poster, "thumb": thumb, "title": title }))
}

fn video_details(html: &str, slug: &str) -> Option<Value> {
    let data = next_data(html)?;
    let page = data.pointer("/props/pageProps/page")?;
    let content = page.pointer("/video/content")?;
    let game = content.get("primaryObject")?;
    let kind = content.pointer("/contentCategory/name").and_then(Value::as_str);
    if slug_of(game).as_deref() != Some(slug) || !matches!(kind, Some("Trailer" | "Gameplay")) {
        return None;
    }
    let assets: Vec<_> = page.pointer("/video/assets")?.as_array()?.iter().filter_map(|asset| {
        let url = video_asset(asset.get("url")?.as_str()?)?;
        Some((asset.get("width").and_then(Value::as_u64).unwrap_or_default(), url))
    }).collect();
    let (_, url) = assets.iter().max_by_key(|(width, _)| *width)?;
    let poster_video = assets.iter().filter(|(width, _)| *width > 0)
        .min_by_key(|(width, _)| width.abs_diff(384)).map(|(_, url)| url.as_str());
    let thumb = page.pointer("/schema/thumbnailUrl").and_then(Value::as_str)
        .and_then(|raw| ign_asset(raw, "ignimgs.com")).map(|url| url.to_string());
    Some(json!({"url": url.as_str(), "posterVideo": poster_video, "thumb": thumb,
        "title": page.get("title").and_then(Value::as_str).map(str::trim)}))
}

/// Apollo keeps the objects in a normalized map ({"Object:<id>": {...}}) referenced by {"__ref"}.
fn collect_apollo(value: &Value, refs: &mut HashMap<String, Value>) {
    match value {
        Value::Object(map) => for (key, child) in map {
            if key.contains("apollo") || key.contains("APOLLO") {
                if let Some(entries) = child.as_object() {
                    for (id, entry) in entries { if entry.is_object() { refs.insert(id.clone(), entry.clone()); } }
                }
            }
            collect_apollo(child, refs);
        },
        Value::Array(items) => for item in items { collect_apollo(item, refs) },
        _ => {}
    }
}

fn resolve<'a>(value: &'a Value, refs: &'a HashMap<String, Value>) -> &'a Value {
    value.get("__ref").and_then(Value::as_str).and_then(|id| refs.get(id)).unwrap_or(value)
}

/// The game object: the one whose url or slug is this page and that has a name.
fn find_object(data: &Value, refs: &HashMap<String, Value>, slug: &str) -> Option<Value> {
    let matches = |candidate: &Value| {
        let url = candidate.get("url").and_then(Value::as_str).unwrap_or("");
        let own = candidate.get("slug").and_then(Value::as_str) == Some(slug) || url.trim_end_matches('/').ends_with(&format!("/games/{slug}"));
        own && (candidate.get("metadata").is_some() || candidate.get("name").is_some())
    };
    let mut best: Option<Value> = None;
    let mut consider = |candidate: &Value| {
        if !matches(candidate) { return; }
        let score = |v: &Value| extract(v, refs).as_object().map_or(0, Map::len);
        if best.as_ref().map_or(true, |b| score(candidate) > score(b)) { best = Some(candidate.clone()); }
    };
    for entry in refs.values() { consider(entry); }
    fn walk(value: &Value, visit: &mut dyn FnMut(&Value)) {
        match value {
            Value::Object(map) => { visit(value); for child in map.values() { walk(child, visit) } }
            Value::Array(items) => for item in items { walk(item, visit) },
            _ => {}
        }
    }
    walk(data, &mut consider);
    best
}

fn names(value: Option<&Value>, refs: &HashMap<String, Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in value.and_then(Value::as_array).into_iter().flatten() {
        let item = resolve(item, refs);
        let name = item.as_str().map(String::from)
            .or_else(|| item.get("name").and_then(Value::as_str).map(String::from))
            .or_else(|| item.pointer("/metadata/names/name").and_then(Value::as_str).map(String::from));
        if let Some(name) = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
            if !out.iter().any(|known| known.eq_ignore_ascii_case(&name)) { out.push(name); }
        }
    }
    out
}

/// The editor's fields from an IGN object: description, developers, publishers, genres and the
/// earliest release date (YYYY-MM-DD). Missing fields are left out.
pub fn extract(object: &Value, refs: &HashMap<String, Value>) -> Value {
    let object = resolve(object, refs);
    let mut out = Map::new();
    let metadata = object.get("metadata").map(|m| resolve(m, refs));
    let descriptions = metadata.and_then(|m| m.get("descriptions")).map(|d| resolve(d, refs));
    let description = descriptions.and_then(|d| ["long", "short"].iter().find_map(|k| d.get(*k).and_then(Value::as_str).map(plain).filter(|t| !t.is_empty())));
    if let Some(text) = description { out.insert("description".into(), json!(text)); }
    let image = |item: &Value| {
        let item = resolve(item, refs);
        item.as_str().or_else(|| item.get("url").and_then(Value::as_str))
            .and_then(|url| ign_asset(url, "ignimgs.com")).map(|url| url.to_string())
    };
    if let Some(cover) = object.get("primaryImage").and_then(image) { out.insert("cover".into(), json!(cover)); }
    let screenshots: Vec<_> = object.get("screenshots").and_then(Value::as_array).into_iter().flatten()
        .filter_map(image).take(16).collect();
    if !screenshots.is_empty() { out.insert("screenshots".into(), json!(screenshots)); }
    for (key, field) in [("producers", "developers"), ("developers", "developers"), ("publishers", "publishers"), ("genres", "genres")] {
        let list = names(object.get(key), refs);
        if !list.is_empty() && !out.contains_key(field) { out.insert(field.into(), json!(list)); }
    }
    let regions = object.get("objectRegions").and_then(Value::as_array).cloned().unwrap_or_default();
    let releases = || regions.iter().map(|r| resolve(r, refs))
        .flat_map(|r| r.get("releases").and_then(Value::as_array).into_iter().flatten())
        .map(|release| resolve(release, refs));
    let platform_names = |release: &Value| release.get("platformAttributes").and_then(Value::as_array).into_iter().flatten()
        .flat_map(|platform| {
            let platform = resolve(platform, refs);
            [platform.get("name"), platform.get("slug")]
        }).flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
    let release_date = |release: &Value| release.get("date").and_then(Value::as_str).and_then(|date| date.get(..10))
        .filter(|date| date.as_bytes()[4] == b'-' && date.as_bytes()[7] == b'-').map(str::to_owned);
    let mut platforms = std::collections::BTreeSet::new();
    let mut dates = std::collections::BTreeMap::<&str, String>::new();
    for release in releases() {
        let date = release_date(release);
        for platform in platform_names(release) {
            if let Some((id, date)) = crate::emulation_metadata::exact_console(&platform).zip(date.as_ref()) {
                if dates.get(id).is_none_or(|previous| date < previous) { dates.insert(id, date.clone()); }
            }
            platforms.insert(platform);
        }
    }
    if !platforms.is_empty() { out.insert("catalogPlatforms".into(), json!(platforms)); }
    if !dates.is_empty() { out.insert("catalogPlatformDates".into(), json!(dates)); }
    let date = releases().filter_map(release_date).min();
    if let Some(date) = date { out.insert("releaseDate".into(), json!(date)); }
    Value::Object(out)
}

/// Text without HTML tags and entities, paragraphs kept as blank lines.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for c in text.chars() {
        match c {
            '<' => { in_tag = true; tag.clear(); }
            '>' if in_tag => {
                in_tag = false;
                let name = tag.trim_start_matches('/').split_whitespace().next().unwrap_or("").to_ascii_lowercase();
                if matches!(name.as_str(), "p" | "br" | "div" | "li") && !out.ends_with("\n\n") && !out.is_empty() { out.push_str("\n\n"); }
            }
            _ if in_tag => tag.push(c),
            _ => out.push(c),
        }
    }
    let out = out.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'").replace("&apos;", "'")
        .replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").replace("&rsquo;", "’").replace("&lsquo;", "‘")
        .replace("&ldquo;", "“").replace("&rdquo;", "”").replace("&mdash;", "—").replace("&ndash;", "–").replace("&hellip;", "…");
    out.split("\n\n").map(|p| p.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailer_checks_its_own_primary_game() {
        let data = json!({"props":{"pageProps":{"page":{"title":"Forza Horizon Launch Trailer",
            "schema":{"thumbnailUrl":"https://assets1.ignimgs.com/vid/frame.jpg"},
            "video":{"content":{"primaryObject":{"slug":"forza-horizon"},"contentCategory":{"name":"Trailer"}},
            "assets":[{"url":"https://assets14.ign.com/videos/720.mp4","width":1280},
            {"url":"https://assets14.ign.com/videos/1080.mp4","width":1920},
            {"url":"https://ign.com.evil.invalid/videos/not-ign.mp4","width":1920}]}}}}});
        let html = format!("<script id=\"__NEXT_DATA__\" type=\"application/json\">{data}</script>");
        assert_eq!(video_details(&html, "forza-horizon").unwrap()["url"], "https://assets14.ign.com/videos/1080.mp4");
        assert!(video_details(&html, "forza-horizon-6").is_none());
    }

    #[test]
    fn trailer_listing_keeps_the_games_links_and_leaves_sequels_to_the_page_check() {
        // The links of ign.com/games/forza-horizon/trailers, as read on 2 December 2026.
        let listing = ["forza-horizon-6-official-reveal-trailer-tgs-2025", "forza-horizon-1000-club-trailer",
            "forza-horizon-april-car-pack-preview", "forza-horizon-rally-expansion-trailer", "forza-horizon-launch-trailer",
            "forza-horizon-launch-trailer", "gran-turismo-7-trailer", "forza-horizon-trailer-e3-2012", "../etc"]
            .map(|link| format!("<a href=\"/videos/{link}\">x</a>")).join("\n");
        let links = trailer_links(&listing, "forza-horizon");
        assert_eq!(links, ["forza-horizon-launch-trailer", "forza-horizon-6-official-reveal-trailer-tgs-2025",
            "forza-horizon-1000-club-trailer", "forza-horizon-rally-expansion-trailer",
            "forza-horizon-april-car-pack-preview", "forza-horizon-trailer-e3-2012"]);
        // The sequel's page names its own game, and a gameplay video is no trailer: neither is used.
        let page = |game: &str, category: &str| format!("<script id=\"__NEXT_DATA__\" type=\"application/json\">{}</script>",
            json!({"props":{"pageProps":{"page":{"title":"T","video":{"content":{"primaryObject":{"url":format!("/games/{game}")},
                "contentCategory":{"name":category}},"assets":[{"url":"https://assets14.ign.com/videos/a.mp4","width":1280}]}}}}}));
        assert!(video_details(&page("forza-horizon-6", "Trailer"), "forza-horizon").is_none());
        assert!(video_details(&page("forza-horizon", "Gameplay"), "forza-horizon").is_some());
        assert!(video_details(&page("forza-horizon", "News"), "forza-horizon").is_none());
        assert_eq!(video_details(&page("forza-horizon", "Trailer"), "forza-horizon").unwrap()["url"], "https://assets14.ign.com/videos/a.mp4");
    }

    #[test]
    fn search_hits_carry_slug_year_and_fields() {
        let objects = vec![
            json!({"id":"a","url":"/games/dirt-5","metadata":{"names":{"name":"DIRT 5"},"descriptions":{"short":"Rally <b>racing</b> &amp; more."}},
                   "producers":[{"name":"Codemasters"}],"publishers":[{"name":"Codemasters"}],"genres":[{"name":"Racing"}],
                   "objectRegions":[{"releases":[{"date":"2020-11-06T00:00:00Z"},{"date":"2020-11-12"}]}]}),
            json!({"id":"b","url":"/games/dirt-5","name":"duplicate"}),
            json!({"id":"c","url":"https://evil.example/x","name":"No slug"}),
        ];
        let hits = hits(&objects);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].slug, "dirt-5");
        assert_eq!(hits[0].year, Some(2020));
        assert_eq!(hits[0].details, json!({"description":"Rally racing & more.","developers":["Codemasters"],"publishers":["Codemasters"],"genres":["Racing"],"releaseDate":"2020-11-06"}));
    }

    #[test]
    fn page_details_follow_apollo_refs() {
        let data = json!({"props":{"apolloState":{
            "Object:1":{"__typename":"Object","url":"/games/dirt-5","metadata":{"names":{"name":"DIRT 5"},"descriptions":{"long":"<p>First.</p><p>Second&nbsp;line.</p>"}},
                "producers":[{"__ref":"Attribute:cm"}],"publishers":[{"__ref":"Attribute:cm"}],"genres":[{"__ref":"Attribute:race"},{"__ref":"Attribute:race"}],
                "objectRegions":[{"__ref":"ObjectRegion:eu"}]},
            "Attribute:cm":{"name":"Codemasters"},"Attribute:race":{"name":"Racing"},
            "ObjectRegion:eu":{"releases":[{"date":"2020-11-06"},{"date":null,"timeframeYear":2021}]}
        }}});
        let html = format!("<html><script id=\"__NEXT_DATA__\" type=\"application/json\">{data}</script></html>");
        let found = page_details(&html, "dirt-5").unwrap();
        assert_eq!(found["description"], "First.\n\nSecond line.");
        assert_eq!(found["genres"], json!(["Racing"]));
        assert_eq!(found["developers"], json!(["Codemasters"]));
        assert_eq!(found["releaseDate"], "2020-11-06");
        assert!(page_details("<html></html>", "dirt-5").is_none());
        assert!(!valid_slug("../etc"));
    }
}
