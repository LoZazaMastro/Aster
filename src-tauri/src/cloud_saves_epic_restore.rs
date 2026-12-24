//! Download and verify an Epic save bundle before replacing any local files.
//! Calling commit requires a completed backup.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha1::{Digest, Sha1};

use crate::epic_manifest::{self, ChunkInfo, FileEntry, Guid, Manifest, Secrets};
use super::folders::{relative, safe_target, Filters};
use super::transport::{Error as TransportError, Listing, Object, Transport};

const HEADER: usize = 41;
const MAX_MANIFEST: usize = 8 << 20;
const MAX_WINDOW: u32 = 1 << 20;
const MAX_CHUNK: u64 = (1 << 20) + (128 << 10);
const MAX_CACHE: u64 = 512 << 20;
const MAX_FILE: u64 = 256 << 20;
const MAX_TOTAL: u64 = 500 << 20;
const MAX_FILES: usize = 20_000;
const MAX_CHUNKS: usize = 1024;
const COPY_BUFFER: usize = 64 << 10;

#[derive(Debug)]
pub(super) enum RestoreError {
    Transport(TransportError),
    Io(io::Error),
    Invalid(&'static str),
    /// Keep the external backup and any adjacent rollback files for recovery.
    RecoveryRequired(io::Error),
}

impl From<TransportError> for RestoreError {
    fn from(error: TransportError) -> Self { Self::Transport(error) }
}

impl From<io::Error> for RestoreError {
    fn from(error: io::Error) -> Self { Self::Io(error) }
}

type Result<T> = std::result::Result<T, RestoreError>;

pub(super) struct Staged {
    root: PathBuf,
    files: Vec<StagedFile>,
}

impl Drop for Staged {
    fn drop(&mut self) {
        // Only a private directory successfully created by this invocation is owned.
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct StagedFile {
    relative: PathBuf,
    sha: [u8; 20],
    size: u64,
}

struct PlannedFile<'a> {
    relative: PathBuf,
    entry: &'a FileEntry,
    size: u64,
}

struct Plan<'a> {
    files: Vec<PlannedFile<'a>>,
    chunks: BTreeMap<Guid, &'a ChunkInfo>,
}

impl Staged {
    /// Where the verified files are, with their paths inside the save folder.
    pub(super) fn files_root(&self) -> PathBuf { self.root.join("files") }
}

/// How many files a verified save bundle holds for this game, and their size.
pub(super) fn contents(manifest: &[u8], filters: &Filters) -> Result<(usize, u64)> {
    let manifest = checked_manifest(manifest)?;
    let plan = plan(&manifest, |name| filters.allows(name))?;
    Ok((plan.files.len(), plan.files.iter().map(|file| file.size).sum()))
}

pub(super) async fn read_manifest(http: &Transport, object: &Object) -> Result<Vec<u8>> {
    read_object(http, object, MAX_MANIFEST + HEADER).await
}

/// Stage the verified snapshot into a unique private directory under Aster's cache.
pub(super) async fn stage(
    http: &Transport, listing: &Listing, manifest: &[u8], filters: &Filters, spool: &Path,
) -> Result<Staged> {
    let manifest = checked_manifest(manifest)?;
    // The transport already binds the key and URLs to the account/app. Legendary's
    // writer uses app+account as app_name, but that is not proven for other clients.
    let plan = plan(&manifest, |name| filters.allows(name))?;

    if !spool.is_absolute() { return Err(RestoreError::Invalid("invalid Epic staging path")); }
    safe_target(spool)?;
    fs::create_dir(spool)?;
    let mut staged = Staged { root: spool.to_owned(), files: Vec::new() };
    fs::create_dir(spool.join("chunks"))?;
    fs::create_dir(spool.join("files"))?;

    for (guid, chunk) in &plan.chunks {
        let key = chunk.path(manifest.feature_level);
        let object = listing.object(&key).ok_or(TransportError::Incomplete)?;
        if object.size.is_some_and(|size| size != chunk.file_size) {
            return Err(RestoreError::Invalid("inconsistent Epic chunk size"));
        }
        let raw = read_object(http, object, chunk.file_size as usize).await?;
        let decoded = verified_chunk(&raw, chunk)?;
        tokio::fs::write(chunk_cache(spool, guid), decoded).await?;
    }

    let plan: Vec<_> = plan.files.into_iter().map(|file| (file.relative, file.entry.clone(), file.size)).collect();
    tokio::task::spawn_blocking(move || {
        for (relative, entry, size) in plan {
            assemble(&staged.root, &relative, &entry, size)?;
            staged.files.push(StagedFile { relative, sha: entry.sha, size });
        }
        Ok(staged)
    }).await.map_err(|_| RestoreError::Invalid("Epic save staging interrupted"))?
}

async fn read_object(http: &Transport, object: &Object, cap: usize) -> Result<Vec<u8>> {
    if object.locked || object.size.is_some_and(|size| size == 0 || size > cap as u64) {
        return Err(TransportError::Incomplete.into());
    }
    let link = object.read.as_ref().ok_or(TransportError::Incomplete)?;
    let raw = http.read(link, cap).await?;
    if raw.is_empty() || object.size.is_some_and(|size| size != raw.len() as u64) {
        return Err(TransportError::Incomplete.into());
    }
    Ok(raw)
}

fn checked_manifest(raw: &[u8]) -> Result<Manifest> {
    let invalid = RestoreError::Invalid;
    if raw.len() < HEADER || raw.len() > MAX_MANIFEST + HEADER
        || word(raw, 0) != Some(0x44BE_C00C) || word(raw, 4) != Some(HEADER as u32)
        || !word(raw, 37).is_some_and(|n| (15..=21).contains(&n))
        || !matches!(raw[36], 0 | 1)
    {
        return Err(invalid("unsupported Epic save manifest"));
    }
    let clear_size = word(raw, 8).unwrap_or_default() as usize;
    let packed_size = word(raw, 12).unwrap_or_default() as usize;
    let packed = &raw[HEADER..];
    if clear_size == 0 || clear_size > MAX_MANIFEST || packed.len() != packed_size {
        return Err(invalid("invalid Epic manifest length"));
    }
    // Preflight the two parser section counts. A dishonest count could otherwise
    // force a large reservation before the parser discovers a truncated body.
    let mut inflated = Vec::new();
    let clear = if raw[36] == 1 {
        flate2::read::ZlibDecoder::new(packed).take(clear_size as u64 + 1).read_to_end(&mut inflated)?;
        inflated.as_slice()
    } else {
        packed
    };
    if clear.len() != clear_size || Sha1::digest(clear).as_slice() != &raw[16..36] {
        return Err(invalid("Epic manifest hash or length mismatch"));
    }
    let meta = word(clear, 0).filter(|n| *n >= 15).ok_or(invalid("invalid Epic manifest metadata"))? as usize;
    let chunk_size = word(clear, meta).filter(|n| *n >= 9).ok_or(invalid("invalid Epic chunk table"))? as usize;
    let chunk_count = word(clear, meta + 5).ok_or(invalid("missing Epic chunk count"))? as usize;
    let file_offset = meta.checked_add(chunk_size).ok_or(invalid("invalid Epic file table position"))?;
    let file_count = word(clear, file_offset + 5).ok_or(invalid("missing Epic file count"))? as usize;
    if chunk_count > MAX_CHUNKS || file_count > MAX_FILES {
        return Err(invalid("Epic save manifest lists too many objects"));
    }
    let manifest = epic_manifest::parse(raw, None, &Secrets::new()).map_err(|_| invalid("invalid Epic save manifest"))?;
    if !matches!(manifest.feature_level, 15..=21) || Some(manifest.feature_level) != word(raw, 37) {
        return Err(invalid("inconsistent Epic save feature level"));
    }
    Ok(manifest)
}

fn word(raw: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(raw.get(offset..offset.checked_add(4)?)?.try_into().ok()?))
}

