//! What the Battle.net Agent records about the games it manages, read from its own database
//! (`%ProgramData%\Battle.net\Agent\product.db`). Aster never talks to the Agent: its local service
//! only answers clients that present themselves as Blizzard's own app, and Aster doesn't pretend to
//! be anything else. Battle.net does the work; Aster reads the file it keeps and shows the progress.
//!
//! The field numbers of product.db follow the layout Lutris reads in
//! lutris/util/battlenet/product_db.py (GPL-3.0-or-later, https://github.com/lutris/lutris).
//! The progress records next to them were read off a real product.db written by Agent 2.42.

use std::path::{Path, PathBuf};

const MAX_DB_SIZE: u64 = 8 * 1024 * 1024;

/// A download Battle.net reports for one game: how far along, and the bytes behind it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Transfer {
    /// From 0 to 1, as the Agent writes it.
    pub progress: f64,
    pub total: u64,
    pub remaining: u64,
}

/// One game, as the Agent has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Product {
    /// The install UID, the same `--uid` Windows' uninstall entry carries (`wlby`, `prometheus`).
    pub uid: String,
    /// Blizzard's product code for the public version service (`wlby`, `pro`).
    pub code: String,
    pub path: Option<PathBuf>,
    /// The region Battle.net serves the game from (`eu`, `us`, `kr`, `tw`, `cn`).
    pub region: Option<String>,
    pub installed: bool,
    pub playable: bool,
    pub update_complete: bool,
    pub version: String,
    /// The build configuration the game runs, a 32-character hex key.
    pub build: String,
    pub update: Option<Transfer>,
}

/// What Battle.net is doing with a game right now, when it is doing something.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Activity {
    /// Downloading: percent from 0 to 100 and the bytes so far out of all of them.
    Downloading { percent: f32, downloaded: u64, total: u64 },
    /// The download is in, the Agent is still writing or checking the files.
    Finishing,
}

impl Product {
    pub(crate) fn activity(&self) -> Option<Activity> {
        let update = self.update.filter(|transfer| transfer.progress.is_finite())?;
        let downloading = update.progress < 1.0 || update.remaining > 0;
        if downloading {
            let total = update.total;
            let downloaded = total.saturating_sub(update.remaining.min(total));
            // The Agent's own fraction, kept under 100 until it says the download is over.
            let percent = (update.progress.clamp(0.0, 1.0) * 100.0).min(99.9) as f32;
            return Some(Activity::Downloading { percent, downloaded, total });
        }
        (!self.update_complete || !self.playable).then_some(Activity::Finishing)
    }

    /// Installed, playable and with nothing left to download or apply.
    pub(crate) fn ready(&self) -> bool {
        self.installed && self.playable && self.update_complete && self.activity().is_none()
    }
}

enum Field<'a> { Number(u64), Double(f64), Bytes(&'a [u8]) }

fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 { return Some(value); }
    }
    None
}

/// Every field of one protobuf message, in order. A malformed record gives None, never a guess.
fn fields(bytes: &[u8]) -> Option<Vec<(u32, Field<'_>)>> {
    let mut at = 0;
    let mut out = Vec::new();
    while at < bytes.len() {
        let key = varint(bytes, &mut at)?;
        let number = u32::try_from(key >> 3).ok().filter(|n| *n > 0)?;
        let field = match key & 7 {
            0 => Field::Number(varint(bytes, &mut at)?),
            1 => {
                let raw: [u8; 8] = bytes.get(at..at + 8)?.try_into().ok()?;
                at += 8;
                Field::Double(f64::from_le_bytes(raw))
            }
            2 => {
                let len = usize::try_from(varint(bytes, &mut at)?).ok()?;
                let end = at.checked_add(len).filter(|end| *end <= bytes.len())?;
                let slice = &bytes[at..end];
                at = end;
                Field::Bytes(slice)
            }
            5 => { bytes.get(at..at + 4)?; at += 4; continue; }
            _ => return None,
        };
        out.push((number, field));
    }
    Some(out)
}

fn text(bytes: &[u8]) -> String {
    std::str::from_utf8(bytes).unwrap_or_default().trim().to_owned()
}

