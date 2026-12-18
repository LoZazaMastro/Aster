//! Andrea, 14 Dec: an Xbox 360 game never started still shows its achievements, read from the game's own
//! file as RPCS3's trophies are. Every Xbox 360 executable carries its achievement list (names, texts in
//! each language, Gamerscore) as a resource named after the title ID. Xenia writes its own record only at
//! the first start; until then this list stands in, with everything locked.
//!
//! Nothing here trusts the file: every read is bounded and any surprise ends in `None`.
use crate::model::Achievement;
use aes::cipher::{generic_array::GenericArray, BlockDecrypt, KeyInit};
use std::io::{Read, Seek, SeekFrom};

const MAX_BODY: u64 = 256 * 1024 * 1024;
const MAX_IMAGE: usize = 512 * 1024 * 1024;
/// The key every retail Xbox 360 executable's own key is wrapped with.
const RETAIL_KEY: [u8; 16] = [0x20, 0xB1, 0x85, 0xA5, 0x9D, 0x28, 0xFD, 0xC3, 0x40, 0x58, 0x3F, 0xBB, 0x08, 0x96, 0xBF, 0x91];

fn be16(data: &[u8], offset: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes(data.get(offset..offset.checked_add(2)?)?.try_into().ok()?)))
}
fn be32(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(offset..offset.checked_add(4)?)?.try_into().ok()?))
}
fn le32(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(offset..offset.checked_add(4)?)?.try_into().ok()?))
}

/// The Xbox 360 language number for the Windows display language; English when the console has none for it.
pub(crate) fn console_language() -> u32 {
    #[cfg(windows)]
    let primary = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3ff;
    #[cfg(not(windows))]
    let primary = 0x09u16;
    match primary { 0x11 => 2, 0x07 => 3, 0x0c => 4, 0x0a => 5, 0x10 => 6, 0x12 => 7, 0x04 => 8, 0x16 => 9, 0x15 => 11, 0x19 => 12, _ => 1 }
}

/// The achievements of the executable at `base..end` of `file`, all locked, when it is the title `title`.
pub(crate) fn achievements(file: &mut (impl Read + Seek), base: u64, end: u64, title: u32, language: u32) -> Option<Vec<Achievement>> {
    let first = read(file, base, 24, end)?;
    if !first.starts_with(b"XEX2") { return None; }
    let body_offset = be32(&first, 8)? as usize;
    let security = be32(&first, 16)? as usize;
    let count = be32(&first, 20)? as usize;
    if count > 512 || !(24 + count * 8..=16 * 1024 * 1024).contains(&body_offset) { return None; }
    let header = read(file, base, body_offset, end)?;
    let (mut resources, mut format) = (None, None);
    for entry in header.get(24..24 + count * 8)?.chunks_exact(8) {
        match be32(entry, 0)? { 0x2FF => resources = be32(entry, 4), 0x3FF => format = be32(entry, 4), _ => {} }
    }
    let (resources, format) = (resources? as usize, format? as usize);
    let load_address = be32(&header, security.checked_add(0x110)?)?;
    let image_size = be32(&header, security.checked_add(4)?)? as usize;
    let name = format!("{title:08X}");
    let table = header.get(resources..resources.checked_add(be32(&header, resources)? as usize)?)?;
    let resource = table.get(4..)?.chunks_exact(16).find(|entry| {
        let text = &entry[..8];
        text[..text.iter().position(|&byte| byte == 0).unwrap_or(8)] == *name.as_bytes()
    })?;
    let start = be32(resource, 8)?.checked_sub(load_address)? as usize;
    let size = be32(resource, 12)? as usize;
    let need = start.checked_add(size)?;
    if size < 24 || need > image_size.min(MAX_IMAGE) { return None; }

    let body_start = base.checked_add(body_offset as u64)?;
    let body_len = end.checked_sub(body_start)?;
    if body_len > MAX_BODY { return None; }
    let mut body = read(file, body_start, body_len as usize, end)?;
    match be16(&header, format.checked_add(4)?)? {
        0 => {}
        1 => decrypt(&mut body, header.get(security.checked_add(0x150)?..security.checked_add(0x160)?)?),
        _ => return None,
    }
    let layout = header.get(format..format.checked_add(be32(&header, format)? as usize)?)?;
    let image = match be16(layout, 6)? {
        0 => body,
        1 => {
            // Runs of data, each followed by a run of zeroes that the file leaves out.
            let mut image = Vec::with_capacity(need);
            let mut at = 0usize;
            for run in layout.get(8..)?.chunks_exact(8) {
                if image.len() >= need { break; }
                let data = be32(run, 0)? as usize;
                image.extend_from_slice(body.get(at..at.checked_add(data)?)?);
                at += data;
                let zeroes = (be32(run, 4)? as usize).min(need.saturating_sub(image.len()));
                image.resize(image.len() + zeroes, 0);
            }
            image
        }
        2 => {
            let window = be32(layout, 8)?;
            if !window.is_power_of_two() || !(15..=21).contains(&window.trailing_zeros()) { return None; }
            // Blocks chained by size; in each, pieces of the one compressed stream, each led by its length.
            let mut stream = Vec::new();
            let (mut at, mut block) = (0usize, be32(layout, 12)? as usize);
            let mut blocks = 0;
            while block != 0 {
                blocks += 1;
                if blocks > 1 << 20 { return None; }
                let next = at.checked_add(block)?;
                let following = be32(&body, at)? as usize;
                let mut piece = at.checked_add(24)?;
                loop {
                    let length = be16(&body, piece)?;
                    piece += 2;
                    if length == 0 { break; }
                    stream.extend_from_slice(body.get(piece..piece.checked_add(length)?)?);
                    piece += length;
                }
                at = next;
                block = following;
            }
            lzx(&stream, window.trailing_zeros(), need)?
        }
        _ => return None,
    };
    list(image.get(start..need)?, language)
}