fn plan(manifest: &Manifest, allows: impl Fn(&str) -> bool) -> Result<Plan<'_>> {
    let mut chunk_table = BTreeMap::new();
    for chunk in &manifest.chunks {
        if chunk.window_size == 0 || chunk.window_size > MAX_WINDOW || chunk.sha == [0; 20]
            || chunk.file_size < 62 || chunk.file_size > MAX_CHUNK || chunk.group > 99
            || chunk.secret_guid.is_some() || chunk_table.insert(chunk.guid, chunk).is_some()
        {
            return Err(RestoreError::Invalid("invalid or duplicate Epic chunk"));
        }
    }
    let mut paths = BTreeSet::new();
    let mut total = 0u64;
    let mut files = Vec::new();
    let mut chunks = BTreeMap::new();
    for file in &manifest.files {
        let name = file.name.replace('\\', "/");
        let relative = relative(&name).filter(|path| name.len() <= 1024
            && path.to_str().is_some_and(|path| path.replace('\\', "/") == name))
            .ok_or(RestoreError::Invalid("unsafe Epic save path"))?;
        if !file.symlink.is_empty() { return Err(RestoreError::Invalid("linked Epic save file")); }
        if !allows(&name) { continue; }
        if !paths.insert(name.to_uppercase()) {
            return Err(RestoreError::Invalid("duplicate Epic save path"));
        }
        let mut size = 0u64;
        for part in &file.parts {
            let chunk = *chunk_table.get(&part.guid).ok_or(RestoreError::Invalid("missing Epic save chunk"))?;
            if part.size == 0 || part.offset.checked_add(part.size).is_none_or(|end| end > chunk.window_size) {
                return Err(RestoreError::Invalid("invalid Epic chunk range"));
            }
            size += u64::from(part.size);
            if size > MAX_FILE { return Err(RestoreError::Invalid("Epic save file too large")); }
            chunks.insert(part.guid, chunk);
        }
        total += size;
        if total > MAX_TOTAL { return Err(RestoreError::Invalid("Epic save set too large")); }
        files.push(PlannedFile { relative, entry: file, size });
    }
    if paths.iter().any(|name| name.match_indices('/').any(|(i, _)| paths.contains(&name[..i]))) {
        return Err(RestoreError::Invalid("Epic save path is both file and directory"));
    }
    let cached: u64 = chunks.values().map(|chunk| u64::from(chunk.window_size)).sum();
    if cached > MAX_CACHE { return Err(RestoreError::Invalid("Epic save chunk cache too large")); }
    if files.is_empty() { return Err(RestoreError::Invalid("no eligible files in Epic save manifest")); }
    Ok(Plan { files, chunks })
}

