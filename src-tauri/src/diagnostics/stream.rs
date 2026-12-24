//! The event stream. Writing: one event is one readable line of aster.log (`area/event key=value`).
//! Reading: the whole log, old part first, becomes a bounded list of events for a report, with
//! everything that names the person taken out on the way.

use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet, VecDeque};

/// What an event is about. A report keeps the last events of each area, so a talkative area
/// (music, metadata) can never push a launch or a controller change out of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Area {
    App, Library, Metadata, Launch, Window, Overlay, Mode, Display, Audio, Input, Steam, Stores,
    Install, Music, Media, Accounts, Network, Emulation, Ui, Diag, Other,
}

impl Area {
    pub(super) const ALL: [Area; 21] = [Area::App, Area::Library, Area::Metadata, Area::Launch, Area::Window,
        Area::Overlay, Area::Mode, Area::Display, Area::Audio, Area::Input, Area::Steam, Area::Stores,
        Area::Install, Area::Music, Area::Media, Area::Accounts, Area::Network, Area::Emulation, Area::Ui,
        Area::Diag, Area::Other];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Area::App => "app", Area::Library => "library", Area::Metadata => "metadata", Area::Launch => "launch",
            Area::Window => "window", Area::Overlay => "overlay", Area::Mode => "mode", Area::Display => "display",
            Area::Audio => "audio", Area::Input => "input", Area::Steam => "steam", Area::Stores => "stores",
            Area::Install => "install", Area::Music => "music", Area::Media => "media", Area::Accounts => "accounts",
            Area::Network => "network", Area::Emulation => "emulation", Area::Ui => "ui", Area::Diag => "diag",
            Area::Other => "other",
        }
    }

    fn named(name: &str) -> Option<Area> {
        Area::ALL.into_iter().find(|area| area.name() == name)
    }

    /// Events kept per area in a report: ordinary ones, and warnings and errors in a ring of
    /// their own, so that what went wrong outlives what merely happened.
    pub(super) fn keep(self) -> (usize, usize) {
        match self {
            Area::Launch => (700, 300),
            Area::Input | Area::Library => (450, 200),
            Area::Diag => (260, 60),
            Area::Window | Area::Install | Area::Steam | Area::Stores | Area::Emulation => (320, 160),
            Area::App | Area::Mode | Area::Display | Area::Audio | Area::Accounts | Area::Network => (220, 120),
            Area::Overlay | Area::Music | Area::Media | Area::Metadata | Area::Ui | Area::Other => (200, 120),
        }
    }
}

/// A path as a report may show it: the folder structure stays, the user's name does not.
pub(crate) fn path(path: &std::path::Path) -> String {
    user_folders(&path.to_string_lossy())
}

/// Writes one event to aster.log. Field values are plain facts (numbers, names of devices and
/// programs, game ids, paths through `path`): never an account, a token or a window title.
pub(crate) fn event(area: Area, name: &str, warn: bool, fields: &[(&str, String)]) {
    crate::log::write(if warn { "WARN" } else { "INFO" }, &event_line(area, name, fields));
}

