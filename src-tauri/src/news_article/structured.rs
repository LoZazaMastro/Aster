//! The article as the publisher's own page data describes it. Pages built on Next.js, Apollo or similar
//! (Eurosport among them) ship the story in a script — `__NEXT_DATA__`, a normalized Apollo cache, React
//! Server Component chunks or JSON-LD — as a tree of typed rich-text nodes (paragraph, heading, picture,
//! quote, embed…), while the rendered markup mixes it with navigation, ad slots and related-story rails.
//! This reads that tree: title, lead, hero picture, author and date of the story, and its body as reader
//! blocks. Nothing is fetched and nothing runs: it only parses the HTML the reader already has.
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

const MAX_BLOCKS: usize = 400;
const MAX_IMAGES: usize = 24;
/// Work limit for one page (nodes visited while searching and converting), whatever the size of its data.
const MAX_NODES: usize = 4_000_000;

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Block {
    Paragraph { text: String },
    Heading { text: String },
    Quote { text: String, #[serde(skip_serializing_if = "Option::is_none")] cite: Option<String> },
    List { items: Vec<String>, ordered: bool },
    Image { url: String, #[serde(skip_serializing_if = "Option::is_none")] alt: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] caption: Option<String> },
    /// Addresses the embed may be recognised by, best first; the reader keeps the first it can show.
    Embed { urls: Vec<String> },
}

#[derive(Serialize, Debug, Default, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StructuredArticle {
    #[serde(skip_serializing_if = "Option::is_none")] pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub lead: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub hero: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub author: Option<String>,
    /// ISO 8601 or another date string as the page gives it.
    #[serde(skip_serializing_if = "Option::is_none")] pub published: Option<String>,
    /// Epoch milliseconds, when the page gives the date as a number.
    #[serde(skip_serializing_if = "Option::is_none")] pub published_ms: Option<f64>,
    pub blocks: Vec<Block>,
    /// The body as an HTML string, when the page data stores it that way (the reader parses it).
    #[serde(skip_serializing_if = "Option::is_none")] pub body_html: Option<String>,
}

// ——— Scripts and meta tags ————————————————————————————————————————————————————————————————————————

struct Script<'a> { attrs: &'a str, body: &'a str }

fn scripts(html: &str) -> Vec<Script<'_>> {
    let lower = html.to_ascii_lowercase();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = lower[at..].find("<script").map(|offset| at + offset) {
        let Some(open_end) = lower[start..].find('>').map(|offset| start + offset) else { break };
        let Some(close) = lower[open_end..].find("</script").map(|offset| open_end + offset) else { break };
        found.push(Script { attrs: &html[start + 7..open_end], body: &html[open_end + 1..close] });
        at = close + 8;
        if found.len() >= 600 { break; }
    }
    found
}

/// The value of one attribute in a tag's attribute text (`name="value"`, `name='value'` or bare).
fn attribute<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let lower = attrs.to_ascii_lowercase();
    let mut at = 0;
    while let Some(found) = lower[at..].find(name).map(|offset| at + offset) {
        at = found + name.len();
        let before = lower[..found].chars().next_back();
        if before.is_some_and(|c| !c.is_whitespace()) { continue; }
        let rest = lower[at..].trim_start();
        if !rest.starts_with('=') { continue; }
        let value_at = attrs.len() - rest.len() + 1;
        let value = attrs[value_at..].trim_start();
        let start = attrs.len() - value.len();
        return match value.chars().next() {
            Some(quote @ ('"' | '\'')) => attrs[start + 1..].find(quote).map(|end| &attrs[start + 1..start + 1 + end]),
            Some(_) => Some(value.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or_default()),
            None => None,
        };
    }
    None
}

fn meta_tags(html: &str) -> HashMap<String, String> {
    let lower = html.to_ascii_lowercase();
    let end = lower.find("</head>").unwrap_or(lower.len().min(400_000));
    let mut tags = HashMap::new();
    let mut at = 0;
    while let Some(start) = lower[at..end].find("<meta").map(|offset| at + offset) {
        let Some(close) = lower[start..].find('>').map(|offset| start + offset) else { break };
        let attrs = &html[start + 5..close];
        at = close;
        let key = attribute(attrs, "property").or_else(|| attribute(attrs, "name")).or_else(|| attribute(attrs, "itemprop"));
        if let (Some(key), Some(content)) = (key, attribute(attrs, "content")) {
            tags.entry(key.to_ascii_lowercase()).or_insert_with(|| content.to_owned());
        }
    }
    tags
}

/// The first JSON value at `text` (an object or array literal followed by anything: `;`, more script).
fn json_at(text: &str) -> Option<Value> {
    serde_json::Deserializer::from_str(text).into_iter::<Value>().next()?.ok()
}

/// `window.__APOLLO_STATE__ = {...}` or `= JSON.parse("...")` after a marker.
fn assigned_json(body: &str, marker: &str) -> Option<Value> {
    let after = &body[body.find(marker)? + marker.len()..];
    let after = after.trim_start().trim_start_matches(['"', '\'', ']']).trim_start();
    let after = after.strip_prefix('=')?.trim_start();
    if let Some(literal) = after.strip_prefix("JSON.parse(") {
        let text: String = serde_json::Deserializer::from_str(literal.trim_start()).into_iter::<String>().next()?.ok()?;
        return serde_json::from_str(&text).ok();
    }
    if after.starts_with('{') || after.starts_with('[') { json_at(after) } else { None }
}

const STATE_MARKERS: [&str; 6] = ["__APOLLO_STATE__", "__INITIAL_STATE__", "__PRELOADED_STATE__", "__INITIAL_DATA__", "__DATA__", "__STATE__"];

/// Every JSON document in the page's scripts.
fn page_data(html: &str) -> (Vec<Value>, Vec<Value>) {
    let mut data = Vec::new();
    let mut linked = Vec::new();
    let mut flight = String::new();
    for script in scripts(html) {
        let kind = attribute(script.attrs, "type").unwrap_or_default().to_ascii_lowercase();
        let body = script.body.trim();
        if body.is_empty() || body.len() > 6 * 1024 * 1024 { continue; }
        if kind == "application/ld+json" {
            if let Ok(value) = serde_json::from_str::<Value>(body) { linked.push(value); }
        } else if kind == "application/json" || attribute(script.attrs, "id") == Some("__NEXT_DATA__") {
            if let Ok(value) = serde_json::from_str::<Value>(body) { data.push(value); }
        } else if body.contains("self.__next_f.push(") {
            // React Server Components: string chunks that together hold `id:JSON` lines.
            for piece in body.split("self.__next_f.push(").skip(1) {
                if let Some(Value::Array(parts)) = json_at(piece) {
                    if let Some(Value::String(chunk)) = parts.get(1) { flight.push_str(chunk); }
                }
            }
        } else if let Some(marker) = STATE_MARKERS.iter().find(|marker| body.contains(*marker)) {
            if let Some(value) = assigned_json(body, marker) { data.push(value); }
        }
    }
    for line in flight.lines() {
        let Some((id, rest)) = line.split_once(':') else { continue };
        if id.len() <= 6 && id.chars().all(|c| c.is_ascii_hexdigit()) && (rest.starts_with('{') || rest.starts_with('[')) {
            if let Ok(value) = serde_json::from_str::<Value>(rest) { data.push(value); }
        }
    }
    (data, linked)
}