fn verified_chunk(raw: &[u8], expected: &ChunkInfo) -> Result<Vec<u8>> {
    if raw.len() as u64 != expected.file_size || raw.len() < 62 || raw[40] > 1
        || !matches!(word(raw, 4), Some(2 | 3))
        || word(raw, 8).and_then(|header| header.checked_add(word(raw, 12)?)) != Some(raw.len() as u32)
        || !matches!(raw[61], 1 | 2 | 3)
        || (raw[61] & 1 != 0 && raw[32..40] != expected.hash.to_le_bytes())
        || (word(raw, 4) == Some(3) && word(raw, 62) != Some(expected.window_size))
    {
        return Err(RestoreError::Invalid("invalid Epic cloud chunk header"));
    }
    let decoded = epic_manifest::decode_chunk(raw, expected, &Secrets::new())
        .map_err(|_| RestoreError::Invalid("Epic cloud chunk failed verification"))?;
    if decoded.len() != expected.window_size as usize || expected.sha == [0; 20]
        || (raw[61] & 1 != 0 && epic_manifest::rolling_hash(&decoded) != expected.hash)
    {
        return Err(RestoreError::Invalid("Epic cloud chunk hash or length mismatch"));
    }
    Ok(decoded)
}

fn chunk_cache(root: &Path, guid: &Guid) -> PathBuf {
    root.join("chunks").join(epic_manifest::guid_hex(guid))
}