pub(super) fn event_line(area: Area, name: &str, fields: &[(&str, String)]) -> String {
    let mut line = format!("{}/{name}", area.name());
    for (key, value) in fields {
        line.push(' ');
        line.push_str(key);
        line.push('=');
        let bare = !value.is_empty() && !value.contains(|c: char| c.is_whitespace() || matches!(c, '"' | '='));
        if bare { line.push_str(value); } else { line.push_str(&Value::String(value.clone()).to_string()); }
    }
    line
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Event {
    /// Unix seconds.
    pub t: u64,
    /// Which run of Aster, as numbered in `summary.sessions`. 0: before the log begins.
    pub s: u32,
    pub area: Area,
    pub event: String,
    pub level: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub msg: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, Value>,
    /// How many like this one happened in a row; `tLast` and `last` are the latest of them.
    #[serde(skip_serializing_if = "one")]
    pub n: u32,
    #[serde(rename = "tLast", skip_serializing_if = "Option::is_none")]
    pub t_last: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    /// Written by the interface, not by the native side.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ui: bool,
    #[serde(skip)]
    shape: String,
    /// The line's place in the log: events of the same second stay in the order they happened.
    #[serde(skip)]
    order: u64,
}

fn one(n: &u32) -> bool { *n == 1 }

impl Event {
    pub(super) fn field(&self, key: &str) -> Option<&Value> { self.fields.get(key) }
    pub(super) fn failed(&self) -> bool { !matches!(self.level, "info") }
    /// What makes two events «the same» when counting them.
    pub(super) fn shape(&self) -> &str { &self.shape }
}

pub(super) struct Session {
    pub index: u32,
    pub started: u64,
    pub version: String,
}

/// The longest text one event carries in a report. aster.log keeps the whole line.
const MESSAGE_CHARS: usize = 420;
/// Lines of the same shape this close to each other count as one event.
const COLLAPSE_WINDOW: usize = 6;

const CREDENTIAL_WORDS: [&str; 13] = ["token", "bearer", "cookie", "authoriz", "secret", "password", "passwd",
    "apikey", "api_key", "key=", "sp_dc", "refresh=", "sessionid"];

/// Takes out of a line what names the person. What Aster knows to be personal on this PC (the
/// Windows user, the PC's name, the names of the linked accounts) is removed wherever it appears;
/// the rest goes by form: user folders, addresses, long numbers, web addresses past the host.
pub(super) struct Scrubber {
    personal: Vec<String>,
    /// Programs of launched games, lower case and without `.exe`: their windows keep the title.
    pub games: HashSet<String>,
    pub withheld: u32,
}

impl Scrubber {
    pub(super) fn new(personal: impl IntoIterator<Item = String>) -> Self {
        let mut personal: Vec<String> = personal.into_iter().map(|text| text.trim().to_ascii_lowercase())
            .filter(|text| text.chars().count() >= 3).collect();
        // A longer name first, so a shorter one inside it leaves nothing behind.
        personal.sort_by_key(|text| std::cmp::Reverse(text.len()));
        personal.dedup();
        Scrubber { personal, games: HashSet::new(), withheld: 0 }
    }

    /// None when the line talks about a sign-in: nothing in it is worth the risk.
    pub(super) fn text(&mut self, line: &str) -> Option<String> {
        let lower = line.to_ascii_lowercase();
        // A window's line holds no sign-in, and aster.log already leaves out the titles of chats and
        // browsers: «Secret of Mana» or a «MessageBox» must not hide it.
        if lower.starts_with("window ") { return Some(self.private(line)); }
        if CREDENTIAL_WORDS.iter().any(|word| lower.contains(word)) {
            self.withheld += 1;
            return None;
        }
        // Lines about friends, chats and calls may quote a person's name.
        let social = ["friend", "chat", "discord", "message", " call"].iter().any(|word| lower.contains(word));
        Some(self.private(&if social { without_quotes(line) } else { line.to_owned() }))
    }

    fn private(&self, line: &str) -> String {
        let mut out = user_folders(line);
        for name in &self.personal { out = replace_word(&out, name, "«user»"); }
        out = web_addresses(&out);
        out = out.split(' ').map(private_word).collect::<Vec<_>>().join(" ");
        long_numbers(&out)
    }

    /// `window opened: name «title» 1920x1080 …`: every window keeps its program's name and its
    /// title, exactly as aster.log has them, or nobody could say what took the screen from a game.
    pub(super) fn window(&mut self, message: &str) -> String {
        message.to_owned()
    }
}

fn separator(c: char) -> bool { matches!(c, '\\' | '/') }

/// `C:\Users\name\…` keeps everything but the name, also when the path was written with
/// doubled backslashes.
fn user_folders(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let mut search = 0;
    while let Some(found) = lower[search..].find("users") {
        let start = search + found;
        let end = start + "users".len();
        search = end;
        if !lower[..start].ends_with(separator) || !lower[end..].starts_with(separator) { continue; }
        let name_start = end + lower[end..].find(|c: char| !separator(c)).unwrap_or(lower.len() - end);
        // A user's folder may hold spaces: a name ends only where the path goes on or is closed.
        let name_end = name_start + lower[name_start..].find(|c: char| separator(c) || matches!(c, '"' | '»'))
            .unwrap_or(lower.len() - name_start);
        if name_end == name_start { continue; }
        // «Public» and «Default» are Windows' own folders, the same on every PC.
        if matches!(&lower[name_start..name_end], "public" | "default") { continue; }
        out.push_str(&text[at..name_start]);
        out.push('~');
        at = name_end;
        search = name_end;
    }
    out.push_str(&text[at..]);
    out
}

/// Replaces `needle` (lower case) wherever it stands as a word of its own.
fn replace_word(text: &str, needle: &str, with: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if !lower.contains(needle) { return text.to_owned(); }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let mut search = 0;
    while let Some(found) = lower[search..].find(needle) {
        let start = search + found;
        let end = start + needle.len();
        let before = lower[..start].chars().next_back().is_some_and(char::is_alphanumeric);
        let after = lower[end..].chars().next().is_some_and(char::is_alphanumeric);
        if before || after {
            // Step by one character: the needle may begin again inside this match.
            search = start + lower[start..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        out.push_str(&text[at..start]);
        out.push_str(with);
        at = end;
        search = end;
    }
    out.push_str(&text[at..]);
    out
}

/// A web address keeps its host: the path and the query can carry an account or a signature.
fn web_addresses(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let mut search = 0;
    while let Some(found) = lower[search..].find("://") {
        let mark = search + found;
        search = mark + 3;
        if !(lower[..mark].ends_with("http") || lower[..mark].ends_with("https")) { continue; }
        let end = |from: usize, stop: &dyn Fn(char) -> bool| from + lower[from..].find(|c: char| stop(c)).unwrap_or(lower.len() - from);
        let closes = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '»' | ')' | ']' | '>' | ',');
        let host_end = end(mark + 3, &|c| closes(c) || matches!(c, '/' | '?' | '#'));
        let address_end = end(host_end, &closes);
        // An address may sign in through its host part: «user:password@host».
        let host_start = lower[mark + 3..host_end].rfind('@').map_or(mark + 3, |sign| mark + 3 + sign + 1);
        out.push_str(&text[at..mark + 3]);
        out.push_str(&text[host_start..host_end]);
        if address_end > host_end { out.push_str("/…"); }
        at = address_end;
        search = address_end;
    }
    out.push_str(&text[at..]);
    out
}

/// `steam.exe@11.34.72.15`: a program and its version, not an address.
fn program_version(name: &str, version: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".exe") && version.trim_end_matches([',', '"']).bytes().all(|byte| byte.is_ascii_digit() || byte == b'.')
}

fn private_word(word: &str) -> String {
    let bare = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if word.find('@').is_some_and(|at| at > 0 && word[at..].contains('.') && !program_version(&word[..at], &word[at + 1..])) { return "«address»".to_owned(); }
    let pairs: Vec<&str> = bare.split([':', '-']).collect();
    if pairs.len() == 6 && pairs.iter().all(|pair| pair.len() == 2 && pair.bytes().all(|byte| byte.is_ascii_hexdigit())) {
        return word.replace(bare, "«device-address»");
    }
    // An address on the network, written with its port.
    if let Some((host, port)) = bare.rsplit_once(':') {
        let parts: Vec<&str> = host.split('.').collect();
        if parts.len() == 4 && parts.iter().all(|part| part.parse::<u8>().is_ok())
            && !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) {
            return word.replace(host, "«ip»");
        }
    }
    word.to_owned()
}

