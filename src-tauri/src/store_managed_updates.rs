//! Same-volume, copy-on-commit updates for games installed by Aster.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufReader, Read, Write};
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const INVENTORY: &str = ".aster-install-files.json";
const CHANGED: &str = "The available update changed. Check for updates again.";
const LOCAL_FILES: &str = "This update would replace a file changed on this PC. Aster kept your installation.";
const RUNNING: &str = "Close the game before updating it";
const WRITE: Failure = Failure::fixed(Code::StoreUpdateWriteFailed, "Aster couldn't prepare this game update");
type Inventory = BTreeMap<String, String>;

#[path = "store_file_check.rs"]
mod file_check;
pub(crate) use file_check::{can_check_files, start_file_check};

#[derive(serde::Serialize)]
pub(crate) struct AvailableUpdate {
    id: String,
    version: String,
}

// The current generation is named only by the registry. A failed transfer cannot change
// which executable, install directory, or game metadata the library resolves.
pub(super) fn registered_path(base: &Path, game: &Game, row: &Value) -> Option<PathBuf> {
    let store_dir = base.join(&game.source);
    let Some(value) = row.get("managed_generation") else { return Some(desired(base, game)) };
    if provider(game)? == Store::Amazon { return None; }
    let generation = value.as_str()?;
    if generation.len() != 40 || !generation.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    let versions = store_dir.join(".aster-versions");
    let game_versions = versions.join(&game.source_id);
    if ![base, &store_dir, &versions, &game_versions].iter().all(|p| ordinary(p) && p.is_dir()) {
        return None;
    }
    Some(game_versions.join(generation))
}

fn ensure_folder(path: &Path) -> Result<(), String> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && ordinary(path) && path.is_dir() => Ok(()),
        Err(_) => Err(WRITE.into()),
    }
}

struct Staging {
    dir: PathBuf,
    id: String,
    committed: bool,
}

impl Staging {
    fn new(game: &Game, root: &Path) -> Result<(Self, String), String> {
        let store = root.join(&game.source);
        if !ordinary(root) || !ordinary(&store) { return Err(BAD.into()); }
        let versions = store.join(".aster-versions");
        ensure_folder(&versions)?;
        let game_versions = versions.join(&game.source_id);
        ensure_folder(&game_versions)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| WRITE)?.as_nanos();
        let generation = format!("{:08x}{:032x}", std::process::id(), now);
        let dir = game_versions.join(&generation);
        fs::create_dir(&dir).map_err(|_| WRITE)?;
        let stage = Self { dir, id: game.id.clone(), committed: false };
        if let Err(error) = fs::write(stage.dir.join(PREFIX), &stage.id) {
            let _ = fs::remove_dir(&stage.dir);
            return Err(error.kind().to_string());
        }
        Ok((stage, generation))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.committed && owns_tree(&self.dir, &self.id) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

pub(super) fn owns_tree(dir: &Path, id: &str) -> bool {
    ordinary(dir) && safe_tree(dir) && fs::read_to_string(dir.join(PREFIX)).ok().as_deref() == Some(id)
}

/// Lists the files of a finished download in its journal again, from the inventory taken of
/// them, so a later try checks each one against the store's manifest instead of fetching it.
pub(super) fn journal_from_inventory(dir: &Path) -> Result<(), String> {
    let files = read_inventory(dir).ok_or(BAD)?;
    let journal: String = files.keys().map(|name| format!("{name}\n")).collect();
    fs::write(dir.join(crate::epic_download::JOURNAL), journal).map_err(|_| WRITE.into())
}

fn digest_with<H: Digest>(path: &Path, cancel: &AtomicBool) -> Result<String, Failure>
where sha2::digest::Output<H>: std::fmt::LowerHex {
    let mut file = BufReader::with_capacity(256 * 1024, fs::File::open(path).map_err(|_| WRITE)?);
    let mut hash = H::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
        let read = file.read(&mut buf).map_err(|_| WRITE)?;
        if read == 0 { break; }
        hash.update(&buf[..read]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn relative(dir: &Path, path: &Path) -> Result<(String, String), String> {
    let parts: Vec<_> = path.strip_prefix(dir).map_err(|_| BAD)?.components()
        .map(|component| match component {
            Component::Normal(name) => name.to_str().ok_or(BAD),
            _ => Err(BAD),
        }).collect::<Result<_, _>>()?;
    let name = parts.join("/");
    let key = name.to_lowercase();
    Ok((name, key))
}

/// Await the file reader even on cancellation. Cleanup may remove the staging
/// directory as soon as this function returns.
pub(crate) async fn record_inventory(dir: &Path, files: Vec<String>, cancel: &Arc<AtomicBool>) -> Result<(), Failure> {
    let dir = dir.to_owned();
    let cancel = Arc::clone(cancel);
    tokio::task::spawn_blocking(move || record_inventory_blocking(&dir, &files, &cancel))
        .await.map_err(|_| WRITE)?
}

/// Records only provider manifest paths. A file already present from a game run, mod,
/// or incomplete transfer is never accepted as a provider-owned path just because it exists.
fn record_inventory_blocking(dir: &Path, files: &[String], cancel: &AtomicBool) -> Result<(), Failure> {
    let mut hashes = Inventory::new();
    for file in files {
        if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
        let path = dir.join(file.replace('\\', "/"));
        let (_, key) = relative(dir, &path)?;
        if key == PREFIX || key == INVENTORY || !ordinary(&path) || !path.is_file() {
            return Err(BAD.into());
        }
        if !hashes.contains_key(&key) { hashes.insert(key, digest_with::<Sha256>(&path, cancel)?); }
    }
    if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
    Ok(write_inventory(dir, &hashes)?)
}

fn write_inventory(dir: &Path, hashes: &Inventory) -> Result<(), String> {
    if hashes.is_empty() { return Err(BAD.into()); }
    if dir.join(INVENTORY).try_exists().map_err(|_| WRITE)? {
        return (read_inventory(dir).as_ref() == Some(hashes)).then_some(()).ok_or_else(|| BAD.into());
    }
    put_inventory(dir, hashes)
}

/// Writes the inventory whole, in the place of the one there may be.
fn put_inventory(dir: &Path, hashes: &Inventory) -> Result<(), String> {
    let data = serde_json::to_vec(hashes).map_err(|_| WRITE)?;
    let path = dir.join(INVENTORY);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| WRITE)?.as_nanos();
    let temporary = dir.join(format!("{INVENTORY}.{stamp:x}.new"));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&temporary).map_err(|_| WRITE)?;
    let result = file.write_all(&data).and_then(|_| file.sync_all());
    drop(file);
    if result.and_then(|_| fs::rename(&temporary, &path)).is_err() {
        let _ = fs::remove_file(temporary);
        return Err(WRITE.into());
    }
    Ok(())
}

/// Whether files about to join a stage (path and SHA-1) leave what its inventory lists as it is:
/// a path both have must be the very same file.
pub(crate) async fn fits_beside(dir: &Path, files: BTreeMap<String, String>, cancel: &Arc<AtomicBool>) -> Result<bool, Failure> {
    let (dir, cancel) = (dir.to_owned(), Arc::clone(cancel));
    tokio::task::spawn_blocking(move || {
        let listed = read_inventory(&dir).ok_or(BAD)?;
        for (name, hash) in files.iter().filter(|(name, _)| listed.contains_key(*name)) {
            let path = dir.join(name);
            if !ordinary(&path) || !path.is_file() || !digest_with::<sha1::Sha1>(&path, &cancel)?.eq_ignore_ascii_case(hash) {
                return Ok(false);
            }
        }
        Ok(true)
    }).await.map_err(|_| WRITE)?
}

/// Adds files a DLC brought to the inventory of the stage they were put in.
pub(crate) async fn extend_inventory(dir: &Path, files: Vec<String>, cancel: &Arc<AtomicBool>) -> Result<(), Failure> {
    let (dir, cancel) = (dir.to_owned(), Arc::clone(cancel));
    tokio::task::spawn_blocking(move || {
        let mut listed = read_inventory(&dir).ok_or(BAD)?;
        for file in &files {
            let path = dir.join(file.replace('\\', "/"));
            let (_, key) = relative(&dir, &path)?;
            if key == PREFIX || key == INVENTORY || !ordinary(&path) || !path.is_file() { return Err(BAD.into()); }
            listed.insert(key, digest_with::<Sha256>(&path, &cancel)?);
        }
        Ok(put_inventory(&dir, &listed)?)
    }).await.map_err(|_| WRITE)?
}

pub(crate) fn validate_inventory_paths<'a>(dir: &Path, files: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
    for file in files {
        let parts = crate::epic_manifest::safe_relative(file).ok_or(BAD)?;
        let (_, key) = relative(dir, &dir.join(parts.join("/")))?;
        let root = key.split('/').next().ok_or(BAD)?;
        if matches!(root, PREFIX | INVENTORY | ".aster-resume" | ".aster-chunks") {
            return Err(BAD.into());
        }
    }
    Ok(())
}
fn read_inventory(dir: &Path) -> Option<Inventory> {
    let path = dir.join(INVENTORY);
    if !ordinary(&path) || fs::metadata(&path).ok()?.len() > 128 * 1024 * 1024 { return None; }
    let hashes: Inventory = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let mut normalized = Inventory::new();
    for (name, hash) in hashes {
        let (_, key) = relative(dir, &dir.join(&name)).ok()?;
        if !matches!(hash.len(), 40 | 64) || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || normalized.insert(key, hash).is_some() {
            return None;
        }
    }
    (!normalized.is_empty()).then_some(normalized)
}

