//! Amazon Games build manifests ("manifest.proto"), read natively.
//!
//! The file is a 4-byte big-endian header length, a protobuf `ManifestHeader`
//! (compression, hash of the manifest body, signature), then the body, usually
//! LZMA-compressed: a protobuf `Manifest` of packages, each listing files with their size
//! and SHA-256. Every file is fetched whole from `<downloadUrl>/files/<sha256 hex>`.
//! Pure code: tested on its own (see the tests below).

const MAX_MANIFEST: usize = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct File {
    pub path: String,
    pub size: u64,
    /// 0 = SHA-256, 1 = SHAKE-128 (unseen in practice).
    pub hash_algorithm: u32,
    pub hash: Vec<u8>,
}

impl File {
    pub fn hash_hex(&self) -> String { self.hash.iter().map(|b| format!("{b:02x}")).collect() }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Manifest { pub files: Vec<File>, pub dirs: Vec<String> }

impl Manifest {
    pub fn size(&self) -> u64 { self.files.iter().map(|f| f.size).sum() }
}

#[derive(Debug, PartialEq)]
pub enum Error { Format(&'static str), Unsupported(&'static str) }

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Format(what) => write!(f, "Amazon manifest unreadable ({what})"),
            Error::Unsupported(what) => write!(f, "Unsupported Amazon download ({what})"),
        }
    }
}

type R<T> = Result<T, Error>;

/// Minimal protobuf wire reader: varints, length-delimited fields, skipping the rest.
pub struct Proto<'a> { data: &'a [u8], pos: usize }

pub enum Value<'a> { Varint(u64), Bytes(&'a [u8]) }