fn message<'a>(list: &'a [(u32, Field<'a>)], number: u32) -> Option<&'a [u8]> {
    list.iter().find_map(|(n, field)| match field { Field::Bytes(b) if *n == number => Some(*b), _ => None })
}

fn number(list: &[(u32, Field<'_>)], wanted: u32) -> Option<u64> {
    list.iter().find_map(|(n, field)| match field { Field::Number(v) if *n == wanted => Some(*v), _ => None })
}

fn double(list: &[(u32, Field<'_>)], wanted: u32) -> Option<f64> {
    list.iter().find_map(|(n, field)| match field { Field::Double(v) if *n == wanted => Some(*v), _ => None })
}

fn valid_uid(uid: &str) -> bool {
    !uid.is_empty() && uid.len() <= 48 && uid.as_bytes()[0].is_ascii_alphanumeric()
        && uid.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn install_path(text: &str) -> Option<PathBuf> {
    let path = PathBuf::from(text.replace('/', "\\"));
    // Only a folder on a local drive: never a share, never a relative path.
    match path.components().next() {
        Some(std::path::Component::Prefix(prefix)) if path.is_absolute()
            && matches!(prefix.kind(), std::path::Prefix::Disk(_)) => Some(path),
        _ => None,
    }
}

fn product(bytes: &[u8]) -> Option<Product> {
    let top = fields(bytes)?;
    let uid = message(&top, 1).map(text).unwrap_or_default().to_ascii_lowercase();
    let code = message(&top, 2).map(text).unwrap_or_default().to_ascii_lowercase();
    if !valid_uid(&uid) || !valid_uid(&code) { return None; }
    let mut found = Product { uid, code, ..Default::default() };
    if let Some(settings) = message(&top, 3).and_then(fields) {
        found.path = message(&settings, 1).map(text).as_deref().and_then(install_path);
        found.region = message(&settings, 2).map(text).map(|region| region.to_ascii_lowercase())
            .filter(|region| matches!(region.as_str(), "eu" | "us" | "kr" | "tw" | "cn"));
    }
    if let Some(state) = message(&top, 4).and_then(fields) {
        if let Some(base) = message(&state, 1).and_then(fields) {
            found.installed = number(&base, 1) == Some(1);
            found.playable = number(&base, 2) == Some(1);
            found.update_complete = number(&base, 3) == Some(1);
            found.version = message(&base, 7).map(text).unwrap_or_default();
            let build = message(&base, 12).map(text).unwrap_or_default();
            if build.len() == 32 && build.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { found.build = build; }
        }
        if let Some(update) = message(&state, 4).and_then(fields) {
            if let Some(progress) = double(&update, 2) {
                found.update = Some(Transfer {
                    progress,
                    total: number(&update, 4).unwrap_or_default(),
                    remaining: number(&update, 5).unwrap_or_default(),
                });
            }
        }
    }
    Some(found)
}

/// Every game in a product.db, without the Agent and the Battle.net app themselves.
pub(crate) fn parse(bytes: &[u8]) -> Vec<Product> {
    let Some(top) = fields(bytes) else { return Vec::new() };
    top.iter().filter_map(|(n, field)| match field { Field::Bytes(b) if *n == 1 => product(b), _ => None })
        .filter(|p| !matches!(p.uid.as_str(), "agent" | "battle.net" | "bna") && !matches!(p.code.as_str(), "agent" | "bna"))
        .take(512).collect()
}

fn database() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("ProgramData")?).join(r"Battle.net\Agent\product.db"))
}

fn read(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let info = std::fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > MAX_DB_SIZE { return None; }
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(MAX_DB_SIZE + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_DB_SIZE).then_some(bytes)
}

/// The games the Agent knows on this PC. Empty when Battle.net isn't installed or the file can't be read.
pub(crate) fn products() -> Vec<Product> {
    database().and_then(|path| read(&path)).map(|bytes| parse(&bytes)).unwrap_or_default()
}

/// The Agent's record for one install UID.
pub(crate) fn find(uid: &str) -> Option<Product> {
    let uid = uid.to_ascii_lowercase();
    products().into_iter().find(|p| p.uid == uid)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn key(number: u32, wire: u8, out: &mut Vec<u8>) { push_varint(u64::from(number) << 3 | u64::from(wire), out); }
    fn push_varint(mut n: u64, out: &mut Vec<u8>) {
        loop { let b = (n & 0x7f) as u8; n >>= 7; if n == 0 { out.push(b); break; } out.push(b | 0x80); }
    }
    fn bytes(number: u32, value: &[u8], out: &mut Vec<u8>) { key(number, 2, out); push_varint(value.len() as u64, out); out.extend(value); }
    fn int(number: u32, value: u64, out: &mut Vec<u8>) { key(number, 0, out); push_varint(value, out); }
    fn float(number: u32, value: f64, out: &mut Vec<u8>) { key(number, 1, out); out.extend(value.to_le_bytes()); }

    /// A product.db record shaped like the Agent's, with the fields Aster reads.
    pub(crate) fn record(uid: &str, code: &str, path: &str, flags: (bool, bool, bool), build: &str, update: Option<(f64, u64, u64)>) -> Vec<u8> {
        let mut settings = Vec::new();
        bytes(1, path.as_bytes(), &mut settings);
        bytes(2, b"eu", &mut settings);
        let mut base = Vec::new();
        int(1, flags.0 as u64, &mut base);
        int(2, flags.1 as u64, &mut base);
        int(3, flags.2 as u64, &mut base);
        bytes(7, b"1.1.04062021", &mut base);
        bytes(12, build.as_bytes(), &mut base);
        key(13, 5, &mut base); base.extend([0, 0, 0, 0]);
        let mut state = Vec::new();
        bytes(1, &base, &mut state);
        let mut repair = Vec::new();
        float(1, 0.0, &mut repair);
        bytes(3, &repair, &mut state);
        if let Some((progress, total, remaining)) = update {
            let mut transfer = Vec::new();
            float(2, progress, &mut transfer);
            int(4, total, &mut transfer);
            int(5, remaining, &mut transfer);
            bytes(4, &transfer, &mut state);
        }
        let mut item = Vec::new();
        bytes(1, uid.as_bytes(), &mut item);
        bytes(2, code.as_bytes(), &mut item);
        bytes(3, &settings, &mut item);
        bytes(4, &state, &mut item);
        bytes(8, br#"{"user_install_package_settings":[]}"#, &mut item);
        let mut db = Vec::new();
        bytes(1, &item, &mut db);
        db
    }

    const BUILD: &str = "a3821180eceeda683cf6c7794172f390";

    #[test]
    fn reads_an_installed_game_and_leaves_out_the_client() {
        let mut db = record("agent", "agent", "C:/ProgramData/Battle.net/Agent", (true, true, true), BUILD, Some((1.0, 7, 0)));
        db.extend(record("wlby", "wlby", "E:/Games/Crash Bandicoot 4", (true, true, true), BUILD, Some((1.0, 24_630_225_444, 0))));
        db.extend(record("prometheus", "pro", "D:/Games/Overwatch", (true, true, true), BUILD, None));
        int(6, 4_204_868, &mut db);
        let games = parse(&db);
        assert_eq!(games.len(), 2);
        let crash = &games[0];
        assert_eq!((crash.uid.as_str(), crash.code.as_str(), crash.build.as_str()), ("wlby", "wlby", BUILD));
        assert_eq!(crash.path.as_deref(), Some(Path::new(r"E:\Games\Crash Bandicoot 4")));
        assert_eq!(crash.region.as_deref(), Some("eu"));
        assert!(crash.ready());
        assert_eq!(crash.activity(), None);
        assert_eq!(games[1].code, "pro");
    }

    #[test]
    fn a_download_reports_the_agents_own_numbers() {
        let db = record("fenris", "fenris", "D:/Games/Diablo IV", (false, false, false), "", Some((0.25, 1000, 750)));
        let game = &parse(&db)[0];
        assert_eq!(game.activity(), Some(Activity::Downloading { percent: 25.0, downloaded: 250, total: 1000 }));
        assert!(!game.ready());
        let done = record("fenris", "fenris", "D:/Games/Diablo IV", (true, false, false), "", Some((1.0, 1000, 0)));
        assert_eq!(parse(&done)[0].activity(), Some(Activity::Finishing));
        let nearly = record("fenris", "fenris", "D:/Games/Diablo IV", (true, true, false), "", Some((1.0, 1000, 1)));
        assert!(matches!(parse(&nearly)[0].activity(), Some(Activity::Downloading { percent, .. }) if percent < 100.0));
    }

    #[test]
    fn malformed_or_unsafe_records_are_skipped() {
        assert!(parse(b"\x0a\xff\xff\xff").is_empty());
        assert!(parse(&record("../x", "x", "C:/Games", (true, true, true), BUILD, None)).is_empty());
        let share = parse(&record("wlby", "wlby", "//server/share/game", (true, true, true), BUILD, None));
        assert_eq!(share[0].path, None);
        let odd_build = parse(&record("wlby", "wlby", "C:/Games", (true, true, true), "not-hex", None));
        assert_eq!(odd_build[0].build, "");
    }
}
