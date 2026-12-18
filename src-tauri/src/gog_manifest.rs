//! GOG's content system (generation 2), read natively: the build list of a game, the build
//! manifest (depots, their languages and sizes), each depot's file list and the chunks files are
//! made of. Everything here works on bytes and JSON only, so it is tested on its own; the
//! network side lives in gog_download.rs and gog_install.rs.
//!
//! Format, as GOG serves it:
//! - builds: `content-system.gog.com/products/{id}/os/windows/builds?generation=2` → `items[]`
//!   with `generation` and `link` (a zlib-compressed build manifest on GOG's CDN);
//! - build manifest: `depots[]` (`manifest` hash, `productId`, `languages`, `size`,
//!   `compressedSize`, `isGogDepot`), `installDirectory`, `products`, `dependencies`;
//! - depot manifest (`…/content-system/v2/meta/ab/cd/<hash>`, zlib): `depot.items[]`
//!   (`DepotFile` with `path`, `chunks[]`, `md5`, `flags`, `sfcRef`; `DepotDirectory`;
//!   `DepotLink`) and an optional `depot.smallFilesContainer`;
//! - chunks: `<secure link>/ab/cd/<compressedMd5>`, zlib, checked against `compressedMd5`
//!   before and `md5` after inflating.
use std::io::Read;

use serde_json::Value;

/// Largest manifest or chunk Aster inflates: GOG's chunks are 10 MiB, manifests a few MiB.
pub const INFLATE_LIMIT: usize = 256 * 1024 * 1024;
const MAX_CHUNK: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    Unreadable,
    Corrupt,
    UnsafePath,
    OldFormat,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unreadable => "GOG's download information couldn't be read",
            Self::Corrupt => "GOG download failed verification",
            Self::UnsafePath => "GOG download has an unsafe file path",
            Self::OldFormat => "This GOG game only offers an older download format that Aster can't install yet",
        })
    }
}

pub type R<T> = Result<T, Error>;

// ---- MD5 (RFC 1321): the only hash GOG's content system uses. ----

pub struct Md5 { state: [u32; 4], buffer: Vec<u8>, length: u64 }

const S: [u32; 64] = [7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
    4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21];

fn k(i: usize) -> u32 { ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32 }

impl Default for Md5 { fn default() -> Self { Self::new() } }

impl Md5 {
    pub fn new() -> Self { Self { state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476], buffer: Vec::with_capacity(64), length: 0 } }
    fn block(&mut self, block: &[u8]) {
        let m: Vec<u32> = block.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
        let [mut a, mut b, mut c, mut d] = self.state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k(i)).wrapping_add(m[g]);
            a = d; d = c; c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        for (s, v) in self.state.iter_mut().zip([a, b, c, d]) { *s = s.wrapping_add(v); }
    }
    pub fn update(&mut self, mut data: &[u8]) {
        self.length = self.length.wrapping_add(data.len() as u64);
        if !self.buffer.is_empty() {
            let take = (64 - self.buffer.len()).min(data.len());
            self.buffer.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.buffer.len() == 64 { let b = std::mem::take(&mut self.buffer); self.block(&b); }
        }
        let mut blocks = data.chunks_exact(64);
        for b in &mut blocks { self.block(b); }
        self.buffer.extend_from_slice(blocks.remainder());
    }
    pub fn hex(mut self) -> String {
        let bits = self.length.wrapping_mul(8);
        let mut tail = vec![0x80u8];
        while (self.buffer.len() + tail.len()) % 64 != 56 { tail.push(0); }
        tail.extend_from_slice(&bits.to_le_bytes());
        let length = self.length;
        self.update(&tail);
        self.length = length;
        self.state.iter().flat_map(|w| w.to_le_bytes()).map(|b| format!("{b:02x}")).collect()
    }
}

pub fn md5_hex(data: &[u8]) -> String { let mut h = Md5::new(); h.update(data); h.hex() }