/// A number long enough to be an account is not shown, unless what precedes says it is a clock.
fn long_numbers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let flush = |out: &mut String, run: &mut String| {
        // The decimals of a measure are no account.
        let decimals = out.strip_suffix('.').is_some_and(|whole| whole.ends_with(|c: char| c.is_ascii_digit()));
        if run.len() >= 15 && decimals { run.truncate(4); }
        if run.len() >= 15 && !["epoch_us=", "epoch_ns=", "qpc=", "_us=", "_ns=", "ticks="].iter().any(|clock| out.ends_with(clock)) {
            out.push_str(if run.len() == 17 && run.starts_with("7656") { "«account»" } else { "«id»" });
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in text.chars() {
        if c.is_ascii_digit() { run.push(c); continue; }
        if !run.is_empty() { flush(&mut out, &mut run); }
        out.push(c);
    }
    if !run.is_empty() { flush(&mut out, &mut run); }
    out
}

fn without_quotes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '«' => { quoted = true; out.push_str("«…"); }
            '»' => { quoted = false; out.push(c); }
            _ if quoted => {}
            _ => out.push(c),
        }
    }
    out
}

/// What repeats in a line. In the talkative areas that is the line with its numbers taken out;
/// where a number is the point (which game, how many found, which pad) only the very same line.
fn shape_of(area: Area, level: &str, text: &str) -> String {
    let loose = matches!(area, Area::Metadata | Area::Music | Area::Media | Area::Overlay | Area::Ui
        | Area::Window | Area::Display | Area::Audio | Area::Network | Area::Other);
    let mut shape = String::with_capacity(text.len().min(96) + 16);
    shape.push_str(area.name());
    shape.push_str(level);
    let mut digits = false;
    for c in text.chars().take(if loose { 96 } else { 400 }) {
        if loose && c.is_ascii_digit() {
            if !digits { shape.push('#'); }
            digits = true;
        } else {
            digits = false;
            shape.push(c);
        }
    }
    shape
}

