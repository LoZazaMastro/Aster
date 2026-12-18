//! Epic cloud-save manifest and chunk writer.
//! Format references:
//! https://github.com/legendary-gl/legendary/blob/master/legendary/utils/savegame_helper.py
//! https://github.com/legendary-gl/legendary/blob/master/legendary/models/manifest.py
//! https://github.com/legendary-gl/legendary/blob/master/legendary/models/chunk.py
use std::collections::BTreeSet;
use std::io::{self, Read, Write};

use flate2::{write::ZlibEncoder, Compression};
use sha1::{Digest, Sha1};

use crate::epic_manifest::{rolling_hash, safe_relative, ChunkInfo, ChunkPart, FileEntry, Guid};

const WINDOW: usize = 1 << 20;
const FEATURE_LEVEL: u32 = 18;
const MANIFEST_MAGIC: u32 = 0x44BE_C00C;
const CHUNK_MAGIC: u32 = 0xB1FE_3AA2;
const MANIFEST_HEADER: u32 = 41;
const CHUNK_HEADER: u32 = 66;
const MAX_FILE: u64 = 256 << 20;
const MAX_TOTAL: u64 = 500 << 20;
const MAX_FILES: usize = 20_000;

pub(crate) struct Package {
    pub manifest_path: String,
    pub manifest: Vec<u8>,
    pub chunk_paths: Vec<String>,
}

pub(crate) struct SaveMetadata<'a> {
    pub app: &'a str,
    pub account: &'a str,
    pub build_version: &'a str,
    pub cloud_folder: &'a str,
    pub cloud_folder_mac: Option<&'a str>,
}

/// Pass the relative names and lengths from cloud_saves_local::list.
/// The caller opens the validated local files and spools each encoded chunk to private staging.
/// Only after Ok(Some(_)) should it request upload links and upload chunks, then the manifest.
pub(crate) fn package<R: Read>(
    meta: SaveMetadata<'_>,
    files: impl IntoIterator<Item = (String, u64)>,
    mut open: impl FnMut(&str) -> io::Result<R>,
    mut spool: impl FnMut(&str, &[u8]) -> io::Result<()>,
) -> io::Result<Option<Package>> {
    let mut files: Vec<_> = files.into_iter().take(MAX_FILES + 1).collect();
    if files.is_empty() { return Ok(None); }
    let mut total = 0u64;
    let mut names = BTreeSet::new();
    if files.len() > MAX_FILES { return Err(invalid("too many save files")); }
    for (name, size) in &files {
        total = total.checked_add(*size).ok_or_else(|| invalid("save folder too large"))?;
        if *size > MAX_FILE || total > MAX_TOTAL { return Err(invalid("save folder too large")); }
        if safe_relative(name).is_none_or(|parts| parts.join("/") != *name) {
            return Err(invalid("invalid save file path"));
        }
        if !names.insert(name.to_lowercase()) { return Err(invalid("duplicate save file path")); }
    }
    let build = meta.build_version.as_bytes();
    if build.len() != 19 || build.iter().enumerate().any(|(i, n)| match i {
        4 | 7 | 13 | 16 => *n != b'.',
        10 => *n != b'-',
        _ => !n.is_ascii_digit(),
    }) {
        return Err(invalid("invalid save manifest name"));
    }
    files.sort_by_cached_key(|(name, _)| name.to_lowercase());

    let mut entries = Vec::with_capacity(files.len());
    let mut chunks = Vec::new();
    let mut paths = Vec::new();
    let mut payload = vec![0u8; WINDOW];
    let mut filled = 0usize;
    let mut guid = None;
    for (name, size) in files {
        let mut reader = open(&name)?;
        let mut remaining = size;
        let mut sha = Sha1::new();
        let mut parts = Vec::new();
        while remaining != 0 {
            let current = match guid {
                Some(guid) => guid,
                None => {
                    let fresh = new_guid()?;
                    guid = Some(fresh);
                    fresh
                }
            };
            let count = remaining.min((WINDOW - filled) as u64) as usize;
            let block = &mut payload[filled..filled + count];
            reader.read_exact(block)?;
            sha.update(block);
            parts.push(ChunkPart { guid: current, offset: filled as u32, size: count as u32 });
            filled += count;
            remaining -= count as u64;
            if filled == WINDOW {
                push_chunk(current, &payload, &mut chunks, &mut paths, &mut spool)?;
                filled = 0;
                guid = None;
            }
        }
        // Refuse to publish an incomplete snapshot if the game wrote a longer file meanwhile.
        if reader.read(&mut [0u8])? != 0 { return Err(invalid("save file changed during packaging")); }
        entries.push(FileEntry {
            name, symlink: String::new(), sha: sha.finalize().into(), flags: 0,
            install_tags: Vec::new(), parts,
        });
    }
    if let Some(guid) = guid {
        payload[filled..].fill(0);
        push_chunk(guid, &payload, &mut chunks, &mut paths, &mut spool)?;
    }
    Ok(Some(Package {
        manifest_path: format!("manifests/{}.manifest", meta.build_version),
        manifest: encode_manifest(&meta, &chunks, &entries)?,
        chunk_paths: paths,
    }))
}

