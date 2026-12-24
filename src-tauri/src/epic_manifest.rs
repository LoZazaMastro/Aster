//! Epic Games build manifests and chunk files, read natively.
//!
//! A build is described by a manifest (binary, or JSON for very old builds) listing the
//! chunks that make up the game and, per file, the chunk ranges to concatenate. Chunks are
//! fetched from the CDN, optionally zlib-compressed and, for recent builds, AES-GCM
//! encrypted with keys the manifest API hands out alongside the manifest URLs.
//! Pure code: no I/O, no app state, so it is tested on its own (see the tests below).
use std::collections::HashMap;
use std::io::Read;

use aes_gcm::{aead::{Aead, KeyInit, Payload}, Aes128Gcm, Aes256Gcm, Nonce};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use sha1::{Digest, Sha1};

#[path = "epic_manifest_writer.rs"]
pub(crate) mod writer;

const MANIFEST_MAGIC: u32 = 0x44BE_C00C;
const CHUNK_MAGIC: u32 = 0xB1FE_3AA2;
/// Every chunk inflates to at most this much (1 MiB windows in every build seen).
const MAX_WINDOW: usize = 64 * 1024 * 1024;
const MAX_MANIFEST: usize = 512 * 1024 * 1024;

pub type Guid = [u32; 4];
pub type Secrets = HashMap<String, String>;

#[derive(Debug, Clone, PartialEq)]
pub struct ChunkInfo {
    pub guid: Guid,
    pub hash: u64,
    pub sha: [u8; 20],
    pub group: u8,
    pub window_size: u32,
    /// Size of the chunk file on the CDN: what downloading it costs.
    pub file_size: u64,
    pub secret_guid: Option<Guid>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChunkPart { pub guid: Guid, pub offset: u32, pub size: u32 }

#[derive(Debug, Clone, PartialEq)]
pub struct FileEntry {
    pub name: String,
    pub symlink: String,
    pub sha: [u8; 20],
    pub flags: u8,
    pub install_tags: Vec<String>,
    pub parts: Vec<ChunkPart>,
}

impl FileEntry {
    pub fn size(&self) -> u64 { self.parts.iter().map(|p| p.size as u64).sum() }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Manifest {
    /// Decides the chunk folder layout on the CDN.
    pub feature_level: u32,
    pub app_name: String,
    pub build_version: String,
    pub launch_exe: String,
    pub launch_command: String,
    pub prereq_ids: Vec<String>,
    pub prereq_name: String,
    pub prereq_path: String,
    pub prereq_args: String,
    pub chunks: Vec<ChunkInfo>,
    pub files: Vec<FileEntry>,
    pub custom_fields: HashMap<String, String>,
}

#[derive(Debug, PartialEq)]
pub enum Error { Format(&'static str), Hash, Encrypted, Unsupported(&'static str) }

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Format(what) => write!(f, "Epic manifest unreadable ({what})"),
            Error::Hash => f.write_str("Epic download failed verification"),
            Error::Encrypted => f.write_str("Epic did not provide the key for this download"),
            Error::Unsupported(what) => write!(f, "Unsupported Epic download ({what})"),
        }
    }
}

type R<T> = Result<T, Error>;