fn assemble(root: &Path, relative: &Path, entry: &FileEntry, expected_size: u64) -> Result<()> {
    let path = root.join("files").join(relative);
    if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let mut digest = Sha1::new();
    let mut written = 0;
    let mut buffer = vec![0u8; COPY_BUFFER];
    for part in &entry.parts {
        let mut chunk = File::open(chunk_cache(root, &part.guid))?;
        chunk.seek(SeekFrom::Start(u64::from(part.offset)))?;
        let mut remaining = part.size as usize;
        while remaining != 0 {
            let count = buffer.len().min(remaining);
            let bytes = &mut buffer[..count];
            chunk.read_exact(bytes)?;
            file.write_all(bytes)?;
            digest.update(bytes);
            written += count as u64;
            remaining -= count;
        }
    }
    if written != expected_size || <[u8; 20]>::from(digest.finalize()) != entry.sha {
        return Err(RestoreError::Invalid("Epic save file failed verification"));
    }
    file.sync_all()?;
    Ok(())
}

/// Call only after a successful external backup and a fresh check that the
/// active local save set and the selected cloud manifest did not change.
pub(super) fn commit(staged: &Staged, destination: &Path) -> Result<()> {
    commit_with(staged, destination, |from, into| fs::rename(from, into))
}

fn commit_with(
    staged: &Staged, destination: &Path, mut replace: impl FnMut(&Path, &Path) -> io::Result<()>,
) -> Result<()> {
    if !destination.is_absolute() { return Err(RestoreError::Invalid("invalid Epic save destination")); }
    safe_target(destination)?;
    let mut prepared = Vec::with_capacity(staged.files.len());
    // Preflight every target before creating any replacement.
    for file in &staged.files { check_commit_target(&destination.join(&file.relative))?; }
    for file in &staged.files {
        let target = destination.join(&file.relative);
        let parent = target.parent().ok_or(RestoreError::Invalid("missing Epic save parent"))?;
        check_commit_target(&target)?;
        fs::create_dir_all(parent)?;
        check_commit_target(&target)?;
        let incoming = adjacent_copy(&staged.root.join("files").join(&file.relative), parent)?;
        if digest_file(incoming.path(), file.size)? != file.sha {
            return Err(RestoreError::Invalid("staged Epic save changed"));
        }
        let rollback = if target.is_file() { Some(adjacent_copy(&target, parent)?) } else { None };
        prepared.push(Replacement { target, incoming, rollback, sha: file.sha, size: file.size });
    }

    for index in 0..prepared.len() {
        let replacement = &mut prepared[index];
        let installed = check_commit_target(&replacement.target)
            .and_then(|_| replace(replacement.incoming.path(), &replacement.target));
        if let Err(error) = installed {
            let mut failed_recovery = false;
            for entry in prepared[..index].iter_mut().rev() {
                if entry.rollback().is_err() {
                    if let Some(mut original) = entry.original() { original.disarm(); }
                    failed_recovery = true;
                }
            }
            return Err(if failed_recovery { RestoreError::RecoveryRequired(error) } else { RestoreError::Io(error) });
        }
        replacement.incoming.disarm();
    }
    Ok(())
}

fn check_commit_target(path: &Path) -> io::Result<()> {
    safe_target(path)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => Err(io::Error::other("Epic save target is not a regular file")),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

struct ScratchFile(Option<PathBuf>);

impl ScratchFile {
    fn path(&self) -> &Path { self.0.as_deref().expect("temporary path is live") }
    fn disarm(&mut self) { self.0 = None; }
}

impl Drop for ScratchFile {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() { let _ = fs::remove_file(path); }
    }
}