// ——— Text ——————————————————————————————————————————————————————————————————————————————————————————

/// Tags out, whitespace folded. Entities are left to the reader, which decodes them.
pub fn clean_text(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut in_tag = false;
    let tagged = raw.contains('<') && raw.contains('>');
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if tagged && c == '<' && chars.peek().is_some_and(|next| next.is_ascii_alphabetic() || *next == '/' || *next == '!') {
            in_tag = true;
            text.push(' ');
        } else if in_tag {
            if c == '>' { in_tag = false; }
        } else {
            text.push(c);
        }
    }
    let folded = text.split_whitespace().collect::<Vec<_>>().join(" ");
    // A space the tag removal left before punctuation («Sinner , Alcaraz»).
    folded.replace(" ,", ",").replace(" .", ".").replace(" ;", ";").replace(" :", ":").replace("( ", "(").replace(" )", ")")
}

/// Letters and digits only, entities («&#x27;», «&amp;») left out: for comparing titles.
fn letters(text: &str) -> String {
    let mut out = String::new();
    let mut entity = false;
    for c in text.chars() {
        if c == '&' { entity = true; continue; }
        if entity { if c == ';' || c.is_whitespace() { entity = false; } continue; }
        if c.is_alphanumeric() { out.extend(c.to_lowercase()); }
    }
    out
}

// ——— Node types ————————————————————————————————————————————————————————————————————————————————————

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Kind { Unknown, Inline, Break, Paragraph, ListItem, List, Quote, Heading, Image, Embed, Skip }

const SOCIAL: [&str; 13] = ["tweet", "twitter", "instagram", "youtube", "tiktok", "facebook", "vimeo", "dailymotion", "bluesky", "threads", "oembed", "iframe", "social"];

/// «AdPlaceholder» → ad, placeholder; «related-stories» → related, stories.
fn words(raw: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut previous_lower = false;
    for c in raw.chars() {
        if !c.is_ascii_alphanumeric() { words.push(String::new()); previous_lower = false; continue; }
        if c.is_ascii_uppercase() && previous_lower { words.push(String::new()); }
        previous_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        words.last_mut().unwrap().push(c.to_ascii_lowercase());
    }
    words.retain(|word| !word.is_empty());
    words
}

fn classify(raw: &str) -> Kind {
    let tokens = words(raw);
    let t: String = tokens.concat();
    if t.is_empty() { return Kind::Unknown; }
    if SOCIAL.iter().any(|name| t.contains(name)) || t.contains("embed") || t.contains("video") { return Kind::Embed; }
    let skip = ["advert", "related", "teaser", "recommend", "readalso", "readmore", "leggianche", "newsletter", "promo", "sponsor",
        "outbrain", "taboola", "banner", "card", "widget", "poll", "betting", "odds", "cta", "subscribe", "paywall", "share"];
    if skip.iter().any(|word| t.contains(word))
        || tokens.iter().any(|token| matches!(token.as_str(), "ad" | "ads" | "adv" | "adslot" | "adunit" | "adblock" | "dfp" | "mpu" | "gpt")) {
        return Kind::Skip;
    }
    // A story or article object is a whole document (a related story, the page's own story), not a body node.
    if (t.contains("story") || t.contains("article") || t.contains("post")) && !t.contains("body") && !t.contains("content") && !t.contains("paragraph") {
        return Kind::Skip;
    }
    if matches!(t.as_str(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "title")
        || ["heading", "subtitle", "subheading", "intertitle", "crosshead", "subhead", "header"].iter().any(|word| t.contains(word)) {
        return Kind::Heading;
    }
    if t.contains("quote") || t.contains("citation") { return Kind::Quote; }
    if matches!(t.as_str(), "li" | "listitem" | "listitemnode") { return Kind::ListItem; }
    if matches!(t.as_str(), "ul" | "ol") || t.ends_with("list") || t.ends_with("listnode") { return Kind::List; }
    if ["picture", "image", "photo", "figure", "img", "gallery"].iter().any(|word| t.contains(word)) { return Kind::Image; }
    if matches!(t.as_str(), "break" | "br" | "linebreak" | "hardbreak" | "softbreak" | "breaknode") { return Kind::Break; }
    if t == "p" || t.contains("paragraph") || t == "textblock" { return Kind::Paragraph; }
    if matches!(t.as_str(), "text" | "textnode" | "span" | "bold" | "italic" | "strong" | "em" | "emphasis" | "underline" | "mark" | "code" | "anchor" | "a" | "strike")
        || t.contains("link") {
        return Kind::Inline;
    }
    Kind::Unknown
}

const TYPE_FIELDS: [&str; 8] = ["type", "nodeType", "_type", "blockType", "kind", "tagName", "tag", "__typename"];
const CHILD_FIELDS: [&str; 7] = ["content", "children", "nodes", "elements", "items", "blocks", "value"];
const CHILD_SUFFIXES: [&str; 8] = ["contents", "content", "children", "nodes", "elements", "items", "blocks", "paragraphs"];
const TEXT_FIELDS: [&str; 6] = ["content", "text", "value", "textContent", "plainText", "html"];

fn kind_of(object: &Map<String, Value>) -> Kind {
    TYPE_FIELDS.iter().filter_map(|field| object.get(*field)?.as_str()).map(classify).max().unwrap_or(Kind::Unknown)
}
fn typed(object: &Map<String, Value>) -> bool {
    TYPE_FIELDS.iter().any(|field| object.get(*field).is_some_and(Value::is_string))
}

fn string_field<'a>(object: &'a Map<String, Value>, names: &[&str]) -> Option<&'a str> {
    names.iter().filter_map(|name| object.get(*name)?.as_str()).map(str::trim).find(|text| !text.is_empty())
}

// ——— Reading the tree ——————————————————————————————————————————————————————————————————————————————

struct Reader<'a> {
    /// A normalized Apollo cache: `Type:id` → entity, for `{ "__ref": "Type:id" }` links.
    cache: HashMap<&'a str, &'a Value>,
    site: String,
    nodes: std::cell::Cell<usize>,
}