struct Reader<'a> { data: &'a [u8], pos: usize }

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self { Self { data, pos: 0 } }
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self.pos.checked_add(n).filter(|end| *end <= self.data.len()).ok_or(Error::Format("truncated"))?;
        let out = &self.data[self.pos..end];
        self.pos = end;
        Ok(out)
    }
    fn u8(&mut self) -> R<u8> { Ok(self.take(1)?[0]) }
    fn u32(&mut self) -> R<u32> { Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn i32(&mut self) -> R<i32> { Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn u64(&mut self) -> R<u64> { Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
    fn i64(&mut self) -> R<i64> { Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
    fn guid(&mut self) -> R<Guid> { Ok([self.u32()?, self.u32()?, self.u32()?, self.u32()?]) }
    fn sha(&mut self) -> R<[u8; 20]> { Ok(self.take(20)?.try_into().unwrap()) }
    /// Unreal FString: positive length = ASCII with NUL, negative = UTF-16LE characters with NUL.
    fn fstring(&mut self) -> R<String> {
        let len = self.i32()?;
        if len == 0 { return Ok(String::new()); }
        if len > 0 {
            let bytes = self.take(len as usize)?;
            let text = &bytes[..bytes.len() - 1];
            return String::from_utf8(text.to_vec()).map_err(|_| Error::Format("string"));
        }
        let chars = (len as i64).unsigned_abs() as usize;
        let bytes = self.take(chars.checked_mul(2).ok_or(Error::Format("string"))?)?;
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take(chars - 1).collect();
        String::from_utf16(&units).map_err(|_| Error::Format("string"))
    }
    /// A section starts with its own size: skip whatever newer versions added at its end.
    fn finish_section(&mut self, start: usize, size: u32) -> R<()> {
        let end = start.checked_add(size as usize).ok_or(Error::Format("section"))?;
        if end < self.pos || end > self.data.len() { return Err(Error::Format("section")); }
        self.pos = end;
        Ok(())
    }
    fn count(&mut self, limit: usize) -> R<usize> {
        let n = self.u32()? as usize;
        if n > limit { return Err(Error::Format("count")); }
        Ok(n)
    }
}

pub fn guid_hex(guid: &Guid) -> String { guid.iter().map(|g| format!("{g:08X}")).collect() }

fn guid_bytes(guid: &Guid) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (i, g) in guid.iter().enumerate() { out[i * 4..i * 4 + 4].copy_from_slice(&g.to_le_bytes()); }
    out
}

/// The CDN folder for a manifest feature level.
pub fn chunk_dir(feature_level: u32) -> &'static str {
    match feature_level {
        22.. => "ChunksV5",
        15..=21 => "ChunksV4",
        6..=14 => "ChunksV3",
        3..=5 => "ChunksV2",
        _ => "Chunks",
    }
}

impl ChunkInfo {
    /// Path of the chunk under the build's CDN folder.
    pub fn path(&self, feature_level: u32) -> String {
        let dir = chunk_dir(feature_level);
        if feature_level >= 22 {
            let secret = match self.secret_guid { Some(g) if g != [0; 4] => URL_SAFE_NO_PAD.encode(guid_bytes(&g)), _ => "plain".into() };
            let hash = URL_SAFE_NO_PAD.encode(self.hash.to_le_bytes());
            let guid = URL_SAFE_NO_PAD.encode(guid_bytes(&self.guid));
            return format!("{dir}/{secret}/{:02}/{hash}_{guid}.chunk", self.group);
        }
        format!("{dir}/{:02}/{:016X}_{}.chunk", self.group, self.hash, guid_hex(&self.guid))
    }
}

/// Reads a manifest as served by the CDN. `expected_sha1` is the hash the manifest API
/// announced for these bytes; `secrets` the keys it announced for encrypted builds.
pub fn parse(data: &[u8], expected_sha1: Option<&str>, secrets: &Secrets) -> R<Manifest> {
    if let Some(expected) = expected_sha1 {
        if !hex_eq(&Sha1::digest(data), expected) { return Err(Error::Hash); }
    }
    match data.iter().find(|b| !b.is_ascii_whitespace()) {
        Some(b'{') => parse_json(data),
        _ => parse_binary(data, secrets),
    }
}

fn hex_eq(bytes: &[u8], hex: &str) -> bool {
    hex.len() == bytes.len() * 2 && bytes.iter().zip(hex.as_bytes().chunks(2))
        .all(|(b, pair)| std::str::from_utf8(pair).ok().and_then(|s| u8::from_str_radix(s, 16).ok()) == Some(*b))
}

fn inflate(data: &[u8], limit: usize) -> R<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data).take(limit as u64 + 1).read_to_end(&mut out).map_err(|_| Error::Format("zlib"))?;
    if out.len() > limit { return Err(Error::Format("too large")); }
    Ok(out)
}

fn decrypt(key_hex: &str, nonce: &[u8], tag: &[u8], data: &[u8]) -> R<Vec<u8>> {
    let key = hex_bytes(key_hex).ok_or(Error::Encrypted)?;
    if nonce.len() != 12 || tag.len() != 16 { return Err(Error::Unsupported("cipher parameters")); }
    let mut sealed = Vec::with_capacity(data.len() + 16);
    sealed.extend_from_slice(data);
    sealed.extend_from_slice(tag);
    let nonce = Nonce::from_slice(nonce);
    let payload = Payload { msg: &sealed, aad: &[] };
    match key.len() {
        16 => Aes128Gcm::new_from_slice(&key).map_err(|_| Error::Encrypted)?.decrypt(nonce, payload),
        32 => Aes256Gcm::new_from_slice(&key).map_err(|_| Error::Encrypted)?.decrypt(nonce, payload),
        _ => return Err(Error::Encrypted),
    }.map_err(|_| Error::Hash)
}

fn hex_bytes(hex: &str) -> Option<Vec<u8>> {
    if hex.len() % 2 != 0 { return None; }
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect()
}

fn secret_for<'a>(secrets: &'a Secrets, guid: &Guid) -> Option<&'a String> {
    let key = guid_hex(guid);
    secrets.get(&key).or_else(|| secrets.iter().find(|(k, _)| k.eq_ignore_ascii_case(&key)).map(|(_, v)| v))
}