/// Inventory is keyed by Windows-insensitive path. Keep unowned files and edits with no
/// conflict. A changed file in the new payload's way must be resolved outside this update.
fn preserve_files(from: &Path, to: &Path, generated_config: Option<&str>, cancel: &AtomicBool) -> Result<bool, Failure> {
    let old_files = read_inventory(from).ok_or(BAD)?;
    let new_files = read_inventory(to).ok_or(BAD)?;
    let mut pending = vec![from.to_owned()];
    let mut seen = HashSet::new();
    let mut replaced_generated = false;
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).map_err(|_| BAD)? {
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            let path = entry.map_err(|_| BAD)?.path();
            if !ordinary(&path) { return Err(BAD.into()); }
            let (name, key) = relative(from, &path)?;
            if !seen.insert(key.clone()) { return Err(BAD.into()); }
            if matches!(key.as_str(), PREFIX | INVENTORY) { continue; }
            if path.is_dir() { pending.push(path); continue; }
            if !path.is_file() { return Err(BAD.into()); }
            if let Some(expected) = old_files.get(&key) {
                let actual = if expected.len() == 40 { digest_with::<sha1::Sha1>(&path, cancel)? }
                    else { digest_with::<Sha256>(&path, cancel)? };
                if actual == *expected { continue; }
            }
            // A file of the game that was changed on this PC and that the new build carries too. It used to
            // stop the update for good, with nothing the player could do from Aster. Now, as Legendary does:
            // where the build did not change that file the player's copy stays; where it did, the new
            // file is the one the game needs, and the player's copy is kept beside it.
            if let Some(new) = new_files.get(&key) {
                let target = to.join(&name);
                if !ordinary(&target) || !target.is_file() { return Err(LOCAL_FILES.into()); }
                if old_files.get(&key) == Some(new) {
                    fs::remove_file(&target).map_err(|_| WRITE)?;
                    fs::copy(&path, &target).map_err(|_| WRITE)?;
                } else {
                    let mut kept = target.into_os_string();
                    kept.push(".before-update");
                    let kept = PathBuf::from(kept);
                    if !kept.try_exists().map_err(|_| WRITE)? { fs::copy(&path, &kept).map_err(|_| WRITE)?; }
                }
                continue;
            }
            let target = to.join(name);
            if let Some(parent) = target.parent() { fs::create_dir_all(parent).map_err(|_| LOCAL_FILES)?; }
            if target.try_exists().map_err(|_| WRITE)? {
                if generated_config != Some(key.as_str()) || !ordinary(&target) || !target.is_file() { return Err(LOCAL_FILES.into()); }
                replaced_generated = true;
                // Never write through a name the stage may share with the installed copy.
                fs::remove_file(&target).map_err(|_| WRITE)?;
            }
            fs::copy(&path, target).map_err(|_| WRITE)?;
        }
    }
    Ok(replaced_generated)
}

fn latest_version(row: &Value, store: Store) -> Option<&str> {
    let key = if store == Store::Gog { "build_id" } else { "version" };
    row.get(key).and_then(Value::as_str).filter(|v| !v.is_empty())
}

fn primary_registry(app: &AppHandle, store: Store) -> Result<(PathBuf, HashMap<String, Value>), String> {
    let path = registries(app, store).into_iter().next().ok_or(BAD)?;
    if !ordinary(&path) || !path.parent().is_some_and(ordinary) { return Err(BAD.into()); }
    let rows = parse_registry(&fs::read(&path).map_err(|_| BAD)?, store).ok_or(BAD)?;
    Ok((path, rows))
}

fn save_update(app: &AppHandle, game: &Game, store: Store, previous: &Value, new: Value,
    generation: &str) -> Result<(), String> {
    let _writer = REGISTRY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (registry, rows) = primary_registry(app, store)?;
    write_updated_row(&registry, rows, &game.source_id, previous, new, generation)
}

fn write_updated_row(registry: &Path, mut rows: HashMap<String, Value>, id: &str, previous: &Value,
    new: Value, generation: &str) -> Result<(), String> {
    if rows.get(id) != Some(previous) { return Err(CHANGED.into()); }
    rows.insert(id.to_owned(), new);
    let data = serde_json::to_vec_pretty(&rows).map_err(|_| WRITE)?;
    let tmp = registry.with_extension(format!("json.{generation}.new"));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&tmp).map_err(|_| WRITE)?;
    let result = file.write_all(&data).and_then(|_| file.sync_all());
    drop(file);
    if result.and_then(|_| fs::rename(&tmp, registry)).is_err() {
        let _ = fs::remove_file(tmp);
        return Err(WRITE.into());
    }
    Ok(())
}

fn update_candidate(app: &AppHandle, game: &Game) -> Option<(Store, PathBuf, Value)> {
    let store = provider(game)?;
    // Amazon and Ubisoft update in place, in store_amazon_updates.rs and store_ubisoft.rs.
    if !game.installed || !game.managed_install || matches!(store, Store::Amazon | Store::Ubisoft) || !signed_in(app, game) { return None; }
    let (_, mut rows) = primary_registry(app, store).ok()?;
    let row = rows.remove(&game.source_id)?;
    latest_version(&row, store)?;
    let (dir, _) = install_info_any(&install_roots(app), game, &row)?;
    Some((store, dir, row))
}

const LEGACY_INLINE_BYTES: u64 = 32 * 1024 * 1024;
const LEGACY_CACHE_ENTRIES: usize = 64;
const LEGACY_RETRY: Duration = Duration::from_secs(900);

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct LegacyFile {
    name: String,
    previous: String,
    expected: Option<String>,
    len: u64,
    modified: SystemTime,
}

fn legacy_metadata(dir: &Path, file: &Path) -> Option<(u64, SystemTime)> {
    if file.ancestors().take_while(|ancestor| *ancestor != dir).any(|ancestor| !ordinary(ancestor)) {
        return None;
    }
    let metadata = fs::metadata(file).ok()?;
    metadata.is_file().then_some((metadata.len(), metadata.modified().ok()?))
}

impl LegacyFile {
    fn is_current(&self, dir: &Path, installed: &Inventory, target: &Inventory) -> bool {
        installed.get(&self.name) == Some(&self.previous)
            && target.get(&self.name) == self.expected.as_ref()
            && legacy_metadata(dir, &dir.join(&self.name)) == Some((self.len, self.modified))
    }

    fn proves_change(&self, dir: &Path, stop: &impl Fn() -> bool) -> bool {
        let local_digest_needed = self.previous.len() == 64;
        let Some((epic, local)) = legacy_digests(dir, &self.name, (self.len, self.modified), local_digest_needed, stop)
            else { return false };
        self.previous.eq_ignore_ascii_case(local.as_deref().unwrap_or(&epic))
            && self.expected.as_ref().is_none_or(|expected| !expected.eq_ignore_ascii_case(&epic))
    }
}

fn legacy_digests(dir: &Path, name: &str, stamp: (u64, SystemTime), with_sha256: bool,
    stop: &impl Fn() -> bool) -> Option<(String, Option<String>)> {
    let path = dir.join(name);
    if stop() || legacy_metadata(dir, &path) != Some(stamp) { return None; }
    let input = fs::File::open(&path).ok()?;
    let metadata = input.metadata().ok()?;
    if !metadata.is_file() || metadata.len() != stamp.0 || metadata.modified().ok() != Some(stamp.1) {
        return None;
    }
    let mut input = input.take(stamp.0.saturating_add(1));
    let mut buffer = vec![0; 256 * 1024];
    let (mut epic, mut local) = (sha1::Sha1::new(), Sha256::new());
    while !stop() {
        let length = input.read(&mut buffer).ok()?;
        if length == 0 { break; }
        epic.update(&buffer[..length]);
        if with_sha256 { local.update(&buffer[..length]); }
    }
    // Reading exactly len bytes leaves one byte of allowance for detecting growth.
    if stop() || input.limit() != 1 || legacy_metadata(dir, &path) != Some(stamp) { return None; }
    Some((format!("{:x}", epic.finalize()), with_sha256.then(|| format!("{:x}", local.finalize()))))
}

type VerifiedFile = (String, String, (u64, SystemTime));

fn verify_epic_inventory(dir: &Path, target: &Inventory, stop: &impl Fn() -> bool) -> Option<Vec<VerifiedFile>> {
    target.iter().map(|(name, expected)| {
        let stamp = legacy_metadata(dir, &dir.join(name))?;
        let (epic, local) = legacy_digests(dir, name, stamp, true, stop)?;
        if !expected.eq_ignore_ascii_case(&epic) { return None; }
        Some((name.clone(), local?, stamp))
    }).collect()
}

fn commit_verified_epic_inventory(dir: &Path, verified: Vec<VerifiedFile>) -> Result<(), String> {
    if dir.join(INVENTORY).try_exists().unwrap_or(true)
        || verified.iter().any(|(name, _, stamp)| legacy_metadata(dir, &dir.join(name)) != Some(*stamp)) {
        return Err(BAD.into());
    }
    write_inventory(dir, &verified.into_iter().map(|(name, digest, _)| (name, digest)).collect())
}

enum EpicComparison {
    Changed,
    Unconfirmed(Vec<LegacyFile>),
}

