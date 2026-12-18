//! The PlayStation Store as a source for a game's association and metadata. The search is the
//! artwork source's (`artwork_providers::playstation_search`); the details come from the store
//! page, whose embedded JSON (Apollo cache) holds the concept or product. The store publishes no
//! critic score; the star rating (0–5) becomes the user score (0–100).

use serde_json::{json, Map, Value};

const UNAVAILABLE: &str = "PlayStation Store unavailable";
const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 100 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// The page's fields for `id` (a concept id, all digits, or a product id), in `language` like "en-US".
pub async fn details(id: &str, language: &str) -> Result<Value, String> {
    if !valid_id(id) { return Err(UNAVAILABLE.into()); }
    let route = if id.bytes().all(|b| b.is_ascii_digit()) { "concept" } else { "product" };
    let locale = language.to_ascii_lowercase();
    let http = reqwest::Client::builder().user_agent(AGENT).timeout(std::time::Duration::from_secs(12))
        .build().map_err(|_| UNAVAILABLE.to_string())?;
    let response = http.get(format!("https://store.playstation.com/{locale}/{route}/{id}"))
        .header("Accept", "text/html").header("Accept-Language", language)
        .send().await.map_err(|_| UNAVAILABLE.to_string())?;
    if !response.status().is_success() { return Err(UNAVAILABLE.into()); }
    let html = response.text().await.map_err(|_| UNAVAILABLE.to_string())?;
    page_details(&html, id).ok_or_else(|| UNAVAILABLE.into())
}

/// Every JSON script on the page, searched for the object with this id; the one with the most
/// fields wins, and fields only another copy of it has are added.
pub fn page_details(html: &str, id: &str) -> Option<Value> {
    let mut objects = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<script") {
        let after = &rest[start..];
        let Some(open) = after.find('>') else { break };
        let tag = &after[..open];
        let body_start = open + 1;
        let Some(close) = after[body_start..].find("</script>") else { break };
        let body = &after[body_start..body_start + close];
        if tag.contains("application/json") || tag.contains("__NEXT_DATA__") {
            if let Ok(value) = serde_json::from_str::<Value>(body.trim()) { collect(&value, id, &mut objects); }
        }
        rest = &after[body_start + close..];
    }
    let mut out = Map::new();
    let mut ranked: Vec<Value> = objects.iter().map(extract).collect();
    ranked.sort_by_key(|found| std::cmp::Reverse(found.as_object().map_or(0, Map::len)));
    for found in ranked {
        for (key, value) in found.as_object().into_iter().flatten() {
            out.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

fn collect(value: &Value, id: &str, out: &mut Vec<Value>) {
    match value {
        Value::Object(map) => {
            let own = ["id", "conceptId", "productId"].iter().any(|key| map.get(*key).and_then(Value::as_str) == Some(id))
                || map.get("id").and_then(Value::as_u64).is_some_and(|n| n.to_string() == id);
            if own && map.contains_key("name") { out.push(value.clone()); }
            for child in map.values() { collect(child, id, out); }
        }
        Value::Array(items) => for item in items { collect(item, id, out) },
        _ => {}
    }
}

fn texts(value: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |text: &str| {
        let text = text.trim();
        if !text.is_empty() && !out.iter().any(|known| known.eq_ignore_ascii_case(text)) { out.push(text.to_owned()); }
    };
    match value {
        Some(Value::String(text)) => push(text),
        Some(Value::Array(items)) => for item in items {
            if let Some(text) = item.as_str().or_else(|| ["value", "name", "localizedName"].iter().find_map(|k| item.get(*k)?.as_str())) { push(text) }
        },
        _ => {}
    }
    out
}

fn date(value: Option<&Value>) -> Option<String> {
    let text = value.and_then(|v| v.as_str().or_else(|| v.get("value")?.as_str()))?;
    let day: String = text.chars().take(10).collect();
    (day.len() == 10 && day.as_bytes()[4] == b'-' && day.as_bytes()[7] == b'-').then_some(day)
}

/// The metadata fields of a store concept or product; missing ones are left out.
pub fn extract(object: &Value) -> Value {
    let mut out = Map::new();
    let descriptions = object.get("descriptions").and_then(Value::as_array).cloned().unwrap_or_default();
    let description = ["LONG", "SHORT"].iter().find_map(|kind| descriptions.iter()
        .find(|d| d.get("type").and_then(Value::as_str).is_some_and(|t| t.eq_ignore_ascii_case(kind)))
        .and_then(|d| d.get("value")?.as_str()).map(plain).filter(|t| !t.is_empty()))
        .or_else(|| ["longDescription", "description"].iter().find_map(|k| object.get(*k)?.as_str()).map(plain).filter(|t| !t.is_empty()));
    if let Some(text) = description { out.insert("description".into(), json!(text)); }
    let genres = texts(object.get("localizedGenres").or_else(|| object.get("genres")));
    if !genres.is_empty() { out.insert("genres".into(), json!(genres)); }
    let publishers = texts(object.get("publisherName").or_else(|| object.get("publisher")));
    if !publishers.is_empty() { out.insert("publishers".into(), json!(publishers)); }
    let developers = texts(object.get("developerName").or_else(|| object.get("developer")));
    if !developers.is_empty() { out.insert("developers".into(), json!(developers)); }
    if let Some(day) = date(object.get("releaseDate")) { out.insert("releaseDate".into(), json!(day)); }
    let stars = object.pointer("/starRating/averageRating").and_then(Value::as_f64);
    if let Some(score) = stars.filter(|s| (0.0..=5.0).contains(s)) {
        out.insert("userScore".into(), json!((score * 20.0).round() as u8));
    }
    Value::Object(out)
}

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
                if matches!(name.as_str(), "p" | "br" | "br/" | "div" | "li") && !out.ends_with("\n\n") && !out.is_empty() { out.push_str("\n\n"); }
            }
            _ if in_tag => tag.push(c),
            _ => out.push(c),
        }
    }
    let out = out.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ");
    out.split("\n\n").map(|p| p.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_details_merge_copies_of_the_concept() {
        let cache = json!({"props":{"apolloState":{
            "Concept:10002694":{"id":"10002694","name":"Gran Turismo 7","publisherName":"Sony Interactive Entertainment",
                "releaseDate":{"type":"DAY_MONTH_YEAR","value":"2022-03-04T00:00:00Z"},"localizedGenres":[{"value":"Driving/Racing"},{"value":"Simulation"}],
                "descriptions":[{"type":"SHORT","value":"Short."},{"type":"LONG","value":"Long<br>text &amp; more"}]},
            "Other:1":{"id":"99","name":"Elsewhere","publisherName":"Nope"}
        }}});
        let rating = json!({"cache":{"Concept:10002694":{"conceptId":"10002694","name":"Gran Turismo 7","starRating":{"averageRating":4.53,"totalRatingsCount":1000}}}});
        let html = format!("<html><script id=\"__NEXT_DATA__\" type=\"application/json\">{cache}</script><script type=\"application/json\">{rating}</script><script>var x = 1;</script></html>");
        let found = page_details(&html, "10002694").unwrap();
        assert_eq!(found["description"], "Long\n\ntext & more");
        assert_eq!(found["genres"], json!(["Driving/Racing", "Simulation"]));
        assert_eq!(found["publishers"], json!(["Sony Interactive Entertainment"]));
        assert_eq!(found["releaseDate"], "2022-03-04");
        assert_eq!(found["userScore"], 91);
        assert!(page_details("<html></html>", "10002694").is_none());
        assert!(!valid_id("../x"));
    }
}