fn read(file: &mut (impl Read + Seek), offset: u64, size: usize, end: u64) -> Option<Vec<u8>> {
    if offset.checked_add(size as u64)? > end { return None; }
    let mut bytes = vec![0; size];
    file.seek(SeekFrom::Start(offset)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

fn decrypt(body: &mut [u8], wrapped: &[u8]) {
    let mut key = GenericArray::clone_from_slice(wrapped);
    aes::Aes128::new(GenericArray::from_slice(&RETAIL_KEY)).decrypt_block(&mut key);
    let cipher = aes::Aes128::new(&key);
    let mut previous = [0u8; 16];
    for block in body.chunks_exact_mut(16) {
        let sealed: [u8; 16] = block.try_into().unwrap_or([0; 16]);
        cipher.decrypt_block(GenericArray::from_mut_slice(block));
        for (byte, mask) in block.iter_mut().zip(previous) { *byte ^= mask; }
        previous = sealed;
    }
}

/// The achievement list in the title's own record: names and texts in `language`, else in the title's own
/// first language.
fn list(spa: &[u8], language: u32) -> Option<Vec<Achievement>> {
    if !spa.starts_with(b"XDBF") { return None; }
    let capacity = be32(spa, 8)? as usize;
    let used = be32(spa, 12)? as usize;
    let free = be32(spa, 16)? as usize;
    if capacity > 32_768 || free > 32_768 || used > capacity { return None; }
    let payload = spa.get(24 + capacity * 18 + free * 8..)?;
    let entries = spa.get(24..24 + used * 18)?;
    let blob = |namespace: u16, id: u64| entries.chunks_exact(18).find_map(|entry| {
        if u16::from_be_bytes([entry[0], entry[1]]) != namespace || u64::from_be_bytes(entry[2..10].try_into().ok()?) != id { return None; }
        let offset = be32(entry, 10)? as usize;
        payload.get(offset..offset.checked_add(be32(entry, 14)? as usize)?)
    });
    let own = blob(1, 0x5853_5443).and_then(|record| be32(record, 12)).unwrap_or(1);
    let strings = blob(3, u64::from(language)).or_else(|| blob(3, u64::from(own))).or_else(|| blob(3, 1))?;
    let text = |id: usize| -> Option<String> {
        let mut at = 14;
        for _ in 0..be16(strings, 12)? {
            let length = be16(strings, at + 2)?;
            let value = strings.get(at + 4..at + 4 + length)?;
            if be16(strings, at)? == id { return Some(String::from_utf8_lossy(value).into_owned()); }
            at += 4 + length;
        }
        None
    };
    let records = blob(1, 0x5841_4348)?;
    let count = be16(records, 12)?;
    if count > 1024 { return None; }
    let mut achievements = Vec::with_capacity(count);
    for record in records.get(14..14 + count * 0x24)?.chunks_exact(0x24) {
        let flags = be32(record, 16)?;
        achievements.push(Achievement {
            provider_id: Some(be16(record, 0)?.to_string()),
            name: text(be16(record, 2)?)?,
            // Not unlocked yet: what to do, as the console shows it for a locked achievement.
            description: text(be16(record, 6)?).or_else(|| text(be16(record, 4).unwrap_or(usize::MAX))).unwrap_or_default(),
            icon: None,
            unlocked: false,
            unlocked_at: None,
            rarity: None,
            gamerscore: Some(be16(record, 12)? as u32),
            progress: None,
            secret: flags & 0x8 == 0,
        });
    }
    (!achievements.is_empty()).then_some(achievements)
}

/// A stream of 16-bit little-endian words, read from the top bit down.
struct Bits<'a> { data: &'a [u8], at: usize }
impl Bits<'_> {
    fn bit(&mut self) -> Option<u32> {
        let word = (self.at >> 4) * 2;
        let value = u16::from_le_bytes([*self.data.get(word)?, *self.data.get(word + 1)?]);
        let bit = u32::from(value >> (15 - (self.at & 15)) & 1);
        self.at += 1;
        Some(bit)
    }
    fn take(&mut self, count: u32) -> Option<u32> {
        let mut value = 0;
        for _ in 0..count { value = value << 1 | self.bit()?; }
        Some(value)
    }
    fn align(&mut self) { self.at = (self.at + 15) & !15; }
}