impl<'a> Proto<'a> {
    pub fn new(data: &'a [u8]) -> Self { Self { data, pos: 0 } }
    fn varint(&mut self) -> R<u64> {
        let mut out = 0u64;
        for shift in (0..64).step_by(7) {
            let b = *self.data.get(self.pos).ok_or(Error::Format("varint"))?;
            self.pos += 1;
            out |= ((b & 0x7F) as u64) << shift;
            if b & 0x80 == 0 { return Ok(out); }
        }
        Err(Error::Format("varint"))
    }
    fn skip(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self.pos.checked_add(n).filter(|e| *e <= self.data.len()).ok_or(Error::Format("length"))?;
        let out = &self.data[self.pos..end];
        self.pos = end;
        Ok(out)
    }
    /// The next field as (number, value); fixed-width fields are skipped over.
    pub fn next_field(&mut self) -> R<Option<(u32, Value<'a>)>> {
        loop {
            if self.pos >= self.data.len() { return Ok(None); }
            let key = self.varint()?;
            let (number, wire) = ((key >> 3) as u32, key & 7);
            if number == 0 { return Err(Error::Format("field")); }
            match wire {
                0 => return Ok(Some((number, Value::Varint(self.varint()?)))),
                2 => { let n = self.varint()? as usize; return Ok(Some((number, Value::Bytes(self.skip(n)?)))); }
                1 => { self.skip(8)?; }
                5 => { self.skip(4)?; }
                _ => return Err(Error::Format("wire type")),
            }
        }
    }
}

fn text(bytes: &[u8]) -> R<String> { String::from_utf8(bytes.to_vec()).map_err(|_| Error::Format("text")) }

#[derive(Debug, Default, PartialEq)]
pub struct Header { pub compression: u64, pub hash_algorithm: u64, pub hash: Vec<u8>, pub signature: Vec<u8> }

fn algorithm_and_value(data: &[u8]) -> R<(u64, Vec<u8>)> {
    let (mut algorithm, mut value) = (0, Vec::new());
    let mut p = Proto::new(data);
    while let Some((n, v)) = p.next_field()? {
        match (n, v) { (1, Value::Varint(a)) => algorithm = a, (2, Value::Bytes(b)) => value = b.to_vec(), _ => {} }
    }
    Ok((algorithm, value))
}

pub fn header(data: &[u8]) -> R<Header> {
    let mut h = Header::default();
    let mut p = Proto::new(data);
    while let Some((n, v)) = p.next_field()? {
        match (n, v) {
            (1, Value::Bytes(b)) => { let mut c = Proto::new(b); while let Some((n, v)) = c.next_field()? { if let (1, Value::Varint(a)) = (n, v) { h.compression = a; } } }
            (2, Value::Bytes(b)) => (h.hash_algorithm, h.hash) = algorithm_and_value(b)?,
            (3, Value::Bytes(b)) => h.signature = algorithm_and_value(b)?.1,
            _ => {}
        }
    }
    Ok(h)
}

fn file(data: &[u8]) -> R<File> {
    let mut f = File::default();
    let mut p = Proto::new(data);
    while let Some((n, v)) = p.next_field()? {
        match (n, v) {
            (1, Value::Bytes(b)) => f.path = text(b)?,
            (3, Value::Varint(s)) => f.size = s,
            (5, Value::Bytes(b)) => (f.hash_algorithm, f.hash) = algorithm_and_value(b).map(|(a, h)| (a as u32, h))?,
            _ => {}
        }
    }
    Ok(f)
}

fn decompress(compression: u64, body: &[u8]) -> R<Vec<u8>> {
    match compression {
        0 => Ok(body.to_vec()),
        1 => {
            let mut out = Vec::new();
            let mut input = std::io::BufReader::new(body);
            // Python's lzma module accepts both the .xz container and the legacy .lzma one.
            let result = if body.starts_with(&[0xFD, b'7', b'z', b'X', b'Z', 0]) {
                lzma_rs::xz_decompress(&mut input, &mut out).map_err(|_| ())
            } else {
                lzma_rs::lzma_decompress(&mut input, &mut out).map_err(|_| ())
            };
            result.map_err(|_| Error::Format("lzma"))?;
            if out.len() > MAX_MANIFEST { return Err(Error::Format("too large")); }
            Ok(out)
        }
        _ => Err(Error::Unsupported("compression")),
    }
}

/// Reads a manifest.proto as served next to the game files.
pub fn parse(data: &[u8]) -> R<Manifest> {
    let len = u32::from_be_bytes(data.get(..4).ok_or(Error::Format("header"))?.try_into().unwrap()) as usize;
    let head = header(data.get(4..4usize.checked_add(len).ok_or(Error::Format("header"))?).ok_or(Error::Format("header"))?)?;
    let body = decompress(head.compression, &data[4 + len..])?;
    // Integrity: the manifest comes over HTTPS from Amazon's CDN and every file it lists is
    // checked against its own SHA-256 after download. The header's RSA signature is not
    // re-verified here.
    let mut m = Manifest::default();
    let mut p = Proto::new(&body);
    // Manifest.packages (1) → Package.files (2) / dirs (3). Only the first package is a game.
    while let Some((n, v)) = p.next_field()? {
        let (1, Value::Bytes(pkg)) = (n, v) else { continue };
        let mut q = Proto::new(pkg);
        while let Some((n, v)) = q.next_field()? {
            match (n, v) {
                (2, Value::Bytes(b)) => m.files.push(file(b)?),
                (3, Value::Bytes(b)) => { let mut d = Proto::new(b); while let Some((n, v)) = d.next_field()? { if let (1, Value::Bytes(path)) = (n, v) { m.dirs.push(text(path)?); } } }
                _ => {}
            }
        }
        break;
    }
    Ok(m)
}

/// Install-relative path parts for a manifest path; None if it could leave the folder.
pub fn safe_relative(name: &str) -> Option<Vec<String>> {
    let parts: Vec<String> = name.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").map(str::to_owned).collect();
    let bad = |p: &str| p == ".." || p.contains(':') || p.bytes().any(|b| b < 0x20 || b"<>\"|?*".contains(&b));
    (!parts.is_empty() && !name.starts_with(['/', '\\']) && !parts.iter().any(|p| bad(p))).then_some(parts)
}

/// fuel.json is JSON5 in places: comments and trailing commas. Strip those and read it.
pub fn relaxed_json(text: &str) -> Option<serde_json::Value> {
    if let Ok(v) = serde_json::from_str(text) { return Some(v); }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' { if let Some(n) = chars.next() { out.push(n); } } else if c == '"' { in_string = false; }
            continue;
        }
        match c {
            '"' => { in_string = true; out.push(c); }
            '/' if chars.peek() == Some(&'/') => { while let Some(n) = chars.next() { if n == '\n' { out.push('\n'); break; } } }
            '/' if chars.peek() == Some(&'*') => { chars.next(); let mut prev = ' '; for n in chars.by_ref() { if prev == '*' && n == '/' { break; } prev = n; } }
            _ => out.push(c),
        }
    }
    // Trailing commas before } or ].
    let mut cleaned = String::with_capacity(out.len());
    let bytes: Vec<char> = out.chars().collect();
    let mut in_string = false;
    for (i, &c) in bytes.iter().enumerate() {
        if in_string { cleaned.push(c); if c == '\\' { continue; } if c == '"' && bytes.get(i.wrapping_sub(1)) != Some(&'\\') { in_string = false; } continue; }
        if c == '"' { in_string = true; }
        if c == ',' && bytes[i + 1..].iter().find(|n| !n.is_whitespace()).is_some_and(|n| *n == '}' || *n == ']') { continue; }
        cleaned.push(c);
    }
    serde_json::from_str(&cleaned).ok()
}

/// The launch plan in a game's fuel.json: program, arguments, working folder (relative).
#[derive(Debug, PartialEq)]
pub struct Fuel { pub command: String, pub args: Vec<String>, pub working_dir: Option<String> }

pub fn fuel(text: &str) -> Option<Fuel> {
    let v = relaxed_json(text)?;
    let main = v.get("Main")?;
    Some(Fuel {
        command: main.get("Command")?.as_str()?.to_owned(),
        args: main.get("Args").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
        working_dir: main.get("WorkingSubdirOverride").and_then(|w| w.as_str()).filter(|w| !w.is_empty()).map(str::to_owned),
    })
}