fn parse_binary(data: &[u8], secrets: &Secrets) -> R<Manifest> {
    let mut head = Reader::new(data);
    if head.u32()? != MANIFEST_MAGIC { return Err(Error::Format("magic")); }
    let header_size = head.u32()? as usize;
    let size_uncompressed = head.u32()? as usize;
    let _size_compressed = head.u32()?;
    let sha = head.sha()?;
    let stored_as = head.u8()?;
    let version = head.u32()?;
    let (mut secret_guid, mut tag) = ([0u32; 4], Vec::new());
    if version >= 22 {
        secret_guid = head.guid()?;
        tag = head.take(16)?.to_vec();
    }
    if header_size < head.pos || header_size > data.len() { return Err(Error::Format("header")); }
    let raw = &data[header_size..];
    let body = if stored_as & 1 != 0 {
        let body = inflate(raw, size_uncompressed.clamp(1, MAX_MANIFEST))?;
        if Sha1::digest(&body).as_slice() != sha { return Err(Error::Hash); }
        body
    } else { raw.to_vec() };
    let mut r = Reader::new(&body);

    let mut m = Manifest::default();
    // Meta
    let start = r.pos;
    let size = r.u32()?;
    let data_version = r.u8()?;
    m.feature_level = r.u32()?;
    let _is_file_data = r.u8()?;
    let _app_id = r.u32()?;
    m.app_name = r.fstring()?;
    m.build_version = r.fstring()?;
    m.launch_exe = r.fstring()?;
    m.launch_command = r.fstring()?;
    let prereqs = r.count(4096)?;
    for _ in 0..prereqs { m.prereq_ids.push(r.fstring()?); }
    m.prereq_name = r.fstring()?;
    m.prereq_path = r.fstring()?;
    m.prereq_args = r.fstring()?;
    if data_version >= 1 { let _build_id = r.fstring()?; }
    r.finish_section(start, size)?;

    // Chunk data list: one column per field, each as long as the list.
    let start = r.pos;
    let size = r.u32()?;
    let _cdl_version = r.u8()?;
    let n = r.count(10_000_000)?;
    let mut chunks: Vec<ChunkInfo> = Vec::with_capacity(n.min(1 << 20));
    for _ in 0..n { chunks.push(ChunkInfo { guid: r.guid()?, hash: 0, sha: [0; 20], group: 0, window_size: 0, file_size: 0, secret_guid: None }); }
    for c in &mut chunks { c.hash = r.u64()?; }
    for c in &mut chunks { c.sha = r.sha()?; }
    for c in &mut chunks { c.group = r.u8()?; }
    for c in &mut chunks { c.window_size = r.u32()?; }
    for c in &mut chunks { c.file_size = r.i64()?.max(0) as u64; }
    if m.feature_level >= 22 {
        for c in &mut chunks { c.secret_guid = Some(r.guid()?); }
    }
    r.finish_section(start, size)?;
    m.chunks = chunks;

    // File manifest list
    let start = r.pos;
    let size = r.u32()?;
    let fml_version = r.u8()?;
    let n = r.count(10_000_000)?;
    let mut files: Vec<FileEntry> = (0..n.min(1 << 22)).map(|_| FileEntry { name: String::new(), symlink: String::new(), sha: [0; 20], flags: 0, install_tags: vec![], parts: vec![] }).collect();
    if files.len() != n { return Err(Error::Format("count")); }
    for f in &mut files { f.name = r.fstring()?; }
    for f in &mut files { f.symlink = r.fstring()?; }
    for f in &mut files { f.sha = r.sha()?; }
    for f in &mut files { f.flags = r.u8()?; }
    for f in &mut files { let k = r.count(4096)?; for _ in 0..k { f.install_tags.push(r.fstring()?); } }
    for f in &mut files {
        let k = r.count(10_000_000)?;
        for _ in 0..k {
            let part_start = r.pos;
            let part_size = r.u32()?;
            let part = ChunkPart { guid: r.guid()?, offset: r.u32()?, size: r.u32()? };
            r.finish_section(part_start, part_size)?;
            f.parts.push(part);
        }
    }
    if fml_version >= 1 {
        for _ in 0..n { if r.u32()? != 0 { r.take(16)?; } }
        for _ in 0..n { r.fstring()?; }
    }
    if fml_version >= 2 { for _ in 0..n { r.take(32)?; } }
    r.finish_section(start, size)?;
    m.files = files;

    // Custom fields
    if r.pos < body.len() {
        let start = r.pos;
        let size = r.u32()?;
        let _version = r.u8()?;
        let n = r.count(100_000)?;
        let keys = (0..n).map(|_| r.fstring()).collect::<R<Vec<_>>>()?;
        let values = (0..n).map(|_| r.fstring()).collect::<R<Vec<_>>>()?;
        m.custom_fields = keys.into_iter().zip(values).collect();
        r.finish_section(start, size)?;
    }

    // Encrypted builds keep their names in a sealed section after the rest.
    if stored_as & 2 != 0 {
        if m.feature_level < 24 || r.pos >= body.len() { return Err(Error::Unsupported("encrypted manifest")); }
        let _size = r.u32()?;
        let _version = r.u8()?;
        let cipher_size = r.u32()? as usize;
        let mut section = Reader::new(r.take(cipher_size)?);
        let header_start = section.pos;
        let header_size = section.u32()?;
        let _hv = section.u32()?;
        let compressed = section.u8()? & 1 != 0;
        let uncompressed = section.u32()? as usize;
        let _compressed_size = section.u32()?;
        let iv_len = section.count(64)?;
        let iv = section.take(iv_len)?.to_vec();
        section.finish_section(header_start, header_size)?;
        let len = section.count(MAX_MANIFEST)?;
        let ciphertext = section.take(len)?;
        let key = secret_for(secrets, &secret_guid).ok_or(Error::Encrypted)?;
        let mut clear = decrypt(key, &iv, &tag, ciphertext)?;
        if compressed { clear = inflate(&clear, uncompressed.clamp(1, MAX_MANIFEST))?; }
        let mut s = Reader::new(&clear);
        m.launch_exe = s.fstring()?;
        m.launch_command = s.fstring()?;
        let k = s.count(4096)?;
        m.prereq_ids = (0..k).map(|_| s.fstring()).collect::<R<_>>()?;
        m.prereq_name = s.fstring()?;
        m.prereq_path = s.fstring()?;
        m.prereq_args = s.fstring()?;
        let _uninstall_path = s.fstring()?;
        let _uninstall_args = s.fstring()?;
        for f in &mut m.files { f.name = s.fstring()?; f.symlink = s.fstring()?; }
    }
    Ok(m)
}

