//! Andrea, 11 Dec (E60): «Quegli obiettivi si devono vedere, punto e basta». An emulated game finds its RetroAchievements
//! game by itself: a cartridge by the same fingerprint RetroAchievements uses for that ROM, so the exact version
//! (region, revision) is known; a disc by its title in the console's list. A cartridge whose title is there but whose
//! version is not is reported as such: that version has no achievements.
use std::{collections::HashMap, fs::File, io::Read, path::Path, sync::{Arc, Mutex}};

use serde::Deserialize;

pub(crate) const VERSION_UNSUPPORTED: &str = "This version of the game is not supported by RetroAchievements";
pub(crate) const NOT_FOUND: &str = "RetroAchievements does not list this game";
pub(crate) const CONSOLE_UNSUPPORTED: &str = "RetroAchievements does not support this console";
const MAX_LIST: usize = 24 * 1024 * 1024;
const MAX_ROM: u64 = 96 * 1024 * 1024;

/// Aster's console ids → RetroAchievements console ids.
pub(crate) fn console(platform: &str) -> Option<u32> {
    Some(match platform {
        "nes" | "fds" => 7, "snes" => 3, "n64" => 2, "gb" => 4, "gbc" => 6, "gba" => 5, "nds" => 18, "3ds" => 62,
        "gc" => 16, "wii" => 19, "ps1" => 12, "ps2" => 21, "psp" => 41, "saturn" => 39, "dreamcast" => 40, "arcade" => 27,
        _ => return None,
    })
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub(crate) struct Entry {
    #[serde(rename = "ID")]
    pub id: u32,
    pub title: String,
    #[serde(default)]
    pub hashes: Vec<String>,
}

/// One list per console and session: a few megabytes, asked once.
pub(crate) async fn game_list(console: u32, account: &str, key: &str) -> Result<Arc<Vec<Entry>>, String> {
    static LISTS: Mutex<Option<HashMap<u32, Arc<Vec<Entry>>>>> = Mutex::new(None);
    if let Some(list) = LISTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|lists| lists.get(&console).cloned()) {
        return Ok(list);
    }
    let console_id = console.to_string();
    let mut response = crate::achievement_links::client()?
        .get("https://retroachievements.org/API/API_GetGameList.php")
        .query(&[("u", account), ("y", key), ("i", console_id.as_str()), ("h", "1"), ("f", "1")])
        .send().await.map_err(|_| "RetroAchievements unavailable")?;
    if !response.status().is_success() { return Err("RetroAchievements unavailable".into()); }
    let mut content = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "RetroAchievements unavailable")? {
        if content.len() + chunk.len() > MAX_LIST { return Err("RetroAchievements response too large".into()); }
        content.extend_from_slice(&chunk);
    }
    let list: Vec<Entry> = serde_json::from_slice(&content).map_err(|_| "RetroAchievements unavailable")?;
    let list = Arc::new(list.into_iter().filter(|entry| !entry.title.starts_with('~')).collect::<Vec<_>>());
    LISTS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(console, list.clone());
    Ok(list)
}

/// The fingerprint RetroAchievements gives a cartridge (rcheevos' hash), or None for formats Aster doesn't hash.
pub(crate) fn rom_hash(path: &Path, platform: &str) -> Option<String> {
    if !matches!(platform, "nes" | "fds" | "snes" | "n64" | "gb" | "gbc" | "gba") { return None; }
    let data = read_rom(path)?;
    let data: &[u8] = match platform {
        "nes" if data.starts_with(b"NES\x1a") && data.len() > 16 => &data[16..],
        "fds" if data.starts_with(b"FDS\x1a") && data.len() > 16 => &data[16..],
        "snes" if data.len() % 8192 == 512 => &data[512..],
        _ => &data,
    };
    let bytes = if platform == "n64" { n64_big_endian(data)? } else { data.to_vec() };
    Some(hex(&md5(&bytes)))
}

