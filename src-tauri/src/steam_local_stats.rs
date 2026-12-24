//! Achievements as the Steam client keeps them on this PC.
//!
//! Steam writes `appcache/stats/UserGameStats_<account>_<appid>.bin` the moment a game stores an
//! unlock, long before its web pages answer with it. Reading that file lets Aster announce an
//! achievement when it happens. The files are read only: Aster never writes to Steam's cache.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// One node of Valve's binary key-values format.
#[derive(Debug, PartialEq)]
enum Node {
    Map(Vec<(String, Node)>),
    Text(String),
    Number(i64),
}

impl Node {
    fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Node::Map(items) => items.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)).map(|(_, node)| node),
            _ => None,
        }
    }

    fn items(&self) -> &[(String, Node)] {
        match self { Node::Map(items) => items, _ => &[] }
    }

    fn text(&self) -> Option<&str> {
        match self { Node::Text(text) => Some(text), _ => None }
    }

    fn number(&self) -> Option<i64> {
        match self {
            Node::Number(value) => Some(*value),
            Node::Text(text) => text.trim().parse().ok(),
            Node::Map(_) => None,
        }
    }
}

const DEPTH: usize = 16;
/// The largest schema seen on a real library is under 2 MB; anything far beyond is not a stats file.
const LARGEST: u64 = 24 * 1024 * 1024;

fn text(bytes: &[u8], at: &mut usize) -> Option<String> {
    let end = bytes.get(*at..)?.iter().position(|byte| *byte == 0)? + *at;
    let value = String::from_utf8_lossy(&bytes[*at..end]).into_owned();
    *at = end + 1;
    Some(value)
}

fn take<const N: usize>(bytes: &[u8], at: &mut usize) -> Option<[u8; N]> {
    let value = bytes.get(*at..*at + N)?.try_into().ok()?;
    *at += N;
    Some(value)
}

fn map(bytes: &[u8], at: &mut usize, depth: usize) -> Option<Node> {
    if depth > DEPTH { return None; }
    let mut items = Vec::new();
    loop {
        let kind = *bytes.get(*at)?;
        *at += 1;
        // 8 closes a map; 11 is the alternative end marker of newer files.
        if kind == 8 || kind == 11 { return Some(Node::Map(items)); }
        let name = text(bytes, at)?;
        let value = match kind {
            0 => map(bytes, at, depth + 1)?,
            1 => Node::Text(text(bytes, at)?),
            2 | 4 | 6 => Node::Number(i32::from_le_bytes(take(bytes, at)?) as u32 as i64),
            3 => { take::<4>(bytes, at)?; Node::Number(0) }
            7 => Node::Number(u64::from_le_bytes(take(bytes, at)?) as i64),
            10 => Node::Number(i64::from_le_bytes(take(bytes, at)?)),
            _ => return None,
        };
        items.push((name, value));
    }
}

fn parse(bytes: &[u8]) -> Option<Node> {
    let mut at = 0;
    let mut items = Vec::new();
    // The top level has no closing marker of its own: it ends with the file.
    while at < bytes.len() {
        let kind = bytes[at];
        at += 1;
        if kind == 8 || kind == 11 { break; }
        let name = text(bytes, &mut at)?;
        let value = match kind {
            0 => map(bytes, &mut at, 1)?,
            1 => Node::Text(text(bytes, &mut at)?),
            2 => Node::Number(i32::from_le_bytes(take(bytes, &mut at)?) as u32 as i64),
            _ => return None,
        };
        items.push((name, value));
    }
    Some(Node::Map(items))
}

fn read(path: &Path) -> Option<Node> {
    if std::fs::metadata(path).ok()?.len() > LARGEST { return None; }
    parse(&std::fs::read(path).ok()?)
}

/// `(stat, bit)` names one achievement inside a game's stats.
pub type Slot = (String, String);

/// What a stats file says is unlocked, with the time Steam recorded for it.
fn unlocked(root: &Node) -> HashMap<Slot, i64> {
    let mut found = HashMap::new();
    let Some(cache) = root.get("cache") else { return found };
    for (stat, node) in cache.items() {
        let Some(times) = node.get("AchievementTimes") else { continue };
        for (bit, time) in times.items() {
            if let Some(time) = time.number().filter(|time| *time > 0) {
                found.insert((stat.clone(), bit.clone()), time);
            }
        }
    }
    found
}

pub struct Described {
    pub slot: Slot,
    pub internal_name: Option<String>,
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
}

fn localized<'a>(node: Option<&'a Node>, language: &str) -> Option<&'a str> {
    let node = node?;
    if let Some(text) = node.text() { return Some(text); }
    [language, "english"].iter().find_map(|key| node.get(key).and_then(Node::text).filter(|text| !text.trim().is_empty()))
        .or_else(|| node.items().iter().find_map(|(key, value)| (key != "token").then(|| value.text()).flatten()))
}