fn compare_epic_payload(dir: &Path, row: &Value, installed: &Inventory, target: &Inventory,
    stop: &impl Fn() -> bool) -> EpicComparison {
    if stop() { return EpicComparison::Unconfirmed(Vec::new()); }
    if let Some(fingerprint) = row["epic_payload_fingerprint"].as_str() {
        return if crate::epic_install::payload_fingerprint(target) != fingerprint {
            EpicComparison::Changed
        } else {
            EpicComparison::Unconfirmed(Vec::new())
        };
    }

    // SHA-256 inventories were recorded from the installed payload's full file list.
    // Older inventories with SHA-1 could have been recovered from a same-label live
    // manifest. Require local bytes to confirm their hashes before using them.
    let complete = installed.values().all(|hash| hash.len() == 64);
    if complete && installed.keys().ne(target.keys()) { return EpicComparison::Changed; }

    let mut remaining = LEGACY_INLINE_BYTES;
    let mut deferred = Vec::new();
    for (name, previous) in installed {
        if stop() { return EpicComparison::Unconfirmed(Vec::new()); }
        let expected = target.get(name);
        if expected.is_some_and(|expected| previous.eq_ignore_ascii_case(expected)) { continue; }
        let Some((len, modified)) = legacy_metadata(dir, &dir.join(name)) else { continue };
        let file = LegacyFile { name: name.clone(), previous: previous.clone(),
            expected: expected.cloned(), len, modified };
        if len > remaining {
            deferred.push(file);
        } else {
            remaining -= len;
            if file.proves_change(dir, stop) { return EpicComparison::Changed; }
        }
    }
    EpicComparison::Unconfirmed(deferred)
}

#[derive(Clone, Eq, PartialEq)]
struct LegacyCheck {
    game: String,
    dir: PathBuf,
    registry_row: Value,
    target: String,
}

struct LegacyResult {
    check: LegacyCheck,
    revision: u64,
    file: Option<LegacyFile>,
    completed: Instant,
}

#[derive(Default)]
struct LegacyChecks {
    active: bool,
    completed: VecDeque<LegacyResult>,
}

impl LegacyChecks {
    fn begin(&mut self, check: &LegacyCheck, revision: u64) -> bool {
        if self.active || self.completed.iter().any(|entry| &entry.check == check
            && entry.revision == revision && entry.completed.elapsed() < LEGACY_RETRY) {
            return false;
        }
        self.active = true;
        true
    }

    fn finish(&mut self, check: LegacyCheck, revision: u64, result: Option<Option<LegacyFile>>) {
        self.active = false;
        let Some(file) = result else { return };
        self.completed.retain(|entry| entry.check.game != check.game);
        if self.completed.len() >= LEGACY_CACHE_ENTRIES { self.completed.pop_front(); }
        self.completed.push_back(LegacyResult { check, revision, file, completed: Instant::now() });
    }

    fn proof(&self, check: &LegacyCheck) -> Option<LegacyFile> {
        self.completed.iter().find(|entry| &entry.check == check)?.file.clone()
    }
}

static LEGACY_CHECKS: LazyLock<Mutex<LegacyChecks>> = LazyLock::new(Default::default);

#[derive(Hash)]
enum LegacyWork {
    Compare(Vec<LegacyFile>),
    Recover(Inventory),
}

fn queue_legacy_check(app: &AppHandle, game: &Game, check: LegacyCheck, work: LegacyWork) {
    let mut revision = std::collections::hash_map::DefaultHasher::new();
    work.hash(&mut revision);
    let revision = revision.finish();
    if !LEGACY_CHECKS.lock().unwrap().begin(&check, revision) { return; }
    let (app, game, key) = (app.clone(), game.clone(), check.clone());
    tauri::async_runtime::spawn(async move {
        let result = tauri::async_runtime::spawn_blocking(move || {
            // Validate the registry under the store's lock only before and after the
            // read. Game files stay available to other store operations while hashing.
            let current = || update_candidate(&app, &game).is_some_and(|(_, dir, row)| {
                dir == key.dir && row == key.registry_row
            });
            {
                let _store = Store::Epic.lock().try_lock().ok()?;
                if !current() { return None; }
            }
            let interrupted = std::cell::Cell::new(false);
            let stop = || {
                if Store::Epic.lock().try_lock().is_err() { interrupted.set(true); }
                interrupted.get()
            };
            let (proof, recovered) = match work {
                LegacyWork::Compare(files) => {
                    let proof = files.into_iter().find(|file| file.proves_change(&key.dir, &stop));
                    (proof, None)
                }
                LegacyWork::Recover(files) => {
                    if validate_inventory_paths(&key.dir, files.keys().map(String::as_str)).is_err()
                        || key.dir.join(INVENTORY).try_exists().unwrap_or(true) { return None; }
                    (None, verify_epic_inventory(&key.dir, &files, &stop))
                }
            };
            if interrupted.get() { return None; }
            let _store = Store::Epic.lock().try_lock().ok()?;
            if !current() { return None; }
            if let Some(verified) = recovered {
                commit_verified_epic_inventory(&key.dir, verified).ok()?;
            }
            Some(proof)
        }).await.ok().flatten();
        LEGACY_CHECKS.lock().unwrap().finish(check, revision, result);
    });
}

async fn epic_update_manifest(app: &AppHandle, game: &Game, row: &Value, version: &str, recovery: bool)
    -> Option<crate::epic_install::LiveManifest> {
    let attempt = crate::epic_install::same_version_manifest(app, game, row, version, recovery);
    tokio::time::timeout(Duration::from_secs(8), attempt).await.ok()?.ok()?
}

async fn recover_epic_inventory(app: &AppHandle, game: &Game, dir: &Path, row: &Value, version: &str) {
    let Some(target) = epic_update_manifest(app, game, row, version, true).await else { return };
    // A verified row already identifies the payload. A different envelope is fine
    // but contradicting that payload would require updating the registry transaction.
    if row["epic_payload_fingerprint"].as_str().is_some_and(|fingerprint| {
        crate::epic_install::payload_fingerprint(&target.files) != fingerprint
    }) { return; }
    let check = LegacyCheck { game: game.id.clone(), dir: dir.into(), registry_row: row.clone(), target: target.target };
    queue_legacy_check(app, game, check, LegacyWork::Recover(target.files));
}

async fn same_epic_update(app: &AppHandle, game: &Game, dir: &Path, row: &Value, version: &str) -> Option<String> {
    let target = epic_update_manifest(app, game, row, version, false).await?;
    let check = LegacyCheck { game: game.id.clone(), dir: dir.into(), registry_row: row.clone(), target: target.target };
    let cached = LEGACY_CHECKS.lock().unwrap().proof(&check);
    let key = check.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let installed = read_inventory(&key.dir)?;
        validate_inventory_paths(&key.dir, target.files.keys().map(String::as_str)).ok()?;
        if cached.is_some_and(|file| file.is_current(&key.dir, &installed, &target.files)) {
            return Some(EpicComparison::Changed);
        }
        Some(compare_epic_payload(&key.dir, &key.registry_row, &installed, &target.files, &|| false))
    }).await.ok()??;
    match result {
        EpicComparison::Changed => update_candidate(app, game)
            .filter(|(_, dir, row)| dir == &check.dir && row == &check.registry_row)
            .map(|_| check.target),
        EpicComparison::Unconfirmed(files) => {
            if !files.is_empty() { queue_legacy_check(app, game, check, LegacyWork::Compare(files)); }
            None
        }
    }
}

async fn confirm_same_epic_update(app: &AppHandle, game: &Game, dir: &Path, row: &Value, version: &str,
    expected: &str, cancel: &Arc<AtomicBool>) -> bool {
    let Some(target) = epic_update_manifest(app, game, row, version, false).await else { return false };
    let hash = crate::epic_install::update_manifest_hash(&target.target);
    if !crate::epic_install::matches_manifest_hash(hash, expected) { return false; }
    let check = LegacyCheck { game: game.id.clone(), dir: dir.into(), registry_row: row.clone(), target: target.target };
    let cached = LEGACY_CHECKS.lock().unwrap().proof(&check);
    let cancel = cancel.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let stop = || cancel.load(Ordering::Acquire);
        let Some(installed) = read_inventory(&check.dir) else { return false };
        if validate_inventory_paths(&check.dir, target.files.keys().map(String::as_str)).is_err()
            || stop() { return false; }
        if let Some(file) = cached.filter(|file| file.is_current(&check.dir, &installed, &target.files)) {
            let confirmed = file.proves_change(&check.dir, &stop);
            if !confirmed && !stop() {
                LEGACY_CHECKS.lock().unwrap().completed.retain(|entry| entry.check != check);
            }
            return confirmed;
        }
        matches!(compare_epic_payload(&check.dir, &check.registry_row, &installed, &target.files, &stop),
            EpicComparison::Changed)
    }).await.unwrap_or(false)
}