/// JSON manifests store numbers as runs of three decimal digits, one per byte, little endian.
fn blob_bytes(text: &str) -> R<Vec<u8>> {
    if text.len() % 3 != 0 || !text.bytes().all(|b| b.is_ascii_digit()) { return Err(Error::Format("number")); }
    text.as_bytes().chunks(3).map(|c| std::str::from_utf8(c).ok().and_then(|s| s.parse::<u16>().ok())
        .filter(|v| *v <= 255).map(|v| v as u8).ok_or(Error::Format("number"))).collect()
}

fn blob_u64(text: &str) -> R<u64> {
    let bytes = blob_bytes(text)?;
    if bytes.len() > 8 && bytes[8..].iter().any(|b| *b != 0) { return Err(Error::Format("number")); }
    Ok(bytes.iter().take(8).enumerate().fold(0u64, |n, (i, b)| n | (*b as u64) << (8 * i)))
}

fn json_guid(text: &str) -> R<Guid> {
    let bytes = hex_bytes(text).filter(|b| b.len() == 16).ok_or(Error::Format("guid"))?;
    let word = |i: usize| u32::from_be_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
    Ok([word(0), word(1), word(2), word(3)])
}

fn parse_json(data: &[u8]) -> R<Manifest> {
    use serde_json::Value;
    let v: Value = serde_json::from_slice(data).map_err(|_| Error::Format("json"))?;
    let s = |key: &str| v.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let num = |key: &str, default: &str| blob_u64(v.get(key).and_then(Value::as_str).unwrap_or(default));
    let mut m = Manifest {
        feature_level: num("ManifestFileVersion", "013000000000")? as u32,
        app_name: s("AppNameString"), build_version: s("BuildVersionString"),
        launch_exe: s("LaunchExeString"), launch_command: s("LaunchCommand"),
        prereq_ids: v.get("PrereqIds").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
        prereq_name: s("PrereqName"), prereq_path: s("PrereqPath"), prereq_args: s("PrereqArgs"),
        ..Default::default()
    };
    let map = |key: &str| v.get(key).and_then(Value::as_object).ok_or(Error::Format("chunk list"));
    let (sizes, hashes, shas, groups) = (map("ChunkFilesizeList")?, map("ChunkHashList")?, map("ChunkShaList")?, map("DataGroupList")?);
    for (guid, size) in sizes {
        let text = |o: &serde_json::Map<String, Value>| o.get(guid).and_then(Value::as_str).map(str::to_owned).ok_or(Error::Format("chunk list"));
        let sha: [u8; 20] = hex_bytes(&text(shas)?).and_then(|b| b.try_into().ok()).ok_or(Error::Format("sha"))?;
        m.chunks.push(ChunkInfo {
            guid: json_guid(guid)?, hash: blob_u64(&text(hashes)?)?, sha, group: blob_u64(&text(groups)?)? as u8,
            window_size: 1024 * 1024, file_size: blob_u64(size.as_str().ok_or(Error::Format("chunk list"))?)?, secret_guid: None,
        });
    }
    for f in v.get("FileManifestList").and_then(Value::as_array).ok_or(Error::Format("file list"))? {
        let hash = blob_bytes(f.get("FileHash").and_then(Value::as_str).ok_or(Error::Format("file hash"))?)?;
        let sha: [u8; 20] = hash.get(..20).and_then(|b| b.try_into().ok()).ok_or(Error::Format("file hash"))?;
        let flag = |k: &str| f.get(k).and_then(Value::as_bool).unwrap_or(false) as u8;
        let mut parts = Vec::new();
        for p in f.get("FileChunkParts").and_then(Value::as_array).ok_or(Error::Format("parts"))? {
            let field = |k: &str| p.get(k).and_then(Value::as_str).ok_or(Error::Format("parts"));
            parts.push(ChunkPart { guid: json_guid(field("Guid")?)?, offset: blob_u64(field("Offset")?)? as u32, size: blob_u64(field("Size")?)? as u32 });
        }
        m.files.push(FileEntry {
            name: f.get("Filename").and_then(Value::as_str).unwrap_or_default().to_owned(), symlink: String::new(), sha,
            flags: flag("bIsReadOnly") | flag("bIsCompressed") << 1 | flag("bIsUnixExecutable") << 2,
            install_tags: f.get("InstallTags").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
            parts,
        });
    }
    Ok(m)
}