fn described(schema: &Node, appid: u32, slot: &Slot, language: &str) -> Option<Described> {
    let stats = schema.items().first().map(|(_, node)| node)?.get("stats")?;
    let bit = stats.get(&slot.0)?.get("bits")?.get(&slot.1)?;
    let display = bit.get("display")?;
    let name = localized(display.get("name"), language)?.trim().to_owned();
    if name.is_empty() { return None; }
    let icon = display.get("icon").and_then(Node::text).map(str::trim)
        .filter(|file| !file.is_empty() && file.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'_'))
        .map(|file| format!("https://cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/{appid}/{file}"));
    Some(Described {
        slot: slot.clone(),
        internal_name: bit.get("name").and_then(Node::text).filter(|s| !s.is_empty()).map(str::to_owned),
        name,
        description: localized(display.get("desc"), language).unwrap_or_default().trim().to_owned(),
        icon,
    })
}

fn icon_file(appid: u32, display: &Node, key: &str) -> Option<String> {
    display.get(key).and_then(Node::text).map(str::trim)
        .filter(|file| !file.is_empty() && file.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'_'))
        .map(|file| format!("https://cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/{appid}/{file}"))
}

/// A game's whole list as the Steam client keeps it on this PC: the definitions from its schema
/// file, the unlocks from the player's stats file. English, as the web read is. None unless both
/// files are there and readable; a game never played on this PC has no stats file.
pub(crate) fn local_list(appid: u32, account: u64) -> Option<Vec<crate::model::Achievement>> {
    let dir = crate::library::steam::steam_root()?.join("appcache").join("stats");
    let schema = read(&dir.join(format!("UserGameStatsSchema_{appid}.bin")))?;
    let stats = read(&dir.join(format!("UserGameStats_{}_{appid}.bin", Watch::account_number(account))))?;
    stats.get("cache")?;
    Some(listed(&schema, &stats, appid)).filter(|list| !list.is_empty())
}

fn listed(schema: &Node, stats: &Node, appid: u32) -> Vec<crate::model::Achievement> {
    let earned = unlocked(stats);
    let mut list = Vec::new();
    let Some(defined) = schema.items().first().and_then(|(_, node)| node.get("stats")) else { return list };
    for (stat, node) in defined.items() {
        let Some(bits) = node.get("bits") else { continue };
        for (bit, entry) in bits.items() {
            let Some(display) = entry.get("display") else { continue };
            let Some(name) = localized(display.get("name"), "english").map(str::trim).filter(|name| !name.is_empty()) else { continue };
            let at = earned.get(&(stat.clone(), bit.clone())).copied();
            let icon = if at.is_some() { icon_file(appid, display, "icon") }
                else { icon_file(appid, display, "icon_gray").or_else(|| icon_file(appid, display, "icon")) };
            list.push(crate::model::Achievement {
                provider_id: entry.get("name").and_then(Node::text).filter(|id| !id.is_empty()).map(str::to_owned),
                name: name.to_owned(),
                description: localized(display.get("desc"), "english").unwrap_or_default().trim().to_owned(),
                icon,
                unlocked: at.is_some(),
                unlocked_at: at,
                rarity: None,
                gamerscore: None,
                progress: None,
                secret: at.is_none() && display.get("hidden").and_then(Node::number).unwrap_or(0) != 0,
            });
        }
    }
    list.sort_by_key(|item| !item.unlocked);
    list
}