struct Replacement {
    target: PathBuf,
    incoming: ScratchFile,
    rollback: Option<ScratchFile>,
    sha: [u8; 20],
    size: u64,
}

impl Replacement {
    fn original(&mut self) -> Option<ScratchFile> { self.rollback.take() }

    fn rollback(&mut self) -> io::Result<()> {
        check_commit_target(&self.target)?;
        // Avoid erasing a concurrent writer's replacement during recovery.
        if digest_file(&self.target, self.size)? != self.sha {
            return Err(io::Error::other("Epic save changed during rollback"));
        }
        if let Some(original) = &mut self.rollback {
            fs::rename(original.path(), &self.target)?;
            original.disarm();
        } else {
            fs::remove_file(&self.target)?;
        }
        Ok(())
    }
}

fn adjacent_copy(from: &Path, parent: &Path) -> io::Result<ScratchFile> {
    let mut bytes = [0u8; 12];
    getrandom::getrandom(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    let nonce: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let path = parent.join(format!(".aster-save-{nonce}.partial"));
    let mut copy = OpenOptions::new().write(true).create_new(true).open(&path)?;
    let scratch = ScratchFile(Some(path));
    if io::copy(&mut File::open(from)?.take(MAX_FILE + 1), &mut copy)? > MAX_FILE {
        return Err(io::Error::other("Epic save file too large"));
    }
    copy.sync_all()?;
    Ok(scratch)
}

fn digest_file(path: &Path, expected_size: u64) -> io::Result<[u8; 20]> {
    let mut file = File::open(path)?;
    let mut remaining = expected_size;
    let mut digest = Sha1::new();
    let mut buffer = vec![0u8; COPY_BUFFER];
    while remaining != 0 {
        let count = remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..count])?;
        digest.update(&buffer[..count]);
        remaining -= count as u64;
    }
    if file.read(&mut [0u8; 1])? != 0 { return Err(io::Error::other("Epic save file length changed")); }
    Ok(digest.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epic_manifest::writer::{package, SaveMetadata};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp() -> Staged {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "aster-epic-restore-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("chunks")).unwrap();
        fs::create_dir(root.join("files")).unwrap();
        Staged { root, files: Vec::new() }
    }

    fn fixture() -> (Vec<u8>, BTreeMap<String, Vec<u8>>) {
        let inputs = BTreeMap::from([("Slots/save.sav", &b"healthy save"[..]), ("ignored.tmp", &b"skip"[..])]);
        let mut spooled = BTreeMap::new();
        let result = package(
            SaveMetadata { app: "game", account: "account", build_version: "2026.12.09-13.35.01",
                cloud_folder: "{UserSavedGames}/Example", cloud_folder_mac: None },
            inputs.iter().map(|(name, data)| (name.to_string(), data.len() as u64)),
            |name| Ok(inputs[name]),
            |path, bytes| { spooled.insert(path.to_string(), bytes.to_vec()); Ok(()) },
        ).unwrap().unwrap();
        (result.manifest, spooled)
    }

    #[test]
    fn reconstructs_writer_output_and_uses_verified_ranges() {
        let (raw, spooled) = fixture();
        let manifest = checked_manifest(&raw).unwrap();
        let plan = plan(&manifest, |name| name.ends_with(".sav")).unwrap();
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.chunks.len(), 1);
        let staged = temp();
        for (guid, chunk) in plan.chunks {
            let raw = &spooled[&chunk.path(manifest.feature_level)];
            let decoded = verified_chunk(raw, chunk).unwrap();
            fs::write(chunk_cache(&staged.root, &guid), decoded).unwrap();
        }
        let file = &plan.files[0];
        assemble(&staged.root, &file.relative, file.entry, file.size).unwrap();
        assert_eq!(fs::read(staged.root.join("files").join(&file.relative)).unwrap(), b"healthy save");
        let mut damaged = file.entry.clone();
        damaged.sha[0] ^= 1;
        assert!(assemble(&staged.root, Path::new("damaged.sav"), &damaged, file.size).is_err());
    }

    #[test]
    fn verifies_sha_only_chunks_without_requiring_rolling_hash() {
        let (raw, chunks) = fixture();
        let manifest = checked_manifest(&raw).unwrap();
        let expected = &manifest.chunks[0];
        let original = &chunks[&expected.path(manifest.feature_level)];
        let decoded = verified_chunk(original, expected).unwrap();
        let mut sha_only = original.clone();
        sha_only[61] = 2;
        sha_only[32..40].fill(0);
        assert_eq!(verified_chunk(&sha_only, expected).unwrap(), decoded);
        sha_only[61] = 3;
        assert!(verified_chunk(&sha_only, expected).is_err());
        sha_only[61] = 2;
        sha_only[41] ^= 1;
        assert!(verified_chunk(&sha_only, expected).is_err());
    }

    #[test]
    fn rejects_manifest_hash_tampering_and_inflation_claim_before_parser() {
        let (mut raw, _) = fixture();
        raw[16] ^= 1;
        assert!(checked_manifest(&raw).is_err());
        raw[16] ^= 1;
        raw[8..12].copy_from_slice(&((MAX_MANIFEST + 1) as u32).to_le_bytes());
        assert!(checked_manifest(&raw).is_err());
    }

    #[test]
    fn rejects_conflicting_names_and_out_of_window_ranges() {
        let (raw, _) = fixture();
        let mut manifest = checked_manifest(&raw).unwrap();
        manifest.files[0].name = "SLOT.SAV".into();
        manifest.files[1].name = "slot.sav".into();
        assert!(plan(&manifest, |_| true).is_err());
        manifest.files[1].name = "Slot.sav/level".into();
        assert!(plan(&manifest, |_| true).is_err());
        manifest.files[1].name = "../outside".into();
        assert!(plan(&manifest, |_| true).is_err());
        manifest.files[1].name = "regular.sav".into();
        manifest.files[1].parts[0].offset = MAX_WINDOW;
        assert!(plan(&manifest, |_| true).is_err());
    }

    fn stage_local(staged: &mut Staged, name: &str, data: &[u8]) {
        fs::write(staged.root.join("files").join(name), data).unwrap();
        staged.files.push(StagedFile {
            relative: name.into(), sha: Sha1::digest(data).into(), size: data.len() as u64,
        });
    }

    #[test]
    fn commit_replaces_target_and_leaves_unlisted_files() {
        let mut staged = temp();
        let destination = staged.root.join("destination");
        fs::create_dir(&destination).unwrap();
        fs::write(destination.join("save.sav"), b"old save").unwrap();
        fs::write(destination.join("other.sav"), b"other save").unwrap();
        stage_local(&mut staged, "save.sav", b"new save");
        commit(&staged, &destination).unwrap();
        assert_eq!(fs::read(destination.join("save.sav")).unwrap(), b"new save");
        assert_eq!(fs::read(destination.join("other.sav")).unwrap(), b"other save");
        assert_eq!(fs::read_dir(&destination).unwrap().count(), 2);
    }

    #[test]
    fn a_commit_failure_rolls_back_replaced_and_new_files() {
        let mut staged = temp();
        let destination = staged.root.join("destination");
        fs::create_dir(&destination).unwrap();
        fs::write(destination.join("existing.sav"), b"old save").unwrap();
        stage_local(&mut staged, "existing.sav", b"new save");
        stage_local(&mut staged, "new.sav", b"new file");
        stage_local(&mut staged, "last.sav", b"new last");
        let result = commit_with(&staged, &destination, |from, into| {
            if into.ends_with("last.sav") {
                Err(io::Error::other("simulated commit failure"))
            } else {
                fs::rename(from, into)
            }
        });
        assert!(matches!(result, Err(RestoreError::Io(_))));
        assert_eq!(fs::read(destination.join("existing.sav")).unwrap(), b"old save");
        assert_eq!(fs::read_dir(&destination).unwrap().count(), 1);
    }
}