fn hash(value: &str) -> Option<String> {
    (value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit())).then(|| value.to_ascii_lowercase())
}

/// `ab/cd/abcd…`: where GOG keeps a manifest or a chunk named by its MD5.
pub fn galaxy_path(md5: &str) -> Option<String> {
    let h = hash(md5)?;
    Some(format!("{}/{}/{h}", &h[0..2], &h[2..4]))
}

/// Inflates zlib data, refusing anything that grows past `limit`.
pub fn inflate(data: &[u8], limit: usize) -> R<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data).take(limit as u64 + 1).read_to_end(&mut out).map_err(|_| Error::Corrupt)?;
    if out.len() > limit { return Err(Error::Corrupt); }
    Ok(out)
}

/// A manifest as served: zlib-compressed JSON, or plain JSON on some mirrors.
pub fn manifest_json(data: &[u8]) -> R<Value> {
    let plain = if data.first() == Some(&b'{') { data.to_vec() } else { inflate(data, INFLATE_LIMIT)? };
    serde_json::from_slice(&plain).map_err(|_| Error::Unreadable)
}

/// A file path from a manifest, split into folder names Windows accepts; never leaves the game folder.
pub fn safe_relative(name: &str) -> Option<Vec<String>> {
    let parts: Vec<String> = name.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").map(str::to_owned).collect();
    let reserved = |p: &str| {
        let stem = p.split('.').next().unwrap_or_default().to_ascii_uppercase();
        matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit())
    };
    let bad = |p: &str| p == ".." || p.contains(':') || p.ends_with('.') || p.ends_with(' ') || reserved(p)
        || p.bytes().any(|b| b < 0x20 || b"<>\"|?*".contains(&b));
    (!parts.is_empty() && !name.starts_with(['/', '\\']) && !parts.iter().any(|p| bad(p))).then_some(parts)
}

// ---- Builds ----

#[derive(Debug, Clone, PartialEq)]
pub struct Build { pub id: String, pub generation: u8, pub link: String, pub version: String }

/// The game's public builds, newest first, as the build list gives them (branches left out).
pub fn builds(v: &Value) -> Vec<Build> {
    v.get("items").and_then(Value::as_array).into_iter().flatten().filter(|item| {
        item.get("branch").is_none_or(Value::is_null) && item.get("public").and_then(Value::as_bool) != Some(false)
    }).filter_map(|item| Some(Build {
        id: item.get("build_id")?.as_str()?.to_owned(),
        generation: item.get("generation").and_then(Value::as_u64).unwrap_or(1) as u8,
        link: item.get("link")?.as_str()?.to_owned(),
        version: item.get("version_name").and_then(Value::as_str).unwrap_or_default().to_owned(),
    })).collect()
}

/// The newest build Aster can install (generation 2).
pub fn installable_build(v: &Value) -> R<Build> {
    let all = builds(v);
    if let Some(build) = all.iter().find(|b| b.generation == 2) { return Ok(build.clone()); }
    Err(if all.is_empty() { Error::Unreadable } else { Error::OldFormat })
}