fn new_guid() -> io::Result<Guid> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    bytes[6] = (bytes[6] & 15) | 0x40;
    bytes[8] = (bytes[8] & 63) | 0x80;
    Ok(std::array::from_fn(|i| u32::from_be_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap())))
}

fn push_chunk(
    guid: Guid,
    data: &[u8],
    chunks: &mut Vec<ChunkInfo>,
    paths: &mut Vec<String>,
    spool: &mut impl FnMut(&str, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let (info, bytes) = encode_chunk(guid, data)?;
    let path = info.path(FEATURE_LEVEL);
    spool(&path, &bytes)?;
    chunks.push(info);
    paths.push(path);
    Ok(())
}

fn guid_group(guid: &Guid) -> u8 {
    // Reflected CRC-32 (same as zlib) of DWORDs in their serialized endianness.
    let mut crc = !0u32;
    for byte in guid.iter().flat_map(|word| word.to_le_bytes()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let polynomial = if crc & 1 != 0 { 0xEDB8_8320 } else { 0 };
            crc = (crc >> 1) ^ polynomial;
        }
    }
    ((!crc) % 100) as u8
}

fn encode_chunk(guid: Guid, data: &[u8]) -> io::Result<(ChunkInfo, Vec<u8>)> {
    if data.len() != WINDOW { return Err(invalid("invalid Epic chunk window")); }
    let body = zlib(data)?;
    let hash = rolling_hash(data);
    let sha: [u8; 20] = Sha1::digest(data).into();
    let mut bytes = Vec::with_capacity(CHUNK_HEADER as usize + body.len());
    u32le(&mut bytes, CHUNK_MAGIC);
    u32le(&mut bytes, 3);
    u32le(&mut bytes, CHUNK_HEADER);
    len32(&mut bytes, body.len())?;
    write_guid(&mut bytes, &guid);
    bytes.extend(hash.to_le_bytes());
    bytes.push(1); // zlib
    bytes.extend(sha);
    bytes.push(3); // rolling hash and SHA-1
    u32le(&mut bytes, WINDOW as u32);
    bytes.extend(body);
    Ok((ChunkInfo {
        guid, hash, sha, group: guid_group(&guid), window_size: WINDOW as u32,
        file_size: bytes.len() as u64, secret_guid: None,
    }, bytes))
}

fn encode_manifest(meta: &SaveMetadata<'_>, chunks: &[ChunkInfo], files: &[FileEntry]) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    section(&mut body, |out| {
        u32le(out, FEATURE_LEVEL);
        out.push(0); // chunk data rather than whole files
        u32le(out, 0); // app ID
        fstring(out, &format!("{}{}", meta.app, meta.account))?;
        fstring(out, meta.build_version)?;
        fstring(out, "")?; // launch executable
        fstring(out, "")?; // launch command
        u32le(out, 0); // prerequisite ID count
        for _ in 0..3 { fstring(out, "")?; }
        Ok(())
    })?;
    section(&mut body, |out| {
        len32(out, chunks.len())?;
        for chunk in chunks { write_guid(out, &chunk.guid); }
        for chunk in chunks { out.extend(chunk.hash.to_le_bytes()); }
        for chunk in chunks { out.extend(chunk.sha); }
        for chunk in chunks { out.push(chunk.group); }
        for chunk in chunks { u32le(out, chunk.window_size); }
        for chunk in chunks { out.extend((chunk.file_size as i64).to_le_bytes()); }
        Ok(())
    })?;
    section(&mut body, |out| {
        len32(out, files.len())?;
        for file in files { fstring(out, &file.name)?; }
        for file in files { fstring(out, &file.symlink)?; }
        for file in files { out.extend(file.sha); }
        for file in files { out.push(file.flags); }
        for file in files {
            len32(out, file.install_tags.len())?;
            for tag in &file.install_tags { fstring(out, tag)?; }
        }
        for file in files {
            len32(out, file.parts.len())?;
            for part in &file.parts {
                u32le(out, 28);
                write_guid(out, &part.guid);
                u32le(out, part.offset);
                u32le(out, part.size);
            }
        }
        Ok(())
    })?;
    section(&mut body, |out| {
        let mac = meta.cloud_folder_mac.filter(|value| !value.is_empty());
        u32le(out, 1 + u32::from(mac.is_some()));
        fstring(out, "CloudSaveFolder")?;
        if mac.is_some() { fstring(out, "CloudSaveFolder_MAC")?; }
        fstring(out, meta.cloud_folder)?;
        if let Some(mac) = mac { fstring(out, mac)?; }
        Ok(())
    })?;

    let compressed = zlib(&body)?;
    let mut bytes = Vec::with_capacity(MANIFEST_HEADER as usize + compressed.len());
    u32le(&mut bytes, MANIFEST_MAGIC);
    u32le(&mut bytes, MANIFEST_HEADER);
    len32(&mut bytes, body.len())?;
    len32(&mut bytes, compressed.len())?;
    bytes.extend(Sha1::digest(&body));
    bytes.push(1); // zlib
    u32le(&mut bytes, FEATURE_LEVEL);
    bytes.extend(compressed);
    Ok(bytes)
}