/// Canonical prefix codes: shorter first, then in the order of the symbols.
struct Codes { count: [u16; 18], symbols: Vec<u16> }
impl Codes {
    fn new(lengths: &[u8]) -> Self {
        let mut count = [0u16; 18];
        for &length in lengths { if (1..=17).contains(&length) { count[usize::from(length)] += 1; } }
        let mut symbols = Vec::with_capacity(lengths.len());
        for length in 1..=17u8 {
            symbols.extend(lengths.iter().enumerate().filter(|(_, &own)| own == length).map(|(symbol, _)| symbol as u16));
        }
        Self { count, symbols }
    }
    fn symbol(&self, bits: &mut Bits) -> Option<usize> {
        let (mut code, mut first, mut index) = (0u32, 0u32, 0u32);
        for length in 1..=17 {
            code |= bits.bit()?;
            let count = u32::from(self.count[length]);
            if code.wrapping_sub(first) < count { return self.symbols.get((index + code - first) as usize).map(|&symbol| usize::from(symbol)); }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

fn lengths(bits: &mut Bits, table: &mut [u8], first: usize, last: usize) -> Option<()> {
    let mut pre = [0u8; 20];
    for length in &mut pre { *length = bits.take(4)? as u8; }
    let codes = Codes::new(&pre);
    let mut at = first;
    let delta = |old: u8, code: usize| ((i32::from(old) - code as i32).rem_euclid(17)) as u8;
    while at < last {
        let code = codes.symbol(bits)?;
        let (run, value) = match code {
            17 => (bits.take(4)? as usize + 4, 0),
            18 => (bits.take(5)? as usize + 20, 0),
            19 => { let run = bits.take(1)? as usize + 4; let code = codes.symbol(bits)?; (run, delta(*table.get(at)?, code)) }
            _ => (1, delta(*table.get(at)?, code)),
        };
        table.get_mut(at..at.checked_add(run)?)?.fill(value);
        at += run;
    }
    Some(())
}

/// The first `size` bytes of an LZX stream as Xbox 360 executables hold it (no resets, no x86 pass).
fn lzx(data: &[u8], window_bits: u32, size: usize) -> Option<Vec<u8>> {
    let slots = match window_bits { 21 => 50, 20 => 42, bits => bits as usize * 2 };
    let (mut extra, mut base) = ([0u32; 52], [0u32; 52]);
    let mut width = 0;
    for slot in (0..52).step_by(2) {
        extra[slot] = width;
        extra[slot + 1] = width;
        if slot != 0 && width < 17 { width += 1; }
    }
    let mut total = 0u32;
    for slot in 0..52 { base[slot] = total; total = total.wrapping_add(1 << extra[slot]); }
    let mut main_lengths = vec![0u8; 256 + slots * 8];
    let mut length_lengths = [0u8; 249];
    let (mut main, mut length, mut aligned) = (Codes::new(&[]), Codes::new(&[]), Codes::new(&[]));
    let mut out = Vec::with_capacity(size);
    let mut bits = Bits { data, at: 0 };
    let (mut r0, mut r1, mut r2) = (1usize, 1usize, 1usize);
    let (mut kind, mut remaining, mut block_length) = (0u32, 0usize, 0usize);
    if bits.take(1)? != 0 { return None; }
    while out.len() < size {
        let mut todo = (size - out.len()).min(32_768) as isize;
        while todo > 0 {
            if remaining == 0 {
                if kind == 3 && block_length & 1 == 1 { bits.at += 8; }
                kind = bits.take(3)?;
                block_length = (bits.take(16)? as usize) << 8 | bits.take(8)? as usize;
                remaining = block_length;
                if block_length == 0 { return None; }
                match kind {
                    1 | 2 => {
                        if kind == 2 {
                            let mut table = [0u8; 8];
                            for entry in &mut table { *entry = bits.take(3)? as u8; }
                            aligned = Codes::new(&table);
                        }
                        lengths(&mut bits, &mut main_lengths, 0, 256)?;
                        let end = main_lengths.len();
                        lengths(&mut bits, &mut main_lengths, 256, end)?;
                        main = Codes::new(&main_lengths);
                        lengths(&mut bits, &mut length_lengths, 0, 249)?;
                        length = Codes::new(&length_lengths);
                    }
                    3 => {
                        if bits.at & 15 == 0 { bits.at += 16; } else { bits.align(); }
                        let at = bits.at >> 3;
                        r0 = le32(data, at)? as usize;
                        r1 = le32(data, at + 4)? as usize;
                        r2 = le32(data, at + 8)? as usize;
                        bits.at += 96;
                    }
                    _ => return None,
                }
            }
            let mut run = (remaining as isize).min(todo);
            todo -= run;
            remaining -= run as usize;
            if kind == 3 {
                let at = bits.at >> 3;
                out.extend_from_slice(data.get(at..at.checked_add(run as usize)?)?);
                bits.at += run as usize * 8;
                continue;
            }
            while run > 0 {
                let symbol = main.symbol(&mut bits)?;
                if symbol < 256 { out.push(symbol as u8); run -= 1; continue; }
                let symbol = symbol - 256;
                let mut span = symbol & 7;
                if span == 7 { span += length.symbol(&mut bits)?; }
                span += 2;
                let mut offset = symbol >> 3;
                match offset {
                    0 => offset = r0,
                    1 => { offset = r1; r1 = r0; r0 = offset; }
                    2 => { offset = r2; r2 = r0; r0 = offset; }
                    slot => {
                        let wide = *extra.get(slot)?;
                        offset = if kind == 1 {
                            if slot == 3 { 1 } else { (base[slot] as usize).checked_sub(2)? + bits.take(wide)? as usize }
                        } else {
                            let from = (base[slot] as usize).checked_sub(2)?;
                            if wide > 3 { from + ((bits.take(wide - 3)? as usize) << 3) + aligned.symbol(&mut bits)? }
                            else if wide == 3 { from + aligned.symbol(&mut bits)? }
                            else if wide > 0 { from + bits.take(wide)? as usize }
                            else { 1 }
                        };
                        r2 = r1; r1 = r0; r0 = offset;
                    }
                }
                if offset == 0 || offset > out.len() { return None; }
                for _ in 0..span {
                    if out.len() == size { break; }
                    out.push(out[out.len() - offset]);
                }
                run -= span as isize;
            }
            // A match that ran past this frame took its bytes from the next one.
            if run < 0 { todo += run; }
        }
        bits.align();
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(strings: &[(u16, &str)], achievements: &[(u16, u16, u16, u16, u32)]) -> Vec<u8> {
        let mut table = b"XSTR".to_vec();
        table.extend([0, 0, 0, 1, 0, 0, 0, 0]);
        table.extend((strings.len() as u16).to_be_bytes());
        for (id, text) in strings {
            table.extend(id.to_be_bytes());
            table.extend((text.len() as u16).to_be_bytes());
            table.extend(text.as_bytes());
        }
        let mut list = b"XACH".to_vec();
        list.extend([0, 0, 0, 1, 0, 0, 0, 0]);
        list.extend((achievements.len() as u16).to_be_bytes());
        for (name, earned, locked, score, flags) in achievements {
            let mut row = [0u8; 0x24];
            row[2..4].copy_from_slice(&name.to_be_bytes());
            row[4..6].copy_from_slice(&earned.to_be_bytes());
            row[6..8].copy_from_slice(&locked.to_be_bytes());
            row[12..14].copy_from_slice(&score.to_be_bytes());
            row[16..20].copy_from_slice(&flags.to_be_bytes());
            list.extend(row);
        }
        let blobs = [(1u16, 0x5841_4348u64, list), (3, 6, table)];
        let mut spa = b"XDBF".to_vec();
        spa.extend([0, 1, 0, 0]);
        spa.extend((blobs.len() as u32).to_be_bytes());
        spa.extend((blobs.len() as u32).to_be_bytes());
        spa.extend([0; 8]);
        let mut offset = 0u32;
        for (namespace, id, blob) in &blobs {
            spa.extend(namespace.to_be_bytes());
            spa.extend(id.to_be_bytes());
            spa.extend(offset.to_be_bytes());
            spa.extend((blob.len() as u32).to_be_bytes());
            offset += blob.len() as u32;
        }
        for (_, _, blob) in blobs { spa.extend(blob); }
        spa
    }

    #[test]
    fn a_title_record_lists_its_achievements_locked() {
        let spa = record(&[(1, "Premi START"), (2, "Fatto"), (3, "Da fare")], &[(1, 2, 3, 5, 9), (1, 2, 3, 10, 1)]);
        let found = list(&spa, 6).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].name.as_str(), found[0].description.as_str()), ("Premi START", "Da fare"));
        assert_eq!((found[0].gamerscore, found[0].unlocked, found[0].secret), (Some(5), false, false));
        assert!(found[1].secret);
        // A language the title has no texts for falls back to the ones it has only when they are its own.
        assert!(list(&spa, 2).is_none());
    }

    #[test]
    fn damaged_records_are_refused() {
        let spa = record(&[(1, "A")], &[(1, 1, 1, 5, 9)]);
        assert!(list(&spa[..spa.len() - 3], 6).is_none());
        assert!(list(b"XDBF", 6).is_none());
        assert!(lzx(&[0xff; 64], 16, 4096).is_none());
    }

    #[test]
    fn canonical_codes_read_shorter_codes_first() {
        // Lengths 1, 2, 2: codes 0, 10, 11.
        let codes = Codes::new(&[1, 2, 2]);
        let data = [0b0110_0000, 0b0101_1000];
        let mut bits = Bits { data: &data, at: 0 };
        // The word is little-endian: its top byte is the second one.
        assert_eq!(codes.symbol(&mut bits), Some(0));
        assert_eq!(codes.symbol(&mut bits), Some(1));
        assert_eq!(codes.symbol(&mut bits), Some(2));
    }
}