/// No-Intro includes both headered and headerless NES records. Keep the
/// original digest first, and try only well-defined cartridge transformations.
pub(crate) fn cartridge_sha1(path: &Path, platform: &str) -> Option<Vec<String>> {
    use sha1::{Digest,Sha1};
    if platform == "nds" {
        let file=File::open(path).ok()?;
        let size=file.metadata().ok()?.len();
        if !(512..=536_870_912).contains(&size) { return None; }
        let mut digest=Sha1::new();
        if std::io::copy(&mut file.take(size+1),&mut digest).ok()? != size { return None; }
        return Some(vec![format!("{:X}",digest.finalize())]);
    }
    let data=read_rom(path)?;
    if data.is_empty() { return None; }
    let mut ids=vec![format!("{:X}",Sha1::digest(&data))];
    let stripped=match platform {
        "nes" if data.starts_with(b"NES\x1a") => data.get(if data.get(6)? & 4 != 0 {528} else {16}..),
        "fds" if data.starts_with(b"FDS\x1a") => data.get(16..),
        "snes" | "master-system" if data.len()%8192==512 => data.get(512..),
        _=>None,
    };
    if let Some(bytes)=stripped.filter(|b|!b.is_empty()) { ids.push(format!("{:X}",Sha1::digest(bytes))); }
    if platform=="n64" && !data.starts_with(&[0x80,0x37,0x12,0x40]) {
        ids.push(format!("{:X}",Sha1::digest(n64_big_endian(&data)?)));
    }
    Some(ids)
}

fn read_rom(path: &Path) -> Option<Vec<u8>> {
    let is_zip = path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
    if is_zip {
        let mut archive = zip::ZipArchive::new(File::open(path).ok()?).ok()?;
        // A ROM set zipped on its own: exactly one file inside.
        let files: Vec<usize> = (0..archive.len()).filter(|index| archive.by_index(*index).is_ok_and(|entry| entry.is_file())).collect();
        let [only] = files.as_slice() else { return None };
        let entry = archive.by_index(*only).ok()?;
        if entry.size() > MAX_ROM { return None; }
        let mut data = Vec::with_capacity(entry.size() as usize);
        entry.take(MAX_ROM).read_to_end(&mut data).ok()?;
        return Some(data);
    }
    let is_7z = path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("7z"));
    if is_7z {
        // The same rule for 7z: one file inside, decoded in memory, nothing written to disk.
        let file = File::open(path).ok()?;
        if file.metadata().ok()?.len() > MAX_ROM { return None; }
        let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(
            std::io::BufReader::new(file), sevenz_rust2::Password::empty(), 64 * 1024).ok()?;
        let files: Vec<_> = reader.archive().files.iter().filter(|entry| !entry.is_directory()).collect();
        let [only] = files.as_slice() else { return None };
        if !only.has_stream() || only.size() > MAX_ROM { return None; }
        let name = only.name().to_owned();
        return reader.read_file(&name).ok();
    }
    let file = File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_ROM { return None; }
    let mut data = Vec::new();
    file.take(MAX_ROM).read_to_end(&mut data).ok()?;
    Some(data)
}

/// N64 dumps come in three byte orders; RetroAchievements hashes the big-endian (.z64) one.
fn n64_big_endian(data: &[u8]) -> Option<Vec<u8>> {
    let head = data.get(..4)?;
    let mut out = data.to_vec();
    match head {
        [0x80, 0x37, 0x12, 0x40] => {}
        [0x37, 0x80, 0x40, 0x12] => out.chunks_exact_mut(2).for_each(|pair| pair.swap(0, 1)),
        [0x40, 0x12, 0x37, 0x80] => out.chunks_exact_mut(4).for_each(|word| word.reverse()),
        _ => {}
    }
    Some(out)
}