fn reference(value: &Value) -> Option<&str> {
    let object = value.as_object()?;
    if let Some(key) = object.get("__ref").and_then(Value::as_str) { return Some(key); }
    if object.get("type").and_then(Value::as_str) == Some("id") && object.contains_key("generated") {
        return object.get("id").and_then(Value::as_str);
    }
    None
}

fn site_of(url: &str) -> String {
    let host = url.split("://").nth(1).unwrap_or(url).split(['/', '?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    host.rsplit('.').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(".")
}

impl<'a> Reader<'a> {
    fn new(data: &'a [Value], url: &str) -> Self {
        let mut reader = Reader { cache: HashMap::new(), site: site_of(url), nodes: std::cell::Cell::new(0) };
        for value in data { reader.collect_cache(value, 0); }
        reader
    }

    /// Objects whose keys are mostly `Type:id` with typed entities as values.
    fn collect_cache(&mut self, value: &'a Value, depth: usize) {
        if depth > 8 { return; }
        match value {
            Value::Object(object) => {
                let entities = object.iter().filter(|(key, entry)| key.contains(':') && entry.is_object()).count();
                if entities >= 3 && entities * 2 >= object.len() {
                    for (key, entry) in object { if entry.is_object() { self.cache.insert(key.as_str(), entry); } }
                    if let Some(root) = object.get("ROOT_QUERY") { self.cache.insert("ROOT_QUERY", root); }
                    return;
                }
                for entry in object.values() { self.collect_cache(entry, depth + 1); }
            }
            Value::Array(items) => for entry in items.iter().take(200) { self.collect_cache(entry, depth + 1) },
            _ => {}
        }
    }

    fn resolve(&self, mut value: &'a Value) -> &'a Value {
        for _ in 0..6 {
            match reference(value).and_then(|key| self.cache.get(key)) {
                Some(entity) => value = entity,
                None => break,
            }
        }
        value
    }

    fn spend(&self) -> bool {
        let spent = self.nodes.get() + 1;
        self.nodes.set(spent);
        spent <= MAX_NODES
    }

    fn children(&self, object: &'a Map<String, Value>) -> Option<&'a Value> {
        let nested = |value: &&'a Value| value.is_array() || value.as_object().is_some_and(typed);
        CHILD_FIELDS.iter().filter_map(|field| object.get(*field)).map(|value| self.resolve(value)).find(nested).or_else(|| {
            // Named after the node («paragraphContents», «listItems», «quoteContent»).
            object.iter().filter(|(key, _)| {
                let key = key.to_ascii_lowercase();
                CHILD_SUFFIXES.iter().any(|suffix| key.ends_with(suffix))
            }).map(|(_, value)| self.resolve(value)).find(nested)
        })
    }

    /// The running text of an inline subtree.
    fn inline(&self, value: &'a Value, depth: usize) -> String {
        let value = self.resolve(value);
        if depth > 30 || !self.spend() { return String::new(); }
        match value {
            Value::String(text) => text.clone(),
            Value::Array(items) => {
                let mut text = String::new();
                for item in items {
                    let item = self.resolve(item);
                    let part = self.inline(item, depth + 1);
                    let block = item.as_object().is_some_and(|entry| matches!(kind_of(entry), Kind::Paragraph | Kind::Heading | Kind::ListItem));
                    if block && !text.is_empty() { text.push(' '); }
                    text.push_str(&part);
                }
                text
            }
            Value::Object(object) => match kind_of(object) {
                Kind::Skip | Kind::Image | Kind::Embed => String::new(),
                Kind::Break => " ".into(),
                // The text as written: the spaces at its ends separate it from the next run.
                _ => match TEXT_FIELDS.iter().filter_map(|field| object.get(*field)?.as_str()).find(|text| !text.trim().is_empty()) {
                    Some(text) => text.to_owned(),
                    None => self.children(object).map(|children| self.inline(children, depth + 1)).unwrap_or_default(),
                },
            },
            _ => String::new(),
        }
    }

    /// A paragraph that is only a link to another page of the site: an inline «read also» teaser.
    fn link_teaser(&self, object: &'a Map<String, Value>, text: &str) -> bool {
        let Some(Value::Array(children)) = self.children(object) else { return false };
        let parts: Vec<&Value> = children.iter().map(|child| self.resolve(child))
            .filter(|child| !child.as_str().is_some_and(|text| text.trim().is_empty())).collect();
        let [only] = parts.as_slice() else { return false };
        let Some(link) = only.as_object() else { return false };
        if kind_of(link) != Kind::Inline || !TYPE_FIELDS.iter().any(|field| link.get(*field).and_then(Value::as_str).is_some_and(|t| t.to_ascii_lowercase().contains("link"))) {
            return false;
        }
        let target = string_field(link, &["url", "href", "link", "path"]).unwrap_or_default();
        let internal = target.starts_with('/') || site_of(target) == self.site;
        internal && text.chars().count() < 200
    }

    fn image(&self, value: &'a Value) -> Option<Block> {
        let object = self.resolve(value).as_object()?;
        let url = self.image_url(self.resolve(value), 0)?;
        let alt = string_field(object, &["alt", "altText", "alternativeText", "alternateText"]).map(clean_text).filter(|text| !text.is_empty());
        let nested = ["picture", "image", "media", "asset"].iter().filter_map(|field| object.get(*field)).map(|value| self.resolve(value)).find_map(Value::as_object);
        let caption = string_field(object, &["caption", "legend", "description", "title"])
            .or_else(|| nested.and_then(|inner| string_field(inner, &["caption", "legend", "description", "title"])))
            .map(clean_text).filter(|text| !text.is_empty());
        Some(Block::Image { url, alt, caption })
    }

    /// The largest picture address in a picture object (renditions, formats, crops…).
    fn image_url(&self, value: &'a Value, depth: usize) -> Option<String> {
        let mut found: Vec<(u32, String)> = Vec::new();
        self.image_candidates(value, depth, &mut found);
        found.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        found.into_iter().map(|(_, url)| url).next()
    }

    fn image_candidates(&self, value: &'a Value, depth: usize, found: &mut Vec<(u32, String)>) {
        let value = self.resolve(value);
        if depth > 5 || found.len() > 40 { return; }
        match value {
            Value::String(text) => if let Some(url) = image_address(text) { found.push((width_hint(&url), url)); },
            Value::Array(items) => for item in items.iter().take(24) { self.image_candidates(item, depth + 1, found) },
            Value::Object(object) => {
                if depth > 0 && matches!(kind_of(object), Kind::Skip) { return; }
                let declared = ["width", "w"].iter().filter_map(|name| object.get(*name)?.as_u64()).next().unwrap_or(0) as u32;
                for (key, entry) in object {
                    let key = key.to_ascii_lowercase();
                    if matches!(key.as_str(), "author" | "authors" | "agency" | "logo" | "avatar" | "link" | "href" | "sport" | "competition") { continue; }
                    if let Value::String(text) = entry {
                        if !["url", "src", "uri", "original", "originalurl", "imageurl", "large", "full", "path", "source"].contains(&key.as_str()) && image_address(text).is_none() { continue; }
                        if let Some(url) = image_address(text) {
                            let hint = width_hint(&url).max(declared);
                            found.push((hint, url));
                        }
                    } else {
                        self.image_candidates(entry, depth + 1, found);
                    }
                }
            }
            _ => {}
        }
    }

    fn embed(&self, object: &'a Map<String, Value>) -> Option<Block> {
        let mut urls = Vec::new();
        let provider = TYPE_FIELDS.iter().chain(["provider", "network", "platform", "source"].iter())
            .filter_map(|field| object.get(*field)?.as_str()).collect::<Vec<_>>().join(" ").to_ascii_lowercase();
        for field in ["url", "href", "link", "embedUrl", "originalUrl", "permalink", "sourceUrl", "canonicalUrl", "src", "uri"] {
            if let Some(url) = object.get(field).and_then(Value::as_str).filter(|url| url.starts_with("https://") || url.starts_with("http://") || url.starts_with("//")) {
                urls.push(url.trim().to_owned());
            }
        }
        for field in ["tweetId", "statusId", "postId"] {
            if let Some(id) = object.get(field).and_then(|id| id.as_str().map(str::to_owned).or_else(|| id.as_u64().map(|n| n.to_string()))) {
                if id.chars().all(|c| c.is_ascii_digit()) && (provider.contains("tw") || provider.contains("x") || field == "tweetId") {
                    urls.push(format!("https://x.com/i/web/status/{id}"));
                }
            }
        }
        for field in ["videoId", "youtubeId", "youtubeVideoId"] {
            if let Some(id) = object.get(field).and_then(Value::as_str) {
                if (provider.contains("youtube") || field != "videoId") && id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                    urls.push(format!("https://www.youtube.com/watch?v={id}"));
                }
            }
        }
        for field in ["html", "code", "embedCode", "markup", "oembed"] {
            let Some(markup) = object.get(field).and_then(|value| value.as_str().or_else(|| value.get("html").and_then(Value::as_str))) else { continue };
            // The official snippets put the post's own link last: read the addresses backwards.
            let mut links: Vec<String> = markup.split(['"', '\'']).filter(|part| part.starts_with("https://") || part.starts_with("//")).map(|part| part.replace("&amp;", "&")).collect();
            links.reverse();
            urls.extend(links.into_iter().take(12));
        }
        // Nested payloads (`data`, `embed`, `post`) carry the address one level down.
        if urls.is_empty() {
            for field in ["data", "embed", "post", "media", "attributes", "payload"] {
                if let Some(Block::Embed { urls: inner }) = object.get(field).map(|value| self.resolve(value)).and_then(Value::as_object).and_then(|inner| self.embed(inner)) {
                    urls.extend(inner);
                }
            }
        }
        let mut seen = HashSet::new();
        urls.retain(|url| seen.insert(url.clone()));
        urls.truncate(16);
        (!urls.is_empty()).then_some(Block::Embed { urls })
    }

    fn push(out: &mut Vec<Block>, block: Block) {
        if out.len() >= MAX_BLOCKS { return; }
        if matches!(block, Block::Image { .. }) && out.iter().filter(|entry| matches!(entry, Block::Image { .. })).count() >= MAX_IMAGES { return; }
        out.push(block);
    }

    /// Body nodes in document order.
    fn blocks(&self, value: &'a Value, depth: usize, out: &mut Vec<Block>) {
        let value = self.resolve(value);
        if depth > 40 || out.len() >= MAX_BLOCKS || !self.spend() { return; }
        match value {
            Value::Array(items) => for item in items { self.blocks(item, depth + 1, out) },
            Value::String(text) if depth > 0 => {
                let text = clean_text(text);
                if !text.is_empty() { Self::push(out, Block::Paragraph { text }); }
            }
            Value::Object(object) => {
                let kind = kind_of(object);
                match kind {
                    Kind::Skip | Kind::Break => {}
                    Kind::Embed => if let Some(embed) = self.embed(object) { Self::push(out, embed) },
                    Kind::Heading => {
                        let text = clean_text(&self.inline(value, depth));
                        if !text.is_empty() { Self::push(out, Block::Heading { text }); }
                    }
                    Kind::Quote => {
                        let body = object.get("quote").or_else(|| object.get("text")).or_else(|| object.get("content")).or_else(|| object.get("children")).unwrap_or(value);
                        let text = clean_text(&self.inline(body, depth));
                        let cite = ["author", "source", "cite", "attribution", "citation", "by", "speaker"].iter()
                            .filter_map(|field| object.get(*field)).map(|value| self.resolve(value))
                            .find_map(|value| value.as_str().map(str::to_owned).or_else(|| value.as_object().and_then(person)))
                            .map(|text| clean_text(&text)).filter(|text| !text.is_empty());
                        if !text.is_empty() { Self::push(out, Block::Quote { text, cite }); }
                    }
                    Kind::List | Kind::ListItem => {
                        let ordered = TYPE_FIELDS.iter().filter_map(|field| object.get(*field)?.as_str())
                            .any(|t| { let t = t.to_ascii_lowercase(); (t.contains("ordered") && !t.contains("unordered")) || t == "ol" || t.contains("numbered") })
                            || object.get("ordered").and_then(Value::as_bool) == Some(true)
                            || object.get("listType").or_else(|| object.get("style")).and_then(Value::as_str).is_some_and(|style| style.contains("order") && !style.contains("unorder") || style.contains("number"));
                        let items: Vec<String> = match (kind, self.children(object)) {
                            (Kind::List, Some(Value::Array(entries))) => entries.iter().map(|entry| clean_text(&self.inline(entry, depth + 1))).filter(|text| !text.is_empty()).take(120).collect(),
                            _ => vec![clean_text(&self.inline(value, depth))].into_iter().filter(|text| !text.is_empty()).collect(),
                        };
                        if !items.is_empty() { Self::push(out, Block::List { items, ordered }); }
                    }
                    Kind::Image => match self.image(value) {
                        Some(image) => Self::push(out, image),
                        None => if let Some(children) = self.children(object) { self.blocks(children, depth + 1, out) },
                    },
                    Kind::Paragraph | Kind::Inline => {
                        let text = clean_text(&self.inline(value, depth));
                        if !text.is_empty() && !self.link_teaser(object, &text) { Self::push(out, Block::Paragraph { text }); }
                    }
                    Kind::Unknown => match self.children(object) {
                        Some(children) => self.blocks(children, depth + 1, out),
                        None if typed(object) => {
                            let text = clean_text(string_field(object, &["text", "content"]).unwrap_or_default());
                            if !text.is_empty() { Self::push(out, Block::Paragraph { text }); }
                        }
                        None => {}
                    },
                }
            }
            _ => {}
        }
    }
}

fn person(object: &Map<String, Value>) -> Option<String> {
    if let Some(name) = string_field(object, &["name", "fullName", "displayName", "title"]) { return Some(name.to_owned()); }
    let first = string_field(object, &["firstName", "firstname", "givenName"]).unwrap_or_default();
    let last = string_field(object, &["lastName", "lastname", "familyName"]).unwrap_or_default();
    let full = format!("{first} {last}").trim().to_owned();
    (!full.is_empty()).then_some(full)
}

fn image_address(text: &str) -> Option<String> {
    let text = text.trim();
    let absolute = if let Some(rest) = text.strip_prefix("//") { format!("https://{rest}") } else { text.to_owned() };
    if !(absolute.starts_with("https://") || absolute.starts_with("http://")) || absolute.len() > 2048 || absolute.contains(char::is_whitespace) { return None; }
    let lower = absolute.to_ascii_lowercase();
    let path = lower.split(['?', '#']).next().unwrap_or_default();
    let picture = [".jpg", ".jpeg", ".png", ".webp", ".avif", ".gif"].iter().any(|ext| path.ends_with(ext) || lower.contains(&format!("{ext}?")) || lower.contains(&format!("{ext}/")))
        || ["imgresizer", "/image", "/img", "/picture", "/photo", "format(", "/media/"].iter().any(|word| lower.contains(word));
    let furniture = ["logo", "favicon", "avatar", "sprite", "placeholder", "/icons/", "pixel"].iter().any(|word| path.rsplit('/').next().unwrap_or_default().contains(word) || path.contains(&format!("/{word}/")));
    (picture && !furniture && !path.ends_with(".svg")).then_some(absolute)
}

/// Width from resize parameters in the address: `/1200x0/`, `w=800`, `_800x450`.
fn width_hint(url: &str) -> u32 {
    let lower = url.to_ascii_lowercase();
    let mut best = 0;
    for piece in lower.split(['/', '_', '-', '?', '&', ',', '.', ':', '(', ')']) {
        if let Some((width, height)) = piece.split_once('x') {
            if let (Ok(width), true) = (width.parse::<u32>(), height.chars().all(|c| c.is_ascii_digit())) { best = best.max(width.min(4000)); }
        }
        for prefix in ["w=", "width=", "w_", "imwidth="] {
            if let Some(Ok(width)) = piece.strip_prefix(prefix).map(str::parse::<u32>) { best = best.max(width.min(4000)); }
        }
    }
    best
}

// ——— Choosing the story ————————————————————————————————————————————————————————————————————————————

struct Candidate<'a> { owner: Option<&'a Map<String, Value>>, blocks: Vec<Block>, html: Option<&'a str>, text: usize }

fn text_length(blocks: &[Block]) -> (usize, usize) {
    let mut length = 0;
    let mut paragraphs = 0;
    for block in blocks {
        match block {
            Block::Paragraph { text } => { length += text.chars().count(); paragraphs += 1; }
            Block::Heading { text } | Block::Quote { text, .. } => length += text.chars().count(),
            Block::List { items, .. } => length += items.iter().map(|item| item.chars().count()).sum::<usize>(),
            _ => {}
        }
    }
    (length, paragraphs)
}

fn html_text_length(html: &str) -> usize { clean_text(html).chars().count() }

const BODY_KEYS: [&str; 10] = ["body", "content", "blocks", "articleBody", "bodyBlocks", "richText", "document", "contentBody", "bodyHtml", "text"];

impl<'a> Reader<'a> {
    /// `owner` is the nearest object around `value` with a title: the story a body belongs to.
    fn find(&self, value: &'a Value, depth: usize, owner: Option<&'a Map<String, Value>>, seen: &mut HashSet<&'a str>, out: &mut Vec<Candidate<'a>>) {
        if depth > 40 || !self.spend() { return; }
        let value = match reference(value) {
            Some(target) => {
                if !seen.insert(target) { return; }
                self.resolve(value)
            }
            None => value,
        };
        match value {
            Value::Array(items) => {
                let typed_items = items.iter().filter(|item| self.resolve(item).as_object().is_some_and(typed)).count();
                if typed_items >= 2 && typed_items * 2 >= items.len() {
                    let mut blocks = Vec::new();
                    self.blocks(value, 1, &mut blocks);
                    let (text, paragraphs) = text_length(&blocks);
                    if (paragraphs >= 2 && text >= 300) || text >= 600 { out.push(Candidate { owner, blocks, html: None, text }); }
                }
                for item in items { self.find(item, depth + 1, owner, seen, out); }
            }
            Value::Object(object) => {
                let titled = ["title", "headline"].iter().any(|field| object.get(*field).is_some_and(|value| value.is_string() || value.is_array()));
                let owner = if titled { Some(object) } else { owner };
                for (field, entry) in object {
                    if let Value::String(text) = entry {
                        if BODY_KEYS.contains(&field.as_str()) && text.len() >= 400 && text.matches("<p").count() >= 3 {
                            out.push(Candidate { owner, blocks: Vec::new(), html: Some(text), text: html_text_length(text) });
                        }
                        continue;
                    }
                    self.find(entry, depth + 1, owner, seen, out);
                }
            }
            _ => {}
        }
    }
}

/// The story's own number in its address: Eurosport `…_sto23360526/story.shtml`, otherwise the longest run of
/// six or more digits in the path.
pub(super) fn article_id(url: &str) -> Option<String> {
    let path = url.split("://").nth(1).unwrap_or(url).split(['?', '#']).next().unwrap_or_default();
    path.split(|c: char| !c.is_ascii_digit()).filter(|run| run.len() >= 6).max_by_key(|run| run.len()).map(str::to_owned)
}

fn mentions(object: &Map<String, Value>, id: &str) -> bool {
    ["id", "databaseId", "storyId", "articleId", "url", "link", "canonicalUrl", "path", "slug", "href", "uri"].iter()
        .filter_map(|field| object.get(*field))
        .any(|value| match value {
            Value::String(text) => text.contains(id),
            Value::Number(number) => number.to_string() == id,
            _ => false,
        })
}

fn date_of(object: &Map<String, Value>) -> (Option<String>, Option<f64>) {
    for field in ["publicationTime", "publishedAt", "datePublished", "publishedTime", "publishDate", "publicationDate", "firstPublishedAt", "publishedDate", "date", "createdAt", "created"] {
        match object.get(field) {
            Some(Value::String(text)) if text.chars().any(|c| c.is_ascii_digit()) => return (Some(text.trim().to_owned()), None),
            Some(Value::Number(number)) => if let Some(value) = number.as_f64() {
                if value > 1e12 { return (None, Some(value)); }
                if value > 1e9 { return (None, Some(value * 1000.0)); }
            },
            _ => {}
        }
    }
    (None, None)
}

impl<'a> Reader<'a> {
    fn author(&self, object: &'a Map<String, Value>) -> Option<String> {
        for field in ["authors", "author", "byline", "writers", "signatures", "signature", "creators", "creator"] {
            let Some(value) = object.get(field).map(|value| self.resolve(value)) else { continue };
            let names: Vec<String> = match value {
                Value::String(text) => vec![text.clone()],
                Value::Object(entry) => person(entry).into_iter().collect(),
                Value::Array(entries) => entries.iter().take(6).map(|entry| self.resolve(entry)).filter_map(|entry| match entry {
                    Value::String(text) => Some(text.clone()),
                    Value::Object(entry) => person(entry),
                    _ => None,
                }).collect(),
                _ => Vec::new(),
            };
            let names: Vec<String> = names.iter().map(|name| clean_text(name)).filter(|name| !name.is_empty() && !name.contains("://")).collect();
            if !names.is_empty() { return Some(names.join(", ")); }
        }
        None
    }

    fn text_of(&self, value: &'a Value) -> Option<String> {
        let text = clean_text(&self.inline(value, 0));
        (!text.is_empty()).then_some(text)
    }

    fn fill(&self, article: &mut StructuredArticle, object: &'a Map<String, Value>) {
        if article.title.is_none() {
            article.title = ["title", "headline", "name"].iter().filter_map(|field| object.get(*field)).find_map(|value| self.text_of(value));
        }
        if article.lead.is_none() {
            article.lead = ["teaser", "lead", "standfirst", "chapo", "intro", "summary", "subtitle", "subheadline", "excerpt", "abstract", "description", "seoDescription"]
                .iter().filter_map(|field| object.get(*field)).find_map(|value| self.text_of(value)).filter(|lead| lead.chars().count() >= 20);
        }
        if article.hero.is_none() {
            article.hero = ["picture", "mainPicture", "heroImage", "image", "mainImage", "featuredImage", "cover", "coverImage", "illustration", "thumbnail", "media"]
                .iter().filter_map(|field| object.get(*field)).find_map(|value| self.image_url(value, 1));
        }
        if article.author.is_none() { article.author = self.author(object); }
        if article.published.is_none() && article.published_ms.is_none() {
            (article.published, article.published_ms) = date_of(object);
        }
    }
}

fn linked_article(value: &Value, depth: usize) -> Option<&Map<String, Value>> {
    if depth > 4 { return None; }
    match value {
        Value::Array(items) => items.iter().find_map(|item| linked_article(item, depth + 1)),
        Value::Object(object) => {
            let types: Vec<&str> = match object.get("@type") {
                Some(Value::String(kind)) => vec![kind],
                Some(Value::Array(kinds)) => kinds.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            if types.iter().any(|kind| kind.ends_with("Article") || *kind == "BlogPosting" || *kind == "Report") { return Some(object); }
            object.get("@graph").and_then(|graph| linked_article(graph, depth + 1))
                .or_else(|| object.get("mainEntity").and_then(|entity| linked_article(entity, depth + 1)))
        }
        _ => None,
    }
}

/// The story of the page at `url` from the page data in `html`. `None` when the page carries no data about it.
pub fn read(html: &str, url: &str) -> Option<StructuredArticle> {
    let (data, linked) = page_data(html);
    let reader = Reader::new(&data, url);
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    for value in &data { reader.find(value, 0, None, &mut seen, &mut candidates); }
    let meta = meta_tags(html);
    let id = article_id(url);
    let page_title = meta.get("og:title").map(|title| letters(&clean_text(title))).filter(|title| title.len() >= 12);
    let own = |candidate: &Candidate| candidate.owner.is_some_and(|owner| {
        id.as_deref().is_some_and(|id| mentions(owner, id))
            || page_title.as_deref().is_some_and(|page| ["title", "headline"].iter().filter_map(|field| owner.get(*field)?.as_str())
                .any(|title| { let title = letters(&clean_text(title)); title.len() >= 12 && (page.starts_with(&title) || title.starts_with(page)) }))
    });
    // The page's own story when it can be told apart from related ones; otherwise the longest body.
    if candidates.iter().any(&own) { candidates.retain(&own); }
    let best = candidates.into_iter().max_by_key(|candidate| candidate.text);

    let mut article = StructuredArticle::default();
    if let Some(best) = &best {
        if let Some(owner) = best.owner { reader.fill(&mut article, owner); }
        match best.html {
            Some(html) => article.body_html = Some(html.to_owned()),
            None => article.blocks = best.blocks.clone(),
        }
    }
    if let Some(object) = linked.iter().find_map(|value| linked_article(value, 0)) {
        if article.title.is_none() { article.title = string_field(object, &["headline", "name"]).map(clean_text); }
        if article.lead.is_none() { article.lead = string_field(object, &["description", "abstract"]).map(clean_text).filter(|lead| lead.chars().count() >= 20); }
        if article.hero.is_none() { article.hero = object.get("image").and_then(|image| reader.image_url(image, 1)); }
        if article.author.is_none() { article.author = reader.author(object); }
        if article.published.is_none() && article.published_ms.is_none() { (article.published, article.published_ms) = date_of(object); }
    }
    let tag = |names: &[&str]| names.iter().find_map(|name| meta.get(*name)).map(|value| clean_text(value)).filter(|value| !value.is_empty());
    article.title = article.title.or_else(|| tag(&["og:title", "twitter:title"]));
    article.lead = article.lead.or_else(|| tag(&["og:description", "description", "twitter:description"]).filter(|lead| lead.chars().count() >= 20));
    article.hero = article.hero.or_else(|| tag(&["og:image:secure_url", "og:image", "twitter:image", "twitter:image:src"]).and_then(|url| image_address(&url)));
    article.author = article.author.or_else(|| tag(&["author", "article:author"]).filter(|name| !name.contains("://")));
    if article.published.is_none() && article.published_ms.is_none() { article.published = tag(&["article:published_time", "datepublished", "date"]); }
    // A lead repeated as the first paragraph shows once.
    if let (Some(lead), Some(Block::Paragraph { text })) = (&article.lead, article.blocks.first()) {
        if letters(text) == letters(lead) { article.blocks.remove(0); }
    }
    let empty = article == StructuredArticle::default();
    (!empty).then_some(article)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from the shape of a Eurosport story page (www.eurosport.it/…_sto23360526/story.shtml): site
    /// navigation and ad slots in the markup, the story in `__NEXT_DATA__` as a normalized Apollo cache whose
    /// body is a list of typed nodes, with a related story (longer body) in the same cache.
    const EUROSPORT: &str = r##"<!DOCTYPE html><html lang="it"><head>
<title>Sinner e Alcaraz alle Olimpiadi di Los Angeles 2028? Cosa dice il regolamento ITF - Eurosport</title>
<meta property="og:title" content="Sinner e Alcaraz alle Olimpiadi di Los Angeles 2028? Cosa dice il regolamento ITF e perché c&#x27;entra la Coppa Davis">
<meta property="og:image" content="https://imgresizer.eurosport.com/unsafe/1200x0/filters:format(jpeg)/origin-imgresizer.eurosport.com/2026/11/30/sinner-social.jpg">
<meta property="og:description" content="Il regolamento olimpico lega la convocazione alla Coppa Davis.">
<script type="application/ld+json">{"@context":"https://schema.org","@type":"NewsArticle","headline":"Sinner e Alcaraz alle Olimpiadi di Los Angeles 2028?","datePublished":"2026-11-30T10:15:00Z","author":[{"@type":"Person","name":"Redazione Eurosport"}],"image":{"@type":"ImageObject","url":"https://imgresizer.eurosport.com/unsafe/1200x0/origin-imgresizer.eurosport.com/2026/11/30/ld.jpg"}}</script>
</head><body>
<nav class="navigation"><a href="/calcio/">Calcio</a><a href="/tennis/">Tennis</a></nav>
<div data-testid="ad-slot" class="AdSlot">Pubblicità</div>
<main><h1>Sinner e Alcaraz alle Olimpiadi di Los Angeles 2028?</h1><p>Rendered teaser only…</p></main>
<aside class="related"><a href="/tennis/altro_sto1/story.shtml">Altra storia</a></aside>
<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"initialApolloState":{
 "ROOT_QUERY":{"__typename":"Query","story({\"id\":\"23360526\"})":{"__ref":"Story:23360526"}},
 "Story:23360526":{"__typename":"Story","id":"sto23360526","databaseId":23360526,
   "title":"Sinner e Alcaraz alle Olimpiadi di Los Angeles 2028? Cosa dice il regolamento ITF e perché c'entra la Coppa Davis",
   "teaser":"Il regolamento olimpico lega la convocazione alla disponibilità per la Coppa Davis: ecco cosa rischiano i due campioni.",
   "publicationTime":"2026-11-30T10:15:00.000Z",
   "authors":[{"__ref":"Author:42"}],
   "picture":{"__ref":"Picture:1"},
   "body":[
     {"__typename":"Paragraph","content":[{"__typename":"Text","content":"Jannik "},{"__typename":"HyperLink","url":"https://www.eurosport.it/tennis/jannik-sinner_prs1.shtml","content":[{"__typename":"Text","content":"Sinner"}]},{"__typename":"Text","content":" e Carlos Alcaraz guardano già a Los Angeles 2028, ma la strada passa dalla Coppa Davis e dal regolamento della ITF."}]},
     {"__typename":"AdPlaceholder","type":"mpu"},
     {"__typename":"Paragraph","content":[{"__typename":"Text","content":"Per essere eleggibili ai Giochi i giocatori devono essersi resi disponibili per la nazionale in due edizioni della competizione nel quadriennio olimpico, una delle quali nel biennio precedente."}]},
     {"__typename":"H2","content":[{"__typename":"Text","content":"Cosa dice il regolamento"}]},
     {"__typename":"Picture","url":"https://imgresizer.eurosport.com/unsafe/800x0/origin-imgresizer.eurosport.com/2026/11/30/davis.jpg","caption":"Jannik Sinner in Coppa Davis","agency":{"name":"Getty Images","logo":"https://www.eurosport.it/logo.png"}},
     {"__typename":"Paragraph","content":[{"__typename":"HyperLink","url":"/tennis/coppa-davis-2026_sto23350000/story.shtml","content":[{"__typename":"Text","content":"LEGGI ANCHE: Il trionfo azzurro in Davis"}]}]},
     {"__typename":"Quote","content":[{"__typename":"Text","content":"Giocare per l'Italia è sempre stato un onore."}],"author":"Jannik Sinner"},
     {"__typename":"Embed","type":"twitter","url":"https://twitter.com/atptour/status/1862000000000000000","html":"<blockquote class=\"twitter-tweet\"><p>Tweet</p><a href=\"https://twitter.com/atptour/status/1862000000000000000\">link</a></blockquote>"},
     {"__typename":"RelatedStoriesBlock","stories":[{"__ref":"Story:1"}]},
     {"__typename":"BulletList","content":[{"__typename":"ListItem","content":[{"__typename":"Text","content":"Disponibilità in due edizioni"}]},{"__typename":"ListItem","content":[{"__typename":"Text","content":"Una nel biennio precedente"}]}]},
     {"__typename":"Paragraph","content":[{"__typename":"Text","content":"Alcaraz ha già dato la sua disponibilità alla Spagna, mentre per Sinner la decisione arriverà a inizio stagione&nbsp;2027."}]}
   ]},
 "Author:42":{"__typename":"Author","firstName":"Marco","lastName":"Rossi","avatar":"https://www.eurosport.it/avatar/42.jpg"},
 "Picture:1":{"__typename":"Picture","caption":"Sinner e Alcaraz","formats":[{"url":"https://imgresizer.eurosport.com/unsafe/400x0/origin-imgresizer.eurosport.com/2026/11/30/hero.jpg"},{"url":"https://imgresizer.eurosport.com/unsafe/1600x0/origin-imgresizer.eurosport.com/2026/11/30/hero.jpg"}]},
 "Story:1":{"__typename":"Story","id":"sto1","title":"Altra storia","teaser":"Una storia correlata","body":[
     {"__typename":"Paragraph","content":[{"__typename":"Text","content":"Testo di una storia correlata che è più lunga dell'articolo e non deve mai essere scelta al suo posto da Aster, anche se nella cache occupa più spazio della storia della pagina."}]},
     {"__typename":"Paragraph","content":[{"__typename":"Text","content":"Testo di una storia correlata che è più lunga dell'articolo e non deve mai essere scelta al suo posto da Aster, anche se nella cache occupa più spazio della storia della pagina. Ancora testo."}]},
     {"__typename":"Paragraph","content":[{"__typename":"Text","content":"Testo di una storia correlata che è più lunga dell'articolo e non deve mai essere scelta al suo posto da Aster, anche se nella cache occupa più spazio della storia della pagina. Ancora altro testo per allungarla."}]},
     {"__typename":"Paragraph","content":[{"__typename":"Text","content":"Testo di una storia correlata che è più lunga dell'articolo e non deve mai essere scelta al suo posto da Aster, anche se nella cache occupa più spazio della storia della pagina. Fine."}]}
   ]}
}}}}</script>
<footer class="footer">© Eurosport</footer>
</body></html>"##;

    const URL: &str = "https://www.eurosport.it/tennis/sinner-e-alcaraz-alle-olimpiadi-di-los-angeles-2028-cosa-dice-il-regolamento-itf-e-perche-centra-la-coppa-davis_sto23360526/story.shtml";

    #[test]
    fn reads_eurosport_story() {
        let article = read(EUROSPORT, URL).expect("story");
        assert_eq!(article.title.as_deref(), Some("Sinner e Alcaraz alle Olimpiadi di Los Angeles 2028? Cosa dice il regolamento ITF e perché c'entra la Coppa Davis"));
        assert!(article.lead.as_deref().unwrap().starts_with("Il regolamento olimpico lega la convocazione"));
        assert_eq!(article.hero.as_deref(), Some("https://imgresizer.eurosport.com/unsafe/1600x0/origin-imgresizer.eurosport.com/2026/11/30/hero.jpg"));
        assert_eq!(article.author.as_deref(), Some("Marco Rossi"));
        assert_eq!(article.published.as_deref(), Some("2026-11-30T10:15:00.000Z"));
        assert_eq!(article.blocks, vec![
            Block::Paragraph { text: "Jannik Sinner e Carlos Alcaraz guardano già a Los Angeles 2028, ma la strada passa dalla Coppa Davis e dal regolamento della ITF.".into() },
            Block::Paragraph { text: "Per essere eleggibili ai Giochi i giocatori devono essersi resi disponibili per la nazionale in due edizioni della competizione nel quadriennio olimpico, una delle quali nel biennio precedente.".into() },
            Block::Heading { text: "Cosa dice il regolamento".into() },
            Block::Image { url: "https://imgresizer.eurosport.com/unsafe/800x0/origin-imgresizer.eurosport.com/2026/11/30/davis.jpg".into(), alt: None, caption: Some("Jannik Sinner in Coppa Davis".into()) },
            Block::Quote { text: "Giocare per l'Italia è sempre stato un onore.".into(), cite: Some("Jannik Sinner".into()) },
            Block::Embed { urls: vec!["https://twitter.com/atptour/status/1862000000000000000".into()] },
            Block::List { items: vec!["Disponibilità in due edizioni".into(), "Una nel biennio precedente".into()], ordered: false },
            Block::Paragraph { text: "Alcaraz ha già dato la sua disponibilità alla Spagna, mentre per Sinner la decisione arriverà a inizio stagione&nbsp;2027.".into() },
        ]);
        let json = serde_json::to_value(&article).unwrap();
        assert_eq!(json["blocks"][2]["kind"], "heading");
        assert_eq!(json["blocks"][5]["urls"][0], "https://twitter.com/atptour/status/1862000000000000000");
    }

    #[test]
    fn reads_typed_documents_and_inline_state() {
        // A ProseMirror-like document assigned to window.__INITIAL_STATE__ (no Apollo cache, `type` fields).
        let html = r#"<html><head><meta property="og:title" content="Titolo"></head><body><script>window.__INITIAL_STATE__ = {"article":{"id":991234,"headline":"Titolo della pagina","author":{"name":"Anna Bianchi"},"publishedAt":1764497700,"content":{"type":"doc","content":[
          {"type":"paragraph","content":[{"type":"text","text":"Primo paragrafo dell'articolo, abbastanza lungo da contare come testo vero e proprio del corpo della notizia, con ancora qualche parola in più."}]},
          {"type":"heading","attrs":{"level":2},"content":[{"type":"text","text":"Un sottotitolo"}]},
          {"type":"orderedList","content":[{"type":"listItem","content":[{"type":"paragraph","content":[{"type":"text","text":"uno"}]}]},{"type":"listItem","content":[{"type":"paragraph","content":[{"type":"text","text":"due"}]}]}]},
          {"type":"paragraph","content":[{"type":"text","text":"Secondo paragrafo dell'articolo, anch'esso lungo abbastanza per superare insieme al primo la soglia minima di testo del lettore di Aster."},{"type":"hardBreak"},{"type":"text","text":"Fine."}]},
          {"type":"youtube","attrs":{"src":"x"},"videoId":"dQw4w9WgXcQ"}
        ]}}};</script></body></html>"#;
        let article = read(html, "https://example.com/news/articolo-991234").expect("article");
        assert_eq!(article.title.as_deref(), Some("Titolo della pagina"));
        assert_eq!(article.author.as_deref(), Some("Anna Bianchi"));
        assert_eq!(article.published_ms, Some(1764497700000.0));
        assert!(matches!(&article.blocks[1], Block::Heading { text } if text == "Un sottotitolo"));
        assert_eq!(article.blocks[2], Block::List { items: vec!["uno".into(), "due".into()], ordered: true });
        assert!(matches!(&article.blocks[3], Block::Paragraph { text } if text.ends_with("di Aster. Fine.")));
        assert_eq!(article.blocks[4], Block::Embed { urls: vec!["https://www.youtube.com/watch?v=dQw4w9WgXcQ".into()] });
    }

    #[test]
    fn plain_pages_only_give_metadata() {
        let html = r#"<html><head><meta property="og:title" content="Solo HTML"><meta property="article:published_time" content="2026-11-30T08:00:00Z"></head><body><article><p>Testo.</p></article></body></html>"#;
        let article = read(html, "https://www.ilpost.it/2026/11/30/solo-html/").expect("metadata");
        assert!(article.blocks.is_empty() && article.body_html.is_none());
        assert_eq!(article.title.as_deref(), Some("Solo HTML"));
        assert_eq!(article.published.as_deref(), Some("2026-11-30T08:00:00Z"));
        assert!(read("<html><body>niente</body></html>", "https://example.com/").is_none());
    }

    #[test]
    fn body_html_strings_are_handed_over() {
        let body = "<p>Uno lungo abbastanza per il lettore, davvero molto lungo e pieno di parole.</p>".repeat(8);
        let html = format!(r#"<script id="__NEXT_DATA__" type="application/json">{{"props":{{"pageProps":{{"post":{{"title":"Post","body":{}}}}}}}}}</script>"#, serde_json::to_string(&body).unwrap());
        let article = read(&html, "https://example.com/post").expect("post");
        assert_eq!(article.body_html.as_deref(), Some(body.as_str()));
        assert_eq!(article.title.as_deref(), Some("Post"));
    }
}