pub(crate) async fn available_updates(app: &AppHandle, sources: &[String]) -> Vec<AvailableUpdate> {
    // Each check for updates (the first comes soon after Aster starts) also clears what earlier
    // updates and removals had to leave behind.
    sweep_retired(app);
    let games = app.state::<AppState>().cache.lock().unwrap().library.clone();
    let candidates: Vec<_> = games.into_iter().filter_map(|game| {
        if !sources.contains(&game.source) { return None; }
        let (store, dir, row) = update_candidate(app, &game)?;
        Some((game, store, dir, row))
    }).collect();
    let epic = if candidates.iter().any(|(_, store, _, _)| *store == Store::Epic) {
        crate::epic_install::windows_versions(app).await.unwrap_or_default()
    } else {
        HashMap::new()
    };
    use futures::{stream, StreamExt};
    stream::iter(candidates).map(|(game, store, dir, row)| {
        let epic_version = epic.get(&game.source_id).cloned();
        let newer_dlc = (store == Store::Epic).then(|| crate::epic_dlc::update_target(&row, &epic)).flatten();
        async move {
            let mut version = match store {
                Store::Epic => epic_version?,
                Store::Gog => crate::gog_install::latest_build_id(&game.source_id).await.ok()?,
                Store::Amazon | Store::Ubisoft => return None,
            };
            let installed = latest_version(&row, store)?;
            if store == Store::Epic && !ordinary(&dir.join(INVENTORY)) {
                if installed == version { recover_epic_inventory(app, &game, &dir, &row, installed).await; }
                return None;
            }
            if store == Store::Epic && installed == version {
                version = match same_epic_update(app, &game, &dir, &row, installed).await {
                    Some(version) => version,
                    None => newer_dlc?,
                };
            }
            let repair = store == Store::Gog && (crate::gog_install::needs_dosbox_repair(&dir, &row)
                || crate::gog_install::needs_scummvm_repair(&dir, &row));
            (!version.is_empty() && (installed != version || repair)).then_some(AvailableUpdate { id: game.id, version })
        }
    }).buffer_unordered(4).filter_map(std::future::ready).collect::<Vec<_>>().await
        .into_iter()
        .chain(if sources.iter().any(|source| source == "ubisoft") {
            super::ubisoft::available_updates(app).await.into_iter()
                .map(|(id, version)| AvailableUpdate { id, version }).collect()
        } else { Vec::new() })
        .chain(if sources.iter().any(|source| source == "amazon") {
            super::amazon_updates::available_updates(app).await.into_iter()
                .map(|(id, version)| AvailableUpdate { id, version }).collect()
        } else { Vec::new() })
        .collect()
}

pub(super) fn game_running(app: &AppHandle, game: &Game, dir: &Path) -> bool {
    if app.state::<AppState>().running.lock().unwrap().iter().any(|r| r.id == game.id) {
        return true;
    }
    runs_from(&program_paths(), dir)
}

/// The programs running now, by normalized path.
fn program_paths() -> Vec<String> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut processes = System::new();
    processes.refresh_processes_specifics(ProcessesToUpdate::All, true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always));
    processes.processes().values().filter_map(|p| p.exe())
        .map(|p| crate::launcher::normalize_path(&p.to_string_lossy())).collect()
}

fn runs_from(programs: &[String], dir: &Path) -> bool {
    let root = crate::launcher::normalize_dir(&dir.to_string_lossy());
    programs.iter().any(|path| path.starts_with(&root))
}

static SWEEPING: AtomicBool = AtomicBool::new(false);

/// Clears what updates and removals left on the disk: the copies an update retired while
/// something still held them, the stage of an update a crash interrupted, folders a removal
/// couldn't finish. A game that is running, or that has an install, update or move under way,
/// is skipped whole and waits for the next sweep. Runs off the caller's thread, one at a time.
pub(super) fn sweep_retired(app: &AppHandle) {
    if SWEEPING.swap(true, Ordering::AcqRel) { return; }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let roots = install_roots(&app);
        let mut programs = None;
        let mut removed = 0;
        for (store, name) in [(Store::Epic, "epic"), (Store::Gog, "gog"), (Store::Ubisoft, "ubisoft")] {
            for root in &roots { removed += sweep_set_aside(&root.join(name), name); }
            if store == Store::Ubisoft { continue; }
            for (id, row) in read_registry(&app, store) {
                let title = row["title"].as_str().unwrap_or(&id);
                let Some(game) = crate::external_stores::entry(name, id.clone(), title, None) else { continue };
                let Some(root) = roots.iter().find(|base| checked_path(base, &game, &row).is_some()) else { continue };
                let Some(active) = checked_path(root, &game, &row) else { continue };
                let store_dir = root.join(name);
                if !has_retired(&game, &store_dir, &active) { continue; }
                // Reserved like any other operation on the game, so an update's stage is never
                // mistaken for a leftover.
                let Ok(_operation) = GameOperation::claim(&game.id) else { continue };
                if row_for(&app, &game).as_ref() != Some(&row) { continue; }
                let programs = programs.get_or_insert_with(program_paths);
                let busy = app.state::<AppState>().running.lock().unwrap().iter().any(|r| r.id == game.id)
                    || retired_copies(&game, &store_dir, &active).iter().chain([&active]).any(|copy| runs_from(programs, copy));
                if busy { continue; }
                removed += remove_retired(&game, &store_dir, &active);
            }
        }
        if removed > 0 {
            crate::failure::log("INFO", Code::StoreRetiredCopyRemoved, &format!("removed {removed} retired game folder(s)"));
        }
        SWEEPING.store(false, Ordering::Release);
    });
}

// Report cleanup separately from the transfer outcome. An absent path is
// the only positive confirmation of cleanup after the staging guard drops.
fn stage_removed(stage: Option<&Path>) -> bool {
    stage.is_none_or(|path| matches!(fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound))
}

/// What the player changed on an installed GOG or Epic game: another language (GOG), or DLC bought
/// since the install. It goes through the same staged update as a new build.
#[derive(Clone, Default)]
pub(crate) struct Change {
    pub language: Option<String>,
    /// The Epic DLC to add, by catalog item (epic_dlc.rs). GOG brings in all the account owns.
    pub dlcs: Vec<String>,
}

/// Brings the installed generation's own files into the stage and lists them in the download
/// journal, so the download checks each against the new manifest and fetches only what differs:
/// an update, a language or a DLC change downloads its own files, not the whole game again
/// (what Legendary, gogdl and the stores' launchers do by patching in place; here the installed
/// copy stays whole until the new one is verified). Files the player added are left to
/// `preserve_files`. Returns the names seeded.
///
/// Each file is a hard link where the drive allows it: a second name for the same data, at
/// once and without taking room, so an update needs space only for what changed. The download
/// never writes into a seeded file; one that differs is removed from the stage and written
/// anew (epic_download.rs, gog_download.rs), which leaves the installed copy as it was. Drives
/// without hard links (exFAT) get a plain copy.
fn seed_stage(from: &Path, to: &Path, cancel: &AtomicBool) -> Result<Vec<String>, Failure> {
    let owned = read_inventory(from).ok_or(BAD)?;
    let mut seeded = Vec::new();
    let mut pending = vec![from.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).map_err(|_| BAD)? {
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            let path = entry.map_err(|_| BAD)?.path();
            if !ordinary(&path) { return Err(BAD.into()); }
            if path.is_dir() { pending.push(path); continue; }
            let (name, key) = relative(from, &path)?;
            if !owned.contains_key(&key) { continue; }
            let target = to.join(&name);
            if let Some(parent) = target.parent() { fs::create_dir_all(parent).map_err(|_| WRITE)?; }
            if fs::hard_link(&path, &target).is_err() { fs::copy(&path, &target).map_err(|_| WRITE)?; }
            seeded.push(name);
        }
    }
    let journal: String = seeded.iter().map(|name| format!("{name}\n")).collect();
    fs::write(to.join(crate::gog_download::JOURNAL), journal).map_err(|_| WRITE)?;
    Ok(seeded)
}

/// Seeded files the new build no longer has (the old language's) leave the stage before it goes in.
fn drop_unlisted(stage: &Path, seeded: &[String]) -> Result<(), String> {
    let listed = read_inventory(stage).ok_or(BAD)?;
    for name in seeded {
        let path = stage.join(name);
        let (_, key) = relative(stage, &path)?;
        if !listed.contains_key(&key) && ordinary(&path) && path.is_file() {
            fs::remove_file(&path).map_err(|_| WRITE)?;
            // Folders the removal emptied go too; a folder still holding anything stays.
            let mut parent = path.parent();
            while let Some(dir) = parent.filter(|dir| *dir != stage) {
                if fs::remove_dir(dir).is_err() { break; }
                parent = dir.parent();
            }
        }
    }
    Ok(())
}