/// Titles compared without articles' placement, punctuation, accents, regions or tags.
pub(crate) fn normalize(title: &str) -> String {
    let mut text = String::new();
    let mut depth = 0;
    for ch in title.chars() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth > 0 => {}
            _ => text.push(ch),
        }
    }
    let mut text = text.trim().to_lowercase();
    // «Legend of Zelda, The: A Link…» and «The Legend of Zelda: A Link…».
    for article in [", the", ", a", ", an"] {
        if let Some(at) = text.find(article) {
            let rest = &text[at + article.len()..];
            if rest.is_empty() || rest.starts_with(':') || rest.starts_with(" -") {
                text = format!("{} {}{}", &article[2..], &text[..at], rest);
                break;
            }
        }
    }
    let text = text.strip_prefix("the ").map(str::to_owned).unwrap_or(text);
    text.chars().filter_map(|ch| {
        let ch = match ch {
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a', 'è' | 'é' | 'ê' | 'ë' => 'e', 'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o', 'ù' | 'ú' | 'û' | 'ü' => 'u', 'ñ' => 'n', 'ç' => 'c', '&' => 'n',
            other => other,
        };
        ch.is_ascii_alphanumeric().then_some(ch)
    }).collect()
}

pub(crate) enum Found { Game(u32), VersionUnsupported, Missing }

/// `hash`: the ROM's fingerprint when Aster could compute one. `titles`: the game's name and its file name.
pub(crate) fn find(list: &[Entry], hash: Option<&str>, titles: &[&str]) -> Found {
    if let Some(hash) = hash {
        if let Some(entry) = list.iter().find(|entry| entry.hashes.iter().any(|known| known.eq_ignore_ascii_case(hash))) {
            return Found::Game(entry.id);
        }
    }
    let wanted: Vec<String> = titles.iter().map(|title| normalize(title)).filter(|title| !title.is_empty()).collect();
    let by_title = list.iter().find(|entry| { let title = normalize(&entry.title); wanted.iter().any(|want| *want == title) });
    match (by_title, hash) {
        // The game is there but not this dump: the emulator would not unlock anything either.
        (Some(_), Some(_)) => Found::VersionUnsupported,
        (Some(entry), None) => Found::Game(entry.id),
        (None, _) => Found::Missing,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// MD5, the hash RetroAchievements uses for ROMs (RFC 1321).
fn md5(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21];
    let k: Vec<u32> = (0..64).map(|i| ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32).collect();
    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    let mut message = input.to_vec();
    let bits = (input.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 { message.push(0); }
    message.extend_from_slice(&bits.to_le_bytes());
    for chunk in message.chunks_exact(64) {
        let m: Vec<u32> = chunk.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d; d = c; c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a); b0 = b0.wrapping_add(b); c0 = c0.wrapping_add(c); d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    for (index, word) in [a0, b0, c0, d0].iter().enumerate() { out[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes()); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_rfc_1321() {
        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(hex(&md5(b"12345678901234567890123456789012345678901234567890123456789012345678901234567890")),
            "57edf4a22be3c955ac49da2e2107b67a");
    }

    #[test]
    fn n64_dumps_become_big_endian() {
        assert_eq!(n64_big_endian(&[0x37, 0x80, 0x40, 0x12]).unwrap(), [0x80, 0x37, 0x12, 0x40]);
        assert_eq!(n64_big_endian(&[0x40, 0x12, 0x37, 0x80]).unwrap(), [0x80, 0x37, 0x12, 0x40]);
    }

    #[test]
    fn titles_match_across_articles_regions_and_accents() {
        assert_eq!(normalize("Legend of Zelda, The: A Link to the Past"), normalize("The Legend of Zelda: A Link to the Past (USA)"));
        assert_eq!(normalize("Pokémon Emerald"), normalize("Pokemon Emerald (Europe) (En,Fr,De,Es,It)"));
        assert_ne!(normalize("Super Mario World"), normalize("Super Mario World 2"));
    }

    #[test]
    fn a_known_title_with_an_unknown_dump_is_an_unsupported_version() {
        let list = vec![Entry { id: 228, title: "Super Mario World".into(), hashes: vec!["cdd3c8c37322978ca8669b34bc89c804".into()] }];
        assert!(matches!(find(&list, Some("cdd3c8c37322978ca8669b34bc89c804"), &[]), Found::Game(228)));
        assert!(matches!(find(&list, Some("00000000000000000000000000000000"), &["Super Mario World (Italy)"]), Found::VersionUnsupported));
        assert!(matches!(find(&list, None, &["Super Mario World"]), Found::Game(228)));
        assert!(matches!(find(&list, None, &["Tetris"]), Found::Missing));
    }
}