fn section(out: &mut Vec<u8>, write: impl FnOnce(&mut Vec<u8>) -> io::Result<()>) -> io::Result<()> {
    let start = out.len();
    u32le(out, 0);
    out.push(0); // section data version
    write(out)?;
    let size = u32::try_from(out.len() - start).map_err(|_| invalid("Epic section too large"))?;
    out[start..start + 4].copy_from_slice(&size.to_le_bytes());
    Ok(())
}

fn fstring(out: &mut Vec<u8>, value: &str) -> io::Result<()> {
    let len = |count: usize| i32::try_from(count + 1).map_err(|_| invalid("Epic string too long"));
    if value.contains('\0') { return Err(invalid("invalid Epic string")); }
    if value.is_empty() {
        u32le(out, 0);
    } else if value.is_ascii() {
        out.extend(len(value.len())?.to_le_bytes());
        out.extend(value.as_bytes());
        out.push(0);
    } else {
        out.extend((-len(value.encode_utf16().count())?).to_le_bytes());
        for unit in value.encode_utf16().chain([0]) { out.extend(unit.to_le_bytes()); }
    }
    Ok(())
}

fn write_guid(out: &mut Vec<u8>, guid: &Guid) {
    for word in guid { u32le(out, *word); }
}

fn u32le(out: &mut Vec<u8>, value: u32) { out.extend(value.to_le_bytes()); }

fn len32(out: &mut Vec<u8>, value: usize) -> io::Result<()> {
    u32le(out, u32::try_from(value).map_err(|_| invalid("Epic field too large"))?);
    Ok(())
}