/// Steam's own name for an interface language of Aster.
pub fn steam_language(language: &str) -> &'static str {
    match language {
        "it" => "italian", "fr" => "french", "de" => "german", "es" => "spanish", "ru" => "russian",
        _ => "english",
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Identity {
    pub client: Option<u64>,
    pub linked: Option<u64>,
    pub linked_signed_in: bool,
}

impl Identity {
    pub fn local_account(self) -> Option<u64> {
        self.client.or(self.linked.filter(|_| self.linked_signed_in))
    }

    pub fn can_read_web(self) -> bool {
        self.linked_signed_in && self.linked.is_none_or(|linked| self.matches_client(linked))
    }

    pub fn matches_client(self, account: u64) -> bool {
        self.client.is_none_or(|client| Watch::account_number(client) == Watch::account_number(account))
    }

    pub fn accepts_web_reply(self, current: Self, account: u64) -> bool {
        let account = Watch::account_number(account);
        self.linked_signed_in
            && self.linked.map(Watch::account_number).is_none_or(|linked| linked == account)
            && current.linked_signed_in
            && current.linked.map(Watch::account_number) == Some(account)
            && self.client.map(Watch::account_number) == current.client.map(Watch::account_number)
            && current.matches_client(account)
    }
}

/// The active player may differ from both the library owner and the last login on disk.
/// A zero value means signed out. Only an unavailable registry entry allows a file fallback.
pub(crate) fn active_user() -> Option<u32> {
    #[cfg(windows)]
    {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Valve\Steam\ActiveProcess")
            .ok()?.get_value("ActiveUser").ok()
    }
    #[cfg(not(windows))]
    { None }
}

/// Re-resolve Steam's identity when its login file or the detected play session changes.
pub(crate) struct LoginCache {
    path: PathBuf,
    stamp: Option<(Option<SystemTime>, u64)>,
    session: Option<i64>,
    account: Option<u64>,
}

impl LoginCache {
    pub fn new(path: PathBuf) -> Self {
        Self { path, stamp: None, session: None, account: None }
    }

    pub fn account(&mut self, started_at: i64, resolve: impl FnOnce() -> Option<u64>) -> Option<u64> {
        let stamp = std::fs::metadata(&self.path).ok().map(|data| (data.modified().ok(), data.len()));
        if self.stamp != stamp || self.session != Some(started_at) {
            self.account = resolve();
            self.stamp = stamp;
            self.session = Some(started_at);
        }
        self.account
    }
}

/// The local stats of a game for one resolved Steam identity.
pub struct Watch {
    dir: PathBuf,
    appid: u32,
    account: Option<u64>,
    stamp: Vec<(PathBuf, Option<SystemTime>, u64)>,
    pending: HashMap<Slot, i64>,
    schema_ready: bool,
    announced: HashMap<u64, HashSet<Slot>>,
    // A changed timestamp alone is not a new unlock while the slot remains present.
    history: HashMap<u64, HashSet<Slot>>,
}

impl Watch {
    /// Steam may create its cache only after the first game is running.
    pub fn start(dir: PathBuf, appid: u32, account: Option<u64>) -> Option<Self> {
        if appid == 0 || dir.is_file() { return None; }
        Some(Self {
            dir, appid, account: account.map(Self::account_number), stamp: Vec::new(),
            pending: HashMap::new(), announced: HashMap::new(), schema_ready: false,
            history: HashMap::new(),
        })
    }

    pub fn account_number(account: u64) -> u64 {
        // Steam names stats files with the 32-bit account number.
        const STEAM_ID64_BASE: u64 = 76_561_197_960_265_728;
        account.checked_sub(STEAM_ID64_BASE).unwrap_or(account)
    }

    pub fn set_account(&mut self, account: Option<u64>) {
        let account = account.map(Self::account_number);
        if self.account != account {
            self.account = account;
            self.stamp.clear();
            self.schema_ready = false;
            self.pending.clear();
        }
    }

    fn files(&self) -> Vec<PathBuf> {
        let Some(account) = self.account else { return Vec::new() };
        let path = self.dir.join(format!("UserGameStats_{account}_{}.bin", self.appid));
        path.is_file().then_some(path).into_iter().collect()
    }

    pub(super) fn stamps(&self) -> Vec<(PathBuf, Option<SystemTime>, u64)> {
        self.files().into_iter().map(|path| {
            let data = std::fs::metadata(&path).ok();
            (path, data.as_ref().and_then(|data| data.modified().ok()), data.map_or(0, |data| data.len()))
        }).collect()
    }

    // Steam may have a stats directory before it has downloaded either file for this game.
    pub fn readable(&mut self) -> bool {
        // Pending timestamps alone cannot supply names or IDs without the schema.
        if self.stamp.is_empty() || self.stamp != self.stamps() { return false; }
        if !self.schema_ready {
            let path = self.dir.join(format!("UserGameStatsSchema_{}.bin", self.appid));
            self.schema_ready = read(&path).is_some_and(|root|
                root.items().first().and_then(|(_, node)| node.get("stats")).is_some());
        }
        self.schema_ready
    }

    // A persistently malformed local file should not veto the online fallback forever.
    pub fn changed_during_request(&self, before: &[(PathBuf, Option<SystemTime>, u64)]) -> bool {
        self.stamps() != before || (!self.pending.is_empty() && !self.schema_ready
            && read(&self.dir.join(format!("UserGameStatsSchema_{}.bin", self.appid)))
                .is_some_and(|root| root.items().first().and_then(|(_, node)| node.get("stats")).is_some()))
    }

    fn snapshot(&self, stamp: &[(PathBuf, Option<SystemTime>, u64)]) -> Option<HashMap<Slot, i64>> {
        let mut all = HashMap::new();
        for (path, _, _) in stamp {
            let root = read(path)?;
            root.get("cache")?;
            all.extend(unlocked(&root));
        }
        Some(all)
    }

    /// Achievements confirmed during the current game session.
    pub fn changed(&mut self, language: &str, started_at: i64) -> Vec<(Described, i64)> {
        self.changed_at(language, started_at, crate::model::now())
    }

    fn changed_at(&mut self, language: &str, started_at: i64, checked_at: i64) -> Vec<(Described, i64)> {
        let Some(account) = self.account else { return Vec::new(); };
        let stamp = self.stamps();
        if stamp != self.stamp {
            // Steam replaces this file while running. A sharing violation or a partial
            // write is not a new baseline, even if size and mtime do not change again.
            let Some(snapshot) = self.snapshot(&stamp) else { return Vec::new(); };
            // A complete replacement revokes pending entries absent from the new snapshot.
            self.pending.clear();
            // A temporarily missing file is not evidence that an achievement was reset.
            let history = self.history.entry(account).or_default();
            if !stamp.is_empty() { history.retain(|slot| snapshot.contains_key(slot)); }
            // Keep the existing allowance for corrected clocks near the session start.
            const CLOCK_SKEW_SECONDS: i64 = 120;
            for (slot, time) in snapshot {
                if time < started_at.saturating_sub(CLOCK_SKEW_SECONDS) {
                    history.insert(slot);
                    continue;
                }
                if history.contains(&slot) { continue; }
                if time >= started_at && !self.announced.get(&account).is_some_and(|known| known.contains(&slot)) {
                    self.pending.insert(slot, time);
                }
            }
            self.stamp = stamp;
        }
        // A watch can outlive a session while the store finishes syncing.
        self.pending.retain(|_, time| *time >= started_at);
        if !self.pending.values().any(|time| *time <= checked_at) { return Vec::new(); }
        // A new game's descriptions can arrive after it writes its first unlock.
        let Some(schema) = read(&self.dir.join(format!("UserGameStatsSchema_{}.bin", self.appid))) else { return Vec::new(); };
        let mut fresh = Vec::new();
        let announced = self.announced.entry(account).or_default();
        self.pending.retain(|slot, time| {
            if *time > checked_at { return true; }
            let Some(item) = described(&schema, self.appid, slot, language) else { return true; };
            announced.insert(slot.clone());
            fresh.push((slot.clone(), *time, item));
            false
        });
        fresh.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        fresh.into_iter().map(|(_, time, item)| (item, time)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The stats file of a real game, as Steam wrote it: six achievements unlocked at one time.
    const STATS: &[u8] = &[
        0x00, 0x63, 0x61, 0x63, 0x68, 0x65, 0x00, 0x02, 0x63, 0x72, 0x63, 0x00, 0x70, 0xed, 0x8f, 0x22, 0x02, 0x50, 0x65, 0x6e,
        0x64, 0x69, 0x6e, 0x67, 0x43, 0x68, 0x61, 0x6e, 0x67, 0x65, 0x73, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x31, 0x00, 0x02,
        0x64, 0x61, 0x74, 0x61, 0x00, 0x19, 0x04, 0x30, 0x00, 0x00, 0x41, 0x63, 0x68, 0x69, 0x65, 0x76, 0x65, 0x6d, 0x65, 0x6e,
        0x74, 0x54, 0x69, 0x6d, 0x65, 0x73, 0x00, 0x02, 0x30, 0x00, 0xea, 0x6a, 0x55, 0x69, 0x02, 0x33, 0x00, 0xea, 0x6a, 0x55,
        0x69, 0x02, 0x34, 0x00, 0xea, 0x6a, 0x55, 0x69, 0x02, 0x31, 0x30, 0x00, 0xea, 0x6a, 0x55, 0x69, 0x02, 0x32, 0x30, 0x00,
        0xea, 0x6a, 0x55, 0x69, 0x02, 0x32, 0x31, 0x00, 0xea, 0x6a, 0x55, 0x69, 0x08, 0x08, 0x08, 0x08,
    ];

    fn entry(kind: u8, name: &str) -> Vec<u8> {
        let mut bytes = vec![kind];
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(0);
        bytes
    }

    fn string(name: &str, value: &str) -> Vec<u8> {
        let mut bytes = entry(1, name);
        bytes.extend_from_slice(value.as_bytes());
        bytes.push(0);
        bytes
    }

    fn schema() -> Vec<u8> {
        schema_with_bits(&["22"])
    }

    fn schema_with_bits(bits: &[&str]) -> Vec<u8> {
        let mut bytes = entry(0, "2698940");
        bytes.extend(entry(0, "stats"));
        bytes.extend(entry(0, "1"));
        bytes.extend(entry(0, "bits"));
        for bit in bits {
            bytes.extend(entry(0, bit));
            bytes.extend(string("name", &format!("Ach_{bit}")));
            bytes.extend(entry(0, "display"));
            bytes.extend(entry(0, "name"));
            bytes.extend(string("english", "The Big League"));
            bytes.extend(string("italian", "Tra i più grandi"));
            bytes.push(8);
            bytes.extend(entry(0, "desc"));
            bytes.extend(string("english", "Complete 15 events"));
            bytes.push(8);
            bytes.extend(string("icon", "42cf0626.jpg"));
            bytes.extend([8, 8]);
        }
        bytes.extend([8, 8, 8, 8]);
        bytes
    }

    #[test]
    fn the_local_files_give_the_whole_list_with_the_unlocked_first() {
        let schema = parse(&schema_with_bits(&["22", "23"])).unwrap();
        let times = Node::Map(vec![("23".into(), Node::Number(1_700_000_000))]);
        let stats = Node::Map(vec![("cache".into(), Node::Map(vec![
            ("1".into(), Node::Map(vec![("AchievementTimes".into(), times)])),
        ]))]);
        let list = listed(&schema, &stats, 2698940);
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].provider_id.as_deref(), list[0].unlocked, list[0].unlocked_at), (Some("Ach_23"), true, Some(1_700_000_000)));
        assert_eq!((list[1].provider_id.as_deref(), list[1].unlocked), (Some("Ach_22"), false));
        assert_eq!(list[0].name, "The Big League");
        assert!(list[1].icon.as_deref().is_some_and(|icon| icon.ends_with("/2698940/42cf0626.jpg")));
    }

    #[test]
    fn reads_the_unlock_times_steam_wrote() {
        let found = unlocked(&parse(STATS).unwrap());
        let mut bits: Vec<_> = found.keys().map(|(stat, bit)| format!("{stat}:{bit}")).collect();
        bits.sort();
        assert_eq!(bits, ["1:0", "1:10", "1:20", "1:21", "1:3", "1:4"]);
        assert!(found.values().all(|time| *time == 0x69556aea));
    }

    #[test]
    fn a_truncated_file_is_refused_instead_of_half_read() {
        assert!(parse(&STATS[..STATS.len() - 20]).is_none());
        assert!(unlocked(&parse(&[]).unwrap()).is_empty());
    }

    #[test]
    fn names_follow_the_language_and_fall_back_to_english() {
        let root = parse(&schema()).unwrap();
        let slot = ("1".to_owned(), "22".to_owned());
        let italian = described(&root, 2698940, &slot, "italian").unwrap();
        assert_eq!(italian.name, "Tra i più grandi");
        assert_eq!(italian.description, "Complete 15 events");
        assert_eq!(italian.icon.as_deref(), Some("https://cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/2698940/42cf0626.jpg"));
        assert_eq!(described(&root, 2698940, &slot, "german").unwrap().name, "The Big League");
        assert!(described(&root, 2698940, &("1".to_owned(), "23".to_owned()), "english").is_none());
    }

    #[test]
    fn a_watch_reports_each_new_unlock_once() {
        let dir = std::env::temp_dir().join(format!("aster-steam-stats-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("UserGameStatsSchema_2698940.bin"), schema()).unwrap();
        let stats = dir.join("UserGameStats_7_2698940.bin");
        std::fs::write(&stats, STATS).unwrap();
        let mut watch = Watch::start(dir.clone(), 2698940, Some(7)).unwrap();
        assert!(watch.changed_at("italian", 0x69556aeb, 0x69556b00).is_empty(), "what was unlocked before the session is history");

        // Steam adds bit 22 to the same file.
        let mut next = STATS[..STATS.len() - 4].to_vec();
        next.extend(entry(2, "22"));
        next.extend(0x69556b00u32.to_le_bytes());
        next.extend([8, 8, 8, 8]);
        std::fs::write(&stats, next).unwrap();
        let mut delayed = Watch::start(dir.clone(), 2698940, Some(76_561_197_960_265_735)).unwrap();
        let mut different_account = Watch::start(dir.clone(), 2698940, Some(8)).unwrap();
        assert!(different_account.changed_at("italian", 0x69556aeb, 0x69556b00).is_empty());
        let schema_path = dir.join("UserGameStatsSchema_2698940.bin");
        std::fs::remove_file(&schema_path).unwrap();
        assert!(delayed.changed_at("italian", 0x69556aeb, 0x69556b00).is_empty());
        std::fs::write(schema_path, schema()).unwrap();
        assert_eq!(delayed.changed_at("italian", 0x69556aeb, 0x69556b00)[0].1, 0x69556b00);
        assert!(delayed.changed_at("italian", 0x69556aeb, 0x69556b00).is_empty());
        let found = watch.changed_at("italian", 0x69556aeb, 0x69556b00);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0.name, "Tra i più grandi");
        assert_eq!(found[0].1, 0x69556b00);
        assert!(watch.changed_at("italian", 0x69556aeb, 0x69556b00).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }


    struct Scratch(PathBuf);

    impl Scratch {
        fn new(case: &str) -> Self {
            let path = std::env::temp_dir().join(format!("aster-steam-stats-{}-{case}", std::process::id()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn watch(&self, account: u64) -> Watch {
            Watch::start(self.0.clone(), 2698940, Some(account)).unwrap()
        }

        fn schema(&self) {
            std::fs::write(self.0.join("UserGameStatsSchema_2698940.bin"), schema_with_bits(&["22", "23", "24"])).unwrap();
        }

        fn stats(&self, account: u64, revision: u64, times: &[(&str, u32)]) {
            use std::io::Write;
            let mut bytes = STATS[..STATS.len() - 4].to_vec();
            for (slot, time) in times {
                bytes.extend(entry(2, slot));
                bytes.extend(time.to_le_bytes());
            }
            bytes.extend([8, 8, 8, 8]);
            let mut file = std::fs::File::create(self.0.join(format!("UserGameStats_{account}_2698940.bin"))).unwrap();
            file.write_all(&bytes).unwrap();
            // The test changes values in a same-length file without waiting on filesystem time.
            file.set_times(std::fs::FileTimes::new().set_modified(
                SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + revision),
            )).unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            for name in ["UserGameStatsSchema_2698940.bin", "UserGameStats_7_2698940.bin", "UserGameStats_8_2698940.bin", "loginusers.vdf"] {
                let _ = std::fs::remove_file(self.0.join(name));
            }
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn unavailable_local_stats_do_not_claim_the_web_session() {
        let scratch = Scratch::new("web-fallback");
        let mut watch = scratch.watch(7);
        assert!(!watch.readable());
        let before = watch.stamps();
        scratch.stats(7, 1, &[]);
        assert!(watch.changed_during_request(&before));
        let present = watch.stamps();
        assert!(!watch.changed_during_request(&present));
        assert!(watch.changed_at("english", 1, 2).is_empty());
        assert!(!watch.readable());
        assert!(!watch.changed_during_request(&present));
        scratch.schema();
        assert!(watch.changed_during_request(&present));
        assert!(watch.readable());
        watch.set_account(Some(8));
        assert!(!watch.readable());
    }

    fn times(found: Vec<(Described, i64)>) -> Vec<i64> {
        found.into_iter().map(|(_, time)| time).collect()
    }

    #[test]
    fn synced_history_and_future_entries_do_not_count_as_current_unlocks() {
        let scratch = Scratch::new("synced");
        scratch.schema();
        let mut watch = scratch.watch(7);
        let start = 0x69556b00;
        assert!(watch.changed_at("english", start, start + 1).is_empty());
        scratch.stats(7, 1, &[("22", start as u32 - 1), ("23", start as u32), ("24", start as u32 + 5)]);
        assert_eq!(times(watch.changed_at("english", start, start + 1)), [start]);
        assert!(watch.changed_at("english", start, start + 4).is_empty());
        assert_eq!(times(watch.changed_at("english", start, start + 5)), [start + 5]);
        assert!(watch.changed_at("english", start, start + 6).is_empty());
    }

    #[test]
    fn late_schema_cannot_announce_a_slot_missing_from_replaced_stats() {
        let scratch = Scratch::new("replaced-pending");
        let start = 0x69556b00;
        scratch.stats(7, 1, &[("22", start as u32)]);
        let mut watch = scratch.watch(7);
        assert!(watch.changed_at("english", start, start + 1).is_empty());
        scratch.stats(7, 2, &[("23", start as u32 + 2)]);
        scratch.schema();
        let fresh = watch.changed_at("english", start, start + 3);
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].0.internal_name.as_deref(), Some("Ach_23"));
    }

    #[test]
    fn old_slots_stay_quiet_across_rewrites_but_other_unlocks_arrive() {
        let scratch = Scratch::new("synced-again");
        scratch.schema();
        let start = 0x69556b00;
        let mut watch = scratch.watch(7);
        scratch.stats(7, 1, &[("22", start as u32 - 86_400)]);
        assert!(watch.changed_at("english", start, start + 1).is_empty());
        scratch.stats(7, 2, &[("22", start as u32 + 5)]);
        assert!(watch.changed_at("english", start, start + 6).is_empty());
        scratch.stats(7, 3, &[("22", start as u32 + 5), ("23", start as u32 + 9)]);
        assert_eq!(times(watch.changed_at("english", start, start + 10)), [start + 9]);
    }

    #[test]
    fn reconnect_history_is_scoped_to_the_active_account() {
        let scratch = Scratch::new("synced-account");
        scratch.schema();
        let start = 0x69556b00;
        let mut watch = scratch.watch(7);
        scratch.stats(7, 1, &[("22", start as u32 - 86_400)]);
        assert!(watch.changed_at("english", start, start + 1).is_empty());
        watch.set_account(None);
        scratch.stats(7, 2, &[("22", start as u32 + 2)]);
        assert!(watch.changed_at("english", start, start + 2).is_empty());
        watch.set_account(Some(8));
        scratch.stats(8, 1, &[("22", start as u32 + 3)]);
        assert_eq!(times(watch.changed_at("english", start, start + 3)), [start + 3]);
        watch.set_account(Some(76_561_197_960_265_735));
        assert!(watch.changed_at("english", start, start + 4).is_empty());
    }

    #[test]
    fn temporary_loss_of_stats_is_not_an_achievement_reset() {
        let scratch = Scratch::new("synced-renamed");
        scratch.schema();
        let start = 0x69556b00;
        let mut watch = scratch.watch(7);
        scratch.stats(7, 1, &[("22", start as u32 - 86_400)]);
        assert!(watch.changed_at("english", start, start + 1).is_empty());
        std::fs::remove_file(scratch.0.join("UserGameStats_7_2698940.bin")).unwrap();
        assert!(watch.changed_at("english", start, start + 2).is_empty());
        scratch.stats(7, 2, &[("22", start as u32 + 3)]);
        assert!(watch.changed_at("english", start, start + 4).is_empty());
        scratch.stats(7, 3, &[]);
        assert!(watch.changed_at("english", start, start + 5).is_empty());
        scratch.stats(7, 4, &[("22", start as u32 + 6)]);
        assert_eq!(times(watch.changed_at("english", start, start + 6)), [start + 6]);
    }

    #[test]
    fn corrected_stale_timestamp_can_be_reported_when_schema_arrives() {
        let scratch = Scratch::new("corrected");
        let start = 0x69556b00;
        scratch.stats(7, 1, &[("22", start as u32 - 1)]);
        let mut watch = scratch.watch(7);
        assert!(watch.changed_at("english", start, start + 1).is_empty());
        scratch.stats(7, 2, &[("22", start as u32 + 2)]);
        assert!(watch.changed_at("english", start, start + 2).is_empty());
        scratch.schema();
        assert_eq!(times(watch.changed_at("english", start, start + 3)), [start + 2]);
        watch.set_account(Some(76_561_197_960_265_735));
        scratch.stats(7, 3, &[("22", start as u32 + 4)]);
        assert!(watch.changed_at("english", start, start + 5).is_empty());
    }

    #[test]
    fn new_session_on_same_watch_keeps_only_its_unannounced_unlocks() {
        let scratch = Scratch::new("new-session");
        let start = 0x69556b00;
        scratch.stats(7, 1, &[("22", start as u32 + 3)]);
        let mut watch = scratch.watch(7);
        assert!(watch.changed_at("english", start, start + 6).is_empty());
        scratch.schema();
        assert!(watch.changed_at("english", start + 10, start + 11).is_empty());
        scratch.stats(7, 2, &[("22", start as u32 + 3), ("23", start as u32 + 11)]);
        assert_eq!(times(watch.changed_at("english", start + 10, start + 11)), [start + 11]);
        scratch.stats(7, 3, &[("22", start as u32 + 3), ("23", start as u32 + 12), ("24", start as u32 + 13)]);
        assert_eq!(times(watch.changed_at("english", start + 12, start + 13)), [start + 13]);
    }

    #[test]
    fn new_account_can_unlock_same_slot_without_replaying_its_history() {
        let scratch = Scratch::new("new-account");
        scratch.schema();
        let start = 0x69556b00;
        scratch.stats(7, 1, &[("22", start as u32 + 1)]);
        scratch.stats(8, 1, &[("22", start as u32 - 1)]);
        let mut watch = scratch.watch(7);
        assert_eq!(times(watch.changed_at("english", start, start + 1)), [start + 1]);
        watch.set_account(Some(8));
        assert!(watch.changed_at("english", start + 10, start + 11).is_empty());
        scratch.stats(8, 2, &[("22", start as u32 + 12)]);
        assert_eq!(times(watch.changed_at("english", start + 10, start + 12)), [start + 12]);
        assert!(watch.changed_at("english", start + 10, start + 13).is_empty());
    }


    #[test]
    fn unknown_account_never_combines_another_players_fresh_unlock() {
        let scratch = Scratch::new("unknown-player");
        scratch.schema();
        let start = 0x69556b00;
        scratch.stats(7, 1, &[("22", start as u32 + 1)]);
        scratch.stats(8, 1, &[("23", start as u32 + 2)]);
        let mut watch = Watch::start(scratch.0.clone(), 2698940, None).unwrap();
        assert!(watch.changed_at("english", start, start + 3).is_empty());
        watch.set_account(Some(76_561_197_960_265_736));
        assert_eq!(times(watch.changed_at("english", start, start + 3)), [start + 2]);
        assert!(watch.changed_at("english", start, start + 4).is_empty());
    }

    #[test]
    fn login_identity_is_refreshed_only_when_login_or_session_changes() {
        let scratch = Scratch::new("login-cache");
        let path = scratch.0.join("loginusers.vdf");
        let mut cache = LoginCache::new(path.clone());
        assert_eq!(cache.account(100, || None), None);
        assert_eq!(cache.account(100, || panic!("unchanged login state")), None);
        std::fs::write(&path, "first identity").unwrap();
        assert_eq!(cache.account(100, || Some(7)), Some(7));
        assert_eq!(cache.account(100, || panic!("stable login file")), Some(7));
        std::fs::write(&path, "another identity").unwrap();
        assert_eq!(cache.account(100, || Some(8)), Some(8));
        assert_eq!(cache.account(101, || Some(8)), Some(8));
        std::fs::remove_file(path).unwrap();
        assert_eq!(cache.account(101, || None), None);
    }


    #[test]
    fn retained_id_from_signed_out_link_cannot_supply_local_or_web_identity() {
        let signed_out = Identity { client: None, linked: Some(7), linked_signed_in: false };
        assert_eq!(signed_out.local_account(), None);
        assert!(!signed_out.can_read_web());
        let signed_in = Identity { linked_signed_in: true, ..signed_out };
        assert_eq!(signed_in.local_account(), Some(7));
        assert!(signed_in.can_read_web());
        assert_eq!(Identity { client: Some(8), ..signed_out }.local_account(), Some(8));
    }

    #[test]
    fn verified_client_takes_priority_and_rejects_another_accounts_web_records() {
        let client = Identity { client: Some(8), linked: Some(7), linked_signed_in: true };
        assert_eq!(client.local_account(), Some(8));
        assert!(!client.can_read_web());
        assert!(!client.matches_client(7));
        assert!(client.matches_client(76_561_197_960_265_736));
        assert!(Identity { linked: Some(76_561_197_960_265_736), ..client }.can_read_web());
        let unknown_link = Identity { linked: None, ..client };
        assert!(unknown_link.can_read_web());
        assert!(!unknown_link.matches_client(7));
    }


    #[test]
    fn original_account_returning_within_same_session_does_not_repeat_unlock() {
        let scratch = Scratch::new("returning-account");
        scratch.schema();
        let start = 0x69556b00;
        scratch.stats(7, 1, &[("22", start as u32 + 1)]);
        scratch.stats(8, 1, &[("23", start as u32 + 2)]);
        let mut watch = scratch.watch(7);
        assert_eq!(times(watch.changed_at("english", start, start + 1)), [start + 1]);
        watch.set_account(Some(8));
        assert_eq!(times(watch.changed_at("english", start, start + 2)), [start + 2]);
        watch.set_account(Some(76_561_197_960_265_735));
        assert!(watch.changed_at("english", start, start + 3).is_empty());
        scratch.stats(7, 2, &[("22", start as u32 + 1), ("24", start as u32 + 4)]);
        assert_eq!(times(watch.changed_at("english", start, start + 4)), [start + 4]);
    }

    #[test]
    fn web_reply_requires_same_authorized_link_and_client_after_request() {
        let linked = Identity { client: None, linked: Some(7), linked_signed_in: true };
        let same = Identity { linked: Some(76_561_197_960_265_735), ..linked };
        assert!(linked.accepts_web_reply(same, 7));
        assert!(!linked.accepts_web_reply(Identity { linked_signed_in: false, ..same }, 7));
        assert!(!linked.accepts_web_reply(Identity { linked: Some(8), ..same }, 8));
        assert!(!linked.accepts_web_reply(Identity { linked: None, ..same }, 7));

        let unknown_at_start = Identity { linked: None, ..linked };
        assert!(unknown_at_start.accepts_web_reply(same, 7));
        let client = Identity { client: Some(7), ..linked };
        assert!(client.accepts_web_reply(Identity { client: Some(76_561_197_960_265_735), ..same }, 7));
        assert!(!client.accepts_web_reply(Identity { client: Some(8), ..same }, 7));
        assert!(!client.accepts_web_reply(same, 7));
    }
}