/// Epic's rolling chunk hash (a CRC-64/ECMA variant, rotated per byte).
pub fn rolling_hash(data: &[u8]) -> u64 {
    static TABLE: std::sync::OnceLock<[u64; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u64; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut v = i as u64;
            for _ in 0..8 { v = if v & 1 != 0 { (v >> 1) ^ 0xC96C_5795_D787_0F42 } else { v >> 1 }; }
            *slot = v;
        }
        t
    });
    data.iter().fold(0u64, |h, b| h.rotate_left(1) ^ table[*b as usize])
}

/// Decodes a downloaded chunk file into the data window it carries, checking it is the
/// chunk the manifest asked for and that its contents hash as announced.
pub fn decode_chunk(raw: &[u8], expected: &ChunkInfo, secrets: &Secrets) -> R<Vec<u8>> {
    let mut r = Reader::new(raw);
    if r.u32()? != CHUNK_MAGIC { return Err(Error::Format("chunk magic")); }
    let header_version = r.u32()?;
    let header_size = r.u32()? as usize;
    let compressed_size = r.u32()? as usize;
    let guid = r.guid()?;
    let hash = r.u64()?;
    let stored_as = r.u8()?;
    let (mut sha, mut hash_type) = (None, 1u8);
    if header_version >= 2 { sha = Some(r.sha()?); hash_type = r.u8()?; }
    let mut window = expected.window_size.max(1) as usize;
    if header_version >= 3 { window = r.u32()? as usize; }
    let mut sealed = None;
    if header_version >= 4 { sealed = Some((r.guid()?, r.take(16)?.to_vec())); }
    if header_size != r.pos || guid != expected.guid { return Err(Error::Format("chunk header")); }
    let body = raw.get(header_size..header_size.checked_add(compressed_size).ok_or(Error::Format("chunk size"))?).ok_or(Error::Format("chunk size"))?;
    let mut data = body.to_vec();
    if stored_as & 2 != 0 {
        let (secret, tag) = sealed.ok_or(Error::Unsupported("encrypted chunk"))?;
        let key = secret_for(secrets, &secret).ok_or(Error::Encrypted)?;
        let nonce = sha.as_ref().map(|s| &s[..12]).ok_or(Error::Unsupported("encrypted chunk"))?;
        data = decrypt(key, nonce, &tag, &data)?;
    }
    if stored_as & 1 != 0 { data = inflate(&data, window.clamp(1, MAX_WINDOW))?; }
    let sha_ok = |s: &[u8; 20]| Sha1::digest(&data).as_slice() == s;
    let verified = if hash_type & 2 != 0 { sha.as_ref().is_some_and(sha_ok) } else { rolling_hash(&data) == hash };
    if !verified || (expected.sha != [0; 20] && !sha_ok(&expected.sha)) { return Err(Error::Hash); }
    Ok(data)
}

/// A relative path from a manifest, refused if it could leave the install folder.
pub fn safe_relative(name: &str) -> Option<Vec<String>> {
    let parts: Vec<String> = name.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").map(str::to_owned).collect();
    let bad = |p: &str| p == ".." || p.contains(':') || p.ends_with('.') || p.ends_with(' ') || p.bytes().any(|b| b < 0x20 || b"<>\"|?*".contains(&b));
    (!parts.is_empty() && !name.starts_with(['/', '\\']) && !parts.iter().any(|p| bad(p))).then_some(parts)
}

/// What a download has to do, given the files already completed by an earlier attempt.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// Files still to write, in manifest order.
    pub files: Vec<usize>,
    /// Chunks to fetch, in the order the writer first needs them.
    pub chunk_order: Vec<usize>,
    /// For each chunk index, how many file parts still read from it.
    pub uses: HashMap<usize, usize>,
    pub download_bytes: u64,
    pub write_bytes: u64,
    pub install_bytes: u64,
}

#[cfg(test)]
pub fn plan(m: &Manifest, done: &dyn Fn(&FileEntry) -> bool) -> R<Plan> {
    plan_with(m, done, &|_, _| false)
}

/// The same plan for an update: parts for which `local` answers true are read from the build
/// already on the disk, so their chunks are neither fetched nor counted.
pub fn plan_with(m: &Manifest, done: &dyn Fn(&FileEntry) -> bool, local: &dyn Fn(&FileEntry, &ChunkPart) -> bool) -> R<Plan> {
    let index: HashMap<Guid, usize> = m.chunks.iter().enumerate().map(|(i, c)| (c.guid, i)).collect();
    let mut p = Plan { files: vec![], chunk_order: vec![], uses: HashMap::new(), download_bytes: 0, write_bytes: 0, install_bytes: 0 };
    for (i, f) in m.files.iter().enumerate() {
        p.install_bytes += f.size();
        if !f.symlink.is_empty() || done(f) { continue; }
        p.files.push(i);
        p.write_bytes += f.size();
        for part in &f.parts {
            let c = *index.get(&part.guid).ok_or(Error::Format("unknown chunk"))?;
            let chunk = &m.chunks[c];
            if part.offset as u64 + part.size as u64 > chunk.window_size.max(1) as u64 && chunk.window_size != 0 { return Err(Error::Format("part range")); }
            if local(f, part) { continue; }
            let uses = p.uses.entry(c).or_insert(0);
            if *uses == 0 { p.chunk_order.push(c); p.download_bytes += chunk.file_size; }
            *uses += 1;
        }
    }
    Ok(p)
}