fn zlib(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes)?;
    encoder.finish()
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epic_manifest::{decode_chunk, parse, Error, Secrets};
    use std::collections::BTreeMap;

    fn metadata() -> SaveMetadata<'static> {
        SaveMetadata {
            app: "Application", account: "account", build_version: "2026.12.09-13.35.01",
            cloud_folder: "{UserSavedGames}/Example", cloud_folder_mac: Some("Mac/Example"),
        }
    }

    #[test]
    fn saves_roundtrip_with_mixed_files_and_partial_chunk() {
        let inputs = BTreeMap::from([
            ("big/save.dat", (0..WINDOW + 3).map(|i| (i % 251) as u8).collect::<Vec<_>>()),
            ("empty.sav", vec![]),
            ("été 🪐.sav", vec![90, 91]),
            ("Aa.sav", vec![1, 2, 3]),
        ]);
        let mut spooled = BTreeMap::new();
        let package = package(
            metadata(), inputs.iter().map(|(name, data)| (name.to_string(), data.len() as u64)),
            |name| Ok(&inputs[name][..]),
            |path, bytes| { spooled.insert(path.to_string(), bytes.to_vec()); Ok(()) },
        ).unwrap().unwrap();
        assert_eq!(package.manifest_path, "manifests/2026.12.09-13.35.01.manifest");

        let manifest = parse(&package.manifest, None, &Secrets::new()).unwrap();
        assert_eq!(manifest.feature_level, FEATURE_LEVEL);
        assert_eq!(manifest.app_name, "Applicationaccount");
        assert_eq!(manifest.build_version, metadata().build_version);
        assert_eq!(manifest.custom_fields["CloudSaveFolder"], metadata().cloud_folder);
        assert_eq!(manifest.custom_fields["CloudSaveFolder_MAC"], metadata().cloud_folder_mac.unwrap());
        assert_eq!(manifest.chunks.len(), 2);
        assert_eq!(manifest.files.len(), 4);
        assert_eq!(manifest.files[0].name, "Aa.sav");
        assert_eq!(manifest.files[1].parts.len(), 2);
        assert_eq!(manifest.files[1].parts[0].offset, 3);
        assert_eq!(manifest.files[2].name, "empty.sav");
        assert!(manifest.files[2].parts.is_empty());

        let mut windows = BTreeMap::new();
        for (index, chunk) in manifest.chunks.iter().enumerate() {
            let path = &package.chunk_paths[index];
            assert_eq!(path, &chunk.path(FEATURE_LEVEL));
            let raw = &spooled[path];
            assert_eq!(chunk.file_size, raw.len() as u64);
            assert_eq!(chunk.window_size, WINDOW as u32);
            let bytes = decode_chunk(raw, chunk, &Secrets::new()).unwrap();
            assert_eq!(bytes.len(), WINDOW);
            assert_eq!(chunk.hash, rolling_hash(&bytes));
            windows.insert(chunk.guid, bytes);
        }
        assert_eq!(&windows[&manifest.chunks[1].guid][..8], &[146, 147, 148, 149, 150, 151, 90, 91]);
        assert!(windows[&manifest.chunks[1].guid][8..].iter().all(|byte| *byte == 0));
        for file in manifest.files {
            let mut out = Vec::new();
            for part in file.parts {
                let offset = part.offset as usize;
                out.extend_from_slice(&windows[&part.guid][offset..offset + part.size as usize]);
            }
            assert_eq!(out, inputs[file.name.as_str()], "{}", file.name);
            assert_eq!(file.sha, <[u8; 20]>::from(Sha1::digest(&out)));
        }
    }

    #[test]
    fn chunk_layout_matches_independent_crc_and_rolling_values() {
        let guid = [0x1234_5678, 0x7654_4321, 0x10AA_22FE, 0x4142_4344];
        let mut payload = vec![0; WINDOW];
        payload[..3].copy_from_slice(&[1, 2, 3]);
        let (info, raw) = encode_chunk(guid, &payload).unwrap();
        assert_eq!(guid_group(&guid), 76);
        assert_eq!(info.hash, 0xAC43_6497_DEBF_7847);
        assert_eq!(info.path(FEATURE_LEVEL), "ChunksV4/76/AC436497DEBF7847_123456787654432110AA22FE41424344.chunk");
        assert_eq!(&raw[0..12], &[0xA2, 0x3A, 0xFE, 0xB1, 3, 0, 0, 0, 66, 0, 0, 0]);
        assert_eq!(&raw[16..20], &[0x78, 0x56, 0x34, 0x12]);
        assert_eq!(raw[40], 1);
        assert_eq!(raw[61], 3);
        assert_eq!(decode_chunk(&raw, &info, &Secrets::new()).unwrap(), payload);
    }

    #[test]
    fn empty_file_is_preserved_and_manifest_hash_is_verified() {
        let output = package(metadata(), [("empty.sav".into(), 0)], |_| Ok(&b""[..]), |_, _| unreachable!())
            .unwrap().unwrap();
        assert!(output.chunk_paths.is_empty());
        let manifest = parse(&output.manifest, None, &Secrets::new()).unwrap();
        assert_eq!(manifest.files[0].sha, <[u8; 20]>::from(Sha1::digest([])));
        assert!(manifest.files[0].parts.is_empty());
        let mut raw = output.manifest;
        raw[16] ^= 1;
        assert_eq!(parse(&raw, None, &Secrets::new()), Err(Error::Hash));
    }

    #[test]
    fn packaging_rejects_bad_names_and_files_that_changed_size() {
        let run = |items: &[(&str, u64)]| package(
            metadata(), items.iter().map(|(path, len)| (path.to_string(), *len)),
            |_| Ok(&b"abc"[..]), |_, _| Ok(()),
        );
        assert!(run(&[]).unwrap().is_none());
        assert!(run(&[("../outside", 3)]).is_err());
        assert!(run(&[("a", 3), ("A", 3)]).is_err());
        assert!(run(&[("a", 0)]).is_err());
        assert!(run(&[("a", 4)]).is_err());
    }
}