async fn download_update(app: &AppHandle, game: &Game, expected: &str, change: Option<&Change>, cancel: &Arc<AtomicBool>,
    staged: &mut Option<PathBuf>) -> Result<(), Failure> {
    let store = provider(game).ok_or(BAD)?;
    let _operation = store.wait(cancel, &game.id).await?;
    if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
    let (_, current, old_row) = update_candidate(app, game).ok_or(BAD)?;
    if game_running(app, game, &current) { return Err(RUNNING.into()); }
    if change.is_some_and(|change| change.language.is_some()) && store != Store::Gog { return Err(BAD.into()); }
    let repair_scummvm = store == Store::Gog && crate::gog_install::needs_scummvm_repair(&current, &old_row);
    let repair = repair_scummvm || store == Store::Gog && crate::gog_install::needs_dosbox_repair(&current, &old_row);
    let installed_version = latest_version(&old_row, store).ok_or(BAD)?;
    if expected.is_empty() || installed_version == expected && !repair && change.is_none() { return Err(CHANGED.into()); }
    let root = install_roots(app).into_iter().find(|base| {
        checked_path(base, game, &old_row).as_ref() == Some(&current)
    }).ok_or(BAD)?;
    if !owns_tree(&current, &game.id) { return Err(BAD.into()); }
    if change.is_none() && installed_version == expected && repair_scummvm
        && crate::gog_install::repair_scummvm_offline(&current, &old_row).is_ok_and(|config| config.is_some()) {
        return Ok(());
    }
    if read_inventory(&current).is_none() {
        if store != Store::Gog || current.join(INVENTORY).try_exists().map_err(|_| BAD)? {
            return Err(BAD.into());
        }
        crate::gog_install::recover_inventory(app, game, &current, &old_row, cancel).await?;
    }
    let epic_manifest = (store == Store::Epic).then(|| crate::epic_install::update_manifest_hash(expected)).flatten();
    if let Some(hash) = epic_manifest {
        if !confirm_same_epic_update(app, game, &current, &old_row, installed_version, hash, cancel).await {
            if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
            return Err(CHANGED.into());
        }
    }
    if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
    let (mut stage, generation) = Staging::new(game, &root)?;
    *staged = Some(stage.dir.clone());
    let mut last = Instant::now();
    progress(app, game, "downloading", 0.0, 0, 0, None);
    // Every update starts from the installed copy: only what the new build changes is downloaded.
    let seeded = {
        let (from, to, stopped) = (current.clone(), stage.dir.clone(), Arc::clone(cancel));
        tauri::async_runtime::spawn_blocking(move || seed_stage(&from, &to, &stopped)).await.map_err(|_| WRITE)??
    };
    transfers::step(&game.id, Step::Account);
    let mut report = |p: f32, count: u64, total: u64| {
        if let Some((phase, value)) = payload_report(store, p, count, total, last.elapsed().as_millis() >= 250) {
            last = Instant::now();
            progress(app, game, phase, value, count, total, None);
            if store == Store::Epic && phase == "installing" { transfers::step(&game.id, Step::Payload); }
        }
    };
    let language = change.and_then(|change| change.language.as_deref())
        .or_else(|| old_row.get("language").and_then(Value::as_str));
    let mut row = install::for_transfer(app, &game.id, async {
        Ok::<_, Failure>(match store {
            Store::Epic => {
                let mut row = crate::epic_install::install_version(app, game, &stage.dir, language, Some(expected), Some((&current, &old_row)), cancel, &mut report).await?;
                let wanted = change.map(|change| change.dlcs.as_slice()).unwrap_or_default();
                crate::epic_dlc::complete(app, &stage.dir, &mut row, &old_row, wanted, cancel, &mut report).await?;
                row
            }
            Store::Gog => crate::gog_install::install_version(app, game, &stage.dir, language, Some(expected), Some((&current, &old_row)), cancel, &mut report).await?,
            Store::Amazon | Store::Ubisoft => return Err(BAD.into()),
        })
    }).await?;
    let matches_target = if let Some(hash) = epic_manifest {
        crate::epic_install::matches_manifest_hash(row["epic_manifest_sha1"].as_str(), hash)
            && latest_version(&row, store) == Some(installed_version)
    } else {
        latest_version(&row, store) == Some(expected)
    };
    if !matches_target { return Err(CHANGED.into()); }
    if !seeded.is_empty() { drop_unlisted(&stage.dir, &seeded)?; }
    // A game whose program the player picked keeps it, when the store's own still isn't there.
    if row["executable"].as_str().is_none_or(|exe| checked_exe(&stage.dir, exe).is_none()) {
        if let Some(kept) = old_row["executable"].as_str().filter(|exe| checked_exe(&stage.dir, exe).is_some()) {
            row["executable"] = Value::String(kept.to_owned());
        }
    }
    let exe = row.get("executable").and_then(Value::as_str).ok_or(BAD)?;
    if checked_exe(&stage.dir, exe).is_none() || !owns_tree(&stage.dir, &game.id) { return Err(BAD.into()); }
    if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
    progress(app, game, "installing", 100.0, 0, 0, None);
    if game_running(app, game, &current) { return Err(RUNNING.into()); }
    if !owns_tree(&current, &game.id) { return Err(BAD.into()); }
    let from = current.clone();
    let to = stage.dir.clone();
    let stopped = Arc::clone(cancel);
    let generated = row["generated_config"].as_str().map(str::to_owned);
    let restored_local = tauri::async_runtime::spawn_blocking(move || preserve_files(&from, &to, generated.as_deref(), &stopped))
        .await.map_err(|_| WRITE)??;
    if cancel.load(Ordering::Acquire) { return Err(Failure::canceled()); }
    if restored_local { row["generated_config"] = Value::Null; }
    row["managed_generation"] = Value::String(generation.clone());
    if checked_path(&root, game, &row).as_ref() != Some(&stage.dir) { return Err(BAD.into()); }
    transfers::step(&game.id, Step::Registry);
    save_update(app, game, store, &old_row, row, &generation)?;
    stage.committed = true;
    update(app, game, true);
    // The registry now names the new copy, verified file by file: the previous one goes at
    // once, so an update leaves no second game on the disk. If something still holds it (the
    // game started meanwhile, a file open elsewhere) it stays for the sweep at a later start.
    if game_running(app, game, &current) {
        crate::failure::warn(Code::StoreRetiredCopyKept, &format!("install {} updated while its old copy is in use; it goes at a later start", game.id));
    } else {
        let (retired, store_dir, active) = (game.clone(), root.join(&game.source), stage.dir.clone());
        let _ = tauri::async_runtime::spawn_blocking(move || remove_retired(&retired, &store_dir, &active)).await;
    }
    Ok(())
}

pub(crate) fn start_update(app: &AppHandle, game: &Game, expected_version: String) -> Result<(), String> {
    if provider(game) == Some(Store::Epic) && crate::epic_dlc::is_update_target(&expected_version) {
        // The game's own build is current: the same one again, with its DLC's newer files.
        let (store, _, row) = update_candidate(app, game).ok_or(BAD)?;
        let installed = latest_version(&row, store).ok_or(BAD)?.to_owned();
        return start_job(app, game, installed, Some(Change::default()));
    }
    start_job(app, game, expected_version, None)
}

/// A language or DLC change on an installed GOG game, or new DLC for an Epic one: the newest build,
/// with the change, through the same queue as updates (progress and cancel in the RS menu).
pub(crate) async fn start_change(app: &AppHandle, game: &Game, change: Change) -> Result<(), String> {
    let store = provider(game).filter(|store| matches!(store, Store::Gog | Store::Epic)).ok_or(BAD)?;
    let (_, _, row) = update_candidate(app, game).ok_or(BAD)?;
    if let Some(language) = &change.language {
        if row.get("language").and_then(Value::as_str).is_some_and(|now| now.eq_ignore_ascii_case(language)) { return Ok(()); }
    }
    let expected = if store == Store::Epic {
        crate::epic_install::windows_versions(app).await?.remove(&game.source_id).ok_or(BAD)?
    } else {
        crate::gog_install::latest_build_id(&game.source_id).await?
    };
    start_job(app, game, expected, Some(change))
}

fn start_job(app: &AppHandle, game: &Game, expected_version: String, change: Option<Change>) -> Result<(), String> {
    if provider(game) == Some(Store::Amazon) { return super::amazon_updates::start_update(app, game, expected_version); }
    if provider(game) == Some(Store::Ubisoft) { return super::ubisoft::start_update(app, game, expected_version); }
    let (store, current, _) = update_candidate(app, game).ok_or(BAD)?;
    let source = match store { Store::Epic => "epic", Store::Gog => "gog", Store::Amazon | Store::Ubisoft => return Err(BAD.into()) };
    if store == Store::Epic && !ordinary(&current.join(INVENTORY)) { return Err(BAD.into()); }
    if app.state::<AppState>().running.lock().unwrap().iter().any(|r| r.id == game.id) {
        return Err(RUNNING.into());
    }
    if expected_version.is_empty() || expected_version.len() > 512 { return Err(CHANGED.into()); }
    let token = Arc::new(AtomicBool::new(false));
    let adds_dlc = change.as_ref().is_some_and(|change| !change.dlcs.is_empty());
    let (ticket, label) = {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains_key(&game.id) {
            return if install::updating(&game.id) && !adds_dlc { Ok(()) } else { Err(install::TRANSFER_BUSY.into()) };
        }
        jobs.insert(game.id.clone(), token.clone());
        // The row reads as a DLC from its first moment to its last.
        let label = adds_dlc.then(|| install::ContentMark::new(&game.id, "dlc"));
        (StoreTicket::enqueue(app, store, &game.id, Some(source)), label)
    };
    let (app, game) = (app.clone(), game.clone());
    tauri::async_runtime::spawn(async move {
        let _job = GameOperation(Some(game.id.clone()));
        let _label = label;
        let mut staged = None;
        let mut result = match ticket.wait(&token).await {
            Ok(()) => download_update(&app, &game, &expected_version, change.as_ref(), &token, &mut staged).await,
            Err(error) => Err(error),
        };
        if result.is_err() && !stage_removed(staged.as_deref()) {
            crate::failure::warn(Code::StoreCleanupFailed, &format!("install {} update staging cleanup unconfirmed", game.id));
            if matches!(&result, Err(e) if e.is(Code::StoreCanceled)) { result = Err(WRITE); }
        }
        match result {
            Ok(()) => progress(&app, &game, "done", 100.0, 0, 0, None),
            Err(error) if error.is(Code::StoreCanceled) => progress(&app, &game, "canceled", 0.0, 0, 0, None),
            Err(error) => {
                crate::failure::warn(error.code.or(Code::StoreUpdateFailed), &format!("install {} update failed: {error}", game.id));
                progress_failure(&app, &game, "error", 0.0, 0, 0, &error)
            }
        }
        drop(ticket);
    });
    Ok(())
}