/// Only GOG's own CDN serves manifests; the folder before `/content-system/v2/meta/` is its root.
pub fn meta_root(link: &str) -> Option<String> {
    let rest = link.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    let official = matches!(host, "gog-cdn-fastly.gog.com" | "cdn.gog.com" | "gog-cdn.gcdn.co")
        || host.strip_prefix("gog-cdn-fastly-").and_then(|name| name.strip_suffix(".gog.com"))
            .is_some_and(|name| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'));
    if !official { return None; }
    let file = path.strip_prefix("content-system/v2/meta/")?;
    let expected = galaxy_path(file.rsplit('/').next()?)?;
    file.eq_ignore_ascii_case(&expected).then(|| format!("https://{host}/content-system/v2/meta"))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Depot {
    pub manifest: String,
    pub product_id: String,
    pub languages: Vec<String>,
    pub size: u64,
    pub compressed_size: u64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BuildManifest {
    pub base_product_id: String,
    pub build_id: String,
    pub install_directory: String,
    pub depots: Vec<Depot>,
    pub dependencies: Vec<String>,
    pub products: Vec<(String, String)>,
}

pub fn parse_build(v: &Value) -> R<BuildManifest> {
    if v.get("version").and_then(Value::as_u64).is_some_and(|n| n != 2) { return Err(Error::OldFormat); }
    let text = |k: &str| v.get(k).and_then(|x| x.as_str().map(str::to_owned).or_else(|| x.as_u64().map(|n| n.to_string()))).unwrap_or_default();
    let base = text("baseProductId");
    if base.is_empty() || !base.bytes().all(|b| b.is_ascii_digit()) { return Err(Error::Unreadable); }
    let depots = v.get("depots").and_then(Value::as_array).ok_or(Error::Unreadable)?.iter().map(|d| {
        let product = d.get("productId").and_then(|x| x.as_str().map(str::to_owned).or_else(|| x.as_u64().map(|n| n.to_string()))).unwrap_or_else(|| base.clone());
        Some(Depot {
            manifest: hash(d.get("manifest")?.as_str()?)?,
            product_id: product.bytes().all(|b| b.is_ascii_digit()).then_some(product)?,
            languages: d.get("languages").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_else(|| vec!["*".into()]),
            size: d.get("size").and_then(Value::as_u64).unwrap_or(0),
            compressed_size: d.get("compressedSize").and_then(Value::as_u64).unwrap_or(0),
        })
    }).collect::<Option<Vec<_>>>().ok_or(Error::Unreadable)?;
    Ok(BuildManifest {
        build_id: text("buildId"),
        install_directory: text("installDirectory"),
        dependencies: v.get("dependencies").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect(),
        products: v.get("products").and_then(Value::as_array).into_iter().flatten().filter_map(|p| {
            let id = p.get("productId").and_then(|x| x.as_str().map(str::to_owned).or_else(|| x.as_u64().map(|n| n.to_string())))?;
            Some((id, p.get("name").and_then(Value::as_str).unwrap_or_default().to_owned()))
        }).collect(),
        base_product_id: base,
        depots,
    })
}

fn every_language(l: &str) -> bool { l == "*" || l.eq_ignore_ascii_case("all") }

impl BuildManifest {
    /// The languages a player can choose, in the manifest's order ("*" depots go with every one).
    pub fn languages(&self, owned: &dyn Fn(&str) -> bool) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for l in self.depots.iter().filter(|d| self.includes(d, owned)).flat_map(|d| &d.languages) {
            if !every_language(l) && !out.iter().any(|o| o.eq_ignore_ascii_case(l)) { out.push(l.clone()); }
        }
        out
    }
    fn includes(&self, depot: &Depot, owned: &dyn Fn(&str) -> bool) -> bool {
        depot.product_id == self.base_product_id || owned(&depot.product_id)
    }

    /// The depots one install downloads: the game's and owned extras', for every language or `language`.
    pub fn depots_for(&self, language: Option<&str>, owned: &dyn Fn(&str) -> bool) -> Vec<&Depot> {
        self.depots.iter().filter(|d| self.includes(d, owned))
            .filter(|d| d.languages.iter().any(|l| every_language(l) || language.is_some_and(|x| x.eq_ignore_ascii_case(l))))
            .collect()
    }
    /// Bytes on disk and bytes to download for one language.
    pub fn size_for(&self, language: Option<&str>, owned: &dyn Fn(&str) -> bool) -> (u64, u64) {
        self.depots_for(language, owned).iter().fold((0, 0), |(s, c), d| (s + d.size, c + d.compressed_size))
    }
}

/// The language to install: the one asked for, else one in the same language family as the
/// app's, else English, else the first offered.
pub fn pick_language(available: &[String], wanted: Option<&str>, app: &str) -> Option<String> {
    let primary = |l: &str| l.split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase();
    if let Some(w) = wanted { if let Some(l) = available.iter().find(|l| l.eq_ignore_ascii_case(w)) { return Some(l.clone()); } }
    for want in [wanted.map(primary), Some(primary(app)), Some("en".to_owned())].into_iter().flatten() {
        if let Some(l) = available.iter().find(|l| primary(l) == want || (want == "en" && l.eq_ignore_ascii_case("english"))) { return Some(l.clone()); }
    }
    available.first().cloned()
}

// ---- Depots ----

#[derive(Debug, Clone, PartialEq)]
pub struct Chunk { pub md5: String, pub size: u64, pub compressed_md5: String, pub compressed_size: u64 }

#[derive(Debug, Clone, PartialEq)]
pub enum Kind { File, Directory, Link }

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub path: Vec<String>,
    pub kind: Kind,
    pub chunks: Vec<Chunk>,
    /// The whole file's MD5, when GOG gives it (files of more than one chunk).
    pub md5: Option<String>,
    /// GOG publishes SHA-256 for files in the internal dependency repository.
    pub sha256: Option<String>,
    /// Files for GOG's own installer scripts, not the game: Aster leaves them out.
    pub support: bool,
    /// Where a small file sits inside the depot's small-files container: offset, size.
    pub sfc: Option<(u64, u64)>,
}

impl Item {
    pub fn size(&self) -> u64 {
        if self.chunks.is_empty() { self.sfc.map_or(0, |(_, s)| s) } else { self.chunks.iter().map(|c| c.size).sum() }
    }
    pub fn compressed_size(&self) -> u64 { self.chunks.iter().map(|c| c.compressed_size).sum() }
    pub fn name(&self) -> String { self.path.join("/") }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DepotManifest { pub items: Vec<Item>, pub small_files: Vec<Chunk> }

fn chunks(v: Option<&Value>) -> R<Vec<Chunk>> {
    v.and_then(Value::as_array).into_iter().flatten().map(|c| {
        let chunk = Chunk {
            md5: c.get("md5").and_then(Value::as_str).and_then(hash).ok_or(Error::Unreadable)?,
            size: c.get("size").and_then(Value::as_u64).ok_or(Error::Unreadable)?,
            compressed_md5: c.get("compressedMd5").and_then(Value::as_str).and_then(hash).ok_or(Error::Unreadable)?,
            compressed_size: c.get("compressedSize").and_then(Value::as_u64).ok_or(Error::Unreadable)?,
        };
        if chunk.size > MAX_CHUNK || chunk.compressed_size > MAX_CHUNK { return Err(Error::Unreadable); }
        Ok(chunk)
    }).collect()
}

pub fn parse_depot(v: &Value) -> R<DepotManifest> {
    let depot = v.get("depot").ok_or(Error::Unreadable)?;
    let mut items = Vec::new();
    for item in depot.get("items").and_then(Value::as_array).ok_or(Error::Unreadable)? {
        let kind = match item.get("type").and_then(Value::as_str) {
            Some("DepotFile") => Kind::File,
            Some("DepotDirectory") => Kind::Directory,
            Some("DepotLink") => Kind::Link,
            _ => continue,
        };
        let raw = item.get("path").and_then(Value::as_str).ok_or(Error::Unreadable)?;
        let path = safe_relative(raw).ok_or(Error::UnsafePath)?;
        let flags: Vec<&str> = item.get("flags").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
        let sfc = item.get("sfcRef").and_then(|r| Some((r.get("offset")?.as_u64()?, r.get("size")?.as_u64()?)));
        let chunks = if kind == Kind::File { chunks(item.get("chunks"))? } else { Vec::new() };
        let md5 = item.get("md5").and_then(Value::as_str).and_then(hash)
            .or_else(|| (chunks.len() == 1).then(|| chunks[0].md5.clone()));
        let sha256 = item.get("sha256").and_then(Value::as_str)
            .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase);
        items.push(Item { path, kind, md5, sha256, support: flags.contains(&"support"), sfc, chunks });
    }
    Ok(DepotManifest { items, small_files: chunks(depot.pointer("/smallFilesContainer/chunks"))? })
}

/// One downloaded chunk, checked and inflated.
pub fn decode_chunk(raw: &[u8], c: &Chunk) -> R<Vec<u8>> {
    if raw.len() as u64 != c.compressed_size || md5_hex(raw) != c.compressed_md5 { return Err(Error::Corrupt); }
    let data = if c.compressed_size == c.size && c.compressed_md5 == c.md5 { raw.to_vec() } else { inflate(raw, c.size as usize)? };
    if data.len() as u64 != c.size || md5_hex(&data) != c.md5 { return Err(Error::Corrupt); }
    Ok(data)
}

// ---- Secure links ----

/// One CDN that serves the product's chunks: a URL pattern and the values it takes.
#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint { format: String, params: Vec<(String, String)>, path: String }

impl Endpoint {
    /// The URL of the file at `galaxy_path` (`ab/cd/hash`) on this CDN.
    pub fn url(&self, galaxy_path: &str) -> String {
        let mut path = format!("{}/{galaxy_path}", self.path.trim_end_matches('/'));
        if self.format.contains("/{path}") { path = path.trim_start_matches('/').to_owned(); }
        let mut out = self.format.replace("{path}", &path);
        for (k, v) in &self.params { out = out.replace(&format!("{{{k}}}"), v); }
        out
    }
    #[cfg(test)]
    pub fn local(base: &str) -> Self { Self { format: "{base_url}{path}".into(), params: vec![("base_url".into(), base.into())], path: "/store".into() } }
}

/// The CDNs a secure link names, best first; only https addresses with every value filled in.
#[cfg(test)]
pub fn endpoints(v: &Value) -> Vec<Endpoint> { endpoints_with(v, "https://") }

pub(crate) fn endpoints_with(v: &Value, scheme: &str) -> Vec<Endpoint> {
    let mut found: Vec<(bool, i64, Endpoint)> = v.get("urls").and_then(Value::as_array).into_iter().flatten().filter_map(|u| {
        if u.get("supports_generation").and_then(Value::as_array).is_some_and(|g| !g.iter().any(|x| x.as_u64() == Some(2))) { return None; }
        let format = u.get("url_format")?.as_str()?.to_owned();
        let params = u.get("parameters")?.as_object()?;
        let value = |x: &Value| x.as_str().map(str::to_owned).or_else(|| x.as_i64().map(|n| n.to_string()));
        let path = params.get("path").and_then(value).unwrap_or_default();
        let params: Vec<(String, String)> = params.iter().filter(|(k, _)| *k != "path").filter_map(|(k, x)| Some((k.clone(), value(x)?))).collect();
        let endpoint = Endpoint { format, params, path };
        let probe = endpoint.url("00/00/00000000000000000000000000000000");
        (probe.starts_with(scheme) && !probe.contains(['{', '}'])).then(|| (
            u.get("fallback_only").and_then(Value::as_bool).unwrap_or(false),
            -u.get("priority").and_then(Value::as_i64).unwrap_or(0),
            endpoint,
        ))
    }).collect();
    found.sort_by_key(|(fallback, priority, _)| (*fallback, *priority));
    found.into_iter().map(|(_, _, e)| e).collect()
}

// ---- goggame-<id>.info ----

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlayTask { pub path: String, pub arguments: String, pub working_dir: String }

/// The game's main play task, as `goggame-<id>.info` lists it.
pub fn play_task(info: &str) -> Option<PlayTask> {
    let v: Value = serde_json::from_str(info.trim_start_matches('\u{feff}')).ok()?;
    let tasks = v.get("playTasks")?.as_array()?;
    let file = |t: &&Value| t.get("type").and_then(Value::as_str).is_none_or(|k| k == "FileTask") && t.get("path").and_then(Value::as_str).is_some_and(|p| !p.is_empty());
    let game = |t: &&Value| t.get("category").and_then(Value::as_str).is_none_or(|c| c == "game" || c == "launcher");
    let task = tasks.iter().filter(file).find(|t| t.get("isPrimary").and_then(Value::as_bool) == Some(true))
        .or_else(|| tasks.iter().filter(file).find(game))?;
    let text = |k: &str| task.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
    Some(PlayTask { path: text("path"), arguments: text("arguments"), working_dir: text("workingDir") })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    pub fn zlib(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    /// A chunk entry for `data`, and the bytes a CDN serves for it.
    pub fn chunk(data: &[u8]) -> (Value, Vec<u8>) {
        let raw = zlib(data);
        (json!({"md5": md5_hex(data), "size": data.len(), "compressedMd5": md5_hex(&raw), "compressedSize": raw.len()}), raw)
    }

    #[test]
    fn md5_matches_rfc_1321_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(md5_hex(b"The quick brown fox jumps over the lazy dog"), "9e107d9d372bb6826bd81d3542a419d6");
        let long: Vec<u8> = (0..100_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut streamed = Md5::new();
        for piece in long.chunks(37) { streamed.update(piece); }
        assert_eq!(streamed.hex(), md5_hex(&long));
        assert_eq!(md5_hex(&[b'a'; 64]), "014842d480b571495a4a0363793f7367");
    }

    #[test]
    fn galaxy_paths_and_meta_roots() {
        assert_eq!(galaxy_path("63B11EE937B521972D10F00D07081679").unwrap(), "63/b1/63b11ee937b521972d10f00d07081679");
        assert!(galaxy_path("../x").is_none());
        assert_eq!(meta_root("https://gog-cdn-fastly.gog.com/content-system/v2/meta/d8/1a/d81afdd5959201c063e52321cef2fbb6").unwrap(),
            "https://gog-cdn-fastly.gog.com/content-system/v2/meta");
        assert!(meta_root("https://evil.example/content-system/v2/meta/d8/1a/d81afdd5959201c063e52321cef2fbb6").is_none());
        assert!(meta_root("http://cdn.gog.com/content-system/v2/meta/d8/1a/d81afdd5959201c063e52321cef2fbb6").is_none());
        for host in ["gog-cdn.gcdn.co", "gog-cdn-fastly-cp77.gog.com"] {
            assert!(meta_root(&format!("https://{host}/content-system/v2/meta/d8/1a/d81afdd5959201c063e52321cef2fbb6")).is_some());
        }
        for invalid in ["/proxy/content-system/v2/meta/d8/1a/d81afdd5959201c063e52321cef2fbb6",
            "/content-system/v2/meta/d0/1a/d81afdd5959201c063e52321cef2fbb6",
            "/content-system/v2/meta/d8/1a/d81afdd5959201c063e52321cef2fbb6?variant=2"] {
            assert!(meta_root(&format!("https://gog-cdn.gcdn.co{invalid}")).is_none());
        }
    }

    #[test]
    fn builds_skip_branches_and_older_generations() {
        let v = json!({"items":[
            {"build_id":"9","generation":2,"branch":"beta","public":true,"link":"https://cdn.gog.com/b"},
            {"build_id":"8","generation":1,"branch":null,"link":"https://cdn.gog.com/old"},
            {"build_id":"7","generation":2,"branch":null,"version_name":"1.5","link":"https://cdn.gog.com/new"}]});
        let b = installable_build(&v).unwrap();
        assert_eq!((b.id.as_str(), b.version.as_str()), ("7", "1.5"));
        assert_eq!(installable_build(&json!({"items":[{"build_id":"1","generation":1,"link":"x"}]})), Err(Error::OldFormat));
    }

    /// Shaped like a real build manifest (The Witcher 3): language depots, shared ones, a DLC's.
    fn build() -> Value {
        json!({"version":2,"baseProductId":"1207664643","buildId":"60252882427245532","installDirectory":"The Witcher 3 Wild Hunt",
            "dependencies":["DirectX","MSVC2019_x64"],"products":[{"productId":"1207664643","name":"The Witcher 3"}],
            "offlineDepot":{"manifest":"be7fd0ac4337a1530e0c1672a5b630b8","languages":["*"],"productId":"1207664643","size":1},
            "depots":[
                {"manifest":"f69fc9841076806d22345d2705aaf9f1","productId":"1207664643","languages":["de-DE","en-US","it-IT"],"size":100,"compressedSize":60},
                {"manifest":"f2e6674dc100433d79c8aa9b092ca27c","productId":"1207664643","languages":["it-IT"],"size":40,"compressedSize":30},
                {"manifest":"35db4d03c54f58ab09ef1f12d2103ef1","productId":"1207664643","languages":["de-DE"],"size":41,"compressedSize":31},
                {"manifest":"d6af18f4d56d33685674dc76c0987fc2","productId":"1207664643","languages":["*"],"size":5,"compressedSize":2,"isGogDepot":true},
                {"manifest":"0ba0c3549719ac6fe8e8591fb20d0104","productId":"1640424747","languages":["*"],"size":1000,"compressedSize":900},
                {"manifest":"0ba0c3549719ac6fe8e8591fb20d0105","productId":"1640424747","languages":["fr-FR"],"size":20,"compressedSize":10}]})
    }

    #[test]
    fn build_manifests_give_languages_depots_and_sizes() {
        let m = parse_build(&build()).unwrap();
        assert_eq!(m.install_directory, "The Witcher 3 Wild Hunt");
        let none = |_: &str| false;
        let owns_extra = |p: &str| p == "1640424747";
        assert_eq!(m.languages(&none), ["de-DE", "en-US", "it-IT"]);
        assert_eq!(m.languages(&owns_extra), ["de-DE", "en-US", "it-IT", "fr-FR"]);
        assert_eq!(m.size_for(Some("it-IT"), &none), (145, 92));
        assert_eq!(m.size_for(Some("en-us"), &none), (105, 62));
        assert_eq!(m.depots_for(Some("it-IT"), &|p: &str| p == "1640424747").len(), 4);
        assert_eq!(parse_build(&json!({"version":1,"baseProductId":"1"})), Err(Error::OldFormat));
    }

    #[test]
    fn language_choice_follows_the_request_then_the_app() {
        let langs = vec!["de-DE".to_owned(), "en-US".to_owned(), "it-IT".to_owned()];
        assert_eq!(pick_language(&langs, Some("de-DE"), "it").as_deref(), Some("de-DE"));
        assert_eq!(pick_language(&langs, None, "it").as_deref(), Some("it-IT"));
        assert_eq!(pick_language(&langs, None, "ru").as_deref(), Some("en-US"));
        assert_eq!(pick_language(&["fr-FR".to_owned()], Some("xx"), "ru").as_deref(), Some("fr-FR"));
        assert_eq!(pick_language(&[], None, "it"), None);
    }

    #[test]
    fn depot_manifests_and_chunks_check_out() {
        let (c1, raw1) = chunk(b"hello ");
        let (c2, _) = chunk(b"world");
        let v = json!({"version":2,"depot":{"items":[
            {"type":"DepotFile","path":"bin\\Game.exe","flags":["executable"],"md5":md5_hex(b"hello world"),"chunks":[c1,c2]},
            {"type":"DepotFile","path":"galaxy_installer.exe","flags":["support"],"chunks":[]},
            {"type":"DepotDirectory","path":"saves"},
            {"type":"DepotFile","path":"goggame-1.info","chunks":[],"sfcRef":{"offset":3,"size":4}},
            {"type":"Unknown","path":"x"}],
            "smallFilesContainer":{"chunks":[chunk(b"...info").0]}}});
        let d = parse_depot(&v).unwrap();
        assert_eq!(d.items.len(), 4);
        assert_eq!(d.items[0].path, ["bin", "Game.exe"]);
        assert_eq!(d.items[0].size(), 11);
        assert!(d.items[1].support && d.items[2].kind == Kind::Directory);
        assert_eq!(d.items[3].sfc, Some((3, 4)));
        assert_eq!(d.small_files.len(), 1);
        assert_eq!(decode_chunk(&raw1, &d.items[0].chunks[0]).unwrap(), b"hello ");
        let mut bad = raw1.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(decode_chunk(&bad, &d.items[0].chunks[0]), Err(Error::Corrupt));
        let evil = json!({"depot":{"items":[{"type":"DepotFile","path":"..\\..\\Windows\\x.dll","chunks":[]}]}});
        assert_eq!(parse_depot(&evil), Err(Error::UnsafePath));
        assert!(safe_relative("C:\\x").is_none() && safe_relative("a\\CON.txt").is_none() && safe_relative("a\\COM1").is_none());
        assert_eq!(manifest_json(&zlib(br#"{"a":1}"#)).unwrap(), json!({"a":1}));
    }

    #[test]
    fn secure_links_fill_their_url_patterns() {
        let v = json!({"product_id":1,"type":"depot","urls":[
            {"endpoint_name":"edgecast","url_format":"{base_url}/{path}?{token}","priority":5,"fallback_only":true,"supports_generation":[1,2],
             "parameters":{"base_url":"https://edge.gog.com","path":"/content-system/v2/store/1","token":"t=1"}},
            {"endpoint_name":"fastly","url_format":"{base_url}/token=nva={expires_at}~dirs={dirs}~token={token}{path}","priority":10,"supports_generation":[2],
             "parameters":{"base_url":"https://gog-cdn-fastly.gog.com","path":"/content-system/v2/store/1","expires_at":1700000000,"dirs":4,"token":"abc"}},
            {"endpoint_name":"old","url_format":"{base_url}{path}","supports_generation":[1],"parameters":{"base_url":"https://old.gog.com","path":"/x"}},
            {"endpoint_name":"broken","url_format":"{base_url}{path}{missing}","parameters":{"base_url":"https://x.gog.com","path":"/x"}}]});
        let e = endpoints(&v);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].url("63/b1/63b1"), "https://gog-cdn-fastly.gog.com/token=nva=1700000000~dirs=4~token=abc/content-system/v2/store/1/63/b1/63b1");
        assert_eq!(e[1].url("63/b1/63b1"), "https://edge.gog.com/content-system/v2/store/1/63/b1/63b1?t=1");
    }

    #[test]
    fn info_files_name_the_primary_play_task() {
        let info = r#"{"gameId":"1207664643","playTasks":[
            {"category":"document","type":"FileTask","path":"manual.pdf"},
            {"category":"game","type":"FileTask","isPrimary":true,"path":"bin\\x64\\witcher3.exe","arguments":"-dx12","workingDir":"bin\\x64","name":"The Witcher 3"},
            {"category":"tool","type":"URLTask","link":"https://example.com"}]}"#;
        let t = play_task(info).unwrap();
        assert_eq!((t.path.as_str(), t.arguments.as_str(), t.working_dir.as_str()), ("bin\\x64\\witcher3.exe", "-dx12", "bin\\x64"));
        assert_eq!(play_task(r#"{"playTasks":[{"category":"game","path":"Game.exe"}]}"#).unwrap().path, "Game.exe");
        assert!(play_task(r#"{"playTasks":[]}"#).is_none());
    }
}