/// Download and write progress, as reported to the install UI.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Progress { pub downloaded: u64, pub download_total: u64, pub written: u64, pub write_total: u64 }

impl Progress {
    /// Percent of the install done: writing is what finishes it, and every byte written
    /// needed its chunk downloaded first.
    pub fn percent(&self) -> f32 {
        if self.write_total == 0 { return if self.download_total == 0 { 100.0 } else { 0.0 }; }
        let dl = if self.download_total == 0 { 1.0 } else { self.downloaded as f64 / self.download_total as f64 };
        let wr = self.written as f64 / self.write_total as f64;
        ((dl * 0.5 + wr * 0.5) * 100.0).clamp(0.0, 100.0) as f32
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    pub(crate) fn fstring(out: &mut Vec<u8>, s: &str) {
        if s.is_empty() { out.extend(0i32.to_le_bytes()); return; }
        out.extend((s.len() as i32 + 1).to_le_bytes()); out.extend(s.as_bytes()); out.push(0);
    }
    fn section(out: &mut Vec<u8>, body: Vec<u8>) { out.extend((body.len() as u32 + 4).to_le_bytes()); out.extend(body); }
    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap(); e.finish().unwrap()
    }

    pub(crate) fn chunk_file(guid: Guid, data: &[u8], compress: bool, version: u32) -> Vec<u8> {
        let body = if compress { zlib(data) } else { data.to_vec() };
        let mut h = Vec::new();
        h.extend(CHUNK_MAGIC.to_le_bytes()); h.extend(version.to_le_bytes());
        let size = 4 + 4 + 4 + 4 + 16 + 8 + 1 + if version >= 2 { 21 } else { 0 } + if version >= 3 { 4 } else { 0 };
        h.extend((size as u32).to_le_bytes()); h.extend((body.len() as u32).to_le_bytes());
        for g in guid { h.extend(g.to_le_bytes()); }
        h.extend(rolling_hash(data).to_le_bytes()); h.push(compress as u8);
        if version >= 2 { h.extend(Sha1::digest(data)); h.push(3); }
        if version >= 3 { h.extend((data.len() as u32).to_le_bytes()); }
        h.extend(body); h
    }

    /// A small binary manifest (feature level 18) with two chunks and three files.
    pub(crate) fn sample() -> (Vec<u8>, Vec<Vec<u8>>, Vec<Guid>) {
        let windows = vec![b"HELLO-WORLD-".repeat(10), (0..=255u8).cycle().take(700).collect::<Vec<u8>>()];
        let guids: Vec<Guid> = vec![[1, 2, 3, 4], [0xAABBCCDD, 5, 6, 0xFFFFFFFF]];
        let mut body = Vec::new();
        let mut meta = vec![0u8]; // data version
        meta.extend(18u32.to_le_bytes()); meta.push(0); meta.extend(0u32.to_le_bytes());
        for s in ["QAGame", "1.0.0-CL-1", "Bin/Game.exe", "-windowed"] { fstring(&mut meta, s); }
        meta.extend(1u32.to_le_bytes()); fstring(&mut meta, "prereq-1");
        for s in ["VC Redist", "Redist/vc.exe", "/quiet"] { fstring(&mut meta, s); }
        section(&mut body, meta);
        let mut cdl = vec![0u8]; cdl.extend(2u32.to_le_bytes());
        for g in &guids { for w in g { cdl.extend(w.to_le_bytes()); } }
        for w in &windows { cdl.extend(rolling_hash(w).to_le_bytes()); }
        for w in &windows { cdl.extend(Sha1::digest(w)); }
        cdl.extend([7u8, 42]);
        for w in &windows { cdl.extend((w.len() as u32).to_le_bytes()); }
        let files_raw: Vec<Vec<u8>> = windows.iter().zip(&guids).map(|(w, g)| chunk_file(*g, w, true, 3)).collect();
        for f in &files_raw { cdl.extend((f.len() as i64).to_le_bytes()); }
        section(&mut body, cdl);
        // Files: a.txt = window0[0..50] + window1[100..300]; Bin/Game.exe = window1[0..700]; empty.dat = nothing
        let contents: Vec<Vec<u8>> = vec![[&windows[0][0..50], &windows[1][100..300]].concat(), windows[1].clone(), vec![]];
        let parts: Vec<Vec<(usize, u32, u32)>> = vec![vec![(0, 0, 50), (1, 100, 200)], vec![(1, 0, 700)], vec![]];
        let names = ["a.txt", "Bin/Game.exe", "empty.dat"];
        let mut fml = vec![0u8]; fml.extend(3u32.to_le_bytes());
        for n in names { fstring(&mut fml, n); }
        for _ in names { fstring(&mut fml, ""); }
        for c in &contents { fml.extend(Sha1::digest(c)); }
        fml.extend([0u8, 4, 0]);
        for _ in names { fml.extend(0u32.to_le_bytes()); }
        for ps in &parts {
            fml.extend((ps.len() as u32).to_le_bytes());
            for (c, off, size) in ps { fml.extend(28u32.to_le_bytes()); for w in guids[*c] { fml.extend(w.to_le_bytes()); } fml.extend(off.to_le_bytes()); fml.extend(size.to_le_bytes()); }
        }
        section(&mut body, fml);
        let mut cf = vec![0u8]; cf.extend(1u32.to_le_bytes()); fstring(&mut cf, "BuildLabel"); fstring(&mut cf, "Live");
        section(&mut body, cf);
        let compressed = zlib(&body);
        let mut out = Vec::new();
        out.extend(MANIFEST_MAGIC.to_le_bytes()); out.extend(41u32.to_le_bytes());
        out.extend((body.len() as u32).to_le_bytes()); out.extend((compressed.len() as u32).to_le_bytes());
        out.extend(Sha1::digest(&body)); out.push(1); out.extend(18u32.to_le_bytes());
        out.extend(compressed);
        (out, files_raw, guids)
    }