fn area_of(lower: &str, ui: bool) -> Area {
    const STARTS: &[(&str, Area)] = &[
        ("--- aster", Area::App), ("startup ", Area::App), ("memory", Area::App), ("panicked", Area::App),
        ("aster update", Area::App), ("update", Area::App), ("webview", Area::App), ("pid=", Area::App),
        ("screensaver", Area::Ui), ("keyboard", Area::Input),
        ("scan ", Area::Library), ("library", Area::Library), ("game scan", Area::Library),
        ("xbox history", Area::Library), ("xbox ownership", Area::Library), ("xbox account", Area::Library),
        ("steam account", Area::Library), ("game pass", Area::Library), ("ownership", Area::Library),
        ("linked folder", Area::Library), ("rom ", Area::Library),
        ("game catalog", Area::Metadata), ("web catalog", Area::Metadata), ("game details", Area::Metadata),
        ("game series", Area::Metadata), ("artwork", Area::Metadata), ("art ", Area::Metadata),
        ("cover", Area::Metadata), ("store web", Area::Metadata), ("achievement", Area::Metadata),
        ("steam transfer", Area::Install), ("steam install", Area::Install), ("steam cancel", Area::Install),
        ("steam uninstall", Area::Install), ("steam queue", Area::Install), ("steam update", Area::Install),
        ("install", Area::Install), ("download", Area::Install), ("transfer", Area::Install),
        ("uninstall", Area::Install), ("disk ", Area::Install),
        ("steam play", Area::Launch), ("steam: waiting for game", Area::Launch), ("steam opening", Area::Launch),
        ("launch", Area::Launch), ("session ", Area::Launch), ("game process", Area::Launch),
        ("game presentation", Area::Launch), ("game renderer", Area::Launch), ("game window", Area::Launch),
        ("game compositor", Area::Launch), ("game handoff", Area::Launch), ("launcher window", Area::Launch),
        ("curtain", Area::Launch), ("stream session", Area::Launch),
        ("window ", Area::Window), ("dwm ", Area::Window),
        ("control center", Area::Overlay), ("dashboard", Area::Overlay), ("home held", Area::Overlay),
        ("home released", Area::Overlay), ("windows key", Area::Overlay), ("[home.timing]", Area::Overlay),
        ("guide", Area::Overlay), ("panel", Area::Overlay), ("notice", Area::Overlay),
        ("mode", Area::Mode), ("gaming mode", Area::Mode), ("shell", Area::Mode), ("taskbar", Area::Mode),
        ("explorer", Area::Mode), ("autostart", Area::Mode),
        ("display", Area::Display), ("hdr", Area::Display), ("monitor", Area::Display),
        ("audio", Area::Audio), ("volume", Area::Audio), ("spatial", Area::Audio), ("speaker", Area::Audio),
        ("controller", Area::Input), ("pad ", Area::Input), ("virtual xbox pad", Area::Input),
        ("xbox pad", Area::Input), ("dualsense", Area::Input), ("setup pad", Area::Input),
        ("input", Area::Input), ("battery", Area::Input), ("motion", Area::Input), ("haptics", Area::Input),
        ("steam input", Area::Input), ("steam controller", Area::Input),
        ("discord", Area::Accounts), ("account", Area::Accounts), ("sign", Area::Accounts), ("call ", Area::Accounts),
        ("steam friend", Area::Accounts), ("steam chat", Area::Accounts),
        ("steam", Area::Steam), ("aurelia", Area::Steam),
        ("epic", Area::Stores), ("gog", Area::Stores), ("ea ", Area::Stores), ("ea:", Area::Stores),
        ("ubisoft", Area::Stores), ("amazon", Area::Stores), ("battlenet", Area::Stores), ("battle.net", Area::Stores),
        ("itch", Area::Stores), ("xbox", Area::Stores), ("playnite", Area::Stores), ("cloud save", Area::Stores),
        ("spotify", Area::Music), ("librespot", Area::Music), ("music", Area::Music), ("interface music", Area::Music),
        ("youtube music", Area::Music), ("soundbite", Area::Music),
        ("cinema", Area::Media), ("stremio", Area::Media), ("trailer", Area::Media), ("yt-dlp", Area::Media),
        ("youtube", Area::Media), ("torrent", Area::Media), ("kodi", Area::Media),
        ("emulat", Area::Emulation), ("bios", Area::Emulation), ("retro", Area::Emulation),
        ("network", Area::Network), ("wifi", Area::Network), ("reception", Area::Network),
        // What a real log of 36,000 lines still left without an area.
        ("home ", Area::Overlay), ("focus", Area::Window),
        ("close ", Area::Launch), ("app ", Area::Launch), ("packaged app", Area::Launch), ("uwp game", Area::Launch),
        ("store game", Area::Launch), ("store client", Area::Launch), ("exit cover", Area::Launch), ("game ", Area::Launch),
        ("configuration", Area::Emulation), ("eden", Area::Emulation), ("textures", Area::Emulation),
        ("widescreen patches", Area::Emulation), ("xbased patches", Area::Emulation),
        ("hardware", Area::App), ("data folder", Area::App), ("main thread", Area::App), ("windows update", Area::App),
        ("screen keep-on", Area::App), ("device sounds", Area::Audio), ("bluetooth", Area::Input),
        ("saves", Area::Stores), ("friend", Area::Accounts),
        ("page zoom", Area::Ui), ("pointer", Area::Ui), ("viewport", Area::Ui),
    ];
    // «[details.no_match] game details …»: the tag in front says nothing about the area.
    let mut text = lower;
    while text.starts_with('[') && !text.starts_with("[home.timing]") {
        match text.split_once("] ") { Some((_, rest)) => text = rest, None => break }
    }
    // …unless nothing else does: «[epic achievements] Store GraphQL HTTP 403».
    let tag = lower.trim_start_matches('[');
    STARTS.iter().find(|(start, _)| text.starts_with(start))
        .or_else(|| STARTS.iter().find(|(start, _)| tag.starts_with(start)))
        .map(|(_, area)| *area).unwrap_or(if ui { Area::Ui } else { Area::Other })
}

/// `key=value key="two words" loose words` after the event's name.
pub(super) fn fields_of(text: &str) -> (BTreeMap<String, Value>, String) {
    let mut fields = BTreeMap::new();
    let mut loose = String::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let word_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let key_end = rest[..word_end].find('=').filter(|&at| at > 0
            && rest[..at].bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-')));
        let Some(key_end) = key_end else {
            if !loose.is_empty() { loose.push(' '); }
            loose.push_str(&rest[..word_end]);
            rest = rest[word_end..].trim_start();
            continue;
        };
        let key = rest[..key_end].to_owned();
        let value = &rest[key_end + 1..];
        let (value, used) = if value.starts_with('"') {
            let mut stream = serde_json::Deserializer::from_str(value).into_iter::<String>();
            match stream.next() {
                Some(Ok(text)) => (Value::String(text), stream.byte_offset()),
                _ => (Value::String(value[..word_end - key_end - 1].to_owned()), word_end - key_end - 1),
            }
        } else if let Some(end) = value.starts_with(['{', '[', '(']).then(|| closed_at(value)).flatten() {
            // A list or a table goes on past its spaces.
            (Value::String(value[..end].to_owned()), end)
        } else {
            let end = word_end - key_end - 1;
            let raw = &value[..end];
            let typed = raw.parse::<i64>().map(Value::from).ok()
                .or_else(|| raw.parse::<bool>().map(Value::from).ok())
                .unwrap_or_else(|| Value::String(raw.to_owned()));
            (typed, end)
        };
        if fields.len() < 40 { fields.insert(key, value); }
        rest = value_rest(&rest[key_end + 1..], used).trim_start();
    }
    (fields, loose)
}