/// Uninstall the current folder using the existing path checks. Retired folders are only
/// removed when they carry the identical Aster install marker and contain no links.
pub(super) fn remove_retired(game: &Game, store_dir: &Path, active: &Path) -> usize {
    let mut removed = 0;
    for copy in retired_copies(game, store_dir, active) {
        if owns_tree(&copy, &game.id) {
            if fs::remove_dir_all(&copy).is_ok() { removed += 1; } else {
                crate::failure::warn(Code::StoreRetiredCopyKept, &format!("{}: a retired copy is still in use; it goes at a later start", game.id));
            }
        }
    }
    let versions = store_dir.join(".aster-versions");
    let game_versions = versions.join(&game.source_id);
    if ordinary(&versions) && ordinary(&game_versions) {
        let _ = fs::remove_dir(&game_versions);
        let _ = fs::remove_dir(&versions);
    }
    removed
}

/// The folders that may hold an earlier copy of the game: its first folder and every update
/// generation, all but the one in use. Whether each is Aster's to delete is checked on removal.
fn retired_copies(game: &Game, store_dir: &Path, active: &Path) -> Vec<PathBuf> {
    let mut copies = Vec::new();
    let base = store_dir.join(&game.source_id);
    if base != active && fs::symlink_metadata(&base).is_ok() { copies.push(base); }
    let versions = store_dir.join(".aster-versions");
    let game_versions = versions.join(&game.source_id);
    if !ordinary(&versions) || !ordinary(&game_versions) { return copies; }
    for entry in fs::read_dir(&game_versions).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let generation = name.to_str().is_some_and(|name| name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit()));
        if generation && entry.path() != active { copies.push(entry.path()); }
    }
    copies
}

fn has_retired(game: &Game, store_dir: &Path, active: &Path) -> bool {
    !retired_copies(game, store_dir, active).is_empty()
}