    #[test]
    fn binary_manifest_reads_meta_chunks_files_and_custom_fields() {
        let (bytes, _, guids) = sample();
        let sha = Sha1::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>();
        let m = parse(&bytes, Some(&sha), &Secrets::new()).unwrap();
        assert_eq!((m.app_name.as_str(), m.build_version.as_str(), m.launch_exe.as_str(), m.launch_command.as_str()), ("QAGame", "1.0.0-CL-1", "Bin/Game.exe", "-windowed"));
        assert_eq!(m.prereq_path, "Redist/vc.exe");
        assert_eq!(m.chunks.len(), 2);
        assert_eq!(m.chunks[1].guid, guids[1]);
        assert_eq!(m.chunks[1].group, 42);
        assert_eq!(m.files.iter().map(|f| f.size()).collect::<Vec<_>>(), vec![250, 700, 0]);
        assert_eq!(m.files[1].flags, 4);
        assert_eq!(m.custom_fields.get("BuildLabel").map(String::as_str), Some("Live"));
        assert_eq!(parse(&bytes, Some("00"), &Secrets::new()), Err(Error::Hash));
        let mut broken = bytes.clone(); let last = broken.len() - 1; broken[last] ^= 0xFF;
        assert!(parse(&broken, None, &Secrets::new()).is_err());
        assert!(parse(&bytes[..30], None, &Secrets::new()).is_err());
    }

    #[test]
    fn chunk_paths_follow_the_cdn_layout_of_each_feature_level() {
        let c = ChunkInfo { guid: [0x01020304, 0xA, 0xB, 0xC], hash: 0x0123_4567_89AB_CDEF, sha: [0; 20], group: 7, window_size: 1 << 20, file_size: 1, secret_guid: None };
        assert_eq!(c.path(18), "ChunksV4/07/0123456789ABCDEF_010203040000000A0000000B0000000C.chunk");
        assert_eq!(c.path(12), "ChunksV3/07/0123456789ABCDEF_010203040000000A0000000B0000000C.chunk");
        assert_eq!(c.path(2), "Chunks/07/0123456789ABCDEF_010203040000000A0000000B0000000C.chunk");
        let v5 = c.path(22);
        assert!(v5.starts_with("ChunksV5/plain/07/") && v5.ends_with(".chunk"));
        assert_eq!(v5, format!("ChunksV5/plain/07/{}_{}.chunk", URL_SAFE_NO_PAD.encode(c.hash.to_le_bytes()), URL_SAFE_NO_PAD.encode(guid_bytes(&c.guid))));
    }

    #[test]
    fn chunks_decode_verify_and_reject_tampering() {
        let (bytes, raws, _) = sample();
        let m = parse(&bytes, None, &Secrets::new()).unwrap();
        for (raw, info) in raws.iter().zip(&m.chunks) {
            let data = decode_chunk(raw, info, &Secrets::new()).unwrap();
            assert_eq!(data.len() as u32, info.window_size);
        }
        let mut bad = raws[0].clone(); let i = bad.len() - 3; bad[i] ^= 1;
        assert!(decode_chunk(&bad, &m.chunks[0], &Secrets::new()).is_err());
        assert!(decode_chunk(&raws[0], &m.chunks[1], &Secrets::new()).is_err());
        // Version 1 header: rolling hash only, stored plain.
        let plain = chunk_file(m.chunks[0].guid, &b"HELLO-WORLD-".repeat(10), false, 1);
        let mut info = m.chunks[0].clone(); info.sha = [0; 20];
        assert!(decode_chunk(&plain, &info, &Secrets::new()).is_ok());
    }