/// Where the bracket that opens `text` is closed, brackets inside quotes left out.
fn closed_at(text: &str) -> Option<usize> {
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for (at, c) in text.char_indices() {
        if quoted {
            if escaped { escaped = false; } else if c == '\\' { escaped = true; } else if c == '"' { quoted = false; }
            continue;
        }
        match c {
            '"' => quoted = true,
            '{' | '[' | '(' => depth += 1,
            '}' | ']' | ')' => { depth -= 1; if depth == 0 { return Some(at + 1); } }
            _ => {}
        }
    }
    None
}

fn value_rest(text: &str, used: usize) -> &str {
    // The offset comes from a parser working on bytes: never cut inside a character.
    let mut at = used.min(text.len());
    while !text.is_char_boundary(at) { at += 1; }
    &text[at..]
}

fn clip(text: &str) -> String {
    if text.chars().count() <= MESSAGE_CHARS { return text.to_owned(); }
    let mut out: String = text.chars().take(MESSAGE_CHARS).collect();
    out.push_str(" […]");
    out
}

fn slug(text: &str) -> String {
    let mut out = String::new();
    for word in text.split(|c: char| !c.is_ascii_alphabetic()).filter(|word| word.len() > 1).take(3) {
        if !out.is_empty() { out.push('-'); }
        out.push_str(&word.to_ascii_lowercase());
    }
    if out.is_empty() { "line".to_owned() } else { out }
}

/// Reads log text into events. Feed the older file first.
pub(super) struct Reader {
    pub scrub: Scrubber,
    pub sessions: Vec<Session>,
    rings: BTreeMap<Area, (VecDeque<Event>, VecDeque<Event>)>,
    pub lines: u64,
    pub collapsed: u64,
    pub dropped: u64,
}

impl Reader {
    pub(super) fn new(scrub: Scrubber) -> Self {
        Reader { scrub, sessions: Vec::new(), rings: BTreeMap::new(), lines: 0, collapsed: 0, dropped: 0 }
    }

    pub(super) fn read(&mut self, text: &str) {
        for line in text.lines() { self.line(line); }
    }