/// The programs fuel.json lists to be run once after the install (Visual C++, DirectX…), with their
/// arguments: «PostInstall», as nile and Heroic read it.
pub fn post_install(text: &str) -> Vec<(String, Vec<String>)> {
    let Some(v) = relaxed_json(text) else { return Vec::new() };
    v.get("PostInstall").and_then(|steps| steps.as_array()).into_iter().flatten().filter_map(|step| {
        let command = step.get("Command")?.as_str().filter(|command| !command.trim().is_empty())?.to_owned();
        let args = step.get("Args").and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
        Some((command, args))
    }).take(8).collect()
}

#[cfg(test)]
mod post_install_tests {
    #[test]
    fn the_steps_after_an_install_are_read_with_their_arguments() {
        let text = r#"{ "Main": { "Command": "game.exe" }, // launch
            "PostInstall": [ { "Command": "redist\\vc.exe", "Args": ["/quiet", "/norestart"] }, { "Command": "" }, ], }"#;
        assert_eq!(super::post_install(text), vec![("redist\\vc.exe".to_owned(), vec!["/quiet".to_owned(), "/norestart".to_owned()])]);
        assert!(super::post_install(r#"{ "Main": { "Command": "game.exe" } }"#).is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn varint(mut n: u64, out: &mut Vec<u8>) { loop { let b = (n & 0x7F) as u8; n >>= 7; if n == 0 { out.push(b); break; } out.push(b | 0x80); } }
    fn field_bytes(n: u32, data: &[u8], out: &mut Vec<u8>) { varint((n as u64) << 3 | 2, out); varint(data.len() as u64, out); out.extend(data); }
    fn field_varint(n: u32, v: u64, out: &mut Vec<u8>) { varint((n as u64) << 3, out); varint(v, out); }

    fn sample(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut pkg = Vec::new();
        field_bytes(1, b"Game", &mut pkg);
        for (path, data) in files {
            let mut f = Vec::new();
            field_bytes(1, path.as_bytes(), &mut f);
            field_varint(2, 0o644, &mut f);
            field_varint(3, data.len() as u64, &mut f);
            field_bytes(4, b"2023-01-01", &mut f);
            let mut h = Vec::new(); field_varint(1, 0, &mut h); field_bytes(2, &Sha256::digest(data), &mut h);
            field_bytes(5, &h, &mut f);
            field_varint(6, 0, &mut f);
            pkg.extend({ let mut x = Vec::new(); field_bytes(2, &f, &mut x); x });
        }
        let mut d = Vec::new(); field_bytes(1, b"Bin", &mut d); field_varint(2, 0o755, &mut d);
        field_bytes(3, &d, &mut pkg);
        let mut body = Vec::new(); field_bytes(1, &pkg, &mut body);
        let mut head = Vec::new();
        let mut c = Vec::new(); field_varint(1, 0, &mut c); field_bytes(1, &c, &mut head);
        let mut h = Vec::new(); field_varint(1, 0, &mut h); field_bytes(2, &Sha256::digest(&body), &mut h); field_bytes(2, &h, &mut head);
        let mut out = (head.len() as u32).to_be_bytes().to_vec();
        out.extend(head); out.extend(body); out
    }

    #[test]
    fn decodes_files_sizes_hashes_and_dirs() {
        let m = parse(&sample(&[("Bin\\Game.exe", b"MZ..."), ("fuel.json", b"{}")])).unwrap();
        assert_eq!(m.files.len(), 2);
        assert_eq!(m.files[0].path, "Bin\\Game.exe");
        assert_eq!(m.files[0].size, 5);
        assert_eq!(m.files[0].hash_hex(), Sha256::digest(b"MZ...").iter().map(|b| format!("{b:02x}")).collect::<String>());
        assert_eq!(m.dirs, vec!["Bin"]);
        assert_eq!(m.size(), 7);
    }

    #[test]
    fn rejects_truncated_or_tampered_manifests() {
        let data = sample(&[("a", b"x")]);
        assert!(parse(&data[..data.len() - 2]).is_err());
        let mut bad = data.clone(); bad[5] = 0xFF;
        assert!(parse(&bad).is_err());
        assert!(parse(&[0, 0]).is_err());
    }

    #[test]
    fn fuel_json5_with_comments_and_trailing_commas() {
        let f = fuel("{\n // launch\n \"SchemaVersion\": \"2\",\n \"Main\": { \"Command\": \"Bin\\\\Game.exe\", \"Args\": [\"-a\", \"//not a comment\",], /* x */ \"WorkingSubdirOverride\": \"Bin\", },\n}").unwrap();
        assert_eq!(f.command, "Bin\\Game.exe");
        assert_eq!(f.args, vec!["-a", "//not a comment"]);
        assert_eq!(f.working_dir.as_deref(), Some("Bin"));
        assert!(fuel("{\"Main\":{}}").is_none());
    }

    #[test]
    fn manifest_paths_stay_inside_the_install_folder() {
        assert_eq!(safe_relative("Bin\\x.dll").unwrap(), vec!["Bin", "x.dll"]);
        for bad in ["..\\x", "\\x", "C:x", ""] { assert!(safe_relative(bad).is_none()); }
    }
}