    #[test]
    fn encrypted_chunks_need_and_use_their_key() {
        let data = b"secret game bytes".repeat(20);
        let key = [7u8; 32];
        let secret_guid: Guid = [9, 9, 9, 9];
        let sha = Sha1::digest(&data);
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let sealed = cipher.encrypt(Nonce::from_slice(&sha[..12]), data.as_slice()).unwrap();
        let (ct, tag) = sealed.split_at(sealed.len() - 16);
        let guid: Guid = [1, 1, 1, 1];
        let mut h = Vec::new();
        h.extend(CHUNK_MAGIC.to_le_bytes()); h.extend(4u32.to_le_bytes());
        h.extend((4 * 4 + 16 + 8 + 1 + 21 + 4 + 16 + 16u32).to_le_bytes()); h.extend((ct.len() as u32).to_le_bytes());
        for g in guid { h.extend(g.to_le_bytes()); }
        h.extend(rolling_hash(&data).to_le_bytes()); h.push(2); h.extend(sha); h.push(2);
        h.extend((data.len() as u32).to_le_bytes());
        for g in secret_guid { h.extend(g.to_le_bytes()); }
        h.extend(tag); h.extend(ct);
        let info = ChunkInfo { guid, hash: 0, sha: sha.into(), group: 0, window_size: data.len() as u32, file_size: 0, secret_guid: Some(secret_guid) };
        assert_eq!(decode_chunk(&h, &info, &Secrets::new()), Err(Error::Encrypted));
        let secrets = Secrets::from([(guid_hex(&secret_guid), key.iter().map(|b| format!("{b:02x}")).collect())]);
        assert_eq!(decode_chunk(&h, &info, &secrets).unwrap(), data);
    }

    #[test]
    fn json_manifest_numbers_and_guids_decode() {
        assert_eq!(blob_u64("001002000").unwrap(), 0x0201);
        assert_eq!(blob_u64("013000000000").unwrap(), 13);
        assert!(blob_u64("1").is_err() && blob_u64("999").is_err());
        let json = r#"{"ManifestFileVersion":"013000000000","AppNameString":"Old","BuildVersionString":"1","LaunchExeString":"Game.exe","LaunchCommand":"",
          "FileManifestList":[{"Filename":"Game.exe","FileHash":"001002003004005006007008009010011012013014015016017018019020","bIsUnixExecutable":true,
            "FileChunkParts":[{"Guid":"0102030400000005000000060000000A","Offset":"000000000000","Size":"016000000000"}]}],
          "ChunkHashList":{"0102030400000005000000060000000A":"001000000000000000000000"},
          "ChunkShaList":{"0102030400000005000000060000000A":"0000000000000000000000000000000000000000"},
          "DataGroupList":{"0102030400000005000000060000000A":"012000"},
          "ChunkFilesizeList":{"0102030400000005000000060000000A":"100000000000000000000000"}}"#;
        let m = parse(json.as_bytes(), None, &Secrets::new()).unwrap();
        assert_eq!(m.feature_level, 13);
        assert_eq!(m.chunks[0].guid, [0x01020304, 5, 6, 10]);
        assert_eq!(m.chunks[0].group, 12);
        assert_eq!(m.chunks[0].file_size, 100);
        assert_eq!(m.files[0].sha[..3], [1, 2, 3]);
        assert_eq!(m.files[0].flags, 4);
        assert_eq!(m.files[0].size(), 16);
    }

    #[test]
    fn plan_orders_chunks_by_first_use_and_skips_finished_files() {
        let (bytes, _, _) = sample();
        let m = parse(&bytes, None, &Secrets::new()).unwrap();
        let all = plan(&m, &|_| false).unwrap();
        assert_eq!(all.files, vec![0, 1, 2]);
        assert_eq!(all.chunk_order, vec![0, 1]);
        assert_eq!(all.uses[&1], 2);
        assert_eq!(all.write_bytes, 950);
        let resumed = plan(&m, &|f| f.name == "a.txt").unwrap();
        assert_eq!(resumed.files, vec![1, 2]);
        assert_eq!(resumed.chunk_order, vec![1]);
        assert_eq!(resumed.uses.get(&0), None);
        assert_eq!(resumed.install_bytes, 950);
    }

    #[test]
    fn progress_counts_download_and_write_halves() {
        let mut p = Progress { downloaded: 0, download_total: 100, written: 0, write_total: 400 };
        assert_eq!(p.percent(), 0.0);
        p.downloaded = 100; assert_eq!(p.percent(), 50.0);
        p.written = 200; assert_eq!(p.percent(), 75.0);
        p.written = 400; assert_eq!(p.percent(), 100.0);
        assert_eq!(Progress::default().percent(), 100.0);
    }

    #[test]
    fn manifest_paths_cannot_escape_the_install_folder() {
        assert_eq!(safe_relative("Bin\\Game.exe").unwrap(), vec!["Bin", "Game.exe"]);
        assert_eq!(safe_relative("./Data/x.pak").unwrap(), vec!["Data", "x.pak"]);
        for bad in ["../x", "/abs", "C:\\Windows\\x", "a/../../b", "", "con.", "a/b?"] { assert!(safe_relative(bad).is_none(), "{bad}"); }
    }

    #[test]
    fn rolling_hash_matches_known_values() {
        assert_eq!(rolling_hash(b""), 0);
        // One byte: the table entry itself; two bytes rotate the first.
        let one = rolling_hash(&[1]);
        assert_eq!(rolling_hash(&[1, 0]), one.rotate_left(1));
    }
}