    fn line(&mut self, line: &str) {
        let Some((time, rest)) = line.split_once(' ') else { return };
        let Ok(t) = time.parse::<u64>() else { return };
        let Some((level, message)) = rest.trim_start().split_once(' ') else { return };
        let level = match level {
            "INFO" => "info", "WARN" => "warn", "ERROR" => "error", "PANIC" => "panic", "CRASH" => "crash",
            // LOCAL lines are for this PC's own file only.
            _ => return,
        };
        self.lines += 1;
        let mut message = message.trim();
        let mut ui = false;
        while let Some(rest) = message.strip_prefix("[ui] ") { message = rest; ui = true; }
        if let Some(version) = message.strip_prefix("--- Aster ").and_then(|rest| rest.strip_suffix(" started ---")) {
            let version: String = version.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')).take(24).collect();
            self.sessions.push(Session { index: self.sessions.len() as u32 + 1, started: t, version });
        }
        let s = self.sessions.last().map_or(0, |session| session.index);
        let lower = message.to_ascii_lowercase();
        // `area/event key=value`: the form `event` writes, and the emulation lines' older one.
        let structured = message.split_once('/').and_then(|(area, rest)| {
            let area = Area::named(area)?;
            let name_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let name = &rest[..name_end];
            (!name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')))
                .then(|| (area, name.to_owned(), &rest[name_end..]))
        });
        let written_as_event = structured.is_some();
        let (area, name, body) = match structured {
            Some((area, name, body)) => (area, name, body.trim_start()),
            None => (area_of(&lower, ui), slug(message), message),
        };
        // A launched game's program: its windows may keep their title from here on.
        if area == Area::Diag && name == "game" {
            if let Some(Value::String(tree)) = fields_of(body).0.get("tree") {
                for exe in tree.split(',') {
                    let exe = exe.trim().to_ascii_lowercase();
                    self.scrub.games.insert(exe.strip_suffix(".exe").unwrap_or(&exe).to_owned());
                }
            }
        }
        let shape = shape_of(area, level, body);
        let public = if area == Area::Window && lower.starts_with("window ") {
            let line = self.scrub.window(body);
            self.scrub.text(&line)
        } else {
            self.scrub.text(body)
        };
        let (fields, msg) = match (&public, written_as_event) {
            (None, _) => (BTreeMap::new(), "[withheld: the line mentions a sign-in]".to_owned()),
            (Some(text), true) => { let (fields, loose) = fields_of(text); (fields, clip(&loose)) }
            (Some(text), false) => (BTreeMap::new(), clip(text)),
        };
        let order = self.lines;
        self.push(Event { t, s, area, event: name, level, msg, fields, n: 1, t_last: None, last: None, ui, shape, order });
    }

    fn push(&mut self, event: Event) {
        let (keep, keep_failed) = event.area.keep();
        let rings = self.rings.entry(event.area).or_default();
        let (ring, limit) = if event.failed() { (&mut rings.1, keep_failed) } else { (&mut rings.0, keep) };
        let from = ring.len().saturating_sub(COLLAPSE_WINDOW);
        if let Some(same) = ring.range_mut(from..).rev().find(|known| known.s == event.s && known.shape == event.shape) {
            same.n += 1;
            same.t_last = Some(event.t);
            let text = if event.msg.is_empty() { serde_json::to_string(&event.fields).unwrap_or_default() } else { event.msg };
            let first = if same.msg.is_empty() { serde_json::to_string(&same.fields).unwrap_or_default() } else { same.msg.clone() };
            same.last = (text != first).then_some(text);
            self.collapsed += 1;
            return;
        }
        if ring.len() >= limit {
            ring.pop_front();
            self.dropped += 1;
        }
        ring.push_back(event);
    }

    /// Every kept event in the order it happened, within `budget` bytes of JSON: past it the
    /// oldest ordinary events go first, then the oldest of all.
    pub(super) fn finish(self, budget: usize) -> Finished {
        let mut events: Vec<Event> = self.rings.into_values()
            .flat_map(|(ordinary, failed)| ordinary.into_iter().chain(failed)).collect();
        events.sort_by_key(|event| event.order);
        let size = |event: &Event| serde_json::to_string(event).map_or(0, |json| json.len() + 2);
        let mut total: usize = events.iter().map(size).sum();
        let mut dropped = self.dropped;
        for ordinary_only in [true, false] {
            if total <= budget { break; }
            let mut kept = Vec::with_capacity(events.len());
            for event in events {
                if total > budget && (!ordinary_only || !event.failed()) {
                    total -= size(&event);
                    dropped += 1;
                } else {
                    kept.push(event);
                }
            }
            events = kept;
        }
        Finished { events, sessions: self.sessions, lines: self.lines, collapsed: self.collapsed, dropped,
            withheld: self.scrub.withheld, bytes: total }
    }
}

pub(super) struct Finished {
    pub events: Vec<Event>,
    pub sessions: Vec<Session>,
    pub lines: u64,
    pub collapsed: u64,
    pub dropped: u64,
    pub withheld: u32,
    pub bytes: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scrubber() -> Scrubber {
        Scrubber::new(["Mario".to_owned(), "SALOTTO-PC".to_owned(), "MarioPlays".to_owned(), "ab".to_owned()])
    }