#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir() -> PathBuf {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!("aster-update-{}-{now}", std::process::id()));
        fs::create_dir(&base).unwrap();
        base
    }

    fn seed(root: &Path, contents: &[(&str, &[u8])]) {
        fs::create_dir(root).unwrap();
        for (name, bytes) in contents { fs::write(root.join(name), bytes).unwrap(); }
        record_inventory_blocking(root, &contents.iter().map(|(name, _)| name.to_string()).collect::<Vec<_>>(), &AtomicBool::new(false)).unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn inventory_finishes_on_a_single_thread_runtime_before_cleanup() {
        let root = test_dir();
        fs::write(root.join("game.exe"), b"payload").unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        record_inventory(&root, vec!["game.exe".into()], &cancel).await.unwrap();
        assert_eq!(read_inventory(&root).unwrap()["game.exe"], format!("{:x}", Sha256::digest(b"payload")));
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn canceled_inventory_never_publishes_files() {
        let root = test_dir();
        fs::write(root.join("game.exe"), b"payload").unwrap();
        let cancel = Arc::new(AtomicBool::new(true));
        let result = record_inventory(&root, vec!["game.exe".into()], &cancel).await;
        assert_eq!(result, Err(Failure::canceled()));
        assert!(!root.join(INVENTORY).exists());
        fs::remove_dir_all(root).unwrap();
    }

    fn epic_sha1(contents: &[u8]) -> String {
        format!("{:x}", sha1::Sha1::digest(contents))
    }

    fn payload_changed(dir: &Path, row: &Value, installed: &Inventory, target: &Inventory) -> bool {
        matches!(compare_epic_payload(dir, row, installed, target, &|| false), EpicComparison::Changed)
    }

    #[test]
    fn missing_epic_inventory_requires_every_verified_file_before_commit() {
        let root = test_dir();
        let dir = root.join("game");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a.pak"), b"official A").unwrap();
        fs::write(dir.join("b.pak"), b"different B").unwrap();
        let target = Inventory::from([
            ("a.pak".into(), epic_sha1(b"official A").to_uppercase()),
            ("b.pak".into(), epic_sha1(b"official B")),
        ]);
        assert!(verify_epic_inventory(&dir, &target, &|| false).is_none());
        assert!(!dir.join(INVENTORY).exists());
        fs::write(dir.join("b.pak"), b"official B").unwrap();
        assert!(verify_epic_inventory(&dir, &target, &|| true).is_none());
        assert!(!dir.join(INVENTORY).exists());
        let verified = verify_epic_inventory(&dir, &target, &|| false).unwrap();
        fs::write(dir.join("a.pak"), b"length changed").unwrap();
        assert!(commit_verified_epic_inventory(&dir, verified).is_err());
        assert!(!dir.join(INVENTORY).exists());
        fs::write(dir.join("a.pak"), b"official A").unwrap();
        let verified = verify_epic_inventory(&dir, &target, &|| false).unwrap();
        commit_verified_epic_inventory(&dir, verified).unwrap();
        let saved = read_inventory(&dir).unwrap();
        assert_eq!(saved.keys().collect::<Vec<_>>(), target.keys().collect::<Vec<_>>());
        assert_eq!(saved["a.pak"], format!("{:x}", Sha256::digest(b"official A")));
        assert_eq!(saved["b.pak"], format!("{:x}", Sha256::digest(b"official B")));
        assert!(!payload_changed(&dir, &Value::Null, &saved, &target));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn large_epic_legacy_file_proves_change_without_altering_artifacts() {
        let root = test_dir();
        let dir = root.join("game");
        let mut contents = vec![0x5a; LEGACY_INLINE_BYTES as usize + 1];
        seed(&dir, &[("game.pak", &contents)]);
        let inventory_bytes = fs::read(dir.join(INVENTORY)).unwrap();
        let installed = read_inventory(&dir).unwrap();
        let same_target = Inventory::from([("game.pak".to_owned(), epic_sha1(&contents))]);
        *contents.last_mut().unwrap() = 0x6a;
        let new_target = Inventory::from([("game.pak".to_owned(), epic_sha1(&contents))]);
        let EpicComparison::Unconfirmed(files) = compare_epic_payload(&dir, &Value::Null,
            &installed, &new_target, &|| false) else { panic!("large file was not deferred") };
        assert_eq!(files.len(), 1);
        let candidate = &files[0];
        assert!(!payload_changed(&dir, &Value::Null, &installed, &new_target));
        assert!(candidate.is_current(&dir, &installed, &new_target));
        assert!(candidate.proves_change(&dir, &|| false));
        assert_eq!(fs::read(dir.join(INVENTORY)).unwrap(), inventory_bytes);
        let data = fs::read(dir.join("game.pak")).unwrap();
        assert_eq!(epic_sha1(&data), same_target["game.pak"]);
        assert_eq!(data.len(), contents.len());

        let EpicComparison::Unconfirmed(files) = compare_epic_payload(&dir, &Value::Null,
            &installed, &same_target, &|| false) else { panic!("unchanged payload") };
        assert!(!files[0].proves_change(&dir, &|| false));
        let reads = std::cell::Cell::new(0);
        let stop = || { reads.set(reads.get() + 1); reads.get() > 2 };
        assert!(!candidate.proves_change(&dir, &stop));
        assert!(reads.get() >= 3);

        // A same-size edit with the old timestamp can pass a passive stamp check,
        // but the explicit update always rehashes the bytes before it stages files.
        let path = dir.join("game.pak");
        *contents.last_mut().unwrap() = 0x7a;
        fs::write(&path, &contents).unwrap();
        fs::OpenOptions::new().write(true).open(&path).unwrap()
            .set_times(fs::FileTimes::new().set_modified(candidate.modified)).unwrap();
        assert!(candidate.is_current(&dir, &installed, &new_target));
        assert!(!candidate.proves_change(&dir, &|| false));
        assert_eq!(fs::read(dir.join(INVENTORY)).unwrap(), inventory_bytes);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn large_epic_jobs_deduplicate_and_bind_proofs_to_registry_and_target() {
        let mut cache = LegacyChecks::default();
        let key = LegacyCheck { game: "epic:qa".into(), dir: "test".into(),
            registry_row: serde_json::json!({"version": "1.0", "generation": "A"}),
            target: "manifest-A".into() };
        let mut new_manifest = key.clone();
        new_manifest.target = "manifest-B".into();
        let mut reinstalled = key.clone();
        reinstalled.registry_row["generation"] = "B".into();
        assert!(cache.begin(&key, 1));
        assert!(!cache.begin(&key, 1));
        assert!(!cache.begin(&new_manifest, 1));
        cache.finish(key.clone(), 1, None);
        assert!(cache.begin(&key, 1));
        cache.finish(key.clone(), 1, Some(None));
        assert!(!cache.begin(&key, 1));
        assert!(cache.proof(&key).is_none());
        assert!(cache.begin(&key, 2));
        let file = LegacyFile { name: "game.pak".into(), previous: "legacy-sha256".into(),
            expected: Some("official-sha1".into()), len: LEGACY_INLINE_BYTES + 1, modified: UNIX_EPOCH };
        cache.finish(key.clone(), 2, Some(Some(file.clone())));
        assert_eq!(cache.proof(&key), Some(file));
        assert!(cache.proof(&new_manifest).is_none());
        assert!(cache.proof(&reinstalled).is_none());
        assert!(cache.begin(&new_manifest, 2));
        cache.finish(new_manifest, 2, Some(None));
        assert!(cache.begin(&reinstalled, 2));
    }

    #[test]
    fn same_label_recovered_sha1_is_evidence_only_with_confirming_local_bytes() {
        let root = test_dir();
        let dir = root.join("game");
        fs::create_dir(&dir).unwrap();
        let file = dir.join("game.pak");
        fs::write(&file, b"old version").unwrap();
        let recovered = Inventory::from([("game.pak".into(), epic_sha1(b"unverified live snapshot"))]);
        let target = Inventory::from([("game.pak".into(), epic_sha1(b"old version"))]);
        assert!(!payload_changed(&dir, &Value::Null, &recovered, &target));
        assert!(!payload_changed(&dir, &Value::Null, &recovered, &Inventory::new()));
        fs::write(&file, b"unverified live snapshot").unwrap();
        assert!(payload_changed(&dir, &Value::Null, &recovered, &target));
        assert!(payload_changed(&dir, &Value::Null, &recovered, &Inventory::new()));
        assert!(!dir.join(INVENTORY).exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn epic_payload_changes_ignore_a_new_envelope_with_equal_files() {
        let path = Path::new("unused");
        let installed = Inventory::from([
            ("game.exe".to_owned(), epic_sha1(b"program")),
            ("game/data.pak".to_owned(), epic_sha1(b"assets")),
        ]);
        let new_row = serde_json::json!({
            "epic_payload_fingerprint": crate::epic_install::payload_fingerprint(&installed),
        });
        assert!(!payload_changed(path, &new_row, &installed, &installed));
        let mut changed = installed.clone();
        changed.insert("game/data.pak".to_owned(), epic_sha1(b"new assets"));
        assert!(payload_changed(path, &new_row, &installed, &changed));
        changed.remove("game/data.pak");
        assert!(payload_changed(path, &new_row, &installed, &changed));
        let mut added = installed.clone();
        added.insert("game/bonus.pak".to_owned(), epic_sha1(b"bonus"));
        assert!(payload_changed(path, &new_row, &installed, &added));
        assert!(!payload_changed(path, &Value::Null, &installed, &added));
    }

    #[test]
    fn legacy_epic_sha256_requires_an_unchanged_local_baseline() {
        let root = test_dir();
        let dir = root.join("game");
        seed(&dir, &[("game.exe", b"installed")]);
        let installed = read_inventory(&dir).unwrap();
        let same_target = Inventory::from([("game.exe".to_owned(), epic_sha1(b"installed"))]);
        let new_target = Inventory::from([("game.exe".to_owned(), epic_sha1(b"published update"))]);
        assert!(!payload_changed(&dir, &Value::Null, &installed, &same_target));
        assert!(payload_changed(&dir, &Value::Null, &installed, &new_target));
        fs::write(dir.join("game.exe"), b"locally modified").unwrap();
        assert!(!payload_changed(&dir, &Value::Null, &installed, &new_target));
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    const JILL_PLAY_CONFIGS: [&str; 2] = ["dosbox_jill.conf", "dosbox_jill_single.conf"];

    #[cfg(windows)]
    fn verified_jill_inventory(dir: &Path, runtime_files: usize, cancel: &AtomicBool) -> Inventory {
        let inventory = read_inventory(dir).expect("GOG outcome=inventory-missing");
        let dependency_files = inventory.keys().filter(|file| file.starts_with("dosbox/")).count();
        assert_eq!(dependency_files, runtime_files, "GOG Jill DOSBox file count");
        assert!(JILL_PLAY_CONFIGS.iter().all(|path| inventory.contains_key(*path)),
            "GOG outcome=play-config-missing");
        let game_files = inventory.keys().filter(|file| {
            !file.starts_with("dosbox/") && !JILL_PLAY_CONFIGS.contains(&file.as_str())
        }).count();
        assert_eq!(game_files, 95, "GOG Jill game payload count");
        assert!(inventory.contains_key("dosbox/dosbox.exe"), "GOG outcome=launch-task-missing");
        for (file, expected) in &inventory {
            let file = dir.join(file);
            assert!(ordinary(&file) && file.is_file(), "GOG outcome=payload-file-missing");
            let actual = digest_with::<Sha256>(&file, cancel)
                .unwrap_or_else(|_| panic!("GOG outcome=payload-hash-unreadable"));
            assert!(actual == *expected, "GOG outcome=payload-hash-mismatch");
        }
        inventory
    }

    #[cfg(windows)]
    fn live_gog_download_result(result: Result<Value, Failure>, phase: &str) -> Value {
        result.unwrap_or_else(|reason| {
            let status = match reason.code {
                Code::StoreSignInNeeded | Code::GogSignInAgain | Code::GogLinkRequired => "existing-session-rejected",
                Code::GogNoDownload => "download-unavailable",
                Code::GogWriteFailed => "payload-write-failed",
                Code::GogNetwork => "cdn-unavailable",
                Code::GogVerificationFailed => "payload-verification-failed",
                _ => match reason.message() {
                    "qa-entitlement-missing" => "entitlement-missing",
                    "qa-baseline-build-missing" => "baseline-build-missing",
                    "qa-target-build-missing" | "qa-target-build-changed" | CHANGED => "target-build-changed",
                    "The download finished but the game's program wasn't found" => "launch-task-missing",
                    _ => "native-download-failed",
                },
            };
            panic!("GOG Jill phase={phase} outcome={status}");
        })
    }
    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "Downloads two official builds to a fresh test folder using the linked GOG account"]
    async fn live_gog_jill_update() {
        use crate::gog_install::{install_current, install_jill_probe_baseline, JILL_NEW_BUILD, JILL_OLD_BUILD, JILL_PRODUCT};
        let state = crate::external_stores::live_probe::load_profile("ASTER_QA_GOG_JILL_UPDATE_LIVE");
        assert!(option_env!("ASTER_GOG_OAUTH_CLIENT").is_some()
            && option_env!("ASTER_GOG_OAUTH_SECRET").is_some(), "Compile with the release GOG application configuration");
        assert!(gog_signed_in(&state), "GOG outcome=existing-session-required");
        let real_registry = state.dir().join("gog-games").join("installed.json");
        assert!(!real_registry.try_exists().unwrap(), "GOG outcome=real-registry-present");
        let game = {
            let cache = state.cache.lock().unwrap();
            assert!(!cache.library.iter().any(|game| {
                game.source == "gog" && game.source_id == JILL_PRODUCT && game.installed
            }), "GOG outcome=real-install-present");
            cache.owned_external.get("gog").and_then(|games| {
                games.iter().find(|game| game.source == "gog" && game.source_id == JILL_PRODUCT)
            }).cloned().expect("GOG outcome=cached-entitlement-missing")
        };

        let project = Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent)
            .and_then(|path| path.canonicalize().ok()).expect("Expected Aster checkout");
        let qa = project.join("work").join("qa").join("r81-live-store-probe");
        assert!(ordinary(&qa) && qa.canonicalize().ok().as_ref() == Some(&qa), "Expected actual Aster QA directory");
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let scratch = qa.join(format!("aster-qa-gog-jill-{}-{stamp}", std::process::id()));
        fs::create_dir(&scratch).expect("Expected a new GOG QA root");
        assert!(scratch.canonicalize().ok().as_ref() == Some(&scratch), "Unexpected GOG QA root");
        let registry = scratch.join("gog-games").join("installed.json");
        assert!(!registry.try_exists().unwrap(), "Expected an absent QA registry");
        let root = scratch.join("Games");
        fs::create_dir_all(root.join("gog")).unwrap();
        let baseline = desired(&root, &game);
        fs::create_dir(&baseline).unwrap();
        fs::write(baseline.join(PREFIX), &game.id).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let mut baseline_bytes = 0;
        let baseline_result = install_jill_probe_baseline(&state, &game, &baseline, &cancel,
            &mut |_, bytes, _| baseline_bytes = baseline_bytes.max(bytes)).await;
        let old_row = live_gog_download_result(baseline_result, "baseline");
        assert_eq!(latest_version(&old_row, Store::Gog), Some(JILL_OLD_BUILD));
        assert!(baseline_bytes > 0 && checked_path(&root, &game, &old_row).as_ref() == Some(&baseline));
        assert!(checked_exe(&baseline, old_row["executable"].as_str().unwrap_or_default()).is_some());
        let previous_inventory = verified_jill_inventory(&baseline, 14, &cancel);

        fs::create_dir(registry.parent().unwrap()).unwrap();
        let first = fs::OpenOptions::new().create_new(true).write(true).open(&registry).unwrap();
        let initial_rows = HashMap::from([(game.source_id.clone(), old_row.clone())]);
        serde_json::to_writer(&first, &initial_rows).unwrap();
        first.sync_all().unwrap();
        drop(first);
        const LOCAL_FILE: &str = "aster-qa-local-sentinel.txt";
        const LOCAL_BYTES: &[u8] = b"Aster isolated update preservation probe";
        fs::OpenOptions::new().create_new(true).write(true).open(baseline.join(LOCAL_FILE))
            .unwrap().write_all(LOCAL_BYTES).unwrap();

        let (mut stage, generation) = Staging::new(&game, &root)
            .unwrap_or_else(|_| panic!("GOG outcome=stage-creation-failed"));
        let mut target_bytes = 0;
        let language = old_row.get("language").and_then(Value::as_str);
        let target_result = install_current(&state, &game, &stage.dir, language, Some(JILL_NEW_BUILD), &cancel,
            &mut |_, bytes, _| target_bytes = target_bytes.max(bytes)).await;
        let mut new_row = live_gog_download_result(target_result, "target");
        assert_eq!(latest_version(&new_row, Store::Gog), Some(JILL_NEW_BUILD));
        assert!(target_bytes > 0 && owns_tree(&stage.dir, &game.id));
        assert!(checked_exe(&stage.dir, new_row["executable"].as_str().unwrap_or_default()).is_some());
        let target_inventory = verified_jill_inventory(&stage.dir, 15, &cancel);
        let changed = previous_inventory.iter().filter(|(path, _)| {
            !path.starts_with("dosbox/") && !JILL_PLAY_CONFIGS.contains(&path.as_str())
        })
            .map(|(path, before)| {
                (target_inventory.get(path).expect("GOG outcome=target-path-missing") != before) as usize
            }).sum::<usize>();
        assert_eq!(changed, 3, "GOG Jill changed game payload count");
        assert_ne!(previous_inventory["dosbox/dosbox.exe"], target_inventory["dosbox/dosbox.exe"],
            "GOG Jill changed DOSBox binary");

        preserve_files(&baseline, &stage.dir, None, &cancel)
            .unwrap_or_else(|_| panic!("GOG outcome=local-preservation-failed"));
        assert!(fs::read(stage.dir.join(LOCAL_FILE)).unwrap().as_slice() == LOCAL_BYTES);
        assert!(fs::read(baseline.join(LOCAL_FILE)).unwrap().as_slice() == LOCAL_BYTES);
        assert!(verified_jill_inventory(&baseline, 14, &cancel) == previous_inventory);
        assert!(verified_jill_inventory(&stage.dir, 15, &cancel) == target_inventory);
        new_row["managed_generation"] = Value::String(generation.clone());
        assert!(checked_path(&root, &game, &new_row).as_ref() == Some(&stage.dir));
        let current_rows = parse_registry(&fs::read(&registry).unwrap(), Store::Gog).unwrap();
        write_updated_row(&registry, current_rows, &game.source_id, &old_row, new_row.clone(), &generation)
            .unwrap_or_else(|_| panic!("GOG outcome=registry-commit-failed"));
        stage.committed = true;
        let saved = parse_registry(&fs::read(&registry).unwrap(), Store::Gog).unwrap();
        assert!(saved.len() == 1 && saved.get(&game.source_id) == Some(&new_row));
        assert!(!real_registry.try_exists().unwrap(), "GOG outcome=real-registry-changed");
        println!("GOG Jill old={JILL_OLD_BUILD} target={JILL_NEW_BUILD} old_bytes={baseline_bytes} target_bytes={target_bytes} game_files=95 play_config_files=2 old_runtime_files=14 target_runtime_files=15 changed_game_files={changed} local_preserved=true");
    }

    #[test]
    fn keeps_local_data_and_drops_obsolete_payload_without_touching_live() {
        let root = test_dir();
        let (live, staged) = (root.join("live"), root.join("stage"));
        seed(&live, &[("game.exe", b"v1"), ("obsolete.dll", b"old")]);
        seed(&staged, &[("game.exe", b"v2"), ("new.dll", b"new")]);
        fs::write(live.join("save.dat"), b"player save").unwrap();
        preserve_files(&live, &staged, None, &AtomicBool::new(false)).unwrap();
        assert_eq!(fs::read(live.join("game.exe")).unwrap(), b"v1");
        assert_eq!(fs::read(staged.join("game.exe")).unwrap(), b"v2");
        assert_eq!(fs::read(staged.join("save.dat")).unwrap(), b"player save");
        assert!(!staged.join("obsolete.dll").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn generated_scummvm_config_stays_mutable_across_updates() {
        let root = test_dir();
        let (live, staged) = (root.join("live"), root.join("stage"));
        seed(&live, &[("game.exe", b"v1")]);
        fs::create_dir(&staged).unwrap();
        fs::write(staged.join("game.exe"), b"v2").unwrap();
        fs::write(staged.join("beneath.ini"), b"generated configuration").unwrap();
        record_inventory_blocking(&staged, &["game.exe".into()], &AtomicBool::new(false)).unwrap();
        assert!(!read_inventory(&staged).unwrap().contains_key("beneath.ini"));
        fs::write(live.join("beneath.ini"), b"player configuration").unwrap();
        fs::create_dir(live.join("saves")).unwrap();
        fs::write(live.join("saves/sky.000"), b"player save").unwrap();

        let replaced = preserve_files(&live, &staged, Some("beneath.ini"), &AtomicBool::new(false)).unwrap();
        assert!(replaced);
        assert_eq!(fs::read(live.join("beneath.ini")).unwrap(), b"player configuration");
        assert_eq!(fs::read(staged.join("beneath.ini")).unwrap(), b"player configuration");
        assert_eq!(fs::read(staged.join("saves/sky.000")).unwrap(), b"player save");
        assert!(!read_inventory(&staged).unwrap().contains_key("beneath.ini"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_file_changed_on_this_pc_never_stops_the_update() {
        let root = test_dir();
        let (live, staged) = (root.join("live"), root.join("stage"));
        seed(&live, &[("game.exe", b"v1"), ("config.ini", b"01"), ("keys.ini", b"aa")]);
        seed(&staged, &[("game.exe", b"v2"), ("config.ini", b"02"), ("keys.ini", b"aa")]);
        fs::write(live.join("config.ini"), b"44").unwrap();
        fs::write(live.join("keys.ini"), b"zz").unwrap();
        preserve_files(&live, &staged, None, &AtomicBool::new(false)).unwrap();
        assert_eq!(fs::read(live.join("config.ini")).unwrap(), b"44");
        // The build changed this file: the new one goes in, the player's copy stays beside it.
        assert_eq!(fs::read(staged.join("config.ini")).unwrap(), b"02");
        assert_eq!(fs::read(staged.join("config.ini.before-update")).unwrap(), b"44");
        // The build did not: the player's copy stays.
        assert_eq!(fs::read(staged.join("keys.ini")).unwrap(), b"zz");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stage_cleanup_requires_a_missing_directory() {
        let root = test_dir();
        let dir = root.join("stage");
        assert!(stage_removed(None));
        assert!(stage_removed(Some(&dir)));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(PREFIX), "gog:1").unwrap();
        drop(Staging { dir: dir.clone(), id: "gog:2".into(), committed: false });
        assert!(!stage_removed(Some(&dir)));
        drop(Staging { dir: dir.clone(), id: "gog:1".into(), committed: false });
        assert!(stage_removed(Some(&dir)));
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn cancellation_and_missing_inventory_leave_live_untouched() {
        let root = test_dir();
        let (live, staged) = (root.join("live"), root.join("stage"));
        seed(&live, &[("game.exe", b"v1")]);
        seed(&staged, &[("game.exe", b"v2")]);
        assert_eq!(preserve_files(&live, &staged, None, &AtomicBool::new(true)), Err(Failure::canceled()));
        fs::remove_file(live.join(INVENTORY)).unwrap();
        assert_eq!(preserve_files(&live, &staged, None, &AtomicBool::new(false)), Err(BAD.into()));
        assert_eq!(fs::read(live.join("game.exe")).unwrap(), b"v1");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn commit_replaces_only_the_expected_registry_row() {
        let root = test_dir();
        let registry = root.join("installed.json");
        let v1 = serde_json::json!({"version": "v1"});
        let v2 = serde_json::json!({"version": "v2"});
        let neighbor = serde_json::json!({"version": "unrelated"});
        let rows = HashMap::from([("game".to_owned(), v1.clone()), ("other".to_owned(), neighbor.clone())]);
        let original = serde_json::to_vec_pretty(&rows).unwrap();
        fs::write(&registry, &original).unwrap();
        assert_eq!(write_updated_row(&registry, rows.clone(), "game", &v2, v2.clone(), "test"), Err(CHANGED.into()));
        assert_eq!(fs::read(&registry).unwrap(), original);
        fs::write(registry.with_extension("json.test.new"), b"unrelated").unwrap();
        assert_eq!(write_updated_row(&registry, rows.clone(), "game", &v1, v2.clone(), "test"), Err(WRITE.into()));
        assert_eq!(fs::read(&registry).unwrap(), original);
        write_updated_row(&registry, rows, "game", &v1, v2.clone(), "success").unwrap();
        let saved: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
        assert_eq!(saved["game"], v2);
        assert_eq!(saved["other"], neighbor);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_metadata_paths_and_accepts_duplicate_depot_file_names() {
        let root = test_dir();
        assert!(validate_inventory_paths(&root, [".aster-managed-install"]).is_err());
        assert!(validate_inventory_paths(&root, ["../other"]).is_err());
        assert!(validate_inventory_paths(&root, ["bin/Major.dll", "BIN/major.dll"]).is_ok());
        assert!(validate_inventory_paths(&root, ["bin/game.exe", "data/stage.dat"]).is_ok());
        fs::remove_dir_all(root).unwrap();
    }
}
