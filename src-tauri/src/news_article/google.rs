//! Google News article links (`news.google.com/rss/articles/<id>`) lead to the publisher only through a script
//! on Google's page. The address can be asked for without a browser, the way that script does: older ids carry
//! it in their own base64 payload; newer ones (`AU_yqL…`) need the signature and timestamp of the article page
//! and one `batchexecute` call («garturlreq»). Any failure only means the caller falls back to the hidden WebView.
use base64::Engine;
use std::time::Duration;
use tauri::Url;

/// The article id of a Google News link, if `url` is one.
pub fn article_id(url: &Url) -> Option<String> {
    if url.host_str() != Some("news.google.com") { return None; }
    let segments: Vec<&str> = url.path_segments()?.filter(|segment| !segment.is_empty()).collect();
    let id = match segments.as_slice() {
        ["rss", "articles", id] | ["articles", id] | ["read", id] => *id,
        _ => return None,
    };
    (id.len() <= 1024 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).then(|| id.to_owned())
}

/// Old-style ids: protobuf bytes with the address in the clear.
pub fn decode_offline(id: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(id.trim_end_matches('=')).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    if text.contains("AU_yqL") { return None; }
    let start = text.find("https://").or_else(|| text.find("http://"))?;
    let address: String = text[start..].chars().take_while(|c| c.is_ascii_graphic()).collect();
    publisher_url(&address)
}

fn publisher_url(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    let host = url.host_str()?;
    (matches!(url.scheme(), "https" | "http") && !host.ends_with("google.com") && url.username().is_empty())
        .then(|| { let mut url = url; let _ = url.set_scheme("https"); url.to_string() })
}

/// `data-n-a-sg` (signature) and `data-n-a-ts` (timestamp) of Google's article page.
pub fn signature(html: &str) -> Option<(String, String)> {
    let value = |name: &str| -> Option<String> {
        let start = html.find(name)? + name.len();
        let rest = html[start..].trim_start().strip_prefix('=')?.trim_start();
        let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let end = rest[1..].find(quote)?;
        Some(rest[1..1 + end].to_owned())
    };
    let signature = value("data-n-a-sg")?;
    let timestamp = value("data-n-a-ts")?;
    (!signature.is_empty() && timestamp.chars().all(|c| c.is_ascii_digit()) && !timestamp.is_empty()).then_some((signature, timestamp))
}

/// The form body of the `batchexecute` request.
pub fn request_body(id: &str, timestamp: &str, signature: &str) -> String {
    let inner = format!(
        r#"["garturlreq",[["X","X",["X","X"],null,null,1,1,"US:en",null,1,null,null,null,null,null,0,1],"X","X",1,[1,1,1],1,1,null,0,0,null,0],{},{},{}]"#,
        serde_json::Value::from(id), timestamp, serde_json::Value::from(signature));
    let request = serde_json::json!([[["Fbv4je", inner, null, "generic"]]]).to_string();
    format!("f.req={}", percent_encoding::utf8_percent_encode(&request, percent_encoding::NON_ALPHANUMERIC))
}

/// The publisher's address in a `batchexecute` answer: `)]}'` and length lines around
/// `[["wrb.fr","Fbv4je","[\"garturlres\",\"https://…\",1]",…]]`.
pub fn parse_response(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with('[') || !line.contains("garturlres") { continue; }
        let Ok(serde_json::Value::Array(entries)) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        for entry in entries {
            let Some(payload) = entry.get(2).and_then(|value| value.as_str()) else { continue };
            let Ok(inner) = serde_json::from_str::<serde_json::Value>(payload) else { continue };
            if inner.get(0).and_then(|value| value.as_str()) != Some("garturlres") { continue; }
            if let Some(address) = inner.get(1).and_then(|value| value.as_str()).and_then(publisher_url) { return Some(address); }
        }
    }
    None
}

fn http() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| reqwest::Client::builder()
        .timeout(Duration::from_secs(10)).https_only(true)
        .user_agent("Aster/0.1 (Windows game launcher)")
        .redirect(reqwest::redirect::Policy::limited(3))
        .build().expect("HTTPS client"))
}

/// The publisher's address of a Google News article link, without a browser.
pub async fn resolve(url: &Url) -> Option<String> {
    let id = article_id(url)?;
    if let Some(address) = decode_offline(&id) { return Some(address); }
    let page = crate::aster_services::aster_public_data(format!("https://news.google.com/rss/articles/{id}")).await.ok()?;
    let (signature, timestamp) = signature(&page)?;
    let answer = http().post("https://news.google.com/_/DotsSplashUi/data/batchexecute")
        .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded;charset=UTF-8")
        .body(request_body(&id, &timestamp, &signature))
        .send().await.ok()?.error_for_status().ok()?;
    let text = answer.text().await.ok()?;
    if text.len() > 512 * 1024 { return None; }
    parse_response(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_google_article_links() {
        let url = Url::parse("https://news.google.com/rss/articles/CBMi7wFBVV95cUxPcWpz?oc=5").unwrap();
        assert_eq!(article_id(&url).as_deref(), Some("CBMi7wFBVV95cUxPcWpz"));
        assert!(article_id(&Url::parse("https://www.eurosport.it/tennis/x_sto1/story.shtml").unwrap()).is_none());
        // An old-style id: the address is inside the payload.
        let payload = [b"\x08\x13\x22\x2f".as_slice(), b"https://www.eurosport.it/calcio/juve_sto123/story.shtml", b"\xd2\x01\x00"].concat();
        let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload);
        assert_eq!(decode_offline(&id).as_deref(), Some("https://www.eurosport.it/calcio/juve_sto123/story.shtml"));
        let new_style = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b"\x08\x13\x22\xefAU_yqLOqjsiwNlay");
        assert!(decode_offline(&new_style).is_none());
    }

    #[test]
    fn reads_signature_and_answer() {
        let page = r#"<c-wiz><div jscontroller="aLI87" data-n-a-id="CBMi" data-n-a-ts="1764600000" data-n-a-sg="AZ5r3eQ_sig-1"></div></c-wiz>"#;
        assert_eq!(signature(page), Some(("AZ5r3eQ_sig-1".into(), "1764600000".into())));
        let body = request_body("CBMi", "1764600000", "AZ5r3eQ_sig-1");
        assert!(body.starts_with("f.req=%5B%5B%5B%22Fbv4je%22"));
        let answer = ")]}'\n\n123\n[[\"wrb.fr\",\"Fbv4je\",\"[\\\"garturlres\\\",\\\"https://www.eurosport.it/tennis/sinner_sto23360526/story.shtml\\\",1]\",null,null,null,\"generic\"],[\"di\",42]]\n25\n[[\"e\",4,null,null,155]]\n";
        assert_eq!(parse_response(answer).as_deref(), Some("https://www.eurosport.it/tennis/sinner_sto23360526/story.shtml"));
        assert!(parse_response(")]}'\n\n[[\"wrb.fr\",\"Fbv4je\",null]]").is_none());
    }
}