    #[test]
    fn a_line_leaves_without_what_names_the_person() {
        let mut scrub = scrubber();
        for (line, public) in [
            (r"music: read C:\Users\mario\Music\a.flac", r"music: read C:\Users\~\Music\a.flac"),
            (r#"scan root="C:\\Users\\Mario Rossi\\Games" ok"#, r#"scan root="C:\\Users\\~\\Games" ok"#),
            (r"profile at C:\Users\Anna Verdi", r"profile at C:\Users\~"),
            (r"icons from C:\Users\Public\Desktop", r"icons from C:\Users\Public\Desktop"),
            ("friend 76561198000000000 online", "friend «account» online"),
            ("xbox title 2533274800000000 kept", "xbox title «id» kept"),
            ("pad-home-released qpc=1062884996690 epoch_us=1797863335587361", "pad-home-released qpc=1062884996690 epoch_us=1797863335587361"),
            ("signed in as someone@example.com now", "signed in as «address» now"),
            ("xbox: hello MarioPlays, 12 games", "xbox: hello «user», 12 games"),
            ("host SALOTTO-PC answered", "host «user» answered"),
            ("Super Mario Bros. started", "Super «user» Bros. started"),
            ("mariokart and absolute stay", "mariokart and absolute stay"),
            ("art failed: https://cdn.example.com/steam/apps/1/logo.png?sig=1", "art failed: https://cdn.example.com/…"),
            ("catalog https://user:pw@example.com/x done", "catalog https://example.com/… done"),
            ("game catalog gamesdb.launchbox-app.com: HTTP 404", "game catalog gamesdb.launchbox-app.com: HTTP 404"),
            ("pad at AA:BB:CC:DD:EE:FF paired", "pad at «device-address» paired"),
            ("stream to 192.168.1.20:47989 open", "stream to «ip»:47989 open"),
            ("driver 32.0.21025.1024 and Windows 10.0.26300", "driver 32.0.21025.1024 and Windows 10.0.26300"),
            ("Steam friend notices: the reason is in the line «Luigi is online»", "Steam friend notices: the reason is in the line «…»"),
            ("game details epic:1 «Alan Wake» (epic): no description", "game details epic:1 «Alan Wake» (epic): no description"),
            ("library: 41 games", "library: 41 games"),
        ] {
            assert_eq!(scrub.text(line).as_deref(), Some(public), "{line}");
        }
        for line in ["steam: access token renewed", "Cookie jar opened", "request ?key=abc", "Authorization failed"] {
            assert!(scrub.text(line).is_none(), "{line}");
        }
        assert_eq!(scrub.withheld, 4);
    }

    #[test]
    fn programs_measures_and_lists_stay_readable() {
        let mut scrub = scrubber();
        let list = r#"at=launch list="amdrsserv.exe@10.1.1.2112, steam.exe@11.34.72.15 x7""#;
        assert_eq!(scrub.text(list).as_deref(), Some(list));
        assert_eq!(scrub.text("viewport ratio=1.0999999046325684 rem=16").as_deref(), Some("viewport ratio=1.0999 rem=16"));
        let title = "window opened: Launcher «W3MessageBox» 1500x757 front=false";
        assert_eq!(scrub.text(title).as_deref(), Some(title));
        let (fields, loose) = fields_of(r#"visited=4 matched={"xbox360": 1} rejected={("xbox360", "unsupported extension"): 2} done=true"#);
        assert_eq!(loose, "");
        assert_eq!(fields["matched"], r#"{"xbox360": 1}"#);
        assert_eq!(fields["rejected"], r#"{("xbox360", "unsupported extension"): 2}"#);
        assert_eq!(fields["done"], true);
    }

    #[test]
    fn every_window_keeps_its_name_and_its_title() {
        let mut scrub = scrubber();
        scrub.games.insert("rdr2".to_owned());
        for (line, public) in [
            ("window opened: RDR2 «Red Dead Redemption 2» 3840x2160 front=true", "window opened: RDR2 «Red Dead Redemption 2» 3840x2160 front=true"),
            ("window opened: steamwebhelper «A friend's name» minimized front=false", "window opened: steamwebhelper «A friend's name» minimized front=false"),
            ("window opened: qbittorrent «Some file» 3087x1496 front=false", "window opened: qbittorrent «Some file» 3087x1496 front=false"),
            ("window closed: chrome title not recorded 1920x1200 after 2 s", "window closed: chrome title not recorded 1920x1200 after 2 s"),
            ("window in front: qbittorrent «Other» 10x10", "window in front: qbittorrent «Other» 10x10"),
            ("window in front: aster «Aster» 3840x2160", "window in front: aster «Aster» 3840x2160"),
            ("window opened: Some Tool «a » b» 5x5 front=true", "window opened: Some Tool «a » b» 5x5 front=true"),
        ] {
            assert_eq!(scrub.window(line), public);
        }
    }

    #[test]
    fn an_event_reads_back_as_it_was_written() {
        let line = event_line(Area::Input, "pads", &[("count", "2".into()), ("name", "DualSense Wireless Controller".into()),
            ("bus", "bluetooth".into()), ("virtual", "false".into()), ("empty", String::new()), ("odd", "a=\"b\"".into())]);
        assert_eq!(line, r#"input/pads count=2 name="DualSense Wireless Controller" bus=bluetooth virtual=false empty="" odd="a=\"b\"""#);
        let mut reader = Reader::new(scrubber());
        reader.read(&format!("5 INFO  --- Aster 1.1.1 started ---\n7 WARN  {line}\n8 INFO  emulation/cover game=97 LaunchBox selected candidate=1\n9 LOCAL hardware cpu=[x]\n"));
        let done = reader.finish(usize::MAX);
        assert_eq!(done.sessions.len(), 1);
        assert_eq!(done.sessions[0].version, "1.1.1");
        let pads = &done.events[1];
        assert_eq!((pads.t, pads.s, pads.area, pads.event.as_str(), pads.level), (7, 1, Area::Input, "pads", "warn"));
        assert_eq!(pads.fields["count"], 2);
        assert_eq!(pads.fields["name"], "DualSense Wireless Controller");
        assert_eq!(pads.fields["virtual"], false);
        assert_eq!(pads.fields["odd"], "a=\"b\"");
        let cover = &done.events[2];
        assert_eq!((cover.area, cover.event.as_str(), cover.msg.as_str()), (Area::Emulation, "cover", "LaunchBox selected"));
        assert_eq!(cover.fields["candidate"], 1);
        assert_eq!(done.events.len(), 3);
        let json = serde_json::to_string(pads).unwrap();
        assert!(json.starts_with(r#"{"t":7,"s":1,"area":"input","event":"pads","level":"warn","fields":{"#), "{json}");
    }

    #[test]
    fn lines_find_their_area_and_a_sign_in_line_leaves_only_its_place() {
        let mut reader = Reader::new(scrubber());
        reader.read("1 INFO  scan xbox: 29 games in 4639 ms\n2 WARN  [details.no_match] game details epic:1 «X» (epic): no match\n\
            3 INFO  [ui] interface music: play at=0s\n4 INFO  Steam transfer steam:10: pending 0/0\n5 INFO  controller: {\"event\":\"removed\"}\n\
            6 INFO  xbox: token refreshed for the account\n7 INFO  [ui] something new\n8 INFO  launch window ready steam:10 pid=5 fullscreen=true faded=false\n");
        let done = reader.finish(usize::MAX);
        let areas: Vec<Area> = done.events.iter().map(|event| event.area).collect();
        assert_eq!(areas, [Area::Library, Area::Metadata, Area::Music, Area::Install, Area::Input, Area::Stores, Area::Ui, Area::Launch]);
        assert_eq!(done.events[5].msg, "[withheld: the line mentions a sign-in]");
        assert!(done.events[2].ui && !done.events[0].ui);
        assert_eq!(done.events[0].s, 0);
        assert_eq!(done.withheld, 1);
    }

    #[test]
    fn repeated_lines_become_one_event_with_a_count() {
        let mut reader = Reader::new(scrubber());
        let mut log = String::from("1 INFO  --- Aster 1.1.1 started ---\n");
        for at in 0..50 {
            log.push_str(&format!("{} WARN  game catalog gamesdb.launchbox-app.com: HTTP 429, pausing {} s, then asking again\n", 10 + at, at % 3));
            log.push_str(&format!("{} INFO  window opened: aster «Aster» 3840x2160 front=true\n", 10 + at));
        }
        log.push_str("70 INFO  --- Aster 1.1.1 started ---\n71 WARN  game catalog gamesdb.launchbox-app.com: HTTP 429, pausing 2 s, then asking again\n");
        reader.read(&log);
        let done = reader.finish(usize::MAX);
        assert_eq!(done.events.len(), 5);
        let first = done.events.iter().find(|event| event.area == Area::Metadata).unwrap();
        assert_eq!((first.n, first.t, first.t_last), (50, 10, Some(59)));
        assert_eq!(first.last.as_deref(), Some("game catalog gamesdb.launchbox-app.com: HTTP 429, pausing 1 s, then asking again"));
        // A new run of Aster starts its own count.
        let second = done.events.iter().rfind(|event| event.area == Area::Metadata).unwrap();
        assert_eq!((second.n, second.s), (1, 2));
        assert_eq!(done.collapsed, 98);
        assert_eq!(done.lines, 103);
    }

    #[test]
    fn each_area_keeps_its_latest_events_and_failures_survive_the_noise() {
        let mut reader = Reader::new(scrubber());
        let mut log = String::from("1 WARN  spotify connect: selection alpha failed\n");
        for at in 0..5_000u32 {
            // Words differ, so nothing collapses.
            let word: String = at.to_string().bytes().map(|digit| (b'a' + digit - b'0') as char).collect();
            log.push_str(&format!("{} INFO  music: track {word} played\n", 2 + at));
        }
        log.push_str("9000 INFO  launch steam:10 via Uri\n");
        reader.read(&log);
        let (keep, _) = Area::Music.keep();
        let done = reader.finish(usize::MAX);
        let music = done.events.iter().filter(|event| event.area == Area::Music).count();
        assert_eq!(music, keep + 1);
        assert!(done.events.iter().any(|event| event.level == "warn" && event.t == 1));
        assert!(done.events.iter().any(|event| event.area == Area::Launch));
        assert_eq!(done.dropped, 5_000 - keep as u64);
    }

    #[test]
    fn a_report_never_outgrows_its_budget_and_gives_up_ordinary_events_first() {
        let mut reader = Reader::new(scrubber());
        let mut log = String::new();
        for (at, area) in ["scan", "launch", "controller", "display", "audio", "steam", "epic", "install"].iter().cycle().take(4_000).enumerate() {
            let word: String = at.to_string().bytes().map(|digit| (b'a' + digit - b'0') as char).collect();
            let level = if at % 10 == 0 { "ERROR" } else { "INFO " };
            log.push_str(&format!("{at} {level} {area} {word}: {}\n", "x".repeat(900)));
        }
        reader.read(&log);
        let budget = 64 * 1024;
        let done = reader.finish(budget);
        let size: usize = done.events.iter().map(|event| serde_json::to_string(event).unwrap().len() + 2).sum();
        assert!(size <= budget && done.bytes == size, "{size}");
        assert!(done.events.iter().all(|event| event.msg.chars().count() <= MESSAGE_CHARS + 4));
        assert!(done.events.iter().filter(|event| event.failed()).count() > done.events.len() / 2);
        assert!(done.events.windows(2).all(|pair| pair[0].t <= pair[1].t));
    }

    #[test]
    fn malformed_lines_and_odd_text_never_break_the_reader() {
        let mut reader = Reader::new(scrubber());
        reader.read("\nno time here\n12\n13 INFO\n14 INFO  diag/x a=\"unterminated è\n15 INFO  input/é k=v\n16 INFO  /users/\n17 INFO  è=é ://\n18 OTHER x\n");
        let done = reader.finish(usize::MAX);
        assert_eq!(done.events.len(), 4);
        assert_eq!(user_folders(r"\Users\"), r"\Users\");
        assert_eq!(user_folders("/Users/anna"), "/Users/~");
        assert_eq!(web_addresses("https://"), "https://");
        assert_eq!(fields_of("a=1 b=\"x y\" c").0.len(), 2);
    }
}
